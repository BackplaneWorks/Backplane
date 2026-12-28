//! How a message reaches a running Claude turn (agents/arrive.rs): the person's cuts in, an automatic one waits for the running step only and refuses nothing.
use super::*;

/// A `claude` that acts at its input as Claude Code 2.1.356 was measured to. The first line starts a turn that holds the tool calls its text asks for (`zq-one` or `zq-two`).
/// Later lines are queued; one with `zq-go` ends the step: the calls answer and everything queued is read, in order. `zq-die`: the process dies.
/// A Stop ends the turn, and what is still queued then starts a new one, unless it was withdrawn before (a `zq-late` one cannot be: it was just read).
/// `zq-slowend`: the Stop is answered at once, and the stopped turn's result comes later. `zq-stuck`: queued and about to begin when the Stop comes. The withdrawal is refused, the interrupt's answer calls it still queued, and then it is cancelled unread.
pub(super) fn holding(v: &str) -> String { r#"#!/bin/sh
D=$(dirname "$0"); q=; n=0
say() { printf '%s\n' "$1"; }
lc() { say "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$1\",\"state\":\"$2\"}"; }
call() { say "{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"content\":[{\"type\":\"tool_use\",\"id\":\"$1\",\"name\":\"Bash\",\"input\":{\"command\":\"make $1\"}}]}}"; }
done_() { say "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"$1\",\"content\":\"ok\"}]}}"; }
while IFS= read -r l; do
  printf '%s\n' "$l" >> "$D/in.log"
  case "$l" in
    *cancel_async_message*)
      u=$(printf '%s' "$l" | sed -n 's/.*"message_uuid":"\([^"]*\)".*/\1/p'); ok=true; m=",\"message_uuid\":\"$u\""
      [ "$u" = "$late" ] && { ok=false; m=; lc "$u" started; }; [ "$u" = "$stuck" ] && { ok=false; m=; }
      say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"drop-$u\",\"response\":{\"cancelled\":$ok$m}}}"
      k=; for x in $q; do [ "$x" = "$u" ] || k="$k $x"; done; q=$k; [ $ok = true ] && lc "$u" cancelled; continue;;
    *'"interrupt"'*)
      if [ -n "$stuck" ]; then
        say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"response\":{\"still_queued\":[\"$stuck\"]}}}"; sleep 0.05; lc "$stuck" cancelled; stuck=; continue
      fi
      say '{"type":"control_response","response":{"subtype":"success","response":{"still_queued":[]}}}'
      [ -n "$slow_end" ] && sleep 1.5
      say '{"type":"result","subtype":"error_during_execution","is_error":true,"result":""}'; lc "$f" cancelled
      for x in $q; do lc "$x" started; done; q=; continue;;
  esac
  n=$((n + 1))
  u=$(printf '%s' "$l" | sed -n 's/^{"uuid":"\([^"]*\)".*/\1/p')
  case "$l" in *zq-stuck*|*zq-slow*) sleep 0.5;; esac # says so late: a Stop is there first
  lc "$u" queued; case "$l" in *zq-late*|*zq-slow*) late=$u;; esac
  case "$l" in *zq-stuck*) stuck=$u; say '{"type":"system","subtype":"init","session_id":"rec-1","claude_code_version":"VERSION"}'; continue;; esac
  if [ $n = 1 ]; then
    say '{"type":"system","subtype":"init","session_id":"rec-1","claude_code_version":"VERSION"}'; lc "$u" started; f=$u
    case "$l" in *zq-slowend*) slow_end=1;; esac
    case "$l" in *zq-one*) call a;; *zq-two*) call a; call b;; esac
    continue
  fi
  q="$q $u"
  case "$l" in
    *zq-die*) exit 3;;
    *zq-go*) done_ a; done_ b; for x in $q; do lc "$x" started; done; q=;;
  esac
