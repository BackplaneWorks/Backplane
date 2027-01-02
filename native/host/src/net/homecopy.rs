//! The files of a home move (net/homemove.rs): copied while the bots still answer, at a pace a relay allows, and only what the other machine lacks.
//!
//! - **Pace.** A machine reached through a relay bridge shares one tunnel with everything else the person does there. The relay drops that tunnel
//!   at 64 MiB in one of its minutes and answers 429 above 600 requests a minute, so a move keeps to `BYTES_S` and `HTTP_S`, well below both.
//!   A lost tunnel or a 429 all the same lowers the pace for a while.
//! - **The sender's record** (`<home>/home-move-sent.json`): for each file the size and times it had when it was sent and how many of its bytes the
//!   other machine confirmed. A later pass, or a later try after a failure or a restart, goes on from there. A receiver that says `resume: 1` in its
//!   `home.state` is asked first what it really holds (`home.have`); an older one is believed to hold what it confirmed.
//! - **The receiver's record** (`<home>/home-move-brought.json`): the files and secrets a move made here that were not here before. `home.drop`
//!   takes them away again after a move that failed or was cancelled, and `home.finish` ends the record. A sender that never comes back: `sweep`.
use super::{botmove, far_move, gs, rel_ok, root_dir, tell_progress, Carry, CHUNK, PROGRESS_TICK};
use crate::hub::{now_ms, Hub};
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, io::{Read, Seek, SeekFrom, Write}, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}, Arc, Mutex}, time::{Duration, Instant}};

/// What `home.state` says under `resume` when this hub takes `home.have` and `home.drop`.
pub const V: u64 = 1;
/// How a cancelled move ends.
pub const CANCELLED: &str = "the move was cancelled";
/// Bytes a second, as the relay counts them (deflated): 48 MiB of the 64 MiB a minute, so a quarter stays for the person's own use.
const BYTES_S: f64 = (48 << 20) as f64 / 60.;
const BYTES_BURST: f64 = (2 << 20) as f64;
/// Requests a second as plain HTTP (400 of the 600 a minute), and over the hubs' own socket, which the relay counts only as frames.
const HTTP_S: f64 = 400. / 60.;
const SOCKET_S: f64 = 30.;
/// How long a copy may go without one answered call before the move gives up: while the bots still answer, while messages are held, and once this
/// machine has let go of the home.
pub const QUIET: [Duration; 3] = [Duration::from_secs(600), Duration::from_secs(180), Duration::from_secs(120)];
/// A receiver keeps what an unfinished move brought this long when its sender never says what to do with it.
const SECRETS_KEPT_S: u64 = 86_400;
const FILES_KEPT_S: u64 = 7 * 86_400;

// ---- the pace ----

/// What may be spent, filling at `rate` a second up to `burst`. Spending more than there is answers how long to wait for it, so callers queue.
struct Bucket { rate: f64, burst: f64, have: f64, at: Instant }
impl Bucket {
    fn new(rate: f64, burst: f64, at: Instant) -> Bucket { Bucket { rate, burst, have: burst, at } }
    fn take(&mut self, n: f64, slow: f64, now: Instant) -> Duration {
        let rate = self.rate * slow;
        self.have = (self.have + now.saturating_duration_since(self.at).as_secs_f64() * rate).min(self.burst) - n;
        self.at = now;
        Duration::from_secs_f64((-self.have / rate).max(0.))
    }
}
struct Pace { bytes: Bucket, http: Bucket, socket: Bucket, slow: f64, slowed: Instant }
impl Pace {
    fn new(at: Instant) -> Pace { Pace { bytes: Bucket::new(BYTES_S, BYTES_BURST, at), http: Bucket::new(HTTP_S, 10., at), socket: Bucket::new(SOCKET_S, 30., at), slow: 1., slowed: at } }
    fn take(&mut self, bytes: usize, socket: bool, now: Instant) -> Duration {
        // a tenth back for each minute that went well
        if self.slow < 1. && now.saturating_duration_since(self.slowed) > Duration::from_secs(60) { self.slow = (self.slow + 0.1).min(1.); self.slowed = now }
        let calls = if socket { &mut self.socket } else { &mut self.http }.take(1., self.slow, now);
        calls.max(self.bytes.take(bytes as f64, self.slow, now))
    }
    /// The relay said no, or the line was lost: a quarter slower. The calls on the way then all say so at once: that counts as one.
    fn lower(&mut self, now: Instant) {
        if self.slow < 1. && now.saturating_duration_since(self.slowed) < Duration::from_secs(20) { return }
        self.slow = (self.slow * 0.75).max(0.25); self.slowed = now;
    }
}
/// What a call costs in the relay's count: its frames are deflated.
fn cost(body: &str) -> usize {
    let mut e = flate2::write::DeflateEncoder::new(Vec::with_capacity(body.len()), flate2::Compression::fast());
    let _ = e.write_all(body.as_bytes());
    e.finish().map_or(body.len(), |z| z.len().min(body.len())) + 256
}

