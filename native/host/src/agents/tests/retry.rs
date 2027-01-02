//! The API connection drops in mid reply (all measured with Claude Code 2.1.356): it ends the stream with `message_stop` and no finished block, throws the text away and asks again. It says
//! `system/api_retry` when it streams again from the start, and nothing when it asks for the whole answer at once (the API was busy, or the attempts ran out) or lets the model go on after a finished block.
use super::*;

/// Each word of $PLAN is a step: `a`, `b` an attempt's text, `r` a retry told, `e` the stream's end, `s` the first attempt's message whole and not streamed, `z` a finished block, `w` waits for the file `go`, `m` the finished message, `ok` / `fail` the result.
const CLAUDE: &str = r#"#!/bin/sh
say() { printf '%s\n' "$1"; }
text() { say '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"'"$1"'"}}}'; }
while IFS= read -r line; do case "$line" in *'"type":"user"'*)
  say '{"type":"system","subtype":"init","session_id":"s1","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}'
  for x in PLAN; do case $x in
    z) text 'Zero.\n\nend'; say '{"type":"assistant","message":{"id":"m0","role":"assistant","content":[{"type":"text","text":"Zero.\n\nend"}]}}' ;;
    a) text 'One.\n\nTwo.\n\nThr' ;;
    b) text 'One.\n\nOther.\n\nEnd' ;;
    r) say '{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":500,"error_status":null,"error":"unknown"}' ;;
    e) say '{"type":"stream_event","event":{"type":"message_stop"}}' ;;
    s) say '{"type":"assistant","message":{"id":"m2","role":"assistant","content":[{"type":"text","text":"One.\n\nTwo.\n\nThree"}]}}' ;;
    w) while [ ! -e "$0.go" ]; do sleep 0.05; done; rm -f "$0.go" ;;
    m) say '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"One.\n\nOther.\n\nEnd"}]}}' ;;
    ok) say '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s1"}' ;;
    fail) say '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["Connection error."],"session_id":"s1"}' ;;
  esac; done ;;
esac; done
"#;
const LAST: &str = "One.\n\nOther.\n\nEnd";

struct Rig { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, from: usize, _d: [crate::plat::tmp::TempDir; 2] }
async fn rig(plan: &str) -> Rig {
    let sd = dir("retry-bin"); script(&sd, "claude", &CLAUDE.replace("PLAN", plan));
    let (hub, ag, h, w) = start("retry", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await["ok"], true);
    Rig { hub, ag, sd, from, _d: [h, w] }
}
impl Rig {
    fn go(&self) { std::fs::write(self.sd.join("claude.go"), "").unwrap() }
    fn shown(&self) -> Vec<String> { self.hub.paras.shown(T1).into_iter().map(|x| x.1).collect() }
    /// Nothing is shown any more. An event is in the log a moment before it joins the model, and only then its paragraphs go (`Paras::committed`).
    async fn gone(&self, why: &str) { let end = Instant::now() + Duration::from_secs(10); while !self.shown().is_empty() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await }
        assert!(self.shown().is_empty(), "{why}: {:?}", self.shown()); }
    /// waits till `n` pieces of text were taken, and what came with them
    async fn deltas(&self, n: u64) { let end = Instant::now() + Duration::from_secs(30); while self.ag.stats.deltas.load(Relaxed) < n && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await }
        assert_eq!(self.ag.stats.deltas.load(Relaxed), n, "pieces of text"); tokio::time::sleep(Duration::from_millis(400)).await; }
    async fn posted(&self, f: impl Fn(&[Value]) -> bool) -> Vec<String> {
        let ev = until(&self.hub, self.from, 30, |ev| f(ev)).await; assert!(f(&ev), "{ev:?}");
        ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "assistant").map(|e| e["text"].as_str().unwrap().to_string()).collect()
    }
}

