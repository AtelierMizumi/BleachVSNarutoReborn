use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Protocol version spoken over the `bvn-reborn/1` control stream.
pub const PROTOCOL_VERSION: u16 = 2;
/// Default lockstep input delay in frames (3 frames = 50 ms at 60 Hz).
pub const DEFAULT_INPUT_DELAY: u8 = 3;
/// Minimum allowed lockstep input delay in frames.
pub const MIN_INPUT_DELAY: u8 = 1;
/// Maximum allowed lockstep input delay in frames.
pub const MAX_INPUT_DELAY: u8 = 8;
/// Fixed simulation tick rate in Hz.
pub const TICK_RATE_HZ: u8 = 60;
/// Number of consecutive frames carried per `InputDatagram`.
pub const INPUT_HISTORY_LEN: usize = 4;
/// Number of prior masks carried per `GuestInputDatagram` for packet-loss recovery.
pub const GUEST_INPUT_HISTORY_LEN: usize = 4;
/// Stall threshold in milliseconds before declaring opponent timed out.
pub const STALL_TIMEOUT_MS: u64 = 5000;
/// Frame interval between runtime state checksum checks (1 Hz at 60 FPS).
pub const CHECKSUM_INTERVAL_FRAMES: u32 = 60;
/// Streaming chunk size in bytes for peer-to-peer SWF transfer (64 KiB).
pub const SWF_CHUNK_SIZE: usize = 65_536;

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
    SwfOffer {
        size: u64,
        blake3: [u8; 32],
    },
    SwfRequest,
    SwfAccept,
    SessionStart {
        epoch: u32,
        rng_seed: u64,
        input_delay: u8,
        tick_rate_hz: u8,
    },
    SyncChecksum {
        epoch: u32,
        frame: u32,
        digest: u64,
    },
    ResyncRequest,
    StreamHello {
        protocol_version: u16,
        width: u16,
        height: u16,
        fps: u8,
        jpeg_quality: u8,
    },
    StreamReady,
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

/// Unreliable 60 Hz input packet carrying the latest frame plus 3 prior frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputDatagram {
    pub epoch: u32,
    pub latest_frame: u32,
    /// `[latest_frame, latest_frame - 1, latest_frame - 2, latest_frame - 3]`.
    pub history: [u16; INPUT_HISTORY_LEN],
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

/// 60 Hz / edge-driven Guest input packet sent over unreliable QUIC datagram to Host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestInputDatagram {
    pub seq: u32,
    pub mask: u16,
    /// Previous input masks `[seq - 1, seq - 2, seq - 3, seq - 4]` for loss recovery.
    pub history: [u16; GUEST_INPUT_HISTORY_LEN],
}

impl GuestInputDatagram {
    /// Mask of non-directional action buttons safe to pulse when recovering a dropped packet.
    const RECOVERABLE_ACTION_BITS: u16 = BvnInputMask::ATTACK.bits()
        | BvnInputMask::JUMP.bits()
        | BvnInputMask::DASH.bits()
        | BvnInputMask::SKILL.bits()
        | BvnInputMask::ULTIMATE.bits()
        | BvnInputMask::ASSIST.bits()
        | BvnInputMask::START.bits()
        | BvnInputMask::BACK.bits();

    pub const fn new(seq: u32, mask: u16, history: [u16; GUEST_INPUT_HISTORY_LEN]) -> Self {
        Self { seq, mask, history }
    }

    /// Returns any transient action button bits pressed in packets dropped strictly
    /// between `prev_seq` and `self.seq`, so quick taps survive isolated UDP loss
    /// without injecting stale movement directions.
    pub fn missed_action_bits_since(&self, prev_seq: u32) -> BvnInputMask {
        let diff = self.seq.wrapping_sub(prev_seq);
        if diff <= 1 || diff >= 0x8000_0000 {
            return BvnInputMask::empty();
        }
        let missed = (diff - 1).min(GUEST_INPUT_HISTORY_LEN as u32) as usize;
        let mut union_bits = 0u16;
        for &hist in self.history.iter().take(missed) {
            union_bits |= hist;
        }
        BvnInputMask::from_bits_truncate(union_bits & Self::RECOVERABLE_ACTION_BITS)
    }

    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        Ok(postcard::to_allocvec(self)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        postcard::from_bytes(bytes).map_err(WireError::Decode)
    }
}

/// Encoded JPEG frame sent from Host to Guest over an independent QUIC uni-stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoFramePacket {
    pub seq: u32,
    pub width: u16,
    pub height: u16,
    pub jpeg: Vec<u8>,
}

impl VideoFramePacket {
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        Ok(postcard::to_allocvec(self)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        postcard::from_bytes(bytes).map_err(WireError::Decode)
    }
}

/// PCM i16-LE audio chunk sent from Host to Guest over an independent QUIC uni-stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioChunkPacket {
    pub seq: u32,
    pub sample_rate: u32,
    pub channels: u8,
    pub pcm_i16_le: Vec<u8>,
}

impl AudioChunkPacket {
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        Ok(postcard::to_allocvec(self)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        postcard::from_bytes(bytes).map_err(WireError::Decode)
    }
}
