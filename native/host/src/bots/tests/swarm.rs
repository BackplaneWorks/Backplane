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
        let known = th == "t-boss" || th == "t-bot" || self.launched.lock().unwrap().iter().any(|a| a["_id"] == th);
        if !known { return None }
        let provider = self.launched.lock().unwrap().iter().find(|a| a["_id"] == th).map(|a| a["provider"].as_str().unwrap_or("").to_string()).unwrap_or("claude".into());
        Some(ThreadInfo { provider, turn: self.turn.lock().unwrap().get(th).cloned().unwrap_or_else(|| "completed".into()), project: "p1".into(), root: "/w".into(), why: self.why.lock().unwrap().get(th).cloned().unwrap_or_default(), busy: self.busy.lock().unwrap().get(th).copied().unwrap_or(0), ..Default::default() })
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

#[tokio::test]
async fn swarm_64_peers_launch_together_and_hear_the_same_board_in_batches() {
    use std::time::Duration;
    use tokio::time::timeout;
    let (hub, bots, peers) = hub_of("parallel").await;
    let member = json!({"provider":"antigravity", "model":"gemini-helium"});
    let args = json!({"topic":"parallel", "seed":"seed-end", "members":vec![member; 64]});
    // No launch can return before the last launch starts.
    peers.launch_barrier.set(tokio::sync::Barrier::new(64)).unwrap();
    let (ok, r) = timeout(Duration::from_secs(10), bots.tool_call("t-boss", "swarm_create", &args))
        .await.expect("all 64 launches must be in flight together");
    assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap();
    let threads = {
        let w = bots.world().await;
        let rm = w.room(room).unwrap();
        assert!(rm.budget.turns > 128);
        rm.threads()
    };
    assert_eq!(threads.len(), 64);
    assert_eq!(threads.iter().collect::<std::collections::HashSet<_>>().len(), 64);
    let rows = r["members"].as_array().unwrap();
    assert_eq!(rows.len(), 64);
    let launches = peers.launched.lock().unwrap().clone();
    assert_eq!(launches.len(), 64);
    for (i, th) in threads.iter().enumerate() {
        assert_eq!(rows[i]["thread"], th.as_str());
        let a = launches.iter().find(|a| a["_id"] == th.as_str()).unwrap();
        let prompt = a["prompt"].as_str().unwrap();
        assert!(prompt.contains(room) && prompt.ends_with("seed-end") && prompt.len() < 4096);
        assert!(rows.iter().all(|row| prompt.contains(row["name"].as_str().unwrap())));
        assert!(bots.member_of(th));
    }
    // The initial fan-out must not wait for an earlier inbox to finish.
    peers.ride_barrier.set(tokio::sync::Barrier::new(64)).unwrap();
    let first = json!({"room":room,"text":"share initial ideas"});
    let posted = timeout(Duration::from_secs(10), rpc(&hub, "swarm.post", first)).await.unwrap();
    assert_eq!(posted["ok"], true);
    assert_eq!(peers.rides.lock().unwrap().len(), 64);
    // Every member posts a similar introduction at once. Feed the real post path,
    // including the guards, with enough multibyte text to overflow a single note.
    let burst = threads.iter().enumerate().map(|(i, th)| {
        post(&bots, th, json!({"room":room, "text":format!("item-{i}: {}", "電".repeat(500)), "tags":["idea"]}))
    });
    for (ok, reply) in futures_util::future::join_all(burst).await {
        assert!(ok && reply["held"].is_null() && reply["paused"].is_null(), "{reply}");
    }
    assert_eq!(peers.rides.lock().unwrap().len(), 64);
    timeout(Duration::from_secs(10), bots.give_due(room, u64::MAX)).await.unwrap();
    bots.give_due(room, u64::MAX).await;
    for (i, th) in threads.iter().enumerate() {
        let notes = rides_to(&peers, th);
        assert_eq!(notes.len(), 2);
        let note = &notes[1];
        assert!(note.contains("63 new posts") && note.len() < 12500 && note.contains("room_read"));
        for j in 0..64 { assert_eq!(note.contains(&format!("item-{j}:")), i != j); }
    }
    let board = rpc(&hub, "swarm.get", json!({"room":room})).await;
    assert_eq!(board["result"]["members"].as_array().unwrap().len(), 64);
}

#[tokio::test]
async fn swarm_create_and_add_obey_the_same_limit_as_the_schema() {
    let (_hub, bots, peers) = hub_of("capacity").await;
    let schema = &crate::bots::swarm::defs()[0]["inputSchema"]["properties"]["members"];
    assert_eq!(schema["maxItems"], 128);
    assert_eq!(schema["description"], "2 to 128 members.");
    let args = |n| json!({"topic":"full","members":vec![json!({"provider":"codex"}); n]});
    assert!(!bots.tool_call("t-boss", "swarm_create", &args(129)).await.0);
    assert!(peers.launched.lock().unwrap().is_empty());
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &args(128)).await;
    assert!(ok, "{r}");
    assert_eq!(r["members"].as_array().unwrap().len(), 128);
    let (ok, e) = bots.swarm_control("t-boss", &json!({"room":r["room"],"action":"add","provider":"codex"})).await;
    assert!(!ok && e["error"].as_str().unwrap().contains("128"), "{e}");
}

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