#[tokio::test(flavor = "multi_thread")] async fn a_retry_takes_the_unfinished_text_away_and_the_new_attempt_stands_alone() {
    // a retry before any text, a finished block, two dropped attempts in a row, then the one that holds
    let r = rig("r z e a e r w a r b w m e w ok").await;
    r.deltas(2).await; assert!(r.shown().iter().all(|t| !t.contains("One.")), "gone when the retry is told: {:?}", r.shown());
    assert_eq!(r.posted(|ev| ev.iter().any(|e| e["text"] == "Zero.\n\nend")).await, ["Zero.\n\nend"], "a block already posted stays");
    r.go(); r.deltas(4).await; assert_eq!(r.shown(), ["One.\n\nOther."], "the last attempt's paragraphs, once");
    r.go(); assert_eq!(r.posted(|ev| ev.iter().any(|e| e["text"] == LAST)).await, ["Zero.\n\nend", LAST]);
    r.gone("the message took their place while the turn still runs").await;
    r.go(); assert_eq!(r.posted(|ev| ev.iter().any(|e| turn_is(e, "completed"))).await, ["Zero.\n\nend", LAST]);
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_stop_after_a_retry_posts_only_the_new_attempts_text() {
    let r = rig("a r b w").await;
    r.deltas(2).await; rpc(&r.hub, "turn.interrupt", json!({"thread":T1})).await;
    assert_eq!(r.posted(|ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await, [LAST]); r.ag.shutdown();
    // stopped while it waits to ask again: nothing of the text the program threw away
    let r = rig("a r w").await;
    r.deltas(1).await; rpc(&r.hub, "turn.interrupt", json!({"thread":T1})).await;
    assert!(r.posted(|ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await.is_empty()); r.gone("stopped").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_program_that_gives_up_leaves_the_error_and_no_text() {
    let r = rig("z a r a e fail").await;
    assert_eq!(r.posted(|ev| ev.iter().any(|e| turn_is(e, "failed"))).await, ["Zero.\n\nend"]); r.gone("given up").await; r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_stream_that_ends_unfinished_with_no_retry_told_is_thrown_away_too() {
    // the whole answer comes at once, in other words
    let r = rig("a w e w m w ok").await;
    r.deltas(1).await; assert_eq!(r.shown(), ["One.\n\nTwo."]); r.go(); tokio::time::sleep(Duration::from_millis(600)).await; assert!(r.shown().is_empty(), "{:?}", r.shown());
    r.go(); assert_eq!(r.posted(|ev| ev.iter().any(|e| e["text"] == LAST)).await, [LAST]); r.gone("the message is there").await; r.go(); r.posted(|ev| ev.iter().any(|e| turn_is(e, "completed"))).await; r.ag.shutdown();
    let r = rig("a e b w").await; // and a Stop then
    r.deltas(2).await; rpc(&r.hub, "turn.interrupt", json!({"thread":T1})).await; assert_eq!(r.posted(|ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await, [LAST]); r.ag.shutdown();
}
/// A message posted the start of the reply, then the connection drops: the reply that comes is posted whole, none of it taken for what was posted.
#[tokio::test(flavor = "multi_thread")] async fn a_reply_a_message_cut_and_a_retry_brings_again_is_posted_whole() {
    let r = rig("a w e s ok").await;
    r.deltas(1).await; assert_eq!(rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"more"})).await["ok"], true); r.go();
    assert_eq!(r.posted(|ev| ev.iter().any(|e| turn_is(e, "completed"))).await[..2], ["One.\n\nTwo.\n\n", "One.\n\nTwo.\n\nThree"]); r.ag.shutdown();
}

/// `body` in a runtime on a thread of its own, for `secs` at most. A press that stops its thread for good (a lock on itself) fails the test this way; a limit
/// inside the runtime would not end it, since a runtime that is dropped waits for its blocked threads.
fn within<F: std::future::Future<Output = ()>>(secs: u64, body: impl FnOnce() -> F + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || { tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap().block_on(body()); let _ = tx.send(()); });
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(()) => {}
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("a press did not come back in {secs} s"),
        Err(_) => std::panic::resume_unwind(t.join().unwrap_err()),
    }
}
/// Retry pressed twice: both presses name one copy, so one message is posted, at once or one after the other.
#[test] fn a_retry_pressed_twice_posts_one_message() { within(120, || async {
    let r = rig("z ok").await;
    r.posted(|ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let press = || rpc(&r.hub, "turn.start", json!({"thread":T1,"msg":"again-1-u2","text":"go","retry":true}));
    let copies = || async { log_from(&r.hub, r.from).await.iter().filter(|e| is(e, "MessagePosted") && e["msg"] == "again-1-u2").count() };
    // one press is on its way: the next ones post nothing, and do not take its mark away when they end
    let first = resend::OnWay::take(&r.hub, T1, "again-1-u2").expect("nothing is on its way");
    for _ in 0..2 { assert_eq!(press().await["ok"], true); assert_eq!(copies().await, 0); }
    drop(first);
    let (a, b) = tokio::join!(press(), press()); let c = press().await;
    assert!([&a, &b, &c].iter().all(|x| x["ok"] == true), "{a} {b} {c}");
    until(&r.hub, r.from, 30, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() == 2).await;
    assert_eq!(copies().await, 1);
    r.ag.shutdown();
}) }
