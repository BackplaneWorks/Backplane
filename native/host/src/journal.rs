//! `<log>.journal`: what makes a commit to the hub's log durable without growing a file (docs/COMMIT-JOURNAL.md). An fdatasync of a file that grew also commits the file system's own
//! journal (the new size and extents), behind everybody else's metadata; one of a block that was written before does not. So a commit goes to the log unsynced and, as one checksummed
//! record, over old blocks here, and only this file is synced. The log is synced behind it, and a record's blocks are used again only after that.
//! Whoever opens the log for writing first puts back what it lacks (`recover`). When that cannot be written (a full disk) the store opens all the same: it reads those lines from memory (`Hot`),
//! refuses commits, and tries again until they are on the disk (`Debt`). `open_read_only` reads them from memory too and writes nothing.
//! Every record starts on a block of its own, so a torn write can only spoil the record being written, never one that was acknowledged.
use anyhow::{Context, Result};
use crate::plat::fs::{FileExt, OpenOptionsExt};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Release}};
use std::sync::{Arc, Mutex};

pub(crate) const BLOCK: usize = 4096;
/// The whole file, its header block included: 8 MiB.
#[cfg(target_os = "linux")]
pub(super) const BLOCKS: u64 = 2048;
const HEAD_MAGIC: &[u8; 8] = b"BPJRNL1\n";
const REC_MAGIC: &[u8; 8] = b"\0BPJREC1";
/// magic, run, seq, start, len, synced, anchor, sum
pub(crate) const REC_HEAD: usize = 8 + 16 + 8 * 6;
/// Commits that sync the log itself before the journal is made, by the thread behind them: a start writes nothing for it, and a hub that hardly writes never has one.
pub(super) const WARM: u64 = 64;
/// How long a commit may wait for its sync of the log. After a power cut a build that does not know this file misses at most about this much.
pub(super) const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The journal could not be read, or the log beside it: what is missing cannot be known. An older build would pass over it and go on without those lines (main.rs `exit_code`).
/// Lines that cannot be written back are no such error: see `Debt`.
#[derive(Debug)]
pub struct JournalAccess;
impl std::fmt::Display for JournalAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("reading the last commits in the log's journal") }
}

fn beside(log: &Path, ext: &str) -> PathBuf { let mut n = log.as_os_str().to_owned(); n.push(ext); n.into() }
pub(crate) fn path_of(log: &Path) -> PathBuf { beside(log, ".journal") }
/// A journal that is not this log's, or that another program wrote past: kept (the last one), never used.
pub(crate) fn aside_of(log: &Path) -> PathBuf { beside(log, ".journal.aside") }
fn home(log: &Path) -> &Path { log.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")) }
pub(super) fn sync_home(log: &Path) -> io::Result<()> { crate::plat::fs::sync_dir(home(log)) }

/// `<log>.journal.on`, an empty file: the person's own switch for this one home (docs/COMMIT-JOURNAL.md).
pub(crate) fn switch_of(log: &Path) -> PathBuf { beside(log, ".journal.on") }
/// Off unless asked for: `BACKPLANE_LOG_JOURNAL=1` (any other value is no, whatever the file says), or the file `switch_of`.
pub(super) fn asked(log: &Path, env: Option<&std::ffi::OsStr>) -> bool { match env { Some(v) => v == "1", None => switch_of(log).exists() } }
/// When asked for, and only where the gain was measured: Linux on ext4. Anywhere else the log is synced at each commit, as ever.
/// Its blocks, and the commits before it is made.
pub(super) fn wanted(path: &Path, log: &File) -> Option<(u64, u64)> {
    if !asked(path, std::env::var_os("BACKPLANE_LOG_JOURNAL").as_deref()) { return None }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: `log` is open and `s` is a plain C struct the call fills.
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        (unsafe { libc::fstatfs(log.as_raw_fd(), &mut s) } == 0 && s.f_type as u64 == 0xEF53).then_some((BLOCKS, WARM))
    }
    #[cfg(not(target_os = "linux"))]
    { let _ = log; None }
}

