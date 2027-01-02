//! A wake over a restart (wake.rs, `Wakes::owed`): an end that nobody was told of is told by the next start, once; one that carries on is told at its real end only.
use super::*;

const T2: &str = "t1700001001-1"; // subscribes to T1
const ANSWERS: &str = "#!/bin/sh\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"wg-1\"}'\nwhile IFS= read -r l; do echo '{\"type\":\"assistant\",\"session_id\":\"wg-1\",\"message\":{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"all done\"}]}}'; echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"session_id\":\"wg-1\",\"result\":\"all done\",\"usage\":{}}'; done\n";
fn ev(v: Value) -> String { format!("{v}\n") }
fn turn(th: &str, st: &str, at: u64) -> String { ev(json!({"$":"TurnChanged","thread":th,"state":st,"at":at})) }
fn wake(events: &[&str], once: bool, at: u64) -> String { ev(json!({"$":"WakeSet","id":"w-1","by":T2,"kind":"thread","target":T1,"events":events,"once":once,"note":"","at":at})) }
fn seen(event: &str, end_at: u64, end: u8) -> String { ev(json!({"$":"SettingSet","key":format!("wake.seen.w-1.{event}"),"value":format!("{T1}:{end_at}:{end}"),"at":end_at})) }
fn went(th: &str, at: u64) -> String { ev(json!({"$":"MessagePosted","thread":th,"msg":format!("m-{th}"),"role":"user","text":"do the thing","at":at})) + &turn(th, "running", at) + &ev(json!({"$":"MessagePosted","thread":th,"msg":format!("a-{th}"),"role":"assistant","text":"at work","at":at})) }
fn off() -> String { ev(json!({"$":"SettingSet","key":"restart.continue","value":"off","at":1700000099})) }
fn told(l: &[Value]) -> Vec<String> { l.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == T2 && e["text"].as_str().unwrap_or("").starts_with("Wake w-1:")).map(|e| e["text"].as_str().unwrap().to_string()).collect() }
fn open(l: &[Value]) -> bool { !l.iter().any(|e| is(e, "WakeDropped")) }
/// A hub on this log until the wake is told (`n` times) and a while after, and its log.
async fn run(name: &str, log: String, n: usize) -> Vec<Value> {
    let sd = dir(&format!("{name}-bin")); script(&sd, "claude", ANSWERS);
    let (hub, ag, _h, _w) = start(name, |_| log, |_| Cli::standin(&sd)).await;
    if n > 0 { until(&hub, 0, 20, |l| told(l).len() >= n).await; } tokio::time::sleep(Duration::from_millis(1200)).await;
    let l = log_from(&hub, 0).await; ag.shutdown(); l
}

#[tokio::test(flavor = "multi_thread")] async fn an_end_nobody_was_told_of_is_told_by_the_next_start_once() {
    let (w, go) = (wake(&["end"], true, 1700000100), went(T1, 1700000101));
    let every = wake(&["end"], false, 1700000100); let end = turn(T1, "completed", 1700000105);
    let cases = [
        ("cut", off() + &w + &go, 1, "interrupted", false),                                     // killed: this start marks the turn
        ("stopped", off() + &w + &go + &turn(T1, "interrupted", 1700000105), 1, "interrupted", false), // marked by the hub that stopped
        ("missed", w.clone() + &go + &end, 1, "completed", false),                              // the hub ended between the end and its wake
        ("failed", w.clone() + &go + &turn(T1, "failed", 1700000105), 1, "failed", false),
        ("other", wake(&["done"], true, 1700000100) + &off() + &go, 0, "", true),               // not an end it asked for
        ("after", go.clone() + &end + &w, 0, "", true),                                         // asked for since: that end is no news
        ("was-told", every.clone() + &go + &end + &seen("end", 1700000105, 1), 0, "", true),
        ("newer", every.clone() + &go + &end + &turn(T1, "running", 1700000110) + &turn(T1, "completed", 1700000120) + &seen("end", 1700000105, 1), 1, "completed", true), // the one before it was told
    ];
    // (each has a hub and folders of its own: side by side)
    futures_util::future::join_all(cases.map(|(name, log, n, word, stays)| async move {
        let work = dir(&format!("wg-{name}-work")); let l = run(&format!("wg-{name}"), base_log(&work, 2, &log), n).await; let t = told(&l);
        assert_eq!((t.len(), open(&l)), (n, stays), "{name}: {t:?}"); assert!(t.iter().all(|t| t.contains(word)), "{name}: {t:?}");
        // another restart does not say it again
        let again: String = l.iter().map(|e| ev(e.clone())).collect(); let l = run(&format!("wg-{name}2"), again, 0).await; assert_eq!(told(&l).len(), n, "{name}, the start after it");
    })).await;
}

