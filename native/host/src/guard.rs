//! The hub's side of being looked after (`native/guard`, the `backplane` program; docs/HUB-RESILIENCE.md). The guard is another process: it reads what this module writes to
//! `<home>/guard/` and asks `/healthz`. Everything here also works with no guard: the start is as tolerant, and only restarting needs one.
//!   * `phase`: where the start has got to, so a hang can be told from a slow fold and the step that hung can be skipped
//!   * `step`: a part of the start that may panic or hang without taking the hub with it
//!   * `watch`: the hub's inner locks and tasks, checked from outside them; `/healthz` says which one stopped
//!   * safe mode (`BACKPLANE_SAFE=1`): the hub serves, nothing acts by itself
use crate::{api::{Fut, HttpHandler, HttpReply}, auth::Req, hub::Hub};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc, Mutex, OnceLock}, time::Duration};

/// Exit codes for what is not this build's fault (sysexits.h). The guard reads them; a build is never blamed for these.
pub const EXIT_MACHINE: i32 = 75;
pub const EXIT_REFUSED: i32 = 78;
/// How long a step of the start may stand still before the hub goes on without it.
pub fn step_budget() -> u64 { std::env::var("BACKPLANE_STEP_BUDGET").ok().and_then(|v| v.parse().ok()).unwrap_or(120) }
/// A step still folding the log gets more time than that, until the start has lasted this long. The guard ends a start after 900 s (`BACKPLANE_GUARD_BOOT`): the steps left, which
/// have their budget still, and the listener fit in between, so the hub comes up without the part and says so instead of being killed for it.
const STEP_START_MAX_S: u64 = 600;
/// The least a start has to hold before the uberbot is told of it.
pub const WAKE_HOLD_S: u64 = 30;
/// How often the watched parts are checked, how long each may take, and how old the last good check may be before the hub calls itself hung.
const WATCH_EVERY_S: u64 = 10;
const WATCH_TIMEOUT_S: u64 = 30;
const WATCH_STALE_S: u64 = 90;

static HOME: OnceLock<PathBuf> = OnceLock::new();
static BEGAN: OnceLock<u64> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static DEGRADED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static WATCHED: Mutex<Vec<(&'static str, Arc<AtomicU64>)>> = Mutex::new(Vec::new());

pub fn supervised() -> bool { static ON: OnceLock<bool> = OnceLock::new(); *ON.get_or_init(|| std::env::var("BACKPLANE_GUARD").map_or(false, |v| v == "1")) }
/// Safe mode: agents, routines, bots and the policies do nothing by themselves. Read once.
pub fn safe() -> bool { static ON: OnceLock<bool> = OnceLock::new(); *ON.get_or_init(|| std::env::var("BACKPLANE_SAFE").map_or(false, |v| v == "1")) }
fn skips() -> &'static Vec<String> { static S: OnceLock<Vec<String>> = OnceLock::new(); S.get_or_init(|| parse_skips(&std::env::var("BACKPLANE_SAFE_SKIP").unwrap_or_default())) }
pub fn parse_skips(v: &str) -> Vec<String> { v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect() }
/// What safe mode tells a client whose request would start an agent.
pub const SAFE_TOLD: &str = "the hub is in safe mode: agents are paused until it restarts normally";
/// Seconds a restarted hub waits before it carries on the turns a crash cut, when the guard says the last start failed: a build that dies at once must not start every agent each time.
pub fn carry_wait() -> u64 { std::env::var("BACKPLANE_CARRY_WAIT").ok().and_then(|v| v.parse().ok()).unwrap_or(0) }
/// Whether the start before this one ended as it should, as the guard says: no crash (one for want of memory too), and no start that failed a little while ago.
/// A hub without a guard cannot know it: no.
pub fn calm() -> bool { carry_wait() == 0 && std::env::var("BACKPLANE_PREV_END").is_ok_and(|v| v != "crash") }

fn dir() -> Option<PathBuf> { HOME.get().map(|h| h.join("guard")) }
fn now_s() -> u64 { crate::hub::now_ms() / 1000 }
/// Seconds on the machine's suspend-excluding awake clock (pauses while macOS/Linux/Windows sleeps).
/// Wall time (and `Instant` on Windows) advances through sleep, so wall-clock timestamps marked `writer`/`model`/`agents` hung on wake (#1607, #1497).
fn mono_s() -> u64 { crate::plat::hub::awake_s() }
/// Small files beside and renamed: the guard never reads half. A full disk loses the note, nothing else.
fn put(name: &str, text: &str) { if let Some(d) = dir() { let _ = crate::ckpt::write_atomic(&d.join(name), &[text.as_bytes()]); } }

/// Something the person should hear of, for the app and `backplane hub status`: the guard's own record, written by the hub.
pub fn incident(what: &str, why: &str, did: &str) {
    eprintln!("backplane-hub: {what}: {why}; {did}");
    if let Some(d) = dir() { use std::io::Write; if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("incidents.jsonl")) { let _ = writeln!(f, "{}", json!({"at": now_s(), "what": what, "why": why, "did": did})); } }
}
/// `BACKPLANE_FAULT=panic:<step>`, `hang:<step>`, `die:<step>` or `work:<step>` (at work for ever, 0.2 s of a CPU each second), for test/guard/faults.sh: a real hub, failing in a real place. Read at the start of a step only.
fn fault(name: &str) -> Option<&'static str> {
    let v = std::env::var("BACKPLANE_FAULT").ok()?;
    if v == format!("panic:{name}") { Some("panic") } else if v == format!("hang:{name}") { Some("hang") } else if v == format!("die:{name}") { Some("die") } else if v == format!("work:{name}") { Some("work") } else { None }
}
fn injected(name: &str) {
    match fault(name) {
        Some("panic") => panic!("BACKPLANE_FAULT: {name} panicked"),
        Some("hang") => { eprintln!("BACKPLANE_FAULT: {name} hangs"); loop { std::thread::sleep(Duration::from_secs(3600)); } }
        Some("die") => { eprintln!("BACKPLANE_FAULT: {name} takes the process down"); std::process::abort() }
        Some("work") => { eprintln!("BACKPLANE_FAULT: {name} works for ever"); loop { let t = std::time::Instant::now(); while t.elapsed().as_millis() < 200 { std::hint::spin_loop() } std::thread::sleep(Duration::from_millis(800)); } }
        _ => {}
    }
}
/// First thing in a start: where to write, and the panic hook. A panic anywhere leaves its place in `guard/panic.txt` and the log, whichever thread it was on.
pub fn begin(home: &Path) {
    let _ = HOME.set(home.to_path_buf());
    let _ = BEGAN.set(mono_s());
    let _ = crate::startup::ON_MARK.set(phase);
    let _ = crate::store::ON_QUARANTINE.set(|line| incident("A log record broke a fold", &format!("line {line}"), "quarantined it and went on; the log keeps it"));
    if safe() { let _ = crate::proc::PAUSED.set(format!("backplane: {SAFE_TOLD}")); }
    // a long fold writes no phase: while lines are being read, the phase file is kept fresh, so a slow start is not taken for a hung one
    std::thread::spawn(|| { let mut seen = 0; while !READY.load(Relaxed) {
        std::thread::sleep(Duration::from_secs(5));
        let n = crate::store::progress(None);
        if n != seen { seen = n; if let Some(d) = dir() { if let Ok(t) = std::fs::read_to_string(d.join("phase")) { put("phase", &t); } } }
    } });
    if let Some(d) = dir() { let _ = std::fs::create_dir_all(&d); let _ = std::fs::remove_file(d.join("panic.txt")); let _ = std::fs::remove_file(d.join("listeners")); }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        let what = i.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| i.payload().downcast_ref::<String>().cloned()).unwrap_or_else(|| "panic".into());
        let at = i.location().map_or(String::new(), |l| format!(" at {}:{}", l.file(), l.line()));
        let line: String = format!("panic{at}: {what}").chars().take(300).collect();
        if !READY.load(Relaxed) { put("panic.txt", &(line.clone() + "\n")); }
        prev(i);
    }));
}
/// Called by `startup::mark`: the guard watches this file's age while the hub starts.
pub fn phase(what: &str) { MARKS.fetch_add(1, Relaxed); put("phase", what); }
/// Marks passed so far (`Late::end`: a start that passes one is not stuck).
static MARKS: AtomicU64 = AtomicU64::new(0);
pub fn listening(addr: &str) { if let Some(d) = dir() { use std::io::Write; if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("listeners")) { let _ = writeln!(f, "{addr}"); } } }

