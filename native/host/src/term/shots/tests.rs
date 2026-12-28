//! The held question over real connections through the hub's own door, against the stand-in helper.
use super::*;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DEVICE: &str = "0123456789abcdef0123456789abcdef";
struct Reg(std::sync::atomic::AtomicBool);
impl crate::api::Pairing for Reg {
    fn holds(&self, t: &str) -> bool { t == DEVICE && !self.0.load(std::sync::atomic::Ordering::SeqCst) }
    fn resolve(&self, t: &str, _c: u64, _r: &str) -> String { t.into() }
    fn active(&self, _c: u64) -> bool { true }
    fn forget(&self, _c: u64) {}
}
struct NoRoutes; impl crate::api::AuthRoute for NoRoutes { fn handle(&self, _r: &Req, _c: u64) -> Option<crate::api::AuthOutcome> { None } }
struct Door { reg: Arc<Reg>, hub: Arc<Hub>, b: Arc<Browser>, port: u16, dir: crate::plat::tmp::TempDir }
async fn door(name: &str) -> Door {
    let (hub, dir) = super::super::browser::tests::hub_with_helper(name).await;
    let reg = Arc::new(Reg(false.into())); hub.set_pairing(reg.clone(), Arc::new(NoRoutes));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    let h = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); tokio::spawn(crate::wire::serve(h.clone(), s)); } });
    std::fs::create_dir_all(dir.join("shots")).unwrap();
    Door { b: super::super::browser::get(&hub).unwrap(), hub, port, reg, dir }
}
impl Door {
    fn draw(&self, page: &str, pic: &str) { std::fs::write(self.dir.join("shots").join(format!("{page}.jpg")), pic).unwrap(); }
    async fn picture(&self, page: &str, pic: &str) { self.draw(page, pic); self.b.line(&json!({"event":"frame","page":page,"n":1}).to_string()).await; }
    async fn line(&self) -> Line { Line(TcpStream::connect(("127.0.0.1", self.port)).await.unwrap()) }
    async fn seats(&self, n: usize) { for _ in 0..2000 { if self.b.shots.seats() == n { return } tokio::time::sleep(Duration::from_millis(10)).await } panic!("{} connections held, not {n}", self.b.shots.seats()) }
}
struct Line(TcpStream);
#[derive(Debug)] struct Ans { code: u16, n: Option<u64>, held: u64, keep: bool, body: String }
impl Line {
    async fn ask(&mut self, _d: &Door, target: &str, extra: &str) {
        self.0.write_all(format!("GET {target} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\n{extra}\r\n", DEVICE).as_bytes()).await.unwrap();
    }
    async fn newer(&mut self, d: &Door, page: &str, c: &str, n: u64) { self.ask(d, &format!("/bots/{page}/screen.jpg?newer={n}&c={c}"), "").await }
    async fn answer(&mut self) -> Ans {
        let mut head = Vec::new(); while !head.ends_with(b"\r\n\r\n") { head.push(self.0.read_u8().await.expect("an answer")); }
        let head = String::from_utf8(head).unwrap(); let h = |k: &str| head.lines().find_map(|l| l.strip_prefix(k)).map(str::to_string);
        let mut body = vec![0; h("Content-Length: ").map_or(0, |v| v.parse().unwrap())]; self.0.read_exact(&mut body).await.unwrap();
        Ans { code: head[9..12].parse().unwrap(), n: h("X-Shot: ").map(|v| v.parse().unwrap()), held: h("X-Held: ").map_or(0, |v| v.parse().unwrap()), keep: h("Connection: ").as_deref() == Some("keep-alive"), body: String::from_utf8(body).unwrap() }
    }
    async fn silent(&mut self) { assert!(tokio::time::timeout(Duration::from_millis(250), self.0.peek(&mut [0u8; 1])).await.is_err(), "the question is held"); }
    async fn ended(&mut self) { assert_eq!(tokio::time::timeout(Duration::from_secs(20), self.0.read(&mut [0u8; 1])).await.expect("the connection ends").unwrap_or(0), 0); }
}

