use super::*;
use std::{collections::HashSet, sync::Mutex};

/// Stand-in for the slow requests: notes when each begins and ends, and waits for `open(id)` where the request says `gate`.
#[derive(Default)]
struct Fake { log: Mutex<Vec<String>>, open: Mutex<HashSet<u64>> }
impl Fake {
    fn note(&self, s: String) { self.log.lock().unwrap().push(s) }
    fn log(&self) -> String { self.log.lock().unwrap().join(" ") }
    fn at(&self, s: &str) -> usize {
        let pos = self.log.lock().unwrap().iter().position(|l| l == s);
        pos.unwrap_or_else(|| panic!("no {s} in {}", self.log()))
    }
    fn open(&self, id: u64) { self.open.lock().unwrap().insert(id); }
    async fn gate(&self, id: u64) { while !self.open.lock().unwrap().contains(&id) { tokio::time::sleep(Duration::from_millis(2)).await } }
}
struct Rpc(Arc<Fake>);
impl crate::api::RpcHandler for Rpc {
    fn hears<'a>(&'a self, room: &'a str, thread: &'a str) -> crate::api::Fut<'a, bool> { Box::pin(async move { (room, thread) == ("r1", "member") }) }
    fn methods(&self) -> &'static [&'static str] { &["git.act", "git.revert", "git.status", "git.diff", "review.checks", "review.tick", "review.release", "review.released", "review.bom", "review.code", "boards.list", "mech.list", "kicad.watch", "setting.set", "pdf.page", "thread.new", "files.save", "turn.start", "turn.interrupt", "thread.restore", "editor.kicad.select", "kicad.checks.focus", "editor.kicad.show", "queue.steer", "bots.post", "bots.voice", "swarm.act", "accounts", "accounts.default", "google", "machines.page.act", "alwayson.act", "push.test", "enterprise", "enterprise.act", "mcp.page.act", "settings.backup", "onboard.connect", "onboard.check"] }
    fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a crate::api::Caller, id: &'a Value, _: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let (f, n) = (&self.0, id.as_u64().unwrap()); f.note(format!("{n}+"));
            if p["panic"] == true { panic!("on purpose") }
            if let Some(ms) = p["first_ms"].as_u64() { tokio::time::sleep(Duration::from_millis(ms)).await }
            if p["line"] == true { in_line(); f.note(format!("{n}line")) }
            if p["net"] == true { network().await; f.note(format!("{n}net")) }
            let lock = p["index"].as_str(); if let Some(l) = lock { std::fs::write(l, "").unwrap() } // as git does while it refreshes the index
            if p["gate"] == true { f.gate(n).await }
            if let Some(l) = lock { std::fs::remove_file(l).unwrap() }
            if let Some(d) = p["commit"].as_str() { let said = crate::files::git::act(d, p["action"].as_str().unwrap_or("commit"), "m", "", "").await; f.note(format!("{n}:{said}")) }
            if let Some(ms) = p["ms"].as_u64() { tokio::time::sleep(Duration::from_millis(ms)).await }
            f.note(format!("{n}-")); vec![json!({"t":"reply","id":id,"ok":true,"big":"x".repeat(p["big"].as_u64().unwrap_or(0) as usize)})]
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
    fn drain(&mut self) { let late = self.b.came(); self.take(late) }
    async fn ask(&mut self, id: u64, m: &str, p: Value) { let a = self.b.request(&self.hub, &mut self.c, &json!({"id":id,"m":m,"p":p})).await; self.take(a) }
    /// Asks what must wait, in the loop or beside it: it does not begin until `open` is opened.
    async fn held_by(&mut self, open: u64, id: u64, m: &str, p: Value) {
        let f = self.f.clone(); let begun = format!("{id}+");
        { let ask = self.ask(id, m, p); tokio::pin!(ask); let here = tokio::time::timeout(Duration::from_millis(100), &mut ask).await.is_ok(); assert!(!f.log().contains(&begun), "{m} did not wait: {}", f.log()); f.open(open); if !here { ask.await } }
        for _ in 0..3000 { if self.f.log().contains(&begun) { break } tokio::time::sleep(Duration::from_millis(5)).await }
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
    assert_eq!(of(Write), "git.act git.hunk git.revert project.push thread.restore");
    assert_eq!(of(Side), "onboard.connect");
    assert_eq!(of(Check), "review.checks review.tick review.release");
    assert_eq!(of(Repo), "git.status git.diff git.review history.refs history.resolve history.steps files.git files.list");
    assert_eq!(of(Read), "files.tree review.released files.video pdf.page fab.look mgmt.bom.alts mgmt.bom.recheck project.home thread.btw");
    assert_eq!(of(Files), "files.op");
    assert_eq!(of(Post), "bots.post");
    assert_eq!(of(Line), "turn.interrupt turn.start review.code");
    assert_eq!(of(Show), "editor.kicad.select kicad.checks.focus");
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
    let mut all = t.answers(7).await; all.sort(); assert_eq!(all, (1..=7).collect::<Vec<_>>());
}
/// Review's checks run for seconds to minutes. Whatever the loop runs is answered meanwhile, for the same thread, for a project, and for none.
#[tokio::test] async fn nothing_the_loop_runs_waits_for_the_checks() {
    let mut t = t("beside-checks").await; let th = || json!({"thread":"t1"});
    t.ask(1, "review.checks", json!({"thread":"t1","gate":true})).await; assert!(t.got.is_empty());
    let asks = [("review.bom", th()), ("boards.list", th()), ("mech.list", th()), ("kicad.watch", json!({"kind":"3d","root":"/p"})), ("turn.start", th()), ("files.save", th()), ("setting.set", json!({"key":"k"})), ("thread.new", json!({"project":"p1"})), ("files.save", json!({}))];
    for (i, (m, p)) in asks.iter().enumerate() {
        let id = i as u64 + 2; tokio::time::timeout(Duration::from_secs(10), t.ask(id, m, p.clone())).await.unwrap_or_else(|_| panic!("{m} {p} waits for the checks"));
        assert_eq!(t.got.last(), Some(&(id, true)), "{m} {p}");
    }
    assert!(!t.f.log().contains("1-"), "{}", t.f.log()); t.f.open(1); assert_eq!(*t.answers(asks.len() + 1).await.last().unwrap(), 1);
}
/// Setup's Connect asks the agent's own program who is signed in, and may look at every tool here: seconds, up to a minute. Whatever is not about accounts or setup is
/// answered meanwhile, also behind a commit or a post, which must not wait for it either.
#[tokio::test] async fn only_accounts_and_setup_wait_for_a_sign_in() {
    let mut t = t("beside-connect").await; let th = || json!({"thread":"t1"});
    t.ask(1, "onboard.connect", json!({"provider":"claude","gate":true})).await; assert!(t.got.is_empty());
    let asks = [("turn.start", th()), ("files.save", th()), ("files.save", json!({})), ("setting.set", json!({"key":"k"})), ("thread.new", json!({"project":"p1"})), ("boards.list", th()), ("git.act", th()), ("files.save", th()), ("bots.post", json!({"room":"r1"})), ("swarm.act", json!({"room":"r1"})), ("git.status", th())];
    for (i, (m, p)) in asks.iter().enumerate() {
        let id = i as u64 + 2; tokio::time::timeout(Duration::from_secs(10), t.ask(id, m, p.clone())).await.unwrap_or_else(|_| panic!("{m} {p} waits for the sign-in"));
    }
    let mut got = t.answers(asks.len()).await; got.sort(); assert_eq!(got, (2..asks.len() as u64 + 2).collect::<Vec<_>>());
    assert!(!t.f.log().contains(" 1-"), "{}", t.f.log());
    t.held_by(1, 20, "accounts", json!({"op":"login","thread":"t1"})).await; assert_eq!(t.answers(asks.len() + 2).await[asks.len()..], [1, 20]);
    for (sign_in, id, m) in [(21, 22, "accounts.default"), (23, 24, "onboard.check")] {
        t.ask(sign_in, "onboard.connect", json!({"provider":"codex","gate":true})).await; t.held_by(sign_in, id, m, json!({})).await;
    }
    // a list of the accounts, which every thread opened asks for, comes after it too, and the window goes on
    t.ask(28, "onboard.connect", json!({"gate":true})).await;
    for (id, m, p) in [(29, "accounts", json!({"op":"list","thread":"t2"})), (30, "accounts", json!({"op":"usage"})), (31, "turn.start", json!({"thread":"t2"})), (32, "files.save", json!({}))] {
        tokio::time::timeout(Duration::from_secs(10), t.ask(id, m, p)).await.unwrap_or_else(|_| panic!("the window stands still behind {m}"));
    }
    assert!(!t.f.log().contains("29+") && !t.f.log().contains("30+") && t.f.log().contains("32-"), "{}", t.f.log());
    t.held_by(28, 33, "accounts", json!({"op":"login"})).await; t.answers(asks.len() + 12).await;
    assert!(t.f.at("28-") < t.f.at("29+") && t.f.at("29-") < t.f.at("30+") && t.f.at("30-") < t.f.at("33+"), "{}", t.f.log());
    // a second Connect comes after the first
    t.ask(25, "onboard.connect", json!({"gate":true})).await; t.ask(26, "onboard.connect", json!({})).await; t.ask(27, "files.save", json!({})).await;
    assert!(!t.f.log().contains("26+"), "{}", t.f.log()); t.f.open(25); t.answers(asks.len() + 15).await; assert!(t.f.at("25-") < t.f.at("26+"), "{}", t.f.log());
}
/// A tick writes the checklist the running checks have read: it comes after their report, or that would show it gone. So do the next checks and a release. A commit
/// does not wait for them: the loop waits for a commit, and would stand still behind both.
#[tokio::test] async fn a_tick_and_a_release_come_after_the_checks_and_a_commit_and_the_loop_go_on() {
    let mut t = t("beside-tick").await;
    t.ask(1, "review.checks", json!({"thread":"t1","gate":true})).await;
    t.ask(2, "review.tick", json!({"thread":"t1"})).await; t.ask(3, "review.checks", json!({"thread":"t1"})).await;
    t.ask(4, "review.tick", json!({"thread":"t2"})).await; t.ask(5, "turn.start", json!({"thread":"t1"})).await; t.ask(6, "files.save", json!({})).await;
    let mut free = t.answers(3).await; free.sort(); assert_eq!(free, [4, 5, 6]); assert!(!t.f.log().contains("2+") && !t.f.log().contains("3+"), "{}", t.f.log());
    t.ask(7, "review.release", json!({"thread":"t1"})).await;
    let soon = Duration::from_secs(10); let commit = async { t.ask(8, "git.act", json!({"thread":"t1","action":"commit"})).await; t.ask(9, "turn.start", json!({"thread":"t1"})).await; t.ask(10, "setting.set", json!({})).await };
    tokio::time::timeout(soon, commit).await.expect("the window stands still behind a commit"); assert_eq!(t.answers(6).await[3..], [8, 9, 10]);
    assert!(!t.f.log().contains("7+"), "{}", t.f.log()); t.f.open(1); assert_eq!(t.answers(10).await[6..], [1, 2, 3, 7]);
    assert!(t.f.at("1-") < t.f.at("2+") && t.f.at("2-") < t.f.at("3+") && t.f.at("3-") < t.f.at("7+"), "{}", t.f.log());
}
/// Two boxes ticked while the checks run: each tick reads the checklist and writes it back, so one goes after the other. Both are written when the window has closed.
#[tokio::test] async fn two_ticks_behind_the_checks_go_one_by_one_also_when_the_window_closes() {
    let mut t = t("beside-ticks-closed").await;
    t.ask(1, "review.checks", json!({"thread":"t1","gate":true})).await;
    t.ask(2, "review.tick", json!({"thread":"t1","ms":20})).await; t.ask(3, "review.tick", json!({"thread":"t1"})).await;
    t.hub.detach(t.c.client); drop(t.b); assert_eq!(t.f.log(), "1+"); t.f.open(1);
    for _ in 0..3000 { if t.f.log().contains("3-") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(t.f.log(), "1+ 1- 2+ 2- 3+ 3-");
}
/// The person goes to another thread while the checks run: their report still reaches the window, with its method. (Any other late read is dropped then.)
#[tokio::test] async fn the_checks_report_comes_through_when_another_thread_is_on_show() {
    let mut t = t("beside-checks-away").await; let at = |th: &str| json!({"kind":"thread","id":th});
    t.c.view_id = "v1".into(); t.c.target = at("t1");
    t.ask(1, "review.checks", json!({"thread":"t1","gate":true})).await; t.ask(2, "review.tick", json!({"thread":"t1"})).await; t.ask(3, "git.diff", json!({"thread":"t1","gate":true})).await;
    t.c.target = at("t2"); for id in [1, 3] { t.f.open(id) } t.answers(3).await;
    let reads = crate::session::take_reads(t.c.client, "v1", &at("t2"));
    assert_eq!(reads.iter().map(|r| (r["id"].as_u64().unwrap(), r["method"].as_str().unwrap())).collect::<Vec<_>>(), [(1, "review.checks"), (2, "review.tick")], "{reads:?}");
}
#[tokio::test] async fn reads_of_one_kind_keep_their_order_and_a_commit_waits_for_them() {
    let mut t = t("beside-reads").await;
    t.ask(1, "git.status", json!({"thread":"t1","gate":true})).await; t.ask(2, "git.status", json!({"thread":"t1"})).await;
    t.ask(3, "git.diff", json!({"thread":"t1"})).await; t.ask(4, "git.status", json!({"thread":"t2"})).await;
    let mut free = t.answers(2).await; free.sort(); assert_eq!(free, [3, 4]);
    t.ask(5, "git.act", json!({"thread":"t2","action":"commit"})).await; assert!(!t.f.log().contains("5+"), "git may hold the index");
    t.f.open(1); let got = t.answers(5).await; let at = |id: u64| got.iter().position(|g| *g == id).unwrap();
    assert!(at(1) < at(2), "{got:?}"); assert!(t.f.at("1-") < t.f.at("2+") && t.f.at("1-") < t.f.at("5+") && t.f.at("2-") < t.f.at("5+"), "{}", t.f.log());
    // an answer that is ready at once goes behind a late one the loop has not taken yet
    let mut got = t.got.len(); t.ask(6, "pdf.page", json!({"gate":true})).await; t.f.open(6);
    while !t.f.log().contains("6-") { tokio::time::sleep(Duration::from_millis(2)).await }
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
/// The other way round: a read of another thread that shares the folder does not begin while a commit runs, or it could take the index just as the
/// commit comes to it.
#[tokio::test] async fn a_read_does_not_begin_beside_another_threads_commit() {
    let mut t = t("beside-index2").await; let d = crate::plat::tmp::dir_str("beside-index2-repo"); let index = format!("{d}/.git/index.lock");
    for a in [&["init", "-q"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"]] { assert_eq!(crate::files::git::proc("git", a, &d, &[]).await.code, 0) }
    std::fs::write(format!("{d}/a"), "a").unwrap();
    t.ask(1, "git.act", json!({"thread":"t1","action":"commit","gate":true,"commit":d.as_str()})).await;
    t.ask(2, "git.status", json!({"thread":"t2","gate":true,"index":index})).await;
    for _ in 0..30 { if std::path::Path::new(&index).exists() { break } tokio::time::sleep(Duration::from_millis(10)).await }
    t.f.open(1); t.answers(1).await; t.f.open(2); assert_eq!(t.answers(2).await, [1, 2]);
    let log = t.f.log(); assert!(!log.contains("index.lock") && !log.contains("error"), "{log}"); assert!(t.f.at("1-") < t.f.at("2+"), "{log}");
}
/// Every member of a room is woken before its post is answered. Only what is about rooms and bots waits for that.
#[tokio::test] async fn behind_a_post_the_window_goes_on_and_the_next_post_and_a_pause_wait() {
    let mut t = t("beside-post").await;
    t.ask(1, "bots.post", json!({"room":"r1","gate":true})).await; t.ask(2, "bots.post", json!({"room":"r2","gate":true})).await; assert!(t.got.is_empty());
    t.ask(3, "turn.start", json!({"thread":"t1"})).await; t.ask(4, "files.save", json!({})).await; t.ask(5, "bots.voice", json!({})).await; t.ask(6, "git.act", json!({"thread":"t1"})).await;
    let mut done = t.answers(4).await; done.sort(); assert_eq!(done, [3, 4, 5, 6]); assert!(!t.f.log().contains("2+"), "two posts at once: {}", t.f.log());
    t.f.open(1); t.held_by(2, 7, "swarm.act", json!({"room":"r1","action":"pause"})).await;
    let got = t.answers(7).await; assert_eq!(got[4..], [1, 2, 7]); assert!(t.f.at("1-") < t.f.at("2+"), "{}", t.f.log());
}
/// A member hears the post before what was sent to it after the post. Other threads do not wait for that, nor does a stop of the member.
#[tokio::test] async fn words_to_a_member_come_after_the_post_and_a_stop_goes_at_once() {
    let mut t = t("beside-post-words").await; let to = |th: &str| json!({"thread":th});
    t.ask(1, "bots.post", json!({"room":"r1","gate":true})).await;
    t.ask(2, "turn.start", to("other")).await; t.ask(3, "turn.interrupt", to("member")).await; assert_eq!(t.answers(2).await, [2, 3]);
    t.held_by(1, 4, "turn.start", to("member")).await; t.answers(4).await;
    t.ask(5, "bots.post", json!({"room":"r1","gate":true})).await; t.ask(7, "bots.post", json!({"room":"r2","gate":true})).await;
    t.held_by(5, 6, "queue.steer", to("member")).await; t.answers(6).await; // not behind the post to the other room, which is held still
    t.ask(8, "turn.start", to("member")).await; assert_eq!(*t.answers(7).await.last().unwrap(), 8);
    t.f.open(7); t.answers(8).await;
}
/// As in the loop, which ran a request to its end whatever became of the window.
#[tokio::test] async fn a_window_that_closes_does_not_end_the_waking() {
    let mut t = t("beside-post-closed").await;
    t.ask(1, "bots.post", json!({"room":"r1","gate":true})).await; t.ask(2, "bots.post", json!({"room":"r1"})).await;
    t.hub.detach(t.c.client); drop(t.b); t.f.open(1);
    for _ in 0..3000 { if t.f.log().contains("2-") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(t.f.log(), "1+ 1- 2+ 2-");
}
/// Over a real connection: what is there for the window comes while the members of the room it posted to are still being woken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn news_comes_while_a_rooms_members_are_woken() {
    let t = t("beside-post-news").await; let known = t.hub.clients();
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws?view=1&mobile=1&enc=cbor&token=tok&late=1", t.port)).await.unwrap(); let (mut tx, mut rx) = ws.split();
    let me = loop { if let Some(c) = t.hub.clients().into_iter().find(|c| !known.contains(c)) { break c } tokio::time::sleep(Duration::from_millis(5)).await };
    tx.send(Message::Binary(cbor::encode(&json!({"id":1,"m":"bots.post","p":{"room":"r1","gate":true}})).into())).await.unwrap();
    for _ in 0..3000 { if t.f.log().contains("1+") { break } tokio::time::sleep(Duration::from_millis(10)).await } t.f.at("1+");
    assert!(t.hub.push(me, json!({"t":"chat","n":1})));
    for want in ["chat", "reply"] {
        loop {
            let m = tokio::time::timeout(Duration::from_secs(30), rx.next()).await.unwrap_or_else(|_| panic!("no {want}")).expect("the hub ended the connection").unwrap();
            let Message::Binary(b) = m else { continue }; let v = cbor::decode(&b).unwrap();
            if v["t"] == want { break } assert!(v["t"] != "reply", "answered before every member was woken: {v}");
        }
        t.f.open(1);
    }
}
/// A window on a slow line: 20 late answers of 1 MB and chat meanwhile. It is never dropped, and gets every answer once, in the order asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_window_that_reads_slowly_keeps_its_connection_and_its_answers() {
    let t = t("beside-slow").await; let known = t.hub.clients();
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws?view=1&mobile=1&enc=cbor&token=tok&late=1", t.port)).await.unwrap(); let (mut tx, mut rx) = ws.split();
    let me = tokio::time::timeout(Duration::from_secs(30), async {
        loop { if let Some(c) = t.hub.clients().into_iter().find(|c| !known.contains(c)) { break c } tokio::time::sleep(Duration::from_millis(5)).await }
    }).await.expect("client never attached");
    for id in 1..=20u64 { tx.send(Message::Binary(cbor::encode(&json!({"id":id,"m":"pdf.page","p":{"thread":"t1","gate":true,"big":1 << 20}})).into())).await.unwrap() }
    // Sentinel on another thread: since WS frames are read in order, `21-` proves the loop already read and spawned all 20 gated requests before we open them.
    tx.send(Message::Binary(cbor::encode(&json!({"id":21,"m":"pdf.page","p":{"thread":"t2"}})).into())).await.unwrap();
    for _ in 0..3000 { if t.f.log().contains("21-") { break } tokio::time::sleep(Duration::from_millis(10)).await } t.f.at("21-");
    for id in 1..=20 { t.f.open(id) }
    for _ in 0..3000 { if t.f.log().contains("20-") { break } tokio::time::sleep(Duration::from_millis(10)).await } t.f.at("20-");
    // nothing is read yet; chat goes on
    let mut most = 0; for n in 0..50 { assert!(t.hub.push(me, json!({"t":"chat","n":n})), "dropped before it read anything"); most = most.max(t.hub.outbox_pending(me)); tokio::time::sleep(Duration::from_millis(5)).await }
    assert!(most < 1 << 20, "{most} bytes wait in the outbox");
    let (mut got, mut chat) = (vec![], vec![]);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while got.len() < 20 || chat.len() < 50 {
        let m = tokio::time::timeout_at(deadline, rx.next()).await
            .unwrap_or_else(|_| panic!("timed out waiting for frames: got={} chat={} attached={} outbox={} log={}", got.len(), chat.len(), t.hub.is_attached(me), t.hub.outbox_pending(me), t.f.log()))
            .expect("the hub ended the connection").unwrap();
        let Message::Binary(b) = m else { continue };
        // the decoder takes 512 KiB (a request's most): the filler is taken out first, whole
        let filler = b.windows(5).position(|w| w == [0x7a, 0, 0x10, 0, 0]); let thin = filler.map_or(b.to_vec(), |k| { let end = k + 5 + (1 << 20); assert!(b[k + 5..end].iter().all(|x| *x == b'x')); [&b[..k], &[0x60], &b[end..]].concat() });
        let v = cbor::decode(&thin).unwrap(); if v["t"] == "chat" { chat.push(v["n"].as_u64().unwrap()) }
        if v["t"] == "reply" && v["id"] != 21 { assert!(filler.is_some()); got.push(v["id"].as_u64().unwrap()); tokio::time::sleep(Duration::from_millis(20)).await }
    }
    assert_eq!((got, chat), ((1..=20).collect::<Vec<_>>(), (0..50).collect::<Vec<_>>())); assert!(t.hub.is_attached(me));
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
/// Answers the loop has not taken keep their places, and only the loop takes them: it must not wait for a place, or for a writer, without doing so.
#[tokio::test] async fn the_loop_never_waits_for_an_answer_only_it_can_take() {
    let most = MOST as u64; let soon = Duration::from_secs(60);
    let mut t = t("beside-full").await;
    for i in 1..=most { t.ask(i, "pdf.page", json!({"thread":format!("t{i}"),"gate":true})).await }
    for i in 1..=most { t.f.open(i) } while (1..=most).any(|i| !t.f.log().split(' ').any(|l| l == format!("{i}-"))) { tokio::time::sleep(Duration::from_millis(5)).await }
    tokio::time::timeout(soon, t.ask(most + 1, "pdf.page", json!({"thread":"other"}))).await.expect("no place for the 33rd");
    let mut got = t.answers(most as usize + 1).await; got.sort(); assert_eq!(got, (1..=most + 1).collect::<Vec<_>>());
    // full again, a writer among them: the message behind it, and one more after that
    let from = 100; t.ask(from, "git.act", json!({"thread":"t0","action":"commit","gate":true})).await;
    for i in 1..most { t.ask(from + i, "pdf.page", json!({"thread":format!("t{i}"),"gate":true})).await }
    let f = t.f.clone(); let open = tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(100)).await; for i in 0..most { f.open(from + i) } });
    tokio::time::timeout(soon, t.ask(200, "turn.start", json!({"thread":"t0"}))).await.expect("the message waits for ever");
    tokio::time::timeout(soon, t.ask(201, "git.act", json!({"thread":"t0","action":"commit"}))).await.expect("the commit waits for ever"); open.await.unwrap();
    let all = t.answers(2 * most as usize + 3).await; assert_eq!(all.len(), 2 * most as usize + 3); assert!(t.f.at("100-") < t.f.at("200+"));
}
/// 1,000 requests with random delays: each is answered once, and those that depend on each other run one after the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_thousand_mixed_requests_keep_their_order() {
    let mut t = t("beside-mixed").await; let mut r = 7u64; let mut any = |n: u64| { r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (r >> 33) % n };
    let ms = ["git.status", "git.diff", "git.act", "review.checks", "review.tick", "files.save", "turn.start"]; let mut asked = vec![];
    for id in 1..=1000u64 {
        let (m, th) = (ms[any(7) as usize], any(3)); let push = m == "git.act" && any(2) == 0; asked.push((id, m, th, push));
        t.ask(id, m, json!({"thread":format!("t{th}"),"action":if push {"push"} else {"commit"},"net":push,"ms":any(4)})).await; t.drain();
    }
    let mut got = t.answers(1000).await; let order = got.clone(); got.sort(); assert_eq!(got, (1..=1000).collect::<Vec<_>>());
    let log = t.f.log.lock().unwrap().clone(); let at: std::collections::HashMap<&str, usize> = log.iter().enumerate().map(|(i, l)| (l.as_str(), i)).collect();
    let sent: std::collections::HashMap<u64, usize> = order.iter().enumerate().map(|(i, g)| (*g, i)).collect();
    let in_loop = |m: &str| matches!(m, "files.save" | "turn.start"); let check = |m: &str| matches!(m, "review.checks" | "review.tick");
    for (i, a) in asked.iter().enumerate() { for b in asked[i + 1..].iter() {
        let a_done = at[format!("{}{}", a.0, if a.3 { "+" } else { "-" }).as_str()]; // a push holds back nothing once it began to send
        let b_begun = at[format!("{}+", b.0).as_str()];
        let git = |m: &str| matches!(m, "git.status" | "git.diff"); if a.1 == "git.act" && git(b.1) || git(a.1) && b.1 == "git.act" { assert!(a_done < b_begun, "{a:?} {b:?}") } // whatever their threads
        if a.2 != b.2 { continue }
        if a.1 == b.1 && !a.3 || a.1 == "turn.start" && b.1 == "files.save" || a.1 == "git.act" && (in_loop(b.1) || check(b.1)) || check(a.1) && check(b.1) { assert!(a_done < b_begun, "{a:?} {b:?}") }
        if (a.1 == b.1 && !a.3 || check(a.1) && check(b.1)) && !in_loop(a.1) { assert!(sent[&a.0] < sent[&b.0], "answers of {a:?} {b:?}") }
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
/// A repository with a server beside it. While `hold` is there the server keeps every push; it writes a `+` when one comes and a `-` when it lets it go.
struct Served { d: crate::plat::tmp::TempStr, up: crate::plat::tmp::TempStr }
async fn git(d: &str, a: &[&str]) -> String { let r = crate::files::git::proc("git", a, d, &[]).await; assert_eq!(r.code, 0, "{a:?}: {}", r.out); r.out.trim().to_string() }
async fn served(name: &str) -> Served {
    let (d, up) = (crate::plat::tmp::dir_str(name), crate::plat::tmp::dir_str(&format!("{name}-up"))); let u = up.replace('\\', "/");
    git(&up, &["init", "-q", "--bare", "-b", "main"]).await;
    for a in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["commit", "-q", "--allow-empty", "-m", "0"], &["remote", "add", "origin", &u], &["push", "-q", "-u", "origin", "main"], &["commit", "-q", "--allow-empty", "-m", "1"]] { git(&d, a).await; }
    let hook = format!("{u}/hooks/pre-receive"); std::fs::create_dir_all(format!("{u}/hooks")).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\nprintf + >> '{u}/log'\nwhile [ -f '{u}/hold' ]; do sleep 0.05; done\nprintf - >> '{u}/log'\n")).unwrap();
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap(); }
    std::fs::write(format!("{u}/hold"), "").unwrap();
    Served { d, up }
}
impl Served {
    fn log(&self) -> String { std::fs::read_to_string(format!("{}/log", &*self.up)).unwrap_or_default() }
    async fn came(&self) { for _ in 0..3000 { if self.log().contains('+') { return } tokio::time::sleep(Duration::from_millis(10)).await } panic!("no push came") }
    fn let_go(&self) { std::fs::remove_file(format!("{}/hold", &*self.up)).unwrap() }
    /// Everything is on the server, and no push came while another was there.
    async fn sound(&self) { assert!(!self.log().contains("++"), "two pushes at once: {}", self.log()); assert_eq!(git(&self.d, &["rev-parse", "main"]).await, git(&self.up, &["rev-parse", "main"]).await); }
}
/// Two threads of one folder, one in a worktree and the push after a turn, all while the server keeps the first: the server would refuse the others. Another repository's push and
/// what only commits do not wait for it.
#[tokio::test] async fn pushes_of_one_repository_go_one_after_the_other() {
    let soon = Duration::from_secs(20);
    let mut t = t("beside-pushes").await; let (r, other) = (served("beside-pushes-a").await, served("beside-pushes-b").await); other.let_go();
    let act = |th: &str, a: &str, d: &str| json!({"thread":th,"action":a,"commit":d});
    t.ask(1, "git.act", act("t1", "push", &r.d)).await; r.came().await;
    std::fs::create_dir_all(format!("{}/boards/main", &*r.d)).unwrap(); std::fs::write(format!("{}/boards/main/main.kicad_pcb", &*r.d), "(pcb)").unwrap();
    let d = r.d.to_string(); let auto = tokio::spawn(async move { crate::files::kicad::canonical::commit_design(&d, "", &[], true, false).await });
    for _ in 0..1000 { if git(&r.d, &["rev-list", "--count", "main"]).await == "3" { break } tokio::time::sleep(Duration::from_millis(10)).await }
    std::fs::write(format!("{}/b", &*r.d), "b").unwrap(); t.ask(2, "git.act", act("t2", "commit_push", &r.d)).await;
    t.ask(3, "git.act", act("t3", "push", &other.d)).await;
    std::fs::write(format!("{}/c", &*r.d), "c").unwrap(); t.ask(4, "git.act", act("t4", "commit", &r.d)).await;
    let mut done = tokio::time::timeout(soon, t.answers(2)).await.expect("they wait for the push"); done.sort(); assert_eq!(done, [3, 4], "{}", t.f.log()); other.sound().await;
    let wt = crate::plat::tmp::dir_str("beside-pushes-w"); let w = format!("{}/w", &*wt); git(&r.d, &["worktree", "add", "-q", "-b", "w", &w]).await; t.ask(5, "git.act", act("t5", "push", &w)).await;
    tokio::time::sleep(Duration::from_millis(500)).await; assert_eq!(r.log(), "+", "two pushes at the server at once");
    drop(tokio::time::timeout(soon, crate::files::snapshot::repo_lock(&r.d)).await.expect("the push after a turn holds the snapshots"));
    r.let_go(); t.answers(5).await; let rec = auto.await.unwrap().unwrap();
    assert!(!t.f.log().contains("error"), "{}", t.f.log()); assert_eq!(rec.pushed, "origin/main"); r.sound().await;
}
/// The project page's Push goes behind a thread's push of the same repository, and the window goes on.
#[tokio::test] async fn a_projects_push_goes_behind_a_threads_push() {
    let mut t = t("beside-project-push").await; let r = served("beside-project-push-a").await;
    t.hub.register_rpc(Arc::new(crate::settings::autopush::AutoPushRpc));
    t.hub.commit_many(&[json!({"$":"ProjectCreated","id":"p1","title":"p","root":&*r.d,"at":1700000000})]).await.unwrap();
    t.ask(1, "git.act", json!({"thread":"t1","action":"push","commit":&*r.d})).await; r.came().await; git(&r.d, &["commit", "-q", "--allow-empty", "-m", "2"]).await;
    tokio::time::timeout(Duration::from_secs(20), async { t.ask(2, "project.push", json!({"project":"p1"})).await; t.ask(3, "files.save", json!({"project":"p1"})).await }).await.expect("the window stands still");
    assert_eq!(t.answers(1).await, [3]);
    tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(r.log(), "+", "two pushes at the server at once");
    r.let_go(); let mut got = { t.answers(3).await; t.got.clone() }; got.sort(); assert_eq!(got, [(1, true), (2, true), (3, true)]); assert!(!t.f.log().contains("error"), "{}", t.f.log()); r.sound().await;
}

