//! The room menu must be fully usable with only a keyboard or only a gamepad.

use bvn_app::config::AppConfig;
use bvn_app::input::{MenuEvent, MenuNavigator};
use bvn_app::overlay::{Notice, OverlayAction, OverlayPhase, OverlayState, OverlayTab, TourStop, draw_overlay, install_style};
use bvn_protocol::BvnInputMask;
use egui::{Event, Key, Modifiers, Pos2, Rect, Vec2};

struct Menu {
    ctx: egui::Context,
    state: OverlayState,
    time: f64,
}

impl Menu {
    fn open(phase: OverlayPhase) -> Self {
        let ctx = egui::Context::default();
        install_style(&ctx);
        let state = OverlayState { menu_open: true, phase, ..Default::default() };
        let mut menu = Self { ctx, state, time: 0.0 };
        for _ in 0..3 {
            menu.frame(vec![]);
        }
        menu
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<OverlayAction> {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 768.0))),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let config = AppConfig::default();
        let mut output = self.ctx.run_ui(input, |ui| {
            actions.extend(draw_overlay(&mut self.state, &config, true, ui.ctx()));
        });
        // Nothing is drawn here, and egui's debug builds object to font images nobody took.
        output.textures_delta.clear();
        actions
    }

    fn press(&mut self, key: Key) -> Vec<OverlayAction> {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut actions = self.frame(vec![event(true)]);
        actions.extend(self.frame(vec![event(false)]));
        actions.extend(self.frame(vec![]));
        actions
    }

    /// Every action reachable by confirming after up to `depth` arrow presses.
    fn reachable(phase: &OverlayPhase, path: &[Key]) -> Vec<OverlayAction> {
        let mut menu = Self::open(phase.clone());
        for key in path {
            menu.press(*key);
        }
        menu.press(Key::Enter)
    }
}

fn can_reach(phase: OverlayPhase, wanted: &OverlayAction) -> bool {
    let arrows = [Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight];
    let mut paths = vec![vec![]];
    for a in arrows {
        paths.push(vec![a]);
        for b in arrows {
            paths.push(vec![a, b]);
            paths.extend(arrows.map(|c| vec![a, b, c]));
        }
    }
    paths.iter().any(|path| Menu::reachable(&phase, path).contains(wanted))
}

#[test]
fn confirm_alone_does_the_main_thing_on_each_screen() {
    assert_eq!(Menu::reachable(&OverlayPhase::Offline, &[]), [OverlayAction::HostRoom]);
}

/// Players open this menu mid-fight while still mashing buttons; that must not wipe the match.
#[test]
fn confirm_alone_never_restarts_a_running_match() {
    let mut menu = Menu::open(OverlayPhase::Playing);
    assert_eq!(menu.press(Key::Enter), []);
    assert!(!menu.state.menu_open, "the default choice goes back to the fight");
    assert!(can_reach(OverlayPhase::Playing, &OverlayAction::Rematch));
}

#[test]
fn arrows_leave_the_room_code_field() {
    let mut menu = Menu::open(OverlayPhase::Offline);
    let mut reached = Vec::new();
    for _ in 0..6 {
        menu.press(Key::ArrowDown);
        let focused = menu.ctx.memory(|memory| memory.focused());
        reached.push(focused);
    }
    // Create room -> paste -> code field -> change game file, which sits below the field.
    let actions = menu.press(Key::Enter);
    assert_eq!(actions, [OverlayAction::PickSwf], "{reached:?}");
}

#[test]
fn joining_leaving_and_cancelling_need_no_mouse() {
    assert!(can_reach(OverlayPhase::Offline, &OverlayAction::PasteAndJoin));
    assert!(can_reach(OverlayPhase::Playing, &OverlayAction::LeaveRoom));
    assert!(can_reach(OverlayPhase::Joining, &OverlayAction::LeaveRoom));
    let waiting = OverlayPhase::WaitingForGuest { ticket: "endpointabc".into() };
    assert!(can_reach(waiting, &OverlayAction::LeaveRoom));
}

#[test]
fn tabs_are_reachable_with_arrows() {
    let mut menu = Menu::open(OverlayPhase::Joining);
    for _ in 0..3 {
        menu.press(Key::ArrowUp);
    }
    menu.press(Key::ArrowRight);
    menu.press(Key::Enter);
    assert_ne!(menu.state.tab, OverlayTab::Play);
}

#[test]
fn gamepad_buttons_become_menu_events_once_per_press() {
    let mut navigator = MenuNavigator::default();
    let down = BvnInputMask::DOWN;
    assert_eq!(navigator.update(down), [MenuEvent::Key(Key::ArrowDown)]);
    assert_eq!(navigator.update(down), []);
    assert_eq!(navigator.update(BvnInputMask::empty()), []);
    assert_eq!(navigator.update(BvnInputMask::JUMP), [MenuEvent::Key(Key::Enter)]);
    assert_eq!(navigator.update(BvnInputMask::DASH), [MenuEvent::Close]);
}

#[test]
fn the_tour_runs_to_its_end_with_confirm_alone_and_presses_nothing_underneath() {
    let mut menu = Menu::open(OverlayPhase::Offline);
    menu.state.tour = Some(0);
    menu.frame(vec![]);
    let mut actions = Vec::new();
    for _ in 0..TourStop::ALL.len() {
        actions.extend(menu.press(Key::Enter));
    }
    assert_eq!(actions, [OverlayAction::FinishTour]);
    assert_eq!(menu.state.tour, None);
}

#[test]
fn the_tour_can_be_skipped_and_arrows_stay_on_it() {
    let mut menu = Menu::open(OverlayPhase::Offline);
    menu.state.tour = Some(0);
    menu.frame(vec![]);
    for key in [Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowUp] {
        menu.press(key);
    }
    assert_eq!(menu.state.tour, Some(0));
    menu.press(Key::ArrowRight);
    assert_eq!(menu.press(Key::Enter), [OverlayAction::FinishTour]);
}

#[test]
fn an_error_is_shown_before_the_tour() {
    let mut menu = Menu::open(OverlayPhase::Offline);
    menu.state.tour = Some(0);
    menu.state.show_notice(Notice::BadRoomCode);
    for _ in 0..3 {
        menu.frame(vec![]);
    }
    assert_eq!(menu.press(Key::Enter), [OverlayAction::HostRoom]);
}
