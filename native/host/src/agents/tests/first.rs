//! Words logged with what they are for (agents/first.rs): a hub that ends before they are said says them at its next start, once.
use super::*;
use crate::agents::first::{key, Words};

const ASK: &str = "zqshort route the board";
fn owed_log(work: &Path, extra: &[Value]) -> String { base_log(work, 1, &([Words::opening(ASK).ev(T1, "m1", 1700000002)].iter().chain(extra).map(|e| format!("{e}\n")).collect::<String>())) }
fn posts(ev: &[Value]) -> usize { ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"].as_str().unwrap_or("").contains(ASK)).count() }
fn open(ev: &[Value]) -> bool { ev.iter().rev().find(|e| is(e, "SettingSet") && e["key"] == key(T1, "m1").as_str()).is_some_and(|e| e["value"] != "") }
/// One run of a hub on `log`: the log when the words are owed no longer, a while later.
async fn run(name: &str, log: impl FnOnce(&Path) -> String) -> Vec<Value> {
    let sd = dir(&format!("{name}-bin")); perf_standin(&sd, 1); let (hub, ag, _h, _w) = start(name, log, |_| Cli::standin(&sd)).await; let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
    until(&hub, 0, 60, |ev| !open(ev)).await; tokio::time::sleep(Duration::from_millis(700)).await; let ev = log_from(&hub, 0).await; ag.shutdown(); ev
}
fn lines(ev: &[Value]) -> String { ev.iter().map(|e| format!("{e}\n")).collect() }

#[tokio::test(flavor = "multi_thread")] async fn a_threads_first_words_cut_off_are_said_once_at_the_next_start() {
    let one = run("fw-a", |w| owed_log(w, &[])).await; assert_eq!(posts(&one), 1, "{one:?}"); assert!(!open(&one)); assert!(one.iter().any(|e| turn_is(e, "running")), "its agent works on them");
    let two = run("fw-b", |_| lines(&one)).await; assert_eq!(posts(&two), 1, "a second start says nothing more");
}
#[tokio::test(flavor = "multi_thread")] async fn first_words_nobody_wants_any_more_are_not_said() {
    for (name, what) in [("fw-del", json!({"$":"ThreadDeleted","id":T1,"at":1700000003})), ("fw-set", json!({"$":"ThreadSettled","id":T1,"manual":true,"at":1700000003})),
        ("fw-typed", json!({"$":"MessagePosted","thread":T1,"msg":"m9","role":"user","text":"typed again","at":1700000003})), ("fw-gone", json!({"$":"ProjectRemoved","id":"p1","at":1700000003}))] {
        let ev = run(name, |w| owed_log(w, &[what])).await; assert_eq!(posts(&ev), 0, "{name}: {ev:?}"); assert!(!open(&ev), "{name}");
    }
    // going on by itself after a restart is off: they wait in the thread for the person
    let ev = run("fw-off", |w| owed_log(w, &[json!({"$":"SettingSet","key":"restart.continue","value":"off","at":1700000003})])).await; assert_eq!(posts(&ev), 0); assert!(ev.iter().any(|e| is(e, "TurnQueued") && e["msg"] == "m1" && e["text"] == ASK));
}
/// A brief to a thread that was there before (a swarm it joined): what came after it takes it back, what was so before does not.
#[tokio::test(flavor = "multi_thread")] async fn a_brief_is_not_said_once_the_thread_or_the_room_went_on_without_it() {
    let id = "room:r7:join:j1"; let at = 1700000002;
    let room = |members: &str, state: &str| json!({"$":"RoomSet","id":"r7","name":"Swarm","members":members,"kind":"swarm","project":"p1","goal":"g","by":"","state":state,"reason":"","budget":{},"at":at});
    let me = format!("thread:{T1}"); let settled = json!({"$":"ThreadSettled","id":T1,"manual":true,"at":at}); let gone = || json!({"$":"RoomDeleted","id":"r7","at":at});
    let brief = || [json!({"$":"MessagePosted","thread":T1,"msg":"m0","role":"user","text":"before","at":at}), room(&me, "active"), Words { ride: true, ..Words::new(ASK) }.ev(T1, id, at)];
    for (name, before, after, said) in [("fb-plain", vec![], vec![], 1), ("fb-invited", vec![settled.clone()], vec![], 1), ("fb-again", vec![gone()], vec![room(&format!("{me}\nthread:t2"), "active")], 1), ("fb-settled", vec![], vec![settled.clone()], 0),
        ("fb-archived", vec![], vec![json!({"$":"ThreadArchived","id":T1,"archived":true,"at":at}), json!({"$":"ThreadArchived","id":T1,"archived":false,"at":at})], 0), ("fb-left", vec![], vec![room("thread:t2", "active")], 0),
        ("fb-over", vec![], vec![room(&me, "stopped")], 0), ("fb-room", vec![], vec![gone()], 0)] {
        let sd = dir(&format!("{name}-bin")); perf_standin(&sd, 1);
        let (hub, ag, _h, _w) = start(name, |w| base_log(w, 1, &lines(&before.into_iter().chain(brief()).chain(after).collect::<Vec<_>>())), |_| Cli::standin(&sd)).await; let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
        let k = key(T1, id); let ev = until(&hub, 0, 60, |ev| ev.iter().rev().find(|e| is(e, "SettingSet") && e["key"] == k.as_str()).is_some_and(|e| e["value"] == "")).await; assert!(!ev.is_empty());
        tokio::time::sleep(Duration::from_millis(700)).await; let ev = log_from(&hub, 0).await; ag.shutdown();
        assert_eq!(usize::from(ev.iter().any(|e| (is(e, "MessagePosted") || is(e, "TurnQueued") || is(e, "SettingSet") && e["key"].as_str().unwrap_or("").starts_with("ride.")) && e.to_string().contains(ASK))), said, "{name}: {ev:?}");
    }
}
/// Words that are said leave no empty entry in what the two folds keep.
#[test] fn words_that_are_said_leave_the_folds() {
    let (mut a, mut b) = (crate::agents::world::World::default(), crate::bots::world::World::default());
    for i in 0..50 { for k in [key(T1, &format!("m{i}")), key("mail", &format!("m{i}")), key("launch", &format!("t{i}"))] { for v in ["owed", ""] {
        let l = json!({"$":"SettingSet","key":k,"value":v,"at":5}).to_string(); a.apply(&l); b.apply_line(&l);
        if v == "owed" && k.starts_with("words.launch.") { assert_eq!(b.setting(&k, ""), "owed") }
    } } }
    assert_eq!((a.st.keys_with_prefix("words.").len(), b.settings.keys_with_prefix("words.").len()), (0, 0));
}
/// Every press that makes a thread for words logs them with it, in one commit, and the message's own commit ends that.
#[tokio::test(flavor = "multi_thread")] async fn what_makes_a_thread_owes_its_words_from_the_same_commit() {
    let sd = dir("fw-press-bin"); perf_standin(&sd, 1); let (hub, ag, _h, _w) = start("fw-press", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>)); let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let check = |ev: Vec<Value>, what: &str| { let at = |f: &dyn Fn(&Value) -> bool| ev.iter().position(|e| f(e)).unwrap_or_else(|| panic!("{what}: {ev:?}"));
        let th = ev[at(&|e| is(e, "ThreadCreated"))]["id"].as_str().unwrap().to_string(); let word = |e: &Value, on: bool| is(e, "SettingSet") && e["key"].as_str().unwrap_or("").starts_with(&format!("words.{th}.")) && (e["value"] != "") == on;
        let (made, owes, said, done) = (at(&|e| is(e, "ThreadCreated")), at(&|e| word(e, true)), at(&|e| is(e, "MessagePosted") && e["thread"] == th.as_str() && e["role"] == "user"), at(&|e| word(e, false)));
        assert!(made < owes && owes < said, "{what}: {made} {owes} {said} {done}"); assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == th.as_str() && e["role"] == "user").count(), 1, "{what}: once"); };
    let from = len(&hub).await; assert!(ag.tool_launch(T1, &json!({"prompt":ASK})).await.0); check(log_from(&hub, from).await, "launch");
    let from = len(&hub).await; assert!(ag.tool_delegate(T1, &json!({"prompt":ASK})).await.0); check(log_from(&hub, from).await, "delegate");
    let from = len(&hub).await; let r = rpc(&hub, "bots.give", json!({"thread":T1,"text":"%fixture go on"})).await; assert_eq!(r["ok"], true, "{r}"); check(until(&hub, from, 60, |ev| ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"].as_str().unwrap_or("").starts_with("Given to a new thread"))).await, "give");
    let from = len(&hub).await; let (ok, r) = ag.tool_launch(T1, &json!({"prompt":""})).await; assert!(!ok, "{r}");
    // (the threads made above may still write)
    let ev = log_from(&hub, from).await; assert!(!ev.iter().any(|e| is(e, "ThreadCreated") || is(e, "SettingSet") && e["key"].as_str().unwrap_or("").starts_with("words.") && e["value"] != ""), "a refused one owes nothing: {ev:?}");
    ag.shutdown();
}
