//! Files of the person's projects for every client, local or remote (docs/file-links.md).
//!
//! - `check`: the one access rule. A path (absolute or `~/`) is served only when its real file (every link followed) is a regular file under a live
//!   project's folder, a live thread's worktree or another allowed root (`<home>/attachments`, `<home>/far-files`, the setting `files.share.roots`),
//!   and nothing on its way from that root is hidden (a dot name other than `.backplane` and `.github`) or names a secret (`.env`, keys, credentials,
//!   a vault). Nothing under a Backplane home is served except those two folders of this hub's own.
//! - `/file?path=<p>` (credential: the hub token or a paired device's, as every route): the file, streamed straight off the disk, with one
//!   `bytes=a-b` range, `ETag` and `If-Range`, so a client resumes a big download where it stopped. `HEAD` answers the headers only.
//!   `thread=<link>~<id>`: a thread of another of the owner's machines; the file is read there in pieces over the link (`file.piece`) and streamed on.
//! - `/s/<token>/<name>`: a share an agent made with the MCP tool `file_share`: the token is its own credential, it expires, and Settings lists and
//!   revokes it (`shares.list`, `shares.revoke`). Only the main listener answers a share by its token alone; the web ingress answers it to a
//!   paired browser only. A share with `tailnet` also gets the hub's own tailnet address (its existing `tailscale serve` https address, or its
//!   MagicDNS name when it listens on the tailnet); the hub makes no serve mapping for it.
//! - `files` on an assistant entry (`linkable`): the files its text names that `check` allows, so every client draws them as links.
use crate::{api::{Caller, Fut, RpcHandler, Ticker}, auth::Req, hub::Hub};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, sync::{Arc, LazyLock, RwLock}};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};

/// How much of a file is read and written at a time.
const BUF: usize = 256 << 10;
/// The largest piece one `file.piece` carries between machines (base64 in JSON).
pub const FAR_PIECE: u64 = 4 << 20;
/// The longest a share lives, and its default.
pub const MAX_LIFE_S: u64 = 30 * 86400;
pub const DEFAULT_LIFE_S: u64 = 86400;

// ---- the access rule ----

/// The folders files are served from, real paths. Kept fresh by `Fresh` (every project and thread change); read by the presenter, which is synchronous.
/// By hub home (one hub a process in use; tests run several).
/// One snapshot each: every root, and the browser's (made together, from the same model, so the two always agree).
#[derive(Clone, Default)]
struct Snap {
    all: Vec<PathBuf>,
    browser: Vec<PathBuf>,
    projects: Vec<(String, PathBuf)>,
    rev: u64,
    extra: String,
}
impl Snap {
    fn same_roots(&self, other: &Self) -> bool {
        self.all == other.all && self.browser == other.browser && self.projects == other.projects
    }
}
static ROOTS: LazyLock<RwLock<std::collections::HashMap<PathBuf, Snap>>> = LazyLock::new(Default::default);
static LINKABLE_VER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// Monotonic version bumped whenever `files::share` roots change or a background `linkable`
/// refresh observes a different result. `TimelineCache` tracks this instead of blanket 30s eviction.
pub fn linkable_version() -> u64 { LINKABLE_VER.load(std::sync::atomic::Ordering::Relaxed) }
/// The roots of this process's hub (the presenter's).
pub fn roots() -> Vec<PathBuf> { roots_at(&HOME.read().unwrap().clone()) }
pub fn roots_at(home: &Path) -> Vec<PathBuf> { ROOTS.read().unwrap().get(home).map(|s| s.all.clone()).unwrap_or_default() }
/// The hub's allowed share roots, refreshing once from the model if not yet cached.
pub async fn ensure_roots(hub: &Arc<Hub>) -> Vec<PathBuf> {
    if !known(&hub.cfg.home) { refresh(hub).await }
    roots_at(&hub.cfg.home)
}
pub fn projects() -> Vec<(String, PathBuf)> { projects_at(&HOME.read().unwrap().clone()) }
pub fn projects_at(home: &Path) -> Vec<(String, PathBuf)> { ROOTS.read().unwrap().get(home).map(|s| s.projects.clone()).unwrap_or_default() }
fn known(home: &Path) -> bool { ROOTS.read().unwrap().contains_key(home) }

/// Live local projects and their canonical folders, deepest folder first.
pub fn projects_of(m: &crate::model::Model) -> Vec<(String, PathBuf)> {
    let raw: Vec<(String, String)> = m.projects.iter()
        .filter(|(id, p)| !p.removed && !id.contains('~') && !p.root.is_empty())
        .map(|(id, p)| (id.clone(), p.root.clone()))
        .collect();
    let home_real = user_home_real();
    projects_from_raw(raw, home_real.as_deref())
}

fn user_home_real() -> Option<PathBuf> {
    crate::plat::fs::canonicalize(Path::new(&crate::plat::dirs::home_or_empty())).ok()
}

fn too_wide_with_home(p: &Path, home_real: Option<&Path>) -> bool {
    p.parent().is_none() || home_real.is_some_and(|h| h == p)
}

fn projects_from_raw(raw: Vec<(String, String)>, home_real: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = vec![];
    for (id, root) in raw {
        if let Ok(c) = crate::plat::fs::canonicalize(Path::new(&root)) {
            if c.is_dir() && !too_wide_with_home(&c, home_real) { out.push((id, c)) }
        }
    }
    out.sort_by(|a, b| {
        b.1.components().count().cmp(&a.1.components().count())
            .then_with(|| b.1.as_os_str().len().cmp(&a.1.as_os_str().len()))
            .then_with(|| a.0.cmp(&b.0))
    });
    out
}

/// The deepest registered project owning `real`, with its slash-separated relative path.
pub fn owner_of(projects: &[(String, PathBuf)], real: &Path) -> Option<(String, String)> {
    let (pid, root) = projects.iter()
        .filter(|(_, r)| real.starts_with(r))
        .max_by_key(|(_, r)| (r.components().count(), r.as_os_str().len()))?;
    let rel = real.strip_prefix(root).ok()?;
    let rel_s = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    if rel_s.is_empty() { return None }
    Some((pid.clone(), rel_s))
}

fn resolve_roots(raw: Vec<String>, home_real: Option<&Path>) -> Vec<PathBuf> {
    let mut seen_raw = std::collections::HashSet::with_capacity(raw.len());
    let mut seen_real = std::collections::HashSet::new();
    let mut out: Vec<PathBuf> = vec![];
    for r in raw {
        if !seen_raw.insert(r.clone()) { continue }
        if let Ok(c) = crate::plat::fs::canonicalize(Path::new(&r)) {
            if c.is_dir() && !too_wide_with_home(&c, home_real) && seen_real.insert(c.clone()) {
                out.push(c);
            }
        }
    }
    out
}

/// Build `all`, `browser`, and `projects` snapshots off the model lock in a single pass.
fn build_snap(raw_projects: Vec<(String, String)>, raw_worktrees: Vec<String>, home: &Path, extra: &str) -> Snap {
    let home_real = user_home_real();
    let hr = home_real.as_deref();
    let mut base_raw: Vec<String> = Vec::with_capacity(raw_projects.len() + raw_worktrees.len() + 3);
    for (_, root) in &raw_projects { base_raw.push(root.clone()); }
    base_raw.extend(raw_worktrees);
    base_raw.extend([home.join("attachments"), home.join("far-files"), home.join("cache").join("viewer-render")].iter().map(|p| p.to_string_lossy().into_owned()));

    let mut all = resolve_roots(base_raw, hr);
    let far = crate::plat::fs::canonicalize(home.join("far-files")).ok();
    let mut browser = all.clone();
    browser.retain(|r| far.as_ref().map_or(true, |f| !r.starts_with(f)));

    if !extra.is_empty() {
        let extra_raw: Vec<String> = extra.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
        for c in resolve_roots(extra_raw, hr) {
            if !all.contains(&c) { all.push(c); }
        }
    }

    let local_projects: Vec<(String, String)> = raw_projects.into_iter().filter(|(id, _)| !id.contains('~')).collect();
    let projects = projects_from_raw(local_projects, hr);
    Snap { all, browser, projects, rev: 0, extra: String::new() }
}

/// The live projects' folders and the live threads' worktrees, then the hub's own allowed folders and the setting's, each its real path.
pub fn roots_of(m: &crate::model::Model, home: &Path, extra: &str) -> Vec<PathBuf> {
    let mut v: Vec<String> = m.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.clone()).collect();
    v.extend(m.active_worktrees.keys().cloned());
    v.extend([home.join("attachments"), home.join("far-files"), home.join("cache").join("viewer-render")].iter().map(|p| p.to_string_lossy().into_owned()));
    v.extend(extra.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string));
    let home_real = user_home_real();
    resolve_roots(v, home_real.as_deref())
}

/// A name that is a secret wherever it is.
pub fn secret_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    let exact = [".env", ".netrc", ".npmrc", ".pypirc", ".git-credentials", ".pgpass", "token", "auth.json", "credentials", "settings.local.json", "devices-v1.json", "shares-v1.json"];
    let starts = [".env.", "id_rsa", "id_ecdsa", "id_ed25519", "id_dsa", "credentials.", "secrets", "secret.", "vault"];
    let ends = [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks", ".kdbx", ".ovpn", ".gpg", ".asc", ".secret", ".secrets", ".token"];
    exact.contains(&l.as_str()) || starts.iter().any(|s| l.starts_with(s)) || ends.iter().any(|s| l.ends_with(s))
}
/// A folder on the way that is never opened: hidden ones but the two a project shows, and Backplane's homes.
fn closed_dir(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    (l.starts_with('.') && l != ".backplane" && l != ".github") || l == "secrets" || l == "vault" || l.starts_with(".backplane-") || l == "node_modules"
}

fn strip_file_scheme(s: &str) -> Option<&str> {
    s.get(..7).filter(|p| p.eq_ignore_ascii_case("file://")).map(|_| &s[7..])
}

/// The request's path made into a path on this machine: `file://` (with `#fragment` stripped and `%XX` decoded) dropped, `~/` expanded; None for anything relative, climbing or with a NUL.
pub fn local_path(p: &str) -> Option<PathBuf> {
    let p = p.trim();
    let decoded;
    let p = if let Some(rest) = strip_file_scheme(p) {
        let rest = rest.split('#').next().unwrap_or(rest);
        let rest = rest.split('?').next().unwrap_or(rest);
        decoded = crate::present::filelink::url_path(rest);
        decoded.as_str()
    } else { p };
    let p = if p.len() >= 4 && p.starts_with('/') && p.as_bytes()[1].is_ascii_alphabetic() && p.as_bytes()[2] == b':' && matches!(p.as_bytes()[3], b'/' | b'\\') {
        &p[1..]
    } else { p };
    if p.contains('\0') || !crate::files::mimg::no_climb(p) { return None }
    let full = match p.strip_prefix("~/") { Some(r) => PathBuf::from(crate::plat::dirs::home_or_empty()).join(r), None => PathBuf::from(p) };
    if full.is_absolute() { Some(full) } else { None }
}

/// Validates `/s/<48-hex-token>/<name>` (stripping optional `?query` and `#fragment`) and returns `(clean_route, token)`.
pub fn share_route_parts(raw: &str) -> Option<(String, String)> {
    let s = raw.trim();
    let s = s.split('#').next().unwrap_or(s);
    let s = s.split('?').next().unwrap_or(s);
    let rest = s.strip_prefix("/s/")?;
    let (token, name) = rest.split_once('/')?;
    if token.len() != 48 || !token.bytes().all(|b| b.is_ascii_hexdigit()) { return None }
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) { return None }
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() || !b[i + 1].is_ascii_hexdigit() || !b[i + 2].is_ascii_hexdigit() { return None }
            i += 3;
        } else if b[i].is_ascii_alphanumeric() || b"-._~".contains(&b[i]) {
            i += 1;
        } else {
            return None;
        }
    }
    let decoded = crate::files::fm::from_uri(name);
    if decoded.is_empty() || decoded == "." || decoded == ".." || decoded.contains(['/', '\\', '\0']) { return None }
    Some((format!("/s/{token}/{name}"), token.to_string()))
}

