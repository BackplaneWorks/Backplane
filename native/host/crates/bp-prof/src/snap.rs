//! Snapshots: every `interval` the threads' values are drained into one JSON line (schema [`crate::SCHEMA`]) appended to
//! `<home>/dev-profile/<app>.jsonl`, rotated at [`crate::ROTATE_BYTES`] keeping [`crate::KEEP_FILES`] files. The same drains feed the live view
//! (cumulative since start, and the last few seconds for the HUD), held in bounded memory.
use crate::{drain, gauges, hist::Hist, site_of, slow_ring, Local, Slow};
use serde_json::{json, Map, Value};
use std::{collections::{HashMap, VecDeque}, io::Write, path::{Path, PathBuf}, sync::{Mutex, OnceLock}, time::{Duration, Instant}};

/// What a snapshot is tagged with.
pub struct Config {
    /// `hub` or `gpui`
    pub app: &'static str,
    /// the Backplane home: snapshots go in `<home>/dev-profile/`
    pub home: PathBuf,
    /// the commit the binary was built from
    pub commit: String,
    /// the build had uncommitted changes (the commit alone does not say what was measured)
    pub dirty: bool,
    pub interval: Duration,
    /// the dataset's size (threads, projects, settings...), read at each snapshot
    pub scale: Option<Box<dyn Fn() -> Value + Send + Sync>>,
}
pub fn dir_of(home: &Path) -> PathBuf { home.join("dev-profile") }

struct Live {
    cfg: Option<Config>,
    started_ms: u64,
    last: Instant,
    /// since start
    cum: HashMap<&'static str, Hist>,
    cum_counters: HashMap<&'static str, u64>,
    /// since the last snapshot
    win: Local,
    win_slow: Vec<Slow>,
    /// recent drains (at most 10 s, 40 entries), for "the last few seconds"
    recent: VecDeque<(Instant, Vec<(&'static str, u64, u64, u64, Vec<(u16, u32)>)>, Vec<(&'static str, u64)>)>,
}
fn live_state() -> &'static Mutex<Live> {
    static L: OnceLock<Mutex<Live>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(Live { cfg: None, started_ms: crate::now_ms(), last: Instant::now(), cum: HashMap::new(), cum_counters: HashMap::new(), win: Local::default(), win_slow: vec![], recent: VecDeque::new() }))
}
/// Moves what the threads recorded into the window, the cumulative totals and the recent ring.
fn pump(l: &mut Live) {
    let d = drain();
    let now = Instant::now();
    let rec = d.hists.iter().map(|(k, h)| (*k, h.n, h.sum, h.max, h.sparse())).collect::<Vec<_>>();
    let rc = d.counters.iter().map(|(k, c)| (*k, *c)).collect::<Vec<_>>();
    if !rec.is_empty() || !rc.is_empty() { l.recent.push_back((now, rec, rc)); }
    while l.recent.len() > 40 || l.recent.front().is_some_and(|x| now.duration_since(x.0) > Duration::from_secs(10)) { l.recent.pop_front(); }
    for (k, h) in &d.hists { match l.cum.get_mut(k) { Some(x) => x.merge(h), None => { l.cum.insert(k, h.clone()); } } }
    for (k, c) in &d.counters { *l.cum_counters.entry(k).or_insert(0) += c }
    l.win.absorb(d);
    l.win_slow.extend(slow_ring().lock().unwrap().drain(..));
    if l.win_slow.len() > crate::SLOW_CAP { l.win_slow.sort_by(|a, b| b.dur_ns.cmp(&a.dur_ns)); l.win_slow.truncate(crate::SLOW_CAP); }
}

/// Starts the snapshot thread (once per process). Returns the folder written to.
pub fn start(cfg: Config) -> PathBuf {
    let dir = dir_of(&cfg.home); let _ = std::fs::create_dir_all(&dir);
    let every = cfg.interval.max(Duration::from_secs(1));
    { let mut l = live_state().lock().unwrap(); if l.cfg.is_some() { return dir } l.cfg = Some(cfg); l.last = Instant::now(); }
    let _ = std::thread::Builder::new().name("bp-prof".into()).spawn(move || loop { std::thread::sleep(every); flush_now(); });
    eprintln!("dev-profile: ON ({}), snapshots every {}s in {}", crate::MARKER, every.as_secs(), dir.display());
    dir
}

