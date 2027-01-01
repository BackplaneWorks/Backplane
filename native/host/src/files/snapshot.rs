//! Every project is a git repository, and the hub snapshots it before an agent can change it (#1163: a review request on a copied-in
//! KiCad project that was no repository removed most of the board, and nothing could bring it back).
//!
//! - `ensure_repo`: a project folder that is in no repository is made one, its existing files committed first ("Backplane: snapshot of
//!   existing work before first use") with a default .gitignore for KiCad's scratch and build outputs. Files over `BIG` are left out and
//!   named, never silently. A home folder, the filesystem root, or a folder of more than `MAX_FILES` files is not made a repository (said).
//! - `snapshot`: the whole work tree (tracked and untracked, not ignored, not over `BIG`) as a commit, taken by the hub before an agent turn
//!   and before the turn's first write. In a repository Backplane made it is a commit on the checked-out branch; in one the person had
//!   already, it is a commit on a ref of its own (`refs/backplane/snapshots/<thread>/<n>`, parent HEAD), so the person's branch, index and
//!   stash are never touched. Either way `snap_ref(thread, n)` names it, and nothing is stashed, reset or discarded.
//! - `off_branch` (Settings > Threads and git > Git > Keep Backplane's commits off my branch, `git.off_branch`, off by default: #1188): every
//!   commit above goes on a ref of Backplane's own instead, even in a repository Backplane made (its first commit is `FIRST_REF`, the
//!   branch left unborn), and the design commits of kicad/canonical.rs go on `design_ref(branch)` (`record_on_ref`). The person's branch,
//!   index and work tree are never written; /restore, the snapshots and the KiCad history work the same.
//! - `restore`: the work tree as a snapshot had it, made as a new snapshot after the current state is snapshotted first: nothing is lost
//!   either way.
//! - Review requests run read-only (`is_review`), and a mass deletion is counted (`count_items`, `mass_loss`).
//!
//! Git runs with the hub's safe environment (no hooks, no repository filters: files/git.rs `SAFE`), through a private index, as
//! Backplane (`AUTHOR`), so a machine where git was never told a name still gets its snapshots.
use super::{git::{self, Ran}, reach::{self, Silent}};
use std::path::Path;

/// A file larger than this is left out of a snapshot (and named in its note).
pub const BIG: u64 = 50 * 1024 * 1024;
/// A folder with more files than this (outside ignored folders) is not made a repository on its own.
pub const MAX_FILES: usize = 50_000;
/// Who the hub's snapshot commits are by.
pub const AUTHOR: [(&str, &str); 4] = [("GIT_AUTHOR_NAME", "Backplane"), ("GIT_AUTHOR_EMAIL", "backplane@localhost"), ("GIT_COMMITTER_NAME", "Backplane"), ("GIT_COMMITTER_EMAIL", "backplane@localhost")];
/// The first commit of a repository Backplane made.
pub const FIRST: &str = "Backplane: snapshot of existing work before first use";
/// Where a repository Backplane made keeps its first commit when the branch is the person's alone (`off_branch`).
pub const FIRST_REF: &str = "refs/backplane/first";
/// The ref the design commits of a branch go on when they are kept off it (`off_branch`): `refs/backplane/design/<branch>`.
pub fn design_ref(branch: &str) -> String { format!("refs/backplane/design/{branch}") }
/// The git config key that marks a repository Backplane made (its snapshots go on the branch).
pub const OWNED_KEY: &str = "backplane.created";
/// The .gitignore a repository Backplane makes starts with (appended to one the folder already has, once).
pub const GITIGNORE: &str = "# Backplane: KiCad's scratch, local history and build outputs (added when Backplane made this a git repository)
*-backups/
_autosave-*
\\#auto_saved_files\\#
*.lck
~*.lck
*-bak
*.bak
fp-info-cache
*.kicad_prl
.history/
build/
target/
node_modules/
__pycache__/
*.pyc
.DS_Store
Thumbs.db
";

/// Serializes the hub's own git writes on one repository (snapshots, restores, the design commits of agents/design.rs): two of them at
/// once would race for `index.lock`.
pub async fn repo_lock(top: &str) -> tokio::sync::OwnedMutexGuard<()> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> = std::sync::OnceLock::new();
    let key = crate::files::kicad::canonical::same_file(top);
    let m = { let mut g = M.get_or_init(Default::default).lock().unwrap(); g.entry(key).or_default().clone() };
    m.lock_owned().await
}

/// git with the safe environment, an optional private index, and Backplane as author and committer.
async fn g(cwd: &str, idx: Option<&str>, args: &[&str]) -> Ran {
    let mut env: Vec<(&str, &str)> = AUTHOR.to_vec();
    if let Some(i) = idx { env.push(("GIT_INDEX_FILE", i)) }
    git::run_env(cwd, args, &env).await
}
/// `g` with raw bytes fed on stdin (e.g. `git --literal-pathspecs add -A --pathspec-from-file=- --pathspec-file-nul`).
async fn g_in(cwd: &str, idx: Option<&str>, args: &[&str], stdin: &[u8]) -> Ran {
    let mut env: Vec<(&str, &str)> = AUTHOR.to_vec();
    if let Some(i) = idx { env.push(("GIT_INDEX_FILE", i)) }
    git::run_env_in(cwd, args, &env, stdin).await
}
/// Read-only git plumbing that never invokes repository clean/smudge filters (no `safe_env` spawn).
async fn g_ro(cwd: &str, args: &[&str]) -> Ran { git::proc_ro("git", args, cwd, &[]).await }
/// Write git plumbing (`commit-tree`, `update-ref`) that never invokes repository clean/smudge filters.
async fn g_fast(cwd: &str, args: &[&str]) -> Ran { git::proc("git", args, cwd, &AUTHOR).await }
fn ok(r: Ran, what: &str) -> Result<String, String> { if r.code == 0 { Ok(r.out.trim().to_string()) } else { Err(format!("git {what}: {}", r.out.trim())) } }
/// `write-tree`'s id (git.rs `tree_id`).
fn tree_ok(r: Ran) -> Result<String, String> { ok(r, "write-tree").map(|s| git::id_line(&s)) }

/// The top of the repository `dir` is in, None when it is in none. Kept from the last time while nothing about it changed (`git::dirs_of`).
pub async fn top_of(dir: &str) -> Result<Option<String>, Silent> {
    if dir.is_empty() || !reach::ask(dir).await? { return Ok(None) }
    if let Some(d) = git::dirs_of(dir).await? { return Ok(Some(d.real_top)) }
    // no repository, or a git too old for all `dirs_of` asks
    let r = g_ro(dir, &["rev-parse", "--show-toplevel"]).await;
    Ok((r.code == 0 && !r.out.trim().is_empty()).then(|| r.out.trim().to_string()))
}
/// Whether Backplane made this repository (`ensure_repo`): its snapshots are commits on its branch.
#[cfg(test)]
pub async fn owned(top: &str) -> bool { g_ro(top, &["config", "--bool", OWNED_KEY]).await.answer() == "true" }

/// The ref of a thread's snapshot before its turn `n`.
pub fn snap_ref(thread: &str, n: u64) -> String { format!("refs/backplane/snapshots/{}/{n}", git::b64url(thread)) }
fn snap_prefix(thread: &str) -> String { format!("refs/backplane/snapshots/{}/", git::b64url(thread)) }
/// The ref of the state before a thread's revert `n` (`keep`).
pub fn revert_ref(thread: &str, n: u64) -> String { format!("{}revert-{n}", snap_prefix(thread)) }
fn revert_number(reference: &str) -> Option<u64> { reference.rsplit('/').next()?.strip_prefix("revert-")?.parse().ok() }
/// The number of the thread's last revert that kept something; 0 for none.
pub async fn last_revert(top: &str, thread: &str) -> Result<u64, String> {
    Ok(ok(g_ro(top, &["for-each-ref", "--format=%(refname)", &snap_prefix(thread)]).await, "for-each-ref")?.lines().filter_map(revert_number).max().unwrap_or(0))
}
/// `swap::worktree_name`, for a sentence.
pub fn worktree_name(top: &str) -> Result<String, String> { super::swap::worktree_name(Path::new(top)).map_err(|e| format!("which worktree this is could not be read ({e})")) }
/// The folder a revert changed, as `keep` wrote it in its commit (`worktree_name`). A commit that does not say it is an error, not the main folder.
pub async fn revert_in(top: &str, reference: &str) -> Result<String, String> {
    let c = ok(g_ro(top, &["cat-file", "commit", reference]).await, "cat-file")?; let l = c.rsplit('\n').next().unwrap_or("");
    if l == IN_MAIN { Ok(String::new()) } else { l.strip_prefix(IN).filter(|w| !w.is_empty()).map(str::to_string).ok_or_else(|| format!("{reference} does not say which folder it was")) }
}
const IN: &str = "Worktree: "; const IN_MAIN: &str = "Main folder";
/// The snapshots a thread has: (turn number, commit), oldest first.
pub async fn snaps(top: &str, thread: &str) -> Vec<(u64, String)> {
    let r = g_ro(top, &["for-each-ref", "--format=%(refname) %(objectname)", &snap_prefix(thread)]).await;
    let mut v: Vec<(u64, String)> = r.out.lines().filter_map(|l| { let (name, c) = l.split_once(' ')?; Some((name.rsplit('/').next()?.parse().ok()?, c.trim().to_string())) }).collect();
    v.sort(); v
}
/// The next turn number of a thread's snapshots.
pub async fn next_turn(top: &str, thread: &str) -> u64 { snaps(top, thread).await.last().map_or(1, |(n, _)| n + 1) }

/// Why a folder is not made a repository on its own, None when it may be.
pub fn not_a_project(dir: &Path, user_home: Option<&Path>) -> Option<String> {
    let d = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    if d.parent().is_none() { return Some("it is the filesystem's root".into()) }
    if let Some(h) = user_home { if h.canonicalize().ok().as_deref() == Some(d.as_path()) { return Some("it is your home folder".into()) } }
    // a system or temporary folder itself (a folder inside one, such as a test's project, may be one)
    let tmp = std::env::temp_dir(); let tmp = tmp.canonicalize().unwrap_or(tmp);
    let sys = ["/tmp", "/var/tmp", "/usr", "/etc", "/var", "/opt", "/bin", "/Applications", "/System", "/Library", "C:\\Windows", "C:\\Program Files", "C:\\Program Files (x86)"];
    if d == tmp || sys.iter().any(|x| Path::new(x).canonicalize().ok().as_deref() == Some(d.as_path())) { return Some("it is a system folder".into()) }
    let n = count_files(&d, MAX_FILES + 1);
    if n > MAX_FILES { return Some(format!("it has more than {MAX_FILES} files")) }
    None
}
/// Files under `dir` (KiCad's backups, build outputs and dot folders not counted), stopping at `cap`.
fn count_files(dir: &Path, cap: usize) -> usize {
    let mut n = 0; let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() { if !name.starts_with('.') && !name.ends_with("-backups") && !matches!(name.as_str(), "node_modules" | "target" | "build") && !crate::plat::tcc_protected_dir(&e.path()) { stack.push(e.path()) } }
            else { n += 1; if n >= cap { return n } }
        }
    }
    n
}

/// What `ensure_repo` did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Ensured { pub top: String, pub made: bool, pub commit: String, pub skipped: Vec<String>, pub not_made: String, /** the first commit is on `FIRST_REF`, not the branch */ pub off_branch: bool }
impl Ensured {
    /// The line the thread (or project) shows, "" when there is nothing to say.
    pub fn line(&self) -> String {
        if !self.not_made.is_empty() { return format!("Not made a git repository: {}. Backplane cannot snapshot this folder before agents change it.", self.not_made) }
        if !self.made { return String::new() }
        format!("Made this folder a git repository and committed the work already in it as {} (\"{FIRST}\"{}), so every agent change can be undone.{}", self.commit, if self.off_branch { format!(", on {FIRST_REF}; the branch is left to you") } else { String::new() }, skipped_note(&self.skipped))
    }
}
/// The note for files a snapshot left out.
pub fn skipped_note(skipped: &[String]) -> String { big_note("Left out", skipped) }
fn big_note(what: &str, files: &[String]) -> String { if files.is_empty() { String::new() } else { format!(" {what}, over {} MB each: {}.", BIG / 1024 / 1024, some(files)) } }

/// Resolve the local exclude file for `gd` (`$GIT_COMMON_DIR/info/exclude` for linked worktrees, else `<gd>/info/exclude`).
fn exclude_path_for(gd: &str) -> std::path::PathBuf {
    let gd_p = Path::new(gd);
    if let Ok(c) = std::fs::read_to_string(gd_p.join("commondir")) {
        let c = c.trim();
        if !c.is_empty() {
            let base = if Path::new(c).is_absolute() { std::path::PathBuf::from(c) } else { gd_p.join(c) };
            return base.join("info/exclude");
        }
    }
    gd_p.join("info/exclude")
}

/// Idempotently append `/.backplane/` to the repository's local `.git/info/exclude` without modifying
/// tracked `.gitignore`, preserving raw bytes (including non-UTF-8) and never clobbering on I/O errors.
fn ensure_local_exclude(gd: &str) {
    use std::io::Write;
    let excl = exclude_path_for(gd);
    if let Some(d) = excl.parent() {
        if std::fs::create_dir_all(d).is_err() { return }
    }
    let existing = match std::fs::read(&excl) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return,
    };
    let has_entry = existing.split(|&b| b == b'\n').any(|line| {
        let mut s = line;
        while s.first().is_some_and(|b| b.is_ascii_whitespace()) { s = &s[1..]; }
        while s.last().is_some_and(|b| b.is_ascii_whitespace()) { s = &s[..s.len() - 1]; }
        s == b"/.backplane/"
    });
    if !has_entry {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&excl) {
            let prefix = if !existing.is_empty() && !existing.ends_with(b"\n") { b"\n/.backplane/\n".as_slice() } else { b"/.backplane/\n".as_slice() };
            let _ = f.write_all(prefix);
        }
    }
}

/// Whether `old_head..new_head` touched any `.gitignore` file or removed tracked paths (e.g. `git rm --cached`,
/// which could leave newly-ignored files in the persistent turn index). Conservative: returns `true` on failure.
async fn head_changed_gitignore(top: &str, old_head: &str, new_head: &str) -> bool {
    if old_head.is_empty() || new_head.is_empty() { return true }
    let r = g_ro(top, &["diff", "--name-status", old_head, new_head]).await;
    if r.code != 0 { return true }
    r.out.lines().any(|line| {
        let mut parts = line.split('\t');
        let status = parts.next().unwrap_or("");
        if status.starts_with('D') || status.starts_with('R') {
            return true;
        }
        parts.any(|p| p == ".gitignore" || p.ends_with("/.gitignore"))
    })
}

/// A folder's .gitignore with Backplane's lines after its own; None when it has them. Its own bytes stay as they are, whatever their encoding, but for
/// UTF-16 (what `>` writes in Windows PowerShell): git reads no line of such a file, so it becomes UTF-8 with the same lines.
fn gitignore_with_ours(have: &[u8]) -> Option<Vec<u8>> {
    let wide = |of: fn([u8; 2]) -> u16| (have.len() % 2 == 0).then(|| String::from_utf16(&have[2..].chunks_exact(2).map(|c| of([c[0], c[1]])).collect::<Vec<_>>()).ok()).flatten();
    let utf16 = if have.starts_with(&[0xff, 0xfe]) { wide(u16::from_le_bytes) } else if have.starts_with(&[0xfe, 0xff]) { wide(u16::from_be_bytes) } else { None };
    let mut out = utf16.map_or_else(|| have.to_vec(), String::into_bytes);
    let mark = b"# Backplane: KiCad's scratch"; if out.windows(mark.len()).any(|w| w == mark) { return None }
    if !out.is_empty() { if !out.ends_with(b"\n") { out.push(b'\n') } out.push(b'\n') }
    out.extend_from_slice(GITIGNORE.as_bytes()); Some(out)
}

/// The folder `root` is a git repository afterwards, or says why not. A folder already inside a repository is left as it is (its
/// uncommitted work is the next `snapshot`'s, with `/.backplane/` excluded locally in `.git/info/exclude`). One that is in none: `git init`, the default .gitignore, `/.backplane/` excluded, and a
/// first commit of everything there (huge files left out, named): on the branch, or with `off_branch` on `FIRST_REF` (the branch unborn).
pub async fn ensure_repo(root: &str, user_home: Option<&Path>, off_branch: bool) -> Result<Ensured, String> {
    if crate::copy::on() { return Err("a hub on a copy makes no repositories".into()) }
    if root.is_empty() || !reach::ask(root).await? { return Err(format!("{root} is not a folder")) }
    if let Some(top) = top_of(root).await? {
        if let Ok(gd) = git_dir_fast(&top).await { ensure_local_exclude(&gd); }
        return Ok(Ensured { top, ..Default::default() })
    }
    let (r2, h2) = (std::path::PathBuf::from(root), user_home.map(Path::to_path_buf));
    if let Some(why) = tokio::task::spawn_blocking(move || not_a_project(&r2, h2.as_deref())).await.unwrap_or(None) { return Ok(Ensured { not_made: why, ..Default::default() }) }
    let _l = repo_lock(root).await;
    if let Some(top) = top_of(root).await? {
        if let Ok(gd) = git_dir_fast(&top).await { ensure_local_exclude(&gd); }
        return Ok(Ensured { top, ..Default::default() })
    } // made meanwhile
    ok(g(root, None, &["init", "-q"]).await, "init")?;
    ok(g(root, None, &["config", OWNED_KEY, "true"]).await, "config")?;
    let top = top_of(root).await?.ok_or("git init made no repository")?;
    if let Ok(gd) = git_dir_fast(&top).await { ensure_local_exclude(&gd); }
    let gi = Path::new(root).join(".gitignore");
    match crate::kept::read(&gi) {
        Ok(have) => if let Some(text) = gitignore_with_ours(&have.unwrap_or_default()) { std::fs::write(&gi, text).map_err(|e| format!("could not write .gitignore: {e}"))?; },
        Err(e) => eprintln!("snapshot: {} could not be read, so it is left as it is: {e}", gi.display()),
    }
    if off_branch {
        let (tree, big) = work_tree(&top, "first").await?;
        let c = ok(g(&top, None, &["commit-tree", "--no-gpg-sign", "-m", FIRST, tree.as_str()]).await, "commit-tree")?;
        ok(g(&top, None, &["update-ref", "--create-reflog", "-m", FIRST, FIRST_REF, c.as_str()]).await, "update-ref")?;
        return Ok(Ensured { commit: short(&top, &c).await, top, made: true, skipped: big, not_made: String::new(), off_branch: true })
    }
    let s = commit_all(&top, FIRST, true).await?;
    Ok(Ensured { top, made: true, commit: s.0, skipped: s.1, not_made: String::new(), off_branch: false })
}

