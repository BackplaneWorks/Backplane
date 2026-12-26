//! Backplane: when a window presents again what it already drew (PATCH.md).

/// Whether a screen always refreshes at one rate of 60 Hz or less. Presenting the same picture again keeps a variable-rate screen from
/// slowing down; on a screen like this it does nothing. False for anything the system does not know (0, not a number, no answer).
/// `max_fps`: the most refreshes in a second. `shortest`, `longest`: the time one picture can stay on the screen, in seconds.
pub fn screen_rate_is_fixed(max_fps: i64, shortest: f64, longest: f64) -> bool {
    (1..=60).contains(&max_fps)
        && shortest.is_finite()
        && shortest > 0.
        && (longest - shortest).abs() < 1e-5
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
