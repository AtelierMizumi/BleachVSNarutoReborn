use bvn_net::{NetworkTelemetry, PathKind};
use bvn_runtime::stream_codec::chroma_label_for_quality;
use bvn_runtime::{KeyAction, KeyBindingSet, LogicalKey, RenderQuality};
use egui::{Align2, Color32, CornerRadius, RichText, Stroke};

use crate::config::{HudMode, MAX_JPEG_QUALITY, MIN_JPEG_QUALITY, StreamPreset, StreamResolution};

// Semantic palette with high contrast against dark translucent surfaces (#121722).
const BG_PANEL: Color32 = Color32::from_rgb(16, 21, 31);
const BG_CARD: Color32 = Color32::from_rgb(24, 31, 45);
const BG_HUD: Color32 = Color32::from_rgb(14, 18, 27);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(62, 76, 102);
const BORDER_ACCENT: Color32 = Color32::from_rgb(76, 141, 246);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 241, 248);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(184, 196, 216);
const ACCENT_PRIMARY: Color32 = Color32::from_rgb(45, 118, 224);
const ACCENT_DANGER: Color32 = Color32::from_rgb(176, 56, 62);
const ACCENT_SUCCESS: Color32 = Color32::from_rgb(88, 214, 141);
const ACCENT_WARN: Color32 = Color32::from_rgb(255, 196, 84);
const ACCENT_ERROR: Color32 = Color32::from_rgb(255, 112, 112);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayTab {
    #[default]
    Play,
    Settings,
    Guide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamHealth {
    Excellent,
    Good,
    Fair,
    Poor,
}

impl StreamHealth {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Excellent => "Excellent",
            Self::Good => "Good",
            Self::Fair => "Fair",
            Self::Poor => "Poor",
        }
    }

    pub const fn color(self) -> Color32 {
        match self {
            Self::Excellent => Color32::from_rgb(95, 225, 145),
            Self::Good => Color32::from_rgb(135, 200, 255),
            Self::Fair => Color32::from_rgb(255, 196, 84),
            Self::Poor => Color32::from_rgb(255, 112, 112),
        }
    }

    /// Evaluates overall P2P stream health from transport RTT/jitter/loss and frame stall telemetry.
    pub fn evaluate(telemetry: &NetworkTelemetry, stream: &StreamStats, is_guest: bool) -> Self {
        if telemetry.rtt_ms > 160
            || telemetry.loss_permille >= 50
            || telemetry.jitter_ms > 40
            || (is_guest && stream.frames_total > 0 && stream.stall_ms >= 1500)
        {
            Self::Poor
        } else if telemetry.rtt_ms > 90
            || telemetry.loss_permille >= 20
            || telemetry.jitter_ms > 20
            || (telemetry.path_kind == PathKind::Relayed && telemetry.rtt_ms > 70)
        {
            Self::Fair
        } else if telemetry.rtt_ms > 45
            || telemetry.loss_permille >= 5
            || telemetry.jitter_ms > 10
            || telemetry.path_kind == PathKind::Relayed
        {
            Self::Good
        } else {
            Self::Excellent
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StreamStats {
    pub stream_fps: f32,
    pub bitrate_kbps: u32,
    pub codec_ms: f32,
    pub frame_jitter_ms: f32,
    pub est_latency_ms: u32,
    pub dropped_frames: u64,
    pub width: u16,
    pub height: u16,
    pub stall_ms: u32,
    pub frames_total: u64,
}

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
    SetStreamResolution(StreamResolution),
    SetStreamFps(u8),
    SetStreamPreset(StreamPreset),
    SetAdaptiveQuality(bool),
    SetHudMode(HudMode),
    UpdateP1Binding(KeyAction, LogicalKey),
    ResetP1Bindings,
    Disconnect,
    PickSwf,
    DownloadSwf,
    CancelSwfDownload,
}

#[derive(Debug, Clone)]
pub struct OverlayState {
    pub phase: OverlayPhase,
    pub menu_open: bool,
    pub active_tab: OverlayTab,
    pub show_hud: bool,
    pub hud_mode: HudMode,
    pub jpeg_quality: u8,
    pub effective_jpeg_quality: u8,
    pub auto_adaptive_quality: bool,
    pub render_quality: RenderQuality,
    pub stream_resolution: StreamResolution,
    pub stream_fps: u8,
    pub fps: f32,
    pub frame_ms: f32,
    pub rss_mb: u32,
    pub join_ticket_input: String,
    pub copied_feedback: bool,
    pub telemetry: NetworkTelemetry,
    pub stream_stats: StreamStats,
    pub stream_health: StreamHealth,
    pub waiting_for_video: bool,
    pub error_message: Option<String>,
    pub waiting_rebind: Option<KeyAction>,
    pub show_keybinds: bool,
    pub swf_download_progress: Option<(u64, u64)>,
}

impl OverlayState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        jpeg_quality: u8,
        auto_adaptive_quality: bool,
        render_quality: RenderQuality,
        stream_resolution: StreamResolution,
        stream_fps: u8,
        hud_mode: HudMode,
        menu_open: bool,
    ) -> Self {
        Self {
            phase: OverlayPhase::Offline,
            menu_open,
            active_tab: OverlayTab::Play,
            show_hud: hud_mode != HudMode::Off,
            hud_mode,
            jpeg_quality,
            effective_jpeg_quality: jpeg_quality,
            auto_adaptive_quality,
            render_quality,
            stream_resolution,
            stream_fps,
            fps: 0.0,
            frame_ms: 0.0,
            rss_mb: 0,
            join_ticket_input: String::new(),
            copied_feedback: false,
            telemetry: NetworkTelemetry::default(),
            stream_stats: StreamStats::default(),
            stream_health: StreamHealth::Good,
            waiting_for_video: false,
            error_message: None,
            waiting_rebind: None,
            show_keybinds: false,
            swf_download_progress: None,
        }
    }

    pub fn current_preset(&self) -> StreamPreset {
        match (self.stream_resolution, self.stream_fps, self.jpeg_quality) {
            (StreamResolution::Standard, 30, 75) => StreamPreset::LowLatency,
            (StreamResolution::Standard, 60, 82) => StreamPreset::Balanced,
            (StreamResolution::Hd, 60, 90) => StreamPreset::CrispLan,
            _ => StreamPreset::Custom,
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

    if state.hud_mode != HudMode::Off && state.show_hud {
        draw_corner_hud(state, ctx, &mut actions);
    }

    if state.waiting_for_video && matches!(state.phase, OverlayPhase::GuestViewing) {
        egui::Area::new(egui::Id::unique("bvn_wait_video_banner"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 22.0))
            .show(ctx, |ui| {
                egui::Frame::window(ui.style())
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, BORDER_ACCENT))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Waiting for Host video stream...")
                                    .color(TEXT_PRIMARY),
                            );
                            if danger_button(ui, "Disconnect").clicked() {
                                actions.push(OverlayAction::Disconnect);
                            }
                        });
                    });
            });
    }

    if !state.menu_open {
        return actions;
    }

    let window_frame = egui::Frame::window(ctx.global_style().as_ref())
        .fill(BG_PANEL.gamma_multiply(0.95))
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(14, 12));

    egui::Window::new("Bleach vs Naruto 3.3 — Reborn")
        .frame(window_frame)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .fixed_size(egui::vec2(470.0, 405.0))
        .show(ctx, |ui| {
            // Navigation tabs + quick close hint.
            ui.horizontal(|ui| {
                tab_button(ui, &mut state.active_tab, OverlayTab::Play, "Play & P2P");
                tab_button(ui, &mut state.active_tab, OverlayTab::Settings, "Settings");
                tab_button(ui, &mut state.active_tab, OverlayTab::Guide, "Guide");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Close (F1)").clicked() {
                        state.menu_open = false;
                        state.waiting_rebind = None;
                    }
                });
            });
            ui.separator();

            if let Some(err) = state.error_message.clone() {
                card_frame(Color32::from_rgb(56, 26, 30), ACCENT_ERROR).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(err).color(Color32::from_rgb(255, 195, 195)));
                        if ui.small_button("Dismiss").clicked() {
                            state.error_message = None;
                        }
                    });
                });
                ui.add_space(6.0);
            }

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match state.active_tab {
                    OverlayTab::Play => draw_play_tab_ui(state, ui, ctx, has_swf, &mut actions),
                    OverlayTab::Settings => {
                        draw_settings_tab_ui(state, ui, p1_bindings, &mut actions)
                    }
                    OverlayTab::Guide => draw_guide_tab(ui, p1_bindings),
                });

            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("F1 Menu  ·  F2 Show/Hide HUD  ·  F3 Compact/Detailed")
                        .small()
                        .color(TEXT_SECONDARY),
                );
            });
        });

    actions
}

