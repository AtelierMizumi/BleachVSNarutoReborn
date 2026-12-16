use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bvn_net::{NetCommand, NetEvent, P2pClient, P2pHost, PeerSession, validate_ticket};
use bvn_protocol::{
    BvnInputMask, CHECKSUM_INTERVAL_FRAMES, ControlMessage, LockstepSession, PROTOCOL_VERSION,
    PlayerRole, StepDecision, SyncStatus, TICK_RATE_HZ,
};
use bvn_runtime::{GameRuntime, InputRemapper, KeyBindingSet, KeyEventDiff, LogicalKey, RuntimeMode};
use crossbeam_channel::{Receiver, bounded};
use tokio::task::AbortHandle;

use crate::config::AppConfig;
use crate::overlay::{OverlayAction, OverlayPhase, OverlayState};

/// Tracks locally held keys and converts them into `BvnInputMask`s or
/// edge-triggered release events on OS window focus loss.
#[derive(Debug)]
pub struct InputState {
    held: HashSet<LogicalKey>,
    p1_bindings: KeyBindingSet,
    p2_bindings: KeyBindingSet,
    remapper: InputRemapper,
}

impl InputState {
    pub fn new(p1_bindings: KeyBindingSet, p2_bindings: KeyBindingSet) -> Self {
        Self {
            held: HashSet::new(),
            remapper: InputRemapper::new(p1_bindings.clone(), p2_bindings.clone()),
            p1_bindings,
            p2_bindings,
        }
    }

    pub fn update_bindings(&mut self, p1_bindings: KeyBindingSet, p2_bindings: KeyBindingSet) {
        self.p1_bindings = p1_bindings.clone();
        self.p2_bindings = p2_bindings.clone();
        self.remapper.update_bindings(p1_bindings, p2_bindings);
    }

    pub fn handle_key_event(&mut self, key: LogicalKey, pressed: bool) {
        if pressed {
            self.held.insert(key);
        } else {
            self.held.remove(&key);
        }
    }

    pub fn held_keys(&self) -> &HashSet<LogicalKey> {
        &self.held
    }

    pub fn local_p1_mask(&self) -> BvnInputMask {
        self.remapper.capture_local_mask(&self.held, &self.p1_bindings)
    }

    pub fn offline_p1_p2_masks(&self) -> (BvnInputMask, BvnInputMask) {
        let p1 = self.remapper.capture_local_mask(&self.held, &self.p1_bindings);
        let p2 = self.remapper.capture_local_mask(&self.held, &self.p2_bindings);
        (p1, p2)
    }

    /// Clears all held keys and returns `KeyEventDiff { pressed: false }` for
    /// every active key so characters do not get stuck on OS focus loss.
    pub fn handle_focus_lost(&mut self) -> Vec<KeyEventDiff> {
        let (p1, p2) = self.offline_p1_p2_masks();
        let _ = self.remapper.diff_events(p1, p2);
        self.held.clear();
        self.remapper.release_all()
    }
}

enum PendingHostEvent {
    Bound { ticket: String },
    Accepted(PeerSession),
    Failed(String),
}

enum PendingJoinEvent {
    Connected(PeerSession),
    Failed(String),
}

/// Coordinates `GameRuntime`, `PeerSession`, `LockstepSession`, and `OverlayState`
/// without owning any window or display handle so it is unit/integration testable.
pub struct OnlineController<R: GameRuntime> {
    tokio_rt: tokio::runtime::Handle,
    runtime: R,
    swf_path: Option<PathBuf>,
    swf_bytes: Option<Vec<u8>>,
    swf_blake3: Option<[u8; 32]>,
    cache_dest: PathBuf,
    config: AppConfig,
    overlay: OverlayState,
    role: Option<PlayerRole>,
    epoch: u32,
    session: Option<PeerSession>,
    lockstep: Option<LockstepSession>,
    pending_host_rx: Option<Receiver<PendingHostEvent>>,
    pending_host_abort: Option<AbortHandle>,
    pending_join_rx: Option<Receiver<PendingJoinEvent>>,
    pending_join_abort: Option<AbortHandle>,
    pending_pick_rx: Option<Receiver<Option<PathBuf>>>,
    pending_swf_offer: Option<(u64, [u8; 32])>,
}

