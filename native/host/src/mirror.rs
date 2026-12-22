//! What the sidebar shows of the owner's other machines: one display-only `State` per link, folded from the mirrored events (already
//! renamed to `<link>~<id>`). It is NOT the policy state: autosettle, turn-end, star and the rest read only `statehost::policies()`, so
//! they never act on another machine's threads, and nothing here reaches the log. Fed beside `Hub::fold_mirror` (start replay, pushes,
//! pulls) and given again after a rebuild (`Hub::forget_mirror`), exactly as the mirrors are. Lean, so a mirror is folded, not kept.
use crate::state::State;
use serde_json::Value;
use std::{collections::HashMap, sync::{Arc, OnceLock, RwLock}};

/// The links whose rows are shown: `(link id, machine name)` in display order. The net lane answers: verified, sync not off.
pub type Names = Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>;

#[derive(Default)]
pub struct Mirrors { st: RwLock<HashMap<String, State>>, names: OnceLock<Names>, origins: RwLock<HashMap<String, String>>,
    /// Serialize publication with machine_list replies that may still be in flight.
    registry_versions: std::sync::Mutex<HashMap<String, u64>>,
    /// a mirrored project's folder inside its repository (`repo_rel_of_root` on its machine, read from the key it sends), by `<link>~<id>`
    rels: RwLock<HashMap<String, String>>, away: RwLock<std::collections::HashSet<String>>, here: RwLock<String>,
    /// when each away link stopped answering (unix ms), for the home's `awaySince` (docs/PHONE-DATA.md, The home)
    away_at: RwLock<HashMap<String, u64>>,
    /// the links that said their projects' origins (an origin of one of theirs is known, "" when it has none); `asked` wakes the watch for a new one
    known: RwLock<std::collections::HashSet<String>>, asked: tokio::sync::Notify,
    /// each linked machine's `models` info JSON string (from `/far/ws` `hello`/`models` or `machine_list`), by link id
    models: RwLock<HashMap<String, String>>,
    /// moves when what the merged rows are made of moves (an origin learned, a machine away or back): `publish` redraws the clients then
    gen: std::sync::atomic::AtomicU64,
    /// moves only when mirror state read by `view.enrich` / `view_bots_meta` changes (`here`, `away`, `forget`/`clear`, or mirrored `BotSet`/`BotDeleted`)
    enrich_gen: std::sync::atomic::AtomicU64,
    published: std::sync::atomic::AtomicU64,
    /// the machines' labels as last made (`labels`)
    labels: RwLock<Option<Labels>> }

