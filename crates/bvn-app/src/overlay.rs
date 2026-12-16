use bvn_net::{NetworkTelemetry, PathKind};
use bvn_runtime::{KeyAction, KeyBindingSet, LogicalKey, RenderQuality};
use egui::{Align2, Color32, RichText, Stroke};

use crate::config::{MAX_JPEG_QUALITY, MIN_JPEG_QUALITY};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayPhase {
    Offline,
    HostingBinding,
    HostingWaiting { ticket: String },
    Joining,
    HostingStreaming,
    GuestViewing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayAction {
    PlayOffline,
    HostRoom,
    JoinRoom(String),
    SetJpegQuality(u8),
    SetRenderQuality(RenderQuality),
    UpdateP1Binding(KeyAction, LogicalKey),
    Disconnect,
    PickSwf,
    DownloadSwf,
    CancelSwfDownload,
}

#[derive(Debug, Clone)]
pub struct OverlayState {
    pub phase: OverlayPhase,
    pub menu_open: bool,
    pub show_hud: bool,
    pub jpeg_quality: u8,
    pub render_quality: RenderQuality,
    pub fps: f32,
    pub frame_ms: f32,
    pub rss_mb: u32,
    pub join_ticket_input: String,
    pub telemetry: NetworkTelemetry,
    pub waiting_for_video: bool,
    pub error_message: Option<String>,
    pub waiting_rebind: Option<KeyAction>,
    pub show_keybinds: bool,
    pub swf_download_progress: Option<(u64, u64)>,
}

impl OverlayState {
    pub fn new(
        jpeg_quality: u8,
        render_quality: RenderQuality,
        show_hud: bool,
        menu_open: bool,
    ) -> Self {
        Self {
            phase: OverlayPhase::Offline,
            menu_open,
            show_hud,
            jpeg_quality,
            render_quality,
            fps: 0.0,
            frame_ms: 0.0,
            rss_mb: 0,
            join_ticket_input: String::new(),
            telemetry: NetworkTelemetry {
                path_kind: PathKind::Unknown,
                rtt_ms: 0,
                packets_lost: 0,
            },
            waiting_for_video: false,
            error_message: None,
            waiting_rebind: None,
            show_keybinds: false,
            swf_download_progress: None,
        }
    }
}

pub fn draw_overlay(
    state: &mut OverlayState,
    ctx: &egui::Context,
    p1_bindings: &KeyBindingSet,
    has_swf: bool,
) -> Vec<OverlayAction> {
    let mut actions = Vec::new();

    if state.show_hud {
        draw_corner_hud(state, ctx);
    }

    if state.waiting_for_video && matches!(state.phase, OverlayPhase::GuestViewing) {
        egui::Area::new(egui::Id::unique("bvn_wait_video_banner"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 28.0))
            .show(ctx, |ui| {
                egui::Frame::window(ui.style())
                    .fill(Color32::from_rgba_unmultiplied(24, 24, 30, 235))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(120, 170, 245)))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                Color32::from_rgb(170, 210, 255),
                                "Waiting for Host video stream...",
                            );
                            if ui.button("Disconnect").clicked() {
                                actions.push(OverlayAction::Disconnect);
                            }
                        });
                    });
            });
    }

    if state.menu_open {
        egui::Window::new("Bleach vs Naruto 3.3 — P2P")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .max_width(430.0)
            .show(ctx, |ui| {
                if !has_swf {
                    if let Some((done, total)) = state.swf_download_progress {
                        let frac = if total > 0 {
                            (done as f32 / total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        ui.add(egui::ProgressBar::new(frac).text(format!(
                            "Downloading game.swf: {:.1} / {:.1} MB ({:.0}%)",
                            done as f64 / 1_048_576.0,
                            total as f64 / 1_048_576.0,
                            frac * 100.0
                        )));
                        ui.horizontal(|ui| {
                            if ui.button("Cancel Download").clicked() {
                                actions.push(OverlayAction::CancelSwfDownload);
                            }
                            if ui.button("Select local game.swf...").clicked() {
                                actions.push(OverlayAction::PickSwf);
                            }
                        });
                        ui.small(
                            "Guest can join a Host Room immediately without waiting for download.",
                        );
                    } else {
                        ui.colored_label(
                            Color32::from_rgb(255, 190, 90),
                            "No local game.swf loaded (Host needs game.swf; Guest can join without it).",
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Auto-Download game.swf").clicked() {
                                actions.push(OverlayAction::DownloadSwf);
                            }
                            if ui.button("Select game.swf...").clicked() {
                                actions.push(OverlayAction::PickSwf);
                            }
                        });
                    }
                    ui.separator();
                }

                if let Some(err) = &state.error_message {
                    ui.colored_label(Color32::from_rgb(255, 100, 100), err);
                    ui.add_space(4.0);
                }

                match &state.phase {
                    OverlayPhase::Offline => {
                        ui.horizontal(|ui| {
                            if has_swf && ui.button("Play Offline").clicked() {
                                actions.push(OverlayAction::PlayOffline);
                            }
                            if ui.button("Host Room").clicked() {
                                actions.push(OverlayAction::HostRoom);
                            }
                        });
                        ui.add_space(6.0);
                        ui.label("Join Room (paste Host Room Code):");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.join_ticket_input)
                                    .hint_text("endpoint1...")
                                    .desired_width(300.0),
                            );
                            if ui.button("Join").clicked() {
                                actions.push(OverlayAction::JoinRoom(
                                    state.join_ticket_input.clone(),
                                ));
                            }
                        });
                    }
                    OverlayPhase::HostingBinding => {
                        ui.label("Binding P2P endpoint...");
                        if ui.button("Cancel").clicked() {
                            actions.push(OverlayAction::Disconnect);
                        }
                    }
                    OverlayPhase::HostingWaiting { ticket } => {
                        ui.label("Share this Room Code with your opponent:");
                        let mut ro = ticket.clone();
                        ui.add(
                            egui::TextEdit::multiline(&mut ro)
                                .desired_rows(3)
                                .desired_width(390.0),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Copy Room Code").clicked() {
                                ctx.copy_text(ticket.clone());
                            }
                            if ui.button("Cancel Room").clicked() {
                                actions.push(OverlayAction::Disconnect);
                            }
                        });
                    }
                    OverlayPhase::Joining => {
                        ui.label("Hole punching & connecting to Host...");
                        if ui.button("Cancel").clicked() {
                            actions.push(OverlayAction::Disconnect);
                        }
                    }
                    OverlayPhase::HostingStreaming => {
                        ui.label(
                            RichText::new("Hosting Online P2P Stream (You = P1, Guest = P2)")
                                .color(Color32::from_rgb(120, 235, 160)),
                        );
                        ui.small("Tip: Pick 2P VS mode inside BVN; Guest's WASD + JKL UIO controls Player 2.");
                        if ui.button("Disconnect").clicked() {
                            actions.push(OverlayAction::Disconnect);
                        }
                    }
                    OverlayPhase::GuestViewing => {
                        ui.label(
                            RichText::new("Connected to Host P2P Stream (You = Player 2)")
                                .color(Color32::from_rgb(120, 235, 160)),
                        );
                        ui.small("Your local P1 keys (WASD + JKL UIO) control Player 2 in real time.");
                        if ui.button("Disconnect").clicked() {
                            actions.push(OverlayAction::Disconnect);
                        }
                    }
                }

                ui.separator();
                if !matches!(state.phase, OverlayPhase::GuestViewing) {
                    ui.horizontal(|ui| {
                        ui.label("Stage Quality:");
                        for q in RenderQuality::ALL {
                            if ui
                                .selectable_label(state.render_quality == q, q.label())
                                .clicked()
                                && state.render_quality != q
                            {
                                state.render_quality = q;
                                actions.push(OverlayAction::SetRenderQuality(q));
                            }
                        }
                    });
                }

                let mut quality = state.jpeg_quality;
                if ui
                    .add_enabled(
                        !matches!(state.phase, OverlayPhase::GuestViewing),
                        egui::Slider::new(&mut quality, MIN_JPEG_QUALITY..=MAX_JPEG_QUALITY)
                            .text("Host Stream Quality (%)"),
                    )
                    .changed()
                {
                    actions.push(OverlayAction::SetJpegQuality(quality));
                }

                ui.checkbox(&mut state.show_hud, "Show Corner HUD (F2)");
                ui.checkbox(&mut state.show_keybinds, "Configure Local Keybinds");

                if state.show_keybinds {
                    ui.separator();
                    for action in KeyAction::ALL {
                        ui.horizontal(|ui| {
                            ui.label(format!("{action:?}:"));
                            let is_waiting = state.waiting_rebind == Some(action);
                            let label = if is_waiting {
                                "Press any key...".to_string()
                            } else {
                                format!("{:?}", p1_bindings.key_for(action))
                            };
                            if ui.button(label).clicked() {
                                state.waiting_rebind = Some(action);
                            }
                        });
                    }
                }

                ui.add_space(4.0);
                ui.small("Hotkeys: F1 toggle menu | F2 toggle HUD");
            });
    }

    actions
}

