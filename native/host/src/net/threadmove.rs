//! Plug-and-play multi-machine thread mobility: move or continue any project thread (or quick chat)
//! between paired machines while preserving conversation context, file/board references, provider/model
//! settings, and git branch / clean patch working state.
//!
//! Client RPC (this hub):
//! - `thread.move_machine { thread, to, note?, keep_open?, continue_turn?, queue_if_away?, move_id? }`
//!
//! Far RPC (over signed `/far/rpc`, routed via `homemove::serve` as `home.thread_adopt` / `home.thread_pull`):
//! - `home.thread_adopt`: idempotent adoption of a thread on the destination machine (deduplicated by `move_id`),
//!   resolving the matching project by git remote/key (or title for non-git projects), safely applying or saving
//!   any carried working-tree patch, creating the destination thread with its handoff card and queued context.
//! - `home.thread_pull`: asks the owning machine to move a thread to the calling machine (`@here` from a mirror).
use crate::{
    api::{Caller, Fut, RpcHandler},
    commands::{entries_of, handoff, plan::Line},
    hub::{now_ms, Hub},
    net::{far, farsend},
    state::State,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
};

/// Per-`move_id` async lock so concurrent retries of the same `move_id` serialize cleanly
/// and never create duplicate destination threads.
fn adopt_lock(move_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static IN_FLIGHT: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut map = IN_FLIGHT.get_or_init(Default::default).lock().unwrap();
    if map.len() > 512 {
        map.retain(|_, v| Arc::strong_count(v) > 1);
    }
    map.entry(move_id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Maximum uncommitted diff size carried inline over `/far/rpc` (whose body cap is 256 KiB).
pub const MAX_PATCH_BYTES: usize = 120 * 1024;
/// Maximum chronological transcript characters included in the agent handoff prompt.
pub const MAX_TRANSCRIPT_CHARS: usize = 16 * 1024;

static MOVE_SEQ: AtomicU64 = AtomicU64::new(1);

fn now_s() -> u64 {
    now_ms() / 1000
}

fn gs<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn fresh_move_id() -> String {
    format!(
        "mv-{}-{}",
        now_ms(),
        MOVE_SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// Snapshot of a thread's git working state captured on the source machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSnapshot {
    pub is_git: bool,
    pub branch: String,
    pub base_sha: String,
    pub dirty: bool,
    pub patch: String,
    pub truncated: bool,
    pub untracked: Vec<String>,
    /// The files `patch` changes, from the top of the repository. Empty from an older hub, whose patch may also hold damaged letters.
    #[serde(default)]
    pub files: Vec<String>,
}

/// Send only commit IDs and parent links. Origin's tracking refs are the
/// sender's last local evidence of what can already be fetched.
const LOCAL_GIT: &[(&str, &str)] = &[("GIT_NO_LAZY_FETCH", "1"), ("GIT_ALLOW_PROTOCOL", "")];
async fn local_history(root: &Path, snap: &GitSnapshot) -> String {
    if snap.base_sha.is_empty() { return String::new() }
    let Some(dir) = root.to_str() else { return String::new() };
    let r = crate::files::git::read_within(std::time::Duration::from_secs(2), "git",
        &["rev-list", "--parents", "--max-count=129", &snap.base_sha, "--not", "--remotes=origin", "--"], dir, LOCAL_GIT).await;
    r.raw().to_string()
}

/// Stop a walk at any commit the receiver has, even in a shallow clone
/// whose older ancestors are absent. Count shared parents of merges once.
fn missing_count(history: &str, objects: &str) -> Option<usize> {
    let mut answers = objects.lines();
    let mut missing = HashMap::new();
    for row in history.lines() {
        let mut ids = row.split_whitespace();
        let id = ids.next()?;
        let answer = answers.next()?;
        if answer.strip_suffix(" missing") == Some(id) {
            missing.insert(id, ids);
        } else if answer != "commit" { return None }
    }
    let mut todo = vec![history.split_whitespace().next()?];
    let mut count = 0;
    while let Some(id) = todo.pop() {
        if let Some(parents) = missing.remove(id) {
            count += 1;
            todo.extend(parents);
        }
    }
    Some(count)
}

/// No candidate list from an older sender, or no positive answer from Git:
/// do not guess. A receiver that predates this check sends no warning back.
async fn commit_warning(root: &Path, snap: &GitSnapshot, history: &str) -> String {
    if history.is_empty() || history.len() > 24 * 1024 || snap.base_sha.is_empty() { return String::new() }
    let mut input = String::new();
    for row in history.lines() {
        let id = row.split_whitespace().next().unwrap_or("");
        if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) { return String::new() }
        input.push_str(id);
        input.push('\n');
    }
    if input.lines().next() != Some(snap.base_sha.as_str()) { return String::new() }
    let Some(dir) = root.to_str() else { return String::new() };
    let result = crate::files::git::proc_in("git", &["cat-file", "--batch-check=%(objecttype)"], dir, LOCAL_GIT, input.as_bytes()).await;
    let Some(n) = missing_count(history, result.raw()).filter(|n| *n > 0) else { return String::new() };
    let count = if history.lines().count() == 129 { format!("At least {n}") } else { n.to_string() };
    let location = if matches!(snap.branch.as_str(), "HEAD" | "") {
        format!("at detached HEAD {}", &snap.base_sha[..10])
    } else { format!("on branch {}", snap.branch) };
    let (noun, verb) = if n == 1 { ("commit", "is") } else { ("commits", "are") };
    format!("{count} {noun} {location} did not move and {verb} safe on the first computer. Push the branch or move back.")
}

/// Result of restoring a carried `GitSnapshot` on the destination machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchOutcome {
    Clean,
    Applied { branch: String },
    Saved { path: String, reason: String },
    Skipped { reason: String },
}

impl PatchOutcome {
    pub fn status_word(&self) -> &'static str {
        match self {
            PatchOutcome::Clean => "clean",
            PatchOutcome::Applied { .. } => "applied",
            PatchOutcome::Saved { .. } => "saved_patch",
            PatchOutcome::Skipped { .. } => "skipped",
        }
    }

    pub fn patch_path(&self) -> &str {
        match self {
            PatchOutcome::Saved { path, .. } => path.as_str(),
            _ => "",
        }
    }

    pub fn note(&self) -> String {
        match self {
            PatchOutcome::Clean => String::new(),
            PatchOutcome::Applied { branch } => {
                if branch.is_empty() {
                    "Uncommitted patch applied cleanly.".into()
                } else {
                    format!("Uncommitted patch from branch `{branch}` applied cleanly.")
                }
            }
            PatchOutcome::Saved { path, reason } => {
                format!("Patch saved to `{path}` ({reason}).")
            }
            PatchOutcome::Skipped { reason } => format!("Patch skipped ({reason})."),
        }
    }
}

async fn git_out(root: &Path, args: &[&str]) -> Option<std::process::Output> {
    crate::proc::tokio_cmd(crate::proc::Kind::Local, "git")
        .args(args)
        .current_dir(root)
        .output()
        .await
        .ok()
}

/// `git diff HEAD` as another computer's `git apply` reads it, whatever the person's own settings are: the whole repository, with names in ASCII.
const DIFF: &[&str] = &["-c", "core.quotepath=true", "-c", "diff.relative=false", "diff", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/"];
async fn diff_out(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let o = git_out(root, &[DIFF, args].concat()).await?;
    o.status.success().then_some(o.stdout)
}

/// The top of the repository `root` is in: `git apply` in a folder below it leaves out what is outside that folder, and says nothing.
async fn top_of(root: &Path) -> PathBuf {
    let top = crate::files::snapshot::top_of(&root.to_string_lossy()).await.ok().flatten();
    top.map_or_else(|| root.to_path_buf(), PathBuf::from)
}

/// A patch travels as text, and letters that are no UTF-8 (a Latin-1 file) would be replaced on the way. The files with such letters go as git's
/// binary patches, which hold their exact bytes and which every hub's git reads. None when that cannot be done.
async fn as_text(root: &Path, plain: Vec<u8>) -> Option<String> {
    let bytes = match String::from_utf8(plain) { Ok(t) => return Some(t), Err(e) => e.into_bytes() };
    let names = diff_out(root, &["--name-only", "-z", "HEAD"]).await?;
    let names: Vec<&[u8]> = names.split(|b| *b == 0).filter(|n| !n.is_empty()).collect();
    // one piece for each file, in the same order
    let mut starts: Vec<usize> = if bytes.starts_with(b"diff --git ") { vec![0] } else { vec![] };
    starts.extend(bytes.windows(12).enumerate().filter(|(_, w)| w == b"\ndiff --git ").map(|(i, _)| i + 1));
    if starts.len() != names.len() { return None }
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // for this one git: every file is binary (a file's own `diff` attribute in the repository goes before this)
    let attrs = Gone(crate::plat::tmp::base().join(format!("bp-move-{}-{}.attributes", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))));
    std::fs::write(&attrs.0, "* -diff\n").ok()?;
    let set = format!("core.attributesFile={}", attrs.0.to_string_lossy());
    let mut text = Some(String::new());
    for (i, name) in names.iter().enumerate() {
        let piece = &bytes[starts[i]..starts.get(i + 1).copied().unwrap_or(bytes.len())];
        let piece = match std::str::from_utf8(piece) {
            Ok(p) => Some(p.to_string()),
            Err(_) => match std::str::from_utf8(name) {
                Ok(n) => diff_out_with(root, &set, &format!(":(top,literal){n}")).await.and_then(|b| String::from_utf8(b).ok()),
                Err(_) => None,
            },
        };
        match (&mut text, piece) { (Some(t), Some(p)) => t.push_str(&p), _ => { text = None; break } }
    }
    text
}
/// A file that is removed with this, also when the move is cut off half way.
struct Gone(PathBuf);
impl Drop for Gone { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
async fn diff_out_with(root: &Path, set: &str, spec: &str) -> Option<Vec<u8>> {
    let o = git_out(root, &[&["-c", set][..], DIFF, &["--binary", "HEAD", "--", spec]].concat()).await?;
    o.status.success().then_some(o.stdout)
}

/// The names `git apply` would change with `patch` in `top`; None when it does not read it.
async fn patch_names(top: &Path, patch: &str) -> Option<Vec<String>> {
    let o = git_fed(top, &["apply", "--numstat", "-z"], patch).await?;
    if !o.status.success() { return None }
    // "<added>\t<removed>\t<name>"
    Some(o.stdout.split(|b| *b == 0).filter_map(|l| l.splitn(3, |b| *b == b'\t').nth(2)).map(|n| String::from_utf8_lossy(n).into_owned()).collect())
}
async fn git_fed(at: &Path, args: &[&str], text: &str) -> Option<std::process::Output> {
    use tokio::io::AsyncWriteExt;
    let mut child = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git").args(args).current_dir(at)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().ok()?;
    let mut stdin = child.stdin.take()?; let text = text.to_string();
    // written beside, as it is read: git may answer before it has all
    let feed = tokio::spawn(async move { let _ = stdin.write_all(text.as_bytes()).await; });
    let o = child.wait_with_output().await.ok(); let _ = feed.await; o
}
/// The names in `sent` that are not changed in `top`, which had no change before the patch.
async fn not_there(top: &Path, sent: &[String]) -> Vec<String> {
    let Some(o) = git_out(top, &["status", "--porcelain", "-z", "--no-renames", "-uall"]).await.filter(|o| o.status.success()) else { return sent.to_vec() };
    let now: std::collections::HashSet<String> = o.stdout.split(|b| *b == 0).filter_map(|l| l.get(3..)).map(|n| String::from_utf8_lossy(n).into_owned()).collect();
    let mut out = vec![];
    for n in sent.iter().filter(|n| !now.contains(*n)) {
        // one this computer's own ignore rules hide is new here all the same
        let new = std::fs::symlink_metadata(top.join(n)).is_ok() && git_out(top, &["cat-file", "-e", &format!("HEAD:{n}")]).await.is_some_and(|o| !o.status.success());
        if !new { out.push(n.clone()) }
    }
    out
}

// numstat names are relative to the repository top, even from a subproject.
// Leave missing files and unrecognized paths to the ordinary text diff.
async fn small_binary_patch(root: &Path) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let stat = git_out(root, &["diff", "--numstat", "--no-renames", "-z", "HEAD"]).await?;
    if !stat.status.success() { return None }
    let files: Vec<&[u8]> = stat.stdout.split(|&b| b == 0).filter_map(|row| row.strip_prefix(b"-\t-\t")).collect();
    if files.is_empty() { return None }
    let top = git_out(root, &["rev-parse", "--show-toplevel"]).await?;
    if !top.status.success() { return None }
    let top = Path::new(std::str::from_utf8(&top.stdout).ok()?.trim_end_matches(['\r', '\n']));
    let mut left = MAX_PATCH_BYTES as u64;
    for file in files {
        let meta = tokio::fs::symlink_metadata(top.join(std::str::from_utf8(file).ok()?)).await.ok()?;
        if !meta.is_file() { return None }
        left = left.checked_sub(meta.len())?;
    }
    // Encoding or concurrent edits can still push the result over the limit.
    let mut child = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git")
        .args(DIFF).args(["--binary", "HEAD"]).current_dir(root)
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .kill_on_drop(true).spawn().ok()?;
    let mut bytes = Vec::new();
    child.stdout.take()?.take(MAX_PATCH_BYTES as u64 + 1).read_to_end(&mut bytes).await.ok()?;
    if bytes.len() > MAX_PATCH_BYTES || !child.wait().await.ok()?.success() { return None }
    Some(bytes)
}

