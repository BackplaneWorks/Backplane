//! Existing threads in a swarm (bots/adopt.rs, docs/SWARM.md "Existing threads") on a real hub with the stand-in for its agents: who may join, the brief,
//! the board after it, and the way out. The same with real turns is agents/tests/adopt.rs; across machines, `far_*` below.
use super::*;
use super::swarm::{hub_of, post, rides_to, Peers};
use super::xswarm::{level, pair, swarm as far_swarm, wait_for};
use crate::bots::swarm::ThreadInfo;

/// A thread that is there before any swarm, as the log and the agents know it.
async fn had(hub: &Arc<Hub>, p: &Peers, id: &str, provider: &str, model: &str, title: &str) {
    hub.commit(&json!({"$":"ThreadCreated","id":id,"project":"p1","title":title,"env":"local","branch":"","worktree":"","provider":provider,"model":model,"at":2})).await.unwrap();
    p.old.lock().unwrap().insert(id.into(), ThreadInfo { provider: provider.into(), model: model.into(), title: title.into(), turn: "completed".into(), project: "p1".into(), root: "/w".into(), ..Default::default() });
}
fn change(p: &Peers, id: &str, f: impl FnOnce(&mut ThreadInfo)) { f(p.old.lock().unwrap().get_mut(id).unwrap()) }
/// The briefs a thread was handed for joining a swarm.
fn briefs(p: &Peers, th: &str) -> Vec<String> { p.notes.lock().unwrap().iter().filter(|n| n.0 == th && n.1.contains(":join:")).map(|n| n.2.clone()).collect() }
async fn create(b: &Arc<Bots>, by: &str, topic: &str, members: Value) -> (bool, Value) { b.tool_call(by, "swarm_create", &json!({"topic":topic,"goal":"pick a debounce","seed":"The encoder bounces.","members":members})).await }
async fn control(b: &Arc<Bots>, by: &str, a: Value) -> (bool, Value) { b.tool_call(by, "swarm_control", &a).await }
async fn threads(b: &Arc<Bots>, room: &str) -> Vec<String> { b.world().await.room(room).unwrap().threads() }
fn names(r: &Value) -> Vec<&str> { r["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect() }
fn rooms(hub: &Arc<Hub>) -> usize { log(hub).iter().filter(|e| e["$"] == "RoomSet").count() }
fn err(r: &(bool, Value)) -> String { assert!(!r.0, "should be refused: {}", r.1); r.1["error"].as_str().unwrap_or_default().to_string() }

#[tokio::test] async fn a_swarm_of_existing_and_new_threads_keeps_each_and_wakes_all_alike() {
    let (hub, bots, peers) = hub_of("ad-mix").await;
    had(&hub, &peers, "t-old", "claude", "claude-opus-5-5", "Encoder driver").await; had(&hub, &peers, "t-rev", "codex", "gpt-6.2-sol", "Review").await;
    let (ok, r) = create(&bots, "t-boss", "debounce", json!([{"thread":"t-old"}, {"provider":"claude","model":"claude-opus-5-5"}, {"thread":"t-rev","role":"critic"}])).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    // one new thread; the existing ones are in the room under their own ids, each with a name of its own
    let l = peers.launched.lock().unwrap().clone(); assert_eq!(l.len(), 1, "only the new member is started: {l:?}"); let new = l[0]["_id"].as_str().unwrap().to_string();
    assert_eq!(threads(&bots, &room).await, ["t-old".to_string(), new.clone(), "t-rev".into()]);
    let n = names(&r); assert_eq!((n[0], n[2]), ("opus", "critic")); assert!(n[1] != "opus" && n[1].starts_with("opus"), "the same model twice: two names: {n:?}");
    assert_eq!((&r["members"][0]["adopted"], &r["members"][0]["provider"], &r["members"][2]["provider"], &r["members"][1]["adopted"]), (&json!(true), &json!("claude"), &json!("codex"), &Value::Null));
    // the brief: once each, with the seed and what stays its own; the new member's brief says nothing of that
    for (th, me) in [("t-old", "opus"), ("t-rev", "critic")] {
        let b = briefs(&peers, th); assert_eq!(b.len(), 1, "{th}: {b:?}");
        assert!(b[0].contains("The encoder bounces.") && b[0].contains("your own thread, now also a member") && b[0].contains("room_post") && b[0].contains(&room) && b[0].contains(me), "{}", b[0]);
    }
    assert!(!l[0]["prompt"].as_str().unwrap().contains("your own thread"));
    // nothing of the thread itself changed: no new thread, title, session or settling is written for it
    let own: Vec<Value> = log(&hub).into_iter().filter(|e| (e["id"] == "t-old" || e["thread"] == "t-old") && e["$"] != "RoomPosted").collect();
    assert_eq!(own.iter().map(|e| e["$"].as_str().unwrap()).collect::<Vec<_>>(), ["ThreadCreated"], "{own:?}");
    // the board wakes each member alike, and an existing thread posts under its name
    let (ok, x) = post(&bots, "t-old", json!({"room":room,"text":"I have a 5 ms integrator working.","tags":["idea"]})).await; assert!(ok, "{x}");
    for th in [new.as_str(), "t-rev"] { let g = rides_to(&peers, th); assert!(g.len() == 1 && g[0].contains("opus [idea]") && g[0].contains("5 ms integrator"), "{th}: {g:?}") }
    assert!(rides_to(&peers, "t-old").is_empty(), "not its poster");
    let (ok, x) = post(&bots, &new, json!({"room":room,"text":"@critic does it lag?","tags":["question"]})).await; assert!(ok, "{x}");
    assert_eq!(x["mentioned"], json!(["thread:t-rev"])); assert!(rides_to(&peers, "t-rev").last().unwrap().contains("does it lag?"));
    assert_eq!(rides_to(&peers, "t-old").len(), 1, "an existing thread hears the others");
    // claims are the thread's own locks, as every member's
    let (_, c) = post(&bots, "t-rev", json!({"room":room,"text":"I take the driver.","tags":["claim"],"files":["src/enc.rs"]})).await; assert_eq!(c["claim"]["state"], "held", "{c}");
    assert!(peers.locks.lock().unwrap().values().any(|h| h == "t-rev"));
}

#[tokio::test] async fn a_swarm_may_be_all_existing_threads_and_one_makes_itself_a_swarm() {
    let (hub, bots, peers) = hub_of("ad-all").await;
    for (id, m) in [("t-a", "claude-opus-5-5"), ("t-b", "claude-opus-5-5"), ("t-c", "claude-opus-5-5")] { had(&hub, &peers, id, "claude", m, "").await }
    // the thread that asks is one of them ("self"), and no project is named: it is theirs
    let (ok, r) = create(&bots, "t-a", "three minds", json!([{"thread":"self","role":"lead dev"}, {"thread":"t-b"}, {"thread":"thread:t-c"}])).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    assert!(peers.launched.lock().unwrap().is_empty(), "no thread is started"); assert_eq!(threads(&bots, &room).await, ["t-a", "t-b", "t-c"]);
    let mut n = names(&r); assert_eq!(n.len(), 3); n.sort(); n.dedup(); assert_eq!(n.len(), 3, "each has a name of its own: {r}");
    assert_eq!(bots.world().await.room(&room).unwrap().project, "p1");
    for th in ["t-a", "t-b", "t-c"] { assert_eq!(briefs(&peers, th).len(), 1, "{th}") }
    // the starter is a member: the board wakes nobody with a pause or an end, so it hears them as the starter, once
    let (ok, x) = control(&bots, "t-a", json!({"room":room,"action":"stop"})).await; assert!(ok, "{x}");
    for _ in 0..200 { if peers.got.lock().unwrap().iter().any(|g| g.0 == "t-a") { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await }
    let got: Vec<String> = peers.got.lock().unwrap().iter().filter(|g| g.0 == "t-a").map(|g| g.1.clone()).collect();
    assert!(got.iter().filter(|g| g.contains("was stopped")).count() <= 1, "{got:?}");
}

#[tokio::test] async fn an_existing_thread_joins_a_swarm_under_way_with_the_board_so_far() {
    let (hub, bots, peers) = hub_of("ad-add").await; had(&hub, &peers, "t-old", "claude", "claude-opus-5-5", "Encoder driver").await; had(&hub, &peers, "t-run", "codex", "", "Tests").await;
    let (ok, r) = create(&bots, "t-boss", "debounce", json!([{"provider":"claude","model":"claude-opus-5-5"}, {"provider":"codex"}])).await; assert!(ok, "{r}");
    let (room, one) = (r["room"].as_str().unwrap().to_string(), r["members"][0]["thread"].as_str().unwrap().to_string());
    let (_, p1) = post(&bots, &one, json!({"room":room,"text":"Idea: a 5 ms integrator.","tags":["idea"]})).await;
    let (_, _) = post(&bots, &one, json!({"room":room,"text":"I write it.","tags":["claim"],"files":["src/debounce.rs"]})).await;
    // idle, by `thread`; its model's name is taken, so it gets another
    let (ok, a) = control(&bots, "t-boss", json!({"room":room,"action":"add","thread":"t-old"})).await; assert!(ok, "{a}");
    assert_eq!((a["thread"].clone(), a["adopted"].clone(), a["provider"].clone()), (json!("t-old"), json!(true), json!("claude")));
    let nm = a["name"].as_str().unwrap().to_string(); assert!(nm != "opus" && !nm.is_empty(), "{a}");
    let b = briefs(&peers, "t-old"); assert_eq!(b.len(), 1);
    for w in ["your own thread, now also a member", "The board so far:", "Swarm started", "5 ms integrator", p1["post"].as_str().unwrap(), "holds src/debounce.rs", nm.as_str()] { assert!(b[0].contains(w), "no {w:?} in: {}", b[0]) }
    // running, by `member.thread` with a role, added by the person: the same, and no turn of it is touched here (agents/tests/adopt.rs has the real one)
    peers.turn.lock().unwrap().insert("t-run".into(), "running".into());
    let s = rpc(&hub, "swarm.act", json!({"room":room,"action":"add","member":{"thread":"t-run","role":"tester"}})).await; assert_eq!(s["ok"], true, "{s}");
    assert_eq!(briefs(&peers, "t-run").len(), 1); assert_eq!(threads(&bots, &room).await.len(), 4);
    assert_eq!(peers.launched.lock().unwrap().len(), 2, "nobody new was started");
    assert!(log(&hub).iter().any(|e| e["$"] == "RoomPosted" && e["text"].as_str().is_some_and(|t| t.starts_with("tester joined the swarm with its thread \"Tests\""))), "the board says who came");
    // what was said before is in its brief, never a wake; what comes after wakes it
    assert!(rides_to(&peers, "t-old").iter().all(|x| !x.contains("5 ms integrator")), "{:?}", rides_to(&peers, "t-old"));
    let (ok, _) = post(&bots, &one, json!({"room":room,"text":format!("@{nm} what have you got?")})).await; assert!(ok);
    assert!(rides_to(&peers, "t-old").last().is_some_and(|x| x.contains("what have you got?")));
    // asked again it is a member as it was: no second brief, no second place
    let (ok, again) = control(&bots, "t-boss", json!({"room":room,"action":"add","thread":"t-old","role":"other"})).await; assert!(ok, "{again}");
    assert_eq!((again["already"].clone(), again["name"].clone()), (json!(true), json!(nm))); assert_eq!((briefs(&peers, "t-old").len(), threads(&bots, &room).await.len()), (1, 4));
}

