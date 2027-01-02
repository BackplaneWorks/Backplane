//! bp-prof: Backplane's developer-only profiler (feature `dev-profile` of backplane-hub and backplane-gpui; docs/DEV-PROFILE.md).
//!
//! Nothing here is linked into a default, nightly or release build: both apps take this crate as an *optional* dependency enabled only by
//! `dev-profile`, and their call sites are one-line macros (`prof!`, `prof_lock!`, `prof_trace!`, ...) that expand to nothing without it.
//! CI refuses any binary carrying [`MARKER`] (release.yml, nightly.yml; scripts/check-no-dev-profile.sh).
//!
//! What it measures (all real wall-clock spans, never synthetic):
//! - **spans**: named, per call site (file:line), into per-thread log-linear histograms ([`hist::Hist`]) merged on read: p50/p95/p99/max, count, total.
//! - **traces**: a root (a hub RPC, a GPUI frame, an interaction) collects its nested child spans (same-name siblings coalesced, at most
//!   [`MAX_NODES`] nodes); a root slower than its threshold is kept whole in a bounded ring ([`SLOW_CAP`]) for the report's slowest traces.
//! - **cost**: for each kept trace, what its threads' time went to: processor, run queue, blocked, and page faults that read the disk ([`cost`], Linux).
//! - **locks**: wait (`lock.wait.<name>`) and hold (`lock.hold.<name>`) of every guard taken through `prof_lock!`.
//! - **counters / gauges**: repaint triggers, queue depths, RSS.
//!
//! Snapshots (one JSON line per interval, schema [`SCHEMA`]) go to `<home>/dev-profile/<app>.jsonl`, rotated at [`ROTATE_BYTES`] with
//! [`KEEP_FILES`] kept, so disk use is bounded (~5 x 4 MB per app). [`report`] ranks hotspots and slow traces and diffs commits from them.
pub mod cost;
pub mod hist;
pub mod report;
mod snap;

pub use snap::{start, Config, flush_now, live, live_recent, dir_of, write_external};
use hist::Hist;
use std::{cell::RefCell, collections::HashMap, sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc, Mutex, OnceLock, Weak}, time::Instant};

/// The string CI looks for: a binary that holds it was built with `dev-profile`. Kept alive at run time by [`enabled`].
pub const MARKER: &str = "backplane-dev-profile-enabled";
/// The snapshot/report schema version (bumped on any incompatible change; the bot keys on it).
pub const SCHEMA: u32 = 1;
/// Most nodes one trace keeps (past it, spans fold into the trace's `overflow` totals by name).
pub const MAX_NODES: usize = 256;
/// Slow traces kept in memory between snapshots.
pub const SLOW_CAP: usize = 64;
/// Distinct dynamic names (RPC methods...) interned; past it they count as `<prefix>.other`.
pub const MAX_DYN_NAMES: usize = 2048;
pub const ROTATE_BYTES: u64 = 4 << 20;
pub const KEEP_FILES: usize = 5;

/// Always true in a build that has this crate; reading [`MARKER`] keeps it in the binary so CI can find it.
#[inline(never)]
pub fn enabled() -> bool { std::hint::black_box(MARKER).len() > 0 }

fn epoch() -> Instant { static E: OnceLock<Instant> = OnceLock::new(); *E.get_or_init(Instant::now) }
fn ns_since(t: Instant) -> u64 { t.saturating_duration_since(epoch()).as_nanos() as u64 }

// ------------------------------------------------------------------------------------------------ call sites