fn draw_corner_hud(state: &OverlayState, ctx: &egui::Context) {
    let path = match state.telemetry.path_kind {
        PathKind::Direct => "Direct P2P",
        PathKind::Relayed => "Relayed",
        PathKind::Unknown => "Connecting",
    };
    let perf = if state.fps > 0.0 {
        if state.rss_mb > 0 {
            format!(" | {:.0}fps {:.1}ms | {}MB", state.fps, state.frame_ms, state.rss_mb)
        } else {
            format!(" | {:.0}fps {:.1}ms", state.fps, state.frame_ms)
        }
    } else {
        String::new()
    };
    let text = match state.phase {
        OverlayPhase::HostingStreaming => {
            format!("Host {path} | {}ms{perf} | F1 Menu", state.telemetry.rtt_ms)
        }
        OverlayPhase::GuestViewing => {
            format!("Guest {path} | {}ms{perf} | F1 Menu", state.telemetry.rtt_ms)
        }
        OverlayPhase::HostingWaiting { .. } => format!("Hosting | Waiting...{perf} | F1 Menu"),
        OverlayPhase::Joining => format!("Joining P2P...{perf} | F1 Menu"),
        _ => format!("Offline{perf} | F1 Menu | F2 HUD"),
    };

    egui::Area::new(egui::Id::unique("bvn_corner_hud"))
        .anchor(Align2::RIGHT_TOP, egui::vec2(-10.0, 10.0))
        .show(ctx, |ui| {
            egui::Frame::window(ui.style())
                .fill(Color32::from_rgba_unmultiplied(15, 18, 24, 190))
                .stroke(Stroke::new(1.0, Color32::from_rgb(70, 80, 100)))
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.label(RichText::new(text).small().color(Color32::from_rgb(220, 226, 236)));
                });
        });
}
