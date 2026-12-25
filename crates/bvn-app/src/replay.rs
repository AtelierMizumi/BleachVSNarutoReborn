//! Input log of an online match, written as a script that `sync_probe` can replay.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use bvn_protocol::BvnInputMask;
use bvn_runtime::boot::boot_input;

const KEY_LETTERS: [(BvnInputMask, char); 12] = [
    (BvnInputMask::UP, 'W'),
    (BvnInputMask::DOWN, 'S'),
    (BvnInputMask::LEFT, 'A'),
    (BvnInputMask::RIGHT, 'D'),
    (BvnInputMask::ATTACK, 'J'),
    (BvnInputMask::JUMP, 'K'),
    (BvnInputMask::DASH, 'L'),
    (BvnInputMask::SKILL, 'U'),
    (BvnInputMask::ULTIMATE, 'I'),
    (BvnInputMask::ASSIST, 'O'),
    (BvnInputMask::START, 'E'),
    (BvnInputMask::BACK, 'X'),
];

fn keys(mask: BvnInputMask) -> String {
    let held: String =
        KEY_LETTERS.iter().filter(|(bit, _)| mask.contains(*bit)).map(|(_, key)| key).collect();
    if held.is_empty() { "-".into() } else { held }
}

#[derive(Debug, Default)]
pub struct MatchLog {
    seed: u64,
    boot_ticks: u32,
    /// Runs of identical input: `(first frame, p1, p2)`.
    runs: Vec<(u32, BvnInputMask, BvnInputMask)>,
    frames: u32,
    digests: Vec<(u32, u64)>,
}

impl MatchLog {
    pub fn new(seed: u64, boot_ticks: u32) -> Self {
        Self { seed, boot_ticks, ..Self::default() }
    }

    pub fn push(&mut self, frame: u32, p1: BvnInputMask, p2: BvnInputMask) {
        if self.runs.last().is_none_or(|(_, a, b)| (*a, *b) != (p1, p2)) {
            self.runs.push((frame, p1, p2));
        }
        self.frames = frame + 1;
    }

    pub fn push_digest(&mut self, frame: u32, digest: u64) {
        self.digests.push((frame, digest));
    }

    /// Script with ticks counted from power-on, so boot presses are included.
    pub fn to_script(&self) -> String {
        let mut out = format!("seed {}\n", self.seed);
        for tick in 1..=self.boot_ticks {
            let input = boot_input(tick);
            if input != BvnInputMask::empty() {
                let _ = writeln!(out, "{tick} {} {} -", tick + 1, keys(input));
            }
        }
        let first = self.boot_ticks + 1;
        for (i, (from, p1, p2)) in self.runs.iter().enumerate() {
            let to = self.runs.get(i + 1).map_or(self.frames, |next| next.0);
            if (*p1, *p2) != (BvnInputMask::empty(), BvnInputMask::empty()) {
                let _ = writeln!(out, "{} {} {} {}", first + from, first + to, keys(*p1), keys(*p2));
            }
        }
        for (frame, digest) in &self.digests {
            let _ = writeln!(out, "# digest {} {digest:016x}", first + frame);
        }
        out
    }

    pub fn save(&self, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(name);
        std::fs::write(&path, self.to_script())?;
        Ok(path)
    }
}
