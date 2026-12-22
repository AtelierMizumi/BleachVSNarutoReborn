use std::borrow::Cow;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bvn_protocol::BvnInputMask;
use chrono::{DateTime, FixedOffset, TimeZone};
use ruffle_core::backend::audio::NullAudioBackend;
use ruffle_core::backend::ui::FontDefinition;
use ruffle_core::backend::locale::DeterministicLocaleBackend;
use ruffle_core::backend::storage::{MemoryStorageBackend, StorageBackend};
use ruffle_core::config::Letterbox;
use ruffle_core::events::{
    KeyDescriptor, KeyLocation, LogicalKey as RuffleLogicalKey, NamedKey, PhysicalKey, PlayerEvent,
};
use ruffle_core::swf::Color;
use ruffle_core::tag_utils::SwfMovieData;
use ruffle_core::font::{DefaultFont, FontFileData};
use ruffle_core::{FloatDuration, LoadBehavior, Player, PlayerBuilder, TickMode};
use ruffle_frontend_utils::backends::storage::DiskStorageBackend;
use ruffle_render::backend::null::NullRenderer;
use ruffle_render::backend::{
    BitmapCacheEntry, Context3D, Context3DProfile, PixelBenderOutput, PixelBenderTarget,
    RenderBackend, ShapeHandle, ViewportDimensions,
};
use ruffle_render::bitmap::{Bitmap, BitmapHandle, BitmapSource, PixelRegion, RgbaBufRead, SyncHandle};
use ruffle_render::commands::{Command, CommandList, RenderBlendMode};
use ruffle_render::error::Error as RenderError;
use ruffle_render::filters::Filter;
use ruffle_render::matrix::Matrix;
use ruffle_render::pixel_bender::{PixelBenderShader, PixelBenderShaderHandle};
use ruffle_render::pixel_bender_support::PixelBenderShaderArgument;
use ruffle_render::quality::StageQuality;
use ruffle_render::shape_utils::DistilledShape;
use ruffle_render_wgpu::backend::WgpuRenderBackend;
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::target::{RenderTarget, RenderTargetFrame};
use ruffle_render_wgpu::utils::BufferDimensions;
use ruffle_render_wgpu::wgpu;
use serde::{Deserialize, Serialize};

use crate::sync_audio::SyncAudioBackend;
use crate::input::{InputRemapper, KeyBindingSet, KeyEventDiff, LogicalKey};
use crate::{GameRuntime, RuntimeError, RuntimeMode};

const FIXED_FRAME_MS: f64 = 1000.0 / 60.0;
/// A full collection takes tens of milliseconds, while waiting longer lets removed clips pile up
/// and slow every tick. Both peers must use the same value.
const GC_INTERVAL_TICKS: u32 = 600;

/// Flash vector/filter rendering quality exposed cleanly outside Ruffle types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RenderQuality {
    Low,
    Medium,
    #[default]
    High,
}

impl RenderQuality {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    pub const fn to_stage_quality(self) -> StageQuality {
        match self {
            Self::Low => StageQuality::Low,
            Self::Medium => StageQuality::Medium,
            Self::High => StageQuality::High,
        }
    }
}

type SharedTexture = Arc<Mutex<(wgpu::Texture, u32, u32, u64)>>;
pub type FrameCaptureSender = crossbeam_channel::Sender<(Vec<u8>, u16, u16)>;
type SharedCaptureSlot = Arc<Mutex<Option<FrameCaptureSender>>>;

#[derive(Debug)]
struct SharedTextureFrame(wgpu::TextureView);

impl RenderTargetFrame for SharedTextureFrame {
    fn view(&self) -> &wgpu::TextureView {
        &self.0
    }

    fn into_view(self) -> wgpu::TextureView {
        self.0
    }
}

const READBACK_SLOTS: usize = 2;
const SLOT_IDLE: u8 = 0;
const SLOT_IN_FLIGHT: u8 = 1;
const SLOT_READY: u8 = 2;
const SLOT_FAILED: u8 = 3;

#[derive(Debug)]
struct AsyncReadbackSlot {
    buffer: wgpu::Buffer,
    dims: BufferDimensions,
    width: u16,
    height: u16,
    state: Arc<AtomicU8>,
}

#[derive(Debug)]
struct AsyncReadbackRing {
    slots: Vec<AsyncReadbackSlot>,
    next_slot: usize,
    width: u32,
    height: u32,
}

impl AsyncReadbackRing {
    fn new(device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat) -> Self {
        let dims = BufferDimensions::new(width as usize, height as usize, format);
        let mut slots = Vec::with_capacity(READBACK_SLOTS);
        for i in 0..READBACK_SLOTS {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(if i == 0 {
                    "bvn-stream-readback-0"
                } else {
                    "bvn-stream-readback-1"
                }),
                size: dims.size(),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            slots.push(AsyncReadbackSlot {
                buffer,
                dims: BufferDimensions::new(width as usize, height as usize, format),
                width: width as u16,
                height: height as u16,
                state: Arc::new(AtomicU8::new(SLOT_IDLE)),
            });
        }
        Self {
            slots,
            next_slot: 0,
            width,
            height,
        }
    }
}