pub fn degraded(what: &str, why: &str) {
    let why: String = why.chars().take(200).collect();
    eprintln!("backplane-hub: {what} is not running: {why}");
    let mut d = DEGRADED.lock().unwrap_or_else(|e| e.into_inner()); if !d.iter().any(|(w, _)| w == what) { d.push((what.to_string(), why)); }
}
/// The part runs after all: what was said of it no longer holds.
fn runs(what: &str) { DEGRADED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(w, _)| w != what); }
/// Parts of the start the hub went on without, whose start is still running. Each holds the build's proof back (`Folding`): an update is judged by how that start ends.
static LATE: Mutex<Vec<(&'static str, Folding)>> = Mutex::new(Vec::new());
pub fn late_list() -> Vec<&'static str> { LATE.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(n, _)| *n).collect() }
fn not_late(name: &str) { LATE.lock().unwrap_or_else(|e| e.into_inner()).retain(|(n, _)| *n != name); }
/// What a request that needs the agents is told while they are not there; None: they are, or this hub was never to have them.
pub fn agents_away() -> Option<&'static str> {
    if late_list().contains(&"agents") { return Some(AGENTS_LATE) }
    degraded_list().iter().any(|(w, _)| w == "agents").then_some(AGENTS_DOWN)
}
/// Whether the bots cannot be asked now although this hub was to have them: their start failed, or the agents' did or still runs.
pub fn bots_away() -> bool { agents_away().is_some() || degraded_list().iter().any(|(w, _)| w == "bots") }
const AGENTS_LATE: &str = "The agents are still starting: try again in a moment.";
const AGENTS_DOWN: &str = "The agents are not running: restart the hub.";
pub fn degraded_list() -> Vec<(String, String)> { DEGRADED.lock().unwrap_or_else(|e| e.into_inner()).clone() }
pub fn skipped(name: &str) -> bool { safe() && skips().iter().any(|s| s == name) }

