//! The pause between reads of streamed text (lines::PACE_MS) holds back partial text only. The pause is an hour here: whatever arrives did not wait for it,
//! and what the tests judge is order and counts, never time (the bounds only say when to give up).
use super::*;

/// A stand-in that starts a reply (one delta: the hub's pause begins once it is read), waits for the file `go`, then runs `rest`.
fn body(rest: &str) -> String { format!(r#"#!/bin/sh
d() {{ printf '%s\n' '{{"type":"stream_event","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":"'"$1"'"}}}},"session_id":"s"}}'; }}
gate() {{ while [ ! -e "$0.$1" ]; do sleep 0.02; done; }}
while IFS= read -r l; do case "$l" in *'"type":"user"'*)
  printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}'
  d 'first '
  gate go
{rest}
;; esac; done
"#) }
struct Run { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, from: usize, frames: tokio::sync::broadcast::Receiver<Value>, _d: [crate::plat::tmp::TempDir; 2] }
impl Run {
    /// up to the pause: the first delta is handled and the hour has begun
    async fn new(name: &str, rest: &str) -> Run { Run::paced(name, rest, 3_600_000).await }
    async fn paced(name: &str, rest: &str, ms: u64) -> Run {
        let sd = dir(&format!("{name}-bin")); script(&sd, "claude", &body(rest));
        let (hub, ag, h, w) = start(name, |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
        ag.pace_ms.store(ms, Relaxed);
        let from = len(&hub).await; let frames = hub.frames.subscribe();
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
        let r = Run { hub, ag, sd, from, frames, _d: [h, w] };
        r.deltas(1).await; r
    }
    async fn deltas(&self, n: u64) { let end = Instant::now() + Duration::from_secs(60); while self.ag.stats.deltas.load(Relaxed) < n { assert!(Instant::now() < end, "no delta"); tokio::time::sleep(Duration::from_millis(5)).await } }
    fn open(&self, gate: &str) { std::fs::write(self.sd.join(format!("claude.{gate}")), "").unwrap() }
    async fn until(&self, what: &str, f: impl Fn(&Value) -> bool) -> Vec<Value> { let ev = until(&self.hub, self.from, 30, |ev| ev.iter().any(&f)).await; assert!(ev.iter().any(&f), "{what} waited for the pause: {ev:?}"); ev }
    /// the streamed text's frames so far, "|" for an end
    fn streamed(&mut self) -> Vec<String> { let mut v = vec![]; while let Ok(f) = self.frames.try_recv() { match f["t"].as_str() { Some("delta") => v.push(f["text"].as_str().unwrap().to_string()), Some("delta_end") => v.push("|".into()), _ => {} } } v }
}
const TOOL: &str = r#"  printf '%s\n' '{"type":"assistant","message":{"id":"m2","role":"assistant","content":[{"type":"tool_use","id":"tool1","name":"Bash","input":{"command":"ls"}}]},"session_id":"s"}'"#;

#[tokio::test(flavor = "multi_thread")] async fn a_finished_line_ends_the_pause_and_the_text_before_it_stays_one_piece() {
    let rest = format!(r#"  i=0; while [ $i -lt 50 ]; do i=$((i + 1)); d "w$i "; done
  printf '%s\n' '{{"type":"system","subtype":"task_progress","task_id":"x","description":"y","session_id":"s"}}'
  gate go2
  printf '%s\n' '{{"type":"assistant","message":{{"id":"m1","role":"assistant","content":[{{"type":"text","text":"whole"}}]}},"session_id":"s"}}'
  d 'second '; gate go3
{TOOL}
  d 'third '; gate go4
  printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s"}}'"#);
    let mut r = Run::new("pace-order", &rest).await;
    r.open("go"); tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(r.ag.stats.deltas.load(Relaxed), 1, "partial text and progress ticks alone wait for the pause's end");
    r.open("go2"); r.until("a reply", |e| is(e, "MessagePosted") && e["text"] == "whole").await; r.deltas(3).await;
    r.open("go3"); r.until("a tool row", |e| is(e, "ActivityLogged") && e["act"] == "tool1").await; r.deltas(4).await;
    r.open("go4"); r.until("the turn's end", |e| turn_is(e, "completed")).await;
    let all: String = (1..=50).map(|i| format!("w{i} ")).collect();
    let got = r.streamed();
    assert_eq!(got, ["first ", all.as_str(), "|", "second ", "|", "third ", "|"], "every piece once, in order, the 50 in one frame, each end behind its text");
    assert!(r.hub.live_snapshot().is_empty()); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_permission_question_does_not_wait_for_the_pause() {
    // no permission service in this rig: the hub's answer on the agent's stdin says the question was handled
    let rest = r#"  printf '%s\n' '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"q1"}}'
  while IFS= read -r a; do case "$a" in *control_response*) break ;; esac; done
  printf '%s\n' '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"answered"}]},"session_id":"s"}'"#;
    let r = Run::new("pace-ask", rest).await; r.open("go");
    // answered at once by the hub, or shown to the person
    r.until("a question", |e| is(e, "AskOpened") || (is(e, "MessagePosted") && e["text"] == "answered")).await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn what_a_process_wrote_before_it_went_is_handled_before_its_end() {
    let mut r = Run::new("pace-exit", &format!("  d 'last words'\n{TOOL}\n  d 'and more'\n  exit 3")).await; r.open("go");
    let ev = r.until("the exit", |e| turn_is(e, "failed")).await;
    let at = |f: &dyn Fn(&Value) -> bool| ev.iter().position(|e| f(e)).unwrap();
    assert!(at(&|e| e["act"] == "tool1") < at(&|e| turn_is(e, "failed")), "{ev:?}");
    let got = r.streamed(); assert_eq!(got, ["first ", "last words", "|", "and more", "|"]);
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_flood_of_text_backs_up_behind_the_pause_and_a_stop_ends_it() {
    let rest = r#"  i=0; while [ $i -lt 100000 ]; do i=$((i + 1)); d 0123456789; [ $((i % 500)) = 0 ] && echo $i > "$0.n"; done; echo all > "$0.n""#;
    let r = Run::new("pace-flood", rest).await; r.open("go");
    let n = || std::fs::read_to_string(r.sd.join("claude.n")).unwrap_or_default().trim().to_string();
    let (mut last, mut same) = (String::new(), 0); let end = Instant::now() + Duration::from_secs(60);
    while same < 20 { assert!(Instant::now() < end, "the agent never backed up"); tokio::time::sleep(Duration::from_millis(50)).await; let x = n(); if x == last && !x.is_empty() { same += 1 } else { same = 0; last = x } }
    let wrote: usize = last.parse().expect("the whole flood was taken in: nothing held it back");
    assert!(wrote < 4 * proc::OUT_QUEUE, "{wrote} lines taken in during one pause"); // the queue, and two 64 KB buffers of lines around it
    assert_eq!(rpc(&r.hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true);
    let ev = r.until("a stop", |e| turn_is(e, "interrupted")).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["text"] == "first "), "what was shown is kept: {ev:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ev = log_from(&r.hub, r.from).await; let stop = ev.iter().position(|e| turn_is(e, "interrupted")).unwrap();
    assert!(!ev[stop..].iter().any(|e| is(e, "MessagePosted") || turn_is(e, "completed") || turn_is(e, "failed")), "nothing after the stop: {:?}", &ev[stop..]);
    assert!(r.hub.live_snapshot().is_empty()); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_long_answer_in_small_pieces_arrives_whole() {
    let rest = r#"  i=0; while [ $i -lt 100000 ]; do i=$((i + 1)); d 0123456789; done
  printf '%s\n' '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"whole"}]},"session_id":"s"}'"#;
    let mut r = Run::paced("pace-long", rest, 1).await;
    let mut rx = std::mem::replace(&mut r.frames, r.hub.frames.subscribe());
    let text = tokio::spawn(async move { let (mut n, mut frames) = (0usize, 0usize); loop { match rx.recv().await { Ok(f) if f["t"] == "delta" => { n += f["text"].as_str().unwrap().len(); frames += 1 } Ok(f) if f["t"] == "delta_end" => return (n, frames), Ok(_) => {} Err(e) => panic!("{e}") } } });
    r.open("go"); r.until("a reply", |e| is(e, "MessagePosted") && e["text"] == "whole").await;
    let (n, frames) = tokio::time::timeout(Duration::from_secs(30), text).await.unwrap().unwrap();
    assert_eq!(n, 1_000_006, "in {frames} frames"); assert!(r.ag.stats.max_batch_lines.load(Relaxed) as usize <= BATCH_BYTES / 100, "one read stays bounded");
    r.ag.shutdown();
}
