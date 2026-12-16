//! Content-addressed local memory + disk LRU cache for cross-machine blobs, files, and diffs.
//!
//! Layout on disk (pure regenerable cache, never user data):
//! `<home>/far-cache/v1/sha/<first-2-hex>/<sha256>`
//!
//! Security & isolation:
//! - Every cache entry is scoped to its hub `<home>`.
//! - Path/ETag entries are scoped to `(home, link, thread, path)` so two links never collide.
//! - Content-addressed reads always require `is_sha(sha)` (64 lowercase hex chars — never a path)
//!   and verify the SHA-256 on disk read so torn/corrupt files are never returned.
//! - All disk I/O is dispatched off Tokio async workers via `spawn_blocking`.
use super::farblob::{is_sha, sha256_hex};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};

/// Hot in-memory byte cache budget across all homes in this process.
const MEM_CAP: usize = 4 << 20;
/// Largest single blob kept in the hot in-memory cache (larger blobs still use disk cache).
// A 1 MiB image plus its header must still hit the warm LRU.
const MEM_MAX_ITEM: usize = 2 << 20;
/// Persistent disk cache budget per hub home.
const DISK_CAP: u64 = 512 << 20; // 512 MiB
/// Maximum tracked `(home, link, thread, path)` metadata entries.
const PATH_CAP: usize = 2048;
/// Maximum tracked remote `git.diff` entries.
const DIFF_CAP: usize = 128;
/// How long a cached remote `git.diff` is served directly before re-fetching.
pub const DIFF_FRESH: Duration = Duration::from_secs(2);
/// How long a cached remote file's ETag is considered fresh without a revalidation RTT.
pub const FILE_FRESH: Duration = Duration::from_secs(2);

