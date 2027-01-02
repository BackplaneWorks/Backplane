//! events.jsonl, format unchanged: one JSON change per line. Whole lines only; a torn tail
//! (bytes after the last newline) is never a line and is closed off with a newline before the
//! next write, as hub does (evlog.js "tail's fix"). A write is fsync'd before it is
//! acknowledged: the log itself, or, where the hub was asked to, its bytes in the journal beside it (`journal.rs`). Older prefixes may be rotated into seekable multi-frame zstd segments under
//! `events-archive/` (`archive.rs`) while keeping global 0-based line indices invariant.
#[path = "archive.rs"]
pub mod archive;
#[path = "journal.rs"]
pub mod journal;

pub use archive::{ArchiveStats, CompactConfig, CompactReport};

use anyhow::{Context, Result};
use serde::de::IgnoredAny;
use crate::plat::fs::{OpenOptionsExt, DirBuilderExt};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use crate::plat::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A lone surrogate escape (\\ud83d with no partner, a pasted half emoji) is not valid JSON text for a Rust
/// parser; hub reads it as U+FFFD (src/web/wire.js json()), and so does this: the line becomes valid.
pub fn clean(line: &str) -> std::borrow::Cow<'_, str> {
    if !line.contains("\\u") { return std::borrow::Cow::Borrowed(line) }
    let b = line.as_bytes();
    let hex4 = |i: usize| -> Option<u32> { b.get(i..i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok()) };
    let mut out = String::with_capacity(line.len());
    let (mut i, mut changed) = (0, false);
    while i < b.len() {
        if b[i] != b'\\' { let n = line[i..].chars().next().unwrap().len_utf8(); out.push_str(&line[i..i + n]); i += n; continue }
        match b.get(i + 1) {
            Some(b'u') => match hex4(i + 2) {
                Some(h) if (0xD800..0xDC00).contains(&h) => {
                    if b.get(i + 6) == Some(&b'\\') && b.get(i + 7) == Some(&b'u') && hex4(i + 8).map_or(false, |l| (0xDC00..0xE000).contains(&l)) { out.push_str(&line[i..i + 12]); i += 12 }
                    else { out.push_str("\\ufffd"); i += 6; changed = true }
                }
                Some(h) if (0xDC00..0xE000).contains(&h) => { out.push_str("\\ufffd"); i += 6; changed = true }
                _ => { out.push_str(&line[i..(i + 2).min(line.len())]); i += 2 }
            },
            // (a backslash before a character of several bytes is not valid JSON, and the line is about to be refused for it, not panicked on)
            Some(_) => { let n = 1 + line[i + 1..].chars().next().map_or(0, char::len_utf8); out.push_str(&line[i..i + n]); i += n }
            None => { out.push('\\'); i += 1 }
        }
    }
    if changed { std::borrow::Cow::Owned(out) } else { std::borrow::Cow::Borrowed(line) }
}

fn quarantine_dir(log: &Path) -> Option<PathBuf> { log.parent().map(|d| d.join("quarantine")) }
/// The lines earlier starts quarantined.
fn held_lines(log: &Path) -> std::collections::HashSet<usize> {
    let Some(q) = quarantine_dir(log) else { return Default::default() };
    std::fs::read_to_string(q.join("lines.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter_map(|v| v["line"].as_u64()).filter(|n| *n > 0).map(|n| n as usize - 1).collect()
}
/// A line that is not JSON: it stays in the log, skipped as it always was, and is now also written down, once, with where it is, so what it held can be looked at.
fn note_bad(log: &Path, at: u64, body: &[u8]) {
    let Some(q) = quarantine_dir(log) else { return };
    let f = q.join("bad-lines.jsonl");
    if std::fs::read_to_string(&f).unwrap_or_default().contains(&format!("\"offset\":{at},")) { return }
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&q);
    let head: String = String::from_utf8_lossy(&body[..body.len().min(4096)]).into_owned();
    if let Ok(mut w) = OpenOptions::new().mode(0o600).create(true).append(true).open(&f) { let _ = writeln!(w, "{}", serde_json::json!({"offset": at, "len": body.len(), "head": head})); }
    eprintln!("store: a line at byte {at} of the log is not JSON: skipped, noted in quarantine/bad-lines.jsonl");
}

/// The whole lines of the hot log from byte `size` on (`bad` were found before it), and the bytes after its last newline. `note`: write a line that is not JSON down.
struct Scan { tail: Vec<Span>, size: u64, torn: usize, bad: usize }
fn scan(path: &Path, hot: &journal::Hot, mut size: u64, mut bad: usize, note: bool) -> Result<Scan> {
    let (mut tail, mut torn) = (Vec::new(), 0usize);
    let mut r = BufReader::with_capacity(1 << 20, hot.from(size)?);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 { break }
        if buf.last() != Some(&b'\n') { torn = n; size += n as u64; break } // after the last newline: not a line
        let body = &buf[..n - 1];
        PROGRESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !body.is_empty() {
            if body.len() > u32::MAX as usize || serde_json::from_str::<IgnoredAny>(&clean(&String::from_utf8_lossy(body))).is_err() { bad += 1; if note { note_bad(path, size, body); } } else { tail.push(Span(size, body.len() as u32)) }
        }
        size += n as u64;
    }
    Ok(Scan { tail, size, torn, bad })
}

/// The log is never held as text: an index of (offset, length) per whole line, lines read back on demand.
/// Cheap to clone and safe to share: readers (a join, a page) take a brief read lock on the index and `pread`
/// the bytes; they never wait for a writer's fsync.
#[derive(Clone)]
pub struct Store { inner: std::sync::Arc<Inner>, pub torn_bytes: usize, pub bad: usize }
/// Disk-backed prefix of the line-offset index (`ckpt/index.bin`), queried via `pread` so millions of
/// line offsets do not occupy ~60+ MB of anonymous heap RAM.
struct DiskIdx {
    file: File,
    lines: usize,
    offs_off: u64,
    lens_off: u64,
}
impl DiskIdx {
    fn get(&self, i: usize) -> std::io::Result<(u64, u32)> {
        let mut ob = [0u8; 8];
        let mut lb = [0u8; 4];
        self.file.read_exact_at(&mut ob, self.offs_off + (i as u64) * 8)?;
        self.file.read_exact_at(&mut lb, self.lens_off + (i as u64) * 4)?;
        Ok((u64::from_le_bytes(ob), u32::from_le_bytes(lb)))
    }
    fn get_range(&self, a: usize, b: usize, out: &mut Vec<(u64, u32)>) -> std::io::Result<()> {
        let n = b.saturating_sub(a);
        if n == 0 { return Ok(()) }
        let mut ob = vec![0u8; n * 8];
        let mut lb = vec![0u8; n * 4];
        self.file.read_exact_at(&mut ob, self.offs_off + (a as u64) * 8)?;
        self.file.read_exact_at(&mut lb, self.lens_off + (a as u64) * 4)?;
        for i in 0..n {
            out.push((crate::ckpt::le64(&ob, i * 8), crate::ckpt::le32(&lb, i * 4)));
        }
        Ok(())
    }
}
// Explicit 4-byte alignment removes tuple padding. Indices are copied
// by value and the persisted offset/length columns are unchanged.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct Span(u64, u32);

impl Span {
    fn pair(self) -> (u64, u32) { (self.0, self.1) }
}
const _: () = assert!(std::mem::size_of::<Span>() == 12);

const TAIL_CHUNK: usize = 4096;

/// Chunked append-only storage for hot-log `Span`s so `Store::append_many` never triggers a
/// large power-of-2 `Vec` reallocation + memcpy under `store.idx.write`.
/// Invariant: every chunk before the last has exact length `TAIL_CHUNK` (48 KiB), so random
/// access is O(1) via `chunks[i / TAIL_CHUNK][i % TAIL_CHUNK]`.
#[derive(Clone, Default)]
struct TailSpans {
    chunks: Vec<Vec<Span>>,
    len: usize,
}

impl TailSpans {
    #[inline]
    fn len(&self) -> usize { self.len }
    #[inline]
    #[allow(dead_code)]
    fn is_empty(&self) -> bool { self.len == 0 }
    #[inline]
    fn get(&self, i: usize) -> Option<Span> {
        if i >= self.len { return None; }
        Some(self.chunks[i / TAIL_CHUNK][i % TAIL_CHUNK])
    }
    #[inline]
    fn push(&mut self, s: Span) {
        if self.chunks.last().map_or(true, |c| c.len() == TAIL_CHUNK) {
            self.chunks.push(Vec::with_capacity(TAIL_CHUNK));
        }
        self.chunks.last_mut().unwrap().push(s);
        self.len += 1;
    }
    fn extend_from_iter(&mut self, iter: impl IntoIterator<Item = Span>) {
        for s in iter {
            self.push(s);
        }
    }
    fn clear(&mut self) {
        self.chunks.clear();
        self.len = 0;
    }
    fn push_range(&self, a: usize, b: usize, out: &mut Vec<(u64, u32)>) {
        let b = b.min(self.len);
        if a >= b { return; }
        out.reserve(b - a);
        let mut cur = a;
        while cur < b {
            let ci = cur / TAIL_CHUNK;
            let off = cur % TAIL_CHUNK;
            let chunk = &self.chunks[ci];
            let take = (b - cur).min(chunk.len() - off);
            out.extend(chunk[off..off + take].iter().copied().map(Span::pair));
            cur += take;
        }
    }
    fn iter(&self) -> impl Iterator<Item = Span> + '_ {
        self.chunks.iter().flat_map(|c| c.iter().copied())
    }
    /// Drop the first `n` spans (used by `save_index` after promoting a prefix to `DiskIdx`).
    fn drain_prefix(&mut self, n: usize) {
        let consumed = n.min(self.len);
        if consumed == 0 { return; }
        if consumed == self.len {
            self.clear();
            return;
        }
        let mut next = TailSpans::default();
        let mut cur = consumed;
        while cur < self.len {
            let ci = cur / TAIL_CHUNK;
            let off = cur % TAIL_CHUNK;
            let chunk = &self.chunks[ci];
            let take = (self.len - cur).min(chunk.len() - off);
            for &s in &chunk[off..off + take] {
                next.push(s);
            }
            cur += take;
        }
        *self = next;
    }
}

impl FromIterator<Span> for TailSpans {
    fn from_iter<T: IntoIterator<Item = Span>>(iter: T) -> Self {
        let mut out = Self::default();
        out.extend_from_iter(iter);
        out
    }
}

impl From<Vec<Span>> for TailSpans {
    fn from(v: Vec<Span>) -> Self {
        v.into_iter().collect()
    }
}

struct IdxStore {
    gen: u64,
    archive: Arc<archive::Archive>,
    hot_read: Option<Arc<journal::Hot>>,
    disk: Option<Arc<DiskIdx>>,
    tail: TailSpans,
    // Readers following commits repeatedly ask for the same few lines. Keep a
    // contiguous suffix by global line number, independent of hot-log rotation.
    recent: std::collections::VecDeque<Arc<str>>,
}
const RECENT_LINES: usize = 64;
const RECENT_LINE_BYTES: usize = 16 * 1024;
impl IdxStore {
    fn archived_lines(&self) -> usize { self.archive.archived_lines() }
    fn hot_len(&self) -> usize { self.disk.as_ref().map_or(0, |d| d.lines) + self.tail.len() }
    fn len(&self) -> usize { self.archived_lines() + self.hot_len() }
    fn hot_get(&self, i: usize) -> Option<(u64, u32)> {
        let dlines = self.disk.as_ref().map_or(0, |d| d.lines);
        if i < dlines { self.disk.as_ref()?.get(i).ok() } else { self.tail.get(i - dlines).map(Span::pair) }
    }
    fn hot_range(&self, a: usize, b: usize) -> Option<Vec<(u64, u32)>> {
        let total = self.hot_len();
        let b = b.min(total);
        if a >= b { return Some(vec![]) }
        let mut out = Vec::with_capacity(b - a);
        let dlines = self.disk.as_ref().map_or(0, |d| d.lines);
        if a < dlines {
            self.disk.as_ref()?.get_range(a, b.min(dlines), &mut out).ok()?;
        }
        if b > dlines {
            self.tail.push_range(a.saturating_sub(dlines), b - dlines, &mut out);
        }
        Some(out)
    }
}

struct Inner {
    id: u64,
    path: PathBuf,
    w: std::sync::Mutex<W>,
    compact_lock: std::sync::Mutex<()>,
    idx: std::sync::RwLock<IdxStore>,
    len: std::sync::atomic::AtomicUsize,
    held: std::sync::RwLock<std::collections::HashSet<usize>>,
    /// Opened by `open_read_only`: nothing here writes, and this says whether what was read still stands.
    only: Option<Seen>,
    flush: journal::Flush,
    bell: Arc<Bell>,
    /// That there is no journal was said.
    said: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    faults: Arc<Faults>,
    opened: std::time::Instant,
    rows: std::sync::Mutex<RowCache>,
    att: std::sync::Mutex<AttachCache>,
    #[cfg(test)]
    get_many_calls: std::sync::atomic::AtomicUsize,
    /// lines `range` was asked for (clamped)
    #[cfg(test)]
    range_lines: std::sync::atomic::AtomicUsize,
}