/// How far past the end of the log its blocks are allocated while there is a journal of `blocks`: twice its size, so that it is topped up long before commits reach the end of them.
pub(super) fn reach(blocks: u64) -> u64 { (2 * blocks * BLOCK as u64).max(1 << 20) }
/// Blocks for `log` from `from` on, without changing its length. The caller syncs it: then what the journal holds can be put back on a disk with no room left.
pub(super) fn reserve(log: &File, from: u64, len: u64) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        loop {
            // SAFETY: `log` is open; the call takes no pointer.
            if unsafe { libc::fallocate(log.as_raw_fd(), libc::FALLOC_FL_KEEP_SIZE, from as libc::off_t, len as libc::off_t) } == 0 { return Ok(()) }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted { return Err(e) }
        }
    }
    // no journal is made there outside the tests (`wanted`)
    #[cfg(not(target_os = "linux"))]
    { let _ = (log, from, len); Ok(()) }
}

/// The bytes just before `at`: a journal belongs to the log that has them.
fn anchor(log: &File, at: u64) -> io::Result<u64> {
    let mut b = vec![0u8; at.min(BLOCK as u64) as usize];
    let from = at - b.len() as u64;
    log.read_exact_at(&mut b, from)?;
    Ok(crate::ckpt::fnv_parts(&[&at.to_le_bytes(), &b]))
}

