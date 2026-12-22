use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use bvn_app::app::{InputState, OnlineController};
use bvn_app::assets::{discover_swf, offline_storage_dir};
use bvn_app::config::{AppConfig, HudMode};
use bvn_app::overlay::{OverlayAction, draw_overlay};
use bvn_protocol::BvnInputMask;
use bvn_runtime::{AudioTap, GameRuntime, LogicalKey, RuffleRuntime, TeeCpalAudioBackend};
use clap::Parser;
use egui::{Color32, Pos2, Rect, TextureId, Vec2};
use ruffle_core::backend::audio::{AudioBackend, NullAudioBackend};
use ruffle_core::events::MouseButton as RuffleMouseButton;
use ruffle_render_wgpu::backend::{create_wgpu_instance, request_adapter_and_device};
use ruffle_render_wgpu::descriptors::Descriptors;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const FIXED_DT: Duration = Duration::from_nanos(16_666_667);
const STAGE_W: u32 = 800;
const STAGE_H: u32 = 600;

#[derive(Debug, Parser)]
#[command(name = "bvn-reborn", about = "Bleach vs Naruto 3.3 Native Rust + P2P")]
struct CliArgs {
    /// Path to Bleach vs Naruto 3.3 game.swf
    #[arg(long)]
    swf: Option<PathBuf>,
    /// Log FPS, tick/render ms, and RSS memory every 2 seconds
    #[arg(long)]
    perf_log: bool,
    /// Enable verbose app/runtime/network debug logs (implies --perf-log)
    #[arg(long)]
    debug: bool,
    /// Disable automatic background download when no local game.swf is found
    #[arg(long)]
    no_auto_download: bool,
}

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    descriptors: Arc<Descriptors>,
    egui_ctx: egui::Context,
    egui_winit: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    local_texture_id: Option<TextureId>,
    local_texture_gen: u64,
    remote_texture: Option<(wgpu::Texture, u16, u16, TextureId)>,
    last_stage_rect: Rect,
}

struct AppRunner {
    tokio_rt: tokio::runtime::Runtime,
    cli_swf: Option<PathBuf>,
    no_auto_download: bool,
    perf_log: bool,
    config: AppConfig,
    input: InputState,
    gpu: Option<GpuState>,
    controller: Option<OnlineController<RuffleRuntime>>,
    pending_mouse_pos: Option<(f64, f64)>,
    start_instant: Instant,
    last_tick: Instant,
    accumulator: Duration,
    perf_window_start: Instant,
    last_perf_log: Instant,
    last_anomaly_log: Instant,
    perf_frames: u32,
    perf_swf_renders: u32,
    accum_tick_ms: f64,
    accum_swf_render_ms: f64,
    accum_egui_present_ms: f64,
    last_tick_ms: f64,
    max_frame_ms: f64,
    rss_high_water_mb: u32,
}

impl AppRunner {
    fn new(cli: CliArgs) -> Result<Self> {
        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let config = AppConfig::load_or_default();
        let input = InputState::new(config.p1_bindings.clone(), config.p2_bindings.clone());
        let now = Instant::now();

        Ok(Self {
            tokio_rt,
            cli_swf: cli.swf,
            no_auto_download: cli.no_auto_download,
            perf_log: cli.perf_log || cli.debug,
            config,
            input,
            gpu: None,
            controller: None,
            pending_mouse_pos: None,
            start_instant: now,
            last_tick: now,
            accumulator: Duration::ZERO,
            perf_window_start: now,
            last_perf_log: now,
            last_anomaly_log: now,
            perf_frames: 0,
            perf_swf_renders: 0,
            accum_tick_ms: 0.0,
            accum_swf_render_ms: 0.0,
            accum_egui_present_ms: 0.0,
            last_tick_ms: 0.0,
            max_frame_ms: 0.0,
            rss_high_water_mb: 0,
        })
    }

