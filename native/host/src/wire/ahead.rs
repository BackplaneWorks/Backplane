//! What a window sends, read beside its connection's loop. A ping is answered by whoever reads the socket, and the loop reads nothing while a
//! request runs in it: a window could not tell a hub that is busy from one that is gone. Here a task of its own reads on and keeps what comes, in
//! order, for the loop. It keeps `MESSAGES` and `BYTES` at most and then stops reading, as the loop did from the first message on.
use futures_util::{Sink, Stream, StreamExt};
use std::{pin::Pin, sync::Arc, task::{ready, Context, Poll}, time::Duration};
use tokio::{sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore}, task::JoinHandle, time::Instant};
use tokio_tungstenite::tungstenite::{Error, Message};

const MESSAGES: usize = 256;
/// Two of the largest frames a window may send.
const BYTES: usize = 1 << 20;

pub struct Ahead { kept: mpsc::Receiver<(Result<Message, Error>, OwnedSemaphorePermit)>, reader: JoinHandle<()> }
impl Ahead {
    pub fn of(mut from: impl Stream<Item = Result<Message, Error>> + Unpin + Send + 'static, gone: oneshot::Receiver<Instant>) -> Ahead {
        let (keep, kept) = mpsc::channel(MESSAGES); let room = Arc::new(Semaphore::new(BYTES));
        let reader = tokio::spawn(async move {
            // Stop taking input two seconds after the first failed write, even if input
            // never runs dry. Never cancel delivery of a frame we already read.
            let stop = async {
                if let Ok(at) = gone.await {
                    if at > Instant::now() { tokio::time::sleep_until(at).await; }
                }
            };
            tokio::pin!(stop);
            loop {
                let read = async {
                    let slot = keep.reserve().await.ok()?;
                    if room.available_permits() == 0 { drop(room.acquire().await.ok()?); }
                    Some((slot, from.next().await?))
                };
                let Some((slot, m)) = (tokio::select! {
                    biased;
                    _ = &mut stop => return,
                    next = read => next,
                }) else { return };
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
}
/// The reader ends with its connection.
impl Drop for Ahead { fn drop(&mut self) { self.reader.abort() } }

/// The way to a client that may have left. The reader sees a client leave while requests it sent before still wait, and from then on every write
/// fails: the loop would end at the first answer and lose them. What cannot be sent is dropped here instead; the connection ends when the loop
/// reaches the end in `Ahead`. Only the first failure sets the reader deadline.
pub struct Out<S> { to: S, deadline: Option<oneshot::Sender<Instant>> }
const LAST: Duration = Duration::from_secs(2);
impl<S> Out<S> {
    pub fn new(to: S) -> (Self, oneshot::Receiver<Instant>) {
        let (tx, rx) = oneshot::channel();
        (Self { to, deadline: Some(tx) }, rx)
    }
    fn sent(&mut self, r: Result<(), Error>) -> Result<(), Error> {
        if r.is_err() {
            if let Some(tx) = self.deadline.take() { let _ = tx.send(Instant::now() + LAST); }
        }
        Ok(())
    }
    fn left(&self) -> bool { self.deadline.is_none() }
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
        let (mut c, _tx, rx) = pair().await; let (_out, gone) = Out::new(_tx); let mut a = Ahead::of(rx, gone);
        c.send(word(1)).await.unwrap(); ping(&mut c).await; assert!(pong(&mut c, 2000).await);
        c.send(word(2)).await.unwrap(); ping(&mut c).await; assert!(pong(&mut c, 2000).await);
        assert_eq!((a.next().await.unwrap().unwrap(), a.next().await.unwrap().unwrap()), (word(1), word(2)), "and the pings are not among it");
    }
    /// The client sends and leaves before the first was taken: everything is there, then the end. Answers to it fail nobody.
    #[tokio::test] async fn a_client_that_sends_and_leaves_loses_nothing() {
        for closes in [true, false] {
            let (mut c, tx, rx) = pair().await; let (mut tx, gone) = Out::new(tx); let mut a = Ahead::of(rx, gone);
            for i in 0..100 { c.send(word(i)).await.unwrap() }
            if closes { c.close(None).await.unwrap() } drop(c);
            tokio::time::sleep(Duration::from_millis(100)).await;
            for i in 0..100 { assert_eq!(a.next().await.unwrap().unwrap(), word(i)); for _ in 0..3 { tx.send(word(i)).await.unwrap() } }
            assert!(!matches!(a.next().await, Some(Ok(m)) if !m.is_close()), "the end after all of it"); assert!(a.next().await.is_none());
            assert!(tx.left(), "a write failed on the way");
        }
    }
    /// Full: it reads no further (no pong either) until the loop takes some, and nothing is lost or changes places.
    #[tokio::test] async fn it_keeps_so_many_messages_and_bytes_and_no_more() {
        for (n, size, held) in [(MESSAGES + 40, 1, MESSAGES), (12, 200_000, BYTES / 200_000)] {
            let (mut c, _tx, rx) = pair().await; let (_out, gone) = Out::new(_tx); let mut a = Ahead::of(rx, gone);
            let sent = tokio::spawn(async move { for i in 0..n { let mut b = vec![0u8; size.max(2)]; b[..2].copy_from_slice(&(i as u16).to_be_bytes()); c.send(Message::Binary(b.into())).await.unwrap() } ping(&mut c).await; c });
            tokio::time::sleep(Duration::from_millis(300)).await;
            let held = held.min(BYTES / size.max(2)); assert_eq!(a.kept.len(), held, "{size} bytes each");
            let got = async { for i in 0..n { let Message::Binary(b) = a.next().await.unwrap().unwrap() else { panic!() }; assert_eq!((u16::from_be_bytes([b[0], b[1]]) as usize, b.len()), (i, size.max(2))) } };
            let (_, c) = tokio::join!(got, sent); assert!(pong(&mut c.unwrap(), 2000).await, "read on");
        }
    }
    /// No pong while it is full.
    #[tokio::test] async fn full_it_answers_no_ping() {
        let (mut c, _tx, rx) = pair().await; let (_out, gone) = Out::new(_tx); let mut a = Ahead::of(rx, gone);
        for i in 0..MESSAGES { c.send(word(i)).await.unwrap() } ping(&mut c).await;
        assert!(!pong(&mut c, 300).await); a.next().await.unwrap().unwrap(); assert!(pong(&mut c, 2000).await);
    }
    /// The reader ends with its connection: idle, full, or with a client that left.
    #[tokio::test] async fn no_task_is_left() {
        let alive = || tokio::runtime::Handle::current().metrics().num_alive_tasks(); let before = alive();
        for case in 0..3 {
            let (mut c, tx, rx) = pair().await; let (tx, gone) = Out::new(tx); let a = Ahead::of(rx, gone); assert_eq!(alive(), before + 1);
            if case == 1 { for i in 0..MESSAGES + 9 { c.send(word(i)).await.unwrap() } }
            if case == 2 { drop(c) }
            tokio::time::sleep(Duration::from_millis(50)).await; drop((a, tx));
            for _ in 0..100 { if alive() == before { break } tokio::time::sleep(Duration::from_millis(5)).await } assert_eq!(alive(), before, "case {case}");
        }
    }
    #[tokio::test(start_paused = true)]
    async fn failed_writer_stops_new_reads_and_drains_the_fifo() {
        for busy in [false, true] {
            let broken = futures_util::sink::unfold((), |(), _: Message| async { Err::<(), _>(Error::ConnectionClosed) });
            let (mut tx, gone) = Out::new(Box::pin(broken));
            let input = futures_util::stream::iter((0..if busy { usize::MAX } else { 0 }).map(|i| Ok(word(i))))
                .chain(futures_util::stream::pending());
            let mut a = Ahead::of(input, gone);
            tx.send(word(0)).await.unwrap();
            tokio::time::advance(LAST / 2).await;
            let mut taken = 0;
            if busy {
                for i in 0..10 {
                    assert_eq!(a.next().await.unwrap().unwrap(), word(i));
                    taken += 1;
                }
                while a.kept.len() < MESSAGES { tokio::task::yield_now().await; }
            }
            tx.send(word(1)).await.unwrap(); // no extension
            tokio::time::advance(LAST / 2 + Duration::from_millis(1)).await;
            for _ in 0..10 { if a.reader.is_finished() { break } tokio::task::yield_now().await; }
            assert!(a.reader.is_finished(), "reader still accepting input, busy={busy}");
            if busy {
                for i in taken..taken + MESSAGES { assert_eq!(a.next().await.unwrap().unwrap(), word(i)); }
            }
            assert!(a.next().await.is_none());
        }
    }
}
