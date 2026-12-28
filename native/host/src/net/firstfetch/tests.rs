use super::*;
use crate::api::{FarView, HttpReply};
use crate::net::{farstore::FarStore, peering::tests::{know, link_by_code, node, node_extra, Extra, Node}};
use serde_json::json;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};

/// The owner: `/far/log` answers 503 `fails` times, then one thread; every request is counted. `/far/ws` is a 404 there: no socket, ever.
async fn owner(tag: &str, fails: usize) -> (Node, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0)); let c = calls.clone();
    let log: Extra = Arc::new(move |_hub, req| { let c = c.clone(); Box::pin(async move {
        if req.route() != "/far/log" { return None }
        if c.fetch_add(1, SeqCst) < fails { return Some(HttpReply::text("503 Service Unavailable", "not ready")) }
        let since = serde_json::from_slice::<serde_json::Value>(&req.body).unwrap()["since"].as_u64().unwrap();
        let items = if since == 0 { json!([{"n":1,"c":{"$":"ThreadCreated","id":"t","project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":1}}]) } else { json!([]) };
        Some(HttpReply { status: "200 OK", ctype: "application/json".into(), extra: String::new(), body: json!({"since":since,"head":1,"items":items,"more":false,"epoch":"E"}).to_string().into_bytes() }) }) });
    (node_extra(tag, false, false, Some(log)).await, calls)
}
struct Rig { b: Node, sync: Arc<FarSync>, link: String, first: Arc<Mutex<First>>, now: Arc<AtomicU64>, clock: Arc<dyn Fn() -> u64 + Send + Sync> }
impl Rig {
    async fn new(tag: &str, a: &Node) -> Rig {
        let b = node(tag, false).await; know(a, &b); know(&b, a);
        let link = link_by_code(&b, a).await;
        let sync = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        let now = Arc::new(AtomicU64::new(0)); let n = now.clone();
        Rig { b, sync, link, first: Default::default(), now, clock: Arc::new(move || n.load(SeqCst)) }
    }
    /// The clock stands at `ms`: one look, and the fetches it started are over.
    async fn at(&self, ms: u64) { self.now.store(ms, SeqCst); for h in look(&self.b.hub, &self.sync, &self.first, &self.clock) { h.await.unwrap() } }
    fn there(&self) -> bool { self.sync.store.has(&format!("{}~t", self.link)) }
}

#[tokio::test] async fn a_machine_linked_without_a_socket_has_its_threads_after_the_grace() {
    let (a, calls) = owner("ff-a1", 0).await; let r = Rig::new("ff-b1", &a).await;
    r.at(0).await; r.at(GRACE - 1).await;
    assert_eq!((calls.load(SeqCst), r.there()), (0, false), "the socket has its few seconds first");
    r.at(GRACE).await;
    assert_eq!((calls.load(SeqCst), r.there()), (1, true));
    for s in 7..700 { r.at(s * 1000).await }
    assert_eq!(calls.load(SeqCst), 1, "fetched once: never asked again here");
}
/// The loop itself on the real clock: linked while it runs, there within seconds (it was up to five minutes).
#[tokio::test] async fn the_running_loop_fetches_a_link_made_later() {
    let (a, calls) = owner("ff-a2", 0).await; let r = Rig::new("ff-b2", &a).await;
    start(&r.b.hub, r.sync.clone());
    for _ in 0..600 { if r.there() { break } tokio::time::sleep(Duration::from_millis(50)).await }
    assert_eq!((r.there(), calls.load(SeqCst)), (true, 1));
}
#[tokio::test] async fn a_first_fetch_that_fails_twice_is_tried_again_after_seconds() {
    let (a, calls) = owner("ff-a3", 2).await; let r = Rig::new("ff-b3", &a).await;
    r.at(0).await; r.at(GRACE).await;
    let second = GRACE + AGAIN[0]; let third = second + AGAIN[1];
    r.at(second - 1).await; assert_eq!(calls.load(SeqCst), 1);
    r.at(second).await; r.at(third - 1).await; assert_eq!((calls.load(SeqCst), r.there()), (2, false));
    r.at(third).await; assert_eq!((calls.load(SeqCst), r.there()), (3, true));
    for s in 14..400 { r.at(s * 1000).await }
    assert_eq!(calls.load(SeqCst), 3);
}
#[tokio::test] async fn nothing_is_asked_when_the_threads_are_there_already() {
    let (a, calls) = owner("ff-a4", 0).await; let r = Rig::new("ff-b4", &a).await;
    r.at(0).await;
    assert!(r.sync.pull(&r.b.hub, &r.link).await); // (the five-minute round, or a gap, was first)
    for s in 0..700 { r.at(s * 1000).await }
    assert_eq!(calls.load(SeqCst), 1);
}
#[test] fn a_machine_that_is_away_is_asked_five_times_and_then_left_to_the_round() {
    let (mut f, mut asked) = (First::default(), vec![]);
    for s in 0..7200 { if f.due(s * 1000, "L", None) { asked.push(s); f.failed(s * 1000, "L") } }
    assert_eq!(asked, [6, 8, 13, 28, 88]);
    f.keep(&[]); // (found again after it was gone: it begins again)
    assert!(!f.due(9_000_000, "L", None)); assert!(f.due(9_000_000 + GRACE, "L", None));
}
#[test] fn a_socket_that_gets_on_is_left_alone_and_one_that_stands_still_is_not() {
    let mut f = First::default();
    // a long history comes over the socket, a little more at each look
    for s in 0..60 { assert!(!f.due(s * 1000, "L", Some(s)), "second {s}") }
    // it stands still: asked, once
    let asked: Vec<u64> = (60..600).filter(|s| f.due(s * 1000, "L", Some(59))).collect();
    assert_eq!(asked.len(), 1); assert!(asked[0] <= 72, "{asked:?}");
}
#[tokio::test] async fn the_plain_road_is_said_once() {
    let (a, _) = owner("ff-a5", 0).await; let r = Rig::new("ff-b5", &a).await;
    r.at(0).await; r.at(GRACE).await;
    assert!(r.sync.plain.lock().unwrap().contains(&r.link), "said by the fetch that came without a socket");
    assert!(!road(&r.sync, &r.link), "and not again");
}
#[tokio::test] async fn it_looks_every_second_only_while_a_link_waits() {
    let (one, three) = (Duration::from_secs(1), Duration::from_secs(3));
    let mut f = First::default(); assert_eq!(f.pause(), three, "no link");
    let mut now = 0;
    for n in 1..=5 {
        assert!(!f.due(now, "L", None)); assert_eq!(f.pause(), one, "waits for fetch {n}");
        now += 100_000; assert!(f.due(now, "L", None)); f.failed(now, "L");
    }
    assert_eq!(f.pause(), three, "after the fifth failure");
    let _ = f.due(now, "M", None); assert_eq!(f.pause(), one, "another link waits");
    f.keep(&[]); assert_eq!(f.pause(), three, "none is the owner's own now");
    // and once the threads are there
    let (a, _) = owner("ff-a6", 0).await; let r = Rig::new("ff-b6", &a).await;
    r.at(0).await; assert_eq!(r.first.lock().unwrap().pause(), one);
    r.at(GRACE).await; r.at(GRACE + 1000).await; assert_eq!((r.there(), r.first.lock().unwrap().pause()), (true, three));
}