    fn init_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let attrs = WindowAttributes::default()
            .with_title("Bleach vs Naruto 3.3 Reborn")
            .with_inner_size(LogicalSize::new(STAGE_W, STAGE_H));
        let window = Arc::new(event_loop.create_window(attrs)?);
        let size = window.inner_size();

        let instance = create_wgpu_instance(
            wgpu::Backends::all(),
            wgpu::BackendOptions::default(),
            Some(Box::new(event_loop.owned_display_handle())),
        );
        let surface = instance.create_surface(Arc::clone(&window))?;
        let (adapter, device, queue) = self
            .tokio_rt
            .block_on(request_adapter_and_device(
                wgpu::Backends::all(),
                &instance,
                Some(&surface),
                wgpu::PowerPreference::HighPerformance,
            ))
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let surface_format = [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Bgra8Unorm]
            .into_iter()
            .find(|f| caps.formats.contains(f))
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| anyhow::anyhow!("no supported wgpu surface formats"))?;
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .ok_or_else(|| anyhow::anyhow!("no supported wgpu alpha modes"))?;

        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&device, &surface_config);

        let adapter_info = adapter.get_info();
        tracing::info!(
            gpu = %adapter_info.name,
            backend = ?adapter_info.backend,
            device_type = ?adapter_info.device_type,
            driver = %adapter_info.driver,
            driver_info = %adapter_info.driver_info,
            surface_format = ?surface_format,
            present_mode = ?surface_config.present_mode,
            scale_factor = window.scale_factor(),
            "graphics initialized"
        );

        let descriptors = Arc::new(Descriptors::new(instance, adapter, device, queue));
        let egui_ctx = egui::Context::default();
        egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let mut egui_winit = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            None,
            None,
            None,
        );
        egui_winit.set_max_texture_side(descriptors.limits.max_texture_dimension_2d as usize);

        let egui_renderer = egui_wgpu::Renderer::new(
            &descriptors.device,
            surface_format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: false,
            },
        );

        let audio_tap: AudioTap = Arc::new(Mutex::new(None));
        let audio_tap_factory = Arc::clone(&audio_tap);

        let (stage_w, stage_h) = self.config.stream_resolution.dimensions();
        let runtime = RuffleRuntime::new_wgpu(
            Arc::clone(&descriptors),
            stage_w,
            stage_h,
            offline_storage_dir(),
            move || match TeeCpalAudioBackend::new(Arc::clone(&audio_tap_factory)) {
                Ok(audio) => Box::new(audio) as Box<dyn AudioBackend>,
                Err(err) => {
                    tracing::warn!("audio init failed ({err}), using NullAudioBackend");
                    Box::new(NullAudioBackend::new())
                }
            },
        )?;

        let swf_path = discover_swf(
            self.cli_swf.as_deref(),
            self.config.last_swf_path.as_deref(),
        );
        let mut controller = OnlineController::new(
            self.tokio_rt.handle().clone(),
            runtime,
            swf_path,
            self.config.clone(),
        );
        controller.attach_host_audio_tap(audio_tap);
        if controller.has_swf() {
            if controller.config().last_swf_path != self.config.last_swf_path {
                controller.save_config();
            }
        } else if !self.no_auto_download {
            controller.start_auto_download_swf();
        }

        self.controller = Some(controller);
        self.gpu = Some(GpuState {
            window,
            surface,
            surface_config,
            descriptors,
            egui_ctx,
            egui_winit,
            egui_renderer,
            local_texture_id: None,
            local_texture_gen: 0,
            remote_texture: None,
            last_stage_rect: Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(STAGE_W as f32, STAGE_H as f32),
            ),
        });
        Ok(())
    }

    fn flush_pending_mouse_move(&mut self) {
        let Some((sx, sy)) = self.pending_mouse_pos.take() else {
            return;
        };
        if let Some(ctrl) = &mut self.controller
            && !ctrl.state().menu_open
            && !ctrl.is_guest_viewing()
        {
            ctrl.runtime_mut().send_mouse_move(sx, sy);
        }
    }

    fn step_simulation(&mut self) {
        let t0 = Instant::now();
        self.flush_pending_mouse_move();

        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        self.accumulator = (self.accumulator + elapsed).min(FIXED_DT * 2);
        let now_ms = now.duration_since(self.start_instant).as_millis() as u64;

        let mut ticks = 0;
        while self.accumulator >= FIXED_DT && ticks < 2 {
            self.accumulator -= FIXED_DT;
            ticks += 1;
            let Some(ctrl) = &mut self.controller else {
                continue;
            };
            let menu_blocks_game = ctrl.state().menu_open;

            if ctrl.is_guest_viewing() || ctrl.is_hosting_streaming() {
                let local_mask = if menu_blocks_game {
                    BvnInputMask::empty()
                } else {
                    self.input.local_p1_mask()
                };
                ctrl.step(local_mask, now_ms);
            } else {
                ctrl.step(BvnInputMask::empty(), now_ms);
                if ctrl.has_swf() && !menu_blocks_game {
                    let (p1, p2) = self.input.offline_p1_p2_masks();
                    ctrl.runtime_mut().apply_player_inputs(p1, p2);
                    ctrl.runtime_mut().tick_fixed();
                } else if ctrl.has_swf() && menu_blocks_game {
                    ctrl.runtime_mut().release_all_inputs();
                }
            }
        }
        let tick_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.last_tick_ms = tick_ms;
        self.accum_tick_ms += tick_ms;
    }

    fn render(&mut self) {
        let r0 = Instant::now();
        let now_ms = r0.duration_since(self.start_instant).as_millis() as u64;
        let Some(ctrl) = &mut self.controller else {
            return;
        };

        ctrl.poll_media_queues(now_ms);
        let is_guest = ctrl.is_guest_viewing();
        let mut swf_render_ms = 0.0;
        let mut swf_rendered = false;
        let remote_frame = if is_guest {
            ctrl.take_latest_remote_frame()
        } else {
            if ctrl.has_swf() {
                let s0 = Instant::now();
                if ctrl.runtime_mut().render_frame() {
                    swf_rendered = true;
                    swf_render_ms = s0.elapsed().as_secs_f64() * 1000.0;
                }
            }
            None
        };
        let local_tex_info = if is_guest {
            None
        } else {
            ctrl.runtime().wgpu_texture()
        };
        let has_swf = ctrl.has_swf();
        let swf_download_progress = ctrl.state().swf_download_progress;

        let Some(gpu) = &mut self.gpu else {
            return;
        };

        let active_tex = if is_guest {
            if let Some((rgba, w, h)) = remote_frame {
                let needs_recreate = gpu
                    .remote_texture
                    .as_ref()
                    .is_none_or(|(_, tw, th, _)| *tw != w || *th != h);

                if needs_recreate {
                    if let Some((_, _, _, old_id)) = gpu.remote_texture.take() {
                        gpu.egui_renderer.free_texture(&old_id);
                    }
                    let tex = gpu.descriptors.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("bvn-remote-video-tex"),
                        size: wgpu::Extent3d {
                            width: w as u32,
                            height: h as u32,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
                    let id = gpu.egui_renderer.register_native_texture(
                        &gpu.descriptors.device,
                        &view,
                        wgpu::FilterMode::Linear,
                    );
                    gpu.remote_texture = Some((tex, w, h, id));
                }

                if let Some((tex, _, _, _)) = &gpu.remote_texture {
                    gpu.descriptors.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &rgba,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(w as u32 * 4),
                            rows_per_image: Some(h as u32),
                        },
                        wgpu::Extent3d {
                            width: w as u32,
                            height: h as u32,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
            gpu.remote_texture
                .as_ref()
                .map(|(_, w, h, id)| (*id, *w as f32, *h as f32))
        } else {
            if let Some((texture, _, _, tex_gen)) = local_tex_info {
                match gpu.local_texture_id {
                    None => {
                        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                        let id = gpu.egui_renderer.register_native_texture(
                            &gpu.descriptors.device,
                            &view,
                            wgpu::FilterMode::Linear,
                        );
                        gpu.local_texture_id = Some(id);
                        gpu.local_texture_gen = tex_gen;
                    }
                    Some(id) if tex_gen != gpu.local_texture_gen => {
                        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                        gpu.egui_renderer.update_egui_texture_from_wgpu_texture(
                            &gpu.descriptors.device,
                            &view,
                            wgpu::FilterMode::Linear,
                            id,
                        );
                        gpu.local_texture_gen = tex_gen;
                    }
                    Some(_) => {}
                }
            }
            if has_swf {
                let (sw, sh) = ctrl.runtime().stage_size();
                gpu.local_texture_id
                    .map(|id| (id, sw as f32, sh as f32))
            } else {
                None
            }
        };

        let raw_input = gpu.egui_winit.take_egui_input(&gpu.window);
        let mut new_stage_rect = gpu.last_stage_rect;
        let p1_bindings = ctrl.config().p1_bindings.clone();
        let mut pending_actions = Vec::new();

        let full_output = gpu.egui_ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(Color32::BLACK))
                .show(ui, |ui| {
                    let avail = ui.available_size();
                    if let Some((id, tex_w, tex_h)) = active_tex {
                        let scale = (avail.x / tex_w).min(avail.y / tex_h);
                        let fitted = Vec2::new(tex_w * scale, tex_h * scale);
                        let top_left = ui.min_rect().min + (avail - fitted) * 0.5;
                        let rect = Rect::from_min_size(top_left, fitted);
                        new_stage_rect = rect;
                        ui.put(
                            rect,
                            egui::Image::new(egui::load::SizedTexture::new(id, fitted)),
                        );
                    } else if is_guest {
                        ui.centered_and_justified(|ui| {
                            ui.colored_label(
                                Color32::WHITE,
                                "Connected to Host — waiting for first video frame...",
                            );
                        });
                    } else if let Some((done, total)) = swf_download_progress {
                        let pct = if total > 0 {
                            (done as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
                        } else {
                            0.0
                        };
                        ui.centered_and_justified(|ui| {
                            ui.colored_label(
                                Color32::WHITE,
                                format!(
                                    "Downloading game.swf ({:.1} / {:.1} MB, {:.0}%)...",
                                    done as f64 / 1_048_576.0,
                                    total as f64 / 1_048_576.0,
                                    pct
                                ),
                            );
                        });
                    } else {
                        ui.centered_and_justified(|ui| {
                            ui.colored_label(
                                Color32::WHITE,
                                "Press F1 to select game.swf or join a Host Room",
                            );
                        });
                    }
                });

            pending_actions = draw_overlay(ctrl.state_mut(), ui.ctx(), &p1_bindings, has_swf);
        });
        gpu.last_stage_rect = new_stage_rect;

        gpu.egui_winit
            .handle_platform_output(&gpu.window, full_output.platform_output);

        for (id, deltas) in &full_output.textures_delta.set {
            for delta in deltas {
                gpu.egui_renderer.update_texture(
                    &gpu.descriptors.device,
                    &gpu.descriptors.queue,
                    *id,
                    delta,
                );
            }
        }

        let surface_tex = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                gpu.surface
                    .configure(&gpu.descriptors.device, &gpu.surface_config);
                None
            }
            _ => None,
        };

        if let Some(surface_tex) = surface_tex {
            let view = surface_tex
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            let screen_desc = egui_wgpu::ScreenDescriptor {
                size_in_pixels: [gpu.surface_config.width, gpu.surface_config.height],
                pixels_per_point: gpu.window.scale_factor() as f32,
            };

            let tris = gpu
                .egui_ctx
                .tessellate(full_output.shapes, full_output.pixels_per_point);

            let mut encoder =
                gpu.descriptors
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("bvn-app-render"),
                    });

            let extra_cmds = gpu.egui_renderer.update_buffers(
                &gpu.descriptors.device,
                &gpu.descriptors.queue,
                &mut encoder,
                &tris,
                &screen_desc,
            );

            {
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bvn-app-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let mut pass_static = pass.forget_lifetime();
                gpu.egui_renderer
                    .render(&mut pass_static, &tris, &screen_desc);
            }

            gpu.descriptors
                .queue
                .submit(extra_cmds.into_iter().chain(std::iter::once(encoder.finish())));
            gpu.window.pre_present_notify();
            gpu.descriptors.queue.present(surface_tex);
        }

        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        for action in pending_actions {
            let rebind_updated = matches!(
                action,
                OverlayAction::UpdateP1Binding(_, _) | OverlayAction::ResetP1Bindings
            );
            ctrl.handle_action(action);
            if rebind_updated {
                let p1 = ctrl.config().p1_bindings.clone();
                let p2 = ctrl.config().p2_bindings.clone();
                self.input.update_bindings(p1, p2);
            }
        }

        let total_render_ms = r0.elapsed().as_secs_f64() * 1000.0;
        let egui_present_ms = (total_render_ms - swf_render_ms).max(0.0);
        let frame_total_ms = self.last_tick_ms + total_render_ms;
        self.last_tick_ms = 0.0;
        self.max_frame_ms = self.max_frame_ms.max(frame_total_ms);

        self.perf_frames += 1;
        if swf_rendered {
            self.perf_swf_renders += 1;
            self.accum_swf_render_ms += swf_render_ms;
        }
        self.accum_egui_present_ms += egui_present_ms;

        let now = Instant::now();
        let window_secs = now.duration_since(self.perf_window_start).as_secs_f32();
        if window_secs >= 0.5 && self.perf_frames > 0 {
            let frames = self.perf_frames as f32;
            let display_fps = frames / window_secs;
            let swf_fps = self.perf_swf_renders as f32 / window_secs;
            let avg_tick_ms = (self.accum_tick_ms / frames as f64) as f32;
            let avg_swf_render_ms =
                (self.accum_swf_render_ms / self.perf_swf_renders.max(1) as f64) as f32;
            let avg_egui_ms = (self.accum_egui_present_ms / frames as f64) as f32;
            let avg_render_ms =
                ((self.accum_swf_render_ms + self.accum_egui_present_ms) / frames as f64) as f32;
            let max_frame_ms = self.max_frame_ms as f32;
            let rss_mb = read_rss_mb();

            let (menu_open, has_swf) = if let Some(ctrl) = &mut self.controller {
                let has_swf = ctrl.has_swf();
                let st = ctrl.state_mut();
                st.fps = display_fps;
                st.frame_ms = avg_tick_ms + avg_render_ms;
                st.rss_mb = rss_mb;
                (st.menu_open, has_swf)
            } else {
                (true, false)
            };

            if self.perf_log && now.duration_since(self.last_perf_log) >= Duration::from_secs(2) {
                self.last_perf_log = now;
                tracing::info!(
                    "perf: display_fps={display_fps:.1} swf_fps={swf_fps:.1} tick={avg_tick_ms:.2}ms swf_render={avg_swf_render_ms:.2}ms egui_present={avg_egui_ms:.2}ms max_frame={max_frame_ms:.1}ms rss={rss_mb}MB"
                );
            }

            let rss_spike = self.rss_high_water_mb > 0 && rss_mb >= self.rss_high_water_mb + 64;
            if rss_mb > 0 {
                self.rss_high_water_mb = self.rss_high_water_mb.max(rss_mb);
            }
            if has_swf
                && !menu_open
                && now.duration_since(self.start_instant) > Duration::from_secs(5)
                && now.duration_since(self.last_anomaly_log) >= Duration::from_secs(3)
                && (max_frame_ms >= 40.0 || display_fps < 25.0 || rss_spike)
            {
                self.last_anomaly_log = now;
                tracing::warn!(
                    "perf anomaly: display_fps={display_fps:.1} swf_fps={swf_fps:.1} tick={avg_tick_ms:.2}ms swf_render={avg_swf_render_ms:.2}ms egui_present={avg_egui_ms:.2}ms max_frame={max_frame_ms:.1}ms rss={rss_mb}MB"
                );
            }

            self.perf_window_start = now;
            self.perf_frames = 0;
            self.perf_swf_renders = 0;
            self.accum_tick_ms = 0.0;
            self.accum_swf_render_ms = 0.0;
            self.accum_egui_present_ms = 0.0;
            self.max_frame_ms = 0.0;
        }
    }
}

