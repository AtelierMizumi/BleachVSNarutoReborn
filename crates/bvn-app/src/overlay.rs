use bvn_net::{NetworkTelemetry, PathKind};
use bvn_protocol::{MAX_INPUT_DELAY, MIN_INPUT_DELAY};
use bvn_runtime::{KeyAction, KeyBindingSet, LogicalKey};
use egui::{Align2, Color32, RichText, Stroke};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayPhase {
    Offline,
    HostingBinding,
    HostingWaiting { ticket: String },
    Joining,
    SwfTransferPrompt { size: u64, blake3: [u8; 32] },
    SwfTransferring { received_bytes: u64, total_bytes: u64 },
    InMatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayAction {
    PlayOffline,
    HostRoom,
    JoinRoom(String),
    ConfirmSwfTransfer,
    CancelSwfTransfer,
    SetInputDelay(u8),
    UpdateP1Binding(KeyAction, LogicalKey),
    ResyncMatch,
    Disconnect,
    PickSwf,
}

#[derive(Debug, Clone)]
pub struct OverlayState {
    pub phase: OverlayPhase,
    pub menu_open: bool,
    pub show_hud: bool,
    pub input_delay: u8,
    pub join_ticket_input: String,
    pub telemetry: NetworkTelemetry,
    pub stalled: bool,
    pub desync_frame: Option<u32>,
    pub error_message: Option<String>,
    pub waiting_rebind: Option<KeyAction>,
    pub show_keybinds: bool,
}

impl OverlayState {
    pub fn new(input_delay: u8, show_hud: bool, menu_open: bool) -> Self {
        Self {
            phase: OverlayPhase::Offline,
            menu_open,
            show_hud,
            input_delay,
            join_ticket_input: String::new(),
            telemetry: NetworkTelemetry {
                path_kind: PathKind::Unknown,
                rtt_ms: 0,
                packets_lost: 0,
            },
            stalled: false,
            desync_frame: None,
            error_message: None,
            waiting_rebind: None,
            show_keybinds: false,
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

    if state.stalled && matches!(state.phase, OverlayPhase::InMatch) {
        egui::Area::new(egui::Id::unique("bvn_stall_banner"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 28.0))
            .show(ctx, |ui| {
                egui::Frame::window(ui.style())
                    .fill(Color32::from_rgba_unmultiplied(24, 24, 30, 235))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(240, 180, 60)))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                Color32::from_rgb(255, 200, 80),
                                "Waiting for opponent...",
                            );
                            if ui.button("Disconnect").clicked() {
                                actions.push(OverlayAction::Disconnect);
                            }
                        });
                    });
            });
    }

    if let Some(frame) = state.desync_frame {
        egui::Area::new(egui::Id::unique("bvn_desync_banner"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 64.0))
            .show(ctx, |ui| {
                egui::Frame::window(ui.style())
                    .fill(Color32::from_rgba_unmultiplied(50, 16, 20, 240))
                    .stroke(Stroke::new(1.5, Color32::from_rgb(235, 75, 75)))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(
                                Color32::from_rgb(255, 110, 110),
                                format!("DESYNC DETECTED (frame {frame})"),
                            );
                            if ui.button("Resync Match").clicked() {
                                actions.push(OverlayAction::ResyncMatch);
                            }
                        });
                    });
            });
    }

    match &state.phase {
        OverlayPhase::SwfTransferPrompt { size, blake3 } => {
            let size_mib = *size as f64 / (1024.0 * 1024.0);
            let hash_prefix: String = blake3.iter().take(6).map(|b| format!("{b:02x}")).collect();
            egui::Window::new("Sync game.swf from Host")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Host uses Bleach vs Naruto 3.3 ({size_mib:.1} MiB, BLAKE3 {hash_prefix}...)."
                    ));
                    ui.label("Download and cache locally from Host via P2P to match?");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Download & Join").clicked() {
                            actions.push(OverlayAction::ConfirmSwfTransfer);
                        }
                        if ui.button("Cancel").clicked() {
                            actions.push(OverlayAction::CancelSwfTransfer);
                        }
                    });
                });
        }
        OverlayPhase::SwfTransferring {
            received_bytes,
            total_bytes,
        } => {
            let frac = if *total_bytes == 0 {
                0.0
            } else {
                (*received_bytes as f32 / *total_bytes as f32).clamp(0.0, 1.0)
            };
            egui::Window::new("Downloading game.swf via P2P")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.add(egui::ProgressBar::new(frac).show_percentage());
                    ui.label(format!(
                        "{:.1} / {:.1} MiB",
                        *received_bytes as f64 / (1024.0 * 1024.0),
                        *total_bytes as f64 / (1024.0 * 1024.0),
                    ));
                    if ui.button("Cancel").clicked() {
                        actions.push(OverlayAction::CancelSwfTransfer);
                    }
                });
        }
        _ => {}
    }

    if state.menu_open {
        egui::Window::new("Bleach vs Naruto 3.3 — P2P")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .max_width(420.0)
            .show(ctx, |ui| {
                if !has_swf {
                    ui.colored_label(
                        Color32::from_rgb(255, 190, 90),
                        "No local game.swf loaded (you can pick one or join a Host to receive it).",
                    );
                    if ui.button("Select game.swf...").clicked() {
                        actions.push(OverlayAction::PickSwf);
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
                            if ui.button("Play Offline").clicked() {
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
                                    .desired_width(290.0),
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
                        ui.add(egui::TextEdit::multiline(&mut ro).desired_rows(3).desired_width(390.0));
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
                    OverlayPhase::InMatch => {
                        ui.label(
                            RichText::new("Online Match Active (P2P Lockstep)")
                                .color(Color32::from_rgb(120, 235, 160)),
                        );
                        ui.small("Tip: Navigate BVN menus with keyboard (WASD + J/Enter) so both players stay in sync.");
                        ui.horizontal(|ui| {
                            if ui.button("Resync Match").clicked() {
                                actions.push(OverlayAction::ResyncMatch);
                            }
                            if ui.button("Disconnect").clicked() {
                                actions.push(OverlayAction::Disconnect);
                            }
                        });
                    }
                    OverlayPhase::SwfTransferPrompt { .. }
                    | OverlayPhase::SwfTransferring { .. } => {
                        ui.label("Transferring SWF...");
                    }
                }

                ui.separator();
                let mut delay = state.input_delay;
                if ui
                    .add_enabled(
                        !matches!(state.phase, OverlayPhase::InMatch),
                        egui::Slider::new(&mut delay, MIN_INPUT_DELAY..=MAX_INPUT_DELAY)
                            .text("Input Delay (frames)"),
                    )
                    .changed()
                {
                    actions.push(OverlayAction::SetInputDelay(delay));
                }

                ui.checkbox(&mut state.show_hud, "Show Corner HUD (F2)");
                ui.checkbox(&mut state.show_keybinds, "Configure Online / P1 Keybinds");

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
    let text = match state.phase {
        OverlayPhase::InMatch => {
            let path = match state.telemetry.path_kind {
                PathKind::Direct => "Direct P2P",
                PathKind::Relayed => "Relayed",
                PathKind::Unknown => "Connecting",
            };
            format!(
                "{path} | {}ms | Delay {}f | F1 Menu",
                state.telemetry.rtt_ms, state.input_delay
            )
        }
        OverlayPhase::HostingWaiting { .. } => "Hosting | Waiting... | F1 Menu".to_string(),
        OverlayPhase::Joining => "Joining P2P... | F1 Menu".to_string(),
        _ => "Offline | F1 Menu | F2 HUD".to_string(),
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
