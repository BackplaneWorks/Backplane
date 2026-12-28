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

/// A picture comes with its ticket: the pane says `drawn(ticket)` when it is on the screen.
pub(super) type Msg = Result<Option<(Arc<RenderImage>, u64)>, String>;
/// How long after the person's last scroll, key, click or drag the page still counts as being used.
const ACTING: Duration = Duration::from_secs(10);
/// A silent hub is an error after this; longer than the hub holds a question (4 s).
const PATIENCE: Duration = Duration::from_secs(6);
const SAMPLES: usize = 5;
/// A round trip shorter than this (pictures come 33 ms apart) needs no second question: it would bring a picture on top of the one being drawn.
const FAR: Duration = Duration::from_millis(15);

/// What the page and its fetching threads share.
#[derive(Default)]
pub(super) struct Asks {
    st: Mutex<St>, more: Condvar,
    /// the open connections, so that a covered or closed page can end its questions at once
    lines: Mutex<[Option<TcpStream>; 2]>,
    /// counts every time the questions were ended together; part of the asker's name, so the hub gives a picture that was lost on the way again
    cut: AtomicU64,
    acted: Mutex<Option<Instant>>,
    /// tickets: the last one given out, the newest one drawn. A lock of its own: the window's thread takes it, and nobody waits for the window while holding it
    pace: Mutex<(u64, u64)>, painted: Condvar,
    #[cfg(test)] waiting: AtomicBool,
}
#[derive(Default)]
struct St { /// the number of the newest picture shown, and the `cut` it belongs to
    shown: u64, of: u64, hash: u64, downs: VecDeque<Duration>, trips: VecDeque<Duration>, second: bool, second_after: Option<Instant> }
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
    pub(super) fn act(&self) { *lock(&self.acted) = Some(Instant::now()); }
    fn acting(&self) -> bool { lock(&self.acted).is_some_and(|t| t.elapsed() < ACTING) }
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
        let asked = Instant::now(); line.used = true;
        /* i18n-ok: an HTTP request */ line.s.write_all(format!("GET {at}{path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: {}\r\n\r\n", self.addr().0, self.token, if keep { "keep-alive" } else { "close" }).as_bytes()).map_err(|e| e.to_string())?;
        read_answer(&mut line.s, asked)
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
        let from = Instant::now(); let mut end = from + Duration::from_millis(POLL_MS); let mut p = lock(&self.asks.pace); let mut apart = false;
        while (apart || p.1 < ticket) && self.wanted() && self.asks.cut.load(SeqCst) == cut {
            let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
            #[cfg(test)] self.asks.waiting.store(true, SeqCst);
            p = self.asks.painted.wait_timeout(p, left).unwrap_or_else(|e| e.into_inner()).0;
            if !apart && p.1 > ticket { apart = true; end = end.min(Instant::now() + from.elapsed()); }
        }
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
                if r.keep { line = Some(l); }
                if r.code == 200 { match a.show(r.shot.map(|s| s.0), cut, &r.body, false) { Ok(t) => a.until_drawn(t, cut), Err(()) => break } }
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
            if st.quick() && !st.second && st.second_after.is_none_or(|t| t <= Instant::now()) {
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
    use super::{super::browser_sight::Sight, lock, spawn_poller, Asks, Msg};
    use std::{collections::HashMap, io::{Read, Write}, net::{TcpListener, TcpStream}, sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst}, Arc, Mutex}, time::{Duration, Instant}};

    #[derive(Default)]
    struct Hub { n: AtomicU64, open: AtomicUsize, /// connections that have had a second question
        kept: AtomicUsize, asking: AtomicUsize, most: AtomicUsize, sent: Mutex<HashMap<String, u64>>, asked: Mutex<Vec<String>>, knows: AtomicBool, trip: AtomicU64, slow: AtomicU64, /// answers that are written half and then broken off
        broken: AtomicUsize, base: std::sync::OnceLock<String> }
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
                if h.broken.try_update(SeqCst, SeqCst, |x| x.checked_sub(1)).is_ok() { s.write_all(&body[..body.len() / 2])?; return Ok(()) }
                s.write_all(&body[..20])?; std::thread::sleep(ms(h.slow.load(SeqCst))); s.write_all(&body[20..])?;
            }
            if conn == "close" { return Ok(()) }
        }
    }
    struct Rig { hub: Arc<Hub>, asks: Arc<Asks>, stop: Arc<AtomicBool>, vis: Arc<AtomicBool>, wake: std::sync::mpsc::SyncSender<()>, rx: async_channel::Receiver<Msg>, seen: Vec<u64>, errors: Vec<String>, /// the window takes pictures and never draws them
        hidden: bool }
    fn rig(knows: bool, trip: u64, slow: u64) -> Rig {
        let hub = Arc::new(Hub { n: 9.into(), knows: knows.into(), trip: trip.into(), slow: slow.into(), ..Default::default() });
        let l = TcpListener::bind("127.0.0.1:0").unwrap(); hub.base.set(format!("http://{}", l.local_addr().unwrap())).unwrap(); let h = hub.clone();
        std::thread::spawn(move || for s in l.incoming() { let (h, mut s) = (h.clone(), s.unwrap()); std::thread::spawn(move || {
            h.open.fetch_add(1, SeqCst); let mut asked = 0; let _ = serve(&h, &mut s, &mut asked); if asked > 1 { h.kept.fetch_sub(1, SeqCst); } h.open.fetch_sub(1, SeqCst); }); });
        reader(hub)
    }
    /// one window's pane on that hub's page
    fn reader(hub: Arc<Hub>) -> Rig {
        let base = hub.base.get().unwrap().clone();
        let (asks, stop, vis) = (Arc::<Asks>::default(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)));
        let ((wake, wrx), (tx, rx)) = (std::sync::mpsc::sync_channel(1), async_channel::bounded(2));
        spawn_poller(base, "t1".into(), "tok".into(), tokio::sync::mpsc::channel(4).0, stop.clone(), vis.clone(), wrx, asks.clone(), tx);
        Rig { hub, asks, stop, vis, wake, rx, seen: vec![], errors: vec![], hidden: false }
    }
    impl Rig {
        fn draw(&self, n: u64) { self.hub.n.store(n, SeqCst); let _ = self.wake.try_send(()); }
        fn drain(&mut self) { while let Ok(m) = self.rx.try_recv() { match m { Ok(Some((i, t))) => { self.seen.push(i.size(0).width.0 as u64); if !self.hidden { self.asks.drawn(t); } } Ok(None) => {} Err(e) => self.errors.push(e) } } }
        fn until(&mut self, what: &str, f: impl Fn(&Rig) -> bool) { let t = Instant::now(); loop { self.drain(); if f(self) { return } assert!(t.elapsed() < ms(8000), "{what}: seen {:?}, errors {:?}, open {}", self.seen, self.errors, self.hub.open.load(SeqCst)); std::thread::sleep(ms(2)); } }
        fn shows(&mut self, n: u64) { self.until(&format!("picture {n}"), |r| r.seen.last() == Some(&n)); }
        fn pass(&mut self, d: u64) { let t = Instant::now(); while t.elapsed() < ms(d) { self.drain(); std::thread::sleep(ms(2)); } }
        /// this pane in a window, its tab shown
        fn sight(&self) -> Sight { let mut s = Sight::new(self.vis.clone(), self.asks.clone(), self.wake.clone()); s.tab(true); s }
        fn forward(&self) { assert!(self.seen.windows(2).all(|w| w[0] < w[1]), "pictures never go back: {:?}", self.seen); }
        /// two questions are open, both on connections that have answered before (a new one that breaks is an error to show): the person acts on a line where a picture downloads faster than the round trip
        fn two(&mut self) { self.shows(9); self.asks.act(); let mut n = 9; while self.hub.kept.load(SeqCst) < 2 || self.asks.open() < 2 { n += 1; assert!(n < 80, "no second question"); self.draw(n); self.shows(n); } }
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
    #[test] fn a_far_line_has_two_questions_while_the_person_acts_and_a_thin_one_never() {
        let mut far = rig(true, 40, 0); far.two(); let mut n = *far.seen.last().unwrap();
        while far.hub.most.load(SeqCst) < 2 { n += 1; assert!(n < 200, "never two at the hub"); far.draw(n); far.shows(n); } far.forward(); assert_eq!(far.hub.most.load(SeqCst), 2);
        let mut thin = rig(true, 10, 60); thin.shows(9); thin.asks.act(); for n in 10..40 { thin.draw(n); thin.pass(25); } thin.shows(39); thin.forward();
        assert_eq!(thin.hub.most.load(SeqCst), 1);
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
        r.pass(300); assert!(r.hub.open.load(SeqCst) <= 2 && r.asks.open() == r.hub.open.load(SeqCst), "{} at the hub, {} here", r.hub.open.load(SeqCst), r.asks.open());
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
        assert_eq!(super::read_answer(&mut s, Instant::now()).err().as_deref(), Some("no answer"));
        held.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhalf").unwrap(); drop(held);
        assert_eq!(super::read_answer(&mut s, Instant::now()).err().as_deref(), Some("no answer"), "half a picture is none");
    }
    #[test] fn a_window_that_draws_slowly_fetches_only_what_it_shows() {
        // near (one question) and far (two): the page moves every 10 ms, and the window draws the newest picture it has, 60 ms each time
        for (trip, line) in [(0, "near"), (40, "far")] {
            let mut r = rig(true, trip, 0); if trip > 0 { r.two() } else { r.shows(9); r.asks.act(); }
            let (from, start, on) = (lock(&r.hub.asked).len(), r.hub.n.load(SeqCst), Arc::new(AtomicBool::new(true))); let (hub, moves) = (r.hub.clone(), on.clone());
            // it rests twice: both questions are open then, and are answered one right after the other when it moves again
            let page = std::thread::spawn(move || for i in 1.. { if !moves.load(SeqCst) { break } hub.n.fetch_add(1, SeqCst); std::thread::sleep(ms(if i == 40 || i == 150 { 250 } else { 10 })); });
            // it goes on until enough pictures were shown, some of them after the second rest: how long that takes is the computer's affair (one whose sleeps are long shows 3 in a second)
            let (t, mut came, mut shown, mut after, mut drew) = (Instant::now(), 0, 0, 0, Duration::ZERO); let moved = |r: &Rig| r.hub.n.load(SeqCst) - start;
            while (shown < 15 || after < 8) && t.elapsed() < ms(20_000) {
                r.asks.act(); let mut newest = None;
                // a draw begins at the screen's next refresh: what comes until then is drawn with it
                for wait in [0, 16] { if wait > 0 && newest.is_some() { std::thread::sleep(ms(wait)); } while let Ok(m) = r.rx.try_recv() { if let Some((_, t)) = m.unwrap() { came += 1; newest = Some(t); } } }
                if let Some(d) = newest { let at = Instant::now(); std::thread::sleep(ms(60)); drew += at.elapsed(); shown += 1; if moved(&r) > 150 { after += 1; } r.asks.drawn(d); } else { std::thread::sleep(ms(1)); }
            }
            let moves = moved(&r); on.store(false, SeqCst); page.join().unwrap(); let asked = lock(&r.hub.asked).len() - from;
            assert!(shown >= 15 && after >= 8, "{line}: given up after {:?}: {shown} pictures shown (15 wanted), {after} of them after the second rest (8 wanted), the page moved {moves} times (it rests at 40 and 150)", t.elapsed());
            // one lost to each rest is right. Where sleeps are much longer than asked (one Mac: 60 ms took 180, 10 took 70) two pictures that were kept apart still meet in one draw, up to a
            // quarter of them: there only a window that does not wait for its draws is told from a right one (it loses three of four), and the next test holds the pictures apart
            let draw = drew / shown as u32; let most = if draw > ms(90) { came / 2 } else { came / 20 + 2 };
            assert!(came - shown <= most, "{line}: {came} came, {shown} shown, {most} may be lost, a draw took {draw:?}"); assert!(asked <= came + 4 + came / 10, /* two are still open, and one of two that cross on the way is older than what is shown */ "{line}: {asked} asked, {came} came");
            assert_eq!(r.hub.most.load(SeqCst), if trip == 0 { 1 } else { 2 }, "{line}: questions at once");
        }
    }
    #[test] fn a_picture_replaced_before_it_was_drawn_keeps_its_question_back_for_as_long_again() {
        // both questions' pictures wait for one draw: without the second wait both would ask again at once, and one of every two pictures would never be seen
        let (tx, _rx) = async_channel::bounded(2); let asks = Arc::<Asks>::default(); lock(&asks.pace).0 = 2;
        let a = super::Asker { base: String::new(), token: String::new(), owner: String::new(), name: String::new(), stop: Arc::default(), vis: Arc::new(AtomicBool::new(true)), asks: asks.clone(), tx };
        let first = std::thread::spawn(move || { a.until_drawn(1, 0); Instant::now() });
        // Wait until `first` has recorded `from` and entered `painted.wait_timeout` (releasing `pace`), so thread-spawn delay under load cannot shorten `from.elapsed()` below `before`.
        let wait_start = Instant::now();
        while !asks.waiting.load(SeqCst) {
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
