//! The window's side of dev-profile (compiled only with the `dev-profile` feature; docs/DEV-PROFILE.md). Fed by the same hooks as the
//! performance overlay (perf.rs), which in a dev-profile build run on every frame, hidden or not:
//! - **frames**: each one a trace (`frame`), split end to end into `frame.build` / `frame.layout` / `frame.prepaint` / `frame.paint` /
//!   `frame.present` (they add up to the frame: nothing is unattributed), each region's prepaint and paint (`panel.<region>.paint`), and the
//!   screens' builders (`ui.sidebar`, `ui.timeline`...) nested under build; jank counted over 16.6 ms and 50 ms.
//! - **repaint attribution**: what asked for each frame (`repaint.input.key`, `repaint.ws.picture`, `repaint.anim.cat`...), so a runaway
//!   background loop shows up by name and rate.
//! - **interaction-to-paint**: input to the frame that showed its result, as one trace with its parts: a key or click to the frame
//!   (`interact.input.*`), and the hub round trips a press starts (`interact.thread_switch`, `interact.sigil_popup`, `interact.action.<a>`,
//!   `interact.send`...) = `ui.input_to_send` + `hub.wait` + `ui.apply_to_frame` + `frame.cpu` + `frame.present`.
//! - **hub events**: each kind's handling (`ws.<kind>`), a picture's rtt/decode/merge/apply, frames and bytes off the wire, the event queue.
//! - **the HUD** (Ctrl+Alt+P or the palette's "Dev profiler HUD"): a corner panel with the last 5 s and the hub's top RPCs.
//! Snapshots go to `<hub home>/dev-profile/gpui.jsonl`, beside the hub's, so `backplane-hub dev-profile report` covers both.
use crate::{art, theme};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{cell::RefCell, sync::Mutex, time::{Duration, Instant}};

