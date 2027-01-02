//! Start-up checkpoints (docs/STARTUP.md). The hub's folds of the log (the line index, the read model, the policies' state) are
//! deterministic functions of the first N lines, so each is saved with N and a fingerprint of the log at N, in `<home>/ckpt/`. A start
//! loads what is valid and folds only the lines past N; anything missing, torn, from another version or from a different log is
//! ignored and the fold runs over the whole log as before. Files are written beside and renamed, never in place. The guard depends
//! on that: while an update is on probation it holds the files from before it as hard links (native/guard run.rs, `keep_checkpoints`).
use crate::plat::fs::FileExt;
use crate::store::Store;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const VERSION: u64 = 1;
/// One number per fold: a hash of the code it is made of (`fold_inputs.rs`, `build.rs`). `VERSION` says what a checkpoint's file looks like; this says which fold wrote what is in it.
/// A fold that changes reads the same log differently, so its old checkpoint is ignored and the log folded again. No one has to remember to bump anything.
pub mod stamps { include!(concat!(env!("OUT_DIR"), "/fold_stamps.rs")); }

/// The one folder this process keeps checkpoints in instead of the log's own: set by the fold-only mode (prefold.rs) before it opens anything, never in a hub.
pub static ELSEWHERE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// `<home>/ckpt` for a log at `<home>/events.jsonl`.
pub fn dir(events: &Path) -> PathBuf { if let Some(d) = ELSEWHERE.get() { return d.clone() } events.parent().unwrap_or(Path::new(".")).join("ckpt") }

pub fn fnv(bytes: &[u8]) -> u64 { fnv_parts(&[bytes]) }
/// FNV-1a over several slices without concatenating them into a temporary buffer.
pub fn fnv_parts(parts: &[&[u8]]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for bytes in parts {
        for b in *bytes { h ^= *b as u64; h = h.wrapping_mul(0x100000001b3); }
    }
    h
}

/// Written whole beside and renamed over: a reader never sees a half file.
pub fn write_atomic(path: &Path, parts: &[&[u8]]) -> std::io::Result<()> { write_beside(path, parts, false) }
/// `private`: for the owner only (0600), from the first byte on.
fn write_beside(path: &Path, parts: &[&[u8]], private: bool) -> std::io::Result<()> { beside(path, private, |f| { for p in parts { f.write_all(p)?; } Ok(()) }) }
fn beside(path: &Path, private: bool, fill: impl FnOnce(&mut File) -> std::io::Result<()>) -> std::io::Result<()> {
    use crate::plat::fs::OpenOptionsExt;
    if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let r = (|| { let mut o = std::fs::OpenOptions::new(); o.read(true).write(true).create(true).truncate(true);
        if private { let _ = std::fs::remove_file(&tmp); o.create_new(true).mode(0o600); }
        let mut f = o.open(&tmp)?; fill(&mut f)?; drop(f); crate::plat::fs::rename(&tmp, path) })();
    if r.is_err() { let _ = std::fs::remove_file(&tmp); } // a full disk must not fill further with half files
    r
}

/// The log's identity through line `n`: the count, the first line and the last one. An append-only log that still has these is the log
/// the checkpoint was made from.
pub fn fingerprint(store: &Store, n: usize) -> u64 {
    if n == 0 || n > store.len() { return 0 }
    let (a, b) = (store.get(0).unwrap_or_default(), store.get(n - 1).unwrap_or_default());
    fnv(a.as_bytes()) ^ fnv(b.as_bytes()).rotate_left(21) ^ (n as u64).wrapping_mul(0x9e3779b97f4a7c15)
}

pub fn le32(v: &[u8], i: usize) -> u32 { u32::from_le_bytes([v[i], v[i + 1], v[i + 2], v[i + 3]]) }
pub fn le64(v: &[u8], i: usize) -> u64 { u64::from_le_bytes([v[i], v[i + 1], v[i + 2], v[i + 3], v[i + 4], v[i + 5], v[i + 6], v[i + 7]]) }

type SaverFn = Arc<dyn Fn(&Store) + Send + Sync>;
/// The registered savers. A round takes seconds on a large log, so `list` is held only to push or copy: a part that registers during a round (the agents' start) does not
/// wait for it, and its saver is in the next round.
struct Savers { list: std::sync::Mutex<Vec<SaverFn>>, /** held for a whole round: one at a time */ round: std::sync::Mutex<()>, /** how many the last round ran */ ran: std::sync::atomic::AtomicUsize, added: tokio::sync::Notify }
static SAVERS: Savers = Savers::new();
impl Savers {
    const fn new() -> Self { Savers { list: std::sync::Mutex::new(Vec::new()), round: std::sync::Mutex::new(()), ran: std::sync::atomic::AtomicUsize::new(0), added: tokio::sync::Notify::const_new() } }
    fn add(&self, f: SaverFn) { self.list.lock().unwrap().push(f); self.added.notify_one(); }
    fn run(&self, store: &Store) {
        let _one = self.round.lock().unwrap_or_else(|e| e.into_inner());
        let savers = self.list.lock().unwrap().clone();
        self.ran.store(savers.len(), std::sync::atomic::Ordering::Release);
        for f in &savers { f(store) }
    }
    async fn late(&self) { while self.list.lock().unwrap().len() <= self.ran.load(std::sync::atomic::Ordering::Acquire) { self.added.notified().await } }
}
static LAST: std::sync::Mutex<Vec<(String, usize)>> = std::sync::Mutex::new(Vec::new());
/// A fold that keeps its own checkpoint registers how to save it; each round of the task below calls it (it decides itself whether it is due, `due`).
pub fn register(f: impl Fn(&Store) + Send + Sync + 'static) { SAVERS.add(Arc::new(f)); }
/// Returns once there is a saver that the last round did not run.
pub async fn late_saver() { SAVERS.late().await }
/// Whether the fold `name`, now covering `lines`, has moved enough (or was never saved) to write its checkpoint again.
pub fn due(name: &str, lines: usize) -> bool { lines > 0 && LAST.lock().unwrap().iter().find(|(n, _)| n == name).map_or(true, |(_, l)| lines >= *l + 5_000) }
/// The fold `name` covers `lines` in its checkpoint (just loaded or just saved).
pub fn saved(name: &str, lines: usize) { let mut l = LAST.lock().unwrap(); match l.iter_mut().find(|(n, _)| n == name) { Some(e) => e.1 = lines, None => l.push((name.to_string(), lines)) } }

/// A map whose keys are pairs, as a list of (key, value): JSON keys are text.
pub mod pairs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::HashMap;
    pub fn serialize<S: Serializer>(m: &HashMap<(String, String), usize>, s: S) -> Result<S::Ok, S::Error> { m.iter().collect::<Vec<_>>().serialize(s) }
    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<HashMap<(String, String), usize>, D::Error> { Ok(Vec::<((String, String), usize)>::deserialize(d)?.into_iter().collect()) }
}