impl Inner {
    /// The log on the disk through its last acknowledged line.
    fn flush_log(&self, w: &mut W) -> std::io::Result<()> {
        // closed only inside a cutover, which synced the log it swapped in
        let Some(file) = &w.file else { return Ok(()) };
        let r = self.flush.to(file, self.flush.gen(), w.size, false, #[cfg(test)] &self.faults);
        if r.is_err() { self.owe(w); }
        r
    }
    /// After a sync of the log that failed: the kernel may have dropped what it could not write. Those lines are read from memory from here on and written again before anything else is (`pay`).
    fn owe(&self, w: &mut W) {
        if !self.flush.lost() || !matches!(w.journal, Jrn::Live(_) | Jrn::Retire(_)) { return }
        let (Jrn::Live(j) | Jrn::Retire(j)) = std::mem::replace(&mut w.journal, Jrn::Off) else { return };
        let blocks = j.blocks();
        match j.owe(self.flush.synced().min(w.size), w.size) {
            Ok(d) => {
                self.show(d.over());
                w.journal = Jrn::Owes(d); w.debts += 1;
                w.want = Some((blocks, journal::WARM)); // a new one once this is over
            }
            Err((j, e)) => { eprintln!("store: the log could not be synced, nor its journal read, and no commit is taken until both can be: {e}"); w.journal = Jrn::Retire(j); }
        }
    }
    /// What the disk owes: on it, and the journal gone. Until that succeeds nothing is written to the log.
    fn pay(&self, w: &mut W) -> Result<()> {
        self.owe(w);
        if !matches!(w.journal, Jrn::Owes(_)) { return Ok(()) }
        if w.rollback { w.cut_back()?; w.rollback = false; }
        if let Jrn::Owes(d) = &w.journal { d.pay(&self.path)?; }
        w.journal = Jrn::Off; self.flush.moved(w.size); self.show(None);
        Ok(())
    }
    /// What readers see over the log's file from now on.
    fn show(&self, over: Option<Arc<journal::Over>>) {
        let mut idx = prof_lock!("store.idx.write", self.idx.write().unwrap_or_else(|e| e.into_inner()));
        if let Some(h) = &mut idx.hot_read { *h = Arc::new(h.with(over)); }
    }
    /// The blocks are written beside the commits; only the change over holds them up.
    fn start_journal(&self) {
        let (blocks, log, size, cuts) = {
            let w = self.w.lock().unwrap_or_else(|e| e.into_inner());
            let (Some((blocks, 0)), Jrn::Off, Some(Ok(log))) = (w.want, &w.journal, w.file.as_ref().map(File::try_clone)) else { return };
            (blocks, log, w.size, w.cuts)
        };
        let made = journal::reserve(&log, size, journal::reach(blocks)).and_then(|_| journal::Journal::create(&self.path, blocks));
        let mut w = self.w.lock().unwrap_or_else(|e| e.into_inner());
        let wanted = w.want.take().is_some();
        let r = made.and_then(|j| {
            #[cfg(test)]
            let j = { let mut j = j; j.fail = self.faults.clone(); j };
            // It starts from a log that is on the disk whole, its name included.
            let ready = match &w.file { Some(f) if wanted && w.resume.is_none() && !w.rollback => f.sync_all().and_then(|_| journal::sync_home(&self.path)), _ => Err(std::io::Error::other("the log is closed or cannot be written")) };
            if let Err(e) = ready { j.remove(&self.path)?; return Err(e) }
            self.flush.moved(w.size); w.journal = Jrn::Live(j);
            if w.cuts == cuts { w.reserved = size + journal::reach(blocks); }
            Ok(())
        });
        if let (Err(e), true) = (r, wanted) {
            if !self.said.swap(true, std::sync::atomic::Ordering::Relaxed) { eprintln!("store: no journal beside the log ({e}): each commit syncs the log itself"); }
            w.want = Some((blocks, journal::WARM)); // and asked again later: a disk does not stay full
        }
    }
    /// From the thread behind the commits: they wait only while the handle is taken, not for the sync.
    fn flush_behind(&self) -> Result<()> {
        { let mut w = prof_lock!("store.write", self.w.lock().unwrap_or_else(|e| e.into_inner())); self.pay(&mut w)?; }
        self.start_journal();
        let (file, gen, size, more, cuts) = {
            let w = prof_lock!("store.write", self.w.lock().unwrap_or_else(|e| e.into_inner()));
            let (Jrn::Live(j), Some(file)) = (&w.journal, &w.file) else { return Ok(()) };
            let reach = journal::reach(j.blocks());
            (file.try_clone()?, self.flush.gen(), w.size, (w.reserved < w.size + reach / 2).then_some(reach), w.cuts)
        };
        // Without room for them past its end, commits sync the log itself (`make_durable`).
        let more = more.filter(|n| match journal::reserve(&file, size, *n) {
            Ok(()) => true,
            Err(e) => { if !self.said.swap(true, std::sync::atomic::Ordering::Relaxed) { eprintln!("store: no room kept for the log ({e}): each commit syncs the log itself until there is"); } false }
        });
        let r = self.flush.to(&file, gen, size, more.is_some(), #[cfg(test)] &self.faults);
        let mut w = prof_lock!("store.write", self.w.lock().unwrap_or_else(|e| e.into_inner()));
        if r.is_err() { self.owe(&mut w); }
        r?;
        if let (Some(n), true) = (more, w.cuts == cuts) { w.reserved = size + n; }
        Ok(())
    }
    /// No journal from here on: the log synced whole, then the file gone. Until that succeeds it stays, and nothing is written to the log.
    fn retire(&self, w: &mut W) -> Result<()> {
        if matches!(w.journal, Jrn::Off) { return Ok(()) }
        if matches!(w.journal, Jrn::Owes(_)) { return self.pay(w) }
        self.flush_log(w)?;
        if let Jrn::Live(j) | Jrn::Retire(j) = std::mem::replace(&mut w.journal, Jrn::Off) {
            if let Err(e) = j.remove(&self.path) { w.journal = Jrn::Retire(j); return Err(e.into()) }
        }
        Ok(())
    }
    /// Before the log's offsets change: nothing in the journal may speak of the old ones.
    fn empty_journal(&self, w: &mut W) -> Result<()> {
        if let Jrn::Live(_) = &w.journal {
            self.flush_log(w)?;
            if let Jrn::Live(j) = &mut w.journal { if j.reset().is_ok() { return Ok(()) } }
        }
        self.retire(w)
    }
    /// `buf`, just written to the end of the log, durable.
    fn make_durable(&self, w: &mut W, buf: &[u8]) -> std::io::Result<()> {
        let W { journal, file, size, want, reserved, .. } = w;
        let file = file.as_ref().ok_or_else(|| std::io::Error::other("store write handle closed"))?;
        let Jrn::Live(j) = journal else {
            file.sync_data()?;
            if let Some((_, left @ 1..)) = want { *left -= 1; if *left == 0 { self.bell.ring(true); } }
            return Ok(());
        };
        let end = *size + buf.len() as u64;
        // The journal alone may have it only when the log has the blocks for it: then it can be put back whatever else fills the disk.
        let put = if end <= *reserved && !self.flush.lost() { j.put(file, *size, buf, self.flush.synced()) } else { self.bell.ring(false); Ok(false) };
        let broken = match put {
            Ok(true) => { self.bell.ring(j.half_full()); return Ok(()) }
            Ok(false) => None, // no room, or too big for it
            Err(e) => Some(e),
        };
        self.flush.to(file, self.flush.gen(), end, false, #[cfg(test)] &self.faults)?;
        if let Some(e) = broken {
            eprintln!("store: the log's journal failed ({e}): from now on each commit syncs the log itself");
            if let Jrn::Live(j) = std::mem::replace(journal, Jrn::Off) { *journal = Jrn::Retire(j); }
        }
        Ok(())
    }
    /// The blocks past the log's end given back.
    fn unreserve(&self, w: &mut W) {
        let Some(f) = &w.file else { return };
        if w.reserved > 0 && !w.rollback && f.metadata().is_ok_and(|m| m.len() == w.size) { let _ = truncate_append(f, w.size); w.reserved = 0; w.cuts += 1; }
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.bell.stop();
        let Ok(mut w) = self.w.lock().map(|mut w| std::mem::replace(&mut *w, W::new(None, 0))) else { return };
        if self.retire(&mut w).is_ok() { self.unreserve(&mut w); }
    }
}

/// Two-generation bounded cache of parsed `model::Row`s keyed by `(1-based seq, cut)`.
/// Log lines are immutable once written (except quarantine, which evicts the key).
type RowCache = crate::retained::Cache<(u32, bool), Arc<crate::model::Row>, 512, ROW_BYTES>;
const ROW_BYTES: usize = 768 << 10;
fn row_cost(r: &crate::model::Row) -> usize {
    std::mem::size_of_val(r) + 64 + r.id.capacity() + r.thread.capacity() + r.src.capacity()
        + r.role.capacity() + r.akind.capacity() + r.text.capacity()
}

/// Attachment lookups are also reloadable, including cached negative lookups.
type AttachCache = crate::retained::Cache<usize, Option<serde_json::Value>, 512, { 256 << 10 }>;
/// What a quarantined line reads as: an event no fold knows, so every fold passes over it. The log itself is never changed: the line keeps its place and its bytes.
pub const QUARANTINED: &str = "{\"$\":\"Quarantined\"}";
/// Tells the person a line was quarantined (set by guard.rs in the hub).
pub static ON_QUARANTINE: std::sync::OnceLock<fn(usize)> = std::sync::OnceLock::new();
/// Lines read and folded so far: while it moves, a long start is working, not hung (the guard reads the age of `guard/phase`, which guard.rs keeps fresh from this).
/// Folds done for one part of the start beside the others (`fold_for`) count in `ASIDE`, under its name.
pub static PROGRESS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ASIDE: std::sync::Mutex<Vec<(String, &'static std::sync::atomic::AtomicU64)>> = std::sync::Mutex::new(Vec::new());
thread_local! { static COUNT: std::cell::Cell<&'static std::sync::atomic::AtomicU64> = const { std::cell::Cell::new(&PROGRESS) }; }
/// Run `f`: what it folds on this thread is `part`'s progress and holds up no other part's end (guard.rs `step`).
pub fn fold_for<T>(part: &str, f: impl FnOnce() -> T) -> T {
    struct Back(&'static std::sync::atomic::AtomicU64);
    impl Drop for Back { fn drop(&mut self) { COUNT.set(self.0) } }
    let n = { let mut a = ASIDE.lock().unwrap_or_else(|e| e.into_inner()); match a.iter().find(|(p, _)| p == part) { Some(x) => x.1, None => { let n: &'static _ = Box::leak(Box::new(std::sync::atomic::AtomicU64::new(0))); a.push((part.to_string(), n)); n } } };
    let _back = Back(COUNT.replace(n));
    f()
}
/// Lines folded so far: all of them, or those `part` can be waiting for (its own, and every fold nobody has a name for).
pub fn progress(part: Option<&str>) -> u64 {
    let get = |n: &std::sync::atomic::AtomicU64| n.load(std::sync::atomic::Ordering::Relaxed);
    get(&PROGRESS) + ASIDE.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(p, _)| part.is_none_or(|x| x == p)).map(|(_, n)| get(n)).sum::<u64>()
}
/// (`BACKPLANE_FAULT=panic-line:<text>`, for test/guard/faults.sh: a fold panics on a line holding the text.)
fn fault_line() -> Option<&'static str> { static F: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new(); F.get_or_init(|| std::env::var("BACKPLANE_FAULT").ok().and_then(|v| v.strip_prefix("panic-line:").map(str::to_string))).as_deref() }
#[derive(Debug)]
pub struct ArchiveAccess;
impl std::fmt::Display for ArchiveAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("opening history archive") }
}

// After the hot swap the old offsets can never be used with a newly opened file.
enum Resume { Manifest, Marker, Handles }
struct W { resume: Option<Resume>, file: Option<File>, size: u64, torn: bool, rollback: bool, hot_bad: usize, journal: Jrn, want: Option<(u64, u64)>, reserved: u64, cuts: u64, debts: u64 }
/// `W::want`: the size of the journal to make and the commits still to come before that; none when there will be none.
/// `W::reserved`: through here the log has its blocks on the disk, whatever its length. `cuts`: how often they were given back (a cut, another file). `debts`: how often a sync of the log failed.
/// `Retire`: its file may hold a record that was not acknowledged, so it must be gone before the next write to the log.
/// `Owes`: the log lacks lines only this has, and the disk does not take them yet. They are read from memory, no commit is taken, and it is tried again by the thread behind, and before a commit.
enum Jrn { Off, Live(journal::Journal), Retire(journal::Journal), Owes(journal::Debt) }

/// Wakes the thread that syncs the log behind the journal.
#[derive(Default)]
struct Bell { m: std::sync::Mutex<Rung>, cv: std::sync::Condvar }
#[derive(Default)]
struct Rung { work: bool, now: bool, stop: bool }
impl Bell {
    fn ring(&self, now: bool) {
        let mut r = self.m.lock().unwrap_or_else(|e| e.into_inner());
        if !r.work || now && !r.now { r.work = true; r.now |= now; self.cv.notify_all(); }
    }
    fn stop(&self) { self.m.lock().unwrap_or_else(|e| e.into_inner()).stop = true; self.cv.notify_all(); }
    /// A commit waits for its sync of the log `FLUSH_AFTER` at most, less when the journal fills. False: the store is gone.
    fn wait(&self) -> bool {
        let r = self.m.lock().unwrap_or_else(|e| e.into_inner());
        let r = self.cv.wait_while(r, |r| !r.work && !r.stop).unwrap_or_else(|e| e.into_inner());
        let (mut r, _) = self.cv.wait_timeout_while(r, journal::FLUSH_AFTER, |r| !r.now && !r.stop).unwrap_or_else(|e| e.into_inner());
        (r.work, r.now) = (false, false);
        !r.stop
    }
}

/// Disk errors on demand: each bit fails that step until it is cleared.
#[cfg(test)]
#[derive(Default)]
struct Faults(std::sync::atomic::AtomicU8);
#[cfg(test)]
impl Faults {
    const JOURNAL: u8 = 1;
    const LOG: u8 = 2;
    const REMOVE: u8 = 4;
    fn set(&self, bits: u8) { self.0.store(bits, std::sync::atomic::Ordering::SeqCst) }
    fn hit(&self, bit: u8) -> std::io::Result<()> { if self.0.load(std::sync::atomic::Ordering::SeqCst) & bit != 0 { Err(std::io::Error::other("injected disk error")) } else { Ok(()) } }
}
impl W {
    fn new(file: Option<File>, size: u64) -> W { W { resume: None, file, size, torn: false, rollback: false, hot_bad: 0, journal: Jrn::Off, want: None, reserved: 0, cuts: 0, debts: 0 } }
    // size includes a possible torn tail found at startup, but never bytes of
    // a failed live append. Only the latter must be removed before writing.
    fn cut_back(&mut self) -> std::io::Result<()> {
        // (ext4 gives the blocks past the end back too, even when the length stays)
        self.reserved = 0; self.cuts += 1;
        let file = self.file.as_ref().ok_or_else(|| std::io::Error::other("store write handle closed"))?;
        truncate_append(file, self.size)
    }
}

fn truncate_append(file: &File, size: u64) -> std::io::Result<()> {
    #[cfg(windows)]
    let file = {
        // An append handle lacks FILE_WRITE_DATA. Reopen the same file,
        // even if its name has since been given to another file.
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows_sys::Win32::{Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE}, Storage::FileSystem::*};
        // SAFETY: the original file stays open, the new handle is owned by File.
        let h = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, 0) };
        if h == INVALID_HANDLE_VALUE { return Err(std::io::Error::last_os_error()) }
        unsafe { File::from_raw_handle(h) }
    };
    file.set_len(size)
}

/// Small one-record journals. The caller serializes writers to its journal.
/// Even if rollback failed last time, a fragment cannot swallow the next record.
pub(crate) fn append_record(p: &Path, record: &impl serde::Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    line.push(b'\n');
    let mut f = OpenOptions::new().mode(0o600).create(true).read(true).append(true).open(p)?;
    let size = f.metadata()?.len();
    if size > 0 {
        let mut last = [0];
        f.read_exact_at(&mut last, size - 1)?;
        if last != [b'\n'] { line.insert(0, b'\n'); }
    }
    if let Err(e) = f.write_all(&line) {
        let _ = truncate_append(&f, size);
        return Err(e)
    }
    f.sync_data()
}

/// What a read-only store saw at the end of the hot log when it was opened.
struct Seen { hot: Arc<journal::Hot>, from: u64, len: usize, sum: u64, held: usize }
const SEEN_TAIL: u64 = 1 << 20;
impl Seen {
    fn sum(hot: &journal::Hot, from: u64, len: usize) -> std::io::Result<u64> { let mut b = vec![0u8; len]; hot.read_exact_at(&mut b, from)?; Ok(crate::ckpt::fnv(&b)) }
}

impl Store {
    /// The log as it is now, for a program beside the hub that owns it (prefold.rs). Every file is opened for reading only: no archive recovery, no clean-up, no rebuilt `.idx`,
    /// no quarantine note, no log made where there is none, no lock. `index` is the folder whose `index.bin` may be used.
    /// The open files stay what they were when the hub appends, archives or rewrites its log, so this store never moves: it ends at the last whole line of now.
    /// A log in the middle of an archive cutover is waited for, `wait` long.
    pub fn open_read_only(path: &Path, index: &Path, wait: std::time::Duration) -> Result<Store> {
        let until = std::time::Instant::now() + wait;
        loop {
            let why = match Self::open_once(path, index) { Ok(Some(s)) => return Ok(s), Ok(None) => anyhow::anyhow!("the log is being archived"), Err(e) => e };
            if std::time::Instant::now() >= until { return Err(why) }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    /// None: the archive and the hot log did not belong together.
    fn open_once(path: &Path, index: &Path) -> Result<Option<Store>> {
        let (archive, manifest) = archive::Archive::open_read_only(path)?; // before the hot log: see `Archive::settled`
        let hot = File::open(path).with_context(|| format!("open {}", path.display()))?;
        let over = journal::over(path, &hot)?;
        let hot = Arc::new(journal::Hot::new(hot, over));
        let (disk, start, bad) = match Self::load_index_from(&hot, &index.join("index.bin"), archive.archived_lines()) { Some((d, sc, b)) => (Some(Arc::new(d)), sc, b), None => (None, 0, 0) };
        let scan = scan(path, &hot, start, bad, false)?;
        if !archive::Archive::settled(path, manifest.as_deref(), hot.file())? { return Ok(None) }
        let _ = hot.file().sync_data(); // what was read here is on the disk before a checkpoint of it can be (changes no byte; not every system allows it on a file opened for reading)
        let end = scan.size - scan.torn as u64;
        let len = end.min(SEEN_TAIL) as usize;
        let held = held_lines(path);
        let seen = Seen { from: end - len as u64, len, sum: Seen::sum(&hot, end - len as u64, len)?, held: held.len(), hot: hot.clone() };
        let bad = archive.archived_bad() + scan.bad;
        let idx = IdxStore { gen: 0, archive: Arc::new(archive), hot_read: Some(hot), disk, tail: TailSpans::from(scan.tail), recent: Default::default() };
        Ok(Some(Self::of(path, W { torn: scan.torn > 0, hot_bad: scan.bad, ..W::new(None, scan.size) }, idx, held, scan.torn, bad, Some(seen))))
    }
    /// A read-only store ends here from now on, never past the line it was opened at.
    pub fn end_at(&self, lines: usize) { if self.inner.only.is_some() { let n = self.inner.idx.read().unwrap().len(); self.inner.len.store(lines.min(n), std::sync::atomic::Ordering::Release) } }
    /// Whether what a read-only store read is still what the log says, and no line of it broke a fold: a write that failed part way is cut out of the log again
    /// (`append_many`), and a line may have been quarantined since.
    pub fn stands(&self) -> bool {
        let Some(s) = &self.inner.only else { return true };
        self.quarantine_count() == s.held && held_lines(&self.inner.path).len() == s.held && Seen::sum(&s.hot, s.from, s.len).ok() == Some(s.sum)
    }
    pub fn open(path: &Path) -> Result<Store> { Self::open_as(path, |_| None) }
    /// As `open`, with a journal when asked for (`journal::wanted`): for the log every commit waits for. Call `settle` at a clean stop.
    pub fn open_journaled(path: &Path) -> Result<Store> { Self::open_as(path, |f| journal::wanted(path, f)) }
    fn open_as(path: &Path, wanted: impl FnOnce(&File) -> Option<(u64, u64)>) -> Result<Store> {
        // First of all: the archive's recovery goes by the log's length.
        let (free, debt) = match journal::recover(path).context(journal::JournalAccess)? { journal::Recovered::Free => (true, None), journal::Recovered::Busy => (false, None), journal::Recovered::Owes(d) => (true, Some(d)) };
        let over = debt.as_ref().and_then(|d| d.over());
        // Recover any interrupted compaction and open committed zstd archive segments first.
        let archive = Arc::new(archive::Archive::recover_and_open(path).context(ArchiveAccess)?);
        let arch_lines = archive.archived_lines();
        let arch_bad = archive.archived_bad();
        // the saved index (ckpt/index.bin) covers the first part of the active hot log; only the bytes past it are scanned
        let index = File::open(path).ok().and_then(|f| Self::load_index_from(&journal::Hot::new(f, over.clone()), &Self::index_path(path), arch_lines));
        let (disk, mut size, mut hot_bad) = match index {
            Some((d, sc, b)) => { crate::ckpt::saved("index", arch_lines + d.lines); (Some(Arc::new(d)), sc, b) }
            None => (None, 0u64, 0usize),
        };
        let mut tail: Vec<Span> = Vec::new();
        let mut torn_bytes = 0usize;
        if path.exists() {
            let f = File::open(path).with_context(|| format!("open {}", path.display()))?;
            let s = scan(path, &journal::Hot::new(f, over.clone()), size, hot_bad, true)?;
            (tail, size, torn_bytes, hot_bad) = (s.tail, s.size, s.torn, s.bad);
        }
        let file = match OpenOptions::new().mode(0o600).create(true).read(true).append(true).open(path) {
            Ok(f) => Some(f),
            Err(_) if debt.is_some() => None, // opened when the disk takes writes again (`finish_cutover`)
            Err(e) => return Err(e).with_context(|| format!("append {}", path.display())),
        };
        let hot_read = Arc::new(journal::Hot::new(File::open(path)?, over));
        let held = held_lines(path);
        if !held.is_empty() { eprintln!("store: {} log line(s) are quarantined (see quarantine/ in the home)", held.len()); }
        let bad = arch_bad + hot_bad;
        let idx_store = IdxStore { gen: 0, archive, hot_read: Some(hot_read), disk, tail: TailSpans::from(tail), recent: Default::default() };
        let want = match &file { Some(f) if free => wanted(f), _ => None };
        let owes = debt.is_some();
        let w = W { resume: file.is_none().then_some(Resume::Handles), torn: torn_bytes > 0, hot_bad, journal: debt.map_or(Jrn::Off, Jrn::Owes), want, ..W::new(file, size) };
        let s = Self::of(path, w, idx_store, held, torn_bytes, bad, None);
        if want.is_some() || owes {
            if owes { s.inner.bell.ring(false); } else if want.is_some_and(|w| w.1 == 0) { s.inner.start_journal(); }
            let (weak, bell) = (Arc::downgrade(&s.inner), s.inner.bell.clone());
            let spawned = std::thread::Builder::new().name("log-flush".into()).spawn(move || {
                let mut said = false;
                while bell.wait() {
                    let Some(inner) = weak.upgrade() else { return };
                    let r = inner.flush_behind();
                    if let Err(e) = &r { if !said { eprintln!("store: the log could not be synced behind its journal, tried again every second: {e:#}"); } bell.ring(false); }
                    said = r.is_err();
                }
            });
            if let Err(e) = spawned { eprintln!("store: no thread to sync the log behind its journal: {e}"); let _ = s.settle(); }
        }
        Ok(s)
    }
    fn of(path: &Path, w: W, idx_store: IdxStore, held: std::collections::HashSet<usize>, torn_bytes: usize, bad: usize, only: Option<Seen>) -> Store {
        let init_len = idx_store.len();
        #[cfg(test)]
        let faults: Arc<Faults> = Default::default();
        static NEXT_STORE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Store {
            inner: Arc::new(Inner {
                id: NEXT_STORE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                path: path.to_path_buf(),
                flush: journal::Flush::new(w.size),
                bell: Default::default(),
                said: Default::default(),
                #[cfg(test)]
                faults,
                w: std::sync::Mutex::new(w),
                compact_lock: std::sync::Mutex::new(()),
                idx: std::sync::RwLock::new(idx_store),
                len: std::sync::atomic::AtomicUsize::new(init_len),
                held: std::sync::RwLock::new(held),
                only,
                opened: std::time::Instant::now(),
                rows: Default::default(),
                att: Default::default(),
                #[cfg(test)]
                get_many_calls: std::sync::atomic::AtomicUsize::new(0),
                #[cfg(test)]
                range_lines: std::sync::atomic::AtomicUsize::new(0),
            }),
            torn_bytes,
            bad,
        }
    }
    /// Run a fold over line `at` (0-based). A line that panics its fold is quarantined and the fold goes on: one bad record must not stop every start from here on, and this holds for
    /// every fold of the log, whichever thread it is on.
    pub fn fold(&self, at: usize, line: &str, f: impl FnOnce(&str)) {
        COUNT.get().fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { if fault_line().map_or(false, |t| line.contains(t)) { panic!("BACKPLANE_FAULT: a fold panicked on line {}", at + 1) } f(line) }));
        if r.is_err() { self.quarantine(at, line); }
    }
    /// From now on this line reads as `QUARANTINED`, here and in every later start. A copy of it goes to `quarantine/lines.jsonl`; the log keeps the original.
    pub fn quarantine(&self, at: usize, line: &str) {
        if !self.inner.held.write().unwrap_or_else(|e| e.into_inner()).insert(at) { return }
        if let Ok(mut rc) = self.inner.rows.lock() { for cut in [false, true] { rc.evict(&((at + 1) as u32, cut)); } }
        if let Ok(mut ac) = self.inner.att.lock() { ac.evict(&at); }
        if self.inner.only.is_some() { eprintln!("store: line {} of the log broke a fold", at + 1); return } // the hub that owns the log finds it and writes it down
        eprintln!("store: line {} of the log broke a fold: quarantined, the fold goes on", at + 1);
        let Some(q) = quarantine_dir(&self.inner.path) else { return };
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&q);
        if let Ok(mut f) = OpenOptions::new().mode(0o600).create(true).append(true).open(q.join("lines.jsonl")) { let _ = writeln!(f, "{}", serde_json::json!({"line": at + 1, "text": line})); }
        if let Some(f) = ON_QUARANTINE.get() { f(at + 1) }
    }
    /// The model may have quarantined a record after reading this batch.
    pub fn mask_quarantined(&self, start: usize, lines: &mut [String]) {
        let held = self.inner.held.read().unwrap_or_else(|e| e.into_inner());
        if !held.is_empty() {
            for (i, line) in lines.iter_mut().enumerate() {
                if held.contains(&(start + i)) { *line = QUARANTINED.to_owned(); }
            }
        }
    }
    /// Held lines only accumulate within a store instance. Caches of immutable
    /// line projections use this generation to invalidate on quarantine.
    pub(crate) fn quarantine_count(&self) -> usize {
        self.inner.held.read().unwrap_or_else(|e| e.into_inner()).len()
    }
    fn is_held(&self, i: usize) -> bool { let h = self.inner.held.read().unwrap_or_else(|e| e.into_inner()); !h.is_empty() && h.contains(&i) }

    fn index_path(log: &Path) -> PathBuf { crate::ckpt::dir(log).join("index.bin") }
    /// The saved index, when it is the index of this active log's first bytes and matches the current archive generation:
    /// its head and the bytes it ended on hash as they did, and the log is not shorter.
    /// File: one JSON header line, then the offsets (u64 LE) and the lengths (u32 LE) of every hot line.
    /// Streamed and kept on disk via `pread` so millions of entries occupy ~0 MB of heap RAM.
    #[cfg(test)]
    fn load_index(log: &Path, expected_archived_lines: usize) -> Option<(DiskIdx, u64, usize)> { Self::load_index_from(&journal::Hot::new(File::open(log).ok()?, None), &Self::index_path(log), expected_archived_lines) }
    fn load_index_from(f: &journal::Hot, index: &Path, expected_archived_lines: usize) -> Option<(DiskIdx, u64, usize)> {
        let idx_file = File::open(index).ok()?;
        let flen = idx_file.metadata().ok()?.len();
        let head_n = flen.min(4096) as usize;
        let mut hbuf = vec![0u8; head_n];
        idx_file.read_exact_at(&mut hbuf, 0).ok()?;
        let nl = hbuf.iter().position(|b| *b == b'\n')?;
        let h: serde_json::Value = serde_json::from_slice(&hbuf[..nl]).ok()?;
        let (lines, scanned, bad) = (h["lines"].as_u64()? as usize, h["scanned"].as_u64()?, h["bad"].as_u64()? as usize);
        if h["v"].as_u64()? != crate::ckpt::VERSION { return None }
        if h["archived_lines"].as_u64().unwrap_or(0) as usize != expected_archived_lines { return None }
        let offs_off = (nl + 1) as u64;
        let body_len = (lines as u64).checked_mul(12)?;
        if flen != offs_off.checked_add(body_len)? { return None }
        let lens_off = offs_off + (lines as u64) * 8;
        // Streaming FNV-1a verification without loading the entire file into RAM.
        if let Some(sum) = h["sum"].as_u64() {
            let mut hash = 0xcbf29ce484222325u64;
            let mut pos = offs_off;
            let end = offs_off + body_len;
            let mut chunk = vec![0u8; 256 * 1024];
            while pos < end {
                let want = ((end - pos) as usize).min(chunk.len());
                idx_file.read_exact_at(&mut chunk[..want], pos).ok()?;
                for &b in &chunk[..want] { hash ^= b as u64; hash = hash.wrapping_mul(0x100000001b3); }
                pos += want as u64;
            }
            if hash != sum { return None }
        }
        if f.size().ok()? < scanned { return None }
        let take = |at: u64, n: usize| -> Option<Vec<u8>> { let mut b = vec![0u8; n]; f.read_exact_at(&mut b, at).ok()?; Some(b) };
        let k = scanned.min(4096) as usize;
        if crate::ckpt::fnv(&take(0, k)?) != h["head"].as_u64()? || crate::ckpt::fnv(&take(scanned - k as u64, k)?) != h["tail"].as_u64()? { return None }
        // Streaming monotonic bounds check in 32k-line chunks.
        let mut end = 0u64;
        let mut ob = vec![0u8; 32768 * 8];
        let mut lb = vec![0u8; 32768 * 4];
        let mut i = 0usize;
        while i < lines {
            let n = (lines - i).min(32768);
            idx_file.read_exact_at(&mut ob[..n * 8], offs_off + (i as u64) * 8).ok()?;
            idx_file.read_exact_at(&mut lb[..n * 4], lens_off + (i as u64) * 4).ok()?;
            for j in 0..n {
                let o = crate::ckpt::le64(&ob, j * 8);
                let l = crate::ckpt::le32(&lb, j * 4);
                if o < end || o.checked_add(l as u64 + 1).map_or(true, |e| e > scanned) { return None }
                end = o + l as u64 + 1;
            }
            i += n;
        }
        Some((DiskIdx { file: idx_file, lines, offs_off, lens_off }, scanned, bad))
    }
    /// Save the index of the active hot log as it is now (nothing when a torn tail waits for the next write).
    /// Appends wait only while the snapshot metadata is captured. Returns total global lines covered (archived + hot).
    pub fn save_index(&self) -> Result<usize> {
        prof!("store.save_index");
        if self.inner.only.is_some() { return Ok(0) }
        let (snap_gen, arch_lines, disk_lines, tail_snap, size, hot_bad, hot_read, old_offs_off, old_lens_off) = {
            let w = self.inner.w.lock().unwrap();
            if w.torn || w.rollback || w.resume.is_some() { return Ok(0) }
            let idx = prof_lock!("store.idx.read", self.inner.idx.read().unwrap());
            let Some(hr) = idx.hot_read.clone() else { return Ok(0) };
            let (dl, oo, lo) = idx.disk.as_ref().map_or((0, 0, 0), |d| (d.lines, d.offs_off, d.lens_off));
            (idx.gen, idx.archived_lines(), dl, idx.tail.clone(), w.size, w.hot_bad, hr, oo, lo)
        };
        let total = disk_lines + tail_snap.len();
        let k = size.min(4096) as usize;
        let take = |at: u64| -> Result<Vec<u8>> { let mut b = vec![0u8; k]; hot_read.read_exact_at(&mut b, at)?; Ok(b) };
        let (head, tail_fp) = (crate::ckpt::fnv(&take(0)?), crate::ckpt::fnv(&take(size - k as u64)?));

        // Compute streaming FNV over [disk_offs, tail_offs, disk_lens, tail_lens] and stream directly to temp file.
        let mut sum = 0xcbf29ce484222325u64;
        let mut fnv_feed = |bytes: &[u8]| {
            for &b in bytes { sum ^= b as u64; sum = sum.wrapping_mul(0x100000001b3); }
        };
        let path = Self::index_path(&self.inner.path);
        if let Some(d) = path.parent() { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?; }
        let old_disk = if disk_lines > 0 { Some(File::open(&path)?) } else { None };
        let mut buf = vec![0u8; 256 * 1024];
        // Pass 1: checksum
        if let Some(ref f) = old_disk {
            let mut rem = (disk_lines as u64) * 8;
            let mut pos = old_offs_off;
            while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; fnv_feed(&buf[..n]); pos += n as u64; rem -= n as u64; }
        }
        for Span(o, _) in tail_snap.iter() { fnv_feed(&o.to_le_bytes()); }
        if let Some(ref f) = old_disk {
            let mut rem = (disk_lines as u64) * 4;
            let mut pos = old_lens_off;
            while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; fnv_feed(&buf[..n]); pos += n as u64; rem -= n as u64; }
        }
        for Span(_, l) in tail_snap.iter() { fnv_feed(&l.to_le_bytes()); }

        let header = format!(
            "{{\"v\":{},\"archived_lines\":{},\"lines\":{},\"scanned\":{},\"bad\":{},\"head\":{},\"tail\":{},\"sum\":{}}}\n",
            crate::ckpt::VERSION, arch_lines, total, size, hot_bad, head, tail_fp, sum
        );
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let write_res = (|| -> std::io::Result<()> {
            let mut out = std::io::BufWriter::with_capacity(256 * 1024, OpenOptions::new().write(true).truncate(true).create(true).mode(0o600).open(&tmp)?);
            out.write_all(header.as_bytes())?;
            if let Some(ref f) = old_disk {
                let mut rem = (disk_lines as u64) * 8;
                let mut pos = old_offs_off;
                while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; out.write_all(&buf[..n])?; pos += n as u64; rem -= n as u64; }
            }
            for Span(o, _) in tail_snap.iter() { out.write_all(&o.to_le_bytes())?; }
            if let Some(ref f) = old_disk {
                let mut rem = (disk_lines as u64) * 4;
                let mut pos = old_lens_off;
                while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; out.write_all(&buf[..n])?; pos += n as u64; rem -= n as u64; }
            }
            for Span(_, l) in tail_snap.iter() { out.write_all(&l.to_le_bytes())?; }
            out.flush()?;
            out.into_inner()?.sync_all()
        })();
        drop(old_disk);
        if let Err(e) = write_res { let _ = std::fs::remove_file(&tmp); return Err(e.into()) }

        // Atomically swap index.bin and switch IdxStore to the new disk prefix (preserving any lines appended concurrently).
        {
            let mut idx = prof_lock!("store.idx.write", self.inner.idx.write().unwrap());
            if idx.gen != snap_gen {
                // A compaction rotated events.jsonl while we were building index.bin: discard stale snapshot.
                let _ = std::fs::remove_file(&tmp);
                return Ok(0);
            }
            idx.disk = None; // close old handle before rename (Windows safety)
            if let Err(e) = crate::plat::fs::rename(&tmp, &path) {
                let _ = std::fs::remove_file(&tmp);
                if disk_lines > 0 {
                    if let Ok(old_f) = File::open(&path) {
                        idx.disk = Some(Arc::new(DiskIdx { file: old_f, lines: disk_lines, offs_off: old_offs_off, lens_off: old_lens_off }));
                    }
                }
                return Err(e.into());
            }
            let new_file = File::open(&path)?;
            let offs_off = header.len() as u64;
            let lens_off = offs_off + (total as u64) * 8;
            idx.disk = Some(Arc::new(DiskIdx { file: new_file, lines: total, offs_off, lens_off }));
            idx.tail.drain_prefix(tail_snap.len());
        }
        Ok(arch_lines + total)
    }
    pub fn len(&self) -> usize { self.inner.len.load(std::sync::atomic::Ordering::Acquire) }
    pub fn archived_lines(&self) -> usize { prof_lock!("store.idx.read", self.inner.idx.read().unwrap()).archived_lines() }
    pub fn archive_stats(&self) -> ArchiveStats {
        let hot_bytes = self.inner.w.lock().unwrap().size;
        let idx = prof_lock!("store.idx.read", self.inner.idx.read().unwrap());
        ArchiveStats {
            segments: idx.archive.segment_count(),
            archived_lines: idx.archive.archived_lines(),
            archived_bad: idx.archive.archived_bad(),
            archived_raw_bytes: idx.archive.archived_raw_bytes(),
            archived_zst_bytes: idx.archive.archived_zst_bytes(),
            hot_lines: idx.hot_len(),
            hot_bytes,
        }
    }
    pub fn path(&self) -> &Path { &self.inner.path }
    pub fn instance_id(&self) -> u64 { self.inner.id }
    pub fn get(&self, i: usize) -> Result<String> {
        prof!("store.get");
        if self.is_held(i) {
            if i >= self.len() { return Err(anyhow::anyhow!("no line {i}")) }
            return Ok(QUARANTINED.to_string());
        }
        enum Loc {
            Recent(Arc<str>),
            Archived(Arc<archive::Archive>),
            Hot(Arc<journal::Hot>, u64, u32),
            HotDisk(Arc<journal::Hot>, Arc<DiskIdx>, usize),
        }
        let loc = {
            let idx = prof_lock!("store.idx.read", self.inner.idx.read().unwrap());
            let total = idx.len();
            let recent_start = total - idx.recent.len();
            if i >= recent_start && i < total {
                Loc::Recent(Arc::clone(&idx.recent[i - recent_start]))
            } else {
                let arch_n = idx.archived_lines();
                if i < arch_n {
                    Loc::Archived(idx.archive.clone())
                } else {
                    let hot_i = i - arch_n;
                    let dlines = idx.disk.as_ref().map_or(0, |d| d.lines);
                    let read = idx.hot_read.clone().ok_or_else(|| anyhow::anyhow!("hot read handle closed"))?;
                    if hot_i < dlines {
                        let disk = idx.disk.clone().ok_or_else(|| anyhow::anyhow!("no line {i}"))?;
                        Loc::HotDisk(read, disk, hot_i)
                    } else {
                        let Span(off, len) = idx.tail.get(hot_i - dlines).ok_or_else(|| anyhow::anyhow!("no line {i}"))?;
                        Loc::Hot(read, off, len)
                    }
                }
            }
        };
        match loc {
            Loc::Recent(line) => Ok(clean(&line).into_owned()),
            Loc::Archived(arch) => arch.get(i),
            Loc::Hot(read, off, len) => {
                let mut b = vec![0u8; len as usize];
                read.read_exact_at(&mut b, off)?;
                Ok(clean(&String::from_utf8_lossy(&b)).into_owned())
            }
            Loc::HotDisk(read, disk, hot_i) => {
                let (off, len) = disk.get(hot_i)?;
                let mut b = vec![0u8; len as usize];
                read.read_exact_at(&mut b, off)?;
                Ok(clean(&String::from_utf8_lossy(&b)).into_owned())
            }
        }
    }
    #[cfg(test)]
    pub fn get_many_calls(&self) -> usize { self.inner.get_many_calls.load(std::sync::atomic::Ordering::Relaxed) }
    #[cfg(test)]
    pub fn range_lines(&self) -> usize { self.inner.range_lines.load(std::sync::atomic::Ordering::Relaxed) }
    #[cfg(test)]
    pub fn reset_get_many_calls(&self) {
        self.inner.get_many_calls.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    /// Read multiple arbitrary 0-based lines in input order, coalescing nearby byte spans into batched `pread`s
    /// and grouping archived lines by `(segment, frame)` so each zstd frame is decoded at most once.
    pub fn get_many(&self, lines: &[usize]) -> Result<Vec<String>> {
        prof!("store.get_many");
        #[cfg(test)]
        {
            self.inner.get_many_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if lines.is_empty() { return Ok(Vec::new()) }
        if lines.len() == 1 { return Ok(vec![self.get(lines[0])?]) }
        let mut out = vec![String::new(); lines.len()];
        let mut recent_hits: Vec<(usize, Arc<str>)> = Vec::new();
        let mut arch_reqs: Vec<(usize, usize)> = Vec::new();
        let mut disk_reqs: Vec<(usize, usize)> = Vec::new();
        let mut hot_spans: Vec<(usize, u64, u32)> = Vec::new();
        let (archive, hot_read, disk) = {
            let idx = prof_lock!("store.idx.read", self.inner.idx.read().unwrap());
            let held = self.inner.held.read().unwrap_or_else(|e| e.into_inner());
            let arch_n = idx.archived_lines();
            let total = idx.len();
            let recent_start = total - idx.recent.len();
            let dlines = idx.disk.as_ref().map_or(0, |d| d.lines);
            // Classify all requested lines strictly in-memory under `store.idx.read`, then drop
            // the lock BEFORE issuing any `DiskIdx` `pread`s so writers never stall behind scattered reads.
            for (pos, &i) in lines.iter().enumerate() {
                if i >= total { return Err(anyhow::anyhow!("no line {i}")) }
                if !held.is_empty() && held.contains(&i) {
                    out[pos] = QUARANTINED.to_string();
                } else if i >= recent_start {
                    recent_hits.push((pos, Arc::clone(&idx.recent[i - recent_start])));
                } else if i < arch_n {
                    arch_reqs.push((pos, i));
                } else {
                    let hot_i = i - arch_n;
                    if hot_i < dlines {
                        disk_reqs.push((hot_i, pos));
                    } else {
                        let Span(o, l) = idx.tail.get(hot_i - dlines)
                            .ok_or_else(|| anyhow::anyhow!("no line {i}"))?;
                        hot_spans.push((pos, o, l));
                    }
                }
            }
            let disk = if disk_reqs.is_empty() { None } else { idx.disk.clone() };
            (idx.archive.clone(), idx.hot_read.clone(), disk)
        };
        for (pos, line) in recent_hits {
            out[pos] = clean(&line).into_owned();
        }
        if !arch_reqs.is_empty() {
            archive.get_many(&arch_reqs, &mut out)?;
        }
        // Coalesce nearby `DiskIdx` reads off-lock: sort by `disk_idx`, merge clusters within
        // `MAX_IDX_GAP` (4 KiB offs / 2 KiB lens) up to `MAX_IDX_SPAN`, and issue one `offs` +
        // one `lens` `pread` per cluster while reusing buffers.
        if !disk_reqs.is_empty() {
            let disk = disk.ok_or_else(|| anyhow::anyhow!("disk index missing"))?;
            disk_reqs.sort_unstable_by_key(|&(di, _)| di);
            const MAX_IDX_GAP: usize = 512;
            const MAX_IDX_SPAN: usize = 8192;
            let mut ob: Vec<u8> = Vec::new();
            let mut lb: Vec<u8> = Vec::new();
            hot_spans.reserve(disk_reqs.len());
            let mut c_start = 0;
            while c_start < disk_reqs.len() {
                let first_di = disk_reqs[c_start].0;
                let mut last_di = first_di;
                let mut c_end = c_start + 1;
                while c_end < disk_reqs.len() {
                    let next_di = disk_reqs[c_end].0;
                    if next_di <= last_di.saturating_add(MAX_IDX_GAP)
                        && next_di.saturating_sub(first_di) < MAX_IDX_SPAN
                    {
                        last_di = next_di;
                        c_end += 1;
                    } else {
                        break;
                    }
                }
                let span = last_di - first_di + 1;
                ob.resize(span * 8, 0);
                lb.resize(span * 4, 0);
                disk.file.read_exact_at(&mut ob, disk.offs_off + (first_di as u64) * 8)?;
                disk.file.read_exact_at(&mut lb, disk.lens_off + (first_di as u64) * 4)?;
                for &(di, pos) in &disk_reqs[c_start..c_end] {
                    let k = di - first_di;
                    hot_spans.push((pos, crate::ckpt::le64(&ob, k * 8), crate::ckpt::le32(&lb, k * 4)));
                }
                c_start = c_end;
            }
        }
        if hot_spans.is_empty() { return Ok(out) }
        let hot_read = hot_read.ok_or_else(|| anyhow::anyhow!("hot read handle closed"))?;
        hot_spans.sort_unstable_by_key(|&(_, off, _)| off);
        const MAX_GAP: u64 = 64 * 1024;
        const MAX_CLUSTER: u64 = 2 * 1024 * 1024;
        let mut buf: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < hot_spans.len() {
            let start = hot_spans[i].1;
            let mut end = start + hot_spans[i].2 as u64;
            let mut j = i + 1;
            while j < hot_spans.len() {
                let next_off = hot_spans[j].1;
                let next_end = next_off + hot_spans[j].2 as u64;
                if next_off <= end + MAX_GAP && next_end.saturating_sub(start) <= MAX_CLUSTER {
                    if next_end > end { end = next_end; }
                    j += 1;
                } else {
                    break;
                }
            }
            let need = (end - start) as usize;
            buf.resize(need, 0);
            hot_read.read_exact_at(&mut buf, start)?;
            for &(pos, off, len) in &hot_spans[i..j] {
                let s = (off - start) as usize;
                out[pos] = clean(&String::from_utf8_lossy(&buf[s..s + len as usize])).into_owned();
            }
            i = j;
        }
        Ok(out)
    }
    pub(crate) fn cached_row(&self, seq: u32, cut: bool) -> Option<std::sync::Arc<crate::model::Row>> {
        self.inner.rows.lock().ok()?.get((seq, cut))
    }
    pub(crate) fn cached_rows_batch(&self, ents: &[crate::model::Ent], cut: bool) -> Vec<Option<std::sync::Arc<crate::model::Row>>> {
        let mut out = Vec::with_capacity(ents.len());
        let Ok(mut rc) = self.inner.rows.lock() else {
            out.resize(ents.len(), None);
            return out;
        };
        for e in ents {
            out.push(rc.get((e.seq, cut)));
        }
        out
    }
    pub(crate) fn cache_row(&self, seq: u32, cut: bool, row: &crate::model::Row) {
        let cost = row_cost(row);
        if cost > ROW_BYTES { return; }
        let row = Arc::new(row.clone());
        if let Ok(mut rc) = self.inner.rows.lock() { rc.put((seq, cut), row, cost); }
    }
    pub(crate) fn cache_rows_batch(&self, rows: &[(u32, std::sync::Arc<crate::model::Row>)], cut: bool) {
        if rows.is_empty() { return; }
        let Ok(mut rc) = self.inner.rows.lock() else { return; };
        for (seq, row) in rows {
            let cost = row_cost(row);
            if cost <= ROW_BYTES {
                rc.put((*seq, cut), Arc::clone(row), cost);
            }
        }
    }
    pub(crate) fn cached_attachments(&self, line: usize) -> Option<Option<serde_json::Value>> {
        self.inner.att.lock().ok()?.get(line)
    }
    pub(crate) fn cache_attachments(&self, line: usize, val: Option<serde_json::Value>) {
        let cost = 64 + val.as_ref().map_or(0, crate::json_budget::weight);
        if let Ok(mut ac) = self.inner.att.lock() { ac.put(line, val, cost); }
    }
    /// Lines a..b (clamped), read seamlessly across zstd archive segments and the active hot log.
    pub fn range(&self, a: usize, b: usize) -> Result<Vec<String>> {
        prof!("store.range");
        let (arch_part, hot_part, arch_n, hot_a) = {
            let idx = prof_lock!("store.idx.read", self.inner.idx.read().unwrap());
            let total = idx.len();
            let b = b.min(total);
            if a >= b { return Ok(vec![]) }
            #[cfg(test)]
            self.inner.range_lines.fetch_add(b - a, std::sync::atomic::Ordering::Relaxed);
            let start = total - idx.recent.len();
            if a >= start {
                let lines: Vec<_> = idx.recent.range(a - start..b - start).cloned().collect();
                drop(idx);
                let held = self.inner.held.read().unwrap_or_else(|e| e.into_inner());
                return Ok(lines.iter().enumerate().map(|(i, line)| {
                    if !held.is_empty() && held.contains(&(a + i)) { QUARANTINED.to_owned() }
                    else { clean(line).into_owned() }
                }).collect());
            }
            let arch_n = idx.archived_lines();
            let arch_part = if a < arch_n {
                Some((idx.archive.clone(), a, b.min(arch_n)))
            } else {
                None
            };
            let ha = a.saturating_sub(arch_n);
            let hot_part = if b > arch_n {
                let hb = b - arch_n;
                let dlines = idx.disk.as_ref().map_or(0, |d| d.lines);
                let disk_part = if ha < dlines {
                    let disk = idx.disk.clone().ok_or_else(|| anyhow::anyhow!("index read failed for {a}..{b}"))?;
                    Some((disk, ha, hb.min(dlines)))
                } else {
                    None
                };
                let mut tail_spans: Vec<(u64, u32)> = Vec::new();
                if hb > dlines {
                    idx.tail.push_range(ha.saturating_sub(dlines), hb - dlines, &mut tail_spans);
                }
                let read = idx.hot_read.clone().ok_or_else(|| anyhow::anyhow!("hot read handle closed"))?;
                Some((read, disk_part, tail_spans))
            } else {
                None
            };
            (arch_part, hot_part, arch_n, ha)
        };
        let mut out = Vec::new();
        if let Some((arch, aa, ab)) = arch_part {
            out = arch.range(aa, ab, |gi| self.is_held(gi))?;
        }
        if let Some((hot_read, disk_part, tail_spans)) = hot_part {
            let mut spans = Vec::with_capacity(disk_part.as_ref().map_or(0, |(_, da, db)| db - da) + tail_spans.len());
            if let Some((disk, da, db)) = disk_part {
                disk.get_range(da, db, &mut spans)?;
            }
            spans.extend(tail_spans);
            if !spans.is_empty() {
                let (start, last) = (spans[0].0, *spans.last().unwrap());
                let mut buf = vec![0u8; (last.0 + last.1 as u64 - start) as usize];
                hot_read.read_exact_at(&mut buf, start)?;
                out.reserve(spans.len());
                for (k, (off, len)) in spans.iter().enumerate() {
                    let gi = arch_n + hot_a + k;
                    if self.is_held(gi) {
                        out.push(QUARANTINED.to_string());
                    } else {
                        let s = (off - start) as usize;
                        out.push(clean(&String::from_utf8_lossy(&buf[s..s + *len as usize])).into_owned());
                    }
                }
            }
        }
        Ok(out)
    }
    /// Overlap archive decoding with the ordered startup fold. The archive
    /// decodes frames in parallel already. Limit that work to a small pool,
    /// so each batch doesn't wake every CPU while other folds are running.
    pub fn replay(&self, start: usize, end: usize, mut apply: impl FnMut(usize, Vec<String>)) -> Result<()> {
        const BATCH: usize = 4096;
        let read = |at| self.range(at, (at + BATCH).min(end));
        let batches = (start..end).step_by(BATCH);
        if batches.len() < 5 {
            for at in batches { apply(at, read(at)?); }
            return Ok(());
        }
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(6));
        let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).build().ok();
        let decode = |at| match &pool {
            Some(pool) => pool.install(|| read(at)),
            None => read(at),
        };
        // Keep at most one batch per reader in flight. Read adjacent batches
        // concurrently but deliver them to the fold strictly in log order.
        std::thread::scope(|scope| {
            let readers = workers.min(3);
            let mut streams = Vec::new();
            for i in 0..readers {
                let (tx, rx) = std::sync::mpsc::sync_channel(0);
                streams.push(rx);
                let work = batches.clone().skip(i).step_by(readers);
                let decode = &decode;
                scope.spawn(move || {
                    for at in work {
                        if tx.send(decode(at)).is_err() { break; }
                    }
                });
            }
            for (i, at) in batches.enumerate() {
                apply(at, streams[i % readers].recv()??);
            }
            Ok(())
        })
    }

    /// Stream lines `[start..end)` in bounded chunks of `chunk_size` without allocating the whole log.
    pub fn for_each_chunk(&self, start: usize, end: usize, chunk_size: usize, mut f: impl FnMut(usize, &[String]) -> Result<()>) -> Result<()> {
        let step = chunk_size.max(1);
        let end = end.min(self.len());
        let mut cur = start;
        while cur < end {
            let to = (cur + step).min(end);
            let batch = self.range(cur, to)?;
            if batch.is_empty() { break }
            f(cur, &batch)?;
            cur = to;
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn all(&self) -> Vec<String> { self.range(0, self.len()).unwrap_or_default() }
    /// Durable before it returns; blocking (an fsync): call it from a blocking thread. Returns the index of the
    /// first line appended. One writer at a time; readers are not held up.
    pub fn append_many(&self, lines: &[&str]) -> Result<usize> {
        self.append_checked(lines, || Ok(()))
    }

    /// Only for the mirror's private logs, under its writer lock. Sync items
    /// before the derived events as usual, but keep the old item length until
    /// both succeed. A crash between them still uses the ordinary rebuild.
    pub(crate) fn append_mirror_batch(&self, items: &[&str], events: &Store, rows: &[&str]) -> Result<usize> {
        anyhow::ensure!(!Arc::ptr_eq(&self.inner, &events.inner), "mirror logs must be distinct");
        let mut first = 0;
        self.append_checked(items, || {
            if !rows.is_empty() { first = events.append_many(rows)?; }
            Ok(())
        })?;
        Ok(first)
    }

    fn append_checked(&self, lines: &[&str], after_sync: impl FnOnce() -> Result<()>) -> Result<usize> {
        prof!("store.append");
        let mut w = prof_lock!("store.write", self.inner.w.lock().unwrap());
        self.inner.pay(&mut w)?;
        self.retry_cutover(&mut w)?;
        if w.rollback {
            w.cut_back()?;
            w.rollback = false;
        }
        if matches!(w.journal, Jrn::Retire(_)) { self.inner.retire(&mut w)?; }
        let mut buf = Vec::with_capacity(lines.iter().map(|l| l.len() + 1).sum::<usize>() + 1);
        if w.torn { buf.push(b'\n'); }
        let mut at = w.size + buf.len() as u64;
        let mut spans = Vec::with_capacity(lines.len());
        for l in lines { debug_assert!(!l.contains('\n')); spans.push((at, l.len() as u32)); buf.extend(l.as_bytes()); buf.push(b'\n'); at += l.len() as u64 + 1; }
        // A write that fails part way (ENOSPC, EFBIG, EIO) leaves a fragment: cut the file back to the last whole line before answering, or the
        // next append would glue onto the fragment and lose an acknowledged write. If the cut also fails, retry it before accepting any more lines.
        let wrote = {
            let file = w.file.as_mut().ok_or_else(|| anyhow::anyhow!("store write handle closed"))?;
            file.write_all(&buf)
        };
        let in_log = wrote.is_ok();
        let wrote = wrote.and_then(|_| self.inner.make_durable(&mut w, &buf));
        if let Err(e) = wrote.map_err(anyhow::Error::from).and_then(|_| after_sync()) {
            w.rollback = w.cut_back().is_err();
            // The journal may have the refused lines: it goes, at once or before the next write.
            if in_log && matches!(w.journal, Jrn::Live(_)) {
                self.inner.flush.cap(w.size);
                if let Jrn::Live(j) = std::mem::replace(&mut w.journal, Jrn::Off) { w.journal = Jrn::Retire(j); }
                if !w.rollback { let _ = self.inner.retire(&mut w); }
            }
            self.inner.owe(&mut w);
            return Err(e);
        }
        w.size += buf.len() as u64; w.torn = false;
        // Only publish after successful sync_data. An oversized line breaks
        // the suffix, so older reads still use the ordinary file path.
        let suffix: Vec<Arc<str>> = lines.iter().rev().take(RECENT_LINES)
            .take_while(|l| l.len() <= RECENT_LINE_BYTES).map(|l| Arc::from(*l)).collect();
        let mut idx = prof_lock!("store.idx.write", self.inner.idx.write().unwrap());
        let first = idx.len();
        idx.tail.extend_from_iter(spans.into_iter().map(|(o,l)| Span(o,l)));
        let keep = if suffix.len() == lines.len() { RECENT_LINES - suffix.len() } else { 0 };
        let discard = idx.recent.len().saturating_sub(keep);
        idx.recent.drain(..discard);
        idx.recent.extend(suffix.into_iter().rev());
        self.inner.len.store(idx.len(), std::sync::atomic::Ordering::Release);
        Ok(first)
    }
    /// At a clean stop: the log on the disk whole and no journal beside it, as any older build expects. Later appends sync the log themselves.
    pub fn settle(&self) -> Result<()> {
        if self.inner.only.is_some() { return Ok(()) }
        let mut w = self.inner.w.lock().unwrap_or_else(|e| e.into_inner());
        let r = self.inner.retire(&mut w);
        w.want = None;
        if r.is_ok() { self.inner.unreserve(&mut w); }
        r
    }
    pub fn append(&self, line: &str) -> Result<()> { self.append_many(&[line]).map(|_| ()) }

    // A second compaction must not overwrite manifest.next while the first still needs it.
    fn retry_cutover(&self, w: &mut W) -> Result<()> {
        if w.resume.is_none() { return Ok(()) }
        self.finish_cutover(w, &mut self.inner.idx.write().unwrap(), #[cfg(test)] None)
    }

    fn finish_cutover(&self, w: &mut W, idx: &mut IdxStore, #[cfg(test)] crash: Option<archive::CrashPoint>) -> Result<()> {
        if matches!(w.resume, Some(Resume::Manifest | Resume::Marker)) {
            let dir = archive::archive_dir(&self.inner.path);
            if matches!(w.resume, Some(Resume::Manifest)) {
                #[cfg(test)]
                if crash == Some(archive::CrashPoint::AfterHotSwapBeforeManifestSwap) {
                    anyhow::bail!("injected crash: AfterHotSwapBeforeManifestSwap");
                }
                // Step B: atomic manifest swap.
                crate::plat::fs::rename(dir.join(archive::MANIFEST_NEXT), dir.join(archive::MANIFEST_FILE))?;
                archive::sync_dir_best_effort(&dir);
                w.resume = Some(Resume::Marker);
            }
            #[cfg(test)]
            if crash == Some(archive::CrashPoint::AfterManifestSwapBeforePendingRemove) {
                anyhow::bail!("injected crash: AfterManifestSwapBeforePendingRemove");
            }
            // Step C or rollback. Do not reuse staged names while recovery can still install them.
            archive::clear_pending(&dir)?;
            w.resume = Some(Resume::Handles);
        }
        // Reopen the existing file only. Neither handle may be used with the old layout.
        let writer = OpenOptions::new().read(true).append(true).open(&self.inner.path)?;
        #[cfg(test)]
        if crash == Some(archive::CrashPoint::FailReopen) {
            anyhow::bail!("injected failure reopening the hot read handle");
        }
        if idx.hot_read.is_none() { idx.hot_read = Some(Arc::new(journal::Hot::new(File::open(&self.inner.path)?, None))); }
        w.file = Some(writer);
        w.resume = None;
        Ok(())
    }

    /// Compact the oldest prefix of active `events.jsonl` into seekable multi-frame zstd segments
    /// under `<home>/events-archive/` using the default environment-aware policy. A home without an archive waits for its first one (`archive::first_waits`),
    /// whatever its size, so a home that is small now has waited long before it is big; and it never gets it in a hub's first minutes (`archive::FIRST_UP`).
    pub fn compact_default(&self) -> Result<CompactReport> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.compact_due(&CompactConfig::from_env(), now, self.inner.opened.elapsed())
    }
    /// `now`: the clock, in seconds. `up`: how long this store has been open, which no clock changes.
    fn compact_due(&self, cfg: &CompactConfig, now: u64, up: std::time::Duration) -> Result<CompactReport> {
        if self.inner.only.is_some() { return Ok(CompactReport::default()) }
        let none = self.inner.idx.read().unwrap().archive.segment_count() == 0;
        if none && (archive::first_waits(&self.inner.path, now, cfg.first_wait_secs).context("the wait for the first archive")? || cfg.first_wait_secs > 0 && up < archive::FIRST_UP) {
            return Ok(CompactReport::default());
        }
        self.compact(cfg)
    }

    /// Compact active `events.jsonl` when it exceeds `cfg.trigger_bytes`, keeping the newest
    /// `<= cfg.hot_target_bytes` in active `events.jsonl`.
    ///
    /// Two-phase crash-safe protocol:
    /// - Phase 1 (lock-free): compress immutable prefix `[0..cut_byte_offset)` into synced
    ///   `seg-NNNNNN.jsonl.zst` + `.idx` files, and pre-copy `[cut_byte_offset..pre_size)` into
    ///   `events.jsonl.compact.tmp.<pid>`. Readers and writers stay unblocked.
    /// - Phase 2 (brief write lock): copy any concurrent appends `[pre_size..w.size)` into `hot_tmp`
    ///   + `sync_all`, write synced `manifest.next` and atomic `commit.pending`, then atomically
    ///   rename `hot_tmp -> events.jsonl` (Step A), `manifest.next -> manifest.json` (Step B),
    ///   and remove `commit.pending` (Step C). The new offsets apply from Step A, even if Step B needs a retry.
    pub fn compact(&self, cfg: &CompactConfig) -> Result<CompactReport> {
        #[cfg(test)]
        { self.compact_impl(cfg, None) }
        #[cfg(not(test))]
        { self.compact_impl(cfg) }
    }

    #[cfg(test)]
    pub fn compact_with_fault(&self, cfg: &CompactConfig, crash: Option<archive::CrashPoint>) -> Result<CompactReport> {
        self.compact_impl(cfg, crash)
    }

    fn compact_impl(
        &self,
        cfg: &CompactConfig,
        #[cfg(test)] crash: Option<archive::CrashPoint>,
    ) -> Result<CompactReport> {
        if self.inner.only.is_some() { return Ok(CompactReport::default()) }
        let _guard = self.inner.compact_lock.lock().unwrap();
        let home = self.inner.path.parent().unwrap_or(Path::new("."));
        let arch_dir = archive::archive_dir(&self.inner.path);

        // Phase 1a: decide cut point under brief lock.
        let (hot_bytes_before, cut_hot_line, cut_byte_offset, start_seg_id, start_global_line, prev_manifest, debts) = {
            let mut w = self.inner.w.lock().unwrap();
            self.inner.pay(&mut w)?; // what follows reads the log's file
            self.retry_cutover(&mut w)?;
            if w.torn || w.rollback || w.size <= cfg.trigger_bytes {
                return Ok(CompactReport {
                    compacted: false,
                    hot_bytes_before: w.size,
                    hot_bytes_after: w.size,
                    ..Default::default()
                });
            }
            let idx = self.inner.idx.read().unwrap();
            let hot_len = idx.hot_len();
            let (cut_line, cut_off) = if cfg.hot_target_bytes == 0 {
                (hot_len, w.size)
            } else {
                let want_cut_off = w.size.saturating_sub(cfg.hot_target_bytes);
                // Binary search smallest hot_i with line start offset >= want_cut_off.
                let mut lo = 0usize;
                let mut hi = hot_len;
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    let off = idx.hot_get(mid).map_or(w.size, |(o, _)| o);
                    if off < want_cut_off {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                let off = if lo < hot_len {
                    idx.hot_get(lo).map_or(w.size, |(o, _)| o)
                } else {
                    w.size
                };
                (lo, off)
            };
            if cut_off < cfg.min_archive_bytes || cut_off == 0 {
                return Ok(CompactReport {
                    compacted: false,
                    hot_bytes_before: w.size,
                    hot_bytes_after: w.size,
                    ..Default::default()
                });
            }
            (
                w.size,
                cut_line,
                cut_off,
                idx.archive.next_segment_id(),
                idx.archived_lines(),
                idx.archive.manifest().clone(),
                w.debts,
            )
        };

        // Phase 1b (lock-free): compress immutable prefix [0..cut_byte_offset) into zstd segments.
        let new_metas = archive::write_segments_for_prefix(
            &self.inner.path,
            cut_byte_offset,
            start_seg_id,
            start_global_line,
            cfg,
        )?;
        let lines_archived: usize = new_metas.iter().map(|s| s.lines).sum();
        let bad_archived: usize = new_metas.iter().map(|s| s.bad).sum();
        let raw_bytes_archived: u64 = new_metas.iter().map(|s| s.raw_bytes).sum();
        let zst_bytes_written: u64 = new_metas.iter().map(|s| s.zst_bytes).sum();
        if lines_archived != cut_hot_line {
            return Err(anyhow::anyhow!(
                "compaction line count mismatch: archived {lines_archived} != cut_hot_line {cut_hot_line}"
            ));
        }
        // Pre-open & verify only the newly written segments lock-free in Phase 1 so Phase 2 is O(1).
        let new_readers = archive::Archive::open_segments(&arch_dir, &new_metas)?;

        #[cfg(test)]
        if crash == Some(archive::CrashPoint::AfterSegmentsBeforePending) {
            return Err(anyhow::anyhow!("injected crash: AfterSegmentsBeforePending"));
        }

        // Phase 1c (lock-free): pre-copy hot tail [cut_byte_offset..pre_size) into compact tmp.
        let pre_size = self.inner.w.lock().unwrap().size;
        let (mut hot_tmp, hot_tmp_name, hot_tmp_path) = archive::create_hot_tmp(&self.inner.path)?;
        let pre_copy_res = (|| -> std::io::Result<()> {
            let src = File::open(&self.inner.path)?;
            archive::copy_range(&src, &mut hot_tmp, cut_byte_offset, pre_size)
        })();
        if let Err(e) = pre_copy_res {
            drop(hot_tmp);
            let _ = std::fs::remove_file(&hot_tmp_path);
            return Err(e.into());
        }

        // Most of what the journal still covers goes to the log before the write lock is taken.
        let _ = self.inner.flush_behind();

        // Phase 2 (brief write lock): finish delta copy, write manifest.next + commit.pending, swap.
        let new_hot_size = {
            let mut w = self.inner.w.lock().unwrap();
            if w.torn || w.rollback {
                drop(hot_tmp);
                let _ = std::fs::remove_file(&hot_tmp_path);
                return Ok(CompactReport {
                    compacted: false,
                    hot_bytes_before,
                    hot_bytes_after: w.size,
                    ..Default::default()
                });
            }
            if let Err(e) = self.inner.empty_journal(&mut w) {
                drop(hot_tmp);
                let _ = std::fs::remove_file(&hot_tmp_path);
                return Err(e);
            }
            // A sync of the log failed meanwhile: what was copied out of it may not be what it says.
            if w.debts != debts {
                drop(hot_tmp);
                let _ = std::fs::remove_file(&hot_tmp_path);
                return Err(anyhow::anyhow!("the log could not be synced while it was being archived"));
            }
            if w.size > pre_size {
                let src = File::open(&self.inner.path)?;
                archive::copy_range(&src, &mut hot_tmp, pre_size, w.size)?;
            }
            #[cfg(unix)]
            let mode = archive::history_mode(&self.inner.path)?;
            // Replacement of a shared log must not lock out its existing readers.
            // Keep the temporary file private until the complete tail is written.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                hot_tmp.set_permissions(std::fs::Permissions::from_mode(mode))?;
            }
            hot_tmp.sync_all()?;
            let new_hot_size = w.size - cut_byte_offset;
            let (hot_head_fnv, hot_head_len) = archive::head_fingerprint(&hot_tmp, new_hot_size)?;
            drop(hot_tmp);

            let new_manifest = archive::next_manifest(&prev_manifest, new_metas.clone(), hot_head_fnv, hot_head_len);
            let manifest_bytes = serde_json::to_vec(&new_manifest)?;
            let manifest_fnv = crate::ckpt::fnv(&manifest_bytes);
            let manifest_next = arch_dir.join(archive::MANIFEST_NEXT);
            let pending_path = arch_dir.join(archive::COMMIT_PENDING);

            archive::write_synced_file(&manifest_next, &manifest_bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&manifest_next, std::fs::Permissions::from_mode(mode))?;
            }
            // Persist directory entries for hot_tmp and manifest.next before writing commit.pending.
            archive::sync_dir_best_effort(home);
            archive::sync_dir_best_effort(&arch_dir);

            let pending = archive::CommitPending {
                v: archive::MANIFEST_VERSION,
                hot_tmp: hot_tmp_name,
                cut_byte_offset,
                new_segment_ids: new_metas.iter().map(|s| s.id).collect(),
                new_archived_lines: new_manifest.archived_lines,
                new_hot_size,
                new_hot_head_fnv: hot_head_fnv,
                new_hot_head_len: hot_head_len,
                new_manifest_fnv: manifest_fnv,
            };
            let pending_bytes = serde_json::to_vec(&pending)?;
            // Finish fallible index reads before a pending marker could commit this snapshot.
            let idx = self.inner.idx.read().unwrap();
            let old_hot_len = idx.hot_len();
            let mut shifted_tail = idx
                .hot_range(cut_hot_line, old_hot_len)
                .ok_or_else(|| anyhow::anyhow!("failed to read remaining hot spans during compaction"))?;
            drop(idx);
            for (o, _) in &mut shifted_tail {
                *o -= cut_byte_offset;
            }

            archive::write_synced_atomic(&pending_path, &pending_bytes)?;

            #[cfg(test)]
            if crash == Some(archive::CrashPoint::AfterPendingBeforeHotSwap) {
                return Err(anyhow::anyhow!("injected crash: AfterPendingBeforeHotSwap"));
            }

            let mut idx = self.inner.idx.write().unwrap();
            // Close open handles on events.jsonl before rename (Windows safety); keep idx.disk
            // open until Step A succeeds so a failed rename can still use the original offsets.
            w.file = None;
            #[cfg(windows)]
            {
                idx.hot_read = None;
            }

            #[cfg(all(test, unix))]
            if matches!(crash, Some(archive::CrashPoint::DenyBoth | archive::CrashPoint::DenyArchive)) {
                use std::os::unix::fs::PermissionsExt;
                idx.hot_read = None; // Exercise the Windows close-before-rename path here too.
                std::fs::set_permissions(&arch_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
                if crash == Some(archive::CrashPoint::DenyBoth) {
                    std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o555)).unwrap();
                }
            }
            // Step A: atomic hot-tail swap. A refused rollback retries before the next write.
            #[cfg(test)]
            let step_a: std::io::Result<()> = if matches!(crash, Some(archive::CrashPoint::FailStepARename | archive::CrashPoint::DenyArchive)) {
                Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "injected Step A rename failure"))
            } else {
                crate::plat::fs::rename(&hot_tmp_path, &self.inner.path)
            };
            #[cfg(not(test))]
            let step_a: std::io::Result<()> = crate::plat::fs::rename(&hot_tmp_path, &self.inner.path);

            if let Err(e) = step_a {
                // Keep both staged files until the marker is gone. Removing only the
                // temporary log would tell recovery that the hot swap succeeded.
                w.resume = Some(Resume::Marker);
                if let Err(err) = self.finish_cutover(&mut w, &mut idx, #[cfg(test)] None) {
                    if idx.hot_read.is_none() { idx.hot_read = File::open(&self.inner.path).ok().map(|f| Arc::new(journal::Hot::new(f, None))); }
                    return Err(err)
                }
                let _ = std::fs::remove_file(&manifest_next);
                let _ = std::fs::remove_file(&hot_tmp_path);
                archive::sync_dir_best_effort(home);
                return Err(e.into());
            }
            archive::sync_dir_best_effort(home);

            // Step A committed the new layout. Publish it even on a later error,
            // under both locks, so a retry only has to finish the disk operations.
            let new_archive = idx.archive.with_appended(new_manifest, new_readers);

            w.resume = Some(Resume::Manifest);
            w.size = new_hot_size; w.reserved = 0; w.cuts += 1;
            self.inner.flush.moved(new_hot_size);
            self.inner.bell.ring(false);
            w.hot_bad = w.hot_bad.saturating_sub(bad_archived);

            idx.gen = idx.gen.wrapping_add(1);
            idx.disk = None;
            idx.archive = new_archive;
            idx.hot_read = None;
            idx.tail = shifted_tail.into_iter().map(|(o,l)| Span(o,l)).collect();
            self.inner.len.store(idx.len(), std::sync::atomic::Ordering::Release);
            if let Err(e) = self.finish_cutover(&mut w, &mut idx, #[cfg(test)] crash) {
                idx.hot_read = File::open(&self.inner.path).ok().map(|f| Arc::new(journal::Hot::new(f, None)));
                return Err(e)
            }
            new_hot_size
        };

        // Immediately write a fresh tiny ckpt/index.bin for the new hot tail so next startup is instant.
        let _ = self.save_index();

        Ok(CompactReport {
            compacted: true,
            segments_written: new_metas.len(),
            lines_archived,
            raw_bytes_archived,
            zst_bytes_written,
            hot_bytes_before,
            hot_bytes_after: new_hot_size,
        })
    }
}

