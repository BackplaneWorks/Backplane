//! The files of a home move (net/homemove.rs): copied while the bots still answer, at a pace a relay allows, and only what the other machine lacks.
//!
//! - **Pace.** A machine reached through a relay bridge shares one tunnel with everything else the person does there. The relay drops that tunnel
//!   at 64 MiB in one of its minutes and answers 429 above 600 requests a minute, so a move keeps to `BYTES_S` and `HTTP_S`, well below both.
//!   A lost tunnel or a 429 all the same lowers the pace for a while.
//! - **The sender's record** (`<home>/home-move-sent.json`): for each file the size and times it had when it was sent and how many of its bytes the
//!   other machine confirmed. A later pass, or a later try after a failure or a restart, goes on from there. A receiver that says `resume: 1` in its
//!   `home.state` is asked first what it really holds (`home.have`). An older one cannot say, and would take a piece of a file whose beginning it
//!   no longer has: each try sends it everything from the start.
//! - **The receiver** keeps what comes apart until `home.finish` and can put back what was there before (below, "the receiver").
//! - **What is still to be said there** after a move ended (`Debt`): each kept until that machine has answered that it did it.
use super::{botmove, far_move, gs, rel_ok, root_dir, tell_progress, Carry, CHUNK, PROGRESS_TICK};
use crate::hub::{now_ms, Hub};
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, io::{Read, Seek, SeekFrom, Write}, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicU64, Ordering::SeqCst}, Arc, Mutex, RwLock}, time::{Duration, Instant}};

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
    /// what a move brought here: written by its calls side by side, put in place or taken away by one alone
    brought: RwLock<()>,
    /// a move that was taken back while its record could not be written: it goes back as soon as it can
    back_due: AtomicBool,
    /// this move's name in all its calls (`of`): a receiver that was told it is over takes no late one
    id: Mutex<String>,
    /// the number of its last call (`seq`), which a call sent again keeps
    seq: AtomicU64,
    /// for each file a move brings here, the last call that wrote or removed it: one that comes late after it does nothing
    last: Mutex<HashMap<String, Arc<Mutex<u64>>>>,
    #[cfg(test)] pub quiet_test: AtomicU64,
}
impl Default for Copying {
    fn default() -> Copying {
        let now = Instant::now();
        Copying { pace: Mutex::new(Pace::new(now)), relayed: Default::default(), heard: Mutex::new(now), quiet: AtomicU64::new(QUIET[2].as_millis() as u64), stop: Default::default(), woke: Default::default(), there: Default::default(), stopped_there: Default::default(), brought: Default::default(), back_due: Default::default(), seq: Default::default(), last: Default::default(), id: Default::default(), #[cfg(test)] quiet_test: AtomicU64::new(8_000) }
    }
}
impl Copying {
    /// A new copy: to a machine behind a relay or not.
    pub fn begin(&self, relayed: bool) {
        *self.pace.lock().unwrap() = Pace::new(Instant::now()); self.relayed.store(relayed, SeqCst);
        let mut b = [0u8; 12]; let _ = crate::plat::fs::random(&mut b); *self.id.lock().unwrap() = hex::encode(b);
        *self.stop.lock().unwrap() = (true, false); self.phase(0);
    }
    pub fn phase(&self, n: usize) {
        *self.heard.lock().unwrap() = Instant::now();
        #[cfg(test)] { let _ = n; self.quiet.store(self.quiet_test.load(SeqCst), SeqCst); }
        #[cfg(not(test))] self.quiet.store(QUIET[n].as_millis() as u64, SeqCst);
    }
    pub fn id(&self) -> String { self.id.lock().unwrap().clone() }
    #[cfg(test)] pub fn forget_calls(&self) { self.last.lock().unwrap().clear() }
    pub fn next(&self) -> u64 { self.seq.fetch_add(1, SeqCst) + 1 }
    fn last_of(&self, key: &str, f: &str) -> Arc<Mutex<u64>> { self.last.lock().unwrap().entry(format!("{key}/{f}")).or_default().clone() }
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
/// What a machine is still to do after a move to it ended. Each part is done when it answered so.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Debt {
    link: String, mid: String,
    /// the move's name (`Copying::id`)
    #[serde(default)] of: String,
    /// switch the bots off that the log's lines made there
    #[serde(default)] retire: Vec<Value>,
    /// take away what waits there: "", "secrets" or "all"
    #[serde(default)] drop: String,
    /// the move holds: let go of what was kept for taking it back
    #[serde(default)] kept: bool,
}
impl Debt { fn paid(&self) -> bool { self.retire.is_empty() && self.drop.is_empty() && !self.kept } }
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Book {
    link: String, mid: String,
    files: BTreeMap<String, Sent>,
    /// the move that wrote it
    #[serde(default)] of: String,
    /// secrets went there and the move has not ended
    #[serde(default)] pub secrets: bool,
    /// the log's lines may have gone there: what switches the bots they made off again
    #[serde(default)] pub retire: Vec<Value>,
    #[serde(default)] debts: Vec<Debt>,
}
fn book_path(home: &Path) -> PathBuf { home.join("home-move-sent.json") }
impl Book {
    pub fn read(home: &Path) -> Option<Book> { std::fs::read(book_path(home)).ok().and_then(|b| serde_json::from_slice(&b).ok()) }
    /// The record for that machine: another's files do not count, what another is still to do stays.
    pub fn open(home: &Path, link: &str, mid: &str) -> Book {
        let Some(mut b) = Book::read(home) else { return Book { link: link.into(), mid: mid.into(), ..Default::default() } };
        b.owe(""); if b.link == link && b.mid == mid { return b }
        Book { link: link.into(), mid: mid.into(), debts: b.debts, ..Default::default() }
    }
    /// A move that ended without success: what it may have left there is to go (`drop`: "all", or the secrets when some went).
    fn owe(&mut self, drop: &str) {
        let d = Debt { link: self.link.clone(), mid: self.mid.clone(), of: std::mem::take(&mut self.of), retire: std::mem::take(&mut self.retire),
            drop: if !drop.is_empty() { drop } else if self.secrets { "secrets" } else { "" }.into(), kept: false };
        self.secrets = false; if drop == "all" { self.files.clear() } if !d.paid() { self.debts.push(d) }
    }
    /// The move holds: nothing of it is open any more but to say so there.
    fn held(&mut self, say: bool) {
        self.files.clear(); self.retire.clear(); self.secrets = false; let of = std::mem::take(&mut self.of);
        if say { self.debts.push(Debt { link: self.link.clone(), mid: self.mid.clone(), of, kept: true, ..Default::default() }) }
    }
    pub fn save(&self, home: &Path) -> Result<(), String> {
        if self.files.is_empty() && self.retire.is_empty() && !self.secrets && self.debts.is_empty() {
            return match std::fs::remove_file(book_path(home)) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("could not end the move's record: {e}")), _ => Ok(()) }
        }
        let data = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::ckpt::write_atomic(&book_path(home), &[&data]).map_err(|e| format!("could not keep the move's record: {e}"))
    }
    /// The home came here: what this hub sent before is of no use; what other machines are still to do stays.
    pub fn forget(home: &Path) { if let Some(mut b) = Book::read(home) { b.owe(""); b.files.clear(); if let Err(e) = b.save(home) { eprintln!("backplane: home move: {e}") } } }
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
    pub lost: Arc<Mutex<BTreeSet<String>>>,
    /// files deleted here during the move that an older receiver keeps
    pub stays: AtomicU64 }
