//! Rooms and lockstep matches: both peers run their own copy of the game and exchange only inputs.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bvn_net::{
    DirectAddrSummary, NetCommand, NetError, NetEvent, NetworkOptions, NetworkTelemetry, P2pClient,
    P2pHost, PathKind, PeerSession, validate_ticket,
};
use bvn_protocol::{
    BvnInputMask, CHECKSUM_INTERVAL_FRAMES, ControlMessage, DEFAULT_INPUT_DELAY, DelayTuner, LinkReport,
    LockstepSession,
    PROTOCOL_VERSION,
    PlayerRole, StepDecision, SyncStatus, TICK_RATE_HZ, recommended_delay,
};
use bvn_runtime::boot::{boot_input, boot_ticks};
use bvn_runtime::{GameRuntime, KeyBindingSet, RuntimeMode};
use crossbeam_channel::{Receiver, bounded};
use tokio::task::AbortHandle;

use crate::config::AppConfig;
use crate::overlay::{Notice, OverlayAction, OverlayPhase, OverlayState};
use crate::replay::MatchLog;

/// How long the host samples a direct connection before fixing the input delay.
const LINK_PROBE_MS: u64 = 1_500;
/// Maximum time the host waits for a relayed connection to upgrade to direct before starting.
const DIRECT_UPGRADE_WAIT_MS: u64 = 4_000;
/// How long a peer may take to answer the handshake.
const HANDSHAKE_TIMEOUT_MS: u64 = 15_000;
/// Silence from a peer already in the game after which the room is closed.
const PEER_TIMEOUT_MS: u64 = 10_000;
/// A slower machine may still be booting the game when we are ready.
const FIRST_FRAME_TIMEOUT_MS: u64 = 60_000;
/// Boot ticks run in slices so the window keeps responding.
const BOOT_SLICE: Duration = Duration::from_millis(12);
/// Silence shorter than this is ordinary jitter and not worth a message.
const WAITING_NOTICE_MS: u64 = 400;
/// Game loop passes per second below which a computer cannot keep up with the game.
const SLOW_LOOP_RATE: u8 = 55;
/// Pauses this early come from the two computers starting at different moments.
const PAUSE_GRACE_FRAMES: u32 = 120;
const TICK: Duration = Duration::from_nanos(16_666_667);

struct LoadedSwf {
    bytes: Vec<u8>,
    blake3: [u8; 32],
}

enum PendingEvent {
    Bound {
        ticket: String,
        summary: DirectAddrSummary,
    },
    Connected(PeerSession),
    Failed(NetError),
}

struct PendingConnection {
    role: PlayerRole,
    events: Receiver<PendingEvent>,
    abort: AbortHandle,
}

struct Room {
    role: PlayerRole,
    session: PeerSession,
    connected_at_ms: u64,
    /// The peer runs the same protocol and the same game file.
    peer_verified: bool,
    epoch: u32,
    game: Option<NetGame>,
}

/// Why the match paused, as far as this side can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallCause {
    Connection,
    ThisComputer,
    PeerComputer,
}

/// Pauses and game loop speed over the recent past.
#[derive(Default)]
struct LinkHealth {
    passes: VecDeque<u64>,
    measuring_since: Option<u64>,
    pauses: VecDeque<u64>,
    peer_loop_rate: Option<u8>,
}

impl LinkHealth {
    fn pass(&mut self, now_ms: u64) {
        self.measuring_since.get_or_insert(now_ms);
        self.passes.push_back(now_ms);
        while self.passes.front().is_some_and(|at| now_ms - at >= 1000) {
            self.passes.pop_front();
        }
        while self.pauses.front().is_some_and(|at| now_ms - at >= 60_000) {
            self.pauses.pop_front();
        }
    }

    fn loop_rate(&self, now_ms: u64) -> Option<u8> {
        let measured = now_ms - self.measuring_since?;
        (measured >= 1000).then(|| self.passes.len().min(255) as u8)
    }

