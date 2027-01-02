//! `backplane-hub --prefold --home DIR`: a new build folds the log for the checkpoints it would reject, while the hub of the old build still runs, so its own start folds only the last
//! lines (docs/STARTUP.md, "Folding before the switch"). It reads the log and writes only `<home>/ckpt-spare/`; the folds are the hub's own, called step by step.
//! `take` is the other half: the new hub's start puts a spare checkpoint in the place of one it would reject. The loaders then check it as they check any other.
//! `check_taken` is the proof afterwards: with the hub serving, `--check` folds the log once more, whole, and compares. A file that differs is said to the person and never loaded again.
use crate::ckpt::{self, stamps};
use crate::store::Store;
use anyhow::{anyhow, Result};
use bp_kicad_core::mem;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const FLAG: &str = "--prefold";
pub const DIR: &str = "ckpt-spare";
const USAGE: &str = "usage: backplane-hub --prefold --home DIR [--check] [--seconds N] [--memory MB] [--parent PID]\n";
/// Not now: no room, no time, another one runs, the log is being archived. What was saved until then stays and counts.
const EXIT_NOT_NOW: i32 = 75;
/// `--check`: a file a start took is not what the log says.
const EXIT_WRONG: i32 = 3;

type Step = Box<dyn FnMut(&Store) -> Result<()>>;
struct Fold { file: &'static str, stamp: u64, start: fn() -> Step }
/// The folds a start waits for, the ones it waits for longest first. The others are left to the start. `feed` changes as
/// often as these (7 of 10 releases), but it, `peers` and `term_tasks` fold beside a hub that serves already, and `asks` on first use: no start waits for them.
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
    Fold { file: "wakes.json", stamp: stamps::WAKES, start: || {
        let mut b: Option<crate::agents::wake::Book> = None;
        Box::new(move |s| { let b = b.get_or_insert_with(|| crate::agents::wake::Book::load(s).unwrap_or_default()); b.sync_to(s, s.len())?; ckpt::saved("wakes", 0); b.save(s); Ok(()) })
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
    for f in FOLDS { // found wrong by `--check`: every file of that build's fold goes, wherever a swap put it, and this start folds the log
        let mark = spare.join(format!("{}.wrong", f.file));
        let Some(stamp) = std::fs::read_to_string(&mark).ok().and_then(|t| t.trim().parse::<u64>().ok()) else { continue };
        for p in [ck.join(f.file), spare.join(f.file), spare.join(format!("{}.taken", f.file))] { if covers(store, &p, stamp).is_some() { let _ = std::fs::remove_file(p); } }
        if stamp == f.stamp { crate::startup::mark(&format!("{} was wrong: folding the log for it", f.file)); let _ = std::fs::remove_file(mark); }
    }
    // a run for this build that is still going has nothing left to do: it ends when its lock file is gone
    if std::fs::read_to_string(spare.join("lock")).is_ok_and(|t| t == mine()) { let _ = std::fs::remove_file(spare.join("lock")); }
    for f in FOLDS {
        let (at, new, old) = (ck.join(f.file), spare.join(f.file), spare.join(format!("{}.old", f.file)));
        if covers(store, &at, f.stamp).is_some() { continue }
        let Some(lines) = covers(store, &new, f.stamp) else { continue };
        let kept = !at.exists() || crate::plat::fs::rename(&at, &old).is_ok();
        if kept && crate::plat::fs::rename(&new, &at).is_ok() {
            // held for `--check` under a name of its own: the hub writes a newer file over this one within minutes (a new file, renamed: a link keeps its bytes)
            let taken = spare.join(format!("{}.taken", f.file)); let _ = std::fs::remove_file(&taken); let _ = std::fs::hard_link(&at, &taken);
            crate::startup::mark(&format!("{} folded before the start ({lines} lines)", f.file));
        }
        if old.exists() { let _ = crate::plat::fs::rename(&old, if at.exists() { &new } else { &at }); }
    }
}

fn to_check(spare: &Path) -> bool { FOLDS.iter().any(|f| spare.join(format!("{}.taken", f.file)).exists()) }
/// A fold or a check runs on this home, or a check is still to come: one more would wait for the disk with it, or end it.
pub fn busy(home: &Path) -> bool {
    let spare = home.join(DIR);
    to_check(&spare) || std::fs::OpenOptions::new().read(true).write(true).open(spare.join("lock")).is_ok_and(|f| !crate::plat::hub::lock(&f))
}

/// The files this start took, compared with a whole fold of the log: in a process of its own at idle priority, once the hub has served for a while. It ends with the hub.
pub fn check_taken(home: &Path) {
    let spare = home.join(DIR); let home = home.to_path_buf();
    let any = move || to_check(&spare);
    if !any() { return }
    let wait = Duration::from_secs(std::env::var("BACKPLANE_PREFOLD_CHECK_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(120));
    // (the thread that starts the process stays for its whole life: Linux ends the process with it)
    let _ = std::thread::Builder::new().name("prefold-check".into()).spawn(move || for _ in 0..12 {
        std::thread::sleep(wait);
        if !any() { return }
        let Ok(exe) = std::env::current_exe() else { return };
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, exe); c.arg(FLAG).arg("--home").arg(&home).args(["--check", "--seconds", "3600"]).stdin(std::process::Stdio::null());
        #[cfg(target_os = "linux")] unsafe { use std::os::unix::process::CommandExt; c.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL); Ok(()) }); }
        match c.status().ok().and_then(|s| s.code()) {
            Some(EXIT_NOT_NOW) => std::thread::sleep(Duration::from_secs(600).saturating_sub(wait)), // no room now: again later
            Some(EXIT_WRONG) => return crate::guard::incident("A saved fold was wrong", "a checkpoint folded before this start differs from the log", "it is not used again: restart the hub to fold it from the log"),
            _ => return,
        }
    });
}

/// What a run may use. Each is looked at all the time, and past any of them the process ends at once: every file is written beside and renamed, so an end is safe anywhere.
struct Limits { until: Instant, memory_mb: u64, parent: Option<u32> }
/// Left free on the machine and on the disk, whatever happens.
const FREE_MEMORY_MB: u64 = 1024;
const FREE_DISK: u64 = 1 << 30;
static OVER: AtomicBool = AtomicBool::new(false);

fn not_now(why: &str) -> ! { if !OVER.swap(true, Ordering::SeqCst) { eprintln!("prefold: stopped: {why}"); } std::process::exit(EXIT_NOT_NOW) }
/// Past a memory limit. A reading this system does not give (None) passes neither: `run` has said so (`unknown_memory`).
fn over_memory(own: Option<u64>, free: Option<u64>, limit: u64) -> Option<String> {
    if own.is_some_and(|m| m > limit) { return Some(format!("it needs more than {limit} MB")) }
    if free.is_some_and(|m| m < FREE_MEMORY_MB) { return Some("the machine is short of memory".into()) }
    None
}
/// What to say at the start about the limits that cannot be held to here.
fn unknown_memory(own: Option<u64>, free: Option<u64>, limit: u64) -> Vec<String> {
    let mut v = vec![];
    if own.is_none() { v.push(format!("its own memory is not known here: the limit of {limit} MB is not applied")) }
    if free.is_none() { v.push(format!("the machine's free memory is not known here: the {FREE_MEMORY_MB} MB to leave free are not checked")) }
    v
}
fn shown_mb() -> String { mem::own_mb().map_or_else(|| "memory not known".into(), |m| format!("{m} MB")) }
fn over(l: &Limits, spare: &Path, lock: &str) -> Option<String> {
    if Instant::now() >= l.until { return Some("out of time".into()) }
    #[cfg(unix)] if l.parent.is_some_and(|p| std::os::unix::process::parent_id() != p) { return Some("the hub that started it has ended".into()) }
    #[cfg(not(unix))] let _ = l.parent; // its Job Object ends it
    if let Some(why) = over_memory(mem::own_mb(), mem::free_mb(), l.memory_mb) { return Some(why) }
    if crate::files::kicad::install::free_bytes(spare).is_some_and(|b| b < FREE_DISK) { return Some("the disk is nearly full".into()) }
    if std::fs::read_to_string(spare.join("lock")).ok().as_deref() != Some(lock) { return Some("this build's hub has started".into()) }
    None
}

/// The processor and the disk only when nobody else wants them, and the first to go when memory runs out.
fn yield_to_all() {
    crate::plat::proc::lower_priority_now();
    #[cfg(target_os = "linux")] unsafe {
        let p = libc::sched_param { sched_priority: 0 };
        libc::sched_setscheduler(0, libc::SCHED_IDLE, &p);
        libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13); // this process, the idle class
        let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    }
}

pub fn main(a: &[String]) -> i32 {
    let (mut home, mut seconds, mut memory_mb, mut check) = (None, 1800u64, 2048u64, false); let mut parent = None;
    let mut it = a.iter();
    while let Some(k) = it.next() {
        if k == "--check" { check = true; continue }
        let v = it.next();
        match (k.as_str(), v) {
            ("--home", Some(v)) => home = Some(PathBuf::from(v)),
            ("--seconds", Some(v)) if v.parse::<u64>().is_ok() => seconds = v.parse().unwrap_or(seconds),
            ("--memory", Some(v)) if v.parse::<u64>().is_ok() => memory_mb = v.parse().unwrap_or(memory_mb),
            // it ends with this process, its parent (Windows: a Job Object sees to that)
            ("--parent", Some(v)) if v.parse::<u32>().is_ok() => parent = v.parse().ok(),
            _ => { eprint!("{USAGE}"); return 2 }
        }
    }
    let Some(home) = home else { eprint!("{USAGE}"); return 2 };
    match run(&home, Limits { until: Instant::now() + Duration::from_secs(seconds), memory_mb, parent }, check) { Ok(rc) => rc, Err(e) => { eprintln!("prefold: {e:#}"); 1 } }
}

fn run(home: &Path, l: Limits, check: bool) -> Result<i32> {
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
    let open = || std::fs::OpenOptions::new().create(true).read(true).write(true).truncate(false).open(spare.join("lock"));
    let mut lock = open()?;
    if !crate::plat::hub::lock(&lock) {
        // a check gives way to a fold: it ends when its lock file is gone
        if check || !std::fs::read_to_string(spare.join("lock")).is_ok_and(|t| t.starts_with(CHECKING)) { not_now("another one is running") }
        std::fs::remove_file(spare.join("lock"))?; lock = open()?;
        if !crate::plat::hub::lock(&lock) { not_now("another one is running") }
    }
    let mine = if check { format!("{CHECKING}{}", mine()) } else { mine() };
    { use std::io::{Seek, Write}; let mut f = &lock; f.set_len(0)?; f.rewind()?; f.write_all(mine.as_bytes())?; }
    // what an ended run left half written
    for e in std::fs::read_dir(&spare)?.flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.contains(".tmp") || n.ends_with(".old") { let _ = std::fs::remove_file(e.path()); } }
    for s in unknown_memory(mem::own_mb(), mem::free_mb(), l.memory_mb) { eprintln!("prefold: {s}"); }
    if let Some(why) = over(&l, &spare, &mine) { not_now(&why) }
    { let (spare, mine, l) = (spare.clone(), mine.clone(), Limits { ..l }); std::thread::spawn(move || loop { if let Some(why) = over(&l, &spare, &mine) { not_now(&why) } std::thread::sleep(Duration::from_millis(100)); }); }