#[derive(Debug)]
struct SharedTextureTarget {
    texture: wgpu::Texture,
    size: wgpu::Extent3d,
    format: wgpu::TextureFormat,
    shared: SharedTexture,
    capture_tx: SharedCaptureSlot,
    readback: Mutex<Option<AsyncReadbackRing>>,
}

impl SharedTextureTarget {
    fn create_texture(device: &wgpu::Device, width: u32, height: u32) -> (wgpu::Texture, wgpu::Extent3d) {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bvn-stage-texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            view_formats: &[format],
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        });
        (texture, size)
    }

    fn new(
        device: &wgpu::Device,
        size: (u32, u32),
        capture_tx: SharedCaptureSlot,
        initial_gen: u64,
    ) -> Result<(Self, SharedTexture), RuntimeError> {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let (texture, extent) = Self::create_texture(device, size.0, size.1);
        let shared = Arc::new(Mutex::new((
            texture.clone(),
            extent.width,
            extent.height,
            initial_gen,
        )));
        Ok((
            Self {
                texture,
                size: extent,
                format,
                shared: Arc::clone(&shared),
                capture_tx,
                readback: Mutex::new(None),
            },
            shared,
        ))
    }
}

impl RenderTarget for SharedTextureTarget {
    type Frame = SharedTextureFrame;

    fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (texture, extent) = Self::create_texture(device, width, height);
        self.texture = texture.clone();
        self.size = extent;
        if let Ok(mut rb) = self.readback.lock() {
            *rb = None;
        }
        if let Ok(mut guard) = self.shared.lock() {
            let next_gen = guard.3.wrapping_add(1).max(1);
            *guard = (texture, extent.width, extent.height, next_gen);
        }
    }

    fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    fn width(&self) -> u32 {
        self.size.width
    }

    fn height(&self) -> u32 {
        self.size.height
    }

    fn get_next_texture(&mut self) -> Option<Self::Frame> {
        Some(SharedTextureFrame(
            self.texture.create_view(&wgpu::TextureViewDescriptor::default()),
        ))
    }

    fn submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        command_buffers: I,
        _frame: Self::Frame,
    ) -> wgpu::SubmissionIndex {
        let maybe_tx = self
            .capture_tx
            .try_lock()
            .ok()
            .and_then(|g| g.clone());
        let Some(tx) = maybe_tx.filter(|tx| !tx.is_full()) else {
            // Fast path (Offline or when capture channel is full): zero readback copy or GPU stall.
            return queue.submit(command_buffers);
        };

        let w = self.size.width;
        let h = self.size.height;
        if let Ok(mut rb_guard) = self.readback.lock() {
            let needs_alloc = rb_guard
                .as_ref()
                .is_none_or(|ring| ring.width != w || ring.height != h);
            if needs_alloc {
                *rb_guard = Some(AsyncReadbackRing::new(device, w, h, self.format));
            }
            if let Some(ring) = rb_guard.as_mut() {
                // Advance completed async map callbacks without blocking the main thread.
                let _ = device.poll(wgpu::PollType::Poll);

                // Harvest any finished readback slot first so the encoder receives the freshest copy.
                for slot in &ring.slots {
                    let st = slot.state.load(Ordering::Acquire);
                    if st == SLOT_READY {
                        if let Ok(mapped) = slot.buffer.slice(..).get_mapped_range() {
                            let row_len = slot.dims.unpadded_bytes_per_row;
                            let stride = slot.dims.padded_bytes_per_row as usize;
                            let mut rgba = Vec::with_capacity(slot.dims.height * row_len);
                            for chunk in mapped.chunks(stride) {
                                rgba.extend_from_slice(&chunk[..row_len]);
                            }
                            drop(mapped);
                            slot.buffer.unmap();
                            slot.state.store(SLOT_IDLE, Ordering::Release);
                            let _ = tx.try_send((rgba, slot.width, slot.height));
                        } else {
                            slot.buffer.unmap();
                            slot.state.store(SLOT_IDLE, Ordering::Release);
                        }
                    } else if st == SLOT_FAILED {
                        slot.state.store(SLOT_IDLE, Ordering::Release);
                    }
                }

                // Queue the current frame into an idle readback slot; skip if both are still in flight.
                let slot_count = ring.slots.len();
                let mut chosen = None;
                for offset in 0..slot_count {
                    let idx = (ring.next_slot + offset) % slot_count;
                    if ring.slots[idx].state.load(Ordering::Acquire) == SLOT_IDLE {
                        chosen = Some(idx);
                        break;
                    }
                }

                if let Some(idx) = chosen {
                    let slot = &ring.slots[idx];
                    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("bvn-stream-copy"),
                    });
                    encoder.copy_texture_to_buffer(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyBufferInfo {
                            buffer: &slot.buffer,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(slot.dims.padded_bytes_per_row),
                                rows_per_image: None,
                            },
                        },
                        self.size,
                    );
                    let index = queue.submit(command_buffers.into_iter().chain(Some(encoder.finish())));
                    slot.state.store(SLOT_IN_FLIGHT, Ordering::Release);
                    let flag = Arc::clone(&slot.state);
                    slot.buffer.slice(..).map_async(wgpu::MapMode::Read, move |res| {
                        let next = if res.is_ok() { SLOT_READY } else { SLOT_FAILED };
                        flag.store(next, Ordering::Release);
                    });
                    ring.next_slot = (idx + 1) % slot_count;
                    return index;
                }
            }
        }

        queue.submit(command_buffers)
    }
}

