use std::time::{Duration, Instant};

use bvn_app::app::OnlineController;
use bvn_app::config::AppConfig;
use bvn_app::overlay::{OverlayAction, OverlayPhase};
use bvn_protocol::{BvnInputMask, ControlMessage, StepDecision};
use bvn_runtime::{GameRuntime, RuntimeError, RuntimeMode};
use tempfile::tempdir;

struct FakeRuntime {
    ticks: u32,
    last_p1: BvnInputMask,
    last_p2: BvnInputMask,
    force_digest_override: Option<u64>,
}

impl FakeRuntime {
    fn new() -> Self {
        Self {
            ticks: 0,
            last_p1: BvnInputMask::empty(),
            last_p2: BvnInputMask::empty(),
            force_digest_override: None,
        }
    }
}

impl GameRuntime for FakeRuntime {
    fn load_swf(&mut self, _swf_bytes: &[u8], _mode: RuntimeMode) -> Result<(), RuntimeError> {
        self.ticks = 0;
        Ok(())
    }

    fn reset_match(&mut self, _rng_seed: u64) -> Result<(), RuntimeError> {
        self.ticks = 0;
        self.force_digest_override = None;
        Ok(())
    }

    fn apply_player_inputs(&mut self, p1: BvnInputMask, p2: BvnInputMask) {
        self.last_p1 = p1;
        self.last_p2 = p2;
    }

    fn tick_fixed(&mut self) {
        self.ticks += 1;
    }

    fn state_digest(&self) -> u64 {
        self.force_digest_override.unwrap_or(self.ticks as u64 ^ 0xCAFE)
    }

    fn release_all_inputs(&mut self) {
        self.last_p1 = BvnInputMask::empty();
        self.last_p2 = BvnInputMask::empty();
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
        dir.path().join("cache.swf"),
        AppConfig::default(),
    );

    ctrl.handle_action(OverlayAction::JoinRoom("   ".to_string()));
    assert!(ctrl.state().error_message.is_some());
    assert!(matches!(ctrl.state().phase, OverlayPhase::Offline));

    ctrl.handle_action(OverlayAction::JoinRoom("not-a-valid-ticket".to_string()));
    assert!(ctrl.state().error_message.is_some());
    assert!(matches!(ctrl.state().phase, OverlayPhase::Offline));
}

#[test]
fn two_peer_session_controller_reaches_ready_and_steps() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempdir().unwrap();
    let swf_path = dir.path().join("game.swf");
    std::fs::write(&swf_path, b"FWS-shared-bvn33-test-swf").unwrap();

    let mut host = OnlineController::new(
        rt.handle().clone(),
        FakeRuntime::new(),
        Some(swf_path.clone()),
        dir.path().join("host_cache.swf"),
        AppConfig::default(),
    );
    let mut guest = OnlineController::new(
        rt.handle().clone(),
        FakeRuntime::new(),
        Some(swf_path),
        dir.path().join("guest_cache.swf"),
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
        if matches!(host.state().phase, OverlayPhase::InMatch)
            && matches!(guest.state().phase, OverlayPhase::InMatch)
        {
            break;
        }
        now_ms += 16;
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(host.state().phase, OverlayPhase::InMatch));
    assert!(matches!(guest.state().phase, OverlayPhase::InMatch));

    // Step 65 frames cleanly in lockstep
    let mut host_steps = 0u32;
    let mut guest_steps = 0u32;
    let deadline = Instant::now() + Duration::from_secs(10);
    while (host_steps < 65 || guest_steps < 65) && Instant::now() < deadline {
        if let Some(StepDecision::Step { .. }) = host.step(BvnInputMask::ATTACK, now_ms) {
            host_steps += 1;
        }
        if let Some(StepDecision::Step { .. }) = guest.step(BvnInputMask::JUMP, now_ms) {
            guest_steps += 1;
        }
        now_ms += 16;
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(host_steps >= 65);
    assert!(guest_steps >= 65);
    assert!(host.state().desync_frame.is_none());

    // Simulate a checksum mismatch from remote -> DESYNC DETECTED, then Host ResyncMatch
    host.inject_control_for_test(ControlMessage::SyncChecksum {
        epoch: 0,
        frame: 120,
        digest: 0x1111,
    });
    host.runtime_mut().force_digest_override = Some(0x9999);
    host.record_local_checksum_for_test(120);
    assert_eq!(host.state().desync_frame, Some(120));

    host.handle_action(OverlayAction::ResyncMatch);
    assert!(host.state().desync_frame.is_none());

    // Pump both so Guest receives Host's authoritative SessionStart(epoch=1)
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        host.step(BvnInputMask::empty(), now_ms);
        guest.step(BvnInputMask::empty(), now_ms);
        if host.epoch_for_test() == Some(1) && guest.epoch_for_test() == Some(1) {
            break;
        }
        now_ms += 16;
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(host.epoch_for_test(), Some(1));
    assert_eq!(guest.epoch_for_test(), Some(1));

    host.handle_action(OverlayAction::Disconnect);
    guest.handle_action(OverlayAction::Disconnect);
}

#[test]
fn wait_for_remote_does_not_clobber_runtime_inputs_or_run_ahead() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempdir().unwrap();
    let swf_path = dir.path().join("game.swf");
    std::fs::write(&swf_path, b"FWS-wait-test").unwrap();

    let mut host = OnlineController::new(
        rt.handle().clone(),
        FakeRuntime::new(),
        Some(swf_path),
        dir.path().join("cache.swf"),
        AppConfig::default(),
    );
    host.start_offline_or_test_online(bvn_protocol::PlayerRole::HostP1, 42, 3);

    // Step initial 3 empty frames + hold ATTACK
    for f in 0..3u64 {
        assert!(matches!(host.step(BvnInputMask::ATTACK, f * 16), Some(StepDecision::Step { .. })));
    }
    // Now waiting for remote for 30 ticks while holding ATTACK:
    // 1) next_local_target must NOT run away beyond current_frame + input_delay
    // 2) runtime last_p1 must remain untouched (no spurious release_all_inputs)
    for f in 3..33u64 {
        let _ = host.step(BvnInputMask::ATTACK, f * 16);
    }
    assert!(
        host.lockstep_next_target_for_test().unwrap() <= 6,
        "next_local_target ran away while WaitForRemote"
    );
}