/// FNV-1a over 8 bytes at a time (one at a time costs eight times as much, and a start reads some 200 MB of these). Every step is one to one, so a change within one word always shows.
/// Seeded with the length, so that is known first; then the bytes come in any pieces.
struct Sum { h: u64, /** the start of a word whose end is in the next piece */ part: [u8; 8], held: usize }
impl Sum {
    fn new(len: u64) -> Sum { Sum { h: 0xcbf29ce484222325u64 ^ len, part: [0; 8], held: 0 } }
    fn word(&mut self, w: u64) { self.h = (self.h ^ w).wrapping_mul(0x100000001b3); self.h ^= self.h >> 32; }
    fn add(&mut self, mut b: &[u8]) {
        if self.held > 0 {
            let n = b.len().min(8 - self.held); self.part[self.held..self.held + n].copy_from_slice(&b[..n]); self.held += n; b = &b[n..];
            if self.held < 8 { return }
            self.word(u64::from_le_bytes(self.part)); self.held = 0;
        }
        let mut c = b.chunks_exact(8); for w in &mut c { self.word(le64(w, 0)); }
        let rest = c.remainder(); self.part[..rest.len()].copy_from_slice(rest); self.held = rest.len();
    }
    fn end(mut self) -> u64 { for b in &self.part[..self.held] { self.h = (self.h ^ *b as u64).wrapping_mul(0x100000001b3); } self.h }
}
fn sum(bytes: &[u8]) -> u64 { let mut s = Sum::new(bytes.len() as u64); s.add(bytes); s.end() }
/// What these files are read and written by: a checkpoint is some 80 MB, and one held whole in memory pushed the hub's other pages to swap.
const PIECE: usize = 256 * 1024;
/// The sum of `len` bytes of `f` from `at` on.
fn sum_of(f: &File, mut at: u64, len: u64, buf: &mut [u8]) -> std::io::Result<u64> {
    let (mut s, end) = (Sum::new(len), at + len);
    while at < end { let n = buf.len().min((end - at) as usize); f.read_exact_at(&mut buf[..n], at)?; s.add(&buf[..n]); at += n as u64; }
    Ok(s.end())
}
/// A JSON checkpoint (an object) on its way to disk: a sum of all of it goes first, as a field, so a build that knows no sum reads the file as before.
pub fn write_summed(path: &Path, json: &[u8]) -> std::io::Result<()> { let rest = json.get(1..).unwrap_or_default(); write_beside(path, &[format!("{{\"sum\":{},", sum(rest)).as_bytes(), rest], false) }
/// `write_summed` of a value's JSON (an object), byte for byte, without the whole of it in memory: what follows the sum goes to the file first, behind room for the longest sum,
/// and is read back for it. A shorter sum (about every second one) leaves a gap, which the rest is then moved over.
pub fn save_summed<T: serde::Serialize>(path: &Path, v: &T, private: bool) -> std::io::Result<()> {
    /// All but the first byte, the object's `{`.
    struct Rest<W> { w: W, first: Option<u8>, n: u64 }
    impl<W: Write> Write for Rest<W> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.write_all(b).map(|()| b.len()) }
        fn write_all(&mut self, mut b: &[u8]) -> std::io::Result<()> {
            if self.first.is_none() { let Some((a, r)) = b.split_first() else { return Ok(()) }; self.first = Some(*a); b = r; }
            self.n += b.len() as u64; self.w.write_all(b)
        }
        fn flush(&mut self) -> std::io::Result<()> { self.w.flush() }
    }
    const ROOM: usize = "{\"sum\":18446744073709551615,".len();
    beside(path, private, |f| {
        f.write_all(&[b' '; ROOM])?;
        let mut out = Rest { w: BufWriter::with_capacity(PIECE, &mut *f), first: None, n: 0 };
        serde_json::to_writer(&mut out, v)?; out.flush()?;
        let (first, len) = (out.first, out.n); drop(out);
        if first != Some(b'{') { return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a checkpoint is a JSON object")) }
        let mut buf = vec![0u8; PIECE];
        let head = format!("{{\"sum\":{},", sum_of(f, ROOM as u64, len, &mut buf)?);
        let (mut from, mut to) = (ROOM as u64, head.len() as u64); let end = from + len;
        if to < from {
            while from < end { let n = buf.len().min((end - from) as usize); f.read_exact_at(&mut buf[..n], from)?; f.write_all_at(&buf[..n], to)?; from += n as u64; to += n as u64; }
            f.set_len(to)?;
        }
        f.write_all_at(head.as_bytes(), 0)
    })
}
/// A whole file's bytes: the file's own pages, which the system drops when it is short of memory instead of swapping them out (Linux and macOS), else a copy.
/// Only for a file that is replaced by a rename and never written in place, as the checkpoints are: one cut short under a reader ends the process.
pub enum Whole { #[cfg(unix)] Map(*const u8, usize), Copy(Vec<u8>) }
// (the pages are private to this value and only ever read)
unsafe impl Send for Whole {}
unsafe impl Sync for Whole {}
impl Whole {
    fn of(f: &File, len: usize) -> std::io::Result<Whole> {
        #[cfg(unix)] if len > 0 {
            use std::os::fd::AsRawFd;
            let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, f.as_raw_fd(), 0) };
            if p != libc::MAP_FAILED { return Ok(Whole::Map(p.cast(), len)) }
        }
        let mut b = vec![0u8; len]; f.read_exact_at(&mut b, 0)?; Ok(Whole::Copy(b))
    }
}
impl std::ops::Deref for Whole {
    type Target = [u8];
    fn deref(&self) -> &[u8] { match self { #[cfg(unix)] Whole::Map(p, n) => unsafe { std::slice::from_raw_parts(*p, *n) }, Whole::Copy(b) => b } }
}
impl Drop for Whole { fn drop(&mut self) { #[cfg(unix)] if let Whole::Map(p, n) = self { unsafe { libc::munmap(*p as *mut libc::c_void, *n); } } } }
/// `write_summed`'s file, when every byte is as it was written. One without a sum is not trusted: every stamp is newer than the sums.
/// The sum is taken through plain reads, so a disk that cannot give a part of it back is an error here and not a fault in the pages.
pub fn read_summed(path: &Path) -> Option<Whole> {
    let f = File::open(path).ok()?; let len = f.metadata().ok()?.len(); let mut buf = vec![0u8; PIECE];
    let k = len.min(32) as usize; f.read_exact_at(&mut buf[..k], 0).ok()?;
    let head = buf[..k].strip_prefix(b"{\"sum\":")?; let n = head.iter().take(21).position(|c| *c == b',')?;
    let said: u64 = std::str::from_utf8(&head[..n]).ok()?.parse().ok()?;
    let at = (k - head.len() + n + 1) as u64;
    if sum_of(&f, at, len - at, &mut buf).ok()? != said { eprintln!("checkpoint: {} is damaged: ignored, the log is folded again", path.display()); return None }
    Whole::of(&f, len as usize).ok()
}

/// A fold saved as JSON with the number of log lines it covers and the log's fingerprint there.
pub fn save_json<T: serde::Serialize>(path: &Path, store: &Store, lines: usize, stamp: u64, v: &T) { save_json_as(path, store, lines, stamp, v, false) }
/// `save_json` for the owner only.
pub fn save_json_private<T: serde::Serialize>(path: &Path, store: &Store, lines: usize, stamp: u64, v: &T) { save_json_as(path, store, lines, stamp, v, true) }
fn save_json_as<T: serde::Serialize>(path: &Path, store: &Store, lines: usize, stamp: u64, v: &T, private: bool) {
    #[derive(serde::Serialize)] struct Snap<'a, T> { v: u64, stamp: u64, lines: usize, fp: u64, data: &'a T }
    let r = save_summed(path, &Snap { v: VERSION, stamp, lines, fp: fingerprint(store, lines), data: v }, private);
    if let Err(e) = r { eprintln!("checkpoint: {} not saved: {e}", path.display()) }
}
/// `save_json`'s file, when it is of this log: the value, which `lines_of` says covers that many lines.
pub fn load_json<T: serde::de::DeserializeOwned>(path: &Path, store: &Store, stamp: u64, lines_of: impl Fn(&T) -> usize) -> Option<T> {
    #[derive(serde::Deserialize)] struct Snap<T> { v: u64, #[serde(default)] stamp: u64, lines: usize, fp: u64, data: T }
    let snap: Snap<T> = serde_json::from_slice(&read_summed(path)?).ok()?;
    if snap.v != VERSION || snap.stamp != stamp || snap.lines > store.len() || snap.fp != fingerprint(store, snap.lines) || lines_of(&snap.data) != snap.lines { return None }
    Some(snap.data)
}

/// `BACKPLANE_CKPT_CHECK=1`: after a checkpoint loads, the whole log is folded the old way as well and the two are compared (the differing part is named in the log).
/// For proving a checkpoint on a real log; it costs what the old start cost, so it is off.
pub fn check_on() -> bool { std::env::var("BACKPLANE_CKPT_CHECK").map_or(false, |v| v == "1") }
/// Sets serialize in hash order: every array is sorted (by its text) before two values are compared.
fn sorted(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Array(a) => { let mut a: Vec<Value> = a.into_iter().map(sorted).collect(); a.sort_by_cached_key(|x| x.to_string()); Value::Array(a) }
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, sorted(v))).collect()),
        v => v,
    }
}
pub fn check(name: &str, from_checkpoint: serde_json::Value, from_log: serde_json::Value) {
    let (from_checkpoint, from_log) = (sorted(from_checkpoint), sorted(from_log));
    if from_checkpoint == from_log { eprintln!("ckpt-check {name}: equal"); return }
    let diff = match (&from_checkpoint, &from_log) {
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => a.keys().chain(b.keys()).filter(|k| a.get(*k) != b.get(*k)).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(","),
        _ => "(not objects)".into(),
    };
    eprintln!("ckpt-check {name}: DIFFER in {diff}");
}
/// Ask the OS allocator to release unused heap pages back to the kernel (Linux glibc).
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe { libc::malloc_trim(0); }
}
pub fn run_savers(store: &Store) { SAVERS.run(store); trim_heap(); }

