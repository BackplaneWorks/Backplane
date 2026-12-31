//! What an agent had been given and not read when its turn ended early (agents/given.rs): the next turn, whichever it is, gives it, whole and once.
use super::*;

/// Writes down each line as it came (`RECORDS` reads the backslashes away).
const NOTES: &str = "#!/bin/sh\nD=$(dirname \"$0\")\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"rec-1\"}'\nwhile IFS= read -r l; do printf '%s\\n' \"$l\" >> \"$D/in.log\"; done\n";
fn key() -> String { given::key(T1) }
/// Lines of a log: a message and who it is from.
fn msg(id: &str, text: &str, from: Option<(&str, &str)>) -> String {
    let role = if from.is_some_and(|f| f.0 == "backplane") { "system" } else { "user" }; let mut s = format!("{}\n", json!({"$":"MessagePosted","thread":T1,"msg":id,"role":role,"text":text,"at":1700000100}));
    if let Some((f, k)) = from { s += &format!("{}\n", json!({"$":"MessageFrom","thread":T1,"msg":id,"from":f,"kind":k,"ref":"","at":1700000100})) } s
}
fn ev(v: Value) -> String { format!("{v}\n") }
fn turn(st: &str) -> String { ev(json!({"$":"TurnChanged","thread":T1,"state":st,"at":1700000100})) }
fn list(ids: &[&str]) -> String { ev(json!({"$":"SettingSet","key":key(),"value":json!(ids.iter().map(|i| json!({"id":i})).collect::<Vec<_>>()).to_string(),"at":1700000100})) }
fn text(l: &Value) -> String { l["message"]["content"].as_array().unwrap().iter().filter_map(|b| b["text"].as_str()).collect() }
async fn on(name: &str, standin: &str, log: &str) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir) {
    let mut sd = dir(&format!("{name}-bin")); script(&sd, "claude", standin); let log = log.to_string();
    let (hub, ag, h, w) = start(name, |w| base_log(w, 2, &log), |_| Cli::standin(&sd)).await; sd.keep(h); sd.keep(w); (hub, ag, sd)
}

#[tokio::test(flavor = "multi_thread")] async fn the_carried_on_turn_has_what_the_cut_one_had_not_read() {
    let pic = dir("gv-pic"); let png = pic.join("a.png"); std::fs::write(&png, b"\x89PNG\r\n\x1a\n").unwrap(); let png = png.to_string_lossy().into_owned();
    let log = msg("m0", "the read one", None) + &turn("running") + &msg("m1", &format!("look at this\n[attachment: {png}]"), None) + &msg("m2", "the tests are green", Some(("t1700000002-9", "thread"))) + &msg("m3", "build ended: exit 0", Some(("backplane", "system"))) + &list(&["m1", "m2", "m3"]);
    let (hub, ag, sd) = on("gv-carry", NOTES, &log).await; let ls = lines_at_least(&sd, 1).await; let t = text(&ls[0]);
    let at = |w: &str| { assert_eq!(t.matches(w).count(), 1, "{w}: {t}"); t.find(w).unwrap() };
    assert!(at(given::HEAD) < at("from the person, with 1 attachment:\nlook at this") && at("look at this") < at("from thread t1700000002-9:\nthe tests are green") && at("the tests are green") < at("from Backplane:\nbuild ended: exit 0") && at("build ended") < at(world::CARRY_TEXT) && !t.contains("the read one"), "{t}");
    assert_eq!(ls[0]["message"]["content"].as_array().unwrap().iter().filter(|b| b["type"] == "image").count(), 1, "the picture itself: {ls:?}");
    // the thread has the hub's few words only; the list stays, and says that it was given again, until the agent is heard
    let ev = log_from(&hub, 0).await; assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().unwrap_or("").contains(given::HEAD)));
    assert_eq!(given::read(&ag.world().await.setting(&key())).iter().map(|o| (o.id.clone(), o.n)).collect::<Vec<_>>(), [("m1".to_string(), 1), ("m2".into(), 1), ("m3".into(), 1)]); ag.shutdown();
}

