//! Room, status and settings UI drawn over the game. The game's own menus stay untouched.

use std::collections::HashMap;

use bvn_net::{DirectAddrSummary, NetworkTelemetry, PathKind};
use bvn_protocol::{MAX_INPUT_DELAY, MIN_INPUT_DELAY};
use bvn_runtime::{KeyAction, LogicalKey, RenderQuality};
use egui::{Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, RichText, Stroke, Vec2};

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

const WARN: Color32 = Color32::from_rgb(240, 190, 90);

const PANEL_SIZE: Vec2 = Vec2::new(680.0, 490.0);
/// Waiting longer than this for a connection usually means something blocks it.
const SLOW_CONNECT_SECS: f64 = 8.0;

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
    Guide,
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

/// Page of the guide tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GuidePage {
    #[default]
    FirstMatch,
    HowItWorks,
    DirectTailscale,
    Trouble,
}

/// Places the first-run tour points at, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TourStop {
    Invite,
    Join,
    SameVersion,
    Controls,
    Guide,
}

impl TourStop {
    pub const ALL: [Self; 5] =
        [Self::Invite, Self::Join, Self::SameVersion, Self::Controls, Self::Guide];

    fn text(self, lang: Language) -> &'static str {
        match self {
            Self::Invite => tr(
                lang,
                "Muốn mời bạn bè? Bấm đây để mở phòng, rồi gửi lời mời cho họ.",
                "Inviting a friend? Create a room here, then send them the invitation.",
            ),
            Self::Join => tr(
                lang,
                "Được bạn bè mời? Sao chép cả tin nhắn của họ rồi bấm đây. Ứng dụng tự tìm mã phòng.",
                "Got an invitation? Copy the whole message, then press here. The app finds the code in it.",
            ),
            Self::SameVersion => tr(
                lang,
                "Hai máy phải có dòng này giống hệt nhau. Nếu khác, hai bên không vào chung phòng được.",
                "This line must be identical on both computers. If it differs, you cannot share a room.",
            ),
            Self::Controls => tr(
                lang,
                "Xem và đổi phím ở đây. Chơi mạng luôn dùng bộ phím của P1, dù bạn vào sau.",
                "See and change your keys here. Online you always use the P1 keys, even as the guest.",
            ),
            Self::Guide => tr(
                lang,
                "Cần xem lại thì vào đây. Trong lúc chơi, bấm F1 để mở bảng này bất cứ lúc nào.",
                "Come back here for help. While playing, F1 opens this panel at any time.",
            ),
        }
    }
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
                "Không tìm thấy mã phòng. Hãy sao chép lại cả tin nhắn mời của bạn bè.",
                "No room code found. Copy your friend's whole invitation again.",
            ),
            Self::ConnectionFailed(_) => (
                "Không kết nối được. Kiểm tra mạng, tắt VPN rồi thử lại, hoặc để người kia tạo phòng. Xem thêm ở Hướng dẫn, mục Gặp trục trặc.",
                "Could not connect. Check the network, turn off any VPN and try again, or let your friend create the room. See Guide, Troubleshooting.",
            ),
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
    SetDirectOnly(bool),
    SetCustomRelay(Option<String>),
    SetRenderQuality(RenderQuality),
    SetStageResolution(StageResolution),
    SetLanguage(Language),
    SetHud(bool),
    /// The first-run tour was finished or skipped.
    FinishTour,
}

#[derive(Debug, Clone, Default)]
pub struct OverlayState {
    pub phase: OverlayPhase,
    pub menu_open: bool,
    pub tab: OverlayTab,
    pub notice: Option<Notice>,
    pub telemetry: NetworkTelemetry,
    pub direct_summary: DirectAddrSummary,
    pub input_delay: u8,
    /// Pauses in the last minute, and what caused the latest one.
    pub pauses_per_minute: u32,
    pub pause_cause: Option<StallCause>,
    pub waiting_for_peer: bool,
    pub room_code_input: String,
    pub custom_relay_input: String,
    pub copied: bool,
    /// Whether this side opened the room.
    pub hosting: bool,
    /// Short fingerprint of the loaded game file, for comparing with a friend.
    pub game_id: Option<String>,
    pub guide: GuidePage,
    /// Index into [`TourStop::ALL`] while the first-run tour is showing.
    pub tour: Option<usize>,
    /// When the current phase was first drawn.
    pub phase_since: Option<(std::mem::Discriminant<OverlayPhase>, f64)>,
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

/// Message for the friend. It carries the instructions, and the room code can be found in it by
/// [`crate::online::find_room_code`].
pub fn invitation(lang: Language, ticket: &str, game_id: Option<&str>) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let game = game_id.unwrap_or("?");
    match lang {
        Language::Vietnamese => format!(
            "Vào chơi với mình!\n\
             1. Mở ứng dụng (bản {version}, file game {game}).\n\
             2. Sao chép cả tin nhắn này.\n\
             3. Bấm F1, chọn \"Dán lời mời và vào phòng\".\n\n{ticket}"
        ),
        Language::English => format!(
            "Come play with me!\n\
             1. Open the app (version {version}, game file {game}).\n\
             2. Copy this whole message.\n\
             3. Press F1 and choose \"Paste invitation and join\".\n\n{ticket}"
        ),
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
            egui::FontId::new(21.0, egui::FontFamily::Name("heading".into())),
        );
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(16.0, 9.0);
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
            state.corner_radius = CornerRadius::same(6);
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
    let now = ctx.input(|input| input.time);
    let phase = std::mem::discriminant(&state.phase);
    if state.phase_since.is_none_or(|(since, _)| since != phase) {
        state.phase_since = Some((phase, now));
    }
    // The tour explains the start screen, so anything else puts it off.
    let touring = state.tour.is_some()
        && has_swf
        && state.menu_open
        && state.phase == OverlayPhase::Offline
        && state.notice.is_none();
    if touring {
        state.tab = OverlayTab::Play;
    }
    let mut stops: HashMap<TourStop, Rect> = HashMap::new();

