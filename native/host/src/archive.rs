//! Crash-safe, seekable multi-frame zstd event archive (`<home>/events-archive/`).
//!
//! Active `events.jsonl` stays a small hot tail (<100 MiB) while older prefixes are rotated into
//! immutable standard zstd segments (`seg-NNNNNN.jsonl.zst`), each composed of independent
//! ~256 KiB RFC-8878 zstd frames aligned on whole JSONL line boundaries.
//!
//! Properties:
//! - `zstdcat events-archive/seg-*.jsonl.zst && cat events.jsonl` reproduces the exact original
//!   `events.jsonl` byte-for-byte.
//! - Global 0-based valid line indices (`0..store.len()`) are strictly invariant across rotations,
//!   so `ckpt::fingerprint`, `model.bin`, `state.json`, `search.bin`, and `quarantine/lines.jsonl`
//!   remain 100% valid without rescans.
//! - Each segment has a compact binary seek index (`seg-NNNNNN.idx`): frame offsets stay in RAM
//!   (~5 KiB per 64 MiB segment), per-line `(off_in_frame, len)` pairs stay on disk via `pread`
//!   (0 heap RAM), and missing/corrupt `.idx` files are deterministically rebuilt from `.jsonl.zst`.
//! - Random reads decompress only the single ~256 KiB frame containing the requested line and
//!   cache recent frames in a bounded 2-generation cache (<= 8 MiB RAM).
use crate::plat::fs::FileExt;
use crate::store::clean;
use anyhow::{anyhow, Context, Result};
use rayon::prelude::*;
use serde::{de::IgnoredAny, Deserialize, Serialize};
use crate::plat::fs::{OpenOptionsExt, DirBuilderExt};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const ARCHIVE_DIR: &str = "events-archive";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const MANIFEST_NEXT: &str = "manifest.next";
pub const COMMIT_PENDING: &str = "commit.pending";
pub const IDX_MAGIC: &[u8; 8] = b"BPZIDX01";
pub const MANIFEST_VERSION: u64 = 1;

pub const DEFAULT_TRIGGER_BYTES: u64 = 96 * 1024 * 1024;
pub const DEFAULT_HOT_TARGET_BYTES: u64 = 48 * 1024 * 1024;
pub const DEFAULT_SEGMENT_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_FRAME_BYTES: usize = 256 * 1024;
pub const DEFAULT_MIN_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024;

/// `<home>/events-archive.since`: when a hub that knows archives first ran on a home that has none (`first_waits`), or `over` once the wait is.
pub const SINCE_FILE: &str = "events-archive.since";
/// How long that home's log stays whole. Hubs up to 0.16.5 read `events.jsonl` alone: gone back to after the first archive, they show no project, thread or bot.
pub const DEFAULT_FIRST_WAIT_SECS: u64 = 7 * 86400;
/// And never this early in a hub's life, however long ago the note is: whoever went back and updates again after more than a week can have to go back once more,
/// and an update that fails does so in its first minutes.
pub const FIRST_UP: std::time::Duration = std::time::Duration::from_secs(600);
/// A wait that seems to have lasted this much longer than it has to is a clock that was set, not time that passed.
const FIRST_WAIT_CLOCK: u64 = 60 * 86400;

#[derive(Clone, Debug)]
pub struct CompactConfig {
    /// Compact when active `events.jsonl` exceeds this size in bytes.
    pub trigger_bytes: u64,
    /// Target maximum size of the active hot tail after compaction.
    pub hot_target_bytes: u64,
    /// Target uncompressed size per `.jsonl.zst` archive segment.
    pub segment_bytes: u64,
    /// Target uncompressed size per independent zstd frame inside a segment.
    pub frame_bytes: usize,
    /// Minimum prefix bytes required before creating a new archive segment.
    pub min_archive_bytes: u64,
    /// How long after the first start a home without an archive waits for its first one (`first_waits`); 0: no wait at all, `FIRST_UP` neither.
    pub first_wait_secs: u64,
}

impl Default for CompactConfig {
    fn default() -> Self {
        Self {
            trigger_bytes: DEFAULT_TRIGGER_BYTES,
            hot_target_bytes: DEFAULT_HOT_TARGET_BYTES,
            segment_bytes: DEFAULT_SEGMENT_BYTES,
            frame_bytes: DEFAULT_FRAME_BYTES,
            min_archive_bytes: DEFAULT_MIN_ARCHIVE_BYTES,
            first_wait_secs: DEFAULT_FIRST_WAIT_SECS,
        }
    }
}

