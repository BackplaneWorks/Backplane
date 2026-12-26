//! The held question for a page's next picture: `GET /bots/<id>/screen.jpg?newer=N&c=<asker>` is answered when the page has a picture that is not number N
//! and that this asker has not been given yet, or with 204 after HOLD. The answer names its number (`X-Shot`) and how long it was held (`X-Held`, ms), so the
//! asker can tell the line's round trip from the wait. A picture is only ever the answer to an open question, always the newest one, so a slow line cannot pile
//! them up; a page at rest sends none. The connection may be kept for the next question, which goes through the whole door again (wire::serve_with: route and
//! credential). Without `newer` and `c`, for a page on a linked computer, or past the bounds here, the route answers as it always did (driver.rs `screen`),
//! without `X-Shot`: the asker then falls back to asking when a `shot` is announced.
use super::{browser::Browser, teach};
use crate::{auth::Req, hub::Hub};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::Duration};
use tokio::{net::TcpStream, sync::watch, time::Instant};

/// Shorter than the window's patience with a silent hub (6 s): a line that died is noticed as soon as it always was.
pub const HOLD: Duration = Duration::from_secs(4);
/// How long a kept connection may wait for its next question.
pub const KEPT_IDLE: Duration = Duration::from_secs(30);
/// An answer that a line does not take in this time is given up (its asker is gone, or as good as).
const WRITE_MAX: Duration = Duration::from_secs(60);
/// The page's lease is renewed this often while a question is held (Browser::watch passes on one a second at most).
const LEASE: Duration = Duration::from_millis(700);
/// Nobody watched the page until this question: its newest picture is a leftover from then, and a new one is being drawn. An asker that shows a picture
/// already gets the leftover only when nothing new came in this time, so that a slow line does not carry an old picture first and the new one after it.
const FRESH: Duration = Duration::from_millis(if cfg!(test) { 3000 } else { 150 }); // the tests hold on a computer of any speed
const PER_ASKER: usize = 2;
const MAX_ASKERS: usize = 64;

#[derive(Default)]
struct Inner { newest: HashMap<String, u64>, /// a page that was not watched: its leftover picture's number, and until when a new one is waited for
    leftover: HashMap<String, (u64, Instant)>, last: u64, askers: HashMap<(String, String), Asker> }
#[derive(Default)]
struct Asker { open: usize, sent: u64 }
pub struct Shots { st: Mutex<Inner>, tick: watch::Sender<u64> }
impl Default for Shots { fn default() -> Self { Shots { st: Mutex::default(), tick: watch::channel(0).0 } } }

#[derive(Debug, PartialEq)]
enum Next { New(u64), Wait, /// only a leftover is there: look again then
    Until(Instant), Gone }
impl Shots {
    fn st(&self) -> std::sync::MutexGuard<'_, Inner> { self.st.lock().unwrap_or_else(|e| e.into_inner()) }
    /// The page has a new picture. The number is the hub's own (the helper counts from 1 again when it restarts) and grows over a restart of the hub too.
    pub fn arrived(&self, page: &str) {
        { let mut st = self.st(); st.last = (st.last + 1).max(crate::hub::now_ms() as u64); let n = st.last;
          if st.newest.len() >= super::browser::MAX_OWNERS && !st.newest.contains_key(page) { st.newest.clear(); st.leftover.clear(); }
          st.newest.insert(page.to_string(), n); st.leftover.remove(page); }
        self.tick.send_modify(|n| *n += 1);
    }
    /// The page was closed: whoever waits for its next picture is told now.
    pub fn gone(&self, page: &str) { { let mut st = self.st(); st.newest.remove(page); st.leftover.remove(page); } self.tick.send_modify(|n| *n += 1); }
    fn known(&self, page: &str) -> bool { self.st().newest.contains_key(page) }
    /// Nobody watched the page until now: what it has is a leftover, for FRESH from the first question on, whoever asks.
    fn unwatched(&self, page: &str) { let mut st = self.st(); if let Some(&n) = st.newest.get(page) { st.leftover.insert(page.to_string(), (n, Instant::now() + FRESH)); } }
    fn next(&self, who: &(String, String), has: u64) -> Next {
        let mut st = self.st();
        let Some(&n) = st.newest.get(&who.0) else { return Next::Gone };
        let sent = st.askers.get(who).map_or(0, |a| a.sent);
        if n == has || n == sent { return Next::Wait }
        if let Some(&(old, until)) = st.leftover.get(&who.0).filter(|_| has != 0) { if old == n && Instant::now() < until { return Next::Until(until) } }
        if let Some(a) = st.askers.get_mut(who) { a.sent = n; }
        Next::New(n)
    }
    fn open(self: &Arc<Self>, who: (String, String)) -> Option<Seat> {
        let mut st = self.st();
        if !st.askers.contains_key(&who) && st.askers.len() >= MAX_ASKERS { return None }
        let a = st.askers.entry(who.clone()).or_default();
        if a.open >= PER_ASKER { return None }
        a.open += 1; drop(st);
        Some(Seat { shots: self.clone(), who })
    }
    #[cfg(test)] pub(crate) fn seats(&self) -> usize { self.st().askers.values().map(|a| a.open).sum() }
}
/// One connection of an asker, for as long as the connection lives.
pub struct Seat { shots: Arc<Shots>, who: (String, String) }
impl Drop for Seat {
    fn drop(&mut self) {
        let mut st = self.shots.st();
        if let Some(a) = st.askers.get_mut(&self.who) { a.open -= 1; if a.open == 0 { st.askers.remove(&self.who); } }
    }
}

