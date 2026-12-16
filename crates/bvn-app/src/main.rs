use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use bvn_app::app::{InputState, OnlineController};
use bvn_app::assets::{cache_swf_path, discover_swf, offline_storage_dir};
use bvn_app::config::AppConfig;
use bvn_app::overlay::{OverlayAction, draw_overlay};
use bvn_runtime::{GameRuntime, LogicalKey, RuffleRuntime};
use clap::Parser;
use egui::{Color32, Pos2, Rect, TextureId, Vec2};
use ruffle_core::backend::audio::{AudioBackend, NullAudioBackend};
use ruffle_core::events::MouseButton as RuffleMouseButton;
use ruffle_frontend_utils::backends::audio::CpalAudioBackend;
use ruffle_render_wgpu::backend::request_adapter_and_device;
use ruffle_render_wgpu::descriptors::Descriptors;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

const FIXED_DT: Duration = Duration::from_nanos(16_666_667);
const STAGE_W: u32 = 960;
const STAGE_H: u32 = 720;

#[derive(Debug, Parser)]
#[command(name = "bvn-reborn", about = "Bleach vs Naruto 3.3 Native Rust + P2P")]
struct CliArgs {
    /// Path to Bleach vs Naruto 3.3 game.swf
    #[arg(long)]
    swf: Option<PathBuf>,
}

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    surface_config: wgpu::SurfaceConfiguration,
    descriptors: Arc<Descriptors>,
    egui_ctx: egui::Context,
    egui_winit: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    game_texture_id: Option<TextureId>,
    last_stage_rect: Rect,
}

