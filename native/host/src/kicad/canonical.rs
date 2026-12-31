//! Design files live once, in the project's main checkout (docs/git.md, "Design files on main"):
//! KiCad documents, libraries, 3D models, mech/, mfg/ and fab files (`is_design`). A hardware
//! thread works there for them and in its own worktree for code (agents/design.rs). A design path
//! named from inside a worktree (`<main>/.backplane/worktrees/<name>/…`) resolves to the main
//! checkout's copy, for the IPC route and the direct-file tools alike; code paths are left alone.
//! The hub commits design files straight to main (`commit_design`), so a thread's code branch
//! never carries board changes, and one writer at a time holds each board or schematic (`doc_lock`).
use super::{kserve, project::{self, Files}};

const MARK: &str = "/.backplane/worktrees/";

fn dir_of(p: &str) -> &str { p.rsplit_once('/').map_or("", |x| x.0) }
fn under(p: &str, dir: &str) -> bool { !dir.is_empty() && p.starts_with(&format!("{dir}/")) }

/// `<main>/.backplane/worktrees/<name>/<rest>` split as (main, rest); None outside a worktree.
pub fn split_worktree(p: &str) -> Option<(String, String)> { split_worktree_in(p, cfg!(windows)) }
fn split_worktree_in(p: &str, windows: bool) -> Option<(String, String)> {
    // on Windows a worktree's path may come with "\\" (a folder read back from the system): found in either spelling, the parts kept as given
    let q = if windows { p.replace('\\', "/") } else { p.to_string() };
    let i = q.find(MARK)?; let (main, after) = (&p[..i], &p[i + MARK.len()..]);
    let rest = after.split_once(|c| c == '/' || (windows && c == '\\')).map_or("", |x| x.1);
    Some((main.to_string(), rest.to_string()))
}
/// A path's main-folder equivalent: a worktree path with the `worktrees/<name>` step removed.
pub fn main_of(p: &str) -> String { main_of_in(p, cfg!(windows)) }
/// `main_of` with the platform given (the Windows spelling is tested on every platform). On Windows the remainder is written with the
/// separator the main folder's own spelling uses: `E:\p\.backplane\worktrees\w\boards\b.kicad_pro` is `E:\p\boards\b.kicad_pro`, never
/// `E:\p/boards\b.kicad_pro` (Windows QA F2, 0.17: the embedded KiCad's project read back mixed, and every path compared against it had to
/// guess). A path given in one spelling comes back in that spelling.
fn main_of_in(p: &str, windows: bool) -> String {
    match split_worktree_in(p, windows) {
        Some((m, r)) if !r.is_empty() => {
            if !windows { return format!("{m}/{r}") }
            let sep = if m.contains('\\') && !m.contains('/') { '\\' } else { '/' };
            let r = r.replace(if sep == '\\' { '/' } else { '\\' }, &sep.to_string());
            format!("{m}{sep}{r}")
        }
        Some((m, _)) => m,
        None => p.to_string(),
    }
}
/// The canonical files a working folder's KiCad work belongs to: the main folder's, always.
pub fn for_cwd(cwd: &str) -> Files { project::read(&main_of(cwd)) }

/// Is `mapped` (a main-folder path) the canonical document, or in the canonical document's
/// folder (a referenced sheet, a `<file>.backplane.json` companion), for some project root
/// between `main` and the path itself? A project may sit below the repository root, so each
/// ancestor is tried as the project root the way `project::read` defines it.
fn is_canonical(main: &str, mapped: &str) -> bool {
    let mut roots = vec![main.to_string()];
    let mut cur = main.to_string();
    for seg in mapped[main.len()..].trim_start_matches('/').split('/').filter(|s| !s.is_empty()) {
        cur = format!("{cur}/{seg}"); roots.push(dir_of(&cur).to_string());
    }
    roots.dedup();
    roots.iter().any(|r| {
        let f = project::read(r);
        !f.pro.is_empty() && ([f.pro.as_str(), f.pcb.as_str(), f.sch.as_str()].contains(&mapped)
            || under(mapped, dir_of(&f.pro)) || under(mapped, dir_of(&f.pcb)) || under(mapped, dir_of(&f.sch)))
    })
}
/// Resolve a requested KiCad path: canonical twins named from a worktree land on main's copy.
pub fn route(requested: &str) -> String {
    routed_in(requested, cfg!(windows)).map_or_else(|| requested.to_string(), |(_, mapped)| mapped)
}
/// The main checkout and its path, only when this request routes there.
fn routed_in(requested: &str, windows: bool) -> Option<(String, String)> {
    let (main, rest) = split_worktree_in(requested, windows)?;
    let mapped = main_of_in(requested, windows);
    (mapped != requested && ((is_design(&rest) && hardware_cached(&main)) || is_canonical(&main, &mapped))).then_some((main, mapped))
}
/// main_of inserts the main folder's separator. The file tools take a relative path
/// with forward slashes. Only convert a suffix introduced by a Windows separator.
fn direct_rel(suffix: &str) -> String {
    if let Some(rel) = suffix.strip_prefix('\\') { return rel.replace('\\', "/") }
    suffix.trim_start_matches('/').to_string()
}
/// Direct-file tools work root+relative: (root, relative) to act on, routed the same way.
pub fn direct(root: &str, rel: &str) -> (String, String) { direct_in(root, rel, cfg!(windows)) }
fn direct_in(root: &str, rel: &str, windows: bool) -> (String, String) {
    let abs = if rel.starts_with('/') { rel.to_string() } else { format!("{root}/{rel}") };
    let Some((main, routed)) = routed_in(&abs, windows) else { return (root.to_string(), rel.to_string()) };
    // Files must still refuse a backslash in the caller's path. Altium uses the routed
    // root independently of the Files path check.
    if !crate::files::fm::files_safe(rel) { return (main, rel.to_string()) }
    if windows {
        // Only the stored folder can supply Windows separators. Join the original file
        // name once, even when the worktree folder already ends in a separator.
        if let Some((_, dir)) = split_worktree_in(root, true) {
            return (main, crate::files::fm::join(dir.replace('\\', "/").trim_matches('/'), rel))
        }
    }
    // Unix, or a worktree named in the relative path itself: keep the mapped suffix.
    let path = direct_rel(&routed[main.len()..]);
    (main, path)
}
/// Is this relative path a canonical document (or its companion) of `root`'s project?
pub fn is_canonical_rel(root: &str, rel: &str) -> bool {
    let abs = main_of(&format!("{root}/{rel}"));
    let f = for_cwd(root);
    [f.pro.as_str(), f.pcb.as_str(), f.sch.as_str()].iter().any(|c| !c.is_empty() && (abs == *c || abs == format!("{c}.backplane.json")))
        || route(&format!("{root}/{rel}")) != format!("{root}/{rel}")
}
/// The project root and canonical files that own a `.kicad_pro`: the shallowest ancestor whose
/// own reading (`.backplane.json` at that root included) names this project.
pub fn for_pro(pro: &str) -> (String, Files) {
    let mut parts: Vec<&str> = pro.split('/').collect();
    parts.pop();
    for n in 1..=parts.len() {
        let root = parts[..n].join("/");
        let root = if root.is_empty() { "/".to_string() } else { root };
        let f = project::read(&root);
        if f.pro == pro { return (root, f) }
    }
    (dir_of(pro).to_string(), project::read(dir_of(pro)))
}
/// Design files: what a hardware thread edits in the main checkout and the hub commits straight
/// to main (KiCad documents, libraries and their tables, 3D models, mech/ and mfg/, fab files,
/// `.backplane.json` companions). Everything else is code and goes through the thread's worktree.
/// KiCad's own scratch (backups, locks, autosaves, the footprint cache) is neither.
pub fn is_design(rel: &str) -> bool {
    let p = rel.trim_start_matches("./"); let low = p.to_ascii_lowercase();
    if is_scratch(&low) { return false }
    let name = low.rsplit('/').next().unwrap_or(&low);
    let segs: Vec<&str> = low.split('/').collect();
    let dirs = &segs[..segs.len().saturating_sub(1)];
    DESIGN_EXT.iter().any(|x| name.ends_with(x)) || matches!(name, "fp-lib-table" | "sym-lib-table" | "design-rules")
        || name.ends_with(".fab.json") || name.ends_with(".backplane.json") && name != ".backplane.json"
        || dirs.iter().any(|d| *d == "mech" || *d == "mfg" || d.ends_with(".pretty") || d.ends_with(".3dshapes"))
}
const DESIGN_EXT: &[&str] = &[".kicad_pcb", ".kicad_sch", ".kicad_pro", ".kicad_prl", ".kicad_sym", ".kicad_mod", ".kicad_dru", ".kicad_wks", ".kicad_mbsch", ".kicad_mbasm", ".step", ".stp", ".stpx", ".stpz", ".stepz", ".step.gz", ".stp.gz", ".osd", ".sc", ".solidcraft", ".iges", ".igs", ".stl", ".3mf", ".obj", ".glb", ".wrl", ".fcstd",
    ".prjpcb", ".pcbdoc", ".schdoc", ".schlib", ".pcblib", ".intlib", ".outjob", ".prjpcbstructure"]; // Altium's project, documents and libraries
fn is_scratch(low: &str) -> bool { (low.starts_with("history/") || low.contains("/history/")) && (low.ends_with(".zip") || low.contains(".schdoc") || low.contains(".pcbdoc") || low.contains(".prjpcb")) || low.contains("__previews/") || low.ends_with(".schdocpreview") || low.ends_with(".pcbdocpreview") || low.contains("-backups/") || low.ends_with(".lck") || low.ends_with("fp-info-cache") || low.contains("_autosave-") || low.contains("/.backplane/") || low.starts_with(".backplane/") }
/// The documents one writer at a time holds: boards and schematics.
pub fn is_document(p: &str) -> bool { p.ends_with(".kicad_pcb") || p.ends_with(".kicad_sch") || { let l = p.to_ascii_lowercase(); l.ends_with(".pcbdoc") || l.ends_with(".schdoc") } }

/// Hardware: a project with KiCad files (a `.kicad_pro` up to four folders down, or a board or
/// schematic in its root). Such a project's threads work in the main checkout.
pub fn hardware(root: &str) -> bool {
    #[cfg(test)] crate::files::reach::tests::held_in(root);
    !project::found(std::path::Path::new(root)).is_empty() || !project::altium_found(std::path::Path::new(root)).is_empty()
        || std::fs::read_dir(root).map(|d| d.flatten().any(|e| { let n = e.file_name().to_string_lossy().into_owned(); n.ends_with(".kicad_pcb") || n.ends_with(".kicad_sch") || is_document(&n) })).unwrap_or(false)
}
static HW: std::sync::OnceLock<std::sync::RwLock<std::collections::HashMap<String, (std::time::Instant, bool)>>> = std::sync::OnceLock::new();
static HW_INFLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
/// `hardware`, remembered for ten seconds (the viewer asks on every page it builds).
/// Once warm, stale entries refresh off-thread when a Tokio runtime is active so `present.unified`
/// never stalls on synchronous directory walks.
pub fn hardware_cached(root: &str) -> bool {
    let m = HW.get_or_init(Default::default);
    if let Some((at, v)) = m.read().unwrap_or_else(|e| e.into_inner()).get(root).copied() {
        if at.elapsed() < std::time::Duration::from_secs(10) {
            return v;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let inf = HW_INFLIGHT.get_or_init(Default::default);
            if inf.lock().unwrap_or_else(|e| e.into_inner()).insert(root.to_string()) {
                let r = root.to_string();
                handle.spawn_blocking(move || {
                    let fresh = hardware(&r);
                    HW.get_or_init(Default::default).write().unwrap_or_else(|e| e.into_inner()).insert(r.clone(), (std::time::Instant::now(), fresh));
                    HW_INFLIGHT.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).remove(&r);
                });
            }
            return v;
        }
    }
    if crate::present::sections::is_nonblocking_hw() {
        let inf = HW_INFLIGHT.get_or_init(Default::default);
        if inf.lock().unwrap_or_else(|e| e.into_inner()).insert(root.to_string()) {
            let r = root.to_string();
            let work = move || {
                let fresh = hardware(&r);
                HW.get_or_init(Default::default).write().unwrap_or_else(|e| e.into_inner()).insert(r.clone(), (std::time::Instant::now(), fresh));
                HW_INFLIGHT.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).remove(&r);
            };
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(work);
            } else {
                std::thread::spawn(work);
            }
        }
        return false;
    }
    let v = hardware(root);
    m.write().unwrap_or_else(|e| e.into_inner()).insert(root.to_string(), (std::time::Instant::now(), v));
    v
}
/// Where a thread's design is shown and opened: the main checkout for a hardware project, even
/// when `root` is the thread's code worktree; any other folder as it is.
pub fn design_root(root: &str) -> String {
    #[cfg(test)] crate::files::reach::tests::held(root);
    let m = main_of(root);
    if m != root && hardware_cached(&m) { m } else { root.to_string() }
}