#[tokio::test] async fn a_swarm_whose_members_are_all_idle_pauses_and_its_starter_hears() {
    let (hub, bots, peers) = hub_of("idle").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"quiet","members":[{"provider":"claude"},{"provider":"codex"}]})).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    bots.swarm_tick(now_s()).await;
    { let w = bots.world().await; assert_eq!(w.room(&room).unwrap().state, "", "not idle long enough yet"); }
    // a member whose turn is over but whose work still runs (a landing under work_run, a wake it set) is busy, not idle: no pause mid-landing
    let m0 = peers.launched.lock().unwrap()[0]["_id"].as_str().unwrap().to_string();
    peers.busy.lock().unwrap().insert(m0.clone(), 1);
    bots.swarm_tick(now_s() + crate::bots::gate::LIMITS.idle + 1).await;
    { let w = bots.world().await; assert_eq!(w.room(&room).unwrap().state, "", "a member monitoring its work keeps the swarm going"); }
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await; assert_eq!(g["result"]["members"][0]["state"], "monitoring");
    peers.busy.lock().unwrap().remove(&m0);
    bots.swarm_tick(now_s() + crate::bots::gate::LIMITS.idle + 1).await;
    { let w = bots.world().await; let rm = w.room(&room).unwrap(); assert_eq!((rm.state.as_str(), rm.reason.as_str()), ("paused", "idle")); }
    assert!(peers.got.lock().unwrap().iter().any(|(t, x)| t == "t-boss" && x.contains("paused itself")));
    // the person (a client) resumes; then stops it: no synthesis, the members told
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":room,"action":"resume"})).await["ok"], true);
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":room,"action":"stop"})).await["ok"], true);
    { let w = bots.world().await; assert_eq!(w.room(&room).unwrap().state, "stopped"); }
    // a member cannot control it
    let m = peers.launched.lock().unwrap()[0]["_id"].as_str().unwrap().to_string();
    let (ok, x) = bots.tool_call(&m, "swarm_control", &json!({"room":room,"action":"resume"})).await; assert!(!ok, "{x}");
}

#[tokio::test] async fn members_join_and_leave_and_a_running_codex_member_is_not_restarted_by_a_peer() {
    let (hub, bots, peers) = hub_of("members").await;
    let (_, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"pair","members":[{"provider":"claude","role":"designer"},{"provider":"codex","role":"tester"}]})).await;
    let room = r["room"].as_str().unwrap().to_string();
    let (des, tst) = { let l = peers.launched.lock().unwrap(); (l[0]["_id"].as_str().unwrap().to_string(), l[1]["_id"].as_str().unwrap().to_string()) };
    peers.turn.lock().unwrap().insert(tst.clone(), "running".into());
    post(&bots, &des, json!({"room":room,"text":"first sketch"})).await;
    assert!(rides_to(&peers, &tst).is_empty() && peers.notes.lock().unwrap().iter().any(|n| n.0 == tst), "a running Codex turn takes it with its next tool result, not a restart");
    post(&bots, &des, json!({"room":room,"text":"@tester look at this"})).await;
    assert!(rides_to(&peers, &tst).is_empty(), "a mention gets there at once, but still never restarts a running Codex turn (the live run: five restarts and no post)");
    assert_eq!(rpc(&hub, "swarm.post", json!({"room":room,"text":"tester: stop and write the tests"})).await["ok"], true);
    assert_eq!(rides_to(&peers, &tst).len(), 1, "the person's word steers it");
    // added by the person: it starts with the joining brief and hears only what comes after it joined
    let a = rpc(&hub, "swarm.act", json!({"room":room,"action":"add","provider":"claude","role":"critic"})).await; assert_eq!(a["ok"], true, "{a}");
    let crit = a["result"]["thread"].as_str().unwrap().to_string();
    assert_eq!(peers.launched.lock().unwrap().last().unwrap()["title"], "critic · pair", "one added later too");
    assert!(peers.launched.lock().unwrap().last().unwrap()["prompt"].as_str().unwrap().contains("room_read the board first"));
    post(&bots, &des, json!({"room":room,"text":"second sketch, with @critic please"})).await;
    let c = rides_to(&peers, &crit); assert_eq!(c.len(), 1); assert!(c[0].contains("second sketch") && !c[0].contains("first sketch"), "{}", c[0]);
    // removed: no longer a member
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":room,"action":"remove","thread":tst})).await["ok"], true);
    let (ok, _) = post(&bots, &tst, json!({"room":room,"text":"am I still here?"})).await; assert!(!ok);
}