impl Mirrors {
    pub fn set_names(&self, n: Names) { let _ = self.names.set(n); }
    /// This machine's name as the linked machines know it (`botnet::name`), for the sidebar's machine switcher.
    pub fn set_here(&self, name: &str) {
        let mut g = self.here.write().unwrap();
        if *g == name { return; }
        *g = name.to_string();
        drop(g);
        self.gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.enrich_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn here(&self) -> String { self.here.read().unwrap().clone() }
    /// Monotonic generation bumped when origins, rels, away status, or `here` changes.
    pub fn generation(&self) -> u64 { self.gen.load(std::sync::atomic::Ordering::Relaxed) }
    /// Narrower generation bumped only when `here`, `away`, mirror link membership, or mirrored bots change (used by `ENRICH_CACHE` and `VIEW_BOTS_META_CACHE`).
    pub fn enrich_generation(&self) -> u64 { self.enrich_gen.load(std::sync::atomic::Ordering::Relaxed) }
    /// Fold renamed events of one link.
    pub fn fold(&self, link: &str, events: &[Value]) {
        let mut bot_changed = false;
        {
            let mut g = self.st.write().unwrap();
            let st = g.entry(link.to_string()).or_insert_with(|| { let mut s = State::new(); s.lean = true; s });
            for e in events {
                if matches!(e["$"].as_str(), Some("BotSet" | "BotDeleted" | "UberSet")) {
                    bot_changed = true;
                }
                st.apply(e);
            }
        }
        if bot_changed {
            self.enrich_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    /// Whether the mirror of `link` holds that machine's bot `bot` (its own id there), live.
    pub fn has_bot(&self, link: &str, bot: &str) -> bool { self.st.read().unwrap().get(link).map_or(false, |s| s.bots_nav.contains_key(&format!("{link}~{bot}")) || s.bots_nav.contains_key(bot)) }
    /// Whether a mirror holds this thread (`<link>~<id>`), live.
    pub fn has_thread(&self, id: &str) -> bool { self.st.read().unwrap().values().any(|s| s.threads.get(id).map_or(false, |t| !t.deleted)) }
    /// Run `f` on the mirrored state holding live thread `id` (`<link>~<id>`), if any.
    pub fn with_thread<R>(&self, id: &str, f: impl FnOnce(&State) -> R) -> Option<R> {
        let g = self.st.read().unwrap();
        g.values().find(|s| s.threads.get(id).map_or(false, |t| !t.deleted)).map(f)
    }
    /// Read one paired machine by link, independent of renames and duplicate display names.
    pub fn with_link<R>(&self, link: &str, f: impl FnOnce(&State) -> R) -> Option<R> {
        self.st.read().unwrap().get(link).map(f)
    }
    /// A link's history was replaced.
    pub fn forget(&self, link: &str) {
        if self.st.write().unwrap().remove(link).is_some() {
            self.enrich_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    /// Record a linked machine's `models` info JSON string. Returns `true` when it changed.
    pub fn set_models(&self, link: &str, models: &str) -> bool {
        const MAX_MODELS_BYTES: usize = 512 << 10;
        if link.is_empty() || models.trim().is_empty() || models.len() > MAX_MODELS_BYTES { return false }
        if !serde_json::from_str::<Value>(models).is_ok_and(|v| v.is_object()) { return false }
        let mut g = self.models.write().unwrap();
        if g.get(link).is_some_and(|prev| prev == models) { return false }
        g.insert(link.to_string(), models.to_string());
        drop(g);
        self.bump();
        true
    }
    /// The last `models` info JSON string reported by `link`, if any.
    pub fn models(&self, link: &str) -> Option<String> { self.models.read().unwrap().get(link).cloned() }
    /// Forget cached `models` info for a removed link.
    pub fn forget_models(&self, link: &str) {
        if self.models.write().unwrap().remove(link).is_some() { self.bump(); }
    }
    /// Every mirror is given again after a rebuild.
    pub fn clear(&self) {
        let mut g = self.st.write().unwrap();
        if !g.is_empty() {
            g.clear();
            drop(g);
            self.enrich_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    /// `(link, thread count, project count)` of what is folded, for tests and diagnostics.
    pub fn counts(&self) -> Vec<(String, usize, usize)> {
        let mut v: Vec<_> = self.st.read().unwrap().iter().map(|(l, s)| (l.clone(), s.threads.len(), s.projects.len())).collect(); v.sort(); v
    }
    /// The shown links with their machine's name, in display order (none before the net lane says).
    pub fn names(&self) -> Vec<(String, String)> { self.names.get().map(|n| n()).unwrap_or_default() }
    /// The shown machines' states, in `names` order: `f(&[(machine, state)])`. A link with no name callback yet (or not in it) is not shown.
    pub fn shown<R>(&self, f: impl FnOnce(&[(String, &State)]) -> R) -> R {
        let names = self.names.get().map(|n| n()).unwrap_or_default();
        let g = self.st.read().unwrap();
        let v: Vec<(String, &State)> = names.iter().filter_map(|(l, n)| g.get(l).map(|s| (n.clone(), s))).collect();
        f(&v)
    }
}

/// A far project's origin while its machine has not said it yet (`Mirrors::origin`).
pub const UNKNOWN: &str = "?";

// ---- one project across machines: the same git repository (its normalized origin remote) -------------------------------------
/// A remote URL as one string for both forms and any user or port: `git@github.com:o/r.git`, `ssh://git@github.com:22/o/r`,
/// `https://u@GitHub.com/o/r/` are all `github.com/o/r`. The host is lower-cased; the path keeps its case. A remote on this
/// machine's disk (a path or `file://`) names nothing another machine can share: "".
pub fn normalize_origin(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() || u.starts_with('/') || u.starts_with('.') || u.starts_with("file:") { return String::new() }
    let (host, path) = match u.split_once("://") {
        Some((_, rest)) => { let (auth, path) = rest.split_once('/').unwrap_or((rest, "")); (auth.rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("").to_string(), path.to_string()) }
        None => match u.split_once(':') { // scp-like `[user@]host:path` (a Windows drive letter is a path, not a host)
            Some((h, p)) if h.len() > 1 && !h.contains('/') => (h.rsplit('@').next().unwrap_or("").to_string(), p.to_string()),
            _ => return String::new(),
        },
    };
    let mut path = path.trim_matches('/').to_string();
    while let Some(p) = path.strip_suffix(".git") { path = p.trim_end_matches('/').to_string() }
    let host = host.trim().to_lowercase();
    if host.is_empty() || path.is_empty() { return String::new() }
    format!("{host}/{path}")
}
/// The `url` of `[remote "origin"]` in a git config file's text ("" when there is none).
pub fn origin_in_config(text: &str) -> String {
    let mut inside = false;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') { inside = t.replace(' ', "").to_lowercase() == "[remote\"origin\"]"; continue }
        if inside { if let Some((k, v)) = t.split_once('=') { if k.trim().eq_ignore_ascii_case("url") { return v.trim().trim_matches('"').to_string() } } }
    }
    String::new()
}
/// The git config that holds a folder's remotes: the nearest `.git` above it (a worktree's or submodule's `.git` file leads to its
/// git dir, whose `commondir` leads to the shared one).
fn config_of(root: &std::path::Path) -> Option<std::path::PathBuf> { repo_of(root).map(|x| x.1) }
/// The folder holding that nearest `.git` (the repository's, or the worktree's, top) and its config.
fn repo_of(root: &std::path::Path) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let mut d = Some(root);
    while let Some(dir) = d {
        let g = dir.join(".git");
        if g.is_dir() { return Some((dir.to_path_buf(), g.join("config"))) }
        if g.is_file() {
            let t = std::fs::read_to_string(&g).ok()?; let gd = t.trim().strip_prefix("gitdir:")?.trim();
            let gd = if std::path::Path::new(gd).is_absolute() { std::path::PathBuf::from(gd) } else { dir.join(gd) };
            let common = std::fs::read_to_string(gd.join("commondir")).ok().map(|c| { let c = c.trim(); if std::path::Path::new(c).is_absolute() { std::path::PathBuf::from(c) } else { gd.join(c) } }).unwrap_or(gd);
            return Some((dir.to_path_buf(), common.join("config")))
        }
        d = dir.parent();
    }
    None
}
/// A project folder's place inside its git checkout, `/`-separated ("" at the top, or outside any checkout): `boards/a` for
/// `<repo>/boards/a`. With the origin it names the same project on every machine (present/merged.rs `key_of`), kept for a minute.
static REPO_REL_CACHE: OnceLock<RwLock<HashMap<String, (std::time::Instant, String)>>> = OnceLock::new();
static ORIGIN_CACHE: OnceLock<RwLock<HashMap<String, (std::time::Instant, String)>>> = OnceLock::new();
static ROOTS_CACHE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ROOTS_WARM_INFLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MISSING_ROOTS_PENDING: OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = OnceLock::new();
static MISSING_ROOTS_CALLBACKS: OnceLock<std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>> = OnceLock::new();
static MISSING_ROOTS_INFLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

std::thread_local! {
    static NONBLOCKING_ROOTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// While held on the presenter thread, `origin_of_root`, `repo_rel_of_root`, and `origins_and_rels_of_roots`
/// never perform synchronous disk/git-config reads on a cold cache miss; they return `""` while the
/// single-flight background warmer populates the cache and calls back to redraw views if anything changed.
pub struct NonblockingRootsGuard(bool);
impl NonblockingRootsGuard {
    pub fn enter() -> Self { Self(NONBLOCKING_ROOTS.with(|c| c.replace(true))) }
}
impl Drop for NonblockingRootsGuard {
    fn drop(&mut self) { NONBLOCKING_ROOTS.with(|c| c.set(self.0)); }
}

/// Monotonic generation bumped whenever `ORIGIN_CACHE` or `REPO_REL_CACHE` inserts a non-empty root or changes an existing value.
pub fn roots_cache_gen() -> u64 { ROOTS_CACHE_GEN.load(std::sync::atomic::Ordering::Relaxed) }

fn compute_repo_rel(root: &str) -> String {
    let p = std::path::Path::new(root);
    repo_of(p).and_then(|(top, _)| p.strip_prefix(&top).ok().map(|rel| rel.components().filter_map(|c| match c { std::path::Component::Normal(n) => Some(n.to_string_lossy().to_string()), _ => None }).collect::<Vec<_>>().join("/"))).unwrap_or_default()
}

fn compute_origin(root: &str) -> String {
    config_of(std::path::Path::new(root)).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| normalize_origin(&origin_in_config(&t))).unwrap_or_default()
}

pub fn repo_rel_of_root(root: &str) -> String {
    if root.is_empty() { return String::new() }
    let c = REPO_REL_CACHE.get_or_init(Default::default);
    if let Some((_, r)) = c.read().unwrap().get(root) { return r.clone() }
    if NONBLOCKING_ROOTS.with(|nb| nb.get()) { return String::new() }
    let r = compute_repo_rel(root);
    let changed = {
        let mut w = c.write().unwrap();
        let prev = w.insert(root.to_string(), (std::time::Instant::now(), r.clone()));
        prev.map_or(!r.is_empty(), |(_, old)| old != r)
    };
    if changed { ROOTS_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    r
}
/// True when the origin/repo_rel root caches have not been refreshed in the last 55s (so `Recent::view` can trigger a background refresh).
pub fn roots_cache_due() -> bool {
    static LAST_WARM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if ROOTS_WARM_INFLIGHT.load(std::sync::atomic::Ordering::Relaxed) { return false }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let prev = LAST_WARM.load(std::sync::atomic::Ordering::Relaxed);
    if now.saturating_sub(prev) < 55 { return false }
    LAST_WARM.compare_exchange(prev, now, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_ok()
}
/// Refresh expired (older than 50s) or missing `origin_of_root` and `repo_rel_of_root` entries for `roots`.
/// Returns `true` iff any cached origin or repo_rel was inserted or changed.
fn warm_project_roots_inner(roots: &[String]) -> bool {
    const REFRESH_AFTER: std::time::Duration = std::time::Duration::from_secs(50);
    let oc = ORIGIN_CACHE.get_or_init(Default::default);
    let rc = REPO_REL_CACHE.get_or_init(Default::default);
    let due_origins: Vec<String> = {
        let g = oc.read().unwrap();
        roots.iter().filter(|r| !r.is_empty() && g.get(r.as_str()).map_or(true, |(at, _)| at.elapsed() >= REFRESH_AFTER)).cloned().collect()
    };
    let due_rels: Vec<String> = {
        let g = rc.read().unwrap();
        roots.iter().filter(|r| !r.is_empty() && g.get(r.as_str()).map_or(true, |(at, _)| at.elapsed() >= REFRESH_AFTER)).cloned().collect()
    };
    let mut changed = false;
    if !due_origins.is_empty() {
        let updates: Vec<(String, String)> = due_origins.into_iter().map(|r| { let v = compute_origin(&r); (r, v) }).collect();
        let now = std::time::Instant::now();
        let mut w = oc.write().unwrap();
        for (r, v) in updates {
            let prev = w.insert(r, (now, v.clone()));
            if prev.map_or(!v.is_empty(), |(_, old)| old != v) { changed = true; }
        }
    }
    if !due_rels.is_empty() {
        let updates: Vec<(String, String)> = due_rels.into_iter().map(|r| { let v = compute_repo_rel(&r); (r, v) }).collect();
        let now = std::time::Instant::now();
        let mut w = rc.write().unwrap();
        for (r, v) in updates {
            let prev = w.insert(r, (now, v.clone()));
            if prev.map_or(!v.is_empty(), |(_, old)| old != v) { changed = true; }
        }
    }
    if changed {
        ROOTS_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    changed
}
pub fn warm_project_roots(roots: &[String]) {
    let _ = warm_project_roots_inner(roots);
}
/// Return roots absent from `ORIGIN_CACHE` or `REPO_REL_CACHE` (zero disk I/O, zero allocations when all warm).
pub fn missing_project_roots<'a>(roots: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let oc = ORIGIN_CACHE.get_or_init(Default::default).read().unwrap();
    let rc = REPO_REL_CACHE.get_or_init(Default::default).read().unwrap();
    let mut missing = Vec::new();
    for r in roots {
        if !r.is_empty() && (!oc.contains_key(r) || !rc.contains_key(r)) {
            missing.push(r.to_string());
        }
    }
    missing
}
/// Synchronously populate `ORIGIN_CACHE` and `REPO_REL_CACHE` only for roots currently absent from
/// those caches (leaving expired entries to stale-while-revalidate `warm_project_roots_async`).
/// Returns `true` iff any cached origin or repo_rel differed from the cold-miss default (`""`).
fn warm_missing_roots_inner(roots: &[String]) -> bool {
    if roots.is_empty() { return false }
    let oc = ORIGIN_CACHE.get_or_init(Default::default);
    let rc = REPO_REL_CACHE.get_or_init(Default::default);
    let missing_origins: Vec<String> = {
        let g = oc.read().unwrap();
        roots.iter().filter(|r| !r.is_empty() && !g.contains_key(r.as_str())).cloned().collect()
    };
    let missing_rels: Vec<String> = {
        let g = rc.read().unwrap();
        roots.iter().filter(|r| !r.is_empty() && !g.contains_key(r.as_str())).cloned().collect()
    };
    let mut changed = false;
    if !missing_origins.is_empty() {
        let updates: Vec<(String, String)> = missing_origins.into_iter().map(|r| { let v = compute_origin(&r); (r, v) }).collect();
        let now = std::time::Instant::now();
        let mut w = oc.write().unwrap();
        for (r, v) in updates {
            let prev = w.insert(r, (now, v.clone()));
            if prev.map_or(!v.is_empty(), |(_, old)| old != v) { changed = true; }
        }
    }
    if !missing_rels.is_empty() {
        let updates: Vec<(String, String)> = missing_rels.into_iter().map(|r| { let v = compute_repo_rel(&r); (r, v) }).collect();
        let now = std::time::Instant::now();
        let mut w = rc.write().unwrap();
        for (r, v) in updates {
            let prev = w.insert(r, (now, v.clone()));
            if prev.map_or(!v.is_empty(), |(_, old)| old != v) { changed = true; }
        }
    }
    if changed {
        ROOTS_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    changed
}
pub fn warm_missing_roots(roots: &[String]) {
    let _ = warm_missing_roots_inner(roots);
}
/// Non-blocking single-flight warmer for cold-miss project roots: coalesces pending roots onto one
/// background worker and invokes `on_changed` when any newly discovered origin or repo_rel is non-empty.
pub fn warm_missing_roots_async_then(roots: Vec<String>, on_changed: impl FnOnce() + Send + 'static) {
    if roots.is_empty() { return }
    {
        let mut pending = MISSING_ROOTS_PENDING.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        for r in roots {
            if !r.is_empty() { pending.insert(r); }
        }
    }
    {
        let mut cbs = MISSING_ROOTS_CALLBACKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        if cbs.len() < 8 { cbs.push(Box::new(on_changed)); }
    }
    if MISSING_ROOTS_INFLIGHT.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_err() {
        return;
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) { MISSING_ROOTS_INFLIGHT.store(false, std::sync::atomic::Ordering::Release); }
    }
    let work = move || {
        let mut _guard = Some(Reset);
        let mut any_changed = false;
        loop {
            let batch: Vec<String> = {
                let mut p = MISSING_ROOTS_PENDING.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
                p.drain().collect()
            };
            if batch.is_empty() {
                drop(_guard.take());
                let more = !MISSING_ROOTS_PENDING.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                if more && MISSING_ROOTS_INFLIGHT.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_ok() {
                    _guard = Some(Reset);
                    continue;
                }
                break;
            }
            if warm_missing_roots_inner(&batch) { any_changed = true; }
        }
        let cbs: Vec<Box<dyn FnOnce() + Send>> = {
            let mut g = MISSING_ROOTS_CALLBACKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *g)
        };
        if any_changed {
            for cb in cbs { cb(); }
        }
    };
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn_blocking(work);
    } else {
        std::thread::spawn(work);
    }
}
/// Stale-while-revalidate background refresh of `origin_of_root` / `repo_rel_of_root` for `roots`, guarded by `ROOTS_WARM_INFLIGHT`.
pub fn warm_project_roots_async(roots: Vec<String>) {
    warm_project_roots_async_then(roots, || {});
}
/// Like `warm_project_roots_async`, invoking `on_changed` if any refreshed origin or repo_rel changed.
pub fn warm_project_roots_async_then(roots: Vec<String>, on_changed: impl FnOnce() + Send + 'static) {
    if roots.is_empty() { return }
    if ROOTS_WARM_INFLIGHT.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_err() {
        return;
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) { ROOTS_WARM_INFLIGHT.store(false, std::sync::atomic::Ordering::Release); }
    }
    let work = move || {
        let _guard = Reset;
        if warm_project_roots_inner(&roots) {
            on_changed();
        }
    };
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn_blocking(work);
    } else {
        std::thread::spawn(work);
    }
}
/// Batch lookup of `(origin, repo_rel)` for a slice of roots: acquires each cache `RwLock::read` once instead of 2*N times,
/// serving cached values (stale-while-revalidate) and falling back to disk only on cold cache misses.
pub fn origins_and_rels_of_roots(roots: &[&str]) -> HashMap<String, (String, String)> {
    let mut origins: Vec<Option<String>> = vec![None; roots.len()];
    let mut rels: Vec<Option<String>> = vec![None; roots.len()];
    {
        let oc = ORIGIN_CACHE.get_or_init(Default::default).read().unwrap();
        for (i, r) in roots.iter().enumerate() {
            if r.is_empty() { origins[i] = Some(String::new()); continue }
            if let Some((_, o)) = oc.get(*r) { origins[i] = Some(o.clone()); }
        }
    }
    {
        let rc = REPO_REL_CACHE.get_or_init(Default::default).read().unwrap();
        for (i, r) in roots.iter().enumerate() {
            if r.is_empty() { rels[i] = Some(String::new()); continue }
            if let Some((_, rel)) = rc.get(*r) { rels[i] = Some(rel.clone()); }
        }
    }
    let nb = NONBLOCKING_ROOTS.with(|c| c.get());
    let mut out = HashMap::with_capacity(roots.len());
    for (i, r) in roots.iter().enumerate() {
        let o = origins[i].take().unwrap_or_else(|| if nb { String::new() } else { origin_of_root(r) });
        let rel = rels[i].take().unwrap_or_else(|| if nb { String::new() } else { repo_rel_of_root(r) });
        out.insert((*r).to_string(), (o, rel));
    }
    out
}
/// Async batch lookup of `(origin, repo_rel)` for `roots`: acquires each cache `RwLock::read` once
/// on the fast path (zero blocking I/O when warm), and offloads any cold cache misses to `spawn_blocking`.
pub async fn origins_and_rels_of_roots_async(roots: Vec<String>) -> HashMap<String, (String, String)> {
    let mut origins: Vec<Option<String>> = vec![None; roots.len()];
    let mut rels: Vec<Option<String>> = vec![None; roots.len()];
    {
        let oc = ORIGIN_CACHE.get_or_init(Default::default).read().unwrap();
        for (i, r) in roots.iter().enumerate() {
            if r.is_empty() { origins[i] = Some(String::new()); continue }
            if let Some((_, o)) = oc.get(r.as_str()) { origins[i] = Some(o.clone()); }
        }
    }
    {
        let rc = REPO_REL_CACHE.get_or_init(Default::default).read().unwrap();
        for (i, r) in roots.iter().enumerate() {
            if r.is_empty() { rels[i] = Some(String::new()); continue }
            if let Some((_, rel)) = rc.get(r.as_str()) { rels[i] = Some(rel.clone()); }
        }
    }
    let mut missing_origins: Vec<String> = Vec::new();
    let mut missing_rels: Vec<String> = Vec::new();
    let mut out = HashMap::with_capacity(roots.len());
    for (i, r) in roots.iter().enumerate() {
        let o = origins[i].take();
        let rel = rels[i].take();
        if o.is_none() { missing_origins.push(r.clone()); }
        if rel.is_none() { missing_rels.push(r.clone()); }
        out.insert(r.clone(), (o.unwrap_or_default(), rel.unwrap_or_default()));
    }
    if missing_origins.is_empty() && missing_rels.is_empty() {
        return out;
    }
    let resolved = tokio::task::spawn_blocking(move || {
        let o_updates: Vec<(String, String)> = missing_origins.into_iter().map(|r| { let v = compute_origin(&r); (r, v) }).collect();
        let r_updates: Vec<(String, String)> = missing_rels.into_iter().map(|r| { let v = compute_repo_rel(&r); (r, v) }).collect();
        let now = std::time::Instant::now();
        let mut changed = false;
        if !o_updates.is_empty() {
            let mut w = ORIGIN_CACHE.get_or_init(Default::default).write().unwrap();
            for (r, v) in &o_updates {
                let prev = w.insert(r.clone(), (now, v.clone()));
                if prev.map_or(true, |(_, old)| old != *v) { changed = true; }
            }
        }
        if !r_updates.is_empty() {
            let mut w = REPO_REL_CACHE.get_or_init(Default::default).write().unwrap();
            for (r, v) in &r_updates {
                let prev = w.insert(r.clone(), (now, v.clone()));
                if prev.map_or(true, |(_, old)| old != *v) { changed = true; }
            }
        }
        if changed {
            ROOTS_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        (o_updates, r_updates)
    }).await;
    if let Ok((o_updates, r_updates)) = resolved {
        for (r, v) in o_updates {
            if let Some(entry) = out.get_mut(&r) { entry.0 = v; }
        }
        for (r, v) in r_updates {
            if let Some(entry) = out.get_mut(&r) { entry.1 = v; }
        }
    }
    out
}
/// A project folder's normalized origin ("" for none), read from its git config (no process), kept cached (stale-while-revalidate).
pub fn origin_of_root(root: &str) -> String {
    if root.is_empty() { return String::new() }
    let c = ORIGIN_CACHE.get_or_init(Default::default);
    if let Some((_, o)) = c.read().unwrap().get(root) { return o.clone() }
    if NONBLOCKING_ROOTS.with(|nb| nb.get()) { return String::new() }
    let o = compute_origin(root);
    let changed = {
        let mut w = c.write().unwrap();
        let prev = w.insert(root.to_string(), (std::time::Instant::now(), o.clone()));
        prev.map_or(!o.is_empty(), |(_, old)| old != o)
    };
    if changed { ROOTS_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    o
}
/// Which linked machines' projects are shown as one with a project of this machine: `far` project id -> `local` project id, when
/// their origins are the same (and not ""). `local` and `far` are `(id, normalized origin)`; of several local projects of one
/// repository, the first in `local`'s order takes the linked ones.
pub fn unify(local: &[(String, String)], far: &[(String, String)]) -> HashMap<String, String> {
    let mut by: HashMap<&str, &str> = HashMap::new();
    for (id, o) in local { if !o.is_empty() { by.entry(o.as_str()).or_insert(id.as_str()); } }
    far.iter().filter_map(|(f, o)| by.get(o.as_str()).map(|l| (f.clone(), l.to_string()))).collect()
}

impl Mirrors {
    /// The origins a linked machine says its projects have (machine_list's `origin`), by the mirror's id `<link>~<id>`; replaces that link's.
    pub fn set_origins(&self, link: &str, projects: &[(String, String)]) { let _ = self.set_origins_keyed(link, &projects.iter().map(|(i, o)| (i.clone(), o.clone(), String::new())).collect::<Vec<_>>()); }
    /// `set_origins` with the key each project has on its machine (`present::merged::key_of`): an origin key names the project's folder inside
    /// its repository after the origin (`github.com/o/r/boards/a`), which is kept as its `rel`. A machine of 0.16.0 or older sends the origin alone.
    pub fn set_origins_keyed(&self, link: &str, projects: &[(String, String, String)]) -> bool {
        let pre = format!("{link}~");
        let moved = { let mut r = self.rels.write().unwrap();
          let mine = |r: &HashMap<String, String>| { let mut v: Vec<(String, String)> = r.iter().filter(|(k, _)| k.starts_with(&pre)).map(|(k, v)| (k.clone(), v.clone())).collect(); v.sort(); v };
          let was = mine(&r); r.retain(|k, _| !k.starts_with(&pre));
          for (id, o, key) in projects { let rel = crate::present::merged::rel_in_key(o, key); if !rel.is_empty() { r.insert(format!("{pre}{id}"), rel); } }
          was != mine(&r) };
        let projects: Vec<(String, String)> = projects.iter().map(|(i, o, _)| (i.clone(), o.clone())).collect();
        let mut g = self.origins.write().unwrap();
        let before: Vec<(String, String)> = { let mut v: Vec<_> = g.iter().filter(|(k, _)| k.starts_with(&pre)).map(|(k, v)| (k.clone(), v.clone())).collect(); v.sort(); v };
        g.retain(|k, _| !k.starts_with(&pre));
        for (id, o) in projects { if !o.is_empty() { g.insert(format!("{pre}{id}"), o.clone()); } }
        let after: Vec<(String, String)> = { let mut v: Vec<_> = g.iter().filter(|(k, _)| k.starts_with(&pre)).map(|(k, v)| (k.clone(), v.clone())).collect(); v.sort(); v };
        let changed = self.known.write().unwrap().insert(link.to_string()) || before != after || moved;
        if changed { self.bump(); }
        changed
    }
    /// A mirrored project's origin: "" when its machine said it has none, `UNKNOWN` ("?") while that machine has not said yet (asked at once:
    /// `present::merged` never keys such a project by machine/id, which would show one repository twice; it takes the registry's key or waits).
    pub fn origin(&self, far_id: &str) -> String {
        if let Some(o) = self.origins.read().unwrap().get(far_id) { return o.clone() }
        let link = far_id.split_once('~').map_or("", |x| x.0);
        if self.known.read().unwrap().contains(link) { return String::new() }
        self.asked.notify_one();
        UNKNOWN.to_string()
    }
    /// A mirrored project's folder inside its repository ("" at its top, or not said: a machine of 0.16.0 or older).
    pub fn rel(&self, far_id: &str) -> String { self.rels.read().unwrap().get(far_id).cloned().unwrap_or_default() }
    /// Whether a linked machine answered when last asked (the origin watch asks each one every minute).
    pub fn set_away(&self, link: &str, away: bool) { let mut g = self.away.write().unwrap(); let was = g.contains(link); if away { g.insert(link.to_string()); } else { g.remove(link); }
        { let mut at = self.away_at.write().unwrap(); if !away { at.remove(link); } else if !was { at.insert(link.to_string(), crate::hub::now_ms()); } } if was != away { eprintln!("machines: {link} {}", if away { "is away" } else { "answers" }); drop(g); self.bump(); self.enrich_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed); } }
    /// Since when `link` has not answered (unix ms), None while it answers.
    pub fn away_since(&self, link: &str) -> Option<u64> { if !self.away.read().unwrap().contains(link) { return None } Some(self.away_at.read().unwrap().get(link).copied().unwrap_or(0)) }
    pub fn bump(&self) { self.gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    /// The merged rows changed with no log line of this hub saying so (an origin learned, a machine away or back): every client draws again
    /// (`mirrors.gen` info; the phones' lists are pushed by data/1 `far_pushes`).
    pub async fn publish(&self, hub: &crate::hub::Hub) {
        use std::sync::atomic::Ordering::Relaxed;
        let g = self.gen.load(Relaxed);
        if self.published.swap(g, Relaxed) != g { hub.set_info("mirrors.gen", &g.to_string()).await; }
    }
    /// The marker of a shown machine, by its name (`mark_of`), labelled among all of them (`labels`).
    pub fn mark(&self, machine: &str) -> Value {
        let names = self.names();
        self.mark_in(machine, &names, &self.labels_with(&names))
    }
    fn mark_in(&self, machine: &str, names: &[(String, String)], labels: &HashMap<String, String>) -> Value {
        let away = names.iter().any(|(l, n)| n == machine && self.away.read().unwrap().contains(l));
        match labels.get(machine) { Some(short) => mark_as(machine, short, away), None => mark_of(machine, away) }
    }
    /// `mark` of each of these machines, by name, from one reading of the fleet.
    pub fn marks<'a>(&self, machines: impl IntoIterator<Item = &'a str>) -> HashMap<String, Value> {
        let names = self.names();
        let labels = self.labels_with(&names);
        machines.into_iter().map(|n| (n.to_string(), self.mark_in(n, &names, &labels))).collect()
    }
    /// What each machine is called where room is short (`machine_label`): this one, the shown linked ones and those only the registry knows, so
    /// a machine reads the same in the switcher, on a row and in a menu.
    pub fn labels(&self) -> Arc<HashMap<String, String>> { self.labels_with(&self.names()) }
    fn labels_with(&self, names: &[(String, String)]) -> Arc<HashMap<String, String>> {
        let reg = crate::net::registry::cached_arc();
        let here = self.here.read().unwrap();
        if let Some(l) = &*self.labels.read().unwrap() { if l.here == *here && l.names.iter().eq(names.iter().map(|(_, n)| n)) && Arc::ptr_eq(&l.reg, &reg) { return l.of.clone() } }
        let of = Arc::new(crate::machine_label::labels(std::iter::once(here.as_str()).chain(names.iter().map(|(_, n)| n.as_str())).chain(reg.iter().flat_map(|p| p.machines.iter().map(|m| m.machine.as_str())))));
        *self.labels.write().unwrap() = Some(Labels { here: here.clone(), names: names.iter().map(|(_, n)| n.clone()).collect(), reg, of: of.clone() });
        of
    }
    /// The machine chips of merged projects with their machines' labels (`merged_projects` sees one project's machines at a time).
    pub fn label_chips(&self, list: &mut [crate::present::merged::MergedProject]) {
        let labels = self.labels();
        for p in list {
            if p.machines.iter().all(|c| labels.get(c["name"].as_str().unwrap_or("")).map_or(true, |l| c["short"] == l.as_str())) { continue }
            for c in Arc::make_mut(&mut p.machines).iter_mut() {
                let Some(l) = c["name"].as_str().and_then(|n| labels.get(n)) else { continue };
                if c["note"].as_str().is_some_and(|n| !n.is_empty()) { c["note"] = serde_json::json!(format!("{l} is off")) }
                for (k, v) in words(l) { c[k] = Value::String(v) }
            }
        }
    }
}
/// `Mirrors::labels` and what they were made from.
struct Labels { here: String, names: Vec<String>, reg: Arc<Vec<crate::present::merged::RegProject>>, of: Arc<HashMap<String, String>> }
/// How a stored project key names its machine (`present::merged::key_of`), and so never changed: pins and groups are kept under it. Two long names
/// can be one letter here; what a person reads is `machine_label`'s.
pub fn key_name(name: &str) -> String {
    let first = name.split('.').next().unwrap_or("").trim();
    if first.chars().count() <= 12 { first.to_string() } else { first.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default() }
}
/// The marker on a thread of another machine, wherever threads are listed (sidebar rows, the Active view, the thread header):
/// `short` on the row, `name` in the header and on hover, `away` when that machine did not answer (drawn dimmer, "away" after it).
/// A thread of this machine has none. `label` ("on desktop") goes after a project's name (its sidebar header, the window's breadcrumb), `runs`
/// ("runs on desktop") under the composer: where an agent sent from there runs. One wording everywhere, the phones' too (docs/PHONE-DATA.md).
pub fn mark_of(machine: &str, away: bool) -> Value {
    if machine.is_empty() { return Value::Null }
    mark_as(machine, &crate::machine_label::label(machine), away)
}
fn mark_as(machine: &str, short: &str, away: bool) -> Value {
    if machine.is_empty() { return Value::Null }
    let mut m = serde_json::json!({"name": machine, "away": away});
    for (k, v) in words(short) { m[k] = Value::String(v) }
    m
}
/// A marker's words for a machine's label.
fn words(short: &str) -> [(&'static str, String); 3] { [("short", short.to_string()), ("label", format!("on {short}")), ("runs", format!("runs on {short}"))] }

/// The thread a link names (`backplane://thread/<id>`), as this hub opens it: one of this machine by its id; one of a linked machine as
/// `<link>~<id>`, whether the link names that machine by its link id or by its name (`framework-1~t9`, the full or the short name), once
/// this hub mirrors it; this machine's own name before `~` is this machine. `far` is the shown machines' (name, mirror), `here` this one's name.
pub fn thread_ref(id: &str, here: &str, local: &dyn Fn(&str) -> bool, far: &[(String, &crate::state::State)]) -> Option<String> {
    let live = |st: &crate::state::State, k: &str| st.threads.get(k).map_or(false, |t| !t.deleted);
    let Some((m, t)) = id.split_once('~') else { return local(id).then(|| id.to_string()) };
    if m.is_empty() || t.is_empty() { return None }
    if far.iter().any(|(_, st)| live(st, id)) { return Some(id.to_string()) }
    let named = |n: &str| crate::machine_label::answers_to(n, m) || key_name(n).eq_ignore_ascii_case(m); // (links written before the labels name a machine as its key does)
    // more than one machine may answer to a short name: the one that has the thread
    let on = |st: &crate::state::State| st.threads.keys().find(|k| k.split_once('~').map_or(false, |(_, x)| x == t) && live(st, k)).cloned();
    if let Some(id) = far.iter().filter(|(n, _)| named(n)).find_map(|(_, st)| on(st)) { return Some(id) }
    (named(here) && local(t)).then(|| t.to_string())
}

/// Ask one linked machine for its projects' origins (machine_list), bounded. Away only when it does not answer at all (no reply on the link): a
/// machine that answers and refuses (an older build, not shared) is up, and its origins come from the rows it sends (net/registry.rs).
/// The signed RPC transport treats upstream gateway errors as an unavailable hub.
pub async fn ask_origins(hub: &crate::hub::Hub, link: &str) {
    use crate::net::quiet::{Plan,Poll,Action};
    let plan=Plan::for_peer(&hub.cfg.home,link,Poll::Projects,String::new());
    let mirrors = hub.mirrors();
    if plan.action == Action::Skip {
        let known = mirrors.known.read().unwrap().contains(link);
        if known && !mirrors.away.read().unwrap().contains(link) { return }
    }
    let version = mirrors.registry_versions.lock().unwrap().get(link).copied();
    let t0 = std::time::Instant::now();
    let r = match tokio::time::timeout(std::time::Duration::from_secs(15), hub.far_call(link, "machine_list", "machine_list", &serde_json::json!({}))).await { Ok(r) => r, Err(_) => Err("that machine is away".to_string()) };
    match &r {
        Err(e) if e == "that machine is away" => {
            if !crate::net::peerws::is_draining(&hub.cfg.home, link) {
                if !hub.mirrors().away.read().unwrap().contains(link) {
                    eprintln!("machines: {link}: machine_list got no answer after {} ms", t0.elapsed().as_millis());
                }
                hub.mirrors().set_away(link, true);
            }
        }
        // (it answers but will not say: its origins are taken as none, unless its registry rows say them; never waited for)
        Err(e) => { hub.mirrors().set_away(link, false); if hub.mirrors().known.write().unwrap().insert(link.to_string()) { hub.mirrors().bump(); eprintln!("machines: {link} answers but not machine_list: {e}"); } }
        Ok(_) => hub.mirrors().set_away(link, false),
    }
    if let Ok((true, b)) = r {
        // A registry push can beat the reply to a request sent before the push.
        // Publish only if that link still has the version we started with.
        {
            let versions = mirrors.registry_versions.lock().unwrap();
            if versions.get(link).copied() == version {
                mirrors.set_origins_keyed(link, &keyed_rows(&b["projects"]));
            }
        }
        if b["projects"].is_array(){plan.ack(Value::Null)}
        if let Some(m) = b["models"].as_str().filter(|s| !s.is_empty()) {
            if hub.mirrors().set_models(link, m) {
                hub.bump_views();
            }
        }
    }
}
/// The shown links whose origins are not known yet (a link just made), and not away: what a list about to be drawn asks for first.
pub fn unknown_links(hub: &crate::hub::Hub) -> Vec<String> {
    let m = hub.mirrors(); let k = m.known.read().unwrap(); let a = m.away.read().unwrap();
    m.names().into_iter().map(|(l, _)| l).filter(|l| !k.contains(l) && !a.contains(l)).collect()
}
/// A machine known only from the registry (no mirror here yet) that is linked and answers is on, not off: its chips say so (`present::merged`).
pub fn live_chips(m: &Mirrors, chips: &mut [Value]) {
    let names = m.names(); let away = m.away.read().unwrap();
    live_chips_with(&names, &away, chips);
}
/// Batch `live_chips` across all merged projects: acquires `m.names()` and `m.away` once instead of once per project.
pub fn live_chips_all(m: &Mirrors, list: &mut [crate::present::merged::MergedProject]) {
    if !list.iter().any(|p| p.machines.iter().any(|c| c["state"] == "off")) {
        return;
    }
    let names = m.names(); let away = m.away.read().unwrap();
    for p in list.iter_mut() {
        if p.machines.iter().any(|c| c["state"] == "off") {
            live_chips_with(&names, &away, std::sync::Arc::make_mut(&mut p.machines).as_mut_slice());
        }
    }
}
fn live_chips_with(names: &[(String, String)], away: &std::collections::HashSet<String>, chips: &mut [Value]) {
    for c in chips.iter_mut() {
        if c["state"] != "off" { continue }
        let n = c["name"].as_str().unwrap_or("");
        if names.iter().any(|(l, nm)| nm == n && !away.contains(l)) { c["state"] = serde_json::json!("on"); c["dim"] = serde_json::json!(false); c["away"] = serde_json::json!(false); c["note"] = serde_json::json!(""); }
    }
}
/// A machine's origins as its own registry rows say them (`registry.put` from it: the path that works when this hub cannot call it).
impl Mirrors { pub fn origins_from_rows(&self, link: &str, rows: &Value) -> bool {
    let ps = keyed_rows(&rows["projects"]);
    if rows["projects"].is_array() {
        let mut versions = self.registry_versions.lock().unwrap();
        *versions.entry(link.to_owned()).or_default() += 1;
        self.set_origins_keyed(link, &ps)
    } else {
        false
    }
} }
/// `[{id, origin, key}]` (machine_list's projects, a registry row's) as `(id, origin, key)`.
fn keyed_rows(ps: &Value) -> Vec<(String, String, String)> {
    let f = |p: &Value, k: &str| p[k].as_str().unwrap_or("").to_string();
    ps.as_array().into_iter().flatten().map(|p| (f(p, "id"), f(p, "origin"), f(p, "key"))).filter(|(i, _, _)| !i.is_empty()).collect()
}

/// Ask each linked machine for its projects' origins (machine_list) now and every minute, so the sidebar can show a repository
/// that is on both machines as one project, and sync this hub's rows with the registry on the home. Display only: nothing here is a decision.
pub fn watch_origins(hub: Arc<crate::hub::Hub>) {
    tokio::spawn(async move {
        hub.mirrors().set_here(&crate::net::botnet::name().await);
        loop {
            for (link, _, _) in hub.far_machines() { ask_origins(&hub, &link).await; }
            // the registry on the home: this hub's rows go there, the merged list comes back (net/registry.rs)
            let _ = tokio::time::timeout(std::time::Duration::from_secs(30), crate::net::registry::tick(&hub, &hub.mirrors().here())).await;
            hub.mirrors().publish(&hub).await;
            // every minute, or at once when the sidebar met a project whose machine has not said its origin yet (a link just made)
            // (an early ask at most every 5 s: a machine that does not answer keeps its origins unknown, and every drawing asks again)
            let began = std::time::Instant::now();
            // (a machine linked just now is asked, and sent this hub's rows, within 2 s: its copies are keyed and listed before its history arrives)
            let links: std::collections::HashSet<String> = hub.far_machines().into_iter().map(|x| x.0).collect();
            let new_link = async { loop { tokio::time::sleep(std::time::Duration::from_secs(2)).await; if hub.far_machines().into_iter().any(|x| !links.contains(&x.0)) { break } } };
            tokio::select! { _ = tokio::time::sleep(std::time::Duration::from_secs(crate::net::quiet::Poll::Projects.interval())) => {}, _=hub.quiet.projects.notified()=>{}, _ = hub.mirrors().asked.notified() => {}, _ = new_link => {} }
            let wait = std::time::Duration::from_secs(5).saturating_sub(began.elapsed()).max(std::time::Duration::from_millis(300)); tokio::time::sleep(wait).await;
        }
    });
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    #[test] fn every_form_of_one_remote_is_one_origin() {
        let want = "github.com/BackplaneWorks/Backplane";
        for u in ["git@github.com:BackplaneWorks/Backplane.git", "https://github.com/BackplaneWorks/Backplane", "https://github.com/BackplaneWorks/Backplane.git",
                  "https://github.com/BackplaneWorks/Backplane/", "https://i2cjak@GitHub.com/BackplaneWorks/Backplane.git/", "ssh://git@github.com:22/BackplaneWorks/Backplane.git",
                  "ssh://git@GITHUB.COM/BackplaneWorks/Backplane", "  git@github.com:/BackplaneWorks/Backplane.git\n", "https://u:pw@github.com:443/BackplaneWorks/Backplane"] {
            assert_eq!(normalize_origin(u), want, "{u}");
        }
        assert_ne!(normalize_origin("git@github.com:BackplaneWorks/Other.git"), want);
        for u in ["", "/home/h/repo.git", "../up", "file:///srv/r.git", "C:/r", "https://github.com/"] { assert_eq!(normalize_origin(u), "", "{u:?}"); }
    }
    #[test] fn the_origin_is_read_from_the_config_and_through_a_worktree() {
        let cfg = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = git@x.org:a/b\n[remote \"origin\"]\n\turl = https://github.com/BackplaneWorks/Backplane.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        assert_eq!(origin_in_config(cfg), "https://github.com/BackplaneWorks/Backplane.git"); assert_eq!(origin_in_config("[remote \"upstream\"]\nurl = a:b\n"), "");
        let d = crate::plat::tmp::dir("origin");
        let (main, wt) = (d.join("main"), d.join("main/.backplane/worktrees/w"));
        std::fs::create_dir_all(main.join(".git/worktrees/w")).unwrap(); std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::fs::write(main.join(".git/config"), cfg).unwrap(); std::fs::write(main.join(".git/worktrees/w/commondir"), "../..\n").unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/w").display())).unwrap();
        for r in [main.clone(), wt.clone(), wt.join("sub")] { assert_eq!(origin_of_root(&r.to_string_lossy()), "github.com/BackplaneWorks/Backplane", "{r:?}"); }
        assert_eq!(origin_of_root(&d.to_string_lossy()), ""); assert_eq!(origin_of_root(""), "");
        // a project's folder inside its checkout (#1168): "" at the top and a worktree's top, the path below it otherwise
        std::fs::create_dir_all(main.join("boards/a")).unwrap();
        for (r, want) in [(main.clone(), ""), (main.join("boards/a"), "boards/a"), (wt.clone(), ""), (wt.join("sub"), "sub"), (d.to_path_buf(), "")] { assert_eq!(repo_rel_of_root(&r.to_string_lossy()), want, "{r:?}"); }
    }
    #[test] fn projects_of_one_repository_are_one_and_others_stay_apart() {
        let s = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let u = unify(&s(&[("p1", "github.com/o/r"), ("p2", ""), ("p3", "github.com/o/r"), ("p4", "gitlab.com/o/x")]), &s(&[("L~a", "github.com/o/r"), ("L~b", ""), ("L~c", "github.com/o/q"), ("M~d", "gitlab.com/o/x")]));
        assert_eq!(u.len(), 2); assert_eq!(u["L~a"], "p1"); assert_eq!(u["M~d"], "p4");
        let m = Mirrors::default(); m.set_origins("L", &s(&[("a", "github.com/o/r"), ("b", "")])); assert_eq!((m.origin("L~a").as_str(), m.origin("L~b").as_str()), ("github.com/o/r", ""));
        m.set_origins("L", &s(&[("c", "x/y")])); assert_eq!((m.origin("L~a").as_str(), m.origin("L~c").as_str()), ("", "x/y"));
        // a machine of 0.16.1 says each project's key: its folder in the repository is read from it
        m.set_origins_keyed("L", &[("a".into(), "github.com/o/r".into(), "github.com/o/r/boards/a".into()), ("b".into(), "github.com/o/r".into(), "github.com/o/r".into()), ("c".into(), "".into(), "laptop/c".into())]);
        assert_eq!((m.rel("L~a").as_str(), m.rel("L~b").as_str(), m.rel("L~c").as_str(), m.origin("L~a").as_str()), ("boards/a", "", "", "github.com/o/r"));
        m.set_origins("L", &s(&[("a", "github.com/o/r")])); assert_eq!(m.rel("L~a"), "", "a 0.16.0 answer says no folder");
        m.set_names(Arc::new(|| vec![("L".to_string(), "framework-1".to_string())]));
        assert_eq!(m.mark("framework-1"), serde_json::json!({"name":"framework-1","short":"framework-1","away":false,"label":"on framework-1","runs":"runs on framework-1"}));
        m.set_away("L", true); assert_eq!(m.mark("framework-1")["away"], true); m.set_away("L", false); assert_eq!(m.mark("framework-1")["away"], false);
    }
    #[test] fn a_thread_link_opens_by_link_id_or_machine_name_and_this_machines_own_name_is_here() {
        let mut f = crate::state::State::new(); f.lean = true;
        for e in [serde_json::json!({"$":"ProjectCreated","id":"L~p1","title":"P","root":"/r","at":1}), serde_json::json!({"$":"ThreadCreated","id":"L~t9","project":"L~p1","title":"T","at":2})] { f.apply(&e); }
        let far = vec![("framework-1.tail.ts.net".to_string(), &f)];
        let local = |i: &str| i == "t1";
        let r = |id: &str| thread_ref(id, "desk", &local, &far);
        assert_eq!(r("t1").as_deref(), Some("t1")); assert_eq!(r("t2"), None);
        assert_eq!(r("L~t9").as_deref(), Some("L~t9"), "by its link id");
        assert_eq!(r("framework-1~t9").as_deref(), Some("L~t9"), "by the machine's short name"); assert_eq!(r("framework-1.tail.ts.net~t9").as_deref(), Some("L~t9"));
        assert_eq!(r("framework-1~t8"), None, "not mirrored (yet)"); assert_eq!(r("lab~t9"), None, "no such machine");
        assert_eq!(r("desk~t1").as_deref(), Some("t1"), "this machine by its own name"); assert_eq!(r("~t1"), None);
    }
    #[test] fn a_marker_is_short_on_the_row_and_full_in_the_header_and_none_for_this_machine() {
        assert_eq!(mark_of("", false), Value::Null);
        assert_eq!(mark_of("framework-1.tail9e0cf2.ts.net", true), serde_json::json!({"name":"framework-1.tail9e0cf2.ts.net","short":"framework-1","away":true,"label":"on framework-1","runs":"runs on framework-1"}));
        assert_eq!(key_name("a-very-long-machine-name"), "A", "stored keys stay as they were"); assert_eq!(key_name("desk"), "desk");
    }
    #[test] fn every_machine_shown_has_its_own_label_wherever_it_is_marked() {
        let m = Mirrors::default(); m.set_here("desktop");
        m.set_names(Arc::new(|| vec![("L".into(), "alex-cloud-hub".into()), ("M".into(), "alex-cloud-hub-2".into()), ("N".into(), "bot-home".into())]));
        m.set_away("M", true);
        assert_eq!(m.mark("alex-cloud-hub"), serde_json::json!({"name":"alex-cloud-hub","short":"cloud-hub","away":false,"label":"on cloud-hub","runs":"runs on cloud-hub"}));
        assert_eq!(m.marks(["alex-cloud-hub", "alex-cloud-hub-2"]), ["alex-cloud-hub", "alex-cloud-hub-2"].map(|n| (n.to_string(), m.mark(n))).into());
        assert_eq!((m.mark("alex-cloud-hub-2")["short"].clone(), m.mark("alex-cloud-hub-2")["away"].clone()), ("cloud-hub-2".into(), true.into()));
        // a project on both, one of them away: its chips read as the marks do
        let mut st = [crate::state::State::new(), crate::state::State::new()];
        for (s, l) in st.iter_mut().zip(["L", "M"]) { s.lean = true; s.apply(&serde_json::json!({"$":"ProjectCreated","id":format!("{l}~p1"),"title":"P","root":"/r","at":1})); }
        let far = vec![("alex-cloud-hub".to_string(), &st[0]), ("alex-cloud-hub-2".to_string(), &st[1])];
        let here = crate::state::State::new();
        let mut list = crate::present::merged::merged_projects(&here, &far, &|n| n.ends_with('2'), &|_| "github.com/o/r".into(), "desktop", &[]);
        m.label_chips(&mut list);
        let c = &list[0].machines; assert_eq!(c.iter().map(|c| c["short"].as_str().unwrap()).collect::<Vec<_>>(), ["cloud-hub", "cloud-hub-2"]);
        assert_eq!((c[0]["note"].as_str(), c[1]["note"].as_str(), c[1]["label"].as_str()), (Some(""), Some("cloud-hub-2 is off"), Some("on cloud-hub-2")));
    }
    #[test] fn a_link_naming_two_machines_alike_opens_the_one_with_the_thread() {
        let mk = |id: &str| { let mut f = crate::state::State::new(); f.lean = true; f.apply(&serde_json::json!({"$":"ThreadCreated","id":id,"project":"p","title":"T","at":2})); f };
        let (a, b) = (mk("L~t1"), mk("M~t2"));
        let far = vec![("alex-cloud-hub".to_string(), &a), ("alex-cloud-hub-2".to_string(), &b)];
        for id in ["A~t2", "cloud-hub-2~t2", "alex-cloud-hub-2~t2"] { assert_eq!(thread_ref(id, "desk", &|_| false, &far).as_deref(), Some("M~t2"), "{id}") }
    }
    #[test] fn warm_project_roots_keeps_gen_stable_when_unchanged() {
        let d = crate::plat::tmp::dir("mirror-warm-gen");
        let root = d.to_string_lossy().to_string();
        let _ = origin_of_root(&root);
        let _ = repo_rel_of_root(&root);
        assert!(!warm_project_roots_inner(&[root.clone()]), "re-warming unchanged roots must not report a change or bump roots_cache_gen");
        warm_project_roots_async(vec![root]);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn missing_project_roots_and_warm_missing_roots() {
        let d = crate::plat::tmp::dir("mirror-missing-warm");
        let git_dir = d.join(".git");
        let sub = d.join("boards").join("a");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(git_dir.join("config"), "[remote \"origin\"]\n\turl = https://github.com/org/repo.git\n").unwrap();
        let sub_s = sub.to_string_lossy().to_string();

        assert_eq!(missing_project_roots([sub_s.as_str()]), vec![sub_s.clone()]);
        let g0 = roots_cache_gen();
        warm_missing_roots(&[sub_s.clone()]);
        assert!(roots_cache_gen() > g0, "warming missing root must bump roots_cache_gen");
        assert!(missing_project_roots([sub_s.as_str()]).is_empty(), "warmed root must no longer be missing");

        let meta = origins_and_rels_of_roots(&[sub_s.as_str()]);
        assert_eq!(meta.get(&sub_s), Some(&("github.com/org/repo".to_string(), "boards/a".to_string())));

        // Calling warm_missing_roots again on already-warm roots is a no-op
        let g1 = roots_cache_gen();
        warm_missing_roots(&[sub_s]);
        assert_eq!(roots_cache_gen(), g1);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn peer_models_store_validates_bumps_gen_and_forgets() {
        let m = Mirrors::default();
        let g0 = m.generation();
        assert_eq!(m.models("p1"), None);
        assert!(!m.set_models("", r#"{"probed":true}"#));
        assert!(!m.set_models("p1", ""));
        assert!(!m.set_models("p1", "not-json"));
        assert!(!m.set_models("p1", "[1,2]"));
        assert_eq!(m.generation(), g0, "invalid models must not bump generation");

        let v1 = r#"{"probed":true,"codex":["gpt-6"],"about":{"codex":{"cli":"codex 1"}}}"#;
        assert!(m.set_models("p1", v1));
        assert_eq!(m.models("p1").as_deref(), Some(v1));
        let g1 = m.generation();
        assert!(g1 > g0);
        assert!(!m.set_models("p1", v1), "unchanged models must not bump generation");
        assert_eq!(m.generation(), g1);

        let v2 = r#"{"probed":true,"claude":["opus"],"about":{"claude":{"cli":"2.1"}}}"#;
        assert!(m.set_models("p1", v2));
        assert_eq!(m.models("p1").as_deref(), Some(v2));
        assert!(m.generation() > g1);

        m.forget_models("p1");
        assert_eq!(m.models("p1"), None);
    }
}