/// The rule: the real file and its size, or why not (the words a client shows). `home` is this hub's home.
pub fn check(roots: &[PathBuf], home: &Path, p: &str) -> Result<(PathBuf, std::fs::Metadata), &'static str> {
    let full = local_path(p).ok_or("not a path on this machine")?;
    let real = crate::plat::fs::canonicalize(&full).map_err(|_| "no such file")?;
    let md = std::fs::metadata(&real).map_err(|_| "no such file")?;
    if !md.is_file() { return Err("not a file") }
    rule(Who::Native, roots, home, &real)?;
    Ok((real, md))
}
/// A file opened once and checked as opened: the rule is applied to the path the HANDLE has (the OS's own word for the object opened, whatever a
/// link on the way did between the look and the open), its metadata are the handle's, and it is that handle that is read and streamed.
pub struct Opened { pub file: std::fs::File, pub real: PathBuf, pub md: std::fs::Metadata }
pub fn open_checked(who: Who, roots: &[PathBuf], home: &Path, p: &str) -> Result<Opened, &'static str> {
    let full = local_path(p).ok_or("not a path on this machine")?;
    let real = crate::plat::fs::canonicalize(&full).map_err(|_| "no such file")?;
    rule(who, roots, home, &real)?; // refused before anything is opened
    open_real(who, roots, home, &real)
}
/// `real` already canonical: opened without following a last link and without blocking on a FIFO, then checked by its handle.
pub fn open_real(who: Who, roots: &[PathBuf], home: &Path, real: &Path) -> Result<Opened, &'static str> {
    let opened = open_handle(real)?;
    rule(who, roots, home, &opened.real)?;
    Ok(opened)
}
fn open_handle(real: &Path) -> Result<Opened, &'static str> {
    use crate::plat::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(crate::plat::fs::O_NOFOLLOW | crate::plat::fs::O_NONBLOCK).open(real).map_err(|_| "no such file")?;
    let md = file.metadata().map_err(|_| "no such file")?;
    if !md.is_file() { return Err("not a file") }
    let real = crate::plat::fs::path_of(&file).map_err(|_| "no such file")?;
    Ok(Opened { file, real, md })
}
/// The rule on a real path (every link already resolved).
/// Inside the hub's home only its `attachments` (and, for a native client or a share, its `far-files`) pass, whatever root holds the home (a
/// project that contains a custom home): decided on the real path itself, not by which roots are listed.
fn rule(who: Who, roots: &[PathBuf], home: &Path, real: &Path) -> Result<(), &'static str> {
    let real = real.to_path_buf();
    let home = crate::plat::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    // A broad project root must not expose the shared bots directory.
    if real.starts_with(crate::bots::relocate::root(&home)) { return Err("that file is not shared") }
    let own: Vec<PathBuf> = if who == Who::Browser {
        vec![home.join("attachments"), home.join("cache").join("viewer-render")]
    } else {
        vec![home.join("attachments"), home.join("far-files"), home.join("cache").join("viewer-render")]
    };
    if real.starts_with(&home) && !own.iter().any(|o| real.starts_with(o)) { return Err("that file is not shared") }
    // the deepest root that holds it decides what is "on the way"
    let Some(root) = roots.iter().filter(|r| real.starts_with(r)).max_by_key(|r| r.components().count()) else { return Err("that file is not in a project") };
    let rel = real.strip_prefix(root).map_err(|_| "that file is not in a project")?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let Some((name, dirs)) = parts.split_last() else { return Err("not a file") };
    if dirs.iter().any(|d| closed_dir(d)) || secret_name(name) { return Err("that file is not shared") }
    // a dotfile at any depth (`.git`, `.ssh` contents are already refused as a folder on the way)
    if name.starts_with('.') && !matches!(name.as_str(), ".backplane.json" | ".gitignore") { return Err("that file is not shared") }
    // The bots' folder may be reached through a link, and `real` has none. Asked last: only a file that would pass costs this look.
    if crate::plat::fs::canonicalize(&crate::bots::relocate::root(&home)).is_ok_and(|b| real.starts_with(b)) { return Err("that file is not shared") }
    Ok(())
}

const LINKABLE_LOOK: std::time::Duration = std::time::Duration::from_secs(10);
static LINKABLE_SEEN: LazyLock<std::sync::Mutex<std::collections::HashMap<u64, (std::time::Instant, Vec<Value>)>>> = LazyLock::new(Default::default);
static LINKABLE_INFLIGHT: LazyLock<std::sync::Mutex<std::collections::HashSet<u64>>> = LazyLock::new(Default::default);

std::thread_local! {
    static NONBLOCKING_LINKABLE: std::cell::RefCell<Option<Option<Arc<dyn Fn() + Send + Sync>>>> = const { std::cell::RefCell::new(None) };
    static LINKABLE_COLD_MISS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While held on the presenter thread, `linkable(text)` never runs synchronous disk canonicalize/stat
/// syscalls on a cold cache miss; it kicks off a single-flight background computation and returns `[]`.
pub struct NonblockingLinkableGuard {
    prev: Option<Option<Arc<dyn Fn() + Send + Sync>>>,
}
impl NonblockingLinkableGuard {
    pub fn enter_with(on_changed: Arc<dyn Fn() + Send + Sync>) -> Self {
        let prev = NONBLOCKING_LINKABLE.with(|c| c.borrow_mut().replace(Some(on_changed)));
        Self { prev }
    }
}
impl Drop for NonblockingLinkableGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        NONBLOCKING_LINKABLE.with(|c| { *c.borrow_mut() = prev; });
    }
}

/// Returns whether any `linkable()` call on this thread hit a cold non-blocking miss since the last
/// `take_cold_miss()` call, resetting the flag to `false`.
pub fn take_cold_miss() -> bool {
    LINKABLE_COLD_MISS.with(|c| c.replace(false))
}

#[inline]
fn linkable_key(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Pre-warm uncached `linkable` entries off `state.read` (e.g. in `window_for`'s `spawn_blocking`
/// or before `policies.with_state` in `present/screen.rs`) so `present.timeline` never blocks
/// `state.read` on synchronous `fs::canonicalize` / `fs::metadata` syscalls.
pub fn warm_linkable_texts<'a>(texts: impl IntoIterator<Item = &'a str>) {
    let mut missing: Vec<(u64, &str)> = Vec::new();
    {
        let g = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
        for t in texts {
            if !t.contains('/') { continue }
            let key = linkable_key(t);
            if !g.contains_key(&key) && !missing.iter().any(|(k, _)| *k == key) {
                missing.push((key, t));
            }
        }
    }
    if missing.is_empty() { return }
    let computed: Vec<(u64, Vec<Value>)> = missing.into_iter().map(|(k, t)| (k, linkable_now(t))).collect();
    let now = std::time::Instant::now();
    let mut g = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() + computed.len() > 2048 {
        g.retain(|_, (at, _)| at.elapsed() < LINKABLE_LOOK * 3);
    }
    for (k, v) in computed {
        g.insert(k, (now, v));
    }
}

/// Pre-warm `linkable` for any uncached assistant/incoming message rows in a timeline page off `state.read`.
pub fn warm_linkable_page_rows(rows: &[Value]) {
    warm_linkable_texts(rows.iter().filter_map(linkable_row_text));
}

#[inline]
fn linkable_row_text(r: &Value) -> Option<&str> {
    if r.get("kind").and_then(Value::as_str) != Some("msg") { return None }
    let text = r.get("text").and_then(Value::as_str)?;
    if !text.contains('/') { return None }
    // Assistant messages and incoming cards (which may have role "user" or "assistant") run `linkable`.
    let role = r.get("role").and_then(Value::as_str).unwrap_or("");
    if role != "user" || text.starts_with('[') {
        Some(text)
    } else {
        None
    }
}

/// Non-blocking batch pre-warmer for uncached message rows in a timeline page: does zero disk I/O
/// on the caller thread, batches all cold-miss rows into a single background task (single-flight per
/// text key via `LINKABLE_INFLIGHT`), bumps `LINKABLE_VER` and invokes `on_changed` when any newly
/// resolved message contains linkable files.
pub fn warm_linkable_page_rows_async(rows: &[Value], on_changed: impl FnOnce() + Send + 'static) {
    let mut missing: Vec<(u64, String)> = Vec::new();
    {
        let seen = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let mut inflight = LINKABLE_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        for text in rows.iter().filter_map(linkable_row_text) {
            let key = linkable_key(text);
            if !seen.contains_key(&key) && inflight.insert(key) {
                missing.push((key, text.to_string()));
            }
        }
    }
    if missing.is_empty() { return }
    let work = move || {
        let computed: Vec<(u64, Vec<Value>)> = missing.iter().map(|(k, t)| (*k, linkable_now(t))).collect();
        let now = std::time::Instant::now();
        let mut any_non_empty = false;
        {
            let mut g = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
            if g.len() + computed.len() > 2048 {
                g.retain(|_, (at, _)| at.elapsed() < LINKABLE_LOOK * 3);
            }
            for (k, v) in computed {
                if !v.is_empty() { any_non_empty = true; }
                g.insert(k, (now, v));
            }
        }
        {
            let mut inflight = LINKABLE_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner());
            for (k, _) in &missing {
                inflight.remove(k);
            }
        }
        if any_non_empty {
            LINKABLE_VER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            on_changed();
        }
    };
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn_blocking(work);
    } else {
        std::thread::spawn(work);
    }
}

/// What a client draws for a file an assistant message names: `{path, name, size, open}`; `open` is "view" when Backplane's viewers draw it
/// (a board, schematic, 3D model, image, PDF or text note) and "download" otherwise. In the message's spelling.
pub fn linkable(text: &str) -> Vec<Value> {
    // the presenter draws often: what a text names is looked at again at most every LINKABLE_LOOK (stale-while-revalidate)
    use std::time::Instant;
    if !text.contains('/') { return vec![] }
    let key = linkable_key(text);
    if let Some((at, v)) = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned() {
        if at.elapsed() < LINKABLE_LOOK { return v }
        if LINKABLE_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
            let owned = text.to_string();
            let prev = v.clone();
            let refresh = move || {
                let fresh = linkable_now(&owned);
                let changed = fresh != prev;
                {
                    let mut g = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
                    if g.len() > 2048 { g.retain(|_, (at, _)| at.elapsed() < LINKABLE_LOOK * 3); }
                    g.insert(key, (Instant::now(), fresh));
                }
                if changed {
                    LINKABLE_VER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                LINKABLE_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
            };
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn_blocking(refresh);
            } else {
                std::thread::spawn(refresh);
            }
        }
        return v;
    }
    let nb_cb = NONBLOCKING_LINKABLE.with(|c| c.borrow().clone());
    if let Some(cb) = nb_cb {
        LINKABLE_COLD_MISS.with(|c| c.set(true));
        if LINKABLE_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
            let owned = text.to_string();
            let warm = move || {
                let fresh = linkable_now(&owned);
                let non_empty = !fresh.is_empty();
                {
                    let mut g = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
                    if g.len() > 2048 { g.retain(|_, (at, _)| at.elapsed() < LINKABLE_LOOK * 3); }
                    g.insert(key, (Instant::now(), fresh));
                }
                LINKABLE_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                if non_empty {
                    LINKABLE_VER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(on_changed) = cb { on_changed(); }
                }
            };
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn_blocking(warm);
            } else {
                std::thread::spawn(warm);
            }
        }
        return vec![];
    }
    let v = linkable_now(text);
    let mut g = LINKABLE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() > 2048 { g.retain(|_, (at, _)| at.elapsed() < LINKABLE_LOOK * 3) }
    g.insert(key, (Instant::now(), v.clone()));
    v
}
pub fn linkable_with_projects(roots: &[PathBuf], projects: &[(String, PathBuf)], home: &Path, text: &str) -> Vec<Value> {
    if roots.is_empty() { return vec![] }
    let mut out = vec![];
    for p in candidates(text) {
        if out.len() >= 32 { break }
        if let Ok((real, md)) = check(roots, home, &p) {
            let name = p.rsplit(['/', '\\']).next().unwrap_or(&p).to_string();
            let open = if crate::files::fm::preview(&name).is_empty() { "download" } else { "view" };
            let mut item = json!({"path": p, "name": name, "size": md.len(), "open": open});
            if let Some((pid, rel)) = owner_of(projects, &real) {
                item["project"] = json!(pid);
                item["relPath"] = json!(rel);
                item["absPath"] = json!(real.to_string_lossy().into_owned());
            }
            out.push(item);
        }
    }
    out
}
fn linkable_now(text: &str) -> Vec<Value> {
    let roots = roots();
    let projects = projects();
    let home = HOME.read().unwrap().clone();
    linkable_with_projects(&roots, &projects, &home, text)
}
static HOME: LazyLock<RwLock<PathBuf>> = LazyLock::new(Default::default);