fn line(b: &Value) -> String { b["room"]["need"]["line"].as_str().unwrap_or("").to_string() }

#[tokio::test] async fn a_person_started_swarm_that_goes_idle_says_so_in_one_line_with_resume_and_resume_delivers_what_was_held() {
    let (hub, bots, peers) = hub_of("idle-line").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"quiet","members":[{"provider":"claude"},{"provider":"codex"}]})).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let (a, b) = { let l = peers.launched.lock().unwrap(); (l[0]["_id"].as_str().unwrap().to_string(), l[1]["_id"].as_str().unwrap().to_string()) };
    // a tick with nothing new writes nothing (the need facts are written only when they change)
    bots.swarm_tick(now_s()).await; let n0 = log(&hub).len(); bots.swarm_tick(now_s()).await; bots.swarm_tick(now_s()).await;
    assert_eq!(log(&hub).len(), n0, "quiet ticks add no events: {:?}", &log(&hub)[n0..]);
    bots.swarm_tick(now_s() + crate::bots::gate::LIMITS.idle + 1).await;
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    assert_eq!(line(&g), "Paused: all members idle 10 min", "{}", g["room"]);
    assert_eq!(g["room"]["need"]["actions"], json!([{"label":"Resume","act":"resume","room":room,"thread":""}]));
    let told = peers.got.lock().unwrap().clone(); assert!(told.iter().any(|(t, x)| t == "t-boss" && x.contains("idle for 10 minutes")), "the starter hears: {told:?}");
    // a member posts while it is paused: held, nobody woken
    let before = rides_to(&peers, &b).len();
    let (_, h) = post(&bots, &a, json!({"room":room,"text":"Found it: the clock was gated.","tags":["idea"]})).await; assert_eq!(h["held"], true, "{h}");
    assert_eq!(rides_to(&peers, &b).len(), before);
    assert_eq!(rpc(&hub, "swarm.get", json!({"room":room})).await["result"]["posts"].as_array().unwrap().iter().filter(|p| p["held"] == "paused").count(), 1);
    // the person presses Resume: the held post reaches the others, and the board no longer shows it held
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":room,"action":"resume"})).await["ok"], true);
    let heard = rides_to(&peers, &b); assert!(heard.last().unwrap().contains("the clock was gated"), "the held post is delivered on resume: {heard:?}");
    assert!(!rides_to(&peers, &a).iter().any(|x| x.contains("the clock was gated")), "not to its own poster");
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    let p = g["posts"].as_array().unwrap().iter().find(|p| p["text"].as_str().map_or(false, |t| t.contains("clock was gated"))).unwrap().clone();
    assert_eq!((p["held"].clone(), p["released"].clone()), (json!(""), json!(true)), "{p}");
    assert!(g["room"]["need"].is_null(), "resumed: nothing needed: {}", g["room"]);
    // paused again; this time the person posts on the board instead of pressing Resume: the held post is delivered all the same
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":room,"action":"pause"})).await["ok"], true);
    let (_, h) = post(&bots, &b, json!({"room":room,"text":"The LDO runs hot at 2 A.","tags":["idea"]})).await; assert_eq!(h["held"], true, "{h}");
    assert_eq!(rpc(&hub, "swarm.post", json!({"room":room,"text":"Go on, both of you."})).await["ok"], true);
    for _ in 0..100 { if rides_to(&peers, &a).iter().any(|x| x.contains("LDO runs hot")) { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
    assert!(rides_to(&peers, &a).iter().any(|x| x.contains("LDO runs hot")), "the person's post resumes it and the held post reaches the others: {:?}", rides_to(&peers, &a));
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    assert!(g["posts"].as_array().unwrap().iter().any(|p| p["text"].as_str().map_or(false, |t| t.contains("LDO runs hot")) && p["released"] == true), "{}", g["posts"]);
}

#[tokio::test] async fn a_bots_swarm_resumes_and_raises_its_budget_by_policy_and_only_money_past_the_cap_reaches_the_person() {
    let (hub, bots, peers) = hub_of("bot-policy").await;
    hub.hub.commit(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"t-bot","at":2})).await.unwrap();
    let (ok, r) = bots.tool_call("t-bot", "swarm_create", &json!({"topic":"web ui","project":"p1","members":[{"provider":"claude"},{"provider":"codex"}],"budget":{"posts":4}})).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let (a, b) = { let l = peers.launched.lock().unwrap(); (l[0]["_id"].as_str().unwrap().to_string(), l[1]["_id"].as_str().unwrap().to_string()) };
    // idle: woken by the hub, twice, then left for the starter; never the person's
    let t0 = now_s();
    for i in 1..=2u64 { bots.swarm_tick(t0 + i * (crate::bots::gate::LIMITS.idle + 1)).await;
        let w = bots.world().await; assert_eq!(w.room(&room).unwrap().state, "", "idle {i}: resumed by policy"); }
    assert!(rides_to(&peers, &a).iter().any(|x| x.contains("the hub woke them (1 of 2)")), "{:?}", rides_to(&peers, &a));
    bots.swarm_tick(t0 + 3 * (crate::bots::gate::LIMITS.idle + 1)).await;
    { let w = bots.world().await; let rm = w.room(&room).unwrap(); assert_eq!((rm.state.as_str(), rm.reason.as_str()), ("paused", "idle")); }
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    assert!(g["room"]["need"].is_null(), "a bot's routine pause is no Needs you of the person's: {}", g["room"]);
    { let w = bots.world().await; assert_eq!(w.setting(&crate::present::swarm_need::key(&room), "").contains("\"for\":\"starter\""), true, "the facts say whose it is (the sidebar reads them)"); }
    assert!(peers.got.lock().unwrap().iter().any(|(t, x)| t == "t-bot" && x.contains("paused itself")), "its starter hears");
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":room,"action":"resume"})).await["ok"], true);
    // the budget: when its posts run out the policy raises them (half the default at least, up to four times it) and the post goes on, said on the board
    for (i, th) in [&a, &b, &a, &b].into_iter().enumerate() { let (ok, x) = post(&bots, th, json!({"room":room,"text":format!("step {i} of the layout"),"tags":["claim"],"files":[format!("f{i}.rs")]})).await; assert!(ok, "{x}"); assert!(x["held"].is_null(), "post {i}: {x}"); }
    let rm = { let w = bots.world().await; w.room(&room).unwrap().clone() };
    assert_eq!((rm.state.as_str(), rm.budget.posts), ("", 154), "raised by policy, not paused");
    assert!(rpc(&hub, "swarm.get", json!({"room":room})).await["result"]["posts"].as_array().unwrap().iter().any(|p| p["guard"] == true && p["text"].as_str().unwrap().contains("raised by policy to 154")));
    assert!(rpc(&hub, "swarm.get", json!({"room":room})).await["result"]["room"]["need"].is_null());
}