/// The changed files git cannot read, as " (a, b)", "" when it is something else; None when the changes can be read after all (a file was just being replaced).
async fn unreadable(root: &Path) -> Option<String> {
    if diff_out(root, &["HEAD"]).await.is_some_and(|d| d.is_empty()) { return None }
    let top = top_of(root).await; let names = diff_out(root, &["--name-only", "-z", "HEAD"]).await.unwrap_or_default();
    let shut: Vec<String> = names.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| String::from_utf8_lossy(n).into_owned())
        .filter(|n| std::fs::symlink_metadata(top.join(n)).is_ok_and(|m| !m.is_symlink() && !m.is_dir() && (!m.is_file() || std::fs::File::open(top.join(n)).is_err()))).collect();
    Some(if shut.is_empty() { String::new() } else { format!(" ({})", few(&shut.iter().map(String::as_str).collect::<Vec<_>>())) })
}

/// Capture git branch, base commit, uncommitted diff (capped to `MAX_PATCH_BYTES`), and untracked files.
pub async fn capture_git(root: &Path) -> GitSnapshot {
    if root.as_os_str().is_empty() || !root.is_dir() {
        return GitSnapshot::default();
    }
    let Some(rev) = git_out(root, &["rev-parse", "--is-inside-work-tree"]).await else {
        return GitSnapshot::default();
    };
    if !rev.status.success() || String::from_utf8_lossy(&rev.stdout).trim() != "true" {
        return GitSnapshot::default();
    }
    let branch = git_out(root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let base_sha = git_out(root, &["rev-parse", "HEAD"])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let status_out = git_out(root, &["status", "--porcelain", "-z"])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut untracked = Vec::new();
    for line in status_out.split('\0') {
        if let Some(p) = line.strip_prefix("?? ") {
            if !p.is_empty() && untracked.len() < 32 {
                untracked.push(p.to_string());
            }
        }
    }

    let diff_bytes = match small_binary_patch(root).await {
        Some(bytes) => Some(bytes),
        None => diff_out(root, &["HEAD"]).await,
    };
    // git ends the whole diff at one changed file it cannot read (a container's): with nothing in it, the other hub would take the thread's work for none
    let unread = if diff_bytes.is_none() && !base_sha.is_empty() { unreadable(root).await } else { None };
    let diff_bytes = diff_bytes.unwrap_or_default();
    let dirty = !diff_bytes.is_empty() || !status_out.is_empty();
    let (patch, truncated) = if let Some(why) = unread {
        (format!("The changes were not carried over: git could not read them all{why}. They are unchanged on the first computer.\n"), true)
    } else if diff_bytes.len() > MAX_PATCH_BYTES {
        let s = String::from_utf8_lossy(&diff_bytes[..MAX_PATCH_BYTES]).into_owned();
        (s, true)
    } else {
        match as_text(root, diff_bytes).await {
            Some(t) if t.len() <= MAX_PATCH_BYTES => (t, false),
            // never damaged letters: `truncated` keeps every hub from applying this, and the person reads the sentence in the file it saves
            _ => ("The changes were not carried over: they hold letters that are no UTF-8 and do not fit into this message as exact bytes. They are unchanged on the first computer.\n".to_string(), true),
        }
    };
    let files = if truncated { vec![] } else {
        diff_out(root, &["--name-only", "-z", "HEAD"]).await.unwrap_or_default().split(|b| *b == 0).filter(|n| !n.is_empty())
            .map(|n| String::from_utf8_lossy(n).into_owned()).collect()
    };

    GitSnapshot {
        is_git: true,
        branch,
        base_sha,
        dirty,
        patch,
        truncated,
        untracked,
        files,
    }
}

/// Apply a carried patch cleanly to `root` if it is a clean git worktree and `git apply --check` passes;
/// otherwise save the patch safely under `<home>/handoffs/<new_tid>.patch` without touching `root`.
pub async fn apply_or_save_patch(
    root: &Path,
    home: &Path,
    new_tid: &str,
    snap: &GitSnapshot,
) -> PatchOutcome {
    let save_patch = |reason: &str| -> PatchOutcome {
        let dir = home.join("handoffs");
        if std::fs::create_dir_all(&dir).is_err() {
            return PatchOutcome::Skipped {
                reason: format!("{reason}; could not create handoffs directory"),
            };
        }
        let safe_id: String = new_tid
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let file = dir.join(format!("{safe_id}.patch"));
        match std::fs::write(&file, snap.patch.as_bytes()) {
            Ok(()) => PatchOutcome::Saved {
                path: file.to_string_lossy().into_owned(),
                reason: reason.to_string(),
            },
            Err(e) => PatchOutcome::Skipped {
                reason: format!("{reason}; write failed: {e}"),
            },
        }
    };

    if snap.truncated {
        return save_patch("diff exceeded inline limit");
    }
    if !snap.dirty { return PatchOutcome::Clean }
    // A staged file before the first commit has no HEAD to diff against.
    if snap.patch.is_empty() {
        return PatchOutcome::Skipped { reason: "Local changes stayed on the first computer.".into() };
    }
    if root.as_os_str().is_empty() || !root.is_dir() {
        return save_patch("destination folder unavailable");
    }

    let is_git = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(root)
        .output()
        .await
        .ok()
        .map_or(false, |o| {
            o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true"
        });
    if !is_git {
        return save_patch("destination is not a git repository");
    }

    // Never apply over local uncommitted edits on the destination machine.
    let dest_dirty = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git")
        .args(["status", "--porcelain"])
        .current_dir(root)
        .output()
        .await
        .ok()
        .map_or(true, |o| {
            !o.status.success() || !String::from_utf8_lossy(&o.stdout).trim().is_empty()
        });
    if dest_dirty {
        return save_patch("destination working tree has local changes");
    }

    let top = top_of(root).await;
    // What git would change must be what was sent: it leaves a file out without a word for more than one reason.
    let Some(names) = patch_names(&top, &snap.patch).await else {
        return save_patch("patch does not apply cleanly to destination HEAD");
    };
    if snap.files.is_empty() {
        let sent = snap.patch.lines().filter(|l| l.starts_with("diff --git ")).count();
        if names.len() != sent { return save_patch(&format!("git would apply only {} of its {sent} files", names.len())) }
        if snap.patch.contains('\u{fffd}') { return save_patch("the other computer's Backplane is older and may have damaged letters in it; update it and move the thread again") }
    } else {
        let out: Vec<&str> = snap.files.iter().filter(|f| !names.contains(f)).map(String::as_str).collect();
        if !out.is_empty() || names.len() != snap.files.len() { return save_patch(&format!("git would apply only {} of its {} files, not {}", names.len(), snap.files.len(), few(&out))) }
    }

    // Dry-run check with `git apply --check`.
    match git_fed(&top, &["apply", "--check"], &snap.patch).await {
        Some(o) if o.status.success() => {}
        _ => return save_patch("patch does not apply cleanly to destination HEAD"),
    }

    let _stays = crate::files::hunks::Stays::new(root, &top);
    match git_fed(&top, &["apply"], &snap.patch).await {
        Some(o) if o.status.success() => {}
        _ => return save_patch("git apply failed"),
    }
    let out = not_there(&top, if snap.files.is_empty() { &names } else { &snap.files }).await;
    if !out.is_empty() {
        let out: Vec<&str> = out.iter().map(String::as_str).collect();
        return save_patch(&format!("only {} of its {} files changed here, not {}", names.len() - out.len().min(names.len()), names.len(), few(&out)));
    }
    PatchOutcome::Applied { branch: snap.branch.clone() }
}
/// The snapshot as a hub without `peerver`'s "movetop" may have it: that one applies in the project's folder, where git leaves out every file
/// outside it, and says "applied". Such a patch does not go there; the person reads why in the file that hub saves.
async fn for_older(root: &Path, mut snap: GitSnapshot) -> GitSnapshot {
    let Some(o) = git_out(root, &["rev-parse", "--show-prefix"]).await.filter(|o| o.status.success()) else { return snap };
    let here = String::from_utf8_lossy(&o.stdout).trim_end_matches(['\r', '\n']).to_string();
    let out: Vec<&str> = snap.files.iter().filter(|f| !f.starts_with(&here)).map(String::as_str).collect();
    if out.is_empty() { return snap }
    snap.patch = format!("The changes were not carried over: the Backplane on this computer is older and would leave out what is outside the project's folder ({}). They are unchanged on the first computer. Update Backplane here and move the thread again.\n", few(&out));
    snap.truncated = true; snap.files = vec![];
    snap
}
/// The new files git does not track yet: a move names them, it does not carry them. In the card's words, which every hub and every client shows.
fn left_there(snap: &GitSnapshot, machine: &str) -> String {
    if snap.untracked.is_empty() { return String::new() }
    let names: Vec<&str> = snap.untracked.iter().map(String::as_str).collect();
    format!("New files that git does not track yet were not carried over, they are still on {}: {}.", if machine.is_empty() { "the first computer" } else { machine }, few(&names))
}
/// Either hub may be older. Append the warning on the sending side and
/// fill it in on receipt only if this exact warning is missing.
fn move_summary(summary: String, snap: &GitSnapshot, machine: &str) -> String {
    let mut left = left_there(snap, machine);
    if left.is_empty() && snap.dirty && snap.patch.is_empty() {
        left = "Local changes stayed on the first computer.".into();
    }
    if left.is_empty() || summary.ends_with(&left) { summary }
    else if summary.is_empty() { left }
    else { format!("{summary}\n\n{left}") }
}
/// "a, b and 3 more"
fn few(names: &[&str]) -> String {
    let n = names.len().min(5);
    format!("{}{}", names[..n].join(", "), if names.len() > n { format!(" and {} more", names.len() - n) } else { String::new() })
}

/// Whether `root` holds the patch: a hub that ended after it was applied, asked again.
async fn already_applied(root: &Path, snap: &GitSnapshot) -> bool {
    if snap.truncated || snap.patch.is_empty() || !root.is_dir() { return false }
    git_fed(&top_of(root).await, &["apply", "--check", "-R"], &snap.patch).await.is_some_and(|o| o.status.success())
}

// The sending hub normally supplies the already normalized host/owner/repo.
// Treating that as a URL again loses the origin and enables a title-only match.
fn move_origin(origin: &str) -> String {
    let origin = origin.trim();
    if origin.contains(':') { crate::mirror::normalize_origin(origin) } else { origin.to_string() }
}

// Lower ranks win. Keep the established order among equally good candidates.
fn move_rank(origin: &str, rel: &str, title: &str, candidate: &str, folder: &str, name: &str) -> Option<u8> {
    if !origin.is_empty() && candidate == origin {
        if folder.trim_matches('/') == rel.trim_matches('/') { return Some(0) }
        if rel.trim().is_empty() { return Some(1) }
    }
    if title.trim().is_empty() || !name.eq_ignore_ascii_case(title.trim()) { return None }
    let same_repo = !origin.is_empty() && origin.rsplit('/').next() == candidate.rsplit('/').next();
    Some(if same_repo { 2 } else { 3 })
}

/// Resolve a matching local project on the destination machine by:
/// 1. Quick chat (`is_chat`) -> `chats`
/// 2. Exact project `key` match (`local_keys`)
/// 3. Normalized git `origin` + `rel` match
/// 4. Same origin when the source is the repository root
/// 5. Case-insensitive title match, preferring the same repository name
/// Pure and deterministic.
#[allow(clippy::too_many_arguments)]
pub fn resolve_target_project(
    st: &State,
    here: &str,
    origin: &str,
    rel: &str,
    key: &str,
    title: &str,
    is_chat: bool,
    origin_of: &dyn Fn(&str) -> String,
    rel_of: &dyn Fn(&str) -> String,
) -> Option<(String, String)> {
    if is_chat {
        return Some((crate::sidebar::CHATS.to_string(), "Chats".to_string()));
    }
    let keys = crate::present::merged::local_keys(st, here, origin_of, rel_of);
    let mut live: Vec<(&String, &crate::state::Project)> = st
        .projects
        .iter()
        .filter(|(id, p)| {
            !p.removed
                && id.as_str() != crate::sidebar::SCRATCH
                && !crate::sidebar::is_chats(id)
        })
        .collect();
    live.sort_by(|a, b| a.1.created.cmp(&b.1.created).then(a.0.cmp(b.0)));

    let key = key.trim();
    if !key.is_empty() {
        if let Some((id, p)) = live.iter().find(|(id, _)| keys.get(id.as_str()).map(String::as_str) == Some(key)) {
            return Some(((*id).clone(), p.title.clone()));
        }
    }

    let norm_origin = move_origin(origin);
    live.into_iter().filter_map(|(id, p)| {
        let rank = move_rank(&norm_origin, rel, title, &origin_of(&p.root), &rel_of(&p.root), &p.title)?;
        Some((rank, id, p))
    }).min_by_key(|x| x.0).map(|(_, id, p)| (id.clone(), p.title.clone()))
}

/// Build a chronological conversation transcript (oldest first) bounded to `max_chars`.
/// Preserves the most recent turns so the receiving agent has full context to continue seamlessly.
pub fn build_transcript(entries: &[Line], max_chars: usize) -> String {
    let msgs: Vec<&Line> = entries
        .iter()
        .rev()
        .filter(|l| {
            l.msg
                && !l.text.trim().is_empty()
                && !l.text.starts_with(handoff::HEAD)
                && matches!(l.role.as_str(), "user" | "assistant")
        })
        .collect();
    if msgs.is_empty() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::with_capacity(msgs.len());
    for l in msgs {
        let speaker = if l.role == "user" { "User" } else { "Assistant" };
        parts.push(format!("{speaker}: {}", l.text.trim()));
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut used = 0usize;
    for p in parts.iter().rev() {
        let add = p.chars().count() + if kept.is_empty() { 0 } else { 2 };
        if !kept.is_empty() && used + add > max_chars {
            break;
        }
        kept.push(p.as_str());
        used += add;
    }
    kept.reverse();
    let mut out = kept.join("\n\n");
    if out.len() > max_chars {
        out = out.chars().take(max_chars).collect();
    }
    out
}

/// Setting key used on the destination hub for idempotent `move_id` deduplication.
pub fn adopted_setting_key(move_id: &str) -> String {
    format!("thread.move.adopted.{move_id}")
}

/// `thread.moving.<thread>` on the machine it leaves: a move asked for whose answer has not come. `{move_id, link, name, at, first, mark, stopped}`: the number the copy is made
/// under, once, however often it is asked for, and how the thread stood (`mark_of`) at the first press and at the newest. Blank once it is answered or cancelled.
pub fn moving_key(tid: &str) -> String { format!("thread.moving.{tid}") }
async fn moving(hub: &Arc<Hub>, tid: &str) -> Option<Value> { serde_json::from_str(&hub.setting(&moving_key(tid)).await?).ok().filter(|v: &Value| !gs(v, "move_id").is_empty()) }
fn set_ev(key: String, value: &str) -> Value { json!({"$": "SettingSet", "key": key, "value": value, "at": now_s()}) }
/// The first thing the new thread's own commit says on the machine that takes it: which move it is of. A hub that ends before the rest is there goes on with this thread.
/// Under a key of its own: a version that knows only `adopted_setting_key` takes whatever stands there for a move that is finished.
fn begun_key(move_id: &str) -> String { format!("thread.move.begun.{move_id}") }
pub fn made_ev(move_id: &str, thread: &str, project: &str) -> Value { set_ev(begun_key(move_id), &json!({"thread": thread, "project": project}).to_string()) }
/// How a thread stands: its newest turn and messages, what waits in it, and the files of a worktree of its own (a folder it shares with others says nothing about it).
/// Two equal ones: nothing was added in between. An error, which cannot be told: `turn` while one runs, `files` when git did not say in time.
async fn mark_of(hub: &Arc<Hub>, tid: &str) -> Result<String, &'static str> {
    let (said, worktree) = { let m = hub.model().await; let t = m.threads.get(tid).filter(|t| t.turn != "running").ok_or("turn")?;
        (format!("{}.{}.{}.{}", t.turn_seq, t.pending, t.recent_user_seqs.last().unwrap_or(&0), t.recent_assistant_seqs.last().unwrap_or(&0)), t.worktree.clone()) };
    let waits = crate::statehost::policy_of(hub).and_then(|p| p.with_state(|st| st.queue.get(tid).map(|q| q.iter().map(|(m, x)| { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); x.hash(&mut h); format!("{m}:{}.{:x}", x.len(), h.finish()) }).collect::<Vec<_>>().join(",")))).flatten().unwrap_or_default();
    let files = if worktree.is_empty() { String::new() } else { tokio::time::timeout(FILES_WAIT, files_mark(Path::new(&worktree))).await.ok().flatten().ok_or("files")? };
    Ok(format!("{said}|{waits}|{files}"))
}
/// 50,000 tracked and 20,000 new files take about 70 ms; a disk that is asleep or away is not waited for.
const FILES_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
async fn files_mark(root: &Path) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if let Some(o) = git_out(root, &["rev-parse", "HEAD"]).await { o.stdout.hash(&mut h) }
    let Some(o) = git_out(root, &["status", "--porcelain", "-z", "-uall", "--no-renames"]).await else { return None };
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || { for f in String::from_utf8_lossy(&o.stdout).split('\0').filter(|f| f.len() > 3) {
        f.hash(&mut h); if let Ok(m) = std::fs::symlink_metadata(root.join(&f[3..])) { m.len().hash(&mut h); m.modified().ok().hash(&mut h) }
    } format!("{:x}", h.finish()) }).await.ok()
}
/// "Cancel the move": it is asked for no longer, and the thread can go to another machine. The other one may have it already: then a copy stays there, and this thread goes on here.
async fn cancel_move(hub: &Arc<Hub>, tid: &str) -> Result<Value, Value> {
    let fin = adopt_lock(&format!("end:{tid}")); let _g = fin.lock().await;
    let Some(m) = moving(hub, tid).await else { return Err(json!({"ok": false, "code": "move.none", "error": "This thread is not being moved."})) };
    let name = gs(&m, "name"); let note = format!("The move to {name} is cancelled: this thread goes on here. If {name} had it already, a copy is there too.");
    let at = now_s();
    hub.commit_many(&[set_ev(moving_key(tid), ""), json!({"$": "ActivityLogged", "thread": tid, "act": format!("mv{at}-{}-no", MOVE_SEQ.fetch_add(1, Ordering::Relaxed)), "tone": "info", "kind": "handoff", "summary": note, "at": at})])
        .await.map_err(|_| json!({"ok": false, "code": "move.store_failed", "error": "The cancel could not be saved. Check disk space and try again."}))?;
    if let Some(out) = farsend::global() { out.forget(gs(&m, "move_id")) }
    hub.bump_views();
    Ok(json!({"state": "cancelled", "source": tid, "machine": name, "note": note}))
}
/// The link to a machine is removed: no move to it is open any more. What the outbox held for it is said there (farsend.rs `unlinked`); a move that was sent and not answered is said here.
pub async fn unlinked(hub: &Arc<Hub>, out: &farsend::Outbox, link: &str, name: &str) {
    let at = now_s(); let mut ev = vec![];
    for (k, v) in hub.settings_with_prefix(&moving_key("")).await {
        let Ok(m) = serde_json::from_str::<Value>(&v) else { continue }; if gs(&m, "link") != link { continue }
        let tid = k.strip_prefix(&moving_key("")).unwrap_or(""); ev.push(set_ev(k.clone(), ""));
        if !out.items().iter().any(|h| h.msg == gs(&m, "move_id")) { ev.push(json!({"$": "ActivityLogged", "thread": tid, "act": format!("mv{at}-{}-ul", MOVE_SEQ.fetch_add(1, Ordering::Relaxed)), "tone": "warn", "kind": "handoff",
            "summary": format!("The move to {name} was cancelled: it is no longer linked. This thread goes on here. If {name} had it already, a copy is there too."), "at": at})) }
    }
    if !ev.is_empty() { let _ = hub.commit_many(&ev).await; hub.bump_views(); }
}
/// A move the outbox holds is still asked for (one held by an older version has no mark, and goes as it did).
pub async fn wanted(hub: &Arc<Hub>, h: &farsend::Held) -> bool { h.m != "home.thread_adopt" || h.p["mark"].is_null() || moving(hub, &h.thread).await.is_some_and(|m| gs(&m, "move_id") == h.msg) }