fn push_candidate(raw: &str, out: &mut Vec<String>) {
    if out.len() >= 64 { return }
    let w = raw.trim();
    let decoded;
    let w = if let Some(rest) = strip_file_scheme(w) {
        let rest = rest.split('#').next().unwrap_or(rest);
        decoded = crate::present::filelink::url_path(rest);
        decoded.as_str()
    } else {
        // Removing punctuation and line numbers can only shorten the end.
        // file:// is decoded above because it can introduce an absolute path.
        if !crate::plat::fs::is_abs(w) && !w.starts_with("~/") { return }
        w
    };
    let w = w.trim_end_matches(['.', ':', '!', '?']);
    let w = w.split_once(":L").map_or(w, |(a, b)| if b.chars().next().map_or(false, |c| c.is_ascii_digit()) { a } else { w });
    let (w, _) = crate::data::link::split_line(w);
    if w.len() < 2 || w.len() > 1024 || !(crate::plat::fs::is_abs(w) || w.starts_with("~/")) || w.ends_with('/') { return }
    if !out.iter().any(|x| x == w) { out.push(w.to_string()) }
}

/// Every absolute or `~/` path in a text (markdown links, code spans and blocks included: an agent writes paths in backticks), each once, at most
/// 1024 chars, with what a sentence puts after it (`.`, `:`, `,`, `)`) dropped.
pub fn candidates(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut skip: Vec<(usize, usize)> = vec![];
    // Pass 1: standard markdown links `[label](dest)` (including balanced `()` and `<...>` inside dest, e.g. `%20` or `(Final)`).
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && out.len() < 64 {
        if b[i] == b'\\' { i = (i + 2).min(b.len()); continue }
        if b[i] == b'[' {
            let mut d = 0usize; let mut j = i; let mut close = None;
            while j < b.len() {
                if b[j] == b'\\' { j = (j + 2).min(b.len()); continue }
                if b[j] == b'[' { d += 1 }
                else if b[j] == b']' { d -= 1; if d == 0 { close = Some(j); break } }
                j += 1;
            }
            if let Some(c) = close.filter(|&c| c + 1 < b.len() && b[c + 1] == b'(') {
                let mut pd = 0usize; let mut k = c + 1; let mut end = None;
                while k < b.len() {
                    if b[k] == b'\\' { k = (k + 2).min(b.len()); continue }
                    if b[k] == b'(' { pd += 1 }
                    else if b[k] == b')' { pd -= 1; if pd == 0 { end = Some(k); break } }
                    k += 1;
                }
                if let Some(e) = end {
                    let inner = text[c + 2..e].trim();
                    let dest = if let Some(after) = inner.strip_prefix('<') {
                        after.split_once('>').map(|(u, _)| u).unwrap_or(after)
                    } else {
                        inner.split_whitespace().next().unwrap_or("")
                    };
                    push_candidate(dest, &mut out);
                    skip.push((c + 1, e + 1));
                    i = e + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    // Pass 2: bare, backticked, and parenthesized paths in running text outside matched markdown `(dest)` spans.
    let sep = |c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '`' | '"' | '\'' | ',' | ';' | '|' | '*');
    let mut pos = 0;
    for (s, e) in skip.into_iter().chain(std::iter::once((text.len(), text.len()))) {
        for w in text[pos..s].split(sep) {
            if out.len() >= 64 { break }
            push_candidate(w, &mut out);
        }
        pos = e;
    }
    out
}

/// Whether a committed event can change the set of allowed file-share roots.
pub(crate) fn event_affects_roots(e: &Value) -> bool {
    match e["$"].as_str() {
        Some(k) if k.starts_with("Project") => true,
        Some("WorktreeSet" | "ThreadDeleted") => true,
        Some("ThreadCreated") => e["worktree"].as_str().is_some_and(|w| !w.is_empty()),
        Some("SettingSet") => e["key"].as_str() == Some("files.share.roots"),
        _ => false,
    }
}

/// Coalesce concurrent `refresh_soon` requests per hub home: `0` idle, `1` running, `2` rerun needed.
static REFRESH_STATE: LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, u8>>> = LazyLock::new(Default::default);

/// Keeps `ROOTS` fresh: at start, and after any batch that adds, moves or removes a project, a thread's worktree, or `files.share.roots`.
struct Fresh;
impl crate::api::Observer for Fresh {
    fn committed(&self, hub: &Arc<Hub>, events: &[Value], _first: u32) {
        if events.iter().any(event_affects_roots) { refresh_soon(hub) }
    }
}
fn refresh_soon(hub: &Arc<Hub>) {
    let home = hub.cfg.home.clone();
    {
        let mut st = REFRESH_STATE.lock().unwrap();
        let state = st.entry(home.clone()).or_insert(0);
        if *state != 0 {
            *state = 2;
            return;
        }
        *state = 1;
    }
    let h = hub.clone();
    tokio::spawn(async move {
        loop {
            refresh(&h).await;
            let mut st = REFRESH_STATE.lock().unwrap();
            match st.get_mut(&home) {
                Some(s) if *s == 2 => { *s = 1; }
                _ => { st.remove(&home); break; }
            }
        }
    });
}
pub async fn refresh(hub: &Arc<Hub>) {
    let extra = hub.setting("files.share.roots").await.unwrap_or_default();
    // Read cached `(rev, extra)` from `ROOTS` BEFORE acquiring `model.read` so we never nest
    // `ROOTS` under `model.read`, and only snapshot `projects` + refcounted `active_worktrees`.
    let cached_rev_extra = ROOTS.read().unwrap().get(&hub.cfg.home).map(|s| (s.rev, s.extra.clone()));
    let (rev, raw_projects, raw_worktrees) = {
        let m = hub.model().await;
        let rev = m.share_roots_rev;
        if cached_rev_extra.as_ref().is_some_and(|(r, ex)| *r == rev && *ex == extra) {
            return;
        }
        let projs: Vec<(String, String)> = m.projects.iter()
            .filter(|(_, p)| !p.removed && !p.root.is_empty())
            .map(|(id, p)| (id.clone(), p.root.clone()))
            .collect();
        let wts: Vec<String> = m.active_worktrees.keys().cloned().collect();
        (rev, projs, wts)
    };
    let home = hub.cfg.home.clone();
    let extra_for_snap = extra.clone();
    let mut snap = tokio::task::spawn_blocking(move || build_snap(raw_projects, raw_worktrees, &home, &extra_for_snap))
        .await
        .unwrap_or_default();
    snap.rev = rev;
    snap.extra = extra;
    let mut g = ROOTS.write().unwrap();
    let changed = g.get(&hub.cfg.home).is_none_or(|old| !old.same_roots(&snap));
    g.insert(hub.cfg.home.clone(), snap);
    drop(g);
    if changed {
        LINKABLE_VER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

// ---- streaming ----

/// Who a file is answered to: the headers and the folders depend on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Who {
    /// a native client (the desktop, a phone) with the hub token or a paired device's
    Native,
    /// a paired browser on the web ingress: the app's own origin, so a file is never inline unless it is a picture, a PDF or plain text,
    /// never stored, and only under projects, worktrees and the hub's attachments
    Browser,
    /// a share's token on the main listener: no other credential, never stored
    Share,
}
/// The folders `Who` reaches: a browser not the far copies or the setting's extra roots.
fn roots_for(who: Who, home: &Path) -> Vec<PathBuf> {
    let g = ROOTS.read().unwrap(); let s = g.get(home).cloned().unwrap_or_default();
    if who == Who::Browser { s.browser } else { s.all }
}

/// Content-Type by name: what a browser or phone opens it with. Anything unknown is bytes.
pub fn ctype(name: &str) -> &'static str {
    let l = name.to_ascii_lowercase(); let e = l.rsplit('.').next().unwrap_or("");
    match e {
        "svg" => "image/svg+xml", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", "bmp" => "image/bmp",
        "mp4" => "video/mp4", "mov" => "video/quicktime", "m4v" => "video/x-m4v", "webm" => "video/webm", "3gp" => "video/3gpp", "mkv" => "video/x-matroska",
        "avif" => "image/avif", "ico" => "image/x-icon", "tif" | "tiff" => "image/tiff", "ogv" => "video/ogg",
        "mp3" => "audio/mpeg", "wav" => "audio/wav", "ogg" | "oga" => "audio/ogg", "opus" => "audio/ogg; codecs=opus", "flac" => "audio/flac", "m4a" => "audio/mp4", "aac" => "audio/aac", "weba" => "audio/webm",
        "pdf" => "application/pdf", "zip" => "application/zip", "csv" => "text/csv; charset=utf-8", "json" => "application/json",
        "txt" | "md" | "log" | "yaml" | "yml" | "gbr" | "drl" | "xln" | "gbrjob" => "text/plain; charset=utf-8",
        "step" | "stp" => "model/step", "glb" => "model/gltf-binary", "gltf" => "model/gltf+json", "stl" => "model/stl",
        "sc" | "solidcraft" => "application/zip", "iges" | "igs" => "model/iges", "3mf" => "model/3mf", "obj" => "model/obj",
        _ => "application/octet-stream",
    }
}
fn disposition(name: &str, inline: bool) -> String {
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ';') || c == ' ' { c } else { '_' }).collect();
    let pct: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("Content-Disposition: {}; filename=\"{ascii}\"; filename*=UTF-8''{pct}\r\n", if inline { "inline" } else { "attachment" })
}
pub fn etag(md: &std::fs::Metadata) -> String {
    let ns = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    format!("\"{:x}-{:x}\"", md.len(), ns)
}
/// What one request asks for: (status, first, last) or 416; a range a stale `If-Range` names is the whole file.
pub fn plan(range: &str, if_range: &str, tag: &str, size: u64) -> Result<(&'static str, u64, u64), ()> {
    let range = if !if_range.is_empty() && if_range.trim() != tag { "" } else { range };
    match super::serve::range(range, size)? {
        Some((a, b)) => Ok(("206 Partial Content", a, b)),
        None => Ok(("200 OK", 0, size.saturating_sub(1))),
    }
}
/// The headers of every file answer. Never cached by anything but the asking client (a browser's and a share's not at all, so a revoked browser
/// or an ended share is asked again and refused); sandboxed (no script runs with the origin's cookie even if a browser renders it); no Referer.
pub fn head_bytes(who: Who, status: &str, ctype: &str, len: u64, extra: &str) -> Vec<u8> {
    let cache = if who == Who::Native { "private, no-cache" } else { "private, no-store" };
    format!("HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\nCache-Control: {cache}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox\r\nCross-Origin-Resource-Policy: same-origin\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n{extra}\r\n").into_bytes()
}
/// The types a file may be shown inline as (`inline=1`): pictures, videos, PDF and plain text only; never HTML, SVG or anything a browser runs.
pub fn inline_ok(ctype: &str) -> bool { matches!(ctype, "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" | "video/mp4" | "video/quicktime" | "video/x-m4v" | "video/webm" | "video/3gpp" | "video/x-matroska" | "video/ogg" | "image/avif"
    | "audio/mpeg" | "audio/wav" | "audio/ogg" | "audio/ogg; codecs=opus" | "audio/flac" | "audio/mp4" | "audio/aac" | "audio/webm" | "application/pdf" | "text/plain; charset=utf-8") }
pub fn refusal(status: &str, why: &str) -> Vec<u8> { refusal_with(status, why, "") }
/// A 416 says the file's size (`Content-Range: bytes */<size>`, RFC 9110): a client that has every byte knows it is done.
pub fn unsatisfiable(size: u64) -> Vec<u8> { refusal_with("416 Range Not Satisfiable", "range not satisfiable", &format!("Content-Range: bytes */{size}\r\n")) }
pub fn refusal_with(status: &str, why: &str, extra: &str) -> Vec<u8> {
    let mut v = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: private, no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; sandbox\r\nCross-Origin-Resource-Policy: same-origin\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n{extra}\r\n", why.len()).into_bytes();
    v.extend_from_slice(why.as_bytes()); v
}
/// The status a refusal of `check` answers with.
fn status_of(why: &str) -> &'static str { if why == "no such file" || why == "not a file" { "404 Not Found" } else { "403 Forbidden" } }

const GZIP_FILE_MAX: u64 = 256 << 20;
const GZIP_CACHE_MAX_FILES: usize = 512;
const GZIP_CACHE_MAX_BYTES: u64 = 512 << 20;

fn gz_cache_dir() -> PathBuf {
    PathBuf::from(crate::plat::dirs::models_cache()).join("http-gz")
}

fn gz_cache_key(real: &Path, md: &std::fs::Metadata) -> String {
    use crate::plat::fs::MetadataExt;
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"http-gz-v1\0");
    h.update(real.to_string_lossy().as_bytes());
    h.update(b"\0");
    h.update(md.len().to_le_bytes());
    let ns = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0u128, |d| d.as_nanos());
    h.update(ns.to_le_bytes());
    h.update(md.dev().to_le_bytes());
    h.update(md.ino().to_le_bytes());
    h.update(md.ctime().to_le_bytes());
    h.update(md.ctime_nsec().to_le_bytes());
    hex::encode(&h.finalize()[..16])
}

