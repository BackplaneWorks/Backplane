//! A Claude session the CLI no longer has ("No conversation found with session ID"): the thread's id is cleared and the same message runs in a fresh session with the
//! recent conversation handed over, said once, one retry at most. Every path that starts a Claude turn ends in `claude_send`; each is driven here.
use super::*;

/// A stand-in claude that has only the sessions named `fresh-*`: any other `--resume` id is "lost" (an error result and the same words on stderr, exit 1).
/// FAKE_MODE=stderr: only stderr and the exit; FAKE_MODE=nofresh: even a start with no resume says it (the loop check). Every start and user line goes to $FAKE_LOG.
pub(super) const LOST_CLAUDE: &str = r#"#!/bin/sh
log=${FAKE_LOG:-/dev/null}; prev=; res=
for a in "$@"; do [ "$prev" = --resume ] && res=$a; prev=$a; done
echo "START resume=$res" >> "$log"
lost=
[ -n "$res" ] && case "$res" in fresh-*) ;; *) lost=1 ;; esac
[ "$FAKE_MODE" = nofresh ] && lost=1
if [ -n "$lost" ]; then
  [ "$FAKE_MODE" != stderr ] && printf '%s\n' '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["No conversation found with session ID: '"$res"'"],"session_id":"x"}'
  echo "No conversation found with session ID: $res" >&2
  exit 1
fi
sid="fresh-$$"
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*)
    printf 'USER %s\n' "$line" >> "$log"
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"'"$sid"'","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}'
    printf '%s\n' '{"type":"assistant","message":{"id":"m'"$$"'","role":"assistant","content":[{"type":"text","text":"ok"}]},"session_id":"'"$sid"'"}'
    printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"'"$sid"'","modelUsage":{"fake":{"contextWindow":200000}}}' ;;
  esac
done
"#;
const GONE: &str = "gone-session";

pub(super) struct Rig { pub(super) hub: Arc<Hub>, pub(super) ag: Arc<Agents>, rec: PathBuf, _tmp: crate::plat::tmp::TempDir }
impl Rig {
    pub(super) fn starts(&self) -> Vec<String> { std::fs::read_to_string(&self.rec).unwrap_or_default().lines().filter(|l| l.starts_with("START")).map(str::to_string).collect() }
    pub(super) fn users(&self) -> Vec<String> { std::fs::read_to_string(&self.rec).unwrap_or_default().lines().filter(|l| l.starts_with("USER ")).map(str::to_string).collect() }
}
/// A thread with a session the CLI does not have and a little conversation before it.
pub(super) async fn rig(name: &str, mode: &str, extra: &str) -> Rig {
    let mut sd = dir(&format!("{name}-bin")); let rec = sd.join("rec");
    script(&sd, "claude", &LOST_CLAUDE.replacen("\n", &format!("\nexport FAKE_MODE={mode} FAKE_LOG={}\n", crate::plat::fs::script_path(&rec)), 1));
    let extra = extra.to_string();
    let (hub, ag, h, w) = start(name, move |w| base_log(w, 1, &format!("{{\"$\":\"SessionSet\",\"id\":\"{T1}\",\"session\":\"{GONE}\",\"at\":1700000050}}\n{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m0\",\"role\":\"user\",\"text\":\"earlier question\",\"at\":1700000051}}\n{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m0a\",\"role\":\"assistant\",\"text\":\"earlier answer\",\"at\":1700000052}}\n{extra}")), |_| Cli::standin(&sd)).await;
    sd.keep(h); sd.keep(w); Rig { hub, ag, rec, _tmp: sd }
}
fn lost_say(ev: &[Value]) -> Vec<&Value> { ev.iter().filter(|e| is(e, "ActivityLogged") && e["kind"] == "session").collect() }
fn failed(ev: &[Value]) -> bool { ev.iter().any(|e| turn_is(e, "failed")) }
/// The one outcome every path must reach: completed, never failed, said once, fresh session recorded, resumed once then started afresh, the conversation handed over.
async fn expect_recovered(r: &Rig, from: usize, text: &str) {
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(!failed(&ev), "the turn must not fail: {ev:?}");
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    assert_eq!(lost_say(&ev).len(), 1, "said once: {ev:?}");
    assert_eq!(lost_say(&ev)[0]["tone"], "info");
    assert!(ev.iter().any(|e| is(e, "SessionSet") && e["session"].as_str().map_or(false, |s| s.starts_with("fresh-"))), "the new session is recorded: {ev:?}");
    assert_eq!(r.starts(), vec![format!("START resume={GONE}"), "START resume=".to_string()], "one resume, one fresh start");
    let u = r.users(); assert_eq!(u.len(), 1, "{u:?}");
    assert!(u[0].contains(text), "the same message runs: {}", u[0]);
    assert!(u[0].contains("earlier question") && u[0].contains("earlier answer"), "the recent conversation goes with it: {}", u[0]);
    assert!(!ev.iter().any(|e| e["$"] == "SettingSet" && e["key"].as_str().map_or(false, |k| k.starts_with("failed."))), "no failed marker");
    assert_eq!(r.ag.world().await.threads.get(T1).unwrap().session.starts_with("fresh-"), true);
}

