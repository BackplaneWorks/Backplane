//! SolidCraft in the desktop's CAD pane: one window program per project root, started and watched by the hub.
//!
//! Boundary with the client (`native/gpui/src/viewers/`): the hub does no window work (it may have no display). It starts
//! `solidcraft --control PORT --new-instance <file>` on the display the client names, publishes the pid at once (`starting`), and the
//! client takes that process's window into its pane by pid, as it does stock KiCad's. Detach and bring-back are the client's window
//! moves; the hub only records where the window is (`container`, `toplevel`: 0 when it floats on its own).
//!
//! The control channel is the hub's: it chooses the port and the token (`SOLIDCRAFT_CONTROL_TOKEN`, 256 random bits a launch), keeps
//! the program's token and port files under `<home>/solidcraft/control` and its settings under `<home>/solidcraft/settings`
//! (machine-local, never the person's own SolidCraft profile). Over it the hub opens files in the running window (`doc.open`: a
//! `viewer_show` of another part never restarts the program), asks whether it answers, and saves a design before closing it. The
//! agent's MCP bridge reaches the same window with [`control`]: what the agent models, the person sees.
//!
//! Info `editor.solidcraft.<digest(root)>` (JSON): `{state: stopped|installing|starting|ready|unresponsive|failed, pid, gen, file, root,
//! control_port, container, toplevel, version, reason, install_progress: {done, total}, runtime: {installed, path, source, ...}}`.
//! RPCs: `editor.solidcraft.{attach, open, detach, bring_back, close}`, each answering with that picture; `install {consent}` and
//! `runtime {}` (look for the programs again) are the machine's, not a project's.
use super::{flatpak, runtime};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex, OnceLock}, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// How long a started program has to open its control channel before the start is called failed.
pub const START_LIMIT: Duration = Duration::from_secs(90);
/// How many health checks in a row may go unanswered before the session says `unresponsive` (a long recompute holds the program's
/// window thread, so one silence is not a hang).
pub const SILENT_CHECKS: u32 = 3;

// Pure state & rules ----------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Session {
    pub root: String,
    /// The file the window shows (absolute; "" for a blank design).
    pub file: String,
    pub state: String,
    pub pid: u32,
    /// Counts starts for this root: a late answer about an earlier program is told from the one running.
    pub gen: u64,
    pub port: u16,
    pub token: String,
    pub container: u64,
    pub toplevel: u64,
    pub display: String,
    pub version: String,
    pub reason: String,
    /// The close was asked for: the exit that follows is `stopped`, not `failed`.
    pub closing: bool,
    pub silent: u32,
    /// The pane left it (another page, another project) and keeps its window for a quick return: when, in seconds since the epoch;
    /// 0 while it is in a pane or popped out. After [`parked_limit`], cleanup waits for a ready program so it can check for edits.
    pub parked_at: u64,
    /// Linked-machine project id (`<link>~<project_id>`) when `root` is a local sync mirror.
    pub remote: Option<String>,
    /// Sync state for remote mirrored sessions (`{state: syncing|synced|conflict|offline, ...}`).
    pub sync: Value,
    /// Live co-edit state for local or remote panes (`{state: editing|waiting_save|conflict, tool, file, reason}`).
    pub coedit: Value,
    /// A file requested while `state == "starting"` to open as soon as the control channel is ready.
    pub pending_file: String,
    /// Open document tabs tracked for instant A→B→A activation when on-disk content/stat is unchanged.
    /// Map: `path_key(file) -> TabState`. Always bypassed on `reload_file` or stamp change.
    pub open_tabs: HashMap<String, TabState>,
    /// `open_tabs`' keys, the least recently shown first: the tabs closed first when more than [`open_limit`] designs are open.
    pub tab_order: Vec<String>,
    /// Last `(file, stamp)` whose automatic disk reload was skipped due to real unsaved user edits
    /// (prevents retrying every watcher tick until the file changes again or user saves).
    pub skipped_reload_stamp: Option<(String, FileStamp)>,
    /// Preserved edited import tabs (`doc_id -> (original file path, baseline inspect_rev)`) that were
    /// kept open when a mid-import edit prevented closing the superseded tab during reload, so subsequent
    /// write guards continue to protect their source files (including revision-only edits when active).
    pub preserved_imports: HashMap<String, (String, Option<u64>)>,
    /// The folders a Flatpak's program was given (empty for any other: it sees them all).
    pub sees: Vec<PathBuf>,
}

/// File stat + optional fast content fingerprint for change detection on disk.
/// Hashing files <= 16 MiB prevents missing same-jiffy, same-length overwrites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub mtime: i64,
    pub mtime_nsec: i64,
    pub ctime: i64,
    pub ctime_nsec: i64,
    pub hash: Option<[u8; 8]>,
}

impl FileStamp {
    pub fn stat_tuple(&self) -> (u64, i64, i64, i64, i64) {
        (self.len, self.mtime, self.mtime_nsec, self.ctime, self.ctime_nsec)
    }
    pub fn same_content(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (self.hash, other.hash) {
            self.len == other.len && a == b
        } else {
            self.stat_tuple() == other.stat_tuple()
        }
    }
}

/// Per-tab tracking metadata for a file opened in an embedded SolidCraft window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabState {
    /// Original file path tracked for this tab (used for fail-closed inactive-tab lookup).
    pub file: String,
    pub stamp: FileStamp,
    pub doc_id: String,
    /// True when opened from an imported non-design format (.step, .stp, .iges, .igs, .stl, .3mf, .obj, .glb).
    pub is_import: bool,
    /// `document.revision` captured while clean (moves on any in-app edit, never on camera/selection).
    pub doc_rev: Option<u64>,
    /// `document.inspect` revision captured right after opening an import (detects edits without undo history).
    pub inspect_rev: Option<u64>,
}

/// Resolution chosen by the user on a SolidCraft co-edit dirty-buffer banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoeditDecision {
    /// User clicked "Save & Continue": save the open design and allow the agent edit to proceed.
    Save,
    /// User clicked "Keep Editing": leave unsaved edits alone and tell the agent to wait.
    Keep,
    /// User clicked "Reload": discard unsaved edits and revert to the saved/remote file.
    Reload,
}

/// Per-project meeting point of the agent calls that wait for the person and the person's answer in the banner.
/// Every call that waits when the answer comes gets it; a call that starts to wait later never gets an old one.
pub struct CoeditGate {
    answers: tokio::sync::watch::Sender<Option<CoeditDecision>>,
    /// What each waiting call shows (`{state: waiting_save, request, tool, file, document_id, reason}`), the newest last.
    asks: Mutex<Vec<Value>>,
}

/// One call's place in the queue; it waits for answers given after it joined.
pub struct CoeditTicket {
    pub request: u64,
    answers: tokio::sync::watch::Receiver<Option<CoeditDecision>>,
}

impl CoeditTicket {
    pub async fn answer(&mut self) -> CoeditDecision {
        loop {
            // (the gates live as long as the hub, so the sender is never gone)
            if self.answers.changed().await.is_err() { std::future::pending::<()>().await }
            if let Some(d) = *self.answers.borrow_and_update() { return d }
        }
    }
}

impl Default for CoeditGate {
    fn default() -> Self {
        Self::new()
    }
}

impl CoeditGate {
    pub fn new() -> Self {
        Self { answers: tokio::sync::watch::channel(None).0, asks: Mutex::new(Vec::new()) }
    }
    fn asks(&self) -> std::sync::MutexGuard<'_, Vec<Value>> { self.asks.lock().unwrap_or_else(|e| e.into_inner()) }
    /// Joins the queue with what the banner says of this call.
    pub fn ask(&self, mut shows: Value) -> CoeditTicket {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        shows["request"] = json!(request);
        let ticket = CoeditTicket { request, answers: self.answers.subscribe() };
        self.asks().push(shows);
        ticket
    }
    pub fn leave(&self, request: u64) { self.asks().retain(|a| a["request"] != request) }
    /// What the banner shows: the newest call that waits, Null when none does.
    pub fn shown(&self) -> Value { self.asks().last().cloned().unwrap_or(Value::Null) }
    pub fn resolve(&self, decision: CoeditDecision) {
        self.asks().clear();
        self.answers.send_replace(Some(decision));
    }
}

fn coedit_gates() -> &'static Mutex<HashMap<String, Arc<CoeditGate>>> {
    static G: OnceLock<Mutex<HashMap<String, Arc<CoeditGate>>>> = OnceLock::new();
    G.get_or_init(Default::default)
}

pub fn coedit_gate(root: &str) -> Arc<CoeditGate> {
    coedit_gates()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(path_key(root))
        .or_insert_with(|| Arc::new(CoeditGate::new()))
        .clone()
}

const HASH_STAMP_MAX: u64 = 16 << 20;

fn stat_only_stamp(path: &str) -> Option<(u64, i64, i64, i64, i64)> {
    use crate::plat::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()))
}

fn file_stamp(path: &str) -> Option<FileStamp> {
    let (len, mtime, mtime_nsec, ctime, ctime_nsec) = stat_only_stamp(path)?;
    let hash = if len <= HASH_STAMP_MAX {
        use sha2::{Digest, Sha256};
        std::fs::read(path).ok().map(|bytes| {
            let digest = Sha256::digest(&bytes);
            let mut out = [0u8; 8];
            out.copy_from_slice(&digest[..8]);
            out
        })
    } else {
        None
    };
    Some(FileStamp { len, mtime, mtime_nsec, ctime, ctime_nsec, hash })
}

fn ready_notifiers() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Notify>>> {
    static N: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Notify>>>> = OnceLock::new();
    N.get_or_init(Default::default)
}

fn ready_notifier(root: &str) -> Arc<tokio::sync::Notify> {
    ready_notifiers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(path_key(root))
        .or_insert_with(|| Arc::new(tokio::sync::Notify::new()))
        .clone()
}
impl Session {
    pub fn is_live(&self) -> bool { self.pid != 0 && matches!(self.state.as_str(), "starting" | "ready" | "unresponsive") }
    /// The picture clients read. The token never leaves the hub.
    pub fn to_json(&self, rt: &Value, install: &Value) -> Value {
        let installing = install["state"] == "running";
        let state = if !self.is_live() && installing { "installing" } else if self.state.is_empty() { "stopped" } else { &self.state };
        let mut v = json!({
            "state": state, "pid": self.pid, "gen": self.gen, "file": self.file, "root": self.root,
            "control_port": if self.is_live() { self.port } else { 0 }, "container": self.container, "toplevel": self.toplevel, "parked": self.parked_at != 0,
            "version": self.version, "reason": self.reason,
            "install_progress": {"done": install["done"].as_u64().unwrap_or(0), "total": install["total"].as_u64().unwrap_or(0), "note": install["note"], "state": install["state"]},
            "runtime": rt,
        });
        if let Some(ref rem) = self.remote {
            v["remote"] = json!(rem);
        }
        if !self.sync.is_null() {
            v["sync"] = self.sync.clone();
        }
        if !self.coedit.is_null() {
            v["coedit"] = self.coedit.clone();
        }
        v
    }
}
fn is_win_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || p.starts_with("\\\\")
}
fn is_abs_path(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with(['/', '\\']) || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\'))
}
/// Canonical lookup key for a path: separator-normalized, no trailing separator,
/// and ASCII-lowercased on Windows paths (case-sensitive on POSIX).
pub fn path_key(path: &str) -> String {
    let ci = cfg!(windows) || is_win_path(path);
    let mut s = if ci { path.replace('\\', "/") } else { path.to_string() };
    while s.len() > 1 && s.ends_with('/') && !(ci && s.len() == 3 && s.as_bytes()[1] == b':') {
        s.pop();
    }
    if ci {
        s.make_ascii_lowercase();
    }
    s
}
/// Whether `path` equals or lies inside `root` (case-insensitive and separator-normalized on Windows paths;
/// case-sensitive on POSIX).
pub fn path_under(path: &str, root: &str) -> bool {
    let r = path_key(root);
    let p = path_key(path);
    if r.is_empty() || p.len() < r.len() || path.split(['/', '\\']).any(|x| x == "..") || path.contains('\0') {
        return false;
    }
    if !p.starts_with(&r) {
        return false;
    }
    r.ends_with('/') || p.len() == r.len() || p.as_bytes()[r.len()] == b'/'
}
/// Whether two paths refer to the same location (case-insensitive and separator-normalized on Windows paths).
pub fn same_path(a: &str, b: &str) -> bool {
    path_key(a) == path_key(b)
}
// A second pane can ask for B and then A again while A is still starting.
fn queue_attach_file(s: &mut Session, file: &str) {
    if s.state != "starting" || file.is_empty() { return }
    if !same_path(file, &s.file) {
        s.pending_file = file.to_owned();
    } else if !s.pending_file.is_empty() && !same_path(file, &s.pending_file) {
        // The startup file is already right. Keep an explicit same-file refresh.
        s.pending_file.clear();
    }
}

/// Info key for a project root.
pub fn info_key(root: &str) -> String { format!("editor.solidcraft.{}", crate::files::kicad::kserve::digest(&path_key(root))) }
/// One spelling per folder: no trailing separator (preserving `/` and `C:\`).
pub fn norm_root(root: &str) -> String {
    let mut t = root;
    while t.len() > 1 && t.ends_with(['/', '\\']) && !(t.len() == 3 && t.as_bytes()[1] == b':') {
        t = &t[..t.len() - 1];
    }
    t.to_string()
}
/// The file a request names, absolute: as given when absolute, else under the root. Err for a name SolidCraft does not open or one
/// that climbs out of a relative path.
pub fn resolve_file(root: &str, file: &str) -> Result<String, String> {
    if file.is_empty() { return Ok(String::new()) }
    if !super::is_cad(file) { return Err(format!("{file} is not a file SolidCraft opens ({})", super::CAD_EXT.join(", "))) }
    let p = Path::new(file);
    if p.is_absolute() || is_abs_path(file) { return Ok(file.to_string()) }
    if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) { return Err(format!("{file} leaves the project folder")) }
    Ok(Path::new(root).join(p).to_string_lossy().into_owned())
}
/// The window program's arguments: the control port, a process of its own (never a tab in the person's own SolidCraft), the file.
pub fn argv(port: u16, file: &str) -> Vec<String> {
    let mut v = vec!["--control".to_string(), port.to_string(), "--new-instance".to_string()];
    if !file.is_empty() { v.push(file.to_string()); }
    v
}
/// One control request as its line: the token rides on every first (and here only) request of a connection.
pub fn request_line(id: u64, method: &str, params: &Value, token: &str) -> String { format!("{}\n", json!({"id": id, "method": method, "params": params, "token": token})) }
/// An engine command as the control channel takes it (`engine.execute`: a bare `doc.open` is an unknown method).
pub fn execute(command: &str, params: Value) -> (&'static str, Value) { ("engine.execute", json!({"command": command, "params": params})) }
/// A reply line read: Ok(result) or Err(the program's words).
pub fn parse_reply(line: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(line.trim()).map_err(|_| "SolidCraft's reply was not JSON".to_string())?;
    if v["ok"] == true { Ok(v["result"].clone()) } else { Err(v["error"].as_str().unwrap_or("SolidCraft refused the request").to_string()) }
}
/// What a health check does to a session: (changed, the state after).
pub fn health_step(s: &mut Session, answered: bool) -> bool {
    let before = s.state.clone();
    if answered { s.silent = 0; if s.state == "unresponsive" { s.state = "ready".into(); s.reason.clear(); } }
    else if s.state == "ready" { s.silent += 1; if s.silent >= SILENT_CHECKS { s.state = "unresponsive".into(); s.reason = "SolidCraft is not answering (it may be computing)".into(); } }
    s.state != before
}
/// What an exit does to a session: `stopped` when it was asked for or ended cleanly once ready (the person closed its window), else `failed` with why.
pub fn exit_step(s: &mut Session, code: Option<i32>, tail: &str) {
    let was_ready = matches!(s.state.as_str(), "ready" | "unresponsive");
    let clean = s.closing || (was_ready && code == Some(0));
    s.state = if clean { "stopped" } else { "failed" }.into();
    s.reason = if clean { if s.closing { "closed".into() } else { "SolidCraft was closed".into() } } else {
        let l = tail.lines().map(str::trim).rev().find(|l| !l.is_empty()).unwrap_or("");
        let how = code.map_or("was stopped by a signal".to_string(), |c| format!("exited with code {c}"));
        if l.is_empty() { format!("SolidCraft {how}") } else { format!("SolidCraft {how}: {}", l.chars().take(240).collect::<String>()) }
    };
    s.pid = 0; s.closing = false; s.silent = 0; s.container = 0; s.toplevel = 0; s.parked_at = 0; s.coedit = Value::Null;
}
/// How long a parked program is kept (`BACKPLANE_SOLIDCRAFT_IDLE_S`, default ten minutes).
pub fn parked_limit(env: Option<&str>) -> u64 { env.and_then(|v| v.trim().parse().ok()).unwrap_or(600) }
/// Remember which program was parked and when. The person can return while an earlier close waits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Parked { gen: u64, at: u64 }
/// None too while the program does not answer: it cannot be asked for unsaved edits then, also when it stopped answering while a close waited.
fn park_key(s: &Session) -> Option<Parked> {
    (s.state == "ready" && s.is_live() && !s.closing && s.parked_at != 0).then_some(Parked { gen: s.gen, at: s.parked_at })
}
fn parked_victims(sessions: &HashMap<String, Session>, now: u64, limit: u64) -> Vec<(String, Parked)> {
    // parked past the limit; and of the programs parked at once only the one parked last is kept for a quick return (each holds 5 to
    // 6 GB: a person going through three projects does not keep three windows)
    let mut parked: Vec<&Session> = sessions.values().filter(|s| park_key(s).is_some()).collect();
    parked.sort_by(|a, b| b.parked_at.cmp(&a.parked_at).then(a.root.cmp(&b.root)));
    let mut v: Vec<_> = parked.iter().enumerate().filter(|(i, s)| *i >= MAX_PARKED || now.saturating_sub(s.parked_at) >= limit).map(|(_, s)| (s.root.clone(), Parked { gen: s.gen, at: s.parked_at })).collect();
    v.sort(); v
}
/// How many programs may wait out of any pane at once (the most recently parked).
pub const MAX_PARKED: usize = 1;
fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

// Sessions ------------------------------------------------------------------------------------------------------------------

pub(crate) async fn may_lose_edits() -> bool {
    let roots: Vec<_> = sessions().lock().unwrap().values()
        .filter(|s| s.is_live()).map(|s| s.root.clone()).collect();
    dirty_in(roots).await
}

async fn dirty_in(roots: Vec<String>) -> bool {
    for root in roots {
        if !matches!(unsaved_docs_checked(&root).await, Ok(docs) if docs.is_empty()) { return true }
    }
    false
}

pub(crate) fn any_session_live() -> bool {
    sessions().lock().unwrap().values().any(|s| s.is_live() || s.state == "starting")
}
fn sessions() -> &'static Mutex<HashMap<String, Session>> { static S: OnceLock<Mutex<HashMap<String, Session>>> = OnceLock::new(); S.get_or_init(Default::default) }
fn with<R>(root: &str, f: impl FnOnce(&mut Session) -> R) -> R {
    let mut m = sessions().lock().unwrap();
    let s = m.entry(path_key(root)).or_insert_with(|| Session { root: norm_root(root), state: "stopped".into(), ..Default::default() });
    f(s)
}
fn snapshot(root: &str) -> Session { with(root, |s| s.clone()) }

/// The live window's control channel for a project root: what the agent's MCP bridge connects to
/// (`solidcraft-cli mcp --connect 127.0.0.1:<port> --token <token>`). None while no window is ready.
#[derive(Clone, Debug, PartialEq)]
pub struct Control { pub port: u16, pub token: String, pub file: String, sees: Vec<PathBuf> }
impl Control {
    /// Why a Flatpak's window cannot reach `file`, when it is outside the folders it was given.
    fn unseen(&self, file: &str) -> Option<String> {
        if self.sees.is_empty() || self.sees.iter().any(|d| path_under(file, &d.to_string_lossy())) { return None }
        Some(flatpak::unseen(file))
    }
}
pub fn control(root: &str) -> Option<Control> {
    let m = sessions().lock().unwrap();
    m.get(&path_key(root)).filter(|s| s.pid != 0 && matches!(s.state.as_str(), "ready" | "unresponsive")).map(|s| Control { port: s.port, token: s.token.clone(), file: s.file.clone(), sees: s.sees.clone() })
}
/// The folders the program keeps its control files and settings in, under the hub's home.
pub fn control_dir(home: &Path) -> PathBuf { home.join("solidcraft").join("control") }
pub fn settings_dir(home: &Path) -> PathBuf { home.join("solidcraft").join("settings") }
/// Its recovery files, crash reports and logs (`XDG_DATA_HOME`): the hub's, never the person's own SolidCraft's.
pub fn data_dir(home: &Path) -> PathBuf { home.join("solidcraft").join("data") }
/// SolidCraft's recovery directory under Backplane's isolated `XDG_DATA_HOME`.
pub fn recovery_dir(home: &Path) -> PathBuf { data_dir(home).join("solidcraft").join("recovery") }
/// Extract the save time and PID from a SolidCraft recovery filename (`<saved_at>-<pid>-<idx>.<ext>`).
fn recovery_owner(name: &str) -> Option<(u64, u32)> {
    let stem = name.split('.').next()?;
    let mut parts = stem.split('-');
    let ts = parts.next()?.parse::<u64>().ok()?;
    let pid = parts.next()?.parse::<u32>().ok()?;
    let _idx = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() || pid == 0 { return None }
    Some((ts, pid))
}
// Keep autosaves outside the folder SolidCraft scans at startup, including on
// hub shutdown (which can end the editor without saving).
const RECOVERY_KEEP_S: u64 = 14 * 24 * 60 * 60;
fn kept_dir(dir: &Path) -> PathBuf { dir.with_file_name("recovery-kept") }

/// Whether a program holds this recovery entry's lock file. The probe's own lock is given back with unlock, not by closing the file: a program the hub
/// starts at that moment has a copy of the open file until its exec, and would keep the lock. The entry's next file then counted as held and stayed behind.
fn held(lock: &Path) -> bool {
    std::fs::File::open(lock).is_ok_and(|f| match f.try_lock() {
        Ok(()) => { let _ = f.unlock(); false }
        Err(e) => matches!(e, std::fs::TryLockError::WouldBlock),
    })
}
/// Expire only archived entries. A failed move leaves the original for SolidCraft.
fn keep_recovery(dir: &Path, is_alive: impl Fn(u32) -> bool) -> usize {
    let kept = kept_dir(dir);
    let now = now_s();
    if kept.is_symlink() { return 0 }
    // The filename dates the session. The sidecar dates the actual save and
    // identifies the design. Leave incomplete, unreadable and untitled copies alone.
    let mut designs = HashMap::<String, Vec<(u64, PathBuf)>>::new();
    let regular = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() > 0);
    if let Ok(entries) = std::fs::read_dir(&kept) {
        for e in entries.flatten() {
            let meta = e.path();
            if meta.extension().is_none_or(|ext| ext != "json") || !regular(&meta) { continue }
            let Some(id) = meta.file_stem().and_then(|s| s.to_str()) else { continue };
            if id.contains('.') || recovery_owner(id).is_none() { continue }
            let Some(entry) = std::fs::read(&meta).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
            let Some(path) = entry["path"].as_str().filter(|p| !p.is_empty()) else { continue };
            let Some(saved) = entry["saved_at"].as_u64() else { continue };
            if entry["id"] != id || !["sc", "solidcraft"].iter().any(|ext| regular(&meta.with_extension(ext))) { continue }
            designs.entry(path.to_owned()).or_default().push((saved, meta));
        }
    }
    for copies in designs.values_mut() {
        copies.sort_unstable_by(|a, b| b.cmp(a));
        for (saved, meta) in copies.iter().skip(5) {
            if now.saturating_sub(*saved) <= RECOVERY_KEEP_S { continue }
            for ext in ["sc", "solidcraft", "drawings", "lock", "json"] {
                let _ = std::fs::remove_file(meta.with_extension(ext));
            }
        }
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut moved = 0;
    for e in entries.flatten() {
        if !e.file_type().is_ok_and(|ft| ft.is_file()) { continue }
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((_, pid)) = recovery_owner(&name) else { continue };
        // (a sandboxed program's pid says nothing here; every SolidCraft holds its entry's lock file while it runs)
        if is_alive(pid) || held(&dir.join(name.split('.').next().unwrap_or("")).with_extension("lock")) { continue }
        let dst = kept.join(e.file_name());
        if std::fs::create_dir_all(&kept).is_err() || !matches!(dst.symlink_metadata(), Err(err) if err.kind() == std::io::ErrorKind::NotFound) { continue }
        if std::fs::rename(e.path(), &dst).is_ok() { moved += 1 }
    }
    if moved > 0 { eprintln!("solidcraft embed: kept {moved} recovery file(s) in {}", kept.display()); }
    moved
}
/// Remove stale dead-PID recovery entries from Backplane's isolated SolidCraft recovery folder.
/// SolidCraft marks a design it holds open with `.~<name>.sc.lock` beside it (JSON with the holder's `host` and `pid`). A program that
/// ended without closing its designs (the hub stopped it, it crashed) leaves them, and the next window opening that design says "A stale
/// lock ... was removed". Removes the locks under the root's CAD folders held by a process of this computer that is no longer running;
/// a live holder's, another computer's or an unreadable one is left alone. Returns how many were removed.
pub fn prune_dead_locks_with(root: &Path, is_alive: impl Fn(u32) -> bool) -> usize {
    let host = crate::plat::hub::hostname();
    let mut n = 0;
    let mut dirs: Vec<PathBuf> = vec![root.to_path_buf()];
    for d in super::catalog::SOURCE_DIRS.iter().chain(super::catalog::BUILD_DIRS) { dirs.push(root.join(d)); }
    let mut i = 0;
    while i < dirs.len() && i < 4096 {
        let dir = dirs[i].clone(); i += 1;
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() { if !name.starts_with('.') && dir != root { dirs.push(e.path()); } continue }
            if !(name.starts_with(".~") && name.ends_with(".lock")) { continue }
            let Ok(v) = std::fs::read_to_string(e.path()).map(|t| serde_json::from_str::<Value>(&t).unwrap_or(Value::Null)) else { continue };
            let pid = v["pid"].as_u64().unwrap_or(0) as u32;
            let ours = v["host"].as_str().is_some_and(|h| h.eq_ignore_ascii_case(&host)) && v["process_exe"].as_str().is_some_and(|x| x.contains("solidcraft"));
            if pid != 0 && ours && !is_alive(pid) && std::fs::remove_file(e.path()).is_ok() { n += 1; }
        }
    }
    n
}
pub fn prune_dead_locks(root: &str) -> usize { prune_dead_locks_with(Path::new(root), |p| crate::plat::proc::alive(p) || flatpak::pid_inside(p)) }
pub fn keep_stale_recovery(home: &Path) -> usize {
    keep_recovery(&recovery_dir(home), crate::plat::proc::alive)
}
/// Archive recovery entries belonging to a specific exited embedded SolidCraft `pid`.
pub fn keep_pid_recovery(home: &Path, pid: u32) -> usize {
    if pid == 0 { return 0 }
    keep_recovery(&recovery_dir(home), |p| p != pid)
}
/// The environment every SolidCraft the hub starts gets (the window program and the agent's `solidcraft-cli` alike, so they share
/// one settings and recovery folder): its folders under the hub's home, no usage statistics, no update check.
pub fn data_env(home: &Path) -> Vec<(&'static str, std::ffi::OsString)> {
    vec![("SOLIDCRAFT_SETTINGS_DIR", settings_dir(home).into()), ("SOLIDCRAFT_CONTROL_DIR", control_dir(home).into()), ("XDG_DATA_HOME", data_dir(home).into()),
        ("SOLIDCRAFT_NO_TELEMETRY", "1".into()), ("SOLIDCRAFT_UPDATE_CHECK", "0".into())]
}
/// The settings a first start gets, as SolidCraft's own file holds them (a map of names to texts; `solidcraft.prefs` is JSON, and
/// what it leaves out keeps its default). Without them a first start asks how to import a STEP in a dialog nobody can answer in a
/// headless run (seen with 0.50.0: the model never loads), and shows a statistics notice and donation and chat buttons in the pane.
pub fn seed_text() -> String {
    let prefs = json!({"preferences": {"ask_import_options": false, "show_discord_button": false, "show_donate_button": false, "check_updates": false, "usage_statistics": false, "show_home_on_startup": false, "keep_unsaved_also_asks": false, "keep_unsaved_in_browser": false, "ai_permissions": "ask"}});
    let stats = json!({"install_id": "", "notice_ok": true, "days": {}, "forget": []});
    let q = |v: &Value| Value::String(v.to_string()).to_string();
    format!("{{\n    \"solidcraft.prefs\": {},\n    \"usage_statistics\": {},\n}}\n", q(&prefs), q(&stats))
}
/// Old Backplane launches forced the Assistant to "all". In 0.79 that also grants
/// installed agents file access outside Allowed folders. Change only that default
/// in the embedded profile. app.ron stores the preferences as a quoted JSON string.
fn migrate_assistant(text: &str) -> Option<String> {
    for line in text.lines() {
        let Some(raw) = line.trim().strip_prefix("\"solidcraft.prefs\":") else { continue };
        let raw = raw.trim().trim_end_matches(',');
        let inner = serde_json::from_str::<String>(raw).ok()?;
        let mut prefs = serde_json::from_str::<Value>(&inner).ok()?;
        if prefs["preferences"]["ai_permissions"] != "all" { return None }
        prefs["preferences"]["ai_permissions"] = json!("ask");
        let updated = line.replacen(raw, &Value::String(prefs.to_string()).to_string(), 1);
        return Some(text.replacen(line, &updated, 1));
    }
    None
}