/// One file, however it is named: the path with every symlink resolved (macOS's `/var` is `/private/var`; a symlinked home, a
/// project folder linked elsewhere), or, for a file not there yet, its deepest existing ancestor resolved and the remaining segments as given; else the path as given.
/// Locks and "the same document" compare this, so two spellings of one board are never two documents.
pub fn same_file(p: &str) -> String {
    let path = std::path::Path::new(p);
    let real = if let Ok(c) = path.canonicalize() {
        c.to_string_lossy().into_owned()
    } else {
        let mut tail: Vec<std::ffi::OsString> = Vec::new();
        let mut cur = path;
        let mut resolved = None;
        while let (Some(parent), Some(name)) = (cur.parent(), cur.file_name()) {
            tail.push(name.to_os_string());
            if !parent.as_os_str().is_empty() {
                if let Ok(mut base) = parent.canonicalize() {
                    for seg in tail.iter().rev() {
                        base.push(seg);
                    }
                    resolved = Some(base.to_string_lossy().into_owned());
                    break;
                }
            }
            cur = parent;
        }
        resolved.unwrap_or_else(|| p.to_string())
    };
    if cfg!(windows) { windows_key(&real) } else { real }
}
/// The folder a design's file is in, as its name says it; anything else is taken for a folder itself. No look at the disk.
pub fn folder_of(p: &str) -> &str {
    if [".kicad_pro", ".kicad_pcb", ".kicad_sch"].iter().any(|x| p.ends_with(x)) { std::path::Path::new(p).parent().and_then(|d| d.to_str()).unwrap_or(p) } else { p }
}
/// The names `name_of` and `exact_name` found, by the path asked.
#[derive(Default)]
struct Name { real: Option<String>, at: Option<std::time::Instant>, asking: Option<std::time::Instant> }
type Names = std::collections::HashMap<String, Name>;
static NAMES: std::sync::Mutex<Option<Names>> = std::sync::Mutex::new(None);
static NAMED: std::sync::Condvar = std::sync::Condvar::new();
fn names() -> std::sync::MutexGuard<'static, Option<Names>> { NAMES.lock().unwrap_or_else(|e| e.into_inner()) }
/// How long a name counts as today's.
const NAME_FRESH: std::time::Duration = std::time::Duration::from_secs(2);
/// `same_file` for looking something up under a file's name (an open KiCad, its unsaved state): asked every second for each open board, often by a hub worker, so it
/// waits a quarter of a second at most. A name older than two seconds is looked for anew on a thread of its own, one look at a time for a path, and waited for from
/// that look's beginning: where the disk answers this is `same_file`, and while a drive is away it costs that wait once. Past it the last name found is the
/// answer, or the path itself where none ever was: whoever goes on to write calls `exact_name` first (embed.rs `known_name`).
/// A lock's name is `same_file` itself: two writers must never have two names.
pub fn name_of(p: &str) -> String {
    let mut all = names();
    let now = std::time::Instant::now();
    let m = all.get_or_insert_with(Default::default);
    if m.len() > 4096 && !m.contains_key(p) { m.retain(|_, n| n.asking.is_some() || n.at.is_some_and(|t| now.duration_since(t).as_secs() < 3600)) }
    let n = m.entry(p.to_string()).or_default();
    if n.asking.is_none() && n.at.is_none_or(|t| now.duration_since(t) > NAME_FRESH) {
        n.asking = Some(now);
        drop(all); // (a thread that cannot start drops `end`, which takes the lock)
        let mut end = Asked(p.to_string(), None);
        let _ = std::thread::Builder::new().name("file-name".into()).stack_size(256 << 10).spawn(move || { end.1 = Some(looked(&end.0)); drop(end); });
        all = names();
    }
    loop {
        let Some(n) = all.as_ref().and_then(|m| m.get(p)) else { return p.to_string() };
        let left = n.asking.and_then(|t| crate::files::reach::GLANCE.checked_sub(t.elapsed())).filter(|d| !d.is_zero());
        let Some(left) = left else { return n.real.clone().unwrap_or_else(|| p.to_string()) };
        all = NAMED.wait_timeout(all, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}
/// The name of `p` as the disk has it now, however long that takes, and from now on what `name_of` falls back on: on a thread that may wait.
pub fn exact_name(p: &str) -> String {
    let real = looked(p);
    let mut all = names(); let n = all.get_or_insert_with(Default::default).entry(p.to_string()).or_default();
    n.real = Some(real.clone()); n.at = Some(std::time::Instant::now());
    real
}
fn looked(p: &str) -> String { #[cfg(test)] crate::files::reach::tests::held_in(p); same_file(p) }
/// The end of `name_of`'s look, however it ends.
struct Asked(String, Option<String>);
impl Drop for Asked {
    fn drop(&mut self) {
        if let Some(n) = names().get_or_insert_with(Default::default).get_mut(&self.0) { n.asking = None; n.at = Some(std::time::Instant::now()); if self.1.is_some() { n.real = self.1.take() } }
        NAMED.notify_all();
    }
}
/// Windows: the spelling every comparison of one document shares. canonicalize answers `\\?\C:\...` (and `\\?\UNC\srv\...`) with the folders' real names, while a
/// path as KiCad, a tool or the registry gave it has `\` or `/`, an 8.3 name, a drive letter in either case, and git's top-level has `/`: `C:/Users/me/p`.
/// So the prefix goes, the separators are `/`, and the drive letter is upper case.
pub fn windows_key(p: &str) -> String {
    let p = if let Some(r) = p.strip_prefix(r"\\?\UNC\") { format!(r"\\{r}") } else { p.strip_prefix(r"\\?\").unwrap_or(p).to_string() };
    let mut k = p.replace('\\', "/");
    if k.as_bytes().get(1) == Some(&b':') { k[..1].make_ascii_uppercase() }
    k
}

/// The named lock of one board or schematic: `kicad-<stem>-<pcb|sch>-<digest8>` (64 at most), of the file itself (`same_file`):
/// two spellings of one board are one lock, so they can never let two writers in.
pub fn doc_lock(doc: &str) -> String {
    let doc = &same_file(doc);
    let file = doc.rsplit('/').next().unwrap_or("board");
    let (stem, kind) = file.rsplit_once('.').map_or((file, "doc"), |(s, x)| (s, x.strip_prefix("kicad_").unwrap_or(x)));
    // an Altium board or sheet takes the same lock names as KiCad's (one writer per document either way)
    let kind = match kind.to_ascii_lowercase().as_str() { "pcbdoc" => "pcb", "schdoc" => "sch", _ => kind };
    let stem: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).take(40).collect();
    format!("kicad-{stem}-{kind}-{}", &kserve::digest(doc)[..8]).chars().take(64).collect()
}
/// The document a KiCad request writes: a board or schematic itself, else (a `.kicad_pro`) its
/// project's board, else its schematic.
pub fn doc_of(path: &str) -> String {
    if is_document(path) { return path.to_string() }
    let f = if path.ends_with(".kicad_pro") { let (_, f) = for_pro(path); f } else { Files::default() };
    if !f.pcb.is_empty() { f.pcb } else { f.sch }
}
/// Is this lock one of a KiCad document's?
pub fn is_doc_lock(name: &str) -> bool { name.starts_with("kicad-") && (name.contains("-pcb-") || name.contains("-sch-")) }
/// Why a write to `doc` is refused, naming the holder; None when `caller` holds its lock.
/// Nothing blocks: the caller is told who holds the document and queues with `lock_acquire`,
/// whose grant message wakes it; meanwhile it reads only (reads need no lock).
pub fn write_blocked(lock: &crate::agents::lockrec::Lock, caller: &str, name: &str, doc: &str) -> Option<String> {
    match &lock.holder {
        Some(h) if h.id == caller && lock.ready => None,
        Some(h) if h.id == caller => Some(format!("lock {name} for {doc} is yours but its grant is not ready yet; end your turn and its grant message wakes you")),
        Some(h) => Some(format!("{doc} is being edited by {} (lock {name}). One writer at a time: read only for now and say so, or lock_acquire {name} to queue and end your turn; its grant wakes you when the document is yours.", if h.thread.is_empty() { h.id.as_str() } else { h.thread.as_str() })),
        None => Some(format!("writes to {doc} hold its lock first (one writer at a time): lock_acquire {name}, edit and save; it is released when your turn ends.")),
    }
}

/// Idle holders of document locks, first seen idle at: freed after IDLE_GRACE (locks.rs's tick).
static IDLE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> = std::sync::OnceLock::new();
pub const IDLE_GRACE: u64 = 45;
/// A document lock's holder seen idle (true) or busy (false) at `now`: true once it has been idle
/// for IDLE_GRACE, so a grant that has not started its turn yet keeps the document.
pub fn idle_long(name: &str, holder: &str, idle: bool, now: u64) -> bool {
    let m = IDLE.get_or_init(Default::default); let mut m = m.lock().unwrap(); let k = format!("{name}\0{holder}");
    if !idle { m.remove(&k); return false }
    let since = *m.entry(k.clone()).or_insert(now);
    if now >= since + IDLE_GRACE { m.remove(&k); true } else { false }
}

/// Tests: the holder was first seen idle at `at`.
#[cfg(test)] pub fn idle_seen(name: &str, holder: &str, at: u64) { IDLE.get_or_init(Default::default).lock().unwrap().insert(format!("{name}\0{holder}"), at); }
struct DirtyDesign {
    /// Deduplicated repo-relative design paths (in git status order), including `AD` for `off_branch`.
    files: Vec<String>,
    /// Subset of `files` that are genuinely untracked (`??` only, absent from the index).
    untracked: Vec<String>,
    /// Subset of `files` that are `AD` (staged new, then deleted from disk).
    added_deleted: std::collections::HashSet<String>,
    /// Subset of `files` that are ` D` (deleted from work tree, unchanged vs HEAD in index — may be a deleted intent-to-add).
    worktree_deleted: std::collections::HashSet<String>,
    /// Subset of `files` staged as deleted (`D `) while still present on disk (`git rm --cached`).
    staged_untracked: std::collections::HashSet<String>,
    /// Subset of `files` where both index and work-tree columns changed (`MM`, `TT`, etc.) and may match `HEAD`.
    check_wt_vs_head: std::collections::HashSet<String>,
    /// Subset of `files` with unmerged conflict stages in the index.
    unmerged: Vec<String>,
}
/// The design files changed in the checkout at `top` (git status, porcelain -z): repo-relative.
async fn dirty_design(top: &str, skipped: impl Fn(&str) -> bool) -> Result<DirtyDesign, String> {
    use crate::files::git;
    let r = git::run_ro(top, &["status", "--porcelain", "-z", "--untracked-files=all", "--no-renames"]).await;
    if r.code != 0 { return Err(format!("git status: {}", r.out.trim())) }
    let mut tracked_seen = std::collections::HashSet::new();
    let mut files = Vec::new();
    let mut untracked = Vec::new();
    let mut added_deleted = std::collections::HashSet::new();
    let mut worktree_deleted = std::collections::HashSet::new();
    let mut staged_untracked = std::collections::HashSet::new();
    let mut check_wt_vs_head = std::collections::HashSet::new();
    let mut unmerged = Vec::new();
    for e in r.out.split('\0').filter(|e| e.len() > 3) {
        let b = e.as_bytes();
        let (x, y) = (b[0], b[1]);
        let p = &e[3..];
        if !is_design(p) || skipped(p) { continue }
        if x == b'?' && y == b'?' {
            if tracked_seen.contains(p) { continue }
            files.push(p.to_string());
            untracked.push(p.to_string());
            continue;
        }
        let ps = p.to_string();
        if tracked_seen.insert(ps.clone()) {
            files.push(ps.clone());
        }
        if x == b'U' || y == b'U' || (x == b'A' && y == b'A') || (x == b'D' && y == b'D') {
            unmerged.push(ps);
        } else if x == b'A' && y == b'D' {
            added_deleted.insert(ps);
        } else if x == b' ' && y == b'D' {
            worktree_deleted.insert(ps);
        } else if x == b'D' && std::fs::symlink_metadata(std::path::Path::new(top).join(p)).is_ok() {
            // `git rm --cached` on a file still present on disk (ignored or followed by `??`).
            staged_untracked.insert(ps);
        } else if x != b' ' && y != b' ' {
            check_wt_vs_head.insert(ps);
        }
    }
    Ok(DirtyDesign { files, untracked, added_deleted, worktree_deleted, staged_untracked, check_wt_vs_head, unmerged })
}
fn nul_paths(paths: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in paths { out.extend_from_slice(p.as_bytes()); out.push(0); }
    out
}
/// Drop untracked (`??`) design paths that no longer exist on disk (`NotFound`) or were already filtered out of `files`
/// from both `untracked` and `files`. Tracked deletions are untouched because they are not in `untracked`.
/// Non-`NotFound` metadata errors (e.g. permission denied) are propagated instead of silently dropping the file.
fn filter_existing_untracked(top: &str, untracked: &mut Vec<String>, files: &mut Vec<String>) -> Result<usize, String> {
    let root = std::path::Path::new(top);
    let mut vanished = std::collections::HashSet::new();
    let mut kept = Vec::with_capacity(untracked.len());
    for p in untracked.drain(..) {
        if !files.contains(&p) {
            continue;
        }
        match std::fs::symlink_metadata(root.join(&p)) {
            Ok(_) => kept.push(p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                vanished.insert(p);
            }
            Err(e) => return Err(format!("could not inspect {p}: {e}")),
        }
    }
    *untracked = kept;
    if !vanished.is_empty() {
        files.retain(|p| !vanished.contains(p));
    }
    Ok(vanished.len())
}
/// What a commit to main did: the commit (short) and its files, and whether it was pushed.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Recorded { pub commit: String, pub files: Vec<String>, pub pushed: String, pub new_boards: u64, /** the ref it went on, "" for the branch (`off_branch`) */ pub reference: String }
/// The board families (`<dir>/<name>` of a `.kicad_pro`/`.kicad_pcb`) among changed files, each with whether the last commit had any file of
/// it and whether any is on disk now.
pub type Family = (String, bool, bool);
/// Usage: how many board families a design commit created: families the previous commit had none of and that are on disk, less the families
/// it removed (a rename is a removal and an addition: it creates nothing). A repository's first commit is a baseline: none.
pub fn new_board_families(fams: &[Family], had_head: bool) -> u64 {
    if !had_head { return 0 }
    let added = fams.iter().filter(|(_, before, now)| !before && *now).count() as u64;
    let removed = fams.iter().filter(|(_, before, now)| *before && !now).count() as u64;
    added.saturating_sub(removed)
}
/// A design commit's words about its change: a one-line subject and a line per file for the body.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Described { pub subject: String, pub detail: Vec<String> }
/// A design commit's message: the subject, the per-file detail when the subject could not hold it all, then `body` (the thread it came
/// from, with its trailers).
pub fn full_message(d: &Described, body: &str) -> String {
    let mut m = d.subject.clone();
    if !d.detail.is_empty() && d.subject != format!("design: {}", d.detail.join("; ")) { m.push_str("\n\n"); m.push_str(&d.detail.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n")) }
    let body = body.trim(); if !body.is_empty() { m.push_str("\n\n"); m.push_str(body) }
    m
}
/// What changed between two versions of a board or schematic, in words: "12 tracks added, 1 footprint changed, 2 vias removed". Items
/// (files/snapshot.rs `items`, the scanner #1163's `count_items` counts with) are matched by their own uuid, so a moved track or footprint
/// is "changed", not one removed and one added; items with none match by their text. "" when no item differs (a setting, the title block,
/// the file's format). Each version is scanned once.
pub fn item_changes(old: &str, new: &str, schematic: bool) -> String {
    use std::collections::{BTreeMap, HashMap};
    let (a, b) = (crate::files::snapshot::items(old, schematic), crate::files::snapshot::items(new, schematic));
    let mut n: BTreeMap<&str, [usize; 3]> = BTreeMap::new(); // label -> added, changed, removed
    let by_id = |v: &[(&'static str, &str, &str)]| -> HashMap<String, (&'static str, String)> { v.iter().filter(|x| !x.2.is_empty()).map(|x| (x.2.to_string(), (x.0, x.1.to_string()))).collect() };
    let (ia, ib) = (by_id(&a), by_id(&b));
    for (id, (l, t)) in &ib { match ia.get(id) { None => n.entry(l).or_default()[0] += 1, Some((_, t0)) if t0 != t => n.entry(l).or_default()[1] += 1, _ => {} } }
    for (id, (l, _)) in &ia { if !ib.contains_key(id) { n.entry(l).or_default()[2] += 1 } }
    let mut bag: HashMap<(&str, &str), i64> = HashMap::new();
    for x in a.iter().filter(|x| x.2.is_empty()) { *bag.entry((x.0, x.1)).or_default() -= 1 }
    for x in b.iter().filter(|x| x.2.is_empty()) { *bag.entry((x.0, x.1)).or_default() += 1 }
    for ((l, _), d) in bag { if d > 0 { n.entry(l).or_default()[0] += d as usize } else if d < 0 { n.entry(l).or_default()[2] += (-d) as usize } }
    let plural = |l: &str, k: usize| if k == 1 { l.to_string() } else if l.ends_with('s') { format!("{l}es") } else { format!("{l}s") };
    let order = ["footprint", "symbol", "track", "wire", "via", "zone", "label", "junction", "no-connect", "bus", "sheet", "text", "drawing", "dimension", "group", "image"];
    let mut words = vec![];
    for (i, verb) in ["added", "changed", "removed"].iter().enumerate() {
        let mut parts: Vec<(usize, String)> = n.iter().filter(|(_, c)| c[i] > 0).map(|(l, c)| (order.iter().position(|o| o == l).unwrap_or(99), format!("{} {}", c[i], plural(l, c[i])))).collect();
        parts.sort();
        if !parts.is_empty() { words.push(format!("{} {verb}", parts.into_iter().map(|p| p.1).collect::<Vec<_>>().join(", "))) }
    }
    words.join(", ")
}
/// A design commit's subject is one line of at most this many characters; the detail goes in the body.
pub const SUBJECT_MAX: usize = 72;
/// The most board and schematic text (both versions of every one, together) the item summary reads; past it, file names only.
pub const SUMMARY_MAX_BYTES: u64 = 64 << 20;
/// The longest the item summary may take; past it the commit goes ahead with file names only.
pub const SUMMARY_MAX_MS: u64 = 1500;
/// The subject and detail from each file's (rank, path, line), most telling first (0: a document's items, 1: a document named only,
/// 2: any other file): every line when they fit `SUBJECT_MAX`, else the first and a count, else as many names as fit and a count.
fn compose(mut parts: Vec<(u8, String, String)>) -> Described {
    parts.sort_by_key(|p| p.0);
    let detail: Vec<String> = parts.iter().map(|p| p.2.clone()).collect();
    let fits = |s: &str| s.chars().count() <= SUBJECT_MAX;
    let more = |k: usize| if k == 0 { String::new() } else { format!(" and {k} more file{}", if k == 1 { "" } else { "s" }) };
    let all = format!("design: {}", detail.join("; "));
    let subject = if detail.is_empty() { "design: files updated".to_string() }
        else if fits(&all) { all }
        else if fits(&format!("design: {};{}", detail[0], more(detail.len() - 1))) { format!("design: {};{}", detail[0], more(detail.len() - 1)) }
        else {
            let mut s = String::from("design: "); let mut k = 0;
            for (i, (_, path, _)) in parts.iter().enumerate() {
                let n = path.rsplit('/').next().unwrap_or(path);
                let next = format!("{s}{}{n}", if i == 0 { "" } else { ", " });
                if i > 0 && !fits(&format!("{next}{}", more(parts.len() - i - 1))) { break }
                s = next; k = i + 1;
            }
            let s = format!("{s}{}", more(parts.len() - k));
            if fits(&s) { s } else { s.chars().take(SUBJECT_MAX - 1).collect::<String>() + "…" }
        };
    Described { subject, detail }
}
/// A design commit's words: what changed in each file since `base` ("" for none: every file is new). A board or schematic says its
/// items ("main.kicad_pcb: 12 tracks added, 1 footprint changed"); any other file whether it was added, changed or removed. Bounded: past
/// `SUMMARY_MAX_BYTES` of board and schematic text, past `SUMMARY_MAX_MS`, or on any error, the documents too are named only ("changed"),
/// so the summary never fails or holds up the commit. Never the thread's title: that is the body's.
pub async fn describe(top: &str, base: &str, files: &[String]) -> Described {
    use crate::files::git;
    let doc = |f: &str| f.ends_with(".kicad_pcb") || f.ends_with(".kicad_sch");
    let gd = if base.is_empty() { String::new() } else { git::run_ro(top, &["rev-parse", "--absolute-git-dir"]).await.answer().to_string() };
    let mut plain: Vec<(u8, String, String)> = vec![]; // (rank, name, line)
    let mut read: Vec<(String, bool, bool)> = vec![]; // documents to summarize: (path, schematic, in base)
    let mut bytes = 0u64;
    for f in files {
        let name = f.rsplit('/').next().unwrap_or(f).to_string();
        let now_len = std::fs::metadata(std::path::Path::new(top).join(f)).ok().filter(|m| m.is_file()).map(|m| m.len());
        let in_base = !base.is_empty() && git::run_ro(top, &["cat-file", "-e", &format!("{base}:{f}")]).await.code == 0;
        let w = match (in_base, now_len) { (false, None) => continue, (false, Some(_)) => "added", (true, None) => "removed", (true, Some(_)) => "changed" };
        plain.push((if doc(f) { 1 } else { 2 }, f.clone(), format!("{name} {w}")));
        if let (true, Some(n)) = (doc(f), now_len) {
            let old = if in_base { git::run_ro(top, &["cat-file", "-s", &format!("{base}:{f}")]).await.answer().parse::<u64>().unwrap_or(u64::MAX) } else { 0 };
            bytes = bytes.saturating_add(old).saturating_add(n);
            read.push((f.clone(), f.ends_with(".kicad_sch"), in_base));
        }
    }
    if read.is_empty() || bytes > SUMMARY_MAX_BYTES { return compose(plain) }
    let mut texts = vec![];
    for (f, sch, in_base) in read {
        let Ok(now) = crate::plat::read_file(std::path::Path::new(top).join(&f)) else { return compose(plain) };
        let was = if in_base { match git::show(&gd, &format!("{base}:{f}")).await { Some(x) => Some(x), None => return compose(plain) } } else { None };
        let name = f.rsplit('/').next().unwrap_or(&f).to_string(); texts.push((f, name, sch, was, now));
    }
    // each version scanned once, off the async threads, within the time bound; late or failed: names only, and the commit goes ahead
    let work = tokio::task::spawn_blocking(move || texts.into_iter().map(|(path, name, sch, was, now)| {
        let now = String::from_utf8_lossy(&now);
        let (rank, line) = match was {
            None => { let k = crate::files::snapshot::items(&now, sch).len(); (0, format!("{name} added ({k} item{})", if k == 1 { "" } else { "s" })) }
            Some(o) => { let w = item_changes(&String::from_utf8_lossy(&o), &now, sch); if w.is_empty() { (1, format!("{name} edited")) } else { (0, format!("{name}: {w}")) } }
        };
        (path, rank, line)
    }).collect::<Vec<_>>());
    let Ok(Ok(said)) = tokio::time::timeout(std::time::Duration::from_millis(SUMMARY_MAX_MS), work).await else { return compose(plain) };
    compose(plain.into_iter().map(|(k, n, l)| match said.iter().find(|(sn, _, _)| *sn == n) { Some((_, r, sl)) => (*r, n, sl.clone()), None => (k, n, l) }).collect())
}
/// Why git refused the design commit, for the thread's line. A machine where git was never told a name and email (many
/// people who draw boards have never used git) gets the one thing to do first, since the line is cut at the pane's width;
/// any other refusal stays as git said it.
pub fn commit_refused(out: &str) -> String {
    if crate::files::git::no_identity(out).is_some() { return "git does not know your name and email on this machine yet. Set them once (git config --global user.name \"Your Name\" and git config --global user.email you@example.com). For this repository only, use --local in the project folder on the hub. The next turn or save will retry.".into() }
    format!("git commit: {}", out.trim())
}
/// Commit the design files changed in the main checkout of `root` straight onto its branch, as
/// one commit, then, when `push` (the setting `git.auto_push`, off by default: settings/autopush.rs)
/// and the branch has an upstream, push it. `skip`: documents another thread
/// holds the lock of (their files stay for that thread's own commit). Only the main checkout
/// (never a worktree), only on a branch, only design files: nothing else staged there is swept in.
/// The subject says what changed (`describe`: "design: main.kicad_pcb: 12 tracks added, 1 footprint changed"); `body` follows it (the
/// thread that made the change). `off_branch` (`git.off_branch`, off by default: settings/offbranch.rs, #1188): the same commit goes on
/// `refs/backplane/design/<branch>` instead (files/snapshot.rs `record_on_ref`), the branch, index and work tree untouched, and is never pushed.
/// Err: what stopped it. Ok with no commit: nothing to record.
pub async fn commit_design(root: &str, body: &str, skip: &[String], push: bool, off_branch: bool) -> Result<Recorded, String> {
    use crate::files::git;
    if crate::copy::on() { return Err("a hub on a copy records no commits".into()) }
    if split_worktree(root).is_some() { return Err("that folder is a worktree, not the main checkout".into()) }
    let r = git::run_ro(root, &["rev-parse", "--show-toplevel"]).await;
    if r.code != 0 { return Err("the project is not in a git repository".into()) }
    let top = r.out.trim().to_string();
    let one = crate::files::snapshot::repo_lock(&top).await; // one hub git write at a time on a repository: the turn snapshots (#1163) use the same index
    let r = git::run_ro(&top, &["symbolic-ref", "--short", "-q", "HEAD"]).await;
    // a detached HEAD: never committed onto (as before); kept off the branch, the change is recorded on refs/backplane/design/detached
    if (r.code != 0 || r.out.trim().is_empty()) && !off_branch { return Err("the main checkout is not on a branch".into()) }
    let branch = if r.code != 0 || r.out.trim().is_empty() { "detached".to_string() } else { r.out.trim().to_string() };
    if let Ok(gd) = git::own_git_dir(&top).await { crate::files::syncsafe::keep_out_of_git(&gd); }
    // git names the checkout with its symlinks resolved (`--show-toplevel`): the held documents are compared as files, not spellings
    let skip: Vec<String> = skip.iter().map(|d| same_file(d)).collect();
    let skipped = |p: &str| { let abs = same_file(&format!("{top}/{p}")); skip.iter().any(|d| abs == *d || abs.starts_with(&format!("{d}.")) ) };
    let dirty = dirty_design(&top, skipped).await?;
    let mut files = dirty.files;
    let mut untracked = dirty.untracked;
    filter_existing_untracked(&top, &mut untracked, &mut files)?;
    if files.is_empty() { return Ok(Recorded::default()) }
    // the board families this commit adds or removes, seen before it is made (usage counting: settings/telemetry_usage.rs)
    let had_head = git::run_ro(&top, &["rev-parse", "-q", "--verify", "HEAD"]).await.code == 0;
    let mut stems: Vec<String> = files.iter().filter_map(|p| p.strip_suffix(".kicad_pro").or_else(|| p.strip_suffix(".kicad_pcb")).map(str::to_string)).collect(); stems.sort(); stems.dedup();
    let mut fams: Vec<Family> = vec![];
    for st in stems {
        let mut before = false; for ext in [".kicad_pro", ".kicad_pcb"] { if had_head && git::run_ro(&top, &["cat-file", "-e", &format!("HEAD:{st}{ext}")]).await.code == 0 { before = true } }
        let now = [".kicad_pro", ".kicad_pcb"].iter().any(|ext| std::path::Path::new(&format!("{top}/{st}{ext}")).is_file());
        fams.push((st, before, now));
    }
    let new_boards = new_board_families(&fams, had_head);
    if off_branch {
        let reference = crate::files::snapshot::design_ref(&branch);
        let (t2, b2) = (top.clone(), body.to_string());
        let rec = crate::files::snapshot::record_on_ref(&top, &reference, &files, |base, changed| async move { full_message(&describe(&t2, &base, &changed).await, &b2) }).await?;
        let Some((commit, changed)) = rec else { return Ok(Recorded::default()) };
        return Ok(Recorded { commit, files: changed, pushed: String::new(), new_boards, reference })
    }
    if !dirty.unmerged.is_empty() {
        return Err(format!("git commit: cannot commit unmerged design file(s): {}", dirty.unmerged.join(", ")));
    }
    git::with_safe_if_needed(&top, async {
        // Check both identities before changing the index so missing identity leaves pre-staged edits untouched.
        git::check_commit_identity(&top).await.map_err(|why| commit_refused(&why))?;
        // On-branch: drop paths that must not be staged/committed:
        // - `AD` (staged new then deleted: in neither HEAD nor work tree)
        // - `D ` still on disk (`git rm --cached`: never undo an untrack or commit a newly-ignored file)
        // - ` D` absent from HEAD (deleted intent-to-add: in neither HEAD nor work tree)
        // - Both-columns-changed (`MM`, `TT`, ...) whose working tree already matches HEAD
        let mut keep = Vec::with_capacity(files.len());
        for p in files {
            if dirty.added_deleted.contains(&p) || dirty.staged_untracked.contains(&p) {
                continue;
            }
            if dirty.worktree_deleted.contains(&p)
                && (!had_head || git::run_ro(&top, &["cat-file", "-e", &format!("HEAD:{p}")]).await.code != 0)
            {
                continue;
            }
            if had_head && dirty.check_wt_vs_head.contains(&p)
                && git::run_ro(&top, &["--literal-pathspecs", "diff", "--no-ext-diff", "--no-textconv", "--quiet", "HEAD", "--", &p]).await.code == 0
            {
                continue;
            }
            keep.push(p);
        }
        files = keep;
        filter_existing_untracked(&top, &mut untracked, &mut files)?;
        if files.is_empty() { return Ok(Recorded::default()) }
        let base = if had_head { "HEAD".to_string() } else { String::new() };
        let head_before = if had_head { git::run_ro(&top, &["rev-parse", "HEAD"]).await.answer().to_string() } else { String::new() };
        let mut all_nul = nul_paths(&files);
        let mut untracked_nul = nul_paths(&untracked);
        let rollback_untracked = |top: String, untracked_nul: Vec<u8>, head_before: String| async move {
            let head_after = git::run_ro(&top, &["rev-parse", "-q", "--verify", "HEAD"]).await;
            let head_now = if head_after.code == 0 { head_after.out.trim().to_string() } else { String::new() };
            if head_now != head_before { return }
            let mut r = git::run_env_in(&top, &["--literal-pathspecs", "rm", "--cached", "-q", "--ignore-unmatch", "--pathspec-from-file=-", "--pathspec-file-nul"], &[], &untracked_nul).await;
            if r.code != 0 {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                r = git::run_env_in(&top, &["--literal-pathspecs", "rm", "--cached", "-q", "--ignore-unmatch", "--pathspec-from-file=-", "--pathspec-file-nul"], &[], &untracked_nul).await;
                if r.code != 0 {
                    eprintln!("design commit: rollback of intent-to-add entries failed: {}", r.out.trim());
                }
            }
        };
        // Never run `git add` on tracked or pre-staged paths: `git commit --only` reads their working-tree
        // state atomically under Git's own index.lock and leaves pre-staged index entries intact on any refusal.
        // Untracked (`??`) design files only need intent-to-add (`add -N`), rolled back on commit refusal.
        // If a transient untracked file (e.g. a KiCad `.gbrjob` or temp output) vanishes between status and
        // `add -N`, drop vanished untracked paths and retry once instead of aborting the whole design commit.
        if !untracked.is_empty() {
            let r = git::run_env_in(&top, &["--literal-pathspecs", "add", "-N", "--pathspec-from-file=-", "--pathspec-file-nul"], &[], &untracked_nul).await;
            if r.code != 0 {
                let mut dropped = filter_existing_untracked(&top, &mut untracked, &mut files)?;
                // Also drop any untracked design path that now matches `.gitignore` / `.git/info/exclude`
                // so newly ignored scratch folders never abort the entire design commit.
                if !untracked.is_empty() {
                    let ci = git::run_env_in(&top, &["check-ignore", "-z", "--stdin"], &[], &nul_paths(&untracked)).await;
                    if ci.code == 0 {
                        let ignored: std::collections::HashSet<&str> = ci.out.split('\0').filter(|p| !p.is_empty()).collect();
                        if !ignored.is_empty() {
                            let before = untracked.len();
                            untracked.retain(|p| !ignored.contains(p.as_str()));
                            files.retain(|p| !ignored.contains(p.as_str()));
                            dropped += before - untracked.len();
                        }
                    }
                }
                if dropped > 0 {
                    if files.is_empty() { return Ok(Recorded::default()) }
                    all_nul = nul_paths(&files);
                    untracked_nul = nul_paths(&untracked);
                    if !untracked.is_empty() {
                        let r2 = git::run_env_in(&top, &["--literal-pathspecs", "add", "-N", "--pathspec-from-file=-", "--pathspec-file-nul"], &[], &untracked_nul).await;
                        if r2.code != 0 { return Err(format!("git add: {}", r2.out.trim())) }
                    }
                } else {
                    return Err(format!("git add: {}", r.out.trim()));
                }
            }
        }
        let msg = full_message(&describe(&top, &base, &files).await, body);
        struct RemoveOnDrop(Option<std::path::PathBuf>);
        impl Drop for RemoveOnDrop { fn drop(&mut self) { if let Some(p) = &self.0 { let _ = std::fs::remove_file(p); } } }
        let mut msg_file_guard = RemoveOnDrop(None);
        let msg_file_str;
        let ci: Vec<&str> = if msg.len() > 4096 {
            let gd = git::run_ro(&top, &["rev-parse", "--absolute-git-dir"]).await;
            if gd.code != 0 {
                if !untracked.is_empty() { rollback_untracked(top.clone(), untracked_nul.clone(), head_before.clone()).await; }
                return Err(format!("git rev-parse: {}", gd.out.trim()));
            }
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::path::PathBuf::from(gd.out.trim()).join(format!("backplane-commit-msg-{}-{n}.tmp", std::process::id()));
            if let Err(e) = std::fs::write(&p, &msg) {
                if !untracked.is_empty() { rollback_untracked(top.clone(), untracked_nul.clone(), head_before.clone()).await; }
                return Err(format!("git commit message: {e}"));
            }
            msg_file_str = p.to_string_lossy().into_owned();
            msg_file_guard.0 = Some(p);
            vec!["--literal-pathspecs", "commit", "--only", "-q", "--no-verify", "-F", &msg_file_str, "--pathspec-from-file=-", "--pathspec-file-nul"]
        } else {
            vec!["--literal-pathspecs", "commit", "--only", "-q", "--no-verify", "-m", &msg, "--pathspec-from-file=-", "--pathspec-file-nul"]
        };
        let r = git::run_env_in(&top, &ci, &[], &all_nul).await;
        drop(msg_file_guard);
        if r.code != 0 {
            if !untracked.is_empty() { rollback_untracked(top.clone(), untracked_nul, head_before).await; }
            return Err(commit_refused(&r.out));
        }
        let commit = git::run_ro(&top, &["rev-parse", "--short", "HEAD"]).await.answer().to_string();
        drop(one); // no commit or snapshot waits for the network
        let pushed = if push { push_upstream(&top, &branch).await } else { String::new() };
        Ok(Recorded { commit, files, pushed, new_boards, reference: String::new() })
    }).await
}
/// The upstream (`origin/main`) of `branch` in the checkout at `top`, "" for none.
async fn upstream(top: &str, branch: &str) -> String {
    let up = crate::files::git::run_ro(top, &["rev-parse", "--abbrev-ref", "-q", &format!("{branch}@{{upstream}}")]).await;
    if up.code == 0 { up.out.trim().to_string() } else { String::new() }
}
/// Push `branch` of the checkout at `top` to its upstream: the upstream pushed to, "" when it has none, `not pushed: <why>` when git refused.
pub async fn push_upstream(top: &str, branch: &str) -> String {
    let up = upstream(top, branch).await;
    if up.is_empty() { return up }
    let (remote, rb) = up.split_once('/').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
    let _one = match crate::files::git::push_lock(top).await { Ok(l) => l, Err(s) => return format!("not pushed: {s}") };
    let p = crate::files::git::push(top, &["push", "-q", &remote, &format!("{branch}:{rb}")]).await;
    if p.code == 0 { up } else { format!("not pushed: {}", p.out.trim().lines().last().unwrap_or("")) }
}
/// The main checkout of `root`: its top folder and branch, None when it is no git checkout on a branch (or a worktree).
pub async fn main_branch(root: &str) -> Option<(String, String)> {
    use crate::files::git;
    if split_worktree(root).is_some() { return None }
    let top = git::run_ro(root, &["rev-parse", "--show-toplevel"]).await; if top.code != 0 { return None }
    let top = top.out.trim().to_string();
    let b = git::run_ro(&top, &["symbolic-ref", "--short", "-q", "HEAD"]).await; if b.code != 0 || b.out.trim().is_empty() { return None }
    Some((top, b.out.trim().to_string()))
}
const UNPUSHED_CACHE_MAX: usize = 64;
const UNPUSHED_TTL: std::time::Duration = std::time::Duration::from_secs(5);
type GitMetaStamp = Option<(std::time::SystemTime, u64)>;
struct UnpushedEntry {
    value: Option<(u64, String)>,
    at: std::time::Instant,
    ref_files: Vec<(std::path::PathBuf, Option<Vec<u8>>)>,
    meta_files: Vec<(std::path::PathBuf, GitMetaStamp)>,
}
static UNPUSHED_CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, UnpushedEntry>>> =
    std::sync::LazyLock::new(Default::default);

fn git_meta_stamp(p: &std::path::Path) -> GitMetaStamp {
    std::fs::metadata(p).ok().map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len()))
}

fn capture_unpushed_watch(top: &str, branch: Option<&str>, up: Option<&str>) -> (Vec<(std::path::PathBuf, Option<Vec<u8>>)>, Vec<(std::path::PathBuf, GitMetaStamp)>) {
    let git_dir = std::path::Path::new(top).join(".git");
    if !git_dir.is_dir() {
        return (Vec::new(), Vec::new());
    }
    let mut ref_paths = vec![git_dir.join("HEAD")];
    if let Some(b) = branch.filter(|s| !s.is_empty()) {
        ref_paths.push(git_dir.join("refs/heads").join(b));
    }
    if let Some(u) = up.filter(|s| !s.is_empty()) {
        ref_paths.push(git_dir.join("refs/remotes").join(u));
    }
    let ref_files = ref_paths.into_iter().map(|p| { let bytes = std::fs::read(&p).ok(); (p, bytes) }).collect();
    let meta_files = [git_dir.join("packed-refs"), git_dir.join("config")]
        .into_iter()
        .map(|p| { let s = git_meta_stamp(&p); (p, s) })
        .collect();
    (ref_files, meta_files)
}

/// The commits on the main checkout's branch that its upstream lacks, and that upstream: None when there is no upstream (nothing to push to).
/// Cached briefly (5s TTL) with `.git` ref/metadata validation so `fab.look` avoids spawning 3 git subprocesses per call while staying fresh on commits/pushes.
/// Its files are read on a thread that may wait; a folder that does not answer has no count.
pub async fn unpushed(root: &str) -> Option<(u64, String)> { let r = root.to_string(); crate::files::reach::apart(root, move || async move { unpushed_of(&r).await }).await.ok().flatten() }
async fn unpushed_of(root: &str) -> Option<(u64, String)> {
    let cached = {
        let cache = UNPUSHED_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.get(root).filter(|e| e.at.elapsed() < UNPUSHED_TTL).map(|e| (e.value.clone(), e.ref_files.clone(), e.meta_files.clone()))
    };
    if let Some((val, ref_files, meta_files)) = cached {
        let fresh = ref_files.iter().all(|(p, want)| std::fs::read(p).ok() == *want)
            && meta_files.iter().all(|(p, want)| git_meta_stamp(p) == *want);
        if fresh {
            return val;
        }
    }
    let (res, watch_top, watch_branch, watch_up) = match main_branch(root).await {
        None => (None, root.to_string(), None, None),
        Some((top, branch)) => {
            let up = upstream(&top, &branch).await;
            if up.is_empty() {
                (None, top, Some(branch), None)
            } else {
                let n = crate::files::git::run_ro(&top, &["rev-list", "--count", &format!("{up}..{branch}")]).await;
                if n.code != 0 {
                    (None, top, Some(branch), Some(up))
                } else {
                    (Some((n.out.trim().parse().unwrap_or(0), up.clone())), top, Some(branch), Some(up))
                }
            }
        }
    };
    let (ref_files, meta_files) = capture_unpushed_watch(&watch_top, watch_branch.as_deref(), watch_up.as_deref());
    {
        let mut cache = UNPUSHED_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= UNPUSHED_CACHE_MAX && !cache.contains_key(root) {
            if let Some(old) = cache.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) {
                cache.remove(&old);
            }
        }
        cache.insert(root.to_string(), UnpushedEntry {
            value: res.clone(),
            at: std::time::Instant::now(),
            ref_files,
            meta_files,
        });
    }
    res
}

/// A hardware thread's code worktree carries no design files: each tracked one is marked
/// skip-worktree in that worktree's own index and removed from its folder, so a board is never
/// edited there by mistake (the main checkout has it; nothing in the repository's config changes).
/// Answers how many were taken out.
pub async fn strip_design(wt: &str) -> Result<usize, String> {
    use crate::files::git;
    if split_worktree(wt).is_none() { return Err("not a thread worktree".into()) }
    let r = git::run_ro(wt, &["ls-files", "-z"]).await;
    if r.code != 0 { return Err(format!("git ls-files: {}", r.out.trim())) }
    let ds: Vec<&str> = r.out.split('\0').filter(|p| !p.is_empty() && is_design(p)).collect();
    if !ds.is_empty() {
        let r = git::run_env_in(wt, &git::SKIP_WORKTREE, &[], &git::nul_list(&ds)).await; if r.code != 0 { return Err(format!("git update-index: {}", r.out.trim())) }
    }
    for p in &ds { let _ = std::fs::remove_file(format!("{wt}/{p}")); }
    for p in &ds { let mut d = std::path::Path::new(wt).join(p); while d.pop() && d != std::path::Path::new(wt) { if std::fs::remove_dir(&d).is_err() { break } } }
    Ok(ds.len())
}

/// An older hardware worktree (made before design files lived on main): its design files that
/// differ from the main checkout's, repo-relative. Empty: nothing to bring back.
pub fn worktree_changes(main: &str, wt: &str) -> Vec<String> {
    fn walk(base: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path(); let Ok(ft) = e.file_type() else { continue };
            let n = e.file_name().to_string_lossy().into_owned();
            if ft.is_dir() { if !n.starts_with('.') && n != "node_modules" && n != "target" && !n.ends_with("-backups") && !crate::plat::tcc_protected_dir(&p) { walk(base, &p, out) } }
            else if ft.is_file() { if let Ok(rel) = p.strip_prefix(base) { let rel = rel.to_string_lossy().replace('\\', "/"); if is_design(&rel) { out.push(rel) } } }
        }
    }
    let mut all = vec![]; walk(std::path::Path::new(wt), std::path::Path::new(wt), &mut all); all.sort();
    all.into_iter().filter(|rel| std::fs::read(format!("{wt}/{rel}")).ok() != std::fs::read(format!("{main}/{rel}")).ok()).collect()
}
/// Bring an older worktree's design changes back to the main checkout: main's own copies of those
/// files go to `<main>/.backplane/backup/<stamp>-<thread>/` first (and the worktree's, as they
/// were, beside them), then the worktree's files are copied in. Answers the backup folder and the files.
pub fn bring_back(main: &str, wt: &str, thread: &str, stamp: &str) -> Result<(String, Vec<String>), String> {
    let files = worktree_changes(main, wt);
    if files.is_empty() { return Ok((String::new(), files)) }
    let bk = format!("{main}/.backplane/backup/{stamp}-{}", thread.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>());
    let cp = |from: &str, to: &str| -> Result<(), String> { if let Some(d) = std::path::Path::new(to).parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())? } std::fs::copy(from, to).map(|_| ()).map_err(|e| format!("{to}: {e}")) };
    for rel in &files {
        let m = format!("{main}/{rel}");
        if std::path::Path::new(&m).is_file() { cp(&m, &format!("{bk}/main/{rel}"))? }
        cp(&format!("{wt}/{rel}"), &format!("{bk}/worktree/{rel}"))?;
    }
    for rel in &files { cp(&format!("{wt}/{rel}"), &format!("{main}/{rel}"))? }
    Ok((bk, files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::lockrec::{Lock, Party};
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("kc-{n}")) }
    fn touch(p: std::path::PathBuf, t: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap() }
    /// A fixture project: boards/main/ in the main folder, .backplane.json naming it, and a
    /// worktree twin, exactly the shape a thread sees.
    fn fixture(n: &str) -> (crate::plat::tmp::TempDir, String, String) {
        let r = tmp(n);
        for base in ["", ".backplane/worktrees/lane/"] {
            touch(r.join(format!("{base}boards/main/main.kicad_pro")), "{}");
            touch(r.join(format!("{base}boards/main/main.kicad_pcb")), "(pcb)");
            touch(r.join(format!("{base}boards/main/main.kicad_sch")), "(sch)");
        }
        touch(r.join("boards/main/sub.kicad_sch"), "(sub)");
        std::fs::write(r.join(".backplane.json"), r#"{"project":"boards/main/main.kicad_pro"}"#).unwrap();
        let main = r.to_str().unwrap().to_string();
        (r, main.clone(), format!("{main}/.backplane/worktrees/lane"))
    }

    #[test] fn multi_board_files_stay_with_their_boards_in_the_main_checkout() {
        for f in ["system.kicad_mbsch", "sys/stack.kicad_mbasm", "Sys/Stack.KICAD_MBASM"] { assert!(is_design(f), "{f}"); assert_eq!(crate::files::mirrorlist::rank(f), 0, "{f}") }
        for f in ["_autosave-system.kicad_mbsch", "notes.mbsch"] { assert!(!is_design(f), "{f}") }
    }
    #[test] fn subfolder_boards_project_is_canonical_from_the_worktree() {
        let (_r, main, wt) = fixture("sub");
        let f = for_cwd(&wt); use crate::plat::tmp::sl;
        assert_eq!(sl(&f.pro), sl(format!("{main}/boards/main/main.kicad_pro")));
        assert_eq!(sl(&f.pcb), sl(format!("{main}/boards/main/main.kicad_pcb")));
        assert_eq!(sl(&f.sch), sl(format!("{main}/boards/main/main.kicad_sch")));
        // and a subfolder project named only by discovery, board+schematic beside the .kicad_pro
        // (not "aux": AUX is a device name Windows reserves, so Windows Server 2022, the landing gate's VMs, refuses the folder: os error 267)
        let r2 = tmp("disc"); touch(r2.join("boards/extra/extra.kicad_pro"), "{}"); touch(r2.join("boards/extra/extra.kicad_pcb"), "x");
        let f2 = for_cwd(r2.to_str().unwrap());
        assert!(sl(&f2.pro).ends_with("boards/extra/extra.kicad_pro") && sl(&f2.pcb).ends_with("boards/extra/extra.kicad_pcb"), "{f2:?}");
    }

    #[test] fn a_second_writer_is_told_who_holds_the_document() {
        let doc = "/proj/boards/main/main.kicad_pcb";
        let name = doc_lock(doc);
        assert!(crate::agents::lockrec::name_ok(&name) && name.starts_with("kicad-main-pcb-") && is_doc_lock(&name), "{name}");
        assert_ne!(doc_lock("/proj/boards/main/main.kicad_sch"), name, "a board and its schematic are two documents, two locks");
        let mut l = Lock::default();
        l.acquire(Party { id: "t-holder".into(), kind: "thread".into(), thread: "t-holder".into(), ..Default::default() });
        l.ready = true;
        let why = write_blocked(&l, "t-waiter", &name, doc).expect("a second writer is blocked");
        assert!(why.contains("t-holder") && why.contains(&name) && why.contains("lock_acquire") && why.contains("read only"), "{why}");
        assert!(write_blocked(&l, "t-holder", &name, doc).is_none());
        let free = write_blocked(&Lock::default(), "t-waiter", &name, doc).expect("writes hold the lock first");
        assert!(free.contains(&name) && free.contains("lock_acquire"), "{free}");
    }

    #[test] fn the_document_lock_matches_kicad_main_py() {
        // test/e2e/kicad_main.py hashes the canonical key, including the current drive on Windows.
        let board = "/p/boards/main/main.kicad_pcb";
        let expected = if cfg!(windows) {
            let key = same_file(board);
            assert!(std::path::Path::new(&key).is_absolute() && key == windows_key(&key), "{key}");
            // The first eight hex digits of Python's digest, independent of kserve::digest.
            let salt = key.chars().fold(7u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32));
            format!("kicad-main-pcb-{salt:08x}")
        } else { "kicad-main-pcb-9942661e".to_string() };
        assert_eq!(doc_lock(board), expected);
    }

    fn git(dir: &str, a: &[&str]) -> String {
        let o = std::process::Command::new("git").args(a).current_dir(dir).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
        assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).trim().to_string()
    }
    /// A mixed repository: a board in boards/main/, firmware beside it, mech/ for the case.
    fn mixed(n: &str) -> (crate::plat::tmp::TempDir, String) {
        let r = tmp(n); let main = r.to_str().unwrap().to_string();
        for (f, t) in [("boards/main/main.kicad_pro", "{}"), ("boards/main/main.kicad_pcb", "(pcb)"), ("boards/main/main.kicad_sch", "(sch)"), ("mech/case.py", "# case"), ("firmware/src/main.c", "int main(){}"), ("firmware/CMakeLists.txt", "project(fw)")] { touch(r.join(f), t) }
        std::fs::write(r.join(".backplane.json"), r#"{"project":"boards/main/main.kicad_pro"}"#).unwrap();
        git(&main, &["init", "-q", "-b", "main"]); git(&main, &["config", "user.name", "t"]); git(&main, &["config", "user.email", "t@t"]);
        std::fs::write(r.join(".git/info/exclude"), "/.backplane/\n").unwrap();
        git(&main, &["add", "-A"]); git(&main, &["commit", "-qm", "base"]);
        (r, main)
    }

    #[tokio::test] async fn design_files_leave_a_worktree_in_one_git_whatever_their_names_or_not_at_all() {
        use crate::files::git::started;
        let (r, main) = mixed("strip");
        for i in 0..450 { touch(r.join(format!("lib.pretty/fp {i}.kicad_mod")), "(fp)") }
        for n in ["-dash.kicad_pcb", "--stdin.step", "ünï.kicad_sch"] { touch(r.join(n), "x") }
        #[cfg(not(windows))] for n in ["new\nline.kicad_pcb", "\"quoted\".step", "tab\t.step", "back\\slash.step", ":(top)x.step", "*.step"] { touch(r.join(n), "x") }
        git(&main, &["add", "-A"]); git(&main, &["commit", "-qm", "names"]);
        let wt = format!("{main}/.backplane/worktrees/lane"); git(&main, &["worktree", "add", "-q", "-b", "backplane/lane", &wt]);
        let tagged = || git(&wt, &["ls-files", "-t", "-z"]); let before = tagged();
        // someone else holds the index: an error that says so, nothing marked, every file still there
        let lock = format!("{main}/.git/worktrees/lane/index.lock"); std::fs::write(&lock, "").unwrap();
        let e = strip_design(&wt).await.unwrap_err(); assert!(e.starts_with("git update-index: ") && e.contains("index.lock"), "{e}");
        assert_eq!(tagged(), before); assert!(std::path::Path::new(&format!("{wt}/-dash.kicad_pcb")).exists()); std::fs::remove_file(&lock).unwrap();
        let n0 = started(&wt).len(); let n = strip_design(&wt).await.unwrap();
        assert_eq!(started(&wt)[n0..].iter().filter(|a| a[0] == "update-index").count(), 1, "one git for {n} files");
        let want: String = before.split('\0').filter(|e| !e.is_empty()).map(|e| if is_design(&e[2..]) { format!("S {}\0", &e[2..]) } else { format!("{e}\0") }).collect();
        assert_eq!(tagged(), want); assert_eq!(n, want.matches("S ").count());
        assert!(!std::path::Path::new(&format!("{wt}/lib.pretty")).exists()); assert_eq!(git(&wt, &["status", "--porcelain"]), "");
        // a path that is not in the index, in the middle: none is marked
        let two = format!("{main}/.backplane/worktrees/two"); git(&main, &["worktree", "add", "-q", "-b", "two", &two]);
        let r = crate::files::git::run_env_in(&two, &crate::files::git::SKIP_WORKTREE, &[], &crate::files::git::nul_list(&["ünï.kicad_sch", "gone.step", "-dash.kicad_pcb"])).await;
        assert!(r.code != 0 && r.out.contains("gone.step"), "{}", r.out); assert_eq!(git(&two, &["ls-files", "-t", "-z"]), before);
    }

    #[tokio::test] async fn a_mixed_repo_keeps_the_board_on_main_and_the_firmware_in_the_worktree() {
        let (repo, main) = mixed("mixed");
        let wt = format!("{main}/.backplane/worktrees/lane");
        git(&main, &["worktree", "add", "-q", "-b", "backplane/lane", &wt]);
        // the code worktree carries no design files, and git there sees nothing changed
        assert_eq!(strip_design(&wt).await.unwrap(), 4);
        assert!(!std::path::Path::new(&format!("{wt}/boards/main/main.kicad_pcb")).exists() && !std::path::Path::new(&format!("{wt}/mech/case.py")).exists());
        assert!(std::path::Path::new(&format!("{wt}/firmware/src/main.c")).exists());
        assert_eq!(git(&wt, &["status", "--porcelain"]), "", "the stripped worktree is clean");
        // the thread edits the board in the main checkout and the firmware in its worktree
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(pcb v2)").unwrap();
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb.backplane.json"), "{}").unwrap();
        std::fs::write(format!("{main}/mech/case.step"), "ISO-10303").unwrap();
        std::fs::write(format!("{wt}/firmware/src/main.c"), "int main(){return 1;}").unwrap();
        // a stray code edit in the main checkout is never swept into the design commit
        std::fs::write(format!("{main}/firmware/CMakeLists.txt"), "project(fw2)").unwrap();
        let r = commit_design(&main, "Recorded by Backplane at the end of an agent's turn, thread t1: test", &[], true, false).await.unwrap();
        assert_eq!(r.files, vec!["boards/main/main.kicad_pcb", "boards/main/main.kicad_pcb.backplane.json", "mech/case.step"]);
        assert_eq!(r.pushed, "", "no upstream: nothing pushed");
        assert_eq!(git(&main, &["show", "--name-only", "--format=%s", "HEAD"]), "design: main.kicad_pcb edited; and 2 more files\n\nboards/main/main.kicad_pcb\nboards/main/main.kicad_pcb.backplane.json\nmech/case.step");
        assert_eq!(git(&main, &["status", "--porcelain"]), "M firmware/CMakeLists.txt");
        // the code lands the normal way: a commit on the thread's branch carries no board
        git(&wt, &["commit", "-qam", "fw"]);
        assert_eq!(git(&main, &["diff", "--name-only", "main...backplane/lane"]), "firmware/src/main.c");
        git(&main, &["stash", "push", "-q", "-m", "bp-test", "--", "firmware/CMakeLists.txt"]);
        git(&main, &["merge", "-q", "--no-edit", "backplane/lane"]);
        assert_eq!(std::fs::read_to_string(format!("{main}/boards/main/main.kicad_pcb")).unwrap(), "(pcb v2)", "the merge kept main's board");
        assert_eq!(std::fs::read_to_string(format!("{main}/firmware/src/main.c")).unwrap(), "int main(){return 1;}");
        // nothing more to record
        assert_eq!(commit_design(&main, "x", &[], true, false).await.unwrap(), Recorded::default());
        // a design path the thread names from its worktree is main's
        assert_eq!(route(&format!("{wt}/boards/main/main.kicad_pcb")), repo.join("boards").join("main").join("main.kicad_pcb").to_str().unwrap());
        assert_eq!(design_root(&wt), main);
    }

    #[cfg(unix)] #[test] fn two_spellings_of_one_board_are_one_lock_and_one_held_document() {
        let real = crate::plat::tmp::uncreated("samefile-real"); std::fs::create_dir_all(real.join("boards")).unwrap();
        let link = crate::plat::tmp::uncreated("samefile-link"); std::os::unix::fs::symlink(&real, &link).unwrap();
        let (r, l) = (format!("{}/boards/b.kicad_pcb", real.display()), format!("{}/boards/b.kicad_pcb", link.display()));
        std::fs::write(&r, "(pcb)").unwrap();
        assert_eq!(doc_lock(&r), doc_lock(&l), "a symlinked project folder names the same board");
        assert_eq!(same_file(&l), same_file(&r));
        // a document not written yet: its folder resolved, its name kept
        let (rn, ln) = (format!("{}/boards/new.kicad_sch", real.display()), format!("{}/boards/new.kicad_sch", link.display()));
        assert_eq!(doc_lock(&rn), doc_lock(&ln));
        assert_ne!(doc_lock(&r), doc_lock(&rn), "two documents stay two");
        assert_eq!(same_file("/no/such/dir/x.kicad_pcb"), "/no/such/dir/x.kicad_pcb", "nothing there: the path as given");
        let _ = std::fs::remove_file(&link); let _ = std::fs::remove_dir_all(&real);
    }

    #[cfg(unix)] #[tokio::test] async fn a_held_document_named_through_a_symlink_is_still_left_for_its_holder() {
        let (_r, main) = mixed("symheld");
        let link = crate::plat::tmp::uncreated("symheld-link"); std::os::unix::fs::symlink(&main, &link).unwrap();
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(pcb other thread)").unwrap();
        std::fs::write(format!("{main}/boards/main/main.kicad_sch"), "(sch mine)").unwrap();
        // the holder named the board through the link; git names the checkout by its real folder
        let rec = commit_design(&main, "", &[format!("{}/boards/main/main.kicad_pcb", link.display())], false, false).await.unwrap();
        assert_eq!(rec.files, vec!["boards/main/main.kicad_sch"], "the held board is not swept into another thread's commit");
        let _ = std::fs::remove_file(&link);
    }

    #[tokio::test] async fn a_document_another_thread_holds_is_left_for_it_and_main_pushes_to_its_upstream() {
        let (_r, main) = mixed("push");
        let bare = crate::plat::tmp::uncreated("push-remote");
        git(&main, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
        git(&main, &["remote", "add", "origin", bare.to_str().unwrap()]); git(&main, &["push", "-q", "-u", "origin", "main"]);
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(pcb other thread)").unwrap();
        std::fs::write(format!("{main}/boards/main/main.kicad_sch"), "(sch mine)").unwrap();
        let rec = commit_design(&main, "thread t2", &[format!("{main}/boards/main/main.kicad_pcb")], true, false).await.unwrap();
        assert_eq!(rec.files, vec!["boards/main/main.kicad_sch"]);
        assert_eq!(rec.pushed, "origin/main");
        assert_eq!(git(bare.to_str().unwrap(), &["log", "-1", "--format=%s", "main"]), "design: main.kicad_sch edited");
        assert_eq!(git(&main, &["status", "--porcelain"]), "M boards/main/main.kicad_pcb", "the held board waits for its writer");
    }

    #[tokio::test] async fn with_auto_push_off_a_turn_commits_locally_and_pushes_nothing_until_push_is_pressed() {
        let (_r, main) = mixed("nopush");
        let bare = crate::plat::tmp::uncreated("nopush-remote");
        git(&main, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
        git(&main, &["remote", "add", "origin", bare.to_str().unwrap()]); git(&main, &["push", "-q", "-u", "origin", "main"]);
        let before = git(bare.to_str().unwrap(), &["rev-parse", "main"]);
        assert_eq!(unpushed(&main).await, Some((0, "origin/main".into())));
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(pcb local)").unwrap();
        let rec = commit_design(&main, "thread t3", &[], false, false).await.unwrap();
        assert!(!rec.commit.is_empty() && rec.pushed.is_empty(), "committed, not pushed: {rec:?}");
        assert_eq!(git(&main, &["log", "-1", "--format=%s%n%b"]).trim(), "design: main.kicad_pcb edited\nthread t3", "auto-commit is unchanged");
        assert_eq!(git(bare.to_str().unwrap(), &["rev-parse", "main"]), before, "the remote did not move");
        assert_eq!(unpushed(&main).await, Some((1, "origin/main".into())), "the project page says 1 commit not pushed");
        // the page's Push: one deliberate click
        let (top, branch) = main_branch(&main).await.unwrap();
        assert_eq!(push_upstream(&top, &branch).await, "origin/main");
        assert_eq!(git(bare.to_str().unwrap(), &["log", "-1", "--format=%s", "main"]), "design: main.kicad_pcb edited");
        assert_eq!(unpushed(&main).await, Some((0, "origin/main".into())));
        // no upstream: nothing to count or push
        git(&main, &["branch", "-q", "--unset-upstream"]);
        assert_eq!(unpushed(&main).await, None); assert_eq!(push_upstream(&top, &branch).await, "");
    }

    #[tokio::test] async fn by_default_a_turn_commits_on_the_branch_with_a_subject_that_says_what_changed() {
        let (_r, main) = mixed("bydefault");
        let head = git(&main, &["rev-parse", "HEAD"]);
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(kicad_pcb\n (footprint \"R\" (uuid \"f1\"))\n (segment (uuid \"s1\"))\n (segment (uuid \"s2\"))\n)").unwrap();
        std::fs::write(format!("{main}/mech/case.step"), "ISO-10303").unwrap();
        let rec = commit_design(&main, "Recorded by Backplane at the end of an agent's turn, thread t9: Can you test the USB footprint", &[], false, false).await.unwrap();
        assert_eq!(rec.reference, "", "on the branch, as before #1188");
        assert_eq!(git(&main, &["rev-parse", "HEAD^"]), head, "one commit on the branch");
        assert_eq!(git(&main, &["log", "-1", "--format=%s"]), "design: main.kicad_pcb: 1 footprint, 2 tracks added; case.step added");
        assert_eq!(git(&main, &["log", "-1", "--format=%b"]), "Recorded by Backplane at the end of an agent's turn, thread t9: Can you test the USB footprint", "the thread's first words are the body, never the subject");
        assert_eq!(git(&main, &["status", "--porcelain"]), "", "recorded: nothing left uncommitted");
        assert!(git(&main, &["for-each-ref", "refs/backplane/design"]).is_empty(), "no ref of Backplane's own by default");
    }

    /// The branch still has a deleted file, so every later `git status` names it; the reference has it no more.
    #[tokio::test] async fn a_deleted_design_file_does_not_stop_the_records_after_it() {
        let d = crate::plat::tmp::dir("canon-deleted"); let main = d.to_string_lossy().into_owned(); let at = "refs/backplane/design/main"; std::fs::create_dir(d.join("lib")).unwrap();
        let put = |f: &str, t: &str| std::fs::write(d.join("lib").join(f), t).unwrap(); for f in ["a.kicad_mod", "b.kicad_mod"] { put(f, "one") }
        for a in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["config", "commit.gpgsign", "false"], &["add", "-A"], &["commit", "-qm", "before"]] { git(&main, a); }
        let rec = || async { commit_design(&main, "t", &[], false, true).await.map(|r| r.files) }; let has = || git(&main, &["ls-tree", "-r", "--name-only", at]);
        std::fs::remove_file(d.join("lib/a.kicad_mod")).unwrap(); assert_eq!(rec().await, Ok(vec!["lib/a.kicad_mod".to_string()])); assert_eq!(has(), "lib/b.kicad_mod");
        assert_eq!(rec().await, Ok(vec![]), "nothing changed since");
        put("c.kicad_mod", "new"); assert_eq!(rec().await, Ok(vec!["lib/c.kicad_mod".to_string()])); assert_eq!(has(), "lib/b.kicad_mod\nlib/c.kicad_mod");
        // a second one deleted, then the first is back
        std::fs::remove_file(d.join("lib/b.kicad_mod")).unwrap(); assert_eq!(rec().await, Ok(vec!["lib/b.kicad_mod".to_string()]));
        put("a.kicad_mod", "back"); assert_eq!(rec().await, Ok(vec!["lib/a.kicad_mod".to_string()])); assert_eq!(has(), "lib/a.kicad_mod\nlib/c.kicad_mod");
    }

    /// Staged and then deleted, on a branch with no commit: `git status` names it, and there is neither a commit nor a record that has it.
    #[tokio::test] async fn a_deleted_design_file_before_any_commit_is_no_record() {
        let d = crate::plat::tmp::dir("canon-deleted-first"); let main = d.to_string_lossy().into_owned(); std::fs::write(d.join("a.kicad_mod"), "one").unwrap();
        for a in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["config", "commit.gpgsign", "false"], &["add", "-A"]] { git(&main, a); }
        std::fs::remove_file(d.join("a.kicad_mod")).unwrap(); assert_eq!(git(&main, &["status", "--porcelain"]), "AD a.kicad_mod");
        assert_eq!(commit_design(&main, "t", &[], false, true).await, Ok(Recorded::default())); assert_eq!(git(&main, &["for-each-ref", "refs/backplane"]), "", "no commit without a file");
        assert!(!d.join(".git/backplane-design.index").exists(), "no index is left");
        std::fs::write(d.join("b.kicad_mod"), "two").unwrap(); assert_eq!(commit_design(&main, "t", &[], false, true).await.map(|r| r.files), Ok(vec!["b.kicad_mod".to_string()]));
    }

    #[tokio::test] async fn keep_off_my_branch_records_every_change_on_backplanes_ref_and_never_touches_the_branch() {
        let (_r, main) = mixed("offbranch");
        let bare = crate::plat::tmp::uncreated("offbranch-remote");
        git(&main, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
        git(&main, &["remote", "add", "origin", bare.to_str().unwrap()]); git(&main, &["push", "-q", "-u", "origin", "main"]);
        let (head, remote) = (git(&main, &["rev-parse", "HEAD"]), git(bare.to_str().unwrap(), &["rev-parse", "main"]));
        std::fs::write(format!("{main}/firmware/CMakeLists.txt"), "project(fw3)").unwrap(); git(&main, &["add", "firmware/CMakeLists.txt"]); // the person's own staged change stays staged as it was
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(kicad_pcb\n (via (uuid \"v1\"))\n)").unwrap();
        let index = git(&main, &["write-tree"]);
        // auto-push on as well: Backplane's ref is never pushed, and the person's branch is not pushed for them
        let rec = commit_design(&main, "thread t4", &[], true, true).await.unwrap();
        assert_eq!(rec.reference, "refs/backplane/design/main"); assert_eq!(rec.files, vec!["boards/main/main.kicad_pcb"]); assert_eq!(rec.pushed, "");
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), head, "the branch did not move");
        assert_eq!(git(&main, &["write-tree"]), index, "the index is the person's as it was");
        assert_eq!(git(&main, &["status", "--porcelain"]), "M boards/main/main.kicad_pcb\nM  firmware/CMakeLists.txt", "the change stays in the work tree, uncommitted, for the person to commit");
        assert_eq!(git(bare.to_str().unwrap(), &["rev-parse", "main"]), remote, "nothing pushed");
        assert_eq!(git(&main, &["log", "-1", "--format=%s%n%b", "refs/backplane/design/main"]), "design: main.kicad_pcb: 1 via added\nthread t4");
        assert_eq!(git(&main, &["show", "refs/backplane/design/main:boards/main/main.kicad_pcb"]), "(kicad_pcb\n (via (uuid \"v1\"))\n)", "the change is recorded");
        assert_eq!(git(&main, &["rev-parse", "refs/backplane/design/main^"]), head, "on top of the branch");
        // nothing new: nothing recorded
        assert_eq!(commit_design(&main, "thread t4", &[], true, true).await.unwrap(), Recorded::default());
        // the next turn's change grows the chain and names only what it changed
        let tip = git(&main, &["rev-parse", "refs/backplane/design/main"]);
        std::fs::write(format!("{main}/boards/main/main.kicad_sch"), "(kicad_sch\n (wire (pts))\n)").unwrap();
        let rec = commit_design(&main, "thread t4", &[], false, true).await.unwrap();
        assert_eq!(rec.files, vec!["boards/main/main.kicad_sch"]);
        assert_eq!(git(&main, &["rev-parse", "refs/backplane/design/main^"]), tip);
        assert_eq!(git(&main, &["log", "-1", "--format=%s", "refs/backplane/design/main"]), "design: main.kicad_sch: 1 wire added");
        // the person commits when they choose; the next record starts from their commit and keeps the old chain as a second parent
        git(&main, &["commit", "-qam", "my own words"]);
        let (mine, tip) = (git(&main, &["rev-parse", "HEAD"]), git(&main, &["rev-parse", "refs/backplane/design/main"]));
        std::fs::write(format!("{main}/mech/case.step"), "ISO-10303").unwrap();
        commit_design(&main, "thread t4", &[], false, true).await.unwrap();
        assert_eq!(git(&main, &["rev-list", "--parents", "-n1", "refs/backplane/design/main"]).split(' ').skip(1).collect::<Vec<_>>(), [mine.as_str(), tip.as_str()], "nothing recorded is unreachable");
        assert_eq!(git(&main, &["log", "-1", "--format=%s", "refs/backplane/design/main"]), "design: case.step added", "measured from the person's commit");
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), mine);
    }

    #[tokio::test] async fn a_detached_head_is_never_committed_onto_and_kept_off_the_branch_is_recorded_on_its_own_ref() {
        let (_r, main) = mixed("detached");
        git(&main, &["checkout", "-q", "--detach"]); let head = git(&main, &["rev-parse", "HEAD"]);
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(kicad_pcb\n (via (uuid \"v1\"))\n)").unwrap();
        assert_eq!(commit_design(&main, "", &[], false, false).await, Err("the main checkout is not on a branch".into()), "by default: as before");
        let rec = commit_design(&main, "", &[], false, true).await.unwrap();
        assert_eq!(rec.reference, "refs/backplane/design/detached"); assert_eq!(git(&main, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&main, &["rev-parse", "refs/backplane/design/detached^"]), head);
    }

    #[tokio::test] async fn missing_design_identity_preserves_the_index_until_retry() {
        let (repo, main) = mixed("design-ident");
        let top = git(&main, &["rev-parse", "--show-toplevel"]);
        let board = "boards/main/main.kicad_pcb";
        let code = "firmware/src/main.c";
        touch(repo.join(board), "(pcb staged)");
        touch(repo.join(code), "staged code");
        git(&main, &["add", "--", board, code]);
        touch(repo.join(board), "(pcb working)");
        touch(repo.join("new.step"), "new design");
        let head = git(&main, &["rev-parse", "HEAD"]);
        let index = git(&main, &["ls-files", "--stage"]);
        for key in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] {
            // Override one identity for this task only, even on a configured developer machine.
            let mut env = crate::files::git::safe_env(&top).await;
            env.push((key.into(), String::new()));
            let result = crate::files::git::with_safe_env(&top, env, commit_design(&top, "turn", &[], false, false)).await;
            let err = result.unwrap_err();
            assert!(err.contains("--global") && err.contains("--local"), "{key}: {err}");
            assert_eq!(git(&main, &["ls-files", "--stage"]), index, "{key}");
            assert_eq!(git(&main, &["rev-parse", "HEAD"]), head);
            assert_eq!(std::fs::read_to_string(repo.join(board)).unwrap(), "(pcb working)");
        }
        // Isolated config with user.useConfigOnly=true and no repo-local identity also refuses without touching the index,
        // then succeeds on retry after configuring repo-local identity.
        let empty_cfg = tmp("design-ident-cfg");
        let empty_file = empty_cfg.join("empty.gitconfig");
        std::fs::write(&empty_file, "").unwrap();
        git(&main, &["config", "--local", "user.useConfigOnly", "true"]);
        git(&main, &["config", "--local", "--unset-all", "user.name"]);
        git(&main, &["config", "--local", "--unset-all", "user.email"]);
        let isolated = |base: Vec<(String, String)>| {
            let mut env = base;
            let p = empty_file.to_string_lossy().into_owned();
            env.push(("GIT_CONFIG_GLOBAL".into(), p.clone()));
            env.push(("GIT_CONFIG_SYSTEM".into(), p));
            env.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
            env
        };
        let env = isolated(crate::files::git::safe_env(&top).await);
        let err = crate::files::git::with_safe_env(&top, env, commit_design(&top, "turn", &[], false, false)).await.unwrap_err();
        assert!(err.contains("--local"), "{err}");
        assert_eq!(git(&main, &["ls-files", "--stage"]), index, "useConfigOnly preserves staged index");
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), head);
        // Off-branch still records with the Backplane fallback while leaving HEAD and index untouched.
        let env = isolated(crate::files::git::safe_env(&top).await);
        let off = crate::files::git::with_safe_env(&top, env, commit_design(&top, "turn", &[], false, true)).await.unwrap();
        assert_eq!(off.reference, "refs/backplane/design/main");
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&main, &["ls-files", "--stage"]), index, "off-branch preserves staged index");
        assert_eq!(git(&main, &["log", "-1", "--format=%an <%ae>", "refs/backplane/design/main"]), "Backplane <backplane@localhost>");
        // Configure repo-local identity and retry on the branch.
        git(&main, &["config", "--local", "user.name", "Alex"]);
        git(&main, &["config", "--local", "user.email", "alex@example.com"]);
        let env = isolated(crate::files::git::safe_env(&top).await);
        let rec = crate::files::git::with_safe_env(&top, env, commit_design(&top, "turn", &[], false, false)).await.unwrap();
        assert_eq!(rec.files, vec![board, "new.step"]);
        assert_eq!(git(&main, &["log", "-1", "--format=%an <%ae> / %cn <%ce>", "HEAD"]), "Alex <alex@example.com> / Alex <alex@example.com>");
        assert_eq!(git(&main, &["show", "HEAD:boards/main/main.kicad_pcb"]), "(pcb working)");
        assert_eq!(git(&main, &["show", "HEAD:new.step"]), "new design");
        assert_eq!(git(&main, &["diff", "--cached", "--name-only"]), code);
        assert_eq!(git(&main, &["status", "--porcelain"]), format!("M  {code}"));
    }

    #[tokio::test] async fn signing_refusal_preserves_pre_staged_design_edits() {
        let (repo, main) = mixed("design-sign-refusal");
        let top = git(&main, &["rev-parse", "--show-toplevel"]);
        let board = "boards/main/main.kicad_pcb";
        let code = "firmware/src/main.c";
        touch(repo.join(board), "(pcb staged)");
        touch(repo.join(code), "staged code");
        git(&main, &["add", "--", board, code]);
        touch(repo.join(board), "(pcb working)");
        touch(repo.join("new.step"), "new design");
        let head = git(&main, &["rev-parse", "HEAD"]);
        let index = git(&main, &["ls-files", "--stage"]);

        // Pin openpgp format locally so a host gpg.format=ssh cannot sign past the missing program.
        git(&main, &["config", "--local", "commit.gpgsign", "true"]);
        git(&main, &["config", "--local", "gpg.format", "openpgp"]);
        git(&main, &["config", "--local", "gpg.program", "nonexistent-bp-gpg-program"]);
        assert!(commit_design(&top, "turn", &[], false, false).await.is_err());
        assert_eq!(git(&main, &["ls-files", "--stage"]), index, "signing refusal preserves staged board and rolls back untracked intent-to-add");
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), head);
        assert_eq!(std::fs::read_to_string(repo.join(board)).unwrap(), "(pcb working)");
    }

    #[tokio::test] async fn merge_and_conflict_refusals_preserve_the_index() {
        // 1. Merge in progress with conflict on schematic: MERGE_HEAD and unmerged stages survive untouched.
        let (repo, main) = mixed("design-merge-refusal");
        let top = git(&main, &["rev-parse", "--show-toplevel"]);
        let board = "boards/main/main.kicad_pcb";
        let sch = "boards/main/main.kicad_sch";
        let code = "firmware/src/main.c";
        git(&main, &["checkout", "-q", "-b", "side"]);
        touch(repo.join(sch), "(sch side)");
        git(&main, &["add", "--", sch]);
        git(&main, &["commit", "-qm", "side"]);
        git(&main, &["checkout", "-q", "main"]);
        touch(repo.join(sch), "(sch main)");
        git(&main, &["add", "--", sch]);
        git(&main, &["commit", "-qm", "main-sch"]);
        let head_m = git(&main, &["rev-parse", "HEAD"]);
        let merge = std::process::Command::new("git").args(["merge", "--no-commit", "side"]).current_dir(&main).output().unwrap();
        assert!(!merge.status.success(), "expected merge conflict on schematic");
        assert!(repo.join(".git/MERGE_HEAD").exists(), "MERGE_HEAD must exist");
        assert!(!git(&main, &["ls-files", "-u"]).is_empty(), "expected unmerged entries");
        touch(repo.join(board), "(pcb during merge)");
        touch(repo.join("new.step"), "new during merge");
        let conflict_index = git(&main, &["ls-files", "--stage"]);
        assert!(commit_design(&top, "turn", &[], false, false).await.is_err());
        assert_eq!(git(&main, &["ls-files", "--stage"]), conflict_index, "merge refusal preserves index and conflict stages");
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), head_m);

        // 1b. Merge in progress with firmware-only conflict (reaches Git's `commit --only` merge refusal):
        // MERGE_HEAD survives, untracked design file is rolled back, and staged board edits stay intact.
        let (repo_mf, main_mf) = mixed("design-merge-fw-refusal");
        let top_mf = git(&main_mf, &["rev-parse", "--show-toplevel"]);
        git(&main_mf, &["checkout", "-q", "-b", "side"]);
        touch(repo_mf.join(code), "int main(){return 10;}");
        git(&main_mf, &["commit", "-qam", "fw side"]);
        git(&main_mf, &["checkout", "-q", "main"]);
        touch(repo_mf.join(code), "int main(){return 20;}");
        git(&main_mf, &["commit", "-qam", "fw main"]);
        let head_mf = git(&main_mf, &["rev-parse", "HEAD"]);
        let merge_mf = std::process::Command::new("git").args(["merge", "--no-commit", "side"]).current_dir(&main_mf).output().unwrap();
        assert!(!merge_mf.status.success(), "expected merge conflict on firmware");
        assert!(repo_mf.join(".git/MERGE_HEAD").exists());
        touch(repo_mf.join(board), "(pcb staged in merge)");
        git(&main_mf, &["add", "--", board]);
        touch(repo_mf.join(board), "(pcb working in merge)");
        touch(repo_mf.join("new.step"), "untracked in merge");
        let idx_mf = git(&main_mf, &["ls-files", "--stage"]);
        assert!(commit_design(&top_mf, "turn", &[], false, false).await.is_err());
        assert!(repo_mf.join(".git/MERGE_HEAD").exists(), "MERGE_HEAD must survive");
        assert_eq!(git(&main_mf, &["ls-files", "--stage"]), idx_mf, "merge refusal rolls back untracked new.step and preserves staged board");
        assert_eq!(git(&main_mf, &["rev-parse", "HEAD"]), head_mf);

        // 2. Stash-pop conflict on firmware only (no MERGE_HEAD): board still commits and firmware conflict stays intact.
        let (repo2, main2) = mixed("design-fw-conflict");
        let top2 = git(&main2, &["rev-parse", "--show-toplevel"]);
        touch(repo2.join(code), "int main(){return 1;}");
        git(&main2, &["stash", "push", "-q"]);
        touch(repo2.join(code), "int main(){return 2;}");
        git(&main2, &["commit", "-qam", "fw main"]);
        let pop = std::process::Command::new("git").args(["stash", "pop", "-q"]).current_dir(&main2).output().unwrap();
        assert!(!pop.status.success(), "expected firmware stash-pop conflict");
        assert!(!repo2.join(".git/MERGE_HEAD").exists());
        let fw_unmerged = git(&main2, &["ls-files", "-u"]);
        assert!(fw_unmerged.contains(code), "{fw_unmerged}");
        touch(repo2.join(board), "(pcb during fw conflict)");
        let rec = commit_design(&top2, "turn", &[], false, false).await.unwrap();
        assert_eq!(rec.files, vec![board]);
        assert_eq!(git(&main2, &["show", &format!("HEAD:{board}")]), "(pcb during fw conflict)");
        assert_eq!(git(&main2, &["ls-files", "-u"]), fw_unmerged, "firmware conflict stages preserved");

        // 3. Stash-pop conflict on a design file (no MERGE_HEAD): refused so conflict markers are never committed.
        let (repo3, main3) = mixed("design-board-conflict");
        let top3 = git(&main3, &["rev-parse", "--show-toplevel"]);
        touch(repo3.join(board), "(pcb stash)");
        git(&main3, &["stash", "push", "-q"]);
        touch(repo3.join(board), "(pcb main)");
        git(&main3, &["commit", "-qam", "pcb main"]);
        let pop3 = std::process::Command::new("git").args(["stash", "pop", "-q"]).current_dir(&main3).output().unwrap();
        assert!(!pop3.status.success(), "expected board stash-pop conflict");
        let head3 = git(&main3, &["rev-parse", "HEAD"]);
        let idx3 = git(&main3, &["ls-files", "--stage"]);
        assert!(commit_design(&top3, "turn", &[], false, false).await.is_err());
        assert_eq!(git(&main3, &["rev-parse", "HEAD"]), head3);
        assert_eq!(git(&main3, &["ls-files", "--stage"]), idx3);
    }

    #[tokio::test] async fn special_design_index_states_preserve_staged_edits_and_paths() {
        let (repo, main) = mixed("design-special-states");
        let top = git(&main, &["rev-parse", "--show-toplevel"]);
        let board = "boards/main/main.kicad_pcb";
        let sch = "boards/main/main.kicad_sch";

        // 1. Staged-only edit where working tree matches HEAD (HEAD=A, index=B, wt=A):
        // no-op commit leaves staged B alone, and committing sch leaves staged B alone.
        touch(repo.join(board), "(pcb staged only)");
        git(&main, &["add", "--", board]);
        touch(repo.join(board), "(pcb)");
        assert_eq!(commit_design(&top, "turn", &[], false, false).await.unwrap(), Recorded::default());
        assert_eq!(git(&main, &["show", &format!(":{board}")]), "(pcb staged only)");
        touch(repo.join(sch), "(sch updated)");
        let rec = commit_design(&top, "turn", &[], false, false).await.unwrap();
        assert_eq!(rec.files, vec![sch]);
        assert_eq!(git(&main, &["show", &format!(":{board}")]), "(pcb staged only)");
        assert_eq!(git(&main, &["show", &format!("HEAD:{sch}")]), "(sch updated)");
        git(&main, &["reset", "-q", "HEAD", "--", board]);

        // 2. Staged new design file then deleted from disk (`AD`) must not block unrelated design commits,
        // and a deleted intent-to-add file (` D` absent from HEAD) must not cause permanent errors.
        touch(repo.join("boards/main/temp.kicad_sch"), "(temp)");
        git(&main, &["add", "--", "boards/main/temp.kicad_sch"]);
        std::fs::remove_file(repo.join("boards/main/temp.kicad_sch")).unwrap();
        touch(repo.join("boards/main/ita.kicad_sch"), "(ita)");
        git(&main, &["add", "-N", "--", "boards/main/ita.kicad_sch"]);
        std::fs::remove_file(repo.join("boards/main/ita.kicad_sch")).unwrap();
        assert_eq!(commit_design(&top, "turn", &[], false, false).await.unwrap(), Recorded::default());
        touch(repo.join(board), "(pcb after AD+ita)");
        let rec = commit_design(&top, "turn", &[], false, false).await.unwrap();
        assert_eq!(rec.files, vec![board]);
        assert_eq!(git(&main, &["show", &format!("HEAD:{board}")]), "(pcb after AD+ita)");
        git(&main, &["rm", "--cached", "-q", "--", "boards/main/temp.kicad_sch", "boards/main/ita.kicad_sch"]);

        // 2b. `git rm --cached` on a design file (both non-ignored `D `+`??` and gitignored `D ` with edits):
        // must neither fail, undo the staged removal, nor commit the gitignored file.
        touch(repo.join("boards/main/local.kicad_prl"), "{\"v\":1}");
        touch(repo.join("boards/main/untrack.step"), "step v1");
        git(&main, &["add", "--", "boards/main/local.kicad_prl", "boards/main/untrack.step"]);
        git(&main, &["commit", "-qm", "add prl and step"]);
        touch(repo.join(".gitignore"), "boards/main/local.kicad_prl\n");
        git(&main, &["add", ".gitignore"]);
        git(&main, &["commit", "-qm", "ignore prl"]);
        git(&main, &["rm", "--cached", "-q", "--", "boards/main/local.kicad_prl", "boards/main/untrack.step"]);
        touch(repo.join("boards/main/local.kicad_prl"), "{\"v\":2-ignored}");
        let idx_rm = git(&main, &["ls-files", "--stage"]);
        assert_eq!(commit_design(&top, "turn", &[], false, false).await.unwrap(), Recorded::default());
        assert_eq!(git(&main, &["ls-files", "--stage"]), idx_rm, "staged untracks preserved when nothing else changed");
        touch(repo.join(board), "(pcb with staged untracks)");
        let rec = commit_design(&top, "turn", &[], false, false).await.unwrap();
        assert_eq!(rec.files, vec![board]);
        assert_eq!(git(&main, &["show", "HEAD:boards/main/local.kicad_prl"]), "{\"v\":1}", "ignored file edit not committed");
        assert!(git(&main, &["diff", "--cached", "--name-status"]).contains("D\tboards/main/local.kicad_prl"), "staged removal of prl preserved");
        assert!(git(&main, &["diff", "--cached", "--name-status"]).contains("D\tboards/main/untrack.step"), "staged removal of step preserved");
        git(&main, &["reset", "-q", "HEAD", "--", "boards/main/local.kicad_prl", "boards/main/untrack.step"]);
        git(&main, &["checkout", "--", "boards/main/local.kicad_prl"]);

        // 3. Literal pathspec matching: untracked `mech/[ab].step` must not sweep in a tracked, modified
        // sibling `mech/b.step` held by another thread via `skip`.
        touch(repo.join("mech/b.step"), "tracked step v1");
        git(&main, &["add", "--", "mech/b.step"]);
        git(&main, &["commit", "-qm", "add mech/b.step"]);
        touch(repo.join("mech/b.step"), "tracked step held by other thread");
        touch(repo.join("mech/[ab].step"), "literal bracket step");
        let skip_b = format!("{top}/mech/b.step");
        let rec = commit_design(&top, "turn", &[skip_b], false, false).await.unwrap();
        assert_eq!(rec.files, vec!["mech/[ab].step"]);
        assert_eq!(git(&main, &["show", "HEAD:mech/[ab].step"]), "literal bracket step");
        assert_eq!(git(&main, &["show", "HEAD:mech/b.step"]), "tracked step v1", "sibling matched by glob must not be swept in");
        git(&main, &["checkout", "--", "mech/b.step"]);

        // 3b. Long commit body (>4096 bytes) uses `-F` cleanly, and `AM` / live ` A` commit working-tree state.
        touch(repo.join("boards/main/am.kicad_pcb"), "(am staged)");
        git(&main, &["add", "--", "boards/main/am.kicad_pcb"]);
        touch(repo.join("boards/main/am.kicad_pcb"), "(am working)");
        touch(repo.join("mech/live_ita.step"), "live ita");
        git(&main, &["add", "-N", "--", "mech/live_ita.step"]);
        let long_body = "x".repeat(5000);
        let rec = commit_design(&top, &long_body, &[], false, false).await.unwrap();
        assert_eq!(rec.files, vec!["boards/main/am.kicad_pcb", "mech/live_ita.step"]);
        assert_eq!(git(&main, &["show", "HEAD:boards/main/am.kicad_pcb"]), "(am working)");
        assert_eq!(git(&main, &["show", "HEAD:mech/live_ita.step"]), "live ita");
        assert!(git(&main, &["log", "-1", "--format=%b"]).contains(&long_body));

        // 4. Held `.git/index.lock` refuses before moving HEAD or corrupting the index.
        touch(repo.join(board), "(pcb locked)");
        let head_l = git(&main, &["rev-parse", "HEAD"]);
        let idx_l = git(&main, &["ls-files", "--stage"]);
        let lock = repo.join(".git/index.lock");
        std::fs::write(&lock, "").unwrap();
        assert!(commit_design(&top, "turn", &[], false, false).await.is_err());
        std::fs::remove_file(&lock).unwrap();
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), head_l, "index.lock must not move HEAD");
        assert_eq!(git(&main, &["ls-files", "--stage"]), idx_l);

        // 5. Unborn branch with staged firmware commits only the design file and preserves staged firmware.
        let u = tmp("design-unborn");
        let u_main = u.to_str().unwrap().to_string();
        git(&u_main, &["init", "-q", "-b", "main"]);
        git(&u_main, &["config", "user.name", "Alex"]);
        git(&u_main, &["config", "user.email", "alex@example.com"]);
        touch(u.join("firmware/src/main.c"), "int main(){}");
        git(&u_main, &["add", "--", "firmware/src/main.c"]);
        touch(u.join(board), "(pcb first)");
        let rec = commit_design(&u_main, "turn", &[], false, false).await.unwrap();
        assert_eq!(rec.files, vec![board]);
        assert_eq!(git(&u_main, &["show", &format!("HEAD:{board}")]), "(pcb first)");
        assert_eq!(git(&u_main, &["diff", "--cached", "--name-only"]), "firmware/src/main.c");
    }

    #[tokio::test] async fn the_thread_is_a_trailer_and_the_commit_is_the_repositorys_own_identity_on_or_off_the_branch() {
        let (_r, main) = mixed("trailer");
        // whoever git says commits here (the repository's config, or the environment over it): the hub's own commits must be that identity
        let who = |r: &str| git(&main, &["log", "-1", "--format=%an <%ae> / %cn <%ce>", r]);
        let ident = |k: &str| { let o = std::process::Command::new("git").args(["var", k]).current_dir(&main).output().unwrap(); let l = String::from_utf8_lossy(&o.stdout).to_string(); l.rsplitn(3, ' ').nth(2).unwrap_or("").to_string() };
        let want = format!("{} / {}", ident("GIT_AUTHOR_IDENT"), ident("GIT_COMMITTER_IDENT"));
        assert!(!want.contains("backplane@localhost") && want.contains('@'), "{want}");
        let body = crate::agents::design::design_body("t1794981671-222", "Can you test the USB footprint", "turn", "");
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(kicad_pcb (via (uuid \"v1\")))").unwrap();
        commit_design(&main, &body, &[], false, false).await.unwrap();
        let trailer = |r: &str| git(&main, &["log", "-1", "--format=%(trailers:key=Backplane-Thread,valueonly)", r]);
        assert_eq!(trailer("HEAD"), "t1794981671-222", "machine-findable by a fixed key");
        assert!(!git(&main, &["log", "-1", "--format=%s", "HEAD"]).contains("USB"), "the first message is not the subject");
        assert_eq!(who("HEAD"), want, "on the branch: the repository's identity, as before");
        std::fs::write(format!("{main}/boards/main/main.kicad_pcb"), "(kicad_pcb (via (uuid \"v1\")) (via (uuid \"v2\")))").unwrap();
        commit_design(&main, &body, &[], false, true).await.unwrap();
        assert_eq!(trailer("refs/backplane/design/main"), "t1794981671-222");
        assert_eq!(who("refs/backplane/design/main"), want, "off the branch: the same identity (in the Backplane repository, i2cjak <build@amemb.com>), never Backplane's");
    }

    #[tokio::test] async fn an_older_worktree_brings_its_board_back_with_a_backup() {
        let (_r, main) = mixed("back");
        let wt = format!("{main}/.backplane/worktrees/old");
        git(&main, &["worktree", "add", "-q", "-b", "backplane/old", &wt]);
        // the older way: the thread edited its worktree's board
        std::fs::write(format!("{wt}/boards/main/main.kicad_pcb"), "(pcb from the worktree)").unwrap();
        std::fs::write(format!("{wt}/firmware/src/main.c"), "code stays").unwrap();
        assert_eq!(worktree_changes(&main, &wt), vec!["boards/main/main.kicad_pcb"]);
        let (bk, files) = bring_back(&main, &wt, "t-old", "20261110-120000").unwrap();
        assert_eq!(files, vec!["boards/main/main.kicad_pcb"]);
        assert_eq!(std::fs::read_to_string(format!("{bk}/main/boards/main/main.kicad_pcb")).unwrap(), "(pcb)", "main's copy is backed up first");
        assert_eq!(std::fs::read_to_string(format!("{bk}/worktree/boards/main/main.kicad_pcb")).unwrap(), "(pcb from the worktree)");
        assert_eq!(std::fs::read_to_string(format!("{main}/boards/main/main.kicad_pcb")).unwrap(), "(pcb from the worktree)");
        assert_eq!(std::fs::read_to_string(format!("{main}/firmware/src/main.c")).unwrap(), "int main(){}", "code is not moved");
        assert!(worktree_changes(&main, &wt).is_empty());
        assert_eq!(git(&main, &["status", "--porcelain"]), "M boards/main/main.kicad_pcb", "the backup sits under .backplane, out of git's sight");
    }

    #[tokio::test] async fn vanished_untracked_design_file_does_not_abort_commit() {
        let (repo, main) = mixed("vanished-untracked");
        let kept_untracked = "boards/main/mfg/gerbers/keep.gbr";
        let vanished_untracked = "boards/main/mfg/gerbers/board-job.gbrjob";
        let tracked_deleted = "boards/main/old.kicad_sch";
        touch(repo.join(kept_untracked), "G04 keep*");
        // Verify filter_existing_untracked drops vanished untracked paths from both lists while preserving
        // existing untracked files and tracked deletions (which are not in `untracked`).
        let mut untracked = vec![kept_untracked.to_string(), vanished_untracked.to_string(), "boards/main/skipped.kicad_pcb".to_string()];
        let mut files = vec![
            "boards/main/main.kicad_pcb".to_string(),
            tracked_deleted.to_string(),
            kept_untracked.to_string(),
            vanished_untracked.to_string(),
        ];
        let removed = filter_existing_untracked(&main, &mut untracked, &mut files).unwrap();
        assert_eq!(removed, 1);
        assert_eq!(untracked, vec![kept_untracked]);
        assert_eq!(files, vec!["boards/main/main.kicad_pcb", tracked_deleted, kept_untracked]);

        // End-to-end: when a temp untracked file is removed before commit, the remaining design change still commits cleanly.
        touch(repo.join("boards/main/main.kicad_pcb"), "(pcb updated)");
        touch(repo.join(vanished_untracked), "{}");
        std::fs::remove_file(repo.join(vanished_untracked)).unwrap();
        let rec = commit_design(&main, "turn", &[], false, false).await.unwrap();
        assert!(rec.files.contains(&"boards/main/main.kicad_pcb".to_string()), "{:?}", rec.files);
        assert!(rec.files.contains(&kept_untracked.to_string()), "{:?}", rec.files);
        assert!(!rec.files.contains(&vanished_untracked.to_string()), "{:?}", rec.files);
    }

    #[tokio::test] async fn a_temp_file_of_a_write_under_way_is_in_no_design_commit() {
        use crate::files::syncsafe::tests::{a_write_under_way, git as run_git, holds_no_temps};
        // on the branch, and beside it
        for off in [false, true] {
            let d = a_write_under_way("canon-temps"); let main = d.to_string_lossy().into_owned(); let what = format!("off the branch {off}");
            commit_design(&main, "t", &[], false, off).await.unwrap(); let at = if off { crate::files::snapshot::design_ref("main") } else { "HEAD".into() };
            holds_no_temps(&run_git(&d, &["ls-tree", "-r", "--name-only", &at]), &["lib.pretty/"], &what);
            // one an earlier design commit took in, and gone since
            let f = d.join("lib.pretty/.later.kicad_mod.bp-tmp-5-5"); std::fs::write(&f, "half").unwrap();
            if off {
                let tree = { let i = d.join(".git/x.index"); let g = |a: &[&str]| { let o = std::process::Command::new("git").args(a).current_dir(&*d).env("GIT_INDEX_FILE", &i).output().unwrap(); assert!(o.status.success(), "{o:?}"); String::from_utf8_lossy(&o.stdout).trim().to_string() }; g(&["read-tree", &at]); g(&["add", "-f", "lib.pretty/.later.kicad_mod.bp-tmp-5-5"]); g(&["write-tree"]) };
                let c = run_git(&d, &["commit-tree", "-m", "before", "-p", &at, &tree]); run_git(&d, &["update-ref", &at, c.trim()]);
            } else { run_git(&d, &["add", "-f", "lib.pretty/.later.kicad_mod.bp-tmp-5-5"]); run_git(&d, &["commit", "-qm", "before"]); }
            std::fs::remove_file(&f).unwrap(); std::fs::write(d.join("lib.pretty/a.kicad_mod"), "three").unwrap();
            commit_design(&main, "t", &[], false, off).await.unwrap(); let has = run_git(&d, &["ls-tree", "-r", "--name-only", &at]); assert!(!has.contains(".later."), "{what}: {has}"); holds_no_temps(&has, &["lib.pretty/"], &what);
        }
    }
}
