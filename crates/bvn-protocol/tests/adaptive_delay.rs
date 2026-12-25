//! Two sessions with adaptive delay over a simulated connection.

use bvn_protocol::{
    BvnInputMask, DelayTuner, InputDatagram, LinkReport, LockstepSession, MAX_INPUT_DELAY, PlayerRole,
    StepDecision,
};

const TICK_MS: f64 = 1000.0 / 60.0;

struct Side {
    session: LockstepSession,
    tuner: Option<DelayTuner>,
    next_tick: f64,
    inbox: Vec<(f64, InputDatagram)>,
    played: Vec<(u32, u16, u16)>,
    /// Lengths of pauses, in ticks, and when they started.
    stalls: Vec<(f64, u32)>,
    waiting: u32,
    delays: Vec<u8>,
}

struct Link {
    base_ms: f64,
    jitter_ms: f64,
    loss: f64,
    /// Packets are held for `.0` ms every `.1` ms and then arrive together, as on real Wi-Fi.
    gap: Option<(f64, f64)>,
}

struct Dice(u64);
impl Dice {
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn side(role: PlayerRole, delay: u8, auto: bool, start: f64) -> Side {
    Side {
        session: LockstepSession::new(role, delay).unwrap(),
        tuner: auto.then(|| DelayTuner::new(delay)),
        next_tick: start,
        inbox: vec![],
        played: vec![],
        stalls: vec![],
        waiting: 0,
        delays: vec![],
    }
}

fn play(link: impl Fn(f64) -> Link, delay: u8, auto: bool, seconds: f64) -> [Side; 2] {
    let mut sides =
        [side(PlayerRole::HostP1, delay, auto, 0.0), side(PlayerRole::GuestP2, delay, auto, 41.0)];
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    loop {
        let who = usize::from(sides[1].next_tick < sides[0].next_tick);
        let now = sides[who].next_tick;
        if now > seconds * 1000.0 {
            return sides;
        }
        let me = &mut sides[who];
        let (due, later) = std::mem::take(&mut me.inbox).into_iter().partition(|(at, _)| *at <= now);
        me.inbox = later;
        let mut due: Vec<_> = due;
        due.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, packet) in due {
            if let Some(tuner) = &mut me.tuner {
                tuner.on_report(packet.report);
            }
            me.session.ingest_remote_datagram(packet);
        }
        let mut stretch = 1.0;
        if let Some(tuner) = &mut me.tuner {
            let frame = me.session.current_frame();
            for margin in me.session.drain_margins() {
                tuner.on_margin(frame, margin);
            }
            me.session.set_input_delay(tuner.update()).unwrap();
            stretch = tuner.tick_stretch();
        }
        me.delays.push(me.session.input_delay());
        let key = BvnInputMask::from_bits_truncate(((now as u64 / 90 * 2_654_435_761) >> 7) as u16);
        while me.session.can_submit_local_input() {
            me.session.submit_local_input(key);
        }
        let mut packet = me.session.latest_local_datagram().unwrap_or(InputDatagram {
            epoch: 0,
            latest_frame: 0,
            history: Default::default(),
            report: Default::default(),
        });
        packet.report.margin = me.tuner.as_ref().and_then(DelayTuner::margin);
        match me.session.advance_if_ready(now as u64) {
            StepDecision::Step { frame, p1, p2 } => {
                me.played.push((frame, p1.bits(), p2.bits()));
                me.waiting = 0;
            }
            _ => {
                me.waiting += 1;
                if me.waiting == 1 {
                    me.stalls.push((now, 1));
                } else {
                    me.stalls.last_mut().unwrap().1 += 1;
                }
            }
        }
        me.next_tick += TICK_MS * stretch;
        let link = link(now);
        if dice.roll() >= link.loss {
            let mut at = now + link.base_ms - link.jitter_ms * (1.0 - dice.roll()).ln();
            if let Some((length, period)) = link.gap
                && at % period < length
            {
                at += length - at % period;
            }
            sides[1 - who].inbox.push((at, packet));
        }
    }
}

fn assert_same_match(sides: &[Side; 2]) {
    let shared = sides[0].played.len().min(sides[1].played.len());
    assert!(shared > 1000, "only {shared} frames played");
    assert_eq!(sides[0].played[..shared], sides[1].played[..shared]);
}

/// Pauses per minute after the first ten seconds, on the worse side.
fn stalls_per_minute(sides: &[Side; 2], seconds: f64) -> f64 {
    let count = |s: &Side| s.stalls.iter().filter(|(at, _)| *at > 10_000.0).count() as f64;
    count(&sides[0]).max(count(&sides[1])) * 60.0 / (seconds - 10.0)
}