/// Writes a snapshot now (the timer's, and on exit). Returns it.
pub fn flush_now() -> Option<Value> {
    let mut l = live_state().lock().unwrap();
    pump(&mut l);
    l.cfg.as_ref()?;
    let win = std::mem::take(&mut l.win); let slow = std::mem::take(&mut l.win_slow);
    let window_ms = l.last.elapsed().as_millis() as u64; l.last = Instant::now();
    let cfg = l.cfg.as_ref()?;
    if win.hists.is_empty() && win.counters.is_empty() && slow.is_empty() { return None }
    let mut snap = snapshot(cfg, l.started_ms, window_ms, &win.hists, &win.counters, &slow);
    let dir = dir_of(&cfg.home); let name = format!("{}.jsonl", cfg.app);
    drop(l);
    let held = crate::take_long_holds();
    let keep = !held.is_empty() || slow.iter().any(|s| s.dur_ns >= KEEP_NS);
    snap["long_holds"] = json!(held);
    let line = snap.to_string();
    append(&dir, &name, &line);
    if keep { append(&dir.join("slowest"), &name, &line) } // (a folder of its own: the reports read the first one, and count a window once)
    Some(snap)
}
/// A window with a call at least this slow, or with a long hold, is also written under `slowest/`, which only such windows push out.
const KEEP_NS: u64 = 250_000_000;
fn append(dir: &Path, name: &str, line: &str) {
    let _ = std::fs::create_dir_all(dir); let path = dir.join(name);
    rotate(&path, line.len() as u64);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) { let _ = writeln!(f, "{line}"); }
}
/// A snapshot measured elsewhere (the web client's, posted to the hub: `dev.profile.web`), written as `<home>/dev-profile/<app>.jsonl` with the
/// same schema and rotation. Names are bounded by the caller.
pub fn write_external(home: &Path, app: &str, commit: &str, dirty: bool, window_ms: u64, spans: &[(String, Hist)], counters: &[(String, u64)], platform: Value) -> Value {
    let mut sp: Vec<Value> = spans.iter().map(|(k, h)| { let mut v = h.to_json(); v["name"] = json!(k); v }).collect(); sp.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let snap = json!({"schema_version": crate::SCHEMA, "kind": "bp-prof.snapshot", "app": app, "commit": commit, "dirty": dirty, "ts_ms": crate::now_ms(), "window_ms": window_ms,
        "platform": platform, "spans": sp, "counters": counters.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<String, Value>>(), "slow": []});
    let dir = dir_of(home); let _ = std::fs::create_dir_all(&dir); let path = dir.join(format!("{app}.jsonl")); let line = snap.to_string();
    rotate(&path, line.len() as u64);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) { let _ = writeln!(f, "{line}"); }
    snap
}
/// `<app>.jsonl` past the cap becomes `<app>.1.jsonl`, the older ones shift up, the oldest past KEEP_FILES goes.
fn rotate(path: &Path, adding: u64) {
    let len = std::fs::metadata(path).map_or(0, |m| m.len());
    if len + adding <= crate::ROTATE_BYTES { return }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("x").to_string(); let dir = path.parent().unwrap_or(Path::new("."));
    let nth = |i: usize| dir.join(format!("{stem}.{i}.jsonl"));
    let _ = std::fs::remove_file(nth(crate::KEEP_FILES - 1));
    for i in (1..crate::KEEP_FILES - 1).rev() { let _ = std::fs::rename(nth(i), nth(i + 1)); }
    let _ = std::fs::rename(path, nth(1));
}

