//! src/core/links in Rust: the links in a text (web addresses, markdown links, file paths, Backplane refs and bare ids).
//! keeps its scan buffers reversed; here they are forward `Vec<char>`, so every "append to the reversed text"
//! reads as a push and `reverse` calls disappear. Each function names def it ports.
use super::refs::{self, Ref};

#[derive(Clone, Debug, PartialEq)]
pub enum Piece { Text(String), Link(String, String), Ref(String, String, bool), Img(String, String) }

type S = Vec<char>;
fn st(s: &[char]) -> String { s.iter().collect() }
fn sv(s: &str) -> S { s.chars().collect() }
fn starts(s: &[char], p: &str) -> bool { let p: Vec<char> = p.chars().collect(); s.len() >= p.len() && s[..p.len()] == p[..] }

pub fn is_web(s: &str) -> bool { s.starts_with("http://") || s.starts_with("https://") }
fn valid(s: &str) -> bool { is_web(s) && s != "http://" && s != "https://" }

/// A single `http://` or `https://` address with a non-empty host and no whitespace or delimiter characters.
pub fn is_web_url(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://")) else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !s.chars().any(|c| stops(c) || c == '\'' || c == '\0')
}

fn pchar(c: char) -> bool { c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '~' | '+' | '@' | ':' | '#') }

/// Link.part: up to a line (:) or an anchor (#)
fn part(s: &str) -> String { s.chars().take_while(|&c| c != ':' && c != '#').collect() }

/// Link.ext: a dot then a letter
fn ext(s: &str) -> bool { let cs: Vec<char> = s.chars().collect(); cs.windows(2).any(|w| w[0] == '.' && w[1].is_ascii_alphabetic()) }

/// Link.sfx: what may follow the path
fn sfx(x: &str) -> bool { x.is_empty() || x.starts_with("#L") || (x.starts_with(':') && x.chars().nth(1).map_or(false, |c| c.is_ascii_digit())) }

fn last(p: &str) -> &str { p.rsplit('/').next().unwrap_or("") }

fn shape(p: &str) -> bool {
    p.starts_with("~/") || p.starts_with("./") || p.starts_with("../") || (p.starts_with('/') && p[1..].contains('/')) || ext(last(p))
}

fn ref_ok(p: &str, sfx_: &str, loose: bool) -> bool {
    sfx(sfx_) && !p.ends_with('.') && !p.starts_with("//") && ((p.contains('/') && shape(p)) || (loose && ext(p)))
}

/// Link.ref
pub fn is_ref(s: &str, loose: bool) -> bool {
    if !s.chars().all(pchar) || s.contains("://") { return false }
    let p = part(s); let n = p.chars().count();
    ref_ok(&p, &s.chars().skip(n).collect::<String>(), loose)
}

/// Link.is_path
pub fn is_path(s: &str) -> bool { is_ref(s, false) }

/// The file kinds the viewer draws, by name (present/filelink.rs opens them inside Backplane): board, schematic, project, model, gerber, or "" for none.
pub fn design_kind(name: &str) -> &'static str {
    let l = name.to_ascii_lowercase();
    let e = l.rsplit_once('.').map_or("", |(_, e)| e);
    // KiCad's inner copper layers: `.g1`…`.g30`
    let inner = e.strip_prefix('g').map_or(false, |n| !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()));
    match e {
        "kicad_pcb" | "pcbdoc" => "board", "kicad_sch" | "schdoc" => "schematic", "kicad_pro" => "project",
        "step" | "stp" | "sc" | "solidcraft" | "iges" | "igs" | "stl" | "3mf" | "obj" | "glb" => "model",
        "gbr" | "gbrjob" | "gtl" | "gbl" | "gts" | "gbs" | "gto" | "gbo" | "gtp" | "gbp" | "gko" | "gm1" | "gml" | "drl" | "xln" => "gerber",
        _ if inner => "gerber",
        _ => "",
    }
}
/// A design file named alone (`main.kicad_sch`, `case.step:3`, no folder): a link too, the viewer draws it (present/filelink.rs).
pub fn is_design(s: &str) -> bool {
    if s.is_empty() || !s.chars().all(pchar) || s.contains("://") || s.starts_with("//") { return false }
    let p = part(s); let rest: String = s.chars().skip(p.chars().count()).collect();
    sfx(&rest) && !p.ends_with('/') && !design_kind(last(&p)).is_empty() && last(&p).split('.').next().map_or(false, |n| !n.is_empty())
}
/// A `/s/<48-hex>/<name>` hub share route (normalizes query/fragment, matching `share::share_route_parts`).
pub fn share_route(u: &str) -> Option<String> {
    let s = u.trim().split('#').next().unwrap_or(u);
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
    let decoded = refs::unpct(name);
    if decoded.is_empty() || decoded == "." || decoded == ".." || decoded.contains(['/', '\\', '\0']) { return None }
    Some(format!("/s/{token}/{name}"))
}

/// A `/blob/<id>` content-addressed image route (mirrors `web/src/md.ts`).
pub fn blob_route(u: &str) -> Option<String> {
    let s = u.trim().split('#').next().unwrap_or(u);
    let s = s.split('?').next().unwrap_or(s);
    let id = s.strip_prefix("/blob/")?;
    if id.is_empty() || id == "." || id == ".." || id.contains("..") { return None }
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) { return None }
    Some(format!("/blob/{id}"))
}

/// A hub-served inline image route allowed in chat markdown (`![alt](/s/...)` or `![alt](/blob/...)`).
pub fn inline_img_route(u: &str) -> Option<String> {
    let (u, _) = unwrap_angle(u);
    share_route(u).or_else(|| blob_route(u))
}

fn file_url_rest_ok(s: &str, allow_spaces: bool) -> bool {
    s.get(..7).filter(|p| p.eq_ignore_ascii_case("file://")).map_or(false, |_| {
        let r = &s[7..];
        let r = r.strip_prefix("localhost").filter(|rest| rest.starts_with(['/', '\\'])).unwrap_or(r);
        let r = r.split(['?', '#']).next().unwrap_or(r);
        let drive = r.len() >= 3 && r.as_bytes()[0].is_ascii_alphabetic() && r.as_bytes()[1] == b':' && (r.as_bytes()[2] == b'/' || r.as_bytes()[2] == b'\\');
        let no_bad_ws = if allow_spaces { !r.contains(['\0', '\n', '\r', '\t']) } else { !r.contains(char::is_whitespace) };
        (r.len() > 1 && r.starts_with('/') || drive) && no_bad_ws
    })
}