    match &state.phase {
        OverlayPhase::Starting { percent } => banner(ctx, &match lang {
            Language::Vietnamese => format!("Đang chuẩn bị trận đấu… {percent}%"),
            Language::English => format!("Preparing the match… {percent}%"),
        }),
        OverlayPhase::Playing if state.waiting_for_peer => {
            banner(ctx, tr(lang, "Mạng khựng, đang chờ máy bên kia…", "Connection paused, waiting for the other computer…"));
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
            ui.set_max_size(PANEL_SIZE);
            let mut selected_tab = None;
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.spacing_mut().item_spacing.x = 18.0;
                for (tab, vi, en) in [
                    (OverlayTab::Play, "Chơi mạng", "Online"),
                    (OverlayTab::Guide, "Hướng dẫn", "Guide"),
                    (OverlayTab::Controls, "Phím bấm", "Controls"),
                    (OverlayTab::Settings, "Cài đặt", "Settings"),
                ] {
                    let selected = state.tab == tab;
                    let label = RichText::new(tr(lang, vi, en)).color(if selected { ACCENT } else { MUTED });
                    let button = ui.add(egui::Button::new(label.strong()).frame(false));
                    match tab {
                        OverlayTab::Guide => stops.insert(TourStop::Guide, button.rect),
                        OverlayTab::Controls => stops.insert(TourStop::Controls, button.rect),
                        _ => None,
                    };
                    if selected {
                        let y = button.rect.bottom() + 3.0;
                        ui.painter().hline(button.rect.x_range(), y, Stroke::new(2.0, ACCENT));
                    }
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
                note(ui, BAD, &notice.text(lang));
                if let Notice::ConnectionFailed(detail) = notice {
                    ui.add(egui::Label::new(RichText::new(detail).small().color(MUTED)).truncate());
                }
                ui.add_space(4.0);
            }
            match state.tab {
                OverlayTab::Play => {
                    draw_play(state, config, has_swf, now, &mut stops, ui, &mut actions)
                }
                OverlayTab::Guide => draw_guide(state, lang, ui),
                OverlayTab::Controls => draw_controls(state, config, ui, &mut actions),
                OverlayTab::Settings => draw_settings(state, config, ui, &mut actions),
            }
            // Arrow keys and gamepads move from the focused item, so there must always be one.
            if let Some(tab) = selected_tab {
                focus_if_none(&tab);
            }
        });
    if touring {
        draw_tour(state, lang, &stops, ctx, &mut actions);
    }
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

/// Two columns with a gutter. egui's own columns stretch buttons and justify text.
fn two_columns(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut [egui::Ui; 2])) {
    const GUTTER: f32 = 32.0;
    let area = ui.available_rect_before_wrap();
    let width = (area.width() - GUTTER) / 2.0;
    let column = |ui: &mut egui::Ui, x: f32| {
        let rect = Rect::from_min_size(Pos2::new(x, area.top()), Vec2::new(width, area.height()));
        ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)))
    };
    let mut columns = [column(ui, area.left()), column(ui, area.left() + width + GUTTER)];
    add_contents(&mut columns);
    let bottom = columns[0].min_rect().bottom().max(columns[1].min_rect().bottom());
    let used = Rect::from_min_max(area.min, Pos2::new(area.right(), bottom));
    ui.painter().vline(area.center().x, used.y_range(), Stroke::new(1.0, LINE));
    ui.allocate_rect(used, egui::Sense::hover());
}

/// A message that stands out from the running text.
fn note(ui: &mut egui::Ui, color: Color32, text: &str) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).color(TEXT)).wrap());
        });
}

/// Numbered line of steps with the current one highlighted.
fn step_line(ui: &mut egui::Ui, labels: &[&str], current: usize) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), egui::Sense::hover());
    let painter = ui.painter();
    let column = rect.width() / labels.len() as f32;
    let center = |i: usize| Pos2::new(rect.left() + column * (i as f32 + 0.5), rect.top() + 15.0);
    for i in 1..labels.len() {
        let color = if i <= current { GOOD } else { LINE };
        painter.hline(
            center(i - 1).x + 18.0..=center(i).x - 18.0,
            center(i).y,
            Stroke::new(2.0, color),
        );
    }
    for (i, label) in labels.iter().enumerate() {
        let at = center(i);
        let color = if i < current {
            painter.circle_filled(at, 12.0, GOOD);
            check_mark(painter, at, ON_ACCENT);
            MUTED
        } else {
            let (fill, digit) = if i == current { (ACCENT, ON_ACCENT) } else { (FIELD, MUTED) };
            painter.circle(at, 12.0, fill, Stroke::new(1.0, if i == current { ACCENT } else { LINE }));
            painter.text(at, Align2::CENTER_CENTER, i + 1, FontId::proportional(14.0), digit);
            if i == current { TEXT } else { MUTED }
        };
        painter.text(
            at + Vec2::new(0.0, 19.0),
            Align2::CENTER_TOP,
            label,
            FontId::proportional(13.5),
            color,
        );
    }
    ui.add_space(6.0);
}

fn check_mark(painter: &egui::Painter, at: Pos2, color: Color32) {
    let points = [(-5.0, 0.0), (-1.5, 3.5), (5.0, -4.0)].map(|(x, y)| at + Vec2::new(x, y));
    painter.line(points.to_vec(), Stroke::new(2.0, color));
}

fn host_steps(ui: &mut egui::Ui, lang: Language, current: usize) {
    let labels = match lang {
        Language::Vietnamese => ["Mở phòng", "Gửi lời mời", "Bạn bè vào", "Chọn nhân vật"],
        Language::English => ["Open a room", "Send invitation", "Friend joins", "Pick fighters"],
    };
    step_line(ui, &labels, current);
}

fn guest_steps(ui: &mut egui::Ui, lang: Language, current: usize) {
    let labels = match lang {
        Language::Vietnamese => ["Dán lời mời", "Nối hai máy", "Chọn nhân vật"],
        Language::English => ["Paste invitation", "Connect", "Pick fighters"],
    };
    step_line(ui, &labels, current);
}

/// What must match on both computers.
fn identity(state: &OverlayState, lang: Language) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let game = state.game_id.as_deref().unwrap_or("?");
    match lang {
        Language::Vietnamese => format!("Ứng dụng {version}, file game {game}"),
        Language::English => format!("App {version}, game file {game}"),
    }
}