fn span_json(name: &str, h: &Hist) -> Value {
    let mut v = h.to_json();
    if let Some((file, line, module)) = site_of(name) { v["site"] = json!(format!("{file}:{line}")); v["module"] = json!(module); }
    v["name"] = json!(name); v
}
pub(crate) fn slow_json(s: &Slow) -> Value {
    let cost = s.cost.map(|c| json!({"on_ns": c.on, "cpu_ns": c.cpu, "runq_ns": c.runq, "blocked_ns": c.blocked(), "majflt": c.majflt, "minflt": c.minflt}));
    json!({"name": s.name, "at_ms": s.at_ms, "dur_ns": s.dur_ns, "note": s.note, "cost": cost,
        "nodes": s.nodes.iter().map(|n| json!([n.name, n.parent, n.start_ns, n.dur_ns, n.n])).collect::<Vec<_>>(),
        "overflow": s.overflow.iter().map(|(k, c, d)| json!([k, c, d])).collect::<Vec<_>>()})
}
fn snapshot(cfg: &Config, started_ms: u64, window_ms: u64, hists: &HashMap<&'static str, Hist>, counters: &HashMap<&'static str, u64>, slow: &[Slow]) -> Value {
    let mut spans: Vec<Value> = hists.iter().map(|(k, h)| span_json(k, h)).collect(); spans.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let mut c = Map::new(); let mut ck: Vec<_> = counters.iter().collect(); ck.sort(); for (k, v) in ck { c.insert(k.to_string(), json!(v)); }
    let mut g = Map::new(); { let gg = gauges().lock().unwrap(); let mut gk: Vec<_> = gg.iter().collect(); gk.sort_by(|a, b| a.0.cmp(b.0)); for (k, (last, max)) in gk { g.insert(k.to_string(), json!({"last": last, "max": max})); } }
    json!({
        "schema_version": crate::SCHEMA, "kind": "bp-prof.snapshot", "app": cfg.app, "commit": cfg.commit, "dirty": cfg.dirty, "ts_ms": crate::now_ms(), "started_ms": started_ms, "window_ms": window_ms,
        "pid": std::process::id(), "platform": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH, "debug": cfg!(debug_assertions)},
        "rss_bytes": crate::rss_bytes(), "scale": cfg.scale.as_ref().map_or(Value::Null, |f| f()),
        "spans": spans, "counters": c, "counter_sites": counters.keys().filter_map(|k| site_of(k).map(|(f, l, _)| (k.to_string(), json!(format!("{f}:{l}"))))).collect::<Map<String, Value>>(), "gauges": g, "slow": slow.iter().map(slow_json).collect::<Vec<_>>(),
    })
}