    fn cause(&self, now_ms: u64) -> StallCause {
        let slow = |rate: Option<u8>| rate.is_some_and(|rate| rate < SLOW_LOOP_RATE);
        if slow(self.loop_rate(now_ms)) {
            StallCause::ThisComputer
        } else if slow(self.peer_loop_rate) {
            StallCause::PeerComputer
        } else {
            StallCause::Connection
        }
    }
}

struct NetGame {
    lockstep: LockstepSession,
    /// Absent when the host fixed the input delay.
    tuner: Option<DelayTuner>,
    health: LinkHealth,
    /// Keys pressed during ticks that recorded no input, which happens when the delay goes down.
    skipped_input: BvnInputMask,
    boot_total: u32,
    boot_done: u32,
    log: MatchLog,
    waiting_since_ms: Option<u64>,
    peer_seen: bool,
    desynced: bool,
}

pub struct OnlineController<R: GameRuntime> {
    tokio_rt: tokio::runtime::Handle,
    runtime: R,
    swf: Option<LoadedSwf>,
    config: AppConfig,
    config_path: Option<PathBuf>,
    desync_dir: Option<PathBuf>,
    overlay: OverlayState,
    pending: Option<PendingConnection>,
    pending_pick: Option<Receiver<Option<PathBuf>>>,
    room: Option<Room>,
}

impl<R: GameRuntime> OnlineController<R> {
    pub fn new(
        tokio_rt: tokio::runtime::Handle,
        mut runtime: R,
        swf_path: Option<PathBuf>,
        config: AppConfig,
    ) -> Self {
        runtime.set_quality(config.render_quality);
        let (width, height) = config.stage_resolution.dimensions();
        runtime.set_viewport_size(width, height);
        let mut controller = Self {
            tokio_rt,
            runtime,
            swf: None,
            config,
            config_path: AppConfig::config_path(),
            desync_dir: crate::assets::desync_log_dir(),
            overlay: OverlayState::default(),
            pending: None,
            pending_pick: None,
            room: None,
        };
        if let Some(path) = swf_path {
            controller.load_swf(&path);
        }
        controller.overlay.custom_relay_input = controller
            .config
            .custom_relay_url
            .clone()
            .unwrap_or_default();
        if !controller.config.tour_done {
            controller.overlay.tour = Some(0);
        }
        controller.overlay.menu_open = controller.swf.is_none() || !controller.config.tour_done;
        controller
    }

    pub fn state(&self) -> &OverlayState {
        &self.overlay
    }

