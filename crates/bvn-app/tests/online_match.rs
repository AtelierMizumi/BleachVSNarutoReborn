//! Two controllers play over a real iroh connection with a fake, scriptable game.

use std::time::{Duration, Instant};

use bvn_app::config::AppConfig;
use bvn_app::online::OnlineController;
use bvn_app::overlay::{Notice, OverlayAction, OverlayPhase};
use bvn_protocol::BvnInputMask;
use bvn_runtime::{GameRuntime, RuntimeError, RuntimeMode};
use tempfile::TempDir;

/// Deterministic stand-in: its state is a hash of the seed and every input so far.
#[derive(Default)]
struct FakeGame {
    state: u64,
    pending: (BvnInputMask, BvnInputMask),
    history: Vec<(BvnInputMask, BvnInputMask)>,
    online: bool,
    /// Corrupts the state at this tick, as a nondeterministic game would.
    glitch_at: Option<usize>,
}

impl GameRuntime for FakeGame {
    fn load_swf(&mut self, _bytes: &[u8], mode: RuntimeMode) -> Result<(), RuntimeError> {
        self.history.clear();
        (self.online, self.state) = match mode {
            RuntimeMode::Offline => (false, 0),
            RuntimeMode::Online { rng_seed } => (true, rng_seed),
        };
        Ok(())
    }

    fn reset_match(&mut self, _rng_seed: u64) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn apply_player_inputs(&mut self, p1: BvnInputMask, p2: BvnInputMask) {
        self.pending = (p1, p2);
    }

    fn tick_fixed(&mut self) {
        let input = u64::from(self.pending.0.bits()) << 16 | u64::from(self.pending.1.bits());
        self.state = (self.state ^ input).wrapping_mul(0x0100_0000_01b3).rotate_left(7);
        if self.glitch_at == Some(self.history.len()) {
            self.state ^= 1;
        }
        self.history.push(self.pending);
    }

    fn state_digest(&self) -> u64 {
        self.state
    }

    fn release_all_inputs(&mut self) {}
}

struct Peers {
    host: OnlineController<FakeGame>,
    guest: OnlineController<FakeGame>,
    start: Instant,
    dir: TempDir,
    _tokio: tokio::runtime::Runtime,
}

impl Peers {
    fn connect(host_file: &[u8], guest_file: &[u8]) -> Self {
        let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, file: &[u8]| {
            let home = dir.path().join(name);
            std::fs::create_dir_all(&home).unwrap();
            let swf = home.join("game.swf");
            std::fs::write(&swf, file).unwrap();
            let mut controller = OnlineController::new(
                tokio.handle().clone(),
                FakeGame::default(),
                None,
                AppConfig::default(),
            );
            controller.set_data_dir(&home);
            controller.load_swf(&swf);
            controller
        };
        let mut peers = Self {
            host: make("host", host_file),
            guest: make("guest", guest_file),
            start: Instant::now(),
            dir,
            _tokio: tokio,
        };
        peers.host.handle_action(OverlayAction::HostRoom);
        peers.run_until("room code", |p| {
            matches!(p.host.state().phase, OverlayPhase::WaitingForGuest { .. })
        });
        let OverlayPhase::WaitingForGuest { ticket } = peers.host.state().phase.clone() else {
            unreachable!()
        };
        peers.guest.handle_action(OverlayAction::JoinRoom(ticket));
        peers
    }

    fn step(&mut self) {
        let now = self.start.elapsed().as_millis() as u64;
        self.host.step(BvnInputMask::LEFT, now);
        self.guest.step(BvnInputMask::RIGHT, now);
        std::thread::sleep(Duration::from_millis(4));
    }

    fn run_until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(40);
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: host {:?} {:?}, guest {:?} {:?}",
                self.host.state().phase,
                self.host.state().notice,
                self.guest.state().phase,
                self.guest.state().notice
            );
            self.step();
        }
    }

    fn frames(&self) -> usize {
        self.host.runtime().history.len().min(self.guest.runtime().history.len())
    }
}