/// Wraps any `RenderBackend` and deterministically hashes every submitted frame's
/// `CommandList` into `digest_out` without relying on heap pointer addresses.
struct DigestingRenderer<R: RenderBackend> {
    inner: R,
    digest_out: Arc<AtomicU64>,
}

impl<R: RenderBackend> DigestingRenderer<R> {
    fn new(inner: R, digest_out: Arc<AtomicU64>) -> Self {
        Self { inner, digest_out }
    }
}

impl<R: RenderBackend + 'static> RenderBackend for DigestingRenderer<R> {
    fn viewport_dimensions(&self) -> ViewportDimensions {
        self.inner.viewport_dimensions()
    }

    fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions) {
        self.inner.set_viewport_dimensions(dimensions);
    }

    fn register_shape(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
    ) -> ShapeHandle {
        self.inner.register_shape(shape, bitmap_source)
    }

    fn register_shape_with_scale(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
        scale: f32,
    ) -> ShapeHandle {
        self.inner
            .register_shape_with_scale(shape, bitmap_source, scale)
    }

    fn render_offscreen(
        &mut self,
        handle: BitmapHandle,
        commands: CommandList,
        quality: StageQuality,
        bounds: PixelRegion,
    ) -> Option<Box<dyn SyncHandle>> {
        self.inner
            .render_offscreen(handle, commands, quality, bounds)
    }

    fn apply_filter(
        &mut self,
        source: BitmapHandle,
        source_point: (u32, u32),
        source_size: (u32, u32),
        destination: BitmapHandle,
        dest_point: (i32, i32),
        filter: Filter,
    ) -> Option<Box<dyn SyncHandle>> {
        self.inner.apply_filter(
            source,
            source_point,
            source_size,
            destination,
            dest_point,
            filter,
        )
    }

    fn is_filter_supported(&self, filter: &Filter) -> bool {
        self.inner.is_filter_supported(filter)
    }

    fn is_offscreen_supported(&self) -> bool {
        self.inner.is_offscreen_supported()
    }

    fn submit_frame(
        &mut self,
        clear: Color,
        commands: CommandList,
        cache_entries: Vec<BitmapCacheEntry>,
    ) {
        let digest = hash_frame(clear, &commands);
        self.digest_out.store(digest, Ordering::Relaxed);
        self.inner.submit_frame(clear, commands, cache_entries);
    }

    fn create_empty_texture(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Result<BitmapHandle, RenderError> {
        self.inner.create_empty_texture(width, height)
    }

    fn register_bitmap(&mut self, bitmap: Bitmap<'_>) -> Result<BitmapHandle, RenderError> {
        self.inner.register_bitmap(bitmap)
    }

    fn update_texture(
        &mut self,
        handle: &BitmapHandle,
        bitmap: Bitmap<'_>,
        region: PixelRegion,
    ) -> Result<(), RenderError> {
        self.inner.update_texture(handle, bitmap, region)
    }

    fn create_context3d(&mut self, profile: Context3DProfile) -> Result<Box<dyn Context3D>, RenderError> {
        self.inner.create_context3d(profile)
    }

    fn debug_info(&self) -> Cow<'static, str> {
        self.inner.debug_info()
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn set_quality(&mut self, quality: StageQuality) {
        self.inner.set_quality(quality);
    }

    fn compile_pixelbender_shader(
        &mut self,
        shader: PixelBenderShader,
    ) -> Result<PixelBenderShaderHandle, RenderError> {
        self.inner.compile_pixelbender_shader(shader)
    }

    fn run_pixelbender_shader(
        &mut self,
        handle: PixelBenderShaderHandle,
        arguments: &[PixelBenderShaderArgument],
        target: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, RenderError> {
        self.inner
            .run_pixelbender_shader(handle, arguments, target)
    }

    fn resolve_sync_handle(
        &mut self,
        handle: Box<dyn SyncHandle>,
        with_rgba: RgbaBufRead,
    ) -> Result<(), RenderError> {
        self.inner.resolve_sync_handle(handle, with_rgba)
    }
}

fn norm_f32(v: f32) -> u32 {
    if v == 0.0 { 0.0f32.to_bits() } else { v.to_bits() }
}

fn hash_matrix(hasher: &mut blake3::Hasher, m: &Matrix) {
    hasher.update(&norm_f32(m.a).to_le_bytes());
    hasher.update(&norm_f32(m.b).to_le_bytes());
    hasher.update(&norm_f32(m.c).to_le_bytes());
    hasher.update(&norm_f32(m.d).to_le_bytes());
    hasher.update(&m.tx.get().to_le_bytes());
    hasher.update(&m.ty.get().to_le_bytes());
}

fn hash_command_list(hasher: &mut blake3::Hasher, list: &CommandList) {
    hasher.update(&(list.commands.len() as u64).to_le_bytes());
    for cmd in &list.commands {
        match cmd {
            Command::RenderBitmap {
                transform,
                smoothing,
                region,
                ..
            } => {
                hasher.update(&[1]);
                hash_matrix(hasher, &transform.matrix);
                hasher.update(&[*smoothing as u8]);
                hasher.update(&region.x_min.to_le_bytes());
                hasher.update(&region.y_min.to_le_bytes());
                hasher.update(&region.x_max.to_le_bytes());
                hasher.update(&region.y_max.to_le_bytes());
            }
            Command::RenderShape { transform, .. } => {
                hasher.update(&[2]);
                hash_matrix(hasher, &transform.matrix);
            }
            Command::RenderStage3D { transform, .. } => {
                hasher.update(&[3]);
                hash_matrix(hasher, &transform.matrix);
            }
            Command::DrawRect { color, matrix } => {
                hasher.update(&[4, color.r, color.g, color.b, color.a]);
                hash_matrix(hasher, matrix);
            }
            Command::DrawLine { color, matrix } => {
                hasher.update(&[5, color.r, color.g, color.b, color.a]);
                hash_matrix(hasher, matrix);
            }
            Command::DrawLineRect { color, matrix } => {
                hasher.update(&[6, color.r, color.g, color.b, color.a]);
                hash_matrix(hasher, matrix);
            }
            Command::PushMask => {
                hasher.update(&[7]);
            }
            Command::ActivateMask => {
                hasher.update(&[8]);
            }
            Command::DeactivateMask => {
                hasher.update(&[9]);
            }
            Command::PopMask => {
                hasher.update(&[10]);
            }
            Command::Blend(inner, mode) => {
                let mode_tag = match mode {
                    RenderBlendMode::Builtin(b) => *b as u8,
                    RenderBlendMode::Shader(_) => 255,
                };
                hasher.update(&[11, mode_tag]);
                hash_command_list(hasher, inner);
            }
            Command::RenderAlphaMask {
                maskee_commands,
                mask_commands,
            } => {
                hasher.update(&[12]);
                hash_command_list(hasher, maskee_commands);
                hash_command_list(hasher, mask_commands);
            }
        }
    }
}

fn hash_frame(clear: Color, commands: &CommandList) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&[clear.r, clear.g, clear.b, clear.a]);
    hash_command_list(&mut hasher, commands);
    let out = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&out.as_bytes()[..8]);
    u64::from_le_bytes(bytes)
}