    pub fn state_mut(&mut self) -> &mut OverlayState {
        &mut self.overlay
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn runtime(&self) -> &R {
        &self.runtime
    }

    pub fn runtime_mut(&mut self) -> &mut R {
        &mut self.runtime
    }

    pub fn has_swf(&self) -> bool {
        self.swf.is_some()
    }

    /// Whether the lockstep session, rather than the local keyboard, drives the game.
    pub fn in_online_game(&self) -> bool {
        self.room.as_ref().is_some_and(|room| room.game.is_some())
    }

    /// Time from one `step` to the next. Slightly longer than a tick while this side's clock runs
    /// ahead of the peer's.
    pub fn tick_duration(&self) -> Duration {
        let game = self.room.as_ref().and_then(|room| room.game.as_ref());
        let stretch = game.and_then(|game| game.tuner.as_ref()).map_or(1.0, DelayTuner::tick_stretch);
        TICK.mul_f64(stretch)
    }

    /// Redirects config and desync logs, for tests.
    pub fn set_data_dir(&mut self, dir: &Path) {
        self.config_path = Some(dir.join("config.toml"));
        self.desync_dir = Some(dir.to_path_buf());
    }

    fn network_options(&self) -> NetworkOptions {
        NetworkOptions {
            direct_only: self.config.direct_only,
            custom_relay_url: self.config.custom_relay_url.clone(),
        }
    }

    fn save_config(&self) {
        if let Some(path) = &self.config_path
            && let Err(err) = self.config.save_to(path)
        {
            tracing::warn!("could not save config: {err}");
        }
    }

    pub fn load_swf(&mut self, path: &Path) {
        let result = std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
            self.runtime.load_swf(&bytes, RuntimeMode::Offline).map_err(|e| e.to_string())?;
            Ok(bytes)
        });
        match result {
            Ok(bytes) => {
                let blake3 = *blake3::hash(&bytes).as_bytes();
                self.overlay.game_id = Some(short_id(&blake3));
                self.swf = Some(LoadedSwf { bytes, blake3 });
                self.config.last_swf_path =
                    Some(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
                self.save_config();
                self.overlay.notice = None;
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), "could not load game file: {err}");
                self.overlay.show_notice(Notice::BadGameFile(err));
            }
        }
    }

    pub fn handle_action(&mut self, action: OverlayAction) {
        match action {
            OverlayAction::HostRoom => {
                if self.swf.is_none() {
                    self.overlay.show_notice(Notice::NeedGameFile);
                    return;
                }
                self.leave_room("left");
                self.overlay.notice = None;
                self.overlay.hosting = true;
                self.overlay.phase = OverlayPhase::CreatingRoom;
                let (tx, events) = bounded(4);
                let options = self.network_options();
                let task = self.tokio_rt.spawn(async move {
                    let result = async {
                        let host = P2pHost::bind_with(options).await?;
                        let _ = tx.send(PendingEvent::Bound {
                            ticket: host.ticket(),
                            summary: host.direct_summary().clone(),
                        });
                        host.accept().await
                    };
                    let _ = tx.send(match result.await {
                        Ok(session) => PendingEvent::Connected(session),
                        Err(err) => PendingEvent::Failed(err),
                    });
                });
                self.pending = Some(PendingConnection {
                    role: PlayerRole::HostP1,
                    events,
                    abort: task.abort_handle(),
                });
            }
            OverlayAction::JoinRoom(code) => {
                if self.swf.is_none() {
                    self.overlay.show_notice(Notice::NeedGameFile);
                    return;
                }
                let Some(code) = find_room_code(&code) else {
                    self.overlay.show_notice(Notice::BadRoomCode);
                    return;
                };
                self.leave_room("left");
                self.overlay.notice = None;
                self.overlay.hosting = false;
                self.overlay.phase = OverlayPhase::Joining;
                let (tx, events) = bounded(2);
                let options = self.network_options();
                let task = self.tokio_rt.spawn(async move {
                    let _ = tx.send(match P2pClient::connect_with(&code, options).await {
                        Ok(session) => PendingEvent::Connected(session),
                        Err(err) => PendingEvent::Failed(err),
                    });
                });
                self.pending = Some(PendingConnection {
                    role: PlayerRole::GuestP2,
                    events,
                    abort: task.abort_handle(),
                });
            }
            // The window reads the clipboard and sends `JoinRoom`.
            OverlayAction::PasteAndJoin => {}
            OverlayAction::Rematch => self.request_rematch(),
            OverlayAction::LeaveRoom => self.end_online(None),
            OverlayAction::PickSwf => {
                if self.pending_pick.is_none() {
                    let (tx, rx) = bounded(1);
                    self.pending_pick = Some(rx);
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::assets::pick_swf_dialog());
                    });
                }
            }
            OverlayAction::SetBinding(action, key) => {
                self.config.p1_bindings.set_key_for(action, key);
                self.save_config();
            }
            OverlayAction::ResetBindings => {
                self.config.p1_bindings = KeyBindingSet::default_p1();
                self.save_config();
            }
            OverlayAction::SetDelay { auto, frames } => {
                self.config.auto_delay = auto;
                self.config.input_delay = frames;
                self.config.clamp();
                self.save_config();
            }
            OverlayAction::SetDirectOnly(enabled) => {
                self.config.direct_only = enabled;
                self.config.clamp();
                self.save_config();
            }
            OverlayAction::SetCustomRelay(url) => {
                self.config.custom_relay_url = url;
                self.config.clamp();
                self.save_config();
            }
            OverlayAction::SetRenderQuality(quality) => {
                self.config.render_quality = quality;
                self.runtime.set_quality(quality);
                self.save_config();
            }
            OverlayAction::SetStageResolution(resolution) => {
                self.config.stage_resolution = resolution;
                let (width, height) = resolution.dimensions();
                self.runtime.set_viewport_size(width, height);
                self.save_config();
            }
            OverlayAction::SetLanguage(language) => {
                self.config.language = language;
                self.save_config();
            }
            OverlayAction::FinishTour => {
                self.config.tour_done = true;
                self.save_config();
            }
            OverlayAction::SetHud(show) => {
                self.config.show_hud = show;
                self.save_config();
            }
        }
    }

    /// Processes the network and, in an online game, advances it by at most one tick (or one slice
    /// of the boot script). Call at 60 Hz. Returns whether the game state changed.
    pub fn step(&mut self, local_input: BvnInputMask, now_ms: u64) -> bool {
        self.poll_file_picker();
        self.poll_pending_connection(now_ms);
        self.poll_room(now_ms);
        self.advance_game(local_input, now_ms)
    }

    fn poll_file_picker(&mut self) {
        if let Some(rx) = &self.pending_pick
            && let Ok(picked) = rx.try_recv()
        {
            self.pending_pick = None;
            if let Some(path) = picked {
                self.end_online(None);
                self.load_swf(&path);
            }
        }
    }

    fn poll_pending_connection(&mut self, now_ms: u64) {
        let Some(pending) = &self.pending else {
            return;
        };
        let role = pending.role;
        let Ok(event) = pending.events.try_recv() else {
            return;
        };
        match event {
            PendingEvent::Bound { ticket, summary } => {
                self.overlay.direct_summary = summary;
                self.overlay.phase = OverlayPhase::WaitingForGuest { ticket };
            }
            PendingEvent::Failed(err) => {
                self.pending = None;
                self.end_online(Some(match err {
                    NetError::VersionMismatch => Notice::VersionMismatch,
                    err => Notice::ConnectionFailed(err.to_string()),
                }));
            }
            PendingEvent::Connected(session) => {
                self.pending = None;
                let hello = ControlMessage::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    swf_blake3: self.swf.as_ref().map(|swf| swf.blake3),
                };
                let _ = session.try_send(NetCommand::SendControl(hello));
                self.overlay.phase = OverlayPhase::Connecting;
                self.room = Some(Room {
                    role,
                    session,
                    connected_at_ms: now_ms,
                    peer_verified: false,
                    epoch: 0,
                    game: None,
                });
            }
        }
    }

    fn poll_room(&mut self, now_ms: u64) {
        while let Some(event) = self.room.as_mut().and_then(|room| room.session.try_recv()) {
            match event {
                NetEvent::Connected { .. } => {}
                NetEvent::Telemetry(telemetry) => {
                    if let Some(tuner) = self
                        .room
                        .as_mut()
                        .and_then(|room| room.game.as_mut())
                        .and_then(|game| game.tuner.as_mut())
                    {
                        tuner.allow_for_ping(recommended_delay(telemetry.rtt_ms, 0));
                    }
                    self.overlay.telemetry = telemetry;
                }
                NetEvent::Input(datagram) => {
                    if let Some(game) = self.room.as_mut().and_then(|room| room.game.as_mut()) {
                        if datagram.epoch == game.lockstep.epoch() {
                            game.peer_seen = true;
                            game.health.peer_loop_rate = datagram.report.loop_rate;
                            if let Some(tuner) = &mut game.tuner {
                                tuner.on_report(datagram.report);
                            }
                        }
                        game.lockstep.ingest_remote_datagram(datagram);
                    }
                }
                NetEvent::Control(message) => self.handle_control(message),
                NetEvent::Disconnected(reason) => {
                    tracing::info!(reason, "peer disconnected");
                    self.end_online(Some(Notice::PeerLeft));
                }
            }
        }

        let Some(room) = &self.room else {
            return;
        };
        let connected_ms = now_ms.saturating_sub(room.connected_at_ms);
        if !room.peer_verified {
            if connected_ms > HANDSHAKE_TIMEOUT_MS {
                self.end_online(Some(Notice::PeerLeft));
            }
        } else if room.role == PlayerRole::HostP1
            && room.epoch == 0
            && should_start_match(connected_ms, self.overlay.telemetry.path_kind)
        {
            self.start_as_host();
        }
    }

    fn handle_control(&mut self, message: ControlMessage) {
        let Some(room) = &mut self.room else {
            return;
        };
        match message {
            ControlMessage::Hello { protocol_version, swf_blake3 } => {
                if protocol_version != PROTOCOL_VERSION {
                    self.end_online(Some(Notice::VersionMismatch));
                } else if swf_blake3 != self.swf.as_ref().map(|swf| swf.blake3) {
                    self.end_online(Some(Notice::GameFileMismatch));
                } else {
                    room.peer_verified = true;
                }
            }
            ControlMessage::SessionStart {
                epoch,
                rng_seed,
                input_delay,
                auto_delay,
                tick_rate_hz,
            } => {
                let expected = room.role == PlayerRole::GuestP2
                    && room.peer_verified
                    && epoch > room.epoch
                    && tick_rate_hz == TICK_RATE_HZ;
                if expected {
                    self.start_game(epoch, rng_seed, input_delay, auto_delay);
                }
            }
            // The guest asks for a rematch; only the host picks a seed.
            ControlMessage::ResyncRequest => {
                if room.role == PlayerRole::HostP1 && room.game.is_some() && !self.booting() {
                    self.start_as_host();
                }
            }
            ControlMessage::SyncChecksum { epoch, frame, digest } => {
                if let Some(game) = &mut room.game {
                    let status = game.lockstep.record_remote_checksum(epoch, frame, digest);
                    self.check_sync(status);
                }
            }
            ControlMessage::Disconnect { .. } => self.end_online(Some(Notice::PeerLeft)),
        }
    }

    fn booting(&self) -> bool {
        self.room
            .as_ref()
            .and_then(|room| room.game.as_ref())
            .is_some_and(|game| game.boot_done < game.boot_total)
    }

    fn request_rematch(&mut self) {
        let Some(room) = &self.room else {
            return;
        };
        if room.game.is_none() || self.booting() {
            return;
        }
        match room.role {
            PlayerRole::HostP1 => self.start_as_host(),
            PlayerRole::GuestP2 => {
                let _ = room.session.try_send(NetCommand::SendControl(ControlMessage::ResyncRequest));
            }
        }
    }

    fn start_as_host(&mut self) {
        let Some(room) = &self.room else {
            return;
        };
        let epoch = room.epoch + 1;
        let rng_seed =
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        let auto_delay = self.config.auto_delay;
        let input_delay = match_delay(&self.config, &self.overlay.telemetry);
        let start = ControlMessage::SessionStart {
            epoch,
            rng_seed,
            input_delay,
            auto_delay,
            tick_rate_hz: TICK_RATE_HZ,
        };
        let _ = room.session.try_send(NetCommand::SendControl(start));
        self.start_game(epoch, rng_seed, input_delay, auto_delay);
    }

    fn start_game(&mut self, epoch: u32, rng_seed: u64, input_delay: u8, auto_delay: bool) {
        let (Some(room), Some(swf)) = (&mut self.room, &self.swf) else {
            return;
        };
        let lockstep = match LockstepSession::new_with_epoch(room.role, epoch, input_delay) {
            Ok(lockstep) => lockstep,
            Err(err) => {
                self.end_online(Some(Notice::ConnectionFailed(err.to_string())));
                return;
            }
        };
        if let Err(err) = self.runtime.load_swf(&swf.bytes, RuntimeMode::Online { rng_seed }) {
            self.end_online(Some(Notice::BadGameFile(err.to_string())));
            return;
        }
        let boot_total = boot_ticks(&swf.blake3);
        room.epoch = epoch;
        room.game = Some(NetGame {
            lockstep,
            tuner: auto_delay.then(|| DelayTuner::new(input_delay)),
            health: LinkHealth::default(),
            skipped_input: BvnInputMask::empty(),
            boot_total,
            boot_done: 0,
            log: MatchLog::new(rng_seed, boot_total),
            waiting_since_ms: None,
            peer_seen: false,
            desynced: false,
        });
        self.overlay.input_delay = input_delay;
        self.overlay.pauses_per_minute = 0;
        self.overlay.pause_cause = None;
        self.overlay.notice = None;
        self.overlay.menu_open = false;
        self.overlay.waiting_for_peer = false;
        self.overlay.phase = OverlayPhase::Starting { percent: 0 };
        tracing::info!(epoch, input_delay, "online game starting");
    }

    fn advance_game(&mut self, local_input: BvnInputMask, now_ms: u64) -> bool {
        let Some(room) = &mut self.room else {
            return false;
        };
        let Some(game) = &mut room.game else {
            return false;
        };
        if game.desynced {
            return false;
        }

        if game.boot_done < game.boot_total {
            let slice = Instant::now();
            while game.boot_done < game.boot_total && slice.elapsed() < BOOT_SLICE {
                game.boot_done += 1;
                self.runtime.apply_player_inputs(boot_input(game.boot_done), BvnInputMask::empty());
                self.runtime.tick_fixed();
            }
            self.overlay.phase = OverlayPhase::Starting {
                percent: (game.boot_done * 100 / game.boot_total) as u8,
            };
            return true;
        }
        self.overlay.phase = OverlayPhase::Playing;

        game.health.pass(now_ms);
        let mut margin = None;
        if let Some(tuner) = &mut game.tuner {
            let frame = game.lockstep.current_frame();
            for arrived in game.lockstep.drain_margins() {
                tuner.on_margin(frame, arrived);
            }
            let delay = tuner.update();
            if delay != game.lockstep.input_delay() && game.lockstep.set_input_delay(delay).is_ok() {
                tracing::debug!(frame, delay, "input delay follows the connection");
                self.overlay.input_delay = delay;
            }
            margin = tuner.margin();
        }

        // A longer delay needs several frames of input at once, a shorter one none for a while.
        let input = BvnInputMask::from_bits_truncate(local_input.bits() | game.skipped_input.bits());
        game.skipped_input = input;
        while game.lockstep.can_submit_local_input() {
            game.lockstep.submit_local_input(input);
            game.skipped_input = BvnInputMask::empty();
        }
        // Repeated every tick, so a lost packet costs one tick instead of a stall.
        if let Some(mut datagram) = game.lockstep.latest_local_datagram() {
            datagram.report = LinkReport {
                input_delay: game.lockstep.input_delay(),
                margin,
                loop_rate: game.health.loop_rate(now_ms),
            };
            let _ = room.session.try_send(NetCommand::SendInput(datagram));
        }

        let StepDecision::Step { frame, p1, p2 } = game.lockstep.advance_if_ready(now_ms) else {
            // Loading times differ, so waiting for the first frames is not a pause.
            if game.waiting_since_ms.is_none() && game.lockstep.current_frame() > PAUSE_GRACE_FRAMES {
                game.health.pauses.push_back(now_ms);
                self.overlay.pause_cause = Some(game.health.cause(now_ms));
            }
            self.overlay.pauses_per_minute = game.health.pauses.len() as u32;
            let waited = now_ms - *game.waiting_since_ms.get_or_insert(now_ms);
            self.overlay.waiting_for_peer = waited >= WAITING_NOTICE_MS;
            let limit =
                if game.peer_seen { PEER_TIMEOUT_MS } else { FIRST_FRAME_TIMEOUT_MS };
            if waited >= limit {
                self.end_online(Some(Notice::PeerLeft));
            }
            return false;
        };
        game.waiting_since_ms = None;
        self.overlay.pauses_per_minute = game.health.pauses.len() as u32;
        self.overlay.waiting_for_peer = false;
        self.runtime.apply_player_inputs(p1, p2);
        self.runtime.tick_fixed();
        game.log.push(frame, p1, p2);

        if frame % CHECKSUM_INTERVAL_FRAMES == 0 {
            let digest = self.runtime.state_digest();
            game.log.push_digest(frame, digest);
            let checksum =
                ControlMessage::SyncChecksum { epoch: game.lockstep.epoch(), frame, digest };
            let _ = room.session.try_send(NetCommand::SendControl(checksum));
            let status = game.lockstep.record_local_checksum(frame, digest);
            self.check_sync(status);
        }
        true
    }

    fn check_sync(&mut self, status: SyncStatus) {
        let SyncStatus::Desync { frame, local_digest, remote_digest } = status else {
            return;
        };
        let Some(room) = &mut self.room else {
            return;
        };
        let role = room.role;
        let Some(game) = &mut room.game else {
            return;
        };
        game.desynced = true;
        tracing::error!(frame, local_digest, remote_digest, "game states diverged");
        if let Some(dir) = &self.desync_dir {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            match game.log.save(dir, &format!("{stamp}-{role:?}.txt")) {
                Ok(path) => tracing::info!(path = %path.display(), "replay saved"),
                Err(err) => tracing::warn!("could not save replay: {err}"),
            }
        }
        self.overlay.show_notice(Notice::Desync);
    }

    /// Closes the connection without touching the running game.
    fn leave_room(&mut self, reason: &str) {
        if let Some(pending) = self.pending.take() {
            pending.abort.abort();
        }
        if let Some(mut room) = self.room.take() {
            let goodbye = ControlMessage::Disconnect { reason: reason.into() };
            let _ = room.session.try_send(NetCommand::SendControl(goodbye));
            room.session.shutdown();
        }
    }

    /// Closes the room and returns to local play with the player's own save data.
    fn end_online(&mut self, notice: Option<Notice>) {
        let was_playing = self.in_online_game();
        self.leave_room("left");
        self.overlay.phase = OverlayPhase::Offline;
        self.overlay.telemetry = Default::default();
        self.overlay.direct_summary = Default::default();
        self.overlay.waiting_for_peer = false;
        if was_playing
            && let Some(swf) = &self.swf
            && let Err(err) = self.runtime.load_swf(&swf.bytes, RuntimeMode::Offline)
        {
            tracing::error!("could not return to local play: {err}");
        }
        if let Some(notice) = notice {
            self.overlay.show_notice(notice);
        }
    }
}

