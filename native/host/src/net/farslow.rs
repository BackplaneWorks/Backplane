//! Files over a line between two computers that is too slow for four pieces of `FAR_PIECE` at once.
//!
//! A file is asked for one large piece, then four at a time (`/file` in files/share.rs, `files.get` in farfiles.rs). All answers of a link share
//! one ordered socket and each must come within `peerws::blob_wait` (20 s): under 7 Mbit/s four do not, the file broke off, and the keys typed
//! meanwhile waited behind them and were lost. So the large pieces are timed. One that took longer than a fifth of that wait (4 s, 8.4 Mbit/s)
//! after the answer before it, or did not come at all, marks the link slow, and its files go in small pieces, a few at a time for all of them together.
//!
//! A new socket (it may be on another road) and `KEEP` make the mark expire. Then one large piece at a time goes for the whole link, all else
//! stays small: a whole one that comes quickly takes the mark away, one that is late or slow sets it again, one whose socket ends says nothing.
//!
//! What it costs: on a line that was slow for a moment only, speed until the mark expires, as at most `TURNS` times `SMALL` are under way. On a
//! line that stays slow, one large piece per new socket or per `KEEP` while files are fetched: keys wait behind it, about 7 s at 5 Mbit/s and up
//! to about 22 s at 1.5 Mbit/s.
use crate::files::share::FAR_PIECE;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::Instant;

#[cfg(test)]
#[path = "farslow_line.rs"]
pub mod line;

const SMALL: u64 = 128 << 10;
const TURNS: usize = 3;
const KEEP: Duration = Duration::from_secs(600);

pub struct Line { /** until when it counts as slow; past: the mark has expired; None: no mark */ slow: Mutex<Option<Instant>>, turns: Semaphore, /** bytes asked for and not answered */ under: AtomicU64, /** when the answers so far had left the line (`Asked::came`) */ free: Mutex<Instant>,
    #[cfg(test)] clock: Option<Arc<line::Line>> }

/// The line to `link`, one for as long as the hub runs.
pub fn of(home: &Path, link: &str) -> Arc<Line> {
    static LINES: LazyLock<Mutex<HashMap<(PathBuf, String), Arc<Line>>>> = LazyLock::new(Default::default);
    LINES.lock().unwrap().entry((home.to_path_buf(), link.to_string()))
        .or_insert_with(|| Arc::new(Line { slow: Mutex::new(None), turns: Semaphore::new(TURNS), under: AtomicU64::new(0), free: Mutex::new(Instant::now()), #[cfg(test)] clock: line::of(home) })).clone()
}

impl Line {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(c) = &self.clock { return c.now() }
        Instant::now()
    }
    /// The link has a new socket: a mark expires.
    pub fn fresh(&self) { if let Some(until) = &mut *self.slow.lock().unwrap() { *until = self.now().min(*until) } }
    fn mark(&self) { *self.slow.lock().unwrap() = Some(self.now() + KEEP) }
    /// A large piece came quickly: an expired mark goes.
    fn quick(&self) { self.slow.lock().unwrap().take_if(|until| *until <= self.now()); }
    /// Whether only small pieces may be asked for, with this mark: it holds, or it has expired and a large piece is under way.
    fn small(&self, mark: Option<Instant>) -> bool {
        mark.is_some_and(|until| until > self.now() || self.under.load(SeqCst) > TURNS as u64 * SMALL)
    }
    /// Counts `len` bytes as under way if they may be asked for without a turn. (Under the lock of the mark: of two large pieces after it expired
    /// one goes.)
    fn at_once(&self, len: u64) -> bool {
        let mark = self.slow.lock().unwrap();
        let go = mark.is_none() || len > SMALL && !self.small(*mark);
        if go { self.under.fetch_add(len, SeqCst); }
        go
    }
    /// The pieces (from where, how many bytes) of `at..end` to ask for together.
    pub fn batch(&self, at: u64, end: u64) -> Vec<(u64, u64)> { self.uncut(at, end).into_iter().map(|(from, n)| (from, n.min(end - from))).collect() }
    /// The same, with the last piece not cut at the end.
    pub fn uncut(&self, at: u64, end: u64) -> Vec<(u64, u64)> {
        let mark = *self.slow.lock().unwrap();
        let (piece, many) = if self.small(mark) { (SMALL, 8) } else { (FAR_PIECE, if mark.is_some() { 1 } else { 4 }) };
        (0..many).map(|i| (at + i * piece, piece)).take_while(|p| p.0 < end).collect()
    }
    /// Before a piece of `len` bytes is asked for: on a slow line it waits its turn and asks for `SMALL` at most.
    async fn ask(&self, len: u64, wait: Duration) -> Asked<'_> {
        let (len, turn) = if self.at_once(len) { (len, None) } else {
            let (turn, len) = (self.turns.acquire().await.ok(), len.min(SMALL));
            self.under.fetch_add(len, SeqCst);
            (len, turn)
        };
        Asked { line: self, len, at: self.now(), wait, _turn: turn, #[cfg(test)] open: self.clock.as_ref().map(|c| c.open(wait)) }
    }
}

/// `at..at + len` of a file at most, asked for over the link's socket: `method` with `q`, which names the file. A piece that did not come in time
/// is asked for once more, smaller. `Err`: nothing came this way; the number of bytes to ask for on another.
pub async fn piece(home: &Path, link: &str, method: &str, q: &Value, at: u64, mut len: u64) -> Result<Result<(Value, Vec<u8>), String>, u64> {
    let line = of(home, link);
    for _ in 0..2 {
        if !super::peerws::supports_blob_rpc(home, link) { break }
        let asked = line.ask(len, super::peerws::blob_wait(home)).await;
        let mut q = q.clone();
        (q["at"], q["len"]) = (json!(at), json!(asked.len));
        let call = super::peerws::call_blob_rpc(home, link, method, &q, &[]);
        #[cfg(test)]
        let call = line::of_piece(&asked, call);
        if let Some(res) = call.await {
            if let Ok((_, bytes)) = &res { asked.came(bytes.len() as u64) }
            return Ok(res);
        }
        len = asked.len;
        if !asked.late() { break }
        len = len.min(SMALL);
    }
    Err(len)
}

/// One piece under way.
struct Asked<'a> { line: &'a Line, len: u64, at: Instant, wait: Duration, _turn: Option<SemaphorePermit<'a>>, #[cfg(test)] open: Option<line::Open> }
impl Asked<'_> {
    /// It came, with `bytes`. Only a whole large piece tells the speed. All answers share one ordered line, so its time begins when the one before
    /// it was here. An answer takes from the next no more than its bytes may take on a line that is just quick enough: what brought little or
    /// nothing, or was mostly here when this one was asked for, does not hide a slow line, whatever it was asked for as.
    fn came(&self, bytes: u64) {
        let may = (self.wait / 5).mul_f64(bytes as f64 / FAR_PIECE as f64);
        let took = {
            let mut free = self.line.free.lock().unwrap();
            let (now, from) = (self.line.now(), self.at.max(*free));
            *free = now.min(from + may);
            now - from
        };
        if bytes < FAR_PIECE { return }
        if took > may { self.line.mark() } else { self.line.quick() }
    }
    /// No answer. True: it was waited for, so the line is slow; false: the socket went before that.
    fn late(&self) -> bool {
        let late = self.line.now() - self.at >= self.wait / 2;
        if late { self.line.mark() }
        late
    }
}
impl Drop for Asked<'_> { fn drop(&mut self) { self.line.under.fetch_sub(self.len, SeqCst); } }
