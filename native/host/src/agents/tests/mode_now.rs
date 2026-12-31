//! Permissions tightened while a turn of Claude runs: they go into that turn, and the thread says what came of it.
use super::*;
use crate::commands::plan::{NEXT_TURN, NOW, NOW_REFUSED};

/// A stand-in `claude`: its turn runs until it is told "zqend"; what it is sent goes to in.log, its arguments to argv.log. It answers a mode as the file `how` says.
const MODES: &str = r#"#!/bin/sh
D=$(dirname "$0"); printf '%s\n' "$*" >> "$D/argv.log"
printf '%s\n' '{"type":"system","subtype":"init","session_id":"md-1"}'
while read -r l; do
  printf '%s\n' "$l" >> "$D/in.log"; rid=$(printf '%s' "$l" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
  case "$l" in
    *set_permission_mode*) case $(cat "$D/how") in
      ack) printf '%s\n' "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{}}}";;
      no) printf '%s\n' "{\"type\":\"control_response\",\"response\":{\"subtype\":\"error\",\"request_id\":\"$rid\",\"error\":\"unknown\"}}";;
      die) exit 1;;
    esac;;
    *zqend*) printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"md-1"}';;
  esac
done
"#;
/// A newer one, which reports its commands: after its first turn it starts one by itself (a background task ended), and that one runs until it is told "zqend".
const WAKES: &str = r#"#!/bin/sh
D=$(dirname "$0"); printf '%s\n' "$*" >> "$D/argv.log"
life() { printf '%s\n' "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$uid\",\"state\":\"$1\",\"session_id\":\"md-1\"}"; }
result() { printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"md-1"}'; }
printf '%s\n' '{"type":"system","subtype":"init","session_id":"md-1","claude_code_version":"2.1.356"}'
while read -r l; do
  printf '%s\n' "$l" >> "$D/in.log"; rid=$(printf '%s' "$l" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p'); uid=$(printf '%s' "$l" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$l" in
    *set_permission_mode*) printf '%s\n' "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$rid\",\"response\":{}}}";;
    *zqend*) result; life started; result; life completed;;
    *'"type":"user"'*) life started; result; life completed; sleep 1; printf '%s\n' '{"type":"system","subtype":"task_notification","task_id":"bg1","tool_use_id":"build","status":"completed","session_id":"md-1"}';;
  esac
done
"#;
struct Rig { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, _h: crate::plat::tmp::TempDir, _w: crate::plat::tmp::TempDir }
impl Rig {
    async fn new(name: &str, how: &str, runtime: &str) -> Rig { Rig::of(name, how, runtime, MODES).await }
    async fn of(name: &str, how: &str, runtime: &str, bin: &str) -> Rig {
        let sd = dir(&format!("{name}-bin")); script(&sd, "claude", bin); std::fs::write(sd.join("how"), how).unwrap();
        let (hub, ag, _h, _w) = start(name, |w| base_log(w, 1, &format!("{}\n", json!({"$":"ModesSet","id":T1,"runtime":runtime,"interaction":"default","model":"","at":1700000002}))), |_| Cli::standin(&sd)).await;
        crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>)); let r = Rig { hub, ag, sd, _h, _w }; r.turn("zq go", 1).await; r
    }
    async fn turn(&self, text: &str, procs: usize) { assert_eq!(rpc(&self.hub, "turn.start", json!({"thread":T1,"text":text})).await["ok"], true); let end = Instant::now() + Duration::from_secs(30); while self.read("argv.log").len() < procs || !self.read("in.log").iter().any(|l| l.contains(text)) { assert!(Instant::now() < end, "the agent has {text:?}: {:?}", self.read("in.log")); tokio::time::sleep(Duration::from_millis(30)).await } }
    fn read(&self, f: &str) -> Vec<String> { std::fs::read_to_string(self.sd.join(f)).unwrap_or_default().lines().map(str::to_string).collect() }
    fn sent(&self) -> Vec<String> { self.read("in.log").iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["request"]["subtype"] == "set_permission_mode").map(|v| v["request"]["mode"].as_str().unwrap().to_string()).collect() }
    async fn set(&self, runtime: &str) { assert_eq!(rpc(&self.hub, "thread.modes", json!({"thread":T1,"runtime":runtime})).await["ok"], true) }
    async fn said(&self) -> Vec<String> { log_from(&self.hub, 0).await.iter().filter(|e| is(e, "ActivityLogged") && e["kind"] == "mode").map(|e| e["summary"].as_str().unwrap().to_string()).collect() }
    async fn says(&self, want: &[&str]) { let end = Instant::now() + Duration::from_secs(10); while self.said().await.len() < want.len() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(30)).await } tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(self.said().await, want) }
}

