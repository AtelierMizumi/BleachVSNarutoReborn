//! Scripted start-up that takes both peers from power-on to the versus character select screen.
//!
//! The game loads for about 20 seconds of game time and then shows menus only P1 can navigate.
//! Replaying the same key presses at the same ticks on both machines skips all of that without
//! touching the game: the players' first shared frame is the character select screen.

use bvn_protocol::BvnInputMask;

/// BLAKE3 of the `game.swf` (3.3) the script was recorded against.
pub const KNOWN_SWF_BLAKE3: &str =
    "58655d2b1adeb30ca53d36e8c3993e486a7944c8533d4952101d2b9d968f74a6";

/// First tick on which the character select screen accepts input.
const VERSUS_READY_TICK: u32 = 1790;

/// `(from, to, input)`, with `to` exclusive.
const VERSUS_PRESSES: [(u32, u32, BvnInputMask); 5] = [
    (1300, 1306, BvnInputMask::ATTACK), // dismiss the update notice
    (1420, 1424, BvnInputMask::DOWN),   // SINGLE PLAY
    (1480, 1486, BvnInputMask::ATTACK),
    (1560, 1564, BvnInputMask::DOWN), // SINGLE VS PEOPLE
    (1620, 1626, BvnInputMask::ATTACK),
];

/// Number of scripted ticks before players take over. Unknown game files start at power-on.
pub fn boot_ticks(swf_blake3: &[u8; 32]) -> u32 {
    let hex = blake3::Hash::from_bytes(*swf_blake3).to_hex();
    if hex.as_str() == KNOWN_SWF_BLAKE3 { VERSUS_READY_TICK } else { 0 }
}

/// P1's scripted input for a boot tick, counted from 1.
pub fn boot_input(tick: u32) -> BvnInputMask {
    VERSUS_PRESSES
        .iter()
        .find(|(from, to, _)| (*from..*to).contains(&tick))
        .map_or(BvnInputMask::empty(), |(_, _, input)| *input)
}
