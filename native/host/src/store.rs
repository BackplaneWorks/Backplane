//! events.jsonl, format unchanged: one JSON change per line. Whole lines only; a torn tail
//! (bytes after the last newline) is never a line and is closed off with a newline before the
//! next write, as hub does (evlog.js "tail's fix"). A write is fsync'd before it is
//! acknowledged.
use anyhow::{Context, Result};
use serde::de::IgnoredAny;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use crate::plat::fs::FileExt;
use std::path::{Path, PathBuf};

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
    let _ = std::fs::create_dir_all(&q);
    let head: String = String::from_utf8_lossy(&body[..body.len().min(4096)]).into_owned();
    if let Ok(mut w) = OpenOptions::new().create(true).append(true).open(&f) { let _ = writeln!(w, "{}", serde_json::json!({"offset": at, "len": body.len(), "head": head})); }
    eprintln!("store: a line at byte {at} of the log is not JSON: skipped, noted in quarantine/bad-lines.jsonl");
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
#[derive(Default)]
struct IdxStore {
    disk: Option<DiskIdx>,
    tail: Vec<(u64, u32)>,
}
impl IdxStore {
    fn len(&self) -> usize { self.disk.as_ref().map_or(0, |d| d.lines) + self.tail.len() }
    fn get(&self, i: usize) -> Option<(u64, u32)> {
        let dlines = self.disk.as_ref().map_or(0, |d| d.lines);
        if i < dlines { self.disk.as_ref()?.get(i).ok() } else { self.tail.get(i - dlines).copied() }
    }
    fn range(&self, a: usize, b: usize) -> Option<Vec<(u64, u32)>> {
        let total = self.len();
        let b = b.min(total);
        if a >= b { return Some(vec![]) }
        let mut out = Vec::with_capacity(b - a);
        let dlines = self.disk.as_ref().map_or(0, |d| d.lines);
        if a < dlines {
            self.disk.as_ref()?.get_range(a, b.min(dlines), &mut out).ok()?;
        }
        if b > dlines {
            out.extend_from_slice(&self.tail[a.saturating_sub(dlines)..b - dlines]);
        }
        Some(out)
    }
}

struct Inner {
    path: PathBuf,
    read: File,
    w: std::sync::Mutex<W>,
    idx: std::sync::RwLock<IdxStore>,
    held: std::sync::RwLock<std::collections::HashSet<usize>>,
    rows: std::sync::Mutex<RowCache>,
    att: std::sync::Mutex<AttachCache>,
}