pub(super) struct Journal {
    f: File, path: PathBuf, blocks: u64, run: [u8; 16], seq: u64, next: u64,
    /// first block, blocks and end in the log of each record the log may still lack, oldest first
    held: VecDeque<(u64, u64, u64)>,
    #[cfg(test)] pub(super) fail: std::sync::Arc<super::Faults>,
}
impl Journal {
    /// Every block written and synced before the first record: nothing is left to allocate at a commit.
    pub(super) fn create(log: &Path, blocks: u64) -> io::Result<Journal> {
        let path = path_of(log);
        let mut o = OpenOptions::new();
        let f = o.read(true).write(true).create_new(true).mode(0o600).open(&path)?;
        let mut j = Journal { f, path, blocks, run: [0; 16], seq: 0, next: 1, held: VecDeque::new(), #[cfg(test)] fail: Default::default() };
        let made = (|| {
            if !crate::plat::hub::lock(&j.f) { return Err(io::Error::other("the journal is locked")) }
            (&j.f).write_all(&vec![0u8; blocks as usize * BLOCK])?;
            j.f.sync_all()?;
            j.reset()?;
            sync_home(log)
        })();
        if let Err(e) = made { let _ = std::fs::remove_file(&j.path); return Err(e) }
        Ok(j)
    }
    /// Forget every record, for good. Only when the log is synced whole: a header torn here costs nothing.
    pub(super) fn reset(&mut self) -> io::Result<()> {
        crate::plat::fs::random(&mut self.run)?;
        let mut b = vec![0u8; BLOCK];
        b[..8].copy_from_slice(HEAD_MAGIC); b[8..24].copy_from_slice(&self.run);
        let sum = crate::ckpt::fnv(&b[..24]); b[24..32].copy_from_slice(&sum.to_le_bytes());
        #[cfg(test)] self.fail.hit(super::Faults::JOURNAL)?;
        self.f.write_all_at(&b, 0)?;
        self.f.sync_data()?;
        self.held.clear(); self.next = 1;
        Ok(())
    }
    pub(super) fn blocks(&self) -> u64 { self.blocks }
    pub(super) fn half_full(&self) -> bool { self.held.iter().map(|h| h.1).sum::<u64>() > self.blocks / 2 }
    fn place(&self, n: u64) -> Option<u64> {
        if n > self.blocks / 4 { return None }
        let Some(&(tail, ..)) = self.held.front() else { return Some(if self.next + n <= self.blocks { self.next } else { 1 }) };
        if self.next <= tail { return (self.next + n <= tail).then_some(self.next) }
        if self.next + n <= self.blocks { Some(self.next) } else { (1 + n <= tail).then_some(1) }
    }
    /// `bytes`, which `log` already has at `start`, durable when this returns true. False: no room, nothing was written. `synced`: how far the log itself is on the disk.
    pub(super) fn put(&mut self, log: &File, start: u64, bytes: &[u8], synced: u64) -> io::Result<bool> {
        while self.held.front().is_some_and(|h| h.2 <= synced) { self.held.pop_front(); }
        let n = (REC_HEAD + bytes.len()).div_ceil(BLOCK) as u64;
        let Some(at) = self.place(n) else { return Ok(false) };
        let a = anchor(log, start)?;
        self.seq += 1;
        let mut b = Vec::with_capacity(n as usize * BLOCK);
        b.extend_from_slice(REC_MAGIC); b.extend_from_slice(&self.run);
        for v in [self.seq, start, bytes.len() as u64, synced, a] { b.extend_from_slice(&v.to_le_bytes()); }
        let sum = crate::ckpt::fnv_parts(&[&b, bytes]);
        b.extend_from_slice(&sum.to_le_bytes()); b.extend_from_slice(bytes); b.resize(n as usize * BLOCK, 0);
        #[cfg(test)] self.fail.hit(super::Faults::JOURNAL)?;
        self.f.write_all_at(&b, at * BLOCK as u64)?;
        self.f.sync_data()?;
        self.held.push_back((at, n, start + bytes.len() as u64)); self.next = at + n;
        Ok(true)
    }
    /// The log's bytes from `from` to `to`, all acknowledged, from the records here.
    fn bytes(&self, from: u64, to: u64) -> io::Result<Vec<u8>> {
        if from == to { return Ok(vec![]) }
        let mut b = vec![0u8; self.blocks as usize * BLOCK];
        self.f.read_exact_at(&mut b, 0)?;
        let Found::Owed(o) = read(&b) else { return Err(io::Error::other("the log's journal cannot be read")) };
        let (a, z) = (from.checked_sub(o.from), to.checked_sub(o.from));
        a.zip(z).and_then(|(a, z)| o.bytes.get(a as usize..z as usize)).map(<[u8]>::to_vec).ok_or_else(|| io::Error::other("the log's journal lacks a commit"))
    }
    /// A sync of the log failed: what the disk may lack of it, `from` to `to`, is owed from now on. The journal back when it cannot be read.
    pub(super) fn owe(self, from: u64, to: u64) -> std::result::Result<Debt, (Journal, io::Error)> {
        match self.bytes(from, to) { Ok(bytes) => Ok(Debt { f: self.f, what: What::Put(Arc::new(Over { from, bytes }), true) }), Err(e) => Err((self, e)) }
    }
    /// The file gone for good. The log must be synced whole.
    pub(super) fn remove(&self, log: &Path) -> io::Result<()> {
        #[cfg(test)] self.fail.hit(super::Faults::REMOVE)?;
        match std::fs::remove_file(&self.path) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e), _ => {} }
        sync_home(log)
    }
}

