//! A recording's way to a hub on another machine (docs/voice.md, "Another machine"), std only. The recorder is read on a thread of its own, so a slow line never holds it up, and
//! each request carries all the sound that waits: on a line where a request takes longer than the sound in it, the next one is larger instead of later.
//! Every request says where its sound begins (`at`, bytes since the start). A hub that knows `at` skips what it has already and answers how much it has ("ok 6400"), so a request that
//! broke is sent again and nothing is heard twice. An older hub answers "ok": there a request that broke half way is not sent again (it may have been heard) and counts as lost.
use std::{io::{Read, Write}, net::{TcpStream, ToSocketAddrs}, sync::{mpsc::{Receiver, RecvTimeoutError, TryRecvError}, Arc, Condvar, Mutex}, time::{Duration, Instant}};

/// A request goes once this much waits: 200 ms of 16 kHz mono s16le.
pub const PIECE: usize = 6400;
/// The most in one request, 10 s of sound. Every hub takes 4 MB (`PIECE_MAX` in the hub's voice/session.rs, the same since the first); this is less so that a line slower than speech
/// still finishes a request within `WAIT`.
pub const BATCH: usize = 320_000;
/// The most in the last request, 1 s: the hub is told to stop as it starts, and gives what comes after that only a few seconds.
const LAST: usize = 32_000;
/// How long a request may stand still, and how long failed ones are tried again.
const WAIT: Duration = Duration::from_secs(30);
const AGAIN: Duration = Duration::from_millis(250);
/// With no way through for this long, nobody hears the microphone: it goes off (`off`). What was said until then is still tried for `patience`.
const DEAF: Duration = Duration::from_secs(5);
/// Unsent sound shorter than this, when the hub itself ended the session, is what was on its way at that moment.
const ON_ITS_WAY: usize = 2 * PIECE;

/// Where to; `patience`: how long requests that fail are tried again (`WAIT`).
pub struct To { pub addr: String, pub token: String, pub patience: Duration, pub deaf: Duration }
impl To { pub fn new(addr: String, token: String) -> To { To { addr, token, patience: WAIT, deaf: DEAF } } }
#[derive(Default)]
struct Held { buf: Vec<u8>, ended: bool }
enum Broke { /** nothing was sent */ Unsent, /** the hub may have heard some or all of it */ Unsure }

/// One request; the hub closes after its reply. The status, and how much sound the hub says it has.
fn post(to: &To, target: &str, body: &[u8], opened: &mut dyn FnMut()) -> Result<(u16, Option<u64>), Broke> {
    let addrs = to.addr.to_socket_addrs().map_err(|_| Broke::Unsent)?;
    let mut c = addrs.into_iter().find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(10)).ok()).ok_or(Broke::Unsent)?;
    let _ = c.set_read_timeout(Some(WAIT)); let _ = c.set_write_timeout(Some(WAIT)); let _ = c.set_nodelay(true);
    opened();
    /* i18n-ok: an HTTP request */ let mut b = format!("POST {target} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", to.addr, to.token, body.len()).into_bytes();
    b.extend_from_slice(body); c.write_all(&b).map_err(|_| Broke::Unsure)?;
    let mut r = vec![]; let _ = c.take(4096).read_to_end(&mut r);
    let t = String::from_utf8_lossy(&r); let st = t.get(9..12).and_then(|s| s.parse().ok()).ok_or(Broke::Unsure)?;
    Ok((st, t.split_once("\r\n\r\n").and_then(|(_, b)| b.rsplit(' ').next()?.trim().parse().ok())))
}