/// How long a step is waited for: `budget_s` from its beginning or from the last log line folded for it (`store::progress`: what
/// other parts and the checkpoint task fold beside it does not count, so a hung step still ends on its budget). Past STEP_START_MAX_S folding buys no more time.
struct Patience { budget_s: u64, began: u64, moved: u64, seen: u64 }
impl Patience {
    fn new(budget_s: u64, now: u64, progress: u64) -> Patience { Patience { budget_s, began: now, moved: now, seen: progress } }
    /// Why the step is given up; None: wait on. `start_s`: how long the whole start has lasted.
    fn over(&mut self, now: u64, progress: u64, start_s: u64) -> Option<String> {
        if progress != self.seen { self.seen = progress; self.moved = now; }
        if now.saturating_sub(self.moved) >= self.budget_s { return Some(format!("no answer in {} s", now.saturating_sub(self.began))) }
        if start_s >= STEP_START_MAX_S && now.saturating_sub(self.began) >= self.budget_s { return Some(format!("still reading the log {start_s} s into the start")) }
        None
    }
}
async fn out_of_time(name: &str, budget_s: u64) -> String {
    let progress = || crate::store::progress(Some(name));
    let mut p = Patience::new(budget_s, mono_s(), progress());
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let now = mono_s();
        if let Some(why) = p.over(now, progress(), BEGAN.get().map_or(0, |b| now.saturating_sub(*b))) { return why }
    }
}
/// A part of the start as a task of its own: a panic or a hang costs that part, not the hub. None: it did not finish (the hub says so on /healthz).
pub async fn step<T: Send + 'static>(name: &'static str, budget_s: u64, fut: impl std::future::Future<Output = T> + Send + 'static) -> Option<T> {
    match step_or_late(name, budget_s, fut).await { Step::Done(v) => Some(v), Step::Failed => None, Step::Late(l) => { degraded(name, &l.why); None } }
}
/// How a step ended: with its value, not at all (`degraded` says why), or not yet, when the hub goes on and `Late::end` waits for it.
pub enum Step<T> { Done(T), Failed, Late(Late<T>) }
pub struct Late<T> { name: &'static str, budget_s: u64, why: String, task: tokio::task::JoinHandle<T> }
fn ended<T>(name: &str, r: Result<T, tokio::task::JoinError>) -> Option<T> {
    match r { Ok(v) => Some(v), Err(e) => { degraded(name, &if e.is_panic() { format!("it panicked: {}", panic_text(e)) } else { "it was cancelled".to_string() }); None } }
}
/// `step` for a part whose start is still wanted after its time is up.
pub async fn step_or_late<T: Send + 'static>(name: &'static str, budget_s: u64, fut: impl std::future::Future<Output = T> + Send + 'static) -> Step<T> {
    if skipped(name) { degraded(name, "skipped in safe mode: it stopped the last start"); return Step::Failed }
    if !is_ready() { phase(&format!("step:{name}")); } // (the bots after late agents: the start is over)
    let mut h = tokio::spawn(async move { injected(name); fut.await });
    let why = tokio::select! { r = &mut h => return ended(name, r).map_or(Step::Failed, Step::Done), why = out_of_time(name, budget_s) => why };
    Step::Late(Late { name, budget_s, why, task: h })
}
/// How many more budgets a late part is said to be starting; after that it is not running, until it does.
const LATE_BUDGETS: u64 = 4;
/// The same for a late part whose start shows no sign of work at all (stuck.rs), counted from the last sign. LATE_BUDGETS here switches this off: every late part then gets the full time.
const STUCK_BUDGETS: u64 = 1;
/// Ends when a late part is to be called down, with why.
async fn given_up(name: &str, budget_s: u64) -> String {
    let home = HOME.get().cloned().unwrap_or_default();
    let count = || crate::store::progress(Some(name)) + MARKS.load(Relaxed); let (full, stuck) = (budget_s * LATE_BUDGETS, budget_s * STUCK_BUDGETS);
    let mut still = crate::stuck::Still::new(count(), crate::stuck::look(&home)); let end = tokio::time::Instant::now() + Duration::from_secs(full);
    loop {
        tokio::time::sleep_until(end.min(tokio::time::Instant::now() + Duration::from_secs(1))).await;
        if tokio::time::Instant::now() >= end { return format!("nor in {full} s more") }
        if stuck < full && still.look(count(), crate::stuck::look(&home)) >= stuck { return format!("and nothing of it has moved for {stuck} s more") }
    }
}
impl<T: Send + 'static> Late<T> {
    /// The hub goes on, and says the part is still starting. `up` gets what the start ends with and finishes the job (false: it failed, and `up` said so with
    /// `degraded`); only then does the part count as running.
    pub fn end<F: std::future::Future<Output = bool> + Send + 'static>(self, up: impl FnOnce(T) -> F + Send + 'static) {
        let Late { name, budget_s, why, task: mut h } = self;
        eprintln!("backplane-hub: {name}: {why}; the hub goes on, it is still starting");
        LATE.lock().unwrap_or_else(|e| e.into_inner()).push((name, Folding::begin()));
        tokio::spawn(async move {
            let r = tokio::select! { biased;
                r = &mut h => r,
                more = given_up(name, budget_s) => { degraded(name, &format!("{why}, {more}")); not_late(name); h.await }
            };
            // in a task of its own: a panic in it must not leave the part "starting" for ever
            if let Some(v) = ended(name, r) { if ended(name, tokio::spawn(up(v)).await) == Some(true) { runs(name); eprintln!("backplane-hub: {name}: started late, and running"); } }
            not_late(name);
        });
    }
}
fn panic_text(e: tokio::task::JoinError) -> String { e.try_into_panic().ok().map_or("unknown".into(), |p| p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown".into())) }
/// `step` for a part that does not wait for anything.
pub fn step_now<T>(name: &'static str, f: impl FnOnce() -> T) -> Option<T> {
    if skipped(name) { degraded(name, "skipped in safe mode: it stopped the last start"); return None }
    phase(&format!("step:{name}"));
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { injected(name); f() })) { Ok(v) => Some(v), Err(_) => { degraded(name, "it panicked"); None } }
}

/// Keep asking `check`, from outside what it checks. `check` should do what a real request does: take the lock, go through the task.
pub fn watch(name: &'static str, check: impl Fn() -> Fut<'static, ()> + Send + Sync + 'static) {
    let last = Arc::new(AtomicU64::new(mono_s()));
    WATCHED.lock().unwrap_or_else(|e| e.into_inner()).push((name, last.clone()));
    tokio::spawn(async move { loop {
        if tokio::time::timeout(Duration::from_secs(WATCH_TIMEOUT_S), check()).await.is_ok() { last.store(mono_s(), Relaxed); } else { eprintln!("backplane-hub: {name} did not answer in {WATCH_TIMEOUT_S} s"); }
        tokio::time::sleep(Duration::from_secs(WATCH_EVERY_S)).await;
    } });
}
/// What stopped answering (none: the hub is well).
pub fn hung_at(rows: &[(&str, u64)], now: u64) -> Vec<String> { rows.iter().filter(|(_, at)| now.saturating_sub(*at) > WATCH_STALE_S).map(|(n, _)| n.to_string()).collect() }
fn hung() -> Vec<String> { let w = WATCHED.lock().unwrap_or_else(|e| e.into_inner()); hung_at(&w.iter().map(|(n, t)| (*n, t.load(Relaxed))).collect::<Vec<_>>(), mono_s()) }