/// The agent of thread `a` is still being started, and its Stop waits for that: the window goes on, that thread too, and nothing of it comes before the Stop stands in the queue.
#[tokio::test] async fn behind_a_stop_that_waits_the_window_goes_on() {
    let mut t = t("stop-waits").await; let a = json!({"thread":"a"});
    t.ask(1, "turn.interrupt", json!({"thread":"a","line":true,"gate":true})).await;
    t.ask(2, "turn.start", a.clone()).await; t.ask(3, "setting.set", json!({})).await; t.ask(4, "turn.start", json!({"thread":"b"})).await; t.ask(5, "git.status", a).await;
    assert!(t.f.log().starts_with("1+ 1line 2+ 2- 3+ 3- 4+ 4-"), "{}", t.f.log());
    t.f.open(1); let got = t.answers(5).await; assert!(got.contains(&1), "{got:?}");
}
/// The loop has no moment left to wait for answers, and the Stop is slow to begin: a message sent after it still comes after it, one to another thread does not wait.
#[tokio::test] async fn a_message_after_a_stop_is_never_the_one_it_stops() {
    let mut t = t("stop-order").await;
    t.ask(1, "review.checks", json!({"thread":"c","gate":true})).await; t.b.left = Duration::ZERO;
    t.ask(2, "turn.interrupt", json!({"thread":"a","first_ms":80,"line":true,"gate":true})).await; assert!(!t.f.log().contains("2line"), "{}", t.f.log());
    t.ask(3, "turn.start", json!({"thread":"b"})).await; assert!(!t.f.log().contains("2line"), "another thread's waits for nothing: {}", t.f.log());
    t.ask(4, "turn.start", json!({"thread":"a"})).await; for _ in 0..3000 { if t.f.log().contains("4+") { break } tokio::time::sleep(Duration::from_millis(5)).await }
    assert!(t.f.at("2line") < t.f.at("4+"), "{}", t.f.log()); assert!(!t.f.log().contains("2-"));
    // a Stop after a message
    t.ask(5, "turn.interrupt", json!({"thread":"a","line":true})).await; t.f.open(1); t.f.open(2); t.answers(5).await;
    assert!(t.f.at("4-") < t.f.at("5+"), "{}", t.f.log());
}
/// A second message to a thread whose agent is still being started: it stands in the queue, and is answered when the agent takes it. The window goes on, also with that thread:
/// a Stop, a message, the git status. What would change the thread (a model, an effort, a mode, putting it away) waits for the answer, for it is not meant for this message.
#[tokio::test] async fn behind_a_message_that_waits_the_window_goes_on() {
    let mut t = t("message-waits").await; let a = json!({"thread":"a"});
    t.ask(1, "turn.start", json!({"thread":"a","line":true,"gate":true})).await;
    t.ask(2, "turn.start", json!({"thread":"b"})).await; t.ask(3, "setting.set", json!({})).await; t.ask(4, "files.save", json!({"thread":"b"})).await; t.ask(5, "ping", a.clone()).await;
    t.ask(6, "git.status", a.clone()).await; t.ask(7, "turn.interrupt", a.clone()).await; t.ask(8, "turn.start", a.clone()).await;
    let mut got = t.answers(7).await; got.sort(); assert_eq!(got, (2..=8).collect::<Vec<_>>(), "{}", t.f.log());
    t.ask(9, "thread.restore", a.clone()).await; assert!(!t.f.log().contains("9+"), "{}", t.f.log());
    t.held_by(1, 10, "setting.set", a).await; assert_eq!(t.answers(10).await[7..], [1, 9, 10]);
}
/// The loop has no moment left to wait, and the first message is slow to reach the queue: neither the next one nor a Stop gets there before it.
#[tokio::test] async fn messages_and_a_stop_reach_the_queue_in_the_order_asked() {
    let mut t = t("message-order").await;
    t.ask(1, "review.checks", json!({"thread":"c","gate":true})).await; t.b.left = Duration::ZERO;
    for (id, m) in [(2, "turn.start"), (3, "turn.start"), (4, "turn.interrupt"), (5, "turn.start")] { t.ask(id, m, json!({"thread":"a","first_ms":400,"line":true,"gate":true})).await }
    t.ask(6, "turn.start", json!({"thread":"b"})).await; assert!(!t.f.log().contains("2line"), "{}", t.f.log());
    for i in 1..=5 { t.f.open(i) } let mut got = t.answers(6).await; got.sort(); assert_eq!(got, [1, 2, 3, 4, 5, 6]);
    for i in 2..5 { assert!(t.f.at(&format!("{i}line")) < t.f.at(&format!("{}+", i + 1)), "{}", t.f.log()) }
}
/// A post puts messages in the queues of its room's threads as well. It holds until every member has it: the first one in a queue lets nothing go.
#[tokio::test] async fn a_post_holds_until_every_member_has_it() {
    let mut t = t("message-post").await; t.ask(1, "bots.post", json!({"room":"r1","line":true,"gate":true})).await; assert!(t.f.log().contains("1line"));
    t.held_by(1, 2, "bots.post", json!({"room":"r1"})).await; t.answers(2).await;
}
/// The window closes while a message still waits before the queue, here behind a commit of its thread: it is sent all the same, once.
#[tokio::test] async fn a_window_that_closes_still_sends_what_waits_once() {
    let mut t = t("message-closes").await;
    t.ask(1, "git.act", json!({"thread":"a","gate":true})).await; t.ask(2, "turn.start", json!({"thread":"a","line":true})).await; assert!(!t.f.log().contains("2+"), "{}", t.f.log());
    t.hub.detach(t.c.client); drop(t.b); t.f.open(1);
    for _ in 0..3000 { if t.f.log().contains("2-") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    tokio::time::sleep(Duration::from_millis(100)).await; assert_eq!(t.f.log(), "1+ 1- 2+ 2line 2-");
}
/// It waits for a commit of its thread, as it did in the loop, and for nothing that only reads.
#[tokio::test] async fn a_stop_waits_for_what_it_always_waited_for() {
    assert!(waits(Some(Line), Write, false, false) && !waits(Some(Line), Write, false, true));
    for k in [Read, Repo, Side, Check, Post] { assert!(!waits(Some(Line), k, false, false), "{k:?}") }
    let mut t = t("stop-commit").await; let a = json!({"thread":"a"});
    t.ask(1, "git.act", json!({"thread":"a","gate":true})).await; t.ask(2, "turn.interrupt", a).await; tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(!t.f.log().contains("2+"), "{}", t.f.log()); t.f.open(1); t.answers(2).await; assert!(t.f.at("1-") < t.f.at("2+"));
}
#[tokio::test] async fn a_window_that_closes_does_not_end_its_stop() {
    let mut t = t("stop-closes").await; t.ask(1, "turn.interrupt", json!({"thread":"a","first_ms":60,"line":true,"gate":true})).await;
    t.hub.detach(t.c.client); drop(t.b); t.f.open(1);
    for _ in 0..3000 { if t.f.log().contains("1-") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(t.f.log(), "1+ 1line 1-");
}