/// (page, asker, the number it has) when `req` is a held question for a page of this hub.
fn question(req: &Req) -> Option<(String, String, u64)> {
    if req.method != "GET" { return None }
    let page = super::driver::decode_owner(req.route().strip_prefix("/bots/")?.strip_suffix("/screen.jpg")?);
    let (has, c) = (req.param("newer").parse().ok()?, req.param("c"));
    let plain = !c.is_empty() && c.len() <= 48 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    (plain && !crate::net::far::is(&page) && teach::part_ok(&page, false)).then_some((page, c, has))
}

/// Resolves when the asker hung up (or the line broke). Something sent early is left where it is.
async fn hung_up(s: &TcpStream) {
    if matches!(s.peek(&mut [0u8; 1]).await, Ok(n) if n > 0) { std::future::pending::<()>().await }
}

pub enum Answered { /// not a held question: the route's usual answer
    No, /// answered, and the connection waits for the next request
    Kept, /// answered (or nobody is there any more), and the connection ends
    Closed }

/// Answer `req` when it is a held question. The caller has read the request's head off `s`; `seat` is the connection's.
pub async fn answer(hub: &Arc<Hub>, s: &mut TcpStream, req: &Req, seat: &mut Option<Seat>) -> std::io::Result<Answered> {
    use crate::wire::reply;
    let Some((page, c, has)) = question(req) else { return Ok(Answered::No) };
    let Some(b) = super::browser::get(hub) else { return Ok(Answered::No) };
    if let Err(deny) = crate::wire::media_auth(hub, req) { send(s, &deny).await?; return Ok(Answered::Closed) }
    let who = (page, c);
    if seat.as_ref().is_none_or(|t| t.who != who) { *seat = None; *seat = b.shots.open(who.clone()); }
    if seat.is_none() { return Ok(Answered::No) }
    let asked = Instant::now();
    let got = tokio::select! { g = wait(&b, hub, &who, has) => g, _ = hung_up(s) => return Ok(Answered::Closed) };
    // a credential taken back while the question was open gets no picture
    if let Err(deny) = crate::wire::media_auth(hub, req) { send(s, &deny).await?; return Ok(Answered::Closed) }
    let keep = !req.header("connection").eq_ignore_ascii_case("close");
    let head = |n: u64, held: u128| format!("X-Shot: {n}\r\nX-Held: {held}\r\nCache-Control: private, no-store\r\n{}", crate::files::serve::MEDIA_SECURITY_HEADERS);
    let (out, keep) = match got {
        Got::Picture(n, held, b) => (reply("200 OK", "image/jpeg", &head(n, held), &b, keep), keep),
        Got::Nothing => (reply("204 No Content", "image/jpeg", &head(has, asked.elapsed().as_millis()), &[], keep), keep),
        Got::NoPage => (reply("404 Not Found", "text/plain; charset=utf-8", &format!("Cache-Control: private, no-store\r\n{}", crate::files::serve::MEDIA_SECURITY_HEADERS), b"no screen yet", false), false),
    };
    send(s, &out).await?;
    Ok(if keep { Answered::Kept } else { Answered::Closed })
}
async fn send(s: &mut TcpStream, out: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let _ = s.set_nodelay(true); // the end of a picture must not wait for the line to confirm its beginning
    tokio::time::timeout(WRITE_MAX, s.write_all(out)).await.map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?
}

enum Got { Picture(u64, u128, Vec<u8>), Nothing, NoPage }
async fn wait(b: &Arc<Browser>, hub: &Arc<Hub>, who: &(String, String), has: u64) -> Got {
    let page = &who.0; let start = Instant::now(); let end = start + HOLD;
    let mut tick = b.shots.tick.subscribe();
    if !b.shots.known(page) {
        // the page's first picture since this hub runs: the last file is one (as for a plain request, which also waits briefly for it)
        if super::driver::screen_bytes(hub, page).await.is_none() { return Got::NoPage }
        if !b.shots.known(page) { b.shots.arrived(page); }
    }
    loop {
        if !b.watch(page).await { b.shots.unwatched(page); }
        let mut look = Instant::now() + LEASE;
        match b.shots.next(who, has) {
            Next::New(n) => { let held = start.elapsed().as_millis(); return match super::driver::shot_file(hub, page).await { Some(b) => Got::Picture(n, held, b), None => Got::NoPage } }
            Next::Gone => return Got::NoPage,
            Next::Until(t) => look = look.min(t),
            Next::Wait => {}
        }
        if Instant::now() >= end { return Got::Nothing }
        tokio::select! { _ = tick.changed() => {}, _ = tokio::time::sleep_until(end.min(look)) => {} }
    }
}

#[cfg(test)]
mod tests;