/// What the log must hold from `from` on, and the `anchor` there.
struct Owed { from: u64, anchor: u64, bytes: Vec<u8> }
enum Found { Nothing, Unknown, Owed(Owed) }
fn read(b: &[u8]) -> Found {
    let u = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    if b.len() < BLOCK || b[..BLOCK].iter().all(|c| *c == 0) { return Found::Nothing } // never finished being made
    if &b[..8] != HEAD_MAGIC || crate::ckpt::fnv(&b[..24]) != u(24) { return Found::Unknown }
    let run = &b[8..24];
    struct Rec { seq: u64, start: u64, end: u64, synced: u64, anchor: u64, at: usize }
    let mut recs = Vec::new();
    let mut at = BLOCK;
    while at + REC_HEAD <= b.len() {
        let len = u(at + 40);
        if &b[at..at + 8] == REC_MAGIC && &b[at + 8..at + 24] == run && len <= (b.len() - at - REC_HEAD) as u64 {
            let body = at + REC_HEAD;
            if crate::ckpt::fnv_parts(&[&b[at..body - 8], &b[body..body + len as usize]]) == u(body - 8) {
                if let Some(end) = u(at + 32).checked_add(len) { recs.push(Rec { seq: u(at + 24), start: u(at + 32), end, synced: u(at + 48), anchor: u(at + 56), at: body }); }
            }
        }
        at += BLOCK;
    }
    recs.sort_by_key(|r| r.seq);
    let Some(last) = recs.last() else { return Found::Nothing };
    // Back from the newest, one before the other, as far as the sync point it knew. The log may have been synced further since, and the oldest of these overwritten by a
    // commit that never ended: what is missing before the first of an unbroken run was on the disk, and the fingerprint at that place says whether it is.
    let (synced, mut first) = (last.synced, recs.len() - 1);
    while first > 0 && recs[first].start > synced && recs[first - 1].end == recs[first].start { first -= 1; }
    let run = &recs[first..];
    Found::Owed(Owed { from: run[0].start, anchor: run[0].anchor, bytes: run.iter().flat_map(|r| &b[r.at..r.at + (r.end - r.start) as usize]).copied().collect() })
}

enum Judged { Whole, Lacks, Other }
fn judge(log: &File, o: &Owed) -> io::Result<Judged> {
    let len = log.metadata()?.len();
    if len < o.from || anchor(log, o.from)? != o.anchor { return Ok(Judged::Other) }
    let mut have = vec![0u8; (len - o.from).min(o.bytes.len() as u64) as usize];
    log.read_exact_at(&mut have, o.from)?;
    let Some(bad) = have.iter().zip(&o.bytes).position(|(a, b)| a != b) else { return Ok(if have.len() == o.bytes.len() { Judged::Whole } else { Judged::Lacks }) };
    // a hole a power cut left: a page that never reached the disk reads as zeros, and no line holds one
    if have.iter().zip(&o.bytes).all(|(a, b)| a == b || *a == 0) { return Ok(Judged::Lacks) }
    // Something else is there. A whole line that is not ours was written by another program after an unclean end: both cannot have the place.
    use std::io::Seek;
    let first = o.bytes[..bad].iter().rposition(|c| *c == b'\n').map_or(0, |n| n + 1);
    let mut f = log.try_clone()?; f.seek(io::SeekFrom::Start(o.from + first as u64))?;
    let (mut r, mut at, mut line) = (io::BufReader::new(f), first, Vec::new());
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') { return Ok(Judged::Lacks) }
        let ours = o.bytes.get(at..at + n) == Some(&line[..]);
        if !ours && n > 1 && serde_json::from_slice::<serde::de::IgnoredAny>(&line[..n - 1]).is_ok() { return Ok(Judged::Other) }
        at += n;
    }
}
/// The log's own disk errors on demand, by its path: recovery runs before there is a store to ask.
#[cfg(test)]
pub(super) mod stuck {
    use super::*;
    pub const WRITE: u8 = 0;
    pub const SYNC: u8 = 1;
    pub const HOME: u8 = 2;
    pub const REMOVE: u8 = 3;
    pub const LAST: u8 = 4;
    /// The step that fails, with which error, and how many bytes a failing write leaves.
    static AT: Mutex<Vec<(PathBuf, u8, i32, usize)>> = Mutex::new(Vec::new());
    pub fn set(log: &Path, step: u8, errno: i32, part: usize) { clear(log); AT.lock().unwrap().push((log.into(), step, errno, part)); }
    pub fn clear(log: &Path) { AT.lock().unwrap().retain(|a| a.0 != log); }
    pub fn hit(log: &Path, step: u8) -> std::result::Result<(), (io::Error, usize)> { match AT.lock().unwrap().iter().find(|a| a.0 == log && a.1 == step) { Some(a) => Err((io::Error::from_raw_os_error(a.2), a.3)), None => Ok(()) } }
}

