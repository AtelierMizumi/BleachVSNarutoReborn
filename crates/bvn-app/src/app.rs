use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use bvn_net::{NetCommand, NetEvent, P2pClient, P2pHost, PeerSession, validate_ticket};
use bvn_protocol::{
    AudioChunkPacket, BvnInputMask, ControlMessage, GuestInputDatagram, PROTOCOL_VERSION,
    VideoFramePacket,
};
use bvn_runtime::stream_codec::{decode_jpeg_rgba, encode_rgba_jpeg};
use bvn_runtime::{
    AudioTap, GameRuntime, InputRemapper, KeyBindingSet, KeyEventDiff, LogicalKey,
    RemoteAudioPlayer, RuntimeMode,
};
use crossbeam_channel::{Receiver, bounded};
use tokio::task::AbortHandle;

use crate::config::AppConfig;
use crate::overlay::{OverlayAction, OverlayPhase, OverlayState};

const HOST_STREAM_FPS: u8 = 30;
const GUEST_INPUT_TIMEOUT_MS: u64 = 5000;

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

enum PendingSwfDownloadEvent {
    Progress { downloaded: u64, total: u64 },
    Finished(PathBuf),
    Failed(String),
}

/// Coordinates `GameRuntime`, Host-Stream `PeerSession`, background JPEG
/// encode/decode threads, audio tee/playback, and `OverlayState`.
pub struct OnlineController<R: GameRuntime> {
    tokio_rt: tokio::runtime::Handle,
    runtime: R,
    swf_bytes: Option<Vec<u8>>,
    config: AppConfig,
    config_path: Option<PathBuf>,
    overlay: OverlayState,
    session: Option<PeerSession>,
    pending_host_rx: Option<Receiver<PendingHostEvent>>,
    pending_host_abort: Option<AbortHandle>,
    pending_join_rx: Option<Receiver<PendingJoinEvent>>,
    pending_join_abort: Option<AbortHandle>,
    pending_pick_rx: Option<Receiver<Option<PathBuf>>>,
    pending_swf_dl_rx: Option<Receiver<PendingSwfDownloadEvent>>,
    pending_swf_dl_abort: Option<AbortHandle>,

    // Host streaming state
    jpeg_quality_atomic: Arc<AtomicU8>,
    host_encoded_rx: Option<Receiver<VideoFramePacket>>,
    host_audio_tap: Option<AudioTap>,
    host_audio_rx: Option<Receiver<AudioChunkPacket>>,
    guest_last_seq: Option<u32>,
    guest_mask: BvnInputMask,
    guest_last_seen_ms: Option<u64>,

    // Guest viewing state
    guest_input_seq: u32,
    guest_encode_tx: Option<crossbeam_channel::Sender<VideoFramePacket>>,
    guest_decoded_rx: Option<Receiver<(Vec<u8>, u16, u16)>>,
    latest_remote_frame: Option<(Vec<u8>, u16, u16)>,
    remote_audio: Option<RemoteAudioPlayer>,
}