enum BackendKind {
    Headless,
    Wgpu {
        descriptors: Arc<Descriptors>,
        shared_target: SharedTexture,
        capture_tx: SharedCaptureSlot,
    },
}

/// Ruffle-backed `GameRuntime` supporting both headless deterministic
/// verification and native `wgpu` rendering for `bvn-app`.
pub struct RuffleRuntime {
    viewport_w: u32,
    viewport_h: u32,
    quality: RenderQuality,
    backend_kind: BackendKind,
    player: Option<Arc<Mutex<Player>>>,
    swf_bytes: Option<Vec<u8>>,
    remapper: InputRemapper,
    last_digest: Arc<AtomicU64>,
    digest_tick: AtomicU64,
    rendered_once: bool,
    tick_count: u64,
    offline_storage_dir: Option<PathBuf>,
    online: bool,
}

impl RuffleRuntime {
    pub fn new_headless(viewport_w: u32, viewport_h: u32) -> Self {
        Self {
            viewport_w: viewport_w.max(1),
            viewport_h: viewport_h.max(1),
            quality: RenderQuality::High,
            backend_kind: BackendKind::Headless,
            player: None,
            swf_bytes: None,
            remapper: InputRemapper::new(KeyBindingSet::default_p1(), KeyBindingSet::default_p2()),
            last_digest: Arc::new(AtomicU64::new(0)),
            digest_tick: AtomicU64::new(u64::MAX),
            rendered_once: false,
            tick_count: 0,
            offline_storage_dir: None,
            online: false,
        }
    }