impl CompactConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Some(mb) = env_u64("BACKPLANE_COMPACT_TRIGGER_MB") {
            cfg.trigger_bytes = mb.saturating_mul(1024 * 1024);
        }
        if let Some(mb) = env_u64("BACKPLANE_COMPACT_TARGET_MB") {
            cfg.hot_target_bytes = mb.saturating_mul(1024 * 1024);
        }
        if let Some(mb) = env_u64("BACKPLANE_COMPACT_SEGMENT_MB") {
            cfg.segment_bytes = mb.max(1).saturating_mul(1024 * 1024);
        }
        if let Some(secs) = env_u64("BACKPLANE_COMPACT_FIRST_WAIT_SECS") {
            cfg.first_wait_secs = secs;
        }
        if cfg.hot_target_bytes > cfg.trigger_bytes {
            cfg.hot_target_bytes = cfg.trigger_bytes / 2;
        }
        cfg
    }

    pub fn disabled_by_env() -> bool {
        std::env::var("BACKPLANE_COMPACT_DISABLED").as_deref() == Ok("1")
    }
}

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchiveStats {
    pub segments: usize,
    pub archived_lines: usize,
    pub archived_bad: usize,
    pub archived_raw_bytes: u64,
    pub archived_zst_bytes: u64,
    pub hot_lines: usize,
    pub hot_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactReport {
    pub compacted: bool,
    pub segments_written: usize,
    pub lines_archived: usize,
    pub raw_bytes_archived: u64,
    pub zst_bytes_written: u64,
    pub hot_bytes_before: u64,
    pub hot_bytes_after: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SegmentMeta {
    pub id: u64,
    pub file: String,
    pub idx: String,
    pub first_line: usize,
    pub lines: usize,
    pub bad: usize,
    pub raw_bytes: u64,
    pub zst_bytes: u64,
    pub raw_fnv: u64,
    pub first_line_fnv: u64,
    pub last_line_fnv: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub v: u64,
    pub segments: Vec<SegmentMeta>,
    pub archived_lines: usize,
    pub archived_bad: usize,
    pub archived_raw_bytes: u64,
    pub hot_head_fnv: u64,
    pub hot_head_len: usize,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            v: MANIFEST_VERSION,
            segments: Vec::new(),
            archived_lines: 0,
            archived_bad: 0,
            archived_raw_bytes: 0,
            hot_head_fnv: 0,
            hot_head_len: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommitPending {
    pub v: u64,
    pub hot_tmp: String,
    pub cut_byte_offset: u64,
    pub new_segment_ids: Vec<u64>,
    pub new_archived_lines: usize,
    pub new_hot_size: u64,
    pub new_hot_head_fnv: u64,
    pub new_hot_head_len: usize,
    pub new_manifest_fnv: u64,
}

/// Fault injection hook for deterministic crash-recovery tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashPoint {
    AfterSegmentsBeforePending,
    AfterPendingBeforeHotSwap,
    FailStepARename,
    AfterHotSwapBeforeManifestSwap,
    AfterManifestSwapBeforePendingRemove,
    FailReopen,
    DenyBoth,
    DenyArchive,
}

pub fn archive_dir(log: &Path) -> PathBuf {
    log.parent().unwrap_or(Path::new(".")).join(ARCHIVE_DIR)
}

/// Whether a home that has no archive yet still waits for its first one, `now` in seconds. The first call writes the time down, in a file beside the log: the
/// archive's own folder is cleaned at every start, a checkpoint can be thrown away, and a hub from before archives leaves a file it does not know alone.
/// The wait's end is written down too, so a log that grows past the trigger much later moves at once.
/// The clock may have been wrong then or be wrong now: a time ahead of now by more than the wait, or one far longer ago than the wait takes, counts as now.
pub fn first_waits(log: &Path, now: u64, wait: u64) -> std::io::Result<bool> {
    const OVER: &str = "over";
    if wait == 0 { return Ok(false) }
    let path = log.with_file_name(SINCE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData) => String::new(),
        Err(e) => return Err(e),
    };
    if text.trim() == OVER { return Ok(false) }
    let since = text.trim().parse::<u64>().ok().filter(|s| *s <= now.saturating_add(wait) && now.saturating_sub(*s) <= wait.saturating_add(FIRST_WAIT_CLOCK));
    match since {
        Some(s) if now.saturating_sub(s) < wait => Ok(true),
        Some(_) => write_synced_atomic(&path, OVER.as_bytes()).map(|()| false),
        None => write_synced_atomic(&path, now.to_string().as_bytes()).map(|()| true),
    }
}

pub fn seg_filename(id: u64) -> String {
    format!("seg-{id:06}.jsonl.zst")
}

pub fn idx_filename(id: u64) -> String {
    format!("seg-{id:06}.idx")
}

fn fnv_init() -> u64 {
    0xcbf29ce484222325u64
}

fn fnv_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn sync_dir_best_effort(dir: &Path) {
    let _ = crate::plat::fs::sync_dir(dir);
}

pub fn write_synced_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let r = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).truncate(true).create(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        crate::plat::fs::rename(&tmp, path)?;
        if let Some(d) = path.parent() {
            sync_dir_best_effort(d);
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

pub fn write_synced_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    let mut f = OpenOptions::new().write(true).truncate(true).create(true).mode(0o600).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct FrameEntry {
    zst_off: u64,
    zst_len: u32,
    raw_len: u32,
    first_line: u32,
}

const IDX_HEADER_BYTES: u64 = 32;
const FRAME_ENTRY_BYTES: u64 = 20;
const LINE_ENTRY_BYTES: u64 = 8;

pub struct SegmentReader {
    meta: SegmentMeta,
    zst_file: File,
    idx_file: File,
    frames: Vec<FrameEntry>,
    lines_off: u64,
}

impl SegmentReader {
    fn open(dir: &Path, meta: SegmentMeta) -> Result<Self> {
        Self::open_as(dir, meta, false)
    }

    /// `read_only`: a damaged `.idx` is an error, not something to rebuild.
    fn open_as(dir: &Path, meta: SegmentMeta, read_only: bool) -> Result<Self> {
        let zst_path = dir.join(&meta.file);
        let idx_path = dir.join(&meta.idx);
        let zst_file = File::open(&zst_path)
            .with_context(|| format!("open archive segment {}", zst_path.display()))?;
        let parsed = Self::load_idx(&idx_path, &meta).or_else(|e| {
            if read_only {
                return Err(e.context(format!("read {}", idx_path.display())));
            }
            // Self-heal: rebuild .idx deterministically from .jsonl.zst if missing or corrupt.
            rebuild_idx_from_zst(&zst_path, &idx_path, &meta)?;
            Self::load_idx(&idx_path, &meta)
        })?;
        Ok(Self {
            meta,
            zst_file,
            idx_file: parsed.0,
            frames: parsed.1,
            lines_off: parsed.2,
        })
    }

    fn load_idx(idx_path: &Path, meta: &SegmentMeta) -> Result<(File, Vec<FrameEntry>, u64)> {
        let f = File::open(idx_path)?;
        let flen = f.metadata()?.len();
        if flen < IDX_HEADER_BYTES + 8 {
            return Err(anyhow!("idx too short"));
        }
        let mut hdr = [0u8; IDX_HEADER_BYTES as usize];
        f.read_exact_at(&mut hdr, 0)?;
        if &hdr[0..8] != IDX_MAGIC {
            return Err(anyhow!("bad idx magic"));
        }
        let lines = crate::ckpt::le64(&hdr, 8) as usize;
        let bad = crate::ckpt::le64(&hdr, 16) as usize;
        let nframes = crate::ckpt::le32(&hdr, 24) as usize;
        if lines != meta.lines || bad != meta.bad {
            return Err(anyhow!("idx metadata mismatch"));
        }
        let frames_bytes = (nframes as u64).checked_mul(FRAME_ENTRY_BYTES).ok_or_else(|| anyhow!("overflow"))?;
        let lines_off = IDX_HEADER_BYTES.checked_add(frames_bytes).ok_or_else(|| anyhow!("overflow"))?;
        let lines_bytes = (lines as u64).checked_mul(LINE_ENTRY_BYTES).ok_or_else(|| anyhow!("overflow"))?;
        let expected_len = lines_off
            .checked_add(lines_bytes)
            .and_then(|v| v.checked_add(8))
            .ok_or_else(|| anyhow!("overflow"))?;
        if flen != expected_len {
            return Err(anyhow!("idx length mismatch: got {flen}, want {expected_len}"));
        }
        // Streaming FNV-64 verification over [0 .. flen - 8].
        let mut trailer = [0u8; 8];
        f.read_exact_at(&mut trailer, flen - 8)?;
        let want_sum = u64::from_le_bytes(trailer);
        let mut h = fnv_init();
        let mut pos = 0u64;
        let body_end = flen - 8;
        let mut chunk = vec![0u8; 256 * 1024];
        while pos < body_end {
            let n = ((body_end - pos) as usize).min(chunk.len());
            f.read_exact_at(&mut chunk[..n], pos)?;
            h = fnv_update(h, &chunk[..n]);
            pos += n as u64;
        }
        if h != want_sum {
            return Err(anyhow!("idx checksum mismatch"));
        }
        let mut fbuf = vec![0u8; frames_bytes as usize];
        if !fbuf.is_empty() {
            f.read_exact_at(&mut fbuf, IDX_HEADER_BYTES)?;
        }
        let mut frames = Vec::with_capacity(nframes);
        for i in 0..nframes {
            let o = i * (FRAME_ENTRY_BYTES as usize);
            frames.push(FrameEntry {
                zst_off: crate::ckpt::le64(&fbuf, o),
                zst_len: crate::ckpt::le32(&fbuf, o + 8),
                raw_len: crate::ckpt::le32(&fbuf, o + 12),
                first_line: crate::ckpt::le32(&fbuf, o + 16),
            });
        }
        Ok((f, frames, lines_off))
    }

    fn frame_for_local_line(&self, local_line: usize) -> Option<usize> {
        if self.frames.is_empty() || local_line >= self.meta.lines {
            return None;
        }
        let target = local_line as u32;
        // Find the last frame with first_line <= target.
        // Note: a frame could contain only bad lines (no valid lines), so its first_line equals
        // the next frame's first_line; partition_point(|f| f.first_line <= target) skips empty frames!
        let pp = self.frames.partition_point(|f| f.first_line <= target);
        pp.checked_sub(1)
    }

    fn line_span(&self, local_line: usize) -> Result<(u32, u32)> {
        #[cfg(test)]
        batch_tests::record(local_line, 1);
        let mut b = [0u8; 8];
        self.idx_file
            .read_exact_at(&mut b, self.lines_off + (local_line as u64) * LINE_ENTRY_BYTES)?;
        Ok((crate::ckpt::le32(&b, 0), crate::ckpt::le32(&b, 4)))
    }

    fn line_spans_range_into(&self, a: usize, b: usize, buf: &mut Vec<u8>) -> Result<()> {
        let n = b.saturating_sub(a);
        if n == 0 {
            buf.clear();
            return Ok(());
        }
        #[cfg(test)]
        batch_tests::record(a, n);
        buf.resize(n * (LINE_ENTRY_BYTES as usize), 0);
        self.idx_file
            .read_exact_at(buf, self.lines_off + (a as u64) * LINE_ENTRY_BYTES)?;
        Ok(())
    }

    fn line_spans_range(&self, a: usize, b: usize) -> Result<Vec<(u32, u32)>> {
        let n = b.saturating_sub(a);
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut buf = Vec::new();
        self.line_spans_range_into(a, b, &mut buf)?;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push((crate::ckpt::le32(&buf, i * 8), crate::ckpt::le32(&buf, i * 8 + 4)));
        }
        Ok(out)
    }

    fn decode_frame(&self, frame_idx: usize) -> Result<Arc<Vec<u8>>> {
        thread_local! {
            static FRAME_DECODER: std::cell::RefCell<(ruzstd::decoding::FrameDecoder, Vec<u8>)> =
                std::cell::RefCell::new((ruzstd::decoding::FrameDecoder::new(), Vec::new()));
        }
        let fe = self
            .frames
            .get(frame_idx)
            .ok_or_else(|| anyhow!("frame {frame_idx} out of range"))?;
        let zst_len = fe.zst_len as usize;
        let raw_len = fe.raw_len as usize;
        if raw_len == 0 && zst_len == 0 {
            return Ok(Arc::new(Vec::new()));
        }
        FRAME_DECODER.with(|cell| {
            let mut guard = cell.borrow_mut();
            let (dec, compressed) = &mut *guard;
            compressed.resize(zst_len, 0);
            let read_res = self.zst_file.read_exact_at(compressed, fe.zst_off);
            let res = read_res.map_err(anyhow::Error::from).and_then(|()| {
                let mut raw = vec![0u8; raw_len];
                let written = dec.decode_all(compressed, &mut raw).map_err(|e| {
                    anyhow!("zstd decode seg {} frame {frame_idx}: {e}", self.meta.id)
                })?;
                if written != raw_len {
                    return Err(anyhow!(
                        "zstd frame {} length mismatch: got {}, want {}",
                        frame_idx,
                        written,
                        raw_len
                    ));
                }
                Ok(Arc::new(raw))
            });
            if compressed.capacity() > 4 * 1024 * 1024 {
                *compressed = Vec::new();
            }
            res
        })
    }
}

/// Bounded two-generation cache of decompressed ~256 KiB zstd frames (<= 32 MiB RAM per gen).
#[derive(Default)]
struct FrameCache {
    new: HashMap<(u64, u32), Arc<Vec<u8>>>,
    old: HashMap<(u64, u32), Arc<Vec<u8>>>,
    bytes: usize,
}

impl FrameCache {
    const MAX_FRAMES: usize = 128;
    const MAX_BYTES: usize = 32 * 1024 * 1024;

    fn get(&mut self, key: (u64, u32)) -> Option<Arc<Vec<u8>>> {
        if let Some(v) = self.new.get(&key) {
            return Some(v.clone());
        }
        let v = self.old.remove(&key)?;
        self.put(key, v.clone());
        Some(v)
    }

    fn put(&mut self, key: (u64, u32), data: Arc<Vec<u8>>) {
        let sz = data.len();
        if self.new.len() >= Self::MAX_FRAMES || self.bytes + sz > Self::MAX_BYTES {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
        if self.new.insert(key, data).is_none() {
            self.bytes += sz;
        }
    }
}

pub struct Archive {
    manifest: Manifest,
    segments: Vec<Arc<SegmentReader>>,
    cache: Arc<Mutex<FrameCache>>,
}

impl Archive {
    pub fn empty() -> Self {
        Self {
            manifest: Manifest::default(),
            segments: Vec::new(),
            cache: Arc::new(Mutex::new(FrameCache::default())),
        }
    }

    /// Open and verify a batch of newly written segments (called lock-free in Phase 1).
    pub fn open_segments(dir: &Path, metas: &[SegmentMeta]) -> Result<Vec<Arc<SegmentReader>>> {
        let mut readers = Vec::with_capacity(metas.len());
        for meta in metas {
            readers.push(Arc::new(SegmentReader::open(dir, meta.clone())?));
        }
        Ok(readers)
    }

    /// Construct the next `Archive` in O(1) under the Phase 2 write lock by reusing existing
    /// `Arc<SegmentReader>` handles and the warm `FrameCache`.
    pub fn with_appended(
        &self,
        new_manifest: Manifest,
        new_readers: Vec<Arc<SegmentReader>>,
    ) -> Arc<Self> {
        let mut segments = Vec::with_capacity(self.segments.len() + new_readers.len());
        segments.extend(self.segments.iter().cloned());
        segments.extend(new_readers);
        Arc::new(Self {
            manifest: new_manifest,
            segments,
            cache: self.cache.clone(),
        })
    }

    pub fn archived_lines(&self) -> usize {
        self.manifest.archived_lines
    }

    pub fn archived_bad(&self) -> usize {
        self.manifest.archived_bad
    }

    pub fn archived_raw_bytes(&self) -> u64 {
        self.manifest.archived_raw_bytes
    }

    pub fn archived_zst_bytes(&self) -> u64 {
        self.manifest.segments.iter().map(|s| s.zst_bytes).sum()
    }

    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn next_segment_id(&self) -> u64 {
        self.manifest.segments.last().map_or(1, |s| s.id + 1)
    }

    /// Recover any interrupted compaction and open all committed archive segments.
    pub fn recover_and_open(log_path: &Path) -> Result<Self> {
        let dir = archive_dir(log_path);
        if !present(&dir)? {
            return Ok(Self::empty());
        }
        let pending = dir.join(COMMIT_PENDING);
        let recovering = present(&pending)?;
        if recovering { recover_pending(log_path, &dir, &pending)?; }
        let manifest_path = dir.join(MANIFEST_FILE);
        if !present(&manifest_path)? {
            if recovering { clear_pending(&dir)?; }
            cleanup_orphans(log_path, &dir, &Manifest::default());
            return Ok(Self::empty());
        }
        let raw = std::fs::read(&manifest_path)
            .with_context(|| format!("read {}", manifest_path.display()))?;
        let manifest: Manifest = serde_json::from_slice(&raw)
            .with_context(|| format!("parse {}", manifest_path.display()))?;
        if manifest.v != MANIFEST_VERSION {
            return Err(anyhow!("unsupported archive manifest version {}", manifest.v));
        }
        // Only now can cleanup remove the staged files without changing what a retry sees.
        if recovering { clear_pending(&dir)?; }
        cleanup_orphans(log_path, &dir, &manifest);
        Self::of_manifest(&dir, manifest, false)
    }

    /// The archive as its owner has it now, for a reader beside the hub that owns it: nothing is recovered, cleaned up or rebuilt. The manifest's bytes go to `settled`
    /// once the hot log is open as well, which says whether the two belong together.
    pub fn open_read_only(log_path: &Path) -> Result<(Self, Option<Vec<u8>>)> {
        let dir = archive_dir(log_path);
        if !present(&dir)? {
            return Ok((Self::empty(), None));
        }
        let raw = match std::fs::read(dir.join(MANIFEST_FILE)) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Self::empty(), None)),
            Err(e) => return Err(e.into()),
        };
        let manifest: Manifest = serde_json::from_slice(&raw).context("parse the archive's manifest")?;
        if manifest.v != MANIFEST_VERSION {
            return Err(anyhow!("unsupported archive manifest version {}", manifest.v));
        }
        Ok((Self::of_manifest(&dir, manifest, true)?, Some(raw)))
    }

    /// Whether a hot log opened AFTER the manifest `raw` was read is that manifest's own. A cutover writes `commit.pending`, swaps the hot log, swaps the manifest, removes
    /// `commit.pending`: so a hot log from after a swap, with the manifest from before it, always shows here as a pending commit or, once that is gone, as another manifest.
    /// The order of the two reads below matters.
    pub fn settled(log_path: &Path, raw: Option<&[u8]>, hot: &File) -> Result<bool> {
        let dir = archive_dir(log_path);
        if present(&dir.join(COMMIT_PENDING))? {
            return Ok(false);
        }
        let now = match std::fs::read(dir.join(MANIFEST_FILE)) {
            Ok(raw) => Some(raw),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if now.as_deref() != raw {
            return Ok(false);
        }
        // and the manifest says how the hot log it was written with begins
        let Some(raw) = raw else { return Ok(true) };
        let m: Manifest = serde_json::from_slice(raw)?;
        if hot.metadata()?.len() < m.hot_head_len as u64 {
            return Ok(false);
        }
        Ok(head_fingerprint(hot, m.hot_head_len as u64)? == (m.hot_head_fnv, m.hot_head_len))
    }

    fn of_manifest(dir: &Path, manifest: Manifest, read_only: bool) -> Result<Self> {
        let mut segments = Vec::with_capacity(manifest.segments.len());
        let mut expected_line = 0usize;
        for meta in &manifest.segments {
            if meta.first_line != expected_line {
                return Err(anyhow!(
                    "archive manifest discontinuity at seg {}: got first_line {}, want {}",
                    meta.id,
                    meta.first_line,
                    expected_line
                ));
            }
            expected_line += meta.lines;
            segments.push(Arc::new(SegmentReader::open_as(dir, meta.clone(), read_only)?));
        }
        if expected_line != manifest.archived_lines {
            return Err(anyhow!(
                "archive manifest line count mismatch: sum {expected_line} != {}",
                manifest.archived_lines
            ));
        }
        Ok(Self {
            manifest,
            segments,
            cache: Arc::new(Mutex::new(FrameCache::default())),
        })
    }

    fn find_segment(&self, global_line: usize) -> Option<usize> {
        if self.segments.is_empty() || global_line >= self.manifest.archived_lines {
            return None;
        }
        let pp = self
            .segments
            .partition_point(|s| s.meta.first_line <= global_line);
        pp.checked_sub(1)
    }

    fn get_frame(&self, seg_idx: usize, frame_idx: usize) -> Result<Arc<Vec<u8>>> {
        let seg = &self.segments[seg_idx];
        let key = (seg.meta.id, frame_idx as u32);
        if let Some(hit) = self.cache.lock().unwrap().get(key) {
            return Ok(hit);
        }
        let decoded = seg.decode_frame(frame_idx)?;
        self.cache.lock().unwrap().put(key, decoded.clone());
        Ok(decoded)
    }

    pub fn get(&self, global_line: usize) -> Result<String> {
        let seg_idx = self
            .find_segment(global_line)
            .ok_or_else(|| anyhow!("archived line {global_line} out of range"))?;
        let seg = &self.segments[seg_idx];
        let local_line = global_line - seg.meta.first_line;
        let frame_idx = seg
            .frame_for_local_line(local_line)
            .ok_or_else(|| anyhow!("frame missing for archived line {global_line}"))?;
        let (off, len) = seg.line_span(local_line)?;
        let raw = self.get_frame(seg_idx, frame_idx)?;
        let slice = raw
            .get(off as usize..(off as usize + len as usize))
            .ok_or_else(|| anyhow!("line span out of bounds in frame"))?;
        Ok(clean(&String::from_utf8_lossy(slice)).into_owned())
    }

    /// Read arbitrary archived lines, coalescing requests by `(seg_idx, frame_idx)` so each
    /// compressed frame is decoded at most once, and decompressing multiple uncached frames in parallel,
    /// `MAX_UNPACKED` at a time: each group's lines are copied out before the next group is unpacked.
    pub fn get_many(&self, reqs: &[(usize, usize)], out: &mut [String]) -> Result<()> {
        if reqs.is_empty() {
            return Ok(());
        }
        let mut grouped: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(reqs.len());
        for &(out_pos, global_line) in reqs {
            let seg_idx = self
                .find_segment(global_line)
                .ok_or_else(|| anyhow!("archived line {global_line} out of range"))?;
            let seg = &self.segments[seg_idx];
            let local_line = global_line - seg.meta.first_line;
            let frame_idx = seg
                .frame_for_local_line(local_line)
                .ok_or_else(|| anyhow!("frame missing for archived line {global_line}"))?;
            grouped.push((seg_idx, frame_idx, local_line, out_pos));
        }
        grouped.sort_unstable_by_key(|&(s, f, l, _)| (s, f, l));

        // Collect unique (seg_idx, frame_idx) spans and resolve cached hits in one lock.
        let mut groups: Vec<(usize, usize, usize, usize)> = Vec::new();
        {
            let mut i = 0;
            while i < grouped.len() {
                let (s, f, _, _) = grouped[i];
                let mut j = i + 1;
                while j < grouped.len() && grouped[j].0 == s && grouped[j].1 == f {
                    j += 1;
                }
                groups.push((s, f, i, j));
                i = j;
            }
        }
        let mut frames: Vec<Option<Arc<Vec<u8>>>> = vec![None; groups.len()];
        {
            let mut cache = self.cache.lock().unwrap();
            for (gi, &(seg_idx, frame_idx, _, _)) in groups.iter().enumerate() {
                let key = (self.segments[seg_idx].meta.id, frame_idx as u32);
                frames[gi] = cache.get(key);
            }
        }
        let mut cached = 0;
        for (groups, frames) in groups.chunks(Self::MAX_UNPACKED).zip(frames.chunks_mut(Self::MAX_UNPACKED)) {
            self.copy_lines(&grouped, groups, frames, &mut cached, out)?;
            frames.fill(None);
        }
        Ok(())
    }

    /// The most frames one `get_many` holds unpacked beside the cache's (~32 MiB).
    const MAX_UNPACKED: usize = FrameCache::MAX_FRAMES;

    /// One step of `get_many`: unpack those of `groups` (frame spans of `grouped`) that `frames` lacks and copy their
    /// lines to `out`. `cached` counts the frames this read has put in the cache.
    fn copy_lines(
        &self,
        grouped: &[(usize, usize, usize, usize)],
        groups: &[(usize, usize, usize, usize)],
        frames: &mut [Option<Arc<Vec<u8>>>],
        cached: &mut usize,
        out: &mut [String],
    ) -> Result<()> {
        let misses: Vec<(usize, usize, usize)> = groups.iter().enumerate()
            .filter(|&(gi, _)| frames[gi].is_none())
            .map(|(gi, &(seg_idx, frame_idx, _, _))| (gi, seg_idx, frame_idx))
            .collect();
        #[cfg(test)]
        batch_tests::unpacked(misses.len());
        if misses.len() == 1 {
            let (gi, seg_idx, frame_idx) = misses[0];
            let decoded = self.segments[seg_idx].decode_frame(frame_idx)?;
            let key = (self.segments[seg_idx].meta.id, frame_idx as u32);
            if *cached < FrameCache::MAX_FRAMES {
                *cached += 1;
                self.cache.lock().unwrap().put(key, decoded.clone());
            }
            frames[gi] = Some(decoded);
        } else if misses.len() > 1 {
            let decoded: Vec<Result<(usize, (u64, u32), Arc<Vec<u8>>)>> = misses
                .par_iter()
                .map(|&(gi, seg_idx, frame_idx)| {
                    let seg = &self.segments[seg_idx];
                    let data = seg.decode_frame(frame_idx)?;
                    Ok((gi, (seg.meta.id, frame_idx as u32), data))
                })
                .collect();
            let mut to_cache: Vec<((u64, u32), Arc<Vec<u8>>)> = Vec::with_capacity(decoded.len().min(FrameCache::MAX_FRAMES));
            for res in decoded {
                let (gi, key, data) = res?;
                if *cached < FrameCache::MAX_FRAMES {
                    *cached += 1;
                    to_cache.push((key, data.clone()));
                }
                frames[gi] = Some(data);
            }
            let mut cache = self.cache.lock().unwrap();
            for (key, data) in to_cache {
                cache.put(key, data);
            }
        }
        const MAX_IDX_GAP: usize = 128;
        const MAX_IDX_SPAN: usize = 256;
        let mut idx_buf: Vec<u8> = Vec::new();
        for (gi, &(seg_idx, _, start, end)) in groups.iter().enumerate() {
            let seg = &self.segments[seg_idx];
            let raw = frames[gi].as_ref().unwrap();
            // Coalesce nearby scattered or duplicate index entries within this frame into one
            // `pread` (up to `MAX_IDX_GAP` lines across a gap and `MAX_IDX_SPAN` lines = 2 KiB total).
            let mut i = start;
            while i < end {
                let first = grouped[i].2;
                let mut last = first;
                let mut j = i + 1;
                while j < end {
                    let next_l = grouped[j].2;
                    if next_l - last <= MAX_IDX_GAP && (next_l - first) < MAX_IDX_SPAN {
                        last = next_l;
                        j += 1;
                    } else {
                        break;
                    }
                }
                let span_len = last - first + 1;
                if span_len == 1 {
                    let (off, len) = seg.line_span(first)?;
                    let slice = raw
                        .get(off as usize..(off as usize + len as usize))
                        .ok_or_else(|| anyhow!("line span out of bounds in frame"))?;
                    let lossy = String::from_utf8_lossy(slice);
                    let text = clean(&lossy);
                    for &(_, _, _, out_pos) in &grouped[i..j] {
                        out[out_pos] = text.as_ref().to_string();
                    }
                } else {
                    seg.line_spans_range_into(first, last + 1, &mut idx_buf)?;
                    for &(_, _, local_line, out_pos) in &grouped[i..j] {
                        let rel = (local_line - first) * 8;
                        let off = crate::ckpt::le32(&idx_buf, rel);
                        let len = crate::ckpt::le32(&idx_buf, rel + 4);
                        let slice = raw
                            .get(off as usize..(off as usize + len as usize))
                            .ok_or_else(|| anyhow!("line span out of bounds in frame"))?;
                        out[out_pos] = clean(&String::from_utf8_lossy(slice)).into_owned();
                    }
                }
                i = j;
            }
        }
        Ok(())
    }

    /// Read contiguous archived lines `[a .. b)` (clamped to `archived_lines`), decoding each
    /// touched frame at most once (and in parallel when a range crosses multiple uncached frames).
    pub fn range(&self, a: usize, b: usize, is_held: impl Fn(usize) -> bool) -> Result<Vec<String>> {
        let b = b.min(self.manifest.archived_lines);
        if a >= b {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(b - a);
        let mut cur = a;
        while cur < b {
            let seg_idx = self
                .find_segment(cur)
                .ok_or_else(|| anyhow!("archived line {cur} out of range"))?;
            let seg = &self.segments[seg_idx];
            let seg_end = (seg.meta.first_line + seg.meta.lines).min(b);
            let local_start = cur - seg.meta.first_line;
            let local_end = seg_end - seg.meta.first_line;
            let spans = seg.line_spans_range(local_start, local_end)?;
            let f_start = seg
                .frame_for_local_line(local_start)
                .ok_or_else(|| anyhow!("frame missing for archived line {cur}"))?;
            let f_end = seg
                .frame_for_local_line(local_end - 1)
                .ok_or_else(|| anyhow!("frame missing for archived line {}", seg_end - 1))?;
            let nf = f_end - f_start + 1;
            // Collect only non-empty frames in [f_start..=f_end] that actually contain lines in [local_start..local_end).
            let mut frames: Vec<Option<Arc<Vec<u8>>>> = vec![None; nf];
            let mut misses: Vec<usize> = Vec::new();
            {
                let mut cache = self.cache.lock().unwrap();
                for rel in 0..nf {
                    let fidx = f_start + rel;
                    // Skip empty frames (frames containing only bad lines have same first_line as next frame).
                    if fidx + 1 < seg.frames.len() && seg.frames[fidx].first_line == seg.frames[fidx + 1].first_line {
                        continue;
                    }
                    let key = (seg.meta.id, fidx as u32);
                    if let Some(hit) = cache.get(key) {
                        frames[rel] = Some(hit);
                    } else {
                        misses.push(rel);
                    }
                }
            }
            if misses.len() == 1 {
                let rel = misses[0];
                let fidx = f_start + rel;
                let data = seg.decode_frame(fidx)?;
                self.cache.lock().unwrap().put((seg.meta.id, fidx as u32), data.clone());
                frames[rel] = Some(data);
            } else if misses.len() > 1 {
                let decoded: Vec<Result<(usize, Arc<Vec<u8>>)>> = misses
                    .par_iter()
                    .map(|&rel| Ok((rel, seg.decode_frame(f_start + rel)?)))
                    .collect();
                for res in decoded {
                    let (rel, data) = res?;
                    frames[rel] = Some(data);
                }
                // Avoid FrameCache pollution on sequential multi-frame scans (>= 4 frames):
                // keep only the last frame warm for boundary continuity with the next chunk.
                let mut cache = self.cache.lock().unwrap();
                if nf >= 4 {
                    if let Some(last_data) = frames[nf - 1].as_ref() {
                        cache.put((seg.meta.id, f_end as u32), last_data.clone());
                    }
                } else {
                    for &rel in &misses {
                        if let Some(data) = frames[rel].as_ref() {
                            cache.put((seg.meta.id, (f_start + rel) as u32), data.clone());
                        }
                    }
                }
            }
            let mut fidx = f_start;
            for (k, (off, len)) in spans.into_iter().enumerate() {
                let global_line = cur + k;
                if is_held(global_line) {
                    out.push(crate::store::QUARANTINED.to_string());
                    continue;
                }
                let local_line = local_start + k;
                while fidx + 1 < seg.frames.len()
                    && seg.frames[fidx + 1].first_line as usize <= local_line
                {
                    fidx += 1;
                }
                let frame_data = frames[fidx - f_start]
                    .as_ref()
                    .ok_or_else(|| anyhow!("frame {fidx} not decoded for archived line {global_line}"))?;
                let slice = frame_data
                    .get(off as usize..(off as usize + len as usize))
                    .ok_or_else(|| anyhow!("line span out of bounds in frame"))?;
                out.push(clean(&String::from_utf8_lossy(slice)).into_owned());
            }
            cur = seg_end;
        }
        Ok(out)
    }
}

fn present(p: &Path) -> Result<bool> { p.try_exists().with_context(|| format!("check {}", p.display())) }

pub(super) fn clear_pending(dir: &Path) -> Result<()> {
    let marker = dir.join(COMMIT_PENDING);
    if let Err(e) = std::fs::remove_file(&marker) {
        if e.kind() != std::io::ErrorKind::NotFound { return Err(e).with_context(|| format!("remove {}", marker.display())) }
    }
    sync_dir_best_effort(dir);
    Ok(())
}

/// A bad staged copy can be discarded before A. An I/O error says nothing about its contents.
fn verify_manifest_next(dir: &Path, manifest_next: &Path, cp: &CommitPending) -> Result<bool> {
    let bytes = std::fs::read(manifest_next).with_context(|| format!("read {}", manifest_next.display()))?;
    if crate::ckpt::fnv(&bytes) != cp.new_manifest_fnv { return Ok(false) }
    let Ok(m) = serde_json::from_slice::<Manifest>(&bytes) else { return Ok(false) };
    if m.v != MANIFEST_VERSION || m.archived_lines != cp.new_archived_lines { return Ok(false) }
    for s in &m.segments {
        if !present(&dir.join(&s.file))? { return Ok(false) }
    }
    Ok(true)
}

/// Verify a hot-tail file's size (exact if `exact`, else `>=`) and head fingerprint match `cp`.
fn verify_hot_file(path: &Path, cp: &CommitPending, exact: bool) -> Result<bool> {
    let f = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let sz = f.metadata().with_context(|| format!("check {}", path.display()))?.len();
    if sz < cp.new_hot_size || (exact && sz != cp.new_hot_size) { return Ok(false) }
    let head = head_fingerprint(&f, cp.new_hot_size).with_context(|| format!("read {}", path.display()))?;
    Ok(head == (cp.new_hot_head_fnv, cp.new_hot_head_len))
}

/// Finish A and B if needed. Leave marker and scratch cleanup to recover_and_open.
fn recover_pending(log_path: &Path, dir: &Path, pending: &Path) -> Result<()> {
    let raw = std::fs::read(pending).with_context(|| format!("read {}", pending.display()))?;
    // A torn marker precedes A. Only a successful read can establish that.
    let Ok(cp) = serde_json::from_slice::<CommitPending>(&raw) else { return Ok(()) };
    let next = dir.join(MANIFEST_NEXT);
    if !present(&next)? { return Ok(()) } // already committed or rolled back
    let home = log_path.parent().unwrap_or(Path::new("."));
    let tmp = home.join(&cp.hot_tmp);
    if present(&tmp)? {
        // An older writer could resume appending to the original log after A failed.
        // Prefer those extra bytes. A shorter log can still recover from a verified pair.
        let original = cp.cut_byte_offset.checked_add(cp.new_hot_size).context("invalid pending log size")?;
        let len = log_path.metadata().with_context(|| format!("check {}", log_path.display()))?.len();
        if len > original || !verify_manifest_next(dir, &next, &cp)? || !verify_hot_file(&tmp, &cp, true)? {
            return Ok(());
        }
        crate::plat::fs::rename(&tmp, log_path)?;
        sync_dir_best_effort(home);
    } else if !verify_manifest_next(dir, &next, &cp)? || !verify_hot_file(log_path, &cp, false)? {
        return Err(anyhow!("compaction recovery failed: manifest.next or swapped events.jsonl failed verification"));
    }
    crate::plat::fs::rename(&next, dir.join(MANIFEST_FILE))?;
    sync_dir_best_effort(dir);
    Ok(())
}

/// Remove unreferenced `.tmp.*`, `manifest.next`, `events.jsonl.compact.tmp.*`, and orphan segments.
fn cleanup_orphans(log_path: &Path, dir: &Path, manifest: &Manifest) {
    let mut keep: HashSet<&str> = HashSet::new();
    keep.insert(MANIFEST_FILE);
    for s in &manifest.segments {
        keep.insert(s.file.as_str());
        keep.insert(s.idx.as_str());
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for ent in rd.flatten() {
            let name = ent.file_name();
            let s = name.to_string_lossy();
            if !keep.contains(s.as_ref()) {
                let _ = std::fs::remove_file(ent.path());
            }
        }
    }
    if let Some(home) = log_path.parent() {
        let base = log_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("events.jsonl");
        let prefix = format!("{base}.compact.tmp.");
        if let Ok(rd) = std::fs::read_dir(home) {
            for ent in rd.flatten() {
                if ent.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = std::fs::remove_file(ent.path());
                }
            }
        }
    }
}