#[tokio::test] async fn a_paused_swarm_takes_an_existing_thread_and_wakes_it_when_it_goes_on() {
    let (hub, bots, peers) = hub_of("ad-paused").await; had(&hub, &peers, "t-old", "claude", "claude-opus-5-5", "Encoder").await;
    let (_, r) = create(&bots, "t-boss", "debounce", json!([{"provider":"claude"}, {"provider":"codex"}])).await; let room = r["room"].as_str().unwrap().to_string();
    assert!(control(&bots, "t-boss", json!({"room":room,"action":"pause"})).await.0);
    let (ok, a) = control(&bots, "t-boss", json!({"room":room,"action":"add","thread":"t-old","role":"driver"})).await; assert!(ok, "{a}");
    assert_eq!(a["name"], "driver"); assert_eq!(briefs(&peers, "t-old").len(), 1); assert!(bots.world().await.room(&room).unwrap().paused(), "still paused");
    assert!(rides_to(&peers, "t-old").is_empty());
    assert_eq!(rpc(&hub, "swarm.post", json!({"room":room,"text":"Go on, with the driver's work."})).await["ok"], true);
    assert!(rides_to(&peers, "t-old").last().is_some_and(|x| x.contains("with the driver's work")));
}

/// The board may wake a thread the moment the room lists it; its brief has to be there first.
#[tokio::test(flavor = "multi_thread")] async fn nothing_of_the_board_reaches_a_joining_thread_before_its_brief() {
    let (hub, bots, peers) = hub_of("ad-first").await; had(&hub, &peers, "t-old", "claude", "claude-opus-5-5", "Encoder").await;
    let (_, r) = create(&bots, "t-boss", "debounce", json!([{"provider":"claude"}, {"provider":"codex"}])).await;
    let (room, one) = (r["room"].as_str().unwrap().to_string(), r["members"][0]["thread"].as_str().unwrap().to_string());
    let gate = Arc::new(tokio::sync::Semaphore::new(0)); *peers.gate.lock().unwrap() = Some(gate.clone());
    let add = { let (b, room) = (bots.clone(), room.clone()); tokio::spawn(async move { control(&b, "t-boss", json!({"room":room,"action":"add","thread":"t-old","role":"driver"})).await }) };
    for _ in 0..400 { if threads(&bots, &room).await.len() == 3 { break } tokio::time::sleep(std::time::Duration::from_millis(5)).await }
    let (ok, x) = post(&bots, &one, json!({"room":room,"text":"@driver hello there"})).await; assert!(ok, "{x}"); bots.swarm_tick(now_s()).await;
    assert!(rides_to(&peers, "t-old").is_empty() && briefs(&peers, "t-old").is_empty(), "the board waits for the brief");
    gate.add_permits(1); let (ok, a) = add.await.unwrap(); assert!(ok, "{a}");
    assert_eq!(briefs(&peers, "t-old").len(), 1);
    let g = rides_to(&peers, "t-old"); assert_eq!(g.iter().filter(|x| x.contains("hello there")).count(), 1, "then what was said meanwhile, once: {g:?}");
}

