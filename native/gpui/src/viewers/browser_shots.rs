//! How the Browser page gets the hub's pictures. The window asks "the picture after number N" (`screen.jpg?newer=N&c=<asker>`, native/host/src/term/shots.rs)
//! and the hub answers when there is one. Left alone, the page has one question open at a time, each on a new connection and at the pace it always had; a page
//! at rest costs an empty answer every few seconds. While the person acts on the page, and for ACTING after, questions follow at once on kept connections,
//! and on a far line a second one is open whenever a picture downloads faster than the round trip: it then always has a picture under way, and a thin one,
//! where a second picture would only delay the first, never has two. A question follows when the pane has drawn the picture before it, so a slow window
//! fetches only what it shows. A hub that does not know the question answers as ever (no `X-Shot`), and the page
//! falls back to fetching when a `shot` is announced or after POLL_MS.
use super::browser::{decode_jpeg, parse_response, should_request_open, MAX_JPEG, MIN_SHOT_GAP_MS, POLL_MS};
use crate::pairing::Stream;
use gpui::RenderImage;
use std::{collections::VecDeque, io::{Read, Write}, net::{Shutdown, TcpStream}, sync::{atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}, mpsc, Arc, Condvar, Mutex, MutexGuard}, time::{Duration, Instant}};
#[cfg(test)] use std::sync::atomic::AtomicUsize;

/// A picture comes with its ticket: the pane says `drawn(ticket)` when it is on the screen.
pub(super) type Msg = Result<Option<(Arc<RenderImage>, u64)>, String>;
/// How long after the person's last scroll, key, click or drag the page still counts as being used.
const ACTING: Duration = Duration::from_secs(10);
/// A silent hub is an error after this; longer than the hub holds a question (4 s).
const PATIENCE: Duration = Duration::from_secs(6);
const SAMPLES: usize = 5;
/// A round trip shorter than this (pictures come 33 ms apart) needs no second question: it would bring a picture on top of the one being drawn.
const FAR: Duration = Duration::from_millis(15);

/// Monotonic time and timed condvar waits: production uses `RealClock`, tests can inject a controlled clock on the exact same code path.
trait Clock: Send + Sync {
    fn now(&self) -> Duration;
    fn wait_dur(&self, dur: Duration) -> Duration { dur }
    fn on_wait_timeout(&self, _deadline: Duration) {}
}
fn wait_cv<'a, T>(clock: &dyn Clock, cv: &Condvar, guard: MutexGuard<'a, T>, dur: Duration) -> MutexGuard<'a, T> {
    if dur.is_zero() { return guard }
    let deadline = clock.now() + dur;
    let (g, res) = cv.wait_timeout(guard, clock.wait_dur(dur)).unwrap_or_else(|e| e.into_inner());
    if res.timed_out() && clock.now() < deadline { clock.on_wait_timeout(deadline); }
    g
}
struct RealClock(Instant);
impl RealClock { fn new() -> Self { Self(Instant::now()) } }
impl Clock for RealClock {
    fn now(&self) -> Duration { self.0.elapsed() }
}

/// What the page and its fetching threads share.
pub(super) struct Asks {
    st: Mutex<St>, more: Condvar,
    /// the open connections, so that a covered or closed page can end its questions at once
    lines: Mutex<[Option<TcpStream>; 2]>,
    /// counts every time the questions were ended together; part of the asker's name, so the hub gives a picture that was lost on the way again
    cut: AtomicU64,
    acted: Mutex<Option<Duration>>,
    /// tickets: the last one given out, the newest one drawn. A lock of its own: the window's thread takes it, and nobody waits for the window while holding it
    pace: Mutex<(u64, u64)>, painted: Condvar,
    clock: Arc<dyn Clock>,
    #[cfg(test)] waiting: AtomicUsize,
}
impl Default for Asks {
    fn default() -> Self { Self::with_clock_raw(Arc::new(RealClock::new())) }
}
impl Asks {
    fn with_clock_raw(clock: Arc<dyn Clock>) -> Self {
        Self {
            st: Default::default(), more: Condvar::new(), lines: Default::default(), cut: AtomicU64::new(0),
            acted: Default::default(), pace: Default::default(), painted: Condvar::new(), clock,
            #[cfg(test)] waiting: AtomicUsize::new(0),
        }
    }
}
#[derive(Default)]
struct St { /// the number of the newest picture shown, and the `cut` it belongs to
    shown: u64, of: u64, hash: u64, downs: VecDeque<Duration>, trips: VecDeque<Duration>, second: bool, second_after: Option<Duration> }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
fn fnv(bytes: &[u8]) -> u64 { bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)) }

impl St {
    /// A picture downloads faster than the round trip of a far line: there is room for a second one on its way.
    fn quick(&self) -> bool {
        let mut d: Vec<Duration> = self.downs.iter().copied().collect(); d.sort();
        matches!((d.get(d.len() / 2), self.trips.iter().min()), (Some(d), Some(t)) if d < t && *t >= FAR)
    }
    fn sample(&mut self, down: Option<Duration>, trip: Duration) {
        if let Some(d) = down { self.downs.push_back(d); if self.downs.len() > SAMPLES { self.downs.pop_front(); } }
        self.trips.push_back(trip); if self.trips.len() > SAMPLES { self.trips.pop_front(); }
    }
}
impl Asks {
    /// The person did something on the page.
    pub(super) fn act(&self) { *lock(&self.acted) = Some(self.clock.now()); }
    fn acting(&self) -> bool { lock(&self.acted).is_some_and(|t| self.clock.now().saturating_sub(t) < ACTING) }
    /// End every open question now. Never blocks: called from the window's thread.
    pub(super) fn end(&self) {
        self.cut.fetch_add(1, SeqCst);
        for s in lock(&self.lines).iter_mut().filter_map(Option::take) { let _ = s.shutdown(Shutdown::Both); }
        self.more.notify_all();
        drop(lock(&self.pace)); self.painted.notify_all(); // the lock: a thread between its look and its wait hears it too
    }
    /// Whether the pane still has to say that this ticket is drawn.
    pub(super) fn undrawn(&self, ticket: u64) -> bool { lock(&self.pace).1 < ticket }
    /// The pane drew the picture with this ticket; every one before it was drawn or replaced.
    pub(super) fn drawn(&self, ticket: u64) { let mut p = lock(&self.pace); if ticket > p.1 { p.1 = ticket; drop(p); self.painted.notify_all(); } }
    #[cfg(test)] fn open(&self) -> usize { lock(&self.lines).iter().flatten().count() }
}

/// One connection to the hub. The page can end it from outside while it lives.
struct Line { s: Stream, slot: usize, asks: Arc<Asks>, used: bool }
impl Drop for Line { fn drop(&mut self) { if let Some(s) = lock(&self.asks.lines)[self.slot].take() { let _ = s.shutdown(Shutdown::Both); } } }
struct Answer { code: u16, body: Vec<u8>, /// (picture number, round trip) from a hub that knows the question
    shot: Option<(u64, Duration)>, down: Duration, keep: bool }

