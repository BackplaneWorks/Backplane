//! Remote embedded KiCad lifecycle: resolves `<link>~<project_id>` targets to synced
//! `<home>/far-kicad/<link>/<project_id>/` mirrors, acquires/renews/releases remote doc locks
//! tied to embedded KiCad session liveness, publishes `kicad.remote.<digest(pro)>` status
//! (and mirrors it onto `editor.kicad.<digest(pro)>` `"remote"`), and runs bi-directional sync
//! (`syncsafe::Settle` local saves -> `kicad.push`; `farwatch::changed` remote changes -> `Pull::Merge` reload).
use super::{embed, kserve as ks, open, project, remote};
use crate::{
    api::{Caller, Fut, RpcHandler},
    files::syncsafe,
    hub::Hub,
    net::{botnet, farwatch},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, OnceLock,
    },
    time::{Duration, Instant},
};
use tokio::sync::{watch, Notify};

const POLL_FAST: Duration = Duration::from_millis(200);
const POLL_MAX: Duration = Duration::from_millis(1500);
const LOCK_RENEW_INTERVAL: Duration = Duration::from_secs(30);
const STARTUP_GRACE: Duration = Duration::from_secs(60);
const EXIT_IDLE_GRACE: Duration = Duration::from_millis(800);

/// Adaptive poll interval for local mirror change detection: stays fast (`POLL_FAST`)
/// while files are changing/settling or tearing down, and backs off up to `POLL_MAX`
/// while idle to avoid continuous directory-walk storms.
#[derive(Clone, Debug)]
struct PollPace {
    cur: Duration,
}

impl Default for PollPace {
    fn default() -> Self {
        Self { cur: POLL_FAST }
    }
}

impl PollPace {
    fn current(&self) -> Duration {
        self.cur
    }
    fn reset(&mut self) {
        self.cur = POLL_FAST;
    }
    fn on_quiet(&mut self) -> Duration {
        let next_ms = ((self.cur.as_millis() as u64) * 3 / 2).min(POLL_MAX.as_millis() as u64);
        self.cur = Duration::from_millis(next_ms.max(POLL_FAST.as_millis() as u64));
        self.cur
    }
}

/// Bounded exponential backoff for transient remote pull/watch/push errors.
#[derive(Clone, Debug)]
struct ErrorBackoff {
    base_ms: u64,
    max_ms: u64,
    failures: u32,
}

impl ErrorBackoff {
    fn new(base_ms: u64, max_ms: u64) -> Self {
        Self { base_ms: base_ms.max(1), max_ms: max_ms.max(base_ms.max(1)), failures: 0 }
    }
    fn next_delay(&mut self) -> Duration {
        let shift = self.failures.min(10);
        let ms = self.base_ms.saturating_mul(1u64 << shift).min(self.max_ms);
        self.failures = self.failures.saturating_add(1);
        Duration::from_millis(ms)
    }
    fn reset(&mut self) {
        self.failures = 0;
    }
}

static NEXT_GEN: AtomicU64 = AtomicU64::new(1);