#[tokio::test] async fn the_persons_swarm_out_of_budget_offers_raise_and_a_member_whose_sign_in_expired_says_so_and_goes_on_once_it_works() {
    let (hub, bots, peers) = hub_of("budget-signin").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"ui","members":[{"provider":"claude"},{"provider":"codex"}],"budget":{"posts":2}})).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let (a, b) = { let l = peers.launched.lock().unwrap(); (l[0]["_id"].as_str().unwrap().to_string(), l[1]["_id"].as_str().unwrap().to_string()) };
    post(&bots, &a, json!({"room":room,"text":"first idea about the grid"})).await;
    let (_, x) = post(&bots, &b, json!({"room":room,"text":"second idea about the header"})).await; assert_eq!(x["paused"], "budget", "{x}");
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    assert_eq!(line(&g), "Paused: budget used (posts)");
    let acts: Vec<&str> = g["room"]["need"]["actions"].as_array().unwrap().iter().map(|a| a["act"].as_str().unwrap()).collect(); assert_eq!(acts, ["raise", "resume"]);
    assert_eq!(rpc(&hub, "swarm.act", json!({"room":format!("h|{room}"),"action":"raise"})).await["ok"], true, "a row's hub-prefixed room id is taken");
    { let w = bots.world().await; let rm = w.room(&room).unwrap(); assert_eq!((rm.state.as_str(), rm.budget.posts), ("", 152)); }
    // the codex member fails on its sign-in: the tick reads why, its thread says so, the swarm's line names it with Sign in and Move to Claude
    peers.turn.lock().unwrap().insert(b.clone(), "failed".into());
    peers.why.lock().unwrap().insert(b.clone(), "Codex sign-in expired: tap to sign in again".into());
    hub.hub.commit(&json!({"$":"SettingSet","key":"account.signin.alert.codex","value":"{\"provider\":\"codex\"}","at":now_s()})).await.unwrap();
    bots.swarm_tick(now_s()).await;
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    // (the board reads the members' state from the stand-in's turn: "failed")
    assert_eq!(line(&g), "Member codex failed: Codex sign-in expired", "{}", g["room"]);
    let acts: Vec<(&str, &str)> = g["room"]["need"]["actions"].as_array().unwrap().iter().map(|a| (a["label"].as_str().unwrap(), a["act"].as_str().unwrap())).collect();
    assert_eq!(acts, [("Sign in to Codex", "signin"), ("Move to Claude", "move")]);
    assert!(log(&hub).iter().any(|e| e["$"] == "ActivityLogged" && e["thread"] == b.as_str() && e["summary"].as_str().unwrap_or("").starts_with("Codex sign-in expired: this swarm member")), "the member's own thread says it");
    bots.swarm_tick(now_s()).await;
    assert!(rides_to(&peers, &b).iter().all(|x| !x.contains("sign-in works again")), "still expired: no restart");
    // the person signs in (the hub's expired record goes): the member goes on by itself
    hub.hub.commit(&json!({"$":"SettingSet","key":"account.signin.alert.codex","value":"","at":now_s()})).await.unwrap();
    bots.swarm_tick(now_s()).await;
    assert!(rides_to(&peers, &b).iter().any(|x| x.contains("Codex sign-in works again")), "{:?}", rides_to(&peers, &b));
    assert!(rpc(&hub, "swarm.get", json!({"room":room})).await["result"]["posts"].as_array().unwrap().iter().any(|p| p["text"].as_str().unwrap_or("").contains("codex is back")));
    // Move to Claude: a Claude member with its role joins and the failed one leaves
    let m = rpc(&hub, "swarm.act", json!({"room":room,"action":"move","thread":a})).await; assert_eq!(m["ok"], true, "{m}");
    assert_eq!(peers.launched.lock().unwrap().last().unwrap()["provider"], "claude");
    { let w = bots.world().await; assert!(!w.room(&room).unwrap().threads().contains(&a)); }
}