impl ApplicationHandler for AppRunner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_none()
            && let Err(err) = self.init_gpu(event_loop)
        {
            tracing::error!("failed to initialize GPU/runtime: {err}");
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let resp = gpu.egui_winit.on_window_event(&gpu.window, &event);
        if resp.repaint {
            gpu.window.request_redraw();
        }

        match event {
            WindowEvent::CloseRequested => {
                if let Some(ctrl) = &mut self.controller {
                    ctrl.handle_action(OverlayAction::Disconnect);
                }
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    gpu.surface_config.width = size.width;
                    gpu.surface_config.height = size.height;
                    gpu.surface
                        .configure(&gpu.descriptors.device, &gpu.surface_config);
                }
            }
            WindowEvent::Focused(false) => {
                let _ = self.input.handle_focus_lost();
                if let Some(ctrl) = &mut self.controller
                    && !ctrl.is_guest_viewing()
                {
                    ctrl.runtime_mut().release_all_inputs();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if !event.repeat
                    && let PhysicalKey::Code(code) = event.physical_key
                {
                    let pressed = event.state == ElementState::Pressed;
                    if pressed && code == KeyCode::F1 {
                        if let Some(ctrl) = &mut self.controller {
                            ctrl.state_mut().menu_open = !ctrl.state().menu_open;
                            ctrl.state_mut().waiting_rebind = None;
                        }
                        return;
                    }
                    if pressed && code == KeyCode::F2 {
                        if let Some(ctrl) = &mut self.controller {
                            let next_mode = if ctrl.state().hud_mode == HudMode::Off {
                                HudMode::Compact
                            } else {
                                HudMode::Off
                            };
                            ctrl.handle_action(OverlayAction::SetHudMode(next_mode));
                        }
                        return;
                    }
                    if pressed && code == KeyCode::F3 {
                        if let Some(ctrl) = &mut self.controller {
                            let next_mode = match ctrl.state().hud_mode {
                                HudMode::Compact => HudMode::Detailed,
                                HudMode::Detailed | HudMode::Off => HudMode::Compact,
                            };
                            ctrl.handle_action(OverlayAction::SetHudMode(next_mode));
                        }
                        return;
                    }

                    if let Some(logical) = map_winit_key(code) {
                        if let Some(ctrl) = &mut self.controller
                            && pressed
                            && let Some(action) = ctrl.state_mut().waiting_rebind.take()
                        {
                            ctrl.handle_action(OverlayAction::UpdateP1Binding(action, logical));
                            let p1 = ctrl.config().p1_bindings.clone();
                            let p2 = ctrl.config().p2_bindings.clone();
                            self.input.update_bindings(p1, p2);
                            return;
                        }
                        self.input.handle_key_event(logical, pressed);
                        // Dispatch Guest input immediately on key edge instead of waiting up to 16.7ms.
                        if let Some(ctrl) = &mut self.controller
                            && ctrl.is_guest_viewing()
                            && !ctrl.state().menu_open
                        {
                            ctrl.flush_guest_input_immediate(self.input.local_p1_mask());
                        }
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let scale = gpu.window.scale_factor() as f32;
                let logical_pos = Pos2::new(position.x as f32 / scale, position.y as f32 / scale);
                let rect = gpu.last_stage_rect;
                if rect.width() > 0.0 && rect.height() > 0.0
                    && let Some(ctrl) = &self.controller
                    && !ctrl.state().menu_open
                    && !ctrl.is_guest_viewing()
                {
                    let (sw, sh) = ctrl.runtime().stage_size();
                    let sx = ((logical_pos.x - rect.min.x) / rect.width()) * sw as f32;
                    let sy = ((logical_pos.y - rect.min.y) / rect.height()) * sh as f32;
                    self.pending_mouse_pos = Some((sx as f64, sy as f64));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let btn = match button {
                    MouseButton::Left => Some(RuffleMouseButton::Left),
                    MouseButton::Right => Some(RuffleMouseButton::Right),
                    MouseButton::Middle => Some(RuffleMouseButton::Middle),
                    _ => None,
                };
                if let Some(btn) = btn
                    && let Some(pos) = gpu.egui_ctx.pointer_latest_pos()
                {
                    let rect = gpu.last_stage_rect;
                    if rect.contains(pos) {
                        self.flush_pending_mouse_move();
                        if let Some(ctrl) = &mut self.controller
                            && !ctrl.state().menu_open
                            && !ctrl.is_guest_viewing()
                        {
                            let (sw, sh) = ctrl.runtime().stage_size();
                            let sx = ((pos.x - rect.min.x) / rect.width()) * sw as f32;
                            let sy = ((pos.y - rect.min.y) / rect.height()) * sh as f32;
                            ctrl.runtime_mut().send_mouse_button(
                                sx as f64,
                                sy as f64,
                                btn,
                                state == ElementState::Pressed,
                            );
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.step_simulation();
                self.render();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let next = self.last_tick + FIXED_DT.saturating_sub(self.accumulator);
        event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        if Instant::now() >= next
            && let Some(gpu) = &self.gpu
        {
            gpu.window.request_redraw();
        }
    }
}

fn read_rss_mb() -> u32 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:")
                    && let Some(kb_str) = rest.split_whitespace().next()
                    && let Ok(kb) = kb_str.parse::<u64>()
                {
                    return (kb / 1024) as u32;
                }
            }
        }
    }
    0
}

fn map_winit_key(code: KeyCode) -> Option<LogicalKey> {
    Some(match code {
        KeyCode::KeyA => LogicalKey::A,
        KeyCode::KeyB => LogicalKey::B,
        KeyCode::KeyC => LogicalKey::C,
        KeyCode::KeyD => LogicalKey::D,
        KeyCode::KeyE => LogicalKey::E,
        KeyCode::KeyF => LogicalKey::F,
        KeyCode::KeyG => LogicalKey::G,
        KeyCode::KeyH => LogicalKey::H,
        KeyCode::KeyI => LogicalKey::I,
        KeyCode::KeyJ => LogicalKey::J,
        KeyCode::KeyK => LogicalKey::K,
        KeyCode::KeyL => LogicalKey::L,
        KeyCode::KeyM => LogicalKey::M,
        KeyCode::KeyN => LogicalKey::N,
        KeyCode::KeyO => LogicalKey::O,
        KeyCode::KeyP => LogicalKey::P,
        KeyCode::KeyQ => LogicalKey::Q,
        KeyCode::KeyR => LogicalKey::R,
        KeyCode::KeyS => LogicalKey::S,
        KeyCode::KeyT => LogicalKey::T,
        KeyCode::KeyU => LogicalKey::U,
        KeyCode::KeyV => LogicalKey::V,
        KeyCode::KeyW => LogicalKey::W,
        KeyCode::KeyX => LogicalKey::X,
        KeyCode::KeyY => LogicalKey::Y,
        KeyCode::KeyZ => LogicalKey::Z,
        KeyCode::Digit0 => LogicalKey::Digit0,
        KeyCode::Digit1 => LogicalKey::Digit1,
        KeyCode::Digit2 => LogicalKey::Digit2,
        KeyCode::Digit3 => LogicalKey::Digit3,
        KeyCode::Digit4 => LogicalKey::Digit4,
        KeyCode::Digit5 => LogicalKey::Digit5,
        KeyCode::Digit6 => LogicalKey::Digit6,
        KeyCode::Digit7 => LogicalKey::Digit7,
        KeyCode::Digit8 => LogicalKey::Digit8,
        KeyCode::Digit9 => LogicalKey::Digit9,
        KeyCode::Numpad0 => LogicalKey::Numpad0,
        KeyCode::Numpad1 => LogicalKey::Numpad1,
        KeyCode::Numpad2 => LogicalKey::Numpad2,
        KeyCode::Numpad3 => LogicalKey::Numpad3,
        KeyCode::Numpad4 => LogicalKey::Numpad4,
        KeyCode::Numpad5 => LogicalKey::Numpad5,
        KeyCode::Numpad6 => LogicalKey::Numpad6,
        KeyCode::Numpad7 => LogicalKey::Numpad7,
        KeyCode::Numpad8 => LogicalKey::Numpad8,
        KeyCode::Numpad9 => LogicalKey::Numpad9,
        KeyCode::ArrowUp => LogicalKey::Up,
        KeyCode::ArrowDown => LogicalKey::Down,
        KeyCode::ArrowLeft => LogicalKey::Left,
        KeyCode::ArrowRight => LogicalKey::Right,
        KeyCode::Enter | KeyCode::NumpadEnter => LogicalKey::Enter,
        KeyCode::Space => LogicalKey::Space,
        KeyCode::Escape => LogicalKey::Escape,
        KeyCode::Backspace => LogicalKey::Backspace,
        KeyCode::Tab => LogicalKey::Tab,
        KeyCode::ShiftLeft => LogicalKey::ShiftLeft,
        KeyCode::ShiftRight => LogicalKey::ShiftRight,
        KeyCode::ControlLeft | KeyCode::ControlRight => LogicalKey::ControlLeft,
        _ => return None,
    })
}

fn default_log_directives(debug: bool) -> &'static str {
    if debug {
        "info,bvn_app=debug,bvn_runtime=debug,bvn_net=debug,symphonia_bundle_mp3=error,symphonia_core=error,symphonia_metadata=error,calloop=error,wgpu_core=warn,wgpu_hal=warn,naga=warn,iroh=warn,netwatch=warn,h2=warn,hyper=warn"
    } else {
        "info,symphonia_bundle_mp3=error,symphonia_core=error,symphonia_metadata=error,calloop=error,wgpu_core=warn,wgpu_hal=warn,naga=warn,iroh=warn,netwatch=warn,h2=warn,hyper=warn"
    }
}

fn build_log_filter(debug: bool) -> tracing_subscriber::EnvFilter {
    tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_log_directives(debug)))
}

fn main() -> Result<()> {
    let cli = CliArgs::parse();
    tracing_subscriber::fmt()
        .with_env_filter(build_log_filter(cli.debug))
        .init();
    let event_loop = EventLoop::new()?;
    let mut app = AppRunner::new(cli)?;
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_log_filter_silences_symphonia_and_calloop_spam() {
        let normal = tracing_subscriber::EnvFilter::try_new(default_log_directives(false))
            .expect("valid normal filter");
        let normal_str = normal.to_string();
        assert!(normal_str.contains("symphonia_bundle_mp3=error"));
        assert!(normal_str.contains("calloop=error"));

        let dbg = tracing_subscriber::EnvFilter::try_new(default_log_directives(true))
            .expect("valid debug filter");
        let dbg_str = dbg.to_string();
        assert!(dbg_str.contains("bvn_app=debug"));
        assert!(dbg_str.contains("bvn_runtime=debug"));
        assert!(dbg_str.contains("bvn_net=debug"));
        assert!(dbg_str.contains("symphonia_bundle_mp3=error"));
        assert!(dbg_str.contains("calloop=error"));
    }
}