fn prune_gz_cache(dir: &Path, keep: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    let mut total = 0u64;
    for e in rd.flatten() {
        let p = e.path();
        if p == keep { continue }
        let Ok(md) = e.metadata() else { continue };
        if !md.is_file() { continue }
        let mtime = md.modified().unwrap_or(std::time::UNIX_EPOCH);
        let len = md.len();
        total = total.saturating_add(len);
        entries.push((mtime, len, p));
    }
    if entries.len() < GZIP_CACHE_MAX_FILES && total < GZIP_CACHE_MAX_BYTES {
        return;
    }
    entries.sort_by_key(|(t, _, _)| *t);
    let mut count = entries.len();
    for (_, len, p) in entries {
        if count < (GZIP_CACHE_MAX_FILES * 3 / 4) && total < (GZIP_CACHE_MAX_BYTES * 3 / 4) {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            count = count.saturating_sub(1);
            total = total.saturating_sub(len);
        }
    }
}

enum GzCached {
    Hit { path: PathBuf, len: u64 },
    Incompressible,
}

fn get_or_build_gz(real: &Path, md: &std::fs::Metadata, file: &mut std::fs::File) -> Option<GzCached> {
    use std::io::{Read, Seek, Write};
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let raw_size = md.len();
    let dir = gz_cache_dir();
    let key = gz_cache_key(real, md);
    let gz_path = dir.join(format!("{key}.gz"));
    let nogz_path = dir.join(format!("{key}.nogz"));
    if let Ok(gmd) = std::fs::metadata(&gz_path) {
        if gmd.is_file() && gmd.len() > 0 && gmd.len().saturating_add(super::serve::GZIP_SAVINGS_OVERHEAD as u64) < raw_size {
            return Some(GzCached::Hit { path: gz_path, len: gmd.len() });
        }
    }
    if nogz_path.is_file() {
        return Some(GzCached::Incompressible);
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let part = dir.join(format!("{key}.{}.{}.part", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let Ok(out_file) = std::fs::File::create(&part) else { return None };
    let level = if raw_size > (8 << 20) {
        flate2::Compression::fast()
    } else {
        flate2::Compression::new(4)
    };
    let mut enc = flate2::write::GzEncoder::new(std::io::BufWriter::with_capacity(BUF, out_file), level);
    if file.seek(std::io::SeekFrom::Start(0)).is_err() {
        let _ = std::fs::remove_file(&part);
        return None;
    }
    let mut buf = vec![0u8; BUF];
    let mut read_total = 0u64;
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                read_total += n as u64;
                if enc.write_all(&buf[..n]).is_err() {
                    let _ = std::fs::remove_file(&part);
                    return None;
                }
            }
            Err(_) => {
                let _ = std::fs::remove_file(&part);
                return None;
            }
        }
    }
    let Ok(mut bw) = enc.finish() else {
        let _ = std::fs::remove_file(&part);
        return None;
    };
    if bw.flush().is_err() {
        let _ = std::fs::remove_file(&part);
        return None;
    }
    drop(bw);
    let gz_len = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if read_total == raw_size && gz_len > 0 && gz_len.saturating_add(super::serve::GZIP_SAVINGS_OVERHEAD as u64) < raw_size {
        if crate::plat::fs::rename(&part, &gz_path).is_ok() {
            prune_gz_cache(&dir, &gz_path);
            return Some(GzCached::Hit { path: gz_path, len: gz_len });
        }
        let _ = std::fs::remove_file(&part);
        if let Ok(gmd) = std::fs::metadata(&gz_path) {
            if gmd.is_file() && gmd.len() > 0 {
                return Some(GzCached::Hit { path: gz_path, len: gmd.len() });
            }
        }
        return None;
    }
    let _ = std::fs::remove_file(&part);
    if read_total == raw_size {
        let _ = std::fs::write(&nogz_path, b"");
        return Some(GzCached::Incompressible);
    }
    None
}

/// Writes the opened file (or the range asked) to `w`: the handle `open_checked` allowed, never the path again.
pub async fn stream<W: AsyncWrite + Unpin>(w: &mut W, who: Who, req: &Req, o: Opened, name: &str) -> std::io::Result<()> {
    let Opened { file, real, md } = o;
    let tag = etag(&md);
    let gz_tag = super::serve::gz_etag(&tag);
    let size = md.len();
    let ct = ctype(name);
    let compressible = super::serve::is_compressible(ct);
    let inline = req.param("inline") == "1" && inline_ok(ct);

    // A validator belongs to the representation we actually serve. Compression
    // can fall back to identity even when the client accepts gzip.
    let inm = req.header("if-none-match");
    let Ok((status, a, b)) = plan(req.header("range"), req.header("if-range"), &tag, size) else {
        return w.write_all(&unsatisfiable(size)).await;
    };
    let len = if size == 0 { 0 } else { b - a + 1 };

    let mut file = file;
    if status == "200 OK"
        && compressible
        && size >= super::serve::GZIP_MIN_BYTES as u64
        && size <= GZIP_FILE_MAX
        && super::serve::accepts_gzip(req.header("accept-encoding"))
    {
        let real_clone = real.clone();
        let md_clone = md.clone();
        let Ok((returned_file, cached)) = tokio::task::spawn_blocking(move || {
            let mut f = file;
            let res = get_or_build_gz(&real_clone, &md_clone, &mut f);
            (f, res)
        })
        .await
        else {
            return Err(std::io::Error::new(std::io::ErrorKind::Other, "gzip cache task failed"));
        };
        file = returned_file;
        if let Some(GzCached::Hit { path: gz_path, len: gz_len }) = cached {
            if let Ok(mut gz_file) = tokio::fs::File::open(&gz_path).await {
                if etag_matches(inm, &gz_tag) {
                    w.write_all(&not_modified_bytes_vary(who, &gz_tag, true)).await?;
                    return w.flush().await;
                }
                let mut extra = format!(
                    "ETag: {gz_tag}\r\nContent-Encoding: gzip\r\nVary: Accept-Encoding\r\nX-Uncompressed-Length: {size}\r\n"
                );
                extra.push_str(&disposition(name, inline));
                w.write_all(&head_bytes(who, "200 OK", ct, gz_len, &extra)).await?;
                if req.method == "HEAD" || gz_len == 0 {
                    return w.flush().await;
                }
                let mut left = gz_len;
                let mut buf = vec![0u8; BUF];
                while left > 0 {
                    let n = gz_file.read(&mut buf[..(left.min(BUF as u64) as usize)]).await?;
                    if n == 0 { break }
                    w.write_all(&buf[..n]).await?;
                    left -= n as u64;
                }
                return w.flush().await;
            }
        }
    }

    if status == "200 OK" && etag_matches(inm, &tag) {
        w.write_all(&not_modified_bytes_vary(who, &tag, compressible)).await?;
        return w.flush().await;
    }
    let mut extra = format!("ETag: {tag}\r\n");
    if status.starts_with("206") { extra.push_str(&format!("Content-Range: bytes {a}-{b}/{size}\r\n")) }
    else if compressible && size >= super::serve::GZIP_MIN_BYTES as u64 { extra.push_str("Vary: Accept-Encoding\r\n") }
    extra.push_str(&disposition(name, inline));
    let mut f = tokio::fs::File::from_std(file);
    w.write_all(&head_bytes(who, status, ct, len, &extra)).await?;
    if req.method == "HEAD" || len == 0 { return w.flush().await }
    f.seek(std::io::SeekFrom::Start(a)).await?;
    let mut left = len; let mut buf = vec![0u8; BUF];
    while left > 0 {
        let n = f.read(&mut buf[..(left.min(BUF as u64) as usize)]).await?;
        if n == 0 { break } // the file shrank: the client sees a short body and asks again from where it got
        w.write_all(&buf[..n]).await?; left -= n as u64;
    }
    w.flush().await
}