#[test]
fn both_peers_play_the_same_match_then_rematch_and_leave() {
    let mut peers = Peers::connect(b"FWS same", b"FWS same");
    peers.run_until("300 shared frames", |p| p.frames() >= 300);
    let n = peers.frames();
    assert_eq!(peers.host.runtime().history[..n], peers.guest.runtime().history[..n]);
    let (p1, p2) = peers.host.runtime().history[n - 1];
    assert_eq!((p1, p2), (BvnInputMask::LEFT, BvnInputMask::RIGHT), "host is P1, guest is P2");
    assert_eq!(peers.host.state().notice, None);

    // A rematch requested by the guest restarts both games with a new seed.
    peers.guest.handle_action(OverlayAction::Rematch);
    peers.run_until("rematch", |p| p.frames() < 100);
    peers.run_until("100 frames of the rematch", |p| p.frames() >= 100);
    let n = peers.frames();
    assert_eq!(peers.host.runtime().history[..n], peers.guest.runtime().history[..n]);

    // Leaving returns both players to their own local game.
    peers.guest.handle_action(OverlayAction::LeaveRoom);
    peers.run_until("host notices", |p| p.host.state().phase == OverlayPhase::Offline);
    assert_eq!(peers.host.state().notice, Some(Notice::PeerLeft));
    assert_eq!(peers.guest.state().notice, None);
    assert!(!peers.host.runtime().online && !peers.guest.runtime().online);
}

#[test]
fn diverging_games_stop_and_leave_a_replay() {
    let mut peers = Peers::connect(b"FWS same", b"FWS same");
    peers.guest.runtime_mut().glitch_at = Some(100);
    peers.run_until("desync notice", |p| {
        p.host.state().notice == Some(Notice::Desync)
            && p.guest.state().notice == Some(Notice::Desync)
    });
    let frames = peers.host.runtime().history.len();
    assert!((120..200).contains(&frames), "caught at the next checksum, got {frames}");
    for name in ["host", "guest"] {
        let replay = std::fs::read_dir(peers.dir.path().join(name))
            .unwrap()
            .filter_map(Result::ok)
            .find(|f| f.path().extension().is_some_and(|e| e == "txt"))
            .expect("replay file");
        let text = std::fs::read_to_string(replay.path()).unwrap();
        assert!(text.starts_with("seed ") && text.contains(" A D\n"), "{text}");
    }
    // A rematch recovers.
    peers.guest.runtime_mut().glitch_at = None;
    peers.host.handle_action(OverlayAction::Rematch);
    peers.run_until("recovery", |p| p.frames() >= 100 && p.host.state().notice.is_none());
}

#[test]
fn different_game_files_are_refused() {
    let mut peers = Peers::connect(b"FWS version A", b"FWS version B");
    peers.run_until("refusal", |p| {
        p.host.state().phase == OverlayPhase::Offline
            && p.guest.state().phase == OverlayPhase::Offline
    });
    let notices = [&peers.host.state().notice, &peers.guest.state().notice];
    assert!(notices.contains(&&Some(Notice::GameFileMismatch)), "{notices:?}");
    assert!(!peers.host.runtime().online && !peers.guest.runtime().online);
}

#[test]
fn bad_room_codes_are_reported_without_connecting() {
    let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let swf = dir.path().join("game.swf");
    std::fs::write(&swf, b"FWS").unwrap();
    let mut controller = OnlineController::new(
        tokio.handle().clone(),
        FakeGame::default(),
        None,
        AppConfig::default(),
    );
    controller.set_data_dir(dir.path());
    controller.handle_action(OverlayAction::JoinRoom("whatever".into()));
    assert_eq!(controller.state().notice, Some(Notice::NeedGameFile));
    controller.load_swf(&swf);
    controller.handle_action(OverlayAction::JoinRoom("not a ticket".into()));
    assert_eq!(controller.state().notice, Some(Notice::BadRoomCode));
    assert_eq!(controller.state().phase, OverlayPhase::Offline);
}
