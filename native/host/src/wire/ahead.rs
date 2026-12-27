//! What a window sends, read beside its connection's loop. A ping is answered by whoever reads the socket, and the loop reads nothing while a
//! request runs in it: a window could not tell a hub that is busy from one that is gone. Here a task of its own reads on and keeps what comes, in
//! order, for the loop. It keeps `MESSAGES` and `BYTES` at most and then stops reading, as the loop did from the first message on.
use futures_util::{Sink, Stream, StreamExt};
use std::{future::Future, pin::Pin, sync::{Arc, OnceLock}, task::{ready, Context, Poll}, time::Duration};
use tokio::{sync::{mpsc, OwnedSemaphorePermit, Semaphore}, task::JoinHandle, time::Instant};
use tokio_tungstenite::tungstenite::{Error, Message};

const MESSAGES: usize = 256;
/// Two of the largest frames a window may send.
const BYTES: usize = 1 << 20;

pub struct Ahead { kept: mpsc::Receiver<(Result<Message, Error>, OwnedSemaphorePermit)>, reader: JoinHandle<()> }
impl Ahead {
    pub fn of(mut from: impl Stream<Item = Result<Message, Error>> + Unpin + Send + 'static) -> Ahead {
        let (keep, kept) = mpsc::channel(MESSAGES); let room = Arc::new(Semaphore::new(BYTES));
        let reader = tokio::spawn(async move {
            while let Ok(slot) = keep.reserve().await {
                // Never read past a full queue. The next frame's exact size is known only once read.
                if room.available_permits() == 0 { drop(room.acquire().await.unwrap()); }
                let Some(m) = from.next().await else { return };
                let (size, last) = match &m { Ok(Message::Ping(_) | Message::Pong(_)) => continue, Ok(m) => (m.len(), m.is_close()), Err(_) => (0, true) };
                // the place first: a message that finds none waits here, and nothing after it is read
                let Ok(place) = room.clone().acquire_many_owned(size.clamp(1, BYTES) as u32).await else { return };
                slot.send((m, place)); if last { return }
            }
        });
        Ahead { kept, reader }
    }
    /// The next message; a close, an error or the end (None) comes after everything sent before it.
    pub async fn next(&mut self) -> Option<Result<Message, Error>> { self.kept.recv().await.map(|(m, _)| m) }
    pub fn is_empty(&self) -> bool { self.kept.is_empty() }
}
/// The reader ends with its connection.
impl Drop for Ahead { fn drop(&mut self) { self.reader.abort() } }