/// Seed the private profile and migrate its old permission default once. The pane
/// and tool discovery can both start first, so serialize the check and both writes.
pub fn seed_settings(home: &Path) -> Result<(), String> {
    for d in [control_dir(home), settings_dir(home), data_dir(home)] {
        std::fs::create_dir_all(&d).map_err(|e| format!("Could not make {}: {e}", d.display()))?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)); }
    }
    static SEED: Mutex<()> = Mutex::new(());
    let _guard = SEED.lock().unwrap_or_else(|e| e.into_inner());
    let f = settings_dir(home).join("app.ron");
    let marker = settings_dir(home).join(".backplane-assistant-079");
    let write = |file: &Path, data: &str| crate::files::syncsafe::write_atomic(file, data.as_bytes())
        .map_err(|e| format!("Could not write {}: {e}", file.display()));
    if !f.exists() {
        write(&f, &seed_text())?;
    } else if !marker.exists() {
        let text = std::fs::read_to_string(&f).map_err(|e| format!("Could not read {}: {e}", f.display()))?;
        if let Some(updated) = migrate_assistant(&text) { write(&f, &updated)?; }
    }
    if !marker.exists() { write(&marker, "1\n")?; }
    Ok(())
}

/// One request on a connection of its own; `limit` bounds connect, send and the reply.
pub async fn call(port: u16, token: &str, method: &str, params: Value, limit: Duration) -> Result<Value, String> {
    if crate::copy::on() { return Err("a hub on a copied log does not control SolidCraft".into()) }
    let line = request_line(1, method, &params, token);
    let io = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.map_err(|e| format!("no SolidCraft is listening on port {port}: {e}"))?;
        let _ = s.set_nodelay(true);
        s.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
        let mut r = BufReader::new(s); let mut reply = String::new();
        // event lines (no id) are not ours; the first line with an id, or a refusal, is
        loop {
            reply.clear();
            if r.read_line(&mut reply).await.map_err(|e| e.to_string())? == 0 { return Err("SolidCraft closed the connection".to_string()) }
            let v: Value = serde_json::from_str(reply.trim()).unwrap_or(Value::Null);
            if v.get("event").is_some() && v.get("id").is_none() { continue }
            return parse_reply(&reply)
        }
    };
    tokio::time::timeout(limit, io).await.map_err(|_| format!("SolidCraft did not answer {method} within {} s", limit.as_secs()))?
}
/// An engine command in the live window of `root`.
pub async fn command(root: &str, cmd: &str, params: Value, limit: Duration) -> Result<Value, String> {
    command_on(root, cmd, params, None, limit).await
}

/// The target belongs to engine.execute, outside the command's own parameters.
/// A discard with multiple tabs open must identify the design losing its edits.
async fn command_on(root: &str, cmd: &str, params: Value, document: Option<&str>, limit: Duration) -> Result<Value, String> {
    let c = control(root).ok_or("SolidCraft is not open for this project")?;
    let unseen = params["path"].as_str().and_then(|f| c.unseen(f));
    // (a save there would be answered with "ok" and be gone with the sandbox)
    if let Some(why) = unseen.clone().filter(|_| cmd == "file.save_as") { return Err(why) }
    let (m, mut p) = execute(cmd, params);
    if let Some(id) = document.filter(|id| !id.is_empty()) { p["document"] = json!(id); }
    call(c.port, &c.token, m, p, limit).await.map_err(|why| unseen.map_or(why.clone(), |note| format!("{why}. {note}")))
}
/// What the person is told when there is no window program to start.
fn not_usable(rt: &runtime::Runtime) -> String { rt.problem().unwrap_or("SolidCraft is not installed").to_string() }

async fn publish(hub: &Arc<Hub>, root: &str) -> Value {
    let info = hub.info_now();
    let read = |k: &str| info[k].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(Value::Null);
    let (mut rt, install) = (read("solidcraft.runtime"), read("solidcraft.install"));
    if rt.is_null() { rt = runtime::publish(hub).await.to_json(); }
    let v = snapshot(root).to_json(&rt, &install);
    hub.set_info(&info_key(root), &v.to_string()).await;
    v
}
fn free_port() -> Result<u16, String> { std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| format!("no free port for SolidCraft's control channel: {e}")) }
fn new_token() -> Result<String, String> { let mut b = [0u8; 32]; crate::plat::fs::random(&mut b).map_err(|_| "no secure random source".to_string())?; Ok(hex::encode(b)) }

/// Start the window program for `root` showing `file`, and watch it: its control channel answering makes it `ready`, its exit
/// `stopped` or `failed`. Returns once the pid is published (`starting`).
/// Per project root: `start` is held across a start or a close (attach, bring back, close), so two requests at once can never start
/// two programs (5 to 6 GB each) for one project; `docs` across a document switch (the eviction of old tabs and the open of the new one).
#[derive(Default)]
pub struct RootLocks { pub start: tokio::sync::Mutex<()>, pub docs: tokio::sync::Mutex<()> }
pub fn root_locks(root: &str) -> Arc<RootLocks> {
    static L: OnceLock<Mutex<HashMap<String, Arc<RootLocks>>>> = OnceLock::new();
    L.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).entry(path_key(root)).or_default().clone()
}
async fn spawn(hub: &Arc<Hub>, root: &str, file: &str, display: &str, container: u64, toplevel: u64) -> Result<(), String> {
    // never a second program for a root whose program is alive (a start that lost a race, a stale request): the live one is kept
    let live = snapshot(root); if live.is_live() && crate::plat::proc::alive(live.pid) { return Ok(()) }
    // locks an earlier program of this computer left on the project's designs (it was killed, or crashed): removed before a new one opens them
    { let r = root.to_string(); let _ = tokio::task::spawn_blocking(move || prune_dead_locks(&r)).await; }
    let rt = { let h = hub.cfg.home.clone(); tokio::task::spawn_blocking(move || runtime::find(&h)).await.unwrap_or_default() };
    let gui = rt.gui.clone().ok_or_else(|| if rt.cli.is_some() { "This computer has SolidCraft's command-line program but not its window program".to_string() } else { not_usable(&rt) })?;
    let (port, token) = (free_port()?, new_token()?);
    let home = hub.cfg.home.clone();
    {
        let h = home.clone();
        tokio::task::spawn_blocking(move || {
            seed_settings(&h)?;
            keep_stale_recovery(&h);
            Ok::<_, String>(())
        }).await.map_err(|e| e.to_string())??;
    }
    let spawn_stamp = (!file.is_empty()).then(|| file_stamp(file)).flatten();
    // the pane takes an X11 window in (Linux): the program is kept off Wayland, as KiCad is
    let mut env = data_env(&home); env.push(("WINIT_UNIX_BACKEND", "x11".into()));
    // what a sandboxed one sees: the project, the file's own folder, and the agent session's (it draws and keeps checkpoints there)
    let session = home.join("solidcad").join(crate::files::kicad::kserve::digest(&norm_root(root)));
    let mut sees = vec![PathBuf::from(root), session];
    if !file.is_empty() && !path_under(file, root) { sees.extend(flatpak::around(Path::new(file))) }
    let run = flatpak::launch(&gui, &flatpak::Start { env: &env, dirs: &sees, cwd: Some(Path::new(root)), window: true, ends: false });
    if run.sandboxed { let _ = std::fs::create_dir_all(&sees[1]); } else { sees.clear() }
    let sandboxed = run.sandboxed;
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &run.program);
    c.args(&run.args).args(argv(port, file)).current_dir(root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped())
        .env("SOLIDCRAFT_CONTROL_TOKEN", &token).envs(run.env)
        .env_remove("WAYLAND_DISPLAY").env_remove("SOLIDCRAFT_CONTROL_PORT");
    if !display.is_empty() { c.env("DISPLAY", display); }
    crate::plat::proc::own_group_tokio(&mut c);
    let mut child = c.spawn().map_err(|e| format!("Could not start {}: {e}", gui.display()))?;
    let pid = child.id().unwrap_or(0);
    let gen = with(root, |s| {
        let gen = s.gen + 1;
        let (remote, sync) = (s.remote.clone(), s.sync.clone());
        *s = Session { root: s.root.clone(), file: file.to_string(), state: "starting".into(), pid, gen, port, token: token.clone(), container, toplevel, display: display.to_string(), version: rt.version.clone(), remote, sync, sees, ..Default::default() };
        // Capture pre-spawn file stamp immediately so disk edits landing while SolidCraft boots are detected on ready.
        if let Some(st) = spawn_stamp {
            let key = path_key(file);
            record_tab(s, &key, TabState {
                file: file.to_string(),
                stamp: st,
                doc_id: String::new(),
                is_import: super::is_import(file),
                doc_rev: None,
                inspect_rev: None,
            });
        }
        gen
    });
    publish(hub, root).await;
    // stderr: its last lines say why a start failed
    let tail = Arc::new(Mutex::new(std::collections::VecDeque::<String>::new()));
    if let Some(e) = child.stderr.take() {
        let tail = tail.clone();
        tokio::spawn(async move { let mut l = BufReader::new(e).lines(); while let Ok(Some(line)) = l.next_line().await { let mut t = tail.lock().unwrap(); if t.len() >= 20 { t.pop_front(); } t.push_back(line); } });
    }
    // ready: the control channel answers (fast exponential backoff: 15 -> 25 -> 40 -> 60 -> 100 ms)
    { let (hub, root, token) = (hub.clone(), root.to_string(), token.clone()); tokio::spawn(async move {
        let t0 = std::time::Instant::now();
        let mut delay_ms = 15u64;
        loop {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            delay_ms = match delay_ms { 15 => 25, 25 => 40, 40 => 60, _ => 100 };
            if with(&root, |s| s.gen != gen || s.state != "starting") { ready_notifier(&root).notify_waiters(); return }
            match call(port, &token, "control.capabilities", json!({}), Duration::from_secs(5)).await {
                Ok(_) => {
                    // Hold `locks.docs` across state->ready transition and startup follow-up so no concurrent
                    // `editor.solidcraft.open` / watcher / startup `file.save_as` can race ahead of `pending_file`
                    // or startup import baseline capture.
                    let locks = root_locks(&root);
                    let _docs = locks.docs.lock().await;
                    let pending = with(&root, |s| {
                        if s.gen == gen && s.state == "starting" {
                            s.state = "ready".into();
                            let p = std::mem::take(&mut s.pending_file);
                            (true, p, s.file.clone())
                        } else {
                            (false, String::new(), String::new())
                        }
                    });
                    if pending.0 {
                        let (_, pending_file, init_file) = pending;
                        if !pending_file.is_empty() {
                            let fresh = super::is_design(&pending_file) && !Path::new(&pending_file).exists();
                            let _ = if fresh { new_in(&hub, &root, &pending_file).await } else { open_in(&hub, &root, &pending_file).await };
                        } else if !init_file.is_empty() {
                            if is_disk_changed(&root, &init_file) {
                                let _ = open_in_mode(&hub, &root, &init_file, true, false).await;
                            } else if super::is_import(&init_file) {
                                capture_startup_import_baseline(&root, &init_file).await;
                            }
                        }
                        ready_notifier(&root).notify_waiters();
                        publish(&hub, &root).await;
                        drop(_docs);
                        monitor_ready(&hub, &root, gen, port, &token).await;
                    }
                    return
                }
                Err(_) if t0.elapsed() < START_LIMIT => {}
                Err(why) => {
                    // never answered: stopped, and the exit says failed with this reason
                    let hit = with(&root, |s| if s.gen == gen && s.state == "starting" { s.reason = format!("SolidCraft did not open its control channel within {} s ({why})", START_LIMIT.as_secs()); Some(s.pid) } else { None });
                    ready_notifier(&root).notify_waiters();
                    if let Some(pid) = hit { crate::plat::proc::kill_group(pid, 15); }
                    return
                }
            }
        }
    }); }
    // its exit
    { let (hub, root, home) = (hub.clone(), root.to_string(), home.clone()); tokio::spawn(async move {
        let status = crate::proc::wait(&mut child).await;
        if sandboxed { flatpak::end_group(pid).await }
        let code = status.ok().and_then(|s| s.code());
        tokio::time::sleep(Duration::from_millis(50)).await; // the last stderr lines
        let tail = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
        let (ours, clean_exit) = with(&root, |s| {
            if s.gen != gen { return (false, false) }
            let kept = std::mem::take(&mut s.reason);
            let was_closing = s.closing;
            exit_step(s, code, &tail);
            if s.state == "failed" && kept.contains("control channel") { s.reason = kept; }
            (true, was_closing || s.state == "stopped")
        });
        if ours && pid != 0 {
            let h = home.clone();
            let moved = tokio::task::spawn_blocking(move || if sandboxed { keep_stale_recovery(&h) } else { keep_pid_recovery(&h, pid) }).await.unwrap_or(0);
            if !clean_exit && moved > 0 {
                with(&root, |s| if s.gen == gen && s.state == "failed" {
                    s.reason.push_str(&format!(" Look for a recovered .sc file in {}.", kept_dir(&recovery_dir(&home)).display()));
                });
            }
        }
        // the design locks it left (stopped by the hub, or crashed): gone, so the next window does not report them stale
        { let r = root.clone(); let n = tokio::task::spawn_blocking(move || prune_dead_locks(&r)).await.unwrap_or(0); if n > 0 { eprintln!("solidcraft embed: {root}: removed {n} design lock(s) left by pid {pid}"); } }
        if ours { publish(&hub, &root).await; }
    }); }
    Ok(())
}
/// Info extracted from an opened/activated document tab.
struct ActiveDocInfo {
    doc_id: String,
    has_backing_path: bool,
    dirty: bool,
}

/// True ONLY when a `document.list` entry explicitly declares an unbacked document
/// (`"path": null` or `"path": ""`). Missing `"path"` or malformed types fail closed (`false`).
fn is_explicitly_unbacked(doc: &Value) -> bool {
    matches!(doc.get("path"), Some(Value::Null))
        || matches!(doc.get("path").and_then(Value::as_str), Some(""))
}

/// Establish startup import `doc_id` and baseline `inspect_rev` so later revision-only edits
/// (even without undo history) are never missed when the initial file was passed on argv.
async fn capture_startup_import_baseline(root: &str, file: &str) {
    if !super::is_import(file) {
        return;
    }
    if let Ok(Some(lt)) = find_live_tab(root, file, None, true).await {
        if lt.active && !lt.has_backing_path {
            let rev = if lt.dirty {
                inspect_active_unsaved(root, Some(file), None).await.ok().and_then(|(_, r)| r)
            } else {
                None
            };
            let key = path_key(file);
            with(root, |s| {
                if let Some(t) = s.open_tabs.get_mut(&key) {
                    if !lt.doc_id.is_empty() {
                        t.doc_id = lt.doc_id.clone();
                    }
                    if t.inspect_rev.is_none() {
                        t.inspect_rev = rev;
                    }
                }
            });
        }
    }
}

/// Ensure the newly opened document tab is active and any Start page is dismissed.
/// Returns `Ok(Some(ActiveDocInfo))` when known (so A→B→A switches can activate the open tab directly
/// and import tabs without a backing path are recognized), or `Err` if activation fails.
/// `exclude_ids` prevents the stem fallback from re-matching an existing/superseded tab on import reload.
async fn ensure_active_doc_info_excluding(
    root: &str,
    open_reply: &Value,
    file: &str,
    exclude_ids: &std::collections::HashSet<String>,
) -> Result<Option<ActiveDocInfo>, String> {
    if let Some(doc_id) = open_reply.get("document_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if exclude_ids.contains(doc_id) {
            return Ok(None);
        }
        if open_reply.get("active").and_then(Value::as_bool) != Some(true) {
            command(root, "document.activate", json!({"document_id": doc_id}), Duration::from_secs(10))
                .await
                .map_err(|why| format!("SolidCraft could not activate {file}: {why}"))?;
        }
        let has_backing_path = open_reply
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| !p.is_empty() && super::is_design(p))
            || !super::is_import(file);
        let dirty = open_reply.get("dirty").and_then(Value::as_bool).unwrap_or(false);
        return Ok(Some(ActiveDocInfo { doc_id: doc_id.to_string(), has_backing_path, dirty }));
    }
    let Ok(list) = command(root, "document.list", json!({}), Duration::from_secs(5)).await else { return Ok(None) };
    let start_page = list.get("start_page").and_then(Value::as_bool).unwrap_or(false);
    let Some(docs) = list.get("documents").and_then(Value::as_array) else { return Ok(None) };
    let stem = super::catalog::stem(file);
    let not_excluded = |d: &&Value| {
        d.get("document_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .is_some_and(|id| !exclude_ids.contains(id))
    };
    let target = docs.iter().rev().find(|d| {
        not_excluded(d)
            && d.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty() && same_path(p, file))
    }).or_else(|| {
        if stem.is_empty() { return None; }
        // Only match unbacked tabs (`path: null`) by stem, excluding previously known tabs,
        // preferring the active tab so another same-named tab is never misidentified as the reload target.
        let unbacked_stem = |d: &&Value| {
            not_excluded(d)
                && is_explicitly_unbacked(d)
                && d.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(&stem))
        };
        docs.iter().rev().find(|d| unbacked_stem(d) && d.get("active").and_then(Value::as_bool).unwrap_or(false))
            .or_else(|| docs.iter().rev().find(unbacked_stem))
    });
    if let Some(doc) = target {
        let active = doc.get("active").and_then(Value::as_bool).unwrap_or(false);
        let Some(id) = doc.get("document_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) else { return Ok(None) };
        let has_backing_path = doc.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty());
        let dirty = doc.get("dirty").and_then(Value::as_bool).unwrap_or(false)
            || doc.get("modified").and_then(Value::as_bool).unwrap_or(false);
        if !active || start_page {
            command(root, "document.activate", json!({"document_id": &id}), Duration::from_secs(10))
                .await
                .map_err(|why| format!("SolidCraft could not activate {file}: {why}"))?;
        }
        return Ok(Some(ActiveDocInfo { doc_id: id, has_backing_path, dirty }));
    }
    Ok(None)
}

async fn ensure_active_doc_info(root: &str, open_reply: &Value, file: &str) -> Result<Option<ActiveDocInfo>, String> {
    ensure_active_doc_info_excluding(root, open_reply, file, &std::collections::HashSet::new()).await
}

async fn ensure_active_doc(root: &str, open_reply: &Value, file: &str) -> Result<Option<String>, String> {
    Ok(ensure_active_doc_info(root, open_reply, file).await?.map(|i| i.doc_id))
}