struct AppRunner {
    tokio_rt: tokio::runtime::Runtime,
    cli_swf: Option<PathBuf>,
    config: AppConfig,
    input: InputState,
    gpu: Option<GpuState>,
    controller: Option<OnlineController<RuffleRuntime>>,
    start_instant: Instant,
    last_tick: Instant,
    accumulator: Duration,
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
            config,
            input,
            gpu: None,
            controller: None,
            start_instant: now,
            last_tick: now,
            accumulator: Duration::ZERO,
        })
    }

    fn init_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let attrs = WindowAttributes::default()
            .with_title("Bleach vs Naruto 3.3 Reborn")
            .with_inner_size(LogicalSize::new(STAGE_W, STAGE_H));
        let window = Arc::new(event_loop.create_window(attrs)?);
        let size = window.inner_size();

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(event_loop.owned_display_handle()),
        ));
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

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&device, &surface_config);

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

        let runtime = RuffleRuntime::new_wgpu(
            Arc::clone(&descriptors),
            STAGE_W,
            STAGE_H,
            offline_storage_dir(),
            || match CpalAudioBackend::new(None) {
                Ok(audio) => Box::new(audio) as Box<dyn AudioBackend>,
                Err(err) => {
                    tracing::warn!("audio init failed ({err}), using NullAudioBackend");
                    Box::new(NullAudioBackend::new())
                }
            },
        )?;

        let swf_path = discover_swf(self.cli_swf.as_deref());
        let cache_dest = cache_swf_path().unwrap_or_else(|_| PathBuf::from("assets/game.swf"));

        let controller = OnlineController::new(
            self.tokio_rt.handle().clone(),
            runtime,
            swf_path,
            cache_dest,
            self.config.clone(),
        );

        self.controller = Some(controller);
        self.gpu = Some(GpuState {
            window,
            surface,
            surface_config,
            descriptors,
            egui_ctx,
            egui_winit,
            egui_renderer,
            game_texture_id: None,
            last_stage_rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(STAGE_W as f32, STAGE_H as f32)),
        });
        Ok(())
    }

    fn step_simulation(&mut self) {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_tick);
        self.last_tick = now;
        self.accumulator = (self.accumulator + elapsed).min(FIXED_DT * 4);
        let now_ms = now.duration_since(self.start_instant).as_millis() as u64;

        let mut ticks = 0;
        while self.accumulator >= FIXED_DT && ticks < 3 {
            self.accumulator -= FIXED_DT;
            ticks += 1;
            let Some(ctrl) = &mut self.controller else {
                continue;
            };
            let menu_blocks_game = ctrl.state().menu_open;
            if ctrl.is_online_match() {
                let local_mask = if menu_blocks_game {
                    bvn_protocol::BvnInputMask::empty()
                } else {
                    self.input.local_p1_mask()
                };
                ctrl.step(local_mask, now_ms);
            } else {
                ctrl.step(bvn_protocol::BvnInputMask::empty(), now_ms);
                if ctrl.has_swf() && !menu_blocks_game {
                    let (p1, p2) = self.input.offline_p1_p2_masks();
                    ctrl.runtime_mut().apply_player_inputs(p1, p2);
                    ctrl.runtime_mut().tick_fixed();
                } else if ctrl.has_swf() && menu_blocks_game {
                    ctrl.runtime_mut().release_all_inputs();
                }
            }
        }
    }

    fn render(&mut self) {
        let Some(ctrl) = &mut self.controller else {
            return;
        };
        if ctrl.has_swf() {
            ctrl.runtime_mut().render_frame();
        }
        let tex_info = ctrl.runtime().wgpu_texture();
        let has_swf = ctrl.has_swf();

        let Some(gpu) = &mut self.gpu else {
            return;
        };

        if let Some((texture, _, _)) = tex_info {
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            match gpu.game_texture_id {
                None => {
                    let id = gpu.egui_renderer.register_native_texture(
                        &gpu.descriptors.device,
                        &view,
                        wgpu::FilterMode::Linear,
                    );
                    gpu.game_texture_id = Some(id);
                }
                Some(id) => {
                    gpu.egui_renderer.update_egui_texture_from_wgpu_texture(
                        &gpu.descriptors.device,
                        &view,
                        wgpu::FilterMode::Linear,
                        id,
                    );
                }
            }
        }

        let raw_input = gpu.egui_winit.take_egui_input(&gpu.window);
        let tex_id = gpu.game_texture_id;
        let mut new_stage_rect = gpu.last_stage_rect;
        let p1_bindings = ctrl.config().p1_bindings.clone();
        let mut pending_actions = Vec::new();

        let full_output = gpu.egui_ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(Color32::BLACK))
                .show(ui, |ui| {
                    let avail = ui.available_size();
                    if let Some(id) = tex_id
                        && has_swf
                    {
                        let scale = (avail.x / STAGE_W as f32).min(avail.y / STAGE_H as f32);
                        let fitted = Vec2::new(STAGE_W as f32 * scale, STAGE_H as f32 * scale);
                        let top_left = ui.min_rect().min + (avail - fitted) * 0.5;
                        let rect = Rect::from_min_size(top_left, fitted);
                        new_stage_rect = rect;
                        ui.put(
                            rect,
                            egui::Image::new(egui::load::SizedTexture::new(id, fitted)),
                        );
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
            gpu.descriptors.queue.present(surface_tex);
        }

        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        for action in pending_actions {
            let rebind_updated = matches!(action, OverlayAction::UpdateP1Binding(_, _));
            ctrl.handle_action(action);
            if rebind_updated {
                let p1 = ctrl.config().p1_bindings.clone();
                let p2 = ctrl.config().p2_bindings.clone();
                self.input.update_bindings(p1, p2);
            }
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
                    && !ctrl.is_online_match()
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
                            let show = !ctrl.state().show_hud;
                            ctrl.state_mut().show_hud = show;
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
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let scale = gpu.window.scale_factor() as f32;
                let logical_pos = Pos2::new(position.x as f32 / scale, position.y as f32 / scale);
                let rect = gpu.last_stage_rect;
                if rect.width() > 0.0 && rect.height() > 0.0
                    && let Some(ctrl) = &mut self.controller
                    && !ctrl.state().menu_open
                    && !ctrl.is_online_match()
                {
                    let sx = ((logical_pos.x - rect.min.x) / rect.width()) * STAGE_W as f32;
                    let sy = ((logical_pos.y - rect.min.y) / rect.height()) * STAGE_H as f32;
                    ctrl.runtime_mut().send_mouse_move(sx as f64, sy as f64);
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
                    if rect.contains(pos)
                        && let Some(ctrl) = &mut self.controller
                        && !ctrl.state().menu_open
                        && !ctrl.is_online_match()
                    {
                        let sx = ((pos.x - rect.min.x) / rect.width()) * STAGE_W as f32;
                        let sy = ((pos.y - rect.min.y) / rect.height()) * STAGE_H as f32;
                        ctrl.runtime_mut().send_mouse_button(
                            sx as f64,
                            sy as f64,
                            btn,
                            state == ElementState::Pressed,
                        );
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

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let cli = CliArgs::parse();
    let event_loop = EventLoop::new()?;
    let mut app = AppRunner::new(cli)?;
    event_loop.run_app(&mut app)?;
    Ok(())
}