done
"#.replace("VERSION", v) }
fn line(ls: &[Value], w: &str) -> (String, String) {
    let l: Vec<_> = ls.iter().filter(|l| l["message"]["content"].to_string().contains(w)).collect(); assert_eq!(l.len(), 1, "{w} reached the turn once: {ls:?}");
    (l[0]["priority"].as_str().unwrap_or("").to_string(), l[0]["message"]["content"].as_array().unwrap().iter().filter_map(|b| b["text"].as_str()).collect())
}
async fn mail(ag: &Arc<Agents>, on: bool) { for _ in 0..200 { if ag.mail_waits(T1) == on { return } tokio::time::sleep(Duration::from_millis(50)).await } panic!("mail_waits never became {on}") }
/// the turn runs and the hub has seen its init and its `n` calls (the act rows of the calls are in the log)
pub(super) async fn at_work(hub: &Arc<Hub>, sd: &Path, text: &str, n: usize) {
    let from = len(hub).await; rpc(hub, "turn.start", json!({"thread":T1,"text":text})).await; lines_at_least(sd, 1).await;
    let ev = until(hub, from, 20, |ev| ev.iter().filter(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.contains("make "))).count() >= n).await;
    assert!(ev.iter().filter(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.contains("make "))).count() >= n, "{ev:?}");
}
async fn every_automatic_kind(ag: &Arc<Agents>) {
    let (ok, r) = ag.tool_send(T2, &json!({"threadId":T1,"text":"zq-thread"})).await; assert!(ok, "{r}");
    ag.deliver_as("user", T1, "m-bot", "zq-bot", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await.unwrap();
    ag.deliver_as("system", T1, "m-sys", "zq-system", None, vec![]).await.unwrap();
    ag.ride_defer(T1, "room-1", "zq-room").await.unwrap();
    ag.wake_ride(T1, "wake-1", "zq-wake").await.unwrap();
}
const KINDS: [&str; 5] = ["zq-thread", "zq-bot", "zq-system", "zq-room", "zq-wake"];

#[tokio::test(flavor = "multi_thread")] async fn an_automatic_message_waits_for_the_running_step_and_the_persons_cuts_in() {
    let sd = dir("arr-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arr", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-two", 2).await; assert!(!ag.mail_waits(T1));
    every_automatic_kind(&ag).await; mail(&ag, true).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-person"})).await;
    let ls = lines_at_least(&sd, 7).await; assert_eq!(ls.len(), 7, "each once: {ls:?}");
    for k in KINDS { let (p, t) = line(&ls, k); assert_eq!(p, "next", "{k}"); assert!(!t.contains("<message_arrived>"), "{k}: it refuses nothing, so it says nothing of it") }
    let at = |w: &str| ls.iter().position(|l| l["message"]["content"].to_string().contains(w)).unwrap();
    assert!(KINDS.windows(2).all(|w| at(w[0]) < at(w[1])), "in the order they came");
    let (p, t) = line(&ls, "zq-person"); assert_eq!(p, "now"); assert!(t.contains(crate::agents::arrive::CALLS) && t.contains(unanswered::NOTE), "a call waited behind the running one: {t}");
    let ev = log_from(&hub, 0).await; assert!(!ev.iter().any(|e| e["$"] == "MessagePosted" && e["text"].as_str().is_some_and(|t| t.contains("<message_arrived>"))), "the note is the agent's, not the thread's");
    ag.deliver_as("user", T1, "m-go", "zq-go", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await.unwrap();
    mail(&ag, false).await; ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn no_note_when_no_call_waited() {
    let sd = dir("arr1-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arr1", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-one", 1).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-person"})).await;
    let (p, t) = line(&lines_at_least(&sd, 2).await, "zq-person"); assert_eq!(p, "now"); assert!(!t.contains("<message_arrived>"), "the one running call ends by itself: {t}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_claude_not_measured_to_take_next_gets_every_message_now_as_before() {
    let sd = dir("arr0-bin"); script(&sd, "claude", &holding("2.1.355"));
    let (hub, ag, _h, _w) = start("arr0", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-two", 2).await; every_automatic_kind(&ag).await;
    let ls = lines_at_least(&sd, 6).await; for k in KINDS { let (p, t) = line(&ls, k); assert_eq!(p, "now", "{k}"); assert!(t.contains(crate::agents::arrive::CALLS), "{k} refuses the waiting call and says so") }
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_wait_on_a_thread_ends_when_a_message_comes_for_the_one_waiting() {
    let sd = dir("arrw-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arrw", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-one", 1).await;
    rpc(&hub, "turn.start", json!({"thread":T2,"text":"zq-one"})).await; assert!(ag.world().await.running(T2));
    let (a, t0) = (ag.clone(), Instant::now()); let wait = tokio::spawn(async move { a.tool_wait(T1, &json!({"threadId":T2,"timeoutMs":120000})).await });
    tokio::time::sleep(Duration::from_millis(600)).await; assert!(!wait.is_finished(), "nothing came: it waits");
    ag.wake_ride(T1, "wake-1", "zq-wake").await.unwrap();
    let (ok, r) = wait.await.unwrap(); assert!(ok && r["done"] == false && r["note"] == crate::agents::arrive::WAIT_ENDED, "{r}"); assert!(t0.elapsed() < Duration::from_secs(60));
    ag.deliver_as("user", T1, "m-go", "zq-go", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await.unwrap(); mail(&ag, false).await;
    let (ok, r) = ag.tool_wait(T1, &json!({"threadId":T2,"timeoutMs":1000})).await; assert!(ok && r["note"].is_null(), "read: the next wait is a whole one: {r}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn messages_a_dying_process_had_not_read_go_with_the_next_turn_once() {
    let sd = dir("arrd-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arrd", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-one", 1).await; let from = len(&hub).await;
    ag.wake_ride(T1, "wake-1", "zq-wake").await.unwrap();
    ag.deliver_as("user", T1, "m-die", "zq-die", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await.unwrap();
    until(&hub, from, 20, |ev| ev.iter().any(|e| e["$"] == "SettingSet" && e["key"] == format!("ride.{T1}"))).await;
    for _ in 0..100 { if !ag.world().await.running(T1) { break } tokio::time::sleep(Duration::from_millis(50)).await }
    std::fs::remove_file(sd.join("in.log")).unwrap();
    script(&sd, "claude", RECORDS); // the next process only records
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-person"})).await;
    let (_, t) = line(&lines_at_least(&sd, 1).await, "zq-person");
    for w in ["zq-wake", "zq-die"] { assert_eq!(t.matches(w).count(), 1, "{w}: {t}") } assert!(t.find("zq-wake") < t.find("zq-die"), "in order: {t}");
    assert_eq!(ag.world().await.setting(&format!("ride.{T1}")), "", "handed over"); ag.shutdown();
}

/// Stop with messages waiting: the thread stays stopped. The person's own is named, for them to send again; an automatic one waits for the next turn, which has it once.
#[tokio::test(flavor = "multi_thread")] async fn a_stop_keeps_the_automatic_messages_for_the_next_turn_and_names_only_the_persons() {
    let sd = dir("arrs-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arrs", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-two", 2).await; let from = len(&hub).await;
    ag.wake_ride(T1, "wake-1", "zq-wake").await.unwrap(); ag.wake_ride(T1, "wake-2", "zq-late").await.unwrap();
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-person"})).await; lines_at_least(&sd, 4).await; mail(&ag, true).await;
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await; let k = format!("ride.{T1}");
    let all = || std::fs::read_to_string(sd.join("in.log")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>();
    for _ in 0..100 { if all().len() >= 8 { break } tokio::time::sleep(Duration::from_millis(50)).await } let ls = all(); let kinds: Vec<&str> = ls[4..].iter().map(|l| l["request"]["subtype"].as_str().unwrap_or("")).collect();
    assert_eq!(kinds, ["cancel_async_message", "cancel_async_message", "cancel_async_message", "interrupt"], "withdrawn before the turn is interrupted, or the CLI would run them by itself");
    for _ in 0..100 { if !ag.world().await.setting(&k).contains("zq-late") { break } tokio::time::sleep(Duration::from_millis(50)).await }
    tokio::time::sleep(Duration::from_millis(1200)).await; let ride = ag.world().await.setting(&k).to_string();
    assert!(ride.contains("zq-wake") && !ride.contains("zq-late") && !ride.contains("zq-person"), "what it had just read does not come twice: {ride}"); assert!(!codex::ride_wakes(&ride), "it starts nothing");
    let ev = log_from(&hub, from).await; let turns: Vec<_> = ev.iter().filter(|e| is(e, "TurnChanged") && e["thread"] == T1).map(|e| e["state"].as_str().unwrap_or("")).collect();
    assert_eq!(turns.last(), Some(&"interrupted"), "stays stopped: {turns:?}"); assert!(!ag.world().await.running(T1) && !ag.mail_waits(T1));
    let say: Vec<_> = ev.iter().filter(|e| e["kind"] == "stop").map(|e| e["summary"].as_str().unwrap_or("")).collect();
    assert!(say.len() == 1 && say[0].contains("zq-person") && !say[0].contains("zq-wake") && !say[0].contains("zq-late"), "{say:?}");
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-after"})).await;
    let ls = lines_at_least(&sd, 5).await; assert_eq!(ls.len(), 5, "{ls:?}"); let t = ls[4]["message"]["content"].to_string();
    assert_eq!((t.matches("zq-wake").count(), t.matches("zq-after").count(), t.matches("zq-person").count(), t.matches("zq-late").count()), (1, 1, 0, 0), "{t}");
    assert_eq!(ag.world().await.setting(&k), "", "handed over"); ag.shutdown();
}
/// The same when Stop comes before the turn has begun: while the hub still takes the pre-turn checkpoint, and once the process has the message but has not read it.
#[tokio::test(flavor = "multi_thread")] async fn a_stop_before_the_turn_began_keeps_its_automatic_messages_too() {
    let sd = dir("arrb-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arrb", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await; let k = format!("ride.{T1}");
    let stopped = |n: usize| { let (hub, ag, k) = (hub.clone(), ag.clone(), k.clone()); async move {
        assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true);
        let ids = |r: &str| serde_json::from_str::<Value>(r).ok().and_then(|v| v.as_array().map(Vec::len)).unwrap_or(0);
        for _ in 0..100 { if ids(&ag.world().await.setting(&k)) == n { break } tokio::time::sleep(Duration::from_millis(50)).await }
        let ride = ag.world().await.setting(&k).to_string(); assert!(ids(&ride) == n && !codex::ride_wakes(&ride) && !ag.world().await.running(T1), "{ride}"); } };
    let held = ag.ends_of(T1); held.n.fetch_add(1, Relaxed);
    let a = ag.clone(); tokio::spawn(async move { a.deliver_as("user", T1, "m-bot", "zq-bot", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await });
    until(&hub, 0, 10, |ev| ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "checkpoint")).await; stopped(1).await;
    held.n.fetch_sub(1, Relaxed); held.done.notify_waiters(); tokio::time::sleep(Duration::from_millis(600)).await; assert!(user_lines(&sd).is_empty(), "no agent was started");
    ag.wake_ride(T1, "wake-1", "zq-wake zq-stuck").await.unwrap(); let ls = lines_at_least(&sd, 1).await; assert!(ls[0].to_string().contains("zq-bot"), "with what waited: {ls:?}");
    let from = len(&hub).await; stopped(1).await; tokio::time::sleep(Duration::from_millis(1500)).await;
    let ev = log_from(&hub, from).await; let turns: Vec<_> = ev.iter().filter(|e| is(e, "TurnChanged") && e["thread"] == T1).map(|e| e["state"].as_str().unwrap_or("")).collect();
    assert_eq!(turns, ["interrupted"], "the init of the stopped turn, read after the Stop, starts no turn: {ev:?}");
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-person zq-stuck"})).await; let ls = lines_at_least(&sd, 2).await; let t = ls[1]["message"]["content"].to_string();
    for w in ["zq-bot", "zq-wake", "zq-person"] { assert_eq!(t.matches(w).count(), 1, "{w}: {t}") }
    stopped(1).await; let ev = log_from(&hub, from).await; let say: Vec<_> = ev.iter().filter(|e| e["kind"] == "stop").map(|e| e["summary"].as_str().unwrap_or("")).collect();
    assert!(say.len() == 1 && say[0].contains("zq-person") && !say[0].contains("zq-bot"), "the person's own is named, the mail that went with it waits again: {say:?}");
    ag.shutdown();
}
/// The CLI says `started` and `init` for a turn the hub has just stopped (it read the message before the Stop): the thread stays stopped, and nothing says it was woken.
#[tokio::test(flavor = "multi_thread")] async fn a_stop_read_before_the_turns_own_start_leaves_the_thread_stopped() {
    let sd = dir("arrl-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arrl", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq-slow"})).await; lines_at_least(&sd, 1).await; let from = len(&hub).await;
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await; tokio::time::sleep(Duration::from_millis(1500)).await;
    let ev = log_from(&hub, from).await; let turns: Vec<_> = ev.iter().filter(|e| is(e, "TurnChanged") && e["thread"] == T1).map(|e| e["state"].as_str().unwrap_or("")).collect();
    assert_eq!(turns, ["interrupted"], "{ev:?}"); assert!(!ev.iter().any(|e| e["kind"] == "wake"), "{ev:?}"); ag.shutdown();
}
/// Stop withdraws what waits before it interrupts: only the interrupt's own answer keeps a process that may hang from being ended.
#[test] fn the_answer_to_a_withdrawal_is_not_the_answer_to_stop() {
    let answer = |id: &str| json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":{}}});
    let sent: Value = serde_json::from_str(&rules::withdraw_line("u1")).unwrap(); assert!(!interrupt_acked(&answer(sent["request_id"].as_str().unwrap())));
    let sent: Value = serde_json::from_str(&rules::interrupt_line("int-1-1")).unwrap(); assert!(interrupt_acked(&answer(sent["request_id"].as_str().unwrap()))); assert!(interrupt_acked(&json!({"type":"result"})));
}
/// The mark goes with the process: a turn on another provider would else have every wait of its end at once, for a message that waits for nothing.
#[tokio::test(flavor = "multi_thread")] async fn no_message_waits_behind_a_process_that_was_retired() {
    let sd = dir("arrr-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arrr", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-one", 1).await; ag.wake_ride(T1, "wake-1", "zq-wake").await.unwrap(); mail(&ag, true).await;
    ag.retire_process(T1).await.unwrap(); assert!(!ag.mail_waits(T1));
    assert!(ag.world().await.setting(&format!("ride.{T1}")).contains("zq-wake"), "it goes with the next turn"); ag.shutdown();
}
/// After Stop the calls it ended are not open: nobody tells the agent to run them again. Neither the next message nor the one after it, which finds the first unread.
#[tokio::test(flavor = "multi_thread")] async fn a_message_right_after_stop_does_not_ask_for_the_stopped_calls_again() {
    let sd = dir("arrn-bin"); script(&sd, "claude", &holding("2.1.356"));
    let (hub, ag, _h, _w) = start("arrn", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    at_work(&hub, &sd, "zq-two zq-slowend", 2).await; let from = len(&hub).await;
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await; tokio::time::sleep(Duration::from_millis(400)).await; // answered, and its result is still to come
    for t in ["zq-person", "zq-again"] { rpc(&hub, "turn.start", json!({"thread":T1,"text":t})).await; }
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "result"), "sent before the stopped turn's result was read");
    let ls = lines_at_least(&sd, 3).await; for w in ["zq-person", "zq-again"] { let (p, t) = line(&ls, w); assert_eq!(p, "now"); assert!(!t.contains("<message_arrived>"), "{w}: {t}") }
    ag.shutdown();
}