struct RawFrame {
    raw: Vec<u8>,
    spans: Vec<(u32, u32)>,
    first_line: u32,
}

/// Write one or more seekable multi-frame `.jsonl.zst` + `.idx` segments covering
/// `log_path[0 .. cut_byte_offset)`. All files are synced and renamed into `dir`,
/// but `manifest.json` is NOT modified yet.
pub fn write_segments_for_prefix(
    log_path: &Path,
    cut_byte_offset: u64,
    start_seg_id: u64,
    start_global_line: usize,
    cfg: &CompactConfig,
) -> Result<Vec<SegmentMeta>> {
    let dir = archive_dir(log_path);
    #[cfg(unix)]
    let mode = history_mode(log_path)?;
    // A new archive must be traversable by the log's existing readers even
    // under a private umask. Leave an existing directory's policy alone.
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let read = mode & 0o044;
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700 | read | (read >> 2)))?;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
        Err(e) => return Err(e.into()),
    }

    let f = File::open(log_path).with_context(|| format!("open {}", log_path.display()))?;
    let mut reader = BufReader::with_capacity(1 << 20, f.take(cut_byte_offset));
    let mut out_metas = Vec::new();
    let mut seg_id = start_seg_id;
    let mut global_line = start_global_line;
    let mut consumed = 0u64;
    let mut line_buf = Vec::with_capacity(4096);

    while consumed < cut_byte_offset {
        let seg_target = cfg.segment_bytes.max(1);
        let zst_name = seg_filename(seg_id);
        let idx_name = idx_filename(seg_id);
        let zst_tmp = dir.join(format!("{zst_name}.tmp.{}", std::process::id()));
        let idx_tmp = dir.join(format!("{idx_name}.tmp.{}", std::process::id()));

        let mut zst_out = BufWriter::with_capacity(256 * 1024, OpenOptions::new().write(true).truncate(true).create(true).mode(0o600).open(&zst_tmp)?);
        let mut frames_meta: Vec<FrameEntry> = Vec::new();
        let mut all_spans: Vec<(u32, u32)> = Vec::new();
        let mut zst_pos = 0u64;
        let mut seg_raw_bytes = 0u64;
        let mut seg_lines = 0usize;
        let mut seg_bad = 0usize;
        let mut seg_raw_fnv = fnv_init();
        let mut first_line_fnv = 0u64;
        let mut last_line_fnv = 0u64;

        // Collect frames in waves of 16 (~4 MiB) and compress in parallel with rayon
        // to keep peak RAM < 20 MiB while saturating CPU cores.
        const WAVE: usize = 16;
        let mut wave: Vec<RawFrame> = Vec::with_capacity(WAVE);

        let flush_wave = |wave: &mut Vec<RawFrame>,
                          zst_out: &mut BufWriter<File>,
                          frames_meta: &mut Vec<FrameEntry>,
                          all_spans: &mut Vec<(u32, u32)>,
                          zst_pos: &mut u64|
         -> Result<()> {
            if wave.is_empty() {
                return Ok(());
            }
            let compressed: Vec<Vec<u8>> = wave
                .par_iter()
                .map(|rf| {
                    ruzstd::encoding::compress_to_vec(
                        &rf.raw[..],
                        ruzstd::encoding::CompressionLevel::Fastest,
                    )
                })
                .collect();
            for (rf, comp) in wave.drain(..).zip(compressed.into_iter()) {
                let zst_len = u32::try_from(comp.len())
                    .map_err(|_| anyhow!("compressed frame exceeds u32"))?;
                let raw_len = u32::try_from(rf.raw.len())
                    .map_err(|_| anyhow!("raw frame exceeds u32"))?;
                zst_out.write_all(&comp)?;
                frames_meta.push(FrameEntry {
                    zst_off: *zst_pos,
                    zst_len,
                    raw_len,
                    first_line: rf.first_line,
                });
                *zst_pos += zst_len as u64;
                all_spans.extend(rf.spans);
            }
            Ok(())
        };

        while consumed < cut_byte_offset && seg_raw_bytes < seg_target {
            let mut frame_raw = Vec::with_capacity(cfg.frame_bytes + 4096);
            let mut frame_spans: Vec<(u32, u32)> = Vec::new();
            let frame_first_line = seg_lines as u32;

            while consumed < cut_byte_offset
                && seg_raw_bytes < seg_target
                && (frame_raw.is_empty() || frame_raw.len() < cfg.frame_bytes)
            {
                line_buf.clear();
                let n = reader.read_until(b'\n', &mut line_buf)?;
                if n == 0 {
                    break;
                }
                if line_buf.last() != Some(&b'\n') {
                    return Err(anyhow!(
                        "compaction prefix ended on torn line at byte {consumed}"
                    ));
                }
                let off_in_frame = frame_raw.len();
                let body = &line_buf[..n - 1];
                if !body.is_empty() {
                    if body.len() > u32::MAX as usize
                        || serde_json::from_str::<IgnoredAny>(&clean(&String::from_utf8_lossy(
                            body,
                        )))
                        .is_err()
                    {
                        seg_bad += 1;
                    } else {
                        let line_fnv = crate::ckpt::fnv(body);
                        if seg_lines == 0 {
                            first_line_fnv = line_fnv;
                        }
                        last_line_fnv = line_fnv;
                        frame_spans.push((off_in_frame as u32, body.len() as u32));
                        seg_lines += 1;
                    }
                }
                seg_raw_fnv = fnv_update(seg_raw_fnv, &line_buf);
                frame_raw.extend_from_slice(&line_buf);
                seg_raw_bytes += n as u64;
                consumed += n as u64;
            }
            if !frame_raw.is_empty() {
                wave.push(RawFrame {
                    raw: frame_raw,
                    spans: frame_spans,
                    first_line: frame_first_line,
                });
                if wave.len() >= WAVE {
                    flush_wave(
                        &mut wave,
                        &mut zst_out,
                        &mut frames_meta,
                        &mut all_spans,
                        &mut zst_pos,
                    )?;
                }
            } else {
                break;
            }
        }
        flush_wave(
            &mut wave,
            &mut zst_out,
            &mut frames_meta,
            &mut all_spans,
            &mut zst_pos,
        )?;
        zst_out.flush()?;
        let zst_file = zst_out.into_inner()?;
        zst_file.sync_all()?;
        drop(zst_file);

        write_idx_file(&idx_tmp, seg_lines as u64, seg_bad as u64, &frames_meta, &all_spans)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for file in [&idx_tmp, &zst_tmp] {
                std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode))?;
            }
        }
        let zst_final = dir.join(&zst_name);
        let idx_final = dir.join(&idx_name);
        crate::plat::fs::rename(&zst_tmp, &zst_final)?;
        crate::plat::fs::rename(&idx_tmp, &idx_final)?;

        out_metas.push(SegmentMeta {
            id: seg_id,
            file: zst_name,
            idx: idx_name,
            first_line: global_line,
            lines: seg_lines,
            bad: seg_bad,
            raw_bytes: seg_raw_bytes,
            zst_bytes: zst_pos,
            raw_fnv: seg_raw_fnv,
            first_line_fnv,
            last_line_fnv,
        });
        seg_id += 1;
        global_line += seg_lines;
    }
    sync_dir_best_effort(&dir);
    Ok(out_metas)
}