/// A real short write in a private test process. File size limits apply to every
/// thread, so never change them in the test runner.
#[cfg(all(test, unix))]
pub(crate) mod short_write {
    pub fn child() -> bool {
        let thread = std::thread::current();
        let name = thread.name().unwrap();
        if std::env::var("BP_SHORT_WRITE_TEST").as_deref() == Ok(name) { return true }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture"]).env("BP_SHORT_WRITE_TEST", name).output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        false
    }

    pub fn limit(bytes: u64) -> impl Drop {
        struct Restore(libc::rlimit);
        impl Drop for Restore {
            fn drop(&mut self) { assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &self.0) }, 0); }
        }
        unsafe {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut old), 0);
            let cap = libc::rlimit { rlim_cur: bytes as _, rlim_max: old.rlim_max };
            assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &cap), 0);
            Restore(old)
        }
    }
}

#[cfg(all(test, unix))]
#[path = "journal_tests.rs"]
mod journal_tests;
#[cfg(all(test, unix))]
#[path = "journal_full_tests.rs"]
mod journal_full_tests;
#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> crate::plat::tmp::TempFile { crate::plat::tmp::file("store", name) }
    #[test]
    fn short_write_and_failed_rollback_do_not_shift_the_next_record() {
        let p = tmp("rollback");
        let log = Store::open(&p).unwrap();
        log.append(r#"{"first":1}"#).unwrap();
        // Model a write interrupted after a fragment, then a handle on which
        // neither the rest of the write nor the immediate truncate can succeed.
        let open = || OpenOptions::new().read(true).append(true).open(&p).unwrap();
        open().write_all(br#"{"broken":"#).unwrap();
        log.inner.w.lock().unwrap().file = Some(File::open(&p).unwrap());
        assert!(log.append("2}").is_err());
        log.inner.w.lock().unwrap().file = Some(open());
        let big = format!(r#"{{"text":"{}"}}"#, "x".repeat(RECENT_LINE_BYTES + 1));
        log.append(&big).unwrap();
        assert_eq!(log.len(), 2);
        assert!(log.get(1).unwrap() == big, "the index must point to the acknowledged bytes");
        let again = Store::open(&p).unwrap();
        assert_eq!((again.len(), again.bad, again.torn_bytes), (2, 0, 0));
        assert!(again.get(1).unwrap() == big);
    }

    #[test] fn reads_whole_lines_and_ignores_a_torn_tail() {
        let p = tmp("torn"); std::fs::write(&p, "{\"$\":\"A\",\"at\":1}\n{\"$\":\"B\",\"at\":2}\n{\"$\":\"C\",\"a").unwrap();
        let s = Store::open(&p).unwrap(); assert_eq!(s.len(), 2); assert!(s.torn_bytes > 0);
    }
    #[test] fn a_torn_tail_is_closed_off_before_the_next_write() {
        let p = tmp("close"); std::fs::write(&p, "{\"$\":\"A\",\"at\":1}\n{\"$\":\"B\"").unwrap();
        let s = Store::open(&p).unwrap(); s.append("{\"$\":\"D\",\"at\":3}").unwrap();
        let again = Store::open(&p).unwrap(); assert_eq!(again.len(), 2); assert_eq!(again.bad, 1);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"$\":\"A\",\"at\":1}\n{\"$\":\"B\"\n{\"$\":\"D\",\"at\":3}\n");
    }
    // a backslash before a multi-byte character used to panic here, in the first scan of the log, on every start
    #[test] fn a_corrupt_line_cannot_panic_the_scan() {
        for bad in ["\\é \\u0041", "\\", "\\u", "\\ud83d\\", "\\ud83dé", "é\\", "\\🙂\\u0041"] { let _ = clean(bad); }
        let p = tmp("corrupt"); std::fs::write(&p, "{\"$\":\"A\",\"at\":1}\n{\"x\":\"\\é \\u0041\"}\n\0\0\0\0\n{\"$\":\"B\",\"at\":2}\n").unwrap();
        let s = Store::open(&p).unwrap(); assert_eq!(s.len(), 2, "the good lines"); assert_eq!(s.bad, 2);
    }
    fn small_cut() -> CompactConfig { CompactConfig { trigger_bytes: 1, hot_target_bytes: 2000, segment_bytes: 4096, frame_bytes: 1024, min_archive_bytes: 1, first_wait_secs: 0 } }
    fn tree(d: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut out = std::collections::BTreeMap::new(); let mut todo = vec![d.to_path_buf()];
        while let Some(d) = todo.pop() { for e in std::fs::read_dir(d).unwrap().flatten() { if e.path().is_dir() { todo.push(e.path()) } else { out.insert(e.path(), std::fs::read(e.path()).unwrap()); } } }
        out
    }
    fn beside(p: &Path) -> Result<Store> { Store::open_read_only(p, &crate::ckpt::dir(p), std::time::Duration::ZERO) }
    #[test] fn a_read_only_store_reads_what_the_hub_reads_and_changes_no_byte() {
        let d = crate::plat::tmp::dir("store-ro"); let p = d.join("events.jsonl");
        let s = Store::open(&p).unwrap(); for i in 0..300 { s.append(&format!("{{\"$\":\"X\",\"at\":{i}}}")).unwrap(); }
        assert!(s.compact(&small_cut()).unwrap().compacted);
        for i in 300..320 { s.append(&format!("{{\"$\":\"X\",\"at\":{i}}}")).unwrap(); }
        { let mut f = OpenOptions::new().append(true).open(&p).unwrap(); f.write_all(b"not json\n{\"$\":\"Y\"}\n{\"$\":\"to").unwrap(); } // a bad line, a good one and a write under way
        std::fs::write(d.join("events.jsonl.compact.tmp.1"), "left").unwrap(); std::fs::write(archive::archive_dir(&p).join("orphan"), "left").unwrap(); // what `open` would clean up
        let before = tree(&d);
        let r = beside(&p).unwrap();
        assert_eq!((r.len(), r.bad), (321, 1)); assert_eq!(r.get(320).unwrap(), "{\"$\":\"Y\"}");
        r.fold(5, "x", |_| panic!("a line that breaks a fold"));
        assert!(!r.stands()); assert!(r.append("{}").is_err()); assert_eq!(r.save_index().unwrap(), 0); assert!(!r.compact(&small_cut()).unwrap().compacted);
        assert_eq!(tree(&d), before, "nothing written, renamed or removed");
        drop(r); let own = Store::open(&p).unwrap(); assert_eq!(own.all(), beside(&p).unwrap().all());
        // a log that is not there is not made
        assert!(beside(&d.join("none/events.jsonl")).is_err() && !d.join("none").exists());
    }
    #[test] fn a_read_only_store_stays_what_it_was_while_the_hub_appends_and_archives() {
        let d = crate::plat::tmp::dir("store-ro-live"); let p = d.join("events.jsonl");
        let s = Store::open(&p).unwrap(); let add = |a: usize, b: usize| for i in a..b { s.append(&format!("{{\"$\":\"X\",\"at\":{i}}}")).unwrap(); };
        add(0, 300); let r = beside(&p).unwrap(); let was = r.all();
        add(300, 500); assert!(s.compact(&small_cut()).unwrap().compacted); add(500, 700); assert!(s.compact(&small_cut()).unwrap().compacted);
        assert!(r.stands()); assert_eq!((r.len(), r.all()), (300, was));
        assert_eq!(crate::ckpt::fingerprint(&r, 300), crate::ckpt::fingerprint(&s, 300), "a checkpoint made here is of the log there");
        assert_eq!(beside(&p).unwrap().all(), s.all());
        r.end_at(100); assert_eq!(r.len(), 100); r.end_at(9000); assert_eq!(r.len(), 300);
    }
    #[test] fn a_read_only_store_never_opens_across_an_archive_cutover() {
        use archive::CrashPoint::*;
        for at in [AfterPendingBeforeHotSwap, AfterHotSwapBeforeManifestSwap, AfterManifestSwapBeforePendingRemove] {
            let d = crate::plat::tmp::dir("store-ro-cut"); let p = d.join("events.jsonl");
            let s = Store::open(&p).unwrap(); for i in 0..300 { s.append(&format!("{{\"$\":\"X\",\"at\":{i}}}")).unwrap(); }
            let want = s.all(); assert!(s.compact_with_fault(&small_cut(), Some(at)).is_err()); drop(s);
            let before = tree(&d); assert!(beside(&p).is_err(), "{at:?}"); assert_eq!(tree(&d), before, "{at:?}: the hub's recovery is the hub's");
            drop(Store::open(&p).unwrap()); assert_eq!(beside(&p).unwrap().all(), want, "{at:?}: after it");
        }
        // the manifest read before a whole cutover and the log opened after it: neither pending nor torn, only the wrong pair
        let d = crate::plat::tmp::dir("store-ro-pair"); let p = d.join("events.jsonl");
        let s = Store::open(&p).unwrap(); for i in 0..300 { s.append(&format!("{{\"$\":\"X\",\"at\":{i}}}")).unwrap(); }
        let (_, old) = archive::Archive::open_read_only(&p).unwrap(); s.compact(&small_cut()).unwrap();
        assert!(!archive::Archive::settled(&p, old.as_deref(), &File::open(&p).unwrap()).unwrap());
        let (_, new) = archive::Archive::open_read_only(&p).unwrap(); assert!(archive::Archive::settled(&p, new.as_deref(), &File::open(&p).unwrap()).unwrap());
    }
    #[test] fn a_write_taken_back_out_of_the_log_is_noticed() {
        let d = crate::plat::tmp::dir("store-ro-back"); let p = d.join("events.jsonl"); std::fs::write(&p, "{\"$\":\"A\"}\n{\"$\":\"B\"}\n{\"$\":\"Z\"}\n").unwrap();
        let r = beside(&p).unwrap(); assert!(r.stands());
        // the same number of lines, the same first and last one: the fingerprint alone would not see it
        let f = OpenOptions::new().write(true).open(&p).unwrap(); { use std::io::Seek; let mut f = f; f.seek(std::io::SeekFrom::Start(16)).unwrap(); f.write_all(b"C").unwrap(); }
        assert_eq!(crate::ckpt::fingerprint(&r, 3), crate::ckpt::fingerprint(&beside(&p).unwrap(), 3)); assert!(!r.stands());
    }
    #[test] fn a_flipped_index_is_not_trusted() {
        let d = crate::plat::tmp::dir("store-idx");
        let p = d.join("events.jsonl"); let s = Store::open(&p).unwrap(); for i in 0..200 { s.append(&format!("{{\"$\":\"X\",\"at\":{i}}}")).unwrap(); } s.save_index().unwrap();
        let f = crate::ckpt::dir(&p).join("index.bin"); let mut b = std::fs::read(&f).unwrap(); let n = b.len(); b[n - 900] ^= 0x40; std::fs::write(&f, b).unwrap();
        let again = Store::open(&p).unwrap(); assert_eq!(again.len(), 200); assert_eq!(again.get(150).unwrap(), "{\"$\":\"X\",\"at\":150}", "scanned from the log itself");
        std::fs::write(&f, "not an index at all").unwrap(); assert_eq!(Store::open(&p).unwrap().len(), 200);
    }
    #[test] fn a_line_that_breaks_a_fold_is_quarantined_for_good_and_the_log_keeps_it() {
        let d = crate::plat::tmp::dir("store-q");
        let p = d.join("events.jsonl"); std::fs::write(&p, "{\"$\":\"A\"}\n{\"$\":\"Poison\"}\n{\"$\":\"C\"}\n").unwrap();
        let before = std::fs::read(&p).unwrap();
        let s = Store::open(&p).unwrap(); let mut seen = vec![];
        for (i, l) in s.range(0, 3).unwrap().iter().enumerate() { s.fold(i, l, |l| { if l.contains("Poison") { panic!("no") } seen.push(l.to_string()) }); }
        assert_eq!(seen.len(), 2, "the fold went on past it");
        assert_eq!(s.get(1).unwrap(), QUARANTINED); assert_eq!(s.range(0, 3).unwrap()[1], QUARANTINED);
        let again = Store::open(&p).unwrap(); assert_eq!(again.len(), 3); assert_eq!(again.get(1).unwrap(), QUARANTINED, "a later start knows it");
        assert_eq!(std::fs::read(&p).unwrap(), before, "not a byte of the log moved");
        assert!(std::fs::read_to_string(d.join("quarantine/lines.jsonl")).unwrap().contains("Poison"), "and a copy is kept");
    }
    #[test] fn appended_lines_survive_reopen() {
        let p = tmp("dur"); let s = Store::open(&p).unwrap(); for i in 0..50 { s.append(&format!("{{\"$\":\"X\",\"at\":{i}}}")).unwrap(); }
        assert_eq!(Store::open(&p).unwrap().len(), 50);
    }
    fn tmp_dir(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("store-ck-{name}")) }
    // the saved index is the index: same lines, and only the bytes past it are scanned
    #[test] fn a_saved_index_is_the_index_and_the_tail_past_it_is_scanned() {
        let d = tmp_dir("idx"); let p = d.join("events.jsonl");
        std::fs::write(&p, "{\"$\":\"A\",\"at\":1}\nnot json\n{\"$\":\"B\",\"at\":2}\n").unwrap();
        let s = Store::open(&p).unwrap(); assert_eq!((s.len(), s.bad), (2, 1)); assert_eq!(s.save_index().unwrap(), 2);
        { use std::io::Write; let mut f = OpenOptions::new().append(true).open(&p).unwrap(); f.write_all(b"{\"$\":\"C\",\"at\":3}\n{\"$\":\"D\"").unwrap(); } // a line, and a torn one
        let again = Store::open(&p).unwrap();
        assert_eq!((again.len(), again.bad), (3, 1), "the saved index is used and the tail added"); assert!(again.torn_bytes > 0);
        assert_eq!(again.all(), vec!["{\"$\":\"A\",\"at\":1}", "{\"$\":\"B\",\"at\":2}", "{\"$\":\"C\",\"at\":3}"]);
        std::fs::remove_file(crate::ckpt::dir(&p).join("index.bin")).unwrap();
        assert_eq!(Store::open(&p).unwrap().all(), again.all(), "with no index file: the same by scanning");
    }
    // an index of another log, or of a log that changed in what it covers, is not used
    #[test] fn a_saved_index_of_another_log_is_ignored() {
        let d = tmp_dir("other"); let p = d.join("events.jsonl");
        std::fs::write(&p, "{\"$\":\"A\",\"at\":1}\n{\"$\":\"B\",\"at\":2}\n").unwrap();
        Store::open(&p).unwrap().save_index().unwrap();
        std::fs::write(&p, "{\"$\":\"X\",\"at\":9}\n{\"$\":\"Y\",\"at\":8}\n{\"$\":\"Z\",\"at\":7}\n").unwrap(); // longer, different
        assert_eq!(Store::open(&p).unwrap().all(), vec!["{\"$\":\"X\",\"at\":9}", "{\"$\":\"Y\",\"at\":8}", "{\"$\":\"Z\",\"at\":7}"]);
        std::fs::write(&p, "{\"$\":\"A\"}\n").unwrap(); // shorter than what the index covers
        assert_eq!(Store::open(&p).unwrap().all(), vec!["{\"$\":\"A\"}"]);
        let ix = crate::ckpt::dir(&p).join("index.bin"); std::fs::write(&ix, b"garbage").unwrap();
        assert_eq!(Store::open(&p).unwrap().len(), 1, "a damaged index file is ignored");
    }
    #[test] fn committed_ranges_match_disk_after_eviction_oversize_and_quarantine() {
        let dir = crate::plat::tmp::dir("recent-lines");
        let p = dir.join("events.jsonl");
        let s = Store::open(&p).unwrap();
        let line = r#"{"$":"ActivityLogged","summary":"read file"}"#;
        s.append_many(&vec![line; RECENT_LINES + 3]).unwrap();
        s.append(r#"{"text":"\ud83d"}"#).unwrap();
        let disk = Store::open(&p).unwrap();
        let n = s.len();
        assert_eq!(s.inner.idx.read().unwrap().recent.len(), RECENT_LINES);
        for a in [0, n - RECENT_LINES, n - 2, n - 1, n] {
            assert_eq!(s.range(a, usize::MAX).unwrap(), disk.range(a, n).unwrap());
        }
        s.quarantine(n - 1, &s.get(n - 1).unwrap());
        assert_eq!(s.range(n - 1, n).unwrap(), [QUARANTINED]);
        s.append_many(&[&"x".repeat(RECENT_LINE_BYTES + 1), line]).unwrap();
        assert_eq!(s.inner.idx.read().unwrap().recent.len(), 1);
        assert_eq!(s.range(n, n + 2).unwrap(), [s.get(n).unwrap(), line.to_string()]);
        assert_eq!(s.range(n + 1, n + 2).unwrap(), [line]);
    }
    #[test] fn get_many_coalesces_preserves_order_and_quarantine_evicts_caches() {
        let d = crate::plat::tmp::dir("store-get-many");
        let p = d.join("events.jsonl");
        let mut raw = String::new();
        for i in 0..20 { raw.push_str(&format!("{{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"m{i}\",\"role\":\"user\",\"text\":\"body-{i}\",\"at\":{i}}}\n")); }
        std::fs::write(&p, raw).unwrap();
        let s = Store::open(&p).unwrap();
        let reverse = [15, 14, 13, 13, 12, 11, 0, 1, 2, 1, 0];
        assert_eq!(s.get_many(&reverse).unwrap(), reverse.map(|line| s.get(line).unwrap()));
        let got = s.get_many(&[15, 2, 19, 0, 15]).unwrap();
        assert!(got[0].contains("body-15") && got[1].contains("body-2") && got[2].contains("body-19") && got[3].contains("body-0") && got[4].contains("body-15"));
        let dummy = std::sync::Arc::new(crate::model::Row { seq: 3, ord: 3, id: "m2".into(), thread: "t1".into(), src: String::new(), kind: "msg", role: "user".into(), akind: String::new(), text: "body-2".into(), at: 2 });
        s.cache_row(3, true, &dummy);
        s.cache_attachments(2, Some(serde_json::json!([])));
        assert!(s.cached_row(3, true).is_some());
        assert!(s.cached_attachments(2).is_some());
        s.quarantine(2, &got[1]);
        assert!(s.cached_row(3, true).is_none(), "quarantine evicts cached row");
        assert!(s.cached_attachments(2).is_none(), "quarantine evicts cached attachments");
        let after = s.get_many(&[2, 15]).unwrap();
        assert_eq!(after[0], QUARANTINED);
        assert!(after[1].contains("body-15"));
    }

    // A write that fails part way must not lose the next acknowledged write (soak finding: ENOSPC glued the next line onto a fragment).
    // RLIMIT_FSIZE makes write_all fail after a partial write; it is process-wide, so the test runs in a child process.
    #[cfg(unix)] // RLIMIT_FSIZE
    #[test] fn a_failed_partial_write_is_cut_back_and_the_next_append_is_whole() {
        if std::env::var("BP_STORE_FSIZE_CHILD").is_err() {
            let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["store::tests::a_failed_partial_write_is_cut_back_and_the_next_append_is_whole", "--exact", "--nocapture", "--test-threads=1"])
                .env("BP_STORE_FSIZE_CHILD", "1").output().unwrap();
            assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            return
        }
        unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN); }
        let p = tmp("fsize");
        let s = Store::open(&p).unwrap();
        s.append_many(&["{\"$\":\"A\",\"at\":1}", "{\"$\":\"B\",\"at\":2}"]).unwrap();
        let size = std::fs::metadata(&p).unwrap().len();
        let lim = libc::rlimit { rlim_cur: size + 40, rlim_max: libc::RLIM_INFINITY };
        unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &lim); }
        let big = format!("{{\"$\":\"C\",\"at\":3,\"text\":\"{}\"}}", "x".repeat(500));
        assert!(s.append_many(&[big.as_str()]).is_err(), "the write fails part way");
        assert_eq!(s.len(), 2, "the failed append is not indexed");
        let none = libc::rlimit { rlim_cur: libc::RLIM_INFINITY, rlim_max: libc::RLIM_INFINITY };
        unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &none); }
        s.append_many(&["{\"$\":\"D\",\"at\":4}"]).unwrap();
        assert_eq!(s.len(), 3);
        let again = Store::open(&p).unwrap();
        assert_eq!(again.len(), 3, "the reopened log holds A, B, D");
        assert_eq!((again.bad, again.torn_bytes), (0, 0), "no bad line, no fragment");
        assert_eq!(again.get(2).unwrap(), "{\"$\":\"D\",\"at\":4}", "the acknowledged write is whole");
    }

    fn synth_log_bytes(n: usize) -> Vec<u8> {
        let mut raw = Vec::new();
        for i in 0..n {
            if i == 17 || i == 143 {
                raw.extend_from_slice(b"not-valid-json-line\n");
            }
            let payload = "abcdefghij".repeat((i % 7) + 3);
            let line = format!(
                "{{\"$\":\"MessagePosted\",\"thread\":\"t{}\",\"msg\":\"m{i}\",\"role\":\"user\",\"text\":\"body-{i}-{payload}-日本語\",\"at\":{i}}}\n",
                i % 5
            );
            raw.extend_from_slice(line.as_bytes());
        }
        raw
    }

    fn small_cfg() -> CompactConfig {
        CompactConfig {
            trigger_bytes: 8 * 1024,
            hot_target_bytes: 4 * 1024,
            segment_bytes: 6 * 1024,
            frame_bytes: 2 * 1024,
            min_archive_bytes: 2 * 1024,
            first_wait_secs: 0,
        }
    }

    const DAY: u64 = 86400;
    const UP: std::time::Duration = archive::FIRST_UP;
    /// `small_cfg` with the wait a home without an archive has.
    fn waiting_cfg() -> CompactConfig { CompactConfig { first_wait_secs: archive::DEFAULT_FIRST_WAIT_SECS, ..small_cfg() } }

    #[test]
    fn a_home_from_before_archives_keeps_its_whole_log_for_a_week() {
        let d = tmp_dir("first-wait"); let p = d.join("events.jsonl"); let now = 1_800_000_000;
        let orig = synth_log_bytes(250); std::fs::write(&p, &orig).unwrap();
        // the update: no archive, at the first round, at every later one and after a restart; the wait goes on through a thrown-away `ckpt/`
        let s = Store::open(&p).unwrap(); let whole = s.all(); s.save_index().unwrap();
        for at in [now, now + 120, now + 3 * DAY] { assert!(!s.compact_due(&waiting_cfg(), at, UP).unwrap().compacted); }
        s.append("{\"$\":\"X\",\"at\":9}").unwrap(); drop(s);
        std::fs::remove_dir_all(crate::ckpt::dir(&p)).unwrap();
        let s = Store::open(&p).unwrap(); assert!(!s.compact_due(&waiting_cfg(), now + 7 * DAY - 1, UP).unwrap().compacted); drop(s);
        // going back: a hub that reads `events.jsonl` alone finds every line it wrote, and what was added since
        assert!(!archive::archive_dir(&p).exists()); assert!(std::fs::read(&p).unwrap().starts_with(&orig));
        std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"{\"$\":\"Old\",\"at\":10}\n").unwrap();
        // and forward again, a week gone by: archived, with every line of both
        let s = Store::open(&p).unwrap(); assert!(s.compact_due(&waiting_cfg(), now + 8 * DAY, UP).unwrap().compacted);
        let now_has = s.all(); assert_eq!(now_has.len(), whole.len() + 2); assert!(now_has.starts_with(&whole)); assert!(now_has.last().unwrap().contains("Old"));
    }
    #[test]
    fn a_home_with_an_archive_does_not_wait() {
        let d = tmp_dir("first-had"); let p = d.join("events.jsonl"); std::fs::write(&p, synth_log_bytes(250)).unwrap();
        let s = Store::open(&p).unwrap(); assert!(s.compact(&small_cfg()).unwrap().compacted);
        for i in 0..200 { s.append(&format!("{{\"$\":\"X\",\"text\":\"{}\",\"at\":{i}}}", "y".repeat(80))).unwrap(); }
        let s = { drop(s); Store::open(&p).unwrap() };
        assert!(s.compact_due(&waiting_cfg(), 1_800_000_000, std::time::Duration::from_secs(10)).unwrap().compacted); assert!(!d.join(archive::SINCE_FILE).exists(), "nothing to note");
    }
    #[test]
    fn a_first_archive_is_never_made_in_a_hubs_first_minutes() {
        let sec = std::time::Duration::from_secs; let now = 1_800_000_000;
        let d = tmp_dir("first-up"); let p = d.join("events.jsonl"); let orig = synth_log_bytes(250); std::fs::write(&p, &orig).unwrap();
        // updated and gone back more than a week ago; now the second update
        for note in ["over".to_string(), (now - 8 * DAY).to_string()] {
            std::fs::write(d.join(archive::SINCE_FILE), &note).unwrap();
            let s = Store::open(&p).unwrap();
            for up in [10, 30, 599] { assert!(!s.compact_due(&waiting_cfg(), now, sec(up)).unwrap().compacted, "{note}, {up} s"); }
            drop(s); assert!(!archive::archive_dir(&p).exists()); assert_eq!(std::fs::read(&p).unwrap(), orig, "{note}: going back shows everything");
        }
        let s = Store::open(&p).unwrap(); assert!(s.compact_due(&waiting_cfg(), now, UP).unwrap().compacted, "ten minutes on");
        // a home with an archive has no such wait
        for i in 0..200 { s.append(&format!("{{\"$\":\"X\",\"text\":\"{}\",\"at\":{i}}}", "y".repeat(80))).unwrap(); }
        let s = { drop(s); Store::open(&p).unwrap() }; assert!(s.compact_due(&waiting_cfg(), now, sec(10)).unwrap().compacted);
    }
    #[test]
    fn a_small_new_home_has_waited_by_the_time_it_is_big() {
        let d = tmp_dir("first-new"); let p = d.join("events.jsonl"); let s = Store::open(&p).unwrap(); let now = 1_800_000_000;
        s.append("{\"$\":\"X\",\"at\":1}").unwrap();
        for day in 0..=8 { assert!(!s.compact_due(&waiting_cfg(), now + day * DAY, UP).unwrap().compacted, "too small"); }
        for i in 0..200 { s.append(&format!("{{\"$\":\"X\",\"text\":\"{}\",\"at\":{i}}}", "y".repeat(80))).unwrap(); }
        assert!(s.compact_due(&waiting_cfg(), now + 400 * DAY, UP).unwrap().compacted, "the first round that finds it big");
    }

    #[cfg(unix)]
    #[test]
    fn r152_compaction_preserves_the_existing_log_mode() {
        use std::os::unix::fs::PermissionsExt;
        for mode in [0o600, 0o640, 0o644] {
            let d = tmp_dir("compact-mode");
            let p = d.join("events.jsonl");
            std::fs::write(&p, synth_log_bytes(250)).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            let store = Store::open(&p).unwrap();
            assert!(store.compact(&small_cfg()).unwrap().compacted);
            assert_eq!(p.metadata().unwrap().permissions().mode() & 0o777, mode);
            let dir = archive::archive_dir(&p);
            let read = mode & 0o044;
            assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700 | read | (read >> 2));
            for name in [archive::MANIFEST_FILE.to_owned(), archive::seg_filename(1), archive::idx_filename(1)] {
                assert_eq!(dir.join(&name).metadata().unwrap().permissions().mode() & 0o777, mode, "{name}");
            }
        }
    }

    #[test]
    fn compact_roundtrip_byte_parity_checkpoints_and_quarantine() {
        let d = tmp_dir("compact-rt");
        let p = d.join("events.jsonl");
        let orig_bytes = synth_log_bytes(250);
        std::fs::write(&p, &orig_bytes).unwrap();

        let s = Store::open(&p).unwrap();
        let before_all = s.all();
        let before_len = s.len();
        let before_bad = s.bad;
        let before_fp = crate::ckpt::fingerprint(&s, before_len);
        assert_eq!(before_len, 250);
        assert_eq!(before_bad, 2);

        // Quarantine one line that will be archived and one that will remain hot.
        s.quarantine(10, &before_all[10]);
        s.quarantine(245, &before_all[245]);

        let rep = s.compact(&small_cfg()).unwrap();
        assert!(rep.compacted);
        assert!(rep.segments_written >= 2, "expected multiple segments, got {}", rep.segments_written);
        assert!(rep.hot_bytes_after <= small_cfg().hot_target_bytes);
        assert!(rep.zst_bytes_written < rep.raw_bytes_archived, "zstd must compress");
        assert_eq!(s.len(), before_len, "global line count invariant");
        assert_eq!(crate::ckpt::fingerprint(&s, before_len), before_fp, "checkpoint fingerprint invariant");

        // Verify exact byte-for-byte parity of concatenated zstd segments + active events.jsonl!
        let arch_dir = archive::archive_dir(&p);
        let manifest: archive::Manifest =
            serde_json::from_slice(&std::fs::read(arch_dir.join(archive::MANIFEST_FILE)).unwrap()).unwrap();
        let mut reconstructed = Vec::new();
        for seg in &manifest.segments {
            let zbytes = std::fs::read(arch_dir.join(&seg.file)).unwrap();
            let mut cur = std::io::Cursor::new(&zbytes[..]);
            while (cur.position() as usize) < zbytes.len() {
                let mut dec = ruzstd::decoding::StreamingDecoder::new(&mut cur).unwrap();
                use std::io::Read;
                dec.read_to_end(&mut reconstructed).unwrap();
            }
        }
        reconstructed.extend_from_slice(&std::fs::read(&p).unwrap());
        assert_eq!(reconstructed, orig_bytes, "zstdcat(segments) + events.jsonl must equal original bytes");
        // If system `zstd` CLI is present, also prove standard external zstd -dc compatibility.
        if let Ok(out) = std::process::Command::new("zstd")
            .arg("-dc")
            .args(manifest.segments.iter().map(|s| arch_dir.join(&s.file)))
            .output()
        {
            if out.status.success() {
                let mut ext = out.stdout;
                ext.extend_from_slice(&std::fs::read(&p).unwrap());
                assert_eq!(ext, orig_bytes, "external zstd -dc + events.jsonl must equal original bytes");
            }
        }

        // Verify live reads (get, get_many, range, for_each_chunk) across archive + hot tail + quarantine.
        assert_eq!(s.get(10).unwrap(), QUARANTINED);
        assert_eq!(s.get(245).unwrap(), QUARANTINED);
        assert_eq!(s.get(0).unwrap(), before_all[0]);
        assert_eq!(s.get(before_len - 1).unwrap(), before_all[before_len - 1]);
        let picks = vec![before_len - 1, 0, 10, 100, 245, 50, 200];
        let got_many = s.get_many(&picks).unwrap();
        for (pos, &idx) in picks.iter().enumerate() {
            let expect = if idx == 10 || idx == 245 { QUARANTINED } else { before_all[idx].as_str() };
            assert_eq!(got_many[pos], expect, "get_many mismatch at {idx}");
        }
        let mut streamed = Vec::new();
        s.for_each_chunk(0, before_len, 37, |_start, chunk| {
            streamed.extend_from_slice(chunk);
            Ok(())
        }).unwrap();
        assert_eq!(streamed.len(), before_len);
        for i in 0..before_len {
            let expect = if i == 10 || i == 245 { QUARANTINED } else { before_all[i].as_str() };
            assert_eq!(streamed[i], expect, "stream mismatch at {i}");
        }

        // Reopen from disk and verify parity + bad count + index.bin archive binding.
        let again = Store::open(&p).unwrap();
        assert_eq!(again.len(), before_len);
        assert_eq!(again.bad, before_bad);
        assert_eq!(again.all(), streamed);
        assert_eq!(crate::ckpt::fingerprint(&again, before_len), before_fp);

        // Append more lines and run a second rolling compaction.
        for i in 250..450 {
            again.append(&format!("{{\"$\":\"MessagePosted\",\"thread\":\"t0\",\"msg\":\"m{i}\",\"text\":\"extra-{i}-zzzzzzzzzzzzzzzzzz\",\"at\":{i}}}")).unwrap();
        }
        let expected_after = again.all();
        let rep2 = again.compact(&small_cfg()).unwrap();
        assert!(rep2.compacted);
        assert!(rep2.hot_bytes_after <= small_cfg().hot_target_bytes);
        let reopened2 = Store::open(&p).unwrap();
        assert_eq!(reopened2.len(), 450);
        assert_eq!(reopened2.all(), expected_after);
    }

    #[cfg(unix)]
    fn unreadable_at_start(name: &str, lookup: bool) {
        use std::os::unix::fs::{symlink, PermissionsExt};
        if !lookup && unsafe { libc::geteuid() } == 0 { return } // root can read mode 000
        let d = tmp_dir("compact-access");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(180)).unwrap();
        let s = Store::open(&p).unwrap();
        let expected = s.all();
        let dir = archive::archive_dir(&p);
        if name == archive::MANIFEST_FILE {
            assert!(s.compact(&small_cfg()).unwrap().compacted);
        } else {
            assert!(s.compact_with_fault(&small_cfg(), Some(archive::CrashPoint::AfterHotSwapBeforeManifestSwap)).is_err());
        }
        drop(s);
        let target = if name == archive::ARCHIVE_DIR { dir.clone() } else { dir.join(name) };
        let before = tree(&d);
        let saved = d.join("saved");
        if lookup {
            std::fs::rename(&target, &saved).unwrap();
            symlink(&target, &target).unwrap();
        } else {
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0)).unwrap();
            assert_eq!(std::fs::read(&target).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        }
        let attempt = Store::open(&p);
        eprintln!("C111 {name} lookup={lookup} opened={:?} exit={:?}", attempt.as_ref().ok().map(Store::len), attempt.as_ref().err().map(crate::exit_code));
        if lookup {
            let _ = std::fs::remove_file(&target);
            std::fs::rename(&saved, &target).unwrap();
        } else if target.exists() {
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let err = attempt.err().expect("startup must refuse an unreadable archive");
        assert!(format!("{err:#}").contains(name), "{err:#}");
        assert_eq!(crate::exit_code(&err), crate::guard::EXIT_MACHINE);
        assert_eq!(tree(&d), before, "recovery must leave the files intact");
        for _ in 0..2 { assert_eq!(Store::open(&p).unwrap().all(), expected); }
    }

    #[cfg(unix)]
    #[test] fn pending111_unreadable_marker() { unreadable_at_start(archive::COMMIT_PENDING, false) }
    #[cfg(unix)]
    #[test] fn pending111_unreadable_next() { unreadable_at_start(archive::MANIFEST_NEXT, false) }
    #[cfg(unix)]
    #[test] fn pending111_unreadable_manifest() { unreadable_at_start(archive::MANIFEST_FILE, false) }
    #[cfg(unix)]
    #[test] fn pending111_lookup() {
        for name in [archive::MANIFEST_FILE, archive::COMMIT_PENDING, archive::MANIFEST_NEXT, archive::ARCHIVE_DIR] {
            unreadable_at_start(name, true);
        }
    }

    #[cfg(unix)]
    fn cleanup_denied(point: archive::CrashPoint, retry_live: bool) {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 { return } // needs real permission denials
        let d = tmp_dir("compact-denied");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(180)).unwrap();
        let s = Store::open(&p).unwrap();
        let mut expected = s.all();
        let dir = archive::archive_dir(&p);
        let mut cfg = small_cfg();
        if point == archive::CrashPoint::DenyArchive { cfg.hot_target_bytes = 0; }
        let result = s.compact_with_fault(&cfg, Some(point));
        assert_eq!(s.all(), expected, "read while cleanup is still denied");
        let extra = r#"{"$":"X","at":1000}"#;
        let append = s.append(extra);
        let staged = std::fs::read(dir.join(archive::MANIFEST_NEXT)).unwrap();
        let temp = p.with_file_name(format!("events.jsonl.compact.tmp.{}", std::process::id()));
        let preserved = temp.exists() && dir.join(archive::COMMIT_PENDING).exists();
        let refused = !retry_live || s.compact(&small_cfg()).is_err();
        assert_eq!(s.all(), expected, "read after a refused retry");
        for folder in [p.parent().unwrap(), dir.as_path()] {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert!(result.is_err());
        assert!(append.is_err(), "cannot save until the pending marker is disarmed");
        assert_eq!(s.all(), expected);
        if retry_live {
            assert!(refused);
            assert_eq!(std::fs::read(dir.join(archive::MANIFEST_NEXT)).unwrap(), staged);
            assert!(s.compact(&small_cfg()).unwrap().compacted);
            s.append(extra).unwrap();
            expected.push(extra.into());
        }
        drop(s);
        for _ in 0..2 {
            let again = Store::open(&p).unwrap();
            eprintln!("C111 {point:?} retry={retry_live} kept={preserved} append={append:?} expected={} got={}", expected.len(), again.len());
            assert_eq!(again.len(), expected.len());
            assert_eq!(again.all(), expected);
        }
        assert!(preserved);
    }

    #[cfg(unix)]
    #[test] fn pending111_both_directories_denied() { cleanup_denied(archive::CrashPoint::DenyBoth, false); }
    #[cfg(unix)]
    #[test] fn pending111_only_archive_denied() { cleanup_denied(archive::CrashPoint::DenyArchive, false); }
    #[cfg(unix)]
    #[test] fn pending111_repeat_compaction() { cleanup_denied(archive::CrashPoint::DenyArchive, true); }

    #[test]
    fn pending111_short_original_uses_only_a_verified_staged_pair() {
        for intact in [true, false] {
            let d = tmp_dir("compact-short");
            let p = d.join("events.jsonl");
            let original = synth_log_bytes(180);
            std::fs::write(&p, &original).unwrap();
            let s = Store::open(&p).unwrap();
            let mut expected = s.all();
            assert_eq!(expected.len(), 180);
            assert!(s.compact_with_fault(&small_cfg(), Some(archive::CrashPoint::AfterPendingBeforeHotSwap)).is_err());
            drop(s);
            let short = &original[..original.len() - 37];
            OpenOptions::new().write(true).open(&p).unwrap().set_len(short.len() as u64).unwrap();
            if !intact {
                std::fs::write(archive::archive_dir(&p).join(archive::MANIFEST_NEXT), b"broken").unwrap();
                expected.pop(); // the last message in the original is incomplete
            }
            for _ in 0..2 {
                let again = Store::open(&p).unwrap();
                assert_eq!(again.archived_lines() > 0, intact);
                assert_eq!(again.all(), expected);
                if !intact { assert_eq!(std::fs::read(&p).unwrap(), short); }
            }
        }
    }

    #[test]
    fn pending111_older_writer_appended_after_abandoned_swap() {
        let d = tmp_dir("compact-newer");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(180)).unwrap();
        let s = Store::open(&p).unwrap();
        let mut expected = s.all();
        assert!(s.compact_with_fault(&small_cfg(), Some(archive::CrashPoint::AfterPendingBeforeHotSwap)).is_err());
        let extra = r#"{"$":"X","at":1000}"#;
        s.append(extra).unwrap();
        expected.push(extra.into());
        drop(s);
        for _ in 0..2 {
            let again = Store::open(&p).unwrap();
            assert_eq!(again.len(), expected.len());
            assert_eq!(again.all(), expected);
        }
    }

    #[test]
    fn pending111_post_swap_growth_keeps_the_new_archive() {
        let d = tmp_dir("compact-postswap");
        let p = d.join("events.jsonl");
        let original = synth_log_bytes(180);
        std::fs::write(&p, &original).unwrap();
        let s = Store::open(&p).unwrap();
        let mut expected = s.all();
        assert!(s.compact_with_fault(&small_cfg(), Some(archive::CrashPoint::AfterHotSwapBeforeManifestSwap)).is_err());
        drop(s);
        let extra = format!(r#"{{"$":"X","text":"{}"}}"#, "x".repeat(original.len()));
        writeln!(OpenOptions::new().append(true).open(&p).unwrap(), "{extra}").unwrap();
        expected.push(extra);
        for _ in 0..2 { assert_eq!(Store::open(&p).unwrap().all(), expected); }
    }

    #[test]
    fn pending111_existing_reader_and_index_across_b_retry() {
        let d = tmp_dir("compact-held-reader");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(500)).unwrap();
        let s = Store::open(&p).unwrap();
        let mut expected = s.all();
        s.save_index().unwrap();
        let old = beside(&p).unwrap();
        let mut cfg = small_cfg();
        cfg.hot_target_bytes = 0;
        assert!(s.compact_with_fault(&cfg,Some(archive::CrashPoint::AfterHotSwapBeforeManifestSwap)).is_err());
        assert_eq!(s.archived_lines(),expected.len());
        assert_eq!(s.save_index().unwrap(),0);
        assert_eq!(s.all(),expected);
        assert!(beside(&p).is_err());
        let extra = r#"{"$":"X","at":1000}"#;
        s.append(extra).unwrap();
        assert_eq!(old.all(),expected);
        expected.push(extra.to_string());
        assert_eq!(s.all(),expected);
        s.save_index().unwrap();
        drop(s);
        for _ in 0..2 { assert_eq!(Store::open(&p).unwrap().all(),expected); }
    }

    #[test]
    fn compact_keeps_serving_after_a_cutover_error() {
        use archive::CrashPoint::*;
        let mut failed = vec![];
        for point in [FailStepARename, AfterHotSwapBeforeManifestSwap, AfterManifestSwapBeforePendingRemove, FailReopen] {
            let d = tmp_dir("compact-live");
            let p = d.join("events.jsonl");
            std::fs::write(&p, synth_log_bytes(180)).unwrap();
            let s = Store::open(&p).unwrap();
            let mut expected = s.all();
            let old_bytes = std::fs::metadata(&p).unwrap().len();
            assert!(s.compact_with_fault(&small_cfg(), Some(point)).is_err());
            let swapped = std::fs::metadata(&p).unwrap().len() < old_bytes;
            assert_eq!(swapped, point != FailStepARename);
            let live = s.range(0, expected.len()).is_ok_and(|rows| rows == expected);
            let mut accepted = 0;
            for i in 0..2 {
                let extra = format!(r#"{{"$":"X","at":{},"text":"{}"}}"#, 900+i, "x".repeat(5000));
                match s.append_many(&[&extra]) {
                    Ok(start) => { assert_eq!(start, expected.len()); expected.push(extra); accepted += 1; }
                    Err(e) => eprintln!("C46 {point:?} append {i} failed: {e}"),
                }
            }
            let seam = s.range(0, expected.len()).is_ok_and(|rows| rows == expected);
            if accepted == 2 {
                assert!(s.compact(&small_cfg()).unwrap().compacted);
                assert_eq!(s.all(), expected);
            }
            drop(s);
            let again = Store::open(&p).unwrap();
            let restart = again.all() == expected;
            eprintln!("C46 {point:?} swapped={swapped} live={live} accepted={accepted} seam={seam} restart={restart} lines={}", again.len());
            assert!(restart);
            if !live || accepted != 2 || !seam { failed.push(point); }
        }
        assert!(failed.is_empty(), "live store failed after {failed:?}");
    }

    #[test]
    fn compact_retries_the_same_manifest_before_another_compaction() {
        let d = tmp_dir("compact-busy");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(180)).unwrap();
        let s = Store::open(&p).unwrap();
        let mut expected = s.all();
        let dir = archive::archive_dir(&p);
        let obstacle = dir.join(archive::MANIFEST_FILE);
        // A real rename failure, still there at the next append and the next compaction.
        std::fs::create_dir_all(&obstacle).unwrap();
        assert!(s.compact(&small_cfg()).is_err());
        let staged = || std::fs::read(dir.join(archive::MANIFEST_NEXT)).unwrap();
        let first = staged();
        let cut = s.archived_lines();
        assert!(cut > 0 && cut < expected.len());
        assert_eq!(s.range(cut - 1, cut + 1).unwrap(), expected[cut - 1..cut + 1]);
        let extra = r#"{"$":"X","at":900}"#;
        assert!(s.append(extra).is_err());
        assert!(s.compact(&small_cut()).is_err());
        assert_eq!(staged(), first);
        assert_eq!(s.all(), expected);
        std::fs::remove_dir(&obstacle).unwrap();
        assert!(s.compact(&small_cut()).unwrap().compacted);
        assert!(s.archived_lines() > cut);
        s.append(extra).unwrap();
        expected.push(extra.into());
        assert_eq!(s.all(), expected);
        drop(s);
        assert_eq!(Store::open(&p).unwrap().all(), expected);
    }

    #[test]
    fn compact_crash_recovery_at_every_point() {
        let crashes = [
            archive::CrashPoint::AfterSegmentsBeforePending,
            archive::CrashPoint::AfterPendingBeforeHotSwap,
            archive::CrashPoint::AfterHotSwapBeforeManifestSwap,
            archive::CrashPoint::AfterManifestSwapBeforePendingRemove,
            archive::CrashPoint::FailReopen,
        ];
        for (k, cp) in crashes.iter().enumerate() {
            let d = tmp_dir(&format!("compact-crash-{k}"));
            let p = d.join("events.jsonl");
            std::fs::write(&p, synth_log_bytes(180)).unwrap();
            let s = Store::open(&p).unwrap();
            let expected = s.all();
            let expected_bad = s.bad;
            assert!(s.compact_with_fault(&small_cfg(), Some(*cp)).is_err());
            drop(s);

            let recovered = Store::open(&p).unwrap();
            assert_eq!(recovered.len(), expected.len(), "len mismatch after {cp:?}");
            assert_eq!(recovered.bad, expected_bad, "bad mismatch after {cp:?}");
            assert_eq!(recovered.all(), expected, "content mismatch after {cp:?}");
            assert!(
                !archive::archive_dir(&p).join(archive::COMMIT_PENDING).exists(),
                "commit.pending must be cleaned after recovery for {cp:?}"
            );
        }

        // Also test torn commit.pending (corrupt JSON before Step A).
        let d = tmp_dir("compact-torn-pending");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(120)).unwrap();
        let s = Store::open(&p).unwrap();
        let expected = s.all();
        drop(s);
        let adir = archive::archive_dir(&p);
        std::fs::create_dir_all(&adir).unwrap();
        std::fs::write(adir.join(archive::COMMIT_PENDING), b"{\"v\":1,\"hot_tmp\":\"torn").unwrap();
        let recovered = Store::open(&p).unwrap();
        assert_eq!(recovered.all(), expected);
        assert!(!adir.join(archive::COMMIT_PENDING).exists());
    }

    #[test]
    fn compact_rebuilds_missing_or_corrupt_idx() {
        let d = tmp_dir("compact-rebuild-idx");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(200)).unwrap();
        let s = Store::open(&p).unwrap();
        let expected = s.all();
        let rep = s.compact(&small_cfg()).unwrap();
        assert!(rep.compacted && rep.segments_written >= 2);
        drop(s);

        let adir = archive::archive_dir(&p);
        // Delete seg-000001.idx and corrupt seg-000002.idx.
        std::fs::remove_file(adir.join("seg-000001.idx")).unwrap();
        let idx2 = adir.join("seg-000002.idx");
        let mut b = std::fs::read(&idx2).unwrap();
        let n = b.len();
        b[n - 12] ^= 0xff;
        std::fs::write(&idx2, b).unwrap();

        let rebuilt = Store::open(&p).unwrap();
        assert_eq!(rebuilt.all(), expected);
        assert!(adir.join("seg-000001.idx").exists());
    }

    #[test]
    fn compact_concurrent_readers_and_writers() {
        let d = tmp_dir("compact-conc");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(220)).unwrap();
        let s = Store::open(&p).unwrap();

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut readers = Vec::new();
        for r in 0..4 {
            let st = s.clone();
            let flag = stop.clone();
            readers.push(std::thread::spawn(move || {
                let mut iter = 0usize;
                while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                    let n = st.len();
                    if n > 0 {
                        let i = (iter * 17 + r * 31) % n;
                        let line = st.get(i).unwrap();
                        assert!(line.starts_with('{'), "corrupt read at {i}: {line}");
                        let a = i.saturating_sub(5);
                        let b = (i + 5).min(n);
                        let rng = st.range(a, b).unwrap();
                        assert_eq!(rng.len(), b - a);
                    }
                    iter += 1;
                }
            }));
        }

        let writer_store = s.clone();
        let writer = std::thread::spawn(move || {
            for i in 220..420 {
                writer_store
                    .append(&format!(
                        "{{\"$\":\"MessagePosted\",\"thread\":\"tc\",\"msg\":\"mw{i}\",\"text\":\"live-write-{i}-yyyyyyyyyyyyyy\",\"at\":{i}}}"
                    ))
                    .unwrap();
            }
        });

        for _ in 0..3 {
            let _ = s.compact(&small_cfg()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        writer.join().unwrap();
        let _ = s.compact(&small_cfg()).unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for h in readers {
            h.join().unwrap();
        }

        let live_all = s.all();
        assert_eq!(live_all.len(), 420);
        let reopened = Store::open(&p).unwrap();
        assert_eq!(reopened.all(), live_all);
    }

    #[test]
    fn compact_skips_torn_tail_and_resumes_after_close() {
        let d = tmp_dir("compact-torn");
        let p = d.join("events.jsonl");
        let mut raw = synth_log_bytes(150);
        raw.extend_from_slice(b"{\"$\":\"Torn\",\"a");
        std::fs::write(&p, &raw).unwrap();

        let s = Store::open(&p).unwrap();
        assert!(s.torn_bytes > 0);
        let r1 = s.compact(&small_cfg()).unwrap();
        assert!(!r1.compacted, "must not compact while torn tail is open");

        s.append("{\"$\":\"AfterTorn\",\"at\":999}").unwrap();
        let expected = s.all();
        let r2 = s.compact(&small_cfg()).unwrap();
        assert!(r2.compacted, "compaction resumes once torn tail is closed");
        let reopened = Store::open(&p).unwrap();
        assert_eq!(reopened.all(), expected);
    }

    #[test]
    fn compact_index_bin_archive_generation_binding() {
        let d = tmp_dir("compact-idx-gen");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(160)).unwrap();
        let s = Store::open(&p).unwrap();
        let expected = s.all();
        assert_eq!(s.save_index().unwrap(), 160);
        let rep = s.compact(&small_cfg()).unwrap();
        assert!(rep.compacted);
        let ix = crate::ckpt::dir(&p).join("index.bin");
        let hdr_line = String::from_utf8_lossy(&std::fs::read(&ix).unwrap()).lines().next().unwrap().to_string();
        let h: serde_json::Value = serde_json::from_str(&hdr_line).unwrap();
        assert_eq!(h["archived_lines"].as_u64().unwrap() as usize, rep.lines_archived);
        assert_eq!(h["lines"].as_u64().unwrap() as usize, 160 - rep.lines_archived);

        // Tamper archived_lines in index.bin header: load_index must reject it and rescan cleanly.
        let mut raw_ix = std::fs::read(&ix).unwrap();
        let nl = raw_ix.iter().position(|&b| b == b'\n').unwrap();
        let mut bad_h = h.clone();
        bad_h["archived_lines"] = serde_json::json!(rep.lines_archived + 99);
        let mut tampered = serde_json::to_vec(&bad_h).unwrap();
        tampered.push(b'\n');
        tampered.extend_from_slice(&raw_ix[nl + 1..]);
        raw_ix = tampered;
        std::fs::write(&ix, &raw_ix).unwrap();
        assert!(Store::load_index(&p, rep.lines_archived).is_none(), "mismatched archived_lines must be rejected");
        let reopened = Store::open(&p).unwrap();
        assert_eq!(reopened.all(), expected);
    }

    #[test]
    fn compact_step_a_rename_error_leaves_store_healthy() {
        let d = tmp_dir("compact-step-a-err");
        let p = d.join("events.jsonl");
        std::fs::write(&p, synth_log_bytes(160)).unwrap();
        let s = Store::open(&p).unwrap();
        let before = s.all();
        assert!(s.compact_with_fault(&small_cfg(), Some(archive::CrashPoint::FailStepARename)).is_err());

        // Store must remain 100% readable AND writable after a failed Step A rename!
        assert_eq!(s.all(), before);
        let extra = "{\"$\":\"MessagePosted\",\"thread\":\"t0\",\"msg\":\"after-err\",\"text\":\"still-writable\",\"at\":999}";
        s.append(extra).unwrap();
        assert_eq!(s.len(), before.len() + 1);
        assert_eq!(s.get(before.len()).unwrap(), extra);
        assert!(!archive::archive_dir(&p).join(archive::COMMIT_PENDING).exists());

        // Subsequent compaction succeeds cleanly.
        let rep = s.compact(&small_cfg()).unwrap();
        assert!(rep.compacted);
        let reopened = Store::open(&p).unwrap();
        assert_eq!(reopened.len(), before.len() + 1);
        assert_eq!(reopened.get(before.len()).unwrap(), extra);
    }

    #[test]
    fn get_many_coalesced_disk_idx_scattered_duplicates_mixed_and_held() {
        let d = tmp_dir("get-many-coalesced");
        let p = d.join("events.jsonl");
        // Write 2,000 lines and compact oldest prefix into archive, then append 1,500 hot lines
        // and save disk index, then append 100 more lines (tail + recent) so all 4 storage tiers
        // are populated with plenty of room for cross-cluster gaps (>512).
        std::fs::write(&p, synth_log_bytes(2000)).unwrap();
        let s = Store::open(&p).unwrap();
        let rep = s.compact(&small_cfg()).unwrap();
        assert!(rep.compacted && rep.lines_archived > 0);
        let arch_n = s.archived_lines();
        // one write a batch: a flush for each of the 1,600 lines was most of the time this test took
        let append = |r: std::ops::Range<usize>, what: &str| {
            let lines: Vec<String> = r.map(|i| format!("{{\"$\":\"MessagePosted\",\"thread\":\"t{}\",\"msg\":\"m{i}\",\"text\":\"{what}-line-{i}\",\"at\":{i}}}", i % 7)).collect();
            s.append_many(&lines.iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
        };
        append(2000..3500, "disk");
        assert_eq!(s.save_index().unwrap(), 3500);
        // Append 100 more lines (first 36 in tail outside recent, last 64 in recent).
        append(3500..3600, "tail");
        // Quarantine one archived, one disk-indexed, and one tail line.
        let q_arch = arch_n / 2;
        let q_disk = arch_n + 50;
        let q_tail = 3510;
        s.quarantine(q_arch, "bad-arch");
        s.quarantine(q_disk, "bad-disk");
        s.quarantine(q_tail, "bad-tail");

        let expected_all = s.all();
        assert_eq!(expected_all.len(), 3600);

        // Scattered, descending, duplicates, cross-cluster gaps (>512), and mixed tiers.
        let req = vec![
            3599, 3505, q_tail, arch_n + 1200, arch_n + 10, arch_n + 25,
            arch_n + 10, // duplicate disk line
            arch_n + 1201, arch_n + 1199, // descending near 1200
            q_disk,
            arch_n.saturating_sub(1), 0, q_arch,
            arch_n + 600, arch_n + 605, // another cluster
            3599, // duplicate recent
            3505, // duplicate tail
        ];
        let got = s.get_many(&req).unwrap();
        assert_eq!(got.len(), req.len());
        for (pos, &idx) in req.iter().enumerate() {
            assert_eq!(got[pos], expected_all[idx], "mismatch at pos={pos} line={idx}");
        }

        // Out-of-bounds must still return `no line {i}` error.
        let err = s.get_many(&[0, 3600, 1]).unwrap_err();
        assert!(err.to_string().contains("no line 3600"), "unexpected error: {err}");
    }

    #[test]
    fn tail_spans_chunk_boundaries_ranges_and_drain() {
        let mut ts = TailSpans::default();
        assert!(ts.is_empty());
        assert_eq!(ts.len(), 0);
        assert!(ts.get(0).is_none());

        let n = TAIL_CHUNK * 3 + 17;
        ts.extend_from_iter((0..n).map(|i| Span(i as u64 * 100, i as u32 + 1)));
        assert_eq!(ts.len(), n);
        assert!(!ts.is_empty());
        assert!(ts.get(n).is_none());

        // Check every boundary index + random spots
        for i in [0, 1, TAIL_CHUNK - 1, TAIL_CHUNK, TAIL_CHUNK + 1, TAIL_CHUNK * 2 - 1, TAIL_CHUNK * 2, n - 1] {
            let Span(o, l) = ts.get(i).unwrap();
            assert_eq!((o, l), (i as u64 * 100, i as u32 + 1));
        }

        // Check push_range across empty, single, intra-chunk, exact-boundary, and multi-chunk spans
        for (a, b) in [
            (0, 0),
            (5, 5),
            (0, 1),
            (TAIL_CHUNK - 1, TAIL_CHUNK + 1),
            (TAIL_CHUNK, TAIL_CHUNK * 2),
            (TAIL_CHUNK - 3, TAIL_CHUNK * 2 + 5),
            (0, n),
            (n - 5, n + 100),
        ] {
            let mut out = Vec::new();
            ts.push_range(a, b, &mut out);
            let exp: Vec<(u64, u32)> = (a..b.min(n)).map(|i| (i as u64 * 100, i as u32 + 1)).collect();
            assert_eq!(out, exp, "range {a}..{b}");
        }

        // Check drain_prefix: 0, partial within chunk, across chunk boundary, all
        ts.drain_prefix(0);
        assert_eq!(ts.len(), n);
        ts.drain_prefix(10);
        assert_eq!(ts.len(), n - 10);
        assert_eq!(ts.get(0).unwrap().pair(), (1000, 11));
        ts.drain_prefix(TAIL_CHUNK + 5);
        assert_eq!(ts.len(), n - 10 - (TAIL_CHUNK + 5));
        let base = 10 + TAIL_CHUNK + 5;
        assert_eq!(ts.get(0).unwrap().pair(), (base as u64 * 100, base as u32 + 1));
        ts.drain_prefix(ts.len());
        assert!(ts.is_empty());

        // Clear
        ts.push(Span(42, 7));
        assert_eq!(ts.len(), 1);
        ts.clear();
        assert!(ts.is_empty());
    }

    #[test]
    #[ignore = "production-scale microbenchmark"]
    fn bench_tail_spans_append_500k() {
        let total = 524_290usize; // crosses 2^19 = 524,288 boundary
        let batch = 4usize;

        let mut flat: Vec<Span> = Vec::new();
        let mut flat_max_ns = 0u128;
        let t0 = std::time::Instant::now();
        let mut i = 0usize;
        while i < total {
            let end = (i + batch).min(total);
            let s = std::time::Instant::now();
            flat.extend((i..end).map(|k| Span(k as u64 * 64, 60)));
            let dt = s.elapsed().as_nanos();
            if dt > flat_max_ns { flat_max_ns = dt; }
            i = end;
        }
        let d_flat = t0.elapsed();

        let mut chunked = TailSpans::default();
        let mut chunked_max_ns = 0u128;
        let t1 = std::time::Instant::now();
        let mut j = 0usize;
        while j < total {
            let end = (j + batch).min(total);
            let s = std::time::Instant::now();
            chunked.extend_from_iter((j..end).map(|k| Span(k as u64 * 64, 60)));
            let dt = s.elapsed().as_nanos();
            if dt > chunked_max_ns { chunked_max_ns = dt; }
            j = end;
        }
        let d_chunked = t1.elapsed();

        assert_eq!(flat.len(), total);
        assert_eq!(chunked.len(), total);
        assert_eq!(flat[total - 1].pair(), chunked.get(total - 1).unwrap().pair());

        eprintln!(
            "BENCH TailSpans append (524k spans, batch=4): flat max_spike={:.2}us (total {:.2}ms) | chunked max_spike={:.2}us (total {:.2}ms) | max_spike_speedup={:.1}x",
            flat_max_ns as f64 / 1e3,
            d_flat.as_secs_f64() * 1e3,
            chunked_max_ns as f64 / 1e3,
            d_chunked.as_secs_f64() * 1e3,
            flat_max_ns as f64 / chunked_max_ns.max(1) as f64,
        );
    }

}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
impl Store {
    pub(crate) fn census(&self, meter: &crate::memory_meter::Run) {
        *self.inner.rows.lock().unwrap() = Default::default();
        meter.sample("without_rows");
        *self.inner.att.lock().unwrap() = Default::default();
        meter.sample("without_attachments");
        let mut index = self.inner.idx.write().unwrap();
        index.tail = Default::default();
        index.recent = Default::default();
        meter.sample("without_log_index");
    }
}
