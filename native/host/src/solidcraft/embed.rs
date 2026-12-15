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
use super::runtime;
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
    /// 0 while it is in a pane or popped out. A parked program is closed after [`parked_limit`].
    pub parked_at: u64,
    /// Linked-machine project id (`<link>~<project_id>`) when `root` is a local sync mirror.
    pub remote: Option<String>,
    /// Sync state for remote mirrored sessions (`{state: syncing|synced|conflict|offline, ...}`).
    pub sync: Value,
    /// Live co-edit state for local or remote panes (`{state: editing|waiting_save|conflict, tool, file, reason}`).
    pub coedit: Value,
    /// A file requested while `state == "starting"` to open as soon as the control channel is ready.
    pub pending_file: String,
    /// Open document tabs tracked for instant A→B→A activation when on-disk `(len, mtime_ns, ctime_ns)` is unchanged.
    /// Map: `path_key(file) -> (FileStamp, document_id)`. Always bypassed on `reload_file` or stamp change.
    pub open_tabs: HashMap<String, ((u64, i64, i64, i64, i64), String)>,
    /// `open_tabs`' keys, the least recently shown first: the tabs closed first when more than [`open_limit`] designs are open.
    pub tab_order: Vec<String>,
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

/// Per-project coordination gate between an agent's pre-edit dirty check and the user's banner action.
pub struct CoeditGate {
    notify: tokio::sync::Notify,
    decision: Mutex<Option<CoeditDecision>>,
}

impl Default for CoeditGate {
    fn default() -> Self {
        Self::new()
    }
}