fn write_idx_file(
    path: &Path,
    lines: u64,
    bad: u64,
    frames: &[FrameEntry],
    spans: &[(u32, u32)],
) -> Result<()> {
    let mut out = BufWriter::with_capacity(256 * 1024, OpenOptions::new().write(true).truncate(true).create(true).mode(0o600).open(path)?);
    let mut h = fnv_init();
    let mut write_hashed = |bytes: &[u8]| -> std::io::Result<()> {
        h = fnv_update(h, bytes);
        out.write_all(bytes)
    };
    let mut hdr = [0u8; IDX_HEADER_BYTES as usize];
    hdr[0..8].copy_from_slice(IDX_MAGIC);
    hdr[8..16].copy_from_slice(&lines.to_le_bytes());
    hdr[16..24].copy_from_slice(&bad.to_le_bytes());
    hdr[24..28].copy_from_slice(&(frames.len() as u32).to_le_bytes());
    write_hashed(&hdr)?;
    for f in frames {
        let mut fb = [0u8; FRAME_ENTRY_BYTES as usize];
        fb[0..8].copy_from_slice(&f.zst_off.to_le_bytes());
        fb[8..12].copy_from_slice(&f.zst_len.to_le_bytes());
        fb[12..16].copy_from_slice(&f.raw_len.to_le_bytes());
        fb[16..20].copy_from_slice(&f.first_line.to_le_bytes());
        write_hashed(&fb)?;
    }
    for &(off, len) in spans {
        let mut lb = [0u8; LINE_ENTRY_BYTES as usize];
        lb[0..4].copy_from_slice(&off.to_le_bytes());
        lb[4..8].copy_from_slice(&len.to_le_bytes());
        write_hashed(&lb)?;
    }
    out.write_all(&h.to_le_bytes())?;
    out.flush()?;
    let f = out.into_inner()?;
    f.sync_all()?;
    Ok(())
}