/// Lines of the log that are durable in its journal and may not be in the log itself: its bytes from `from` on.
pub(super) struct Over { from: u64, bytes: Vec<u8> }
impl Over { fn end(&self) -> u64 { self.from + self.bytes.len() as u64 } }
/// The hot log as its readers see it: the file, and over it what the disk would not take yet.
#[derive(Clone)]
pub(super) struct Hot { f: Arc<File>, over: Option<Arc<Over>> }
impl Hot {
    pub(super) fn new(f: File, over: Option<Arc<Over>>) -> Hot { Hot { f: Arc::new(f), over } }
    pub(super) fn with(&self, over: Option<Arc<Over>>) -> Hot { Hot { f: self.f.clone(), over } }
    pub(super) fn file(&self) -> &File { &self.f }
    pub(super) fn size(&self) -> io::Result<u64> { Ok(self.f.metadata()?.len().max(self.over.as_ref().map_or(0, |o| o.end()))) }
    pub(super) fn read_exact_at(&self, b: &mut [u8], at: u64) -> io::Result<()> {
        let Some(o) = &self.over else { return self.f.read_exact_at(b, at) };
        let (from, to, end) = (o.from, o.end(), at + b.len() as u64);
        if at < from { self.f.read_exact_at(&mut b[..(end.min(from) - at) as usize], at)?; }
        let (a, z) = (at.max(from), end.min(to));
        if a < z { b[(a - at) as usize..(z - at) as usize].copy_from_slice(&o.bytes[(a - from) as usize..(z - from) as usize]); }
        if end > to { let a = at.max(to); self.f.read_exact_at(&mut b[(a - at) as usize..], a)?; }
        Ok(())
    }
    /// All of it from `at` on, as it is now.
    pub(super) fn from(&self, at: u64) -> io::Result<Box<dyn Read + Send>> {
        if self.over.is_some() { return Ok(Box::new(Rest { to: self.size()?, hot: self.clone(), at })) }
        use std::io::Seek;
        let mut f = self.f.try_clone()?; f.seek(io::SeekFrom::Start(at))?;
        Ok(Box::new(f))
    }
}
struct Rest { hot: Hot, at: u64, to: u64 }
impl Read for Rest {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = (self.to.saturating_sub(self.at)).min(b.len() as u64) as usize;
        self.hot.read_exact_at(&mut b[..n], self.at)?; self.at += n as u64;
        Ok(n)
    }
}

