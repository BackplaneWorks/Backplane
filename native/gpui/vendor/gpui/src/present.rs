//! Backplane: when a window presents again what it already drew (PATCH.md).

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// When a window presents the same picture again, so that its screen does not slow down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeats {
    /// Never: that is no use on this screen, or costs too much.
    Never,
    /// For a second after inputs that came fast (`InputRate`).
    AfterFastInput,
    /// For a second after every input (upstream's 0.2.2).
    AfterEveryInput,
}

impl Repeats {
    /// Whether to repeat now, less than a second after an input. `fast`: whether inputs came fast (`InputRate::is_fast`).
    pub fn now(self, fast: impl FnOnce() -> bool) -> bool {
        match self {
            Repeats::Never => false,
            Repeats::AfterFastInput => fast(),
            Repeats::AfterEveryInput => true,
        }
    }
}

/// Whether inputs come fast enough to keep a variable-rate screen fast: 6 of them within 100 ms (60 a second), and for a second after that.
/// Only inputs that changed the window count. The rule and its numbers are Zed's (its #45369, `InputRateTracker`).
#[derive(Default)]
pub struct InputRate {
    recent: VecDeque<Instant>,
    fast_until: Option<Instant>,
}

impl InputRate {
    const SPAN: Duration = Duration::from_millis(100);
    const INPUTS: usize = 6;
    const HOLD: Duration = Duration::from_secs(1);

    /// An input changed the window at `now`.
    pub fn input(&mut self, now: Instant) {
        self.recent.push_back(now);
        while self.recent.front().is_some_and(|t| now.duration_since(*t) > Self::SPAN) {
            self.recent.pop_front();
        }
        if self.recent.len() >= Self::INPUTS {
            self.fast_until = Some(now + Self::HOLD);
        }
    }
    /// Whether inputs came fast within the last second.
    pub fn is_fast(&self, now: Instant) -> bool {
        self.fast_until.is_some_and(|t| now < t)
    }
}

/// Whether a screen always refreshes at one rate of 60 Hz or less. Presenting the same picture again keeps a variable-rate screen from
/// slowing down; on a screen like this it does nothing. False for anything the system does not know (0, not a number, no answer).
/// `max_fps`: the most refreshes in a second. `shortest`, `longest`: the time one picture can stay on the screen, in seconds.
pub fn screen_rate_is_fixed(max_fps: i64, shortest: f64, longest: f64) -> bool {
    (1..=60).contains(&max_fps)
        && shortest.is_finite()
        && shortest > 0.
        && (longest - shortest).abs() < 1e-5
}

/// When to repeat on a screen with these values (as `screen_rate_is_fixed`). A fixed screen cannot slow down, so a fast one (its pictures come
/// closer together, which costs more) gets the repeats only after fast input. One that varies gets upstream's, or the same as a fast one with
/// `varying_too`; one that does not say gets upstream's.
pub fn screen_repeats(max_fps: i64, shortest: f64, longest: f64, varying_too: bool) -> Repeats {
    if screen_rate_is_fixed(max_fps, shortest, longest) {
        return Repeats::Never;
    }
    let known = max_fps > 0 && shortest > 0. && longest >= shortest && longest.is_finite();
    let fixed = known && longest - shortest < 1e-5;
    if fixed || (known && varying_too) {
        Repeats::AfterFastInput
    } else {
        Repeats::AfterEveryInput
    }
}

/// When to present again after a picture was lost: at the next refresh, then after 2, 4, ... and at most 64 refreshes, so a screen that
/// takes no pictures (asleep, a graphics card gone) is not asked 60 times a second.
#[derive(Default)]
pub(crate) struct PresentRetry {
    lost: u32,
    wait: u32,
}

impl PresentRetry {
    pub(crate) fn lost(&mut self) {
        self.wait = (1 << self.lost.min(6)) - 1;
        self.lost += 1;
    }
    /// Asked once each refresh while a picture waits.
    pub(crate) fn due(&mut self) -> bool {
        let due = self.wait == 0;
        self.wait = self.wait.saturating_sub(1);
        due
    }
}
