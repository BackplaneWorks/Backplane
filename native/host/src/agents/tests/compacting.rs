//! Claude compacts its conversation: `system/status` says "compacting" as it begins and null as it ends, however it ended; a try refused inside it says nothing more, and a Stop ends it
//! with `compact_result: "failed"` (all measured with Claude Code 2.1.356, `/compact` and by itself in mid turn). The thread's Working row says so for that time and no longer.
use super::*;

/// Each word of PLAN is a step: `c` a compaction begins, `n` it ends, `b` its boundary, `q` a call to the model begins, `w` waits for the file `go`, `ok` the result, `die` the process ends.
const CLAUDE: &str = r#"#!/bin/sh
say() { printf '%s\n' "$1"; }
while IFS= read -r line; do case "$line" in *'"type":"user"'*)
  say '{"type":"system","subtype":"init","session_id":"s1","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}'
  for x in PLAN; do case $x in
    q) say '{"type":"system","subtype":"status","status":"requesting","session_id":"s1"}' ;;
    c) say '{"type":"system","subtype":"status","status":"compacting","compact_output_chars":0,"session_id":"s1"}' ;;
    n) say '{"type":"system","subtype":"status","status":null,"compact_result":"success","session_id":"s1"}' ;;
    b) say '{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":985006,"post_tokens":2613},"session_id":"s1"}' ;;
    w) while [ ! -e "$0.go" ]; do sleep 0.05; done; rm -f "$0.go" ;;
    ok) say '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s1"}' ;;
    die) exit 3 ;;
  esac; done ;;
esac; done
"#;

struct Rig { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, from: usize, _d: [crate::plat::tmp::TempDir; 2] }
async fn rig(plan: &str, text: &str) -> Rig {
    let sd = dir("compacting-bin"); script(&sd, "claude", &CLAUDE.replace("PLAN", plan));
    let (hub, ag, h, w) = start("compacting", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":text})).await["ok"], true);
    Rig { hub, ag, sd, from, _d: [h, w] }
}
impl Rig {
    fn go(&self) { std::fs::write(self.sd.join("claude.go"), "").unwrap() }
    /// The word comes, or goes, and each change is a new revision for the views.
    async fn says(&self, on: bool, why: &str) { let end = Instant::now() + Duration::from_secs(30); while self.hub.is_compacting(T1) != on && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await }
        assert_eq!(self.hub.is_compacting(T1), on, "{why}"); }
    async fn turn(&self, state: &str) { let ev = until(&self.hub, self.from, 30, |ev| ev.iter().any(|e| turn_is(e, state))).await; assert!(ev.iter().any(|e| turn_is(e, state)), "{state}: {ev:?}"); }
}

#[tokio::test(flavor = "multi_thread")] async fn a_compaction_is_said_from_its_begin_to_its_end_by_itself_and_by_hand() {
    for text in ["go", "/compact"] {
        let r = rig("q w c w n b w ok", text).await;
        tokio::time::sleep(Duration::from_millis(300)).await; r.says(false, "an ordinary call to the model").await;
        let rev = r.hub.revision().await; r.go(); r.says(true, "begun").await; assert!(r.hub.revision().await > rev, "the views are woken");
        // no line comes for its whole time (a try refused inside it says none): it stays said
        tokio::time::sleep(Duration::from_millis(500)).await; r.says(true, "still at it").await;
        let rev = r.hub.revision().await; r.go(); r.says(false, "ended, the turn goes on").await; assert!(r.hub.revision().await > rev);
        r.go(); r.turn("completed").await;
        assert!(!log_from(&r.hub, r.from).await.iter().any(|e| e.to_string().to_lowercase().contains("compacting")), "nothing is stored"); r.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_stop_or_a_process_that_dies_leaves_no_compaction_said() {
    let r = rig("c w ok", "go").await; r.says(true, "begun").await;
    rpc(&r.hub, "turn.interrupt", json!({"thread":T1})).await; r.turn("interrupted").await; r.says(false, "stopped").await; r.ag.shutdown();
    let r = rig("c w die", "go").await; r.says(true, "begun").await;
    r.go(); r.turn("failed").await; r.says(false, "its process is gone").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_turn_that_ends_with_no_end_of_its_compaction_told_ends_it() {
    let r = rig("c w ok", "go").await; r.says(true, "begun").await; r.go(); r.turn("completed").await; r.says(false, "the turn is over").await; r.ag.shutdown();
}
