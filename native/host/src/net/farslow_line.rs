//! Test-only: a line of a chosen speed with a clock of its own, so that what net/farslow.rs decides in a test depends on the bytes and the speed and
//! never on how busy the computer is.
//!
//! The line stands where the answers to binary requests come in (peerws.rs `BLOB_RPC_REP`), one after the other as they came through the socket.
//! `pass` lets one answer over it: its clock goes on by the bytes over the speed, and by nothing else. It stands still while the computer does
//! anything but carry bytes: while an answer is made, sent, unpacked or judged, and while whoever waited too long is told so.
use super::Asked;
use std::{collections::HashMap, future::Future, path::{Path, PathBuf}, sync::{Arc, LazyLock, Mutex}, time::Duration};
use tokio::{sync::watch, time::Instant};

/// So much passes in one step.
const STEP: u64 = 16 << 10;
/// Only so that a test whose line never moves says so.
const STUCK: Duration = Duration::from_secs(300);

pub struct Line { t0: Instant, now: watch::Sender<Now> }
#[derive(Default)]
struct Now {
    /// what the clock shows
    at: Duration,
    /// bytes a second (0: no time at all)
    rate: u64,
    /// answers that passed; the line stops when it is this many, or when the clock shows this
    passed: u64, stop_passed: Option<u64>, stop_at: Option<Duration>,
    /// an answer is at the stopped line
    held: bool,
    /// the requests under way: until when each waits. And how many have ended, now and when the last answer was handed over.
    open: Vec<(u64, Duration)>, next: u64, ended: u64, before: u64,
}
impl Now { fn stopped(&self) -> bool { self.stop_passed.is_some_and(|n| self.passed >= n) || self.stop_at.is_some_and(|t| self.at >= t) } }

static LINES: LazyLock<Mutex<HashMap<PathBuf, Arc<Line>>>> = LazyLock::new(Default::default);
/// All that comes to the hub at `home` comes over such a line from now on. (Before its first socket.)
pub fn lay(home: &Path) -> Arc<Line> {
    // (ahead of the computer's own time, which `Line::free` in farslow.rs begins with)
    let line = Arc::new(Line { t0: Instant::now() + Duration::from_secs(86400), now: watch::Sender::new(Now::default()) });
    LINES.lock().unwrap().insert(home.to_path_buf(), line.clone());
    line
}
pub fn of(home: &Path) -> Option<Arc<Line>> { LINES.lock().unwrap().get(home).cloned() }

impl Line {
    pub fn now(&self) -> Instant { self.t0 + self.now.borrow().at }
    pub fn speed(&self, rate: u64) { self.now.send_modify(|n| n.rate = rate) }
    /// Stops before the answer after the next `n`.
    pub fn stop_after(&self, n: u64) { self.now.send_modify(|s| s.stop_passed = Some(s.passed + n)) }
    /// Stops `t` from now, in the middle of an answer.
    pub fn stop_in(&self, t: Duration) { self.now.send_modify(|s| s.stop_at = Some(s.at + t)) }
    pub fn go(&self) { self.now.send_modify(|s| { s.stop_passed = None; s.stop_at = None; }) }
    /// Until an answer is at the stopped line. Everything before it has been judged then.
    pub async fn stopped(&self) { self.until("no answer came to the stopped line", |n| n.held && n.stopped()).await }
    async fn until(&self, what: &str, f: impl FnMut(&Now) -> bool) {
        tokio::time::timeout(STUCK, self.now.subscribe().wait_for(f)).await.expect(what).unwrap();
    }

    /// An answer of `bytes` goes over the line.
    pub async fn pass(&self, bytes: usize) {
        let mut left = bytes as u64;
        loop {
            if self.now.borrow().stopped() {
                self.now.send_modify(|n| n.held = true);
                self.now.subscribe().wait_for(|n| !n.stopped()).await.unwrap();
                self.now.send_modify(|n| n.held = false);
            }
            if left == 0 { break }
            let n = left.min(STEP); left -= n;
            self.now.send_modify(|s| if s.rate > 0 { s.at += Duration::from_secs_f64(n as f64 / s.rate as f64) });
            // (whoever has waited too long gives up now, not when the computer gets to it)
            self.until("a request whose time was over went on waiting", |n| n.open.iter().all(|o| o.1 >= n.at)).await;
        }
        self.now.send_modify(|n| { n.passed += 1; n.before = n.ended });
    }
    /// The answer that passed was handed to who asked: the clock stands until it is judged.
    pub async fn judged(&self) { self.until("an answer was never judged", |n| n.ended > n.before).await }

    pub(super) fn open(self: &Arc<Line>, wait: Duration) -> Open {
        let mut id = 0;
        self.now.send_modify(|n| { id = n.next; n.next += 1; n.open.push((id, n.at + wait)) });
        Open(self.clone(), id)
    }
}
/// A request under way, until its answer is judged.
pub(super) struct Open(Arc<Line>, u64);
impl Drop for Open { fn drop(&mut self) { self.0.now.send_modify(|n| { n.open.retain(|o| o.0 != self.1); n.ended += 1 }) } }

tokio::task_local! { static ASKED: Option<(Arc<Line>, u64)>; }
/// `call` is the request of `asked`: they wait equally long.
pub(super) fn of_piece<F: Future>(asked: &Asked<'_>, call: F) -> impl Future<Output = F::Output> { ASKED.scope(asked.open.as_ref().map(|o| (o.0.clone(), o.1)), call) }
/// How long a request really waits: on such a line the line's clock says when it is over (`in_time`).
pub fn wait(home: &Path, wait: Duration) -> Duration { if of(home).is_some() { STUCK * 2 } else { wait } }
/// `answer`, or None when it did not come within the time of its request on the line's clock.
pub async fn in_time<T>(home: &Path, wait: Duration, answer: impl Future<Output = Option<T>>) -> Option<T> {
    let Some(line) = of(home) else { return answer.await };
    let (mut _own, asked) = (None, ASKED.try_with(|a| a.as_ref().map(|a| a.1)).ok().flatten());
    let id = asked.unwrap_or_else(|| _own.insert(line.open(wait)).1);
    let mut now = line.now.subscribe();
    tokio::select! { biased; _ = now.wait_for(|n| n.open.iter().any(|o| o.0 == id && o.1 < n.at)) => None, a = answer => a }
}
