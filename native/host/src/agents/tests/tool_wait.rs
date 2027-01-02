//! An automatic message for a running Codex turn waits for the tool call that runs (agents/toolwait.rs).
use super::*;

/// A turn whose words name "tool" reports a call, and its end once `$D/go` is there; one with "lost" ends its turn without the call's end. A call that is killed says so in `tools.log`.
const TOOL: &str = r#"#!/bin/bash
[ "$1" = --version ] && { echo "codex-cli 0.0.0"; exit 0; }
D=$(cd "$(dirname "$0")" && pwd); t=$(cat | tr '\n' ' '); case " $* " in *" --ephemeral "*) exit 0;; esac
printf '%s\n' "$t" >> "$D/prompts.log"; echo '{"type":"thread.started","thread_id":"cs-1"}'
trap 'echo killed >> "$D/tools.log"; exit 143' TERM
case "$t" in *first*tool*)
  winpid() {
    case "$(uname -s 2>/dev/null || :)" in
      CYGWIN*|MINGW*|MSYS*) cat "/proc/$1/winpid" || { echo "winpid read failed for $1" >&2; exit 99; };;
      *) echo "$1";;
    esac
  }
  echo '{"type":"item.completed","item":{"id":"i0","type":"reasoning","text":"on it"}}' # heard: else the first message counts as unread and is told again (given.rs)
  echo '{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"build"}}'; echo begin >> "$D/tools.log"
  sleep 20 & cpid=$!; winpid $$ > "$D/tool.pid" || exit 99; winpid "$cpid" > "$D/child.pid" || exit 99; : > "$D/at-work"
  while [ ! -e "$D/go" ]; do sleep 0.05; done
  kill "$cpid" 2>/dev/null || :
  case "$t" in *lost*) ;; *die*) trap - TERM; exit 3;; *) echo end >> "$D/tools.log"; echo '{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"build"}}'; trap 'exit 143' TERM; case "$t" in *then-ends*) ;; *) sleep 20 & wait $!;; esac;; esac;; esac
printf '{"type":"item.completed","item":{"id":"i9","type":"agent_message","text":"answered"}}\n'
echo '{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":10}}'
"#;
struct R { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, from: usize }
async fn hub(name: &str, log: Option<String>) -> R {
    let mut sd = dir(&format!("{name}-bin")); script(&sd, "codex", TOOL);
    let (hub, ag, h, w) = start(name, |w| log.unwrap_or_else(|| base_log(w, 2, "").replace("\"provider\":\"claude\"", "\"provider\":\"codex\"")), |_| Cli::standin(&sd)).await; sd.keep(h); sd.keep(w); let from = len(&hub).await; R { hub, ag, sd, from }
}
impl R {
    /// a turn with its tool call running
    async fn at_work(name: &str, words: &str) -> R {
        let r = hub(name, None).await; assert_eq!(rpc(&r.hub, "turn.start", json!({"thread":T1,"text":format!("first {words}")})).await["ok"], true);
        wait_file(&r.sd.join("at-work")).await; tokio::time::sleep(Duration::from_millis(200)).await;
        if words.contains("tool") {
            for f in ["tool.pid", "child.pid"] {
                let pid: u32 = std::fs::read_to_string(r.sd.join(f)).unwrap().trim().parse().unwrap();
                assert!(crate::plat::proc::alive(pid), "{f} ({pid}) must be alive before cut");
            }
        }
        r
    }
    fn read(&self, f: &str) -> Vec<String> { std::fs::read_to_string(self.sd.join(f)).unwrap_or_default().lines().map(String::from).collect() }
    fn go(&self) { std::fs::write(self.sd.join("go"), "").unwrap() }
    /// Proves the running tool (and its child) actually ended when cut, and writes nothing more after the cut.
    async fn assert_tool_killed(&self) {
        #[cfg(unix)] { let end = Instant::now() + Duration::from_secs(3); while self.read("tools.log").len() < 2 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(25)).await } // (it writes its last line itself, once it has the signal)
            assert_eq!(self.read("tools.log"), ["begin", "killed"]); }
        for f in ["tool.pid", "child.pid"] {
            let pid: u32 = std::fs::read_to_string(self.sd.join(f)).unwrap().trim().parse().unwrap();
            let end = Instant::now() + Duration::from_secs(3);
            while crate::plat::proc::alive(pid) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(25)).await }
            assert!(!crate::plat::proc::alive(pid), "{f} ({pid}) still alive after cut");
        }
        self.go();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!self.read("tools.log").iter().any(|l| l == "end"), "killed tool still wrote after cut: {:?}", self.read("tools.log"));
    }
    async fn notice(&self, id: &str, text: &str) { self.ag.deliver_as("system", T1, id, text, Some(("backplane".into(), "system".into(), String::new())), vec![set(format!("seen.{id}"), "1".into(), 1)]).await.unwrap() }
    async fn thread(&self, text: &str) -> Value { let (ok, v) = self.ag.tool_send(T2, &json!({"threadId":T1,"text":text})).await; assert!(ok, "{v}"); v }
    async fn done(&self, n: usize) -> Vec<Value> { until(&self.hub, self.from, 20, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() >= n).await }
    async fn prompts(&self, n: usize) -> Vec<String> { for _ in 0..200 { let p = self.read("prompts.log"); if p.len() >= n { return p } tokio::time::sleep(Duration::from_millis(50)).await } self.read("prompts.log") }
    async fn waits(&self) -> (String, String) { (self.hub.setting(&format!("wait.{T1}")).await.unwrap_or_default(), self.hub.setting(&format!("ride.{T1}")).await.unwrap_or_default()) }
}
fn steers(ev: &[Value]) -> usize { ev.iter().filter(|e| e["kind"] == "steer").count() }
/// each once, in this order
fn told(p: &str, xs: &[&str]) { let at: Vec<usize> = xs.iter().map(|x| { assert_eq!(p.matches(x).count(), 1, "{x}: {p}"); p.find(x).unwrap() }).collect(); assert!(at.windows(2).all(|w| w[0] < w[1]), "{p}") }