#[tokio::test(flavor = "multi_thread")] async fn a_persons_turn_with_a_lost_session_runs_afresh_with_the_conversation() {
    let r = rig("ls-person", "result", "").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort hello again"})).await;
    expect_recovered(&r, from, "zqshort hello again").await;
    // the next turn resumes the new session and does not say it again
    let from = len(&r.hub).await; rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort and then"})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")) && lost_say(&ev).is_empty(), "{ev:?}");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_stderr_alone_and_the_exit_are_enough() {
    let r = rig("ls-stderr", "stderr", "").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort hello again"})).await;
    expect_recovered(&r, from, "zqshort hello again").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_bots_chat_turn_is_recovered_too() {
    let r = rig("ls-bot", "result", "").await; let from = len(&r.hub).await;
    assert!(r.ag.deliver(T1, "mb1", "zqshort from a bot", Some(("bot".into(), "b".into(), "b".into())), vec![]).await.is_ok());
    expect_recovered(&r, from, "zqshort from a bot").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_queued_message_is_recovered_too() {
    let r = rig("ls-queue", "result", "").await; let from = len(&r.hub).await;
    assert!(r.ag.start_queued(T1, "zqshort queued words").await.is_ok());
    expect_recovered(&r, from, "zqshort queued words").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_turn_the_restart_cut_continues_in_a_fresh_session() {
    let sd = dir("ls-cont-bin"); let rec = sd.join("rec");
    script(&sd, "claude", &LOST_CLAUDE.replacen("\n", &format!("\nexport FAKE_MODE=result FAKE_LOG={}\n", crate::plat::fs::script_path(&rec)), 1));
    let (hub, ag, _h, _w) = start("ls-cont", |w| base_log(w, 1, &format!("{{\"$\":\"SessionSet\",\"id\":\"{T1}\",\"session\":\"{GONE}\",\"at\":1700000050}}\n{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"build it\",\"at\":1700000100}}\n{{\"$\":\"TurnChanged\",\"thread\":\"{T1}\",\"state\":\"running\",\"at\":1700000100}}\n")), |_| Cli::standin(&sd)).await;
    let ev = until(&hub, 0, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || (turn_is(e, "failed")))).await;
    assert!(!failed(&ev) && ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    assert_eq!(lost_say(&ev).len(), 1, "{ev:?}");
    let starts: Vec<String> = std::fs::read_to_string(&rec).unwrap_or_default().lines().filter(|l| l.starts_with("START")).map(str::to_string).collect();
    assert_eq!(starts, vec![format!("START resume={GONE}"), "START resume=".to_string()]);
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_fresh_session_that_says_it_too_fails_the_turn_and_does_not_loop() {
    let r = rig("ls-loop", "nofresh", "").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort hello"})).await;
    let ev = until(&r.hub, from, 20, |ev| failed(ev) || ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(failed(&ev), "the second refusal is an ordinary failure: {ev:?}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(r.starts().len(), 2, "one retry at most: {:?}", r.starts()); r.ag.shutdown();
}

#[test] fn session_gone_matches_claude_agy_and_codex_without_false_positives() {
    use super::super::{codex_error_session_gone, session_gone};
    for yes in [
        "No conversation found with session ID: 1dc9129b-3d61-464e-9673-8010422a9e76",
        r#"conversation "1dc9129b-3d61-464e-9673-8010422a9e76" not found"#,
        r#"Error: Conversation "1dc9129b-3d61-464e-9673-8010422a9e76" not found"#,
        "conversation 'abc-123' not found",
        "No recorded session found with id 0194-abc",
        "Error: thread/resume: thread/resume failed: no rollout found for thread id 0194b72e-1111-7000-8000-000000000001 (code -32600)",
        "no rollout found for thread 0194b72e",
        "rollout not found for thread",
        "thread/resume failed: thread not found",
        "thread/resume failed: no rollout found",
        r#"thread "0194b72e-1111-7000-8000-000000000001" not found"#,
        "session not found: S0",
        "conversation not found",
        r#"session "S0" not found"#,
    ] {
        assert!(session_gone(yes), "expected session_gone to match: {yes}");
    }
    for no in [
        r#"file "foo.txt" not found"#,
        r#"file "conversation.txt" not found"#,
        "model not found: x/y",
        "command not found: agy",
        "thread/resume: permission denied",
        "thread/resume: model not found: x/y",
        r#"thread/resume: config profile "bp-1" not found"#,
        "rollout config invalid",
        r#"file "thread.txt" not found"#,
        r#"thread "two words" not found"#,
        "404 Not Found",
        r#"conversation "" not found"#,
        r#"conversation "two words" not found"#,
        "not found",
    ] {
        assert!(!session_gone(no), "expected session_gone NOT to match: {no}");
    }
    // Codex top-level `error` events only trigger recovery on Codex rollout/resume-specific errors,
    // never on generic MCP/HTTP warnings like "Session not found" before thread.started.
    for yes in [
        "Error: thread/resume: thread/resume failed: no rollout found for thread id 0194b72e-1111-7000-8000-000000000001 (code -32600)",
        "rollout not found",
        "thread/resume failed: thread not found",
    ] {
        assert!(codex_error_session_gone(yes), "expected codex_error_session_gone to match: {yes}");
    }
    for no in [
        "Session not found",
        "MCP server returned HTTP 404: session not found",
        "conversation not found",
        "Reconnecting... 1/5",
    ] {
        assert!(!codex_error_session_gone(no), "expected codex_error_session_gone NOT to match: {no}");
    }
}

/// Stand-in driver CLI (`codex`) that simulates a stale conversation error (Antigravity's `conversation "<id>" not found`) on resume,
/// or an unrelated `"not found"` error (`FAKE_MODE=other`), or stderr-only exit (`FAKE_MODE=stderr`), or failing even fresh (`FAKE_MODE=nofresh`).
const LOST_DRIVER: &str = r#"#!/bin/sh
log=${FAKE_LOG:-/dev/null}; prev=; res=; prompt=
for a in "$@"; do
  [ "$prev" = resume ] && res=$a
  prev=$a
  prompt=$a
done
if [ "$prompt" = "-" ]; then prompt=$(cat); fi
echo "START resume=$res" >> "$log"
if [ "$FAKE_MODE" = other ]; then
  printf '%s\n' '{"type":"turn.failed","message":"file \"foo.txt\" not found"}'
  exit 1
fi
if [ "$FAKE_MODE" = stderr_fail ]; then
  echo "Error: fatal startup config failure: bad profile" >&2
  exit 1
fi
if [ "$FAKE_MODE" = mcp_error_warn ]; then
  sid=${res:-fresh-$$}
  printf 'USER %s\n' "$(printf '%s' "$prompt" | tr '\n' ' ')" >> "$log"
  printf '%s\n%s\n%s\n%s\n' \
    '{"type":"error","message":"MCP HTTP 404: Session not found"}' \
    '{"type":"thread.started","thread_id":"'"$sid"'"}' \
    '{"type":"item.completed","item":{"id":"m'"$$"'","type":"agent_message","text":"ok"}}' \
    '{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":2}}'
  exit 0
fi
lost=
[ -n "$res" ] && case "$res" in fresh-*) ;; *) lost=1 ;; esac
[ "$FAKE_MODE" = nofresh ] && lost=1
if [ -n "$lost" ]; then
  if [ "$FAKE_MODE" = rollout_stderr ]; then
    echo "Error: thread/resume: thread/resume failed: no rollout found for thread id $res (code -32600)" >&2
    exit 1
  fi
  if [ "$FAKE_MODE" = rollout_error_json ]; then
    printf '%s\n' '{"type":"error","message":"thread/resume failed: no rollout found for thread id '"$res"' (code -32600)"}'
    exit 1
  fi
  if [ "$FAKE_MODE" = rollout_error_then_failed ]; then
    printf '%s\n%s\n' \
      '{"type":"error","message":"thread/resume failed: no rollout found for thread id '"$res"' (code -32600)"}' \
      '{"type":"turn.failed","error":{"message":"failed to resume"}}'
    exit 1
  fi
  [ "$FAKE_MODE" != stderr ] && printf '%s\n' '{"type":"turn.failed","message":"conversation \"'"$res"'\" not found"}'
  echo "conversation \"$res\" not found" >&2
  exit 1
fi
sid="fresh-$$"
printf 'USER %s\n' "$(printf '%s' "$prompt" | tr '\n' ' ')" >> "$log"
printf '%s\n' '{"type":"thread.started","thread_id":"'"$sid"'"}'
printf '%s\n' '{"type":"item.completed","item":{"id":"m'"$$"'","type":"agent_message","text":"ok"}}'
printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":2}}'
"#;
const GONE_UUID: &str = "1dc9129b-3d61-464e-9673-8010422a9e76";

async fn driver_rig(name: &str, mode: &str) -> Rig {
    let mut sd = dir(&format!("{name}-bin")); let rec = sd.join("rec");
    script(&sd, "codex", &LOST_DRIVER.replacen("\n", &format!("\nexport FAKE_MODE={mode} FAKE_LOG={}\n", crate::plat::fs::script_path(&rec)), 1));
    let (hub, ag, h, w) = start(name, |w| {
        base_log(w, 1, &format!("{{\"$\":\"SessionSet\",\"id\":\"{T1}\",\"session\":\"{GONE_UUID}\",\"at\":1700000050}}\n{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m0\",\"role\":\"user\",\"text\":\"earlier question\",\"at\":1700000051}}\n{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m0a\",\"role\":\"assistant\",\"text\":\"earlier answer\",\"at\":1700000052}}\n"))
            .replace("\"provider\":\"claude\"", "\"provider\":\"codex\"")
    }, |_| Cli::standin(&sd)).await;
    sd.keep(h); sd.keep(w); Rig { hub, ag, rec, _tmp: sd }
}

async fn expect_driver_recovered(r: &Rig, from: usize, text: &str) {
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(!failed(&ev), "the turn must not fail: {ev:?}");
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    assert_eq!(lost_say(&ev).len(), 1, "said once: {ev:?}");
    assert_eq!(lost_say(&ev)[0]["tone"], "info");
    assert!(ev.iter().any(|e| is(e, "SessionSet") && e["session"] == ""), "old session cleared: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "SessionSet") && e["session"].as_str().map_or(false, |s| s.starts_with("fresh-"))), "new session recorded: {ev:?}");
    assert_eq!(r.starts(), vec![format!("START resume={GONE_UUID}"), "START resume=".to_string()], "one resume, one fresh start");
    let u = r.users(); assert_eq!(u.len(), 1, "{u:?}");
    assert!(u[0].contains(text), "the same message runs: {}", u[0]);
    assert!(u[0].contains("earlier question") && u[0].contains("earlier answer"), "the recent conversation goes with it: {}", u[0]);
    assert!(!ev.iter().any(|e| e["$"] == "SettingSet" && e["key"].as_str().map_or(false, |k| k.starts_with("failed."))), "no failed marker");
    assert!(r.ag.world().await.threads.get(T1).unwrap().session.starts_with("fresh-"));
}

#[tokio::test(flavor = "multi_thread")] async fn a_driver_turn_with_a_lost_conversation_runs_afresh_with_the_conversation() {
    let r = driver_rig("ls-drv-result", "result").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort hello again"})).await;
    expect_driver_recovered(&r, from, "zqshort hello again").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_driver_turn_with_a_lost_conversation_on_stderr_only_recovers() {
    let r = driver_rig("ls-drv-stderr", "stderr").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort hello again"})).await;
    expect_driver_recovered(&r, from, "zqshort hello again").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_driver_fresh_session_that_says_conversation_not_found_fails_and_does_not_loop() {
    let r = driver_rig("ls-drv-loop", "nofresh").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort hello"})).await;
    let ev = until(&r.hub, from, 20, |ev| failed(ev) || ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(failed(&ev), "the second refusal is an ordinary failure: {ev:?}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(r.starts().len(), 2, "one retry at most: {:?}", r.starts()); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn an_unrelated_not_found_error_fails_without_clearing_the_session() {
    let r = driver_rig("ls-drv-other", "other").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort hello"})).await;
    let ev = until(&r.hub, from, 20, |ev| failed(ev) || ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(failed(&ev), "unrelated not-found fails normally: {ev:?}");
    assert!(lost_say(&ev).is_empty(), "must not trigger session recovery: {ev:?}");
    assert_eq!(r.starts().len(), 1, "no retry: {:?}", r.starts());
    assert_eq!(r.ag.world().await.threads.get(T1).unwrap().session, GONE_UUID, "session kept intact");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn codex_missing_rollout_on_stderr_recovers_in_a_fresh_session() {
    let r = driver_rig("ls-codex-rollout-stderr", "rollout_stderr").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort resume rollout"})).await;
    expect_driver_recovered(&r, from, "zqshort resume rollout").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn codex_missing_rollout_on_error_event_recovers_in_a_fresh_session() {
    let r = driver_rig("ls-codex-rollout-json", "rollout_error_json").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort resume rollout json"})).await;
    expect_driver_recovered(&r, from, "zqshort resume rollout json").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn codex_missing_rollout_error_followed_by_generic_turn_failed_still_recovers() {
    let r = driver_rig("ls-codex-rollout-pair", "rollout_error_then_failed").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort resume rollout pair"})).await;
    expect_driver_recovered(&r, from, "zqshort resume rollout pair").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn codex_exit_failure_includes_stderr_in_the_error_row() {
    let r = driver_rig("ls-codex-stderr-fail", "stderr_fail").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort fail with stderr"})).await;
    let ev = until(&r.hub, from, 20, |ev| failed(ev) || ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(failed(&ev), "must fail: {ev:?}");
    let row = ev.iter().find(|e| is(e, "ActivityLogged") && e["kind"] == "exit" && e["tone"] == "error").expect("exit error row");
    let sum = row["summary"].as_str().unwrap_or("");
    assert!(sum.contains("agent exited with code 1") && sum.contains("fatal startup config failure: bad profile"), "stderr must surface in thread error row: {sum}");
    assert!(lost_say(&ev).is_empty(), "unrelated stderr exit must not trigger session recovery: {ev:?}");
    assert_eq!(r.starts().len(), 1, "no retry: {:?}", r.starts());
    assert_eq!(r.ag.world().await.threads.get(T1).unwrap().session, GONE_UUID, "session kept intact");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn codex_recoverable_mcp_error_event_before_thread_started_keeps_session() {
    let r = driver_rig("ls-codex-mcp-warn", "mcp_error_warn").await; let from = len(&r.hub).await;
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort keep session"})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(!failed(&ev) && ev.iter().any(|e| turn_is(e, "completed")), "must complete: {ev:?}");
    assert!(lost_say(&ev).is_empty(), "recoverable MCP error must not reset session: {ev:?}");
    assert_eq!(r.starts(), vec![format!("START resume={GONE_UUID}")], "single resumed run");
    assert_eq!(r.ag.world().await.threads.get(T1).unwrap().session, GONE_UUID, "session kept intact");
    r.ag.shutdown();
}
