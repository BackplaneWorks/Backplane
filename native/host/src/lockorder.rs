//! One order for the two locks a page needs together: first the linked machines' states (`Mirrors.st`), then this hub's (`Policy.inner`). Never the other way,
//! and neither one twice on a thread. std's `RwLock` lets no new reader in while a writer waits, so two readers that take the two in opposite order, or one that
//! reads twice, wait for good as soon as a commit and a mirror's fold wait too: the hub freezes.
//! Debug and test builds remember what each thread holds and panic, with both places named, when one asks out of order. A panic in a background task is
//! easily missed: with `BP_LOCKORDER_LOG=<file>` each is written there as well. In a release build there is nothing of it.
use std::ops::{Deref, DerefMut};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lock { Mirrors, State }

/// A lock's guard, and that this thread holds it.
pub struct Held<G> { g: G, _mark: Mark } // (in this order: the lock goes first)
impl<G: Deref> Deref for Held<G> { type Target = G::Target; fn deref(&self) -> &G::Target { &*self.g } }
impl<G: DerefMut> DerefMut for Held<G> { fn deref_mut(&mut self) -> &mut G::Target { &mut *self.g } }

/// Takes the lock of kind `lock` that `of` owns with `take`. The order is judged before it waits.
#[track_caller]
#[inline]
pub fn held<O, G>(lock: Lock, of: &O, take: impl FnOnce() -> G) -> Held<G> {
    let mark = Mark::ask(lock, of as *const O as usize);
    Held { g: take(), _mark: mark }
}

#[cfg(not(any(debug_assertions, test)))]
struct Mark;
#[cfg(not(any(debug_assertions, test)))]
impl Mark { #[inline(always)] fn ask(_: Lock, _: usize) -> Mark { Mark } }

#[cfg(any(debug_assertions, test))]
use on::Mark;
#[cfg(any(debug_assertions, test))]
mod on {
    use super::Lock;
    use std::{cell::RefCell, panic::Location};
    thread_local! { static HELD: RefCell<Vec<(Lock, usize, &'static Location<'static>)>> = const { RefCell::new(Vec::new()) }; }
    pub struct Mark(Lock, usize);
    impl Mark {
        #[track_caller]
        pub fn ask(lock: Lock, of: usize) -> Mark {
            let at = Location::caller();
            let bad = HELD.with(|h| {
                let h = h.borrow();
                if let Some(x) = h.iter().find(|x| x.0 == lock && x.1 == of) { return Some(format!("lock order: {lock:?} asked for at {at} by a thread that holds it since {}", x.2)) }
                if lock == Lock::Mirrors && !h.iter().any(|x| x.0 == Lock::Mirrors) {
                    if let Some(x) = h.iter().find(|x| x.0 == Lock::State) { return Some(format!("lock order: Mirrors asked for at {at} by a thread that holds State since {}: Mirrors go first", x.2)) }
                }
                None
            });
            if let Some(bad) = bad.filter(|_| !std::thread::panicking()) {
                if let Some(f) = std::env::var_os("BP_LOCKORDER_LOG") { use std::io::Write; if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(f) { let _ = writeln!(f, "{bad}"); } }
                panic!("{bad}")
            }
            HELD.with(|h| h.borrow_mut().push((lock, of, at)));
            Mark(lock, of)
        }
    }
    impl Drop for Mark {
        fn drop(&mut self) { let _ = HELD.try_with(|h| { let mut h = h.borrow_mut(); if let Some(i) = h.iter().rposition(|x| x.0 == self.0 && x.1 == self.1) { h.remove(i); } }); }
    }
}

#[cfg(test)]
mod tests {
    use super::{held, Lock::{Mirrors, State}};
    use std::sync::RwLock;
    fn said(f: impl FnOnce() + std::panic::UnwindSafe) -> String { std::panic::catch_unwind(f).err().map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default()).unwrap_or_default() }
    #[test] fn mirrors_then_state_and_each_once() {
        let (m, s, other) = (RwLock::new(1), RwLock::new(2), RwLock::new(3));
        for _ in 0..2 { let a = held(Mirrors, &m, || m.read().unwrap()); let mut b = held(State, &s, || s.write().unwrap()); *b += *a; } // and let go: the second round is as good
        let e = said(|| { let _s = held(State, &s, || s.read().unwrap()); let _m = held(Mirrors, &m, || m.read().unwrap()); });
        assert!(e.contains("Mirrors go first") && e.matches("lockorder.rs:").count() == 2, "both places: {e}");
        for e in [said(|| { let _a = held(State, &s, || s.read().unwrap()); let _b = held(State, &s, || s.read().unwrap()); }), said(|| { let _a = held(Mirrors, &m, || m.read().unwrap()); let _b = held(Mirrors, &m, || m.read().unwrap()); })] { assert!(e.contains("holds it since"), "{e}") }
        { let _a = held(State, &s, || s.read().unwrap()); let _b = held(State, &other, || other.read().unwrap()); } // another hub's
        let _s = held(State, &s, || s.read().unwrap()); std::thread::scope(|t| { t.spawn(|| { let _m = held(Mirrors, &m, || m.read().unwrap()); }); }); // another thread
    }
}
