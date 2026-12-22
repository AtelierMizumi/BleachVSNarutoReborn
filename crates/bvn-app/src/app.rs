use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use bvn_net::{NetCommand, NetEvent, NetworkTelemetry, P2pClient, P2pHost, PeerSession, validate_ticket};
use bvn_protocol::{
    AudioChunkPacket, BvnInputMask, ControlMessage, GUEST_INPUT_HISTORY_LEN, GuestInputDatagram,
    PROTOCOL_VERSION, VideoFramePacket,
};
use bvn_runtime::stream_codec::{decode_jpeg_rgba, encode_rgba_jpeg_into};
use bvn_runtime::{
    AudioTap, GameRuntime, InputRemapper, KeyBindingSet, KeyEventDiff, LogicalKey,
    RemoteAudioPlayer, RuntimeMode,
};
use crossbeam_channel::{Receiver, bounded};
use tokio::task::AbortHandle;

use crate::config::{AppConfig, HudMode};
use crate::overlay::{OverlayAction, OverlayPhase, OverlayState, StreamHealth, StreamStats};

const GUEST_INPUT_TIMEOUT_MS: u64 = 5000;
const MIN_ADAPTIVE_JPEG_QUALITY: u8 = 52;
const ADAPTIVE_STEP_DOWN: u8 = 8;
const ADAPTIVE_STEP_UP: u8 = 4;
const ADAPTIVE_DOWN_COOLDOWN_MS: u64 = 1000;
const ADAPTIVE_UP_HOLD_MS: u64 = 3000;

/// Smoothly adjusts effective JPEG quality downward under RTT spikes, packet loss,
/// or backpressure drops, then recovers gradually once the link stays healthy.
#[derive(Debug, Clone)]
pub struct AdaptiveQualityController {
    effective: u8,
    last_change_ms: u64,
    healthy_since_ms: Option<u64>,
}

impl AdaptiveQualityController {
    pub const fn new(base_quality: u8) -> Self {
        Self {
            effective: base_quality,
            last_change_ms: 0,
            healthy_since_ms: None,
        }
    }

    pub const fn effective_quality(&self) -> u8 {
        self.effective
    }

    pub fn reset(&mut self, base_quality: u8) {
        self.effective = base_quality;
        self.last_change_ms = 0;
        self.healthy_since_ms = None;
    }

    pub fn update(
        &mut self,
        base_quality: u8,
        enabled: bool,
        telemetry: &NetworkTelemetry,
        dropped_delta: u64,
        now_ms: u64,
    ) -> u8 {
        if !enabled {
            self.effective = base_quality;
            self.healthy_since_ms = None;
            return self.effective;
        }
        if self.effective > base_quality {
            self.effective = base_quality;
        }

        let congested = telemetry.rtt_ms > 100
            || telemetry.loss_permille >= 20
            || telemetry.jitter_ms > 25
            || dropped_delta >= 2;
        if congested {
            self.healthy_since_ms = None;
            if now_ms.saturating_sub(self.last_change_ms) >= ADAPTIVE_DOWN_COOLDOWN_MS {
                let floor = MIN_ADAPTIVE_JPEG_QUALITY.min(base_quality);
                let next = self.effective.saturating_sub(ADAPTIVE_STEP_DOWN).max(floor);
                if next != self.effective {
                    self.effective = next;
                    self.last_change_ms = now_ms;
                }
            }
            return self.effective;
        }

        let healthy = telemetry.rtt_ms <= 60
            && telemetry.loss_permille < 5
            && telemetry.jitter_ms <= 10
            && dropped_delta == 0;
        if healthy && self.effective < base_quality {
            let since = *self.healthy_since_ms.get_or_insert(now_ms);
            if now_ms.saturating_sub(since) >= ADAPTIVE_UP_HOLD_MS
                && now_ms.saturating_sub(self.last_change_ms) >= ADAPTIVE_DOWN_COOLDOWN_MS
            {
                self.effective = self.effective.saturating_add(ADAPTIVE_STEP_UP).min(base_quality);
                self.last_change_ms = now_ms;
                self.healthy_since_ms = Some(now_ms);
            }
        } else if !healthy {
            self.healthy_since_ms = None;
        }

        self.effective
    }
}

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

