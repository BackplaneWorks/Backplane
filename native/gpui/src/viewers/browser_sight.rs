//! Whether the Browser pane can be seen, and so whether it asks the hub for pictures: while its tab is shown, unless the window has been hidden for HIDDEN
//! without a break. A quick look at another window changes nothing. The system's word that the window is hidden (`Window::is_hidden`) may be wrong, so
//! anything that shows the window is seen or used ends it at once, and it takes a new word to start again. The embedded engine is never told: a page that an
//! agent works on must not slow down because the person is elsewhere.
use super::browser_shots::Asks;
use std::{sync::{atomic::{AtomicBool, Ordering::SeqCst}, mpsc::SyncSender, Arc}, time::{Duration, Instant}};

pub(super) const HIDDEN: Duration = Duration::from_secs(10);

pub(super) struct Sight { /// what the fetching threads read: pictures are wanted
    vis: Arc<AtomicBool>, asks: Arc<Asks>, wake: SyncSender<()>, tab: bool, /// the window is said to be hidden since then
    since: Option<Instant>, away: bool }
impl Sight {
    pub(super) fn new(vis: Arc<AtomicBool>, asks: Arc<Asks>, wake: SyncSender<()>) -> Self { Sight { vis, asks, wake, tab: false, since: None, away: false } }
    /// The pane's tab is shown, or another one.
    pub(super) fn tab(&mut self, shown: bool) { self.tab = shown; self.apply(); }
    #[cfg(feature = "cef")] pub(super) fn tab_shown(&self) -> bool { self.tab }
    /// The system says that the window became hidden, or that it is seen. True: ask `due` again after HIDDEN.
    pub(super) fn told(&mut self, hidden: bool, now: Instant) -> bool {
        if !hidden { self.seen(); return false }
        let new = self.since.is_none(); if new { self.since = Some(now); }
        new
    }
    pub(super) fn due(&mut self, now: Instant) { if self.since.is_some_and(|t| now.saturating_duration_since(t) >= HIDDEN) { self.away = true; self.apply(); } }
    /// The window is seen or used (a key, a click, a scroll, the mouse over it, the focus), whatever the system said.
    pub(super) fn seen(&mut self) { if self.since.take().is_some() { self.away = false; self.apply(); } }
    fn apply(&self) {
        let (on, was) = (self.tab && !self.away, self.vis.swap(self.tab && !self.away, SeqCst));
        if on && !was { let _ = self.wake.try_send(()); }
        if !on && was { self.asks.end(); }
    }
}