impl Copy {
    pub fn new(hub: &Arc<Hub>, link: &str, mid: &str, has: bool, relayed: bool) -> Copy {
        let mut book = Book::open(&hub.cfg.home, link, mid); book.of = hub.home_move.copy.id();
        if !has { book.files.clear() }
        Copy { hub: hub.clone(), link: link.into(), has, relayed, book: Arc::new(Mutex::new(book)), saved: Mutex::new(Instant::now()), lost: Default::default(), stays: Default::default() }
    }
    pub fn save(&self) -> Result<(), String> { *self.saved.lock().unwrap() = Instant::now(); self.book.lock().unwrap().save(&self.hub.cfg.home) }
    fn save_now_and_then(&self) { if self.saved.lock().unwrap().elapsed() > Duration::from_secs(5) { if let Err(e) = self.save() { eprintln!("backplane: home move: {e}") } } }

    /// What that machine is still to do from a move before comes first: done later, it would undo this one.
    pub async fn clear(&self) -> Result<(), String> {
        self.save()?;
        let mut b = std::mem::take(&mut *self.book.lock().unwrap());
        for d in b.debts.iter_mut().filter(|d| d.link == self.link) { if !self.has { d.drop.clear(); d.kept = false } pay(&self.hub, d).await; }
        let open = b.debts.iter().any(|d| d.link == self.link && !d.paid()); b.debts.retain(|d| !d.paid());
        *self.book.lock().unwrap() = b; self.save()?;
        if open { Err("what an earlier move left on that machine could not be taken away yet; try again in a minute".into()) } else { Ok(()) }
    }
    /// Asks a receiver that can say so which of these files it holds, whole or up to where the last try got: only that is believed.
    pub async fn ask(&self, items: &[Item]) -> Result<(), String> {
        if !self.has { return Ok(()) }
        let old = std::mem::take(&mut self.book.lock().unwrap().files);
        // (`fresh`: nothing is known here of what an earlier try left there, and it would be put in place with the rest)
        if let Err(e) = far_move(&self.hub, &self.link, "home.have", &json!({"begin": true, "fresh": old.is_empty()})).await { self.book.lock().unwrap().files = old; return Err(e) }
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
            let (part, ask) = tokio::task::spawn_blocking(move || { let ask: Vec<Value> = part.iter().map(|(_, root, rel, path, s)| json!([root, rel, s.at, head_hash(path, s.at).unwrap_or_default(), s.whole])).collect(); (part, ask) }).await.map_err(|_| "the files could not be read".to_string())?;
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
    /// What an earlier pass or try sent and this hub no longer has: taken away there. A receiver from before `home.drop` keeps it, and the person is told.
    async fn gone(&self, items: &[Item]) -> Result<(), String> {
        let here: HashSet<String> = items.iter().map(Item::key).collect();
        let gone: Vec<String> = self.book.lock().unwrap().files.keys().filter(|k| !here.contains(*k)).cloned().collect();
        for part in gone.chunks(300) {
            if self.has { far_move(&self.hub, &self.link, "home.drop", &json!({"files": part})).await?; } else { self.stays.fetch_add(part.len() as u64, SeqCst); }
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

/// One call of a debt; true when that machine answered that it did it.
async fn said(hub: &Arc<Hub>, link: &str, m: &str, p: Value) -> bool {
    let (code, text) = hub.far_raw_paired(link, m, &p).await;
    code == 200 && serde_json::from_str::<Value>(&text).is_ok_and(|v| v["ok"] == true)
}
/// What is done of a debt leaves it. The bots first; each part is asked for whatever became of the others.
async fn pay(hub: &Arc<Hub>, d: &mut Debt) {
    if !d.retire.is_empty() && said(hub, &d.link, "home.retire", json!({"retire": d.retire, "unfinished": d.of})).await { d.retire.clear() }
    if !d.drop.is_empty() && said(hub, &d.link, "home.drop", json!({"secrets": true, "all": d.drop == "all", "of": d.of})).await { d.drop.clear() }
    if d.kept && said(hub, &d.link, "home.drop", json!({"kept": true, "of": d.of})).await { d.kept = false }
}
/// After a move that did not happen: its bots are switched off on the other machine and its secrets leave it, and after a cancelled one its files too
/// (a failed one's stay for the next try). Asked again each minute until it is done. Answers what to tell the person when it is not.
pub async fn undo(hub: &Arc<Hub>, copy: &Copy, name: &str, all: bool) -> Option<String> {
    let home = &hub.cfg.home; let mut said = vec![];
    let mut b = { let mut g = copy.book.lock().unwrap(); std::mem::take(&mut *g) };
    if !copy.has {
        let what = match (b.secrets, all && !b.files.is_empty()) { (true, true) => "the secrets and files", (true, false) => "the secrets", (false, true) => "the files", _ => "" };
        if !what.is_empty() { said.push(format!("{name} runs an older Backplane and keeps {what} it was sent: update it, or remove them there")) }
        b.secrets = false; b.files.clear(); b.owe("");
    } else { let all = all && !b.files.is_empty(); b.owe(if all { "all" } else { "" }); }
    if let Err(e) = b.save(home) { eprintln!("backplane: home move: {e}") }
    for n in 0..3 {
        if b.debts.iter().all(|d| d.link != copy.link) { break }
        if n > 0 { tokio::time::sleep(Duration::from_secs(n)).await }
        for d in b.debts.iter_mut().filter(|d| d.link == copy.link) { pay(hub, d).await }
        b.debts.retain(|d| !d.paid()); let _ = b.save(home);
    }
    if b.debts.iter().any(|d| d.link == copy.link) { said.push(format!("what it was sent is removed from {name} as soon as it answers")) }
    (!said.is_empty()).then(|| said.join("; "))
}
/// The move holds: the other machine may let go of what it kept for taking it back.
pub async fn held(hub: &Arc<Hub>, copy: &Copy) {
    let home = &hub.cfg.home;
    let mut b = { let mut g = copy.book.lock().unwrap(); std::mem::take(&mut *g) };
    b.held(copy.has); if let Err(e) = b.save(home) { eprintln!("backplane: home move: {e}") }
    for d in b.debts.iter_mut().filter(|d| d.link == copy.link) { pay(hub, d).await }
    b.debts.retain(|d| !d.paid()); let _ = b.save(home);
}
/// What machines were still to do (one was away then, or this hub ended in the middle of a move): asked now.
pub async fn settle(hub: &Arc<Hub>) {
    let Ok(_one) = hub.home_move.one.clone().try_lock_owned() else { return };
    let Some(mut b) = Book::read(&hub.cfg.home) else { return };
    // bots are switched off elsewhere only while they are here and no switch is open
    let ours = hub.setting("home.switching").await.is_none_or(|l| l.is_empty()) && !super::uber(hub).await.is_empty();
    if ours && (b.secrets || !b.retire.is_empty()) { b.owe(""); if b.save(&hub.cfg.home).is_err() { return } }
    if b.debts.is_empty() { return }
    for d in &mut b.debts { if ours || d.retire.is_empty() { pay(hub, d).await } }
    b.debts.retain(|d| !d.paid());
    if let Err(e) = b.save(&hub.cfg.home) { eprintln!("backplane: home move: {e}") }
}

// ---- the receiver ----
//
// Nothing a move brings is put where this machine uses it before `home.finish`: files wait under `home-move-stage/<link>/<root>/<rel>`, secrets in the
// vault under names of the hub's own. `place` then puts all of it in its place and keeps what was there before (`home-move-before/`, the vault), written
// down first in `home-move-placed.json`. `home.retire` of that same move puts everything back; the sender's `kept` (or a day) ends the record.

fn key8(link: &str) -> String { hex::encode(Sha256::digest(link.as_bytes()))[..16].to_string() }
fn stages(home: &Path) -> PathBuf { home.join("home-move-stage") }
fn stage_of(home: &Path, key: &str, f: &str) -> PathBuf { stages(home).join(key).join(f) }
fn before_of(home: &Path, f: &str) -> PathBuf { home.join("home-move-before").join(f) }
fn placed_path(home: &Path) -> PathBuf { home.join("home-move-placed.json") }
fn secret_file(f: &str) -> bool { f.starts_with("home/secrets/") || f.starts_with("apns/") }
fn here(p: &Path) -> bool { std::fs::symlink_metadata(p).is_ok() }
/// Where a file of a move belongs (`root/rel`), when a move may write there.
fn real_of(hub: &Hub, f: &str) -> Option<PathBuf> { let (root, rel) = f.split_once('/')?; if !rel_ok(root, rel) { return None } Some(root_dir(hub, root)?.join(rel)) }

/// What `place` did or was about to do. `own`: this machine had one of its own, which is kept until the move holds.
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
struct Placed {
    /// the sender (`key8`), its lease term, and when
    key: String, term: u64, t: u64,
    /// the move's name
    #[serde(default)] of: String,
    /// all of it is in its place
    done: bool,
    /// the move was taken back: what is not back yet is still to go back
    #[serde(default)] back: bool,
    files: Vec<(String, bool)>,
    secrets: Vec<(String, bool)>,
}
/// Err: there is a record and it cannot be read, so nothing may be placed over it.
fn placed(home: &Path) -> Result<Option<Placed>, String> {
    match std::fs::read(placed_path(home)) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("the record of the last move cannot be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("the record of the last move cannot be read: {e}")),
    }
}
fn write_placed(home: &Path, p: &Placed) -> Result<(), String> {
    let data = serde_json::to_vec(p).map_err(|e| e.to_string())?;
    crate::ckpt::write_atomic(&placed_path(home), &[&data]).map_err(|e| format!("could not keep the move's record: {e}"))
}
/// Moves a file, to another disk too; what is at `to` is replaced only by the whole file.
fn shift(from: &Path, to: &Path) -> Result<(), String> {
    let why = |e: std::io::Error| format!("{}: {e}", to.file_name().unwrap_or_default().to_string_lossy());
    let d = to.parent().ok_or("no folder")?; std::fs::create_dir_all(d).map_err(why)?;
    if std::fs::rename(from, to).is_ok() { return Ok(()) }
    over_disks(from, to, d).map_err(why)
}
/// By way of a new file of its own next to `to`: nothing that is there is written over or removed.
fn over_disks(from: &Path, to: &Path, d: &Path) -> std::io::Result<()> {
    let mut r = [0u8; 12]; crate::plat::fs::random(&mut r).map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "no random name"))?;
    let tmp = d.join(format!(".bp-move-{}", hex::encode(r)));
    let (mut i, m) = (std::fs::File::open(from)?, std::fs::metadata(from)?);
    use crate::plat::fs::OpenOptionsExt;
    let mut o = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let done = std::io::copy(&mut i, &mut o).and_then(|_| o.set_permissions(m.permissions())).and_then(|_| o.sync_all()).and_then(|_| std::fs::rename(&tmp, to));
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done?; drop(i); std::fs::remove_file(from)
}
/// Whether a move may put a file there: nothing is there, or a plain file. A folder or a link stays what it is.
fn free(real: &Path) -> bool { std::fs::symlink_metadata(real).map_or(true, |m| m.is_file()) }
/// Takes away the folders above `p` that are empty now, up to `top`.
fn prune(p: &Path, top: &Path) { let mut d = p.parent(); while let Some(x) = d.filter(|x| *x != top && x.starts_with(top)) { if std::fs::remove_dir(x).is_err() { break } d = x.parent() } }
/// Whose the files and secrets are that wait from a machine: the move's name, when it last brought something, and the moves before it. Of those nothing is
/// taken any more, however late a call of theirs comes. (A sender from before this names no move.)
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Owner { t: u64, of: String, past: Vec<String>,
    /// that move was taken back or cleaned up: it brings nothing more either
    #[serde(default)] closed: bool }
impl Owner {
    fn over(&self, of: &str) -> bool { !of.is_empty() && (self.closed && self.of == of || self.past.iter().any(|x| x == of)) }
    fn goes(&self, of: &str) -> bool { self.of == of && !self.over(of) }
}
fn owner_path(home: &Path, key: &str) -> PathBuf { stages(home).join(format!("{key}.at")) }
fn owner(home: &Path, key: &str) -> Result<Owner, String> {
    match std::fs::read(owner_path(home, key)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("the move's record cannot be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Owner::default()), Err(e) => Err(format!("the move's record cannot be read: {e}")),
    }
}
fn own(home: &Path, key: &str, o: &Owner) -> Result<(), String> {
    use crate::plat::fs::PermissionsExt;
    let d = stages(home); std::fs::create_dir_all(&d).and_then(|_| std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))).map_err(|e| e.to_string())?;
    crate::ckpt::write_atomic(&owner_path(home, key), &[&serde_json::to_vec(o).map_err(|e| e.to_string())?]).map_err(|e| format!("could not keep the move's record: {e}"))
}
/// Whether that move was followed by another from the same machine.
pub fn past(hub: &Hub, link: &str, of: &str) -> bool { owner(&hub.cfg.home, &key8(link)).is_ok_and(|o| o.past.iter().any(|x| x == of)) }
/// Whether nothing of that move is taken any more; also when this cannot be known.
pub fn over(hub: &Hub, link: &str, of: &str) -> bool { !of.is_empty() && owner(&hub.cfg.home, &key8(link)).map_or(true, |o| o.over(of)) }
/// That move brings nothing more, also when this hub starts again. What is still to be cleaned up of it can be.
pub fn shut(hub: &Hub, link: &str, of: &str) -> Result<(), String> { let _g = hub.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner()); shut_in(&hub.cfg.home, &key8(link), of) }
fn shut_in(home: &Path, key: &str, of: &str) -> Result<(), String> {
    let mut o = owner(home, key)?;
    if of.is_empty() || o.over(of) { return Ok(()) }
    if o.of == of { o.closed = true } else { o.past.push(of.into()) }
    if o.t == 0 { o.t = now_ms() / 1000 } own(home, key, &o)
}
/// A move begins: what waits is its own from here on. The one before it holds if it was finished, else it goes back; its secrets come again.
/// Done once for each move: `begin` that comes again changes nothing. `fresh`: its sender knows of no files here, so none wait on.
fn claim(hub: &Hub, key: &str, of: &str, fresh: bool) -> Result<(), String> {
    let home = &hub.cfg.home; let mut o = owner(home, key)?;
    if o.over(of) { return Err(super::homelog::OVER.into()) }
    if o.of == of { return Ok(()) }
    if let Some(mut p) = placed(home)?.filter(|p| p.key == key) {
        if p.done && !p.back && !hub.home_move.copy.back_due.load(SeqCst) { settle_placed(home, &p)? } else { put_back(hub, &mut p)?; hub.home_move.copy.back_due.store(false, SeqCst) }
    }
    clear_stage(home, key, true, fresh)?;
    hub.home_move.copy.last.lock().unwrap().retain(|k, _| !k.starts_with(key)); o.closed = false;
    let was = std::mem::replace(&mut o.of, of.into());
    if !was.is_empty() { super::homelog::end(hub, &was); o.past.push(was); let n = o.past.len().saturating_sub(64); o.past.drain(..n); }
    o.t = now_ms() / 1000; own(home, key, &o)
}
/// Whether what this move brought is being put in place, or is: nothing that it still says changes what waits. On disk, so after a restart too.
fn frozen(home: &Path, key: &str, of: &str) -> Result<bool, String> { Ok(!of.is_empty() && placed(home)?.is_some_and(|p| p.key == key && p.of == of)) }
/// A call that brings something: only of the move that is going on. A sender that names none begins with what it brings.
fn brings(hub: &Hub, key: &str, of: &str) -> Result<(), String> {
    let home = &hub.cfg.home; let mut o = owner(home, key)?; let now = now_ms() / 1000;
    if frozen(home, key, of)? { return Err(super::homelog::OVER.into()) }
    if !o.goes(of) { if !of.is_empty() { return Err(super::homelog::OVER.into()) } claim(hub, key, of, false)?; o = owner(home, key)?; }
    if o.t + 60 < now { o.t = now; own(home, key, &o)? } Ok(())
}

/// One piece of a file, at its offset: a piece sent again writes the same bytes once. Only the first may begin a file.
pub fn take_piece(hub: &Hub, link: &str, (of, seq): (&str, u64), root: &str, rel: &str, off: u64, bytes: &[u8]) -> std::io::Result<()> {
    use crate::plat::fs::OpenOptionsExt;
    let (home, key, f) = (&hub.cfg.home, key8(link), format!("{root}/{rel}"));
    let path = stage_of(home, &key, &f);
    let no = |e: String| std::io::Error::new(std::io::ErrorKind::Other, e);
    // (a sender that names no move is from before this: its first piece may end what an earlier move left)
    if of.is_empty() && off == 0 { let _g = hub.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner()); brings(hub, &key, of).map_err(no)?; }
    let _g = hub.home_move.copy.brought.read().unwrap_or_else(|e| e.into_inner());
    if !owner(home, &key).map_err(no)?.goes(of) || frozen(home, &key, of).map_err(no)? { return Err(no(super::homelog::OVER.into())) }
    // (a piece whose answer was lost and that arrives once more after the ones that follow it would cut the file short)
    let last = hub.home_move.copy.last_of(&key, &f); let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if seq < *last { return Ok(()) } *last = seq;
    // (said now, not after all the rest went)
    if off == 0 && real_of(hub, &f).is_none_or(|r| !free(&r)) { return Err(no("a folder or a link of that name is there".into())) }
    if off == 0 { if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; } }
    else if std::fs::symlink_metadata(&path).map_or(0, |m| m.len()) < off { return Err(no("what comes before this piece is not here".into())) }
    let mut o = std::fs::OpenOptions::new(); o.create(off == 0).write(true).truncate(off == 0); if secret_file(&f) { o.mode(0o600); }
    let mut w = o.open(&path)?; w.seek(SeekFrom::Start(off))?; w.write_all(bytes)?; w.set_len(off + bytes.len() as u64)?; w.sync_all()
}

