//! `backplane-hub --prefold --home DIR`: a new build folds the log for the checkpoints it would reject, while the hub of the old build still runs, so its own start folds only the last
//! lines (docs/STARTUP.md, "Folding before the switch"). It reads the log and writes only `<home>/ckpt-spare/`; the folds are the hub's own, called step by step.
//! `take` is the other half: the new hub's start puts a spare checkpoint in the place of one it would reject. The loaders then check it as they check any other.
use crate::ckpt::{self, stamps};
use crate::store::Store;
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const FLAG: &str = "--prefold";
pub const DIR: &str = "ckpt-spare";
const USAGE: &str = "usage: backplane-hub --prefold --home DIR [--seconds N] [--memory MB]\n";
/// Not now: no room, no time, another one runs, the log is being archived. What was saved until then stays and counts.
const EXIT_NOT_NOW: i32 = 75;

type Step = Box<dyn FnMut(&Store) -> Result<()>>;
struct Fold { file: &'static str, stamp: u64, start: fn() -> Step }
/// The folds a start waits for, the ones it waits for longest first. The others (`wakes`, `feed`, `peers`, `asks`, `term_tasks`) hardly ever change and cost little.
/// A step brings the file up to the end of the store it is given (`Store::end_at`) and saves it.
const FOLDS: &[Fold] = &[
    Fold { file: "agents.json", stamp: stamps::AGENTS, start: || {
        let mut w: Option<crate::agents::world::World> = None;
        Box::new(move |s| { let w = w.get_or_insert_with(|| crate::agents::world::World::load(s).unwrap_or_default()); w.sync(s)?; ckpt::saved("agents", 0); w.save(s); Ok(()) })
    } },
    Fold { file: "model.bin", stamp: stamps::MODEL, start: || Box::new(|s| {
        if crate::model::Model::advance_checkpoint(s, s.len())? { return Ok(()) }
        let full = s.len(); s.end_at(SEED); // none yet: a short one, which the next line brings on
        let made = crate::model::Model::open(s).map(drop); s.end_at(full); made?;
        crate::model::Model::advance_checkpoint(s, full).map(drop)
    }) },
    Fold { file: "bots.json", stamp: stamps::BOTS, start: || {
        let mut w: Option<crate::bots::world::World> = None;
        Box::new(move |s| { let w = w.get_or_insert_with(|| crate::bots::world::World::load(s).unwrap_or_default()); w.sync(s)?; w.steps.clear(); ckpt::saved("bots", 0); w.save(s); Ok(()) })
    } },
    Fold { file: "state.json", stamp: stamps::STATE, start: || Box::new(|s| {
        if crate::statehost::state_checkpoint_lines(s).is_none() {
            let full = s.len(); s.end_at(SEED);
            crate::statehost::preload(s); ckpt::take::<(crate::state::State, usize)>("state", s, || None);
            s.end_at(full);
        }
        crate::statehost::refresh_state(s, 1); Ok(())
    }) },
    Fold { file: "commands.json", stamp: stamps::COMMANDS, start: || {
        let mut f: Option<crate::commands::fold::Fold> = None;
        Box::new(move |s| { let f = f.get_or_insert_with(|| crate::commands::fold::Fold::load(s)); f.sync(s)?; ckpt::saved("commands", 0); f.save(s); Ok(()) })
    } },
];
/// The model's and the state's own code saves a first fold only past 20,000 lines. A log shorter than this is folded at the start as ever: it takes no time.
const SEED: usize = 20_480;
/// Lines between two saves: what an interrupted run loses at most, and never more than four saves of a fold.
const STEP: usize = 1_000_000;

/// The lines a checkpoint covers, when its head says it is this build's fold of this log: format, stamp, count and fingerprint, what each loader looks at first.
/// (A model's head is one long line; these fields come first in every file.)
pub fn covers(store: &Store, path: &Path, stamp: u64) -> Option<usize> {
    use std::io::Read;
    let mut b = Vec::new(); std::fs::File::open(path).ok()?.take(256).read_to_end(&mut b).ok()?;
    let head = String::from_utf8_lossy(&b);
    let num = |k: &str| -> Option<u64> { let r = head.split_once(k)?.1; let n = r.find(|c: char| !c.is_ascii_digit())?; r[..n].parse().ok() };
    let lines = num("\"lines\":")? as usize;
    (num("\"v\":")? == ckpt::VERSION && num("\"stamp\":")? == stamp && lines > 0 && lines <= store.len() && num("\"fp\":")? == ckpt::fingerprint(store, lines)).then_some(lines)
}
fn home_of(store: &Store) -> PathBuf { store.path().parent().unwrap_or(Path::new(".")).to_path_buf() }
/// Which build's folds a run is making: its stamps.
fn mine() -> String { FOLDS.iter().map(|f| format!("{:016x}", f.stamp)).collect::<Vec<_>>().join(" ") }

/// At a hub's start, before anything loads: where this build would reject its checkpoint and the spare folder holds one it would not, the two change places. So the build before
/// finds its own again if it comes back. A home whose `ckpt/` was taken away or set aside starts from the log, as ever: the spare ones go too.
pub fn take(store: &Store) {
    let (ck, spare) = (ckpt::dir(store.path()), home_of(store).join(DIR));
    if !spare.is_dir() { return }
    if !FOLDS.iter().any(|f| ck.join(f.file).exists()) { let _ = std::fs::remove_dir_all(&spare); return }
    // a run for this build that is still going has nothing left to do: it ends when its lock file is gone
    if std::fs::read_to_string(spare.join("lock")).is_ok_and(|t| t == mine()) { let _ = std::fs::remove_file(spare.join("lock")); }
    for f in FOLDS {
        let (at, new, old) = (ck.join(f.file), spare.join(f.file), spare.join(format!("{}.old", f.file)));
        if covers(store, &at, f.stamp).is_some() { continue }
        let Some(lines) = covers(store, &new, f.stamp) else { continue };
        let kept = !at.exists() || crate::plat::fs::rename(&at, &old).is_ok();
        if kept && crate::plat::fs::rename(&new, &at).is_ok() { crate::startup::mark(&format!("{} folded before the start ({lines} lines)", f.file)); }
        if old.exists() { let _ = crate::plat::fs::rename(&old, if at.exists() { &new } else { &at }); }
    }
}

/// What a run may use. Each is looked at all the time, and past any of them the process ends at once: every file is written beside and renamed, so an end is safe anywhere.
struct Limits { until: Instant, memory_mb: u64 }
/// Left free on the machine and on the disk, whatever happens.
const FREE_MEMORY_MB: u64 = 1024;
const FREE_DISK: u64 = 1 << 30;
static OVER: AtomicBool = AtomicBool::new(false);

fn not_now(why: &str) -> ! { if !OVER.swap(true, Ordering::SeqCst) { eprintln!("prefold: stopped: {why}"); } std::process::exit(EXIT_NOT_NOW) }
fn meminfo_mb(key: &str) -> Option<u64> { std::fs::read_to_string("/proc/meminfo").ok()?.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse::<u64>().ok()).map(|k| k / 1024) }
/// This process's own memory (not the pages of files it reads).
fn own_mb() -> u64 { std::fs::read_to_string("/proc/self/statm").ok().and_then(|s| { let v: Vec<u64> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect(); Some(v.get(1)?.saturating_sub(*v.get(2)?) * 4 / 1024) }).unwrap_or(0) }
fn over(l: &Limits, spare: &Path, lock: &str) -> Option<String> {
    if Instant::now() >= l.until { return Some("out of time".into()) }
    if own_mb() > l.memory_mb { return Some(format!("it needs more than {} MB", l.memory_mb)) }
    if meminfo_mb("MemAvailable:").is_some_and(|m| m < FREE_MEMORY_MB) { return Some("the machine is short of memory".into()) }
    if crate::files::kicad::install::free_bytes(spare).is_some_and(|b| b < FREE_DISK) { return Some("the disk is nearly full".into()) }
    if std::fs::read_to_string(spare.join("lock")).ok().as_deref() != Some(lock) { return Some("this build's hub has started".into()) }
    None
}