#[tokio::test] async fn a_swarm_with_failed_or_missing_members_still_pauses_and_auto_ends_after_24h_idle() {
    let (hub, bots, peers) = hub_of("stale-end").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"stale","members":[{"provider":"claude"},{"provider":"codex"}]})).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let (a, b) = { let l = peers.launched.lock().unwrap(); (l[0]["_id"].as_str().unwrap().to_string(), l[1]["_id"].as_str().unwrap().to_string()) };
    // a failed member + a claim held: still pauses on idle after LIMITS.idle
    peers.turn.lock().unwrap().insert(a.clone(), "failed".into());
    peers.why.lock().unwrap().insert(a.clone(), "tool error".into());
    post(&bots, &b, json!({"room":room,"text":"claiming file","tags":["claim"],"files":["src/a.rs"]})).await;
    let t_pause = now_s() + crate::bots::gate::LIMITS.idle + 10;
    bots.swarm_tick(t_pause).await;
    { let w = bots.world().await; let rm = w.room(&room).unwrap(); assert_eq!((rm.state.as_str(), rm.reason.as_str()), ("paused", "idle")); }
    assert!(!peers.locks.lock().unwrap().is_empty(), "claim still held while paused");
    // 24h idle while paused: auto-ends as stopped/idle, releases claims, and does not wake starter again
    let got_before = peers.got.lock().unwrap().len();
    bots.swarm_tick(t_pause + crate::sidebar::SWARM_STALE + 1).await;
    for _ in 0..100 { if peers.locks.lock().unwrap().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
    { let w = bots.world().await; let rm = w.room(&room).unwrap(); assert_eq!((rm.state.as_str(), rm.reason.as_str()), ("stopped", "idle")); }
    assert!(peers.locks.lock().unwrap().is_empty(), "claims released on auto-end");
    assert_eq!(peers.got.lock().unwrap().len(), got_before, "starter not woken on auto-end");
    let g = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    assert!(g["room"]["need"].is_null());
}