fn tab_button(ui: &mut egui::Ui, active: &mut OverlayTab, tab: OverlayTab, label: &str) {
    let selected = *active == tab;
    let fill = if selected { ACCENT_PRIMARY } else { BG_CARD };
    let text_color = if selected { Color32::WHITE } else { TEXT_SECONDARY };
    let btn = egui::Button::new(RichText::new(label).color(text_color).strong())
        .fill(fill)
        .stroke(Stroke::new(
            1.0,
            if selected { BORDER_ACCENT } else { BORDER_SUBTLE },
        ))
        .corner_radius(CornerRadius::same(6));
    if ui.add(btn).clicked() {
        *active = tab;
    }
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(ACCENT_PRIMARY)
            .stroke(Stroke::new(1.0, BORDER_ACCENT))
            .corner_radius(CornerRadius::same(6))
            .min_size(egui::vec2(108.0, 28.0)),
    )
}

fn danger_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(ACCENT_DANGER)
            .stroke(Stroke::new(1.0, Color32::from_rgb(220, 96, 96)))
            .corner_radius(CornerRadius::same(6)),
    )
}

fn card_frame(fill: Color32, border: Color32) -> egui::Frame {
    egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 8))
}

fn draw_health_badge(ui: &mut egui::Ui, health: StreamHealth) {
    let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 12.0), egui::Sense::hover());
    ui.painter()
        .circle_filled(dot_rect.center(), 4.0, health.color());
    ui.label(
        RichText::new(health.label())
            .strong()
            .color(health.color()),
    );
}