/// `/file`: the credential was checked by the caller. A thread elsewhere is read there.
/// `thread` (a thread of this machine) or `project` narrows it: the file must be inside that thread's or project's folder.
pub async fn serve_file<W: AsyncWrite + Unpin>(hub: &Arc<Hub>, w: &mut W, who: Who, req: &Req) -> std::io::Result<()> {
    if req.method != "GET" && req.method != "HEAD" { return w.write_all(&refusal("405 Method Not Allowed", "GET only")).await }
    let mut path = crate::files::fm::from_uri(&req.param("path"));
    let thread = crate::files::fm::from_uri(&req.param("thread"));
    let project = crate::files::fm::from_uri(&req.param("project"));
    if thread.contains('~') { return far_file(hub, w, who, req, &thread, &path).await }
    let within = if !thread.is_empty() {
        match crate::files::root_of(hub, &thread).await { Some(r) => Some(r), None => return w.write_all(&refusal("404 Not Found", "no such thread")).await }
    } else if !project.is_empty() {
        if project.contains('~') { return w.write_all(&refusal("404 Not Found", "no such project")).await }
        let proj_root = {
            let m = hub.model().await;
            m.projects.get(&project).filter(|p| !p.removed && !p.root.is_empty()).map(|p| PathBuf::from(&p.root))
        };
        let Some(r) = proj_root else { return w.write_all(&refusal("404 Not Found", "no such project")).await };
        if !path.is_empty() && !crate::plat::fs::is_abs(&path) && !path.starts_with("~/") && strip_file_scheme(&path).is_none() {
            if !crate::files::fm::files_safe(&path) { return w.write_all(&refusal("403 Forbidden", "that file is not in this project")).await }
            path = r.join(&path).to_string_lossy().into_owned();
        }
        Some(r)
    } else {
        None
    };
    if !known(&hub.cfg.home) { refresh(hub).await }
    let (home, roots) = (hub.cfg.home.clone(), roots_for(who, &hub.cfg.home));
    let p2 = path.clone();
    match tokio::task::spawn_blocking(move || open_checked(who, &roots, &home, &p2).and_then(|o| match within {
        Some(r) if !crate::plat::fs::canonicalize(&r).map_or(false, |r| o.real.starts_with(r)) => Err("that file is not in this thread's project"),
        _ => Ok(o) })).await {
        Ok(Ok(o)) => { let name = name_of(&path); stream(w, who, req, o, &name).await }
        Ok(Err(why)) => w.write_all(&refusal(status_of(why), why)).await,
        Err(_) => w.write_all(&refusal("500 Internal Server Error", "cannot read file")).await,
    }
}
/// `/files/get?thread=&path=` (the Files tab's Download): a file of the thread's folder by its path from there, under the Files tab's own
/// containment (`fm::contained`), streamed and ranged like `/file`.
pub async fn serve_files_get<W: AsyncWrite + Unpin>(hub: &Arc<Hub>, w: &mut W, who: Who, req: &Req) -> std::io::Result<()> {
    let (thread, rel) = (crate::files::fm::from_uri(&req.param("thread")), crate::files::fm::from_uri(&req.param("path")));
    if rel.is_empty() || !crate::files::fm::files_safe(&rel) { return w.write_all(&refusal("400 Bad Request", "that path is not in this project")).await }
    if thread.contains('~') { return far_file(hub, w, who, req, &thread, &rel).await }
    let Some(raw_root) = crate::files::root_of(hub, &thread).await else { return w.write_all(&refusal("404 Not Found", "no such thread")).await };
    if let Err(s) = super::reach::ask(&raw_root.to_string_lossy()).await { return w.write_all(&refusal("504 Gateway Timeout", &s.to_string())).await }
    let root = if crate::files::kicad::canonical::is_design(&rel) {
        PathBuf::from(crate::files::kicad::canonical::design_root(&raw_root.to_string_lossy()))
    } else {
        raw_root
    };
    if !known(&hub.cfg.home) { refresh(hub).await }
    let (home, roots, r2) = (hub.cfg.home.clone(), roots_for(who, &hub.cfg.home), rel.clone());
    // the Files tab's containment, then the same rule as /file (secrets, hidden folders, the caller's roots) on the handle opened
    let found = tokio::task::spawn_blocking(move || -> Result<Opened, &'static str> {
        let real = crate::files::fm::contained(&root, &r2).ok_or("no such file")?;
        let o = open_real(who, &roots, &home, &real)?;
        let root = crate::plat::fs::canonicalize(&root).map_err(|_| "no such file")?;
        if !o.real.starts_with(&root) { return Err("that file is not in this thread's project") }
        Ok(o)
    }).await;
    match found {
        Ok(Ok(o)) => stream(w, who, req, o, &name_of(&rel)).await,
        Ok(Err(why)) => w.write_all(&refusal(status_of(why), why)).await,
        Err(_) => w.write_all(&refusal("500 Internal Server Error", "cannot read file")).await,
    }
}
fn name_of(p: &str) -> String { p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("file").to_string() }

// ---- a file of another machine's thread ----

/// The owning side of `file.piece {thread, path, at, len}` → `{b64, size, etag}`: the path must pass `check` and be inside that thread's folder.
struct Piece;
impl RpcHandler for Piece {
    fn methods(&self) -> &'static [&'static str] { &["file.piece", "files.resolve", "files.messageImage"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let fail = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            let th = p["thread"].as_str().unwrap_or("");
            if method == "files.messageImage" {
                return match super::imgroutes::image_piece(hub, p).await {
                    Some(result) => vec![json!({"t":"reply","id":id,"ok":true,"result":result})],
                    None => fail("Image unavailable"),
                }
            }
            let Some(root) = crate::files::root_of(hub, th).await else { return fail("This thread has no project folder.") };
            if let Err(s) = super::reach::ask(&root.to_string_lossy()).await { return fail(&s.to_string()) }
            if method == "files.resolve" {
                return match crate::data::link::peer_file(hub, p).await {
                    Some(result) => vec![json!({"t":"reply","id":id,"ok":true,"result":result})],
                    None => fail("not a file of the project"),
                }
            }
            if !known(&hub.cfg.home) { refresh(hub).await }
            let asked = p["path"].as_str().unwrap_or("").to_string();
            // a path from the thread's folder (the Files tab's) or an absolute one (a message's)
            let path = if crate::plat::fs::is_abs(&asked) || asked.starts_with("~/") { asked } else if !asked.is_empty() && crate::files::fm::files_safe(&asked) { root.join(&asked).to_string_lossy().into_owned() } else { return fail("not a file of the project") };
            let (home, roots) = (hub.cfg.home.clone(), roots_at(&hub.cfg.home));
            let (at, len) = (p["at"].as_u64().unwrap_or(0), p["len"].as_u64().unwrap_or(FAR_PIECE).min(FAR_PIECE));
            let r = tokio::task::spawn_blocking(move || -> Result<Value, &'static str> {
                use base64::Engine; use std::io::{Read, Seek};
                let Opened { file: mut f, real, md } = open_checked(Who::Native, &roots, &home, &path)?;
                let root = crate::plat::fs::canonicalize(&root).map_err(|_| "no such folder")?;
                if !real.starts_with(&root) { return Err("that file is not in this thread's project") }
                let n = len.min(md.len().saturating_sub(at));
                let mut b = vec![0u8; n as usize];
                f.seek(std::io::SeekFrom::Start(at)).map_err(|_| "cannot read it")?; f.read_exact(&mut b).map_err(|_| "the file changed; ask again")?;
                Ok(json!({"b64": base64::engine::general_purpose::STANDARD.encode(b), "size": md.len(), "etag": etag(&md)}))
            }).await;
            match r { Ok(Ok(v)) => vec![json!({"t":"reply","id":id,"ok":true,"result":v})], Ok(Err(e)) => fail(e), Err(_) => fail("cannot read it") }
        })
    }
}

/// Binary `TAG_BLOB_RPC` owning side of `file.piece {thread, path, at, len, if_etag?}` (zero base64).
/// Enforces the exact same containment and secret-file rules as `Piece::call`.
pub async fn serve_blob_piece(hub: &Arc<Hub>, p: &Value) -> (Value, Vec<u8>) {
    let fail = |e: &str| (json!({"ok": false, "error": e}), Vec::new());
    let th = p["thread"].as_str().unwrap_or("");
    let Some(root) = crate::files::root_of(hub, th).await else { return fail("This thread has no project folder.") };
    if let Err(s) = super::reach::ask(&root.to_string_lossy()).await { return fail(&s.to_string()) }
    if !known(&hub.cfg.home) { refresh(hub).await }
    let asked = p["path"].as_str().unwrap_or("").to_string();
    let path = if crate::plat::fs::is_abs(&asked) || asked.starts_with("~/") {
        asked
    } else if !asked.is_empty() && crate::files::fm::files_safe(&asked) {
        root.join(&asked).to_string_lossy().into_owned()
    } else {
        return fail("not a file of the project");
    };
    let (home, roots) = (hub.cfg.home.clone(), roots_at(&hub.cfg.home));
    let (at, len) = (p["at"].as_u64().unwrap_or(0), p["len"].as_u64().unwrap_or(FAR_PIECE).min(FAR_PIECE));
    let if_etag = p["if_etag"].as_str().map(str::to_string);
    let r = tokio::task::spawn_blocking(move || -> Result<(u64, String, bool, Vec<u8>), &'static str> {
        use std::io::{Read, Seek};
        let Opened { file: mut f, real, md } = open_checked(Who::Native, &roots, &home, &path)?;
        let root = crate::plat::fs::canonicalize(&root).map_err(|_| "no such folder")?;
        if !real.starts_with(&root) { return Err("that file is not in this thread's project") }
        let tag = etag(&md);
        let size = md.len();
        if if_etag.as_deref() == Some(tag.as_str()) {
            return Ok((size, tag, true, Vec::new()));
        }
        let n = len.min(size.saturating_sub(at));
        let mut b = vec![0u8; n as usize];
        if n > 0 {
            f.seek(std::io::SeekFrom::Start(at)).map_err(|_| "cannot read it")?;
            f.read_exact(&mut b).map_err(|_| "the file changed; ask again")?;
        }
        Ok((size, tag, false, b))
    }).await;
    match r {
        Ok(Ok((size, tag, true, _))) => (json!({"ok": true, "not_modified": true, "size": size, "etag": tag}), Vec::new()),
        Ok(Ok((size, tag, false, bytes))) => (json!({"ok": true, "size": size, "etag": tag, "at": at}), bytes),
        Ok(Err(e)) => fail(e),
        Err(_) => fail("cannot read it"),
    }
}

struct FarPieceReply {
    bytes: Vec<u8>,
    size: u64,
    etag: String,
    not_modified: bool,
}

/// One piece of a file, at most `len` bytes: fewer over a line that is too slow for so many (net/farslow.rs).
async fn far_piece_bin(
    hub: &Arc<Hub>,
    link: &str,
    thread: &str,
    path: &str,
    at: u64,
    len: u64,
    if_etag: Option<&str>,
) -> Result<FarPieceReply, String> {
    let mut q = json!({"thread": thread, "path": path});
    if let Some(tag) = if_etag {
        if !tag.is_empty() {
            q["if_etag"] = json!(tag);
        }
    }
    let len = match crate::net::farslow::piece(&hub.cfg.home, link, "file.piece", &q, at, len).await {
        Ok(res) => {
            let (meta, bytes) = res?;
            return Ok(FarPieceReply {
                bytes,
                size: meta["size"].as_u64().unwrap_or(0),
                etag: meta["etag"].as_str().unwrap_or("").to_string(),
                not_modified: meta["not_modified"] == true,
            });
        }
        Err(len) => len,
    };
    let (bytes, size, etag) = far_piece(hub, link, thread, path, at, len).await?;
    Ok(FarPieceReply {
        bytes,
        size,
        etag,
        not_modified: false,
    })
}

async fn far_piece(hub: &Arc<Hub>, link: &str, thread: &str, path: &str, at: u64, len: u64) -> Result<(Vec<u8>, u64, String), String> {
    use base64::Engine;
    let body = json!({"id": 0, "m": "file.piece", "p": {"thread": thread, "path": path, "at": at, "len": len}}).to_string();
    let (code, text) = crate::net::farfiles::ask(hub, link, &body).await.ok_or("This machine is not linked to others.")?;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if code == 0 { return Err("That machine is away.".into()) }
    if code != 200 || v["ok"] != true { return Err(v["error"].as_str().unwrap_or("That machine did not answer.").to_string()) }
    let b = base64::engine::general_purpose::STANDARD.decode(v["result"]["b64"].as_str().unwrap_or("")).map_err(|_| "the file came back unreadable".to_string())?;
    Ok((b, v["result"]["size"].as_u64().unwrap_or(0), v["result"]["etag"].as_str().unwrap_or("").to_string()))
}

