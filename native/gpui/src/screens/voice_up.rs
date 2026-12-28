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
/// Unsent sound shorter than this, when the hub itself ended the session while the microphone was on, is what was on its way at that moment, not a loss: what is said during two
/// requests, 2 s of sound for a round trip up to 0.4 s.
const ON_ITS_WAY: usize = 64_000;

/// Where to; `patience`: how long requests that fail are tried again (`WAIT`).
pub struct To { pub addr: String, pub token: String, pub patience: Duration, pub deaf: Duration }
// a window's test: never given up, so a microphone that nobody hears and that `off` does not end stays on for good, and no test has to tell 5 s from 30 on a busy machine
impl To { pub fn new(addr: String, token: String) -> To { To { addr, token, patience: if cfg!(test) { WAIT * 1000 } else { WAIT }, deaf: DEAF } } }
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
    send(&mut Real { held, to, path: &path, t0: Instant::now() }, to.patience, to.deaf, &mut || if !std::mem::replace(&mut told, true) { stop() }, &mut off)
}

/// All that `send` knows of time, the recorder and the line: the tests give it a clock of their own, so what they find does not depend on how fast the machine is.
trait World {
    /// Since it began.
    fn now(&self) -> Duration;
    fn rest(&mut self, d: Duration);
    /// Where to; None: the hub started no session.
    fn address(&mut self) -> Option<String>;
    /// The session is over for this window.
    fn over(&mut self) -> bool;
    /// How much sound waits, and whether the recorder has ended; waits for `n` bytes or the end, at most `d`.
    fn sound(&mut self, n: usize, d: Duration) -> (usize, bool);
    fn copy(&self, n: usize) -> Vec<u8>;
    fn took(&mut self, n: usize);
    fn post(&mut self, target: &str, body: &[u8], opened: &mut dyn FnMut()) -> Result<(u16, Option<u64>), Broke>;
}
struct Real<'a> { held: Arc<(Mutex<Held>, Condvar)>, to: &'a To, path: &'a Receiver<String>, t0: Instant }
impl World for Real<'_> {
    fn now(&self) -> Duration { self.t0.elapsed() }
    fn rest(&mut self, d: Duration) { std::thread::sleep(d) }
    fn address(&mut self) -> Option<String> {
        loop { match self.path.recv_timeout(Duration::from_millis(100)) {
            Ok(p) => return Some(p),
            Err(RecvTimeoutError::Timeout) if !self.held.0.lock().unwrap().ended || self.t0.elapsed() < Duration::from_secs(8) => {}
            Err(_) => return None, // the hub says why itself
        } }
    }
    fn over(&mut self) -> bool { matches!(self.path.try_recv(), Err(TryRecvError::Disconnected)) }
    fn sound(&mut self, n: usize, d: Duration) -> (usize, bool) { let h = self.held.1.wait_timeout_while(self.held.0.lock().unwrap(), d, |h| !h.ended && h.buf.len() < n).unwrap().0; (h.buf.len(), h.ended) }
    fn copy(&self, n: usize) -> Vec<u8> { self.held.0.lock().unwrap().buf[..n].to_vec() }
    fn took(&mut self, n: usize) { self.held.0.lock().unwrap().buf.drain(..n); }
    fn post(&mut self, target: &str, body: &[u8], opened: &mut dyn FnMut()) -> Result<(u16, Option<u64>), Broke> { post(self.to, target, body, opened) }
}