/// A large folder is copied, or a thread's files are put back: the window goes on, what is about that thread waits, and a message for it is sent when the files are there.
#[tokio::test] async fn behind_a_restore_the_window_goes_on_and_a_message_to_its_thread_waits() {
    let mut t = t("beside-restore").await; let (a, b) = (json!({"thread":"a"}), json!({"thread":"b"}));
    t.ask(1, "thread.restore", json!({"thread":"a","gate":true})).await;
    t.ask(2, "turn.start", b.clone()).await; t.ask(3, "setting.set", b).await; assert!(t.f.log().starts_with("1+ 2+ 2-"), "{}", t.f.log());
    t.held_by(1, 4, "turn.start", a).await; t.answers(4).await; assert!(t.f.at("1-") < t.f.at("4+"));
    assert!(waits(None, Write, false, false) && waits(None, Files, false, false) && !waits(None, Files, false, true));
}
/// Files in their real folders: whatever the window asks behind a save, a rename or a delete finds it done, with no moment left to wait for answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn what_is_read_behind_a_change_of_files_finds_it() {
    let d = crate::plat::tmp::dir("beside-files"); let big = "0123456789abcdef".repeat(60_000); std::fs::create_dir_all(d.join("sub")).unwrap(); std::fs::write(d.join("a.txt"), "old").unwrap();
    for i in 0..400 { std::fs::write(d.join(format!("sub/{i}.txt")), "x").unwrap() }
    let log = format!("{}\n{}\n", json!({"$":"ProjectCreated","id":"p1","title":"x","root":&*d.to_string_lossy(),"at":1}), json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"x","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}));
    let (hub, _) = crate::wire::tests::test_hub("beside-files-hub", &log).await; crate::files::register_for_test(&hub);
    let (mut c, _) = hub.connect(true); let _out = hub.attach(c.client); let mut b = Beside::on(true, None).unwrap(); let mut got = std::collections::BTreeMap::new();
    let _busy = b.places.clone().acquire_owned().await.unwrap(); // something else is unfinished all the time, or the loop takes a new moment to wait for each of these
    let asks = [("files.op", json!({"op":"load","path":"a.txt"})), ("files.op", json!({"op":"save","path":"a.txt","text":big,"base":crate::files::explore::sha(b"old")})), ("files.op", json!({"op":"load","path":"a.txt"})),
        ("files.op", json!({"op":"rename","path":"a.txt","to":"b.txt"})), ("files.op", json!({"op":"load","path":"b.txt"})), ("files.op", json!({"op":"duplicate","path":"sub"})), ("files.tree", json!({"path":"sub copy"})),
        ("files.op", json!({"op":"delete","path":"sub"})), ("files.tree", json!({"path":""})), ("files.tree", json!({"find":true}))];
    for (i, (m, p)) in asks.iter().enumerate() {
        let mut p = p.clone(); p["thread"] = json!("t1"); b.left = Duration::ZERO;
        for f in b.request(&hub, &mut c, &json!({"id":i,"m":m,"p":p})).await { got.insert(f["id"].as_u64().unwrap(), f); }
    }
    for _ in 0..3000 { for f in b.came() { got.insert(f["id"].as_u64().unwrap(), f); } if got.len() == asks.len() { break } tokio::time::sleep(Duration::from_millis(5)).await }
    assert_eq!(got.len(), asks.len()); for (i, f) in &got { assert_eq!(f["ok"], true, "{i} {:?}: {}", asks[*i as usize].0, f.to_string().chars().take(300).collect::<String>()) }
    assert_eq!(got[&0]["result"]["text"], "old"); assert_eq!(got[&2]["result"]["text"], big.as_str(), "the saved file"); assert_eq!(got[&2]["result"]["sha"], got[&1]["result"]["sha"]);
    assert_eq!(got[&4]["result"]["text"], big.as_str(), "under its new name"); assert_eq!(got[&6]["result"]["rows"].as_array().unwrap().len(), 400, "the whole copy");
    for n in [8, 9] { let rows = got[&n]["result"]["rows"].to_string(); assert!(rows.contains("b.txt") && rows.contains("sub copy") && !rows.contains("a.txt") && !rows.contains("\"sub\"") && !rows.contains("sub/"), "{n}: {}", rows.chars().take(600).collect::<String>()) }
}
/// A save goes ahead of another thread's commit and of its own thread's diff, as it did in the loop; only what it was read with comes first.
#[test] fn a_save_waits_for_no_other_threads_git() {
    let old = |k, same, apart| waits(Some(Files), k, same, apart);
    for k in [Read, Repo, Side, Check, Write, Files, Line] { assert!(!old(k, false, true), "{k:?} of another thread") }
    for k in [Read, Repo, Side, Check, Post] { assert!(!old(k, false, false), "{k:?}") }
    assert!(old(Read, true, false) && old(Write, false, false) && old(Files, true, false));
    for new in [Read, Repo, Check, Write, Files, Post, Line] { assert!(waits(Some(new), Files, false, false), "{new:?}") }
    let load = |m, p| kind_of(m, LIST.iter().find(|l| l.0 == m).unwrap().1, &p);
    assert_eq!([load("files.op", json!({"op":"load"})), load("files.op", json!({"op":"save"})), load("files.op", json!({})), load("files.tree", json!({"path":""})), load("files.tree", json!({"find":true}))], [Read, Files, Files, Read, Repo]);
}
#[tokio::test] async fn a_window_that_closes_does_not_end_its_save() {
    let mut t = t("beside-save-closed").await; t.ask(1, "thread.restore", json!({"thread":"a","gate":true})).await; t.ask(2, "git.act", json!({"thread":"a"})).await;
    t.hub.detach(t.c.client); drop(t.b); t.f.open(1);
    for _ in 0..3000 { if t.f.log().contains("2-") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(t.f.log(), "1+ 1- 2+ 2-");
}

