//! Room, status and settings UI drawn over the game. The game's own menus stay untouched.

use bvn_net::{NetworkTelemetry, PathKind};
use bvn_protocol::{MAX_INPUT_DELAY, MIN_INPUT_DELAY};
use bvn_runtime::{KeyAction, LogicalKey, RenderQuality};
use egui::{Align, Align2, Color32, CornerRadius, Layout, Margin, RichText, Stroke, Vec2};

use crate::config::{AppConfig, Language, StageResolution};
use crate::online::StallCause;

const PANEL: Color32 = Color32::from_rgb(20, 18, 17);
const FIELD: Color32 = Color32::from_rgb(38, 34, 31);
const LINE: Color32 = Color32::from_rgb(70, 62, 56);
const TEXT: Color32 = Color32::from_rgb(243, 238, 231);
const MUTED: Color32 = Color32::from_rgb(178, 168, 156);
const ACCENT: Color32 = Color32::from_rgb(244, 140, 40);
const ON_ACCENT: Color32 = Color32::from_rgb(28, 16, 4);
const GOOD: Color32 = Color32::from_rgb(122, 200, 120);
const BAD: Color32 = Color32::from_rgb(255, 128, 110);

const PANEL_SIZE: Vec2 = Vec2::new(540.0, 400.0);