/// Resolve the absolute git dir for repository `top` without spawning git when `.git` is a normal directory or worktree pointer file.
async fn git_dir_fast(top: &str) -> Result<String, String> {
    if let Some(d) = super::swap::git_of(Path::new(top)).ok().filter(|d| d.is_dir()).and_then(|d| d.into_os_string().into_string().ok()) { return Ok(d) }
    git::own_git_dir(top).await
}

/// Where `last_object` looked.
#[cfg(test)] pub static LOOKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);
/// When git last wrote an object of `root`'s repository (each one changes its folder's time): whether a snapshot that takes long gets on. None: no
/// repository, or a folder that does not answer.
pub async fn last_object(root: &str) -> Option<std::time::SystemTime> {
    #[cfg(test)] LOOKED.lock().unwrap_or_else(|e| e.into_inner()).push(root.to_string());
    let gd = tokio::time::timeout(std::time::Duration::from_secs(15), git_dir_fast(root)).await.ok()?.ok()?;
    let look = tokio::task::spawn_blocking(move || {
        let own = Path::new(&gd); let common = std::fs::read_to_string(own.join("commondir")).map_or_else(|_| own.to_path_buf(), |c| own.join(c.trim()));
        std::fs::read_dir(common.join("objects")).ok()?.flatten().filter_map(|e| e.metadata().ok()?.modified().ok()).max()
    });
    tokio::time::timeout(std::time::Duration::from_secs(15), look).await.ok()?.ok()?
}

/// Combined repository config read in one `git config` call: safe filter-blanking env, `backplane.created`, and `core.splitIndex`.
struct RepoCfg {
    safe_env: Vec<(String, String)>,
    owned: bool,
    split_index: bool,
}
fn parse_repo_cfg(out: &str) -> RepoCfg {
    let mut filter_lines = String::new();
    let mut owned = false;
    let mut split_index = false;
    for l in out.lines() {
        let Some((scope, rest)) = l.split_once('\t') else { continue };
        let (key, val) = rest.split_once(' ').unwrap_or((rest, ""));
        if key.eq_ignore_ascii_case(OWNED_KEY) {
            owned = val.trim().eq_ignore_ascii_case("true");
        } else if key.eq_ignore_ascii_case("core.splitindex") {
            split_index = val.trim().eq_ignore_ascii_case("true");
        } else if key.starts_with("filter.") {
            filter_lines.push_str(scope);
            filter_lines.push('\t');
            filter_lines.push_str(key);
            filter_lines.push('\n');
        }
    }
    RepoCfg { safe_env: git::safe_env_of(&filter_lines), owned, split_index }
}
async fn read_repo_cfg(top: &str) -> RepoCfg {
    let r = g_ro(top, &["config", "--show-scope", "--get-regexp", "^(filter[.].*[.](clean|smudge|process)|backplane[.]created|core[.]splitindex)$"]).await;
    parse_repo_cfg(if r.code == 0 { &r.out } else { "" })
}

/// Parsed output of `git status --porcelain=v2 --branch -z --untracked-files=all --no-renames`.
#[derive(Debug, Default)]
struct RepoStatus {
    head: String,
    on_branch_head: bool,
    has_entries: bool,
    has_staged: bool,
    has_unmerged: bool,
    gitignore_dirty: bool,
    /// Paths whose worktree differs from `.git/index` (or untracked/unmerged): what targeted `git add -A` needs after copying `.git/index`.
    worktree_paths: Vec<String>,
    /// Non-deleted dirty/staged/untracked paths to check for `> BIG`.
    check_big_paths: Vec<String>,
}
fn skip_fields(s: &str, n: usize) -> Option<&str> {
    let mut cur = s;
    for _ in 0..n {
        let (_, rest) = cur.split_once(' ')?;
        cur = rest;
    }
    Some(cur)
}
fn parse_status_v2(out: &str) -> RepoStatus {
    let mut st = RepoStatus::default();
    let mut it = out.split('\0');
    while let Some(rec) = it.next() {
        if rec.is_empty() { continue }
        if let Some(oid) = rec.strip_prefix("# branch.oid ") {
            if oid != "(initial)" && !oid.is_empty() { st.head = oid.to_string(); }
        } else if let Some(bh) = rec.strip_prefix("# branch.head ") {
            st.on_branch_head = bh != "(detached)" && !bh.is_empty();
        } else if rec.starts_with("# ") {
            continue;
        } else if let Some(rest) = rec.strip_prefix("1 ") {
            let Some(path) = skip_fields(rest, 7) else { continue };
            let xy = rest.as_bytes();
            let x = xy.first().copied().unwrap_or(b'.');
            let y = xy.get(1).copied().unwrap_or(b'.');
            st.has_entries = true;
            if x != b'.' { st.has_staged = true; }
            if path == ".gitignore" || path.ends_with("/.gitignore") { st.gitignore_dirty = true; }
            if y != b'.' { st.worktree_paths.push(path.to_string()); }
            if y != b'D' && !(y == b'.' && x == b'D') { st.check_big_paths.push(path.to_string()); }
        } else if let Some(rest) = rec.strip_prefix("2 ") {
            let _orig = it.next();
            let Some(path) = skip_fields(rest, 8) else { continue };
            st.has_entries = true;
            st.has_staged = true;
            if path == ".gitignore" || path.ends_with("/.gitignore") { st.gitignore_dirty = true; }
            st.worktree_paths.push(path.to_string());
            st.check_big_paths.push(path.to_string());
        } else if let Some(rest) = rec.strip_prefix("u ") {
            let Some(path) = skip_fields(rest, 9) else { continue };
            st.has_entries = true;
            st.has_unmerged = true;
            if path == ".gitignore" || path.ends_with("/.gitignore") { st.gitignore_dirty = true; }
            st.worktree_paths.push(path.to_string());
            st.check_big_paths.push(path.to_string());
        } else if let Some(path) = rec.strip_prefix("? ") {
            let clean = path.trim_end_matches('/');
            st.has_entries = true;
            if clean == ".gitignore" || clean.ends_with("/.gitignore") { st.gitignore_dirty = true; }
            st.worktree_paths.push(clean.to_string());
            st.check_big_paths.push(clean.to_string());
        }
    }
    st
}

/// Stat only `paths` for files over `BIG`, returning `(big_paths, total_non_big_bytes)`.
async fn stat_candidates(top: &str, paths: Vec<String>) -> (Vec<String>, u64) {
    if paths.is_empty() { return (vec![], 0) }
    let scan = |top: &str, paths: Vec<String>| {
        let base = Path::new(top);
        let mut big = vec![];
        let mut total: u64 = 0;
        for p in paths {
            if p.is_empty() { continue }
            if let Ok(m) = std::fs::metadata(base.join(&p)) {
                if m.is_file() {
                    if m.len() > BIG { big.push(p); } else { total = total.saturating_add(m.len()); }
                }
            }
        }
        big.sort(); big.dedup();
        (big, total)
    };
    if paths.len() <= 64 { scan(top, paths) }
    else {
        let top2 = top.to_string();
        tokio::task::spawn_blocking(move || scan(&top2, paths)).await.unwrap_or_default()
    }
}

/// Fingerprint of `.git/index` `(mtime_ns, len, ino)` so our private status index refreshes whenever the user's real index changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IndexStamp { mtime_ns: u128, len: u64, ino: u64 }
fn index_stamp(p: &Path) -> Option<IndexStamp> {
    let m = std::fs::metadata(p).ok()?;
    if !m.is_file() { return None }
    let mtime_ns = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let ino = 0;
    Some(IndexStamp { mtime_ns, len: m.len(), ino })
}
fn status_stamps() -> &'static std::sync::Mutex<std::collections::HashMap<String, IndexStamp>> {
    static STAMPS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, IndexStamp>>> = std::sync::OnceLock::new();
    STAMPS.get_or_init(Default::default)
}
/// Invalidate the cached status index entry and file (e.g. after `on_branch` `git reset -q`, which on Windows
/// can preserve `(mtime_ns, len, 0)` within a 15ms timer tick).
fn invalidate_status_index(status_idx: Option<&str>) {
    if let Some(si) = status_idx {
        status_stamps().lock().unwrap_or_else(|e| e.into_inner()).remove(si);
        let _ = std::fs::remove_file(si);
    }
}
/// Stamp for the persistent `backplane-snap-turn.index`: re-seed when `HEAD` or `.git/info/exclude` changes
/// so committed `.gitignore` rules or exclude edits drop newly-ignored untracked files from `turn.index`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TurnIndexStamp {
    head: String,
    exclude: Option<IndexStamp>,
    common_exclude: Option<IndexStamp>,
}
fn exclude_stamps(gd: &str) -> (Option<IndexStamp>, Option<IndexStamp>) {
    let gd_p = Path::new(gd);
    let local = index_stamp(&gd_p.join("info/exclude"));
    let common = std::fs::read_to_string(gd_p.join("commondir")).ok().and_then(|c| {
        let c = c.trim();
        if c.is_empty() { return None }
        let base = if Path::new(c).is_absolute() { std::path::PathBuf::from(c) } else { gd_p.join(c) };
        index_stamp(&base.join("info/exclude"))
    });
    (local, common)
}
fn turn_stamps() -> &'static std::sync::Mutex<std::collections::HashMap<String, TurnIndexStamp>> {
    static STAMPS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, TurnIndexStamp>>> = std::sync::OnceLock::new();
    STAMPS.get_or_init(Default::default)
}
/// An index copied with its own modification time. Git compares whole seconds, and looks into a file changed in the second its index was
/// written only while the index file carries that time: in a copy dated now, a file rewritten in that second with the same size counted as
/// unchanged, and the snapshot kept its old text (as git.rs `copy_index`).
fn copy_index(from: &Path, to: &str) -> std::io::Result<()> {
    // the time first: an index git writes again meanwhile gives newer bytes under an older time, which only makes git look again
    let when = std::fs::metadata(from)?.modified()?;
    let done = std::fs::copy(from, to).and_then(|_| std::fs::OpenOptions::new().write(true).open(to)?.set_modified(when));
    if done.is_err() { let _ = std::fs::remove_file(to); }
    done
}
/// Prepare a private copy of `.git/index` (`{gd}/backplane-snap-status.index`) for `git status` so git can
/// refresh its stat cache (avoiding repeated racy-git re-hashing) without ever locking or modifying the user's real `.git/index`.
fn prepare_status_index(gd: &str, split_index: bool) -> Option<String> {
    if split_index { return None }
    let real_idx = Path::new(gd).join("index");
    let stamp = index_stamp(&real_idx)?;
    let status_idx = format!("{gd}/backplane-snap-status.index");
    let map = status_stamps();
    let fresh = Path::new(&status_idx).is_file()
        && map.lock().unwrap_or_else(|e| e.into_inner()).get(&status_idx).copied() == Some(stamp);
    if !fresh {
        copy_index(&real_idx, &status_idx).ok()?;
        map.lock().unwrap_or_else(|e| e.into_inner()).insert(status_idx.clone(), stamp);
    }
    Some(status_idx)
}

/// Seed `idx` from the repository's real index (or our already-refreshed status index) without stripping its stat cache.
/// Returns `true` if `idx` was freshly copied from `.git/index` (or its up-to-date status copy).
async fn seed_private_index(top: &str, gd: &str, idx: &str, split_index: bool, status_idx: Option<&str>) -> Result<bool, String> {
    let real_idx = Path::new(gd).join("index");
    if !split_index {
        if let Some(si) = status_idx {
            if Path::new(si).is_file() && copy_index(Path::new(si), idx).is_ok() {
                return Ok(true);
            }
        }
        if real_idx.is_file() && copy_index(&real_idx, idx).is_ok() {
            return Ok(true);
        }
    }
    if real_idx.is_file() {
        let _ = git::index_seed(top, idx).await;
    }
    if !Path::new(idx).exists() {
        ok(g(top, Some(idx), &["read-tree", "--empty"]).await, "read-tree")?;
    }
    Ok(false)
}