impl<R: GameRuntime> OnlineController<R> {
    pub fn new(
        tokio_rt: tokio::runtime::Handle,
        mut runtime: R,
        swf_path: Option<PathBuf>,
        mut config: AppConfig,
    ) -> Self {
        let mut swf_bytes = None;
        let mut startup_err = None;
        runtime.set_quality(config.render_quality);
        if let Some(path) = &swf_path {
            match std::fs::read(path) {
                Ok(bytes) => match runtime.load_swf(&bytes, RuntimeMode::Offline) {
                    Ok(()) => {
                        tracing::info!(
                            path = %path.display(),
                            bytes = bytes.len(),
                            quality = ?config.render_quality,
                            "loaded local game.swf"
                        );
                        config.last_swf_path = Some(
                            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
                        );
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
        let mut overlay = OverlayState::new(
            config.jpeg_quality,
            config.render_quality,
            config.show_hud,
            menu_open,
        );
        overlay.error_message = startup_err;

        Self {
            tokio_rt,
            runtime,
            swf_bytes,
            jpeg_quality_atomic: Arc::new(AtomicU8::new(config.jpeg_quality)),
            config,
            config_path: AppConfig::config_path(),
            overlay,
            session: None,
            pending_host_rx: None,
            pending_host_abort: None,
            pending_join_rx: None,
            pending_join_abort: None,
            pending_pick_rx: None,
            pending_swf_dl_rx: None,
            pending_swf_dl_abort: None,
            host_encoded_rx: None,
            host_audio_tap: None,
            host_audio_rx: None,
            guest_last_seq: None,
            guest_mask: BvnInputMask::empty(),
            guest_last_seen_ms: None,
            guest_input_seq: 0,
            guest_encode_tx: None,
            guest_decoded_rx: None,
            latest_remote_frame: None,
            remote_audio: None,
        }
    }

    pub fn attach_host_audio_tap(&mut self, tap: AudioTap) {
        self.host_audio_tap = Some(tap);
    }

    pub fn has_remote_audio(&self) -> bool {
        self.remote_audio.is_some()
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

    pub fn is_guest_viewing(&self) -> bool {
        matches!(self.overlay.phase, OverlayPhase::GuestViewing)
    }

    pub fn is_hosting_streaming(&self) -> bool {
        matches!(self.overlay.phase, OverlayPhase::HostingStreaming)
    }

    pub fn take_latest_remote_frame(&mut self) -> Option<(Vec<u8>, u16, u16)> {
        self.latest_remote_frame.take()
    }

    pub fn set_config_path(&mut self, path: Option<PathBuf>) {
        self.config_path = path;
    }

    pub fn save_config(&self) {
        if let Some(path) = &self.config_path
            && let Err(err) = self.config.save_to(path)
        {
            tracing::warn!(path = %path.display(), error = %err, "failed to save config");
        }
    }

    pub fn load_local_swf(&mut self, path: &Path) -> Result<(), String> {
        self.cancel_swf_download();
        let bytes = std::fs::read(path).map_err(|e| format!("failed to read SWF: {e}"))?;
        self.runtime
            .load_swf(&bytes, RuntimeMode::Offline)
            .map_err(|e| e.to_string())?;
        tracing::info!(
            path = %path.display(),
            bytes = bytes.len(),
            quality = ?self.config.render_quality,
            "loaded local game.swf"
        );
        self.swf_bytes = Some(bytes);
        self.config.last_swf_path =
            Some(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        self.save_config();
        self.overlay.error_message = None;
        self.overlay.menu_open = false;
        Ok(())
    }

    pub fn start_auto_download_swf(&mut self) {
        if self.has_swf() || self.pending_swf_dl_rx.is_some() {
            return;
        }
        let dest = match crate::assets::cache_swf_path() {
            Ok(p) => p,
            Err(err) => {
                self.overlay.error_message = Some(err.to_string());
                return;
            }
        };
        tracing::info!(dest = %dest.display(), "starting automatic game.swf download");
        self.overlay.error_message = None;
        self.overlay.swf_download_progress = Some((0, crate::assets::DEFAULT_SWF_SIZE));

        let (tx, rx) = bounded(16);
        let handle = self.tokio_rt.spawn(async move {
            let tx_prog = tx.clone();
            match crate::assets::download_default_swf(&dest, move |downloaded, total| {
                let _ = tx_prog.try_send(PendingSwfDownloadEvent::Progress { downloaded, total });
            })
            .await
            {
                Ok(path) => {
                    let _ = tx.send(PendingSwfDownloadEvent::Finished(path));
                }
                Err(err) => {
                    let _ = tx.send(PendingSwfDownloadEvent::Failed(err.to_string()));
                }
            }
        });
        self.pending_swf_dl_rx = Some(rx);
        self.pending_swf_dl_abort = Some(handle.abort_handle());
    }

    fn cancel_swf_download(&mut self) {
        if let Some(abort) = self.pending_swf_dl_abort.take() {
            abort.abort();
            tracing::info!("cancelled automatic game.swf download");
        }
        self.pending_swf_dl_rx = None;
        self.overlay.swf_download_progress = None;
    }

    pub fn handle_action(&mut self, action: OverlayAction) {
        match action {
            OverlayAction::PlayOffline => {
                self.teardown_session(None);
                self.overlay.menu_open = false;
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

                self.cancel_swf_download();
                self.teardown_session(None);
                self.overlay.error_message = None;
                self.overlay.phase = OverlayPhase::Joining;
                tracing::info!("joining P2P room...");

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
            OverlayAction::SetJpegQuality(q) => {
                self.config.jpeg_quality = q;
                self.config.clamp();
                self.overlay.jpeg_quality = self.config.jpeg_quality;
                self.jpeg_quality_atomic
                    .store(self.config.jpeg_quality, Ordering::Relaxed);
                self.save_config();
            }
            OverlayAction::SetRenderQuality(q) => {
                self.config.render_quality = q;
                self.overlay.render_quality = q;
                self.runtime.set_quality(q);
                self.save_config();
                tracing::info!(quality = ?q, "updated stage render quality");
            }
            OverlayAction::UpdateP1Binding(act, key) => {
                self.config.p1_bindings.set_key_for(act, key);
                self.save_config();
            }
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
            OverlayAction::DownloadSwf => {
                self.start_auto_download_swf();
            }
            OverlayAction::CancelSwfDownload => {
                self.cancel_swf_download();
            }
        }
    }

    /// Advances networking & streaming for one 60 Hz tick. Returns `(p1, p2)`
    /// masks when Host is actively running the local `GameRuntime` in Host-Stream mode.
    pub fn step(&mut self, local_mask: BvnInputMask, now_ms: u64) -> Option<(BvnInputMask, BvnInputMask)> {
        self.poll_pending_file_picker();
        self.poll_pending_swf_download();
        self.poll_pending_connections();
        self.drain_session_events(now_ms);

        match self.overlay.phase {
            OverlayPhase::HostingStreaming => {
                if let Some(rx) = &self.host_encoded_rx
                    && let Some(sess) = &self.session
                {
                    while let Ok(pkt) = rx.try_recv() {
                        let _ = sess.try_send(NetCommand::SendVideoFrame(pkt));
                    }
                }
                if let Some(rx) = &self.host_audio_rx
                    && let Some(sess) = &self.session
                {
                    while let Ok(chunk) = rx.try_recv() {
                        let _ = sess.try_send(NetCommand::SendAudioChunk(chunk));
                    }
                }

                // Clear held guest buttons if Guest stopped sending inputs for > 5 seconds.
                if let Some(last_seen) = self.guest_last_seen_ms
                    && now_ms.saturating_sub(last_seen) >= GUEST_INPUT_TIMEOUT_MS
                {
                    self.guest_mask = BvnInputMask::empty();
                }

                let p2 = self.guest_mask;
                self.runtime.apply_player_inputs(local_mask, p2);
                self.runtime.tick_fixed();
                Some((local_mask, p2))
            }
            OverlayPhase::GuestViewing => {
                if let Some(sess) = &self.session {
                    let pkt = GuestInputDatagram {
                        seq: self.guest_input_seq,
                        mask: local_mask.bits(),
                    };
                    self.guest_input_seq = self.guest_input_seq.wrapping_add(1);
                    let _ = sess.try_send(NetCommand::SendGuestInput(pkt));
                }

                if let Some(rx) = &self.guest_decoded_rx {
                    let mut newest = None;
                    while let Ok(frame) = rx.try_recv() {
                        newest = Some(frame);
                    }
                    if let Some(frame) = newest {
                        self.latest_remote_frame = Some(frame);
                        self.overlay.waiting_for_video = false;
                    }
                }
                None
            }
            _ => None,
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

    fn poll_pending_swf_download(&mut self) {
        let events: Vec<PendingSwfDownloadEvent> = self
            .pending_swf_dl_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        if events.is_empty() {
            return;
        }

        let mut finished_path = None;
        let mut failed_err = None;
        for ev in events {
            match ev {
                PendingSwfDownloadEvent::Progress { downloaded, total } => {
                    self.overlay.swf_download_progress = Some((downloaded, total));
                }
                PendingSwfDownloadEvent::Finished(path) => {
                    finished_path = Some(path);
                }
                PendingSwfDownloadEvent::Failed(err) => {
                    failed_err = Some(err);
                }
            }
        }

        if let Some(path) = finished_path {
            self.pending_swf_dl_rx = None;
            self.pending_swf_dl_abort = None;
            self.overlay.swf_download_progress = None;
            if let Err(err) = self.load_local_swf(&path) {
                self.overlay.error_message = Some(err);
                self.overlay.menu_open = true;
            }
        } else if let Some(err) = failed_err {
            tracing::warn!(error = %err, "automatic game.swf download failed");
            self.pending_swf_dl_rx = None;
            self.pending_swf_dl_abort = None;
            self.overlay.swf_download_progress = None;
            self.overlay.error_message = Some(format!("Auto-download failed: {err}"));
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
                    tracing::info!("P2P host room bound and waiting for guest");
                    self.overlay.phase = OverlayPhase::HostingWaiting { ticket };
                }
                PendingHostEvent::Accepted(sess) => {
                    let _ = sess.try_send(NetCommand::SendControl(ControlMessage::StreamHello {
                        protocol_version: PROTOCOL_VERSION,
                        width: 800,
                        height: 600,
                        fps: HOST_STREAM_FPS,
                        jpeg_quality: self.config.jpeg_quality,
                    }));
                    self.session = Some(sess);
                    self.begin_host_streaming();
                    clear_host = true;
                }
                PendingHostEvent::Failed(err) => {
                    tracing::warn!(error = %err, "P2P connection attempt failed");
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
                    tracing::info!("P2P QUIC transport connected; waiting for StreamHello");
                    self.session = Some(sess);
                    clear_join = true;
                }
                PendingJoinEvent::Failed(err) => {
                    tracing::warn!(error = %err, "P2P connection attempt failed");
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

    fn drain_session_events(&mut self, now_ms: u64) {
        let mut events = Vec::new();
        let mut latest_video: Option<VideoFramePacket> = None;
        let mut audio_chunks = Vec::new();

        if let Some(sess) = &mut self.session {
            while let Some(ev) = sess.try_recv() {
                events.push(ev);
            }
            while let Some(vid) = sess.try_recv_video() {
                latest_video = Some(vid);
            }
            while let Some(aud) = sess.try_recv_audio() {
                audio_chunks.push(aud);
            }
        }

        for ev in events {
            match ev {
                NetEvent::Connected { .. } => {}
                NetEvent::Control(msg) => self.handle_control_message(msg),
                NetEvent::GuestInput(pkt) => {
                    let is_newer = self
                        .guest_last_seq
                        .is_none_or(|prev| pkt.seq.wrapping_sub(prev) < 0x8000_0000);
                    if is_newer {
                        self.guest_last_seq = Some(pkt.seq);
                        self.guest_mask = BvnInputMask::from_bits_truncate(pkt.mask);
                        self.guest_last_seen_ms = Some(now_ms);
                    }
                }
                NetEvent::Telemetry(t) => {
                    if t.path_kind != self.overlay.telemetry.path_kind {
                        tracing::info!(path = ?t.path_kind, rtt_ms = t.rtt_ms, "P2P path updated");
                    }
                    self.overlay.telemetry = t;
                }
                NetEvent::Disconnected(reason) => {
                    self.teardown_session(Some(reason));
                    return;
                }
                NetEvent::Input(_)
                | NetEvent::SwfProgress { .. }
                | NetEvent::SwfReady { .. }
                | NetEvent::SwfTransferFailed(_) => {}
            }
        }

        if let Some(vid) = latest_video
            && let Some(tx) = &self.guest_encode_tx
        {
            let _ = tx.try_send(vid);
        }

        if !audio_chunks.is_empty()
            && let Some(player) = &self.remote_audio
        {
            for chunk in &audio_chunks {
                player.push_chunk(chunk);
            }
        }
    }

    fn handle_control_message(&mut self, msg: ControlMessage) {
        match msg {
            ControlMessage::StreamHello {
                protocol_version, ..
            } => {
                if protocol_version != PROTOCOL_VERSION {
                    self.teardown_session(Some(format!(
                        "protocol version mismatch (peer {protocol_version}, local {PROTOCOL_VERSION})"
                    )));
                    return;
                }
                if let Some(sess) = &self.session {
                    let _ = sess.try_send(NetCommand::SendControl(ControlMessage::StreamReady));
                }
                self.begin_guest_viewing();
            }
            ControlMessage::StreamReady => {}
            ControlMessage::Disconnect { reason } => {
                self.teardown_session(Some(reason));
            }
            ControlMessage::Hello { .. }
            | ControlMessage::SwfOffer { .. }
            | ControlMessage::SwfRequest
            | ControlMessage::SwfAccept
            | ControlMessage::SessionStart { .. }
            | ControlMessage::SyncChecksum { .. }
            | ControlMessage::ResyncRequest => {}
        }
    }

    fn begin_host_streaming(&mut self) {
        let (cap_tx, cap_rx) = bounded::<(Vec<u8>, u16, u16)>(2);
        let (enc_tx, enc_rx) = bounded::<VideoFramePacket>(4);
        let quality_atomic = Arc::clone(&self.jpeg_quality_atomic);

        std::thread::Builder::new()
            .name("bvn-host-jpeg-enc".into())
            .spawn(move || {
                let min_interval = Duration::from_millis(1000 / HOST_STREAM_FPS as u64);
                let mut last_sent = std::time::Instant::now() - min_interval;
                let mut seq: u32 = 0;

                while let Ok((mut rgba, mut w, mut h)) = cap_rx.recv() {
                    // Drain any queued newer capture so we only encode the freshest frame.
                    while let Ok((newer_rgba, nw, nh)) = cap_rx.try_recv() {
                        rgba = newer_rgba;
                        w = nw;
                        h = nh;
                    }
                    let now = std::time::Instant::now();
                    if now.duration_since(last_sent) < min_interval {
                        continue;
                    }
                    last_sent = now;
                    let quality = quality_atomic.load(Ordering::Relaxed);
                    if let Ok(jpeg) = encode_rgba_jpeg(&rgba, w, h, quality) {
                        let pkt = VideoFramePacket {
                            seq,
                            width: w,
                            height: h,
                            jpeg,
                        };
                        seq = seq.wrapping_add(1);
                        let _ = enc_tx.try_send(pkt);
                    }
                }
            })
            .ok();

        self.runtime.enable_frame_capture(Some(cap_tx));
        self.host_encoded_rx = Some(enc_rx);

        if let Some(tap) = &self.host_audio_tap {
            let (aud_tx, aud_rx) = bounded::<AudioChunkPacket>(32);
            if let Ok(mut guard) = tap.lock() {
                *guard = Some(aud_tx);
            }
            self.host_audio_rx = Some(aud_rx);
        }

        self.guest_last_seq = None;
        self.guest_mask = BvnInputMask::empty();
        self.guest_last_seen_ms = None;
        self.overlay.phase = OverlayPhase::HostingStreaming;
        self.overlay.menu_open = false;
        self.overlay.error_message = None;
        tracing::info!(
            fps = HOST_STREAM_FPS,
            jpeg_quality = self.config.jpeg_quality,
            "host P2P streaming started"
        );
    }

    fn begin_guest_viewing(&mut self) {
        let (raw_tx, raw_rx) = bounded::<VideoFramePacket>(4);
        let (dec_tx, dec_rx) = bounded::<(Vec<u8>, u16, u16)>(2);

        std::thread::Builder::new()
            .name("bvn-guest-jpeg-dec".into())
            .spawn(move || {
                let mut last_seq: Option<u32> = None;
                while let Ok(mut pkt) = raw_rx.recv() {
                    while let Ok(newer) = raw_rx.try_recv() {
                        pkt = newer;
                    }
                    let is_newer =
                        last_seq.is_none_or(|prev| pkt.seq.wrapping_sub(prev) < 0x8000_0000);
                    if !is_newer {
                        continue;
                    }
                    last_seq = Some(pkt.seq);
                    if let Ok(decoded) = decode_jpeg_rgba(&pkt.jpeg) {
                        let _ = dec_tx.try_send(decoded);
                    }
                }
            })
            .ok();

        self.guest_input_seq = 0;
        self.guest_encode_tx = Some(raw_tx);
        self.guest_decoded_rx = Some(dec_rx);
        self.latest_remote_frame = None;
        if self.remote_audio.is_none() {
            match RemoteAudioPlayer::new() {
                Ok(player) => self.remote_audio = Some(player),
                Err(err) => tracing::warn!("remote audio init skipped: {err}"),
            }
        } else if let Some(audio) = &self.remote_audio {
            audio.clear();
        }
        self.overlay.phase = OverlayPhase::GuestViewing;
        self.overlay.waiting_for_video = true;
        self.overlay.menu_open = false;
        self.overlay.error_message = None;
        tracing::info!("guest P2P stream viewer started");
    }

    fn teardown_session(&mut self, error: Option<String>) {
        if self.session.is_some()
            || !matches!(self.overlay.phase, OverlayPhase::Offline)
        {
            tracing::info!(
                reason = error.as_deref().unwrap_or("disconnect"),
                "tearing down P2P session"
            );
        }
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
        self.runtime.enable_frame_capture(None);
        if let Some(tap) = &self.host_audio_tap
            && let Ok(mut guard) = tap.lock()
        {
            *guard = None;
        }
        self.remote_audio = None;
        self.pending_host_rx = None;
        self.pending_join_rx = None;
        self.host_encoded_rx = None;
        self.host_audio_rx = None;
        self.guest_encode_tx = None;
        self.guest_decoded_rx = None;
        self.latest_remote_frame = None;
        self.guest_last_seq = None;
        self.guest_mask = BvnInputMask::empty();
        self.guest_last_seen_ms = None;
        self.runtime.release_all_inputs();
        self.overlay.phase = OverlayPhase::Offline;
        self.overlay.waiting_for_video = false;
        if let Some(err) = error {
            self.overlay.error_message = Some(err);
            self.overlay.menu_open = true;
        }
    }
}

impl<R: GameRuntime> Drop for OnlineController<R> {
    fn drop(&mut self) {
        if let Some(abort) = self.pending_swf_dl_abort.take() {
            abort.abort();
        }
        if let Some(abort) = self.pending_host_abort.take() {
            abort.abort();
        }
        if let Some(abort) = self.pending_join_abort.take() {
            abort.abort();
        }
    }
}