    pub fn new_wgpu(
        descriptors: Arc<Descriptors>,
        viewport_w: u32,
        viewport_h: u32,
        offline_storage_dir: Option<PathBuf>,
    ) -> Result<Self, RuntimeError> {
        let w = viewport_w.max(1);
        let h = viewport_h.max(1);
        let capture_tx: SharedCaptureSlot = Arc::new(Mutex::new(None));
        let (_, shared_target) =
            SharedTextureTarget::new(&descriptors.device, (w, h), Arc::clone(&capture_tx), 1)?;
        Ok(Self {
            viewport_w: w,
            viewport_h: h,
            quality: RenderQuality::High,
            backend_kind: BackendKind::Wgpu {
                descriptors,
                shared_target,
                capture_tx,
            },
            player: None,
            swf_bytes: None,
            remapper: InputRemapper::new(KeyBindingSet::default_p1(), KeyBindingSet::default_p2()),
            last_digest: Arc::new(AtomicU64::new(0)),
            digest_tick: AtomicU64::new(u64::MAX),
            rendered_once: false,
            tick_count: 0,
            offline_storage_dir,
            online: false,
        })
    }

    pub fn set_bindings(&mut self, p1: KeyBindingSet, p2: KeyBindingSet) {
        self.remapper.update_bindings(p1, p2);
    }