struct Asker { base: String, token: String, owner: String, name: String, stop: Arc<AtomicBool>, vis: Arc<AtomicBool>, asks: Arc<Asks>, tx: async_channel::Sender<Msg> }
impl Asker {
    fn wanted(&self) -> bool { !self.stop.load(SeqCst) && self.vis.load(SeqCst) }
    fn has(&self) -> u64 { lock(&self.asks.st).shown }
    fn addr(&self) -> (String, bool) {
        // the address is the scheme and authority only: with the path in, `host_port` sees no port and dials "host:port/bots/x/screen.jpg:80"
        let (scheme, rest) = self.base.split_once("://").unwrap_or(("", &self.base));
        crate::pairing::host_port(&format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest)))
    }
    fn dial(&self, slot: usize, cut: u64) -> Result<Line, String> {
        let (addr, tls) = self.addr();
        let s = crate::pairing::open(&addr, tls).map_err(|e| e.to_string())?; s.set_timeouts(PATIENCE).map_err(|e| e.to_string())?;
        let raw = match &s { Stream::Plain(s) => s.try_clone(), Stream::Tls(t) => t.sock.try_clone() }.map_err(|e| e.to_string())?;
        lock(&self.asks.lines)[slot] = Some(raw);
        let line = Line { s, slot, asks: self.asks.clone(), used: false };
        // ended while it dialled: `end` could not see this connection
        if self.asks.cut.load(SeqCst) != cut || !self.wanted() { return Err("ended".into()) } // i18n-ok: never shown
        Ok(line)
    }
    /// Ask for the picture after number `has` and wait for the answer.
    fn ask(&self, line: &mut Line, has: u64, cut: u64, keep: bool) -> Result<Answer, String> {
        let path = format!("/bots/{}/screen.jpg?newer={has}&c={}-{cut}", crate::screens::attach::enc(&self.owner), self.name);
        let at = self.base.split_once("://").map_or(self.base.as_str(), |(_, r)| r).split_once('/').map_or(String::new(), |(_, p)| format!("/{}", p.trim_end_matches('/')));
        let at = at.trim_end_matches('/');
        let asked = self.asks.clock.now(); line.used = true;
        /* i18n-ok: an HTTP request */ line.s.write_all(format!("GET {at}{path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: {}\r\n\r\n", self.addr().0, self.token, if keep { "keep-alive" } else { "close" }).as_bytes()).map_err(|e| e.to_string())?;
        read_answer(&mut line.s, asked, self.asks.clock.as_ref())
    }
    /// Show an answer's picture unless a newer one is shown already. Ok: its ticket, 0 when there is nothing to draw. Err: the page is gone.
    fn show(&self, n: Option<u64>, cut: u64, body: &[u8], recovered: bool) -> Result<u64, ()> {
        let stale = |st: &St| n.is_some_and(|n| cut != self.asks.cut.load(SeqCst) || (st.of == cut && n <= st.shown));
        let hash = fnv(body);
        if stale(&lock(&self.asks.st)) { return Ok(0) }
        let same = lock(&self.asks.st).hash == hash;
        /* i18n-ok: the status is kept in English (the e2e report reads it) and drawn through trs */ let msg = if same { recovered.then_some(Ok(None)) } else { Some(decode_jpeg(body).map(|i| Some((i, 0))).ok_or_else(|| "frame is not a JPEG".to_string())) };
        // decoded outside the lock; checked again and sent inside it, so two threads can never put an older picture after a newer one
        let mut st = lock(&self.asks.st);
        if stale(&st) { return Ok(0) }
        if let Some(n) = n { (st.shown, st.of) = (n, cut); }
        st.hash = hash;
        // waits when the window is behind (it draws the two it has): a picture is never thrown away, the last one least of all
        let (msg, ticket) = match msg { Some(Ok(Some((i, _)))) => { let mut p = lock(&self.asks.pace); p.0 += 1; (Some(Ok(Some((i, p.0)))), p.0) } m => (m, 0) };
        match msg { Some(m) => self.tx.send_blocking(m).map(|_| ticket).map_err(|_| ()), None => Ok(ticket) }
    }
    /// While the person acts: wait until the pane has drawn the picture. Replaced by a newer one before it was drawn: the other question's picture came
    /// too close, and both wait for the same draw. This one then waits as long again, or their pictures would come in pairs from now on and half
    /// of them would never be seen. A window that draws nothing (hidden, stuck) gives up the wait
    /// after POLL_MS, so each question goes out about once in that time and none hangs.
    fn until_drawn(&self, ticket: u64, cut: u64) {
        if ticket == 0 { return }
        let from = self.asks.clock.now(); let mut end = from + Duration::from_millis(POLL_MS); let mut p = lock(&self.asks.pace); let mut apart = false;
        #[cfg(test)] struct WaitingGuard<'a>(&'a AtomicUsize);
        #[cfg(test)] impl Drop for WaitingGuard<'_> { fn drop(&mut self) { self.0.fetch_sub(1, SeqCst); } }
        #[cfg(test)] let mut _waiting_guard: Option<WaitingGuard<'_>> = None;
        while (apart || p.1 < ticket) && self.wanted() && self.asks.cut.load(SeqCst) == cut {
            let Some(left) = end.checked_sub(self.asks.clock.now()).filter(|d| !d.is_zero()) else { return };
            #[cfg(test)] if _waiting_guard.is_none() { self.asks.waiting.fetch_add(1, SeqCst); _waiting_guard = Some(WaitingGuard(&self.asks.waiting)); }
            p = wait_cv(self.asks.clock.as_ref(), &self.asks.painted, p, left);
            let now = self.asks.clock.now();
            if !apart && p.1 > ticket { apart = true; end = end.min(now + now.saturating_sub(from)); }
        }
    }
    fn sample(&self, a: &Answer) { if let Some((_, trip)) = a.shot { lock(&self.asks.st).sample((a.code == 200).then_some(a.down), trip); self.asks.more.notify_all(); } }
}

