//! `/file` and `files.get` of a thread on another machine, over a real `/far/ws` between two hubs with a line of a chosen speed between them.
use super::*;
use crate::net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra, Node}, peerws};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Instant;

const MB: u64 = 1 << 20;

/// `a` asks, `b` has the files; what `b` sends goes at `rate` bytes a second, in one queue (0: as fast as it can).
struct Two { a: Node, b: Node, sa: Arc<FarSync>, link: String, url: String, rate: Arc<AtomicU64>, dir: crate::plat::tmp::TempDir }

async fn two(tag: &str, speed: u64) -> Two {
    let (a, b) = (node_extra(&format!("{tag}-a"), false, false, None).await, node_extra(&format!("{tag}-b"), false, false, None).await);
    know(&a, &b); know(&b, &a);
    let link = link_by_code(&b, &a).await;
    let (sa, sb) = (FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone()), FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone()));
    a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
    b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
    peerws::start(&a.hub, sa.clone()); peerws::start(&b.hub, sb.clone());
    // (not under a home: nothing there is served)
    let dir = crate::plat::tmp::canonical(&format!("{tag}-proj"));
    b.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":dir.to_string_lossy(),"at":1})).await.unwrap();
    b.hub.commit(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":2})).await.unwrap();
    refresh(&b.hub).await;
    // (what `b` shares: without it every request is "not ready")
    let feed = crate::net::feed::Feed::new(); feed.start(&b.hub).await; let _ = sb.feed.set(feed);
    let hub_l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let hub_at = hub_l.local_addr().unwrap();
    let h = b.hub.clone();
    tokio::spawn(async move { while let Ok((s, _)) = hub_l.accept().await { let h = h.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
    let line = TcpListener::bind("127.0.0.1:0").await.unwrap(); let url = format!("http://{}", line.local_addr().unwrap());
    let rate = Arc::new(AtomicU64::new(0)); let r2 = rate.clone();
    tokio::spawn(async move { while let Ok((near, _)) = line.accept().await {
        let far = TcpStream::connect(hub_at).await.unwrap();
        let ((nr, nw), (fr, fw)) = (near.into_split(), far.into_split());
        tokio::spawn(pass(nr, fw, Arc::new(AtomicU64::new(0)))); tokio::spawn(pass(fr, nw, r2.clone()));
    } });
    let t = Two { a, b, sa, link, url, rate, dir };
    t.connect().await;
    t.rate.store(speed, SeqCst);
    t
}
async fn pass(mut r: tokio::net::tcp::OwnedReadHalf, mut w: tokio::net::tcp::OwnedWriteHalf, rate: Arc<AtomicU64>) {
    let (mut free, mut b) = (Instant::now(), vec![0u8; 16 << 10]);
    while let Ok(n) = r.read(&mut b).await {
        if n == 0 { return }
        let v = rate.load(SeqCst);
        if v > 0 {
            // (a late wake is made up for; a line that was idle has saved nothing)
            if free + Duration::from_millis(50) < Instant::now() { free = Instant::now() }
            free += Duration::from_secs_f64(n as f64 / v as f64);
            tokio::time::sleep_until(free).await;
        }
        if w.write_all(&b[..n]).await.is_err() { return }
    }
}
fn noise(n: u64) -> Vec<u8> { let mut x = 88172645463325252u64; (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect() }

impl Two {
    async fn connect(&self) {
        let (h, s, l, u) = (self.a.hub.clone(), self.sa.clone(), self.link.clone(), self.url.clone());
        tokio::spawn(async move { let _ = peerws::connect_outbound(h, s, l, u).await; });
        for _ in 0..3000 {
            if peerws::supports_blob_rpc(&self.a.home, &self.link) && peerws::supports_blob_rpc(&self.b.home, &self.link) { return }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the two hubs hold no socket");
    }
    fn file(&self, name: &str, size: u64) -> Vec<u8> { let d = noise(size); std::fs::write(self.dir.join(name), &d).unwrap(); d }
    /// The file as a client of `a` gets it.
    async fn get(&self, name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        serve_file(&self.a.hub, &mut out, Who::Native, &Req::new("GET", &format!("/file?thread={}~t1&path={name}", self.link), vec![])).await.unwrap();
        body(out)
    }
    /// The same for a client that stops reading after `n` bytes. No piece is under way then: all of a batch are here before any is written.
    async fn held(&self, name: &str, n: u64) -> Held {
        let (mut w, mut rest) = tokio::io::duplex(16 << 10);
        let (hub, req) = (self.a.hub.clone(), Req::new("GET", &format!("/file?thread={}~t1&path={name}", self.link), vec![]));
        tokio::spawn(async move { let _ = serve_file(&hub, &mut w, Who::Native, &req).await; });
        let mut out = vec![0; n as usize];
        rest.read_exact(&mut out).await.expect("it broke off");
        Held { out, rest }
    }
    /// The socket ends and a new one takes its place.
    async fn new_socket(&self) {
        peerws::disconnect(&self.a.home, &self.link); peerws::disconnect(&self.b.home, &self.link);
        for _ in 0..500 { if !peerws::connected(&self.a.home, &self.link) && !peerws::connected(&self.b.home, &self.link) { break } tokio::time::sleep(Duration::from_millis(20)).await }
        self.connect().await;
    }
    /// How many large pieces `a` asked for at once, each time it asked for any since the last look.
    fn large(&self) -> Vec<usize> {
        let mut all = peerws::PIECES.lock().unwrap();
        let (mut large, mut now) = (vec![], 0);
        for (_, _, what) in all.iter().filter(|p| p.0 == self.a.home) {
            match what { Some(p) => if p.1 > 256 << 10 { now += 1 }, None => if now > 0 { large.push(now); now = 0 } }
        }
        all.retain(|p| p.0 != self.a.home);
        large
    }
    /// The file as the viewer of `a` gets it (`files.get`).
    async fn copy(&self, name: &str) -> Result<Arc<Vec<u8>>, String> { crate::net::farfiles::fetch_file_bytes(&self.a.hub, &self.sa, &self.link, "t1", name).await.map(|r| r.0) }
    /// Until six pieces `a` asked for are here (20 s at most).
    async fn six_came(&self) {
        for _ in 0..4000 {
            if peerws::PIECES.lock().unwrap().iter().filter(|p| p.0 == self.a.home && p.2.is_none()).count() >= 6 { return }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    /// What `a` asked for since the last look, in order, and the most that was under way.
    fn asked(&self) -> (Vec<(u64, u64)>, usize, Vec<Instant>) {
        let mut all = peerws::PIECES.lock().unwrap();
        let (mut asks, mut now, mut most, mut ends) = (vec![], 0usize, 0, vec![]);
        for (_, at, what) in all.iter().filter(|p| p.0 == self.a.home) {
            match what { Some(p) => { asks.push(*p); now += 1; most = most.max(now) } None => { now -= 1; ends.push(*at) } }
        }
        all.retain(|p| p.0 != self.a.home);
        (asks, most, ends)
    }
}
struct Held { out: Vec<u8>, rest: tokio::io::DuplexStream }
impl Held { async fn go_on(mut self) -> Vec<u8> { self.rest.read_to_end(&mut self.out).await.unwrap(); body(self.out) } }
fn body(mut out: Vec<u8>) -> Vec<u8> {
    let end = out.windows(4).position(|w| w == b"\r\n\r\n").expect("a head") + 4;
    assert!(out.starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&out[..end]));
    out.split_off(end)
}

/// One piece alone, then four at a time: a line that is quick enough keeps that, to the byte.
#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_is_not_slow_is_asked_for_large_pieces_four_at_once() {
    let t = two("far-fast", 0).await;
    let want = t.file("a.bin", 21 * MB + 5);
    assert!(t.get("a.bin").await == want, "the bytes of the file");
    let (asks, most, _) = t.asked();
    let mut as_ever: Vec<(u64, u64)> = (0..5).map(|i| (i * 4 * MB, 4 * MB)).collect(); as_ever.push((20 * MB, MB + 5));
    assert_eq!((asks, most), (as_ever, 4));
}

/// 16 MB at once do not come in time on such a line: the file broke off after its first piece, and every key waited behind it.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_comes_whole_over_a_slow_line_and_keys_do_not_wait_behind_it() {
    let t = two("far-slow", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst); // (a piece alone takes 0.8 s, four 3.2 s)
    let want = t.file("a.bin", 17 * MB);
    let done = std::sync::atomic::AtomicBool::new(false);
    let keys = async {
        let mut v = vec![];
        while !done.load(SeqCst) {
            let at = Instant::now();
            let r = peerws::call(&t.a.home, &t.link, "/far/rpc", &json!({"id":0,"m":"home.state","p":{}}).to_string()).await;
            assert!(r.is_some(), "a request beside the file was lost");
            v.push((at, at.elapsed()));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        v
    };
    let (got, keys) = tokio::join!(async { let g = t.get("a.bin").await; done.store(true, SeqCst); g }, keys);
    assert_eq!(got.len(), want.len(), "it broke off");
    assert!(got == want, "the bytes of the file");
    let (asks, most, ends) = t.asked();
    assert_eq!(asks[0], (0, 4 * MB), "the first piece is asked for as ever");
    assert!(asks[1..].iter().all(|a| a.1 <= 256 << 10) && most <= 4, "{most} at once: {asks:?}");
    let mut took: Vec<Duration> = keys.iter().filter(|k| k.0 > ends[0]).map(|k| k.1).collect(); took.sort();
    assert!(took[took.len() / 2] < Duration::from_millis(500), "{took:?}");

    // the next file begins with a small piece; over a new socket, perhaps another road, one begins as ever
    let want = t.file("b.bin", MB); assert!(t.get("b.bin").await == want);
    assert!(t.asked().0.iter().all(|a| a.1 <= 256 << 10), "the line is known to be slow");
    t.rate.store(0, SeqCst); t.new_socket().await;
    let want = t.file("c.bin", MB); assert!(t.get("c.bin").await == want);
    assert_eq!(t.asked().0, [(0, 4 * MB)]);
}

/// A new socket says nothing about the line: one large piece finds out, before four are asked for together again.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_socket_in_the_middle_of_a_file_on_a_slow_line_brings_one_large_piece_not_four() {
    let t = two("far-moved", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst); // (a piece alone takes 0.8 s, four 3.2 s)
    let want = t.file("a.bin", 23 * MB);
    let a = t.held("a.bin", 11 * MB / 2).await;
    t.large(); t.new_socket().await;
    let got = a.go_on().await;
    assert_eq!(t.large(), [1], "large pieces at once after the new socket");
    assert!(got == want, "the bytes of the file");
}
#[tokio::test(flavor = "multi_thread")]
async fn two_files_under_way_at_a_new_socket_bring_one_large_piece_between_them() {
    let t = two("far-moved-two", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst);
    let want = t.file("a.bin", 12 * MB); t.file("b.bin", 12 * MB);
    let (a, b) = (t.held("a.bin", 11 * MB / 2).await, t.held("b.bin", 11 * MB / 2).await);
    t.large(); t.new_socket().await;
    let (a, b) = tokio::join!(a.go_on(), b.go_on());
    assert_eq!(t.large().iter().sum::<usize>(), 1, "large pieces of both files after the new socket");
    assert!(a == want && b == want, "the bytes of the files");
}
#[tokio::test(flavor = "multi_thread")]
async fn a_line_that_became_quick_is_asked_for_four_at_once_after_one_large_piece() {
    let t = two("far-better", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst);
    let want = t.file("a.bin", 26 * MB);
    let a = t.held("a.bin", 11 * MB / 2).await; // (the next piece begins at 6 MB)
    // (the wait of 20 s again: a busy computer does not make the large piece a slow one)
    peerws::BLOB_WAIT.lock().unwrap().retain(|w| w.0 != t.a.home);
    t.large(); t.rate.store(0, SeqCst); t.new_socket().await;
    let got = a.go_on().await;
    assert_eq!(t.large(), [1, 4], "large pieces at once after the new socket");
    assert!(got == want, "the bytes of the file");
}

/// On a line where not even one large piece comes in time.
#[tokio::test(flavor = "multi_thread")]
async fn a_piece_that_did_not_come_in_time_is_asked_for_again_smaller() {
    let t = two("far-lost", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(3 * MB / 2, SeqCst); // (a large piece takes 2.7 s)
    let want = t.file("a.bin", 5 * MB);
    assert!(t.get("a.bin").await == want, "the bytes of the file");
    let (asks, _, _) = t.asked();
    assert_eq!((asks[0], asks[1].0), ((0, 4 * MB), 0));
    assert!(asks[1..].iter().all(|a| a.1 <= 256 << 10), "{asks:?}");
}

/// `files.get` has always asked for its last piece uncut.
#[tokio::test(flavor = "multi_thread")]
async fn the_viewers_copy_is_asked_for_as_ever_on_a_line_that_is_not_slow() {
    let t = two("far-copy-fast", 0).await;
    let want = t.file("a.pdf", 21 * MB + 5);
    assert!(*t.copy("a.pdf").await.unwrap() == want, "the bytes of the file");
    let (asks, most, _) = t.asked();
    let as_ever: Vec<(u64, u64)> = (0..6).map(|i| (i * 4 * MB, 4 * MB)).collect();
    assert_eq!((asks, most), (as_ever, 4));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_viewers_copy_comes_whole_over_a_slow_line() {
    let t = two("far-copy-slow", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst); // (a piece alone takes 0.8 s, four 3.2 s)
    let want = t.file("a.pdf", 17 * MB + 5);
    let got = t.copy("a.pdf").await.expect("it broke off");
    assert!(*got == want, "the bytes of the file");
    let (asks, most, _) = t.asked();
    assert_eq!(asks[0], (0, 4 * MB), "the first piece is asked for as ever");
    assert!(asks[1..].iter().all(|a| a.1 <= 256 << 10) && most <= 4, "{most} at once: {asks:?}");
    // one mark for both: `/file` begins small too
    let want = t.file("b.bin", MB); assert!(t.get("b.bin").await == want);
    assert!(t.asked().0.iter().all(|a| a.1 <= 256 << 10), "the line is known to be slow");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_changes_while_its_copy_comes_is_an_error_and_never_a_mix() {
    let t = two("far-copy-mix", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst);
    let new: Vec<u8> = t.file("a.pdf", 8 * MB).iter().map(|b| !b).collect();
    let change = async {
        // (in the middle of the small pieces: the first piece and some of the 32 behind it are here)
        while peerws::PIECES.lock().unwrap().iter().filter(|p| p.0 == t.a.home && p.2.is_none()).count() < 6 { tokio::time::sleep(Duration::from_millis(5)).await }
        std::fs::write(t.dir.join("next"), &new).unwrap(); std::fs::rename(t.dir.join("next"), t.dir.join("a.pdf")).unwrap();
    };
    let (got, _) = tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(t.copy("a.pdf"), change) }).await.expect("the small pieces never came");
    assert_eq!(got.map(|b| b.len()), Err("file changed during sync".to_string()));
    assert!(*t.copy("a.pdf").await.unwrap() == new, "asked for again it is the new file, whole");
}

/// (`fresh` alone: what a new socket and the ten minutes of a mark both do. A socket that ends takes the copy under way with it, as ever.)
#[tokio::test(flavor = "multi_thread")]
async fn a_mark_that_expires_under_a_copy_and_a_file_brings_one_large_piece_between_them() {
    let t = two("far-copy-expired", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst);
    let first = t.file("first.bin", 5 * MB); assert!(t.get("first.bin").await == first);
    t.large();
    let want = t.file("a.pdf", 9 * MB); t.file("b.bin", 9 * MB);
    let expire = async { t.six_came().await; crate::net::farslow::of(&t.a.home, &t.link).fresh() };
    let (copy, file, _) = tokio::join!(t.copy("a.pdf"), t.get("b.bin"), expire);
    assert_eq!(t.large().iter().sum::<usize>(), 1, "large pieces of both after the mark expired");
    assert!(*copy.expect("it broke off") == want && file == want, "the bytes of the files");
}
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_over_a_line_that_became_quick_is_asked_for_four_at_once_after_one_large_piece() {
    let t = two("far-copy-better", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.rate.store(5 * MB, SeqCst);
    let want = t.file("a.pdf", 24 * MB);
    let better = async {
        t.six_came().await;
        // (the wait of 20 s again: a busy computer does not make the large piece a slow one)
        peerws::BLOB_WAIT.lock().unwrap().retain(|w| w.0 != t.a.home);
        crate::net::farslow::of(&t.a.home, &t.link).fresh(); t.rate.store(0, SeqCst);
    };
    let (copy, _) = tokio::join!(t.copy("a.pdf"), better);
    assert_eq!(t.large(), [1, 1, 4], "large pieces at once: the first, the one after the mark expired, the rest");
    assert!(*copy.expect("it broke off") == want, "the bytes of the file");
}

// ---- what else is asked for beside the first piece of a large file ----

/// What `a` asked for after the first piece of each file.
fn later(asks: &[(u64, u64)]) -> Vec<(u64, u64)> { asks.iter().copied().filter(|a| a.0 > 0).collect() }
fn small(asks: &[(u64, u64)]) -> bool { later(asks).iter().all(|a| a.1 <= 256 << 10) }

/// The page on show asks whether its file is still the same: 4 MiB asked for, nothing sent. It is no excuse for the slow piece behind it.
#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_file_asked_about_beside_a_copy_does_not_make_a_slow_line_look_quick() {
    let t = two("far-beside-same", 0).await;
    let old = t.file("old.pdf", 64 << 10); assert!(*t.copy("old.pdf").await.unwrap() == old);
    tokio::time::sleep(Duration::from_millis(3200)).await; // (until then the copy here counts as fresh)
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(6)));
    t.rate.store(5 * MB / 2, SeqCst); // (a piece alone takes 1.6 s: slow from 1.2 s, or from 2.4 s if the other counts as 4 MiB)
    let want = t.file("a.pdf", 13 * MB);
    t.asked();
    let (same, copy) = tokio::join!(t.copy("old.pdf"), t.copy("a.pdf"));
    let (asks, _, _) = t.asked();
    assert_eq!(asks[..2], [(0, 4 * MB); 2], "the question about the old file and the first piece of the new one");
    assert!(small(&asks), "large pieces after the first, beside an unchanged file: {:?}", later(&asks));
    assert!(*same.unwrap() == old && *copy.expect("it broke off") == want, "the bytes of the files");
}
/// The same for `/file`: a small file is asked for as 4 MiB too.
#[tokio::test(flavor = "multi_thread")]
async fn a_small_file_asked_for_just_before_does_not_make_a_slow_line_look_quick() {
    let t = two("far-beside-small", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(6)));
    t.rate.store(5 * MB / 2, SeqCst);
    let (little, want) = (t.file("little.bin", 64 << 10), t.file("a.bin", 13 * MB));
    let (l, a) = tokio::join!(t.get("little.bin"), t.get("a.bin"));
    let (asks, _, _) = t.asked();
    assert_eq!(asks[..2], [(0, 4 * MB); 2], "the first piece of both files");
    assert!(small(&asks), "large pieces after the first, beside a small file: {:?}", later(&asks));
    assert!(l == little && a == want, "the bytes of the files");
}
/// Another file is most of the way here when the large one is asked for: only its rest came first, not all of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_half_here_does_not_make_a_slow_line_look_quick() {
    let t = two("far-beside-half", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(6)));
    t.rate.store(5 * MB / 2, SeqCst);
    let (other, want) = (t.file("other.bin", 7 * MB / 2), t.file("a.bin", 13 * MB)); // (1.4 s, too small to tell the speed itself)
    let (o, a) = tokio::join!(t.get("other.bin"), async { tokio::time::sleep(Duration::from_millis(1100)).await; t.get("a.bin").await });
    let (asks, _, _) = t.asked();
    assert!(small(&asks), "large pieces after the first, beside a file half here: {:?}", later(&asks));
    assert!(o == other && a == want, "the bytes of the files");
}
#[tokio::test(flavor = "multi_thread")]
async fn a_quick_line_is_not_marked_by_what_is_asked_for_beside_a_large_file() {
    let t = two("far-beside-quick", 0).await;
    let old = t.file("old.pdf", 64 << 10); assert!(*t.copy("old.pdf").await.unwrap() == old);
    tokio::time::sleep(Duration::from_millis(3200)).await;
    let (little, a, b) = (t.file("little.bin", 64 << 10), t.file("a.pdf", 13 * MB), t.file("b.bin", 12 * MB));
    t.asked();
    let (same, l, copy, file) = tokio::join!(t.copy("old.pdf"), t.get("little.bin"), t.copy("a.pdf"), t.get("b.bin"));
    let mut rest = later(&t.asked().0); rest.sort();
    assert_eq!(rest, [4, 4, 8, 8, 12].map(|at| (at * MB, 4 * MB)), "a quick line is asked for large pieces");
    assert!(*same.unwrap() == old && l == little && *copy.unwrap() == a && file == b, "the bytes of the files");
}
/// Two large files at once on a line that is just quick enough: the second first piece waits behind the other, and that is not its own time.
#[tokio::test(flavor = "multi_thread")]
async fn two_large_files_opened_at_once_do_not_mark_a_line_that_is_quick_enough() {
    let t = two("far-beside-large", 0).await;
    t.rate.store(3 * MB / 2, SeqCst); // (a piece takes 2.7 s, both 5.3 s; slow is over 4 s for one)
    let (a, b) = (t.file("a.bin", 5 * MB), t.file("b.bin", 5 * MB));
    let (x, y) = tokio::join!(t.get("a.bin"), t.get("b.bin"));
    assert_eq!(later(&t.asked().0), [(4 * MB, MB); 2], "a line that is quick enough is asked for large pieces");
    assert!(x == a && y == b, "the bytes of the files");
}