/// Deterministically rebuild a missing or corrupt `.idx` file by decoding each concatenated
/// zstd frame from `zst_path`.
fn rebuild_idx_from_zst(zst_path: &Path, idx_path: &Path, meta: &SegmentMeta) -> Result<()> {
    let mut f = File::open(zst_path)?;
    let total_zst = f.metadata()?.len();
    let mut pos = 0u64;
    let mut frames = Vec::new();
    let mut spans = Vec::new();
    let mut seg_lines = 0usize;
    let mut seg_bad = 0usize;

    while pos < total_zst {
        f.seek(SeekFrom::Start(pos))?;
        let mut fd = ruzstd::decoding::FrameDecoder::new();
        fd.reset(&mut f)
            .map_err(|e| anyhow!("zstd rebuild frame reset at {pos}: {e}"))?;
        let mut raw = Vec::new();
        let mut scratch = [0u8; 64 * 1024];
        while !fd.is_finished() || fd.can_collect() > 0 {
            if !fd.is_finished() {
                fd.decode_blocks(&mut f, ruzstd::decoding::BlockDecodingStrategy::UptoBytes(128 * 1024))
                    .map_err(|e| anyhow!("zstd rebuild decode at {pos}: {e}"))?;
            }
            loop {
                let n = fd.read(&mut scratch)?;
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&scratch[..n]);
            }
        }
        let next_pos = f.stream_position()?;
        let zst_len = (next_pos - pos) as u32;
        let first_line = seg_lines as u32;
        let mut cursor = 0usize;
        while cursor < raw.len() {
            let nl = raw[cursor..]
                .iter()
                .position(|&b| b == b'\n')
                .ok_or_else(|| anyhow!("rebuild: frame missing trailing newline"))?;
            let body = &raw[cursor..cursor + nl];
            if !body.is_empty() {
                if body.len() > u32::MAX as usize
                    || serde_json::from_str::<IgnoredAny>(&clean(&String::from_utf8_lossy(body)))
                        .is_err()
                {
                    seg_bad += 1;
                } else {
                    spans.push((cursor as u32, body.len() as u32));
                    seg_lines += 1;
                }
            }
            cursor += nl + 1;
        }
        frames.push(FrameEntry {
            zst_off: pos,
            zst_len,
            raw_len: raw.len() as u32,
            first_line,
        });
        pos = next_pos;
    }
    if seg_lines != meta.lines || seg_bad != meta.bad {
        return Err(anyhow!(
            "rebuild mismatch for {}: got ({seg_lines}, {seg_bad}), want ({}, {})",
            zst_path.display(),
            meta.lines,
            meta.bad
        ));
    }
    let tmp = idx_path.with_extension(format!("tmp.{}", std::process::id()));
    write_idx_file(&tmp, seg_lines as u64, seg_bad as u64, &frames, &spans)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(history_mode(zst_path)?))?;
    }
    crate::plat::fs::rename(&tmp, idx_path)?;
    if let Some(d) = idx_path.parent() {
        sync_dir_best_effort(d);
    }
    Ok(())
}