/// The work tree's files over `BIG` that are not ignored (repo-relative).
async fn big_files(top: &str) -> Vec<String> {
    let r = g_ro(top, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).await;
    let top2 = top.to_string(); let list = r.out;
    tokio::task::spawn_blocking(move || {
        let mut v: Vec<String> = list.split('\0').filter(|p| !p.is_empty()).filter(|p| std::fs::metadata(Path::new(&top2).join(p)).map_or(false, |m| m.is_file() && m.len() > BIG)).map(str::to_string).collect();
        v.sort(); v.dedup(); v
    }).await.unwrap_or_default()
}
/// Build a tree id for the work tree using pre-computed `RepoStatus` and `big` list.
/// Returns `(tree, mode_label)`.
async fn work_tree_with_status(
    top: &str,
    gd: &str,
    tag: &str,
    split_index: bool,
    status_idx: Option<&str>,
    st: &RepoStatus,
    big: &[String],
    non_big_bytes: u64,
) -> Result<(String, &'static str), String> {
    let keep = tag != "first";
    let own = git::free_index(format!("{gd}/backplane-snap-{}.index", if keep { "turn" } else { tag })).await; let idx = own.idx.clone(); // a killed hub's lock would fail every add
    let fail = |e: String| {
        if keep {
            let _ = std::fs::remove_file(&idx);
            turn_stamps().lock().unwrap_or_else(|x| x.into_inner()).remove(&idx);
        }
        e
    };
    let (exclude, common_exclude) = exclude_stamps(gd);
    let want_turn_stamp = TurnIndexStamp { head: st.head.clone(), exclude, common_exclude };
    let real_idx_exists = !split_index && Path::new(gd).join("index").is_file();
    // Targeted path: for small dirty sets (<=32 paths, <=4 MiB) with a non-split real index, copying the
    // refreshed status index (0.2ms) + adding only the dirty paths avoids both full-repo `git add -A -- .` walks and stale persistent index entries.
    let use_targeted = real_idx_exists && !st.has_unmerged && st.worktree_paths.len() <= 32 && non_big_bytes <= 4 * 1024 * 1024;
    let mode;
    if use_targeted {
        let copied = seed_private_index(top, gd, &idx, split_index, status_idx).await?;
        if copied {
            let big_set: std::collections::HashSet<&str> = big.iter().map(String::as_str).collect();
            let mut stdin = Vec::new();
            for p in &st.worktree_paths {
                if !p.is_empty() && !big_set.contains(p.as_str()) {
                    stdin.extend_from_slice(p.as_bytes());
                    stdin.push(0);
                }
            }
            if !stdin.is_empty() {
                ok(g_in(top, Some(&idx), &["--literal-pathspecs", "add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], &stdin).await, "add").map_err(fail)?;
            }
            mode = "targeted";
        } else {
            run_full_add(top, &idx, big).await.map_err(fail)?;
            mode = "full";
        }
    } else {
        let prev_stamp = turn_stamps().lock().unwrap_or_else(|x| x.into_inner()).get(&idx).cloned();
        let must_reseed = if !keep || !Path::new(&idx).exists() || st.gitignore_dirty {
            true
        } else {
            match &prev_stamp {
                None => true,
                Some(prev) if prev.exclude != want_turn_stamp.exclude || prev.common_exclude != want_turn_stamp.common_exclude => true,
                Some(prev) if prev.head != want_turn_stamp.head => head_changed_gitignore(top, &prev.head, &st.head).await,
                Some(_) => false,
            }
        };
        if must_reseed {
            let _ = std::fs::remove_file(&idx);
            let _ = seed_private_index(top, gd, &idx, split_index, status_idx).await?;
        }
        run_full_add(top, &idx, big).await.map_err(fail)?;
        mode = "full";
    }
    if keep && own.beside.is_none() {
        turn_stamps().lock().unwrap_or_else(|x| x.into_inner()).insert(idx.clone(), want_turn_stamp);
    }
    if !big.is_empty() {
        let has_head = !st.head.is_empty();
        for p in big {
            let in_head = has_head && g_ro(top, &["cat-file", "-e", &format!("HEAD:{p}")]).await.code == 0;
            if in_head { let _ = g(top, Some(&idx), &["--literal-pathspecs", "reset", "-q", "HEAD", "--", p]).await; }
            else { let _ = g(top, Some(&idx), &["--literal-pathspecs", "rm", "-q", "--cached", "--ignore-unmatch", "--", p]).await; }
        }
    }
    let tree = tree_ok(g(top, Some(&idx), &["write-tree"]).await);
    if !keep { let _ = std::fs::remove_file(&idx); }
    Ok((tree.map_err(fail)?, mode))
}
/// Build a NUL-separated pathspec payload for `git --pathspec-from-file=- --pathspec-file-nul`.
fn nul_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<u8> {
    let mut out = Vec::new();
    for p in paths {
        out.extend_from_slice(p.as_bytes());
        out.push(0);
    }
    out
}
async fn run_full_add(top: &str, idx: &str, big: &[String]) -> Result<(), String> {
    if big.is_empty() {
        ok(g(top, Some(idx), &["add", "-A", "--", "."]).await, "add")?;
    } else {
        // Pipe `.` and `:(top,literal,exclude)<p>` over stdin so many large files never exceed Windows' 32 KB argv limit (os error 206).
        let excl: Vec<String> = big.iter().map(|p| format!(":(top,literal,exclude){p}")).collect();
        let stdin = nul_paths(std::iter::once(".").chain(excl.iter().map(String::as_str)));
        ok(g_in(top, Some(idx), &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], &stdin).await, "add")?;
    }
    Ok(())
}
/// The work tree as a tree id, through a private index seeded from the real one (its stat cache saves rehashing): every file but the
/// ignored and the huge (a huge one HEAD has keeps HEAD's copy). Answers (tree, huge files left out).
async fn work_tree(top: &str, tag: &str) -> Result<(String, Vec<String>), String> {
    let gd = git_dir_fast(top).await?;
    super::syncsafe::keep_out_of_git(&gd);
    let keep = tag != "first";
    let own = git::free_index(format!("{gd}/backplane-snap-{}.index", if keep { "turn" } else { tag })).await; let idx = own.idx.clone(); // a killed hub's lock would fail every add
    let fail = |e: String| { if keep { let _ = std::fs::remove_file(&idx); } e };
    if !keep || !Path::new(&idx).exists() {
        let split = g_ro(top, &["config", "--bool", "core.splitIndex"]).await.answer() == "true";
        let _ = seed_private_index(top, &gd, &idx, split, None).await?;
    }
    let big = big_files(top).await;
    run_full_add(top, &idx, &big).await.map_err(fail)?;
    if !big.is_empty() {
        let has_head = g_ro(top, &["rev-parse", "-q", "--verify", "HEAD"]).await.code == 0;
        for p in &big {
            let in_head = has_head && g_ro(top, &["cat-file", "-e", &format!("HEAD:{p}")]).await.code == 0;
            if in_head { let _ = g(top, Some(&idx), &["--literal-pathspecs", "reset", "-q", "HEAD", "--", p]).await; }
            else { let _ = g(top, Some(&idx), &["--literal-pathspecs", "rm", "-q", "--cached", "--ignore-unmatch", "--", p]).await; }
        }
    }
    let tree = tree_ok(g(top, Some(&idx), &["write-tree"]).await);
    if !keep { let _ = std::fs::remove_file(&idx); }
    Ok((tree.map_err(fail)?, big))
}
/// The work tree now as a tree id (what a snapshot would hold), without committing anything.
pub async fn tree_now(top: &str, tag: &str) -> Result<String, String> { work_tree(top, tag).await.map(|x| x.0) }
/// A commit of the whole work tree (`work_tree`) on the checked-out branch, the real index then matching it. `first`: the repository has
/// no commit yet. Answers (short commit, huge files left out); the commit is HEAD's when nothing changed.
async fn commit_all(top: &str, msg: &str, first: bool) -> Result<(String, Vec<String>), String> {
    let (tree, big) = work_tree(top, "branch").await?;
    let head = if first { String::new() } else { g_ro(top, &["rev-parse", "-q", "--verify", "HEAD"]).await.answer().to_string() };
    if !head.is_empty() && g_ro(top, &["rev-parse", &format!("{head}^{{tree}}")]).await.answer() == tree { return Ok((short(top, &head).await, big)) }
    let mut a = vec!["commit-tree", "--no-gpg-sign", "-m", msg, tree.as_str()];
    if !head.is_empty() { a.extend(["-p", head.as_str()]) }
    let c = ok(g_fast(top, &a).await, "commit-tree")?;
    let mut u = vec!["update-ref", "-m", msg, "HEAD", c.as_str()]; if !head.is_empty() { u.push(head.as_str()) }
    ok(g_fast(top, &u).await, "update-ref")?;
    let _ = g(top, None, &["reset", "-q"]).await; // the real index is the new HEAD (it is this repository's own: Backplane made it)
    Ok((short(top, &c).await, big))
}
async fn short(top: &str, c: &str) -> String { g_ro(top, &["rev-parse", "--short", c]).await.answer().to_string() }

/// A snapshot taken.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Snap { pub history: String, pub top: String, pub turn: u64, pub commit: String, pub reference: String, /** a new commit was made (the tree was dirty) */ pub made: bool, pub on_branch: bool, pub skipped: Vec<String> }
impl Snap {
    pub fn line(&self) -> String {
        let place = if self.on_branch { "on the branch" } else { "on its own ref; your branch is untouched" };
        // (present::thread::snap_line reads these back: the turn and the commit for Restore to before this on the person's message)
        let n = if self.turn > 0 { format!("turn {}", self.turn) } else { "this turn".into() };
        let cmd = if self.turn > 0 { format!("/restore {}", self.turn) } else { "/restore".into() };
        if self.made { format!("Snapshot before {n}: {} ({place}). Restore to before this turn at any time: {cmd}{}", self.commit, skipped_note(&self.skipped)) }
        else { format!("Nothing uncommitted before {n}: it starts from {}. {cmd} brings this point back.{}", self.commit, skipped_note(&self.skipped)) }
    }
}
/// The subject of a thread's snapshot commit.
pub fn snap_msg(thread: &str, turn: u64, title: &str, when: &str) -> String {
    let t: String = title.chars().take(72).collect();
    format!("Backplane: snapshot before {thread} turn {turn}{}{}", if when.is_empty() { String::new() } else { format!(", {when}") }, if t.is_empty() || t == "New thread" { String::new() } else { format!("\n\nThread: {t}") })
}

/// The work tree of `top` as a snapshot of thread `thread`, named by `reference` (`snap_ref` for the one before a turn): committed when it
/// differs from HEAD (on the branch in a repository Backplane made, unless `off_branch`; else as its own commit whose parent is HEAD),
/// HEAD itself when clean.
pub async fn snapshot(top: &str, thread: &str, reference: &str, msg: &str, off_branch: bool) -> Result<Snap, String> {
    if crate::copy::on() { return Err("a hub on a copy takes no snapshots".into()) }
    let _l = repo_lock(top).await; snapshot_locked(top, thread, reference, msg, off_branch).await
}
/// `snapshot` for one who has the repository locked.
async fn snapshot_locked(top: &str, thread: &str, reference: &str, msg: &str, off_branch: bool) -> Result<Snap, String> {
    let t0 = std::time::Instant::now();
    let cfg = read_repo_cfg(top).await;
    let t_cfg = t0.elapsed();
    let (owned_repo, split_index) = (cfg.owned, cfg.split_index);
    git::with_safe_env(top, cfg.safe_env.clone(), snapshot_held(top, thread, reference, msg, off_branch, owned_repo, split_index, &cfg.safe_env, t0, t_cfg)).await
}
/// The snapshot before a thread's next turn, that turn's number found meanwhile: git is asked for the thread's earlier ones while it reads the
/// repository's settings. `msg` makes the commit's message of the number.
pub async fn snapshot_next(top: &str, thread: &str, msg: impl FnOnce(u64) -> String, off_branch: bool) -> Result<Snap, String> {
    if crate::copy::on() { return Err("a hub on a copy takes no snapshots".into()) }
    let _l = repo_lock(top).await;
    let t0 = std::time::Instant::now();
    let (cfg, turn) = tokio::join!(read_repo_cfg(top), next_turn(top, thread));
    let t_cfg = t0.elapsed();
    let (owned_repo, split_index) = (cfg.owned, cfg.split_index);
    git::with_safe_env(top, cfg.safe_env.clone(), snapshot_held(top, thread, &snap_ref(thread, turn), &msg(turn), off_branch, owned_repo, split_index, &cfg.safe_env, t0, t_cfg)).await
}
/// `snapshot`, its repository locked and its safe environment read once.
async fn snapshot_held(
    top: &str,
    thread: &str,
    reference: &str,
    msg: &str,
    off_branch: bool,
    owned_repo: bool,
    split_index: bool,
    safe: &[(String, String)],
    t0: std::time::Instant,
    t_cfg: std::time::Duration,
) -> Result<Snap, String> {
    let t_st0 = std::time::Instant::now();
    let gd = git_dir_fast(top).await?;
    super::syncsafe::keep_out_of_git(&gd);
    drop(git::free_index(format!("{gd}/backplane-snap-status.index")).await); // an old lock goes: while one is there git answers, but keeps nothing it read
    let status_idx = prepare_status_index(&gd, split_index);
    let st_ran = if let Some(ref si) = status_idx {
        git::run_ro_env(
            top,
            &["-c", "core.quotepath=false", "status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--no-renames"],
            &[("GIT_INDEX_FILE", si.as_str())],
        ).await
    } else {
        git::run_ro_env(
            top,
            &["-c", "core.quotepath=false", "status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--no-renames"],
            &[("GIT_OPTIONAL_LOCKS", "0")],
        ).await
    };
    let t_st = t_st0.elapsed();

    if st_ran.code != 0 {
        // Fallback when `git status` fails unexpectedly (e.g. unusual repo state).
        return snapshot_held_fallback(top, thread, reference, msg, off_branch, owned_repo, safe).await;
    }

    let st = parse_status_v2(&st_ran.out);
    let mine = owned_repo && !off_branch;
    let on_branch = mine && st.on_branch_head;
    let t_big0 = std::time::Instant::now();
    let (big, non_big_bytes) = stat_candidates(top, st.check_big_paths.clone()).await;
    let t_big = t_big0.elapsed();

    // Clean fast path: no dirty/staged/untracked entries (or every dirty entry is an untracked >BIG file) and HEAD exists.
    let only_untracked_big = st.has_entries
        && !st.has_staged
        && !st.has_unmerged
        && !big.is_empty()
        && st.worktree_paths.iter().all(|p| big.binary_search(p).is_ok());

    let t_tree0 = std::time::Instant::now();
    let (full, made, mode): (String, bool, &'static str) = if !st.head.is_empty() && (!st.has_entries || only_untracked_big) {
        (st.head.clone(), false, "clean")
    } else {
        let tag = if on_branch { "branch".to_string() } else { git::b64url(thread) };
        let head_tree_fut = async {
            if st.head.is_empty() { String::new() }
            else { g_ro(top, &["rev-parse", &format!("{}^{{tree}}", st.head)]).await.answer().to_string() }
        };
        let (wt_res, head_tree) = tokio::join!(
            work_tree_with_status(top, &gd, &tag, split_index, status_idx.as_deref(), &st, &big, non_big_bytes),
            head_tree_fut
        );
        let (tree, m) = wt_res?;
        if !st.head.is_empty() && head_tree == tree {
            (st.head.clone(), false, m)
        } else {
            let m2 = if on_branch { msg.to_string() } else { with_note(top, &tree, msg, safe).await };
            let mut a = vec!["commit-tree", "--no-gpg-sign", "-m", &m2, tree.as_str()];
            if !st.head.is_empty() { a.extend(["-p", st.head.as_str()]) }
            let c = ok(g_fast(top, &a).await, "commit-tree")?;
            if on_branch {
                let mut u = vec!["update-ref", "-m", msg, "HEAD", c.as_str()];
                if !st.head.is_empty() { u.push(st.head.as_str()) }
                ok(g_fast(top, &u).await, "update-ref")?;
                let _ = g(top, None, &["reset", "-q"]).await;
                invalidate_status_index(status_idx.as_deref());
            }
            (c, true, m)
        }
    };
    let t_tree = t_tree0.elapsed();

    let t_ref0 = std::time::Instant::now();
    let ref_msg = msg.lines().next().unwrap_or(msg);
    let point = if made && !on_branch { full.clone() } else { noted_point(top, &full, msg, safe).await };
    let ref_args = ["update-ref", "-m", ref_msg, reference, &point];
    let (ref_res, short_id) = tokio::join!(
        super::mend::again(top, reference, || g_fast(top, &ref_args)),
        short(top, &full)
    );
    ok(ref_res, "update-ref")?;
    let t_ref = t_ref0.elapsed();

    if std::env::var_os("BP_SNAP_TIMING").is_some() {
        eprintln!(
            "snap_timing: mode={mode} made={made} cfg={:.2}ms status={:.2}ms big={:.2}ms tree={:.2}ms ref={:.2}ms total={:.2}ms",
            t_cfg.as_secs_f64() * 1000.0,
            t_st.as_secs_f64() * 1000.0,
            t_big.as_secs_f64() * 1000.0,
            t_tree.as_secs_f64() * 1000.0,
            t_ref.as_secs_f64() * 1000.0,
            t0.elapsed().as_secs_f64() * 1000.0,
        );
    }

    let turn = reference.rsplit('/').next().and_then(|n| n.parse().ok()).unwrap_or(0);
    Ok(Snap { history: format!("{full} {}", st.head), top: top.to_string(), turn, commit: short_id, reference: reference.to_string(), made, on_branch, skipped: big })
}
/// Fallback path if `git status --porcelain=v2` returns non-zero.
async fn snapshot_held_fallback(top: &str, thread: &str, reference: &str, msg: &str, off_branch: bool, owned_repo: bool, safe: &[(String, String)]) -> Result<Snap, String> {
    let mine = owned_repo && !off_branch;
    let on_branch = mine && g_ro(top, &["symbolic-ref", "-q", "HEAD"]).await.code == 0;
    let (commit, made, skipped, base) = if on_branch {
        let before = g_ro(top, &["rev-parse", "-q", "--verify", "HEAD"]).await.answer().to_string();
        let first = before.is_empty();
        let (c, big) = commit_all(top, msg, first).await?;
        let after = g_ro(top, &["rev-parse", "HEAD"]).await.answer().to_string();
        (c, after != before, big, before)
    } else {
        let (tree, big) = work_tree(top, &git::b64url(thread)).await?;
        let head = g_ro(top, &["rev-parse", "-q", "--verify", "HEAD"]).await.answer().to_string();
        let same = !head.is_empty() && g_ro(top, &["rev-parse", &format!("{head}^{{tree}}")]).await.answer() == tree;
        if same { (head.clone(), false, big, head) } else {
            let m2 = with_note(top, &tree, msg, safe).await;
            let mut a = vec!["commit-tree", "--no-gpg-sign", "-m", &m2, tree.as_str()];
            if !head.is_empty() { a.extend(["-p", head.as_str()]) }
            (ok(g_fast(top, &a).await, "commit-tree")?, true, big, head)
        }
    };
    let full = g_ro(top, &["rev-parse", &commit]).await.answer().to_string();
    let ref_msg = msg.lines().next().unwrap_or(msg);
    let point = if made && !on_branch { full.clone() } else { noted_point(top, &full, msg, safe).await };
    let ref_args = ["update-ref", "-m", ref_msg, reference, &point];
    let (ref_res, short_id) = tokio::join!(
        super::mend::again(top, reference, || g_fast(top, &ref_args)),
        short(top, &full)
    );
    ok(ref_res, "update-ref")?;
    let turn = reference.rsplit('/').next().and_then(|n| n.parse().ok()).unwrap_or(0);
    Ok(Snap { history: format!("{full} {base}"), top: top.to_string(), turn, commit: short_id, reference: reference.to_string(), made, on_branch, skipped })
}

/// The files of a commit's tree (repo-relative).
#[cfg(test)] async fn files_of(top: &str, c: &str) -> Result<std::collections::BTreeSet<String>, String> {
    let r = git::run_ro(top, &["ls-tree", "-r", "-z", "--name-only", c]).await;
    if r.code != 0 { return Err(format!("git ls-tree: {}", r.out.trim())) }
    Ok(r.out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect())
}
/// What a restore did. `unsaved`: why the result has no snapshot of its own ("" when it has: `commit`). `left`: files over `BIG` it did not
/// replace or remove.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Restored { pub to: String, pub saved: String, pub commit: String, pub removed: usize, pub unsaved: String, pub left: Vec<String>, /** ignored ones whose text is saved nowhere, left as they are */ pub ignored: Vec<String>, /** files of an earlier restore that was cut, put back first */ pub back: usize }
impl Restored { pub fn left_note(&self) -> String { big_note("Left as they are", &self.left) + &if self.ignored.is_empty() { String::new() } else { format!(" {}", unsaved_note(&self.ignored)) } + &if self.back > 0 { format!(" Before that, {} file{} of an earlier restore that was cut in the middle went back as before it.", self.back, if self.back == 1 { "" } else { "s" }) } else { String::new() } } }
/// The files a restore writes at once before it drops those that are on disk already: what it needs free is this and the files that differ.
const AT_ONCE: u64 = 256 * 1024 * 1024;
/// A tree's entries, `path -> "<mode> <type> <id>"`, and each one's name as git gave it with its size.
type Entries = (std::collections::BTreeMap<String, String>, Vec<(Vec<u8>, u64)>);
async fn entries(top: &str, c: &str) -> Result<Entries, String> {
    let raw = git::run_ro_bytes(top, &["ls-tree", "-r", "-l", "-z", c], &[]).await.map_err(|e| format!("git ls-tree: {e}"))?;
    let (mut map, mut names) = (std::collections::BTreeMap::new(), vec![]);
    for e in raw.split(|b| *b == 0) {
        let Some(tab) = e.iter().position(|b| *b == b'\t') else { continue };
        let head = String::from_utf8_lossy(&e[..tab]); let (id, size) = head.trim_end().rsplit_once(' ').unwrap_or((&head, ""));
        map.insert(String::from_utf8_lossy(&e[tab + 1..]).into_owned(), id.trim_end().to_string()); names.push((e[tab + 1..].to_vec(), size.parse().unwrap_or(0)));
    }
    Ok((map, names))
}
/// The filters `safe` blanks, by name (`filter.<name>.<setting>`).
pub(super) fn blanked(safe: &[(String, String)]) -> std::collections::BTreeSet<String> {
    safe.iter().filter(|(k, _)| k.starts_with("GIT_CONFIG_KEY_")).filter_map(|(_, v)| v.strip_prefix("filter.")?.rsplit_once('.').map(|x| x.0.to_string())).collect()
}
/// Which of `paths` go through one of `names`, and which: by the attributes on disk, or by those the index `idx` holds.
async fn through(top: &str, idx: Option<&str>, paths: &[u8], names: &std::collections::BTreeSet<String>) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut out = std::collections::BTreeMap::new();
    let a: &[&str] = if idx.is_some() { &["check-attr", "--cached", "-z", "--stdin", "filter"] } else { &["check-attr", "-z", "--stdin", "filter"] };
    let r = g_in(top, idx, a, paths).await; if r.code != 0 { return Err(format!("git check-attr: {}", r.out.trim())) }
    let f: Vec<&str> = r.out.split('\0').collect();
    for x in f.chunks_exact(3) { if names.contains(x[2]) { out.insert(x[0].to_string(), x[2].to_string()); } }
    Ok(out)
}
/// The last line of a snapshot's or checkpoint's message, in a repository whose own config has a filter one of its files goes through: those of
/// them the tree holds byte for byte as they were on disk, `[["<path>","<blob id>"],...]` as JSON, or a string when that is not said. git keeps
/// such a file's filtered text, but what the hub stores itself is the file as it is (it runs no such filter), and the tree alone does not tell
/// the two apart. Only on commits of refs/backplane/, never on a branch. Longer than a thread's title in `snap_msg` leaves room for, so that no title can be one.
const NOTE: &str = "Backplane-Filtered-Files-Held-As-On-Disk: ";
/// More such files than this are not noted (nor read).
const NOTE_MAX: usize = 300;
/// Nor is a longer line: the message is one argument to git, and Linux takes 128 KB.
const NOTE_LEN: usize = 64 * 1024;
type Held = std::collections::HashSet<(String, String)>;
/// What a restore point says of its filtered files.
pub(super) enum Noted { /** from before the note, or before the filter was set */ Nothing, NotSaid, Held(Held) }
/// `tree`'s entry for a regular file: its blob id (a link goes through no filter).
fn blob(e: Option<&String>) -> Option<&str> { e?.strip_prefix("100")?.split_once(" blob ").map(|x| x.1) }
/// `safe` with the blanked filters not required: git refuses to do without a required one. Only to hash, and to write a file that is held as it
/// was on disk; never to add one, which would store the unfiltered text for good.
fn unrequired(safe: &[(String, String)]) -> Vec<(String, String)> {
    let mut n = safe.iter().find(|(k, _)| k == "GIT_CONFIG_COUNT").and_then(|(_, v)| v.parse::<usize>().ok()).unwrap_or(0); let mut v: Vec<_> = safe.iter().filter(|(k, _)| k != "GIT_CONFIG_COUNT").cloned().collect();
    for f in blanked(safe) { v.push((format!("GIT_CONFIG_KEY_{n}"), format!("filter.{f}.required"))); v.push((format!("GIT_CONFIG_VALUE_{n}"), "false".into())); n += 1 }
    v.push(("GIT_CONFIG_COUNT".into(), n.to_string())); v
}
/// Which of `files` (path, blob id, size) are on disk now with just the bytes of their blob, or those with the line ends git's own settings give;
/// None when there are too many to look at. A blob much smaller or larger than its file is not read.
async fn held(top: &str, files: &[(&str, &str, u64)], safe: &[(String, String)]) -> Result<Option<Held>, String> {
    let (mut same, mut ends) = (vec![], vec![]);
    for (p, id, size) in files {
        if p.contains(['\n', '\u{fffd}']) || p.starts_with('"') { continue } // hash-object reads a line a path, a quoted one its own way
        let Ok(m) = std::fs::symlink_metadata(Path::new(top).join(p)) else { continue }; if !m.is_file() || m.len() > BIG { continue }
        if m.len() == *size { same.push((*p, *id)) } else if m.len() > *size && m.len() <= size * 2 { ends.push((*p, *id)) }
    }
    if same.len() + ends.len() > NOTE_MAX { return Ok(None) }
    let mut out = Held::new();
    for (list, args) in [(same, &["hash-object", "--no-filters", "--stdin-paths"][..]), (ends, &["hash-object", "--stdin-paths"])] {
        if list.is_empty() { continue }
        let mut paths = String::new(); for (p, _) in &list { paths.push_str(p); paths.push('\n') }
        let ids = ok(git::with_safe_env(top, unrequired(safe), g_in(top, None, args, paths.as_bytes())).await, "hash-object")?;
        for ((p, id), is) in list.iter().zip(ids.lines()) { if *id == is { out.insert((p.to_string(), id.to_string())); } }
    }
    Ok(Some(out))
}
/// The `NOTE` line for `tree`, which was just made from the work tree: None when no filter of the repository's own is on one of its files.
pub(super) async fn note(top: &str, tree: &str, safe: &[(String, String)]) -> Option<String> {
    let names = blanked(safe); if names.is_empty() { return None }
    let said = async {
        let (map, list) = entries(top, tree).await?; let mut all = vec![]; for (n, _) in &list { all.extend(n); all.push(0) }
        let on = through(top, None, &all, &names).await?;
        let files: Vec<(String, String, u64)> = list.iter().filter_map(|(n, size)| { let p = String::from_utf8_lossy(n).into_owned(); if !on.contains_key(&p) { return None } let id = blob(map.get(&p))?.to_string(); Some((p, id, *size)) }).collect();
        if files.is_empty() { return Ok(None) }
        let files: Vec<(&str, &str, u64)> = files.iter().map(|(p, id, s)| (p.as_str(), id.as_str(), *s)).collect();
        Ok::<_, String>(Some(held(top, &files, safe).await?.map_or_else(|| serde_json::json!("too many"), |h| { let mut v: Vec<_> = h.into_iter().collect(); v.sort(); serde_json::json!(v) })))
    }.await;
    // files that could not be looked at are not said: a restore then refuses them
    match said { Ok(None) => None, Ok(Some(v)) => { let l = format!("{NOTE}{v}"); Some(if l.len() > NOTE_LEN { format!("{NOTE}\"too many\"") } else { l }) }, Err(_) => Some(format!("{NOTE}\"not read\"")) }
}
/// `msg` with the `NOTE` line of `tree`, when there is one to add.
pub(super) async fn with_note(top: &str, tree: &str, msg: &str, safe: &[(String, String)]) -> String {
    note(top, tree, safe).await.map_or_else(|| msg.to_string(), |n| format!("{msg}\n\n{n}"))
}
/// What a revert put away before it changed a file (`keep`), and its number.
pub(super) struct Kept { pub(super) n: u64, files: Vec<String> }
impl Kept { pub fn note(&self) -> String { format!("What it changed that no commit has just as it was is kept, {} file{}: {}. To get everything back as it was before, send /restore revert-{}.", self.files.len(), if self.files.len() == 1 { "" } else { "s" }, some(&self.files).replace(|c: char| c.is_control(), "?"), self.n) } }
/// A revert's answer without what it says it kept.
#[cfg(test)] pub(crate) fn plain(said: String) -> String {
    let Some((a, b)) = said.split_once("What it changed that no commit has just as it was is kept, ") else { return said }; let (_, b) = b.split_once("send /restore revert-").unwrap(); format!("{a}{}", b.split_once('.').unwrap().1.trim_start())
}
/// Every entry of a commit or tree under its name's own bytes: mode, kind and id.
async fn exact_entries(top: &str, c: &str) -> Result<std::collections::BTreeMap<Vec<u8>, String>, String> {
    let raw = git::run_ro_bytes(top, &["ls-tree", "-r", "-z", c], &[]).await.map_err(|e| format!("git ls-tree: {e}"))?;
    Ok(raw.split(|b| *b == 0).filter_map(|e| { let t = e.iter().position(|b| *b == b'\t')?; Some((e[t + 1..].to_vec(), String::from_utf8_lossy(&e[..t]).into_owned())) }).collect())
}
fn on_disk(name: &[u8]) -> std::path::PathBuf {
    #[cfg(unix)] { use std::os::unix::ffi::OsStrExt; std::ffi::OsStr::from_bytes(name).into() }
    #[cfg(not(unix))] { String::from_utf8_lossy(name).into_owned().into() }
}
fn name_of(p: &Path) -> Vec<u8> {
    #[cfg(unix)] { use std::os::unix::ffi::OsStrExt; p.as_os_str().as_bytes().to_vec() }
    #[cfg(not(unix))] { p.to_string_lossy().replace('\\', "/").into_bytes() }
}
/// The mode git has for the file as it is on disk; where the disk knows no such mark, or the repository ignores it, `git` may say another.
fn mode_of(f: &Path, git: &str) -> String {
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = git; if std::fs::symlink_metadata(f).is_ok_and(|m| m.permissions().mode() & 0o100 != 0) { "100755".into() } else { "100644".into() } }
    #[cfg(not(unix))] { let _ = f; git.into() }
}
/// Gives `f` the executable mark of `mode`.
fn set_mode(f: &Path, mode: &str) -> std::io::Result<()> {
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let m = std::fs::symlink_metadata(f)?.permissions().mode(); let run = mode == "100755"; if (m & 0o100 != 0) != run { std::fs::set_permissions(f, std::fs::Permissions::from_mode(if run { m | (m & 0o444) >> 2 } else { m & !0o111 }))? } }
    #[cfg(not(unix))] { let _ = (f, mode); }
    Ok(())
}
/// The ids of the files as their bytes are on disk, no line end, keyword or encoding turned into git's own; with `write` git has them then, too.
async fn exact_ids(top: &str, dir: &str, names: &[&Vec<u8>], write: bool) -> Result<Vec<String>, String> {
    if names.is_empty() { return Ok(vec![]) }
    // quoted as git reads it, so that a name may hold a line end or a quote
    let mut list = vec![]; for n in names { list.push(b'"'); for c in dir.bytes().chain(n.iter().copied()) { match c { b'"' | b'\\' => list.extend([b'\\', c]), b'\n' => list.extend(b"\\n"), _ => list.push(c) } } list.extend(b"\"\n") }
    let a: &[&str] = if write { &["hash-object", "-w", "--no-filters", "--stdin-paths"] } else { &["hash-object", "--no-filters", "--stdin-paths"] };
    let ids: Vec<String> = ok(g_in(top, None, a, &list).await, "hash-object")?.lines().map(str::to_string).collect();
    if ids.len() == names.len() { Ok(ids) } else { Err("git hash-object did not answer for every file".into()) }
}
/// The state before a revert on a ref of its own, before the first file changes: a file made or edited since the last turn is in no checkpoint and in no
/// commit, and git may call one unchanged whose bytes it cannot give back (mixed line ends, `$Id$`). None when HEAD gives back all that changes, byte for
/// byte. The commit has the tree `now` and the ignored files that are replaced (`also`); its parent has the files that change with the bytes and the mark they have on disk, and `/restore revert-<n>` (`restore`) writes those.
#[allow(clippy::too_many_arguments)]
async fn keep(top: &str, thread: &str, side: &Path, now: &str, had: &std::collections::BTreeMap<String, String>, want: &std::collections::BTreeMap<String, String>, also: &[std::path::PathBuf], safe: &[(String, String)], known: &mut super::swap::Known) -> Result<Option<Kept>, String> {
    if let Some(why) = git::write_refused(crate::copy::on(), true, "git") { return Err(why) }
    let changes = |p: &str| had.get(p) != want.get(p); let sub = |e: Option<&String>| e.is_some_and(|e| e.starts_with("160000"));
    let head = if g_ro(top, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]).await.code == 0 { entries(top, "HEAD").await?.0 } else { Default::default() };
    let all: std::collections::BTreeSet<&String> = had.keys().chain(want.keys()).collect();
    // (what is in a submodule is not touched)
    let (same, mut files): (Vec<String>, Vec<String>) = all.into_iter().filter(|p| changes(p) && !sub(had.get(*p)) && (had.contains_key(*p) || !sub(want.get(*p)))).cloned().partition(|p| had.get(p) == head.get(p));
    let idx = side.join("exact.index"); let idx = Some(idx.to_str().ok_or("the folder's name is not text")?); const WHOLE: [&str; 2] = ["-c", "core.splitIndex=false"];
    let tree = exact_entries(top, now).await?;
    let at = |n: &[u8]| Path::new(top).join(on_disk(n)); let here = |n: &[u8]| std::fs::symlink_metadata(at(n)).is_ok_and(|m| m.is_file());
    let touched = |n: &[u8]| { let p = String::from_utf8_lossy(n); changes(&p) || p.contains('\u{fffd}') };
    // What the swap may take away (swap.rs `swap_known`): only what git has by its own bytes. A file saved after it was read here is not that, and the revert is taken back.
    for (n, e) in tree.iter().filter(|(n, e)| e.starts_with("120000") && touched(n)) { known.add(Path::new(top), on_disk(n), "120000", e.rsplit(' ').next().unwrap_or("")) }
    // those git calls unchanged, as it would write them, beside the ones on disk
    let same: std::collections::HashSet<String> = same.into_iter().collect(); let ask: Vec<(&Vec<u8>, &str)> = tree.iter().filter(|(n, e)| e.starts_with("100") && same.contains(&*String::from_utf8_lossy(n)) && here(n)).map(|(n, e)| (n, &e[..6])).collect();
    if !ask.is_empty() {
        let to = side.join("git"); let prefix = format!("--prefix={}/", to.to_string_lossy()); let mut list = vec![]; for (n, _) in &ask { list.extend(*n); list.push(0) } let names: Vec<&Vec<u8>> = ask.iter().map(|a| a.0).collect();
        ok(g(top, idx, &[&WHOLE[..], &["read-tree", now]].concat()).await, "read-tree")?;
        ok(git::with_safe_env(top, unrequired(safe), g_in(top, idx, &["checkout-index", "-f", "-z", "--stdin", &prefix], &list)).await, "checkout-index")?;
        let (gits, disks) = (exact_ids(top, &format!("{}/", to.to_string_lossy()), &names, false).await?, exact_ids(top, "", &names, false).await?); let _ = std::fs::remove_dir_all(&to);
        for (((n, mode), git), disk) in ask.iter().zip(&gits).zip(&disks) { if git == disk && mode_of(&at(n), mode) == *mode { known.add(Path::new(top), on_disk(n), mode, git) } else { files.push(String::from_utf8_lossy(n).into_owned()) } }
    }
    files.extend(also.iter().map(|p| p.to_string_lossy().into_owned())); files.sort(); files.dedup();
    if files.is_empty() { return Ok(None) }
    let mut exact: Vec<(Vec<u8>, String)> = tree.iter().filter(|(n, e)| e.starts_with("100") && touched(n) && here(n)).map(|(n, e)| (n.clone(), mode_of(&at(n), &e[..6]))).collect();
    let many = exact.len(); exact.extend(also.iter().map(|p| (name_of(p), mode_of(&Path::new(top).join(p), "100644"))));
    let ids = exact_ids(top, "", &exact.iter().map(|e| &e.0).collect::<Vec<_>>(), true).await?;
    for ((n, mode), id) in exact.iter().zip(&ids) { known.add(Path::new(top), on_disk(n), mode, id) }
    let lines: Vec<Vec<u8>> = exact.iter().zip(&ids).map(|((n, mode), id)| [format!("{mode} {id}\t").as_bytes(), n, &[0]].concat()).collect();
    // (an index somebody removed is an empty one to git, and no error: the tree is counted)
    let from = |base: Vec<String>, add: Vec<u8>, count: usize| async move {
        let base: Vec<&str> = WHOLE.iter().copied().chain(["read-tree"]).chain(base.iter().map(String::as_str)).collect(); ok(g(top, idx, &base).await, "read-tree")?;
        ok(g_in(top, idx, &[&WHOLE[..], &["update-index", "-z", "--index-info"]].concat(), &add).await, "update-index")?;
        let t = tree_ok(g(top, idx, &["write-tree"]).await)?; if exact_entries(top, &t).await?.len() == count { Ok(t) } else { Err("git did not take every file".to_string()) }
    };
    let files_of = from(vec!["--empty".into()], lines.concat(), exact.len()).await?;
    let now = if also.is_empty() { now.to_string() } else { from(vec![now.into()], lines[many..].concat(), tree.len() + also.len()).await? };
    let bytes = ok(g(top, None, &["commit-tree", "--no-gpg-sign", "-m", "Backplane: the files a revert changed, byte for byte as they were", &files_of]).await, "commit-tree")?;
    let said = format!("Backplane: before a revert of {thread}") + &match worktree_name(top)? { w if w.is_empty() => format!("\n\n{IN_MAIN}"), w => format!("\n\n{IN}{w}") };
    let c = ok(g(top, None, &["commit-tree", "--no-gpg-sign", "-p", &bytes, "-m", &said, &now]).await, "commit-tree")?;
    let none = "0".repeat(c.len());
    for _ in 0..20 {
        // never over one that is there, another hub's too
        let n = last_revert(top, thread).await? + 1; let r = revert_ref(thread, n); let a = ["update-ref", r.as_str(), c.as_str(), none.as_str()];
        let u = super::mend::again(top, &r, || g(top, None, &a)).await; if u.code == 0 { return Ok(Some(Kept { n, files })) }
        if g_ro(top, &["rev-parse", "--verify", "-q", &r]).await.code != 0 { return Err(format!("git update-ref: {}", u.out.trim())) }
    }
    Err("other reverts are under way".into())
}
/// What a snapshot's ref names when the snapshot is a commit of the person's branch: that commit, or, when there is a note to add, one of the
/// ref's own on top of it with the same tree (the branch and its messages are not touched).
async fn noted_point(top: &str, commit: &str, msg: &str, safe: &[(String, String)]) -> String {
    let Some(n) = note(top, commit, safe).await else { return commit.to_string() };
    let r = g_fast(top, &["commit-tree", "--no-gpg-sign", "-m", &format!("{msg}\n\n{n}"), "-p", commit, &format!("{commit}^{{tree}}")]).await;
    if r.code == 0 { r.out.trim().to_string() } else { commit.to_string() }
}
/// What the commit `c` says in its last line, when Backplane made it.
pub(super) async fn noted(top: &str, c: &str) -> Noted {
    let m = g_ro(top, &["cat-file", "commit", c]).await; if m.code != 0 { return Noted::Nothing }
    let Some((head, text)) = m.out.split_once("\n\n") else { return Noted::Nothing };
    if !head.lines().any(|l| l.starts_with("committer Backplane <backplane@localhost> ")) { return Noted::Nothing }
    let Some(l) = text.trim_end().rsplit('\n').next().and_then(|l| l.strip_prefix(NOTE)) else { return Noted::Nothing };
    serde_json::from_str::<Vec<(String, String)>>(l).map_or(Noted::NotSaid, |v| Noted::Held(v.into_iter().collect()))
}
/// "a, b and 3 more"
fn some(names: &[String]) -> String { let n = names.len().min(5); format!("{}{}", names[..n].join(", "), if names.len() > n { format!(" and {} more", names.len() - n) } else { String::new() }) }
/// The work tree of `top` exactly as `to_ref` had it, as a new snapshot. The current state is snapshotted first (`<ref>-before-restore`),
/// then every file `to_ref` has is written and every file of that current snapshot that `to_ref` lacks is removed (one that git ignores now is not in
/// that snapshot: `to_ref` may have it from before, and it is replaced only when git has its present text, else left alone and named; a file over `BIG` now is in no snapshot as it is, so it is left alone and named), and the result is snapshotted again (`<ref>-restored`): on the branch in a repository Backplane made,
/// else on that ref, the person's branch untouched. Nothing is lost either way: the state before the restore is a commit too.
/// It is done whole or not at all (files/swap.rs). A file that goes through a filter of the repository's own, which the hub does not run
/// (`safe_env`), is left alone while both snapshots have the same of it. A changed one is restored when both have it as it was on disk (`NOTE`),
/// else nothing is.
pub async fn restore(top: &str, thread: &str, to_ref: &str, what: &str, off_branch: bool) -> Result<Restored, String> {
    if crate::copy::on() { return Err("a hub on a copy restores nothing".into()) }
    git::check_operation(top, &git::own_git_dir(top).await?, false).await?;
    let to = ok(git::run_ro(top, &["rev-parse", "--verify", &format!("{to_ref}^{{commit}}")]).await, "rev-parse")?;
    let back = put_cut_back(top).await.map_err(|e| format!("{e}. No file was changed."))?;
    let (before, (removed, left, ignored, _)) = {
        // both locks before the look at the files, or another restore's work would be missing in it, and stay beside this one's
        let _l = repo_lock(top).await; let gd = git::own_git_dir(top).await?; let one = alone(top, &gd).await?;
        let before = snapshot_locked(top, thread, &format!("{to_ref}-before-restore"), &format!("Backplane: snapshot before restoring {what}"), off_branch).await
            .map_err(|e| format!("the current state could not be snapshotted first ({e}). No file was changed."))?;
        let safe = read_repo_cfg(top).await.safe_env;
        let held: std::pin::Pin<Box<dyn std::future::Future<Output = Result<(usize, Vec<String>, Vec<String>, Option<Kept>), String>> + Send + '_>> = Box::pin(restore_held(top, &gd, thread, &before, &to, to_ref, &safe, &one));
        let done = git::with_safe_env(top, safe.clone(), held).await?; (before, done)
    };
    let after = snapshot(top, thread, &format!("{to_ref}-restored"), &format!("Backplane: restore {what}"), off_branch).await;
    let (commit, unsaved) = match after { Ok(s) => (s.commit, String::new()), Err(e) => (String::new(), e) };
    // a commit made only for the note shows as the one it stands on
    let to = if matches!(noted(top, &to).await, Noted::Nothing) { to } else {
        let t = g_ro(top, &["rev-parse", &format!("{to}^{{tree}}"), &format!("{to}^^{{tree}}")]).await; let mut l = t.out.lines();
        if t.code == 0 && l.next() == l.next() { format!("{to}^") } else { to }
    };
    Ok(Restored { to: short(top, &to).await, saved: before.commit, commit, removed, unsaved, left, ignored, back })
}
/// The files of a restore or revert in `top` that a killed hub left half way, as they were before it (swap.rs `put_back`): how many.
pub async fn put_cut_back(top: &str) -> Result<usize, String> {
    let _l = repo_lock(top).await; let t = std::path::PathBuf::from(top);
    tokio::task::spawn_blocking(move || super::swap::git_folder(&t).map_or(Ok(0), |(g, _)| super::swap::put_back(&t, &g.join("backplane-undo")))).await.map_err(|e| e.to_string())?
}
/// The restores cut in the middle in the projects of these folders: thread, number of files and folder, each once however often the hub starts
/// and however many ask at once (two projects in one repository).
pub fn cut_restores(folders: &std::collections::HashSet<String>) -> Vec<(String, usize, std::path::PathBuf)> {
    let at: std::collections::HashSet<_> = folders.iter().filter_map(|f| super::swap::git_folder(Path::new(f))).collect();
    at.into_iter().filter_map(|(g, top)| { let side = g.join("backplane-undo"); if side.join("told").exists() { return None } let (th, n) = super::swap::cut(&top, &side)?; std::fs::File::create_new(side.join("told")).ok()?; Some((th, n, top)) }).collect()
}
/// Whether `/restore` has such a one to put back. An error when that cannot be known, also when another hub is at work there: `/restore` alone would
/// else go on to another folder's last turn. (Asked some times: the other may only be looking, as this does.)
pub async fn is_cut(top: &str) -> Result<bool, String> {
    let side = git_dir_of(top).await?.join("backplane-undo"); let mut n = 0;
    loop { match super::swap::cut_or_why(Path::new(top), &side) {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && n < 10 => { n += 1; tokio::time::sleep(std::time::Duration::from_millis(20)).await }
        r => return r.map(|c| c.is_some()).map_err(|e| e.to_string()) } }
}
/// The files of `restore`, its repository locked and the restores of the project whose git folder is `gd` (`alone`): how many it removed, and the big ones it left.
async fn restore_held(top: &str, gd: &str, thread: &str, before: &Snap, to: &str, to_ref: &str, safe: &[(String, String)], alone: &super::swap::Held) -> Result<(usize, Vec<String>, Vec<String>, Option<Kept>), String> {
    let own = git::free_index(format!("{gd}/backplane-restore-{}.index", git::b64url(thread))).await; // a killed hub's lock would fail the read-tree
    let r = put_back(PutBack { top, gd, thread, idx: &own.idx, alone, now: &before.reference, to, safe, skipped: &before.skipped, big: BIG, changed_only: false, keep: false, exact: revert_number(to_ref).is_some(), held_by: &format!("Snapshot {} has them, and they", before.commit) }).await;
    let _ = std::fs::remove_file(&own.idx);
    r
}
/// The restores of this project for this hub alone (swap.rs `alone`), asked for some times: another may only be looking whether one was cut.
/// Refused when `gd` is not `top`'s own: the lock, the old files and the steps would be in another worktree's.
pub(super) async fn alone(top: &str, gd: &str) -> Result<super::swap::Held, String> {
    super::swap::is_git_folder(Path::new(top), Path::new(gd)).map_err(|e| format!("{e}. No file was changed."))?;
    let side = Path::new(gd).join("backplane-undo"); let one = hold(Path::new(gd)).await?; let whole = |e: String| format!("{e}. No file was changed.");
    if side.join("o.steps").is_file() && !side.join("o.done").exists() { return Err(whole("another restore of this project was cut in the middle just now. Do this again".into())) }
    Ok(one)
}
/// The lock of `alone`, whatever is in that folder.
pub(super) async fn hold(gd: &Path) -> Result<super::swap::Held, String> {
    let side = gd.join("backplane-undo"); let mut one = super::swap::alone(&side);
    for _ in 0..10 { if !one.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await; one = super::swap::alone(&side); }
    one.map_err(|e| format!("{e}. No file was changed."))
}
/// The git folder of `top` as the disk has its name, which need not be text.
pub(super) async fn git_dir_of(top: &str) -> Result<std::path::PathBuf, String> {
    match super::swap::git_of(Path::new(top)) { Ok(g) => Ok(g), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(git::own_git_dir(top).await?.into()), Err(e) => Err(e.to_string()) }
}
/// The work tree `top` from the tree `now` to the tree `to`, whole or not at all (`restore`, git.rs `checkpoint_revert`; the repository locked).
pub(super) struct PutBack<'a> {
    pub top: &'a str, pub gd: &'a str, pub thread: &'a str,
    /** a private index: it holds `to` afterwards */ pub idx: &'a str,
    /** taken before `now` was made */ pub alone: &'a super::swap::Held,
    pub now: &'a str, pub to: &'a str,
    /** the filters not run (`Cfg.safe_env`) */ pub safe: &'a [(String, String)],
    /** big files `now` does not hold as they are */ pub skipped: &'a [String],
    /** a file over this many bytes is left as it is */ pub big: u64,
    /** only what differs between the two is written, not every file; and the empty folder of a submodule `to` lacks goes */ pub changed_only: bool,
    /** keep `now` first (`keep`): nobody has it yet */ pub keep: bool,
    /** `to` is one that `keep` made: the bytes its parent has are written */ pub exact: bool,
    /** who has a file that could not be put back: "<this> are in <folder>" */ pub held_by: &'a str,
}
/// A repo-relative path as git writes it, with `/`: on Windows the disk's walk gives `\`, which git's own lists do not have and `info/exclude` takes for
/// part of the name (the file was so not ignored, and the next snapshot took its text in).
fn git_name(p: &Path) -> String { let s = p.to_string_lossy(); if cfg!(windows) { s.replace('\\', "/") } else { s.into_owned() } }
/// Takes out of `files`, the ones about to be put into `top`, each that would take away a text nobody else has: the state now (`now`) lacks a file git
/// ignores, so what stands there is neither in the snapshot taken first nor, when git has no object with that text, anywhere. It is not put into one
/// either: a file is often ignored for a password in it. Answers what was left alone, as the disk names it, and the unknown ones that are replaced, for `keep`:
/// the text git has may be another form of it (line ends), or one nothing points to.
async fn unsaved_in_the_way(top: &str, new: &Path, files: &mut Vec<std::path::PathBuf>, now: &std::collections::BTreeMap<String, String>, safe: &[(String, String)]) -> Result<(Vec<String>, Vec<std::path::PathBuf>), String> {
    let (t, new, list, names) = (std::path::PathBuf::from(top), new.to_path_buf(), files.clone(), now.keys().cloned().collect::<Vec<_>>());
    let ways = tokio::task::spawn_blocking(move || {
        let exact: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect(); let folded: std::cell::OnceCell<std::collections::HashMap<String, &str>> = Default::default();
        let accents: std::cell::OnceCell<std::collections::HashSet<(u64, u64)>> = Default::default();
        // the state now may have it under another spelling (capitals, an accent), where the disk takes the two for one file
        let known = |p: &Path| { let s = git_name(p); exact.contains(&*s)
            || folded.get_or_init(|| names.iter().map(|n| (n.to_lowercase(), n.as_str())).collect()).get(&s.to_lowercase()).is_some_and(|k| super::swap::one_file(&t, p, Path::new(k)))
            || !s.is_ascii() && super::swap::file_id(&t.join(p)).is_some_and(|id| accents.get_or_init(|| names.iter().filter(|n| !n.is_ascii()).filter_map(|n| super::swap::file_id(&t.join(n))).collect()).contains(&id)) };
        list.into_iter().filter(|f| !super::swap::same(&new.join(f), &t.join(f))).filter_map(|f| { let w = super::swap::unknown_in_the_way(&t, &f, &known); (!w.is_empty()).then_some((f, w)) }).collect::<Vec<_>>()
    }).await.map_err(|e| e.to_string())?;
    if ways.is_empty() { return Ok(Default::default()) }
    // which of them git has the text of. A link, and a name hash-object cannot be asked by, count as not had
    let ask: Vec<&str> = ways.iter().flat_map(|w| &w.1).filter(|p| std::fs::symlink_metadata(Path::new(top).join(p)).is_ok_and(|m| m.is_file())).filter_map(|p| p.to_str()).filter(|p| !p.contains('\n') && !p.starts_with('"')).collect();
    let mut had = std::collections::HashSet::new();
    if !ask.is_empty() {
        let ids = ok(git::with_safe_env(top, unrequired(safe), g_in(top, None, &["hash-object", "--stdin-paths"], format!("{}\n", ask.join("\n")).as_bytes())).await, "hash-object")?;
        // (never fetched from a server to be found)
        let there = ok(git::run_env_in(top, &["cat-file", "--batch-check=%(objecttype)"], &[("GIT_NO_LAZY_FETCH", "1")], format!("{ids}\n").as_bytes()).await, "cat-file")?;
        if ids.lines().count() == ask.len() && there.lines().count() == ask.len() { for (p, t) in ask.iter().zip(there.lines()) { if t == "blob" { had.insert(std::path::PathBuf::from(p)); } } }
    }
    let mut left = std::collections::BTreeSet::new(); let mut stay = std::collections::HashSet::new(); let mut go = std::collections::BTreeSet::new();
    for (f, way) in ways { let (is, lost): (Vec<_>, Vec<_>) = way.into_iter().partition(|p| had.contains(p)); if lost.is_empty() { go.extend(is) } else { stay.insert(f); left.extend(lost.iter().map(|p| git_name(p))); } }
    files.retain(|f| !stay.contains(f)); Ok((left.into_iter().collect(), go.into_iter().collect()))
}
/// `files` (repo-relative) ignored from here on in this clone alone, whatever its .gitignore files say: each by its name in the repository's own
/// `info/exclude`, once.
fn keep_ignored(gd: &str, files: &[String]) -> Result<(), String> {
    let at = exclude_path_for(gd); let common = at.parent().and_then(Path::parent).ok_or("no git folder")?;
    for f in files {
        if f.contains(['\n', '\u{fffd}']) { return Err("its name cannot be written there".into()) }
        let mut l = String::from("/"); for c in f.chars() { if matches!(c, '\\' | '*' | '?' | '[' | ' ') { l.push('\\') } l.push(c) }
        super::syncsafe::keep_line_out_of_git(common, &l).map_err(|e| e.to_string())?;
    }
    Ok(())
}
/// What a restore or a revert says of the files `unsaved_in_the_way` left; "" for none.
pub(super) fn unsaved_note(names: &[String]) -> String {
    if names.is_empty() { return String::new() }
    let one = names.len() == 1; format!("Left as {}, because git ignores {} now and {} text is saved nowhere: {}. {} ignored (.git/info/exclude).", if one { "it is" } else { "they are" }, if one { "it" } else { "them" }, if one { "its" } else { "their" }, some(names), if one { "It stays" } else { "They stay" })
}
/// How many files it removed, the big ones it left, the ignored ones it left (`unsaved_in_the_way`), and what it kept first.
pub(super) async fn put_back(b: PutBack<'_>) -> Result<(usize, Vec<String>, Vec<String>, Option<Kept>), String> {
    let PutBack { top, idx, safe, big: limit, alone: _held_by_the_caller, .. } = b;
    let whole = |e: String| format!("{e}. No file was changed.");
    let (now, now_names) = entries(top, b.now).await.map_err(whole)?;
    let (want, want_names) = entries(top, b.to).await.map_err(whole)?;
    let exact = if b.exact { exact_entries(top, &format!("{}^", b.to)).await.map_err(whole)? } else { Default::default() };
    let side = Path::new(b.gd).join("backplane-undo");
    let step = || super::swap::step(Path::new(top)).map_err(|e| whole(e.to_string()));
    let r = async {
        step()?; ok(g(top, Some(idx), &["read-tree", b.to]).await, "read-tree").map_err(whole)?;
        let names = blanked(safe); let (mut filtered, mut then) = (std::collections::BTreeMap::new(), Default::default());
        if !names.is_empty() {
            let mut all = vec![]; for (n, _) in now_names.iter().chain(&want_names) { all.extend(n); all.push(0) }
            then = through(top, Some(idx), &all, &names).await.map_err(whole)?; filtered = through(top, None, &all, &names).await.map_err(whole)?; filtered.extend(then.clone());
            filtered.retain(|p, _| blob(now.get(p)).or(blob(want.get(p))).is_some());
        }
        let big = |p: &str| super::swap::big_in_the_way(Path::new(top), Path::new(p), limit).map(|b| b.to_string_lossy().into_owned());
        let mut left = std::collections::BTreeSet::new();
        // a big one keeps HEAD's text in the snapshot: changed is what the snapshot says it left out
        for p in filtered.keys() { if now.get(p) != want.get(p) || b.skipped.contains(p) { left.extend(big(p)) } }
        // what goes. Where the disk takes two spellings for one file, one that `to` keeps under its other spelling is not gone
        let mut gone: Vec<&String> = now.keys().filter(|p| !want.contains_key(*p)).collect();
        if !gone.is_empty() {
            let kept: std::collections::HashMap<String, &String> = want.keys().filter(|p| now.contains_key(*p)).map(|p| (p.to_lowercase(), p)).collect();
            // an accent may be spelt in two ways (macOS): there the file itself says which other name it has
            let mut by_file: std::collections::HashMap<(u64, u64), Vec<&String>> = Default::default();
            if gone.iter().any(|p| !p.is_ascii()) { for p in kept.values().filter(|p| !p.is_ascii()) { if let Some(id) = super::swap::file_id(&Path::new(top).join(p)) { by_file.entry(id).or_default().push(p) } } }
            gone.retain(|p| {
                let same = if p.is_ascii() { None } else { super::swap::file_id(&Path::new(top).join(p)).and_then(|id| by_file.get(&id)) };
                !kept.get(&p.to_lowercase()).into_iter().chain(same.into_iter().flatten()).any(|k| super::swap::one_file(Path::new(top), Path::new(p), Path::new(k)))
            });
        }
        // a changed one is written or removed only when both states are held as they were on disk: the one to come, and the one it replaces
        let changed: Vec<(&String, &String)> = filtered.iter().filter(|(p, _)| now.get(*p) != want.get(*p) && !left.contains(*p)).collect();
        if !changed.is_empty() {
            let said = noted(top, b.to).await; let sizes: std::collections::HashMap<_, _> = now_names.iter().map(|(n, s)| (String::from_utf8_lossy(n), *s)).collect();
            let here: Vec<(&str, &str, u64)> = changed.iter().filter_map(|(p, _)| Some((p.as_str(), blob(now.get(*p))?, *sizes.get(p.as_str())?))).collect();
            let here = held(top, &here, safe).await.map_err(whole)?; let many = here.is_none(); let here = here.unwrap_or_default(); let is = |h: &Held, p: &str, id: &str| h.contains(&(p.to_string(), id.to_string()));
            let not_then: Vec<_> = changed.iter().filter(|(p, _)| then.contains_key(*p) && !exact.contains_key(p.as_bytes()) && blob(want.get(*p)).is_some_and(|id| !matches!(&said, Noted::Held(h) if is(h, p, id)))).collect();
            let not_now: Vec<_> = changed.iter().filter(|(p, _)| blob(now.get(*p)).is_some_and(|id| !is(&here, p, id))).collect();
            let lost_now = not_then.is_empty(); let (bad, why) = if !not_then.is_empty() { (not_then, match said {
                Noted::Nothing => "This restore point is from before the update, or from before the filter was set: it does not say whether it has the file as it was on disk",
                Noted::NotSaid => "This restore point does not say which of these files it has as they were on disk: there were too many, or they could not be read",
                Noted::Held(_) => "This restore point has the text the filter made of it, not the file as it was on disk" }) }
            else { (not_now, if many { "These are too many to check that each could be brought back as it is now" } else { "The file as it is now would be lost: git has only the text the filter made of it" }) };
            if !bad.is_empty() {
                let anyway = if lost_now { String::new() } else { bad[0].0.clone() };
                let bad: Vec<String> = bad.iter().map(|(p, f)| format!("{p} (filter \"{f}\")")).collect();
                let how = if anyway.is_empty() { "To go on, move it out of the project and restore again".into() } else { format!("To get it back anyway, run `git checkout {} -- \"{anyway}\"` in the project's folder: your own git runs the filter, and writes it over the file there now", short(top, b.to).await) };
                return Err(whole(format!("{} changed since, and goes through a filter set in this repository's own git config, which Backplane does not run. {why}. {how}", some(&bad))))
            }
        }
        let (new, kept) = (side.join("n"), side.join("o"));
        // an older hub's that was killed: old files it did not get to put back are kept, the rest goes
        if !side.join("o.done").exists() && std::fs::read_dir(&kept).is_ok_and(|mut d| d.next().is_some()) { std::fs::rename(&side, side.with_extension(crate::agents::now_s().to_string())).map_err(|e| whole(e.to_string()))? }
        let _ = std::fs::remove_dir_all(&side);
        let _held = super::swap::begin(&side, b.thread).map_err(|e| whole(e.to_string()))?;
        // written beside, some at a time; those the disk has already are dropped again
        let prefix = format!("--prefix={}/", new.to_string_lossy()); let mut files = vec![];
        let (mut lists, mut size): (Vec<Vec<u8>>, u64) = (vec![], u64::MAX);
        for (n, s) in &want_names {
            let p = String::from_utf8_lossy(n); if (b.changed_only || filtered.contains_key(&*p) || b.exact && !exact.contains_key(n)) && now.get(&*p) == want.get(&*p) { continue }
            size = size.saturating_add(*s); if size > AT_ONCE { lists.push(vec![]); size = *s }
            if let Some(l) = lists.last_mut() { l.extend(n); l.push(0) }
        }
        let named: std::sync::Arc<std::collections::HashSet<std::path::PathBuf>> = std::sync::Arc::new(now.keys().map(Into::into).collect());
        for list in lists {
            step()?; ok(git::with_safe_env(top, unrequired(safe), g_in(top, Some(idx), &["checkout-index", "-f", "-z", "--stdin", &prefix], &list)).await, "checkout-index").map_err(whole)?;
            let those: Vec<&Vec<u8>> = list.split(|b| *b == 0).filter_map(|n| exact.get_key_value(n)).map(|(n, _)| n).collect();
            for (n, id) in those.iter().zip(exact_ids(top, &format!("{}/", new.to_string_lossy()), &those, false).await.map_err(whole)?) {
                let (e, f) = (&exact[*n], new.join(on_disk(n))); set_mode(&f, &e[..6]).map_err(|e| whole(e.to_string()))?;
                let Some(is) = e.rsplit(' ').next().filter(|is| **is != id) else { continue };
                let bytes = git::run_ro_bytes(top, &["cat-file", "blob", is], &[]).await.map_err(|e| whole(format!("git cat-file: {e}")))?; std::fs::write(&f, bytes).map_err(|e| whole(e.to_string()))?;
            }
            // there already: only under the very name the disk was last seen to have, or the file goes with its old spelling in `gone`
            let (t, n, named) = (std::path::PathBuf::from(top), new.clone(), named.clone()); let have: std::collections::HashSet<std::path::PathBuf> = files.iter().cloned().collect();
            let (more, big) = tokio::task::spawn_blocking(move || super::swap::written(&n).map(|v| {
                let mut big = vec![];
                let more: Vec<_> = v.into_iter().filter(|p| !have.contains(p) && {
                    let keep = named.contains(p) && super::swap::same(&n.join(p), &t.join(p)) || super::swap::big_in_the_way(&t, p, limit).map(|b| big.push(b)).is_some();
                    if keep { let _ = std::fs::remove_file(n.join(p)); } !keep
                }).collect();
                (more, big)
            })).await.map_err(|e| whole(e.to_string()))?.map_err(|e| whole(e.to_string()))?;
            files.extend(more); left.extend(big.iter().map(|b| b.to_string_lossy().into_owned()));
        }
        let (unsaved, unknown) = unsaved_in_the_way(top, &new, &mut files, &now, safe).await.map_err(whole)?;
        let mut known = super::swap::Known::default();
        let first = if b.keep { step()?; keep(top, b.thread, &side, b.now, &now, &want, &unknown, safe, &mut known).await.map_err(|e| whole(format!("the state before it could not be kept ({e})")))? } else { None };
        // the .gitignore put back may not name them, and the next snapshot would take them in
        if !unsaved.is_empty() { step()?; keep_ignored(b.gd, &unsaved).map_err(|e| whole(format!("{} could not be kept ignored: {e}", some(&unsaved))))? }
        let gone: Vec<std::path::PathBuf> = gone.into_iter().filter(|p| big(p).map(|b| left.insert(b)).is_none()).map(Into::into).collect(); let n = gone.len(); let (t, k) = (std::path::PathBuf::from(top), kept.clone());
        let keeps = b.keep; let (r, gone) = tokio::task::spawn_blocking(move || (super::swap::swap_known(&t, &new, &files, &gone, &k, keeps.then_some(&known)), gone)).await.map_err(|e| e.to_string())?;
        if let Err(u) = r {
            if u.lost.is_empty() { return Err(whole(u.why)) }
            let lost: Vec<String> = u.lost.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            return Err(format!("{}, and these could not be put back: {}. {} are in {}.", u.why, lost.join(", "), b.held_by, kept.display()))
        }
        // the empty folder of a submodule `to` has stays, though it may be the one of `gone` under another spelling
        let subs: Vec<&Path> = if b.changed_only { want.iter().filter(|(_, e)| e.starts_with("160000")).map(|(p, _)| Path::new(p.as_str())).collect() } else { vec![] };
        let sub = |p: &Path| subs.iter().any(|s| *s == p || super::swap::one_file(Path::new(top), p, s));
        if b.changed_only { for p in &gone { if !sub(p) && std::fs::symlink_metadata(Path::new(top).join(p)).is_ok_and(|m| m.is_dir()) { let _ = std::fs::remove_dir(Path::new(top).join(p)); } } }
        for p in &gone { let mut d = Path::new(top).join(p); while d.pop() && d != Path::new(top) { if d.strip_prefix(top).is_ok_and(sub) || std::fs::remove_dir(&d).is_err() { break } } }
        // one file under two spellings is named once, as the disk has it
        if left.len() > 1 { let all = left.clone(); left.retain(|p| now.contains_key(p) || !all.iter().any(|q| q != p && q.to_lowercase() == p.to_lowercase() && super::swap::one_file(Path::new(top), Path::new(p), Path::new(q)))) }
        Ok((n, left.into_iter().collect(), unsaved, first))
    }.await;
    if !r.as_ref().is_err_and(|e| e.contains("could not be put back")) { let _ = std::fs::remove_dir_all(&side); }
    r
}