fn draw_play(
    state: &mut OverlayState,
    config: &AppConfig,
    has_swf: bool,
    now: f64,
    stops: &mut HashMap<TourStop, Rect>,
    ui: &mut egui::Ui,
    actions: &mut Vec<OverlayAction>,
) {
    let lang = config.language;
    let direct_only = config.direct_only;
    let waited = state.phase_since.map_or(0.0, |(_, since)| now - since);
    match state.phase.clone() {
        OverlayPhase::Offline if !has_swf => {
            ui.add_space(6.0);
            ui.heading(tr(lang, "Trước tiên, chọn file game của bạn", "First, choose your game file"));
            hint(ui, tr(
                lang,
                "Ứng dụng này không kèm game. Nó mở bản Bleach vs Naruto 3.3 bạn đã có và thêm phần chơi mạng. Hãy tìm file game.swf trên máy; lần sau ứng dụng tự nhớ.",
                "This app does not include the game. It opens the copy of Bleach vs Naruto 3.3 you already have and adds online play. Find game.swf on your computer; it will be remembered.",
            ));
            ui.add_space(8.0);
            if primary(ui, tr(lang, "Chọn game.swf", "Choose game.swf")).clicked() {
                actions.push(OverlayAction::PickSwf);
            }
            ui.add_space(12.0);
            hint(ui, tr(
                lang,
                "Bạn bè của bạn cũng cần đúng bản game.swf này.",
                "Your friend needs exactly the same game.swf.",
            ));
        }
        OverlayPhase::Offline => draw_start(state, lang, stops, ui, actions),
        OverlayPhase::CreatingRoom => {
            host_steps(ui, lang, 0);
            busy(ui, tr(lang, "Đang mở phòng, thường mất vài giây…", "Opening the room, usually a few seconds…"));
            cancel_button(ui, lang, actions);
        }
        OverlayPhase::WaitingForGuest { ticket } => {
            host_steps(ui, lang, if state.copied { 2 } else { 1 });
            ui.heading(if state.copied {
                tr(lang, "Dán lời mời vào tin nhắn cho bạn bè", "Paste the invitation into a chat")
            } else {
                tr(lang, "Phòng đã mở. Gửi lời mời đi!", "Your room is open. Send the invitation!")
            });
            hint(ui, tr(
                lang,
                "Lời mời có sẵn mã phòng và cách vào. Gửi qua Zalo, Messenger, Discord đều được. Chỉ gửi cho người bạn muốn chơi cùng.",
                "The invitation holds the room code and the steps to join. Send it over any chat app, only to the person you want to play with.",
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let label = if state.copied {
                    tr(lang, "Đã sao chép, bấm để chép lại", "Copied, press to copy again")
                } else {
                    tr(lang, "Sao chép lời mời", "Copy invitation")
                };
                if primary(ui, label).clicked() {
                    ui.ctx().copy_text(invitation(lang, &ticket, state.game_id.as_deref()));
                    state.copied = true;
                }
                if ui.button(tr(lang, "Đóng phòng", "Close room")).clicked() {
                    actions.push(OverlayAction::LeaveRoom);
                }
            });
            ui.add_space(10.0);
            busy(ui, tr(
                lang,
                "Đang chờ bạn bè vào. Trận tự bắt đầu, bạn không cần bấm gì thêm.",
                "Waiting for your friend. The match starts by itself.",
            ));
            ui.add_space(8.0);
            let preview = invitation(lang, "", state.game_id.as_deref());
            let code: String = ticket.chars().take(36).collect();
            ui.label(RichText::new(tr(lang, "Bạn bè sẽ nhận được:", "Your friend will receive:")).color(MUTED));
            egui::Frame::new()
                .fill(FIELD)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for line in preview.trim_end().lines().map(str::to_owned).chain([format!("{code}…")]) {
                        ui.label(RichText::new(line).small());
                    }
                });
            ui.add_space(4.0);
            hint(ui, tr(
                lang,
                "Giữ ứng dụng mở. Đóng bảng này thì phòng vẫn chờ, và bạn chơi một mình trong lúc đợi được.",
                "Keep the app open. You can close this panel and play alone; the room stays open.",
            ));
            if direct_only {
                let (color, message) = if let Some(ip) = state.direct_summary.tailscale_ip {
                    (
                        GOOD,
                        match lang {
                            Language::Vietnamese => {
                                format!("Đã thấy Tailscale ({ip}). Chế độ Chỉ nối thẳng sẵn sàng — không đi qua relay quốc tế.")
                            }
                            Language::English => {
                                format!("Tailscale detected ({ip}). Direct-only mode is ready — internet relays are skipped.")
                            }
                        },
                    )
                } else if let Some(ip) = state.direct_summary.lan_ip {
                    (
                        WARN,
                        match lang {
                            Language::Vietnamese => {
                                format!("Chưa thấy Tailscale (chỉ có LAN: {ip}). Chơi cùng Wi-Fi thì được; chơi xa hãy bật Tailscale rồi tạo phòng lại.")
                            }
                            Language::English => {
                                format!("Tailscale not detected (LAN only: {ip}). Fine on the same Wi-Fi; for remote play, start Tailscale and reopen the room.")
                            }
                        },
                    )
                } else {
                    (
                        WARN,
                        tr(
                            lang,
                            "Chưa phát hiện IP Tailscale hay LAN. Hãy kiểm tra mạng hoặc tắt Chỉ nối thẳng.",
                            "No Tailscale or LAN IP detected yet. Check your network or turn off Direct-only mode.",
                        )
                        .to_owned(),
                    )
                };
                note(ui, color, &message);
            }
        }
        phase @ (OverlayPhase::Joining | OverlayPhase::Connecting) => {
            if state.hosting {
                host_steps(ui, lang, 2);
            } else {
                guest_steps(ui, lang, 1);
            }
            busy(ui, if phase == OverlayPhase::Joining {
                tr(lang, "Đang tìm máy của bạn bè…", "Looking for your friend's computer…")
            } else {
                tr(lang, "Đã thấy nhau. Đang so file game và đo mạng…", "Found each other. Comparing game files and measuring the connection…")
            });
            if waited > SLOW_CONNECT_SECS {
                ui.add_space(6.0);
                note(ui, WARN, tr(
                    lang,
                    "Lâu hơn bình thường. Hỏi bạn bè xem phòng còn mở không, và cả hai có đang bật VPN không.",
                    "This is taking longer than usual. Check that your friend's room is still open and that neither of you uses a VPN.",
                ));
            }
            hint(ui, tr(
                lang,
                "Thường mất dưới 10 giây. Nối xong, cả hai cùng tới màn chọn nhân vật.",
                "Usually under 10 seconds. Then both of you go to character select.",
            ));
            cancel_button(ui, lang, actions);
        }
        OverlayPhase::Starting { .. } | OverlayPhase::Playing => draw_room(state, lang, ui, actions),
    }
}

