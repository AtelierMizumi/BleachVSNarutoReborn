use std::collections::HashSet;

use bvn_protocol::BvnInputMask;
use serde::{Deserialize, Serialize};

/// Cross-platform logical key representation used for BVN keybindings and
/// translating local inputs to Ruffle key events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LogicalKey {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    Up,
    Down,
    Left,
    Right,
    Enter,
    Space,
    Escape,
    Backspace,
    Tab,
    ShiftLeft,
    ShiftRight,
    ControlLeft,
}

impl LogicalKey {
    /// Human-readable key cap label for UI overlays and guides.
    pub const fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::F => "F",
            Self::G => "G",
            Self::H => "H",
            Self::I => "I",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::N => "N",
            Self::O => "O",
            Self::P => "P",
            Self::Q => "Q",
            Self::R => "R",
            Self::S => "S",
            Self::T => "T",
            Self::U => "U",
            Self::V => "V",
            Self::W => "W",
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Digit0 => "0",
            Self::Digit1 => "1",
            Self::Digit2 => "2",
            Self::Digit3 => "3",
            Self::Digit4 => "4",
            Self::Digit5 => "5",
            Self::Digit6 => "6",
            Self::Digit7 => "7",
            Self::Digit8 => "8",
            Self::Digit9 => "9",
            Self::Numpad0 => "Num 0",
            Self::Numpad1 => "Num 1",
            Self::Numpad2 => "Num 2",
            Self::Numpad3 => "Num 3",
            Self::Numpad4 => "Num 4",
            Self::Numpad5 => "Num 5",
            Self::Numpad6 => "Num 6",
            Self::Numpad7 => "Num 7",
            Self::Numpad8 => "Num 8",
            Self::Numpad9 => "Num 9",
            Self::Up => "↑",
            Self::Down => "↓",
            Self::Left => "←",
            Self::Right => "→",
            Self::Enter => "Enter",
            Self::Space => "Space",
            Self::Escape => "Esc",
            Self::Backspace => "Backspace",
            Self::Tab => "Tab",
            Self::ShiftLeft => "L-Shift",
            Self::ShiftRight => "R-Shift",
            Self::ControlLeft => "Ctrl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Up,
    Down,
    Left,
    Right,
    Attack,
    Jump,
    Dash,
    Skill,
    Ultimate,
    Assist,
    Start,
    Back,
}

impl KeyAction {
    pub const ALL: [Self; 12] = [
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::Attack,
        Self::Jump,
        Self::Dash,
        Self::Skill,
        Self::Ultimate,
        Self::Assist,
        Self::Start,
        Self::Back,
    ];

    pub const fn to_mask(self) -> BvnInputMask {
        match self {
            Self::Up => BvnInputMask::UP,
            Self::Down => BvnInputMask::DOWN,
            Self::Left => BvnInputMask::LEFT,
            Self::Right => BvnInputMask::RIGHT,
            Self::Attack => BvnInputMask::ATTACK,
            Self::Jump => BvnInputMask::JUMP,
            Self::Dash => BvnInputMask::DASH,
            Self::Skill => BvnInputMask::SKILL,
            Self::Ultimate => BvnInputMask::ULTIMATE,
            Self::Assist => BvnInputMask::ASSIST,
            Self::Start => BvnInputMask::START,
            Self::Back => BvnInputMask::BACK,
        }
    }

    /// Concise UI label showing what the button does in BVN 3.3.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Up => "Move Up",
            Self::Down => "Move Down",
            Self::Left => "Move Left",
            Self::Right => "Move Right",
            Self::Attack => "Attack (J)",
            Self::Jump => "Jump (K)",
            Self::Dash => "Dash (L)",
            Self::Skill => "Skill (U)",
            Self::Ultimate => "Ultimate (I)",
            Self::Assist => "Assist (O)",
            Self::Start => "Start",
            Self::Back => "Back",
        }
    }
}

/// Complete 12-action key mapping for either Player 1 or Player 2 inside BVN 3.3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBindingSet {
    pub up: LogicalKey,
    pub down: LogicalKey,
    pub left: LogicalKey,
    pub right: LogicalKey,
    pub attack: LogicalKey,
    pub jump: LogicalKey,
    pub dash: LogicalKey,
    pub skill: LogicalKey,
    pub ultimate: LogicalKey,
    pub assist: LogicalKey,
    pub start: LogicalKey,
    pub back: LogicalKey,
}

impl KeyBindingSet {
    /// Standard BVN 3.3 Player 1 keyboard layout (`WASD + JKL UIO`).
    pub const fn default_p1() -> Self {
        Self {
            up: LogicalKey::W,
            down: LogicalKey::S,
            left: LogicalKey::A,
            right: LogicalKey::D,
            attack: LogicalKey::J,
            jump: LogicalKey::K,
            dash: LogicalKey::L,
            skill: LogicalKey::U,
            ultimate: LogicalKey::I,
            assist: LogicalKey::O,
            start: LogicalKey::Enter,
            back: LogicalKey::Escape,
        }
    }

