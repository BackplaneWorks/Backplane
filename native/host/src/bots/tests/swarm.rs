//! Swarms on a real hub (temp home) with a stand-in for the agents: launches, rides and locks are recorded, no agent runs (docs/SWARM.md).
use super::*;
use crate::bots::swarm::ThreadInfo;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Peers {
    launch_barrier: std::sync::OnceLock<tokio::sync::Barrier>,
    ride_barrier: std::sync::OnceLock<tokio::sync::Barrier>,
    /// locks as a real hub keeps them (a FIFO queue behind each holder, a freed lock granted to the next, `lock_parties` answered): the tests of claims across machines
    pub(super) fifo: std::sync::atomic::AtomicBool, pub(super) queue: StdMutex<HashMap<String, Vec<String>>>,
    pub(super) launched: StdMutex<Vec<Value>>, pub(super) rides: StdMutex<Vec<(String, String, String)>>, pub(super) notes: StdMutex<Vec<(String, String, String)>>, pub(super) got: StdMutex<Vec<(String, String)>>,
    pub(super) turn: StdMutex<HashMap<String, String>>, pub(super) locks: StdMutex<HashMap<String, String>>, pub(super) why: StdMutex<HashMap<String, String>>, pub(super) busy: StdMutex<HashMap<String, u64>>,
    pub(super) info_calls: std::sync::atomic::AtomicUsize,
    pub(super) info_many_calls: std::sync::atomic::AtomicUsize,
    /// the bots, so `unclaim` takes their world lock as the real one does (a freed lock is granted to its waiter, and that delivery takes it)
    bots: std::sync::OnceLock<std::sync::Weak<Bots>> }
