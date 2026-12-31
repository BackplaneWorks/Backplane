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
/// `slow_us` for a disk that is always fast enough, and for one that never is
const FAST: u64 = u64::MAX; const SLOW: u64 = 0;
struct Run { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, from: usize, frames: tokio::sync::broadcast::Receiver<Value>, _d: [crate::plat::tmp::TempDir; 2] }
impl Run {
    /// up to the pause: the first delta is handled and the hour has begun
    async fn new(name: &str, rest: &str) -> Run { Run::paced(name, rest, 3_600_000).await }
    async fn paced(name: &str, rest: &str, ms: u64) -> Run {
        let sd = dir(&format!("{name}-bin")); script(&sd, "claude", &body(rest));
        let (hub, ag, h, w) = start(name, |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
        ag.pace_ms.store(ms, Relaxed); ag.slow_us.store(FAST, Relaxed);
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

// ---- a slow disk ----
#[tokio::test(flavor = "multi_thread")] async fn on_a_slow_disk_rows_wait_and_share_one_write_but_a_turns_end_brings_them() {
    let rest = format!(r#"  printf '%s\n' '{{"type":"assistant","message":{{"id":"m1","role":"assistant","content":[{{"type":"text","text":"whole"}}]}},"session_id":"s"}}'
{TOOL}
  : > "$0.wrote"; gate go2
  printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s"}}'"#);
    let r = Run::new("pace-slow", &rest).await; r.ag.slow_us.store(SLOW, Relaxed);
    r.open("go"); let end = Instant::now() + Duration::from_secs(60); while !r.sd.join("claude.wrote").exists() { assert!(Instant::now() < end); tokio::time::sleep(Duration::from_millis(10)).await }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!log_from(&r.hub, r.from).await.iter().any(|e| e["text"] == "whole" || e["act"] == "tool1"), "rows wait out the pause, as before there was a way round it");
    let writes = r.writes(); r.open("go2"); let ev = r.until("the turn's end", |e| turn_is(e, "completed")).await;
    let at = |f: &dyn Fn(&Value) -> bool| r.from + ev.iter().position(|e| f(e)).unwrap() + 1;
    let (text, tool, done) = (at(&|e| e["text"] == "whole"), at(&|e| e["act"] == "tool1"), at(&|e| turn_is(e, "completed")));
    assert!(text < tool && tool < done, "{ev:?}");
    tokio::time::sleep(Duration::from_millis(100)).await; let w = writes.lock().unwrap().clone();
    assert!(!w.iter().any(|(_, b)| (text..done).contains(b)), "text, tool row and end went in one write: {w:?}, lines {text}, {tool}, {done}");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn on_a_slow_disk_a_question_is_asked_at_once_behind_the_rows_before_it() {
    let rest = format!(r#"  printf '%s\n' '{{"type":"assistant","message":{{"id":"m1","role":"assistant","content":[{{"type":"text","text":"whole"}}]}},"session_id":"s"}}'
{TOOL}
  printf '%s\n' '{{"type":"control_request","request_id":"r1","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"ls"}},"tool_use_id":"tool1"}}}}'"#);
    let r = Run::new("pace-slowask", &rest).await; r.ag.slow_us.store(SLOW, Relaxed); r.open("go");
    let ev = r.until("a question", |e| is(e, "AskOpened")).await;
    assert_eq!(seen(&ev), ["text whole", "tool tool1", "ask"], "on main the question came before what led to it: {ev:?}"); r.ag.shutdown();
}
#[test] fn one_long_write_does_not_make_a_disk_slow_for_long() {
    let took = crate::hub::write_mean;
    let mut m = 0; for _ in 0..8 { m = took(m, 8_000) } assert!(m < lines::SLOW_WRITE_US);
    m = took(m, 600_000); let mut n = 0; while m >= lines::SLOW_WRITE_US { m = took(m, 8_000); n += 1 } assert!(n <= 5, "{n} writes");
    m = 0; for _ in 0..4 { m = took(m, 20_000) } assert!(m >= lines::SLOW_WRITE_US);
}

// ---- order: what a person sees comes in the order the agent wrote it ----
/// What a person sees of a log, in order.
fn seen(ev: &[Value]) -> Vec<String> {
    ev.iter().filter_map(|e| match e["$"].as_str()? {
        "MessagePosted" if e["role"] == "assistant" => Some(format!("text {}", e["text"].as_str()?)),
        "ActivityLogged" if e["tone"] == "tool" => Some(format!("tool {}", e["act"].as_str()?)),
        "AskOpened" => Some("ask".into()),
        "TurnChanged" if e["state"] != "running" => Some(format!("end {}", e["state"].as_str()?)),
        _ => None }).collect()
}
/// A turn of `n` steps: partial text, a finished message, a tool row, and at every fourth step a permission question it waits for; at irregular distances,
/// so rows meet every state of the pause. `last`: how it goes.
fn steps(n: usize, last: &str) -> (String, Vec<String>) {
    let (mut sh, mut want) = (String::new(), vec![]);
    for i in 0..n {
        if i % 3 != 2 { sh += &format!("  d 'p{i} '\n") }
        if i % 5 == 1 { sh += "  sleep 0.03\n" }
        sh += &format!("  printf '%s\\n' '{{\"type\":\"assistant\",\"message\":{{\"id\":\"m{i}\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"t{i}\"}}]}},\"session_id\":\"s\"}}'\n"); want.push(format!("text t{i}"));
        if i % 7 == 3 { sh += &format!("  sleep 0.01; d 'q{i} '\n") }
        sh += &format!("  printf '%s\\n' '{{\"type\":\"assistant\",\"message\":{{\"id\":\"n{i}\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"u{i}\",\"name\":\"Bash\",\"input\":{{\"command\":\"ls\"}}}}]}},\"session_id\":\"s\"}}'\n"); want.push(format!("tool u{i}"));
        if i % 4 == 0 { sh += &format!("  printf '%s\\n' '{{\"type\":\"control_request\",\"request_id\":\"r{i}\",\"request\":{{\"subtype\":\"can_use_tool\",\"tool_name\":\"Bash\",\"input\":{{\"command\":\"ls\"}},\"tool_use_id\":\"u{i}\"}}}}'\n  while IFS= read -r a; do case \"$a\" in *control_response*) break ;; esac; done\n"); want.push("ask".into()); }
    }
    (sh + last, want)
}
const RESULT: &str = r#"  printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s"}'"#;
impl Run {
    /// the log's length at each write from now on: (from, to], 1-based
    fn writes(&self) -> Arc<StdMutex<Vec<(usize, usize)>>> {
        let (v, mut rx, mut at) = (Arc::new(StdMutex::new(vec![])), self.hub.changed.subscribe(), self.hub.store.len()); let out = v.clone();
        tokio::spawn(async move { while let Ok(n) = rx.recv().await { out.lock().unwrap().push((at, n as usize)); at = n as usize } }); v
    }
    /// Answers every question, and turns the disk slow and fast and lets writes fail (`fail`) meanwhile, until the turn has ended.
    async fn drive(&self, fail: bool) -> Vec<Value> {
        let mut done = std::collections::HashSet::new(); let end = Instant::now() + Duration::from_secs(90); let mut k = 0u32;
        loop {
            let ev = log_from(&self.hub, self.from).await; if ev.iter().any(|e| is(e, "TurnChanged") && e["state"] != "running") { return ev }
            assert!(Instant::now() < end, "the turn never ended: {:?}", seen(&ev));
            for e in ev.iter().filter(|e| is(e, "AskOpened")) { let id = e["id"].as_str().unwrap().to_string(); if done.insert(id.clone()) { self.hub.fail_writes.store(false, Relaxed); let _ = self.ag.answer(&id, "accept").await; } }
            k += 1; self.ag.slow_us.store(if k % 3 == 0 { SLOW } else { FAST }, Relaxed); 
            if fail { let last = self.sd.join("claude.wrote").exists(); self.hub.fail_writes.store(k % 4 == 0 && !last, Relaxed); if last { self.open("go2") } }
            tokio::time::sleep(Duration::from_millis(7)).await;
        }
    }
}
#[tokio::test(flavor = "multi_thread")] async fn rows_questions_and_the_end_keep_the_agents_order_on_fast_and_slow_disks() {
    let (rest, mut want) = steps(60, RESULT); want.push("end completed".into());
    let r = Run::paced("pace-steps", &rest, 40).await; r.open("go");
    let ev = r.drive(false).await; assert_eq!(seen(&ev), want); r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_failed_write_loses_rows_but_never_reorders_them() {
    // Let the process exit once writes work again. Tool rows can be lost during the failure.
    let (rest, mut want) = steps(60, "  : > \"$0.wrote\"; gate go2; exit 3"); want.push("end failed".into());
    let r = Run::paced("pace-fail", &rest, 40).await; r.open("go");
    let ev = r.drive(true).await; let got = seen(&ev); let mut it = want.iter().peekable();
    assert!(r.ag.stats.commit_errors.load(Relaxed) > 0, "no write failed: nothing was tested");
    for g in &got { loop { let w = it.next().unwrap_or_else(|| panic!("{g} out of its order in {got:?}")); if w == g { break } } }
    let names: std::collections::HashSet<_> = got.iter().filter(|g| *g != "ask").collect(); assert_eq!(names.len(), got.iter().filter(|g| *g != "ask").count(), "none twice");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_process_killed_in_mid_line_keeps_its_whole_lines_in_order_and_the_half_one_never_shows() {
    for slow in [FAST, SLOW] {
        let (rest, mut want) = steps(9, "  d 'tail '\n  printf '%s' '{\"type\":\"assistant\",\"message\":{\"id\":\"half\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"hal'\n  kill -9 $$"); want.push("end failed".into());
        let r = Run::paced("pace-kill", &rest, 40).await; r.open("go");
        let end = Instant::now() + Duration::from_secs(90); let mut done = std::collections::HashSet::new();
        let ev = loop { let ev = log_from(&r.hub, r.from).await; if ev.iter().any(|e| turn_is(e, "failed")) { break ev } assert!(Instant::now() < end, "{:?}", seen(&ev)); r.ag.slow_us.store(slow, Relaxed);
            for e in ev.iter().filter(|e| is(e, "AskOpened")) { let id = e["id"].as_str().unwrap().to_string(); if done.insert(id.clone()) { let _ = r.ag.answer(&id, "accept").await; } } tokio::time::sleep(Duration::from_millis(7)).await };
        assert_eq!(seen(&ev), want); assert_eq!(r.ag.stats.bad_lines.load(Relaxed), 1, "the half line was read, and dropped"); r.ag.shutdown();
    }
}

async fn short_answer_write(name: &str, after: &str) -> Run {
    let rest = r#"  printf '%s\n' '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"first answer"}]},"session_id":"s"}'
  gate go2"#;
    let r = Run::new(name, &format!("{rest}\n{after}")).await;
    r.hub.fail_writes.store(true, Relaxed);
    r.open("go");
    let end = Instant::now() + Duration::from_secs(30);
    while r.ag.stats.commit_errors.load(Relaxed) == 0 || !r.hub.live_snapshot().is_empty() {
        assert!(Instant::now() < end, "the output write did not fail");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.hub.fail_writes.store(false, Relaxed);
    r.open("go2");
    r
}

/// The agent's completed answer and the end of the turn are separate writes.
/// The person must get the text exactly once even if the first write fails.
#[tokio::test(flavor = "multi_thread")]
async fn retry88_agent_output_is_kept_once() {
    let r = short_answer_write("pace-full", RESULT).await;
    let ev = r.until("turn end", |e| turn_is(e, "completed") || turn_is(e, "failed")).await;
    let replies = ev.iter().filter(|e| is(e, "MessagePosted") && e["text"] == "first answer").count();
    let errors: Vec<_> = ev.iter().filter(|e| is(e, "ActivityLogged") && e["tone"] == "error").collect();
    eprintln!("R88agent replies={replies} errors={} seen={:?} live={}", errors.len(), seen(&ev), r.hub.live_snapshot().len());
    r.ag.shutdown();
    assert_eq!(seen(&ev), ["text first answer", "end completed"]);
}

/// The next write after the failure can be a permission card rather than a result.
#[tokio::test(flavor = "multi_thread")]
async fn retry88_agent_text_precedes_the_next_permission_question() {
    let ask = r#"  printf '%s\n' '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"q1"}}'
  while IFS= read -r a; do case "$a" in *control_response*) break ;; esac; done"#;
    let r = short_answer_write("pace-full-ask", &format!("{ask}\n{RESULT}")).await;
    let ev = r.until("permission", |e| is(e, "AskOpened")).await;
    let id = ev.iter().find(|e| is(e, "AskOpened")).unwrap()["id"].as_str().unwrap();
    r.ag.answer(id, "accept").await.unwrap();
    let all = r.until("turn end", |e| turn_is(e, "completed")).await;
    r.ag.shutdown();
    assert_eq!(seen(&ev), ["text first answer", "ask"]);
    assert_eq!(seen(&all), ["text first answer", "ask", "end completed"]);
}

/// If the disk remains full through the result, the thread must not remain
/// running forever once writes work again.
#[tokio::test(flavor = "multi_thread")]
async fn retry88_agent_result_is_visible_when_space_returns() {
    let r = Run::new("pace-result-full", RESULT).await;
    r.hub.fail_writes.store(true, Relaxed);
    r.open("go");
    let end = Instant::now() + Duration::from_secs(30);
    while r.ag.stats.commit_errors.load(Relaxed) == 0 || !r.hub.live_snapshot().is_empty() {
        assert!(Instant::now() < end, "the result write did not fail");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.hub.fail_writes.store(false, Relaxed);
    let ended = |e: &Value| turn_is(e, "completed") || turn_is(e, "failed") || turn_is(e, "interrupted");
    let ev = until(&r.hub, r.from, 15, |es| es.iter().any(ended)).await;
    let running = r.ag.world().await.running(T1);
    eprintln!("R88end running={running} seen={:?} live={}", seen(&ev), r.hub.live_snapshot().len());
    r.ag.shutdown();
    assert!(!running);
    assert_eq!(seen(&ev), ["end completed"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn retry88_agent_warns_once_and_does_not_replay_a_refused_command() {
    let sd = dir("output-limit-bin");
    let (hub, ag, _h, _w) = start("output-limit", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let mut actor = Actor::new(ag.clone(), T1.into());
    let from = len(&hub).await;
    let reply = |id: &str, text: &str| json!({"$":"MessagePosted","thread":T1,"msg":id,"role":"assistant","text":text,"at":now_s()});
    hub.fail_writes.store(true, Relaxed);
    let tool = json!({"$":"ActivityLogged","thread":T1,"act":"lost","tone":"tool","at":now_s()});
    assert!(!actor.write_events(vec![reply("m1", "one"), tool], true).await);
    assert!(!actor.commit(vec![reply("refused", "command")]).await);
    assert!(!actor.write_events(vec![reply("big", &"x".repeat(LIVE_CAP + 1)), reply("m2", "two")], true).await);
    assert!(!actor.stop_said().await);
    assert_eq!(actor.output_owed.rows.len(), 3);
    hub.fail_writes.store(false, Relaxed);
    assert!(actor.stop_said().await);
    assert!(actor.stop_said().await);
    let ev = log_from(&hub, from).await;
    assert_eq!(seen(&ev), ["text one", "text two"]);
    assert_eq!(ev.iter().filter(|e| is(e, "ActivityLogged") && e["tone"] == "error" && e["summary"].as_str().unwrap_or("").contains("save")).count(), 1);
    ag.shutdown();
}

/// The person's answer is let go when the turn that read it is over, also when that end was written late: it is not told to the next turn again.
#[tokio::test(flavor = "multi_thread")]
async fn retry88_a_late_end_lets_go_of_the_answer_the_turn_had_read() {
    let sd = dir("late-end-bin");
    let (hub, ag, _h, _w) = start("late-end", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let mut actor = Actor::new(ag.clone(), T1.into());
    let turn = |state: &str| json!({"$":"TurnChanged","thread":T1,"state":state,"at":now_s(),"_end":state != "running"});
    hub.commit_many(&[turn("running"), set(format!("ask.last.{T1}"), "the blue one".into(), now_s())]).await.unwrap();
    assert_eq!(mcp::answer_unread(&*ag.world().await, T1), "the blue one");
    hub.fail_writes.store(true, Relaxed);
    assert!(!actor.write_events(vec![turn("completed")], true).await);
    hub.fail_writes.store(false, Relaxed);
    assert!(actor.stop_said().await);
    let w = ag.world().await;
    assert!(!w.running(T1));
    assert_eq!(mcp::answer_unread(&w, T1), "");
    drop(w);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn owed_end_timer_keeps_the_unmarked_end() {
    let sd = dir("timer-bin");
    let (hub, ag, _h, _w) = start("timer-end", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let mut actor = Actor::new(ag.clone(), T1.into());
    hub.commit(&json!({"$":"TurnChanged","thread":T1,"state":"running","at":now_s()})).await.unwrap();
    actor.cx.running = true;
    actor.cmds.mode = 1;
    actor.heard = Instant::now() - Duration::from_secs(400);
    let from = len(&hub).await;
    hub.fail_writes.store(true, Relaxed);
    actor.beat().await;
    hub.fail_writes.store(false, Relaxed);
    assert!(!actor.cx.running);
    assert!(!actor.output_owed.rows.iter().any(|e| e["_end"] == true));
    assert!(actor.stop_said().await);
    assert!(actor.stop_said().await);
    assert_eq!(seen(&log_from(&hub, from).await), ["end completed"]);
    assert!(!ag.world().await.running(T1));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn owed_end_shutdown_tries_once() {
    for writable in [true, false] {
        let sd = dir("shutdown-bin");
        let (hub, ag, _h, _w) = start("shutdown-end", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
        let mut actor = Actor::new(ag.clone(), T1.into());
        let from = len(&hub).await;
        hub.fail_writes.store(true, Relaxed);
        let reply = json!({"$":"MessagePosted","thread":T1,"msg":"m1","role":"assistant","text":"done","at":now_s()});
        let end = json!({"$":"TurnChanged","thread":T1,"state":"completed","at":now_s(),"_end":true});
        assert!(!actor.write_events(vec![reply, end], true).await);
        let errors = ag.stats.commit_errors.load(Relaxed);
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        ag.actors.lock().unwrap().insert(T1.into(), tx);
        // Keep the immediate first tick away from the ordinary five-second retry.
        while now_s() % 5 == 0 { tokio::time::sleep(Duration::from_millis(50)).await }
        hub.fail_writes.store(!writable, Relaxed);
        ag.shutdown();
        actor.run(rx).await;
        if writable {
            assert_eq!(seen(&log_from(&hub, from).await), ["text done", "end completed"]);
        } else {
            assert_eq!(ag.stats.commit_errors.load(Relaxed), errors + 1);
        }
    }
}