static FOLDING: AtomicU64 = AtomicU64::new(0);
/// A fold of history is still running after the hub began to serve. `/healthz` says so, and the guard does not begin counting a build as proven until it is over: a crash at the end of a long fold is the start failing.
pub struct Folding;
impl Folding { pub fn begin() -> Folding { FOLDING.fetch_add(1, Relaxed); Folding } }
impl Drop for Folding { fn drop(&mut self) { FOLDING.fetch_sub(1, Relaxed); } }

/// Whether the start is over (the hub serves).
pub fn is_ready() -> bool { READY.load(Relaxed) }
/// The start is over: from here the hub answers everything.
pub fn ready() { READY.store(true, Relaxed); phase("ready"); }

/// GET /healthz: for the guard and anyone who wants to know, so no credential and nothing private. 200: serving. 503: starting, or something inside stopped.
pub fn health() -> (&'static str, Value) {
    let (hung, degraded, late) = (hung(), degraded_list(), late_list());
    let status = if !READY.load(Relaxed) { "starting" } else if !hung.is_empty() { "hung" } else if !degraded.is_empty() || !late.is_empty() { "degraded" } else { "ok" };
    let code = if matches!(status, "ok" | "degraded") { "200 OK" } else { "503 Service Unavailable" };
    let phase = dir().and_then(|d| std::fs::read_to_string(d.join("phase")).ok()).unwrap_or_default();
    let mut v = json!({"status": status, "phase": phase.trim(), "safe": safe(), "control": 1, "guarded": supervised(), "folding": FOLDING.load(Relaxed), "hung": hung, "degraded": degraded.iter().map(|(w, _)| w).collect::<Vec<_>>(), "late": late});
    // a 0.14 home coming across: well, and not yet proven (it holds a Folding too); the guard and the watchdog read it as progress, never as a hang
    if let Some(m) = crate::import014::migrating() { v["migrating"] = m; }
    (code, v)
}

/// Before the hub exists: the listener is bound first, and this answers it until the start is over. A client treats it as "not yet", as it would a refused connection.
pub async fn answer_early(mut s: tokio::net::TcpStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut b = [0u8; 2048];
    let n = tokio::time::timeout(Duration::from_secs(3), s.read(&mut b)).await.ok().and_then(Result::ok).unwrap_or(0);
    let head = String::from_utf8_lossy(&b[..n]);
    let (_, body) = health();
    let body = if head.starts_with("GET /healthz") { body } else { json!({"status": "starting", "phase": body["phase"]}) }.to_string();
    let out = format!("HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nRetry-After: 2\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = s.write_all(out.as_bytes()).await; let _ = s.shutdown().await;
}

/// `guard/status.json`, the last incidents and this hub's own view, as clients get them. The same shape rescue answers with.
pub fn status(home: &Path) -> Value {
    let g = home.join("guard");
    let st: Value = std::fs::read_to_string(g.join("status.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let lines = std::fs::read_to_string(g.join("incidents.jsonl")).unwrap_or_default();
    let all: Vec<Value> = lines.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let (_, h) = health();
    json!({"guard": st, "incidents": all[all.len().saturating_sub(5)..], "hub": h, "guarded": supervised(), "watcher": crate::restarting::watcher(home)})
}
/// Why the hub was last restarted, when something went wrong in the last hour: for the uberbot's turn.
pub fn last_why(home: &Path) -> String {
    let s = status(home); let last = open_incident(&s);
    if last["at"].as_u64().map_or(true, |at| now_s().saturating_sub(at) >= 3600) { return String::new() }
    format!("{}: {}", last["what"].as_str().unwrap_or(""), last["did"].as_str().unwrap_or(""))
}
/// The newest incident still open: a record that `clears` an alert (the guard's "Disk has room again") closes it, and is no news itself.
fn open_incident(s: &Value) -> Value { open_incident_for(s, &[]) }
fn open_incident_for(s: &Value, skip: &[&str]) -> Value {
    let mut cleared: Vec<&str> = skip.to_vec();
    for i in s["incidents"].as_array().map(|a| a.as_slice()).unwrap_or(&[]).iter().rev() {
        if let Some(c) = i["clears"].as_str() { cleared.push(c); continue }
        if cleared.contains(&i["what"].as_str().unwrap_or("")) { continue }
        return i.clone();
    }
    Value::Null
}
/// (Only the agents' start can be late, `Late`.)
const LATE_NOTICE: &str = "The agents are still starting.";
/// What a client shows about the hub, and when: `text` empty means all is well.
pub fn notice(s: &Value) -> Value {
    let safe = s["hub"]["safe"] == true; let degraded = s["hub"]["degraded"].as_array().map_or(0, Vec::len) > 0;
    let late = s["hub"]["late"].as_array().map_or(false, |l| !l.is_empty());
    let last = open_incident_for(s, &["Hub is down"]);
    let fresh = last["at"].as_u64().map_or(false, |at| now_s().saturating_sub(at) < 3600);
    let text = if safe { format!("Safe mode: agents, routines and bots are paused. {}", last["why"].as_str().unwrap_or("")) }
        else if degraded { format!("Hub is running without {}.", s["hub"]["degraded"].as_array().map_or(String::new(), |a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))) }
        else if late { LATE_NOTICE.to_string() }
        else if fresh { format!("{}: {}", last["what"].as_str().unwrap_or(""), last["did"].as_str().unwrap_or("")) }
        else if s["watcher"] == false { crate::restarting::NO_WATCHER.to_string() }
        else { String::new() };
    json!({"text": text.trim(), "tone": if safe || degraded || (text == crate::restarting::NO_WATCHER) { "warn" } else { "info" }, "actions": s["guard"]["actions"]})
}

/// `/hub/status` and `/hub/control`. Control writes the guard a request and waits for its answer; it needs nothing from the views, the presenter or the agents, so it works when they do not.
pub struct Routes;
fn reply(status: &'static str, v: Value) -> HttpReply { HttpReply { status, ctype: "application/json".into(), extra: "Cache-Control: no-store\r\n".into(), body: v.to_string().into_bytes() } }
impl HttpHandler for Routes {
    fn routes(&self) -> &'static [&'static str] { &["/hub/status", "/hub/control"] }
    fn own_auth(&self) -> bool { true }
    fn body_max(&self) -> usize { 16 << 10 }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            let (person, machine) = (hub.auth.allowed(req), own_machine(req));
            if !person && !machine { return reply("401 Unauthorized", json!({"ok": false, "text": "this Backplane needs its pairing token"})) }
            if req.route() == "/hub/status" { let mut s = status(&hub.cfg.home); s["notice"] = notice(&s); return reply("200 OK", s) }
            if req.method != "POST" { return reply("405 Method Not Allowed", json!({"ok": false, "text": "POST"})) }
            let b: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let s = |k: &str| b[k].as_str().unwrap_or("").to_string();
            if !s("machine").is_empty() { return forward(hub, &s("machine"), &req.body).await }
            control(&hub.cfg.home, &s("action"), &s("build"), "remote").await
        })
    }
}