/// Two-generation bounded cache of parsed `model::Row`s keyed by `(1-based seq, cut)`.
/// Log lines are immutable once written (except quarantine, which evicts the key).
#[derive(Default)]
struct RowCache {
    new: std::collections::HashMap<(u32, bool), std::sync::Arc<crate::model::Row>>,
    old: std::collections::HashMap<(u32, bool), std::sync::Arc<crate::model::Row>>,
    bytes: usize,
}
impl RowCache {
    const MAX: usize = 8192;
    const MAX_BYTES: usize = 16 << 20;
    fn approx_bytes(r: &crate::model::Row) -> usize {
        128 + r.id.len() + r.thread.len() + r.src.len() + r.role.len() + r.akind.len() + r.text.len()
    }
    fn get(&mut self, key: (u32, bool)) -> Option<std::sync::Arc<crate::model::Row>> {
        if let Some(v) = self.new.get(&key) { return Some(v.clone()) }
        let v = self.old.remove(&key)?;
        self.put(key, v.clone());
        Some(v)
    }
    fn put(&mut self, key: (u32, bool), row: std::sync::Arc<crate::model::Row>) {
        let sz = Self::approx_bytes(&row);
        if self.new.len() >= Self::MAX || self.bytes + sz > Self::MAX_BYTES {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
        if self.new.insert(key, row).is_none() { self.bytes += sz; }
    }
    fn evict(&mut self, seq: u32) {
        self.new.remove(&(seq, false)); self.new.remove(&(seq, true));
        self.old.remove(&(seq, false)); self.old.remove(&(seq, true));
    }
}

/// Two-generation bounded cache of `attachments_of(line)` lookups keyed by 0-based line index.
#[derive(Default)]
struct AttachCache {
    new: std::collections::HashMap<usize, Option<serde_json::Value>>,
    old: std::collections::HashMap<usize, Option<serde_json::Value>>,
}
impl AttachCache {
    const MAX: usize = 4096;
    fn get(&mut self, line: usize) -> Option<Option<serde_json::Value>> {
        if let Some(v) = self.new.get(&line) { return Some(v.clone()) }
        let v = self.old.remove(&line)?;
        self.put(line, v.clone());
        Some(v)
    }
    fn put(&mut self, line: usize, val: Option<serde_json::Value>) {
        if self.new.len() >= Self::MAX { self.old = std::mem::take(&mut self.new); }
        self.new.insert(line, val);
    }
    fn evict(&mut self, line: usize) { self.new.remove(&line); self.old.remove(&line); }
}
/// What a quarantined line reads as: an event no fold knows, so every fold passes over it. The log itself is never changed: the line keeps its place and its bytes.
pub const QUARANTINED: &str = "{\"$\":\"Quarantined\"}";
/// Tells the person a line was quarantined (set by guard.rs in the hub).
pub static ON_QUARANTINE: std::sync::OnceLock<fn(usize)> = std::sync::OnceLock::new();
/// Lines read and folded so far: while it moves, a long start is working, not hung (the guard reads the age of `guard/phase`, which guard.rs keeps fresh from this).
pub static PROGRESS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// (`BACKPLANE_FAULT=panic-line:<text>`, for test/guard/faults.sh: a fold panics on a line holding the text.)
fn fault_line() -> Option<&'static str> { static F: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new(); F.get_or_init(|| std::env::var("BACKPLANE_FAULT").ok().and_then(|v| v.strip_prefix("panic-line:").map(str::to_string))).as_deref() }
struct W { file: File, size: u64, torn: bool }

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        // the saved index (ckpt/index.bin) covers the first part of the log; only the bytes past it are scanned
        let (disk, mut size, mut bad) = match Self::load_index(path) {
            Some((d, sc, b)) => { crate::ckpt::saved("index", d.lines); (Some(d), sc, b) }
            None => (None, 0u64, 0usize),
        };
        let mut tail: Vec<(u64, u32)> = Vec::new();
        let mut torn_bytes = 0usize;
        if path.exists() {
            let mut f = File::open(path).with_context(|| format!("open {}", path.display()))?;
            { use std::io::Seek; f.seek(std::io::SeekFrom::Start(size))?; }
            let mut r = BufReader::with_capacity(1 << 20, f);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let n = r.read_until(b'\n', &mut buf)?;
                if n == 0 { break }
                if buf.last() != Some(&b'\n') { torn_bytes = n; size += n as u64; break } // after the last newline: not a line
                let body = &buf[..n - 1];
                PROGRESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if !body.is_empty() {
                    if body.len() > u32::MAX as usize || serde_json::from_str::<IgnoredAny>(&clean(&String::from_utf8_lossy(body))).is_err() { bad += 1; note_bad(path, size, body); } else { tail.push((size, body.len() as u32)) }
                }
                size += n as u64;
            }
        }
        let file = OpenOptions::new().create(true).read(true).append(true).open(path).with_context(|| format!("append {}", path.display()))?;
        let read = File::open(path)?;
        let held = held_lines(path);
        if !held.is_empty() { eprintln!("store: {} log line(s) are quarantined (see quarantine/ in the home)", held.len()); }
        Ok(Store { inner: std::sync::Arc::new(Inner { path: path.to_path_buf(), read, w: std::sync::Mutex::new(W { file, size, torn: torn_bytes > 0 }), idx: std::sync::RwLock::new(IdxStore { disk, tail }), held: std::sync::RwLock::new(held), rows: Default::default(), att: Default::default() }), torn_bytes, bad })
    }
    /// Run a fold over line `at` (0-based). A line that panics its fold is quarantined and the fold goes on: one bad record must not stop every start from here on, and this holds for
    /// every fold of the log, whichever thread it is on.
    pub fn fold(&self, at: usize, line: &str, f: impl FnOnce(&str)) {
        PROGRESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { if fault_line().map_or(false, |t| line.contains(t)) { panic!("BACKPLANE_FAULT: a fold panicked on line {}", at + 1) } f(line) }));
        if r.is_err() { self.quarantine(at, line); }
    }
    /// From now on this line reads as `QUARANTINED`, here and in every later start. A copy of it goes to `quarantine/lines.jsonl`; the log keeps the original.
    pub fn quarantine(&self, at: usize, line: &str) {
        if !self.inner.held.write().unwrap_or_else(|e| e.into_inner()).insert(at) { return }
        if let Ok(mut rc) = self.inner.rows.lock() { rc.evict((at + 1) as u32); }
        if let Ok(mut ac) = self.inner.att.lock() { ac.evict(at); }
        eprintln!("store: line {} of the log broke a fold: quarantined, the fold goes on", at + 1);
        let Some(q) = quarantine_dir(&self.inner.path) else { return };
        let _ = std::fs::create_dir_all(&q);
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(q.join("lines.jsonl")) { let _ = writeln!(f, "{}", serde_json::json!({"line": at + 1, "text": line})); }
        if let Some(f) = ON_QUARANTINE.get() { f(at + 1) }
    }
    fn is_held(&self, i: usize) -> bool { let h = self.inner.held.read().unwrap_or_else(|e| e.into_inner()); !h.is_empty() && h.contains(&i) }

    fn index_path(log: &Path) -> PathBuf { crate::ckpt::dir(log).join("index.bin") }
    /// The saved index, when it is the index of this log's first bytes: its head and the bytes it ended on hash as they did, and the log is not shorter.
    /// File: one JSON header line, then the offsets (u64 LE) and the lengths (u32 LE) of every line.
    /// Streamed and kept on disk via `pread` so millions of entries occupy ~0 MB of heap RAM.
    fn load_index(log: &Path) -> Option<(DiskIdx, u64, usize)> {
        let idx_file = File::open(Self::index_path(log)).ok()?;
        let flen = idx_file.metadata().ok()?.len();
        let head_n = flen.min(4096) as usize;
        let mut hbuf = vec![0u8; head_n];
        idx_file.read_exact_at(&mut hbuf, 0).ok()?;
        let nl = hbuf.iter().position(|b| *b == b'\n')?;
        let h: serde_json::Value = serde_json::from_slice(&hbuf[..nl]).ok()?;
        let (lines, scanned, bad) = (h["lines"].as_u64()? as usize, h["scanned"].as_u64()?, h["bad"].as_u64()? as usize);
        if h["v"].as_u64()? != crate::ckpt::VERSION { return None }
        let offs_off = (nl + 1) as u64;
        let body_len = (lines as u64).checked_mul(12)?;
        if flen != offs_off.checked_add(body_len)? { return None }
        let lens_off = offs_off + (lines as u64) * 8;
        // Streaming FNV-1a verification without loading the entire 45+ MB file into RAM.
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
        let f = File::open(log).ok()?;
        if f.metadata().ok()?.len() < scanned { return None }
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
    /// Save the index of the log as it is now (nothing when a torn tail waits for the next write). Appends wait only while the snapshot metadata is captured.
    pub fn save_index(&self) -> Result<usize> {
        let (disk_lines, tail_snap, size) = {
            let w = self.inner.w.lock().unwrap();
            if w.torn { return Ok(0) }
            let idx = self.inner.idx.read().unwrap();
            (idx.disk.as_ref().map_or(0, |d| d.lines), idx.tail.clone(), w.size)
        };
        let total = disk_lines + tail_snap.len();
        let k = size.min(4096) as usize;
        let take = |at: u64| -> Result<Vec<u8>> { let mut b = vec![0u8; k]; self.inner.read.read_exact_at(&mut b, at)?; Ok(b) };
        let (head, tail_fp) = (crate::ckpt::fnv(&take(0)?), crate::ckpt::fnv(&take(size - k as u64)?));
        let bad = self.bad;

        // Compute streaming FNV over [disk_offs, tail_offs, disk_lens, tail_lens] and stream directly to temp file.
        let mut sum = 0xcbf29ce484222325u64;
        let mut fnv_feed = |bytes: &[u8]| {
            for &b in bytes { sum ^= b as u64; sum = sum.wrapping_mul(0x100000001b3); }
        };
        let path = Self::index_path(&self.inner.path);
        if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
        let old_disk = if disk_lines > 0 { Some(File::open(&path)?) } else { None };
        let (old_offs_off, old_lens_off) = {
            let idx = self.inner.idx.read().unwrap();
            idx.disk.as_ref().map_or((0, 0), |d| (d.offs_off, d.lens_off))
        };
        let mut buf = vec![0u8; 256 * 1024];
        // Pass 1: checksum
        if let Some(ref f) = old_disk {
            let mut rem = (disk_lines as u64) * 8;
            let mut pos = old_offs_off;
            while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; fnv_feed(&buf[..n]); pos += n as u64; rem -= n as u64; }
        }
        for (o, _) in &tail_snap { fnv_feed(&o.to_le_bytes()); }
        if let Some(ref f) = old_disk {
            let mut rem = (disk_lines as u64) * 4;
            let mut pos = old_lens_off;
            while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; fnv_feed(&buf[..n]); pos += n as u64; rem -= n as u64; }
        }
        for (_, l) in &tail_snap { fnv_feed(&l.to_le_bytes()); }

        let header = format!("{{\"v\":{},\"lines\":{},\"scanned\":{},\"bad\":{},\"head\":{},\"tail\":{},\"sum\":{}}}\n", crate::ckpt::VERSION, total, size, bad, head, tail_fp, sum);
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let write_res = (|| -> std::io::Result<()> {
            let mut out = std::io::BufWriter::with_capacity(256 * 1024, File::create(&tmp)?);
            out.write_all(header.as_bytes())?;
            if let Some(ref f) = old_disk {
                let mut rem = (disk_lines as u64) * 8;
                let mut pos = old_offs_off;
                while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; out.write_all(&buf[..n])?; pos += n as u64; rem -= n as u64; }
            }
            for (o, _) in &tail_snap { out.write_all(&o.to_le_bytes())?; }
            if let Some(ref f) = old_disk {
                let mut rem = (disk_lines as u64) * 4;
                let mut pos = old_lens_off;
                while rem > 0 { let n = (rem as usize).min(buf.len()); f.read_exact_at(&mut buf[..n], pos)?; out.write_all(&buf[..n])?; pos += n as u64; rem -= n as u64; }
            }
            for (_, l) in &tail_snap { out.write_all(&l.to_le_bytes())?; }
            out.flush()
        })();
        drop(old_disk);
        if let Err(e) = write_res { let _ = std::fs::remove_file(&tmp); return Err(e.into()) }

        // Atomically swap index.bin and switch IdxStore to the new disk prefix (preserving any lines appended concurrently).
        {
            let mut idx = self.inner.idx.write().unwrap();
            idx.disk = None; // close old handle before rename (Windows safety)
            if let Err(e) = crate::plat::fs::rename(&tmp, &path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            let new_file = File::open(&path)?;
            let offs_off = header.len() as u64;
            let lens_off = offs_off + (total as u64) * 8;
            idx.disk = Some(DiskIdx { file: new_file, lines: total, offs_off, lens_off });
            let consumed = tail_snap.len().min(idx.tail.len());
            idx.tail.drain(..consumed);
            idx.tail.shrink_to_fit();
        }
        Ok(total)
    }
    pub fn len(&self) -> usize { self.inner.idx.read().unwrap().len() }
    pub fn path(&self) -> &Path { &self.inner.path }
    pub fn get(&self, i: usize) -> Result<String> {
        let (off, len) = self.inner.idx.read().unwrap().get(i).ok_or_else(|| anyhow::anyhow!("no line {i}"))?;
        if self.is_held(i) { return Ok(QUARANTINED.to_string()) }
        let mut b = vec![0u8; len as usize]; self.inner.read.read_exact_at(&mut b, off)?;
        Ok(clean(&String::from_utf8_lossy(&b)).into_owned())
    }
    /// Read multiple arbitrary 0-based lines in input order, coalescing nearby byte spans into batched `pread`s.
    pub fn get_many(&self, lines: &[usize]) -> Result<Vec<String>> {
        if lines.is_empty() { return Ok(Vec::new()) }
        if lines.len() == 1 { return Ok(vec![self.get(lines[0])?]) }
        let mut out = vec![String::new(); lines.len()];
        let mut spans: Vec<(usize, u64, u32)> = Vec::with_capacity(lines.len());
        {
            let idx = self.inner.idx.read().unwrap();
            let held = self.inner.held.read().unwrap_or_else(|e| e.into_inner());
            for (pos, &i) in lines.iter().enumerate() {
                let (off, len) = idx.get(i).ok_or_else(|| anyhow::anyhow!("no line {i}"))?;
                if !held.is_empty() && held.contains(&i) {
                    out[pos] = QUARANTINED.to_string();
                } else {
                    spans.push((pos, off, len));
                }
            }
        }
        if spans.is_empty() { return Ok(out) }
        spans.sort_unstable_by_key(|&(_, off, _)| off);
        const MAX_GAP: u64 = 64 * 1024;
        const MAX_CLUSTER: u64 = 2 * 1024 * 1024;
        let mut buf: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < spans.len() {
            let start = spans[i].1;
            let mut end = start + spans[i].2 as u64;
            let mut j = i + 1;
            while j < spans.len() {
                let next_off = spans[j].1;
                let next_end = next_off + spans[j].2 as u64;
                if next_off <= end + MAX_GAP && next_end.saturating_sub(start) <= MAX_CLUSTER {
                    if next_end > end { end = next_end; }
                    j += 1;
                } else {
                    break;
                }
            }
            let need = (end - start) as usize;
            buf.resize(need, 0);
            self.inner.read.read_exact_at(&mut buf, start)?;
            for &(pos, off, len) in &spans[i..j] {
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
    pub(crate) fn cache_row(&self, seq: u32, cut: bool, row: std::sync::Arc<crate::model::Row>) {
        if let Ok(mut rc) = self.inner.rows.lock() { rc.put((seq, cut), row); }
    }
    pub(crate) fn cached_attachments(&self, line: usize) -> Option<Option<serde_json::Value>> {
        self.inner.att.lock().ok()?.get(line)
    }
    pub(crate) fn cache_attachments(&self, line: usize, val: Option<serde_json::Value>) {
        if let Ok(mut ac) = self.inner.att.lock() { ac.put(line, val); }
    }
    /// Lines a..b (clamped), read in one pass over their byte range.
    pub fn range(&self, a: usize, b: usize) -> Result<Vec<String>> {
        let spans: Vec<(u64, u32)> = {
            let idx = self.inner.idx.read().unwrap();
            let s = idx.range(a, b).ok_or_else(|| anyhow::anyhow!("index read failed for {a}..{b}"))?;
            if s.is_empty() { return Ok(vec![]) }
            s
        };
        let (start, last) = (spans[0].0, *spans.last().unwrap());
        let mut buf = vec![0u8; (last.0 + last.1 as u64 - start) as usize]; self.inner.read.read_exact_at(&mut buf, start)?;
        Ok(spans.iter().enumerate().map(|(k, (off, len))| if self.is_held(a + k) { QUARANTINED.to_string() } else { clean(&String::from_utf8_lossy(&buf[(off - start) as usize..(off - start) as usize + *len as usize])).into_owned() }).collect())
    }
    pub fn all(&self) -> Vec<String> { self.range(0, self.len()).unwrap_or_default() }
    /// Durable before it returns; blocking (an fsync): call it from a blocking thread. Returns the index of the
    /// first line appended. One writer at a time; readers are not held up.
    pub fn append_many(&self, lines: &[&str]) -> Result<usize> {
        let mut w = self.inner.w.lock().unwrap();
        let mut buf = Vec::with_capacity(lines.iter().map(|l| l.len() + 1).sum::<usize>() + 1);
        if w.torn { buf.push(b'\n'); }
        let mut at = w.size + buf.len() as u64;
        let mut spans = Vec::with_capacity(lines.len());
        for l in lines { debug_assert!(!l.contains('\n')); spans.push((at, l.len() as u32)); buf.extend(l.as_bytes()); buf.push(b'\n'); at += l.len() as u64 + 1; }
        // A write that fails part way (ENOSPC, EFBIG, EIO) leaves a fragment: cut the file back to the last whole line before answering, or the
        // next append would glue onto the fragment and lose an acknowledged write. If even the cut fails, the next append starts with a newline.
        let wrote = w.file.write_all(&buf).and_then(|_| w.file.sync_data());
        if let Err(e) = wrote {
            let size = w.size;
            if w.file.set_len(size).is_err() { w.torn = true; }
            return Err(e.into());
        }
        w.size += buf.len() as u64; w.torn = false;
        let mut idx = self.inner.idx.write().unwrap(); let first = idx.len(); idx.tail.extend(spans);
        Ok(first)
    }
    pub fn append(&self, line: &str) -> Result<()> { self.append_many(&[line]).map(|_| ()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> crate::plat::tmp::TempFile { crate::plat::tmp::file("store", name) }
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
    // law store_torn_tail_newline: a torn tail is closed with a newline; a log ending in one, or empty, needs none
    #[test] fn store_torn_tail_newline() {
        for (bytes, closes) in [(&b"{\""[..], true), (&b"{\n"[..], false), (&b""[..], false)] {
            let p = tmp(&format!("nl{}", bytes.len())); std::fs::write(&p, bytes).unwrap();
            let s = Store::open(&p).unwrap(); s.append("{\"$\":\"Z\"}").unwrap();
            let text = String::from_utf8(std::fs::read(&p).unwrap()).unwrap();
            assert_eq!(text.starts_with(std::str::from_utf8(bytes).unwrap()) && text[bytes.len()..].starts_with('\n') && closes || !closes, true);
            assert_eq!(text.ends_with("{\"$\":\"Z\"}\n"), true);
        }
    }
    // law store_torn_tail_resyncs: the lines after a torn one read as they would without it
    #[test] fn store_torn_tail_resyncs() {
        let rest = ["{\"$\":\"A\",\"at\":1}", "{\"$\":\"B\",\"at\":2}"];
        for torn in ["{\"$\":\"T\",\"a", "{", "{\"$\""] {
            let (p1, p2) = (tmp("rs1"), tmp("rs2"));
            std::fs::write(&p1, format!("{torn}\n{}\n{}\n", rest[0], rest[1])).unwrap(); std::fs::write(&p2, format!("{}\n{}\n", rest[0], rest[1])).unwrap();
            assert_eq!(Store::open(&p1).unwrap().all(), Store::open(&p2).unwrap().all());
        }
    }
    // law store_load_append: a log read in two parts is the log read whole
    #[test] fn store_load_append() {
        let xs: Vec<String> = (0..7).map(|i| format!("{{\"$\":\"X\",\"at\":{i}}}")).collect();
        let ys: Vec<String> = (7..12).map(|i| format!("{{\"$\":\"Y\",\"at\":{i}}}")).collect();
        let whole = tmp("la-whole"); std::fs::write(&whole, xs.iter().chain(&ys).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let part = tmp("la-part"); std::fs::write(&part, xs.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let s = Store::open(&part).unwrap(); for y in &ys { s.append(y).unwrap(); }
        assert_eq!(Store::open(&part).unwrap().all(), Store::open(&whole).unwrap().all());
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
    #[test] fn lone_surrogates_become_replacement_characters() {
        assert_eq!(clean(r#"{"a":"x\ud83dy"}"#), r#"{"a":"x\ufffdy"}"#);   // lone high
        assert_eq!(clean(r#"{"a":"\ude42"}"#), r#"{"a":"\ufffd"}"#);          // lone low
        assert_eq!(clean(r#"{"a":"\ud83d\ude42"}"#), r#"{"a":"\ud83d\ude42"}"#); // a pair stays
        assert_eq!(clean(r#"{"a":"\\ud83d"}"#), r#"{"a":"\\ud83d"}"#);        // an escaped backslash is not an escape
        assert!(serde_json::from_str::<serde_json::Value>(&clean(r#"{"a":"\ud83d\u00e9"}"#)).is_ok());
    }
    // law outbox_fifo: a log goes oldest first from where the client was (OB.Join.from(["d","c","b","a"], 4, 1) == ["b","c","d"])
    #[test] fn outbox_fifo() {
        let p = tmp("fifo"); std::fs::write(&p, "{\"$\":\"a\"}\n{\"$\":\"b\"}\n{\"$\":\"c\"}\n{\"$\":\"d\"}\n").unwrap();
        let s = Store::open(&p).unwrap();
        assert_eq!(s.range(1, 4).unwrap(), vec!["{\"$\":\"b\"}", "{\"$\":\"c\"}", "{\"$\":\"d\"}"]);
        assert_eq!(s.range(4, 9).unwrap(), Vec::<String>::new());
    }
    #[test] fn unicode_and_blank_lines() {
        let p = tmp("uni"); std::fs::write(&p, "{\"$\":\"M\",\"text\":\"日本語🙂\"}\n\n{\"$\":\"N\"}\n").unwrap();
        let s = Store::open(&p).unwrap(); assert_eq!(s.len(), 2); assert!(s.all()[0].contains("日本語🙂"));
    }
    #[test] fn get_many_coalesces_preserves_order_and_quarantine_evicts_caches() {
        let d = crate::plat::tmp::dir("store-get-many");
        let p = d.join("events.jsonl");
        let mut raw = String::new();
        for i in 0..20 { raw.push_str(&format!("{{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"m{i}\",\"role\":\"user\",\"text\":\"body-{i}\",\"at\":{i}}}\n")); }
        std::fs::write(&p, raw).unwrap();
        let s = Store::open(&p).unwrap();
        let got = s.get_many(&[15, 2, 19, 0, 15]).unwrap();
        assert!(got[0].contains("body-15") && got[1].contains("body-2") && got[2].contains("body-19") && got[3].contains("body-0") && got[4].contains("body-15"));
        let dummy = std::sync::Arc::new(crate::model::Row { seq: 3, ord: 3, id: "m2".into(), thread: "t1".into(), src: String::new(), kind: "msg", role: "user".into(), akind: String::new(), text: "body-2".into(), at: 2 });
        s.cache_row(3, true, dummy);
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
}