/// Up and down move out of single-line text fields; a gamepad has no other way out.
const ARROWS_LEAVE: egui::EventFilter = egui::EventFilter {
    tab: false,
    horizontal_arrows: true,
    vertical_arrows: false,
    escape: false,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayTab {
    #[default]
    Play,
    Controls,
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OverlayPhase {
    #[default]
    Offline,
    CreatingRoom,
    WaitingForGuest {
        ticket: String,
    },
    Joining,
    Connecting,
    Starting {
        percent: u8,
    },
    Playing,
}

/// Something the player should know, phrased by [`Notice::text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    NeedGameFile,
    BadGameFile(String),
    BadRoomCode,
    ConnectionFailed(String),
    GameFileMismatch,
    VersionMismatch,
    PeerLeft,
    Desync,
}

impl Notice {
    pub fn text(&self, language: Language) -> String {
        let (vi, en) = match self {
            Self::NeedGameFile => (
                "Hãy chọn file game.swf trên máy bạn trước.",
                "Choose the game.swf on your computer first.",
            ),
            Self::BadGameFile(err) => {
                return match language {
                    Language::Vietnamese => format!("Không mở được file game: {err}"),
                    Language::English => format!("Could not open the game file: {err}"),
                };
            }
            Self::BadRoomCode => (
                "Mã phòng không đúng. Hãy sao chép lại toàn bộ mã.",
                "That room code is not valid. Copy the whole code again.",
            ),
            Self::ConnectionFailed(err) => {
                return match language {
                    Language::Vietnamese => format!("Không kết nối được: {err}"),
                    Language::English => format!("Could not connect: {err}"),
                };
            }
            Self::GameFileMismatch => (
                "Hai máy đang dùng file game.swf khác nhau. Cả hai cần đúng cùng một bản.",
                "The two computers have different game.swf files. Both need the same version.",
            ),
            Self::VersionMismatch => (
                "Hai máy đang dùng phiên bản ứng dụng khác nhau. Hãy cập nhật cả hai.",
                "The two computers run different versions of this app. Update both.",
            ),
            Self::PeerLeft => ("Đối thủ đã rời phòng hoặc mất mạng.", "Your opponent left or lost connection."),
            Self::Desync => (
                "Hai máy đã lệch trạng thái nên trận đấu dừng lại. Bấm Đấu lại để chơi trận mới.",
                "The two games went out of sync, so the match stopped. Choose Rematch to play again.",
            ),
        };
        tr(language, vi, en).to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayAction {
    HostRoom,
    JoinRoom(String),
    /// Join with the room code on the clipboard, which only the window can read.
    PasteAndJoin,
    Rematch,
    LeaveRoom,
    PickSwf,
    SetBinding(KeyAction, LogicalKey),
    ResetBindings,
    SetDelay { auto: bool, frames: u8 },
    SetRenderQuality(RenderQuality),
    SetStageResolution(StageResolution),
    SetLanguage(Language),
    SetHud(bool),
}

#[derive(Debug, Clone, Default)]
pub struct OverlayState {
    pub phase: OverlayPhase,
    pub menu_open: bool,
    pub tab: OverlayTab,
    pub notice: Option<Notice>,
    pub telemetry: NetworkTelemetry,
    pub input_delay: u8,
    /// Pauses in the last minute, and what caused the latest one.
    pub pauses_per_minute: u32,
    pub pause_cause: Option<StallCause>,
    pub waiting_for_peer: bool,
    pub room_code_input: String,
    pub copied: bool,
    /// The next key press is assigned to this action.
    pub rebinding: Option<KeyAction>,
}

impl OverlayState {
    pub fn show_notice(&mut self, notice: Notice) {
        self.notice = Some(notice);
        self.tab = OverlayTab::Play;
        self.menu_open = true;
    }

    pub fn toggle_menu(&mut self) {
        self.menu_open = !self.menu_open;
        self.rebinding = None;
    }
}

const fn tr<'a>(language: Language, vi: &'a str, en: &'a str) -> &'a str {
    match language {
        Language::Vietnamese => vi,
        Language::English => en,
    }
}

const fn action_label(language: Language, action: KeyAction) -> &'static str {
    let (vi, en) = match action {
        KeyAction::Up => ("Lên", "Up"),
        KeyAction::Down => ("Xuống / đỡ", "Down / guard"),
        KeyAction::Left => ("Trái", "Left"),
        KeyAction::Right => ("Phải", "Right"),
        KeyAction::Attack => ("Đánh", "Attack"),
        KeyAction::Jump => ("Nhảy", "Jump"),
        KeyAction::Dash => ("Lướt", "Dash"),
        KeyAction::Skill => ("Kỹ năng", "Skill"),
        KeyAction::Ultimate => ("Tuyệt kỹ", "Ultimate"),
        KeyAction::Assist => ("Gọi trợ thủ", "Assist"),
        KeyAction::Start => ("Bắt đầu", "Start"),
        KeyAction::Back => ("Tạm dừng / quay lại", "Pause / back"),
    };
    tr(language, vi, en)
}

/// Installs fonts with Vietnamese coverage and the panel colours.
pub fn install_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("noto", include_bytes!("../assets/NotoSans-Regular.ttf").as_slice()),
        ("noto-bold", include_bytes!("../assets/NotoSans-Bold.ttf").as_slice()),
    ] {
        fonts.font_data.insert(name.into(), egui::FontData::from_static(bytes).into());
    }
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "noto".into());
    fonts
        .families
        .insert(egui::FontFamily::Name("heading".into()), vec!["noto-bold".into(), "noto".into()]);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (text_style, size) in [
            (egui::TextStyle::Body, 15.0),
            (egui::TextStyle::Button, 15.0),
            (egui::TextStyle::Small, 13.0),
        ] {
            style.text_styles.insert(text_style, egui::FontId::proportional(size));
        }
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(20.0, egui::FontFamily::Name("heading".into())),
        );
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(14.0, 7.0);
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.extreme_bg_color = FIELD;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke = Stroke::new(1.0, ON_ACCENT);
        let widgets = &mut style.visuals.widgets;
        for (state, fill, line) in [
            (&mut widgets.inactive, FIELD, LINE),
            (&mut widgets.hovered, Color32::from_rgb(52, 46, 42), MUTED),
            (&mut widgets.active, Color32::from_rgb(62, 54, 48), ACCENT),
        ] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, line);
            state.corner_radius = CornerRadius::same(4);
        }
    });
}