#[tokio::test] async fn a_removed_thread_is_its_own_again_and_may_come_back() {
    let (hub, bots, peers) = hub_of("ad-out").await; had(&hub, &peers, "t-old", "claude", "claude-opus-5-5", "Encoder").await;
    let (_, r) = create(&bots, "t-boss", "debounce", json!([{"thread":"t-old","role":"driver"}, {"provider":"codex","role":"tests"}, {"provider":"claude","role":"docs"}])).await;
    let (room, tests) = (r["room"].as_str().unwrap().to_string(), r["members"][1]["thread"].as_str().unwrap().to_string());
    post(&bots, "t-old", json!({"room":room,"text":"I take the driver.","tags":["claim"],"files":["src/enc.rs"]})).await;
    assert!(peers.locks.lock().unwrap().values().any(|h| h == "t-old"));
    let from = log(&hub).len();
    let (ok, x) = control(&bots, "t-boss", json!({"room":room,"action":"remove","member":"driver"})).await; assert!(ok, "{x}"); assert_eq!(x["removed"], "t-old");
    // out of the room, its claims let go, told so; the thread itself is not touched
    assert_eq!(threads(&bots, &room).await.len(), 2);
    for _ in 0..100 { if peers.locks.lock().unwrap().values().all(|h| h != "t-old") { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await }
    assert!(peers.locks.lock().unwrap().values().all(|h| h != "t-old"), "its claim is let go");
    assert!(peers.notes.lock().unwrap().iter().any(|n| n.0 == "t-old" && n.2.contains("carry on with your own work")));
    let k: Vec<String> = log(&hub)[from..].iter().map(|e| e["$"].as_str().unwrap().to_string()).collect(); assert!(k.iter().all(|k| !k.starts_with("Thread") && !k.starts_with("Turn")), "{k:?}");
    // it hears and posts nothing there now
    let heard = rides_to(&peers, "t-old").len();
    post(&bots, &tests, json!({"room":room,"text":"@driver are you there? The tests need the old API."})).await; assert_eq!(rides_to(&peers, "t-old").len(), heard);
    assert!(!post(&bots, "t-old", json!({"room":room,"text":"hi"})).await.0, "no member: no post");
    // and may join again: a new brief with the board so far, nothing old as a wake
    let (ok, a) = control(&bots, "t-boss", json!({"room":room,"action":"add","thread":"t-old","role":"driver"})).await; assert!(ok, "{a}"); assert_eq!(a["name"], "driver", "its name was free again");
    let b = briefs(&peers, "t-old"); assert_eq!(b.len(), 2); assert!(b[1].contains("The tests need the old API."), "{}", b[1]);
    bots.swarm_tick(now_s() + 3600).await; assert!(rides_to(&peers, "t-old")[heard..].iter().all(|x| !x.contains("The tests need the old API.")), "{:?}", rides_to(&peers, "t-old"));
    // or join another swarm, once it is out of this one
    control(&bots, "t-boss", json!({"room":room,"action":"remove","thread":"t-old"})).await;
    let (ok, r2) = create(&bots, "t-boss", "other", json!([{"thread":"t-old"}, {"provider":"codex"}])).await; assert!(ok, "{r2}");
}