type Pre = std::thread::JoinHandle<Option<Box<dyn std::any::Any + Send>>>;
static PRE: std::sync::Mutex<Vec<(String, Pre)>> = std::sync::Mutex::new(Vec::new());
/// Start reading a checkpoint on a thread of its own, at once, so the loads that start needs overlap instead of following each other.
pub fn preload<T: Send + 'static>(name: &str, store: &Store, f: impl FnOnce() -> Option<T> + Send + 'static) {
    PRE.lock().unwrap().push((format!("{name}:{}", store.path().display()), std::thread::spawn({ let part = name.to_string(); move || crate::store::fold_for(&part, f).map(|v| Box::new(v) as Box<dyn std::any::Any + Send>) })));
}
/// The checkpoint `preload` was reading (waited for), else `f` now.
pub fn take<T: 'static>(name: &str, store: &Store, f: impl FnOnce() -> Option<T>) -> Option<T> {
    let key = format!("{name}:{}", store.path().display());
    let h = { let mut p = PRE.lock().unwrap(); p.iter().position(|(n, _)| *n == key).map(|i| p.remove(i).1) };
    match h { Some(h) => h.join().ok().flatten().and_then(|b| b.downcast::<T>().ok()).map(|b| *b), None => f() }
}

/// Strictly byte-budgeted LRU cache of raw immutable `DiskMapBase` blocks.
///
/// Keyed by sparse-index block number (`bi`). Once a `DiskMapBase` is constructed its underlying
/// file is immutable, so cached blocks never go stale.
struct DiskMapBlockCache {
    max_bytes: usize,
    max_block_bytes: usize,
    used_bytes: usize,
    clock: u64,
    entries: HashMap<usize, (Arc<[u8]>, u64)>,
    /// Monotonic access sequence -> block index, for O(log N) exact LRU eviction.
    by_seq: BTreeMap<u64, usize>,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
    #[cfg(test)]
    evictions: u64,
}

impl DiskMapBlockCache {
    fn new(max_bytes: usize, max_block_bytes: usize) -> Self {
        Self {
            max_bytes,
            max_block_bytes,
            used_bytes: 0,
            clock: 0,
            entries: HashMap::new(),
            by_seq: BTreeMap::new(),
            #[cfg(test)]
            hits: 0,
            #[cfg(test)]
            misses: 0,
            #[cfg(test)]
            evictions: 0,
        }
    }

    fn get(&mut self, bi: usize) -> Option<Arc<[u8]>> {
        if let Some((block, seq)) = self.entries.get_mut(&bi) {
            self.by_seq.remove(seq);
            self.clock = self.clock.wrapping_add(1);
            *seq = self.clock;
            self.by_seq.insert(*seq, bi);
            #[cfg(test)]
            { self.hits += 1; }
            Some(Arc::clone(block))
        } else {
            #[cfg(test)]
            { self.misses += 1; }
            None
        }
    }

    /// Read a cached block without touching LRU order or stats (for prefix scans).
    fn peek(&self, bi: usize) -> Option<Arc<[u8]>> {
        self.entries.get(&bi).map(|(b, _)| Arc::clone(b))
    }

    fn insert(&mut self, bi: usize, block: Arc<[u8]>) {
        let len = block.len();
        if len == 0 || len > self.max_block_bytes || len > self.max_bytes {
            return;
        }
        if let Some((_, seq)) = self.entries.get_mut(&bi) {
            self.by_seq.remove(seq);
            self.clock = self.clock.wrapping_add(1);
            *seq = self.clock;
            self.by_seq.insert(*seq, bi);
            return;
        }
        while self.used_bytes + len > self.max_bytes {
            let Some((_, evict_bi)) = self.by_seq.pop_first() else { break };
            if let Some((evicted, _)) = self.entries.remove(&evict_bi) {
                self.used_bytes = self.used_bytes.saturating_sub(evicted.len());
                #[cfg(test)]
                { self.evictions += 1; }
            }
        }
        if self.used_bytes + len > self.max_bytes {
            return;
        }
        self.clock = self.clock.wrapping_add(1);
        let seq = self.clock;
        self.used_bytes += len;
        self.entries.insert(bi, (block, seq));
        self.by_seq.insert(seq, bi);
    }
}

/// Disk-backed sorted string map with a 1-in-64 sparse index in RAM (~100 KB for 130k keys),
/// a strictly byte-budgeted LRU block cache (<= 4 MiB), and an Arc-wrapped in-RAM delta overlay
/// for O(1) CoW cloning. Serializes/deserializes as a normal JSON map.
struct DiskMapBase {
    file: File,
    end: u64,
    count: usize,
    /// Every 64th key -> byte offset in `file`.
    idx: Vec<(Box<str>, u64)>,
    block_cache: std::sync::Mutex<DiskMapBlockCache>,
}

const DISK_MAP_STRIDE: usize = 64;
const DISK_MAP_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;
const DISK_MAP_CACHE_MAX_BLOCK: usize = 512 * 1024;