#[tokio::test] async fn a_question_is_answered_by_the_next_picture_and_two_never_get_the_same_one() {
    let d = door("shots-two").await; d.picture("t1", "one").await;
    let (mut a, mut b) = (d.line().await, d.line().await);
    a.newer(&d, "t1", "w", 0).await; let one = a.answer().await;
    assert_eq!((one.code, one.body.as_str(), one.keep), (200, "one", true)); let n1 = one.n.unwrap();
    // both wait on the picture they have; the next one goes to one of them, the one after it to the other
    a.newer(&d, "t1", "w", n1).await; b.newer(&d, "t1", "w", n1).await; d.seats(2).await; a.silent().await; b.silent().await;
    d.picture("t1", "two").await;
    let (mut x, mut y) = ([0u8; 1], [0u8; 1]); let a_first = tokio::select! { _ = a.0.peek(&mut x) => true, _ = b.0.peek(&mut y) => false };
    let (first, second) = if a_first { (&mut a, &mut b) } else { (&mut b, &mut a) }; second.silent().await; // one answer for one picture
    let two = first.answer().await; assert_eq!(two.body, "two"); assert!(two.n.unwrap() > n1 && two.held >= 200, "{two:?}");
    d.picture("t1", "three").await; let three = second.answer().await; assert_eq!(three.body, "three"); assert!(three.n > two.n);
    // the newest only: pictures made while nobody asked are not queued
    d.picture("t1", "four").await; d.picture("t1", "five").await;
    first.newer(&d, "t1", "w", two.n.unwrap()).await; let five = first.answer().await; assert_eq!(five.body, "five");
    // one that is there is given at once, not at the next look (LEASE); a busy computer gets more than one try
    let (mut n, mut held) = (five.n.unwrap(), vec![five.held]); while held.last().unwrap() >= &200 { assert!(held.len() < 20, "{held:?}"); d.picture("t1", "six").await; first.newer(&d, "t1", "w", n).await; let r = first.answer().await; assert_eq!(r.body, "six"); n = r.n.unwrap(); held.push(r.held); }
    first.newer(&d, "t1", "w", n).await; first.silent().await;
    drop(a); drop(b); d.seats(0).await;
}
/// The asker has picture one; the page drew two while nobody watched it.
async fn come_back(d: &Door, l: &mut Line, page: &str, c: &str) -> u64 {
    d.picture(page, "one").await; l.newer(d, page, c, 0).await; let n = l.answer().await.n.unwrap(); d.picture(page, "two").await;
    d.b.leased_ago(page, Duration::from_millis(2600)).await; n
}
const CAP: u64 = FRESH.as_millis() as u64;
#[tokio::test] async fn who_comes_back_to_a_page_nobody_watched_gets_the_new_picture_and_not_the_leftover_first() {
    let d = door("shots-fresh").await; let (mut a, mut b) = (d.line().await, d.line().await);
    let n = come_back(&d, &mut a, "t1", "w").await;
    // two askers at once: both wait, and one picture answers both
    a.newer(&d, "t1", "w", n).await; b.newer(&d, "t1", "v", n).await; d.seats(2).await; a.silent().await; b.silent().await;
    d.picture("t1", "three").await; let (x, y) = (a.answer().await, b.answer().await); assert_eq!((x.body.as_str(), y.body.as_str()), ("three", "three"));
    // the page is watched now: what is there is given at once
    d.picture("t1", "four").await; a.newer(&d, "t1", "w", x.n.unwrap()).await; let r = a.answer().await; assert!(r.body == "four" && r.held < CAP, "{r:?}");
    d.picture("t1", "five").await; d.b.leased_ago("t1", Duration::from_millis(1500)).await; b.newer(&d, "t1", "v", y.n.unwrap()).await; let r = b.answer().await; assert!(r.body == "five" && r.held < CAP, "leased 1.5 s ago: {r:?}");
}
#[tokio::test] async fn a_page_that_draws_nothing_new_costs_the_cap_once_and_an_asker_without_a_picture_nothing() {
    let d = door("shots-leftover").await; let (mut a, mut b) = (d.line().await, d.line().await);
    let n = come_back(&d, &mut a, "t1", "w").await;
    a.newer(&d, "t1", "w", n).await; d.seats(1).await; a.silent().await;
    b.newer(&d, "t1", "v", 0).await; let r = b.answer().await; assert_eq!(r.body, "two", "no picture yet: what is there"); a.silent().await; // at once, while the other one still waits
    let r = a.answer().await; assert!(r.body == "two" && r.held >= CAP, "{r:?}");
    let mut c = d.line().await; c.newer(&d, "t1", "u", n).await; let r = c.answer().await; assert!(r.body == "two" && r.held < CAP, "the time runs once for all: {r:?}");
}
#[tokio::test] async fn a_page_closed_while_a_new_picture_is_waited_for_is_said_to_be_gone() {
    let d = door("shots-fresh-gone").await; let mut a = d.line().await; let n = come_back(&d, &mut a, "t1", "w").await;
    a.newer(&d, "t1", "w", n).await; d.seats(1).await; a.silent().await; d.b.shots.gone("t1"); assert_eq!(a.answer().await.code, 404); a.ended().await; d.seats(0).await;
}
#[tokio::test] async fn a_picture_lost_with_its_line_is_given_again_to_a_new_asker() {
    let d = door("shots-lost").await; d.picture("t1", "one").await;
    let mut a = d.line().await; a.newer(&d, "t1", "w-0", 0).await; let n = a.answer().await.n.unwrap();
    let mut b = d.line().await; a.newer(&d, "t1", "w-0", n).await; b.newer(&d, "t1", "w-0", n).await; d.seats(2).await;
    d.picture("t1", "last").await; drop(a); drop(b); d.seats(0).await;   // whichever had it, it was never read
    let mut c = d.line().await; c.newer(&d, "t1", "w-1", n).await; assert_eq!(c.answer().await.body, "last");
}
#[tokio::test] async fn a_page_at_rest_costs_an_empty_answer_and_the_hold_is_shorter_than_the_windows_patience() {
    let d = door("shots-rest").await; d.picture("t1", "one").await; let mut a = d.line().await;
    a.newer(&d, "t1", "w", 0).await; let n = a.answer().await.n.unwrap();
    a.newer(&d, "t1", "w", n).await; let r = a.answer().await;
    assert_eq!((r.code, r.body.as_str(), r.n, r.keep), (204, "", Some(n), true)); assert!(r.held >= 3900, "{r:?}");
    assert!(HOLD + Duration::from_secs(2) <= Duration::from_secs(6), "the window gives up on a silent hub after 6 s (PATIENCE in native/gpui/src/viewers/browser_shots.rs)");
}
#[tokio::test] async fn a_closed_page_and_a_line_hung_up_leave_nothing_behind() {
    let d = door("shots-gone").await; d.picture("t1", "one").await; d.picture("t2", "other").await;
    let (mut a, mut b) = (d.line().await, d.line().await);
    a.newer(&d, "t1", "w", 0).await; let n = a.answer().await.n.unwrap(); b.newer(&d, "t2", "w", 0).await; let m = b.answer().await.n.unwrap();
    a.newer(&d, "t1", "w", n).await; b.newer(&d, "t2", "w", m).await; d.seats(2).await;
    let h = d.hub.rpc_for("browser.close").unwrap();
    h.call(&d.hub, &crate::api::Caller { gen: String::new(), client: 1 }, &json!(1), "browser.close", &json!({"thread":"t1"})).await;
    assert_eq!(a.answer().await.code, 404); a.ended().await; d.seats(1).await;
    b.silent().await; drop(b); d.seats(0).await;
}
#[tokio::test] async fn a_plain_request_and_what_is_past_the_bounds_are_answered_as_ever() {
    let d = door("shots-plain").await; d.picture("t1", "one").await;
    for q in ["", "?newer=1", "?c=w", "?newer=x&c=w", "?newer=1&c=a/b", "?newer=0&c="] {
        let mut l = d.line().await; l.ask(&d, &format!("/bots/t1/screen.jpg{q}"), "").await; let a = l.answer().await;
        assert_eq!((a.code, a.body.as_str(), a.n, a.keep), (200, "one", None, false), "{q}"); l.ended().await;
    }
    // a third connection of one asker is not held: it gets the plain answer
    let (mut a, mut b, mut c) = (d.line().await, d.line().await, d.line().await);
    a.newer(&d, "t1", "w", 0).await; let n = a.answer().await.n.unwrap();
    a.newer(&d, "t1", "w", n).await; b.newer(&d, "t1", "w", n).await; d.seats(2).await;
    c.newer(&d, "t1", "w", n).await; let r = c.answer().await; assert_eq!((r.code, r.n, r.keep), (200, None, false));
    // asked to close, it closes
    let mut e = d.line().await; e.ask(&d, "/bots/t1/screen.jpg?newer=0&c=v", "Connection: close\r\n").await; let r = e.answer().await; assert!(r.n.is_some() && !r.keep); e.ended().await;
}
#[tokio::test] async fn every_request_of_a_kept_line_goes_through_the_door() {
    let d = door("shots-door").await; d.picture("t1", "one").await;
    let mut a = d.line().await; a.newer(&d, "t1", "w", 0).await; assert_eq!(a.answer().await.code, 200);
    a.0.write_all(b"GET /bots/t1/screen.jpg?newer=0&c=w HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer nobody\r\n\r\n").await.unwrap();
    assert_eq!(a.answer().await.code, 401); a.ended().await; d.seats(0).await;
    // another route on a kept line is that route
    let mut b = d.line().await; b.newer(&d, "t1", "w", 0).await; assert_eq!(b.answer().await.code, 200);
    b.ask(&d, "/healthz", "").await; let mut out = Vec::new(); b.0.read_to_end(&mut out).await.unwrap(); assert!(String::from_utf8_lossy(&out).contains("application/json"));
}
#[tokio::test] async fn a_credential_taken_back_while_a_question_is_open_gets_no_picture() {
    let d = door("shots-revoked").await; d.picture("t1", "one").await; let mut a = d.line().await;
    a.newer(&d, "t1", "w", 0).await; let n = a.answer().await.n.unwrap(); a.newer(&d, "t1", "w", n).await; a.silent().await;
    d.reg.0.store(true, std::sync::atomic::Ordering::SeqCst); d.picture("t1", "secret").await;
    let r = a.answer().await; assert_eq!(r.code, 401); assert!(!r.body.contains("secret")); a.ended().await;
}
#[tokio::test] async fn a_page_without_an_announced_picture_shows_its_last_file_or_says_there_is_none() {
    let d = door("shots-first").await; d.draw("t2", "old");
    let mut a = d.line().await; a.newer(&d, "t2", "w", 77).await; let r = a.answer().await; assert_eq!((r.code, r.body.as_str()), (200, "old")); assert!(r.n.unwrap() > 77);
    let mut b = d.line().await; b.newer(&d, "b9", "w", 0).await; assert_eq!(b.answer().await.code, 404); b.ended().await;
}