fn home_wifi(_: f64) -> Link {
    Link { base_ms: 20.0, jitter_ms: 8.0, loss: 0.01, gap: None }
}

#[test]
fn quiet_connection_keeps_keys_light_and_never_pauses() {
    let sides =
        play(|_| Link { base_ms: 10.0, jitter_ms: 1.0, loss: 0.0, gap: None }, 3, true, 120.0);
    assert_same_match(&sides);
    assert_eq!(sides[0].delays.last(), Some(&3));
    assert_eq!(sides[1].delays.last(), Some(&3));
    assert_eq!(stalls_per_minute(&sides, 120.0), 0.0);
}

#[test]
fn jittery_wifi_pauses_far_less_than_a_fixed_delay() {
    let fixed = play(home_wifi, 3, false, 300.0);
    let auto = play(home_wifi, 3, true, 300.0);
    assert_same_match(&fixed);
    assert_same_match(&auto);
    let (before, after) = (stalls_per_minute(&fixed, 300.0), stalls_per_minute(&auto, 300.0));
    let mean = auto[0].delays.iter().map(|d| f64::from(*d)).sum::<f64>() / auto[0].delays.len() as f64;
    println!("fixed 3: {before:.1}/min, adaptive: {after:.1}/min, mean delay {mean:.2}");
    assert!(after < before / 5.0, "{before:.1} -> {after:.1}");
    assert!(after < 8.0, "{after:.1} pauses per minute");
    assert!(mean <= 5.5, "mean delay {mean:.2}");
}

#[test]
fn delay_comes_back_down_after_the_connection_recovers() {
    let sides = play(
        |now| {
            let bad = now < 40_000.0;
            Link { base_ms: 15.0, jitter_ms: if bad { 15.0 } else { 1.0 }, loss: 0.0, gap: None }
        },
        3,
        true,
        120.0,
    );
    assert_same_match(&sides);
    assert!(sides[0].delays.iter().max() > Some(&4));
    assert_eq!(sides[0].delays.last(), Some(&3));
}

#[test]
fn held_back_packets_neither_deadlock_nor_push_the_delay_past_its_limit() {
    let sides = play(
        |_| Link { base_ms: 30.0, jitter_ms: 15.0, loss: 0.03, gap: Some((150.0, 20_000.0)) },
        4,
        true,
        300.0,
    );
    assert_same_match(&sides);
    println!("bad wifi: {:.1}/min", stalls_per_minute(&sides, 300.0));
    assert!(sides.iter().all(|s| s.delays.iter().all(|d| *d <= 6)));
    let longest = sides.iter().flat_map(|s| &s.stalls).map(|s| s.1).max().unwrap();
    assert!(longest < 30, "paused for {longest} ticks");
}

#[test]
fn a_long_ping_gets_past_the_usual_limit() {
    let mut tuner = DelayTuner::new(3);
    let run = |tuner: &mut DelayTuner| {
        for frame in 200..2000 {
            tuner.on_margin(frame, -2);
            tuner.on_report(LinkReport { input_delay: 3, margin: Some(-2), loop_rate: None });
            tuner.update();
        }
        tuner.update()
    };
    assert_eq!(run(&mut tuner), 6);
    tuner.allow_for_ping(8);
    assert_eq!(run(&mut tuner), 8);
}

#[test]
fn delay_can_change_at_any_moment_without_a_gap_in_the_inputs() {
    let mut host = LockstepSession::new(PlayerRole::HostP1, 3).unwrap();
    let mut guest = LockstepSession::new(PlayerRole::GuestP2, 3).unwrap();
    for tick in 0..400u32 {
        host.set_input_delay(1 + (tick * 7 / 5 % u32::from(MAX_INPUT_DELAY)) as u8).unwrap();
        for session in [&mut host, &mut guest] {
            while session.can_submit_local_input() {
                session.submit_local_input(BvnInputMask::ATTACK);
            }
        }
        // Nothing is sent yet while a lowered delay still has scheduled frames to use up.
        if let Some(packet) = guest.latest_local_datagram() {
            host.ingest_remote_datagram(packet);
        }
        if let Some(packet) = host.latest_local_datagram() {
            guest.ingest_remote_datagram(packet);
        }
        assert!(matches!(host.advance_if_ready(0), StepDecision::Step { .. }), "tick {tick}");
        assert!(matches!(guest.advance_if_ready(0), StepDecision::Step { .. }), "tick {tick}");
    }
}