/// What must be done to the log, and then to its journal, before anything is written to either. The journal stays, locked, until it is: a start after another crash finds it again.
pub(super) struct Debt { #[allow(dead_code)] f: File, what: What }
enum What {
    /// the lines, and whether the log was seen to lack some of them
    Put(Arc<Over>, bool),
    /// it is not this log's: kept under another name
    Aside(&'static str),
    Clear,
}
impl Debt {
    pub(super) fn over(&self) -> Option<Arc<Over>> { match &self.what { What::Put(o, _) => Some(o.clone()), _ => None } }
    /// Every step again from the first, however far an earlier try came: the lines go to their own place, so twice is once.
    pub(super) fn pay(&self, log: &Path) -> Result<()> {
        macro_rules! step { ($s:ident) => { #[cfg(test)] stuck::hit(log, stuck::$s).map_err(|e| e.0)?; } }
        let p = path_of(log);
        let gone = |r: io::Result<()>| match r { Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()), r => r };
        match &self.what {
            What::Aside(why) => {
                step!(REMOVE);
                gone(crate::plat::fs::rename(&p, aside_of(log))).context("set the log's journal aside")?;
                eprintln!("store: {} is not used: {why}. It is kept as {}", p.display(), aside_of(log).display());
                return sync_home(log).context("sync the home");
            }
            // also when the log seems to have them: a sync that failed may have left them in memory alone
            What::Put(o, _) => put_back(log, o).with_context(|| format!("write {}", log.display()))?,
            What::Clear => match OpenOptions::new().write(true).open(log) {
                Ok(f) => { step!(SYNC); f.sync_all().with_context(|| format!("sync {}", log.display()))? }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("open {}", log.display())),
            },
        }
        step!(HOME);
        sync_home(log).context("sync the home")?;
        step!(REMOVE);
        gone(std::fs::remove_file(&p)).with_context(|| format!("remove {}", p.display()))?;
        step!(LAST);
        sync_home(log).context("sync the home")?;
        if let What::Put(o, true) = &self.what { eprintln!("store: the log lacked commits: put back from byte {} to {}", o.from, o.end()); }
        Ok(())
    }
}
/// Over what is there, by a handle of its own: an append handle writes only at the end.
fn put_back(log: &Path, o: &Over) -> io::Result<()> {
    let f = OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(log)?;
    #[cfg(test)] if let Err((e, part)) = stuck::hit(log, stuck::WRITE) { f.write_all_at(&o.bytes[..part.min(o.bytes.len())], o.from)?; return Err(e) }
    f.write_all_at(&o.bytes, o.from)?;
    #[cfg(test)] stuck::hit(log, stuck::SYNC).map_err(|e| e.0)?;
    f.sync_all()
}

/// How long the one that holds the journal may take to let go of it.
const HOLDER: std::time::Duration = std::time::Duration::from_secs(2);
/// Whether `f` is still the file called `p`.
fn still(p: &Path, f: &File) -> bool {
    #[cfg(unix)]
    { use std::os::unix::fs::MetadataExt; matches!((std::fs::metadata(p), f.metadata()), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino())) }
    #[cfg(not(unix))]
    { let _ = f; p.exists() }
}
/// `Busy`: a store that is alive holds the journal (its log is whole), leave it alone.
pub(super) enum Recovered { Free, Busy, Owes(Debt) }
/// Before the log is opened for writing: what it lacks is put back and synced, then the journal goes. What could not be written is owed.
/// An error only when the journal or the log cannot be read: then nobody knows what is missing.
pub(super) fn recover(log: &Path) -> Result<Recovered> {
    let p = path_of(log);
    let until = std::time::Instant::now() + HOLDER;
    let f = loop {
        let f = match OpenOptions::new().read(true).write(true).open(&p).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Err(e) } else { File::open(&p) }) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Recovered::Free),
            Err(e) => return Err(e).with_context(|| format!("open {}", p.display())),
        };
        if crate::plat::hub::lock(&f) { if still(&p, &f) { break f } continue } // (else the one that held it took it away meanwhile)
        // A store that ended a moment ago, or a child process it was just starting, may still have the lock. So it is waited for.
        if std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(20)); continue }
        // A log that lacks nothing is a live store's. (On Windows nobody else may read a locked file.)
        if cfg!(windows) || !File::open(log).is_ok_and(|l| over(log, &l).is_ok_and(|o| o.is_some())) { return Ok(Recovered::Busy) }
        // One that lacks lines is nobody's who writes: a second hub never comes this far (hub.lock). To put the same lines in the same place is safe whoever else does it.
        break f
    };
    let mut b = Vec::new(); // by the handle that holds the lock: on Windows no other may read
    (&f).read_to_end(&mut b).with_context(|| format!("read {}", p.display()))?;
    let what = match read(&b) {
        Found::Nothing => What::Clear,
        Found::Unknown => What::Aside("this build cannot read it"),
        Found::Owed(o) => {
            let l = match File::open(log) { Ok(f) => Some(f), Err(e) if e.kind() == io::ErrorKind::NotFound => None, Err(e) => return Err(e).with_context(|| format!("open {}", log.display())) };
            let j = match &l { Some(f) => judge(f, &o).with_context(|| format!("read {}", log.display()))?, None if o.from == 0 => Judged::Lacks, None => Judged::Other };
            match j {
                Judged::Other => What::Aside("the log is another one, or damaged before the place it goes on from, or another build wrote to it after an unclean end"),
                Judged::Lacks => What::Put(Arc::new(Over { from: o.from, bytes: o.bytes }), true),
                Judged::Whole => What::Put(Arc::new(Over { from: o.from, bytes: o.bytes }), false),
            }
        }
    };
    let d = Debt { f, what };
    let Err(e) = d.pay(log) else { return Ok(Recovered::Free) };
    eprintln!("store: the last commits are still in {} and cannot be written to the log yet: {e:#}. They are read from there, no commit is taken, and this is tried again every second", p.display());
    Ok(Recovered::Owes(d))
}