/// Resolve a target machine identifier (link id, display name, or normalized mesh word) among
/// this hub's paired own machines (including currently-away machines so offline queuing works).
fn resolve_target_machine(hub: &Arc<Hub>, word: &str) -> Option<(String, String)> {
    let w = word.trim().trim_start_matches('~').to_lowercase();
    if w.is_empty() {
        return None;
    }
    let ww = crate::bots::mesh::word(&w);
    // Check live far_machines first
    if let Some((id, name, _)) = hub.far_machines().into_iter().find(|(id, name, _)| {
        id.to_lowercase() == w
            || name.to_lowercase() == w
            || (!ww.is_empty() && crate::bots::mesh::word(name) == ww)
    }) {
        return Some((id, name));
    }
    // Fall back to verified paired peers from the peering table (handles offline/away machines)
    crate::net::start::peering().and_then(|p| {
        p.table.with(|t| {
            t.live()
                .into_iter()
                .filter(|r| t.verified(&r.id) && !t.sync_off(&r.name))
                .find(|r| {
                    r.id.to_lowercase() == w
                        || r.name.to_lowercase() == w
                        || (!ww.is_empty() && crate::bots::mesh::word(&r.name) == ww)
                })
                .map(|r| (r.id, r.name))
        })
    })
}

/// Destination-side `/far/rpc` handler (`home.thread_adopt`): idempotently adopts a moved thread.
pub async fn serve_adopt(hub: &Arc<Hub>, from_link: &str, p: &Value) -> Value {
    let move_id = gs(p, "move_id").trim().to_string();
    if move_id.is_empty() || move_id.len() > 120 {
        return json!({"ok": false, "code": "move.invalid", "error": "missing move_id"});
    }

    // Serialize concurrent retries of the same move_id across tasks so we never create duplicate threads.
    let lock = adopt_lock(&move_id);
    let _guard = lock.lock().await;

    // Idempotency check: if this move_id was already adopted (even before a restart), return the exact same thread id.
    let mut begun: Option<(String, String)> = None; // made, and the hub ended before the rest was in it
    if let Some(prev) = hub.setting(&adopted_setting_key(&move_id)).await {
        if let Ok(v) = serde_json::from_str::<Value>(&prev) {
            if let Some(tid) = v["thread"].as_str().filter(|s| !s.is_empty()) {
                return json!({
                    "ok": true,
                    "thread": tid,
                    "project": v["project"],
                    "git_status": v["git_status"],
                    "commit_warning": v["commit_warning"],
                    "patch_path": v["patch_path"],
                    "deduped": true,
                });
            }
        }
    }
    if let Some(v) = hub.setting(&begun_key(&move_id)).await.and_then(|v| serde_json::from_str::<Value>(&v).ok()) {
        let th = gs(&v, "thread").to_string();
        if hub.model().await.threads.get(&th).is_some_and(|t| !t.deleted) { begun = Some((th, gs(&v, "project").to_string())) }
    }

    let src_thread = gs(p, "source_thread").to_string();
    let title = {
        let t = gs(p, "title").trim();
        if t.is_empty() { "Moved thread".to_string() } else { t.to_string() }
    };
    let origin = gs(p, "origin");
    let rel = gs(p, "rel");
    let key = gs(p, "key");
    let project_title = gs(p, "project_title");
    let is_chat = p["is_chat"] == true;
    let here_name = hub.mirrors().here();

    let resolved = begun.as_ref().map(|b| (b.1.clone(), String::new())).or_else(|| crate::statehost::policies()
        .and_then(|pol| {
            pol.with_state(|st| {
                resolve_target_project(
                    st,
                    &here_name,
                    origin,
                    rel,
                    key,
                    project_title,
                    is_chat,
                    &|r| crate::mirror::origin_of_root(r),
                    &|r| crate::mirror::repo_rel_of_root(r),
                )
            })
        })
        .flatten());
    let resolved = match resolved {
        Some(r) => Some(r),
        None => {
            // Fallback for test hubs where statehost::policies() is not installed: match directly against Hub::model().
            if is_chat {
                Some((crate::sidebar::CHATS.to_string(), "Chats".to_string()))
            } else {
                let mut live: Vec<(String, String, String)> = {
                    let m = hub.model().await;
                    m.projects
                        .iter()
                        .filter(|(id, pr)| {
                            !pr.removed
                                && id.as_str() != crate::sidebar::SCRATCH
                                && !crate::sidebar::is_chats(id)
                        })
                        .map(|(id, pr)| (id.clone(), pr.title.clone(), pr.root.clone()))
                        .collect()
                };
                live.sort_by(|a, b| a.0.cmp(&b.0));
                let norm_origin = move_origin(origin);
                live.into_iter().filter_map(|(id, title, root)| {
                    let rank = move_rank(&norm_origin, rel, project_title,
                        &crate::mirror::origin_of_root(&root), &crate::mirror::repo_rel_of_root(&root), &title)?;
                    Some((rank, id, title))
                }).min_by_key(|x| x.0).map(|(_, id, title)| (id, title))
            }
        }
    };

    let Some((target_project, _target_project_title)) = resolved else {
        return json!({
            "ok": false,
            "code": "move.no_project",
            "origin": origin,
            "project_title": project_title,
            "error": format!(
                "No matching project \"{}\" on this machine{}. Clone or add it first.",
                if project_title.is_empty() { key } else { project_title },
                if origin.is_empty() { String::new() } else { format!(" ({origin})") }
            )
        });
    };

    let provider = gs(p, "provider").to_string();
    let model = crate::settings::models::sanitize_model_now(&provider, gs(p, "model"));
    let runtime = {
        let r = gs(p, "runtime");
        if r.is_empty() { "full-access" } else { r }
    };
    let interaction = {
        let i = gs(p, "interaction");
        if i.is_empty() { "default" } else { i }
    };
    let git_snap: GitSnapshot = serde_json::from_value(p["git"].clone()).unwrap_or_default();

    // Create destination thread.
    let new_tid = if let Some((th, _)) = &begun { th.clone() } else {
        let mut c = crate::hub::Conn {
            local_view_socket: false,
            sent: vec![],
            client: 0,
            gen: "threadmove".into(),
            view_id: String::new(),
            target: Value::Null,
            cbor: false,
            lastrev: 0,
        };
        let reply = hub
            .request_here(
                &mut c,
                &json!({
                    "id": 0,
                    "m": "thread.create",
                    "p": {
                        "project": target_project,
                        "title": title,
                        "provider": provider,
                        "model": model,
                        "_move": move_id,
                    }
                }),
            )
            .await
            .into_iter()
            .find(|v| v["t"] == "reply")
            .unwrap_or(Value::Null);
        if reply["ok"] == true {
            reply["thread"]
                .as_str()
                .or_else(|| reply["result"]["thread"].as_str())
                .unwrap_or("")
                .to_string()
        } else {
            // Fallback when commands RPC isn't registered on a minimal unit-test hub
            let tid = format!("t{}-mv{}", now_s(), MOVE_SEQ.fetch_add(1, Ordering::Relaxed));
            let at = now_s();
            if hub
                .commit_many(&[json!({
                    "$": "ThreadCreated",
                    "id": tid,
                    "project": target_project,
                    "title": title,
                    "env": "",
                    "branch": git_snap.branch,
                    "worktree": "",
                    "provider": provider,
                    "model": model,
                    "at": at,
                }), made_ev(&move_id, &tid, &target_project)])
                .await
                .is_err()
            {
                return json!({"ok": false, "code": "move.create_failed", "error": "could not create destination thread"});
            }
            tid
        }
    };
    if new_tid.is_empty() {
        return json!({"ok": false, "code": "move.create_failed", "error": "destination thread id was empty"});
    }

    #[cfg(test)]
    if tests::cut_here(&move_id) { return json!({"cut": true}) }

    // Apply or safely save git patch to the destination thread's own worktree when allocated
    // (waiting briefly for async WorktreeSet after thread.create), falling back to project root.
    let project_root: PathBuf = {
        let m = hub.model().await;
        m.projects
            .get(&target_project)
            .map(|pr| PathBuf::from(&pr.root))
            .unwrap_or_default()
    };
    let mut dest_root = crate::files::root_of(hub, &new_tid)
        .await
        .unwrap_or_else(|| project_root.clone());
    if git_snap.dirty && !git_snap.patch.is_empty() && !is_chat && dest_root == project_root {
        for _ in 0..15 {
            let wt = {
                let m = hub.model().await;
                m.threads
                    .get(&new_tid)
                    .map(|t| t.worktree.clone())
                    .unwrap_or_default()
            };
            if !wt.is_empty() && Path::new(&wt).is_dir() {
                dest_root = PathBuf::from(wt);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        }
    }
    let patch_outcome = if begun.is_some() && already_applied(&dest_root, &git_snap).await { PatchOutcome::Applied { branch: git_snap.branch.clone() } }
        else { apply_or_save_patch(&dest_root, &hub.cfg.home, &new_tid, &git_snap).await };

    let from_machine = {
        let fm = gs(p, "from_machine");
        if fm.is_empty() { from_link } else { fm }
    };
    let to_machine = if here_name.is_empty() {
        crate::net::botnet::name().await
    } else {
        here_name.clone()
    };
    let far_src = if from_link.is_empty() || src_thread.is_empty() || far::is(&src_thread) {
        src_thread.clone()
    } else {
        far::id(from_link, &src_thread)
    };

    // Rewrite refs' thread ids to `<from_link>~<src_thread>` so clicking back opens the source thread on Machine A.
    let mut refs: Vec<Value> = p["refs"].as_array().cloned().unwrap_or_default();
    for r in &mut refs {
        if let Some(th) = r.get("thread").and_then(Value::as_str).map(str::to_string) {
            if !th.is_empty() && !far::is(&th) && !from_link.is_empty() {
                let fq = far::id(from_link, &th);
                r["thread"] = json!(fq);
                if let Some(u) = r.get("url").and_then(Value::as_str).map(str::to_string) {
                    if let Some(rest) = u.strip_prefix(&format!("backplane://thread/{th}")) {
                        r["url"] = json!(format!("backplane://thread/{fq}{rest}"));
                    }
                }
            }
        }
    }

    let note = gs(p, "note").to_string();
    let warning = commit_warning(&dest_root, &git_snap, gs(p, "local_history")).await;
    let mut summary = move_summary(gs(p, "summary").to_string(), &git_snap, gs(p, "from_machine"));
    if !warning.is_empty() { summary = format!("{warning}\n\n{summary}"); }
    let transcript = gs(p, "transcript").to_string();
    let meta = handoff::MachineMeta {
        from_machine: from_machine.to_string(),
        to_machine: to_machine.clone(),
        git_branch: git_snap.branch.clone(),
        git_status: patch_outcome.status_word().to_string(),
        patch_path: patch_outcome.patch_path().to_string(),
    };
    let card = handoff::card_with_meta(&far_src, &title, &note, &summary, &refs, Some(&meta));
    let mut agent_prompt = handoff::agent_text(&card);
    if !patch_outcome.note().is_empty() {
        agent_prompt.push_str(&format!("\n\nWorking state: {}", patch_outcome.note()));
    }
    if !git_snap.untracked.is_empty() {
        agent_prompt.push_str(&format!(
            "\nUntracked files on {}: {}",
            from_machine,
            git_snap.untracked.join(", ")
        ));
    }
    if !transcript.is_empty() {
        agent_prompt.push_str(&format!(
            "\n\nPrior conversation transcript (oldest first):\n{transcript}"
        ));
    }

    let at = now_s();
    let act_id = format!("mv{at}-{}-in", MOVE_SEQ.fetch_add(1, Ordering::Relaxed));
    let msg_id = format!("handoff:move:{move_id}");
    let modes_ev = json!({
        "$": "ModesSet",
        "id": new_tid,
        "runtime": runtime,
        "interaction": interaction,
        "model": model,
        "at": at,
    });
    let card_ev = handoff::card_event(&new_tid, &act_id, at, &card);
    let record_ev = json!({
        "$": "SettingSet",
        "key": adopted_setting_key(&move_id),
        "value": json!({
            "thread": new_tid,
            "project": target_project,
            "from": far_src,
            "from_machine": from_machine,
            "commit_warning": warning,
            "git_status": patch_outcome.status_word(),
            "patch_path": patch_outcome.patch_path(),
            "at": at,
        }).to_string(),
        "at": at,
    });

    let continue_turn = p["continue_turn"] == true;
    if continue_turn {
        let _ = hub.commit_many(&[modes_ev, record_ev]).await;
        if let Some(h) = hub.rpc_for("thread.hand") {
            let caller = Caller {
                gen: "threadmove".into(),
                client: 0,
            };
            let _ = h
                .call(
                    hub,
                    &caller,
                    &json!(0),
                    "thread.hand",
                    &json!({
                        "thread": new_tid,
                        "msg": msg_id,
                        "text": agent_prompt,
                        "from": format!("thread:{far_src}"),
                        "extra": [card_ev],
                    }),
                )
                .await;
        } else {
            let q = json!({"$": "TurnQueued", "thread": new_tid, "msg": msg_id, "text": agent_prompt, "at": at});
            let _ = hub.commit_many(&[q, card_ev]).await;
        }
    } else {
        let q = json!({"$": "TurnQueued", "thread": new_tid, "msg": msg_id, "text": agent_prompt, "at": at});
        if hub.commit_many(&[modes_ev, card_ev, q, record_ev]).await.is_err() {
            return json!({"ok": false, "code": "move.store_failed", "error": "could not commit adopted thread"});
        }
    }

    hub.bump_views();
    json!({
        "ok": true,
        "thread": new_tid,
        "project": target_project,
        "commit_warning": warning,
        "git_status": patch_outcome.status_word(),
        "patch_path": patch_outcome.patch_path(),
        "deduped": false,
    })
}

/// Source-side `/far/rpc` handler (`home.thread_pull`): a paired machine asks us to move a local thread to it.
pub async fn serve_pull(hub: &Arc<Hub>, caller_link: &str, p: &Value) -> Value {
    let tid = gs(p, "thread").trim();
    if tid.is_empty() || far::is(tid) {
        return json!({"ok": false, "code": "move.invalid", "error": "invalid local thread"});
    }
    let mut args = p.clone();
    args["to"] = json!(caller_link);
    match move_local_thread(hub, tid, caller_link, &args).await {
        Ok(v) => {
            let mut v = v;
            v["ok"] = json!(true);
            v
        }
        Err(e) => e,
    }
}

/// Move a local thread on this hub to target machine `to_word`.
async fn move_local_thread(
    hub: &Arc<Hub>,
    tid: &str,
    to_word: &str,
    p: &Value,
) -> Result<Value, Value> {
    if to_word == "@cancel" { return cancel_move(hub, tid).await }
    let pressed = now_s();
    let one = adopt_lock(&format!("move:{tid}")); let _one = one.lock().await; // a second press waits for the first one's answer
    let Some((link_b, name_b)) = resolve_target_machine(hub, to_word) else {
        return Err(json!({
            "ok": false,
            "code": "move.unknown_machine",
            "error": format!("No paired machine \"{to_word}\" is linked here.")
        }));
    };

    let (title, project, provider, model, running) = {
        let m = hub.model().await;
        let Some(t) = m.threads.get(tid).filter(|t| !t.deleted) else {
            return Err(json!({"ok": false, "code": "move.no_thread", "error": "no such thread"}));
        };
        (
            t.title.clone(),
            t.project.clone(),
            t.provider.clone(),
            t.model.clone(),
            t.turn == "running",
        )
    };
    let (is_bot, runtime, interaction) = crate::statehost::policies()
        .and_then(|pol| {
            pol.with_state(|st| {
                (
                    st.bot_threads_has(tid),
                    st.runtime.get(tid).cloned().unwrap_or_default(),
                    st.interaction.get(tid).cloned().unwrap_or_default(),
                )
            })
        })
        .unwrap_or_default();

    if is_bot {
        return Err(json!({
            "ok": false,
            "code": "move.bot_thread",
            "error": "Bot threads move with home.move (Settings → Machines), not thread.move_machine."
        }));
    }

    // the first press was answered while this one waited: it asked for the same
    if let Some(done) = hub.setting(&format!("thread.moved.{tid}")).await.and_then(|v| serde_json::from_str::<Value>(&v).ok()).filter(|v| gs(v, "to_link") == link_b && v["at"].as_u64().unwrap_or(0) >= pressed && v["pressed"].as_u64().unwrap_or(u64::MAX) <= pressed) {
        return Ok(json!({"state": "moved", "source": tid, "thread": done["to_thread"], "remote_thread": done["remote_thread"], "link": link_b, "machine": name_b, "move_id": done["move_id"], "git_status": done["git_status"], "patch_path": done["patch_path"], "deduped": true}));
    }
    // one move at a time: while the answer of one machine is out, the thread goes to no other. A machine that is linked here no longer can give none: its move is over
    let mut before = moving(hub, tid).await;
    if let Some(m) = before.take_if(|m| gs(m, "link") != link_b && resolve_target_machine(hub, gs(m, "link")).is_none()) { if let Some(out) = farsend::global() { out.forget(gs(&m, "move_id")) } }
    if let Some(m) = before.as_ref().filter(|m| gs(m, "link") != link_b) {
        let x = gs(m, "name");
        return Err(json!({"ok": false, "code": "move.pending", "machine": x, "link": gs(m, "link"),
            "error": format!("This thread is being moved to {x}, and {x} has not answered yet. Move it to {x} again to finish that, or press Cancel the move to {x} under Move to machine first.")}));
    }
    // held for the machine from an earlier press: it goes with what the thread holds now, unless it is on its way this moment
    if let (Some(out), Some(m)) = (farsend::global(), &before) {
        if out.remove(tid, gs(m, "move_id")) == Err(farsend::ON_ITS_WAY) {
            return Ok(json!({"state": "queued", "source": tid, "link": link_b, "machine": name_b, "move_id": m["move_id"], "note": format!("The move to {name_b} is on its way.")}));
        }
    }

    // If the thread is actively running a turn, interrupt it first to prevent split-brain edits.
    if running {
        if let Some(h) = hub.rpc_for("turn.interrupt") {
            let caller = Caller {
                gen: "threadmove".into(),
                client: 0,
            };
            let _ = h
                .call(hub, &caller, &json!(0), "turn.interrupt", &json!({"thread": tid}))
                .await;
        }
    }

    let is_chat = project.is_empty()
        || project == crate::sidebar::CHATS
        || crate::bots::own::owned(&project) // (its bot is not there: it goes on as a chat)
        || project == crate::sidebar::SCRATCH;
    let (project_title, project_root) = {
        let m = hub.model().await;
        m.projects
            .get(&project)
            .map(|pr| (pr.title.clone(), pr.root.clone()))
            .unwrap_or_default()
    };
    let origin = if is_chat {
        String::new()
    } else {
        crate::mirror::origin_of_root(&project_root)
    };
    let rel = if is_chat {
        String::new()
    } else {
        crate::mirror::repo_rel_of_root(&project_root)
    };
    let here_name = {
        let h = hub.mirrors().here();
        if h.is_empty() {
            crate::net::botnet::name().await
        } else {
            h
        }
    };
    let key = if is_chat {
        String::new()
    } else {
        crate::statehost::policies()
            .and_then(|pol| {
                pol.with_state(|st| {
                    crate::present::merged::local_keys_here(st, &here_name)
                        .get(&project)
                        .cloned()
                })
            })
            .flatten()
            .unwrap_or_else(|| {
                crate::present::merged::key_of(
                    &crate::present::merged::ident(&origin, &rel),
                    "",
                    "",
                    &here_name,
                    &project,
                )
            })
    };

    // what is copied is the thread as it stands from here on; anything added to it later keeps it open
    let (mark, unsure) = match mark_of(hub, tid).await { Ok(m) => (m, ""), Err(why) => (String::new(), why) };
    // Gather conversation context, references, and git state.
    let es = entries_of(hub, tid).await.entries;
    let thread_root = crate::files::root_of(hub, tid)
        .await
        .unwrap_or_else(|| PathBuf::from(&project_root));
    let root_str = thread_root.to_string_lossy().into_owned();
    let refs = handoff::references(&es, tid, &title, &root_str);
    let summary = handoff::fallback_summary(&title, &es);
    let transcript = build_transcript(&es, MAX_TRANSCRIPT_CHARS);
    let include_diff = p.get("include_diff").and_then(Value::as_bool).unwrap_or(true);
    let git_snap = if include_diff && !is_chat {
        let snap = capture_git(&thread_root).await;
        if crate::net::peerver::has_feature(&hub.cfg.home, &link_b, "movetop") { snap } else { for_older(&thread_root, snap).await }
    } else {
        GitSnapshot::default()
    };
    let summary = move_summary(summary, &git_snap, &here_name);

    let move_id = match &before {
        Some(m) => gs(m, "move_id").to_string(),
        None => { let m = gs(p, "move_id").trim(); if m.is_empty() { fresh_move_id() } else { m.to_string() } }
    };
    let (first, first_unsure) = before.as_ref().map_or((mark.as_str(), unsure), |m| (gs(m, "first"), gs(m, "first_unsure")));
    if hub.commit(&set_ev(moving_key(tid), &json!({"move_id": move_id, "link": link_b, "name": name_b, "at": pressed, "first": first, "first_unsure": first_unsure, "mark": mark, "unsure": unsure, "stopped": running || before.as_ref().is_some_and(|m| m["stopped"] == true)}).to_string())).await.is_err() {
        return Err(json!({"ok": false, "code": "move.store_failed", "error": "The move could not be saved. Check disk space and try again. Your thread stays here."}));
    }
    let note = gs(p, "note").to_string();
    let continue_turn = p["continue_turn"] == true;
    let keep_open = p["keep_open"] == true;
    let queue_if_away = p["queue_if_away"] == true;

    let mut adopt_payload = json!({
        "move_id": move_id,
        "mark": mark,
        "source_thread": tid,
        "from_machine": here_name,
        "to_machine": name_b,
        "keep_open": keep_open,
        "title": title,
        "origin": origin,
        "rel": rel,
        "key": key,
        "project_title": project_title,
        "is_chat": is_chat,
        "provider": provider,
        "model": model,
        "runtime": runtime,
        "interaction": interaction,
        "note": note,
        "summary": summary,
        "transcript": transcript,
        "refs": refs,
        "git": git_snap,
        "continue_turn": continue_turn,
    });

    let history = local_history(&thread_root, &git_snap).await;
    // Extra metadata must never push a move past the far RPC body limit.
    if !history.is_empty() && history.len() <= 24 * 1024 {
        adopt_payload["local_history"] = json!(history);
        if adopt_payload.to_string().len() >= 256 * 1024 { adopt_payload.as_object_mut().unwrap().remove("local_history"); }
    }
    let (code, body) = hub
        .far_raw(&link_b, "home.thread_adopt", &adopt_payload)
        .await;

    if code == 200 {
        let reply: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        if reply["ok"] == true {
            let remote_tid = gs(&reply, "thread").to_string();
            let far_tid = far::id(&link_b, &remote_tid);
            let git_status = gs(&reply, "git_status").to_string();
            let patch_path = gs(&reply, "patch_path").to_string();
            let deduped = reply["deduped"] == true;
            // (also when it had the copy from a press whose answer was lost: that one was not finished here)
            let stays = finalize_source_thread(
                hub,
                tid,
                &link_b,
                &name_b,
                &remote_tid,
                &move_id,
                &git_status,
                &patch_path,
                gs(&reply, "commit_warning"),
                keep_open,
                deduped,
                false,
            )
            .await;
            return Ok(json!({
                "stays": stays,
                "state": "moved",
                "source": tid,
                "thread": far_tid,
                "remote_thread": remote_tid,
                "link": link_b,
                "machine": name_b,
                "move_id": move_id,
                "git_status": git_status,
                "patch_path": patch_path,
                "deduped": deduped,
            }));
        }
        // it has none, or it would have named it
        forget_number(hub, tid, &move_id).await;
        return Err(reply);
    }

    if crate::net::rpc::unavailable(code) {
        if queue_if_away && moving(hub, tid).await.is_none_or(|m| gs(&m, "move_id") != move_id) { // cancelled while it was asked
            return Ok(json!({"state": "cancelled", "source": tid, "link": link_b, "machine": name_b, "move_id": move_id}));
        }
        if queue_if_away {
            if let Some(out) = farsend::global() {
                out.hold_m(
                    tid,
                    &link_b,
                    "home.thread_adopt",
                    &move_id,
                    adopt_payload,
                    now_ms(),
                ).map_err(|why| json!({"ok": false, "code": "move.failed", "error": why}))?;
                let at = now_s();
                let act_id = format!("mv{at}-{}-q", MOVE_SEQ.fetch_add(1, Ordering::Relaxed));
                let _ = hub
                    .commit(&json!({
                        "$": "ActivityLogged",
                        "thread": tid,
                        "act": act_id,
                        "tone": "warn",
                        "kind": "handoff",
                        "summary": format!("Queued move to {name_b} (offline) — will transfer automatically when {name_b} reconnects."),
                        "at": at,
                    }))
                    .await;
                hub.bump_views();
                return Ok(json!({
                    "state": "queued",
                    "source": tid,
                    "link": link_b,
                    "machine": name_b,
                    "move_id": move_id,
                    "note": format!("{name_b} is offline; move is queued and will complete automatically when it reconnects."),
                }));
            }
        }
        return Err(json!({
            "ok": false,
            "code": "move.offline",
            "machine": name_b,
            "link": link_b,
            "error": format!("{name_b} is offline or did not answer. Your thread stays safe here; retry when {name_b} is back, or cancel the move to send it elsewhere.")
        }));
    }

    if code < 500 && code != 408 && code != 429 { forget_number(hub, tid, &move_id).await }
    Err(json!({
        "ok": false,
        "code": "move.failed",
        "error": format!("{name_b} refused the move (HTTP {code}): {}", body.chars().take(160).collect::<String>())
    }))
}

/// The machine asked for it said no: nothing of the move is open.
async fn forget_number(hub: &Arc<Hub>, tid: &str, move_id: &str) {
    if moving(hub, tid).await.is_some_and(|m| gs(&m, "move_id") == move_id) { let _ = hub.commit(&set_ev(moving_key(tid), "")).await; hub.bump_views(); }
}
/// Finalize the source thread on Machine A once Machine B adopts the move (either synchronously or
/// asynchronously when `farsend::Outbox` flushes a queued `home.thread_adopt` after reconnect).
#[allow(clippy::too_many_arguments)]
async fn finalize_source_thread(
    hub: &Arc<Hub>,
    tid: &str,
    link_b: &str,
    name_b: &str,
    remote_tid: &str,
    move_id: &str,
    git_status: &str,
    patch_path: &str,
    warning: &str,
    keep_open: bool,
    deduped: bool,
    older: bool,
) -> bool {
    if tid.is_empty() || remote_tid.is_empty() {
        return true;
    }
    let fin = adopt_lock(&format!("end:{tid}")); let _g = fin.lock().await;
    let moved = hub.setting(&format!("thread.moved.{tid}")).await.and_then(|v| serde_json::from_str::<Value>(&v).ok()).unwrap_or(Value::Null);
    if gs(&moved, "move_id") == move_id { return moved["stays"] == true } // finished already
    let open = moving(hub, tid).await.filter(|m| gs(m, "move_id") == move_id);
    let cancelled = open.is_none() && !older;
    // Only a thread that stood still since the press is settled. Which press the copy is of: the newest when it was made just now, else the first at the earliest.
    let (was, unsure) = open.as_ref().map_or(("", ""), |m| if deduped { (gs(m, "first"), gs(m, "first_unsure")) } else { (gs(m, "mark"), gs(m, "unsure")) });
    let now = if older || was.is_empty() { Err(unsure) } else { mark_of(hub, tid).await };
    let still = older || now.as_deref() == Ok(was);
    let stays = keep_open || !still;
    let far_tid = far::id(link_b, remote_tid);
    let at = now_s();
    let act_id = format!("mv{at}-{}-out", MOVE_SEQ.fetch_add(1, Ordering::Relaxed));
    let suffix = match git_status {
        "applied" => " (patch applied)",
        "saved_patch" => " (patch saved)",
        "skipped" => " (local changes stayed here)",
        _ => "",
    };
    let summary = if cancelled {
        format!("{name_b} had this thread already when the move was cancelled. This thread goes on here — [Open the copy on {name_b}](backplane://thread/{far_tid})")
    } else if unsure == "turn" {
        format!("{name_b} has a copy of this thread{suffix}, made before the turn that ran here had stopped. This thread stays open and goes on here — [Open the copy on {name_b}](backplane://thread/{far_tid})")
    } else if now == Err("files") {
        format!("{name_b} has a copy of this thread{suffix}. Whether files here changed since could not be checked, so this thread stays open and goes on here — [Open the copy on {name_b}](backplane://thread/{far_tid})")
    } else if !still {
        format!("{name_b} has a copy of this thread{suffix}, from before what was added here since. This thread stays open and goes on here — [Open the copy on {name_b}](backplane://thread/{far_tid})")
    } else {
        format!("Moved to {name_b}{suffix} — [Continue on {name_b}](backplane://thread/{far_tid})")
    };
    let summary = if open.as_ref().is_some_and(|m| m["stopped"] == true && unsure != "turn") { format!("{summary}. The turn that ran here was stopped for the move.") } else { summary };
    let summary = if warning.is_empty() { summary } else { format!("{warning} {summary}") };
    let mut evs = vec![
        json!({
            "$": "ActivityLogged",
            "thread": tid,
            "act": act_id,
            "tone": if cancelled || !still || !warning.is_empty() { "warn" } else { "info" },
            "kind": "handoff",
            "summary": summary,
            "at": at,
        }),
        json!({
            "$": "SettingSet",
            "key": format!("thread.moved.{tid}"),
            "value": json!({
                "to_link": link_b,
                "to_name": name_b,
                "to_thread": far_tid,
                "remote_thread": remote_tid,
                "move_id": move_id,
                "git_status": git_status,
                "patch_path": patch_path,
                "stays": stays,
                "pressed": open.as_ref().map(|m| m["at"].clone()),
                "at": at,
            }).to_string(),
            "at": at,
        }),
    ];
    if open.is_some() { evs.push(set_ev(moving_key(tid), "")) }
    if !stays {
        evs.push(json!({"$": "ThreadSettled", "id": tid, "at": at}));
    }
    let _ = hub.commit_many(&evs).await;
    hub.bump_views();
    stays
}

/// Outbox delivery hook (`farsend::Outbox::answered`): when a queued `home.thread_adopt` succeeds
/// after the destination machine reconnects, finalize the source thread on Machine A.
pub async fn finalize_from_outbox(
    hub: Arc<Hub>,
    src_tid: String,
    link_b: String,
    move_id: String,
    payload: Value,
    reply_body: String,
) {
    let reply: Value = serde_json::from_str(&reply_body).unwrap_or(Value::Null);
    if reply["ok"] != true {
        return;
    }
    let remote_tid = gs(&reply, "thread").to_string();
    if remote_tid.is_empty() {
        return;
    }
    let git_status = gs(&reply, "git_status").to_string();
    let patch_path = gs(&reply, "patch_path").to_string();
    let keep_open = payload["keep_open"] == true;
    let name_b = {
        let n = gs(&payload, "to_machine").trim().to_string();
        if !n.is_empty() {
            n
        } else {
            hub.far_machines()
                .into_iter()
                .find(|(id, _, _)| id == &link_b)
                .map(|(_, n, _)| n)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| link_b.clone())
        }
    };
    finalize_source_thread(
        &hub,
        &src_tid,
        &link_b,
        &name_b,
        &remote_tid,
        &move_id,
        &git_status,
        &patch_path,
        gs(&reply, "commit_warning"),
        keep_open,
        reply["deduped"] == true,
        payload["mark"].is_null(),
    )
    .await;
}