/// Who set a secret that a move brought, as the vault says it.
const BY: &str = "home move";
/// The hub's own names in the vault for what a move brings or replaces: not this machine's to carry on.
pub fn passing(name: &str) -> bool { name.starts_with("hub.move.") || name.starts_with("hub.movewas.") }
fn in_name(key: &str, name: &str) -> String { format!("hub.move.{key}.{}", key8(name)) }
fn was_name(name: &str) -> String { format!("hub.movewas.{}", key8(name)) }
fn vault_get(name: &str) -> Option<String> { use crate::settings::vault as v; if v::reserved(name) { v::own_get(name) } else { v::person_get(name) } }
fn vault_put(name: &str, value: &str, purpose: &str, by: &str) -> Result<(), String> {
    use crate::settings::vault as v;
    let r = if v::reserved(name) { v::own_put(name, value, purpose) } else { v::put(name, value, purpose, by) };
    if r.starts_with("fail") { Err(r) } else { Ok(()) }
}
/// A secret that waits in the vault: `{name, value, purpose}`.
fn waiting(n: &str) -> Option<Value> { crate::settings::vault::own_get(n).and_then(|t| serde_json::from_str(&t).ok()) }
/// Keeps a secret a move brings until the move is finished. One this machine has of its own stays, and `differs` tells the sender that it is another
/// value; only one that an earlier move brought and nobody changed since is replaced.
pub fn take_secret(hub: &Hub, link: &str, of: &str, name: &str, value: &str, purpose: &str) -> Value {
    use crate::settings::vault as v;
    if !v::valid_name(name) || passing(name) { return json!({"ok": false, "error": "not a secret's name"}) }
    let (key, _g) = (key8(link), hub.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner()));
    if let Err(e) = brings(hub, &key, of) { return json!({"ok": false, "error": e}) }
    let n = in_name(&key, name);
    let differs = v::made(name).is_some_and(|(_, by)| v::holds(name, value) != Some(true) && by != BY);
    if differs || v::holds(name, value) == Some(true) {
        // (an earlier try may have brought another value)
        if v::made(&n).is_some() && v::own_del(&n).starts_with("fail") { return json!({"ok": false, "error": "the vault could not be written"}) }
        return if differs { json!({"ok": true, "differs": true}) } else { json!({"ok": true}) }
    }
    match vault_put(&n, &json!({"name": name, "value": value, "purpose": purpose}).to_string(), "", "") { Ok(()) => json!({"ok": true}), Err(e) => json!({"ok": false, "error": e}) }
}