#[tokio::test] async fn swarm_board_includes_markdown_blocks_for_posts_and_preserves_copy() {
    let (hub, bots, peers) = hub_of("board-blocks").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"blocks","members":[{"provider":"claude"},{"provider":"codex"}]})).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let a = peers.launched.lock().unwrap()[0]["_id"].as_str().unwrap().to_string();
    post(&bots, &a, json!({"room":room,"text":"Check `EPC2306` in `docs/architecture.md`:\n```bash\necho ok\n```"})).await;
    let board = bots.board(&room, "", 50, false).await.unwrap();
    let posts = board["posts"].as_array().unwrap();
    let p = posts.iter().find(|p| p["text"].as_str().unwrap_or("").contains("EPC2306")).unwrap();
    assert!(p["copy"].is_array(), "{p}");
    let b = p["blocks"].to_string();
    assert!(b.contains(r#""tag":"code""#) && b.contains("EPC2306") && b.contains(r#""tag":"pre""#), "{b}");
    let agent_board = bots.board(&room, "", 50, true).await.unwrap();
    let ap = agent_board["posts"].as_array().unwrap().iter().find(|p| p["text"].as_str().unwrap_or("").contains("EPC2306")).unwrap();
    assert!(ap.get("blocks").is_none() && ap.get("copy").is_none());
}

#[tokio::test] async fn room_page_renders_markdown_blocks_images_and_preserves_claim_files() {
    let (hub, bots, _peers) = hub_of("room-page-md").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"md","members":[{"provider":"claude"},{"provider":"codex"}]})).await;
    assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let a = { let w = bots.world().await; w.room(&room).unwrap().threads()[0].clone() };
    let img_dir = hub.hub.cfg.home.join("shots");
    std::fs::create_dir_all(&img_dir).unwrap();
    let img_path = img_dir.join("wave.png");
    std::fs::write(&img_path, b"fake").unwrap();
    let img_s = img_path.to_string_lossy().into_owned();
    let md_text = format!("### Summary\n\n**Bold** `EPC2306` and {img_s}\n\n| A | B |\n|---|---|\n| 1 | 2 |\n");
    let (_, cp) = post(&bots, &a, json!({"room":room,"text":md_text,"tags":["claim"],"files":["src/power.rs"]})).await;
    assert_eq!(cp["claim"]["state"], "held");
    let pg = crate::bots::room_page(&hub.hub, &room, now_s()).await.unwrap();
    assert!(pg["posts"].as_array().unwrap().is_empty(), "swarm room_page skips duplicate posts array");
    let posts = pg["swarm"]["posts"].as_array().unwrap();
    let p = posts.iter().find(|p| p["from"] != "hub").unwrap();
    let blocks = p["blocks"].as_array().unwrap();
    assert!(blocks.iter().any(|b| b["tag"] == "h5"), "heading block present: {blocks:?}");
    assert!(blocks.iter().any(|b| b["tag"] == "table"), "table block present: {blocks:?}");
    assert_eq!(p["files"], json!(["src/power.rs"]), "claim files preserved");
    let imgs = p["images"].as_array().unwrap();
    assert_eq!(imgs.len(), 1);
    assert!(imgs[0]["url"].as_str().unwrap().contains("/message-image?entry="));
    assert!(posts.iter().all(|row| row["images"].as_array().map_or(true, |a| a.iter().all(|x| x.is_object()))), "room_page never leaves raw string images");
    // swarm.get (board) includes string image paths for mobile/web clients
    let b = rpc(&hub, "swarm.get", json!({"room":room})).await["result"].clone();
    let bp = b["posts"].as_array().unwrap().iter().find(|p| p["from"] != "hub").unwrap();
    assert_eq!(bp["images"], json!([img_s]));
}

/// A link to a swarm (Bub's "Room: [..](backplane://room/<id>)", or its conversation `backplane://conv/room%3A<id>`) resolves to the room, saying it is a swarm,
/// though the bots directory lists no swarm: the phones and the web open its board, never "That room is not on this hub."
#[tokio::test] async fn a_link_to_a_swarm_resolves_in_both_spellings() {
    let (hub, bots, _peers) = hub_of("link-swarm").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"links","members":[{"provider":"claude"},{"provider":"codex"}]})).await;
    assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    assert!(crate::bots::api::directory(&hub.hub).await["rooms"].as_array().unwrap().iter().all(|x| x["id"] != room.as_str()), "the directory lists no swarm");
    assert_eq!(crate::bots::api::room_link(&hub.hub, &room).await, Some((true, "links".to_string())));
    for url in [format!("backplane://room/{room}"), format!("backplane://conv/room%3A{room}"), room.clone()] {
        let v = crate::data::link::resolve(&hub.hub, &json!({"url":url})).await.unwrap();
        assert_eq!((v["kind"].as_str(), v["room"].as_str(), v["swarm"].as_bool()), (Some("room"), Some(room.as_str()), Some(true)), "{url}: {v}");
    }
    for url in ["backplane://room/r1700000000-9", "backplane://conv/room%3Ar1700000000-9", "backplane://room/L~r9"] {
        let v = crate::data::link::resolve(&hub.hub, &json!({"url":url})).await.unwrap();
        assert_eq!(v["kind"], "none", "{url}: {v}"); assert_eq!(v["note"], "That room is not on this hub.");
    }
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