fn cancel_button(ui: &mut egui::Ui, lang: Language, actions: &mut Vec<OverlayAction>) {
    ui.add_space(8.0);
    if ui.button(tr(lang, "Huỷ", "Cancel")).clicked() {
        actions.push(OverlayAction::LeaveRoom);
    }
}

fn draw_start(
    state: &mut OverlayState,
    lang: Language,
    stops: &mut HashMap<TourStop, Rect>,
    ui: &mut egui::Ui,
    actions: &mut Vec<OverlayAction>,
) {
    ui.add_space(6.0);
    two_columns(ui, |columns| {
        let ui = &mut columns[0];
        ui.heading(tr(lang, "Mời bạn bè", "Invite a friend"));
        hint(ui, tr(
            lang,
            "Bạn mở phòng và là người chơi P1, đứng bên trái.",
            "You open the room and play as P1, on the left.",
        ));
        ui.add_space(4.0);
        let create = primary(ui, tr(lang, "Tạo phòng", "Create room"));
        stops.insert(TourStop::Invite, create.rect);
        if create.clicked() {
            state.copied = false;
            actions.push(OverlayAction::HostRoom);
        }

        let ui = &mut columns[1];
        ui.heading(tr(lang, "Được bạn bè mời", "Join a friend"));
        hint(ui, tr(
            lang,
            "Sao chép tin nhắn mời rồi bấm nút dưới. Bạn là P2.",
            "Copy their message, then press the button. You play as P2.",
        ));
        ui.add_space(4.0);
        let paste = ui.button(tr(lang, "Dán lời mời và vào phòng", "Paste invitation and join"));
        stops.insert(TourStop::Join, paste.rect);
        if paste.clicked() {
            actions.push(OverlayAction::PasteAndJoin);
        }
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut state.room_code_input)
                .event_filter(ARROWS_LEAVE)
                .hint_text(tr(lang, "Hoặc dán mã vào đây", "Or paste the code here"))
                .desired_width(206.0)
                .margin(Margin::symmetric(10, 8));
            let response = ui.add(field);
            let submitted =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui.button(tr(lang, "Vào", "Join")).clicked() || submitted {
                actions.push(OverlayAction::JoinRoom(state.room_code_input.trim().to_owned()));
            }
        });
    });
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        ui.horizontal(|ui| {
            if ui.button(tr(lang, "Đổi file game…", "Change game file…")).clicked() {
                actions.push(OverlayAction::PickSwf);
            }
        });
        let line = ui.label(RichText::new(identity(state, lang)).strong());
        stops.insert(TourStop::SameVersion, line.rect);
        ui.label(
            RichText::new(tr(lang, "Hai máy phải giống nhau ở dòng này:", "Both computers must show the same line:"))
                .color(MUTED),
        );
        ui.add_space(2.0);
        ui.separator();
    });
}

fn draw_room(
    state: &mut OverlayState,
    lang: Language,
    ui: &mut egui::Ui,
    actions: &mut Vec<OverlayAction>,
) {
    // A stopped match has nothing to measure, and praising the connection would only confuse.
    if state.notice != Some(Notice::Desync) {
        draw_link(state, lang, ui);
    }
    ui.add_space(12.0);
    room_buttons(state, lang, ui, actions);
}

fn draw_link(state: &OverlayState, lang: Language, ui: &mut egui::Ui) {
    let link = Link::judge(state);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        signal_bars(ui, link, 22.0);
        ui.heading(link.title(lang));
    });
    hint(ui, link.advice(state, lang));
    ui.add_space(6.0);
    let telemetry = &state.telemetry;
    let delay_ms = u32::from(state.input_delay) * 1000 / 60;
    let frames = state.input_delay;
    let pauses = state.pauses_per_minute;
    let rows = match lang {
        Language::Vietnamese => [
            ("Ping", format!("{} ms", telemetry.rtt_ms), "thời gian tới máy bên kia rồi quay về"),
            ("Phím trễ", format!("{delay_ms} ms ({frames} khung hình)"), "từ lúc bấm tới lúc nhân vật cử động"),
            ("Khựng", format!("{pauses} lần"), "trong một phút vừa qua"),
            ("Đường nối", path_name(telemetry.path_kind, lang).to_owned(), path_meaning(telemetry.path_kind, lang)),
        ],
        Language::English => [
            ("Ping", format!("{} ms", telemetry.rtt_ms), "time to the other computer and back"),
            ("Key delay", format!("{delay_ms} ms ({frames} frames)"), "from your key press to the move"),
            ("Pauses", format!("{pauses}"), "in the last minute"),
            ("Route", path_name(telemetry.path_kind, lang).to_owned(), path_meaning(telemetry.path_kind, lang)),
        ],
    };
    egui::Grid::new("link").num_columns(3).spacing(Vec2::new(22.0, 8.0)).show(ui, |ui| {
        for (name, value, meaning) in rows {
            ui.label(name);
            ui.label(RichText::new(value).strong());
            ui.label(RichText::new(meaning).color(MUTED));
            ui.end_row();
        }
    });
}

fn room_buttons(
    state: &mut OverlayState,
    lang: Language,
    ui: &mut egui::Ui,
    actions: &mut Vec<OverlayAction>,
) {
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
    if state.notice == Some(Notice::Desync) {
        return;
    }
    ui.add_space(4.0);
    hint(ui, tr(
        lang,
        "Trận đấu không dừng khi bảng này mở. Đấu lại đưa cả hai về màn chọn nhân vật, vẫn trong phòng này.",
        "The match does not stop while this is open. Rematch takes both of you to character select in the same room.",
    ));
}

