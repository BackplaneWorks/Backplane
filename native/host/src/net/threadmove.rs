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
        .args(["diff", "--binary", "HEAD"]).current_dir(root)
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .kill_on_drop(true).spawn().ok()?;
    let mut bytes = Vec::new();
    child.stdout.take()?.take(MAX_PATCH_BYTES as u64 + 1).read_to_end(&mut bytes).await.ok()?;
    if bytes.len() > MAX_PATCH_BYTES || !child.wait().await.ok()?.success() { return None }
    Some(bytes)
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

    let status_out = git_out(root, &["status", "--porcelain"])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut untracked = Vec::new();
    for line in status_out.lines() {
        if let Some(p) = line.strip_prefix("?? ") {
            let p = p.trim();
            if !p.is_empty() && untracked.len() < 32 {
                untracked.push(p.to_string());
            }
        }
    }

    let diff_bytes = match small_binary_patch(root).await {
        Some(bytes) => bytes,
        None => git_out(root, &["diff", "HEAD"]).await
            .filter(|o| o.status.success()).map(|o| o.stdout).unwrap_or_default(),
    };
    let dirty = !diff_bytes.is_empty() || !status_out.trim().is_empty();
    let (patch, truncated) = if diff_bytes.len() > MAX_PATCH_BYTES {
        let s = String::from_utf8_lossy(&diff_bytes[..MAX_PATCH_BYTES]).into_owned();
        (s, true)
    } else {
        (String::from_utf8_lossy(&diff_bytes).into_owned(), false)
    };

    GitSnapshot {
        is_git: true,
        branch,
        base_sha,
        dirty,
        patch,
        truncated,
        untracked,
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
    if !snap.dirty || snap.patch.is_empty() {
        return PatchOutcome::Clean;
    }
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

    // Dry-run check with `git apply --check`.
    use tokio::io::AsyncWriteExt;
    let run_apply = |check_only: bool| async move {
        let mut cmd = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git");
        cmd.arg("apply");
        if check_only {
            cmd.arg("--check");
        }
        cmd.current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().ok()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(snap.patch.as_bytes()).await;
            drop(stdin);
        }
        child.wait_with_output().await.ok()
    };

    match run_apply(true).await {
        Some(o) if o.status.success() => {}
        _ => return save_patch("patch does not apply cleanly to destination HEAD"),
    }

    match run_apply(false).await {
        Some(o) if o.status.success() => PatchOutcome::Applied {
            branch: snap.branch.clone(),
        },
        _ => save_patch("git apply failed"),
    }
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
    if let Some(prev) = hub.setting(&adopted_setting_key(&move_id)).await {
        if let Ok(v) = serde_json::from_str::<Value>(&prev) {
            if let Some(tid) = v["thread"].as_str().filter(|s| !s.is_empty()) {
                return json!({
                    "ok": true,
                    "thread": tid,
                    "project": v["project"],
                    "git_status": v["git_status"],
                    "patch_path": v["patch_path"],
                    "deduped": true,
                });
            }
        }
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

    let resolved = crate::statehost::policies()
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
        .flatten();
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
    let new_tid = {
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
                .commit(&json!({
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
                }))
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
    let patch_outcome = apply_or_save_patch(&dest_root, &hub.cfg.home, &new_tid, &git_snap).await;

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
    let summary = gs(p, "summary").to_string();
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
        capture_git(&thread_root).await
    } else {
        GitSnapshot::default()
    };

    let move_id = {
        let m = gs(p, "move_id").trim();
        if m.is_empty() { fresh_move_id() } else { m.to_string() }
    };
    let note = gs(p, "note").to_string();
    let continue_turn = p["continue_turn"] == true;
    let keep_open = p["keep_open"] == true;
    let queue_if_away = p["queue_if_away"] == true;

    let adopt_payload = json!({
        "move_id": move_id,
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
            if !deduped {
                finalize_source_thread(
                    hub,
                    tid,
                    &link_b,
                    &name_b,
                    &remote_tid,
                    &move_id,
                    &git_status,
                    &patch_path,
                    keep_open,
                )
                .await;
            }
            return Ok(json!({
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
        return Err(reply);
    }

    if crate::net::rpc::unavailable(code) {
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
            "error": format!("{name_b} is offline. Your thread stays safe here; retry when {name_b} is back.")
        }));
    }

    Err(json!({
        "ok": false,
        "code": "move.failed",
        "error": format!("{name_b} refused the move (HTTP {code}): {}", body.chars().take(160).collect::<String>())
    }))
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
    keep_open: bool,
) {
    if tid.is_empty() || remote_tid.is_empty() {
        return;
    }
    let far_tid = far::id(link_b, remote_tid);
    let at = now_s();
    let act_id = format!("mv{at}-{}-out", MOVE_SEQ.fetch_add(1, Ordering::Relaxed));
    let suffix = match git_status {
        "applied" => " (patch applied)",
        "saved_patch" => " (patch saved)",
        _ => "",
    };
    let mut evs = vec![
        json!({
            "$": "ActivityLogged",
            "thread": tid,
            "act": act_id,
            "tone": "info",
            "kind": "handoff",
            "summary": format!("Moved to {name_b}{suffix} — [Continue on {name_b}](backplane://thread/{far_tid})"),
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
                "at": at,
            }).to_string(),
            "at": at,
        }),
    ];
    if !keep_open {
        evs.push(json!({"$": "ThreadSettled", "id": tid, "at": at}));
    }
    let _ = hub.commit_many(&evs).await;
    hub.bump_views();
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
        keep_open,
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
}