/// A `file:///abs/path` address (a design file's or any): a link to that file.
pub fn file_url(s: &str) -> bool { file_url_rest_ok(s, false) }

/// Strip `#L<digits>` or up to two `:<digits>` line/col suffixes from a path/href.
fn strip_line_suffix(t: &str) -> &str {
    if let Some((p, f)) = t.rsplit_once("#L") {
        if !p.is_empty() && f.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return p;
        }
    }
    let mut p = t;
    for _ in 0..2 {
        match p.rsplit_once(':') {
            Some((a, b)) if !a.is_empty() && !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()) => p = a,
            _ => break,
        }
    }
    p
}

/// Whether `href` is an absolute filesystem path, `~/...`, `file://...`, `/s/<token>/<name>` share route, or `backplane://...`.
pub fn is_abs_or_share_href(href: &str) -> bool {
    let h = href.trim();
    if h.is_empty() { return false }
    if h.starts_with("backplane://") || share_route(h).is_some() { return true }
    if h.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("file://")) && file_url_rest_ok(h, true) { return true }
    let no_line = strip_line_suffix(h);
    let p = no_line.split(['?', '#']).next().unwrap_or(no_line);
    if (p.starts_with('/') && !p.starts_with("//")) || p.starts_with("~/") { return true }
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')) || p.starts_with("\\\\")
}

/// A design file named alone (`main.kicad_sch`, no folder) that is not at the root: the first of that name below it (breadth first, four levels,
/// hidden folders and build trees skipped), as an absolute path. Agents name a board by its file name; it lives in `boards/<name>/`.
pub fn find_named(root: &str, name: &str) -> Option<String> {
    if root.is_empty() || name.is_empty() || name.contains('/') || design_kind(name).is_empty() { return None }
    let mut level = vec![std::path::PathBuf::from(root)];
    for _ in 0..5 {
        let mut next = vec![];
        for d in level {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            let mut es: Vec<_> = rd.flatten().collect(); es.sort_by_key(|e| e.file_name());
            for e in es {
                let n = e.file_name().to_string_lossy().to_string();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_file() && n == name { return Some(e.path().to_string_lossy().into_owned()) }
                if ft.is_dir() && !n.starts_with('.') && !matches!(n.as_str(), "target" | "node_modules" | "build" | "backup" | "backups") { next.push(e.path()); }
            }
            if next.len() > 400 { next.truncate(400); }
        }
        level = next;
    }
    None
}

/// Whether a relative link `href` resolves to an existing file inside one of `roots` (a project or its worktree).
pub fn rel_exists_in_roots(roots: &[&str], href: &str) -> bool {
    let h = href.trim();
    if h.is_empty() || h.contains(['\0', '\n']) || h.contains("://") { return false }
    let no_line = strip_line_suffix(h);
    let no_frag = no_line.split(['?', '#']).next().unwrap_or(no_line);
    let decoded = refs::unpct(no_frag);
    let normalized = if cfg!(windows) && decoded.contains('\\') {
        std::borrow::Cow::Owned(decoded.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(decoded.as_str())
    };
    let rel = normalized.trim_start_matches("./");
    let safe_rel = !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.starts_with('\\')
        && !rel.contains('\0')
        && rel.split(['/', '\\']).all(|p| p != "..")
        && !(cfg!(windows) && rel.contains(':'));
    if !safe_rel { return false }
    for r in roots {
        if !r.is_empty() && std::path::Path::new(r).join(rel).is_file() { return true }
    }
    if !rel.contains('/') && !design_kind(rel).is_empty() {
        for r in roots {
            if !r.is_empty() && find_named(r, rel).is_some() { return true }
        }
    }
    false
}

/// Collect all design filenames (`!design_kind(name).is_empty()`) reachable via the exact same
/// 5-level BFS traversal as `find_named`, so multiple bare design-file checks in one root share a single walk.
fn scan_design_names(root: &str) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    if root.is_empty() { return names; }
    let mut level = vec![std::path::PathBuf::from(root)];
    for _ in 0..5 {
        let mut next = vec![];
        for d in level {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            let mut es: Vec<_> = rd.flatten().collect();
            es.sort_by_key(|e| e.file_name());
            for e in es {
                let n = e.file_name().to_string_lossy().to_string();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_file() && !design_kind(&n).is_empty() {
                    names.insert(n);
                } else if ft.is_dir() && !n.starts_with('.') && !matches!(n.as_str(), "target" | "node_modules" | "build" | "backup" | "backups") {
                    next.push(e.path());
                }
            }
            if next.len() > 400 { next.truncate(400); }
        }
        level = next;
    }
    names
}

enum RelRefreshJob {
    Rel {
        key: u64,
        roots: Vec<String>,
        href: String,
        assumed: Option<bool>,
        on_changed: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    },
    RootDesigns { root: String },
}

static REL_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, (std::time::Instant, bool)>>> = std::sync::OnceLock::new();
static REL_INFLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u64>>> = std::sync::OnceLock::new();
static REL_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static ROOT_DESIGNS_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, std::sync::Arc<std::collections::HashSet<String>>)>>> = std::sync::OnceLock::new();
static ROOT_DESIGNS_INFLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
static REL_REFRESH_TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<RelRefreshJob>> = std::sync::OnceLock::new();

thread_local! {
    static NONBLOCKING_REL: std::cell::RefCell<Option<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>> = const { std::cell::RefCell::new(None) };
}

/// RAII guard making cold misses in `rel_exists_in_roots_cached` non-blocking: returns `false`
/// immediately and enqueues background verification on `bp-md-rel-swr`, bumping `REL_VERSION`
/// and invoking `on_changed` only if the file actually exists on disk.
pub struct NonblockingRelGuard {
    prev: Option<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
}
impl NonblockingRelGuard {
    pub fn enter() -> Self {
        let prev = NONBLOCKING_REL.with(|c| c.borrow_mut().replace(None));
        Self { prev }
    }
    pub fn enter_with(on_changed: std::sync::Arc<dyn Fn() + Send + Sync>) -> Self {
        let prev = NONBLOCKING_REL.with(|c| c.borrow_mut().replace(Some(on_changed)));
        Self { prev }
    }
}
impl Drop for NonblockingRelGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        NONBLOCKING_REL.with(|c| { *c.borrow_mut() = prev; });
    }
}

/// Monotonic version bumped ONLY when a background SWR refresh observes an actual change in
/// relative-file existence on disk (or when test helpers clear the cache). Callers can cache
/// filtered markdown/timelines indefinitely across TTL boundaries while `rel_cache_version()`
/// is unchanged and call `poke_rel_cache` periodically to trigger non-blocking background checks.
pub fn rel_cache_version() -> u64 {
    REL_VERSION.load(std::sync::atomic::Ordering::Acquire)
}

