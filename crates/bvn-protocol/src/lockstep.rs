use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use thiserror::Error;

use crate::wire::{
    BvnInputMask, INPUT_HISTORY_LEN, InputDatagram, LinkReport, MAX_INPUT_DELAY, MIN_INPUT_DELAY,
    STALL_TIMEOUT_MS,
};

/// Furthest future frame accepted from the peer.
const MAX_LEAD: u32 = 4 * MAX_INPUT_DELAY as u32;
/// Furthest future checksum accepted from the peer.
const CHECKSUM_WINDOW: u32 = 600;

/// A stall of any length counts as this many ticks late.
const MARGIN_LIMIT: i64 = 16;
/// Margins kept when nobody collects them.
const MAX_MARGINS: usize = 256;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LockstepError {
    #[error("input delay {0} out of valid range {MIN_INPUT_DELAY}..={MAX_INPUT_DELAY}")]
    InvalidDelay(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerRole {
    HostP1,
    GuestP2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepDecision {
    Step {
        frame: u32,
        p1: BvnInputMask,
        p2: BvnInputMask,
    },
    WaitForRemote,
    Stalled {
        missing_frame: u32,
        elapsed_ms: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    Ok,
    Desync {
        frame: u32,
        local_digest: u64,
        remote_digest: u64,
    },
}

/// Deterministic fixed-delay lockstep coordinator for two peers.
#[derive(Debug)]
pub struct LockstepSession {
    role: PlayerRole,
    epoch: u32,
    input_delay: u8,
    current_frame: u32,
    next_local_target: u32,
    local_inputs: BTreeMap<u32, BvnInputMask>,
    remote_inputs: BTreeMap<u32, BvnInputMask>,
    last_local_datagram: Option<InputDatagram>,
    wait_started_ms: Option<u64>,
    /// Passes spent waiting for `current_frame`.
    waited: u32,
    margins: Vec<i8>,
    local_checksums: BTreeMap<u32, u64>,
    remote_checksums: BTreeMap<u32, u64>,
}

impl LockstepSession {
    pub fn new(role: PlayerRole, input_delay: u8) -> Result<Self, LockstepError> {
        Self::new_with_epoch(role, 0, input_delay)
    }

    pub fn new_with_epoch(
        role: PlayerRole,
        epoch: u32,
        input_delay: u8,
    ) -> Result<Self, LockstepError> {
        validate_delay(input_delay)?;
        let mut session = Self {
            role,
            epoch,
            input_delay,
            current_frame: 0,
            next_local_target: 0,
            local_inputs: BTreeMap::new(),
            remote_inputs: BTreeMap::new(),
            last_local_datagram: None,
            wait_started_ms: None,
            waited: 0,
            margins: Vec::new(),
            local_checksums: BTreeMap::new(),
            remote_checksums: BTreeMap::new(),
        };
        session.seed_initial_delay();
        Ok(session)
    }

    pub fn role(&self) -> PlayerRole {
        self.role
    }

    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    pub fn input_delay(&self) -> u8 {
        self.input_delay
    }

    /// Changes how far ahead local inputs are scheduled. Inputs carry their frame number, so the
    /// peer needs no notice and the game cannot diverge. Frames already sent keep their input.
    pub fn set_input_delay(&mut self, input_delay: u8) -> Result<(), LockstepError> {
        validate_delay(input_delay)?;
        self.input_delay = input_delay;
        Ok(())
    }

    /// For every remote input since the last call, how many ticks before its use it arrived;
    /// negative if the game was already waiting for it.
    pub fn drain_margins(&mut self) -> impl Iterator<Item = i8> + '_ {
        self.margins.drain(..)
    }

    pub fn current_frame(&self) -> u32 {
        self.current_frame
    }

    pub fn next_local_target_frame(&self) -> u32 {
        self.next_local_target
    }

    /// Returns `true` when the local ahead window (`current_frame + input_delay`)
    /// still has room to record a new local input frame.
    pub fn can_submit_local_input(&self) -> bool {
        self.next_local_target < self.current_frame.saturating_add(self.input_delay as u32)
    }

    /// Returns the most recently built `InputDatagram` for keepalive retransmission
    /// while waiting on a lagging opponent without advancing `next_local_target`.
    pub fn latest_local_datagram(&self) -> Option<InputDatagram> {
        self.last_local_datagram
    }

    /// Records the local input for `next_local_target_frame()` and produces a
    /// redundant datagram ready for transmission.
    pub fn submit_local_input(&mut self, input: BvnInputMask) -> InputDatagram {
        let sanitized = BvnInputMask::from_bits_truncate(input.bits());
        let target = self.next_local_target;
        self.local_inputs.insert(target, sanitized);
        self.next_local_target = target.saturating_add(1);

        let mut history = [0u16; INPUT_HISTORY_LEN];
        for (offset, slot) in history.iter_mut().enumerate() {
            if let Some(frame) = target.checked_sub(offset as u32) {
                *slot = self
                    .local_inputs
                    .get(&frame)
                    .copied()
                    .unwrap_or_default()
                    .bits();
            }
        }

        let pkt = InputDatagram {
            epoch: self.epoch,
            latest_frame: target,
            history,
            report: LinkReport { input_delay: self.input_delay, ..LinkReport::default() },
        };
        self.last_local_datagram = Some(pkt);
        pkt
    }

    /// Ingests a remote datagram, recovering any missing unconsumed frames from
    /// its redundant history while ignoring mismatched epochs or stale entries.
    pub fn ingest_remote_datagram(&mut self, datagram: InputDatagram) {
        if datagram.epoch != self.epoch {
            return;
        }
        for (offset, bits) in datagram.history.iter().enumerate() {
            let Some(frame) = datagram.latest_frame.checked_sub(offset as u32) else {
                continue;
            };
            // The peer can never be legitimately further ahead; do not let it grow our memory.
            if frame < self.current_frame || frame > self.current_frame.saturating_add(MAX_LEAD) {
                continue;
            }
            if let Entry::Vacant(slot) = self.remote_inputs.entry(frame) {
                slot.insert(BvnInputMask::from_bits_truncate(*bits));
                let margin = i64::from(frame - self.current_frame) - i64::from(self.waited);
                if self.margins.len() < MAX_MARGINS {
                    self.margins.push(margin.clamp(-MARGIN_LIMIT, MARGIN_LIMIT) as i8);
                }
            }
        }
    }

    /// Advances simulation by one frame when both local and remote inputs for
    /// `current_frame` are available.
    pub fn advance_if_ready(&mut self, now_ms: u64) -> StepDecision {
        let frame = self.current_frame;
        if let (Some(&local), Some(&remote)) = (
            self.local_inputs.get(&frame),
            self.remote_inputs.get(&frame),
        ) {
            self.wait_started_ms = None;
            self.waited = 0;
            self.current_frame = frame.saturating_add(1);

            let prune_before = self.current_frame.saturating_sub(16);
            self.local_inputs.retain(|&f, _| f >= prune_before);
            self.remote_inputs.retain(|&f, _| f >= prune_before);

            let (p1, p2) = match self.role {
                PlayerRole::HostP1 => (local, remote),
                PlayerRole::GuestP2 => (remote, local),
            };
            return StepDecision::Step { frame, p1, p2 };
        }

        self.waited += 1;
        let start = *self.wait_started_ms.get_or_insert(now_ms);
        let elapsed_ms = now_ms.saturating_sub(start);
        if elapsed_ms >= STALL_TIMEOUT_MS {
            StepDecision::Stalled {
                missing_frame: frame,
                elapsed_ms,
            }
        } else {
            StepDecision::WaitForRemote
        }
    }

    pub fn record_local_checksum(&mut self, frame: u32, digest: u64) -> SyncStatus {
        self.local_checksums.insert(frame, digest);
        self.compare_checksum(frame)
    }

    pub fn record_remote_checksum(&mut self, epoch: u32, frame: u32, digest: u64) -> SyncStatus {
        if epoch != self.epoch || frame > self.current_frame.saturating_add(CHECKSUM_WINDOW) {
            return SyncStatus::Ok;
        }
        self.remote_checksums.insert(frame, digest);
        self.compare_checksum(frame)
    }

    pub fn reset(&mut self, input_delay: u8) -> Result<(), LockstepError> {
        self.reset_with_epoch(self.epoch.saturating_add(1), input_delay)
    }

    pub fn reset_with_epoch(&mut self, epoch: u32, input_delay: u8) -> Result<(), LockstepError> {
        validate_delay(input_delay)?;
        self.epoch = epoch;
        self.input_delay = input_delay;
        self.current_frame = 0;
        self.next_local_target = 0;
        self.local_inputs.clear();
        self.remote_inputs.clear();
        self.last_local_datagram = None;
        self.wait_started_ms = None;
        self.waited = 0;
        self.margins.clear();
        self.local_checksums.clear();
        self.remote_checksums.clear();
        self.seed_initial_delay();
        Ok(())
    }

    fn seed_initial_delay(&mut self) {
        let delay = self.input_delay as u32;
        for frame in 0..delay {
            self.local_inputs.insert(frame, BvnInputMask::empty());
            self.remote_inputs.insert(frame, BvnInputMask::empty());
        }
        self.next_local_target = delay;
    }

    fn compare_checksum(&mut self, frame: u32) -> SyncStatus {
        if let (Some(&local_digest), Some(&remote_digest)) = (
            self.local_checksums.get(&frame),
            self.remote_checksums.get(&frame),
        ) {
            self.local_checksums.remove(&frame);
            self.remote_checksums.remove(&frame);
            if local_digest != remote_digest {
                return SyncStatus::Desync {
                    frame,
                    local_digest,
                    remote_digest,
                };
            }
        }
        SyncStatus::Ok
    }
}

fn validate_delay(delay: u8) -> Result<(), LockstepError> {
    if !(MIN_INPUT_DELAY..=MAX_INPUT_DELAY).contains(&delay) {
        return Err(LockstepError::InvalidDelay(delay));
    }
    Ok(())
}

/// Smallest input delay that lets an input reach the peer before its frame is due:
/// one-way latency plus jitter, rounded up to whole ticks, plus one tick of scheduling slack.
pub fn recommended_delay(rtt_ms: u32, jitter_ms: u32) -> u8 {
    let one_way_ms = f64::from(rtt_ms) / 2.0 + f64::from(jitter_ms);
    let ticks = (one_way_ms * 60.0 / 1000.0).ceil() as u32 + 1;
    ticks.clamp(u32::from(MIN_INPUT_DELAY), u32::from(MAX_INPUT_DELAY)) as u8
}