/// One instrumented call site (made by the apps' macros as a `static`): its stable span name and where it is.
pub struct Site { pub name: &'static str, pub file: &'static str, pub line: u32, pub module: &'static str, seen: AtomicBool }
impl Site {
    pub const fn new(name: &'static str, file: &'static str, line: u32, module: &'static str) -> Site { Site { name, file, line, module, seen: AtomicBool::new(false) } }
    #[inline]
    pub fn note(&'static self) { if !self.seen.load(Relaxed) { self.seen.store(true, Relaxed); sites().lock().unwrap().entry(self.name).or_insert((self.file, self.line, self.module)); } }
}
type SiteMap = HashMap<&'static str, (&'static str, u32, &'static str)>;
fn sites() -> &'static Mutex<SiteMap> { static S: OnceLock<Mutex<SiteMap>> = OnceLock::new(); S.get_or_init(Default::default) }
pub(crate) fn site_of(name: &str) -> Option<(&'static str, u32, &'static str)> { sites().lock().unwrap().get(name).copied() }
/// Registers where a dynamic name is measured (the first site wins).
pub fn note_site(name: &'static str, file: &'static str, line: u32, module: &'static str) { sites().lock().unwrap().entry(name).or_insert((file, line, module)); }

/// A dynamic name (`rpc.view.update`) as a `&'static str`: interned once, bounded ([`MAX_DYN_NAMES`]); a name past the bound, too long, or not
/// a plain dotted identifier becomes `<prefix>.other`, so a client cannot grow the profiler's memory.
pub fn intern(prefix: &'static str, s: &str) -> &'static str {
    static I: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut m = I.get_or_init(Default::default).lock().unwrap();
    let ok = !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b));
    let key = if ok { format!("{prefix}.{s}") } else { format!("{prefix}.other") };
    if let Some(v) = m.get(&key) { return v }
    if m.len() >= MAX_DYN_NAMES { let o = format!("{prefix}.other"); if let Some(v) = m.get(&o) { return v } let v: &'static str = Box::leak(o.clone().into_boxed_str()); m.insert(o, v); return v }
    let v: &'static str = Box::leak(key.clone().into_boxed_str()); m.insert(key, v); v
}

// ------------------------------------------------------------------------------------------------ per-thread aggregation

#[derive(Default)]
pub(crate) struct Local { pub hists: HashMap<&'static str, Hist>, pub counters: HashMap<&'static str, u64> }
impl Local {
    pub(crate) fn absorb(&mut self, o: Local) {
        for (k, h) in o.hists { match self.hists.get_mut(k) { Some(x) => x.merge(&h), None => { self.hists.insert(k, h); } } }
        for (k, c) in o.counters { *self.counters.entry(k).or_insert(0) += c }
    }
}
struct Slot(Arc<Mutex<Local>>);
impl Drop for Slot { fn drop(&mut self) { let l = std::mem::take(&mut *self.0.lock().unwrap()); retired().lock().unwrap().absorb(l); } }
thread_local! { static LOCAL: Slot = { let a = Arc::new(Mutex::new(Local::default())); locals().lock().unwrap().push(Arc::downgrade(&a)); Slot(a) }; }
fn locals() -> &'static Mutex<Vec<Weak<Mutex<Local>>>> { static L: OnceLock<Mutex<Vec<Weak<Mutex<Local>>>>> = OnceLock::new(); L.get_or_init(Default::default) }
/// What threads that ended had not handed over yet.
fn retired() -> &'static Mutex<Local> { static R: OnceLock<Mutex<Local>> = OnceLock::new(); R.get_or_init(Default::default) }
/// Every thread's values since the last drain, taken (the threads keep recording into empty maps).
pub(crate) fn drain() -> Local {
    let mut out = std::mem::take(&mut *retired().lock().unwrap());
    let mut l = locals().lock().unwrap(); l.retain(|w| w.strong_count() > 0);
    for w in l.iter() { if let Some(a) = w.upgrade() { let x = std::mem::take(&mut *a.lock().unwrap()); out.absorb(x) } }
    out
}
fn with_local(f: impl FnOnce(&mut Local)) {
    let mut f = Some(f);
    let _ = LOCAL.try_with(|s| if let Some(f) = f.take() { f(&mut s.0.lock().unwrap()) });
    if let Some(f) = f { f(&mut retired().lock().unwrap()) } // a thread being torn down
}

/// One measured duration under `name`.
#[inline]
pub fn record(name: &'static str, ns: u64) { with_local(|l| match l.hists.get_mut(name) { Some(h) => h.add(ns), None => { let mut h = Hist::default(); h.add(ns); l.hists.insert(name, h); } }) }
/// `n` more of a counted event (`repaint.ws`, `ws.picture`...).
#[inline]
pub fn count(name: &'static str, n: u64) { with_local(|l| *l.counters.entry(name).or_insert(0) += n) }
/// A level (queue depth, bytes): its last and highest value are kept.
pub fn gauge(name: &'static str, v: f64) { let mut g = gauges().lock().unwrap(); let e = g.entry(name).or_insert((v, v)); e.0 = v; if v > e.1 { e.1 = v } }
pub(crate) fn gauges() -> &'static Mutex<HashMap<&'static str, (f64, f64)>> { static G: OnceLock<Mutex<HashMap<&'static str, (f64, f64)>>> = OnceLock::new(); G.get_or_init(Default::default) }

// ------------------------------------------------------------------------------------------------ traces

#[derive(Clone, Debug)]
pub struct Node { pub name: &'static str, pub parent: i32, pub start_ns: u64, pub dur_ns: u64, pub n: u32, open: bool }
pub struct Trace { pub name: &'static str, t0: u64, pub nodes: Vec<Node>, stack: Vec<u32>, pub overflow: HashMap<&'static str, (u64, u64)>, pub note: String, cost: Option<cost::Cost> }
impl Trace {
    fn new(name: &'static str, t0: u64) -> Trace { Trace { name, t0, nodes: Vec::new(), stack: Vec::new(), overflow: HashMap::new(), note: String::new(), cost: None } }
    fn open(&mut self, name: &'static str, at: u64) -> Option<u32> {
        let parent = self.stack.last().map_or(-1, |p| *p as i32);
        // a sibling of the same name right before (a loop of store reads): one node, counted
        if let Some((i, last)) = self.nodes.iter_mut().enumerate().rev().find(|(_, n)| n.parent == parent) {
            if last.name == name && !last.open { last.open = true; last.n += 1; let i = i as u32; self.stack.push(i); return Some(i | 1 << 31) }
            let _ = i;
        }
        if self.nodes.len() >= MAX_NODES { return None }
        self.nodes.push(Node { name, parent, start_ns: at.saturating_sub(self.t0), dur_ns: 0, n: 1, open: true });
        let i = (self.nodes.len() - 1) as u32; self.stack.push(i); Some(i)
    }
    fn open_names(&self) -> Vec<&'static str> { self.stack.iter().rev().filter_map(|i| self.nodes.get(*i as usize)).map(|n| n.name).chain([self.name]).collect() }
    fn close(&mut self, id: u32, dur: u64) {
        let i = id & !(1 << 31);
        if let Some(p) = self.stack.iter().rposition(|x| *x == i) { self.stack.remove(p); }
        if let Some(n) = self.nodes.get_mut(i as usize) { n.dur_ns += dur; n.open = false; }
    }
    /// Top-level nodes that started inside one of the `phases` (top-level nodes too) become its children: a frame's panel spans under the
    /// prepaint or paint they ran in, the views built during layout under layout.
    pub fn regroup(&mut self, phases: &[&str]) {
        let ph: Vec<(usize, u64, u64)> = self.nodes.iter().enumerate().filter(|(_, n)| n.parent == -1 && !n.open && phases.contains(&n.name)).map(|(i, n)| (i, n.start_ns, n.start_ns + n.dur_ns)).collect();
        for (i, n) in self.nodes.iter_mut().enumerate() {
            if n.parent != -1 || n.open || phases.contains(&n.name) { continue }
            if let Some(p) = ph.iter().find(|p| p.0 != i && n.start_ns >= p.1 && n.start_ns < p.2) { n.parent = p.0 as i32 }
        }
    }
    fn fold(&mut self, name: &'static str, dur: u64) { let e = self.overflow.entry(name).or_insert((0, 0)); e.0 += 1; e.1 += dur; }
    /// A finished child measured elsewhere (an input's wait before this frame, a hub reply's round trip) under the current parent.
    pub fn add_done(&mut self, name: &'static str, start: Instant, dur_ns: u64) {
        let at = ns_since(start);
        match self.open(name, at) { Some(id) => self.close(id, dur_ns), None => self.fold(name, dur_ns) }
    }
}
type Cur = Option<Arc<Mutex<Trace>>>;
thread_local! { static CURRENT: RefCell<Cur> = const { RefCell::new(None) }; }
fn current() -> Cur { CURRENT.try_with(|c| c.borrow().clone()).ok().flatten() }
fn set_current(t: Cur) -> Cur { CURRENT.try_with(|c| std::mem::replace(&mut *c.borrow_mut(), t)).ok().flatten() }
/// A trace current on this thread from [`Stretch::begin`] to [`Stretch::end`], which puts back the one before it and adds what the stretch cost.
struct Stretch { prev: Cur, t: Cur, from: Option<cost::Cost> }
impl Stretch {
    fn begin(t: Cur) -> Stretch {
        let prev = set_current(t.clone());
        // the same trace already current here (work carried into the thread it came from): the outer stretch counts it
        let t = t.filter(|t| !prev.as_ref().is_some_and(|p| Arc::ptr_eq(p, t)));
        let from = t.as_ref().and_then(|_| cost::now()); Stretch { prev, t, from }
    }
    fn end(self) {
        if let (Some(t), Some(c)) = (&self.t, cost::since(self.from)) { t.lock().unwrap().cost.get_or_insert_default().add(c) }
        set_current(self.prev);
    }
}

/// A finished trace kept because it was slow.
#[derive(Clone, Debug)]
pub struct Slow { pub name: &'static str, pub at_ms: u64, pub dur_ns: u64, pub nodes: Vec<Node>, pub overflow: Vec<(&'static str, u64, u64)>, pub note: String, pub cost: Option<cost::Cost> }
pub(crate) fn slow_ring() -> &'static Mutex<std::collections::VecDeque<Slow>> { static S: OnceLock<Mutex<std::collections::VecDeque<Slow>>> = OnceLock::new(); S.get_or_init(Default::default) }

/// The threshold over which a root is kept whole (ms): `frame*` 16.6, `rpc.*` 25, `interact.*` 50, otherwise 25; `BACKPLANE_DEV_PROFILE_SLOW_MS`
/// overrides per prefix (`rpc=10,frame=8,*=20`).
pub fn slow_ms(name: &str) -> f64 {
    let o = slow_overrides().lock().unwrap();
    let pre = name.split('.').next().unwrap_or(name);
    if let Some((_, v)) = o.iter().find(|(k, _)| k == pre).or_else(|| o.iter().find(|(k, _)| k == "*")) { return *v }
    budget_ms(name)
}
fn slow_overrides() -> &'static Mutex<Vec<(String, f64)>> {
    static O: OnceLock<Mutex<Vec<(String, f64)>>> = OnceLock::new();
    O.get_or_init(|| Mutex::new(std::env::var("BACKPLANE_DEV_PROFILE_SLOW_MS").unwrap_or_default().split(',').filter_map(|kv| { let (k, v) = kv.split_once('=')?; Some((k.trim().to_string(), v.trim().parse().ok()?)) }).collect()))
}
/// Sets the slow-trace threshold for a name prefix (`rpc`, `frame`, `*`) at run time (the HUD, tests).
pub fn set_slow_ms(prefix: &str, ms: f64) { let mut o = slow_overrides().lock().unwrap(); o.retain(|(k, _)| k != prefix); o.push((prefix.to_string(), ms)); }
/// A span that is waiting (for vsync and the compositor, the hub, a queue), not working: kept apart from the hotspots, never "over budget".
pub fn is_wait(name: &str) -> bool { [".present", ".wait", ".queue", ".apply_to_frame", ".input_to_frame"].iter().any(|s| name.ends_with(s)) }
/// The latency budget a span is judged against (the report's `% of budget`).
pub fn budget_ms(name: &str) -> f64 {
    match name.split('.').next().unwrap_or("") {
        "frame" | "panel" | "paint" | "layout" => 16.6, "interact" => 50.0, "rpc" | "present" => 25.0, "lock" => 5.0, "commit" | "io" => 10.0, "ws" => 4.0, _ => 25.0,
    }
}

fn finish(t: Arc<Mutex<Trace>>, end: u64) {
    let mut g = t.lock().unwrap();
    let dur = end.saturating_sub(g.t0);
    if (dur as f64) / 1e6 < slow_ms(g.name) { return }
    let mut nodes = std::mem::take(&mut g.nodes); for n in nodes.iter_mut() { if n.open { n.dur_ns = end.saturating_sub(g.t0 + n.start_ns); n.open = false } }
    let s = Slow { name: g.name, at_ms: now_ms(), dur_ns: dur, nodes, overflow: g.overflow.iter().map(|(k, (c, d))| (*k, *c, *d)).collect(), note: std::mem::take(&mut g.note), cost: g.cost };
    let mut r = slow_ring().lock().unwrap(); if r.len() >= SLOW_CAP { r.pop_front(); } r.push_back(s);
}
pub fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) }

// ------------------------------------------------------------------------------------------------ spans

/// A running span: recorded under its name when dropped, and a child node of the trace running on this thread, if any.
pub struct Span { name: &'static str, t0: Instant, node: Option<(Arc<Mutex<Trace>>, u32)> }
impl Span {
    #[inline]
    pub fn enter(site: &'static Site) -> Span { site.note(); Span::named(site.name) }
    #[inline]
    pub fn named(name: &'static str) -> Span {
        let t0 = Instant::now();
        let node = current().and_then(|t| { let id = t.lock().unwrap().open(name, ns_since(t0)); match id { Some(id) => Some((t, id)), None => { None } } });
        Span { name, t0, node }
    }
}
impl Drop for Span {
    fn drop(&mut self) {
        let ns = self.t0.elapsed().as_nanos() as u64; record(self.name, ns);
        match self.node.take() { Some((t, id)) => t.lock().unwrap().close(id, ns), None => if let Some(t) = current() { t.lock().unwrap().fold(self.name, ns) } }
    }
}

/// A root on this thread (a frame): the spans under it until [`end_trace`] form its tree. A root opened while another runs is a child span of it.
pub fn begin_trace(name: &'static str) -> TraceGuard { TraceGuard::new(name) }
pub struct TraceGuard { root: Option<(Arc<Mutex<Trace>>, Stretch, Instant)>, child: Option<Span> }
impl TraceGuard {
    fn new(name: &'static str) -> TraceGuard {
        if current().is_some() { return TraceGuard { root: None, child: Some(Span::named(name)) } }
        let t0 = Instant::now(); let t = Arc::new(Mutex::new(Trace::new(name, ns_since(t0))));
        let on = Stretch::begin(Some(t.clone())); TraceGuard { root: Some((t, on, t0)), child: None }
    }
    /// Notes a fact about this trace (what triggered it), shown with it in the report.
    pub fn note(&self, s: &str) { if let Some((t, _, _)) = &self.root { let mut g = t.lock().unwrap(); if g.note.len() < 200 { if !g.note.is_empty() { g.note.push_str("; ") } g.note.push_str(s) } } }
}
impl Drop for TraceGuard {
    fn drop(&mut self) {
        drop(self.child.take());
        if let Some((t, on, t0)) = self.root.take() {
            on.end(); let name = t.lock().unwrap().name; let end = Instant::now();
            record(name, end.duration_since(t0).as_nanos() as u64); finish(t, ns_since(end));
        }
    }
}
/// Adds a child measured elsewhere to the trace running here (e.g. an input event's queueing before the frame that painted it).
pub fn add_done(name: &'static str, start: Instant, dur_ns: u64) { record(name, dur_ns); if let Some(t) = current() { t.lock().unwrap().add_done(name, start, dur_ns) } }
/// Regroups the trace running here ([`Trace::regroup`]).
pub fn regroup(phases: &[&str]) { if let Some(t) = current() { t.lock().unwrap().regroup(phases) } }
/// Notes a fact on the trace running here.
pub fn note(s: &str) { if let Some(t) = current() { let mut g = t.lock().unwrap(); if g.note.len() < 200 { if !g.note.is_empty() { g.note.push_str("; ") } g.note.push_str(s) } } }

/// A trace measured piecewise (an interaction: input, hub round trip, the frame that painted it), recorded as if it had run as one:
/// its total under `name`, each part as a child node (and under its own name), and kept whole when slow.
pub fn record_trace(name: &'static str, t0: Instant, t1: Instant, parts: &[(&'static str, Instant, std::time::Duration)], note: &str) {
    let dur = t1.saturating_duration_since(t0).as_nanos() as u64; record(name, dur);
    let mut t = Trace::new(name, ns_since(t0)); t.note = note.chars().take(200).collect();
    for (n, at, d) in parts { let d = d.as_nanos() as u64; record(n, d); t.add_done(n, *at, d) }
    finish(Arc::new(Mutex::new(t)), ns_since(t1));
}
/// The trace running on this thread, to carry into work it hands to another thread and waits for (`spawn_blocking`).
#[derive(Clone)]
pub struct Carry(Cur);
pub fn carry() -> Carry { Carry(current()) }
impl Carry {
    /// Runs `f` with the carried trace current, so its spans nest under the caller's.
    pub fn run<R>(self, f: impl FnOnce() -> R) -> R { let on = Stretch::begin(self.0); let r = f(); on.end(); r }
}

/// An async root: the future's spans (on whichever thread polls it) nest under it; it finishes when the future does. Inside another trace it is a child span.
pub struct Traced<F> { inner: F, name: &'static str, st: TState, done: bool }
enum TState { Fresh, Root(Arc<Mutex<Trace>>, Instant), Child(Option<Span>) }
pub fn traced<F: std::future::Future>(name: &'static str, inner: F) -> Traced<F> { Traced { inner, name, st: TState::Fresh, done: false } }
/// A root dropped before it finished (a request whose connection went away): its time so far is still recorded, counted under `trace.cancelled`,
/// and kept whole when slow, noted "cancelled"; the trace is never left current anywhere (it is only current while being polled).
impl<F> Drop for Traced<F> {
    fn drop(&mut self) {
        if self.done { return }
        if let TState::Root(t, t0) = &self.st { count("trace.cancelled", 1); record(self.name, t0.elapsed().as_nanos() as u64); t.lock().unwrap().note.push_str("cancelled"); finish(t.clone(), ns_since(Instant::now())); }
    }
}
impl<F: std::future::Future> std::future::Future for Traced<F> {
    type Output = F::Output;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<F::Output> {
        // SAFETY: `inner` is never moved out of the pinned struct; the other fields are not structurally pinned.
        let this = unsafe { self.get_unchecked_mut() };
        if matches!(this.st, TState::Fresh) {
            this.st = if current().is_some() { TState::Child(Some(Span::named(this.name))) } else { let t0 = Instant::now(); TState::Root(Arc::new(Mutex::new(Trace::new(this.name, ns_since(t0)))), t0) };
        }
        let inner = unsafe { std::pin::Pin::new_unchecked(&mut this.inner) };
        match &mut this.st {
            TState::Root(t, t0) => {
                let on = Stretch::begin(Some(t.clone())); let r = inner.poll(cx); on.end();
                if r.is_ready() { this.done = true; let end = Instant::now(); record(this.name, end.duration_since(*t0).as_nanos() as u64); finish(t.clone(), ns_since(end)); }
                r
            }
            TState::Child(s) => { let r = inner.poll(cx); if r.is_ready() { this.done = true; drop(s.take()) } r }
            TState::Fresh => unreachable!(),
        }
    }
}

// ------------------------------------------------------------------------------------------------ locks

/// The time to take a lock: started before the acquiring expression, turned into a [`Held`] guard when it returns.
pub struct LockTimer { wait: &'static str, hold: &'static str, t0: Instant }
impl LockTimer {
    #[inline]
    pub fn start(wait: &'static str, hold: &'static str) -> LockTimer { LockTimer { wait, hold, t0: Instant::now() } }
    /// As `start`, with the call site noted for both names (the report's file:line).
    #[inline]
    pub fn sited(wait: &'static Site, hold: &'static Site) -> LockTimer { wait.note(); hold.note(); LockTimer::start(wait.name, hold.name) }
    #[inline]
    pub fn acquired<G>(self, g: G) -> Held<G> {
        let now = Instant::now(); let ns = now.duration_since(self.t0).as_nanos() as u64; record(self.wait, ns);
        // a wait long enough to matter is part of the trace's story; an uncontended one would only flood it
        if ns >= 100_000 { if let Some(t) = current() { t.lock().unwrap().add_done(self.wait, self.t0, ns) } }
        Held { timer: HoldTimer { hold: self.hold, t: now, thread: std::thread::current().id() }, g: Some(g) }
    }
}
#[derive(Clone, Copy)]
struct HoldTimer { hold: &'static str, t: Instant, thread: std::thread::ThreadId }

/// A lock held at least this long is also kept with who let it go ([`LongHold`]).
pub const LONG_HOLD_NS: u64 = 50_000_000;
/// The longest holds kept between two snapshots.
const HOLD_CAP: usize = 16;
/// One long hold, and where it was let go: the holder's own, for a guard that lives to the end of its scope.
/// `moved`: let go on another thread than it was taken on, so its holder waited for something in between.
struct LongHold { name: &'static str, at_ms: u64, ns: u64, moved: bool, by: By }
/// The spans open in the thread's trace, innermost first and the trace's own name last; the stack of a thread that is in none.
enum By { Spans(Vec<&'static str>), Stack(std::backtrace::Backtrace) }
impl By { fn names(&self) -> Vec<String> { match self { By::Spans(v) => v.iter().take(6).map(|s| s.to_string()).collect(), By::Stack(b) => own_frames(&b.to_string()) } } }
fn long_holds() -> &'static Mutex<Vec<LongHold>> { static H: Mutex<Vec<LongHold>> = Mutex::new(Vec::new()); &H }
/// Called with the lock let go. A thread in a trace names its holder by the spans open there, which costs nothing: taking its stack reads the
/// program's unwind tables, which a loaded machine has to fetch from disk (some 20 reads, 100 ms and more), and the request would wait for that.
/// Any other thread's stack is taken (only the addresses: `take_long_holds` finds their names), and that time is a span, `prof.hold_stack`.
#[cold]
fn long_hold(name: &'static str, ns: u64, thread: std::thread::ThreadId) {
    let at_ms = now_ms();
    { let h = long_holds().lock().unwrap(); if h.len() >= HOLD_CAP && h.iter().all(|l| l.ns >= ns) { return } } // (it would not be kept)
    let by = match current() {
        Some(t) => By::Spans(t.lock().unwrap().open_names()),
        None => { let _s = Span::named("prof.hold_stack"); By::Stack(std::backtrace::Backtrace::force_capture()) }
    };
    let x = LongHold { name, at_ms, ns, moved: std::thread::current().id() != thread, by };
    let mut h = long_holds().lock().unwrap();
    if h.len() < HOLD_CAP { h.push(x) } else if let Some(least) = h.iter_mut().min_by_key(|l| l.ns).filter(|l| l.ns < ns) { *least = x }
}
/// The long holds since the last call, longest first. Looking the names up is slow: on the snapshot thread, with no lock held.
pub(crate) fn take_long_holds() -> Vec<serde_json::Value> {
    let mut h = std::mem::take(&mut *long_holds().lock().unwrap()); h.sort_by(|a, b| b.ns.cmp(&a.ns));
    h.iter().map(|x| serde_json::json!({"name": x.name, "at_ms": x.at_ms, "dur_ns": x.ns, "moved": x.moved, "by": x.by.names()})).collect()
}
/// The first functions of ours in a printed stack, innermost first. (A build with line tables prints a plain function without its path: `long_hold`; on a Mac also the guard's own `drop` or `drop<…MutexGuard<()>>`; on MSVC `bp_prof::impl$N::drop`.)
fn own_frames(stack: &str) -> Vec<String> {
    const NOT_OURS: [&str; 7] = ["std::", "core::", "alloc::", "tokio::", "std[", "bp_prof::long_hold", "long_hold"];
    let is_msvc_drop = |f: &str| f.strip_prefix("bp_prof::impl$").and_then(|r| r.strip_suffix("::drop")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    stack.lines().filter_map(|l| l.trim().split_once(": ").filter(|(n, _)| n.bytes().all(|b| b.is_ascii_digit())).map(|x| x.1))
        .filter(|f| { let f = f.trim_start_matches('<'); !f.starts_with("_") && !NOT_OURS.iter().any(|p| f.starts_with(p)) && !f.contains("bp_prof::HoldTimer") && !f.contains("bp_prof::Held<") && !is_msvc_drop(f) })
        .skip_while(|f| *f == "drop" || f.starts_with("drop<")).take(6).map(str::to_string).collect()
}
/// A lock guard that records how long it was held when dropped. Derefs to the guard it wraps.
/// The guard goes first, then the time is written down: nothing of the profiler's runs while the lock is held.
pub struct Held<G> { timer: HoldTimer, g: Option<G> }
impl<G> Drop for Held<G> {
    fn drop(&mut self) {
        let Some(g) = self.g.take() else { return }; // (`map` moved it on, with the timer)
        let HoldTimer { hold, t, thread } = self.timer; let ns = t.elapsed().as_nanos() as u64;
        drop(g); record(hold, ns); if ns >= LONG_HOLD_NS { long_hold(hold, ns, thread) }
    }
}
impl<G> Held<G> {
    pub fn inner(&mut self) -> &mut G { self.g.as_mut().expect("held until dropped") }
    /// Transform the wrapped guard (e.g. downgrading a write guard to a read guard) while keeping the same hold timer.
    #[inline]
    pub fn map<H>(mut self, f: impl FnOnce(G) -> H) -> Held<H> { Held { timer: self.timer, g: self.g.take().map(f) } }
}
impl<G: std::ops::Deref> std::ops::Deref for Held<G> { type Target = G::Target; fn deref(&self) -> &G::Target { self.g.as_ref().expect("held until dropped") } }
impl<G: std::ops::DerefMut> std::ops::DerefMut for Held<G> { fn deref_mut(&mut self) -> &mut G::Target { self.g.as_mut().expect("held until dropped") } }

/// Resident memory of this process (bytes), where the platform says it cheaply.
pub fn rss_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")] { let s = std::fs::read_to_string("/proc/self/statm").ok()?; let pages: u64 = s.split_whitespace().nth(1)?.parse().ok()?; return Some(pages * 4096) }
    #[allow(unreachable_code)] None
}

#[cfg(test)]
mod tests {
    use super::*;
    /// drain() takes every thread's values: tests that read it run one at a time
    pub(crate) static SERIAL: Mutex<()> = Mutex::new(());
    #[test] fn async_roots_carry_children_across_polls() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner()); // (a snapshot's test takes the slow roots away)
        set_slow_ms("testroot", 0.0);
        struct Yield(bool);
        impl std::future::Future for Yield { type Output = (); fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<()> { if self.0 { std::task::Poll::Ready(()) } else { self.0 = true; cx.waker().wake_by_ref(); std::task::Poll::Pending } } }
        let fut = traced("testroot.async", async { let _s = Span::named("test.child1"); Yield(false).await; let c = carry(); std::thread::spawn(move || c.run(|| { let _x = Span::named("test.blocking"); })).join().unwrap(); });
        use std::future::Future; let w = std::task::Waker::noop(); let mut cx = std::task::Context::from_waker(&w); let mut f = std::pin::pin!(fut);
        while f.as_mut().poll(&mut cx).is_pending() {}
        let r = slow_ring().lock().unwrap(); let s = r.iter().find(|s| s.name == "testroot.async").unwrap();
        let names: Vec<_> = s.nodes.iter().map(|n| (n.name, n.parent)).collect(); assert_eq!(names, vec![("test.child1", -1), ("test.blocking", 0)]);
    }
    /// A kept trace says what its threads' time went to, on every thread it ran on and once for each.
    #[cfg(target_os = "linux")]
    #[test] fn a_kept_trace_says_what_its_time_went_to() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        set_slow_ms("testroot", 0.0);
        let spin = |ms: u64| { let t = cost::now().unwrap().cpu; while cost::now().unwrap().cpu - t < ms * 1_000_000 { std::hint::spin_loop() } };
        {
            let _t = begin_trace("testroot.cost");
            spin(20); let c = carry(); carry().run(|| spin(20)); // (the same thread: not counted twice)
            std::thread::spawn(move || c.run(|| std::thread::sleep(std::time::Duration::from_millis(60)))).join().unwrap();
        }
        let r = slow_ring().lock().unwrap(); let c = r.iter().find(|s| s.name == "testroot.cost").unwrap().cost.unwrap();
        assert!((40_000_000..60_000_000).contains(&c.cpu), "{c:?}");
        assert!(c.blocked() >= 100_000_000, "the sleep, and the wait for it: {c:?}"); // (two threads at once: both count)
        assert_eq!(c.on, c.cpu + c.runq + c.blocked(), "{c:?}");
    }
    /// The lock is free before the profiler writes the hold down, so its own work (for a long hold, the stack) never keeps the next one waiting;
    /// a hold handed on by `map` is one hold, written when the last guard goes.
    #[test] fn a_hold_is_written_down_after_the_lock_is_let_go() {
        let _s = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        set_slow_ms("testroot", 0.0);
        static M: Mutex<u32> = Mutex::new(0);
        /// Dropped as the lock's guard is: says how many holds were written by then.
        struct G(#[allow(dead_code)] std::sync::MutexGuard<'static, u32>, Arc<Mutex<Vec<(u64, usize)>>>);
        fn written() -> (u64, usize) { let mut n = 0; with_local(|l| n = l.hists.get("lock.hold.test.order").map_or(0, |h| h.n)); (n, long_holds().lock().unwrap().iter().filter(|h| h.name == "lock.hold.test.order").count()) }
        impl Drop for G { fn drop(&mut self) { let w = written(); self.1.lock().unwrap().push(w) } }
        let seen: Arc<Mutex<Vec<(u64, usize)>>> = Default::default();
        {
            let _t = begin_trace("testroot.hold"); let _a = Span::named("test.outer"); { let _done = Span::named("test.done"); } let _b = Span::named("test.inner");
            let held = LockTimer::start("lock.wait.test.order", "lock.hold.test.order").acquired(M.lock().unwrap());
            let held = held.map(|g| G(g, seen.clone()));
            std::thread::sleep(std::time::Duration::from_millis(55));
            drop(held);
        }
        assert_eq!(*seen.lock().unwrap(), vec![(0, 0)], "nothing was written while the lock was held");
        assert_eq!(written(), (1, 1)); assert!(M.try_lock().is_ok());
        let r = slow_ring().lock().unwrap(); let s = r.iter().find(|s| s.name == "testroot.hold").unwrap();
        assert!(!s.nodes.iter().any(|n| n.name == "prof.hold_stack"), "no stack is taken on a request's thread: {:?}", s.nodes);
        let held = take_long_holds(); // (taken away, too: a snapshot's test counts the windows that hold one)
        let by = &held.iter().find(|h| h["name"] == "lock.hold.test.order").unwrap()["by"];
        assert_eq!(by, &serde_json::json!(["test.inner", "test.outer", "testroot.hold"]), "the open spans name the holder");
    }
    #[test] fn own_frames_skips_profiler_and_std_frames() {
        let msvc = "\
   0: std::backtrace_rs::backtrace::dbghelp64::trace
   1: bp_prof::long_hold
   2: <bp_prof::HoldTimer as core::ops::drop::Drop>::drop
   3: bp_prof::impl$12::drop
   4: core::ptr::drop_in_place<bp_prof::Held<std::sync::poison::mutex::MutexGuard<tuple$<> > > >
   5: bp_prof::snap::tests::a_long_hold_names_its_holder_and_its_window_is_kept::holds_for
   6: bp_prof::snap::tests::a_long_hold_names_its_holder_and_its_window_is_kept
";
        assert_eq!(own_frames(msvc)[0], "bp_prof::snap::tests::a_long_hold_names_its_holder_and_its_window_is_kept::holds_for");
        let line_tables = "\
   0: long_hold
   1: drop
   2: holds_for
";
        assert_eq!(own_frames(line_tables), vec!["holds_for"]);
        let mac_line_tables = "\
   0: long_hold
   1: drop<std::sync::poison::mutex::MutexGuard<()>>
   2: holds_for
";
        assert_eq!(own_frames(mac_line_tables), vec!["holds_for"]);
    }
}