/// Inspect the active document via `document.inspect` to classify real unsaved user edits
/// versus an untouched imported file (`.step`, `.stp`, `.iges`, `.stl`, `.3mf`, `.obj`, `.glb`).
/// Returns `Ok((has_real_edits, inspect_revision))` or `Err(why)` (fail closed).
async fn inspect_active_unsaved(
    root: &str,
    opened_file: Option<&str>,
    baseline_rev: Option<u64>,
) -> Result<(bool, Option<u64>), String> {
    let val = command(
        root,
        "document.inspect",
        json!({"measure": false, "timeline": false, "bodies": false}),
        Duration::from_secs(5),
    )
    .await
    .map_err(|why| format!("could not inspect active SolidCraft document: {why}"))?;
    let has_edits = super::has_unsaved_user_edits(&val, opened_file, baseline_rev)?;
    let rev = val.get("revision").and_then(Value::as_u64);
    Ok((has_edits, rev))
}

/// Live tab info for `file` queried directly from SolidCraft's `document.list`.
#[derive(Debug)]
struct LiveTab {
    doc_id: String,
    active: bool,
    dirty: bool,
    has_backing_path: bool,
}

async fn find_live_tab(
    root: &str,
    file: &str,
    tracked_doc_id: Option<&str>,
    allow_active_stem_match: bool,
) -> Result<Option<LiveTab>, String> {
    let list = command(root, "document.list", json!({}), Duration::from_secs(5))
        .await
        .map_err(|why| format!("could not verify open tabs in SolidCraft before reload: {why}"))?;
    let docs = list
        .get("documents")
        .and_then(Value::as_array)
        .ok_or_else(|| "SolidCraft document.list reply did not contain a documents array".to_string())?;
    let stem = super::catalog::stem(file);
    let doc = docs
        .iter()
        .rev()
        .find(|d| d.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty() && same_path(p, file)))
        .or_else(|| {
            let tid = tracked_doc_id.filter(|id| !id.is_empty())?;
            // Never match by stale `doc_id` if the tab was later Saved As a different file path.
            docs.iter().rev().find(|d| {
                d.get("document_id").and_then(Value::as_str) == Some(tid)
                    && d.get("path")
                        .and_then(Value::as_str)
                        .is_none_or(|p| p.is_empty() || same_path(p, file))
            })
        })
        .or_else(|| {
            if !allow_active_stem_match || !super::is_import(file) || stem.is_empty() {
                return None;
            }
            docs.iter().rev().find(|d| {
                d.get("active").and_then(Value::as_bool).unwrap_or(false)
                    && d.get("path").and_then(Value::as_str).is_none_or(str::is_empty)
                    && d.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(&stem))
            })
        });
    let Some(doc) = doc else {
        return Ok(None);
    };
    let doc_id = doc.get("document_id").and_then(Value::as_str).unwrap_or("").to_string();
    let active = doc.get("active").and_then(Value::as_bool).unwrap_or(false);
    // Fail closed if `dirty` / `modified` is missing from `document.list`.
    let dirty = doc
        .get("dirty")
        .and_then(Value::as_bool)
        .or_else(|| doc.get("modified").and_then(Value::as_bool))
        .ok_or_else(|| "SolidCraft document.list entry lacked a dirty flag".to_string())?;
    let has_backing_path = doc.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty());
    Ok(Some(LiveTab { doc_id, active, dirty, has_backing_path }))
}

/// Extract a `view.apply`-compatible camera object from a `ui.camera` control reply.
/// Strips `up` because `view.apply` refuses it (the up axis comes from design settings).
pub fn sanitize_camera_for_apply(val: &Value) -> Option<Value> {
    let cam = val
        .get("camera")
        .or_else(|| val.get("target").is_some().then_some(val))?;
    let mut obj = cam.as_object()?.clone();
    if obj.get("target").and_then(Value::as_array).is_none_or(|a| a.len() != 3)
        || !obj.get("yaw").is_some_and(Value::is_number)
        || !obj.get("pitch").is_some_and(Value::is_number)
        || !obj.get("distance").and_then(Value::as_f64).is_some_and(|d| d > 0.0 && d.is_finite())
    {
        return None;
    }
    obj.remove("up");
    Some(Value::Object(obj))
}

async fn capture_camera(root: &str) -> Option<Value> {
    let c = control(root)?;
    let reply = call(c.port, &c.token, "ui.camera", json!({}), Duration::from_secs(2)).await.ok()?;
    sanitize_camera_for_apply(&reply)
}

async fn restore_camera(root: &str, camera: Value) {
    let _ = command(root, "view.apply", json!({"camera": camera}), Duration::from_secs(5)).await;
}

/// Ask the live window to show `file` (a tab of its own, made active). The session's `file` follows on success.
/// - When `force_reload` is false and `file` is already open in a tab with identical on-disk content/stat,
///   activates that tab directly (`document.activate`) without re-parsing/re-tessellating from disk.
/// - When `force_reload` is true or the file changed on disk while already open in a tab, verifies the
///   actual live tab via `document.list` (failing closed on lookup/malformed errors):
///   - For designs with a backing file path (`.sc`), refuses to overwrite unsaved edits (`dirty == true`
///     unless `discard_dirty` is explicitly true), activates an inactive tab, preserves the viewport camera
///     across `file.revert_saved`, and propagates any revert error.
///   - For imported non-design files without a backing path (`.step`, `.stp`, `.iges`, `.stl`, `.3mf`,
///     `.obj`, `.glb`), SolidCraft marks them `dirty: true, path: null` on import and rejects `file.revert_saved`.
///     We verify via `document.inspect` that the import has no real user edits (failing closed on errors
///     unless `discard_dirty` is true), re-import via `doc.open`, close the superseded untouched import tab
///     with `document.close {discard: true}`, and preserve the viewport camera.
async fn open_in_mode(
    hub: &Arc<Hub>,
    root: &str,
    file: &str,
    force_reload: bool,
    discard_dirty: bool,
) -> Result<(), String> {
    let stamp = file_stamp(file);
    let key = path_key(file);
    let tracked = with(root, |s| {
        let same_active = same_path(&s.file, file);
        let tab = s.open_tabs.get(&key).cloned();
        (same_active, tab)
    });
    if !force_reload {
        if let (Some(cur_stamp), Some(tab)) = (stamp, &tracked.1) {
            if tab.stamp.same_content(&cur_stamp) {
                if !tab.doc_id.is_empty() {
                    // Verify `tab.doc_id` still belongs to `file` (not Saved As another path in the GUI)
                    // before taking the unchanged-file fast activation path.
                    let still_matches = matches!(
                        find_live_tab(root, file, Some(&tab.doc_id), false).await?,
                        Some(lt) if lt.doc_id == tab.doc_id
                    );
                    if still_matches && command(root, "document.activate", json!({"document_id": &tab.doc_id}), Duration::from_secs(5)).await.is_ok() {
                        with(root, |s| {
                            s.file = file.to_string();
                            if let Some(t) = s.open_tabs.get_mut(&key) {
                                t.stamp = cur_stamp;
                            }
                            touch_tab(s, &key);
                        });
                        publish(hub, root).await;
                        return Ok(());
                    }
                    with(root, |s| forget_tab(s, &key));
                } else if tracked.0 {
                    // Startup-opened file is already active and unchanged on disk.
                    // Ensure startup import `doc_id` and baseline `inspect_rev` are captured even when
                    // reached via a queued same-path `pending_file` open during startup.
                    if tab.is_import && tab.inspect_rev.is_none() {
                        capture_startup_import_baseline(root, file).await;
                    }
                    with(root, |s| {
                        if let Some(t) = s.open_tabs.get_mut(&key) {
                            t.stamp = cur_stamp;
                        }
                        touch_tab(s, &key);
                    });
                    return Ok(());
                }
            }
        }
    }
    let already_open = force_reload || tracked.0 || tracked.1.is_some();
    if already_open {
        let tracked_doc_id = tracked.1.as_ref().map(|t| t.doc_id.as_str());
        let tracked_inspect_rev = tracked.1.as_ref().and_then(|t| t.inspect_rev);
        match find_live_tab(root, file, tracked_doc_id, tracked.0).await? {
            Some(tab) => {
                if tab.has_backing_path {
                    if tab.dirty && !discard_dirty {
                        return Err(format!("unsaved local edits in {file} prevent automatic reload"));
                    }
                    if !tab.active {
                        if tab.doc_id.is_empty() {
                            return Err(format!("SolidCraft did not report a document_id for inactive tab {file}"));
                        }
                        command(root, "document.activate", json!({"document_id": tab.doc_id}), Duration::from_secs(5)).await?;
                    }
                    let saved_cam = capture_camera(root).await;
                    // Revalidate tab identity, active focus, and clean state immediately before `file.revert_saved`
                    // so a user edit or tab switch during camera capture is never silently reverted.
                    let live = find_live_tab(root, file, (!tab.doc_id.is_empty()).then_some(tab.doc_id.as_str()), true)
                        .await?
                        .ok_or_else(|| format!("SolidCraft closed {file} before reload"))?;
                    if !live.has_backing_path || (!tab.doc_id.is_empty() && !live.doc_id.is_empty() && live.doc_id != tab.doc_id) {
                        return Err(format!("SolidCraft tab identity changed for {file} before reload"));
                    }
                    if live.dirty && !discard_dirty {
                        return Err(format!("unsaved local edits in {file} prevent automatic reload"));
                    }
                    if !live.active {
                        return Err(format!("SolidCraft switched away from {file} before reload"));
                    }
                    // Keep automatic reload untargeted so the engine also refuses a
                    // last-moment edit in a multi-tab window. Only explicit discard opts in.
                    let rev_res = command_on(root, "file.revert_saved", json!({}), discard_dirty.then_some(live.doc_id.as_str()), Duration::from_secs(120))
                        .await
                        .map_err(|why| format!("SolidCraft could not reload {file}: {why}"))?;
                    let doc_id = ensure_active_doc(root, &rev_res, file).await?;
                    if let Some(cam) = saved_cam {
                        restore_camera(root, cam).await;
                    }
                    // Record the pre-reload `stamp` (not a post-reload stat) so concurrent writes
                    // landing during `file.revert_saved` remain detectable on the next check.
                    let new_stamp = stamp.or_else(|| file_stamp(file));
                    with(root, |s| {
                        s.file = file.to_string();
                        s.skipped_reload_stamp = None;
                        if let Some(st) = new_stamp {
                            record_tab(s, &key, TabState {
                                file: file.to_string(),
                                stamp: st,
                                doc_id: doc_id.unwrap_or_default(),
                                is_import: super::is_import(file),
                                doc_rev: None,
                                inspect_rev: None,
                            });
                        } else {
                            forget_tab(s, &key);
                        }
                    });
                    publish(hub, root).await;
                    return Ok(());
                }
                // Imported non-design tab (`path: null`): verify no real user edits before re-importing via `doc.open`.
                let mut verified_rev = tracked_inspect_rev;
                if tab.dirty && !discard_dirty {
                    if !tab.active {
                        if tab.doc_id.is_empty() {
                            return Err(format!("SolidCraft did not report a document_id for inactive tab {file}"));
                        }
                        command(root, "document.activate", json!({"document_id": &tab.doc_id}), Duration::from_secs(5)).await?;
                    }
                    let (has_edits, rev) = inspect_active_unsaved(root, Some(file), tracked_inspect_rev)
                        .await
                        .map_err(|why| format!("could not verify unsaved edits in {file}: {why}"))?;
                    if has_edits {
                        return Err(format!("unsaved local edits in {file} prevent automatic reload"));
                    }
                    if verified_rev.is_none() {
                        verified_rev = rev;
                    }
                }
                // Collect all existing tracked/preserved doc_ids (including `tab.doc_id`) before `doc.open`
                // so the stem fallback in `ensure_active_doc_info_excluding` can never mistake the original
                // or another same-named tab for the newly imported replacement tab.
                let mut exclude_ids: std::collections::HashSet<String> = with(root, |s| {
                    s.open_tabs.values().map(|t| t.doc_id.clone())
                        .chain(s.preserved_imports.keys().cloned())
                        .filter(|id| !id.is_empty())
                        .collect()
                });
                if !tab.doc_id.is_empty() {
                    exclude_ids.insert(tab.doc_id.clone());
                }
                let saved_cam = capture_camera(root).await;
                let res = command(root, "doc.open", json!({"path": file}), Duration::from_secs(120))
                    .await
                    .map_err(|why| format!("SolidCraft could not reload {file}: {why}"))?;
                let info = ensure_active_doc_info_excluding(root, &res, file, &exclude_ids).await?;
                let new_doc_id = info.as_ref().map(|i| i.doc_id.clone());
                if !tab.doc_id.is_empty() && new_doc_id.is_none() {
                    return Err(format!("SolidCraft did not report a document_id for reloaded {file}"));
                }
                let mut preserved_old_doc_id: Option<String> = None;
                if !tab.doc_id.is_empty() && new_doc_id.as_deref() != Some(tab.doc_id.as_str()) {
                    let mut old_closed = false;
                    if command(root, "document.activate", json!({"document_id": &tab.doc_id}), Duration::from_secs(5)).await.is_ok() {
                        // Re-verify immediately before closing with `discard: true` so edits or Save As made during
                        // the potentially long `doc.open` import are NEVER silently discarded.
                        let still_untouched = discard_dirty
                            || (matches!(
                                find_live_tab(root, file, Some(&tab.doc_id), false).await,
                                Ok(Some(lt)) if lt.active && lt.doc_id == tab.doc_id && !lt.has_backing_path
                            ) && matches!(
                                inspect_active_unsaved(root, Some(file), verified_rev).await,
                                Ok((false, _))
                            ));
                        if still_untouched {
                            let mut close_params = json!({"document_id": &tab.doc_id, "discard": true});
                            if let Some(ref nid) = new_doc_id {
                                close_params["then_activate"] = json!(nid);
                            }
                            if command_on(root, "document.close", close_params, Some(&tab.doc_id), Duration::from_secs(10)).await.is_ok() {
                                old_closed = true;
                            }
                        }
                    }
                    if !old_closed {
                        // Keep the surviving edited import tab tracked by `doc_id` so subsequent write guards
                        // continue to protect `file` even after `open_tabs` moves to `new_doc_id`.
                        preserved_old_doc_id = Some(tab.doc_id.clone());
                    }
                    if let Some(ref nid) = new_doc_id {
                        command(root, "document.activate", json!({"document_id": nid}), Duration::from_secs(5))
                            .await
                            .map_err(|why| format!("SolidCraft could not activate reloaded {file}: {why}"))?;
                    }
                }
                if let Some(cam) = saved_cam {
                    restore_camera(root, cam).await;
                }
                let inspect_rev = if info.as_ref().is_some_and(|i| !i.has_backing_path && i.dirty) {
                    inspect_active_unsaved(root, Some(file), None).await.ok().and_then(|(_, r)| r)
                } else {
                    None
                };
                // Record the pre-open `stamp` so concurrent disk writes during `doc.open` are never masked.
                let new_stamp = stamp.or_else(|| file_stamp(file));
                with(root, |s| {
                    s.file = file.to_string();
                    s.skipped_reload_stamp = None;
                    if let Some(ref old_id) = preserved_old_doc_id {
                        s.preserved_imports.insert(old_id.clone(), (file.to_string(), verified_rev));
                    }
                    if let Some(st) = new_stamp {
                        record_tab(s, &key, TabState {
                            file: file.to_string(),
                            stamp: st,
                            doc_id: new_doc_id.unwrap_or_default(),
                            is_import: super::is_import(file),
                            doc_rev: None,
                            inspect_rev,
                        });
                    } else {
                        forget_tab(s, &key);
                    }
                });
                publish(hub, root).await;
                return Ok(());
            }
            None => {
                // Verified absent from SolidCraft's open documents (e.g. user closed the tab):
                // drop stale tab entry and open fresh via `doc.open`.
                with(root, |s| forget_tab(s, &key));
            }
        }
    }
    let res = command(root, "doc.open", json!({"path": file}), Duration::from_secs(120)).await?;
    let info = ensure_active_doc_info(root, &res, file).await?;
    let doc_id = info.as_ref().map(|i| i.doc_id.clone());
    // the new design is on show: the window's other designs past the limit are closed (the least recently shown first), so a person
    // stepping through a project's assemblies does not keep every one of them loaded in the window's memory
    evict_tabs(root, root_limit(root).saturating_sub(1), file, doc_id.as_deref()).await;
    let inspect_rev = if info.as_ref().is_some_and(|i| !i.has_backing_path && i.dirty) {
        inspect_active_unsaved(root, Some(file), None).await.ok().and_then(|(_, r)| r)
    } else {
        None
    };
    let new_stamp = stamp.or_else(|| file_stamp(file));
    with(root, |s| {
        s.file = file.to_string();
        s.skipped_reload_stamp = None;
        if let Some(st) = new_stamp {
            record_tab(s, &key, TabState {
                file: file.to_string(),
                stamp: st,
                doc_id: doc_id.unwrap_or_default(),
                is_import: super::is_import(file),
                doc_rev: None,
                inspect_rev,
            });
        } else {
            forget_tab(s, &key);
        }
    });
    publish(hub, root).await;
    Ok(())
}
/// How many designs Backplane keeps open in one SolidCraft window (`BACKPLANE_SOLIDCRAFT_TABS`, 1 to 16; default 1): by default the
/// window holds the one design Mech shows, so its tab strip and Backplane's picker never disagree and a design shown before does not stay
/// loaded (a big assembly holds hundreds of MB); more keep the ones shown last open for an instant A→B→A.
pub fn open_limit(env: Option<&str>) -> usize { env.and_then(|v| v.trim().parse::<usize>().ok()).map_or(1, |n| n.clamp(1, 16)) }
#[cfg(test)]
fn test_limits() -> &'static Mutex<HashMap<String, usize>> { static L: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new(); L.get_or_init(Default::default) }
/// A test's own limit for its root (the setting is the process's environment, shared by every test).
#[cfg(test)]
pub fn set_tab_limit_for_test(root: &str, n: usize) { test_limits().lock().unwrap().insert(path_key(root), n); }
fn root_limit(root: &str) -> usize {
    #[cfg(test)]
    if let Some(n) = test_limits().lock().unwrap().get(&path_key(root)) { return *n }
    let _ = root;
    open_limit(std::env::var("BACKPLANE_SOLIDCRAFT_TABS").ok().as_deref())
}
fn touch_tab(s: &mut Session, key: &str) { s.tab_order.retain(|k| k != key); s.tab_order.push(key.to_string()); }
fn forget_tab(s: &mut Session, key: &str) { s.open_tabs.remove(key); s.tab_order.retain(|k| k != key); }
/// Record `tab` under `key`, removing any stale other-key entry that previously claimed the same `doc_id`
/// (e.g. when an imported `.step` tab is Saved As a `.sc` design).
fn record_tab(s: &mut Session, key: &str, tab: TabState) {
    if !tab.doc_id.is_empty() {
        // If a previously preserved import was Saved As a `.sc` file under the same `doc_id`,
        // it now has a real backing path and no longer needs the unbacked preserved entry.
        s.preserved_imports.remove(&tab.doc_id);
        let stale: Vec<String> = s
            .open_tabs
            .iter()
            .filter(|(k, t)| k.as_str() != key && t.doc_id == tab.doc_id)
            .map(|(k, _)| k.clone())
            .collect();
        for old in stale {
            forget_tab(s, &old);
        }
    }
    s.open_tabs.insert(key.to_string(), tab);
    touch_tab(s, key);
}
/// The tabs to close so that at most `keep` stay open, least recently shown first, never the one being opened (`opening`, a path key).
pub fn tab_victims(order: &[String], opening: &str, keep: usize) -> Vec<String> {
    let others: Vec<&String> = order.iter().filter(|k| k.as_str() != opening).collect();
    let n = others.len().saturating_sub(keep);
    others.into_iter().take(n).cloned().collect()
}
/// With `shown` just opened (and `shown_doc` its document): closes the window's other designs until at most `keep` stay open, the ones
/// the window started with or Backplane did not open first (a blank design SolidCraft made when a tab closed among them), then the
/// least recently shown. SolidCraft closes only the active design, and only a saved one (`document.close` refuses unsaved changes): each
/// is made active and closed, one with real unsaved edits stays open and is never discarded (untouched imported STEP/mesh tabs with no
/// backing path are closed with `discard: true`); the shown design is made active again after.
async fn evict_tabs(root: &str, keep: usize, shown: &str, shown_doc: Option<&str>) {
    let Ok(list) = command(root, "document.list", json!({}), Duration::from_secs(5)).await else { return };
    let (order, tracked_revs): (Vec<String>, HashMap<String, (String, String, Option<u64>)>) = with(root, |s| {
        let revs = s
            .open_tabs
            .iter()
            .filter(|(_, t)| !t.doc_id.is_empty())
            .map(|(k, t)| (t.doc_id.clone(), (k.clone(), t.file.clone(), t.inspect_rev)))
            .collect();
        (s.tab_order.clone(), revs)
    });
    let docs: Vec<(String, String, bool)> = list["documents"].as_array().into_iter().flatten().filter_map(|d| {
        let id = d["document_id"].as_str().filter(|i| !i.is_empty())?.to_string();
        // Fail closed when `dirty` / `modified` is missing: never discard an unknown-state tab.
        let dirty = d["dirty"].as_bool().or_else(|| d["modified"].as_bool()).unwrap_or(true);
        Some((id, path_key(d["path"].as_str().unwrap_or("")), dirty))
    }).filter(|(id, p, _)| (p.is_empty() || p != &path_key(shown)) && Some(id.as_str()) != shown_doc).collect();
    let rank: Vec<String> = docs.iter().map(|(id, p, _)| {
        if !p.is_empty() { p.clone() } else { tracked_revs.get(id).map(|(k, _, _)| k.clone()).unwrap_or_default() }
    }).collect();
    let mut ranked: Vec<String> = rank.iter().filter(|p| !order.contains(p)).cloned().collect();
    ranked.extend(order.iter().filter(|p| rank.contains(p)).cloned());
    let mut switched = false;
    for key in tab_victims(&ranked, &path_key(shown), keep) {
        let Some((id, doc_path, dirty)) = docs.iter().find(|(id, p, _)| {
            let k = if !p.is_empty() { p.as_str() } else { tracked_revs.get(id).map(|(k, _, _)| k.as_str()).unwrap_or("") };
            k == key
        }) else { continue };
        let close_params = if *dirty {
            // A saved `.sc` design with dirty edits is NEVER discarded.
            if !doc_path.is_empty() { continue }
            // An untitled/imported tab (`path: null`) with `dirty: true`: inspect first and only close
            // if confirmed to be an untouched import with zero real user edits.
            if command(root, "document.activate", json!({"document_id": id}), Duration::from_secs(5)).await.is_err() { continue }
            switched = true;
            // Only ever discard a tab that Backplane affirmatively tracked as an import (never an untracked user tab).
            let Some((_, f, base_rev)) = tracked_revs.get(id).filter(|(_, f, _)| !f.is_empty() && super::is_import(f)) else { continue };
            let untouched = matches!(inspect_active_unsaved(root, Some(f.as_str()), *base_rev).await, Ok((false, _)));
            if !untouched { continue }
            json!({"document_id": id, "discard": true})
        } else {
            if command(root, "document.activate", json!({"document_id": id}), Duration::from_secs(5)).await.is_err() { continue }
            switched = true;
            json!({"document_id": id})
        };
        if command_on(root, "document.close", close_params, Some(id), Duration::from_secs(10)).await.is_ok() {
            with(root, |s| forget_tab(s, &key));
            eprintln!("solidcraft: {root}: closed {} (window keeps {})", if key.is_empty() { "a blank design" } else { key.as_str() }, keep + 1);
        }
    }
    if switched { if let Some(id) = shown_doc { let _ = command(root, "document.activate", json!({"document_id": id}), Duration::from_secs(5)).await; } }
}
async fn open_in(hub: &Arc<Hub>, root: &str, file: &str) -> Result<(), String> {
    open_in_mode(hub, root, file, false, false).await
}
/// A new design in the live window, in a tab of its own, saved at `file` at once so it has a path from its first second (the
/// Files tab shows it, the agent's checkpoints and autosave have somewhere to write). The session's `file` follows.
async fn new_in(hub: &Arc<Hub>, root: &str, file: &str) -> Result<(), String> {
    crate::files::fm::check_win_under(Path::new(root), file)?;
    if Path::new(file).exists() { return Err(format!("{file} already exists")) }
    if let Some(d) = Path::new(file).parent() { std::fs::create_dir_all(d).map_err(|e| format!("Could not make {}: {e}", d.display()))?; }
    let name = Path::new(file).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    command(root, "file.new", json!({"name": name, "new_tab": true}), Duration::from_secs(30)).await?;
    command(root, "file.save_as", json!({"path": file}), Duration::from_secs(30)).await?;
    let st = file_stamp(file);
    let key = path_key(file);
    with(root, |s| {
        s.file = file.to_string();
        s.skipped_reload_stamp = None;
        if let Some(stamp) = st {
            record_tab(s, &key, TabState {
                file: file.to_string(),
                stamp,
                doc_id: String::new(),
                is_import: false,
                doc_rev: None,
                inspect_rev: None,
            });
        }
    });
    publish(hub, root).await;
    Ok(())
}
/// The first free `mech/part-N.sc` under a project root (N from 1): where "New 3D part" puts a design nobody named.
pub fn next_part(root: &str) -> String {
    let dir = Path::new(root).join("mech");
    (1..10_000).map(|n| dir.join(format!("part-{n}.sc"))).find(|p| !p.exists()).unwrap_or_else(|| dir.join("part.sc")).to_string_lossy().into_owned()
}
/// Whether a SolidCraft window session is currently live for `root`.
pub fn is_live(root: &str) -> bool {
    snapshot(root).is_live()
}
/// Whether a live SolidCraft window session for `root` is still starting up (before its control channel is ready).
pub fn is_starting(root: &str) -> bool {
    let s = snapshot(root);
    s.is_live() && s.state == "starting"
}
/// Wait until the SolidCraft window for `root` leaves `"starting"` (becomes ready, stops, or fails).
/// Returns `true` if the session is still live once startup finishes.
pub async fn wait_started(root: &str) -> bool {
    let notify = ready_notifier(root);
    loop {
        let notified = notify.notified();
        let s = snapshot(root);
        if !s.is_live() { return false }
        if s.state != "starting" { return true }
        let _ = tokio::time::timeout(Duration::from_millis(250), notified).await;
    }
}
#[cfg(test)]
pub fn set_live_for_test(root: &str, live: bool) {
    with(root, |s| {
        s.pid = if live { 1 } else { 0 };
        s.state = if live { "ready".into() } else { "stopped".into() };
        if !live {
            s.port = 0;
            s.token.clear();
            s.file.clear();
            s.coedit = Value::Null;
        }
    });
}
#[cfg(test)]
pub fn set_file_for_test(root: &str, file: &str) { with(root, |s| s.file = file.into()) }
#[cfg(test)]
pub fn set_control_for_test(root: &str, port: u16, token: &str, file: &str) {
    with(root, |s| {
        s.pid = 4242;
        s.state = "ready".into();
        s.port = port;
        s.token = token.into();
        s.file = file.into();
        s.coedit = Value::Null;
    });
}
#[cfg(test)]
pub fn coedit_state_for_test(root: &str) -> Value {
    snapshot(root).coedit
}
/// Currently open file in the SolidCraft session for `root` ("" if none).
pub fn open_file_of(root: &str) -> String {
    snapshot(root).file
}

