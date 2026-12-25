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
pub fn write_atomic(path: &Path, parts: &[&[u8]]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let r = (|| { let mut f = std::fs::File::create(&tmp)?; for p in parts { f.write_all(p)?; } drop(f); crate::plat::fs::rename(&tmp, path) })();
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
fn sum(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64 ^ bytes.len() as u64; let mut c = bytes.chunks_exact(8);
    for w in &mut c { h = (h ^ le64(w, 0)).wrapping_mul(0x100000001b3); h ^= h >> 32; }
    for b in c.remainder() { h = (h ^ *b as u64).wrapping_mul(0x100000001b3); }
    h
}
/// A JSON checkpoint (an object) on its way to disk: a sum of all of it goes first, as a field, so a build that knows no sum reads the file as before.
pub fn write_summed(path: &Path, json: &[u8]) -> std::io::Result<()> { let rest = json.get(1..).unwrap_or_default(); write_atomic(path, &[format!("{{\"sum\":{},", sum(rest)).as_bytes(), rest]) }
/// `write_summed`'s file, when every byte is as it was written. One without a sum is not trusted: every stamp is newer than the sums.
pub fn read_summed(path: &Path) -> Option<Vec<u8>> {
    let b = std::fs::read(path).ok()?;
    let head = b.strip_prefix(b"{\"sum\":")?; let n = head.iter().take(21).position(|c| *c == b',')?;
    let said: u64 = std::str::from_utf8(&head[..n]).ok()?.parse().ok()?;
    if sum(&head[n + 1..]) != said { eprintln!("checkpoint: {} is damaged: ignored, the log is folded again", path.display()); return None }
    Some(b)
}

/// A fold saved as JSON with the number of log lines it covers and the log's fingerprint there.
pub fn save_json<T: serde::Serialize>(path: &Path, store: &Store, lines: usize, stamp: u64, v: &T) {
    #[derive(serde::Serialize)] struct Snap<'a, T> { v: u64, stamp: u64, lines: usize, fp: u64, data: &'a T }
    let r = serde_json::to_vec(&Snap { v: VERSION, stamp, lines, fp: fingerprint(store, lines), data: v }).map_err(std::io::Error::from).and_then(|b| write_summed(path, &b));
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

/// Disk-backed sorted string map with a 1-in-64 sparse index in RAM (~100 KB for 130k keys)
/// and a tiny in-RAM delta overlay for live mutations. Serializes/deserializes as a normal JSON map.
struct DiskMapBase {
    file: File,
    end: u64,
    count: usize,
    /// Every 64th key -> byte offset in `file`.
    idx: Vec<(Box<str>, u64)>,
}

const DISK_MAP_STRIDE: usize = 64;

impl DiskMapBase {
    fn get(&self, key: &str) -> Option<String> {
        if self.idx.is_empty() { return None }
        let bi = match self.idx.binary_search_by(|(k, _)| k.as_ref().cmp(key)) {
            Ok(i) => i,
            Err(0) => return None,
            Err(i) => i - 1,
        };
        let start = self.idx[bi].1;
        let end = if bi + 1 < self.idx.len() { self.idx[bi + 1].1 } else { self.end };
        let mut buf = vec![0u8; (end - start) as usize];
        self.file.read_exact_at(&mut buf, start).ok()?;
        let mut p = 0usize;
        while p + 6 <= buf.len() {
            let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
            let vlen = le32(&buf, p + 2) as usize;
            p += 6;
            if p + klen + vlen > buf.len() { break }
            let k = std::str::from_utf8(&buf[p..p + klen]).ok()?;
            match k.cmp(key) {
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
        let mut buf = Vec::new();
        while bi < self.idx.len() {
            let start = self.idx[bi].1;
            let end = if bi + 1 < self.idx.len() { self.idx[bi + 1].1 } else { self.end };
            buf.resize((end - start) as usize, 0);
            if self.file.read_exact_at(&mut buf, start).is_err() { break }
            let mut p = 0usize;
            while p + 6 <= buf.len() {
                let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
                let vlen = le32(&buf, p + 2) as usize;
                p += 6;
                if p + klen + vlen > buf.len() { break }
                if let (Ok(k), Ok(v)) = (std::str::from_utf8(&buf[p..p + klen]), std::str::from_utf8(&buf[p + klen..p + klen + vlen])) {
                    if prefix.is_empty() || k.starts_with(prefix) {
                        out.insert(k.to_string(), v.to_string());
                    } else if k > prefix {
                        return;
                    }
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
        let mut out: Vec<(String, String)> = Vec::with_capacity(limit);
        let mut buf = Vec::new();
        let mut block_matches: Vec<(String, String)> = Vec::new();
        let mut bi = start_bi;
        loop {
            let start = self.idx[bi].1;
            let end = if bi + 1 < self.idx.len() { self.idx[bi + 1].1 } else { self.end };
            buf.resize((end - start) as usize, 0);
            if self.file.read_exact_at(&mut buf, start).is_err() { break }
            block_matches.clear();
            let mut p = 0usize;
            while p + 6 <= buf.len() {
                let klen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
                let vlen = le32(&buf, p + 2) as usize;
                p += 6;
                if p + klen + vlen > buf.len() { break }
                if let (Ok(k), Ok(v)) = (std::str::from_utf8(&buf[p..p + klen]), std::str::from_utf8(&buf[p + klen..p + klen + vlen])) {
                    if prefix.is_empty() || k.starts_with(prefix) {
                        if !delta.contains_key(k) {
                            block_matches.push((k.to_string(), v.to_string()));
                        }
                    } else if k > prefix {
                        break;
                    }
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
    delta: BTreeMap<String, Option<String>>,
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
        self.disk.as_ref().map_or(false, |d| d.get(key).is_some())
    }
    pub fn insert(&mut self, key: String, val: String) {
        self.delta.insert(key, Some(val));
    }
    pub fn remove(&mut self, key: &str) {
        if self.disk.is_some() {
            self.delta.insert(key.to_string(), None);
        } else {
            self.delta.remove(key);
        }
    }
    /// A loaded checkpoint already has a disk base. Keep small live tails in its
    /// overlay instead of reading and rewriting the entire base a second time.
    pub fn needs_compaction(&self) -> bool { self.delta.len() > 2_000 }
    pub fn is_empty(&self) -> bool { self.len() == 0 }
    pub fn len(&self) -> usize {
        let Some(d) = &self.disk else { return self.delta.values().filter(|v| v.is_some()).count() };
        let mut n = d.count as isize;
        for (k, v) in &self.delta {
            let had = d.get(k).is_some();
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
            for (k, v) in &self.delta {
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
        for (k, v) in &self.delta {
            match v { Some(val) => { out.insert(k.clone(), val.clone()); } None => { out.remove(k); } }
        }
        out
    }
    /// Compact all entries into a sorted binary file at `path`, keeping only a 1-in-64 sparse index in RAM.
    pub fn compact_to(&mut self, path: &Path) -> std::io::Result<()> {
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
        self.disk = Some(Arc::new(DiskMapBase { file, end: pos, count, idx }));
        self.delta = BTreeMap::new();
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
        let m = self.to_map();
        let mut map = s.serialize_map(Some(m.len()))?;
        for (k, v) in &m { map.serialize_entry(k, v)?; }
        map.end()
    }
}

impl<'de> serde::Deserialize<'de> for DiskMap {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = HashMap::<String, String>::deserialize(d)?;
        let delta = raw.into_iter().map(|(k, v)| (k, Some(v))).collect();
        Ok(DiskMap { disk: None, delta })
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
    #[test] fn a_checkpoint_from_before_stamps_is_not_trusted() {
        let (s, d) = rig("old"); let p = d.join("x.json");
        std::fs::write(&p, format!("{{\"v\":{VERSION},\"lines\":1,\"fp\":{},\"data\":1}}", fingerprint(&s, 1))).unwrap();
        assert_eq!(load(&p, &s, stamps::COMMANDS), None, "this is what repairs a home a stale checkpoint already lost state on");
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
}