/// Sends what `out` (the recorder) gives until it ends, to the address that comes on `path`; that channel's end is the session's end. `stop` is called once after the recorder
/// ended, as the last request starts, when all the others have arrived: it tells the hub. (Not called when it never comes to that: the caller tells it.) `off` is called when
/// requests have failed for `deaf`: end the recorder. Returns how much sound never arrived, as far as this side can know (0: all of it did).
pub fn run(mut out: impl Read + Send + 'static, to: &To, path: Receiver<String>, mut stop: impl FnMut(), mut off: impl FnMut()) -> usize {
    let held = Arc::new((Mutex::new(Held::default()), Condvar::new())); let h2 = held.clone();
    std::thread::spawn(move || { let mut b = [0u8; PIECE]; loop {
        let n = out.read(&mut b).unwrap_or(0); let mut h = h2.0.lock().unwrap(); if n == 0 { h.ended = true } else { h.buf.extend_from_slice(&b[..n]) } h2.1.notify_all(); if n == 0 { return }
    } });
    let mut told = false;
    send(&held, to, &path, &mut || if !std::mem::replace(&mut told, true) { stop() }, &mut off)
}

fn send(held: &(Mutex<Held>, Condvar), to: &To, path: &Receiver<String>, tell: &mut dyn FnMut(), off: &mut dyn FnMut()) -> usize {
    let t0 = Instant::now();
    let target = loop { match path.recv_timeout(Duration::from_millis(100)) {
        Ok(p) => break p,
        Err(RecvTimeoutError::Timeout) if !held.0.lock().unwrap().ended || t0.elapsed() < Duration::from_secs(8) => {}
        Err(_) => return 0, // the hub started no session, and says why itself
    } };
    // `base`: how much the hub has (or was given up); the held sound begins there
    // `unsure`: this much was sent and no answer came, by a hub that has not shown yet whether it counts: it is asked before anything goes again
    let (mut base, mut lost, mut counts, mut unsure, mut broke) = (0u64, 0usize, false, None::<usize>, None::<Instant>);
    let left = |over: bool| { let h = held.0.lock().unwrap(); if over && !h.ended && h.buf.len() < ON_ITS_WAY { 0 } else { h.buf.len() } };
    loop {
        let (body, last) = { let mut h = held.0.lock().unwrap(); loop {
            if matches!(path.try_recv(), Err(TryRecvError::Disconnected)) { drop(h); return lost + left(true) }
            let n = h.buf.len();
            if h.ended { let last = n <= LAST + 1; break (h.buf[..if last { n } else { BATCH.min(n - LAST) & !1 }].to_vec(), last) }
            if n >= PIECE { break (h.buf[..BATCH.min(n) & !1].to_vec(), false) }
            h = held.1.wait_timeout(h, Duration::from_millis(200)).unwrap().0;
        } };
        let took = |n: usize, base: &mut u64| { held.0.lock().unwrap().buf.drain(..n); *base += n as u64; };
        let r = match unsure { Some(_) => post(to, &format!("{target}&at={base}"), &[], &mut || {}),
            None => post(to, &format!("{target}&at={base}{}", if last { "&end=1" } else { "" }), &body, &mut || if last { tell() }) };
        macro_rules! tired { () => { { let b = broke.get_or_insert_with(Instant::now).elapsed(); if b > to.deaf { off() } if b > to.patience { return lost + left(false) } std::thread::sleep(AGAIN) } } }
        match r {
            Ok((200, Some(has))) => {
                counts = true; let asked = unsure.take().is_some(); let n = (has.saturating_sub(base) as usize).min(body.len()); took(n, &mut base);
                if last && !asked && n == body.len() { return lost }
                if n > 0 || asked { broke = None } else { tired!() } // an answer that takes nothing: as a request that failed, never at once again
            }
            Ok((200, None)) => { broke = None; match unsure.take() { Some(n) => { lost += n; took(n, &mut base) } None => { took(body.len(), &mut base); if last { return lost } } } }
            Ok((st, has)) => { let n = (has.unwrap_or(0).saturating_sub(base) as usize).min(held.0.lock().unwrap().buf.len()); took(n, &mut base); return lost + left(st == 404 || st == 409) }
            Err(e) => {
                if matches!(e, Broke::Unsure) && !counts && unsure.is_none() { unsure = Some(body.len()) }
                tired!()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! The real loop against a stand-in hub, `FAST` times as fast as life (the line's delays, the sound and the hub's limits alike). The sound is numbers, never speech.
    use super::*; use core::prelude::v1::test;
    use std::{net::TcpListener, sync::atomic::{AtomicUsize, Ordering::SeqCst}};
    const FAST: f64 = 10.0; const RATE: f64 = 32_000.0;
    fn life(s: f64) -> Duration { Duration::from_secs_f64(s / FAST) }
    fn sound(s: f64) -> Vec<u8> { (0..(s * RATE) as u32 / 4).flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()).collect() }
    /// A microphone: the sound comes as fast as it is spoken.
    struct Mic { all: Vec<u8>, at: usize, t0: Instant }
    impl Read for Mic { fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = b.len().min(self.all.len() - self.at); let due = life((self.at + n) as f64 / RATE); std::thread::sleep(due.saturating_sub(self.t0.elapsed()));
        b[..n].copy_from_slice(&self.all[self.at..self.at + n]); self.at += n; Ok(n)
    } }
    #[derive(Clone, Copy, PartialEq)] enum Trouble { None, /** from 5 s to 7 s every connection breaks, the first half way */ Cut, /** the sound arrives and the answer does not: the 3rd request, and the last */ NoAnswer, /** the session is over after 3 s */ Over }
    #[derive(Clone, Copy)] struct Line { rtt: f64, bytes_s: f64, old: bool, trouble: Trouble }
    #[derive(Default)] struct Heard { got: Vec<u8>, ended: bool, stopped: Option<Instant>, broke: bool }
    struct Told { got: Vec<u8>, lost: usize, requests: usize, late: Duration }
    fn dictate(secs: f64, l: Line) -> Told {
        let s = TcpListener::bind("127.0.0.1:0").unwrap(); let addr = s.local_addr().unwrap().to_string();
        let (hub, n, t0) = (Arc::new(Mutex::new(Heard::default())), Arc::new(AtomicUsize::new(0)), Instant::now());
        { let (hub, n) = (hub.clone(), n.clone()); std::thread::spawn(move || for c in s.incoming() { let (hub, i) = (hub.clone(), n.fetch_add(1, SeqCst)); let Ok(c) = c else { return }; assert!(i < 1000, "requests without end"); std::thread::spawn(move || answer(c, &hub, l, i, t0)); }); }
        let (tx, rx) = std::sync::mpsc::channel(); tx.send("/voice/in?s=k".to_string()).unwrap(); let all = sound(secs);
        let h2 = hub.clone(); let to = To { patience: life(30.0), deaf: life(5.0), ..To::new(addr, "t".into()) };
        let lost = run(Mic { all, at: 0, t0 }, &to, rx, move || { h2.lock().unwrap().stopped = Some(Instant::now()); }, || {});
        let late = t0.elapsed().saturating_sub(life(secs)); drop(tx); let got = std::mem::take(&mut hub.lock().unwrap().got);
        Told { got, lost, requests: n.load(SeqCst), late }
    }
    /// One request at the stand-in hub: `old` as every hub before `at` was, else as voice/session.rs answers now.
    fn answer(mut c: TcpStream, hub: &Mutex<Heard>, l: Line, i: usize, t0: Instant) {
        let cut = l.trouble == Trouble::Cut && t0.elapsed() > life(5.0) && t0.elapsed() < life(7.0);
        if cut && std::mem::replace(&mut hub.lock().unwrap().broke, true) { return }
        std::thread::sleep(life(l.rtt)); // the handshake
        let (mut b, mut one) = (vec![], [0u8; 1]); while !b.ends_with(b"\r\n\r\n") { if c.read(&mut one).unwrap_or(0) == 0 { return } b.push(one[0]) }
        let head = String::from_utf8(b).unwrap(); let num = |k: &str| head.split(k).nth(1).and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next()?.parse::<usize>().ok());
        // a stop closes the sound 3 s later; a request that began before is still taken
        let closed = { let h = hub.lock().unwrap(); h.ended || h.stopped.is_some_and(|t| t.elapsed() > life(3.0)) }; let over = l.trouble == Trouble::Over && t0.elapsed() > life(3.0);
        let mut body = vec![0u8; num("Content-Length: ").unwrap()]; if c.read_exact(&mut body).is_err() { return }
        std::thread::sleep(life(l.rtt + body.len() as f64 / l.bytes_s)); if cut { body.truncate(body.len() / 2) }
        if head.contains("&end=1") { assert!(hub.lock().unwrap().stopped.is_some(), "the end before the stop: always on would listen again") }
        let mut h = hub.lock().unwrap(); let mut missed = false;
        if !over { let at = if l.old { h.got.len() } else { num("&at=").unwrap() }; let skip = h.got.len().saturating_sub(at).min(body.len()); if skip < body.len() { if closed { missed = true } else { assert!(at <= h.got.len()); h.got.extend_from_slice(&body[skip..]) } } }
        let end = head.contains("&end=1"); if end && !cut { h.ended = true }
        if cut || l.trouble == Trouble::NoAnswer && (i == 2 || end && !std::mem::replace(&mut h.broke, true)) { return }
        let has = h.got.len(); drop(h);
        let (st, t) = if over { ("404 Not Found", "no such session".to_string()) } else if l.old { ("200 OK", "ok".into()) } else if missed { ("409 Conflict", format!("no more {has}")) } else { ("200 OK", format!("ok {has}")) };
        let _ = c.write_all(format!("HTTP/1.1 {st}\r\nContent-Length: {}\r\n\r\n{t}", t.len()).as_bytes());
    }
    const FINE: Line = Line { rtt: 0.0, bytes_s: 1e9, old: false, trouble: Trouble::None };
    fn both(f: impl Fn(bool) + Sync) { std::thread::scope(|s| { for old in [false, true] { let f = &f; s.spawn(move || f(old)); } }) }

    #[test] fn a_line_with_a_long_round_trip_loses_nothing() {
        std::thread::scope(|s| for (rtt, secs) in [(0.12, 15.0), (0.2, 15.0), (0.12, 60.0), (0.2, 60.0)] { s.spawn(move || both(|old| {
            let t = dictate(secs, Line { rtt, old, ..FINE }); assert!(t.got == sound(secs), "{rtt} s, {secs} s, old {old}: {} of {} bytes", t.got.len(), sound(secs).len()); assert_eq!(t.lost, 0);
            assert!(t.late < life(6.0), "{rtt} s, {secs} s, old {old}: the last words {:?} after the end", t.late * FAST as u32);
        })); });
    }
    #[test] fn a_line_slower_than_speech_gets_it_all_there_before_the_hub_stops_listening() {
        both(|old| { let t = dictate(15.0, Line { bytes_s: RATE / 2.0, rtt: 0.1, old, ..FINE }); assert!(t.got == sound(15.0), "old {old}: {} bytes", t.got.len()); assert_eq!(t.lost, 0); assert!(t.late > life(10.0), "it did take longer than the speech"); });
    }
    #[test] fn a_line_cut_for_two_seconds_puts_nothing_in_twice() {
        both(|old| {
            let t = dictate(15.0, Line { rtt: 0.05, old, trouble: Trouble::Cut, ..FINE }); let all = sound(15.0);
            if !old { assert!(t.got == all, "{} of {}", t.got.len(), all.len()); return assert_eq!(t.lost, 0) }
            // an older hub cannot say what it heard of the request that broke: that one is not sent again, and the person is told
            let k = t.got.iter().zip(&all).take_while(|(a, b)| a == b).count(); let gap = all.len() - t.got.len();
            assert!(gap > 0 && t.got[k..] == all[k + gap..], "one gap, nothing twice"); assert!(t.lost >= gap && t.lost < all.len() / 4, "{} {gap}", t.lost);
        });
    }
    #[test] fn an_answer_that_never_came_puts_nothing_in_twice() {
        both(|old| { let t = dictate(6.0, Line { old, trouble: Trouble::NoAnswer, ..FINE }); assert!(t.got == sound(6.0), "old {old}: {}", t.got.len()); assert_eq!(t.lost > 0, old, "an older hub: it may be missing, so it is said"); });
    }
    #[test] fn a_quick_line_is_as_it_was_a_request_per_200_ms_and_the_end_at_once() {
        both(|old| { let t = dictate(6.0, Line { old, ..FINE }); assert!(t.got == sound(6.0)); assert!(t.requests <= 31, "{}", t.requests); assert!(t.late < life(1.5), "{:?}", t.late); });
    }
    #[test] fn sound_that_never_arrives_is_said() {
        let t = dictate(6.0, Line { trouble: Trouble::Over, rtt: 0.5, ..FINE }); assert!(t.lost > 0, "the session ended under it");
        let s = TcpListener::bind("127.0.0.1:0").unwrap(); let addr = s.local_addr().unwrap().to_string(); drop(s); // nobody listens there
        let (tx, rx) = std::sync::mpsc::channel(); tx.send("/voice/in?s=k".to_string()).unwrap();
        assert_eq!(run(std::io::Cursor::new(sound(2.0)), &To { patience: Duration::from_millis(400), ..To::new(addr.clone(), "t".into()) }, rx, || {}, || panic!("tried too short a time to call it deaf")), sound(2.0).len());
        // the microphone goes off well before the last try
        let (tx, rx) = std::sync::mpsc::channel(); tx.send("/voice/in?s=k".to_string()).unwrap(); let (t0, mut off) = (Instant::now(), None);
        run(std::io::Cursor::new(sound(2.0)), &To { patience: Duration::from_millis(1500), deaf: Duration::from_millis(300), ..To::new(addr, "t".into()) }, rx, || {}, || { off.get_or_insert(t0.elapsed()); });
        assert!(off.unwrap() < Duration::from_millis(1000), "{off:?}");
    }
    /// The recorder gives whole samples; half of one at the end must not turn into empty requests without a pause (an older hub answers each "ok").
    #[test] fn half_a_sample_at_the_end_is_the_end() {
        both(|old| { let mut all = sound(1.0); all.push(7); assert_eq!(all.len(), LAST + 1);
            let s = TcpListener::bind("127.0.0.1:0").unwrap(); let addr = s.local_addr().unwrap().to_string(); let (hub, n) = (Arc::new(Mutex::new(Heard { stopped: Some(Instant::now()), ..Heard::default() })), Arc::new(AtomicUsize::new(0)));
            { let (hub, n) = (hub.clone(), n.clone()); std::thread::spawn(move || for c in s.incoming() { let i = n.fetch_add(1, SeqCst); if i > 20 { return } answer(c.unwrap(), &hub, Line { old, ..FINE }, i, Instant::now()) }); }
            let (tx, rx) = std::sync::mpsc::channel(); tx.send("/voice/in?s=k".to_string()).unwrap(); let (done, end) = std::sync::mpsc::channel(); let a = all.clone();
            // the recording is over before the address comes, so all of it waits at once
            std::thread::spawn(move || { let held = (Mutex::new(Held { buf: a, ended: true }), Condvar::new()); let _ = done.send(send(&held, &To::new(addr, "t".into()), &rx, &mut || {}, &mut || {})); });
            assert_eq!(end.recv_timeout(Duration::from_secs(3)), Ok(0), "old {old}: {} requests", n.load(SeqCst)); assert!(hub.lock().unwrap().got == all); assert_eq!(n.load(SeqCst), 1); drop(tx); });
    }
}