// Dev cuts stage COMMIT beside the executable. Read it once for both the
// trace and HUD so a hub-only commit can reuse the same window executable.
// Standalone builds can still supply the tag at compile time.
fn profile_commit() -> &'static str {
    static TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TAG.get_or_init(|| {
        if let Some(tag) = option_env!("BACKPLANE_COMMIT").filter(|s| !s.is_empty()) { // i18n-ok: build environment variable
            return tag.to_owned();
        }
        std::env::current_exe().ok()
            .and_then(|exe| std::fs::read_to_string(exe.with_file_name("COMMIT")).ok()) // i18n-ok: build metadata file
            .map(|text| text.trim().to_owned())
            .filter(|s| (7..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .unwrap_or_else(|| "unknown".into())
    })
}

/// Starts the snapshots (once). The folder: `BACKPLANE_DEV_PROFILE_DIR`'s parent, else the hub's home (`BACKPLANE_HOME`, the one this app started, the default).
pub fn start() {
    let home = std::env::var_os("BACKPLANE_DEV_PROFILE_HOME").or_else(|| std::env::var_os("BACKPLANE_HOME")).filter(|h| !h.is_empty()).map(std::path::PathBuf::from)
        .or_else(|| { let h = crate::launch::load().home; (!h.is_empty()).then(|| h.into()) }).or_else(crate::launch::default_here);
    let _ = gpui::NOTIFY_HOOK.set(on_notify);
    let Some(home) = home else { return };
    let every = std::env::var("BACKPLANE_DEV_PROFILE_INTERVAL").ok().and_then(|v| v.parse().ok()).unwrap_or(10u64);
    bp_prof::start(bp_prof::Config { app: "gpui", home, commit: profile_commit().to_string(), dirty: option_env!("BACKPLANE_DEV_DIRTY") == Some("1"), // i18n-ok: developer-only HUD and tags (dev-profile builds)
        interval: Duration::from_secs(every), scale: Some(Box::new(|| SCALE.lock().unwrap().clone())) });
}
static SCALE: Mutex<Value> = Mutex::new(Value::Null);
/// Every `cx.notify()` / `window.refresh()` reports its caller here (the vendored gpui's NOTIFY_HOOK, `track_caller` in a dev-profile build):
/// the next frame is attributed to `notify.<file>:<line>`, so a loop nobody named (a timer, an animation) still shows up by its line.
fn on_notify(at: &'static std::panic::Location<'static>) {
    thread_local! { static NAMES: RefCell<std::collections::HashMap<(usize, u32), &'static str>> = Default::default(); }
    let n = NAMES.with(|m| *m.borrow_mut().entry((at.file().as_ptr() as usize, at.line())).or_insert_with(|| {
        let n = bp_prof::intern("notify", &format!("{}:{}", at.file(), at.line()));
        bp_prof::note_site(bp_prof::intern("repaint", n), at.file(), at.line(), "notify"); n
    }));
    cause(n);
}
/// The size of what the window shows (for the snapshot's `scale`): projects, sidebar threads, the open thread's entries.
pub fn set_scale(data: &Value) {
    let n = |v: &Value| v.as_array().map_or(0, |a| a.len());
    let threads: usize = data["projects"].as_array().into_iter().flatten().map(|p| n(&p["threads"])).sum();
    *SCALE.lock().unwrap() = json!({"projects": n(&data["projects"]), "sidebar_threads": threads, "entries": n(&data["thread"]["entries"]), "bots": n(&data["bots"])});
}

// ------------------------------------------------------------------------------------------------ frames

#[derive(Default)]
struct Frame { trace: Option<bp_prof::TraceGuard>, start: Option<Instant>, built: Option<Instant>, prepaints: Vec<(&'static str, Instant)>, paints: Vec<(&'static str, Instant)> }
#[derive(Default)]
struct Ui { frame: Frame, causes: Vec<&'static str>, input: Option<(&'static str, Instant)>, hud: bool, hub: Value, hub_asked: Option<Instant>, lines: Vec<(SharedString, u8)>, next: Option<Instant> }
thread_local! { static UI: RefCell<Ui> = RefCell::new(Ui::default()); }
fn ui<R>(f: impl FnOnce(&mut Ui) -> R) -> R { UI.with(|u| f(&mut u.borrow_mut())) }

/// What asked for the next frame (each counted once per frame it caused).
pub fn cause(c: &'static str) { ui(|u| if u.causes.len() < 16 && !u.causes.contains(&c) { u.causes.push(c) }); }
/// A key, click or scroll reached the window: the next frame answers it.
pub fn input(kind: &'static str) {
    let now = Instant::now();
    ui(|u| { u.input.get_or_insert((kind, now)); });
    cause(match kind { "key" => "input.key", "scroll" => "input.scroll", _ => "input.mouse" });
    *LAST_INPUT.lock().unwrap() = Some(now);
}
pub fn frame_start() {
    let now = Instant::now();
    ui(|u| {
        drop(u.frame.trace.take()); // a frame that never ended (a measuring page): closed before this one opens
        let causes = std::mem::take(&mut u.causes);
        let t = bp_prof::begin_trace("frame");
        if causes.is_empty() { bp_prof::count("repaint.unattributed", 1) }
        for c in &causes { bp_prof::count(bp_prof::intern("repaint", c), 1) }
        if !causes.is_empty() { t.note(&format!("repaint: {}", causes.join(", "))) } // i18n-ok: developer-only HUD and tags (dev-profile builds)
        u.frame = Frame { trace: Some(t), start: Some(now), ..Frame::default() };
    });
}
pub fn built() { ui(|u| u.frame.built = Some(Instant::now())); }
pub fn stamp(paint: bool, name: &'static str) { let now = Instant::now(); ui(|u| if paint { u.frame.paints.push((name, now)) } else { u.frame.prepaints.push((name, now)) }); }
pub fn frame_end() {
    let end = Instant::now();
    let (f, inp) = ui(|u| (std::mem::take(&mut u.frame), u.input.take()));
    let (Some(start), Some(built)) = (f.start, f.built) else { drop(f.trace); return };
    let first = f.prepaints.first().map_or(built, |m| m.1); let pre = f.prepaints.last().map_or(first, |m| m.1); let paint = f.paints.last().map_or(pre, |m| m.1);
    for (n, a, b) in [("frame.build", start, built), ("frame.layout", built, first), ("frame.prepaint", first, pre), ("frame.paint", pre, paint), ("frame.present", paint, end)] {
        bp_prof::add_done(n, a, b.saturating_duration_since(a).as_nanos() as u64);
    }
    for (kind, marks) in [("prepaint", &f.prepaints), ("paint", &f.paints)] {
        for w in marks.windows(2) { bp_prof::add_done(bp_prof::intern("panel", &format!("{}.{kind}", w[0].0)), w[0].1, w[1].1.saturating_duration_since(w[0].1).as_nanos() as u64) }
    }
    // the window's own work (what a fix can change), apart from the present/vsync wait after paint
    bp_prof::record("frame.cpu", paint.saturating_duration_since(start).as_nanos() as u64);
    let ms = end.duration_since(start).as_secs_f64() * 1000.0;
    if ms > 16.6 { bp_prof::count("frame.jank16", 1) } if ms > 50.0 { bp_prof::count("frame.jank50", 1) }
    // the input this frame answers (none older than a second: an input that changed nothing is not charged to a later frame)
    if let Some((kind, at)) = inp.filter(|(_, at)| end.duration_since(*at) < Duration::from_secs(1)) {
        let n = bp_prof::intern("interact.input", kind); bp_prof::note_site(n, file!(), line!(), module_path!());
        bp_prof::record_trace(n, at, end, &[("ui.input_to_frame", at, start.saturating_duration_since(at)), ("frame.cpu", start, paint.saturating_duration_since(start)), ("frame.present", paint, end.saturating_duration_since(paint))], "");
    }
    // panel spans under the prepaint/paint they ran in, views built during layout under layout: the frame reads as a tree
    bp_prof::regroup(&["frame.build", "frame.layout", "frame.prepaint", "frame.paint", "frame.present"]);
    note_sites();
    close_interactions(start, paint, end);
    drop(f.trace);
}

// ------------------------------------------------------------------------------------------------ hub events and interactions

/// A hub event handled from `t0` to now.
pub fn event(name: &'static str, t0: Instant, at: &'static std::panic::Location<'static>) {
    let n = ws_name(name); site_once(n, at); bp_prof::record(n, t0.elapsed().as_nanos() as u64); cause(n);
}
/// `ws.picture`, `ws.kicad_editor`: the event's name as a stable snake_case span name.
pub fn ws_name(name: &'static str) -> &'static str { thread_local! { static C: RefCell<std::collections::HashMap<&'static str, &'static str>> = Default::default(); }
    C.with(|c| *c.borrow_mut().entry(name).or_insert_with(|| bp_prof::intern("ws", &name.replace(' ', "_")))) }
/// A picture applied: its parts, and the interactions that waited for it are ready to close at the next frame.
pub fn picture(x: &crate::hub::Timing, apply_ms: f64) {
    let ns = |ms: f64| (ms * 1e6) as u64;
    bp_prof::record("ws.picture.rtt", ns(x.rtt_ms)); bp_prof::record("ws.picture.decode", ns(x.decode_ms)); bp_prof::record("ws.picture.merge", ns(x.process_ms)); bp_prof::record("ws.picture.apply", ns(apply_ms));
    bp_prof::gauge("ws.picture.bytes", x.bytes as f64); if x.delta { bp_prof::count("ws.picture.delta", 1) }
    if let Some(at) = x.at { bp_prof::record("ws.picture.queue", at.elapsed().as_nanos() as u64) }
    arrived(Await::Picture, x.at);
}
/// A frame off the wire (the socket thread).
pub fn wire(bytes: usize) { bp_prof::count("ws.frames", 1); bp_prof::count("ws.bytes", bytes as u64); }
/// Events the window has not taken yet.
pub fn queue(depth: usize) { bp_prof::gauge("ws.event_queue", depth as f64) }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Await { Picture, Data(&'static str) }
struct Pending { name: &'static str, input: Instant, sent: Instant, awaits: Await, arrived: Option<Instant>, applied: Option<Instant> }
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
static LAST_INPUT: Mutex<Option<Instant>> = Mutex::new(None);
/// A command the window sent the hub (the socket thread): an interaction from the input that caused it (within 250 ms, else now) to the frame
/// that shows the hub's answer.
pub fn sent(name: &'static str, awaits: Await) {
    let now = Instant::now(); let input = LAST_INPUT.lock().unwrap().filter(|t| now.duration_since(*t) < Duration::from_millis(250)).unwrap_or(now);
    let mut p = PENDING.lock().unwrap();
    p.retain(|x| { let keep = now.duration_since(x.sent) < Duration::from_secs(10); if !keep { bp_prof::count("interact.timeout", 1) } keep });
    if p.len() < 32 { p.push(Pending { name, input, sent: now, awaits, arrived: None, applied: None }) }
}
/// The answer a press waited for is in (`at`: when its frame came off the wire).
pub fn arrived(what: Await, at: Option<Instant>) {
    let now = Instant::now();
    for x in PENDING.lock().unwrap().iter_mut().filter(|x| x.awaits == what && x.applied.is_none()) { x.arrived = Some(at.unwrap_or(now).max(x.sent)); x.applied = Some(now); }
}
fn close_interactions(start: Instant, paint: Instant, end: Instant) {
    let done: Vec<Pending> = { let mut p = PENDING.lock().unwrap(); let (d, k): (Vec<_>, Vec<_>) = p.drain(..).partition(|x| x.applied.is_some_and(|a| a <= start)); *p = k; d };
    for x in done {
        let (arr, app) = (x.arrived.unwrap_or(x.sent), x.applied.unwrap_or(start));
        bp_prof::record_trace(x.name, x.input, end, &[("ui.input_to_send", x.input, x.sent.saturating_duration_since(x.input)), ("hub.wait", x.sent, arr.saturating_duration_since(x.sent)),
            ("ui.apply", arr, app.saturating_duration_since(arr)), ("ui.apply_to_frame", app, start.saturating_duration_since(app)), ("frame.cpu", start, paint.saturating_duration_since(start)), ("frame.present", paint, end.saturating_duration_since(paint))], "");
        bp_prof::note_site(x.name, file!(), line!(), module_path!());
    }
}
/// The interaction a command starts, if it is one a person waits on.
pub fn interaction_of(c: &crate::hub::Command) -> Option<(&'static str, Await)> {
    use crate::hub::Command as C;
    Some(match c {
        C::Select(_) => ("interact.thread_switch", Await::Picture), C::Send(_) => ("interact.send", Await::Picture), C::Page(_) => ("interact.page", Await::Picture),
        C::History(_) => ("interact.history", Await::Picture), C::Sub(_) => ("interact.subagent", Await::Picture),
        C::Action(a, _) => (bp_prof::intern("interact.action", a), Await::Picture),
        C::Rpc(m, _, tag) if *tag == "composer-popup" => { let _ = m; ("interact.sigil_popup", Await::Data("composer-popup")) }
        _ => return None,
    })
}

// ------------------------------------------------------------------------------------------------ the HUD

pub const HUD_KEY: &str = "ctrl-alt-p";
actions!(devprof, [ToggleHud]);
pub fn bind(cx: &mut App) { cx.bind_keys([KeyBinding::new(HUD_KEY, ToggleHud, None)]); }
pub fn hud_on() -> bool { ui(|u| u.hud) }
/// Up or down; up, it refreshes twice a second (its own frames are attributed to `repaint.devprof.hud`) and asks the hub for its RPCs every 2 s.
pub fn toggle(cx: &mut Context<crate::Backplane>) {
    let up = ui(|u| { u.hud = !u.hud; u.next = None; u.hud });
    if up { cx.spawn(async move |this, cx| loop {
        cx.background_executor().timer(Duration::from_millis(500)).await;
        if !hud_on() { break }
        let ask = ui(|u| u.hub_asked.map_or(true, |t| t.elapsed() > Duration::from_secs(2)));
        if this.update(cx, |b, cx| { if ask { ui(|u| u.hub_asked = Some(Instant::now())); let _ = b.tx.try_send(crate::hub::Command::Rpc("dev.profile.report".into(), crate::screens::settings::Secret(json!({"top": 6, "traces": 1, "prefix": "rpc."})), "dev-profile")); } cause("devprof.hud"); cx.notify() }).is_err() { break }
    }).detach(); }
    cx.notify();
}
/// The hub's `dev.profile.report` (or its refusal: a hub built without dev-profile).
pub fn hub_report(v: Value) { ui(|u| u.hub = v); }

fn f1(ms: f64) -> String { if ms >= 100.0 { format!("{ms:.0}") } else if ms >= 10.0 { format!("{ms:.1}") } else { format!("{ms:.2}") } }
/// The HUD's lines (text, tone: 0 plain, 1 heading, 2 warn), from the last 5 s.
pub fn hud_lines() -> Vec<(String, u8)> {
    let (spans, counters, secs) = bp_prof::live_recent(5);
    let get = |n: &str| spans.iter().find(|(k, _)| *k == n).map(|(_, h)| h);
    let c = |n: &str| counters.iter().find(|(k, _)| *k == n).map_or(0, |(_, v)| *v);
    let mut l: Vec<(String, u8)> = vec![];
    l.push((format!("dev-profile · {} · last {:.0}s", profile_commit(), secs), 1)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
    match get("frame") {
        Some(h) => {
            let ms = |q: f64| h.q(q) as f64 / 1e6;
            l.push((format!("frames {}  {:.0} fps  p50 {}  p95 {}  p99 {}  max {} ms", h.n, h.n as f64 / secs, f1(ms(0.5)), f1(ms(0.95)), f1(ms(0.99)), f1(h.max as f64 / 1e6)), 0)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
            let (j16, j50) = (c("frame.jank16"), c("frame.jank50"));
            l.push((format!("jank >16.6ms {j16}  >50ms {j50}"), if j50 > 0 { 2 } else { 0 })); // i18n-ok: developer-only HUD and tags (dev-profile builds)
            let part = |n: &str| get(n).map_or(0.0, |x| x.sum as f64 / 1e6 / h.n.max(1) as f64);
            l.push((format!("cpu p95 {} ms: build {} layout {} prep {} paint {}", f1(get("frame.cpu").map_or(0.0, |c| c.q(0.95) as f64 / 1e6)), f1(part("frame.build")), f1(part("frame.layout")), f1(part("frame.prepaint")), f1(part("frame.paint"))), 0)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
            l.push((format!("present/vsync wait {} ms a frame", f1(part("frame.present"))), 0)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
        }
        None => l.push(("no frames in the last 5 s (idle)".into(), 0)), // i18n-ok: developer-only HUD and tags (dev-profile builds)
    }
    let mut top: Vec<_> = spans.iter().filter(|(k, _)| !k.starts_with("frame") && !k.starts_with("interact") && !k.starts_with("lock.hold") && !bp_prof::is_wait(k)).collect();
    top.sort_by(|a, b| b.1.sum.cmp(&a.1.sum));
    l.push(("top spans                n  p95 ms  total ms".into(), 1)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
    for (k, h) in top.iter().take(5) { l.push((format!("{:<22} {:>4} {:>7} {:>8}", trunc(k, 22), h.n, f1(h.q(0.95) as f64 / 1e6), f1(h.sum as f64 / 1e6)), 0)); }
    let mut rp: Vec<_> = counters.iter().filter(|(k, _)| k.starts_with("repaint.")).collect(); rp.sort_by(|a, b| b.1.cmp(&a.1));
    l.push(("repaint triggers".into(), 1)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
    if rp.is_empty() { l.push(("none".into(), 0)) }
    for (k, n) in rp.iter().take(3) { let rate = *n as f64 / secs; l.push((format!("{:<24} {:>5.1}/s", trunc(&k[8..], 24), rate), if rate > 20.0 && !k.contains("input") { 2 } else { 0 })); }
    let mut it: Vec<_> = spans.iter().filter(|(k, _)| k.starts_with("interact.")).collect(); it.sort_by(|a, b| b.1.max.cmp(&a.1.max));
    if let Some((k, h)) = it.first() { l.push((format!("slowest input>paint: {} {} ms", trunc(&k[9..], 22), f1(h.max as f64 / 1e6)), if h.max > 100_000_000 { 2 } else { 0 })); } // i18n-ok: developer-only HUD and tags (dev-profile builds)
    let hub = ui(|u| u.hub.clone());
    if hub["hotspots"].is_array() {
        l.push(("hub rpc                  n  p95 ms  total ms".into(), 1)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
        for s in hub["hotspots"].as_array().into_iter().flatten().filter(|s| !s["name"].as_str().unwrap_or("").starts_with("rpc.dev.profile")).take(4) { l.push((format!("{:<22} {:>4} {:>7} {:>8}", trunc(s["name"].as_str().unwrap_or("").trim_start_matches("rpc."), 22), s["n"], f1(s["p95_ms"].as_f64().unwrap_or(0.0)), f1(s["total_ms"].as_f64().unwrap_or(0.0))), 0)); }
    } else if hub.is_object() { l.push(("hub: not a dev-profile build".into(), 2)) } // i18n-ok: developer-only HUD and tags (dev-profile builds)
    l.push((format!("{} hides · backplane-hub dev-profile report", crate::keys::show(HUD_KEY, cfg!(target_os = "macos"))), 0)); // i18n-ok: developer-only HUD and tags (dev-profile builds)
    l
}
fn trunc(s: &str, n: usize) -> String { if s.chars().count() <= n { s.to_string() } else { let mut t: String = s.chars().take(n - 1).collect(); t.push('…'); t } }

/// The HUD: top right of the thread (clear of the rail, the sidebar and the composer), over everything, no hit regions; worked out at most twice a second.
pub fn hud(light: bool) -> Option<AnyElement> {
    if !hud_on() { return None }
    prof!("ui.devprof_hud");
    let now = Instant::now();
    let lines = ui(|u| { if u.next.map_or(true, |n| now >= n) { u.next = Some(now + Duration::from_millis(450)); true } else { false } });
    if lines { let l = hud_lines(); ui(|u| u.lines = l.into_iter().map(|(s, t)| (SharedString::from(s), t)).collect()); }
    let lines = ui(|u| u.lines.clone());
    let c = |n: &str| theme::color(light, n);
    Some(deferred(div().absolute().top(px(44.)).right(px(84.)).max_w(px(420.)).overflow_hidden().px_2().py_1().bg(c("raise")).border_1().border_color(c("line")).rounded_md()
        .text_size(crate::scale::tpx(11.)).line_height(crate::scale::tpx(15.)).font(art::mono_font()).whitespace_nowrap()
        .children(lines.into_iter().map(move |(s, t)| div().overflow_hidden().text_ellipsis().text_color(match t { 1 => c("dim"), 2 => c("bad"), _ => c("text") }).child(s)))).with_priority(1001).into_any_element())
}
/// Notes where a name is measured, once per name (a thread-local set: no lock after the first time).
fn site_once(n: &'static str, at: &'static std::panic::Location<'static>) {
    thread_local! { static SEEN: RefCell<std::collections::HashSet<&'static str>> = Default::default(); }
    if SEEN.with(|s| s.borrow_mut().insert(n)) { bp_prof::note_site(n, at.file(), at.line(), "") }
}
/// A region's mark (perf::mark, `track_caller`): its prepaint and paint spans are sited where the region is drawn.
pub fn panel_site(name: &'static str, at: &'static std::panic::Location<'static>) {
    for k in ["prepaint", "paint"] { site_once(bp_prof::intern("panel", &format!("{name}.{k}")), at) }
}
/// Where the frame's measured-from-outside spans are taken (the report's site column), once.
fn note_sites() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| for n in ["frame", "frame.build", "frame.layout", "frame.prepaint", "frame.paint", "frame.present", "frame.cpu", "ui.input_to_send", "hub.wait", "ui.apply", "ui.apply_to_frame", "ui.input_to_frame",
        "ws.picture.rtt", "ws.picture.decode", "ws.picture.merge", "ws.picture.apply", "ws.picture.queue"] { bp_prof::note_site(n, file!(), line!(), module_path!()) });
}
/// The input listeners (capture phase, so the time starts before anything handles the event), on an empty element drawn last every frame.
pub fn probe() -> AnyElement {
    canvas(|_, _, _| crate::perf::stamp_pub(false, "end"), |_, _, window, _| {
        crate::perf::stamp_pub(true, "end");
        window.on_mouse_event(|_: &MouseDownEvent, phase, _, _| if phase == DispatchPhase::Capture { input("mouse") });
        window.on_mouse_event(|_: &ScrollWheelEvent, phase, _, _| if phase == DispatchPhase::Capture { input("scroll") });
        window.on_key_event(|_: &KeyDownEvent, phase, _, _| if phase == DispatchPhase::Capture { input("key") });
    }).absolute().size_0().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn a_frame_is_split_end_to_end_and_its_cause_counted() {
        cause("ws.picture"); frame_start(); std::thread::sleep(Duration::from_millis(2)); built();
        for n in ["sidebar", "main", "end"] { stamp(false, n) } for n in ["sidebar", "main", "end"] { stamp(true, n) }
        frame_end();
        let (s, c, _) = bp_prof::live_recent(10);
        let sum = |n: &str| s.iter().find(|(k, _)| *k == n).map_or(0, |(_, h)| h.sum);
        let frame = sum("frame"); let parts: u64 = ["frame.build", "frame.layout", "frame.prepaint", "frame.paint", "frame.present"].iter().map(|n| sum(n)).sum();
        assert!(frame >= 2_000_000 && parts <= frame && frame - parts < 200_000, "the parts cover the frame: {frame} vs {parts}");
        assert!(sum("panel.sidebar.paint") > 0 || s.iter().any(|(k, _)| *k == "panel.sidebar.paint"));
        assert!(c.iter().any(|(k, n)| *k == "repaint.ws.picture" && *n >= 1));
    }
    #[test] fn a_press_is_measured_to_the_frame_that_shows_the_answer() {
        bp_prof::set_slow_ms("interact", 0.0);
        sent("interact.thread_switch", Await::Picture); std::thread::sleep(Duration::from_millis(3)); arrived(Await::Picture, None);
        frame_start(); built(); frame_end();
        let (s, _, _) = bp_prof::live_recent(10);
        let h = s.iter().find(|(k, _)| *k == "interact.thread_switch").expect("closed by the frame").1.clone(); assert!(h.max >= 3_000_000);
        assert!(s.iter().any(|(k, _)| *k == "hub.wait"));
        assert!(PENDING.lock().unwrap().is_empty());
    }
    #[test] fn event_names_are_stable_snake_case() { assert_eq!(ws_name("kicad editor"), "ws.kicad_editor"); assert_eq!(ws_name("picture"), "ws.picture"); }
    #[test] fn the_hud_says_what_it_measured() { frame_start(); built(); frame_end(); let l = hud_lines(); assert!(l[0].0.starts_with("dev-profile")); assert!(l.iter().any(|x| x.0.starts_with("frames "))); assert!(l.last().unwrap().0.contains("hides")); }
}