impl<R: GameRuntime> OnlineController<R> {
    pub fn new(
        tokio_rt: tokio::runtime::Handle,
        mut runtime: R,
        swf_path: Option<PathBuf>,
        cache_dest: PathBuf,
        config: AppConfig,
    ) -> Self {
        let mut swf_bytes = None;
        let mut swf_blake3 = None;
        let mut startup_err = None;
        if let Some(path) = &swf_path {
            match std::fs::read(path) {
                Ok(bytes) => match runtime.load_swf(&bytes, RuntimeMode::Offline) {
                    Ok(()) => {
                        swf_blake3 = Some(*blake3::hash(&bytes).as_bytes());
                        swf_bytes = Some(bytes);
                    }
                    Err(err) => {
                        startup_err = Some(format!("Failed to load {}: {err}", path.display()));
                    }
                },
                Err(err) => {
                    startup_err = Some(format!("Failed to read {}: {err}", path.display()));
                }
            }
        }

        let menu_open = swf_bytes.is_none();
        let mut overlay = OverlayState::new(config.input_delay, config.show_hud, menu_open);
        overlay.error_message = startup_err;

        Self {
            tokio_rt,
            runtime,
            swf_path,
            swf_bytes,
            swf_blake3,
            cache_dest,
            config,
            overlay,
            role: None,
            epoch: 0,
            session: None,
            lockstep: None,
            pending_host_rx: None,
            pending_host_abort: None,
            pending_join_rx: None,
            pending_join_abort: None,
            pending_pick_rx: None,
            pending_swf_offer: None,
        }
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
        self.swf_bytes.is_some()
    }

    pub fn is_online_match(&self) -> bool {
        matches!(self.overlay.phase, OverlayPhase::InMatch)
    }

