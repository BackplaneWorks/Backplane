use super::*;
use std::{collections::HashSet, sync::Mutex};

/// Stand-in for the slow requests: notes when each begins and ends, and waits for `open(id)` where the request says `gate`.
#[derive(Default)]
struct Fake { log: Mutex<Vec<String>>, open: Mutex<HashSet<u64>> }
impl Fake {
    fn note(&self, s: String) { self.log.lock().unwrap().push(s) }
    fn log(&self) -> String { self.log.lock().unwrap().join(" ") }
    fn at(&self, s: &str) -> usize { self.log.lock().unwrap().iter().position(|l| l == s).unwrap_or_else(|| panic!("no {s} in {}", self.log())) }
    fn open(&self, id: u64) { self.open.lock().unwrap().insert(id); }
    async fn gate(&self, id: u64) { while !self.open.lock().unwrap().contains(&id) { tokio::time::sleep(Duration::from_millis(2)).await } }
}
struct Rpc(Arc<Fake>);
impl crate::api::RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["git.act", "git.revert", "git.status", "git.diff", "review.checks", "pdf.page", "thread.new", "files.save", "turn.start"] }
    fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a crate::api::Caller, id: &'a Value, _: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let (f, n) = (&self.0, id.as_u64().unwrap()); f.note(format!("{n}+"));
            if p["panic"] == true { panic!("on purpose") }
            if p["net"] == true { network().await; f.note(format!("{n}net")) }
            let lock = p["index"].as_str(); if let Some(l) = lock { std::fs::write(l, "").unwrap() } // as git does while it refreshes the index
            if p["gate"] == true { f.gate(n).await }
            if let Some(l) = lock { std::fs::remove_file(l).unwrap() }
            if let Some(d) = p["commit"].as_str() { let said = crate::files::git::act(d, "commit", "m", "", "").await; f.note(format!("{n}:{said}")) }
            if let Some(ms) = p["ms"].as_u64() { tokio::time::sleep(Duration::from_millis(ms)).await }
            f.note(format!("{n}-")); vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}
/// A window's connection: `ask` is what the loop does with a request.
struct T { hub: hub::TestHub, port: u16, b: Beside, c: Conn, out: hub::Outbox, f: Arc<Fake>, got: Vec<(u64, bool)> }
async fn t(name: &str) -> T {
    let (hub, port) = crate::wire::tests::test_hub(name, "").await; let f = Arc::<Fake>::default(); hub.register_rpc(Arc::new(Rpc(f.clone())));
    let (c, _) = hub.connect(true); let out = hub.attach(c.client);
    T { b: Beside::on(true, None).unwrap(), c, out, f, got: vec![], hub, port }
}
impl T {
    fn take(&mut self, frames: Vec<Value>) { self.got.extend(frames.iter().filter(|f| f["t"] == "reply").map(|f| (f["id"].as_u64().unwrap(), f["ok"] == true))) }
    fn drain(&mut self) { while let Ok(o) = self.out.try_recv() { if let hub::Out::Value(v) = o { self.take(vec![v]) } } }
    async fn ask(&mut self, id: u64, m: &str, p: Value) { let a = self.b.request(&self.hub, &mut self.c, &json!({"id":id,"m":m,"p":p}), &self.out).await; self.take(a) }
    /// Asks what must wait: it is not answered until `id` is opened.
    async fn held_by(&mut self, open: u64, id: u64, m: &str, p: Value) {
        let f = self.f.clone(); let begun = format!("{id}+");
        { let ask = self.ask(id, m, p); tokio::pin!(ask); assert!(tokio::time::timeout(Duration::from_millis(100), &mut ask).await.is_err(), "{m} did not wait"); assert!(!f.log().contains(&begun), "{}", f.log()); f.open(open); ask.await }
        assert!(f.at(&format!("{open}-")) < f.at(&begun), "{}", f.log());
    }
    async fn answers(&mut self, n: usize) -> Vec<u64> {
        for _ in 0..3000 { self.drain(); if self.got.len() >= n { return self.got.iter().map(|g| g.0).collect() } tokio::time::sleep(Duration::from_millis(10)).await }
        panic!("{n} answers did not come: {:?}, {}", self.got, self.f.log())
    }
}