/// KiCad is busy and does not answer: the window goes on, a list of accounts too, and what was asked to be shown last is shown last, whichever way it was pressed.
#[tokio::test] async fn behind_a_kicad_that_does_not_answer_the_window_goes_on_and_the_last_show_wins() {
    let mut t = t("beside-show").await; let a = json!({"thread":"a"});
    t.ask(1, "editor.kicad.select", json!({"thread":"a","gate":true})).await;
    t.ask(2, "setting.set", json!({})).await; t.ask(3, "turn.start", a.clone()).await; t.ask(4, "accounts", json!({"op":"list"})).await;
    let got = t.answers(3).await; assert!([2, 3, 4].iter().all(|i| got.contains(i)) && !got.contains(&1), "{got:?}");
    t.b.left = Duration::ZERO;
    t.ask(5, "editor.kicad.select", json!({"thread":"b"})).await; t.ask(6, "kicad.checks.focus", json!({"project":"/x/x.kicad_pro"})).await;
    tokio::time::sleep(Duration::from_millis(60)).await; assert!(!t.f.log().contains("5+") && !t.f.log().contains("6+"), "{}", t.f.log());
    t.held_by(1, 7, "editor.kicad.show", a).await; t.answers(7).await;
    let at = |s| t.f.at(s); assert!(at("1-") < at("5+") && at("5-") < at("6+") && at("6-") < at("7+"), "{}", t.f.log());
}
#[tokio::test] async fn a_window_that_closes_does_not_end_its_shows() {
    let mut t = t("beside-show-closed").await; t.ask(1, "editor.kicad.select", json!({"thread":"a","gate":true})).await; t.ask(2, "kicad.checks.focus", json!({"project":"x"})).await;
    t.hub.detach(t.c.client); drop(t.b); t.f.open(1);
    for _ in 0..3000 { if t.f.log().contains("2-") { break } tokio::time::sleep(Duration::from_millis(10)).await }
    assert_eq!(t.f.log(), "1+ 1- 2+ 2-");
}