/// RPC handler for `thread.move_machine`.
pub struct ThreadMoveRpc;

impl RpcHandler for ThreadMoveRpc {
    fn methods(&self) -> &'static [&'static str] {
        &["thread.move_machine"]
    }

    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a Caller,
        id: &'a Value,
        _m: &'a str,
        p: &'a Value,
    ) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let tid = {
                let s = gs(p, "source").trim();
                if s.is_empty() { gs(p, "thread").trim() } else { s }
            };
            let to = gs(p, "to").trim();
            if tid.is_empty() || to.is_empty() {
                return vec![json!({
                    "t": "reply",
                    "id": id,
                    "ok": false,
                    "error": "thread and to are required"
                })];
            }

            // Remote thread moved to this machine (`@here`): ask the owning machine to pull it here.
            if far::is(tid) && (to == "@here" || to.eq_ignore_ascii_case(&hub.mirrors().here())) {
                let link = far::link(tid);
                let local_tid = far::local(tid);
                let mut req = p.clone();
                req["thread"] = json!(local_tid);
                let (code, body) = hub.far_raw(&link, "home.thread_pull", &req).await;
                if code == 200 {
                    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    if v["ok"] == true {
                        // On Machine B (caller), `remote_thread` is Machine B's own local thread id!
                        let local_new = gs(&v, "remote_thread").to_string();
                        let mut res = v.clone();
                        if !local_new.is_empty() {
                            res["thread"] = json!(local_new);
                        }
                        return vec![json!({"t": "reply", "id": id, "ok": true, "result": res})];
                    }
                    return vec![json!({
                        "t": "reply",
                        "id": id,
                        "ok": false,
                        "code": v["code"],
                        "error": v["error"].as_str().unwrap_or("could not move thread here")
                    })];
                }
                return vec![json!({
                    "t": "reply",
                    "id": id,
                    "ok": false,
                    "code": "move.offline",
                    "error": "that machine is offline"
                })];
            }

            if far::is(tid) && !(to == "@here" || to.eq_ignore_ascii_case(&hub.mirrors().here())) {
                return vec![json!({
                    "t": "reply",
                    "id": id,
                    "ok": false,
                    "code": "move.remote_third_party",
                    "error": "Move this remote thread from its own machine, or choose Move here (@here)."
                })];
            }

            // Local thread moved to another paired machine.
            match move_local_thread(hub, tid, to, p).await {
                Ok(res) => vec![json!({"t": "reply", "id": id, "ok": true, "result": res})],
                Err(e) => vec![json!({
                    "t": "reply",
                    "id": id,
                    "ok": false,
                    "code": e["code"],
                    "origin": e["origin"],
                    "error": e["error"].as_str().unwrap_or("thread move failed")
                })],
            }
        })
    }
}

