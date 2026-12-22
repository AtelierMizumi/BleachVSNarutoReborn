pub mod audio;
pub mod input;
pub mod ruffle_backend;
pub mod stream_codec;
pub mod sync_audio;

use bvn_protocol::BvnInputMask;
use thiserror::Error;

pub use audio::{AudioTap, RemoteAudioPlayer, TeeCpalAudioBackend};
pub use input::{InputRemapper, KeyAction, KeyBindingSet, KeyEventDiff, LogicalKey};
pub use ruffle_backend::{FrameCaptureSender, RenderQuality, RuffleRuntime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeMode {
    Offline,
    Online { rng_seed: u64 },
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("failed to parse SWF bytes: {0}")]
    SwfLoad(String),
    #[error("renderer initialization error: {0}")]
    Renderer(String),
    #[error("audio initialization error: {0}")]
    Audio(String),
    #[error("video codec error: {0}")]
    Codec(String),
    #[error("no SWF movie loaded")]
    NotLoaded,
}

/// Runtime abstraction isolating Ruffle behind a clean boundary so `bvn-net`
/// and `bvn-app` remain decoupled from the Flash execution backend.
pub trait GameRuntime {
    fn load_swf(&mut self, swf_bytes: &[u8], mode: RuntimeMode) -> Result<(), RuntimeError>;
    fn reset_match(&mut self, rng_seed: u64) -> Result<(), RuntimeError>;
    fn apply_player_inputs(&mut self, p1: BvnInputMask, p2: BvnInputMask);
    fn tick_fixed(&mut self);
    fn state_digest(&self) -> u64;
    fn release_all_inputs(&mut self);
    fn enable_frame_capture(&self, _tx: Option<FrameCaptureSender>) {}
    fn set_quality(&mut self, _quality: RenderQuality) {}
    fn set_viewport_size(&mut self, _width: u32, _height: u32) {}
}