impl CoeditGate {
    pub fn new() -> Self {
        Self {
            notify: tokio::sync::Notify::new(),
            decision: Mutex::new(None),
        }
    }
    pub fn clear(&self) {
        *self.decision.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    pub fn resolve(&self, decision: CoeditDecision) {
        *self.decision.lock().unwrap_or_else(|e| e.into_inner()) = Some(decision);
        self.notify.notify_waiters();
    }
    pub async fn wait(&self, timeout: Duration) -> Option<CoeditDecision> {
        if let Some(d) = self.decision.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return Some(d);
        }
        if timeout.is_zero() {
            return None;
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.notify.notified();
            if let Some(d) = self.decision.lock().unwrap_or_else(|e| e.into_inner()).take() {
                return Some(d);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.decision.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
        }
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

fn file_stamp(path: &str) -> Option<(u64, i64, i64, i64, i64)> {
    use crate::plat::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()))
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
/// The roots whose programs have been parked longer than `limit` seconds: closed, so programs do not pile up across projects.
pub fn parked_victims(sessions: &HashMap<String, Session>, now: u64, limit: u64) -> Vec<String> {
    // parked past the limit; and of the programs parked at once only the one parked last is kept for a quick return (each holds 5 to
    // 6 GB: a person going through three projects does not keep three windows)
    let mut parked: Vec<&Session> = sessions.values().filter(|s| s.is_live() && !s.closing && s.parked_at != 0).collect();
    parked.sort_by(|a, b| b.parked_at.cmp(&a.parked_at).then(a.root.cmp(&b.root)));
    let mut v: Vec<String> = parked.iter().enumerate().filter(|(i, s)| *i >= MAX_PARKED || now.saturating_sub(s.parked_at) >= limit).map(|(_, s)| s.root.clone()).collect();
    v.sort(); v
}
/// How many programs may wait out of any pane at once (the most recently parked).
pub const MAX_PARKED: usize = 1;
fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

// Sessions ------------------------------------------------------------------------------------------------------------------

pub(super) fn any_session_live() -> bool {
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
pub struct Control { pub port: u16, pub token: String, pub file: String }
pub fn control(root: &str) -> Option<Control> {
    let m = sessions().lock().unwrap();
    m.get(&path_key(root)).filter(|s| s.pid != 0 && matches!(s.state.as_str(), "ready" | "unresponsive")).map(|s| Control { port: s.port, token: s.token.clone(), file: s.file.clone() })
}
/// The control channel of the window that has `path` open or whose root holds it (an MCP tool given only a file).
pub fn control_for_path(path: &str) -> Option<Control> {
    let m = sessions().lock().unwrap();
    m.values().filter(|s| s.pid != 0 && matches!(s.state.as_str(), "ready" | "unresponsive"))
        .filter(|s| same_path(&s.file, path) || path_under(path, &s.root)).max_by_key(|s| (same_path(&s.file, path), s.root.len()))
        .map(|s| Control { port: s.port, token: s.token.clone(), file: s.file.clone() })
}
/// The folders the program keeps its control files and settings in, under the hub's home.
pub fn control_dir(home: &Path) -> PathBuf { home.join("solidcraft").join("control") }
pub fn settings_dir(home: &Path) -> PathBuf { home.join("solidcraft").join("settings") }
/// Its recovery files, crash reports and logs (`XDG_DATA_HOME`): the hub's, never the person's own SolidCraft's.
pub fn data_dir(home: &Path) -> PathBuf { home.join("solidcraft").join("data") }
/// SolidCraft's recovery directory under Backplane's isolated `XDG_DATA_HOME`.
pub fn recovery_dir(home: &Path) -> PathBuf { data_dir(home).join("solidcraft").join("recovery") }
/// Extract the PID from a SolidCraft recovery filename (`<saved_at>-<pid>-<idx>.<ext>`).
pub fn parse_recovery_pid(name: &str) -> Option<u32> {
    let stem = name.split('.').next()?;
    let mut parts = stem.split('-');
    let _ts = parts.next()?.parse::<u64>().ok()?;
    let pid = parts.next()?.parse::<u32>().ok()?;
    let _idx = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() || pid == 0 { return None }
    Some(pid)
}
/// Remove stale recovery files in `dir` whose owning PID is no longer alive.
/// Never touches live processes' recovery files or real project `.sc`/`.step` files.
pub fn prune_stale_recovery_with(dir: &Path, is_alive: impl Fn(u32) -> bool) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() { continue }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(pid) = parse_recovery_pid(&name) {
            if !is_alive(pid) && std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    removed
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
pub fn prune_dead_locks(root: &str) -> usize { prune_dead_locks_with(Path::new(root), crate::plat::proc::alive) }
pub fn prune_stale_recovery(home: &Path) -> usize {
    prune_stale_recovery_with(&recovery_dir(home), crate::plat::proc::alive)
}
/// Remove recovery entries belonging to a specific exited embedded SolidCraft `pid`.
pub fn prune_pid_recovery(home: &Path, pid: u32) -> usize {
    if pid == 0 { return 0 }
    prune_stale_recovery_with(&recovery_dir(home), |p| p != pid)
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
    let prefs = json!({"preferences": {"ask_import_options": false, "show_discord_button": false, "show_donate_button": false, "check_updates": false, "usage_statistics": false, "show_home_on_startup": false, "keep_unsaved_also_asks": false, "keep_unsaved_in_browser": false}});
    let stats = json!({"install_id": "", "notice_ok": true, "days": {}, "forget": []});
    let q = |v: &Value| Value::String(v.to_string()).to_string();
    format!("{{\n    \"solidcraft.prefs\": {},\n    \"usage_statistics\": {},\n}}\n", q(&prefs), q(&stats))
}
/// The hub's SolidCraft folders made (private to the user), and the settings seeded where there are none yet: what the person
/// changes in the pane afterwards is theirs and is never written over.
pub fn seed_settings(home: &Path) -> Result<(), String> {
    for d in [control_dir(home), settings_dir(home), data_dir(home)] {
        std::fs::create_dir_all(&d).map_err(|e| format!("Could not make {}: {e}", d.display()))?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)); }
    }
    let f = settings_dir(home).join("app.ron");
    if !f.exists() { std::fs::write(&f, seed_text()).map_err(|e| format!("Could not write {}: {e}", f.display()))?; }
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
    let c = control(root).ok_or("SolidCraft is not open for this project")?;
    let (m, p) = execute(cmd, params);
    call(c.port, &c.token, m, p, limit).await
}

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
    let gui = rt.gui.clone().ok_or_else(|| if rt.cli.is_some() { "This computer has SolidCraft's command-line program but not its window program".to_string() } else { "SolidCraft is not installed".to_string() })?;
    let (port, token) = (free_port()?, new_token()?);
    let home = hub.cfg.home.clone();
    {
        let h = home.clone();
        tokio::task::spawn_blocking(move || {
            seed_settings(&h)?;
            let n = prune_stale_recovery(&h);
            if n > 0 { eprintln!("solidcraft embed: pruned {n} stale recovery file(s) before launch"); }
            Ok::<_, String>(())
        }).await.map_err(|e| e.to_string())??;
    }
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &gui);
    c.args(argv(port, file)).current_dir(root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped())
        .env("SOLIDCRAFT_CONTROL_TOKEN", &token).envs(data_env(&home))
        // the pane takes an X11 window in (Linux): the program is kept off Wayland, as KiCad is
        .env_remove("WAYLAND_DISPLAY").env("WINIT_UNIX_BACKEND", "x11").env_remove("SOLIDCRAFT_CONTROL_PORT");
    if !display.is_empty() { c.env("DISPLAY", display); }
    crate::plat::proc::own_group_tokio(&mut c);
    let mut child = c.spawn().map_err(|e| format!("Could not start {}: {e}", gui.display()))?;
    let pid = child.id().unwrap_or(0);
    let gen = with(root, |s| {
        let gen = s.gen + 1;
        let (remote, sync) = (s.remote.clone(), s.sync.clone());
        *s = Session { root: s.root.clone(), file: file.to_string(), state: "starting".into(), pid, gen, port, token: token.clone(), container, toplevel, display: display.to_string(), version: rt.version.clone(), remote, sync, ..Default::default() };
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
                    let pending = with(&root, |s| {
                        if s.gen == gen && s.state == "starting" {
                            s.state = "ready".into();
                            let p = std::mem::take(&mut s.pending_file);
                            (true, p)
                        } else {
                            (false, String::new())
                        }
                    });
                    if pending.0 {
                        ready_notifier(&root).notify_waiters();
                        publish(&hub, &root).await;
                        if !pending.1.is_empty() && !same_path(&pending.1, &snapshot(&root).file) {
                            let fresh = super::is_design(&pending.1) && !Path::new(&pending.1).exists();
                            let _ = if fresh { new_in(&hub, &root, &pending.1).await } else { open_in(&hub, &root, &pending.1).await };
                        }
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
        if clean_exit && pid != 0 {
            let h = home.clone();
            let _ = tokio::task::spawn_blocking(move || prune_pid_recovery(&h, pid)).await;
        }
        // the design locks it left (stopped by the hub, or crashed): gone, so the next window does not report them stale
        { let r = root.clone(); let n = tokio::task::spawn_blocking(move || prune_dead_locks(&r)).await.unwrap_or(0); if n > 0 { eprintln!("solidcraft embed: {root}: removed {n} design lock(s) left by pid {pid}"); } }
        if ours { publish(&hub, &root).await; }
    }); }
    Ok(())
}
/// Ensure the newly opened document tab is active and any Start page is dismissed.
/// Returns the active `document_id` when known (so A→B→A switches can activate the open tab directly).
async fn ensure_active_doc(root: &str, open_reply: &Value, file: &str) -> Option<String> {
    if let Some(doc_id) = open_reply.get("document_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if open_reply.get("active").and_then(Value::as_bool) != Some(true) {
            let _ = command(root, "document.activate", json!({"document_id": doc_id}), Duration::from_secs(10)).await;
        }
        return Some(doc_id.to_string());
    }
    let Ok(list) = command(root, "document.list", json!({}), Duration::from_secs(5)).await else { return None };
    let start_page = list.get("start_page").and_then(Value::as_bool).unwrap_or(false);
    let Some(docs) = list.get("documents").and_then(Value::as_array) else { return None };
    let stem = Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let target = docs.iter().rev().find(|d| {
        d.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty() && same_path(p, file))
    }).or_else(|| {
        (!stem.is_empty()).then(|| docs.iter().rev().find(|d| {
            d.get("name").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(stem))
        })).flatten()
    });
    if let Some(doc) = target {
        let active = doc.get("active").and_then(Value::as_bool).unwrap_or(false);
        let id = doc.get("document_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        if !active || start_page {
            if let Some(ref doc_id) = id {
                let _ = command(root, "document.activate", json!({"document_id": doc_id}), Duration::from_secs(10)).await;
            }
        }
        return id;
    }
    None
}
/// Live tab info for `file` queried directly from SolidCraft's `document.list`.
struct LiveTab {
    doc_id: String,
    active: bool,
    dirty: bool,
}