    let ck = home.join("ckpt");
    let store = match Store::open_read_only(&log, &ck, Duration::from_secs(30)) { Ok(s) => s, Err(e) => not_now(&format!("{e:#}")) };
    let end = store.len();
    if check { return check_all(&store, &spare) }
    if end < SEED { eprintln!("prefold: the log is short ({end} lines): nothing to do"); return Ok(0) }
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
        eprintln!("prefold: {} through {end} lines ({} folded) in {} ms, {} now", f.file, end - from, t.elapsed().as_millis(), shown_mb());
    }
    Ok(0)
}

const CHECKING: &str = "check ";
/// Each file a start took against one whole fold of the same lines. A file that is right is let go; a wrong one leaves a mark `take` reads.
fn check_all(store: &Store, spare: &Path) -> Result<i32> {
    let mut rc = 0;
    for f in FOLDS {
        let (taken, t) = (spare.join(format!("{}.taken", f.file)), Instant::now());
        let Some(n) = covers(store, &taken, f.stamp) else { let _ = std::fs::remove_file(&taken); continue };
        let whole = plain(store, f, n, &home_in(&taken, f)).and_then(|b| Ok(serde_json::from_slice::<Sum>(&b)?.0))?;
        if !store.stands() { return Err(anyhow!("{}: not checked: a line of the log broke the fold", f.file)) }
        // (one that cannot be read was not loaded either: the start folded the log)
        match held(store, &taken, f) {
            Some(h) if h != whole => { std::fs::write(spare.join(format!("{}.wrong", f.file)), f.stamp.to_string())?; rc = EXIT_WRONG; eprintln!("prefold: {} DIFFERS from the log at line {n}", f.file) }
            None => eprintln!("prefold: {} cannot be read: the start did not use it", f.file),
            Some(_) => eprintln!("prefold: {} is what the log says through line {n} ({} ms, {})", f.file, t.elapsed().as_millis(), shown_mb()),
        }
        let _ = std::fs::remove_file(&taken);
        ckpt::trim_heap();
    }
    Ok(rc)
}
/// The one value of a file that is not of the log: a hub writes the folder it runs on into its agents' fold, and a fold made here has none. Every start sets it again, so it is no difference.
fn home_in(path: &Path, f: &Fold) -> String {
    #[derive(serde::Deserialize)] struct World { home: String }
    #[derive(serde::Deserialize)] struct Whole { data: World }
    if f.file != "agents.json" { return String::new() }
    ckpt::read_summed(path).and_then(|b| serde_json::from_slice::<Whole>(&b).ok()).map(|w| w.data.home).unwrap_or_default()
}
/// One plain fold of the first `n` lines, as JSON: no steps, no saved part. `home`: `home_in` the file it is held against.
fn plain(s: &Store, f: &Fold, n: usize, home: &str) -> Result<Vec<u8>> {
    Ok(match f.file {
        "agents.json" => { let mut w = crate::agents::world::World::default(); w.home = home.into(); w.sync_to(s, n)?; serde_json::to_vec(&w)? }
        "bots.json" => { let mut w = crate::bots::world::World::default(); w.sync_to(s, n)?; serde_json::to_vec(&w)? }
        "commands.json" => { let mut w = crate::commands::fold::Fold::default(); w.sync_to(s, n)?; serde_json::to_vec(&w)? }
        "wakes.json" => { let mut b = crate::agents::wake::Book::default(); b.sync_to(s, n)?; serde_json::to_vec(&b)? }
        "state.json" => { let mut c = crate::state::fam::policy::Core::new(); s.replay(0, n, |at, lines| for (i, l) in lines.iter().enumerate() { s.fold(at + i, l, |l| c.fold_line(at + i, l)) })?; serde_json::to_vec(&c.st)? }
        "model.bin" => { s.end_at(n); let m = crate::model::Model::build(s); s.end_at(usize::MAX); serde_json::to_vec(&m?.digest())? }
        x => return Err(anyhow!("{x}: say how it folds")),
    })
}
/// The same of what a file holds. None: its bytes are not as they were written, so no loader took it either (`ckpt::read_summed`, and the model's own sum).
fn held(s: &Store, path: &Path, f: &Fold) -> Option<u64> {
    #[derive(serde::Deserialize)] struct Whole { #[serde(alias = "st")] data: Sum }
    if f.file == "model.bin" { return Some(serde_json::from_value::<Sum>(crate::model::Model::load_from(s, path)?.digest()).ok()?.0) }
    serde_json::from_slice::<Whole>(&ckpt::read_summed(path)?).ok().map(|w| w.data.0)
}
/// A number for the values of a JSON text, made as it is read. The order of a list does not count, as in `ckpt::check`: sets are written in hash order.
struct Sum(u64);
impl Sum {
    fn of(kind: u8, b: &[u8]) -> u64 { Self::mix(ckpt::fnv_parts(&[&[kind], b])) }
    fn mix(mut x: u64) -> u64 { x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9); x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb); x ^ (x >> 31) }
}
impl<'de> serde::Deserialize<'de> for Sum {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Sum, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Sum;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("JSON") }
            fn visit_unit<E>(self) -> Result<Sum, E> { Ok(Sum(Sum::of(0, b""))) }
            fn visit_bool<E>(self, v: bool) -> Result<Sum, E> { Ok(Sum(Sum::of(1, &[v as u8]))) }
            fn visit_u64<E>(self, v: u64) -> Result<Sum, E> { Ok(Sum(Sum::of(2, &(v as i128).to_le_bytes()))) }
            fn visit_i64<E>(self, v: i64) -> Result<Sum, E> { Ok(Sum(Sum::of(2, &(v as i128).to_le_bytes()))) }
            fn visit_f64<E>(self, v: f64) -> Result<Sum, E> { Ok(Sum(Sum::of(3, &v.to_bits().to_le_bytes()))) }
            fn visit_str<E>(self, v: &str) -> Result<Sum, E> { Ok(Sum(Sum::of(4, v.as_bytes()))) }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<Sum, A::Error> {
                let (mut sum, mut n) = (0u64, 0u64); while let Some(Sum(x)) = a.next_element()? { sum = sum.wrapping_add(Sum::mix(x)); n += 1; }
                Ok(Sum(Sum::of(5, &[sum.to_le_bytes(), n.to_le_bytes()].concat())))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut a: A) -> Result<Sum, A::Error> {
                let (mut sum, mut n) = (0u64, 0u64); while let Some((k, Sum(x))) = a.next_entry::<String, Sum>()? { sum = sum.wrapping_add(Sum::of(6, &[k.as_bytes(), &x.to_le_bytes()].concat())); n += 1; }
                Ok(Sum(Sum::of(7, &[sum.to_le_bytes(), n.to_le_bytes()].concat())))
            }
        }
        d.deserialize_any(V)
    }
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
        let file = match f.file { "model.bin" => crate::model::Model::load_from(s, &dir.join(f.file)).unwrap().digest(), "state.json" => val("st"), _ => val("data") };
        (serde_json::from_slice(&plain(s, f, n, "").unwrap()).unwrap(), file)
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
                7 if i % 5 == 1 => format!(r#"{{"$":"WakeSet","id":"w{}","by":"t{th}","kind":"thread","target":"t{}","events":["end"],"once":false,"note":"n{i}","at":{i}}}"#, i % 9, i % 7),
                7 if i % 5 == 2 && i % 4 == 0 => format!(r#"{{"$":"WakeDropped","id":"w{}"}}"#, i % 9),
                7 if i % 5 == 2 => format!(r#"{{"$":"SettingSet","key":"wake.seen.w{}.end","value":"t{}:{}:1","at":{i}}}"#, i % 9, i % 7, i - 5),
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
    /// Taken files are checked against the log; one with a single value changed is found, marked, and gone at the next start, also from the place a swap put it.
    #[test] fn a_wrong_file_is_found_after_the_start_and_never_loaded_again() {
        let d = crate::plat::tmp::dir("prefold-check"); log_of(&d, 30_000); let s = read_only(&d); fold_all(&s, 30_000);
        let (ck, spare) = (d.join("ckpt"), d.join(DIR)); std::fs::rename(&ck, &spare).unwrap(); std::fs::create_dir_all(&ck).unwrap(); std::fs::write(ck.join("agents.json"), "{}").unwrap();
        let p = spare.join("commands.json"); let t = std::fs::read_to_string(&p).unwrap(); assert!(t.contains("\"v29998\"") || t.contains("later"), "a value to change");
        let bad = if t.contains("later") { t.replacen("later", "Later", 1) } else { t.replacen("v29998", "v29999", 1) };
        ckpt::write_summed(&p, resummed(&bad).as_bytes()).unwrap(); // a fold that was wrong when it was saved: its sum is right
        assert!(ckpt::read_summed(&p).is_some(), "the loader would take it");
        take(&s);
        for f in FOLDS { assert!(spare.join(format!("{}.taken", f.file)).exists(), "{}", f.file); }
        assert_eq!(check_all(&s, &spare).unwrap(), EXIT_WRONG);
        for f in FOLDS { assert!(!spare.join(format!("{}.taken", f.file)).exists()); assert_eq!(spare.join(format!("{}.wrong", f.file)).exists(), f.file == "commands.json", "{}", f.file); }
        std::fs::copy(ck.join("commands.json"), spare.join("commands.json")).unwrap();
        take(&s);
        assert!(!ck.join("commands.json").exists() && !spare.join("commands.json").exists() && !spare.join("commands.json.wrong").exists());
        assert!(covers(&s, &ck.join("agents.json"), stamps::AGENTS).is_some(), "the others stay");
        assert_eq!(check_all(&s, &spare).unwrap(), 0, "nothing taken, nothing to check");
    }
    /// A saved JSON file's text without its sum, as `ckpt::write_summed` wants it.
    fn resummed(t: &str) -> String { let rest = t.strip_prefix("{\"sum\":").unwrap(); format!("{{{}", rest.split_once(',').unwrap().1) }
    /// Bytes changed on the disk are another thing than a wrong fold: the loader refuses the file by its sum and folds the log, so there is nothing to tell the person and nothing to fold again.
    #[test] fn a_file_damaged_on_the_disk_was_not_used_and_is_no_wrong_fold() {
        let d = crate::plat::tmp::dir("prefold-damaged"); log_of(&d, 30_000); let s = read_only(&d); fold_all(&s, 30_000);
        let (ck, spare) = (d.join("ckpt"), d.join(DIR)); std::fs::rename(&ck, &spare).unwrap(); std::fs::create_dir_all(&ck).unwrap(); std::fs::write(ck.join("agents.json"), "{}").unwrap();
        for f in FOLDS { // the last digit of each: past the head `covers` reads, and still JSON where it is JSON
            let p = spare.join(f.file); let mut b = std::fs::read(&p).unwrap();
            let i = b.iter().rposition(u8::is_ascii_digit).unwrap(); assert!(i > 256, "{}", f.file);
            b[i] = if b[i] == b'1' { b'2' } else { b'1' }; std::fs::write(&p, b).unwrap();
        }
        take(&s);
        for f in FOLDS { let t = spare.join(format!("{}.taken", f.file)); assert!(covers(&s, &t, f.stamp).is_some(), "{}: its head is right", f.file); assert_eq!(held(&s, &t, f), None, "{}", f.file); }
        assert_eq!(check_all(&s, &spare).unwrap(), 0, "no incident");
        for f in FOLDS { for x in ["taken", "wrong"] { assert!(!spare.join(format!("{}.{x}", f.file)).exists(), "{}.{x}", f.file); } }
    }
    /// A build that goes back to an earlier fold finds what a hub of that fold saved, with the hub's folder in it, and brings it up to date: that is right, and so is what the check says.
    #[test] fn a_file_a_hub_saved_itself_is_no_wrong_fold() {
        let d = crate::plat::tmp::dir("prefold-hubs-own"); log_of(&d, 30_000); let s = read_only(&d); fold_all(&s, 30_000);
        let (ck, spare) = (d.join("ckpt"), d.join(DIR));
        let mut w = crate::agents::world::World::load(&s).unwrap(); w.home = d.to_string_lossy().into(); ckpt::saved("agents", 0); w.save(&s);
        let agents = &FOLDS[0]; assert_eq!(home_in(&ck.join(agents.file), agents), d.to_string_lossy());
        std::fs::rename(&ck, &spare).unwrap(); std::fs::create_dir_all(&ck).unwrap(); std::fs::write(ck.join("agents.json"), "{}").unwrap();
        take(&s); assert!(spare.join("agents.json.taken").exists());
        assert_eq!(check_all(&s, &spare).unwrap(), 0, "no incident");
        assert!(!spare.join("agents.json.wrong").exists());
        // the same file with one value of the fold changed, and its sum right: that is a wrong fold, whatever folder is in it
        let t = std::fs::read_to_string(ck.join("agents.json")).unwrap(); let v = "\"T 29997\""; assert!(t.contains(v), "a value to change");
        ckpt::write_summed(&spare.join("agents.json.taken"), resummed(&t.replacen(v, "\"T 29996\"", 1)).as_bytes()).unwrap();
        assert_eq!(home_in(&spare.join("agents.json.taken"), agents), d.to_string_lossy(), "the hub's folder is still in it");
        assert_eq!(check_all(&s, &spare).unwrap(), EXIT_WRONG);
        assert!(spare.join("agents.json.wrong").exists());
    }
    #[test] fn a_run_past_a_memory_limit_ends_and_a_missing_reading_is_said() {
        let d = crate::plat::tmp::dir("prefold-memory"); std::fs::write(d.join("lock"), "me").unwrap();
        let l = |memory_mb| Limits { until: Instant::now() + Duration::from_secs(60), memory_mb, parent: None };
        // this process's real reading, on every system the tests run on
        let _held = std::hint::black_box(vec![1u8; 32 << 20]);
        assert_eq!(over(&l(1), &d, "me").as_deref(), Some("it needs more than 1 MB"));
        assert_ne!(over(&l(1 << 20), &d, "me").as_deref(), Some("it needs more than 1048576 MB"));
        assert_eq!(over_memory(Some(2049), Some(9000), 2048).as_deref(), Some("it needs more than 2048 MB"));
        assert_eq!(over_memory(Some(2048), Some(FREE_MEMORY_MB), 2048), None);
        assert_eq!(over_memory(Some(10), Some(FREE_MEMORY_MB - 1), 2048).as_deref(), Some("the machine is short of memory"));
        assert_eq!(over_memory(None, None, 0), None, "not known is not 0 MB, nor a machine without memory");
        assert_eq!(unknown_memory(None, None, 2048).len(), 2); assert!(unknown_memory(Some(1), Some(1), 2048).is_empty());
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
