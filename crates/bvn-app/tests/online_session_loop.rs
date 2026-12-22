use std::time::{Duration, Instant};

use bvn_app::app::OnlineController;
use bvn_app::config::AppConfig;
use bvn_app::overlay::{OverlayAction, OverlayPhase};
use bvn_protocol::BvnInputMask;
use bvn_runtime::{FrameCaptureSender, GameRuntime, RuntimeError, RuntimeMode};
use tempfile::tempdir;

struct FakeRuntime {
    last_p1: BvnInputMask,
    last_p2: BvnInputMask,
    capture_slot: std::sync::Mutex<Option<FrameCaptureSender>>,
}

impl FakeRuntime {
    fn new() -> Self {
        Self {
            last_p1: BvnInputMask::empty(),
            last_p2: BvnInputMask::empty(),
            capture_slot: std::sync::Mutex::new(None),
        }
    }

    fn emit_synthetic_frame(&self, w: u16, h: u16) {
        if let Ok(guard) = self.capture_slot.lock()
            && let Some(tx) = guard.as_ref()
        {
            let rgba = vec![128u8; w as usize * h as usize * 4];
            let _ = tx.try_send((rgba, w, h));
        }
    }
}

impl GameRuntime for FakeRuntime {
    fn load_swf(&mut self, _swf_bytes: &[u8], _mode: RuntimeMode) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn reset_match(&mut self, _rng_seed: u64) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn apply_player_inputs(&mut self, p1: BvnInputMask, p2: BvnInputMask) {
        self.last_p1 = p1;
        self.last_p2 = p2;
    }

    fn tick_fixed(&mut self) {}

    fn state_digest(&self) -> u64 {
        0x1234
    }

    fn release_all_inputs(&mut self) {
        self.last_p1 = BvnInputMask::empty();
        self.last_p2 = BvnInputMask::empty();
    }

    fn enable_frame_capture(&self, tx: Option<FrameCaptureSender>) {
        if let Ok(mut guard) = self.capture_slot.lock() {
            *guard = tx;
        }
    }
}

#[test]
fn ui_invalid_ticket_surfaces_error() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempdir().unwrap();
    let swf_path = dir.path().join("game.swf");
    std::fs::write(&swf_path, b"dummy-swf").unwrap();

    let mut ctrl = OnlineController::new(
        rt.handle().clone(),
        FakeRuntime::new(),
        Some(swf_path),
        AppConfig::default(),
    );

    ctrl.handle_action(OverlayAction::JoinRoom("   ".to_string()));
    assert!(ctrl.state().error_message.is_some());
    assert!(matches!(ctrl.state().phase, OverlayPhase::Offline));

    ctrl.handle_action(OverlayAction::JoinRoom("not-a-valid-ticket".to_string()));
    assert!(ctrl.state().error_message.is_some());
    assert!(matches!(ctrl.state().phase, OverlayPhase::Offline));
    assert!(
        !ctrl.has_remote_audio(),
        "RemoteAudioPlayer must not be created eagerly in Offline mode"
    );
}

#[test]
fn host_stream_controller_sends_video_and_receives_guest_input() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempdir().unwrap();
    let host_swf = dir.path().join("game.swf");
    std::fs::write(&host_swf, b"FWS-host-only-swf").unwrap();

    // Host has game.swf; Guest has NO local SWF at all!
    let mut host = OnlineController::new(
        rt.handle().clone(),
        FakeRuntime::new(),
        Some(host_swf),
        AppConfig::default(),
    );
    let mut guest = OnlineController::new(
        rt.handle().clone(),
        FakeRuntime::new(),
        None,
        AppConfig::default(),
    );

    host.handle_action(OverlayAction::HostRoom);
    let deadline = Instant::now() + Duration::from_secs(10);
    let ticket = loop {
        host.step(BvnInputMask::empty(), 0);
        if let OverlayPhase::HostingWaiting { ticket } = &host.state().phase {
            break ticket.clone();
        }
        assert!(Instant::now() < deadline, "timed out waiting for Host ticket");
        std::thread::sleep(Duration::from_millis(10));
    };

    guest.handle_action(OverlayAction::JoinRoom(ticket));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut now_ms = 0u64;
    while Instant::now() < deadline {
        host.step(BvnInputMask::empty(), now_ms);
        guest.step(BvnInputMask::empty(), now_ms);
        if matches!(host.state().phase, OverlayPhase::HostingStreaming)
            && matches!(guest.state().phase, OverlayPhase::GuestViewing)
        {
            break;
        }
        now_ms += 16;
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(host.state().phase, OverlayPhase::HostingStreaming));
    assert!(matches!(guest.state().phase, OverlayPhase::GuestViewing));

    // Host emits a captured 800x600 RGBA frame -> Guest receives & decodes it
    host.runtime().emit_synthetic_frame(800, 600);
    let mut decoded_frame = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        host.step(BvnInputMask::LEFT, now_ms);
        guest.step(BvnInputMask::ATTACK, now_ms);
        if let Some(frame) = guest.take_latest_remote_frame() {
            decoded_frame = Some(frame);
            break;
        }
        now_ms += 16;
        std::thread::sleep(Duration::from_millis(10));
    }
    let (rgba, w, h) = decoded_frame.expect("Guest should receive decoded 800x600 video frame");
    assert_eq!((w, h), (800, 600));
    assert_eq!(rgba.len(), 800 * 600 * 4);

    // Host receives Guest's ATTACK input and applies it to P2 slot
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        host.step(BvnInputMask::LEFT, now_ms);
        guest.step(BvnInputMask::ATTACK, now_ms);
        if host.runtime().last_p2 == BvnInputMask::ATTACK {
            break;
        }
        now_ms += 16;
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(host.runtime().last_p1, BvnInputMask::LEFT);
    assert_eq!(host.runtime().last_p2, BvnInputMask::ATTACK);

    assert!(guest.state().stream_stats.frames_total >= 1);
    assert_eq!(guest.state().stream_stats.width, 800);
    assert_eq!(guest.state().stream_stats.height, 600);
    assert!(host.state().stream_stats.frames_total >= 1);

    host.handle_action(OverlayAction::Disconnect);
    guest.handle_action(OverlayAction::Disconnect);
}

#[test]
fn load_local_swf_persists_last_swf_path_and_closes_menu() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempdir().unwrap();
    let swf_path = dir.path().join("game.swf");
    let cfg_path = dir.path().join("config.toml");
    std::fs::write(&swf_path, b"FWS-dummy").unwrap();

    let mut ctrl = OnlineController::new(
        rt.handle().clone(),
        FakeRuntime::new(),
        None,
        AppConfig::default(),
    );
    ctrl.set_config_path(Some(cfg_path.clone()));

    assert!(ctrl.state().menu_open);
    assert!(!ctrl.has_swf());

    ctrl.load_local_swf(&swf_path).unwrap();

    let canonical = std::fs::canonicalize(&swf_path).unwrap();
    assert!(ctrl.has_swf());
    assert!(!ctrl.state().menu_open);
    assert_eq!(ctrl.config().last_swf_path.as_ref(), Some(&canonical));
    assert_eq!(
        AppConfig::load_from(&cfg_path).unwrap().last_swf_path,
        Some(canonical)
    );
}