/// Brings the tab `asked` to the front (empty: the tab already there) and says its file: `Some("")` for a design that
/// was never saved, None when the window does not tell which tab is in front.
async fn show_asked(root: &str, asked: &str) -> Result<Option<String>, String> {
    let val = command(root, "document.list", json!({}), Duration::from_secs(3)).await?;
    let docs = val.as_array().or_else(|| val.get("documents").and_then(Value::as_array)).cloned().unwrap_or_default();
    let doc = if asked.is_empty() { docs.iter().find(|d| d["active"] == true) } else {
        Some(docs.iter().find(|d| d["document_id"] == asked).ok_or("the design was closed in the meantime")?)
    };
    let Some(doc) = doc else { return Ok(None) };
    if doc["active"] != true { command(root, "document.activate", json!({"document_id": asked}), Duration::from_secs(5)).await?; }
    Ok(Some(doc["path"].as_str().unwrap_or("").to_string()))
}

/// Active open file and baseline `document.inspect` revision for `root`, used by the CAD agent
/// harness (`solidcad/session.rs`) to distinguish untouched imports from edited imports.
pub fn active_import_context(root: &str) -> (Option<String>, Option<u64>) {
    let s = snapshot(root);
    let file = (!s.file.is_empty()).then(|| s.file.clone());
    let rev = file
        .as_deref()
        .and_then(|f| s.open_tabs.get(&path_key(f)))
        .and_then(|t| t.inspect_rev);
    (file, rev)
}

fn single_active_doc(docs: &[Value]) -> Result<&Value, String> {
    let mut active = docs.iter().filter(|d| d.get("active").and_then(Value::as_bool) == Some(true));
    let first = active.next().ok_or_else(|| "SolidCraft did not report an active document".to_string())?;
    if active.next().is_some() {
        return Err("SolidCraft document.list reported multiple active documents".to_string());
    }
    Ok(first)
}

/// Query the active tab's `document_id` from a live ready embedded SolidCraft window.
/// Returns `Ok(None)` when no embedded window is live (e.g. headless or unit-test bridged sessions),
/// `Ok(Some(id))` when the live window reports exactly one active tab with a non-empty `document_id`,
/// or `Err` if live and `document.list` fails, is malformed, or reports zero/multiple active tabs.
pub async fn active_doc_id(root: &str) -> Result<Option<String>, String> {
    let s = snapshot(root);
    if !s.is_live() || s.port == 0 {
        return Ok(None);
    }
    if s.state != "ready" {
        return Err(format!("SolidCraft window is {} (cannot verify active tab identity)", s.state));
    }
    let val = command(root, "document.list", json!({}), Duration::from_secs(3))
        .await
        .map_err(|why| format!("could not verify active SolidCraft tab identity: {why}"))?;
    let docs = val
        .as_array()
        .or_else(|| val.get("documents").and_then(Value::as_array))
        .or_else(|| val.get("docs").and_then(Value::as_array))
        .ok_or_else(|| "SolidCraft document.list reply did not contain documents".to_string())?;
    let active = single_active_doc(docs)?;
    let id = active
        .get("document_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "SolidCraft active document lacked a document_id".to_string())?;
    Ok(Some(id.to_string()))
}

/// Live-aware version of [`active_import_context`] that checks `document.list` whenever
/// `preserved_imports` is non-empty so an activated preserved import tab uses its OWN
/// `(file, baseline_rev)` rather than the replacement tab's baseline in `open_tabs`.
/// Returns `Ok((file_hint, baseline_rev, force_dirty))` (`force_dirty` is true when the active
/// tab is a preserved import whose baseline revision was never recorded), failing closed (`Err`)
/// whenever the live window is not ready or the active tab identity is missing/multiple/ambiguous.
pub async fn active_import_context_live(root: &str) -> Result<(Option<String>, Option<u64>, bool), String> {
    let s = snapshot(root);
    if s.preserved_imports.is_empty() {
        let (f, r) = active_import_context(root);
        return Ok((f, r, false));
    }
    if !s.is_live() || s.port == 0 {
        return Ok((None, None, false));
    }
    if s.state != "ready" {
        return Err(format!("SolidCraft window is {} (cannot verify active tab while preserved imports are open)", s.state));
    }
    let val = command(root, "document.list", json!({}), Duration::from_secs(3))
        .await
        .map_err(|why| format!("could not verify active SolidCraft tab: {why}"))?;
    let docs = val
        .as_array()
        .or_else(|| val.get("documents").and_then(Value::as_array))
        .or_else(|| val.get("docs").and_then(Value::as_array))
        .ok_or_else(|| "SolidCraft document.list reply did not contain documents".to_string())?;
    let active = single_active_doc(docs)?;
    let doc_id = active.get("document_id").and_then(Value::as_str).unwrap_or("");
    if !doc_id.is_empty() {
        if let Some((p, rev)) = s.preserved_imports.get(doc_id) {
            return Ok((Some(p.clone()), *rev, rev.is_none()));
        }
        if let Some(t) = s.open_tabs.values().find(|t| t.doc_id == doc_id) {
            let f = (!t.file.is_empty()).then(|| t.file.clone());
            return Ok((f, t.inspect_rev, false));
        }
    }
    if let Some(p) = active.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()) {
        let rev = s.open_tabs.get(&path_key(p)).and_then(|t| t.inspect_rev);
        return Ok((Some(p.to_string()), rev, false));
    }
    // Fail closed: an unbacked active tab whose identity cannot be resolved against `open_tabs`
    // or `preserved_imports` while preserved imports exist must never bypass preserved-import protection.
    Err("SolidCraft active unbacked tab identity is ambiguous while preserved imports are open".to_string())
}

/// Whether `file` on disk differs from the last stamp recorded for it in `root`'s live session.
pub fn is_disk_changed(root: &str, file: &str) -> bool {
    let Some(cur) = file_stamp(file) else { return false };
    let key = path_key(file);
    let s = snapshot(root);
    match s.open_tabs.get(&key) {
        Some(tab) => !tab.stamp.same_content(&cur),
        None => same_path(&s.file, file),
    }
}

/// Record that SolidCraft itself just saved `file` (e.g. bridged agent `save`), updating the
/// tracked stamp so the disk-change watcher does not trigger a redundant reload.
pub fn note_saved(root: &str, file: &str) {
    let Some(cur) = file_stamp(file) else { return };
    let key = path_key(file);
    with(root, |s| {
        s.skipped_reload_stamp = None;
        if let Some(tab) = s.open_tabs.get_mut(&key) {
            tab.stamp = cur;
            tab.doc_rev = None;
        } else {
            record_tab(s, &key, TabState {
                file: file.to_string(),
                stamp: cur,
                doc_id: String::new(),
                is_import: super::is_import(file),
                doc_rev: None,
                inspect_rev: None,
            });
        }
    });
}

/// Capture a disk stamp (`FileStamp`) before a bridged agent `open` so `sync_bridged_file_with_stamp`
/// records the pre-open disk state and never masks concurrent writes landing during import/load.
pub fn snapshot_file_stamp(file: &str) -> Option<FileStamp> {
    file_stamp(file)
}

/// Synchronize the embedded session's tracked active file after a bridged agent `open`/`save_as`
/// switched what SolidCraft shows, keeping `Session.file` and `open_tabs` aligned.
pub async fn sync_bridged_file(hub: &Arc<Hub>, root: &str, file: &str) {
    sync_bridged_file_with_stamp(hub, root, file, None).await;
}

/// Like [`sync_bridged_file`], preserving a caller-captured `pre_stamp` when provided so concurrent
/// disk writes landing while SolidCraft read `file` remain detectable on the next check.
pub async fn sync_bridged_file_with_stamp(
    hub: &Arc<Hub>,
    root: &str,
    file: &str,
    pre_stamp: Option<FileStamp>,
) {
    if file.is_empty() { return }
    let locks = root_locks(root);
    let _docs = locks.docs.lock().await;
    let s = snapshot(root);
    if !s.is_live() || s.state != "ready" { return }
    let stamp = pre_stamp.or_else(|| file_stamp(file));
    let key = path_key(file);
    let info = ensure_active_doc_info(root, &Value::Null, file).await.ok().flatten();
    let inspect_rev = if info.as_ref().is_some_and(|i| !i.has_backing_path && i.dirty) {
        inspect_active_unsaved(root, Some(file), None).await.ok().and_then(|(_, r)| r)
    } else {
        None
    };
    with(root, |x| {
        x.file = file.to_string();
        x.skipped_reload_stamp = None;
        if let Some(st) = stamp {
            record_tab(x, &key, TabState {
                file: file.to_string(),
                stamp: st,
                doc_id: info.as_ref().map(|i| i.doc_id.clone()).unwrap_or_default(),
                is_import: super::is_import(file),
                doc_rev: None,
                inspect_rev,
            });
        }
    });
    publish(hub, root).await;
}

/// Reload `file` in `root`'s live SolidCraft window if it is currently shown and changed on disk.
/// Returns `Ok(true)` if reloaded, `Ok(false)` if not live / different file / unchanged on disk,
/// or `Err(why)` if reload was refused (e.g. real unsaved user edits).
pub async fn refresh_if_changed(hub: &Arc<Hub>, root: &str, file: &str) -> Result<bool, String> {
    if file.is_empty() { return Ok(false) }
    let s = snapshot(root);
    if !s.is_live() || s.state != "ready" || !same_path(&s.file, file) {
        return Ok(false);
    }
    let locks = root_locks(root);
    let _docs = locks.docs.lock().await;
    if !is_disk_changed(root, file) {
        return Ok(false);
    }
    open_in_mode(hub, root, file, true, false).await?;
    Ok(true)
}

/// Parse a `document.list` reply into dirty document paths. Fails closed (`Err`) on malformed replies.
pub fn parse_unsaved_docs(val: &Value, fallback_file: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let items = val.as_array()
        .or_else(|| val.get("documents").and_then(Value::as_array))
        .or_else(|| val.get("docs").and_then(Value::as_array));
    if let Some(arr) = items {
        for item in arr {
            let dirty = item.get("dirty").and_then(Value::as_bool)
                .or_else(|| item.get("modified").and_then(Value::as_bool))
                .ok_or_else(|| "SolidCraft document.list entry lacked a dirty flag".to_string())?;
            if !dirty { continue }
            let path = item.get("path").and_then(Value::as_str).unwrap_or("");
            if !path.is_empty() {
                out.push(path.to_string());
            } else if item.get("active").and_then(Value::as_bool).unwrap_or(false) && !fallback_file.is_empty() {
                out.push(fallback_file.to_string());
            }
        }
        return Ok(out);
    }
    if let Some(dirty) = val.get("dirty").and_then(Value::as_bool)
        .or_else(|| val.get("modified").and_then(Value::as_bool))
    {
        if dirty {
            let path = val.get("path").and_then(Value::as_str).unwrap_or("");
            if !path.is_empty() {
                out.push(path.to_string());
            } else if !fallback_file.is_empty() {
                out.push(fallback_file.to_string());
            }
        }
        return Ok(out);
    }
    Err("SolidCraft document.list reply did not contain documents or a dirty flag".to_string())
}

/// Fail-closed query of the live embedded SolidCraft window for documents with real unsaved in-memory edits.
/// - Returns `Ok(vec![])` when no SolidCraft window is live, or when every open document is clean or
///   confirmed to be an untouched non-`.sc` import (`.step`, `.stp`, `.iges`, `.stl`, `.3mf`, `.obj`, `.glb`).
/// - Returns `Err(reason)` if a live window is busy/unresponsive or returns a malformed `document.list` /
///   `document.inspect` reply (callers MUST fail closed and refuse to overwrite files on disk).
pub async fn unsaved_docs_checked(root: &str) -> Result<Vec<String>, String> {
    let s = snapshot(root);
    if !s.is_live() || s.port == 0 {
        return Ok(Vec::new());
    }
    if s.state != "ready" {
        return Err(format!("SolidCraft window is {} (cannot verify unsaved edits)", s.state));
    }
    let val = command(root, "document.list", json!({}), Duration::from_secs(3))
        .await
        .map_err(|why| format!("could not verify unsaved edits in SolidCraft: {why}"))?;
    // Validate the reply structure first via `parse_unsaved_docs` (preserves fail-closed validation on malformed replies).
    let _ = parse_unsaved_docs(&val, &s.file)?;
    let items = val.as_array()
        .or_else(|| val.get("documents").and_then(Value::as_array))
        .or_else(|| val.get("docs").and_then(Value::as_array));
    let mut out: Vec<String> = Vec::new();
    let push_unique = |out: &mut Vec<String>, p: &str| {
        if !p.is_empty() && !out.iter().any(|existing| same_path(existing, p)) {
            out.push(p.to_string());
        }
    };
    let mut active_unbacked_dirty = false;
    let mut active_doc_id = String::new();
    if let Some(arr) = items {
        // Prune any preserved import entries whose tabs have been closed or saved to a backing path.
        if !s.preserved_imports.is_empty() {
            let live_unbacked: std::collections::HashSet<&str> = arr
                .iter()
                .filter(|d| d.get("path").and_then(Value::as_str).unwrap_or("").is_empty())
                .filter_map(|d| d.get("document_id").and_then(Value::as_str).filter(|id| !id.is_empty()))
                .collect();
            with(root, |x| x.preserved_imports.retain(|id, _| live_unbacked.contains(id.as_str())));
        }
        for item in arr {
            let dirty = item.get("dirty").and_then(Value::as_bool)
                .or_else(|| item.get("modified").and_then(Value::as_bool))
                .unwrap_or(true);
            if !dirty { continue }
            let path = item.get("path").and_then(Value::as_str).unwrap_or("");
            if !path.is_empty() {
                push_unique(&mut out, path);
                continue;
            }
            let active = item.get("active").and_then(Value::as_bool).unwrap_or(false);
            let doc_id = item.get("document_id").and_then(Value::as_str).unwrap_or("");
            if active {
                active_unbacked_dirty = true;
                active_doc_id = doc_id.to_string();
            } else {
                // Inactive unbacked dirty tab (`path: null`): we cannot inspect it without switching
                // the user's active tab, so fail closed by reporting its tracked or preserved source path.
                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                let resolved = (!doc_id.is_empty())
                    .then(|| {
                        s.open_tabs
                            .values()
                            .find(|t| t.doc_id == doc_id && !t.file.is_empty())
                            .map(|t| t.file.as_str())
                            .or_else(|| s.preserved_imports.get(doc_id).map(|(p, _)| p.as_str()))
                    })
                    .flatten()
                    .or_else(|| {
                        (!name.is_empty()).then(|| {
                            s.open_tabs.values().find(|t| {
                                t.doc_id.is_empty()
                                    && t.is_import
                                    && !t.file.is_empty()
                                    && super::catalog::stem(&t.file) == name
                            }).map(|t| t.file.as_str())
                        }).flatten()
                    });
                if let Some(p) = resolved {
                    push_unique(&mut out, p);
                }
            }
        }
    } else if val.get("dirty").and_then(Value::as_bool).or_else(|| val.get("modified").and_then(Value::as_bool)) == Some(true)
        && val.get("path").and_then(Value::as_str).unwrap_or("").is_empty()
    {
        active_unbacked_dirty = true;
    } else if val.get("dirty").and_then(Value::as_bool).or_else(|| val.get("modified").and_then(Value::as_bool)) == Some(true) {
        if let Some(path) = val.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()) {
            push_unique(&mut out, path);
        }
    }
    if !active_unbacked_dirty {
        return Ok(out);
    }
    let active_tracked = (!active_doc_id.is_empty())
        .then(|| s.open_tabs.values().find(|t| t.doc_id == active_doc_id))
        .flatten();
    let active_preserved = (!active_doc_id.is_empty())
        .then(|| s.preserved_imports.get(&active_doc_id))
        .flatten();
    let (active_file_hint, baseline_rev, preserved_without_baseline) = if let Some(t) = active_tracked {
        ((!t.file.is_empty()).then_some(t.file.as_str()), t.inspect_rev, false)
    } else if let Some((p, rev)) = active_preserved {
        // A preserved import without a recorded baseline revision is already known potentially edited: fail closed.
        (Some(p.as_str()), *rev, rev.is_none())
    } else if !s.file.is_empty() {
        // Only fall back to `s.file` when `s.file` is not already bound to a different `doc_id`.
        let fallback_tab = s.open_tabs.get(&path_key(&s.file));
        let conflicts = !active_doc_id.is_empty()
            && fallback_tab.is_some_and(|t| !t.doc_id.is_empty() && t.doc_id != active_doc_id);
        if conflicts {
            (None, None, false)
        } else {
            (Some(s.file.as_str()), fallback_tab.and_then(|t| t.inspect_rev), false)
        }
    } else {
        (None, None, false)
    };
    let has_edits = if preserved_without_baseline {
        true
    } else {
        inspect_active_unsaved(root, active_file_hint, baseline_rev)
            .await
            .map_err(|why| format!("could not verify unsaved edits in SolidCraft: {why}"))?
            .0
    };
    if has_edits {
        if let Some(p) = active_file_hint {
            push_unique(&mut out, p);
        } else if !s.file.is_empty() && s.open_tabs.get(&path_key(&s.file)).is_none_or(|t| t.doc_id.is_empty() || t.doc_id == active_doc_id) {
            push_unique(&mut out, &s.file);
        } else {
            let label = if active_doc_id.is_empty() { "untitled".to_string() } else { format!("untitled:{active_doc_id}") };
            push_unique(&mut out, &label);
        }
    }
    Ok(out)
}

/// Update the sync status on a remote session and publish it to clients.
pub async fn set_sync_state(hub: &Arc<Hub>, root: &str, mut sync: Value) {
    if sync["state"] == "synced" { crate::files::mirrorlist::Short::tell(super::remote::short(root), &mut sync) }
    let changed = with(root, |s| {
        if s.sync == sync { false } else { s.sync = sync; true }
    });
    if changed {
        publish(hub, root).await;
    }
}
/// Update the live co-edit status on a session (local or remote) and publish it to clients.
pub async fn set_coedit_state(hub: &Arc<Hub>, root: &str, coedit: Value) {
    let changed = with(root, |s| {
        if s.coedit == coedit { false } else { s.coedit = coedit; true }
    });
    if changed {
        publish(hub, root).await;
    }
}
/// The banner of a call that waits for the person; without one, `or` (what an edit in progress shows, or Null to clear).
/// An edit that starts or ends so never takes away the question another call is asking.
pub async fn show_coedit(hub: &Arc<Hub>, root: &str, or: Value) {
    let gate = coedit_gate(root);
    let changed = with(root, |s| {
        let ask = gate.shown();
        let coedit = if ask.is_null() { or } else { ask };
        if s.coedit == coedit { false } else { s.coedit = coedit; true }
    });
    if changed {
        publish(hub, root).await;
    }
}
/// Reload `file` in the live SolidCraft window of `root` after an external/remote update (refuses if dirty).
pub async fn reload_file(hub: &Arc<Hub>, root: &str, file: &str) -> Result<(), String> {
    reload_file_expecting_active(hub, root, file, None).await
}
/// Like [`reload_file`], additionally revalidating under `root_locks.docs` that the active tab's
/// `document_id` still equals `expected_doc_id` when supplied (closing the TOCTOU window for bridged
/// same-path `open` calls routed through embed reload).
pub async fn reload_file_expecting_active(
    hub: &Arc<Hub>,
    root: &str,
    file: &str,
    expected_doc_id: Option<&str>,
) -> Result<(), String> {
    let locks = root_locks(root);
    let _docs = locks.docs.lock().await;
    let s = snapshot(root);
    if !s.is_live() || s.state != "ready" {
        return Ok(());
    }
    if let Some(exp_id) = expected_doc_id {
        let cur_id = active_doc_id(root).await?;
        if cur_id.as_deref() != Some(exp_id) {
            return Err(format!("SolidCraft switched away from the active tab before reloading {file}"));
        }
    }
    open_in_mode(hub, root, file, true, false).await
}
/// Reload `file` in the live SolidCraft window of `root`, discarding unsaved edits (explicit user "Reload" only).
pub async fn reload_file_discard(hub: &Arc<Hub>, root: &str, file: &str) -> Result<(), String> {
    let locks = root_locks(root);
    let _docs = locks.docs.lock().await;
    let s = snapshot(root);
    if !s.is_live() || s.state != "ready" {
        return Ok(());
    }
    open_in_mode(hub, root, file, true, true).await
}

// file.save rewrites even an untouched older design in the current format.
// It targets the active tab, which can differ from the last file opened by the hub.
fn active_design_needs_save(list: &Value) -> Result<bool, String> {
    let docs = list["documents"].as_array().ok_or("SolidCraft did not report its open documents")?;
    if docs.is_empty() { return Ok(false) }
    let active = single_active_doc(docs)?;
    if !active["path"].as_str().is_some_and(super::is_design) { return Ok(false) }
    active["dirty"].as_bool().ok_or_else(|| "SolidCraft did not report unsaved changes".into())
}