#[tokio::test(flavor = "multi_thread")] async fn a_cut_turn_that_carries_on_wakes_at_its_real_end_only() {
    let work = dir("wg-on-root"); let l = run("wg-on", base_log(&work, 2, &(wake(&["end"], true, 1700000100) + &went(T1, 1700000101))), 1).await; let t = told(&l);
    assert!(l.iter().any(|e| is(e, "TurnChanged") && e["thread"] == T1 && e["state"] == "interrupted"), "it was cut");
    assert_eq!(t.len(), 1, "{t:?}"); assert!(t[0].contains("completed") && t[0].contains("all done"), "{t:?}");
}

/// In line behind the first burst, and told not to go on before its turn came: that is its end.
#[tokio::test(flavor = "multi_thread")] async fn a_turn_that_leaves_the_line_without_going_on_is_told_then() {
    let sd = dir("wg-line-bin"); script(&sd, "claude", ANSWERS);
    let more: Vec<String> = (2..2 + BURST).map(|i| format!("t17000010{i:02}-{i}")).collect();
    let log = more.iter().map(|t| went(t, 1700000101)).collect::<String>() + &wake(&["end"], true, 1700000100) + &went(T1, 1700000150); // T1 is the newest: after the burst
    let (hub, ag, _h, _w) = start("wg-line", |w| base_log(w, 2 + BURST, &log), |_| Cli::standin(&sd)).await;
    hub.commit(&set("restart.continue".into(), "off".into(), now_s())).await.unwrap();
    let gone = |l: &[Value]| l.iter().any(|e| is(e, "SettingSet") && e["key"] == wait_key(T1) && e["value"] == "");
    tokio::time::sleep(Duration::from_millis(800)).await; let l = log_from(&hub, 0).await; assert!(!gone(&l) && told(&l).is_empty(), "in line still: {:?}", told(&l));
    let l = until(&hub, 0, 20, |l| !told(l).is_empty()).await; assert!(gone(&l)); tokio::time::sleep(Duration::from_millis(800)).await;
    let t = told(&log_from(&hub, 0).await); assert_eq!(t.len(), 1, "{t:?}"); assert!(t[0].contains("interrupted"), "{t:?}"); ag.shutdown();
}

// ---- a copy of a log and safe mode are read once per process: the probe runs in a child ----
#[tokio::test(flavor = "multi_thread")] async fn owed_child_probe() {
    if std::env::var("BP_WAKE_OWED_PROBE").is_err() { return }
    assert!(crate::copy::on() || crate::guard::safe());
    let work = dir("wg-quiet-root"); let l = run("wg-quiet", base_log(&work, 2, &(wake(&["end"], true, 1700000100) + &went(T1, 1700000101) + &turn(T1, "completed", 1700000105))), 0).await;
    assert!(told(&l).is_empty() && open(&l), "{:?}", told(&l));
}
#[test] fn a_copy_and_safe_mode_tell_nothing_and_keep_it() {
    for (on, no) in [("BACKPLANE_COPY", "BACKPLANE_SAFE"), ("BACKPLANE_SAFE", "BACKPLANE_COPY")] {
        let o = crate::proc::std_cmd(crate::proc::Kind::Local, std::env::current_exe().unwrap()).args(["agents::tests::wake_gap::owed_child_probe", "--exact", "--nocapture", "--test-threads=1"]).env(on, "1").env_remove(no).env("BP_WAKE_OWED_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
        let s = String::from_utf8_lossy(&o.stdout); assert!(o.status.success() && s.contains("owed_child_probe ... ok"), "{on}: {s}{}", String::from_utf8_lossy(&o.stderr));
    }
}