    pub fn load_local_swf(&mut self, path: &Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("failed to read SWF: {e}"))?;
        let hash = *blake3::hash(&bytes).as_bytes();
        self.runtime
            .load_swf(&bytes, RuntimeMode::Offline)
            .map_err(|e| e.to_string())?;
        self.swf_path = Some(path.to_path_buf());
        self.swf_bytes = Some(bytes);
        self.swf_blake3 = Some(hash);
        self.overlay.error_message = None;
        Ok(())
    }

    pub fn handle_action(&mut self, action: OverlayAction) {
        match action {
            OverlayAction::PlayOffline => {
                self.teardown_session(None);
                self.overlay.menu_open = false;
                if let Some(bytes) = &self.swf_bytes
                    && let Err(err) = self.runtime.load_swf(bytes, RuntimeMode::Offline)
                {
                    self.overlay.error_message = Some(err.to_string());
                }
            }
            OverlayAction::HostRoom => {
                if self.swf_bytes.is_none() {
                    self.overlay.error_message =
                        Some("Load game.swf locally before hosting a room.".into());
                    return;
                }
                self.teardown_session(None);
                self.overlay.error_message = None;
                self.overlay.phase = OverlayPhase::HostingBinding;
                self.role = Some(PlayerRole::HostP1);
                self.epoch = 0;

                let (tx, rx) = bounded(4);
                self.pending_host_rx = Some(rx);
                let handle = self.tokio_rt.spawn(async move {
                    match P2pHost::bind().await {
                        Ok(host) => {
                            let _ = tx.send(PendingHostEvent::Bound {
                                ticket: host.ticket(),
                            });
                            match host.accept().await {
                                Ok(sess) => {
                                    let _ = tx.send(PendingHostEvent::Accepted(sess));
                                }
                                Err(err) => {
                                    let _ = tx.send(PendingHostEvent::Failed(err.to_string()));
                                }
                            }
                        }
                        Err(err) => {
                            let _ = tx.send(PendingHostEvent::Failed(err.to_string()));
                        }
                    }
                });
                self.pending_host_abort = Some(handle.abort_handle());
            }
            OverlayAction::JoinRoom(raw_ticket) => {
                let trimmed = raw_ticket.trim().to_string();
                if let Err(err) = validate_ticket(&trimmed) {
                    self.overlay.error_message = Some(format!("Invalid Room Code: {err}"));
                    self.overlay.phase = OverlayPhase::Offline;
                    return;
                }

                self.teardown_session(None);
                self.overlay.error_message = None;
                self.overlay.phase = OverlayPhase::Joining;
                self.role = Some(PlayerRole::GuestP2);
                self.epoch = 0;

                let (tx, rx) = bounded(2);
                self.pending_join_rx = Some(rx);
                let handle = self.tokio_rt.spawn(async move {
                    match P2pClient::connect(&trimmed).await {
                        Ok(sess) => {
                            let _ = tx.send(PendingJoinEvent::Connected(sess));
                        }
                        Err(err) => {
                            let _ = tx.send(PendingJoinEvent::Failed(err.to_string()));
                        }
                    }
                });
                self.pending_join_abort = Some(handle.abort_handle());
            }
            OverlayAction::ConfirmSwfTransfer => {
                if let (Some(sess), Some((size, blake3))) =
                    (&self.session, self.pending_swf_offer)
                {
                    let _ = sess.try_send(NetCommand::AcceptSwfTransfer {
                        dest_path: self.cache_dest.clone(),
                        expected_size: size,
                        expected_blake3: blake3,
                    });
                    let _ = sess.try_send(NetCommand::SendControl(ControlMessage::SwfRequest));
                    self.overlay.phase = OverlayPhase::SwfTransferring {
                        received_bytes: 0,
                        total_bytes: size,
                    };
                }
            }
            OverlayAction::CancelSwfTransfer => {
                self.teardown_session(Some("Cancelled SWF download".into()));
            }
            OverlayAction::SetInputDelay(delay) => {
                self.config.input_delay = delay;
                self.config.clamp();
                if !self.is_online_match() {
                    self.overlay.input_delay = self.config.input_delay;
                }
                self.config.save_default();
            }
            OverlayAction::UpdateP1Binding(act, key) => {
                self.config.p1_bindings.set_key_for(act, key);
                self.config.save_default();
            }
            OverlayAction::ResyncMatch => match self.role {
                Some(PlayerRole::HostP1) => {
                    self.host_initiate_resync();
                }
                Some(PlayerRole::GuestP2) => {
                    if let Some(sess) = &self.session {
                        let _ =
                            sess.try_send(NetCommand::SendControl(ControlMessage::ResyncRequest));
                    }
                }
                None => {}
            },
            OverlayAction::Disconnect => {
                self.teardown_session(None);
            }
            OverlayAction::PickSwf => {
                if self.pending_pick_rx.is_some() {
                    return;
                }
                let (tx, rx) = bounded(1);
                self.pending_pick_rx = Some(rx);
                std::thread::Builder::new()
                    .name("bvn-swf-picker".into())
                    .spawn(move || {
                        let picked = crate::assets::pick_swf_dialog();
                        let _ = tx.send(picked);
                    })
                    .ok();
            }
        }
    }

    pub fn step(&mut self, local_mask: BvnInputMask, now_ms: u64) -> Option<StepDecision> {
        self.poll_pending_file_picker();
        self.poll_pending_connections();
        self.drain_session_events();

        if !matches!(self.overlay.phase, OverlayPhase::InMatch) {
            return None;
        }

        let Some(lockstep) = &mut self.lockstep else {
            return None;
        };

        if lockstep.can_submit_local_input() {
            let pkt = lockstep.submit_local_input(local_mask);
            if let Some(sess) = &self.session {
                let _ = sess.try_send(NetCommand::SendInput(pkt));
            }
        } else if let Some(keepalive) = lockstep.latest_local_datagram()
            && let Some(sess) = &self.session
        {
            let _ = sess.try_send(NetCommand::SendInput(keepalive));
        }

        let decision = lockstep.advance_if_ready(now_ms);
        match decision {
            StepDecision::Step { frame, p1, p2 } => {
                self.overlay.stalled = false;
                self.runtime.apply_player_inputs(p1, p2);
                self.runtime.tick_fixed();

                if frame > 0 && frame.is_multiple_of(CHECKSUM_INTERVAL_FRAMES) {
                    let digest = self.runtime.state_digest();
                    let epoch = lockstep.epoch();
                    let status = lockstep.record_local_checksum(frame, digest);
                    self.apply_sync_status(status);
                    if let Some(sess) = &self.session {
                        let _ = sess.try_send(NetCommand::SendControl(
                            ControlMessage::SyncChecksum {
                                epoch,
                                frame,
                                digest,
                            },
                        ));
                    }
                }
            }
            StepDecision::WaitForRemote => {
                // Pause simulation cleanly without injecting key-up events into Ruffle.
                self.overlay.stalled = true;
            }
            StepDecision::Stalled { .. } => {
                self.teardown_session(Some("Connection timed out (5s stall)".into()));
            }
        }
        Some(decision)
    }

    pub fn epoch_for_test(&self) -> Option<u32> {
        self.lockstep.as_ref().map(|l| l.epoch())
    }

    pub fn lockstep_next_target_for_test(&self) -> Option<u32> {
        self.lockstep.as_ref().map(|l| l.next_local_target_frame())
    }

    pub fn start_offline_or_test_online(&mut self, role: PlayerRole, rng_seed: u64, delay: u8) {
        self.role = Some(role);
        self.start_online_match(0, rng_seed, delay);
    }

    pub fn inject_control_for_test(&mut self, msg: ControlMessage) {
        self.handle_control_message(msg);
    }

    pub fn record_local_checksum_for_test(&mut self, frame: u32) {
        let digest = self.runtime.state_digest();
        if let Some(lockstep) = &mut self.lockstep {
            let status = lockstep.record_local_checksum(frame, digest);
            self.apply_sync_status(status);
        }
    }

    fn poll_pending_file_picker(&mut self) {
        let Some(rx) = &self.pending_pick_rx else {
            return;
        };
        if let Ok(picked) = rx.try_recv() {
            self.pending_pick_rx = None;
            if let Some(path) = picked
                && let Err(err) = self.load_local_swf(&path)
            {
                self.overlay.error_message = Some(err);
            }
        }
    }

    fn poll_pending_connections(&mut self) {
        let host_events: Vec<PendingHostEvent> = self
            .pending_host_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        let mut clear_host = false;
        for ev in host_events {
            match ev {
                PendingHostEvent::Bound { ticket } => {
                    self.overlay.phase = OverlayPhase::HostingWaiting { ticket };
                }
                PendingHostEvent::Accepted(sess) => {
                    self.session = Some(sess);
                    self.send_hello();
                    clear_host = true;
                }
                PendingHostEvent::Failed(err) => {
                    self.teardown_session(Some(err));
                    clear_host = true;
                }
            }
        }
        if clear_host {
            self.pending_host_rx = None;
            self.pending_host_abort = None;
        }

        let join_events: Vec<PendingJoinEvent> = self
            .pending_join_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        let mut clear_join = false;
        for ev in join_events {
            match ev {
                PendingJoinEvent::Connected(sess) => {
                    self.session = Some(sess);
                    self.send_hello();
                    clear_join = true;
                }
                PendingJoinEvent::Failed(err) => {
                    self.teardown_session(Some(err));
                    clear_join = true;
                }
            }
        }
        if clear_join {
            self.pending_join_rx = None;
            self.pending_join_abort = None;
        }
    }

    fn drain_session_events(&mut self) {
        let mut events = Vec::new();
        if let Some(sess) = &mut self.session {
            while let Some(ev) = sess.try_recv() {
                events.push(ev);
            }
        }

        for ev in events {
            match ev {
                NetEvent::Connected { .. } => {}
                NetEvent::Control(msg) => self.handle_control_message(msg),
                NetEvent::Input(pkt) => {
                    if let Some(lockstep) = &mut self.lockstep {
                        lockstep.ingest_remote_datagram(pkt);
                    }
                }
                NetEvent::SwfProgress {
                    received_bytes,
                    total_bytes,
                } => {
                    self.overlay.phase = OverlayPhase::SwfTransferring {
                        received_bytes,
                        total_bytes,
                    };
                }
                NetEvent::SwfReady { path, blake3 } => {
                    match std::fs::read(&path) {
                        Ok(bytes) => {
                            self.swf_path = Some(path);
                            self.swf_bytes = Some(bytes);
                            self.swf_blake3 = Some(blake3);
                            self.overlay.error_message = None;
                            if let Some(sess) = &self.session {
                                let _ = sess.try_send(NetCommand::SendControl(
                                    ControlMessage::Hello {
                                        protocol_version: PROTOCOL_VERSION,
                                        swf_blake3: Some(blake3),
                                    },
                                ));
                            }
                        }
                        Err(err) => self.teardown_session(Some(format!("failed to read SWF: {err}"))),
                    }
                }
                NetEvent::SwfTransferFailed(err) => {
                    self.teardown_session(Some(format!("SWF transfer failed: {err}")));
                }
                NetEvent::Telemetry(t) => {
                    self.overlay.telemetry = t;
                }
                NetEvent::Disconnected(reason) => {
                    self.teardown_session(Some(reason));
                }
            }
        }
    }

    fn handle_control_message(&mut self, msg: ControlMessage) {
        match msg {
            ControlMessage::Hello {
                protocol_version,
                swf_blake3,
            } => {
                if protocol_version != PROTOCOL_VERSION {
                    self.teardown_session(Some(format!(
                        "protocol version mismatch (peer {protocol_version}, local {PROTOCOL_VERSION})"
                    )));
                    return;
                }
                if self.role == Some(PlayerRole::HostP1) {
                    let Some(host_hash) = self.swf_blake3 else {
                        self.teardown_session(Some("Host has no SWF loaded".into()));
                        return;
                    };
                    if swf_blake3 != Some(host_hash) {
                        let size = self.swf_bytes.as_ref().map(|b| b.len() as u64).unwrap_or(0);
                        if let Some(sess) = &self.session {
                            let _ = sess.try_send(NetCommand::SendControl(ControlMessage::SwfOffer {
                                size,
                                blake3: host_hash,
                            }));
                        }
                    } else {
                        let seed = generate_seed();
                        let delay = self.config.input_delay;
                        let epoch = self.epoch;
                        if let Some(sess) = &self.session {
                            let _ = sess.try_send(NetCommand::SendControl(
                                ControlMessage::SessionStart {
                                    epoch,
                                    rng_seed: seed,
                                    input_delay: delay,
                                    tick_rate_hz: TICK_RATE_HZ,
                                },
                            ));
                        }
                        self.start_online_match(epoch, seed, delay);
                    }
                }
            }
            ControlMessage::SwfOffer { size, blake3 } => {
                if self.role == Some(PlayerRole::GuestP2) {
                    self.pending_swf_offer = Some((size, blake3));
                    self.overlay.phase = OverlayPhase::SwfTransferPrompt { size, blake3 };
                }
            }
            ControlMessage::SwfRequest => {
                if let (Some(sess), Some(path)) = (&self.session, &self.swf_path) {
                    let _ = sess.try_send(NetCommand::SendSwfFile(path.clone()));
                }
            }
            ControlMessage::SwfAccept => {}
            ControlMessage::SessionStart {
                epoch,
                rng_seed,
                input_delay,
                tick_rate_hz,
            } => {
                if self.role != Some(PlayerRole::GuestP2) {
                    return;
                }
                if tick_rate_hz != TICK_RATE_HZ {
                    self.teardown_session(Some(format!(
                        "unsupported tick rate {tick_rate_hz} Hz (expected {TICK_RATE_HZ})"
                    )));
                    return;
                }
                if self.lockstep.is_some() && epoch > self.epoch {
                    self.reset_online_match(epoch, rng_seed, input_delay);
                } else {
                    self.start_online_match(epoch, rng_seed, input_delay);
                }
            }
            ControlMessage::SyncChecksum {
                epoch,
                frame,
                digest,
            } => {
                if let Some(lockstep) = &mut self.lockstep {
                    let status = lockstep.record_remote_checksum(epoch, frame, digest);
                    self.apply_sync_status(status);
                }
            }
            ControlMessage::ResyncRequest => {
                if self.role == Some(PlayerRole::HostP1) {
                    self.host_initiate_resync();
                }
            }
            ControlMessage::Disconnect { reason } => {
                self.teardown_session(Some(reason));
            }
        }
    }

    fn host_initiate_resync(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        let epoch = self.epoch;
        let seed = generate_seed();
        let delay = self.config.input_delay;
        if let Some(sess) = &self.session {
            let _ = sess.try_send(NetCommand::SendControl(ControlMessage::SessionStart {
                epoch,
                rng_seed: seed,
                input_delay: delay,
                tick_rate_hz: TICK_RATE_HZ,
            }));
        }
        self.reset_online_match(epoch, seed, delay);
    }

    fn send_hello(&self) {
        if let Some(sess) = &self.session {
            let _ = sess.try_send(NetCommand::SendControl(ControlMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                swf_blake3: self.swf_blake3,
            }));
        }
    }

    fn start_online_match(&mut self, epoch: u32, rng_seed: u64, input_delay: u8) {
        let Some(role) = self.role else {
            return;
        };
        let Some(bytes) = &self.swf_bytes else {
            self.teardown_session(Some("Cannot start match without SWF bytes".into()));
            return;
        };
        if let Err(err) = self
            .runtime
            .load_swf(bytes, RuntimeMode::Online { rng_seed })
        {
            self.teardown_session(Some(err.to_string()));
            return;
        }
        match LockstepSession::new_with_epoch(role, epoch, input_delay) {
            Ok(session) => {
                self.epoch = epoch;
                self.lockstep = Some(session);
                self.overlay.input_delay = input_delay;
                self.overlay.phase = OverlayPhase::InMatch;
                self.overlay.menu_open = false;
                self.overlay.stalled = false;
                self.overlay.desync_frame = None;
                self.overlay.error_message = None;
            }
            Err(err) => self.teardown_session(Some(err.to_string())),
        }
    }

    fn reset_online_match(&mut self, epoch: u32, rng_seed: u64, input_delay: u8) {
        self.epoch = epoch;
        if let Some(lockstep) = &mut self.lockstep {
            let _ = lockstep.reset_with_epoch(epoch, input_delay);
        }
        let _ = self.runtime.reset_match(rng_seed);
        self.overlay.input_delay = input_delay;
        self.overlay.desync_frame = None;
        self.overlay.stalled = false;
    }

    fn apply_sync_status(&mut self, status: SyncStatus) {
        if let SyncStatus::Desync { frame, .. } = status {
            self.overlay.desync_frame = Some(frame);
        }
    }

    fn teardown_session(&mut self, error: Option<String>) {
        if let Some(abort) = self.pending_host_abort.take() {
            abort.abort();
        }
        if let Some(abort) = self.pending_join_abort.take() {
            abort.abort();
        }
        if let Some(mut sess) = self.session.take() {
            let _ = sess.try_send(NetCommand::SendControl(ControlMessage::Disconnect {
                reason: error.clone().unwrap_or_else(|| "player disconnected".into()),
            }));
            sess.shutdown();
        }
        self.pending_host_rx = None;
        self.pending_join_rx = None;
        self.pending_swf_offer = None;
        self.lockstep = None;
        self.role = None;
        self.epoch = 0;
        self.runtime.release_all_inputs();
        self.overlay.phase = OverlayPhase::Offline;
        self.overlay.input_delay = self.config.input_delay;
        self.overlay.stalled = false;
        self.overlay.desync_frame = None;
        if let Some(err) = error {
            self.overlay.error_message = Some(err);
            self.overlay.menu_open = true;
        }
    }
}

fn generate_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5EED_CAFE_BABE_0001)
}