#[tokio::test] async fn a_thread_that_cannot_join_is_refused_in_words_and_nothing_is_made() {
    let (hub, bots, peers) = hub_of("ad-no").await;
    for id in ["t-old", "t-busy", "t-gone", "t-far", "t-wall"] { had(&hub, &peers, id, "claude", "claude-opus-5-5", &format!("Title of {id}")).await }
    hub.commit_many(&[json!({"$":"ProjectCreated","id":"p2","title":"other","root":"/o","at":3}), json!({"$":"BotSet","id":"b1","name":"Ada","thread":"t-bot","persona":"","space":"","look":1,"at":3})]).await.unwrap();
    change(&peers, "t-gone", |i| i.gone = true); change(&peers, "t-far", |i| i.project = "p2".into()); peers.walled.lock().unwrap().push("t-wall".into());
    let (_, r) = create(&bots, "t-boss", "first", json!([{"thread":"t-busy"}, {"provider":"codex"}])).await; let first = r["room"].as_str().unwrap().to_string();
    let (_, r) = create(&bots, "t-boss", "second", json!([{"provider":"claude"}, {"provider":"codex"}])).await; let second = r["room"].as_str().unwrap().to_string();
    let (set, started) = (rooms(&hub), peers.launched.lock().unwrap().len());
    for (m, why) in [(json!({"thread":"t-none"}), "there is no thread t-none"), (json!({"thread":"t-gone"}), "archived or deleted"), (json!({"thread":"t-far"}), "a thread joins a swarm of its own project"),
        (json!({"thread":"t-wall"}), "not in this project"), (json!({"thread":"t-bot"}), "a bot's thread"), (json!({"thread":"t-busy"}), "already in the swarm \"first\""),
        (json!({"thread":"t-old","provider":"codex"}), "keeps its agent"), (json!({"thread":7}), "a thread's id"), (json!({"thread":"two words"}), "no thread id"), (json!({"thread":"L9~t1"}), "no linked machine")] {
        // (the new member first: it is not started either)
        let e = err(&bots.tool_call("t-boss", "swarm_create", &json!({"topic":"no","project":"p1","members":[{"provider":"codex"}, m]})).await); assert!(e.contains(why), "create {m}: {e}");
        let e = err(&control(&bots, "t-boss", json!({"room":second,"action":"add","member":m})).await); assert!(e.contains(why), "add {m}: {e}");
    }
    let e = err(&create(&bots, "t-boss", "twice", json!([{"thread":"t-old"}, {"thread":"t-old","role":"b"}])).await); assert!(e.contains("listed twice"), "{e}");
    assert!(!control(&bots, "t-old", json!({"room":second,"action":"add","thread":"t-old"})).await.0, "only the starter or the person adds");
    assert_eq!((rooms(&hub), peers.launched.lock().unwrap().len()), (set, started), "no room, no thread, no change to a swarm"); assert!(briefs(&peers, "t-old").is_empty());
    // the swarm it is in ends: the thread is free
    assert!(control(&bots, "t-boss", json!({"room":first,"action":"stop"})).await.0);
    let (ok, a) = control(&bots, "t-boss", json!({"room":second,"action":"add","thread":"t-busy"})).await; assert!(ok, "{a}");
}

