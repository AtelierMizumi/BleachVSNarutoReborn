use bvn_protocol::lockstep::{
    LockstepError, LockstepSession, PlayerRole, StepDecision, SyncStatus,
};
use bvn_protocol::{BvnInputMask, InputDatagram, MAX_INPUT_DELAY, MIN_INPUT_DELAY};

#[test]
fn rejects_out_of_range_input_delay() {
    assert!(matches!(
        LockstepSession::new(PlayerRole::HostP1, 0),
        Err(LockstepError::InvalidDelay(0))
    ));
    assert!(matches!(
        LockstepSession::new(PlayerRole::GuestP2, MAX_INPUT_DELAY + 1),
        Err(LockstepError::InvalidDelay(9))
    ));
    for delay in MIN_INPUT_DELAY..=MAX_INPUT_DELAY {
        assert!(LockstepSession::new(PlayerRole::HostP1, delay).is_ok());
    }
}

#[test]
fn delay_seeds_initial_empty_frames_and_aligns_p1_p2() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    let mut guest = LockstepSession::new(PlayerRole::GuestP2, 3).unwrap();

    // Frames 0, 1, 2 step immediately with empty inputs for both players.
    for frame in 0..3 {
        assert_eq!(
            host.advance_if_ready(100),
            StepDecision::Step {
                frame,
                p1: BvnInputMask::empty(),
                p2: BvnInputMask::empty(),
            }
        );
        assert_eq!(
            guest.advance_if_ready(100),
            StepDecision::Step {
                frame,
                p1: BvnInputMask::empty(),
                p2: BvnInputMask::empty(),
            }
        );
    }

    // Now at frame 3: needs local + remote input for frame 3.
    assert_eq!(host.next_local_target_frame(), 3);
    assert_eq!(host.advance_if_ready(100), StepDecision::WaitForRemote);

    let host_pkt = host.submit_local_input(BvnInputMask::ATTACK);
    let guest_pkt = guest.submit_local_input(BvnInputMask::JUMP);
    assert_eq!(host_pkt.latest_frame, 3);
    assert_eq!(guest_pkt.latest_frame, 3);

    guest.ingest_remote_datagram(host_pkt);
    host.ingest_remote_datagram(guest_pkt);

    let expected = StepDecision::Step {
        frame: 3,
        p1: BvnInputMask::ATTACK,
        p2: BvnInputMask::JUMP,
    };
    assert_eq!(host.advance_if_ready(116), expected);
    assert_eq!(guest.advance_if_ready(116), expected);
}

#[test]
fn recover_from_three_dropped_datagrams() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    let mut guest = LockstepSession::new(PlayerRole::GuestP2, 3).unwrap();

    for _ in 0..3 {
        assert!(matches!(host.advance_if_ready(0), StepDecision::Step { .. }));
        assert!(matches!(guest.advance_if_ready(0), StepDecision::Step { .. }));
    }

    let host_inputs = [
        BvnInputMask::LEFT,
        BvnInputMask::RIGHT,
        BvnInputMask::ATTACK,
        BvnInputMask::SKILL,
    ];
    let guest_inputs = [
        BvnInputMask::UP,
        BvnInputMask::DOWN,
        BvnInputMask::DASH,
        BvnInputMask::ULTIMATE,
    ];

    let mut last_guest_pkt = None;
    for i in 0..4 {
        let hp = host.submit_local_input(host_inputs[i]);
        let gp = guest.submit_local_input(guest_inputs[i]);
        // Only deliver the 4th packet (simulating 3 consecutive dropped packets for frames 3,4,5)
        guest.ingest_remote_datagram(hp);
        last_guest_pkt = Some(gp);
    }

    // Before recovery packet arrives, host is waiting at frame 3
    assert_eq!(host.advance_if_ready(100), StepDecision::WaitForRemote);

    host.ingest_remote_datagram(last_guest_pkt.unwrap());

    for i in 0..4 {
        assert_eq!(
            host.advance_if_ready(110),
            StepDecision::Step {
                frame: 3 + i as u32,
                p1: host_inputs[i],
                p2: guest_inputs[i],
            }
        );
    }
}

#[test]
fn ignore_duplicate_and_stale_datagrams() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    for _ in 0..3 {
        assert!(matches!(host.advance_if_ready(0), StepDecision::Step { .. }));
    }

    host.submit_local_input(BvnInputMask::ATTACK);
    let pkt = InputDatagram {
        epoch: 0,
        latest_frame: 3,
        history: history_of(&[BvnInputMask::JUMP.bits(), 0, 0, 0]),
        report: Default::default(),
    };
    host.ingest_remote_datagram(pkt);
    assert!(matches!(
        host.advance_if_ready(10),
        StepDecision::Step { frame: 3, .. }
    ));

    // Re-send same datagram and an even older stale datagram
    host.ingest_remote_datagram(pkt);
    host.ingest_remote_datagram(InputDatagram {
        epoch: 0,
        latest_frame: 2,
        history: history_of(&[BvnInputMask::ULTIMATE.bits(), 0, 0, 0]),
        report: Default::default(),
    });

    // Must not step frame 3 again or step frame 4 without frame 4 local+remote inputs
    assert_eq!(host.advance_if_ready(20), StepDecision::WaitForRemote);
}