pub fn draw_overlay(
    state: &mut OverlayState,
    config: &AppConfig,
    has_swf: bool,
    ctx: &egui::Context,
) -> Vec<OverlayAction> {
    let mut actions = Vec::new();
    let lang = config.language;

    match &state.phase {
        OverlayPhase::Starting { percent } => banner(ctx, &match lang {
            Language::Vietnamese => format!("Đang chuẩn bị trận đấu… {percent}%"),
            Language::English => format!("Preparing the match… {percent}%"),
        }),
        OverlayPhase::Playing if state.waiting_for_peer => {
            banner(ctx, tr(lang, "Đang chờ đối thủ…", "Waiting for your opponent…"));
        }
        OverlayPhase::Playing if config.show_hud && !state.menu_open => draw_hud(state, lang, ctx),
        _ => {}
    }

    if !state.menu_open {
        return actions;
    }
    let frame = egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(20));
    egui::Window::new("bvn-menu")
        .title_bar(false)
        .resizable(false)
        .frame(frame)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .fixed_size(PANEL_SIZE)
        .show(ctx, |ui| {
            ui.set_min_size(PANEL_SIZE);
            let mut selected_tab = None;
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.spacing_mut().item_spacing.x = 18.0;
                for (tab, vi, en) in [
                    (OverlayTab::Play, "Chơi mạng", "Online"),
                    (OverlayTab::Controls, "Phím bấm", "Controls"),
                    (OverlayTab::Settings, "Cài đặt", "Settings"),
                ] {
                    let selected = state.tab == tab;
                    let label = RichText::new(tr(lang, vi, en)).color(if selected { ACCENT } else { MUTED });
                    let button = ui.add(egui::Button::new(label.strong()).frame(false));
                    if button.clicked() {
                        state.tab = tab;
                        state.rebinding = None;
                    }
                    if selected {
                        selected_tab = Some(button);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(tr(lang, "Đóng (F1)", "Close (F1)")).clicked() {
                        state.menu_open = false;
                        state.rebinding = None;
                    }
                });
            });
            ui.separator();
            if let Some(notice) = &state.notice {
                ui.add(egui::Label::new(RichText::new(notice.text(lang)).color(BAD)).wrap());
                ui.add_space(4.0);
            }
            match state.tab {
                OverlayTab::Play => draw_play(state, lang, has_swf, ui, &mut actions),
                OverlayTab::Controls => draw_controls(state, config, ui, &mut actions),
                OverlayTab::Settings => draw_settings(config, ui, &mut actions),
            }
            // Arrow keys and gamepads move from the focused item, so there must always be one.
            if let Some(tab) = selected_tab {
                focus_if_none(&tab);
            }
        });
    draw_focus_ring(ctx);
    actions
}

fn focus_if_none(response: &egui::Response) {
    if response.ctx.memory(|memory| memory.focused().is_none()) {
        response.request_focus();
    }
}

fn draw_focus_ring(ctx: &egui::Context) {
    if let Some(id) = ctx.memory(|memory| memory.focused())
        && let Some(focused) = ctx.read_response(id)
    {
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("bvn-focus"));
        ctx.layer_painter(layer).rect_stroke(
            focused.rect.expand(2.0),
            CornerRadius::same(6),
            Stroke::new(2.0, TEXT),
            egui::StrokeKind::Outside,
        );
    }
}

/// The main thing to do on a screen; confirming without moving first triggers it.
fn primary(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let response = ui.add(
        egui::Button::new(RichText::new(label).color(ON_ACCENT).strong())
            .fill(ACCENT)
            .stroke(Stroke::NONE),
    );
    focus_if_none(&response);
    response
}

fn choice(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let (text, fill) = if selected { (ON_ACCENT, ACCENT) } else { (TEXT, FIELD) };
    ui.add(egui::Button::new(RichText::new(label).color(text)).fill(fill)).clicked()
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(MUTED)).wrap());
}

fn busy(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().color(ACCENT));
        ui.label(text);
    });
}

