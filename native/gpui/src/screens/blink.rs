//! The text cursor's blink, one rule for every text box. The caret is solid while typing (a moment after the last edit), then follows
//! the platform's blink period (on for the first half, off for the second); a period of 0 means the platform turned blinking off.
//! A repaint is asked only at the next phase change while a caret is shown: nothing repaints when no box has focus, nor once nothing was done
//! in the box for the platform's blink time-out: the caret then stays on, and blinks again from the next key, click or focus.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The default full period (on + off), what GTK and most desktops use.
pub const DEFAULT_MS: u64 = 1200;
/// The default time-out: GTK's 10 s. A frame draws the whole window, so a caret that blinks at nobody costs as much as one that is read.
pub const DEFAULT_STOP_MS: u64 = 10_000;

/// When and how long the caret blinks: the full period (0 = never blinks, always shown), and how long after the last thing done in the box it goes on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule { pub period_ms: u64, pub stop_ms: u64 }
impl Rule {
    /// The caret is at rest: shown, whatever half the time-out fell in. It rests from the first whole period after the time-out, so the last blink
    /// is as long as the others.
    fn rests(self, elapsed_ms: u64) -> bool { self.period_ms == 0 || elapsed_ms >= self.stop_ms.div_ceil(self.period_ms).saturating_mul(self.period_ms) }
    /// Whether the caret shows `elapsed_ms` after the last edit, move, click or focus.
    pub fn visible(self, elapsed_ms: u64) -> bool { self.rests(elapsed_ms) || (elapsed_ms % self.period_ms) < self.period_ms / 2 }
    /// Milliseconds until the phase changes next (at least 1); None when it changes no more.
    pub fn next_change(self, elapsed_ms: u64) -> Option<u64> { 
        if self.rests(elapsed_ms) { return None }
        let (half, at) = (self.period_ms / 2, elapsed_ms % self.period_ms);
        Some(if at < half { half - at } else { self.period_ms - at })
    }
    /// GNOME's own, from `gsettings list-recursively org.gnome.desktop.interface`: `cursor-blink`, `cursor-blink-time` (ms), `cursor-blink-timeout` (s).
    #[cfg(any(target_os = "linux", test))]
    fn gnome(listing: &str) -> Self {
        let get = |key: &str| listing.lines().find_map(|l| { let mut w = l.split_whitespace().skip(1); (w.next() == Some(key)).then(|| w.last().unwrap_or("")) });
        let num = |key: &str| get(key).and_then(|v| v.parse::<u64>().ok());
        Rule {
            period_ms: if get("cursor-blink") == Some("false") { 0 } else { num("cursor-blink-time").filter(|t| (200..=5000).contains(t)).unwrap_or(DEFAULT_MS) },
            stop_ms: num("cursor-blink-timeout").filter(|s| *s > 0).map_or(DEFAULT_STOP_MS, |s| s.saturating_mul(1000)),
        }
    }
}

/// The platform's rule: `BACKPLANE_GPUI_BLINK_MS` and `BACKPLANE_GPUI_BLINK_STOP_MS` first (tests), then GNOME's, else the defaults. Read once.
pub fn rule() -> Rule {
    static R: OnceLock<Rule> = OnceLock::new();
    *R.get_or_init(|| {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok());
        let (period, stop) = (env("BACKPLANE_GPUI_BLINK_MS"), env("BACKPLANE_GPUI_BLINK_STOP_MS")); // i18n-ok: environment variables
        #[cfg(target_os = "linux")]
        let system = if period.is_some() { Rule::gnome("") } else {
            Rule::gnome(&std::process::Command::new("gsettings").args(["list-recursively", "org.gnome.desktop.interface"]).output().ok()
                .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
        };
        #[cfg(not(target_os = "linux"))]
        let system = Rule { period_ms: DEFAULT_MS, stop_ms: DEFAULT_STOP_MS };
        Rule { period_ms: period.unwrap_or(system.period_ms), stop_ms: stop.unwrap_or(system.stop_ms) }
    })
}

/// How often a window of ours came to the front: the box with the focus blinks again, also when no frame was drawn while the window was away.
static FRONT: AtomicU64 = AtomicU64::new(0);
pub fn window_front() { FRONT.fetch_add(1, Ordering::Relaxed); }