#[tokio::test]
async fn swarm_room_page_cache_parity_dynamic_fields_last30_and_cross_hub_isolation() {
    let (hub1, bots1, _peers1) = hub_of("cache-parity-1").await;
    // Create a real project folder inside tempdir so filter_file_links keeps existing relative links and strips missing ones.
    let proj_root = hub1.hub.cfg.home.join("proj_real");
    let existing_rel = "src/board.rs";
    let existing_abs = proj_root.join(existing_rel);
    std::fs::create_dir_all(existing_abs.parent().unwrap()).unwrap();
    std::fs::write(&existing_abs, b"fn main() {}\n").unwrap();
    hub1.hub.commit(&json!({"$":"ProjectCreated","id":"p-real","title":"Real","root":proj_root.to_string_lossy(),"at":now_s()})).await.unwrap();
    let _ = bots1.world().await;
    let img_dir = hub1.hub.cfg.home.join("shots");
    std::fs::create_dir_all(&img_dir).unwrap();
    let img_path = img_dir.join("plot.png");
    std::fs::write(&img_path, b"png").unwrap();
    let img_s = img_path.to_string_lossy().into_owned();

    let (ok, r) = bots1.tool_call("t-boss", "swarm_create", &json!({"project":"p-real","topic":"parity","members":[{"provider":"claude"},{"provider":"codex"}]})).await;
    assert!(ok, "{r}");
    let room1 = r["room"].as_str().unwrap().to_string();
    let a = { let w = bots1.world().await; w.room(&room1).unwrap().threads()[0].clone() };

    // Post 0 has an image, existing relative file link, missing relative file link, and code block.
    let t0 = now_s();
    hub1.hub.commit(&json!({
        "$": "RoomPosted", "room": room1, "id": "p-first", "from": "claude", "thread": a,
        "text": format!("See [{existing_rel}]({existing_rel}) and [nope.rs](nope.rs) and {img_s}\n```sh\necho hi\n```"),
        "tags": [], "reply": "", "mentions": [], "files": [], "guard": false, "held": "paused", "at": t0
    })).await.unwrap();
    // Wait for world to fold the post.
    let _ = bots1.world().await;

    // 1. Cold vs warm byte-for-byte parity on room_page AND board (for_agent=false and true)
    crate::bots::swarm::clear_swarm_post_caches();
    let cold_pg = crate::bots::room_page(&hub1.hub, &room1, t0 + 30).await.unwrap();
    let warm_pg = crate::bots::room_page(&hub1.hub, &room1, t0 + 30).await.unwrap();
    assert_eq!(serde_json::to_string(&cold_pg).unwrap(), serde_json::to_string(&warm_pg).unwrap(), "cold vs warm room_page must be byte-for-byte identical");

    // Verify filter_file_links kept existing file and stripped missing one, and images present on post 0 (<= 30 posts).
    let first_post = cold_pg["swarm"]["posts"].as_array().unwrap().iter().find(|p| p["id"] == "p-first").unwrap();
    let blocks_s = first_post["blocks"].to_string();
    assert!(blocks_s.contains("src/board.rs"), "existing relative link kept: {blocks_s}");
    assert!(first_post["images"].is_array(), "post within last 30 has images");
    assert_eq!(first_post["held"], "paused");
    assert_eq!(first_post["released"], false);
    assert_eq!(first_post["ago"], "just now");

    // 2. Dynamic `ago(now, at)` updates on warm cache when `now` advances
    let later_pg = crate::bots::room_page(&hub1.hub, &room1, t0 + 180).await.unwrap();
    let later_first = later_pg["swarm"]["posts"].as_array().unwrap().iter().find(|p| p["id"] == "p-first").unwrap();
    assert_eq!(later_first["ago"], "3m ago");
    crate::bots::swarm::clear_swarm_post_caches();
    let later_cold = crate::bots::room_page(&hub1.hub, &room1, t0 + 180).await.unwrap();
    assert_eq!(serde_json::to_string(&later_pg).unwrap(), serde_json::to_string(&later_cold).unwrap());

    // 3. Dynamic `held`/`released` updates on warm cache after a resume guard post
    hub1.hub.commit(&json!({
        "$": "RoomPosted", "room": room1, "id": "p-resume", "from": "hub", "thread": "",
        "text": "Resumed by you.", "tags": ["resume"], "reply": "", "mentions": [], "files": [], "guard": true, "held": "", "at": t0 + 185
    })).await.unwrap();
    let _ = bots1.world().await;
    let after_resume_warm = crate::bots::room_page(&hub1.hub, &room1, t0 + 200).await.unwrap();
    let res_first = after_resume_warm["swarm"]["posts"].as_array().unwrap().iter().find(|p| p["id"] == "p-first").unwrap();
    assert_eq!(res_first["held"], "", "held cleared after resume");
    assert_eq!(res_first["released"], true, "released set after resume");
    crate::bots::swarm::clear_swarm_post_caches();
    let after_resume_cold = crate::bots::room_page(&hub1.hub, &room1, t0 + 200).await.unwrap();
    assert_eq!(serde_json::to_string(&after_resume_warm).unwrap(), serde_json::to_string(&after_resume_cold).unwrap());

    // 4. Last-30 rule for `images`: add 31 more posts so `p-first` falls outside the last 30
    let mut batch = Vec::new();
    for i in 0..31 {
        batch.push(json!({
            "$": "RoomPosted", "room": room1, "id": format!("p-pad-{i}"), "from": "claude", "thread": a,
            "text": format!("pad post {i}"), "tags": [], "reply": "", "mentions": [], "files": [], "guard": false, "held": "", "at": t0 + 210 + i as u64
        }));
    }
    hub1.hub.commit_many(&batch).await.unwrap();
    let _ = bots1.world().await;
    let pg31_warm = crate::bots::room_page(&hub1.hub, &room1, t0 + 300).await.unwrap();
    let p_old = pg31_warm["swarm"]["posts"].as_array().unwrap().iter().find(|p| p["id"] == "p-first").unwrap();
    assert!(p_old.get("images").is_none(), "post older than last 30 must not include images in room_page");
    crate::bots::swarm::clear_swarm_post_caches();
    let pg31_cold = crate::bots::room_page(&hub1.hub, &room1, t0 + 300).await.unwrap();
    assert_eq!(serde_json::to_string(&pg31_warm).unwrap(), serde_json::to_string(&pg31_cold).unwrap());

    // 5. Board vs RoomPage cache upgrade & parity
    let board_warm = bots1.board(&room1, "", 200, false).await.unwrap();
    crate::bots::swarm::clear_swarm_post_caches();
    let board_cold = bots1.board(&room1, "", 200, false).await.unwrap();
    assert_eq!(serde_json::to_string(&board_warm).unwrap(), serde_json::to_string(&board_cold).unwrap());
    // Now call room_page immediately after board_cold to exercise Board -> RoomPage cache upgrade path
    let upgraded_pg = crate::bots::room_page(&hub1.hub, &room1, t0 + 300).await.unwrap();
    assert_eq!(serde_json::to_string(&upgraded_pg).unwrap(), serde_json::to_string(&pg31_cold).unwrap());

    // 6. Cross-hub isolation: a second hub with its own store at identical line indices never collides
    let (hub2, bots2, _peers2) = hub_of("cache-parity-2").await;
    let (ok2, r2) = bots2.tool_call("t-boss", "swarm_create", &json!({"topic":"other","members":[{"provider":"claude"},{"provider":"codex"}]})).await;
    assert!(ok2, "{r2}");
    let room2 = r2["room"].as_str().unwrap().to_string();
    let a2 = { let w = bots2.world().await; w.room(&room2).unwrap().threads()[0].clone() };
    hub2.hub.commit(&json!({
        "$": "RoomPosted", "room": room2, "id": "p-hub2", "from": "claude", "thread": a2,
        "text": "Hub 2 unique content `UNIQUE_HUB_2`", "tags": [], "reply": "", "mentions": [], "files": [], "guard": false, "held": "", "at": t0 + 10
    })).await.unwrap();
    let _ = bots2.world().await;
    let pg2 = crate::bots::room_page(&hub2.hub, &room2, t0 + 50).await.unwrap();
    let p2 = pg2["swarm"]["posts"].as_array().unwrap().iter().find(|p| p["id"] == "p-hub2").unwrap();
    assert!(p2["blocks"].to_string().contains("UNIQUE_HUB_2"), "hub2 must not collide with hub1 cache");
}

