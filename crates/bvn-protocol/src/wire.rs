use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Protocol version spoken over the control stream.
///
/// Bump it whenever anything that affects the simulation changes too (Ruffle revision or patches,
/// boot script, tick order): peers on different versions would desync.
pub const PROTOCOL_VERSION: u16 = 4;
/// Default lockstep input delay in frames (3 frames = 50 ms at 60 Hz).
pub const DEFAULT_INPUT_DELAY: u8 = 3;
/// Minimum allowed lockstep input delay in frames.
pub const MIN_INPUT_DELAY: u8 = 1;
/// Maximum allowed lockstep input delay in frames.
pub const MAX_INPUT_DELAY: u8 = 8;
/// Fixed simulation tick rate in Hz.
pub const TICK_RATE_HZ: u8 = 60;
/// Number of consecutive frames carried per `InputDatagram`.
///
/// A peer can be `delay` frames ahead of us and has inputs recorded `delay` frames beyond that, so
/// the frame we are stuck on may be `2 * delay` behind the newest one. Carrying fewer frames would
/// deadlock both peers after a long enough burst of packet loss.
pub const INPUT_HISTORY_LEN: usize = 2 * MAX_INPUT_DELAY as usize + 1;
/// Stall threshold in milliseconds before declaring opponent timed out.
pub const STALL_TIMEOUT_MS: u64 = 5000;
/// Frame interval between runtime state checksum checks (1 Hz at 60 FPS).
pub const CHECKSUM_INTERVAL_FRAMES: u32 = 60;

/// Errors returned while serializing or deserializing protocol frames.
#[derive(Debug, Error)]
pub enum WireError {
    #[error("failed to encode protocol message: {0}")]
    Encode(#[from] postcard::Error),
    #[error("failed to decode protocol message: {0}")]
    Decode(postcard::Error),
}

/// Compact 12-button bitmask representing BVN 3.3 player inputs for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BvnInputMask(pub u16);

impl BvnInputMask {
    pub const UP: Self = Self(1 << 0);
    pub const DOWN: Self = Self(1 << 1);
    pub const LEFT: Self = Self(1 << 2);
    pub const RIGHT: Self = Self(1 << 3);
    pub const ATTACK: Self = Self(1 << 4);
    pub const JUMP: Self = Self(1 << 5);
    pub const DASH: Self = Self(1 << 6);
    pub const SKILL: Self = Self(1 << 7);
    pub const ULTIMATE: Self = Self(1 << 8);
    pub const ASSIST: Self = Self(1 << 9);
    pub const START: Self = Self(1 << 10);
    pub const BACK: Self = Self(1 << 11);

    const ALL_MASK: u16 = 0x0FFF;

    /// Returns a mask with no inputs pressed.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Truncates raw bits to the 12 valid BVN input flags.
    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(bits & Self::ALL_MASK)
    }

    /// Returns `true` if all bits in `flag` are set in `self`.
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    /// Sets or clears `flag` in `self`.
    pub fn set(&mut self, flag: Self, pressed: bool) {
        if pressed {
            self.0 |= flag.0 & Self::ALL_MASK;
        } else {
            self.0 &= !(flag.0 & Self::ALL_MASK);
        }
    }

    /// Returns the raw underlying 16-bit bitmask.
    pub const fn bits(&self) -> u16 {
        self.0
    }
}

/// Reliable control messages sent over the bidirectional QUIC stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlMessage {
    Hello {
        protocol_version: u16,
        swf_blake3: Option<[u8; 32]>,
    },
    SessionStart {
        epoch: u32,
        rng_seed: u64,
        input_delay: u8,
        /// Both players adapt their delay to the connection during the match.
        auto_delay: bool,
        tick_rate_hz: u8,
    },
    SyncChecksum {
        epoch: u32,
        frame: u32,
        digest: u64,
    },
    ResyncRequest,
    Disconnect {
        reason: String,
    },
}

impl ControlMessage {
    /// Serializes a control message with `postcard`.
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        Ok(postcard::to_allocvec(self)?)
    }

    /// Deserializes a control message from `bytes`.
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        postcard::from_bytes(bytes).map_err(WireError::Decode)
    }
}

/// What a player tells the other about the connection, alongside the inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LinkReport {
    /// Input delay the sender currently uses for its own keys.
    pub input_delay: u8,
    /// Ticks to spare with which the receiver's inputs reach the sender, once measured.
    pub margin: Option<i8>,
    /// Game loop passes in the last second; clearly below 60 means the sender's computer is slow.
    pub loop_rate: Option<u8>,
}

/// Unreliable 60 Hz input packet carrying the latest frame plus every frame the peer may lack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputDatagram {
    pub epoch: u32,
    pub latest_frame: u32,
    /// Newest first: `[latest_frame, latest_frame - 1, ...]`.
    pub history: [u16; INPUT_HISTORY_LEN],
    pub report: LinkReport,
}

impl InputDatagram {
    /// Serializes an input datagram with `postcard`.
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        Ok(postcard::to_allocvec(self)?)
    }

    /// Deserializes an input datagram from `bytes`.
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        postcard::from_bytes(bytes).map_err(WireError::Decode)
    }
}
