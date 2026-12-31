//! The hub stops and ends its agents, and a thread's own task sees its agent die before the hub is gone: that is no failure of the turn. What ran stays in the log as it
//! was, so the next start finds it cut and carries it on.
use super::*;

const PARENT: &str = "t1700001001-1";
/// An agent with a shell in the background. "wait": its turn goes on until it is ended; anything else: the turn ends and the process stays for the shell.
const AGENT: &str = r#"#!/bin/sh
echo $$ > "$0.pid.tmp" && mv "$0.pid.tmp" "$0.pid"
while IFS= read -r l; do
  case "$l" in *'"type":"user"'*) ;; *) continue ;; esac
  printf '%s\n' '{"type":"system","subtype":"init","session_id":"s-stop"}' \
    '{"type":"system","subtype":"task_started","task_id":"bg1","tool_use_id":"build","task_type":"local_bash","description":"Rail widths","is_backgrounded":true,"session_id":"s-stop"}' \
    '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"measuring"}]},"session_id":"s-stop"}'
  case "$l" in *'please wait'*) ;; *) printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"measuring","session_id":"s-stop","modelUsage":{"m":{"contextWindow":200000}}}' ;; esac
done
"#;

/// The log of a hub that stopped with this turn: `stopped` is set, then the agent dies of the hub's own signal while the thread's task still runs. Only what came after the stop is given apart; the last is the project folder, which stays while it is held.
async fn log_of_a_stop(name: &str, text: &str, extra: &str) -> (Vec<Value>, Vec<Value>, impl Sized) {
    let sd = dir(&format!("{name}-bin")); script(&sd, "claude", AGENT);
    let (hub, ag, _h, work) = start(name, |w| base_log(w, 2, extra), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":text})).await["ok"], true);
    let waits = text == "please wait";
    let ev = until(&hub, from, 30, |ev| bg_rows(ev).is_some_and(|r| r.contains("Rail widths")) && ev.iter().any(|e| if waits { is(e, "MessagePosted") && e["text"] == "measuring" } else { turn_is(e, "completed") })).await;
    assert!(bg_rows(&ev).is_some_and(|r| r.contains("Rail widths")), "{ev:?}");
    let pid: u32 = std::fs::read_to_string(sd.join("claude.pid")).unwrap().trim().parse().unwrap();
    ag.stopped.store(true, std::sync::atomic::Ordering::SeqCst); let at = len(&hub).await;
    proc::end_groups(&[pid as i32], Duration::from_secs(5));
    let end = Instant::now() + Duration::from_secs(20);
    while ag.stats.procs_exited.load(Relaxed) == 0 { assert!(Instant::now() < end, "the thread's task never saw its agent die"); tokio::time::sleep(Duration::from_millis(20)).await }
    tokio::time::sleep(Duration::from_millis(500)).await; // what it would have written is in the log by now
    let after = log_from(&hub, at).await; let all = log_from(&hub, 0).await; ag.shutdown(); (all, after, work)
}
fn over(ev: &[Value]) -> Vec<&Value> { ev.iter().filter(|e| is(e, "TurnChanged") || is(e, "TaskStateSet") || is(e, "WorkSet") || is(e, "MessagePosted") || e["tone"] == "error").collect() }
/// The next start on that log, with an agent that answers.
async fn next_start(name: &str, log: &[Value], done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let sd = dir(&format!("{name}-bin")); perf_standin(&sd, 1); let text: String = log.iter().map(|e| format!("{e}\n")).collect();
    let (hub, ag, _h, _w) = start(name, |_| text, |_| Cli::standin(&sd)).await;
    let ev = until(&hub, log.len(), 60, done).await; ag.shutdown(); ev
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn a_turn_the_stopping_hub_ended_goes_on_at_the_next_start() {
    let task = format!("{}\n{}\n", json!({"$":"TaskDelegated","task":"k1","parent":PARENT,"child":T1,"depth":1,"provider":"claude","model":"","at":1700000050}), json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":1700000051}));
    let (log, after, _work) = log_of_a_stop("stop1", "please wait", &task).await;
    assert!(over(&after).is_empty(), "the stopping hub wrote an end: {after:?}");
    let done = |ev: &[Value]| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == T1) && ev.iter().any(|e| is(e, "TaskStateSet") && e["state"] == "done");
    let ev = next_start("stop1b", &log, done).await; assert!(done(&ev), "{ev:?}");
    assert!(ev.iter().any(|e| turn_is(e, "interrupted") && e["thread"] == T1) && !ev.iter().any(|e| turn_is(e, "failed") || is(e, "TaskStateSet") && e["state"] == "failed"), "{ev:?}");
    let said: Vec<&str> = ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == T1).filter_map(|e| e["text"].as_str()).filter(|t| t.starts_with(world::CARRY_TEXT)).collect();
    assert_eq!(said.len(), 1, "{ev:?}"); assert!(said[0].contains("Rail widths"), "it is told of its background work: {}", said[0]);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn background_work_the_stopping_hub_ended_is_told_at_the_next_start() {
    let (log, after, _work) = log_of_a_stop("stop2", "go", "").await;
    assert!(over(&after).is_empty(), "the stopping hub wrote an end: {after:?}");
    let told = |ev: &[Value]| ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().is_some_and(|t| t.starts_with(world::CARRY_BG) && t.contains("Rail widths")));
    let ev = next_start("stop2b", &log, told).await; assert!(told(&ev), "{ev:?}");
}