/// For a reader that may write nothing: what the open `hot` lacks and only the journal has. A store that is alive writes the log first, so its log lacks nothing, unless the disk does not take it.
pub(super) fn over(log: &Path, hot: &File) -> Result<Option<Arc<Over>>> {
    let b = match std::fs::read(path_of(log)) { Ok(b) => b, Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None), Err(e) => return Err(e).context(JournalAccess) };
    Ok(match read(&b) { Found::Owed(o) if matches!(judge(hot, &o)?, Judged::Lacks) => Some(Arc::new(Over { from: o.from, bytes: o.bytes })), _ => None })
}

/// How far the log itself is on the disk. Every sync of a journaled log goes through here: an fsync that fails may drop what it did not write and say so only once, so after one
/// nothing more is synced or claimed until what the disk may lack is written again (`Debt`), and then `moved` starts afresh.
/// `m`: how often `moved`; held for as long as a sync takes, so a commit asks only the other two.
pub(super) struct Flush { synced: AtomicU64, lost: AtomicBool, m: Mutex<u64> }
impl Flush {
    pub(super) fn new(synced: u64) -> Flush { Flush { synced: AtomicU64::new(synced), lost: AtomicBool::new(false), m: Mutex::new(0) } }
    pub(super) fn synced(&self) -> u64 { self.synced.load(Acquire) }
    fn tail(&self) -> std::sync::MutexGuard<'_, u64> { self.m.lock().unwrap_or_else(|e| e.into_inner()) }
    pub(super) fn gen(&self) -> u64 { *self.tail() }
    pub(super) fn lost(&self) -> bool { self.lost.load(Acquire) }
    /// The log was swapped for a synced file of `size` bytes, or is on the disk whole at `size`.
    pub(super) fn moved(&self, size: u64) { let mut t = self.tail(); *t += 1; self.synced.store(size, Release); self.lost.store(false, Release); }
    pub(super) fn cap(&self, size: u64) { let _t = self.tail(); self.synced.fetch_min(size, std::sync::atomic::Ordering::AcqRel); }
    /// `file` (the log as it was at `gen`) on the disk through `upto`. `all`: with the blocks just reserved past its end, even when no byte is new.
    pub(super) fn to(&self, file: &File, gen: u64, upto: u64, all: bool, #[cfg(test)] fail: &super::Faults) -> io::Result<()> {
        prof!("store.flush");
        let t = self.tail();
        if *t != gen { return Ok(()) }
        if self.lost() { return Err(io::Error::other("an earlier sync of the log failed")) }
        if !all && self.synced() >= upto { return Ok(()) }
        #[cfg(test)] if let Err(e) = fail.hit(super::Faults::LOG) { self.lost.store(true, Release); return Err(e) }
        if let Err(e) = if all { file.sync_all() } else { file.sync_data() } { self.lost.store(true, Release); return Err(e) }
        self.synced.fetch_max(upto, std::sync::atomic::Ordering::AcqRel);
        Ok(())
    }
}