/// git as the repository's own identity (`mine`), else as Backplane; the safe environment either way.
async fn as_who(top: &str, mine: bool, args: &[&str]) -> Ran { if mine { git::run(top, args).await } else { g(top, None, args).await } }
/// `as_who` with raw bytes piped on stdin (e.g. `commit-tree` message without argv length limits).
async fn as_who_in(top: &str, mine: bool, args: &[&str], stdin: &[u8]) -> Ran { if mine { git::run_env_in(top, args, &[], stdin).await } else { g_in(top, None, args, stdin).await } }
/// Whether `f` is not on disk. One in a folder that cannot be looked into is not known to be gone.
fn is_gone(top: &str, f: &str) -> bool { use std::io::ErrorKind::{NotADirectory, NotFound}; Path::new(top).join(f).symlink_metadata().is_err_and(|e| matches!(e.kind(), NotFound | NotADirectory)) }
/// Whether a repo-relative path matches Backplane's temp-file naming (`**/.*.bp-tmp-*`).
fn is_bp_tmp_path(p: &str) -> bool {
    p.rsplit('/').next().is_some_and(|n| n.starts_with('.') && n.contains(".bp-tmp-"))
}
/// The files of the index `idx` that are in `gone` (or are `.bp-tmp-*` files) and are gone from disk; git's failure when it does.
/// Runs `git ls-files -z --deleted` with no pathspec argv so hundreds of deleted paths never hit Windows' 32 KB argv limit.
async fn deleted_in(top: &str, idx: &str, gone: &[&str]) -> Result<Vec<String>, Ran> {
    let r = git::run_idx(top, idx, &["ls-files", "-z", "--deleted"]).await;
    if r.code != 0 { return Err(r) }
    let wanted: std::collections::HashSet<&str> = gone.iter().copied().collect();
    // every name ends in a NUL; what git says besides (a folder it cannot look into) stands behind the last
    Ok(r.out.rsplit_once('\0').map_or("", |x| x.0).split('\0')
        .filter(|f| !f.is_empty() && (wanted.contains(*f) || is_bp_tmp_path(f)) && is_gone(top, f))
        .map(str::to_string).collect())
}
/// Paths among `candidates` that match `.gitignore` / exclude rules and are NOT already tracked in `idx`.
/// Passing ignored untracked paths to `git add -A` causes git to refuse the whole add; filtering them keeps the commit alive.
async fn ignored_untracked_in(top: &str, idx: &str, candidates: &[&str]) -> std::collections::HashSet<String> {
    if candidates.is_empty() { return Default::default() }
    let stdin = nul_paths(candidates.iter().copied());
    // check-ignore omits tracked paths. Consult the design ref's index,
    // which may track a different set of files from the person's branch.
    let ci = git::run_idx_in(top, idx, &["check-ignore", "-z", "--stdin"], &stdin).await;
    ci.raw().split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect()
}
/// A design commit kept off the person's branch (`off_branch`, #1188): `files` (repo-relative) as the work tree has them, on top of the
/// last such commit, as a commit on `reference` (`design_ref`); the branch, the real index and the work tree are not touched. The chain
/// follows the branch: while HEAD is an ancestor of the ref's tip it grows on the tip; once the person commits (HEAD moves past it) the next
/// one starts from HEAD with the old tip as its second parent, so nothing recorded becomes unreachable. `msg(base, changed)` writes the
/// message once the change is known: `base` the commit it is measured from ("" for none), `changed` the files that differ from it.
/// Ok(None): the files are as the base has them already. Ok(Some((commit, changed))): the short id and those files. With the identity
/// the branch commits use (the repository's git config, as `commit_design` on the branch); as Backplane (`AUTHOR`) only on a machine
/// where git has none, so the change is recorded all the same.
pub async fn record_on_ref<F, Fut>(top: &str, reference: &str, files: &[String], msg: F) -> Result<Option<(String, Vec<String>)>, String>
where F: FnOnce(String, Vec<String>) -> Fut, Fut: std::future::Future<Output = String> {
    if crate::copy::on() { return Err("a hub on a copy records no commits".into()) }
    let head = git::run_ro(top, &["rev-parse", "-q", "--verify", "HEAD^{commit}"]).await.answer().to_string();
    let at = format!("{reference}^{{commit}}"); let read = || async { git::run_ro(top, &["rev-parse", "-q", "--verify", &at]).await.answer().to_string() };
    let mut tip = read().await; if tip.is_empty() && super::mend::one(top, reference).await { tip = read().await } // broken by a crash
    let on_tip = !tip.is_empty() && (head.is_empty() || git::run_ro(top, &["merge-base", "--is-ancestor", &head, &tip]).await.code == 0);
    let base = if on_tip { tip.clone() } else { head.clone() };
    let gd = git::own_git_dir(top).await?;
    let own = git::free_index(format!("{gd}/backplane-design.index")).await; let idx = own.idx.clone(); // a killed hub's lock would fail the read-tree
    let _ = std::fs::remove_file(&idx);
    let seeded = if base.is_empty() { g(top, Some(&idx), &["read-tree", "--empty"]).await } else { g(top, Some(&idx), &["read-tree", &base]).await };
    // A file that is gone from disk is named only while this index has it: the branch keeps one that an earlier of these commits took out, so
    // `git status` names it again, and git refuses the whole `add` for one name it finds nowhere. A temp file that one of them took in is in no status: asked for here.
    let (gone, mut here): (Vec<&str>, Vec<&str>) = files.iter().map(String::as_str).partition(|f| is_gone(top, f));
    let has = if seeded.code == 0 { deleted_in(top, &idx, &gone).await } else { Ok(vec![]) };
    if seeded.code == 0 && !here.is_empty() {
        let ignored = ignored_untracked_in(top, &idx, &here).await;
        if !ignored.is_empty() {
            here.retain(|p| !ignored.contains(*p));
        }
    }
    let added = match has {
        _ if seeded.code != 0 => seeded,
        Err(r) => r,
        Ok(has) if here.is_empty() && has.is_empty() => { let _ = std::fs::remove_file(&idx); return Ok(None) } // nothing it does not have already (and `add -A` with no name takes everything)
        Ok(has) => {
            // Stream paths over stdin so hundreds/thousands of dirty design files never exceed Windows' 32 KB argv limit (os error 206).
            let stdin = nul_paths(here.into_iter().chain(has.iter().map(String::as_str)));
            g_in(top, Some(&idx), &["--literal-pathspecs", "add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], &stdin).await
        }
    };
    let tree = if added.code == 0 { tree_ok(g(top, Some(&idx), &["write-tree"]).await) } else { ok(added, "add") };
    let _ = std::fs::remove_file(&idx); drop(own);
    let tree = tree?;
    if !base.is_empty() && git::run_ro(top, &["rev-parse", &format!("{base}^{{tree}}")]).await.answer() == tree { return Ok(None) }
    let d = if base.is_empty() { git::run_ro(top, &["ls-tree", "-r", "-z", "--name-only", &tree]).await } else { git::run_ro(top, &["diff-tree", "-r", "-z", "--name-only", &base, &tree]).await };
    let changed: Vec<String> = d.raw().split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect();
    let msg = msg(base.clone(), changed.clone()).await; let msg = msg.as_str();
    let mut a = vec!["commit-tree", "--no-gpg-sign", tree.as_str()];
    if !base.is_empty() { a.extend(["-p", base.as_str()]) }
    if !on_tip && !tip.is_empty() { a.extend(["-p", tip.as_str()]) }
    let mine = git::check_commit_identity(top).await.is_ok();
    let c = ok(as_who_in(top, mine, &a, msg.as_bytes()).await, "commit-tree")?;
    // Bound the reflog argument even for a long single-line message.
    let subject: String = msg.lines().next().unwrap_or(msg).chars().take(512).collect();
    let mut u = vec!["update-ref", "--create-reflog", "-m", &subject, reference, c.as_str()]; if !tip.is_empty() { u.push(tip.as_str()) }
    ok(as_who(top, mine, &u).await, "update-ref")?;
    Ok(Some((short(top, &c).await, changed)))
}

/// Whether a request is plainly a review (files/reviewask.rs, #1305): such a turn runs with the design files read-only.
pub use super::reviewask::{asks_change, is_review};
/// What a review turn's refused write says.
pub fn review_refusal(what: &str) -> String { review_refusal_for(what, false) }
/// What a review turn's refused write says; pinned read-only threads omit the "go ahead" hint because only Allow edits clears a pin.
pub fn review_refusal_for(what: &str, pinned: bool) -> String {
    if pinned {
        format!("Refused: this thread was started read-only (pinned review mode), so the project's design files are read-only (Backplane enforces it). {what} was not changed. Tell the person this thread is pinned read-only and say what should change; they can switch review mode off with one press (the Read-only bar over the message box, Allow edits), and then you may edit.")
    } else {
        format!("Refused: this thread is in review mode, so the project's design files are read-only (Backplane enforces it). {what} was not changed. Tell the person this turn is read-only and say what should change; they can switch review mode off with one press (the Read-only bar over the message box, Allow edits), or say \"go ahead\" in a message, and then you may edit.")
    }
}

/// Items of a KiCad board (footprints, tracks, vias, arcs, zones, drawings, text) or schematic (symbols, wires, labels, junctions, sheets,
/// buses) at the top level of its text: what a mass deletion is measured in.
pub fn count_items(text: &str, schematic: bool) -> usize { items(text, schematic).len() }
/// A board's or schematic's top-level items (those `count_items` counts), each as (what it is, for people; its text; its own uuid, ""
/// for none), in one pass over the text. Library symbols, pads inside a footprint, the header (version, layers, nets, setup) and anything
/// inside a string are not items. The design commits' summary (kicad/canonical.rs `item_changes`) reads them too.
pub fn items(text: &str, schematic: bool) -> Vec<(&'static str, &str, &str)> {
    fn label(w: &str, schematic: bool) -> Option<&'static str> {
        Some(if schematic { match w {
            "symbol" => "symbol", "wire" => "wire", "bus" | "bus_entry" => "bus", "junction" => "junction", "label" | "global_label" | "hierarchical_label" => "label",
            "no_connect" => "no-connect", "sheet" => "sheet", "text" | "text_box" => "text", "polyline" | "rectangle" | "circle" | "arc" => "drawing", "image" => "image", _ => return None } }
        else { match w {
            "footprint" => "footprint", "segment" | "arc" => "track", "via" => "via", "zone" => "zone", "gr_text" | "gr_text_box" => "text",
            "gr_line" | "gr_arc" | "gr_circle" | "gr_rect" | "gr_poly" | "gr_curve" => "drawing", "dimension" => "dimension", "group" => "group", "image" => "image", _ => return None } })
    }
    let b = text.as_bytes(); let mut out = vec![];
    let (mut depth, mut in_str, mut esc, mut i) = (0i32, false, false, 0usize);
    let mut cur: Option<(&'static str, usize, &str)> = None; // (label, start, uuid)
    while i < b.len() {
        let c = b[i];
        if in_str { if esc { esc = false } else if c == b'\\' { esc = true } else if c == b'"' { in_str = false } i += 1; continue }
        match c {
            b'"' => in_str = true,
            b'(' => {
                depth += 1;
                if depth == 2 || depth == 3 {
                    let rest = &text[i + 1..];
                    let w = rest.split(|ch: char| ch.is_whitespace() || ch == '(' || ch == ')').next().unwrap_or("");
                    if depth == 2 { cur = if schematic && w == "symbol" && rest.starts_with("symbol \"") { None } else { label(w, schematic).map(|l| (l, i, "")) } }
                    else if w == "uuid" || w == "tstamp" { if let Some(x) = cur.as_mut() { if x.2.is_empty() { x.2 = rest[w.len()..].split(')').next().unwrap_or("").trim().trim_matches('"') } } }
                }
            }
            b')' => { if depth == 2 { if let Some((l, st, u)) = cur.take() { out.push((l, &text[st..=i], u)) } } depth -= 1 }
            _ => {}
        }
        i += 1;
    }
    out
}
/// The smallest loss that counts as a mass deletion, whatever the share: a small board's few parts are not guarded by a ratio.
pub const MASS_FLOOR: usize = 10;
/// A mass deletion: more than a fifth of a document's items gone (net: what was added back counts), and at least `MASS_FLOOR`. The line
/// that says so, None when it is not one.
pub fn mass_loss(file: &str, before: usize, after: usize) -> Option<String> {
    let lost = before.saturating_sub(after);
    (lost >= MASS_FLOOR && lost * 5 > before).then(|| format!("{file}: {lost} of its {before} items removed ({}%)", lost * 100 / before.max(1)))
}

#[cfg(test)] #[path = "snapshot_pin_tests.rs"] mod pin_tests;
#[cfg(test)] #[path = "restore_tests.rs"] mod restore_tests;
#[cfg(test)]
pub(super) mod tests {
    use super::*;
    #[test] fn items_are_counted_at_the_top_level_and_a_mass_deletion_needs_a_fifth_and_the_floor() {
        let pcb = "(kicad_pcb (version 20241229)\n (net 0 \"\")\n (footprint \"R\" (at 1 2) (pad \"1\" smd rect))\n (footprint \"C\" (property \"Reference\" \"(segment\"))\n (segment (start 0 0) (end 1 1))\n (via (at 1 1))\n (zone (net 1))\n (gr_line (start 0 0))\n)";
        assert_eq!(count_items(pcb, false), 6, "a '(segment' inside a string or a pad inside a footprint is no item");
        let sch = "(kicad_sch (version 1) (lib_symbols (symbol \"Device:R\" (symbol \"R_0_1\")))\n (symbol (lib_id \"Device:R\") (at 1 1))\n (wire (pts))\n (label \"A\")\n (junction (at 1 1)))";
        assert_eq!(count_items(sch, true), 4, "library symbols are not placed symbols");
        assert_eq!(mass_loss("b.kicad_pcb", 460, 46).as_deref(), Some("b.kicad_pcb: 414 of its 460 items removed (90%)"));
        assert_eq!(mass_loss("b", 100, 85), None, "15% is not a mass deletion");
        assert_eq!(mass_loss("b", 20, 12), None, "under the floor");
        assert_eq!(mass_loss("b", 2, 0), None, "a two-part board: the floor");
        assert_eq!(mass_loss("b", 100, 120), None, "growth");
    }
    /// Windows: braces in an argument crossed Git's sh as nothing (`HEAD^{tree}` was `HEAD^tree`), so a snapshot taken at once after another made a second commit and a restore
    /// said "Needed a single revision". The same revisions, spelt with braces, must name the same objects on every platform.
    #[tokio::test] async fn revisions_spelt_with_braces_reach_git_whole_and_a_restore_works_end_to_end() {
        let d = crate::plat::tmp::dir("snap-braces"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.kicad_sch"), "(kicad_sch)").unwrap();
        let e = ensure_repo(&root, None, false).await.unwrap();
        let head = git::run_ro(&e.top, &["rev-parse", "-q", "--verify", "HEAD"]).await.out.trim().to_string();
        let tree = git::run_ro(&e.top, &["show", "-s", "--format=%T", "HEAD"]).await.out.trim().to_string();
        assert_eq!((head.len(), tree.len()), (40, 40), "{head} {tree}");
        for (a, want) in [("HEAD^{tree}".to_string(), &tree), (format!("{head}^{{tree}}"), &tree), ("HEAD^{commit}".to_string(), &head), (format!("{head}^{{commit}}"), &head)] {
            assert_eq!(git::run_ro(&e.top, &["rev-parse", "--verify", &a]).await.out.trim(), want.as_str(), "{a}");
        }
        let s = snapshot(&e.top, "t1", &snap_ref("t1", 1), "x", false).await.unwrap(); assert!(!s.made, "nothing changed since the first commit: {s:?}");
        std::fs::write(d.join("a.kicad_sch"), "(kicad_sch changed)").unwrap();
        let s2 = snapshot(&e.top, "t1", &snap_ref("t1", 2), "x", false).await.unwrap(); assert!(s2.made, "{s2:?}");
        std::fs::write(d.join("a.kicad_sch"), "(kicad_sch ruined)").unwrap();
        restore(&e.top, "t1", &snap_ref("t1", 2), "t1 test", false).await.unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a.kicad_sch")).unwrap(), "(kicad_sch changed)", "restored to the snapshot");
    }
    /// The folder's own .gitignore keeps its lines in every encoding, and git heeds them in the first commit.
    #[tokio::test] async fn a_gitignore_that_is_not_utf8_keeps_its_lines() {
        let own = "*.log\r\nsecret.key\r\n"; let wide = |be: bool| { let mut v = if be { vec![0xfe, 0xff] } else { vec![0xff, 0xfe] }; for u in own.encode_utf16() { v.extend(if be { u.to_be_bytes() } else { u.to_le_bytes() }) } v };
        let latin = [b"# gr\xfcn\r\n".as_slice(), own.as_bytes()].concat(); let bom = [b"\xef\xbb\xbf".as_slice(), own.as_bytes()].concat();
        for (n, bytes, want) in [("le", wide(false), own.as_bytes().to_vec()), ("be", wide(true), own.as_bytes().to_vec()), ("latin", latin.clone(), latin), ("bom", bom.clone(), bom)] {
            let d = crate::plat::tmp::dir(&format!("snap-gi-{n}")); let root = d.to_string_lossy().into_owned();
            for f in ["a.log", "secret.key", "b.kicad_pcb", "b.kicad_prl"] { std::fs::write(d.join(f), "x").unwrap() } std::fs::write(d.join(".gitignore"), &bytes).unwrap();
            let e = ensure_repo(&root, None, true).await.unwrap(); let now = std::fs::read(d.join(".gitignore")).unwrap();
            assert!(now.starts_with(&want) && now.ends_with(GITIGNORE.as_bytes()), "{n}: {}", String::from_utf8_lossy(&now));
            assert_eq!(files_of(&e.top, FIRST_REF).await.unwrap().into_iter().collect::<Vec<_>>(), [".gitignore", "b.kicad_pcb"], "{n}");
        }
        // none: ours alone; ours there already: as it is; UTF-16 cut short: its bytes stay
        assert_eq!(gitignore_with_ours(b"").unwrap(), GITIGNORE.as_bytes()); assert_eq!(gitignore_with_ours(GITIGNORE.as_bytes()), None);
        assert!(gitignore_with_ours(&[0xff, 0xfe, b'a']).unwrap().starts_with(&[0xff, 0xfe, b'a', b'\n', b'\n']));
        assert_eq!(gitignore_with_ours(b"x").unwrap(), format!("x\n\n{GITIGNORE}").into_bytes());
    }
    #[tokio::test] async fn a_huge_file_is_left_out_and_named() {
        let d = crate::plat::tmp::dir("snap-big"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.kicad_sch"), "(kicad_sch)").unwrap();
        let f = std::fs::File::create(d.join("scan.raw")).unwrap(); f.set_len(BIG + 1).unwrap(); // sparse: no disk used
        let e = ensure_repo(&root, None, false).await.unwrap();
        assert_eq!(e.skipped, ["scan.raw"]); assert!(e.line().contains("Left out, over 50 MB each: scan.raw."), "{}", e.line());
        assert!(!files_of(&e.top, "HEAD").await.unwrap().contains("scan.raw"));
        assert!(d.join("scan.raw").exists(), "left on disk");
        // a restore never removes a file no snapshot holds
        std::fs::write(d.join("a.kicad_sch"), "(kicad_sch changed)").unwrap();
        restore(&e.top, "t1", "HEAD", "t1 test", false).await.unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a.kicad_sch")).unwrap(), "(kicad_sch)"); assert!(d.join("scan.raw").exists());
    }
    #[tokio::test] async fn keep_off_my_branch_leaves_a_repository_backplane_made_unborn_and_snapshots_and_restore_still_work() {
        let d = crate::plat::tmp::dir("snap-offbranch"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("b.kicad_pcb"), "(kicad_pcb)").unwrap();
        let e = ensure_repo(&root, None, true).await.unwrap();
        assert!(e.made && e.off_branch && e.line().contains("on refs/backplane/first; the branch is left to you"), "{e:?}");
        assert_ne!(git::run_ro(&e.top, &["rev-parse", "-q", "--verify", "HEAD"]).await.code, 0, "no commit on the branch: it is the person's to start");
        assert_eq!(files_of(&e.top, FIRST_REF).await.unwrap().into_iter().collect::<Vec<_>>(), [".gitignore", "b.kicad_pcb"], "the first state is recorded all the same");
        std::fs::write(d.join("b.kicad_pcb"), "(kicad_pcb (footprint))").unwrap();
        let s = snapshot(&e.top, "t1", &snap_ref("t1", 1), "x", true).await.unwrap();
        assert!(s.made && !s.on_branch, "{s:?}"); assert!(s.line().contains("on its own ref; your branch is untouched"));
        assert_ne!(git::run_ro(&e.top, &["rev-parse", "-q", "--verify", "HEAD"]).await.code, 0, "still nothing on the branch");
        std::fs::write(d.join("b.kicad_pcb"), "(kicad_pcb gone)").unwrap();
        let r = restore(&e.top, "t1", &snap_ref("t1", 1), "t1 test", true).await.unwrap();
        assert_eq!(std::fs::read_to_string(d.join("b.kicad_pcb")).unwrap(), "(kicad_pcb (footprint))", "/restore works off the branch: {r:?}");
        assert_ne!(git::run_ro(&e.top, &["rev-parse", "-q", "--verify", "HEAD"]).await.code, 0);
        // by default (the option off) the same repository's snapshots are commits on its branch, as before
        let d2 = crate::plat::tmp::dir("snap-onbranch"); std::fs::write(d2.join("b.kicad_pcb"), "(kicad_pcb)").unwrap();
        let e2 = ensure_repo(&d2.to_string_lossy(), None, false).await.unwrap(); assert!(!e2.off_branch);
        std::fs::write(d2.join("b.kicad_pcb"), "(kicad_pcb (footprint))").unwrap();
        let s2 = snapshot(&e2.top, "t1", &snap_ref("t1", 1), "x", false).await.unwrap();
        assert!(s2.on_branch && s2.made); assert_eq!(git::run_ro(&e2.top, &["rev-list", "--count", "HEAD"]).await.out.trim(), "2");
    }
    #[test] fn a_home_or_the_root_is_no_project() {
        let d = crate::plat::tmp::dir("snap-home");
        assert_eq!(not_a_project(&d, Some(&d)).as_deref(), Some("it is your home folder"));
        assert_eq!(not_a_project(Path::new("/"), None).as_deref(), Some("it is the filesystem's root"));
        assert_eq!(not_a_project(&d, None), None);
        assert_eq!(not_a_project(&std::env::temp_dir(), None).as_deref(), Some("it is a system folder"));
        #[cfg(unix)] assert_eq!(not_a_project(Path::new("/usr"), None).as_deref(), Some("it is a system folder"));
    }
    #[tokio::test] async fn clean_fast_path_skips_commit_and_leaves_real_index_untouched() {
        let d = crate::plat::tmp::dir("snap-clean-fast");
        let top = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.txt"), "hello\n").unwrap();
        ok(g(&top, None, &["init", "-q"]).await, "init").unwrap();
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();
        let real_idx = d.join(".git/index");
        let before_stamp = index_stamp(&real_idx).unwrap();
        let head = g_ro(&top, &["rev-parse", "HEAD"]).await.out.trim().to_string();
        let s = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap();
        assert!(!s.made, "clean tree must not create a new commit: {s:?}");
        assert_eq!(g_ro(&top, &["rev-parse", &snap_ref("t1", 1)]).await.out.trim(), head);
        assert_eq!(index_stamp(&real_idx).unwrap(), before_stamp, "real .git/index must not be touched");
    }
    #[tokio::test] async fn big_files_untracked_and_modified_tracked_are_excluded_accurately() {
        let d = crate::plat::tmp::dir("snap-big-edge");
        let top = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        std::fs::write(d.join("tracked.bin"), "small\n").unwrap();
        ok(g(&top, None, &["init", "-q"]).await, "init").unwrap();
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();
        // 1. Only an untracked >BIG file: clean fast-path, skipped named, not in tree
        let f = std::fs::File::create(d.join("huge_untracked.bin")).unwrap();
        f.set_len(BIG + 1).unwrap();
        let s1 = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap();
        assert!(!s1.made, "only untracked >BIG file should not make a commit: {s1:?}");
        assert_eq!(s1.skipped, ["huge_untracked.bin"]);
        assert!(!files_of(&top, &snap_ref("t1", 1)).await.unwrap().contains("huge_untracked.bin"));
        // 2. Small dirty file + tracked file grown >BIG + untracked >BIG file
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        let f2 = std::fs::OpenOptions::new().write(true).open(d.join("tracked.bin")).unwrap();
        f2.set_len(BIG + 1).unwrap();
        let s2 = snapshot(&top, "t1", &snap_ref("t1", 2), "turn 2", false).await.unwrap();
        assert!(s2.made, "dirty a.txt must be committed: {s2:?}");
        assert_eq!(s2.skipped, ["huge_untracked.bin", "tracked.bin"]);
        assert_eq!(g_ro(&top, &["show", &format!("{}:a.txt", snap_ref("t1", 2))]).await.out, "two\n");
        assert_eq!(g_ro(&top, &["show", &format!("{}:tracked.bin", snap_ref("t1", 2))]).await.out, "small\n", "tracked >BIG file keeps HEAD version");
        assert!(!files_of(&top, &snap_ref("t1", 2)).await.unwrap().contains("huge_untracked.bin"));
    }
    /// A big file's name is a name: as a pattern `part [1].step` took `part 1.step` out of the snapshot, and a restore left the agent's text there.
    #[cfg(not(windows))] // `*` is in no name there
    #[tokio::test] async fn a_big_file_named_like_a_pattern_takes_no_other_file_out_of_the_snapshot() {
        for (tracked, big) in [(false, "part [1].step"), (true, "part [1].step"), (false, "[a-z]*"), (true, "[a-z]*")] {
            let d = crate::plat::tmp::dir("snap-big-pattern"); let top = d.to_string_lossy().into_owned();
            for f in ["part 1.step", "notes.txt"] { std::fs::write(d.join(f), "committed\n").unwrap() }
            if tracked { std::fs::write(d.join(big), "small\n").unwrap() }
            for a in [&["init", "-q"][..], &["add", "-A"], &["commit", "-qm", "init"]] { ok(g(&top, None, a).await, a[0]).unwrap(); }
            for f in ["part 1.step", "notes.txt", "part 1.new"] { std::fs::write(d.join(f), "the person's\n").unwrap() }
            std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(d.join(big)).unwrap().set_len(BIG + 1).unwrap();
            let s = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap(); assert_eq!(s.skipped, [big]);
            let now = tree_now(&top, "review").await.unwrap();
            for at in [snap_ref("t1", 1), now] { for f in ["part 1.step", "notes.txt", "part 1.new"] {
                assert_eq!(g_ro(&top, &["show", &format!("{at}:{f}")]).await.out, "the person's\n", "{big} tracked {tracked}: {f} in {at}");
            } }
            let r = g_ro(&top, &["cat-file", "-p", &format!("{}:{big}", snap_ref("t1", 1))]).await; if tracked { assert_eq!(r.out, "small\n") } else { assert_ne!(r.code, 0, "{big} is in it") }
        }
    }
    #[tokio::test] async fn a_lock_a_killed_hub_left_does_not_end_a_threads_undo() {
        let d = crate::plat::tmp::dir("undo-left-lock"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.txt"), "one").unwrap(); std::fs::write(d.join("gone.txt"), "back").unwrap(); let top = ensure_repo(&root, None, false).await.unwrap().top;
        snapshot(&top, "th", &snap_ref("th", 1), "m", true).await.unwrap();
        let gd = git_dir_fast(&top).await.unwrap(); let name = format!("backplane-restore-{}.index", git::b64url("th")); let lock = format!("{gd}/{name}.lock");
        for old in [false, true] {
            std::fs::write(d.join("a.txt"), format!("two {old}")).unwrap(); std::fs::remove_file(d.join("gone.txt")).unwrap(); std::fs::write(d.join("new.txt"), "new").unwrap();
            std::fs::write(&lock, "half").unwrap();
            if old { std::fs::OpenOptions::new().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(700)).unwrap() }
            let r = restore(&top, "th", &snap_ref("th", 1), "th test", true).await.unwrap_or_else(|e| panic!("old lock {old}: {e}")); assert_eq!(r.removed, 1);
            assert_eq!((std::fs::read_to_string(d.join("a.txt")).unwrap(), std::fs::read_to_string(d.join("gone.txt")).unwrap(), d.join("new.txt").exists()), ("one".into(), "back".into(), false));
            assert_eq!(g_ro(&top, &["show", &format!("{}-before-restore:a.txt", snap_ref("th", 1))]).await.out, format!("two {old}"), "what the undo replaced is kept");
            assert_eq!(Path::new(&lock).exists(), !old, "a held one stays, an old one goes"); let _ = std::fs::remove_file(&lock);
            assert_eq!(std::fs::read_dir(&gd).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&name)).count(), 0, "no index is left");
        }
    }
    #[tokio::test] async fn a_lock_a_killed_hub_left_does_not_end_the_design_records() {
        let d = crate::plat::tmp::dir("design-left-lock"); let root = d.to_string_lossy().into_owned();
        for f in ["b.kicad_pcb", "gone.kicad_sch", "note.txt"] { std::fs::write(d.join(f), "one").unwrap() } let top = ensure_repo(&root, None, false).await.unwrap().top;
        let gd = git_dir_fast(&top).await.unwrap(); let (name, r) = ("backplane-design.index", design_ref("main")); let lock = format!("{gd}/{name}.lock");
        let head = g_ro(&top, &["rev-parse", "HEAD"]).await.out; let real = std::fs::read(format!("{gd}/index")).unwrap();
        std::fs::remove_file(d.join("gone.kicad_sch")).unwrap(); std::fs::write(d.join("note.txt"), "not a design file").unwrap();
        for old in [false, true] {
            std::fs::write(d.join("b.kicad_pcb"), format!("two {old}")).unwrap(); std::fs::write(d.join("new.kicad_sch"), format!("new {old}")).unwrap();
            std::fs::write(&lock, "half").unwrap();
            if old { std::fs::OpenOptions::new().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(700)).unwrap() }
            let files: Vec<String> = ["b.kicad_pcb", "new.kicad_sch", "gone.kicad_sch"].iter().take(if old { 2 } else { 3 }).map(|f| f.to_string()).collect();
            let made = record_on_ref(&top, &r, &files, |_, _| async { "design: test".to_string() }).await.unwrap_or_else(|e| panic!("old lock {old}: {e}")); assert_eq!(made.expect("a commit").1.len(), files.len());
            assert_eq!(files_of(&top, &r).await.unwrap().into_iter().filter(|f| f != ".gitignore").collect::<Vec<_>>(), ["b.kicad_pcb", "new.kicad_sch", "note.txt"]);
            for (f, want) in [("b.kicad_pcb", format!("two {old}")), ("new.kicad_sch", format!("new {old}")), ("note.txt", "one".into())] { assert_eq!(g_ro(&top, &["show", &format!("{r}:{f}")]).await.out, want, "{f}") }
            assert_eq!(Path::new(&lock).exists(), !old, "a held one stays, an old one goes"); let _ = std::fs::remove_file(&lock);
            assert_eq!(std::fs::read_dir(&gd).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(name)).count(), 0, "no index is left");
        }
        assert_eq!((g_ro(&top, &["rev-parse", "HEAD"]).await.out, std::fs::read(format!("{gd}/index")).unwrap()), (head, real), "the branch and its index are as they were");
    }
    /// A `.gitattributes` that is a link, which git does not follow and warns of, and files dated ahead, which `write-tree` reads again each time: it then warns every time.
    #[cfg(unix)] pub(in crate::files) async fn a_repo_git_warns_in(name: &str, files: &[&str]) -> (crate::plat::tmp::TempDir, String) {
        let d = crate::plat::tmp::dir(name); let root = d.to_string_lossy().into_owned();
        for f in files { std::fs::write(d.join(f), "one").unwrap() }
        let top = ensure_repo(&root, None, false).await.unwrap().top; // before the link: its first commit is another place that takes an id
        std::fs::write(d.join("rules"), "").unwrap(); std::os::unix::fs::symlink("rules", d.join(".gitattributes")).unwrap();
        let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(1_000_000);
        for f in files { std::fs::write(d.join(f), "two").unwrap(); std::fs::OpenOptions::new().write(true).open(d.join(f)).unwrap().set_modified(ahead).unwrap() }
        let i = format!("{}/warns.index", git_dir_fast(&top).await.unwrap()); let _ = g(&top, Some(&i), &["add", "-A"]).await;
        let t = g(&top, Some(&i), &["write-tree"]).await; assert!(t.code == 0 && t.err.contains("warning: "), "git warns beside the id, or this test proves nothing: {}", t.err); let _ = std::fs::remove_file(&i);
        (d, top)
    }
    #[cfg(unix)] #[tokio::test] async fn a_warning_does_not_end_the_snapshot_before_a_turn() {
        let (_d, top) = a_repo_git_warns_in("warn-turn", &["a.txt"]).await;
        for (turn, off) in [(1, true), (2, false)] { let s = snapshot(&top, "th", &snap_ref("th", turn), "m", off).await.unwrap(); assert_eq!(g_ro(&top, &["show", &format!("{}:a.txt", s.reference)]).await.out, "two"); }
    }
    #[cfg(unix)] #[tokio::test] async fn a_warning_is_no_part_of_the_tree_now() {
        let (_d, top) = a_repo_git_warns_in("warn-now", &["a.txt"]).await;
        let t = tree_now(&top, "review").await.unwrap(); assert_eq!(t.len(), 40, "{t}"); assert_eq!(g_ro(&top, &["cat-file", "-p", &format!("{t}:a.txt")]).await.out, "two");
    }
    /// `ls-files --deleted` says of a file in such a folder both that it cannot look and that it is deleted.
    #[cfg(unix)] #[tokio::test] async fn a_folder_that_cannot_be_looked_into_does_not_end_the_design_records() {
        use std::os::unix::fs::PermissionsExt; let d = crate::files::syncsafe::tests::a_write_under_way("shut-design"); let top = d.to_string_lossy().into_owned(); let r = design_ref("main");
        let shut = |m| std::fs::set_permissions(d.join("lib.pretty"), std::fs::Permissions::from_mode(m)).unwrap(); std::fs::write(d.join("b.kicad_pcb"), "one").unwrap(); let files = ["b.kicad_pcb".to_string()];
        shut(0); let as_root = std::fs::read_dir(d.join("lib.pretty")).is_ok(); let made = record_on_ref(&top, &r, &files, |_, _| async { "design: test".to_string() }).await; shut(0o755);
        if as_root { return } assert_eq!(made.unwrap().expect("a commit").1, files, "the board alone: nothing is known of the folder's files");
    }
    #[cfg(unix)] #[tokio::test] async fn a_warning_does_not_end_the_design_records() {
        let (_d, top) = a_repo_git_warns_in("warn-design", &["b.kicad_pcb"]).await; let r = design_ref("main"); let files = ["b.kicad_pcb".to_string()];
        let made = record_on_ref(&top, &r, &files, |_, _| async { "design: test".to_string() }).await.unwrap(); assert_eq!(made.expect("a commit").1, files);
        assert_eq!(g_ro(&top, &["show", &format!("{r}:b.kicad_pcb")]).await.out, "two");
        assert!(record_on_ref(&top, &r, &files, |_, _| async { "design: again".to_string() }).await.unwrap().is_none(), "nothing changed: no second commit");
    }
    #[tokio::test] async fn a_lock_a_killed_hub_left_on_the_status_index_goes_once_it_is_old() {
        let d = crate::plat::tmp::dir("status-left-lock"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.txt"), "one").unwrap(); let top = ensure_repo(&root, None, false).await.unwrap().top;
        let lock = format!("{}/backplane-snap-status.index.lock", git_dir_fast(&top).await.unwrap()); std::fs::write(&lock, "half").unwrap();
        for (turn, old) in [(1, false), (2, true)] {
            if old { std::fs::OpenOptions::new().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(700)).unwrap() }
            std::fs::write(d.join("a.txt"), format!("two {old}")).unwrap(); let s = snapshot(&top, "th", &snap_ref("th", turn), "m", true).await.unwrap();
            assert_eq!(g_ro(&top, &["show", &format!("{}:a.txt", s.reference)]).await.out, format!("two {old}")); assert_eq!(Path::new(&lock).exists(), !old);
        }
    }
    #[tokio::test] async fn a_lock_a_killed_hub_left_does_not_end_the_snapshots_before_a_turn() {
        let d = crate::plat::tmp::dir("snap-left-lock"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.txt"), "one").unwrap(); let top = ensure_repo(&root, None, false).await.unwrap().top;
        let gd = git_dir_fast(&top).await.unwrap(); let lock = format!("{gd}/backplane-snap-turn.index.lock"); let mut turn = 0;
        // a few files go one way, many the other
        for files in [1, 60] { for old in [false, true] {
            turn += 1; for i in 0..files { std::fs::write(d.join(format!("f{i}")), format!("{turn} {i}")).unwrap() }
            std::fs::write(&lock, "half").unwrap();
            if old { std::fs::OpenOptions::new().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(700)).unwrap() }
            for off in [true, false] { let s = snapshot(&top, "th", &snap_ref("th", turn), "m", off).await.unwrap_or_else(|e| panic!("{files} files, old lock {old}: {e}"));
                assert_eq!(g_ro(&top, &["show", &format!("{}:f{}", s.reference, files - 1)]).await.out, format!("{turn} {}", files - 1)); }
            std::fs::write(d.join("f0"), format!("{turn} again")).unwrap(); let t = tree_now(&top, "review").await.unwrap();
            assert_eq!(g_ro(&top, &["cat-file", "-p", &format!("{t}:f0")]).await.out, format!("{turn} again"));
            assert_eq!(Path::new(&lock).exists(), !old, "a held one stays, an old one goes"); let _ = std::fs::remove_file(&lock);
            let beside = std::fs::read_dir(&gd).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("backplane-snap-turn.index.")).count(); assert_eq!(beside, 0);
        } }
    }
    #[tokio::test] async fn gitignore_update_drops_newly_ignored_untracked_file() {
        let d = crate::plat::tmp::dir("snap-gitignore");
        let top = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        ok(g(&top, None, &["init", "-q"]).await, "init").unwrap();
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();
        std::fs::write(d.join("temp.log"), "noise\n").unwrap();
        std::fs::write(d.join("keep.txt"), "keep\n").unwrap();
        let s1 = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap();
        assert!(s1.made);
        assert!(files_of(&top, &snap_ref("t1", 1)).await.unwrap().contains("temp.log"));
        // Now ignore *.log
        std::fs::write(d.join(".gitignore"), "*.log\n").unwrap();
        let s2 = snapshot(&top, "t1", &snap_ref("t1", 2), "turn 2", false).await.unwrap();
        assert!(s2.made);
        let f2 = files_of(&top, &snap_ref("t1", 2)).await.unwrap();
        assert!(!f2.contains("temp.log"), "newly ignored file must be dropped from turn 2 snapshot: {f2:?}");
        assert!(f2.contains("keep.txt") && f2.contains(".gitignore"));
    }
    /// A file rewritten with the same size in the second its index was written: the snapshot has the new text. The times are set, not
    /// waited for: file and index both carry one whole second in the past, as after a commit and an edit within it.
    #[tokio::test] async fn an_edit_in_the_second_of_the_last_commit_is_in_the_snapshot() {
        let d = crate::plat::tmp::dir("snap-same-second");
        let top = d.to_string_lossy().into_owned();
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let at = |p: &Path| std::fs::OpenOptions::new().write(true).open(p).unwrap().set_modified(then).unwrap();
        let f = d.join("mod.txt");
        ok(g(&top, None, &["init", "-q"]).await, "init").unwrap();
        // the change time cannot be set, so git is told to go by the others
        ok(g(&top, None, &["config", "core.trustctime", "false"]).await, "config").unwrap();
        std::fs::write(&f, "v1\n").unwrap(); at(&f);
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();
        at(&d.join(".git/index"));
        std::fs::write(&f, "v2\n").unwrap(); at(&f);
        let s = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap();
        assert!(s.made, "the edit is seen: {s:?}");
        assert_eq!(g_ro(&top, &["show", &format!("{}:mod.txt", snap_ref("t1", 1))]).await.out, "v2\n");
    }
    #[tokio::test] async fn staged_deleted_special_filenames_and_external_commit_invalidate_status_index() {
        let d = crate::plat::tmp::dir("snap-edge-paths");
        let top = d.to_string_lossy().into_owned();
        std::fs::write(d.join("del.txt"), "gone\n").unwrap();
        std::fs::write(d.join("mod.txt"), "v1\n").unwrap();
        ok(g(&top, None, &["init", "-q"]).await, "init").unwrap();
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();
        // Prime status index with a clean snapshot first
        let s0 = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap();
        assert!(!s0.made);
        // External staged file + unstaged mod + deleted file + glob-special filename
        std::fs::write(d.join("staged.txt"), "staged\n").unwrap();
        ok(g(&top, None, &["add", "staged.txt"]).await, "stage").unwrap();
        std::fs::write(d.join("mod.txt"), "v2\n").unwrap();
        std::fs::remove_file(d.join("del.txt")).unwrap();
        let weird = if cfg!(windows) { "weird[1].txt" } else { "weird[1]*:file.txt" };
        std::fs::write(d.join(weird), "special\n").unwrap();
        let s2 = snapshot(&top, "t1", &snap_ref("t1", 2), "turn 2", false).await.unwrap();
        assert!(s2.made);
        let f2 = files_of(&top, &snap_ref("t1", 2)).await.unwrap();
        assert!(f2.contains("staged.txt") && f2.contains("mod.txt") && f2.contains(weird) && !f2.contains("del.txt"), "{f2:?}");
        assert_eq!(g_ro(&top, &["show", &format!("{}:mod.txt", snap_ref("t1", 2))]).await.out, "v2\n");
        // External commit moves HEAD and real .git/index -> next snapshot must see clean new HEAD
        ok(g(&top, None, &["add", "-A"]).await, "add2").unwrap();
        ok(g(&top, None, &["commit", "-qm", "user commit"]).await, "commit2").unwrap();
        let s3 = snapshot(&top, "t1", &snap_ref("t1", 3), "turn 3", false).await.unwrap();
        assert!(!s3.made, "after user commits everything, snapshot must be clean: {s3:?}");
    }
    #[tokio::test] async fn ensure_repo_adds_backplane_exclude_for_existing_git_repo() {
        let d = crate::plat::tmp::dir("snap-existing-excl");
        let top = d.to_string_lossy().into_owned();
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        ok(g(&top, None, &["init", "-q"]).await, "init").unwrap();
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();
        std::fs::create_dir_all(d.join(".backplane/cache")).unwrap();
        std::fs::write(d.join(".backplane/cache/state.bin"), "internal\n").unwrap();

        let ensured = ensure_repo(&top, None, false).await.unwrap();
        assert!(!ensured.made, "existing repo is not re-initialized");
        let excl = std::fs::read_to_string(d.join(".git/info/exclude")).unwrap();
        assert!(excl.lines().any(|l| l.trim() == "/.backplane/"), "expected /.backplane/ in .git/info/exclude: {excl}");

        // Snapshot should be clean because .backplane/ is locally excluded and tracked .gitignore is untouched.
        let s1 = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap();
        assert!(!s1.made, "internal .backplane/ files must not trigger a snapshot commit: {s1:?}");
        assert!(!d.join(".gitignore").exists(), "must not touch tracked .gitignore on existing repos");
    }
    #[tokio::test] async fn head_commit_without_gitignore_preserves_turn_index_and_with_gitignore_reseeds() {
        let d = crate::plat::tmp::dir("snap-turn-index-head");
        let top = d.to_string_lossy().into_owned();
        std::fs::write(d.join("base.txt"), "v1\n").unwrap();
        ok(g(&top, None, &["init", "-q"]).await, "init").unwrap();
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();

        // Create >32 untracked files so snapshot takes the persistent turn-index full-add path.
        std::fs::create_dir_all(d.join("exports")).unwrap();
        for i in 0..35 {
            std::fs::write(d.join(format!("exports/part_{i:02}.stl")), format!("solid {i}\n")).unwrap();
        }
        let s1 = snapshot(&top, "t1", &snap_ref("t1", 1), "turn 1", false).await.unwrap();
        assert!(s1.made);
        let gd = git_dir_fast(&top).await.unwrap();
        let turn_idx = Path::new(&gd).join("backplane-snap-turn.index");
        assert!(turn_idx.is_file(), "persistent turn index created");

        // Commit a regular tracked file (no .gitignore change): turn index stays valid and snapshot captures both new HEAD and untracked files.
        std::fs::write(d.join("base.txt"), "v2\n").unwrap();
        ok(g(&top, None, &["add", "base.txt"]).await, "add base").unwrap();
        ok(g(&top, None, &["commit", "-qm", "update base"]).await, "commit base").unwrap();
        std::fs::write(d.join("exports/part_00.stl"), "solid 0 updated\n").unwrap();
        let s2 = snapshot(&top, "t1", &snap_ref("t1", 2), "turn 2", false).await.unwrap();
        assert!(s2.made);
        assert_eq!(g_ro(&top, &["show", &format!("{}:base.txt", snap_ref("t1", 2))]).await.out, "v2\n");
        assert_eq!(g_ro(&top, &["show", &format!("{}:exports/part_00.stl", snap_ref("t1", 2))]).await.out, "solid 0 updated\n");

        // Now commit a .gitignore rule ignoring exports/*.stl -> must re-seed turn index and drop newly-ignored files.
        std::fs::write(d.join(".gitignore"), "exports/*.stl\n").unwrap();
        ok(g(&top, None, &["add", ".gitignore"]).await, "add gi").unwrap();
        ok(g(&top, None, &["commit", "-qm", "ignore stl"]).await, "commit gi").unwrap();
        std::fs::write(d.join("note.txt"), "after ignore\n").unwrap();
        let s3 = snapshot(&top, "t1", &snap_ref("t1", 3), "turn 3", false).await.unwrap();
        assert!(s3.made);
        let f3 = files_of(&top, &snap_ref("t1", 3)).await.unwrap();
        assert!(!f3.contains("exports/part_00.stl"), "committed .gitignore must drop newly ignored files from turn index: {f3:?}");
        assert!(f3.contains("note.txt") && f3.contains(".gitignore"));
    }

    #[tokio::test] async fn a_temp_file_of_a_write_under_way_is_in_no_snapshot() {
        use super::super::syncsafe::tests::{a_write_under_way, git as run_git, holds_no_temps, EVERYWHERE};
        // few changed files (each one named to git) and many (git looks for itself); beside the branch, and on it (a repository the hub made)
        for many in [false, true] { for owned in [false, true] {
            let what = format!("many {many}, owned {owned}"); let d = a_write_under_way("snap-temps"); let top = d.to_string_lossy().into_owned();
            if owned { run_git(&d, &["config", OWNED_KEY, "true"]); }
            if many { for i in 0..60 { std::fs::write(d.join(format!("sub/f{i}")), "x").unwrap() } }
            for turn in 1..3 {
                std::fs::write(d.join("a.txt"), format!("turn {turn}")).unwrap(); let r = snap_ref("t1", turn);
                snapshot(&top, "t1", &r, "turn", false).await.unwrap(); holds_no_temps(&run_git(&d, &["ls-tree", "-r", "--name-only", &r]), EVERYWHERE, &format!("{what}, turn {turn}"));
            }
            let t = tree_now(&top, "review").await.unwrap(); holds_no_temps(&run_git(&d, &["ls-tree", "-r", "--name-only", &t]), EVERYWHERE, &format!("{what}, the tree now"));
        } }
    }

    #[tokio::test] async fn record_on_ref_handles_many_paths_and_ignored_files_via_stdin() {
        let d = crate::plat::tmp::dir("snap-record-stdin");
        let top = d.to_string_lossy().into_owned();
        ok(g(&top, None, &["init", "-q", "-b", "main"]).await, "init").unwrap();
        std::fs::write(d.join(".gitignore"), "_build/\n").unwrap();
        std::fs::write(d.join("base.kicad_pcb"), "(pcb v1)\n").unwrap();
        ok(g(&top, None, &["add", "-A"]).await, "add").unwrap();
        ok(g(&top, None, &["commit", "-qm", "init"]).await, "commit").unwrap();

        // Create 600 design paths whose combined length exceeds Windows' 32 KB CreateProcessW argv limit,
        // plus an ignored path under _build/ to verify gitignore-matched untracked files never abort the commit.
        let mut files = Vec::with_capacity(602);
        let dir = d.join("hardware/long_board_name_subdir/mfg/gerbers");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..600 {
            let rel = format!("hardware/long_board_name_subdir/mfg/gerbers/layer_export_file_{i:04}.gbr");
            std::fs::write(d.join(&rel), format!("G04 {i}*\nM02*\n")).unwrap();
            files.push(rel);
        }
        std::fs::create_dir_all(d.join("_build")).unwrap();
        std::fs::write(d.join("_build/scratch.gbr"), "G04 ignored*\n").unwrap();
        files.push("_build/scratch.gbr".to_string());
        let total_chars: usize = files.iter().map(|p| p.len() + 1).sum();
        assert!(total_chars > 35_000, "test must exceed Windows 32 KB argv limit, got {total_chars}");

        let long_body = "x".repeat(40_000);
        let rec = record_on_ref(&top, "refs/backplane/design/main", &files, |_, _| {
            let b = long_body.clone();
            async move { format!("design: bulk export {b}") }
        }).await.unwrap().expect("commit recorded");
        assert_eq!(rec.1.len(), 600, "all 600 unignored design files recorded, ignored file skipped");
        assert!(!rec.1.iter().any(|p| p.starts_with("_build/")));
        // Only the private design ref tracks this now-ignored path.
        std::fs::write(d.join(".gitignore"), "*.gbr\n").unwrap();
        std::fs::write(d.join(&files[0]), "G04 changed*\n").unwrap();
        let next = record_on_ref(&top, "refs/backplane/design/main", &files[..1], |_, _| async {
            "design: update".to_string()
        }).await.unwrap().expect("tracked update");
        assert_eq!(next.1, files[..1]);
    }

    #[tokio::test] async fn run_full_add_excludes_big_files_via_stdin() {
        let d = crate::plat::tmp::dir("snap-full-add-stdin");
        let top = d.to_string_lossy().into_owned();
        ok(g(&top, None, &["init", "-q", "-b", "main"]).await, "init").unwrap();
        std::fs::write(d.join("keep.txt"), "ok\n").unwrap();
        std::fs::write(d.join("huge.bin"), "pretend huge\n").unwrap();
        let gd = git_dir_fast(&top).await.unwrap();
        let idx = format!("{gd}/test-full-add.index");
        run_full_add(&top, &idx, &["huge.bin".to_string()]).await.unwrap();
        let tree = tree_ok(g(&top, Some(&idx), &["write-tree"]).await).unwrap();
        let listed = g_ro(&top, &["ls-tree", "-r", "--name-only", &tree]).await.out;
        assert!(listed.contains("keep.txt") && !listed.contains("huge.bin"), "{listed}");
        let _ = std::fs::remove_file(&idx);
    }
}