static TICK: AtomicU64 = AtomicU64::new(1);
static DISK_WRITES: AtomicU64 = AtomicU64::new(0);
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_tick() -> u64 {
    TICK.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
struct MemEntry {
    bytes: Arc<Vec<u8>>,
    last_use: u64,
}

#[derive(Default)]
struct MemCache {
    total: usize,
    items: HashMap<(PathBuf, String), MemEntry>,
}

impl MemCache {
    fn get(&mut self, home: &Path, sha: &str) -> Option<Arc<Vec<u8>>> {
        let e = self.items.get_mut(&(home.to_path_buf(), sha.to_string()))?;
        e.last_use = next_tick();
        Some(e.bytes.clone())
    }

    fn put(&mut self, home: &Path, sha: &str, bytes: Arc<Vec<u8>>) {
        if bytes.capacity() > MEM_MAX_ITEM {
            return;
        }
        let key = (home.to_path_buf(), sha.to_string());
        if let Some(prev) = self.items.insert(
            key,
            MemEntry {
                bytes: bytes.clone(),
                last_use: next_tick(),
            },
        ) {
            self.total = self.total.saturating_sub(prev.bytes.capacity());
        }
        self.total += bytes.capacity();
        while self.total > MEM_CAP || self.items.len() > 512 {
            let Some(oldest) = self
                .items
                .iter()
                .min_by_key(|(_, e)| e.last_use)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(removed) = self.items.remove(&oldest) {
                self.total = self.total.saturating_sub(removed.bytes.capacity());
            }
        }
    }

    #[cfg(test)]
    fn clear_home(&mut self, home: &Path) {
        let keys: Vec<_> = self.items.keys().filter(|(h, _)| h == home).cloned().collect();
        for k in keys {
            if let Some(removed) = self.items.remove(&k) {
                self.total = self.total.saturating_sub(removed.bytes.capacity());
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct PathEntry {
    pub etag: String,
    pub sha256: String,
    pub size: u64,
    pub checked_at: Instant,
    last_use: u64,
}

#[derive(Clone, Debug)]
pub struct DiffEntry {
    pub diff: String,
    pub nogit: String,
    pub checked_at: Instant,
    last_use: u64,
}

type PathKey = (PathBuf, String, String, String); // (home, link, thread, path)
type DiffKey = (PathBuf, String, String, String, String); // (home, link, thread, from, to)

static MEM: LazyLock<Mutex<MemCache>> = LazyLock::new(Default::default);
static PATHS: LazyLock<Mutex<HashMap<PathKey, PathEntry>>> = LazyLock::new(Default::default);
static DIFFS: LazyLock<Mutex<HashMap<DiffKey, DiffEntry>>> = LazyLock::new(Default::default);

fn sha_path(home: &Path, sha: &str) -> Option<PathBuf> {
    if !is_sha(sha) {
        return None;
    }
    Some(home.join("far-cache").join("v1").join("sha").join(&sha[..2]).join(sha))
}

fn sha_root(home: &Path) -> PathBuf {
    home.join("far-cache").join("v1").join("sha")
}

/// Fast synchronous lookup in the hot in-memory LRU only (never touches disk).
pub fn get_mem(home: &Path, sha: &str) -> Option<Arc<Vec<u8>>> {
    if !is_sha(sha) {
        return None;
    }
    MEM.lock().unwrap().get(home, sha)
}

/// Look up a content-addressed blob by SHA-256 (hot memory LRU -> persistent disk cache).
/// If `expected_size` is `Some(n)`, verifies the length matches.
pub async fn get_sha(home: &Path, sha: &str, expected_size: Option<u64>) -> Option<Arc<Vec<u8>>> {
    if !is_sha(sha) {
        return None;
    }
    if let Some(bytes) = MEM.lock().unwrap().get(home, sha) {
        if expected_size.map_or(true, |n| bytes.len() as u64 == n) {
            return Some(bytes);
        }
    }
    let path = sha_path(home, sha)?;
    let sha_s = sha.to_string();
    let home_p = home.to_path_buf();
    let got = tokio::task::spawn_blocking(move || read_disk_verified(&path, &sha_s, expected_size))
        .await
        .ok()
        .flatten()?;
    let arc = Arc::new(got);
    MEM.lock().unwrap().put(&home_p, sha, arc.clone());
    Some(arc)
}

fn read_disk_verified(path: &Path, sha: &str, expected_size: Option<u64>) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    if let Some(n) = expected_size {
        if bytes.len() as u64 != n {
            let _ = std::fs::remove_file(path);
            return None;
        }
    }
    if sha256_hex(&bytes) != sha {
        let _ = std::fs::remove_file(path);
        return None;
    }
    Some(bytes)
}

/// Store verified bytes under `sha` in the hot memory LRU and persist asynchronously to disk.
pub async fn put_sha(home: &Path, sha: &str, bytes: Arc<Vec<u8>>) {
    if !is_sha(sha) {
        return;
    }
    MEM.lock().unwrap().put(home, sha, bytes.clone());
    let Some(dest) = sha_path(home, sha) else { return };
    let home_p = home.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        write_disk_atomic(&dest, &bytes);
        if DISK_WRITES.fetch_add(1, Ordering::Relaxed) % 64 == 0 {
            sweep_disk(&sha_root(&home_p), DISK_CAP);
        }
    })
    .await;
}

/// Fire-and-forget variant of `put_sha`: updates memory LRU immediately and persists to disk in the background.
pub fn put_sha_bg(home: &Path, sha: &str, bytes: Arc<Vec<u8>>) {
    if !is_sha(sha) {
        return;
    }
    MEM.lock().unwrap().put(home, sha, bytes.clone());
    let Some(dest) = sha_path(home, sha) else { return };
    let home_p = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        write_disk_atomic(&dest, &bytes);
        if DISK_WRITES.fetch_add(1, Ordering::Relaxed) % 64 == 0 {
            sweep_disk(&sha_root(&home_p), DISK_CAP);
        }
    });
}