fn draw_preset_selector(state: &mut OverlayState, ui: &mut egui::Ui, actions: &mut Vec<OverlayAction>) {
    let active_preset = state.current_preset();
    ui.horizontal_wrapped(|ui| {
        for preset in StreamPreset::SELECTABLE {
            let selected = active_preset == preset;
            let btn = egui::Button::new(
                RichText::new(preset.label())
                    .small()
                    .color(if selected { Color32::WHITE } else { TEXT_PRIMARY }),
            )
            .fill(if selected { ACCENT_PRIMARY } else { BG_CARD })
            .stroke(Stroke::new(
                1.0,
                if selected { BORDER_ACCENT } else { BORDER_SUBTLE },
            ))
            .corner_radius(CornerRadius::same(6));
            if ui.add(btn).clicked() && !selected {
                actions.push(OverlayAction::SetStreamPreset(preset));
            }
        }
    });
    ui.label(
        RichText::new(active_preset.summary())
            .small()
            .color(TEXT_SECONDARY),
    );
}

fn draw_stream_health_panel(state: &OverlayState, ui: &mut egui::Ui, is_guest: bool) {
    let tel = &state.telemetry;
    let st = &state.stream_stats;
    let path = match tel.path_kind {
        PathKind::Direct => "Direct P2P",
        PathKind::Relayed => "Relayed (higher ping)",
        PathKind::Unknown => "Negotiating...",
    };
    let mbps = st.bitrate_kbps as f32 / 1000.0;
    let loss_pct = tel.loss_permille as f32 / 10.0;
    let codec_label = if is_guest { "Decode" } else { "Encode" };

    card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Link:").strong().color(TEXT_PRIMARY));
            draw_health_badge(ui, state.stream_health);
            ui.label(RichText::new(format!("· {path}")).color(TEXT_SECONDARY));
        });
        ui.add_space(2.0);
        egui::Grid::new("bvn_telemetry_grid")
            .num_columns(2)
            .spacing([18.0, 3.0])
            .show(ui, |ui| {
                ui.label(RichText::new("RTT / Jitter").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!("{} ms  (±{} ms)", tel.rtt_ms, tel.jitter_ms))
                        .small()
                        .color(TEXT_PRIMARY),
                );
                ui.end_row();

                ui.label(RichText::new("Est. 1-way").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!("~{} ms", st.est_latency_ms))
                        .small()
                        .color(TEXT_PRIMARY),
                );
                ui.end_row();

                let res_str = if st.width > 0 && st.height > 0 {
                    format!("{}×{}", st.width, st.height)
                } else {
                    "—".to_string()
                };
                ui.label(RichText::new("Video Stream").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!("{:.0} fps · {} · {:.1} Mbps", st.stream_fps, res_str, mbps))
                        .small()
                        .color(TEXT_PRIMARY),
                );
                ui.end_row();

                ui.label(RichText::new(codec_label).small().color(TEXT_SECONDARY));
                let jitter_suffix = if is_guest {
                    format!(" (frame ±{:.1} ms)", st.frame_jitter_ms)
                } else {
                    String::new()
                };
                ui.label(
                    RichText::new(format!("{:.1} ms{jitter_suffix}", st.codec_ms))
                        .small()
                        .color(TEXT_PRIMARY),
                );
                ui.end_row();

                ui.label(RichText::new("Loss / Drops").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!("{loss_pct:.1}% ({} pkts) · {} frames", tel.packets_lost, st.dropped_frames))
                        .small()
                        .color(TEXT_PRIMARY),
                );
                ui.end_row();
            });
    });
}