// file.save cannot save an inactive design. Leave the parked program open for the person.
fn other_design_needs_save(list: &Value) -> bool {
    list["documents"].as_array().into_iter().flatten().any(|d|
        d["active"] != true && d["path"].as_str().is_some_and(super::is_design) && d["dirty"] != false)
}

/// Keep the program open if checking for edits or saving fails. Otherwise give it five seconds to exit.
async fn close(hub: &Arc<Hub>, root: &str, save: bool, victim: Option<Parked>) -> Result<(), String> {
    if victim.is_some() && with(root, |s| park_key(s)) != victim { return Ok(()) }
    coedit_gate(root).resolve(CoeditDecision::Keep);
    let locks = root_locks(root);
    let _docs = locks.docs.lock().await;
    let s = snapshot(root);
    if !s.is_live() || (victim.is_some() && park_key(&s) != victim) { return Ok(()) }
    if save && s.state == "ready" {
        let list = command(root, "document.list", json!({}), Duration::from_secs(5)).await?;
        if victim.is_some() && other_design_needs_save(&list) { return Ok(()) }
        if active_design_needs_save(&list)? {
            command(root, "file.save", json!({}), Duration::from_secs(20)).await?;
        }
    }
    if let Some(ref rem) = s.remote {
        if let Some((link, proj_id)) = rem.split_once('~') {
            let _ = super::remote::sync_push(hub, link, proj_id, "").await;
        }
    }
    // Listing documents, saving and syncing a remote project can all yield to an attach.
    if !with(root, |x| {
        if x.gen != s.gen || x.pid != s.pid || (victim.is_some() && park_key(x) != victim) { return false }
        x.closing = true;
        true
    }) { return Ok(()) }
    crate::plat::proc::kill_group(s.pid, 15);
    let (hub, root) = (hub.clone(), root.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if with(&root, |x| x.gen == s.gen && x.pid == s.pid && x.is_live()) { crate::plat::proc::kill_group(s.pid, 9); }
        let _ = &hub;
    });
    Ok(())
}
/// Every program ended, at hub shutdown (no save: the hub is going; SolidCraft keeps its own recovery files).
pub fn shutdown_all() {
    for gate in coedit_gates().lock().unwrap_or_else(|e| e.into_inner()).values() {
        gate.resolve(CoeditDecision::Keep);
    }
    let pids: Vec<u32> = sessions().lock().unwrap().values_mut().filter(|s| s.is_live()).map(|s| { s.closing = true; s.pid }).collect();
    for p in pids { crate::plat::proc::kill_group(p, 15); }
}

// Hub wiring & RPC handler --------------------------------------------------------------------------------------------------

const METHODS: &[&str] = &["editor.solidcraft.run_script", "editor.solidcraft.attach", "editor.solidcraft.open", "editor.solidcraft.detach", "editor.solidcraft.bring_back", "editor.solidcraft.close", "editor.solidcraft.coedit_resolve", "editor.solidcraft.install", "editor.solidcraft.runtime"];
pub struct EmbedRpc;

fn ok_reply(id: &Value, payload: Value) -> Vec<Value> {
    let mut r = json!({"t":"reply","id":id,"ok":true});
    if let (Some(dst), Some(src)) = (r.as_object_mut(), payload.as_object()) { for (k, v) in src { if k != "t" && k != "id" && k != "ok" { dst.insert(k.clone(), v.clone()); } } }
    vec![r]
}
fn err_reply(id: &Value, error: &str) -> Vec<Value> { vec![json!({"t":"reply","id":id,"ok":false,"error":error})] }
/// The project folder a request names: `root`, else `project` (a folder, or a file in it: its folder).
pub fn root_of(p: &Value) -> Result<String, String> {
    let raw = p["root"].as_str().filter(|s| !s.is_empty()).or(p["project"].as_str().filter(|s| !s.is_empty())).ok_or("No project was named")?;
    let path = Path::new(raw);
    if !path.is_absolute() && !is_abs_path(raw) { return Err(format!("{raw} is not an absolute path")) }
    if !path.is_dir() && super::is_cad(raw) {
        if let Some(i) = raw.rfind(['/', '\\']) {
            let parent = if i == 0 { &raw[..1] } else if i == 2 && raw.as_bytes().get(1) == Some(&b':') { &raw[..3] } else { &raw[..i] };
            return Ok(norm_root(parent));
        }
    }
    Ok(norm_root(raw))
}

/// Resolve `(local_or_mirror_root, Option<(link, project_id)>)` from `p`, validating that the project
/// is known to `hub`.
async fn resolve_target_root(hub: &Arc<Hub>, p: &Value) -> Result<(String, Option<(String, String)>), String> {
    let remote_raw = p["remote"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| p["project"].as_str().filter(|s| crate::net::far::is_far_val(s)));
    if let Some(rem) = remote_raw {
        let Some((link, proj_id)) = rem.split_once('~') else {
            return Err(format!("{rem} is not a remote project (<link>~<id>)"));
        };
        if !crate::net::botnet::safe(link) || !crate::net::botnet::safe(proj_id) {
            return Err(format!("{rem} is not a valid remote project"));
        }
        let known = {
            let m = hub.model().await;
            m.projects.get(rem).is_some_and(|p| !p.removed)
                || m.threads.values().any(|t| !t.deleted && t.project == rem)
                || crate::net::peerws::open(&hub.cfg.home, link)
                || super::remote::cache_dir(&hub.cfg.home, link, proj_id).is_dir()
        };
        if !known {
            return Err(format!("{rem} is not in a project this hub knows"));
        }
        let dir = super::remote::cache_dir(&hub.cfg.home, link, proj_id);
        return Ok((norm_root(&dir.to_string_lossy()), Some((link.to_string(), proj_id.to_string()))));
    }
    let root = root_of(p)?;
    if !crate::files::kicad::known_root(hub, &root, "").await {
        return Err(format!("{root} is not in a project this hub knows"));
    }
    let canonical = {
        let m = hub.model().await;
        m.projects.values().filter(|p| !p.removed).map(|p| p.root.as_str())
            .chain(m.threads.values().filter(|t| !t.worktree.is_empty()).map(|t| t.worktree.as_str()))
            .find(|r| same_path(r, &root))
            .map(norm_root)
    };
    Ok((canonical.unwrap_or(root), None))
}

impl RpcHandler for EmbedRpc {
    fn methods(&self) -> &'static [&'static str] { METHODS }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if crate::copy::on() { return err_reply(id, "a hub on a copied log (BACKPLANE_COPY=1) does not start or control SolidCraft") }
            if method == "editor.solidcraft.install" {
                return match runtime::install(hub, p["consent"].as_bool().unwrap_or(false)).await { Ok(note) => ok_reply(id, json!({"note": note})), Err(why) => err_reply(id, &why) }
            }
            // the programs looked for again (Settings > CAD set a folder, setup's Check again): every pane's picture follows
            if method == "editor.solidcraft.runtime" {
                let rt = runtime::publish(hub).await;
                let roots: Vec<String> = sessions().lock().unwrap().values().filter(|s| !s.is_live()).map(|s| s.root.clone()).collect();
                for r in roots { publish(hub, &r).await; }
                return ok_reply(id, rt.to_json())
            }
            let (root, remote) = match resolve_target_root(hub, p).await { Ok(r) => r, Err(why) => return err_reply(id, &why) };
            // `create` with no file: a new design at the first free mech/part-N.sc
            let create = p["create"].as_bool().unwrap_or(false);
            let named = p["file"].as_str().unwrap_or("");
            let file = if create && named.is_empty() { next_part(&root) } else { match resolve_file(&root, named) { Ok(f) => f, Err(why) => return err_reply(id, &why) } };
            if create && !super::is_design(&file) { return err_reply(id, "A new design is a .sc file") }
            // a file outside the project is opened only where the hub may show it (a link the person followed); a new design need not exist yet
            if !file.is_empty() && !path_under(&file, &root) && !crate::files::kicad::known_root(hub, &root, &file).await { return err_reply(id, &format!("{file} is not in a project this hub knows")) }
            if method == "editor.solidcraft.run_script" {
                if remote.is_some() || create || !super::is_design(&file) || !path_under(&file, &root)
                    || !is_live(&root) || !same_path(&open_file_of(&root), &file) {
                    return err_reply(id, "Open a local project .sc design in SolidCraft to use Code Mode.");
                }
                let source = p["source"].as_str().unwrap_or("");
                if source.trim().is_empty() || source.len() > 256 * 1024 {
                    return err_reply(id, "Enter a TypeScript program up to 256 KiB.");
                }
                let Some(dry_run) = p["dry_run"].as_bool() else { return err_reply(id, "Choose Dry run or Run.") };
                let Some(cad) = crate::agents::solidcad::get() else { return err_reply(id, "SolidCraft MCP is unavailable.") };
                let script = cad.pane_script(&root, &file, source, dry_run).await;
                return ok_reply(id, json!({"root":root,"file":file,"script":script,"dry_run":dry_run}));
            }
            let (container, toplevel) = (p["container"].as_u64().unwrap_or(0), p["toplevel"].as_u64().unwrap_or(0));
            let locks = root_locks(&root);
            let _start = if matches!(method, "editor.solidcraft.attach" | "editor.solidcraft.bring_back" | "editor.solidcraft.close") { Some(locks.start.lock().await) } else { None };
            let _docs = if method == "editor.solidcraft.open" { Some(locks.docs.lock().await) } else { None };
            match method {
                "editor.solidcraft.attach" | "editor.solidcraft.bring_back" => {
                    let s = snapshot(&root);
                    if s.is_live() {
                        with(&root, |x| {
                            x.container = container;
                            x.toplevel = toplevel;
                            x.parked_at = 0;
                            queue_attach_file(x, &file);
                        });
                        let fresh = super::is_design(&file) && !Path::new(&file).exists();
                        if !file.is_empty() && s.state != "starting" && (!same_path(&file, &s.file) || is_disk_changed(&root, &file)) {
                            let _docs = locks.docs.lock().await;
                            if let Err(why) = if fresh { new_in(hub, &root, &file).await } else { open_in(hub, &root, &file).await } {
                                let mut v = publish(hub, &root).await; v["open_error"] = json!(why); return ok_reply(id, v)
                            }
                        }
                        return ok_reply(id, publish(hub, &root).await)
                    }
                    if method == "editor.solidcraft.bring_back" { return err_reply(id, "SolidCraft is not open for this project") }
                    if remote.is_none() && !file.is_empty() && !Path::new(&file).is_file() && !super::is_design(&file) {
                        return err_reply(id, &format!("{file} does not exist"))
                    }
                    let rt = runtime::publish(hub).await;
                    if rt.gui.is_none() {
                        with(&root, |x| {
                            x.state = "stopped".into();
                            x.reason = not_usable(&rt);
                            x.file = file.clone();
                            if let Some((ref l, ref pid)) = remote {
                                x.remote = Some(format!("{l}~{pid}"));
                            }
                        });
                        return ok_reply(id, publish(hub, &root).await)
                    }
                    if let Some((ref link, ref proj_id)) = remote {
                        let rem = format!("{link}~{proj_id}");
                        with(&root, |x| {
                            x.remote = Some(rem);
                            x.sync = json!({"state": "syncing"});
                            x.state = "starting".into();
                            x.reason.clear();
                        });
                        publish(hub, &root).await;
                        let telling = {
                            let (hub, root) = (hub.clone(), root.clone());
                            crate::files::mirrorfetch::tell(super::remote::cache_dir(&hub.cfg.home, link, proj_id), move |far| {
                                let (hub, root) = (hub.clone(), root.clone());
                                async move {
                                    let Some((done, total)) = far else { return };
                                    let still = with(&root, |x| { let still = x.state == "starting" && x.sync["state"] == "syncing"; if still { x.sync = json!({"state": "syncing", "done": done, "total": total}); } still });
                                    if still { publish(&hub, &root).await; }
                                }
                            })
                        };
                        let pulled = super::remote::sync_pull(hub, link, proj_id, super::remote::PullMode::Merge).await;
                        drop(telling);
                        match pulled {
                            Ok(sync_res) => {
                                let conflicts = sync_res["conflicts"].as_array().map_or(0, Vec::len);
                                let sync_val = if conflicts > 0 {
                                    json!({"state": "conflict", "conflicts": sync_res["conflicts"]})
                                } else {
                                    json!({"state": "synced"})
                                };
                                with(&root, |x| x.sync = sync_val);
                            }
                            Err(why) => {
                                with(&root, |x| {
                                    x.state = "failed".into();
                                    x.reason = why.clone();
                                    x.sync = json!({"state": "offline", "reason": why});
                                });
                                return ok_reply(id, publish(hub, &root).await)
                            }
                        }
                    }
                    if !file.is_empty() && !Path::new(&file).is_file() && !super::is_design(&file) { return err_reply(id, &format!("{file} does not exist")) }
                    // a design that does not exist yet: a blank one, saved there once the window is up
                    let (arg, new) = if !file.is_empty() && !Path::new(&file).is_file() { (String::new(), Some(file.clone())) } else { (file.clone(), None) };
                    if let Err(why) = spawn(hub, &root, &arg, p["display"].as_str().unwrap_or(""), container, toplevel).await {
                        with(&root, |x| { x.state = "failed".into(); x.reason = why; });
                        return ok_reply(id, publish(hub, &root).await)
                    }
                    if let Some((link, proj_id)) = remote {
                        super::remote::start_mirror(hub.clone(), link, proj_id, root.clone());
                    }
                    if let Some(path) = new {
                        let (hub, root) = (hub.clone(), root.clone());
                        tokio::spawn(async move {
                            let notify = ready_notifier(&root);
                            let deadline = tokio::time::Instant::now() + START_LIMIT;
                            loop {
                                let notified = notify.notified();
                                let st = snapshot(&root).state;
                                if st == "ready" { break }
                                if st != "starting" { return }
                                if tokio::time::timeout_at(deadline, notified).await.is_err() { return }
                            }
                            let locks = root_locks(&root);
                            let _docs = locks.docs.lock().await;
                            // Abort if another file was opened while starting (never Save As the wrong document).
                            let cur = snapshot(&root);
                            if !cur.is_live() || cur.state != "ready" || !cur.file.is_empty() { return }
                            // Fail closed: confirm via `document.list` that the active tab is actually an unbacked
                            // blank document before calling `file.save_as` (never overwrite or Save As the wrong doc).
                            let Ok(list) = command(&root, "document.list", json!({}), Duration::from_secs(5)).await else { return };
                            let Some(docs) = list.get("documents").and_then(Value::as_array) else { return };
                            let active_unbacked = docs.iter().any(|d| {
                                d.get("active").and_then(Value::as_bool) == Some(true)
                                    && is_explicitly_unbacked(d)
                            });
                            if !active_unbacked { return }
                            if let Some(d) = Path::new(&path).parent() { let _ = std::fs::create_dir_all(d); }
                            match command(&root, "file.save_as", json!({"path": path}), Duration::from_secs(30)).await {
                                Ok(res) => {
                                    let doc_id = ensure_active_doc(&root, &res, &path).await.ok().flatten().unwrap_or_default();
                                    let st = file_stamp(&path);
                                    with(&root, |x| {
                                        x.file = path.clone();
                                        if let Some(st) = st {
                                            let key = path_key(&path);
                                            record_tab(x, &key, TabState {
                                                file: path.clone(),
                                                stamp: st,
                                                doc_id,
                                                is_import: false,
                                                doc_rev: None,
                                                inspect_rev: None,
                                            });
                                        }
                                    });
                                }
                                Err(why) => { eprintln!("solidcraft embed: new design not saved: {why}"); with(&root, |x| x.reason = format!("The new design was not saved: {why}")); }
                            }
                            publish(&hub, &root).await;
                        });
                    }
                    ok_reply(id, publish(hub, &root).await)
                }
                "editor.solidcraft.open" => {
                    if file.is_empty() { return err_reply(id, "No file was named") }
                    let fresh = create && super::is_design(&file) && !Path::new(&file).exists();
                    if !fresh && !Path::new(&file).is_file() { return err_reply(id, &format!("{file} does not exist")) }
                    // a switch or same-path refresh while the window is still starting: kept, and opened/reloaded
                    // the moment its control channel answers; not an error and never a second program
                    let queued = with(&root, |x| {
                        let q = x.state == "starting" && x.is_live();
                        if q {
                            x.pending_file = file.clone();
                        }
                        q
                    });
                    if queued { let mut v = publish(hub, &root).await; v["queued"] = json!(true); return ok_reply(id, v) }
                    match if fresh { new_in(hub, &root, &file).await } else { open_in(hub, &root, &file).await } { Ok(()) => ok_reply(id, publish(hub, &root).await), Err(why) => err_reply(id, &why) }
                }
                "editor.solidcraft.detach" => {
                    let keep = p["keep"].as_bool().unwrap_or(false);
                    with(&root, |x| { x.container = 0; x.toplevel = 0; x.parked_at = if keep && x.is_live() { now_s().max(1) } else { 0 }; });
                    ok_reply(id, publish(hub, &root).await)
                }
                "editor.solidcraft.close" => {
                    if let Err(why) = close(hub, &root, p["save"].as_bool().unwrap_or(true), None).await {
                        return err_reply(id, &format!("Could not close SolidCraft: {why}"));
                    }
                    ok_reply(id, publish(hub, &root).await)
                }
                "editor.solidcraft.coedit_resolve" => {
                    let action = p["action"].as_str().unwrap_or("");
                    // the tab the waiting call asked about: the window may show another one by now
                    let asked = coedit_gate(&root).shown()["document_id"].as_str().unwrap_or("").to_string();
                    match action {
                        "save" => {
                            let s = snapshot(&root);
                            if !s.is_live() || s.state != "ready" {
                                return err_reply(id, "SolidCraft is not open for this project");
                            }
                            let docs = locks.docs.lock().await;
                            let path = match show_asked(&root, &asked).await { Ok(p) => p, Err(why) => return err_reply(id, &format!("Could not save SolidCraft design: {why}")) };
                            // a design that was never saved has no file to save to: it gets the name "New 3D part" would give it
                            let fresh = (path.as_deref() == Some("")).then(|| next_part(&root));
                            if let Some(dir) = fresh.as_deref().and_then(|f| Path::new(f).parent()) {
                                if let Err(why) = std::fs::create_dir_all(dir) { return err_reply(id, &format!("Could not save SolidCraft design: {why}")) }
                            }
                            let to = fresh.as_ref().map_or(json!({}), |f| json!({"path": f}));
                            if let Err(why) = command(&root, "file.save", to, Duration::from_secs(20)).await {
                                return err_reply(id, &format!("Could not save SolidCraft design: {why}"));
                            }
                            drop(docs);
                            match (fresh, path) {
                                (Some(f), _) => sync_bridged_file(hub, &root, &f).await,
                                (None, Some(p)) => note_saved(&root, &p),
                                (None, None) => if !s.file.is_empty() { note_saved(&root, &s.file) },
                            }
                            set_coedit_state(hub, &root, Value::Null).await;
                            coedit_gate(&root).resolve(CoeditDecision::Save);
                            ok_reply(id, publish(hub, &root).await)
                        }
                        "keep" => {
                            set_coedit_state(hub, &root, Value::Null).await;
                            coedit_gate(&root).resolve(CoeditDecision::Keep);
                            ok_reply(id, publish(hub, &root).await)
                        }
                        "reload" => {
                            let s = snapshot(&root);
                            if !s.is_live() || s.state != "ready" {
                                return err_reply(id, "SolidCraft is not open for this project");
                            }
                            if let Some((ref link, ref proj_id)) = remote {
                                if let Err(why) = super::remote::sync_pull(hub, link, proj_id, super::remote::PullMode::Discard).await {
                                    return err_reply(id, &format!("Could not pull remote design: {why}"));
                                }
                                set_sync_state(hub, &root, json!({"state": "synced"})).await;
                            }
                            let shown = { let _docs = locks.docs.lock().await; show_asked(&root, &asked).await };
                            let target_file = match shown {
                                Err(why) => return err_reply(id, &format!("Could not reload SolidCraft design: {why}")),
                                Ok(Some(p)) if !asked.is_empty() && !p.is_empty() => p,
                                // an import has no file of its own: the one it was read from
                                Ok(Some(_)) if !asked.is_empty() => s.open_tabs.values().find(|t| t.doc_id == asked).map(|t| t.file.clone())
                                    .or_else(|| super::is_import(&s.file).then(|| s.file.clone())).unwrap_or_default(),
                                _ => if !file.is_empty() { file } else { s.file.clone() },
                            };
                            let rev = if !target_file.is_empty() {
                                reload_file_discard(hub, &root, &target_file).await
                            } else {
                                let _docs = locks.docs.lock().await;
                                let cam = capture_camera(&root).await;
                                let r = command_on(&root, "file.revert_saved", json!({}), Some(&asked), Duration::from_secs(60)).await.map(|_| ());
                                if r.is_ok() {
                                    if let Some(c) = cam {
                                        restore_camera(&root, c).await;
                                    }
                                }
                                r
                            };
                            if let Err(why) = rev {
                                return err_reply(id, &format!("Could not reload SolidCraft design: {why}"));
                            }
                            set_coedit_state(hub, &root, Value::Null).await;
                            coedit_gate(&root).resolve(CoeditDecision::Reload);
                            ok_reply(id, publish(hub, &root).await)
                        }
                        _ => err_reply(id, "action must be save, keep, or reload"),
                    }
                }
                _ => err_reply(id, "unknown method"),
            }
        })
    }
}

/// Poll one live local session for on-disk changes to its displayed `.step`/`.sc` file.
/// Reloads automatically (preserving camera) when the file changed externally and there are no real user edits.
async fn check_disk_reload(hub: &Arc<Hub>, root: &str) {
    let locks = root_locks(root);
    let Ok(_docs) = locks.docs.try_lock() else { return };
    let s = snapshot(root);
    if !s.is_live() || s.state != "ready" || s.remote.is_some() || !s.coedit.is_null() || s.file.is_empty() {
        return;
    }
    let key = path_key(&s.file);
    let Some(cur_stat) = stat_only_stamp(&s.file) else { return };
    let Some(tab) = s.open_tabs.get(&key).cloned() else {
        if let Some(st) = file_stamp(&s.file) {
            with(root, |x| {
                record_tab(x, &key, TabState {
                    file: s.file.clone(),
                    stamp: st,
                    doc_id: String::new(),
                    is_import: super::is_import(&s.file),
                    doc_rev: None,
                    inspect_rev: None,
                });
            });
        }
        return;
    };
    if tab.stamp.stat_tuple() == cur_stat {
        // Capture initial `document.revision` once for `.sc` designs — strictly bound to `tab.doc_id`
        // (and verified active/backed when `doc_id` is empty) so switching tabs never misbinds revisions.
        if !tab.is_import && tab.doc_rev.is_none() {
            if let Ok(r) = command(root, "document.revision", json!({}), Duration::from_secs(2)).await {
                let rev_doc_id = r.get("document_id").and_then(Value::as_str).unwrap_or("");
                if let Some(rev) = r.get("revision").and_then(Value::as_u64) {
                    let bound = !rev_doc_id.is_empty() && if !tab.doc_id.is_empty() {
                        rev_doc_id == tab.doc_id
                    } else {
                        matches!(
                            find_live_tab(root, &s.file, None, false).await,
                            Ok(Some(lt)) if lt.active && lt.has_backing_path && lt.doc_id == rev_doc_id
                        )
                    };
                    if bound {
                        with(root, |x| {
                            if let Some(t) = x.open_tabs.get_mut(&key) {
                                t.doc_rev = Some(rev);
                                if t.doc_id.is_empty() { t.doc_id = rev_doc_id.to_string(); }
                            }
                        });
                    }
                }
            }
        }
        return;
    }
    let Some(cur) = file_stamp(&s.file) else { return };
    if s.skipped_reload_stamp.as_ref().is_some_and(|(f, st)| same_path(f, &s.file) && *st == cur) {
        return;
    }
    if tab.stamp.same_content(&cur) {
        with(root, |x| {
            if let Some(t) = x.open_tabs.get_mut(&key) { t.stamp = cur; }
        });
        return;
    }
    // For `.sc` designs: ONLY treat a revision advance as an in-app Ctrl+S save when:
    // (1) `document.revision` explicitly names this exact tab's `document_id`, AND
    // (2) `document.list` confirms that same active tab is backed and `dirty == false`.
    if !tab.is_import {
        if let Ok(r) = command(root, "document.revision", json!({}), Duration::from_secs(2)).await {
            let rev_doc_id = r.get("document_id").and_then(Value::as_str).unwrap_or("");
            if let Some(rev) = r.get("revision").and_then(Value::as_u64) {
                let doc_matches = !rev_doc_id.is_empty() && (tab.doc_id.is_empty() || rev_doc_id == tab.doc_id);
                if doc_matches && tab.doc_rev.is_some_and(|old| old != rev) {
                    let is_clean_active = matches!(
                        find_live_tab(root, &s.file, (!tab.doc_id.is_empty()).then_some(tab.doc_id.as_str()), false).await,
                        Ok(Some(lt)) if lt.active && lt.has_backing_path && !lt.dirty && lt.doc_id == rev_doc_id
                    );
                    if is_clean_active {
                        with(root, |x| {
                            x.skipped_reload_stamp = None;
                            if let Some(t) = x.open_tabs.get_mut(&key) {
                                t.stamp = cur;
                                t.doc_rev = Some(rev);
                                if t.doc_id.is_empty() { t.doc_id = rev_doc_id.to_string(); }
                            }
                        });
                        return;
                    }
                }
            }
        }
    }
    if let Err(why) = open_in_mode(hub, root, &s.file, true, false).await {
        eprintln!("solidcraft embed: {root}: skipped auto-reload of {}: {why}", s.file);
        // Only suppress repeated retries for confirmed unsaved user edits; transient RPC/busy failures retry next tick.
        if why.contains("unsaved local edits") {
            with(root, |x| x.skipped_reload_stamp = Some((s.file.clone(), cur)));
        } else {
            with(root, |x| x.skipped_reload_stamp = None);
        }
    }
}