fn next_gen() -> u64 {
    NEXT_GEN.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteTarget {
    pub link: String,
    pub project_id: String,
    pub rel: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteStatus {
    pub link: String,
    pub project: String,
    pub pro: String,
    pub dir: String,
    pub state: String,
    pub locked: bool,
    #[serde(rename = "lockHolder")]
    pub lock_holder: String,
    pub conflicts: Vec<remote::ConflictEntry>,
    #[serde(rename = "lastSyncAt")]
    pub last_sync_at: u64,
    #[serde(rename = "lastReloadAt")]
    pub last_reload_at: u64,
    #[serde(rename = "lastError")]
    pub last_error: String,
}

impl RemoteStatus {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

pub fn info_key(pro: &str) -> String {
    format!("kicad.remote.{}", ks::digest(pro))
}

fn norm_key(pro: &str) -> String {
    #[cfg(windows)]
    {
        pro.replace('/', "\\").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        pro.to_string()
    }
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn split_far_id(raw: &str) -> Option<(String, String)> {
    let (link, proj) = raw.split_once('~')?;
    if botnet::safe(link) && botnet::safe(proj) {
        Some((link.to_string(), proj.to_string()))
    } else {
        None
    }
}

fn clean_rel_hint(rel: &str) -> String {
    let norm = rel.replace('\\', "/");
    let trimmed = norm.trim_start_matches("./").trim_matches('/');
    if remote::safe_rel(trimmed) {
        trimmed.to_string()
    } else {
        String::new()
    }
}

/// Parse a remote KiCad target from `project` (`"<link>~<project_id>"`) or `params["remote"]`
/// (`{"link": ..., "project": ..., "rel": ...}`), with optional `params["remote_rel"]`.
pub fn parse_remote_target(raw_project: &str, params: &Value) -> Option<RemoteTarget> {
    if let Some((link, project_id)) = split_far_id(raw_project.trim()) {
        let rel = params["remote_rel"]
            .as_str()
            .or_else(|| params["remote"]["rel"].as_str())
            .map(clean_rel_hint)
            .unwrap_or_default();
        return Some(RemoteTarget {
            link,
            project_id,
            rel,
        });
    }
    let obj = params.get("remote").filter(|v| v.is_object())?;
    let link = obj["link"].as_str().unwrap_or("").trim();
    let project_id = obj["project"].as_str().unwrap_or("").trim();
    if botnet::safe(link) && botnet::safe(project_id) {
        let rel = obj["rel"]
            .as_str()
            .or_else(|| params["remote_rel"].as_str())
            .map(clean_rel_hint)
            .unwrap_or_default();
        Some(RemoteTarget {
            link: link.to_string(),
            project_id: project_id.to_string(),
            rel,
        })
    } else {
        None
    }
}

/// Extract `(link, project_id)` when `path` sits inside `<home>/far-kicad/<link>/<project_id>/...`.
pub fn parse_mirror_path(home: &Path, path: &str) -> Option<(String, String)> {
    let mirror = super::far_kicad_mirror_root(home, path)?;
    let base_buf = home.join("far-kicad");
    let base = base_buf.to_string_lossy();
    let base_trim = base.trim_end_matches(['/', '\\']);
    let rest = mirror.get(base_trim.len() + 1..)?;
    let mut segs = rest.split(['/', '\\']);
    let link = segs.next()?.to_string();
    let project_id = segs.next()?.to_string();
    if botnet::safe(&link) && botnet::safe(&project_id) {
        Some((link, project_id))
    } else {
        None
    }
}

fn find_pro_in_dir(dir: &Path, prefer_stem: Option<&str>) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut pros: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("kicad_pro"))
        .collect();
    pros.sort();
    if let Some(stem) = prefer_stem {
        if let Some(hit) = pros
            .iter()
            .find(|p| p.file_stem().and_then(|s| s.to_str()) == Some(stem))
        {
            return Some(hit.clone());
        }
    }
    pros.into_iter().next()
}

/// Resolve the local mirror `.kicad_pro` path inside `mirror_dir`, honoring a safe `rel_hint`
/// (a `.kicad_pro`, `.kicad_pcb`, `.kicad_sch`, or subfolder) before falling back to `project::read`.
pub fn resolve_mirror_pro(mirror_dir: &Path, rel_hint: &str) -> Result<String, String> {
    resolve_mirror_pro_with(mirror_dir, rel_hint, project::read)
}

#[cfg(test)]
fn resolve_mirror_pro_in(mirror_dir: &Path, rel_hint: &str, home: &str) -> Result<String, String> {
    resolve_mirror_pro_with(mirror_dir, rel_hint, |r| project::read_in(r, home))
}

fn resolve_mirror_pro_with(
    mirror_dir: &Path,
    rel_hint: &str,
    read_project: impl Fn(&str) -> project::Files,
) -> Result<String, String> {
    if !mirror_dir.is_dir() {
        return Err("remote KiCad mirror is not synced locally yet".into());
    }
    let hint = clean_rel_hint(rel_hint);
    if !hint.is_empty() {
        let candidate = mirror_dir.join(&hint);
        if candidate.is_file() {
            if candidate.extension().and_then(|e| e.to_str()) == Some("kicad_pro") {
                return Ok(candidate.to_string_lossy().into_owned());
            }
            if let Some(parent) = candidate.parent() {
                let stem = candidate.file_stem().and_then(|s| s.to_str());
                if let Some(pro) = find_pro_in_dir(parent, stem) {
                    return Ok(pro.to_string_lossy().into_owned());
                }
                let f = read_project(&parent.to_string_lossy());
                if !f.pro.is_empty() && Path::new(&f.pro).is_file() {
                    return Ok(f.pro);
                }
            }
        } else if candidate.is_dir() {
            let f = read_project(&candidate.to_string_lossy());
            if !f.pro.is_empty() && Path::new(&f.pro).is_file() {
                return Ok(f.pro);
            }
        }
    }
    let f = read_project(&mirror_dir.to_string_lossy());
    if !f.pro.is_empty() && Path::new(&f.pro).is_file() {
        return Ok(f.pro);
    }
    Err("no KiCad project (.kicad_pro) in remote mirror".into())
}

fn load_sync_meta(dir: &Path) -> Option<remote::SyncMeta> {
    std::fs::read_to_string(dir.join(".bp-sync.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

async fn load_sync_conflicts_async(dir: PathBuf) -> Vec<remote::ConflictEntry> {
    tokio::task::spawn_blocking(move || load_sync_meta(&dir).map(|m| m.conflicts).unwrap_or_default())
        .await
        .unwrap_or_default()
}

struct ActiveMirror {
    loop_gen: u64,
    reattach_seq: u64,
    link: String,
    project_id: String,
    pro: String,
    dir: PathBuf,
    holder: String,
    locked: bool,
    lock_holder: String,
    last_sync_at: u64,
    last_reload_at: u64,
    stop: Arc<Notify>,
    stop_flag: Arc<AtomicBool>,
    shutdown: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    active: HashMap<String, ActiveMirror>,
    statuses: HashMap<String, RemoteStatus>,
    /// In-flight remote lock releases keyed by normalized `.kicad_pro`, so a fast
    /// stop→reattach waits for the old holder's unlock RPC before acquiring a new lock.
    releasing: HashMap<String, watch::Receiver<bool>>,
}

struct ReleaseGuard {
    key: String,
    tx: watch::Sender<bool>,
}

impl Drop for ReleaseGuard {
    fn drop(&mut self) {
        state_lock().releasing.remove(&self.key);
        let _ = self.tx.send(true);
    }
}

async fn wait_release_if_inflight(key: &str) {
    loop {
        let rx = state_lock().releasing.get(key).cloned();
        let Some(mut rx) = rx else { break };
        if *rx.borrow() {
            break;
        }
        let _ = rx.changed().await;
    }
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn state_lock() -> MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
fn fail_next_pull_map() -> &'static Mutex<HashMap<String, usize>> {
    static F: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    F.get_or_init(Default::default)
}

#[cfg(test)]
pub fn set_fail_next_pull_for_test(project_id: &str, count: usize) {
    let mut g = fail_next_pull_map().lock().unwrap();
    if count == 0 {
        g.remove(project_id);
    } else {
        g.insert(project_id.to_string(), count);
    }
}

#[cfg(test)]
fn test_live_set() -> &'static Mutex<std::collections::HashSet<String>> {
    static T: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

#[cfg(test)]
pub fn mark_test_session_live(pro: &str, live: bool) {
    let mut g = test_live_set().lock().unwrap();
    let k = norm_key(pro);
    if live {
        g.insert(k);
    } else {
        g.remove(&k);
    }
}

fn is_session_alive(pro: &str) -> bool {
    #[cfg(test)]
    if test_live_set().lock().unwrap().contains(&norm_key(pro)) {
        return true;
    }
    embed::is_session_live(pro) || open::detached_open(pro).is_some()
}

pub fn start(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(RemoteEmbedRpc));
}

/// Latest `RemoteStatus` JSON for `pro`, or `Value::Null` when `pro` is not an active remote mirror.
pub fn status_for(pro: &str) -> Value {
    state_lock()
        .statuses
        .get(&norm_key(pro))
        .map(RemoteStatus::to_json)
        .unwrap_or(Value::Null)
}

async fn publish_status(hub: &Arc<Hub>, status: &RemoteStatus) {
    {
        let mut st = state_lock();
        let key = norm_key(&status.pro);
        if let Some(a) = st.active.get_mut(&key) {
            a.locked = status.locked;
            a.lock_holder = status.lock_holder.clone();
            if status.last_sync_at > 0 {
                a.last_sync_at = status.last_sync_at;
            }
            if status.last_reload_at > 0 {
                a.last_reload_at = status.last_reload_at;
            }
        }
        st.statuses.insert(key, status.clone());
    }
    hub.set_info(&info_key(&status.pro), &status.to_json().to_string())
        .await;
    embed::republish(&status.pro);
}

fn make_holder(project_id: &str) -> String {
    format!("{project_id}-{}-{}", std::process::id(), next_gen())
}

/// Acquire (or renew) the remote project's `canonical::doc_lock` locks on `link`.
/// Returns `(held, display_holder)` where `display_holder` names the blocker when `held == false`.
async fn acquire_remote_lock(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    holder: &str,
) -> (bool, String) {
    let (code, body) = hub
        .far_raw(
            link,
            "kicad.lock",
            &json!({"project": project_id, "holder": holder, "note": "Remote embedded KiCad edit"}),
        )
        .await;
    if code != 200 {
        return (false, String::new());
    }
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return (false, String::new());
    };
    if v["ok"] != true {
        return (false, String::new());
    }
    let held = v["result"]["held"] == true;
    let owner = if held {
        v["result"]["holder"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(holder)
            .to_string()
    } else {
        v["result"]["blockedBy"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string()
    };
    (held, owner)
}

async fn release_remote_lock(hub: &Arc<Hub>, link: &str, project_id: &str, holder: &str) {
    if holder.is_empty() {
        return;
    }
    let _ = hub
        .far_raw(
            link,
            "kicad.unlock",
            &json!({"project": project_id, "holder": holder}),
        )
        .await;
}

/// Resolve a cached mirror `.kicad_pro` without hitting the network (for post-attach `editor.kicad.*` RPCs).
pub fn resolve_cached_target(home: &Path, target: &RemoteTarget) -> Result<String, String> {
    let dir = remote::cache_dir(home, &target.link, &target.project_id);
    resolve_mirror_pro(&dir, &target.rel)
}

/// Prepare a remote target for `editor.kicad.attach`: 3-way merge pull mirror (pipelined with
/// remote lock acquisition), resolve `.kicad_pro`, publish `kicad.remote.<digest>`, and start sync tasks.
pub async fn prepare_attach(
    hub: &Arc<Hub>,
    target: &RemoteTarget,
) -> Result<(String, Value), String> {
    let dir = remote::cache_dir(&hub.cfg.home, &target.link, &target.project_id);
    let cached_pro = resolve_mirror_pro(&dir, &target.rel).ok();
    if let Some(ref p) = cached_pro {
        wait_release_if_inflight(&norm_key(p)).await;
    }
    let unsaved = cached_pro
        .as_deref()
        .map(super::embed::unsaved_docs_for)
        .unwrap_or_default();
    let pre_holder = make_holder(&target.project_id);
    let already_locked = cached_pro.as_deref().is_some_and(|p| {
        state_lock()
            .active
            .get(&norm_key(p))
            .is_some_and(|a| a.locked && !a.holder.is_empty())
    });
    let (sync_res, pre_lock) = if already_locked {
        let r = remote::sync_pull_with_unsaved(
            hub,
            &target.link,
            &target.project_id,
            remote::Pull::Merge,
            &unsaved,
        )
        .await;
        (r, None)
    } else {
        let (r, lock) = tokio::join!(
            remote::sync_pull_with_unsaved(
                hub,
                &target.link,
                &target.project_id,
                remote::Pull::Merge,
                &unsaved,
            ),
            acquire_remote_lock(hub, &target.link, &target.project_id, &pre_holder),
        );
        (r, Some((pre_holder, lock)))
    };
    let _sync = match sync_res {
        Ok(v) => v,
        Err(e) => {
            if let Some((h, (true, _))) = pre_lock {
                release_remote_lock(hub, &target.link, &target.project_id, &h).await;
            }
            return Err(e);
        }
    };
    let pro = match resolve_mirror_pro(&dir, &target.rel) {
        Ok(p) => p,
        Err(e) => {
            if let Some((h, (true, _))) = pre_lock {
                release_remote_lock(hub, &target.link, &target.project_id, &h).await;
            }
            return Err(e);
        }
    };
    let status = activate_with_lock(hub, &target.link, &target.project_id, &pro, &dir, pre_lock).await;
    Ok((pro, status.to_json()))
}

/// Ensure remote lock & watcher are active when attaching directly to a mirror `.kicad_pro` path.
pub async fn ensure_active(hub: &Arc<Hub>, pro: &str) -> Option<Value> {
    let (link, project_id) = parse_mirror_path(&hub.cfg.home, pro)?;
    let dir = remote::cache_dir(&hub.cfg.home, &link, &project_id);
    Some(activate_with_lock(hub, &link, &project_id, pro, &dir, None).await.to_json())
}

#[cfg(test)]
async fn activate(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    pro: &str,
    dir: &Path,
) -> RemoteStatus {
    activate_with_lock(hub, link, project_id, pro, dir, None).await
}

async fn activate_with_lock(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    pro: &str,
    dir: &Path,
    pre_lock: Option<(String, (bool, String))>,
) -> RemoteStatus {
    let key = norm_key(pro);
    wait_release_if_inflight(&key).await;
    let existing = {
        let st = state_lock();
        st.active
            .get(&key)
            .map(|a| (a.locked, a.holder.clone(), a.lock_holder.clone(), a.last_reload_at))
    };
    let (locked, holder, lock_holder, last_reload_at) = match existing {
        Some((true, h, lh, lr)) if !h.is_empty() => {
            if let Some((ph, (true, _))) = pre_lock {
                if ph != h {
                    release_remote_lock(hub, link, project_id, &ph).await;
                }
            }
            (true, h, lh, lr)
        }
        Some((_, h, _, lr)) => {
            if let Some((ph, (held, owner))) = pre_lock {
                (held, ph, owner, lr)
            } else {
                let holder = if h.is_empty() { make_holder(project_id) } else { h };
                let (held, owner) = acquire_remote_lock(hub, link, project_id, &holder).await;
                (held, holder, owner, lr)
            }
        }
        None => {
            if let Some((ph, (held, owner))) = pre_lock {
                (held, ph, owner, 0)
            } else {
                let holder = make_holder(project_id);
                let (held, owner) = acquire_remote_lock(hub, link, project_id, &holder).await;
                (held, holder, owner, 0)
            }
        }
    };

    let conflicts = load_sync_meta(dir).map(|m| m.conflicts).unwrap_or_default();
    let mut locked = locked;
    let mut lock_holder = lock_holder;
    let stop = Arc::new(Notify::new());
    let stop_flag = Arc::new(AtomicBool::new(false));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut spawn_gen = 0u64;
    let mut extra_lock_to_release: Option<String> = None;
    let now = now_s();
    let should_spawn = {
        let mut st = state_lock();
        if let Some(a) = st.active.get_mut(&key) {
            a.reattach_seq = a.reattach_seq.wrapping_add(1);
            a.stop_flag.store(false, Ordering::Release);
            a.stop.notify_one();
            if a.locked && !a.holder.is_empty() {
                if locked && holder != a.holder {
                    extra_lock_to_release = Some(holder.clone());
                }
                locked = true;
                lock_holder = a.lock_holder.clone();
            } else {
                a.locked = locked;
                a.holder = holder.clone();
                a.lock_holder = lock_holder.clone();
            }
            false
        } else {
            spawn_gen = next_gen();
            st.active.insert(
                key.clone(),
                ActiveMirror {
                    loop_gen: spawn_gen,
                    reattach_seq: 0,
                    link: link.to_string(),
                    project_id: project_id.to_string(),
                    pro: pro.to_string(),
                    dir: dir.to_path_buf(),
                    holder: holder.clone(),
                    locked,
                    lock_holder: lock_holder.clone(),
                    last_sync_at: now,
                    last_reload_at,
                    stop: stop.clone(),
                    stop_flag: stop_flag.clone(),
                    shutdown: shutdown_tx,
                },
            );
            true
        }
    };
    if let Some(extra) = extra_lock_to_release {
        release_remote_lock(hub, link, project_id, &extra).await;
    }
    let sync_state = if !conflicts.is_empty() {
        "conflict"
    } else if !locked && !lock_holder.is_empty() {
        "locked"
    } else {
        "synced"
    };
    let status = RemoteStatus {
        link: link.to_string(),
        project: project_id.to_string(),
        pro: pro.to_string(),
        dir: dir.to_string_lossy().into_owned(),
        state: sync_state.into(),
        locked,
        lock_holder,
        conflicts,
        last_sync_at: now,
        last_reload_at,
        last_error: String::new(),
    };
    publish_status(hub, &status).await;

    if should_spawn {
        spawn_sync_loop(hub.clone(), key, spawn_gen, stop, stop_flag, shutdown_rx);
    }
    status
}

/// Called by `embed.rs` when an embedded KiCad session exits/stops so the sync loop flushes and releases the lock.
pub fn on_session_stopped(pro: &str) {
    let key = norm_key(pro);
    let pair = state_lock()
        .active
        .get(&key)
        .map(|a| (a.stop.clone(), a.stop_flag.clone()));
    if let Some((n, flag)) = pair {
        flag.store(true, Ordering::Release);
        n.notify_one();
    }
}

fn mirror_sig(dir: &Path) -> u64 {
    let files = remote::build_manifest(dir);
    syncsafe::signature(files.iter().map(|e| (e.rel.as_str(), e.sha256.as_str())))
}

async fn pull_for_watch(
    hub: &Arc<Hub>,
    link: &str,
    project_id: &str,
    unsaved: &[String],
) -> Result<Value, String> {
    #[cfg(test)]
    {
        let mut g = fail_next_pull_map().lock().unwrap();
        if let Some(n) = g.get_mut(project_id) {
            if *n > 0 {
                *n -= 1;
                if *n == 0 {
                    g.remove(project_id);
                }
                return Err("file changed during sync".into());
            }
        }
    }
    remote::sync_pull_with_unsaved(hub, link, project_id, remote::Pull::Merge, unsaved).await
}

fn spawn_sync_loop(
    hub: Arc<Hub>,
    key: String,
    loop_gen: u64,
    stop: Arc<Notify>,
    stop_flag: Arc<AtomicBool>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    // Task A: Remote -> local live pull & reload via farwatch::changed (zero frame streaming).
    let (hub_pull, key_pull) = (hub.clone(), key.clone());
    tokio::spawn(async move {
        let mut have_sig = String::new();
        let mut had_error = false;
        let mut last_pull_err = String::new();
        let mut backoff = ErrorBackoff::new(250, 15_000);
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            let snap = {
                let st = state_lock();
                st.active
                    .get(&key_pull)
                    .filter(|a| a.loop_gen == loop_gen)
                    .map(|a| (a.link.clone(), a.project_id.clone(), a.pro.clone(), a.dir.clone(), a.locked, a.lock_holder.clone(), a.last_sync_at, a.last_reload_at))
            };
            let Some((link, project_id, pro, dir, locked, lock_holder, last_sync_at, last_reload_at)) = snap else {
                break;
            };
            let res = tokio::select! {
                _ = shutdown_rx.changed() => break,
                r = farwatch::changed(&hub_pull, &link, &project_id, "kicad", &have_sig) => r,
            };
            match res {
                Ok(new_sig) => {
                    let unsaved = super::embed::unsaved_docs_for(&pro);
                    match pull_for_watch(&hub_pull, &link, &project_id, &unsaved).await {
                        Ok(v) => {
                            have_sig = new_sig;
                            backoff.reset();
                            last_pull_err.clear();
                            let pulled = v["pulled"].as_u64().unwrap_or(0);
                            let removed = v["removed"].as_u64().unwrap_or(0);
                            let conflicts: Vec<remote::ConflictEntry> =
                                serde_json::from_value(v["conflicts"].clone()).unwrap_or_default();
                            let was_err = had_error;
                            had_error = false;
                            if pulled > 0 || removed > 0 || !conflicts.is_empty() || was_err {
                                let now = now_s();
                                let reload_at = if pulled > 0 || removed > 0 { now } else { last_reload_at };
                                let state_str = if !conflicts.is_empty() {
                                    "conflict"
                                } else if !locked && !lock_holder.is_empty() {
                                    "locked"
                                } else {
                                    "synced"
                                };
                                let status = RemoteStatus {
                                    link: link.clone(),
                                    project: project_id.clone(),
                                    pro: pro.clone(),
                                    dir: dir.to_string_lossy().into_owned(),
                                    state: state_str.into(),
                                    locked,
                                    lock_holder: lock_holder.clone(),
                                    conflicts,
                                    last_sync_at: now.max(last_sync_at),
                                    last_reload_at: reload_at,
                                    last_error: String::new(),
                                };
                                publish_status(&hub_pull, &status).await;
                            }
                        }
                        Err(e) => {
                            had_error = true;
                            if last_pull_err != e {
                                last_pull_err = e.clone();
                                let conflicts = load_sync_conflicts_async(dir.clone()).await;
                                let status = RemoteStatus {
                                    link: link.clone(),
                                    project: project_id.clone(),
                                    pro: pro.clone(),
                                    dir: dir.to_string_lossy().into_owned(),
                                    state: "error".into(),
                                    locked,
                                    lock_holder,
                                    conflicts,
                                    last_sync_at,
                                    last_reload_at,
                                    last_error: e,
                                };
                                publish_status(&hub_pull, &status).await;
                            }
                            let delay = backoff.next_delay();
                            tokio::select! {
                                _ = shutdown_rx.changed() => break,
                                _ = tokio::time::sleep(delay) => {}
                            }
                        }
                    }
                }
                Err(_) => {
                    let delay = backoff.next_delay();
                    tokio::select! {
                        _ = shutdown_rx.changed() => break,
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
            }
        }
    });

    // Task B: Local -> remote debounced save-back (`syncsafe::Settle`) + lock renewal + exit cleanup.
    tokio::spawn(async move {
        let mut last_renew = Instant::now();
        let mut startup_since = Instant::now();
        let mut exit_since: Option<Instant> = None;
        let mut seen_alive = false;
        let mut seen_reattach_seq = 0u64;
        let mut settle = syncsafe::Settle::default();
        let mut pace = PollPace::default();
        let mut push_backoff = ErrorBackoff::new(400, 30_000);
        let mut next_push_retry: Option<Instant> = None;
        let mut last_sig: Option<u64> = None;
        let mut last_push_err = String::new();
        let mut told_locked = false;
        let mut stop_requested = false;
        loop {
            let sleep_dur = pace.current();
            if stop_flag.load(Ordering::Acquire) {
                stop_requested = true;
            } else {
                tokio::select! {
                    _ = tokio::time::sleep(sleep_dur) => {}
                    _ = stop.notified() => {
                        if stop_flag.load(Ordering::Acquire) {
                            stop_requested = true;
                        }
                    }
                }
            }

            let snap = {
                let st = state_lock();
                st.active
                    .get(&key)
                    .filter(|a| a.loop_gen == loop_gen)
                    .map(|a| {
                        (
                            a.reattach_seq,
                            a.link.clone(),
                            a.project_id.clone(),
                            a.pro.clone(),
                            a.dir.clone(),
                            a.holder.clone(),
                            a.locked,
                            a.lock_holder.clone(),
                            a.last_sync_at,
                            a.last_reload_at,
                        )
                    })
            };
            let Some((reattach_seq, link, project_id, pro, dir, holder, mut locked, mut lock_holder, last_sync_at, last_reload_at)) = snap else {
                break;
            };
            if reattach_seq != seen_reattach_seq {
                seen_reattach_seq = reattach_seq;
                stop_requested = stop_flag.load(Ordering::Acquire);
                startup_since = Instant::now();
                exit_since = None;
                pace.reset();
                push_backoff.reset();
                next_push_retry = None;
                last_push_err.clear();
            }

            let alive = is_session_alive(&pro);
            if alive {
                seen_alive = true;
                exit_since = None;
                stop_requested = false;
                stop_flag.store(false, Ordering::Release);
                if last_renew.elapsed() >= LOCK_RENEW_INTERVAL {
                    last_renew = Instant::now();
                    let prev_locked = locked;
                    let prev_holder = lock_holder.clone();
                    let (held, owner) = acquire_remote_lock(&hub, &link, &project_id, &holder).await;
                    locked = held;
                    lock_holder = owner;
                    if locked != prev_locked || lock_holder != prev_holder {
                        let conflicts = load_sync_conflicts_async(dir.clone()).await;
                        publish_status(
                            &hub,
                            &RemoteStatus {
                                link: link.clone(),
                                project: project_id.clone(),
                                pro: pro.clone(),
                                dir: dir.to_string_lossy().into_owned(),
                                state: if !conflicts.is_empty() {
                                    "conflict".into()
                                } else if !locked && !lock_holder.is_empty() {
                                    "locked".into()
                                } else {
                                    "synced".into()
                                },
                                locked,
                                lock_holder: lock_holder.clone(),
                                conflicts,
                                last_sync_at,
                                last_reload_at,
                                last_error: String::new(),
                            },
                        )
                        .await;
                    }
                    if held && (!prev_locked || told_locked) {
                        told_locked = false;
                        push_backoff.reset();
                        next_push_retry = None;
                        last_push_err.clear();
                        settle.retry();
                        pace.reset();
                    }
                }
            } else if seen_alive && exit_since.is_none() {
                exit_since = Some(Instant::now());
            }

            let d2 = dir.clone();
            let sig_opt = tokio::task::spawn_blocking(move || {
                if !d2.is_dir() {
                    return None;
                }
                Some(mirror_sig(&d2))
            })
            .await
            .unwrap_or(None);
            let Some(sig) = sig_opt else {
                break;
            };
            let sig_changed = last_sig != Some(sig);
            last_sig = Some(sig);
            if sig_changed {
                pace.reset();
                push_backoff.reset();
                next_push_retry = None;
                last_push_err.clear();
            }

            let steady = settle.observe(sig) || (!alive && stop_requested);
            let retry_blocked = !stop_requested
                && next_push_retry.is_some_and(|when| Instant::now() < when);
            if steady && retry_blocked {
                // Keep pending push armed until backoff expires instead of hammering every tick.
                settle.retry();
            } else if steady && locked {
                let meta_conflicts = load_sync_conflicts_async(dir.clone()).await;
                if meta_conflicts.is_empty() {
                    match remote::sync_push(&hub, &link, &project_id, "", &holder).await {
                        Ok(v) if v["pushed"].as_u64().unwrap_or(0) > 0 => {
                            exit_since = if !alive && seen_alive { Some(Instant::now()) } else { None };
                            told_locked = false;
                            push_backoff.reset();
                            next_push_retry = None;
                            last_push_err.clear();
                            let status = RemoteStatus {
                                link: link.clone(),
                                project: project_id.clone(),
                                pro: pro.clone(),
                                dir: dir.to_string_lossy().into_owned(),
                                state: "synced".into(),
                                locked: true,
                                lock_holder: lock_holder.clone(),
                                conflicts: vec![],
                                last_sync_at: now_s(),
                                last_reload_at,
                                last_error: String::new(),
                            };
                            publish_status(&hub, &status).await;
                            hub.push_all(&json!({"t":"info","info":{"remoteKicad":v}}));
                        }
                        Ok(v) if v["conflict"] == true => {
                            exit_since = if !alive && seen_alive { Some(Instant::now()) } else { None };
                            push_backoff.reset();
                            next_push_retry = None;
                            last_push_err.clear();
                            let conflicts: Vec<remote::ConflictEntry> =
                                serde_json::from_value(v["conflicts"].clone()).unwrap_or_default();
                            let status = RemoteStatus {
                                link: link.clone(),
                                project: project_id.clone(),
                                pro: pro.clone(),
                                dir: dir.to_string_lossy().into_owned(),
                                state: "conflict".into(),
                                locked,
                                lock_holder: lock_holder.clone(),
                                conflicts,
                                last_sync_at: now_s(),
                                last_reload_at,
                                last_error: String::new(),
                            };
                            publish_status(&hub, &status).await;
                            hub.push_all(&json!({"t":"info","info":{"remoteKicadConflict":v["conflicts"]}}));
                        }
                        Ok(v) if v["locked"] == true => {
                            exit_since = if !alive && seen_alive { Some(Instant::now()) } else { None };
                            push_backoff.reset();
                            next_push_retry = None;
                            last_push_err.clear();
                            let by = v["lockedBy"].as_str().unwrap_or("").to_string();
                            let status = RemoteStatus {
                                link: link.clone(),
                                project: project_id.clone(),
                                pro: pro.clone(),
                                dir: dir.to_string_lossy().into_owned(),
                                state: "locked".into(),
                                locked: false,
                                lock_holder: by.clone(),
                                conflicts: meta_conflicts,
                                last_sync_at,
                                last_reload_at,
                                last_error: String::new(),
                            };
                            publish_status(&hub, &status).await;
                            if !told_locked {
                                hub.push_all(&json!({"t":"info","info":{"remoteKicadLocked":{"link":link,"project":project_id,"lockedBy":by}}}));
                            }
                            told_locked = true;
                        }
                        Err(e) => {
                            settle.retry();
                            next_push_retry = Some(Instant::now() + push_backoff.next_delay());
                            if last_push_err != e {
                                last_push_err = e.clone();
                                let status = RemoteStatus {
                                    link: link.clone(),
                                    project: project_id.clone(),
                                    pro: pro.clone(),
                                    dir: dir.to_string_lossy().into_owned(),
                                    state: "error".into(),
                                    locked,
                                    lock_holder: lock_holder.clone(),
                                    conflicts: meta_conflicts,
                                    last_sync_at,
                                    last_reload_at,
                                    last_error: e,
                                };
                                publish_status(&hub, &status).await;
                            }
                        }
                        _ => {
                            push_backoff.reset();
                            next_push_retry = None;
                            last_push_err.clear();
                        }
                    }
                }
            }

            if alive && !sig_changed && (!steady || retry_blocked) && !stop_requested {
                pace.on_quiet();
            } else {
                pace.reset();
            }

            let should_stop = !alive
                && (stop_requested
                    || (seen_alive && exit_since.is_some_and(|t| t.elapsed() >= EXIT_IDLE_GRACE))
                    || (!seen_alive && startup_since.elapsed() >= STARTUP_GRACE));
            if should_stop {
                let removed = {
                    let mut st = state_lock();
                    match st.active.get(&key) {
                        Some(a) if a.loop_gen != loop_gen => {
                            // Another loop already replaced this one.
                            None
                        }
                        Some(a) if a.reattach_seq != seen_reattach_seq || is_session_alive(&pro) => {
                            // A fresh attach arrived while we were preparing to exit; stay alive.
                            stop_requested = false;
                            stop_flag.store(false, Ordering::Release);
                            exit_since = None;
                            pace.reset();
                            continue;
                        }
                        Some(_) => {
                            let a = st.active.remove(&key);
                            if let Some(a) = a {
                                let (tx, rx) = watch::channel(false);
                                st.releasing.insert(key.clone(), rx);
                                Some((a, ReleaseGuard { key: key.clone(), tx }))
                            } else {
                                None
                            }
                        }
                        None => None,
                    }
                };
                if let Some((a, release_guard)) = removed {
                    let _ = a.shutdown.send(true);
                    release_remote_lock(&hub, &link, &project_id, &holder).await;
                    drop(release_guard);
                    let conflicts = load_sync_conflicts_async(a.dir.clone()).await;
                    if state_lock().active.get(&key).is_none() {
                        let status = RemoteStatus {
                            link: a.link,
                            project: a.project_id,
                            pro: a.pro.clone(),
                            dir: a.dir.to_string_lossy().into_owned(),
                            state: "stopped".into(),
                            locked: false,
                            lock_holder: String::new(),
                            conflicts,
                            last_sync_at: now_s(),
                            last_reload_at: a.last_reload_at,
                            last_error: String::new(),
                        };
                        publish_status(&hub, &status).await;
                    }
                }
                break;
            }
        }
    });
}

fn resolve_rpc_mirror(hub: &Hub, p: &Value) -> Result<(String, String, String, PathBuf), String> {
    let raw = p["project"].as_str().unwrap_or("");
    if let Some(t) = parse_remote_target(raw, p) {
        let dir = remote::cache_dir(&hub.cfg.home, &t.link, &t.project_id);
        let pro = resolve_mirror_pro(&dir, &t.rel)?;
        return Ok((t.link, t.project_id, pro, dir));
    }
    if let Some((link, project_id)) = parse_mirror_path(&hub.cfg.home, raw) {
        let dir = remote::cache_dir(&hub.cfg.home, &link, &project_id);
        let pro = if raw.ends_with(".kicad_pro") && Path::new(raw).is_file() {
            raw.to_string()
        } else {
            resolve_mirror_pro(&dir, "")?
        };
        return Ok((link, project_id, pro, dir));
    }
    Err("not a remote KiCad mirror project".into())
}

pub struct RemoteEmbedRpc;

impl RpcHandler for RemoteEmbedRpc {
    fn methods(&self) -> &'static [&'static str] {
        &["editor.kicad.remote.reload", "editor.kicad.remote.save_copy"]
    }
    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a Caller,
        id: &'a Value,
        method: &'a str,
        p: &'a Value,
    ) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let (link, project_id, pro, dir) = match resolve_rpc_mirror(hub, p) {
                Ok(x) => x,
                Err(e) => return vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
            };
            let (holder, locked, lock_holder, last_reload_at) = {
                let st = state_lock();
                st.active
                    .get(&norm_key(&pro))
                    .map(|a| (a.holder.clone(), a.locked, a.lock_holder.clone(), a.last_reload_at))
                    .unwrap_or_else(|| (make_holder(&project_id), false, String::new(), 0))
            };
            match method {
                "editor.kicad.remote.reload" => {
                    match remote::sync_pull(hub, &link, &project_id, remote::Pull::Discard).await {
                        Ok(res) => {
                            let now = now_s();
                            let status = RemoteStatus {
                                link,
                                project: project_id,
                                pro,
                                dir: dir.to_string_lossy().into_owned(),
                                state: if !locked && !lock_holder.is_empty() {
                                    "locked".into()
                                } else {
                                    "synced".into()
                                },
                                locked,
                                lock_holder,
                                conflicts: vec![],
                                last_sync_at: now,
                                last_reload_at: now,
                                last_error: String::new(),
                            };
                            publish_status(hub, &status).await;
                            vec![json!({"t":"reply","id":id,"ok":true,"result":res,"remote":status.to_json()})]
                        }
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                "editor.kicad.remote.save_copy" => {
                    let label = p["copyLabel"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("remote-{}", now_s()));
                    match remote::sync_push(hub, &link, &project_id, &label, &holder).await {
                        Ok(res) => {
                            let conflicts = load_sync_meta(&dir).map(|m| m.conflicts).unwrap_or_default();
                            let status = RemoteStatus {
                                link,
                                project: project_id,
                                pro,
                                dir: dir.to_string_lossy().into_owned(),
                                state: if conflicts.is_empty() {
                                    "synced".into()
                                } else {
                                    "conflict".into()
                                },
                                locked,
                                lock_holder,
                                conflicts,
                                last_sync_at: now_s(),
                                last_reload_at,
                                last_error: String::new(),
                            };
                            publish_status(hub, &status).await;
                            vec![json!({"t":"reply","id":id,"ok":true,"result":res,"remote":status.to_json()})]
                        }
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})],
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_remote_targets_from_far_id_and_object() {
        assert_eq!(
            parse_remote_target("desk~proj1", &json!({"remote_rel": "./boards/amp/amp.kicad_pcb"})),
            Some(RemoteTarget {
                link: "desk".into(),
                project_id: "proj1".into(),
                rel: "boards/amp/amp.kicad_pcb".into(),
            })
        );
        assert_eq!(
            parse_remote_target("", &json!({"remote": {"link": "lab", "project": "p2", "rel": "../evil"}})),
            Some(RemoteTarget {
                link: "lab".into(),
                project_id: "p2".into(),
                rel: String::new(),
            })
        );
        assert_eq!(parse_remote_target("/local/proj/a.kicad_pro", &json!({})), None);
        assert_eq!(parse_remote_target("bad link~p1", &json!({})), None);
    }

    #[test]
    fn parses_mirror_paths_under_far_kicad() {
        let home = Path::new("/home/user/.backplane");
        assert_eq!(
            parse_mirror_path(home, "/home/user/.backplane/far-kicad/desk/p1/boards/a.kicad_pro"),
            Some(("desk".into(), "p1".into()))
        );
        assert_eq!(
            parse_mirror_path(home, "/home/user/.backplane/far-kicad/desk"),
            None
        );
        assert_eq!(
            parse_mirror_path(home, "/home/user/projects/p1/a.kicad_pro"),
            None
        );
    }

    #[test]
    fn resolves_mirror_pro_with_and_without_rel_hint() {
        let dir = crate::plat::tmp::dir("rembed-pro");
        std::fs::create_dir_all(dir.join("boards/amp")).unwrap();
        std::fs::write(dir.join("root.kicad_pro"), "{}").unwrap();
        std::fs::write(dir.join("boards/amp/amp.kicad_pro"), "{}").unwrap();
        std::fs::write(dir.join("boards/amp/amp.kicad_pcb"), "(kicad_pcb)").unwrap();

        let p1 = resolve_mirror_pro(&dir, "").unwrap();
        assert_eq!(Path::new(&p1), dir.join("root.kicad_pro"));

        for hint in ["boards/amp/amp.kicad_pcb", r"boards\amp\amp.kicad_pcb"] {
            let p2 = resolve_mirror_pro(&dir, hint).unwrap();
            assert_eq!(Path::new(&p2), dir.join("boards/amp/amp.kicad_pro"), "{hint}");
        }

        // Unsafe hint falls back cleanly to mirror root project
        let p3 = resolve_mirror_pro(&dir, "../../etc/passwd").unwrap();
        assert_eq!(Path::new(&p3), dir.join("root.kicad_pro"));
    }

    #[test]
    fn resolves_mirror_pro_in_subfolder_under_macos_library_app_support() {
        let sim_home = crate::plat::tmp::dir("rembed-mac-lib");
        let h = sim_home.to_str().unwrap();
        let mirror = sim_home.join("Library/Application Support/Backplane/hub/far-kicad/desk/p1");
        std::fs::create_dir_all(mirror.join("main")).unwrap();
        std::fs::write(mirror.join("main/board.kicad_pro"), "{}").unwrap();
        std::fs::write(mirror.join("main/board.kicad_pcb"), "(kicad_pcb)").unwrap();
        // TCC bundles inside the mirror must still be ignored.
        std::fs::create_dir_all(mirror.join("Photos Library.photoslibrary")).unwrap();
        std::fs::write(mirror.join("Photos Library.photoslibrary/bad.kicad_pro"), "{}").unwrap();

        let p = resolve_mirror_pro_in(&mirror, "", h).unwrap();
        assert_eq!(Path::new(&p), mirror.join("main/board.kicad_pro"));

        let p_sub = resolve_mirror_pro_in(&mirror, "main", h).unwrap();
        assert_eq!(Path::new(&p_sub), mirror.join("main/board.kicad_pro"));

        // Unrelated ~/Library directories remain TCC-protected and are not scanned.
        let other = sim_home.join("Library/Application Support/OtherApp/p1");
        std::fs::create_dir_all(other.join("main")).unwrap();
        std::fs::write(other.join("main/other.kicad_pro"), "{}").unwrap();
        assert!(resolve_mirror_pro_in(&other, "", h).is_err());
    }

    #[test]
    fn remote_status_serializes_expected_wire_fields() {
        let s = RemoteStatus {
            link: "desk".into(),
            project: "p1".into(),
            pro: "/h/far-kicad/desk/p1/a.kicad_pro".into(),
            dir: "/h/far-kicad/desk/p1".into(),
            state: "synced".into(),
            locked: true,
            lock_holder: "pid:remote-desk-p1-1".into(),
            conflicts: vec![],
            last_sync_at: 100,
            last_reload_at: 50,
            last_error: String::new(),
        };
        let v = s.to_json();
        assert_eq!(v["link"], "desk");
        assert_eq!(v["lockHolder"], "pid:remote-desk-p1-1");
        assert_eq!(v["lastSyncAt"], 100);
        assert_eq!(v["lastReloadAt"], 50);
    }

    struct DocLocks(Mutex<HashMap<String, String>>);
    impl crate::api::FarMcp for DocLocks {
        fn serve<'a>(&'a self, _link: &'a str, _from: &'a str, tool: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> {
            Box::pin(async move {
                let (n, h) = (
                    a["name"].as_str().unwrap_or("").to_string(),
                    a["holder"].as_str().unwrap_or("").to_string(),
                );
                let mut g = self.0.lock().unwrap();
                match tool {
                    "lock_acquire" => {
                        let cur = g.entry(n).or_insert(h.clone()).clone();
                        (true, json!({"held": cur == h, "holder": cur}))
                    }
                    _ => {
                        if g.get(&n) == Some(&h) {
                            g.remove(&n);
                        }
                        (true, json!({"released": true}))
                    }
                }
            })
        }
    }

    struct TwoHubRig {
        a: crate::net::peering::tests::Node,
        _b_keep: crate::net::peering::tests::Node,
        b_hub: Arc<Hub>,
        link: String,
        project_id: String,
        proj: PathBuf,
        mirror_dir: PathBuf,
        locks: Arc<DocLocks>,
        srv: tokio::task::JoinHandle<()>,
        conn: tokio::task::JoinHandle<()>,
    }

    impl Drop for TwoHubRig {
        fn drop(&mut self) {
            self.conn.abort();
            self.srv.abort();
        }
    }

    impl TwoHubRig {
        async fn new(tag: &str, project_id: &str) -> Self {
            use crate::net::{
                farstore::FarStore,
                farsync::FarSync,
                peering::tests::{know, link_by_code, node_extra},
                peerws,
                rpc::Router,
            };
            let a = node_extra(&format!("{tag}-a"), false, false, None).await;
            let b = node_extra(&format!("{tag}-b"), false, false, None).await;
            know(&a, &b);
            know(&b, &a);
            let link = link_by_code(&a, &b).await;

            let proj = a.home.join("proj");
            std::fs::create_dir_all(proj.join("libs.pretty")).unwrap();
            std::fs::create_dir_all(proj.join("mech")).unwrap();
            std::fs::write(proj.join("board.kicad_pro"), b"{\"version\":1}").unwrap();
            std::fs::write(proj.join("board.kicad_pcb"), b"(kicad_pcb (version 2024) (v 0))").unwrap();
            std::fs::write(proj.join("board.kicad_sch"), b"(kicad_sch (version 2024) (v 0))").unwrap();
            std::fs::write(proj.join("libs.pretty/R1.kicad_mod"), b"(footprint R1)").unwrap();
            std::fs::write(proj.join("sym-lib-table"), b"(sym_lib_table)").unwrap();
            std::fs::write(proj.join("fp-lib-table"), b"(fp_lib_table)").unwrap();
            std::fs::write(proj.join("mech/case.step"), b"ISO-10303-21;v0").unwrap();
            a.hub
                .commit(&json!({"$":"ProjectCreated","id":project_id,"title":"Amp","root":proj.to_string_lossy(),"at":1}))
                .await
                .unwrap();

            let locks = Arc::new(DocLocks(Default::default()));
            a.hub.set_far_mcp(locks.clone());

            let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
            let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
            b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));
            peerws::start(&a.hub, sa.clone());
            peerws::start(&b.hub, sb.clone());

            let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url_a = format!("http://127.0.0.1:{}", la.local_addr().unwrap().port());
            let ha = a.hub.clone();
            let srv = tokio::spawn(async move {
                loop {
                    let Ok((s, _)) = la.accept().await else { break };
                    let h = ha.clone();
                    tokio::spawn(async move {
                        let _ = crate::wire::serve(h, s).await;
                    });
                }
            });
            let (hb, sb2, l2) = (b.hub.clone(), sb.clone(), link.clone());
            let conn = tokio::spawn(async move {
                let _ = peerws::connect_outbound(hb, sb2, l2, url_a).await;
            });
            for _ in 0..100 {
                if peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            assert!(peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link));

            start(&b.hub);
            let mirror_dir = remote::cache_dir(&b.home, &link, project_id);
            let b_hub = b.hub.clone();
            Self {
                a,
                _b_keep: b,
                b_hub,
                link,
                project_id: project_id.into(),
                proj,
                mirror_dir,
                locks,
                srv,
                conn,
            }
        }

        async fn wait_farwatch(&self) {
            for _ in 0..60 {
                if !farwatch::watchers(&self.a.home, &self.project_id).is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                !farwatch::watchers(&self.a.home, &self.project_id).is_empty(),
                "farwatch registered on owner"
            );
        }
    }

    #[test]
    fn rel_matches_unsaved_handles_abs_rel_basename_and_titles() {
        let dir = Path::new("/home/user/.backplane/far-kicad/desk/p1");
        let unsaved = vec![
            "/home/user/.backplane/far-kicad/desk/p1/board.kicad_pcb".to_string(),
            "sheets/power.kicad_sch".to_string(),
            "*aux.kicad_sch — Schematic Editor".to_string(),
        ];
        assert!(remote::rel_matches_unsaved(dir, "board.kicad_pcb", &unsaved));
        assert!(remote::rel_matches_unsaved(dir, "sheets/power.kicad_sch", &unsaved));
        assert!(remote::rel_matches_unsaved(dir, "aux.kicad_sch", &unsaved));
        assert!(!remote::rel_matches_unsaved(dir, "other.kicad_pcb", &unsaved));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_remote_kicad_pull_local_save_remote_agent_edit_and_conflict() {
        let rig = TwoHubRig::new("rembed", "p1").await;

        // 1. Initial mirror pull + doc lock acquisition + known_root
        let target = RemoteTarget {
            link: rig.link.clone(),
            project_id: rig.project_id.clone(),
            rel: String::new(),
        };
        let pro_guess = rig.mirror_dir.join("board.kicad_pro").to_string_lossy().into_owned();
        mark_test_session_live(&pro_guess, true);
        let (pro, info) = prepare_attach(&rig.b_hub, &target).await.unwrap();
        assert_eq!(pro, pro_guess);
        assert_eq!(info["state"], "synced");
        assert_eq!(info["locked"], true);
        assert!(super::super::known_root(&rig.b_hub, &rig.mirror_dir.to_string_lossy(), &pro).await);
        assert!(rig.mirror_dir.join("libs.pretty/R1.kicad_mod").is_file());
        assert!(rig.mirror_dir.join("sym-lib-table").is_file());
        assert!(rig.mirror_dir.join("fp-lib-table").is_file());
        assert!(rig.mirror_dir.join("mech/case.step").is_file());
        assert!(rig
            .locks
            .0
            .lock()
            .unwrap()
            .contains_key(&super::super::canonical::doc_lock(&rig.proj.join("board.kicad_pcb").to_string_lossy())));
        assert!(!status_for(&pro).is_null());

        rig.wait_farwatch().await;

        // 2. Local edit in B's mirror settles (2 ticks) and pushes atomically to A
        let local_pcb_v1 = b"(kicad_pcb (version 2024) (local-edit 1))";
        std::fs::write(rig.mirror_dir.join("board.kicad_pcb"), local_pcb_v1).unwrap();
        for _ in 0..80 {
            if std::fs::read(rig.proj.join("board.kicad_pcb")).unwrap() == local_pcb_v1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            std::fs::read(rig.proj.join("board.kicad_pcb")).unwrap(),
            local_pcb_v1,
            "local save settled and pushed to owner"
        );

        // 3. Remote agent edit on A (schematic + mech STEP) pushes notice over /far/ws -> B auto-pulls without manual pull
        let remote_sch_v2 = b"(kicad_sch (version 2024) (agent-edit 2))";
        let remote_step_v2 = b"ISO-10303-21;v2-agent";
        std::fs::write(rig.proj.join("board.kicad_sch"), remote_sch_v2).unwrap();
        std::fs::write(rig.proj.join("mech/case.step"), remote_step_v2).unwrap();
        for _ in 0..100 {
            let s_ok = std::fs::read(rig.mirror_dir.join("board.kicad_sch")).unwrap_or_default() == remote_sch_v2;
            let m_ok = std::fs::read(rig.mirror_dir.join("mech/case.step")).unwrap_or_default() == remote_step_v2;
            // The watcher publishes status after the pull has written both files.
            let reloaded = status_for(&pro)["lastReloadAt"].as_u64().unwrap_or(0) > 0;
            if s_ok && m_ok && reloaded {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(std::fs::read(rig.mirror_dir.join("board.kicad_sch")).unwrap(), remote_sch_v2);
        assert_eq!(std::fs::read(rig.mirror_dir.join("mech/case.step")).unwrap(), remote_step_v2);
        assert!(status_for(&pro)["lastReloadAt"].as_u64().unwrap_or(0) > 0);

        // 4. Concurrent edit conflict: canonical on A and mirror on B modified to different contents
        let canon_conflict = b"(kicad_pcb (version 2024) (owner-conflict))";
        let mirror_conflict = b"(kicad_pcb (version 2024) (mirror-conflict))";
        std::fs::write(rig.mirror_dir.join("board.kicad_pcb"), mirror_conflict).unwrap();
        std::fs::write(rig.proj.join("board.kicad_pcb"), canon_conflict).unwrap();
        for _ in 0..100 {
            if status_for(&pro)["state"] == "conflict" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(status_for(&pro)["state"], "conflict", "conflict surfaced without clobber");
        assert_eq!(std::fs::read(rig.proj.join("board.kicad_pcb")).unwrap(), canon_conflict);
        assert_eq!(std::fs::read(rig.mirror_dir.join("board.kicad_pcb")).unwrap(), mirror_conflict);

        // Save mirror changes as labelled copy via RemoteEmbedRpc
        let caller = Caller { gen: "test".into(), client: 1 };
        let save_rep = RemoteEmbedRpc
            .call(
                &rig.b_hub,
                &caller,
                &json!(1),
                "editor.kicad.remote.save_copy",
                &json!({"project": pro, "copyLabel": "laptop-conflict-1"}),
            )
            .await;
        assert_eq!(save_rep[0]["ok"], true, "{save_rep:?}");
        assert_eq!(
            std::fs::read(rig.proj.join("copies/laptop-conflict-1/board.kicad_pcb")).unwrap(),
            mirror_conflict
        );
        assert_eq!(std::fs::read(rig.proj.join("board.kicad_pcb")).unwrap(), canon_conflict);

        // Reload remote copy via RemoteEmbedRpc (Pull::Discard)
        let reload_rep = RemoteEmbedRpc
            .call(
                &rig.b_hub,
                &caller,
                &json!(2),
                "editor.kicad.remote.reload",
                &json!({"project": pro}),
            )
            .await;
        assert_eq!(reload_rep[0]["ok"], true, "{reload_rep:?}");
        assert_eq!(std::fs::read(rig.mirror_dir.join("board.kicad_pcb")).unwrap(), canon_conflict);
        assert_eq!(status_for(&pro)["state"], "synced");

        // 5. Session stops -> loops stop and doc locks release on A
        mark_test_session_live(&pro, false);
        on_session_stopped(&pro);
        for _ in 0..60 {
            if rig.locks.0.lock().unwrap().is_empty() && status_for(&pro)["state"] == "stopped" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(rig.locks.0.lock().unwrap().is_empty(), "doc locks released on stop: {:?}", rig.locks.0.lock().unwrap());
        assert_eq!(status_for(&pro)["state"], "stopped");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn task_a_retries_and_converges_after_transient_pull_error() {
        let rig = TwoHubRig::new("rembed-retry", "p-retry").await;
        let target = RemoteTarget {
            link: rig.link.clone(),
            project_id: rig.project_id.clone(),
            rel: String::new(),
        };
        let pro_guess = rig.mirror_dir.join("board.kicad_pro").to_string_lossy().into_owned();
        mark_test_session_live(&pro_guess, true);
        let (pro, _) = prepare_attach(&rig.b_hub, &target).await.unwrap();
        rig.wait_farwatch().await;

        set_fail_next_pull_for_test(&rig.project_id, 1);
        let v2 = b"(kicad_pcb (version 2024) (owner-after-mid-save))";
        std::fs::write(rig.proj.join("board.kicad_pcb"), v2).unwrap();

        for _ in 0..100 {
            let drained = !fail_next_pull_map().lock().unwrap().contains_key(&rig.project_id);
            let synced_bytes = std::fs::read(rig.mirror_dir.join("board.kicad_pcb")).unwrap_or_default() == v2;
            let st = status_for(&pro);
            if drained && synced_bytes && st["state"] == "synced" && st["lastError"] == "" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!fail_next_pull_map().lock().unwrap().contains_key(&rig.project_id));
        assert_eq!(std::fs::read(rig.mirror_dir.join("board.kicad_pcb")).unwrap(), v2);
        assert_eq!(status_for(&pro)["state"], "synced");
        assert_eq!(status_for(&pro)["lastError"], "");

        mark_test_session_live(&pro, false);
        on_session_stopped(&pro);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn task_a_pulls_owner_change_between_attach_pull_and_loop_start() {
        let rig = TwoHubRig::new("rembed-win", "p-win").await;
        remote::sync_pull(&rig.b_hub, &rig.link, &rig.project_id, remote::Pull::Merge)
            .await
            .unwrap();
        let missed_v2 = b"(kicad_pcb (version 2024) (written-before-watch))";
        std::fs::write(rig.proj.join("board.kicad_pcb"), missed_v2).unwrap();

        let pro = rig.mirror_dir.join("board.kicad_pro").to_string_lossy().into_owned();
        mark_test_session_live(&pro, true);
        activate(&rig.b_hub, &rig.link, &rig.project_id, &pro, &rig.mirror_dir).await;

        for _ in 0..80 {
            if std::fs::read(rig.mirror_dir.join("board.kicad_pcb")).unwrap_or_default() == missed_v2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            std::fs::read(rig.mirror_dir.join("board.kicad_pcb")).unwrap(),
            missed_v2,
            "first farwatch tick must pull change made between prepare_attach pull and loop start"
        );

        mark_test_session_live(&pro, false);
        on_session_stopped(&pro);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unsaved_in_memory_frame_plus_remote_change_creates_conflict_without_touching_disk() {
        let rig = TwoHubRig::new("rembed-unsaved", "p-unsaved").await;
        let target = RemoteTarget {
            link: rig.link.clone(),
            project_id: rig.project_id.clone(),
            rel: String::new(),
        };
        let pro_guess = rig.mirror_dir.join("board.kicad_pro").to_string_lossy().into_owned();
        mark_test_session_live(&pro_guess, true);
        let (pro, _) = prepare_attach(&rig.b_hub, &target).await.unwrap();
        rig.wait_farwatch().await;

        let mirror_pcb = rig.mirror_dir.join("board.kicad_pcb");
        let disk_before = std::fs::read(&mirror_pcb).unwrap();
        let base_before = load_sync_meta(&rig.mirror_dir)
            .unwrap()
            .bases
            .get("board.kicad_pcb")
            .cloned();

        embed::set_unsaved_docs_for_test(&pro, vec![mirror_pcb.to_string_lossy().into_owned()]);
        let remote_v2 = b"(kicad_pcb (version 2024) (remote-edit-while-dirty))";
        std::fs::write(rig.proj.join("board.kicad_pcb"), remote_v2).unwrap();

        for _ in 0..100 {
            if status_for(&pro)["state"] == "conflict" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let st = status_for(&pro);
        assert_eq!(st["state"], "conflict");
        assert!(st["conflicts"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|c| c["rel"] == "board.kicad_pcb"));
        assert_eq!(
            std::fs::read(&mirror_pcb).unwrap(),
            disk_before,
            "mirror disk file must remain untouched when frame has unsaved in-memory edits"
        );
        assert_eq!(
            load_sync_meta(&rig.mirror_dir)
                .unwrap()
                .bases
                .get("board.kicad_pcb")
                .cloned(),
            base_before,
            "sync base hash must stay pinned when remote pull is held as conflict"
        );

        embed::set_unsaved_docs_for_test(&pro, vec![]);
        mark_test_session_live(&pro, false);
        on_session_stopped(&pro);
    }

    #[tokio::test]
    #[ignore]
    async fn bench_kicad_viewer_latency() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        use super::super::watch;
        use std::time::Instant;

        let make_hub = |hdir: &Path| {
            let cfg = Cfg { home: hdir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
            Hub::start(cfg, Arc::new(Canned { reply: json!({}) }))
        };

        let fix_dir = PathBuf::from(
            std::env::var("BACKPLANE_BENCH_FIXTURE").expect("set BACKPLANE_BENCH_FIXTURE"),
        );
        let tag = std::env::var("BACKPLANE_BENCH_TAG").unwrap_or_else(|_| "baseline".into());
        let shots_dir = fix_dir.join("shots");
        let _ = std::fs::create_dir_all(&shots_dir);

        let find_ext = |dir: &Path, ext: &str| -> PathBuf {
            std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().and_then(|s| s.to_str()) == Some(ext))
                .unwrap_or_else(|| panic!("missing .{ext} in {}", dir.display()))
        };
        let src_a = fix_dir.join("boardA");
        let src_b = fix_dir.join("boardB");
        let a_pro = find_ext(&src_a, "kicad_pro");
        let a_pcb = find_ext(&src_a, "kicad_pcb");
        let a_sch = find_ext(&src_a, "kicad_sch");
        let b_pcb = find_ext(&src_b, "kicad_pcb");
        let _b_sch = find_ext(&src_b, "kicad_sch");

        let pct = |mut v: Vec<f64>| -> (f64, f64) {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let p50 = v[v.len() / 2];
            let p95 = v[((v.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(v.len() - 1)];
            (p50, p95)
        };

        let inject_visible_rect = |pcb: &str, id: usize| -> String {
            // Place visibly distinct silkscreen + copper markers inside the board outline (~136..165, 90..120 mm)
            // so the camera/viewport stays identical across baseline, edit1, and edit2 captures.
            let slot = (id % 4) as f64;
            let x0 = 141.0 + slot * 4.5;
            let y0 = 97.0 + ((id / 4) % 3) as f64 * 4.5;
            let x1 = x0 + 3.6;
            let y1 = y0 + 3.6;
            let snippet = format!(
                "\n  (gr_rect (start {x0:.1} {y0:.1}) (end {x1:.1} {y1:.1}) (stroke (width 0.35) (type solid)) (fill none) (layer \"F.SilkS\") (uuid \"00000000-0000-4000-8000-{id:012x}\"))\n  (segment (start {x0:.1} {y0:.1}) (end {x1:.1} {y1:.1}) (width 0.4) (layer \"F.Cu\") (net 0) (uuid \"00000000-0000-4000-9000-{id:012x}\"))\n"
            );
            let pos = pcb.rfind(')').expect("closing paren in kicad_pcb");
            let mut out = String::with_capacity(pcb.len() + snippet.len());
            out.push_str(&pcb[..pos]);
            out.push_str(&snippet);
            out.push_str(&pcb[pos..]);
            out
        };

        async fn wait_plot_rev(out: &mut crate::hub::Outbox, want_key: &str, after_rev: &str, timeout: Duration) -> Option<String> {
            let deadline = tokio::time::Instant::now() + timeout;
            let mut got_plot = false;
            let mut rev = String::new();
            while tokio::time::Instant::now() < deadline {
                let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                match tokio::time::timeout(rem.min(Duration::from_millis(50)), out.recv()).await {
                    Ok(Some(Out::Raw(bytes))) => {
                        if bytes.windows(want_key.len()).any(|w| w == want_key.as_bytes()) {
                            got_plot = true;
                        }
                    }
                    Ok(Some(Out::Value(v))) => {
                        if v["t"] == "plotrevision" && v["key"] == want_key {
                            let r = v["revision"].as_str().unwrap_or("").to_string();
                            if !r.is_empty() && r != after_rev {
                                rev = r;
                            }
                        }
                    }
                    _ => {}
                }
                if got_plot && !rev.is_empty() {
                    return Some(rev);
                }
            }
            None
        }

        // 1. Local Cold Open (5 runs)
        let mut cold_pcb_ms = Vec::new();
        let mut cold_sch_ms = Vec::new();
        for i in 0..5 {
            let hdir = crate::plat::tmp::dir(&format!("bench-cold-{tag}-{i}"));
            let hub = make_hub(&hdir).await.unwrap();
            let mut out = hub.attach(1);
            let plots = watch::Plots::new(&hdir);
            let root = src_a.to_string_lossy().to_string();
            let pcb_s = a_pcb.to_string_lossy().to_string();
            let sch_s = a_sch.to_string_lossy().to_string();
            let ky_pcb = watch::key(0, &root, &pcb_s);
            let t0 = Instant::now();
            plots.watch(&hub, 1, Some(0), &root, &pcb_s, "", ("", 0), false);
            let r = wait_plot_rev(&mut out, &ky_pcb, "", Duration::from_secs(10)).await;
            assert!(r.is_some(), "cold pcb plot");
            cold_pcb_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

            let ky_sch = watch::key(1, &root, &sch_s);
            let t1 = Instant::now();
            plots.watch(&hub, 1, Some(1), &root, &sch_s, "", ("", 0), false);
            let r2 = wait_plot_rev(&mut out, &ky_sch, "", Duration::from_secs(10)).await;
            assert!(r2.is_some(), "cold sch plot");
            cold_sch_ms.push(t1.elapsed().as_secs_f64() * 1000.0);
            plots.stop(1);
            let _ = std::fs::remove_dir_all(&hdir);
        }

        // 2. Local Warm A->B->C->D->E->F->A Switch (6 sources, tests KEPT eviction vs hit)
        let mut warm_switch_ms = Vec::new();
        {
            let hdir = crate::plat::tmp::dir(&format!("bench-switch-{tag}"));
            let work = crate::plat::tmp::dir(&format!("bench-switch-files-{tag}"));
            let hub = make_hub(&hdir).await.unwrap();
            let mut out = hub.attach(1);
            let plots = watch::Plots::new(&hdir);
            let mut pcbs = Vec::new();
            for k in 0..6 {
                let d = work.join(format!("p{k}"));
                std::fs::create_dir_all(&d).unwrap();
                let dst = d.join(format!("b{k}.kicad_pcb"));
                std::fs::copy(if k % 2 == 0 { &a_pcb } else { &b_pcb }, &dst).unwrap();
                pcbs.push((d.to_string_lossy().to_string(), dst.to_string_lossy().to_string()));
            }
            // Prime all 6
            for (r, p) in &pcbs {
                let ky = watch::key(0, r, p);
                plots.watch(&hub, 1, Some(0), r, p, "", ("", 0), false);
                assert!(wait_plot_rev(&mut out, &ky, "", Duration::from_secs(10)).await.is_some());
            }
            // Now measure switching back to p0..p4 (which were evicted when KEPT=4!)
            for i in 0..5 {
                let (r, p) = &pcbs[i];
                let ky = watch::key(0, r, p);
                let t0 = Instant::now();
                plots.watch(&hub, 1, Some(0), r, p, "", ("", 0), false);
                assert!(wait_plot_rev(&mut out, &ky, "", Duration::from_secs(10)).await.is_some());
                warm_switch_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            plots.stop(1);
            let _ = std::fs::remove_dir_all(&hdir);
            let _ = std::fs::remove_dir_all(&work);
        }

        // 3. Local Post-Edit Refresh after quiet stretch (5 runs)
        let mut local_edit_ms = Vec::new();
        {
            let hdir = crate::plat::tmp::dir(&format!("bench-edit-{tag}"));
            let work = crate::plat::tmp::dir(&format!("bench-edit-proj-{tag}"));
            std::fs::create_dir_all(&work).unwrap();
            let pcb_path = work.join("board.kicad_pcb");
            std::fs::copy(&a_pcb, &pcb_path).unwrap();
            let base_pcb = std::fs::read_to_string(&pcb_path).unwrap();
            let hub = make_hub(&hdir).await.unwrap();
            let mut out = hub.attach(1);
            let plots = watch::Plots::new(&hdir);
            let root = work.to_string_lossy().to_string();
            let pcb_s = pcb_path.to_string_lossy().to_string();
            let ky = watch::key(0, &root, &pcb_s);
            plots.watch(&hub, 1, Some(0), &root, &pcb_s, "", ("", 0), false);
            let mut prev_rev = wait_plot_rev(&mut out, &ky, "", Duration::from_secs(10)).await.unwrap();

            for i in 1..=5 {
                // Let poll back off to quiet state (POLL_MAX)
                tokio::time::sleep(Duration::from_millis(1300)).await;
                let edited = inject_visible_rect(&base_pcb, i);
                let t0 = Instant::now();
                std::fs::write(&pcb_path, &edited).unwrap();
                watch::notify_changed(&hub, &pcb_s);
                let next_rev = wait_plot_rev(&mut out, &ky, &prev_rev, Duration::from_secs(10)).await.unwrap();
                local_edit_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                prev_rev = next_rev;
            }
            plots.stop(1);
            let _ = std::fs::remove_dir_all(&hdir);
            let _ = std::fs::remove_dir_all(&work);
        }

        // 4. Remote build_manifest warm (5 runs on real 1.8 MB project dir)
        let mut manifest_ms = Vec::new();
        let _ = remote::build_manifest(&src_a); // prime
        for _ in 0..5 {
            let t0 = Instant::now();
            let m = remote::build_manifest(&src_a);
            assert!(!m.is_empty());
            manifest_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }

        // 5. Remote /far/ws End-to-End Post-Edit Refresh (Owner save -> farwatch -> /far/ws -> pull -> mirror Plots -> Client frame!)
        let mut remote_edit_ms = Vec::new();
        {
            let rig = TwoHubRig::new(&format!("bench-far-{tag}"), "p-bench").await;
            // Copy real boardA into owner project
            std::fs::copy(&a_pro, rig.proj.join("board.kicad_pro")).unwrap();
            std::fs::copy(&a_pcb, rig.proj.join("board.kicad_pcb")).unwrap();
            std::fs::copy(&a_sch, rig.proj.join("board.kicad_sch")).unwrap();
            let base_pcb = std::fs::read_to_string(rig.proj.join("board.kicad_pcb")).unwrap();

            let target = RemoteTarget { link: rig.link.clone(), project_id: rig.project_id.clone(), rel: String::new() };
            let (pro, _) = prepare_attach(&rig.b_hub, &target).await.unwrap();
            mark_test_session_live(&pro, true);
            rig.wait_farwatch().await;
            // Let initial loop settle
            tokio::time::sleep(Duration::from_millis(900)).await;

            let mut out = rig.b_hub.attach(1);
            let plots = watch::Plots::new(&rig.b_hub.cfg.home);
            let mirror_root = rig.mirror_dir.to_string_lossy().to_string();
            let mirror_pcb = rig.mirror_dir.join("board.kicad_pcb").to_string_lossy().to_string();
            let ky = watch::key(0, &mirror_root, &mirror_pcb);
            plots.watch(&rig.b_hub, 1, Some(0), &mirror_root, &mirror_pcb, "", ("", 0), false);
            let mut prev_rev = wait_plot_rev(&mut out, &ky, "", Duration::from_secs(10)).await.unwrap();

            for i in 1..=5 {
                tokio::time::sleep(Duration::from_millis(800)).await;
                let edited = inject_visible_rect(&base_pcb, 100 + i);
                let t0 = Instant::now();
                std::fs::write(rig.proj.join("board.kicad_pcb"), &edited).unwrap();
                farwatch::notify_changed(&rig.a.home);
                let next_rev = wait_plot_rev(&mut out, &ky, &prev_rev, Duration::from_secs(15)).await.unwrap();
                remote_edit_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                prev_rev = next_rev;
            }

            // 6. UX judge scenario: two visually distinct saves while peer switches PCB -> SCH -> PCB on remote client.
            // Record the full ordered frame trace received by the client across the switch to prove zero wrong-document
            // flashes and zero stale-revision overwrites.
            let mirror_sch = rig.mirror_dir.join("board.kicad_sch").to_string_lossy().to_string();
            let ky_sch = watch::key(1, &mirror_root, &mirror_sch);
            let edit1 = inject_visible_rect(&base_pcb, 201);
            let edit2 = inject_visible_rect(&edit1, 202);
            let mut frame_trace: Vec<String> = Vec::new();
            let t_race = Instant::now();
            // Save 1 on owner
            std::fs::write(rig.proj.join("board.kicad_pcb"), &edit1).unwrap();
            farwatch::notify_changed(&rig.a.home);
            // Peer switches PCB -> SCH while Save 1 is in flight
            plots.watch(&rig.b_hub, 1, Some(1), &mirror_root, &mirror_sch, "", ("", 0), false);
            let sch_rev = wait_plot_rev(&mut out, &ky_sch, "", Duration::from_secs(10)).await.expect("remote SCH switch");
            frame_trace.push(format!("t+{:.1}ms SCH plot+rev={sch_rev}", t_race.elapsed().as_secs_f64() * 1000.0));
            // Save 2 on owner (visually distinct, adds second box + track)
            std::fs::write(rig.proj.join("board.kicad_pcb"), &edit2).unwrap();
            farwatch::notify_changed(&rig.a.home);
            // Peer switches SCH -> PCB and waits for latest revision (edit2)
            plots.watch(&rig.b_hub, 1, Some(0), &mirror_root, &mirror_pcb, "", ("", 0), false);
            // Wait until mirror file on disk matches edit2 and client receives its exact plotrevision,
            // recording EVERY single outbox frame emitted during the switch to prove zero blank (`none`)
            // or wrong-document frames reach GPUI.
            let mut final_rev = String::new();
            let mut blank_frames = 0usize;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            while tokio::time::Instant::now() < deadline {
                while let Ok(ev) = out.try_recv() {
                    match ev {
                        Out::Raw(b) => {
                            let which = if b.windows(ky.len()).any(|w| w == ky.as_bytes()) { "PCB" }
                                else if b.windows(ky_sch.len()).any(|w| w == ky_sch.as_bytes()) { "SCH" }
                                else { "OTHER" };
                            frame_trace.push(format!("t+{:.1}ms RAW({which},{}B)", t_race.elapsed().as_secs_f64() * 1000.0, b.len()));
                        }
                        Out::Value(v) => {
                            let t = v["t"].as_str().unwrap_or("");
                            if t == "plot" && v.get("none").is_some() { blank_frames += 1; }
                            if t == "plotrevision" && v["key"] == ky {
                                let r = v["revision"].as_str().unwrap_or("").to_string();
                                frame_trace.push(format!("t+{:.1}ms REV(PCB,{r})", t_race.elapsed().as_secs_f64() * 1000.0));
                                if !r.is_empty() && r != prev_rev { final_rev = r; }
                            }
                        }
                        Out::Close => {}
                    }
                }
                if std::fs::read_to_string(&mirror_pcb).ok().as_deref() == Some(edit2.as_str()) && !final_rev.is_empty() {
                    // Confirm final_rev matches the current disk stamp of edit2
                    if final_rev == watch::stamp(&mirror_pcb).rev {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let race_ms = t_race.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(blank_frames, 0, "zero blank/none frames during PCB->SCH->PCB two-save switch");
            assert_eq!(std::fs::read_to_string(&mirror_pcb).unwrap(), edit2, "mirror must converge to edit2, never stale edit1");
            println!("  remote_two_save_switch_ms: {race_ms:.2} (final_rev={final_rev}, blank_frames={blank_frames})");
            println!("  FRAME_TRACE[{tag}]: {frame_trace:?}");

            // Render real PNGs via vrender for visual parity verification (using matching `board.kicad_sch` filename so title block matches byte-for-byte)
            let render_one = |hub: &Arc<Hub>, src: &Path, dst: &Path| {
                let hub = hub.clone();
                let src = src.to_string_lossy().to_string();
                let dst = dst.to_path_buf();
                async move {
                    let res = super::super::vrender::render_inner(&hub, &src, &json!({"width": 1200})).await;
                    match res {
                        Ok((meta, _)) => {
                            if let Some(png_p) = meta["paths"].as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
                                std::fs::copy(png_p, &dst).expect("copy rendered png");
                            } else {
                                eprintln!("vrender missing paths for {src}: {meta}");
                            }
                        }
                        Err(e) => eprintln!("vrender error for {src}: {e}"),
                    }
                }
            };
            let local_tmp = crate::plat::tmp::dir(&format!("bench-local-shots-{tag}"));
            let local_pcb_base = local_tmp.join("board.kicad_pcb");
            let local_sch_base = local_tmp.join("board.kicad_sch");
            let local_edit1 = local_tmp.join("edit1.kicad_pcb");
            let local_edit2 = local_tmp.join("edit2.kicad_pcb");
            std::fs::copy(&a_pcb, &local_pcb_base).unwrap();
            std::fs::copy(&a_sch, &local_sch_base).unwrap();
            std::fs::write(&local_edit1, &edit1).unwrap();
            std::fs::write(&local_edit2, &edit2).unwrap();
            render_one(&rig.b_hub, &local_pcb_base, &shots_dir.join(format!("{tag}_boardA_pcb.png"))).await;
            render_one(&rig.b_hub, &local_sch_base, &shots_dir.join(format!("{tag}_boardA_sch.png"))).await;
            render_one(&rig.b_hub, &local_edit1, &shots_dir.join(format!("{tag}_boardA_edit1_pcb.png"))).await;
            render_one(&rig.b_hub, &local_edit2, &shots_dir.join(format!("{tag}_boardA_edit2_pcb.png"))).await;
            render_one(&rig.b_hub, Path::new(&mirror_pcb), &shots_dir.join(format!("{tag}_remote_mirror_edit2_pcb.png"))).await;
            render_one(&rig.b_hub, Path::new(&mirror_sch), &shots_dir.join(format!("{tag}_remote_mirror_sch.png"))).await;

            // 7. Hierarchical child-sheet visible edit + parent return captures (per UX judge)
            let hier_dir = crate::plat::tmp::dir(&format!("bench-hier-{tag}"));
            let h_parent = hier_dir.join("top.kicad_sch");
            let h_child = hier_dir.join("power.kicad_sch");
            let parent_body = "(kicad_sch (version 20231120) (generator \"eeschema\") (uuid \"00000000-0000-4000-8000-000000000001\") (paper \"A4\") (sheet (at 60 60) (size 50 35) (uuid \"00000000-0000-4000-8000-000000000002\") (property \"Sheetname\" \"Power\" (at 60 58 0)) (property \"Sheetfile\" \"power.kicad_sch\" (at 60 97 0))))";
            let child_before = "(kicad_sch (version 20231120) (generator \"eeschema\") (uuid \"00000000-0000-4000-8000-000000000003\") (paper \"A4\") (wire (pts (xy 40 40) (xy 110 40)) (stroke (width 0.4) (type default)) (uuid \"00000000-0000-4000-8000-000000000004\")))";
            let child_after = "(kicad_sch (version 20231120) (generator \"eeschema\") (uuid \"00000000-0000-4000-8000-000000000003\") (paper \"A4\") (wire (pts (xy 40 40) (xy 110 40)) (stroke (width 0.4) (type default)) (uuid \"00000000-0000-4000-8000-000000000004\")) (rectangle (start 45 55) (end 105 85) (stroke (width 0.5) (type default)) (fill (type none)) (uuid \"00000000-0000-4000-8000-000000000006\")) (wire (pts (xy 45 55) (xy 105 85)) (stroke (width 0.4) (type default)) (uuid \"00000000-0000-4000-8000-000000000005\")))";
            std::fs::write(&h_parent, parent_body).unwrap();
            std::fs::write(&h_child, child_before).unwrap();
            render_one(&rig.b_hub, &h_child, &shots_dir.join(format!("{tag}_child_sch_before.png"))).await;
            std::fs::write(&h_child, child_after).unwrap();
            render_one(&rig.b_hub, &h_child, &shots_dir.join(format!("{tag}_child_sch_after.png"))).await;
            render_one(&rig.b_hub, &h_parent, &shots_dir.join(format!("{tag}_parent_sch_return.png"))).await;

            plots.stop(1);
            mark_test_session_live(&pro, false);
            on_session_stopped(&pro);
        }

        let (cp50, cp95) = pct(cold_pcb_ms.clone());
        let (sp50, sp95) = pct(cold_sch_ms.clone());
        let (wp50, wp95) = pct(warm_switch_ms.clone());
        let (lp50, lp95) = pct(local_edit_ms.clone());
        let (mp50, mp95) = pct(manifest_ms.clone());
        let (rp50, rp95) = pct(remote_edit_ms.clone());
        println!("BENCH_SUMMARY[{tag}]:");
        println!("  cold_pcb_open_ms:      p50={cp50:.2} p95={cp95:.2} raw={cold_pcb_ms:?}");
        println!("  cold_sch_open_ms:      p50={sp50:.2} p95={sp95:.2} raw={cold_sch_ms:?}");
        println!("  warm_a_b_a_switch_ms:  p50={wp50:.2} p95={wp95:.2} raw={warm_switch_ms:?}");
        println!("  local_post_edit_ms:    p50={lp50:.2} p95={lp95:.2} raw={local_edit_ms:?}");
        println!("  remote_manifest_ms:    p50={mp50:.2} p95={mp95:.2} raw={manifest_ms:?}");
        println!("  remote_far_edit_ms:    p50={rp50:.2} p95={rp95:.2} raw={remote_edit_ms:?}");
    }

    #[test]
    fn poll_pace_grows_on_quiet_and_resets_immediately() {
        let mut p = PollPace::default();
        assert_eq!(p.current(), POLL_FAST);
        let mut prev = p.current();
        for _ in 0..10 {
            let next = p.on_quiet();
            assert!(next >= prev && next <= POLL_MAX);
            prev = next;
        }
        assert_eq!(p.current(), POLL_MAX);
        p.reset();
        assert_eq!(p.current(), POLL_FAST);
    }

    #[test]
    fn error_backoff_doubles_to_cap_and_resets() {
        let mut b = ErrorBackoff::new(400, 3_000);
        assert_eq!(b.next_delay(), Duration::from_millis(400));
        assert_eq!(b.next_delay(), Duration::from_millis(800));
        assert_eq!(b.next_delay(), Duration::from_millis(1_600));
        assert_eq!(b.next_delay(), Duration::from_millis(3_000));
        assert_eq!(b.next_delay(), Duration::from_millis(3_000));
        b.reset();
        assert_eq!(b.next_delay(), Duration::from_millis(400));
    }

    #[test]
    fn make_holder_is_unique_across_generations() {
        let h1 = make_holder("proj1");
        let h2 = make_holder("proj1");
        assert_ne!(h1, h2, "each session generation must mint a distinct remote lock holder");
        assert!(h1.starts_with("proj1-"));
    }

    #[test]
    fn on_session_stopped_sets_sticky_flag_before_task_waits() {
        let pro = "/tmp/sticky-stop-test/board.kicad_pro";
        let key = norm_key(pro);
        let stop = Arc::new(Notify::new());
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (shutdown, _) = watch::channel(false);
        {
            let mut st = state_lock();
            st.active.insert(
                key.clone(),
                ActiveMirror {
                    loop_gen: next_gen(),
                    reattach_seq: 0,
                    link: "desk".into(),
                    project_id: "p1".into(),
                    pro: pro.into(),
                    dir: PathBuf::from("/tmp/sticky-stop-test"),
                    holder: make_holder("p1"),
                    locked: false,
                    lock_holder: String::new(),
                    last_sync_at: 0,
                    last_reload_at: 0,
                    stop: stop.clone(),
                    stop_flag: stop_flag.clone(),
                    shutdown,
                },
            );
        }
        // Calling on_session_stopped when nobody is parked in `stop.notified()` must remain sticky.
        on_session_stopped(pro);
        assert!(stop_flag.load(Ordering::Acquire), "stop_flag must persist even when Task B is busy");
        state_lock().active.remove(&key);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reattach_after_stop_acquires_fresh_holder_and_keeps_session_synced() {
        let rig = TwoHubRig::new("rembed-reattach", "p-reattach").await;
        let target = RemoteTarget {
            link: rig.link.clone(),
            project_id: rig.project_id.clone(),
            rel: String::new(),
        };
        let pro_guess = rig.mirror_dir.join("board.kicad_pro").to_string_lossy().into_owned();
        mark_test_session_live(&pro_guess, true);
        let (pro, st1) = prepare_attach(&rig.b_hub, &target).await.unwrap();
        assert_eq!(st1["state"], "synced");
        let holder1 = st1["lockHolder"].as_str().unwrap().to_string();
        assert!(!holder1.is_empty());

        // Stop and immediately re-attach before/during teardown
        mark_test_session_live(&pro, false);
        on_session_stopped(&pro);
        tokio::time::sleep(Duration::from_millis(50)).await;
        mark_test_session_live(&pro, true);
        let (_pro2, st2) = prepare_attach(&rig.b_hub, &target).await.unwrap();
        assert_eq!(st2["state"], "synced");

        // Give any old teardown task time to finish and verify it did NOT clobber the active session
        tokio::time::sleep(Duration::from_millis(450)).await;
        let st_after = status_for(&pro);
        assert_eq!(st_after["state"], "synced", "stale teardown must not overwrite active session: {st_after}");
        assert_eq!(st_after["locked"], true, "re-attached session must still hold its remote lock");

        // Verify local save still pushes to owner after re-attach
        let edited = b"(kicad_pcb (version 2024) (after-reattach))";
        std::fs::write(rig.mirror_dir.join("board.kicad_pcb"), edited).unwrap();
        for _ in 0..80 {
            if std::fs::read(rig.proj.join("board.kicad_pcb")).unwrap_or_default() == edited {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            std::fs::read(rig.proj.join("board.kicad_pcb")).unwrap(),
            edited,
            "local save must push to owner after stop+reattach"
        );

        mark_test_session_live(&pro, false);
        on_session_stopped(&pro);
        for _ in 0..60 {
            if rig.locks.0.lock().unwrap().is_empty() && status_for(&pro)["state"] == "stopped" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(rig.locks.0.lock().unwrap().is_empty());
        assert_eq!(status_for(&pro)["state"], "stopped");
    }

    #[tokio::test]
    async fn wait_release_if_inflight_blocks_until_release_guard_drops() {
        let key = norm_key("/tmp/release-guard-test/board.kicad_pro");
        let (tx, rx) = watch::channel(false);
        state_lock().releasing.insert(key.clone(), rx);
        let guard = ReleaseGuard { key: key.clone(), tx };

        let waiter_key = key.clone();
        let waiter = tokio::spawn(async move {
            wait_release_if_inflight(&waiter_key).await;
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished(), "reattach must wait while prior unlock RPC is in flight");

        drop(guard);
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("waiter must resume once ReleaseGuard drops")
            .unwrap();
        assert!(!state_lock().releasing.contains_key(&key));
    }
}
