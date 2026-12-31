//! A thread whose agent was ended because the shared memory was full goes on by itself (halt_wait.rs): when, how often, and everything that keeps it from it.
#![cfg(unix)]
use super::*;
use crate::agents::{halt, halt_wait::{EVERY_S, HOLD_S, KEY}};

/// A claude that answers, or ends with signal 9 in its turn while `claude.die` is there, but not before `claude.hold` is gone. Every start is a line in
/// `claude.log`. The hub looks by itself too, every few seconds (`halt_start`), so nothing here may count on a look, or a kill, coming at one moment only.
const MORTAL: &str = r#"#!/bin/sh
echo START >> "$0.log"
while read -r l; do case "$l" in *'"type":"user"'*)
  echo '{"type":"system","subtype":"init","session_id":"mortal-1"}'
  if [ -f "$0.die" ]; then sleep 0.2; while [ -f "$0.hold" ]; do sleep 0.05; done; kill -9 $$; fi
  echo '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"ok"}]},"session_id":"mortal-1"}'
  echo '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"mortal-1","modelUsage":{"fake":{"contextWindow":200000}}}' ;;
esac; done
"#;
const FULL: Option<(f64, u64)> = Some((62.0, 97));
const FREE: Option<(f64, u64)> = Some((1.0, 40));
/// The person switched it on (off is the default).
fn on() -> String { format!("{}\n", json!({"$":"SettingSet","key":KEY,"value":"on","at":1700000001})) }
fn th(i: usize) -> String { if i == 0 { T1.into() } else { format!("t17000010{i:02}-{i}") } }
fn starts(sd: &Path) -> usize { std::fs::read_to_string(sd.join("claude.log")).unwrap_or_default().lines().count() }
fn room(ag: &Agents, r: Option<(f64, u64)>) { *ag.halt_wait.room.lock().unwrap() = r }
async fn waits(ag: &Arc<Agents>, t: &str) -> String { halt::waits_for(&ag.world().await.setting(&halt::wait_key(t))) }
fn resumes(ev: &[Value], t: &str) -> usize { ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == t && e["text"] == halt::RESUME_TEXT).count() }
/// The log lines of a thread that waits: its message, the failed turn, the card and the wait (`halt_wait::begin`).
fn waiting(t: &str, until: u64) -> String {
    [json!({"$":"MessagePosted","thread":t,"msg":format!("m-{t}"),"role":"user","text":"build it","at":1700000100}), json!({"$":"TurnChanged","thread":t,"state":"running","at":1700000100}),
     json!({"$":"SettingSet","key":halt::key(t, "oom1-1"),"value":r#"{"cause":"memory","provider":"claude","why":"full","detail":""}"#,"at":1700000101}),
     json!({"$":"SettingSet","key":halt::wait_key(t),"value":json!({"act":"oom1-1","until":until,"last":format!("m-{t}"),"provider":"claude"}).to_string(),"at":1700000101}),
     json!({"$":"ActivityLogged","thread":t,"act":"oom1-1","tone":"error","kind":"halt","summary":halt::full_say("claude", true),"at":1700000101}), json!({"$":"TurnChanged","thread":t,"state":"failed","at":1700000101})]
        .iter().map(|e| format!("{e}\n")).collect()
}

/// As it comes: the thread says why its agent was ended and how to go on, and no turn starts until someone does, a restart of the hub or not. Resume goes on once:
/// two presses at the same time, and one after the turn is over, are one turn.
#[tokio::test(flavor = "multi_thread")] async fn by_default_nothing_goes_on_by_itself_and_resume_goes_on_once() {
    let sd = dir("hd-bin"); script(&sd, "claude", MORTAL); std::fs::write(sd.join("claude.die"), "").unwrap();
    let (hub, ag, h, _w) = start("hd", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; room(&ag, FULL); let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    let row = ev.iter().find(|e| is(e, "ActivityLogged") && e["kind"] == "halt").expect("a halt row"); let act = row["act"].as_str().unwrap().to_string();
    assert_eq!(row["summary"], "Claude was stopped because the memory all agents share was full. The session is kept: press Resume or send a message to go on.");
    assert_eq!(waits(&ag, T1).await, ""); room(&ag, FREE); for _ in 0..3 { ag.halt_tick().await } assert_eq!(starts(&sd), 1, "room again, and nothing starts");
    ag.shutdown(); drop(ag); std::fs::remove_file(sd.join("claude.die")).unwrap();
    // the hub again, on the log it left
    let home = dir("hd2-home"); std::fs::copy(h.join("events.jsonl"), home.join("events.jsonl")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap(); room(&ag, FREE);
    for _ in 0..3 { ag.halt_tick().await } tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!((starts(&sd), resumes(&log_from(&hub, 0).await, T1)), (1, 0), "nor after a restart");
    let press = || rpc(&hub, "thread.halt", json!({"thread":T1,"act":act,"do":"resume"}));
    let from = len(&hub).await; let (a, b) = tokio::join!(press(), press()); assert!(a["ok"] == true || b["ok"] == true, "{a} {b}");
    until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; press().await;
    tokio::time::sleep(Duration::from_secs(1)).await; let ev = log_from(&hub, from).await;
    assert_eq!((resumes(&ev, T1), ev.iter().filter(|e| turn_is(e, "completed")).count(), starts(&sd)), (1, 1, 2), "three presses, one turn");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_turn_ended_by_full_shared_memory_goes_on_once_there_is_room_and_only_once() {
    let sd = dir("hw-bin"); script(&sd, "claude", MORTAL); std::fs::write(sd.join("claude.die"), "").unwrap();
    let (hub, ag, _h, _w) = start("hw", |w| base_log(w, 1, &on()), |_| Cli::standin(&sd)).await;
    room(&ag, FULL); let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    let row = ev.iter().find(|e| is(e, "ActivityLogged") && e["kind"] == "halt").expect("a halt row"); let say = row["summary"].as_str().unwrap();
    assert!(say.contains("the memory all agents share was full") && say.contains("goes on by itself") && !say.contains('\n'), "one line, why and what next: {say}");
    let act = row["act"].as_str().unwrap().to_string(); assert_eq!(waits(&ag, T1).await, act);
    // no room: nothing starts, whether the memory is held or only the pressure lasts
    for r in [FULL, Some((1.0, 70)), Some((30.0, 40)), None] { room(&ag, r); ag.halt_tick().await; }
    assert_eq!((starts(&sd), waits(&ag, T1).await), (1, act.clone()));
    // room: it goes on, and is killed again once the memory is full again: the card, no second try. `from` is taken before there is room, as the hub's own
    // look may resume it first; the thread waits only from a moment after its turn failed (`Waits::add`), so one look may be too early
    std::fs::write(sd.join("claude.hold"), "").unwrap(); let from = len(&hub).await; room(&ag, FREE);
    let end = Instant::now() + Duration::from_secs(60);
    while resumes(&log_from(&hub, from).await, T1) == 0 && Instant::now() < end { ag.halt_tick().await; tokio::time::sleep(Duration::from_millis(50)).await }
    room(&ag, FULL); std::fs::remove_file(sd.join("claude.hold")).unwrap();
    let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    assert_eq!(resumes(&ev, T1), 1);
    let card: Value = serde_json::from_str(&hub.setting(&halt::key(T1, &act)).await.unwrap()).unwrap(); assert_eq!(card["took"], "auto");
    let row = ev.iter().find(|e| is(e, "ActivityLogged") && e["kind"] == "halt").expect("a second halt row"); assert!(row["summary"].as_str().unwrap().contains("press Resume or send a message"), "{row}");
    assert_eq!(waits(&ag, T1).await, ""); std::fs::remove_file(sd.join("claude.die")).unwrap();
    room(&ag, FREE); for _ in 0..3 { ag.halt_tick().await } assert_eq!(starts(&sd), 2, "one resume in {EVERY_S} s");
    // the card's Resume is the person's, any time
    let from = len(&hub).await; assert_eq!(rpc(&hub, "thread.halt", json!({"thread":T1,"act":row["act"],"do":"resume"})).await["ok"], true);
    until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert_eq!(starts(&sd), 3);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_kill_that_does_not_fit_or_may_not_go_on_leaves_the_card_alone() {
    // a delegated child as it is in life: it was given its task (one that never was is reported failed at the start, and is nobody's child any more)
    let task = json!([{"$":"MessagePosted","thread":T1,"msg":"td1","role":"user","text":"the task","at":1700000050}, {"$":"TaskDelegated","task":"k1","parent":"tp","child":T1,"depth":1,"provider":"claude","model":"","at":1700000050}]);
    let done = |s: u64| json!({"ago": s}); // resumed that long before its own case starts, however long those before it took
    let set_to = |k: &str, v: &str| json!({"$":"SettingSet","key":k,"value":v,"at":1700000050});
    for (name, r, line, why, goes) in [
        ("hn-calm", Some((3.0, 40)), json!({}), "unknown", false), ("hn-noscope", None, json!({}), "unknown", false), // no pressure: some other signal 9
        ("hn-off", FULL, set_to(KEY, "off"), "full", false), ("hn-gone", FULL, set_to(KEY, ""), "full", false), ("hn-cont", FULL, set_to("restart.continue", "off"), "full", false), ("hn-task", FULL, task, "full", false),
        ("hn-soon", FULL, done(EVERY_S - 60), "full", false), ("hn-later", FULL, done(EVERY_S + 1), "full", true)] {
        let line = match line["ago"].as_u64() { Some(s) => set_to(&halt::wait_key(T1), &json!({"done": now_s() - s}).to_string()), None => line };
        let lines: String = line.as_array().cloned().unwrap_or_else(|| vec![line]).iter().map(|l| format!("{l}\n")).collect();
        let sd = dir(&format!("{name}-bin")); script(&sd, "claude", MORTAL); std::fs::write(sd.join("claude.die"), "").unwrap();
        let (hub, ag, _h, _w) = start(name, |w| base_log(w, 1, &(on() + &lines)), |_| Cli::standin(&sd)).await; room(&ag, r); let from = len(&hub).await;
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
        let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
        let row = ev.iter().find(|e| is(e, "ActivityLogged") && e["kind"] == "halt").unwrap_or_else(|| panic!("{name}: a halt row")); let act = row["act"].as_str().unwrap();
        let card: Value = serde_json::from_str(&hub.setting(&halt::key(T1, act)).await.unwrap()).unwrap();
        assert_eq!((card["why"].as_str().unwrap(), waits(&ag, T1).await == act), (why, goes), "{name}: {row}");
        assert_eq!(row["summary"].as_str().unwrap().contains("by itself"), goes, "{name}: {row}");
        room(&ag, FREE); ag.halt_tick().await; if !goes { assert_eq!(starts(&sd), 1, "{name}") }
        if name == "hn-task" { let ev = log_from(&hub, 0).await; let first = ev.iter().find(|e| is(e, "TaskStateSet")).map(|e| e["summary"].as_str().unwrap_or("").to_string()); assert!(!first.is_some_and(|s| s.contains("before the task reached its agent")), "it was a child of a running task until it was killed"); }
        ag.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread")] async fn whatever_the_person_did_in_the_wait_stands_and_a_late_one_stays_stopped() {
    let sd = dir("hp-bin"); script(&sd, "claude", MORTAL); let end = now_s() + HOLD_S;
    let (hub, ag, _h, _w) = start("hp", |w| base_log(w, 8, &(on() + &(0..8).map(|i| waiting(&th(i), if i == 7 { now_s() - 1 } else { end })).collect::<String>())), |_| Cli::standin(&sd)).await;
    assert_eq!(waits(&ag, &th(0)).await, "oom1-1");
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":th(0),"text":"never mind, do this"})).await["ok"], true);
    hub.fail_writes.store(true, Relaxed); assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":th(1)})).await["error"], STOP_NOT_STORED); hub.fail_writes.store(false, Relaxed); assert_eq!(waits(&ag, &th(1)).await, "oom1-1", "a full disk: said, and the next Stop is kept");
    assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":th(1)})).await["ok"], true); assert_eq!(waits(&ag, &th(1)).await, "", "Stop, at once");
    assert_eq!(rpc(&hub, "thread.halt", json!({"thread":th(2),"act":"oom1-1","do":"stop"})).await["ok"], true); assert_eq!(waits(&ag, &th(2)).await, "", "the card's Stop, at once");
    assert_eq!(rpc(&hub, "thread.halt", json!({"thread":th(3),"act":"oom1-1","do":"resume"})).await["ok"], true);
    for e in [json!({"$":"ThreadSettled","id":th(4),"at":now_s()}), json!({"$":"ThreadArchived","id":th(5),"archived":true,"at":now_s()}), json!({"$":"ProviderSet","id":th(6),"provider":"codex","model":"","at":now_s()})] { hub.commit(&e).await.unwrap(); }
    until(&hub, 0, 60, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() >= 2).await;
    room(&ag, FREE); for _ in 0..2 { ag.halt_tick().await }
    let ev = log_from(&hub, 0).await;
    for i in 0..8 { assert_eq!((resumes(&ev, &th(i)), waits(&ag, &th(i)).await.as_str()), (usize::from(i == 3), ""), "thread {i}") } // 3: the person's own press, once
    assert_eq!(starts(&sd), 2, "the person's message and their Resume");
    let card: Value = serde_json::from_str(&hub.setting(&halt::key(&th(1), "oom1-1")).await.unwrap()).unwrap(); assert!(card["took"].is_null(), "after Stop the card still offers Resume");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn one_thread_at_a_time_and_a_restart_in_the_wait_resumes_each_once() {
    let sd = dir("hr-bin"); script(&sd, "claude", MORTAL); let end = now_s() + HOLD_S;
    let (hub, ag, h, _w) = start("hr", |w| base_log(w, 2, &(on() + &waiting(&th(0), end) + &waiting(&th(1), end - 60))), |_| Cli::standin(&sd)).await;
    room(&ag, FREE); for _ in 0..3 { ag.halt_tick().await } room(&ag, FULL); // no room for the hub's own look: the other one's turn comes after a while (GAP_S)
    let ev = until(&hub, 0, 60, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert_eq!((resumes(&ev, &th(0)), resumes(&ev, &th(1))), (0, 1), "the one that waits longest, alone"); assert_eq!(waits(&ag, &th(0)).await, "oom1-1");
    ag.shutdown(); drop(ag);
    // the hub again, on the log it left
    let home = dir("hr2-home"); std::fs::copy(h.join("events.jsonl"), home.join("events.jsonl")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
    room(&ag, FREE); for _ in 0..3 { ag.halt_tick().await }
    let ev = until(&hub, 0, 60, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() >= 2).await;
    assert_eq!((resumes(&ev, &th(0)), resumes(&ev, &th(1)), starts(&sd)), (1, 1, 2), "each once over both hubs");
    ag.shutdown();
}

#[test] fn the_card_says_it_goes_on_and_offers_stop_only_while_it_waits() {
    let card = json!({"cause":"memory","provider":"claude","why":"full","detail":""});
    let labels = |e: &Value| e["buttons"].as_array().unwrap().iter().map(|b| b["label"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let (w, n) = (halt::entry("a1", "x", &card, true), halt::entry("a1", "x", &card, false));
    assert_eq!(labels(&w), ["Resume", "Stop", "Retry last message"]); assert_eq!(w["buttons"][1]["value"], "a1|stop"); assert_eq!(w["facts"][1]["value"], "goes on by itself once there is room");
    assert_eq!(labels(&n), ["Resume", "Retry last message"]); assert_eq!(n["facts"].as_array().unwrap().len(), 1);
    assert_eq!(halt::entry("a1", "x", &serde_json::from_str(&halt::took(&card.to_string(), "auto")).unwrap(), true)["done"], "Resumed by itself");
}

#[tokio::test(flavor = "multi_thread")] async fn halt_start_ignores_leftover_wait_for_unknown_thread() {
    let sd = dir("hu-bin"); script(&sd, "claude", MORTAL); let end = now_s() + HOLD_S;
    let orphan = json!({"$":"SettingSet","key":halt::wait_key("t-orphan-unknown"),"value":json!({"act":"oom1-1","until":end,"last":"m-x","provider":"claude"}).to_string(),"at":1700000101});
    let (_hub, ag, _h, _w) = start("hu", |w| base_log(w, 1, &(on() + &format!("{orphan}\n"))), |_| Cli::standin(&sd)).await;
    room(&ag, FREE);
    ag.halt_tick().await;
    assert_eq!(starts(&sd), 0, "unknown thread wait must not start an agent");
    // The leftover setting must not have been registered in `halt_wait` or rewritten by `halt_tick`.
    assert_eq!(waits(&ag, "t-orphan-unknown").await, "oom1-1");
    ag.shutdown();
}
