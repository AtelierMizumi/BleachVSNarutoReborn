use std::collections::HashSet;

use bvn_protocol::BvnInputMask;
use bvn_runtime::{InputRemapper, KeyBindingSet, LogicalKey};

/// Tracks held keys and turns them into per-player input masks.
#[derive(Debug)]
pub struct InputState {
    held: HashSet<LogicalKey>,
    p1_bindings: KeyBindingSet,
    p2_bindings: KeyBindingSet,
    remapper: InputRemapper,
}

impl InputState {
    pub fn new(p1_bindings: KeyBindingSet, p2_bindings: KeyBindingSet) -> Self {
        Self {
            held: HashSet::new(),
            remapper: InputRemapper::new(p1_bindings.clone(), p2_bindings.clone()),
            p1_bindings,
            p2_bindings,
        }
    }

    pub fn update_bindings(&mut self, p1_bindings: KeyBindingSet, p2_bindings: KeyBindingSet) {
        self.p1_bindings = p1_bindings.clone();
        self.p2_bindings = p2_bindings.clone();
        self.remapper.update_bindings(p1_bindings, p2_bindings);
    }

    pub fn handle_key_event(&mut self, key: LogicalKey, pressed: bool) {
        if pressed {
            self.held.insert(key);
        } else {
            self.held.remove(&key);
        }
    }

    pub fn held_keys(&self) -> &HashSet<LogicalKey> {
        &self.held
    }

    pub fn p1_mask(&self) -> BvnInputMask {
        self.remapper.capture_local_mask(&self.held, &self.p1_bindings)
    }

    pub fn p2_mask(&self) -> BvnInputMask {
        self.remapper.capture_local_mask(&self.held, &self.p2_bindings)
    }

    /// Forgets held keys, whose release events go to another window once focus is lost.
    pub fn release_all(&mut self) {
        self.held.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuEvent {
    Key(egui::Key),
    Close,
}

/// Turns gamepad buttons into key presses for the room menu, once per press.
#[derive(Debug, Default)]
pub struct MenuNavigator {
    held: BvnInputMask,
}

impl MenuNavigator {
    pub fn update(&mut self, pad: BvnInputMask) -> Vec<MenuEvent> {
        const MAP: [(BvnInputMask, MenuEvent); 6] = [
            (BvnInputMask::UP, MenuEvent::Key(egui::Key::ArrowUp)),
            (BvnInputMask::DOWN, MenuEvent::Key(egui::Key::ArrowDown)),
            (BvnInputMask::LEFT, MenuEvent::Key(egui::Key::ArrowLeft)),
            (BvnInputMask::RIGHT, MenuEvent::Key(egui::Key::ArrowRight)),
            (BvnInputMask::JUMP, MenuEvent::Key(egui::Key::Enter)),
            (BvnInputMask::DASH, MenuEvent::Close),
        ];
        let pressed = pad.bits() & !self.held.bits();
        self.held = pad;
        MAP.iter().filter(|(bit, _)| pressed & bit.bits() != 0).map(|(_, event)| *event).collect()
    }
}