/// Per text box: when something was last done in it (an edit, a caret move, a click, focus), which restarts the solid phase and the time-out.
#[derive(Clone, Debug)]
pub struct Blink { since: Instant, sig: u64, focused: bool, front: u64, pub pending: bool }
impl Default for Blink { fn default() -> Self { Self { since: Instant::now(), sig: 0, focused: false, front: 0, pending: false } } }
impl Blink {
    /// A key or a click, also one that changed nothing (Left at the text's start).
    pub fn wake(&mut self) { self.since = Instant::now(); }
    /// Called each paint, before the caret is drawn, with a signature of the box's state (text and selection): a change, or the focus come back, makes the
    /// caret solid again. A paint for any other reason (a reply arriving) leaves a caret at rest as it is.
    pub fn seen(&mut self, sig: u64, focused: bool) {
        let front = FRONT.load(Ordering::Relaxed);
        if (sig, focused, front) != (self.sig, self.focused, self.front) || !focused { (self.sig, self.focused, self.front) = (sig, focused, front); self.wake(); }
    }
    pub fn elapsed_ms(&self) -> u64 { self.since.elapsed().as_millis() as u64 }
    pub fn shown(&self) -> bool { rule().visible(self.elapsed_ms()) }
    pub fn wait(&self) -> Option<Duration> { rule().next_change(self.elapsed_ms()).map(Duration::from_millis) }
}
/// A cheap signature of a box's text and selection.
pub fn sig(text: &str, head: usize, anchor: usize) -> u64 { let mut h: u64 = 1469598103934665603; for b in text.bytes().rev().take(64) { h = (h ^ b as u64).wrapping_mul(1099511628211); } h ^ ((text.len() as u64) << 20) ^ ((head as u64) << 40) ^ ((anchor as u64) << 8) }

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// Followed from wake-up to wake-up as the box does: the waits end, and what stays is a caret that shows, whichever half the time-out falls in.
    #[test] fn the_blink_ends_and_the_caret_rests_shown() {
        for (period_ms, stop_ms) in [(1200, 10_000), (1200, 9_700), (1200, 10_300), (1200, 10_800), (1060, 5_000), (200, 1), (5000, 1000), (333, 1000)] {
            let r = Rule { period_ms, stop_ms };
            let (mut t, mut wakes) = (0, 0);
            while let Some(w) = r.next_change(t) { t += w; wakes += 1; assert!(wakes < 100, "{r:?} never ends"); }
            assert!(t >= stop_ms && t < stop_ms + period_ms + 2, "{r:?} ends at {t}");
            assert!((t..t + 3 * period_ms).all(|t| r.visible(t) && r.next_change(t).is_none()), "{r:?} at rest");
            assert!(!r.visible(period_ms / 2) && r.visible(0), "{r:?} blinks before that");
        }
        let off = Rule { period_ms: 0, stop_ms: 10_000 };
        assert!(off.visible(700) && off.next_change(0).is_none(), "blinking turned off stays off");
    }

    #[test] fn gnomes_settings_go_first() {
        let list = |blink, time, stop| format!("org.gnome.desktop.interface cursor-blink {blink}\norg.gnome.desktop.interface cursor-blink-time {time}\norg.gnome.desktop.interface cursor-blink-timeout {stop}\n");
        assert_eq!(Rule::gnome(&list("true", 1000, 20)), Rule { period_ms: 1000, stop_ms: 20_000 });
        assert_eq!(Rule::gnome(&list("false", 1200, 10)).period_ms, 0);
        assert_eq!(Rule::gnome(&list("true", 7, 0)), Rule::gnome(""), "values out of range are the defaults");
        assert_eq!(Rule::gnome("no such schema"), Rule { period_ms: DEFAULT_MS, stop_ms: DEFAULT_STOP_MS });
        assert!(Rule::gnome(&list("true", 1200, 2147483647)).next_change(3_600_000).is_some(), "a person who set it to blink for ever keeps that");
    }

    #[cfg(target_os = "linux")] // windows that draw nowhere are the Linux client's
    #[test] fn a_box_left_alone_asks_for_no_frame() {
        let o = crate::screens::size_matrix::child("screens::blink::tests::box_in_a_window", &crate::tmp::dir("blink-home"))
            .env("BACKPLANE_GPUI_BLINK_MS", "200").env("BACKPLANE_GPUI_BLINK_STOP_MS", "900").output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    /// A real text box, blinking every 200 ms and resting after 1 s, drawn every few ms as if a reply were arriving over it.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: a_box_left_alone_asks_for_no_frame runs it in a home of its own"]
    fn box_in_a_window() {
        use crate::screens::composer::Composer;
        use gpui::*;
        use std::{cell::Cell, rc::Rc};
        gpui::enable_headless_windows();
        Application::headless().run(|cx| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(100.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |w, cx| {
                let c = cx.new(Composer::new); c.focus_handle(cx).focus(w); c
            }).unwrap();
            cx.spawn(async move |cx| {
                let n = Rc::new(Cell::new(0));
                let c = n.clone();
                window.update(cx, |_, _, cx| cx.observe_self(move |_, _| c.set(c.get() + 1)).detach()).unwrap();
                let any: AnyWindowHandle = window.into();
                // draws for `ms`: (frames the box asked for, draws that showed no caret)
                let watch = async |ms: u64, cx: &mut AsyncApp| {
                    let (t, n0, mut hidden) = (Instant::now(), n.get(), 0);
                    while t.elapsed() < Duration::from_millis(ms) {
                        any.update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                        hidden += window.update(cx, |i, _, _| !i.blink_shown()).unwrap() as usize;
                        cx.background_executor().timer(Duration::from_millis(5)).await;
                    }
                    (n.get() - n0, hidden)
                };
                let (asked, hidden) = watch(700, cx).await;
                assert!(asked >= 3 && hidden > 0, "it blinks while the person is there: {asked} {hidden}");
                watch(800, cx).await;
                assert_eq!(watch(800, cx).await, (0, 0), "left alone: no wake-up, and never without its caret");
                window.update(cx, |i, _, cx| i.caret(-1, cx)).unwrap(); // Left in an empty box: nothing changes
                let (asked, hidden) = watch(700, cx).await;
                assert!(asked >= 3 && hidden > 0, "a key makes it blink again: {asked} {hidden}");
                watch(800, cx).await;
                window_front();
                let (asked, _) = watch(700, cx).await;
                assert!(asked >= 3, "and so does its window come to the front: {asked}");
                window.update(cx, |_, w, _| w.blur()).unwrap();
                watch(300, cx).await;
                assert_eq!(watch(500, cx).await.0, 0, "no focus: no wake-up");
                window.update(cx, |i, w, cx| i.focus_handle(cx).focus(w)).unwrap();
                let (asked, hidden) = watch(700, cx).await;
                assert!(asked >= 3 && hidden > 0, "and the focus come back: {asked} {hidden}");
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }
}
