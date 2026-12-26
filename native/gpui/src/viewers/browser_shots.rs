//! How the Browser page gets the hub's pictures. The window asks "the picture after number N" (`screen.jpg?newer=N&c=<asker>`, native/host/src/term/shots.rs)
//! and the hub answers when there is one. Left alone, the page has one question open at a time, each on a new connection and at the pace it always had; a page
//! at rest costs an empty answer every few seconds. While the person acts on the page, and for ACTING after, questions follow at once on kept connections,
//! and a second one is open whenever a picture downloads faster than the line's round trip: a far line then always has a picture under way, and a thin one,
//! where a second picture would only delay the first, never has two. A hub that does not know the question answers as ever (no `X-Shot`), and the page
//! falls back to fetching when a `shot` is announced or after POLL_MS.
use super::browser::{decode_jpeg, parse_response, should_request_open, MAX_JPEG, MIN_SHOT_GAP_MS, POLL_MS};
use crate::pairing::Stream;
use gpui::RenderImage;
use std::{collections::VecDeque, io::{Read, Write}, net::{Shutdown, TcpStream}, sync::{atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}, mpsc, Arc, Condvar, Mutex, MutexGuard}, time::{Duration, Instant}};

pub(super) type Msg = Result<Option<Arc<RenderImage>>, String>;
/// How long after the person's last scroll, key, click or drag the page still counts as being used.
const ACTING: Duration = Duration::from_secs(10);
/// A silent hub is an error after this; longer than the hub holds a question (4 s).
const PATIENCE: Duration = Duration::from_secs(6);
const SAMPLES: usize = 5;

/// What the page and its fetching threads share.
#[derive(Default)]
pub(super) struct Asks {
    st: Mutex<St>, more: Condvar,
    /// the open connections, so that a covered or closed page can end its questions at once
    lines: Mutex<[Option<TcpStream>; 2]>,
    /// counts every time the questions were ended together; part of the asker's name, so the hub gives a picture that was lost on the way again
    cut: AtomicU64,
    acted: Mutex<Option<Instant>>,
}
#[derive(Default)]
struct St { /// the number of the newest picture shown, and the `cut` it belongs to
    shown: u64, of: u64, hash: u64, downs: VecDeque<Duration>, trips: VecDeque<Duration>, second: bool, second_after: Option<Instant> }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
fn fnv(bytes: &[u8]) -> u64 { bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)) }

impl St {
    /// A picture downloads faster than the line's round trip: there is room for a second one on its way.
    fn quick(&self) -> bool {
        let mut d: Vec<Duration> = self.downs.iter().copied().collect(); d.sort();
        matches!((d.get(d.len() / 2), self.trips.iter().min()), (Some(d), Some(t)) if d < t)
    }
    fn sample(&mut self, down: Option<Duration>, trip: Duration) {
        if let Some(d) = down { self.downs.push_back(d); if self.downs.len() > SAMPLES { self.downs.pop_front(); } }
        self.trips.push_back(trip); if self.trips.len() > SAMPLES { self.trips.pop_front(); }
    }
}
impl Asks {
    /// The person did something on the page.
    pub(super) fn act(&self) { *lock(&self.acted) = Some(Instant::now()); }
    fn acting(&self) -> bool { lock(&self.acted).is_some_and(|t| t.elapsed() < ACTING) }
    /// End every open question now. Never blocks: called from the window's thread.
    pub(super) fn end(&self) {
        self.cut.fetch_add(1, SeqCst);
        for s in lock(&self.lines).iter_mut().filter_map(Option::take) { let _ = s.shutdown(Shutdown::Both); }
        self.more.notify_all();
    }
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
        let asked = Instant::now(); line.used = true;
        /* i18n-ok: an HTTP request */ line.s.write_all(format!("GET {at}{path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: {}\r\n\r\n", self.addr().0, self.token, if keep { "keep-alive" } else { "close" }).as_bytes()).map_err(|e| e.to_string())?;
        read_answer(&mut line.s, asked)
    }
    /// Show an answer's picture unless a newer one is shown already. Err: the page is gone.
    fn show(&self, n: Option<u64>, cut: u64, body: &[u8], recovered: bool) -> Result<(), ()> {
        let stale = |st: &St| n.is_some_and(|n| cut != self.asks.cut.load(SeqCst) || (st.of == cut && n <= st.shown));
        let hash = fnv(body);
        if stale(&lock(&self.asks.st)) { return Ok(()) }
        let same = lock(&self.asks.st).hash == hash;
        /* i18n-ok: the status is kept in English (the e2e report reads it) and drawn through trs */ let msg = if same { recovered.then_some(Ok(None)) } else { Some(decode_jpeg(body).map(Some).ok_or_else(|| "frame is not a JPEG".to_string())) };
        // decoded outside the lock; checked again and sent inside it, so two threads can never put an older picture after a newer one
        let mut st = lock(&self.asks.st);
        if stale(&st) { return Ok(()) }
        if let Some(n) = n { (st.shown, st.of) = (n, cut); }
        st.hash = hash;
        // waits when the window is behind (it draws the two it has): a picture is never thrown away, the last one least of all
        match msg { Some(m) => self.tx.send_blocking(m).map_err(|_| ()), None => Ok(()) }
    }
    fn sample(&self, a: &Answer) { if let Some((_, trip)) = a.shot { lock(&self.asks.st).sample((a.code == 200).then_some(a.down), trip); self.asks.more.notify_all(); } }
}

