//! The performance overlay (Ctrl+Shift+H): the last few seconds of the window's work, ported from the Bend client's Hud (src/core/perf.bend on the tag `main-bend-final`).
//! Hidden, the state is `None`: `mark` builds no element, no input listener exists, and each hook is one relaxed load of `ON`. Nothing is measured before the key is pressed.
//! Up, it refreshes with the frames the window draws anyway and asks for none (no repaint loop), so an idle window keeps showing its last busy moment.
//!
//! GPUI has no frame timing of its own, so a frame's steps come from what can be hooked: `render` starts it (build), the first mark's prepaint ends layout, the marks split
//! prepaint and paint by region, and a `cx.defer` from `render` runs in the same effect flush as `window.present()`, after it, so it ends the frame. The GPU may still be working then.
use crate::{art, hub::Timing, theme};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::{BTreeMap, VecDeque}, sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, time::{Duration, Instant}};

/// How far back the overlay looks.
pub const SPAN_MS: f64 = 5000.0;
/// The text is worked out at most this often, however fast frames come.
pub const REFRESH: Duration = Duration::from_millis(250);
/// Most values a row keeps (a bound on memory, past any display's rate over the span).
const CAP: usize = 2048;
/// An input with no frame within this long changed nothing on screen: it is not charged to a later frame.
const INPUT_MS: f64 = 1000.0;
/// The rows of the table: label, kind, name.
/* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ const TABLE: &[(&str, &str, &str)] = &[("frame", "span", "frame"), (" build", "span", "build"), (" layout", "span", "layout"), (" prepaint", "span", "prepaint"), (" paint", "span", "paint"), (" present", "span", "present"),
    /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ ("input>px", "span", "input"), ("hub>px", "span", "hub"), ("hub rtt", "hub", "rtt"), (" decode", "hub", "decode"), (" merge", "hub", "merge"), (" apply", "hub", "apply")];

static ON: AtomicBool = AtomicBool::new(false);
static WIRE_MSGS: AtomicU64 = AtomicU64::new(0);
static WIRE_BYTES: AtomicU64 = AtomicU64::new(0);
thread_local! { static STATE: RefCell<Option<(Instant, Perf)>> = const { RefCell::new(None) }; }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase { Prepaint, Paint }

/// What a row's values come to.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Stats { pub n: usize, pub sum: f64, pub mean: f64, pub p50: f64, pub p99: f64, pub max: f64 }
impl Stats {
    /// Percentiles are nearest-rank: each is a value that happened.
    pub fn of(mut v: Vec<f64>) -> Stats {
        if v.is_empty() { return Stats::default() }
        v.sort_by(f64::total_cmp);
        let (n, sum) = (v.len(), v.iter().sum::<f64>());
        let rank = |q: f64| v[((q * n as f64).ceil() as usize).clamp(1, n) - 1];
        Stats { n, sum, mean: sum / n as f64, p50: rank(0.5), p99: rank(0.99), max: v[n - 1] }
    }
}

/// Values with the time each happened (ms).
#[derive(Default)]
struct Series(VecDeque<(f64, f64)>);
impl Series {
    fn add(&mut self, t: f64, v: f64) { if self.0.len() == CAP { self.0.pop_front(); } self.0.push_back((t, v)); }
    fn trim(&mut self, cut: f64) { while self.0.front().is_some_and(|x| x.0 < cut) { self.0.pop_front(); } }
    fn stats(&self) -> Stats { Stats::of(self.0.iter().map(|x| x.1).collect()) }
}

/// The frame being drawn: when each step ended (ms), and the marks passed in order.
#[derive(Default)]
struct Frame { start: Option<f64>, built: Option<f64>, prepaints: Vec<(&'static str, f64)>, paints: Vec<(&'static str, f64)> }

/// The process, read at a refresh.
#[derive(Clone, Copy, Default, Debug)]
pub struct Sample { pub cpu_ms: f64, pub rss_mb: Option<f64>, pub peak_mb: f64, pub wire_msgs: u64, pub wire_bytes: u64 }

/// Counters only grow, so a rate over the window is the difference of two readings.
#[derive(Clone, Copy, Default)]
struct Reading { t: f64, cpu_ms: f64, wire_msgs: u64, wire_bytes: u64, events: u64, pictures: u64, deltas: u64 }

#[derive(Default)]
pub struct Perf {
    rows: BTreeMap<(&'static str, &'static str), Series>, frame: Frame, input_at: Option<f64>, hub_at: Option<f64>,
    events: u64, pictures: u64, deltas: u64, readings: VecDeque<Reading>, lines: Vec<SharedString>, next: f64,
}
impl Perf {
    fn add(&mut self, kind: &'static str, name: &'static str, t: f64, v: f64) { self.rows.entry((kind, name)).or_default().add(t, v); }
    fn stats(&self, kind: &str, name: &str) -> Stats { self.rows.iter().find(|((k, n), _)| *k == kind && *n == name).map_or(Stats::default(), |(_, s)| s.stats()) }
    fn frame_start(&mut self, t: f64) { self.frame = Frame { start: Some(t), ..Frame::default() }; }
    fn built(&mut self, t: f64) { self.frame.built = Some(t); }
    fn stamp(&mut self, phase: Phase, name: &'static str, t: f64) { match phase { Phase::Prepaint => self.frame.prepaints.push((name, t)), Phase::Paint => self.frame.paints.push((name, t)) } }
    /// A mark's region runs to the next mark, so the last mark only closes the one before it. A frame that never finished building (a measuring page) is dropped.
    fn frame_end(&mut self, t: f64) {
        let f = std::mem::take(&mut self.frame);
        let (Some(start), Some(built)) = (f.start, f.built) else { return };
        let first = f.prepaints.first().map_or(built, |m| m.1); let pre = f.prepaints.last().map_or(first, |m| m.1); let paint = f.paints.last().map_or(pre, |m| m.1);
        for (name, v) in [("frame", t - start), ("build", built - start), ("layout", first - built), ("prepaint", pre - first), ("paint", paint - pre), ("present", t - paint)] { self.add("span", name, t, v); }
        for (kind, marks) in [("prepaint", &f.prepaints), ("paint", &f.paints)] { for w in marks.windows(2) { self.add(kind, w[0].0, t, w[1].1 - w[0].1); } }
        if let Some(at) = self.input_at.take().filter(|at| t - at <= INPUT_MS) { self.add("span", "input", t, t - at); }
        if let Some(at) = self.hub_at.take() { self.add("span", "hub", t, t - at); }
    }
    /// The first input since the last frame is the one the next frame answers.
    fn input(&mut self, t: f64) { self.input_at.get_or_insert(t); }
    fn event(&mut self, name: &'static str, t: f64, ms: f64) { self.events += 1; self.add("event", name, t, ms); }
    fn picture(&mut self, t: f64, x: &Timing, apply_ms: f64, at: f64) {
        self.pictures += 1; self.deltas += x.delta as u64; self.hub_at.get_or_insert(at);
        for (name, v) in [("rtt", x.rtt_ms), ("decode", x.decode_ms), ("merge", x.process_ms), ("apply", apply_ms)] { self.add("hub", name, t, v); }
    }
    /// The heaviest rows of these kinds by total time, the overlay's own left out.
    fn slowest(&self, kinds: &[&str], k: usize) -> Vec<(String, Stats)> {
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ let mut v: Vec<(String, Stats)> = self.rows.iter().filter(|((kind, name), _)| kinds.contains(kind) && *name != "overlay").map(|((kind, name), s)| (format!("{kind} {name}"), s.stats())).collect();
        v.sort_by(|a, b| b.1.sum.total_cmp(&a.1.sum)); v.truncate(k); v
    }
    /// Drops what left the window, takes a reading and works out the text.
    fn refresh(&mut self, t: f64, s: Sample, key: &str) {
        let cut = t - SPAN_MS;
        self.rows.values_mut().for_each(|r| r.trim(cut)); self.rows.retain(|_, r| !r.0.is_empty());
        self.readings.push_back(Reading { t, cpu_ms: s.cpu_ms, wire_msgs: s.wire_msgs, wire_bytes: s.wire_bytes, events: self.events, pictures: self.pictures, deltas: self.deltas });
        while self.readings.len() > 1 && self.readings[1].t <= cut { self.readings.pop_front(); }
        self.lines = self.text(t, s, key).into_iter().map(SharedString::from).collect();
        self.next = t + REFRESH.as_secs_f64() * 1000.0;
    }
    fn text(&self, t: f64, s: Sample, key: &str) -> Vec<String> {
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ let mem = match s.rss_mb { Some(r) => format!("rss {r:.0} MB  peak {:.0} MB", s.peak_mb), None => format!("peak {:.0} MB", s.peak_mb) };
        let frames = self.stats("span", "frame");
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ if frames.n == 0 { return vec![format!("measuring ({key} hides this)"), mem] }
        let span = t.clamp(1.0, SPAN_MS);
        let (a, b) = (self.readings.front().copied().unwrap_or_default(), self.readings.back().copied().unwrap_or_default());
        let secs = ((b.t - a.t) / 1000.0).max(0.001);
        let rate = |x: u64, y: u64| y.saturating_sub(x) as f64 / secs;
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ let mut l = vec![format!("{:<10}{:>5}{:>7}{:>7}{:>7}{:>7}", format!("last {:.1} s", span / 1000.0), "n", "mean", "p50", "p99", "max")];
        for (label, kind, name) in TABLE {
            let x = self.stats(kind, name);
            l.push(if x.n == 0 { format!("{label:<10}{:>5}", 0) } else { format!("{label:<10}{:>5}{:>7}{:>7}{:>7}{:>7}", x.n, ms(x.mean), ms(x.p50), ms(x.p99), ms(x.max)) });
        }
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ l.push(format!("fps {:.0}  cpu {:.0}%  {mem}", frames.n as f64 * 1000.0 / span, (b.cpu_ms - a.cpu_ms) / (b.t - a.t).max(1.0) * 100.0));
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ l.push(format!("wire {:.0}/s {:.2} MB/s  events {:.0}/s", rate(a.wire_msgs, b.wire_msgs), rate(a.wire_bytes, b.wire_bytes) / 1048576.0, rate(a.events, b.events)));
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ l.push(format!("pictures {:.0}/s  deltas {:.0}/s", rate(a.pictures, b.pictures), rate(a.deltas, b.deltas)));
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ for (title, kinds, k) in [("slowest paints", &["prepaint", "paint"][..], 4), ("slowest events", &["event"][..], 3)] {
            /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ l.push(format!("{title:<22}{:>9}{:>6}", "ms total", "n"));
            for (name, x) in self.slowest(kinds, k) { l.push(format!("{name:<22}{:>9}{:>6}", ms(x.sum), x.n)); }
        }
        let own = self.stats("prepaint", "overlay").sum + self.stats("paint", "overlay").sum + self.stats("span", "refresh").sum;
        /* i18n-ok: developer perf overlay (Ctrl+Shift+H) */ l.push(format!("overlay {} ms/frame", ms(own / frames.n as f64)));
        l
    }
}

