use bvn_protocol::BvnInputMask;
use gilrs::{Axis, Button, Gilrs};

const STICK_THRESHOLD: f32 = 0.5;

/// Buttons laid out like the keyboard: attack and jump under the thumb, dash and assist above.
const BUTTONS: [(Button, BvnInputMask); 12] = [
    (Button::DPadUp, BvnInputMask::UP),
    (Button::DPadDown, BvnInputMask::DOWN),
    (Button::DPadLeft, BvnInputMask::LEFT),
    (Button::DPadRight, BvnInputMask::RIGHT),
    (Button::West, BvnInputMask::ATTACK),
    (Button::South, BvnInputMask::JUMP),
    (Button::East, BvnInputMask::DASH),
    (Button::North, BvnInputMask::SKILL),
    (Button::RightTrigger, BvnInputMask::ULTIMATE),
    (Button::LeftTrigger, BvnInputMask::ASSIST),
    (Button::Start, BvnInputMask::START),
    (Button::Select, BvnInputMask::BACK),
];

pub struct Gamepads(Option<Gilrs>);

impl Gamepads {
    pub fn new() -> Self {
        Self(Gilrs::new().inspect_err(|err| tracing::warn!("gamepads disabled: {err}")).ok())
    }

    /// Current input of the first and second connected pad.
    pub fn poll(&mut self) -> [BvnInputMask; 2] {
        let mut masks = [BvnInputMask::empty(); 2];
        let Some(gilrs) = &mut self.0 else {
            return masks;
        };
        while gilrs.next_event().is_some() {}
        for (mask, (_, pad)) in masks.iter_mut().zip(gilrs.gamepads()) {
            for (button, bit) in BUTTONS {
                if pad.is_pressed(button) {
                    mask.set(bit, true);
                }
            }
            let (x, y) = (pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY));
            for (active, bit) in [
                (x < -STICK_THRESHOLD, BvnInputMask::LEFT),
                (x > STICK_THRESHOLD, BvnInputMask::RIGHT),
                (y > STICK_THRESHOLD, BvnInputMask::UP),
                (y < -STICK_THRESHOLD, BvnInputMask::DOWN),
            ] {
                if active {
                    mask.set(bit, true);
                }
            }
        }
        masks
    }
}

impl Default for Gamepads {
    fn default() -> Self {
        Self::new()
    }
}
