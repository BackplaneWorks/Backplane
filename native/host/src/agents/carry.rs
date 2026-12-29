//! How soon the next of the turns a restart cut goes on (`Agents::carry_all`): as soon as the computer has room for all of them, else at the pace that asks nothing
//! of it (`CARRY_GAP_S`). The room is judged as it is for an editor that warms up (kicad/embed.rs `warm_decision`): the same pressure limit, the same memory kept
//! free for everything else. What cannot be read counts as no room.
use super::BURST;
use crate::files::kicad::{embed::WarmCfg, mem};
use std::time::Duration;

/// The least time between two starts, room or not: an agent is up in about a third of a second (Claude Code 2.1.356), so no more start side by side than `BURST` at once.
pub const STEP: Duration = Duration::from_millis(250);
/// What an agent is taken to need, in MB: well above what one was measured to take while it starts, for the first tools it runs.
pub const AGENT_MB: u64 = 512;

/// The computer as the line sees it. `calm`: the start before this one ended as it should.
#[derive(Clone, Copy, Debug)]
pub struct Room { pub calm: bool, pub cores: usize, pub free_mb: Option<u64>, pub pressure: Option<f64> }
impl Room {
    pub fn now() -> Room {
        Room { calm: crate::guard::calm(), cores: std::thread::available_parallelism().map_or(1, |n| n.get()), free_mb: mem::room_mb(), pressure: mem::pressure_avg10() }
    }
    /// Room for the `left` threads still in line, and for a burst that may not have taken its memory yet. Never on a computer with few cores (the burst alone fills it),
    /// nor after a crash: whatever ended the hub, or a build that ends again, meets no more agents than it did.
    pub fn fits(self, left: usize, cfg: WarmCfg) -> bool {
        self.calm && self.cores >= 2 * BURST && self.pressure.map_or(true, |p| p < cfg.pressure_max)
            && self.free_mb.is_some_and(|f| f >= cfg.headroom_mb + (left + BURST) as u64 * AGENT_MB)
    }
}

#[cfg(test)] mod tests {
    use super::*;
    use crate::files::kicad::embed::{warm_headroom_mb, WARM};
    fn cfg(total: u64) -> WarmCfg { WarmCfg { headroom_mb: warm_headroom_mb(Some(total)), ..WARM } }
    const BIG: Room = Room { calm: true, cores: 32, free_mb: Some(40_000), pressure: Some(0.0) };
    #[test] fn a_line_goes_on_early_only_with_room_for_all_of_it() {
        let c = cfg(64_000); assert!(BIG.fits(8, c));
        assert!(Room { pressure: None, ..BIG }.fits(8, c), "no pressure to read (macOS, Windows): the memory decides");
        for (r, why) in [(Room { calm: false, ..BIG }, "after a crash"), (Room { cores: 4, ..BIG }, "few cores"), (Room { pressure: Some(10.0), ..BIG }, "programs wait for memory"),
            (Room { free_mb: None, ..BIG }, "free memory unknown"), (Room { free_mb: Some(4096 + 12 * AGENT_MB - 1), ..BIG }, "a megabyte short")] { assert!(!r.fits(8, c), "{why}") }
        assert!(Room { free_mb: Some(4096 + 12 * AGENT_MB), ..BIG }.fits(8, c)); assert!(!BIG.fits(200, c), "a very long line");
    }
    #[test] fn a_small_computer_keeps_the_pace() {
        for cores in 1..8 { assert!(!Room { cores, ..BIG }.fits(1, cfg(8_000))) }
        assert!(!Room { cores: 8, free_mb: Some(5_000), ..BIG }.fits(8, cfg(8_000)), "8 GB and 8 cores, 12 threads");
    }
}