#[tokio::test] async fn a_brief_that_cannot_be_handed_over_leaves_no_half_member() {
    let (hub, bots, peers) = hub_of("ad-deaf").await; for id in ["t-old", "t-deaf"] { had(&hub, &peers, id, "claude", "claude-opus-5-5", "").await } peers.deaf.lock().unwrap().push("t-deaf".into());
    let (ok, r) = create(&bots, "t-boss", "one deaf", json!([{"thread":"t-old"}, {"thread":"t-deaf"}])).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string(); assert_eq!((names(&r).len(), r["failed"].as_array().unwrap().len()), (1, 1), "{r}"); assert_eq!(threads(&bots, &room).await, ["t-old"]);
    let e = err(&control(&bots, "t-boss", json!({"room":room,"action":"add","thread":"t-deaf"})).await); assert!(e.contains("did not join") && e.contains("mailbox"), "{e}");
    assert_eq!(threads(&bots, &room).await, ["t-old"]);
}

/// A thread added while a launch of `swarm_create` is still under way has its brief: that launch failing takes out only its own member.
#[tokio::test(flavor = "multi_thread")] async fn a_launch_that_fails_leaves_a_thread_added_meanwhile_in_the_swarm() {
    let (hub, bots, peers) = hub_of("ad-meanwhile").await; for id in ["t-old", "t-two"] { had(&hub, &peers, id, "claude", "claude-opus-5-5", "Encoder").await }
    let gate = Arc::new(tokio::sync::Semaphore::new(0)); peers.broken.lock().unwrap().insert("codex".into(), gate.clone());
    // (the members, the thread added meanwhile, who is left of the members, the swarm's state after)
    for (topic, first, add, left, state) in [("one fails", "claude", Some("t-old"), 1, ""), ("all fail", "codex", Some("t-two"), 0, ""), ("nobody left", "codex", None, 0, "stopped")] {
        let making = { let (b, topic) = (bots.clone(), topic.to_string()); tokio::spawn(async move { create(&b, "t-boss", &topic, json!([{"provider":first}, {"provider":"codex"}])).await }) };
        let mut room = String::new();
        for _ in 0..400 { if let Some(r) = bots.world().await.rooms.values().find(|r| r.name == topic) { room = r.id.clone() } if !room.is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(5)).await }
        let made = threads(&bots, &room).await; assert_eq!(made.len(), 2);
        if let Some(th) = add { let (ok, x) = control(&bots, "t-boss", json!({"room":room,"action":"add","thread":th})).await; assert!(ok, "{x}"); assert_eq!(briefs(&peers, th).len(), 1); }
        assert!(!making.is_finished(), "{topic}: the launch is still under way");
        gate.add_permits(2 - left); let (ok, r) = making.await.unwrap(); assert_eq!(ok, left > 0, "{r}"); assert_eq!(r["failed"].as_array().unwrap().len(), 2 - left, "{r}");
        let mut want = made[..left].to_vec(); want.extend(add.map(str::to_string));
        assert_eq!(threads(&bots, &room).await, want, "{topic}"); assert_eq!(bots.world().await.room(&room).unwrap().state, state, "{topic}");
    }
}