/// The hub's answer up to the end its Content-Length names, else up to the end of the connection.
fn read_answer(s: &mut Stream, asked: Duration, clock: &dyn Clock) -> Result<Answer, String> {
    let (mut raw, mut buf, mut first, mut last) = (Vec::new(), vec![0u8; 64 << 10], None::<Duration>, None::<Duration>);
    let mut end: Option<(usize, usize)> = None; // (where the body starts, how long it is)
    loop {
        if end.is_some_and(|(at, len)| raw.len() >= at + len) { break }
        if raw.len() as u64 > MAX_JPEG + 8192 { return Err("the answer is too large".into()) } // i18n-ok: a protocol diagnostic
        let n = match s.read(&mut buf) { Ok(n) => n, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) if end.is_none() && raw.windows(4).any(|w| w == b"\r\n\r\n") => 0,
            Err(_) => return Err("no answer".into()) }; // i18n-ok: a protocol diagnostic
        if n == 0 { if end.is_some() || raw.is_empty() { return Err("no answer".into()) } break } // i18n-ok: a protocol diagnostic
        let t = clock.now(); first.get_or_insert(t); last = Some(t); raw.extend_from_slice(&buf[..n]);
        if end.is_none() { if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..at]).into_owned();
            end = if head.split_whitespace().nth(1) == Some("204") { Some((at + 4, 0)) } else { header(&head, "content-length").and_then(|v| v.parse().ok()).map(|len| (at + 4, len)) };
        } }
    }
    let down = match (first, last) { (Some(a), Some(b)) => b.saturating_sub(a), _ => Duration::ZERO };
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(raw.len()); let head = String::from_utf8_lossy(&raw[..at]).into_owned();
    let (code, body) = parse_response(&raw)?;
    let num = |k: &str| header(&head, k).and_then(|v| v.parse::<u64>().ok());
    // the round trip is the wait for the first byte without the time the hub held the question: it holds for any tunnel or proxy between
    let shot = num("x-shot").map(|n| (n, first.map_or(Duration::ZERO, |t| t.saturating_sub(asked)).saturating_sub(Duration::from_millis(num("x-held").unwrap_or(0)))));
    let keep = end.is_some() && header(&head, "connection").is_none_or(|v| !v.eq_ignore_ascii_case("close"));
    Ok(Answer { code, body, shot, down, keep })
}
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> { head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())) }

/// The second question: open while the person acts and the line has room for it. Ends with the acting, with the page, or when the questions are ended.
fn second(a: Arc<Asker>, cut: u64) {
    let mut line: Option<Line> = None;
    let on = |a: &Asker| a.wanted() && a.asks.acting() && a.asks.cut.load(SeqCst) == cut;
    while on(&a) {
        { let st = lock(&a.asks.st); if !st.quick() { drop(wait_cv(a.asks.clock.as_ref(), &a.asks.more, st, Duration::from_millis(250))); continue } }
        let got = match line.take() { Some(l) => Ok(l), None => a.dial(1, cut) }.and_then(|mut l| { let r = a.ask(&mut l, a.has(), cut, true)?; Ok((l, r)) });
        match got {
            Ok((l, r)) if r.shot.is_some() && matches!(r.code, 200 | 204) => {
                a.sample(&r);
                if r.keep { line = Some(l); }
                if r.code == 200 { match a.show(r.shot.map(|s| s.0), cut, &r.body, false) { Ok(t) => a.until_drawn(t, cut), Err(()) => break } }
            }
            // the page is closed, the hub has no seat for it, or the line broke: the first question says what is wrong, and is asked anew, as the picture this
            // one was to bring may be lost
            _ => { if on(&a) { lock(&a.asks.st).second_after = Some(a.asks.clock.now() + ACTING); a.asks.end(); } break }
        }
    }
    drop(line); // before the place is free: the next second question has the same slot
    lock(&a.asks.st).second = false;
}