fn rel_cache_key(roots: &[&str], href: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    roots.len().hash(&mut h);
    for r in roots {
        r.hash(&mut h);
        0u8.hash(&mut h);
    }
    href.hash(&mut h);
    h.finish()
}

fn rel_refresh_tx() -> &'static std::sync::mpsc::SyncSender<RelRefreshJob> {
    REL_REFRESH_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<RelRefreshJob>(256);
        let _ = std::thread::Builder::new()
            .name("bp-md-rel-swr".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        RelRefreshJob::Rel { key, roots, href, assumed, on_changed } => {
                            let refs: Vec<&str> = roots.iter().map(String::as_str).collect();
                            let fresh = rel_exists_in_roots_with_design_cache(&refs, &href, std::time::Duration::from_secs(30));
                            let cache = REL_CACHE.get_or_init(Default::default);
                            let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
                            let old_ok = g.get(&key).map(|&(_, ok)| ok);
                            if g.len() > 4096 {
                                g.retain(|_, (at, _)| at.elapsed() < std::time::Duration::from_secs(90));
                                if g.len() > 4096 { g.clear(); }
                            }
                            g.insert(key, (std::time::Instant::now(), fresh));
                            drop(g);
                            let changed = match (old_ok, assumed) {
                                (Some(prev), _) => prev != fresh,
                                (None, Some(ass)) => ass != fresh,
                                (None, None) => true,
                            };
                            if changed {
                                REL_VERSION.fetch_add(1, std::sync::atomic::Ordering::Release);
                                if let Some(cb) = on_changed {
                                    cb();
                                }
                            }
                            REL_INFLIGHT.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                        }
                        RelRefreshJob::RootDesigns { root } => {
                            let set = std::sync::Arc::new(scan_design_names(&root));
                            let cache = ROOT_DESIGNS_CACHE.get_or_init(Default::default);
                            let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
                            if g.len() > 256 {
                                g.retain(|_, (at, _)| at.elapsed() < std::time::Duration::from_secs(90));
                                if g.len() > 256 { g.clear(); }
                            }
                            g.insert(root.clone(), (std::time::Instant::now(), set));
                            drop(g);
                            ROOT_DESIGNS_INFLIGHT.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).remove(&root);
                        }
                    }
                }
            });
        tx
    })
}

fn root_has_design_cached(root: &str, name: &str, ttl: std::time::Duration) -> bool {
    let cache = ROOT_DESIGNS_CACHE.get_or_init(Default::default);
    if let Some((at, set)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(root).cloned() {
        if at.elapsed() >= ttl {
            let inflight = ROOT_DESIGNS_INFLIGHT.get_or_init(Default::default);
            if inflight.lock().unwrap_or_else(|e| e.into_inner()).insert(root.to_string()) {
                if rel_refresh_tx().try_send(RelRefreshJob::RootDesigns { root: root.to_string() }).is_err() {
                    inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(root);
                }
            }
        }
        return set.contains(name);
    }
    let set = std::sync::Arc::new(scan_design_names(root));
    let found = set.contains(name);
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() > 256 {
        g.retain(|_, (at, _)| at.elapsed() < ttl.saturating_mul(3));
        if g.len() > 256 { g.clear(); }
    }
    g.insert(root.to_string(), (std::time::Instant::now(), set));
    found
}

fn rel_exists_in_roots_with_design_cache(roots: &[&str], href: &str, ttl: std::time::Duration) -> bool {
    let h = href.trim();
    if h.is_empty() || h.contains(['\0', '\n']) || h.contains("://") { return false }
    let no_line = strip_line_suffix(h);
    let no_frag = no_line.split(['?', '#']).next().unwrap_or(no_line);
    let decoded = refs::unpct(no_frag);
    let normalized = if cfg!(windows) && decoded.contains('\\') {
        std::borrow::Cow::Owned(decoded.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(decoded.as_str())
    };
    let rel = normalized.trim_start_matches("./");
    let safe_rel = !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.starts_with('\\')
        && !rel.contains('\0')
        && rel.split(['/', '\\']).all(|p| p != "..")
        && !(cfg!(windows) && rel.contains(':'));
    if !safe_rel { return false }
    for r in roots {
        if !r.is_empty() && std::path::Path::new(r).join(rel).is_file() { return true }
    }
    if !rel.contains('/') && !design_kind(rel).is_empty() {
        for r in roots {
            if !r.is_empty() && root_has_design_cached(r, rel, ttl) { return true }
        }
    }
    false
}

/// Stale-while-revalidate (30 s fresh TTL) cached wrapper around `rel_exists_in_roots` for hot
/// presentation paths (`present.timeline`). Cold lookups resolve accurately (sharing a per-root
/// bare-design-file index) unless `NonblockingRelGuard` is active, in which case cold misses
/// return `false` immediately and warm asynchronously on `bp-md-rel-swr`; stale hits always return
/// immediately and refresh asynchronously in the background so `lock.hold.state.read` never stalls
/// on synchronous `read_dir` walks.
pub fn rel_exists_in_roots_cached(roots: &[&str], href: &str) -> bool {
    rel_exists_in_roots_cached_with_ttl(roots, href, std::time::Duration::from_secs(30))
}

#[doc(hidden)]
pub fn rel_exists_in_roots_cached_with_ttl(roots: &[&str], href: &str, ttl: std::time::Duration) -> bool {
    let key = rel_cache_key(roots, href);
    let cache = REL_CACHE.get_or_init(Default::default);
    if let Some(&(at, ok)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if at.elapsed() >= ttl {
            let inflight = REL_INFLIGHT.get_or_init(Default::default);
            if inflight.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
                let on_changed = NONBLOCKING_REL.with(|c| c.borrow().clone()).flatten();
                let job = RelRefreshJob::Rel {
                    key,
                    roots: roots.iter().map(|r| (*r).to_string()).collect(),
                    href: href.to_string(),
                    assumed: None,
                    on_changed,
                };
                if rel_refresh_tx().try_send(job).is_err() {
                    inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                }
            }
        }
        return ok;
    }
    let nb = NONBLOCKING_REL.with(|c| c.borrow().clone());
    if let Some(on_changed) = nb {
        let inflight = REL_INFLIGHT.get_or_init(Default::default);
        if inflight.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
            let job = RelRefreshJob::Rel {
                key,
                roots: roots.iter().map(|r| (*r).to_string()).collect(),
                href: href.to_string(),
                assumed: Some(false),
                on_changed,
            };
            if rel_refresh_tx().try_send(job).is_err() {
                inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
            }
        }
        return false;
    }
    let ok = rel_exists_in_roots_with_design_cache(roots, href, ttl);
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() > 4096 {
        g.retain(|_, (at, _)| at.elapsed() < ttl.saturating_mul(3));
        if g.len() > 4096 { g.clear(); }
    }
    g.insert(key, (std::time::Instant::now(), ok));
    ok
}