fn not_modified_bytes(who: Who, tag: &str) -> Vec<u8> {
    not_modified_bytes_vary(who, tag, false)
}

fn not_modified_bytes_vary(who: Who, tag: &str, vary: bool) -> Vec<u8> {
    let cache = if who == Who::Native { "private, no-cache" } else { "private, no-store" };
    let vary_hdr = if vary { "Vary: Accept-Encoding\r\n" } else { "" };
    format!(
        "HTTP/1.1 304 Not Modified\r\nETag: {tag}\r\nCache-Control: {cache}\r\n{vary_hdr}Connection: close\r\n\r\n"
    )
    .into_bytes()
}

fn etag_matches(if_none_match: &str, tag: &str) -> bool {
    !tag.is_empty()
        && if_none_match
            .split(',')
            .map(str::trim)
            .any(|v| v == "*" || v == tag || v.strip_prefix("W/") == Some(tag))
}

async fn write_cached_far<W: AsyncWrite + Unpin>(
    w: &mut W,
    who: Who,
    req: &Req,
    name: &str,
    tag: &str,
    bytes: &[u8],
) -> std::io::Result<()> {
    let ct = ctype(name);
    let compressible = super::serve::is_compressible(ct);
    let gz_tag = super::serve::gz_etag(tag);
    let inm = req.header("if-none-match");
    let size = bytes.len() as u64;
    let Ok((status, a, b)) = plan(req.header("range"), req.header("if-range"), tag, size) else {
        return w.write_all(&unsatisfiable(size)).await;
    };
    let len = if size == 0 { 0 } else { b - a + 1 };
    if status == "200 OK"
        && compressible
        && bytes.len() >= super::serve::GZIP_MIN_BYTES
        && super::serve::accepts_gzip(req.header("accept-encoding"))
    {
        if let Some(gz) = super::serve::gzip_bytes(bytes) {
            if etag_matches(inm, &gz_tag) {
                w.write_all(&not_modified_bytes_vary(who, &gz_tag, true)).await?;
                return w.flush().await;
            }
            let mut extra = format!(
                "ETag: {gz_tag}\r\nContent-Encoding: gzip\r\nVary: Accept-Encoding\r\nX-Uncompressed-Length: {size}\r\n"
            );
            extra.push_str(&disposition(name, false));
            w.write_all(&head_bytes(who, "200 OK", ct, gz.len() as u64, &extra)).await?;
            if req.method != "HEAD" && !gz.is_empty() {
                w.write_all(&gz).await?;
            }
            return w.flush().await;
        }
    }
    if status == "200 OK" && etag_matches(inm, tag) {
        w.write_all(&not_modified_bytes_vary(who, tag, compressible)).await?;
        return w.flush().await;
    }
    let mut extra = format!("ETag: {tag}\r\n");
    if status.starts_with("206") {
        extra.push_str(&format!("Content-Range: bytes {a}-{b}/{size}\r\n"));
    } else if compressible && bytes.len() >= super::serve::GZIP_MIN_BYTES {
        extra.push_str("Vary: Accept-Encoding\r\n");
    }
    extra.push_str(&disposition(name, false));
    w.write_all(&head_bytes(who, status, ct, len, &extra)).await?;
    if req.method != "HEAD" && len > 0 {
        w.write_all(&bytes[a as usize..=(b as usize)]).await?;
    }
    w.flush().await
}

/// Optimistically parse `bytes=a-` or `bytes=a-b` so range requests skip the throwaway probe RTT.
fn range_start_hint(range: &str) -> Option<(u64, u64)> {
    let rest = range.trim().strip_prefix("bytes=")?;
    if rest.contains(',') { return None }
    let (a, b) = rest.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    let len = if b.trim().is_empty() {
        FAR_PIECE
    } else {
        let end: u64 = b.trim().parse().ok()?;
        if end < start { return None }
        (end - start + 1).min(FAR_PIECE)
    };
    Some((start, len))
}

/// `/file?thread=<link>~<id>&path=`: served from content-addressed local cache when fresh (0 RTT),
/// revalidated via lightweight `if_etag` over binary `TAG_BLOB_RPC` when stale (0 payload bytes if unchanged),
/// or fetched in 1 RTT without a throwaway probe and pipelined for multi-chunk files.
async fn far_file<W: AsyncWrite + Unpin>(hub: &Arc<Hub>, w: &mut W, who: Who, req: &Req, thread: &str, path: &str) -> std::io::Result<()> {
    const CACHE_MAX: u64 = 16 << 20;
    let Some((link, local)) = thread.split_once('~').filter(|(l, t)| !l.is_empty() && !t.is_empty()) else { return w.write_all(&refusal("404 Not Found", "no such thread")).await };
    let name = name_of(path);

    // 1. Check local content-addressed cache (0-RTT hot hit when fresh, 0-byte revalidation when stale).
    let mut prefetched: Option<(u64, FarPieceReply)> = None;
    if let Some(entry) = crate::net::farblob_cache::get_path(&hub.cfg.home, link, local, path) {
        if let Some(cached_bytes) = crate::net::farblob_cache::get_sha(&hub.cfg.home, &entry.sha256, Some(entry.size)).await {
            if entry.checked_at.elapsed() <= crate::net::farblob_cache::FILE_FRESH {
                return write_cached_far(w, who, req, &name, &entry.etag, &cached_bytes).await;
            }
            if crate::net::peerws::supports_blob_rpc(&hub.cfg.home, link) {
                let want_len = if req.method == "HEAD" { 0 } else { FAR_PIECE };
                match far_piece_bin(hub, link, local, path, 0, want_len, Some(&entry.etag)).await {
                    Ok(rep) if rep.not_modified => {
                        crate::net::farblob_cache::touch_path(&hub.cfg.home, link, local, path);
                        return write_cached_far(w, who, req, &name, &entry.etag, &cached_bytes).await;
                    }
                    Ok(rep) => prefetched = Some((0, rep)),
                    Err(e) => return w.write_all(&refusal("502 Bad Gateway", &e)).await,
                }
            }
        }
    }

    // 2. Cold miss (or modified on revalidation): fetch first chunk directly (no 1-byte probe RTT!).
    let (want_at, first) = match prefetched {
        Some(p) => p,
        None => {
            let (at, len) = if req.method == "HEAD" {
                (0, 0)
            } else if let Some(hint) = range_start_hint(req.header("range")) {
                hint
            } else {
                (0, FAR_PIECE)
            };
            match far_piece_bin(hub, link, local, path, at, len, None).await {
                Ok(x) => (at, x),
                Err(e) => return w.write_all(&refusal("502 Bad Gateway", &e)).await,
            }
        }
    };
    let (size, tag) = (first.size, first.etag);
    if want_at == 0 && first.bytes.len() as u64 == size && req.header("range").trim().is_empty() {
        let res = write_cached_far(w, who, req, &name, &tag, &first.bytes).await;
        if size <= CACHE_MAX {
            let sha = crate::net::farblob::sha256_hex(&first.bytes);
            crate::net::farblob_cache::put_sha_bg(&hub.cfg.home, &sha, Arc::new(first.bytes));
            crate::net::farblob_cache::put_path(&hub.cfg.home, link, local, path, tag, sha, size);
        }
        return res;
    }
    if etag_matches(req.header("if-none-match"), &tag) {
        w.write_all(&not_modified_bytes(who, &tag)).await?;
        return w.flush().await;
    }
    let Ok((status, a, b)) = plan(req.header("range"), req.header("if-range"), &tag, size) else { return w.write_all(&unsatisfiable(size)).await };
    let len = if size == 0 { 0 } else { b - a + 1 };
    let mut extra = format!("ETag: {tag}\r\n");
    if status.starts_with("206") { extra.push_str(&format!("Content-Range: bytes {a}-{b}/{size}\r\n")) }
    extra.push_str(&disposition(&name, false));
    w.write_all(&head_bytes(who, status, ctype(&name), len, &extra)).await?;
    if req.method == "HEAD" || len == 0 { return w.flush().await }

    // If the single initial fetch already covers the requested range, write immediately and cache if full file.
    let first_end = want_at.saturating_add(first.bytes.len() as u64);
    if want_at <= a && first_end >= a + len {
        let s = (a - want_at) as usize;
        let e = s + len as usize;
        w.write_all(&first.bytes[s..e]).await?;
        if want_at == 0 && first.bytes.len() as u64 == size && size <= CACHE_MAX {
            let sha = crate::net::farblob::sha256_hex(&first.bytes);
            crate::net::farblob_cache::put_sha_bg(&hub.cfg.home, &sha, Arc::new(first.bytes));
            crate::net::farblob_cache::put_path(&hub.cfg.home, link, local, path, tag, sha, size);
        }
        return w.flush().await;
    }

    // Multi-chunk transfer: write any matching prefix from `first`, then the rest a batch at a time (four large pieces; small ones over a slow line).
    let cache_whole = a == 0 && len == size && size <= CACHE_MAX;
    let mut whole: Vec<u8> = if cache_whole { Vec::with_capacity(size as usize) } else { Vec::new() };
    let mut at = a;
    if want_at == a && !first.bytes.is_empty() {
        let take = (first.bytes.len() as u64).min(len) as usize;
        w.write_all(&first.bytes[..take]).await?;
        if cache_whole { whole.extend_from_slice(&first.bytes[..take]); }
        at += take as u64;
    }
    let line = crate::net::farslow::of(&hub.cfg.home, link);
    let mut intact = true;
    'file: while at < a + len {
        let batch = line.batch(at, a + len);
        let futs = batch.iter().map(|&(off, n)| far_piece_bin(hub, link, local, path, off, n, None));
        let Ok(replies) = futures_util::future::try_join_all(futs).await else { intact = false; break };
        for (rep, &(_, asked)) in replies.into_iter().zip(&batch) {
            if rep.etag != tag || rep.bytes.is_empty() {
                intact = false;
                break 'file;
            }
            w.write_all(&rep.bytes).await?;
            if cache_whole { whole.extend_from_slice(&rep.bytes); }
            at += rep.bytes.len() as u64;
            // (the line turned out to be slow and a smaller piece came: on from there)
            if (rep.bytes.len() as u64) < asked { break }
        }
    }
    if intact && cache_whole && whole.len() as u64 == size {
        let sha = crate::net::farblob::sha256_hex(&whole);
        crate::net::farblob_cache::put_sha_bg(&hub.cfg.home, &sha, Arc::new(whole));
        crate::net::farblob_cache::put_path(&hub.cfg.home, link, local, path, tag, sha, size);
    }
    w.flush().await
}