struct EncodedVideoFrame {
    pkt: VideoFramePacket,
    encode_ms: f32,
    skipped: u64,
}

struct DecodedVideoFrame {
    rgba: Vec<u8>,
    width: u16,
    height: u16,
    jpeg_bytes: usize,
    decode_ms: f32,
    dropped: u64,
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
    stream_fps_atomic: Arc<AtomicU8>,
    adaptive_quality: AdaptiveQualityController,
    prev_host_drops: u64,
    host_encoded_rx: Option<Receiver<EncodedVideoFrame>>,
    host_audio_tap: Option<AudioTap>,
    host_audio_rx: Option<Receiver<AudioChunkPacket>>,
    guest_last_seq: Option<u32>,
    guest_mask: BvnInputMask,
    guest_pending_recovered_actions: BvnInputMask,
    guest_last_seen_ms: Option<u64>,

    // Guest viewing state
    guest_input_seq: u32,
    guest_input_history: [u16; GUEST_INPUT_HISTORY_LEN],
    guest_last_sent_mask: BvnInputMask,
    guest_net_dropped_frames: u64,
    guest_encode_tx: Option<crossbeam_channel::Sender<VideoFramePacket>>,
    guest_decoded_rx: Option<Receiver<DecodedVideoFrame>>,
    latest_remote_frame: Option<(Vec<u8>, u16, u16)>,
    remote_audio: Option<RemoteAudioPlayer>,

