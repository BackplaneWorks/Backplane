//! `/file` and `files.get` of a thread on another machine, over a real `/far/ws` between two hubs with a line of a chosen speed between them.
//! The line has its own clock (net/farslow_line.rs): only bytes make it go on, so a computer that is busy or stands still changes nothing here.
use super::*;
use crate::net::{farstore::FarStore, farsync::FarSync, botnet, peering::tests::{know, live_ids, node_extra, url as at, Node}, farslow::line::{self, Line}, peerws};
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
use tokio::net::TcpListener;

const MB: u64 = 1 << 20;

/// `a` asks, `b` has the files; the answers of `b` come over `road` at so many bytes a second, in one queue (0: in no time).
struct Two { a: Node, b: Node, sa: Arc<FarSync>, link: String, url: String, road: Arc<Line>, dir: crate::plat::tmp::TempDir }

async fn two(tag: &str, speed: u64) -> Two {
    let (a, b) = (node_extra(&format!("{tag}-a"), false, false, None).await, node_extra(&format!("{tag}-b"), false, false, None).await);
    let road = line::lay(&a.home);
    know(&a, &b); know(&b, &a);
    // (linked as an approved pairing leaves them. The pairing itself gives each request 10 s, which a computer with a busy disk does not always keep)
    let (link, secret) = (tag.to_string(), botnet::fresh_secret());
    for (n, other) in [(&a, &b), (&b, &a)] {
        assert!(botnet::peer_save(&n.home, &link, &secret));
        n.hub.commit_many(&[json!({"$":"SettingSet","key":format!("peer.own.{link}"),"value":"approved","at":1}), json!({"$":"PeerSet","id":link,"name":"127.0.0.1","url":at(other),"revoked":false,"at":1})]).await.unwrap();
        while !live_ids(n).contains(&link) { tokio::time::sleep(Duration::from_millis(5)).await }
    }
    let (sa, sb) = (FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone()), FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone()));
    a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
    b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
    peerws::start(&a.hub, sa.clone()); peerws::start(&b.hub, sb.clone());
    // (not under a home: nothing there is served)
    let dir = crate::plat::tmp::canonical(&format!("{tag}-proj"));
    b.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":dir.to_string_lossy(),"at":1})).await.unwrap();
    b.hub.commit(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":2})).await.unwrap();
    // node_extra starts a bare hub. Binary file.piece calls dispatch directly,
    // but metadata and message-image requests use the owning hub's RPC table.
    b.hub.register_rpc(Arc::new(Piece));
    refresh(&b.hub).await;
    // (what `b` shares: without it every request is "not ready")
    let feed = crate::net::feed::Feed::new(); feed.start(&b.hub).await; let _ = sb.feed.set(feed);
    let hub_l = TcpListener::bind("127.0.0.1:0").await.unwrap(); let url = format!("http://{}", hub_l.local_addr().unwrap());
    let h = b.hub.clone();
    tokio::spawn(async move { while let Ok((s, _)) = hub_l.accept().await { let h = h.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
    let t = Two { a, b, sa, link, url, road, dir };
    t.connect().await;
    t.road.speed(speed);
    t
}
fn noise(n: u64) -> Vec<u8> { let mut x = 88172645463325252u64; (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect() }

impl Two {
    async fn connect(&self) {
        let dial = || {
            let (h, s, l, u) = (self.a.hub.clone(), self.sa.clone(), self.link.clone(), self.url.clone());
            tokio::spawn(async move { let _ = peerws::connect_outbound(h, s, l, u).await; })
        };
        let mut on = dial();
        for _ in 0..3000 {
            if peerws::supports_blob_rpc(&self.a.home, &self.link) && peerws::supports_blob_rpc(&self.b.home, &self.link) { return }
            // (it gives up after 10 s)
            if on.is_finished() { on = dial() }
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
        for (_, what) in all.iter().filter(|p| p.0 == self.a.home) {
            match what { Some(p) => if p.1 > 256 << 10 { now += 1 }, None => if now > 0 { large.push(now); now = 0 } }
        }
        all.retain(|p| p.0 != self.a.home);
        large
    }
    /// The file as the viewer of `a` gets it (`files.get`).
    async fn copy(&self, name: &str) -> Result<Arc<Vec<u8>>, String> { crate::net::farfiles::fetch_file_bytes(&self.a.hub, &self.sa, &self.link, "t1", name).await.map(|r| r.0) }
    /// Once `a` has asked for `n` pieces since the last look, the stopped line goes on.
    async fn go_when_asked(&self, n: usize) {
        while peerws::PIECES.lock().unwrap().iter().filter(|p| p.0 == self.a.home && p.1.is_some()).count() < n { tokio::time::sleep(Duration::from_millis(5)).await }
        self.road.go();
    }
    /// `get`, with `then` done while the line stops after the next `n` answers. (When it ends before that it is what the test looks at.)
    async fn stopped_after<T>(&self, n: u64, get: impl std::future::Future<Output = T>, then: impl FnOnce()) -> T {
        self.road.stop_after(n);
        tokio::pin!(get);
        tokio::select! { biased; r = &mut get => return r, _ = self.road.stopped() => {} }
        then(); self.road.go();
        get.await
    }
    /// What `a` asked for since the last look, in order, and the most that was under way.
    fn asked(&self) -> (Vec<(u64, u64)>, usize) {
        let mut all = peerws::PIECES.lock().unwrap();
        let (mut asks, mut now, mut most) = (vec![], 0usize, 0);
        for (_, what) in all.iter().filter(|p| p.0 == self.a.home) {
            match what { Some(p) => { asks.push(*p); now += 1; most = most.max(now) } None => now -= 1 }
        }
        all.retain(|p| p.0 != self.a.home);
        (asks, most)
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
    let (asks, most) = t.asked();
    let mut as_ever: Vec<(u64, u64)> = (0..5).map(|i| (i * 4 * MB, 4 * MB)).collect(); as_ever.push((20 * MB, MB + 5));
    assert_eq!((asks, most), (as_ever, 4));
}

/// 16 MB at once do not come in time on such a line: the file broke off after its first piece, and every key waited behind it.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_comes_whole_over_a_slow_line_and_keys_do_not_wait_behind_it() {
    let t = two("far-slow", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.road.speed(5 * MB); // (a piece alone takes 0.8 s, four 3.2 s)
    let want = t.file("a.bin", 17 * MB);
    let done = std::sync::atomic::AtomicBool::new(false);
    let keys = async {
        while !done.load(SeqCst) {
            let r = peerws::call(&t.a.home, &t.link, "/far/rpc", &json!({"id":0,"m":"home.state","p":{}}).to_string()).await;
            assert!(r.is_some(), "a request beside the file was lost");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let (got, _) = tokio::join!(async { let g = t.get("a.bin").await; done.store(true, SeqCst); g }, keys);
    assert_eq!(got.len(), want.len(), "it broke off");
    assert!(got == want, "the bytes of the file");
    let (asks, most) = t.asked();
    assert_eq!(asks[0], (0, 4 * MB), "the first piece is asked for as ever");
    // (what a key waits behind: four of these are 0.2 s of this line)
    assert!(asks[1..].iter().all(|a| a.1 <= 256 << 10) && most <= 4, "{most} at once: {asks:?}");

    // the next file begins with a small piece; over a new socket, perhaps another road, one begins as ever
    let want = t.file("b.bin", MB); assert!(t.get("b.bin").await == want);
    assert!(t.asked().0.iter().all(|a| a.1 <= 256 << 10), "the line is known to be slow");
    t.road.speed(0); t.new_socket().await;
    let want = t.file("c.bin", MB); assert!(t.get("c.bin").await == want);
    assert_eq!(t.asked().0, [(0, 4 * MB)]);
}

/// A new socket says nothing about the line: one large piece finds out, before four are asked for together again.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_socket_in_the_middle_of_a_file_on_a_slow_line_brings_one_large_piece_not_four() {
    let t = two("far-moved", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.road.speed(5 * MB); // (a piece alone takes 0.8 s, four 3.2 s)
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
    t.road.speed(5 * MB);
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
    t.road.speed(5 * MB);
    let want = t.file("a.bin", 26 * MB);
    let a = t.held("a.bin", 11 * MB / 2).await; // (the next piece begins at 6 MB)
    t.large(); t.road.speed(0); t.new_socket().await;
    let got = a.go_on().await;
    assert_eq!(t.large(), [1, 4], "large pieces at once after the new socket");
    assert!(got == want, "the bytes of the file");
}

/// On a line where not even one large piece comes in time.
#[tokio::test(flavor = "multi_thread")]
async fn a_piece_that_did_not_come_in_time_is_asked_for_again_smaller() {
    let t = two("far-lost", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.road.speed(3 * MB / 2); // (a large piece takes 2.7 s)
    let want = t.file("a.bin", 5 * MB);
    assert!(t.get("a.bin").await == want, "the bytes of the file");
    let (asks, _) = t.asked();
    assert_eq!((asks[0], asks[1].0), ((0, 4 * MB), 0));
    assert!(asks[1..].iter().all(|a| a.1 <= 256 << 10), "{asks:?}");
}

/// `files.get` has always asked for its last piece uncut.
#[tokio::test(flavor = "multi_thread")]
async fn the_viewers_copy_is_asked_for_as_ever_on_a_line_that_is_not_slow() {
    let t = two("far-copy-fast", 0).await;
    let want = t.file("a.pdf", 21 * MB + 5);
    assert!(*t.copy("a.pdf").await.unwrap() == want, "the bytes of the file");
    let (asks, most) = t.asked();
    let as_ever: Vec<(u64, u64)> = (0..6).map(|i| (i * 4 * MB, 4 * MB)).collect();
    assert_eq!((asks, most), (as_ever, 4));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_viewers_copy_comes_whole_over_a_slow_line() {
    let t = two("far-copy-slow", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.road.speed(5 * MB); // (a piece alone takes 0.8 s, four 3.2 s)
    let want = t.file("a.pdf", 17 * MB + 5);
    let got = t.copy("a.pdf").await.expect("it broke off");
    assert!(*got == want, "the bytes of the file");
    let (asks, most) = t.asked();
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
    t.road.speed(5 * MB);
    let new: Vec<u8> = t.file("a.pdf", 8 * MB).iter().map(|b| !b).collect();
    // (in the middle of the small pieces: the first piece and five of the 32 behind it are here)
    let got = t.stopped_after(6, t.copy("a.pdf"), || {
        std::fs::write(t.dir.join("next"), &new).unwrap(); std::fs::rename(t.dir.join("next"), t.dir.join("a.pdf")).unwrap();
    }).await;
    assert_eq!(got.map(|b| b.len()), Err("file changed during sync".to_string()));
    assert!(*t.copy("a.pdf").await.unwrap() == new, "asked for again it is the new file, whole");
}

/// (`fresh` alone: what a new socket and the ten minutes of a mark both do. A socket that ends takes the copy under way with it, as ever.)
#[tokio::test(flavor = "multi_thread")]
async fn a_mark_that_expires_under_a_copy_and_a_file_brings_one_large_piece_between_them() {
    let t = two("far-copy-expired", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.road.speed(5 * MB);
    let first = t.file("first.bin", 5 * MB); assert!(t.get("first.bin").await == first);
    t.large();
    let want = t.file("a.pdf", 9 * MB); t.file("b.bin", 9 * MB);
    let both = async { tokio::join!(t.copy("a.pdf"), t.get("b.bin")) };
    let (copy, file) = t.stopped_after(6, both, || crate::net::farslow::of(&t.a.home, &t.link).fresh()).await;
    assert_eq!(t.large().iter().sum::<usize>(), 1, "large pieces of both after the mark expired");
    assert!(*copy.expect("it broke off") == want && file == want, "the bytes of the files");
}
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_over_a_line_that_became_quick_is_asked_for_four_at_once_after_one_large_piece() {
    let t = two("far-copy-better", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(2)));
    t.road.speed(5 * MB);
    let want = t.file("a.pdf", 24 * MB);
    let copy = t.stopped_after(6, t.copy("a.pdf"), || { crate::net::farslow::of(&t.a.home, &t.link).fresh(); t.road.speed(0); }).await;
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
    t.road.speed(5 * MB / 2); // (a piece alone takes 1.6 s: slow from 1.2 s, or from 2.4 s if the other counts as 4 MiB)
    let want = t.file("a.pdf", 13 * MB);
    t.asked();
    // (the short answer is the first on the line, and both are asked for before it passes)
    t.road.stop_after(0);
    let (same, copy, _) = tokio::join!(t.copy("old.pdf"), async { t.road.stopped().await; t.copy("a.pdf").await }, t.go_when_asked(2));
    let (asks, _) = t.asked();
    assert_eq!(asks[..2], [(0, 4 * MB); 2], "the question about the old file and the first piece of the new one");
    assert!(small(&asks), "large pieces after the first, beside an unchanged file: {:?}", later(&asks));
    assert!(*same.unwrap() == old && *copy.expect("it broke off") == want, "the bytes of the files");
}
/// The same for `/file`: a small file is asked for as 4 MiB too.
#[tokio::test(flavor = "multi_thread")]
async fn a_small_file_asked_for_just_before_does_not_make_a_slow_line_look_quick() {
    let t = two("far-beside-small", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(6)));
    t.road.speed(5 * MB / 2);
    let (little, want) = (t.file("little.bin", 64 << 10), t.file("a.bin", 13 * MB));
    t.road.stop_after(0);
    let (l, a, _) = tokio::join!(t.get("little.bin"), async { t.road.stopped().await; t.get("a.bin").await }, t.go_when_asked(2));
    let (asks, _) = t.asked();
    assert_eq!(asks[..2], [(0, 4 * MB); 2], "the first piece of both files");
    assert!(small(&asks), "large pieces after the first, beside a small file: {:?}", later(&asks));
    assert!(l == little && a == want, "the bytes of the files");
}
/// Another file is most of the way here when the large one is asked for: only its rest came first, not all of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_half_here_does_not_make_a_slow_line_look_quick() {
    let t = two("far-beside-half", 0).await;
    peerws::BLOB_WAIT.lock().unwrap().push((t.a.home.clone(), Duration::from_secs(6)));
    t.road.speed(5 * MB / 2);
    let (other, want) = (t.file("other.bin", 7 * MB / 2), t.file("a.bin", 13 * MB)); // (1.4 s, too small to tell the speed itself)
    t.road.stop_in(Duration::from_millis(1100));
    let (o, a, _) = tokio::join!(t.get("other.bin"), async { t.road.stopped().await; t.get("a.bin").await }, t.go_when_asked(2));
    let (asks, _) = t.asked();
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
    t.road.speed(3 * MB / 2); // (a piece takes 2.7 s, both 5.3 s; slow is over 4 s for one)
    let (a, b) = (t.file("a.bin", 5 * MB), t.file("b.bin", 5 * MB));
    t.road.stop_after(0);
    let (x, y, _) = tokio::join!(t.get("a.bin"), t.get("b.bin"), t.go_when_asked(2));
    assert_eq!(later(&t.asked().0), [(4 * MB, MB); 2], "a line that is quick enough is asked for large pieces");
    assert!(x == a && y == b, "the bytes of the files");
}

#[tokio::test(flavor = "multi_thread")]
async fn resolve_and_fetch_a_link_on_the_owning_machine() {
    let t = two("far-links", 0).await;
    let want = t.file("readme.md", 512);
    t.file(".env", 32);
    let thread = format!("{}~t1", t.link);
    let resolve = async |url: &str| {
        crate::data::link::resolve(&t.a.hub, &json!({"thread":thread,"url":url})).await.unwrap()
    };
    for url in [
        format!("file://{}/readme.md#L4-L8", t.dir.to_string_lossy()),
        "readme.md:4".into(),
        format!("backplane://file/{thread}/readme.md#L4"),
    ] {
        let result = resolve(&url).await;
        let mut expected = json!({"kind":"file","thread":thread,"project":"far-links~p1","path":"readme.md","line":4});
        if url.ends_with("-L8") { expected["endLine"] = json!(8); }
        assert_eq!(result, expected, "{url}");
        assert_eq!(t.get(result["path"].as_str().unwrap()).await, want);
    }
    for url in ["%2e%2e/readme.md", "file://server/readme.md", ".env", "backplane://file/far-links~t1/%2e%2e/readme.md"] {
        assert_eq!(resolve(url).await["kind"], "none", "{url}");
    }
}

/// A file the other machine's bot links in its own chat (files/botlink.rs): its hub holds the bot's folder and the message, and decides.
#[tokio::test(flavor = "multi_thread")]
async fn a_bots_own_file_opens_from_another_machine() {
    let t = two("far-bot", 0).await;
    let dir = crate::bots::relocate::root(&t.b.hub.cfg.home).join("b1/trip");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["people.md", "draft.md", "token.txt", "plan.docx"] { std::fs::write(dir.join(f), format!("the {f}")).unwrap(); }
    let at = |f: &str| dir.join(f).to_string_lossy().into_owned();
    for e in [json!({"$":"ThreadCreated","id":"tb","project":"","title":"Scout","env":"local","branch":"","worktree":dir.parent().unwrap(),"provider":"claude","model":"","at":3}),
        json!({"$":"BotSet","id":"b1","name":"Scout","thread":"tb","at":3}),
        json!({"$":"MessagePosted","thread":"tb","msg":"m1","role":"assistant","text":format!("[people]({}), {} and {}", at("people.md"), at("token.txt"), at("plan.docx")),"at":crate::hub::now_ms()/1000})] { t.b.hub.commit(&e).await.unwrap(); }
    let _bots = crate::bots::start_recording(t.b.hub.clone()).await;
    let thread = format!("{}~tb", t.link);
    let get = async |who: Who, route: &str, p: &str| {
        let (req, mut out) = (Req::new("GET", &format!("{route}?thread={thread}&path={p}"), vec![]), Vec::new());
        if route == "/file" { serve_file(&t.a.hub, &mut out, who, &req).await.unwrap() } else { serve_files_get(&t.a.hub, &mut out, who, &req).await.unwrap() }
        String::from_utf8_lossy(&out).into_owned()
    };
    for f in ["people.md", "plan.docx"] {
        let v = crate::data::link::resolve(&t.a.hub, &json!({"thread":thread,"url":at(f)})).await.unwrap();
        assert_eq!(v, json!({"kind":"file","thread":thread,"project":"","path":format!("trip/{f}"),"line":0}), "{f}");
        for who in [Who::Native, Who::Browser] {
            for (route, p) in [("/file", at(f)), ("/files/get", format!("trip/{f}"))] { let r = get(who, route, &p).await; assert!(r.starts_with("HTTP/1.1 200") && r.ends_with(&format!("the {f}")), "{who:?} {route} {p}: {r}"); }
        }
    }
    for f in ["draft.md", "token.txt"] {
        assert_eq!(crate::data::link::resolve(&t.a.hub, &json!({"thread":thread,"url":at(f)})).await.unwrap()["kind"], "none", "{f}");
        // (a refusal of the other machine's hub is a 502 here)
        for who in [Who::Native, Who::Browser] {
            for (route, p) in [("/file", at(f)), ("/files/get", format!("trip/{f}"))] { let r = get(who, route, &p).await; assert!(r.starts_with("HTTP/1.1 502") && !r.contains(&format!("the {f}")), "{who:?} {route} {p}: {r}"); }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_render_is_pending_then_served_only_in_the_named_thread() {
    use crate::files::{imgroutes::snapshot_state, mimg::peer_paths};
    let t = two("far-render", 0).await;
    let file = t.dir.join("frame.png");
    let src = file.to_string_lossy();
    let text = format!("![pending]({src})");
    assert_eq!(peer_paths(&text), [src.as_ref()]);
    assert_eq!(peer_paths(r"![pending](C:\Work\frame.png)"), [r"C:\Work\frame.png"]);
    t.b.hub.commit(&json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"Other","env":"","branch":"","worktree":"","provider":"claude","model":"","at":3})).await.unwrap();
    t.b.hub.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"assistant","text":text,"at":crate::hub::now_ms()/1000})).await.unwrap();
    let fetch = async |entry: &str| snapshot_state(&t.a.hub, None, entry, &src).await;
    assert!(matches!(fetch("far-render~t1|m1").await, Some(Err(_))));
    assert!(fetch("far-render~t2|m1").await.is_none());
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01".to_vec();
    bytes.resize(1_100_000, 0);
    bytes.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
    std::fs::write(&file, &bytes).unwrap();
    let Some(Ok(snap)) = fetch("far-render~t1|m1").await else { panic!("peer render missing") };
    assert_eq!(snap.thread.as_deref(), Some("far-render~t1"));
    assert!(std::fs::read(snap.path).unwrap() == bytes);
    assert!(fetch("far-render~t2|m1").await.is_none());
}