fn draw_guide_tab(ui: &mut egui::Ui, p1_bindings: &KeyBindingSet) {
    card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
        ui.label(RichText::new("Online 2P Quick Start").strong().color(TEXT_PRIMARY));
        ui.add_space(2.0);
        ui.label(RichText::new("1. Host (needs game.swf):").strong().color(ACCENT_SUCCESS));
        ui.label(
            RichText::new("   Open Play & P2P → Host Room → Copy Room Code → send to friend → select 2P VS inside BVN.")
                .small()
                .color(TEXT_SECONDARY),
        );
        ui.add_space(2.0);
        ui.label(RichText::new("2. Guest (no game.swf needed):").strong().color(Color32::from_rgb(135, 200, 255)));
        ui.label(
            RichText::new("   Open Play & P2P → paste Room Code (Ctrl+V) → Join. Your P1 keys control Player 2.")
                .small()
                .color(TEXT_SECONDARY),
        );
    });
    ui.add_space(6.0);

    card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
        ui.label(RichText::new("Default Controls").strong().color(TEXT_PRIMARY));
        ui.add_space(2.0);
        egui::Grid::new("bvn_guide_controls")
            .striped(true)
            .num_columns(3)
            .spacing([14.0, 3.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Action").small().strong().color(TEXT_PRIMARY));
                ui.label(RichText::new("P1 / Online").small().strong().color(TEXT_PRIMARY));
                ui.label(RichText::new("P2 Offline").small().strong().color(TEXT_PRIMARY));
                ui.end_row();

                ui.label(RichText::new("Move").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!(
                        "{} {} {} {}",
                        p1_bindings.up.label(),
                        p1_bindings.left.label(),
                        p1_bindings.down.label(),
                        p1_bindings.right.label()
                    ))
                    .small()
                    .color(TEXT_PRIMARY),
                );
                ui.label(RichText::new("↑ ← ↓ →").small().color(TEXT_PRIMARY));
                ui.end_row();

                ui.label(RichText::new("Attack / Jump / Dash").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!(
                        "{} / {} / {}",
                        p1_bindings.attack.label(),
                        p1_bindings.jump.label(),
                        p1_bindings.dash.label()
                    ))
                    .small()
                    .color(TEXT_PRIMARY),
                );
                ui.label(RichText::new("Num 1 / 2 / 3").small().color(TEXT_PRIMARY));
                ui.end_row();

                ui.label(RichText::new("Skill / Ult / Assist").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!(
                        "{} / {} / {}",
                        p1_bindings.skill.label(),
                        p1_bindings.ultimate.label(),
                        p1_bindings.assist.label()
                    ))
                    .small()
                    .color(TEXT_PRIMARY),
                );
                ui.label(RichText::new("Num 4 / 5 / 6").small().color(TEXT_PRIMARY));
                ui.end_row();

                ui.label(RichText::new("Start / Back").small().color(TEXT_SECONDARY));
                ui.label(
                    RichText::new(format!(
                        "{} / {}",
                        p1_bindings.start.label(),
                        p1_bindings.back.label()
                    ))
                    .small()
                    .color(TEXT_PRIMARY),
                );
                ui.label(RichText::new("Num 0 / Backspace").small().color(TEXT_PRIMARY));
                ui.end_row();
            });
    });
    ui.add_space(6.0);

    card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
        ui.label(RichText::new("Lower Latency & Troubleshooting").strong().color(TEXT_PRIMARY));
        ui.label(
            RichText::new("• Internet play: pick Low Latency (WAN) preset (800×600 · 30fps · 75%). BVN animates natively at 30 Hz, so 60fps 1200×900 only inflates bandwidth.")
                .small()
                .color(TEXT_SECONDARY),
        );
        ui.label(
            RichText::new("• Keep Adaptive Quality ON so sudden lag/loss drops JPEG quality instead of freezing frames.")
                .small()
                .color(TEXT_SECONDARY),
        );
        ui.label(
            RichText::new("• Seeing Relayed? Both NATs blocked direct UDP. Allow UDP in firewall or play over LAN/closer network.")
                .small()
                .color(TEXT_SECONDARY),
        );
        ui.label(
            RichText::new("• Note: Host-Stream always sends Guest inputs to Host (~RTT/2 + encode latency). Avoid HD on RTT > 40ms.")
                .small()
                .color(TEXT_SECONDARY),
        );
    });
}