/// The hub's answer up to the end its Content-Length names, else up to the end of the connection.
fn read_answer(s: &mut Stream, asked: Instant) -> Result<Answer, String> {
    let (mut raw, mut buf, mut first) = (Vec::new(), vec![0u8; 64 << 10], None::<Instant>);
    let mut end: Option<(usize, usize)> = None; // (where the body starts, how long it is)
    loop {
        if end.is_some_and(|(at, len)| raw.len() >= at + len) { break }
        if raw.len() as u64 > MAX_JPEG + 8192 { return Err("the answer is too large".into()) } // i18n-ok: a protocol diagnostic
        let n = match s.read(&mut buf) { Ok(n) => n, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) if end.is_none() && raw.windows(4).any(|w| w == b"\r\n\r\n") => 0,
            Err(_) => return Err("no answer".into()) }; // i18n-ok: a protocol diagnostic
        if n == 0 { if end.is_some() || raw.is_empty() { return Err("no answer".into()) } break } // i18n-ok: a protocol diagnostic
        first.get_or_insert_with(Instant::now); raw.extend_from_slice(&buf[..n]);
        if end.is_none() { if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..at]).into_owned();
            end = if head.split_whitespace().nth(1) == Some("204") { Some((at + 4, 0)) } else { header(&head, "content-length").and_then(|v| v.parse().ok()).map(|len| (at + 4, len)) };
        } }
    }
    let down = first.map_or(Duration::ZERO, |t| t.elapsed());
    let at = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(raw.len()); let head = String::from_utf8_lossy(&raw[..at]).into_owned();
    let (code, body) = parse_response(&raw)?;
    let num = |k: &str| header(&head, k).and_then(|v| v.parse::<u64>().ok());
    // the round trip is the wait for the first byte without the time the hub held the question: it holds for any tunnel or proxy between
    let shot = num("x-shot").map(|n| (n, first.map_or(Duration::ZERO, |t| t - asked).saturating_sub(Duration::from_millis(num("x-held").unwrap_or(0)))));
    let keep = end.is_some() && header(&head, "connection").is_none_or(|v| !v.eq_ignore_ascii_case("close"));
    Ok(Answer { code, body, shot, down, keep })
}
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> { head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())) }