/// Non-blocking SWR poke for a set of `(roots, hrefs)`: checks `REL_CACHE` for stale or missing
/// entries (past the 30 s fresh TTL) and enqueues background `RelRefreshJob::Rel` refreshes
/// without blocking or performing any filesystem I/O on the calling thread.
pub fn poke_rel_cache(roots: &[String], hrefs: &[String]) {
    poke_rel_cache_with_ttl(roots, hrefs, std::time::Duration::from_secs(30));
}

#[doc(hidden)]
pub fn poke_rel_cache_with_ttl(roots: &[String], hrefs: &[String], ttl: std::time::Duration) {
    if roots.is_empty() || hrefs.is_empty() { return; }
    let root_refs: Vec<&str> = roots.iter().map(String::as_str).collect();
    let cache = REL_CACHE.get_or_init(Default::default);
    let mut to_refresh: Vec<(u64, String)> = Vec::new();
    {
        let g = cache.lock().unwrap_or_else(|e| e.into_inner());
        for href in hrefs {
            let key = rel_cache_key(&root_refs, href);
            let stale = match g.get(&key) {
                Some(&(at, _)) => at.elapsed() >= ttl,
                None => true,
            };
            if stale {
                to_refresh.push((key, href.clone()));
            }
        }
    }
    if to_refresh.is_empty() { return; }
    let inflight = REL_INFLIGHT.get_or_init(Default::default);
    let tx = rel_refresh_tx();
    for (key, href) in to_refresh {
        if inflight.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
            let job = RelRefreshJob::Rel {
                key,
                roots: roots.to_vec(),
                href,
                assumed: None,
                on_changed: None,
            };
            if tx.try_send(job).is_err() {
                inflight.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
            }
        }
    }
}

#[doc(hidden)]
pub fn clear_rel_cache_for_test() {
    if let Some(c) = REL_CACHE.get() { c.lock().unwrap_or_else(|e| e.into_inner()).clear(); }
    if let Some(c) = ROOT_DESIGNS_CACHE.get() { c.lock().unwrap_or_else(|e| e.into_inner()).clear(); }
    REL_VERSION.fetch_add(1, std::sync::atomic::Ordering::Release);
}

/// Remove relative `file: true` links from rendered Markdown nodes when `allow_rel(href)` returns `false`,
/// unwrapping the `<a>` node to its inner `kids` (so inline code stays `<code>` with copy affordances, and prose stays text).
pub fn filter_file_links(nodes: &mut Vec<serde_json::Value>, allow_rel: &dyn Fn(&str) -> bool) {
    let mut out = Vec::with_capacity(nodes.len());
    for mut n in std::mem::take(nodes) {
        let is_file_link = n.get("tag").and_then(serde_json::Value::as_str) == Some("a")
            && n.get("file").and_then(serde_json::Value::as_bool) == Some(true)
            && n.get("ref").is_none();
        if is_file_link {
            if let Some(href) = n.get("href").and_then(serde_json::Value::as_str) {
                if !is_abs_or_share_href(href) && !allow_rel(href) {
                    if let Some(serde_json::Value::Array(mut kids)) = n.get_mut("kids").map(serde_json::Value::take) {
                        filter_file_links(&mut kids, allow_rel);
                        out.extend(kids);
                    }
                    continue;
                }
            }
        }
        if let Some(serde_json::Value::Array(kids)) = n.get_mut("kids") {
            filter_file_links(kids, allow_rel);
        }
        out.push(n);
    }
    *nodes = out;
}

fn url_path(r: &str) -> String {
    let r = r.strip_prefix("localhost").filter(|rest| rest.starts_with(['/', '\\'])).unwrap_or(r);
    let r = refs::unpct(r);
    #[cfg(windows)]
    if r.len() >= 4 && r.starts_with('/') && r.as_bytes()[1].is_ascii_alphabetic() && r.as_bytes()[2] == b':' && (r.as_bytes()[3] == b'/' || r.as_bytes()[3] == b'\\') {
        return r[1..].to_string();
    }
    r
}

fn unwrap_angle(u: &str) -> (&str, bool) {
    let t = u.trim();
    if t.starts_with('<') && t.ends_with('>') && t.len() >= 2 { (&t[1..t.len() - 1], true) } else { (t, false) }
}

/// Link.target: a markdown target, `file://` decoded (with `#L<line>` kept), share route normalized
fn target(u: &str) -> String {
    let (u, _) = unwrap_angle(u);
    if let Some(route) = share_route(u) {
        return route;
    }
    if u.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("file://")) {
        let rest = &u[7..];
        let (before_frag, frag) = match rest.split_once('#') {
            Some((a, f)) if f.starts_with('L') && f[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) => (a, Some(f)),
            Some((a, _)) => (a, None),
            None => (rest, None),
        };
        let before_query = before_frag.split('?').next().unwrap_or(before_frag);
        let decoded = url_path(before_query);
        return match frag { Some(f) => format!("{decoded}#{f}"), None => decoded };
    }
    u.to_string()
}

enum Scan { Text(S), Url(S, S), Lab(S, S), Mid(S, S), Href(S, S, S, usize) }

fn text(acc: &[char], out: &mut Vec<Piece>) { if !acc.is_empty() { out.push(Piece::Text(st(acc))) } }
fn word_end(acc: &[char]) -> bool { acc.last().map_or(false, |c| c.is_ascii_alphanumeric()) }

/// Link.starts: h + ttp(s):// or b + ackplane://, not inside a word
fn starts_url(acc: &[char], t: &[char]) -> bool { (starts(t, "ttp://") || starts(t, "ttps://") || starts(t, "ackplane://")) && !word_end(acc) }

/// Link.text.step: one char of plain text
fn text_step(mut acc: S, out: &mut Vec<Piece>, c: char, t: &[char]) -> Scan {
    if (c == 'h' || c == 'b') && starts_url(&acc, t) { Scan::Url(acc, vec![c]) }
    else if c == '[' { Scan::Lab(acc, vec![]) }
    else { acc.push(c); let _ = out; Scan::Text(acc) }
}

fn stops(c: char) -> bool { c.is_ascii_whitespace() || c == '\u{b}' || matches!(c, '<' | '>' | '"' | '`') }
fn punct(c: char) -> bool { matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | ']') }