fn send(w: &mut impl World, patience: Duration, deaf: Duration, tell: &mut dyn FnMut(), off: &mut dyn FnMut()) -> usize {
    let Some(target) = w.address() else { return 0 };
    // `base`: how much the hub has (or was given up); the held sound begins there
    // `unsure`: this much was sent and no answer came, by a hub that has not shown yet whether it counts: it is asked before anything goes again
    let (mut base, mut lost, mut counts, mut unsure, mut broke) = (0u64, 0usize, false, None::<usize>, None::<Duration>);
    fn left(w: &mut impl World, over: bool) -> usize { let (n, ended) = w.sound(0, Duration::ZERO); if over && !ended && n < ON_ITS_WAY { 0 } else { n } }
    loop {
        let (n, last) = loop {
            if w.over() { return lost + left(w, true) }
            let (n, ended) = w.sound(PIECE, Duration::from_millis(200));
            if ended { let last = n <= LAST + 1; break (if last { n } else { BATCH.min(n - LAST) & !1 }, last) }
            if n >= PIECE { break (BATCH.min(n) & !1, false) }
        };
        let body = w.copy(n); let took = |w: &mut _, n: usize, base: &mut u64| { World::took(w, n); *base += n as u64; };
        let r = match unsure { Some(_) => w.post(&format!("{target}&at={base}"), &[], &mut || {}),
            None => w.post(&format!("{target}&at={base}{}", if last { "&end=1" } else { "" }), &body, &mut || if last { tell() }) };
        macro_rules! tired { () => { { let now = w.now(); let b = now - *broke.get_or_insert(now); if b > deaf { off() } if b > patience { return lost + left(w, false) } w.rest(AGAIN) } } }
        match r {
            Ok((200, Some(has))) => {
                counts = true; let asked = unsure.take().is_some(); let n = (has.saturating_sub(base) as usize).min(body.len()); took(w, n, &mut base);
                if last && !asked && n == body.len() { return lost }
                if n > 0 || asked { broke = None } else { tired!() } // an answer that takes nothing: as a request that failed, never at once again
            }
            Ok((200, None)) => { broke = None; match unsure.take() { Some(n) => { lost += n; took(w, n, &mut base) } None => { took(w, body.len(), &mut base); if last { return lost } } } }
            Ok((st, has)) => { let n = (has.unwrap_or(0).saturating_sub(base) as usize).min(w.sound(0, Duration::ZERO).0); took(w, n, &mut base); return lost + left(w, st == 404 || st == 409) }
            Err(e) => {
                if matches!(e, Broke::Unsure) && !counts && unsure.is_none() { unsure = Some(body.len()) }
                tired!()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! The real loop (`send`) on a clock that moves only when the loop waits: a line, a microphone and a hub in numbers, no threads and no sockets, so nothing here depends on how fast
    //! the machine is and a minute of speech costs nothing. The last test runs the threads and sockets of `run`, and looks at no time. The sound is numbers, never speech.
    use super::*; use core::prelude::v1::test;
    use std::{cell::Cell, net::TcpListener, rc::Rc};
    const RATE: f64 = 32_000.0; const PIECE_S: f64 = PIECE as f64 / RATE; const CUT: f64 = 5.05;
    fn sound(s: f64) -> Vec<u8> { (0..(s * RATE) as u32 / 4).flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()).collect() }
    #[derive(Clone, Copy, PartialEq)] enum Trouble { None, /** for 2 s from `CUT` on: what is under way breaks half way, and nothing connects */ Cut, /** the sound arrives and the answer does not: the first request, the 3rd, and the last */ NoAnswer, /** the hub ends the session after 3 s, by itself */ Over, /** nobody listens there */ Dead }
    /// `old`: a hub from before `at`.
    #[derive(Clone, Copy)] struct Line { rtt: f64, bytes_s: f64, old: bool, trouble: Trouble }
    const FINE: Line = Line { rtt: 0.0, bytes_s: 1e9, old: false, trouble: Trouble::None };
    struct Sim { t: f64, secs: f64, all: Vec<u8>, sent: usize, line: Line, told: Rc<Cell<bool>>, got: Vec<u8>, stopped: Option<f64>, heard: f64, ended: bool, answered: bool, requests: usize }
    impl World for Sim {
        fn now(&self) -> Duration { Duration::from_secs_f64(self.t) }
        fn rest(&mut self, d: Duration) { self.t += d.as_secs_f64() }
        fn address(&mut self) -> Option<String> { Some("/voice/in?s=k".into()) }
        fn over(&mut self) -> bool { false }
        fn sound(&mut self, n: usize, d: Duration) -> (usize, bool) {
            // the recorder gives a piece at a time, as fast as it is spoken
            let at = |t: f64| if t >= self.secs { self.all.len() } else { ((t / PIECE_S + 1e-6) as usize * PIECE).min(self.all.len()) } - self.sent;
            let due = ((self.sent + n).div_ceil(PIECE) as f64 * PIECE_S).min(self.secs); if at(self.t) < n && self.t < self.secs { self.t = due.clamp(self.t, self.t + d.as_secs_f64()) }
            (at(self.t), self.t >= self.secs)
        }
        fn copy(&self, n: usize) -> Vec<u8> { self.all[self.sent..self.sent + n].to_vec() }
        fn took(&mut self, n: usize) { self.sent += n }
        fn post(&mut self, target: &str, body: &[u8], opened: &mut dyn FnMut()) -> Result<(u16, Option<u64>), Broke> {
            let (l, i) = (self.line, self.requests); self.requests += 1; assert!(i < 20_000, "requests without end"); let end = target.contains("&end=1");
            let (t0, cut) = (self.t, l.trouble == Trouble::Cut); if l.trouble == Trouble::Dead || cut && (CUT..CUT + 2.0).contains(&t0) { return Err(Broke::Unsent) }
            self.t += l.rtt; opened(); if self.told.get() { self.stopped.get_or_insert(self.t + l.rtt / 2.0); } // the stop has its own connection, open already
            assert!(!end || self.stopped.is_some(), "the end before the stop: always on would listen again");
            let (begun, came) = (self.t + l.rtt / 2.0, self.t + l.rtt / 2.0 + body.len() as f64 / l.bytes_s); self.t = came + l.rtt / 2.0;
            let mut body = body; let broke = cut && t0 < CUT && self.t > CUT; if broke { body = &body[..body.len() / 2]; self.t = CUT }
            if l.trouble == Trouble::Over && came > 3.0 { return Ok((404, None)) }
            // when a stop closes the sound: before `at` 3 s after it (a request that has begun is still taken); now 15 s after it for a client with `at` (voice/session.rs)
            let closed = self.ended || self.stopped.is_some_and(|s| if l.old { begun > s + 3.0 } else { came > s + 15.0 });
            let at = if l.old { self.got.len() } else { target.split("&at=").nth(1).unwrap().split('&').next().unwrap().parse().unwrap() }; let skip = self.got.len().saturating_sub(at).min(body.len());
            if skip < body.len() { if closed { return Ok(if l.old { (200, None) } else { (409, Some(self.got.len() as u64)) }) } assert!(at <= self.got.len(), "a hole"); self.got.extend_from_slice(&body[skip..]); self.heard = came }
            if broke { return Err(Broke::Unsure) } self.ended |= end;
            if l.trouble == Trouble::NoAnswer && (i == 0 || i == 2 || end && !std::mem::replace(&mut self.answered, true)) { return Err(Broke::Unsure) }
            Ok((200, (!l.old).then_some(self.got.len() as u64)))
        }
    }
    /// `late`: how long after the end of the speech the hub had the last of it; `off`: when the microphone was given up; `over`: when the loop was.
    struct Told { got: Vec<u8>, lost: usize, requests: usize, late: f64, off: Option<f64>, over: f64 }
    fn dictate(all: Vec<u8>, line: Line) -> Told {
        let told = Rc::new(Cell::new(false)); let secs = all.len() as f64 / RATE; let first = Rc::new(Cell::new(false)); let (t2, f2) = (told.clone(), first.clone());
        let mut w = Offs { w: Sim { t: 0.0, secs, all, sent: 0, line, told, got: vec![], stopped: None, heard: 0.0, ended: false, answered: false, requests: 0 }, first, off: None };
        let lost = send(&mut w, WAIT, DEAF, &mut || t2.set(true), &mut || f2.set(true)); let Offs { w, off, .. } = w;
        Told { late: w.heard - secs, over: w.t, got: w.got, lost, requests: w.requests, off }
    }
    /// Notes when `off` was called: the loop rests right after it.
    struct Offs { w: Sim, first: Rc<Cell<bool>>, off: Option<f64> }
    impl World for Offs {
        fn now(&self) -> Duration { self.w.now() } fn rest(&mut self, d: Duration) { if self.first.get() { self.off.get_or_insert(self.w.t); } self.w.rest(d) } fn address(&mut self) -> Option<String> { self.w.address() } fn over(&mut self) -> bool { self.w.over() }
        fn sound(&mut self, n: usize, d: Duration) -> (usize, bool) { self.w.sound(n, d) } fn copy(&self, n: usize) -> Vec<u8> { self.w.copy(n) } fn took(&mut self, n: usize) { self.w.took(n) }
        fn post(&mut self, target: &str, body: &[u8], opened: &mut dyn FnMut()) -> Result<(u16, Option<u64>), Broke> { self.w.post(target, body, opened) }
    }

    #[test] fn a_line_with_a_long_round_trip_loses_nothing() {
        for old in [false, true] { for rtt in [0.07, 0.12, 0.2, 0.4] {
            let late: Vec<f64> = [15.0, 60.0, 300.0].map(|secs| { let t = dictate(sound(secs), Line { rtt, old, ..FINE }); assert!(t.got == sound(secs), "{rtt} s, {secs} s, old {old}: {} of {} bytes", t.got.len(), sound(secs).len()); assert_eq!(t.lost, 0); t.late }).into();
            // what was under way at the end, then the rest: the last words are there after two requests and a bit, however long it was
            println!("round trip {rtt} s, old {old}: the last sound {late:.3?} s after 15, 60 and 300 s"); assert!(late.iter().all(|l| *l <= 4.0 * rtt + 1e-6), "{rtt} s, old {old}: {late:?}");
        } }
    }
    #[test] fn a_line_slower_than_speech_gets_it_all_there_before_the_hub_stops_listening() {
        for old in [false, true] { let t = dictate(sound(15.0), Line { bytes_s: RATE / 2.0, rtt: 0.1, old, ..FINE }); assert!(t.got == sound(15.0), "old {old}: {} bytes", t.got.len()); assert_eq!(t.lost, 0); assert!((15.0..18.0).contains(&t.late), "15 s of sound need 30: {}", t.late) }
    }
    #[test] fn a_line_cut_for_two_seconds_puts_nothing_in_twice() {
        let all = sound(15.0); let t = dictate(all.clone(), Line { rtt: 0.05, trouble: Trouble::Cut, ..FINE }); assert!(t.got == all, "{} of {}", t.got.len(), all.len()); assert_eq!(t.lost, 0);
        // an older hub cannot say what it heard of the request that broke: that one is not sent again, and the person is told
        let t = dictate(all.clone(), Line { rtt: 0.05, old: true, trouble: Trouble::Cut, ..FINE });
        let k = t.got.iter().zip(&all).take_while(|(a, b)| a == b).count(); let gap = all.len() - t.got.len();
        assert!(gap > 0 && t.got[k..] == all[k + gap..], "one gap, nothing twice"); assert!(t.lost >= gap && t.lost <= 2 * PIECE, "{} {gap}", t.lost);
    }
    #[test] fn an_answer_that_never_came_puts_nothing_in_twice() {
        for old in [false, true] { let t = dictate(sound(6.0), Line { old, trouble: Trouble::NoAnswer, ..FINE }); assert!(t.got == sound(6.0), "old {old}: {}", t.got.len()); assert_eq!(t.lost > 0, old, "an older hub: it may be missing, so it is said"); }
    }
    #[test] fn a_quick_line_is_as_it_was_a_request_per_200_ms_and_the_end_at_once() {
        for old in [false, true] { let t = dictate(sound(6.0), Line { old, ..FINE }); assert!(t.got == sound(6.0)); assert_eq!(t.requests, 30); assert!(t.late < 1e-3, "{}", t.late); }
    }
    #[test] fn sound_that_never_arrives_is_said() {
        let t = dictate(sound(6.0), Line { trouble: Trouble::Over, rtt: 1.0, ..FINE }); assert!(t.lost > 0, "the session ended under it, and the line was seconds behind");
        // nobody listens there: the microphone goes off after 5 s, the sound is tried for 30
        let t = dictate(sound(60.0), Line { trouble: Trouble::Dead, ..FINE }); assert_eq!((t.got.len(), t.lost), (0, sound(30.4).len())); let off = t.off.expect("the microphone goes off"); assert!((5.0..6.0).contains(&off) && (30.0..31.0).contains(&t.over), "{off} {}", t.over);
    }
    /// Stopped elsewhere: the last piece finds the session gone. Nobody is told of a loss.
    #[test] fn what_was_on_its_way_when_the_hub_ended_it_is_no_loss() {
        for old in [false, true] { for rtt in 0..=40 { let t = dictate(sound(6.0), Line { trouble: Trouble::Over, rtt: rtt as f64 / 100.0, old, ..FINE }); assert_eq!(t.lost, 0, "round trip {rtt}0 ms, old {old}"); } }
    }
    /// The recorder gives whole samples; half of one at the end must not turn into empty requests without a pause (an older hub answers each "ok").
    #[test] fn half_a_sample_at_the_end_is_the_end() {
        // the line is so slow that all of the last second waits at once
        for old in [false, true] { let mut all = sound(1.2); all.push(7); assert_eq!(all.len(), PIECE + LAST + 1); let t = dictate(all.clone(), Line { rtt: 1.0, old, ..FINE }); assert!(t.got == all); assert_eq!((t.lost, t.requests), (0, 2), "old {old}"); }
    }
    /// `run` as the window uses it: its reader, a real socket, the request and its answer. No time is looked at.
    #[test] fn over_a_real_socket_it_arrives_whole() {
        for old in [false, true] {
            let s = TcpListener::bind("127.0.0.1:0").unwrap(); let addr = s.local_addr().unwrap().to_string(); let (got, seen) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(String::new()))); let (g, h) = (got.clone(), seen.clone());
            std::thread::spawn(move || for c in s.incoming() {
                let mut c = c.unwrap(); let (mut b, mut one) = (vec![], [0u8; 1]); while !b.ends_with(b"\r\n\r\n") { c.read_exact(&mut one).unwrap(); b.push(one[0]) } let head = String::from_utf8(b).unwrap();
                let mut body = vec![0u8; head.split("Content-Length: ").nth(1).unwrap().split('\r').next().unwrap().parse().unwrap()]; c.read_exact(&mut body).unwrap(); let mut g = g.lock().unwrap(); g.extend(body); h.lock().unwrap().push_str(&head);
                let t = if old { "ok".to_string() } else { format!("ok {}", g.len()) }; let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{t}", t.len());
            });
            let (tx, rx) = std::sync::mpsc::channel(); tx.send("/voice/in?s=k".to_string()).unwrap(); let mut stops = 0;
            assert_eq!(run(std::io::Cursor::new(sound(12.0)), &To::new(addr, "secret".into()), rx, || stops += 1, || panic!("it got through")), 0); drop(tx);
            assert!(*got.lock().unwrap() == sound(12.0)); assert_eq!(stops, 1); let h = seen.lock().unwrap(); assert!(h.starts_with("POST /voice/in?s=k&at=0") && h.contains("Authorization: Bearer secret\r\n") && h.matches("&end=1 ").count() == 1, "{h}");
        }
    }
}