fn draw_guide(state: &mut OverlayState, lang: Language, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        for (page, vi, en) in [
            (GuidePage::FirstMatch, "Trận đầu tiên", "First match"),
            (GuidePage::HowItWorks, "Cách hoạt động", "How it works"),
            (GuidePage::DirectTailscale, "Nối thẳng / Tailscale", "Direct / Tailscale"),
            (GuidePage::Trouble, "Gặp trục trặc", "Troubleshooting"),
        ] {
            if choice(ui, state.guide == page, tr(lang, vi, en)) {
                state.guide = page;
            }
        }
    });
    ui.add_space(4.0);
    let height = ui.available_height();
    egui::ScrollArea::vertical().max_height(height).auto_shrink(false).show(ui, |ui| match state.guide {
        GuidePage::FirstMatch => {
            let (host, guest) = match lang {
                Language::Vietnamese => (
                    ["Bấm F1, chọn Tạo phòng.", "Bấm Sao chép lời mời.", "Dán vào Zalo, Messenger hoặc Discord cho bạn bè.", "Chờ. Trận tự bắt đầu khi họ vào."],
                    ["Mở ứng dụng và chọn file game.swf.", "Sao chép cả tin nhắn mời.", "Bấm F1, chọn Dán lời mời và vào phòng.", "Chờ vài giây tới màn chọn nhân vật."],
                ),
                Language::English => (
                    ["Press F1 and choose Create room.", "Press Copy invitation.", "Paste it into a chat with your friend.", "Wait. The match starts once they join."],
                    ["Open the app and choose game.swf.", "Copy the whole invitation message.", "Press F1, choose Paste invitation and join.", "Wait a few seconds for character select."],
                ),
            };
            two_columns(ui, |columns| {
                numbered(&mut columns[0], tr(lang, "Người mời (P1)", "Inviting (P1)"), &host);
                numbered(&mut columns[1], tr(lang, "Người được mời (P2)", "Invited (P2)"), &guest);
            });
            ui.add_space(8.0);
            note(ui, ACCENT, tr(
                lang,
                "Cả hai cần cùng phiên bản ứng dụng và cùng file game.swf. Vào trận, cả hai đều dùng phím ở mục Phím bấm.",
                "Both of you need the same app version and the same game.swf. In the match you both use the keys listed under Controls.",
            ));
            ui.add_space(4.0);
            if state.phase == OverlayPhase::Offline
                && ui.button(tr(lang, "Chỉ cho tôi từng nút", "Show me each button")).clicked()
            {
                state.tour = Some(0);
                state.notice = None;
            }
        }
        GuidePage::HowItWorks => {
            draw_exchange(ui, lang);
            for (title, body) in how_it_works(lang) {
                question(ui, title, body);
            }
        }
        GuidePage::DirectTailscale => {
            let steps = match lang {
                Language::Vietnamese => [
                    "Cài Tailscale miễn phí trên cả 2 máy (Windows/Linux) và đăng nhập bằng tài khoản riêng.",
                    "Một người mở login.tailscale.com/admin/machines → bấm \"...\" cạnh máy mình → Share → gửi link mời để bạn bè bấm Accept.",
                    "Người tạo phòng vào Cài đặt → tích \"Chỉ nối thẳng — LAN / Tailscale\" → tạo phòng và gửi lời mời. Người vào chỉ cần dán lời mời (tự nhận diện nối thẳng).",
                    "Vào trận bấm F2 xem hiện (Thẳng) và ping 10–30 ms. Nếu mạng rất ổn định, có thể tắt \"Tự chỉnh theo mạng\" và kéo trễ phím xuống 2 khung hình.",
                ],
                Language::English => [
                    "Install free Tailscale on both computers (Windows/Linux) and sign in with your own accounts.",
                    "One player opens login.tailscale.com/admin/machines → \"...\" next to their machine → Share → sends the link for the friend to click Accept.",
                    "The host opens Settings → checks \"Direct only — LAN / Tailscale\" → creates a room and sends the invite. The guest just pastes it (direct mode is auto-detected).",
                    "Press F2 in match to confirm (Direct) and 10–30 ms ping. On a rock-solid link you can disable auto delay and set input delay to 2 frames.",
                ],
            };
            numbered(
                ui,
                tr(lang, "Đánh trực tiếp qua Tailscale (ping thấp nhất)", "Direct play over Tailscale (lowest ping)"),
                &steps,
            );
            ui.add_space(6.0);
            note(
                ui,
                ACCENT,
                tr(
                    lang,
                    "Nếu 2 máy đang cùng Wi-Fi hoặc dây mạng LAN trong một nhà thì không cần cài Tailscale — chỉ cần bật \"Chỉ nối thẳng — LAN / Tailscale\".",
                    "If both computers share the same Wi-Fi or home router, you do not need Tailscale — just enable \"Direct only — LAN / Tailscale\".",
                ),
            );
            question(
                ui,
                tr(lang, "Khi nào dùng chế độ thường vs Chỉ nối thẳng?", "When to use normal mode vs Direct-only?"),
                tr(
                    lang,
                    "Chế độ thường tự đục lỗ NAT qua mạng Internet (relay chỉ để mai mối). Chỉ bật \"Chỉ nối thẳng\" khi chơi cùng LAN hoặc đã nối Tailscale/ZeroTier.",
                    "Normal mode automatically hole-punches over the Internet (relays only introduce peers). Turn on Direct-only when using LAN or Tailscale/ZeroTier.",
                ),
            );
        }
        GuidePage::Trouble => {
            for (title, body) in troubleshooting(lang) {
                question(ui, title, body);
            }
        }
    });
}

fn numbered(ui: &mut egui::Ui, title: &str, steps: &[&str]) {
    ui.label(RichText::new(title).strong().color(ACCENT));
    for (i, step) in steps.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(format!("{}.", i + 1)).color(MUTED));
            ui.add(egui::Label::new(*step).wrap());
        });
    }
}

fn question(ui: &mut egui::Ui, title: &str, body: &str) {
    ui.add_space(6.0);
    ui.spacing_mut().item_spacing.y = 3.0;
    let part = ui.scope(|ui| {
        ui.label(RichText::new(title).strong());
        hint(ui, body);
    });
    // Lets arrow keys and gamepads step through the text, which scrolls along.
    let id = ui.scope_id().with(title);
    let part = ui.interact(part.response.rect, id, egui::Sense::focusable_noninteractive());
    if part.gained_focus() {
        part.scroll_to_me(None);
    }
}