#[test]
fn stall_timeout_triggers_at_5000ms() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    for _ in 0..3 {
        assert!(matches!(host.advance_if_ready(0), StepDecision::Step { .. }));
    }
    host.submit_local_input(BvnInputMask::empty());

    assert_eq!(host.advance_if_ready(1000), StepDecision::WaitForRemote);
    assert_eq!(host.advance_if_ready(5999), StepDecision::WaitForRemote);
    assert_eq!(
        host.advance_if_ready(6000),
        StepDecision::Stalled {
            missing_frame: 3,
            elapsed_ms: 5000,
        }
    );
}

#[test]
fn checksum_mismatch_reports_desync_and_reset_clears_state() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    assert_eq!(host.record_local_checksum(60, 0xAAAA), SyncStatus::Ok);
    assert_eq!(host.record_remote_checksum(0, 60, 0xAAAA), SyncStatus::Ok);

    assert_eq!(host.record_local_checksum(120, 0x1111), SyncStatus::Ok);
    assert_eq!(
        host.record_remote_checksum(0, 120, 0x2222),
        SyncStatus::Desync {
            frame: 120,
            local_digest: 0x1111,
            remote_digest: 0x2222,
        }
    );

    host.reset_with_epoch(1, 3).unwrap();
    assert_eq!(host.epoch(), 1);
    assert_eq!(host.next_local_target_frame(), 3);
    assert_eq!(
        host.advance_if_ready(0),
        StepDecision::Step {
            frame: 0,
            p1: BvnInputMask::empty(),
            p2: BvnInputMask::empty(),
        }
    );
}

#[test]
fn ignores_stale_epoch_datagram_and_checksum_after_reset() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    host.reset_with_epoch(2, 3).unwrap();
    for _ in 0..3 {
        assert!(matches!(host.advance_if_ready(0), StepDecision::Step { .. }));
    }

    host.submit_local_input(BvnInputMask::ATTACK);
    // Stale epoch 1 datagram and checksum must be ignored.
    host.ingest_remote_datagram(InputDatagram {
        epoch: 1,
        latest_frame: 3,
        history: history_of(&[BvnInputMask::JUMP.bits(), 0, 0, 0]),
        report: Default::default(),
    });
    assert_eq!(host.advance_if_ready(10), StepDecision::WaitForRemote);

    assert_eq!(host.record_local_checksum(60, 0xAAAA), SyncStatus::Ok);
    assert_eq!(host.record_remote_checksum(1, 60, 0xBBBB), SyncStatus::Ok);
}

#[test]
fn can_submit_local_input_caps_ahead_window_during_stall() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    for _ in 0..3 {
        assert!(matches!(host.advance_if_ready(0), StepDecision::Step { .. }));
    }
    // current_frame is 3, delay is 3 -> can submit frames 3, 4, 5 (up to current_frame + delay)
    assert!(host.can_submit_local_input());
    let _ = host.submit_local_input(BvnInputMask::ATTACK); // 3
    assert!(host.can_submit_local_input());
    let _ = host.submit_local_input(BvnInputMask::ATTACK); // 4
    assert!(host.can_submit_local_input());
    let last = host.submit_local_input(BvnInputMask::ATTACK); // 5
    assert!(!host.can_submit_local_input());
    assert_eq!(host.latest_local_datagram(), Some(last));
}

/// Runs two peers over a link that drops everything between `outage` ticks, then recovers.
fn frames_reached_after_outage(delay: u8, outage: std::ops::Range<u64>) -> (u32, u32) {
    let mut host = LockstepSession::new(PlayerRole::HostP1, delay).unwrap();
    let mut guest = LockstepSession::new(PlayerRole::GuestP2, delay).unwrap();
    for tick in 0..400u64 {
        let up = !outage.contains(&tick);
        for (from_host, held) in [(true, BvnInputMask::LEFT), (false, BvnInputMask::RIGHT)] {
            let (tx, rx) =
                if from_host { (&mut host, &mut guest) } else { (&mut guest, &mut host) };
            if tx.can_submit_local_input() {
                tx.submit_local_input(held);
            }
            // Like the app: the newest datagram is repeated every tick, stalled or not.
            if up && let Some(pkt) = tx.latest_local_datagram() {
                rx.ingest_remote_datagram(pkt);
            }
        }
        host.advance_if_ready(tick * 16);
        // The guest starts late, so the host is as far ahead as lockstep allows.
        if tick >= 20 {
            guest.advance_if_ready(tick * 16);
        }
    }
    (host.current_frame(), guest.current_frame())
}

#[test]
fn recovers_from_a_long_burst_of_lost_packets_at_every_delay() {
    for delay in MIN_INPUT_DELAY..=MAX_INPUT_DELAY {
        for start in [3, 21, 100] {
            let (host, guest) = frames_reached_after_outage(delay, start..start + 60);
            assert!(host > 250 && guest > 250, "delay {delay} start {start}: {host}/{guest}");
        }
    }
}

#[test]
fn recommended_delay_covers_the_measured_link() {
    use bvn_protocol::lockstep::recommended_delay;
    assert_eq!(recommended_delay(0, 0), 1);
    assert_eq!(recommended_delay(30, 0), 2);
    assert_eq!(recommended_delay(60, 0), 3);
    assert_eq!(recommended_delay(60, 10), 4);
    assert_eq!(recommended_delay(100, 0), 4);
    assert_eq!(recommended_delay(5000, 500), MAX_INPUT_DELAY);
}

/// Pads the given newest-first masks to a full datagram history.
fn history_of(masks: &[u16]) -> [u16; bvn_protocol::INPUT_HISTORY_LEN] {
    let mut out = [0; bvn_protocol::INPUT_HISTORY_LEN];
    out[..masks.len()].copy_from_slice(masks);
    out
}
