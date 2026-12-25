//! Fits the input delay to the connection while a match is running.
//!
//! Each player watches how early the other's inputs arrive and reports it. Clock offset only moves
//! spare time from one direction to the other, so the sum of both margins says whether the match as
//! a whole has enough delay, and their difference says whose clock runs ahead.

use std::collections::VecDeque;

use crate::wire::{LinkReport, MAX_INPUT_DELAY, MIN_INPUT_DELAY};

/// Below this a pause becomes visible on Wi-Fi even with a very short ping.
const FLOOR: u8 = 3;
/// 100 ms: past this the game feels heavy, and an occasional pause is the lesser evil.
const CEILING: u8 = 6;
/// Two seconds of inputs.
const WINDOW: usize = 120;
/// Late inputs per window that are put up with, so that one hiccup does not add delay.
const FORGIVEN: usize = 2;
/// The two players' game loops settle during this many frames.
const SETTLING_FRAMES: u32 = 120;
/// Time for a change to show up in the peer's reports.
const COOLDOWN_TICKS: u32 = 60;
/// How long the connection must have time to spare before the delay goes down.
const CALM_TICKS: u32 = 600;
/// Both players react to the same numbers, so one step moves the sum by two.
const RAISE_BELOW: i32 = 1;
const LOWER_FROM: i32 = 3;

#[derive(Debug)]
pub struct DelayTuner {
    delay: u8,
    ceiling: u8,
    margins: VecDeque<i8>,
    peer: LinkReport,
    cooldown: u32,
    calm: u32,
}

impl DelayTuner {
    /// `start` is the delay chosen from the measured ping. A long-distance match may keep it even
    /// if it is above the usual limit.
    pub fn new(start: u8) -> Self {
        let start = start.clamp(MIN_INPUT_DELAY, MAX_INPUT_DELAY);
        Self {
            delay: start,
            ceiling: CEILING.max(start),
            margins: VecDeque::with_capacity(WINDOW),
            peer: LinkReport { input_delay: start, ..LinkReport::default() },
            cooldown: 0,
            calm: 0,
        }
    }

    /// A long ping needs more delay than the usual limit, whatever the start value was.
    pub fn allow_for_ping(&mut self, needed: u8) {
        self.ceiling = CEILING.max(needed).min(MAX_INPUT_DELAY);
    }

    pub fn on_report(&mut self, report: LinkReport) {
        // Old arrivals would have been that much earlier or later with the peer's new delay.
        let shift = report.input_delay as i8 - self.peer.input_delay as i8;
        for margin in &mut self.margins {
            *margin = margin.saturating_add(shift);
        }
        self.peer = report;
    }

    pub fn on_margin(&mut self, frame: u32, margin: i8) {
        if frame < SETTLING_FRAMES {
            return;
        }
        if self.margins.len() == WINDOW {
            self.margins.pop_front();
        }
        self.margins.push_back(margin);
    }

    /// Ticks to spare for the peer's inputs, ignoring rare late ones.
    pub fn margin(&self) -> Option<i8> {
        if self.margins.len() < WINDOW / 2 {
            return None;
        }
        let mut sorted: Vec<i8> = self.margins.iter().copied().collect();
        sorted.sort_unstable();
        Some(sorted[FORGIVEN])
    }

    /// Call once per tick; returns the delay to use from now on.
    pub fn update(&mut self) -> u8 {
        self.cooldown = self.cooldown.saturating_sub(1);
        let (Some(incoming), Some(outgoing)) = (self.margin(), self.peer.margin) else {
            return self.delay;
        };
        let spare = i32::from(incoming) + i32::from(outgoing);
        self.calm = if spare >= LOWER_FROM { self.calm + 1 } else { 0 };
        if self.cooldown > 0 {
            return self.delay;
        }
        if spare < RAISE_BELOW && self.delay < self.ceiling {
            self.delay += 1;
        } else if self.calm >= CALM_TICKS && self.delay > FLOOR {
            self.delay -= 1;
        } else {
            return self.delay;
        }
        self.cooldown = COOLDOWN_TICKS;
        self.calm = 0;
        self.delay
    }

    /// Factor for the length of a tick. The player whose clock is ahead runs 1% slower until both
    /// directions have the same time to spare, instead of repeatedly running into a pause.
    pub fn tick_stretch(&self) -> f64 {
        match (self.margin(), self.peer.margin) {
            (Some(incoming), Some(outgoing)) if outgoing >= incoming.saturating_add(2) => 1.01,
            _ => 1.0,
        }
    }
}