const fn how_it_works(lang: Language) -> [(&'static str, &'static str); 5] {
    match lang {
        Language::Vietnamese => [
            ("Hai máy cùng chạy một trận", "Mỗi máy tự chạy game và tự vẽ hình. Qua mạng chỉ có phím bấm, nên hình luôn nét và rất ít tốn mạng."),
            ("Vì sao phím hơi trễ", "Phím của bạn cần thời gian để tới máy kia. Ứng dụng chờ khoảng 50 đến 100 ms rồi cho cả hai máy cử động cùng lúc. Mạng giật thì chờ lâu hơn, êm lại thì tự giảm."),
            ("Vì sao có lúc khựng", "Nếu phím của bên kia tới quá muộn, game dừng một chút để đợi thay vì đoán bừa. Nhờ vậy hai người luôn thấy cùng một trận."),
            ("Làm sao biết hai bên giống nhau", "Mỗi giây hai máy so trạng thái trận đấu. Nếu khác, trận dừng và ứng dụng báo cho cả hai."),
            ("Riêng tư", "Hai máy ưu tiên nối thẳng với nhau, nên bạn bè có thể biết địa chỉ IP của bạn. Không nối thẳng được thì đi qua máy trung chuyển; dữ liệu vẫn được mã hoá. File game không bao giờ được gửi đi."),
        ],
        Language::English => [
            ("Both computers run the same match", "Each one runs the game and draws its own picture. Only key presses travel over the network, so the image stays sharp and little data is used."),
            ("Why keys feel slightly late", "Your key press needs time to reach the other computer. The app waits about 50 to 100 ms so both sides move together. It waits longer on a shaky connection and shortens again when it is calm."),
            ("Why it sometimes pauses", "If the other side's keys arrive too late, the game waits a moment instead of guessing. That way you both always see the same match."),
            ("How it knows both sides agree", "Once a second the two computers compare the state of the match. If it differs, the match stops and both of you are told."),
            ("Privacy", "The computers connect directly when they can, so your friend may learn your IP address. Otherwise a relay passes the data on, still encrypted. The game file is never sent."),
        ],
    }
}

const fn troubleshooting(lang: Language) -> [(&'static str, &'static str); 5] {
    match lang {
        Language::Vietnamese => [
            ("Không kết nối được", "Kiểm tra phòng còn mở không. Tắt VPN ở cả hai máy. Cho phép ứng dụng trong tường lửa. Vẫn không được thì để người kia tạo phòng."),
            ("Báo khác file game hoặc khác phiên bản", "So dòng Ứng dụng và file game ở mục Chơi mạng trên hai máy. Dùng đúng cùng một file game.swf và cùng bản ứng dụng."),
            ("Hay bị khựng", "Cắm dây mạng hoặc ngồi gần Wi-Fi hơn. Tắt tải xuống và xem phim trên cùng mạng. Bấm F2 để xem do mạng hay do máy nào chậm."),
            ("Báo máy chậm", "Vào Cài đặt, giảm Độ nét và Khử răng cưa. Đóng game và trình duyệt đang chạy nền."),
            ("Báo hai máy bị lệch", "Bấm Đấu lại để chơi tiếp. Ứng dụng có lưu bản ghi trận để tìm lỗi; hãy gửi kèm khi báo lỗi."),
        ],
        Language::English => [
            ("Cannot connect", "Check that the room is still open. Turn off VPNs on both computers. Allow the app in the firewall. If it still fails, let the other player create the room."),
            ("Different game file or version", "Compare the App and game file line under Online on both computers. Use the same game.swf and the same app version."),
            ("Frequent pauses", "Use a network cable or move closer to the Wi-Fi. Stop downloads and streaming on the same network. F2 shows whether the connection or one of the computers is to blame."),
            ("A computer is slow", "Lower Sharpness and Smoothing in Settings. Close games and browsers running in the background."),
            ("The two games went out of sync", "Choose Rematch to go on. The app saved a recording of the match for finding the bug; attach it to a report."),
        ],
    }
}

/// Two computers exchanging key presses, moving at the pace of the clock.
fn draw_exchange(ui: &mut egui::Ui, lang: Language) {
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 116.0), egui::Sense::hover());
    let painter = ui.painter();
    let size = Vec2::new(178.0, 96.0);
    let left = Rect::from_min_size(rect.left_top() + Vec2::new(4.0, 10.0), size);
    let right = Rect::from_min_size(Pos2::new(rect.right() - size.x - 4.0, left.top()), size);
    for (screen, name) in [
        (left, tr(lang, "Máy bạn", "Your computer")),
        (right, tr(lang, "Máy bạn bè", "Friend's computer")),
    ] {
        painter.rect(screen, CornerRadius::same(6), FIELD, Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        let text = |dy: f32, text: &str, size: f32, color| {
            painter.text(
                screen.center_top() + Vec2::new(0.0, dy),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(size),
                color,
            );
        };
        text(24.0, name, 15.0, TEXT);
        text(50.0, tr(lang, "chạy game.swf của mình", "runs its own game.swf"), 13.0, MUTED);
        text(70.0, tr(lang, "tự vẽ hình", "draws its own picture"), 13.0, MUTED);
    }
    let lane = left.right() + 14.0..=right.left() - 14.0;
    let time = ui.input(|input| input.time) as f32;
    for (y, forward, keys) in [(left.top() + 34.0, true, ["J", "D", "K"]), (left.top() + 64.0, false, ["A", "U", "L"])] {
        painter.hline(lane.clone(), y, Stroke::new(1.0, LINE));
        for (i, key) in keys.into_iter().enumerate() {
            let mut t = (time * 0.35 + i as f32 / 3.0).fract();
            if !forward {
                t = 1.0 - t;
            }
            let at = Pos2::new(egui::lerp(lane.clone(), t), y);
            painter.rect_filled(Rect::from_center_size(at, Vec2::splat(20.0)), CornerRadius::same(4), ACCENT);
            painter.text(at, Align2::CENTER_CENTER, key, FontId::proportional(13.0), ON_ACCENT);
        }
    }
    painter.text(
        Pos2::new(rect.center().x, left.bottom() - 8.0),
        Align2::CENTER_CENTER,
        tr(lang, "chỉ gửi phím bấm", "only key presses"),
        FontId::proportional(13.0),
        MUTED,
    );
    ui.ctx().request_repaint();
}