fn draw_corner_hud(
    state: &mut OverlayState,
    ctx: &egui::Context,
    actions: &mut Vec<OverlayAction>,
) {
    let _ = actions;
    let path = match state.telemetry.path_kind {
        PathKind::Direct => "Direct",
        PathKind::Relayed => "Relay",
        PathKind::Unknown => "Syncing",
    };
    let streaming_role = match state.phase {
        OverlayPhase::HostingStreaming => Some("HOST P1"),
        OverlayPhase::GuestViewing => Some("GUEST P2"),
        _ => None,
    };

    // Place HUD at bottom-center in the gap between P1 and P2 Qi gauges so top HP bars
    // and title artwork remain completely unobstructed.
    egui::Area::new(egui::Id::unique("bvn_corner_hud"))
        .anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -8.0))
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(BG_HUD.gamma_multiply(0.86))
                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| match (streaming_role, state.hud_mode) {
                    (Some(role), HudMode::Compact) => {
                        let tel = &state.telemetry;
                        let st = &state.stream_stats;
                        ui.horizontal(|ui| {
                            draw_health_badge(ui, state.stream_health);
                            ui.label(
                                RichText::new(format!(
                                    "· {role} · {path} · {}ms · {:.0}fps · F1 Menu · F3+",
                                    tel.rtt_ms, st.stream_fps
                                ))
                                .small()
                                .color(TEXT_PRIMARY),
                            );
                        });
                    }
                    (Some(role), HudMode::Detailed) => {
                        let tel = &state.telemetry;
                        let st = &state.stream_stats;
                        let mbps = st.bitrate_kbps as f32 / 1000.0;
                        let loss_pct = tel.loss_permille as f32 / 10.0;
                        let perf = if state.fps > 0.0 && state.rss_mb > 0 {
                            format!(" · app {:.0}fps {}MB", state.fps, state.rss_mb)
                        } else {
                            String::new()
                        };
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                draw_health_badge(ui, state.stream_health);
                                ui.label(
                                    RichText::new(format!(
                                        "· {role} · {path} · RTT {}ms (±{}ms) · 1-way ~{}ms · Q{}%",
                                        tel.rtt_ms,
                                        tel.jitter_ms,
                                        st.est_latency_ms,
                                        state.effective_jpeg_quality
                                    ))
                                    .small()
                                    .color(TEXT_PRIMARY),
                                );
                            });
                            ui.label(
                                RichText::new(format!(
                                    "{:.0}fps · {:.1}Mbps · codec {:.1}ms · loss {:.1}% · drop {}{perf} · F1 Menu · F2 Hide · F3 Compact",
                                    st.stream_fps, mbps, st.codec_ms, loss_pct, st.dropped_frames
                                ))
                                .small()
                                .color(TEXT_SECONDARY),
                            );
                        });
                    }
                    (None, _) => {
                        let status = match state.phase {
                            OverlayPhase::HostingWaiting { .. } => "Waiting for Guest...",
                            OverlayPhase::HostingBinding => "Binding P2P...",
                            OverlayPhase::Joining => "Connecting...",
                            _ => "Offline",
                        };
                        let perf = if state.hud_mode == HudMode::Detailed && state.fps > 0.0 {
                            format!(" · {:.0}fps {:.1}ms · {}MB", state.fps, state.frame_ms, state.rss_mb)
                        } else {
                            String::new()
                        };
                        ui.label(
                            RichText::new(format!("{status}{perf} · F1 Menu · F2 Hide"))
                                .small()
                                .color(TEXT_PRIMARY),
                        );
                    }
                    (Some(_), HudMode::Off) => {}
                });
        });
}