pub fn install(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(ThreadMoveRpc));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r146_count_stops_at_known_commits_and_counts_a_merge_base_once() {
        let history = "a b c\nb d\nc d\nd e\ne\n";
        assert_eq!(missing_count(history, "commit\nb missing\nc missing\nd missing\ne missing\n"), Some(0));
        assert_eq!(missing_count(history, "a missing\ncommit\ncommit\nd missing\ne missing\n"), Some(1));
        assert_eq!(missing_count(history, "a missing\nb missing\nc missing\nd missing\ncommit\n"), Some(4));
        assert_eq!(missing_count(history, "a missing\n"), None);
    }

    #[tokio::test]
    async fn r146_move_warns_only_about_commits_missing_on_the_second_computer() {
        let src = crate::plat::tmp::dir("move-src");
        let dest = crate::plat::tmp::dir("move-dest");
        let git = |dir: &Path, args: &[&str]| {
            let o = std::process::Command::new("git").current_dir(dir)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        };
        git(&src, &["init", "-qb", "design"]);
        git(&src, &["commit", "-qm", "base", "--allow-empty"]);
        git(&dest, &["clone", "-q", src.to_str().unwrap(), "."]);
        for _ in 0..2 { git(&src, &["commit", "-qm", "local", "--allow-empty"]); }
        let snap = capture_git(&src).await;
        let history = local_history(&src, &snap).await;
        let warning = commit_warning(&dest, &snap, &history).await;
        assert!(warning.contains("2 commits on branch design") && warning.contains("safe on the first computer"), "{warning}");
        assert_eq!(commit_warning(&dest, &snap, "").await, ""); // older sender
        git(&dest, &["fetch", "-q", "origin"]);
        assert_eq!(commit_warning(&dest, &snap, &history).await, ""); // object known, not checked out
        git(&src, &["update-ref", "refs/remotes/origin/design", "HEAD"]);
        assert_eq!(local_history(&src, &snap).await, "");
    }

    #[test]
    fn move_prefers_origin_then_fork_then_title() {
        let mut state = State::new();
        for id in ["a", "b", "c"] {
            state.projects.insert(id.into(), crate::state::Project {
                title: "Board".into(), root: id.into(), created: 1, removed: false,
            });
        }
        let find = |b: &str, c: &str| resolve_target_project(
            &state, "here", "example.org/a/board", "parts", "", "Board", false,
            &|root| match root { "b" => b.into(), "c" => c.into(), _ => String::new() },
            &|_| "parts".into(),
        ).unwrap().0;
        assert_eq!(find("example.org/b/board", "example.org/a/board"), "c");
        assert_eq!(find("example.org/b/board", "example.org/a/other"), "b");
        assert_eq!(find("", ""), "a");
    }

    /// git ends its diff at one changed file it may not read: the thread arrived without any of its work, as if there were none.
    #[cfg(unix)] #[tokio::test]
    async fn a_move_with_a_changed_file_that_cannot_be_read_says_that_the_work_stayed() {
        use std::os::unix::fs::PermissionsExt; let d = crate::plat::tmp::dir("tm-closed"); let home = crate::plat::tmp::dir("tm-closed-home");
        let git = |a: &[&str]| { let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(a).current_dir(&*d).output().unwrap(); assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)); };
        git(&["init", "-q"]); assert!(capture_git(&d).await.patch.is_empty(), "no commit yet: as before");
        for f in ["a.txt", "db"] { std::fs::write(d.join(f), "one\n").unwrap() } git(&["add", "."]); git(&["commit", "-qm", "i"]);
        for f in ["a.txt", "db"] { std::fs::write(d.join(f), "two two\n").unwrap() } std::fs::set_permissions(d.join("db"), std::fs::Permissions::from_mode(0)).unwrap(); if std::fs::File::open(d.join("db")).is_ok() { return }
        let s = capture_git(&d).await; assert!(s.dirty && s.truncated && s.files.is_empty(), "{s:?}"); assert!(s.patch.contains("could not read them all (db). They are unchanged on the first computer."), "{}", s.patch);
        let to = apply_or_save_patch(&d, &home, "t", &s).await; assert!(std::fs::read_to_string(to.patch_path()).unwrap().contains("were not carried over"), "{to:?}");
        std::fs::set_permissions(d.join("db"), std::fs::Permissions::from_mode(0o644)).unwrap(); let s = capture_git(&d).await; assert!(!s.truncated && s.patch.contains("+two two") && s.files.len() == 2, "{s:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn r126_move_names_an_unreadable_edit_and_an_untracked_file_once_each() {
        use std::os::unix::fs::PermissionsExt;
        let src = crate::plat::tmp::dir("move-unreadable");
        let home = crate::plat::tmp::dir("move-receiver");
        let file = src.join("locked.txt");
        std::fs::write(&file, "one").unwrap();
        for args in [&["init", "-q"][..], &["add", "locked.txt"],
            &["-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-qm", "base"]] {
            assert!(git_out(&src, args).await.unwrap().status.success());
        }
        std::fs::write(&file, "changed").unwrap();
        std::fs::write(src.join("new.txt"), "new").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0)).unwrap();
        if std::fs::File::open(&file).is_ok() { return } // privileged test process
        let snap = capture_git(&src).await;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(snap.dirty && snap.truncated);
        let sent = move_summary(String::new(), &snap, "desk");
        let received = move_summary(sent, &snap, "desk");
        let outcome = apply_or_save_patch(&home, &home, "t", &snap).await;
        assert_eq!(outcome.status_word(), "saved_patch");
        let saved = std::fs::read_to_string(outcome.patch_path()).unwrap();
        assert_eq!(saved, snap.patch);
        assert!(saved.contains("could not read") && received.contains("new.txt"));
        let both = format!("{received}\n{saved}");
        for name in ["locked.txt", "new.txt"] { assert_eq!(both.matches(name).count(), 1, "{both}"); }
    }

    #[test]
    fn r126_move_shows_one_warning_even_when_the_sender_already_named_the_files() {
        let mut snap = GitSnapshot { dirty: true, untracked: vec!["new.txt".into()], ..Default::default() };
        for patch in ["", "tracked edits"] {
            snap.patch = patch.into();
            let sent = format!("Earlier edits were not carried over.\n\n{}", left_there(&snap, "desk"));
            assert_eq!(move_summary(sent.clone(), &snap, "desk"), sent);
            assert_eq!(move_summary("Earlier edits were not carried over.".into(), &snap, "desk"), sent);
        }
        let staged = GitSnapshot { dirty: true, ..Default::default() };
        let sent = move_summary(String::new(), &staged, "desk");
        assert!(sent.contains("first computer"));
        assert_eq!(move_summary(sent.clone(), &staged, "desk"), sent);
    }

    #[tokio::test]
    async fn r126_move_does_not_call_an_empty_patch_clean_when_files_stayed_behind() {
        let src = crate::plat::tmp::dir("move-before-first-commit");
        let dest = crate::plat::tmp::dir("move-dest");
        let home = crate::plat::tmp::dir("move-home");
        assert!(git_out(&src, &["init", "-q"]).await.unwrap().status.success());
        let empty = capture_git(&src).await;
        assert_eq!(apply_or_save_patch(&dest, &home, "t", &empty).await, PatchOutcome::Clean);
        std::fs::write(src.join("new.txt"), "only here").unwrap();
        for staged in [false, true] {
            if staged { assert!(git_out(&src, &["add", "new.txt"]).await.unwrap().status.success()); }
            let snap = capture_git(&src).await;
            assert!(snap.dirty && snap.patch.is_empty());
            let outcome = apply_or_save_patch(&dest, &home, "t", &snap).await;
            assert_eq!(outcome.status_word(), "skipped");
            assert!(outcome.note().contains("first computer"));
            assert!(!dest.join("new.txt").exists());
            assert_eq!(std::fs::read(src.join("new.txt")).unwrap(), b"only here");
        }
    }

    #[tokio::test]
    async fn captures_and_applies_or_saves_git_patch() {
        let dir_a = crate::plat::tmp::dir("tm-git-a");
        let dir_b = crate::plat::tmp::dir("tm-git-b");
        let home_b = crate::plat::tmp::dir("tm-home-b");

        let init_repo = |d: &Path| {
            let run = |args: &[&str]| {
                let st = std::process::Command::new("git")
                    .args(args)
                    .current_dir(d)
                    .env("GIT_AUTHOR_NAME", "Alex")
                    .env("GIT_AUTHOR_EMAIL", "person@example.com")
                    .env("GIT_COMMITTER_NAME", "Alex")
                    .env("GIT_COMMITTER_EMAIL", "person@example.com")
                    .output()
                    .unwrap();
                assert!(st.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&st.stderr));
            };
            run(&["init", "-b", "main"]);
            std::fs::write(d.join("hello.txt"), "line 1\nline 2\n").unwrap();
            run(&["add", "hello.txt"]);
            run(&["commit", "-m", "init"]);
        };
        init_repo(&dir_a);
        init_repo(&dir_b);

        // Plain git diff only says the binary files differ. The receiver needs the bytes.
        std::fs::write(dir_a.join("hello.txt"), b"data\0new").unwrap();
        let binary = capture_git(&dir_a).await;
        let applied = apply_or_save_patch(&dir_b, &home_b, "t-bin", &binary).await;
        assert_eq!(applied.status_word(), "applied", "{applied:?}");
        assert_eq!(std::fs::read(dir_b.join("hello.txt")).unwrap(), b"data\0new");
        std::fs::write(dir_b.join("hello.txt"), "line 1\nline 2\n").unwrap();

        // A large image sorts before the text. Preserve the complete text patch.
        let image = dir_a.join("a.bin");
        std::fs::write(&image, vec![0u8; MAX_PATCH_BYTES + 1]).unwrap();
        assert!(git_out(&dir_a, &["add", "a.bin"]).await.unwrap().status.success());
        std::fs::write(dir_a.join("hello.txt"), "edited after picture\n").unwrap();
        assert!(small_binary_patch(&dir_a).await.is_none());
        let plain = capture_git(&dir_a).await;
        assert!(!plain.truncated && plain.patch.contains("edited after picture"));
        assert!(!plain.patch.contains("GIT binary patch"));
        // Even a small image cannot displace text when the combined diff is too large.
        std::fs::write(&image, b"data\0").unwrap();
        std::fs::write(dir_a.join("hello.txt"), "x".repeat(MAX_PATCH_BYTES)).unwrap();
        assert!(small_binary_patch(&dir_a).await.is_none());
        assert!(git_out(&dir_a, &["reset", "HEAD", "--", "a.bin"]).await.unwrap().status.success());
        std::fs::remove_file(image).unwrap();

        // Make a dirty edit on Machine A
        std::fs::write(dir_a.join("hello.txt"), "line 1\nline 2 edited on A\n").unwrap();
        let snap = capture_git(&dir_a).await;
        assert!(snap.is_git && snap.dirty && snap.branch == "main" && snap.patch.contains("edited on A"));

        // Clean Machine B -> applies cleanly
        let out = apply_or_save_patch(&dir_b, &home_b, "t-new-1", &snap).await;
        assert_eq!(out.status_word(), "applied", "{out:?}");
        assert_eq!(std::fs::read_to_string(dir_b.join("hello.txt")).unwrap(), "line 1\nline 2 edited on A\n");

        // Dirty Machine B -> saves patch safely without touching working tree
        let out2 = apply_or_save_patch(&dir_b, &home_b, "t-new-2", &snap).await;
        assert_eq!(out2.status_word(), "saved_patch", "{out2:?}");
        assert!(Path::new(out2.patch_path()).exists());
    }

    fn two_repos(sub: &str) -> (crate::plat::tmp::TempDir, crate::plat::tmp::TempDir, crate::plat::tmp::TempDir) {
        let (a, b, home) = (crate::plat::tmp::dir("tm-names-a"), crate::plat::tmp::dir("tm-names-b"), crate::plat::tmp::dir("tm-names-h"));
        for d in [&a, &b] {
            let run = |args: &[&str]| { let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"]).args(args).current_dir(&**d).output().unwrap(); assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr)); };
            run(&["init", "-q", "-b", "main"]); run(&["config", "core.autocrlf", "false"]); std::fs::create_dir_all(d.join(sub)).unwrap();
            for (f, t) in FILES { std::fs::write(d.join(sub).join(f), t).unwrap() } std::fs::write(d.join("top.txt"), "one\n").unwrap(); std::fs::write(d.join("gone.txt"), "one\n").unwrap();
            run(&["add", "-A"]); run(&["commit", "-qm", "i"]);
        }
        (a, b, home)
    }
    const FILES: [(&str, &[u8]); 4] = [("latin.txt", b"caf\xe9\nold\n"), ("J\u{f6}rg's [1].txt", b"one\n"), ("plain.txt", b"one\ntwo\n"), ("-dash #1.txt", b"one\n")];
    fn edit(d: &Path, sub: &str) {
        for (f, t) in [(FILES[0].0, &b"caf\xe9 cr\xe8me\nnew\n"[..]), (FILES[1].0, "zw\u{f6}lf\n".as_bytes()), (FILES[2].0, b"one\n2\n"), (FILES[3].0, b"two\n")] { std::fs::write(d.join(sub).join(f), t).unwrap() }
        std::fs::write(d.join("top.txt"), "two\n").unwrap(); std::fs::remove_file(d.join("gone.txt")).unwrap();
    }
    fn read_all(d: &Path, sub: &str) -> Vec<Option<Vec<u8>>> { FILES.iter().map(|f| d.join(sub).join(f.0)).chain([d.join("top.txt"), d.join("gone.txt")]).map(|p| std::fs::read(p).ok()).collect() }
    /// Every byte arrives, also from and into a project that is a folder of its repository, and by the way an older hub applied it.
    #[tokio::test]
    async fn a_move_carries_exact_bytes_and_the_whole_repository() {
        for sub in ["", "app/in"] {
            let (a, b, home) = two_repos(sub); edit(&a, sub);
            let snap = capture_git(&a.join(sub)).await;
            assert_eq!((snap.files.len(), snap.truncated, snap.patch.contains('\u{fffd}')), (6, false, false), "{}", snap.patch);
            assert!(snap.patch.contains("+2\n") && snap.patch.contains("GIT binary patch"), "only the file that needs it is sent as binary: {}", snap.patch);
            // over the wire as JSON, and as an older hub's git takes it at the top
            let snap: GitSnapshot = serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
            assert!(git_fed(&b, &["apply"], &snap.patch).await.unwrap().status.success()); assert_eq!(read_all(&b, sub), read_all(&a, sub), "older hub");
            assert!(git_out(&b, &["checkout", "-q", "--", "."]).await.unwrap().status.success());
            let out = apply_or_save_patch(&b.join(sub), &home, "t-1", &snap).await;
            assert_eq!(out.status_word(), "applied", "{out:?}"); assert_eq!(read_all(&b, sub), read_all(&a, sub), "{sub}");
            assert!(already_applied(&b.join(sub), &snap).await);
        }
    }
    /// "applied" is said only when all of it is: a piece git would leave out, an older hub's damaged letters, and what does not fit.
    #[tokio::test]
    async fn a_move_says_applied_only_when_all_of_it_is() {
        let (a, b, home) = two_repos("app"); edit(&a, "app"); let snap = capture_git(&a.join("app")).await; let was = read_all(&b, "app");
        let mut more = snap.clone(); more.files.push("app/one more.txt".into());
        let out = apply_or_save_patch(&b, &home, "t-1", &more).await; assert!(matches!(&out, PatchOutcome::Saved { reason, .. } if reason == "git would apply only 6 of its 7 files, not app/one more.txt"), "{out:?}");
        // an older hub sends no names, and its Latin-1 letters are gone
        let old = GitSnapshot { files: vec![], patch: "diff --git a/top.txt b/top.txt\n--- a/top.txt\n+++ b/top.txt\n@@ -1 +1 @@\n-one\n+caf\u{fffd}\n".into(), ..snap.clone() };
        let out = apply_or_save_patch(&b, &home, "t-2", &old).await; assert!(matches!(&out, PatchOutcome::Saved { reason, .. } if reason.contains("older")), "{out:?}");
        assert_eq!(read_all(&b, "app"), was, "nothing was touched");
        let good = GitSnapshot { patch: old.patch.replace('\u{fffd}', "e"), ..old };
        assert_eq!(apply_or_save_patch(&b, &home, "t-3", &good).await.status_word(), "applied"); assert_eq!(std::fs::read(b.join("top.txt")).unwrap(), b"cafe\n");
        // too many exact bytes for the message: a sentence, and no patch
        let mut x = 88172645463325252u64;
        let big: Vec<u8> = (0..MAX_PATCH_BYTES * 9 / 10).map(|i| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; if i % 200 == 199 { b'\n' } else { (x >> 32) as u8 | 1 } }).collect();
        std::fs::write(a.join("app/latin.txt"), &big).unwrap(); let snap = capture_git(&a).await;
        assert!(snap.truncated && snap.dirty && snap.patch.starts_with("The changes were not carried over"), "{} {}", snap.truncated, snap.patch.chars().take(80).collect::<String>());
        assert_eq!(apply_or_save_patch(&b, &home, "t-4", &snap).await.status_word(), "saved_patch");
    }

    #[tokio::test]
    async fn an_older_hub_gets_no_patch_it_would_apply_in_part_and_new_files_are_named() {
        let (a, _b, _home) = two_repos("app"); edit(&a, "app");
        let snap = capture_git(&a.join("app")).await;
        // from the top it applies all of it, from the folder below only that folder's
        assert_eq!(for_older(&a, snap.clone()).await, snap);
        let told = for_older(&a.join("app"), snap.clone()).await;
        assert!(told.truncated && told.files.is_empty() && told.patch.contains("top.txt") && !told.patch.contains("diff --git"), "{}", told.patch);
        let only = GitSnapshot { files: snap.files.iter().filter(|f| f.starts_with("app/")).cloned().collect(), ..snap };
        assert!(!only.files.is_empty()); assert_eq!(for_older(&a.join("app"), only.clone()).await, only);
        std::fs::write(a.join("n\u{e4}u.txt"), "n").unwrap();
        let said = left_there(&capture_git(&a.join("app")).await, "desk"); assert!(said.contains("still on desk") && said.contains("n\u{e4}u.txt"), "{said}");
        assert_eq!(left_there(&GitSnapshot::default(), "desk"), "");
    }

    #[test]
    fn transcript_budget_counts_characters_including_speaker_and_separator() {
        let line = |text: &str| Line {
            id: String::new(), msg: true, role: "user".into(), kind: String::new(), text: text.into(),
        };
        let entries = [line("設計"), line("回路")];
        assert_eq!(build_transcript(&entries, 18), "User: 回路\n\nUser: 設計");
        assert_eq!(build_transcript(&entries, 17), "User: 設計");
        assert_eq!(build_transcript(&entries, 7), "User: 設");
    }

    /// The moves whose receiving hub ends right after it made the thread.
    static CUT: Mutex<Vec<String>> = Mutex::new(vec![]);
    pub(super) fn cut_here(id: &str) -> bool { let mut c = CUT.lock().unwrap(); let n = c.len(); c.retain(|x| x != id); c.len() != n }

    #[derive(Clone, Copy, PartialEq)]
    enum Way { Good, AnswerLost, Away }
    /// The line from one hub to another in this process. `mid`: what is logged on the first one while the other has the request.
    struct Way2 { to: Arc<Hub>, way: Mutex<Way>, mid: Mutex<Vec<Value>>, asked: Mutex<Vec<Value>> }
    struct Route(Arc<Way2>);
    impl crate::api::FarRouter for Route {
        fn wants(&self, _: &str, _: &Value) -> bool { false }
        fn call<'a>(&'a self, _: &'a Arc<Hub>, _: u64, _: &'a Value, _: &'a str, _: &'a Value) -> Fut<'a, Vec<Value>> { Box::pin(async { vec![] }) }
        fn machines(&self) -> Vec<(String, String, String)> { vec![("L".into(), "Desk".into(), String::new()), ("M".into(), "Lap".into(), String::new())] }
        fn raw<'a>(&'a self, hub: &'a Arc<Hub>, _: &'a str, _: &'a str, p: &'a Value) -> Fut<'a, (u16, String)> {
            Box::pin(async move {
                let way = *self.0.way.lock().unwrap(); if way == Way::Away { return (0, String::new()) }
                self.0.asked.lock().unwrap().push(p.clone());
                let r = serve_adopt(&self.0.to, "K", p).await;
                let mid = std::mem::take(&mut *self.0.mid.lock().unwrap()); if !mid.is_empty() { hub.commit_many(&mid).await.unwrap(); }
                if way == Way::AnswerLost || r["cut"] == true { (0, String::new()) } else { (200, r.to_string()) }
            })
        }
    }
    async fn hub_at(home: &Path) -> Arc<Hub> {
        Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap()
    }
    struct Pair { a: Arc<Hub>, b: Arc<Hub>, w: Arc<Way2>, home_a: crate::plat::tmp::TempDir, _home_b: crate::plat::tmp::TempDir, _roots: Vec<crate::plat::tmp::TempDir> }
    impl Pair {
        async fn new(tag: &str) -> Pair {
            let mut homes = vec![]; let mut roots = vec![];
            for s in ["a", "b"] {
                let (home, root) = (crate::plat::tmp::dir(&format!("tm-{tag}-{s}")), crate::plat::tmp::dir(&format!("tm-{tag}-{s}-root")));
                let mut log = vec![json!({"$":"ProjectCreated","id":"p1","title":"fixture","root":root.to_string_lossy(),"at":1})];
                if s == "a" { log.extend([json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Route it","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}), said("m1", "user", "route the board"), said("m2", "assistant", "routed")]) }
                std::fs::write(home.join("events.jsonl"), log.iter().map(|e| format!("{e}\n")).collect::<String>()).unwrap(); homes.push(home); roots.push(root);
            }
            let (a, b) = (hub_at(&homes[0]).await, hub_at(&homes[1]).await); crate::commands::start(b.clone());
            let w = Arc::new(Way2 { to: b.clone(), way: Mutex::new(Way::Good), mid: Mutex::new(vec![]), asked: Mutex::new(vec![]) }); a.set_far_router(Arc::new(Route(w.clone())));
            let _home_b = homes.pop().unwrap(); Pair { a, b, w, home_a: homes.pop().unwrap(), _home_b, _roots: roots }
        }
        fn way(&self, w: Way) { *self.w.way.lock().unwrap() = w }
        async fn press(&self, to: &str) -> Result<Value, Value> { move_local_thread(&self.a, "t1", to, &json!({})).await }
        /// the copies on the other machine, and how often its agent was given the thread
        async fn copies(&self) -> (usize, usize) {
            let n = self.b.model().await.threads.len(); let l = self.b.store.range(0, self.b.store.len()).unwrap();
            (n, l.iter().filter(|l| l.contains("\"TurnQueued\"") && l.contains("handoff:move:")).count())
        }
        fn log(&self) -> Vec<Value> { self.a.store.range(0, self.a.store.len()).unwrap().iter().map(|l| serde_json::from_str(l).unwrap()).collect() }
        fn settled(&self) -> usize { self.log().iter().filter(|e| e["$"] == "ThreadSettled").count() }
        fn told(&self) -> String { self.log().iter().rev().find(|e| e["kind"] == "handoff").map(|e| gs(e, "summary").to_string()).unwrap_or_default() }
        async fn open(&self) -> bool { moving(&self.a, "t1").await.is_some() }
        /// the machine it leaves ends and starts again
        async fn restart(&mut self) { self.a = hub_at(&self.home_a).await; self.a.set_far_router(Arc::new(Route(self.w.clone()))); }
    }
    fn said(id: &str, role: &str, text: &str) -> Value { json!({"$":"MessagePosted","thread":"t1","msg":id,"role":role,"text":text,"at":3}) }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_whose_answer_was_lost_is_finished_by_the_same_press_and_copied_once() {
        let mut p = Pair::new("lost").await; p.way(Way::AnswerLost);
        let e = p.press("L").await.unwrap_err(); assert_eq!(e["code"], "move.offline"); assert!(p.open().await); assert_eq!((p.copies().await, p.settled()), ((1, 1), 0));
        // also with a restart of this machine in between
        p.restart().await; p.way(Way::Good); assert!(p.open().await, "it is remembered");
        let r = p.press("L").await.unwrap(); assert_eq!((&r["state"], &r["deduped"], &r["stays"]), (&json!("moved"), &json!(true), &json!(false)));
        assert_eq!((p.copies().await, p.settled(), p.open().await), ((1, 1), 1, false)); assert!(p.told().starts_with("Moved to Desk"), "{}", p.told());
        let n = { let a = p.w.asked.lock().unwrap(); (a[0]["move_id"].clone(), a[1]["move_id"].clone()) }; assert_eq!(n.0, n.1, "one number");
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn two_presses_at_once_move_it_once() {
        let p = Pair::new("twice").await; let (x, y) = tokio::join!(p.press("L"), p.press("L"));
        assert_eq!(x.unwrap()["thread"], y.unwrap()["thread"]); assert_eq!((p.copies().await, p.settled()), ((1, 1), 1)); assert!(!p.told().contains("was stopped"));
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_thread_that_got_anything_since_the_press_stays_open_and_says_what_the_copy_is() {
        // the person writes, a wake-up starts a turn (also one that is over already), while the other machine has the request; or after an answer that was lost
        for (i, mid) in [vec![said("m3", "user", "wait")], vec![json!({"$":"TurnChanged","thread":"t1","state":"running","at":4})],
            vec![json!({"$":"TurnChanged","thread":"t1","state":"running","at":4}), json!({"$":"TurnChanged","thread":"t1","state":"completed","at":5})]].into_iter().enumerate() {
            for lost in [false, true] {
                let p = Pair::new(&format!("since-{i}-{lost}")).await; *p.w.mid.lock().unwrap() = mid.clone();
                if lost { p.way(Way::AnswerLost); p.press("L").await.unwrap_err(); p.way(Way::Good); }
                let r = p.press("L").await.unwrap(); assert_eq!((&r["state"], &r["stays"]), (&json!("moved"), &json!(true)), "{i} {lost}");
                assert_eq!((p.copies().await, p.settled(), p.open().await), ((1, 1), 0, false), "{i} {lost}");
                assert!(p.told().contains("Desk has a copy of this thread, from before what was added here since. This thread stays open"), "{}", p.told());
            }
        }
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn the_files_of_its_own_worktree_count_as_added() {
        let p = Pair::new("files").await; let wt = crate::plat::tmp::dir("tm-files-wt");
        for a in [&["init", "-q"][..], &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]] { assert!(git_out(&wt, a).await.unwrap().status.success()) }
        p.a.commit(&json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"w","env":"worktree","branch":"b","worktree":wt.to_string_lossy(),"provider":"claude","model":"","at":2})).await.unwrap();
        let was = mark_of(&p.a, "t2").await; assert_eq!(mark_of(&p.a, "t2").await, was);
        std::fs::write(wt.join("new.txt"), "a").unwrap(); let one = mark_of(&p.a, "t2").await; assert_ne!(one, was);
        std::fs::write(wt.join("new.txt"), "ab").unwrap(); assert_ne!(mark_of(&p.a, "t2").await, one, "a file changed again");
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_receiving_hub_that_ends_after_making_the_thread_goes_on_with_that_one() {
        for older in [false, true] {
            let p = Pair::new(&format!("cut-{older}")).await; CUT.lock().unwrap().push(format!("mv-cut-{older}"));
            move_local_thread(&p.a, "t1", "L", &json!({"move_id": format!("mv-cut-{older}")})).await.unwrap_err(); assert_eq!(p.copies().await, (1, 0), "made, and not told anything yet");
            // an older version does not write the number with the thread: a second one is made, as before
            if older { p.b.commit(&set_ev(begun_key("mv-cut-true"), "")).await.unwrap(); }
            let r = p.press("L").await.unwrap(); assert_eq!(r["stays"], false); assert_eq!((p.copies().await, p.settled(), p.open().await), ((if older { 2 } else { 1 }, 1), 1, false));
        }
    }
    /// The receiving hub ends after it made the thread and is put back to an older version: that one must not take the thread for a move that is finished.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_older_receiver_does_not_take_a_thread_just_made_for_a_finished_move() {
        let p = Pair::new("cut-legacy").await; CUT.lock().unwrap().push("mv-downgrade".into());
        move_local_thread(&p.a, "t1", "L", &json!({"move_id":"mv-downgrade"})).await.unwrap_err(); assert_eq!(p.copies().await, (1, 0));
        // all an older version looks at (0.17.5, serve_adopt)
        assert_eq!(p.b.setting(&adopted_setting_key("mv-downgrade")).await.unwrap_or_default(), ""); assert!(p.open().await); assert_eq!(p.settled(), 0);
        // this version goes on with it, and only then it is finished
        assert_eq!(p.press("L").await.unwrap()["stays"], false); assert_eq!((p.copies().await, p.settled()), ((1, 1), 1)); assert!(!p.b.setting(&adopted_setting_key("mv-downgrade")).await.unwrap_or_default().is_empty());
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removed_link_ends_the_move_that_went_there_and_the_next_one_is_free() {
        for held in [true, false] { // in the outbox still, or sent and not answered
            let p = Pair::new(&format!("removed-{held}")).await; p.way(if held { Way::Away } else { Way::AnswerLost }); p.press("L").await.unwrap_err();
            let m = moving(&p.a, "t1").await.unwrap(); let out = farsend::Outbox::open(None);
            if held { out.hold_m("t1", "L", "home.thread_adopt", gs(&m, "move_id"), json!({"mark":m["mark"]}), 1).unwrap(); }
            farsend::unlinked(&p.a, &out, "M", "Lap").await; assert!(p.open().await, "another machine's link");
            farsend::unlinked(&p.a, &out, "L", "Desk").await; assert!(out.items().is_empty() && !p.open().await); assert!(p.told().contains("was cancelled"), "{}", p.told()); assert_eq!(p.told().contains("a copy is there too"), !held);
            assert_eq!(p.log().iter().filter(|e| e["kind"] == "handoff" && gs(e, "summary").contains("was cancelled")).count(), 1, "said once");
            p.way(Way::Good); assert_eq!(p.press("M").await.unwrap()["state"], "moved");
        }
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_queued_message_edited_to_the_same_length_counts_as_added() {
        let p = Pair::new("edit-queued").await; p.a.commit(&json!({"$":"TurnQueued","thread":"t1","msg":"q1","text":"red","at":5})).await.unwrap();
        let pol = crate::statehost::start_unshared(p.a.clone()); for _ in 0..500 { if pol.booted() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
        let before = mark_of(&p.a, "t1").await.unwrap(); assert!(before.contains("q1:3"), "{before}"); assert_eq!(mark_of(&p.a, "t1").await.unwrap(), before);
        p.a.commit(&json!({"$":"QueueEdited","thread":"t1","msg":"q1","text":"tan","at":6})).await.unwrap();
        assert_eq!(pol.with_state(|st| st.queue.get("t1").unwrap().iter().any(|(_, x)| x == "tan")), Some(true)); assert_ne!(mark_of(&p.a, "t1").await.unwrap(), before);
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn while_one_machine_has_not_answered_it_goes_to_no_other_until_the_move_is_cancelled() {
        let p = Pair::new("other").await; p.way(Way::AnswerLost); p.press("L").await.unwrap_err();
        p.way(Way::Good); let e = p.press("M").await.unwrap_err(); assert_eq!(e["code"], "move.pending"); assert!(gs(&e, "error").contains("press Cancel the move to Desk"), "{e}"); assert_eq!(p.copies().await, (1, 1));
        let r = p.press("@cancel").await.unwrap(); assert_eq!(r["state"], "cancelled"); assert!(p.told().contains("If Desk had it already, a copy is there too"), "{}", p.told()); assert!(!p.open().await); assert_eq!(p.settled(), 0);
        assert_eq!(p.press("@cancel").await.unwrap_err()["code"], "move.none");
        // its answer comes after all: the thread here is left as it is
        let a = p.w.asked.lock().unwrap()[0].clone(); let id = gs(&a, "move_id").to_string();
        let held = farsend::Held { msg: id.clone(), thread: "t1".into(), link: "L".into(), p: a.clone(), since: 0, next: 0, tries: 0, state: String::new(), why: String::new(), fail_code: String::new(), m: "home.thread_adopt".into() };
        assert!(!wanted(&p.a, &held).await, "one still held for it is not sent");
        finalize_from_outbox(p.a.clone(), "t1".into(), "L".into(), id, a, serve_adopt(&p.b, "K", &held.p).await.to_string()).await;
        assert!(p.told().starts_with("Desk had this thread already when the move was cancelled"), "{}", p.told()); assert_eq!(p.settled(), 0);
        assert_eq!(p.press("M").await.unwrap()["state"], "moved"); assert_eq!(p.settled(), 1);
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_the_outbox_delivers_later_settles_only_a_thread_that_stood_still() {
        for (i, (add, mark)) in [(false, true), (true, true), (true, false)].into_iter().enumerate() {
            let p = Pair::new(&format!("late-{i}")).await; p.way(Way::Away); p.press("L").await.unwrap_err(); assert_eq!(p.copies().await, (0, 0));
            let m = moving(&p.a, "t1").await.unwrap(); let id = gs(&m, "move_id").to_string();
            let mut body = json!({"move_id": id, "mark": m["mark"], "to_machine": "Desk", "source_thread": "t1", "title": "Route it", "project_title": "fixture", "provider": "claude"});
            if !mark { body.as_object_mut().unwrap().remove("mark"); p.a.commit(&set_ev(moving_key("t1"), "")).await.unwrap(); } // held by an older version: as it was
            if add { p.a.commit(&said("m3", "user", "one more")).await.unwrap(); }
            let r = serve_adopt(&p.b, "K", &body).await; for _ in 0..2 { finalize_from_outbox(p.a.clone(), "t1".into(), "L".into(), id.clone(), body.clone(), r.to_string()).await; }
            assert_eq!((p.settled(), p.open().await), (if add && mark { 0 } else { 1 }, false), "{i}"); assert_eq!(p.log().iter().filter(|e| e["kind"] == "handoff").count(), 1, "said once");
        }
    }
    /// What a move did before it had a number: settled at every answer, except the answer that the copy was there already. Now: settled in the same cases when the
    /// thread stood still, and in that one too; never when anything was added, or when that cannot be told.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_thread_is_settled_only_where_nothing_was_added_and_that_is_known() {
        let run = json!({"$":"TurnChanged","thread":"t1","state":"running","at":4});
        // a turn that the Stop did not end by the time the copy was made (no agent answers the Stop here), ended or not when the answer comes
        for ends in [false, true] {
            let p = Pair::new(&format!("turn-{ends}")).await; p.a.commit(&run).await.unwrap(); if ends { *p.w.mid.lock().unwrap() = vec![json!({"$":"TurnChanged","thread":"t1","state":"interrupted","at":5})] }
            let r = p.press("L").await.unwrap(); assert_eq!((&r["stays"], p.settled(), p.open().await), (&json!(true), 0, false));
            let t = p.told(); assert!(t.starts_with("Desk has a copy of this thread, made before the turn that ran here had stopped. This thread stays open") && !t.contains("added here since") && !t.contains("was stopped for"), "{t}");
        }
        // files that cannot be read: said so
        let p = Pair::new("unsure").await; let m = json!({"move_id":"mv-u","link":"L","name":"Desk","at":1,"first":"","first_unsure":"files","mark":"","unsure":"files","stopped":false});
        p.a.commit(&set_ev(moving_key("t1"), &m.to_string())).await.unwrap();
        assert!(finalize_source_thread(&p.a, "t1", "L", "Desk", "r1", "mv-u", "", "", "", false, false, false).await); assert!(p.told().contains("could not be checked, so this thread stays open"), "{}", p.told()); assert_eq!(p.settled(), 0);
    }
    /// The way out of a move nobody answers: after a restart, for a machine that never comes back, and for one that is linked here no longer.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_nobody_answers_never_holds_the_thread_for_good() {
        let mut p = Pair::new("gone").await; p.way(Way::Away); p.press("L").await.unwrap_err(); p.restart().await; assert!(p.open().await); assert_eq!(p.press("M").await.unwrap_err()["code"], "move.pending");
        assert_eq!(p.press("@cancel").await.unwrap()["state"], "cancelled"); p.way(Way::Good); assert_eq!(p.press("M").await.unwrap()["state"], "moved");
        // the link is removed: Cancel works, and so does another machine without it
        for cancel in [true, false] {
            let mut p = Pair::new(&format!("unlinked-{cancel}")).await; let m = json!({"move_id":"mv-x","link":"X","name":"Old","at":1,"first":"a","mark":"a","stopped":false}); p.a.commit(&set_ev(moving_key("t1"), &m.to_string())).await.unwrap(); p.restart().await;
            if cancel { assert_eq!(p.press("@cancel").await.unwrap()["state"], "cancelled"); assert!(p.told().contains("The move to Old is cancelled")); }
            let r = p.press("M").await.unwrap(); assert_eq!((&r["state"], &r["stays"]), (&json!("moved"), &json!(false))); assert_ne!(r["move_id"], "mv-x"); assert!(!p.open().await);
        }
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_that_says_no_leaves_nothing_open() {
        let p = Pair::new("no").await; p.b.commit(&json!({"$":"ProjectRemoved","id":"p1","at":9})).await.unwrap();
        assert_eq!(p.press("L").await.unwrap_err()["code"], "move.no_project"); assert!(!p.open().await); assert_eq!((p.copies().await, p.settled()), ((0, 0), 0));
    }
}