    /// Standard BVN 3.3 Player 2 keyboard layout (`Arrows + Numpad 1..6`).
    pub const fn default_p2() -> Self {
        Self {
            up: LogicalKey::Up,
            down: LogicalKey::Down,
            left: LogicalKey::Left,
            right: LogicalKey::Right,
            attack: LogicalKey::Numpad1,
            jump: LogicalKey::Numpad2,
            dash: LogicalKey::Numpad3,
            skill: LogicalKey::Numpad4,
            ultimate: LogicalKey::Numpad5,
            assist: LogicalKey::Numpad6,
            start: LogicalKey::Numpad0,
            back: LogicalKey::Backspace,
        }
    }

    pub const fn key_for(&self, action: KeyAction) -> LogicalKey {
        match action {
            KeyAction::Up => self.up,
            KeyAction::Down => self.down,
            KeyAction::Left => self.left,
            KeyAction::Right => self.right,
            KeyAction::Attack => self.attack,
            KeyAction::Jump => self.jump,
            KeyAction::Dash => self.dash,
            KeyAction::Skill => self.skill,
            KeyAction::Ultimate => self.ultimate,
            KeyAction::Assist => self.assist,
            KeyAction::Start => self.start,
            KeyAction::Back => self.back,
        }
    }

    pub fn set_key_for(&mut self, action: KeyAction, key: LogicalKey) {
        match action {
            KeyAction::Up => self.up = key,
            KeyAction::Down => self.down = key,
            KeyAction::Left => self.left = key,
            KeyAction::Right => self.right = key,
            KeyAction::Attack => self.attack = key,
            KeyAction::Jump => self.jump = key,
            KeyAction::Dash => self.dash = key,
            KeyAction::Skill => self.skill = key,
            KeyAction::Ultimate => self.ultimate = key,
            KeyAction::Assist => self.assist = key,
            KeyAction::Start => self.start = key,
            KeyAction::Back => self.back = key,
        }
    }

    /// Returns any `LogicalKey` assigned to more than one action (preserving order of first duplicate).
    pub fn duplicate_keys(&self) -> Vec<LogicalKey> {
        let mut seen = HashSet::new();
        let mut dups = Vec::new();
        for action in KeyAction::ALL {
            let key = self.key_for(action);
            if !seen.insert(key) && !dups.contains(&key) {
                dups.push(key);
            }
        }
        dups
    }
}

/// Edge-triggered keyboard event emitted toward the Flash runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEventDiff {
    pub key: LogicalKey,
    pub pressed: bool,
}

/// Captures local key states into `BvnInputMask` and emits deduplicated
/// edge-triggered Flash key events for P1 and P2 slots.
#[derive(Debug)]
pub struct InputRemapper {
    p1_bindings: KeyBindingSet,
    p2_bindings: KeyBindingSet,
    prev_p1: BvnInputMask,
    prev_p2: BvnInputMask,
}

impl InputRemapper {
    pub fn new(p1_bindings: KeyBindingSet, p2_bindings: KeyBindingSet) -> Self {
        Self {
            p1_bindings,
            p2_bindings,
            prev_p1: BvnInputMask::empty(),
            prev_p2: BvnInputMask::empty(),
        }
    }

    pub fn update_bindings(&mut self, p1_bindings: KeyBindingSet, p2_bindings: KeyBindingSet) {
        self.p1_bindings = p1_bindings;
        self.p2_bindings = p2_bindings;
    }

    pub fn capture_local_mask(
        &self,
        held: &HashSet<LogicalKey>,
        local_bindings: &KeyBindingSet,
    ) -> BvnInputMask {
        let mut mask = BvnInputMask::empty();
        for action in KeyAction::ALL {
            if held.contains(&local_bindings.key_for(action)) {
                mask.set(action.to_mask(), true);
            }
        }
        mask
    }

    pub fn diff_events(&mut self, p1: BvnInputMask, p2: BvnInputMask) -> Vec<KeyEventDiff> {
        let mut out = Vec::new();
        let p1_bindings = self.p1_bindings.clone();
        let p2_bindings = self.p2_bindings.clone();

        Self::push_slot_diffs(self.prev_p1, p1, &p1_bindings, &mut out);
        Self::push_slot_diffs(self.prev_p2, p2, &p2_bindings, &mut out);

        self.prev_p1 = p1;
        self.prev_p2 = p2;
        out
    }

    pub fn release_all(&mut self) -> Vec<KeyEventDiff> {
        self.diff_events(BvnInputMask::empty(), BvnInputMask::empty())
    }

    fn push_slot_diffs(
        prev: BvnInputMask,
        curr: BvnInputMask,
        bindings: &KeyBindingSet,
        out: &mut Vec<KeyEventDiff>,
    ) {
        for action in KeyAction::ALL {
            let flag = action.to_mask();
            let was = prev.contains(flag);
            let now = curr.contains(flag);
            if was != now {
                out.push(KeyEventDiff {
                    key: bindings.key_for(action),
                    pressed: now,
                });
            }
        }
    }
}