#[tokio::test] async fn a_settled_thread_is_active_again_when_it_joins() {
    let (hub, bots, peers) = hub_of("ad-settled").await; for id in ["t-s1", "t-s2"] { had(&hub, &peers, id, "claude", "claude-opus-5-5", "").await; change(&peers, id, |i| i.settled = true); hub.commit(&json!({"$":"ThreadSettled","id":id,"manual":true,"at":4})).await.unwrap(); }
    let (ok, r) = create(&bots, "t-boss", "debounce", json!([{"thread":"t-s1"}, {"provider":"codex"}])).await; assert!(ok, "{r}");
    let (ok, a) = control(&bots, "t-boss", json!({"room":r["room"],"action":"add","thread":"t-s2"})).await; assert!(ok, "{a}");
    for id in ["t-s1", "t-s2"] { assert_eq!(log(&hub).iter().filter(|e| e["$"] == "ThreadUnsettled" && e["id"] == id).count(), 1, "{id}") }
}

/// One turn event of a thread, and what a turn cost it (100 in, 50 out).
async fn turn(hub: &Arc<Hub>, th: &str, state: &str) { hub.commit(&json!({"$":"TurnChanged","thread":th,"state":state,"at":now_s()})).await.unwrap(); }
async fn usage(hub: &Arc<Hub>, th: &str) { hub.commit(&json!({"$":"TurnUsage","thread":th,"provider":"claude","model":"opus","key":"u","input":100,"cread":0,"cwrite":0,"output":50,"reasoning":0,"cost":0,"at":now_s()})).await.unwrap(); }
/// A room's turns and tokens: as the running hub has them, as the log folded again gives them, and as a hub started from its snapshot after every single
/// line would have them.
async fn totals(hub: &Arc<Hub>, b: &Arc<Bots>, room: &str) -> (u64, u64) {
    let of = |w: &crate::bots::world::World| { let u = crate::bots::xswarm::used_all(w, room); (u.turns, u.tokens) };
    let live = of(&*b.world().await);
    let mut fresh = crate::bots::world::World::default(); fresh.sync(&hub.store).unwrap(); assert_eq!(of(&fresh), live, "from the log");
    let mut saved = crate::bots::world::World::default();
    for n in 1..=hub.store.len() { saved.sync_to(&hub.store, n).unwrap(); saved = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap() }
    assert_eq!(of(&saved), live, "from a snapshot");
    live
}