/// The processor and the disk only when nobody else wants them, and the first to go when memory runs out.
fn yield_to_all() {
    #[cfg(unix)] crate::plat::proc::lower_priority_now();
    #[cfg(target_os = "linux")] unsafe {
        let p = libc::sched_param { sched_priority: 0 };
        libc::sched_setscheduler(0, libc::SCHED_IDLE, &p);
        libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13); // this process, the idle class
        let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    }
}

pub fn main(a: &[String]) -> i32 {
    let (mut home, mut seconds, mut memory_mb) = (None, 1800u64, 2048u64);
    let mut it = a.iter();
    while let Some(k) = it.next() {
        let v = it.next();
        match (k.as_str(), v) {
            ("--home", Some(v)) => home = Some(PathBuf::from(v)),
            ("--seconds", Some(v)) if v.parse::<u64>().is_ok() => seconds = v.parse().unwrap_or(seconds),
            ("--memory", Some(v)) if v.parse::<u64>().is_ok() => memory_mb = v.parse().unwrap_or(memory_mb),
            _ => { eprint!("{USAGE}"); return 2 }
        }
    }
    let Some(home) = home else { eprint!("{USAGE}"); return 2 };
    match run(&home, Limits { until: Instant::now() + Duration::from_secs(seconds), memory_mb }) { Ok(()) => 0, Err(e) => { eprintln!("prefold: {e:#}"); 1 } }
}