fn ms(v: f64) -> String { if v < 10.0 { format!("{v:.2}") } else if v < 100.0 { format!("{v:.1}") } else { format!("{v:.0}") } }
/// Resident memory from /proc/self/status, in MB.
fn rss_of(status: &str) -> Option<f64> { status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.split_whitespace().next()?.parse::<f64>().ok().map(|kb| kb / 1024.0) }
fn sample() -> Sample {
    let (cpu_ms, peak_mb) = crate::plat::usage();
    // no cheap current figure on a Mac: its line gives the peak alone
    let rss_mb = if cfg!(target_os = "linux") { std::fs::read_to_string("/proc/self/status").ok().and_then(|s| rss_of(&s)) } else { None };
    Sample { cpu_ms, rss_mb, peak_mb, wire_msgs: WIRE_MSGS.load(Relaxed), wire_bytes: WIRE_BYTES.load(Relaxed) }
}

/// Whether the overlay is up.
#[inline] pub fn on() -> bool { ON.load(Relaxed) }
/// Whether the frame hooks run: the overlay is up, or this is a dev-profile build (devprof.rs measures every frame). A constant `on()` otherwise.
#[inline] pub fn hooked() -> bool { on() || cfg!(feature = "dev-profile") }
fn with<R>(f: impl FnOnce(&mut Perf, f64) -> R) -> Option<R> { STATE.with(|s| s.borrow_mut().as_mut().map(|(t0, p)| { let t = t0.elapsed().as_secs_f64() * 1000.0; f(p, t) })) }
/// The key: up from empty, or down with everything measured dropped. Answers whether it is up now.
pub fn toggle() -> bool {
    let up = !on(); STATE.with(|s| *s.borrow_mut() = up.then(|| (Instant::now(), Perf::default()))); ON.store(up, Relaxed); up
}
/// A frame from the hub (the one hook off the window's thread).
#[inline] pub fn wire(bytes: usize) { prof_only! { crate::devprof::wire(bytes); } if on() { WIRE_MSGS.fetch_add(1, Relaxed); WIRE_BYTES.fetch_add(bytes as u64, Relaxed); } }
pub fn frame_start() { prof_only! { crate::devprof::frame_start(); } with(|p, t| p.frame_start(t)); }
pub fn built() { prof_only! { crate::devprof::built(); } with(|p, t| p.built(t)); }
pub fn frame_end() { prof_only! { crate::devprof::frame_end(); } with(|p, t| p.frame_end(t)); }
fn stamp(phase: Phase, name: &'static str) { prof_only! { crate::devprof::stamp(phase == Phase::Paint, name); } with(|p, t| p.stamp(phase, name, t)); }
#[cfg(feature = "dev-profile")]
pub fn stamp_pub(paint: bool, name: &'static str) { stamp(if paint { Phase::Paint } else { Phase::Prepaint }, name) }
/// A hub event handled, which took from `t0` to now.
#[cfg_attr(feature = "dev-profile", track_caller)]
pub fn event(name: &'static str, t0: Instant) { prof_only! { crate::devprof::event(name, t0, std::panic::Location::caller()); } with(|p, t| p.event(name, t, t0.elapsed().as_secs_f64() * 1000.0)); }
/// A picture applied: where its time went, and when the hub's frame arrived (hub>px counts from there, the wait for the window's thread included).
pub fn picture(x: &Timing, apply_ms: f64) { prof_only! { crate::devprof::picture(x, apply_ms); } with(|p, t| p.picture(t, x, apply_ms, x.at.map_or(t, |i| t - i.elapsed().as_secs_f64() * 1000.0))); }
/// The overlay's text, for the script's `{"read":"perf"}`.
pub fn lines() -> Option<Vec<String>> { with(|p, _| p.lines.iter().map(|l| l.to_string()).collect()) }

/// A region starts here: nothing at all while the overlay is hidden.
#[cfg_attr(feature = "dev-profile", track_caller)]
pub fn mark(name: &'static str) -> Option<AnyElement> {
    prof_only! { crate::devprof::panel_site(name, std::panic::Location::caller()); }
    hooked().then(|| canvas(move |_, _, _| stamp(Phase::Prepaint, name), move |_, _, _, _| stamp(Phase::Paint, name)).absolute().size_0().into_any_element())
}
/// What a dev-profile build draws over the window every frame: the input probe (unless the overlay, which has its own, is up) and the HUD when it is on. Nothing otherwise.
#[cfg(feature = "dev-profile")]
pub fn dev_elements(light: bool) -> Vec<AnyElement> { let mut v: Vec<AnyElement> = crate::devprof::hud(light).into_iter().collect(); if !on() { v.push(crate::devprof::probe()) } v }
#[cfg(not(feature = "dev-profile"))]
#[inline] pub fn dev_elements(_light: bool) -> [AnyElement; 0] { [] }
/// The overlay: top right, over everything, with no hit regions (a press goes through to what is under it). Its last element closes the last region and listens for input
/// (only while painted, so hidden there is no listener), in the capture phase so the time starts before anything handles the event.
pub fn overlay(light: bool, key: &str) -> AnyElement {
    let t0 = Instant::now();
    let lines = with(|p, t| { if t >= p.next { p.refresh(t, sample(), key); } p.lines.clone() }).unwrap_or_default();
    with(|p, t| p.add("span", "refresh", t, t0.elapsed().as_secs_f64() * 1000.0));
    let c = |n: &str| theme::color(light, n);
    let end = canvas(|_, _, _| stamp(Phase::Prepaint, "end"), |_, _, window, _| {
        stamp(Phase::Paint, "end");
        window.on_mouse_event(|_: &MouseDownEvent, phase, _, _| if phase == DispatchPhase::Capture { with(|p, t| p.input(t)); });
        window.on_mouse_event(|_: &ScrollWheelEvent, phase, _, _| if phase == DispatchPhase::Capture { with(|p, t| p.input(t)); });
        window.on_key_event(|_: &KeyDownEvent, phase, _, _| if phase == DispatchPhase::Capture { with(|p, t| p.input(t)); });
        prof_only! {
            window.on_mouse_event(|_: &MouseDownEvent, phase, _, _| if phase == DispatchPhase::Capture { crate::devprof::input("mouse") });
            window.on_mouse_event(|_: &ScrollWheelEvent, phase, _, _| if phase == DispatchPhase::Capture { crate::devprof::input("scroll") });
            window.on_key_event(|_: &KeyDownEvent, phase, _, _| if phase == DispatchPhase::Capture { crate::devprof::input("key") });
        }
    }).absolute().size_0();
    deferred(div().absolute().top(px(60.)).right(px(84.)).px_2().py_1().bg(c("raise")).border_1().border_color(c("line")).text_color(c("text")).text_size(crate::scale::tpx(11.)).line_height(crate::scale::tpx(15.)).font(art::mono_font()).whitespace_nowrap()
        .children(mark("overlay")).children(lines.into_iter().map(|l| div().child(l))).child(end)).with_priority(1000).into_any_element()
}