    pub fn set_quality(&mut self, quality: RenderQuality) {
        self.quality = quality;
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            guard.set_quality(quality.to_stage_quality());
        }
    }

    pub fn set_viewport_size(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        self.viewport_w = w;
        self.viewport_h = h;
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            guard.set_viewport_dimensions(ViewportDimensions {
                width: w,
                height: h,
                scale_factor: 1.0,
            });
        }
    }

    pub fn stage_size(&self) -> (u32, u32) {
        (self.viewport_w, self.viewport_h)
    }

    /// Renders a Ruffle frame only on initial display or when Flash invalidated the stage
    /// (`player.needs_render()`). Returns `true` if a new frame was rendered.
    pub fn render_frame(&mut self) -> bool {
        let Some(player) = &self.player else {
            return false;
        };
        let Ok(mut guard) = player.lock() else {
            return false;
        };
        if self.rendered_once && !guard.needs_render() {
            return false;
        }
        guard.render();
        self.rendered_once = true;
        self.digest_tick.store(self.tick_count, Ordering::Relaxed);
        true
    }

    pub fn wgpu_texture(&self) -> Option<(wgpu::Texture, u32, u32, u64)> {
        match &self.backend_kind {
            BackendKind::Wgpu { shared_target, .. } => shared_target.lock().ok().map(|g| g.clone()),
            BackendKind::Headless => None,
        }
    }

    pub fn enable_frame_capture(&self, tx: Option<FrameCaptureSender>) {
        if let BackendKind::Wgpu { capture_tx, .. } = &self.backend_kind
            && let Ok(mut guard) = capture_tx.lock()
        {
            *guard = tx;
        }
    }

    pub fn player(&self) -> Option<&Arc<Mutex<Player>>> {
        self.player.as_ref()
    }

    pub fn tick_count(&self) -> u64 {
        self.tick_count
    }

    pub fn raw_frame_digest(&self) -> u64 {
        if self.digest_tick.load(Ordering::Relaxed) != self.tick_count
            && let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            guard.render();
            self.digest_tick.store(self.tick_count, Ordering::Relaxed);
        }
        self.last_digest.load(Ordering::Relaxed)
    }

    pub fn send_raw_key(&mut self, key: LogicalKey, pressed: bool) {
        let Some(player) = &self.player else {
            return;
        };
        if let Ok(mut guard) = player.lock() {
            let desc = to_ruffle_key(key);
            let event = if pressed {
                PlayerEvent::KeyDown { key: desc }
            } else {
                PlayerEvent::KeyUp { key: desc }
            };
            guard.handle_event(event);
        }
    }

    pub fn send_mouse_move(&mut self, x: f64, y: f64) {
        if self.online {
            return; // The peer cannot see our pointer; the mouse would desync the match.
        }
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            guard.handle_event(PlayerEvent::MouseMove { x, y });
        }
    }

    pub fn send_mouse_button(
        &mut self,
        x: f64,
        y: f64,
        button: ruffle_core::events::MouseButton,
        pressed: bool,
    ) {
        if self.online {
            return;
        }
        if let Some(player) = &self.player
            && let Ok(mut guard) = player.lock()
        {
            let event = if pressed {
                PlayerEvent::MouseDown { x, y, button, index: Some(1) }
            } else {
                PlayerEvent::MouseUp { x, y, button }
            };
            guard.handle_event(event);
        }
    }

    fn build_player(&mut self, swf_bytes: &[u8], mode: RuntimeMode) -> Result<(), RuntimeError> {
        let movie = SwfMovieData::from_data(swf_bytes, "file:///game.swf".into(), None, None)
            .map_err(|e| RuntimeError::SwfLoad(e.to_string()))?;

        let mut builder = PlayerBuilder::new()
            .with_movie(movie)
            .with_viewport_dimensions(self.viewport_w, self.viewport_h, 1.0)
            .with_quality(self.quality.to_stage_quality())
            .with_letterbox(Letterbox::On)
            .with_default_font(true)
            .with_autoplay(true)
            // Streaming loads as much per frame as the clock allows, which differs between computers.
            .with_load_behavior(LoadBehavior::Blocking)
            .with_max_execution_duration(std::time::Duration::MAX);

        match &self.backend_kind {
            BackendKind::Headless => {
                let null_renderer = NullRenderer::new(ViewportDimensions {
                    width: self.viewport_w,
                    height: self.viewport_h,
                    scale_factor: 1.0,
                });
                let renderer = DigestingRenderer::new(null_renderer, Arc::clone(&self.last_digest));
                builder = builder
                    .with_renderer(renderer)
                    .with_audio(NullAudioBackend::new());
            }
            BackendKind::Wgpu {
                descriptors,
                shared_target,
                capture_tx,
            } => {
                let next_gen = shared_target
                    .lock()
                    .map(|g| g.3.wrapping_add(1).max(1))
                    .unwrap_or(1);
                let (target, new_shared) = SharedTextureTarget::new(
                    &descriptors.device,
                    (self.viewport_w, self.viewport_h),
                    Arc::clone(capture_tx),
                    next_gen,
                )?;
                if let Ok(mut guard) = shared_target.lock()
                    && let Ok(src) = new_shared.lock()
                {
                    *guard = src.clone();
                }
                let target_with_shared = SharedTextureTarget {
                    texture: target.texture,
                    size: target.size,
                    format: target.format,
                    shared: Arc::clone(shared_target),
                    capture_tx: Arc::clone(capture_tx),
                    readback: Mutex::new(None),
                };
                let wgpu_backend = WgpuRenderBackend::new(Arc::clone(descriptors), target_with_shared)
                    .map_err(|e| RuntimeError::Renderer(e.to_string()))?;
                builder = builder
                    .with_renderer(wgpu_backend)
                    .with_audio(SyncAudioBackend::open_default());
            }
        }

        match mode {
            RuntimeMode::Offline => {
                let storage: Box<dyn StorageBackend> = match &self.offline_storage_dir {
                    Some(dir) => Box::new(DiskStorageBackend::new(dir.clone())),
                    None => Box::new(MemoryStorageBackend::default()),
                };
                builder = builder.with_storage(storage);
            }
            RuntimeMode::Online { rng_seed } => {
                let dt = deterministic_datetime_from_seed(rng_seed);
                let locale = DeterministicLocaleBackend::new(dt).with_time_progression();
                builder = builder
                    .with_tick_mode(TickMode::ConstantRate)
                    .with_locale(locale)
                    .with_storage(Box::new(MemoryStorageBackend::default()));
            }
        }

        let player = builder.build();
        if let Ok(mut guard) = player.lock()
        {
            guard.set_gc_interval(Some(GC_INTERVAL_TICKS));
            register_fonts(&mut guard);
        }
        self.player = Some(player);
        self.online = matches!(mode, RuntimeMode::Online { .. });
        self.tick_count = 0;
        self.last_digest.store(0, Ordering::Relaxed);
        self.digest_tick.store(u64::MAX, Ordering::Relaxed);
        self.rendered_once = false;
        let _ = self.remapper.release_all();
        Ok(())
    }

    fn apply_diffs(&mut self, diffs: Vec<KeyEventDiff>) {
        let Some(player) = &self.player else {
            return;
        };
        if diffs.is_empty() {
            return;
        }
        if let Ok(mut guard) = player.lock() {
            for diff in diffs {
                let desc = to_ruffle_key(diff.key);
                let event = if diff.pressed {
                    PlayerEvent::KeyDown { key: desc }
                } else {
                    PlayerEvent::KeyUp { key: desc }
                };
                guard.handle_event(event);
            }
        }
    }
}

impl GameRuntime for RuffleRuntime {
    fn load_swf(&mut self, swf_bytes: &[u8], mode: RuntimeMode) -> Result<(), RuntimeError> {
        self.swf_bytes = Some(swf_bytes.to_vec());
        self.build_player(swf_bytes, mode)
    }

