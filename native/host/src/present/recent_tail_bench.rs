//! Where `Recent::draw` spends time around `present.unified`, at live scale, and what a lock held for 50 ms or more costs when it is let go.
//! `scripts/cargo-q test --profile fast --offline --features dev-profile --bin backplane-hub recent_tail_bench -- --ignored --nocapture --test-threads=1`
//! `paged_draw_bench`, run the same way with `BACKPLANE_ALLOCATOR=jemalloc` (the hub's own heap), draws with part of this program's own memory paged out.
//! The gaps are read from the trace itself (child start and end times), so a build with other spans inside them is measured the same way.
use super::{screen::Recent, NotPorted, Routed};
use crate::{hub::{Cfg, Conn, Hub}, session::CONTROL_ID_FLOOR};
use serde_json::{json, Value};
use std::{io::Write, sync::{atomic::{AtomicU64, Ordering::SeqCst}, Arc}, time::{Duration, Instant}};

const PROJECTS: usize = 117;
const THREADS: usize = 16_400;
const SETTINGS: usize = 130_000;
const ROOMS: usize = 416;
const FAR_THREADS: usize = 2_000;
const AT: u64 = 1_700_000_000;

fn thread(id: &str, project: &str, n: usize) -> Value {
    json!({"$":"ThreadCreated","id":id,"project":project,"title":format!("Board revision {n}"),"env":"local","provider":"claude","model":"","branch":"","worktree":"","at":AT + n as u64})
}
fn fixture(home: &std::path::Path) {
    let mut log = std::io::BufWriter::new(std::fs::File::create(home.join("events.jsonl")).unwrap());
    let mut put = |v: Value| writeln!(log, "{v}").unwrap();
    for p in 0..PROJECTS { put(json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project {p}"),"root":format!("/nonexistent/p{p}"),"at":AT})) }
    for t in 0..THREADS {
        let id = format!("t{t}"); put(thread(&id, &format!("p{}", if t % 3 == 0 { 0 } else { t % PROJECTS }), t));
        if t >= 3_000 { put(json!({"$":"ThreadSettled","id":id,"manual":true,"at":AT + 20_000 + t as u64})) }
    }
    for t in 0..8 { for i in 0..400 { put(json!({"$":"MessagePosted","thread":format!("t{t}"),"msg":format!("m{t}-{i}"),"role":if i % 4 == 0 { "user" } else { "assistant" },"text":format!("Net **P{i}** on layer `L{}`\n\n{}", i % 4, "Check traces and clearance. ".repeat(12)),"at":AT + 40_000 + i})) } }
    for r in 0..ROOMS { put(json!({"$":"RoomSet","id":format!("r{r}"),"name":format!("Swarm {r}"),"members":format!("thread:t{}\nthread:t{}", r * 2, r * 2 + 1),"kind":"swarm","project":format!("p{}", r % PROJECTS),"state":if r < 12 { "" } else { "ended" },"at":AT + r as u64})) }
    for s in 0..SETTINGS { put(json!({"$":"SettingSet","key":format!("{}.t{s}", ["thread.tree", "turn.last", "suggest", "todos"][s % 4]),"value":format!("{s}"),"at":AT})) }
    log.flush().unwrap();
}
struct Window { hub: Arc<Hub>, c: Conn, sel: String, view: String, rev: u64 }
impl Window {
    fn new(hub: &Arc<Hub>, sel: &str) -> Window { Window { hub: hub.clone(), c: hub.connect(true).0, sel: sel.into(), view: String::new(), rev: 0 } }
    async fn draw(&mut self) -> Value {
        static ID: AtomicU64 = AtomicU64::new(1);
        self.rev += 1;
        let p = json!({"version":1,"hub":"bench","generation":self.c.gen,"epoch":self.hub.epoch,"requestRevision":self.rev,"viewId":self.view,"target":{"kind":"thread","id":self.sel},
            "nativeSidebar":1,"client":{"kind":"desktop"},"session":{"sel":self.sel,"drafts":{"@ob.closed":"1"},"open":{}}});
        let hub = self.hub.clone(); let m = if self.rev == 1 { "view.open" } else { "view.update" };
        let out = bp_prof::traced("bench.view", hub.view_request(&mut self.c, json!(CONTROL_ID_FLOOR + ID.fetch_add(1, SeqCst)), m, &json!({"p":p}))).await;
        let mut a = out.into_iter().find(|a| a["t"] == "reply").expect("an answer"); assert_eq!(a["ok"], true, "{}", a["error"]);
        if let Some(v) = a["result"]["viewId"].as_str() { self.view = v.into(); }
        a["result"]["shown"].take()
    }
}
/// Ms of each `present.recent` in the finished traces: whole, outside the join, `present.unified` and the pack (drawn again included), before the join or `present.unified`, after `present.unified` up to the pack or the end.
#[derive(Default)]
struct Gaps { whole: Vec<f64>, outside: Vec<f64>, before: Vec<f64>, after: Vec<f64> }
impl Gaps {
    fn take(&mut self) {
        let Some(snap) = bp_prof::flush_now() else { return };
        for s in snap["slow"].as_array().unwrap().iter().filter(|s| s["name"] == "bench.view") {
            let n: Vec<(String, i64, f64, f64, u64)> = s["nodes"].as_array().unwrap().iter().map(|n| (n[0].as_str().unwrap().into(), n[1].as_i64().unwrap(), n[2].as_f64().unwrap() / 1e6, n[3].as_f64().unwrap() / 1e6, n[4].as_u64().unwrap())).collect();
            for (i, r) in n.iter().enumerate().filter(|(_, r)| r.0 == "present.recent") {
                self.whole.push(r.3);
                self.outside.push(r.3 - n.iter().filter(|c| c.1 == i as i64 && ["present.recent.join", "present.unified", "present.unified.pack"].contains(&c.0.as_str())).map(|c| c.3).sum::<f64>());
                if r.4 != 1 { continue }
                let kid = |name: &str| { let v: Vec<_> = n.iter().filter(|c| c.1 == i as i64 && c.0 == name).collect(); (v.len() == 1 && v[0].4 == 1).then(|| (v[0].2, v[0].2 + v[0].3)) };
                let Some(un) = kid("present.unified") else { continue };
                self.before.push(kid("present.recent.join").map_or(un.0, |j| j.0) - r.2);
                self.after.push(kid("present.unified.pack").map_or(r.2 + r.3, |p| p.0) - un.1);
            }
        }
    }
    fn say(mut self, case: &str) { say(case, "present.recent", &mut self.whole); say(case, "outside its parts", &mut self.outside); say(case, "before unified", &mut self.before); say(case, "after unified", &mut self.after); }
}
fn say(case: &str, what: &str, v: &mut [f64]) {
    v.sort_by(f64::total_cmp); if v.is_empty() { println!("BENCH {case:<22} {what:<22} n=0"); return }
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    println!("BENCH {case:<22} {what:<22} n={:<4} p50={:.3} p95={:.3} max={:.3} ms", v.len(), at(0.5), at(0.95), at(1.0));
}
/// Asks the kernel to drop this program's own read-only file pages (the unwind tables are there), as memory pressure does to a hub.
#[cfg(target_os = "linux")]
fn evict_tables() {
    let exe = std::env::current_exe().unwrap(); let exe = exe.to_string_lossy();
    for l in std::fs::read_to_string("/proc/self/maps").unwrap().lines().filter(|l| l.ends_with(&*exe) && l.contains(" r--p ")) {
        let (a, b) = l.split(' ').next().unwrap().split_once('-').unwrap(); let (a, b) = (usize::from_str_radix(a, 16).unwrap(), usize::from_str_radix(b, 16).unwrap());
        unsafe { libc::madvise(a as *mut _, b - a, 21 /* MADV_PAGEOUT */); }
    }
}
#[cfg(not(target_os = "linux"))]
fn evict_tables() {}
/// Asks the kernel to drop part of this program's own memory: of its heap (`heap`, to swap) or of the program file, every piece of 64 KB for which
/// `pick` says so, at most `cap` bytes. Returns the bytes that went. Nothing else on the computer is asked for anything.
#[cfg(target_os = "linux")]
fn page_out(heap: bool, cap: usize, pick: impl Fn(usize) -> bool) -> usize {
    const PIECE: usize = 64 << 10;
    let exe = std::env::current_exe().unwrap(); let exe = exe.to_string_lossy().into_owned(); let (mut asked, before) = (0, resident());
    for l in std::fs::read_to_string("/proc/self/maps").unwrap().lines() {
        let f: Vec<&str> = l.split_whitespace().collect(); let of = f.get(5).copied().unwrap_or("");
        if if heap { f[1] != "rw-p" || !(of.is_empty() || of == "[heap]") } else { of != exe || f[1].contains('w') } { continue }
        let (a, b) = f[0].split_once('-').unwrap(); let (a, b) = (usize::from_str_radix(a, 16).unwrap(), usize::from_str_radix(b, 16).unwrap());
        for at in (a..b).step_by(PIECE).filter(|at| pick(at / PIECE)) {
            if asked >= cap { break }
            let n = PIECE.min(b - at); let mut in_core = [0u8; PIECE / 4096];
            if heap { unsafe { libc::mincore(at as *mut _, n, in_core.as_mut_ptr()); } asked += in_core.iter().filter(|x| **x & 1 == 1).count() * 4096 }
            unsafe { libc::madvise(at as *mut _, n, 21 /* MADV_PAGEOUT */); }
        }
    }
    before.saturating_sub(resident())
}
#[cfg(target_os = "linux")]
fn resident() -> usize { bp_prof::rss_bytes().unwrap_or(0) as usize }
/// Swap the computer has left, in bytes.
#[cfg(target_os = "linux")]
fn swap_free() -> usize { std::fs::read_to_string("/proc/meminfo").unwrap().lines().find_map(|l| l.strip_prefix("SwapFree:")?.trim().strip_suffix(" kB")?.parse::<usize>().ok()).unwrap_or(0) << 10 }
/// This thread's page faults that waited for the disk.
#[cfg(target_os = "linux")]
fn disk_faults() -> i64 { let mut u: libc::rusage = unsafe { std::mem::zeroed() }; unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut u); } u.ru_majflt as i64 }
#[cfg(not(target_os = "linux"))]
fn disk_faults() -> i64 { 0 }

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "a benchmark at live scale: run alone, in an optimized build (the command is at the top of this file)"]
async fn recent_tail_bench() {
    let home = crate::plat::tmp::canonical("recent-tail"); fixture(&home);
    bp_prof::set_slow_ms("bench", 0.0);
    bp_prof::start(bp_prof::Config { app: "bench", home: home.to_path_buf(), commit: "bench".into(), dirty: false, interval: Duration::from_secs(86_400), scale: None });
    let screen = Recent::new();
    let cfg = Cfg { home: home.to_path_buf(), version: "1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Routed::new(Arc::new(NotPorted), vec![Box::new(screen.clone())], &home, false))).await.unwrap(); screen.bind(&hub);
    hub.mirrors().set_names(Arc::new(|| vec![("peer".into(), "peer".into())]));
    let far: Vec<Value> = (0..20).map(|p| json!({"$":"ProjectCreated","id":format!("peer~q{p}"),"title":format!("Far {p}"),"root":format!("/work/{p}"),"at":AT}))
        .chain((0..FAR_THREADS).map(|t| thread(&format!("peer~f{t}"), &format!("peer~q{}", t % 20), t))).collect();
    hub.mirrors().replace("peer", &far);
    let pol = crate::statehost::start_unshared(hub.clone());
    tokio::time::timeout(Duration::from_secs(300), async { while !pol.booted() { tokio::time::sleep(Duration::from_millis(10)).await } }).await.unwrap();
    println!("BENCH scale {:?} (projects, threads, rooms, settings in the log {SETTINGS})", pol.with_state(|s| (s.projects.len(), s.threads.len(), s.rooms_nav.len())));
    let _ = bp_prof::flush_now();

    let mut shown = Vec::new();
    let mut w = Window::new(&hub, "t0");
    let mut g = Gaps::default(); shown.push(w.draw().await); g.take(); g.say("cold");
    for _ in 0..5 { w.draw().await; tokio::time::sleep(Duration::from_millis(50)).await } let _ = bp_prof::flush_now();
    let mut g = Gaps::default(); for _ in 0..200 { w.draw().await; g.take(); } g.say("unchanged");
    let mut g = Gaps::default();
    for i in 0..200 {
        hub.commit(&thread(&format!("n{i}"), &format!("p{}", i % PROJECTS), THREADS + i)).await.unwrap();
        if i % 10 == 0 { hub.mirrors().fold("peer", &[thread(&format!("peer~n{i}"), "peer~q1", i)]); }
        w.draw().await; g.take();
    }
    g.say("changed world");
    shown.push(Window::new(&hub, "t1").draw().await); let _ = bp_prof::flush_now();
    let mut g = Gaps::default();
    for i in 0..50 {
        hub.commit(&thread(&format!("c{i}"), &format!("p{}", i % PROJECTS), THREADS + 500 + i)).await.unwrap();
        let all: Vec<_> = (0..6).map(|k| { let mut w = Window::new(&hub, &format!("t{k}")); tokio::spawn(async move { for _ in 0..3 { w.draw().await; } }) }).collect();
        for t in all { t.await.unwrap(); } g.take();
    }
    g.say("6 windows at once");
    shown.push(Window::new(&hub, "t2").draw().await);
    if std::env::var_os("RECENT_TAIL_QUIET").is_none() { for v in &shown { println!("SHOWN {v}") } } // (two builds' pictures, compared line by line)

    // a picture's lock held long enough to be kept with its holder: what its own thread, and a commit waiting for the lock, lose after the work is done
    let policy = crate::statehost::policy_for(&hub).unwrap();
    for (case, evict, busy, traced, rounds) in [("hold, resident", false, false, true, 60u64), ("hold, paged out", true, false, true, 60), ("hold, paged, busy disk", true, true, true, 60), ("untraced, paged out", true, false, false, 60)] {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(!busy));
        let load: Vec<_> = (0..if busy { 16 } else { 0 }).map(|k| { let (stop, f) = (stop.clone(), home.join(format!("load{k}"))); std::thread::spawn(move || {
            let b = vec![k as u8; 4 << 20]; while !stop.load(SeqCst) { let mut f = std::fs::File::create(&f).unwrap(); for _ in 0..8 { f.write_all(&b).unwrap(); f.sync_data().unwrap(); } } }) }).collect();
        let (mut own, mut other, mut faults) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..rounds {
            let (p, q) = (policy.clone(), policy.clone()); let (tx, rx) = std::sync::mpsc::channel::<()>();
            let writer = std::thread::spawn(move || { rx.recv().unwrap(); std::thread::sleep(Duration::from_millis(5));
                q.before_commit(50_000_000 + i, vec![json!({"$":"SettingSet","key":"mouse.test","value":i.to_string(),"at":AT})]); Instant::now() });
            let (done, back, read) = tokio::task::spawn_blocking(move || { let _t = traced.then(|| bp_prof::begin_trace("bench.hold")); let done = p.with_state(|_| { tx.send(()).unwrap(); std::thread::sleep(Duration::from_millis(52)); if evict { evict_tables() } (Instant::now(), disk_faults()) }).unwrap(); (done.0, Instant::now(), disk_faults() - done.1) }).await.unwrap();
            faults.push(read); own.push((back - done).as_secs_f64() * 1e3); other.push((writer.join().unwrap() - done).as_secs_f64() * 1e3);
            if i % 16 == 15 { let _ = bp_prof::flush_now(); }
        }
        stop.store(true, SeqCst); for l in load { l.join().unwrap() }
        say(case, "the drawing thread", &mut own); say(case, "a commit's lock wait", &mut other);
        faults.sort(); println!("BENCH {case:<22} faults that read the disk: p50={} max={}", faults[faults.len() / 2], faults[faults.len() - 1]);
    }
}