fn write_disk_atomic(dest: &Path, bytes: &[u8]) {
    if dest.exists() {
        return;
    }
    let Some(parent) = dest.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".tmp.{}.{seq}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if crate::plat::fs::rename(&tmp, dest).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Evict oldest-modified files under `root` when total bytes exceed `cap`.
pub fn sweep_disk(root: &Path, cap: u64) {
    let Ok(buckets) = std::fs::read_dir(root) else { return };
    let mut entries: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    let mut total: u64 = 0;
    for b in buckets.flatten() {
        let Ok(files) = std::fs::read_dir(b.path()) else { continue };
        for f in files.flatten() {
            let p = f.path();
            let name = f.file_name();
            let name_s = name.to_string_lossy();
            if name_s.starts_with(".tmp.") {
                let _ = std::fs::remove_file(&p);
                continue;
            }
            if let Ok(md) = f.metadata() {
                if md.is_file() {
                    let len = md.len();
                    let mtime = md.modified().unwrap_or(std::time::UNIX_EPOCH);
                    total = total.saturating_add(len);
                    entries.push((mtime, len, p));
                }
            }
        }
    }
    if total <= cap {
        return;
    }
    entries.sort_by_key(|(t, _, _)| *t);
    let target = cap * 4 / 5;
    for (_, len, path) in entries {
        if total <= target {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

// ---- (home, link, thread, path) -> (etag, sha256) index ----

pub fn get_path(home: &Path, link: &str, thread: &str, path: &str) -> Option<PathEntry> {
    let mut g = PATHS.lock().unwrap();
    let e = g.get_mut(&(
        home.to_path_buf(),
        link.to_string(),
        thread.to_string(),
        path.to_string(),
    ))?;
    e.last_use = next_tick();
    Some(e.clone())
}

pub fn put_path(home: &Path, link: &str, thread: &str, path: &str, etag: String, sha256: String, size: u64) {
    if !is_sha(&sha256) {
        return;
    }
    let mut g = PATHS.lock().unwrap();
    let key = (
        home.to_path_buf(),
        link.to_string(),
        thread.to_string(),
        path.to_string(),
    );
    if g.len() >= PATH_CAP && !g.contains_key(&key) {
        if let Some(old) = g.iter().min_by_key(|(_, e)| e.last_use).map(|(k, _)| k.clone()) {
            g.remove(&old);
        }
    }
    g.insert(
        key,
        PathEntry {
            etag,
            sha256,
            size,
            checked_at: Instant::now(),
            last_use: next_tick(),
        },
    );
}

pub fn touch_path(home: &Path, link: &str, thread: &str, path: &str) {
    let mut g = PATHS.lock().unwrap();
    if let Some(e) = g.get_mut(&(
        home.to_path_buf(),
        link.to_string(),
        thread.to_string(),
        path.to_string(),
    )) {
        e.checked_at = Instant::now();
        e.last_use = next_tick();
    }
}

pub fn invalidate_path(home: &Path, link: &str, thread: &str, path: &str) {
    PATHS.lock().unwrap().remove(&(
        home.to_path_buf(),
        link.to_string(),
        thread.to_string(),
        path.to_string(),
    ));
}

/// Drop cached path freshness and git diffs for a remote thread (e.g. on peer mutation / push event).
pub fn invalidate_thread(home: &Path, link: &str, thread: &str) {
    PATHS
        .lock()
        .unwrap()
        .retain(|(h, l, t, _), _| !(h == home && l == link && t == thread));
    DIFFS
        .lock()
        .unwrap()
        .retain(|(h, l, t, _, _), _| !(h == home && l == link && t == thread));
}

pub fn invalidate_link(home: &Path, link: &str) {
    PATHS
        .lock()
        .unwrap()
        .retain(|(h, l, _, _), _| !(h == home && l == link));
    DIFFS
        .lock()
        .unwrap()
        .retain(|(h, l, _, _, _), _| !(h == home && l == link));
}

// ---- Remote git.diff short-TTL cache ----

pub fn get_diff(home: &Path, link: &str, thread: &str, from: &str, to: &str) -> Option<DiffEntry> {
    let mut g = DIFFS.lock().unwrap();
    let key = (
        home.to_path_buf(),
        link.to_string(),
        thread.to_string(),
        from.to_string(),
        to.to_string(),
    );
    let e = g.get_mut(&key)?;
    if e.checked_at.elapsed() > DIFF_FRESH {
        g.remove(&key);
        return None;
    }
    e.last_use = next_tick();
    Some(e.clone())
}

pub fn put_diff(home: &Path, link: &str, thread: &str, from: &str, to: &str, diff: String, nogit: String) {
    let mut g = DIFFS.lock().unwrap();
    let key = (
        home.to_path_buf(),
        link.to_string(),
        thread.to_string(),
        from.to_string(),
        to.to_string(),
    );
    if g.len() >= DIFF_CAP && !g.contains_key(&key) {
        if let Some(old) = g.iter().min_by_key(|(_, e)| e.last_use).map(|(k, _)| k.clone()) {
            g.remove(&old);
        }
    }
    g.insert(
        key,
        DiffEntry {
            diff,
            nogit,
            checked_at: Instant::now(),
            last_use: next_tick(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn oversize_blob_is_verified_and_loaded_from_disk_without_becoming_resident() {
        let home = crate::plat::tmp::dir("farblob-cold");
        let data = Arc::new(vec![7; MEM_MAX_ITEM + 1]);
        let sha = sha256_hex(&data);
        put_sha(&home, &sha, data.clone()).await;
        assert!(get_mem(&home, &sha).is_none());
        assert_eq!(get_sha(&home, &sha, Some(data.len() as u64)).await, Some(data));
        assert!(get_mem(&home, &sha).is_none());
    }

    #[tokio::test]
    async fn content_addressed_cache_hits_memory_and_persists_on_disk_with_verification() {
        let home = crate::plat::tmp::dir("farblob-cache");
        let data = Arc::new(b"hello binary blob cache".to_vec());
        let sha = sha256_hex(&data);

        // Miss initially
        assert!(get_sha(&home, &sha, Some(data.len() as u64)).await.is_none());

        // Put -> hits memory
        put_sha(&home, &sha, data.clone()).await;
        assert_eq!(get_mem(&home, &sha).as_deref(), Some(&*data));
        assert_eq!(get_sha(&home, &sha, Some(data.len() as u64)).await.as_deref(), Some(&*data));

        // Evict memory -> still hits persistent disk cache and repopulates memory
        MEM.lock().unwrap().clear_home(&home);
        assert!(get_mem(&home, &sha).is_none());
        assert_eq!(get_sha(&home, &sha, Some(data.len() as u64)).await.as_deref(), Some(&*data));
        assert!(get_mem(&home, &sha).is_some());

        // Corrupt file on disk -> rejected and cleaned up, never returned
        MEM.lock().unwrap().clear_home(&home);
        let p = sha_path(&home, &sha).unwrap();
        std::fs::write(&p, b"corrupted bytes").unwrap();
        assert!(get_sha(&home, &sha, None).await.is_none());
        assert!(!p.exists(), "corrupt cache entry removed");

        // Path traversal / non-sha rejected
        assert!(get_sha(&home, "../etc/passwd", None).await.is_none());
        assert!(sha_path(&home, "not-a-sha").is_none());
    }

    #[test]
    fn path_and_diff_entries_are_isolated_by_home_and_link_and_invalidate_cleanly() {
        let h1 = crate::plat::tmp::dir("farblob-cache-h1");
        let h2 = crate::plat::tmp::dir("farblob-cache-h2");
        let sha = sha256_hex(b"img-bytes");

        put_path(&h1, "linkA", "t1", "img.png", "e1".into(), sha.clone(), 9);
        assert!(get_path(&h1, "linkA", "t1", "img.png").is_some());
        assert!(get_path(&h1, "linkB", "t1", "img.png").is_none(), "link isolation");
        assert!(get_path(&h2, "linkA", "t1", "img.png").is_none(), "home isolation");

        put_diff(&h1, "linkA", "t1", "0", "-1", "diff --git a/x b/x".into(), String::new());
        assert!(get_diff(&h1, "linkA", "t1", "0", "-1").is_some());

        invalidate_thread(&h1, "linkA", "t1");
        assert!(get_path(&h1, "linkA", "t1", "img.png").is_none());
        assert!(get_diff(&h1, "linkA", "t1", "0", "-1").is_none());
    }

    #[test]
    fn disk_sweep_enforces_cap_by_evicting_oldest() {
        let home = crate::plat::tmp::dir("farblob-sweep");
        let root = sha_root(&home);
        for i in 0..5u8 {
            let data = vec![i; 1024];
            let sha = sha256_hex(&data);
            let dest = sha_path(&home, &sha).unwrap();
            write_disk_atomic(&dest, &data);
            // Ensure distinct mtimes for deterministic ordering
            std::thread::sleep(Duration::from_millis(15));
        }
        sweep_disk(&root, 2500);
        let remaining: usize = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .flat_map(|b| std::fs::read_dir(b.path()).into_iter().flatten().flatten())
            .count();
        assert!(remaining <= 2, "expected <= 2 files after sweep to 80% of 2500B, got {remaining}");
    }
}

#[cfg(test)]
pub(super) fn evict_test_home(home:&Path){MEM.lock().unwrap().clear_home(home)}
