use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Rig { once: Once, ran: AtomicUsize }
fn rig() -> Rig { Rig { once: Default::default(), ran: AtomicUsize::new(0) } }
fn asked(n: &str, m: &str, p: Value) -> Value { json!({"n": n, "id": 0, "m": m, "p": p}) }
impl Rig {
    /// One copy of `o`: it runs for `takes`, and its answer says the how manyeth run it was, made as long as `long`.
    async fn ask(&self, link: &str, o: &Value, takes: Duration, long: usize) -> String {
        let r = self.once.run(link, o, o.to_string().as_bytes(), async {
            let n = self.ran.fetch_add(1, SeqCst) + 1; tokio::time::sleep(takes).await;
            HttpReply { status: "200 OK", ctype: "application/json".into(), extra: String::new(), body: format!("run {n}{}", " ".repeat(long)).into_bytes() }
        }).await;
        String::from_utf8(r.body).unwrap()
    }
    fn ran(&self) -> usize { self.ran.load(SeqCst) }
}
const S: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)] async fn a_second_copy_waits_for_the_first_ones_answer() {
    let r = rig(); let o = asked("1.0", "thread.create", json!({"project": "p"}));
    let second = async { tokio::time::sleep(20 * S).await; r.ask("L", &o, S, 0).await };
    let (a, b, c) = tokio::join!(r.ask("L", &o, 22 * S, 0), r.ask("L", &o, 22 * S, 0), second);
    assert_eq!((a.as_str(), b.as_str(), c.as_str(), r.ran()), ("run 1", "run 1", "run 1", 1));
    assert_eq!(r.ask("L", &o, S, 0).await, "run 1", "and after it");
}
#[tokio::test(start_paused = true)] async fn another_body_number_or_link_is_another_request() {
    let r = rig(); let o = asked("1.0", "thread.create", json!({"project": "p"}));
    r.ask("L", &o, S, 0).await;
    r.ask("L", &asked("1.0", "thread.create", json!({"project": "q"})), S, 0).await; // (the counter began again, or the clock was set back)
    r.ask("L", &asked("1.1", "thread.create", json!({"project": "p"})), S, 0).await;
    r.ask("K", &o, S, 0).await;
    assert_eq!(r.ran(), 4);
}
#[tokio::test(start_paused = true)] async fn a_first_copy_that_ends_without_an_answer_leaves_the_second_to_run() {
    let r = rig(); let o = asked("1.0", "git.act", json!({}));
    let first = async { assert!(tokio::time::timeout(5 * S, r.ask("L", &o, 60 * S, 0)).await.is_err()) }; // (dropped in the middle)
    let second = async { tokio::time::sleep(S).await; r.ask("L", &o, S, 0).await };
    let (_, b) = tokio::join!(first, second);
    assert_eq!((b.as_str(), r.ran()), ("run 2", 2));
    // a panic too
    let once = Arc::new(Once::default()); let (c, o2) = (once.clone(), o.clone());
    assert!(tokio::spawn(async move { c.run("L", &o2, b"x", async { panic!("made for this test") }).await }).await.is_err());
    assert_eq!(once.run("L", &o, b"x", async { HttpReply::text("200 OK", "ran") }).await.body, b"ran");
}
#[tokio::test(start_paused = true)] async fn reads_and_what_has_no_number_run_again() {
    let r = rig();
    for o in [asked("1.0", "fs.list", json!({})), asked("1.1", "viewer.call", json!({"m": "kicad.info"})), asked("1.2", "mcp.call", json!({"tool": "thread_read"})), json!({"id": 0, "m": "thread.create", "p": {}})] {
        r.ask("L", &o, S, 0).await; r.ask("L", &o, S, 0).await;
    }
    assert_eq!(r.ran(), 8);
    assert!(r.once.0.lock().unwrap().is_empty(), "nothing of them is kept");
    // a viewer's or a tool's change, and what nobody has heard of, count as changes
    for o in [asked("1.3", "viewer.call", json!({"m": "term.open"})), asked("1.4", "mcp.call", json!({"tool": "thread_send"})), asked("1.5", "new.thing", json!({}))] {
        r.ask("L", &o, S, 0).await; r.ask("L", &o, S, 0).await;
    }
    assert_eq!(r.ran(), 11);
}
#[tokio::test(start_paused = true)] async fn only_the_last_512_of_a_link_are_kept_and_for_a_quarter_of_an_hour() {
    let r = rig(); let o = |i: usize| asked(&format!("1.{i}"), "thread.fork", json!({}));
    let slow = o(9999);
    let all = async {
        tokio::time::sleep(Duration::from_millis(1)).await;
        for i in 0..512 { r.ask("L", &o(i), Duration::ZERO, 0).await; }
        assert_eq!(r.once.0.lock().unwrap()["L"].len(), 512);
        r.ask("L", &o(1), Duration::ZERO, 0).await; assert_eq!(r.ran(), 513, "the second oldest is still known");
        r.ask("L", &o(0), Duration::ZERO, 0).await; assert_eq!(r.ran(), 514, "the oldest finished one made room");
        assert_eq!(r.ask("L", &slow, S, 0).await, "run 1", "one that still runs did not");
    };
    tokio::join!(r.ask("L", &slow, 60 * S, 0), all);
    assert_eq!(r.once.0.lock().unwrap()["L"].len(), 512);
    let ran = r.ran(); tokio::time::sleep(AGE).await;
    r.ask("L", &o(511), Duration::ZERO, 0).await; assert_eq!(r.ran(), ran + 1);
    assert_eq!(r.once.0.lock().unwrap()["L"].len(), 1, "the old ones went");
}
#[tokio::test(start_paused = true)] async fn an_answer_too_long_to_keep_is_said_to_be_done_and_not_done_again() {
    let r = rig(); let o = asked("1.0", "git.act", json!({}));
    assert!(r.ask("L", &o, S, ANSWER).await.starts_with("run 1"), "the first copy gets it whole");
    let v: Value = serde_json::from_str(&r.ask("L", &o, S, 0).await).unwrap();
    assert_eq!((&v["ok"], &v["code"], r.ran()), (&json!(false), &json!("already_done"), 1));
}
#[tokio::test(start_paused = true)] async fn typing_in_a_viewer_pushes_out_no_change() {
    let r = rig(); let made = asked("1.0", "thread.create", json!({}));
    r.ask("L", &made, S, 0).await;
    for i in 0..2000 { r.ask("L", &asked(&format!("2.{i}"), "viewer.call", json!({"m": "term.input", "p": {"b": "eA=="}})), Duration::ZERO, 0).await; }
    assert_eq!(r.once.0.lock().unwrap()["L"].len(), 512);
    assert_eq!(r.ask("L", &made, S, 0).await, "run 1");
}
/// "Not ready" from a hub that still starts did nothing: the same number asked again runs, and its answer is the one that is kept.
#[tokio::test(start_paused = true)] async fn not_ready_is_no_answer_to_keep() {
    let r = rig(); let o = asked("1.0", "turn.start", json!({"msg": "m1"})); let body = o.to_string();
    let no = r.once.run("L", &o, body.as_bytes(), async { super::super::rpc::not_ready_for_tests() }).await; assert!(no.status.starts_with("503"));
    assert_eq!(r.ask("L", &o, S, 0).await, "run 1"); assert_eq!((r.ask("L", &o, S, 0).await.as_str(), r.ran()), ("run 1", 1));
}