/// Cut again before the agent did anything: it goes on again, a few times. Without an unread message it does not (`a_turn_that_made_no_progress_...`).
#[tokio::test(flavor = "multi_thread")] async fn a_turn_cut_again_before_its_agent_did_anything_is_given_it_again() {
    for (n, starts) in [(1u64, true), (given::TRIES, false)] {
        let log = msg("m1", "do the thing", None) + &turn("running") + &turn("interrupted") + &msg("c1", &format!("{} x", world::CARRY_TEXT), Some(("x", "carry"))) + &turn("running") + &ev(json!({"$":"SettingSet","key":key(),"value":json!([{"id":"m1","n":n}]).to_string(),"at":1700000100}));
        let (hub, ag, sd) = on(&format!("gv-again{n}"), NOTES, &log).await;
        if starts { assert_eq!(text(&lines_at_least(&sd, 1).await[0]).matches("do the thing").count(), 1) }
        else { tokio::time::sleep(Duration::from_millis(600)).await; assert!(user_lines(&sd).is_empty()); rpc(&hub, "turn.start", json!({"thread":T1,"text":"and now?"})).await; let t = text(&lines_at_least(&sd, 1).await[0]); assert!(t.contains("do the thing") && t.ends_with("and now?"), "{t}") }
        ag.shutdown();
    }
}

/// A turn that does not carry on: the next one has it, whenever that is. And one a hub that knows no such list has answered since is no news.
#[tokio::test(flavor = "multi_thread")] async fn a_turn_not_carried_on_leaves_it_for_the_next_and_an_answered_one_is_dropped() {
    let off = ev(json!({"$":"SettingSet","key":"restart.continue","value":"off","at":1700000099}));
    let cut = off.clone() + &msg("m1", "do the thing", None) + &turn("running") + &list(&["m1"]);
    let since = cut.clone() + &turn("interrupted") + &msg("m2", "are you there?", None) + &turn("running") + &ev(json!({"$":"MessagePosted","thread":T1,"msg":"a1","role":"assistant","text":"yes, done","at":1700000101})) + &turn("completed");
    for (i, (log, had)) in [(cut, 1), (since, 0)].into_iter().enumerate() {
        let (hub, ag, sd) = on(&format!("gv-off{i}"), NOTES, &log).await; tokio::time::sleep(Duration::from_millis(400)).await; assert!(user_lines(&sd).is_empty());
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await; let t = text(&lines_at_least(&sd, 1).await[0]); assert_eq!(t.matches("do the thing").count(), had, "{t}"); ag.shutdown();
    }
}

/// The ends of watched work that a hub before kept under a key of its own: told once more, and the key is cleared.
#[tokio::test(flavor = "multi_thread")] async fn what_the_hub_before_kept_of_watched_work_is_understood() {
    let log = msg("m1", "go", None) + &turn("running") + &msg("t:backplane:l-w1", "the first job ended with exit 0, and its output was fine", Some(("backplane", "system"))) + &ev(json!({"$":"SettingSet","key":format!("work.last.{T1}"),"value":json!([{"id":"t:backplane:l-w1","text":"the first job ended with exit 0, and its output was fine"}]).to_string(),"at":1700000100}));
    let (hub, ag, sd) = on("gv-last", NOTES, &log).await; let t = text(&lines_at_least(&sd, 1).await[0]); assert_eq!(t.matches("the first job ended with exit 0, and its output was fine").count(), 1, "{t}");
    assert_eq!(hub.setting(&format!("work.last.{T1}")).await.unwrap_or_default(), ""); ag.shutdown();
}

/// The person's Stop: what another thread sent and the agent had not read is told with the next turn, once. The person's own unread words are named to them, as before, and not told.
#[tokio::test(flavor = "multi_thread")] async fn after_a_stop_another_threads_unread_message_is_told_with_the_next_turn() {
    let (hub, ag, sd) = on("gv-stop", &super::arrive::holding("2.1.356"), "").await; super::arrive::at_work(&hub, &sd, "zq-two", 2).await; let from = len(&hub).await;
    ag.deliver_as("user", T1, "m-thread", "zq-report", Some(("t1700000002-9".into(), "thread".into(), String::new())), vec![]).await.unwrap(); rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-person"})).await; lines_at_least(&sd, 3).await;
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await; until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ag.world().await.setting(&key()), "", "it waits in the ride"); rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-after"})).await; let ls = lines_at_least(&sd, 4).await; let t = text(&ls[3]);
    assert_eq!((t.matches("zq-report").count(), t.matches("zq-after").count(), t.matches("zq-person").count()), (1, 1, 0), "{t}");
    assert!(log_from(&hub, from).await.iter().any(|e| e["kind"] == "stop" && e["summary"].as_str().unwrap_or("").contains("zq-person"))); ag.shutdown();
}

