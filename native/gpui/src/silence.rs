//! Whether the hub has gone silent on a connection that is still open: something was sent and not one byte came since. A line that is cut says nothing of
//! it (the connection stays open, and the heartbeat gives it up only after 35 s), so the window says how long it has been waiting. Bytes count, not whole
//! frames: a board that takes half a minute over a slow line is no silence.
use std::{io, pin::Pin, sync::{Arc, Mutex}, task::{ready, Context, Poll}};
use tokio::{io::{AsyncRead, AsyncWrite, ReadBuf}, net::TcpStream, time::{Duration, Instant}};
use tokio_tungstenite::{tungstenite::{error::{Error, UrlError}, handshake::client::Request, protocol::WebSocketConfig}, MaybeTlsStream, WebSocketStream};

/// Said once nothing has come for this long after something was sent; said anew each `STEP`.
pub const AFTER: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_secs(1);

/// When the last byte came in.
#[derive(Clone)] pub struct Heard(Arc<Mutex<Instant>>);
impl Heard { pub fn at(&self) -> Instant { *self.0.lock().unwrap() } }
/// A socket that notes when bytes come in.
pub struct Line { socket: TcpStream, heard: Heard }
impl AsyncRead for Line {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.socket).poll_read(cx, buf))?;
        if buf.filled().len() > before { *self.heard.0.lock().unwrap() = Instant::now(); }
        Poll::Ready(Ok(()))
    }
}
impl AsyncWrite for Line {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> { Pin::new(&mut self.socket).poll_write(cx, b) }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> { Pin::new(&mut self.socket).poll_write_vectored(cx, b) }
    fn is_write_vectored(&self) -> bool { self.socket.is_write_vectored() }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> { Pin::new(&mut self.socket).poll_flush(cx) }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> { Pin::new(&mut self.socket).poll_shutdown(cx) }
}
/// `connect_async_with_config` with its Nagle switch off, over a `Line`.
pub async fn connect(req: Request, limits: WebSocketConfig) -> Result<(WebSocketStream<MaybeTlsStream<Line>>, Heard), Error> {
    let uri = req.uri(); let host = uri.host().ok_or(Error::Url(UrlError::NoHostName))?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 }); // i18n-ok: a URL's scheme
    let socket = TcpStream::connect(format!("{host}:{port}")).await?; socket.set_nodelay(true)?;
    let heard = Heard(Arc::new(Mutex::new(Instant::now())));
    let (ws, _) = tokio_tungstenite::client_async_tls_with_config(req, Line { socket, heard: heard.clone() }, Some(limits), None).await?;
    Ok((ws, heard))
}

/// What a connection waits for. `sent` and `heard` are times on it; the clock is passed in.
#[derive(Default)] pub struct Silence { owed: Option<Instant>, said: Option<u64> }
impl Silence {
    /// Something went out at `now`: the wait counts from the first thing sent after the last byte that came.
    pub fn sent(&mut self, now: Instant, heard: Instant) { if self.owed.is_none_or(|at| at <= heard) { self.owed = Some(now); } }
    /// Since when something is waited for: None once a byte came after it was sent.
    pub fn owed(&self, heard: Instant) -> Option<Instant> { self.owed.filter(|at| *at > heard) }
    /// When to look next: None while nothing is waited for, and then nothing wakes the window.
    pub fn look(&self, heard: Instant) -> Option<Instant> {
        let at = self.owed(heard)?;
        Some(self.said.map_or(at + AFTER, |s| at + Duration::from_secs(s) + STEP))
    }
    /// What the window is to be told now, when that changed: Some(Some(6)) six seconds without a word, Some(None) the hub is heard again.
    pub fn news(&mut self, now: Instant, heard: Instant) -> Option<Option<u64>> {
        let secs = self.owed(heard).map(|at| now.saturating_duration_since(at)).filter(|d| *d >= AFTER).map(|d| d.as_secs());
        (secs != self.said).then(|| { self.said = secs; secs })
    }
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn a_wait_is_said_after_five_seconds_counted_and_taken_back() {
        let t = Instant::now(); let at = |s: u64| t + Duration::from_secs(s); let mut q = Silence::default();
        assert_eq!((q.look(at(0)), q.news(at(60), at(0))), (None, None), "nothing was sent: nothing to look for, however long");
        q.sent(at(10), at(0)); q.sent(at(12), at(0)); assert_eq!(q.look(at(0)), Some(at(15)), "from the first thing sent");
        assert_eq!(q.news(at(14), at(0)), None);
        assert_eq!(q.news(at(15), at(0)), Some(Some(5))); assert_eq!(q.news(at(15), at(0)), None, "said once"); assert_eq!(q.look(at(0)), Some(at(16)));
        assert_eq!(q.news(at(16), at(0)), Some(Some(6)));
        assert_eq!(q.look(at(17)), None, "a byte came: no more looks"); assert_eq!(q.news(at(17), at(17)), Some(None)); assert_eq!(q.news(at(18), at(17)), None);
        q.sent(at(20), at(17)); assert_eq!(q.look(at(17)), Some(at(25)), "a new wait counts from its own start");
        assert_eq!(q.look(at(21)), None, "answered in time: never said"); assert_eq!(q.news(at(30), at(21)), None);
    }
}
