//! Renders every overlay state to `<dir>/<name>.ppm` for visual review, without opening a window.

use std::io::Write;

use bvn_app::config::{AppConfig, Language};
use bvn_app::overlay::{GuidePage, Notice, OverlayPhase, OverlayState, OverlayTab, draw_overlay, install_style};
use bvn_app::online::StallCause;
use bvn_net::{NetworkTelemetry, PathKind};
use bvn_runtime::KeyAction;
use egui::{Pos2, Rect, Vec2};

// The smallest window the app opens with, so anything that does not fit shows up here.
const W: u32 = 800;
const H: u32 = 600;
/// Bytes per row in the readback buffer, padded as the GPU requires.
const ROW: u32 = (W * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("output directory"));
    let instance = ruffle_render_wgpu::backend::create_wgpu_instance(
        wgpu::Backends::all(),
        wgpu::BackendOptions::default(),
        None,
    );
    let (_, device, queue) = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(ruffle_render_wgpu::backend::request_adapter_and_device(
            wgpu::Backends::all(),
            &instance,
            None,
            wgpu::PowerPreference::LowPower,
        ))
        .expect("no GPU adapter");

    let base = OverlayState {
        menu_open: true,
        input_delay: 3,
        game_id: Some("3F9A-12C7".into()),
        telemetry: NetworkTelemetry {
            path_kind: PathKind::Direct,
            rtt_ms: 42,
            ..Default::default()
        },
        ..Default::default()
    };
    let ticket = "endpointabq2x7k4m9c8v1n6b3z5".repeat(8);
    let english = AppConfig { language: Language::English, ..Default::default() };
    let vi = AppConfig::default();
    let playing = OverlayState { phase: OverlayPhase::Playing, ..base.clone() };
    let guide = |guide| OverlayState { tab: OverlayTab::Guide, guide, ..base.clone() };
    let waiting = OverlayState { phase: OverlayPhase::WaitingForGuest { ticket }, hosting: true, ..base.clone() };
    let shaky = OverlayState {
        pauses_per_minute: 7,
        pause_cause: Some(StallCause::Connection),
        input_delay: 6,
        ..playing.clone()
    };
    let states = [
        ("01-no-file", base.clone(), &vi, false),
        ("02-start", base.clone(), &vi, true),
        ("03-tour-1", OverlayState { tour: Some(0), ..base.clone() }, &vi, true),
        ("04-tour-3", OverlayState { tour: Some(2), ..base.clone() }, &vi, true),
        ("05-tour-5", OverlayState { tour: Some(4), ..base.clone() }, &vi, true),
        ("06-invite", waiting.clone(), &vi, true),
        ("07-invited", OverlayState { copied: true, ..waiting }, &vi, true),
        ("08-joining", OverlayState { phase: OverlayPhase::Joining, ..base.clone() }, &vi, true),
        ("09-bad-code", OverlayState { notice: Some(Notice::BadRoomCode), ..base.clone() }, &vi, true),
        ("10-failed", OverlayState { notice: Some(Notice::ConnectionFailed("timed out after 20 s".into())), ..base.clone() }, &vi, true),
        ("11-room", playing.clone(), &vi, true),
        ("12-room-shaky", shaky.clone(), &vi, true),
        ("12b-relayed", OverlayState { telemetry: NetworkTelemetry { path_kind: PathKind::Relayed, rtt_ms: 190, ..Default::default() }, input_delay: 8, ..playing.clone() }, &vi, true),
        ("13-desync", OverlayState { notice: Some(Notice::Desync), ..playing.clone() }, &vi, true),
        ("14-guide-first", guide(GuidePage::FirstMatch), &vi, true),
        ("15-guide-how", guide(GuidePage::HowItWorks), &vi, true),
        ("16-guide-trouble", guide(GuidePage::Trouble), &vi, true),
        ("17-controls", OverlayState { tab: OverlayTab::Controls, rebinding: Some(KeyAction::Dash), ..base.clone() }, &vi, true),
        ("18-settings", OverlayState { tab: OverlayTab::Settings, ..base.clone() }, &vi, true),
        ("19-hud", OverlayState { menu_open: false, ..playing }, &vi, true),
        ("20-hud-shaky", OverlayState { menu_open: false, ..shaky }, &vi, true),
        ("21-starting", OverlayState { phase: OverlayPhase::Starting { percent: 63 }, menu_open: false, ..base.clone() }, &vi, true),
        ("22-english", base.clone(), &english, true),
        ("23-english-how", guide(GuidePage::HowItWorks), &english, true),
        ("24-english-room", OverlayState { phase: OverlayPhase::Playing, ..base.clone() }, &english, true),
    ];

    for (name, mut state, config, has_swf) in states {
        let ctx = egui::Context::default();
        install_style(&ctx);
        let mut renderer =
            egui_wgpu::Renderer::new(&device, FORMAT, egui_wgpu::RendererOptions::default());
        let mut output = None;
        // Windows need a few passes to settle their size and position.
        for pass in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(W as f32, H as f32))),
                time: Some(f64::from(pass)),
                ..Default::default()
            };
            let full = ctx.run_ui(input, |ui| {
                draw_overlay(&mut state, config, has_swf, ui.ctx());
            });
            for (id, deltas) in &full.textures_delta.set {
                for delta in deltas {
                    renderer.update_texture(&device, &queue, *id, delta);
                }
            }
            output = Some(full);
        }
        let output = output.unwrap();
        let triangles = ctx.tessellate(output.shapes, output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [W, H], pixels_per_point: 1.0 };
        let size = wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(ROW * H),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let extra = renderer.update_buffers(&device, &queue, &mut encoder, &triangles, &screen);
        {
            let view = texture.create_view(&Default::default());
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.35, g: 0.42, b: 0.5, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            renderer.render(&mut pass.forget_lifetime(), &triangles, &screen);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ROW),
                    rows_per_image: None,
                },
            },
            size,
        );
        queue.submit(extra.into_iter().chain([encoder.finish()]));
        buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let pixels = buffer.slice(..).get_mapped_range().unwrap();
        let mut file = std::fs::File::create(dir.join(format!("{name}.ppm"))).unwrap();
        write!(file, "P6\n{W} {H}\n255\n").unwrap();
        let rgb: Vec<u8> = pixels
            .chunks(ROW as usize)
            .flat_map(|row| row[..W as usize * 4].as_chunks::<4>().0)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        file.write_all(&rgb).unwrap();
    }
}
