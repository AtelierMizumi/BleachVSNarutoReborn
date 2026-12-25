use std::collections::HashSet;

use bvn_protocol::BvnInputMask;
use bvn_runtime::input::{InputRemapper, KeyBindingSet, KeyEventDiff, LogicalKey};

#[test]
fn guest_wasd_maps_to_p2_flash_keys() {
    let p1 = KeyBindingSet::default_p1();
    let p2 = KeyBindingSet::default_p2();
    let mut remapper = InputRemapper::new(p1.clone(), p2.clone());

    let held: HashSet<LogicalKey> = [LogicalKey::W, LogicalKey::D, LogicalKey::J]
        .into_iter()
        .collect();
    let guest_mask = remapper.capture_local_mask(&held, &p1);
    assert!(guest_mask.contains(BvnInputMask::UP));
    assert!(guest_mask.contains(BvnInputMask::RIGHT));
    assert!(guest_mask.contains(BvnInputMask::ATTACK));

    let events = remapper.diff_events(BvnInputMask::empty(), guest_mask);
    assert_eq!(events.len(), 3);
    assert!(events.contains(&KeyEventDiff {
        key: p2.up,
        pressed: true,
    }));
    assert!(events.contains(&KeyEventDiff {
        key: p2.right,
        pressed: true,
    }));
    assert!(events.contains(&KeyEventDiff {
        key: p2.attack,
        pressed: true,
    }));
}

#[test]
fn diff_emits_only_state_transitions() {
    let mut remapper = InputRemapper::new(KeyBindingSet::default_p1(), KeyBindingSet::default_p2());

    let frame1 = remapper.diff_events(BvnInputMask::ATTACK, BvnInputMask::empty());
    assert_eq!(
        frame1,
        vec![KeyEventDiff {
            key: LogicalKey::J,
            pressed: true,
        }]
    );

    let frame2 = remapper.diff_events(BvnInputMask::ATTACK, BvnInputMask::empty());
    assert!(frame2.is_empty());

    let frame3 = remapper.diff_events(BvnInputMask::empty(), BvnInputMask::empty());
    assert_eq!(
        frame3,
        vec![KeyEventDiff {
            key: LogicalKey::J,
            pressed: false,
        }]
    );
}

#[test]
fn release_all_on_focus_loss() {
    let mut remapper = InputRemapper::new(KeyBindingSet::default_p1(), KeyBindingSet::default_p2());

    let mut p1_held = BvnInputMask::empty();
    p1_held.set(BvnInputMask::LEFT, true);
    p1_held.set(BvnInputMask::JUMP, true);

    let mut p2_held = BvnInputMask::empty();
    p2_held.set(BvnInputMask::SKILL, true);

    let _ = remapper.diff_events(p1_held, p2_held);

    let released = remapper.release_all();
    assert_eq!(released.len(), 3);
    assert!(released.iter().all(|ev| !ev.pressed));
    assert!(released.contains(&KeyEventDiff {
        key: LogicalKey::A,
        pressed: false,
    }));
    assert!(released.contains(&KeyEventDiff {
        key: LogicalKey::K,
        pressed: false,
    }));
    assert!(released.contains(&KeyEventDiff {
        key: LogicalKey::Numpad4,
        pressed: false,
    }));

    assert!(remapper.release_all().is_empty());
}

#[test]
fn key_labels_and_duplicate_conflict_detection() {
    use bvn_runtime::input::KeyAction;

    assert_eq!(LogicalKey::W.label(), "W");
    assert_eq!(LogicalKey::Numpad1.label(), "Num 1");
    assert_eq!(LogicalKey::Up.label(), "↑");
    assert_eq!(LogicalKey::Enter.label(), "Enter");
    assert_eq!(KeyAction::Attack.label(), "Attack (J)");

    let clean = KeyBindingSet::default_p1();
    assert!(clean.duplicate_keys().is_empty());

    let mut dup = KeyBindingSet::default_p1();
    dup.jump = dup.attack;
    let conflicts = dup.duplicate_keys();
    assert_eq!(conflicts, vec![LogicalKey::J]);
}