#[tokio::test]
#[ignore]
async fn bench_swarm_room_page_200_posts() {
    let (hub, bots, _peers) = hub_of("bench-swarm-200").await;
    let (ok, r) = bots.tool_call("t-boss", "swarm_create", &json!({"topic":"bench","members":[{"provider":"claude"},{"provider":"codex"}]})).await;
    assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    let a = { let w = bots.world().await; w.room(&room).unwrap().threads()[0].clone() };
    let t0 = now_s();
    let mut batch = Vec::with_capacity(200);
    for i in 0..200 {
        batch.push(json!({
            "$": "RoomPosted", "room": room, "id": format!("bp-{i}"), "from": "claude", "thread": a,
            "text": format!("### Update {i}\n\nChecked `src/mod_{i}.rs` and [README.md](README.md) with **bold** details:\n```rust\nfn step_{i}(x: usize) -> usize {{ x + {i} }}\n```\n| colA | colB |\n|---|---|\n| {i} | ok |\n"),
            "tags": [], "reply": "", "mentions": [], "files": [], "guard": false, "held": "", "at": t0 + i as u64
        }));
    }
    hub.hub.commit_many(&batch).await.unwrap();
    let _ = bots.world().await;

    // Cold (cleared cache each iteration)
    let cold_iters = 5;
    let mut cold_total = std::time::Duration::ZERO;
    for _ in 0..cold_iters {
        crate::bots::swarm::clear_swarm_post_caches();
        let t = std::time::Instant::now();
        let pg = crate::bots::room_page(&hub.hub, &room, t0 + 500).await.unwrap();
        std::hint::black_box(pg);
        cold_total += t.elapsed();
    }
    let cold_ms = cold_total.as_secs_f64() * 1e3 / cold_iters as f64;

    // Warm (cache populated)
    let warm_iters = 50;
    let t = std::time::Instant::now();
    for k in 0..warm_iters {
        let pg = crate::bots::room_page(&hub.hub, &room, t0 + 500 + k as u64).await.unwrap();
        std::hint::black_box(pg);
    }
    let warm_ms = t.elapsed().as_secs_f64() * 1e3 / warm_iters as f64;
    eprintln!("PERF_SWARM_200: cold={cold_ms:.3}ms -> warm={warm_ms:.3}ms ({:.1}x)", cold_ms / warm_ms.max(0.0001));
}