/// Dims everything except the current stop and points an arrow at it.
fn draw_tour(
    state: &mut OverlayState,
    lang: Language,
    stops: &HashMap<TourStop, Rect>,
    ctx: &egui::Context,
    actions: &mut Vec<OverlayAction>,
) {
    let index = state.tour.unwrap_or(0);
    let Some(target) = TourStop::ALL.get(index).and_then(|stop| stops.get(stop)) else {
        return;
    };
    let hole = target.expand(7.0);
    let screen = ctx.content_rect();
    // Takes the clicks, so the buttons underneath wait until the tour is over.
    egui::Area::new(egui::Id::unique("bvn-tour-shade"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.allocate_rect(screen, egui::Sense::click_and_drag());
            let shade = Color32::from_black_alpha(170);
            let painter = ui.painter();
            for part in [
                Rect::from_min_max(screen.min, Pos2::new(screen.right(), hole.top())),
                Rect::from_min_max(Pos2::new(screen.left(), hole.bottom()), screen.max),
                Rect::from_min_max(Pos2::new(screen.left(), hole.top()), hole.left_bottom()),
                Rect::from_min_max(hole.right_top(), Pos2::new(screen.right(), hole.bottom())),
            ] {
                painter.rect_filled(part, CornerRadius::ZERO, shade);
            }
            painter.rect_stroke(hole, CornerRadius::same(8), Stroke::new(2.0, ACCENT), egui::StrokeKind::Outside);
        });

    const WIDTH: f32 = 330.0;
    const HEIGHT: f32 = 150.0;
    let below = hole.bottom() + HEIGHT + 60.0 < screen.bottom();
    let nudge = (ctx.input(|input| input.time) as f32 * 4.0).sin() * 4.0;
    let (tip, away) = if below { (hole.center_bottom(), 1.0) } else { (hole.center_top(), -1.0) };
    let tip = tip + Vec2::new(0.0, away * (8.0 + nudge));
    let x = (tip.x - WIDTH / 2.0).clamp(screen.left() + 48.0, screen.right() - WIDTH - 48.0);
    let anchor = Pos2::new(x, hole.center().y + away * (hole.height() / 2.0 + 44.0));
    let last = index + 1 == TourStop::ALL.len();
    egui::Area::new(egui::Id::unique("bvn-tour-text"))
        .order(egui::Order::Tooltip)
        .pivot(if below { Align2::LEFT_TOP } else { Align2::LEFT_BOTTOM })
        .fixed_pos(anchor)
        .show(ctx, |ui| {
            let painter = ui.ctx().layer_painter(ui.layer_id());
            let base = tip + Vec2::new(0.0, away * 16.0);
            painter.line_segment([base, base + Vec2::new(0.0, away * 16.0)], Stroke::new(6.0, ACCENT));
            painter.add(egui::Shape::convex_polygon(
                vec![tip, base + Vec2::new(-12.0, 0.0), base + Vec2::new(12.0, 0.0)],
                ACCENT,
                Stroke::NONE,
            ));
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, ACCENT))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(WIDTH - 28.0);
                    ui.add(egui::Label::new(TourStop::ALL[index].text(lang)).wrap());
                    ui.add_space(4.0);
                    let mut done = false;
                    ui.horizontal(|ui| {
                        let next = if last { tr(lang, "Xong", "Done") } else { tr(lang, "Tiếp", "Next") };
                        let next = ui.add(
                            egui::Button::new(RichText::new(next).color(ON_ACCENT).strong())
                                .fill(ACCENT)
                                .stroke(Stroke::NONE),
                        );
                        let skip = (!last).then(|| ui.button(tr(lang, "Bỏ qua", "Skip")));
                        let skip_focused = skip.as_ref().is_some_and(|skip| skip.has_focus());
                        // Arrow keys must not wander off to the covered buttons.
                        if !next.has_focus() && !skip_focused {
                            next.request_focus();
                        }
                        if next.clicked() {
                            done = last;
                            state.tour = Some(index + 1);
                        }
                        done |= skip.is_some_and(|skip| skip.clicked());
                        ui.label(
                            RichText::new(format!("{}/{}", index + 1, TourStop::ALL.len())).color(MUTED),
                        );
                    });
                    if done {
                        state.tour = None;
                        actions.push(OverlayAction::FinishTour);
                    }
                });
        });
    ctx.request_repaint();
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

fn draw_settings(
    state: &mut OverlayState,
    config: &AppConfig,
    ui: &mut egui::Ui,
    actions: &mut Vec<OverlayAction>,
) {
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

        ui.label(tr(lang, "Kết nối mạng", "Network mode"));
        ui.vertical(|ui| {
            let mut direct_only = config.direct_only;
            if ui
                .checkbox(
                    &mut direct_only,
                    tr(
                        lang,
                        "Chỉ nối thẳng — LAN / Tailscale",
                        "Direct only — LAN / Tailscale",
                    ),
                )
                .changed()
            {
                actions.push(OverlayAction::SetDirectOnly(direct_only));
            }
            hint(
                ui,
                tr(
                    lang,
                    "Bỏ qua máy trung chuyển quốc tế. Cần cùng mạng LAN, Tailscale/ZeroTier hoặc đã mở cổng.",
                    "Skips foreign relays. Requires LAN, Tailscale/ZeroTier, or an open port.",
                ),
            );
        });
        ui.end_row();

        ui.label(tr(lang, "Máy trung chuyển riêng", "Custom relay"));
        let relay_field = egui::TextEdit::singleline(&mut state.custom_relay_input)
            .event_filter(ARROWS_LEAVE)
            .hint_text(tr(
                lang,
                "https://... (để trống = tự động)",
                "https://... (empty = auto)",
            ))
            .desired_width(300.0)
            .margin(Margin::symmetric(10, 6));
        if ui.add_enabled(!config.direct_only, relay_field).changed() {
            let trimmed = state.custom_relay_input.trim();
            let value = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            actions.push(OverlayAction::SetCustomRelay(value));
        }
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

/// How the connection feels to a player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Measuring,
    Good,
    Fair,
    Poor,
}

impl Link {
    fn judge(state: &OverlayState) -> Self {
        let telemetry = &state.telemetry;
        let (ping, pauses) = (telemetry.rtt_ms, state.pauses_per_minute);
        if telemetry.path_kind == PathKind::Unknown {
            Self::Measuring
        } else if ping > 120 || telemetry.loss_permille >= 50 || pauses > 10 {
            Self::Poor
        } else if ping > 70 || telemetry.loss_permille >= 20 || pauses > 2 {
            Self::Fair
        } else {
            Self::Good
        }
    }