/// A request is added here only after it was read what it writes: everything not named runs in the loop, in the order asked.
#[test] fn the_requests_that_run_beside_the_loop() {
    let of = |k: Kind| LIST.iter().filter(|l| l.1 == k).map(|l| l.0).collect::<Vec<_>>().join(" ");
    assert_eq!(of(Write), "git.act git.hunk git.revert");
    assert_eq!(of(Side), "review.checks onboard.connect");
    assert_eq!(of(Repo), "git.status git.diff git.review history.refs history.resolve history.steps files.git files.list");
    assert_eq!(of(Read), "files.video pdf.page fab.look mgmt.bom.alts mgmt.bom.recheck thread.btw");
    assert!(!LIST.iter().any(|l| always(l.0)));
}
#[test] fn only_a_window_that_says_so_and_a_hub_that_may() {
    assert!(Beside::on(true, None).is_some() && Beside::on(true, Some("1")).is_some());
    assert!(Beside::on(false, None).is_none() && Beside::on(true, Some("0")).is_none());
}
/// The message for a thread that is still being made finds it.
#[tokio::test] async fn a_message_waits_for_its_thread_to_be_made() {
    let mut t = t("beside-made").await; t.f.open(9);
    { let f = t.f.clone(); let ask = t.ask(1, "thread.new", json!({"project":"p1","gate":true})); tokio::pin!(ask); assert!(tokio::time::timeout(Duration::from_millis(100), &mut ask).await.is_err(), "the loop went on"); f.open(1); ask.await }
    t.ask(2, "turn.start", json!({"thread":"t1"})).await;
    assert_eq!((t.f.log().as_str(), t.answers(2).await), ("1+ 1- 2+ 2-", vec![1, 2]));
}
#[tokio::test] async fn what_the_loop_runs_waits_for_a_writer_of_its_thread() {
    let mut t = t("beside-write").await;
    t.ask(1, "git.revert", json!({"thread":"t1","gate":true})).await; assert!(t.got.is_empty());
    // another thread's, keys and the view do not wait
    t.ask(2, "files.save", json!({"thread":"t2"})).await; t.ask(3, "ping", json!({})).await; t.ask(4, "term.input", json!({"thread":"t1"})).await;
    assert_eq!(t.answers(3).await, [2, 3, 4]);
    t.held_by(1, 5, "files.save", json!({"thread":"t1"})).await;
    // one that names no thread waits for every writer, and so does one that names only a project
    t.ask(6, "git.act", json!({"thread":"t1","action":"commit","gate":true})).await; t.held_by(6, 7, "files.save", json!({})).await;
    t.ask(8, "review.checks", json!({"thread":"t1","gate":true})).await; t.held_by(8, 9, "turn.start", json!({"project":"p1"})).await;
    let mut all = t.answers(9).await; all.sort(); assert_eq!(all, (1..=9).collect::<Vec<_>>());
}
#[tokio::test] async fn reads_of_one_kind_keep_their_order_and_a_commit_waits_for_them() {
    let mut t = t("beside-reads").await;
    t.ask(1, "git.status", json!({"thread":"t1","gate":true})).await; t.ask(2, "git.status", json!({"thread":"t1"})).await;
    t.ask(3, "git.diff", json!({"thread":"t1"})).await; t.ask(4, "git.status", json!({"thread":"t2"})).await;
    let mut free = t.answers(2).await; free.sort(); assert_eq!(free, [3, 4]);
    t.ask(5, "git.act", json!({"thread":"t2","action":"commit"})).await; assert!(!t.f.log().contains("5+"), "git may hold the index");
    t.f.open(1); let got = t.answers(5).await; let at = |id: u64| got.iter().position(|g| *g == id).unwrap();
    assert!(at(1) < at(2), "{got:?}"); assert!(t.f.at("1-") < t.f.at("2+") && t.f.at("1-") < t.f.at("5+") && t.f.at("2-") < t.f.at("5+"), "{}", t.f.log());
    // an answer that is ready at once goes behind a late one still in the outbox
    let mut got = t.got.len(); t.ask(6, "pdf.page", json!({"gate":true})).await; t.f.open(6);
    while t.out.is_empty() { tokio::time::sleep(Duration::from_millis(2)).await }
    t.ask(7, "pdf.page", json!({})).await; got += 2; assert_eq!(t.answers(got).await[got - 2..], [6, 7]);
}
/// Two threads share a folder: git reads for one of them and holds the index, the other's commit waits and comes through.
#[tokio::test] async fn a_commit_does_not_meet_the_index_lock_of_another_threads_read() {
    let mut t = t("beside-index").await; let d = crate::plat::tmp::dir_str("beside-index-repo"); let index = format!("{d}/.git/index.lock");
    for a in [&["init", "-q"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"]] { assert_eq!(crate::files::git::proc("git", a, &d, &[]).await.code, 0) }
    std::fs::write(format!("{d}/a"), "a").unwrap();
    // the lock is in the way of a commit that does not wait
    std::fs::write(&index, "").unwrap(); let said = crate::files::git::act(&d, "commit", "m", "", "").await; assert!(said.contains("index.lock"), "{said}"); std::fs::remove_file(&index).unwrap();
    t.ask(1, "git.status", json!({"thread":"t1","gate":true,"index":index})).await;
    for _ in 0..3000 { if std::path::Path::new(&index).exists() { break } tokio::time::sleep(Duration::from_millis(10)).await }
    t.ask(2, "git.act", json!({"thread":"t2","action":"commit","commit":d.as_str()})).await; t.f.open(1); t.answers(2).await;
    let log = t.f.log(); assert!(!log.contains("index.lock") && !log.contains("error"), "{log}");
    assert_eq!(crate::files::git::proc("git", &["log", "--format=%s"], &d, &[]).await.out.trim(), "m");
}
#[tokio::test] async fn a_commit_goes_ahead_of_a_read_that_hangs_but_never_of_a_commit() {
    let mut t = t("beside-hangs").await; t.b.reads = Duration::from_millis(200);
    t.ask(1, "git.status", json!({"thread":"t1","gate":true})).await; t.ask(2, "git.act", json!({"thread":"t1","action":"commit","gate":true})).await;
    for _ in 0..3000 { if t.f.log().contains("2+") { break } tokio::time::sleep(Duration::from_millis(10)).await } t.f.at("2+");
    t.ask(3, "git.act", json!({"thread":"t1","action":"commit"})).await; tokio::time::sleep(Duration::from_millis(600)).await; assert!(!t.f.log().contains("3+"), "two commits at once");
    t.f.open(2); assert_eq!(t.answers(2).await, [2, 3]); t.f.open(1); assert_eq!(t.answers(3).await, [2, 3, 1]);
}
#[tokio::test] async fn nothing_waits_for_a_push_but_the_next_push() {
    let mut t = t("beside-push").await; let push = || json!({"thread":"t1","action":"push","net":true,"gate":true});
    t.ask(1, "git.act", push()).await;
    t.ask(2, "git.act", json!({"thread":"t1","action":"commit"})).await; t.ask(3, "turn.start", json!({"thread":"t1"})).await;
    let mut done = t.answers(2).await; done.sort(); assert_eq!(done, [2, 3]);
    t.ask(4, "git.act", push()).await; t.f.open(4); t.ask(5, "turn.start", json!({"thread":"t1"})).await; assert!(!t.f.log().contains("4net"), "{}", t.f.log());
    t.f.open(1); t.answers(5).await; assert!(t.f.at("1-") < t.f.at("4net"), "{}", t.f.log());
}
#[tokio::test] async fn a_panic_is_answered_and_holds_nothing() {
    let mut t = t("beside-panic").await;
    t.ask(1, "git.act", json!({"thread":"t1","panic":true})).await; t.ask(2, "git.act", json!({"thread":"t1"})).await; t.ask(3, "turn.start", json!({"thread":"t1"})).await;
    let mut got = { t.answers(3).await; t.got.clone() }; got.sort(); assert_eq!(got, [(1, false), (2, true), (3, true)]);
}
#[tokio::test] async fn the_33rd_waits_and_a_window_that_leaves_loses_only_the_answers() {
    let mut t = t("beside-many").await; let most = MOST as u64;
    for i in 1..=most { t.ask(i, "git.diff", json!({"thread":format!("t{i}"),"gate":true})).await } assert!(t.got.is_empty());
    t.held_by(1, most + 1, "git.diff", json!({"thread":"other"})).await; t.answers(2).await;
    let places = t.b.places.clone(); t.hub.detach(t.c.client); drop(t.b);
    for i in 2..=most { t.f.open(i) }
    for _ in 0..3000 { if places.available_permits() == MOST { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(places.available_permits(), MOST, "one is left over"); for i in 2..=most { t.f.at(&format!("{i}-")); }
    assert!(!t.hub.is_attached(t.c.client)); while let Ok(o) = t.out.try_recv() { assert!(!matches!(o, hub::Out::Value(v) if v["t"] == "reply"), "an answer for nobody") }
}
/// 1,000 requests with random delays: each is answered once, and those that depend on each other run one after the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thousand_mixed_requests_keep_their_order() {
    let mut t = t("beside-mixed").await; let mut r = 7u64; let mut any = |n: u64| { r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (r >> 33) % n };
    let ms = ["git.status", "git.diff", "git.act", "review.checks", "files.save", "turn.start"]; let mut asked = vec![];
    for id in 1..=1000u64 {
        let (m, th) = (ms[any(6) as usize], any(3)); let push = m == "git.act" && any(2) == 0; asked.push((id, m, th, push));
        t.ask(id, m, json!({"thread":format!("t{th}"),"action":if push {"push"} else {"commit"},"net":push,"ms":any(4)})).await; t.drain();
    }
    let mut got = t.answers(1000).await; let order = got.clone(); got.sort(); assert_eq!(got, (1..=1000).collect::<Vec<_>>());
    let log = t.f.log.lock().unwrap().clone(); let at: std::collections::HashMap<&str, usize> = log.iter().enumerate().map(|(i, l)| (l.as_str(), i)).collect();
    let sent: std::collections::HashMap<u64, usize> = order.iter().enumerate().map(|(i, g)| (*g, i)).collect();
    let in_loop = |m: &str| matches!(m, "files.save" | "turn.start");
    for (i, a) in asked.iter().enumerate() { for b in asked[i + 1..].iter().filter(|b| b.2 == a.2) {
        let a_done = at[format!("{}{}", a.0, if a.3 { "+" } else { "-" }).as_str()]; // a push holds back nothing once it began to send
        let b_begun = at[format!("{}+", b.0).as_str()];
        if a.1 == b.1 && !a.3 || matches!(a.1, "git.act" | "review.checks") && (in_loop(b.1) || b.1 == "git.act") { assert!(a_done < b_begun, "{a:?} {b:?}") }
        if a.1 == b.1 && !a.3 && !in_loop(a.1) { assert!(sent[&a.0] < sent[&b.0], "answers of {a:?} {b:?}") }
    } }
}
/// Over a real connection: a window that says `late=1` is answered meanwhile, one that does not gets every answer in the order asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn an_older_window_is_answered_in_the_order_asked() {
    let t = t("beside-old").await;
    for (late, first) in [("", 1), ("&late=1", 2)] {
        t.f.open.lock().unwrap().clear();
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws?view=1&mobile=1&enc=cbor&token=tok{late}", t.port)).await.unwrap(); let (mut tx, mut rx) = ws.split();
        for v in [json!({"id":1,"m":"git.status","p":{"thread":"t1","gate":true}}), json!({"id":2,"m":"no.such.method","p":{}})] { tx.send(Message::Binary(cbor::encode(&v).into())).await.unwrap() }
        if first == 1 { tokio::time::sleep(Duration::from_millis(200)).await; t.f.open(1) }
        let mut got = vec![];
        while got.len() < 2 { let Message::Binary(b) = tokio::time::timeout(Duration::from_secs(30), rx.next()).await.expect("no answer").unwrap().unwrap() else { continue }; let v = cbor::decode(&b).unwrap(); if v["t"] == "reply" { got.push(v["id"].as_u64().unwrap()); t.f.open(1) } }
        assert_eq!(got, [first, 3 - first], "late: {late:?}");
    }
}