    // Rolling stream telemetry state
    stream_window_start_ms: Option<u64>,
    stream_window_frames: u32,
    stream_window_bytes: u64,
    stream_window_codec_ms: f32,
    stream_encoder_drops: u64,
    guest_last_frame_ms: Option<u64>,
    guest_prev_interval_ms: Option<f32>,
    guest_frame_jitter_ms: f32,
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
        let (stage_w, stage_h) = config.stream_resolution.dimensions();
        runtime.set_viewport_size(stage_w, stage_h);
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
            config.auto_adaptive_quality,
            config.render_quality,
            config.stream_resolution,
            config.stream_fps,
            config.hud_mode,
            menu_open,
        );
        overlay.error_message = startup_err;

        Self {
            tokio_rt,
            runtime,
            swf_bytes,
            jpeg_quality_atomic: Arc::new(AtomicU8::new(config.jpeg_quality)),
            stream_fps_atomic: Arc::new(AtomicU8::new(config.stream_fps)),
            adaptive_quality: AdaptiveQualityController::new(config.jpeg_quality),
            prev_host_drops: 0,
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
            guest_pending_recovered_actions: BvnInputMask::empty(),
            guest_last_seen_ms: None,
            guest_input_seq: 0,
            guest_input_history: [0; GUEST_INPUT_HISTORY_LEN],
            guest_last_sent_mask: BvnInputMask::empty(),
            guest_net_dropped_frames: 0,
            guest_encode_tx: None,
            guest_decoded_rx: None,
            latest_remote_frame: None,
            remote_audio: None,
            stream_window_start_ms: None,
            stream_window_frames: 0,
            stream_window_bytes: 0,
            stream_window_codec_ms: 0.0,
            stream_encoder_drops: 0,
            guest_last_frame_ms: None,
            guest_prev_interval_ms: None,
            guest_frame_jitter_ms: 0.0,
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
                self.adaptive_quality.reset(self.config.jpeg_quality);
                self.overlay.effective_jpeg_quality = self.config.jpeg_quality;
                self.jpeg_quality_atomic
                    .store(self.config.jpeg_quality, Ordering::Relaxed);
                self.save_config();
            }
            OverlayAction::SetStreamPreset(preset) => {
                self.config.apply_preset(preset);
                self.config.clamp();
                self.overlay.stream_resolution = self.config.stream_resolution;
                self.overlay.stream_fps = self.config.stream_fps;
                self.overlay.jpeg_quality = self.config.jpeg_quality;
                self.adaptive_quality.reset(self.config.jpeg_quality);
                self.overlay.effective_jpeg_quality = self.config.jpeg_quality;
                self.jpeg_quality_atomic
                    .store(self.config.jpeg_quality, Ordering::Relaxed);
                self.stream_fps_atomic
                    .store(self.config.stream_fps, Ordering::Relaxed);
                let (w, h) = self.config.stream_resolution.dimensions();
                self.runtime.set_viewport_size(w, h);
                self.save_config();
                tracing::info!(preset = ?preset, width = w, height = h, fps = self.config.stream_fps, q = self.config.jpeg_quality, "applied stream preset");
            }
            OverlayAction::SetAdaptiveQuality(enabled) => {
                self.config.auto_adaptive_quality = enabled;
                self.overlay.auto_adaptive_quality = enabled;
                if !enabled {
                    self.adaptive_quality.reset(self.config.jpeg_quality);
                    self.overlay.effective_jpeg_quality = self.config.jpeg_quality;
                    self.jpeg_quality_atomic
                        .store(self.config.jpeg_quality, Ordering::Relaxed);
                }
                self.save_config();
            }
            OverlayAction::SetHudMode(mode) => {
                self.config.set_hud_mode(mode);
                self.overlay.hud_mode = mode;
                self.overlay.show_hud = mode != HudMode::Off;
                self.save_config();
            }
            OverlayAction::ResetP1Bindings => {
                self.config.p1_bindings = KeyBindingSet::default_p1();
                self.save_config();
            }
            OverlayAction::SetRenderQuality(q) => {
                self.config.render_quality = q;
                self.overlay.render_quality = q;
                self.runtime.set_quality(q);
                self.save_config();
                tracing::info!(quality = ?q, "updated stage render quality");
            }
            OverlayAction::SetStreamResolution(res) => {
                self.config.stream_resolution = res;
                self.overlay.stream_resolution = res;
                let (w, h) = res.dimensions();
                self.runtime.set_viewport_size(w, h);
                self.save_config();
                tracing::info!(resolution = ?res, width = w, height = h, "updated stream resolution");
            }
            OverlayAction::SetStreamFps(fps) => {
                self.config.stream_fps = if fps <= 30 { 30 } else { 60 };
                self.overlay.stream_fps = self.config.stream_fps;
                self.stream_fps_atomic
                    .store(self.config.stream_fps, Ordering::Relaxed);
                self.save_config();
                tracing::info!(fps = self.config.stream_fps, "updated stream FPS cap");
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

    /// Immediately dispatches a Guest input edge datagram over QUIC (zero tick-wait latency)
    /// and rolls the previous mask into the 4-entry loss-recovery history.
    pub fn flush_guest_input_immediate(&mut self, local_mask: BvnInputMask) {
        if !self.is_guest_viewing() {
            return;
        }
        self.send_guest_input_packet(local_mask);
    }

    fn send_guest_input_packet(&mut self, local_mask: BvnInputMask) {
        let Some(sess) = &self.session else {
            return;
        };
        let pkt = GuestInputDatagram::new(
            self.guest_input_seq,
            local_mask.bits(),
            self.guest_input_history,
        );
        self.guest_input_history.rotate_right(1);
        self.guest_input_history[0] = local_mask.bits();
        self.guest_last_sent_mask = local_mask;
        self.guest_input_seq = self.guest_input_seq.wrapping_add(1);
        let _ = sess.try_send(NetCommand::SendGuestInput(pkt));
    }

    /// Flushes freshly encoded Host frames or newly decoded Guest frames immediately
    /// before presentation so frames never stall waiting up to 16.7 ms for the next tick.
    pub fn poll_media_queues(&mut self, now_ms: u64) {
        match self.overlay.phase {
            OverlayPhase::HostingStreaming => {
                self.flush_host_encoded_video();
                self.flush_host_audio();
            }
            OverlayPhase::GuestViewing => {
                self.flush_guest_decoded_video(now_ms);
            }
            _ => {}
        }
    }

    fn flush_host_encoded_video(&mut self) {
        if let Some(rx) = &self.host_encoded_rx
            && let Some(sess) = &self.session
        {
            while let Ok(encoded) = rx.try_recv() {
                self.overlay.stream_stats.width = encoded.pkt.width;
                self.overlay.stream_stats.height = encoded.pkt.height;
                self.overlay.stream_stats.frames_total += 1;
                self.stream_encoder_drops += encoded.skipped;
                self.stream_window_frames += 1;
                self.stream_window_bytes += encoded.pkt.jpeg.len() as u64;
                self.stream_window_codec_ms += encoded.encode_ms;
                let _ = sess.try_send(NetCommand::SendVideoFrame(encoded.pkt));
            }
        }
    }

    fn flush_host_audio(&mut self) {
        if let Some(rx) = &self.host_audio_rx
            && let Some(sess) = &self.session
        {
            while let Ok(chunk) = rx.try_recv() {
                let _ = sess.try_send(NetCommand::SendAudioChunk(chunk));
            }
        }
    }

    fn flush_guest_decoded_video(&mut self, now_ms: u64) {
        if let Some(rx) = &self.guest_decoded_rx {
            let mut newest = None;
            while let Ok(frame) = rx.try_recv() {
                self.overlay.stream_stats.width = frame.width;
                self.overlay.stream_stats.height = frame.height;
                self.overlay.stream_stats.frames_total += 1;
                self.overlay.stream_stats.dropped_frames +=
                    frame.dropped + std::mem::take(&mut self.guest_net_dropped_frames);
                self.stream_window_frames += 1;
                self.stream_window_bytes += frame.jpeg_bytes as u64;
                self.stream_window_codec_ms += frame.decode_ms;

                if let Some(prev_ms) = self.guest_last_frame_ms {
                    let interval_ms = now_ms.saturating_sub(prev_ms) as f32;
                    if let Some(prev_int) = self.guest_prev_interval_ms {
                        self.guest_frame_jitter_ms = self.guest_frame_jitter_ms * 0.75
                            + (interval_ms - prev_int).abs() * 0.25;
                    }
                    self.guest_prev_interval_ms = Some(interval_ms);
                }
                self.guest_last_frame_ms = Some(now_ms);
                newest = Some((frame.rgba, frame.width, frame.height));
            }
            if let Some(frame) = newest {
                self.latest_remote_frame = Some(frame);
                self.overlay.waiting_for_video = false;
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
                self.flush_host_encoded_video();
                self.flush_host_audio();

                // Clear held guest buttons if Guest stopped sending inputs for > 5 seconds.
                if let Some(last_seen) = self.guest_last_seen_ms
                    && now_ms.saturating_sub(last_seen) >= GUEST_INPUT_TIMEOUT_MS
                {
                    self.guest_mask = BvnInputMask::empty();
                    self.guest_pending_recovered_actions = BvnInputMask::empty();
                }

                self.update_stream_metrics(now_ms, false);

                let recovered = self.guest_pending_recovered_actions;
                self.guest_pending_recovered_actions = BvnInputMask::empty();
                let p2 = BvnInputMask::from_bits_truncate(self.guest_mask.bits() | recovered.bits());
                self.runtime.apply_player_inputs(local_mask, p2);
                self.runtime.tick_fixed();
                Some((local_mask, p2))
            }
            OverlayPhase::GuestViewing => {
                self.send_guest_input_packet(local_mask);
                self.flush_guest_decoded_video(now_ms);
                self.update_stream_metrics(now_ms, true);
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
                    let (w, h) = self.config.stream_resolution.dimensions();
                    let _ = sess.try_send(NetCommand::SendControl(ControlMessage::StreamHello {
                        protocol_version: PROTOCOL_VERSION,
                        width: w as u16,
                        height: h as u16,
                        fps: self.config.stream_fps,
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
                if latest_video.is_some() {
                    self.guest_net_dropped_frames += 1;
                }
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
                        if let Some(prev) = self.guest_last_seq {
                            let recovered = pkt.missed_action_bits_since(prev);
                            self.guest_pending_recovered_actions =
                                BvnInputMask::from_bits_truncate(
                                    self.guest_pending_recovered_actions.bits() | recovered.bits(),
                                );
                        }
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
                    let is_guest = self.is_guest_viewing();
                    self.overlay.stream_health =
                        StreamHealth::evaluate(&self.overlay.telemetry, &self.overlay.stream_stats, is_guest);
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

    fn reset_stream_stats(&mut self) {
        self.stream_window_start_ms = None;
        self.stream_window_frames = 0;
        self.stream_window_bytes = 0;
        self.stream_window_codec_ms = 0.0;
        self.stream_encoder_drops = 0;
        self.guest_last_frame_ms = None;
        self.guest_prev_interval_ms = None;
        self.guest_frame_jitter_ms = 0.0;
        self.overlay.stream_stats = StreamStats::default();
        self.overlay.stream_health = StreamHealth::Good;
    }

    fn update_stream_metrics(&mut self, now_ms: u64, is_guest: bool) {
        let start = *self.stream_window_start_ms.get_or_insert(now_ms);
        let elapsed_ms = now_ms.saturating_sub(start);

        if elapsed_ms >= 500 {
            if self.stream_window_frames > 0 {
                let secs = elapsed_ms as f32 / 1000.0;
                self.overlay.stream_stats.stream_fps = self.stream_window_frames as f32 / secs;
                self.overlay.stream_stats.bitrate_kbps =
                    ((self.stream_window_bytes.saturating_mul(8)) / elapsed_ms.max(1)) as u32;
                self.overlay.stream_stats.codec_ms =
                    self.stream_window_codec_ms / self.stream_window_frames as f32;
                self.stream_window_frames = 0;
                self.stream_window_bytes = 0;
                self.stream_window_codec_ms = 0.0;
            } else {
                self.overlay.stream_stats.stream_fps = 0.0;
                self.overlay.stream_stats.bitrate_kbps = 0;
            }
            self.stream_window_start_ms = Some(now_ms);
        } else if self.stream_window_frames > 0 && self.overlay.stream_stats.codec_ms == 0.0 {
            self.overlay.stream_stats.codec_ms =
                self.stream_window_codec_ms / self.stream_window_frames as f32;
        }

        self.overlay.stream_stats.est_latency_ms =
            self.overlay.telemetry.rtt_ms / 2 + self.overlay.stream_stats.codec_ms.round() as u32;

        if is_guest {
            self.overlay.stream_stats.stall_ms = self
                .guest_last_frame_ms
                .map(|last| now_ms.saturating_sub(last) as u32)
                .unwrap_or(0);
            self.overlay.stream_stats.frame_jitter_ms = self.guest_frame_jitter_ms;
        } else {
            let total_drops =
                self.stream_encoder_drops + self.overlay.telemetry.video_dropped_backpressure;
            let drop_delta = total_drops.saturating_sub(self.prev_host_drops);
            self.prev_host_drops = total_drops;
            self.overlay.stream_stats.dropped_frames = total_drops;
            let effective_q = self.adaptive_quality.update(
                self.config.jpeg_quality,
                self.config.auto_adaptive_quality,
                &self.overlay.telemetry,
                drop_delta,
                now_ms,
            );
            if effective_q != self.overlay.effective_jpeg_quality {
                self.overlay.effective_jpeg_quality = effective_q;
                self.jpeg_quality_atomic
                    .store(effective_q, Ordering::Relaxed);
            }
            self.overlay.stream_stats.stall_ms = self
                .guest_last_seen_ms
                .map(|last| now_ms.saturating_sub(last) as u32)
                .unwrap_or(0);
        }

        self.overlay.stream_health = StreamHealth::evaluate(
            &self.overlay.telemetry,
            &self.overlay.stream_stats,
            is_guest,
        );
    }

    fn begin_host_streaming(&mut self) {
        self.reset_stream_stats();
        let (cap_tx, cap_rx) = bounded::<(Vec<u8>, u16, u16)>(2);
        let (enc_tx, enc_rx) = bounded::<EncodedVideoFrame>(4);
        let quality_atomic = Arc::clone(&self.jpeg_quality_atomic);
        let fps_atomic = Arc::clone(&self.stream_fps_atomic);

        std::thread::Builder::new()
            .name("bvn-host-jpeg-enc".into())
            .spawn(move || {
                let mut last_sent = std::time::Instant::now() - Duration::from_secs(1);
                let mut seq: u32 = 0;
                let mut skipped: u64 = 0;
                let mut jpeg_buf: Vec<u8> = Vec::with_capacity(64 * 1024);

                while let Ok((mut rgba, mut w, mut h)) = cap_rx.recv() {
                    // Drain any queued newer capture so we only encode the freshest frame.
                    while let Ok((newer_rgba, nw, nh)) = cap_rx.try_recv() {
                        rgba = newer_rgba;
                        w = nw;
                        h = nh;
                        skipped += 1;
                    }
                    let target_fps = fps_atomic.load(Ordering::Relaxed).max(1) as u64;
                    let min_interval = Duration::from_millis((1000 / target_fps).saturating_sub(3));
                    let now = std::time::Instant::now();
                    if now.duration_since(last_sent) < min_interval {
                        skipped += 1;
                        continue;
                    }
                    last_sent = now;
                    let quality = quality_atomic.load(Ordering::Relaxed);
                    let enc_start = std::time::Instant::now();
                    if encode_rgba_jpeg_into(&rgba, w, h, quality, &mut jpeg_buf).is_ok() {
                        let encode_ms = enc_start.elapsed().as_secs_f32() * 1000.0;
                        let pkt = VideoFramePacket {
                            seq,
                            width: w,
                            height: h,
                            jpeg: jpeg_buf.clone(),
                        };
                        seq = seq.wrapping_add(1);
                        let frame_out = EncodedVideoFrame {
                            pkt,
                            encode_ms,
                            skipped: std::mem::take(&mut skipped),
                        };
                        if enc_tx.try_send(frame_out).is_err() {
                            skipped += 1;
                        }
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
        self.guest_pending_recovered_actions = BvnInputMask::empty();
        self.guest_last_seen_ms = None;
        self.prev_host_drops = 0;
        self.adaptive_quality.reset(self.config.jpeg_quality);
        self.overlay.effective_jpeg_quality = self.config.jpeg_quality;
        self.jpeg_quality_atomic
            .store(self.config.jpeg_quality, Ordering::Relaxed);
        self.overlay.phase = OverlayPhase::HostingStreaming;
        self.overlay.menu_open = false;
        self.overlay.error_message = None;
        let (w, h) = self.config.stream_resolution.dimensions();
        tracing::info!(
            width = w,
            height = h,
            fps = self.config.stream_fps,
            jpeg_quality = self.config.jpeg_quality,
            "host P2P streaming started"
        );
    }

    fn begin_guest_viewing(&mut self) {
        self.reset_stream_stats();
        let (raw_tx, raw_rx) = bounded::<VideoFramePacket>(4);
        let (dec_tx, dec_rx) = bounded::<DecodedVideoFrame>(2);

        std::thread::Builder::new()
            .name("bvn-guest-jpeg-dec".into())
            .spawn(move || {
                let mut last_seq: Option<u32> = None;
                let mut pending_drops: u64 = 0;
                while let Ok(mut pkt) = raw_rx.recv() {
                    while let Ok(newer) = raw_rx.try_recv() {
                        pkt = newer;
                        pending_drops += 1;
                    }
                    let is_newer =
                        last_seq.is_none_or(|prev| pkt.seq.wrapping_sub(prev) < 0x8000_0000);
                    if !is_newer {
                        pending_drops += 1;
                        continue;
                    }
                    if let Some(prev) = last_seq {
                        pending_drops += pkt.seq.wrapping_sub(prev).saturating_sub(1) as u64;
                    }
                    last_seq = Some(pkt.seq);
                    let jpeg_bytes = pkt.jpeg.len();
                    let dec_start = std::time::Instant::now();
                    if let Ok((rgba, width, height)) = decode_jpeg_rgba(&pkt.jpeg) {
                        let decode_ms = dec_start.elapsed().as_secs_f32() * 1000.0;
                        let out = DecodedVideoFrame {
                            rgba,
                            width,
                            height,
                            jpeg_bytes,
                            decode_ms,
                            dropped: std::mem::take(&mut pending_drops),
                        };
                        if dec_tx.try_send(out).is_err() {
                            pending_drops += 1;
                        }
                    }
                }
            })
            .ok();

        self.guest_input_seq = 0;
        self.guest_input_history = [0; GUEST_INPUT_HISTORY_LEN];
        self.guest_last_sent_mask = BvnInputMask::empty();
        self.guest_net_dropped_frames = 0;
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
        self.guest_pending_recovered_actions = BvnInputMask::empty();
        self.guest_last_seen_ms = None;
        self.guest_net_dropped_frames = 0;
        self.prev_host_drops = 0;
        self.adaptive_quality.reset(self.config.jpeg_quality);
        self.overlay.effective_jpeg_quality = self.config.jpeg_quality;
        self.jpeg_quality_atomic
            .store(self.config.jpeg_quality, Ordering::Relaxed);
        self.reset_stream_stats();
        self.overlay.telemetry = bvn_net::NetworkTelemetry::default();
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