/// What a thread does on its own after its swarm is over is not that swarm's use; the swarm it joins next counts it.
#[tokio::test] async fn an_ended_swarm_counts_no_later_turn_of_its_members() {
    let (hub, bots, peers) = hub_of("ad-totals").await; had(&hub, &peers, "t-old", "claude", "claude-opus-5-5", "Encoder").await;
    let (_, r) = create(&bots, "t-boss", "first", json!([{"thread":"t-old"}, {"provider":"codex"}])).await; let a = r["room"].as_str().unwrap().to_string();
    turn(&hub, "t-old", "running").await; usage(&hub, "t-old").await; turn(&hub, "t-old", "completed").await;
    assert_eq!(totals(&hub, &bots, &a).await, (1, 150));
    // paused: still its use
    assert!(control(&bots, "t-boss", json!({"room":a,"action":"pause"})).await.0);
    turn(&hub, "t-old", "running").await; usage(&hub, "t-old").await; turn(&hub, "t-old", "completed").await;
    assert_eq!(totals(&hub, &bots, &a).await, (2, 300), "a paused swarm counts as before");
    // stopped while a turn runs: that turn began in the swarm. The next one did not
    turn(&hub, "t-old", "running").await;
    assert!(control(&bots, "t-boss", json!({"room":a,"action":"stop"})).await.0);
    turn(&hub, "t-old", "interrupted").await; usage(&hub, "t-old").await;
    assert_eq!(totals(&hub, &bots, &a).await, (3, 450), "the turn it was stopped in");
    turn(&hub, "t-old", "running").await; usage(&hub, "t-old").await; turn(&hub, "t-old", "completed").await; usage(&hub, "t-old").await;
    assert_eq!(totals(&hub, &bots, &a).await, (3, 450), "a private turn");
    let (ok, r) = create(&bots, "t-boss", "second", json!([{"thread":"t-old"}, {"provider":"codex"}])).await; assert!(ok, "{r}"); let b = r["room"].as_str().unwrap().to_string();
    turn(&hub, "t-old", "running").await; usage(&hub, "t-old").await; turn(&hub, "t-old", "completed").await;
    assert_eq!((totals(&hub, &bots, &a).await, totals(&hub, &bots, &b).await), ((3, 450), (1, 150)), "only the swarm it is in now");
    assert!(threads(&bots, &a).await.contains(&"t-old".to_string()), "who was in it stays");
}

/// The tokens of the turn that posted the synthesis are told after it: the swarm is over by then, and they are its.
#[tokio::test] async fn the_tokens_told_after_the_synthesis_are_the_swarms() {
    let (hub, bots, peers) = hub_of("ad-last").await; had(&hub, &peers, "t-old", "claude", "claude-opus-5-5", "Encoder").await;
    let (_, r) = create(&bots, "t-boss", "first", json!([{"thread":"t-old"}, {"provider":"codex"}])).await; let a = r["room"].as_str().unwrap().to_string();
    turn(&hub, "t-old", "running").await;
    let (ok, x) = post(&bots, "t-old", json!({"room":a,"text":"Synthesis: 4 ms hysteresis.","tags":["synthesis"]})).await; assert!(ok, "{x}");
    assert_eq!(bots.world().await.room(&a).unwrap().state, "done");
    usage(&hub, "t-old").await;
    // its account is used up and the same turn goes on with another one
    hub.commit(&json!({"$":"TurnChanged","thread":"t-old","state":"interrupted","failover":true,"at":now_s()})).await.unwrap();
    turn(&hub, "t-old", "running").await; usage(&hub, "t-old").await;
    // the end of a turn comes before its last tokens
    turn(&hub, "t-old", "completed").await; usage(&hub, "t-old").await;
    assert_eq!(totals(&hub, &bots, &a).await, (1, 450));
    turn(&hub, "t-old", "running").await; usage(&hub, "t-old").await; turn(&hub, "t-old", "completed").await;
    assert_eq!(totals(&hub, &bots, &a).await, (1, 450), "the next turn is its own");
}