/// The move is finished: what waits is put in its place. Asked again (the answer was lost, or this hub ended half way) it goes on where it was.
pub fn place(hub: &Hub, link: &str, of: &str, term: u64) -> Result<(), String> {
    use crate::settings::vault as v;
    let (home, key) = (&hub.cfg.home, key8(link));
    let _g = hub.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner());
    let o = owner(home, &key)?; if !o.goes(of) { return Err(super::homelog::OVER.into()) }
    let mut p = match placed(home)? {
        Some(p) if p.key == key && p.of == of && p.term == term && term > 0 && !p.back => { if p.done { return Ok(()) } p }
        // another move's: one that was in its place holds, one that stopped half way goes back
        // (what waits stays: a sender that names no move never says `kept`, and its next one waits in the same folder)
        Some(mut p) => { if p.done && !p.back && !hub.home_move.copy.back_due.load(SeqCst) { shut_in(home, &p.key, &p.of)?; forget_placed(home, &p)? } else { put_back(hub, &mut p)?; hub.home_move.copy.back_due.store(false, SeqCst) } Placed::default() }
        // (without a record nothing was put aside)
        None => { if let Err(e) = std::fs::remove_dir_all(home.join("home-move-before")) { if e.kind() != std::io::ErrorKind::NotFound { return Err(e.to_string()) } } Placed::default() }
    };
    p.key = key.clone(); p.of = of.into(); p.term = term; p.t = now_ms() / 1000;
    let mut fs = vec![]; super::walk(&stages(home), &key, false, &mut fs);
    let known: HashSet<String> = p.files.iter().map(|x| x.0.clone()).collect();
    for f in fs.iter().filter_map(|f| f.strip_prefix(&format!("{key}/"))) {
        let Some(real) = real_of(hub, f) else { continue };
        if !free(&real) { return Err(format!("{}: a folder or a link of that name is there", f.split_once('/').map_or(f, |x| x.1))) }
        if !known.contains(f) { p.files.push((f.to_string(), here(&real))) }
    }
    let mut come = vec![];
    for n in v::own_names(&format!("hub.move.{key}.")) {
        let w = waiting(&n).ok_or("the secrets that came cannot be read (is the vault locked?)")?; let name = gs(&w, "name").to_string();
        if !p.secrets.iter().any(|x| x.0 == name) {
            match v::made(&name) {
                None => p.secrets.push((name, false)),
                Some((_, by)) if by == BY && v::holds(&name, gs(&w, "value")) != Some(true) => {
                    let old = vault_get(&name).ok_or("the secrets here cannot be read (is the vault locked?)")?;
                    vault_put(&was_name(&name), &json!({"name": name, "value": old}).to_string(), "", "")?;
                    p.secrets.push((name, true));
                }
                Some(_) => continue, // (this machine's own, or the same)
            }
        }
        come.push(w);
    }
    write_placed(home, &p)?;
    for (f, own) in &p.files {
        let (from, Some(to)) = (stage_of(home, &key, f), real_of(hub, f)) else { continue };
        if !here(&from) { continue } // (in its place already)
        let old = before_of(home, f);
        if *own && !here(&old) { shift(&to, &old)? }
        shift(&from, &to)?; prune(&from, &stages(home));
    }
    for w in &come { if v::holds(gs(w, "name"), gs(w, "value")) != Some(true) { vault_put(gs(w, "name"), gs(w, "value"), gs(w, "purpose"), BY)? } }
    p.done = true; write_placed(home, &p)
}
/// Puts everything back as it was before `place`; the files wait again for the next try. Each step may be done twice.
fn put_back(hub: &Hub, p: &mut Placed) -> Result<(), String> {
    use crate::settings::vault as v;
    let home = &hub.cfg.home;
    if !p.back { p.back = true; write_placed(home, p)?; }
    for (f, own) in &p.files {
        let (at, Some(real)) = (stage_of(home, &p.key, f), real_of(hub, f)) else { continue };
        let old = before_of(home, f);
        if *own { if here(&old) { if here(&real) { shift(&real, &at)? } shift(&old, &real)? } }
        // (once all was in place, what waits under that name came late and this is the move's)
        else if here(&real) && (!here(&at) || p.done) { shift(&real, &at)?; if let Some(top) = f.split_once('/').and_then(|(root, _)| root_dir(hub, root)) { prune(&real, &top) } }
    }
    for (name, own) in &p.secrets {
        let Some(w) = waiting(&in_name(&p.key, name)) else { if v::made(&in_name(&p.key, name)).is_some() { return Err("the vault is locked".into()) } continue };
        if v::holds(name, gs(&w, "value")) != Some(true) { continue } // (changed here since: not the move's any more)
        if *own { let was = waiting(&was_name(name)).ok_or("the secret that was here before cannot be read")?; vault_put(name, gs(&was, "value"), "", BY)?; }
        else { let r = if v::reserved(name) { v::own_del(name) } else { v::del(name) }; if r.starts_with("fail") { return Err(r) } }
    }
    forget_placed(home, p)
}
/// The record and what it kept of this machine's are over.
fn forget_placed(home: &Path, p: &Placed) -> Result<(), String> {
    use crate::settings::vault as v;
    for (name, _) in p.secrets.iter().filter(|x| x.1) { let n = was_name(name); if v::made(&n).is_some() { let r = v::own_del(&n); if r.starts_with("fail") { return Err(r) } } }
    let gone = |r: std::io::Result<()>| match r { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()), _ => Ok(()) };
    gone(std::fs::remove_dir_all(home.join("home-move-before")))?;
    gone(std::fs::remove_file(placed_path(home)))
}
/// The move holds: what it brought is this machine's.
fn settle_placed(home: &Path, p: &Placed) -> Result<(), String> { shut_in(home, &p.key, &p.of)?; clear_stage(home, &p.key, true, true)?; forget_placed(home, p) }
/// Takes away what waits from that machine: the secrets, the files that are not secret, or both.
fn clear_stage(home: &Path, key: &str, secrets: bool, files: bool) -> Result<usize, String> {
    use crate::settings::vault as v;
    let mut n = 0;
    if secrets { for x in v::own_names(&format!("hub.move.{key}.")) { let r = v::own_del(&x); if r.starts_with("fail") { return Err(r) } n += 1 } }
    let mut fs = vec![]; super::walk(&stages(home), key, false, &mut fs);
    for f in fs { let s = f.strip_prefix(&format!("{key}/")).is_some_and(secret_file); if if s { secrets } else { files } { n += usize::from(drop_staged(home, &f)?) } }
    if files { let _ = std::fs::remove_dir_all(stages(home).join(key)); }
    Ok(n)
}
fn drop_staged(home: &Path, f: &str) -> Result<bool, String> {
    let p = stages(home).join(f);
    match std::fs::remove_file(&p) { Ok(()) => { prune(&p, &stages(home)); Ok(true) } Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false), Err(e) => Err(e.to_string()) }
}
/// The move with this lease term was taken back (`home.retire`): what it placed goes back. What cannot go back now is tried again by `sweep`.
pub fn take_back(hub: &Hub, link: &str, term: u64) -> Result<(), String> {
    let _g = hub.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner());
    match placed(&hub.cfg.home)? {
        Some(mut p) if p.key == key8(link) && (p.term == term || p.back) => { let r = put_back(hub, &mut p); hub.home_move.copy.back_due.store(r.is_err(), SeqCst); r }
        _ => Ok(())
    }
}
/// A finish that failed here after `place`.
pub fn unplace(hub: &Hub, link: &str, term: u64) { if let Err(e) = take_back(hub, link, term) { eprintln!("backplane: home move: not put back yet: {e}") } }
/// Each minute: what could not go back then, and a move whose sender never came back to say how it ended.
pub fn sweep(hub: &Hub, now: u64) {
    let home = &hub.cfg.home;
    if !stages(home).exists() && !placed_path(home).exists() { return }
    let _g = hub.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner());
    let r = match placed(home) {
        Ok(Some(mut p)) => if p.back || hub.home_move.copy.back_due.load(SeqCst) || !p.done && now > p.t + SECRETS_KEPT_S { put_back(hub, &mut p).inspect(|_| hub.home_move.copy.back_due.store(false, SeqCst)) } else if p.done && now > p.t + SECRETS_KEPT_S { shut_in(home, &p.key, &p.of).and_then(|_| forget_placed(home, &p)) } else { Ok(()) },
        Ok(None) => Ok(()), Err(e) => Err(e),
    };
    if let Err(e) = r { eprintln!("backplane: home move: {e}"); return }
    for e in std::fs::read_dir(stages(home)).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned(); let Some(key) = name.strip_suffix(".at") else { continue };
        let t = owner(home, key).map_or(0, |o| o.t);
        if now > t + SECRETS_KEPT_S { match clear_stage(home, key, true, now > t + FILES_KEPT_S) { Ok(_) if now > t + FILES_KEPT_S => { let _ = std::fs::remove_file(e.path()); } Ok(_) => {} Err(e) => eprintln!("backplane: home move: {e}") } }
    }
}
pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Result<Value, String> {
    let (h, link, p, have) = (hub.clone(), link.to_string(), p.clone(), m == "home.have");
    tokio::task::spawn_blocking(move || {
        let (home, key) = (&h.cfg.home, key8(&link));
        let of = gs(&p, "of");
        if p["begin"] == true { let _g = h.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner()); return claim(&h, &key, of, p["fresh"] == true).map(|_| json!({})) }
        let list = p["files"].as_array().cloned().unwrap_or_default();
        if have {
            // `[root, rel, size, sha256, whole]` each: the numbers of those that are here exactly so. What waits counts first; a part of a file counts
            // only there, as the next piece is written there.
            let _g = h.home_move.copy.brought.read().unwrap_or_else(|e| e.into_inner());
            if !owner(home, &key)?.goes(of) { return Err(super::homelog::OVER.into()) }
            let has = |f: &Value| {
                let (root, rel, size, sha) = (f[0].as_str()?, f[1].as_str()?, f[2].as_u64()?, f[3].as_str()?);
                let entry = botmove::ManifestEntry { rel: rel.into(), size, sha256: String::new(), is_symlink: false };
                if botmove::validate_manifest_entry(&entry).is_err() || !rel_ok(root, rel) { return None }
                let staged = stage_of(home, &key, &format!("{root}/{rel}"));
                let path = if here(&staged) { staged } else if f[4] == true { root_dir(&h, root)?.join(rel) } else { return None };
                let m = std::fs::symlink_metadata(&path).ok()?;
                (m.is_file() && m.len() == size && head_hash(&path, size)? == sha).then_some(())
            };
            return Ok(json!({"have": list.iter().enumerate().filter_map(|(n, f)| has(f).map(|_| n)).collect::<Vec<_>>()}))
        }
        let _g = h.home_move.copy.brought.write().unwrap_or_else(|e| e.into_inner());
        // (said by a move that another has followed: what waits or is kept now is not its own. It is done all the same)
        let mine = placed(home)?.filter(|x| x.key == key && x.of == of);
        if p["kept"] == true { if let Some(x) = mine { if x.back || !x.done { return Err("that move is not in its place here".into()) } settle_placed(home, &x)? } shut_in(home, &key, of)?; return Ok(json!({})) }
        if owner(home, &key)?.of != of { return Ok(json!({"moot": true})) }
        let ends = p["secrets"] == true || p["all"] == true;
        if let Some(mut x) = mine {
            // (one that could not go back at once does now, before what it brought leaves)
            if x.back || h.home_move.copy.back_due.load(SeqCst) { put_back(&h, &mut x)?; h.home_move.copy.back_due.store(false, SeqCst) }
            // the sender takes a move back (`home.retire`, its lease term) before it asks for this; one that it did not take back holds
            else if ends && x.done { settle_placed(home, &x)? }
        }
        let mut n = 0; if !ends && frozen(home, &key, of)? { return Ok(json!({"moot": true})) }
        for f in list.iter().filter_map(Value::as_str) { if f.split_once('/').is_some_and(|(root, rel)| rel_ok(root, rel)) {
            let last = h.home_move.copy.last_of(&key, f); let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            let seq = p["seq"].as_u64().unwrap_or(u64::MAX); if seq < *last { continue } if seq != u64::MAX { *last = seq }
            n += usize::from(drop_staged(home, &format!("{key}/{f}"))?)
        } }
        // (only said of a move that ended: a call of it still on the way brings nothing back)
        if ends { shut_in(home, &key, of)?; n += clear_stage(home, &key, true, p["all"] == true)? }
        Ok(json!({"removed": n}))
    }).await.map_err(|_| "it could not be done".to_string())?
}

#[cfg(test)]
#[path = "homecopy_tests.rs"]
mod tests;