/// Copy `src[from..to)` into `dst` in 1 MiB streaming chunks.
pub fn copy_range(src: &File, dst: &mut File, mut from: u64, to: u64) -> std::io::Result<()> {
    let mut buf = vec![0u8; 1 << 20];
    while from < to {
        let want = ((to - from) as usize).min(buf.len());
        src.read_exact_at(&mut buf[..want], from)?;
        dst.write_all(&buf[..want])?;
        from += want as u64;
    }
    Ok(())
}

/// Compute `(fnv, len)` of the first `min(4096, size)` bytes of `file`.
pub fn head_fingerprint(file: &File, size: u64) -> std::io::Result<(u64, usize)> {
    let k = size.min(4096) as usize;
    if k == 0 {
        return Ok((0, 0));
    }
    let mut buf = vec![0u8; k];
    file.read_exact_at(&mut buf, 0)?;
    Ok((crate::ckpt::fnv(&buf), k))
}

/// Build the next `Manifest` after appending `new_segments` and swapping in a new hot tail.
pub fn next_manifest(
    prev: &Manifest,
    new_segments: Vec<SegmentMeta>,
    hot_head_fnv: u64,
    hot_head_len: usize,
) -> Manifest {
    let mut segments = prev.segments.clone();
    segments.extend(new_segments);
    let archived_lines = segments.iter().map(|s| s.lines).sum();
    let archived_bad = segments.iter().map(|s| s.bad).sum();
    let archived_raw_bytes = segments.iter().map(|s| s.raw_bytes).sum();
    Manifest {
        v: MANIFEST_VERSION,
        segments,
        archived_lines,
        archived_bad,
        archived_raw_bytes,
        hot_head_fnv,
        hot_head_len,
    }
}