/// Actions accepted over `/hub/control` and `hub.control`. `stop` is intentionally excluded:
/// remote clients must never be able to stop the hub (`stop` is local-only via CLI or OS tray).
fn control_action_allowed(action: &str) -> bool {
    matches!(action, "restart" | "normal" | "safe" | "rollback" | "use" | "update")
}

/// Hand the guard a request and bring back what it said. `from`: "remote" for a client or another machine (the guard's limits apply), "local" for the hub's own
/// updater, which stages a build that has never run here.
pub async fn control(home: &Path, action: &str, build: &str, from: &str) -> HttpReply {
    if !supervised() { return reply("409 Conflict", json!({"ok": false, "text": "this hub runs without a guard: restart it at its machine"})) }
    if !control_action_allowed(action) { return reply("409 Conflict", json!({"ok": false, "text": "no such action here"})) } // `stop` only at the machine
    let id = format!("h{}-{}", crate::hub::now_ms(), std::process::id());
    let g = home.join("guard");
    let body = json!({"id": id, "action": action, "build": build, "from": from, "at": now_s()}).to_string();
    match ask(&g, &id, &body) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return reply("409 Conflict", json!({"ok": false, "text": e.to_string()})),
        Err(_) => return reply("503 Service Unavailable", json!({"ok": false, "text": "cannot reach the guard: the disk may be full"})),
        Ok(()) => {}
    }
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let lr = std::fs::read_to_string(g.join("status.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).map_or(Value::Null, |v| v["lastRequest"].clone());
        if lr["id"] == id.as_str() { return reply(if lr["ok"] == true { "202 Accepted" } else { "409 Conflict" }, json!({"ok": lr["ok"], "text": lr["text"]})) }
    }
    reply("503 Service Unavailable", json!({"ok": false, "text": "the guard did not answer"}))
}

/// Whether a live guard currently holds `<home>/guard/lock`.
pub fn guard_lock_held(guard_dir: &Path) -> bool {
    let Ok(f) = std::fs::File::open(guard_dir.join("lock")) else { return false };
    match f.try_lock() {
        Ok(()) => { let _ = f.unlock(); false }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(_) => false,
    }
}

/// Default timeout when the local tray asks the supervising guard to stop.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Ask the local guard supervising `home` to stop both the hub and itself (used only by the
/// local OS tray's "Quit Backplane" action, never exposed over HTTP/WS `/hub/control`).
/// Returns `true` if the guard acknowledged the stop request within `timeout`, `false` if no
/// guard holds `guard/lock` or the guard did not answer in time.
pub async fn request_stop_at(home: &Path, timeout: Duration) -> bool {
    let g = home.join("guard");
    if !guard_lock_held(&g) {
        return false;
    }
    let id = format!("h{}-{}", crate::hub::now_ms(), std::process::id());
    let body = json!({"id": id, "action": "stop", "build": "", "from": "local", "at": now_s()}).to_string();
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match ask(&g, &id, &body) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if tokio::time::Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(_) => return false,
        }
    }
    loop {
        let lr = std::fs::read_to_string(g.join("status.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .map_or(Value::Null, |v| v["lastRequest"].clone());
        if lr["id"] == id.as_str() {
            return lr["ok"] == true;
        }
        if tokio::time::Instant::now() >= deadline {
            // Leave `guard/request` intact if a busy guard hasn't polled it yet: once the hub
            // exits, the guard's post-exit check in `go()` / `one_run()` still honors the stop
            // instead of respawning the hub, and a freshly started guard clears stale requests.
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The guard's request file, one at a time (as `backplane hub` writes it, native/guard store.rs): one already waiting is never replaced, unless it is too old to be read.
pub fn ask(g: &Path, id: &str, body: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(g)?;
    let (r, t) = (g.join("request"), g.join(format!(".request.{id}")));
    std::fs::write(&t, body)?;
    let out = match std::fs::hard_link(&t, &r) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let stale = std::fs::metadata(&r).and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).map_or(true, |a| a.as_secs() >= 30);
            if stale { crate::plat::fs::rename(&t, &r) } else { Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "another request is waiting for the guard: try again in a moment")) }
        }
        o => o,
    };
    let _ = std::fs::remove_file(&t); out
}