#[tokio::test(flavor = "multi_thread")] async fn what_waits_for_a_tool_call_makes_one_stop_after_it() {
    let r = R::at_work("tw-one", "tool").await; r.notice("n1", "zq-one").await; let said = r.thread("zq-two").await; r.notice("n3", "zq-three").await;
    assert_eq!((said["state"].as_str(), said["note"].as_str()), (Some("sent"), Some(toolwait::NOTE)));
    let (wait, _) = r.waits().await; let ids: Vec<&str> = wait.split(' ').collect(); assert!(ids.len() == 3 && ids[0] == "n1" && ids[2] == "n3", "not read yet: {wait}"); assert!(r.ag.mail_waits(T1), "a Backplane tool that only waits ends early");
    tokio::time::sleep(Duration::from_millis(700)).await; assert_eq!((r.read("tools.log"), r.prompts(1).await.len()), (vec!["begin".to_string()], 1));
    let ev = log_from(&r.hub, r.from).await; assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && ["zq-one", "zq-two", "zq-three"].contains(&e["text"].as_str().unwrap_or(""))).count(), 3, "seen in the thread at once"); assert_eq!(r.hub.setting("seen.n1").await.as_deref(), Some("1"), "what goes with a message is written with it");
    r.go(); let ev = r.done(1).await; assert_eq!((steers(&ev), r.read("tools.log")), (1, vec!["begin".into(), "end".into()]), "{ev:?}");
    let p = r.prompts(2).await; assert_eq!(p.len(), 2, "one stop: {p:?}"); told(&p[1], &["zq-one", "zq-two", "zq-three"]); assert_eq!(r.waits().await, (String::new(), String::new())); assert!(!r.ag.mail_waits(T1)); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn another_threads_message_waits_only_so_long_and_a_notice_without_limit() {
    let r = R::at_work("tw-max", "tool").await; r.ag.tool_wait_ms.store(400, Relaxed); r.notice("n1", "zq-notice").await; tokio::time::sleep(Duration::from_millis(1200)).await; assert_eq!(r.read("tools.log"), ["begin"]);
    // (a busy machine may need longer than the limit for the sending alone: then it is over already, and rightly)
    let t = Instant::now(); r.thread("stop, wrong way").await; let log = r.read("tools.log"); if t.elapsed() < Duration::from_millis(400) { assert_eq!(log, ["begin"]) } let p = r.prompts(2).await; told(&p[1], &["zq-notice", "stop, wrong way"]); r.assert_tool_killed().await; r.done(1).await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_persons_message_cuts_in_as_before_and_takes_along_what_waits() {
    let r = R::at_work("tw-person", "tool").await; r.notice("n1", "zq-notice").await; let t = Instant::now(); rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zq-person"})).await; let p = r.prompts(2).await; assert!(t.elapsed() < Duration::from_secs(4)); told(&p[1], &["zq-notice", "zq-person"]);
    r.assert_tool_killed().await; let ev = r.done(1).await; assert_eq!(steers(&ev), 1); assert_eq!(r.prompts(2).await.len(), 2); assert_eq!(r.waits().await, (String::new(), String::new())); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_stop_stays_a_stop_and_the_next_turn_has_what_waited() {
    let r = R::at_work("tw-stop", "tool").await; r.notice("n1", "zq-notice").await; r.ag.interrupt(T1).await.unwrap(); tokio::time::sleep(Duration::from_millis(800)).await; assert_eq!(r.prompts(1).await.len(), 1, "nothing starts by itself"); assert!(!r.ag.world().await.running(T1));
    rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zq-after"})).await; told(&r.prompts(2).await[1], &["zq-notice", "zq-after"]); r.done(1).await; assert_eq!(r.waits().await, (String::new(), String::new())); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_turn_that_ends_first_leaves_it_to_the_next_also_without_the_calls_end() {
    for (name, words) in [("tw-end", "tool then-ends"), ("tw-lost", "tool lost"), ("tw-die", "tool die")] {
        let r = R::at_work(name, words).await; r.notice("n1", "zq-notice").await; r.go(); let p = r.prompts(2).await; assert_eq!(p.len(), 2, "{words}"); told(&p[1], &["zq-notice"]); let ev = r.done(if words.contains("die") { 1 } else { 2 }).await; assert_eq!(steers(&ev), 0, "{words}"); assert!(!r.read("tools.log").contains(&"killed".into()), "{words}");
        tokio::time::sleep(Duration::from_millis(700)).await; assert_eq!(r.prompts(2).await.len(), 2, "{words}: once"); assert_eq!(r.waits().await, (String::new(), String::new())); r.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn with_no_tool_call_open_it_goes_at_once() {
    let r = hub("tw-none", None).await; script(&r.sd, "codex", &TOOL.replace("*first*tool*)", "*zq-now*) ;; *first*idle*) : > \"$D/at-work\"; sleep 20 & wait $!;; *first*tool*)")); rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"first idle"})).await; wait_file(&r.sd.join("at-work")).await; tokio::time::sleep(Duration::from_millis(200)).await;
    let said = r.thread("zq-now").await; assert!(said["note"].is_null(), "{said}"); let p = r.prompts(2).await; told(&p[1], &["zq-now"]); r.done(1).await; r.ag.shutdown();
}
/// The person sees the command while it runs, once; one that was stopped stays, and the next turn's (its ids begin again) has a row of its own.
#[tokio::test(flavor = "multi_thread")] async fn a_running_command_has_its_row_from_its_start() {
    let rows = |ev: &[Value]| ev.iter().filter(|e| e["tone"] == "tool").map(|e| (e["summary"].as_str().unwrap().to_string(), e["act"].as_str().unwrap().to_string())).collect::<Vec<_>>();
    let r = R::at_work("tw-row", "tool then-ends").await; let ev = until(&r.hub, r.from, 5, |ev| !rows(ev).is_empty()).await; let one = rows(&ev);
    assert_eq!(one.len(), 1, "{ev:?}"); assert_eq!(one[0].0, "build"); assert_eq!(r.read("tools.log"), ["begin"], "it still runs"); assert!(!ev.iter().any(|e| turn_is(e, "completed")));
    r.go(); assert_eq!(rows(&r.done(1).await), one, "no second row at its end"); r.ag.shutdown();
    let r = R::at_work("tw-row-stop", "tool").await; r.ag.interrupt(T1).await.unwrap(); r.assert_tool_killed().await; tokio::time::sleep(Duration::from_millis(1100)).await; rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"first again tool then-ends"})).await;
    let two = rows(&r.done(1).await); assert!(two.len() == 2 && two[0].0 == "build" && two[1].0 == "build" && two[0].1 != two[1].1, "{two:?}"); r.ag.shutdown();
}
/// The hub is stopped, or killed (its log as it was at that moment), with messages waiting: the turn that carries on has them once, and nothing says "not read yet" after.
#[tokio::test(flavor = "multi_thread")] async fn a_restart_keeps_what_waits_and_tells_it_once() {
    for kill in [false, true] {
        let r = R::at_work(&format!("tw-re{kill}"), "tool").await; r.notice("n1", "zq-notice").await; r.thread("zq-thread").await; let all = |ev: Vec<Value>| -> String { ev.iter().map(|e| format!("{e}\n")).collect() };
        let mut log = all(log_from(&r.hub, 0).await); r.ag.shutdown(); if !kill { tokio::time::sleep(Duration::from_millis(500)).await; log = all(log_from(&r.hub, 0).await) }
        let q = hub(&format!("tw-re{kill}b"), Some(log)).await; let p = q.prompts(1).await; told(&p[0], &["zq-notice", "zq-thread"]);
        q.done(1).await; tokio::time::sleep(Duration::from_millis(500)).await; assert_eq!(q.prompts(1).await.len(), 1, "killed: {kill}"); assert_eq!(q.waits().await, (String::new(), String::new())); q.ag.shutdown();
    }
}
/// A full disk: a message that would wait for the tool call is not stored, so it does not wait either, and is no reason to cut the turn once the call has ended.
#[tokio::test(flavor = "multi_thread")] async fn a_message_the_log_did_not_take_does_not_wait_for_the_tool_call() {
    let r = R::at_work("tw-full", "tool").await; let from = Some(("backplane".to_string(), "system".to_string(), String::new()));
    r.hub.fail_writes.store(true, Relaxed); assert_eq!(r.ag.deliver_as("system", T1, "n1", "zq-one", from, vec![]).await, Err(NOT_STORED.to_string())); r.hub.fail_writes.store(false, Relaxed);
    assert_eq!(r.waits().await, (String::new(), String::new())); r.notice("n1", "zq-one").await; assert_eq!(r.waits().await.0, "n1");
    r.go(); let ev = r.done(1).await; assert_eq!(steers(&ev), 1, "{ev:?}"); told(&r.prompts(2).await[1], &["zq-one"]); r.ag.shutdown();
}