impl DiskMapBase {
    fn with_cache_limits(
        file: File,
        end: u64,
        count: usize,
        idx: Vec<(Box<str>, u64)>,
        max_bytes: usize,
        max_block_bytes: usize,
    ) -> Self {
        Self {
            file,
            end,
            count,
            idx,
            block_cache: std::sync::Mutex::new(DiskMapBlockCache::new(max_bytes, max_block_bytes)),
        }
    }

    #[inline]
    fn block_bounds(&self, bi: usize) -> (u64, usize) {
        let start = self.idx[bi].1;
        let end = if bi + 1 < self.idx.len() { self.idx[bi + 1].1 } else { self.end };
        (start, (end - start) as usize)
    }

    /// Fetch block `bi` from the LRU cache, or read it from disk without holding the cache mutex.
    /// Blocks larger than `max_block_bytes` bypass the cache to keep RSS strictly bounded.
    fn with_block<R>(&self, bi: usize, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        let cached = {
            let mut cache = self.block_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.get(bi)
        };
        if let Some(block) = cached {
            return Some(f(&block));
        }
        let (start, len) = self.block_bounds(bi);
        let mut buf = vec![0u8; len];
        self.file.read_exact_at(&mut buf, start).ok()?;
        let res = f(&buf);
        let should_cache = {
            let cache = self.block_cache.lock().unwrap_or_else(|e| e.into_inner());
            len > 0 && len <= cache.max_block_bytes && len <= cache.max_bytes
        };
        if should_cache {
            let arc: Arc<[u8]> = Arc::from(buf);
            let mut cache = self.block_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(bi, arc);
        }
        Some(res)
    }

    fn locate_block(&self, key: &str) -> Option<usize> {
        if self.idx.is_empty() { return None }
        match self.idx.binary_search_by(|(k, _)| k.as_ref().cmp(key)) {
            Ok(i) => Some(i),
            Err(0) => None,
            Err(i) => Some(i - 1),
        }
    }

    /// Search a sorted block using raw byte comparisons (identical ordering to `str::cmp` for UTF-8),
    /// validating UTF-8 and allocating only on a matching value.
    fn search_block_value(buf: &[u8], key: &[u8]) -> Option<String> {
        let mut p = 0usize;
        while p + 6 <= buf.len() {
            let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
            let vlen = le32(buf, p + 2) as usize;
            p += 6;
            if p + klen + vlen > buf.len() { break }
            match buf[p..p + klen].cmp(key) {
                std::cmp::Ordering::Equal => {
                    return std::str::from_utf8(&buf[p + klen..p + klen + vlen]).ok().map(str::to_string);
                }
                std::cmp::Ordering::Greater => return None,
                std::cmp::Ordering::Less => {}
            }
            p += klen + vlen;
        }
        None
    }

    fn search_block_exists(buf: &[u8], key: &[u8]) -> bool {
        let mut p = 0usize;
        while p + 6 <= buf.len() {
            let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
            let vlen = le32(buf, p + 2) as usize;
            p += 6;
            if p + klen + vlen > buf.len() { break }
            match buf[p..p + klen].cmp(key) {
                std::cmp::Ordering::Equal => return true,
                std::cmp::Ordering::Greater => return false,
                std::cmp::Ordering::Less => {}
            }
            p += klen + vlen;
        }
        false
    }

    fn get(&self, key: &str) -> Option<String> {
        let bi = self.locate_block(key)?;
        let kb = key.as_bytes();
        self.with_block(bi, |buf| Self::search_block_value(buf, kb))?
    }

    fn contains_key(&self, key: &str) -> bool {
        let Some(bi) = self.locate_block(key) else { return false };
        let kb = key.as_bytes();
        self.with_block(bi, |buf| Self::search_block_exists(buf, kb)).unwrap_or(false)
    }

    fn scan_prefix(&self, prefix: &str, out: &mut BTreeMap<String, String>) {
        if self.idx.is_empty() { return }
        let mut bi = if prefix.is_empty() {
            0
        } else {
            match self.idx.binary_search_by(|(k, _)| k.as_ref().cmp(prefix)) {
                Ok(i) => i,
                Err(0) => 0,
                Err(i) => i - 1,
            }
        };
        let pb = prefix.as_bytes();
        let mut buf = Vec::new();
        while bi < self.idx.len() {
            let cached = {
                let cache = self.block_cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.peek(bi)
            };
            let slice: &[u8] = if let Some(ref arc) = cached {
                arc
            } else {
                let (start, len) = self.block_bounds(bi);
                buf.resize(len, 0);
                if self.file.read_exact_at(&mut buf, start).is_err() { break }
                &buf
            };
            let mut p = 0usize;
            while p + 6 <= slice.len() {
                let klen = u16::from_le_bytes([slice[p], slice[p + 1]]) as usize;
                let vlen = le32(slice, p + 2) as usize;
                p += 6;
                if p + klen + vlen > slice.len() { break }
                let kb = &slice[p..p + klen];
                if pb.is_empty() || kb.starts_with(pb) {
                    if let (Ok(k), Ok(v)) = (std::str::from_utf8(kb), std::str::from_utf8(&slice[p + klen..p + klen + vlen])) {
                        out.insert(k.to_string(), v.to_string());
                    }
                } else if kb > pb {
                    return;
                }
                p += klen + vlen;
            }
            bi += 1;
        }
    }
    fn scan_prefix_rev_limit(
        &self,
        prefix: &str,
        limit: usize,
        delta: &BTreeMap<String, Option<String>>,
    ) -> Vec<(String, String)> {
        if self.idx.is_empty() || limit == 0 { return Vec::new() }
        let start_bi = match prefix_upper_bound(prefix) {
            Some(ub) => match self.idx.binary_search_by(|(k, _)| k.as_ref().cmp(ub.as_str())) {
                Ok(0) | Err(0) => return Vec::new(),
                Ok(i) | Err(i) => i - 1,
            },
            None => self.idx.len() - 1,
        };
        let pb = prefix.as_bytes();
        let mut out: Vec<(String, String)> = Vec::with_capacity(limit);
        let mut buf = Vec::new();
        let mut block_matches: Vec<(String, String)> = Vec::new();
        let mut bi = start_bi;
        loop {
            let cached = {
                let cache = self.block_cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.peek(bi)
            };
            let slice: &[u8] = if let Some(ref arc) = cached {
                arc
            } else {
                let (start, len) = self.block_bounds(bi);
                buf.resize(len, 0);
                if self.file.read_exact_at(&mut buf, start).is_err() { break }
                &buf
            };
            block_matches.clear();
            let mut p = 0usize;
            while p + 6 <= slice.len() {
                let klen = u16::from_le_bytes([slice[p], slice[p + 1]]) as usize;
                let vlen = le32(slice, p + 2) as usize;
                p += 6;
                if p + klen + vlen > slice.len() { break }
                let kb = &slice[p..p + klen];
                if pb.is_empty() || kb.starts_with(pb) {
                    if let (Ok(k), Ok(v)) = (std::str::from_utf8(kb), std::str::from_utf8(&slice[p + klen..p + klen + vlen])) {
                        if !delta.contains_key(k) {
                            block_matches.push((k.to_string(), v.to_string()));
                        }
                    }
                } else if kb > pb {
                    break;
                }
                p += klen + vlen;
            }
            for item in block_matches.drain(..).rev() {
                out.push(item);
                if out.len() >= limit { return out }
            }
            if bi == 0 || (!prefix.is_empty() && self.idx[bi].0.as_ref() <= prefix) {
                break;
            }
            bi -= 1;
        }
        out
    }
}