/// A signed request from one of the owner's own linked machines.
fn own_machine(req: &Req) -> bool {
    let (peer, ts, sig) = (req.header("x-backplane-peer"), req.header("x-backplane-timestamp"), req.header("x-backplane-signature"));
    let (Some(p), Ok(ts)) = (crate::net::start::peering(), ts.parse::<u64>()) else { return false };
    if peer.is_empty() || !p.table.with(|t| t.peer(peer).map_or(false, |r| !r.revoked) && t.verified(peer)) { return false }
    crate::net::sign::check(&crate::net::botnet::peer_secret(&p.home, peer), now_s(), ts, &String::from_utf8_lossy(&req.body), sig)
}
/// Restart another of the owner's machines from this one. If its hub is down its guard answers on the same address, with the same signature.
async fn forward(hub: &Arc<Hub>, machine: &str, body: &[u8]) -> HttpReply {
    let Some(p) = crate::net::start::peering() else { return reply("409 Conflict", json!({"ok": false, "text": "no linked machines here"})) };
    let found = p.table.with(|t| t.live().into_iter().find(|x| (x.id == machine || x.name == machine) && t.verified(&x.id)).map(|x| (x.id, x.url)));
    let Some((link, url)) = found else { return reply("409 Conflict", json!({"ok": false, "text": "not one of your linked machines"})) };
    let mut b: Value = serde_json::from_slice(body).unwrap_or(Value::Null); if let Some(o) = b.as_object_mut() { o.remove("machine"); }
    let r = crate::net::botnet::to_peer(&hub.cfg.home, &url, &link, now_s(), "/hub/control", true, &b.to_string()).await;
    let text = serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v["text"].as_str().map(str::to_string)).unwrap_or_else(|| format!("{machine} did not answer"));
    reply(if r.code == 202 || r.code == 200 { "202 Accepted" } else { "409 Conflict" }, json!({"ok": r.code == 202 || r.code == 200, "text": text}))
}

