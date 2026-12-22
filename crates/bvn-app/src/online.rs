//! Rooms and lockstep matches: both peers run their own copy of the game and exchange only inputs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bvn_net::{
    NetCommand, NetError, NetEvent, NetworkTelemetry, P2pClient, P2pHost, PathKind, PeerSession,
    validate_ticket,
};
use bvn_protocol::{
    BvnInputMask, CHECKSUM_INTERVAL_FRAMES, ControlMessage, DEFAULT_INPUT_DELAY, LockstepSession,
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

/// How long the host samples the connection before fixing the input delay.
const LINK_PROBE_MS: u64 = 1_500;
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

struct LoadedSwf {
    bytes: Vec<u8>,
    blake3: [u8; 32],
}

enum PendingEvent {
    Bound { ticket: String },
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

struct NetGame {
    lockstep: LockstepSession,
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
        controller.overlay.menu_open = controller.swf.is_none();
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

    /// Redirects config and desync logs, for tests.
    pub fn set_data_dir(&mut self, dir: &Path) {
        self.config_path = Some(dir.join("config.toml"));
        self.desync_dir = Some(dir.to_path_buf());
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
                self.overlay.phase = OverlayPhase::CreatingRoom;
                let (tx, events) = bounded(4);
                let task = self.tokio_rt.spawn(async move {
                    let result = async {
                        let host = P2pHost::bind().await?;
                        let _ = tx.send(PendingEvent::Bound { ticket: host.ticket() });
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
                if validate_ticket(&code).is_err() {
                    self.overlay.show_notice(Notice::BadRoomCode);
                    return;
                }
                self.leave_room("left");
                self.overlay.notice = None;
                self.overlay.phase = OverlayPhase::Joining;
                let (tx, events) = bounded(2);
                let task = self.tokio_rt.spawn(async move {
                    let _ = tx.send(match P2pClient::connect(&code).await {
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
            PendingEvent::Bound { ticket } => {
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
                NetEvent::Telemetry(telemetry) => self.overlay.telemetry = telemetry,
                NetEvent::Input(datagram) => {
                    if let Some(game) = self.room.as_mut().and_then(|room| room.game.as_mut()) {
                        if datagram.epoch == game.lockstep.epoch() {
                            game.peer_seen = true;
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
            && connected_ms >= LINK_PROBE_MS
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
            ControlMessage::SessionStart { epoch, rng_seed, input_delay, tick_rate_hz } => {
                let expected = room.role == PlayerRole::GuestP2
                    && room.peer_verified
                    && epoch > room.epoch
                    && tick_rate_hz == TICK_RATE_HZ;
                if expected {
                    self.start_game(epoch, rng_seed, input_delay);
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
        let input_delay = match_delay(&self.config, &self.overlay.telemetry);
        let start = ControlMessage::SessionStart {
            epoch,
            rng_seed,
            input_delay,
            tick_rate_hz: TICK_RATE_HZ,
        };
        let _ = room.session.try_send(NetCommand::SendControl(start));
        self.start_game(epoch, rng_seed, input_delay);
    }

    fn start_game(&mut self, epoch: u32, rng_seed: u64, input_delay: u8) {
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
            boot_total,
            boot_done: 0,
            log: MatchLog::new(rng_seed, boot_total),
            waiting_since_ms: None,
            peer_seen: false,
            desynced: false,
        });
        self.overlay.input_delay = input_delay;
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

        if game.lockstep.can_submit_local_input() {
            game.lockstep.submit_local_input(local_input);
        }
        // Repeated every tick, so a lost packet costs one tick instead of a stall.
        if let Some(datagram) = game.lockstep.latest_local_datagram() {
            let _ = room.session.try_send(NetCommand::SendInput(datagram));
        }

        let StepDecision::Step { frame, p1, p2 } = game.lockstep.advance_if_ready(now_ms) else {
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

fn match_delay(config: &AppConfig, telemetry: &NetworkTelemetry) -> u8 {
    if !config.auto_delay {
        config.input_delay
    } else if telemetry.path_kind == PathKind::Unknown {
        // Nothing measured yet, so a reported ping of 0 ms means nothing.
        DEFAULT_INPUT_DELAY
    } else {
        recommended_delay(telemetry.rtt_ms, telemetry.jitter_ms)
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

    #[test]
    fn an_unmeasured_link_gets_the_default_delay() {
        let config = AppConfig::default();
        let unmeasured = NetworkTelemetry::default();
        assert_eq!(unmeasured.path_kind, PathKind::Unknown);
        assert_eq!(match_delay(&config, &unmeasured), DEFAULT_INPUT_DELAY);
        let measured =
            NetworkTelemetry { path_kind: PathKind::Direct, rtt_ms: 80, ..Default::default() };
        assert_eq!(match_delay(&config, &measured), recommended_delay(80, measured.jitter_ms));
        let fixed = AppConfig { auto_delay: false, input_delay: 6, ..config };
        assert_eq!(match_delay(&fixed, &measured), 6);
    }
}