async fn find_live_tab(root: &str, file: &str) -> Result<Option<LiveTab>, String> {
    let list = command(root, "document.list", json!({}), Duration::from_secs(5))
        .await
        .map_err(|why| format!("could not verify open tabs in SolidCraft before reload: {why}"))?;
    let docs = list
        .get("documents")
        .and_then(Value::as_array)
        .ok_or_else(|| "SolidCraft document.list reply did not contain a documents array".to_string())?;
    let Some(doc) = docs.iter().rev().find(|d| {
        d.get("path").and_then(Value::as_str).is_some_and(|p| !p.is_empty() && same_path(p, file))
    }) else {
        return Ok(None);
    };
    let doc_id = doc.get("document_id").and_then(Value::as_str).unwrap_or("").to_string();
    let active = doc.get("active").and_then(Value::as_bool).unwrap_or(false);
    let dirty = doc.get("dirty").and_then(Value::as_bool).unwrap_or(false)
        || doc.get("modified").and_then(Value::as_bool).unwrap_or(false);
    Ok(Some(LiveTab { doc_id, active, dirty }))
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
/// - When `force_reload` is false and `file` is already open in a tab with an identical on-disk `(len, mtime, ctime)`,
///   activates that tab directly (`document.activate`) without re-parsing/re-tessellating from disk.
/// - When `force_reload` is true or the file's on-disk stamp changed while already open in a tab, verifies the
///   actual live tab via `document.list` (failing closed on lookup/malformed errors), refuses to overwrite unsaved
///   edits (`dirty == true` unless `discard_dirty` is explicitly true for a user-initiated Reload), requires a non-empty
///   `document_id` to activate an inactive tab, preserves the viewport camera across `file.revert_saved`, and propagates
///   any revert error rather than silently falling through to stale `doc.open`.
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
        if let (Some(cur_stamp), Some((old_stamp, doc_id))) = (stamp, &tracked.1) {
            if *old_stamp == cur_stamp && !doc_id.is_empty() {
                if command(root, "document.activate", json!({"document_id": doc_id}), Duration::from_secs(5)).await.is_ok() {
                    with(root, |s| { s.file = file.to_string(); touch_tab(s, &key); });
                    publish(hub, root).await;
                    return Ok(());
                }
                with(root, |s| forget_tab(s, &key));
            }
        }
    }
    let already_open = force_reload || tracked.0 || tracked.1.is_some();
    if already_open {
        match find_live_tab(root, file).await? {
            Some(tab) => {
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
                let rev_res = command(root, "file.revert_saved", json!({}), Duration::from_secs(120))
                    .await
                    .map_err(|why| format!("SolidCraft could not reload {file}: {why}"))?;
                let doc_id = ensure_active_doc(root, &rev_res, file).await;
                if let Some(cam) = saved_cam {
                    restore_camera(root, cam).await;
                }
                let new_stamp = file_stamp(file).or(stamp);
                with(root, |s| {
                    s.file = file.to_string();
                    if let (Some(st), Some(id)) = (new_stamp, doc_id) {
                        s.open_tabs.insert(key.clone(), (st, id)); touch_tab(s, &key);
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
    let doc_id = ensure_active_doc(root, &res, file).await;
    // the new design is on show: the window's other designs past the limit are closed (the least recently shown first), so a person
    // stepping through a project's assemblies does not keep every one of them loaded in the window's memory
    evict_tabs(root, root_limit(root).saturating_sub(1), file, doc_id.as_deref()).await;
    let new_stamp = file_stamp(file).or(stamp);
    with(root, |s| {
        s.file = file.to_string();
        if let (Some(st), Some(id)) = (new_stamp, doc_id) {
            s.open_tabs.insert(key.clone(), (st, id)); touch_tab(s, &key);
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
/// The tabs to close so that at most `keep` stay open, least recently shown first, never the one being opened (`opening`, a path key).
pub fn tab_victims(order: &[String], opening: &str, keep: usize) -> Vec<String> {
    let others: Vec<&String> = order.iter().filter(|k| k.as_str() != opening).collect();
    let n = others.len().saturating_sub(keep);
    others.into_iter().take(n).cloned().collect()
}
/// With `shown` just opened (and `shown_doc` its document): closes the window's other designs until at most `keep` stay open, the ones
/// the window started with or Backplane did not open first (a blank design SolidCraft made when a tab closed among them), then the
/// least recently shown. SolidCraft closes only the active design, and only a saved one (`document.close` refuses unsaved changes): each
/// is made active and closed, one with unsaved edits stays open and is never discarded; the shown design is made active again after.
async fn evict_tabs(root: &str, keep: usize, shown: &str, shown_doc: Option<&str>) {
    let Ok(list) = command(root, "document.list", json!({}), Duration::from_secs(5)).await else { return };
    let order = with(root, |s| s.tab_order.clone());
    let docs: Vec<(String, String, bool)> = list["documents"].as_array().into_iter().flatten().filter_map(|d| {
        let id = d["document_id"].as_str().filter(|i| !i.is_empty())?.to_string();
        Some((id, path_key(d["path"].as_str().unwrap_or("")), d["dirty"].as_bool().unwrap_or(false)))
    }).filter(|(id, p, _)| p != &path_key(shown) && Some(id.as_str()) != shown_doc).collect();
    let rank: Vec<String> = docs.iter().map(|(_, p, _)| p.clone()).collect::<Vec<_>>();
    let mut ranked: Vec<String> = rank.iter().filter(|p| !order.contains(p)).cloned().collect();
    ranked.extend(order.iter().filter(|p| rank.contains(p)).cloned());
    let mut closed = 0;
    for key in tab_victims(&ranked, &path_key(shown), keep) {
        let Some((id, _, dirty)) = docs.iter().find(|(_, p, _)| *p == key) else { continue };
        if *dirty { continue }
        let ok = command(root, "document.activate", json!({"document_id": id}), Duration::from_secs(5)).await.is_ok()
            && command(root, "document.close", json!({"document_id": id}), Duration::from_secs(10)).await.is_ok();
        if ok { closed += 1; with(root, |s| forget_tab(s, &key)); eprintln!("solidcraft: {root}: closed {} (window keeps {})", if key.is_empty() { "a blank design" } else { key.as_str() }, keep + 1); }
    }
    if closed > 0 { if let Some(id) = shown_doc { let _ = command(root, "document.activate", json!({"document_id": id}), Duration::from_secs(5)).await; } }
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
    with(root, |s| s.file = file.to_string());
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

/// Fail-closed query of the live embedded SolidCraft window for documents with unsaved in-memory edits.
/// - Returns `Ok(vec![])` only when no SolidCraft window is live or `document.list` confirms zero dirty documents.
/// - Returns `Err(reason)` if a live window is busy/unresponsive or returns a malformed `document.list` reply
///   (callers MUST fail closed and refuse to overwrite files on disk).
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
    parse_unsaved_docs(&val, &s.file)
}

/// Convenience wrapper for callers that only need a list (prefer `unsaved_docs_checked` for write guards).
pub async fn unsaved_docs(root: &str) -> Vec<String> {
    unsaved_docs_checked(root).await.unwrap_or_default()
}
/// Update the sync status on a remote session and publish it to clients.
pub async fn set_sync_state(hub: &Arc<Hub>, root: &str, sync: Value) {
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
/// Reload `file` in the live SolidCraft window of `root` after an external/remote update (refuses if dirty).
pub async fn reload_file(hub: &Arc<Hub>, root: &str, file: &str) -> Result<(), String> {
    let s = snapshot(root);
    if !s.is_live() || s.state != "ready" {
        return Ok(());
    }
    open_in_mode(hub, root, file, true, false).await
}
/// Reload `file` in the live SolidCraft window of `root`, discarding unsaved edits (explicit user "Reload" only).
pub async fn reload_file_discard(hub: &Arc<Hub>, root: &str, file: &str) -> Result<(), String> {
    let s = snapshot(root);
    if !s.is_live() || s.state != "ready" {
        return Ok(());
    }
    open_in_mode(hub, root, file, true, true).await
}

/// Close the program of `root`: a design is saved first (its edits are the person's and the agent's work), then it is asked to end,
/// and stopped for good if it has not within five seconds.
pub async fn close(hub: &Arc<Hub>, root: &str, save: bool) {
    let s = snapshot(root);
    if !s.is_live() { return }
    if save && s.state == "ready" && super::is_design(&s.file) {
        let _ = command(root, "file.save", json!({}), Duration::from_secs(20)).await;
    }
    if let Some(ref rem) = s.remote {
        if let Some((link, proj_id)) = rem.split_once('~') {
            let _ = super::remote::sync_push(hub, link, proj_id, "").await;
        }
    }
    with(root, |x| if x.gen == s.gen { x.closing = true });
    crate::plat::proc::kill_group(s.pid, 15);
    let (hub, root) = (hub.clone(), root.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if with(&root, |x| x.gen == s.gen && x.pid == s.pid && x.is_live()) { crate::plat::proc::kill_group(s.pid, 9); }
        let _ = &hub;
    });
}
/// Every program ended, at hub shutdown (no save: the hub is going; SolidCraft keeps its own recovery files).
pub fn shutdown_all() {
    let pids: Vec<u32> = sessions().lock().unwrap().values_mut().filter(|s| s.is_live()).map(|s| { s.closing = true; s.pid }).collect();
    for p in pids { crate::plat::proc::kill_group(p, 15); }
}

// Hub wiring & RPC handler --------------------------------------------------------------------------------------------------

const METHODS: &[&str] = &["editor.solidcraft.attach", "editor.solidcraft.open", "editor.solidcraft.detach", "editor.solidcraft.bring_back", "editor.solidcraft.close", "editor.solidcraft.coedit_resolve", "editor.solidcraft.install", "editor.solidcraft.runtime"];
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
        .or_else(|| p["project"].as_str().filter(|s| s.contains('~')));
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
                || crate::net::peerws::connected(&hub.cfg.home, link)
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
                            if x.state == "starting" && !file.is_empty() && !same_path(&file, &x.file) {
                                x.pending_file = file.clone();
                            }
                        });
                        let fresh = super::is_design(&file) && !Path::new(&file).exists();
                        if !file.is_empty() && !same_path(&file, &s.file) && s.state != "starting" { if let Err(why) = if fresh { new_in(hub, &root, &file).await } else { open_in(hub, &root, &file).await } { let mut v = publish(hub, &root).await; v["open_error"] = json!(why); return ok_reply(id, v) } }
                        return ok_reply(id, publish(hub, &root).await)
                    }
                    if method == "editor.solidcraft.bring_back" { return err_reply(id, "SolidCraft is not open for this project") }
                    if remote.is_none() && !file.is_empty() && !Path::new(&file).is_file() && !super::is_design(&file) {
                        return err_reply(id, &format!("{file} does not exist"))
                    }
                    if runtime::publish(hub).await.gui.is_none() {
                        with(&root, |x| {
                            x.state = "stopped".into();
                            x.reason = "SolidCraft is not installed".into();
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
                        match super::remote::sync_pull(hub, link, proj_id, super::remote::PullMode::Merge).await {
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
                            if let Some(d) = Path::new(&path).parent() { let _ = std::fs::create_dir_all(d); }
                            match command(&root, "file.save_as", json!({"path": path}), Duration::from_secs(30)).await {
                                Ok(_) => { with(&root, |x| x.file = path.clone()); }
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
                    // a switch while the window is still starting: kept, and opened the moment its control channel answers (the start's
                    // own file is never opened over it later); not an error and never a second program
                    let queued = with(&root, |x| { let q = x.state == "starting" && x.is_live(); if q { x.pending_file = if same_path(&file, &x.file) { String::new() } else { file.clone() }; } q });
                    if queued { let mut v = publish(hub, &root).await; v["queued"] = json!(true); return ok_reply(id, v) }
                    match if fresh { new_in(hub, &root, &file).await } else { open_in(hub, &root, &file).await } { Ok(()) => ok_reply(id, publish(hub, &root).await), Err(why) => err_reply(id, &why) }
                }
                "editor.solidcraft.detach" => {
                    let keep = p["keep"].as_bool().unwrap_or(false);
                    with(&root, |x| { x.container = 0; x.toplevel = 0; x.parked_at = if keep && x.is_live() { now_s().max(1) } else { 0 }; });
                    ok_reply(id, publish(hub, &root).await)
                }
                "editor.solidcraft.close" => {
                    close(hub, &root, p["save"].as_bool().unwrap_or(true)).await;
                    ok_reply(id, publish(hub, &root).await)
                }
                "editor.solidcraft.coedit_resolve" => {
                    let action = p["action"].as_str().unwrap_or("");
                    match action {
                        "save" => {
                            let s = snapshot(&root);
                            if !s.is_live() || s.state != "ready" {
                                return err_reply(id, "SolidCraft is not open for this project");
                            }
                            if let Err(why) = command(&root, "file.save", json!({}), Duration::from_secs(20)).await {
                                return err_reply(id, &format!("Could not save SolidCraft design: {why}"));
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
                            let target_file = if !file.is_empty() { file } else { s.file.clone() };
                            let rev = if !target_file.is_empty() {
                                reload_file_discard(hub, &root, &target_file).await
                            } else {
                                let cam = capture_camera(&root).await;
                                let r = command(&root, "file.revert_saved", json!({}), Duration::from_secs(60)).await.map(|_| ());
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

pub fn start(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(EmbedRpc));
    if !crate::copy::on() {
        let home = hub.cfg.home.clone();
        tokio::task::spawn_blocking(move || {
            let n = prune_stale_recovery(&home);
            if n > 0 { eprintln!("solidcraft embed: pruned {n} stale recovery file(s) on hub startup"); }
        });
    }
    let hub = hub.clone();
    // health: a ready window that stops answering is said so, and said ready again when it answers; an install's progress reaches
    // every stopped pane's picture
    tokio::spawn(async move {
        let mut was_installing = false;
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let live: Vec<Session> = sessions().lock().unwrap().values().filter(|s| s.pid != 0 && matches!(s.state.as_str(), "ready" | "unresponsive")).cloned().collect();
            for s in live {
                let answered = call(s.port, &s.token, "control.capabilities", json!({}), Duration::from_secs(4)).await.is_ok();
                if with(&s.root, |x| x.gen == s.gen && x.is_live() && health_step(x, answered)) { publish(&hub, &s.root).await; }
            }
            let limit = parked_limit(std::env::var("BACKPLANE_SOLIDCRAFT_IDLE_S").ok().as_deref());
            let old = parked_victims(&sessions().lock().unwrap(), now_s(), limit);
            for r in old { eprintln!("solidcraft embed: closing the program parked for {r} ({limit} s out of any pane)"); close(&hub, &r, true).await; }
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
    fn keys_files_and_arguments() {
        assert_eq!(info_key("/home/user/lamp/"), info_key("/home/user/lamp"));
        assert!(info_key("/home/user/lamp").starts_with("editor.solidcraft.") && info_key("/home/user/lamp") != info_key("/home/user/lamp2"));
        assert_eq!(crate::plat::tmp::sl(&resolve_file("/p", "mech/case.step").unwrap()), "/p/mech/case.step");
        assert_eq!(resolve_file("/p", "/elsewhere/a.sc").unwrap(), "/elsewhere/a.sc");
        assert_eq!(resolve_file("/p", "").unwrap(), "");
        assert!(resolve_file("/p", "../x.step").unwrap_err().contains("leaves"));
        assert!(resolve_file("/p", "board.kicad_pcb").unwrap_err().contains("not a file SolidCraft opens"));
        assert_eq!(argv(7878, "/p/a.step"), ["--control", "7878", "--new-instance", "/p/a.step"]);
        assert_eq!(argv(7878, ""), ["--control", "7878", "--new-instance"]);
        assert!(root_of(&json!({})).is_err() && root_of(&json!({"project": "rel/x"})).is_err());
        assert_eq!(root_of(&json!({"project": "/nonexistent-root/mech/a.step"})).unwrap(), "/nonexistent-root/mech");
        assert_eq!(root_of(&json!({"project": "/a", "root": "/nonexistent-root/"})).unwrap(), "/nonexistent-root");
    }
    #[test]
    fn windows_case_insensitive_paths() {
        let reg = r"C:\Users\Dev\Backplane\Project";
        let low_bs = r"c:\users\dev\backplane\project";
        let low_fs = "c:/users/dev/backplane/project";
        assert_eq!(info_key(reg), info_key(low_bs));
        assert_eq!(info_key(reg), info_key(low_fs));
        assert_eq!(info_key(reg), info_key("c:/users/dev/backplane/project/"));
        assert_ne!(info_key(reg), info_key(r"C:\Users\Dev\Backplane\Project2"));
        assert!(path_under(r"c:\users\dev\backplane\project\mech\case.sc", reg));
        assert!(path_under("c:/users/dev/backplane/project/mech/case.sc", reg));
        assert!(path_under(low_fs, reg));
        assert!(!path_under(r"c:\users\dev\backplane\project2\mech\case.sc", reg));
        assert!(!path_under(r"c:\users\dev\backplane\project\..\other\case.sc", reg));
        assert!(same_path(reg, low_bs));
        assert!(same_path(reg, low_fs));
        assert_eq!(root_of(&json!({"project": r"c:\users\dev\backplane\project\mech\case.sc"})).unwrap(), r"c:\users\dev\backplane\project\mech");
        assert_eq!(resolve_file(reg, "c:/users/dev/backplane/project/mech/case.sc").unwrap(), "c:/users/dev/backplane/project/mech/case.sc");
        #[cfg(not(windows))]
        {
            assert_ne!(info_key("/home/Dev/Backplane/Project"), info_key("/home/dev/backplane/project"));
            assert!(!path_under("/home/dev/backplane/project/mech/case.sc", "/home/Dev/Backplane/Project"));
            assert!(!same_path("/home/Dev/Backplane/Project", "/home/dev/backplane/project"));
        }
        // Session lookup & control_for_path match across Windows casing and separators
        let win_root = r"C:\Users\Dev\Backplane\WinCtrlTest";
        let win_file = r"C:\Users\Dev\Backplane\WinCtrlTest\mech\case.sc";
        with(win_root, |s| { s.state = "ready".into(); s.pid = 77; s.port = 17878; s.token = "wtok".into(); s.file = win_file.into(); });
        assert_eq!(control(r"c:\users\dev\backplane\winctrltest").map(|c| c.port), Some(17878));
        assert_eq!(control("c:/users/dev/backplane/winctrltest").map(|c| c.port), Some(17878));
        assert_eq!(control_for_path("c:/users/dev/backplane/winctrltest/mech/other.sc").map(|c| c.port), Some(17878));
        assert_eq!(control_for_path(r"c:\users\dev\backplane\winctrltest\mech\case.sc").map(|c| c.port), Some(17878));
        with(win_root, |s| { s.state = "stopped".into(); s.pid = 0; });
    }
    #[tokio::test]
    async fn resolve_target_root_matches_windows_project_case_insensitively() {
        let base = crate::plat::tmp::short_dir("sc-win");
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "windows".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let reg = r"C:\Users\Dev\Backplane\Project";
        let _ = hub.commit(&json!({"$":"ProjectCreated","id":"pwin","title":"Win","root":reg,"at":1})).await;
        let _ = hub.commit(&json!({"$":"ProjectCreated","id":"ppos","title":"Posix","root":"/home/Dev/Backplane/Project","at":2})).await;

        assert_eq!(
            resolve_target_root(&hub, &json!({"project": r"c:\users\dev\backplane\project"})).await.unwrap(),
            (reg.to_string(), None)
        );
        assert_eq!(
            resolve_target_root(&hub, &json!({"project": "c:/users/dev/backplane/project"})).await.unwrap(),
            (reg.to_string(), None)
        );
        assert!(crate::files::kicad::known_root(&hub, r"c:\users\dev\backplane\project", "c:/users/dev/backplane/project/mech/case.sc").await);
        assert!(resolve_target_root(&hub, &json!({"project": r"c:\users\dev\backplane\other"})).await.is_err());
        #[cfg(not(windows))]
        assert!(resolve_target_root(&hub, &json!({"project": "/home/dev/backplane/project"})).await.is_err());
    }
    #[test]
    fn seeded_settings() {
        let t = seed_text();
        assert!(t.starts_with("{\n    \"solidcraft.prefs\": \"{") && t.ends_with(",\n}\n"));
        // each value is a text holding JSON, as SolidCraft's settings file keeps them
        let line = t.lines().nth(1).unwrap().trim().trim_end_matches(','); let (_, v) = line.split_once(": ").unwrap();
        let inner: String = serde_json::from_str(v).unwrap(); let p: Value = serde_json::from_str(&inner).unwrap();
        assert_eq!(p["preferences"]["ask_import_options"], false); assert_eq!(p["preferences"]["show_donate_button"], false); assert_eq!(p["preferences"]["usage_statistics"], false);
        assert_eq!(p["preferences"]["keep_unsaved_also_asks"], false); assert_eq!(p["preferences"]["keep_unsaved_in_browser"], false);
        let line = t.lines().nth(2).unwrap().trim().trim_end_matches(','); let (k, v) = line.split_once(": ").unwrap();
        let inner: String = serde_json::from_str(v).unwrap(); assert_eq!(k, "\"usage_statistics\""); assert_eq!(serde_json::from_str::<Value>(&inner).unwrap()["notice_ok"], true);
        let env = data_env(Path::new("/home/user/.bp")); assert_eq!(env.len(), 5);
        assert!(env.iter().any(|(k, v)| *k == "XDG_DATA_HOME" && crate::plat::tmp::sl(v.to_string_lossy().as_ref()) == "/home/user/.bp/solidcraft/data"));
    }
    #[test]
    fn stale_recovery_pruning() {
        assert_eq!(parse_recovery_pid("1796353749-15624-1.sc"), Some(15624));
        assert_eq!(parse_recovery_pid("1796353749-15624-1.json"), Some(15624));
        assert_eq!(parse_recovery_pid("1796353749-15624-1.lock"), Some(15624));
        assert_eq!(parse_recovery_pid("not-a-recovery.sc"), None);
        assert_eq!(parse_recovery_pid("1796353749-0-1.sc"), None);
        let t = crate::plat::tmp::dir("sc-rec");
        let rec = recovery_dir(&t);
        std::fs::create_dir_all(&rec).unwrap();
        for f in ["1796353749-100-1.sc", "1796353749-100-1.json", "1796353749-100-1.lock", "1796353749-200-1.sc", "other.txt"] {
            std::fs::write(rec.join(f), "x").unwrap();
        }
        // PID 100 is dead, PID 200 is alive: only PID 100's recovery entries are pruned; non-recovery files untouched.
        let removed = prune_stale_recovery_with(&rec, |pid| pid == 200);
        assert_eq!(removed, 3);
        assert!(!rec.join("1796353749-100-1.sc").exists());
        assert!(rec.join("1796353749-200-1.sc").exists());
        assert!(rec.join("other.txt").exists());
        // prune_pid_recovery removes only the named PID's files.
        assert_eq!(prune_pid_recovery(&t, 200), 1);
        assert!(!rec.join("1796353749-200-1.sc").exists());
        assert!(rec.join("other.txt").exists());
    }
    #[test]
    fn wire() {
        let l = request_line(1, "control.capabilities", &json!({}), "ab");
        assert!(l.ends_with('\n') && !l[..l.len() - 1].contains('\n'));
        assert_eq!(serde_json::from_str::<Value>(&l).unwrap(), json!({"id": 1, "method": "control.capabilities", "params": {}, "token": "ab"}));
        assert_eq!(execute("doc.open", json!({"path": "/p/a.step"})), ("engine.execute", json!({"command": "doc.open", "params": {"path": "/p/a.step"}})));
        assert_eq!(parse_reply("{\"id\":1,\"ok\":true,\"result\":{\"version\":\"0.64.0\"}}\n").unwrap()["version"], "0.64.0");
        assert_eq!(parse_reply("{\"ok\":false,\"error\":\"unauthorized: bad token\"}").unwrap_err(), "unauthorized: bad token");
        assert!(parse_reply("nonsense").is_err());
    }
    #[test]
    fn picture_and_steps() {
        let mut s = Session { root: "/p".into(), file: "/p/a.step".into(), state: "ready".into(), pid: 42, gen: 3, port: 7878, token: "secret".into(), container: 9, toplevel: 8, ..Default::default() };
        let rt = json!({"installed": true});
        let v = s.to_json(&rt, &Value::Null);
        assert_eq!((v["state"].as_str(), v["pid"].as_u64(), v["gen"].as_u64(), v["control_port"].as_u64(), v["container"].as_u64()), (Some("ready"), Some(42), Some(3), Some(7878), Some(9)));
        assert!(!v.to_string().contains("secret"), "the token never leaves the hub");
        // silence: unresponsive after three checks, ready again at the first answer
        assert!(!health_step(&mut s, false) && !health_step(&mut s, false) && health_step(&mut s, false)); assert_eq!(s.state, "unresponsive");
        assert!(!health_step(&mut s, false)); assert!(health_step(&mut s, true)); assert_eq!((s.state.as_str(), s.silent, s.reason.as_str()), ("ready", 0, ""));
        // the person closed its window: stopped, not a failure
        let mut a = s.clone(); exit_step(&mut a, Some(0), ""); assert_eq!((a.state.as_str(), a.pid, a.container), ("stopped", 0, 0));
        assert_eq!(a.to_json(&rt, &Value::Null)["control_port"], 0);
        // a crash says why
        let mut b = s.clone(); exit_step(&mut b, Some(101), "thread 'main' panicked\n\n"); assert_eq!(b.state, "failed"); assert!(b.reason.contains("code 101") && b.reason.contains("panicked"));
        let mut c = s.clone(); exit_step(&mut c, None, ""); assert_eq!(c.reason, "SolidCraft was stopped by a signal");
        // asked to close: stopped whatever the code
        let mut d = s.clone(); d.closing = true; exit_step(&mut d, None, "x"); assert_eq!((d.state.as_str(), d.reason.as_str(), d.closing), ("stopped", "closed", false));
        // a start that ends before it was ready failed, even with code 0
        let mut e = Session { state: "starting".into(), pid: 5, ..Default::default() }; exit_step(&mut e, Some(0), ""); assert_eq!(e.state, "failed");
        // an install shows in a stopped pane's picture, never over a live one
        let inst = json!({"state": "running", "done": 5, "total": 10, "note": "Downloading"});
        assert_eq!(a.to_json(&rt, &inst)["state"], "installing"); assert_eq!(a.to_json(&rt, &inst)["install_progress"]["done"], 5);
        assert_eq!(s.to_json(&rt, &inst)["state"], "ready");
        assert_eq!(Session::default().to_json(&rt, &Value::Null)["state"], "stopped");
        // parked programs are closed after the limit; one in a pane, popped out, closing or gone never is
        assert_eq!((parked_limit(None), parked_limit(Some("30")), parked_limit(Some("x"))), (600, 30, 600));
        let mut m = HashMap::new();
        m.insert("/a".to_string(), Session { root: "/a".into(), parked_at: 100, ..s.clone() });
        m.insert("/b".to_string(), Session { root: "/b".into(), parked_at: 0, ..s.clone() });
        m.insert("/c".to_string(), Session { root: "/c".into(), parked_at: 650, ..s.clone() });
        m.insert("/d".to_string(), Session { root: "/d".into(), parked_at: 100, closing: true, ..s.clone() });
        m.insert("/e".to_string(), Session { root: "/e".into(), parked_at: 100, ..a.clone() });
        assert_eq!(parked_victims(&m, 700, 600), vec!["/a"]); assert_eq!(parked_victims(&m, 1300, 600), vec!["/a", "/c"]);
        assert_eq!(parked_victims(&m, 651, 600), vec!["/a"], "two parked at once: the older goes at once, the newer waits out its time");
        assert!(s.to_json(&rt, &Value::Null)["parked"] == false && m["/a"].to_json(&rt, &Value::Null)["parked"] == true);
    }
    #[tokio::test] async fn one_root_one_start_at_a_time() {
        let (a, b) = (root_locks("/p/proj"), root_locks("/p/proj/"));
        assert!(Arc::ptr_eq(&a, &b), "one lock per root, however it is spelled");
        let held = a.start.lock().await;
        assert!(b.start.try_lock().is_err(), "a second start waits for the first");
        assert!(b.docs.try_lock().is_ok(), "a document switch does not wait on a start");
        drop(held); assert!(root_locks("/p/other").start.try_lock().is_ok());
    }
    #[test] fn design_locks_of_a_program_gone_are_removed_and_no_other() {
        let d = crate::plat::tmp::dir("sc-locks"); std::fs::create_dir_all(d.join("mech/sub")).unwrap();
        let host = crate::plat::hub::hostname();
        let lock = |p: &str, host: &str, pid: u32| std::fs::write(d.join(p), json!({"host": host, "user": "u", "app": "0.64.0", "pid": pid, "process_exe": "solidcraft"}).to_string()).unwrap();
        lock("mech/.~a.sc.lock", &host, 111); lock("mech/sub/.~b.sc.lock", &host, 111);
        lock("mech/.~live.sc.lock", &host, 222); lock("mech/.~far.sc.lock", "another-computer", 111);
        std::fs::write(d.join("mech/.~junk.sc.lock"), "not json").unwrap();
        assert_eq!(prune_dead_locks_with(&d, |p| p == 222), 2);
        let left: Vec<bool> = [".~a.sc.lock", "sub/.~b.sc.lock", ".~live.sc.lock", ".~far.sc.lock", ".~junk.sc.lock"].iter().map(|f| d.join("mech").join(f).exists()).collect();
        assert_eq!(left, [false, false, true, true, true], "only this computer's locks whose process is gone");
    }
    #[test] fn a_window_keeps_the_designs_shown_last_and_closes_the_oldest_first() {
        assert_eq!((open_limit(None), open_limit(Some("2")), open_limit(Some("0")), open_limit(Some("99")), open_limit(Some("x"))), (1, 2, 1, 16, 1));
        assert_eq!(tab_victims(&["/p/a.sc".to_string()], "/p/a.sc", 0), Vec::<String>::new(), "the design asked for again is not closed");
        let order: Vec<String> = ["/p/a.sc", "/p/b.sc", "/p/c.sc", "/p/d.sc"].map(String::from).to_vec();
        assert_eq!(tab_victims(&order, "/p/e.sc", 3), ["/p/a.sc"], "room for the next: the least recently shown goes");
        assert_eq!(tab_victims(&order, "/p/a.sc", 1), ["/p/b.sc", "/p/c.sc"], "never the one being opened");
        assert_eq!(tab_victims(&order, "/p/e.sc", 0), order, "the default: the window holds only the design Mech shows");
        assert!(tab_victims(&order, "/p/e.sc", 4).is_empty() && tab_victims(&[], "", 0).is_empty());
        let mut s = Session::default();
        for k in ["a", "b", "a", "c"] { s.open_tabs.insert(k.into(), ((0, 0, 0, 0, 0), format!("doc-{k}"))); touch_tab(&mut s, k); }
        assert_eq!(s.tab_order, ["b", "a", "c"], "showing a design again makes it the newest");
        forget_tab(&mut s, "a"); assert_eq!((s.tab_order.clone(), s.open_tabs.contains_key("a")), (vec!["b".to_string(), "c".to_string()], false));
    }
    /// The whole of a session against a stand-in program: it notes its arguments and environment and waits; the test answers on the
    /// port the hub chose, as the program's control channel would.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_session_from_attach_to_close() {
        use std::os::unix::fs::PermissionsExt;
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
        std::fs::write(bin.join("solidcraft"), format!("#!/bin/sh\necho \"$@\" > '{n}.tmp'\necho \"$SOLIDCRAFT_CONTROL_TOKEN $DISPLAY [$WAYLAND_DISPLAY] $SOLIDCRAFT_CONTROL_DIR $SOLIDCRAFT_SETTINGS_DIR $XDG_DATA_HOME $SOLIDCRAFT_NO_TELEMETRY $SOLIDCRAFT_UPDATE_CHECK\" >> '{n}.tmp'\nmv '{n}.tmp' '{n}'\nexec sleep 300\n", n = noted.display())).unwrap();
        std::fs::set_permissions(bin.join("solidcraft"), std::fs::Permissions::from_mode(0o755)).unwrap();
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
            let reply = if v["token"] != token.as_str() { json!({"ok": false, "error": "unauthorized"}) } else if v["method"] == "control.capabilities" { json!({"id": 1, "ok": true, "result": {"version": "0.64.0"}}) }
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
        assert_eq!(parked_victims(&sessions().lock().unwrap(), now_s() + 700, 600), vec![norm_root(&root)]);
        let r = hub.request(&mut conn, &json!({"id": 21, "m": "editor.solidcraft.attach", "p": {"project": root, "container": 19, "toplevel": 18}})).await.into_iter().find(|f| f["t"] == "reply").unwrap();
        assert_eq!((r["parked"].as_bool(), r["pid"].as_u64(), r["file"].as_str()), (Some(false), Some(pid as u64), proj.join("mech/a.step").to_str()), "{r}");
        // closed: stopped, the process gone, no channel left
        let r = hub.request(&mut conn, &json!({"id": 10, "m": "editor.solidcraft.close", "p": {"project": root}})).await.into_iter().find(|f| f["t"] == "reply").unwrap(); assert_eq!(r["ok"], true);
        for _ in 0..200 { if info(&hub)["state"] == "stopped" { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let i = info(&hub); assert_eq!((i["state"].as_str(), i["pid"].as_u64(), i["reason"].as_str(), i["control_port"].as_u64()), (Some("stopped"), Some(0), Some("closed"), Some(0)), "{i}");
        assert!(!crate::plat::proc::alive(pid) && control(&root).is_none());
        let r = hub.request(&mut conn, &json!({"id": 11, "m": "editor.solidcraft.bring_back", "p": {"project": root, "container": 1, "toplevel": 1}})).await.into_iter().find(|f| f["t"] == "reply").unwrap(); assert_eq!(r["ok"], false);
        // a program that dies at once: failed, with what it said
        std::fs::write(bin.join("solidcraft"), "#!/bin/sh\necho 'error: no GPU adapter' >&2\nexit 7\n").unwrap();
        let r = hub.request(&mut conn, &json!({"id": 12, "m": "editor.solidcraft.attach", "p": {"project": root, "file": "mech/a.step"}})).await.into_iter().find(|f| f["t"] == "reply").unwrap(); assert_eq!(r["gen"], 2, "{r}");
        for _ in 0..200 { if info(&hub)["state"] == "failed" { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let i = info(&hub); assert!(i["state"] == "failed" && i["reason"].as_str().unwrap().contains("code 7") && i["reason"].as_str().unwrap().contains("no GPU adapter"), "{i}");
        runtime::test_over().lock().unwrap().remove(&home);
    }
    /// A stand-in control channel: one connection, checks the token, answers the method.
    async fn stand_in(token: &'static str) -> u16 {
        let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap(); let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = l.accept().await else { return };
                tokio::spawn(async move {
                    let (r, mut w) = s.into_split(); let mut line = String::new();
                    if BufReader::new(r).read_line(&mut line).await.unwrap_or(0) == 0 { return }
                    let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                    let reply = if v["token"] != token { json!({"ok": false, "error": "unauthorized: wrong token"}) }
                        else if v["method"] == "control.capabilities" { json!({"id": v["id"], "ok": true, "result": {"version": "0.64.0"}}) }
                        else if v["method"] == "engine.execute" && v["params"]["command"] == "doc.open" { json!({"id": v["id"], "ok": true, "result": {"path": v["params"]["params"]["path"]}}) }
                        else if v["method"] == "slow" { tokio::time::sleep(Duration::from_secs(30)).await; json!({}) }
                        else { json!({"id": v["id"], "ok": false, "error": "unknown method"}) };
                    let _ = w.write_all(format!("{{\"event\":\"noise\",\"params\":{{}}}}\n{reply}\n").as_bytes()).await;
                });
            }
        });
        port
    }
    #[tokio::test]
    async fn control_calls() {
        let port = stand_in("tok").await;
        assert_eq!(call(port, "tok", "control.capabilities", json!({}), Duration::from_secs(5)).await.unwrap()["version"], "0.64.0", "event lines are skipped");
        assert!(call(port, "nope", "control.capabilities", json!({}), Duration::from_secs(5)).await.unwrap_err().contains("unauthorized"));
        assert_eq!(call(port, "tok", "doc.open", json!({}), Duration::from_secs(5)).await.unwrap_err(), "unknown method");
        assert!(call(port, "tok", "slow", json!({}), Duration::from_millis(200)).await.unwrap_err().contains("did not answer slow"));
        let dead = free_port().unwrap();
        // Windows loopback TCP connect retries SYN before returning WSAECONNREFUSED (~2s), so give it room beyond 2s.
        assert!(call(dead, "tok", "control.capabilities", json!({}), Duration::from_secs(5)).await.unwrap_err().contains("no SolidCraft is listening"));
        // a live session's channel is what the MCP bridge gets, and commands go through engine.execute
        let root = "/nonexistent-sc-test/control-calls";
        with(root, |s| { s.state = "ready".into(); s.pid = 1; s.port = port; s.token = "tok".into(); s.file = format!("{root}/a.step"); });
        assert_eq!(control(root), Some(Control { port, token: "tok".into(), file: format!("{root}/a.step") }));
        assert_eq!(control_for_path(&format!("{root}/mech/b.step")).map(|c| c.port), Some(port));
        assert_eq!(control_for_path("/nonexistent-other/b.step"), None);
        assert_eq!(command(root, "doc.open", json!({"path": "/x.step"}), Duration::from_secs(5)).await.unwrap()["path"], "/x.step");
        with(root, |s| { s.state = "stopped".into(); s.pid = 0; });
        assert_eq!(control(root), None);
        assert!(command(root, "doc.open", json!({}), Duration::from_secs(1)).await.unwrap_err().contains("not open"));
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
        use std::os::unix::fs::PermissionsExt;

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
        std::fs::write(bin.join("solidcraft"), format!("#!/bin/sh\necho \"$@\" > '{n}'\nexec sleep 300\n", n = noted.display())).unwrap();
        std::fs::set_permissions(bin.join("solidcraft"), std::fs::Permissions::from_mode(0o755)).unwrap();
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
                        "document.activate" => json!({"ok": true, "id": v["id"], "result": {"ok": true}}),
                        "file.revert_saved" => if fail_revert {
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
            "document.activate",
            "document.list", "document.activate", "ui.camera", "file.revert_saved", "view.apply",
            "document.list",
            "document.list", "ui.camera", "file.revert_saved",
            "document.list",
            "document.list",
        ]);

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
}
