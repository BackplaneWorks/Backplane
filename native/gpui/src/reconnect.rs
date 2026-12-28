//! How long the window waits before it connects to its hub again (hub.rs `connect`), and when a lost link is said. Pure: the clock and the chance are passed in.
use std::time::{Duration, Instant};

/// A connection that stood this long after the hub's greeting was a good one: the next loss starts over with the short wait.
/// Not the greeting itself: a hub, or a view, that breaks right after it would be opened anew about 260 times a minute, not 14.
pub const STOOD: Duration = Duration::from_secs(5);
/// The first wait after a good connection: a cut link is back at once, and a restarting hub is up after about 0.3 s.
const FIRST: Duration = Duration::from_millis(250);
/// The longest wait: what a hub that stays away is asked at.
const MOST: Duration = Duration::from_secs(10);
/// The wait while a hub says it is opening its log (503 with Retry-After).
const STARTING: Duration = Duration::from_secs(1);
/// Up to this part of a wait is taken off by chance, so many windows of one hub do not come back in step.
const SPREAD: f64 = 0.2;
/// A lost link is drawn (the word at the foot, its dot, the line over the message box) once it has lasted this long: a quick reconnect must
/// not flash them. (With a 300 ms round trip and 1 Mbit/s the view is back after about 1.2 s, after a hub's restart in 0.6 s.)
pub const QUIET: Duration = Duration::from_secs(2);

/// The sequence of waits: 250 ms, then twice as long each time, to 10 s.
#[derive(Debug)] pub struct Waits { next: Duration }
impl Waits {
    pub fn new() -> Self { Self { next: FIRST } }
    pub fn reset(&mut self) { *self = Self::new(); }
    /// A connection ended at `now`. `greeted`: when its hub greeted this window; None when it never did (gone, refused, silent, closed at once),
    /// however long the try took: a connect that times out after 5 s stood for nothing.
    pub fn ended(&mut self, greeted: Option<Instant>, now: Instant) {
        if greeted.is_some_and(|at| now.saturating_duration_since(at) >= STOOD) { self.reset(); }
    }
    /// The hub is opening its log: asked each second, exactly, for as long as it says so.
    pub fn starting(&mut self) -> Duration { self.next = STARTING * 2; STARTING }
    /// The wait before the next try; `chance` is in 0..1.
    pub fn next(&mut self, chance: f64) -> Duration {
        let wait = self.next.mul_f64(1.0 - SPREAD * chance.clamp(0.0, 1.0));
        self.next = (self.next * 2).min(MOST);
        wait
    }
}
/// A number in 0..1 from the system's random source (0, the whole wait, when it has none).
pub fn chance() -> f64 { let mut b = [0u8; 4]; let _ = getrandom::fill(&mut b); u32::from_le_bytes(b) as f64 / (u32::MAX as f64 + 1.0) }
/// Whether the link was lost so lately that the window does not say so yet.
pub fn quiet(lost: Option<Instant>, now: Instant) -> bool { lost.is_some_and(|at| now.saturating_duration_since(at) < QUIET) }

#[cfg(test)] mod tests {
    use super::*; use core::prelude::v1::test;
    /// Play tries for `span`: each try takes `took` and is greeted (after no time) or not. Answers when each try began.
    fn tries(span: Duration, took: Duration, greeted: bool, chance: f64) -> Vec<Duration> {
        let (t0, mut at, mut w, mut out) = (Instant::now(), Duration::ZERO, Waits::new(), vec![]);
        while at < span { out.push(at); let began = t0 + at; at += took; w.ended(greeted.then_some(began), t0 + at); at += w.next(chance); }
        out
    }
    const MIN: Duration = Duration::from_secs(60);
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    #[test] fn every_loss_of_a_connection_that_stood_waits_the_short_step() {
        let (t0, mut w) = (Instant::now(), Waits::new());
        for _ in 0..6 { w.ended(Some(t0), t0 + STOOD); assert_eq!(w.next(0.0), ms(250)); }
        // a hub that needed several tries to come back: the connection after them starts over all the same
        for _ in 0..8 { w.ended(None, t0); w.next(0.0); }
        w.ended(Some(t0), t0 + Duration::from_secs(3600)); // hours on, or a laptop that slept
        assert_eq!(w.next(0.0), ms(250));
    }
    #[test] fn a_hub_that_stays_away_is_asked_ever_more_rarely() {
        let mut w = Waits::new();
        assert_eq!((0..8).map(|_| w.next(0.0).as_millis()).collect::<Vec<_>>(), [250, 500, 1000, 2000, 4000, 8000, 10000, 10000]);
        // in a minute, whatever the chance: gone or refusing at once; greeting and closing at once; silent until the 5 s connect timeout. (1, 2, 4, 8, 10 s made 9, 9 and 6)
        for chance in [0.0, 0.5, 1.0] {
            assert!(tries(MIN, ms(1), false, chance).len() <= 12);
            assert!(tries(MIN, ms(1), true, chance).len() <= 12);
            assert!(tries(MIN, ms(5001), false, chance).len() <= 8); // a connect that timed out is no connection that stood
        }
    }
    #[test] fn a_link_cut_before_it_stood_keeps_growing() {
        let mut w = Waits::new(); let t0 = Instant::now();
        assert_eq!((0..4).map(|_| { w.ended(Some(t0), t0 + ms(3000)); w.next(0.0).as_millis() }).collect::<Vec<_>>(), [250, 500, 1000, 2000]);
    }
    #[test] fn a_hub_opening_its_log_is_asked_each_second() {
        let mut w = Waits::new(); let t0 = Instant::now();
        for _ in 0..60 { w.ended(None, t0); assert_eq!(w.starting(), Duration::from_secs(1)); }
        assert_eq!(w.next(0.0), Duration::from_secs(2)); // it stopped saying so and is gone
    }
    #[test] fn chance_only_shortens_a_wait_and_spreads_windows() {
        let (mut a, mut b) = (Waits::new(), Waits::new());
        for _ in 0..10 { let (long, short) = (a.next(0.0), b.next(1.0)); assert!(short < long && short >= long.mul_f64(0.79)); }
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..20 { let c = chance(); assert!((0.0..1.0).contains(&c)); seen.insert(c.to_bits()); }
        assert!(seen.len() > 10);
    }
    #[test] fn a_lost_link_is_said_once_it_lasts() {
        let t0 = Instant::now();
        assert!(!quiet(None, t0)); assert!(quiet(Some(t0), t0 + QUIET - ms(1))); assert!(!quiet(Some(t0), t0 + QUIET));
    }
}