/// No commit of its own: the list travels in the commit of the message and in one that is made anyway, and is empty once the turn is over.
#[tokio::test(flavor = "multi_thread")] async fn the_list_holds_ids_and_is_empty_after_a_turn() {
    let sd = dir("gv-size-bin"); script(&sd, "codex", CODEX_STANDIN); let (hub, ag, _h, _w) = start("gv-size", |w| codex_log(w), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    for i in 0..3 { let at = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":format!("a long message {}", "x".repeat(4000)),"clientId":format!("k{i}")})).await; until(&hub, at, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; }
    let ls: Vec<Value> = log_from(&hub, from).await.into_iter().filter(|e| e["key"] == key()).collect(); assert_eq!(ls.len(), 6, "{ls:?}"); assert!(ls.iter().all(|e| e.to_string().len() < 200), "{ls:?}"); assert_eq!(ls[5]["value"], ""); ag.shutdown();
}

/// Which background work a restart stopped is said once, as its rows go with the message. A turn cut again before its agent did anything says it again, once in its input.
#[tokio::test(flavor = "multi_thread")] async fn the_stopped_background_work_is_said_again_when_the_turn_is_cut_again() {
    let (hub, ag, sd) = on("gv-bg1", NOTES, &(msg("m1", "measure the rails", None) + &turn("running") + BG_ROW + &list(&["m1"]))).await; let t = text(&lines_at_least(&sd, 1).await[0]);
    assert_eq!((t.matches("Rail widths").count(), t.matches("measure the rails").count()), (1, 1), "{t}"); let log: String = log_from(&hub, 0).await.iter().skip_while(|e| !is(e, "MessagePosted")).map(|e| format!("{e}\n")).collect(); ag.shutdown();
    // A restart keeps the project and its Git history. Keep the first sd alive
    // (it owns the checkout), but give the second stand-in a fresh input log.
    let root = PathBuf::from(&hub.model().await.projects["p1"].root);
    let bin = dir("gv-bg2-bin");
    script(&bin, "claude", NOTES);
    let (hub, ag, _home, _work) = start("gv-bg2", |_| base_log(&root, 2, &log), |_| Cli::standin(&bin)).await;
    let t = text(&lines_at_least(&bin, 1).await[0]);
    assert_eq!((t.matches("Rail widths").count(), t.matches("measure the rails").count(), t.matches(world::CARRY_TEXT).count()), (1, 1, 1), "{t}"); assert_eq!(bg_rows(&log_from(&hub, 0).await).as_deref(), Some("")); ag.shutdown();
}

/// A thread that does not go on after the restart, at rest or cut: nothing starts, a second restart adds nothing, and the person's next message brings what was stopped, once.
#[tokio::test(flavor = "multi_thread")] async fn stopped_background_work_waits_for_the_persons_next_message() {
    let off = ev(json!({"$":"SettingSet","key":"restart.continue","value":"off","at":1700000099})); let all = |ev: Vec<Value>| -> String { ev.iter().map(|e| format!("{e}\n")).collect() };
    for (i, st) in ["completed", "running"].into_iter().enumerate() {
        let (hub, ag, sd) = on(&format!("gv-rest{i}a"), NOTES, &(off.clone() + &msg("m1", "measure the rails", None) + &turn("running") + BG_ROW + &if st == "running" { String::new() } else { turn(st) })).await;
        let log = all(log_from(&hub, 0).await); assert!(user_lines(&sd).is_empty()); ag.shutdown(); let log: String = log.lines().skip_while(|l| !l.contains("\"restart.continue\"")).map(|l| format!("{l}\n")).collect();
        let (hub, ag, sd) = on(&format!("gv-rest{i}b"), NOTES, &log).await; tokio::time::sleep(Duration::from_millis(400)).await; assert!(user_lines(&sd).is_empty(), "{st}: nothing starts by itself");
        assert_eq!(bg_rows(&log_from(&hub, 0).await).as_deref(), Some(""), "{st}"); assert_eq!(given::read(&ag.world().await.setting(&key())).len(), 1, "{st}");
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"good morning"})).await; let t = text(&lines_at_least(&sd, 1).await[0]);
        assert!(t.matches("- shell b1: Rail widths").count() == 1 && t.ends_with("good morning"), "{st}: {t}"); ag.shutdown();
    }
}
/// An archived thread is owed nothing: its rows go, and no note waits.
#[tokio::test(flavor = "multi_thread")] async fn an_archived_threads_background_work_leaves_no_note() {
    let (hub, ag, _sd) = on("gv-arch", NOTES, &(turn("completed") + BG_ROW + &ev(json!({"$":"ThreadArchived","id":T1,"archived":true,"at":1700000101})))).await;
    assert_eq!(bg_rows(&log_from(&hub, 0).await).as_deref(), Some("")); assert_eq!(ag.world().await.setting(&key()), ""); ag.shutdown();
}
