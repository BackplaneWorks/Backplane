//! Whether the other end of a `/far/ws` socket still answers. A line can die without a word (a laptop that slept, another Wi-Fi, a router that
//! forgot the connection): what is written into the socket is taken and never arrives. While somebody waits for an answer on a silent socket a ping
//! goes out beside the request, and when not one byte comes back within 3 s the socket is in doubt: whoever waits goes on over plain HTTP at once,
//! new requests go there too, and a new socket is dialled.
//!
//! In doubt is not dead. The socket stays open and registered, because the other end ends the person's terminals and viewers there with it
//! (farview.rs `peer_lost`): a hole of some seconds must not cost them. A byte on it takes the doubt back; a new socket takes its place; else
//! peerws.rs `IDLE_TIMEOUT` ends it. With nobody waiting nothing is asked and nothing doubted.
//!
//! Slow is not silent. Any byte at the connection counts, also in the middle of a large message (`Counted`). The time begins when our ping was
//! written, behind everything before it, and grows by what we wrote that the other end has not confirmed yet, at `SLOWEST`: a pong brings back how
//! much was written before its ping. The time is counted in steps, so a pause of this program (or this computer) is one step, not silence.
use std::{
    pin::Pin,
    sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{io::{AsyncRead, AsyncWrite, ReadBuf}, sync::Notify, time::Instant};

const STEP: Duration = Duration::from_millis(100);
/// A socket that brought something in the last 2 s is not asked.
const QUIET: Duration = Duration::from_secs(2);
/// Steps without a byte after the ping left: 3 s.
const SILENT: u64 = 30;
/// Bytes a step on the slowest line that is still waited for: 8 KB/s.
const SLOWEST: u64 = 800;
/// So much written and not confirmed: a ping goes along, so that the time above does not grow for what has long arrived.
const CONFIRM: u64 = 16 << 10;
/// The end that did not dial the socket leaves the first dials to the one that did: two that cross could end each other.
const THEIRS: Duration = Duration::from_secs(10);

pub struct Life {
    t0: Instant,
    /// bytes that came, and when the last did (ms since `t0`)
    came: AtomicU64, last: AtomicU64,
    /// bytes written, how many of them a pong has confirmed, and how far the last ping reaches
    wrote: AtomicU64, confirmed: AtomicU64, asked: AtomicU64,
    /// pings that were written, and the bell for one
    pings: AtomicU64, wanted: Notify,
    /// who waits for an answer: (may be asked again elsewhere, may not)
    waiting: Mutex<(usize, usize)>, bell: Notify,
    /// since when the other end is in doubt (ms since `t0`, 0: it is not), and how often it has been
    doubt: AtomicU64, doubts: AtomicU64,
    over: AtomicBool, ended: Notify,
}
impl Life {
    pub fn new() -> Arc<Life> {
        Arc::new(Life { t0: Instant::now(), came: 0.into(), last: 0.into(), wrote: 0.into(), confirmed: 0.into(), asked: 0.into(), pings: 0.into(), wanted: Notify::new(),
            waiting: Default::default(), bell: Notify::new(), doubt: 0.into(), doubts: 0.into(), over: false.into(), ended: Notify::new() })
    }
    fn quiet(&self) -> Duration { (Instant::now() - self.t0).saturating_sub(Duration::from_millis(self.last.load(Relaxed))) }
    fn ms(&self) -> u64 { (Instant::now() - self.t0).as_millis() as u64 }
    fn read(&self, n: usize) {
        if n == 0 { return }
        self.came.fetch_add(n as u64, Relaxed); self.last.store(self.ms(), Relaxed);
        if self.doubt.load(Relaxed) != 0 { self.doubt.store(0, Relaxed); self.bell.notify_one(); }
    }
    pub fn doubted(&self) -> bool { self.doubt.load(Relaxed) != 0 }
    /// Whether a new socket is dialled beside this one. `ours`: this end dialled this one.
    pub fn dial(&self, ours: bool) -> bool {
        let d = self.doubt.load(Relaxed);
        d != 0 && (ours || self.ms().saturating_sub(d) >= THEIRS.as_millis() as u64)
    }

    // ---- the writer of the session ----
    /// Resolves when a ping is to go out.
    pub async fn ping_wanted(&self) { self.wanted.notified().await }
    /// What the next ping carries: how much was written before it.
    pub fn ping(&self) -> Vec<u8> { let n = self.wrote.load(Relaxed); self.asked.store(n, Relaxed); n.to_be_bytes().to_vec() }
    pub fn pinged(&self) { self.pings.fetch_add(1, Relaxed); }
    /// After something was written: enough of it for a ping of its own.
    pub fn wants_confirming(&self) -> bool { self.wrote.load(Relaxed) - self.asked.load(Relaxed) >= CONFIRM }
    /// A pong with what our ping carried.
    pub fn ponged(&self, b: &[u8]) { if let Ok(b) = <[u8; 8]>::try_from(b) { let n = u64::from_be_bytes(b); if n <= self.wrote.load(Relaxed) { self.confirmed.fetch_max(n, Relaxed); } } }

    // ---- who waits ----
    /// Held while an answer is waited for. `twice`: the request may go over the other road although this one may have arrived. None: in doubt, it is
    /// not to go into this socket.
    pub fn wait(self: &Arc<Life>, twice: bool) -> Option<Waiting> {
        // (under this lock, as `raise`: nobody begins to wait unseen by it)
        let mut w = self.waiting.lock().unwrap();
        if self.doubted() { return None }
        if twice { w.0 += 1 } else { w.1 += 1 }
        self.bell.notify_one();
        Some(Waiting(self.clone(), twice, self.doubts.load(Relaxed)))
    }
    fn raise(&self, came: u64) -> bool {
        let w = self.waiting.lock().unwrap();
        if w.0 == 0 || w.1 > 0 || self.doubted() || self.came.load(Relaxed) != came { return false }
        self.doubts.fetch_add(1, Relaxed); self.doubt.store(self.ms().max(1), Relaxed);
        self.ended.notify_waiters();
        true
    }
    /// The session is over: whoever waits is told (`Waiting::given_up`).
    pub fn end(&self) { self.over.store(true, Relaxed); self.ended.notify_waiters() }
    fn anyone(&self) -> bool { let w = self.waiting.lock().unwrap(); w.0 > 0 && w.1 == 0 && !self.doubted() }

    /// Resolves when the other end has come in doubt; who waited is told. Polled in the session's reader, so that what waits there unread is never
    /// silence.
    pub async fn silence(&self) {
        loop {
            if !self.anyone() { self.bell.notified().await; continue }
            if let Some(d) = QUIET.checked_sub(self.quiet()).filter(|d| !d.is_zero()) { tokio::time::sleep(d).await; continue }
            if let Some(came) = self.silent().await { if self.raise(came) { return } }
        }
    }
    /// One ping: the bytes that had come before it when nothing at all came after it. None: something came, or nobody waits any more.
    async fn silent(&self) -> Option<u64> {
        let (came, pings) = (self.came.load(Relaxed), self.pings.load(Relaxed));
        self.wanted.notify_one();
        let (mut steps, mut most) = (0, None);
        loop {
            tokio::time::sleep(STEP).await;
            if self.came.load(Relaxed) != came || !self.anyone() { return None }
            // (not written yet: something large is still going out before it)
            if self.pings.load(Relaxed) == pings { continue }
            let most = *most.get_or_insert_with(|| SILENT + (self.wrote.load(Relaxed) - self.confirmed.load(Relaxed)) / SLOWEST);
            steps += 1;
            if steps >= most { return Some(came) }
        }
    }
}
pub struct Waiting(Arc<Life>, bool, u64);
impl Waiting {
    /// Resolves when no answer is to be waited for on this socket: it came in doubt since, or the session is over.
    pub async fn given_up(&self) {
        let n = self.0.ended.notified(); tokio::pin!(n); n.as_mut().enable();
        if !self.0.over.load(Relaxed) && self.0.doubts.load(Relaxed) == self.2 { n.await }
    }
}
impl Drop for Waiting {
    fn drop(&mut self) {
        { let mut w = self.0.waiting.lock().unwrap(); if self.1 { w.0 -= 1 } else { w.1 -= 1 } }
        self.0.bell.notify_one();
    }
}

/// The connection under a session, with its bytes counted.
pub struct Counted<S>(pub S, pub Arc<Life>);
impl<S: AsyncRead + Unpin> AsyncRead for Counted<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let had = buf.filled().len();
        let r = Pin::new(&mut self.0).poll_read(cx, buf);
        self.1.read(buf.filled().len() - had);
        r
    }
}
impl<S: AsyncWrite + Unpin> AsyncWrite for Counted<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.0).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &r { self.1.wrote.fetch_add(*n as u64, Relaxed); }
        r
    }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[std::io::IoSlice<'_>]) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.0).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = &r { self.1.wrote.fetch_add(*n as u64, Relaxed); }
        r
    }
    fn is_write_vectored(&self) -> bool { self.0.is_write_vectored() }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> { Pin::new(&mut self.0).poll_flush(cx) }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> { Pin::new(&mut self.0).poll_shutdown(cx) }
}

#[cfg(test)]
mod tests;