fn draw_play(
    state: &mut OverlayState,
    lang: Language,
    has_swf: bool,
    ui: &mut egui::Ui,
    actions: &mut Vec<OverlayAction>,
) {
    let cancel = tr(lang, "Huỷ", "Cancel");
    match state.phase.clone() {
        OverlayPhase::Offline if !has_swf => {
            ui.heading(tr(lang, "Chọn file game", "Choose the game file"));
            hint(ui, tr(
                lang,
                "Ứng dụng chạy bản Bleach vs Naruto 3.3 có sẵn trên máy bạn. Hãy chỉ tới file game.swf của bạn; lần sau ứng dụng sẽ tự nhớ.",
                "This app runs the copy of Bleach vs Naruto 3.3 you already have. Point it to your game.swf; it will be remembered.",
            ));
            ui.add_space(8.0);
            if primary(ui, tr(lang, "Chọn game.swf", "Choose game.swf")).clicked() {
                actions.push(OverlayAction::PickSwf);
            }
        }
        OverlayPhase::Offline => {
            ui.heading(tr(lang, "Mời bạn vào phòng", "Invite a friend"));
            hint(ui, tr(
                lang,
                "Bạn là P1. Gửi mã phòng cho bạn bè, trận đấu tự bắt đầu khi họ vào.",
                "You play as P1. Send the room code; the match starts once your friend joins.",
            ));
            if primary(ui, tr(lang, "Tạo phòng", "Create room")).clicked() {
                state.copied = false;
                actions.push(OverlayAction::HostRoom);
            }
            ui.add_space(16.0);
            ui.heading(tr(lang, "Vào phòng của bạn bè", "Join a friend"));
            if ui.button(tr(lang, "Dán mã và vào phòng", "Paste code and join")).clicked() {
                actions.push(OverlayAction::PasteAndJoin);
            }
            ui.horizontal(|ui| {
                let field = egui::TextEdit::singleline(&mut state.room_code_input)
                    .event_filter(ARROWS_LEAVE)
                    .hint_text(tr(lang, "Hoặc gõ mã phòng vào đây", "Or type the room code here"))
                    .desired_width(360.0)
                    .margin(Margin::symmetric(10, 8));
                let response = ui.add(field);
                let submitted =
                    response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui.button(tr(lang, "Vào phòng", "Join")).clicked() || submitted {
                    actions.push(OverlayAction::JoinRoom(state.room_code_input.trim().to_owned()));
                }
            });
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                if ui.button(tr(lang, "Đổi file game…", "Change game file…")).clicked() {
                    actions.push(OverlayAction::PickSwf);
                }
            });
        }
        OverlayPhase::CreatingRoom => {
            busy(ui, tr(lang, "Đang tạo phòng…", "Creating the room…"));
            if ui.button(cancel).clicked() {
                actions.push(OverlayAction::LeaveRoom);
            }
        }
        OverlayPhase::WaitingForGuest { ticket } => {
            ui.heading(tr(lang, "Phòng đã sẵn sàng", "Your room is ready"));
            hint(ui, tr(
                lang,
                "Sao chép mã rồi gửi cho bạn bè. Giữ cửa sổ này mở trong lúc chờ.",
                "Copy the code and send it to your friend. Keep this window open while you wait.",
            ));
            let mut shown = ticket.as_str();
            ui.add(egui::TextEdit::singleline(&mut shown).event_filter(ARROWS_LEAVE).desired_width(f32::INFINITY).margin(Margin::symmetric(10, 8)));
            ui.horizontal(|ui| {
                let label = if state.copied {
                    tr(lang, "Đã sao chép", "Copied")
                } else {
                    tr(lang, "Sao chép mã", "Copy code")
                };
                if primary(ui, label).clicked() {
                    ui.ctx().copy_text(ticket.clone());
                    state.copied = true;
                }
                if ui.button(tr(lang, "Đóng phòng", "Close room")).clicked() {
                    actions.push(OverlayAction::LeaveRoom);
                }
            });
            ui.add_space(8.0);
            busy(ui, tr(lang, "Đang chờ bạn bè vào phòng…", "Waiting for your friend…"));
        }
        OverlayPhase::Joining | OverlayPhase::Connecting => {
            busy(ui, tr(lang, "Đang kết nối…", "Connecting…"));
            if ui.button(cancel).clicked() {
                actions.push(OverlayAction::LeaveRoom);
            }
        }
        OverlayPhase::Starting { .. } | OverlayPhase::Playing => {
            ui.heading(tr(lang, "Đang trong phòng", "In a room"));
            ui.label(link_summary(state, lang));
            hint(ui, tr(
                lang,
                "Trận đấu vẫn chạy khi mở bảng này. Đấu lại sẽ đưa cả hai về màn chọn nhân vật.",
                "The match keeps running while this is open. Rematch takes both players to character select.",
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                // Confirming right away must never wipe a running match, so going back is the default.
                let stopped = state.notice == Some(Notice::Desync);
                let rematch = tr(lang, "Đấu lại", "Rematch");
                let rematch = if stopped {
                    primary(ui, rematch)
                } else {
                    if primary(ui, tr(lang, "Đánh tiếp", "Keep fighting")).clicked() {
                        state.menu_open = false;
                    }
                    ui.button(rematch)
                };
                if rematch.clicked() {
                    actions.push(OverlayAction::Rematch);
                }
                if ui.button(tr(lang, "Rời phòng", "Leave room")).clicked() {
                    actions.push(OverlayAction::LeaveRoom);
                }
            });
        }
    }
}