/// Finds the room code in whatever the player pasted: the bare code or a whole invitation.
pub fn find_room_code(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|word| validate_ticket(word).is_ok())
        .map(str::to_owned)
        // Some chat apps break the code over several lines.
        .or_else(|| validate_ticket(text).is_ok().then(|| text.to_owned()))
}

/// First bytes of a file hash in a form that is easy to read out, such as `3F9A-12C7`.
fn short_id(blake3: &[u8; 32]) -> String {
    let [a, b, c, d, ..] = blake3;
    format!("{a:02X}{b:02X}-{c:02X}{d:02X}")
}

fn should_start_match(connected_ms: u64, path_kind: PathKind) -> bool {
    if path_kind == PathKind::Direct {
        connected_ms >= LINK_PROBE_MS
    } else {
        connected_ms >= DIRECT_UPGRADE_WAIT_MS
    }
}

fn match_delay(config: &AppConfig, telemetry: &NetworkTelemetry) -> u8 {
    if !config.auto_delay {
        config.input_delay
    } else if telemetry.path_kind == PathKind::Unknown {
        // Nothing measured yet, so a reported ping of 0 ms means nothing.
        DEFAULT_INPUT_DELAY
    } else {
        // A short ping says nothing about Wi-Fi jitter, so never start below the default.
        recommended_delay(telemetry.rtt_ms, telemetry.jitter_ms).max(DEFAULT_INPUT_DELAY)
    }
}

