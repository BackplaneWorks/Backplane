//! The dev-profile hooks (docs/DEV-PROFILE.md): one line at a call site, and nothing at all without the `dev-profile` feature (off by default,
//! never in a nightly or release). Each expands to `#[cfg(feature = "dev-profile")]` code calling the optional `bp-prof` crate; built without the
//! feature the crate is not even compiled in, so a hook costs no instruction, allocation or symbol.
//!
//! - `prof!("present.sidebar")`: a span until the end of the enclosing block (named, with this file:line as its site).
//! - `prof_phase!(p, "present.recent.scan")`: a span up to the next phase of `p`, across closures.
//! - `prof_lock!("state", expr)`: the guard `expr` returns, with its wait (`lock.wait.state`) and hold (`lock.hold.state`) measured.
//! - `prof_trace!(name, future)`: the future as a trace root (`rpc.view.update`): its spans form a tree, kept whole when slow.
//! - `prof_carry!(closure)`: the closure, carrying the caller's trace into the thread that runs it.
//! - `prof_count!("repaint.ws")`: one more of a counted event.
//! - `prof_only! { ... }`: statements that exist only in a dev-profile build.
#![allow(unused_macros)]

macro_rules! prof {
    ($name:literal) => {
        #[cfg(feature = "dev-profile")]
        let _bp_prof_span = { static S: bp_prof::Site = bp_prof::Site::new($name, file!(), line!(), module_path!()); bp_prof::Span::enter(&S) };
    };
}
/// `prof_phase!(let p)` once, then `prof_phase!(p, "present.recent.scan")`: a span from here to the next phase, to `prof_phase!(p)` or to the end of
/// the block `p` is in. For a stretch that starts in one closure and ends outside it.
macro_rules! prof_phase {
    (let $p:ident) => { #[cfg(feature = "dev-profile")] let mut $p: Option<bp_prof::Span> = None; };
    ($p:ident) => { #[cfg(feature = "dev-profile")] drop($p.take()); };
    ($p:ident, $name:literal) => {
        #[cfg(feature = "dev-profile")]
        { drop($p.take()); static S: bp_prof::Site = bp_prof::Site::new($name, file!(), line!(), module_path!()); $p = Some(bp_prof::Span::enter(&S)); }
    };
}
macro_rules! prof_lock {
    ($name:literal, $e:expr) => {{
        #[cfg(feature = "dev-profile")]
        { static W: bp_prof::Site = bp_prof::Site::new(concat!("lock.wait.", $name), file!(), line!(), module_path!()); static H: bp_prof::Site = bp_prof::Site::new(concat!("lock.hold.", $name), file!(), line!(), module_path!());
          bp_prof::LockTimer::sited(&W, &H).acquired($e) }
        #[cfg(not(feature = "dev-profile"))]
        { $e }
    }};
}
/// `prof_lock_map!(guard, |g| ...)`: transform a guard from `prof_lock!` (e.g. `RwLockWriteGuard::downgrade`) while keeping its hold timer.
macro_rules! prof_lock_map {
    ($g:expr, $f:expr) => {{
        #[cfg(feature = "dev-profile")]
        { bp_prof::Held::map($g, $f) }
        #[cfg(not(feature = "dev-profile"))]
        { #[inline(always)] fn apply<G, H>(g: G, f: impl FnOnce(G) -> H) -> H { f(g) } apply($g, $f) }
    }};
}
macro_rules! prof_trace {
    ($name:expr, $f:expr) => {{
        #[cfg(feature = "dev-profile")]
        { bp_prof::traced($name, $f) }
        #[cfg(not(feature = "dev-profile"))]
        { $f }
    }};
}
/// `prof_carry!(closure)`: the closure, run with the caller's trace current (for `spawn_blocking` work the caller awaits), so its spans nest under it.
macro_rules! prof_carry {
    ($f:expr) => {{
        #[cfg(feature = "dev-profile")]
        { let c = bp_prof::carry(); let f = $f; move || c.run(f) }
        #[cfg(not(feature = "dev-profile"))]
        { $f }
    }};
}
macro_rules! prof_count {
    ($name:literal) => {
        #[cfg(feature = "dev-profile")]
        bp_prof::count($name, 1);
    };
}
macro_rules! prof_only {
    ($($t:tt)*) => {
        #[cfg(feature = "dev-profile")]
        { $($t)* }
    };
}