    const fn color(self) -> Color32 {
        match self {
            Self::Measuring => MUTED,
            Self::Good => GOOD,
            Self::Fair => WARN,
            Self::Poor => BAD,
        }
    }

    const fn bars(self) -> usize {
        match self {
            Self::Measuring => 0,
            Self::Poor => 1,
            Self::Fair => 2,
            Self::Good => 3,
        }
    }

    const fn title(self, lang: Language) -> &'static str {
        match self {
            Self::Measuring => tr(lang, "Đang đo mạng", "Measuring the connection"),
            Self::Good => tr(lang, "Kết nối tốt", "Good connection"),
            Self::Fair => tr(lang, "Kết nối tạm được", "Fair connection"),
            Self::Poor => tr(lang, "Kết nối kém", "Poor connection"),
        }
    }

    fn advice(self, state: &OverlayState, lang: Language) -> &'static str {
        if state.telemetry.path_kind == PathKind::Relayed && self != Self::Good {
            return tr(
                lang,
                "Hai máy chưa nối thẳng được nên phải đi vòng. Tắt VPN/WARP ở cả hai máy rồi vào lại, hoặc dùng Tailscale + Chỉ nối thẳng (xem Hướng dẫn → Nối thẳng / Tailscale).",
                "The computers could not connect directly, so the data takes a detour. Turn off VPN/WARP on both sides and rejoin, or use Tailscale + Direct-only (see Guide → Direct / Tailscale).",
            );
        }
        if state.pauses_per_minute > 2 {
            return match state.pause_cause {
                Some(StallCause::ThisComputer) => tr(
                    lang,
                    "Máy của bạn đang chạy chậm. Vào Cài đặt giảm Độ nét, hoặc đóng bớt chương trình khác.",
                    "Your computer is running slowly. Lower Sharpness in Settings or close other programs.",
                ),
                Some(StallCause::PeerComputer) => tr(
                    lang,
                    "Máy của bạn bè đang chạy chậm. Nhắn họ giảm Độ nét trong Cài đặt hoặc đóng bớt chương trình.",
                    "Your friend's computer is running slowly. Ask them to lower Sharpness or close other programs.",
                ),
                _ => tr(
                    lang,
                    "Mạng đang giật. Dùng dây mạng, ngồi gần Wi-Fi hơn hoặc dừng tải xuống sẽ đỡ nhiều.",
                    "The connection is unstable. A cable, a spot closer to the Wi-Fi or stopping downloads helps a lot.",
                ),
            };
        }
        match self {
            Self::Measuring => tr(lang, "Vài giây nữa sẽ có kết quả.", "Results will appear in a few seconds."),
            Self::Good => tr(lang, "Hai máy đang chạy đều với nhau.", "Both computers are running smoothly together."),
            Self::Fair => tr(lang, "Vẫn chơi được, phím sẽ hơi nặng tay.", "Playable, but the controls feel a little heavy."),
            Self::Poor => tr(
                lang,
                "Hai máy ở xa nhau hoặc mạng đang yếu, nên combo sẽ khó canh.",
                "The computers are far apart or the network is weak, so combos are hard to time.",
            ),
        }
    }
}

const fn path_name(path: PathKind, lang: Language) -> &'static str {
    match path {
        PathKind::Direct => tr(lang, "Nối thẳng", "Direct"),
        PathKind::Relayed => tr(lang, "Qua trung chuyển", "Relayed"),
        PathKind::Unknown => tr(lang, "Đang dò", "Searching"),
    }
}

const fn path_meaning(path: PathKind, lang: Language) -> &'static str {
    match path {
        PathKind::Direct => tr(lang, "hai máy nói chuyện trực tiếp", "the two computers talk directly"),
        PathKind::Relayed => tr(lang, "đi vòng nên ping cao hơn", "a detour, so the ping is higher"),
        PathKind::Unknown => tr(lang, "đang tìm đường ngắn nhất", "looking for the shortest route"),
    }
}

fn signal_bars(ui: &mut egui::Ui, link: Link, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(height * 1.1, height), egui::Sense::hover());
    let bar = height * 0.28;
    for i in 0..3 {
        let top = rect.bottom() - height * (0.4 + 0.3 * i as f32);
        let left = rect.left() + i as f32 * (bar + height * 0.12);
        let shape = Rect::from_min_max(Pos2::new(left, top), Pos2::new(left + bar, rect.bottom()));
        let color = if i < link.bars() { link.color() } else { LINE };
        ui.painter().rect_filled(shape, CornerRadius::same(1), color);
    }
}

/// Small line between the two energy bars, the only free spot in the game's own HUD.
fn draw_hud(state: &OverlayState, lang: Language, ctx: &egui::Context) {
    let link = Link::judge(state);
    let delay_ms = u32::from(state.input_delay) * 1000 / 60;
    let ping = state.telemetry.rtt_ms;
    let mut text = if link == Link::Measuring {
        link.title(lang).to_owned()
    } else {
        let route = match state.telemetry.path_kind {
            PathKind::Direct => tr(lang, "Thẳng", "Direct"),
            PathKind::Relayed => tr(lang, "Trung chuyển", "Relay"),
            PathKind::Unknown => "",
        };
        match lang {
            Language::Vietnamese => format!("Ping {ping} ms ({route}), phím trễ {delay_ms} ms"),
            Language::English => format!("Ping {ping} ms ({route}), key delay {delay_ms} ms"),
        }
    };
    if state.pauses_per_minute > 2 {
        text += match state.pause_cause {
            Some(StallCause::ThisComputer) => tr(lang, ", máy bạn chậm", ", your computer is slow"),
            Some(StallCause::PeerComputer) => tr(lang, ", máy bên kia chậm", ", their computer is slow"),
            _ => tr(lang, ", mạng giật", ", unstable connection"),
        };
    }
    egui::Area::new(egui::Id::unique("bvn-hud"))
        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -6.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(PANEL.gamma_multiply(0.8))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        signal_bars(ui, link, 12.0);
                        ui.label(RichText::new(text).small().color(link.color()));
                    });
                });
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