impl<R: GameRuntime> Drop for OnlineController<R> {
    fn drop(&mut self) {
        self.leave_room("closed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Language;
    use crate::overlay::invitation;

    #[test]
    fn an_unmeasured_link_gets_the_default_delay() {
        let config = AppConfig::default();
        let unmeasured = NetworkTelemetry::default();
        assert_eq!(unmeasured.path_kind, PathKind::Unknown);
        assert_eq!(match_delay(&config, &unmeasured), DEFAULT_INPUT_DELAY);
        let measured =
            NetworkTelemetry { path_kind: PathKind::Direct, rtt_ms: 80, ..Default::default() };
        assert_eq!(match_delay(&config, &measured), recommended_delay(80, measured.jitter_ms));
        let nearby =
            NetworkTelemetry { path_kind: PathKind::Direct, rtt_ms: 2, ..Default::default() };
        assert_eq!(match_delay(&config, &nearby), DEFAULT_INPUT_DELAY);
        let fixed = AppConfig { auto_delay: false, input_delay: 6, ..config };
        assert_eq!(match_delay(&fixed, &measured), 6);
    }

    #[test]
    fn pauses_are_blamed_on_the_side_that_runs_slowly() {
        let run = |own_step_ms: usize, peer_loop_rate| {
            let mut health = LinkHealth { peer_loop_rate, ..Default::default() };
            for now in (0..3000).step_by(own_step_ms) {
                health.pass(now);
            }
            health.cause(2999)
        };
        assert_eq!(run(16, Some(60)), StallCause::Connection);
        assert_eq!(run(16, None), StallCause::Connection);
        assert_eq!(run(16, Some(40)), StallCause::PeerComputer);
        assert_eq!(run(25, Some(60)), StallCause::ThisComputer);
    }

    #[test]
    fn room_code_is_found_in_a_pasted_invitation() {
        let tokio = tokio::runtime::Runtime::new().unwrap();
        let ticket = tokio.block_on(async { P2pHost::bind().await.unwrap().ticket() });
        for language in [Language::Vietnamese, Language::English] {
            let message = invitation(language, &ticket, Some("3F9A-12C7"));
            assert_eq!(find_room_code(&message).as_deref(), Some(ticket.as_str()));
            let quoted = format!("[11:42] An: {}  \nnhanh nha", message.replace('\n', "\r\n"));
            assert_eq!(find_room_code(&quoted).as_deref(), Some(ticket.as_str()));
        }
        let (start, end) = ticket.split_at(40);
        assert!(find_room_code(&format!("{start}\n{end}")).is_some());
        assert_eq!(find_room_code("chào, tối nay chơi không?"), None);
        assert_eq!(find_room_code(""), None);
    }

    #[test]
    fn host_waits_for_direct_upgrade_before_starting() {
        assert!(!should_start_match(1_499, PathKind::Direct));
        assert!(should_start_match(1_500, PathKind::Direct));
        assert!(!should_start_match(1_500, PathKind::Relayed));
        assert!(!should_start_match(3_999, PathKind::Relayed));
        assert!(should_start_match(4_000, PathKind::Relayed));
        assert!(!should_start_match(3_999, PathKind::Unknown));
        assert!(should_start_match(4_000, PathKind::Unknown));
    }
}