/// The second question: open while the person acts and the line has room for it. Ends with the acting, with the page, or when the questions are ended.
fn second(a: Arc<Asker>, cut: u64) {
    let mut line: Option<Line> = None;
    let on = |a: &Asker| a.wanted() && a.asks.acting() && a.asks.cut.load(SeqCst) == cut;
    while on(&a) {
        { let st = lock(&a.asks.st); if !st.quick() { let _ = a.asks.more.wait_timeout(st, Duration::from_millis(250)); continue } }
        let got = match line.take() { Some(l) => Ok(l), None => a.dial(1, cut) }.and_then(|mut l| { let r = a.ask(&mut l, a.has(), cut, true)?; Ok((l, r)) });
        match got {
            Ok((l, r)) if r.shot.is_some() && matches!(r.code, 200 | 204) => {
                a.sample(&r);
                if r.code == 200 && a.show(r.shot.map(|s| s.0), cut, &r.body, false).is_err() { break }
                if r.keep { line = Some(l); }
            }
            // the page is closed, the hub has no seat for it, or the line broke: the first question says what is wrong, and is asked anew, as the picture this
            // one was to bring may be lost
            _ => { if on(&a) { lock(&a.asks.st).second_after = Some(Instant::now() + ACTING); a.asks.end(); } break }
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
        let mut held = false; // the answer was the hub's to a held question: the next one can follow without waiting for news
        let out = match got {
            Ok((l, r)) if r.code == 200 || (r.code == 204 && r.shot.is_some()) => {
                (disconnected, held, knows) = (false, r.shot.is_some(), r.shot.is_some()); a.sample(&r);
                if r.keep && acting { line = Some(l); }
                let ok = if r.code == 200 { a.show(r.shot.map(|s| s.0), cut, &r.body, failing) } else if failing { a.tx.send_blocking(Ok(None)).map_err(|_| ()) } else { Ok(()) };
                if ok.is_err() { return }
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
            if st.quick() && !st.second && st.second_after.is_none_or(|t| t <= Instant::now()) {
                st.second = true; let (b, cut) = (a.clone(), a.asks.cut.load(SeqCst));
                if std::thread::Builder::new().name("browser-frames-2".into()).spawn(move || second(b, cut)).is_err() { st.second = false; }
            }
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
    use super::{lock, spawn_poller, Asks, Msg};
    use std::{collections::HashMap, io::{Read, Write}, net::{TcpListener, TcpStream}, sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst}, Arc, Mutex}, time::{Duration, Instant}};

    #[derive(Default)]
    struct Hub { n: AtomicU64, open: AtomicUsize, asking: AtomicUsize, most: AtomicUsize, sent: Mutex<HashMap<String, u64>>, asked: Mutex<Vec<String>>, knows: AtomicBool, trip: AtomicU64, slow: AtomicU64, /// answers that are written half and then broken off
        broken: AtomicUsize }
    fn jpeg(n: u64) -> Vec<u8> { let mut b = Vec::new(); image::codecs::jpeg::JpegEncoder::new(&mut b).encode(&vec![200u8; n as usize * 8 * 3], n as u32, 8, image::ExtendedColorType::Rgb8).unwrap(); b }
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    fn serve(h: &Hub, s: &mut TcpStream) -> std::io::Result<()> {
        loop {
            let mut head = Vec::new(); let mut b = [0u8; 1]; s.set_read_timeout(None)?;
            while !head.ends_with(b"\r\n\r\n") { if s.read(&mut b)? == 0 { return Ok(()) } head.push(b[0]); }
            let head = String::from_utf8(head).unwrap(); lock(&h.asked).push(head.clone()); assert!(head.contains("Authorization: Bearer tok"));
            let q = |k: &str| head.split_whitespace().nth(1).unwrap().split(['?', '&']).find_map(|x| x.strip_prefix(k)).unwrap().to_string();
            let (has, c, close) = (q("newer=").parse::<u64>().unwrap(), q("c="), head.contains("Connection: close"));
            let k = h.asking.fetch_add(1, SeqCst) + 1; h.most.fetch_max(k, SeqCst);
            std::thread::sleep(ms(h.trip.load(SeqCst)));
            let start = Instant::now(); s.set_read_timeout(Some(ms(3)))?;
            let n = loop {
                let n = h.n.load(SeqCst);
                if !h.knows.load(SeqCst) { break n }
                { let mut sent = lock(&h.sent); if n != has && sent.get(&c) != Some(&n) { sent.insert(c.clone(), n); break n } }
                if start.elapsed() > ms(4000) { break has }
                if matches!(s.peek(&mut b), Ok(0)) { h.asking.fetch_sub(1, SeqCst); return Ok(()) }
            };
            h.asking.fetch_sub(1, SeqCst);
            let extra = if h.knows.load(SeqCst) { format!("X-Shot: {n}\r\nX-Held: {}\r\n", start.elapsed().as_millis()) } else { String::new() };
            let conn = if close || !h.knows.load(SeqCst) { "close" } else { "keep-alive" };
            if h.knows.load(SeqCst) && n == has { write!(s, "HTTP/1.1 204 No Content\r\n{extra}Connection: {conn}\r\n\r\n")?; }
            else {
                let body = jpeg(n); write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{extra}Connection: {conn}\r\n\r\n", body.len())?;
                if h.broken.fetch_update(SeqCst, SeqCst, |x| x.checked_sub(1)).is_ok() { s.write_all(&body[..body.len() / 2])?; return Ok(()) }
                s.write_all(&body[..20])?; std::thread::sleep(ms(h.slow.load(SeqCst))); s.write_all(&body[20..])?;
            }
            if conn == "close" { return Ok(()) }
        }
    }
    struct Rig { hub: Arc<Hub>, asks: Arc<Asks>, stop: Arc<AtomicBool>, vis: Arc<AtomicBool>, wake: std::sync::mpsc::SyncSender<()>, rx: async_channel::Receiver<Msg>, seen: Vec<u64>, errors: Vec<String> }
    fn rig(knows: bool, trip: u64, slow: u64) -> Rig {
        let hub = Arc::new(Hub { n: 9.into(), knows: knows.into(), trip: trip.into(), slow: slow.into(), ..Default::default() });
        let l = TcpListener::bind("127.0.0.1:0").unwrap(); let base = format!("http://{}", l.local_addr().unwrap()); let h = hub.clone();
        std::thread::spawn(move || for s in l.incoming() { let (h, mut s) = (h.clone(), s.unwrap()); std::thread::spawn(move || {
            h.open.fetch_add(1, SeqCst); let _ = serve(&h, &mut s); h.open.fetch_sub(1, SeqCst); }); });
        let (asks, stop, vis) = (Arc::<Asks>::default(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)));
        let ((wake, wrx), (tx, rx)) = (std::sync::mpsc::sync_channel(1), async_channel::bounded(2));
        spawn_poller(base, "t1".into(), "tok".into(), tokio::sync::mpsc::channel(4).0, stop.clone(), vis.clone(), wrx, asks.clone(), tx);
        Rig { hub, asks, stop, vis, wake, rx, seen: vec![], errors: vec![] }
    }
    impl Rig {
        fn draw(&self, n: u64) { self.hub.n.store(n, SeqCst); let _ = self.wake.try_send(()); }
        fn drain(&mut self) { while let Ok(m) = self.rx.try_recv() { match m { Ok(Some(i)) => self.seen.push(i.size(0).width.0 as u64), Ok(None) => {} Err(e) => self.errors.push(e) } } }
        fn until(&mut self, what: &str, f: impl Fn(&Rig) -> bool) { let t = Instant::now(); loop { self.drain(); if f(self) { return } assert!(t.elapsed() < ms(8000), "{what}: seen {:?}, errors {:?}, open {}", self.seen, self.errors, self.hub.open.load(SeqCst)); std::thread::sleep(ms(2)); } }
        fn shows(&mut self, n: u64) { self.until(&format!("picture {n}"), |r| r.seen.last() == Some(&n)); }
        fn pass(&mut self, d: u64) { let t = Instant::now(); while t.elapsed() < ms(d) { self.drain(); std::thread::sleep(ms(2)); } }
        fn forward(&self) { assert!(self.seen.windows(2).all(|w| w[0] < w[1]), "pictures never go back: {:?}", self.seen); }
        /// two questions are open: the person acts on a line where a picture downloads faster than the round trip
        fn two(&mut self) { self.shows(9); self.asks.act(); let mut n = 9; while self.hub.open.load(SeqCst) < 2 || self.asks.open() < 2 { n += 1; assert!(n < 80, "no second question"); self.draw(n); self.shows(n); } }
    }
    impl Drop for Rig { fn drop(&mut self) { self.stop.store(true, SeqCst); self.asks.end(); let _ = self.wake.try_send(()); } }

    #[test] fn a_page_left_alone_has_one_question_open_and_asks_again_only_for_a_new_picture() {
        let mut r = rig(true, 0, 0); r.shows(9); r.pass(300); let asked = lock(&r.hub.asked).len();
        r.pass(1500); assert_eq!(lock(&r.hub.asked).len(), asked, "a page at rest: the question stays open");
        for n in 10..30 { r.draw(n); r.pass(40); } r.shows(29); r.forward();
        assert_eq!(r.hub.most.load(SeqCst), 1); assert!(lock(&r.hub.asked).iter().all(|h| h.contains("Connection: close"))); assert!(r.errors.is_empty(), "{:?}", r.errors);
    }
    #[test] fn a_page_that_moves_by_itself_keeps_its_old_pace_and_a_person_who_acts_gets_more() {
        let mut r = rig(true, 0, 0); r.shows(9);
        let run = |r: &mut Rig, from: u64| { let a = r.seen.len(); for n in from..from + 60 { r.draw(n); r.pass(20); } r.shows(from + 59); r.seen.len() - a };
        let alone = run(&mut r, 10); r.asks.act(); let acting = run(&mut r, 100); r.forward();
        assert!(alone <= 22, "at most one in 66 ms: {alone}"); assert!(acting > alone * 3 / 2, "{alone} left alone, {acting} while acting");
    }
    #[test] fn a_far_line_has_two_questions_while_the_person_acts_and_a_thin_one_never() {
        let mut far = rig(true, 40, 0); far.two(); far.forward(); assert_eq!(far.hub.most.load(SeqCst), 2);
        let mut thin = rig(true, 10, 60); thin.shows(9); thin.asks.act(); for n in 10..40 { thin.draw(n); thin.pass(25); } thin.shows(39); thin.forward();
        assert_eq!(thin.hub.most.load(SeqCst), 1);
    }
    #[test] fn a_covered_or_closed_page_ends_both_questions_at_once_and_comes_back() {
        let mut r = rig(true, 40, 0); r.two(); let last = *r.seen.last().unwrap();
        r.vis.store(false, SeqCst); r.asks.end(); assert_eq!(r.asks.open(), 0);
        let t = Instant::now(); r.until("no line left", |r| r.hub.open.load(SeqCst) == 0); assert!(t.elapsed() < ms(500));
        r.draw(last + 5); r.pass(900); assert_eq!((r.hub.open.load(SeqCst), *r.seen.last().unwrap()), (0, last), "covered: nothing is asked");
        r.vis.store(true, SeqCst); let _ = r.wake.try_send(()); r.shows(last + 5); r.forward(); assert!(r.errors.is_empty(), "{:?}", r.errors);
        r.stop.store(true, SeqCst); r.asks.end(); let _ = r.wake.try_send(()); r.until("no line left", |r| r.hub.open.load(SeqCst) == 0);
        r.until("the threads end", |r| r.rx.is_closed());
    }
    #[test] fn a_line_that_breaks_with_two_questions_open_loses_no_picture_and_leaves_no_line() {
        let mut r = rig(true, 40, 0); r.two(); let last = *r.seen.last().unwrap();
        // the last picture is broken off on its way, whichever question it answers, and the page rests after it
        r.hub.broken.store(1, SeqCst); r.draw(last + 1); r.shows(last + 1); r.forward(); assert!(r.errors.is_empty(), "said nothing, asked again: {:?}", r.errors);
        r.pass(300); assert!(r.hub.open.load(SeqCst) <= 2 && r.asks.open() == r.hub.open.load(SeqCst), "{} at the hub, {} here", r.hub.open.load(SeqCst), r.asks.open());
    }
    #[test] fn a_hub_that_does_not_know_the_question_is_asked_as_ever() {
        let mut r = rig(false, 0, 0); r.shows(9); r.asks.act();
        for n in 10..20 { r.draw(n); r.shows(n); } r.forward();
        r.pass(300); let asked = lock(&r.hub.asked).len(); r.pass(1500); let more = lock(&r.hub.asked).len() - asked; assert!((1..=3).contains(&more), "at rest every 700 ms: {more}");
        assert_eq!(r.hub.most.load(SeqCst), 1); assert!(r.errors.is_empty(), "{:?}", r.errors);
    }
    #[test] fn a_hub_that_says_nothing_is_no_answer() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap(); let c = TcpStream::connect(l.local_addr().unwrap()).unwrap(); let (mut held, _) = l.accept().unwrap();
        c.set_read_timeout(Some(ms(50))).unwrap(); let mut s = crate::pairing::Stream::Plain(c);
        assert_eq!(super::read_answer(&mut s, Instant::now()).err().as_deref(), Some("no answer"));
        held.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf").unwrap(); drop(held);
        assert_eq!(super::read_answer(&mut s, Instant::now()).err().as_deref(), Some("no answer"), "half a picture is none");
    }
    #[test] fn a_slow_window_gets_the_last_picture_too() {
        let mut r = rig(true, 0, 0); r.shows(9); r.asks.act();
        for n in 10..40 { r.draw(n); std::thread::sleep(ms(15)); } // nobody takes them
        r.shows(39); r.forward();
    }
}