/// Continue the startup task for the lifetime of this process. A slow
/// import or a missed control reply delays only this project's next check.
/// Keep disk and health probes ordered within a session, including when a
/// probe lasts longer than the interval. A restart gets its own task.
async fn monitor_ready(hub: &Arc<Hub>, root: &str, gen: u64, port: u16, token: &str) {
    loop {
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let (live, local) = with(root, |s| (
                s.gen == gen && s.is_live() && !s.closing,
                s.state == "ready" && s.remote.is_none() && !s.file.is_empty(),
            ));
            if !live { return }
            if local { check_disk_reload(hub, root).await; }
        }
        let answered = call(port, token, "control.capabilities", json!({}), Duration::from_secs(4)).await.is_ok();
        if with(root, |s| s.gen == gen && s.is_live() && !s.closing && health_step(s, answered)) {
            publish(hub, root).await;
        }
    }
}

pub fn start(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(EmbedRpc));
    if !crate::copy::on() {
        let home = hub.cfg.home.clone();
        tokio::task::spawn_blocking(move || {
            keep_stale_recovery(&home);
        });
    }
    let hub = hub.clone();
    // Parked sessions and install progress are hub-wide.
    tokio::spawn(async move {
        let mut was_installing = false;
        loop {
            tokio::time::sleep(Duration::from_secs(6)).await;
            let limit = parked_limit(std::env::var("BACKPLANE_SOLIDCRAFT_IDLE_S").ok().as_deref());
            let old = parked_victims(&sessions().lock().unwrap(), now_s(), limit);
            for (r, victim) in old {
                if let Err(why) = close(&hub, &r, true, Some(victim)).await {
                    eprintln!("solidcraft embed: leaving the parked program open for {r}: {why}");
                }
            }
            let installing = runtime::running();
            if installing || was_installing {
                let idle: Vec<String> = sessions().lock().unwrap().values().filter(|s| !s.is_live()).map(|s| s.root.clone()).collect();
                for r in idle { publish(&hub, &r).await; }
            }
            was_installing = installing;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parked_cleanup_waits_for_the_editor_to_answer() {
        let mut sessions = HashMap::new();
        let root = String::from("parked");
        sessions.insert(root.clone(), Session { root: root.clone(), state: "starting".into(), pid: 42, parked_at: 1, ..Default::default() });
        assert!(parked_victims(&sessions, 700, 600).is_empty());
        let s = sessions.get_mut(&root).unwrap();
        s.state = "ready".into();
        for _ in 0..SILENT_CHECKS { health_step(s, false); }
        assert_eq!(s.state, "unresponsive");
        assert!(parked_victims(&sessions, 700, 600).is_empty());
        health_step(sessions.get_mut(&root).unwrap(), true);
        assert_eq!(parked_victims(&sessions, 700, 600).len(), 1);
    }

    #[test]
    fn r128_recovery_from_epoch_boot() {
        let home = crate::plat::tmp::dir("recover-clock");
        let rec = recovery_dir(&home);
        std::fs::create_dir_all(&rec).unwrap();
        let name = "60-123-1.sc";
        std::fs::write(rec.join(name), "unsaved").unwrap();
        std::fs::write(rec.join("60-123-1.json"), r#"{"id":"60-123-1","path":"/p/a.sc","saved_at":60}"#).unwrap();
        assert_eq!(keep_recovery(&rec, |_| false), 2);
        keep_recovery(&rec, |_| false);
        assert!(kept_dir(&rec).join(name).exists());
    }

    #[test]
    fn r128_one_day_jump_keeps_five_per_design() {
        let home = crate::plat::tmp::dir("recover-day");
        let rec = recovery_dir(&home);
        let kept = kept_dir(&rec);
        std::fs::create_dir_all(&kept).unwrap();
        // After one day forward, yesterday's 13.5-day-old copies appear 14.5 days old.
        let old = now_s() - RECOVERY_KEEP_S - 43_200;
        for i in 0..8 {
            let id = format!("{}-123-{i}", old + i);
            let path = if i == 7 { "/b/part.sc" } else { "/a/part.sc" };
            let saved = if i == 0 { now_s() } else { old + i };
            let entry = json!({"id":id, "path":path, "saved_at":saved});
            std::fs::write(kept.join(format!("{id}.json")), entry.to_string()).unwrap();
            for ext in ["sc", "lock", "drawings"] {
                std::fs::write(kept.join(format!("{id}.{ext}")), "saved").unwrap();
            }
        }
        keep_recovery(&rec, |_| false);
        for i in 0..8 {
            for ext in ["json", "sc", "lock", "drawings"] {
                let file = kept.join(format!("{}-123-{i}.{ext}", old + i));
                assert_eq!(file.exists(), i != 1 && i != 2, "{file:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_program_starting_does_not_keep_the_probes_lock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = crate::plat::tmp::dir("sc-probe");
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("1-100-1.lock");
        std::fs::write(&lock, "x").unwrap();
        let stop = AtomicBool::new(false);
        let wrong = std::thread::scope(|s| {
            s.spawn(|| while !stop.load(Ordering::Relaxed) { let _ = std::process::Command::new("true").status(); });
            let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
            let mut wrong = 0;
            while std::time::Instant::now() < until { wrong += held(&lock) as u32; }
            stop.store(true, Ordering::Relaxed);
            wrong
        });
        assert_eq!(wrong, 0, "a free lock counted as held");
        let holder = std::fs::File::open(&lock).unwrap();
        holder.lock().unwrap();
        assert!(held(&lock), "a held lock counts as held");
    }

    #[test]
    fn stale_recovery_pruning() {
        assert_eq!(recovery_owner("1796353749-15624-1.sc"), Some((1796353749, 15624)));
        assert_eq!(recovery_owner("1796353749-15624-1.json"), Some((1796353749, 15624)));
        assert_eq!(recovery_owner("1796353749-15624-1.lock"), Some((1796353749, 15624)));
        assert_eq!(recovery_owner("not-a-recovery.sc"), None);
        assert_eq!(recovery_owner("1796353749-0-1.sc"), None);
        let t = crate::plat::tmp::dir("sc-rec");
        let rec = recovery_dir(&t);
        std::fs::create_dir_all(&rec).unwrap();
        let recent = now_s() - 60;
        for ext in ["sc", "json", "lock"] {
            std::fs::write(rec.join(format!("{recent}-100-1.{ext}")), "unsaved").unwrap();
        }
        for f in ["1-100-1.sc", "1-100-1.json", "1-100-1.lock", "1-200-1.sc", "other.txt"] {
            std::fs::write(rec.join(f), "x").unwrap();
        }
        let kept = kept_dir(&rec);
        // An unavailable archive leaves every file in place.
        std::fs::write(&kept, "blocked").unwrap();
        assert_eq!(keep_recovery(&rec, |_| false), 0);
        std::fs::remove_file(&kept).unwrap();
        assert_eq!(keep_recovery(&rec, |pid| pid == 200), 6);
        assert!(kept.join("1-100-1.sc").exists());
        assert!(rec.join("1-200-1.sc").exists());
        assert!(rec.join("other.txt").exists());
        assert_eq!(keep_pid_recovery(&t, 200), 1);
        assert!(kept.join("1-100-1.sc").exists(), "unreadable metadata cannot identify the design");
        for ext in ["sc", "json", "lock"] {
            let name = format!("{recent}-100-1.{ext}");
            assert!(!rec.join(&name).exists());
            assert_eq!(std::fs::read_to_string(kept.join(name)).unwrap(), "unsaved");
        }
    }
    #[test]
    fn assistant_permissions_migrate_only_the_old_default_once() {
        let home = crate::plat::tmp::dir("solidcraft-assistant");
        let f = settings_dir(&home).join("app.ron");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let old = seed_text().replace(r#"\"ask\""#, r#"\"all\""#);
        assert_ne!(old, seed_text());
        assert!(migrate_assistant(&old.replace(r#"\"all\""#, r#"\"edits\""#)).is_none());
        std::fs::write(&f, &old).unwrap();
        seed_settings(&home).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), seed_text());
        std::fs::write(&f, &old).unwrap();
        seed_settings(&home).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), old);
    }

    #[test] fn design_locks_of_a_program_gone_are_removed_and_no_other() {
        let d = crate::plat::tmp::dir("sc-locks"); std::fs::create_dir_all(d.join("mech/sub")).unwrap();
        let host = crate::plat::hub::hostname();
        let lock = |p: &str, host: &str, pid: u32| std::fs::write(d.join(p), json!({"host": host, "user": "u", "app": crate::solidcraft::runtime::VERSION, "pid": pid, "process_exe": "solidcraft"}).to_string()).unwrap();
        lock("mech/.~a.sc.lock", &host, 111); lock("mech/sub/.~b.sc.lock", &host, 111);
        lock("mech/.~live.sc.lock", &host, 222); lock("mech/.~far.sc.lock", "another-computer", 111);
        std::fs::write(d.join("mech/.~junk.sc.lock"), "not json").unwrap();
        assert_eq!(prune_dead_locks_with(&d, |p| p == 222), 2);
        let left: Vec<bool> = [".~a.sc.lock", "sub/.~b.sc.lock", ".~live.sc.lock", ".~far.sc.lock", ".~junk.sc.lock"].iter().map(|f| d.join("mech").join(f).exists()).collect();
        assert_eq!(left, [false, false, true, true, true], "only this computer's locks whose process is gone");
    }
    /// "Save & Continue" saves the tab the waiting call asked about, not the one in front, and names a design that has no file.
    #[tokio::test]
    async fn the_banner_saves_the_design_it_asked_about() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let base = crate::plat::tmp::short_dir("sc-save");
        let (home, proj) = (base.join("home"), base.join("PROJ~1"));
        for d in [&home, &proj] { std::fs::create_dir_all(d).unwrap(); }
        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let root = proj.to_string_lossy().into_owned();
        let _ = hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"case","root":root,"at":1})).await;
        let (mut conn, _) = hub.connect(true);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
        let said: Arc<Mutex<Vec<String>>> = Default::default(); let log = said.clone();
        let srv = tokio::spawn(async move { while let Ok((s, _)) = l.accept().await { let log = log.clone(); tokio::spawn(async move {
            let mut s = BufReader::new(s); let mut line = String::new(); let _ = s.read_line(&mut line).await;
            let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null); let cmd = v["params"]["command"].as_str().unwrap_or("").to_string();
            let r = if cmd == "document.list" { json!({"documents": [{"document_id": "front", "name": "a", "path": "/p/a.sc", "active": true, "dirty": false}, {"document_id": "asked", "name": "Untitled", "path": null, "active": false, "dirty": true}]}) }
                else { log.lock().unwrap().push(format!("{cmd} {}", v["params"]["params"])); json!({}) };
            let _ = s.get_mut().write_all(format!("{}\n", json!({"ok": true, "id": v["id"], "result": r})).as_bytes()).await;
        }); } });
        set_control_for_test(&root, port, "tok", "/p/a.sc");
        let mut ticket = coedit_gate(&root).ask(json!({"state": "waiting_save", "document_id": "asked"})); show_coedit(&hub, &root, Value::Null).await;
        // an edit that starts or ends elsewhere does not take the question away
        show_coedit(&hub, &root, json!({"state": "editing"})).await; assert_eq!(coedit_state_for_test(&root)["state"], "waiting_save");
        let r = hub.request(&mut conn, &json!({"id": 1, "m": "editor.solidcraft.coedit_resolve", "p": {"project": root, "action": "save"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!(r["ok"], true, "{r}");
        let said = said.lock().unwrap().clone();
        assert_eq!(said[..2], ["document.activate {\"document_id\":\"asked\"}".to_string(), format!("file.save {}", json!({"path": proj.join("mech").join("part-1.sc")}))], "{said:?}");
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), ticket.answer()).await.unwrap(), CoeditDecision::Save);
        assert!(coedit_state_for_test(&root).is_null());
        // whoever asks after that waits for an answer of their own
        let mut late = coedit_gate(&root).ask(json!({})); assert!(tokio::time::timeout(Duration::from_millis(50), late.answer()).await.is_err()); coedit_gate(&root).leave(late.request);
        set_live_for_test(&root, false); srv.abort();
    }

    /// A recovery entry whose program still holds its lock is not archived, whatever its pid says out here (a sandboxed one is always 2).
    #[test]
    fn a_held_recovery_entry_is_left_alone() {
        let d = crate::plat::tmp::dir("sc-held"); let rec = d.join("recovery"); std::fs::create_dir_all(&rec).unwrap();
        for n in ["70-2-0.sc", "70-2-0.lock", "60-2-0.sc", "60-2-0.lock"] { std::fs::write(rec.join(n), "x").unwrap(); }
        let live = std::fs::File::open(rec.join("70-2-0.lock")).unwrap(); live.lock().unwrap();
        assert_eq!(keep_recovery(&rec, |_| false), 2);
        assert!(rec.join("70-2-0.sc").exists() && rec.join("70-2-0.lock").exists() && !rec.join("60-2-0.sc").exists());
        live.unlock().unwrap(); assert_eq!(keep_recovery(&rec, |_| false), 2, "its program gone, it is archived");
    }

    /// A window of SolidCraft's Flatpak, from attach to close, through a stand-in `flatpak`.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_flatpak_session_gets_its_folders_and_ends_whole() {
        let base = crate::plat::tmp::short_dir("sc-fp"); let (home, proj, fp) = (base.join("home"), base.join("proj"), base.join("flatpak"));
        std::fs::create_dir_all(proj.join("mech")).unwrap(); std::fs::write(proj.join("mech/a.step"), "ISO-10303-21;").unwrap(); std::fs::create_dir_all(&home).unwrap();
        let noted = base.join("noted"); let gone = base.join("gone");
        flatpak::stand_in_program(&fp);
        // slow to go, as a program that saves its recovery files is
        flatpak::stand_in(&base.join("user"), flatpak::IDS[0], "0.79.0", &format!("#!/bin/sh\ntrap 'sleep 0.4; echo x > \"{g}\"; exit 0' TERM\necho \"$$ $SOLIDCRAFT_CONTROL_TOKEN $DISPLAY [$WAYLAND_DISPLAY] $XDG_DATA_HOME $SOLIDCRAFT_SETTINGS_DIR $WINIT_UNIX_BACKEND $PWD $1 $3 $4\" > '{n}.tmp'; mv '{n}.tmp' '{n}'\nwhile :; do sleep 0.05; done\n", g = gone.display(), n = noted.display()), "#!/bin/sh\n");
        runtime::test_flatpaks().lock().unwrap().insert(home.clone(), (vec![flatpak::Place { dir: base.join("user"), option: "--user".into(), name: "user".into() }], fp.clone()));
        let cfg = crate::hub::Cfg { home: home.clone(), version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap(); start(&hub);
        let root = proj.to_string_lossy().into_owned();
        let _ = hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"case","root":root,"at":1})).await; let (mut conn, _) = hub.connect(true);
        let r = hub.request(&mut conn, &json!({"id": 1, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "mech/a.step", "container": 9, "toplevel": 8, "display": ":99"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["state"].as_str(), r["version"].as_str(), r["runtime"]["flatpak"]["id"].as_str()), (Some("starting"), Some("0.79.0"), Some(flatpak::IDS[0])), "{r}");
        for _ in 0..400 { if noted.is_file() { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let args = std::fs::read_to_string(base.join("flatpak.args")).unwrap(); let a: Vec<&str> = args.lines().collect(); let port = r["control_port"].to_string();
        let session = home.join("solidcad").join(crate::files::kicad::kserve::digest(&root)); assert!(session.is_dir());
        let p = |p: &Path| p.to_string_lossy().into_owned();
        let want = [vec!["run", "--user", "--arch=x86_64", "--branch=stable", "--nosocket=wayland", "--nosocket=fallback-x11", "--socket=x11"].into_iter().map(String::from).collect(), vec![format!("--cwd={root}")],
            [proj.clone(), session, settings_dir(&home), control_dir(&home), data_dir(&home)].iter().map(|d| format!("--filesystem={}", p(d))).collect(),
            vec![format!("--env=SOLIDCRAFT_SETTINGS_DIR={}", p(&settings_dir(&home))), format!("--env=SOLIDCRAFT_CONTROL_DIR={}", p(&control_dir(&home))), "--env=SOLIDCRAFT_NO_TELEMETRY=1".into(), "--env=SOLIDCRAFT_UPDATE_CHECK=0".into(), "--env=WINIT_UNIX_BACKEND=x11".into(),
                "--command=env".into(), flatpak::IDS[0].into(), format!("XDG_DATA_HOME={}", p(&data_dir(&home))), "solidcraft".into(), "--control".into(), port, "--new-instance".into(), p(&proj.join("mech/a.step"))]].concat();
        assert_eq!(a, want, "the token is in no argument");
        assert!(!std::fs::read_to_string(base.join("flatpak.data")).unwrap().contains(&p(&home)), "flatpak itself would look for the person's apps there");
        let text = std::fs::read_to_string(&noted).unwrap(); let n: Vec<&str> = text.trim().split(' ').collect(); let inner: u32 = n[0].parse().unwrap();
        assert_eq!((n[1].len(), &n[2..]), (64, &[":99", "[]", &p(&data_dir(&home)), &p(&settings_dir(&home)), "x11", &root, "--control", "--new-instance", &p(&proj.join("mech/a.step"))][..]));
        // a file outside: refused before a save that would vanish, explained after an open that fails
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        with(&root, |s| { s.state = "ready".into(); s.port = l.local_addr().unwrap().port(); });
        let why = command(&root, "file.save_as", json!({"path": "/elsewhere/a.sc"}), Duration::from_secs(5)).await.unwrap_err(); assert!(why.contains("runs as a Flatpak") && why.contains("/elsewhere/a.sc"), "{why}");
        assert!(control(&root).unwrap().unseen(&p(&proj.join("mech/new.sc"))).is_none());
        // closed: the program inside is waited for, though `flatpak run` went at once
        close(&hub, &root, false, None).await.unwrap();
        for _ in 0..400 { if !is_live(&root) { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        assert!(gone.is_file() && !crate::plat::proc::alive(inner) && snapshot(&root).state == "stopped");
        runtime::test_flatpaks().lock().unwrap().remove(&home);
    }

    /// The whole of a session against a stand-in program: it notes its arguments and environment and waits; the test answers on the
    /// port the hub chose, as the program's control channel would.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_session_from_attach_to_close() {
        let base = crate::plat::tmp::short_dir("sc-e");
        let (home, proj, bin) = (base.join("home"), base.join("proj"), base.join("bin"));
        for d in [&home, &proj.join("mech"), &bin] { std::fs::create_dir_all(d).unwrap(); }
        for f in ["mech/a.step", "mech/b.step"] { std::fs::write(proj.join(f), "ISO-10303-21;").unwrap(); }
        let cfg = crate::hub::Cfg { home: home.clone(), version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        let root = proj.to_string_lossy().into_owned();
        let _ = hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"case","root":root,"at":1})).await;
        let (mut conn, _) = hub.connect(true);
        let key = info_key(&root);
        let info = |hub: &Arc<Hub>| serde_json::from_str::<Value>(hub.info_now()[&key].as_str().unwrap_or("null")).unwrap_or(Value::Null);
        // no SolidCraft: the pane is told, nothing starts
        let r = hub.request(&mut conn, &json!({"id": 1, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "mech/a.step", "container": 9, "toplevel": 8, "display": ":99"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["ok"].as_bool(), r["state"].as_str(), r["runtime"]["installed"].as_bool(), r["pid"].as_u64()), (Some(true), Some("stopped"), Some(false), Some(0)), "{r}");
        // a folder the hub does not know, and a file SolidCraft does not open, are refused
        let r = hub.request(&mut conn, &json!({"id": 2, "m": "editor.solidcraft.attach", "p": {"project": "/nonexistent-elsewhere", "file": "a.step"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("not in a project"), "{r}");
        let r = hub.request(&mut conn, &json!({"id": 3, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "x.kicad_pcb"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert!(r["ok"] == false, "{r}");
        let r = hub.request(&mut conn, &json!({"id": 4, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "mech/gone.step", "container": 1}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("does not exist"), "{r}");
        // the stand-in program
        let noted = base.join("noted");
        crate::plat::tmp::exe(&bin.join("solidcraft"), format!("#!/bin/sh\necho \"$@\" > '{n}.tmp'\necho \"$SOLIDCRAFT_CONTROL_TOKEN $DISPLAY [$WAYLAND_DISPLAY] $SOLIDCRAFT_CONTROL_DIR $SOLIDCRAFT_SETTINGS_DIR $XDG_DATA_HOME $SOLIDCRAFT_NO_TELEMETRY $SOLIDCRAFT_UPDATE_CHECK\" >> '{n}.tmp'\nmv '{n}.tmp' '{n}'\nexec sleep 300\n", n = noted.display()));
        runtime::test_over().lock().unwrap().insert(home.clone(), bin.clone());
        let r = hub.request(&mut conn, &json!({"id": 5, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "mech/a.step", "container": 9, "toplevel": 8, "display": ":99"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["state"].as_str(), r["gen"].as_u64(), r["container"].as_u64(), r["runtime"]["installed"].as_bool()), (Some("starting"), Some(1), Some(9), Some(true)), "{r}");
        let pid = r["pid"].as_u64().unwrap() as u32; assert!(pid > 0 && crate::plat::proc::alive(pid));
        assert_eq!(control(&root), None, "no channel for the agent before the window is ready");
        // a switch while it starts (a person picking another file in Mech at once): kept for the moment it is ready, never a second program
        let q = hub.request(&mut conn, &json!({"id": 4, "m": "editor.solidcraft.open", "p": {"project": root, "file": "mech/b.step"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((q["ok"].as_bool(), q["queued"].as_bool(), q["pid"].as_u64(), q["gen"].as_u64()), (Some(true), Some(true), Some(pid as u64), Some(1)), "{q}");
        for _ in 0..200 { if noted.is_file() { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let text = std::fs::read_to_string(&noted).unwrap(); let mut lines = text.lines();
        let args: Vec<&str> = lines.next().unwrap().split(' ').collect(); let env: Vec<&str> = lines.next().unwrap().split(' ').collect();
        assert_eq!((args[0], args[2], args[3]), ("--control", "--new-instance", proj.join("mech/a.step").to_str().unwrap()));
        let port: u16 = args[1].parse().unwrap(); assert_eq!(r["control_port"], port);
        assert_eq!((env[0].len(), env[1], env[2]), (64, ":99", "[]"), "a token of 256 bits, the client's display, never Wayland");
        assert_eq!((Path::new(env[3]), Path::new(env[4])), (control_dir(&home).as_path(), settings_dir(&home).as_path()));
        assert_eq!(env[5..], [data_dir(&home).to_str().unwrap(), "1", "0"], "its recovery folder is the hub's; no statistics, no update check");
        // the first start's settings were seeded, and a later start leaves the person's changes alone
        let seeded = std::fs::read_to_string(settings_dir(&home).join("app.ron")).unwrap(); assert_eq!(seeded, seed_text());
        assert!(seeded.contains(r#"\"ai_permissions\":\"ask\""#));
        let theirs = "{\n    \"egui\": \"(x)\",\n    \"solidcraft.prefs\": \"{\\\"preferences\\\":{\\\"ai_permissions\\\":\\\"edits\\\",\\\"check_updates\\\":true}}\",\n}\n";
        std::fs::write(settings_dir(&home).join("app.ron"), theirs).unwrap(); seed_settings(&home).unwrap();
        let now = std::fs::read_to_string(settings_dir(&home).join("app.ron")).unwrap();
        assert_eq!(now, theirs);
        std::fs::write(settings_dir(&home).join("app.ron"), "{\n}\n").unwrap(); seed_settings(&home).unwrap();
        assert_eq!(std::fs::read_to_string(settings_dir(&home).join("app.ron")).unwrap(), "{\n}\n");
        let token = env[0].to_string();
        // its control channel answers: ready, with its version
        let opened = Arc::new(Mutex::new(Vec::<String>::new()));
        let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        { let (opened, token) = (opened.clone(), token.clone()); tokio::spawn(async move { loop {
            let Ok((s, _)) = l.accept().await else { return }; let (r, mut w) = s.into_split(); let mut line = String::new();
            if BufReader::new(r).read_line(&mut line).await.unwrap_or(0) == 0 { continue }
            let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            let reply = if v["token"] != token.as_str() { json!({"ok": false, "error": "unauthorized"}) } else if v["method"] == "control.capabilities" { json!({"id": 1, "ok": true, "result": {"version": crate::solidcraft::runtime::VERSION}}) }
                else if v["params"]["command"] == "document.list" { json!({"id": 1, "ok": true, "result": {"documents": []}}) }
                else { opened.lock().unwrap().push(format!("{} {}", v["params"]["command"].as_str().unwrap_or(""), v["params"]["params"]["path"].as_str().unwrap_or(""))); json!({"id": 1, "ok": true, "result": {}}) };
            let _ = w.write_all(format!("{reply}\n").as_bytes()).await;
        } }); }
        for _ in 0..200 { if info(&hub)["state"] == "ready" { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        for _ in 0..200 { if info(&hub)["file"].as_str() == proj.join("mech/b.step").to_str() { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let i = info(&hub); assert_eq!((i["state"].as_str(), i["file"].as_str()), (Some("ready"), proj.join("mech/b.step").to_str()), "the file asked for while starting is the one shown once ready: {i}");
        assert_eq!(control(&root).map(|c| (c.port, c.token)), Some((port, token.clone())));
        // another part: opened in the same program (the same pid and generation)
        let r = hub.request(&mut conn, &json!({"id": 6, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "mech/b.step", "container": 9, "toplevel": 8}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["pid"].as_u64(), r["gen"].as_u64(), r["file"].as_str()), (Some(pid as u64), Some(1), proj.join("mech/b.step").to_str()), "{r}");
        let r = hub.request(&mut conn, &json!({"id": 7, "m": "editor.solidcraft.open", "p": {"project": root, "file": "mech/a.step"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!(r["file"].as_str(), proj.join("mech/a.step").to_str(), "{r}");
        assert_eq!(*opened.lock().unwrap(), vec![format!("doc.open {}", proj.join("mech/b.step").display()), format!("doc.open {}", proj.join("mech/a.step").display())]);
        // a new part: a tab of its own, saved at the first free mech/part-N.sc at once
        let r = hub.request(&mut conn, &json!({"id": 30, "m": "editor.solidcraft.open", "p": {"project": root, "create": true}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["ok"].as_bool(), r["file"].as_str(), r["pid"].as_u64()), (Some(true), proj.join("mech/part-1.sc").to_str(), Some(pid as u64)), "{r}");
        assert_eq!(opened.lock().unwrap()[2..], ["file.new ".to_string(), format!("file.save_as {}", proj.join("mech/part-1.sc").display())]);
        let r = hub.request(&mut conn, &json!({"id": 31, "m": "editor.solidcraft.open", "p": {"project": root, "create": true, "file": "mech/a.step"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!(r["ok"], false, "a new design is a .sc: {r}");
        std::fs::write(proj.join("mech/part-1.sc"), "x").unwrap(); assert_eq!(next_part(&root), proj.join("mech/part-2.sc").to_string_lossy());
        let r = hub.request(&mut conn, &json!({"id": 32, "m": "editor.solidcraft.open", "p": {"project": root, "file": "mech/a.step"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap(); assert_eq!(r["ok"], true);
        // detached: the window floats; brought back: in the pane again; the program is the same one throughout
        let r = hub.request(&mut conn, &json!({"id": 8, "m": "editor.solidcraft.detach", "p": {"project": root}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["container"].as_u64(), r["state"].as_str(), r["pid"].as_u64()), (Some(0), Some("ready"), Some(pid as u64)));
        let r = hub.request(&mut conn, &json!({"id": 9, "m": "editor.solidcraft.bring_back", "p": {"project": root, "container": 19, "toplevel": 18}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["container"].as_u64(), r["toplevel"].as_u64(), r["pid"].as_u64()), (Some(19), Some(18), Some(pid as u64)));
        // the pane leaves and keeps the window: parked; back in a pane: not parked
        let r = hub.request(&mut conn, &json!({"id": 20, "m": "editor.solidcraft.detach", "p": {"project": root, "keep": true}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["parked"].as_bool(), r["state"].as_str()), (Some(true), Some("ready")), "{r}");
        let victim = park_key(&snapshot(&root)).unwrap();
        assert_eq!(parked_victims(&sessions().lock().unwrap(), now_s() + 700, 600), vec![(norm_root(&root), victim)]);
        let r = hub.request(&mut conn, &json!({"id": 21, "m": "editor.solidcraft.attach", "p": {"project": root, "container": 19, "toplevel": 18}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["parked"].as_bool(), r["pid"].as_u64(), r["file"].as_str()), (Some(false), Some(pid as u64), proj.join("mech/a.step").to_str()), "{r}");
        // A previous scan must not close the session now back in a pane.
        close(&hub, &root, true, Some(victim)).await.unwrap();
        let back = snapshot(&root);
        assert!(back.pid == pid && !back.closing);
        // closed: stopped, the process gone, no channel left
        let r = hub.request(&mut conn, &json!({"id": 10, "m": "editor.solidcraft.close", "p": {"project": root}})).await.into_iter().find(|f| f["t"] == "reply").unwrap(); assert_eq!(r["ok"], true);
        for _ in 0..200 { if info(&hub)["state"] == "stopped" { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let i = info(&hub); assert_eq!((i["state"].as_str(), i["pid"].as_u64(), i["reason"].as_str(), i["control_port"].as_u64()), (Some("stopped"), Some(0), Some("closed"), Some(0)), "{i}");
        assert!(!crate::plat::proc::alive(pid) && control(&root).is_none());
        let r = hub.request(&mut conn, &json!({"id": 11, "m": "editor.solidcraft.bring_back", "p": {"project": root, "container": 1, "toplevel": 1}})).await.into_iter().find(|f| f["t"] == "reply").unwrap(); assert_eq!(r["ok"], false);
        // a program that dies at once: failed, with what it said
        crate::plat::tmp::exe(bin.join("solidcraft"), "#!/bin/sh\necho 'error: no GPU adapter' >&2\nexit 7\n");
        let r = hub.request(&mut conn, &json!({"id": 12, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "mech/a.step"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap(); assert_eq!(r["gen"], 2, "{r}");
        for _ in 0..200 { if info(&hub)["state"] == "failed" { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let i = info(&hub); assert!(i["state"] == "failed" && i["reason"].as_str().unwrap().contains("code 7") && i["reason"].as_str().unwrap().contains("no GPU adapter"), "{i}");
        runtime::test_over().lock().unwrap().remove(&home);
    }

    #[test]
    fn close_saves_only_a_dirty_active_design() {
        let tabs = |file: Value, dirty: Value| json!({"documents": [
            {"active": false, "path": "other.sc", "dirty": true},
            {"active": true, "path": file, "dirty": dirty}
        ]});
        let mut parked = tabs(json!("old.sc"), json!(false));
        assert!(other_design_needs_save(&parked), "closing the program would take other.sc with it");
        parked["documents"][0]["dirty"] = Value::Null;
        assert!(other_design_needs_save(&parked));
        parked["documents"][0]["dirty"] = json!(false);
        parked["documents"][1]["dirty"] = json!(true);
        assert!(!other_design_needs_save(&parked), "file.save can save the active design");
        parked["documents"][0] = json!({"active":false, "path":"import.step", "dirty":true});
        assert!(!other_design_needs_save(&parked));
        assert!(!active_design_needs_save(&tabs(json!("old.sc"), json!(false))).unwrap());
        assert!(active_design_needs_save(&tabs(json!("edited.sc"), json!(true))).unwrap());
        assert!(!active_design_needs_save(&tabs(Value::Null, json!(true))).unwrap());
        assert!(!active_design_needs_save(&tabs(json!("import.step"), json!(true))).unwrap());
        assert!(active_design_needs_save(&tabs(json!("old.sc"), Value::Null)).is_err());
        assert!(active_design_needs_save(&json!({})).is_err());
    }

    #[test]
    fn latest_named_attach_wins_during_startup() {
        let mut s = Session { file: "a.sc".into(), state: "starting".into(), ..Default::default() };
        queue_attach_file(&mut s, "b.sc");
        queue_attach_file(&mut s, "");
        assert_eq!(s.pending_file, "b.sc", "moving the pane makes no file choice");
        queue_attach_file(&mut s, "a.sc");
        assert!(s.pending_file.is_empty(), "do not switch to B after A opens");
        s.pending_file = "a.sc".into();
        queue_attach_file(&mut s, "a.sc");
        assert_eq!(s.pending_file, "a.sc", "keep an explicit same-file refresh");
    }

    #[test]
    fn unsaved_docs_parser_fails_closed_and_camera_sanitizer_strips_up() {
        assert_eq!(
            parse_unsaved_docs(&json!({"documents": [{"path": "/p/a.sc", "dirty": false, "active": true}]}), "").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            parse_unsaved_docs(&json!({"documents": [{"path": "/p/a.sc", "dirty": true, "active": true}]}), "").unwrap(),
            vec!["/p/a.sc".to_string()]
        );
        assert!(parse_unsaved_docs(&json!({"documents": [{"path": "/p/a.sc"}]}), "").is_err(), "missing dirty flag must fail closed");
        assert!(parse_unsaved_docs(&json!({"unexpected": true}), "").is_err(), "malformed payload must fail closed");

        let cam = sanitize_camera_for_apply(&json!({
            "camera": {"target": [1.0, 2.0, 3.0], "yaw": 0.5, "pitch": 0.4, "distance": 120.0, "up": "z", "fov": 0.0}
        })).unwrap();
        assert!(cam.get("up").is_none(), "view.apply refuses up: {cam}");
        assert_eq!(cam["distance"], 120.0);
        assert!(sanitize_camera_for_apply(&json!({"camera": {"target": [0, 0, 0], "yaw": 0, "pitch": 0, "distance": 0.0}})).is_none());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn remote_attach_syncs_mirror_spawns_solidcraft_and_closes_cleanly() {
        use crate::net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router};

        let owner = node_extra("sc-emb-owner", false, false, None).await;
        let viewer = node_extra("sc-emb-viewer", false, false, None).await;
        know(&owner, &viewer);
        know(&viewer, &owner);
        let link = link_by_code(&owner, &viewer).await;

        let proj = owner.home.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        std::fs::write(proj.join("mech/case.sc"), b"sc-remote-v1").unwrap();
        owner.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"Case","root":proj.to_string_lossy(),"at":1})).await.unwrap();

        let s_owner = FarSync::new(FarStore::open(&owner.home).unwrap(), owner.p.clone());
        let s_viewer = FarSync::new(FarStore::open(&viewer.home).unwrap(), viewer.p.clone());
        viewer.hub.set_far_router(Arc::new(Router::with_copy(s_viewer.clone(), false)));
        peerws::start(&owner.hub, s_owner.clone());
        peerws::start(&viewer.hub, s_viewer.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let owner_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let ho = owner.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = listener.accept().await else { break };
                let h = ho.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let (hv, sv2, l2) = (viewer.hub.clone(), s_viewer.clone(), link.clone());
        let conn = tokio::spawn(async move { let _ = peerws::connect_outbound(hv, sv2, l2, owner_url).await; });
        for _ in 0..100 {
            if peerws::connected(&owner.home, &link) && peerws::connected(&viewer.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert!(peerws::connected(&owner.home, &link));

        let rem_proj = format!("{link}~p1");
        viewer.hub.commit(&json!({"$":"ProjectCreated","id":rem_proj,"title":"Case","root":"/remote/proj","at":1})).await.unwrap();
        start(&viewer.hub);
        super::super::remote::start(&viewer.hub);

        let bin = viewer.home.join("standin-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let noted = viewer.home.join("noted");
        crate::plat::tmp::exe(&bin.join("solidcraft"), format!("#!/bin/sh\necho \"$@\" > '{n}'\nexec sleep 300\n", n = noted.display()));
        runtime::test_over().lock().unwrap().insert(viewer.home.clone(), bin.clone());

        let (mut vconn, _) = viewer.hub.connect(true);
        let r = viewer.hub.request(&mut vconn, &json!({
            "id": 1, "m": "editor.solidcraft.attach",
            "p": {"project": rem_proj, "remote": rem_proj, "file": "mech/case.sc", "container": 7, "toplevel": 5, "display": ":99"}
        })).await.into_iter().find(|f| f["t"] == "reply").unwrap();

        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["state"], "starting", "{r}");
        assert_eq!(r["remote"], rem_proj, "{r}");
        assert_eq!(r["sync"]["state"], "synced", "{r}");
        // Give the background mirror loop time to receive the initial farwatch baseline while SolidCraft is still starting;
        // it must not overwrite `sync.state` with a false "conflict" while the window is starting.
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(snapshot(&r["root"].as_str().unwrap()).sync["state"], "synced", "mirror must not flash conflict while SolidCraft is starting");
        let mirror = super::super::remote::cache_dir(&viewer.home, &link, "p1");
        assert_eq!(r["root"], mirror.to_string_lossy().as_ref(), "{r}");
        assert_eq!(std::fs::read(mirror.join("mech/case.sc")).unwrap(), b"sc-remote-v1");

        for _ in 0..100 { if noted.is_file() { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        assert!(std::fs::read_to_string(&noted).unwrap().contains(&mirror.join("mech/case.sc").to_string_lossy().into_owned()));

        let _ = viewer.hub.request(&mut vconn, &json!({"id": 2, "m": "editor.solidcraft.close", "p": {"remote": rem_proj, "save": false}})).await;
        runtime::test_over().lock().unwrap().remove(&viewer.home);
        conn.abort();
        srv.abort();
    }

    #[tokio::test]
    async fn open_in_reuses_open_tab_on_unchanged_and_reloads_on_edit_or_force() {
        let dir = crate::plat::tmp::dir("sc-tab-reuse");
        let home = dir.join("home");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        let fa = proj.join("a.step");
        let fb = proj.join("b.step");
        std::fs::write(&fa, b"STEP-A-v1").unwrap();
        std::fs::write(&fb, b"STEP-B-v1").unwrap();
        let fa_s = fa.to_string_lossy().into_owned();
        let fb_s = fb.to_string_lossy().into_owned();

        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        // (a_active, a_dirty, fail_revert, fail_list, empty_doc_id)
        let state = Arc::new(Mutex::new((true, false, false, false, false)));
        let (log_srv, state_srv, fa_srv, fb_srv) = (log.clone(), state.clone(), fa_s.clone(), fb_s.clone());
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let (log_c, state_c, fa_c, fb_c) = (log_srv.clone(), state_srv.clone(), fa_srv.clone(), fb_srv.clone());
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let method = v["method"].as_str().unwrap_or("");
                    if method == "ui.camera" {
                        log_c.lock().unwrap().push("ui.camera".to_string());
                        let res = json!({"ok": true, "id": v["id"], "result": {"camera": {"target": [1.0, 2.0, 3.0], "yaw": 0.5, "pitch": 0.4, "distance": 120.0, "up": "z"}}});
                        let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                        return;
                    }
                    let cmd = v["params"]["command"].as_str().unwrap_or("").to_string();
                    log_c.lock().unwrap().push(cmd.clone());
                    let (a_active, a_dirty, fail_revert, fail_list, empty_doc_id) = *state_c.lock().unwrap();
                    let res = match cmd.as_str() {
                        "doc.open" => {
                            let p = v["params"]["params"]["path"].as_str().unwrap_or("");
                            let id = if p.ends_with("a.step") { "doc-a" } else { "doc-b" };
                            json!({"ok": true, "id": v["id"], "result": {"document_id": id, "active": true}})
                        }
                        "document.list" => if fail_list {
                            json!({"ok": false, "id": v["id"], "error": "list unavailable"})
                        } else {
                            let a_id = if empty_doc_id { "" } else { "doc-a" };
                            json!({"ok": true, "id": v["id"], "result": {"documents": [
                                {"document_id": a_id, "path": fa_c, "active": a_active, "dirty": a_dirty},
                                {"document_id": "doc-b", "path": fb_c, "active": !a_active, "dirty": false}
                            ]}})
                        },
                        "document.activate" => {
                            if v["params"]["params"]["document_id"].as_str() == Some("doc-a") {
                                state_c.lock().unwrap().0 = true;
                            }
                            json!({"ok": true, "id": v["id"], "result": {"ok": true}})
                        }
                        "file.revert_saved" => if a_dirty && v["params"]["document"] != "doc-a" {
                            json!({"ok": false, "id": v["id"], "error": "name the dirty document"})
                        } else if fail_revert {
                            json!({"ok": false, "id": v["id"], "error": "disk read failed"})
                        } else {
                            json!({"ok": true, "id": v["id"], "result": {"document_id": "doc-a-v2", "active": true}})
                        },
                        _ => json!({"ok": true, "id": v["id"], "result": {}}),
                    };
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });
        let root_str = proj.to_string_lossy().into_owned();
        with(&root_str, |s| {
            s.state = "ready".into();
            s.pid = 4242;
            s.port = port;
            s.token = "tok".into();
        });
        set_tab_limit_for_test(&root_str, 4); // this window keeps A and B open (the default closes the one shown before)

        // 1. Open A -> doc.open (active: true => no redundant document.activate!)
        open_in(&hub, &root_str, &fa_s).await.unwrap();
        // 2. Open B -> doc.open
        open_in(&hub, &root_str, &fb_s).await.unwrap();
        // 3. Switch back to A unchanged -> fast-path document.activate (zero doc.open!)
        open_in(&hub, &root_str, &fa_s).await.unwrap();
        // 4. Edit A on disk while user manually clicked B (a_active=false): verifies live tab via document.list, activates doc-a, then file.revert_saved!
        *state.lock().unwrap() = (false, false, false, false, false);
        std::fs::write(&fa, b"STEP-A-v2-edited").unwrap();
        open_in(&hub, &root_str, &fa_s).await.unwrap();
        // 5. Dirty A tab: reload_file MUST refuse and preserve unsaved edits (no file.revert_saved, no doc.open!)
        *state.lock().unwrap() = (true, true, false, false, false);
        let err_dirty = reload_file(&hub, &root_str, &fa_s).await.unwrap_err();
        assert!(err_dirty.contains("unsaved local edits"), "{err_dirty}");
        // 6. Clean A tab, failed revert: reload_file MUST propagate Err and NEVER fall through to stale doc.open!
        *state.lock().unwrap() = (true, false, true, false, false);
        let err_rev = reload_file(&hub, &root_str, &fa_s).await.unwrap_err();
        assert!(err_rev.contains("disk read failed"), "{err_rev}");
        // 7. document.list lookup error: MUST fail closed (never treat as absent / never fall through to stale doc.open!)
        *state.lock().unwrap() = (true, false, false, true, false);
        let err_list = reload_file(&hub, &root_str, &fa_s).await.unwrap_err();
        assert!(err_list.contains("list unavailable"), "{err_list}");
        // 8. Inactive tab with empty document_id: MUST refuse untargeted file.revert_saved!
        *state.lock().unwrap() = (false, false, false, false, true);
        let err_id = reload_file(&hub, &root_str, &fa_s).await.unwrap_err();
        assert!(err_id.contains("document_id"), "{err_id}");

        let cmds = log.lock().unwrap().clone();
        assert_eq!(cmds, vec![
            "doc.open", "document.list", // each fresh open then counts the window's designs against the limit
            "doc.open", "document.list",
            "document.list", "document.activate", // fast-path verifies doc_id still belongs to file before activating
            "document.list", "document.activate", "ui.camera", "document.list", "file.revert_saved", "view.apply",
            "document.list",
            "document.list", "ui.camera", "document.list", "file.revert_saved",
            "document.list",
            "document.list",
        ]);

        // Explicit discard names the verified tab in a multi-document window.
        *state.lock().unwrap() = (true, true, false, false, false);
        reload_file_discard(&hub, &root_str, &fa_s).await.unwrap();

        // the default, one design per window: a design not open yet is opened, then the window's others are closed (each made active,
        // then closed) and the new one shown again, so the window's tab strip holds the one design Mech shows
        set_tab_limit_for_test(&root_str, 1);
        *state.lock().unwrap() = (true, false, false, false, false);
        let fc = proj.join("c.step"); std::fs::write(&fc, b"STEP-C").unwrap();
        log.lock().unwrap().clear();
        open_in(&hub, &root_str, &fc.to_string_lossy()).await.unwrap();
        let cmds = log.lock().unwrap().clone();
        assert_eq!(cmds.first().map(String::as_str), Some("doc.open"), "the new design opens first: {cmds:?}");
        // (this stand-in answers C's open with B's document id, so B is the design on show and A the one other)
        assert_eq!(cmds.iter().filter(|c| *c == "document.close").count(), 1, "then the other design is closed: {cmds:?}");
        assert_eq!(cmds.last().map(String::as_str), Some("document.activate"), "and the new one is on show again: {cmds:?}");
        let order = with(&root_str, |s| s.tab_order.clone());
        assert!(order.contains(&path_key(&fc.to_string_lossy())) && !order.contains(&path_key(&fa_s)), "the closed design is no longer tracked: {order:?}");
        assert!(cmds.windows(2).any(|w| w == ["document.activate", "document.close"]), "a design is made active to be closed: {cmds:?}");

        with(&root_str, |s| { s.state = "stopped".into(); s.pid = 0; s.open_tabs.clear(); s.tab_order.clear(); });
        srv.abort();
    }

    #[tokio::test]
    async fn untouched_step_import_is_not_unsaved_and_reloads_on_same_path_disk_update() {
        check_step_reload("mech/key_switch.step").await;
        check_step_reload("mech/key_switch.step.gz").await;
    }

    async fn check_step_reload(file: &str) {
        let dir = crate::plat::tmp::dir("sc-step-reload");
        let home = dir.join("home");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        let fstep = proj.join(file);
        std::fs::write(&fstep, b"STEP-VOL-70389").unwrap();
        let fstep_s = fstep.to_string_lossy().into_owned();

        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        // Simulate SolidCraft behavior for imported STEP files:
        // - `doc.open` returns no `document_id` and creates a tab with `path: null, dirty: true, name: "key_switch"`
        // - `file.revert_saved` ALWAYS fails on imported STEP ("the design has no file to go back to yet")
        // - `document.inspect` reports `dirty: true, path: null, undo: N, redo: 0, active_sketch: null, params: [], sketches: [], revision: R`
        #[derive(Default)]
        struct MockStep {
            open_seq: u64,
            tabs: Vec<(String, String, bool)>, // (doc_id, name, active)
            undo: u64,
            rev: u64,
            cmds: Vec<String>,
            closed_discard: Vec<String>,
        }
        let mock = Arc::new(Mutex::new(MockStep { rev: 3, ..Default::default() }));
        let mock_srv = mock.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mock_c = mock_srv.clone();
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let method = v["method"].as_str().unwrap_or("");
                    if method == "ui.camera" {
                        mock_c.lock().unwrap().cmds.push("ui.camera".into());
                        let res = json!({"ok": true, "id": v["id"], "result": {"camera": {"target": [0.0, 0.0, 0.0], "yaw": 0.5, "pitch": 0.4, "distance": 90.0, "up": "z"}}});
                        let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                        return;
                    }
                    let cmd = v["params"]["command"].as_str().unwrap_or("").to_string();
                    let params = v["params"]["params"].clone();
                    let res = {
                        let mut m = mock_c.lock().unwrap();
                        m.cmds.push(cmd.clone());
                        match cmd.as_str() {
                            "doc.open" => {
                                m.open_seq += 1;
                                let id = format!("step-doc-{}", m.open_seq);
                                for t in &mut m.tabs { t.2 = false; }
                                m.tabs.push((id, "key_switch".into(), true));
                                m.undo = 0;
                                m.rev = 3;
                                json!({"ok": true, "id": v["id"], "result": {"bodies": ["key_switch"], "features": 1, "path": params["path"]}})
                            }
                            "document.list" => {
                                let docs: Vec<Value> = m.tabs.iter().map(|(id, name, active)| json!({
                                    "document_id": id, "name": name, "path": null, "active": active, "dirty": true
                                })).collect();
                                json!({"ok": true, "id": v["id"], "result": {"documents": docs, "start_page": false}})
                            }
                            "document.inspect" => {
                                json!({"ok": true, "id": v["id"], "result": {
                                    "name": "key_switch", "path": null, "dirty": true, "undo": m.undo, "redo": 0, "marker": 1,
                                    "active_sketch": null, "params": [], "sketches": [], "revision": m.rev
                                }})
                            }
                            "document.activate" => {
                                let want = params["document_id"].as_str().unwrap_or("");
                                for t in &mut m.tabs { t.2 = t.0 == want; }
                                json!({"ok": true, "id": v["id"], "result": {"ok": true}})
                            }
                            "document.close" => {
                                let want = params["document_id"].as_str().unwrap_or("").to_string();
                                let discard = params["discard"].as_bool().unwrap_or(false);
                                if !discard || v["params"]["document"] != want {
                                    json!({"ok": false, "id": v["id"], "error": "the design has unsaved changes; pass discard: true"})
                                } else {
                                    m.tabs.retain(|t| t.0 != want);
                                    m.closed_discard.push(want);
                                    if let Some(then_id) = params["then_activate"].as_str() {
                                        for t in &mut m.tabs { t.2 = t.0 == then_id; }
                                    }
                                    json!({"ok": true, "id": v["id"], "result": {"ok": true}})
                                }
                            }
                            "file.revert_saved" => {
                                json!({"ok": false, "id": v["id"], "error": "the design has no file to go back to yet; save it first"})
                            }
                            _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                        }
                    };
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });

        let root_str = proj.to_string_lossy().into_owned();
        with(&root_str, |s| {
            s.state = "ready".into();
            s.pid = 4243;
            s.port = port;
            s.token = "tok".into();
        });

        // 1. Open untouched STEP -> tracked as import; unsaved_docs_checked MUST return empty (not unsaved!).
        open_in(&hub, &root_str, &fstep_s).await.unwrap();
        assert_eq!(unsaved_docs_checked(&root_str).await.unwrap(), Vec::<String>::new(), "untouched STEP import must not be classified as unsaved");
        assert!(!is_disk_changed(&root_str, &fstep_s));

        // 2. Overwrite the SAME STEP path with same byte length (testing hash stamp too!) -> refresh_if_changed reloads!
        std::fs::write(&fstep, b"STEP-VOL-70372").unwrap();
        assert!(is_disk_changed(&root_str, &fstep_s));
        mock.lock().unwrap().cmds.clear();
        assert!(refresh_if_changed(&hub, &root_str, &fstep_s).await.unwrap(), "changed STEP on disk must reload");
        {
            let m = mock.lock().unwrap();
            assert!(!m.cmds.contains(&"file.revert_saved".to_string()), "must never call file.revert_saved on imported STEP: {:?}", m.cmds);
            assert!(m.cmds.contains(&"doc.open".to_string()), "must re-import via doc.open: {:?}", m.cmds);
            assert!(m.cmds.contains(&"view.apply".to_string()), "must preserve camera: {:?}", m.cmds);
            assert_eq!(m.closed_discard, vec!["step-doc-1".to_string()], "must close superseded untouched STEP tab with discard:true");
            assert_eq!(m.tabs.len(), 1, "no duplicate STEP tabs left open: {:?}", m.tabs);
            assert_eq!(m.tabs[0].0, "step-doc-2");
        }

        // 3. Reopening same unchanged path hits fast-path (no doc.open!).
        mock.lock().unwrap().cmds.clear();
        open_in(&hub, &root_str, &fstep_s).await.unwrap();
        assert!(!mock.lock().unwrap().cmds.contains(&"doc.open".to_string()), "unchanged STEP should fast-path activate");
        assert!(!refresh_if_changed(&hub, &root_str, &fstep_s).await.unwrap());

        // 4. User makes a REAL edit on the imported STEP (`undo = 1`) -> MUST now trip unsaved guard!
        mock.lock().unwrap().undo = 1;
        assert_eq!(unsaved_docs_checked(&root_str).await.unwrap(), vec![fstep_s.clone()], "edited import MUST be reported as unsaved");
        std::fs::write(&fstep, b"STEP-VOL-70300").unwrap();
        mock.lock().unwrap().cmds.clear();
        let err = reload_file(&hub, &root_str, &fstep_s).await.unwrap_err();
        assert!(err.contains("unsaved local edits"), "{err}");
        assert!(!mock.lock().unwrap().cmds.contains(&"doc.open".to_string()), "must refuse reload when user edited import");

        // 5. Explicit user Reload (`reload_file_discard`) discards edits and reloads cleanly.
        reload_file_discard(&hub, &root_str, &fstep_s).await.unwrap();
        assert_eq!(mock.lock().unwrap().tabs.len(), 1);
        assert_eq!(mock.lock().unwrap().tabs[0].0, "step-doc-3");

        with(&root_str, |s| { s.state = "stopped".into(); s.pid = 0; s.open_tabs.clear(); s.tab_order.clear(); });
        srv.abort();
    }

    #[tokio::test]
    async fn mid_import_edit_is_not_discarded_and_mid_camera_sc_edit_aborts_revert() {
        let dir = crate::plat::tmp::dir("sc-toctou");
        let home = dir.join("home");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        let fstep = proj.join("mech/part.step");
        let fsc = proj.join("mech/case.sc");
        std::fs::write(&fstep, b"STEP-1").unwrap();
        std::fs::write(&fsc, b"SC-1").unwrap();
        let fstep_s = fstep.to_string_lossy().into_owned();
        let fsc_s = fsc.to_string_lossy().into_owned();

        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        #[derive(Default)]
        struct St {
            // (doc_id, path_opt, active, dirty, undo, rev)
            tabs: Vec<(String, Option<String>, bool, bool, u64, u64)>,
            seq: u64,
            edit_old_step_on_open: bool,
            dirty_sc_on_camera: bool,
            closed: Vec<String>,
            reverted: usize,
        }
        let st = Arc::new(Mutex::new(St::default()));
        let st_srv = st.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let st_c = st_srv.clone();
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    if v["method"].as_str() == Some("ui.camera") {
                        {
                            let mut m = st_c.lock().unwrap();
                            if m.dirty_sc_on_camera {
                                for t in &mut m.tabs {
                                    if t.1.is_some() { t.3 = true; }
                                }
                            }
                        }
                        let res = json!({"ok": true, "id": v["id"], "result": {"camera": {"target": [0.0, 0.0, 0.0], "yaw": 0.5, "pitch": 0.4, "distance": 100.0, "up": "z"}}});
                        let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                        return;
                    }
                    let cmd = v["params"]["command"].as_str().unwrap_or("");
                    let params = v["params"]["params"].clone();
                    let res = {
                        let mut m = st_c.lock().unwrap();
                        match cmd {
                            "doc.open" => {
                                m.seq += 1;
                                let p = params["path"].as_str().unwrap_or("").to_string();
                                let is_sc = p.ends_with(".sc");
                                let id = format!("doc-{}", m.seq);
                                if !is_sc && m.edit_old_step_on_open {
                                    // User edits the original STEP tab while the slow `doc.open` is running!
                                    for t in &mut m.tabs {
                                        if t.1.is_none() {
                                            t.4 = 1; // undo = 1
                                            t.5 = 4; // revision = 4
                                        }
                                    }
                                }
                                for t in &mut m.tabs { t.2 = false; }
                                m.tabs.push((id.clone(), is_sc.then_some(p), true, !is_sc, 0, 3));
                                json!({"ok": true, "id": v["id"], "result": {"document_id": id, "active": true}})
                            }
                            "document.list" => {
                                let docs: Vec<Value> = m.tabs.iter().map(|(id, path, active, dirty, _, _)| json!({
                                    "document_id": id, "name": "part", "path": path, "active": active, "dirty": dirty
                                })).collect();
                                json!({"ok": true, "id": v["id"], "result": {"documents": docs}})
                            }
                            "document.activate" => {
                                let want = params["document_id"].as_str().unwrap_or("");
                                for t in &mut m.tabs { t.2 = t.0 == want; }
                                json!({"ok": true, "id": v["id"], "result": {"ok": true}})
                            }
                            "document.inspect" => {
                                let cur = m.tabs.iter().find(|t| t.2).cloned();
                                match cur {
                                    Some((_, path, _, dirty, undo, rev)) => json!({"ok": true, "id": v["id"], "result": {
                                        "name": "part", "path": path, "dirty": dirty, "undo": undo, "redo": 0, "marker": 1,
                                        "active_sketch": null, "params": [], "sketches": [], "revision": rev
                                    }}),
                                    None => json!({"ok": false, "id": v["id"], "error": "no active doc"}),
                                }
                            }
                            "document.close" => {
                                let want = params["document_id"].as_str().unwrap_or("").to_string();
                                m.closed.push(want.clone());
                                m.tabs.retain(|t| t.0 != want);
                                json!({"ok": true, "id": v["id"], "result": {"ok": true}})
                            }
                            "file.revert_saved" => {
                                m.reverted += 1;
                                json!({"ok": true, "id": v["id"], "result": {"ok": true}})
                            }
                            _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                        }
                    };
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });

        let root_str = proj.to_string_lossy().into_owned();
        with(&root_str, |s| { s.state = "ready".into(); s.pid = 4245; s.port = port; s.token = "tok".into(); });
        set_tab_limit_for_test(&root_str, 4);

        // Part A: Mid-import edit on STEP tab MUST prevent closing the old tab with `discard: true`.
        open_in(&hub, &root_str, &fstep_s).await.unwrap();
        st.lock().unwrap().edit_old_step_on_open = true;
        std::fs::write(&fstep, b"STEP-2").unwrap();
        reload_file(&hub, &root_str, &fstep_s).await.unwrap();
        {
            let m = st.lock().unwrap();
            assert!(m.closed.is_empty(), "old STEP tab edited mid-import must NOT be discarded: {:?}", m.closed);
            assert!(m.tabs.iter().any(|t| t.0 == "doc-1"), "edited original tab must remain open");
            assert!(m.tabs.iter().any(|t| t.0 == "doc-2" && t.2), "reloaded tab is active");
        }
        // Even though `doc-2` (the active tab for `fstep_s`) is untouched, the preserved edited
        // `doc-1` tab MUST still cause `unsaved_docs_checked` to report `fstep_s` (fail closed)!
        assert_eq!(
            unsaved_docs_checked(&root_str).await.unwrap(),
            vec![fstep_s.clone()],
            "preserved edited import tab must remain protected by unsaved_docs_checked"
        );

        // Part B: Mid-camera edit on `.sc` tab MUST abort untargeted `file.revert_saved`.
        open_in(&hub, &root_str, &fsc_s).await.unwrap();
        st.lock().unwrap().dirty_sc_on_camera = true;
        std::fs::write(&fsc, b"SC-2").unwrap();
        let err = reload_file(&hub, &root_str, &fsc_s).await.unwrap_err();
        assert!(err.contains("unsaved local edits"), "{err}");
        assert_eq!(st.lock().unwrap().reverted, 0, "file.revert_saved must NOT run after mid-camera edit");

        with(&root_str, |s| { s.state = "stopped".into(); s.pid = 0; s.open_tabs.clear(); s.tab_order.clear(); });
        srv.abort();
    }

    #[tokio::test]
    async fn inactive_dirty_import_is_reported_by_unsaved_docs_checked() {
        let dir = crate::plat::tmp::dir("sc-inactive-import");
        let proj = dir.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        let fstep = proj.join("mech/key_switch.step");
        let fsc = proj.join("mech/other.sc");
        std::fs::write(&fstep, b"STEP-1").unwrap();
        std::fs::write(&fsc, b"SC-1").unwrap();
        let fstep_s = fstep.to_string_lossy().into_owned();
        let fsc_s = fsc.to_string_lossy().into_owned();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let fsc_srv = fsc_s.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let fsc_c = fsc_srv.clone();
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let res = json!({"ok": true, "id": v["id"], "result": {"documents": [
                        {"document_id": "step-1", "name": "key_switch", "path": null, "active": false, "dirty": true},
                        {"document_id": "sc-2", "name": "other", "path": fsc_c, "active": true, "dirty": false}
                    ]}});
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });

        let root_str = proj.to_string_lossy().into_owned();
        let stamp = file_stamp(&fstep_s).unwrap();
        with(&root_str, |s| {
            s.state = "ready".into();
            s.pid = 4246;
            s.port = port;
            s.token = "tok".into();
            s.file = fsc_s.clone();
            record_tab(s, &path_key(&fstep_s), TabState {
                file: fstep_s.clone(),
                stamp,
                doc_id: "step-1".into(),
                is_import: true,
                doc_rev: None,
                inspect_rev: Some(3),
            });
        });

        let unsaved = unsaved_docs_checked(&root_str).await.unwrap();
        assert_eq!(unsaved, vec![fstep_s.clone()], "inactive dirty import tab MUST be reported (fail closed)");
        assert!(dirty_in(vec![root_str.clone()]).await);

        with(&root_str, |s| { s.state = "stopped".into(); s.pid = 0; s.open_tabs.clear(); s.tab_order.clear(); });
        srv.abort();
    }

    #[tokio::test]
    async fn save_as_retires_old_step_doc_id_and_find_live_tab_never_reverts_sc() {
        let dir = crate::plat::tmp::dir("sc-save-as");
        let proj = dir.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        let fstep = proj.join("mech/part.step");
        let fsc = proj.join("mech/part.sc");
        std::fs::write(&fstep, b"STEP").unwrap();
        std::fs::write(&fsc, b"SC").unwrap();
        let fstep_s = fstep.to_string_lossy().into_owned();
        let fsc_s = fsc.to_string_lossy().into_owned();

        // 1. `record_tab` for Saved-As `.sc` with the same `doc_id` retires the stale `.step` mapping.
        let mut sess = Session::default();
        let st_step = file_stamp(&fstep_s).unwrap();
        let st_sc = file_stamp(&fsc_s).unwrap();
        record_tab(&mut sess, &path_key(&fstep_s), TabState {
            file: fstep_s.clone(), stamp: st_step, doc_id: "doc-1".into(), is_import: true, doc_rev: None, inspect_rev: Some(3),
        });
        record_tab(&mut sess, &path_key(&fsc_s), TabState {
            file: fsc_s.clone(), stamp: st_sc, doc_id: "doc-1".into(), is_import: false, doc_rev: None, inspect_rev: None,
        });
        assert!(!sess.open_tabs.contains_key(&path_key(&fstep_s)), "old .step tab mapping must be retired on Save As");
        assert_eq!(sess.open_tabs.get(&path_key(&fsc_s)).map(|t| t.doc_id.as_str()), Some("doc-1"));

        // 2. Even if a stale `tracked_doc_id` is passed, `find_live_tab` for `part.step` refuses to match a tab now backed by `part.sc`,
        //    and an unchanged-file `open_in` for `part.step` must NOT activate `doc-1` (must reopen `part.step` via `doc.open`).
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let fsc_srv = fsc_s.clone();
        let cmds = Arc::new(Mutex::new(Vec::<String>::new()));
        let cmds_srv = cmds.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let (fsc_c, cmds_c) = (fsc_srv.clone(), cmds_srv.clone());
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let cmd = v["params"]["command"].as_str().unwrap_or("").to_string();
                    cmds_c.lock().unwrap().push(cmd.clone());
                    let res = match cmd.as_str() {
                        "doc.open" => json!({"ok": true, "id": v["id"], "result": {"document_id": "doc-2", "active": true}}),
                        "document.list" => json!({"ok": true, "id": v["id"], "result": {"documents": [
                            {"document_id": "doc-1", "name": "part", "path": fsc_c, "active": true, "dirty": false}
                        ]}}),
                        _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                    };
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });
        let root_str = proj.to_string_lossy().into_owned();
        with(&root_str, |s| {
            s.state = "ready".into();
            s.pid = 4247;
            s.port = port;
            s.token = "tok".into();
            record_tab(s, &path_key(&fstep_s), TabState {
                file: fstep_s.clone(), stamp: st_step, doc_id: "doc-1".into(), is_import: true, doc_rev: None, inspect_rev: Some(3),
            });
        });
        let found = find_live_tab(&root_str, &fstep_s, Some("doc-1"), true).await.unwrap();
        assert!(found.is_none(), "must never match a tab now backed by part.sc when searching for part.step: {found:?}");
        cmds.lock().unwrap().clear();
        open_in(&hub, &root_str, &fstep_s).await.unwrap();
        let seen = cmds.lock().unwrap().clone();
        let open_idx = seen.iter().position(|c| c == "doc.open")
            .unwrap_or_else(|| panic!("GUI Save As must force reopening part.step instead of activating doc-1: {seen:?}"));
        assert!(
            !seen[..open_idx].contains(&"document.activate".to_string()),
            "must NOT fast-path activate doc-1 now backed by part.sc before doc.open: {seen:?}"
        );
        with(&root_str, |s| { s.state = "stopped".into(); s.pid = 0; s.open_tabs.clear(); s.tab_order.clear(); });
        srv.abort();
    }

    #[tokio::test]
    async fn disk_watcher_does_not_treat_dirty_revision_advance_as_save_and_retries_transient_error() {
        let dir = crate::plat::tmp::dir("sc-watch-dirty");
        let home = dir.join("home");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        let fsc = proj.join("mech/part.sc");
        std::fs::write(&fsc, b"sc-v1").unwrap();
        let fsc_s = fsc.to_string_lossy().into_owned();

        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        // (doc_rev, rev_doc_id, dirty, fail_list_transient)
        let mode = Arc::new(Mutex::new((10u64, "sc-1", false, false)));
        let mode_srv = mode.clone();
        let reverts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rev_srv = reverts.clone();
        let fsc_srv = fsc_s.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let (mode_c, rev_c, fsc_c) = (mode_srv.clone(), rev_srv.clone(), fsc_srv.clone());
                tokio::spawn(async move {
                    let mut r = BufReader::new(&mut s);
                    let mut line = String::new();
                    if r.read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let cmd = v["params"]["command"].as_str().unwrap_or("");
                    let (doc_rev, rev_doc_id, dirty, fail_list) = *mode_c.lock().unwrap();
                    let res = match cmd {
                        "doc.open" => json!({"ok": true, "id": v["id"], "result": {"document_id": "sc-1", "active": true}}),
                        "document.list" => if fail_list {
                            json!({"ok": false, "id": v["id"], "error": "control channel busy"})
                        } else {
                            json!({"ok": true, "id": v["id"], "result": {"documents": [
                                {"document_id": "sc-1", "path": fsc_c, "active": true, "dirty": dirty}
                            ]}})
                        },
                        "document.revision" => json!({"ok": true, "id": v["id"], "result": {"document_id": rev_doc_id, "revision": doc_rev}}),
                        "file.revert_saved" => {
                            rev_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            json!({"ok": true, "id": v["id"], "result": {"document_id": "sc-1", "active": true}})
                        }
                        _ => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                    };
                    let _ = s.write_all(format!("{res}\n").as_bytes()).await;
                });
            }
        });

        let root_str = proj.to_string_lossy().into_owned();
        with(&root_str, |s| { s.state = "ready".into(); s.pid = 4248; s.port = port; s.token = "tok".into(); });

        open_in(&hub, &root_str, &fsc_s).await.unwrap();
        // Record baseline doc_rev = 10.
        check_disk_reload(&hub, &root_str).await;

        // 1. User makes an unsaved in-app edit (rev 10 -> 11, dirty = true) AND disk changes externally:
        //    watcher MUST NOT adopt disk stamp as an in-app save; it refuses reload (unsaved edits) and keeps old stamp.
        *mode.lock().unwrap() = (11, "sc-1", true, false);
        std::fs::write(&fsc, b"sc-v2-external").unwrap();
        check_disk_reload(&hub, &root_str).await;
        assert_eq!(reverts.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(is_disk_changed(&root_str, &fsc_s), "dirty revision advance must NOT adopt external disk stamp");

        // 2. Clean tab (doc_rev back at 10) + transient RPC error during reload -> must NOT latch `skipped_reload_stamp`; next tick succeeds!
        *mode.lock().unwrap() = (10, "sc-1", false, true);
        std::fs::write(&fsc, b"sc-v3-external").unwrap();
        check_disk_reload(&hub, &root_str).await;
        assert_eq!(reverts.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(snapshot(&root_str).skipped_reload_stamp.is_none(), "transient RPC error must not suppress retries");

        // Next tick with control channel healthy reloads cleanly.
        *mode.lock().unwrap() = (10, "sc-1", false, false);
        check_disk_reload(&hub, &root_str).await;
        assert_eq!(reverts.load(std::sync::atomic::Ordering::SeqCst), 1, "healthy next tick must retry and reload");

        // 3. Revision advance belonging to a DIFFERENT tab (`sc-other`) MUST NOT be mistaken for an in-app save of `sc-1`!
        check_disk_reload(&hub, &root_str).await; // re-baseline doc_rev = 10 after reload
        *mode.lock().unwrap() = (99, "sc-other", false, false);
        std::fs::write(&fsc, b"sc-v4-external").unwrap();
        check_disk_reload(&hub, &root_str).await;
        assert_eq!(reverts.load(std::sync::atomic::Ordering::SeqCst), 2, "another tab's revision advance must NOT suppress reload of sc-1");

        with(&root_str, |s| { s.state = "stopped".into(); s.pid = 0; s.open_tabs.clear(); s.tab_order.clear(); });
        srv.abort();
    }

    #[tokio::test]
    async fn resolve_target_root_keeps_local_tilde_paths_local() {
        let home = crate::plat::tmp::dir("sc-tilde-home");
        let proj = crate::plat::tmp::dir("sc-my~board");
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let root_str = proj.to_string_lossy().into_owned();
        hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"p1","root":root_str,"at":1})).await.unwrap();

        // 1. Known local project in a my~board folder resolves to its own root with no remote.
        let (resolved, remote) = resolve_target_root(&hub, &json!({"project": root_str})).await.unwrap();
        assert_eq!(resolved, norm_root(&root_str));
        assert_eq!(remote, None);

        // 2. A real far project id (L~p) still takes the remote branch.
        hub.commit(&json!({"$":"ProjectCreated","id":"L~p9","title":"far","root":"/far/root","at":2})).await.unwrap();
        let (_, remote) = resolve_target_root(&hub, &json!({"project": "L~p9"})).await.unwrap();
        assert_eq!(remote, Some(("L".into(), "p9".into())));

        // 3. An unknown local path (with or without ~) is still refused.
        let err = resolve_target_root(&hub, &json!({"project": "/no/such/my~board"})).await.unwrap_err();
        assert!(err.contains("is not in a project this hub knows"), "{err}");
    }
}