pub(super) fn spawn_poller(base: String, owner: String, token: String, hub_open: tokio::sync::mpsc::Sender<crate::hub::Command>, stop: Arc<AtomicBool>, vis: Arc<AtomicBool>, wake_rx: mpsc::Receiver<()>, asks: Arc<Asks>, tx: async_channel::Sender<Msg>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let name = format!("{started:x}-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, SeqCst));
    let a = Arc::new(Asker { base, token, owner, name, stop, vis, asks, tx });
    std::thread::Builder::new().name("browser-frames".into()).spawn(move || first(a, hub_open, wake_rx)).ok();
}

/// The first question, always open while the page is shown; it also says what is wrong and asks the hub to open a page that is not there.
fn first(a: Arc<Asker>, hub_open: tokio::sync::mpsc::Sender<crate::hub::Command>, wake_rx: mpsc::Receiver<()>) {
    let (mut failing, mut disconnected, mut knows) = (false, false, false); let mut opened: Option<Instant> = None; let mut line: Option<Line> = None;
    while !a.stop.load(SeqCst) {
        if !a.vis.load(SeqCst) { line = None; let _ = wake_rx.recv_timeout(Duration::from_millis(POLL_MS)); continue } // another tab is shown: no requests
        let fetch_at = Instant::now(); let cut = a.asks.cut.load(SeqCst);
        let acting = knows && a.asks.acting(); if !acting { line = None; }
        let reused = line.as_ref().is_some_and(|l| l.used);
        let got = match line.take() { Some(l) => Ok(l), None => a.dial(0, cut) }.and_then(|mut l| { let r = a.ask(&mut l, a.has(), cut, acting)?; Ok((l, r)) });
        if got.is_err() {
            if a.asks.cut.load(SeqCst) != cut { continue } // ended by the page or by the second question, not by the hub
            a.asks.end(); // a picture may be lost on the way: a new asker's name gets it again
            if reused { continue } // a kept connection may have ended at rest; a new one tells
        }
        let (mut held, mut ticket) = (false, 0); // the answer was the hub's to a held question: the next one can follow without waiting for news
        let out = match got {
            Ok((l, r)) if r.code == 200 || (r.code == 204 && r.shot.is_some()) => {
                (disconnected, held, knows) = (false, r.shot.is_some(), r.shot.is_some()); a.sample(&r);
                if r.keep && acting { line = Some(l); }
                let ok = if r.code == 200 { a.show(r.shot.map(|s| s.0), cut, &r.body, failing) } else if failing { a.tx.send_blocking(Ok(None)).map(|_| 0).map_err(|_| ()) } else { Ok(0) };
                match ok { Ok(t) => ticket = t, Err(()) => return }
                failing = false; None
            }
            Ok((_, r)) if r.code == 404 => {
                // no page exists for this owner yet: ask the hub to open one (at most every 5 s, or immediately after a hub reconnect), its first frame follows
                let now = Instant::now();
                if should_request_open(disconnected, opened, now) {
                    disconnected = false; opened = Some(now);
                    let _ = hub_open.try_send(crate::hub::Command::Rpc("bots.browser".into(), crate::screens::settings::Secret(serde_json::json!({"bot": a.owner, "op": "open"})), "browser"));
                }
                /* i18n-ok: compared in browser.rs, drawn through trs */ Some("Opening the browser…".to_string())
            }
            /* i18n-ok: drawn through trs */ Ok((_, r)) if matches!(r.code, 502 | 503 | 504) => { disconnected = true; Some("Remote hub offline — reconnecting… Controls paused.".into()) }
            /* i18n-ok: drawn through trs */ Ok((_, r)) => { disconnected = true; Some(format!("hub answered {}", r.code)) }
            /* i18n-ok: drawn through trs */ Err(e) => { disconnected = true; Some(format!("hub unreachable: {e}")) }
        };
        if let Some(e) = out { failing = true; if a.tx.try_send(Err(e)).is_err() && a.tx.is_closed() { return } }
        if held && a.asks.acting() {
            let mut st = lock(&a.asks.st);
            if st.quick() && !st.second && st.second_after.is_none_or(|t| t <= a.asks.clock.now()) {
                st.second = true; let (b, cut) = (a.clone(), a.asks.cut.load(SeqCst));
                if std::thread::Builder::new().name("browser-frames-2".into()).spawn(move || second(b, cut)).is_err() { st.second = false; }
            }
            drop(st); a.until_drawn(ticket, cut);
            continue
        }
        if held || wake_rx.recv_timeout(Duration::from_millis(POLL_MS)).is_ok() {
            while wake_rx.try_recv().is_ok() {}
            if a.stop.load(SeqCst) { break }
            if let Some(rem) = Duration::from_millis(MIN_SHOT_GAP_MS).checked_sub(fetch_at.elapsed()) { std::thread::sleep(rem); }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Against a stand-in hub on a real socket. A picture's number is its width, so what arrives says which one it is.
    use super::{super::browser_sight::Sight, lock, spawn_poller, Asks, Clock, Msg, RealClock, St, FAR};
    use std::{collections::HashMap, io::{Read, Write}, net::{TcpListener, TcpStream}, sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst}, Arc, Condvar, Mutex}, time::{Duration, Instant}};

    /// Controlled clock for deterministic tests: `advance` updates fake time and wakes any thread waiting inside `painted` or `more`
    /// by briefly acquiring each mutex before `notify_all`, eliminating lost wakeups with zero real sleeps.
    struct FakeClock {
        now: Mutex<Duration>,
        now_calls: Mutex<usize>,
        now_cv: Condvar,
        wakers: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
    }
    impl FakeClock {
        fn new() -> Arc<Self> {
            Arc::new(Self { now: Mutex::new(Duration::ZERO), now_calls: Mutex::new(0), now_cv: Condvar::new(), wakers: Mutex::new(Vec::new()) })
        }
        fn on_advance(&self, f: impl Fn() + Send + Sync + 'static) { lock(&self.wakers).push(Box::new(f)); }
        fn advance(&self, d: Duration) {
            *lock(&self.now) += d;
            for w in lock(&self.wakers).iter() { w(); }
        }
        fn calls(&self) -> usize { *lock(&self.now_calls) }
        fn wait_call_past(&self, prev: usize) {
            let mut g = lock(&self.now_calls);
            let deadline = Instant::now() + Duration::from_secs(10);
            while *g <= prev {
                let left = deadline.checked_duration_since(Instant::now()).expect("FakeClock::wait_call_past hung for 10s waiting for client first read");
                g = self.now_cv.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }
    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            let t = *lock(&self.now);
            let mut c = lock(&self.now_calls);
            *c += 1;
            self.now_cv.notify_all();
            t
        }
        fn wait_dur(&self, _dur: Duration) -> Duration { Duration::from_secs(10) }
        fn on_wait_timeout(&self, deadline: Duration) {
            panic!("FakeClock::wait hung for 10s without advance or notify (now {:?}, target {:?})", *lock(&self.now), deadline);
        }
    }

    #[derive(Default)]
    struct Hub { n: AtomicU64, open: AtomicUsize, /// connections that have had a second question
        kept: AtomicUsize, asking: AtomicUsize, most: AtomicUsize, sent: Mutex<HashMap<String, u64>>, asked: Mutex<Vec<String>>, knows: AtomicBool, trip: AtomicU64, slow: AtomicU64, /// answers that are written half and then broken off
        broken: AtomicUsize, base: std::sync::OnceLock<String>, clock: Option<Arc<FakeClock>> }
    fn jpeg(n: u64) -> Vec<u8> { let mut b = Vec::new(); image::codecs::jpeg::JpegEncoder::new(&mut b).encode(&vec![200u8; n as usize * 8 * 3], n as u32, 8, image::ExtendedColorType::Rgb8).unwrap(); b }
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    fn serve(h: &Hub, s: &mut TcpStream, asked: &mut usize) -> std::io::Result<()> {
        s.set_nodelay(true)?; // as the hub does: an answer in three writes would else wait 40 ms for the window's confirmation
        loop {
            let mut head = Vec::new(); let mut b = [0u8; 1]; s.set_read_timeout(None)?;
            while !head.ends_with(b"\r\n\r\n") { if s.read(&mut b)? == 0 { return Ok(()) } head.push(b[0]); }
            let head = String::from_utf8(head).unwrap(); lock(&h.asked).push(head.clone()); assert!(head.contains("Authorization: Bearer tok"));
            *asked += 1; if *asked == 2 { h.kept.fetch_add(1, SeqCst); }
            let q = |k: &str| head.split_whitespace().nth(1).unwrap().split(['?', '&']).find_map(|x| x.strip_prefix(k)).unwrap().to_string();
            let (has, c, close) = (q("newer=").parse::<u64>().unwrap(), q("c="), head.contains("Connection: close"));
            let k = h.asking.fetch_add(1, SeqCst) + 1; h.most.fetch_max(k, SeqCst);
            let trip_ms = h.trip.load(SeqCst);
            if let Some(clk) = &h.clock { clk.advance(ms(trip_ms)); } else { std::thread::sleep(ms(trip_ms)); }
            let start = Instant::now(); let start_fake = h.clock.as_ref().map(|clk| *lock(&clk.now)); s.set_read_timeout(Some(ms(3)))?;
            let n = loop {
                let n = h.n.load(SeqCst);
                if !h.knows.load(SeqCst) { break n }
                { let mut sent = lock(&h.sent); if n != has && sent.get(&c) != Some(&n) { sent.insert(c.clone(), n); break n } }
                if start.elapsed() > ms(4000) { break has }
                if matches!(s.peek(&mut b), Ok(0)) { h.asking.fetch_sub(1, SeqCst); return Ok(()) }
            };
            h.asking.fetch_sub(1, SeqCst);
            let held_ms = match (&h.clock, start_fake) { (Some(clk), Some(sf)) => (*lock(&clk.now)).saturating_sub(sf).as_millis(), _ => start.elapsed().as_millis() };
            let extra = if h.knows.load(SeqCst) { format!("X-Shot: {n}\r\nX-Held: {held_ms}\r\n") } else { String::new() };
            let conn = if close || !h.knows.load(SeqCst) { "close" } else { "keep-alive" };
            if h.knows.load(SeqCst) && n == has { write!(s, "HTTP/1.1 204 No Content\r\n{extra}Connection: {conn}\r\n\r\n")?; }
            else {
                let body = jpeg(n);
                let slow_ms = h.slow.load(SeqCst);
                let before_first = h.clock.as_ref().map(|clk| clk.calls());
                let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{extra}Connection: {conn}\r\n\r\n", body.len());
                if h.broken.try_update(SeqCst, SeqCst, |x| x.checked_sub(1)).is_ok() {
                    s.write_all(header.as_bytes())?; s.write_all(&body[..body.len() / 2])?; return Ok(())
                }
                if h.clock.is_some() && slow_ms == 0 {
                    let mut all = header.into_bytes(); all.extend_from_slice(&body);
                    s.write_all(&all)?;
                } else {
                    s.write_all(header.as_bytes())?;
                    s.write_all(&body[..20])?;
                    if let (Some(clk), Some(prev)) = (&h.clock, before_first) {
                        clk.wait_call_past(prev); clk.advance(ms(slow_ms));
                    } else { std::thread::sleep(ms(slow_ms)); }
                    s.write_all(&body[20..])?;
                }
            }
            if conn == "close" { return Ok(()) }
        }
    }
    struct Rig { hub: Arc<Hub>, asks: Arc<Asks>, stop: Arc<AtomicBool>, vis: Arc<AtomicBool>, wake: std::sync::mpsc::SyncSender<()>, rx: async_channel::Receiver<Msg>, seen: Vec<u64>, errors: Vec<String>, /// the window takes pictures and never draws them
        hidden: bool }
    fn rig(knows: bool, trip: u64, slow: u64) -> Rig { rig_with(knows, trip, slow, None) }
    fn rig_clock(knows: bool, trip: u64, slow: u64) -> (Rig, Arc<FakeClock>) { let clk = FakeClock::new(); (rig_with(knows, trip, slow, Some(clk.clone())), clk) }
    fn rig_with(knows: bool, trip: u64, slow: u64, clock: Option<Arc<FakeClock>>) -> Rig {
        let hub = Arc::new(Hub { n: 9.into(), knows: knows.into(), trip: trip.into(), slow: slow.into(), clock: clock.clone(), ..Default::default() });
        let l = TcpListener::bind("127.0.0.1:0").unwrap(); hub.base.set(format!("http://{}", l.local_addr().unwrap())).unwrap(); let h = hub.clone();
        std::thread::spawn(move || for s in l.incoming() { let (h, mut s) = (h.clone(), s.unwrap()); std::thread::spawn(move || {
            h.open.fetch_add(1, SeqCst); let mut asked = 0; let _ = serve(&h, &mut s, &mut asked); if asked > 1 { h.kept.fetch_sub(1, SeqCst); } h.open.fetch_sub(1, SeqCst); }); });
        reader_with(hub, clock)
    }
    /// one window's pane on that hub's page
    fn reader(hub: Arc<Hub>) -> Rig { reader_with(hub, None) }
    fn reader_with(hub: Arc<Hub>, clock: Option<Arc<FakeClock>>) -> Rig {
        let base = hub.base.get().unwrap().clone();
        let asks = match &clock {
            Some(clk) => {
                let a = Arc::new(Asks::with_clock_raw(clk.clone()));
                let aw = a.clone();
                clk.on_advance(move || { drop(lock(&aw.pace)); aw.painted.notify_all(); drop(lock(&aw.st)); aw.more.notify_all(); });
                a
            }
            None => Arc::<Asks>::default(),
        };
        let (stop, vis) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)));
        let ((wake, wrx), (tx, rx)) = (std::sync::mpsc::sync_channel(1), async_channel::bounded(2));
        spawn_poller(base, "t1".into(), "tok".into(), tokio::sync::mpsc::channel(4).0, stop.clone(), vis.clone(), wrx, asks.clone(), tx);
        Rig { hub, asks, stop, vis, wake, rx, seen: vec![], errors: vec![], hidden: false }
    }
    impl Rig {
        fn draw(&self, n: u64) { self.hub.n.store(n, SeqCst); let _ = self.wake.try_send(()); }
        fn drain(&mut self) { while let Ok(m) = self.rx.try_recv() { match m { Ok(Some((i, t))) => { self.seen.push(i.size(0).width.0 as u64); if !self.hidden { self.asks.drawn(t); } } Ok(None) => {} Err(e) => self.errors.push(e) } } }
        fn until(&mut self, what: &str, mut f: impl FnMut(&Rig) -> bool) {
            let t = Instant::now();
            loop {
                self.drain();
                if f(self) { return }
                assert!(t.elapsed() < ms(8000), "{what}: seen {:?}, errors {:?}, open {}, waiting {}, asking {}", self.seen, self.errors, self.hub.open.load(SeqCst), self.asks.waiting.load(SeqCst), self.hub.asking.load(SeqCst));
                std::thread::sleep(ms(2));
            }
        }
        /// Wait for `f` while advancing a FakeClock in 50 ms steps whenever a thread is paused in `until_drawn`, up to `cap` total.
        /// Once `cap` is reached, advancing stops so a thread that never resumes fails at the 8 s guard with waiting/asking counts.
        fn until_advancing(&mut self, what: &str, cap: Duration, mut f: impl FnMut(&Rig) -> bool) {
            let mut advanced = Duration::ZERO;
            self.until(what, move |r| {
                if f(r) { return true }
                if let Some(clk) = &r.hub.clock {
                    if r.asks.waiting.load(SeqCst) > 0 && advanced < cap {
                        let step = ms(50).min(cap - advanced);
                        clk.advance(step);
                        advanced += step;
                    }
                }
                false
            });
        }
        fn shows(&mut self, n: u64) { self.until(&format!("picture {n}"), |r| r.seen.last() == Some(&n)); }
        fn pass(&mut self, d: u64) { let t = Instant::now(); while t.elapsed() < ms(d) { self.drain(); std::thread::sleep(ms(2)); } }
        /// this pane in a window, its tab shown
        fn sight(&self) -> Sight { let mut s = Sight::new(self.vis.clone(), self.asks.clone(), self.wake.clone()); s.tab(true); s }
        fn forward(&self) { assert!(self.seen.windows(2).all(|w| w[0] < w[1]), "pictures never go back: {:?}", self.seen); }
        /// two questions are open, both on connections that have answered before (a new one that breaks is an error to show): the person acts on a line where a picture downloads faster than the round trip
        fn two(&mut self) {
            self.shows(9);
            self.asks.act();
            self.draw(10);
            self.shows(10);
            self.until("both questions waiting at hub", |r| r.hub.asking.load(SeqCst) == 2);

            // A fast connection can win every frame if we acknowledge each one immediately.
            // Hold the first draw so only the other connection can deliver the second frame.
            self.hidden = true;
            self.draw(11);
            self.shows(11);
            self.draw(12);
            self.shows(12);
            self.hidden = false;
            let newest = lock(&self.asks.pace).0;
            self.asks.drawn(newest);
            self.until_advancing("both connections reused", ms(super::POLL_MS), |r| {
                r.hub.kept.load(SeqCst) == 2 && r.asks.open() == 2 && r.hub.asking.load(SeqCst) == 2
            });
        }
    }
    impl Drop for Rig { fn drop(&mut self) { self.stop.store(true, SeqCst); self.asks.end(); let _ = self.wake.try_send(()); } }

    #[test] fn a_page_left_alone_has_one_question_open_and_asks_again_only_for_a_new_picture() {
        let mut r = rig(true, 0, 0); r.shows(9); r.until("the next question", |r| lock(&r.hub.asked).len() == 2); let asked = 2;
        r.pass(1500); assert_eq!(lock(&r.hub.asked).len(), asked, "a page at rest: the question stays open");
        for n in 10..30 { r.draw(n); r.pass(40); } r.shows(29); r.forward();
        assert_eq!(r.hub.most.load(SeqCst), 1); assert!(lock(&r.hub.asked).iter().all(|h| h.contains("Connection: close"))); assert!(r.errors.is_empty(), "{:?}", r.errors);
    }
    #[test] fn a_page_that_moves_by_itself_keeps_its_old_pace_and_a_person_who_acts_gets_more() {
        let mut r = rig(true, 0, 0); r.shows(9);
        // a picture is made as soon as the one before it is shown, so only the page's own pause, 66 ms from question to question, sets the time of nine of them
        // (the clock starts before the first one: the question for the second goes out after that, and seven pauses follow)
        let nine = |r: &mut Rig, from: u64| { let t = Instant::now(); r.draw(from); r.shows(from); for n in from + 1..from + 9 { r.draw(n); r.shows(n); } t.elapsed() };
        // with the pause it is never less than seven times 66 ms, on a computer of any speed; without it a slow one gets more than one try
        let alone = nine(&mut r, 10); assert!(alone >= ms(7 * 66), "left alone it pauses: {alone:?}");
        let mut acting = vec![]; while acting.last().is_none_or(|d| *d >= ms(7 * 66)) { assert!(acting.len() < 40, "no pause while acting: {acting:?}"); r.asks.act(); let from = 100 + 10 * acting.len() as u64; acting.push(nine(&mut r, from)); }
        r.forward();
    }
    #[test] fn quick_decides_from_median_down_min_trip_and_far_threshold() {
        let eval = |down_ms: u64, trip_ms: u64| { let mut st = St::default(); st.sample(Some(ms(down_ms)), ms(trip_ms)); st.quick() };
        assert!(eval(19, 20), "download faster than round trip on far line");
        assert!(!eval(20, 20), "equal download and round trip must not open second question");
        assert!(!eval(21, 20), "download slower than round trip must not open second question");
        assert!(eval(0, FAR.as_millis() as u64), "exactly FAR with 0 ms download opens second question");
        assert!(!eval(0, FAR.as_millis() as u64 - 1), "just below FAR must never open second question");
    }
    #[test] fn one_slow_first_sample_opens_a_second_question_until_a_fast_one_arrives() {
        // Records current St::quick() behaviour (decides from as little as one sample):
        // one slow first answer (>= FAR) on a near line opens a second question; once fast samples arrive, min(trips) < FAR turns it off.
        let mut st = St::default();
        st.sample(Some(ms(0)), ms(20));
        assert!(st.quick(), "single slow first sample (>= FAR) currently makes quick() true");
        st.sample(Some(ms(0)), ms(1));
        assert!(!st.quick(), "once a fast sample (< FAR) arrives, min(trips) turns quick() false");
    }
    #[test] fn a_far_line_has_two_questions_while_the_person_acts_and_a_thin_one_never() {
        let (mut far, _fclk) = rig_clock(true, 40, 0); far.two();
        far.forward(); assert_eq!(far.hub.most.load(SeqCst), 2);
        let (mut thin, _tclk) = rig_clock(true, 10, 60); thin.shows(9); thin.asks.act();
        for n in 10..40 { thin.draw(n); thin.shows(n); }
        thin.forward(); assert_eq!(thin.hub.most.load(SeqCst), 1);
    }
    #[test] fn a_covered_or_closed_page_ends_both_questions_at_once_and_comes_back() {
        let mut r = rig(true, 40, 0); r.two(); let last = *r.seen.last().unwrap();
        r.vis.store(false, SeqCst); r.asks.end(); assert_eq!(r.asks.open(), 0);
        let t = Instant::now(); r.until("no line left", |r| r.hub.open.load(SeqCst) == 0); assert!(t.elapsed() < ms(2500), "not when the hub's hold ends: {:?}", t.elapsed());
        r.draw(last + 5); r.pass(900); assert_eq!((r.hub.open.load(SeqCst), *r.seen.last().unwrap()), (0, last), "covered: nothing is asked");
        r.vis.store(true, SeqCst); let _ = r.wake.try_send(()); r.shows(last + 5); r.forward(); assert!(r.errors.is_empty(), "{:?}", r.errors);
        r.stop.store(true, SeqCst); r.asks.end(); let _ = r.wake.try_send(()); r.until("no line left", |r| r.hub.open.load(SeqCst) == 0);
        r.until("the threads end", |r| r.rx.is_closed());
    }
    #[test] fn a_window_hidden_for_ten_seconds_ends_its_question_and_a_shorter_look_away_changes_nothing() {
        let mut r = rig(true, 0, 0); let mut s = r.sight(); let t = Instant::now(); r.shows(9); r.until("a held question", |r| r.hub.asking.load(SeqCst) == 1);
        assert!(s.told(true, t), "ask again after ten seconds"); assert!(!s.told(true, t + ms(5000)), "said twice: one clock, from the first");
        s.due(t + ms(9000)); assert!(r.vis.load(SeqCst)); r.draw(10); r.shows(10); // hidden for 9 s: as if seen
        // seen again in the middle of a held question: it stays the same question
        r.until("a held question", |r| r.hub.asking.load(SeqCst) == 1); let asked = lock(&r.hub.asked).len();
        assert!(!s.told(false, t + ms(9500))); s.due(t + ms(11000)); assert!(r.vis.load(SeqCst), "seen in between: the old clock does not count");
        r.pass(300); assert_eq!(lock(&r.hub.asked).len(), asked, "nothing ended, nothing asked again");
        r.until("a held question", |r| r.hub.asking.load(SeqCst) == 1); assert!(s.told(true, t + ms(12000))); s.due(t + ms(21000)); assert!(r.vis.load(SeqCst), "9 s without a break");
        s.due(t + ms(23000)); assert!(!r.vis.load(SeqCst), "11 s"); assert_eq!(r.asks.open(), 0, "the held question ends now, not when the hub's hold does"); r.until("no line left", |r| r.hub.open.load(SeqCst) == 0);
        let asked = lock(&r.hub.asked).len(); r.draw(11); r.pass(900); assert_eq!((lock(&r.hub.asked).len(), *r.seen.last().unwrap()), (asked, 10), "hidden: nothing is asked");
        s.told(false, t + ms(24000)); r.shows(11); r.forward(); assert!(r.errors.is_empty(), "{:?}", r.errors);
    }
    #[test] fn a_wrong_hidden_ends_with_the_first_key_and_the_tab_still_counts() {
        let mut r = rig(true, 0, 0); let mut s = r.sight(); let t = Instant::now(); r.shows(9);
        s.told(true, t); s.due(t + ms(11000)); r.until("no line left", |r| r.hub.open.load(SeqCst) == 0); r.draw(10);
        s.seen(); r.shows(10); s.due(t + ms(30000)); assert!(r.vis.load(SeqCst), "it takes a new word of the system");
        s.told(true, t + ms(31000)); s.due(t + ms(42000)); s.tab(false); s.seen(); assert!(!r.vis.load(SeqCst), "another tab is shown");
        s.tab(true); r.draw(11); r.shows(11); r.forward();
    }
    #[test] fn coming_back_asks_at_once_and_not_at_the_next_look() {
        let (vis, (wake, woken), t) = (Arc::new(AtomicBool::new(false)), std::sync::mpsc::sync_channel(1), Instant::now()); let mut s = Sight::new(vis.clone(), Default::default(), wake);
        s.tab(true); assert!(woken.try_recv().is_ok()); s.told(true, t); s.due(t + ms(9000)); s.seen(); assert!(woken.try_recv().is_err(), "a short look away: nothing to wake");
        s.told(true, t + ms(10000)); s.due(t + ms(21000)); assert!(!vis.load(SeqCst) && woken.try_recv().is_err()); s.seen(); assert!(vis.load(SeqCst) && woken.try_recv().is_ok(), "the fetching thread is woken");
    }
    #[test] fn a_page_closed_while_its_window_is_hidden_leaves_no_line_and_no_thread() {
        let mut r = rig(true, 0, 0); let mut s = r.sight(); let t = Instant::now(); r.shows(9); s.told(true, t); s.due(t + ms(11000));
        r.until("no line left", |r| r.hub.open.load(SeqCst) == 0); r.pass(100); // the thread rests, as while hidden
        r.stop.store(true, SeqCst); r.asks.end(); let _ = r.wake.try_send(()); r.until("the threads end", |r| r.rx.is_closed()); r.until("no line left", |r| r.hub.open.load(SeqCst) == 0);
    }
    #[test] fn a_hidden_window_takes_no_picture_from_another_reader_of_the_page() {
        let mut a = rig(true, 0, 0); let mut b = reader(a.hub.clone()); let mut s = a.sight(); let t = Instant::now(); a.shows(9); b.shows(9); a.until("two held questions", |r| r.hub.asking.load(SeqCst) == 2);
        s.told(true, t); s.due(t + ms(11000)); assert_eq!((a.asks.open(), b.asks.open()), (0, 1), "its own question ends, the other one's stays"); a.until("only the other one's line", |r| r.hub.open.load(SeqCst) == 1);
        for n in 10..20 { b.draw(n); b.shows(n); } a.drain(); assert_eq!(a.seen, [9]);
        s.seen(); a.shows(19); b.draw(20); b.shows(20); a.shows(20); a.forward(); b.forward();
    }
    #[test] fn a_line_that_breaks_with_two_questions_open_loses_no_picture_and_leaves_no_line() {
        let mut r = rig(true, 40, 0); r.two(); let last = *r.seen.last().unwrap();
        // the last picture is broken off on its way, whichever question it answers, and the page rests after it
        r.hub.broken.store(1, SeqCst); r.draw(last + 1); r.shows(last + 1); r.forward(); assert!(r.errors.is_empty(), "said nothing, asked again: {:?}", r.errors);
        // when the first question's picture broke, a new second line is dialled now, and the hub counts it when its thread begins, on a busy computer late: only a line that stays is left over
        r.pass(300); let t = Instant::now(); r.until("as many lines at the hub as here", |r| r.hub.open.load(SeqCst) <= 2 && r.asks.open() == r.hub.open.load(SeqCst));
        assert!(t.elapsed() < ms(2500), "not when the hub's hold ends: {:?}", t.elapsed());
    }
    #[test] fn a_hub_that_does_not_know_the_question_is_asked_as_ever() {
        let mut r = rig(false, 0, 0); r.shows(9); r.asks.act();
        for n in 10..20 { r.draw(n); r.shows(n); } r.forward();
        r.pass(300); let asked = lock(&r.hub.asked).len(); r.pass(1500); let more = lock(&r.hub.asked).len() - asked; assert!((1..=3).contains(&more), "at rest every 700 ms: {more}");
        assert_eq!(r.hub.most.load(SeqCst), 1); assert!(r.errors.is_empty(), "{:?}", r.errors);
    }
    #[test] fn a_hub_that_says_nothing_is_no_answer() {
        assert!(super::PATIENCE >= ms(6000), "the hub holds a question for 4 s (HOLD in native/host/src/term/shots.rs, which counts on these 6 s)");
        let l = TcpListener::bind("127.0.0.1:0").unwrap(); let c = TcpStream::connect(l.local_addr().unwrap()).unwrap(); let (mut held, _) = l.accept().unwrap();
        c.set_read_timeout(Some(ms(50))).unwrap(); let mut s = crate::pairing::Stream::Plain(c);
        assert_eq!(super::read_answer(&mut s, Duration::ZERO, &RealClock::new()).err().as_deref(), Some("no answer"));
        held.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf").unwrap(); drop(held);
        assert_eq!(super::read_answer(&mut s, Duration::ZERO, &RealClock::new()).err().as_deref(), Some("no answer"), "half a picture is none");
    }
    #[test] fn a_window_that_draws_slowly_fetches_only_what_it_shows() {
        // 1. Deterministic backpressure & rest-desync checks using FakeClock (no wall-clock sleeps).
        for (trip, line) in [(0, "near"), (40, "far")] {
            let (mut r, clk) = rig_clock(true, trip, 0);
            if trip > 0 {
                r.two();
                r.until_advancing("far: both questions open", ms(super::POLL_MS), |r| r.hub.asking.load(SeqCst) == 2);
            } else {
                r.shows(9); r.asks.act();
                r.until("near: first question open", |r| r.hub.asking.load(SeqCst) == 1);
            }
            let mut cur = *r.seen.last().unwrap();
            // Hold `drawn()` while the page advances: near fetches 0 more, far at most 1 more (from the already-open second question), never a third.
            r.hidden = true;
            cur += 1; r.draw(cur);
            r.until(&format!("{line}: first undrawn picture"), |r| r.seen.last() == Some(&cur));
            let held_count = r.seen.len();
            let held_ticket = lock(&r.asks.pace).0;
            if trip > 0 {
                // Deliver a second frame to the already-open second question so both threads are now holding undrawn tickets.
                cur += 1; r.draw(cur);
                r.until("far: second undrawn picture", |r| r.seen.len() >= held_count + 1);
            }
            let asked_after_held = lock(&r.hub.asked).len();
            let want_wait = if trip == 0 { 1 } else { 2 };
            // Wait until every active fetcher has entered `until_drawn` (or, if a bug skips `until_drawn`, has already sent another request).
            r.until(&format!("{line}: waiting in until_drawn"), |r| r.asks.waiting.load(SeqCst) >= want_wait || lock(&r.hub.asked).len() > asked_after_held);
            // Advance the page 10 more times while undrawn and advance fake time well below POLL_MS.
            for _ in 0..10 {
                cur += 1; r.draw(cur);
                // Give any unblocked thread a chance to fetch the new frame without sleeping on wall time.
                std::thread::yield_now();
            }
            clk.advance(ms(50));
            // Wait briefly only if a bug left a question active at the hub.
            if r.hub.asking.load(SeqCst) > 0 || lock(&r.hub.asked).len() > asked_after_held {
                r.until(&format!("{line}: settle unexpected fetch"), |r| r.seen.len() > held_count + if trip == 0 { 0 } else { 1 } || r.asks.waiting.load(SeqCst) >= want_wait);
            }
            r.drain();
            let extra = r.seen.len() - held_count;
            if trip == 0 {
                assert_eq!(extra, 0, "near: fetched {extra} extra pictures while ticket {held_ticket} was undrawn");
            } else {
                assert!(extra <= 1, "far: fetched {extra} extra pictures while undrawn (at most 1 allowed from open second question)");
            }
            assert_eq!(r.asks.waiting.load(SeqCst), want_wait, "{line}: expected {want_wait} thread(s) paused in until_drawn");
            // Now draw the newest ticket: the next fetch must jump straight to `cur` (skipping intermediate frames).
            let latest_ticket = lock(&r.asks.pace).0;
            r.hidden = false;
            r.asks.drawn(latest_ticket);
            if *r.seen.last().unwrap() < cur { r.shows(cur); }
            r.forward();
            assert_eq!(r.hub.most.load(SeqCst), if trip == 0 { 1 } else { 2 }, "{line}: questions at once");

            // On far: verify that when two questions answer back-to-back after a rest and one ticket is replaced,
            // `until_drawn`'s `apart` second-wait keeps the replaced question paused until fake time advances past it.
            if trip > 0 {
                // Flush any `apart` wait left over from the replaced undrawn ticket above before checking rest desync.
                r.until_advancing("far: both questions open at rest", ms(super::POLL_MS), |r| r.hub.asking.load(SeqCst) == 2);
                r.hidden = true;
                let base_seen = r.seen.len();
                cur += 1; r.draw(cur);
                r.until("far: first rest picture", |r| r.seen.len() >= base_seen + 1);
                r.until("far: first rest thread waiting", |r| r.asks.waiting.load(SeqCst) >= 1);
                clk.advance(ms(120));
                cur += 1; r.draw(cur);
                r.until("far: second rest picture", |r| r.seen.len() >= base_seen + 2);
                r.until("far: both rest threads waiting", |r| r.asks.waiting.load(SeqCst) >= 2);
                let replaced_top = lock(&r.asks.pace).0;
                let asked_before_draw = lock(&r.hub.asked).len();
                r.hidden = false;
                r.asks.drawn(replaced_top);
                // The newer thread asks right away (1 new ask, advancing fake clock by trip=40ms);
                // the replaced thread stays held in `apart` for ~120ms (80ms still left after trip=40ms).
                r.until("far: newer thread asks", |r| lock(&r.hub.asked).len() >= asked_before_draw + 1);
                clk.advance(ms(30));
                assert_eq!(lock(&r.hub.asked).len(), asked_before_draw + 1, "far: replaced question did not wait for apart delay");
                assert_eq!(r.asks.waiting.load(SeqCst), 1, "far: replaced question left until_drawn before apart delay");
                r.until_advancing("far: replaced question resumes after apart delay", ms(super::POLL_MS), |r| {
                    r.asks.waiting.load(SeqCst) == 0 && r.hub.asking.load(SeqCst) == 2 && lock(&r.hub.asked).len() >= asked_before_draw + 2
                });
                cur += 1; r.draw(cur); r.shows(cur);
                r.forward();
            }
        }
        // 2. Simple real-thread draw-loop smoke run with no numeric time limits: newest shown, never backwards, at most 2 questions at once.
        // Exact "1 on near" is asserted only in the FakeClock part above, since on a busy machine a slow first answer can briefly open a second question.
        for (trip, line) in [(0, "near-real"), (40, "far-real")] {
            let mut r = rig(true, trip, 0); if trip > 0 { r.two(); } else { r.shows(9); r.asks.act(); }
            let start = r.hub.n.load(SeqCst);
            for n in start + 1..=start + 8 { r.asks.act(); r.draw(n); r.shows(n); }
            r.forward();
            let most = r.hub.most.load(SeqCst);
            assert!((1..=2).contains(&most), "{line}: expected 1 or 2 questions at once, got {most}");
        }
    }
    #[test] fn a_picture_replaced_before_it_was_drawn_keeps_its_question_back_for_as_long_again() {
        // both questions' pictures wait for one draw: without the second wait both would ask again at once, and one of every two pictures would never be seen
        let (tx, _rx) = async_channel::bounded(2); let asks = Arc::<Asks>::default(); lock(&asks.pace).0 = 2;
        let a = super::Asker { base: String::new(), token: String::new(), owner: String::new(), name: String::new(), stop: Arc::default(), vis: Arc::new(AtomicBool::new(true)), asks: asks.clone(), tx };
        let first = std::thread::spawn(move || { a.until_drawn(1, 0); Instant::now() });
        // Wait until `first` has recorded `from` and entered `painted.wait_timeout` (releasing `pace`), so thread-spawn delay under load cannot shorten `from.elapsed()` below `before`.
        let wait_start = Instant::now();
        while asks.waiting.load(SeqCst) == 0 {
            assert!(wait_start.elapsed() < Duration::from_secs(10), "until_drawn did not enter wait_timeout within 10s");
            std::thread::yield_now();
        }
        drop(lock(&asks.pace));
        let start = Instant::now();
        std::thread::sleep(ms(100)); let (drawn, before) = (Instant::now(), start.elapsed()); asks.drawn(2);
        // only a lower limit, so late sleeps and a busy computer do no harm: half, as the thread may start late, and never more than what is left of POLL_MS
        let (again, least) = (first.join().unwrap().saturating_duration_since(drawn), (before / 2).min(ms(super::POLL_MS).saturating_sub(before) / 2));
        assert!(again >= least, "drawn after {before:?}, asked again {again:?} later, not {least:?}");
    }
    #[test] fn a_window_that_draws_nothing_asks_at_most_twice_in_700_ms_and_ends_at_once() {
        let mut r = rig(true, 0, 0); r.shows(9); r.asks.act(); r.hidden = true; let (t, asked) = (Instant::now(), lock(&r.hub.asked).len());
        for n in 10..150 { r.draw(n); r.pass(15); } // 2.1 s or, on a busy computer, more
        let (more, most) = (lock(&r.hub.asked).len() - asked, t.elapsed().as_millis() as usize / 700 * 2 + 3); assert!((2..=most).contains(&more), "one or two questions in 700 ms: {more}, not {most}"); // the page moved 140 times
        // ended just after a picture came, when nearly all of its 700 ms are left: the middle one of five, so neither one slow moment nor one lucky one decides
        let mut took = vec![]; for _ in 0..5 {
            let mut r = rig(true, 0, 0); r.shows(9); r.asks.act(); r.hidden = true; r.draw(10); r.shows(10);
            r.stop.store(true, SeqCst); r.asks.end(); let _ = r.wake.try_send(()); let t = Instant::now(); r.until("the threads end", |r| r.rx.is_closed()); took.push(t.elapsed());
        }
        took.sort(); assert!(took[2] < ms(400), "it ends at once: {took:?}");
    }
    #[test] fn a_slow_window_gets_the_last_picture_too() {
        let mut r = rig(true, 0, 0); r.shows(9); r.asks.act();
        for n in 10..40 { r.draw(n); std::thread::sleep(ms(15)); } // nobody takes them
        r.shows(39); r.forward();
    }
}
