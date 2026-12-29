//! A Codex that starts and says nothing (agents/hungstart.rs): a stand-in that hangs, one that is slow, one that dies.
use super::*;

/// Each word of `plan` is what one start does; the last word holds for all later ones. What each was given goes to `in.<n>`.
const CODEX: &str = r#"#!/bin/sh
case "$1" in --version) echo 'codex-cli 0.179.0'; exit 0;; esac
D=$(dirname "$0"); n=1; while ! mkdir "$D/run.$n" 2>/dev/null; do n=$((n + 1)); done
echo $$ > "$D/pid.$n"; cat > "$D/in.$n"
i=0; for w in $(cat "$D/plan"); do i=$((i + 1)); x=$w; [ $i -ge $n ] && break; done
begun() { echo '{"type":"thread.started","thread_id":"cs-1"}'; }
case $x in
  hang) sleep 600 ;;
  dies) exit 3 ;;
  slow) end=$(($(date +%s) + 7)); while [ $(date +%s) -lt $end ]; do :; done; begun ;;
  quiet) begun; sleep 7 ;;
  ok) begun ;;
esac
echo '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"done"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":5}}'
"#;
struct Rig { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, _d: [crate::plat::tmp::TempDir; 2] }
async fn rig(plan: &str) -> Rig {
    let sd = dir("hung-bin"); script(&sd, "codex", CODEX); std::fs::write(sd.join("plan"), plan).unwrap();
    let (hub, ag, h, w) = start("hung", |w| codex_log(w), |_| Cli::standin(&sd)).await; ag.hung_start_ms.store(3000, Relaxed);
    Rig { hub, ag, sd, _d: [h, w] }
}
impl Rig {
    fn input(&self, n: usize) -> String { std::fs::read_to_string(self.sd.join(format!("in.{n}"))).unwrap_or_default() }
    fn starts(&self) -> usize { (1..9).take_while(|n| self.sd.join(format!("run.{n}")).exists()).count() }
    /// One turn, till it is over.
    async fn turn(&self, text: &str) -> Vec<Value> {
        let from = len(&self.hub).await; assert_eq!(rpc(&self.hub, "turn.start", json!({"thread":T1,"text":text})).await["ok"], true);
        until(&self.hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await
    }
}
fn rows(ev: &[Value]) -> Vec<(String, String)> { ev.iter().filter(|e| e["kind"] == "hung-start").map(|e| (e["tone"].as_str().unwrap().into(), e["summary"].as_str().unwrap().into())).collect() }

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")] async fn a_start_that_hangs_is_made_once_more_with_the_same_message() {
    let r = rig("hang ok").await; let ev = r.turn("only once please").await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}"); assert_eq!(r.starts(), 2);
    assert_eq!(r.input(1), r.input(2), "the same message"); assert!(r.input(2).contains("only once please"));
    assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user").count(), 1, "in the thread once");
    assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "assistant").count(), 1);
    assert!(!ev.iter().any(|e| e["tone"] == "error" || turn_is(e, "failed")), "{ev:?}");
    let rows = rows(&ev); assert_eq!(rows.len(), 1); assert!(rows[0].0 == "info" && rows[0].1.contains("started again with the same message"), "{rows:?}");
    let old = std::fs::read_to_string(r.sd.join("pid.1")).unwrap().trim().parse().unwrap(); assert!(!crate::plat::proc::alive(old), "the one that hung is gone");
    r.ag.shutdown();
}
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")] async fn one_that_hangs_again_ends_the_turn_and_says_so() {
    let r = rig("hang hang hang ok").await; let ev = r.turn("first words").await;
    assert!(ev.iter().any(|e| turn_is(e, "failed")), "{ev:?}"); assert_eq!(r.starts(), 2, "once more, not for ever");
    let rows = rows(&ev); assert_eq!(rows.len(), 2); assert!(rows[1].0 == "error" && rows[1].1.contains("started twice"), "{rows:?}");
    // the next message has its own second start, and what no agent read goes with it once
    let ev = r.turn("second words").await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}"); assert_eq!(r.starts(), 4);
    assert_eq!((r.input(4).matches("first words").count(), r.input(4).matches("second words").count()), (1, 1), "{}", r.input(4)); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_slow_start_at_work_and_one_that_spoke_are_left_alone() {
    for plan in ["slow", "quiet"] { let r = rig(plan).await; let ev = r.turn("take your time").await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{plan}: {ev:?}"); assert_eq!((r.starts(), rows(&ev).len()), (1, 0), "{plan}"); r.ag.shutdown(); }
}
#[tokio::test(flavor = "multi_thread")] async fn one_that_dies_fails_as_before_and_a_stopped_one_is_not_started_again() {
    let r = rig("dies").await; let ev = r.turn("x").await; assert!(ev.iter().any(|e| turn_is(e, "failed"))); assert_eq!((r.starts(), rows(&ev).len()), (1, 0)); r.ag.shutdown();
    let r = rig("hang").await; let from = len(&r.hub).await; rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"x"})).await;
    let end = Instant::now() + Duration::from_secs(20); while r.starts() == 0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }
    rpc(&r.hub, "turn.interrupt", json!({"thread":T1})).await; tokio::time::sleep(Duration::from_secs(6)).await;
    let ev = log_from(&r.hub, from).await; assert!(ev.iter().any(|e| turn_is(e, "interrupted"))); assert_eq!((r.starts(), rows(&ev).len()), (1, 0)); r.ag.shutdown();
}
