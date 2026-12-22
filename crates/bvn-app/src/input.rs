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