fn piece(m: Option<Ref>, label: String, url: String) -> Piece { match m { Some(r) => Piece::Ref(label, refs::uri(&r), false), None => Piece::Link(label, url) } }

/// Link.url_end: a bare address ended: trailing sentence punctuation (and a ) it did not open) goes back to the text
fn url_end(acc: S, u: S, out: &mut Vec<Piece>) -> S {
    // walk from the end, cutting while the char trims
    let mut keep = u.len();
    while keep > 0 {
        let c = u[keep - 1];
        let pre = &u[..keep];
        let cut = punct(c) || (c == ')' && pre.iter().filter(|&&x| x == ')').count() > pre.iter().filter(|&&x| x == '(').count());
        if cut { keep -= 1 } else { break }
    }
    let url = st(&u[..keep]); let moved: S = u[keep..].to_vec();
    if valid(&url) || refs::parse(&url).is_some() {
        text(&acc, out); out.push(piece(refs::parse(&url), url.clone(), url)); moved
    } else { let mut a = acc; a.extend_from_slice(&u); a }
}

fn bang(acc: &[char]) -> bool { acc.last() == Some(&'!') }

fn href_ok(u: &str, acc: &[char]) -> bool {
    let (u, angled) = unwrap_angle(u);
    if refs::parse(u).is_some() { return !bang(acc) }
    if valid(u) { return true }
    if bang(acc) { return false }
    if file_url_rest_ok(u, angled) || share_route(u).is_some() { return true }
    let t = target(u);
    if is_ref(&t, true) { return true }
    let decoded = refs::unpct(&t);
    let no_bad_ws = if angled { !u.contains(['\0', '\n', '\r', '\t']) } else { !u.contains(char::is_whitespace) };
    ((decoded.starts_with('/') && !decoded.starts_with("//")) || decoded.starts_with("~/"))
        && decoded.len() > 1
        && !decoded.contains('\0')
        && !decoded.contains("://")
        && no_bad_ws
}

fn lab_raw(acc: &[char], l: &[char]) -> S { let mut a = acc.to_vec(); a.push('['); a.extend_from_slice(l); a }
fn href_raw(acc: &[char], l: &[char], u: &[char]) -> S { let mut a = lab_raw(acc, l); a.push(']'); a.push('('); a.extend_from_slice(u); a }

/// Link.go: the scan over the whole text
fn scan(s: &[char]) -> Vec<Piece> {
    let mut out = Vec::new(); let mut sc = Scan::Text(vec![]);
    let mut i = 0;
    while i < s.len() {
        let c = s[i]; let t = &s[i + 1..];
        sc = match sc {
            Scan::Text(acc) => text_step(acc, &mut out, c, t),
            Scan::Url(acc, mut u) => {
                if stops(c) { let a2 = url_end(acc, u, &mut out); text_step(a2, &mut out, c, t) } else { u.push(c); Scan::Url(acc, u) }
            }
            Scan::Lab(acc, mut l) => {
                if c == ']' { Scan::Mid(acc, l) }
                else if c == '\n' || c == '[' { let a = lab_raw(&acc, &l); text_step(a, &mut out, c, t) }
                else { l.push(c); Scan::Lab(acc, l) }
            }
            Scan::Mid(acc, l) => {
                if c == '(' { Scan::Href(acc, l, vec![], 0) }
                else { let mut a = lab_raw(&acc, &l); a.push(']'); text_step(a, &mut out, c, t) }
            }
            Scan::Href(acc, l, mut u, pd) => {
                if c == ')' && pd == 0 {
                    let us = st(&u);
                    if bang(&acc) {
                        if let Some(src) = inline_img_route(&us) {
                            let mut before = acc;
                            before.pop();
                            text(&before, &mut out);
                            out.push(Piece::Img(st(&l), src));
                            Scan::Text(vec![])
                        } else if href_ok(&us, &acc) {
                            text(&acc, &mut out);
                            let label = if l.is_empty() { us.clone() } else { st(&l) };
                            let (clean_u, _) = unwrap_angle(&us);
                            out.push(piece(refs::parse(clean_u), label, target(&us))); Scan::Text(vec![])
                        } else { let mut a = href_raw(&acc, &l, &u); a.push(')'); Scan::Text(a) }
                    } else if href_ok(&us, &acc) {
                        text(&acc, &mut out);
                        let label = if l.is_empty() { us.clone() } else { st(&l) };
                        let (clean_u, _) = unwrap_angle(&us);
                        out.push(piece(refs::parse(clean_u), label, target(&us))); Scan::Text(vec![])
                    } else { let mut a = href_raw(&acc, &l, &u); a.push(')'); Scan::Text(a) }
                } else if c == '(' {
                    u.push(c); Scan::Href(acc, l, u, pd + 1)
                } else if c == ')' {
                    u.push(c); Scan::Href(acc, l, u, pd - 1)
                } else if stops(c) && !(u.first() == Some(&'<') && !u.contains(&'>') && c == ' ') {
                    let a = href_raw(&acc, &l, &u); text_step(a, &mut out, c, t)
                } else { u.push(c); Scan::Href(acc, l, u, pd) }
            }
        };
        i += 1;
    }
    match sc {
        Scan::Text(acc) => text(&acc, &mut out),
        Scan::Url(acc, u) => { let a = url_end(acc, u, &mut out); text(&a, &mut out) }
        Scan::Lab(acc, l) => text(&lab_raw(&acc, &l), &mut out),
        Scan::Mid(acc, l) => { let mut a = lab_raw(&acc, &l); a.push(']'); text(&a, &mut out) }
        Scan::Href(acc, l, u, _) => text(&href_raw(&acc, &l, &u), &mut out),
    }
    out
}

// ---- bare paths and ids ----

struct Bw { txt: S, word: S, out: Vec<Piece>, image: u8, bang: bool }

fn wrap(c: char) -> bool { matches!(c, '(' | '[' | '"' | '\'' | '*' | '<' | '`') }
fn after(c: char) -> bool { punct(c) || matches!(c, '"' | ')' | '*' | '>' | '`') }
fn idchar(c: char) -> bool { c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '~') }

fn lead(w: &[char]) -> usize { w.iter().take_while(|&&c| wrap(c)).count() }
fn trail(w: &[char]) -> usize { w.iter().rev().take_while(|&&c| after(c)).count() }