impl Inbox for Arc<Peers> {
    fn deliver<'a>(&'a self, th: &'a str, _msg: &'a str, text: &'a str, _o: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async move { self.got.lock().unwrap().push((th.into(), text.into())); Ok(()) }) }
    fn stop<'a>(&'a self, _th: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    fn note<'a>(&'a self, th: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { self.notes.lock().unwrap().push((th.into(), id.into(), text.into())); Ok(()) }) }
    fn ride<'a>(&'a self, th: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { self.rides.lock().unwrap().push((th.into(), id.into(), text.into()));
        if let Some(b) = self.ride_barrier.get() { b.wait().await; }
        Ok(()) }) }
    fn info<'a>(&'a self, th: &'a str) -> Fut<'a, Option<ThreadInfo>> { Box::pin(async move {
        self.info_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let known = th == "t-boss" || th == "t-bot" || self.launched.lock().unwrap().iter().any(|a| a["_id"] == th);
        if !known { return None }
        let provider = self.launched.lock().unwrap().iter().find(|a| a["_id"] == th).map(|a| a["provider"].as_str().unwrap_or("").to_string()).unwrap_or("claude".into());
        Some(ThreadInfo { provider, turn: self.turn.lock().unwrap().get(th).cloned().unwrap_or_else(|| "completed".into()), project: "p1".into(), root: "/w".into(), why: self.why.lock().unwrap().get(th).cloned().unwrap_or_default(), busy: self.busy.lock().unwrap().get(th).copied().unwrap_or(0), ..Default::default() })
    }) }
    fn info_many<'a>(&'a self, threads: &'a [String]) -> Fut<'a, HashMap<String, ThreadInfo>> { Box::pin(async move {
        self.info_many_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let launched = self.launched.lock().unwrap();
        let turn = self.turn.lock().unwrap();
        let why = self.why.lock().unwrap();
        let busy = self.busy.lock().unwrap();
        let mut out = HashMap::with_capacity(threads.len());
        for th in threads {
            let known = th == "t-boss" || th == "t-bot" || launched.iter().any(|a| a["_id"] == th.as_str());
            if !known { continue }
            let provider = launched.iter().find(|a| a["_id"] == th.as_str()).map(|a| a["provider"].as_str().unwrap_or("").to_string()).unwrap_or("claude".into());
            out.insert(th.clone(), ThreadInfo { provider, turn: turn.get(th.as_str()).cloned().unwrap_or_else(|| "completed".into()), project: "p1".into(), root: "/w".into(), why: why.get(th.as_str()).cloned().unwrap_or_default(), busy: busy.get(th.as_str()).copied().unwrap_or(0), ..Default::default() });
        }
        out
    }) }
    fn launch<'a>(&'a self, _by: &'a str, a: Value) -> Fut<'a, Result<String, Value>> { Box::pin(async move { let id = a["_id"].as_str().unwrap().to_string(); self.launched.lock().unwrap().push(a);
        if let Some(b) = self.launch_barrier.get() { b.wait().await; }
        Ok(id) }) }
    fn claim<'a>(&'a self, th: &'a str, files: Vec<String>, _n: String) -> Fut<'a, Vec<(String, String, bool, String)>> { Box::pin(async move {
        let mut l = self.locks.lock().unwrap(); let fifo = self.fifo.load(std::sync::atomic::Ordering::SeqCst); let mut q = self.queue.lock().unwrap();
        files.into_iter().map(|f| { let n = crate::bots::swarm::lock_for("/w", &f); let h = l.entry(n.clone()).or_insert_with(|| th.to_string()).clone();
            if fifo && h != th { let w = q.entry(n.clone()).or_default(); if !w.iter().any(|x| x == th) { w.push(th.to_string()) } }
            (n, f, h == th, h) }).collect()
    }) }
    fn lock_parties<'a>(&'a self, name: &'a str) -> Fut<'a, Option<(String, bool, Vec<String>)>> { Box::pin(async move {
        if !self.fifo.load(std::sync::atomic::Ordering::SeqCst) { return None }
        let h = self.locks.lock().unwrap().get(name).cloned().unwrap_or_default(); Some((h, true, self.queue.lock().unwrap().get(name).cloned().unwrap_or_default()))
    }) }
    fn unclaim<'a>(&'a self, th: &'a str, locks: Vec<String>) -> Fut<'a, ()> { Box::pin(async move {
        if let Some(b) = self.bots.get().and_then(std::sync::Weak::upgrade) { let _w = b.world().await; }
        let mut l = self.locks.lock().unwrap(); let mut q = self.queue.lock().unwrap();
        for n in locks { if let Some(w) = q.get_mut(&n) { w.retain(|x| x != th) }
            if l.get(&n).map_or(false, |h| h == th) { l.remove(&n); if let Some(next) = q.get_mut(&n).filter(|w| !w.is_empty()).map(|w| w.remove(0)) { l.insert(n, next); } } } }) }
}

pub(super) async fn hub_of(name: &str) -> (crate::hub::TestHub, Arc<Bots>, Arc<Peers>) {
    let home = crate::plat::tmp::dir(&format!("swarm-{name}"));
    std::fs::write(home.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"toy\",\"root\":\"/w\",\"at\":1}\n").unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let peers = Arc::new(Peers::default());
    let bots = Bots::start_with(hub.clone(), Arc::new(peers.clone())).await;
    let _ = peers.bots.set(Arc::downgrade(&bots));
    (crate::hub::TestHub { hub, _tmp: home }, bots, peers)
}
pub(super) fn rides_to(p: &Peers, th: &str) -> Vec<String> { p.rides.lock().unwrap().iter().filter(|r| r.0 == th).map(|r| r.2.clone()).collect() }
pub(super) async fn post(b: &Arc<Bots>, th: &str, a: Value) -> (bool, Value) { b.tool_call(th, "room_post", &a).await }