    fn reset_match(&mut self, rng_seed: u64) -> Result<(), RuntimeError> {
        let bytes = self.swf_bytes.clone().ok_or(RuntimeError::NotLoaded)?;
        self.build_player(&bytes, RuntimeMode::Online { rng_seed })
    }

    fn apply_player_inputs(&mut self, p1: BvnInputMask, p2: BvnInputMask) {
        let diffs = self.remapper.diff_events(p1, p2);
        self.apply_diffs(diffs);
    }

    fn tick_fixed(&mut self) {
        let Some(player) = &self.player else {
            return;
        };
        if let Ok(mut guard) = player.lock() {
            guard.tick(FloatDuration::from_millis(FIXED_FRAME_MS));
            // Whether this frame gets drawn is up to the display and must not affect the game.
            guard.settle_before_render();
            if matches!(self.backend_kind, BackendKind::Headless) {
                guard.render();
                self.digest_tick
                    .store(self.tick_count.saturating_add(1), Ordering::Relaxed);
            }
        }
        self.tick_count = self.tick_count.saturating_add(1);
    }

    fn state_digest(&self) -> u64 {
        self.player
            .as_ref()
            .and_then(|player| player.lock().ok().map(|mut guard| guard.sync_digest()))
            .unwrap_or(0)
    }

    fn release_all_inputs(&mut self) {
        let diffs = self.remapper.release_all();
        self.apply_diffs(diffs);
    }

    fn set_quality(&mut self, quality: RenderQuality) {
        RuffleRuntime::set_quality(self, quality);
    }

    fn set_viewport_size(&mut self, width: u32, height: u32) {
        RuffleRuntime::set_viewport_size(self, width, height);
    }
}

/// Some of the game's text is Chinese and uses device fonts. Text metrics are visible to scripts, so
/// every peer must use this font rather than whatever its system has installed.
fn register_fonts(player: &mut Player) {
    const NAME: &str = "Noto Sans CJK SC";
    player.register_device_font(FontDefinition::FontFile {
        name: NAME.into(),
        is_bold: false,
        is_italic: false,
        data: FontFileData::new(
            include_bytes!("../assets/NotoSansSC-subset.otf").as_slice(),
        ),
        index: 0,
    });
    for font in [
        DefaultFont::Sans,
        DefaultFont::Serif,
        DefaultFont::Typewriter,
        DefaultFont::JapaneseGothic,
        DefaultFont::JapaneseGothicMono,
        DefaultFont::JapaneseMincho,
    ] {
        player.set_default_font(font, vec!["Noto Sans".into(), NAME.into()]);
    }
}

fn deterministic_datetime_from_seed(rng_seed: u64) -> DateTime<FixedOffset> {
    let offset = FixedOffset::east_opt(0).expect("UTC offset");
    let micros = 1_700_000_000_000_000i64 + (rng_seed & 0x7FFF_FFFF) as i64;
    offset
        .timestamp_micros(micros)
        .single()
        .expect("valid deterministic timestamp")
}