/// Link.ids.part.flush: the word as a bare ref or back to text
fn ids_part(b: &mut Bw) {
    if b.word.is_empty() { return }
    let w = st(&b.word);
    match refs::bare(&w) { Some(r) => { text(&b.txt, &mut b.out); b.txt.clear(); b.out.push(Piece::Ref(w, refs::uri(&r), true)); }, None => b.txt.extend_from_slice(&b.word) }
    b.word.clear();
}

/// Link.ids.retry with a dot: try each dot-separated part by itself
fn ids_dots(b: &mut Bw, w: &[char]) {
    b.word.clear();
    for &c in w {
        if c == '.' { ids_part(b); b.txt.push('.') } else { b.word.push(c) }
    }
    ids_part(b);
}

/// Link.ids.test / end / miss / edge: a finished word that may be a bare id
fn ids_test(b: &mut Bw, muted: bool) {
    if b.word.is_empty() { return }
    let w = std::mem::take(&mut b.word);
    if muted { b.txt.extend_from_slice(&w); return }
    if let Some(r) = refs::bare(&st(&w)) { text(&b.txt, &mut b.out); b.txt.clear(); b.out.push(Piece::Ref(st(&w), refs::uri(&r), true)); return }
    if w.contains(&'.') {
        let tr = trail(&w);
        let stem = &w[..w.len() - tr];
        if let Some(r) = refs::bare(&st(stem)) {
            text(&b.txt, &mut b.out); b.txt = w[w.len() - tr..].to_vec();
            b.out.push(Piece::Ref(st(stem), refs::uri(&r), true));
        } else { b.txt_retry(&w) }
    } else { b.txt.extend_from_slice(&w) }
}
impl Bw { fn txt_retry(&mut self, w: &[char]) { ids_dots(self, w) } }

fn ids_push(b: &mut Bw, c: char) { b.txt.push(c); b.bang = false; }

fn ids_normal(b: &mut Bw, c: char, muted: bool) {
    if idchar(c) { b.word.push(c); b.bang = false }
    else {
        ids_test(b, muted);
        b.txt.push(c);
        if b.bang && c == '[' { b.image = 1 }
        b.bang = c == '!';
    }
}

fn ids_step(b: &mut Bw, c: char, muted: bool) {
    match b.image {
        0 => ids_normal(b, c, muted),
        1 => { ids_push(b, c); b.image = if c == ']' { 2 } else { 1 } }
        2 => if c == '(' { ids_push(b, c); b.image = 3 } else { b.image = 0; ids_normal(b, c, muted) }
        n => { ids_push(b, c); b.image = if c == ')' { 0 } else { n } }
    }
}

/// Link.ids.go over one word
fn ids_go(w: &[char], b: &mut Bw, muted: bool) {
    // call starts from the state with an empty word
    for &c in w { ids_step(b, c, muted) }
    ids_test(b, muted);
}

/// Link.bare.flush / word / core / hit
fn bare_flush(b: &mut Bw) {
    if b.word.is_empty() { return }
    let w = std::mem::take(&mut b.word);
    if w.contains(&'/') || w.contains(&'.') {
        let (l, t) = (lead(&w), trail(&w));
        let n = w.len();
        let mid_len = n.saturating_sub(l).saturating_sub(t);
        let core: S = w[l.min(n)..(l.min(n) + mid_len).min(n)].to_vec();
        let cs = st(&core);
        // a path, a design file named alone, a share route, or a file:// address
        if let Some(route) = share_route(&cs) {
            let mut txt = std::mem::take(&mut b.txt); txt.extend_from_slice(&w[..l]);
            text(&txt, &mut b.out);
            b.out.push(Piece::Link(cs, route));
            b.txt = w[(l + core.len()).min(n)..].to_vec(); b.bang = false;
            return;
        }
        if is_path(&cs) || is_design(&cs) || file_url(&cs) {
            let mut txt = std::mem::take(&mut b.txt); txt.extend_from_slice(&w[..l]);
            text(&txt, &mut b.out);
            let cs = st(&core); b.out.push(Piece::Link(cs.clone(), cs));
            b.txt = w[(l + core.len()).min(n)..].to_vec(); b.bang = false;
            return;
        }
    }
    let muted = st(&w).contains("://") && b.image == 0 && !st(&w).contains("![");
    ids_go(&w, b, muted);
}

fn bare_text(s: &str) -> Vec<Piece> {
    if !(s.contains('/') || s.contains('-') || s.split_whitespace().any(|w| is_design(w.trim_matches(|c: char| wrap(c) || after(c))))) { return vec![Piece::Text(s.to_string())] }
    let mut b = Bw { txt: vec![], word: vec![], out: vec![], image: 0, bang: false };
    for c in s.chars() {
        if c.is_ascii_whitespace() || c == '\u{b}' {
            bare_flush(&mut b);
            b.txt.push(c); if b.image == 2 { b.image = 0 } b.bang = false;
        } else { b.word.push(c) }
    }
    bare_flush(&mut b);
    text(&b.txt, &mut b.out);
    b.out
}