#[tokio::test] async fn a_swarm_of_three_peers_wakes_batches_claims_guards_and_ends_with_a_synthesis() {
    let (hub, bots, peers) = hub_of("three").await;
    // started by a thread (the uberbot's would be the same): three peers on three providers, no parent, no reports
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"debounce","goal":"pick a debounce for the encoder","seed":"The encoder bounces for 2 ms.",
        "members":[{"provider":"claude","model":"claude-opus-5-5"},{"provider":"antigravity","model":"gemini-carbon-4"},{"provider":"codex"}]})).await;
    assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let l = peers.launched.lock().unwrap().clone(); assert_eq!(l.len(), 3);
    assert_eq!(l.iter().map(|a| a["title"].as_str().unwrap()).collect::<Vec<_>>(), ["opus · debounce", "gemini · debounce", "codex · debounce"], "a member's thread is named by it first, then the topic");
    for a in &l { assert_eq!((a["subthread"].clone(), a["report"].clone(), a["project"].clone()), (json!(false), json!(false), json!("p1")), "peers: top level, reporting to nobody"); }
    assert!(l[0]["prompt"].as_str().unwrap().contains("1 of 3 equal peers") && l[0]["prompt"].as_str().unwrap().contains("The encoder bounces"), "frontier peer brief: {}", l[0]["prompt"]);
    assert!(l[2]["prompt"].as_str().unwrap().contains("one of 3 peers") && l[2]["prompt"].as_str().unwrap().contains("There is no boss") && l[2]["prompt"].as_str().unwrap().contains("The encoder bounces"), "standard peer brief: {}", l[2]["prompt"]);
    let (opus, gem, codex) = (l[0]["_id"].as_str().unwrap().to_string(), l[1]["_id"].as_str().unwrap().to_string(), l[2]["_id"].as_str().unwrap().to_string());
    { let w = bots.world().await; let rm = w.room(&room).unwrap(); assert!(rm.swarm() && !rm.ephemeral && rm.by == "t-boss" && rm.threads() == vec![opus.clone(), gem.clone(), codex.clone()]); }
    // a member thread lists the room tools; a thread in no room does not
    { use crate::agents::mcp::ToolSet; let set = tools::BotToolSet(bots.clone()); let has = |t: &str| set.list(t).iter().any(|d| d["name"] == "room_post");
      assert!(has(&opus) && !has("t-boss")); }

    // a post wakes every other member at once the first time
    let (ok, p1) = post(&bots, &opus, json!({"room":room,"text":"Idea: a 5 ms integrator.","tags":["idea"]})).await; assert!(ok, "{p1}");
    assert_eq!((rides_to(&peers, &gem).len(), rides_to(&peers, &codex).len(), rides_to(&peers, &opus).len()), (1, 1, 0), "the others hear it, not the poster");
    assert!(rides_to(&peers, &gem)[0].contains("opus [idea]") && rides_to(&peers, &gem)[0].contains("5 ms integrator"));
    // a second post inside the batch window waits; an @mention gets through at once, with what waited
    post(&bots, &opus, json!({"room":room,"text":"Or a state machine with hysteresis."})).await;
    assert_eq!(rides_to(&peers, &gem).len(), 1, "batched: no second wake within the window");
    let (_, m) = post(&bots, &opus, json!({"room":room,"text":"@gemini what does your encoder datasheet say?","tags":["question"]})).await;
    assert_eq!(m["mentioned"], json!([format!("thread:{gem}")]));
    let g = rides_to(&peers, &gem); assert_eq!(g.len(), 2, "a mention is urgent"); assert!(g[1].contains("2 new posts") && g[1].contains("hysteresis") && g[1].contains("@gemini"), "{}", g[1]);
    assert_eq!(rides_to(&peers, &codex).len(), 1, "codex was not mentioned: still batched");

    // claims: one lock per file; a peer's claim of the same file waits; done frees it
    let (_, c1) = post(&bots, &gem, json!({"room":room,"text":"I'll write the integrator.","tags":["claim"],"files":["src/debounce.rs"]})).await;
    assert_eq!(c1["claim"]["state"], "held", "{c1}");
    let (_, c2) = post(&bots, &codex, json!({"room":room,"text":"I'll take debounce.rs too.","tags":["claim"],"files":["src/debounce.rs"]})).await;
    assert_eq!(c2["claim"]["state"], "waiting"); assert!(c2["note"].as_str().unwrap().contains("don't edit"), "{c2}");
    let (_, d) = post(&bots, &gem, json!({"room":room,"text":"Integrator done, tests pass.","tags":["done"],"reply":c1["post"]})).await;
    assert_eq!(d["released"], json!([c1["post"]]));
    for _ in 0..100 { if peers.locks.lock().unwrap().values().all(|h| h != &gem) { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
    assert!(peers.locks.lock().unwrap().values().all(|h| h != &gem), "the lock is free, after the world lock is let go");

    // the rate guard: a seventh post in five minutes is refused
    for i in 0..3 { let (ok, x) = post(&bots, &opus, json!({"room":room,"text":format!("note {i} on bounce timing {}", i * 7)})).await; assert!(ok, "post {i}: {x}") }
    let (ok, x) = post(&bots, &opus, json!({"room":room,"text":"and another"})).await; assert!(!ok && x["error"].as_str().unwrap().contains("slow down"), "{x}");

    // the loop guard: gemini and codex repeat each other with no claim or done: the room pauses, the tripping post wakes nobody
    let say = ["we should really just use the hall sensor instead of the encoder", "really we should just use the hall sensor instead of the encoder", "the hall sensor instead of the encoder is what we should use"];
    let mut paused = Value::Null;
    for i in 0..8 { let th = if i % 2 == 0 { &gem } else { &codex }; let (ok, x) = post(&bots, th, json!({"room":room,"text":say[i % 3],"tags":["critique"]})).await; assert!(ok, "{x}"); if x["paused"].is_string() { paused = x; break } }
    assert_eq!(paused["paused"], "circular", "{paused}");
    { let w = bots.world().await; let rm = w.room(&room).unwrap(); assert_eq!((rm.state.as_str(), rm.reason.as_str()), ("paused", "circular")); }
    assert!(peers.got.lock().unwrap().is_empty() || !peers.got.lock().unwrap().iter().any(|g| g.1.contains("paused itself")), "a guard post, not a report");
    let before = peers.rides.lock().unwrap().len();
    let (_, h) = post(&bots, &gem, json!({"room":room,"text":"still, hall sensor"})).await; assert_eq!(h["held"], true, "paused: held");
    assert_eq!(peers.rides.lock().unwrap().len(), before, "nobody is woken while paused");

    // the person steers: their post resumes the room and reaches every member at once
    let r2 = rpc(&hub, "swarm.post", json!({"room":room,"text":"No hall sensor: keep the encoder. Codex, write the state machine."})).await; assert_eq!(r2["ok"], true, "{r2}");
    { let w = bots.world().await; assert_eq!(w.room(&room).unwrap().state, ""); }
    for th in [&opus, &gem, &codex] { assert!(rides_to(&peers, th).last().unwrap().contains("keep the encoder"), "{th} hears the person at once") }

    // the board as the clients read it
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await; let b = &g["result"];
    let names: Vec<&str> = b["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect(); assert_eq!(names, ["opus", "gemini", "codex"]);
    assert!(b["members"].as_array().unwrap().iter().all(|m| m["color"].as_str().unwrap().starts_with('#')));
    assert!(b["posts"].as_array().unwrap().iter().any(|p| p["guard"] == true && p["text"].as_str().unwrap().contains("circles")), "the guard's own post is on the board");
    assert!(b["posts"].as_array().unwrap().iter().any(|p| p["tags"] == json!(["claim"]) && p["files"] == json!(["src/debounce.rs"])));
    assert_eq!(b["claims"].as_array().unwrap().len(), 1, "codex's waiting claim is still open: {}", b["claims"]);
    assert_eq!(b["room"]["state"], "active");

    // a synthesis ends it: the members are told (no turn started), the starter hears the synthesis, the open claims go
    let (ok, s) = post(&bots, &codex, json!({"room":room,"text":"Synthesis: encoder kept; 3-state machine with 4 ms hysteresis; codex wrote it.","tags":["synthesis"]})).await; assert!(ok, "{s}");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    { let w = bots.world().await; assert_eq!(w.room(&room).unwrap().state, "done"); }
    let told = peers.got.lock().unwrap().clone(); assert!(told.iter().any(|(t, x)| t == "t-boss" && x.contains("is done") && x.contains("4 ms hysteresis")), "{told:?}");
    assert!(peers.notes.lock().unwrap().iter().filter(|n| n.2.contains("The swarm is done")).count() == 3);
    assert!(peers.locks.lock().unwrap().is_empty(), "every claim let go");
    let (ok, e) = post(&bots, &opus, json!({"room":room,"text":"one more thing"})).await; assert!(!ok && e["error"].as_str().unwrap().contains("over"));
    // in the swarm list, done
    let ls = rpc(&hub, "swarm.list", json!({"project":"p1"})).await; assert_eq!(ls["result"]["swarms"][0]["state"], "done");
}

/// Regression for the overnight AB-BA deadlock between `bots.world` and `agents.work_lock`:
/// - `room_post` with `tags: ["claim"]` used to call `inbox.claim` (`agents.work_lock`) while holding `bots.world`.
/// - `locks_tick` / `tool_lock_release` / `work_end` used to call `lock_tell` / `work_tell` (`inbound` -> mailroom -> `bots.world`) while holding `agents.work_lock`.
/// Both sides now drop their lock before crossing into the other subsystem.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn swarm_claim_and_lock_release_never_deadlock_between_bots_world_and_work_lock() {
    let dir = crate::plat::tmp::dir("swarm-claim-lock-deadlock");
    let root = dir.join("proj"); std::fs::create_dir_all(&root).unwrap();
    let bin = dir.join("bin"); std::fs::create_dir_all(&bin).unwrap();
    let cfg = crate::hub::Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"P","root":root.to_string_lossy(),"at":1}),
        json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"A","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"B","provider":"codex","model":"","at":1}),
        json!({"$":"RoomSet","id":"r1","name":"race","members":"thread:t1\nthread:t2","ephemeral":false,"closed":false,"kind":"swarm","project":"p1","goal":"g","by":"","state":"","reason":"","at":1}),
    ]).await.unwrap();
    let ag = crate::agents::Agents::start_host(hub.clone(), crate::agents::proc::Cli::standin(&bin), crate::agents::host::HostInfo { home: dir.to_path_buf(), ..Default::default() }).await.unwrap();
    let bots = crate::bots::start(hub.clone(), ag.clone()).await;

    // 1. Structural check: while `agents.work_lock` is held, `room_post` with `claim` drops `bots.world` before waiting on `work_lock`,
    //    so concurrent callers of `bots.world()` (GPUI view.open, room_read, guard watch) are NOT blocked.
    {
        let held_work = ag.work_lock.lock().await;
        let b2 = bots.clone();
        let claim_task = tokio::spawn(async move {
            b2.tool_call("t1", "room_post", &json!({"room":"r1","text":"claiming a.rs","tags":["claim"],"files":["a.rs"]})).await
        });
        // Wait until the room_post commits RoomPosted and reaches finish_claim (blocked on work_lock).
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Ok(w) = tokio::time::timeout(std::time::Duration::from_millis(200), bots.world()).await {
                    if w.room_lines.get("r1").map_or(false, |v| !v.is_empty()) { break }
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.expect("bots.world() must remain acquirable while room_post claim waits on agents.work_lock");
        drop(held_work);
        let (ok, r) = tokio::time::timeout(std::time::Duration::from_secs(5), claim_task).await.expect("claim task finishes").unwrap();
        assert!(ok && r["claim"]["state"] == "held", "claim succeeded: {r}");
    }

    // 2. Structural check: while `bots.world` is held, `tool_lock_release` (with a waiter that triggers `lock_tell` -> `inbound` -> `bots.world`)
    //    must release `agents.work_lock` BEFORE delivering `lock_tell`, so `agents.work_lock` is NOT blocked while `lock_tell` waits on `bots.world`.
    {
        let (ok, r) = ag.tool_lock_acquire("t1", &json!({"name":"shared-lk","note":"holder"})).await; assert!(ok && r["held"] == true, "{r}");
        let (ok, r) = ag.tool_lock_acquire("t2", &json!({"name":"shared-lk","note":"waiter"})).await; assert!(ok && r["held"] == false, "{r}");
        let held_bots = bots.world().await;
        let ag2 = ag.clone();
        let rel_task = tokio::spawn(async move { ag2.tool_lock_release("t1", &json!({"name":"shared-lk"})).await });
        // Give rel_task time to complete the lock transition, drop work_lock, and park on bots.world inside lock_tell.
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if ag.lock_of("t2").await.map_or(false, |(_, l)| l.owner() == "t2" && l.ready) { break }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.expect("lock transition must commit even while bots.world is held");
        // Now verify work_lock is free while bots.world is still held!
        let _wl = tokio::time::timeout(std::time::Duration::from_secs(2), ag.work_lock.lock()).await.expect("agents.work_lock must be released before lock_tell waits on bots.world");
        drop(_wl);
        drop(held_bots);
        let (ok, r) = tokio::time::timeout(std::time::Duration::from_secs(5), rel_task).await.expect("release task finishes").unwrap();
        assert!(ok && r["released"] == true, "{r}");
    }

    // 3. Concurrent stress: hammer `room_post(claim)` alongside `tool_lock_acquire` + `tool_lock_release` + `locks_tick`.
    //    Alternate between t1 and t2 (4 claims each) to stay under the per-member rate limit (6 posts / 5 min).
    let stress = async {
        let mut js = tokio::task::JoinSet::new();
        for i in 0..8usize {
            let b = bots.clone();
            let th = if i % 2 == 0 { "t1" } else { "t2" };
            js.spawn(async move {
                let (ok, r) = b.tool_call(th, "room_post", &json!({"room":"r1","text":format!("stress claim {i} by {th}"),"tags":["claim"],"files":[format!("f{i}.rs")]})).await;
                assert!(ok, "claim {i}: {r}");
            });
            let a = ag.clone();
            js.spawn(async move {
                let nm = format!("lk-{i}");
                let _ = a.tool_lock_acquire("t1", &json!({"name":nm,"note":"h"})).await;
                let _ = a.tool_lock_acquire("t2", &json!({"name":nm,"note":"w"})).await;
                let _ = a.tool_lock_release("t1", &json!({"name":nm})).await;
                a.locks_tick().await;
            });
        }
        while let Some(res) = js.join_next().await { res.unwrap(); }
    };
    // Windows git snapshots and NTFS fsync across 16 concurrent claims + lock releases can exceed 15s without deadlocking.
    let stress_budget = std::time::Duration::from_secs(if cfg!(windows) { 90 } else { 15 });
    tokio::time::timeout(stress_budget, stress).await.expect("concurrent claims and lock releases must not deadlock");
    // 4. Verify zero-I/O `ping_writer` answers with the current log length without appending.
    let before_ping = hub.store.len() as u64;
    let pinged = tokio::time::timeout(std::time::Duration::from_secs(2), hub.ping_writer()).await.expect("ping_writer answers").unwrap();
    assert_eq!(pinged, before_ping);
    assert_eq!(hub.store.len() as u64, before_ping);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test] async fn limits_budgets_off_disables_swarm_budget_and_post_caps_while_default_on_keeps_guardrails() {
    let (hub, bots, peers) = hub_of("limits-budgets").await;
    // 1. Default (on): new swarm gets SWARM_BUDGET, explicit 0 sets unlimited, and swarm_control budget accepts 0.
    let (ok, r_def) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"default-cap","members":[{"provider":"claude"},{"provider":"codex"}]})).await;
    assert!(ok, "{r_def}");
    let r_def_id = r_def["room"].as_str().unwrap().to_string();
    {
        let w = bots.world().await;
        assert_eq!(w.room(&r_def_id).unwrap().budget, crate::bots::gate::SWARM_BUDGET, "default-on preserves guardrails for other users");
    }
    let (ok, r_zero) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"zero-cap","members":[{"provider":"claude"},{"provider":"codex"}],"budget":{"posts":0,"turns":0,"tokens":0}})).await;
    assert!(ok, "{r_zero}");
    let r_zero_id = r_zero["room"].as_str().unwrap().to_string();
    {
        let w = bots.world().await;
        assert_eq!(w.room(&r_zero_id).unwrap().budget, crate::bots::gate::Budget::default(), "explicit 0 sets unlimited");
    }
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":r_def_id,"action":"budget","budget":{"posts":0}})).await["ok"], true);
    {
        let w = bots.world().await;
        let b = w.room(&r_def_id).unwrap().budget;
        assert_eq!((b.posts, b.turns, b.tokens), (0, crate::bots::gate::SWARM_BUDGET.turns, crate::bots::gate::SWARM_BUDGET.tokens));
    }

    // 2. Create a swarm with a tight budget while limits.budgets is on, then turn limits.budgets off.
    let (ok, r_tight) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"tight","members":[{"provider":"claude"},{"provider":"codex"}],"budget":{"posts":2,"turns":1,"tokens":100}})).await;
    assert!(ok, "{r_tight}");
    let tight_id = r_tight["room"].as_str().unwrap().to_string();
    let (a, _b) = {
        let w = bots.world().await;
        let ths = w.room(&tight_id).unwrap().threads();
        (ths[0].clone(), ths[1].clone())
    };

    hub.hub.commit(&json!({"$":"SettingSet","key":crate::agents::budget::ENABLED_KEY,"value":"off","at":now_s()})).await.unwrap();

    // New swarms created while limits.budgets=off have unlimited (0/0/0) budgets.
    let (ok, r_off) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"unbounded","members":[{"provider":"claude"},{"provider":"codex"}],"budget":{"posts":5,"turns":5,"tokens":500}})).await;
    assert!(ok, "{r_off}");
    let off_id = r_off["room"].as_str().unwrap().to_string();
    {
        let w = bots.world().await;
        assert_eq!(w.room(&off_id).unwrap().budget, crate::bots::gate::Budget::default(), "limits.budgets=off creates swarms unlimited");
    }

    // Existing tight-budget swarm neither refuses >6 posts/5min nor pauses on budget or chatter (>12 posts without claim/done).
    let topics = ["pumps", "valves", "gears", "belts", "chains", "springs", "levers", "cams", "rods", "pins", "nuts", "bolts", "keys", "hubs"];
    for (i, w) in topics.iter().enumerate() {
        let (ok, x) = post(&bots, &a, json!({"room":tight_id,"text":format!("distinct point {i} about {w} geometry")})).await;
        assert!(ok, "post {i} should not be rate-refused when limits.budgets=off: {x}");
        assert!(x["paused"].is_null() && x["held"].is_null(), "post {i} should stay live: {x}");
    }
    // Simulate turns and tokens way past the old tight budget and tick: must not pause on budget.
    hub.hub.commit(&json!({"$":"TurnChanged","thread":a,"state":"running","at":now_s()})).await.unwrap();
    hub.hub.commit(&json!({"$":"TurnUsage","thread":a,"provider":"claude","model":"opus","key":"u1","input":5000,"cread":0,"cwrite":0,"output":5000,"reasoning":0,"cost":0,"at":now_s()})).await.unwrap();
    bots.swarm_tick(now_s()).await;
    {
        let w = bots.world().await;
        let rm = w.room(&tight_id).unwrap();
        assert_eq!(rm.state, "", "existing swarm must not pause on budget tick when limits.budgets=off: {:?}", rm.reason);
    }
    let _ = peers;
}

#[tokio::test(flavor = "multi_thread")]
async fn board_from_mode_batches_member_info_in_one_info_many_call() {
    let (_hub, bots, peers) = hub_of("batched-info").await;
    let members: Vec<Value> = (0..6).map(|i| json!({"provider":"claude","name":format!("m{i}")})).collect();
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"batched","members":members})).await;
    assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap();
    peers.info_calls.store(0, std::sync::atomic::Ordering::Relaxed);
    peers.info_many_calls.store(0, std::sync::atomic::Ordering::Relaxed);
    let b = bots.board(room, "", 50, false).await.unwrap();
    assert_eq!(b["members"].as_array().unwrap().len(), 6);
    assert_eq!(peers.info_many_calls.load(std::sync::atomic::Ordering::Relaxed), 1, "board() must batch all member lookups into one info_many() call");
    assert_eq!(peers.info_calls.load(std::sync::atomic::Ordering::Relaxed), 0, "board() must not call serial info() per member");
}