fn draw_play_tab_ui(
    state: &mut OverlayState,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    has_swf: bool,
    actions: &mut Vec<OverlayAction>,
) {
    if !has_swf {
        card_frame(Color32::from_rgb(46, 36, 22), ACCENT_WARN).show(ui, |ui| {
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
                    if ui.button("Pick local game.swf...").clicked() {
                        actions.push(OverlayAction::PickSwf);
                    }
                });
                ui.label(
                    RichText::new("Tip: Joining a Host as Guest works right away without game.swf.")
                        .small()
                        .color(TEXT_SECONDARY),
                );
            } else {
                ui.label(
                    RichText::new("No local game.swf loaded")
                        .strong()
                        .color(ACCENT_WARN),
                );
                ui.label(
                    RichText::new("Host / Offline needs game.swf. Guest can join a Room Code without it.")
                        .small()
                        .color(TEXT_SECONDARY),
                );
                ui.horizontal(|ui| {
                    if primary_button(ui, "Auto-Download SWF").clicked() {
                        actions.push(OverlayAction::DownloadSwf);
                    }
                    if ui.button("Select file...").clicked() {
                        actions.push(OverlayAction::PickSwf);
                    }
                });
            }
        });
        ui.add_space(8.0);
    }

    match state.phase.clone() {
        OverlayPhase::Offline => {
            card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
                ui.label(RichText::new("Start Playing").strong().color(TEXT_PRIMARY));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if has_swf && primary_button(ui, "Play Offline").clicked() {
                        actions.push(OverlayAction::PlayOffline);
                    }
                    let host_resp = if has_swf {
                        ui.add(
                            egui::Button::new(RichText::new("Host Room").color(TEXT_PRIMARY).strong())
                                .fill(Color32::from_rgb(35, 92, 68))
                                .stroke(Stroke::new(1.0, ACCENT_SUCCESS))
                                .corner_radius(CornerRadius::same(6))
                                .min_size(egui::vec2(108.0, 28.0)),
                        )
                    } else {
                        ui.add_enabled(
                            false,
                            egui::Button::new("Host Room (needs SWF)")
                                .min_size(egui::vec2(140.0, 28.0)),
                        )
                    };
                    if host_resp.clicked() {
                        actions.push(OverlayAction::HostRoom);
                    }
                });
            });
            ui.add_space(8.0);

            card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
                ui.label(RichText::new("Join Online Room (Guest = Player 2)").strong().color(TEXT_PRIMARY));
                ui.label(
                    RichText::new("Paste your friend's Room Code (Ctrl+V), then click Join.")
                        .small()
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.join_ticket_input)
                            .hint_text("endpoint1...")
                            .desired_width(280.0),
                    );
                    if !state.join_ticket_input.is_empty() && ui.small_button("Clear").clicked() {
                        state.join_ticket_input.clear();
                    }
                    if primary_button(ui, "Join").clicked() {
                        actions.push(OverlayAction::JoinRoom(state.join_ticket_input.clone()));
                    }
                });
            });
            ui.add_space(8.0);

            ui.label(RichText::new("Quick Stream Preset (for Hosting)").small().color(TEXT_SECONDARY));
            draw_preset_selector(state, ui, actions);
        }
        OverlayPhase::HostingBinding => {
            card_frame(BG_CARD, BORDER_ACCENT).show(ui, |ui| {
                ui.label(RichText::new("Binding P2P endpoint...").strong().color(TEXT_PRIMARY));
                ui.add_space(4.0);
                if danger_button(ui, "Cancel").clicked() {
                    actions.push(OverlayAction::Disconnect);
                }
            });
        }
        OverlayPhase::HostingWaiting { ticket } => {
            card_frame(BG_CARD, ACCENT_SUCCESS).show(ui, |ui| {
                ui.label(
                    RichText::new("Room Ready — Share Code with Guest")
                        .strong()
                        .color(ACCENT_SUCCESS),
                );
                ui.add_space(4.0);
                let mut ro = ticket.clone();
                ui.add(
                    egui::TextEdit::multiline(&mut ro)
                        .desired_rows(3)
                        .desired_width(420.0),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let copy_label = if state.copied_feedback {
                        "Copied!"
                    } else {
                        "Copy Room Code"
                    };
                    if primary_button(ui, copy_label).clicked() {
                        ctx.copy_text(ticket.clone());
                        state.copied_feedback = true;
                    }
                    if danger_button(ui, "Cancel Room").clicked() {
                        state.copied_feedback = false;
                        actions.push(OverlayAction::Disconnect);
                    }
                });
            });
        }
        OverlayPhase::Joining => {
            card_frame(BG_CARD, BORDER_ACCENT).show(ui, |ui| {
                ui.label(
                    RichText::new("Hole punching & connecting to Host...")
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new("Establishing direct UDP path (falls back to relay automatically).")
                        .small()
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(4.0);
                if danger_button(ui, "Cancel").clicked() {
                    actions.push(OverlayAction::Disconnect);
                }
            });
        }
        OverlayPhase::HostingStreaming => {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("HOST · PLAYER 1")
                        .strong()
                        .color(ACCENT_SUCCESS),
                );
                ui.label(
                    RichText::new("Pick 2P VS inside BVN — Guest controls Player 2.")
                        .small()
                        .color(TEXT_SECONDARY),
                );
            });
            ui.add_space(4.0);
            draw_stream_health_panel(state, ui, false);
            ui.add_space(6.0);
            ui.label(RichText::new("Live Preset").small().color(TEXT_SECONDARY));
            draw_preset_selector(state, ui, actions);
            ui.add_space(6.0);
            if danger_button(ui, "Disconnect").clicked() {
                actions.push(OverlayAction::Disconnect);
            }
        }
        OverlayPhase::GuestViewing => {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("GUEST · PLAYER 2")
                        .strong()
                        .color(Color32::from_rgb(135, 200, 255)),
                );
                ui.label(
                    RichText::new("Your local P1 keys drive Player 2 in real time.")
                        .small()
                        .color(TEXT_SECONDARY),
                );
            });
            ui.add_space(4.0);
            draw_stream_health_panel(state, ui, true);
            ui.add_space(6.0);
            if danger_button(ui, "Disconnect").clicked() {
                actions.push(OverlayAction::Disconnect);
            }
        }
    }
}