// ---- shares ----

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Share { pub id: String, pub token: String, pub path: String, pub name: String, pub size: u64, pub thread: String,
    pub created: u64, pub expires: u64, #[serde(default)] pub tailnet: bool, #[serde(default)] pub url: String }

fn store_path(home: &Path) -> PathBuf { home.join("shares-v1.json") }
/// Every change to the store goes through this (sync: the presenter's Revoke is synchronous; held only for a read and a write of one small file).
static STORE: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Load, change, save under `STORE`; Ok only once the change is on disk.
fn mutate<T>(home: &Path, f: impl FnOnce(&mut Vec<Share>) -> T) -> Result<T, String> {
    let _g = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load_strict(home)?; let before = all.clone();
    let out = f(&mut all);
    if all != before { save(home, &all).map_err(|e| format!("could not save the shares: {e}"))? }
    Ok(out)
}
/// For a change: no store yet is an empty list; a store that cannot be read or parsed is an error (never overwritten, so no share or
/// revocation in it is lost).
fn load_strict(home: &Path) -> Result<Vec<Share>, String> {
    let t = match std::fs::read_to_string(store_path(home)) { Ok(t) => t, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]), Err(e) => return Err(format!("cannot read the shares ({e})")) };
    let v: Value = serde_json::from_str(&t).map_err(|e| format!("the shares file is damaged ({e}); it was left as it is"))?;
    serde_json::from_value::<Vec<Share>>(v["shares"].clone()).map_err(|e| format!("the shares file is damaged ({e}); it was left as it is"))
}
/// For reading only (a lookup, a list): what can be read; an unreadable store is no share at all.
pub fn load(home: &Path) -> Vec<Share> {
    std::fs::read_to_string(store_path(home)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| serde_json::from_value::<Vec<Share>>(v["shares"].clone()).ok()).unwrap_or_default()
}
/// The temp file is made 0600 from its first byte (never readable by others, even for a moment), written, synced, then renamed over the store.
fn save(home: &Path, v: &[Share]) -> std::io::Result<()> {
    use std::io::Write;
    let p = store_path(home); let tmp = p.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new(); o.write(true).create_new(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    let mut f = o.open(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(&json!({"shares": v}))?)?; f.sync_all()?; drop(f);
    std::fs::rename(&tmp, &p)?;
    #[cfg(unix)] crate::plat::fs::sync_dir(home)?; // the rename is on disk before anyone hears it was done (Windows has no folder to sync)
    Ok(())
}
fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
fn random_hex(n: usize) -> String { let mut b = vec![0u8; n]; crate::plat::fs::random(&mut b).expect("/dev/urandom"); b.iter().map(|x| format!("{x:02x}")).collect() }

/// `expires`: seconds, or "30m", "12h", "7d"; none is a day; at most 30 days.
pub fn life(v: &Value) -> Result<u64, String> {
    let s = match v { Value::Null => return Ok(DEFAULT_LIFE_S), Value::Number(n) => return n.as_u64().filter(|n| *n > 0).map(|n| n.min(MAX_LIFE_S)).ok_or("expires must be a positive number of seconds".into()), Value::String(s) => s.trim().to_ascii_lowercase(), _ => return Err("expires must be seconds or like 30m, 12h, 7d".into()) };
    if s.is_empty() { return Ok(DEFAULT_LIFE_S) }
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: u64 = num.parse().map_err(|_| "expires must be seconds or like 30m, 12h, 7d".to_string())?;
    let mul = match unit.trim() { "" | "s" => 1, "m" | "min" => 60, "h" => 3600, "d" => 86400, _ => return Err("expires must be seconds or like 30m, 12h, 7d".into()) };
    if n == 0 { return Err("expires must be more than zero".into()) }
    Ok((n * mul).min(MAX_LIFE_S))
}
/// The address part of a share: `/s/<token>/<name>` (its name percent-encoded).
pub fn share_route(token: &str, name: &str) -> String {
    let n: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("/s/{token}/{n}")
}

// Only an explicit share gets workspace access. Never add bots to the project
// roots used by /file, browser links or symlinked message images.
pub(crate) async fn share_bot(hub: &Arc<Hub>, thread: &str) -> Option<String> {
    if thread.is_empty() { return None }
    let bots = crate::bots::api::of(hub)?;
    let world = bots.world_read().await;
    world.run_bot(thread).map(|b| b.id.clone())
}

pub(crate) fn open_share(who: Who, roots: &[PathBuf], home: &Path, p: &str, bot: Option<&str>) -> Result<Opened, &'static str> {
    let full = local_path(p).ok_or("not a path on this machine")?;
    let bots = crate::bots::relocate::root(home);
    let real = crate::plat::fs::canonicalize(&full).map_err(|_| "no such file")?;
    let physical = super::mimg::physical_bot_path(home, &bots).unwrap_or_else(|| bots.clone());
    if !full.starts_with(&bots) && !full.starts_with(&physical) && !real.starts_with(&physical) {
        rule(who, roots, home, &real)?;
        return open_real(who, roots, home, &real)
    }
    let denied = "that file is not shared";
    let id = bot.filter(|id| crate::bots::rpc::safe_id(id)).ok_or(denied)?;
    let rel = real.strip_prefix(physical.join(id)).map_err(|_| denied)?;
    // Creation can name the configured path. Saved shares name the physical one.
    if full != real && full != bots.join(id).join(rel) { return Err(denied) }
    if !crate::plat::fs::no_link_on(&real).unwrap_or(false) { return Err(denied) }
    // Only generated documents and media. Bot journals, runs, databases and
    // configuration stay private, even when a project contains the bots folder.
    let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "pdf" | "csv" | "txt" | "md" | "mp4" | "mov" | "webm" | "xlsx" | "docx" | "pptx") { return Err(denied) }
    for part in rel.iter() {
        let n = part.to_str().ok_or(denied)?.to_ascii_lowercase();
        if n.starts_with('.') || closed_dir(&n) || secret_name(&n)
            || ["secret", "token", "credential", "password", "private", "auth", "key", "state", "session", "memory", "vault"].iter().any(|word| n.contains(word))
            || matches!(n.as_str(), "tasks" | "runs" | "logs" | "mail" | "agents.md" | "claude.md") { return Err(denied) }
    }
    let opened = open_handle(&real)?;
    if opened.real != real { return Err(denied) }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&opened.md) != 1 { return Err(denied) }
    Ok(opened)
}

/// The MCP tool `file_share {path, expires?, tailnet?}`.
pub async fn create(hub: &Arc<Hub>, thread: &str, a: &Value) -> Result<Value, String> {
    let path = a["path"].as_str().unwrap_or("").to_string();
    let life = life(&a["expires"])?;
    if !known(&hub.cfg.home) { refresh(hub).await }
    let (home, roots, p2) = (hub.cfg.home.clone(), roots_at(&hub.cfg.home), path.clone());
    let bot = share_bot(hub, thread).await;
    let Opened { real, md, .. } = tokio::task::spawn_blocking(move || open_share(Who::Native, &roots, &home, &p2, bot.as_deref())).await.map_err(|_| "failed".to_string())?.map_err(str::to_string)?;
    let name = name_of(&path);
    let token = random_hex(24);
    let now = now_s();
    let mut sh = Share { id: format!("sh{}", &random_hex(6)), token: token.clone(), path: real.to_string_lossy().into_owned(), name: name.clone(), size: md.len(), thread: thread.into(), created: now, expires: now + life, tailnet: a["tailnet"].as_bool().unwrap_or(false), url: String::new() };
    let route = share_route(&token, &name);
    let mut note = String::new();
    if sh.tailnet {
        match tailnet_base(hub).await { Ok(base) => sh.url = format!("{base}{route}"), Err(e) => note = e }
    }
    let keep = sh.clone();
    let home = hub.cfg.home.clone();
    tokio::task::spawn_blocking(move || mutate(&home, |all| { all.retain(|s| s.expires > now); all.push(keep) })).await.map_err(|_| "failed".to_string())?
        .map_err(|e| format!("could not keep the share: {e}"))?;
    hub.bump_views();
    let mut out = json!({"id": sh.id, "link": route, "name": name, "size": sh.size, "expires": sh.expires,
        "note": "Write `link` in your message: every Backplane client (desktop, phone, web) opens it, on this machine or another. It expires; Settings lists and revokes shares."});
    if !sh.url.is_empty() { out["url"] = json!(sh.url); out["note"] = json!("`url` opens in any app on a device of the person's tailnet until it expires (not outside the tailnet). `link` opens in Backplane's clients.") }
    if !note.is_empty() { out["tailnetError"] = json!(note) }
    Ok(out)
}

/// The tailnet address of a share: the hub's own `tailscale serve` https address when the person set one up for it, else its MagicDNS name when
/// the hub listens on the tailnet. The hub never makes a serve mapping of its own for a share: a share is no second ingress, only a path on
/// the hub's main listener (`/s/<token>/<name>`), reached however that listener is.
async fn tailnet_base(hub: &Arc<Hub>) -> Result<String, String> {
    if !hub.tailnet() { return Err("tailscale is disabled on this hub".into()) }
    let (host, port) = hub.cfg.listen.rsplit_once(':').ok_or("the hub's address is unknown")?;
    let port: u16 = port.parse().map_err(|_| "the hub's port is unknown")?;
    let have = crate::net::botnet::served_url(port).await;
    if !have.is_empty() { return Ok(have) }
    let dns = crate::net::botnet::tailscale_dns().await;
    if dns.is_empty() { return Err("this machine is not on a tailnet".into()) }
    if host != "0.0.0.0" && !host.starts_with("100.") { return Err("this hub does not answer on the tailnet (it listens on this computer only)".into()) }
    Ok(format!("http://{dns}:{port}"))
}

/// Drops ended (and the revoked) shares, on disk before it answers. `revoke`: Err when there is no such share. Returns what is left.
pub async fn sweep(hub: &Arc<Hub>, revoke: Option<&str>) -> Result<Vec<Share>, String> {
    let (home, rid) = (hub.cfg.home.clone(), revoke.map(str::to_string));
    let r = tokio::task::spawn_blocking(move || drop_shares(&home, rid.as_deref())).await.map_err(|_| "failed".to_string())?;
    if matches!(&r, Ok((_, true))) { hub.bump_views() }
    r.map(|(v, _)| v)
}
/// (what is left, whether anything went)
fn drop_shares(home: &Path, revoke: Option<&str>) -> Result<(Vec<Share>, bool), String> {
    let now = now_s();
    mutate(home, |all| {
        if let Some(id) = revoke { if !all.iter().any(|s| s.id == id) { return Err("no such share".to_string()) } }
        let n = all.len(); all.retain(|s| s.expires > now && Some(s.id.as_str()) != revoke);
        Ok((all.clone(), all.len() != n))
    })?
}

/// For tests: the share's time is over.
#[cfg(test)]
pub(crate) fn end_for_test(home: &Path, id: &str) { mutate(home, |all| for s in all.iter_mut().filter(|s| s.id == id) { s.expires = now_s().saturating_sub(1) }).unwrap() }

/// Settings → Devices (the presenter, synchronous): the live shares, and Revoke.
pub fn listed_now() -> Vec<Value> { let h = HOME.read().unwrap().clone(); if h.as_os_str().is_empty() { return vec![] } let now = now_s(); listed(&load(&h).into_iter().filter(|s| s.expires > now).collect::<Vec<_>>()) }
/// Ok once the share is gone from disk; Err with the words Settings shows.
pub fn revoke_now(id: &str) -> Result<(), String> {
    let h = HOME.read().unwrap().clone(); if h.as_os_str().is_empty() { return Err("the hub is not ready".into()) }
    drop_shares(&h, Some(id)).map(|_| ())
}
/// `/s/<token>/<name>`: an unknown, ended or revoked token is 404, and the file is checked again as it is now, against what the caller may reach
/// (`Who::Share` on the main listener: the token is the credential; `Who::Browser` on the web ingress, already paired: the share's file AND the
/// browser's roots). `requester`: whose unknown tokens are counted (the peer address; on the ingress, the paired browser).
pub async fn serve_share<W: AsyncWrite + Unpin>(hub: &Arc<Hub>, w: &mut W, who: Who, requester: &str, req: &Req) -> std::io::Result<()> {
    if req.method != "GET" && req.method != "HEAD" { return w.write_all(&refusal("405 Method Not Allowed", "GET only")).await }
    let key = requester.to_string();
    if misses(&key, false) >= MISSES { return w.write_all(&refusal("429 Too Many Requests", "too many unknown links; wait a minute")).await }
    let token = req.route().strip_prefix("/s/").unwrap_or("").split('/').next().unwrap_or("").to_string();
    let now = now_s();
    let found = if token.len() == 48 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
        load(&hub.cfg.home).into_iter().find(|s| s.expires > now && s.token.len() == token.len() && s.token.bytes().zip(token.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0)
    } else { None };
    let Some(sh) = found else { misses(&key, true); return w.write_all(&refusal("404 Not Found", "this link has ended or never was")).await };
    if !known(&hub.cfg.home) { refresh(hub).await }
    let (home, roots, p) = (hub.cfg.home.clone(), roots_for(who, &hub.cfg.home), sh.path.clone());
    // the share names its real file: opened by that path, checked by its handle, and it must still be that same file
    let bot = share_bot(hub, &sh.thread).await;
    match tokio::task::spawn_blocking(move || open_share(who, &roots, &home, &p, bot.as_deref()).and_then(|o| if o.real == Path::new(&p) { Ok(o) } else { Err("that file is not shared") })).await {
        Ok(Ok(o)) => stream(w, if who == Who::Browser { Who::Browser } else { Who::Share }, req, o, &sh.name).await,
        Ok(Err(why)) => w.write_all(&refusal(status_of(why), why)).await,
        Err(_) => w.write_all(&refusal("500 Internal Server Error", "cannot read file")).await,
    }
}