/// A hub of its own on `home`, its world booted, and a window on it.
#[cfg(target_os = "linux")]
async fn open_hub(home: &std::path::Path) -> (Arc<Hub>, Window) {
    let screen = Recent::new();
    let cfg = Cfg { home: home.to_path_buf(), version: "1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Routed::new(Arc::new(NotPorted), vec![Box::new(screen.clone())], home, false))).await.unwrap(); screen.bind(&hub);
    let pol = crate::statehost::start_unshared(hub.clone());
    tokio::time::timeout(Duration::from_secs(300), async { while !pol.booted() { tokio::time::sleep(Duration::from_millis(10)).await } }).await.unwrap();
    // (a journal is made by the thread behind the commits, after 64 of them)
    for i in 0..100 { hub.commit(&json!({"$":"SettingSet","key":"mouse.test","value":i.to_string(),"at":AT})).await.unwrap(); }
    let w = Window::new(&hub, "t0"); (hub, w)
}
/// A draw while commits run, with memory paged out before it, as a computer short of memory leaves a hub that was quiet for a while: how long it
/// takes, how long it keeps the state's lock, and what its threads' time went to. Two hubs, one with the commit journal (docs/COMMIT-JOURNAL.md), take
/// turns a block at a time: the journal's sync of the log comes up to a second after its commit, and has to fall in its own block. In a block every
/// other draw may look for its pages (progpages.rs). Put TMPDIR and this program on the disk the swap file is on, as a hub's home and program are.
/// `PAGED_CASES=program,heap` picks the cases.
/// The heap case needs swap this process may use (`systemd-run --user --scope -p MemorySwapMax=1G`, where the shell's own slice has no swap left): with
/// 0.0 MB paged out it measured nothing.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a benchmark at live scale: run alone, in an optimized build (the command is at the top of this file)"]
async fn paged_draw_bench() {
    use std::sync::atomic::AtomicBool;
    const WHAT: [&str; 8] = ["the draw", "state.read, longest", "waited for a lock", "on the processor", "in the run queue", "blocked", "disk faults (count)", "slowest commit"];
    let homes = [crate::plat::tmp::canonical("paged-draw"), crate::plat::tmp::canonical("paged-draw-journal")];
    for h in &homes { fixture(h); } std::fs::write(homes[1].join("events.jsonl.journal.on"), "").unwrap();
    bp_prof::set_slow_ms("bench", 0.0);
    bp_prof::start(bp_prof::Config { app: "bench", home: homes[0].to_path_buf(), commit: "bench".into(), dirty: false, interval: Duration::from_secs(86_400), scale: None });
    let mut hubs = [open_hub(&homes[0]).await, open_hub(&homes[1]).await];
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(homes.each_ref().map(|h| h.join("events.jsonl.journal").exists()), [false, true], "one hub has a journal (ext4 only), the other none");
    println!("BENCH allocator {}, resident {} MB, swap free {} MB", crate::alloc::name(), resident() >> 20, swap_free() >> 20);
    for (_, w) in &mut hubs { for _ in 0..10 { crate::progpages::tests::look_next(); w.draw().await; } }
    page_out(false, usize::MAX, |_| true); crate::progpages::tests::look_next(); hubs[0].1.draw().await;
    println!("BENCH the program's part that draws need: {} MB", crate::progpages::tests::needed() >> 20);
    let cases = std::env::var("PAGED_CASES").unwrap_or_else(|_| "resident,program,heap".into());
    for case in cases.split(',') {
        let (blocks, draws) = (16usize, if case == "heap" { 8usize } else { 16 });
        let mut got: [[Vec<f64>; 8]; 4] = Default::default(); let mut out = [0usize; 4];
        if case == "heap" { page_out(true, swap_free() / 3, |_| true); }
        for b in 0..blocks {
            let j = (b + b / 2) % 2; let (hub, w) = &mut hubs[j]; // (off on, on off, ...: neither is always first)
            let stop = Arc::new(AtomicBool::new(false)); let slowest = Arc::new(AtomicU64::new(0));
            let writer = { let (hub, stop, slowest) = (hub.clone(), stop.clone(), slowest.clone()); tokio::spawn(async move { let mut i = 0u64; while !stop.load(SeqCst) {
                let t = Instant::now(); hub.commit(&json!({"$":"SettingSet","key":"mouse.test","value":i.to_string(),"at":AT})).await.unwrap(); i += 1;
                slowest.fetch_max(t.elapsed().as_nanos() as u64, SeqCst); tokio::time::sleep(Duration::from_millis(20)).await } }) };
            tokio::time::sleep(Duration::from_millis(1_200)).await;
            for i in 0..draws {
                let arm = j * 2 + i % 2;
                hub.commit(&thread(&format!("{case}{b}-{i}"), &format!("p{}", i % PROJECTS), THREADS + b * draws + i)).await.unwrap();
                // (of the heap only what came back since the last time is there to go: what the draws and the commits use)
                match case { "heap" => out[arm] += page_out(true, 48 << 20, |_| true), "program" => out[arm] += page_out(false, usize::MAX, |_| true), _ => {} }
                if i % 2 == 1 { crate::progpages::tests::look_next() } else { crate::progpages::tests::no_look() }
                let _ = bp_prof::flush_now(); slowest.store(0, SeqCst); w.draw().await; let slow = slowest.load(SeqCst);
                let snap = bp_prof::flush_now().unwrap(); let t = snap["slow"].as_array().unwrap().iter().find(|s| s["name"] == "bench.view").unwrap();
                let ms = |k: &str| t["cost"][k].as_f64().unwrap() / 1e6;
                let hold = snap["spans"].as_array().unwrap().iter().filter(|s| s["name"] == "lock.hold.state.read").filter_map(|s| s["max_ns"].as_f64()).fold(0.0, f64::max) / 1e6;
                let locks = t["nodes"].as_array().unwrap().iter().filter(|n| n[0].as_str().unwrap().starts_with("lock.wait.")).map(|n| n[3].as_f64().unwrap()).sum::<f64>() / 1e6;
                for (v, x) in got[arm].iter_mut().zip([t["dur_ns"].as_f64().unwrap() / 1e6, hold, locks, ms("cpu_ns"), ms("runq_ns"), ms("blocked_ns"), t["cost"]["majflt"].as_f64().unwrap(), slow as f64 / 1e6]) { v.push(x) }
            }
            stop.store(true, SeqCst); writer.await.unwrap(); tokio::time::sleep(Duration::from_millis(1_200)).await;
        }
        for (arm, name) in ["log", "log+look", "journal", "journal+look"].iter().enumerate() {
            let case = format!("{case}, {name}"); println!("BENCH {case:<22} paged out before each draw: {:.1} MB", out[arm] as f64 / got[arm][0].len() as f64 / 1048576.0);
            for (what, v) in WHAT.iter().zip(&mut got[arm]) { say(&case, what, v) }
        }
    }
    println!("BENCH the program's part that draws need, at the end: {} MB", crate::progpages::tests::needed() >> 20);
}