/// Open a `File` for writing `events.jsonl.compact.tmp.<pid>`, returning `(file, filename)`.
pub fn create_hot_tmp(log_path: &Path) -> std::io::Result<(File, String, PathBuf)> {
    let base = log_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("events.jsonl");
    let name = format!("{base}.compact.tmp.{}", std::process::id());
    let path = log_path.parent().unwrap_or(Path::new(".")).join(&name);
    let file = OpenOptions::new()
        .mode(0o600)
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&path)?;
    Ok((file, name, path))
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use crate::store::{Store, QUARANTINED};
    use std::cell::RefCell;

    // Line index reads run on the caller, independent of parallel frame decoding.
    thread_local! {
        static READS: RefCell<Option<Vec<(usize, usize)>>> = const { RefCell::new(None) };
        // Frames unpacked per step of `get_many`, all held until the step's lines are copied.
        static UNPACKED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn unpacked(frames: usize) {
        UNPACKED.with_borrow_mut(|u| u.push(frames));
    }

    pub(super) fn record(first: usize, count: usize) {
        READS.with_borrow_mut(|reads| {
            if let Some(reads) = reads {
                reads.push((first, count));
            }
        });
    }

    fn trace<T>(expected: &[(usize, usize)], read: impl FnOnce() -> T) -> T {
        READS.set(Some(Vec::new()));
        let result = read();
        assert_eq!(READS.take().unwrap(), expected);
        result
    }

    #[test]
    fn the_first_wait_and_a_wrong_clock() {
        const DAY: u64 = 86400;
        let (now, week) = (1_800_000_000, DEFAULT_FIRST_WAIT_SECS);
        let d = crate::plat::tmp::dir("first-wait-clock"); let p = d.join("events.jsonl"); let note = d.join(SINCE_FILE);
        let waits = |at: u64| first_waits(&p, at, week).unwrap();
        let noted = || std::fs::read_to_string(&note).unwrap();
        assert!(!first_waits(&p, now, 0).unwrap()); assert!(!note.exists(), "no wait, no note");
        assert!(waits(now)); assert_eq!(noted(), now.to_string());
        // set back by less than the wait: the note stays
        assert!(waits(now - 3 * DAY)); assert_eq!(noted(), now.to_string());
        // set back a month: counted from there, neither at once nor for a month and a week
        let back = now - 30 * DAY;
        assert!(waits(back)); assert_eq!(noted(), back.to_string());
        assert!(waits(back + week - 1)); assert!(!waits(back + week)); assert_eq!(noted(), "over");
        // over stays over, whatever the clock says
        for at in [0, now - 900 * DAY, now, now + 900 * DAY] { assert!(!waits(at)); }
        // set far ahead after the note: not over at once, and once it is right again not blocked
        std::fs::write(&note, now.to_string()).unwrap();
        assert!(waits(now + 900 * DAY)); assert!(waits(now + DAY)); assert_eq!(noted(), (now + DAY).to_string());
        assert!(!waits(now + DAY + week));
        // a first start with a clock at zero or years ahead, and a note that is none
        for bad in [&b"0"[..], b"4000000000", b"", b"18x", &[0xff, 0xfe]] {
            std::fs::write(&note, bad).unwrap();
            assert!(waits(now), "{bad:?}"); assert_eq!(noted(), now.to_string()); assert!(!waits(now + week));
        }
    }

    #[test]
    fn a_wide_get_many_holds_a_bounded_number_of_frames() -> Result<()> {
        let dir = crate::plat::tmp::dir("archive-bounded");
        let path = dir.join("events.jsonl");
        // one line a frame: 300 frames, more than two steps
        let raw: String = (0..300).map(|i| format!("\"{i:03}\"\n")).collect();
        std::fs::write(&path, raw)?;
        let store = Store::open(&path)?;
        store.compact(&CompactConfig { trigger_bytes: 1, hot_target_bytes: 0, min_archive_bytes: 1, frame_bytes: 6, ..Default::default() })?;
        // backwards, each line twice, one held back
        store.quarantine(200, &store.get(200)?);
        let lines: Vec<usize> = (0..300).rev().chain((0..300).rev()).collect();
        let want: Vec<String> = lines.iter().map(|&i| if i == 200 { QUARANTINED.to_string() } else { format!("\"{i:03}\"") }).collect();
        UNPACKED.take();
        assert_eq!(store.get_many(&lines)?, want);
        let steps = UNPACKED.take();
        assert!(steps.iter().all(|&n| n <= 128), "frames held unpacked at once: {steps:?}");
        // the read of line 200 above left one frame in the cache; that line is held, so all 299 others are unpacked, each once
        assert_eq!(steps.iter().sum::<usize>(), 299);
        // and what is in the cache after it is as much as before: 128 frames, not 299
        assert_eq!(store.get_many(&lines)?, want);
        assert_eq!(UNPACKED.take().iter().sum::<usize>(), 299 - 128);
        // a frame that cannot be read fails the whole call, in whichever step it is
        let zst = OpenOptions::new().write(true).open(archive_dir(&path).join(seg_filename(1)))?;
        zst.set_len(0)?;
        assert!(store.get_many(&lines).is_err());
        Ok(())
    }

    #[test]
    fn get_many_archive_index_reads() -> Result<()> {
        let dir = crate::plat::tmp::dir("archive-batch");
        let path = dir.join("events.jsonl");
        // Fixed-width JSON strings, 300 lines per frame.
        let raw: String = (0..900).map(|i| format!("\"{i:03}\"\n")).collect();
        std::fs::write(&path, raw)?;
        let store = Store::open(&path)?;
        let report = store.compact(&CompactConfig {
            trigger_bytes: 1,
            hot_target_bytes: 0,
            min_archive_bytes: 1,
            frame_bytes: 300 * 6,
            ..Default::default()
        })?;
        assert_eq!(report.lines_archived, 900);

        let check = |lines: &[usize], runs: &[(usize, usize)]| -> Result<()> {
            let scalar: Vec<_> = lines.iter().copied().filter(|&i| i != 42).map(|i| (i, 1)).collect();
            let expected = trace(&scalar, || lines.iter().map(|&i| store.get(i)).collect::<Result<Vec<_>>>())?;
            let actual = trace(runs, || store.get_many(lines))?;
            assert_eq!(actual, expected);
            Ok(())
        };
        store.quarantine(42, &store.get(42)?);
        assert_eq!(store.get(42)?, QUARANTINED);
        check(&(300..600).rev().collect::<Vec<_>>(), &[(300, 256), (556, 44)])?;
        check(&[99, 3, 31], &[(3, 97)])?;
        check(&[290, 3], &[(3, 1), (290, 1)])?;
        check(&[12, 11, 10, 11], &[(10, 3)])?;
        check(&[301, 298, 300, 299], &[(298, 2), (300, 2)])?;
        check(&[42, 44, 41, 42, 40, 43], &[(40, 5)])?;

        // Truncate after open so startup recovery cannot rebuild the index.
        let idx = OpenOptions::new().write(true).open(archive_dir(&path).join(idx_filename(1)))?;
        idx.set_len(IDX_HEADER_BYTES + 3 * FRAME_ENTRY_BYTES + 302 * LINE_ENTRY_BYTES - 1)?;
        let err = trace(&[(298, 2), (300, 2)], || store.get_many(&[298, 299, 300, 301])).unwrap_err();
        assert_eq!(err.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::UnexpectedEof);
        Ok(())
    }

    #[test]
    fn decode_frame_corrupt_and_scattered_bench() -> Result<()> {
        use std::time::Instant;
        let dir = crate::plat::tmp::dir("archive-decode-bench");
        let path = dir.join("events.jsonl");
        let mut raw = String::new();
        for i in 0..2400usize {
            raw.push_str(&format!(
                "{{\"$\":\"MessagePosted\",\"thread\":\"t{}\",\"msg\":\"m{i}\",\"role\":\"user\",\"text\":\"line {i} {}\",\"at\":{}}}\n",
                i % 32,
                "x".repeat(120),
                1700000000 + i
            ));
        }
        std::fs::write(&path, &raw)?;
        let store = Store::open(&path)?;
        let report = store.compact(&CompactConfig {
            trigger_bytes: 1,
            hot_target_bytes: 0,
            min_archive_bytes: 1,
            frame_bytes: 16 * 1024,
            ..Default::default()
        })?;
        assert_eq!(report.lines_archived, 2400);

        // Scattered lines across all frames (every 7th line)
        let req: Vec<usize> = (0..2400).step_by(7).collect();
        let expected: Vec<String> = req.iter().map(|&i| store.get(i)).collect::<Result<Vec<_>>>()?;

        // Benchmark old StreamingDecoder::new + per-line line_span vs new reusable FrameDecoder + coalesced index pread
        let arch = Archive::recover_and_open(&path)?;
        assert!(arch.segments.len() >= 1);
        let seg = &arch.segments[0];
        let n_frames = seg.frames.len();
        assert!(n_frames >= 8, "expected >= 8 frames, got {n_frames}");

        let iters = 10usize;
        let t0 = Instant::now();
        for _ in 0..iters {
            for fi in 0..n_frames {
                let fe = &seg.frames[fi];
                let mut compressed = vec![0u8; fe.zst_len as usize];
                seg.zst_file.read_exact_at(&mut compressed, fe.zst_off)?;
                let mut dec = ruzstd::decoding::StreamingDecoder::new(&compressed[..])
                    .map_err(|e| anyhow!("{e}"))?;
                let mut out = Vec::with_capacity(fe.raw_len as usize);
                dec.read_to_end(&mut out)?;
                std::hint::black_box(out);
            }
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t0 = Instant::now();
        for _ in 0..iters {
            for fi in 0..n_frames {
                let out = seg.decode_frame(fi)?;
                std::hint::black_box(out);
            }
        }
        let new_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH archive.decode_frame ({n_frames} frames): old={old_ms:.2} ms | new={new_ms:.2} ms ({:.2}x)",
            old_ms / new_ms.max(0.001)
        );

        // Verify scattered get_many exact parity
        let got = store.get_many(&req)?;
        assert_eq!(got, expected);

        // Corrupt frame bytes -> decode_frame fails cleanly without panic
        let corrupt_path = archive_dir(&path).join(seg_filename(1));
        let mut bytes = std::fs::read(&corrupt_path)?;
        for b in bytes.iter_mut().take(64) {
            *b ^= 0xFF;
        }
        std::fs::write(&corrupt_path, &bytes)?;
        let corrupt_arch = Archive::recover_and_open(&path)?;
        assert!(corrupt_arch.segments[0].decode_frame(0).is_err());

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}


#[cfg(unix)]
pub fn history_mode(file: &Path) -> std::io::Result<u32> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(file)?.permissions().mode() & 0o777)
}
