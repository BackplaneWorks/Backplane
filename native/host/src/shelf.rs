//! Settle, snooze and the shelf a thread sits on: src/core/model "Settle rule", "Snooze" and `Shelf.of`/`Shelf.at`
//! in Rust. code stays as the differential oracle; each law it guards has a test here with the law's name.
use crate::state::{Override, Thread, Turn};


/// Thread.busy: a turn runs, or something waits on the user
pub fn busy(turn: Turn, pending: u64) -> bool { turn == Turn::Running || pending > 0 }


/// Settle.auto.k
#[cfg(test)]
pub fn auto_k(busy: bool, archived: bool, o: Override, stale: bool) -> bool { !busy && !archived && o == Override::None && stale }


/// Snooze.on: a snooze lasts while now < until (until 0: never snoozed)
pub fn snooze_on(now: u64, until: u64) -> bool { !(now >= until) }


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