fn prefix_upper_bound(prefix: &str) -> Option<String> {
    if prefix.is_empty() { return None }
    let mut b = prefix.as_bytes().to_vec();
    while let Some(last) = b.pop() {
        if last < 0xFF {
            b.push(last + 1);
            if let Ok(s) = String::from_utf8(b.clone()) {
                return Some(s);
            }
        }
    }
    None
}

#[derive(Default, Clone)]
pub struct DiskMap {
    disk: Option<Arc<DiskMapBase>>,
    delta: Arc<BTreeMap<String, Option<String>>>,
}

impl std::fmt::Debug for DiskMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiskMap")
            .field("disk_count", &self.disk.as_ref().map_or(0, |d| d.count))
            .field("delta_len", &self.delta.len())
            .finish()
    }
}

impl DiskMap {
    pub fn get(&self, key: &str) -> Option<Cow<'_, str>> {
        if let Some(v) = self.delta.get(key) {
            return v.as_deref().map(Cow::Borrowed);
        }
        self.disk.as_ref()?.get(key).map(Cow::Owned)
    }
    pub fn contains_key(&self, key: &str) -> bool {
        if let Some(v) = self.delta.get(key) { return v.is_some() }
        self.disk.as_ref().map_or(false, |d| d.contains_key(key))
    }
    pub fn insert(&mut self, key: String, val: String) {
        Arc::make_mut(&mut self.delta).insert(key, Some(val));
    }
    pub fn remove(&mut self, key: &str) {
        if self.disk.is_some() {
            Arc::make_mut(&mut self.delta).insert(key.to_string(), None);
        } else if self.delta.contains_key(key) {
            Arc::make_mut(&mut self.delta).remove(key);
        }
    }
    /// A loaded checkpoint already has a disk base. Keep small live tails in its
    /// overlay instead of reading and rewriting the entire base a second time.
    pub fn needs_compaction(&self) -> bool { self.delta.len() > 2_000 }
    pub fn is_empty(&self) -> bool { self.len() == 0 }
    pub fn len(&self) -> usize {
        let Some(d) = &self.disk else { return self.delta.values().filter(|v| v.is_some()).count() };
        let mut n = d.count as isize;
        for (k, v) in self.delta.iter() {
            let had = d.contains_key(k);
            match (had, v.is_some()) {
                (false, true) => n += 1,
                (true, false) => n -= 1,
                _ => {}
            }
        }
        n.max(0) as usize
    }
    pub fn entries_with_prefix(&self, prefix: &str) -> Vec<(String, String)> {
        let mut out = BTreeMap::new();
        if let Some(d) = &self.disk { d.scan_prefix(prefix, &mut out); }
        if prefix.is_empty() {
            for (k, v) in self.delta.iter() {
                match v { Some(val) => { out.insert(k.clone(), val.clone()); } None => { out.remove(k); } }
            }
        } else {
            for (k, v) in self.delta.range(prefix.to_string()..).take_while(|(k, _)| k.starts_with(prefix)) {
                match v { Some(val) => { out.insert(k.clone(), val.clone()); } None => { out.remove(k); } }
            }
        }
        out.into_iter().collect()
    }
    /// Up to `limit` entries starting with `prefix`, sorted in reverse key order (newest/largest key first).
    /// Scans at most the trailing disk block(s) matching `prefix` plus matching `delta` entries.
    pub fn entries_with_prefix_rev_limit(&self, prefix: &str, limit: usize) -> Vec<(String, String)> {
        if limit == 0 { return Vec::new() }
        let mut out = match &self.disk {
            Some(d) => d.scan_prefix_rev_limit(prefix, limit, &self.delta),
            None => Vec::new(),
        };
        if prefix.is_empty() {
            for (k, v) in self.delta.iter().rev() {
                if let Some(val) = v {
                    out.push((k.clone(), val.clone()));
                    if out.len() >= limit * 2 { break }
                }
            }
        } else {
            let iter: Box<dyn Iterator<Item = (&String, &Option<String>)>> = match prefix_upper_bound(prefix) {
                Some(ub) => Box::new(self.delta.range(prefix.to_string()..ub).rev()),
                None => Box::new(self.delta.range(prefix.to_string()..).rev()),
            };
            let mut added = 0usize;
            for (k, v) in iter {
                if !k.starts_with(prefix) { break }
                if let Some(val) = v {
                    out.push((k.clone(), val.clone()));
                    added += 1;
                    if added >= limit { break }
                }
            }
        }
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out.truncate(limit);
        out
    }
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.entries_with_prefix(prefix).into_iter().map(|(k, _)| k).collect()
    }
    pub fn to_map(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(d) = &self.disk { d.scan_prefix("", &mut out); }
        for (k, v) in self.delta.iter() {
            match v { Some(val) => { out.insert(k.clone(), val.clone()); } None => { out.remove(k); } }
        }
        out
    }
    /// Compact all entries into a sorted binary file at `path`, keeping only a 1-in-64 sparse index in RAM.
    pub fn compact_to(&mut self, path: &Path) -> std::io::Result<()> {
        self.compact_to_with_limits(path, DISK_MAP_CACHE_MAX_BYTES, DISK_MAP_CACHE_MAX_BLOCK)
    }
    fn compact_to_with_limits(&mut self, path: &Path, max_cache_bytes: usize, max_block_bytes: usize) -> std::io::Result<()> {
        let merged = self.to_map();
        if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let mut idx: Vec<(Box<str>, u64)> = Vec::with_capacity(merged.len() / DISK_MAP_STRIDE + 1);
        let mut pos = 0u64;
        let count = merged.len();
        let res = (|| -> std::io::Result<()> {
            let mut w = BufWriter::with_capacity(256 * 1024, File::create(&tmp)?);
            for (i, (k, v)) in merged.iter().enumerate() {
                let kb = k.as_bytes();
                let vb = v.as_bytes();
                let klen = kb.len().min(u16::MAX as usize) as u16;
                let vlen = vb.len().min(u32::MAX as usize) as u32;
                if i % DISK_MAP_STRIDE == 0 {
                    idx.push((k[..klen as usize].into(), pos));
                }
                w.write_all(&klen.to_le_bytes())?;
                w.write_all(&vlen.to_le_bytes())?;
                w.write_all(&kb[..klen as usize])?;
                w.write_all(&vb[..vlen as usize])?;
                pos += 6 + klen as u64 + vlen as u64;
            }
            w.flush()
        })();
        if let Err(e) = res { let _ = std::fs::remove_file(&tmp); return Err(e) }
        // Drop old handle before rename (Windows safety)
        self.disk = None;
        if let Err(e) = crate::plat::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        idx.shrink_to_fit();
        let file = File::open(path)?;
        self.disk = Some(Arc::new(DiskMapBase::with_cache_limits(file, pos, count, idx, max_cache_bytes, max_block_bytes)));
        self.delta = Arc::default();
        drop(merged);
        trim_heap();
        Ok(())
    }
    #[cfg(test)]
    pub fn is_compacted(&self) -> bool { self.disk.is_some() && self.delta.is_empty() }
}