/// The process's profile since it started, shaped like one snapshot (window_ms: the whole run), slow traces those not yet written plus the ring's.
pub fn live() -> Value {
    let mut l = live_state().lock().unwrap(); pump(&mut l);
    let cfg = Config { app: l.cfg.as_ref().map_or("unknown", |c| c.app), home: PathBuf::new(), commit: l.cfg.as_ref().map_or(String::new(), |c| c.commit.clone()), dirty: l.cfg.as_ref().map_or(false, |c| c.dirty), interval: Duration::ZERO, scale: None };
    let scale = l.cfg.as_ref().and_then(|c| c.scale.as_ref()).map_or(Value::Null, |f| f());
    let mut v = snapshot(&cfg, l.started_ms, crate::now_ms().saturating_sub(l.started_ms), &l.cum, &l.cum_counters, &l.win_slow); v["scale"] = scale; v
}
/// The last `secs` seconds (at most 10): spans and counters, for the HUD. Pumps first, so call it at most a few times a second.
pub fn live_recent(secs: u64) -> (Vec<(&'static str, Hist)>, Vec<(&'static str, u64)>, f64) {
    let mut l = live_state().lock().unwrap(); pump(&mut l);
    let cut = Instant::now() - Duration::from_secs(secs.min(10));
    let mut h: HashMap<&'static str, Hist> = HashMap::new(); let mut c: HashMap<&'static str, u64> = HashMap::new(); let mut first = Instant::now();
    for (t, rec, rc) in l.recent.iter().filter(|x| x.0 >= cut) {
        if *t < first { first = *t }
        for (k, n, s, m, b) in rec { h.entry(k).or_default().merge_sparse(*n, *s, *m, b) }
        for (k, n) in rc { *c.entry(k).or_insert(0) += n }
    }
    let span = Instant::now().duration_since(first).as_secs_f64().max(secs.min(10) as f64 / 4.0).max(0.25);
    (h.into_iter().collect(), c.into_iter().collect(), span)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Snapshots start once in a process, for whichever test comes first: one home and one config for all, the home empty.
    fn started() -> PathBuf {
        let home = std::env::temp_dir().join(format!("bp-prof-snap-{}", std::process::id())); let _ = std::fs::remove_dir_all(&home);
        start(Config { app: "test", home: home.clone(), commit: "abc1234".into(), dirty: false, interval: Duration::from_secs(3600), scale: Some(Box::new(|| json!({"threads": 3}))) });
        home
    }
    #[test] fn a_snapshot_is_tagged_and_carries_real_spans() {
        let _s = crate::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let home = started();
        { let _s = crate::Span::named("rpc.test.snap"); std::thread::sleep(Duration::from_millis(2)); }
        let s = flush_now().expect("a snapshot");
        assert_eq!(s["schema_version"], 1); assert_eq!(s["commit"], "abc1234"); assert_eq!(s["scale"]["threads"], 3); assert!(s["ts_ms"].as_u64().unwrap() > 0);
        let sp = s["spans"].as_array().unwrap().iter().find(|x| x["name"] == "rpc.test.snap").unwrap(); assert!(sp["sum_ns"].as_u64().unwrap() >= 2_000_000);
        let file = std::fs::read_to_string(home.join("dev-profile/test.jsonl")).unwrap(); assert_eq!(file.lines().count(), 1);
        assert!(live()["spans"].as_array().unwrap().iter().any(|x| x["name"] == "rpc.test.snap"), "the live view keeps the run's totals");
        let _ = std::fs::remove_dir_all(&home);
    }
    /// A long hold says who let the lock go; a short one is only counted. Its window is kept where the ordinary ones do not push it out.
    #[test] fn a_long_hold_names_its_holder_and_its_window_is_kept() {
        let _s = crate::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let home = started();
        static M: Mutex<()> = Mutex::new(());
        #[inline(never)] fn holds_for(ms: u64) { let _g = crate::LockTimer::start("lock.wait.test.m", "lock.hold.test.m").acquired(M.lock().unwrap()); std::thread::sleep(Duration::from_millis(ms)); }
        let _ = flush_now(); let kept = home.join("dev-profile/slowest/test.jsonl"); let _ = std::fs::remove_file(&kept);
        holds_for(1); let s = flush_now().unwrap(); assert_eq!(s["long_holds"], json!([])); assert!(!kept.exists());
        holds_for(60); let s = flush_now().unwrap(); let h = &s["long_holds"][0];
        assert_eq!((&h["name"], &h["moved"]), (&json!("lock.hold.test.m"), &json!(false))); assert!(h["dur_ns"].as_u64().unwrap() >= 60_000_000);
        // Windows MSVC builds with CARGO_PROFILE_DEV_DEBUG=0 have no PDB beside them (`<unknown>` for every frame), or one of public symbols alone, which names a private
        // function after the nearest public one: the name is required where the backtrace knows lines (always on Unix, and on Windows builds with debug info).
        let has_symbols = !cfg!(windows) || std::backtrace::Backtrace::force_capture().to_string().contains("snap.rs:");
        if has_symbols {
            assert!(h["by"][0].as_str().unwrap().contains("holds_for"), "{h}");
        } else {
            let by = h["by"].as_array().unwrap();
            assert!(!by.is_empty(), "{h}");
        }
        assert_eq!(std::fs::read_to_string(&kept).unwrap().lines().count(), 1);
        assert_eq!(crate::report::load_dir(&home.join("dev-profile")).iter().filter(|x| x["long_holds"][0].is_object()).count(), 1, "a report counts the window once");
        let _ = std::fs::remove_dir_all(&home);
    }
}