/// Unknown share tokens one address may try a minute (192-bit tokens are not guessed; this only stops a scan from costing the hub).
const MISSES: u32 = 30;
pub(crate) fn share_rate_limited(who: &str) -> bool { misses(who, false) >= MISSES }
pub(crate) fn note_share_miss(who: &str) { misses(who, true); }
/// The misses of `who` in the current minute, one added when `add`.
fn misses(who: &str, add: bool) -> u32 {
    use std::{collections::HashMap, sync::Mutex, time::{Duration, Instant}};
    static M: LazyLock<Mutex<HashMap<String, (Instant, u32)>>> = LazyLock::new(Default::default);
    let mut g = M.lock().unwrap();
    if g.len() > 4096 { g.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(60)) }
    let e = g.entry(who.to_string()).or_insert((Instant::now(), 0));
    if e.0.elapsed() >= Duration::from_secs(60) { *e = (Instant::now(), 0) }
    if add { e.1 += 1 }
    e.1
}

/// Settings: `shares.list` → `{shares: [{id, name, path, size, created, expires, link, url, thread}]}`; `shares.revoke {id}` → the list after it.
struct Rpc;
impl RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["shares.list", "shares.revoke"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let rid = p["id"].as_str().unwrap_or("");
            match sweep(hub, if m == "shares.revoke" { Some(rid) } else { None }).await {
                Ok(left) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"shares": listed(&left)}})],
                Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
            }
        })
    }
}
pub fn listed(v: &[Share]) -> Vec<Value> {
    let mut v: Vec<&Share> = v.iter().collect(); v.sort_by(|a, b| b.created.cmp(&a.created));
    v.iter().map(|s| json!({"id": s.id, "name": s.name, "path": s.path, "size": s.size, "created": s.created, "expires": s.expires, "link": share_route(&s.token, &s.name), "url": s.url, "thread": s.thread})).collect()
}

struct Sweep;
impl Ticker for Sweep {
    fn tick<'a>(&'a self, hub: &'a Arc<Hub>, _now: u64) -> Fut<'a, Vec<Value>> { Box::pin(async move { let _ = sweep(hub, None).await; refresh(hub).await; vec![] }) }
}

/// The MCP tool.
pub struct Tool(pub Arc<Hub>);
pub(crate) fn defs() -> Vec<Value> { vec![json!({"name":"file_share","description":"Share a project file or a report or media file from your own bot workspace so they can open or download it from any of their devices, including a phone, the web app or another machine (a plain path only opens where the hub runs). Answers `link` (write it in your message; Backplane's clients open it) and, with tailnet true, `url`: an https address on the person's tailnet for opening in another app. Shares expire (default 1 day, at most 30 days); the person lists and revokes them in Settings. Secret files (keys, .env, credentials) and internal bot files are refused.","inputSchema":{"type":"object","properties":{"path":{"type":"string","description":"absolute path of the file"},"expires":{"type":"string","description":"how long it works: seconds, or like 30m, 12h, 7d (default 1d, at most 30d)"},"tailnet":{"type":"boolean","description":"also give an https url on the tailnet, for other apps"}},"required":["path"]}})] }
impl crate::agents::mcp::ToolSet for Tool {
    fn list(&self, _thread: &str) -> Vec<Value> { defs() }
    fn owns(&self, name: &str) -> bool { name == "file_share" }
    fn call<'a>(&'a self, thread: &'a str, _name: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> {
        Box::pin(async move { match create(&self.0, thread, a).await { Ok(v) => (true, v), Err(e) => (false, json!({"error": e})) } })
    }
}

pub fn start(hub: &Arc<Hub>) {
    *HOME.write().unwrap() = hub.cfg.home.clone();
    hub.register_observer(Arc::new(Fresh));
    hub.register_rpc(Arc::new(Rpc));
    hub.register_rpc(Arc::new(Piece));
    hub.register_ticker(Arc::new(Sweep));
    refresh_soon(hub);
}
pub fn register(hub: &Arc<Hub>, ag: &Arc<crate::agents::Agents>) { ag.add_tools(Arc::new(Tool(hub.clone()))) }

#[cfg(test)]
#[path = "share_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "share_far_tests.rs"]
mod far_tests;

#[cfg(test)]
mod http_gz_tests {
    use super::*;
    use std::io::Read;

    fn req_with(method: &str, headers: Vec<(&str, &str)>) -> Req {
        Req {
            method: method.into(),
            target: "/file".into(),
            headers: headers.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
            body: Vec::new(),
            peer: None,
            trusted: false,
        }
    }

    fn split_http(raw: &[u8]) -> (String, &[u8]) {
        let pos = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("http header separator");
        (String::from_utf8_lossy(&raw[..pos]).into_owned(), &raw[pos + 4..])
    }

    #[tokio::test]
    async fn stream_compresses_step_caches_gz_supports_304_head_and_preserves_ranges() {
        let d = crate::plat::tmp::dir("share-gz");
        let step_src = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/mesh/box_two_opacities.step");
        let raw_bytes = std::fs::read(step_src).unwrap();
        let file_path = d.join("assembly.step");
        std::fs::write(&file_path, &raw_bytes).unwrap();
        let open = || {
            let f = std::fs::File::open(&file_path).unwrap();
            let md = f.metadata().unwrap();
            Opened { file: f, real: file_path.clone(), md }
        };

        // 1. Cold GET with Accept-Encoding: gzip -> compressed, cached on disk
        let mut buf = Vec::new();
        stream(&mut buf, Who::Native, &req_with("GET", vec![("Accept-Encoding", "br, gzip, deflate")]), open(), "assembly.step").await.unwrap();
        let (head, body) = split_http(&buf);
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert!(head.contains("Content-Type: model/step\r\n"), "{head}");
        assert!(head.contains("Content-Encoding: gzip\r\n"), "{head}");
        assert!(head.contains("Vary: Accept-Encoding\r\n"), "{head}");
        assert!(head.contains(&format!("X-Uncompressed-Length: {}\r\n", raw_bytes.len())), "{head}");
        assert!(body.len() * 3 < raw_bytes.len(), "expected >=3x compression: {} vs {}", body.len(), raw_bytes.len());
        let mut dec = flate2::read::GzDecoder::new(body);
        let mut roundtrip = Vec::new();
        dec.read_to_end(&mut roundtrip).unwrap();
        assert_eq!(roundtrip, raw_bytes);

        let gz_etag_val = head.lines().find_map(|l| l.strip_prefix("ETag: ")).expect("ETag header").trim().to_string();
        assert!(gz_etag_val.ends_with("-gz\""), "{gz_etag_val}");

        // 2. Warm GET with Accept-Encoding: gzip -> identical compressed bytes from disk cache
        let mut buf2 = Vec::new();
        stream(&mut buf2, Who::Native, &req_with("GET", vec![("Accept-Encoding", "gzip")]), open(), "assembly.step").await.unwrap();
        let (head2, body2) = split_http(&buf2);
        assert!(head2.contains("Content-Encoding: gzip\r\n"), "{head2}");
        assert_eq!(body2, body);

        // 3. Conditional GET with If-None-Match (gz ETag) -> 304 Not Modified, 0 body bytes
        let mut buf304 = Vec::new();
        stream(&mut buf304, Who::Native, &req_with("GET", vec![("Accept-Encoding", "gzip"), ("If-None-Match", &gz_etag_val)]), open(), "assembly.step").await.unwrap();
        let (head304, body304) = split_http(&buf304);
        assert!(head304.starts_with("HTTP/1.1 304 Not Modified"), "{head304}");
        assert!(head304.contains("Vary: Accept-Encoding\r\n"), "{head304}");
        assert!(body304.is_empty());

        // 4. HEAD with Accept-Encoding: gzip -> compressed Content-Length, empty body
        let mut buf_head = Vec::new();
        stream(&mut buf_head, Who::Native, &req_with("HEAD", vec![("Accept-Encoding", "gzip")]), open(), "assembly.step").await.unwrap();
        let (hh, hb) = split_http(&buf_head);
        assert!(hh.starts_with("HTTP/1.1 200 OK"), "{hh}");
        assert!(hh.contains("Content-Encoding: gzip\r\n"), "{hh}");
        assert!(hh.contains(&format!("Content-Length: {}\r\n", body.len())), "{hh}");
        assert!(hb.is_empty());

        // 5. Range request with Accept-Encoding: gzip -> 206 Partial Content with raw identity bytes
        let mut buf_rng = Vec::new();
        stream(&mut buf_rng, Who::Native, &req_with("GET", vec![("Accept-Encoding", "gzip"), ("Range", "bytes=0-63")]), open(), "assembly.step").await.unwrap();
        let (hr, br) = split_http(&buf_rng);
        assert!(hr.starts_with("HTTP/1.1 206 Partial Content"), "{hr}");
        assert!(!hr.contains("Content-Encoding:"), "{hr}");
        assert_eq!(br, &raw_bytes[..64]);

        // 6. Client without Accept-Encoding -> raw bytes + Vary: Accept-Encoding
        let mut buf_raw = Vec::new();
        stream(&mut buf_raw, Who::Native, &req_with("GET", vec![]), open(), "assembly.step").await.unwrap();
        let (hraw, braw) = split_http(&buf_raw);
        assert!(hraw.starts_with("HTTP/1.1 200 OK"), "{hraw}");
        assert!(!hraw.contains("Content-Encoding:"), "{hraw}");
        assert!(hraw.contains("Vary: Accept-Encoding\r\n"), "{hraw}");
        assert_eq!(braw, raw_bytes.as_slice());

        // Switching representations must not validate the previous response.
        let raw_tag = etag(&open().md);
        for (encoding, other, expected) in [("identity", &gz_etag_val, &raw_tag), ("gzip", &raw_tag, &gz_etag_val)] {
            let req = req_with("GET", vec![("Accept-Encoding", encoding), ("If-None-Match", other)]);
            let mut local = Vec::new();
            stream(&mut local, Who::Native, &req, open(), "assembly.step").await.unwrap();
            let mut remote = Vec::new();
            write_cached_far(&mut remote, Who::Native, &req, "assembly.step", &raw_tag, &raw_bytes).await.unwrap();
            for reply in [local, remote] {
                let (headers, body) = split_http(&reply);
                assert!(headers.starts_with("HTTP/1.1 200 OK") && !body.is_empty(), "{headers}");
                assert!(headers.contains(&format!("ETag: {expected}")), "{headers}");
            }
        }

        // Cleanup cache file created for this temp path
        let key = gz_cache_key(&file_path, &std::fs::metadata(&file_path).unwrap());
        let _ = std::fs::remove_file(gz_cache_dir().join(format!("{key}.gz")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