/// A review handed to an agent that is still being started is a message: the window goes on, that thread too, and what would change the thread waits for the answer.
#[tokio::test] async fn behind_a_review_that_is_sent_the_window_goes_on() {
    let mut t = t("review-waits").await; let a = json!({"thread":"a"});
    t.ask(1, "review.code", json!({"thread":"a","op":"send","line":true,"gate":true})).await;
    t.ask(2, "turn.start", json!({"thread":"b"})).await; t.ask(3, "setting.set", json!({})).await; t.ask(4, "git.status", a.clone()).await; t.ask(5, "turn.interrupt", a.clone()).await; t.ask(6, "review.code", a.clone()).await;
    let mut got = t.answers(5).await; got.sort(); assert_eq!(got, (2..=6).collect::<Vec<_>>(), "{}", t.f.log());
    t.held_by(1, 7, "setting.set", a).await; t.answers(7).await;
}
/// The loop has no moment left to wait, and a comment is slow to be written (its lines' diff is read): the comments after it, the review they go in, a message and a Stop come after it.
#[tokio::test] async fn comments_messages_and_a_stop_keep_their_order() {
    let mut t = t("review-order").await;
    t.ask(1, "review.checks", json!({"thread":"c","gate":true})).await; t.b.left = Duration::ZERO;
    for (id, m) in [(2, "review.code"), (3, "review.code"), (4, "turn.start"), (5, "review.code"), (6, "turn.interrupt")] { t.ask(id, m, json!({"thread":"a","first_ms":400})).await }
    t.ask(7, "turn.start", json!({"thread":"b"})).await; assert!(!t.f.log().contains("2-"), "another thread's waits for nothing: {}", t.f.log());
    t.f.open(1); t.answers(7).await; for i in 2..6 { assert!(t.f.at(&format!("{i}-")) < t.f.at(&format!("{}+", i + 1)), "{}", t.f.log()) }
}
/// The releases already made are read in a folder that may not answer for 15 seconds.
#[tokio::test] async fn behind_the_releases_the_window_goes_on() {
    let mut t = t("beside-released").await; let a = json!({"thread":"a"});
    t.ask(1, "review.released", json!({"thread":"a","gate":true})).await;
    for (id, m, p) in [(2, "turn.start", a.clone()), (3, "files.save", a.clone()), (4, "setting.set", json!({}))] { tokio::time::timeout(Duration::from_secs(10), t.ask(id, m, p)).await.unwrap_or_else(|_| panic!("{m} waits for the releases")); }
    let mut got = t.answers(3).await; got.sort(); assert_eq!(got, [2, 3, 4]); t.f.open(1); t.answers(4).await;
}
/// The real review: it is written on a thread for the folder's work and in a task of its own, and says from there that it stands in the queue.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_real_review_says_when_it_stands_in_the_queue() {
    let d = crate::plat::tmp::dir("review-queue");
    let held = json!({"$":"ActivityLogged","thread":"t1","act":"c1","tone":"review","kind":"add","at":3,"summary":json!({"id":"c1","a":{"file":"a.txt","kind":"code","side":"new","l0":1,"l1":1},"text":"wider","by":"person","parent":"","held":true}).to_string()});
    let log = format!("{}\n{}\n{held}\n", json!({"$":"ProjectCreated","id":"p1","title":"x","root":&*d.to_string_lossy(),"at":1}), json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"x","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
    let (hub, _) = crate::wire::tests::test_hub("review-queue-hub", &log).await; let f = Arc::<Fake>::default(); hub.register_rpc(Arc::new(crate::files::rv::Rv)); hub.register_rpc(Arc::new(Turn(f.clone())));
    let (mut c, _) = hub.connect(true); let _out = hub.attach(c.client); let mut b = Beside::on(true, None).unwrap();
    let first = b.request(&hub, &mut c, &json!({"id":1,"m":"review.code","p":{"thread":"t1","op":"send"}})).await; assert!(first.is_empty(), "{first:?}");
    // the agent has not taken it yet, and the next message is let through
    let _ = b.request(&hub, &mut c, &json!({"id":2,"m":"turn.start","p":{"thread":"t1","text":"next"}})).await;
    for _ in 0..1500 { if f.log().contains("next+") { break } tokio::time::sleep(Duration::from_millis(5)).await }
    let log = f.log(); assert!(log.contains("wider+") && f.at("wider+") < f.at("next+") && !log.contains("wider-"), "{log}");
    f.open(1); f.open(2); let mut got = vec![]; for _ in 0..3000 { got.extend(b.came()); if got.len() == 2 { break } tokio::time::sleep(Duration::from_millis(5)).await }
    assert!(got.len() == 2 && got.iter().all(|r| r["ok"] == true), "{got:?}"); assert_eq!(got.iter().find(|r| r["id"] == 1).unwrap()["result"]["sent"], json!(["c1"]));
}
/// Stand-in for the thread's agent: it takes a message into the queue at once and answers when `open` says so.
struct Turn(Arc<Fake>);
impl crate::api::RpcHandler for Turn {
    fn methods(&self) -> &'static [&'static str] { &["turn.start"] }
    fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a crate::api::Caller, id: &'a Value, _: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let text = p["text"].as_str().unwrap(); let name = if text.contains("wider") { "wider" } else { text };
            in_line(); self.0.note(format!("{name}+")); self.0.gate(id.as_u64().unwrap()).await; self.0.note(format!("{name}-")); vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}

