//! The dev-profile hooks (docs/DEV-PROFILE.md; the same as native/host/src/devprof_macros.rs, plus `prof_cause!`): one line at a call site, and nothing at all without the `dev-profile` feature (off by default,
//! never in a nightly or release). Each expands to `#[cfg(feature = "dev-profile")]` code calling the optional `bp-prof` crate; built without the
//! feature the crate is not even compiled in, so a hook costs no instruction, allocation or symbol.
//!
//! - `prof!("present.sidebar")`: a span until the end of the enclosing block (named, with this file:line as its site).
//! - `prof_lock!("state", expr)`: the guard `expr` returns, with its wait (`lock.wait.state`) and hold (`lock.hold.state`) measured.
//! - `prof_trace!(name, future)`: the future as a trace root (`rpc.view.update`): its spans form a tree, kept whole when slow.
//! - `prof_carry!(closure)`: the closure, carrying the caller's trace into the thread that runs it.
//! - `prof_count!("repaint.ws")`: one more of a counted event.
//! - `prof_only! { ... }`: statements that exist only in a dev-profile build.
//! - `prof_cause!("anim.cat")`: what asked the window for its next frame (GPUI only).
#![allow(unused_macros)]

macro_rules! prof {
    ($name:literal) => {
        #[cfg(feature = "dev-profile")]
        let _bp_prof_span = { static S: bp_prof::Site = bp_prof::Site::new($name, file!(), line!(), module_path!()); bp_prof::Span::enter(&S) };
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
/// `prof_cause!("anim.cat")`: what asked for the next frame (the report's repaint attribution: a runaway animation shows up by name).
macro_rules! prof_cause {
    ($name:literal) => {
        #[cfg(feature = "dev-profile")]
        { static S: bp_prof::Site = bp_prof::Site::new(concat!("repaint.", $name), file!(), line!(), module_path!()); S.note(); crate::devprof::cause($name); }
    };
}
