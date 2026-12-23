//! Settle, snooze and the shelf a thread sits on: src/core/model "Settle rule", "Snooze" and `Shelf.of`/`Shelf.at`
//! in Rust. code stays as the differential oracle; each law it guards has a test here with the law's name.
use crate::state::{Override, State, Thread, Turn};

/// Settle.window: three days
pub const SETTLE_WINDOW: u64 = 259_200;

/// Thread.busy: a turn runs, or something waits on the user
pub fn busy(turn: Turn, pending: u64) -> bool { turn == Turn::Running || pending > 0 }

/// Settle.stale: inactivity alone settles a thread whose last activity was at `last`
pub fn stale(now: u64, last: u64, window: u64) -> bool { now >= last.saturating_add(window) }

/// Settle.auto.k
pub fn auto_k(busy: bool, archived: bool, o: Override, stale: bool) -> bool { !busy && !archived && o == Override::None && stale }

/// Settle.auto: whether the server's settle tick settles this thread now
pub fn auto(now: u64, window: u64, t: &Thread) -> bool { auto_k(busy(t.turn, t.pending), t.archived, t.override_, stale(now, t.activity, window)) }

/// Snooze.on: a snooze lasts while now < until (until 0: never snoozed)
pub fn snooze_on(now: u64, until: u64) -> bool { !(now >= until) }

/// Settle.auto.at: the settle tick's rule with the thread's snooze; a snoozed thread never auto-settles, and its window starts over from the wake time
pub fn auto_at(now: u64, window: u64, t: &Thread, until: u64) -> bool {
    if snooze_on(now, until) { false } else { stale(now, until, window) && auto(now, window, t) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shelf { Pinned, Active, Settled, Hidden, Snoozed }

/// Shelf.of.k
pub fn shelf_of_k(deleted: bool, archived: bool, pinned: bool, o: Override, settled: bool) -> Shelf {
    if deleted || archived { return Shelf::Hidden }
    match o {
        Override::ForcedSettled => Shelf::Settled,
        _ if pinned => Shelf::Pinned,
        Override::ForcedActive => Shelf::Active,
        Override::None => if settled { Shelf::Settled } else { Shelf::Active },
    }
}
/// Shelf.of: settled_at > unsettled_at marks a settle the tick or the person recorded
pub fn shelf_of(t: &Thread) -> Shelf { shelf_of_k(t.deleted, t.archived, t.pinned, t.override_, t.settled_at > t.unsettled_at) }

/// Thread.hidden
pub fn hidden(t: &Thread) -> bool { t.archived || t.deleted }

/// Shelf.at: a snoozed thread sits on Snoozed (above settled, whatever its pin or settle state) until the clock ends the snooze
pub fn shelf_at(t: &Thread, until: u64, now: u64) -> Shelf { let sh = shelf_of(t); if !hidden(t) && snooze_on(now, until) { Shelf::Snoozed } else { sh } }

/// Sidebar.split.at: every thread lands on exactly one shelf, snoozed ones included. Threads keep their input order within a shelf
/// reversed, as cons-list build leaves them (Shelves.put prepends while recursing from the tail, so each shelf keeps input order).
pub struct Shelves<'a> { pub pinned: Vec<&'a Thread>, pub active: Vec<&'a Thread>, pub settled: Vec<&'a Thread>, pub hidden: Vec<&'a Thread>, pub snoozed: Vec<&'a Thread> }
impl<'a> Shelves<'a> {
    pub fn count(&self) -> usize { self.pinned.len() + self.active.len() + self.settled.len() + self.hidden.len() + self.snoozed.len() }
}
pub fn split_at<'a>(ts: &[(&str, &'a Thread)], snoozes: &std::collections::HashMap<String, u64>, now: u64) -> Shelves<'a> {
    let mut s = Shelves { pinned: vec![], active: vec![], settled: vec![], hidden: vec![], snoozed: vec![] };
    for (id, t) in ts {
        let until = snoozes.get(*id).copied().unwrap_or(0);
        match shelf_at(t, until, now) { Shelf::Pinned => s.pinned.push(t), Shelf::Active => s.active.push(t), Shelf::Settled => s.settled.push(t), Shelf::Hidden => s.hidden.push(t), Shelf::Snoozed => s.snoozed.push(t) }
    }
    s
}
/// Sidebar.split: no snoozes
pub fn split<'a>(ts: &[(&str, &'a Thread)]) -> Shelves<'a> { split_at(ts, &std::collections::HashMap::new(), 0) }

impl State {
    /// the threads of a project as (id, thread), in id order, for the sidebar
    pub fn project_threads(&self, project: &str) -> Vec<(&str, &Thread)> {
        let mut v: Vec<(&str, &Thread)> = self.threads.iter().filter(|(_, t)| t.project == project).map(|(i, t)| (i.as_str(), t)).collect();
        v.sort_by(|a, b| a.0.cmp(b.0)); v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    

    // a tiny deterministic generator: the laws are universal over Nat/Bool/enums, so these sweep a grid and a pseudo-random sample
    struct Rng(u64);
    impl Rng { fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 } fn below(&mut self, n: u64) -> u64 { self.next() % n }  }

    #[test] fn settle_respects_unsettle() { for b in [false, true] { for a in [false, true] { for s in [false, true] { assert!(!auto_k(b, a, Override::ForcedActive, s)); } } } }
    #[test] fn snooze_wakes() { let mut r = Rng(6); for _ in 0..2000 { let (n, u) = (r.below(1000), r.below(1000)); if n >= u { assert!(!snooze_on(n, u)); } } }
    // Shelf.of / Shelf.at are not named by a law but fix the table the sidebar rests on
    #[test] fn shelf_of_table() {
        use Override::*;
        assert_eq!(shelf_of_k(true, false, true, ForcedActive, false), Shelf::Hidden);
        assert_eq!(shelf_of_k(false, true, false, None, false), Shelf::Hidden);
        assert_eq!(shelf_of_k(false, false, true, ForcedSettled, false), Shelf::Settled);
        assert_eq!(shelf_of_k(false, false, true, None, true), Shelf::Pinned);
        assert_eq!(shelf_of_k(false, false, false, ForcedActive, true), Shelf::Active);
        assert_eq!(shelf_of_k(false, false, false, None, true), Shelf::Settled);
        assert_eq!(shelf_of_k(false, false, false, None, false), Shelf::Active);
    }
}