/// What the app and the phones are told once the hub is up, and the watch on the writer, the read model and the live pairing rescue will need if the hub goes down.
pub fn start(hub: &Arc<Hub>) {
    hub.register_http(Arc::new(Routes)); hub.register_rpc(Arc::new(Rpc));
    { let h = hub.clone(); watch("writer", move || { let h = h.clone(); Box::pin(async move { let _ = h.commit_many(&[]).await; }) }); }
    { let h = hub.clone(); watch("model", move || { let h = h.clone(); Box::pin(async move { drop(h.model.read().await); }) }); }
    let h = hub.clone();
    tokio::spawn(async move { loop {
        let s = status(&h.cfg.home); let n = notice(&s);
        h.set_info("hub.notice", &if n["text"] == "" { String::new() } else { n.to_string() }).await;
        if let Some(p) = crate::net::start::peering() {
            let ids: Vec<String> = p.table.with(|t| t.live().into_iter().filter(|x| t.verified(&x.id)).map(|x| x.id).collect());
            put("peers.json", &json!({"peers": ids}).to_string());
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    } });
}

/// `hub.status` and `hub.control` on a socket: the same answers as the HTTP routes, for clients that hold only a socket. The socket is already signed in.
pub struct Rpc;
impl crate::api::RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["hub.status", "hub.control"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a crate::api::Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if method == "hub.status" { let mut s = status(&hub.cfg.home); s["notice"] = notice(&s); return vec![json!({"t": "reply", "id": id, "ok": true, "result": s})] }
            let g = |k: &str| p[k].as_str().unwrap_or("").to_string();
            let r = if g("machine").is_empty() { control(&hub.cfg.home, &g("action"), &g("build"), "remote").await } else { forward(hub, &g("machine"), p.to_string().as_bytes()).await };
            let v: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            vec![json!({"t": "reply", "id": id, "ok": v["ok"] == true, "result": v, "error": if v["ok"] == true { Value::Null } else { v["text"].clone() }})]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_waiting_request_is_never_replaced() {
        let g = crate::plat::tmp::uncreated("ask");
        ask(&g, "a", "{\"id\":\"a\"}").unwrap();
        let e = ask(&g, "b", "{\"id\":\"b\"}").unwrap_err(); assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(g.join("request")).unwrap(), "{\"id\":\"a\"}", "the first one still waits");
        std::fs::remove_file(g.join("request")).unwrap(); ask(&g, "c", "c").unwrap(); assert_eq!(std::fs::read_to_string(g.join("request")).unwrap(), "c", "taken: the next one goes in");
        assert_eq!(std::fs::read_dir(&g).unwrap().count(), 1, "no temp files left");
    }
    #[tokio::test] async fn a_step_that_panics_or_hangs_costs_only_itself() {
        assert_eq!(step("ok", 5, async { 7 }).await, Some(7));
        assert_eq!(step("boom", 5, async { if true { panic!("x") } 1 }).await, None);
        assert_eq!(step("slow", 0, async { tokio::time::sleep(Duration::from_secs(30)).await; 1 }).await, None);
        let d = degraded_list(); assert!(d.iter().any(|(w, y)| w == "boom" && y.contains("panicked")), "{d:?}"); assert!(d.iter().any(|(w, y)| w == "slow" && y.contains("no answer")));
        assert_eq!(step_now("ok2", || 1), Some(1)); assert_eq!(step_now("boom2", || -> i32 { panic!("y") }), None);
    }
    fn late<T: Send + 'static>(name: &'static str, f: impl std::future::Future<Output = T> + Send + 'static) -> Late<T> { Late { name, budget_s: 1, why: "no answer in 1 s".into(), task: tokio::spawn(f) } }
    fn down(name: &str) -> Option<String> { degraded_list().into_iter().find(|(w, _)| w == name).map(|x| x.1) }
    async fn until(f: impl Fn() -> bool) -> bool { for _ in 0..200 { if f() { return true } tokio::time::sleep(Duration::from_millis(50)).await } false }
    #[tokio::test] async fn a_step_out_of_time_can_be_waited_for() {
        assert!(matches!(step_or_late("in-time", 5, async { 7 }).await, Step::Done(7)));
        assert!(matches!(step_or_late("late-boom", 5, async { if true { panic!("x") } 1 }).await, Step::Failed)); assert!(down("late-boom").is_some());
        let Step::Late(l) = step_or_late("late-out", 0, async { tokio::time::sleep(Duration::from_secs(3)).await; 7 }).await else { panic!("not late") };
        assert_eq!(l.task.await.unwrap(), 7, "it was never stopped");
    }
    #[tokio::test] async fn a_late_part_is_starting_until_all_of_it_is_up() {
        let (go, wait) = tokio::sync::oneshot::channel::<()>(); let (fin, last) = tokio::sync::oneshot::channel::<()>();
        late("late-ok", async { let _ = wait.await; 7 }).end(|v| async move { assert_eq!(v, 7); let _ = last.await; true });
        assert!(late_list().contains(&"late-ok") && down("late-ok").is_none()); assert!(health().1["folding"].as_u64().unwrap() > 0, "no build is proven meanwhile");
        go.send(()).unwrap(); tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(late_list().contains(&"late-ok"), "its start is through, what hangs on it is not set up yet");
        fin.send(()).unwrap(); assert!(until(|| !late_list().contains(&"late-ok")).await); assert!(down("late-ok").is_none());
    }
    #[tokio::test] async fn a_late_part_that_fails_is_said_to_be_down() {
        late("late-panic", async { if true { panic!("x") } }).end(|_| async { true });
        late("late-error", async {}).end(|_| async { degraded("late-error", "its own words"); false });
        late("late-up", async {}).end(|_| async { if true { panic!("while it was set up") } true });
        assert!(until(|| !late_list().iter().any(|n| ["late-panic", "late-error", "late-up"].contains(n))).await);
        assert!(down("late-panic").unwrap().contains("panicked")); assert_eq!(down("late-error").as_deref(), Some("its own words")); assert!(down("late-up").unwrap().contains("while it was set up"));
    }
    #[tokio::test] async fn a_late_part_is_down_after_its_budgets_and_up_when_it_comes() {
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        late("late-long", async { let _ = wait.await; }).end(|_| async { true });
        tokio::time::sleep(Duration::from_secs(2)).await; assert!(down("late-long").is_none() && late_list().contains(&"late-long"));
        assert!(until(|| down("late-long").is_some()).await); assert!(until(|| !late_list().contains(&"late-long")).await);
        go.send(()).unwrap(); assert!(until(|| down("late-long").is_none()).await, "better late than never: it runs, and nothing says otherwise");
    }
    #[test] fn clients_are_told_a_late_start_is_a_start() {
        let s = |late: Value, down: Value| json!({"guard": null, "incidents": [], "hub": {"safe": false, "late": late, "degraded": down}});
        let n = notice(&s(json!(["agents"]), json!([]))); assert_eq!((n["text"].as_str(), n["tone"].as_str()), (Some(LATE_NOTICE), Some("info")));
        assert_eq!(notice(&s(json!(["agents"]), json!(["bots"])))["text"], "Hub is running without bots.", "what is really down goes first");
        assert_eq!(notice(&s(json!([]), json!([])))["text"], "");
    }
    #[tokio::test] async fn a_message_is_refused_while_no_agent_would_get_it() {
        // in a process of its own: what is down is the whole process's, and every other test's hub would say so too
        const ALONE: &str = "BACKPLANE_TEST_AWAY";
        if std::env::var_os(ALONE).is_none() {
            let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "guard::tests::a_message_is_refused_while_no_agent_would_get_it", "--nocapture"]).env(ALONE, "1").output().unwrap();
            let said = String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success() && said.contains("1 passed"), "{said}"); return
        }
        let d = crate::plat::tmp::dir("guard-away"); std::fs::write(d.join("events.jsonl"), "{\"$\":\"ThreadCreated\",\"id\":\"t\",\"project\":\"p\",\"title\":\"T\",\"at\":1}\n").unwrap();
        let hub = Hub::start(crate::hub::Cfg { home: d.to_path_buf(), version: "0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let (mut c, _) = hub.connect(true); let send = json!({"id":1,"m":"turn.start","p":{"thread":"t","text":"hello","msg":"m1"}}); let bots = json!({"id":2,"m":"bots.edit","p":{}});
        assert_eq!(hub.request(&mut c, &bots).await[0]["error"], "unknown method");
        let (go, wait) = tokio::sync::oneshot::channel::<()>(); late("agents", async { let _ = wait.await; }).end(|_| async { true });
        let n = hub.store.len();
        for m in [&send, &bots] { let r = hub.request(&mut c, m).await; assert_eq!((r[0]["ok"].as_bool(), r[0]["error"].as_str()), (Some(false), Some(AGENTS_LATE))); }
        assert!(until(|| down("agents").is_some() && !late_list().contains(&"agents")).await);
        assert_eq!(hub.request(&mut c, &send).await[0]["error"], AGENTS_DOWN); assert_eq!(hub.store.len(), n, "nothing kept that would never run");
        go.send(()).unwrap(); assert!(until(|| down("agents").is_none()).await); assert_eq!(hub.request(&mut c, &send).await[0]["ok"], true);
    }
    #[tokio::test] async fn a_step_that_still_folds_outlives_its_budget() {
        let folding = async { for _ in 0..40 { crate::store::PROGRESS.fetch_add(1, Relaxed); tokio::time::sleep(Duration::from_millis(100)).await } 7 };
        assert_eq!(step("folding", 2, folding).await, Some(7), "4 s of folding on a budget of 2 s");
    }
    #[tokio::test] async fn another_parts_fold_does_not_hold_a_hung_step() {
        // in a process of its own: a fold nobody has a name for counts for every step, and the tests beside this one fold too
        const ALONE: &str = "BACKPLANE_TEST_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "guard::tests::another_parts_fold_does_not_hold_a_hung_step", "--nocapture"]).env(ALONE, "1").output().unwrap();
            let said = String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success() && said.contains("1 passed"), "{said}"); return
        }
        let d = crate::plat::tmp::dir("guard-aside"); let p = d.join("events.jsonl"); std::fs::write(&p, "{\"$\":\"A\"}\n").unwrap(); let s = crate::store::Store::open(&p).unwrap();
        let on = Arc::new(AtomicBool::new(true));
        // (preload's thread, as `bots` folds beside the agents' step)
        { let (on, s2) = (on.clone(), s.clone()); crate::ckpt::preload("aside-other", &s, move || { while on.load(Relaxed) { s2.fold(0, "x", |_| ()); std::thread::sleep(Duration::from_millis(20)) } Some(1) }); }
        let hang = |name| step(name, 2, async { tokio::time::sleep(Duration::from_secs(6)).await; 7 });
        let all = crate::store::progress(None);
        let (hung, waits) = tokio::join!(hang("aside-hung"), hang("aside-other"));
        on.store(false, Relaxed);
        assert_eq!(hung, None, "it ends on its own budget"); assert_eq!(waits, Some(7), "the part the fold is for is waited for");
        assert!(crate::store::progress(None) > all, "the guard still sees the start at work");
    }
    #[test] fn a_step_is_given_up_when_it_stands_still_or_the_start_has_lasted_too_long() {
        let mut p = Patience::new(120, 1000, 5);
        assert_eq!(p.over(1119, 5, 119), None);
        assert_eq!(p.over(1120, 5, 120).as_deref(), Some("no answer in 120 s"), "a hang: as before, on the clock");
        let mut p = Patience::new(120, 1000, 5);
        for t in (1100..1590).step_by(100) { assert_eq!(p.over(t, t, t - 990), None, "a line folded since the last look: {t}") }
        assert_eq!(p.over(1619, 1500, 595), None); assert_eq!(p.over(1620, 1500, 599).as_deref(), Some("no answer in 620 s"), "it folded, then hung");
        let mut p = Patience::new(120, 1000, 5);
        assert_eq!(p.over(1599, 9, STEP_START_MAX_S - 1), None);
        assert!(p.over(1600, 10, STEP_START_MAX_S).unwrap().contains("still reading the log"), "folding for ever is no way to hold a start");
        let mut late = Patience::new(120, 1650, 10);
        assert_eq!(late.over(1769, 11, STEP_START_MAX_S + 169), None, "the step after it keeps its own budget"); assert!(late.over(1770, 12, STEP_START_MAX_S + 170).is_some());
        assert!(STEP_START_MAX_S + 2 * 120 < 900, "agents and bots both at their worst still end before the guard ends the start");
    }
    #[tokio::test] async fn remote_control_refuses_stop_while_local_request_stop_at_works_with_live_guard() {
        let home = crate::plat::tmp::dir("guard-stop-req");
        let g = home.join("guard");
        std::fs::create_dir_all(&g).unwrap();

        // Remote /hub/control allowlist must never accept `stop`.
        assert!(!control_action_allowed("stop"));
        assert!(!control_action_allowed("open-app"));
        for a in ["restart", "normal", "safe", "rollback", "use", "update"] {
            assert!(control_action_allowed(a), "expected {a} to be allowed");
        }
        let r = control(&home, "stop", "", "remote").await;
        assert_eq!(r.status, "409 Conflict");

        // Without a live guard holding guard/lock, request_stop_at returns false immediately
        // and does not leave a stale request file behind.
        assert!(!guard_lock_held(&g));
        assert!(!request_stop_at(&home, Duration::from_millis(200)).await);
        assert!(!g.join("request").exists(), "must not leave a stale stop request when no guard runs");

        // With a live guard holding guard/lock: writes a local `stop` request and waits for ack.
        let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(g.join("lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(guard_lock_held(&g));

        // If a busy guard hasn't answered before timeout, returns false while leaving `guard/request`
        // in place so the guard still stops cleanly when it next polls (instead of respawning).
        assert!(!request_stop_at(&home, Duration::from_millis(120)).await);
        assert!(g.join("request").exists(), "timed-out stop request must remain for busy guard to honor");
        std::fs::remove_file(g.join("request")).unwrap();

        // Simulate a live guard that takes the request and acknowledges it in status.json.
        let g_bg = g.clone();
        let responder = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while std::time::Instant::now() < deadline {
                if let Ok(raw) = std::fs::read_to_string(g_bg.join("request")) {
                    let _ = std::fs::remove_file(g_bg.join("request"));
                    let v: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(v["action"], "stop");
                    assert_eq!(v["from"], "local");
                    let id = v["id"].as_str().unwrap().to_string();
                    std::fs::write(
                        g_bg.join("status.json"),
                        json!({"state": "running", "lastRequest": {"id": id, "ok": true, "text": "stopping", "at": 1}}).to_string(),
                    ).unwrap();
                    return true;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            false
        });

        assert!(request_stop_at(&home, Duration::from_secs(2)).await);
        assert!(responder.join().unwrap(), "responder should have received local stop request");
        drop(lock);
        // The lock belongs to the open file, and a child another test forked holds a copy of it
        // until it execs (close-on-exec closes it only then): give that a moment.
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while guard_lock_held(&g) && std::time::Instant::now() < until { std::thread::sleep(Duration::from_millis(20)); }
        assert!(!guard_lock_held(&g));
    }
}