fn draw_controls(
    state: &mut OverlayState,
    config: &AppConfig,
    ui: &mut egui::Ui,
    actions: &mut Vec<OverlayAction>,
) {
    let lang = config.language;
    hint(ui, tr(
        lang,
        "Chơi mạng luôn dùng bộ phím này, dù bạn là P1 hay P2. Bấm vào một phím để đổi. Tay cầm được nhận tự động.",
        "Online play always uses these keys, whether you are P1 or P2. Click a key to change it. Gamepads work automatically.",
    ));
    let duplicates = config.p1_bindings.duplicate_keys();
    egui::Grid::new("bindings").num_columns(4).spacing(Vec2::new(14.0, 6.0)).show(ui, |ui| {
        for (i, action) in KeyAction::ALL.into_iter().enumerate() {
            let key = config.p1_bindings.key_for(action);
            ui.label(action_label(lang, action));
            let waiting = state.rebinding == Some(action);
            let text = if waiting { tr(lang, "Nhấn phím…", "Press a key…") } else { key.label() };
            let color = if waiting {
                ACCENT
            } else if duplicates.contains(&key) {
                BAD
            } else {
                TEXT
            };
            let button = egui::Button::new(RichText::new(text).color(color)).min_size(Vec2::new(92.0, 30.0));
            if ui.add(button).clicked() {
                state.rebinding = Some(action);
            }
            if i % 2 == 1 {
                ui.end_row();
            }
        }
    });
    if !duplicates.is_empty() {
        ui.colored_label(BAD, tr(lang, "Có phím đang dùng cho hai việc.", "A key is used for two actions."));
    }
    if ui.button(tr(lang, "Về mặc định", "Reset to defaults")).clicked() {
        actions.push(OverlayAction::ResetBindings);
    }
}