fn to_ruffle_key(key: LogicalKey) -> KeyDescriptor {
    match key {
        LogicalKey::A => char_key(PhysicalKey::KeyA, 'a'),
        LogicalKey::B => char_key(PhysicalKey::KeyB, 'b'),
        LogicalKey::C => char_key(PhysicalKey::KeyC, 'c'),
        LogicalKey::D => char_key(PhysicalKey::KeyD, 'd'),
        LogicalKey::E => char_key(PhysicalKey::KeyE, 'e'),
        LogicalKey::F => char_key(PhysicalKey::KeyF, 'f'),
        LogicalKey::G => char_key(PhysicalKey::KeyG, 'g'),
        LogicalKey::H => char_key(PhysicalKey::KeyH, 'h'),
        LogicalKey::I => char_key(PhysicalKey::KeyI, 'i'),
        LogicalKey::J => char_key(PhysicalKey::KeyJ, 'j'),
        LogicalKey::K => char_key(PhysicalKey::KeyK, 'k'),
        LogicalKey::L => char_key(PhysicalKey::KeyL, 'l'),
        LogicalKey::M => char_key(PhysicalKey::KeyM, 'm'),
        LogicalKey::N => char_key(PhysicalKey::KeyN, 'n'),
        LogicalKey::O => char_key(PhysicalKey::KeyO, 'o'),
        LogicalKey::P => char_key(PhysicalKey::KeyP, 'p'),
        LogicalKey::Q => char_key(PhysicalKey::KeyQ, 'q'),
        LogicalKey::R => char_key(PhysicalKey::KeyR, 'r'),
        LogicalKey::S => char_key(PhysicalKey::KeyS, 's'),
        LogicalKey::T => char_key(PhysicalKey::KeyT, 't'),
        LogicalKey::U => char_key(PhysicalKey::KeyU, 'u'),
        LogicalKey::V => char_key(PhysicalKey::KeyV, 'v'),
        LogicalKey::W => char_key(PhysicalKey::KeyW, 'w'),
        LogicalKey::X => char_key(PhysicalKey::KeyX, 'x'),
        LogicalKey::Y => char_key(PhysicalKey::KeyY, 'y'),
        LogicalKey::Z => char_key(PhysicalKey::KeyZ, 'z'),
        LogicalKey::Digit0 => char_key(PhysicalKey::Digit0, '0'),
        LogicalKey::Digit1 => char_key(PhysicalKey::Digit1, '1'),
        LogicalKey::Digit2 => char_key(PhysicalKey::Digit2, '2'),
        LogicalKey::Digit3 => char_key(PhysicalKey::Digit3, '3'),
        LogicalKey::Digit4 => char_key(PhysicalKey::Digit4, '4'),
        LogicalKey::Digit5 => char_key(PhysicalKey::Digit5, '5'),
        LogicalKey::Digit6 => char_key(PhysicalKey::Digit6, '6'),
        LogicalKey::Digit7 => char_key(PhysicalKey::Digit7, '7'),
        LogicalKey::Digit8 => char_key(PhysicalKey::Digit8, '8'),
        LogicalKey::Digit9 => char_key(PhysicalKey::Digit9, '9'),
        LogicalKey::Numpad0 => numpad_key(PhysicalKey::Numpad0, '0'),
        LogicalKey::Numpad1 => numpad_key(PhysicalKey::Numpad1, '1'),
        LogicalKey::Numpad2 => numpad_key(PhysicalKey::Numpad2, '2'),
        LogicalKey::Numpad3 => numpad_key(PhysicalKey::Numpad3, '3'),
        LogicalKey::Numpad4 => numpad_key(PhysicalKey::Numpad4, '4'),
        LogicalKey::Numpad5 => numpad_key(PhysicalKey::Numpad5, '5'),
        LogicalKey::Numpad6 => numpad_key(PhysicalKey::Numpad6, '6'),
        LogicalKey::Numpad7 => numpad_key(PhysicalKey::Numpad7, '7'),
        LogicalKey::Numpad8 => numpad_key(PhysicalKey::Numpad8, '8'),
        LogicalKey::Numpad9 => numpad_key(PhysicalKey::Numpad9, '9'),
        LogicalKey::Up => named_key(PhysicalKey::ArrowUp, NamedKey::ArrowUp, KeyLocation::Standard),
        LogicalKey::Down => {
            named_key(PhysicalKey::ArrowDown, NamedKey::ArrowDown, KeyLocation::Standard)
        }
        LogicalKey::Left => {
            named_key(PhysicalKey::ArrowLeft, NamedKey::ArrowLeft, KeyLocation::Standard)
        }
        LogicalKey::Right => {
            named_key(PhysicalKey::ArrowRight, NamedKey::ArrowRight, KeyLocation::Standard)
        }
        LogicalKey::Enter => named_key(PhysicalKey::Enter, NamedKey::Enter, KeyLocation::Standard),
        LogicalKey::Space => char_key(PhysicalKey::Space, ' '),
        LogicalKey::Escape => {
            named_key(PhysicalKey::Escape, NamedKey::Escape, KeyLocation::Standard)
        }
        LogicalKey::Backspace => {
            named_key(PhysicalKey::Backspace, NamedKey::Backspace, KeyLocation::Standard)
        }
        LogicalKey::Tab => named_key(PhysicalKey::Tab, NamedKey::Tab, KeyLocation::Standard),
        LogicalKey::ShiftLeft => {
            named_key(PhysicalKey::ShiftLeft, NamedKey::Shift, KeyLocation::Left)
        }
        LogicalKey::ShiftRight => {
            named_key(PhysicalKey::ShiftRight, NamedKey::Shift, KeyLocation::Right)
        }
        LogicalKey::ControlLeft => {
            named_key(PhysicalKey::ControlLeft, NamedKey::Control, KeyLocation::Left)
        }
    }
}

fn char_key(physical_key: PhysicalKey, ch: char) -> KeyDescriptor {
    KeyDescriptor {
        physical_key,
        logical_key: RuffleLogicalKey::Character(ch),
        key_location: KeyLocation::Standard,
    }
}

fn numpad_key(physical_key: PhysicalKey, ch: char) -> KeyDescriptor {
    KeyDescriptor {
        physical_key,
        logical_key: RuffleLogicalKey::Character(ch),
        key_location: KeyLocation::Numpad,
    }
}

fn named_key(
    physical_key: PhysicalKey,
    name: NamedKey,
    key_location: KeyLocation,
) -> KeyDescriptor {
    KeyDescriptor {
        physical_key,
        logical_key: RuffleLogicalKey::Named(name),
        key_location,
    }
}