/// The machine of a member elsewhere counts for the home, by the same rule.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_member_elsewhere_counts_nothing_for_an_ended_swarm() {
    let p = pair("totals").await; let (room, _, crit) = far_swarm(&p).await;
    turn(&p.hb, &crit, "running").await; usage(&p.hb, &crit).await; turn(&p.hb, &crit, "completed").await;
    for _ in 0..400 { p.b.x_state_push(&room).await; if totals(&p.ha, &p.a, &room).await == (1, 150) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
    assert_eq!(totals(&p.ha, &p.a, &room).await, (1, 150), "told to the home");
    assert!(control(&p.a, "t-boss", json!({"room":room,"action":"stop"})).await.0);
    for _ in 0..400 { if p.b.world().await.room(&room).is_some_and(|r| r.ended()) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
    assert!(p.b.world().await.room(&room).unwrap().ended(), "the copy hears of the end");
    turn(&p.hb, &crit, "running").await; usage(&p.hb, &crit).await; turn(&p.hb, &crit, "completed").await; p.b.x_state_push(&room).await;
    assert_eq!((totals(&p.hb, &p.b, &room).await, totals(&p.ha, &p.a, &room).await), ((1, 150), (1, 150)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_thread_on_another_machine_joins_from_either_side_and_leaves() {
    let p = pair("adopt").await; had(&p.hb, &p.pb, "t-far", "codex", "", "Bench tests").await; had(&p.hb, &p.pb, "t-far2", "claude", "claude-opus-5-5", "Docs").await; had(&p.ha, &p.pa, "t-near", "claude", "claude-opus-5-5", "Driver").await;
    // created with one there and one here
    let (ok, r) = create(&p.a, "t-boss", "debounce", json!([{"thread":"t-near","role":"driver"}, {"thread":"L1~t-far","role":"tester"}])).await; assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string(); assert_eq!((r["members"][1]["thread"].clone(), r["members"][1]["machine"].clone()), (json!("L1~t-far"), json!("Desk")));
    assert!(p.pb.launched.lock().unwrap().is_empty() && p.pa.launched.lock().unwrap().is_empty());
    let b = briefs(&p.pb, "t-far"); assert!(b.len() == 1 && b[0].contains("your own thread") && b[0].contains("tester on Desk"), "{b:?}");
    level(&p, &room).await; assert_eq!(threads(&p.b, &room).await, ["L1~t-near", "t-far"]);
    // posts go both ways
    assert!(post(&p.a, "t-near", json!({"room":room,"text":"@tester the driver is in."})).await.0); wait_for("the thread there to hear", || rides_to(&p.pb, "t-far").iter().any(|x| x.contains("the driver is in"))).await;
    let (ok, x) = post(&p.b, "t-far", json!({"room":room,"text":"@driver it passes."})).await; assert!(ok, "{x}"); wait_for("the thread here to hear", || rides_to(&p.pa, "t-near").iter().any(|x| x.contains("it passes"))).await;
    // a second one there, added on the board there by the person: the home takes it
    let s = rpc(&p.hb, "swarm.act", json!({"room":room,"action":"add","thread":"t-far2","role":"writer"})).await; assert_eq!(s["ok"], true, "{s}");
    level(&p, &room).await; assert_eq!(threads(&p.a, &room).await, ["t-near", "L1~t-far", "L1~t-far2"]);
    let b = briefs(&p.pb, "t-far2"); assert!(b.len() == 1 && b[0].contains("The board so far:") && b[0].contains("it passes"), "{b:?}");
    // asked again: as it was
    let (ok, again) = control(&p.a, "t-boss", json!({"room":room,"action":"add","thread":"t-far2","machine":"Desk"})).await; assert!(ok && again["already"] == true, "{again}"); assert_eq!(briefs(&p.pb, "t-far2").len(), 1);
    // refused there in that machine's words, and nothing is started there instead
    let e = err(&control(&p.a, "t-boss", json!({"room":room,"action":"add","thread":"L1~t-none"})).await); assert!(e.contains("there is no thread t-none"), "{e}");
    let e = err(&create(&p.a, "t-boss", "other", json!([{"thread":"L1~t-far"}, {"provider":"codex"}])).await); assert!(e.contains("already in the swarm"), "{e}");
    // removed from the home: its machine tells it, and it is free
    assert!(control(&p.a, "t-boss", json!({"room":room,"action":"remove","member":"tester"})).await.0); level(&p, &room).await;
    wait_for("the copy to drop it", || { let l = log(&p.hb); l.iter().rev().find(|e| e["$"] == "RoomSet" && e["id"] == room.as_str()).is_some_and(|e| !e["members"].as_str().unwrap().split('\n').any(|m| m == "thread:t-far")) }).await;
    assert!(p.pb.launched.lock().unwrap().is_empty());
    // the machine away: said, not held
    p.down(); let e = err(&control(&p.a, "t-boss", json!({"room":room,"action":"add","thread":"L1~t-far"})).await); assert!(e.contains("L1~t-far on Desk"), "{e}");
}

/// A machine from before existing threads could join refuses in words: no new thread is started there in the thread's place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_an_older_machine_refuses_and_starts_nothing() {
    let p = pair("adopt-old").await; let (room, _, _) = far_swarm(&p).await; had(&p.hb, &p.pb, "t-far", "codex", "", "Tests").await; let n = p.pb.launched.lock().unwrap().len();
    p.wa.older.store(true, std::sync::atomic::Ordering::SeqCst);
    let e = err(&control(&p.a, "t-boss", json!({"room":room,"action":"add","thread":"L1~t-far"})).await); assert!(e.contains("older Backplane") && e.contains("existing threads"), "{e}");
    assert_eq!((p.pb.launched.lock().unwrap().len(), threads(&p.a, &room).await.len()), (n, 2)); assert!(briefs(&p.pb, "t-far").is_empty());
}