fn draw_settings_tab_ui(
    state: &mut OverlayState,
    ui: &mut egui::Ui,
    p1_bindings: &KeyBindingSet,
    actions: &mut Vec<OverlayAction>,
) {
    let is_guest = matches!(state.phase, OverlayPhase::GuestViewing);

    card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
        ui.label(RichText::new("Stream Quality & Latency").strong().color(TEXT_PRIMARY));
        if is_guest {
            ui.label(
                RichText::new("Controlled by Host while viewing a remote stream.")
                    .small()
                    .color(TEXT_SECONDARY),
            );
        } else {
            draw_preset_selector(state, ui, actions);
            ui.add_space(6.0);

            let mut adaptive = state.auto_adaptive_quality;
            if ui
                .checkbox(&mut adaptive, "Adaptive Quality (auto-lowers JPEG quality on lag/loss)")
                .changed()
            {
                state.auto_adaptive_quality = adaptive;
                actions.push(OverlayAction::SetAdaptiveQuality(adaptive));
            }
            if state.auto_adaptive_quality && state.effective_jpeg_quality != state.jpeg_quality {
                ui.label(
                    RichText::new(format!(
                        "Active quality trimmed to {}% (target {}%) to reduce lag.",
                        state.effective_jpeg_quality, state.jpeg_quality
                    ))
                    .small()
                    .color(ACCENT_WARN),
                );
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Resolution:").small().color(TEXT_SECONDARY));
                for res in StreamResolution::ALL {
                    if ui
                        .selectable_label(state.stream_resolution == res, res.label())
                        .clicked()
                        && state.stream_resolution != res
                    {
                        state.stream_resolution = res;
                        actions.push(OverlayAction::SetStreamResolution(res));
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Stream FPS:").small().color(TEXT_SECONDARY));
                for fps in [30u8, 60u8] {
                    if ui
                        .selectable_label(state.stream_fps == fps, format!("{fps} FPS"))
                        .clicked()
                        && state.stream_fps != fps
                    {
                        state.stream_fps = fps;
                        actions.push(OverlayAction::SetStreamFps(fps));
                    }
                }
            });
            let mut quality = state.jpeg_quality;
            let chroma = chroma_label_for_quality(quality);
            let slider_label = format!("JPEG {quality}% ({chroma})");
            if ui
                .add(
                    egui::Slider::new(&mut quality, MIN_JPEG_QUALITY..=MAX_JPEG_QUALITY)
                        .text(slider_label),
                )
                .changed()
            {
                actions.push(OverlayAction::SetJpegQuality(quality));
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Flash Quality:").small().color(TEXT_SECONDARY));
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
    });
    ui.add_space(6.0);

    card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("HUD Mode (F2 / F3):").strong().color(TEXT_PRIMARY));
            for mode in HudMode::ALL {
                if ui
                    .selectable_label(state.hud_mode == mode, mode.label())
                    .clicked()
                    && state.hud_mode != mode
                {
                    state.hud_mode = mode;
                    state.show_hud = mode != HudMode::Off;
                    actions.push(OverlayAction::SetHudMode(mode));
                }
            }
        });
    });
    ui.add_space(6.0);

    card_frame(BG_CARD, BORDER_SUBTLE).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Local Keybinds (P1 / Guest)").strong().color(TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Reset Defaults").clicked() {
                    state.waiting_rebind = None;
                    actions.push(OverlayAction::ResetP1Bindings);
                }
            });
        });
        let dups = p1_bindings.duplicate_keys();
        if !dups.is_empty() {
            let names: Vec<&str> = dups.iter().map(|k| k.label()).collect();
            ui.label(
                RichText::new(format!("Duplicate key conflict: {}", names.join(", ")))
                    .small()
                    .color(ACCENT_WARN),
            );
        }
        ui.add_space(2.0);
        egui::Grid::new("bvn_rebind_grid")
            .num_columns(4)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                for pair in KeyAction::ALL.chunks(2) {
                    for &action in pair {
                        ui.label(RichText::new(action.label()).small().color(TEXT_SECONDARY));
                        let is_waiting = state.waiting_rebind == Some(action);
                        let label = if is_waiting {
                            "Press key...".to_string()
                        } else {
                            p1_bindings.key_for(action).label().to_string()
                        };
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .small()
                                .color(if is_waiting { Color32::WHITE } else { TEXT_PRIMARY }),
                        )
                        .fill(if is_waiting { ACCENT_PRIMARY } else { BG_PANEL })
                        .min_size(egui::vec2(72.0, 20.0));
                        if ui.add(btn).clicked() {
                            state.waiting_rebind = Some(action);
                        }
                    }
                    ui.end_row();
                }
            });
    });
}