/// Signing in to Google, to Enterprise or to an MCP server, and Sync now, ask servers that may not answer for 15 or 30 seconds each. The window goes on, also behind the
/// next look at the same page, which comes after it. What takes something away comes after it too, and nothing overtakes that.
#[tokio::test] async fn only_its_own_page_waits_for_a_sign_in_at_a_server() {
    let slow = [("google", json!({"op":"code"}), json!({"op":"view"}), json!({"op":"remove"})), ("google", json!({"op":"signin"}), json!({}), json!({"op":"grant"})),
        ("enterprise", json!({"op":"finish"}), json!({"op":"status"}), json!({"op":"sign_out"})), ("enterprise", json!({"op":"begin"}), json!({"op":"cancel"}), json!({"op":"autolink_unlink"})),
        ("enterprise", json!({"op":"set_token"}), json!({}), json!({"op":"sign_out"})), ("enterprise", json!({"op":"refresh"}), json!({"op":"policy"}), json!({"op":"sign_out"})), ("enterprise", json!({"op":"sync_now"}), json!({"op":"status"}), json!({"op":"sign_out"})),
        ("enterprise.act", json!({"action":"enterprise-login"}), json!({"action":"enterprise-login-cancel"}), json!({"action":"enterprise-logout"})), ("enterprise.act", json!({"action":"enterprise-token"}), json!({"action":"enterprise-refresh"}), json!({"action":"enterprise-logout"})),
        ("mcp.page.act", json!({"action":"mcp-oauth-start"}), json!({"action":"mcp-oauth-cancel"}), json!({"action":"mcp-toggle"})), ("mcp.page.act", json!({"action":"mcp-oauth-reauth"}), json!({"action":"mcp-oauth-cancel"}), json!({"action":"mcp-oauth-disconnect"}))];
    aside_in_its_part("beside-signin", &slow).await;
    let mut t = t("beside-signin-parts").await; t.ask(1, "enterprise", json!({"op":"finish","gate":true})).await; t.held_by(1, 2, "enterprise.act", json!({"action":"enterprise-logout"})).await; t.answers(2).await;
    t.ask(3, "enterprise.act", json!({"action":"enterprise-token","gate":true})).await; t.held_by(3, 4, "settings.backup", json!({"op":"now"})).await; t.answers(4).await;
}
/// For each: what is slow, what the page asks meanwhile, and what the loop runs after it.
async fn aside_in_its_part(name: &str, slow: &[(&str, Value, Value, Value)]) {
    for (i, (m, p, look, takes)) in slow.iter().enumerate() {
        let what = format!("{m} {p}"); let mut t = t(&format!("{name}-{i}")).await; let mut p = p.clone(); p["gate"] = json!(true); t.ask(1, m, p).await;
        let soon = Duration::from_secs(10); let th = || json!({"thread":"t1"});
        for (id, m, p) in [(2, *m, look.clone()), (3, "turn.start", th()), (4, "setting.set", json!({"key":"k"})), (5, "files.save", json!({})), (6, "git.act", th()), (7, "thread.new", json!({"project":"p1"})), (8, "accounts", json!({"op":"list"}))] {
            tokio::time::timeout(soon, t.ask(id, m, p)).await.unwrap_or_else(|_| panic!("the window stands still behind {what}: {m}"));
        }
        let mut got = tokio::time::timeout(soon, t.answers(6)).await.unwrap_or_else(|_| panic!("something waits for {what}: {}", t.f.log())); got.sort(); assert_eq!(got, (3..=8).collect::<Vec<_>>(), "{what}");
        t.held_by(1, 9, m, takes.clone()).await; t.answers(8).await; assert!(t.f.at("1-") < t.f.at("2+") && t.f.at("2-") < t.f.at("9+"), "{what}: {}", t.f.log());
        // it takes something away or gives the use of it: what the window asks next finds that done
        let mut p = takes.clone(); p["gate"] = json!(true); let f = t.f.clone(); { let ask = t.ask(10, m, p); tokio::pin!(ask); assert!(tokio::time::timeout(Duration::from_millis(100), &mut ask).await.is_err(), "{m} {takes} does not run in the loop"); f.open(10); ask.await }
    }
}
/// Pairing asks the other machine, 10 s a call; the always-on machine is deleted or restarted in a minute or two. The window goes on, also when the Machines page is opened again meanwhile.
#[tokio::test] async fn only_the_machines_pages_wait_for_a_machine() {
    let act = |a: &str| json!({"action":a}); let mut slow = vec![];
    for a in ["machine-pair", "machine-introduce", "machine-code"] { slow.push(("machines.page.act", act(a), act("machine-steps-refresh"), act("machine-remove"))) }
    for a in ["alwayson-delete", "alwayson-restart", "alwayson-account", "alwayson-login", "alwayson-check", "alwayson-other-pair", "alwayson-other-pick"] { slow.push(("alwayson.act", act(a), act("alwayson-cancel"), act("alwayson-forget"))) }
    aside_in_its_part("beside-machines", &slow).await;
    let mut t = t("beside-machines-parts").await; t.ask(1, "alwayson.act", json!({"action":"alwayson-delete","gate":true})).await; t.b.left = Duration::ZERO;
    t.ask(2, "machines.page.act", act("machine-pair")).await; t.ask(3, "enterprise", json!({"op":"status"})).await; tokio::time::sleep(Duration::from_millis(60)).await; assert_eq!(t.f.log(), "1+");
    t.held_by(1, 4, "machines.page.act", act("machine-rename")).await; t.answers(4).await; assert!(t.f.at("2-") < t.f.at("3+") && t.f.at("3-") < t.f.at("4+"), "{}", t.f.log());
}
/// The test notification asks the push servers, 10 to 20 s a call. Only the next one waits for it.
#[tokio::test] async fn behind_a_test_notification_the_window_goes_on() {
    let mut t = t("beside-push-test").await; t.ask(1, "push.test", json!({"force":true,"gate":true})).await;
    for (id, m, p) in [(2, "turn.start", json!({"thread":"a"})), (3, "setting.set", json!({})), (4, "files.save", json!({})), (5, "git.act", json!({"thread":"a"})), (6, "enterprise", json!({"op":"status"}))] {
        tokio::time::timeout(Duration::from_secs(10), t.ask(id, m, p)).await.unwrap_or_else(|_| panic!("{m} waits for the test notification"));
    }
    let mut got = t.answers(5).await; got.sort(); assert_eq!(got, [2, 3, 4, 5, 6]); t.held_by(1, 7, "push.test", json!({"force":false})).await; t.answers(7).await;
}