/// The state of the copy a hub sends (one at a time: `MoveRuntime::one`).
pub struct Copying {
    pace: Mutex<Pace>,
    relayed: AtomicBool,
    /// when a call was last answered, and how long it may be silent (ms)
    heard: Mutex<Instant>,
    quiet: AtomicU64,
    /// (the move may be cancelled now, the person asked for it)
    stop: Mutex<(bool, bool)>,
    woke: tokio::sync::Notify,
    /// the home is on its way back here, and the machine that sends it can be asked to stop
    pub there: AtomicBool,
    pub stopped_there: AtomicBool,
    brought: Mutex<()>,
    #[cfg(test)] pub quiet_test: AtomicU64,
}
impl Default for Copying {
    fn default() -> Copying {
        let now = Instant::now();
        Copying { pace: Mutex::new(Pace::new(now)), relayed: Default::default(), heard: Mutex::new(now), quiet: AtomicU64::new(QUIET[2].as_millis() as u64), stop: Default::default(), woke: Default::default(), there: Default::default(), stopped_there: Default::default(), brought: Default::default(), #[cfg(test)] quiet_test: AtomicU64::new(8_000) }
    }
}
impl Copying {
    /// A new copy: to a machine behind a relay or not.
    pub fn begin(&self, relayed: bool) {
        *self.pace.lock().unwrap() = Pace::new(Instant::now()); self.relayed.store(relayed, SeqCst);
        *self.stop.lock().unwrap() = (true, false); self.phase(0);
    }
    pub fn phase(&self, n: usize) {
        *self.heard.lock().unwrap() = Instant::now();
        #[cfg(test)] { let _ = n; self.quiet.store(self.quiet_test.load(SeqCst), SeqCst); }
        #[cfg(not(test))] self.quiet.store(QUIET[n].as_millis() as u64, SeqCst);
    }
    pub fn answered(&self) { *self.heard.lock().unwrap() = Instant::now(); }
    pub fn silent(&self) -> bool { self.heard.lock().unwrap().elapsed() > Duration::from_millis(self.quiet.load(SeqCst)) }
    pub fn lower(&self) { self.pace.lock().unwrap().lower(Instant::now()); }
    pub fn may_stop(&self) -> bool { self.stop.lock().unwrap().0 }
    /// Asks the copy to stop; false when it can no longer.
    pub fn ask_stop(&self) -> bool { let mut s = self.stop.lock().unwrap(); if s.0 { s.1 = true } let may = s.0; drop(s); self.woke.notify_waiters(); may }
    fn check(&self) -> Result<(), String> { if *self.stop.lock().unwrap() == (true, true) { Err(CANCELLED.into()) } else { Ok(()) } }
    /// From here on the move can no longer be cancelled (an error when it was).
    pub fn commit(&self) -> Result<(), String> { let mut s = self.stop.lock().unwrap(); if s.1 { return Err(CANCELLED.into()) } s.0 = false; Ok(()) }
    pub fn end(&self) { *self.stop.lock().unwrap() = (false, false); }
    /// Sleeps, or answers at once that the move was cancelled.
    pub async fn nap(&self, d: Duration) -> Result<(), String> {
        let woke = self.woke.notified(); tokio::pin!(woke); woke.as_mut().enable();
        self.check()?;
        if !d.is_zero() { tokio::select! { _ = tokio::time::sleep(d) => {} _ = woke => {} } }
        self.check()
    }
    /// A call's turn: at once, unless a relay counts it.
    pub async fn turn(&self, hub: &Hub, link: &str, p: &Value) -> Result<(), String> {
        let wait = if self.relayed.load(SeqCst) { let n = cost(&p.to_string()); self.pace.lock().unwrap().take(n, crate::net::peerws::connected(&hub.cfg.home, link), Instant::now()) } else { Duration::ZERO };
        self.nap(wait).await
    }
}
/// The seconds a 429 asks to wait (`Retry-After: N`, which net/botnet.rs puts under its text), else ever longer ones.
pub fn busy_wait(body: &str, n: usize) -> Duration {
    let said = body.lines().rev().find_map(|l| l.strip_prefix(crate::net::botnet::RETRY_AFTER)).and_then(|v| v.trim().parse::<u64>().ok());
    Duration::from_secs(said.map_or([2, 5, 10, 20, 30][n.saturating_sub(1).min(4)], |s| s.clamp(1, 300)))
}
/// Whether the machine is reached through a relay bridge: at a loopback address (the bridge listens here), or only over the link it made to this one.
pub async fn relayed(hub: &Arc<Hub>, link: &str, url: &str) -> bool {
    crate::net::machines::loopback(url) || hub.setting(&crate::net::peering::over_link_key(link)).await.as_deref() == Some("1")
}

// ---- the sender ----

pub struct Item { pub root: &'static str, pub rel: String, pub path: PathBuf }
impl Item { fn key(&self) -> String { format!("{}/{}", self.root, self.rel) } }
/// A file as it was when it was sent, and how much of it the other machine has.
#[derive(Clone, Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
struct Sent { size: u64, mtime: i64, ctime: i64, at: u64, #[serde(default)] whole: bool }
impl Sent { fn same(&self, o: &Sent) -> bool { (self.size, self.mtime, self.ctime) == (o.size, o.mtime, o.ctime) } }
fn stamp(m: &std::fs::Metadata) -> Sent {
    use crate::plat::fs::MetadataExt;
    Sent { size: m.len(), mtime: m.mtime() * 1_000_000_000 + m.mtime_nsec(), ctime: m.ctime() * 1_000_000_000 + m.ctime_nsec(), ..Default::default() }
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Book {
    link: String, mid: String,
    files: BTreeMap<String, Sent>,
    /// secrets went there and the move has not ended
    #[serde(default)] pub secrets: bool,
    /// the log's lines may have gone there: what switches the bots they made off again
    #[serde(default)] pub retire: Vec<Value>,
    /// what that machine is still to take away: "", "secrets" or "all"
    #[serde(default)] pub owe: String,
}
fn book_path(home: &Path) -> PathBuf { home.join("home-move-sent.json") }
impl Book {
    pub fn read(home: &Path) -> Option<Book> { std::fs::read(book_path(home)).ok().and_then(|b| serde_json::from_slice(&b).ok()) }
    /// The record for that machine: another's does not count.
    pub fn open(home: &Path, link: &str, mid: &str) -> Book {
        Book::read(home).filter(|b| b.link == link && b.mid == mid).map(|b| Book { owe: String::new(), ..b }).unwrap_or_else(|| Book { link: link.into(), mid: mid.into(), ..Default::default() })
    }
    pub fn save(&self, home: &Path) -> Result<(), String> {
        let data = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::ckpt::write_atomic(&book_path(home), &[&data]).map_err(|e| format!("could not keep the move's record: {e}"))
    }
    pub fn forget(home: &Path) { let _ = std::fs::remove_file(book_path(home)); }
}
/// Every file a move carries, as the disk has them now.
pub async fn collect(hub: &Arc<Hub>, c: &Arc<Carry>) -> Vec<Item> { let (h, c) = (hub.clone(), c.clone()); tokio::task::spawn_blocking(move || files_of(&h, &c)).await.unwrap_or_default() }
fn files_of(hub: &Hub, c: &Carry) -> Vec<Item> {
    let home = &hub.cfg.home; let bots = crate::bots::relocate::root(home); let mut out = vec![];
    for b in &c.bots { let mut fs = vec![]; super::walk(&bots, b, true, &mut fs); out.extend(fs.into_iter().map(|rel| Item { root: "bots", path: bots.join(&rel), rel })); }
    let mut fs = vec![]; for d in ["mail", "ring"] { super::walk(home, d, false, &mut fs); }
    for h in &c.hooks { for f in [format!("secrets/hooks/{h}"), format!("secrets/hooks/{h}.token")] { if home.join(&f).is_file() { fs.push(f) } } }
    if home.join("secrets/ring.key").is_file() { fs.push("secrets/ring.key".into()) }
    // the pictures: those the lines name, and those filed for a message of a moving chat (files/mimg.rs: the log has neither name, only the path the
    // message says; the file `<sha256(message, path)>.json` has the chat and the picture)
    let mut imgs = vec![]; super::walk(home, "message-images", false, &mut imgs);
    let mut pics = BTreeSet::new();
    for f in &imgs {
        if f.rsplit('/').next().and_then(|n| n.split('.').next()).is_some_and(|s| c.hashes.contains(&s.to_ascii_lowercase())) { pics.insert(f.clone()); }
        if !f.ends_with(".json") { continue }
        let Some(v) = std::fs::read(home.join(f)).ok().filter(|b| b.len() <= 4096).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
        let th = gs(&v, "thread");
        if c.threads.contains(th) || th.strip_prefix("room:").is_some_and(|r| c.rooms.iter().any(|x| x == r)) {
            pics.insert(f.clone());
            let name = gs(&v, "image"); if !name.is_empty() && !name.contains(['/', '\\']) { pics.insert(format!("message-images/{name}")); }
        }
    }
    fs.extend(pics);
    out.extend(fs.into_iter().map(|rel| Item { root: "home", path: home.join(&rel), rel }));
    out
}
fn picture(i: &Item) -> bool { i.rel.starts_with("message-images/") }
/// A secret as a file goes with the vault's: last.
pub fn secret(i: &Item) -> bool { i.rel.starts_with("secrets/") }

struct Meter { files: usize, bytes: u64, done: AtomicU64, sent: AtomicU64, t0: Instant, tick: Mutex<Instant>, relayed: bool }
fn mb(n: u64) -> String { if n >= 10 << 30 { format!("{} GB", n >> 30) } else if n >= 1 << 30 { format!("{:.1} GB", n as f64 / (1u64 << 30) as f64) } else { format!("{} MB", n.div_ceil(1 << 20)) } }
fn left(secs: u64) -> String { if secs < 60 { "less than a minute left".into() } else { format!("about {} min left", secs.div_ceil(60)) } }
impl Meter {
    fn note(&self, elapsed: f64) -> String {
        let (done, sent) = (self.done.load(SeqCst), self.sent.load(SeqCst).min(self.bytes));
        let mut s = format!("{done} / {} files", self.files);
        if self.bytes < 10 << 20 { return s }
        s += &format!(", {} of {}", mb(sent), mb(self.bytes));
        let rate = if elapsed >= 5. && sent > 0 { sent as f64 / elapsed } else if self.relayed { BYTES_S } else { 0. };
        if rate > 0. && sent < self.bytes { s += &format!(", {}", left(((self.bytes - sent) as f64 / rate) as u64)) }
        s
    }
    async fn tell(&self, hub: &Arc<Hub>, last: bool) {
        { let mut t = self.tick.lock().unwrap(); if !last && t.elapsed() < PROGRESS_TICK { return } *t = Instant::now(); }
        tell_progress(hub, "files", &self.note(self.t0.elapsed().as_secs_f64()), self.done.load(SeqCst) as usize, self.files, last).await;
    }
}

fn head_hash(path: &Path, n: u64) -> Option<String> {
    let (mut f, mut h) = (std::fs::File::open(path).ok()?.take(n), Sha256::new());
    (std::io::copy(&mut f, &mut h).ok()? == n).then(|| hex::encode(h.finalize()))
}
/// The copy of the files to one machine, pass after pass.
pub struct Copy { pub hub: Arc<Hub>, pub link: String, pub has: bool, pub relayed: bool, pub book: Arc<Mutex<Book>>, saved: Mutex<Instant>,
    /// pictures that are gone or cannot be read: said at the end, no reason to end the move
    pub lost: Arc<Mutex<BTreeSet<String>>> }
impl Copy {
    pub fn new(hub: &Arc<Hub>, link: &str, mid: &str, has: bool, relayed: bool) -> Copy {
        Copy { hub: hub.clone(), link: link.into(), has, relayed, book: Arc::new(Mutex::new(Book::open(&hub.cfg.home, link, mid))), saved: Mutex::new(Instant::now()), lost: Default::default() }
    }
    pub fn save(&self) -> Result<(), String> { *self.saved.lock().unwrap() = Instant::now(); self.book.lock().unwrap().save(&self.hub.cfg.home) }
    fn save_now_and_then(&self) { if self.saved.lock().unwrap().elapsed() > Duration::from_secs(5) { if let Err(e) = self.save() { eprintln!("backplane: home move: {e}") } } }

    /// Asks a receiver that can say so which of these files it holds, whole or up to where the last try got: only that is believed.
    pub async fn ask(&self, items: &[Item]) -> Result<(), String> {
        if !self.has { return Ok(()) }
        let old = std::mem::take(&mut self.book.lock().unwrap().files);
        let mut want: Vec<(String, &'static str, String, PathBuf, Sent)> = vec![];
        for i in items {
            let Ok(m) = std::fs::symlink_metadata(&i.path) else { continue };
            let mut s = stamp(&m); let k = i.key();
            match old.get(&k).filter(|o| o.same(&s)) { Some(o) if !o.whole => s.at = o.at, _ => { s.at = s.size; s.whole = true } }
            if s.at > 0 { want.push((k, i.root, i.rel.clone(), i.path.clone(), s)) }
        }
        // (a file it never confirmed is asked about too: a move back finds most of them there from before)
        let mut a = 0;
        while a < want.len() {
            self.hub.home_move.copy.nap(Duration::ZERO).await?;
            let (mut b, mut size) = (a, 0);
            while b < want.len() && b - a < 300 && (b == a || size + want[b].4.at <= 128 << 20) { size += want[b].4.at; b += 1 }
            let part = want[a..b].to_vec();
            let (part, ask) = tokio::task::spawn_blocking(move || { let ask: Vec<Value> = part.iter().map(|(_, root, rel, path, s)| json!([root, rel, s.at, head_hash(path, s.at).unwrap_or_default()])).collect(); (part, ask) }).await.map_err(|_| "the files could not be read".to_string())?;
            let v = far_move(&self.hub, &self.link, "home.have", &json!({"files": ask})).await?;
            let have: HashSet<usize> = v["have"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|n| n as usize).collect();
            let mut g = self.book.lock().unwrap();
            for (n, (k, _, _, _, s)) in part.into_iter().enumerate() { if have.contains(&n) { g.files.insert(k, s); } }
            a = b;
        }
        // (still known by name, so that one deleted here leaves there too)
        for k in old.into_keys() { self.book.lock().unwrap().files.entry(k).or_default(); }
        self.save()
    }

    /// Sends what the other machine lacks of `items` and takes away there what is gone here. Answers how many bytes went.
    pub async fn pass(&self, items: Vec<Item>, all: bool) -> Result<u64, String> {
        if all { self.gone(&items).await? }
        let (mut todo, mut bytes, mut done) = (vec![], 0, 0);
        for i in items {
            let Ok(m) = std::fs::symlink_metadata(&i.path) else { if picture(&i) { self.lost.lock().unwrap().insert(i.rel); } continue }; // (gone since the walk)
            let now = stamp(&m);
            let at = match self.book.lock().unwrap().files.get(&i.key()) { Some(s) if s.same(&now) => if s.whole { done += 1; continue } else { s.at }, _ => 0 };
            bytes += now.size - at.min(now.size); todo.push((i, now, at));
        }
        let files = todo.len() + done;
        let meter = Arc::new(Meter { files, bytes, done: AtomicU64::new(done as u64), sent: AtomicU64::new(0), t0: Instant::now(), tick: Mutex::new(Instant::now()), relayed: self.relayed });
        meter.tell(&self.hub, true).await;
        let (mut todo, mut set, mut bad) = (todo.into_iter(), tokio::task::JoinSet::<Result<(), String>>::new(), None::<String>);
        loop {
            while bad.is_none() && set.len() < super::FILE_CONCURRENCY {
                let Some((i, now, at)) = todo.next() else { break };
                let (hub, link, book, meter, lost) = (self.hub.clone(), self.link.clone(), self.book.clone(), meter.clone(), self.lost.clone());
                set.spawn(async move {
                    if picture(&i) && std::fs::File::open(&i.path).is_err() { lost.lock().unwrap().insert(i.rel); return Ok(()) }
                    lost.lock().unwrap().remove(&i.rel);
                    send(&hub, &link, &book, &meter, i, now, at).await
                });
            }
            let Some(r) = set.join_next().await else { break };
            match r { Ok(Ok(())) => { meter.done.fetch_add(1, SeqCst); } Ok(Err(e)) => { bad.get_or_insert(e); } Err(e) => { bad.get_or_insert(format!("home.file task failed: {e}")); } }
            // (after the first error the ones on the way still end, so nothing lands there after this returned)
            self.save_now_and_then(); if bad.is_none() { meter.tell(&self.hub, false).await }
        }
        self.save()?;
        if let Some(e) = bad { return Err(e) }
        meter.tell(&self.hub, true).await;
        Ok(meter.sent.load(SeqCst))
    }
    /// What an earlier pass or try sent and this hub no longer has: taken away there; on a receiver from before `home.drop` it is emptied.
    async fn gone(&self, items: &[Item]) -> Result<(), String> {
        let here: HashSet<String> = items.iter().map(Item::key).collect();
        let gone: Vec<String> = self.book.lock().unwrap().files.keys().filter(|k| !here.contains(*k)).cloned().collect();
        for part in gone.chunks(300) {
            if self.has { far_move(&self.hub, &self.link, "home.drop", &json!({"files": part})).await?; }
            else { for k in part { if let Some((root, rel)) = k.split_once('/') { far_move(&self.hub, &self.link, "home.file", &json!({"root": root, "rel": rel, "off": 0, "b64": ""})).await?; } } }
            let mut g = self.book.lock().unwrap(); for k in part { g.files.remove(k); }
        }
        Ok(())
    }
}
/// One file from `at` on, as it is now: a piece at a time, each confirmed before the next.
async fn send(hub: &Arc<Hub>, link: &str, book: &Mutex<Book>, meter: &Meter, i: Item, was: Sent, mut at: u64) -> Result<(), String> {
    let key = i.key(); let path = i.path.clone();
    let mut f = match std::fs::File::open(&path) { Ok(f) => f, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()), Err(e) => return Err(format!("{}: {e}", i.rel)) };
    book.lock().unwrap().files.insert(key.clone(), Sent { at, whole: false, ..was.clone() });
    loop {
        let n = (was.size - at).min(CHUNK as u64);
        let (g, b) = tokio::task::spawn_blocking(move || { let mut b = Vec::with_capacity(n as usize); let r = f.seek(SeekFrom::Start(at)).and_then(|_| (&mut f).take(n).read_to_end(&mut b)); (f, r.map(|_| b)) }).await.map_err(|_| format!("{}: not read", i.rel))?;
        f = g; let b = b.map_err(|e| format!("{}: {e}", i.rel))?;
        if (b.len() as u64) < n { break } // cut shorter meanwhile: the next pass takes it as it is then
        far_move(hub, link, "home.file", &json!({"root": i.root, "rel": i.rel, "off": at, "b64": base64::engine::general_purpose::STANDARD.encode(&b)})).await?;
        at += n; meter.sent.fetch_add(n, SeqCst);
        if let Some(s) = book.lock().unwrap().files.get_mut(&key) { s.at = at }
        if at >= was.size { break }
        meter.tell(hub, false).await;
    }
    // changed while it was read, or so lately that its times could not tell: it goes again in the next pass
    let now = std::fs::symlink_metadata(&path).map(|m| stamp(&m)).unwrap_or_default();
    let settled = now_ms() as i64 * 1_000_000 - was.mtime.max(was.ctime) > 1_000_000_000;
    let mut g = book.lock().unwrap();
    if at >= was.size && now.same(&was) && settled { if let Some(s) = g.files.get_mut(&key) { s.whole = true } }
    else { g.files.insert(key, Sent::default()); } // (kept by name, so it is known to be there)
    Ok(())
}

/// Asks that machine to take away the secrets a move brought, and with `all` its files too. Ok(false): it is from before this and keeps them.
async fn clear_there(hub: &Arc<Hub>, link: &str, all: bool) -> Result<bool, String> {
    let (code, text) = hub.far_raw_paired(link, "home.drop", &json!({"secrets": true, "all": all})).await;
    if code != 200 { return Err(format!("{code}")) }
    Ok(serde_json::from_str::<Value>(&text).is_ok_and(|v| v["ok"] == true))
}
/// After a move that did not happen: the secrets leave the other machine, and after a cancelled one its files too (a failed one's stay for the next
/// try). Asked again each minute while that machine is away. Answers what to tell the person when it cannot be done.
pub async fn undo(hub: &Arc<Hub>, copy: &Copy, name: &str, all: bool) -> Option<String> {
    let home = &hub.cfg.home;
    if !retired(hub).await { /* asked again by `settle` */ }
    { let mut g = copy.book.lock().unwrap(); if let Some(b) = Book::read(home) { g.retire = b.retire } }
    let (secrets, files) = { let g = copy.book.lock().unwrap(); (g.secrets, !g.files.is_empty()) };
    let keeps = |what: &str| format!("{name} runs an older Backplane and keeps {what} it was sent: update it, or remove them there");
    if !copy.has {
        if all { Book::forget(home) } else if secrets { copy.book.lock().unwrap().secrets = false; let _ = copy.save(); }
        return match (secrets, files && all) { (true, true) => Some(keeps("the secrets and files")), (true, false) => Some(keeps("the secrets")), (false, true) => Some(keeps("the files")), _ => None };
    }
    if !secrets && !(all && files) { if all { Book::forget(home) } return None }
    copy.book.lock().unwrap().owe = if all { "all" } else { "secrets" }.into(); let _ = copy.save();
    for n in 0..3 { if n > 0 { tokio::time::sleep(Duration::from_secs(n)).await } if settle_one(hub).await { return None } }
    Some(format!("what it was sent is removed from {name} as soon as it answers"))
}
/// The bots that the log's lines made there are switched off again (a machine shows and runs what its log says); true when nothing is left to do.
async fn retired(hub: &Arc<Hub>) -> bool {
    let Some(mut b) = Book::read(&hub.cfg.home) else { return true };
    if b.retire.is_empty() { return true }
    let (code, _) = hub.far_raw_paired(&b.link, "home.retire", &json!({"retire": b.retire})).await;
    if code != 200 { return false }
    b.retire.clear(); b.save(&hub.cfg.home).is_ok()
}
async fn settle_one(hub: &Arc<Hub>) -> bool {
    let Some(mut b) = Book::read(&hub.cfg.home) else { return true };
    if b.owe.is_empty() { return true }
    let all = b.owe == "all";
    if clear_there(hub, &b.link, all).await.is_err() { return false }
    if all { Book::forget(&hub.cfg.home) } else { b.owe.clear(); b.secrets = false; let _ = b.save(&hub.cfg.home); }
    true
}
/// What a machine was still to take away (it was away then, or this hub ended in the middle of a move): asked now.
pub async fn settle(hub: &Arc<Hub>) {
    let Ok(_one) = hub.home_move.one.clone().try_lock_owned() else { return };
    let Some(mut b) = Book::read(&hub.cfg.home) else { return };
    if b.owe.is_empty() {
        if !b.secrets && b.retire.is_empty() || hub.setting("home.switching").await.is_some_and(|l| !l.is_empty()) || super::uber(hub).await.is_empty() { return }
        if b.secrets { b.owe = "secrets".into(); if b.save(&hub.cfg.home).is_err() { return } }
    }
    if !retired(hub).await { return }
    settle_one(hub).await;
}

// ---- the receiver ----

fn made_at(name: &str) -> Option<String> { crate::settings::vault::made(name).map(|m| m.0) }
fn brought_path(home: &Path) -> PathBuf { home.join("home-move-brought.json") }
/// One line for each thing a move made here: `{l: link, t: seconds, f: "root/rel"}` or `{l, t, s: a secret's name, at: when the vault took it}`.
fn brought(home: &Path) -> Vec<Value> { std::fs::read_to_string(brought_path(home)).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect() }
fn bring(hub: &Hub, mut v: Value) -> std::io::Result<()> {
    use crate::plat::fs::OpenOptionsExt;
    v["t"] = json!(now_ms() / 1000);
    let _g = hub.home_move.copy.brought.lock().unwrap();
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(brought_path(&hub.cfg.home))?.write_all(format!("{v}\n").as_bytes())
}
/// A move is about to write a file here from its start. One this hub does not have yet goes on the list; a secret one of its own is put aside first.
pub fn bring_file(hub: &Hub, link: &str, root: &str, rel: &str, path: &Path, secret: bool) -> std::io::Result<()> {
    let (there, f) = (std::fs::symlink_metadata(path).is_ok(), format!("{root}/{rel}"));
    if !there { return bring(hub, json!({"l": link, "f": f})) }
    if !secret || brought(&hub.cfg.home).iter().any(|v| gs(v, "f") == f) { return Ok(()) }
    bring(hub, json!({"l": link, "f": f, "own": true}))?;
    std::fs::rename(path, aside(path))
}
fn aside(path: &Path) -> PathBuf { let mut p = path.as_os_str().to_owned(); p.push(".before-move"); p.into() }
fn secret_file(f: &str) -> bool { f.starts_with("home/secrets/") || f.starts_with("apns/") }
/// Takes a secret a move brings. One that is here already is replaced only when a move brought it and nobody has changed it since; the machine's own
/// stays, and `differs` tells the sender that it is another value.
pub fn take_secret(hub: &Hub, link: &str, name: &str, value: &str, purpose: &str) -> Value {
    use crate::settings::vault as v;
    let (old, ours) = (v::made(name), brought_secret(hub, link, name));
    if let Some((_, by)) = &old {
        if v::holds(name, value) == Some(true) { return json!({"ok": true}) }
        if !ours && by != BY { return json!({"ok": true, "differs": true}) }
    }
    let r = if v::reserved(name) { v::own_put(name, value, purpose) } else { v::put(name, value, purpose, BY) };
    if r.starts_with("fail") { return json!({"ok": false, "error": r}) }
    // (one that a finished move brought before was here: a failure does not take it away)
    if old.is_none() || ours { if let Err(e) = bring_secret(hub, link, name) { eprintln!("backplane: home move: {e}") } }
    json!({"ok": true})
}
/// Who set a secret that a move brought, as the vault says it.
const BY: &str = "home move";
/// Whether a move that did not finish brought this secret and nobody has changed it since.
fn brought_secret(hub: &Hub, link: &str, name: &str) -> bool { brought(&hub.cfg.home).iter().rev().find(|v| gs(v, "s") == name).is_some_and(|v| gs(v, "l") == link && made_at(name).as_deref() == Some(gs(v, "at"))) }
fn bring_secret(hub: &Hub, link: &str, name: &str) -> std::io::Result<()> { bring(hub, json!({"l": link, "s": name, "at": made_at(name).unwrap_or_default()})) }
/// The move is finished: what came belongs to this machine.
pub fn kept(hub: &Hub) {
    let _g = hub.home_move.copy.brought.lock().unwrap();
    for x in brought(&hub.cfg.home).iter().filter(|x| x["own"] == true) { if let Some(p) = gs(x, "f").split_once('/').and_then(|(root, rel)| Some(root_dir(hub, root)?.join(rel))) { let _ = std::fs::remove_file(aside(&p)); } }
    let _ = std::fs::remove_file(brought_path(&hub.cfg.home)); Book::forget(&hub.cfg.home); }
/// Takes away what `which` picks of what unfinished moves made here. Nothing that was here before is on the list, and a secret changed since stays.
fn take_away(hub: &Hub, which: impl Fn(&Value) -> bool) -> usize {
    use crate::settings::vault as v;
    let _g = hub.home_move.copy.brought.lock().unwrap();
    let all = brought(&hub.cfg.home); if all.is_empty() { return 0 }
    let (go, stay): (Vec<Value>, Vec<Value>) = all.into_iter().partition(|x| which(x));
    let mut n = 0; let mut left = stay;
    // (a secret replaced by a later try has a line for each: the last one holds)
    let mut last: HashMap<String, Value> = HashMap::new();
    for x in go {
        if !gs(&x, "s").is_empty() { last.insert(gs(&x, "s").into(), x); continue }
        let Some((root, rel)) = gs(&x, "f").split_once('/') else { continue };
        let Some(dir) = root_dir(hub, root).filter(|_| rel_ok(root, rel)) else { continue };
        if x["own"] == true { let p = dir.join(rel); if aside(&p).is_file() { match crate::plat::fs::rename(&aside(&p), &p) { Ok(()) => n += 1, Err(_) => left.push(x) } } continue }
        match std::fs::remove_file(dir.join(rel)) {
            Ok(()) => { n += 1; let mut d = Path::new(rel).parent(); while let Some(p) = d.filter(|p| !p.as_os_str().is_empty()) { if std::fs::remove_dir(dir.join(p)).is_err() { break } d = p.parent() } }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => left.push(x),
        }
    }
    for (name, x) in last {
        if made_at(&name).as_deref() != Some(gs(&x, "at")) { continue }
        let r = if v::reserved(&name) { v::own_del(&name) } else { v::del(&name) };
        if r.starts_with("fail") { left.push(x) } else { n += 1 }
    }
    let p = brought_path(&hub.cfg.home);
    if left.is_empty() { let _ = std::fs::remove_file(&p); }
    else { let text: String = left.iter().map(|x| format!("{x}\n")).collect(); if let Err(e) = crate::ckpt::write_atomic(&p, &[text.as_bytes()]) { eprintln!("backplane: home move: {e}") } }
    n
}
/// A move whose sender never came back to finish it or take it away.
pub fn sweep(hub: &Hub, now: u64) { take_away(hub, |x| now > x["t"].as_u64().unwrap_or(0) + if gs(x, "s").is_empty() && !secret_file(gs(x, "f")) { FILES_KEPT_S } else { SECRETS_KEPT_S }); }
pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Result<Value, String> {
    let (h, link, p, have) = (hub.clone(), link.to_string(), p.clone(), m == "home.have");
    tokio::task::spawn_blocking(move || {
        let list = p["files"].as_array().cloned().unwrap_or_default();
        if have {
            // `[root, rel, size, sha256]` each: the numbers of those that are here exactly so
            let has = |f: &Value| {
                let (root, rel, size, sha) = (f[0].as_str()?, f[1].as_str()?, f[2].as_u64()?, f[3].as_str()?);
                let entry = botmove::ManifestEntry { rel: rel.into(), size, sha256: String::new(), is_symlink: false };
                if botmove::validate_manifest_entry(&entry).is_err() || !rel_ok(root, rel) { return None }
                let path = root_dir(&h, root)?.join(rel);
                let m = std::fs::symlink_metadata(&path).ok()?;
                (m.is_file() && m.len() == size && head_hash(&path, size)? == sha).then_some(())
            };
            return Ok(json!({"have": list.iter().enumerate().filter_map(|(n, f)| has(f).map(|_| n)).collect::<Vec<_>>()}))
        }
        let names: HashSet<&str> = list.iter().filter_map(Value::as_str).collect();
        let n = take_away(&h, |x| gs(x, "l") == link && (p["all"] == true || names.contains(gs(x, "f")) || p["secrets"] == true && (!gs(x, "s").is_empty() || secret_file(gs(x, "f")))));
        Ok(json!({"removed": n}))
    }).await.map_err(|_| "it could not be done".to_string())?
}

#[cfg(test)]
#[path = "homecopy_tests.rs"]
mod tests;