fn draw_settings(config: &AppConfig, ui: &mut egui::Ui, actions: &mut Vec<OverlayAction>) {
    let lang = config.language;
    egui::Grid::new("settings").num_columns(2).spacing(Vec2::new(24.0, 14.0)).show(ui, |ui| {
        ui.label(tr(lang, "Độ nét", "Sharpness"));
        ui.horizontal(|ui| {
            for resolution in StageResolution::ALL {
                if choice(ui, config.stage_resolution == resolution, resolution.label()) {
                    actions.push(OverlayAction::SetStageResolution(resolution));
                }
            }
        });
        ui.end_row();

        ui.label(tr(lang, "Khử răng cưa", "Smoothing"));
        ui.horizontal(|ui| {
            for (quality, vi, en) in [
                (RenderQuality::Low, "Tắt", "Off"),
                (RenderQuality::Medium, "Vừa", "Medium"),
                (RenderQuality::High, "Cao", "High"),
            ] {
                if choice(ui, config.render_quality == quality, tr(lang, vi, en)) {
                    actions.push(OverlayAction::SetRenderQuality(quality));
                }
            }
        });
        ui.end_row();

        ui.label(tr(lang, "Độ trễ phím khi tạo phòng", "Input delay when hosting"));
        ui.vertical(|ui| {
            let (mut auto, mut frames) = (config.auto_delay, config.input_delay);
            let mut changed = ui.checkbox(&mut auto, tr(lang, "Tự chỉnh theo mạng", "Follow the connection")).changed();
            changed |= ui
                .add_enabled(!auto, egui::Slider::new(&mut frames, MIN_INPUT_DELAY..=MAX_INPUT_DELAY))
                .changed();
            if changed {
                actions.push(OverlayAction::SetDelay { auto, frames });
            }
        });
        ui.end_row();

        ui.label(tr(lang, "Trạng thái mạng trong trận", "Connection status in match"));
        let mut show = config.show_hud;
        if ui.checkbox(&mut show, tr(lang, "Hiện (F2)", "Show (F2)")).changed() {
            actions.push(OverlayAction::SetHud(show));
        }
        ui.end_row();

        ui.label("Ngôn ngữ / Language");
        ui.horizontal(|ui| {
            for (language, label) in [(Language::Vietnamese, "Tiếng Việt"), (Language::English, "English")] {
                if choice(ui, lang == language, label) {
                    actions.push(OverlayAction::SetLanguage(language));
                }
            }
        });
        ui.end_row();
    });
}

fn link_summary(state: &OverlayState, lang: Language) -> String {
    let telemetry = &state.telemetry;
    let path = match telemetry.path_kind {
        PathKind::Direct => tr(lang, "trực tiếp", "direct"),
        PathKind::Relayed => tr(lang, "qua máy trung chuyển", "relayed"),
        PathKind::Unknown => tr(lang, "đang dò đường", "finding a route"),
    };
    let (ping, delay) = (telemetry.rtt_ms, state.input_delay);
    let mut text = match lang {
        Language::Vietnamese => format!("Ping {ping} ms, trễ phím {delay}, {path}"),
        Language::English => format!("Ping {ping} ms, input delay {delay}, {path}"),
    };
    if state.pauses_per_minute > 0 {
        let count = state.pauses_per_minute;
        let cause = match state.pause_cause {
            Some(StallCause::ThisComputer) => tr(lang, "máy bạn chậm", "your computer is slow"),
            Some(StallCause::PeerComputer) => tr(lang, "máy bên kia chậm", "their computer is slow"),
            _ => tr(lang, "mạng giật", "unstable connection"),
        };
        text += &match lang {
            Language::Vietnamese => format!(", khựng {count} lần/phút ({cause})"),
            Language::English => format!(", {count} pauses/min ({cause})"),
        };
    }
    text
}

/// Small line between the two energy bars, the only free spot in the game's own HUD.
fn draw_hud(state: &OverlayState, lang: Language, ctx: &egui::Context) {
    let telemetry = &state.telemetry;
    let color = if telemetry.rtt_ms > 120 || telemetry.loss_permille >= 50 || state.pauses_per_minute > 10 {
        BAD
    } else if telemetry.rtt_ms > 70 || telemetry.loss_permille >= 20 || state.pauses_per_minute > 2 {
        ACCENT
    } else {
        GOOD
    };
    egui::Area::new(egui::Id::unique("bvn-hud"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -6.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(PANEL.gamma_multiply(0.8))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| ui.label(RichText::new(link_summary(state, lang)).small().color(color)));
        });
}

fn banner(ctx: &egui::Context, text: &str) {
    egui::Area::new(egui::Id::unique("bvn-banner"))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, ACCENT))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| ui.heading(text));
        });
}
