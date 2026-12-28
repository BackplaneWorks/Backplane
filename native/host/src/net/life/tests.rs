use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The session's writer: sends the pings that are wanted, and the other end answers them when `answers`.
fn writer(l: &Arc<Life>, answers: bool) {
    let l = l.clone();
    tokio::spawn(async move { loop { l.ping_wanted().await; let p = l.ping(); l.pinged(); if answers { l.ponged(&p); l.read(10) } } });
}
fn pings(l: &Life) -> u64 { l.pings.load(Relaxed) }
/// Seconds of the held clock until the other end is in doubt; None: not within ten minutes.
async fn doubt_after(l: &Arc<Life>) -> Option<f64> {
    let t = Instant::now();
    tokio::time::timeout(Duration::from_secs(600), l.silence()).await.ok().map(|_| (Instant::now() - t).as_secs_f64())
}

#[tokio::test(start_paused = true)] async fn a_silent_line_is_doubted_three_seconds_after_the_ping_and_only_while_somebody_waits() {
    let l = Life::new(); writer(&l, false);
    assert_eq!((doubt_after(&l).await, pings(&l)), (None, 0), "nobody waits: nothing is asked");
    let w = l.wait(true).unwrap();
    let t = doubt_after(&l).await.unwrap(); assert!((3.0..3.3).contains(&t), "{t}"); assert_eq!(pings(&l), 1);
    drop(w); assert_eq!(doubt_after(&l).await, None);
}
/// In doubt nobody waits on it any more; one byte takes the doubt back. The end that did not dial it dials beside it only after 10 s.
#[tokio::test(start_paused = true)] async fn one_byte_takes_the_doubt_back() {
    let l = Life::new(); writer(&l, false); let w = l.wait(true).unwrap();
    assert!(!l.dial(true)); doubt_after(&l).await.unwrap(); w.given_up().await;
    assert!(l.doubted() && l.wait(true).is_none() && l.wait(false).is_none());
    assert!(l.dial(true) && !l.dial(false)); tokio::time::sleep(THEIRS).await; assert!(l.dial(false));
    l.read(1); assert!(!l.doubted() && !l.dial(true));
    w.given_up().await; // (who waited then was told, and is told still)
    let n = l.wait(true).unwrap(); assert!(tokio::time::timeout(Duration::from_secs(1), n.given_up()).await.is_err());
}
/// TLS writes its records with one call, so they go out as one packet: all of them are handed on and counted.
#[tokio::test] async fn a_write_of_several_pieces_stays_one() {
    struct Many(usize);
    impl AsyncWrite for Many {
        fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<std::io::Result<usize>> { Poll::Ready(Ok(b.len())) }
        fn poll_write_vectored(mut self: Pin<&mut Self>, _: &mut Context<'_>, b: &[std::io::IoSlice<'_>]) -> Poll<std::io::Result<usize>> { self.0 += 1; Poll::Ready(Ok(b.iter().map(|b| b.len()).sum())) }
        fn is_write_vectored(&self) -> bool { true }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> { Poll::Ready(Ok(())) }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> { Poll::Ready(Ok(())) }
    }
    let l = Life::new(); let mut c = Counted(Many(0), l.clone());
    let n = c.write_vectored(&[std::io::IoSlice::new(&[1; 5]), std::io::IoSlice::new(&[2; 7])]).await.unwrap();
    assert_eq!((c.is_write_vectored(), n, c.0.0, l.wrote.load(Relaxed)), (true, 12, 1, 12));
}
#[tokio::test(start_paused = true)] async fn an_owner_that_answers_pings_is_waited_for_as_long_as_it_takes() {
    let l = Life::new(); writer(&l, true); let _w = l.wait(true).unwrap();
    assert_eq!(doubt_after(&l).await, None);
    assert!((200..=300).contains(&pings(&l)), "one each 2 s: {}", pings(&l));
}
/// A large answer over a slow relay: the pong stands behind it, its bytes come one by one.
#[tokio::test(start_paused = true)] async fn any_byte_is_life() {
    let l = Life::new(); writer(&l, false); let _w = l.wait(true).unwrap();
    let (near, mut far) = tokio::io::duplex(64); let mut near = Counted(near, l.clone());
    tokio::spawn(async move { let mut b = [0]; while near.read_exact(&mut b).await.is_ok() {} });
    let far = tokio::spawn(async move { for _ in 0..100 { tokio::time::sleep(Duration::from_millis(2900)).await; far.write_all(&[1]).await.unwrap() } far });
    let t = doubt_after(&l).await.unwrap(); assert!((290.0..296.0).contains(&t), "{t}"); drop(far);
}
#[tokio::test(start_paused = true)] async fn the_time_begins_when_the_ping_has_left() {
    let l = Life::new(); let _w = l.wait(true).unwrap();
    assert_eq!(doubt_after(&l).await, None, "an upload is still going out before it");
    writer(&l, false); assert!(doubt_after(&l).await.is_some());
}
/// 256 KB that the kernel took at once and a slow line still carries: 32 s more. Confirmed by a pong: none.
#[tokio::test(start_paused = true)] async fn an_upload_on_its_way_gives_the_line_its_time() {
    for confirmed in [false, true] {
        let l = Life::new(); writer(&l, false); let _w = l.wait(true).unwrap();
        let (near, _far) = tokio::io::duplex(1 << 20); let mut near = Counted(near, l.clone());
        near.write_all(&vec![0; 256 << 10]).await.unwrap(); assert!(l.wants_confirming());
        let p = l.ping(); assert!(!l.wants_confirming());
        if confirmed { l.ponged(&p) }
        let t = doubt_after(&l).await.unwrap();
        assert!(if confirmed { (4.9..5.3).contains(&t) } else { (37.0..39.0).contains(&t) }, "{confirmed} {t}");
    }
}
/// What must not run twice waits on an owner that would do so; it holds back the judgement for the others on that socket too.
#[tokio::test(start_paused = true)] async fn nothing_is_doubted_while_a_change_waits_that_could_run_twice() {
    let l = Life::new(); writer(&l, false);
    let (change, _read) = (l.wait(false).unwrap(), l.wait(true).unwrap());
    assert_eq!((doubt_after(&l).await, pings(&l)), (None, 0));
    drop(change); assert!(doubt_after(&l).await.is_some());
}
#[tokio::test(start_paused = true)] async fn who_waits_is_told_the_end_also_when_it_was_before() {
    let l = Life::new(); let w = l.wait(true).unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(60), w.given_up()).await.is_err());
    let e = l.clone(); tokio::spawn(async move { tokio::time::sleep(Duration::from_secs(1)).await; e.end() });
    w.given_up().await; w.given_up().await; l.wait(true).unwrap().given_up().await;
}