fn run(home: &Path, l: Limits) -> Result<()> {
    let log = home.join("events.jsonl");
    if !log.is_file() { return Err(anyhow!("no log in {}", home.display())) }
    crate::startup::begin();
    yield_to_all();
    let spare = home.join(DIR);
    std::fs::create_dir_all(&spare)?;
    // Linux: the kernel holds this process to its word. It can write nothing but the spare folder, whatever the code below does
    #[cfg(target_os = "linux")] {
        let r = crate::agents::sandbox::linux::Rules { read_all: true, rw: vec![spare.clone()], ro: vec![], deny: vec![], hide: vec![], block_net: false, port: None, scope: false };
        if let Err(e) = crate::agents::sandbox::linux::apply(&r) { eprintln!("prefold: no Landlock here ({e}); going on without it"); }
    }
    let _ = ckpt::ELSEWHERE.set(spare.clone());
    let _ = rayon::ThreadPoolBuilder::new().num_threads(2).build_global(); // the archive's frames
    // one run at a time
    let lock = std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(spare.join("lock"))?;
    if !crate::plat::hub::lock(&lock) { not_now("another one is running") }
    let mine = mine();
    { use std::io::{Seek, Write}; let mut f = &lock; f.set_len(0)?; f.rewind()?; f.write_all(mine.as_bytes())?; }
    // what an ended run left half written
    for e in std::fs::read_dir(&spare)?.flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.contains(".tmp") || n.ends_with(".old") { let _ = std::fs::remove_file(e.path()); } }
    if let Some(why) = over(&l, &spare, &mine) { not_now(&why) }
    { let (spare, mine, l) = (spare.clone(), mine.clone(), Limits { ..l }); std::thread::spawn(move || loop { if let Some(why) = over(&l, &spare, &mine) { not_now(&why) } std::thread::sleep(Duration::from_millis(100)); }); }

    let ck = home.join("ckpt");
    let store = match Store::open_read_only(&log, &ck, Duration::from_secs(30)) { Ok(s) => s, Err(e) => not_now(&format!("{e:#}")) };
    let end = store.len();
    if end < SEED { eprintln!("prefold: the log is short ({end} lines): nothing to do"); return Ok(()) }
    let step = STEP.max(end / 4);
    for f in FOLDS {
        if covers(&store, &ck.join(f.file), f.stamp).is_some() { continue } // the start takes the hub's own
        let (t, path) = (Instant::now(), spare.join(f.file));
        let from = covers(&store, &path, f.stamp).unwrap_or_else(|| { let _ = std::fs::remove_file(&path); 0 }); // another build's, or of another log
        let (mut at, mut go) = (from, (f.start)());
        while at < end {
            // the last step takes the rest, so none is short
            let to = if end - at < step + step / 2 { end } else { at + step };
            store.end_at(to);
            let r = go(&store);
            store.end_at(end);
            if !store.stands() { let _ = std::fs::remove_file(&path); return Err(anyhow!("{}: a line of the log broke the fold or was taken back: left to the start", f.file)) }
            r?;
            at = covers(&store, &path, f.stamp).unwrap_or(0);
            if at != to { return Err(anyhow!("{}: not saved through line {to}", f.file)) }
        }
        drop(go); ckpt::trim_heap();
        eprintln!("prefold: {} through {end} lines ({} folded) in {} ms, {} MB now", f.file, end - from, t.elapsed().as_millis(), own_mb());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::BTreeSet;

    /// The fields that are sets, whose order on disk means nothing. Everything else must be equal in order as well.
    const SETS: &[&str] = &[".bot_threads", ".mail.ids", ".msgs", ".post_ids"]; // (`msgs` is a map saved as pairs)
    /// Where two folds differ: `path` for a value, `path (order)` for a list that holds the same in another order.
    fn differ(a: &Value, b: &Value, at: &str, out: &mut BTreeSet<String>) {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => for k in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
                // (what is under a key of the log's own, an id or a setting, is named by its map)
                let p = if at.matches('.').count() < 2 { format!("{at}.{k}") } else { at.to_string() };
                match (x.get(k), y.get(k)) { (Some(v), Some(w)) => differ(v, w, &p, out), _ => { out.insert(format!("{p} (one side)")); } }
            },
            (Value::Array(x), Value::Array(y)) if a != b => {
                let s = |v: &[Value]| { let mut t: Vec<String> = v.iter().map(Value::to_string).collect(); t.sort(); t };
                if s(x) == s(y) { out.insert(format!("{at} (order)")); } else if x.len() == y.len() { for (v, w) in x.iter().zip(y) { differ(v, w, at, out) } } else { out.insert(format!("{at} ({} and {})", x.len(), y.len())); }
            }
            _ => if a != b { out.insert(at.to_string()); }
        }
    }
    /// What one plain fold of the first `n` lines gives, and what the file in `dir` holds, as values.
    fn both(s: &Store, dir: &Path, f: &Fold, n: usize) -> (Value, Value) {
        let val = |k: &str| { let mut v: Value = serde_json::from_slice(&std::fs::read(dir.join(f.file)).unwrap()).unwrap(); v[k].take() };
        let v = |x: serde_json::Result<Value>| x.unwrap();
        match f.file {
            "agents.json" => { let mut w = crate::agents::world::World::default(); w.sync_to(s, n).unwrap(); (v(serde_json::to_value(&w)), val("data")) }
            "bots.json" => { let mut w = crate::bots::world::World::default(); w.sync_to(s, n).unwrap(); (v(serde_json::to_value(&w)), val("data")) }
            "commands.json" => { let mut w = crate::commands::fold::Fold::default(); w.sync_to(s, n).unwrap(); (v(serde_json::to_value(&w)), val("data")) }
            "state.json" => {
                let mut c = crate::state::fam::policy::Core::new();
                let mut at = 0; while at < n { let to = (at + 4096).min(n); for (i, l) in s.range(at, to).unwrap().iter().enumerate() { s.fold(at + i, l, |l| c.fold_line(l)) } at = to; }
                (v(serde_json::to_value(&c.st)), val("st"))
            }
            "model.bin" => { s.end_at(n); let m = crate::model::Model::build(s).unwrap().digest(); s.end_at(usize::MAX); (m, crate::model::Model::load_from(s, &dir.join(f.file)).unwrap().digest()) }
            x => panic!("{x}: say how it folds"),
        }
    }
    fn log_of(home: &Path, lines: usize) -> PathBuf {
        let p = home.join("events.jsonl");
        let mut t = String::new();
        for i in 0..lines {
            let th = i % 37;
            t.push_str(&match i % 11 {
                0 => format!(r#"{{"$":"ThreadCreated","id":"t{th}","project":"p1","title":"T {i}","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":{i}}}"#),
                1 => format!(r#"{{"$":"SettingSet","key":"bg.t{th}","value":"v{i}","at":{i}}}"#),
                2 => format!(r#"{{"$":"TurnChanged","thread":"t{th}","state":"{}","at":{i}}}"#, if i % 2 == 0 { "running" } else { "completed" }),
                3 => format!(r#"{{"$":"BotSet","id":"b{}","name":"Bot","thread":"t{th}","at":{i}}}"#, i % 5),
                4 => format!(r#"{{"$":"RoomPosted","room":"r{}","id":"rp{i}","by":"b1","text":"hi","at":{i}}}"#, i % 3),
                5 => format!(r#"{{"$":"RoomPostDeleted","room":"r{}","id":"rp{}","at":{i}}}"#, i % 3, i.saturating_sub(34)),
                6 => format!(r#"{{"$":"AskOpened","id":"a{i}","thread":"t{th}","kind":"approval","tool":"Bash","detail":"ls","options":"","at":{i}}}"#),
                7 if i % 5 == 0 => "not json".into(),
                7 => format!(r#"{{"$":"TurnQueued","thread":"t{th}","msg":"q{i}","text":"later","at":{i}}}"#),
                _ => format!(r#"{{"$":"MessagePosted","thread":"t{th}","msg":"m{i}","role":"{}","text":"words {i}","at":{i}}}"#, if i % 2 == 0 { "user" } else { "assistant" }),
            });
            t.push('\n');
        }
        std::fs::write(&p, t).unwrap(); p
    }
    fn read_only(home: &Path) -> Store { Store::open_read_only(&home.join("events.jsonl"), &home.join("ckpt"), Duration::ZERO).unwrap() }
    /// The folds in steps, as `run` makes them, into the `ckpt/` of this log.
    fn fold_all(s: &Store, step: usize) { let end = s.len(); for f in FOLDS { let mut go = (f.start)(); let mut at = 0; while at < end { at = (at + step.max(SEED)).min(end); s.end_at(at); go(s).unwrap(); s.end_at(end); } } }

    #[test] fn a_fold_in_steps_is_the_plain_fold_value_by_value() {
        let d = crate::plat::tmp::dir("prefold-steps"); log_of(&d, 70_000);
        let s = read_only(&d); fold_all(&s, 21_000);
        for f in FOLDS {
            let p = d.join("ckpt").join(f.file);
            assert_eq!(covers(&s, &p, f.stamp), Some(s.len()), "{}", f.file);
            let (plain, steps) = both(&s, &d.join("ckpt"), f, s.len()); let mut out = BTreeSet::new(); differ(&plain, &steps, "", &mut out);
            out.retain(|p| !SETS.contains(&p.trim_end_matches(" (order)")));
            assert!(out.is_empty(), "{}: {out:?}", f.file);
        }
    }
    /// The same on a home of your own: PREFOLD_HOME (a copy), its spare folder against a plain fold of its log. PREFOLD_FILE: one of them.
    #[test] #[ignore] fn a_homes_spare_checkpoints_are_the_plain_fold() {
        let home = PathBuf::from(std::env::var("PREFOLD_HOME").unwrap()); let one = std::env::var("PREFOLD_FILE").ok();
        let s = read_only(&home);
        for f in FOLDS.iter().filter(|f| one.as_deref().is_none_or(|o| o == f.file)) {
            let Some(n) = covers(&s, &home.join(DIR).join(f.file), f.stamp) else { println!("{}: none", f.file); continue };
            let (plain, pre) = both(&s, &home.join(DIR), f, n); let mut out = BTreeSet::new(); differ(&plain, &pre, "", &mut out);
            println!("{} through {n} lines, {} bytes as text: {out:?}", f.file, plain.to_string().len());
        }
    }
    #[test] fn a_start_takes_only_a_spare_its_loader_would_and_gives_the_old_one_back() {
        let d = crate::plat::tmp::dir("prefold-take"); log_of(&d, 30_000); let s = read_only(&d);
        fold_all(&s, 30_000);
        let (ck, spare) = (d.join("ckpt"), d.join(DIR)); std::fs::rename(&ck, &spare).unwrap(); std::fs::create_dir_all(&ck).unwrap();
        let restamp = |from: &Path, to: &Path, stamp: u64, new: u64| { let b = std::fs::read(from).unwrap(); let k = format!("\"stamp\":{stamp}"); let i = b.windows(k.len()).position(|w| w == k.as_bytes()).unwrap(); let mut o = b[..i].to_vec(); o.extend(format!("\"stamp\":{new}").bytes()); o.extend(&b[i + k.len()..]); std::fs::write(to, o).unwrap(); };
        // ckpt/ holds another build's
        for f in FOLDS { restamp(&spare.join(f.file), &ck.join(f.file), f.stamp, 7); }
        // spare ones that must not be taken: another stamp, another log's print, more lines than there are, cut short
        let read = |p: &Path| std::fs::read(p).unwrap();
        restamp(&spare.join("bots.json"), &spare.join("bots.json"), stamps::BOTS, 8);
        let t = String::from_utf8(read(&spare.join("state.json"))).unwrap(); std::fs::write(spare.join("state.json"), t.replacen("\"fp\":", "\"fp\":1", 1)).unwrap();
        let t = String::from_utf8(read(&spare.join("commands.json"))).unwrap(); std::fs::write(spare.join("commands.json"), t.replacen("\"lines\":", "\"lines\":9", 1)).unwrap();
        let (was, new) = (read(&ck.join("agents.json")), read(&spare.join("agents.json")));
        std::fs::write(spare.join("lock"), mine()).unwrap();
        take(&s);
        assert!(!spare.join("lock").exists(), "a run for this build ends");
        assert_eq!(read(&ck.join("agents.json")), new); assert_eq!(read(&spare.join("agents.json")), was, "the build before finds its own again");
        assert!(covers(&s, &ck.join("model.bin"), stamps::MODEL).is_some());
        for (f, st) in [("bots.json", stamps::BOTS), ("state.json", stamps::STATE), ("commands.json", stamps::COMMANDS)] { assert!(covers(&s, &ck.join(f), st).is_none(), "{f}"); }
        // taken again: nothing moves (the hub's own is good now)
        take(&s); assert_eq!(read(&ck.join("agents.json")), new);
        // a spare whose head is right and whose body is cut goes in, and the loader refuses it as it refuses any other
        std::fs::remove_file(ck.join("agents.json")).unwrap(); std::fs::write(spare.join("agents.json"), &new[..new.len() / 2]).unwrap();
        take(&s); assert!(crate::agents::world::World::load(&s).is_none());
        // ckpt/ set aside: everything is folded from the log
        std::fs::remove_dir_all(&ck).unwrap(); take(&s); assert!(!spare.exists());
    }
}