/// The way to a client that may have left. The reader sees a client leave while requests it sent before still wait, and from then on every write
/// fails: the loop would end at the first answer and lose them. What cannot be sent is dropped here instead; the connection ends when the loop
/// reaches the end in `Ahead`, or by `Gone::over`.
pub struct Out<S> { to: S, gone: Gone }
#[derive(Clone, Default)]
pub struct Gone(Arc<OnceLock<Instant>>);
/// How long the loop waits for the end to be read after a write failed: it comes at once, unless only the way out broke.
const LAST: Duration = Duration::from_secs(2);
impl Gone {
    /// Writes fail, and nothing more was read since. (Not asked while `Ahead` holds messages.)
    pub fn over(&self) -> impl Future<Output = ()> { let at = self.0.get().copied(); async move { match at { Some(at) => tokio::time::sleep_until(at + LAST).await, None => std::future::pending().await } } }
}
impl<S> Out<S> {
    pub fn new(to: S) -> (Self, Gone) { let gone = Gone::default(); (Self { to, gone: gone.clone() }, gone) }
    fn sent(&self, r: Result<(), Error>) -> Result<(), Error> { if r.is_err() { let _ = self.gone.0.set(Instant::now()); } Ok(()) }
    fn left(&self) -> bool { self.gone.0.get().is_some() }
}
impl<S: Sink<Message, Error = Error> + Unpin> Sink<Message> for Out<S> {
    type Error = Error;
    fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Error>> { if self.left() { return Poll::Ready(Ok(())) } let r = ready!(Pin::new(&mut self.to).poll_ready(cx)); Poll::Ready(self.sent(r)) }
    fn start_send(mut self: Pin<&mut Self>, m: Message) -> Result<(), Error> { if self.left() { return Ok(()) } let r = Pin::new(&mut self.to).start_send(m); self.sent(r) }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Error>> { if self.left() { return Poll::Ready(Ok(())) } let r = ready!(Pin::new(&mut self.to).poll_flush(cx)); Poll::Ready(self.sent(r)) }
    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Error>> { if self.left() { return Poll::Ready(Ok(())) } let r = ready!(Pin::new(&mut self.to).poll_close(cx)); Poll::Ready(self.sent(r)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream::{SplitSink, SplitStream}, SinkExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::{accept_async, client_async, WebSocketStream};

    type Ws = WebSocketStream<TcpStream>;
    /// A client, and the hub's two halves of its connection.
    async fn pair() -> (Ws, SplitSink<Ws, Message>, SplitStream<Ws>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let at = l.local_addr().unwrap();
        let (client, hub) = tokio::join!(async { client_async(format!("ws://{at}/"), TcpStream::connect(at).await.unwrap()).await.unwrap().0 }, async { accept_async(l.accept().await.unwrap().0).await.unwrap() });
        let (tx, rx) = hub.split(); (client, tx, rx)
    }
    /// Whether a pong comes within `ms`.
    async fn pong(c: &mut Ws, ms: u64) -> bool { matches!(tokio::time::timeout(Duration::from_millis(ms), c.next()).await, Ok(Some(Ok(Message::Pong(_))))) }
    async fn ping(c: &mut Ws) { c.send(Message::Ping(vec![1].into())).await.unwrap() }
    fn word(i: usize) -> Message { Message::Text(i.to_string().into()) }

    #[tokio::test] async fn a_ping_is_answered_while_nobody_takes_what_was_sent() {
        let (mut c, _tx, rx) = pair().await; let mut a = Ahead::of(rx);
        c.send(word(1)).await.unwrap(); ping(&mut c).await; assert!(pong(&mut c, 2000).await);
        c.send(word(2)).await.unwrap(); ping(&mut c).await; assert!(pong(&mut c, 2000).await);
        assert_eq!((a.next().await.unwrap().unwrap(), a.next().await.unwrap().unwrap()), (word(1), word(2)), "and the pings are not among it");
    }
    /// The client sends and leaves before the first was taken: everything is there, then the end. Answers to it fail nobody.
    #[tokio::test] async fn a_client_that_sends_and_leaves_loses_nothing() {
        for closes in [true, false] {
            let (mut c, tx, rx) = pair().await; let mut a = Ahead::of(rx); let (mut tx, gone) = Out::new(tx);
            for i in 0..100 { c.send(word(i)).await.unwrap() }
            if closes { c.close(None).await.unwrap() } drop(c);
            tokio::time::sleep(Duration::from_millis(100)).await;
            for i in 0..100 { assert_eq!(a.next().await.unwrap().unwrap(), word(i)); for _ in 0..3 { tx.send(word(i)).await.unwrap() } }
            assert!(!matches!(a.next().await, Some(Ok(m)) if !m.is_close()), "the end after all of it"); assert!(a.next().await.is_none());
            assert!(gone.0.get().is_some(), "a write failed on the way");
        }
    }
    /// Full: it reads no further (no pong either) until the loop takes some, and nothing is lost or changes places.
    #[tokio::test] async fn it_keeps_so_many_messages_and_bytes_and_no_more() {
        for (n, size, held) in [(MESSAGES + 40, 1, MESSAGES), (12, 200_000, BYTES / 200_000)] {
            let (mut c, _tx, rx) = pair().await; let mut a = Ahead::of(rx);
            let sent = tokio::spawn(async move { for i in 0..n { let mut b = vec![0u8; size.max(2)]; b[..2].copy_from_slice(&(i as u16).to_be_bytes()); c.send(Message::Binary(b.into())).await.unwrap() } ping(&mut c).await; c });
            tokio::time::sleep(Duration::from_millis(300)).await;
            let held = held.min(BYTES / size.max(2)); assert_eq!(a.kept.len(), held, "{size} bytes each");
            let got = async { for i in 0..n { let Message::Binary(b) = a.next().await.unwrap().unwrap() else { panic!() }; assert_eq!((u16::from_be_bytes([b[0], b[1]]) as usize, b.len()), (i, size.max(2))) } };
            let (_, c) = tokio::join!(got, sent); assert!(pong(&mut c.unwrap(), 2000).await, "read on");
        }
    }
    /// No pong while it is full.
    #[tokio::test] async fn full_it_answers_no_ping() {
        let (mut c, _tx, rx) = pair().await; let mut a = Ahead::of(rx);
        for i in 0..MESSAGES { c.send(word(i)).await.unwrap() } ping(&mut c).await;
        assert!(!pong(&mut c, 300).await); a.next().await.unwrap().unwrap(); assert!(pong(&mut c, 2000).await);
    }
    /// The reader ends with its connection: idle, full, or with a client that left.
    #[tokio::test] async fn no_task_is_left() {
        let alive = || tokio::runtime::Handle::current().metrics().num_alive_tasks(); let before = alive();
        for case in 0..3 {
            let (mut c, tx, rx) = pair().await; let a = Ahead::of(rx); assert_eq!(alive(), before + 1);
            if case == 1 { for i in 0..MESSAGES + 9 { c.send(word(i)).await.unwrap() } }
            if case == 2 { drop(c) }
            tokio::time::sleep(Duration::from_millis(50)).await; drop((a, tx));
            for _ in 0..100 { if alive() == before { break } tokio::time::sleep(Duration::from_millis(5)).await } assert_eq!(alive(), before, "case {case}");
        }
    }
    /// Only the way out broke, and nothing says the end: the loop goes on for a moment, not for ever.
    #[tokio::test(start_paused = true)] async fn a_client_that_takes_nothing_more_is_let_go() {
        let (_, gone) = Out::new(()); assert!(tokio::time::timeout(Duration::from_secs(60), gone.over()).await.is_err(), "nothing failed");
        let _ = gone.0.set(Instant::now()); let t = Instant::now(); gone.over().await; assert!(t.elapsed() >= LAST);
    }
}