impl serde::Serialize for DiskMap {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        if self.disk.is_none() { // all of it is here, in order: no second copy
            let live = || self.delta.iter().filter_map(|(k, v)| Some((k, v.as_ref()?)));
            let mut map = s.serialize_map(Some(live().count()))?;
            for (k, v) in live() { map.serialize_entry(k, v)?; }
            return map.end()
        }
        let m = self.to_map();
        let mut map = s.serialize_map(Some(m.len()))?;
        for (k, v) in &m { map.serialize_entry(k, v)?; }
        map.end()
    }
}

impl<'de> serde::Deserialize<'de> for DiskMap {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = HashMap::<String, String>::deserialize(d)?;
        let delta: BTreeMap<String, Option<String>> = raw.into_iter().map(|(k, v)| (k, Some(v))).collect();
        Ok(DiskMap { disk: None, delta: Arc::new(delta) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rig(t: &str) -> (Store, crate::plat::tmp::TempDir) {
        let d = crate::plat::tmp::dir(&format!("ckpt-{t}"));
        let p = d.join("events.jsonl"); std::fs::write(&p, "{\"$\":\"A\",\"at\":1}\n").unwrap(); let s = Store::open(&p).unwrap(); (s, d)
    }
    fn load(p: &Path, s: &Store, stamp: u64) -> Option<usize> { load_json(p, s, stamp, |n: &usize| *n) }
    #[test] fn a_checkpoint_loads_only_for_the_fold_that_wrote_it() {
        let (s, d) = rig("stamp"); let p = d.join("x.json"); save_json(&p, &s, 1, 11, &1usize);
        assert_eq!(load(&p, &s, 11), Some(1), "the same fold: it must load, or every start would refold");
        assert_eq!(load(&p, &s, 12), None, "another fold read this log differently: it folds the log itself");
    }
    #[test] fn a_part_registers_while_a_round_runs_and_is_in_the_next_one() {
        use std::{sync::{atomic::{AtomicUsize, Ordering::SeqCst}, mpsc::channel}, time::Duration};
        let (s, _d) = rig("savers"); let v = Arc::new(Savers::new()); let long = Duration::from_secs(20);
        let ((inside, at_saver), (go, hold)) = (channel(), channel::<()>()); let hold = std::sync::Mutex::new(hold);
        v.add(Arc::new(move |_| { let _ = inside.send(()); let _ = hold.lock().unwrap().recv(); }));
        let round = { let (v, s) = (v.clone(), s.clone()); std::thread::spawn(move || v.run(&s)) };
        at_saver.recv_timeout(long).expect("the round reached its saver");
        let late = Arc::new(AtomicUsize::new(0)); let (done, registered) = channel();
        { let (v, late) = (v.clone(), late.clone()); std::thread::spawn(move || { v.add(Arc::new(move |_| { late.fetch_add(1, SeqCst); })); let _ = done.send(()); }); }
        let free = registered.recv_timeout(Duration::from_secs(5)).is_ok();
        drop(go); round.join().unwrap();
        assert!(free, "registering waited for the round to end");
        assert_eq!(late.load(SeqCst), 0, "the round runs the savers it started with");
        v.run(&s); assert_eq!(late.load(SeqCst), 1, "and the next round has the new one");
    }
    #[test] fn two_rounds_never_run_at_once() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let (s, _d) = rig("rounds"); let v = Savers::new(); let (now, most, all) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        { let (now, most, all) = (now.clone(), most.clone(), all.clone()); v.add(Arc::new(move |_| { most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst); all.fetch_add(1, SeqCst); std::thread::sleep(std::time::Duration::from_millis(20)); now.fetch_sub(1, SeqCst); })); }
        std::thread::scope(|sc| { for _ in 0..4 { sc.spawn(|| v.run(&s)); } });
        assert_eq!((most.load(SeqCst), all.load(SeqCst)), (1, 4));
    }
    #[tokio::test] async fn only_a_saver_no_round_has_run_is_late() {
        use futures_util::FutureExt;
        let (s, _d) = rig("late"); let v = Savers::new();
        v.add(Arc::new(|_| {})); v.run(&s);
        assert!(v.late().now_or_never().is_none(), "the round ran it: the next one is two minutes away");
        v.add(Arc::new(|_| {}));
        assert!(v.late().now_or_never().is_some(), "registered after the round: it need not wait two minutes");
        v.run(&s); assert!(v.late().now_or_never().is_none());
    }
    /// What `save_json` wrote before it streamed: the JSON whole, its sum in front.
    fn whole<T: serde::Serialize>(v: &T) -> Vec<u8> { let b = serde_json::to_vec(v).unwrap(); let mut out = format!("{{\"sum\":{},", sum(&b[1..])).into_bytes(); out.extend(&b[1..]); out }
    #[test] fn a_streamed_file_is_byte_for_byte_the_one_made_whole() {
        let d = crate::plat::tmp::dir("ckpt-stream"); let p = d.join("x.json"); let mut digits = std::collections::BTreeSet::new();
        for i in 0..200usize {
            let v = serde_json::json!({ "v": i, "t": "é\"\\\n".repeat(i), "l": (0..i).collect::<Vec<_>>() }); save_summed(&p, &v, false).unwrap();
            let b = std::fs::read(&p).unwrap(); assert_eq!(b, whole(&v), "{i}"); digits.insert(b.iter().position(|c| *c == b',').unwrap() - 7);
            assert_eq!(&read_summed(&p).unwrap()[..], &b[..]);
        }
        assert!(digits.contains(&20) && digits.iter().any(|n| *n < 20), "sums that fill their room and sums that do not: {digits:?}");
        for n in [PIECE - 40, PIECE - 1, PIECE, PIECE + 1, 3 * PIECE + 5] { for k in 0..8 {
            let v = serde_json::json!({ "t": "x".repeat(n + k) }); save_summed(&p, &v, false).unwrap();
            assert!(std::fs::read(&p).unwrap() == whole(&v), "{n}+{k}"); assert!(read_summed(&p).is_some());
        } }
        assert!(save_summed(&p, &1, false).is_err(), "not an object"); assert!(read_summed(&p).is_some(), "and the file before it stays");
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 1, "nothing is left beside it");
    }
    #[test] fn a_sum_is_the_same_in_any_pieces() {
        let b: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 251) as u8).collect();
        for n in [0, 1, 7, 8, 9, 63, 1000] { for k in [1, 3, 8, 13, 64] { let mut s = Sum::new(n as u64); for c in b[..n].chunks(k) { s.add(c); } assert_eq!(s.end(), sum(&b[..n]), "{n} by {k}"); } }
        // the value a build before this one gives: its files stay readable, and it reads these
        let old = |bytes: &[u8]| { let mut h = 0xcbf29ce484222325u64 ^ bytes.len() as u64; let mut c = bytes.chunks_exact(8); for w in &mut c { h = (h ^ le64(w, 0)).wrapping_mul(0x100000001b3); h ^= h >> 32; } for b in c.remainder() { h = (h ^ *b as u64).wrapping_mul(0x100000001b3); } h };
        for n in [0, 1, 7, 8, 9, 63, 1000] { assert_eq!(sum(&b[..n]), old(&b[..n])); }
    }
    #[test] fn a_damaged_file_is_refused_wherever_it_is_damaged() {
        let (s, d) = rig("damaged"); let p = d.join("x.json"); save_json(&p, &s, 1, 11, &1usize); let good = std::fs::read(&p).unwrap(); assert_eq!(load(&p, &s, 11), Some(1));
        for i in 0..good.len() { let mut b = good.clone(); b[i] ^= 1; std::fs::write(&p, &b).unwrap(); assert!(read_summed(&p).is_none(), "byte {i}"); }
        for n in 0..good.len() { std::fs::write(&p, &good[..n]).unwrap(); assert!(read_summed(&p).is_none(), "cut at {n}"); }
        std::fs::write(&p, [&good[..], b" "].concat()).unwrap(); assert!(read_summed(&p).is_none(), "one byte more");
    }
    /// The disk is full as the file is written: an error, the old file stays, nothing is left beside it.
    #[test] fn a_write_that_fails_leaves_the_old_file() {
        struct Full; impl serde::Serialize for Full { fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::{Error, SerializeMap}; let mut m = s.serialize_map(None)?; m.serialize_entry("t", &"x".repeat(2 * PIECE))?; Err(S::Error::custom("no room")) } }
        let (s, d) = rig("full"); let p = d.join("x.json"); save_json(&p, &s, 1, 11, &1usize); let (good, n) = (std::fs::read(&p).unwrap(), std::fs::read_dir(&*d).unwrap().count());
        assert!(save_summed(&p, &Full, false).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), good); assert_eq!(std::fs::read_dir(&*d).unwrap().count(), n); assert_eq!(load(&p, &s, 11), Some(1));
    }
    /// The same with a disk that is really full: `BP_SMALL_DISK` is a folder on a file system of a few MB.
    #[test] #[ignore] fn a_full_disk_leaves_the_old_file() {
        let d = PathBuf::from(std::env::var("BP_SMALL_DISK").expect("BP_SMALL_DISK")); let p = d.join("x.json");
        save_summed(&p, &serde_json::json!({ "a": 1 }), false).unwrap(); let good = std::fs::read(&p).unwrap();
        let e = save_summed(&p, &serde_json::json!({ "t": "x".repeat(64 << 20) }), false).unwrap_err(); assert_eq!(e.raw_os_error(), Some(28), "{e}");
        assert_eq!(std::fs::read(&p).unwrap(), good); assert_eq!(std::fs::read_dir(&d).unwrap().filter(|e| e.as_ref().unwrap().file_name() != "lost+found").count(), 1);
    }
    #[cfg(unix)] #[test] fn a_private_file_is_the_owners_from_the_start() {
        use std::os::unix::fs::PermissionsExt; let (s, d) = rig("private"); let p = d.join("x.json"); save_json_private(&p, &s, 1, 11, &1usize);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600); assert_eq!(load(&p, &s, 11), Some(1));
    }
    #[test] fn a_checkpoint_from_before_stamps_is_not_trusted() {
        let (s, d) = rig("old"); let p = d.join("x.json");
        std::fs::write(&p, format!("{{\"v\":{VERSION},\"lines\":1,\"fp\":{},\"data\":1}}", fingerprint(&s, 1))).unwrap();
        assert_eq!(load(&p, &s, stamps::COMMANDS), None, "this is what repairs a home a stale checkpoint already lost state on");
    }
    #[test] fn a_disk_map_is_written_the_same_with_and_without_its_file() {
        let d = crate::plat::tmp::dir("ckpt-diskmap-json"); let mut m = DiskMap::default(); let json = |m: &DiskMap| serde_json::to_string(m).unwrap();
        assert_eq!(json(&m), "{}");
        for i in (0..200).rev() { m.insert(format!("k.{i:03}"), format!("\"{i}\"")); } m.remove("k.007"); m.remove("none");
        let here = json(&m); assert_eq!(here, serde_json::to_string(&m.to_map()).unwrap());
        m.compact_to(&d.join("m.bin")).unwrap(); assert_eq!(json(&m), here);
        m.insert("k.001".into(), "new".into()); m.remove("k.002"); assert_eq!(json(&m), serde_json::to_string(&m.to_map()).unwrap());
    }
    #[test] fn disk_map_compacts_serves_lookups_prefixes_and_deltas() {
        let d = crate::plat::tmp::dir("ckpt-diskmap");
        let p = d.join("m.bin");
        let mut m = DiskMap::default();
        for i in 0..300 {
            m.insert(format!("alpha.{i:04}"), format!("val-{i}"));
            m.insert(format!("beta.{i:04}"), format!("b-{i}"));
        }
        m.compact_to(&p).unwrap();
        assert!(m.is_compacted());
        assert_eq!(m.len(), 600);
        assert_eq!(m.get("alpha.0000").as_deref(), Some("val-0"));
        assert_eq!(m.get("alpha.0199").as_deref(), Some("val-199"));
        assert_eq!(m.get("beta.0299").as_deref(), Some("b-299"));
        assert_eq!(m.get("missing"), None);
        assert_eq!(m.keys_with_prefix("beta.").len(), 300);

        // Live delta: override, insert, remove
        m.insert("alpha.0010".into(), "override".into());
        m.insert("gamma.1".into(), "new".into());
        m.remove("beta.0005");
        assert_eq!(m.get("alpha.0010").as_deref(), Some("override"));
        assert_eq!(m.get("gamma.1").as_deref(), Some("new"));
        assert_eq!(m.get("beta.0005"), None);
        assert_eq!(m.len(), 600);
        assert_eq!(m.keys_with_prefix("beta.").len(), 299);

        // Re-compact and serde round-trip
        m.compact_to(&p).unwrap();
        assert!(m.is_compacted());
        assert_eq!(m.get("alpha.0010").as_deref(), Some("override"));
        assert_eq!(m.get("beta.0005"), None);
        let j = serde_json::to_string(&m).unwrap();
        let m2: DiskMap = serde_json::from_str(&j).unwrap();
        assert_eq!(m2.len(), 600);
        assert_eq!(m2.get("gamma.1").as_deref(), Some("new"));
    }

    #[test]
    fn disk_map_block_cache_hits_eviction_cap_and_negative_lookups() {
        let d = crate::plat::tmp::dir("ckpt-diskmap-cache");
        let p = d.join("cache.bin");
        let mut m = DiskMap::default();
        // 8 blocks (512 entries, 64/block), each value ~100 bytes => ~7.5 KB per block.
        let val = "v".repeat(100);
        for b in 0..8 {
            for j in 0..64 {
                m.insert(format!("b{b:02}.k{j:03}"), format!("{b}-{j}-{val}"));
            }
        }
        // Budget fits at most 2 blocks (~15 KB < 20 KB), skips any single block > 12 KB.
        m.compact_to_with_limits(&p, 20_000, 12_000).unwrap();
        let base = m.disk.as_ref().unwrap();
        assert_eq!(base.idx.len(), 8);

        // 1. Cold miss then warm hit on block 0 (both positive and negative lookups).
        assert_eq!(m.get("b00.k010").as_deref(), Some(format!("0-10-{val}").as_str()));
        assert_eq!(m.get("b00.k010").as_deref(), Some(format!("0-10-{val}").as_str()));
        assert_eq!(m.get("b00.k999"), None); // negative lookup in cached block 0
        assert!(!m.contains_key("b00.k999"));
        assert!(m.contains_key("b00.k063"));
        {
            let c = base.block_cache.lock().unwrap();
            assert_eq!(c.misses, 1);
            assert_eq!(c.hits, 4);
            assert!(c.used_bytes <= 20_000);
            assert_eq!(c.entries.len(), 1);
        }

        // 2. Touch blocks 1, 2, 3 -> forces LRU eviction while strictly staying <= max_bytes.
        for b in 1..=3 {
            let k = format!("b{b:02}.k005");
            assert!(m.get(&k).is_some());
            let c = base.block_cache.lock().unwrap();
            assert!(c.used_bytes <= 20_000, "used_bytes {} exceeded cap", c.used_bytes);
        }
        {
            let c = base.block_cache.lock().unwrap();
            assert!(c.evictions >= 2, "expected LRU evictions, got {}", c.evictions);
            assert!(c.entries.len() <= 2);
            // Block 0 was LRU and must have been evicted; block 3 must still be resident.
            assert!(!c.entries.contains_key(&0));
            assert!(c.entries.contains_key(&3));
        }

        // 3. Prefix scans read cached blocks via peek without polluting/evicting LRU entries.
        let before_entries: Vec<usize> = {
            let c = base.block_cache.lock().unwrap();
            let mut ks: Vec<usize> = c.entries.keys().copied().collect();
            ks.sort_unstable();
            ks
        };
        let pref = m.entries_with_prefix("b05.");
        assert_eq!(pref.len(), 64);
        let rev = m.entries_with_prefix_rev_limit("b06.", 5);
        assert_eq!(rev.len(), 5);
        assert_eq!(rev[0].0, "b06.k063");
        let after_entries: Vec<usize> = {
            let c = base.block_cache.lock().unwrap();
            let mut ks: Vec<usize> = c.entries.keys().copied().collect();
            ks.sort_unstable();
            ks
        };
        assert_eq!(before_entries, after_entries, "prefix scans must not pollute LRU");

        // 4. Oversized block (> max_block_bytes) bypasses cache without evicting existing entries.
        let p_big = d.join("big.bin");
        let mut m_big = DiskMap::default();
        let big_val = "x".repeat(500);
        for j in 0..64 {
            m_big.insert(format!("big.{j:03}"), big_val.clone());
        }
        // Single block is ~33 KB > max_block_bytes (12 KB).
        m_big.compact_to_with_limits(&p_big, 64_000, 12_000).unwrap();
        assert_eq!(m_big.get("big.010").as_deref(), Some(big_val.as_str()));
        {
            let c = m_big.disk.as_ref().unwrap().block_cache.lock().unwrap();
            assert_eq!(c.entries.len(), 0, "oversized block must not be cached");
            assert_eq!(c.used_bytes, 0);
        }
    }

    #[test]
    fn disk_map_clone_cow_isolation_and_serde_roundtrip() {
        let d = crate::plat::tmp::dir("ckpt-diskmap-cow");
        let p = d.join("cow.bin");
        let mut m1 = DiskMap::default();
        for i in 0..128 {
            m1.insert(format!("k.{i:04}"), format!("disk-{i}"));
        }
        m1.compact_to(&p).unwrap();
        for i in 0..200 {
            m1.insert(format!("live.{i:04}"), format!("v-{i}"));
        }
        let mut m2 = m1.clone();
        assert!(Arc::ptr_eq(&m1.delta, &m2.delta), "DiskMap::clone must share delta Arc in O(1)");

        // Mutate m2: CoW splits delta; m1 remains completely isolated.
        m2.insert("live.0001".into(), "mutated".into());
        m2.insert("k.0005".into(), "override-disk".into());
        m2.remove("k.0010");
        assert!(!Arc::ptr_eq(&m1.delta, &m2.delta));
        assert_eq!(m1.get("live.0001").as_deref(), Some("v-1"));
        assert_eq!(m1.get("k.0005").as_deref(), Some("disk-5"));
        assert_eq!(m1.get("k.0010").as_deref(), Some("disk-10"));
        assert_eq!(m2.get("live.0001").as_deref(), Some("mutated"));
        assert_eq!(m2.get("k.0005").as_deref(), Some("override-disk"));
        assert_eq!(m2.get("k.0010"), None);

        // Mutate m1: m2 remains isolated.
        m1.insert("only.m1".into(), "yes".into());
        assert_eq!(m2.get("only.m1"), None);

        // Serde round-trip parity.
        let json = serde_json::to_string(&m2).unwrap();
        let m3: DiskMap = serde_json::from_str(&json).unwrap();
        assert_eq!(m3.to_map(), m2.to_map());
    }

    #[test]
    #[ignore = "release microbenchmark for DiskMap block cache and O(1) clone"]
    fn bench_disk_map_cache_and_clone() {
        use std::time::Instant;
        let d = crate::plat::tmp::dir("ckpt-diskmap-bench");
        let p_cached = d.join("cached.bin");
        let p_uncached = d.join("uncached.bin");
        let mut m_cached = DiskMap::default();
        let mut m_uncached = DiskMap::default();
        // 20 blocks x 64 keys x ~1.6 KB value => ~104 KB/block (matching bots_settings.bin p95).
        let payload = "p".repeat(1600);
        for b in 0..20 {
            for j in 0..64 {
                let k = format!("s{b:02}.key{j:03}");
                let v = format!("{b}:{j}:{payload}");
                m_cached.insert(k.clone(), v.clone());
                m_uncached.insert(k, v);
            }
        }
        m_cached.compact_to(&p_cached).unwrap();
        m_uncached.compact_to_with_limits(&p_uncached, 0, 0).unwrap();

        let queries: Vec<String> = (0..10_000)
            .map(|i| {
                let b = i % 10; // 10 hot blocks (~1 MB total, fits easily in 4 MiB cache)
                if i % 3 == 0 {
                    format!("s{b:02}.absent") // absent key in hot block
                } else {
                    format!("s{b:02}.key{:03}", (i * 7) % 64)
                }
            })
            .collect();

        // Warm cached blocks once.
        for b in 0..10 {
            let _ = m_cached.get(&format!("s{b:02}.key000"));
        }

        let t0 = Instant::now();
        let mut hits_uncached = 0usize;
        for q in &queries {
            if m_uncached.get(q).is_some() { hits_uncached += 1; }
        }
        let uncached_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mut hits_cached = 0usize;
        for q in &queries {
            if m_cached.get(q).is_some() { hits_cached += 1; }
        }
        let cached_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(hits_uncached, hits_cached);

        // Clone benchmark with 5,000 live delta entries.
        for i in 0..5_000 {
            m_cached.insert(format!("delta.{i:05}"), format!("val-{i:05}"));
        }
        let raw_btree: BTreeMap<String, Option<String>> = (*m_cached.delta).clone();
        let t2 = Instant::now();
        let mut sink = 0usize;
        for _ in 0..2_000 {
            let c = raw_btree.clone();
            sink += c.len();
        }
        let old_clone_ms = t2.elapsed().as_secs_f64() * 1000.0;

        let t3 = Instant::now();
        for _ in 0..2_000 {
            let c = m_cached.clone();
            sink += c.delta.len();
        }
        let new_clone_ms = t3.elapsed().as_secs_f64() * 1000.0;
        assert!(sink > 0);

        println!(
            "BENCH_DISKMAP_GET 10000_lookups uncached_ms={uncached_ms:.2} cached_ms={cached_ms:.2} speedup={:.1}x",
            uncached_ms / cached_ms.max(0.001)
        );
        println!(
            "BENCH_DISKMAP_CLONE 2000x5000_delta old_btree_ms={old_clone_ms:.2} new_arc_ms={new_clone_ms:.4} speedup={:.0}x",
            old_clone_ms / new_clone_ms.max(0.0001)
        );
    }
}