#[tokio::test(flavor = "multi_thread")] async fn a_tightened_mode_goes_into_the_running_turn_and_the_thread_says_what_it_does() {
    // started with Full access: it cannot ask. Twice tighter: both go in
    let r = Rig::new("md-full", "ack", "full-access").await; assert!(!r.read("argv.log")[0].contains("--permission-prompt-tool"), "a Full access turn is started as ever");
    r.set("auto-accept-edits").await; r.says(&[NOW_REFUSED]).await; r.set("approval-required").await; r.says(&[NOW_REFUSED, NOW_REFUSED]).await; assert_eq!(r.sent(), ["acceptEdits", "default"]);
    // loosened in the same turn: nothing goes in, the turn stays tight, and the thread says so
    r.set("full-access").await; r.says(&[NOW_REFUSED, NOW_REFUSED, NEXT_TURN]).await; assert_eq!(r.sent().len(), 2, "never looser than the turn is now"); r.set("full-access").await; r.says(&[NOW_REFUSED, NOW_REFUSED, NEXT_TURN]).await;
    // the next turn, with Full access set again, has a process of its own: the tightened one is not used for it
    r.set("full-access").await; assert!(r.ag.world().await.running(T1)); rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqend"})).await; let end = Instant::now() + Duration::from_secs(20); while r.ag.world().await.running(T1) { assert!(Instant::now() < end, "the turn ends"); tokio::time::sleep(Duration::from_millis(50)).await }
    assert_eq!(r.read("argv.log").len(), 1, "a message into the running turn starts no process"); r.turn("zq again", 2).await; assert!(r.read("argv.log")[1].contains("bypassPermissions")); r.ag.shutdown();
    // started in another mode: it asks
    let r = Rig::new("md-auto", "ack", "auto").await; r.set("approval-required").await; r.says(&[NOW]).await; assert_eq!(r.sent(), ["default"]); r.ag.shutdown();
    // loosened in a turn that was never tightened: no word, as ever
    let r = Rig::new("md-loose", "ack", "auto").await; r.set("full-access").await; tokio::time::sleep(Duration::from_millis(500)).await; r.says(&[]).await; assert!(r.sent().is_empty()); r.ag.shutdown();
}

/// A message into a turn that Claude started by itself and that was made tighter: the same process gets it, still tight, whatever is set by then.
#[tokio::test(flavor = "multi_thread")] async fn a_message_into_a_tightened_turn_claude_started_itself_reaches_the_same_process() {
    let r = Rig::of("md-wake", "ack", "full-access", WAKES).await; until(&r.hub, 0, 30, |ev| ev.iter().filter(|e| turn_is(e, "running")).count() > 1).await; assert!(r.ag.world().await.running(T1), "its own turn runs");
    r.set("approval-required").await; r.says(&[NOW_REFUSED]).await; r.set("full-access").await; r.says(&[NOW_REFUSED, NEXT_TURN]).await; assert_eq!(r.sent(), ["default"]);
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqend"})).await; let end = Instant::now() + Duration::from_secs(20); while r.ag.world().await.running(T1) { assert!(Instant::now() < end, "the turn ends"); tokio::time::sleep(Duration::from_millis(50)).await }
    assert_eq!(r.read("argv.log").len(), 1, "the same process: {:?}", r.read("argv.log")); assert!(r.read("in.log").iter().any(|l| l.contains("zqend"))); assert_eq!(r.sent(), ["default"], "still tight");
    r.turn("zq again", 2).await; assert!(r.read("argv.log")[1].contains("bypassPermissions"), "the next turn has the mode set by then"); r.ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_mode_the_agent_does_not_take_applies_from_the_next_turn() {
    for how in ["silent", "no"] { let r = Rig::new("md-not", how, "full-access").await; r.set("approval-required").await; r.says(&[NEXT_TURN]).await; assert_eq!(r.sent(), ["default"], "{how}"); assert!(r.ag.world().await.running(T1), "{how}: the turn goes on"); r.ag.shutdown(); }
    // its process ends on it: the turn is over, and nothing is said of a turn that is no more
    let r = Rig::new("md-gone", "die", "full-access").await; r.set("approval-required").await; let end = Instant::now() + Duration::from_secs(20); while r.ag.world().await.running(T1) { assert!(Instant::now() < end, "the turn is over"); tokio::time::sleep(Duration::from_millis(50)).await }
    tokio::time::sleep(Duration::from_secs(4)).await; assert_eq!(r.said().await, Vec::<String>::new()); r.ag.shutdown();
    // plan mode, and a provider that takes nothing during a turn
    let r = Rig::new("md-plan", "ack", "full-access").await; assert_eq!(rpc(&r.hub, "thread.modes", json!({"thread":T1,"interaction":"plan"})).await["ok"], true); r.says(&[NEXT_TURN]).await; assert!(r.sent().is_empty()); r.ag.shutdown();
    let (hub, ag, _sd) = codex_start("md-codex").await; crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>));
    assert!(!ag.tighten(T1, "approval-required").await, "the caller says it"); ag.shutdown();
}

/// A Stop waits for its own acknowledgement: that of a mode is not taken for it.
#[test] fn the_answer_to_a_mode_is_not_the_answer_to_a_stop() {
    let r = |id: &str| json!({"type":"control_response","response":{"subtype":"success","request_id":id}}); assert!(super::super::interrupt_acked(&r("i-1"))); assert!(!super::super::interrupt_acked(&r("mode-1-2")));
}