/// Link.pieces: text as runs of plain text and links, in order
pub fn pieces(s: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    for p in scan(&sv(s)) { match p { Piece::Text(t) => out.extend(bare_text(&t)), o => out.push(o) } }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(s: &str) -> Vec<Piece> { pieces(s) }
    #[test] fn urls_trim_sentence_punctuation() {
        assert_eq!(t("see https://a.b/c, ok"), vec![Piece::Text("see ".into()), Piece::Link("https://a.b/c".into(), "https://a.b/c".into()), Piece::Text(", ok".into())]);
    }
    #[test] fn markdown_links() { assert_eq!(t("[x](https://a.b)"), vec![Piece::Link("x".into(), "https://a.b".into())]); assert_eq!(t("![x](a.png)"), vec![Piece::Text("![x](a.png)".into())]); }
    #[test] fn paths() { assert_eq!(t("open src/main.rs now"), vec![Piece::Text("open ".into()), Piece::Link("src/main.rs".into(), "src/main.rs".into()), Piece::Text(" now".into())]); }
    #[test] fn design_files_named_alone_and_file_addresses_are_links() {
        assert_eq!(t("see main.kicad_sch now"), vec![Piece::Text("see ".into()), Piece::Link("main.kicad_sch".into(), "main.kicad_sch".into()), Piece::Text(" now".into())]);
        assert_eq!(t("(case.STEP)."), vec![Piece::Text("(".into()), Piece::Link("case.STEP".into(), "case.STEP".into()), Piece::Text(").".into())]);
        assert_eq!(t("open file:///home/h/a%20b.kicad_pcb"), vec![Piece::Text("open ".into()), Piece::Link("file:///home/h/a%20b.kicad_pcb".into(), "file:///home/h/a%20b.kicad_pcb".into())]);
        assert_eq!(t("[board](file:///w/a.kicad_pcb)"), vec![Piece::Link("board".into(), "/w/a.kicad_pcb".into())]);
        assert_eq!(t("[POWER_TEST.md](file:///w/My%20Project/.backplane/worktrees/power-test/docs/POWER_TEST.md)"), vec![Piece::Link("POWER_TEST.md".into(), "/w/My Project/.backplane/worktrees/power-test/docs/POWER_TEST.md".into())]);
        assert_eq!(t("[My Doc](file:///w/My%20Doc%20(Final).pdf)"), vec![Piece::Link("My Doc".into(), "/w/My Doc (Final).pdf".into())]);
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(t(&format!("[POWER_TEST.md](/s/{tok}/POWER_TEST.md)")), vec![Piece::Link("POWER_TEST.md".into(), format!("/s/{tok}/POWER_TEST.md"))]);
        assert_eq!(t(&format!("[My Doc](/s/{tok}/My%20Doc.md)")), vec![Piece::Link("My Doc".into(), format!("/s/{tok}/My%20Doc.md"))]);
        assert_eq!(t(&format!("get /s/{tok}/My%20Doc.md.")), vec![Piece::Text("get ".into()), Piece::Link(format!("/s/{tok}/My%20Doc.md"), format!("/s/{tok}/My%20Doc.md")), Piece::Text(".".into())]);
        for plain in ["version 1.2 done", "e.g. this", "a .kicad_pcb file", "x.rs alone"] { assert!(t(plain).iter().all(|p| matches!(p, Piece::Text(_))), "{plain}: {:?}", t(plain)); }
    }
    #[test] fn bare_ids() { assert!(matches!(t("see t1700000000-1.")[1], Piece::Ref(..))); }
    #[test] fn filter_file_links_strips_relative_but_keeps_absolute_and_share_links() {
        for abs in [
            "/home/user/proj/mech/case_top.stl",
            "~/proj/docs/GUIDE.md:12",
            "file:///home/user/proj/dist/EMAIL_DRAFT.md",
            "C:\\work\\proj\\mech\\case.step",
            "/s/0123456789abcdef0123456789abcdef0123456789abcdef/bundle.zip",
            "backplane://thread/t1",
        ] {
            assert!(is_abs_or_share_href(abs), "expected abs/share: {abs}");
        }
        for rel in [
            "mech/case_top.stl",
            "docs/PLACEMENT_GUIDE.md",
            "dist/EMAIL_DRAFT.md",
            "./a.md",
            "../b.rs",
            "main.kicad_sch",
        ] {
            assert!(!is_abs_or_share_href(rel), "expected relative: {rel}");
        }
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        let md_text = format!(
            "Code `mech/case_top.stl` and `docs/PLACEMENT_GUIDE.md` and `dist/EMAIL_DRAFT.md`, bare mech/case_base.stl, [Guide](docs/PLACEMENT_GUIDE.md), abs `/home/user/proj/mech/case_top.stl`, home ~/proj/docs/GUIDE.md, [Draft](file:///home/user/proj/dist/EMAIL_DRAFT.md), [Zip](/s/{tok}/f.zip), [Th](backplane://thread/t1), [Web](https://example.com)."
        );
        let mut nodes = crate::nodes_json(&crate::render(&md_text));
        filter_file_links(&mut nodes, &|_| false);
        let s = serde_json::to_string(&nodes).unwrap();
        // Relative inline code unwraps to plain <code> with copy="path", no <a> wrapper
        assert!(s.contains(r#"{"tag":"code","kids":[{"text":"mech/case_top.stl"}],"copy":"path"}"#), "{s}");
        assert!(s.contains(r#"{"tag":"code","kids":[{"text":"docs/PLACEMENT_GUIDE.md"}],"copy":"path"}"#), "{s}");
        assert!(s.contains(r#"{"tag":"code","kids":[{"text":"dist/EMAIL_DRAFT.md"}],"copy":"path"}"#), "{s}");
        assert!(!s.contains(r#""href":"mech/case_top.stl""#), "{s}");
        assert!(!s.contains(r#""href":"mech/case_base.stl""#), "{s}");
        assert!(!s.contains(r#""href":"docs/PLACEMENT_GUIDE.md""#), "{s}");
        assert!(!s.contains(r#""href":"dist/EMAIL_DRAFT.md""#), "{s}");
        // Absolute, ~/, file://, /s/, backplane://, and https:// links remain clickable
        assert!(s.contains(r#""href":"/home/user/proj/mech/case_top.stl","file":true"#), "{s}");
        assert!(s.contains(r#""href":"~/proj/docs/GUIDE.md","file":true"#), "{s}");
        assert!(s.contains(r#""href":"/home/user/proj/dist/EMAIL_DRAFT.md","file":true"#), "{s}");
        assert!(s.contains(&format!(r#""href":"/s/{tok}/f.zip","file":true"#)), "{s}");
        assert!(s.contains(r#""ref":"backplane://thread/t1""#), "{s}");
        assert!(s.contains(r#""href":"https://example.com","file":false"#), "{s}");
    }
    #[test] fn inline_share_and_blob_images_emit_img_nodes_and_survive_filter() {
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(t(&format!("![diagram](/s/{tok}/foo.png)")), vec![Piece::Img("diagram".into(), format!("/s/{tok}/foo.png"))]);
        assert_eq!(t(&format!("![pic](/s/{tok}/my%20pic.png?inline=1)")), vec![Piece::Img("pic".into(), format!("/s/{tok}/my%20pic.png"))]);
        assert_eq!(t("![b](/blob/abc123)"), vec![Piece::Img("b".into(), "/blob/abc123".into())]);
        assert_eq!(t("![bad](/blob/../secret)"), vec![Piece::Text("![bad](/blob/../secret)".into())]);
        let md_text = format!("See ![chart](/s/{tok}/chart.png).");
        let mut nodes = crate::nodes_json(&crate::render(&md_text));
        filter_file_links(&mut nodes, &|_| false);
        let s = serde_json::to_string(&nodes).unwrap();
        assert!(s.contains(&format!(r#"{{"tag":"img","kids":[],"src":"/s/{tok}/chart.png","alt":"chart"}}"#)), "{s}");
    }

    static REL_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn rel_exists_in_roots_cached_swr_refreshes_in_background() {
        let _lock = REL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_rel_cache_for_test();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bp-md-swr-test-{}-{nonce}", std::process::id()));
        let sub = dir.join("boards").join("b1");
        std::fs::create_dir_all(&sub).unwrap();
        let a_file = dir.join("a.txt");
        let m_file = dir.join("missing.txt");
        let sch_file = sub.join("main.kicad_sch");
        std::fs::write(&a_file, "ok").unwrap();
        std::fs::write(&sch_file, "(kicad_sch)").unwrap();

        let root_str = dir.to_string_lossy().to_string();
        let roots = [root_str.as_str()];
        let short_ttl = std::time::Duration::from_millis(5);

        // 1. Cold lookups resolve accurately (including bare design file via per-root index)
        assert!(rel_exists_in_roots_cached_with_ttl(&roots, "a.txt", short_ttl));
        assert!(!rel_exists_in_roots_cached_with_ttl(&roots, "missing.txt", short_ttl));
        assert!(rel_exists_in_roots_cached_with_ttl(&roots, "main.kicad_sch", short_ttl));
        assert!(!rel_exists_in_roots_cached_with_ttl(&roots, "absent.step", short_ttl));

        // 2. Mutate filesystem: remove a.txt, create missing.txt
        std::fs::remove_file(&a_file).unwrap();
        std::fs::write(&m_file, "now-here").unwrap();

        // Within long TTL, cached values are served without disk I/O
        assert!(rel_exists_in_roots_cached_with_ttl(&roots, "a.txt", std::time::Duration::from_secs(30)));
        assert!(!rel_exists_in_roots_cached_with_ttl(&roots, "missing.txt", std::time::Duration::from_secs(30)));

        // 3. Wait past short TTL: first call returns stale value immediately and triggers SWR refresh
        std::thread::sleep(std::time::Duration::from_millis(12));
        assert!(rel_exists_in_roots_cached_with_ttl(&roots, "a.txt", short_ttl), "stale hit returns prior value immediately");
        assert!(!rel_exists_in_roots_cached_with_ttl(&roots, "missing.txt", short_ttl), "stale hit returns prior value immediately");

        // 4. Background worker updates the cache shortly after
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut refreshed = false;
        while std::time::Instant::now() < deadline {
            let a_now = rel_exists_in_roots_cached_with_ttl(&roots, "a.txt", std::time::Duration::from_secs(30));
            let m_now = rel_exists_in_roots_cached_with_ttl(&roots, "missing.txt", std::time::Duration::from_secs(30));
            if !a_now && m_now {
                refreshed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refreshed, "SWR background worker must refresh stale entries");
    }

    #[test]
    fn rel_cache_version_bumps_only_on_actual_disk_change() {
        let _lock = REL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_rel_cache_for_test();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bp-md-ver-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a_file = dir.join("keep.rs");
        let b_file = dir.join("later.rs");
        std::fs::write(&a_file, "fn main() {}").unwrap();

        let root_str = dir.to_string_lossy().to_string();
        let roots = [root_str.as_str()];
        let roots_owned = vec![root_str.clone()];
        let hrefs = vec!["keep.rs".to_string(), "later.rs".to_string()];
        let short_ttl = std::time::Duration::from_millis(5);

        assert!(rel_exists_in_roots_cached_with_ttl(&roots, "keep.rs", short_ttl));
        assert!(!rel_exists_in_roots_cached_with_ttl(&roots, "later.rs", short_ttl));

        // 1. Poke after TTL with no disk changes: background refresh completes without bumping version.
        let v0 = rel_cache_version();
        std::thread::sleep(std::time::Duration::from_millis(12));
        poke_rel_cache_with_ttl(&roots_owned, &hrefs, short_ttl);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(rel_cache_version(), v0, "unchanged files must NOT bump rel_cache_version");

        // 2. Create later.rs and poke after TTL: background refresh detects change and bumps version.
        std::fs::write(&b_file, "pub fn x() {}").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(12));
        poke_rel_cache_with_ttl(&roots_owned, &hrefs, short_ttl);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut bumped = false;
        while std::time::Instant::now() < deadline {
            if rel_cache_version() > v0 {
                bumped = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(bumped, "creating a watched file must bump rel_cache_version");
        assert!(rel_exists_in_roots_cached_with_ttl(&roots, "later.rs", std::time::Duration::from_secs(30)));

        // 3. Remove keep.rs and poke after TTL: version bumps again.
        let v1 = rel_cache_version();
        std::fs::remove_file(&a_file).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(12));
        poke_rel_cache_with_ttl(&roots_owned, &hrefs, short_ttl);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut bumped2 = false;
        while std::time::Instant::now() < deadline {
            if rel_cache_version() > v1 {
                bumped2 = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(bumped2, "deleting a watched file must bump rel_cache_version");
    }

    #[test]
    fn nonblocking_rel_guard_cold_miss_and_bench() {
        let _lock = REL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_rel_cache_for_test();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bp-md-nb-test-{}-{nonce}", std::process::id()));
        for i in 0..25 {
            let sub = dir.join(format!("sub_{i:02}/nested/leaf"));
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join("f.txt"), "x").unwrap();
        }
        let board_dir = dir.join("boards/amp");
        std::fs::create_dir_all(&board_dir).unwrap();
        std::fs::write(board_dir.join("amp.kicad_pcb"), "(kicad_pcb)").unwrap();
        let root_str = dir.to_string_lossy().to_string();
        let roots = [root_str.as_str()];

        // Measure synchronous cold walk baseline
        let t_sync = std::time::Instant::now();
        assert!(rel_exists_in_roots_cached(&roots, "amp.kicad_pcb"));
        let sync_us = t_sync.elapsed().as_micros() as f64;

        // Clear cache and measure NonblockingRelGuard cold miss
        clear_rel_cache_for_test();
        let v0 = rel_cache_version();
        let fired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fired2 = std::sync::Arc::clone(&fired);
        let t_nb = std::time::Instant::now();
        let cold = {
            let _g = NonblockingRelGuard::enter_with(std::sync::Arc::new(move || {
                fired2.store(true, std::sync::atomic::Ordering::SeqCst);
            }));
            rel_exists_in_roots_cached(&roots, "amp.kicad_pcb")
        };
        let nb_us = t_nb.elapsed().as_micros() as f64;
        assert!(!cold, "cold miss under NonblockingRelGuard must return false immediately");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !fired.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "background rel warm never fired callback");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(rel_cache_version() > v0, "finding file in background must bump rel_cache_version");
        assert!(rel_exists_in_roots_cached(&roots, "amp.kicad_pcb"));

        eprintln!(
            "PERF_REL_COLD_MISS (25 subdirs + nested kicad_pcb): sync_walk={sync_us:.1}us -> nonblocking_miss={nb_us:.1}us ({:.1}x)",
            sync_us / nb_us.max(0.1)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
