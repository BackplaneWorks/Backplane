//! `kicad_edit`: a whole KiCad edit in one tool call (docs/kicad-edit.md). An agent names parts by reference and gives
//! millimetres; the hub opens the document, reads what the edit needs, wraps the changes in one commit and saves. What comes
//! back is a short row per item, never KiCad's whole item (a footprint is 15 to 90 KB of JSON, a 94-part board's footprints
//! 1.8 MB), so a turn that took twenty requests over `kicad_ipc` takes three.
//!
//! The rules here are pure (rows, selectors, the raw messages an op becomes) and tested without a KiCad; [`run`] drives them
//! over any `call(type, message)`, which the MCP layer gives it as the same gated `kicad_ipc` every other call goes through
//! (the document's one-writer lock, the approval refusals, the co-editing actor name, the save's commit to main).
mod graphics;
pub mod libtable;
mod parts;
pub mod stackup;
mod reload;
use serde_json::{json, Map, Value};
use std::{future::Future, pin::Pin};
pub mod batch;

pub mod attrs;

const C: &str = "kiapi.common.commands.";
const B: &str = "kiapi.board.commands.";
const S: &str = "kiapi.schematic.commands.";
const BT: &str = "type.googleapis.com/kiapi.board.types.";
const ST: &str = "type.googleapis.com/kiapi.schematic.types.";
/// The fork's capability (batch 10) for its fixed item API: a symbol created by its library id is written flattened (one that extends another
/// too) with text-only fields placed as the library has them, a user field named Footprint fills the symbol's own, and a partial
/// FootprintInstance update keeps a field's layer, place and visibility. With it, a new symbol goes as its library id and texts (KiCad's own
/// placement is still read once, for where its pins are), and a footprint's value or reference is updated as that one field. Without it,
/// today's way: the whole item KiCad placed, `footprint_field`, the whole footprint without its body.
pub const FIELD_FIXES: &str = "api-field-fixes";
/// The fork's capability (bp.13.8) for `kiapi.backplane.OptimizeTracks`: the router's Optimize Selected Tracks on given tracks, headless (#2016).
pub const OPTIMIZE_TRACKS: &str = "optimize-tracks";
const OPTIMIZE: &str = "OptimizeTracks";
/// What an `optimize` op names: selectors ({kind: track|arc, ...match}), track or arc ids, and nets, parts or pads (the nets on them).
#[derive(Debug, Default, PartialEq)]
struct OptimizeTargets { sels: Vec<Value>, ids: Vec<String>, names: Vec<String> }
/// A KiCad id: 8-4-4-4-12 hex.
fn is_kiid(s: &str) -> bool { let p: Vec<&str> = s.split('-').collect(); p.len() == 5 && p.iter().zip([8, 4, 4, 4, 12]).all(|(x, n)| x.len() == n && x.chars().all(|c| c.is_ascii_hexdigit())) }
fn optimize_targets(t: &Value) -> Result<OptimizeTargets, String> {
    const SAY: &str = "optimize takes nets, parts, pads or track ids (\"/LED*\", [\"R3\", \"U1.4\"]), a selector {kind: \"track\", net, layer, near: [x, y, r]}, or \"selection\"";
    let mut o = OptimizeTargets::default();
    let list = match t { Value::Array(a) => a.clone(), Value::Null => vec![], x => vec![x.clone()] };
    if list.is_empty() { return Err(SAY.into()) }
    for x in list { match x {
        Value::String(s) if s.trim().is_empty() || s == "selection" => return Err(SAY.into()),
        Value::String(s) if is_kiid(&s) => o.ids.push(s),
        Value::String(s) => o.names.push(s),
        Value::Object(_) => { let mut sel = x; let kind = sel["kind"].as_str().unwrap_or("track").to_string();
            if !matches!(kind.as_str(), "track" | "arc") { return Err(format!("optimize works on tracks and arcs, not `{kind}`")) }
            sel["kind"] = json!(kind); o.sels.push(sel) }
        _ => return Err(SAY.into()),
    } }
    Ok(o)
}
/// The board viewer's Optimize tracks (#2016, `kicad.optimize`): the op for the copper the person picked, from its card (`kind` track, its
/// `net` and `layer`) and a point on it (`at`, mm): `scope` "net" every track of that net, else the picked track's line.
pub fn viewer_optimize_op(p: &Value) -> Result<Value, String> {
    // (an arc's line is one KiCad's optimizer leaves as it is)
    if p["kind"].as_str().unwrap_or("track") != "track" { return Err("Pick a track to optimize".into()) }
    let net = p["net"].as_str().unwrap_or("").trim(); if net.is_empty() { return Err("This track is on no net".into()) }
    if p["scope"] == "net" { return Ok(json!({"optimize": {"kind": "track", "net": net}})) }
    let (Some(x), Some(y)) = (p["at"][0].as_f64().filter(|v| v.is_finite()), p["at"][1].as_f64().filter(|v| v.is_finite())) else { return Err("Pick a track to optimize".into()) };
    let mut sel = json!({"kind": "track", "net": net, "near": [x, y, 0.05]});
    if let Some(l) = p["layer"].as_str().filter(|l| !l.is_empty()) { sel["layer"] = json!(l) }
    Ok(json!({"optimize": sel}))
}
/// Rows one `find` answers with when no `limit` is given.
pub const ROWS: usize = 200;
/// The characters one `find` answers with at most (about six thousand tokens): a board's every pad near a point was fifty thousand, more than a
/// tool result may carry.
pub const FIND_CHARS: usize = 24_000;
/// Hard character ceiling for a single `kicad_edit` JSON response (~8k tokens, well below MCP tool-result limits).
pub const RESPONSE_MAX_CHARS: usize = 32_000;
/// Default max items shown in capped op arrays (created, routed, placed, raw IPC items, etc.).
pub const CAP_ITEMS: usize = 24;
/// Max pads shown in a footprint-swap op result.
pub const CAP_PADS: usize = 48;
/// Max characters for a single raw item in `find` (`raw: true`) or `ipc` before summarizing.
pub const RAW_ITEM_MAX_CHARS: usize = 4_000;
/// Max characters for a single `ipc` op result before compacting verbose fields.
pub const IPC_RESULT_MAX_CHARS: usize = 8_000;
/// Max characters for the top-level `nets` summary on schematic edits.
pub const NETS_MAX_CHARS: usize = 6_000;

/// Per-step and overall wall-clock timeouts for `kicad_edit`, with defaults below the 300 s MCP timeout.
#[derive(Clone, Debug)]
pub struct Timeouts {
    /// Operation budget. Post-commit refill and save share up to 60 s of additional time.
    pub total: std::time::Duration,
    /// Timeout for a single IPC command (open, get, commit, update, create, delete, refill, etc.).
    pub ipc: std::time::Duration,
    /// Optional transport override plus response headroom for heavy commands.
    pub heavy: Option<std::time::Duration>,
    /// Max wait for KiCad's task gate (`AS_BUSY`) per IPC call.
    pub busy_wait: std::time::Duration,
    /// Poll interval while waiting on KiCad's task gate.
    pub busy_step: std::time::Duration,
    /// Max wall-clock wait for a single library to load in `from_library`.
    pub lib_wait: std::time::Duration,
    /// Default time for routing without an explicit budget. The total timeout still bounds the call.
    pub route: std::time::Duration,
    /// Max wait for pre-edit `check_before` (DRC/ERC).
    pub check_before: std::time::Duration,
    /// Max wait for `SaveDocument` (including synchronous git design commit).
    pub save: std::time::Duration,
    /// Max wait for post-save schematic `nets` export.
    pub nets: std::time::Duration,
    /// Max wait for post-save `check` (DRC/ERC).
    pub check_after: std::time::Duration,
    /// Max wait for cleanup (`CMA_DROP`) after an op error or timeout.
    pub cleanup: std::time::Duration,
}
impl Default for Timeouts {
    fn default() -> Self {
        Self {
            total: std::time::Duration::from_secs(210),
            heavy: None,
            ipc: std::time::Duration::from_secs(45),
            busy_wait: std::time::Duration::from_secs(45),
            busy_step: BUSY_STEP,
            lib_wait: std::time::Duration::from_secs(45),
            route: std::time::Duration::from_secs(60),
            check_before: std::time::Duration::from_secs(45),
            save: std::time::Duration::from_secs(60),
            nets: std::time::Duration::from_secs(30),
            check_after: std::time::Duration::from_secs(45),
            cleanup: std::time::Duration::from_secs(5),
        }
    }
}
impl Timeouts {
    /// Reads optional `BACKPLANE_KEDIT_*_TIMEOUT_SECS` overrides while preserving exact [`Timeouts::default`] when unset (#2429).
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }
    pub fn from_lookup(mut get: impl FnMut(&str) -> Option<String>) -> Self {
        let mut t = Self::default();
        let mut secs = |name: &str, lo: u64, hi: u64| -> Option<std::time::Duration> {
            get(name).and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n > 0).map(|n| std::time::Duration::from_secs(n.clamp(lo, hi)))
        };
        let wire = secs("BACKPLANE_KICAD_HEAVY_TIMEOUT_SECS", 5, 900)
            .or_else(|| secs("BACKPLANE_KICAD_IPC_TIMEOUT_SECS", 5, 900));
        t.heavy = wire.map(|d| d + std::time::Duration::from_secs(5));
        if let Some(d) = secs("BACKPLANE_KEDIT_TOTAL_TIMEOUT_SECS", 30, 1800) { t.total = d; }
        if let Some(d) = secs("BACKPLANE_KEDIT_IPC_TIMEOUT_SECS", 5, 600) { t.ipc = d; }
        if let Some(d) = secs("BACKPLANE_KEDIT_ROUTE_TIMEOUT_SECS", 5, 900) { t.route = d; }
        if let Some(d) = secs("BACKPLANE_KEDIT_SAVE_TIMEOUT_SECS", 5, 600) { t.save = d; }
        t
    }
}

fn timing_log_enabled(a: &Value) -> bool {
    a["timings"].as_bool() == Some(true)
        || std::env::var("BACKPLANE_KICAD_TIMING_LOG").ok().is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

fn ipc_timed_out(e: &str) -> bool {
    e.contains("timed out") || e.contains("KiCad did not answer")
}

/// How `Run::drop_stale` words a drop that was done.
const DROPPED: &str = "It was dropped (EndCommit CMA_DROP)";
/// Route.budget: the router's time limit. An explicit `budget` (seconds, 0 to 300, or to `default` when that is configured longer) wins
/// over `default` (`Timeouts::route`, 60 s unless BACKPLANE_KEDIT_ROUTE_TIMEOUT_SECS sets it, the limit without one); either is bounded by
/// `left`, what the call's own overall limit (`Timeouts::total`) leaves.
pub fn route_budget(asked: Option<f64>, default: std::time::Duration, left: std::time::Duration) -> std::time::Duration {
    let most = default.as_secs_f64().max(300.0);
    asked.map_or(default, |b| std::time::Duration::from_secs_f64(if b.is_finite() { b.clamp(0.0, most) } else { 0.0 })).min(left)
}

fn fmt_dur(d: std::time::Duration) -> String {
    let s = d.as_secs_f64();
    if s >= 1.0 && (s - s.round()).abs() < 0.05 { format!("{} s", s.round() as u64) } else { format!("{s:.2} s") }
}

pub type Fut<'a> = Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>;
pub type BoardRead<'a> = Pin<Box<dyn Future<Output = std::io::Result<Vec<u8>>> + Send + 'a>>;
/// One raw IPC command: (fully qualified type, message) -> the response's message.
pub trait Call: Sync {
    fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a>;
    /// The saved board underlying the live document. Stand-ins provide the snapshot in memory.
    fn saved_board<'a>(&'a self, path: &'a str) -> BoardRead<'a> { Box::pin(tokio::fs::read(self.routed(path))) }
    /// The saved schematic's sheet files as text, for the read-back of what was set (None: not read back, as with a stand-in).
    fn sheet_texts(&self) -> Option<Vec<String>> { None }
    /// The KiCad runtime's capabilities (its manifest's list): what a workaround here is dropped for (`FIELD_FIXES`).
    fn caps(&self) -> Vec<String> { vec![] }
    /// The saved schematic's netlist as {reference: {pin: net}} (kicad-cli's export); Null: none to be had.
    fn nets<'a>(&'a self) -> Fut<'a> { Box::pin(async { Ok(Value::Null) }) }
    /// Export a schematic to a temporary KiCad S-expression `.net` file for `import_netlist`.
    fn export_netlist<'a>(&'a self, _sch_path: &'a str) -> Fut<'a> { Box::pin(async { Err("netlist export from schematic is not available here".into()) }) }
    /// KiCad's own check of the saved document (kicad-cli's DRC report of a board, ERC of a schematic, as JSON); Null: none to be had.
    fn check<'a>(&'a self) -> Fut<'a> { Box::pin(async { Ok(Value::Null) }) }
    /// The "before" check of the document before an edit: may reuse a fresh background check report (`checkrun::report_of_cached`),
    /// while `check` (used after the save) always runs kicad-cli on the just-saved file.
    fn check_before<'a>(&'a self) -> Fut<'a> { self.check() }
    /// The KiCad this edit's requests were actually dispatched to so far (`ipc::EMBEDDED` or `ipc::HEADLESS`; None: not known).
    fn served(&self) -> Option<&'static str> { None }
    /// Whether a file is on disk (an absolute path): what a new sheet's file is asked before KiCad is given it. None: cannot be told (a stand-in).
    fn exists(&self, _path: &str) -> Option<bool> { None }
    /// The file KiCad itself has for a path of the call's (a canonical document named by its worktree twin is main's copy).
    fn routed(&self, path: &str) -> String { path.to_string() }
    /// A new sheet's folder, made before KiCad is to write the sheet's file there (KiCad makes one level at most).
    fn make_dir(&self, _dir: &str) {}
    /// The KiCad runtime's `(root, version)` for library table discovery (`lib_inspect` / `lib_search`).
    fn kicad_runtime(&self) -> (String, String) { (String::new(), String::new()) }
    /// An agent's own commit (`kicad_ipc` BeginCommit) is open on this document's project: KiCad keys commits by client name, which it
    /// may share with this edit, so a commit KiCad says is in progress may be that one and is never dropped blind.
    fn raw_commit_open(&self) -> bool { false }
    /// The stackup ops of a call of nothing else, done in the saved board file (`stackup::run_file`) for a KiCad that cannot write a
    /// stackup: Ok({results, changed}). The caller of `run` guards the write as any write of the board's file (the turn's snapshot, the
    /// document's lock, the person's unsaved edits); where there is no such caller the answer is the refusal.
    fn stackup_file<'a>(&'a self, _args: Vec<Value>) -> Fut<'a> { Box::pin(async { Err(format!("{} (and the board's file cannot be written from here)", stackup::NEEDS_FILE)) }) }
}
/// A BeginCommit whose outcome is unknown: it timed out or its connection went after it was sent, so KiCad may still open the commit,
/// later, under the hub's client name (Kestrel report 03: the first library placement on a cold KiCad blocks it for ~40 s). Not a
/// refusal of KiCad's ("KiCad answered ..."), a request never sent (past the deadline, a dial that failed, a route refused) or a KiCad
/// that is gone (nothing of it is left open, and a request to it would start a new one).
pub fn begin_unknown(e: &str) -> bool {
    const NOT_SENT: &[&str] = &["KiCad answered ", " before IPC call ", "dial ipc://", "was not sent", "no longer", "since been replaced", "exited and its stale session", "actor is not running", "actor stopped"];
    const UNKNOWN: &[&str] = &["timed out", "outcome unknown", "did not answer", "no reply", "closed the connection", "connection closed", "connection failed"];
    !NOT_SENT.iter().any(|w| e.contains(w)) && UNKNOWN.iter().any(|w| e.contains(w))
}
/// All headless requests share a client name. Reserve cleanup atomically with the
/// check for other callers, including raw BeginCommit requests still in flight.
/// Never hold the registry mutex across IPC. A cancelled future releases its entry.
#[derive(Default)]
struct Users { count: usize, cleaning: bool }
fn live_commits() -> &'static std::sync::Mutex<std::collections::HashMap<String, Users>> {
    static L: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Users>>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}
pub(crate) struct Live(String);
impl Live {
    pub(crate) fn new(key: String) -> Result<Self, String> {
        let mut map = live_commits().lock().unwrap();
        let users = map.entry(key.clone()).or_default();
        if users.cleaning { return Err("An earlier KiCad commit is being cleaned up. Retry after that edit finishes.".into()) }
        users.count += 1;
        Ok(Self(key))
    }
    pub(crate) fn reserve_cleanup(&self) -> bool {
        let mut map = live_commits().lock().unwrap();
        let users = map.get_mut(&self.0).unwrap();
        if users.count != 1 { return false }
        users.cleaning = true;
        true
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        let mut map = live_commits().lock().unwrap();
        let users = map.get_mut(&self.0).unwrap();
        users.count -= 1;
        if users.count == 0 { map.remove(&self.0); }
    }
}
/// KiCad's task gate (a check or refill is running: AS_BUSY "a task is running: ...") is waited out, asked again every BUSY_STEP for at most
/// BUSY_WAIT, so a check that happens to run does not fail a whole edit. Any other refusal (an open dialog, which the answer names) is the answer.
pub const BUSY_STEP: std::time::Duration = std::time::Duration::from_millis(250);
pub const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(60);
pub fn task_busy(e: &str) -> bool { e.contains("AS_BUSY") && (e.contains("a task is running") || e.contains("KiCad is busy with ")) }
/// The task a task-gate refusal names ("... a task is running: DRC of video (token 7, for 1 s) ..." -> "DRC of video"); words it otherwise.
pub fn busy_task(e: &str) -> &str {
    if let Some(r) = e.split("KiCad is busy with ").nth(1) { return r.split(" and answers").next().unwrap_or(r).trim() } // the hub's own words (embed::busy_words)
    e.split("a task is running: ").nth(1).map(|r| r.split(" (token ").next().unwrap_or(r).split(';').next().unwrap_or(r).trim()).filter(|s| !s.is_empty()).unwrap_or("a task") }
struct Patient<'a> {
    c: &'a dyn Call,
    step: std::time::Duration,
    wait: std::time::Duration,
    ipc: std::time::Duration,
    heavy: Option<std::time::Duration>,
    save: std::time::Duration,
    cleanup: std::time::Duration,
    total: std::time::Duration,
    deadline: std::time::Instant,
    /// Set once `CMA_COMMIT` lands so post-commit zone refill and `SaveDocument` are not starved
    /// by an almost-expired op deadline (#2422).
    post_commit: std::sync::atomic::AtomicBool,
}
impl Call for Patient<'_> {
    fn call<'b>(&'b self, ty: &'b str, msg: Value) -> Fut<'b> { Box::pin(async move {
        let short = ty.rsplit('.').next().unwrap_or(ty);
        let step_max = if short == "SaveDocument" { self.save } else { self.ipc };
        let step_max = match self.heavy {
            Some(heavy) if super::ipc::is_heavy_command(short) => step_max.max(heavy),
            _ => step_max,
        };
        let after_commit = self.post_commit.load(std::sync::atomic::Ordering::Relaxed)
            && matches!(short, "RefillZones" | "GetItems" | "SaveDocument");
        let grace = if after_commit { std::time::Duration::from_secs(60) }
            else if short == "EndCommit" && msg["action"] == "CMA_DROP" { self.cleanup } else { std::time::Duration::ZERO };
        let hard = self.deadline + grace;
        let busy_until = (std::time::Instant::now() + self.wait).min(hard);
        loop {
            let remaining = hard.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!("kicad_edit timed out after {} before IPC call {short} (BACKPLANE_KEDIT_TOTAL_TIMEOUT_SECS, request not sent)", fmt_dur(self.total + grace)));
            }
            let limit = step_max.min(remaining);
            let res = match tokio::time::timeout(limit, self.c.call(ty, msg.clone())).await {
                Ok(r) => r,
                Err(_) => {
                    let why = if remaining <= step_max { " (BACKPLANE_KEDIT_TOTAL_TIMEOUT_SECS budget reached)" } else { "" };
                    return Err(format!("IPC call {short} timed out after {}{why}", fmt_dur(limit)));
                }
            };
            match res {
                Err(e) if task_busy(&e) && std::time::Instant::now() < busy_until => {
                    let sleep_for = self.step.min(busy_until.saturating_duration_since(std::time::Instant::now()));
                    if !sleep_for.is_zero() { tokio::time::sleep(sleep_for).await; }
                }
                // past the wait: what KiCad is busy with, in words, and to ask again (never KiCad's token and gate text)
                Err(e) if task_busy(&e) => return Err(super::embed::busy_words(busy_task(&e), self.wait)),
                r => return r,
            }
        }
    }) }
    fn saved_board<'b>(&'b self, path: &'b str) -> BoardRead<'b> { self.c.saved_board(path) }
    fn sheet_texts(&self) -> Option<Vec<String>> { self.c.sheet_texts() }
    fn check<'a>(&'a self) -> Fut<'a> { self.c.check() }
    fn check_before<'a>(&'a self) -> Fut<'a> { self.c.check_before() }
    fn nets<'a>(&'a self) -> Fut<'a> { self.c.nets() }
    fn export_netlist<'a>(&'a self, sch_path: &'a str) -> Fut<'a> { self.c.export_netlist(sch_path) }
    fn caps(&self) -> Vec<String> { self.c.caps() }
    fn served(&self) -> Option<&'static str> { self.c.served() }
    fn exists(&self, path: &str) -> Option<bool> { self.c.exists(path) }
    fn routed(&self, path: &str) -> String { self.c.routed(path) }
    fn make_dir(&self, dir: &str) { self.c.make_dir(dir) }
    fn kicad_runtime(&self) -> (String, String) { self.c.kicad_runtime() }
    fn raw_commit_open(&self) -> bool { self.c.raw_commit_open() }
    fn stackup_file<'a>(&'a self, args: Vec<Value>) -> Fut<'a> { self.c.stackup_file(args) }
}
/// A route's net name against a board net: as written, or a root-sheet net without its sheet's "/" ("N1" for "/N1", the name the
/// person and the schematic's label give it).
pub fn net_match(p: &str, n: &str) -> bool { glob(p, n) || (!p.starts_with('/') && n.starts_with('/') && !n[1..].contains('/') && glob(p, &n[1..])) }
/// The object form selects individual restrictions. Preserve the older boolean and
/// flat flags' defaults (tracks, vias and pours blocked unless explicitly allowed).
fn zone_keepout(settings: &mut Map<String, Value>) -> Result<Option<Value>, String> {
    const FLAGS: &[&str] = &["tracks", "vias", "copper", "pads", "footprints"];
    let keepout = settings.remove("keepout");
    let flat = FLAGS.iter().any(|k| settings.contains_key(&format!("keepout_{k}")));
    let mut result = json!({});
    match keepout {
        Some(Value::Object(flags)) => {
            if flat { return Err("use either zone.keepout as an object or flat keepout_* flags".into()) }
            for (key, val) in flags {
                if !FLAGS.contains(&key.as_str()) { return Err(format!("unknown zone.keepout.{key}. Choose from {}", FLAGS.join(", "))) }
                if !val.is_boolean() { return Err(format!("zone.keepout.{key} must be boolean")) }
                result[format!("keepout_{key}")] = val;
            }
        }
        Some(Value::Bool(false)) if flat => return Err("keepout flags conflict with keepout: false".into()),
        None if !flat => return Ok(None),
        Some(Value::Bool(false)) => return Ok(None),
        None | Some(Value::Bool(true)) => for flag in FLAGS {
            let key = format!("keepout_{flag}");
            let value = settings.remove(&key).unwrap_or_else(|| json!(matches!(*flag, "tracks" | "vias" | "copper")));
            if !value.is_boolean() { return Err(format!("zone.{key} must be boolean")) }
            result[key] = value;
        },
        _ => return Err("zone.keepout must be boolean or an object of boolean restrictions".into()),
    }
    Ok(Some(result))
}

// Both preflight and live edits merge raw fields and then index these objects
// for typed zone settings. Reject malformed parents before changing the item.
fn validate_zone_objects(value: &Value, path: &str) -> Result<(), String> {
    if !value.is_object() { return Err(format!("{path} must be an object")) }
    let mut parent = value;
    let mut path = path.to_owned();
    for key in ["copper_settings", "connection", "thermal_spokes"] {
        let Some(child) = parent.get(key) else { break };
        path.push('.');
        path.push_str(key);
        if !child.is_object() { return Err(format!("{path} must be an object")) }
        parent = child;
    }
    Ok(())
}

fn zone_dimension(key: &str, value: &Value) -> Result<f64, String> {
    let n = value.as_f64().ok_or_else(|| format!("zone.{key} must be a number in mm"))?;
    let min = if key == "clearance" { 0.0 } else { 0.000001 };
    if n < min || n * 1e6 > i32::MAX as f64 { return Err(format!("zone.{key} is outside the supported range in mm")) }
    Ok(n)
}
fn zone_layers(v: &Value) -> Result<Vec<String>, String> {
    let ls = v.as_array().filter(|a| !a.is_empty()).ok_or("zone.layers needs at least one copper layer")?;
    ls.iter().map(|l| {
        let layer = layer_enum(l.as_str().ok_or("zone layer must be text")?);
        if matches!(layer.as_str(), "BL_F_Cu" | "BL_B_Cu") || (1..=30).any(|i| layer == format!("BL_In{i}_Cu")) { Ok(layer) }
        else { Err(format!("expected a copper layer, got {l}")) }
    }).collect()
}
fn zone_conn_enum(s: &str) -> Result<&'static str, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "thermal" | "zcs_thermal" => Ok("ZCS_THERMAL"),
        "full" | "solid" | "zcs_full" | "zcs_solid" => Ok("ZCS_FULL"),
        "none" | "zcs_none" => Ok("ZCS_NONE"),
        "pth" | "tht" | "pth_thermal" | "tht_thermal" | "zcs_pth_thermal" | "zcs_tht_thermal" => Ok("ZCS_PTH_THERMAL"),
        "inherited" | "zcs_inherited" => Ok("ZCS_INHERITED"),
        _ => Err(format!("invalid zone pad_connection `{s}`: expected thermal, full, pth_thermal, none, or inherited")),
    }
}
fn zone_conn_name(s: &str) -> &str {
    match s {
        "ZCS_THERMAL" => "thermal",
        "ZCS_FULL" => "full",
        "ZCS_NONE" => "none",
        "ZCS_PTH_THERMAL" => "pth_thermal",
        "ZCS_INHERITED" => "inherited",
        other => other,
    }
}
/// Whether the ops change anything (a call of finds, library reloads, dry-run netlist imports and raw reads alone does not).
pub fn writes(ops: &Value) -> bool {
    ops.as_array().into_iter().flatten().any(|o| match verb(o) {
        "describe" | "find" | "corridor" | "check" | "reload_library" | "lib_inspect" | "lib_search" | "" => false,
        "lib_items" | "lib_item" => false,
        "stackup" => stackup::writes(&o["stackup"]),
        "lib_table" => libtable::is_mutating(&o["lib_table"]),
        "lib_import" => o["lib_import"]["dry_run"].as_bool() != Some(true),
        "import_netlist" => o["import_netlist"]["dry_run"].as_bool() != Some(true),
        "place_board" => o["dry_run"].as_bool() != Some(true),
        "ipc" => !super::ipc::is_read(&full_type(o["ipc"]["type"].as_str().unwrap_or(""))),
        _ => true,
    })
}
/// What a writing call is answered while the person works in this KiCad and the call does not say it has seen that (`person_seen`):
/// the agent asks before working over them, as it does after a `kicad_ipc` read shows `person` (docs/kicad-coedit.md).
pub fn person_first(person: &Value) -> String {
    format!("The person is working in this KiCad right now: {person}. Nothing was changed. If your edit touches those items or their area, ask them first in one short question and carry on with other work; if it does not, send the same call again with person_seen: true.")
}
/// The placed symbol's block in a sheet file (found by its instance's `(reference "R")`) has the property with that text.
pub fn file_prop(texts: &[String], reference: &str, name: &str, value: &str) -> bool {
    let esc = value.replace('\\', "\\\\").replace('"', "\\\"");
    let (want_ref, want) = (format!("(reference \"{reference}\")"), format!("(property \"{name}\" \"{esc}\""));
    texts.iter().any(|t| { let mut from = 0;
        while let Some(k) = t[from..].find(&want_ref) { let at = from + k; from = at + want_ref.len();
            // the symbol block around the instance: from the last top-level "\n\t(symbol" before it to the next one after
            let start = t[..at].rfind("\n\t(symbol").unwrap_or(0); let end = t[at..].find("\n\t(symbol").map_or(t.len(), |e| at + e);
            if t[start..end].contains(&want) { return true } }
        false })
}

/// Summary counts of drawn schematic elements across saved `.kicad_sch` texts, used for deterministic quality linting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchQualityStats {
    pub components: usize,
    pub power_symbols: usize,
    pub labels: usize,
    pub connecting_wires: usize,
    pub stub_wires: usize,
    pub boxes: usize,
}

fn sx_prop<'a>(x: &'a super::sexpr::Sx<'a>, name: &str) -> &'a str {
    x.all("property").find(|p| p.arg(0) == name).map(|p| p.arg(1)).unwrap_or("")
}

fn sx_xy(x: &super::sexpr::Sx<'_>) -> (f64, f64) {
    (x.f(0) as f64, x.f(1) as f64)
}

fn close_pt(a: (f64, f64), b: (f64, f64), tol: f64) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) <= tol
}

/// Counts components, labels, stub vs. connecting wires, and subcircuit boxes from saved `.kicad_sch` sheet texts.
pub fn sch_quality_from_texts(texts: &[String]) -> SchQualityStats {
    use super::sexpr::{forms, parse};
    let mut stats = SchQualityStats::default();
    for t in texts {
        let Some(top_forms) = forms(t.as_bytes()) else { continue };
        let mut stub_anchors: Vec<(f64, f64)> = vec![];
        let mut sheet_wires: Vec<((f64, f64), (f64, f64))> = vec![];
        for raw in top_forms {
            let x = parse(raw);
            match x.name() {
                "symbol" => {
                    let rf = sx_prop(&x, "Reference");
                    if rf.starts_with('#') {
                        stats.power_symbols += 1;
                        stub_anchors.push(sx_xy(x.get("at")));
                    } else if !rf.is_empty() {
                        stats.components += 1;
                    }
                }
                "label" | "global_label" | "hierarchical_label" => {
                    stats.labels += 1;
                    stub_anchors.push(sx_xy(x.get("at")));
                }
                "rectangle" | "sheet" => stats.boxes += 1,
                "polyline" => {
                    let pts: Vec<(f64, f64)> = x.get("pts").all("xy").map(|p| sx_xy(p)).collect();
                    if pts.len() >= 5 || (pts.len() >= 4 && close_pt(pts[0], pts[pts.len() - 1], 0.05)) {
                        stats.boxes += 1;
                    }
                }
                "wire" => {
                    let pts: Vec<(f64, f64)> = x.get("pts").all("xy").map(|p| sx_xy(p)).collect();
                    for seg in pts.windows(2) {
                        sheet_wires.push((seg[0], seg[1]));
                    }
                }
                _ => {}
            }
        }
        for (a, b) in sheet_wires {
            let len = (b.0 - a.0).hypot(b.1 - a.1);
            let near_stub = stub_anchors.iter().any(|s| close_pt(a, *s, 0.05) || close_pt(b, *s, 0.05));
            if len <= 3.0 && near_stub {
                stats.stub_wires += 1;
            } else {
                stats.connecting_wires += 1;
            }
        }
    }
    stats
}

/// Emits actionable warnings when a schematic edit looks like a wall-of-labels dump or lacks subcircuit boxes.
pub fn sch_quality_lint(stats: &SchQualityStats, symbols_added: usize, bulk_pin_stubs: usize, explicit_wires_added: usize) -> Option<Value> {
    let mut warnings = vec![];
    if stats.components >= 3
        && stats.labels >= 6
        && (stats.connecting_wires == 0
            || (stats.connecting_wires < stats.components && stats.labels > stats.connecting_wires * 2))
    {
        warnings.push(format!(
            "Wall-of-labels schematic detected: {} components and {} net labels, but only {} connecting wire(s) ({} short label/power stub wire(s)). Follow KiStack's kicad-schematic skill: wire passives directly to IC pins with `wire`, group decoupling capacitors onto shared rails, and use net labels only for inter-block buses or distant signals.",
            stats.components, stats.labels, stats.connecting_wires, stats.stub_wires
        ));
    } else if stats.components == 0 && symbols_added >= 3 && bulk_pin_stubs >= 6 && explicit_wires_added == 0 {
        warnings.push(format!(
            "Bulk pin-label dump detected: added {symbols_added} symbols with {bulk_pin_stubs} pin stubs via `pins: {{...}}` and 0 explicit `wire` entries. Follow KiStack's kicad-schematic skill: wire passives directly to IC pins with `wire`, group decoupling capacitors, and reserve `pins` / labels for power rails or inter-block connections."
        ));
    }
    if stats.components >= 4 && stats.boxes == 0 {
        warnings.push(format!(
            "No subcircuit boxes detected across {} components. Follow KiStack's kicad-schematic skill: group each subcircuit inside a colored KiCad rectangle with a brief, bold title.",
            stats.components
        ));
    }
    if warnings.is_empty() {
        return None;
    }
    Some(json!({
        "warnings": warnings,
        "stats": {
            "components": stats.components,
            "connecting_wires": stats.connecting_wires,
            "stub_wires": stats.stub_wires,
            "labels": stats.labels,
            "boxes": stats.boxes,
        },
        "next": "Follow KiStack's kicad-schematic skill before moving on: wire passives directly to IC pins, group decoupling caps, box and label subcircuits, color related nets, run ERC, and visually inspect rendered PNGs (call viewer_render to inspect rendered PNGs, and viewer_show for the user)."
    }))
}

/// Merge wall-of-labels quality lint and deterministic schematic geometry/text-overlap findings into `schematic_lint`.
fn merge_schematic_lint(quality: Option<Value>, stats: Option<&SchQualityStats>, geom: Option<&super::schlint::Report>) -> Option<Value> {
    let geom_active = geom.filter(|g| !g.is_empty());
    let Some(g) = geom_active else {
        return quality;
    };

    let mut warnings: Vec<String> = quality
        .as_ref()
        .and_then(|q| q["warnings"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    warnings.extend(g.warning_lines(super::schlint::MAX_FINDINGS));

    let mut out = Map::new();
    out.insert("warnings".into(), json!(warnings));
    if let Some(s) = stats {
        out.insert(
            "stats".into(),
            json!({
                "components": s.components,
                "connecting_wires": s.connecting_wires,
                "stub_wires": s.stub_wires,
                "labels": s.labels,
                "boxes": s.boxes,
            }),
        );
    }
    if let Some(gj) = g.to_json(super::schlint::MAX_FINDINGS) {
        out.insert("geometry".into(), gj);
    }
    out.insert(
        "next".into(),
        json!("Follow KiStack's kicad-schematic skill: resolve all schematic overlap, text/label collision, wire-through-symbol, and out-of-bounds warnings reported above before proceeding to PCB layout, then run ERC and visually inspect rendered PNGs (viewer_render / viewer_show)."),
    );
    Some(Value::Object(out))
}

/// A check report's findings as one line each: DRC violations, unconnected items and parity, or ERC violations of every sheet.
pub fn findings(report: &Value) -> Vec<String> {
    let line = |kind: &str, v: &Value| { let items: Vec<String> = v["items"].as_array().into_iter().flatten().map(|i| i["description"].as_str().unwrap_or("").chars().take(70).collect()).collect();
        let at = &v["items"][0]["pos"]; let ty = if kind.is_empty() { v["type"].as_str().unwrap_or("") } else { kind };
        format!("{ty}: {}{}", items.join(" / "), if at.is_object() { format!(" @{},{}", at["x"], at["y"]) } else { String::new() }) };
    let mut out = vec![];
    for v in report["violations"].as_array().into_iter().flatten() { out.push(line("", v)) }
    for v in report["unconnected_items"].as_array().into_iter().flatten() { out.push(line("unconnected", v)) }
    for v in report["schematic_parity"].as_array().into_iter().flatten() { out.push(line("", v)) }
    for s in report["sheets"].as_array().into_iter().flatten() { for v in s["violations"].as_array().into_iter().flatten() { out.push(line("", v)) } }
    out
}
/// A finding without what a refill or a save changes in its words (a track's length, the place): what makes two findings the same one.
fn finding_key(f: &str) -> String {
    let mut k = f.split(" @").next().unwrap_or(f).to_string();
    while let Some(i) = k.find(", length ") { let e = k[i..].find(" mm").map_or(k.len(), |e| i + e + 3); k.replace_range(i..e, "") }
    // (the two items of a finding come in either order)
    match k.split_once(": ") { Some((ty, items)) => { let mut v: Vec<&str> = items.split(" / ").collect(); v.sort(); format!("{ty}: {}", v.join(" / ")) } None => k }
}
#[cfg(test)] pub fn finding_key_pub(f: &str) -> String { finding_key(f) }
/// Drop the library-check findings from a kicad-cli JSON report (`findings::library_rule`): the same population a
/// background check keeps, so a delta against one compares like with like. The other arrays and the wording stay as they are.
fn library_free(report: &mut Value, src: &str) {
    let keep = |v: &Value| !super::findings::library_rule(src, v["type"].as_str().unwrap_or(""));
    let arr = |a: &mut Vec<Value>| a.retain(keep);
    if let Some(a) = report["violations"].as_array_mut() { arr(a) }
    if let Some(a) = report["unconnected_items"].as_array_mut() { arr(a) }
    if let Some(a) = report["schematic_parity"].as_array_mut() { arr(a) }
    if let Some(ss) = report["sheets"].as_array_mut() { for s in ss { if let Some(a) = s["violations"].as_array_mut() { arr(a) } } }
}
/// What an edit changed in KiCad's check: the findings that are new (12 at most, then their count), how many went away and how many are left.
/// `touched` (nets and references the edit worked on; empty: everything) keeps a finding on something else out of `new`: a refill or the first
/// save of a file moves findings about on a large board (a pour's island elsewhere, a library warning), and those are `elsewhere`: their count and the first three.
pub fn check_delta(before: &Value, after: &Value, touched: &[String]) -> Value {
    // what was there, as a count per key: each finding now takes one of its key's (the same multiset match as a linear search, in O(n))
    let mut was: std::collections::HashMap<String, usize> = std::collections::HashMap::new(); let mut was_total = 0usize;
    for f in findings(before) { *was.entry(finding_key(&f)).or_insert(0) += 1; was_total += 1 }
    let now = findings(after); let left = now.len(); let (mut new, mut elsewhere) = (vec![], vec![]);
    let on = |f: &str| touched.is_empty() || touched.iter().any(|t| f.contains(&format!("[{t}]")) || f.split(|c: char| !(c.is_alphanumeric() || c == '#' || c == '_')).any(|w| w == t));
    for f in now { match was.get_mut(&finding_key(&f)).filter(|c| **c > 0) { Some(c) => { *c -= 1; was_total -= 1 } None if on(&f) => new.push(f), None => elsewhere.push(f) } }
    let by = if after["sheets"].is_array() { "KiCad's ERC of the saved schematic" } else { "KiCad's DRC of the saved board, schematic parity included" };
    let mut o = json!({"by": by, "new": new.iter().take(12).collect::<Vec<_>>(), "left": left});
    if new.len() > 12 { o["more"] = json!(new.len() - 12) }
    if !elsewhere.is_empty() { o["elsewhere"] = json!({"count": elsewhere.len(), "first": elsewhere.iter().take(3).collect::<Vec<_>>(), "note": "on items this edit did not work on: a refill or the file's first save moves such findings about; they are this edit's only if its copper cut a pour there"}) }
    if was_total > 0 { o["gone"] = json!(was_total) }
    o
}

// ---- units and names -------------------------------------------------------------------------------------------------------

fn nm_of(v: &Value) -> f64 { match v { Value::String(s) => s.parse().unwrap_or(0.0), Value::Number(n) => n.as_f64().unwrap_or(0.0), _ => 0.0 } }
/// KiCad's nanometres (a string or a number, absent for 0) as millimetres, at most six decimals.
pub fn mm(v: &Value) -> f64 { (nm_of(v) / 1e6 * 1e6).round() / 1e6 }
pub fn nm(mm: f64) -> Value { json!(((mm * 1e6).round() as i64).to_string()) }
fn xy(v: &Value) -> Value { json!([mm(&v["x_nm"]), mm(&v["y_nm"])]) }
fn to_xy(x: f64, y: f64) -> Value { json!({"x_nm": nm(x), "y_nm": nm(y)}) }
fn pair(v: &Value) -> Option<(f64, f64)> { let a = v.as_array()?; Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)) }
fn point(v: &Value, what: &str) -> Result<Value, String> { pair(v).map(|(x, y)| to_xy(x, y)).ok_or(format!("{what} is [x, y] in mm")) }
/// "BL_F_Cu" <-> "F.Cu".
pub fn layer_name(l: &str) -> String { l.strip_prefix("BL_").unwrap_or(l).replace('_', ".") }
pub fn layer_enum(l: &str) -> String { if l.starts_with("BL_") { l.into() } else { format!("BL_{}", l.replace('.', "_")) } }
fn text3(v: &Value) -> &str { v["text"]["text"]["text"].as_str().unwrap_or("") } // a board Field
fn text2(v: &Value) -> &str { v["text"]["text"].as_str().unwrap_or("") } // a schematic field, a label
fn lib_id(v: &Value) -> String { format!("{}:{}", v["library_nickname"].as_str().unwrap_or(""), v["entry_name"].as_str().unwrap_or("")) }
fn sso(v: &Value) -> i64 { v.as_str().and_then(|s| s.strip_prefix("SSO_")).and_then(|s| s.parse().ok()).unwrap_or(0) }

/// `*` and `?` in a selector's text.
pub fn glob(pat: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, usize::MAX, 0);
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) { i += 1; j += 1 }
        else if i < p.len() && p[i] == '*' { star = i; mark = j; i += 1 }
        else if star != usize::MAX { i = star + 1; mark += 1; j = mark }
        else { return false }
    }
    while i < p.len() && p[i] == '*' { i += 1 }
    i == p.len()
}

// ---- kinds -----------------------------------------------------------------------------------------------------------------

/// What a selector's `kind` reads: (KiCad object types, board or schematic).
pub fn kind_types(kind: &str) -> Option<(&'static [&'static str], bool)> {
    Some(match kind {
        "footprint" | "pad" => (&["KOT_PCB_FOOTPRINT"], true), "track" => (&["KOT_PCB_TRACE"], true), "arc" => (&["KOT_PCB_ARC"], true),
        "via" => (&["KOT_PCB_VIA"], true), "zone" => (&["KOT_PCB_ZONE"], true), "text" => (&["KOT_PCB_TEXT"], true), "shape" => (&["KOT_PCB_SHAPE"], true),
        "symbol" => (&["KOT_SCH_SYMBOL"], false), "wire" => (&["KOT_SCH_LINE"], false), "label" => (&["KOT_SCH_LABEL", "KOT_SCH_GLOBAL_LABEL", "KOT_SCH_HIER_LABEL"], false),
        "junction" => (&["KOT_SCH_JUNCTION"], false), "no_connect" => (&["KOT_SCH_NO_CONNECT"], false), "sheet" => (&["KOT_SCH_SHEET"], false),
        _ => return None,
    })
}
fn kind_types_for(kind: &str, board: bool) -> Option<(&'static [&'static str], bool)> {
    if kind == "text" && !board { Some((&["KOT_SCH_TEXT"], false)) } else { kind_types(kind) }
}
pub const KINDS: &str = "board: footprint, pad, track, arc, via, zone, text, shape, net; schematic: symbol, wire, label, text, junction, no_connect, sheet";

fn fields_of(kind: &str, raw: &Value) -> Value {
    let mut m = Map::new();
    if kind == "footprint" { for f in raw["definition"]["items"].as_array().into_iter().flatten().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Field"))) { if !text3(f).is_empty() { m.insert(f["name"].as_str().unwrap_or("").into(), json!(text3(f))); } } }
    else { for f in raw["user_fields"].as_array().into_iter().flatten().chain([&raw["footprint_field"]]) { if !text2(f).is_empty() { m.insert(f["name"].as_str().unwrap_or("Footprint").into(), json!(text2(f))); } } }
    Value::Object(m)
}
/// The short row of one raw item: what an agent reads, and (the same keys) what `set` writes.
pub fn row(kind: &str, raw: &Value, with_fields: bool) -> Value {
    let id = raw["id"]["value"].as_str().unwrap_or("");
    let mut r = match kind {
        "shape" | "text" => graphics::row(kind, raw),
        "footprint" => json!({"id": id, "ref": text3(&raw["reference_field"]), "value": text3(&raw["value_field"]), "at": xy(&raw["position"]), "rot": raw["orientation"]["value_degrees"].as_f64().unwrap_or(0.0), "layer": layer_name(raw["layer"].as_str().unwrap_or(""))}),
        "track" | "arc" => json!({"id": id, "from": xy(&raw["start"]), "to": xy(&raw["end"]), "width": mm(&raw["width"]["value_nm"]), "layer": layer_name(raw["layer"].as_str().unwrap_or("")), "net": raw["net"]["name"].as_str().unwrap_or("")}),
        "via" => json!({"id": id, "at": xy(&raw["position"]), "size": mm(&raw["pad_stack"]["copper_layers"][0]["size"]["x_nm"]), "drill": mm(&raw["pad_stack"]["drill"]["diameter"]["x_nm"]), "net": raw["net"]["name"].as_str().unwrap_or("")}),
        "zone" => {
            let mut z = json!({"id": id, "name": raw["name"].as_str().unwrap_or(""), "net": raw["copper_settings"]["net"]["name"].as_str().unwrap_or(""), "layers": raw["layers"].as_array().into_iter().flatten().map(|l| layer_name(l.as_str().unwrap_or(""))).collect::<Vec<_>>(),
                "priority": raw["priority"].as_u64().unwrap_or(0), "clearance": mm(&raw["copper_settings"]["clearance"]["value_nm"]), "min_width": mm(&raw["copper_settings"]["min_thickness"]["value_nm"]),
                "corners": raw["outline"]["polygons"][0]["outline"]["nodes"].as_array().map_or(0, |n| n.len()), "type": raw["type"].as_str().unwrap_or("")});
            if raw["copper_settings"]["connection"].is_object() {
                let conn = &raw["copper_settings"]["connection"];
                z["pad_connection"] = json!(zone_conn_name(conn["zone_connection"].as_str().unwrap_or("")));
                z["thermal_gap"] = json!(mm(&conn["thermal_spokes"]["gap"]["value_nm"]));
                z["thermal_bridge_width"] = json!(mm(&conn["thermal_spokes"]["width"]["value_nm"]));
            }
            z
        }
        "symbol" => json!({"id": id, "ref": text2(&raw["reference_field"]), "value": text2(&raw["value_field"]), "at": xy(&raw["position"]), "rot": sso(&raw["transform"]["orientation"]), "lib": lib_id(if raw["lib_id"].is_object() { &raw["lib_id"] } else { &raw["definition"]["id"] }),
            "unit": raw["unit"]["unit"].as_u64().unwrap_or(1), "sheet": raw["path"]["path_human_readable"].as_str().unwrap_or("/")}),
        "wire" => json!({"id": id, "from": xy(&raw["start"]), "to": xy(&raw["end"]), "type": raw["type"].as_str().unwrap_or("")}),
        "label" => json!({"id": id, "text": text2(raw), "at": xy(&raw["position"]), "type": raw["@type"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("")}),
        // a sheet symbol: its sheet's name and file, its box, and where each of its pins is (what a wire in the sheet above joins)
        "sheet" => json!({"id": id, "name": text2(&raw["name_field"]), "file": text2(&raw["filename_field"]), "at": xy(&raw["position"]), "size": xy(&raw["size"]), "page": raw["page_number"].as_str().unwrap_or(""),
            "pins": raw["pins"].as_array().into_iter().flatten().map(|p| (text2(p).to_string(), xy(&p["position"]))).collect::<Map<String, Value>>(), "sheet": raw["path"]["path_human_readable"].as_str().unwrap_or("/")}),
        "junction" | "no_connect" => json!({"id": id, "at": xy(&raw["position"])}),
        _ => return raw.clone(),
    };
    if matches!(kind, "footprint" | "symbol") {
        attrs::enrich_item_attrs(kind, raw, &mut r);
        if with_fields {
            r["fields"] = fields_of(kind, raw);
            if kind == "footprint" && raw["definition"]["id"]["entry_name"].is_string() {
                r["lib"] = json!(lib_id(&raw["definition"]["id"]));
            }
        }
    }
    r
}
/// A footprint's pads as rows: where a track may land.
pub fn pad_rows(fp: &Value) -> Vec<Value> {
    let r = text3(&fp["reference_field"]);
    fp["definition"]["items"].as_array().into_iter().flatten().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Pad")))
        .map(|p| { let st = &p["pad_stack"]; let c = &st["copper_layers"][0];
            let layer = if p["type"] == "PT_PTH" { "*.Cu".to_string() } else { st["layers"].as_array().into_iter().flatten().filter_map(|l| l.as_str()).find(|l| l.ends_with("_Cu")).map(layer_name).unwrap_or_default() };
            let mut row = json!({"id": p["id"]["value"].as_str().unwrap_or(""), "ref": r, "pad": p["number"].as_str().unwrap_or(""), "net": p["net"]["name"].as_str().unwrap_or(""), "at": xy(&p["position"]), "pin": p["symbol_pin"]["name"].as_str().unwrap_or("")});
            // its copper: size, turn and side (what a hand-placed track must clear), so the board file is not read for them
            if c["size"].is_object() { row["size"] = json!([mm(&c["size"]["x_nm"]), mm(&c["size"]["y_nm"])]); row["rot"] = json!(st["angle"]["value_degrees"].as_f64().unwrap_or(0.0)); row["layer"] = json!(layer) }
            attrs::enrich_pad_row(p, &mut row);
            row }).collect()
}

fn close(a: f64, b: f64) -> bool { (a - b).abs() < 1e-6 }
/// A wanted value against a row's: text with `*`/`?`; a list against one value is any-of, against a list (a place, layers) is that list;
/// one value against a list is "has it".
fn same(want: &Value, got: &Value) -> bool {
    match (want, got) {
        (Value::Array(w), Value::Array(g)) => w.len() == g.len() && w.iter().zip(g).all(|(x, y)| same(x, y)),
        (Value::Array(w), _) => w.iter().any(|x| same(x, got)),
        (_, Value::Array(g)) => g.iter().any(|y| same(want, y)),
        (Value::String(w), Value::String(g)) => glob(w, g),
        (Value::Number(w), Value::Number(g)) => close(w.as_f64().unwrap_or(0.0), g.as_f64().unwrap_or(1.0)),
        _ => want == got,
    }
}
/// Whether a row passes a selector: every key but `kind`, `fields`, `raw`, `limit` and `sheet` must match the row's (text with `*`/`?`,
/// a list for any-of, `near: [x, y, r]` for a place); a key the row lacks does not match.
pub fn matches(sel: &Value, row: &Value) -> bool {
    let Some(o) = sel.as_object() else { return true };
    o.iter().all(|(k, want)| match k.as_str() {
        "kind" | "fields" | "raw" | "limit" => true,
        "sheet" => row.get("sheet").map_or(true, |s| same(want, s) || want.as_str().is_some_and(|w| s.as_str().is_some_and(|s| s.trim_matches('/') == w.trim_matches('/')))),
        "near" => { let (Some((x, y)), r) = (pair(want), want[2].as_f64().unwrap_or(0.5)) else { return false };
            if row.get("shape_type").is_some() { return graphics::near(row, x, y, r) }
            // a track or wire is near along its whole length, anything else at its place
            match (pair(&row["from"]), pair(&row["to"])) {
                (Some((ax, ay)), Some((bx, by))) => { let (dx, dy) = (bx - ax, by - ay); let l2 = dx * dx + dy * dy; let t = if l2 == 0.0 { 0.0 } else { (((x - ax) * dx + (y - ay) * dy) / l2).clamp(0.0, 1.0) };
                    ((ax + t * dx - x).powi(2) + (ay + t * dy - y).powi(2)).sqrt() <= r + 1e-9 }
                _ => pair(&row["at"]).is_some_and(|(a, b)| ((a - x).powi(2) + (b - y).powi(2)).sqrt() <= r + 1e-9),
            } }
        "id" => same(want, &row["id"]),
        "layer" if want.as_str().is_some_and(|l| l.starts_with("BL_")) => same(&json!(layer_name(want.as_str().unwrap())), &row["layer"]),
        _ => match row.get(k) {
            Some(got) => same(want, got),
            None => attrs::default_attr_value(row, k).is_some_and(|d| same(want, &json!(d))),
        },
    })
}

// ---- writing ---------------------------------------------------------------------------------------------------------------

fn board_field(name: &str, text: &str, fp: &Value) -> Value {
    let back = fp["layer"].as_str() == Some("BL_B_Cu");
    json!({"@type": format!("{BT}Field"), "name": name, "text": {"layer": if back { "BL_B_Fab" } else { "BL_F_Fab" }, "text": {"text": text, "position": fp["position"].clone(),
        "attributes": {"visible": false, "mirrored": back, "keep_upright": true, "size": {"x_nm": "1000000", "y_nm": "1000000"}, "stroke_width": {"value_nm": "150000"}}}}})
}
fn sch_field(name: &str, text: &str, sym: &Value) -> Value {
    json!({"name": name, "visible": false, "text": {"text": text, "position": sym["position"].clone(), "attributes": {"visible": false, "size": {"x_nm": "1270000", "y_nm": "1270000"}}}})
}
/// A symbol's field by its name: Footprint, Datasheet and Description are KiCad's own fields of a symbol, the rest its user fields.
/// (A Footprint sent as a user field is not written: KiCad answers OK and the file does not have it.)
pub fn sym_field(raw: &mut Value, name: &str, t: &str) {
    let own = match name { "Footprint" => "footprint_field", "Datasheet" => "datasheet_field", "Description" => "description_field", _ => "" };
    if !own.is_empty() {
        if !raw[own].is_object() { raw[own] = json!({"name": name, "text": {"position": raw["position"].clone(), "attributes": {"visible": false, "size": {"x_nm": "1270000", "y_nm": "1270000"}}}}) }
        raw[own]["text"]["text"] = json!(t); return
    }
    let new = sch_field(name, t, raw);
    if !raw["user_fields"].is_array() { raw["user_fields"] = json!([]) }
    let fs = raw["user_fields"].as_array_mut().unwrap();
    match fs.iter_mut().find(|f| f["name"] == json!(name)) { Some(f) => f["text"]["text"] = json!(t), None => fs.push(new) }
}
/// A symbol's `mirror` ("x": top and bottom swapped, "y": left and right) as KiCad's transform's (mirror_x, mirror_y).
pub fn sym_mirror(v: &Value) -> Result<(bool, bool), String> {
    match v["mirror"].as_str() { _ if v["mirror"].is_null() => Ok((false, false)), Some("") => Ok((false, false)), Some("x") => Ok((true, false)), Some("y") => Ok((false, true)), _ => Err(format!("symbol.mirror is \"x\" or \"y\", not {}", v["mirror"])) }
}
/// A placed symbol's pins: (number, name, where a wire joins it, the direction away from the body), in the sheet's millimetres.
pub fn sym_pins(raw: &Value) -> Vec<(String, String, (f64, f64), (f64, f64))> {
    let (px, py) = (mm(&raw["position"]["x_nm"]), mm(&raw["position"]["y_nm"])); let (sn, cs) = (sso(&raw["transform"]["orientation"]) as f64).to_radians().sin_cos();
    let unit = raw["unit"]["unit"].as_u64().unwrap_or(1); let r3 = |v: f64| (v * 1e4).round() / 1e4;
    // KiCad mirrors the library drawing first, then turns it (SCH_SYMBOL::SetOrientation: the mirror is the incremental transform)
    let (mx, my) = (raw["transform"]["mirror_x"].as_bool() == Some(true), raw["transform"]["mirror_y"].as_bool() == Some(true));
    let turn = |x: f64, y: f64| { let (x, y) = (if my { -x } else { x }, if mx { -y } else { y }); (x * cs + y * sn, -x * sn + y * cs) };
    raw["definition"]["items"].as_array().into_iter().flatten().filter(|i| i["item"]["@type"].as_str().is_some_and(|t| t.ends_with(".SchematicPin")) && matches!(i["unit"]["unit"].as_u64(), None | Some(0)) | (i["unit"]["unit"].as_u64() == Some(unit))).map(|i| { let p = &i["item"];
        let (x, y) = turn(mm(&p["position"]["x_nm"]), mm(&p["position"]["y_nm"]));
        let o = match p["orientation"].as_str().unwrap_or("") { "SPO_UP" => (0.0, 1.0), "SPO_DOWN" => (0.0, -1.0), "SPO_LEFT" => (1.0, 0.0), _ => (-1.0, 0.0) }; let (ox, oy) = turn(o.0, o.1);
        (p["number"].as_str().unwrap_or("").to_string(), p["name"].as_str().unwrap_or("").to_string(), (r3(px + x), r3(py + y)), (ox.round(), oy.round())) }).collect()
}
/// A symbol KiCad placed from its library with neither a pin nor anything drawn: its definition holds fields alone (or nothing). A power
/// symbol (pins only), a logo or mechanical symbol (a body only), one that extends another (KiCad answers it flattened) and a unit of a
/// multi-unit part all have one or the other. This is what KiCad's HTTP library gave in the headless KiCad before bp.13.2 when the symbol
/// its part names (symbolIdStr, `Device:R`) had not loaded (#1192); from bp.13.2 it loads that library, and a part whose symbol cannot be had
/// is KiCad's "not found" error. A placement answered with no definition at all is not judged (false).
/// Items come wrapped ({item, unit, body_style}) as KiCad answers them; a bare item is read too.
pub fn hollow(raw: &Value) -> bool {
    let d = &raw["definition"]; if !d.is_object() { return false }
    !d["items"].as_array().into_iter().flatten().any(|i| { let it = if i["item"].is_object() { &i["item"] } else { i }; it["@type"].as_str().is_some_and(|t| !t.ends_with(".SchematicField")) })
}
/// The names of the fields an empty template has (what KiCad did give).
fn fields_named(t: &Value) -> String {
    let d = &t["definition"]; let mut n: Vec<String> = d["items"].as_array().into_iter().flatten().filter_map(|i| { let it = if i["item"].is_object() { &i["item"] } else { i }; it["name"].as_str().map(str::to_string) }).collect();
    for k in ["reference_field", "value_field", "footprint_field", "datasheet_field", "description_field"] { if let Some(x) = d[k]["name"].as_str() { if !n.iter().any(|y| y == x) { n.push(x.into()) } } }
    if n.is_empty() { "none".into() } else { n.join(", ") }
}
/// What an agent is told of an empty template: why, and what does work. Only a KiCad older than bp.13.2 (the pin from then on) gives one for an
/// HTTP library part; that one keeps the part so for its session, so placing the source symbol first does not mend it.
pub const HOLLOW: &str = "Nothing was placed from it. KiCad gives a symbol of fields alone when its library could not give the symbol's body: for an HTTP library part that is a KiCad older than Backplane KiCad 10.99.0-bp.13.2, which built the part before its source symbol (its symbolIdStr, such as Device:R) had loaded and keeps it so for the rest of its session; bp.13.2 and later place the part whole. What works on such a KiCad: place the source symbol itself (add {symbol: {lib: \"Device:R\", ref, at, value, footprint, fields}}) with the part's fields. A symbol that is fields alone on purpose is placed with allow_empty: true.";
/// A raw SchematicSymbolInstance to add that names its library symbol (`definition.id`) and brings no body of its own: KiCad makes one from
/// that id with the value and footprint alone, so it is placed from its library first, as a `symbol` entry is.
fn raw_by_lib(it: &Value) -> bool {
    it["@type"].as_str().is_some_and(|t| t.ends_with(".SchematicSymbolInstance")) && it["definition"]["id"]["entry_name"].is_string() && it["definition"]["items"].as_array().map_or(true, |a| a.is_empty())
}
/// A footprint's fields go with it when it moves or turns: KiCad takes each field's place as the update sends it, an absolute board
/// place, so a field sent where it was stays behind (report 09). Each turns about the old anchor and goes with it, p' = to + R(dθ)(p - from),
/// R turning as KiCad does on its y-down board (as pads turn, `kroute::Shape::moved`). Its text angle is left as KiCad gives it.
pub fn carry_fields(raw: &mut Value, to: (f64, f64), rot: f64) {
    let (fx, fy) = (nm_of(&raw["position"]["x_nm"]), nm_of(&raw["position"]["y_nm"]));
    let (s, c) = (rot - raw["orientation"]["value_degrees"].as_f64().unwrap_or(0.0)).to_radians().sin_cos();
    let (s, c) = (if s.abs() < 1e-12 { 0.0 } else { s }, if c.abs() < 1e-12 { 0.0 } else { c });
    let m = |f: &mut Value| { let p = &f["text"]["text"]["position"]; if !p.is_object() { return }
        let (x, y) = (nm_of(&p["x_nm"]) - fx, nm_of(&p["y_nm"]) - fy);
        f["text"]["text"]["position"] = json!({"x_nm": ((to.0 * 1e6 + x * c + y * s).round() as i64).to_string(), "y_nm": ((to.1 * 1e6 - x * s + y * c).round() as i64).to_string()}) };
    let own: Vec<String> = raw.as_object().into_iter().flat_map(|o| o.keys()).filter(|k| k.ends_with("_field")).cloned().collect();
    for k in own { m(&mut raw[k.as_str()]) }
    for f in raw["definition"]["items"].as_array_mut().into_iter().flatten().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Field"))) { m(f) }
}
/// Apply a row's keys to the raw item (`set`). Says whether a footprint's body (its `definition`) changed, so the update may leave it out.
pub fn apply(kind: &str, raw: &mut Value, with: &Value) -> Result<bool, String> {
    if matches!(kind, "shape" | "text") { graphics::apply(kind, raw, with)?; return Ok(false) }
    let Some(o) = with.as_object() else { return Err("with is an object of row keys".into()) };
    if kind == "zone" {
        validate_zone_objects(raw, "zone")?;
        if let Some(patch) = o.get("raw") { validate_zone_objects(patch, "zone.raw")? }
        for group in [&["thermal_bridge_width", "thermal_spoke_width", "thermal_width"][..],
            &["pad_connection", "connection", "zone_connection"], &["min_width", "min_thickness"]] {
            if group.iter().filter(|k| o.contains_key(**k)).count() > 1 {
                return Err(format!("give only one zone setting from {}", group.join(", ")));
            }
        }
    }
    let mut body = false;
    // a footprint moved or turned: its fields first, about the old place, then the place itself (so a field added below is at the new one)
    if kind == "footprint" && (o.contains_key("at") || o.contains_key("rot")) {
        let to = match o.get("at") { Some(v) => pair(v).ok_or("at is [x, y] in mm")?, None => (mm(&raw["position"]["x_nm"]), mm(&raw["position"]["y_nm"])) };
        let rot = match o.get("rot") { Some(v) => v.as_f64().ok_or("rot is a number (mm or degrees)")?, None => raw["orientation"]["value_degrees"].as_f64().unwrap_or(0.0) };
        carry_fields(raw, to, rot); raw["position"] = to_xy(to.0, to.1); raw["orientation"] = json!({"value_degrees": rot});
    }
    for (k, v) in o {
        let s = || v.as_str().map(str::to_string).ok_or(format!("{k} is text"));
        let n = || v.as_f64().ok_or(format!("{k} is a number (mm or degrees)"));
        match (kind, k.as_str()) {
            (_, "raw") => merge(raw, v),
            ("footprint", "ref") => raw["reference_field"]["text"]["text"]["text"] = json!(s()?),
            ("footprint", "value") => raw["value_field"]["text"]["text"]["text"] = json!(s()?),
            ("symbol", "at") => { let to = pair(v).ok_or("at is [x, y] in mm")?; let (dx, dy) = (to.0 - mm(&raw["position"]["x_nm"]), to.1 - mm(&raw["position"]["y_nm"]));
                // its texts go with it: each field has its own place on the sheet
                let shift = |f: &mut Value| if f["text"]["position"].is_object() { let p = &f["text"]["position"]; f["text"]["position"] = to_xy(mm(&p["x_nm"]) + dx, mm(&p["y_nm"]) + dy) };
                for k in ["reference_field", "value_field", "footprint_field", "datasheet_field", "description_field"] { shift(&mut raw[k]) }
                for f in raw["user_fields"].as_array_mut().into_iter().flatten() { shift(f) }
                raw["position"] = to_xy(to.0, to.1) }
            ("footprint" | "via" | "label" | "junction" | "no_connect", "at") => raw["position"] = point(v, "at")?,
            ("footprint", "rot") => raw["orientation"] = json!({"value_degrees": n()?}),
            ("footprint", "locked") => raw["locked"] = json!(if v.as_bool().unwrap_or(false) { "LS_LOCKED" } else { "LS_UNLOCKED" }),
            ("footprint", "fields") => { body = true;
                for (name, t) in v.as_object().ok_or("fields is {name: text}")? {
                    let t = t.as_str().ok_or("a field's value is text")?; let new = board_field(name, t, raw);
                    let items = raw["definition"]["items"].as_array_mut().ok_or("the footprint has no body")?;
                    match items.iter_mut().find(|i| i["@type"].as_str().is_some_and(|x| x.ends_with(".Field")) && i["name"] == json!(name)) { Some(f) => f["text"]["text"]["text"] = json!(t), None => items.push(new) }
                } }
            ("track" | "arc" | "wire", "from") => raw["start"] = point(v, "from")?,
            ("track" | "arc" | "wire", "to") => raw["end"] = point(v, "to")?,
            ("track" | "arc", "width") => raw["width"] = json!({"value_nm": nm(n()?)}),
            ("track" | "arc", "layer") => raw["layer"] = json!(layer_enum(&s()?)),
            ("track" | "arc" | "via", "net") => raw["net"] = json!({"name": s()?}),
            ("via", "size") => { let d = to_xy(n()?, n()?); for l in raw["pad_stack"]["copper_layers"].as_array_mut().into_iter().flatten() { l["size"] = d.clone() } }
            ("via", "drill") => raw["pad_stack"]["drill"]["diameter"] = to_xy(n()?, n()?),
            ("zone", "name") => raw["name"] = json!(s()?),
            ("zone", key) if raw["type"] == "ZT_RULE_AREA" && !matches!(key, "layers" | "priority") => return Err(format!("a keepout cannot have {key}")),
            ("zone", "net") => raw["copper_settings"]["net"] = json!({"name": s()?}),
            ("zone", "priority") => raw["priority"] = json!(v.as_u64().filter(|p| *p <= u32::MAX as u64).ok_or("zone.priority must be an unsigned integer")?),
            ("zone", "clearance") => raw["copper_settings"]["clearance"] = json!({"value_nm": nm(zone_dimension(k, v)?)}),
            ("zone", "min_width" | "min_thickness") => raw["copper_settings"]["min_thickness"] = json!({"value_nm": nm(zone_dimension(k, v)?)}),
            ("zone", "pad_connection" | "connection" | "zone_connection") => raw["copper_settings"]["connection"]["zone_connection"] = json!(zone_conn_enum(&s()?)?),
            ("zone", "thermal_gap") => raw["copper_settings"]["connection"]["thermal_spokes"]["gap"] = json!({"value_nm": nm(zone_dimension(k, v)?)}),
            ("zone", "thermal_bridge_width" | "thermal_spoke_width" | "thermal_width") => raw["copper_settings"]["connection"]["thermal_spokes"]["width"] = json!({"value_nm": nm(zone_dimension(k, v)?)}),
            ("zone", "thermal_angle") => return Err("KiCad does not apply thermal_angle to zones".into()),
            ("zone", "layers") => raw["layers"] = json!(zone_layers(v)?),
            ("symbol", "ref") => raw["reference_field"]["text"]["text"] = json!(s()?),
            ("symbol", "value") => raw["value_field"]["text"]["text"] = json!(s()?),
            ("symbol", "rot") => raw["transform"]["orientation"] = json!(format!("SSO_{}", n()? as i64)),
            ("symbol", "fields") => for (name, t) in v.as_object().ok_or("fields is {name: text}")? { sym_field(raw, name, t.as_str().ok_or("a field's value is text")?) },
            ("symbol", "footprint") => sym_field(raw, "Footprint", &s()?),
            ("label", "text") => raw["text"]["text"] = json!(s()?),
            _ if attrs::apply_item_attr(kind, raw, k, v)? => {}
            _ => return Err(format!("{kind} has no settable `{k}` (its row's keys, or raw: {{...}} merged into KiCad's own item)")),
        }
    }
    Ok(body)
}
/// Deep merge: objects by key, everything else replaced.
pub fn merge(into: &mut Value, from: &Value) {
    match (into.as_object_mut(), from.as_object()) {
        (Some(a), Some(b)) => for (k, v) in b { merge(a.entry(k.clone()).or_insert(Value::Null), v) },
        _ => *into = from.clone(),
    }
}
/// Whether KiCad fills this zone: a copper pour or a teardrop (never a rule area, a keepout, nor a graphical zone).
fn fillable(z: &Value) -> bool { matches!(z["type"].as_str().unwrap_or(""), "ZT_COPPER" | "ZT_TEARDROP") }
/// KiCad applies edge clearance to both Edge.Cuts and Margin on every copper layer.
fn pour_layer(layer: &Value) -> bool {
    layer.as_str().is_some_and(|l| l.ends_with("_Cu") || matches!(l, "BL_Edge_Cuts" | "BL_Margin"))
}
/// Board geometry that can change a pour, including cutouts in the board edge.
fn affects_pours(kind: &str, raw: &Value) -> bool {
    match kind {
        "track" | "arc" | "via" | "footprint" | "zone" => true,
        // Includes raw graphics such as BoardTextBox that have no row kind.
        _ => pour_layer(&raw["layer"]),
    }
}
/// The item an update sends: zones without their fills (KiCad refills), a footprint or symbol without its body unless that changed.
fn slim(kind: &str, mut raw: Value, body: bool) -> Value {
    if let Some(o) = raw.as_object_mut() {
        if kind == "zone" {
            // With no polygons, filled=true would describe a completed empty
            // fill. Leave the protobuf bool at its default until KiCad refills.
            o.remove("filled");
            o.remove("filled_polygons");
        }
        if (kind == "footprint" && !body) || kind == "symbol" { o.remove("definition"); }
    }
    raw
}

/// The raw items one `add` entry becomes (board or schematic).
pub fn build(item: &Value) -> Result<Vec<Value>, String> { build_for(item, true) }
fn build_for(item: &Value, board: bool) -> Result<Vec<Value>, String> {
    if item["@type"].is_string() { return Ok(vec![item.clone()]) }
    if item["sheet"].is_object() { return Ok(vec![build_sheet(&item["sheet"])?]) }
    let Some((k, v)) = item.as_object().and_then(|o| o.iter().find(|(k, _)| k.as_str() != "sheet")) else { return Err("an item to add is {track|via|zone|shape|text|wire|label|junction|no_connect|symbol|sheet: ...} or KiCad's own item with @type".into()) };
    let text = |key: &str| v[key].as_str().unwrap_or("").to_string();
    Ok(match k.as_str() {
        "shape" | "text" => vec![graphics::build(k, v, board)?],
        "track" => vec![json!({"@type": format!("{BT}Track"), "start": point(&v["from"], "from")?, "end": point(&v["to"], "to")?, "width": {"value_nm": nm(v["width"].as_f64().ok_or("track.width in mm")?)},
            "layer": layer_enum(v["layer"].as_str().ok_or("track.layer, e.g. F.Cu")?), "net": {"name": text("net")}})],
        "via" => { let (size, drill) = (v["size"].as_f64().ok_or("via.size in mm")?, v["drill"].as_f64().ok_or("via.drill in mm")?);
            let ls: Vec<String> = v["layers"].as_array().map(|a| a.iter().map(|l| layer_enum(l.as_str().unwrap_or(""))).collect()).unwrap_or_else(|| vec!["BL_F_Cu".into(), "BL_B_Cu".into()]);
            vec![json!({"@type": format!("{BT}Via"), "position": point(&v["at"], "at")?, "type": if v["layers"].is_array() { "VT_BLIND_BURIED" } else { "VT_THROUGH" }, "net": {"name": text("net")},
                "pad_stack": {"type": "PST_NORMAL", "layers": ls, "drill": {"start_layer": ls[0], "end_layer": ls[ls.len() - 1], "diameter": to_xy(drill, drill), "shape": "DS_CIRCLE"}, "copper_layers": [{"layer": "BL_F_Cu", "shape": "PSS_CIRCLE", "size": to_xy(size, size)}]}})] }
        "wire" => { let pts = v.as_array().ok_or("wire is [[x, y], [x, y], ...]")?; if pts.len() < 2 { return Err("a wire has two points or more".into()) }
            pts.windows(2).map(|w| Ok(json!({"@type": format!("{ST}SchematicLine"), "type": "SLT_WIRE", "start": point(&w[0], "a wire point")?, "end": point(&w[1], "a wire point")?}))).collect::<Result<Vec<_>, String>>()? }
        "label" => { let ty = match v["type"].as_str().unwrap_or("local") { "global" => "GlobalLabel", "hier" | "hierarchical" => "HierarchicalLabel", _ => "LocalLabel" }; let at = point(&v["at"], "at")?;
            let mut l = json!({"@type": format!("{ST}{ty}"), "position": at, "text": {"position": at, "text": text("text"), "attributes": {"size": {"x_nm": "1270000", "y_nm": "1270000"}}}});
            // Which way the text runs from its anchor. KiCad takes none given as left, so a label on a pin
            // that leaves its part to the right lies over the part unless the way is said.
            if let Some(d) = v["dir"].as_str() { l["spin_style"] = json!(match d { "left" => "SLSS_LEFT", "right" => "SLSS_RIGHT", "up" | "top" => "SLSS_UP", "down" | "bottom" => "SLSS_BOTTOM", o => return Err(format!("label.dir is left, right, up or down, not `{o}`")) }) }
            vec![l] }
        "junction" => vec![json!({"@type": format!("{ST}Junction"), "position": point(v, "junction")?})],
        "no_connect" => vec![json!({"@type": format!("{ST}NoConnectMarker"), "position": point(v, "no_connect")?})],
        "symbol" => { let lib = text("lib"); let (nick, entry) = lib.split_once(':').ok_or("symbol.lib is Library:Symbol")?; let id = json!({"library_nickname": nick, "entry_name": entry});
            let mut s = json!({"@type": format!("{ST}SchematicSymbolInstance"), "position": point(&v["at"], "at")?, "definition": {"id": id}, "lib_id": id, "unit": {"unit": v["unit"].as_u64().unwrap_or(1)},
                "transform": {"orientation": format!("SSO_{}", v["rot"].as_i64().unwrap_or(0))}, "reference_field": {"name": "Reference", "text": {"text": text("ref")}}});
            let (mx, my) = sym_mirror(v)?; if mx { s["transform"]["mirror_x"] = json!(true) } if my { s["transform"]["mirror_y"] = json!(true) }
            if v["value"].is_string() { s["value_field"] = json!({"name": "Value", "text": {"text": text("value")}}) }
            let mut fs: Vec<Value> = v["fields"].as_object().into_iter().flatten().map(|(n, t)| sch_field(n, t.as_str().unwrap_or(""), &s)).collect();
            if let Some(f) = v["footprint"].as_str() { fs.retain(|x| x["name"] != "Footprint"); fs.push(sch_field("Footprint", f, &s)) }
            if !fs.is_empty() { s["user_fields"] = json!(fs) }
            attrs::apply_symbol_attrs_from_spec(&mut s, v)?;
            vec![s] }
        "zone" => {
            if v.get("outline").is_some() && v.get("corners").is_some() { return Err("give either zone.outline or zone.corners".into()) }
            let pts = v.get("outline").or_else(|| v.get("corners")).and_then(Value::as_array)
                .ok_or("zone.outline (alias corners) is [[x, y], ...] in mm (at least 3 points)")?;
            if v.get("teardrop").is_some() { return Err("zone.teardrop is unsupported. Use set on a pad for teardrops".into()) }
            if pts.len() < 3 { return Err("zone.outline needs at least 3 points".into()) }
            let mut nodes = Vec::new();
            for pt in pts {
                let (x, y) = pair(pt).ok_or("zone.outline point is [x, y] in mm")?;
                if pt.as_array().unwrap().len() != 2 || x.abs().max(y.abs()) * 1e6 > i32::MAX as f64 { return Err("invalid zone.outline point".into()) }
                nodes.push(json!({"point": to_xy(x, y)}));
            }
            if nodes.first() == nodes.last() { nodes.pop(); }
            if nodes.len() < 3 || nodes.windows(2).any(|w| w[0] == w[1]) { return Err("zone.outline needs distinct corners".into()) }
            let ls = match (v.get("layer"), v.get("layers")) {
                (Some(_), Some(_)) => return Err("give either zone.layer or zone.layers".into()),
                (_, Some(ls)) => zone_layers(ls)?,
                (Some(l), _) => zone_layers(&json!([l]))?,
                _ => vec!["BL_F_Cu".to_string()],
            };
            let mut settings = v.as_object().unwrap().clone();
            settings.retain(|k, _| !matches!(k.as_str(), "layer" | "layers" | "outline" | "corners"));
            let keepout = zone_keepout(&mut settings)?;
            if settings.contains_key("raw") { return Err("use @type for raw zone creation".into()) }
            let mut z = json!({
                "@type": format!("{BT}Zone"),
                "layers": ls,
                "outline": {"polygons": [{"outline": {"nodes": nodes, "closed": true}}]},
            });
            if let Some(flags) = keepout {
                if settings.keys().any(|k| !matches!(k.as_str(), "name" | "priority")) { return Err("a keepout cannot have copper settings".into()) }
                z["type"] = json!("ZT_RULE_AREA");
                z["rule_area_settings"] = flags;
            } else {
                let clearance = v["clearance"].as_f64().unwrap_or(0.2);
                let min = v["min_thickness"].as_f64().or_else(|| v["min_width"].as_f64()).unwrap_or(0.2);
                z["type"] = json!("ZT_COPPER");
                z["copper_settings"] = json!({
                    "fill_mode": "ZFM_SOLID", "island_mode": "IRM_ALWAYS", "corner_smoothing": "ZCSM_NONE",
                    "clearance": {"value_nm": nm(clearance)}, "min_thickness": {"value_nm": nm(min)},
                    "connection": {"zone_connection": "ZCS_THERMAL", "thermal_spokes": {
                        "gap": {"value_nm": nm(clearance.max(0.25))}, "width": {"value_nm": nm(min.max(0.25))}
                    }}
                });
            }
            apply("zone", &mut z, &Value::Object(settings))?;
            vec![z]
        }
        other => return Err(format!("cannot add `{other}`: track, via, zone, shape, text, wire, label, junction, no_connect, symbol, sheet, or KiCad's own item with @type")),
    })
}
/// What a call is told whose `path` is not there and that does not ask for it to be made (`create`).
pub fn missing(path: &str, pro: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let root = pro.strip_suffix(".kicad_pro").map(|p| format!("{p}.kicad_sch"));
    match root.filter(|r| name.ends_with(".kicad_sch") && r != path) {
        Some(r) => format!("{name} does not exist. Its folder is the project {}: {}", pro.rsplit('/').next().unwrap_or(pro), super::knew::sheet_way(&r)),
        None => format!("{name} does not exist. To make it, send the call with create: true (or create: {{paper: \"A3\", title: \"...\"}}; a board also takes layers, thickness and size: [w, h]): the new file, and its project file when the folder has none, are written and the ops run on it in the same call. Nothing was changed"),
    }
}
/// What an add of new sheets alone is answered with them.
pub const NEW_SHEETS: &str = "each new sheet's file is written at this call's save; draw in one with sheet: \"its name\" on an op, and give every sheet pin a hierarchical label of the same text inside it ({label: {text, at, type: \"hier\"}})";
/// The keys of a new sheet (`{sheet: {...}}` in an add).
pub const SHEET_KEYS: &[&str] = &["name", "file", "at", "size", "pins", "page", "parent", "paper", "portrait", "title", "date", "rev", "company", "comments"];
/// A new hierarchical sheet's symbol (`{sheet: {name, file, at, size?, pins?, page?}}`): a box at `at` (its top left corner) of `size`
/// ([25.4, enough for its pins] when not given), the sheet's name above it and its file below, and its pins on the 2.54 mm grid down the
/// side each names (left when not said; a pin's own `at` is taken as given).
pub fn build_sheet(v: &Value) -> Result<Value, String> {
    let name = v["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).ok_or("sheet.name is the new sheet's name")?;
    if name.contains('/') { return Err("sheet.name has no `/` (it is one step of the sheet's path)".into()) }
    let file = v["file"].as_str().unwrap_or("");
    let (x, y) = pair(&v["at"]).ok_or("sheet.at is the top left corner [x, y] in mm")?;
    let pins: &[Value] = match &v["pins"] { Value::Null => &[], Value::Array(a) => a, _ => return Err("sheet.pins is a list of {name, side, type}".into()) };
    let side_of = |p: &Value| -> Result<usize, String> { match p["side"].as_str().unwrap_or("left") { "left" => Ok(0), "right" => Ok(1), "top" => Ok(2), "bottom" => Ok(3), o => Err(format!("a sheet pin's side is left, right, top or bottom, not `{o}`")) } };
    let mut count = [0usize; 4]; for p in pins { count[side_of(p)?] += 1 }
    // the box fits its pins: one each 2.54 mm, a step clear of the corners
    let fit = |n: usize| (n as f64 + 1.0) * 2.54;
    let (w, h) = match &v["size"] { Value::Null => (fit(count[2].max(count[3])).max(25.4), fit(count[0].max(count[1])).max(10.16)), s => pair(s).filter(|(w, h)| *w >= 2.54 && *h >= 2.54).ok_or("sheet.size is [width, height] in mm, each 2.54 or more")? };
    if fit(count[0].max(count[1])) > h + 1e-6 || fit(count[2].max(count[3])) > w + 1e-6 { return Err(format!("the sheet's box ({w} x {h} mm) is too small for its pins at 2.54 mm each: {} down a side need {} mm, {} along one {} mm (leave size out and it is made to fit)", count[0].max(count[1]), fit(count[0].max(count[1])), count[2].max(count[3]), fit(count[2].max(count[3])))) }
    let size = json!({"x_nm": "1270000", "y_nm": "1270000"});
    let field = |n: &str, t: &str, at: (f64, f64), va: &str| json!({"name": n, "visible": true, "text": {"text": t, "position": to_xy(at.0, at.1), "attributes": {"size": size, "horizontal_alignment": "HA_LEFT", "vertical_alignment": va}}});
    let mut next = [0usize; 4]; let mut ps = vec![]; let mut seen: Vec<&str> = vec![];
    for p in pins {
        let n = p["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).ok_or("a sheet pin has a name (its hierarchical label's text in the sheet)")?;
        if seen.contains(&n) { return Err(format!("two sheet pins are named `{n}`")) } seen.push(n);
        let s = side_of(p)?; next[s] += 1; let k = next[s] as f64 * 2.54;
        let at = match pair(&p["at"]) { Some(a) => a, None if !p["at"].is_null() => return Err("a sheet pin's at is [x, y] in mm".into()), None => match s { 0 => (x, y + k), 1 => (x + w, y + k), 2 => (x + k, y), _ => (x + k, y + h) } };
        let shape = match p["type"].as_str().unwrap_or("input") { "input" => "SLSH_INPUT", "output" => "SLSH_OUTPUT", "bidirectional" | "bidi" => "SLSH_BIDI", "tri_state" | "tristate" => "SLSH_TRISTATE", "passive" => "SLSH_PASSIVE", o => return Err(format!("a sheet pin's type is input, output, bidirectional, tri_state or passive, not `{o}`")) };
        // (the text of a pin on the left edge reads to the right, into the box, as KiCad's own SetSide has it)
        ps.push(json!({"position": to_xy(at.0, at.1), "text": {"text": n, "position": to_xy(at.0, at.1), "attributes": {"size": size}}, "shape": shape,
            "side": (["SHS_LEFT", "SHS_RIGHT", "SHS_TOP", "SHS_BOTTOM"][s]), "spin_style": (["SLSS_RIGHT", "SLSS_LEFT", "SLSS_BOTTOM", "SLSS_UP"][s])}));
    }
    let mut s = json!({"@type": format!("{ST}SheetSymbol"), "position": to_xy(x, y), "size": to_xy(w, h), "name_field": field("Sheetname", name, (x, y - 0.7116), "VA_BOTTOM"), "filename_field": field("Sheetfile", file, (x, y + h + 0.5846), "VA_TOP"), "pins": ps});
    if let Some(p) = v["page"].as_str() { s["page_number"] = json!(p) } else if let Some(p) = v["page"].as_u64() { s["page_number"] = json!(p.to_string()) }
    Ok(s)
}
/// A new sheet's file as asked (`file`, beside the sheet above it or in a folder under that) and where it then is: (as KiCad is given
/// it, its absolute path). A path that leaves the folder, an absolute one and anything but a .kicad_sch are refused.
pub fn sheet_file(dir: &str, file: &str) -> Result<(String, String), String> {
    let f = file.trim().replace('\\', "/");
    if f.is_empty() { return Err("sheet.file is the new sheet's file, e.g. \"power.kicad_sch\"".into()) }
    if !f.ends_with(".kicad_sch") || f.ends_with("/.kicad_sch") || f == ".kicad_sch" { return Err(format!("sheet.file `{file}` must be a .kicad_sch file name")) }
    if f.starts_with('/') || f.as_bytes().get(1) == Some(&b':') || f.split('/').any(|c| c == ".." || c.is_empty() || c == ".") || f.contains(['$', '{']) { return Err(format!("sheet.file `{file}` is a plain path below the schematic's folder (power.kicad_sch, sheets/power.kicad_sch): no `..`, no absolute path, no variables")) }
    crate::files::fm::check_win_path(&f)?;
    Ok((f.clone(), format!("{}/{f}", dir.trim_end_matches('/'))))
}
/// What a new sheet is told when its file is already there. KiCad's API gives a new sheet symbol an empty sheet of that file name without
/// reading the file (api_handler_sch.cpp), so the save that follows would write the empty sheet over it.
pub fn sheet_exists(file: &str) -> String {
    format!("{file} already exists, and a new sheet is never pointed at an existing file: KiCad would attach an empty sheet to that name and the save would overwrite the file. Nothing was changed. Give the new sheet a file name that is free; a sheet that is already in the schematic is edited with sheet: \"its name\" on an op; a second copy of an existing sheet is placed by the person in KiCad")
}

/// A new symbol from KiCad's own placement of it (`Run::templates`) and what the add entry asks: its reference, value and fields.
pub fn placed(template: &Value, v: &Value) -> Value {
    let mut s = template.clone();
    if let Some(o) = s.as_object_mut() { o.remove("id"); o.remove("path"); }
    // KiCad's own whole definition goes back with it: a symbol that extends another (AMS1117-3.3) sent as its library id alone gets a
    // sheet copy that ERC calls a library mismatch
    if let Some(r) = v["ref"].as_str() { s["reference_field"]["text"]["text"] = json!(r) }
    if let Some(x) = v["value"].as_str() { s["value_field"]["text"]["text"] = json!(x) }
    for (n, t) in v["fields"].as_object().into_iter().flatten() { sym_field(&mut s, n, t.as_str().unwrap_or("")) }
    if let Some(f) = v["footprint"].as_str() { sym_field(&mut s, "Footprint", f) }
    let _ = attrs::apply_symbol_attrs_from_spec(&mut s, v);
    s
}

/// SetNetClasses + SetNetClassAssignments for one `netclass` op (millimetres in, merged with what the project has).
pub fn netclass_msgs(v: &Value, project: &Value) -> Result<Vec<(String, Value)>, String> {
    let name = v["name"].as_str().ok_or("netclass.name")?; let mut board = Map::new();
    for (k, raw) in [("clearance", "clearance"), ("track_width", "track_width"), ("diff_pair_width", "diff_pair_track_width"), ("diff_pair_gap", "diff_pair_gap"), ("diff_pair_via_gap", "diff_pair_via_gap")] {
        if let Some(x) = v[k].as_f64() { board.insert(raw.into(), json!({"value_nm": nm(x)})); }
    }
    if let (Some(d), Some(h)) = (v["via_diameter"].as_f64(), v["via_drill"].as_f64()) { board.insert("via_stack".into(), json!({"drill": {"diameter": to_xy(h, h)}, "copper_layers": [{"layer": "BL_F_Cu", "shape": "PSS_CIRCLE", "size": to_xy(d, d)}]})); }
    let mut out = vec![];
    if !board.is_empty() || v["patterns"].is_null() { out.push((format!("{C}SetNetClasses"), json!({"project": project, "merge_mode": "MMM_MERGE", "net_classes": [{"name": name, "type": "NCT_EXPLICIT", "board": board}]}))) }
    if let Some(ps) = v["patterns"].as_array() {
        out.push((format!("{C}SetNetClassAssignments"), json!({"project": project, "merge_mode": "MMM_MERGE", "pattern_assignments": ps.iter().map(|p| json!({"pattern": p, "netclass": name})).collect::<Vec<_>>()})));
    }
    Ok(out)
}
/// A net class as the project has it, in the `netclass` op's own keys.
pub fn netclass_row(name: &Value, classes: &Value, assignments: &Value) -> Value {
    let mut r = json!({"name": name});
    if let Some(c) = classes["net_classes"].as_array().into_iter().flatten().find(|c| c["name"] == *name) {
        for (k, raw) in [("clearance", "clearance"), ("track_width", "track_width"), ("diff_pair_width", "diff_pair_track_width"), ("diff_pair_gap", "diff_pair_gap"), ("diff_pair_via_gap", "diff_pair_via_gap")] {
            if c["board"][raw].is_object() { r[k] = json!(mm(&c["board"][raw]["value_nm"])) }
        }
    }
    r["patterns"] = json!(assignments["pattern_assignments"].as_array().into_iter().flatten().filter(|a| a["netclass"] == *name).map(|a| a["pattern"].clone()).collect::<Vec<_>>());
    r
}
/// One custom rule for EditCustomRules: {name, condition, constraints: [{type: "clearance", min|opt|max: mm}], layer?, severity?}.
pub fn rule_msg(v: &Value) -> Result<Value, String> {
    let mut r = json!({"name": v["name"].as_str().ok_or("rule.name")?, "condition": v["condition"].as_str().unwrap_or("")});
    let mut cs = vec![];
    for c in v["constraints"].as_array().ok_or("rule.constraints is a list of {type, min|opt|max}")? {
        if c["type"].as_str().is_some_and(|t| t.starts_with("CRCT_")) { cs.push(c.clone()); continue }
        let ty = c["type"].as_str().ok_or("a constraint's type, e.g. clearance")?; let mut num = Map::new();
        // lengths in mm; counts (via_count, min_resolved_spokes) and ratios as they are
        let plain = matches!(ty, "via_count" | "min_resolved_spokes" | "solder_paste_rel_margin" | "hole_aspect_ratio" | "microvia_stack_depth" | "track_angle");
        for k in ["min", "opt", "max"] { if let Some(x) = c[k].as_f64() { num.insert(k.into(), json!(if plain { x.round() as i64 } else { (x * 1e6).round() as i64 })); } }
        cs.push(json!({"type": format!("CRCT_{}", ty.to_uppercase()), "numeric": num}));
    }
    r["constraints"] = json!(cs);
    if let Some(l) = v["layer"].as_str() { r["single_layer"] = json!(layer_enum(l)) }
    if let Some(s) = v["severity"].as_str() { r["severity"] = json!(format!("RS_{}", s.to_uppercase())) }
    Ok(r)
}

/// Normalize a library kind ("symbol" | "footprint" | "design_block" | "LT_*") to KiCad's `LibraryType` enum.
pub fn lib_type_enum(s: &str) -> Result<&'static str, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "symbol" | "symbols" | "sym" | "lt_symbol" => Ok("LT_SYMBOL"),
        "footprint" | "footprints" | "fp" | "lt_footprint" => Ok("LT_FOOTPRINT"),
        "design_block" | "design_blocks" | "designblock" | "lt_design_block" => Ok("LT_DESIGN_BLOCK"),
        _ => Err(format!("unknown library type `{s}` (use symbol, footprint, or design_block)")),
    }
}
/// Normalize a library table scope for ReloadLibrary to KiCad's `LibraryTableScope` enum.
pub fn lib_scope_enum(s: &str) -> Result<&'static str, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "project" | "lts_project" => Ok("LTS_PROJECT"),
        "global" | "lts_global" => Ok("LTS_GLOBAL"),
        _ => Err(format!("unknown library scope `{s}` (use project or global)")),
    }
}
/// The ops of a failing call that act outside its commit (`batch::applied_outside_commit`), which dropping the commit does not undo
/// (report 10), each with where it is kept: a rule is written to the board's .kicad_dru at once, the others are in KiCad's open
/// document or project.
fn kept_outside(ops: &[Value], applied: &[usize], path: &str) -> Vec<String> {
    let dru = format!("{}.kicad_dru", std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("the board's"));
    applied.iter().map(|&i| match verb(&ops[i]) {
        "ipc" => format!("ipc {} (op {})", ops[i]["ipc"]["type"].as_str().unwrap_or(""), i + 1),
        "rule" => format!("rule (written to {dru})"),
        "netclass" => "netclass (in the project's net classes)".to_string(),
        "lib_table" => "lib_table (in the library table)".to_string(),
        "stackup" => "stackup (in the open board)".to_string(),
        v @ ("lib_save" | "lib_import") => format!("{v} (in the project library)"),
        v @ ("refill" | "import_netlist" | "page_settings" | "title_block") => format!("{v} (in the open document)"),
        v => v.to_string(),
    }).collect()
}
/// Build `ReloadLibrary` or `LoadAllLibraries` for one `reload_library` op.
pub fn reload_library_msg(v: &Value, board: bool) -> Result<(String, Value), String> {
    let default_lt = if board { "LT_FOOTPRINT" } else { "LT_SYMBOL" };
    match v {
        Value::Bool(true) => Ok((format!("{C}LoadAllLibraries"), json!({}))),
        Value::Bool(false) => Err("reload_library takes true, \"all\", a library nickname (or list), or {type?, scope?, nickname?, all?}".into()),
        Value::String(s) if s.eq_ignore_ascii_case("all") => Ok((format!("{C}LoadAllLibraries"), json!({}))),
        Value::String(s) if !s.trim().is_empty() => Ok((format!("{C}ReloadLibrary"), json!({"type": default_lt, "scope": "LTS_PROJECT", "nickname": [s.trim()] }))),
        Value::Array(a) => {
            let nicks: Vec<String> = a.iter().map(|x| x.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| "reload_library list entries must be non-empty library nicknames".to_string())).collect::<Result<_, _>>()?;
            if nicks.is_empty() { return Err("reload_library list cannot be empty".into()) }
            Ok((format!("{C}ReloadLibrary"), json!({"type": default_lt, "scope": "LTS_PROJECT", "nickname": nicks})))
        }
        Value::Object(o) => {
            if o.get("all").and_then(Value::as_bool) == Some(true) {
                let mut msg = Map::new();
                if let Some(t) = o.get("type").or_else(|| o.get("kind")) {
                    let types: Vec<&'static str> = match t {
                        Value::String(s) if s.eq_ignore_ascii_case("all") => vec!["LT_SYMBOL", "LT_FOOTPRINT"],
                        Value::String(s) => vec![lib_type_enum(s)?],
                        Value::Array(a) => a.iter().map(|x| lib_type_enum(x.as_str().unwrap_or(""))).collect::<Result<_, _>>()?,
                        _ => return Err("reload_library.type is symbol, footprint, design_block, all, or a list".into()),
                    };
                    msg.insert("type".into(), json!(types));
                }
                return Ok((format!("{C}LoadAllLibraries"), Value::Object(msg)));
            }
            let lt = match o.get("type").or_else(|| o.get("kind")) {
                Some(Value::String(s)) => lib_type_enum(s)?,
                Some(_) => return Err("reload_library.type is symbol, footprint, or design_block".into()),
                None => default_lt,
            };
            let scope = match o.get("scope") {
                Some(Value::String(s)) => lib_scope_enum(s)?,
                Some(_) => return Err("reload_library.scope is project or global".into()),
                None => "LTS_PROJECT",
            };
            let mut msg = json!({"type": lt, "scope": scope});
            if let Some(n) = o.get("nickname").or_else(|| o.get("nicknames")).or_else(|| o.get("name")) {
                let nicks: Vec<String> = match n {
                    Value::String(s) if !s.trim().is_empty() => vec![s.trim().to_string()],
                    Value::Array(a) => a.iter().map(|x| x.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| "reload_library.nickname entries must be non-empty strings".to_string())).collect::<Result<_, _>>()?,
                    _ => return Err("reload_library.nickname is a string or list of strings".into()),
                };
                if !nicks.is_empty() { msg["nickname"] = json!(nicks); }
            }
            Ok((format!("{C}ReloadLibrary"), msg))
        }
        _ => Err("reload_library takes true, \"all\", a library nickname (or list), or {type?, scope?, nickname?, all?}".into()),
    }
}

/// Parsed options for `import_netlist`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportNetlistSpec {
    pub schematic: Option<String>,
    pub netlist: Option<String>,
    pub dry_run: bool,
    pub match_mode: Option<&'static str>,
    pub delete_extra_footprints: Option<bool>,
    pub update_footprints: Option<bool>,
    pub transfer_groups: Option<bool>,
    pub override_locks: Option<bool>,
}
/// Parse an `import_netlist` op into its source (schematic or netlist file) and ImportNetlist flags.
pub fn import_netlist_spec(v: &Value, board_path: &str) -> Result<ImportNetlistSpec, String> {
    let default_sch = || -> Result<String, String> {
        board_path.strip_suffix(".kicad_pcb").map(|stem| format!("{stem}.kicad_sch"))
            .ok_or_else(|| "import_netlist is for a board (.kicad_pcb)".to_string())
    };
    let mut spec = ImportNetlistSpec {
        schematic: None, netlist: None, dry_run: false, match_mode: None,
        delete_extra_footprints: None, update_footprints: None, transfer_groups: None, override_locks: None,
    };
    match v {
        Value::Bool(true) => { spec.schematic = Some(default_sch()?); }
        Value::String(p) if !p.trim().is_empty() => {
            let p = p.trim().to_string();
            if p.ends_with(".kicad_sch") { spec.schematic = Some(p); } else { spec.netlist = Some(p); }
        }
        Value::Object(o) => {
            if let Some(p) = o.get("netlist").or_else(|| o.get("netlist_path")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                spec.netlist = Some(p.trim().to_string());
            } else if let Some(p) = o.get("schematic").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                spec.schematic = Some(p.trim().to_string());
            } else if let Some(p) = o.get("path").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                let p = p.trim().to_string();
                if p.ends_with(".kicad_sch") { spec.schematic = Some(p); } else { spec.netlist = Some(p); }
            } else {
                spec.schematic = Some(default_sch()?);
            }
            if let Some(b) = o.get("dry_run").and_then(Value::as_bool) { spec.dry_run = b; }
            if let Some(m) = o.get("match_mode").and_then(Value::as_str) {
                spec.match_mode = Some(match m.trim().to_ascii_lowercase().as_str() {
                    "uuid" | "nmm_uuid" => "NMM_UUID",
                    "reference" | "ref" | "nmm_reference" => "NMM_REFERENCE",
                    _ => return Err(format!("unknown match_mode `{m}` (use uuid or reference)")),
                });
            }
            if let Some(b) = o.get("delete_extra_footprints").and_then(Value::as_bool) { spec.delete_extra_footprints = Some(b); }
            if let Some(b) = o.get("update_footprints").and_then(Value::as_bool) { spec.update_footprints = Some(b); }
            if let Some(b) = o.get("transfer_groups").and_then(Value::as_bool) { spec.transfer_groups = Some(b); }
            if let Some(b) = o.get("override_locks").and_then(Value::as_bool) { spec.override_locks = Some(b); }
        }
        _ => return Err("import_netlist takes true, a .net/.kicad_sch path, or {path?, schematic?, netlist?, dry_run?, match_mode?, delete_extra_footprints?, update_footprints?, transfer_groups?, override_locks?}".into()),
    }
    Ok(spec)
}
/// Build `kiapi.board.commands.ImportNetlist` from a parsed spec, open board specifier, and resolved netlist path.
pub fn import_netlist_msg(spec: &ImportNetlistSpec, doc: &Value, netlist_path: &str) -> Value {
    let mut msg = json!({"board": doc, "netlist_path": netlist_path});
    if spec.dry_run { msg["dry_run"] = json!(true); }
    if let Some(m) = spec.match_mode { msg["match_mode"] = json!(m); }
    if let Some(b) = spec.delete_extra_footprints { msg["delete_extra_footprints"] = json!(b); }
    if let Some(b) = spec.update_footprints { msg["update_footprints"] = json!(b); }
    if let Some(b) = spec.transfer_groups { msg["transfer_groups"] = json!(b); }
    if let Some(b) = spec.override_locks { msg["override_locks"] = json!(b); }
    msg
}

/// Normalize a paper size name (e.g. "A4", "A3", "USLetter", "ANSI_B", "User", "PS_A4") to KiCad's `PageSize` enum.
pub fn page_size_enum(s: &str) -> Result<&'static str, String> {
    let norm: String = s.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).map(|c| c.to_ascii_lowercase()).collect();
    match norm.as_str() {
        "a5" | "psa5" => Ok("PS_A5"),
        "a4" | "psa4" => Ok("PS_A4"),
        "a3" | "psa3" => Ok("PS_A3"),
        "a2" | "psa2" => Ok("PS_A2"),
        "a1" | "psa1" => Ok("PS_A1"),
        "a0" | "psa0" => Ok("PS_A0"),
        "ansia" | "psansia" => Ok("PS_ANSI_A"),
        "ansib" | "psansib" => Ok("PS_ANSI_B"),
        "ansic" | "psansic" => Ok("PS_ANSI_C"),
        "ansid" | "psansid" => Ok("PS_ANSI_D"),
        "ansie" | "psansie" => Ok("PS_ANSI_E"),
        "gerber" | "psgerber" => Ok("PS_GERBER"),
        "usletter" | "letter" | "psusletter" => Ok("PS_US_LETTER"),
        "uslegal" | "legal" | "psuslegal" => Ok("PS_US_LEGAL"),
        "usledger" | "ledger" | "psusledger" => Ok("PS_US_LEDGER"),
        "user" | "custom" | "psuser" => Ok("PS_USER"),
        _ => Err(format!("unknown page size `{s}` (use A5..A0, ANSI_A..ANSI_E, USLetter, USLegal, USLedger, Gerber, or User)")),
    }
}
/// Normalize a page orientation ("landscape" | "portrait" | "PO_*") to KiCad's `PageOrientation` enum.
pub fn page_orientation_enum(s: &str) -> Result<&'static str, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "landscape" | "po_landscape" => Ok("PO_LANDSCAPE"),
        "portrait" | "po_portrait" => Ok("PO_PORTRAIT"),
        _ => Err(format!("unknown page orientation `{s}` (use landscape or portrait)")),
    }
}
/// Merge a `page_settings` op into the current `PageSettings` object for `SetPageSettings`.
pub fn page_settings_msg(v: &Value, cur: &Value) -> Result<Value, String> {
    let base = cur.get("page_settings").filter(|x| x.is_object()).unwrap_or(cur);
    let mut ps = base.as_object().cloned().unwrap_or_default();
    match v {
        Value::String(s) => { ps.insert("page_size".into(), json!(page_size_enum(s)?)); }
        Value::Object(o) => {
            if let Some(s) = o.get("size").or_else(|| o.get("page_size")) {
                let s = s.as_str().ok_or("page_settings.size is text (e.g. A4, A3, USLetter)")?;
                ps.insert("page_size".into(), json!(page_size_enum(s)?));
            }
            if let Some(us) = o.get("user_size").or_else(|| o.get("user_page_size")) {
                ps.insert("user_page_size".into(), point(us, "user_size")?);
                if o.get("size").is_none() && o.get("page_size").is_none() {
                    ps.insert("page_size".into(), json!("PS_USER"));
                }
            }
            if let Some(ori) = o.get("orientation") {
                let ori = ori.as_str().ok_or("page_settings.orientation is landscape or portrait")?;
                ps.insert("orientation".into(), json!(page_orientation_enum(ori)?));
            } else if let Some(p) = o.get("portrait") {
                let p = p.as_bool().ok_or("page_settings.portrait is boolean")?;
                ps.insert("orientation".into(), json!(if p { "PO_PORTRAIT" } else { "PO_LANDSCAPE" }));
            }
            if let Some(ds) = o.get("drawing_sheet") {
                let ds = ds.as_str().ok_or("page_settings.drawing_sheet is text")?;
                ps.insert("drawing_sheet".into(), json!(ds));
            }
            if o.keys().all(|k| k == "sheet") {
                return Err("page_settings needs at least one of size, user_size, orientation, portrait, or drawing_sheet".into());
            }
        }
        _ => return Err("page_settings is a size string (e.g. \"A3\") or {size?, user_size?, orientation?, portrait?, drawing_sheet?}".into()),
    }
    Ok(Value::Object(ps))
}

/// Merge a `title_block` op into the current `TitleBlockInfo` object for `SetTitleBlockInfo`.
pub fn title_block_msg(v: &Value, cur: &Value) -> Result<Value, String> {
    let Some(o) = v.as_object() else { return Err("title_block is {title?, rev?, date?, company?, comments?, comment1..comment9?}".into()) };
    let base = cur.get("title_block").filter(|x| x.is_object()).unwrap_or(cur);
    let mut tb = base.as_object().cloned().unwrap_or_default();
    let mut any = false;
    for (k, val) in o {
        match k.as_str() {
            "sheet" => {}
            "title" | "date" | "company" | "revision" => {
                tb.insert(k.clone(), json!(val.as_str().ok_or_else(|| format!("title_block.{k} is text"))?));
                any = true;
            }
            "rev" => {
                tb.insert("revision".into(), json!(val.as_str().ok_or("title_block.rev is text")?));
                any = true;
            }
            "comments" => {
                match val {
                    Value::Array(a) => {
                        if a.len() > 9 { return Err("title_block.comments has at most 9 entries".into()) }
                        for (idx, c) in a.iter().enumerate() {
                            tb.insert(format!("comment{}", idx + 1), json!(c.as_str().ok_or("title_block.comments entries are text")?));
                        }
                    }
                    Value::Object(m) => {
                        for (ck, cv) in m {
                            let n: usize = ck.strip_prefix("comment").unwrap_or(ck).parse().map_err(|_| format!("invalid comment index `{ck}` (use 1..9)"))?;
                            if !(1..=9).contains(&n) { return Err(format!("comment index `{n}` out of range (1..9)")) }
                            tb.insert(format!("comment{n}"), json!(cv.as_str().ok_or("title_block.comments values are text")?));
                        }
                    }
                    _ => return Err("title_block.comments is a list of strings or {\"1\": \"...\", ...}".into()),
                }
                any = true;
            }
            k if k.starts_with("comment") && matches!(k[7..].parse::<usize>(), Ok(1..=9)) => {
                tb.insert(k.to_string(), json!(val.as_str().ok_or_else(|| format!("title_block.{k} is text"))?));
                any = true;
            }
            other => return Err(format!("unknown title_block key `{other}` (use title, rev, date, company, comments, or comment1..comment9)")),
        }
    }
    if !any { return Err("title_block needs at least one of title, rev, date, company, or comments".into()) }
    Ok(Value::Object(tb))
}

/// Build `PlaceFootprintFromLibrary` message and post-placement `apply("footprint", ...)` keys for one `place_footprint` entry.
pub fn place_footprint_msg(v: &Value, header: Value) -> Result<(Value, Map<String, Value>), String> {
    let Some(o) = v.as_object() else { return Err("place_footprint is {lib: \"Lib:Footprint\", at: [x, y], rot?, layer?, ref?, value?, fields?}".into()) };
    let lib = o.get("lib").or_else(|| o.get("footprint")).and_then(Value::as_str).ok_or("place_footprint.lib is \"Library:Footprint\"")?;
    let (nick, entry) = lib.split_once(':').filter(|(a, b)| !a.is_empty() && !b.is_empty()).ok_or("place_footprint.lib is \"Library:Footprint\"")?;
    let pos = if let Some(at) = o.get("at") {
        point(at, "at")?
    } else if let (Some(x), Some(y)) = (o.get("x").and_then(Value::as_f64), o.get("y").and_then(Value::as_f64)) {
        to_xy(x, y)
    } else {
        return Err("place_footprint needs at: [x, y] (or x and y) in mm".into());
    };
    let layer = layer_enum(o.get("layer").and_then(Value::as_str).unwrap_or("F.Cu"));
    let mut msg = json!({
        "header": header,
        "lib_id": {"library_nickname": nick, "entry_name": entry},
        "position": pos,
        "layer": layer,
    });
    if let Some(rot) = o.get("rot").or_else(|| o.get("rotation")) {
        let deg = rot.as_f64().ok_or("place_footprint.rot is a number (degrees)")?;
        msg["orientation"] = json!({"value_degrees": deg});
    }
    let mut post = Map::new();
    if let Some(r) = o.get("ref").or_else(|| o.get("reference")) {
        post.insert("ref".into(), json!(r.as_str().ok_or("place_footprint.ref is text")?));
    }
    if let Some(val) = o.get("value") {
        post.insert("value".into(), json!(val.as_str().ok_or("place_footprint.value is text")?));
    }
    if let Some(fs) = o.get("fields") {
        if !fs.is_object() { return Err("place_footprint.fields is {name: text}".into()) }
        post.insert("fields".into(), fs.clone());
    }
    Ok((msg, post))
}

/// `$doc` and `$project` in a raw message stand for the open document and its project.
pub fn fill(msg: &mut Value, doc: &Value) {
    match msg {
        Value::String(s) if s == "$doc" => *msg = doc.clone(),
        Value::String(s) if s == "$project" => *msg = doc["project"].clone(),
        Value::Array(a) => a.iter_mut().for_each(|x| fill(x, doc)),
        Value::Object(o) => o.values_mut().for_each(|x| fill(x, doc)),
        _ => {}
    }
}
/// Compact a single raw KiCad item if its JSON exceeds `max_chars`.
pub fn compact_raw_item(raw: &Value, max_chars: usize) -> Value {
    let len = serde_json::to_string(raw).map(|s| s.len()).unwrap_or(0);
    if len <= max_chars { return raw.clone() }
    let k = kind_of(raw);
    if !k.is_empty() {
        let mut r = row(k, raw, false);
        if let Some(o) = r.as_object_mut() {
            o.insert("truncated_raw_bytes".into(), json!(len));
        }
        return r;
    }
    let mut out = Map::new();
    if let Some(t) = raw.get("@type").and_then(Value::as_str) { out.insert("@type".into(), json!(t)); }
    if let Some(id) = raw.get("id").and_then(|v| v.get("value")).and_then(Value::as_str) { out.insert("id".into(), json!(id)); }
    if let Some(n) = raw.get("name").and_then(Value::as_str) { out.insert("name".into(), json!(n)); }
    out.insert("truncated_raw_bytes".into(), json!(len));
    out.insert("note".into(), json!("raw item exceeded size limit"));
    Value::Object(out)
}

/// Truncate a string to at most `max_chars` characters, appending an ellipsis indicator.
fn clip_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    let rest = chars.count();
    if rest == 0 { head } else { format!("{head}... (+{rest} chars)") }
}

/// Cap a JSON array in place to at most `max_items` elements and `max_chars` serialized bytes, returning the omitted count.
fn cap_array_in_place(a: &mut Vec<Value>, max_items: usize, max_chars: usize, item_max: usize) -> usize {
    let total = a.len();
    let mut kept = Vec::with_capacity(total.min(max_items));
    let mut size = 2usize;
    for item in a.drain(..).take(max_items) {
        let item = if item_max > 0 { compact_raw_item(&item, item_max) } else { item };
        let ilen = serde_json::to_string(&item).map(|s| s.len()).unwrap_or(0) + 1;
        if size + ilen > max_chars && !kept.is_empty() { break }
        size += ilen;
        kept.push(item);
    }
    let omitted = total.saturating_sub(kept.len());
    *a = kept;
    omitted
}

/// A raw response made short: created and updated items as their ids and status, empties dropped,
/// and verbose arrays/blobs capped so a raw `ipc` op never overflows the tool-result limit.
pub fn brief(mut msg: Value) -> Value {
    for k in ["created_items", "updated_items"] {
        if let Some(a) = msg.get_mut(k).and_then(Value::as_array_mut) {
            for i in a.iter_mut() { let (id, st) = (i["item"]["id"]["value"].clone(), i["status"].clone()); *i = if st["code"] == "ISC_OK" { id } else { json!({"id": id, "status": st}) } }
        }
    }
    if msg["@type"] == "google.protobuf.Empty" { return json!({}) }
    if let Some(o) = msg.as_object_mut() { o.remove("header"); }
    // Bound raw IPC payloads (e.g. GetItems, GetItemsByNet, GetSchematicNetlist, GetNets, PlaceFootprintFromLibrary)
    let total_len = serde_json::to_string(&msg).map(|s| s.len()).unwrap_or(0);
    if total_len > IPC_RESULT_MAX_CHARS {
        if let Some(o) = msg.as_object_mut() {
            let keys: Vec<String> = o.keys().cloned().collect();
            let mut extra: Vec<(String, Value)> = vec![];
            for k in keys {
                if let Some(v) = o.get_mut(&k) {
                    match v {
                        Value::Array(a) => {
                            let orig = a.len();
                            let omitted = cap_array_in_place(a, CAP_ITEMS, IPC_RESULT_MAX_CHARS / 2, RAW_ITEM_MAX_CHARS);
                            if omitted > 0 {
                                extra.push((format!("{k}_total"), json!(orig)));
                                extra.push((format!("{k}_truncated"), json!(omitted)));
                            }
                        }
                        Value::String(s) if s.len() > 2048 => {
                            *s = clip_str(s, 1024);
                        }
                        Value::Object(_) => {
                            let vlen = serde_json::to_string(v).map(|s| s.len()).unwrap_or(0);
                            if vlen > RAW_ITEM_MAX_CHARS {
                                *v = compact_raw_item(v, RAW_ITEM_MAX_CHARS);
                            }
                        }
                        _ => {}
                    }
                }
            }
            for (k, v) in extra { o.insert(k, v); }
        }
    }
    msg
}

/// Recursively compact arrays and long strings inside a JSON value to fit within a budget.
fn shrink_value(v: &mut Value, max_arr: usize, max_str: usize, max_obj_chars: usize) {
    match v {
        Value::Array(a) => {
            if a.len() > max_arr {
                let omitted = a.len() - max_arr;
                a.truncate(max_arr);
                for x in a.iter_mut() { shrink_value(x, max_arr, max_str, max_obj_chars); }
                a.push(json!({"truncated": omitted}));
            } else {
                for x in a.iter_mut() { shrink_value(x, max_arr, max_str, max_obj_chars); }
            }
        }
        Value::Object(o) => {
            let keys: Vec<String> = o.keys().cloned().collect();
            let mut extra: Vec<(String, Value)> = vec![];
            for k in keys {
                if let Some(val) = o.get_mut(&k) {
                    match val {
                        Value::Array(a) if a.len() > max_arr => {
                            let orig = a.len();
                            a.truncate(max_arr);
                            for x in a.iter_mut() { shrink_value(x, max_arr, max_str, max_obj_chars); }
                            extra.push((format!("{k}_total"), json!(orig)));
                            extra.push((format!("{k}_truncated"), json!(orig - max_arr)));
                        }
                        Value::String(s) if s.chars().count() > max_str => {
                            *s = clip_str(s, max_str);
                        }
                        Value::Object(sub) => {
                            let slen = serde_json::to_string(sub).map(|s| s.len()).unwrap_or(0);
                            if max_obj_chars > 0 && slen > max_obj_chars && sub.len() > max_arr {
                                let orig = sub.len();
                                let keep: Vec<String> = sub.keys().take(max_arr).cloned().collect();
                                sub.retain(|sk, _| keep.contains(sk));
                                for x in sub.values_mut() { shrink_value(x, max_arr, max_str, max_obj_chars); }
                                extra.push((format!("{k}_total"), json!(orig)));
                                extra.push((format!("{k}_truncated"), json!(orig - sub.len())));
                            } else {
                                shrink_value(val, max_arr, max_str, max_obj_chars);
                            }
                        }
                        _ => shrink_value(val, max_arr, max_str, max_obj_chars),
                    }
                }
            }
            for (k, val) in extra { o.entry(k).or_insert(val); }
        }
        Value::String(s) if s.chars().count() > max_str => *s = clip_str(s, max_str),
        _ => {}
    }
}

/// Cap the final `kicad_edit` JSON response so its serialized length never exceeds `max_chars`.
/// When `spill_dir` is provided and truncation occurs, writes the full un-capped JSON to a temp file there
/// and records its path in `full_report_path`.
pub fn cap_response(out: &mut Value, max_chars: usize, spill_dir: Option<&std::path::Path>) {
    let raw_json = match serde_json::to_string(out) { Ok(s) => s, Err(_) => return };
    if raw_json.len() <= max_chars { return }

    // Best-effort spill of the full raw report so the agent can inspect it if needed
    let spilled = spill_dir.and_then(|dir| {
        let _ = std::fs::create_dir_all(dir);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = dir.join(format!("kicad-edit-{}-{nanos}.json", std::process::id()));
        std::fs::write(&p, &raw_json).ok()?;
        Some(p.to_string_lossy().into_owned())
    });
    if let Some(o) = out.as_object_mut() {
        o.insert("truncated".into(), json!(true));
        if let Some(p) = spilled { o.insert("full_report_path".into(), json!(p)); }
    }

    // Pass 1: compact verbose arrays/objects inside `results` and `nets`
    if let Some(o) = out.as_object_mut() {
        if let Some(res) = o.get_mut("results").and_then(Value::as_array_mut) {
            for r in res.iter_mut() { shrink_value(r, 8, 512, 2048); }
        }
        if let Some(nets) = o.get_mut("nets") { shrink_value(nets, 8, 128, 1024); }
    }
    if serde_json::to_string(out).map(|s| s.len()).unwrap_or(0) <= max_chars { return }

    // Pass 2: tighter compaction inside `results` and `nets`
    if let Some(o) = out.as_object_mut() {
        if let Some(res) = o.get_mut("results").and_then(Value::as_array_mut) {
            for r in res.iter_mut() { shrink_value(r, 2, 160, 512); }
        }
        if let Some(nets) = o.get_mut("nets") {
            let count = nets.as_object().map(|m| m.len()).unwrap_or(0);
            *nets = json!({"truncated": count});
        }
    }
    if serde_json::to_string(out).map(|s| s.len()).unwrap_or(0) <= max_chars { return }

    // Pass 3: cap `results` array itself (head + tail representative entries) until under `max_chars`
    if let Some(res) = out.get("results").and_then(Value::as_array).cloned() {
        let orig_len = res.len();
        let mut keep = orig_len.min(16);
        loop {
            let mut trimmed = Vec::new();
            if keep >= 2 && orig_len > keep {
                let head = keep / 2;
                let tail = keep - head;
                trimmed.extend(res[..head].iter().cloned());
                trimmed.extend(res[orig_len - tail..].iter().cloned());
            } else {
                trimmed.extend(res.iter().take(keep).cloned());
            }
            let omitted = orig_len.saturating_sub(trimmed.len());
            let mut candidate = out.clone();
            if let Some(co) = candidate.as_object_mut() {
                co.insert("results".into(), Value::Array(trimmed));
                if omitted > 0 {
                    co.insert("results_total".into(), json!(orig_len));
                    co.insert("results_truncated".into(), json!(omitted));
                }
            }
            if serde_json::to_string(&candidate).map(|s| s.len()).unwrap_or(0) <= max_chars || keep == 0 {
                *out = candidate;
                break;
            }
            keep /= 2;
        }
    }
    if serde_json::to_string(out).map(|s| s.len()).unwrap_or(0) <= max_chars { return }

    // Pass 4: extreme fallback if non-results fields (e.g. huge `person` or `check`) still push over `max_chars`
    if let Some(o) = out.as_object_mut() {
        for k in ["person", "schematic_lint", "check", "results"] {
            if let Some(v) = o.get_mut(k) { shrink_value(v, 2, 120, 256); }
            if serde_json::to_string(o).map(|s| s.len()).unwrap_or(0) <= max_chars { break }
        }
    }
}
/// The full command name of a short one (`GetItems`, or a wrong package before a right name).
pub fn full_type(ty: &str) -> String {
    let short = ty.rsplit('.').next().unwrap_or(ty);
    let pkg = match short {
        "GetNets" | "GetItemsByNet" | "GetItemsByNetClass" | "GetConnectedItems" | "GetNetClassForNets" | "RefillZones" | "GetBoardStackup" | "UpdateBoardStackup" | "GetBoardEnabledLayers" | "SetBoardEnabledLayers" | "GetBoardDesignRules" | "SetBoardDesignRules"
            | "GetCustomDesignRules" | "SetCustomDesignRules" | "GetBoardOrigin" | "SetBoardOrigin" | "GetPadShapeAsPolygon" | "FlipItems" | "PlaceFootprintFromLibrary" | "GetBoardBoundingBox" | "ImportNetlist" | "GetGraphicsDefaults" => B,
        "GetSchematicHierarchy" | "GetSchematicNetlist" | "PlaceSymbolFromLibrary" => S,
        "EditCustomRules" | "GetNotices" | "GetAgentChanges" | "UndoAgentChange" => "kiapi.backplane.coedit.",
        "SketchRoute" | "GetCapabilities" | "OptimizeTracks" => "kiapi.backplane.",
        "GetItems" | "GetItemsById" | "CreateItems" | "UpdateItems" | "DeleteItems" | "BeginCommit" | "EndCommit" | "OpenDocument" | "CloseDocument" | "RevertDocument" | "SaveDocument" | "GetOpenDocuments" | "GetNetClasses" | "SetNetClasses"
            | "GetNetClassAssignments" | "SetNetClassAssignments" | "GetBoundingBox" | "GetTitleBlockInfo" | "SetTitleBlockInfo" | "GetPageSettings" | "SetPageSettings" | "GetTextVariables" | "SetTextVariables" | "ReloadLibrary" | "LoadAllLibraries" | "GetLibraryStatuses" | "GetVersion" | "Ping" => C,
        _ => return ty.to_string(),
    };
    format!("{pkg}{short}")
}

// ---- the driver ------------------------------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Refills {
    all: bool,
    zones: Vec<Value>,
}

impl Refills {
    fn merge(&mut self, staged: Self) {
        self.all |= staged.all;
        if self.all {
            self.zones.clear();
        } else if self.zones.is_empty() {
            self.zones = staged.zones;
        } else {
            for id in staged.zones {
                if !self.zones.contains(&id) { self.zones.push(id); }
            }
        }
    }
}

struct Run<'a> { c: &'a dyn Call, path: String, doc: Value, board: bool, closed: bool, commit: Option<Value>, sheets: Option<Vec<(String, Value)>>, wrote: bool, cache: std::collections::HashMap<String, Vec<(Value, Value)>>,
    /// The commit's name, any earlier commit split state, any KIIDs left ambiguous after an incomplete rollback, and each new symbol as KiCad itself places it (by its add entry's text).
    message: String, split_state: batch::SplitState, ambiguous_retained: Vec<String>, templates: std::collections::HashMap<String, Value>,
    /// The root schematic's folder and the files of the sheets this call made (absolute).
    dir: String, new_sheets: Vec<String>,
    /// The call is one stackup op and nothing else, and it saves: nothing of the call is in KiCad's memory, so a KiCad that cannot write
    /// a stackup may be answered through the saved file (`stackup_by_file`). Else why not.
    stackup_file: Result<(), &'static str>,
    /// A live layer or stackup change cannot be rolled back by CMA_DROP.
    stackup_unconfirmed: bool,
    /// EndCommit consumed the ID. A later no-op drop cannot confirm its outcome.
    commit_unconfirmed: bool,
    /// The new symbols of this call by reference (their templates: where their pins are), the parts it added or exchanged (the answer names
    /// their nets), whether LoadAllLibraries was sent (once; headless it starts a load, the live editor refuses it), and how long apart a
    /// library's status is asked while it loads.
    planned: std::collections::HashMap<String, Value>, added: Vec<String>, lib_kicked: bool, lib_step: std::time::Duration,
    /// The highest #PWR number in use (new power symbols count on from it).
    pwr: Option<u64>,
    /// The nets and references this call worked on (the check's `new` is about these), and whether something it did has no such list.
    touched: Vec<String>, touch_all: bool,
    /// The runtime has the fork's fixed item API (`FIELD_FIXES`), and the fields the next update sends alone (a footprint's value or reference).
    field_fixes: bool, only: Vec<&'static str>,
    /// Where a pad stood before its footprint was exchanged in this call (net, x, y): an old track's end there is cut back when the part is routed.
    vacated: Vec<(String, f64, f64)>,
    /// What the saved sheet files must show (reference, property, text), and how many updates KiCad deferred (the person is editing those items).
    expect: Vec<(String, String, String)>, deferred: usize,
    /// Only committed or immediate changes can require a refill during recovery.
    refill: Refills,
    /// Follows the active item commit through CMA_COMMIT or CMA_DROP.
    staged_refill: Refills,
    /// A failed mid-batch fill must not let split-commit recovery save stale copper.
    refill_failed: bool,
    /// Schematic `add` quality tracking for wall-of-labels lint.
    sch_added: bool, symbols_added: usize, pin_stubs_added: usize, explicit_wires_added: usize,
    /// Per-step timeouts and overall wall-clock deadline for this `kicad_edit` call.
    timeouts: Timeouts, deadline: std::time::Instant,
    /// This call's place among the hub's calls with a commit on its KiCad editor (`live_commits`), from its first BeginCommit.
    live: Option<Live>,
    /// The open commit made items KiCad's reads do not show until it ends (an add, a placement, a raw write), and the footprints it updated:
    /// KiCad stages a footprint's update as the old one removed and a new one added under its id, so a read shows the old one (an update of
    /// any other item changes it in place).
    staged: bool, replaced: std::collections::HashSet<String> }
/// A footprint's pads, in its file's order.
fn footprint_pads(fp: &Value) -> Vec<&Value> { fp["definition"]["items"].as_array().into_iter().flatten().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Pad"))).collect() }
/// The pad number a footprint swap lines the new footprint up on (Kestrel report 05): one both footprints have, once each, so the two
/// anchor pads are the same pad of the part: "1", else the first such number in natural order (A1, A9, A12, B1). None when they share
/// none: the new footprint keeps the old origin. (Each side's first pad in file order was taken before: a board's NPTH "" against the
/// library's A1, and the part moved.)
fn swap_anchor(old: &Value, new: &Value) -> Option<String> {
    let once = |fp: &Value| { let mut m: std::collections::HashMap<String, usize> = Default::default(); for p in footprint_pads(fp) { *m.entry(p["number"].as_str().unwrap_or("").to_string()).or_default() += 1 } m };
    let (a, b) = (once(old), once(new));
    let mut both: Vec<&String> = a.iter().filter(|(n, c)| !n.is_empty() && **c == 1 && b.get(*n) == Some(&1)).map(|(n, _)| n).collect();
    if both.iter().any(|n| *n == "1") { return Some("1".into()) }
    both.sort_by(|x, y| natural(x, y)); both.first().map(|n| n.to_string())
}
/// Text order with each run of digits compared as a number ("A9" before "A12").
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    fn runs(s: &str) -> Vec<(bool, &str)> { let mut v = vec![]; let mut st = 0; let bs = s.as_bytes();
        for i in 1..=bs.len() { if i == bs.len() || bs[i].is_ascii_digit() != bs[st].is_ascii_digit() { v.push((bs[st].is_ascii_digit(), &s[st..i])); st = i } } v }
    let (x, y) = (runs(a), runs(b));
    for (p, q) in x.iter().zip(&y) {
        let o = if p.0 && q.0 { let (p, q) = (p.1.trim_start_matches('0'), q.1.trim_start_matches('0')); p.len().cmp(&q.len()).then(p.cmp(q)) } else { p.1.cmp(q.1) };
        if o != std::cmp::Ordering::Equal { return o }
    }
    x.len().cmp(&y.len()).then(a.cmp(b))
}
/// Rows a change answers with: what the items are now, so nothing is read again to check it.
/// What `from_library` does next after KiCad answered "not found": wait for the library, ask once more at once, or give up (its words, or
/// empty for KiCad's own "not found").
#[derive(Debug, PartialEq)] enum LibStep { Wait, Retry, Fail(String) }
/// Polls of a library's status, each `lib_step` (500 ms) apart: at most 60 s in all; a library neither loaded nor loading, with no load of
/// its kind in flight, is given up after 3 s (a cancelled, hidden or never-queued row); a KiCad without GetLibraryStatuses is asked 21 times
/// (10.5 s), as before.
const LIB_POLLS: u32 = 120;
const LIB_IDLE: u32 = 6;
const LIB_LEGACY: u32 = 21;
/// One library's wait in one `from_library`: a second library in the same edit gets its own.
#[derive(Default)] struct LibWait { polls: u32, idle: u32, loaded: bool }
impl LibWait {
    /// `seen`: this library's status and error (None: not in KiCad's tables) and whether any library of its kind is loading; None when
    /// KiCad cannot say (GetLibraryStatuses unknown).
    fn next(&mut self, nick: &str, seen: Option<(Option<(String, String)>, bool)>) -> LibStep {
        self.polls += 1;
        let Some((mine, loading)) = seen else { return if self.polls < LIB_LEGACY { LibStep::Wait } else { LibStep::Fail("the library did not load".into()) } };
        let Some((status, error)) = mine else { return LibStep::Fail(format!("KiCad's library tables have no library `{nick}`")) };
        let late = || LibStep::Fail(format!("the library `{nick}` did not finish loading within 60 s (it is {status})"));
        match status.as_str() {
            // loaded: asked once more (it may have loaded between the two questions), then KiCad's "not found" stands
            "LLS_LOADED" => if std::mem::replace(&mut self.loaded, true) { LibStep::Fail(String::new()) } else { LibStep::Retry },
            "LLS_ERROR" => LibStep::Fail(format!("the library `{nick}` failed to load{}", if error.is_empty() { String::new() } else { format!(": {error}") })),
            "LLS_LOADING" => { self.idle = 0; if self.polls >= LIB_POLLS { late() } else { LibStep::Wait } }
            // not reached yet (a library queued in a load in flight has no status of its own until a worker takes it: INVALID), or nothing will
            _ => {
                if loading { self.idle = 0 } else { self.idle += 1 }
                if self.idle >= LIB_IDLE { LibStep::Fail(format!("the library `{nick}` is not loaded ({status}) and KiCad is loading no library")) }
                else if self.polls >= LIB_POLLS { late() } else { LibStep::Wait }
            }
        }
    }
}
/// From GetLibraryStatuses: the status and error of `nick` of kind `lt` (LT_FOOTPRINT, LT_SYMBOL: a symbol and a footprint library may
/// share a nickname; the project's row over the global one) and whether any library of either kind is loading (one thread pool loads both).
fn lib_seen(r: &Value, nick: &str, lt: &str) -> (Option<(String, String)>, bool) {
    const NAMES: [&str; 5] = ["LLS_UNKNOWN", "LLS_INVALID", "LLS_LOADING", "LLS_LOADED", "LLS_ERROR"];
    let st = |e: &Value| -> String { match &e["status"] { Value::String(s) => s.clone(), Value::Number(n) => NAMES.get(n.as_u64().unwrap_or(0) as usize).unwrap_or(&NAMES[0]).to_string(), _ => NAMES[0].into() } };
    let all: Vec<&Value> = r["libraries"].as_array().into_iter().flatten().collect();
    let loading = all.iter().any(|e| st(e) == "LLS_LOADING");
    const KINDS: [&str; 4] = ["LT_UNKNOWN", "LT_SYMBOL", "LT_FOOTPRINT", "LT_DESIGN_BLOCK"];
    let kind = |e: &Value| -> String { match &e["entry"]["type"] { Value::String(s) => s.clone(), Value::Number(n) => KINDS.get(n.as_u64().unwrap_or(0) as usize).unwrap_or(&KINDS[0]).to_string(), _ => KINDS[0].into() } };
    let mine: Vec<&&Value> = all.iter().filter(|e| e["entry"]["nickname"] == nick && kind(e) == lt).collect();
    let pick = mine.iter().find(|e| e["entry"]["scope"] == "LTS_PROJECT").or(mine.first());
    (pick.map(|e| (st(e), e["error_message"].as_str().unwrap_or("").to_string())), loading)
}

const SHOWN: usize = 24;
/// The row kind of one of KiCad's own items, by its type.
fn kind_of(raw: &Value) -> &'static str {
    match raw["@type"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("") {
        "BoardGraphicShape" => "shape", "BoardText" | "SchematicText" => "text",
        "Track" => "track", "Arc" => "arc", "Via" => "via", "Zone" => "zone", "FootprintInstance" => "footprint", "SchematicSymbolInstance" => "symbol", "SchematicLine" => "wire",
        "LocalLabel" | "GlobalLabel" | "HierarchicalLabel" => "label", "Junction" => "junction", "NoConnectMarker" | "NoConnect" => "no_connect", "SheetSymbol" => "sheet", _ => "",
    }
}

pub mod describe;
/// The rows of the ops that live in modules of their own (`describe::all`): what `describe` lists and `verb` knows beyond `describe::OPS`.
pub const EXTRA: &[&[describe::OpDoc]] = &[describe::STACKUP, describe::LIBRARY];
/// Every verb the dispatcher runs, in the order an op's keys are looked through: `describe`, the registry's (`describe::OPS`), the modules'.
fn verbs() -> impl Iterator<Item = &'static str> { std::iter::once(describe::DESCRIBE.name).chain(describe::OPS.iter().map(|d| d.name)).chain(EXTRA.iter().flat_map(|s| s.iter().map(|d| d.name))) }
/// The verbs as an error lists them.
fn all_ops() -> String { verbs().collect::<Vec<_>>().join(", ") }
/// How the error of a stackup that reached the file but not KiCad begins (the call's error wrapper must not add "nothing was saved").
const STACKUP_FILE_WRITTEN: &str = "the stackup was written to the saved board file";
/// The registry row of a verb.
fn op_doc(v: &str) -> Option<&'static describe::OpDoc> { describe::all(EXTRA).find(|d| d.name == v) }
/// What an op object that names no verb is told: the nearest verb, the valid ones, and the describe call.
fn unknown_op(op: &Value) -> String { let keys: Vec<&str> = op.as_object().into_iter().flat_map(|o| o.keys().map(String::as_str)).collect(); describe::unknown_op(&keys, &verbs().collect::<Vec<_>>()) }
mod route;
mod placement;
fn verb(op: &Value) -> &'static str { op.as_object().and_then(|o| verbs().find(|v| o.contains_key(*v))).unwrap_or("") }
/// A selector from an op's target: an object as it is; text or a list of texts are references of the document's parts.
fn selector(target: &Value, board: bool) -> Value {
    if target.is_object() { let mut t = target.clone(); if t["kind"].is_null() { t["kind"] = json!(if board { "footprint" } else { "symbol" }) } t }
    else { json!({"kind": if board { "footprint" } else { "symbol" }, "ref": target}) }
}
fn status_bad(r: &Value, key: &str) -> Option<String> {
    r[key].as_array().into_iter().flatten().find_map(|i| { let c = i["status"]["code"].as_str().unwrap_or(""); (!matches!(c, "ISC_OK" | "ISC_DEFERRED" | "")).then(|| format!("{c} {}", i["status"]["error_message"].as_str().unwrap_or(""))) })
}

impl Run<'_> {
    async fn open(c: &dyn Call, path: &str) -> Result<Value, String> {
        let ty = if path.ends_with(".kicad_pcb") { "DOCTYPE_PCB" } else if path.ends_with(".kicad_sch") { "DOCTYPE_SCHEMATIC" } else { return Err("path is the board (.kicad_pcb) or the schematic (.kicad_sch) to edit".into()) };
        if let Ok(r) = c.call(&format!("{C}GetOpenDocuments"), json!({"type": ty})).await {
            if let Some(d) = r["documents"].as_array().and_then(|docs| crate::agents::design::match_open_document(docs, path, ty)) {
                return Ok(d);
            }
        }
        let doc = c.call(&format!("{C}OpenDocument"), json!({"type": ty, "path": path})).await?["document"].clone();
        crate::agents::design::match_open_document(std::slice::from_ref(&doc), path, ty)
            .ok_or_else(|| format!("OpenDocument for {path} returned a different document ({})", doc["board_filename"].as_str().unwrap_or("unnamed")))
    }
    fn header(&self, sheet: &Value) -> Value { let mut d = self.doc.clone(); if !sheet.is_null() { d["sheet_path"] = sheet.clone() } json!({"document": d}) }
    async fn sheets(&mut self) -> Result<Vec<(String, Value)>, String> {
        if self.sheets.is_none() {
            fn walk(n: &Value, out: &mut Vec<(String, Value)>) { out.push((n["path"]["path_human_readable"].as_str().unwrap_or("/").into(), json!({"path": n["path"]["path"].clone()}))); for k in n["children"].as_array().into_iter().flatten() { walk(k, out) } }
            let h = self.c.call(&format!("{S}GetSchematicHierarchy"), json!({"document": self.doc})).await?; let mut v = vec![];
            for t in h["top_level_sheets"].as_array().into_iter().flatten() { walk(t, &mut v) }
            self.sheets = Some(v);
        }
        Ok(self.sheets.clone().unwrap_or_default())
    }
    /// An explicit sheet, including "/", resolves to its exact hierarchy path. Omission keeps the default.
    async fn sheet(&mut self, name: &Value) -> Result<Value, String> {
        let Some(n) = name.as_str().filter(|_| !self.board) else { return Ok(Value::Null) };
        let all = self.sheets().await?;
        let mut found = all.iter().filter(|(h, _)| h.trim_matches('/') == n.trim_matches('/')
            || (!n.contains('/') && h.trim_matches('/').rsplit('/').next() == Some(n)));
        let Some((_, p)) = found.next() else { return Err(format!("no sheet `{n}`: {}", all.iter().map(|(h, _)| h.as_str()).collect::<Vec<_>>().join(", "))) };
        if found.next().is_some() { return Err(format!("ambiguous sheet `{n}`. Give its full path")) }
        if p["path"].as_array().is_none_or(Vec::is_empty) { return Err(format!("KiCad returned no sheet path for `{n}`")) }
        Ok(p.clone())
    }
    /// Every raw item of a kind, with the sheet it is on (Null on a board; a symbol's own path).
    async fn items(&mut self, kind: &str) -> Result<Vec<(Value, Value)>, String> {
        if let Some(v) = self.cache.get(kind) { return Ok(v.clone()) }
        let (types, board) = kind_types_for(kind, self.board).ok_or(format!("unknown kind `{kind}` ({KINDS})"))?;
        if board != self.board { return Err(format!("`{kind}` is a {} kind; this document is the {}", if board { "board" } else { "schematic" }, if self.board { "board" } else { "schematic" })) }
        let mut out = vec![];
        if self.board || kind == "symbol" {
            let r = self.c.call(&format!("{C}GetItems"), json!({"header": self.header(&Value::Null), "types": types})).await?;
            for i in r["items"].as_array().into_iter().flatten() { let sheet = if kind == "symbol" { json!({"path": i["path"]["path"].clone()}) } else { Value::Null }; out.push((i.clone(), sheet)) }
        } else {
            for (_, p) in self.sheets().await? {
                let r = self.c.call(&format!("{C}GetItems"), json!({"header": self.header(&p), "types": types})).await?;
                for i in r["items"].as_array().into_iter().flatten() { out.push((i.clone(), p.clone())) }
            }
        }
        self.cache.insert(kind.into(), out.clone());
        Ok(out)
    }
    /// Called after committing edits, before reading copper islands or saving.
    /// A route that adds or removes copper will schedule another fill.
    async fn refill_pending(&mut self) -> Result<(), String> {
        if self.refill.all {
            self.refill.zones.clear();
            self.refill_every_zone().await?;
            // Even in embedded mode, where we named each fillable zone.
            self.refill.all = false;
        } else if !self.refill.zones.is_empty() {
            let ids = std::mem::take(&mut self.refill.zones);
            self.refill_zones(ids).await?;
        }
        Ok(())
    }
    /// Automatic post-commit refill. Keep the named-zone workaround for older
    /// embedded editors that deferred FillAllZones past the save (#1224).
    async fn refill_every_zone(&mut self) -> Result<(), String> {
        if self.c.served() != Some(super::ipc::EMBEDDED) { return self.refill_zones(vec![]).await }
        self.cache.remove("zone");
        let ids: Vec<Value> = self.items("zone").await?.iter().map(|(z, _)| z).filter(|z| fillable(z))
            .map(|z| json!({"value": z["id"]["value"].clone()})).collect();
        if ids.is_empty() { return Ok(()) }
        self.refill_zones(ids).await
    }
    /// An explicit refill-all must reach KiCad as an empty list. The pinned
    /// handler also regenerates teardrops and generators within that request.
    async fn refill_zones(&mut self, ids: Vec<Value>) -> Result<(), String> {
        self.c.call(&format!("{B}RefillZones"), json!({"board": self.doc, "zones": ids})).await?;
        self.refilled(&ids);
        Ok(())
    }
    /// Consume only the work this fill covered. A raw fill can run during a
    /// commit and see in-place edits (e.g. a moved footprint). Those zones
    /// must be refreshed even if the item commit is subsequently dropped.
    fn refilled(&mut self, ids: &[Value]) {
        self.cache.clear();
        if ids.is_empty() {
            self.refill = self.staged_refill.clone();
        } else if !self.refill.all {
            self.refill.zones.retain(|id| !ids.contains(id));
            for id in ids {
                if self.staged_refill.all || self.staged_refill.zones.contains(id) {
                    self.refill.zones.push(id.clone());
                }
            }
        }
    }
    /// The raw items a selector picks, each with its sheet.
    async fn pick(&mut self, sel: &Value) -> Result<Vec<(Value, Value)>, String> {
        let kind = sel["kind"].as_str().unwrap_or("").to_string();
        // Sheet names are literal, never globs. Compare instance paths even for symbols
        // whose human-readable path was omitted, so they cannot leak into a root clear.
        let mut filter = sel.clone();
        let target = if !self.board && !sel["sheet"].is_null() {
            if !sel["sheet"].is_string() { return Err("sheet must name one sheet".into()) }
            filter.as_object_mut().unwrap().remove("sheet");
            Some(self.sheet(&sel["sheet"]).await?)
        } else { None };
        Ok(self.items(&kind).await?.into_iter().filter(|(raw, sheet)| {
            target.as_ref().is_none_or(|p| p == sheet) && matches(&filter, &row(&kind, raw, true))
        }).collect())
    }
    async fn begin(&mut self) -> Result<(), String> {
        self.begin_update().await?;
        self.staged = true;
        Ok(())
    }
    async fn begin_update(&mut self) -> Result<(), String> {
        if self.commit.is_none() { self.commit = Some(self.begin_commit().await?) }
        self.wrote = true; self.cache.clear(); Ok(())
    }
    /// BeginCommit, its id; never a commit left open in KiCad under the hub's client (Kestrel report 03). One whose outcome is unknown
    /// (`begin_unknown`) is followed by a CMA_DROP, which KiCad takes after it: what it opens late is dropped. KiCad's "already has a commit in
    /// progress" with no commit of this call's open is potentially stale: dropped and begun once more, when nothing else of the
    /// hub's can hold it (`Live::reserve_cleanup`, `raw_commit_open`: the one writer per document is this call, and headless or not it is the only
    /// commit of the hub's on this editor). Each error says what was done.
    async fn begin_commit(&mut self) -> Result<Value, String> {
        if self.live.is_none() {
            let key = { let routed = self.c.routed(&self.path); let pro = super::ipc::pro_of(&routed);
            format!("{}|{}", if pro.is_empty() { std::path::Path::new(&routed).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or(routed.clone()) } else { pro }, if self.board { "pcb" } else { "sch" }) };
            self.live = Some(Live::new(key)?);
        }
        let msg = json!({"header": self.header(&Value::Null)});
        let e = match self.c.call(&format!("{C}BeginCommit"), msg.clone()).await { Ok(r) => return Ok(r["id"].clone()), Err(e) => e };
        if begin_unknown(&e) { return Err(format!("{e}. {}", self.drop_stale(false).await)) }
        if !e.contains("already has a commit in progress") || self.commit.is_some() { return Err(e) }
        let dropped = self.drop_stale(true).await;
        if !dropped.starts_with(DROPPED) { return Err(format!("{e}. {dropped}")) }
        match self.c.call(&format!("{C}BeginCommit"), msg).await {
            Ok(r) => Ok(r["id"].clone()),
            Err(e2) if begin_unknown(&e2) => Err(format!("{e}. {dropped}, but BeginCommit again: {e2}. {}", self.drop_stale(false).await)),
            Err(e2) => Err(format!("{e}. {dropped}, but BeginCommit again: {e2}")),
        }
    }
    /// EndCommit CMA_DROP with no id (KiCad drops whatever this client has open in the editor), within the cleanup bound, when no other
    /// call of the hub can hold that commit: what was done, in words. `stale`: KiCad said a commit is in progress (else: a BeginCommit's
    /// outcome is unknown).
    async fn drop_stale(&mut self, stale: bool) -> String {
        let what = if stale { "the commit KiCad has open under this hub's client" } else { "any commit this BeginCommit opens late" };
        if !self.live.as_ref().is_some_and(Live::reserve_cleanup) || self.c.raw_commit_open() {
            return format!("{what} was not dropped: another edit of this hub has a commit open on this document's KiCad and could own it; send this edit again once that one has ended")
        }
        let ty = format!("{C}EndCommit"); let end = self.c.call(&ty, json!({"header": self.header(&Value::Null), "action": "CMA_DROP"}));
        match tokio::time::timeout(self.timeouts.cleanup, end).await {
            Ok(Ok(_)) if stale => format!("{DROPPED}: an earlier edit that failed had left it open, and its changes were never saved"),
            Ok(Ok(_)) => "The commit it opened was dropped (EndCommit CMA_DROP): nothing of this edit is left open in KiCad".into(),
            Ok(Err(d)) if d.contains("does not has a commit") || d.contains("does not have a commit") => if stale { format!("{what} had ended meanwhile") } else { "No commit was left open in KiCad (a CMA_DROP found none)".into() },
            Ok(Err(d)) => format!("A CMA_DROP of {what} failed ({d}); if the next edit says a commit is in progress, it is dropped then"),
            Err(_) => format!("CMA_DROP of {what} timed out after {}. Cleanup is unconfirmed", fmt_dur(self.timeouts.cleanup)),
        }
    }
    async fn end(&mut self, action: &str, message: &str) -> Result<(), String> {
        let staged = std::mem::take(&mut self.staged_refill);
        let Some(id) = self.commit.take() else { return Ok(()) };
        self.staged = false; self.replaced.clear();
        self.c.call(&format!("{C}EndCommit"), json!({"header": self.header(&Value::Null), "id": id, "action": action, "message": message})).await
            .inspect_err(|_| self.commit_unconfirmed = true)?;
        if action == "CMA_COMMIT" { self.refill.merge(staged); }
        Ok(())
    }
    /// One thing placed by KiCad from its library in a commit that is dropped: the item as KiCad makes it (a symbol's reference and value where
    /// the library has them, a footprint's pads where they land). KiCad answers "not found" both for an item its library lacks and for one
    /// whose library has not loaded yet: the library's own status (GetLibraryStatuses) tells them apart, per library (LibWait). In the live
    /// editor a full load another started (the person's Choose Symbol, Fix 1 of bp.13.2 b5) ends KiCad's on-demand loads of single libraries
    /// until it reaches them (~13 s); LoadAllLibraries is refused there and only starts a load headless.
    async fn from_library(&mut self, ty: &str, msg: Value) -> Result<Value, String> {
        let nick = msg["lib_id"]["library_nickname"].as_str().unwrap_or("").to_string();
        let lt = if ty.ends_with("PlaceSymbolFromLibrary") { "LT_SYMBOL" } else { "LT_FOOTPRINT" };
        let lib_deadline = (std::time::Instant::now() + self.timeouts.lib_wait).min(self.deadline);
        let mut wait = LibWait::default();
        loop {
            if std::time::Instant::now() >= lib_deadline {
                return Err(format!("library load for `{nick}` timed out after {}", fmt_dur(self.timeouts.lib_wait)));
            }
            let id = self.begin_commit().await?;
            let made = self.c.call(ty, msg.clone()).await;
            self.c.call(&format!("{C}EndCommit"), json!({"header": self.header(&Value::Null), "id": id, "action": "CMA_DROP"})).await
                .inspect_err(|_| self.commit_unconfirmed = true)?;
            let e = match made { Ok(v) => return Ok(v["item"].clone()), Err(e) if e.contains("not found") => e, Err(e) => return Err(e) };
            if !self.lib_kicked { self.lib_kicked = true; let _ = self.c.call(&format!("{C}LoadAllLibraries"), json!({})).await; }
            // both kinds: they load on one thread pool, and the symbol load (Choose Symbol's first) can hold every worker while the
            // footprint rows wait their turn, INVALID with no footprint row LOADING
            let seen = self.c.call(&format!("{C}GetLibraryStatuses"), json!({"types": ["LT_SYMBOL", "LT_FOOTPRINT"], "scope": "LTS_BOTH"})).await.ok().map(|r| lib_seen(&r, &nick, lt));
            match wait.next(&nick, seen) {
                LibStep::Wait => {
                    let rem = lib_deadline.saturating_duration_since(std::time::Instant::now());
                    if rem.is_zero() { return Err(format!("{e}; library load for `{nick}` timed out after {}", fmt_dur(self.timeouts.lib_wait))); }
                    tokio::time::sleep(self.lib_step.min(rem)).await;
                }
                LibStep::Retry => {}
                LibStep::Fail(why) => return Err(if why.is_empty() { e } else { format!("{e}; {why}") }),
            }
        }
    }
    /// Place one item from a library inside the active commit (unlike `from_library`, this keeps the placed item),
    /// waiting out any library load in flight via `GetLibraryStatuses` / `LibWait`.
    async fn place_from_library(&mut self, ty: &str, msg: Value) -> Result<Value, String> {
        let nick = msg["lib_id"]["library_nickname"].as_str().unwrap_or("").to_string();
        let lt = if ty.ends_with("PlaceSymbolFromLibrary") { "LT_SYMBOL" } else { "LT_FOOTPRINT" };
        let lib_deadline = (std::time::Instant::now() + self.timeouts.lib_wait).min(self.deadline);
        let mut wait = LibWait::default();
        loop {
            if std::time::Instant::now() >= lib_deadline {
                return Err(format!("library load for `{nick}` timed out after {}", fmt_dur(self.timeouts.lib_wait)));
            }
            let made = self.c.call(ty, msg.clone()).await;
            let e = match made { Ok(v) => return Ok(v["item"].clone()), Err(e) if e.contains("not found") => e, Err(e) => return Err(e) };
            if !self.lib_kicked { self.lib_kicked = true; let _ = self.c.call(&format!("{C}LoadAllLibraries"), json!({})).await; }
            let seen = self.c.call(&format!("{C}GetLibraryStatuses"), json!({"types": ["LT_SYMBOL", "LT_FOOTPRINT"], "scope": "LTS_BOTH"})).await.ok().map(|r| lib_seen(&r, &nick, lt));
            match wait.next(&nick, seen) {
                LibStep::Wait => {
                    let rem = lib_deadline.saturating_duration_since(std::time::Instant::now());
                    if rem.is_zero() { return Err(format!("{e}; library load for `{nick}` timed out after {}", fmt_dur(self.timeouts.lib_wait))); }
                    tokio::time::sleep(self.lib_step.min(rem)).await;
                }
                LibStep::Retry => {}
                LibStep::Fail(why) => return Err(if why.is_empty() { e } else { format!("{e}; {why}") }),
            }
        }
    }
    async fn symbol_template(&mut self, it: &Value, sheet: &Value) -> Result<Value, String> {
        let v = &it["symbol"]; let lib = v["lib"].as_str().unwrap_or(""); let (nick, entry) = lib.split_once(':').ok_or("symbol.lib is Library:Symbol")?; let (mx, my) = sym_mirror(v)?;
        let mut msg = json!({"header": self.header(sheet), "lib_id": {"library_nickname": nick, "entry_name": entry}, "position": point(&v["at"], "at")?, "orientation": format!("SSO_{}", v["rot"].as_i64().unwrap_or(0)), "unit": {"unit": v["unit"].as_u64().unwrap_or(1)}});
        if let Some(r) = v["ref"].as_str() { msg["reference"] = json!(r) }
        let mut t = self.from_library(&format!("{S}PlaceSymbolFromLibrary"), msg).await.map_err(|e| format!("symbol {lib}: {e}"))?;
        // PlaceSymbolFromLibrary takes no mirror: the placement is given it, so its pins (what wires join) and the item sent are mirrored
        if mx { t["transform"]["mirror_x"] = json!(true) } if my { t["transform"]["mirror_y"] = json!(true) }
        if hollow(&t) && v["allow_empty"].as_bool() != Some(true) { return Err(format!("symbol {lib}: the template KiCad placed is empty: its definition has no pins and nothing drawn, only fields ({}). {HOLLOW}", fields_named(&t))) }
        Ok(t)
    }
    /// A point given as a pin, "U7.3" (by number, or by the pin's name): where a wire joins that pin.
    async fn pin(&mut self, name: &str) -> Result<(String, String, (f64, f64), (f64, f64)), String> {
        let (r, p) = name.rsplit_once('.').ok_or(format!("`{name}` is not a point [x, y] or a pin REF.PIN"))?;
        if !self.added.iter().any(|a| a == r) { self.added.push(r.to_string()) }
        let mut pins: Vec<(String, String, (f64, f64), (f64, f64))> = self.planned.get(r).map(sym_pins).unwrap_or_default();
        if pins.is_empty() { pins = self.items("symbol").await?.iter().filter(|(s, _)| text2(&s["reference_field"]) == r).flat_map(|(s, _)| sym_pins(s)).collect(); if pins.is_empty() { return Err(format!("no symbol `{r}` (for the pin `{name}`)")) } }
        pins.iter().find(|x| x.0 == p).or_else(|| pins.iter().find(|x| x.1 == p)).cloned().ok_or(format!("{r} has no pin `{p}`: {}", pins.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")))
    }
    /// One `add` with every new symbol placed once by KiCad (its template), pins given as points resolved ("U7.3" in a wire, a label's `at`),
    /// and a symbol's `pins: {pin: net}` made into what joins each pin to its net: a short wire and the net's power symbol (`power:GND`),
    /// or a label where the power library has no such symbol.
    async fn expand(&mut self, op: &Value, list: Vec<Value>) -> Result<Vec<Value>, String> {
        let mut out = vec![];
        for mut it in list {
            let sheet = self.sheet(if it["sheet"].is_null() { &op["sheet"] } else { &it["sheet"] }).await?;
            // pins as points
            if it["wire"].is_array() { let mut pts: Vec<Value> = vec![]; let named = it["wire"].as_array().unwrap().iter().any(Value::is_string);
                for w in it["wire"].as_array().unwrap().clone() { let q = match w.as_str() { Some(n) => { let p = self.pin(n).await?.2; json!([p.0, p.1]) } None => w };
                    // between pins a wire runs square: a corner where the two ends share neither x nor y
                    if named { if let (Some((ax, ay)), Some((bx, by))) = (pts.last().and_then(pair), pair(&q)) { if (ax - bx).abs() > 1e-6 && (ay - by).abs() > 1e-6 { pts.push(json!([bx, ay])) } } }
                    pts.push(q) }
                it["wire"] = json!(pts) }
            for k in ["label", "symbol"] { if let Some(n) = it[k]["at"].as_str().map(str::to_string) { let p = self.pin(&n).await?.2; it[k]["at"] = json!([p.0, p.1]) } }
            for k in ["junction", "no_connect"] { if let Some(n) = it[k].as_str().map(str::to_string) { let p = self.pin(&n).await?.2; it[k] = json!([p.0, p.1]) } }
            if raw_by_lib(&it) {
                // as a `symbol` entry: KiCad's own placement of it (its body, pins and the part's fields), the raw item's keys over that
                let id = &it["definition"]["id"]; let at = [mm(&it["position"]["x_nm"]), mm(&it["position"]["y_nm"])];
                let mut entry = json!({"symbol": {"lib": format!("{}:{}", id["library_nickname"].as_str().unwrap_or(""), id["entry_name"].as_str().unwrap_or("")), "at": at,
                    "rot": sso(&it["transform"]["orientation"]), "unit": it["unit"]["unit"].as_u64().unwrap_or(1), "allow_empty": it["allow_empty"].as_bool().unwrap_or(false)}});
                let rf = it["reference_field"]["text"]["text"].as_str().filter(|r| !r.is_empty()).map(str::to_string);
                if let Some(r) = &rf { entry["symbol"]["ref"] = json!(r) }
                match (it["transform"]["mirror_x"].as_bool() == Some(true), it["transform"]["mirror_y"].as_bool() == Some(true)) { (true, false) => entry["symbol"]["mirror"] = json!("x"), (false, true) => entry["symbol"]["mirror"] = json!("y"), _ => {} }
                let t = self.symbol_template(&entry, &sheet).await?;
                if let Some(r) = rf { self.planned.insert(r, t.clone()); }
                // KiCad's definition stays whole (its body, pins, the part's fields, what it extends): the raw item's {id} is what it was
                // placed by, not a definition to send. KiCad's own id and sheet path of the dropped placement go; the instance keys asked for stay
                let mut s = t; if let Some(o) = s.as_object_mut() { o.remove("id"); o.remove("path"); }
                let mut over = it.clone(); if let Some(o) = over.as_object_mut() { o.remove("definition"); o.remove("allow_empty"); }
                merge(&mut s, &over); out.push(s); continue
            }
            if !it["symbol"].is_object() { out.push(it); continue }
            let t = self.symbol_template(&it, &sheet).await?;
            if let Some(r) = it["symbol"]["ref"].as_str() { self.planned.insert(r.to_string(), t.clone()); }
            self.templates.insert(it.to_string(), t.clone()); let pins = it["symbol"]["pins"].clone(); out.push(it.clone());
            for (pin, net) in pins.as_object().into_iter().flatten() {
                let net = net.as_str().ok_or("pins is {pin: net name}")?; let all = sym_pins(&t);
                let Some(p) = all.iter().find(|x| x.0 == *pin).or_else(|| all.iter().find(|x| x.1 == *pin)) else { return Err(format!("{} has no pin `{pin}`: {}", it["symbol"]["lib"].as_str().unwrap_or(""), all.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", "))) };
                let (a, q) = (p.2, ((p.2 .0 + p.3 .0 * 2.54) * 1e4_f64, (p.2 .1 + p.3 .1 * 2.54) * 1e4_f64)); let q = (q.0.round() / 1e4, q.1.round() / 1e4);
                let mut wire = json!({"wire": [[a.0, a.1], [q.0, q.1]]}); if !it["sheet"].is_null() { wire["sheet"] = it["sheet"].clone() } out.push(wire);
                // the next free #PWR number
                if self.pwr.is_none() { self.pwr = Some(self.items("symbol").await?.iter().filter_map(|(s, _)| text2(&s["reference_field"]).strip_prefix("#PWR").and_then(|n| n.parse::<u64>().ok())).max().unwrap_or(0)) }
                let n = self.pwr.unwrap() + 1;
                let mut sym = json!({"symbol": {"lib": format!("power:{net}"), "at": [q.0, q.1], "ref": format!("#PWR{n:03}")}}); if !it["sheet"].is_null() { sym["sheet"] = it["sheet"].clone() }
                match self.symbol_template(&sym, &sheet).await {
                    Ok(pt) => { self.pwr = Some(n); self.templates.insert(sym.to_string(), pt); out.push(sym) }
                    Err(e) if e.contains("not found") => { let mut l = json!({"label": {"text": net, "at": [q.0, q.1]}}); if !it["sheet"].is_null() { l["sheet"] = it["sheet"].clone() } out.push(l) }
                    Err(e) => return Err(e) }
            }
        }
        Ok(out)
    }
    /// The box (x0, y0, x1, y1) of what a schematic `add` entry draws: a symbol by its pins, a wire by its points, a label by its text.
    fn entry_box(&self, it: &Value) -> Option<(f64, f64, f64, f64)> {
        let around = |pts: &[(f64, f64)], pad: f64| pts.iter().fold(None, |m: Option<(f64, f64, f64, f64)>, p| Some(match m { None => (p.0 - pad, p.1 - pad, p.0 + pad, p.1 + pad), Some(b) => (b.0.min(p.0 - pad), b.1.min(p.1 - pad), b.2.max(p.0 + pad), b.3.max(p.1 + pad)) }));
        if it["symbol"].is_object() { let mut pts: Vec<(f64, f64)> = pair(&it["symbol"]["at"]).into_iter().collect(); if let Some(t) = self.templates.get(&it.to_string()) { pts.extend(sym_pins(t).iter().map(|p| p.2)) } return around(&pts, 2.0) }
        if let Some(w) = it["wire"].as_array() { return around(&w.iter().filter_map(pair).collect::<Vec<_>>(), 0.3) }
        if it["label"].is_object() { let (x, y) = pair(&it["label"]["at"])?; let l = it["label"]["text"].as_str().unwrap_or("").len() as f64 * 1.1;
            return Some(match it["label"]["dir"].as_str() { Some("right") => (x - 0.5, y - 1.5, x + l, y + 0.5), Some("up" | "top") => (x - 1.5, y - l, x + 0.5, y + 0.5), Some("down" | "bottom") => (x - 1.5, y - 0.5, x + 0.5, y + l), _ => (x - l, y - 1.5, x + 0.5, y + 0.5) }) }
        for k in ["junction", "no_connect"] { if let Some(p) = pair(&it[k]) { return around(&[p], 0.3) } }
        None
    }
    /// What is on a sheet already, as boxes with a few words for each: symbols, wires, labels, junctions and sheet symbols.
    async fn sheet_boxes(&mut self, sheet: &Value) -> Result<Vec<((f64, f64, f64, f64), String)>, String> {
        let want = if sheet.is_null() { self.sheets().await?.first().map(|s| s.1["path"].clone()).unwrap_or(Value::Null) } else { sheet["path"].clone() };
        let mut out = vec![]; let r2 = |v: f64| (v * 100.0).round() / 100.0;
        for kind in ["symbol", "wire", "label", "junction", "sheet"] { for (raw, sh) in self.items(kind).await? {
            if !want.is_null() && sh["path"] != want { continue }
            let rw = row(kind, &raw, false); let at = pair(&rw["at"]);
            match kind {
                "symbol" => { let mut pts: Vec<(f64, f64)> = at.into_iter().collect(); pts.extend(sym_pins(&raw).iter().map(|p| p.2)); if pts.is_empty() { continue }
                    let b = pts.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, p| (m.0.min(p.0), m.1.min(p.1), m.2.max(p.0), m.3.max(p.1))); out.push(((b.0 - 2.0, b.1 - 2.0, b.2 + 2.0, b.3 + 2.0), format!("{}", rw["ref"].as_str().unwrap_or("a symbol")))) }
                "wire" => if let (Some(a), Some(z)) = (pair(&rw["from"]), pair(&rw["to"])) { out.push(((a.0.min(z.0) - 0.3, a.1.min(z.1) - 0.3, a.0.max(z.0) + 0.3, a.1.max(z.1) + 0.3), format!("the wire {},{} to {},{}", r2(a.0), r2(a.1), r2(z.0), r2(z.1)))) },
                "label" => if let Some((x, y)) = at { let t = rw["text"].as_str().unwrap_or(""); out.push(((x - 0.5, y - 1.5, x + t.len() as f64 * 1.1, y + 0.5), format!("the label {t}"))) },
                "junction" => if let Some((x, y)) = at { out.push(((x - 0.3, y - 0.3, x + 0.3, y + 0.3), format!("the junction {},{}", r2(x), r2(y)))) },
                // (a hair inside its border: a wire that ends on one of its pins joins it, and does not lie over it)
                _ => { let (x, y, w, h) = (mm(&raw["position"]["x_nm"]), mm(&raw["position"]["y_nm"]), mm(&raw["size"]["x_nm"]), mm(&raw["size"]["y_nm"])); out.push(((x + 0.35, y + 0.35, x + w - 0.35, y + h - 0.35), "a sheet symbol".into())) }
            }
        } }
        Ok(out)
    }
    /// A board footprint exchanged for another library footprint: KiCad places the new one where the old stands (a pad both have on the
    /// same pad of the old, `swap_anchor`; none: the old origin; the same side and rotation), and the old part keeps its identity
    /// (reference, value, fields, its symbol) and each pad its net by number.
    async fn swap(&mut self, old: &Value, lib: &str) -> Result<Value, String> {
        let (nick, entry) = lib.split_once(':').ok_or("footprint is Library:Footprint")?;
        let pad_at = |fp: &Value, n: &str| footprint_pads(fp).into_iter().find(|p| p["number"] == n).map(|p| (mm(&p["position"]["x_nm"]), mm(&p["position"]["y_nm"])));
        let (ox, oy) = (mm(&old["position"]["x_nm"]), mm(&old["position"]["y_nm"]));
        let hdr = self.header(&Value::Null); let msg = |x: f64, y: f64| { let mut m = json!({"header": hdr, "lib_id": {"library_nickname": nick, "entry_name": entry}, "position": to_xy(x, y), "layer": old["layer"]}); if old["orientation"]["value_degrees"].is_number() { m["orientation"] = old["orientation"].clone() } m };
        let ty = format!("{B}PlaceFootprintFromLibrary"); let first = msg(ox, oy);
        let mut t = self.from_library(&ty, first).await.map_err(|e| format!("footprint {lib}: {e}"))?;
        let anchor = swap_anchor(old, &t).and_then(|n| Some((pad_at(old, &n)?, pad_at(&t, &n)?)));
        if let Some((a, b)) = anchor { let (dx, dy) = (a.0 - b.0, a.1 - b.1); if dx.abs() > 1e-6 || dy.abs() > 1e-6 { let again = msg(ox + dx, oy + dy); t = self.from_library(&ty, again).await? } }
        let nets: std::collections::HashMap<String, Value> = old["definition"]["items"].as_array().into_iter().flatten().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Pad"))).map(|p| (p["number"].as_str().unwrap_or("").to_string(), p["net"].clone())).collect();
        let field = |i: &&Value| i["@type"].as_str().is_some_and(|t| t.ends_with(".Field"));
        let mut items: Vec<Value> = t["definition"]["items"].as_array().into_iter().flatten().filter(|i| !field(i)).cloned().collect();
        for p in items.iter_mut().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Pad"))) { if let Some(n) = nets.get(p["number"].as_str().unwrap_or("")) { p["net"] = n.clone() } }
        items.extend(old["definition"]["items"].as_array().into_iter().flatten().filter(field).cloned());
        let mut new = old.clone(); new["position"] = t["position"].clone(); if t["attributes"].is_object() { new["attributes"] = t["attributes"].clone() }
        let places = |fp: &Value| -> Vec<(String, f64, f64)> { fp["definition"]["items"].as_array().into_iter().flatten().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Pad"))).map(|p| (p["number"].as_str().unwrap_or("").to_string(), mm(&p["position"]["x_nm"]), mm(&p["position"]["y_nm"]))).collect() };
        let now = places(&t); for (num, x, y) in places(old) { if !now.iter().any(|n| n.0 == num && (n.1 - x).abs() < 1e-4 && (n.2 - y).abs() < 1e-4) { if let Some(net) = nets.get(&num).and_then(|n| n["name"].as_str()).filter(|n| !n.is_empty()) { self.vacated.push((net.to_string(), x, y)) } } }
        new["definition"] = t["definition"].clone(); new["definition"]["items"] = json!(items);
        Ok(new)
    }
    /// KiCad shows a commit's changes only once it ends: what reads the document after a change (a find, a route, a placement) ends the commit so far.
    async fn settle(&mut self, i: usize) -> Result<(), String> {
        if self.commit.is_some() { let m = self.message.clone(); self.end("CMA_COMMIT", &m).await?; self.split_state = batch::SplitState::BeforeOp(i + 1); self.cache.clear() }
        Ok(())
    }
    /// The folder of the file a sheet is drawn in (Null: the root schematic's): where a new sheet's `file` is looked for, as KiCad resolves it
    /// against the file of the sheet above. Each step of the sheet's path after the root is a sheet symbol, whose file names the next folder.
    async fn sheet_dir(&mut self, sheet: &Value) -> Result<String, String> {
        let mut dir = self.dir.clone();
        let ids: Vec<String> = sheet["path"].as_array().into_iter().flatten().skip(1).filter_map(|k| k["value"].as_str().map(str::to_string)).collect();
        if ids.is_empty() { return Ok(dir) }
        let all = self.items("sheet").await?;
        for id in ids {
            let Some((raw, _)) = all.iter().find(|(r, _)| r["id"]["value"].as_str() == Some(id.as_str())) else { return Err("the sheet above the new one was not found among the schematic's sheet symbols".into()) };
            let f = text2(&raw["filename_field"]).replace('\\', "/"); let full = if f.starts_with('/') { f } else { format!("{dir}/{f}") };
            dir = std::path::Path::new(&full).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or(dir);
        }
        Ok(dir)
    }
    /// New hierarchical sheets (`{sheet: {...}}` in an add): each one's symbol on the sheet above it (`parent`, else the op's `sheet`, else
    /// the root), its file a new one KiCad writes at the save. They go first and end the commit so far, as a find does, so the op's other
    /// items and the ops after it can name the new sheet (`sheet: "Power"`); a new sheet's `paper` and title block are set once it is there.
    async fn add_sheets(&mut self, i: usize, op: &Value, items: &[Value]) -> Result<Vec<Value>, String> {
        if self.board { return Err("a sheet is added to a schematic, not a board".into()) }
        struct New { parent: Value, raw: Value, file: String, full: String, below: String, paper: Option<super::knew::Paper>, title: Option<[String; 13]> }
        let mut plan: Vec<New> = vec![];
        for it in items {
            let v = &it["sheet"];
            if let Some(bad) = v.as_object().into_iter().flatten().map(|(k, _)| k.as_str()).find(|k| !SHEET_KEYS.contains(k)) { return Err(format!("a new sheet has no `{bad}`: {}", SHEET_KEYS.join(", "))) }
            let parent = self.sheet(if v["parent"].is_null() { &op["sheet"] } else { &v["parent"] }).await?;
            let dir = self.sheet_dir(&parent).await?;
            let (file, full) = sheet_file(&dir, v["file"].as_str().unwrap_or(""))?; let full = self.c.routed(&full);
            if self.new_sheets.contains(&full) { return Err(format!("two new sheets name the file {file}: each new sheet has a file of its own")) }
            if self.c.exists(&full) == Some(true) { return Err(sheet_exists(&file)) }
            // KiCad is given the file's whole path: it resolves a relative name against the FILE of the sheet above, not its folder
            // (bp.13.5 api_handler_sch.cpp: Normalize(..., LastScreen()->GetFileName())), "demo.kicad_sch/power.kicad_sch", and the save
            // of that sheet then fails. The symbol's Sheetfile is set to the name as asked right after, below.
            let mut raw = build_sheet(v)?; raw["filename_field"]["text"]["text"] = json!(full);
            let name = v["name"].as_str().unwrap_or("").trim();
            let all = self.sheets().await?;
            let above = if parent.is_null() { all.first().map(|(h, _)| h.clone()).unwrap_or_else(|| "/".into()) } else { all.iter().find(|(_, p)| *p == parent).map(|(h, _)| h.clone()).unwrap_or_else(|| "/".into()) };
            let below = format!("{}/{name}", above.trim_end_matches('/'));
            if all.iter().any(|(h, _)| h.trim_end_matches('/') == below) || plan.iter().any(|n| n.below == below) { return Err(format!("the sheet {below} is already there: a new sheet has a name no other sheet beside it has")) }
            let (paper, title) = (super::knew::paper(v)?, super::knew::title(v)?);
            self.new_sheets.push(full.clone()); plan.push(New { parent, raw, file, full, below, paper, title });
        }
        self.begin().await?; let mut out = vec![]; let mut made: Vec<(Value, Value)> = vec![];
        for n in &plan {
            if let Some(d) = std::path::Path::new(&n.full).parent() { self.c.make_dir(&d.to_string_lossy()) }
            let r = self.c.call(&format!("{C}CreateItems"), json!({"header": self.header(&n.parent), "items": [n.raw]})).await?;
            if let Some(bad) = status_bad(&r, "created_items") { return Err(bad) }
            for c in r["created_items"].as_array().into_iter().flatten() { let mut it = c["item"].clone(); it["filename_field"]["text"]["text"] = json!(n.file);
                let mut rw = row("sheet", &it, false); if let Some(o) = rw.as_object_mut() { o.remove("id"); if o.get("page").is_some_and(|p| p == "") { o.remove("page"); } } out.push(rw); made.push((n.parent.clone(), it)) }
        }
        // the hierarchy has them once the commit ends: what comes next in this call draws in them
        let m = self.message.clone(); self.end("CMA_COMMIT", &m).await?; self.split_state = batch::SplitState::SheetsInOp { op: i + 1, only_sheets: false }; self.cache.clear(); self.sheets = None;
        // each symbol's Sheetfile as it was asked (the sheet keeps the file it was made with): a commit of its own, so nothing that fails
        // later in the call can leave a whole path in the schematic
        self.begin().await?;
        let mut named = Ok(());
        for (parent, it) in &made {
            named = match self.c.call(&format!("{C}UpdateItems"), json!({"header": self.header(parent), "items": [slim("sheet", it.clone(), true)]})).await { Ok(r) => status_bad(&r, "updated_items").map_or(Ok(()), Err), Err(e) => Err(e) };
            if named.is_err() { break }
        }
        if let Err(e) = named {
            // the new sheets are taken out again rather than left naming their files by whole paths
            let _ = self.end("CMA_DROP", "").await; self.begin().await?;
            for (parent, it) in &made { let _ = self.c.call(&format!("{C}DeleteItems"), json!({"header": self.header(parent), "item_ids": [it["id"]]})).await; }
            let m = self.message.clone(); self.end("CMA_COMMIT", &m).await?; self.new_sheets.clear(); self.sheets = None; self.cache.clear();
            return Err(format!("the new sheets were made, but KiCad did not take their file names ({e}), so they were removed again"));
        }
        self.end("CMA_COMMIT", &m).await?; self.cache.clear();
        for (k, n) in plan.iter().enumerate() {
            if n.paper.is_none() && n.title.is_none() { continue }
            let Some((_, at)) = self.sheets().await?.into_iter().find(|(h, _)| h.trim_end_matches('/') == n.below) else { return Err(format!("the new sheet {} was made, but KiCad's hierarchy does not show it yet, so its paper and title block were not set", n.below)) };
            let mut doc = self.doc.clone(); doc["sheet_path"] = at;
            if let Some(p) = &n.paper { self.c.call(&format!("{C}SetPageSettings"), json!({"document": doc, "page_settings": p.settings()})).await.map_err(|e| format!("the new sheet {}'s paper: {e}", n.below))?; if let Some(o) = out.get_mut(k) { o["paper"] = json!(p.sexpr().replace('"', "")) } }
            if let Some(t) = &n.title { self.c.call(&format!("{C}SetTitleBlockInfo"), json!({"document": doc, "title_block": super::knew::title_info(t)})).await.map_err(|e| format!("the new sheet {}'s title block: {e}", n.below))?; }
        }
        Ok(out)
    }
    /// The board as shapes (kroute.rs), each net's class, and the copper layers' names top to bottom.
    async fn model(&mut self) -> Result<(super::kroute::Board, Value), String> {
        let en = self.c.call(&format!("{B}GetBoardEnabledLayers"), json!({"board": self.doc})).await?;
        let enabled: Vec<String> = en["layers"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).collect();
        let mut raw: Vec<Vec<Value>> = vec![];
        for k in ["footprint", "track", "arc", "via", "zone", "shape"] { raw.push(self.items(k).await?.into_iter().map(|(v, _)| v).collect()) }
        let rules = self.c.call(&format!("{B}GetBoardDesignRules"), json!({"board": self.doc})).await?;
        let nets = self.c.call(&format!("{B}GetNets"), json!({"board": self.doc})).await?;
        let names: Vec<Value> = nets["nets"].as_array().into_iter().flatten().filter(|n| n["name"].as_str().is_some_and(|s| !s.is_empty())).map(|n| json!({"name": n["name"]})).collect();
        let classes = self.c.call(&format!("{B}GetNetClassForNets"), json!({"net": names})).await?["classes"].clone();
        let fps = self.routing_footprints(&raw[0]).await?;
        Ok((super::kroute::Board::from_raw(&enabled, fps, &raw[1], &raw[2], &raw[3], &raw[4], &raw[5], &rules["rules"]["constraints"], &classes), classes))
    }
    /// Update raw items, each on its own sheet.
    async fn update(&mut self, kind: &str, items: Vec<(Value, Value, bool)>) -> Result<Value, String> {
        // A zone's priority, net, outline or clearance can change its neighbors.
        // Only target the selection by ID when it already covers every zone.
        // The selector cached the complete list and begin_update clears it.
        if kind == "zone" && self.cache.get("zone").is_none_or(|zones| zones.len() != items.len()) {
            self.staged_refill.all = true;
        }
        self.begin_update().await?;
        if kind == "footprint" {
            // A footprint's fields can appear anywhere on the board through
            // substitutions such as ${R1:VALUE}, including on other footprints.
            self.staged_refill.all = true;
            for (raw, _, _) in &items { self.replaced.insert(text3(&raw["reference_field"]).to_string()); }
        }
        let n = items.len(); let mut by: Vec<(Value, Vec<Value>)> = vec![];
        let fields = items.iter().any(|(_, _, body)| *body) || kind == "symbol";
        let rows: Vec<Value> = items.iter().take(SHOWN).map(|(raw, _, _)| { let mut r = row(kind, raw, fields); if let Some(o) = r.as_object_mut() { o.remove("id"); } r }).collect();
        let only = std::mem::take(&mut self.only);
        for (raw, sheet, body) in items {
            if kind == "zone" && !self.staged_refill.all {
                if matches!(raw["type"].as_str(), Some("ZT_RULE_AREA" | "ZT_GRAPHICAL")) { self.staged_refill.all = true }
                else { self.staged_refill.zones.push(raw["id"].clone()) }
            }
            // one field of a footprint, as that field's text alone (the fixed API keeps the rest of the field and of the part)
            let it = if !only.is_empty() { let mut p = json!({"@type": raw["@type"], "id": raw["id"]}); for k in &only { p[*k] = json!({"text": {"text": {"text": raw[*k]["text"]["text"]["text"]}}}) } p } else { slim(kind, raw, body) };
            match by.iter_mut().find(|(s, _)| *s == sheet) { Some((_, v)) => v.push(it), None => by.push((sheet, vec![it])) }
        }
        for (sheet, its) in by {
            let r = self.c.call(&format!("{C}UpdateItems"), json!({"header": self.header(&sheet), "items": its})).await?;
            if let Some(bad) = status_bad(&r, "updated_items") { return Err(bad) }
            self.deferred += r["updated_items"].as_array().into_iter().flatten().filter(|i| i["status"]["code"] == "ISC_DEFERRED").count();
        }
        Ok(if n <= SHOWN { json!(rows) } else { json!(n) })
    }
    async fn update_body(&mut self, kind: &str, items: Vec<(Value, Value)>) -> Result<Value, String> { self.update(kind, items.into_iter().map(|(r, s)| (r, s, true)).collect()).await }
    // Let KiCad mirror the entire footprint (including custom pads, fields and local geometry).
    async fn flip(&mut self, picked: Vec<(Value, Value)>, target: Option<&str>) -> Result<Value, String> {
        let mut ids = vec![];
        for (fp, _) in &picked {
            let layer = fp["layer"].as_str().ok_or("missing footprint layer")?;
            if !matches!(layer, "BL_F_Cu" | "BL_B_Cu") { return Err(format!("unexpected footprint layer {layer}")) }
            if target == Some(layer) { continue }
            if fp["id"]["value"].as_str().unwrap_or("").is_empty() { return Err("missing footprint id".into()) }
            ids.push(fp["id"].clone());
        }
        let mut rows = vec![];
        if !ids.is_empty() {
            self.begin_update().await?;
            self.replaced.extend(picked.iter().map(|(raw, _)| text3(&raw["reference_field"]).to_string()));
            let r = self.c.call(&format!("{B}FlipItems"), json!({"header": self.header(&Value::Null), "items": ids, "direction": "BFD_LEFT_RIGHT"})).await?;
            if let Some(bad) = status_bad(&r, "flipped_items") { return Err(bad) }
            let results = r["flipped_items"].as_array().ok_or("FlipItems returned no results")?;
            if r["status"] != "IRS_OK" || results.len() != ids.len() {
                return Err(format!("FlipItems returned {} for {} of {} footprints", r["status"], results.len(), ids.len()))
            }
            for (result, id) in results.iter().zip(&ids) {
                let item = &result["item"];
                if result["status"]["code"] != "ISC_OK" || item["id"] != *id || target.is_some_and(|t| item["layer"] != t) {
                    return Err(format!("KiCad did not confirm the flip of {id}"))
                }
                if rows.len() < SHOWN { rows.push(row("footprint", item, false)) }
            }
            self.staged_refill.all = true;
        }
        let changed = if ids.len() <= SHOWN { json!(rows) } else { json!(ids.len()) };
        Ok(if target.is_some() { json!({"updated": changed}) } else { json!({"flipped": changed}) })
    }
    /// A stackup for a KiCad that cannot write one: into the saved board's file, which KiCad then reads again. Reading it again drops what
    /// KiCad holds unsaved of the board, so this goes on only when there is provably nothing: the call is this one op and saves
    /// (`stackup_file`), and KiCad itself says the document is unmodified (an earlier call's `save: false`, a raw commit). What cannot be
    /// ruled out is refused with nothing changed, never saved on the agent's behalf.
    async fn stackup_by_file(&mut self, arg: &Value) -> Result<Value, String> {
        const NO: &str = "this change requires a guarded file edit (removing layers or missing live support), and the stackup was not written to the saved board instead";
        if let Err(why) = self.stackup_file { return Err(format!("{NO}: {why}. The stackup was not changed")) }
        match self.c.call(&format!("{C}GetDocumentModifiedState"), json!({"document": self.doc})).await {
            Ok(r) if r["state"] == "DMS_UNMODIFIED" => {}
            Ok(r) if r["state"] == "DMS_MODIFIED" => return Err(format!("{NO}: the board has unsaved changes in KiCad, which reading the file again would lose. Save them first (any kicad_edit call without save: false), then send the stackup op again. The stackup was not changed")),
            Ok(r) => return Err(format!("{NO}: KiCad did not say whether the board has unsaved changes ({}). The stackup was not changed", r["state"])),
            Err(e) => return Err(format!("{NO}: whether the board has unsaved changes in KiCad could not be asked ({e}). The stackup was not changed")),
        }
        let done = self.c.stackup_file(vec![arg.clone()]).await?;
        let mut v = done["results"][0].clone();
        if done["changed"] == json!(true) {
            if let Err(e) = self.reload_from_file().await { return Err(format!("{} ({}), but KiCad did not read the board again: {e}. The file has the new stackup; do not send the op again: {{revert: true}} makes KiCad read it", STACKUP_FILE_WRITTEN, self.path)) }
            v["written"] = json!("to the saved board file, which KiCad read again");
        }
        Ok(v)
    }
    /// The document read again from its file, what KiCad holds of it dropped (`revert`; a stackup written to the file).
    async fn reload_from_file(&mut self) -> Result<(), String> {
        self.end("CMA_DROP", "").await?;
        let ty = if self.board { "DOCTYPE_PCB" } else { "DOCTYPE_SCHEMATIC" };
        if self.c.served() == Some(super::ipc::HEADLESS) {
            self.c.call(&format!("{C}CloseDocument"), json!({"document": self.doc})).await?;
            self.doc = self.c.call(&format!("{C}OpenDocument"), json!({"type": ty, "path": self.path})).await?["document"].clone();
        } else {
            match self.c.call(&format!("{C}RevertDocument"), json!({"document": self.doc})).await {
                Ok(_) => {}
                Err(e) if self.c.served() != Some(super::ipc::EMBEDDED) && (e.contains("not available in headless KiCad") || e.contains("AS_UNIMPLEMENTED")) => {
                    self.c.call(&format!("{C}CloseDocument"), json!({"document": self.doc})).await?;
                    self.doc = self.c.call(&format!("{C}OpenDocument"), json!({"type": ty, "path": self.path})).await?["document"].clone();
                }
                Err(e) => return Err(e),
            }
        }
        self.cache.clear();
        self.sheets = None;
        self.refill = Refills::default();
        self.stackup_unconfirmed = false;
        self.expect.clear();
        self.wrote = false;
        Ok(())
    }
    async fn op(&mut self, i: usize, op: &Value) -> Result<Value, String> {
        if self.closed { return Err("the document was closed by an earlier op".into()) }
        // what the check's `new` is about: the nets a route names, the parts placed, moved or set by reference, a new track's net; anything else
        // (a delete, a rule, a selector) has no such list, and then every new finding is this edit's
        match verb(op) { "describe" | "find" | "corridor" | "route" | "optimize" | "place" | "check" | "reload_library" | "revert" | "close" | "lib_inspect" | "lib_search" | "lib_table" | "lib_items" | "lib_item" | "lib_save" | "lib_import" => {}
            "stackup" if !stackup::writes(&op["stackup"]) => {}
            "import_netlist" => if op["import_netlist"]["dry_run"].as_bool() != Some(true) { self.touch_all = true },
            "place_footprint" => for it in match &op["place_footprint"] { Value::Array(a) => a.clone(), o => vec![o.clone()] } {
                match it["ref"].as_str().or(it["reference"].as_str()) { Some(r) if !r.is_empty() => self.touched.push(r.to_string()), _ => self.touch_all = true }
            },
            v @ ("move" | "set" | "flip") => {
                if v == "set" {
                    if let Ok(Some(psel)) = attrs::pad_selector(&op[v], self.board) {
                        match attrs::pad_touched_refs(&psel) { Some(rs) => self.touched.extend(rs), None => self.touch_all = true }
                    } else if let Ok(Some(fop)) = attrs::extract_field_op(v, op, self.board) {
                        match &fop.parent_sel["ref"] { Value::String(r) if !r.contains(['*', '?']) => self.touched.push(r.clone()), Value::Array(a) => self.touched.extend(a.iter().filter_map(|x| x.as_str().map(str::to_string))), _ => self.touch_all = true }
                    } else {
                        match &op[v] { Value::String(r) => self.touched.push(r.clone()), Value::Array(a) => self.touched.extend(a.iter().filter_map(|x| x.as_str().map(str::to_string))), _ => self.touch_all = true }
                    }
                } else if v == "move" {
                    if let Ok(Some(fop)) = attrs::extract_field_op(v, op, self.board) {
                        match &fop.parent_sel["ref"] { Value::String(r) if !r.contains(['*', '?']) => self.touched.push(r.clone()), Value::Array(a) => self.touched.extend(a.iter().filter_map(|x| x.as_str().map(str::to_string))), _ => self.touch_all = true }
                    } else {
                        match &op[v] { Value::String(r) => self.touched.push(r.clone()), Value::Array(a) => self.touched.extend(a.iter().filter_map(|x| x.as_str().map(str::to_string))), _ => self.touch_all = true }
                    }
                } else {
                    match &op[v] { Value::String(r) => self.touched.push(r.clone()), Value::Array(a) => self.touched.extend(a.iter().filter_map(|x| x.as_str().map(str::to_string))), _ => self.touch_all = true }
                }
            }
            "add" => for it in match &op["add"] { Value::Array(a) => a.clone(), o => vec![o.clone()] } { match it["track"]["net"].as_str().or(it["via"]["net"].as_str()).or(it["symbol"]["ref"].as_str()) { Some(n) if !n.is_empty() => self.touched.push(n.to_string()), _ => self.touch_all = true } },
            _ => self.touch_all = true }
        match verb(op) {
            // the board's physical stackup: KiCad's own write where the runtime has it; a call of stackup ops alone also through the saved
            // file, which KiCad then reads again (nothing of this call is in its memory)
            "stackup" => {
                let arg = &op["stackup"];
                if stackup::writes(arg) { self.settle(i).await?; }
                let mut write_started = false;
                let result = stackup::run(self.c, &self.doc, arg, &mut write_started).await;
                if write_started {
                    self.stackup_unconfirmed = result.is_err();
                    self.wrote = true;
                    self.refill.all = true;
                    self.cache.clear();
                } else if matches!(&result, Err(e) if e == stackup::NEEDS_FILE) {
                    return self.stackup_by_file(arg).await;
                }
                result
            }
            // the library tables and the libraries' own entries: never the document's commit, never its save
            "lib_table" => { let doc_path = self.c.routed(&self.path); libtable::run(self.c, &doc_path, &op["lib_table"], self.board).await }
            v @ ("lib_items" | "lib_item" | "lib_save" | "lib_import") => parts::run(self.c, &self.doc, self.board, v, &op[v]).await,
            v @ ("lib_inspect" | "lib_search") => {
                let (rt_root, rt_ver) = self.c.kicad_runtime();
                let doc_path = self.c.routed(&self.path);
                let arg = op[v].clone();
                let verb_s = v.to_string();
                let board = self.board;
                tokio::task::spawn_blocking(move || {
                    let idx = super::klib::LibIndex::for_path(&doc_path, &rt_root, &rt_ver);
                    super::klib::run_op(&idx, &verb_s, &arg, board)
                })
                .await
                .map_err(|e| e.to_string())?
            }
            "find" => {
                let sel = if let Ok(Some(psel)) = attrs::pad_selector(&op["find"], self.board) { psel }
                    else if let Some(k) = op["find"].as_str() { json!({"kind": k}) }
                    else { selector(&op["find"], self.board) };
                let kind = sel["kind"].as_str().unwrap_or("").to_string(); let limit = sel["limit"].as_u64().map_or(ROWS, |n| n as usize);
                if kind == "net" { let r = self.c.call(&format!("{B}GetNets"), json!({"board": self.doc})).await?;
                    let names: Vec<&str> = r["nets"].as_array().into_iter().flatten().filter_map(|n| n["name"].as_str()).filter(|n| !n.is_empty() && sel["name"].as_str().map_or(true, |p| glob(p, n))).collect();
                    let total = names.len();
                    let (mut kept, mut size) = (vec![], 0usize);
                    for name in names.into_iter().take(limit) { size += name.len() + 3; if size > FIND_CHARS && !kept.is_empty() { break } kept.push(name) }
                    let mut out = json!({"nets": kept});
                    if total > kept.len() { out["total"] = json!(total); out["truncated"] = json!(total - kept.len()); out["more"] = json!(format!("{} more: narrow the selector (name glob) or give limit", total - kept.len())) }
                    return Ok(out) }
                // KiCad shows a commit's changes only once it ends: a find after a change ends the commit so far, and its rows are the document as changed
                self.settle(i).await?;
                let wf = sel["fields"].as_bool().unwrap_or(false);
                let rows: Vec<Value> = if kind == "pad" { let fsel = json!({"kind": "footprint", "ref": sel["ref"].clone()}); let fps = if sel["ref"].is_null() { self.items("footprint").await? } else { self.pick(&fsel).await? };
                        fps.iter().flat_map(|(f, _)| pad_rows(f)).filter(|r| attrs::pad_matches(&sel, r)).collect() }
                    else if sel["raw"].as_bool().unwrap_or(false) { self.pick(&sel).await?.into_iter().map(|(raw, _)| raw).collect() }
                    else { self.pick(&sel).await?.iter().map(|(raw, _)| row(&kind, raw, wf)).collect() };
                let n = rows.len(); let (mut kept, mut size) = (vec![], 0usize);
                for r in rows.into_iter().take(limit) {
                    let r = if r.to_string().len() > FIND_CHARS { compact_raw_item(&r, FIND_CHARS) } else { r };
                    size += r.to_string().len(); if size > FIND_CHARS && !kept.is_empty() { break } kept.push(r)
                }
                let shown = kept.len(); let mut out = json!({"rows": kept});
                if n > shown { out["total"] = json!(n); out["truncated"] = json!(n - shown); out["more"] = json!(format!("{} more: narrow the selector (ref, net, layer, a smaller near){}", n - shown, if shown < limit.min(n) { "" } else { " or give limit" })) }
                Ok(out)
            }
            v @ ("move" | "set" | "flip") => {
                // P2-5: addressable schematic/footprint field placement (`set`/`move` with `field`)
                if let Some(fop) = attrs::extract_field_op(v, op, self.board)? {
                    if self.commit.is_some() { self.settle(i).await?; }
                    let kind = fop.parent_sel["kind"].as_str().unwrap_or(if self.board { "footprint" } else { "symbol" }).to_string();
                    let picked = self.pick(&fop.parent_sel).await?;
                    if picked.is_empty() { return Err(format!("nothing matches {}", fop.parent_sel)) }
                    if let Some(want) = fop.parent_sel["ref"].as_array() {
                        for w in want.iter().filter_map(Value::as_str).filter(|w| !w.contains(['*', '?'])) {
                            if !picked.iter().any(|(r, _)| row(&kind, r, false)["ref"] == json!(w)) { return Err(format!("no {kind} `{w}`")) }
                        }
                    }
                    let mut ups = vec![];
                    let mut field_rows = vec![];
                    for (mut raw, sheet) in picked {
                        let res = attrs::apply_field_op(&kind, &mut raw, &fop)?;
                        if kind == "symbol" {
                            let r = text2(&raw["reference_field"]).to_string();
                            self.planned.remove(&r);
                            self.expect.extend(res.expect);
                        }
                        field_rows.extend(res.rows);
                        ups.push((raw, sheet, res.body));
                    }
                    let before = self.deferred;
                    let _ = self.update(&kind, ups).await?;
                    let n = field_rows.len();
                    let shown = if n <= SHOWN { json!(field_rows) } else { json!(n) };
                    return Ok(if self.deferred > before { json!({"updated": shown, "deferred": self.deferred - before}) } else { json!({"updated": shown}) });
                }
                // P1-3: first-class `set` for board `pad` items (updates owning footprint definition + IPC readback)
                if v == "set" {
                    if let Some(psel) = attrs::pad_selector(&op[v], self.board)? {
                        let with: Map<String, Value> = op.as_object().map(|o| o.iter().filter(|(k, _)| k.as_str() != "set").map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
                        if with.is_empty() { return Err("set pad takes size, shape, teardrop, mask_margin, paste_margin, net, ...".into()) }
                        let with_val = Value::Object(with);
                        if self.commit.is_some() { self.settle(i).await?; }
                        let fps = if psel.get("ref").is_some_and(|r| !r.is_null()) {
                            let fsel = json!({"kind": "footprint", "ref": psel["ref"].clone()});
                            self.pick(&fsel).await?
                        } else {
                            self.items("footprint").await?
                        };
                        let (mod_fps, expected_pads) = attrs::apply_pads_on_footprints(fps, &psel, &with_val)?;
                        self.staged_refill.all = true;
                        let before = self.deferred;
                        self.begin().await?;
                        let mut by: Vec<(Value, Vec<Value>)> = vec![];
                        for (raw, sheet) in mod_fps {
                            let it = slim("footprint", raw, true);
                            match by.iter_mut().find(|(s, _)| *s == sheet) { Some((_, v)) => v.push(it), None => by.push((sheet, vec![it])) }
                        }
                        let mut returned_items = vec![];
                        for (sheet, its) in by {
                            let r = self.c.call(&format!("{C}UpdateItems"), json!({"header": self.header(&sheet), "items": its})).await?;
                            if let Some(bad) = status_bad(&r, "updated_items") { return Err(bad) }
                            for entry in r["updated_items"].as_array().into_iter().flatten() {
                                if entry["status"]["code"] == "ISC_DEFERRED" { self.deferred += 1; }
                                returned_items.push(entry.clone());
                            }
                        }
                        let (actual_pads, warnings) = attrs::extract_pad_readback(&returned_items, &expected_pads, &with_val);
                        let n = actual_pads.len();
                        let shown = if n <= SHOWN { json!(actual_pads) } else { json!(n) };
                        let mut out = json!({"updated": shown});
                        if self.deferred > before { out["deferred"] = json!(self.deferred - before); }
                        if !warnings.is_empty() { out["warnings"] = json!(warnings); }
                        return Ok(out);
                    }
                }
                let sel = selector(&op[v], self.board); let kind = sel["kind"].as_str().unwrap_or("").to_string();
                let side = v == "set" && kind == "footprint" && (op.get("layer").is_some() || op.get("side").is_some());
                let target = if v == "flip" || side {
                    if !self.board || kind != "footprint" { return Err("flip applies only to PCB footprints".into()) }
                    if op.as_object().unwrap().len() != (if side { 2 } else { 1 }) { return Err("flip or set the side in its own op".into()) }
                    let target = if side {
                        Some(match op.get("side").unwrap_or(&op["layer"]).as_str().unwrap_or("").trim().to_ascii_lowercase().as_str() {
                            "front" | "top" | "f.cu" | "bl_f_cu" => "BL_F_Cu",
                            "back" | "bottom" | "b.cu" | "bl_b_cu" => "BL_B_Cu",
                            _ => return Err("footprint side must be front (F.Cu) or back (B.Cu)".into()),
                        })
                    } else { None };
                    // Resolve against the actual side after any earlier edit in the batch.
                    self.settle(i).await?;
                    target
                } else { None };
                // a symbol this call added a moment ago is in the document only once its commit has ended; so is all the open commit made
                // (`staged`) and every footprint it updated (`replaced`, below): read before, a move after a swap wrote the old footprint back
                // and a set found no zone added earlier in the call (Kestrel reports 06, 12.4)
                let mine = match &sel["ref"] { Value::String(r) => self.planned.contains_key(r), Value::Array(a) => a.iter().filter_map(Value::as_str).any(|r| self.planned.contains_key(r)), _ => false };
                // Test the reference before reading. A staged replacement may be absent entirely,
                // or the new value/position may be the very thing the selector matches.
                let changed = kind == "footprint" && self.replaced.iter().any(|r| sel["ref"].is_null() || same(&sel["ref"], &json!(r)));
                // A typo in an unrelated reference can still abort this entire commit.
                if changed && !self.staged {
                    if let Some(refs) = sel["ref"].as_array() {
                        let unchanged: Vec<_> = refs.iter().filter_map(Value::as_str)
                            .filter(|r| !r.contains(['*', '?']) && !self.replaced.contains(*r)).collect();
                        if !unchanged.is_empty() {
                            let items = self.items("footprint").await?;
                            for name in unchanged {
                                if !items.iter().any(|(raw, _)| text3(&raw["reference_field"]) == name) {
                                    return Err(format!("no footprint `{name}`"))
                                }
                            }
                        }
                    }
                }
                if self.commit.is_some() && (mine || self.staged || changed) { self.settle(i).await? }
                let picked = self.pick(&sel).await?;
                if picked.is_empty() { return Err(format!("nothing matches {sel}")) }
                // every reference asked for by name must be there: a typo is an error, not a smaller edit
                if let Some(want) = sel["ref"].as_array() { for w in want.iter().filter_map(Value::as_str).filter(|w| !w.contains(['*', '?'])) { if !picked.iter().any(|(r, _)| row(&kind, r, false)["ref"] == json!(w)) { return Err(format!("no {kind} `{w}`")) } } }
                if v == "flip" || side { return self.flip(picked, target).await }
                let mut with = op.as_object().map(|o| o.iter().filter(|(k, _)| if v == "move" { !matches!(k.as_str(), "move" | "by" | "to") } else { k.as_str() != "set" }).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>()).unwrap_or_default();
                if v == "move" { if let Some(to) = op.get("to") { with.insert("at".into(), to.clone()); } if op.get("by").is_none() && with.is_empty() { return Err("move takes by: [dx, dy], to: [x, y] and/or rot".into()) } }
                else if with.is_empty() { return Err("set takes the row keys to change (value, fields, at, rot, name, clearance, ...)".into()) }
                // a symbol's update goes without its definition (slim): its library symbol is never changed by set, so a raw definition
                // (a new library id) would be answered as updated and not be there (#1192)
                if kind == "symbol" && with.get("raw").is_some_and(|r| !r["definition"].is_null()) {
                    return Err("a symbol's library symbol (raw definition, its library id) is not changed by set: KiCad's update of a placed symbol keeps it. Delete the symbol and add the other one (add {symbol: {lib, ref, at}}), then join its pins again".into()) }
                let mut ups = vec![];
                let swap = if kind == "footprint" { with.remove("footprint") } else { None };
                if let Some(lib) = &swap { let lib = lib.as_str().ok_or("footprint is Library:Footprint")?.to_string(); self.settle(i).await?;
                    let mut done = vec![]; for (raw, sheet) in &picked { self.added.push(text3(&raw["reference_field"]).to_string()); done.push((self.swap(raw, &lib).await?, sheet.clone())) }
                    if with.is_empty() { let mut pads: Vec<Value> = done.iter().flat_map(|(f, _)| pad_rows(f)).map(|mut p| { if let Some(o) = p.as_object_mut() { o.remove("id"); o.remove("pin"); } p }).collect();
                        let n = done.len(); self.update_body("footprint", done).await?;
                        let pads_total = pads.len();
                        let mut out = json!({"swapped": n, "footprint": lib});
                        if pads_total > CAP_PADS { pads.truncate(CAP_PADS); out["pads"] = json!(pads); out["pads_total"] = json!(pads_total); out["pads_truncated"] = json!(pads_total - CAP_PADS); } else { out["pads"] = json!(pads); }
                        return Ok(out) }
                    return Err("footprint goes in a set of its own (then set the other keys)".into()) }
                if kind == "footprint" && (with.contains_key("ref") || with.contains_key("raw")) {
                    self.replaced.extend(picked.iter().map(|(raw, _)| text3(&raw["reference_field"]).to_string()));
                }
                for (mut raw, sheet) in picked {
                    let mut w = with.clone();
                    if let Some((dx, dy)) = op.get("by").map(|b| pair(b).ok_or("by is [dx, dy] in mm")).transpose()? { let at = row(&kind, &raw, false); let k = if at.get("at").is_some() { "at" } else { return Err(format!("a {kind} moves with set: from/to")) };
                        let (x, y) = pair(&at[k]).unwrap_or((0.0, 0.0)); w.insert("at".into(), json!([x + dx, y + dy])); }
                    // Check both layers for graphics moved to or from copper.
                    // update() handles footprints and zones for all selectors.
                    let geometry = self.board && !matches!(kind.as_str(), "zone" | "footprint");
                    let affected_before = geometry && affects_pours(&kind, &raw);
                    let body = apply(&kind, &mut raw, &Value::Object(w))?;
                    if affected_before || (geometry && affects_pours(&kind, &raw)) { self.staged_refill.all = true }
                    if kind == "symbol" { let r = text2(&raw["reference_field"]).to_string(); self.planned.remove(&r); if (v == "move" || with.contains_key("at") || with.contains_key("rot")) && !self.added.contains(&r) { self.added.push(r.clone()) }
                        if let Some(x) = with.get("value").and_then(Value::as_str) { self.expect.push((r.clone(), "Value".into(), x.into())) }
                        if let Some(x) = with.get("footprint").and_then(Value::as_str) { self.expect.push((r.clone(), "Footprint".into(), x.into())) }
                        for (n, t) in with.get("fields").and_then(Value::as_object).into_iter().flatten() { self.expect.push((r.clone(), n.clone(), t.as_str().unwrap_or("").into())) } }
                    ups.push((raw, sheet, body));
                }
                if self.field_fixes && kind == "footprint" && v == "set" && !with.is_empty() && with.keys().all(|k| matches!(k.as_str(), "value" | "ref")) {
                    self.only = with.keys().map(|k| if k == "value" { "value_field" } else { "reference_field" }).collect() }
                let before = self.deferred; let rows = self.update(&kind, ups).await?;
                // the person is editing some of these right now: KiCad applies the change when they finish, merged with theirs (GetNotices says how it went)
                Ok(if self.deferred > before { json!({"updated": rows, "deferred": self.deferred - before}) } else { json!({"updated": rows}) })
            }
            "add" => {
                let mut list = match &op["add"] { Value::Array(a) => a.clone(), o => vec![o.clone()] }; let mut note = Map::new();
                if !self.board && list.iter().any(|it| it.get("zone").is_some()) { return Err("zones require a PCB".into()) }
                // new sheets first: what else this op adds may be drawn in them
                let mut sheets_made = vec![];
                if list.iter().any(|it| it["sheet"].is_object()) {
                    let (sh, rest): (Vec<Value>, Vec<Value>) = list.into_iter().partition(|it| it["sheet"].is_object());
                    sheets_made = self.add_sheets(i, op, &sh).await?; self.sch_added = true; list = rest;
                    if list.is_empty() {
                        self.split_state = batch::SplitState::SheetsInOp { op: i + 1, only_sheets: true };
                        return Ok(json!({"created": sheets_made, "new_sheets": NEW_SHEETS}));
                    }
                }
                if !self.board {
                    self.sch_added = true;
                    self.explicit_wires_added += list.iter().filter(|it| it["wire"].is_array()).count();
                    self.symbols_added += list.iter().filter(|it| it["symbol"].is_object() && !it["symbol"]["ref"].as_str().unwrap_or("").starts_with('#')).count();
                    self.pin_stubs_added += list.iter().filter_map(|it| it["symbol"]["pins"].as_object()).map(|m| m.len()).sum::<usize>();
                    // a symbol is placed by KiCad first and a pin is read from the document: both need the changes so far to have landed
                    if list.iter().any(|it| it["symbol"].is_object() || it.to_string().contains('.')) { self.settle(i).await? }
                    let (asked, pwr0) = (list.clone(), self.pwr); list = self.expand(op, asked.clone()).await?;
                    if list.iter().any(|it| it["symbol"].is_object()) {
                        // where it lands against what the sheet has: with fit: [x0, y0, x1, y1] the group moves, as one, on the 1.27 mm grid to the
                        // nearest free room inside that area; without, what it lies over is named
                        let sheet = self.sheet(&op["sheet"]).await?; let there = self.sheet_boxes(&sheet).await?;
                        let boxes: Vec<(f64, f64, f64, f64)> = list.iter().filter_map(|it| self.entry_box(it)).collect();
                        let hit = |b: &(f64, f64, f64, f64), o: &(f64, f64, f64, f64), dx: f64, dy: f64| b.0 + dx < o.2 && b.2 + dx > o.0 && b.1 + dy < o.3 && b.3 + dy > o.1;
                        let over = |dx: f64, dy: f64| -> Vec<&str> { let mut v: Vec<&str> = there.iter().filter(|(o, _)| boxes.iter().any(|b| hit(b, o, dx, dy))).map(|(_, w)| w.as_str()).collect(); v.dedup(); v };
                        let g = boxes.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, b| (m.0.min(b.0), m.1.min(b.1), m.2.max(b.2), m.3.max(b.3)));
                        // the area it must stay in: `fit`, else the sheet as far as it is drawn on (so it never leaves the page)
                        let given = op["fit"].as_array().filter(|a| a.len() == 4).map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect::<Vec<_>>());
                        let area = given.clone().unwrap_or_else(|| { let e = there.iter().fold(g, |m, (b, _)| (m.0.min(b.0), m.1.min(b.1), m.2.max(b.2), m.3.max(b.3))); vec![e.0, e.1, e.2, e.3] });
                        let inside = |dx: f64, dy: f64| g.0 + dx >= area[0] && g.1 + dy >= area[1] && g.2 + dx <= area[2] && g.3 + dy <= area[3];
                        let was = over(0.0, 0.0);
                        if op["fit"] != json!(false) && (!was.is_empty() || (given.is_some() && !inside(0.0, 0.0))) {
                            let n = (((area[2] - area[0]).max(area[3] - area[1]) / 1.27).ceil() as i64).clamp(1, 300); let mut best: Option<(f64, f64)> = None;
                            for ix in -n..=n { for iy in -n..=n { let (dx, dy) = (ix as f64 * 1.27, iy as f64 * 1.27); if best.map_or(false, |b| dx.abs() + dy.abs() >= b.0.abs() + b.1.abs()) || !inside(dx, dy) || !over(dx, dy).is_empty() { continue } best = Some((dx, dy)) } }
                            match best {
                                Some((dx, dy)) => { let r4 = |v: f64| (v * 1e4).round() / 1e4;
                                    let mv = |v: &mut Value| if let Some((x, y)) = pair(v) { *v = json!([r4(x + dx), r4(y + dy)]) };
                                    let mut moved = asked; for it in moved.iter_mut() { for k in ["symbol", "label"] { if it[k]["at"].is_array() { mv(&mut it[k]["at"]) } } for k in ["junction", "no_connect"] { if it[k].is_array() { mv(&mut it[k]) } }
                                        if let Some(w) = it["wire"].as_array_mut() { for q in w.iter_mut().filter(|q| q.is_array()) { mv(q) } } }
                                    note.insert("moved_to_free_room".into(), json!({"by": [r4(dx), r4(dy)], "it_lay_over": was.iter().take(4).collect::<Vec<_>>(), "now": "lies over nothing on the sheet"}));
                                    self.pwr = pwr0; list = self.expand(op, moved).await?; }
                                None if given.is_some() => return Err(format!("no free room for this group inside {area:?} (it is {:.1} x {:.1} mm): give a larger area or a smaller group", g.2 - g.0, g.3 - g.1)),
                                None => { note.insert("lies_over".into(), json!(was.iter().take(8).collect::<Vec<_>>())); } }
                        } else if was.is_empty() { note.insert("room".into(), json!("lies over nothing on the sheet")); } else { note.insert("lies_over".into(), json!(was.iter().take(8).collect::<Vec<_>>())); }
                    }
                }
                self.begin().await?; let mut ids = std::mem::take(&mut sheets_made); let mut by: Vec<(Value, Vec<Value>)> = vec![]; let mut quiet = 0usize;
                for it in &list { let sheet = self.sheet(if it["sheet"].is_null() { &op["sheet"] } else { &it["sheet"] }).await?;
                    let raws = match self.templates.get(&it.to_string()) { Some(t) if !self.field_fixes => vec![placed(t, &it["symbol"])], _ => build_for(it, self.board)? }; match by.iter_mut().find(|(s, _)| *s == sheet) { Some((_, v)) => v.extend(raws), None => by.push((sheet, raws)) } }
                for (sheet, raws) in by {
                    if self.board && raws.iter().any(|r| affects_pours(kind_of(r), r)) { self.staged_refill.all = true }
                    let r = self.c.call(&format!("{C}CreateItems"), json!({"header": self.header(&sheet), "items": raws})).await?;
                    if let Some(bad) = status_bad(&r, "created_items") { return Err(bad) }
                    for i in r["created_items"].as_array().into_iter().flatten() { let k = kind_of(&i["item"]); if k.is_empty() { ids.push(json!({"id": i["item"]["id"]["value"]})); continue }
                        let mut rw = row(k, &i["item"], k == "symbol");
                        // a new part answers with where its pins are (what a wire joins); power symbols and the wires between are counted, not listed
                        if k == "symbol" { let rf = rw["ref"].as_str().unwrap_or("").to_string(); if rf.starts_with('#') { quiet += 1; continue }
                            let t = self.planned.get(&rf).cloned().unwrap_or(Value::Null); let ps = sym_pins(&t); if !ps.is_empty() && ps.len() <= 24 { rw["pins"] = Value::Object(ps.into_iter().map(|p| (p.0, json!([p.2 .0, p.2 .1]))).collect()) }
                            if let Some(o) = rw.as_object_mut() { o.remove("id"); o.remove("unit"); } self.added.push(rf) }
                        else if list.len() > 6 && matches!(k, "wire" | "junction" | "label") { quiet += 1; continue }
                        ids.push(rw) }
                }
                let total_ids = ids.len();
                let mut out = if total_ids > CAP_ITEMS {
                    ids.truncate(CAP_ITEMS);
                    json!({"created": ids, "total": total_ids, "truncated": total_ids - CAP_ITEMS})
                } else {
                    json!({"created": ids})
                };
                if quiet > 0 { out["and"] = json!(format!("{quiet} wires, labels and power symbols")) }
                for (k, v) in note { out[k.as_str()] = v }
                Ok(out)
            }
            "delete" => {
                let spec = batch::parse_delete(op, self.board)?;
                // A bare ID doesn't tell us what was removed. In that case
                // conservatively refresh pours after a successful board delete.
                let mut refill = self.board;
                let ids: Vec<(Value, Value)> = match spec.target {
                    batch::DeleteTarget::Selector(sel) => {
                        // what this call added a moment ago is in the document only once its commit has ended (#1192: add then delete by ref)
                        self.settle(i).await?;
                        let picked = self.pick(&sel).await?;
                        let kind = sel["kind"].as_str().unwrap_or("");
                        refill = self.board && picked.iter().any(|(raw, _)| affects_pours(kind, raw));
                        picked.into_iter().map(|(raw, sheet)| (raw["id"].clone(), sheet)).collect()
                    }
                    batch::DeleteTarget::Ids(list) => {
                        let sheet = self.sheet(&op["sheet"]).await?;
                        list.into_iter().map(|id| (json!({"value": id}), sheet.clone())).collect()
                    }
                };
                if ids.is_empty() {
                    if spec.optional { return Ok(json!({"deleted": 0})) }
                    return Err(format!("nothing matches {}", &op["delete"]))
                }
                self.begin_update().await?; let mut by: Vec<(Value, Vec<Value>)> = vec![];
                for (id, sheet) in ids { match by.iter_mut().find(|(s, _)| *s == sheet) { Some((_, v)) => v.push(id), None => by.push((sheet, vec![id])) } }
                let mut n = 0usize;
                for (sheet, ids) in by {
                    let sent_n = ids.len();
                    let r = self.c.call(&format!("{C}DeleteItems"), json!({"header": self.header(&sheet), "item_ids": ids})).await?;
                    n += batch::check_delete_response(&r, sent_n, spec.optional)?;
                }
                if n > 0 && refill { self.staged_refill.all = true }
                Ok(json!({"deleted": n}))
            }
            "corridor" => {
                if !self.board { return Err("corridor needs a board".into()) }
                self.settle(i).await?;
                let (board, classes) = self.model().await?;
                super::kroute::corridor::measure(&board, &classes, &op["corridor"])
            }
            "route" => {
                use super::kroute as kr;
                let pats: Vec<String> = match &op["route"] { Value::String(s) => vec![s.clone()], Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(), _ => vec![] };
                if pats.is_empty() || !self.board { return Err("route takes a board's net names: \"/LED*\" or [\"/SDA\", \"/SCL\"]".into()) }
                self.settle(i).await?;
                // KiCad can keep the previous filled polygons after a change
                // such as a copper-only keepout. Never infer connectivity from them.
                self.refill_pending().await.map_err(|e| {
                    self.refill_failed = true;
                    format!("zone refill before routing failed: {e}")
                })?;
                let (mut board, classes) = self.model().await?;
                let mut nets: Vec<String> = classes.as_object().into_iter().flatten().map(|(n, _)| n.clone()).filter(|n| pats.iter().any(|p| net_match(p, n))).collect();
                let mut of_parts: Vec<String> = vec![];
                // a part ("R3") or one of its pads ("R3.2") stands for the nets on it
                let known = nets.clone(); for p in pats.iter().filter(|p| !known.iter().any(|n| net_match(p, n))) { let (r, pad) = p.rsplit_once('.').map_or((p.as_str(), None), |(r, n)| (r, Some(n)));
                    let of: Vec<String> = board.items.iter().filter(|i| i.kind == kr::Kind::Pad && !i.net.is_empty() && ((i.of.0 == *p) || (i.of.0 == r && pad == Some(i.of.1.as_str())))).map(|i| i.net.clone()).collect();
                    if of.is_empty() { return Err(format!("no net or part matches `{p}`")) } for n in of { if !of_parts.contains(&n) { of_parts.push(n.clone()) } if !nets.contains(&n) { nets.push(n) } } }
                // a part named here has its pads made clean: another net's track that now lies on one of them (a footprint was exchanged, a part
                // moved) is taken up with its whole net and routed again
                let mut crossing = board.crossing_nets(&pats);
                for n in &crossing { if !nets.contains(n) { nets.push(n.clone()) } }
                let atomic = op.get("atomic").map(|v| v.as_bool().ok_or("route atomic must be boolean")).transpose()?.unwrap_or(false);
                let rip = if op["ripup"].as_bool().unwrap_or(false) { nets.clone() } else { crossing.clone() };
                let plan = self.stage_ripup(&mut board, &rip).await?;
                let ripped = plan.ids.len();
                let layers = op["layers"].as_array().into_iter().flatten().map(|l| { let l = l.as_str().unwrap_or(""); board.layer(l).ok_or(format!("no copper layer `{l}`: {}", board.layers.join(", "))) }).collect::<Result<Vec<_>, _>>()?;
                let via = op["via"]["size"].as_f64().zip(op["via"]["drill"].as_f64()); let vias = op["vias"].as_bool().unwrap_or(true);
                let width = |n: &str| op["width"].as_f64().unwrap_or_else(|| mm(&classes[n]["board"]["track_width"]["value_nm"]));
                // short nets first; a net that finds no way goes first in the next try (three at most), and the try with the fewest left over stays
                let span = |n: &String| { let bb = board.items.iter().filter(|i| i.net == *n).map(|i| i.shape.bbox()).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, x| (m.0.min(x.0), m.1.min(x.1), m.2.max(x.2), m.3.max(x.3))); (bb.2 - bb.0).hypot(bb.3 - bb.1) };
                nets.sort_by(|a, z| span(a).partial_cmp(&span(z)).unwrap_or(std::cmp::Ordering::Equal));
                let ws: Vec<f64> = nets.iter().map(|n| width(n)).collect(); if let Some(k) = ws.iter().position(|w| *w <= 0.0) { return Err(format!("{} has no track width: give width", nets[k])) }
                let wof: std::collections::HashMap<String, f64> = nets.iter().cloned().zip(ws).collect(); let copper = board.layers.clone();
                let mut stands: Vec<kr::Item> = board.items.iter().filter(|i| matches!(i.kind, kr::Kind::Pad | kr::Kind::Via) && self.vacated.iter().any(|v| v.0 == i.net)).cloned().collect();
                let left = self.deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() { return Err(format!("kicad_edit timed out after {} before board routing", fmt_dur(self.timeouts.total))) }
                let route_limit = route_budget(op["budget"].as_f64(), self.timeouts.route, left);
                let deadline = std::time::Instant::now() + route_limit;
                type Res = Vec<(String, Result<kr::Routed, (kr::Routed, String)>)>;
                let (res, wof, budgeted, unrouted, board) = tokio::time::timeout(route_limit + std::time::Duration::from_secs(5), tokio::task::spawn_blocking(move || { let mut order = nets; let all = order.clone();
                    let mut best: Option<Res> = None; let mut budgeted = false;
                    let out_of = |d: Option<std::time::Instant>| d.map_or(false, |d| std::time::Instant::now() >= d);
                    // how many nets a pass has routed, then how few it failed: a budget cut mid-pass keeps the most-routed attempt
                    let score = |r: &Res| (r.iter().filter(|x| x.1.is_ok()).count(), std::cmp::Reverse(r.iter().filter(|x| x.1.is_err()).count()));
                    'passes: for _ in 0..4 { let mut b = board.clone();
                        let mut res: Res = vec![]; let mut cut = false;
                        // a net with no way on the signal layers is tried once more with the plane layers too
                        for n in &order {
                            if out_of(Some(deadline)) { cut = true; break }
                            let snap = b.clone(); let o = kr::Opts { width: wof[n], layers: layers.clone(), vias, via, planes: false, deadline: Some(deadline), steps: None };
                            let r = match kr::route_net(&mut b, n, &o) { Err(_) if layers.is_empty() && b.planes != 0 && !out_of(Some(deadline)) => { b = snap; kr::route_net(&mut b, n, &kr::Opts { planes: true, ..o }) } r => r };
                            res.push((n.clone(), r));
                            if out_of(Some(deadline)) { cut = true; break }
                        }
                        let n = res.iter().filter(|x| x.1.is_err()).count();
                        let took = best.as_ref().map_or(true, |x| score(&res) > score(x));
                        let mut next: Vec<String> = res.iter().filter(|x| x.1.is_err()).map(|x| x.0.clone()).collect(); next.extend(res.iter().filter(|x| x.1.is_ok()).map(|x| x.0.clone()));
                        if took { best = Some(res) }
                        if cut { budgeted = true; break 'passes } // (the pass's routed nets went into best above)
                        if order.len() < 2 { break }
                        if n == 0 || next == order { break } order = next }
                    let best = best.unwrap_or_default();
                    let unrouted: Vec<String> = all.into_iter().filter(|n| !best.iter().any(|(net, _)| net == n)).collect();
                    (best, wof, budgeted, unrouted, board) })).await
                    .map_err(|_| format!("board routing timed out after {} (try routing fewer nets per kicad_edit call)", fmt_dur(route_limit)))?
                    .map_err(|e| format!("the router stopped: {e}"))?;
                let (mut items, mut routed, mut failed) = (vec![], vec![], vec![]);
                for (net, r) in res { let (r, why) = match r { Ok(r) => (r, None), Err((r, e)) => (r, Some(e)) };
                    for (a, z, l) in &r.tracks { items.push(json!({"@type": format!("{BT}Track"), "start": to_xy(a.0, a.1), "end": to_xy(z.0, z.1), "width": {"value_nm": nm(wof[&net])}, "layer": layer_enum(&copper[*l]), "net": {"name": net}})) }
                    for (p, s) in &r.vias { let (a, z) = (layer_enum(&copper[s.from]), layer_enum(&copper[s.to]));
                        if !self.vacated.is_empty() { stands.push(s.item_at(*p, &net, &copper)); }
                        // like one of the board's own vias of that kind where it has one (its filling, capping and tenting), else a plain one
                        let mut v = if s.like.is_object() && via.is_none() { let mut v = s.like.clone(); if let Some(o) = v.as_object_mut() { o.remove("id"); o.remove("parent"); } v }
                            else { json!({"@type": format!("{BT}Via"), "type": s.ty, "pad_stack": {"type": "PST_NORMAL", "layers": [a, z], "drill": {"start_layer": a, "end_layer": z, "diameter": to_xy(s.drill, s.drill), "shape": "DS_CIRCLE"}, "copper_layers": [{"layer": "BL_F_Cu", "shape": "PSS_CIRCLE", "size": to_xy(s.size, s.size)}]}}) };
                        v["position"] = to_xy(p.0, p.1); v["net"] = json!({"name": net}); items.push(v) }
                    let mut ls: Vec<&str> = r.tracks.iter().map(|t| copper[t.2].as_str()).collect(); ls.sort(); ls.dedup();
                    let mut row = json!({"net": net, "width": wof[&net], "length": (r.length * 1000.0).round() / 1000.0, "vias": r.vias.len(), "layers": ls});
                    // where it went (the viewer's Follow brings itself there; the person reads it as the extent of the new copper)
                    { let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN]; for (a, z, _) in &r.tracks { for p in [a, z] { b = [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)] } } for (p, _) in &r.vias { b = [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)] }
                      if b[0] <= b[2] { row["box"] = json!([b[0], b[1], b[2], b[3]]) } }
                    row["tracks"] = json!(r.tracks.len());
                    match why {
                        None => routed.push(row),
                        Some(e) => {
                            if e.contains("time budget ran out") { row["budgeted"] = json!(true) }
                            row["why"] = json!(e);
                            if let Some(fields) = r.diagnostics.as_object() { row.as_object_mut().unwrap().extend(fields.clone()) }
                            failed.push(row)
                        }
                    }
                }
                if atomic && (budgeted || !failed.is_empty() || !unrouted.is_empty()) {
                    let mut skipped = plan.skipped(&routed, &failed, &unrouted, &crossing, budgeted);
                    if budgeted { skipped["budget_s"] = json!(route_limit.as_secs_f64()) }
                    return Ok(skipped)
                }
                self.touched.extend(wof.keys().cloned());
                // a part's nets (its pads moved: a footprint was exchanged): what is left of an old track past where it still joins something is
                // cut back to there, or taken away when it joins nothing (KiCad calls it a dangling track)
                let (mut gone, mut cut): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
                if !self.vacated.is_empty() {
                    let mut open: Vec<(String, kr::P)> = self.vacated.iter().map(|v| (v.0.clone(), kr::P(v.1, v.2))).collect();
                    let pt = |v: &Value| kr::P(mm(&v["x_nm"]), mm(&v["y_nm"]));
                    let mut old: Vec<(Value, kr::P, kr::P, f64, String, bool)> = self.items("track").await?.into_iter().map(|(r, _)| r).filter(|r| r["net"]["name"].as_str().is_some_and(|n| self.vacated.iter().any(|x| x.0 == n) && !rip.iter().any(|x| x == n)))
                        .map(|r| { let (a, z, w, l) = (pt(&r["start"]), pt(&r["end"]), mm(&r["width"]["value_nm"]), format!("{}|{}", r["net"]["name"].as_str().unwrap_or(""), r["layer"].as_str().unwrap_or(""))); (r, a, z, w, l, true) }).collect();
                    let new: Vec<(kr::P, kr::P, f64, String)> = items.iter().filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Track"))).map(|i| (pt(&i["start"]), pt(&i["end"]), mm(&i["width"]["value_nm"]), format!("{}|{}", i["net"]["name"].as_str().unwrap_or(""), i["layer"].as_str().unwrap_or("")))).collect();
                    for _ in 0..40 { let mut changed = false;
                        for k in 0..old.len() { if !old[k].5 { continue } let (a, z, w, key) = (old[k].1, old[k].2, old[k].3, old[k].4.clone());
                            let Some((net, layer)) = key.rsplit_once('|') else { continue };
                            // only a track with an end where a pad stood (or where a track taken away for that ended)
                            let ends: Vec<bool> = [a, z].iter().map(|e| open.iter().any(|o| o.0 == net && o.1.dist(*e) < 0.02)).collect(); if !ends[0] && !ends[1] { continue }
                            let Some(li) = copper.iter().position(|c| layer_enum(c) == layer) else { continue };
                            // where along it (0 at its start, 1 at its end) something of its net joins it: another track's end, a pad, a via
                            let mut at: Vec<f64> = vec![]; let len = a.dist(z).max(1e-9); let along = |q: kr::P| (((q.0 - a.0) * (z.0 - a.0) + (q.1 - a.1) * (z.1 - a.1)) / (len * len)).clamp(0.0, 1.0);
                            for (j, o) in old.iter().enumerate() { if j != k && o.5 && o.4 == key { for q in [o.1, o.2] { if kr::seg_dist(q, a, z) <= w / 2.0 + 1e-3 { at.push(along(q)) } } for (q, t) in [(a, 0.0), (z, 1.0)] { if kr::seg_dist(q, o.1, o.2) <= o.3 / 2.0 + 1e-3 { at.push(t) } } } }
                            for o in new.iter().filter(|o| o.3 == key) { for q in [o.0, o.1] { if kr::seg_dist(q, a, z) <= w / 2.0 + 1e-3 { at.push(along(q)) } } for (q, t) in [(a, 0.0), (z, 1.0)] { if kr::seg_dist(q, o.0, o.1) <= o.2 / 2.0 + 1e-3 { at.push(t) } } }
                            for s in stands.iter().filter(|s| s.net == net) {
                                let mask = s.layers & (1 << li);
                                for (_, shape, copper) in s.shape.pieces(mask) {
                                    if !copper { continue }
                                    let t = along(shape.anchor(a));
                                    let n = kr::P(a.0 + (z.0 - a.0) * t, a.1 + (z.1 - a.1) * t);
                                    if shape.dist(n) <= 1e-3 { at.push(t) }
                                    for (q, end) in [(a, 0.0), (z, 1.0)] {
                                        if shape.dist(q) <= 1e-3 { at.push(end) }
                                    }
                                }
                            }
                            let (lo, hi) = at.iter().fold((f64::MAX, f64::MIN), |m, t| (m.0.min(*t), m.1.max(*t)));
                            // (the end that stood on the pad is the one cut back; the other end stays as it is)
                            let (lo, hi) = (if ends[0] { lo } else { 0.0 }, if ends[1] { hi } else { 1.0 });
                            let remove = at.is_empty() || (hi - lo) * len < 0.01;
                            if !remove && lo * len <= 0.01 && (1.0 - hi) * len <= 0.01 { continue }
                            // Test the actual rounded IPC endpoints against the same islands used by the router.
                            let point = |t: f64| to_xy(a.0 + (z.0 - a.0) * t, a.1 + (z.1 - a.1) * t);
                            let replacement = (!remove).then(|| (point(lo), point(hi)));
                            let kept = replacement.as_ref().map(|(u, v)| kr::Shape::Capsule(pt(u), pt(v), w / 2.0));
                            if board.loses_pour_contact(net, li, &kr::Shape::Capsule(a, z, w / 2.0), kept.as_ref()) { continue }
                            changed = true;
                            if let Some((na, nz)) = replacement {
                                old[k].1 = pt(&na); old[k].2 = pt(&nz); old[k].0["start"] = na; old[k].0["end"] = nz;
                                cut.retain(|c: &Value| c["id"] != old[k].0["id"]); cut.push(old[k].0.clone());
                            } else {
                                old[k].5 = false; gone.push(old[k].0["id"].clone());
                                for (e, was) in [(a, ends[0]), (z, ends[1])] { if !was { open.push((net.to_string(), e)) } }
                            }
                        }
                        if !changed { break } }
                    cut.retain(|c| !gone.contains(&c["id"]));
                }
                let trimmed = gone.len() + cut.len();
                self.vacated.clear();
                // a new track that ends part way along another of its net: that one is broken there, as KiCad's own router breaks a track at a
                // junction (an end on the middle of a track is a dangling end to KiCad's check)
                let mut broken: Vec<Value> = vec![];
                if !items.is_empty() {
                    let pt = |v: &Value| kr::P(mm(&v["x_nm"]), mm(&v["y_nm"])); let is_track = |i: &Value| i["@type"].as_str().is_some_and(|t| t.ends_with(".Track"));
                    let ends: Vec<(kr::P, String, String)> = items.iter().filter(|i| is_track(i)).flat_map(|i| [(pt(&i["start"]), i["net"]["name"].as_str().unwrap_or("").to_string(), i["layer"].as_str().unwrap_or("").to_string()), (pt(&i["end"]), i["net"]["name"].as_str().unwrap_or("").to_string(), i["layer"].as_str().unwrap_or("").to_string())]).collect();
                    let mut lines: Vec<(Value, bool)> = self.items("track").await?.into_iter().map(|(r, _)| (r, true)).filter(|(r, _)| !rip.iter().any(|n| r["net"]["name"] == n.as_str()) && !gone.contains(&r["id"]) && ends.iter().any(|e| r["net"]["name"] == e.1.as_str()))
                        .map(|(r, old)| (cut.iter().find(|v| v["id"] == r["id"]).cloned().unwrap_or(r), old)).collect();
                    lines.extend(items.iter().filter(|i| is_track(i)).cloned().map(|i| (i, false)));
                    let mut k = 0; let mut extra: Vec<Value> = vec![]; let mut changed: Vec<usize> = vec![];
                    while k < lines.len() { let (a, z) = (pt(&lines[k].0["start"]), pt(&lines[k].0["end"]));
                        let hit = ends.iter().find(|e| lines[k].0["net"]["name"] == e.1.as_str() && lines[k].0["layer"] == e.2.as_str() && kr::seg_dist(e.0, a, z) < 1e-3 && e.0.dist(a) > 0.01 && e.0.dist(z) > 0.01).map(|e| e.0);
                        match hit { Some(m) => { let mut rest = lines[k].0.clone(); if let Some(o) = rest.as_object_mut() { o.remove("id"); } rest["start"] = to_xy(m.0, m.1); lines[k].0["end"] = to_xy(m.0, m.1);
                                if lines[k].1 && !changed.contains(&k) { changed.push(k) } lines.push((rest.clone(), false)); extra.push(rest) }
                            None => k += 1 } }
                    broken = changed.iter().map(|k| lines[*k].0.clone()).collect();
                    // the new tracks as broken (those of this call), and the far halves of the old ones
                    let n_new = items.iter().filter(|i| is_track(i)).count(); let old_n = lines.len() - n_new - extra.len();
                    let mut fresh: Vec<Value> = lines[old_n..old_n + n_new].iter().map(|l| l.0.clone()).collect(); fresh.extend(extra); fresh.extend(items.iter().filter(|i| !is_track(i)).cloned()); items = fresh;
                }
                // All writes share one commit. A split of a trimmed track supersedes its trim.
                let deferred = self.deferred;
                self.route_delete(&plan.ids).await?;
                self.route_delete(&gone).await?;
                cut.retain(|v| !broken.iter().any(|t| t["id"] == v["id"]));
                broken.extend(cut);
                if !broken.is_empty() {
                    self.begin().await?; self.staged_refill.all = true;
                    let r = self.c.call(&format!("{C}UpdateItems"), json!({"header": self.header(&Value::Null), "items": broken})).await?;
                    route::check_items(&r, "updated_items", broken.len())?;
                    self.deferred += r["updated_items"].as_array().into_iter().flatten().filter(|i| i["status"]["code"] == "ISC_DEFERRED").count();
                }
                if !items.is_empty() {
                    self.begin().await?; self.staged_refill.all = true;
                    let r = self.c.call(&format!("{C}CreateItems"), json!({"header": self.header(&Value::Null), "items": items})).await?;
                    route::check_items(&r, "created_items", items.len())?;
                    if !failed.is_empty() { route::partial_ids(&mut failed, &items, &r) }
                }
                // nets that were already whole are counted, not listed
                let whole = routed.iter().filter(|r| r["length"] == 0.0).count(); routed.retain(|r| r["length"] != 0.0);
                let routed_total = routed.len();
                let mut out = if routed_total > CAP_ITEMS { routed.truncate(CAP_ITEMS); json!({"routed": routed, "routed_total": routed_total, "routed_truncated": routed_total - CAP_ITEMS}) } else { json!({"routed": routed}) };
                if atomic { out["atomic"] = json!(true); out["applied"] = json!(true); }
                if self.deferred > deferred { out["deferred"] = json!(self.deferred - deferred); }
                if ripped > 0 { out["ripped_up"] = json!(ripped) }
                if !crossing.is_empty() {
                    let ct = crossing.len();
                    if ct > CAP_ITEMS { crossing.truncate(CAP_ITEMS); out["rerouted_off_the_pads"] = json!(crossing); out["rerouted_off_the_pads_truncated"] = json!(ct - CAP_ITEMS); } else { out["rerouted_off_the_pads"] = json!(crossing) }
                }
                if trimmed > 0 { out["old_stubs_trimmed"] = json!(trimmed) }
                if whole > 0 { out["already_connected"] = json!(whole) }
                if !failed.is_empty() {
                    let ft = failed.len();
                    if ft > CAP_ITEMS { failed.truncate(CAP_ITEMS); out["failed"] = json!(failed); out["failed_total"] = json!(ft); out["failed_truncated"] = json!(ft - CAP_ITEMS); } else { out["failed"] = json!(failed) }
                }
                if budgeted {
                    out["budgeted"] = json!(true);
                    out["budget_s"] = json!(route_limit.as_secs_f64());
                    if !unrouted.is_empty() { out["unrouted"] = json!(unrouted) }
                    out["note"] = json!("The time budget ran out. Retry unattempted nets in `unrouted` and interrupted nets marked `budgeted` in `failed` with a larger budget. Use ripup: false to keep existing copper.");
                }
                Ok(out)
            }
            // Check.kedit: a dry run of planned copper against the board's own numbers (kroute::check_item): what it would violate,
            // before a track is created. Nothing is written, and KiCad's own DRC stays the judge of what the model does not know.
            "check" => {
                if !self.board { return Err("check checks a board's clearances: give a .kicad_pcb".into()) }
                use super::kroute as kr;
                let c = &op["check"];
                let (board, classes) = self.model().await?;
                let tracks = c["tracks"].as_array().cloned().unwrap_or_default();
                let vias = c["vias"].as_array().cloned().unwrap_or_default();
                if tracks.is_empty() && vias.is_empty() { return Err("check takes tracks: [{a: [x, y], b: [x, y], width, net, layer}] and/or vias: [{at: [x, y], size, drill, net}] in millimetres".into()) }
                let num = |v: f64| (v * 1000.0).round() / 1000.0;
                let viol = |vs: &[kr::Viol]| json!(vs.iter().map(|v| json!({"against": v.against, "need": num(v.need), "actual": num(v.actual), "at": [num(v.at.0), num(v.at.1)]})).collect::<Vec<_>>());
                let mut rows = vec![];
                for (i, t) in tracks.iter().enumerate() {
                    let (ax, ay) = pair(&t["a"]).ok_or(format!("check's track {}: a is [x, y] in mm", i + 1))?;
                    let (bx, by) = pair(&t["b"]).ok_or(format!("check's track {}: b is [x, y] in mm", i + 1))?;
                    let net = t["net"].as_str().unwrap_or("").to_string();
                    let lname = t["layer"].as_str().unwrap_or("");
                    let li = board.layer(lname).ok_or(format!("check's track {}: layer `{}` is none of this board's copper layers ({})", i + 1, lname, board.layers.join(", ")))?;
                    let width = t["width"].as_f64().filter(|w| *w > 0.0).unwrap_or_else(|| mm(&classes[&net]["board"]["track_width"]["value_nm"]));
                    if width <= 0.0 { return Err(format!("check's track {}: no track width for `{net}` (its net class says none): give width", i + 1)) }
                    let shape = kr::Shape::Capsule(kr::P(ax, ay), kr::P(bx, by), width / 2.0);
                    let vs = kr::check_item(&board, &shape, 1 << li, &net, kr::Kind::Track, 0.0);
                    let mut o = json!({"check": i + 1, "what": "track", "net": net, "layer": lname, "width": num(width), "clearance": num(board.net_clearance(&net)), "ok": vs.is_empty()});
                    if net.is_empty() { o["note"] = json!("no net: the board's minimum clearance kept") }
                    if !vs.is_empty() { o["violations"] = viol(&vs) }
                    rows.push(o);
                }
                for (i, v) in vias.iter().enumerate() {
                    let (x, y) = pair(&v["at"]).ok_or(format!("check's via {}: at is [x, y] in mm", i + 1))?;
                    let size = v["size"].as_f64().filter(|s| *s > 0.0).ok_or(format!("check's via {}: size is its pad's diameter in mm", i + 1))?;
                    let drill = v["drill"].as_f64().unwrap_or(0.0);
                    let net = v["net"].as_str().unwrap_or("").to_string();
                    let layers = match v["layers"].as_array() { Some(ls) => ls.iter().filter_map(|l| l.as_str().and_then(|l| board.layer(l))).fold(0u64, |m, i| m | 1 << i), None => (1u64 << board.layers.len()) - 1 };
                    let shape = kr::Shape::Circle(kr::P(x, y), size / 2.0);
                    let vs = kr::check_item(&board, &shape, layers, &net, kr::Kind::Via, drill);
                    let mut o = json!({"check": i + 1, "what": "via", "net": net, "at": [num(x), num(y)], "size": num(size), "clearance": num(board.net_clearance(&net)), "ok": vs.is_empty()});
                    if net.is_empty() { o["note"] = json!("no net: the board's minimum clearance kept") }
                    if !vs.is_empty() { o["violations"] = viol(&vs) }
                    rows.push(o);
                }
                Ok(json!({"checks": rows}))
            }
            "place_board" => self.place_board(op).await,
            "place" => {
                use super::kroute as kr;
                let pairs: Vec<(String, String)> = match &op["place"] { Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect(), Value::String(s) => vec![(s.clone(), op["near"].as_str().unwrap_or("").to_string())], _ => vec![] };
                if pairs.is_empty() || !self.board { return Err("place takes a board's parts and the pin each goes next to: {place: {\"C5\": \"U1.26\"}, within: 2}".into()) }
                let within = op["within"].as_f64().unwrap_or(2.0); self.settle(i).await?; let (mut board, _) = self.model().await?;
                let fps = self.items("footprint").await?; let fp = |r: &str| fps.iter().find(|(f, _)| text3(&f["reference_field"]) == r).map(|(f, _)| f.clone()).ok_or(format!("no footprint `{r}`"));
                let norm = |d: f64| { let x = d.rem_euclid(360.0); if x > 180.0 { x - 360.0 } else { x } };
                let (mut ups, mut rows) = (vec![], vec![]);
                for (r, target) in pairs {
                    let (tref, tpad) = target.rsplit_once('.').ok_or(format!("{r}: the pin it goes next to is REF.PAD, e.g. U1.26"))?; self.touched.push(r.clone());
                    let t = board.items.iter().find(|i| i.kind == kr::Kind::Pad && i.of.0 == tref && i.of.1 == tpad).ok_or(format!("no pad `{target}`"))?.clone();
                    let mut raw = fp(&r)?; let at = kr::P(mm(&raw["position"]["x_nm"]), mm(&raw["position"]["y_nm"])); let rot = raw["orientation"]["value_degrees"].as_f64().unwrap_or(0.0);
                    let trot = fp(tref)?["orientation"]["value_degrees"].as_f64().unwrap_or(0.0);
                    let mine: Vec<&kr::Item> = board.items.iter().filter(|i| i.kind == kr::Kind::Pad && i.of.0 == r).collect();
                    let pad = match op["pad"].as_str() { Some(p) => p.to_string(), None => mine.iter().find(|i| !t.net.is_empty() && i.net == t.net).map(|i| i.of.1.clone()).ok_or(format!("{r} has no pad on {target}'s net `{}`: say which with pad", t.net))? };
                    if mine.iter().any(|i| i.layers & t.layers == 0) { return Err(format!("{r} is not on {target}'s side of the board: flip it first with the flip op")) }
                    let turns: Vec<f64> = (0..4).map(|k| norm(trot + 90.0 * k as f64 - rot)).collect();
                    let (by, turn, d) = kr::place(&board, &r, &pad, at, t.shape.pad_center(), within, &turns)?;
                    board.move_pads(&r, at, turn, by);
                    for c in board.courtyards.iter_mut().filter(|c| c.0 == r) { if let kr::Shape::Poly(v) = kr::Shape::Poly(c.2.clone()).moved(at, turn, by) { c.2 = v } }
                    let (x, y, nr) = (((at.0 + by.0) * 1e4).round() / 1e4, ((at.1 + by.1) * 1e4).round() / 1e4, norm(rot + turn));
                    apply("footprint", &mut raw, &json!({"at": [x, y], "rot": nr}))?;
                    rows.push(json!({"ref": r, "at": [x, y], "rot": nr, "layer": layer_name(raw["layer"].as_str().unwrap_or("")), "pad": pad, "near": target, "distance": (d * 1000.0).round() / 1000.0})); ups.push((raw, Value::Null, false));
                }
                self.update("footprint", ups).await?;
                let placed_total = rows.len();
                if placed_total > CAP_ITEMS { rows.truncate(CAP_ITEMS); Ok(json!({"placed": rows, "placed_total": placed_total, "placed_truncated": placed_total - CAP_ITEMS})) } else { Ok(json!({"placed": rows})) }
            }
            "netclass" => { self.wrote = true;
                for (ty, msg) in netclass_msgs(&op["netclass"], &self.doc["project"])? {
                    self.c.call(&ty, msg).await?;
                    self.refill.all |= self.board;
                }
                // answered with the class as the project now has it
                let name = op["netclass"]["name"].clone(); let p = json!({"project": self.doc["project"]});
                let (cs, asg) = (self.c.call(&format!("{C}GetNetClasses"), p.clone()).await.unwrap_or_default(), self.c.call(&format!("{C}GetNetClassAssignments"), p).await.unwrap_or_default());
                Ok(json!({"netclass": netclass_row(&name, &cs, &asg)})) }
            "rule" => { self.wrote = true;
                let list = match &op["rule"] { Value::Array(a) => a.clone(), o => vec![o.clone()] };
                let (rm, up): (Vec<&Value>, Vec<&Value>) = list.iter().partition(|r| r["remove"].is_string());
                let r = self.c.call("kiapi.backplane.coedit.EditCustomRules", json!({"board": self.doc, "upsert": up.into_iter().map(rule_msg).collect::<Result<Vec<_>, _>>()?, "remove": rm.iter().map(|r| r["remove"].clone()).collect::<Vec<_>>()})).await?;
                if r["status"] == "CRS_INVALID" { return Err(format!("the rules do not parse: {}", r["error_text"].as_str().unwrap_or(""))) }
                self.refill.all |= self.board;
                Ok(json!({"rules": r["rules"].as_array().into_iter().flatten().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>()})) }
            // #2016: KiCad's own Optimize Selected Tracks (the fork's headless OptimizeTracks) on the lines of the tracks named, in this
            // call's commit; the pours are refilled after it with the rest of the call's copper
            "optimize" => {
                if !self.board { return Err("optimize works on a board's tracks".into()) }
                if !self.c.caps().iter().any(|c| c == OPTIMIZE_TRACKS) { return Err(format!("this KiCad runtime cannot optimize tracks (it lacks the `{OPTIMIZE_TRACKS}` capability): update KiCad's runtime")) }
                let target = &op["optimize"];
                let obtuse = op.get("obtuse").map(|v| v.as_bool().ok_or("optimize obtuse is true or false")).transpose()?.unwrap_or(false);
                self.settle(i).await?;
                let (ids, nets) = if target.as_str() == Some("selection") { (vec![], vec![]) } else {
                    let picked = optimize_targets(target)?;
                    // tracks and arcs, by selector ({kind, net, layer, near}: what the board viewer sends), by id, or by net (a part or pad: its nets)
                    let mut raws: Vec<Value> = vec![];
                    for sel in &picked.sels { for (raw, _) in self.pick(sel).await? { raws.push(raw) } }
                    if !picked.ids.is_empty() || !picked.names.is_empty() {
                        let mut all: Vec<Value> = vec![]; for kind in ["track", "arc"] { for (raw, _) in self.items(kind).await? { all.push(raw) } }
                        if let Some(id) = picked.ids.iter().find(|x| !all.iter().any(|r| r["id"]["value"].as_str() == Some(x.as_str()))) { return Err(format!("no track or arc has the id {id}")) }
                        let mut want: Vec<String> = vec![];
                        for p in &picked.names {
                            let mut of: Vec<String> = all.iter().filter_map(|r| r["net"]["name"].as_str()).filter(|n| !n.is_empty() && net_match(p, n)).map(str::to_string).collect();
                            if of.is_empty() { let (r, pad) = p.rsplit_once('.').map_or((p.as_str(), None), |(r, n)| (r, Some(n)));
                                for (fp, _) in self.items("footprint").await? { for row in pad_rows(&fp) { let (pr, net) = (row["ref"].as_str().unwrap_or(""), row["net"].as_str().unwrap_or(""));
                                    if !net.is_empty() && !of.iter().any(|x| x == net) && (pr == p || (pr == r && pad == row["pad"].as_str())) { of.push(net.to_string()) } } } }
                            if of.is_empty() { return Err(format!("no net, part or track matches `{p}`")) }
                            want.extend(of);
                        }
                        raws.extend(all.into_iter().filter(|r| picked.ids.iter().any(|x| r["id"]["value"].as_str() == Some(x.as_str())) || r["net"]["name"].as_str().is_some_and(|n| want.iter().any(|w| w == n))));
                    }
                    let (mut ids, mut nets): (Vec<Value>, Vec<String>) = (vec![], vec![]);
                    for raw in raws { let id = raw["id"].clone(); if id["value"].as_str().is_none_or(str::is_empty) || ids.contains(&id) { continue } ids.push(id);
                        if let Some(n) = raw["net"]["name"].as_str().filter(|n| !n.is_empty() && !nets.iter().any(|x| x == n)) { nets.push(n.to_string()) } }
                    if ids.is_empty() { return Err(format!("no track matches {target}")) }
                    (ids, nets)
                };
                self.begin_update().await?;
                let r = self.c.call(&format!("kiapi.backplane.{OPTIMIZE}"), json!({"board": self.doc, "items": ids, "require_obtuse_angles": obtuse})).await?;
                self.cache.clear();
                let n = |k: &str| r[k].as_i64().unwrap_or(0);
                // (nothing changed: nothing of the check's is this op's)
                if n("optimized") > 0 { self.staged_refill.all = true; if nets.is_empty() { self.touch_all = true } else { self.touched.extend(nets) } }
                Ok(json!({"considered": n("considered"), "optimized": n("optimized"), "skipped": n("skipped"), "skipped_diff_pair": n("skipped_diff_pair"), "skipped_arcs": n("skipped_arcs"),
                    "skipped_locked": n("skipped_locked"), "tracks_removed": r["removed"].as_array().map_or(0, Vec::len), "tracks_added": r["changed"].as_array().map_or(0, Vec::len)}))
            }
            "refill" => { self.wrote = true; self.settle(i).await?; let zs = match &op["refill"] { Value::Array(a) => a.iter().map(|i| json!({"value": i})).collect(), _ => vec![] };
                self.refill_zones(zs).await.inspect_err(|_| self.refill_failed = true)?;
                Ok(json!({"refilled": true})) }
            "reload_library" => {
                self.lib_kicked = false;
                self.templates.clear();
                reload::execute(self.c, &op["reload_library"], self.board).await
            }
            "import_netlist" => {
                if !self.board { return Err("import_netlist is for a board (.kicad_pcb)".into()) }
                let spec = import_netlist_spec(&op["import_netlist"], &self.path)?;
                self.settle(i).await?;
                let (net_path, temp_file, source) = if let Some(ref np) = spec.netlist {
                    (np.clone(), None, np.clone())
                } else {
                    let sch = spec.schematic.as_deref().unwrap_or("");
                    let exported = self.c.export_netlist(sch).await?;
                    let p = exported.as_str().ok_or("netlist export did not return a path")?.to_string();
                    (p.clone(), Some(p), sch.to_string())
                };
                let msg = import_netlist_msg(&spec, &self.doc, &net_path);
                let res = self.c.call(&format!("{B}ImportNetlist"), msg).await;
                if let Some(tf) = temp_file { let _ = std::fs::remove_file(tf); }
                let r = brief(res?);
                if !spec.dry_run {
                    self.wrote = true;
                    self.refill.all = true;
                    self.cache.clear();
                }
                let mut out = json!({"imported": source});
                if spec.dry_run { out["dry_run"] = json!(true); }
                if let Some(m) = r.as_object() { for (k, v) in m { out[k.as_str()] = v.clone(); } }
                Ok(out)
            }
            "page_settings" => {
                let sheet = self.sheet(if op["page_settings"]["sheet"].is_null() { &op["sheet"] } else { &op["page_settings"]["sheet"] }).await?;
                let mut doc = self.doc.clone();
                if !sheet.is_null() { doc["sheet_path"] = sheet; }
                let cur = self.c.call(&format!("{C}GetPageSettings"), json!({"document": doc})).await.unwrap_or_else(|_| json!({}));
                let ps = page_settings_msg(&op["page_settings"], &cur)?;
                self.c.call(&format!("{C}SetPageSettings"), json!({"document": doc, "page_settings": ps})).await?;
                self.wrote = true;
                Ok(json!({"page_settings": ps}))
            }
            "title_block" => {
                let sheet = self.sheet(if op["title_block"]["sheet"].is_null() { &op["sheet"] } else { &op["title_block"]["sheet"] }).await?;
                let mut doc = self.doc.clone();
                if !sheet.is_null() { doc["sheet_path"] = sheet; }
                let cur = self.c.call(&format!("{C}GetTitleBlockInfo"), json!({"document": doc})).await.unwrap_or_else(|_| json!({}));
                let tb = title_block_msg(&op["title_block"], &cur)?;
                self.c.call(&format!("{C}SetTitleBlockInfo"), json!({"document": doc, "title_block": tb})).await?;
                self.wrote = true;
                // Board text on copper can expand ${TITLE}, ${REVISION}, etc.
                self.refill.all |= self.board;
                Ok(json!({"title_block": tb}))
            }
            "place_footprint" => {
                if !self.board { return Err("place_footprint is for a board (.kicad_pcb)".into()) }
                let (entries, any_post) = batch::prepare_place_footprint_batch(&op["place_footprint"], self.header(&Value::Null))?;
                // If an earlier op left an open commit and this op needs a post-placement UpdateItems
                // commit boundary, settle earlier ops first so `split_state` stays exact on failure.
                if any_post { self.settle(i).await?; }
                self.begin().await?;
                let mut staged: Vec<(Value, Map<String, Value>, bool)> = Vec::with_capacity(entries.len());
                for entry in entries {
                    let mut item = self.place_from_library(&format!("{B}PlaceFootprintFromLibrary"), entry.msg).await.map_err(|e| format!("footprint {}: {e}", entry.lib))?;
                    let body = if !entry.post.is_empty() {
                        apply("footprint", &mut item, &Value::Object(entry.post.clone()))?
                    } else {
                        false
                    };
                    staged.push((item, entry.post, body));
                }
                // KiCad's `PlaceFootprintFromLibrary` stages new footprints inside `BOARD_COMMIT` without
                // inserting them into `board()` until `EndCommit(CMA_COMMIT)`. Calling `UpdateItems`
                // before that commit ends fails with `ISC_NONEXISTENT` (`board()->ResolveItem`).
                if any_post {
                    let m = self.message.clone();
                    let placed_ids: Vec<Value> = staged.iter().map(|(it, _, _)| it["id"].clone()).collect();
                    let placed_id_strs: Vec<String> = placed_ids
                        .iter()
                        .filter_map(|id| id["value"].as_str().filter(|s| !s.is_empty()).map(str::to_string))
                        .collect();
                    if let Err(ce) = self.end("CMA_COMMIT", &m).await {
                        self.ambiguous_retained = placed_id_strs;
                        return Err(format!(
                            "commit of staged footprint placement failed ({ce}); placed footprint(s) [{}] may remain on the board — inspect the board before retrying",
                            self.ambiguous_retained.join(", ")
                        ));
                    }
                    self.cache.clear();
                    let mut updated = Ok(());
                    for (item, post, body) in &staged {
                        if post.is_empty() { continue }
                        if self.field_fixes && post.keys().all(|k| matches!(k.as_str(), "value" | "ref")) {
                            self.only = post.keys().map(|k| if k == "value" { "value_field" } else { "reference_field" }).collect();
                        }
                        if let Err(e) = self.update("footprint", vec![(item.clone(), Value::Null, *body)]).await {
                            updated = Err(e);
                            break;
                        }
                    }
                    if let Err(e) = updated {
                        let mut rb_errors: Vec<String> = vec![];
                        let mut retained: Vec<String> = placed_id_strs.clone();
                        if let Err(de) = self.end("CMA_DROP", "").await {
                            rb_errors.push(format!("drop failed: {de}"));
                        }
                        if !placed_ids.is_empty() {
                            match self.begin().await {
                                Err(be) => rb_errors.push(format!("rollback BeginCommit failed: {be}")),
                                Ok(()) => match self.c.call(&format!("{C}DeleteItems"), json!({"header": self.header(&Value::Null), "item_ids": placed_ids})).await {
                                    Err(de) => {
                                        rb_errors.push(format!("rollback DeleteItems failed: {de}"));
                                        let _ = self.end("CMA_DROP", "").await;
                                    }
                                    Ok(dr) => {
                                        let rep = batch::check_rollback_delete(&dr, &placed_id_strs);
                                        rb_errors.extend(rep.errors);
                                        if let Err(ce) = self.end("CMA_COMMIT", &m).await {
                                            rb_errors.push(format!("rollback EndCommit failed: {ce}"));
                                        } else {
                                            retained = rep.retained_or_uncertain;
                                        }
                                        self.cache.clear();
                                    }
                                }
                            }
                        }
                        if !rb_errors.is_empty() || !retained.is_empty() {
                            self.ambiguous_retained = if retained.is_empty() { placed_id_strs } else { retained };
                            return Err(format!(
                                "{e}; rollback of placed footprint(s) [{}] was incomplete ({}) — inspect the board before retrying",
                                self.ambiguous_retained.join(", "),
                                rb_errors.join("; ")
                            ));
                        }
                        return Err(e);
                    }
                    if let Err(ce) = self.end("CMA_COMMIT", &m).await {
                        self.ambiguous_retained = placed_id_strs;
                        return Err(format!(
                            "commit of footprint field updates failed ({ce}); placed footprint(s) [{}] remain on the board — inspect the board before retrying",
                            self.ambiguous_retained.join(", ")
                        ));
                    }
                    self.split_state = batch::SplitState::ThroughOp(i + 1);
                    self.cache.clear();
                }
                let mut placed_rows = Vec::with_capacity(staged.len());
                for (item, post, _) in staged {
                    let mut r = row("footprint", &item, post.contains_key("fields"));
                    if let Some(rf) = r["ref"].as_str().filter(|s| !s.is_empty()) { self.added.push(rf.to_string()); }
                    let pads: Vec<Value> = pad_rows(&item).into_iter().map(|mut p| { if let Some(o) = p.as_object_mut() { o.remove("id"); o.remove("pin"); } p }).collect();
                    if !pads.is_empty() { r["pads"] = json!(pads); }
                    placed_rows.push(r);
                }
                if any_post { self.refill.all = true } else { self.staged_refill.all = true }
                Ok(json!({"placed": placed_rows}))
            }
            "revert" => {
                if op["revert"].as_bool() == Some(false) { return Err("revert takes true".into()) }
                self.reload_from_file().await?;
                Ok(json!({"reverted": self.path}))
            }
            "close" => {
                if op["close"].as_bool() == Some(false) { return Err("close takes true".into()) }
                if self.c.served() == Some(super::ipc::EMBEDDED) {
                    return Err("close is not allowed in the person's open KiCad: use revert to reload from disk, or ask the person to close it".into());
                }
                self.settle(i).await?;
                self.c.call(&format!("{C}CloseDocument"), json!({"document": self.doc})).await?;
                self.closed = true;
                self.wrote = false;
                self.cache.clear();
                self.refill = Refills::default();
                Ok(json!({"closed": self.path}))
            }
            "ipc" => { let ty = full_type(op["ipc"]["type"].as_str().ok_or("ipc is {type, message}")?); let mut msg = op["ipc"]["message"].clone(); if msg.is_null() { msg = json!({}) } fill(&mut msg, &self.doc);
                let command = ty.rsplit('.').next().unwrap_or("");
                let mut refill_now = false;
                if !super::ipc::is_read(&ty) {
                    self.wrote = true;
                    if batch::staged_ipc(command, self.commit.is_some()) {
                        self.begin().await?;
                        // Raw updates and deletes can omit the previous layer or even the item type.
                        if self.board && msg["dry_run"] != true && !matches!(command, "SetFootprint3DModels" | "EmbedBoard3DModels")
                            && (command != "CreateItems" || msg["items"].as_array().into_iter().flatten().any(|r| affects_pours(kind_of(r), r))) {
                            self.staged_refill.all = true;
                        }
                    } else if self.board && msg["dry_run"] != true && matches!(command,
                        "SetBoardDesignRules" | "SetBoardEnabledLayers" | "UpdateBoardStackup" | "SetCustomDesignRules"
                        | "EditCustomRules" | "SetNetClasses" | "SetNetClassAssignments" | "SetTextVariables" | "SetTitleBlockInfo"
                        | "SetCurrentVariant" | "SetVariantDescription" | "RenameVariant" | "DeleteVariant"
                        | "FlipItems" | "PlaceFootprintFromLibrary" | "ImportNetlist" | "UpdateBoardFromSchematic" | "OptimizeTracks"
                        | "SketchRoute" | "ReplicateLayout" | "UpdateFootprintsFromLibrary" | "ImportSpecctraSession") {
                        refill_now = true;
                    }
                }
                let reply = self.c.call(&ty, msg).await;
                if refill_now && reply.is_ok() {
                    self.refill.all = true;
                    self.cache.clear();
                }
                match command {
                    // Raw callers may issue the two setters separately. A failed batch
                    // cannot safely save in between, even if enabling layers succeeded.
                    "SetBoardEnabledLayers" | "UpdateBoardStackup" => {
                        self.stackup_unconfirmed = command == "SetBoardEnabledLayers" || reply.is_err();
                        self.cache.clear();
                    }
                    "EndCommit" if reply.is_err() => self.commit_unconfirmed = true,
                    "RefillZones" => {
                        self.refill_failed = reply.is_err();
                        if reply.is_ok() {
                            // The protobuf repeated field defaults to an empty list (all zones).
                            let ids = op["ipc"]["message"]["zones"].as_array().map(Vec::as_slice).unwrap_or_default();
                            self.refilled(ids);
                        }
                    }
                    _ => {}
                }
                Ok(brief(reply?)) }
            "describe" => describe::describe(&op["describe"], Some(self.board), Some(&self.c.caps()), EXTRA),
            _ => Err(unknown_op(op)),
        }
    }
}

/// The whole edit: `{path, ops: [...], message?, save?}` -> `{results: [...], saved}`.
/// A failed op drops the active commit. The error identifies earlier commits and immediate changes.
pub async fn run(c: &dyn Call, path: &str, a: &Value) -> Result<Value, String> {
    run_with_timeouts(c, path, a, Timeouts::default(), None).await
}

/// [`run`] with explicit per-step timeouts and an optional spill directory for oversized full reports.
pub async fn run_with_timeouts(
    c: &dyn Call,
    path: &str,
    a: &Value,
    timeouts: Timeouts,
    spill_dir: Option<&std::path::Path>,
) -> Result<Value, String> {
    run_with_timeouts_err(c, path, a, timeouts, spill_dir)
        .await
        .map_err(|e| e.message)
}

/// [`run_with_timeouts`] returning a structured [`batch::RunError`] so callers (e.g. `tool_kicad_edit`)
/// can expose `committed_through` and resumable `dropped_ops` on partial-commit failures.
pub async fn run_with_timeouts_err(
    c: &dyn Call,
    path: &str,
    a: &Value,
    timeouts: Timeouts,
    spill_dir: Option<&std::path::Path>,
) -> Result<Value, batch::RunError> {
    let ops = match &a["ops"] {
        Value::Array(o) if !o.is_empty() => o.clone(),
        _ => return Err(batch::RunError::plain(format!("ops is a list of edits: {}. {{\"describe\": true}} lists what each does", all_ops()))),
    };
    let board = if path.ends_with(".kicad_pcb") {
        true
    } else if path.ends_with(".kicad_sch") {
        false
    } else {
        return Err(batch::RunError::plain(
            "path is the board (.kicad_pcb) or the schematic (.kicad_sch) to edit".into(),
        ));
    };
    batch::validate_ops(&ops, board, path).map_err(batch::RunError::plain)?;
    let started = std::time::Instant::now();
    let deadline = started + timeouts.total;
    let want_timings = timing_log_enabled(a);
    let mut route_ms: u64 = 0;
    let patient = Patient {
        c,
        step: timeouts.busy_step,
        wait: timeouts.busy_wait,
        ipc: timeouts.ipc,
        heavy: timeouts.heavy,
        save: timeouts.save,
        cleanup: timeouts.cleanup,
        total: timeouts.total,
        deadline,
        post_commit: std::sync::atomic::AtomicBool::new(false),
    };
    let c: &dyn Call = &patient;
    // If every op is `close`, avoid opening a document that is already closed.
    let doc = if ops.iter().all(|o| verb(o) == "close") {
        let ty = if board { "DOCTYPE_PCB" } else { "DOCTYPE_SCHEMATIC" };
        match c.call(&format!("{C}GetOpenDocuments"), json!({"type": ty})).await.ok().and_then(|r| r["documents"].as_array().and_then(|docs| crate::agents::design::match_open_document(docs, path, ty))) {
            Some(d) => d,
            None => return Ok(json!({"results": ops.iter().map(|_| json!({"closed": path, "already_closed": true})).collect::<Vec<_>>()})),
        }
    } else {
        Run::open(c, path)
            .await
            .map_err(|e| batch::RunError::plain(if ipc_timed_out(&e) { format!("document open: {e}") } else { e }))?
    };
    let mut r = Run { c, path: path.to_string(), expect: vec![], deferred: 0, staged_refill: Refills::default(), refill_failed: false, sch_added: false, symbols_added: 0, pin_stubs_added: 0, explicit_wires_added: 0, planned: Default::default(), added: vec![], lib_kicked: false, pwr: None, touched: vec![], touch_all: false, vacated: vec![], field_fixes: c.caps().iter().any(|x| x == FIELD_FIXES), only: vec![], lib_step: std::time::Duration::from_millis(if cfg!(test) { 1 } else { 500 }), board, closed: false, doc, commit: None, sheets: None, refill: Refills::default(), wrote: false, cache: Default::default(),
        stackup_unconfirmed: false, commit_unconfirmed: false,
        message: a["message"].as_str().unwrap_or("kicad_edit").to_string(), split_state: batch::SplitState::None, ambiguous_retained: vec![], templates: Default::default(), timeouts: timeouts.clone(), deadline, live: None, staged: false, replaced: Default::default(),
        dir: std::path::Path::new(path).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(), new_sheets: vec![], stackup_file: if ops.len() != 1 { Err("send the one stackup op in a kicad_edit call of its own (no other ops)") } else if a["save"].as_bool() == Some(false) { Err("that way always saves: send the call without save: false") } else { Ok(()) } };
    // KiCad's own check before the edit, so the answer can say what the edit added to it (check: false leaves it out)
    let will_save = writes(&a["ops"]) && ops.iter().any(|o| !matches!(verb(o), "describe" | "find" | "reload_library" | "lib_inspect" | "lib_search" | "lib_table" | "lib_items" | "lib_item" | "lib_save" | "lib_import" | "revert" | "close" | ""));
    let checking = will_save && a["save"].as_bool().unwrap_or(true) && a["check"].as_bool().unwrap_or(true);
    let mut check_before_note: Option<String> = None;
    let before = if checking {
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        let lim = timeouts.check_before.min(rem);
        if lim.is_zero() {
            check_before_note = Some(format!("pre-edit DRC/ERC skipped (kicad_edit {} budget exhausted)", fmt_dur(timeouts.total)));
            Value::Null
        } else {
            match tokio::time::timeout(lim, c.check_before()).await {
                Ok(Ok(v)) => v,
                Ok(Err(_)) => Value::Null,
                Err(_) => {
                    check_before_note = Some(format!("pre-edit DRC/ERC timed out after {}; check delta skipped", fmt_dur(lim)));
                    Value::Null
                }
            }
        }
    } else {
        Value::Null
    };

    let ops_started = std::time::Instant::now();
    let mut results = vec![];
    let mut applied = vec![];
    for (i, op) in ops.iter().enumerate() {
        let is_route = verb(op) == "route";
        let op_t0 = std::time::Instant::now();
        let step_res = if std::time::Instant::now() >= deadline {
            Err(format!("kicad_edit timed out after {}", fmt_dur(timeouts.total)))
        } else {
            r.op(i, op).await
        };
        if is_route { route_ms += op_t0.elapsed().as_millis() as u64; }
        match step_res {
            Ok(v) => {
                if batch::applied_outside_commit(op, r.commit.is_some()) { applied.push(i); }
                results.push(v);
            }
            Err(e) => {
                let rollback = tokio::time::timeout(timeouts.cleanup, r.end("CMA_DROP", "")).await;
                let kept = kept_outside(&ops, &applied, path);
                let ran = if kept.is_empty() { String::new() } else { format!(" (already applied, not undone: {})", kept.join(", ")) };
                let retained_ids = std::mem::take(&mut r.ambiguous_retained);
                // A drop can only undo the current item commit. It cannot undo
                // an earlier EndCommit or a live board setter with a lost reply.
                let mut uncertain = Vec::new();
                match rollback {
                    Ok(Ok(())) if r.commit_unconfirmed => uncertain.push("KiCad did not confirm EndCommit".to_string()),
                    Ok(Ok(())) => {}
                    Ok(Err(why)) => uncertain.push(format!("Rollback is unconfirmed ({why})")),
                    Err(_) => uncertain.push(format!("CMA_DROP timed out after {}", fmt_dur(timeouts.cleanup))),
                }
                if r.stackup_unconfirmed {
                    uncertain.push("KiCad may have changed the enabled layers or physical stackup".to_string());
                }
                if !retained_ids.is_empty() {
                    uncertain.push(format!("Items may remain in the document (retained_ids: [{}])", retained_ids.join(", ")));
                }
                let replay_unsafe = !uncertain.is_empty();
                let e = if replay_unsafe {
                    let document = if r.board { "board" } else { "schematic" };
                    format!("{e}. {}. The {document} was not saved. Inspect the open {document} before saving or retrying", uncertain.join(". "))
                } else { e };
                // an op that needed the changes so far in the document (a find, a delete or set of what this call added, a symbol's placement)
                // ended that commit: what came before it stays, and is saved so the file and the document agree
                if r.split_state != batch::SplitState::None && !r.closed {
                    // The committed prefix and immediate edits (e.g. a title block)
                    // need the same refill and save budget as a successful batch.
                    patient.post_commit.store(true, std::sync::atomic::Ordering::Relaxed);
                    let want_save = a["save"].as_bool().unwrap_or(true);
                    let (saved_text, saved_ok) = if !want_save || replay_unsafe {
                        (String::new(), Some(false))
                    } else if r.refill_failed {
                        ("committed in KiCad but not saved because the zone refill failed. Refill before saving".to_string(), Some(false))
                    } else if let Err(fill_error) = r.refill_pending().await {
                        (format!("committed in KiCad but not saved because the zone refill failed ({fill_error}). Refill before saving"), Some(false))
                    } else {
                        match tokio::time::timeout(timeouts.save, r.c.call(&format!("{C}SaveDocument"), json!({"document": r.doc}))).await {
                            Ok(Ok(s)) if s["not_saved"].is_string() => (format!("committed, and KiCad had nothing to save ({})", s["not_saved"].as_str().unwrap_or("")), Some(true)),
                            Ok(Ok(_)) => ("committed and are saved".to_string(), Some(true)),
                            Ok(Err(se)) => (format!("committed in KiCad but the save failed ({se}): they are not on disk"), Some(false)),
                            Err(_) => (format!("committed in KiCad but the save timed out after {}: they may not be on disk", fmt_dur(timeouts.save)), Some(false)),
                        }
                    };
                    let mut report = batch::build_split_report(&ops, i, r.split_state, saved_ok, &applied);
                    if let Some(ref mut rep) = report {
                        if replay_unsafe {
                            rep.replay_unsafe = true;
                            rep.retained_ids = retained_ids.clone();
                        }
                    }
                    let ct = report.as_ref().map(|rep| rep.committed_through).unwrap_or(0);
                    let message = if replay_unsafe {
                        format!("op {} ({}): {e}. Earlier changes through op {ct} remain committed in KiCad{ran}. [committed_through: {ct}]", i + 1, verb(op))
                    } else {
                        match r.split_state {
                            batch::SplitState::SheetsInOp { op: split, .. } => {
                                let at = format!("op {split} ({})", verb(&ops[split - 1]));
                                let kept = format!("The new sheets of {at} and the changes before them");
                                if !want_save {
                                    format!("op {} ({}): {e}. {kept} were already committed in KiCad (not saved: save is false); the rest were dropped{ran}. Do not add those sheets again. [committed_through: {ct}]", i + 1, verb(op))
                                } else {
                                    format!("op {} ({}): {e}. {kept} were already {saved_text}; what else {at} adds and the later ops were dropped{ran}. Do not add those sheets again: send the rest, with sheet: \"name\" for what goes in one. [committed_through: {ct}]", i + 1, verb(op))
                                }
                            }
                            batch::SplitState::ThroughOp(split) => {
                                let at = format!("op {split} ({})", verb(&ops[split - 1]));
                                if !want_save {
                                    format!("op {} ({}): {e}. The changes through {at} were already committed in KiCad (not saved: save is false); the later ops were dropped{ran}. [committed_through: {ct}]", i + 1, verb(op))
                                } else {
                                    format!("op {} ({}): {e}. The changes through {at} were already {saved_text}; the later ops were dropped{ran}. [committed_through: {ct}]", i + 1, verb(op))
                                }
                            }
                            batch::SplitState::BeforeOp(split) => {
                                let at = format!("op {split} ({})", verb(&ops[split - 1]));
                                if applied.last().is_some_and(|&index| index >= ct) {
                                    let prior = if want_save { &saved_text[..] } else { "committed in KiCad (not saved: save is false)" };
                                    format!("op {} ({}): {e}. The changes before {at} were already {prior}. Later staged item changes were dropped{ran}. [committed_through: {ct}]", i + 1, verb(op))
                                } else if !want_save {
                                    format!("op {} ({}): {e}. The changes before {at} were already committed in KiCad (not saved: save is false); the rest were dropped{ran}. [committed_through: {ct}]", i + 1, verb(op))
                                } else {
                                    format!("op {} ({}): {e}. The changes before {at} were already {saved_text}; {at}'s own and the later ones were dropped{ran}. [committed_through: {ct}]", i + 1, verb(op))
                                }
                            }
                            batch::SplitState::None => unreachable!(),
                        }
                    };
                    let kept_results = results.into_iter().take(ct).collect();
                    return Err(batch::RunError {
                        message,
                        split: report,
                        partial_results: kept_results,
                        retained_ids,
                        replay_unsafe,
                    });
                }
                if replay_unsafe {
                    return Err(batch::RunError::ambiguous(
                        format!("op {} ({}): {e}{ran}.", i + 1, verb(op)),
                        retained_ids,
                    ));
                }
                // what is kept comes first: an agent told "nothing was saved" sends those again (report 10)
                if !kept.is_empty() {
                    return Err(batch::RunError::plain(format!("op {} ({}): {e}. Already applied, not undone: {}. This call's item changes were dropped and the document was not saved.", i + 1, verb(op), kept.join(", "))));
                }
                // an error that says itself what was or was not changed (a refusal before anything ran; a stackup in the file KiCad did not read again)
                if e.ends_with("The stackup was not changed") || e.contains(STACKUP_FILE_WRITTEN) { return Err(batch::RunError::plain(format!("op {} ({}): {e}.", i + 1, verb(op)))) }
                return Err(batch::RunError::plain(format!("op {} ({}): {e}. Nothing was saved; this call's item changes were dropped.", i + 1, verb(op))));
            }
        }
    }
    if r.closed {
        return Ok(json!({"results": results}));
    }
    let ops_ms = ops_started.elapsed().as_millis() as u64;
    let commit_t0 = std::time::Instant::now();
    let message = r.message.clone();
    r.end("CMA_COMMIT", &message).await.map_err(|e| {
        batch::RunError::ambiguous(if ipc_timed_out(&e) && !e.contains("request not sent") {
            format!("commit timed out ({e}): KiCad may have already applied these edits in the open editor, and saving has not been confirmed — inspect the document before retrying")
        } else {
            e
        }, vec![])
    })?;
    patient.post_commit.store(true, std::sync::atomic::Ordering::Relaxed);
    let commit_ms = commit_t0.elapsed().as_millis() as u64;
    let refill_t0 = std::time::Instant::now();
    let refill = r.refill_pending().await;
    let refill_ms = refill_t0.elapsed().as_millis() as u64;
    let mut out = json!({"results": results});
    if let Err(e) = refill {
        let refill_err = format!("zone refill: {e}");
        if want_timings {
            out["timings_ms"] = json!({"ops": ops_ms, "route": route_ms, "commit": commit_ms, "refill": refill_ms, "save": 0, "total": started.elapsed().as_millis() as u64});
        }
        out["committed"] = json!(true);
        if ipc_timed_out(&e) { out["refill_timed_out"] = json!(true); }
        out["refill_error"] = json!(refill_err.clone());
        out["saved"] = json!(false);
        out["not_saved"] = json!(format!("{refill_err}. The edit is already committed in the open editor, but saving has not been confirmed — do not send this call again. Send {{refill: []}} alone to refill and save."));
        cap_response(&mut out, RESPONSE_MAX_CHARS, spill_dir);
        return Ok(out);
    }
    let mut save_ms: u64 = 0;
    let mut saved_texts: Option<Vec<String>> = None;
    if r.wrote && a["save"].as_bool().unwrap_or(true) {
        let save_t0 = std::time::Instant::now();
        // the edit is committed (and its zones refilled) before the save: a refused or failed save is said with it, never as the call's
        // error, which reads as "nothing happened" and has the agent make every change a second time (#1169)
        let s = match r.c.call(&format!("{C}SaveDocument"), json!({"document": r.doc})).await {
            Ok(s) => { save_ms = save_t0.elapsed().as_millis() as u64; s },
            Err(e) => {
                save_ms = save_t0.elapsed().as_millis() as u64;
                out["saved"] = json!(false);
                out["not_saved"] = json!(format!("{e} The edit itself is made in the open editor: do not send this call again."));
                if want_timings {
                    out["timings_ms"] = json!({"ops": ops_ms, "route": route_ms, "commit": commit_ms, "refill": refill_ms, "save": save_ms, "total": started.elapsed().as_millis() as u64});
                }
                cap_response(&mut out, RESPONSE_MAX_CHARS, spill_dir);
                return Ok(out)
            }
        };
        // the save gate's word (nothing to write; only KiCad's own load change) is not a save; a save says what else it wrote
        if s["not_saved"].is_string() { out["saved"] = json!(false); out["not_saved"] = s["not_saved"].clone() } else { out["saved"] = json!(path) }
        for k in ["format_upgrade", "kicad_load_changes", "detached_kicad"] { if s[k].is_string() { out[k] = s[k].clone() } }
        if out["saved"].is_string() && !r.board { saved_texts = r.c.sheet_texts(); }
        // what was set on symbols is read back from the saved sheet files, never taken on the API's word (a sub-sheet's symbol most of all)
        if r.deferred == 0 { if let Some(ref texts) = saved_texts {
            let wrong: Vec<String> = r.expect.iter().filter(|(rf, n, v)| !file_prop(texts, rf, n, v)).map(|(rf, n, _)| format!("{rf} {n}")).collect();
            if !wrong.is_empty() { return Err(batch::RunError::plain(format!("saved, but the schematic's files do not show: {}. KiCad did not take those; read them with find and set them again.", wrong.join(", ")))) }
        } }
        // the parts this call added, with the net each pin is now on (the saved schematic's own netlist)
        if out["saved"].is_string() && !r.board && !r.added.is_empty() {
            let rem = deadline.saturating_duration_since(std::time::Instant::now());
            let lim = timeouts.nets.min(rem);
            if lim.is_zero() {
                out["nets_note"] = json!(format!("schematic netlist export skipped (kicad_edit {} budget exhausted; edit was saved)", fmt_dur(timeouts.total)));
            } else {
                match tokio::time::timeout(lim, r.c.nets()).await {
                    Ok(Ok(all)) => {
                        let mut m = Map::new();
                        let mut size = 2usize;
                        let mut omitted = 0usize;
                        for a_ref in &r.added {
                            if let Some(pins) = all.get(a_ref.as_str()).filter(|v| v.is_object()) {
                                let plen = serde_json::to_string(pins).map(|s| s.len()).unwrap_or(0) + a_ref.len() + 6;
                                if m.len() >= CAP_ITEMS || (size + plen > NETS_MAX_CHARS && !m.is_empty()) {
                                    omitted += 1;
                                    continue;
                                }
                                size += plen;
                                m.insert(a_ref.clone(), pins.clone());
                            }
                        }
                        if !m.is_empty() { out["nets"] = Value::Object(m); }
                        if omitted > 0 { out["nets_truncated"] = json!(omitted); }
                    }
                    Ok(Err(_)) => {}
                    Err(_) => {
                        out["nets_note"] = json!(format!("schematic netlist export timed out after {} (edit was saved)", fmt_dur(lim)));
                    }
                }
            }
        }
        if out["saved"].is_string() {
            if let Some(note) = check_before_note {
                out["check_note"] = json!(note);
            } else if !before.is_null() {
                let rem = deadline.saturating_duration_since(std::time::Instant::now());
                let lim = timeouts.check_after.min(rem);
                if lim.is_zero() {
                    out["check"] = json!({"error": format!("post-edit DRC/ERC skipped (kicad_edit {} budget exhausted; edit was saved)", fmt_dur(timeouts.total))});
                } else {
                    match tokio::time::timeout(lim, r.c.check()).await {
                        Ok(Ok(mut now)) if !now.is_null() => {
                            // a before-list the background check kept without the library checks (its memory guard, checkrun.rs) is a smaller
                            // population than kicad-cli reports: the after loses its library findings too, so one the board or sheet had before
                            // the edit is not read as something the edit added
                            if before["lib"] == false { let src = if r.board { "drc" } else { "erc" }; library_free(&mut now, src); }
                            out["check"] = check_delta(&before, &now, if r.touch_all || !r.board { &[] } else { &r.touched });
                        }
                        Ok(_) => {}
                        Err(_) => {
                            out["check"] = json!({"error": format!("post-edit DRC/ERC timed out after {} (edit was saved)", fmt_dur(lim))});
                        }
                    }
                }
            }
        }
    }
    if r.wrote && !r.board {
        let stats = saved_texts.as_deref().map(sch_quality_from_texts);
        let quality = if r.sch_added {
            let s = stats.clone().unwrap_or_default();
            sch_quality_lint(&s, r.symbols_added, r.pin_stubs_added, r.explicit_wires_added)
        } else {
            None
        };
        let geom = saved_texts.as_deref().map(super::schlint::check_sheets);
        if let Some(lint) = merge_schematic_lint(quality, stats.as_ref(), geom.as_ref()) {
            out["schematic_lint"] = lint;
        }
    }
    if want_timings {
        let total_ms = started.elapsed().as_millis() as u64;
        out["timings_ms"] = json!({"ops": ops_ms, "route": route_ms, "commit": commit_ms, "refill": refill_ms, "save": save_ms, "total": total_ms});
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!("kicad_edit timings ({path}): ops={ops_ms}ms route={route_ms}ms commit={commit_ms}ms refill={refill_ms}ms save={save_ms}ms total={total_ms}ms\n"),
        );
    }
    cap_response(&mut out, RESPONSE_MAX_CHARS, spill_dir);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // check_delta as it was before #2010 (linear search + swap_remove): the count-map match must give the same answer.
    fn old_check_delta(before: &Value, after: &Value, touched: &[String]) -> Value {
        let (mut was, now) = (findings(before).iter().map(|f| finding_key(f)).collect::<Vec<_>>(), findings(after)); let left = now.len(); let (mut new, mut elsewhere) = (vec![], vec![]);
        let on = |f: &str| touched.is_empty() || touched.iter().any(|t| f.contains(&format!("[{t}]")) || f.split(|c: char| !(c.is_alphanumeric() || c == '#' || c == '_')).any(|w| w == t));
        for f in now { match was.iter().position(|w| *w == finding_key(&f)) { Some(i) => { was.swap_remove(i); } None if on(&f) => new.push(f), None => elsewhere.push(f) } }
        let by = if after["sheets"].is_array() { "KiCad's ERC of the saved schematic" } else { "KiCad's DRC of the saved board, schematic parity included" };
        let mut o = json!({"by": by, "new": new.iter().take(12).collect::<Vec<_>>(), "left": left});
        if new.len() > 12 { o["more"] = json!(new.len() - 12) }
        if !elsewhere.is_empty() { o["elsewhere"] = json!({"count": elsewhere.len(), "first": elsewhere.iter().take(3).collect::<Vec<_>>(), "note": "on items this edit did not work on: a refill or the file's first save moves such findings about; they are this edit's only if its copper cut a pour there"}) }
        if !was.is_empty() { o["gone"] = json!(was.len()) }
        o
    }
    #[test] fn check_delta_count_map_matches_the_linear_match() {
        let mut x = 7u64; let mut r = move |m: u64| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (x >> 33) % m };
        let mk = |n: usize, r: &mut dyn FnMut(u64) -> u64| -> Value { let v: Vec<Value> = (0..n).map(|_| { let (k, net, at) = (r(4), r(6), r(5)); let ty = ["clearance", "unconnected_items", "shorting_items", "track_dangling"][k as usize];
            json!({"type": ty, "description": "d", "severity": "error",
                "items": [{"description": format!("Pad {} [/N{net}] of R{} on F.Cu", r(3), r(4)), "pos": {"x": at as f64 * 0.5 + r(2) as f64 * 1e-4, "y": 1.0}}]}) }).collect();
            json!({"violations": v, "unconnected_items": [], "schematic_parity": []}) };
        for round in 0..300 {
            let (nb, na) = (r(40) as usize, r(40) as usize); let (b4, aft) = (mk(nb, &mut r), mk(na, &mut r));
            let touched: Vec<String> = match round % 3 { 0 => vec![], 1 => vec!["/N1".into()], _ => vec!["R2".into(), "/N3".into()] };
            assert_eq!(check_delta(&b4, &aft, &touched), old_check_delta(&b4, &aft, &touched), "round {round}");
            assert_eq!(check_delta(&aft, &aft, &touched), old_check_delta(&aft, &aft, &touched));
        }
    }
    #[test] fn units_and_names() {
        assert_eq!(mm(&json!("157250000")), 157.25); assert_eq!(nm(98.5), json!("98500000")); assert_eq!(nm(-0.000001), json!("-1"));
        assert_eq!((layer_name("BL_In1_Cu"), layer_enum("Edge.Cuts"), layer_enum("BL_F_Cu")), ("In1.Cu".into(), "BL_Edge_Cuts".into(), "BL_F_Cu".into()));
        assert!(glob("/U*D+", "/U12D+") && glob("R?", "R1") && !glob("R?", "R10") && glob("*", "") && !glob("C1", "C10") && glob("LOGO*", "LOGO4"));
        assert_eq!(full_type("kiapi.board.commands.CreateItems"), "kiapi.common.commands.CreateItems");
        assert_eq!((full_type("RefillZones"), full_type("EditCustomRules"), full_type("kiapi.x.Unknown")), ("kiapi.board.commands.RefillZones".into(), "kiapi.backplane.coedit.EditCustomRules".into(), "kiapi.x.Unknown".into()));
    }
    fn fp(r: &str, v: &str, x: i64, y: i64) -> Value {
        json!({"id": {"value": format!("id-{r}")}, "position": {"x_nm": x.to_string(), "y_nm": y.to_string()}, "orientation": {"value_degrees": -90.0}, "layer": "BL_B_Cu",
            "reference_field": {"text": {"text": {"text": r}}}, "value_field": {"text": {"text": {"text": v}}},
            "definition": {"items": [{"@type": format!("{BT}Field"), "name": "MPN", "text": {"text": {"text": "X1"}}}, {"@type": format!("{BT}Pad"), "id": {"value": "p1"}, "number": "1", "net": {"name": "GND"}, "position": {"x_nm": "1000000", "y_nm": "2000000"}}]}})
    }
    #[test] fn rows_are_short_and_selectors_match_them() {
        let f = fp("R1", "10k", 150400000, 96750000); let r = row("footprint", &f, true);
        assert_eq!(r, json!({"id": "id-R1", "ref": "R1", "value": "10k", "at": [150.4, 96.75], "rot": -90.0, "layer": "B.Cu", "fields": {"MPN": "X1"}}));
        assert!(row("footprint", &f, false).to_string().len() < 100 && row("footprint", &f, false).get("fields").is_none());
        for (sel, want) in [(json!({"ref": "R*"}), true), (json!({"ref": ["C1", "R1"]}), true), (json!({"ref": "R2"}), false), (json!({"layer": "B.Cu", "value": "10k"}), true), (json!({"near": [150.0, 96.75, 0.5]}), true),
            (json!({"near": [150.0, 96.75, 0.3]}), false), (json!({"at": [150.4, 96.75]}), true), (json!({"rot": -90}), true), (json!({"net": "GND"}), false), (json!({"kind": "footprint", "fields": true, "limit": 3}), true)] {
            assert_eq!(matches(&sel, &r), want, "{sel}");
        }
        assert_eq!(pad_rows(&f), vec![json!({"id": "p1", "ref": "R1", "pad": "1", "net": "GND", "at": [1.0, 2.0], "pin": ""})]);
        let z = json!({"id": {"value": "z"}, "layers": ["BL_B_Cu"], "copper_settings": {"net": {"name": "+1V8"}, "clearance": {"value_nm": "150000"}, "min_thickness": {"value_nm": "150000"}}, "outline": {"polygons": [{"outline": {"nodes": [1, 2, 3]}}]}, "filled_polygons": [1]});
        assert_eq!(row("zone", &z, false), json!({"id": "z", "name": "", "net": "+1V8", "layers": ["B.Cu"], "priority": 0, "clearance": 0.15, "min_width": 0.15, "corners": 3, "type": ""}));
        assert!(matches(&json!({"layers": ["B.Cu"]}), &row("zone", &z, false)) && matches(&json!({"layers": "B.Cu"}), &json!({"layers": ["B.Cu", "F.Cu"]})) && !matches(&json!({"layers": ["B.Cu"]}), &json!({"layers": ["B.Cu", "F.Cu"]})));
    }
    #[test] fn a_moved_footprint_takes_its_fields_along() {
        // report 09: C226 at (42.255, 66.485) rot 0, its Reference 2.3 mm above it, moved to (241, 131) rot 90
        let at = |x: f64, y: f64| json!({"x_nm": nm(x), "y_nm": nm(y)});
        let field = |name: &str, x: f64, y: f64| json!({"@type": format!("{BT}Field"), "name": name, "text": {"text": {"text": name, "position": at(x, y)}}});
        let c226 = || json!({"position": at(42.255, 66.485), "orientation": {"value_degrees": 0.0}, "reference_field": {"text": {"text": {"text": "C226", "position": at(42.255, 64.185)}}},
            "value_field": {"text": {"text": {"text": "22uF", "position": at(42.255, 68.785)}}}, "datasheet_field": {"text": {"text": {"text": "~", "position": at(42.255, 66.485)}}},
            "definition": {"items": [field("MPN", 43.255, 66.485), {"@type": format!("{BT}Pad"), "number": "1", "position": at(40.78, 66.485)}]}});
        let place = |f: &Value, k: &str| (mm(&f[k]["text"]["text"]["position"]["x_nm"]), mm(&f[k]["text"]["text"]["position"]["y_nm"]));
        let mut f = c226();
        assert_eq!(apply("footprint", &mut f, &json!({"at": [241, 131], "rot": 90})), Ok(false));
        assert_eq!((f["position"].clone(), f["orientation"]["value_degrees"].clone()), (at(241.0, 131.0), json!(90.0)));
        // 2.3 mm from the new origin, turned with it (KiCad's +90 takes the part's up, -y, to -x), not left at (42.255, 64.185)
        assert_eq!(place(&f, "reference_field"), (238.7, 131.0));
        assert_eq!(place(&f, "value_field"), (243.3, 131.0));
        assert_eq!(place(&f, "datasheet_field"), (241.0, 131.0));
        // a field of the body too, for an update that sends the body
        assert_eq!((mm(&f["definition"]["items"][0]["text"]["text"]["position"]["x_nm"]), mm(&f["definition"]["items"][0]["text"]["text"]["position"]["y_nm"])), (241.0, 130.0));
        // pads are KiCad's to move (the update goes without the body)
        assert_eq!(f["definition"]["items"][1]["position"], at(40.78, 66.485));
        // a move alone: every field by the same step (C101 by [20, 0])
        let mut f = json!({"position": at(18.175, 52.125), "orientation": {"value_degrees": 0.0}, "reference_field": {"text": {"text": {"text": "C101", "position": at(18.18, 50.27)}}}});
        apply("footprint", &mut f, &json!({"at": [38.175, 52.125]})).unwrap();
        assert_eq!(place(&f, "reference_field"), (38.18, 50.27));
        // a turn alone, about where it is: back from 90 to 0 puts the Reference above the part again
        let mut f = c226(); apply("footprint", &mut f, &json!({"at": [241, 131], "rot": 90})).unwrap(); apply("footprint", &mut f, &json!({"rot": 0})).unwrap();
        assert_eq!((f["position"].clone(), place(&f, "reference_field"), place(&f, "value_field")), (at(241.0, 131.0), (241.0, 128.7), (241.0, 133.3)));
        // a field without a place is left as it is, and a bad `at` is still an error
        let mut f = fp("R1", "10k", 1000000, 2000000); apply("footprint", &mut f, &json!({"at": [3, 4], "rot": 0})).unwrap(); assert!(f["reference_field"]["text"]["text"].get("position").is_none());
        assert!(apply("footprint", &mut fp("R1", "10k", 0, 0), &json!({"at": "here"})).is_err());
    }
    #[test] fn set_changes_only_what_it_names() {
        let mut f = fp("R1", "10k", 1000000, 2000000);
        assert_eq!(apply("footprint", &mut f, &json!({"at": [3, 4.5], "rot": 90, "value": "10k 1%"})), Ok(false));
        assert_eq!((f["position"].clone(), f["orientation"]["value_degrees"].clone(), text3(&f["value_field"]), f["layer"].clone()), (json!({"x_nm": "3000000", "y_nm": "4500000"}), json!(90.0), "10k 1%", json!("BL_B_Cu")));
        assert_eq!(apply("footprint", &mut f, &json!({"fields": {"MPN": "RC0603", "LCSC": "C1"}})), Ok(true));
        let its = f["definition"]["items"].as_array().unwrap(); assert_eq!((its.len(), text3(&its[0]), its[2]["text"]["layer"].clone(), text3(&its[2])), (3, "RC0603", json!("BL_B_Fab"), "C1"));
        assert!(slim("footprint", f.clone(), false).get("definition").is_none() && slim("footprint", f.clone(), true).get("definition").is_some());
        let mut z = json!({"copper_settings": {"clearance": {"value_nm": "150000"}, "island_mode": "IRM_ALWAYS"}, "filled": true, "filled_polygons": [1]});
        apply("zone", &mut z, &json!({"clearance": 0.2, "min_width": 0.25, "name": "PWR", "raw": {"copper_settings": {"island_mode": "IRM_NEVER"}}})).unwrap();
        assert_eq!(slim("zone", z, false), json!({"name": "PWR", "copper_settings": {"clearance": {"value_nm": "200000"}, "min_thickness": {"value_nm": "250000"}, "island_mode": "IRM_NEVER"}}));
        let mut s = json!({"position": {"x_nm": "1", "y_nm": "2"}, "value_field": {"text": {"text": "10K", "attributes": {"visible": true}}}, "user_fields": [{"name": "MPN", "text": {"text": "old"}}], "definition": {"big": 1}});
        apply("symbol", &mut s, &json!({"value": "10k", "fields": {"MPN": "new", "Tol": "1%"}})).unwrap();
        assert_eq!((text2(&s["value_field"]), s["value_field"]["text"]["attributes"]["visible"].clone(), text2(&s["user_fields"][0]), text2(&s["user_fields"][1]), s["user_fields"][1]["visible"].clone()), ("10k", json!(true), "new", "1%", json!(false)));
        assert!(slim("symbol", s, false).get("definition").is_none());
        assert!(apply("track", &mut json!({}), &json!({"colour": "red"})).unwrap_err().contains("no settable `colour`"));
    }
    #[test] fn add_builds_kicads_items() {
        let t = build(&json!({"track": {"from": [157.25, 100.25], "to": [157.25, 98.5], "width": 0.25, "layer": "B.Cu", "net": "GND"}})).unwrap();
        assert_eq!(t, vec![json!({"@type": "type.googleapis.com/kiapi.board.types.Track", "start": {"x_nm": "157250000", "y_nm": "100250000"}, "end": {"x_nm": "157250000", "y_nm": "98500000"}, "width": {"value_nm": "250000"}, "layer": "BL_B_Cu", "net": {"name": "GND"}})]);
        let v = &build(&json!({"via": {"at": [1, 2], "size": 0.6, "drill": 0.3, "net": "GND"}})).unwrap()[0];
        assert_eq!((v["type"].clone(), v["pad_stack"]["drill"]["diameter"].clone(), v["pad_stack"]["copper_layers"][0]["size"]["x_nm"].clone(), v["pad_stack"]["layers"].clone()), (json!("VT_THROUGH"), json!({"x_nm": "300000", "y_nm": "300000"}), json!("600000"), json!(["BL_F_Cu", "BL_B_Cu"])));
        assert_eq!(build(&json!({"wire": [[0, 0], [0, 5.08], [2.54, 5.08]]})).unwrap().len(), 2);
        let s = &build(&json!({"symbol": {"lib": "Connector:TestPoint", "ref": "TP1", "value": "CLK", "at": [250.19, 60.96]}})).unwrap()[0];
        assert_eq!((s["definition"]["id"].clone(), text2(&s["reference_field"]), text2(&s["value_field"]), s["transform"]["orientation"].clone()), (json!({"library_nickname": "Connector", "entry_name": "TestPoint"}), "TP1", "CLK", json!("SSO_0")));
        assert_eq!(build(&json!({"label": {"text": "CLK", "at": [1, 2], "type": "global"}})).unwrap()[0]["@type"], json!("type.googleapis.com/kiapi.schematic.types.GlobalLabel"));
        let l = &build(&json!({"label": {"text": "CLK", "at": [1.27, 2.54], "dir": "right"}})).unwrap()[0];
        assert_eq!((l["@type"].clone(), l["spin_style"].clone(), l["position"].clone()), (json!("type.googleapis.com/kiapi.schematic.types.LocalLabel"), json!("SLSS_RIGHT"), json!({"x_nm": "1270000", "y_nm": "2540000"})));
        assert!(build(&json!({"label": {"text": "CLK", "at": [1, 2]}})).unwrap()[0]["spin_style"].is_null() && build(&json!({"label": {"text": "CLK", "at": [1, 2], "dir": "north"}})).unwrap_err().contains("label.dir"));
        // KiCad's name for the marker is NoConnectMarker: "NoConnect" is no type of its API and the add was refused whole.
        let n = &build(&json!({"no_connect": [2.54, 5.08]})).unwrap()[0];
        assert_eq!(n, &json!({"@type": "type.googleapis.com/kiapi.schematic.types.NoConnectMarker", "position": {"x_nm": "2540000", "y_nm": "5080000"}}));
        assert_eq!((kind_of(n), kind_of(&json!({"@type": "type.googleapis.com/kiapi.schematic.types.Junction"}))), ("no_connect", "junction"));
        assert_eq!(build(&json!({"@type": "x", "a": 1})).unwrap(), vec![json!({"@type": "x", "a": 1})]);
        assert!(build(&json!({"track": {"from": [1, 2]}})).is_err() && build(&json!({"blob": 1})).unwrap_err().contains("cannot add `blob`"));
    }
    #[test] fn netclasses_rules_and_raw_messages() {
        let p = json!({"name": "P", "path": "/p"});
        let m = netclass_msgs(&json!({"name": "USB", "clearance": 0.15, "track_width": 0.2, "diff_pair_width": 0.2, "diff_pair_gap": 0.18, "patterns": ["/U*D+", "/D-"]}), &p).unwrap();
        assert_eq!(m[0], ("kiapi.common.commands.SetNetClasses".into(), json!({"project": p, "merge_mode": "MMM_MERGE", "net_classes": [{"name": "USB", "type": "NCT_EXPLICIT", "board": {"clearance": {"value_nm": "150000"}, "track_width": {"value_nm": "200000"}, "diff_pair_track_width": {"value_nm": "200000"}, "diff_pair_gap": {"value_nm": "180000"}}}]})));
        assert_eq!(m[1].1["pattern_assignments"], json!([{"pattern": "/U*D+", "netclass": "USB"}, {"pattern": "/D-", "netclass": "USB"}]));
        assert_eq!(netclass_msgs(&json!({"name": "USB", "patterns": ["/D+"]}), &p).unwrap().len(), 1, "patterns alone do not touch the class");
        assert_eq!(netclass_row(&json!("USB"), &json!({"net_classes": [{"name": "Default"}, {"name": "USB", "board": {"clearance": {"value_nm": "150000"}, "diff_pair_track_width": {"value_nm": "200000"}}}]}), &json!({"pattern_assignments": [{"pattern": "/D+", "netclass": "USB"}, {"pattern": "X", "netclass": "Default"}]})),
            json!({"name": "USB", "clearance": 0.15, "diff_pair_width": 0.2, "patterns": ["/D+"]}));
        assert_eq!(rule_msg(&json!({"name": "usb", "condition": "A.NetClass == 'USB'", "constraints": [{"type": "clearance", "min": 0.2}, {"type": "via_count", "max": 2}], "layer": "F.Cu"})).unwrap(),
            json!({"name": "usb", "condition": "A.NetClass == 'USB'", "constraints": [{"type": "CRCT_CLEARANCE", "numeric": {"min": 200000}}, {"type": "CRCT_VIA_COUNT", "numeric": {"max": 2}}], "single_layer": "BL_F_Cu"}));
        let mut msg = json!({"board": "$doc", "x": [{"project": "$project"}]}); fill(&mut msg, &json!({"type": "DOCTYPE_PCB", "project": p}));
        assert_eq!(msg, json!({"board": {"type": "DOCTYPE_PCB", "project": p}, "x": [{"project": p}]}));
        assert_eq!(brief(json!({"header": {}, "status": "IRS_OK", "created_items": [{"status": {"code": "ISC_OK"}, "item": {"id": {"value": "a"}, "big": 1}}, {"status": {"code": "ISC_INVALID_DATA"}, "item": {}}]})), json!({"status": "IRS_OK", "created_items": ["a", {"id": null, "status": {"code": "ISC_INVALID_DATA"}}]}));
        assert_eq!(brief(json!({"@type": "google.protobuf.Empty", "bytes": ""})), json!({}));
    }

    /// A stand-in schematic for new sheets: the root sheet, the sheet symbols created so far (in the hierarchy once their commit has
    /// ended, as in KiCad), the files that are on disk, and every command.
    struct Sheets { log: Mutex<Vec<(String, Value)>>, made: Mutex<Vec<Value>>, live: Mutex<usize>, on_disk: Vec<&'static str>, dirs: Mutex<Vec<String>>, fail: Option<&'static str> }
    impl Call for Sheets {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { Box::pin(async move {
            let short = ty.rsplit('.').next().unwrap_or(""); self.log.lock().unwrap().push((short.to_string(), msg.clone()));
            if self.fail == Some(short) { return Err(format!("KiCad answered AS_BAD_REQUEST: no {short}")) }
            Ok(match short {
                "GetOpenDocuments" => json!({"documents": [{"type": "DOCTYPE_SCHEMATIC", "project": {"name": "demo", "path": "/p"}}]}),
                "GetSchematicHierarchy" => { let n = *self.live.lock().unwrap();
                    json!({"top_level_sheets": [{"path": {"path": [{"value": "root"}], "path_human_readable": "/"}, "children": self.made.lock().unwrap().iter().take(n).map(|s| json!({"path": {"path": [{"value": "root"}, s["id"]], "path_human_readable": format!("/{}/", text2(&s["name_field"]))}})).collect::<Vec<_>>()}]}) }
                "GetItems" if msg["types"][0] == "KOT_SCH_SHEET" => json!({"items": self.made.lock().unwrap().clone()}),
                "GetItems" => json!({"items": []}),
                "BeginCommit" => json!({"id": {"value": "c"}}),
                "EndCommit" => { if msg["action"] == "CMA_COMMIT" { *self.live.lock().unwrap() = self.made.lock().unwrap().len() } else { let n = *self.live.lock().unwrap(); self.made.lock().unwrap().truncate(n) } json!({}) }
                "CreateItems" => json!({"created_items": msg["items"].as_array().unwrap().iter().map(|i| { let mut it = i.clone(); let mut m = self.made.lock().unwrap();
                    if kind_of(&it) == "sheet" { it["id"] = json!({"value": format!("sheet-{}", m.len() + 1)}); it["page_number"] = json!((m.len() + 2).to_string()); m.push(it.clone()) } else { it["id"] = json!({"value": "item"}) }
                    json!({"status": {"code": "ISC_OK"}, "item": it}) }).collect::<Vec<_>>()}),
                "UpdateItems" => { let mut m = self.made.lock().unwrap(); for i in msg["items"].as_array().unwrap() { if let Some(s) = m.iter_mut().find(|s| s["id"] == i["id"]) { *s = i.clone() } }
                    json!({"updated_items": msg["items"].as_array().unwrap().iter().map(|i| json!({"status": {"code": "ISC_OK"}, "item": i})).collect::<Vec<_>>()}) }
                "DeleteItems" => { self.made.lock().unwrap().retain(|s| !msg["item_ids"].as_array().unwrap().contains(&s["id"])); json!({"deleted_items": []}) }
                _ => json!({}),
            })
        }) }
        fn exists(&self, path: &str) -> Option<bool> { Some(self.on_disk.contains(&path)) }
        fn routed(&self, path: &str) -> String { path.replace("/wt/", "/main/") }
        fn make_dir(&self, dir: &str) { self.dirs.lock().unwrap().push(dir.to_string()) }
    }
    fn sheets(on_disk: &[&'static str], fail: Option<&'static str>) -> Sheets { Sheets { log: Mutex::new(vec![]), made: Mutex::new(vec![]), live: Mutex::new(0), on_disk: on_disk.to_vec(), dirs: Mutex::new(vec![]), fail } }
    fn said(k: &Sheets) -> Vec<String> { k.log.lock().unwrap().iter().map(|(t, m)| if t == "EndCommit" { format!("EndCommit {}", m["action"].as_str().unwrap_or("")) } else { t.clone() }).filter(|t| !t.starts_with("Get")).collect() }

    #[test] fn a_new_sheets_symbol_has_its_box_its_two_texts_and_its_pins_on_the_grid() {
        let s = build_sheet(&json!({"name": "Power", "file": "power.kicad_sch", "at": [50.8, 50.8], "pins": [{"name": "VIN", "type": "input"}, {"name": "VOUT", "side": "right", "type": "output"}, {"name": "EN"}, {"name": "CLK", "side": "top", "type": "bidi"}], "page": 4})).unwrap();
        assert_eq!((s["@type"].as_str(), xy(&s["position"]), xy(&s["size"]), s["page_number"].as_str()), (Some("type.googleapis.com/kiapi.schematic.types.SheetSymbol"), json!([50.8, 50.8]), json!([25.4, 10.16]), Some("4")));
        assert_eq!((s["name_field"]["name"].as_str(), text2(&s["name_field"]), s["name_field"]["text"]["attributes"]["vertical_alignment"].as_str(), mm(&s["name_field"]["text"]["position"]["y_nm"]) < 50.8), (Some("Sheetname"), "Power", Some("VA_BOTTOM"), true));
        assert_eq!((s["filename_field"]["name"].as_str(), text2(&s["filename_field"]), mm(&s["filename_field"]["text"]["position"]["y_nm"]) > 60.96), (Some("Sheetfile"), "power.kicad_sch", true));
        let pins: Vec<(&str, Value, &str, &str, &str)> = s["pins"].as_array().unwrap().iter().map(|p| (text2(p), xy(&p["position"]), p["side"].as_str().unwrap(), p["shape"].as_str().unwrap(), p["spin_style"].as_str().unwrap())).collect();
        assert_eq!(pins, vec![("VIN", json!([50.8, 53.34]), "SHS_LEFT", "SLSH_INPUT", "SLSS_RIGHT"), ("VOUT", json!([76.2, 53.34]), "SHS_RIGHT", "SLSH_OUTPUT", "SLSS_LEFT"), ("EN", json!([50.8, 55.88]), "SHS_LEFT", "SLSH_INPUT", "SLSS_RIGHT"), ("CLK", json!([53.34, 50.8]), "SHS_TOP", "SLSH_BIDI", "SLSS_BOTTOM")]);
        // the row an agent reads: where each pin is, in the sheet above
        assert_eq!(row("sheet", &s, false)["pins"], json!({"VIN": [50.8, 53.34], "VOUT": [76.2, 53.34], "EN": [50.8, 55.88], "CLK": [53.34, 50.8]}));
        assert_eq!(kind_of(&s), "sheet");
        // a box made to fit seven pins down a side; a given one too small for them is said, with what they need
        let seven: Vec<Value> = (0..7).map(|i| json!({"name": format!("D{i}")})).collect();
        assert_eq!(xy(&build_sheet(&json!({"name": "Bus", "file": "b.kicad_sch", "at": [0, 0], "pins": seven})).unwrap()["size"]), json!([25.4, 20.32]));
        let e = build_sheet(&json!({"name": "Bus", "file": "b.kicad_sch", "at": [0, 0], "size": [20, 10], "pins": seven})).unwrap_err(); assert!(e.contains("too small") && e.contains("20.32"), "{e}");
        for (bad, why) in [(json!({"file": "a.kicad_sch", "at": [0, 0]}), "sheet.name"), (json!({"name": "a/b", "file": "a.kicad_sch", "at": [0, 0]}), "no `/`"), (json!({"name": "A", "file": "a.kicad_sch"}), "sheet.at"), (json!({"name": "A", "file": "a.kicad_sch", "at": [0, 0], "pins": [{"name": "X", "side": "west"}]}), "left, right, top or bottom"),
            (json!({"name": "A", "file": "a.kicad_sch", "at": [0, 0], "pins": [{"name": "X"}, {"name": "X"}]}), "two sheet pins"), (json!({"name": "A", "file": "a.kicad_sch", "at": [0, 0], "pins": [{"name": "X", "type": "power"}]}), "input, output"), (json!({"name": "A", "file": "a.kicad_sch", "at": [0, 0], "size": [1, 1]}), "sheet.size")] {
            assert!(build_sheet(&bad).unwrap_err().contains(why), "{bad}") }
        assert_eq!(build(&json!({"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}})).unwrap().len(), 1);
    }
    #[test] fn a_new_sheets_file_stays_below_the_schematics_folder() {
        assert_eq!(sheet_file("/p/boards/demo", "power.kicad_sch").unwrap(), ("power.kicad_sch".into(), "/p/boards/demo/power.kicad_sch".into()));
        assert_eq!(sheet_file("/p/boards/demo/", " sheets/leds.kicad_sch ").unwrap(), ("sheets/leds.kicad_sch".into(), "/p/boards/demo/sheets/leds.kicad_sch".into()));
        for bad in ["", "power.sch", "power", ".kicad_sch", "sheets/.kicad_sch", "../power.kicad_sch", "a/../../b.kicad_sch", "/etc/x.kicad_sch", "C:/x.kicad_sch", "C:\\x.kicad_sch", "a//b.kicad_sch", "./b.kicad_sch", "${KIPRJMOD}/b.kicad_sch"] { assert!(sheet_file("/p", bad).is_err(), "{bad}") }
        for bad in ["aux.kicad_sch", "AUX.kicad_sch", "con.tar.kicad_sch", "COM1.kicad_sch", "lpt9.kicad_sch", "com\u{00B9}.kicad_sch", "sheets/aux/power.kicad_sch", "sheets/foo./power.kicad_sch"] {
            let e = sheet_file("/p", bad).unwrap_err();
            assert!(e.contains("Windows"), "{bad} -> {e}");
        }
        for ok in ["auxiliary.kicad_sch", "console.kicad_sch", "com10.kicad_sch", "sheets/auxiliary/power.kicad_sch"] {
            assert!(sheet_file("/p", ok).is_ok(), "{ok}");
        }
        // what a call without create is told of a path that is not there: the way to make it, or (a second schematic of a project) the sheet way
        let m = missing("/p/new/new.kicad_sch", ""); assert!(m.contains("new.kicad_sch does not exist") && m.contains("create: true") && m.contains("Nothing was changed"), "{m}");
        assert!(missing("/p/b/b.kicad_pcb", "/p/b/b.kicad_pro").contains("create: true"));
        let m = missing("/p/b/power.kicad_sch", "/p/b/b.kicad_pro"); assert!(m.contains("sheet symbol") && m.contains("/p/b/b.kicad_sch") && !m.contains("create: true"), "{m}");
    }
    #[tokio::test] async fn a_new_sheet_is_made_by_its_files_whole_path_named_as_asked_and_drawn_in_by_the_same_call() {
        let k = sheets(&[], None);
        let r = run(&k, "/wt/boards/demo/demo.kicad_sch", &json!({"ops": [
            {"add": [{"sheet": {"name": "Power", "file": "sheets/power.kicad_sch", "at": [50.8, 50.8], "pins": [{"name": "VIN"}], "paper": "A3", "title": "Power", "rev": "B"}}, {"label": {"text": "VIN", "at": [40.64, 53.34]}}]},
            {"sheet": "Power", "add": [{"label": {"text": "VIN", "at": [50.8, 50.8], "type": "hier"}}]}]})).await.unwrap();
        // the sheet first, in a commit of its own, then its Sheetfile, then its page; only then the rest of the op and the next op
        assert_eq!(said(&k), ["BeginCommit", "CreateItems", "EndCommit CMA_COMMIT", "BeginCommit", "UpdateItems", "EndCommit CMA_COMMIT", "SetPageSettings", "SetTitleBlockInfo", "BeginCommit", "CreateItems", "EndCommit CMA_COMMIT", "BeginCommit", "CreateItems", "EndCommit CMA_COMMIT", "SaveDocument"]);
        let log = k.log.lock().unwrap(); let of = |t: &str, n: usize| log.iter().filter(|(x, _)| x == t).nth(n).unwrap().1.clone();
        // KiCad is given the file's whole path (of the document it has: main's), and the symbol then carries the name as asked
        assert_eq!((text2(&of("CreateItems", 0)["items"][0]["filename_field"]), text2(&of("UpdateItems", 0)["items"][0]["filename_field"]), of("UpdateItems", 0)["items"][0]["id"]["value"].as_str()), ("/main/boards/demo/sheets/power.kicad_sch", "sheets/power.kicad_sch", Some("sheet-1")));
        assert_eq!(*k.dirs.lock().unwrap(), ["/main/boards/demo/sheets"]);
        assert!(of("CreateItems", 0)["header"]["document"].get("sheet_path").is_none(), "on the root sheet");
        let sp = json!({"path": [{"value": "root"}, {"value": "sheet-1"}]});
        assert_eq!((of("SetPageSettings", 0)["document"]["sheet_path"].clone(), of("SetPageSettings", 0)["page_settings"].clone()), (sp.clone(), json!({"page_size": "PS_A3", "orientation": "PO_LANDSCAPE"})));
        assert_eq!(of("SetTitleBlockInfo", 0)["title_block"], json!({"title": "Power", "date": "", "revision": "B", "company": ""}));
        // the op's own label goes on the root sheet, the next op's into the new one
        assert!(of("CreateItems", 1)["header"]["document"].get("sheet_path").is_none() && of("CreateItems", 2)["header"]["document"]["sheet_path"] == sp, "{}", of("CreateItems", 2));
        assert_eq!(r["results"][0]["created"][0], json!({"name": "Power", "file": "sheets/power.kicad_sch", "at": [50.8, 50.8], "size": [25.4, 10.16], "page": "2", "pins": {"VIN": [50.8, 53.34]}, "sheet": "/", "paper": "A3"}));
        assert_eq!(r["saved"], json!("/wt/boards/demo/demo.kicad_sch"));
        // sheets alone: the answer says what to do with them
        let k = sheets(&[], None);
        let r = run(&k, "/p/demo.kicad_sch", &json!({"ops": [{"add": {"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}}}]})).await.unwrap();
        assert!(r["results"][0]["new_sheets"].as_str().unwrap().contains("hierarchical label") && k.dirs.lock().unwrap()[0] == "/p");
    }
    #[tokio::test] async fn a_new_sheet_never_takes_a_file_that_exists_and_what_fails_after_one_says_it_is_kept() {
        // the file is there: refused before KiCad is asked to change anything (it would attach an empty sheet and the save would write over it)
        let k = sheets(&["/p/power.kicad_sch"], None);
        let e = run(&k, "/p/demo.kicad_sch", &json!({"ops": [{"add": [{"sheet": {"name": "Power", "file": "power.kicad_sch", "at": [0, 0]}}]}]})).await.unwrap_err();
        assert!(e.contains("power.kicad_sch already exists") && e.contains("never pointed at an existing file") && e.contains("Nothing was saved"), "{e}");
        assert!(said(&k).is_empty(), "{:?}", said(&k));
        // two new sheets of one file, a name taken, a key it has not, a board: all before any change
        for (ops, why) in [(json!([{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}}, {"sheet": {"name": "B", "file": "a.kicad_sch", "at": [0, 30]}}]}]), "two new sheets name the file"),
            (json!([{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}}, {"sheet": {"name": "A", "file": "b.kicad_sch", "at": [0, 30]}}]}]), "already there"),
            (json!([{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0], "colour": "red"}}]}]), "no `colour`"),
            (json!([{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0], "paper": "A9"}}]}]), "no paper"),
            (json!([{"add": [{"sheet": {"name": "A", "file": "../a.kicad_sch", "at": [0, 0]}}]}]), "no `..`")] {
            let k = sheets(&[], None); let e = run(&k, "/p/demo.kicad_sch", &json!({"ops": ops})).await.unwrap_err(); assert!(e.contains(why), "{e}"); assert!(said(&k).is_empty(), "{why}: {:?}", said(&k)); }
        assert!(run(&fake(None), "/p/b.kicad_pcb", &json!({"ops": [{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}}]}]})).await.unwrap_err().contains("not a board"));
        // the same name in a later call: the hierarchy has it
        let k = sheets(&[], None); run(&k, "/p/demo.kicad_sch", &json!({"ops": [{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}}]}]})).await.unwrap();
        assert!(run(&k, "/p/demo.kicad_sch", &json!({"ops": [{"add": [{"sheet": {"name": "A", "file": "b.kicad_sch", "at": [0, 30]}}]}]})).await.unwrap_err().contains("the sheet /A is already there"));
        // an op that fails after the sheet was made: the sheet is kept and saved, and the agent is told not to add it again
        let k = sheets(&[], None);
        let e = run(&k, "/p/demo.kicad_sch", &json!({"ops": [{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}}]}, {"add": [{"label": {"text": "X", "at": [1, 2]}}], "sheet": "Nope"}]})).await.unwrap_err();
        assert!(e.starts_with("op 2 (add): no sheet `Nope`") && e.contains("The new sheets of op 1 (add) and the changes before them were already committed and are saved") && e.contains("Do not add those sheets again"), "{e}");
        assert_eq!(said(&k).last().map(String::as_str), Some("SaveDocument"));
        // KiCad does not take the file name as asked: the sheet is removed again rather than left naming a whole path
        let k = sheets(&[], Some("UpdateItems"));
        let e = run(&k, "/p/demo.kicad_sch", &json!({"ops": [{"add": [{"sheet": {"name": "A", "file": "a.kicad_sch", "at": [0, 0]}}]}]})).await.unwrap_err();
        assert!(e.contains("did not take their file names") && e.contains("removed again"), "{e}");
        assert!(k.made.lock().unwrap().is_empty() && said(&k).contains(&"DeleteItems".to_string()), "{:?}", said(&k));
    }

    /// A stand-in KiCad: a board with two footprints, a track and a zone; it records every command.
    struct Fake { hierarchy: bool, log: Mutex<Vec<(String, Value)>>, open: Mutex<bool>, fail: Option<&'static str>, busy: Mutex<u32>, save: Value, texts: Option<Vec<String>>, caps: Vec<String>, served: Option<&'static str>, zones: Option<Value>, libs: Option<Mutex<Libs>>, board_rules: bool }
    /// Footprint libraries loading as in the live editor (#1204's sibling, b5 Fix 1): each library's status before and from its poll `at`
    /// of GetLibraryStatuses, and the footprints it has; KiCad answers "not found" for a footprint until its library is LOADED.
    struct LibRow { kind: &'static str, nick: &'static str, before: &'static str, after: &'static str, at: u32, has: &'static [&'static str] }
    struct Libs { polls: u32, rows: Vec<LibRow> }
    impl LibRow { fn now(&self, polls: u32) -> &'static str { if polls >= self.at { self.after } else { self.before } } }
    impl Call for Fake {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { Box::pin(async move {
            self.log.lock().unwrap().push((ty.rsplit('.').next().unwrap_or("").to_string(), msg.clone()));
            if self.fail.is_some_and(|f| ty.ends_with(f)) { return Err("KiCad answered AS_BAD_REQUEST: no".to_string()) }
            if ty.ends_with("UpdateItems") { let mut b = self.busy.lock().unwrap(); if *b > 0 { *b -= 1; return Err("KiCad answered AS_BUSY: a task is running: DRC (token 7)".into()) } }
            if ty.ends_with("SaveDocument") { return Ok(self.save.clone()) }
            Ok(match ty.rsplit('.').next().unwrap_or("") {
                "GetSchematicHierarchy" if self.hierarchy => json!({"top_level_sheets": [{"path":{"path":[{"value":"root"}],"path_human_readable":"/"},"children":[{"path":{"path":[{"value":"root"},{"value":"sub"}],"path_human_readable":"/sub/"}}]}]}),
                "GetOpenDocuments" => if *self.open.lock().unwrap() { json!({"documents": [{"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}]}) } else { return Err("no handler".into()) },
                "OpenDocument" => { *self.open.lock().unwrap() = true; json!({"document": {"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}}) }
                "GetItems" => match msg["types"][0].as_str().unwrap_or("") {
                    "KOT_PCB_FOOTPRINT" => {
                        let mut cap = fp("C1", "1u", 5000000, 5000000);
                        for field in ["reference_field", "value_field"] {
                            cap[field]["visible"] = json!(true);
                            cap[field]["text"]["layer"] = json!("BL_F_Cu");
                        }
                        let mut resistor = fp("R2", "10k", 3000000, 2000000);
                        resistor["definition"]["items"].as_array_mut().unwrap().push(json!({
                            "@type":format!("{BT}BoardText"), "layer":"BL_F_Cu",
                            "text":{"text":"${REFERENCE} ${R1:VALUE} ${R1:MPN} ${TITLE}"}
                        }));
                        json!({"items": [fp("R1", "10k", 1000000, 2000000), resistor, cap]})
                    }
                    "KOT_PCB_SHAPE" => json!({"items":[{"@type":format!("{BT}BoardGraphicShape"),"id":{"value":"edge1"},"layer":"BL_Edge_Cuts","shape":{"segment":{"start":{},"end":to_xy(10.,0.)}}}]}),
                    "KOT_PCB_TRACE" => json!({"items": [{"id": {"value": "t1"}, "start": {"x_nm": "146200000", "y_nm": "112400000"}, "end": {"x_nm": "153800000", "y_nm": "112400000"}, "width": {"value_nm": "200000"}, "layer": "BL_F_Cu", "net": {"name": "GND"}}]}),
                    "KOT_SCH_SYMBOL" => json!({"items": [{"id": {"value": "s1"}, "path": {"path": [{"value": "root"}, {"value": "sub"}], "path_human_readable": "/sub/"}, "position": {}, "reference_field": {"text": {"text": "R1"}}, "value_field": {"text": {"text": "10K"}}}]}),
                    "KOT_PCB_ZONE" => self.zones.clone().unwrap_or_else(|| json!({"items": [{"id": {"value": "z1"}, "copper_settings": {"net": {"name": "+1V8"}}, "filled_polygons": [1, 2]}]})),
                    _ => json!({"items": []}),
                },
                "BeginCommit" => json!({"id": {"value": "commit-1"}}),
                "FlipItems" => json!({"status": "IRS_OK", "flipped_items": msg["items"].as_array().unwrap().iter().map(|id| {
                    let mut item = fp(id["value"].as_str().unwrap().trim_start_matches("id-"), "10k", 1000000, 2000000);
                    item["layer"] = json!("BL_F_Cu");
                    json!({"status":{"code":"ISC_OK"}, "item":item})
                }).collect::<Vec<_>>()}),
                "UpdateItems" => json!({"updated_items": msg["items"].as_array().unwrap().iter().map(|i| json!({"status": {"code": "ISC_OK"}, "item": i})).collect::<Vec<_>>()}),
                // (a schematic item comes back whole, as KiCad answers; a board item as its id, which is all these tests read of it)
                "CreateItems" => json!({"created_items": msg["items"].as_array().unwrap().iter().enumerate().map(|(n, i)| { let mut it = if i["@type"].as_str().is_some_and(|t| t.contains("schematic")) { i.clone() } else { json!({}) }; it["id"] = json!({"value": format!("new-{n}")}); json!({"status": {"code": "ISC_OK"}, "item": it}) }).collect::<Vec<_>>()}),
                // KiCad's own placement of a library symbol: a two-pin part (pin 1 above, pin 2 below); the power library has GND only
                "PlaceSymbolFromLibrary" => { if msg["lib_id"]["library_nickname"] == "power" && msg["lib_id"]["entry_name"] != "GND" { return Err("KiCad answered AS_BAD_REQUEST: symbol not found".into()) }
                    let pin = |n: &str, y: i64, o: &str| json!({"item": {"@type": "type.googleapis.com/kiapi.schematic.types.SchematicPin", "number": n, "name": if n == "1" { "A" } else { "K" }, "position": {"y_nm": (y * 1000000).to_string()}, "orientation": o}, "unit": {"unit": 1}});
                    // the HTTP library's part whose source symbol did not load (#1192): fields alone
                    let items = if msg["lib_id"]["library_nickname"] == "Hollow" { json!([{"item": {"@type": "type.googleapis.com/kiapi.schematic.types.SchematicField", "name": "MPN"}, "unit": {"unit": 0}}]) } else { json!([pin("1", -4, "SPO_DOWN"), pin("2", 4, "SPO_UP")]) };
                    json!({"item": {"id": {"value": "probe"}, "path": {}, "position": msg["position"], "transform": {"orientation": msg["orientation"]}, "unit": {"unit": 1}, "definition": {"id": msg["lib_id"], "items": items},
                        "reference_field": {"visible": true, "text": {"position": {"x_nm": "5"}, "text": msg["reference"]}}, "value_field": {"visible": true, "text": {"position": {"x_nm": "6"}, "text": "R"}}, "@type": "type.googleapis.com/kiapi.schematic.types.SchematicSymbolInstance"}}) }
                "PlaceFootprintFromLibrary" if self.libs.is_some() => { let l = self.libs.as_ref().unwrap().lock().unwrap(); let (nick, entry) = (msg["lib_id"]["library_nickname"].as_str().unwrap_or(""), msg["lib_id"]["entry_name"].as_str().unwrap_or(""));
                    if !l.rows.iter().any(|r| r.kind == "LT_FOOTPRINT" && r.nick == nick && r.now(l.polls) == "LLS_LOADED" && r.has.contains(&entry)) { return Err(format!("KiCad answered AS_BAD_REQUEST: footprint '{nick}:{entry}' not found")) }
                    json!({"item": {"id": {"value": "fp-lib-1"}, "@type": format!("{BT}FootprintInstance"), "position": msg["position"], "orientation": msg.get("orientation").cloned().unwrap_or(json!({"value_degrees": 0.0})), "layer": msg["layer"], "reference_field": {"text": {"text": {"text": "REF**"}}}, "value_field": {"text": {"text": {"text": entry}}}, "definition": {"id": msg["lib_id"], "items": []}}}) }
                "PlaceFootprintFromLibrary" => json!({"item": {"id": {"value": "fp-new-1"}, "@type": format!("{BT}FootprintInstance"), "position": msg["position"], "orientation": msg.get("orientation").cloned().unwrap_or(json!({"value_degrees": 0.0})), "layer": msg["layer"],
                    "reference_field": {"text": {"text": {"text": "REF**"}}}, "value_field": {"text": {"text": {"text": msg["lib_id"]["entry_name"]}}},
                    "definition": {"id": msg["lib_id"], "items": [{"@type": format!("{BT}Pad"), "id": {"value": "np1"}, "number": "1", "net": {"name": ""}, "position": msg["position"]}]}}}),
                "ReloadLibrary" if msg["nickname"].as_array().is_some_and(|a| a.contains(&json!("Missing"))) => json!({"code":"LCS_NOT_FOUND"}),
                "ReloadLibrary" if msg["scope"] == "LTS_PROJECT" && msg["nickname"].as_array().is_some_and(|a| a.contains(&json!("GlobalOnly"))) => json!({"code":"LCS_NOT_FOUND"}),
                "OptimizeTracks" => json!({"considered": msg["items"].as_array().map_or(0, Vec::len), "optimized": 1, "skipped": 0, "changed": [{"value": "t9"}], "removed": msg["items"].clone()}),
                "ImportNetlist" => json!({"error_count": 0, "warning_count": 1, "new_footprint_count": 2, "report": "Updated 2 footprints"}),
                "GetPageSettings" => json!({"page_size": "PS_A4", "orientation": "PO_LANDSCAPE"}),
                "GetTitleBlockInfo" => json!({"title": "Old Title", "revision": "0.1", "company": "Old Co", "comment1": "Keep me"}),
                "CloseDocument" => { *self.open.lock().unwrap() = false; json!({}) }
                "GetLibraryStatuses" if self.libs.is_some() => { let mut l = self.libs.as_ref().unwrap().lock().unwrap(); l.polls += 1; let p = l.polls;
                    json!({"libraries": l.rows.iter().map(|r| { let st = r.now(p); let mut e = json!({"entry": {"nickname": r.nick, "type": r.kind, "scope": "LTS_GLOBAL"}, "status": st}); if st == "LLS_ERROR" { e["error_message"] = json!("cannot read /x/A.pretty") } e }).collect::<Vec<_>>()}) }
                "DeleteItems" => json!({"deleted_items": msg["item_ids"].as_array().unwrap().iter().map(|i| json!({"id": i, "status": "IDS_OK"})).collect::<Vec<_>>()}),
                // a small board's own numbers, for the route/check op's model (two copper layers, 0.15 min clearance, 0.3 to the edge and the holes)
                "GetBoardEnabledLayers" if self.board_rules => json!({"layers": ["BL_F_Cu", "BL_B_Cu"]}),
                "GetBoardDesignRules" if self.board_rules => json!({"rules": {"constraints": {"min_clearance": {"value_nm": "150000"}, "copper_edge_clearance": {"value_nm": "300000"}, "hole_clearance": {"value_nm": "300000"}}}}),
                "GetNetClassForNets" if self.board_rules => json!({"classes": {"GND": {"board": {"clearance": {"value_nm": "150000"}, "track_width": {"value_nm": "200000"}}}}}),
                _ => json!({}),
            })
        }) }
        fn sheet_texts(&self) -> Option<Vec<String>> { self.texts.clone() }
        fn export_netlist<'a>(&'a self, sch_path: &'a str) -> Fut<'a> {
            let p = sch_path.to_string();
            self.log.lock().unwrap().push(("export_netlist".into(), json!({"schematic": p})));
            Box::pin(async move { Ok(json!(format!("{p}.exported.net"))) })
        }
        fn caps(&self) -> Vec<String> { self.caps.clone() }
        fn served(&self) -> Option<&'static str> { self.served }
    }
    fn fake(fail: Option<&'static str>) -> Fake { Fake { hierarchy: false, log: Mutex::new(vec![]), open: Mutex::new(false), fail, busy: Mutex::new(0), save: json!({}), texts: None, caps: vec![], served: None, zones: None, libs: None, board_rules: false } }
    fn names(f: &Fake) -> Vec<String> { f.log.lock().unwrap().iter().map(|(t, _)| t.clone()).collect() }
    fn sent(f: &Fake, ty: &str) -> Value { f.log.lock().unwrap().iter().find(|(t, _)| t == ty).map(|(_, m)| m.clone()).unwrap_or(Value::Null) }
    fn go(f: &Fake, a: Value) -> Result<Value, String> { go_on(f, "/p/b.kicad_pcb", a) }
    /// #2016: optimize names tracks (by net, selector, part, id or KiCad's selection), sends KiCad's OptimizeTracks inside the call's commit, and
    /// refills every pour before the save; without the runtime's capability nothing is sent.
    #[test] fn optimize_sends_the_tracks_in_the_commit_and_refills() {
        let tail = |f: &Fake| names(f).into_iter().filter(|n| !matches!(n.as_str(), "GetOpenDocuments" | "OpenDocument" | "GetItems")).collect::<Vec<_>>();
        let f = fake(None); let e = go(&f, json!({"ops": [{"optimize": "GND"}]})).unwrap_err();
        assert!(e.contains("optimize-tracks"), "{e}"); assert!(!names(&f).iter().any(|n| n == "OptimizeTracks" || n == "SaveDocument"));
        let ok = |ops: Value| { let mut f = fake(None); f.caps = vec![OPTIMIZE_TRACKS.into()]; let out = go(&f, json!({"ops": ops})); (f, out) };
        for target in [json!("GND"), json!("GN*"), json!({"kind": "track", "layer": "F.Cu", "near": [150, 112.4, 0.1]}), json!(["R1"])] {
            let (f, out) = ok(json!([{"optimize": target}])); let out = out.unwrap_or_else(|e| panic!("{target}: {e}"));
            assert_eq!(tail(&f), ["BeginCommit", "OptimizeTracks", "EndCommit", "RefillZones", "SaveDocument"], "{target}");
            assert_eq!(sent(&f, "OptimizeTracks")["items"], json!([{"value": "t1"}]), "{target}"); assert_eq!(sent(&f, "OptimizeTracks")["require_obtuse_angles"], false);
            assert_eq!((out["results"][0]["optimized"].clone(), out["results"][0]["considered"].clone(), out["results"][0]["tracks_added"].clone()), (json!(1), json!(1), json!(1)), "{out}");
        }
        let (f, out) = ok(json!([{"optimize": "selection", "obtuse": true}])); out.unwrap();
        assert_eq!(sent(&f, "OptimizeTracks")["items"], json!([])); assert_eq!(sent(&f, "OptimizeTracks")["require_obtuse_angles"], true);
        for (bad, says) in [(json!("NOPE"), "no net, part or track matches `NOPE`"), (json!({"kind": "track", "near": [0, 0, 0.1]}), "no track matches"), (json!({"kind": "via"}), "not `via`"),
            (json!("00000000-0000-0000-0000-000000000001"), "no track or arc has the id"), (json!([]), "optimize takes")] {
            let (f, out) = ok(json!([{"optimize": bad}])); let e = out.unwrap_err(); assert!(e.contains(says), "{bad}: {e}"); assert!(!names(&f).iter().any(|n| n == "OptimizeTracks" || n == "SaveDocument"), "{bad}");
        }
        assert_eq!(viewer_optimize_op(&json!({"kind": "track", "net": "GND", "layer": "F.Cu", "at": [150.0, 112.4]})).unwrap(), json!({"optimize": {"kind": "track", "net": "GND", "layer": "F.Cu", "near": [150.0, 112.4, 0.05]}}));
        assert_eq!(viewer_optimize_op(&json!({"kind": "track", "net": "GND", "scope": "net"})).unwrap(), json!({"optimize": {"kind": "track", "net": "GND"}}));
        for bad in [json!({"kind": "via", "net": "GND", "at": [1, 2]}), json!({"kind": "track", "net": "", "at": [1, 2]}), json!({"kind": "track", "net": "GND"})] { assert!(viewer_optimize_op(&bad).is_err(), "{bad}") }
        let (f, out) = ok(json!([viewer_optimize_op(&json!({"kind": "track", "net": "GND", "layer": "F.Cu", "at": [150.0, 112.4]})).unwrap()])); out.unwrap();
        assert_eq!(sent(&f, "OptimizeTracks")["items"], json!([{"value": "t1"}]), "the viewer's pick finds its track");
        assert_eq!(full_type("OptimizeTracks"), "kiapi.backplane.OptimizeTracks");
        assert!(writes(&json!([{"optimize": "GND"}])));
    }
    fn go_on(f: &Fake, path: &str, a: Value) -> Result<Value, String> { tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(run(f, path, &a)) }

    /// Kestrel reports 06 and 12.4: a set or move after a change KiCad shows only once the commit ends (a swap, an add) ends the commit
    /// first, so it reads the board as changed (an add: a zone, or here a track); after updates made in place (a zone's) it reads within the one commit.
    #[test] fn a_move_after_a_swap_reads_the_swapped_footprint() {
        let commits = |f: &Fake| names(f).iter().zip(f.log.lock().unwrap().iter()).filter(|(n, (_, m))| *n == "EndCommit" && m["action"] == "CMA_COMMIT").count();
        let f = fake(None);
        go(&f, json!({"ops": [{"set": "R1", "footprint": "A:X"}, {"move": "R1", "by": [1, 0]}]})).unwrap();
        let n = names(&f); let swapped = n.iter().position(|x| x == "UpdateItems").unwrap();
        assert_eq!(n[swapped + 1..swapped + 3], ["EndCommit", "GetItems"], "the swap is committed before the move reads R1 again: {n:?}");
        assert_eq!(commits(&f), 2);
        // footprints updated in one call that are not read again stay in one commit; one moved, then set, is read again
        let f = fake(None); go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}, {"set": "C1", "value": "2u2"}]})).unwrap(); assert_eq!(commits(&f), 1);
        let f = fake(None); go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}, {"set": "R1", "value": "1k"}]})).unwrap(); assert_eq!(commits(&f), 2);
        let f = fake(None);
        go(&f, json!({"ops": [{"add": {"track": {"from": [0, 0], "to": [10, 0], "width": 0.2, "layer": "F.Cu", "net": "GND"}}}, {"set": {"kind": "zone", "net": "+1V8"}, "name": "Z"}]})).unwrap();
        assert_eq!(commits(&f), 2, "{:?}", names(&f));
        let f = fake(None);
        go(&f, json!({"ops": [{"set": {"kind": "zone", "net": "+1V8"}, "name": "Z"}, {"set": {"kind": "zone", "net": "+1V8"}, "priority": 2}]})).unwrap();
        assert_eq!(commits(&f), 1, "{:?}", names(&f));
        // a zone added in the call (12.4) is read by a later set only after its commit ended
        let f = fake(None);
        go(&f, json!({"ops": [{"add": {"zone": {"net": "GND", "layer": "B.Cu", "outline": [[0, 0], [20, 0], [20, 20]]}}}, {"set": {"kind": "zone", "net": "+1V8"}, "name": "Z"}]})).unwrap();
        let n = names(&f); let made = n.iter().position(|x| x == "CreateItems").unwrap();
        assert_eq!(n[made + 1..made + 3], ["EndCommit", "GetItems"], "the added zone is committed before the set reads zones: {n:?}");
        // a flip changes the footprint in place: another footprint is read in the same commit, the flipped one after it ended
        let f = fake(None); go(&f, json!({"ops": [{"flip": "R1"}, {"move": "R2", "by": [1, 0]}]})).unwrap(); assert_eq!(commits(&f), 1, "{:?}", names(&f));
        let f = fake(None); go(&f, json!({"ops": [{"flip": "R1"}, {"move": "R1", "by": [1, 0]}]})).unwrap(); assert_eq!(commits(&f), 2, "{:?}", names(&f));
    }
    /// Kestrel report 05: a swap lines up a pad both footprints have once (not each side's first pad: a board's NPTH "" against a
    /// library's A1), else keeps the old origin.
    #[test] fn a_swap_anchors_on_a_pad_both_footprints_have() {
        let fp = |nums: &[&str]| json!({"definition": {"items": nums.iter().map(|n| json!({"@type": format!("{BT}Pad"), "number": n})).collect::<Vec<_>>()}});
        assert_eq!(swap_anchor(&fp(&["", "", "A1", "B12", "S1", "S1"]), &fp(&["A1", "B12", "S1", "S1", "", ""])).as_deref(), Some("A1"));
        assert_eq!(swap_anchor(&fp(&["2", "1"]), &fp(&["1", "2"])).as_deref(), Some("1"));
        assert_eq!(swap_anchor(&fp(&["1", "1", "A12", "A9"]), &fp(&["A9", "A12", "1"])).as_deref(), Some("A9"), "a pad 1 twice is no anchor; A9 before A12");
        assert_eq!(swap_anchor(&fp(&["", "1"]), &fp(&["", "A1"])), None, "no pad in common: the old origin is kept");
        assert_eq!(swap_anchor(&fp(&[]), &fp(&["1"])), None);
        let mut v = vec!["B1", "A12", "A9", "10", "9", "A09x"]; v.sort_by(|a, b| natural(a, b)); assert_eq!(v, ["9", "10", "A9", "A09x", "A12", "B1"]);
    }
    /// KiCad's BeginCommit answering `errs` in turn, then as `Fake` does; `raw`: an agent's own kicad_ipc commit is open on the project.
    struct Begins { base: Fake, errs: Mutex<Vec<&'static str>>, raw: bool }
    impl Call for Begins {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { Box::pin(async move {
            if ty.ends_with("BeginCommit") { let e = { let mut v = self.errs.lock().unwrap(); (!v.is_empty()).then(|| v.remove(0)) }; if let Some(e) = e { self.base.log.lock().unwrap().push(("BeginCommit".into(), msg)); return Err(e.to_string()) } }
            let mut reply = self.base.call(ty, msg.clone()).await?;
            if ty.ends_with("OpenDocument") {
                reply["document"]["project"]["path"] = json!(std::path::Path::new(msg["path"].as_str().unwrap()).parent().unwrap());
            }
            Ok(reply) }) }
        fn raw_commit_open(&self) -> bool { self.raw }
    }
    /// Kestrel report 03: a BeginCommit that timed out is followed by a drop, so what KiCad opens late is not left open; a commit an earlier
    /// edit left open under the hub's client is dropped and the commit begun again, unless another commit of the hub's could be that one.
    #[test] fn no_commit_is_left_open_after_a_begin_commit_timed_out() {
        const LATE: &str = "BeginCommit timed out (KiCad did not answer in 15 s; request outcome unknown if bytes reached KiCad) and a follow-up Ping failed (KiCad did not answer in 3 s); the headless KiCad process for b is still running and was marked unresponsive (not starting a duplicate server)";
        const STALE: &str = "KiCad answered AS_BAD_REQUEST: the client backplane-1 already has a commit in progress";
        let begins = |errs: Vec<&'static str>, raw: bool| Begins { base: fake(None), errs: Mutex::new(errs), raw };
        let ends = |b: &Begins| -> Vec<Value> { b.base.log.lock().unwrap().iter().filter(|(t, _)| t == "EndCommit").map(|(_, m)| m.clone()).collect() };
        let mv = json!({"ops": [{"move": "R1", "by": [1, 0]}]});
        let rt = || tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        // timed out: the drop (no id) goes after it, and the answer says so
        let b = begins(vec![LATE], false);
        let e = rt().block_on(run(&b, "/p03a/b.kicad_pcb", &mv)).unwrap_err();
        assert!(e.contains("timed out") && e.contains("was dropped (EndCommit CMA_DROP)") && e.contains("Nothing was saved"), "{e}");
        assert_eq!(ends(&b).len(), 1); assert!(ends(&b)[0]["action"] == "CMA_DROP" && ends(&b)[0]["id"].is_null(), "{:?}", ends(&b));
        // KiCad's own refusal opened nothing: no drop
        let b = begins(vec!["KiCad answered AS_BAD_REQUEST: no"], false);
        rt().block_on(run(&b, "/p03b/b.kicad_pcb", &mv)).unwrap_err(); assert!(ends(&b).is_empty());
        // a stale commit: dropped, begun again, and the edit goes on
        let b = begins(vec![STALE], false);
        assert_eq!(rt().block_on(run(&b, "/p03c/b.kicad_pcb", &mv)).unwrap()["saved"], "/p03c/b.kicad_pcb");
        assert_eq!(names(&b.base), ["GetOpenDocuments", "OpenDocument", "GetItems", "BeginCommit", "EndCommit", "BeginCommit", "UpdateItems", "EndCommit", "RefillZones", "SaveDocument"]);
        assert_eq!(ends(&b).iter().map(|m| m["action"].clone()).collect::<Vec<_>>(), [json!("CMA_DROP"), json!("CMA_COMMIT")]);
        // an agent's own kicad_ipc commit, or another kicad_edit of the hub on the same editor, may be that commit: never dropped
        let b = begins(vec![STALE], true);
        let e = rt().block_on(run(&b, "/p03d/b.kicad_pcb", &mv)).unwrap_err();
        assert!(e.contains("already has a commit in progress") && e.contains("was not dropped"), "{e}"); assert!(ends(&b).is_empty());
        let other = Live::new("/p03e|pcb".into()).unwrap();
        let recovering = Live::new("/recover|pcb".into()).unwrap();
        assert!(recovering.reserve_cleanup());
        assert!(Live::new("/recover|pcb".into()).is_err());
        for errs in [vec![STALE], vec![LATE]] {
            let b = begins(errs, false);
            let e = rt().block_on(run(&b, "/p03e/b.kicad_pcb", &mv)).unwrap_err(); assert!(e.contains("was not dropped"), "{e}"); assert!(ends(&b).is_empty());
        }
        drop(other); assert!(!live_commits().lock().unwrap().contains_key("/p03e|pcb"), "a call's place is given up when it ends");
        assert!(begin_unknown("IPC call BeginCommit timed out after 45 s") && !begin_unknown("kicad_edit timed out after 210 s before IPC call BeginCommit") && !begin_unknown(STALE));
    }
    #[test] fn the_save_gate_and_kicads_task_gate_are_kept() {
        // the save gate's "nothing written" is not a save; a real save says what else it wrote
        let mut f = fake(None); f.save = json!({"not_saved": "KiCad says the document is not modified: nothing was written"});
        let out = go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}]})).unwrap();
        assert_eq!((out["saved"].clone(), out["not_saved"].clone()), (json!(false), json!("KiCad says the document is not modified: nothing was written")));
        let mut f = fake(None); f.save = json!({"format_upgrade": "upgraded the file format", "kicad_load_changes": "KiCad migrated 3 models"});
        let out = go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}]})).unwrap();
        assert_eq!((out["saved"].clone(), out["format_upgrade"].clone(), out["kicad_load_changes"].clone()), (json!("/p/b.kicad_pcb"), json!("upgraded the file format"), json!("KiCad migrated 3 models")));
        // a check is running: the write waits and goes again; the edit is one commit and is saved
        let f = fake(None); *f.busy.lock().unwrap() = 2;
        assert_eq!(go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}]})).unwrap()["saved"], "/p/b.kicad_pcb");
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "GetItems", "BeginCommit", "UpdateItems", "UpdateItems", "UpdateItems", "EndCommit", "RefillZones", "SaveDocument"]);
        // an open dialog's refusal names the dialog and is the answer at once; a refused command (the plan's approval, in the gate above this) is too
        assert!(task_busy("KiCad answered AS_BUSY: a task is running: DRC") && !task_busy("KiCad answered AS_BUSY: the dialog \"Zone Properties\" is open"));
        assert_eq!(busy_task("KiCad answered AS_BUSY: a task is running: DRC of video (token 7, for 1 s); x waits"), "DRC of video");
        let w = crate::files::kicad::embed::busy_words("DRC", std::time::Duration::from_secs(30));
        assert!(task_busy(&format!("KiCad answered AS_BUSY: {w}")) && busy_task(&format!("KiCad answered AS_BUSY: {w}")) == "DRC");
        // nothing here closes a document, shows a frame or selects: only these commands ever leave an edit
        let f = fake(None); go(&f, json!({"ops": [{"find": "zone"}, {"set": {"kind": "zone", "net": "+1V8"}, "name": "Z"}, {"delete": {"kind": "track", "net": "GND"}}, {"netclass": {"name": "N", "clearance": 0.2}}, {"refill": true}]})).unwrap();
        const SENT: &[&str] = &["GetOpenDocuments", "OpenDocument", "GetItems", "BeginCommit", "UpdateItems", "DeleteItems", "EndCommit", "SetNetClasses", "GetNetClasses", "GetNetClassAssignments", "RefillZones", "SaveDocument"];
        assert!(names(&f).iter().all(|n| SENT.contains(&n.as_str())), "{:?}", names(&f));
    }
    #[test] fn a_selectors_sheet_must_be_there_and_matches_that_sheet_only() {
        // Kestrel report 08: a plan's clear on one sheet ({kind: "symbol", ref: "*", sheet}) never reaches another sheet's items
        let mut f = fake(None); f.hierarchy = true;
        let out = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"find": {"kind": "symbol", "ref": "*", "sheet": "/"}}, {"find": {"kind": "symbol", "ref": "*"}}, {"find": {"kind": "symbol", "ref": "*", "sheet": "/sub/"}}]})).unwrap();
        assert_eq!((out["results"][0]["rows"].as_array().unwrap().len(), out["results"][1]["rows"].as_array().unwrap().len()), (0, 1), "{out}");
        assert_eq!(out["results"][2]["rows"].as_array().unwrap().len(), 1, "{out}");
        // a sheet that is not there is an error, not a selector that matches every row
        let e = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"delete": {"kind": "wire", "near": [0, 0, 5000], "sheet": "/Nope/"}}]})).unwrap_err(); assert!(e.contains("no sheet `/Nope/`"), "{e}");
    }
    #[test] fn what_is_set_on_a_sub_sheets_symbol_is_read_back_from_the_saved_files() {
        let sheet = |v: &str, mpn: &str| format!("(kicad_sch\n\t(lib_symbols\n\t\t(symbol \"R\")\n\t)\n\t(symbol\n\t\t(lib_id \"Device:R\")\n\t\t(property \"Value\" \"{v}\")\n\t\t(property \"MPN\" \"{mpn}\")\n\t\t(instances (path \"/a/b\" (reference \"R1\")))\n\t)\n\t(symbol\n\t\t(lib_id \"Device:R\")\n\t\t(property \"Value\" \"1k\")\n\t\t(instances (path \"/a/b\" (reference \"R2\")))\n\t)\n)");
        let texts = vec!["(kicad_sch)".to_string(), sheet("10k", "RC \\\"0603\\\"")];
        assert!(file_prop(&texts, "R1", "Value", "10k") && file_prop(&texts, "R1", "MPN", "RC \"0603\"") && !file_prop(&texts, "R1", "Value", "1k") && !file_prop(&texts, "R2", "MPN", "RC \"0603\"") && !file_prop(&texts, "R9", "Value", "10k"));
        let op = json!({"ops": [{"set": "R1", "value": "10k", "fields": {"MPN": "X1"}}]});
        // the file has it: done, and the update went to the symbol's own sheet
        let mut f = fake(None); f.texts = Some(vec![sheet("10k", "X1")]);
        assert_eq!(go_on(&f, "/p/b.kicad_sch", op.clone()).unwrap()["saved"], "/p/b.kicad_sch");
        assert_eq!(sent(&f, "UpdateItems")["header"]["document"]["sheet_path"], json!({"path": [{"value": "root"}, {"value": "sub"}]}));
        // KiCad said OK but the saved sheet still has the old text: never reported as done
        let mut f = fake(None); f.texts = Some(vec![sheet("10K", "X1")]);
        let e = go_on(&f, "/p/b.kicad_sch", op).unwrap_err(); assert!(e.starts_with("saved, but the schematic's files do not show: R1 Value"), "{e}");
    }
    #[test] fn a_route_names_a_root_sheet_net_with_or_without_its_slash() {
        assert!(net_match("N1", "/N1") && net_match("/N1", "/N1") && net_match("N*", "/N2") && net_match("GND", "GND"));
        assert!(!net_match("N1", "/sub/N1"), "a sub-sheet's net keeps its path");
        assert!(!net_match("N1", "/N10"));
    }
    #[test] fn a_writing_call_is_told_of_the_person_first() {
        assert!(writes(&json!([{"find": "zone"}, {"move": "R1", "by": [1, 0]}])) && writes(&json!([{"ipc": {"type": "RefillZones"}}])) && !writes(&json!([{"find": "zone"}, {"ipc": {"type": "GetNets"}}])));
        let t = person_first(&json!({"selection": {"items": 2}})); assert!(t.contains("\"items\":2") && t.contains("Nothing was changed") && t.contains("person_seen: true"), "{t}");
    }

    fn with_libs(rows: Vec<LibRow>) -> Fake { let mut f = fake(None); f.libs = Some(Mutex::new(Libs { polls: 0, rows })); f }
    fn polls(f: &Fake) -> usize { names(f).iter().filter(|n| *n == "GetLibraryStatuses").count() }
    /// A footprint exchanged while the live editor's full footprint load (the person's Choose Symbol) has not reached its library: KiCad says
    /// "not found" for it until then. The edit waits for that library by its status, past the old 10.5 s, and the exchange is made.
    #[test] fn a_footprint_waits_for_its_library_past_the_old_ten_seconds() {
        let f = with_libs(vec![LibRow { kind: "LT_FOOTPRINT", nick: "A", before: "LLS_LOADING", after: "LLS_LOADED", at: 40, has: &["X"] }]);
        let out = go(&f, json!({"ops": [{"set": "R1", "footprint": "A:X"}]})).unwrap();
        assert_eq!((out["results"][0]["swapped"].clone(), out["saved"].clone()), (json!(1), json!("/p/b.kicad_pcb")), "{out}");
        assert_eq!(polls(&f), 40, "asked until it loaded");
        assert_eq!(names(&f).iter().filter(|n| *n == "LoadAllLibraries").count(), 1, "LoadAllLibraries once (headless it starts a load)");
    }
    /// Two exchanges in one call: the first library is loaded, the second is still queued (INVALID until a worker reaches it, while another
    /// library loads). The second waits for its own library: an answer from the first never makes the second's "not found" final.
    #[test] fn a_second_footprint_from_a_later_library_waits_for_that_library() {
        let f = with_libs(vec![LibRow { kind: "LT_FOOTPRINT", nick: "A", before: "LLS_LOADED", after: "LLS_LOADED", at: 0, has: &["X"] },
            LibRow { kind: "LT_FOOTPRINT", nick: "B", before: "LLS_INVALID", after: "LLS_LOADED", at: 30, has: &["Y"] },
            LibRow { kind: "LT_FOOTPRINT", nick: "Other", before: "LLS_LOADING", after: "LLS_LOADED", at: 30, has: &[] }]);
        let out = go(&f, json!({"ops": [{"set": "R1", "footprint": "A:X"}, {"set": "R2", "footprint": "B:Y"}]})).unwrap();
        assert_eq!((out["results"][0]["swapped"].clone(), out["results"][1]["swapped"].clone()), (json!(1), json!(1)), "{out}");
        assert_eq!(polls(&f), 30);
    }
    /// Choose Symbol starts the symbol load first and it can hold every worker of the shared pool: the footprint library sits INVALID
    /// with no footprint library LOADING, only symbol libraries. That is a load in flight: the edit keeps waiting, past LIB_IDLE asks.
    #[test] fn a_footprint_library_waits_while_only_symbol_libraries_load() {
        let f = with_libs(vec![LibRow { kind: "LT_FOOTPRINT", nick: "B", before: "LLS_INVALID", after: "LLS_LOADED", at: 25, has: &["Y"] },
            LibRow { kind: "LT_SYMBOL", nick: "Device", before: "LLS_LOADING", after: "LLS_LOADED", at: 25, has: &[] }]);
        let out = go(&f, json!({"ops": [{"set": "R2", "footprint": "B:Y"}]})).unwrap();
        assert_eq!(out["results"][0]["swapped"], json!(1), "{out}");
        assert_eq!(polls(&f), 25, "well past LIB_IDLE ({LIB_IDLE})");
        assert_eq!(sent(&f, "GetLibraryStatuses")["types"], json!(["LT_SYMBOL", "LT_FOOTPRINT"]), "both kinds asked");
    }
    /// The library is loaded and has no such footprint: "not found" after one more ask, at once (no waiting).
    #[test] fn a_footprint_missing_from_a_loaded_library_is_not_found_at_once() {
        let f = with_libs(vec![LibRow { kind: "LT_FOOTPRINT", nick: "A", before: "LLS_LOADED", after: "LLS_LOADED", at: 0, has: &["X"] }]);
        let e = go(&f, json!({"ops": [{"set": "R1", "footprint": "A:Nope"}]})).unwrap_err();
        assert!(e.contains("footprint A:Nope") && e.contains("'A:Nope' not found"), "{e}");
        assert_eq!(polls(&f), 2, "one more ask after the first LOADED, then final");
        assert_eq!(names(&f).iter().filter(|n| *n == "PlaceFootprintFromLibrary").count(), 2);
    }
    /// A library that failed to load is said at once, with KiCad's reason; one KiCad has no row for is said at once too.
    #[test] fn a_library_that_failed_or_is_not_in_the_tables_is_said_at_once() {
        let f = with_libs(vec![LibRow { kind: "LT_FOOTPRINT", nick: "A", before: "LLS_ERROR", after: "LLS_ERROR", at: 0, has: &["X"] }]);
        let e = go(&f, json!({"ops": [{"set": "R1", "footprint": "A:X"}]})).unwrap_err();
        assert!(e.contains("the library `A` failed to load: cannot read /x/A.pretty"), "{e}"); assert_eq!(polls(&f), 1);
        let f = with_libs(vec![LibRow { kind: "LT_FOOTPRINT", nick: "A", before: "LLS_LOADED", after: "LLS_LOADED", at: 0, has: &["X"] }]);
        let e = go(&f, json!({"ops": [{"set": "R1", "footprint": "Zed:X"}]})).unwrap_err();
        assert!(e.contains("no library `Zed`") && e.contains("not found"), "{e}"); assert_eq!(polls(&f), 1);
    }
    /// The wait itself: a library left unloaded with no load in flight is given up after LIB_IDLE asks; one still loading after LIB_POLLS
    /// is said with its status; a KiCad that cannot say (no GetLibraryStatuses) is asked LIB_LEGACY times, as before.
    #[test] fn a_librarys_wait_ends_when_nothing_will_load_it() {
        let st = |s: &str, loading: bool| Some((Some((s.to_string(), String::new())), loading));
        let mut w = LibWait::default(); let mut n = 0; while w.next("A", st("LLS_INVALID", false)) == LibStep::Wait { n += 1 } assert_eq!(n, LIB_IDLE - 1);
        let mut w = LibWait::default(); for _ in 0..50 { assert_eq!(w.next("A", st("LLS_INVALID", true)), LibStep::Wait, "queued while another loads"); }
        let mut w = LibWait::default(); let mut last = LibStep::Wait; for _ in 0..LIB_POLLS { last = w.next("A", st("LLS_LOADING", true)) }
        assert_eq!(last, LibStep::Fail("the library `A` did not finish loading within 60 s (it is LLS_LOADING)".into()));
        let mut w = LibWait::default(); let mut n = 1; while w.next("A", None) == LibStep::Wait { n += 1 } assert_eq!(n, LIB_LEGACY);
        assert_eq!(lib_seen(&json!({"libraries": [{"entry": {"nickname": "A", "type": "LT_FOOTPRINT", "scope": "LTS_GLOBAL"}, "status": 2}, {"entry": {"nickname": "A", "type": 2, "scope": "LTS_PROJECT"}, "status": "LLS_LOADED"}, {"entry": {"nickname": "B", "type": "LT_FOOTPRINT"}}]}), "A", "LT_FOOTPRINT"),
            (Some(("LLS_LOADED".into(), String::new())), true), "the project's row over the global one; a numeric status and type read too");
        assert_eq!(lib_seen(&json!({"libraries": [{"entry": {"nickname": "B", "type": "LT_FOOTPRINT"}}]}), "B", "LT_FOOTPRINT"), (Some(("LLS_UNKNOWN".into(), String::new())), false), "an omitted status is UNKNOWN");
        // a symbol library of the same nickname is not the footprint library; its loading still counts as a load in flight
        assert_eq!(lib_seen(&json!({"libraries": [{"entry": {"nickname": "A", "type": "LT_SYMBOL"}, "status": "LLS_LOADING"}, {"entry": {"nickname": "A", "type": "LT_FOOTPRINT"}, "status": "LLS_INVALID"}]}), "A", "LT_FOOTPRINT"),
            (Some(("LLS_INVALID".into(), String::new())), true));
        assert_eq!(lib_seen(&json!({"libraries": [{"entry": {"nickname": "Z", "type": "LT_SYMBOL"}, "status": "LLS_LOADED"}]}), "Z", "LT_FOOTPRINT").0, None, "only a symbol library Z: no footprint library Z");
    }

    #[test] fn one_call_opens_reads_commits_and_saves() {
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"move": ["R1", "R2"], "by": [0, 1]}, {"set": "C1", "rot": 90, "value": "2u2"}, {"add": [{"track": {"from": [1, 2], "to": [3, 2], "width": 0.2, "layer": "F.Cu", "net": "GND"}}]}], "message": "tidy"})).unwrap();
        assert_eq!(out, json!({"results": [{"updated": [{"ref": "R1", "value": "10k", "at": [1.0, 3.0], "rot": -90.0, "layer": "B.Cu"}, {"ref": "R2", "value": "10k", "at": [3.0, 3.0], "rot": -90.0, "layer": "B.Cu"}]},
            {"updated": [{"ref": "C1", "value": "2u2", "at": [5.0, 5.0], "rot": 90.0, "layer": "B.Cu"}]}, {"created": [{"id": "new-0"}]}], "saved": "/p/b.kicad_pcb"}), "a change answers with what the items are now");
        // the document is opened once, the footprints are read once before the commit starts, and one commit holds every change
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "GetItems", "BeginCommit", "UpdateItems", "GetItems", "UpdateItems", "CreateItems", "EndCommit", "RefillZones", "SaveDocument"], "a new track stands in a pour: every zone is refilled before the save");
        assert_eq!(sent(&f, "RefillZones")["zones"], json!([]), "headless: the empty list, filled within the request (no frame)");
        let up = sent(&f, "UpdateItems");
        assert_eq!((up["items"][0]["position"].clone(), up["items"][1]["position"]["y_nm"].clone(), up["items"][0].get("definition"), up["header"]["document"]["board_filename"].clone()), (json!({"x_nm": "1000000", "y_nm": "3000000"}), json!("3000000"), None, json!("b.kicad_pcb")));
        assert_eq!(sent(&f, "EndCommit"), json!({"header": {"document": {"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}}, "id": {"value": "commit-1"}, "action": "CMA_COMMIT", "message": "tidy"}));
    }
    #[test] fn a_find_alone_reads_and_saves_nothing() {
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"find": {"kind": "footprint", "ref": "R*"}}, {"find": {"kind": "track", "near": [150, 112.4, 4]}}, {"find": {"kind": "pad", "ref": "C1"}}]})).unwrap();
        assert_eq!(out["results"][0]["rows"].as_array().unwrap().len(), 2); assert_eq!(out["results"][1]["rows"][0]["id"], "t1", "a track is near anywhere along it");
        let mid = go(&fake(None), json!({"ops": [{"find": {"kind": "track", "near": [150, 112.45, 0.1]}}, {"find": {"kind": "track", "near": [150, 113, 0.1]}}, {"find": {"kind": "track", "near": [154.5, 112.4, 0.1]}}]})).unwrap();
        assert_eq!((mid["results"][0]["rows"].as_array().unwrap().len(), mid["results"][1]["rows"].as_array().unwrap().len(), mid["results"][2]["rows"].as_array().unwrap().len()), (1, 0, 0)); assert_eq!(out["results"][2]["rows"][0]["ref"], "C1");
        assert!(out.get("saved").is_none() && !names(&f).iter().any(|n| matches!(n.as_str(), "BeginCommit" | "SaveDocument")), "{:?}", names(&f));
    }
    #[test] fn a_failed_op_drops_the_commit_and_saves_nothing() {
        let f = fake(None);
        let e = go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}, {"set": ["R1", "R9"], "value": "1k"}]})).unwrap_err();
        assert!(e.starts_with("op 2 (set): no footprint `R9`. Nothing was saved"), "{e}");
        assert_eq!(sent(&f, "EndCommit")["action"], "CMA_DROP"); assert!(!names(&f).contains(&"SaveDocument".to_string()));
        let f = fake(Some("CreateItems")); let e = go(&f, json!({"ops": [{"netclass": {"name": "USB", "clearance": 0.2}}, {"add": {"via": {"at": [1, 1], "size": 0.6, "drill": 0.3, "net": "GND"}}}]})).unwrap_err();
        assert!(e.starts_with("op 2 (add): KiCad answered AS_BAD_REQUEST: no. Already applied, not undone: netclass (in the project's net classes). This call's item changes were dropped") && !e.contains("Nothing was saved"), "{e}");
        // report 10: a rule is on disk at once; the answer leads with it rather than "Nothing was saved"
        let e = go(&fake(None), json!({"ops": [{"rule": {"name": "J1 slots", "condition": "A.memberOfFootprint('J1')", "constraints": [{"type": "hole_to_hole", "min": 0}]}}, {"reload_library": "Local"}, {"set": ["R1", "R9"], "value": "1k"}]})).unwrap_err();
        assert!(e.starts_with("op 3 (set): no footprint `R9`. Already applied, not undone: rule (written to b.kicad_dru), reload_library. This call's item changes were dropped and the document was not saved."), "{e}");
        assert!(!e.contains("Nothing was saved"), "{e}");
        assert_eq!(kept_outside(&[json!({"move": "R1"}), json!({"title_block": {}}), json!({"find": {}})], &[1], "/p/main.kicad_pcb"), ["title_block (in the open document)"]);
        assert!(go(&fake(None), json!({"ops": [{"paint": 1}]})).unwrap_err().starts_with("op 1: no key of this op names a verb (got `paint`): an op is one of describe, find, ") && go(&fake(None), json!({})).is_err());
        assert!(go(&fake(None), json!({"ops": [{"delete": {"kind": "track"}}]})).unwrap_err().contains("delete needs more than a kind"));
    }
    /// What kicad_edit can do is asked of kicad_edit (kedit/describe.rs), and a name it does not have is answered with the one it has.
    #[test] fn describe_runs_in_a_call_and_a_wrong_name_is_told_the_right_one() {
        // every verb the dispatcher runs has its row, and the registry names no verb the dispatcher lacks
        for v in verbs() { assert!(op_doc(v).is_some(), "{v}") }
        assert!(verbs().take(4).eq(["describe", "find", "move", "set"]) && all_ops().contains("lib_table") && all_ops().contains("lib_import"));
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"describe": "route"}, {"describe": true}, {"describe": "lib_table"}]})).unwrap();
        assert_eq!(out["results"][0]["op"], "route"); assert_eq!(out["results"][2]["fields"]["action"]["values"][7], "create_lib");
        // on a board the index leaves the schematic's ops out
        let index = out["results"][1].to_string(); assert!(index.contains("\"op\":\"route\"") && !index.contains("\"op\":\"plan_check\""), "{index}");
        // reads only: nothing committed, nothing saved
        assert!(out.get("saved").is_none() && !names(&f).iter().any(|n| matches!(n.as_str(), "BeginCommit" | "SaveDocument")), "{:?}", names(&f));
        assert!(!writes(&json!([{"describe": true}, {"lib_items": {"library": "A"}}, {"lib_table": "list"}, {"lib_import": {"library": "A", "source_path": "a.json", "dry_run": true}}])));
        assert!(writes(&json!([{"lib_table": {"action": "add", "name": "A", "uri": "a.pretty"}}])) && writes(&json!([{"lib_save": {"id": "A:B", "from": "C:D"}}])));
        // before KiCad is asked anything
        for (ops, want) in [
            (json!([{"rout": ["/A"]}]), "op 1: `rout` is not an op: did you mean `route`? ({\"describe\": \"route\"} shows its keys.) Ops: describe, find"),
            (json!([{"update": "R1", "value": "1k"}]), "op 1: `update` is not an op: use `set`"),
            (json!([{"zone": {"net": "GND"}}]), "op 1: `zone` is not an op but an item `add` takes: {\"add\": [{\"zone\": {...}}]}"),
            (json!([{"find": {"kind": "via"}}, {"route": ["/A"], "ripip": true}]), "op 2 (route): route has no key `ripip`: did you mean `ripup`?"),
            (json!([{"netclass": {"name": "USB", "trackwidth": 0.2}}]), "op 1 (netclass): netclass's object has no key `trackwidth`: did you mean `track_width`?"),
            (json!([{"describe": "roote"}]), "op 1 (describe): describe knows no `roote`: did you mean `route`?"),
            (json!([{"lib_table": {"action": "ad", "name": "A"}}]), "op 1 (lib_table): invalid lib_table action `ad`"),
            (json!([{"lib_item": {"id": "A:B", "nope": 1}}]), "op 1 (lib_item): lib_item.nope is unknown"),
        ] {
            let f = fake(None); let e = go(&f, json!({"ops": ops})).unwrap_err();
            assert!(e.starts_with(want), "{e}\n  wanted: {want}"); assert!(names(&f).is_empty(), "{e}: {:?}", names(&f));
        }
        // the stackup's row says the module's own presets and finishes
        assert!(stackup::PRESETS.iter().map(|p| p.name).eq(describe::STACKUP_PRESETS.iter().copied()) && stackup::FINISHES == describe::STACKUP_FINISHES);
        for key in stackup::SET_KEYS { assert!(describe::STACKUP[0].arg.iter().any(|x| x.name == *key), "stackup.{key} has no row") }
        assert!(!writes(&json!([{"stackup": "get"}, {"stackup": "presets"}])) && writes(&json!([{"stackup": {"finish": "ENIG"}}])));
        let f = fake(None); let e = go(&f, json!({"ops": [{"stackup": {"preset": "JLC04161H-76288"}}]})).unwrap_err(); assert!(e.starts_with("op 1 (stackup): ") && e.contains("JLC04161H-7628") && names(&f).is_empty(), "{e}");
        let f = fake(None); let e = go(&f, json!({"ops": [{"stackup": {"finsh": "ENIG"}}]})).unwrap_err(); assert!(e.starts_with("op 1 (stackup): stackup's object has no key `finsh`: did you mean `finish`?") && names(&f).is_empty(), "{e}");
        let f = fake(None); let e = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"stackup": "get"}]})).unwrap_err(); assert!(e.contains("stackup is a board op"), "{e}");
        assert_eq!(kept_outside(&[json!({"lib_table": {"action": "add"}}), json!({"lib_save": {}}), json!({"describe": true})], &[0,1], "/p/main.kicad_pcb"), ["lib_table (in the library table)", "lib_save (in the project library)"]);
    }
    /// A stackup on a KiCad without UpdateBoardStackup goes to the saved file only when nothing unsaved can be lost by reading it again.
    #[test] fn a_stackup_goes_to_the_file_only_for_a_clean_board_one_op_and_a_saving_call() {
        struct Stk { f: Fake, state: Result<&'static str, &'static str>, filed: Mutex<Vec<Value>>, reload_fails: bool }
        impl Call for Stk {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { Box::pin(async move {
                match ty.rsplit('.').next().unwrap_or("") {
                    "GetBoardStackup" => { self.f.log.lock().unwrap().push(("GetBoardStackup".into(), msg)); Ok(stackup::Stackup::default_for(4, 1.6).to_ipc()) }
                    "UpdateBoardStackup" => { self.f.log.lock().unwrap().push(("UpdateBoardStackup".into(), msg)); Err("KiCad answered AS_UNHANDLED: no handler".into()) }
                    "GetDocumentModifiedState" => { self.f.log.lock().unwrap().push(("GetDocumentModifiedState".into(), msg)); self.state.map(|s| json!({"state": s})).map_err(str::to_string) }
                    "RevertDocument" if self.reload_fails => Err("KiCad answered AS_BAD_REQUEST: no".into()),
                    _ => self.f.call(ty, msg).await,
                }
            }) }
            fn stackup_file<'a>(&'a self, args: Vec<Value>) -> Fut<'a> { Box::pin(async move { self.filed.lock().unwrap().extend(args); Ok(json!({"results": [{"stackup": {"finish": "ENIG"}, "changed": ["finish: None -> ENIG"]}], "changed": true})) }) }
        }
        let stk = |state, reload_fails| Stk { f: fake(None), state, filed: Mutex::new(vec![]), reload_fails };
        let go = |s: &Stk, a: Value| tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(run(s, "/p/b.kicad_pcb", &a));
        let reloaded = |s: &Stk| names(&s.f).iter().any(|n| matches!(n.as_str(), "RevertDocument" | "CloseDocument"));
        let set = json!({"stackup": {"finish": "ENIG"}});
        // clean, alone, saving: the file once, the board read again once, no SaveDocument of KiCad's
        let s = stk(Ok("DMS_UNMODIFIED"), false); let out = go(&s, json!({"ops": [set]})).unwrap();
        assert!(out["results"][0]["written"].as_str().unwrap().starts_with("to the saved board file"), "{out}");
        assert_eq!(s.filed.lock().unwrap().len(), 1); assert_eq!(names(&s.f).iter().filter(|n| matches!(n.as_str(), "RevertDocument" | "CloseDocument")).count(), 1); assert!(!names(&s.f).contains(&"SaveDocument".to_string()), "{:?}", names(&s.f));
        // unsaved changes in KiCad, a state it does not say, a probe that fails: refused, no file write, no reload
        for (state, want) in [(Ok("DMS_MODIFIED"), "the board has unsaved changes in KiCad"), (Ok("DMS_UNKNOWN"), "did not say whether"), (Err("KiCad answered AS_UNHANDLED: no handler"), "could not be asked")] {
            let s = stk(state, false); let e = go(&s, json!({"ops": [set]})).unwrap_err();
            assert!(e.contains(want) && e.contains("The stackup was not changed"), "{e}"); assert!(s.filed.lock().unwrap().is_empty() && !reloaded(&s), "{e}: {:?}", names(&s.f));
        }
        // with another op, a second stackup op, or save: false: refused before the board is even asked whether it is modified
        for a in [json!({"ops": [set, {"find": {"kind": "footprint"}}]}), json!({"ops": [set, {"stackup": {"edge_plating": true}}]}), json!({"ops": [set], "save": false})] {
            let s = stk(Ok("DMS_UNMODIFIED"), false); let e = go(&s, a).unwrap_err();
            assert!(e.contains("was not written to the saved board instead") && e.contains("The stackup was not changed"), "{e}"); assert!(s.filed.lock().unwrap().is_empty() && !reloaded(&s) && !names(&s.f).contains(&"GetDocumentModifiedState".to_string()), "{e}: {:?}", names(&s.f));
        }
        // the file written but KiCad would not read it again: said, with what to do, never "nothing changed"
        let s = stk(Ok("DMS_UNMODIFIED"), true); let e = go(&s, json!({"ops": [set]})).unwrap_err();
        assert!(e.contains("the stackup was written to the saved board file") && e.contains("do not send the op again") && !e.contains("Nothing was saved"), "{e}");
        // a read never goes near the file
        let s = stk(Ok("DMS_MODIFIED"), false); let out = go(&s, json!({"ops": [{"stackup": "get"}]})).unwrap(); assert_eq!(out["results"][0]["stackup"]["copper_layers"], 4); assert!(s.filed.lock().unwrap().is_empty() && !reloaded(&s));
    }
    /// #1169: a refused save after the commit is said with the results (saved: false and why), never as the call's error: the edit is
    /// made, and an agent told "failed" sends it again (every track twice).
    /// #1224: rule areas and graphical zones are not named for a fill (KiCad refuses a rule area by id); pours and teardrops are.
    #[test] fn only_fillable_zones_are_named() {
        assert!(fillable(&json!({"type": "ZT_COPPER"})) && fillable(&json!({"type": "ZT_TEARDROP"})));
        assert!(!fillable(&json!({"type": "ZT_RULE_AREA"})) && !fillable(&json!({"type": "ZT_GRAPHICAL"})) && !fillable(&json!({})));
    }
    #[test] fn explicit_embedded_refill_preserves_full_and_named_requests_and_refreshes_items() {
        for (refill, expected) in [(json!(true), json!([])), (json!([]), json!([])), (json!(["b"]), json!([{"value":"b"}]))] {
            let mut f = fake(None);
            f.served = Some(crate::files::kicad::ipc::EMBEDDED);
            f.zones = Some(json!({"items":[{"id":{"value":"a"},"type":"ZT_COPPER"},
                {"id":{"value":"keep"},"type":"ZT_RULE_AREA"}, {"id":{"value":"b"},"type":"ZT_COPPER"}]}));
            go(&f, json!({"ops":[{"find":"zone"}, {"find":"via"}, {"refill":refill}, {"find":"zone"}, {"find":"via"}]})).unwrap();
            assert_eq!(sent(&f, "RefillZones")["zones"], expected);
            let calls = names(&f);
            let refill = calls.iter().position(|s| s == "RefillZones").unwrap();
            assert_eq!(calls[refill + 1], "GetItems");
            if expected == json!([]) {
                assert_eq!(calls[refill + 2], "GetItems", "full fill can regenerate vias");
            }
        }
    }

    #[test] fn copper_edits_after_an_explicit_refill_refresh_the_saved_pours() {
        let add = json!({"add":{"track":{"from":[146.2,112.4],"to":[153.8,112.4],"width":0.2,"layer":"F.Cu","net":"GND"}}});
        for (edit, command) in [
            (json!({"set":{"kind":"track","net":"GND"},"width":0.6}), "UpdateItems"),
            (json!({"delete":{"kind":"track","net":"GND"}}), "DeleteItems"),
            (json!({"delete":["t1"]}), "DeleteItems"),
            (json!({"move":"R1","by":[1,0]}), "UpdateItems"),
            (json!({"set":{"kind":"shape","layer":"Edge.Cuts"},"layer":"Dwgs.User"}), "UpdateItems"),
            (json!({"ipc":{"type":"DeleteItems","message":{"header":{"document":"$doc"},"item_ids":[{"value":"t1"}]}}}), "DeleteItems"),
        ] {
            for served in [None, Some(crate::files::kicad::ipc::EMBEDDED)] {
                let mut f = fake(None);
                f.served = served;
                f.zones = Some(json!({"items":[{"id":{"value":"z1"},"type":"ZT_COPPER"}]}));
                let out = go(&f, json!({"ops":[add, {"refill":true}, edit]})).unwrap();
                assert_eq!(out["saved"], "/p/b.kicad_pcb");
                let calls = names(&f);
                let order: Vec<_> = calls.iter().map(String::as_str).filter(|s| matches!(*s,
                    "CreateItems" | "RefillZones" | "UpdateItems" | "DeleteItems" | "EndCommit" | "SaveDocument")).collect();
                assert_eq!(order, ["CreateItems", "EndCommit", "RefillZones", command, "EndCommit", "RefillZones", "SaveDocument"], "{edit} {served:?}");
            }
        }
    }

    fn check_neighboring_pours_after_refill(edit: Value) {
        let pour = |id: &str, priority: u32| {
            let mut z = build(&json!({"zone":{"name":id,"layer":"F.Cu","net":id,"priority":priority,
                "outline":[[0,0],[10,0],[10,10],[0,10]]}})).unwrap().remove(0);
            z["id"] = json!({"value":id});
            z
        };
        for served in [None, Some(crate::files::kicad::ipc::EMBEDDED)] {
            let mut f = fake(None);
            f.served = served;
            f.zones = Some(json!({"items":[pour("A", 0), pour("B", 1), {"id":{"value":"K"},"type":"ZT_RULE_AREA"}]}));
            let out = go(&f, json!({"ops":[
                {"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}},
                {"refill":true}, edit
            ]})).unwrap();
            assert_eq!(out["saved"], "/p/b.kicad_pcb");
            let calls = f.log.lock().unwrap();
            let refills: Vec<_> = calls.iter().filter(|(t, _)| t == "RefillZones").map(|(_, m)| m["zones"].clone()).collect();
            let all = if served.is_some() { json!([{"value":"A"},{"value":"B"}]) } else { json!([]) };
            assert_eq!(refills, [json!([]), all], "{edit} {served:?}");
            assert_eq!(calls[calls.len() - 2].0, "RefillZones");
            assert_eq!(calls.last().unwrap().0, "SaveDocument");
        }
    }
    #[test] fn neighboring_pours_after_refill_include_the_other_side_of_a_priority_change() {
        check_neighboring_pours_after_refill(json!({"set":{"kind":"zone","name":"A"},"priority":2}));
    }
    #[test] fn neighboring_pours_after_refill_clear_margin_graphics() {
        check_neighboring_pours_after_refill(json!({"add":{"shape":{"shape_type":"segment","layer":"Margin","from":[0,5],"to":[10,5]}}}));
    }
    #[test] fn neighboring_pours_after_refill_use_current_clearances() {
        check_neighboring_pours_after_refill(json!({"netclass":{"name":"Default","clearance":0.5}}));
        check_neighboring_pours_after_refill(json!({"rule":{"name":"gap","condition":"A.NetName == 'GND'","constraints":[{"type":"clearance","min":0.5}]}}));
    }
    #[test] fn neighboring_pours_after_refill_clear_footprint_text_on_copper() {
        for edit in [
            json!({"set":"C1","ref":"C123"}),
            json!({"set":"C1","value":"100n"}),
            json!({"set":{"ref":"C1","field":"Reference"},"layer":"F.SilkS"}),
            json!({"set":{"ref":"R1","field":"Value"},"visible":true,"layer":"F.Cu"}),
        ] { check_neighboring_pours_after_refill(edit); }
    }
    #[test] fn dirty_pour_under_substituted_board_text_is_refilled() {
        check_neighboring_pours_after_refill(json!({"set":"R2","ref":"R123"}));
    }
    #[test] fn indirect_copper_text_follows_other_footprints() {
        // R1 has no copper text of its own. R2 uses R1's value and MPN on F.Cu.
        for edit in [
            json!({"set":"R1","value":"100k"}),
            json!({"set":{"ref":"R1","field":"Value"},"text":"100k"}),
            json!({"set":"R1","fields":{"MPN":"XYZ"}}),
            json!({"set":"R1","ref":"R10"}),
        ] { check_neighboring_pours_after_refill(edit); }
    }
    #[test] fn indirect_copper_text_follows_the_title_block() {
        check_neighboring_pours_after_refill(json!({"title_block":{"title":"Power"}}));
    }
    #[test] fn indirect_copper_text_follows_raw_title_edits() {
        check_neighboring_pours_after_refill(json!({"ipc":{"type":"SetTitleBlockInfo",
            "message":{"document":"$doc","title_block":{"title":"Power"}}}}));
    }
    #[test] fn raw_copper_graphics_without_a_row_kind_also_affect_pours() {
        let mut text = json!({"@type":format!("{BT}BoardTextBox"), "layer":"BL_F_Cu"});
        assert!(affects_pours(kind_of(&text), &text));
        text["layer"] = json!("BL_F_SilkS");
        assert!(!affects_pours(kind_of(&text), &text));
    }
    #[test] fn failed_mid_batch_refill_stops_before_ripup_and_save() {
        for op in [json!({"route":"GND","ripup":true}), json!({"refill":true})] {
            let f = fake(Some("RefillZones"));
            let error = go(&f, json!({"ops":[
                {"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}}, op
            ]})).unwrap_err();
            assert!(error.contains("committed in KiCad but not saved because the zone refill failed"), "{error}");
            let calls = names(&f);
            assert_eq!(&calls[calls.len()-3..], ["CreateItems", "EndCommit", "RefillZones"]);
            assert!(!calls.iter().any(|s| s == "DeleteItems" || s == "SaveDocument"));
        }
    }

    #[tokio::test] async fn split_recovery_discards_only_the_dropped_items_refills() {
        let silk = json!({"add":{"text":{"at":[1,2],"text":"A","layer":"F.SilkS"}}});
        let track = json!({"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}});
        let zone = json!({"set":{"kind":"zone","name":"A"},"clearance":0.25});
        let movement = json!({"move":"R1","by":[1,0]});
        for (prefix, edit, title, expected) in [
            (silk.clone(), movement.clone(), false, None),
            (silk.clone(), zone.clone(), false, None),
            (silk, movement.clone(), true, Some(json!([]))),
            (track, movement.clone(), false, Some(json!([]))),
            (zone, movement, false, Some(json!([{"value":"z1"}]))),
        ] {
            let mut f = fake(None);
            f.zones = Some(json!({"items":[{"id":{"value":"z1"},"name":"A","type":"ZT_COPPER","filled":false}]}));
            let mut ops = vec![prefix, json!({"find":"footprint"}), edit];
            if title { ops.push(json!({"title_block":{"title":"Power"}})); }
            ops.push(json!({"set":"R9","value":"1k"}));
            let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &json!({"ops":ops}), Timeouts::default(), None).await.unwrap_err();
            assert_eq!(e.split.as_ref().unwrap().saved, Some(true), "{e:?}");
            let calls = f.log.lock().unwrap();
            let actions: Vec<_> = calls.iter().filter(|(ty, _)| ty == "EndCommit").map(|(_, m)| m["action"].as_str().unwrap()).collect();
            assert_eq!(actions, ["CMA_COMMIT", "CMA_DROP"], "{ops:?}");
            let fills: Vec<_> = calls.iter().filter(|(ty, _)| ty == "RefillZones").map(|(_, m)| m["zones"].clone()).collect();
            assert_eq!(fills, expected.into_iter().collect::<Vec<_>>(), "{ops:?}");
            assert_eq!(calls.last().unwrap().0, "SaveDocument");
        }
    }

    #[tokio::test] async fn split_recovery_replays_raw_item_edits_but_not_immediate_commands() {
        let part = json!({"track":{"from":[1,3],"to":[3,3],"width":0.2,"layer":"F.Cu","net":"GND"}});
        let mut track = build(&part).unwrap().remove(0);
        track["id"] = json!({"value":"t1"});
        for (command, fields) in [
            ("CreateItems", json!({"items":[track]})),
            ("kiapi.common.commands.UpdateItems", json!({"items":[track]})),
            ("DeleteItems", json!({"item_ids":[track["id"]]})),
        ] {
            let f = fake(Some("GetNets"));
            let mut message = fields;
            message["header"] = json!({"document":"$doc"});
            let raw = json!({"ipc":{"type":command,"message":message}});
            let read = json!({"ipc":{"type":"GetNets","message":{"board":"$doc"}}});
            let args = json!({"ops":[
                {"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}},
                {"refill":true}, raw, read
            ]});
            let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
            let mut report = json!({});
            e.attach_to_json(&mut report);
            assert_eq!(report["already_applied"], json!(["refill"]), "{e:?}");
            assert_eq!(report["dropped_ops"], json!([raw, read]));
            assert_eq!(report["dropped_op_indices"], json!([3, 4]));
            assert!(!e.message.contains("(refill)'s own"), "{e:?}");
            assert!(!e.message.contains("not undone: refill (in the open document), ipc"), "{e:?}");
            assert_eq!(names(&f).iter().filter(|s| *s == "RefillZones").count(), 1);
            assert_eq!(names(&f).last().unwrap(), "SaveDocument");
        }
    }

    #[tokio::test] async fn split_recovery_distinguishes_immediate_and_staged_raw_flips() {
        let f = fake(Some("GetNets"));
        let flip = |id| json!({"ipc":{"type":"FlipItems","message":{"header":{"document":"$doc"},
            "items":[{"value":id}],"direction":"BFD_LEFT_RIGHT"}}});
        let args = json!({"ops":[
            {"add":{"text":{"at":[1,2],"text":"A","layer":"F.SilkS"}}}, {"find":"footprint"},
            flip("id-R1"), {"move":"C1","by":[1,0]}, flip("id-R2"), {"ipc":{"type":"GetNets","message":{"board":"$doc"}}}
        ]});
        let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
        let report = e.split.as_ref().unwrap();
        assert_eq!(report.already_applied, ["ipc"]);
        assert_eq!(report.dropped_op_indices, [2,4,5,6]);
        assert!(e.message.contains("ipc FlipItems (op 3)") && !e.message.contains("ipc FlipItems (op 5)"), "{e:?}");
        assert_eq!(names(&f).iter().filter(|s| *s == "RefillZones").count(), 1);
    }

    #[tokio::test] async fn split_recovery_respects_raw_layer_changes() {
        let enable = json!({"ipc":{"type":"SetBoardEnabledLayers","message":{"board":"$doc","copper_layer_count":4}}});
        let update = json!({"ipc":{"type":"kiapi.board.commands.UpdateBoardStackup","message":{
            "board":"$doc","stackup":stackup::Stackup::default_for(4, 1.6).to_ipc()}}});
        for (failure, finish) in [
            (Some("SetBoardEnabledLayers"), false), (Some("UpdateBoardStackup"), true),
            (None, false), (None, true)
        ] {
            let f = fake(failure);
            let mut ops = vec![
                json!({"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}}),
                json!({"refill":true}), enable.clone(),
            ];
            if finish { ops.push(update.clone()); }
            ops.push(json!({"set":"R9","value":"1k"}));
            let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &json!({"ops":ops}), Timeouts::default(), None).await.unwrap_err();
            let safe = failure.is_none() && finish;
            let mut report = json!({});
            e.attach_to_json(&mut report);
            assert_eq!(report["committed_saved"], safe, "{failure:?} {finish}: {e:?}");
            assert_eq!(report.get("dropped_ops").is_some(), safe);
            assert_eq!(e.replay_unsafe, !safe);
            assert_eq!(sent(&f, "SaveDocument").is_null(), !safe);
            assert_eq!(names(&f).iter().filter(|s| *s == "RefillZones").count(), if safe { 2 } else { 1 });
            if failure.is_some() { assert!(e.message.contains("(ipc)") && e.message.contains("AS_BAD_REQUEST"), "{e:?}"); }
        }
    }

    #[tokio::test] async fn split_recovery_never_replays_an_unconfirmed_commit() {
        struct LostReply(Fake);
        impl Call for LostReply {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { Box::pin(async move {
                let lose = ty.ends_with("EndCommit") && msg["action"] == "CMA_COMMIT" && !sent(&self.0, "EndCommit").is_null();
                let reply = self.0.call(ty, msg).await?;
                if lose { return Err("lost commit reply".into()) }
                Ok(reply)
            }) }
        }
        let f = LostReply(fake(None));
        let args = json!({"ops":[
            {"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}}, {"refill":true},
            {"add":{"track":{"from":[1,3],"to":[3,3],"width":0.2,"layer":"F.Cu","net":"GND"}}}, {"refill":true}
        ]});
        let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
        let mut report = json!({});
        e.attach_to_json(&mut report);
        assert_eq!(report["committed_saved"], false, "{e:?}");
        assert_eq!(report["committed_through"], 1);
        assert_eq!(report["failed_op"], 4);
        assert!(e.message.contains("lost commit reply") && !e.message.contains("were dropped"), "{e:?}");
        assert!(e.replay_unsafe && report.get("dropped_ops").is_none());
        assert_eq!(names(&f.0).iter().filter(|s| *s == "EndCommit").count(), 2);
        assert_eq!(names(&f.0).last().unwrap(), "EndCommit");
    }

    #[tokio::test] async fn unchanged_stackup_does_not_refill_or_save() {
        struct Unchanged(Fake);
        impl Call for Unchanged {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { Box::pin(async move {
                match ty.rsplit('.').next().unwrap() {
                    "GetBoardStackup" => Ok(stackup::Stackup::default_for(2, 1.6).to_ipc()),
                    "GetBoardEnabledLayers" => Ok(json!({"copper_layer_count":2,"layers":["BL_F_Cu","BL_B_Cu"]})),
                    _ => self.0.call(ty, msg).await,
                }
            }) }
        }
        let f = Unchanged(fake(None));
        let args = json!({"ops":[{"stackup":{"copper_layers":2}}]});
        let out = run(&f, "/p/b.kicad_pcb", &args).await.unwrap();
        assert_eq!(out["results"][0]["changed"], json!([]));
        assert_eq!(names(&f.0), ["GetOpenDocuments", "OpenDocument"]);
        assert!(out.get("saved").is_none());
    }

    #[tokio::test] async fn split_recovery_does_not_save_unconfirmed_stackup_changes() {
        struct Resize { f: Fake, fail_at: &'static str }
        impl Call for Resize {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { Box::pin(async move {
                let command = ty.rsplit('.').next().unwrap();
                let enabled = sent(&self.f, "SetBoardEnabledLayers");
                let stage = match command {
                    "GetBoardEnabledLayers" if !enabled.is_null() => "verify layers",
                    "GetBoardStackup" if !enabled.is_null() => "verify stackup",
                    "GetBoardStackup" | "GetBoardEnabledLayers" | "SetBoardEnabledLayers" | "UpdateBoardStackup" => command,
                    _ => return self.f.call(ty, msg).await,
                };
                self.f.log.lock().unwrap().push((command.to_owned(), msg.clone()));
                if stage == self.fail_at { return Err(format!("failed at {stage}")) }
                Ok(match stage {
                    "GetBoardStackup" => stackup::Stackup::default_for(2, 1.6).to_ipc(),
                    "GetBoardEnabledLayers" => json!({"copper_layer_count":2,"layers":["BL_F_Cu","BL_B_Cu"]}),
                    "SetBoardEnabledLayers" => { assert_eq!(msg["copper_layer_count"], 4); json!({}) }
                    "verify layers" => {
                        let mut layers = enabled["layers"].as_array().unwrap().clone();
                        layers.extend(["BL_F_Cu", "BL_In1_Cu", "BL_In2_Cu", "BL_B_Cu"].map(Value::from));
                        json!({"copper_layer_count":4,"layers":layers})
                    }
                    "UpdateBoardStackup" => msg,
                    "verify stackup" => sent(&self.f, "UpdateBoardStackup"),
                    _ => unreachable!(),
                })
            }) }
        }
        for fail_at in ["UpdateBoardStackup", "SetBoardEnabledLayers", "verify layers", "verify stackup", "GetBoardEnabledLayers", "none"] {
            let board = Resize { f: fake(None), fail_at };
            let args = json!({"ops":[
                {"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}},
                {"refill":true}, {"stackup":{"copper_layers":4}}, {"set":"R9","value":"1k"}
            ]});
            let e = run_with_timeouts_err(&board, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
            let mut report = json!({});
            e.attach_to_json(&mut report);
            let uncertain = !matches!(fail_at, "GetBoardEnabledLayers" | "none");
            assert_eq!(report["failed_op"], if fail_at == "none" { 4 } else { 3 }, "{e:?}");
            if fail_at != "none" { assert!(e.message.contains(&format!("failed at {fail_at}")), "{e:?}"); }
            assert_eq!(sent(&board.f, "SaveDocument").is_null(), uncertain, "{fail_at}: {e:?}");
            assert_eq!(report["committed_saved"], !uncertain, "{fail_at}: {e:?}");
            assert_eq!(e.replay_unsafe, uncertain);
            if uncertain { assert!(e.message.contains("Inspect the open board before saving or retrying"), "{e:?}"); }
            assert_eq!(report.get("dropped_ops").is_none(), uncertain);
            assert_eq!(names(&board.f).iter().filter(|s| *s == "RefillZones").count(), if fail_at == "none" { 2 } else { 1 });
        }
        let board = Resize { f: fake(None), fail_at: "verify stackup" };
        let args = json!({"ops":[{"stackup":{"copper_layers":4}}]});
        let e = run_with_timeouts_err(&board, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
        assert!(e.split.is_none() && e.replay_unsafe && sent(&board.f, "SaveDocument").is_null(), "{e:?}");
    }

    #[tokio::test] async fn split_recovery_refills_changed_title_before_saving() {
        for served in [None, Some(super::super::ipc::EMBEDDED)] {
            for save in [true, false] {
                let mut f = fake(None);
                f.served = served;
                f.zones = Some(json!({"items":[{"id":{"value":"z1"},"type":"ZT_COPPER"}]}));
                let args = json!({"save":save,"ops":[
                    {"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}},
                    {"refill":true}, {"title_block":{"title":"Power"}}, {"set":"R9","value":"1k"}
                ]});
                let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
                let report = e.split.as_ref().unwrap();
                assert_eq!((report.committed_through, report.failed_op, report.saved), (1, 4, Some(save)));
                assert!(report.already_applied.iter().any(|s| s == "title_block"));
                let calls = names(&f);
                let order: Vec<_> = calls.iter().map(String::as_str).filter(|s| matches!(*s,
                    "EndCommit" | "RefillZones" | "SetTitleBlockInfo" | "SaveDocument")).collect();
                let mut expected = vec!["EndCommit", "RefillZones", "SetTitleBlockInfo"];
                if save { expected.extend(["RefillZones", "SaveDocument"]); }
                assert_eq!(order, expected, "{served:?} {e:?}");
            }
        }
    }

    #[tokio::test] async fn split_recovery_refill_failure_keeps_the_primary_error_and_skips_save() {
        let f = fake(Some("RefillZones"));
        let args = json!({"ops":[{"move":"R1","by":[1,0]}, {"find":"footprint"}, {"set":"R9","value":"1k"}]});
        let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
        assert_eq!(e.split.as_ref().unwrap().saved, Some(false), "{e:?}");
        assert!(e.message.contains("op 3 (set)") && e.message.contains("R9") && e.message.contains("AS_BAD_REQUEST"), "{e:?}");
        assert_eq!(names(&f).last().unwrap(), "RefillZones");
        assert!(sent(&f, "SaveDocument").is_null());
    }

    #[test] fn raw_refill_satisfies_pending_netclass_fill_before_route_and_save() {
        for route in [false, true] {
            for message in [json!({"board":"$doc","zones":[]}), json!({"board":"$doc"})] {
                let mut f = fake(None);
                f.board_rules = true;
                let mut ops = vec![
                    json!({"netclass":{"name":"Power","clearance":0.25}}),
                    json!({"ipc":{"type":"RefillZones","message":message}}),
                ];
                // Build the routing model without scheduling another fill for new copper.
                if route { ops.push(json!({"route":"GND","budget":0})); }
                let out = go(&f, json!({"ops":ops})).unwrap();
                let calls = names(&f);
                assert_eq!(calls.iter().filter(|s| *s == "RefillZones").count(), 1, "{calls:?}");
                assert_eq!(calls.iter().any(|s| s == "GetBoardEnabledLayers"), route);
                assert_eq!(out["saved"], "/p/b.kicad_pcb");
            }
        }
    }

    #[test] fn raw_refill_consumes_only_the_committed_zones_it_covers() {
        let netclass = json!({"netclass":{"name":"Power","clearance":0.25}});
        let edit = json!({"set":{"kind":"zone","name":"*"},"clearance":0.3});
        let a = json!([{"value":"a"}]);
        let b = json!([{"value":"b"}]);
        for (change, settle, ids, expected) in [
            (edit.clone(), true, a.clone(), json!([a,b])),
            (edit.clone(), true, json!([]), json!([[]])),
            (netclass, false, a.clone(), json!([a,[]])),
            // A raw fill cannot cover item changes yet to be committed.
            (edit, false, json!([]), json!([[],[{"value":"a"},{"value":"b"}]])),
        ] {
            let mut f = fake(None);
            f.zones = Some(json!({"items":[{"id":{"value":"a"},"type":"ZT_COPPER","name":"A"},
                {"id":{"value":"b"},"type":"ZT_COPPER","name":"B"}]}));
            let mut ops = vec![change];
            if settle { ops.push(json!({"find":"zone"})); }
            ops.push(json!({"ipc":{"type":"kiapi.board.commands.RefillZones","message":{"board":"$doc","zones":ids}}}));
            go(&f, json!({"ops":ops})).unwrap();
            let fills: Vec<_> = f.log.lock().unwrap().iter().filter(|(t, _)| t == "RefillZones").map(|(_, m)| m["zones"].clone()).collect();
            assert_eq!(json!(fills), expected, "{ops:?}");
        }
    }

    #[test] fn raw_refill_during_a_move_is_refreshed_after_rollback() {
        for zones in [json!([]), json!([{"value":"z1"}])] {
            let f = fake(None);
            let error = go(&f, json!({"ops":[
                {"add":{"text":{"at":[1,2],"text":"A","layer":"F.SilkS"}}}, {"find":"footprint"},
                {"move":"R1","by":[1,0]}, {"ipc":{"type":"RefillZones","message":{"board":"$doc","zones":zones}}},
                {"set":"R9","value":"1k"}
            ]})).unwrap_err();
            assert!(error.contains("R9"), "{error}");
            let calls = f.log.lock().unwrap();
            let drop = calls.iter().position(|(t, m)| t == "EndCommit" && m["action"] == "CMA_DROP").unwrap();
            assert_eq!(calls[drop + 1].0, "RefillZones");
            assert_eq!(calls[drop + 1].1["zones"], zones);
            assert_eq!(calls[drop + 2].0, "SaveDocument");
        }
    }

    #[test] fn split_recovery_never_retries_a_failed_raw_refill() {
        let f = fake(Some("RefillZones"));
        let e = go(&f, json!({"ops":[{"move":"R1","by":[1,0]}, {"find":"footprint"},
            {"ipc":{"type":"RefillZones","message":{"board":"$doc","zones":[]}}}
        ]})).unwrap_err();
        assert!(e.contains("not saved because the zone refill failed"), "{e}");
        assert_eq!(names(&f).iter().filter(|s| *s == "RefillZones").count(), 1);
        assert!(sent(&f, "SaveDocument").is_null());
    }

    #[tokio::test] async fn split_recovery_waits_for_confirmed_rollback_before_refill() {
        struct RefuseDrop(Fake);
        impl Call for RefuseDrop {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                if ty.ends_with("EndCommit") && msg["action"] == "CMA_DROP" {
                    return Box::pin(async { Err("drop refused".into()) });
                }
                self.0.call(ty, msg)
            }
        }
        let f = RefuseDrop(fake(None));
        let args = json!({"ops":[{"move":"R1","by":[1,0]}, {"find":"footprint"},
            {"move":"R2","by":[1,0]}, {"set":"R9","value":"1k"}]});
        let e = run_with_timeouts_err(&f, "/p/b.kicad_pcb", &args, Timeouts::default(), None).await.unwrap_err();
        assert!(e.replay_unsafe && e.message.contains("drop refused"), "{e:?}");
        assert_eq!(e.split.as_ref().unwrap().saved, Some(false));
        assert!(sent(&f.0, "RefillZones").is_null() && sent(&f.0, "SaveDocument").is_null());
    }

    #[test] fn explicit_refill_consumes_only_the_pending_updates_it_covers() {
        let f = fake(None);
        go(&f, json!({"ops":[{"refill":true}, {"find":"footprint"},
            {"add":{"text":{"at":[1,2],"text":"A","layer":"F.SilkS"}}}]})).unwrap();
        assert_eq!(names(&f).iter().filter(|s| *s == "RefillZones").count(), 1);

        for (request, remaining) in [(json!([]), None), (json!(["a"]), Some("b"))] {
            let mut f = fake(None);
            f.served = Some(crate::files::kicad::ipc::EMBEDDED);
            f.zones = Some(json!({"items":[{"id":{"value":"a"}, "type":"ZT_COPPER", "name":"A"},
                {"id":{"value":"b"}, "type":"ZT_COPPER", "name":"B"}]}));
            go(&f, json!({"ops":[{"set":{"kind":"zone","name":"*"},"clearance":0.25}, {"refill":request}]})).unwrap();
            let refills: Vec<_> = f.log.lock().unwrap().iter().filter(|(t, _)| t == "RefillZones").map(|(_, m)| m["zones"].clone()).collect();
            if let Some(id) = remaining {
                assert_eq!(refills, vec![json!([{"value":"a"}]), json!([{"value":id}])]);
            } else {
                assert_eq!(refills, vec![json!([])]);
            }
        }
    }

    /// #1224: the automatic refill before save names only copper zones and teardrops
    /// for compatibility with older embedded editors. No copper means no refill.
    #[test] fn an_embedded_refill_names_the_copper_zones_and_skips_none() {
        let track = json!({"ops": [{"add": {"track": {"from": [1, 2], "to": [3, 2], "width": 0.2, "layer": "F.Cu", "net": "GND"}}}]});
        let tail = |f: &Fake| { let n = names(f); n[n.iter().rposition(|x| x == "EndCommit").unwrap()..].to_vec() };
        let mut f = fake(None); f.served = Some(crate::files::kicad::ipc::EMBEDDED);
        f.zones = Some(json!({"items": [{"id": {"value": "z1"}, "type": "ZT_COPPER"}, {"id": {"value": "k1"}, "type": "ZT_RULE_AREA"}, {"id": {"value": "t1"}, "type": "ZT_TEARDROP"}]}));
        assert_eq!(go(&f, track.clone()).unwrap()["saved"], "/p/b.kicad_pcb");
        assert_eq!(tail(&f), ["EndCommit", "GetItems", "RefillZones", "SaveDocument"]);
        let refills: Vec<Value> = f.log.lock().unwrap().iter().filter(|(t, _)| t == "RefillZones").map(|(_, m)| m["zones"].clone()).collect();
        assert_eq!(refills, vec![json!([{"value": "z1"}, {"value": "t1"}])], "copper and teardrop by id, the keepout left out, once");
        for zones in [json!({"items": []}), json!({"items": [{"id": {"value": "k1"}, "type": "ZT_RULE_AREA"}]})] {
            let mut f = fake(None); f.served = Some(crate::files::kicad::ipc::EMBEDDED); f.zones = Some(zones.clone());
            assert_eq!(go(&f, track.clone()).unwrap()["saved"], "/p/b.kicad_pcb", "{zones}");
            assert_eq!(tail(&f), ["EndCommit", "GetItems", "SaveDocument"], "no copper zone: no refill ({zones})");
        }
        // KiCad refuses the named fill: the call says so (never the empty list instead)
        let mut f = fake(Some("RefillZones")); f.served = Some(crate::files::kicad::ipc::EMBEDDED); f.zones = Some(json!({"items": [{"id": {"value": "z1"}, "type": "ZT_COPPER"}]}));
        let out = go(&f, track).unwrap();
        assert_eq!(out["committed"], true);
        assert_eq!(out["saved"], false);
        assert_eq!(out["results"].as_array().unwrap().len(), 1);
        assert!(out["refill_error"].as_str().unwrap().contains("AS_BAD_REQUEST"));
        assert!(out.get("refill_timed_out").is_none());
        assert_eq!(tail(&f), ["EndCommit", "GetItems", "RefillZones"], "refused: no save after it, no second fill"); assert!(f.log.lock().unwrap().iter().filter(|(t, _)| t == "RefillZones").all(|(_, m)| m["zones"] != json!([])));
    }
    #[test] fn a_refused_save_is_not_the_calls_error() {
        let f = fake(Some("SaveDocument"));
        let o = go(&f, json!({"ops": [{"add": {"via": {"at": [1, 1], "size": 0.6, "drill": 0.3, "net": "GND"}}}]})).unwrap();
        assert_eq!(o["saved"], json!(false));
        assert!(o["not_saved"].as_str().unwrap().contains("do not send this call again"), "{o}");
        assert!(o["results"].as_array().is_some_and(|r| !r.is_empty()), "{o}");
    }
    #[test] fn zones_are_sent_without_fills_and_refilled_and_deletes_go_by_selector() {
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"set": {"kind": "zone", "net": "+1V8"}, "clearance": 0.2, "name": "PWR_1V8"}, {"delete": {"kind": "track", "from": [146.2, 112.4]}}]})).unwrap();
        assert_eq!(out["results"], json!([{"updated": [{"name": "PWR_1V8", "net": "+1V8", "layers": [], "priority": 0, "clearance": 0.2, "min_width": 0.0, "corners": 0, "type": ""}]}, {"deleted": 1}]));
        assert_eq!(sent(&f, "UpdateItems")["items"][0], json!({"id": {"value": "z1"}, "name": "PWR_1V8", "copper_settings": {"net": {"name": "+1V8"}, "clearance": {"value_nm": "200000"}}}));
        assert_eq!(sent(&f, "DeleteItems")["item_ids"], json!([{"value": "t1"}]));
        assert_eq!(names(&f)[names(&f).len() - 3..], ["EndCommit", "RefillZones", "SaveDocument"]);
        assert_eq!(sent(&f, "RefillZones")["zones"], json!([]), "deleting a track can affect every pour");
        let f = fake(None);
        go(&f, json!({"ops": [{"set": {"kind": "zone", "net": "+1V8"}, "clearance": 0.2}]})).unwrap();
        assert_eq!(sent(&f, "RefillZones")["zones"], json!([{"value": "z1"}]), "an isolated zone edit still targets that zone");
    }
    #[test] fn a_find_after_a_change_sees_it_and_a_new_symbol_is_placed_by_kicad() {
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}, {"find": {"kind": "footprint", "ref": "R1"}}, {"set": "R9", "value": "x"}]})).unwrap_err();
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "GetItems", "BeginCommit", "UpdateItems", "EndCommit", "GetItems", "RefillZones", "SaveDocument"], "the find committed the move and recovery refilled before saving");
        assert!(out.contains("op 3 (set)") && out.contains("before op 2 (find) were already committed and are saved"), "{out}");
        // report 10: a split answer names where an op outside the commit is kept, too
        let out = go(&fake(None), json!({"ops": [{"netclass": {"name": "USB", "clearance": 0.2}}, {"move": "R1", "by": [1, 0]}, {"find": {"kind": "footprint", "ref": "R1"}}, {"set": "R9", "value": "x"}]})).unwrap_err();
        assert!(out.contains("the later ones were dropped (already applied, not undone: netclass (in the project's net classes))."), "{out}");
        // a symbol: KiCad places it from the library in a dropped commit, and the real one keeps that placement with the asked texts
        let t = json!({"id": {"value": "probe"}, "path": {}, "position": {"x_nm": "1", "y_nm": "2"}, "lib_id": {"library_nickname": "Device", "entry_name": "R"}, "definition": {"items": [1, 2, 3]},
            "reference_field": {"visible": true, "text": {"position": {"x_nm": "5"}, "text": "R"}}, "value_field": {"visible": true, "text": {"position": {"x_nm": "6"}, "text": "R"}}});
        let s = placed(&t, &json!({"lib": "Device:R", "ref": "R7", "value": "1k", "fields": {"MPN": "X"}}));
        assert_eq!((s.get("id"), s["definition"].clone(), s["reference_field"].clone(), text2(&s["value_field"]), text2(&s["user_fields"][0])), (None, json!({"items": [1, 2, 3]}), json!({"visible": true, "text": {"position": {"x_nm": "5"}, "text": "R7"}}), "1k", "X"), "KiCad's whole definition goes back (a symbol that extends another is right only so)");
        // Footprint is KiCad's own field of a symbol, never a user field (which KiCad would not write)
        let s = placed(&t, &json!({"lib": "Device:R", "ref": "R7", "footprint": "Lib:FP", "fields": {"Datasheet": "d"}}));
        assert_eq!((text2(&s["footprint_field"]), text2(&s["datasheet_field"]), s.get("user_fields")), ("Lib:FP", "d", None));
        let f = fake(None); go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R7", "at": [1, 2]}}, {"wire": [[1, 2], [1, 5]]}]}]})).unwrap();
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "BeginCommit", "PlaceSymbolFromLibrary", "EndCommit", "GetSchematicHierarchy", "GetItems", "BeginCommit", "CreateItems", "EndCommit", "SaveDocument"], "placed by KiCad, then the sheet is read once (what the new part would lie over), then the one commit");
        let log = f.log.lock().unwrap(); assert_eq!((log[4].1["action"].clone(), log[9].1["action"].clone(), log[8].1["items"].as_array().unwrap().len()), (json!("CMA_DROP"), json!("CMA_COMMIT"), 2));
        assert_eq!((log[3].1["reference"].clone(), text2(&log[8].1["items"][0]["reference_field"]), log[8].1["items"][0].get("id")), (json!("R7"), "R7", None), "KiCad places it from the library in a commit that is dropped; the real one is that placement");
    }
    #[test] fn issue_1192_delete_after_add_set_of_a_library_and_a_raw_symbol_by_its_library() {
        // add then delete by reference in one call: the add's commit ends first, so the delete reads the document with the new part in it
        let f = fake(None); go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R9", "at": [1, 2]}}]}, {"delete": {"kind": "symbol", "ref": "R1"}}]})).unwrap();
        let n = names(&f); let create = n.iter().position(|x| x == "CreateItems").unwrap(); let del = n.iter().position(|x| x == "DeleteItems").unwrap();
        let log = f.log.lock().unwrap();
        let ended = (create..del).find(|&i| log[i].0 == "EndCommit" && log[i].1["action"] == "CMA_COMMIT"); let read = (create..del).find(|&i| log[i].0 == "GetItems");
        assert!(ended.is_some() && read.is_some() && ended < read, "the add is committed before the delete's read: {n:?}");
        assert_eq!(log[del].1["item_ids"], json!([{"value": "s1"}])); drop(log);
        // a symbol's library is not changed by set: refused, nothing written (an update without its definition would keep the old one)
        let f = fake(None); let e = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"set": ["R1"], "raw": {"definition": {"id": {"library_nickname": "My_Parts", "entry_name": "470R"}}}}]})).unwrap_err();
        assert!(e.contains("not changed by set") && !names(&f).contains(&"UpdateItems".to_string()), "{e}");
        // other raw keys of a symbol still go
        let f = fake(None); go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"set": ["R1"], "raw": {"locked": "LS_LOCKED"}}]})).unwrap(); assert!(names(&f).contains(&"UpdateItems".to_string()));
        // a raw symbol that names its library symbol alone is placed from the library (body, pins, the part's fields), its own keys over that
        let f = fake(None); let out = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"@type": format!("{ST}SchematicSymbolInstance"), "definition": {"id": {"library_nickname": "My_Parts", "entry_name": "470R"}},
            "position": {"x_nm": "10000000", "y_nm": "20000000"}, "reference_field": {"name": "Reference", "text": {"text": "R996"}}, "locked": "LS_LOCKED"}]}]})).unwrap();
        let place = sent(&f, "PlaceSymbolFromLibrary"); assert_eq!((lib_id(&place["lib_id"]), place["reference"].clone(), place["position"].clone()), ("My_Parts:470R".to_string(), json!("R996"), to_xy(10.0, 20.0)));
        let it = sent(&f, "CreateItems")["items"][0].clone();
        assert_eq!((it["definition"]["items"].as_array().map(|a| a.len()), lib_id(&it["definition"]["id"]), text2(&it["reference_field"]), it["locked"].clone(), it.get("id")), (Some(2), "My_Parts:470R".to_string(), "R996", json!("LS_LOCKED"), None));
        assert_eq!(out["results"][0]["created"][0]["pins"], json!({"1": [10.0, 16.0], "2": [10.0, 24.0]}), "it answers with its pins as a symbol entry does");
        // an empty items list asked for is not KiCad's: the definition placed stays whole
        let f = fake(None); go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"@type": format!("{ST}SchematicSymbolInstance"), "definition": {"id": {"library_nickname": "My_Parts", "entry_name": "470R"}, "items": []}, "position": {}, "unit": {"unit": 1}}]}]})).unwrap();
        assert_eq!(sent(&f, "CreateItems")["items"][0]["definition"]["items"].as_array().map(|a| a.len()), Some(2));
        // one that brings its own body goes as it is
        let f = fake(None); go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"@type": format!("{ST}SchematicSymbolInstance"), "definition": {"id": {"library_nickname": "X", "entry_name": "Y"}, "items": [{"item": {}}]}, "position": {}}]}]})).unwrap();
        assert!(!names(&f).contains(&"PlaceSymbolFromLibrary".to_string()));
    }
    #[test] fn an_empty_library_template_is_refused_and_real_symbols_are_not() {
        let w = |t: &str| json!({"item": {"@type": format!("{ST}{t}")}, "unit": {"unit": 1}});
        let d = |items: Value| json!({"definition": {"items": items}});
        assert!(hollow(&d(json!([w("SchematicField"), w("SchematicField")]))), "fields alone");
        assert!(hollow(&d(json!([]))) && hollow(&json!({"definition": {"id": {}}})), "nothing at all");
        assert!(!hollow(&d(json!([w("SchematicPin")]))), "a power symbol: pins only");
        assert!(!hollow(&d(json!([w("SchematicGraphicShape"), w("SchematicField")]))), "a logo or mechanical symbol: a body only");
        assert!(!hollow(&d(json!([w("SchematicText")]))), "text drawn as its body");
        // a multi-unit part: every unit's items are in the definition (unit 2 placed, unit 1's pins and the shared body there too)
        assert!(!hollow(&d(json!([{"item": {"@type": format!("{ST}SchematicPin")}, "unit": {"unit": 1}}, {"item": {"@type": format!("{ST}SchematicGraphicShape")}, "unit": {"unit": 0}}]))));
        // one that extends another comes flattened: the parent's items are its own
        assert!(!hollow(&json!({"definition": {"id": {"entry_name": "AMS1117-3.3"}, "items": [w("SchematicPin"), w("SchematicPin"), w("SchematicPin"), w("SchematicGraphicShape")]}})));
        // bare items are read as wrapped ones; an answer without a definition is not judged
        assert!(hollow(&d(json!([{"@type": format!("{ST}SchematicField")}]))) && !hollow(&d(json!([{"@type": format!("{ST}SchematicPin")}]))) && !hollow(&json!({"position": {}})));
        // kicad_edit refuses it before anything is created, and says what KiCad gave and what works
        let f = fake(None); let e = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Hollow:470R", "ref": "R998", "at": [30, 250]}}]}]})).unwrap_err();
        assert!(e.contains("Hollow:470R") && e.contains("template KiCad placed is empty") && e.contains("only fields (MPN)") && e.contains("source symbol itself") && e.contains("Nothing was saved"), "{e}");
        assert!(!names(&f).contains(&"CreateItems".to_string()) && !names(&f).contains(&"SaveDocument".to_string()));
        assert!(!e.contains("open the project"), "opening KiCad is no sure mend");
        // the same by a raw symbol named by its library alone
        let f = fake(None); let e = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"@type": format!("{ST}SchematicSymbolInstance"), "definition": {"id": {"library_nickname": "Hollow", "entry_name": "470R"}}, "position": {}}]}]})).unwrap_err();
        assert!(e.contains("is empty"), "{e}");
        // a symbol that is fields alone on purpose goes with allow_empty
        let f = fake(None); go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Hollow:Note", "ref": "N1", "at": [1, 1], "allow_empty": true}}]}]})).unwrap();
        assert!(names(&f).contains(&"CreateItems".to_string()));
    }
    #[test] fn a_later_failure_says_what_an_earlier_commit_already_saved() {
        // add, then delete (it ends the add's commit), then an op that fails: the add is committed and saved, and the error says so
        let f = fake(None); let e = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R9", "at": [1, 2]}}]}, {"delete": {"kind": "symbol", "ref": "R1"}}, {"set": ["Q99"], "value": "1k"}]})).unwrap_err();
        assert!(e.starts_with("op 3 (set)") && e.contains("The changes before op 2 (delete) were already committed and are saved; op 2 (delete)'s own and the later ones were dropped"), "{e}");
        assert!(!e.contains("Nothing was saved") && names(&f).contains(&"SaveDocument".to_string()));
        // with save: false the commit stands in KiCad and the error does not call it saved
        let f = fake(None); let e = go_on(&f, "/p/b.kicad_sch", json!({"save": false, "ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R9", "at": [1, 2]}}]}, {"delete": {"kind": "symbol", "ref": "R1"}}, {"set": ["Q99"], "value": "1k"}]})).unwrap_err();
        assert!(e.contains("committed in KiCad (not saved: save is false)") && !names(&f).contains(&"SaveDocument".to_string()), "{e}");
        // a failing save is said as such
        let f = fake(Some("SaveDocument")); let e = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R9", "at": [1, 2]}}]}, {"delete": {"kind": "symbol", "ref": "R1"}}, {"set": ["Q99"], "value": "1k"}]})).unwrap_err();
        assert!(e.contains("the save failed") && e.contains("not on disk"), "{e}");
        // nothing committed before the failure: nothing saved
        let e = go_on(&fake(None), "/p/b.kicad_sch", json!({"ops": [{"set": ["Q99"], "value": "1k"}]})).unwrap_err(); assert!(e.contains("Nothing was saved"), "{e}");
    }
    #[test] fn a_symbols_pins_join_their_nets_and_a_wire_runs_between_pins() {
        // where the pins are: the library's place turned with the symbol (KiCad's angle, y down)
        let sym = |rot: &str| json!({"position": {"x_nm": "10000000", "y_nm": "20000000"}, "transform": {"orientation": rot}, "unit": {"unit": 1}, "definition": {"items": [
            {"item": {"@type": "x.SchematicPin", "number": "1", "name": "A", "position": {"y_nm": "-4000000"}, "orientation": "SPO_DOWN"}, "unit": {"unit": 1}}, {"item": {"@type": "x.SchematicPin", "number": "9", "position": {}, "orientation": "SPO_UP"}, "unit": {"unit": 2}}]}});
        assert_eq!(sym_pins(&sym("SSO_0")), vec![("1".to_string(), "A".to_string(), (10.0, 16.0), (0.0, -1.0))], "the other unit's pin is not this symbol's");
        assert_eq!(sym_pins(&sym("SSO_90"))[0].2, (6.0, 20.0)); assert_eq!(sym_pins(&sym("SSO_90"))[0].3, (-1.0, 0.0));
        // a mirror flips the library drawing before it is turned (Kestrel report 08)
        let mirrored = |rot: &str, k: &str| { let mut s = sym(rot); s["transform"][k] = json!(true); s };
        assert_eq!((sym_pins(&mirrored("SSO_0", "mirror_x"))[0].2, sym_pins(&mirrored("SSO_0", "mirror_x"))[0].3), ((10.0, 24.0), (0.0, 1.0)));
        assert_eq!(sym_pins(&mirrored("SSO_90", "mirror_x"))[0].2, (14.0, 20.0)); assert_eq!(sym_pins(&mirrored("SSO_0", "mirror_y"))[0].2, (10.0, 16.0));
        let b = build(&json!({"symbol": {"lib": "Device:Q", "ref": "Q1", "at": [1, 2], "rot": 90, "mirror": "y"}})).unwrap();
        assert_eq!(b[0]["transform"], json!({"orientation": "SSO_90", "mirror_y": true}));
        assert!(build(&json!({"symbol": {"lib": "Device:Q", "ref": "Q1", "at": [1, 2], "mirror": "z"}})).unwrap_err().contains("mirror"));
        // pins: {pin: net}: a short wire off each pin and the net's power symbol at its end; a net the power library lacks gets a label
        let f = fake(None); let out = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:D", "ref": "D7", "at": [10, 20], "footprint": "L:F", "pins": {"A": "+3V3", "2": "GND"}}}, {"wire": ["D7.1", [14, 10]]}, {"label": {"text": "X", "at": "D7.K"}}]}]})).unwrap();
        let made = sent(&f, "CreateItems"); let items = made["items"].as_array().unwrap();
        let kinds: Vec<&str> = items.iter().map(|i| i["@type"].as_str().unwrap().rsplit('.').next().unwrap()).collect();
        assert_eq!(kinds, ["SchematicSymbolInstance", "SchematicLine", "LocalLabel", "SchematicLine", "SchematicSymbolInstance", "SchematicLine", "SchematicLine", "LocalLabel"]);
        assert_eq!((text2(&items[0]["footprint_field"]), items[1]["start"].clone(), items[1]["end"].clone(), text2(&items[2]), items[2]["position"].clone()), ("L:F", to_xy(10.0, 16.0), to_xy(10.0, 13.46), "+3V3", to_xy(10.0, 13.46)), "pin A (1) is above: its wire goes up 2.54 mm to a label, the power library having no +3V3");
        assert_eq!((items[3]["end"].clone(), items[4]["position"].clone(), text2(&items[4]["reference_field"]), lib_id(&items[4]["definition"]["id"])), (to_xy(10.0, 26.54), to_xy(10.0, 26.54), "#PWR001", "power:GND".to_string()));
        // a wire named by a pin starts on the pin and runs square to the point; a label's place may be a pin
        assert_eq!((items[5]["start"].clone(), items[5]["end"].clone(), items[6]["end"].clone(), items[7]["position"].clone()), (to_xy(10.0, 16.0), to_xy(14.0, 16.0), to_xy(14.0, 10.0), to_xy(10.0, 24.0)));
        // the answer: the part with its pins' places; the rest counted
        assert_eq!(out["results"][0]["created"][0]["pins"], json!({"1": [10.0, 16.0], "2": [10.0, 24.0]}));
        let e = go_on(&fake(None), "/p/b.kicad_sch", json!({"ops": [{"add": [{"wire": ["Q9.1", [1, 1]]}]}]})).unwrap_err(); assert!(e.contains("no symbol `Q9`"), "{e}");
        let e = go_on(&fake(None), "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:D", "ref": "D7", "at": [1, 1], "pins": {"7": "GND"}}}]}]})).unwrap_err(); assert!(e.contains("has no pin `7`: 1, 2"), "{e}");
    }
    #[test] fn a_runtime_with_the_fixed_item_api_gets_the_plain_requests() {
        let add = json!({"ops": [{"add": [{"symbol": {"lib": "Device:D", "ref": "D7", "value": "LED", "at": [10, 20], "footprint": "L:F", "fields": {"MPN": "X"}, "pins": {"2": "GND"}}}]}]});
        // without the capability: KiCad's own placement goes back whole, the footprint in the symbol's own field
        let f = fake(None); go_on(&f, "/p/b.kicad_sch", add.clone()).unwrap(); let it = sent(&f, "CreateItems")["items"][0].clone();
        assert!(it["definition"]["items"].is_array() && text2(&it["footprint_field"]) == "L:F" && it["user_fields"].as_array().unwrap().len() == 1, "{it}");
        // with it: the library id and the texts (Footprint as a field by its name); the placement is still read once, for the pins
        let mut f = fake(None); f.caps = vec![FIELD_FIXES.to_string()]; let out = go_on(&f, "/p/b.kicad_sch", add).unwrap(); let made = sent(&f, "CreateItems"); let it = &made["items"][0];
        assert_eq!((it["definition"].clone(), it.get("footprint_field"), text2(&it["reference_field"]), text2(&it["value_field"])), (json!({"id": {"library_nickname": "Device", "entry_name": "D"}}), None, "D7", "LED"));
        let fields: Vec<(String, String)> = it["user_fields"].as_array().unwrap().iter().map(|x| (x["name"].as_str().unwrap().to_string(), text2(x).to_string())).collect();
        assert_eq!(fields, [("MPN".to_string(), "X".to_string()), ("Footprint".to_string(), "L:F".to_string())]);
        assert!(names(&f).contains(&"PlaceSymbolFromLibrary".to_string()) && out["results"][0]["created"][0]["pins"]["2"] == json!([10.0, 24.0]));
        assert_eq!(lib_id(&made["items"][2]["definition"]["id"]), "power:GND", "the pin's power symbol too, by its library id");
        // a footprint's value: the whole part without its body, or with the capability that one field's text
        let f = fake(None); go(&f, json!({"ops": [{"set": "R1", "value": "1k"}]})).unwrap(); let up = sent(&f, "UpdateItems")["items"][0].clone();
        assert!(up["position"].is_object() && up["reference_field"].is_object());
        let mut f = fake(None); f.caps = vec![FIELD_FIXES.to_string()]; let out = go(&f, json!({"ops": [{"set": ["R1", "R2"], "value": "1k"}, {"set": "C1", "value": "2u", "rot": 90}]})).unwrap();
        let log = f.log.lock().unwrap(); let ups: Vec<&Value> = log.iter().filter(|(t, _)| t == "UpdateItems").map(|(_, m)| m).collect();
        assert_eq!(ups[0]["items"][0], json!({"@type": null, "id": {"value": "id-R1"}, "value_field": {"text": {"text": {"text": "1k"}}}}));
        assert!(ups[1]["items"][0]["position"].is_object(), "a set of more than its texts goes whole");
        assert_eq!(out["results"][0]["updated"][0]["value"], "1k");
    }
    #[test] fn the_answer_says_what_the_edit_added_to_kicads_check() {
        let v = |ty: &str, a: &str| json!({"type": ty, "items": [{"description": a, "pos": {"x": 1.5, "y": 2}}]});
        let before = json!({"violations": [v("clearance", "Track [A]"), v("clearance", "Track [A]")], "unconnected_items": [v("x", "Pad 1 [N] of R1"), v("x", "Pad 1 [M] of R2")]});
        let after = json!({"violations": [v("clearance", "Track [A]"), v("shorting_items", "Via [B]")], "unconnected_items": [v("x", "Pad 1 [M] of R2")]});
        assert_eq!(check_delta(&before, &after, &[]), json!({"by": "KiCad's DRC of the saved board, schematic parity included", "new": ["shorting_items: Via [B] @1.5,2"], "left": 3, "gone": 2}));
        assert_eq!(findings(&json!({"sheets": [{"violations": [v("pin_not_connected", "Symbol U7 Pin 1")]}, {"violations": []}]})), ["pin_not_connected: Symbol U7 Pin 1 @1.5,2"]);
        let many = json!({"violations": (0..15).map(|i| v("clearance", &format!("T{i}"))).collect::<Vec<_>>()});
        let d = check_delta(&json!({}), &many, &[]); assert_eq!((d["new"].as_array().unwrap().len(), d["more"].clone(), d["left"].clone()), (12, json!(3), json!(15)));
        // a refill moves findings about on a large board: the same finding with another length or place is the same one, and one on a net
        // the edit did not work on is counted, not listed
        let u = |a: &str, x: f64| json!({"type": "unconnected_items", "items": [{"description": a, "pos": {"x": x, "y": 1}}]});
        let (b4, aft) = (json!({"unconnected_items": [u("Track [/SCL] on F.Cu, length 2.8500 mm", 1.0)]}), json!({"unconnected_items": [u("Track [/SCL] on F.Cu, length 0.2915 mm", 7.0), u("Zone [GND] on In5.Cu", 2.0), u("Pad 1 [/LED1] of R7", 3.0)]}));
        let d = check_delta(&b4, &aft, &["/LED1".to_string()]); assert_eq!((d["new"].clone(), d["left"].clone(), d.get("gone")), (json!(["unconnected: Pad 1 [/LED1] of R7 @3.0,1"]), json!(3), None), "{d}");
        assert_eq!((d["elsewhere"]["count"].clone(), d["elsewhere"]["first"].clone()), (json!(1), json!(["unconnected: Zone [GND] on In5.Cu @2.0,1"])));
        assert_eq!(check_delta(&b4, &aft, &["R7".to_string()])["new"].as_array().unwrap().len(), 1, "a part by its reference"); assert_eq!(check_delta(&b4, &aft, &[])["new"].as_array().unwrap().len(), 2, "no list: every new finding");
        // the driver: the check runs before the edit and after the save, and only a call that writes and saves is checked
        struct Checked(Fake, Mutex<u32>);
        impl Call for Checked { fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> { self.0.call(ty, msg) }
            fn check<'a>(&'a self) -> Fut<'a> { Box::pin(async move { let mut n = self.1.lock().unwrap(); *n += 1; Ok(if *n == 1 { json!({"violations": []}) } else { json!({"violations": [{"type": "clearance", "items": [{"description": "Track [GND]"}]}]}) }) }) } }
        let c = Checked(fake(None), Mutex::new(0)); let rt = || tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let out = rt().block_on(run(&c, "/p/b.kicad_pcb", &json!({"ops": [{"move": "R1", "by": [1, 0]}]}))).unwrap();
        assert_eq!((out["check"].clone(), *c.1.lock().unwrap()), (json!({"by": "KiCad's DRC of the saved board, schematic parity included", "new": [], "left": 1, "elsewhere": {"count": 1, "first": ["clearance: Track [GND]"], "note": "on items this edit did not work on: a refill or the file's first save moves such findings about; they are this edit's only if its copper cut a pour there"}}), 2), "R1 was moved: a finding that does not name R1 is set apart, not hidden");
        let c = Checked(fake(None), Mutex::new(0)); let out = rt().block_on(run(&c, "/p/b.kicad_pcb", &json!({"ops": [{"find": "footprint"}]}))).unwrap(); assert_eq!((out.get("check"), *c.1.lock().unwrap()), (None, 0));
        let c = Checked(fake(None), Mutex::new(0)); rt().block_on(run(&c, "/p/b.kicad_pcb", &json!({"ops": [{"move": "R1", "by": [1, 0]}], "check": false}))).unwrap(); assert_eq!(*c.1.lock().unwrap(), 0);
        // a before-list the background check kept without the library checks asks the after the same size: a library finding the
        // board already had is not the edit's new one, and the schematic's sheets are gone through too
        let mut after = json!({"violations": [v("clearance", "Track [A]"), v("lib_footprint_mismatch", "Footprint U3")], "unconnected_items": [v("lib_footprint_issues", "Footprint U4")]});
        library_free(&mut after, "drc");
        assert_eq!(after["violations"].as_array().unwrap().len(), 1); assert_eq!(after["unconnected_items"].as_array().unwrap().len(), 0, "{after}");
        let mut sch = json!({"sheets": [{"violations": [v("label_dangling", "L1"), v("lib_symbol_issues", "D2")]}]});
        library_free(&mut sch, "erc");
        assert_eq!(sch["sheets"][0]["violations"].as_array().unwrap().len(), 1, "{sch}");
        let mut clean = json!({"violations": [v("clearance", "Track [A]")]});
        library_free(&mut clean, "drc");
        assert_eq!(clean["violations"].as_array().unwrap().len(), 1, "nothing of the board's own findings goes");
    }
    /// Route.budget: an explicit budget wins over the default route limit (it was capped at 60 s before), clamped to 300 s (or to a
    /// longer configured route limit) and to what the call has left; without one, the default limit.
    #[test] fn an_explicit_route_budget_wins_over_the_default_limit() {
        let s = std::time::Duration::from_secs;
        assert_eq!(route_budget(Some(150.0), s(60), s(200)), s(150));
        assert_eq!(route_budget(None, s(60), s(200)), s(60));
        assert_eq!(route_budget(Some(10.0), s(60), s(200)), s(10));
        assert_eq!(route_budget(Some(400.0), s(60), s(1000)), s(300));
        assert_eq!(route_budget(Some(150.0), s(60), s(100)), s(100));
        assert_eq!(route_budget(Some(-3.0), s(60), s(100)), s(0)); assert_eq!(route_budget(Some(f64::NAN), s(60), s(100)), s(0));
        // a route limit configured past 300 s (BACKPLANE_KEDIT_ROUTE_TIMEOUT_SECS) is not lowered by an explicit budget
        assert_eq!(route_budget(Some(600.0), s(900), s(1800)), s(600)); assert_eq!(route_budget(Some(1200.0), s(900), s(1800)), s(900));
        assert_eq!(route_budget(None, s(900), s(500)), s(500));
        // a route limit lowered below 60 s is the limit without a budget only: an explicit budget still wins, bounded by what total leaves
        assert_eq!(route_budget(Some(150.0), s(20), s(200)), s(150)); assert_eq!(route_budget(None, s(20), s(200)), s(20));
    }
    /// Route.budget: a long job answers with its finished copper instead of being killed whole (the 2026-11-23 run's first route call
    /// ran past the tool limit and saved nothing). A budget of 0 is out at once, deterministically: the net is named `unrouted`, the
    /// answer says `budgeted`, and nothing was created.
    #[test] fn a_route_with_no_budget_left_names_its_nets_and_creates_nothing() {
        let mut f = fake(None); f.board_rules = true;
        let out = go(&f, json!({"ops": [{"route": "GND", "budget": 0}], "save": false})).unwrap();
        let r = &out["results"][0];
        assert_eq!(r["budgeted"], json!(true), "{out}");
        assert_eq!(r["unrouted"], json!(["GND"]));
        assert_eq!(r["routed"], json!([]));
        assert_eq!(r["budget_s"], json!(0.0)); assert!(r["note"].as_str().unwrap().contains("budget ran out"), "{}", r["note"]);
        assert!(!names(&f).iter().any(|n| n == "BeginCommit" || n == "CreateItems" || n == "SaveDocument"), "a budget cut before the first net creates nothing: {:?}", names(&f));
    }
    /// Check.kedit: a planned track's clearances answered against the board's own numbers, before anything is created.
    /// (the fixture's GND track runs (146.2, 112.4) - (153.8, 112.4), 0.2 wide, on F.Cu)
    #[test] fn the_check_op_says_what_a_planned_track_would_violate() {
        let mut f = fake(None); f.board_rules = true;
        // 0.10 between the surfaces (centres 0.3 apart, radii 0.1 + 0.1): a violation naming the GND track, at the nearest point
        let out = go(&f, json!({"ops": [{"check": {"tracks": [
            {"a": [147.0, 112.7], "b": [152.0, 112.7], "width": 0.2, "net": "/SDA", "layer": "F.Cu"},
            {"a": [147.0, 120.0], "b": [152.0, 120.0], "width": 0.2, "net": "/SDA", "layer": "F.Cu"}]}}]})).unwrap();
        let rows = out["results"][0]["checks"].as_array().unwrap_or_else(|| panic!("{out}"));
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0]["what"].clone(), rows[0]["net"].clone(), rows[0]["layer"].clone()), (json!("track"), json!("/SDA"), json!("F.Cu")));
        assert!(!rows[0]["ok"].as_bool().unwrap(), "{}", rows[0]);
        let v = &rows[0]["violations"][0];
        assert_eq!(v["against"], "track [GND]");
        assert_eq!(v["need"], json!(0.15), "/SDA has no class: the board's minimum");
        assert!((v["actual"].as_f64().unwrap() - 0.10).abs() < 0.01, "{v}");
        assert!((v["at"][1].as_f64().unwrap() - 112.6).abs() < 0.02, "the nearest point on the planned track: {v}");
        assert!(rows[1]["ok"].as_bool().unwrap(), "{}", rows[1]);
        assert_eq!(rows[1]["clearance"], json!(0.15));
        // the width comes from the net's class when the check gives none (none here): said, and refused without one
        let e = go(&f, json!({"ops": [{"check": {"tracks": [{"a": [0, 0], "b": [1, 0], "net": "/X", "layer": "F.Cu"}]}}]})).unwrap_err();
        assert!(e.contains("no track width"), "{e}");
        // a via's copper over the trace: 0.0 apart, said with the place
        let out = go(&f, json!({"ops": [{"check": {"vias": [{"at": [150.0, 112.4], "size": 0.6, "net": "/SDA"}, {"at": [150.0, 118.0], "size": 0.6, "net": "/SDA"}]}}]})).unwrap();
        let rows = out["results"][0]["checks"].as_array().unwrap();
        assert!(!rows[0]["ok"].as_bool().unwrap()); assert_eq!(rows[0]["violations"][0]["actual"], json!(0.0));
        assert!(rows[1]["ok"].as_bool().unwrap(), "{}", rows[1]);
        // a read-only op: no commit, no save, nothing written
        assert!(!names(&f).iter().any(|n| n == "BeginCommit" || n == "SaveDocument"), "{:?}", names(&f));
    }
    #[test] fn raw_commands_run_in_order_with_the_document_filled_in() {
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"ipc": {"type": "GetNets", "message": {"board": "$doc"}}}, {"ipc": {"type": "kiapi.board.commands.CreateItems", "message": {"header": {"document": "$doc"}, "items": [{"@type": "x"}]}}}], "save": false})).unwrap();
        assert_eq!(out, json!({"results": [{}, {"created_items": ["new-0"]}]}));
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "GetNets", "BeginCommit", "CreateItems", "EndCommit"]);
        assert_eq!(sent(&f, "GetNets")["board"]["board_filename"], "b.kicad_pcb");
    }

    #[test] fn schematic_quality_lint_flags_wall_of_labels_and_stays_quiet_when_wired_and_boxed() {
        // Wall-of-labels sheet: 4 components, 8 labels, only 2.54 mm stub wires ending at labels/power symbols, 0 connecting wires, 0 boxes.
        let wall_sheet = r##"(kicad_sch
            (symbol (lib_id "MCU:U") (at 50 50 0) (property "Reference" "U1"))
            (symbol (lib_id "Device:R") (at 80 50 0) (property "Reference" "R1"))
            (symbol (lib_id "Device:C") (at 90 50 0) (property "Reference" "C1"))
            (symbol (lib_id "Device:C") (at 100 50 0) (property "Reference" "C2"))
            (symbol (lib_id "power:GND") (at 90 56 0) (property "Reference" "#PWR001"))
            (wire (pts (xy 80 48) (xy 80 45.46)))
            (label "SDA" (at 80 45.46 0))
            (wire (pts (xy 80 52) (xy 80 54.54)))
            (label "SCL" (at 80 54.54 0))
            (wire (pts (xy 90 48) (xy 90 45.46)))
            (label "+3V3" (at 90 45.46 0))
            (wire (pts (xy 90 53.46) (xy 90 56)))
            (label "CS" (at 50 40 0))
            (label "SCK" (at 50 42 0))
            (label "MOSI" (at 50 44 0))
            (label "MISO" (at 50 46 0))
        )"##.to_string();
        let f = Fake { texts: Some(vec![wall_sheet]), ..fake(None) };
        let out = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R2", "at": [110, 50]}}]}]})).unwrap();
        let lint = out.get("schematic_lint").expect("wall-of-labels should emit schematic_lint");
        let warnings: Vec<&str> = lint["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(warnings.iter().any(|w| w.contains("Wall-of-labels schematic detected")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("No subcircuit boxes detected")), "{warnings:?}");
        assert_eq!(lint["stats"]["components"], 4);
        assert_eq!(lint["stats"]["connecting_wires"], 0);
        assert_eq!(lint["stats"]["stub_wires"], 4);
        assert_eq!(lint["stats"]["labels"], 7);
        assert_eq!(lint["stats"]["boxes"], 0);
        assert!(lint["next"].as_str().unwrap().contains("kicad-schematic"));

        // Properly wired and boxed schematic: real connecting wires between pins + KiCad rectangle subcircuit box.
        let good_sheet = r##"(kicad_sch
            (rectangle (start 40 35) (end 115 70))
            (symbol (lib_id "MCU:U") (at 50 50 0) (property "Reference" "U1"))
            (symbol (lib_id "Device:R") (at 70 50 0) (property "Reference" "R1"))
            (symbol (lib_id "Device:C") (at 85 50 0) (property "Reference" "C1"))
            (symbol (lib_id "Device:C") (at 95 50 0) (property "Reference" "C2"))
            (symbol (lib_id "power:GND") (at 85 60 0) (property "Reference" "#PWR001"))
            (wire (pts (xy 55 50) (xy 70 50)))
            (wire (pts (xy 55 52.54) (xy 85 52.54) (xy 85 50)))
            (wire (pts (xy 85 55) (xy 95 55)))
            (wire (pts (xy 85 55) (xy 85 60)))
            (wire (pts (xy 55 47.46) (xy 70 47.46)))
            (label "SPI_MOSI" (at 110 47.46 0))
        )"##.to_string();
        let f_good = Fake { texts: Some(vec![good_sheet]), ..fake(None) };
        let out_good = go_on(&f_good, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R2", "at": [110, 50]}}]}]})).unwrap();
        assert!(out_good.get("schematic_lint").is_none(), "properly wired & boxed schematic must not warn: {out_good}");

        // Fallback when sheet_texts() is unavailable (including save: false): bulk pins:{...} dump (>= 3 symbols, >= 6 pin stubs, 0 explicit wires) warns, while 1 IC with 6 pins stays quiet.
        let stats_none = SchQualityStats::default();
        let fallback = sch_quality_lint(&stats_none, 3, 6, 0).expect("bulk pin stub fallback should warn");
        assert!(fallback["warnings"][0].as_str().unwrap().contains("Bulk pin-label dump detected"), "{fallback}");
        assert!(sch_quality_lint(&stats_none, 1, 6, 0).is_none(), "single IC with 6 pins should not warn");
        assert!(sch_quality_lint(&stats_none, 3, 6, 1).is_none(), "explicit wire suppresses fallback bulk-stub warning");

        let f_unsaved = fake(None);
        let out_unsaved = go_on(&f_unsaved, "/p/b.kicad_sch", json!({
            "save": false,
            "ops": [{"add": [
                {"symbol": {"lib": "Device:R", "ref": "R1", "at": [10, 20], "pins": {"1": "A", "2": "B"}}},
                {"symbol": {"lib": "Device:R", "ref": "R2", "at": [20, 20], "pins": {"1": "C", "2": "D"}}},
                {"symbol": {"lib": "Device:R", "ref": "R3", "at": [30, 20], "pins": {"1": "E", "2": "F"}}}
            ]}]
        })).unwrap();
        assert!(out_unsaved["schematic_lint"]["warnings"][0].as_str().unwrap().contains("Bulk pin-label dump detected"), "{out_unsaved}");
    }

    #[test] fn schematic_edit_surfaces_geometry_and_text_overlaps_on_add_and_move() {
        let overlap_sheet = r##"(kicad_sch
            (paper "A4")
            (lib_symbols
                (symbol "Device:R"
                    (symbol "R_0_1" (rectangle (start -1.016 2.54) (end 1.016 -2.54)))
                    (symbol "R_1_1"
                        (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))
                        (pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2"))
                    )
                )
            )
            (rectangle (start 40 30) (end 120 90))
            (symbol (lib_id "Device:R") (at 60 60 0) (unit 1)
                (property "Reference" "R1" (at 62 59 0) (effects (font (size 1.27 1.27))))
                (property "Value" "10k" (at 62 62 0) (effects (font (size 1.27 1.27))))
            )
            (symbol (lib_id "Device:R") (at 60.5 60 0) (unit 1)
                (property "Reference" "R2" (at 62.1 59 0) (effects (font (size 1.27 1.27))))
                (property "Value" "10k" (at 66 62 0) (effects (font (size 1.27 1.27))))
            )
        )"##.to_string();

        // Emits geometry findings on `add`.
        let f_add = Fake { texts: Some(vec![overlap_sheet.clone()]), ..fake(None) };
        let out_add = go_on(&f_add, "/p/b.kicad_sch", json!({"ops": [{"add": [{"symbol": {"lib": "Device:R", "ref": "R2", "at": [60.5, 60]}}]}]})).unwrap();
        let geom = &out_add["schematic_lint"]["geometry"];
        assert!(geom["counts"]["symbol_overlaps"].as_u64().unwrap() >= 1, "{out_add}");
        assert!(geom["counts"]["text_overlaps"].as_u64().unwrap() >= 1, "{out_add}");

        // Also emits geometry findings on `move` / `set` (even without `add`).
        let f_move = Fake { texts: Some(vec![overlap_sheet]), ..fake(None) };
        let out_move = go_on(&f_move, "/p/b.kicad_sch", json!({"ops": [{"move": "R1", "by": [0.5, 0]}]})).unwrap();
        let warnings: Vec<&str> = out_move["schematic_lint"]["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(warnings.iter().any(|w| w.contains("Symbol overlap") && w.contains("R1") && w.contains("R2")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("Text overlap") && w.contains("R1 ref") && w.contains("R2 ref")), "{warnings:?}");

        // Clean schematic omits `schematic_lint`.
        let clean_sheet = r##"(kicad_sch
            (paper "A4")
            (lib_symbols
                (symbol "Device:R"
                    (symbol "R_0_1" (rectangle (start -1.016 2.54) (end 1.016 -2.54)))
                    (symbol "R_1_1"
                        (pin passive line (at 0 3.81 270) (length 1.27) (name "~") (number "1"))
                        (pin passive line (at 0 -3.81 90) (length 1.27) (name "~") (number "2"))
                    )
                )
            )
            (rectangle (start 40 30) (end 120 90))
            (symbol (lib_id "Device:R") (at 60 60 0) (unit 1)
                (property "Reference" "R1" (at 62.5 59 0) (effects (font (size 1.27 1.27)) (justify left)))
                (property "Value" "10k" (at 62.5 62 0) (effects (font (size 1.27 1.27)) (justify left)))
            )
            (symbol (lib_id "Device:R") (at 85 60 0) (unit 1)
                (property "Reference" "R2" (at 87.5 59 0) (effects (font (size 1.27 1.27)) (justify left)))
                (property "Value" "10k" (at 87.5 62 0) (effects (font (size 1.27 1.27)) (justify left)))
            )
        )"##.to_string();
        let f_clean = Fake { texts: Some(vec![clean_sheet]), ..fake(None) };
        let out_clean = go_on(&f_clean, "/p/b.kicad_sch", json!({"ops": [{"move": "R1", "by": [0, 0]}]})).unwrap();
        assert!(out_clean.get("schematic_lint").is_none(), "clean schematic should emit no lint: {out_clean}");
    }

    #[test] fn new_ops_parse_and_serialize_ipc_messages() {
        // full_type completions
        assert_eq!(full_type("ReloadLibrary"), "kiapi.common.commands.ReloadLibrary");
        assert_eq!(full_type("LoadAllLibraries"), "kiapi.common.commands.LoadAllLibraries");
        assert_eq!(full_type("GetLibraryStatuses"), "kiapi.common.commands.GetLibraryStatuses");
        assert_eq!(full_type("SetPageSettings"), "kiapi.common.commands.SetPageSettings");
        assert_eq!(full_type("GetPageSettings"), "kiapi.common.commands.GetPageSettings");
        assert_eq!(full_type("RevertDocument"), "kiapi.common.commands.RevertDocument");

        // reload_library_msg
        assert_eq!(reload_library_msg(&json!(true), true).unwrap(), ("kiapi.common.commands.LoadAllLibraries".into(), json!({})));
        assert_eq!(reload_library_msg(&json!("all"), false).unwrap(), ("kiapi.common.commands.LoadAllLibraries".into(), json!({})));
        assert_eq!(reload_library_msg(&json!({"all": true, "type": "symbol"}), true).unwrap(), ("kiapi.common.commands.LoadAllLibraries".into(), json!({"type": ["LT_SYMBOL"]})));
        assert_eq!(reload_library_msg(&json!("MyLib"), false).unwrap(), ("kiapi.common.commands.ReloadLibrary".into(), json!({"type": "LT_SYMBOL", "scope": "LTS_PROJECT", "nickname": ["MyLib"]})));
        assert_eq!(reload_library_msg(&json!(["A", "B"]), true).unwrap(), ("kiapi.common.commands.ReloadLibrary".into(), json!({"type": "LT_FOOTPRINT", "scope": "LTS_PROJECT", "nickname": ["A", "B"]})));
        assert_eq!(reload_library_msg(&json!({"type": "footprint", "scope": "project", "nickname": "Local"}), false).unwrap(),
            ("kiapi.common.commands.ReloadLibrary".into(), json!({"type": "LT_FOOTPRINT", "scope": "LTS_PROJECT", "nickname": ["Local"]})));
        assert_eq!(reload_library_msg(&json!({"type": "symbol", "scope": "project"}), true).unwrap(),
            ("kiapi.common.commands.ReloadLibrary".into(), json!({"type": "LT_SYMBOL", "scope": "LTS_PROJECT"})));
        assert!(reload_library_msg(&json!(false), true).is_err());
        assert!(reload_library_msg(&json!([]), true).is_err());

        // import_netlist_spec & import_netlist_msg
        let doc = json!({"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb"});
        let s1 = import_netlist_spec(&json!(true), "/p/b.kicad_pcb").unwrap();
        assert_eq!(s1.schematic.as_deref(), Some("/p/b.kicad_sch"));
        assert_eq!(s1.netlist, None);
        let s2 = import_netlist_spec(&json!({"netlist": "/p/b.net", "delete_extra_footprints": true, "update_footprints": true, "match_mode": "reference", "dry_run": true}), "/p/b.kicad_pcb").unwrap();
        assert_eq!(import_netlist_msg(&s2, &doc, "/p/b.net"), json!({
            "board": doc, "netlist_path": "/p/b.net", "dry_run": true, "match_mode": "NMM_REFERENCE",
            "delete_extra_footprints": true, "update_footprints": true
        }));
        assert!(import_netlist_spec(&json!({"match_mode": "bogus"}), "/p/b.kicad_pcb").is_err());

        // page_settings_msg
        assert_eq!(page_size_enum("USLetter").unwrap(), "PS_US_LETTER");
        assert_eq!(page_size_enum("ANSI-B").unwrap(), "PS_ANSI_B");
        assert_eq!(page_size_enum("a3").unwrap(), "PS_A3");
        assert!(page_size_enum("B5").is_err());
        let ps = page_settings_msg(&json!({"size": "A3", "orientation": "portrait"}), &json!({"page_size": "PS_A4", "drawing_sheet": "custom.kicad_wks"})).unwrap();
        assert_eq!(ps, json!({"page_size": "PS_A3", "orientation": "PO_PORTRAIT", "drawing_sheet": "custom.kicad_wks"}));
        let ps_user = page_settings_msg(&json!({"user_size": [300, 200], "portrait": false}), &json!({})).unwrap();
        assert_eq!(ps_user, json!({"page_size": "PS_USER", "user_page_size": {"x_nm": "300000000", "y_nm": "200000000"}, "orientation": "PO_LANDSCAPE"}));

        // title_block_msg
        let tb = title_block_msg(
            &json!({"title": "Main Board", "rev": "2.0", "date": "2026-12-02", "comments": ["Line 1", "Line 2"], "comment9": "Footer"}),
            &json!({"title": "Old", "company": "Acme"}),
        ).unwrap();
        assert_eq!(tb, json!({"title": "Main Board", "revision": "2.0", "date": "2026-12-02", "company": "Acme", "comment1": "Line 1", "comment2": "Line 2", "comment9": "Footer"}));
        let tb_map = title_block_msg(&json!({"comments": {"3": "Three"}}), &json!({"comment1": "One"})).unwrap();
        assert_eq!(tb_map, json!({"comment1": "One", "comment3": "Three"}));
        assert!(title_block_msg(&json!({"comments": {"10": "Bad"}}), &json!({})).is_err());
        assert!(title_block_msg(&json!({}), &json!({})).is_err());

        // place_footprint_msg
        let (msg, post) = place_footprint_msg(
            &json!({"lib": "Resistor_SMD:R_0603_1608Metric", "at": [10.5, 20.25], "rot": 90, "layer": "B.Cu", "ref": "R10", "value": "4.7k", "fields": {"MPN": "RC0603"}}),
            json!({"document": doc}),
        ).unwrap();
        assert_eq!(msg, json!({
            "header": {"document": doc},
            "lib_id": {"library_nickname": "Resistor_SMD", "entry_name": "R_0603_1608Metric"},
            "position": {"x_nm": "10500000", "y_nm": "20250000"},
            "layer": "BL_B_Cu",
            "orientation": {"value_degrees": 90.0}
        }));
        assert_eq!(Value::Object(post), json!({"ref": "R10", "value": "4.7k", "fields": {"MPN": "RC0603"}}));
        assert!(place_footprint_msg(&json!({"lib": "NoColon", "at": [0, 0]}), json!({})).is_err());

        // writes() classification
        assert!(!writes(&json!([{"reload_library": "MyLib"}])));
        assert!(!writes(&json!([{"import_netlist": {"dry_run": true}}])));
        assert!(writes(&json!([{"import_netlist": true}])));
        assert!(writes(&json!([{"page_settings": "A3"}])));
        assert!(writes(&json!([{"title_block": {"rev": "1.0"}}])));
        assert!(writes(&json!([{"place_footprint": {"lib": "A:B", "at": [1, 2]}}])));
        assert!(writes(&json!([{"revert": true}])));
        assert!(writes(&json!([{"close": true}])));
    }

    #[test] fn shape_find_set_delete_use_the_same_kiid() {
        let f = fake(None);
        let result = go_on(&f, "/p/b.kicad_pcb", json!({"ops":[
            {"find":{"kind":"shape","layer":"Edge.Cuts"}},
            {"set":{"kind":"shape","id":["edge1"]},"width":0.25},
            {"delete":{"kind":"shape","id":"edge1"}}
        ]})).unwrap();
        assert!(result.to_string().contains("edge1"));
        assert_eq!(sent(&f,"UpdateItems")["items"][0]["shape"]["attributes"]["stroke"]["width"]["value_nm"], "250000");
        assert_eq!(sent(&f,"DeleteItems")["item_ids"],json!([{"value":"edge1"}]));
    }
    #[test] fn reload_only_falls_back_for_missing_implicit_project_names() {
        assert!(reload_library_msg(&json!({"scope":"both"}), true).is_err());
        let f = fake(None);
        let err = go(&f, json!({"ops":[{"reload_library":{"nickname":"GlobalOnly","scope":"project"}}]})).unwrap_err();
        assert!(err.contains("LCS_NOT_FOUND"), "{err}");
        assert_eq!(names(&f).iter().filter(|t| *t == "ReloadLibrary").count(), 1);
        for names in [json!("Missing"), json!(["Local", "Missing"])] {
            let err = go(&fake(None), json!({"ops":[{"reload_library":names}]})).unwrap_err();
            assert!(err.contains("LCS_NOT_FOUND") && err.contains("Missing"), "{err}");
        }
        let f = fake(None);
        go_on(&f, "/p/b.kicad_sch", json!({"ops":[
            {"reload_library":{"nickname":"GlobalOnly"}},

            {"reload_library":["Local","GlobalOnly"]}
        ]})).unwrap();
        let scopes = f.log.lock().unwrap().iter().filter(|(t,_)| t.ends_with("ReloadLibrary")).map(|(_,m)| m["scope"].clone()).collect::<Vec<_>>();
        assert_eq!(json!(scopes), json!(["LTS_PROJECT","LTS_GLOBAL","LTS_PROJECT","LTS_PROJECT","LTS_PROJECT","LTS_GLOBAL"]));
    }
    #[test] fn reload_library_and_import_netlist_drive_ipc() {
        // reload_library alone does not save or begin a commit
        let f = fake(None);
        let out = go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"reload_library": "Custom_Sym"}, {"reload_library": true}]})).unwrap();
        assert_eq!(out["results"][0]["reloaded"], json!(["Custom_Sym"]));
        assert_eq!(out["results"][1]["reloaded"], json!("all"));
        assert!(out.get("saved").is_none());
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "ReloadLibrary", "LoadAllLibraries"]);
        assert_eq!(sent(&f, "ReloadLibrary"), json!({"type": "LT_SYMBOL", "scope": "LTS_PROJECT", "nickname": ["Custom_Sym"]}));

        // import_netlist directly from matching schematic exports via kicad-cli then calls ImportNetlist, refills zones, and saves
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"import_netlist": {"delete_extra_footprints": true, "update_footprints": true}}]})).unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_pcb");
        assert_eq!(out["results"][0]["imported"], "/p/b.kicad_sch");
        assert_eq!(out["results"][0]["new_footprint_count"], 2);
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "export_netlist", "ImportNetlist", "RefillZones", "SaveDocument"]);
        let imp = sent(&f, "ImportNetlist");
        assert_eq!(imp["netlist_path"], "/p/b.kicad_sch.exported.net");
        assert_eq!(imp["delete_extra_footprints"], true);
        assert_eq!(imp["update_footprints"], true);

        // import_netlist with explicit .net file skips export_netlist; dry_run skips RefillZones and SaveDocument
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"import_netlist": {"netlist": "/p/custom.net", "dry_run": true}}]})).unwrap();
        assert_eq!(out["results"][0]["dry_run"], true);
        assert!(out.get("saved").is_none());
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "ImportNetlist"]);
        assert_eq!(sent(&f, "ImportNetlist")["netlist_path"], "/p/custom.net");

        // import_netlist refused on a schematic
        let f = fake(None);
        assert!(go_on(&f, "/p/b.kicad_sch", json!({"ops": [{"import_netlist": true}]})).unwrap_err().contains("board (.kicad_pcb)"));
    }

    #[test] fn page_settings_title_block_and_place_footprint_drive_ipc() {
        // page_settings + title_block merge with current values and save
        let f = fake(None);
        let out = go_on(&f, "/p/b.kicad_sch", json!({"ops": [
            {"page_settings": {"size": "A3", "orientation": "portrait"}},
            {"title_block": {"title": "Sensor Board", "rev": "1.2", "comments": ["Rev note"]}}
        ]})).unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_sch");
        assert_eq!(sent(&f, "SetPageSettings")["page_settings"], json!({"page_size": "PS_A3", "orientation": "PO_PORTRAIT"}));
        assert_eq!(sent(&f, "SetTitleBlockInfo")["title_block"], json!({"title": "Sensor Board", "revision": "1.2", "company": "Old Co", "comment1": "Rev note"}));
        assert!(sent(&f, "RefillZones").is_null(), "schematic title edits never refill board copper");

        // place_footprint places from library, commits the staged footprint before updating ref/value (P3-1), refills zones, and saves
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"place_footprint": {"lib": "R_SMD:R_0603", "at": [12.5, 34.0], "rot": 90, "layer": "F.Cu", "ref": "R42", "value": "10k"}}]})).unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_pcb");
        assert_eq!(out["results"][0]["placed"][0]["ref"], "R42");
        assert_eq!(out["results"][0]["placed"][0]["value"], "10k");
        assert_eq!(out["results"][0]["placed"][0]["at"], json!([12.5, 34.0]));
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "BeginCommit", "PlaceFootprintFromLibrary", "EndCommit", "BeginCommit", "UpdateItems", "EndCommit", "RefillZones", "SaveDocument"]);
        let pf = sent(&f, "PlaceFootprintFromLibrary");
        assert_eq!(pf["lib_id"], json!({"library_nickname": "R_SMD", "entry_name": "R_0603"}));
        assert_eq!(pf["orientation"], json!({"value_degrees": 90.0}));
        assert_eq!(pf["layer"], json!("BL_F_Cu"));

        // place_footprint waits for a loading library just like swap
        let f = with_libs(vec![LibRow { kind: "LT_FOOTPRINT", nick: "A", before: "LLS_LOADING", after: "LLS_LOADED", at: 5, has: &["X"] }]);
        let out = go(&f, json!({"ops": [{"place_footprint": {"lib": "A:X", "at": [1, 2], "ref": "U9"}}]})).unwrap();
        assert_eq!(out["results"][0]["placed"][0]["ref"], "U9");
        assert_eq!(polls(&f), 5);

        // place_footprint refused on schematic
        assert!(go_on(&fake(None), "/p/b.kicad_sch", json!({"ops": [{"place_footprint": {"lib": "A:X", "at": [1, 2]}}]})).unwrap_err().contains("board (.kicad_pcb)"));
    }

    #[test] fn revert_and_close_respect_headless_and_embedded_safety() {
        // revert in embedded KiCad sends RevertDocument and does not save
        let mut f = fake(None);
        f.served = Some(crate::files::kicad::ipc::EMBEDDED);
        let out = go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}, {"revert": true}]})).unwrap();
        assert_eq!(out["results"][1]["reverted"], "/p/b.kicad_pcb");
        assert!(out.get("saved").is_none());
        assert_eq!(sent(&f, "EndCommit")["action"], "CMA_DROP");
        assert!(names(&f).contains(&"RevertDocument".to_string()));
        assert!(!names(&f).contains(&"SaveDocument".to_string()));

        // revert in headless KiCad reloads via CloseDocument + OpenDocument
        let mut f = fake(None);
        f.served = Some(crate::files::kicad::ipc::HEADLESS);
        let out = go(&f, json!({"ops": [{"revert": true}]})).unwrap();
        assert_eq!(out["results"][0]["reverted"], "/p/b.kicad_pcb");
        assert_eq!(names(&f), ["GetOpenDocuments", "OpenDocument", "CloseDocument", "OpenDocument"]);

        // close in headless KiCad when already closed does not open the document
        let f = fake(None);
        let out = go(&f, json!({"ops": [{"close": true}]})).unwrap();
        assert_eq!(out["results"][0], json!({"closed": "/p/b.kicad_pcb", "already_closed": true}));
        assert_eq!(names(&f), ["GetOpenDocuments"]);

        // close in headless KiCad when open sends CloseDocument and skips SaveDocument
        let f = fake(None);
        *f.open.lock().unwrap() = true;
        let out = go(&f, json!({"ops": [{"close": true}]})).unwrap();
        assert_eq!(out["results"][0], json!({"closed": "/p/b.kicad_pcb"}));
        assert!(out.get("saved").is_none());
        assert_eq!(names(&f), ["GetOpenDocuments", "CloseDocument"]);

        // ops after close are refused
        let f = fake(None);
        *f.open.lock().unwrap() = true;
        assert!(go(&f, json!({"ops": [{"close": true}, {"find": "footprint"}]})).unwrap_err().contains("document was closed"));

        // close is refused in the person's embedded GUI KiCad
        let mut f = fake(None);
        *f.open.lock().unwrap() = true;
        f.served = Some(crate::files::kicad::ipc::EMBEDDED);
        assert!(go(&f, json!({"ops": [{"close": true}]})).unwrap_err().contains("not allowed in the person's open KiCad"));
        assert!(!names(&f).contains(&"CloseDocument".to_string()));
    }

    #[test] fn giant_ipc_response_is_capped_well_below_token_limit() {
        // Simulate an ~850 KB raw GetItems response (like an 80-footprint board dump).
        let big_pad_blob = "P".repeat(9_000);
        let items: Vec<Value> = (0..90).map(|i| json!({
            "@type": format!("{BT}FootprintInstance"),
            "id": {"value": format!("fp-{i}")},
            "position": {"x_nm": format!("{}", i * 1_000_000), "y_nm": "2000000"},
            "orientation": {"value_degrees": 0.0},
            "layer": "BL_F_Cu",
            "reference_field": {"text": {"text": {"text": format!("U{i}")}}},
            "value_field": {"text": {"text": {"text": "IC"}}},
            "definition": {"items": [{"@type": format!("{BT}Pad"), "blob": big_pad_blob}]}
        })).collect();
        let raw_msg = json!({"header": {}, "items": items});
        let raw_len = serde_json::to_string(&raw_msg).unwrap().len();
        assert!(raw_len > 800_000, "fixture should simulate >800 KB payload, got {raw_len}");

        let shrunk = brief(raw_msg.clone());
        let shrunk_len = serde_json::to_string(&shrunk).unwrap().len();
        assert!(shrunk_len <= RESPONSE_MAX_CHARS, "brief() must cap giant IPC payload, got {shrunk_len}");
        assert_eq!(shrunk["items_total"], 90);
        assert!(shrunk["items_truncated"].as_u64().unwrap() > 0);
        assert!(shrunk["items"].as_array().unwrap().len() <= CAP_ITEMS);

        // Also verify full run() with a giant ipc op stays well under RESPONSE_MAX_CHARS.
        struct GiantIpc(Value);
        impl Call for GiantIpc {
            fn call<'a>(&'a self, ty: &'a str, _msg: Value) -> Fut<'a> {
                let payload = self.0.clone();
                Box::pin(async move {
                    Ok(match ty.rsplit('.').next().unwrap_or("") {
                        "GetOpenDocuments" => json!({"documents": [{"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}]}),
                        "GetItems" => payload,
                        _ => json!({}),
                    })
                })
            }
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let out = rt.block_on(run(&GiantIpc(raw_msg), "/p/b.kicad_pcb", &json!({"ops": [{"ipc": {"type": "GetItems", "message": {"header": {"document": "$doc"}}}}]}))).unwrap();
        let out_len = serde_json::to_string(&out).unwrap().len();
        assert!(out_len <= RESPONSE_MAX_CHARS, "kicad_edit response must stay under {RESPONSE_MAX_CHARS}, got {out_len}");
    }

    #[test] fn find_nets_and_oversized_raw_item_and_bulk_add_are_capped() {
        struct ManyNets;
        impl Call for ManyNets {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    Ok(match ty.rsplit('.').next().unwrap_or("") {
                        "GetOpenDocuments" => json!({"documents": [{"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}]}),
                        "GetNets" => json!({"nets": (0..450).map(|i| json!({"name": format!("/NET_{i:04}")})).collect::<Vec<_>>()}),
                        "GetItems" => json!({"items": [{
                            "@type": format!("{BT}Zone"),
                            "id": {"value": "z-huge"},
                            "name": "GND_POUR",
                            "type": "ZT_COPPER",
                            "layers": ["BL_In1_Cu"],
                            "copper_settings": {"net": {"name": "GND"}, "clearance": {"value_nm": "150000"}, "min_thickness": {"value_nm": "150000"}},
                            "filled_polygons": vec!["X".repeat(1_000); 60],
                        }]}),
                        "BeginCommit" => json!({"id": {"value": "c1"}}),
                        "CreateItems" => json!({"created_items": msg["items"].as_array().unwrap().iter().enumerate().map(|(n, _)| json!({"status": {"code": "ISC_OK"}, "item": {"id": {"value": format!("t-{n}")}}})).collect::<Vec<_>>()}),
                        _ => json!({}),
                    })
                })
            }
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        // 1. find: "net" capped to ROWS with total/truncated/more
        let nets_out = rt.block_on(run(&ManyNets, "/p/b.kicad_pcb", &json!({"ops": [{"find": "net"}]}))).unwrap();
        assert_eq!(nets_out["results"][0]["nets"].as_array().unwrap().len(), ROWS);
        assert_eq!(nets_out["results"][0]["total"], 450);
        assert_eq!(nets_out["results"][0]["truncated"], 450 - ROWS);

        // 2. find raw: true on a single >60 KB zone is compacted rather than overflowing FIND_CHARS
        let raw_out = rt.block_on(run(&ManyNets, "/p/b.kicad_pcb", &json!({"ops": [{"find": {"kind": "zone", "raw": true}}]}))).unwrap();
        let raw_out_len = serde_json::to_string(&raw_out).unwrap().len();
        assert!(raw_out_len < FIND_CHARS, "oversized first raw item must be compacted, got {raw_out_len}");
        assert!(raw_out["results"][0]["rows"][0]["truncated_raw_bytes"].as_u64().unwrap() > 50_000);

        // 3. bulk add > CAP_ITEMS is capped with total/truncated
        let tracks: Vec<Value> = (0..60).map(|i| json!({"track": {"from": [0, i], "to": [10, i], "width": 0.2, "layer": "F.Cu", "net": "GND"}})).collect();
        let add_out = rt.block_on(run(&ManyNets, "/p/b.kicad_pcb", &json!({"ops": [{"add": tracks}], "save": false}))).unwrap();
        assert_eq!(add_out["results"][0]["created"].as_array().unwrap().len(), CAP_ITEMS);
        assert_eq!(add_out["results"][0]["total"], 60);
        assert_eq!(add_out["results"][0]["truncated"], 60 - CAP_ITEMS);
    }

    #[test] fn cap_response_enforces_hard_ceiling_and_spills_full_report() {
        let spill_guard = crate::plat::tmp::dir("kedit-cap"); let spill_dir = spill_guard.to_path_buf();
        let big_results: Vec<Value> = (0..120).map(|i| json!({
            "rows": (0..20).map(|j| json!({"id": format!("id-{i}-{j}"), "desc": "A".repeat(200)})).collect::<Vec<_>>()
        })).collect();
        let mut out = json!({
            "results": big_results,
            "saved": "/p/b.kicad_pcb",
            "check": {"by": "KiCad's DRC", "new": [], "left": 0},
        });
        let before_len = serde_json::to_string(&out).unwrap().len();
        assert!(before_len > 500_000, "expected huge input, got {before_len}");

        cap_response(&mut out, RESPONSE_MAX_CHARS, Some(&spill_dir));
        let after_len = serde_json::to_string(&out).unwrap().len();
        assert!(after_len <= RESPONSE_MAX_CHARS, "capped response must be <= {RESPONSE_MAX_CHARS}, got {after_len}");
        assert_eq!(out["truncated"], true);
        assert_eq!(out["saved"], "/p/b.kicad_pcb");
        assert_eq!(out["check"]["left"], 0);
        let report_path = out["full_report_path"].as_str().expect("spill file path should be set");
        let spilled_text = std::fs::read_to_string(report_path).expect("spill file should exist");
        assert_eq!(spilled_text.len(), before_len, "spilled file should hold the full un-capped report");
    }

    #[test] fn per_step_and_overall_timeouts_fail_fast_with_actionable_errors() {
        struct SlowCall {
            hang_ipc: Option<&'static str>,
            hang_check_before: bool,
            hang_check_after: bool,
            hang_nets: bool,
            ipc_delay_ms: u64,
            post_delay_ms: u64,
            base: Fake,
        }
        impl Call for SlowCall {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                let short = ty.rsplit('.').next().unwrap_or(ty).to_string();
                let should_hang = self.hang_ipc == Some(short.as_str());
                let delay = if self.post_delay_ms > 0 && matches!(short.as_str(), "RefillZones" | "SaveDocument") {
                    self.post_delay_ms
                } else {
                    self.ipc_delay_ms
                };
                Box::pin(async move {
                    if should_hang {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    } else if delay > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    }
                    self.base.call(ty, msg).await
                })
            }
            fn check_before<'a>(&'a self) -> Fut<'a> {
                let hang = self.hang_check_before;
                Box::pin(async move {
                    if hang { tokio::time::sleep(std::time::Duration::from_secs(5)).await; }
                    Ok(json!({"violations": []}))
                })
            }
            fn check<'a>(&'a self) -> Fut<'a> {
                let hang = self.hang_check_after;
                Box::pin(async move {
                    if hang { tokio::time::sleep(std::time::Duration::from_secs(5)).await; }
                    Ok(json!({"violations": []}))
                })
            }
            fn nets<'a>(&'a self) -> Fut<'a> {
                let hang = self.hang_nets;
                Box::pin(async move {
                    if hang { tokio::time::sleep(std::time::Duration::from_secs(5)).await; }
                    Ok(json!({}))
                })
            }
        }
        let fast_timeouts = || Timeouts {
            total: std::time::Duration::from_millis(600),
            heavy: None,
            ipc: std::time::Duration::from_millis(60),
            busy_wait: std::time::Duration::from_millis(60),
            busy_step: std::time::Duration::from_millis(10),
            lib_wait: std::time::Duration::from_millis(60),
            route: std::time::Duration::from_millis(60),
            check_before: std::time::Duration::from_millis(60),
            save: std::time::Duration::from_millis(60),
            nets: std::time::Duration::from_millis(60),
            check_after: std::time::Duration::from_millis(60),
            cleanup: std::time::Duration::from_millis(50),
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();

        // 1. Hanging IPC call (UpdateItems) times out promptly, names the command, and drops the commit.
        let c = SlowCall { hang_ipc: Some("UpdateItems"), hang_check_before: false, hang_check_after: false, hang_nets: false, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let t0 = std::time::Instant::now();
        let err = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &json!({"ops": [{"move": "R1", "by": [1, 0]}], "check": false}), fast_timeouts(), None)).unwrap_err();
        assert!(t0.elapsed() < std::time::Duration::from_millis(400), "should fail fast, took {:?}", t0.elapsed());
        assert!(err.contains("op 1 (move)") && err.contains("IPC call UpdateItems timed out"), "{err}");
        assert_eq!(sent(&c.base, "EndCommit")["action"], "CMA_DROP");

        // 2. Hanging OpenDocument fails fast naming document open.
        let c = SlowCall { hang_ipc: Some("OpenDocument"), hang_check_before: false, hang_check_after: false, hang_nets: false, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let err = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &json!({"ops": [{"find": "footprint"}]}), fast_timeouts(), None)).unwrap_err();
        assert!(err.contains("document open") && err.contains("OpenDocument timed out"), "{err}");

        // 3. Hanging SaveDocument returns Ok with saved: false and actionable not_saved message (#1169).
        let c = SlowCall { hang_ipc: Some("SaveDocument"), hang_check_before: false, hang_check_after: false, hang_nets: false, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let out = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &json!({"ops": [{"move": "R1", "by": [1, 0]}], "check": false}), fast_timeouts(), None)).unwrap();
        assert_eq!(out["saved"], false);
        assert!(out["not_saved"].as_str().unwrap().contains("SaveDocument timed out"), "{out}");

        // 4. Hanging check_before does not block or fail the edit; edit saves and reports check_note.
        let c = SlowCall { hang_ipc: None, hang_check_before: true, hang_check_after: false, hang_nets: false, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let out = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &json!({"ops": [{"move": "R1", "by": [1, 0]}]}), fast_timeouts(), None)).unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_pcb");
        assert!(out["check_note"].as_str().unwrap().contains("pre-edit DRC/ERC timed out"), "{out}");

        // 5. Hanging post-save check_after does not fail the saved edit; reports check.error.
        let c = SlowCall { hang_ipc: None, hang_check_before: false, hang_check_after: true, hang_nets: false, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let out = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &json!({"ops": [{"move": "R1", "by": [1, 0]}]}), fast_timeouts(), None)).unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_pcb");
        assert!(out["check"]["error"].as_str().unwrap().contains("post-edit DRC/ERC timed out"), "{out}");

        // 6. Hanging post-save schematic nets export does not fail the saved edit; reports nets_note.
        let c = SlowCall { hang_ipc: None, hang_check_before: false, hang_check_after: false, hang_nets: true, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let out = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_sch", &json!({"ops": [{"move": "R1", "by": [1, 0]}], "check": false}), fast_timeouts(), None)).unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_sch");
        assert!(out["nets_note"].as_str().unwrap().contains("schematic netlist export timed out"), "{out}");

        // 7. Overall wall-clock budget aborts multi-op call promptly even when each IPC call is under `ipc`.
        let c = SlowCall { hang_ipc: None, hang_check_before: false, hang_check_after: false, hang_nets: false, ipc_delay_ms: 30, post_delay_ms: 0, base: fake(None) };
        let mut tight = fast_timeouts();
        tight.total = std::time::Duration::from_millis(75);
        tight.ipc = std::time::Duration::from_millis(200);
        let err = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &json!({"ops": [{"find": "footprint"}, {"find": "track"}, {"find": "zone"}, {"find": "footprint"}]}), tight, None)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");

        // 8. Post-commit zone refill timeout preserves op results, flags committed + unconfirmed save (#2422).
        let c = SlowCall { hang_ipc: Some("RefillZones"), hang_check_before: false, hang_check_after: false, hang_nets: false, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let track_op = json!({"ops": [{"add": {"track": {"from": [1, 2], "to": [3, 2], "width": 0.2, "layer": "F.Cu", "net": "GND"}}}], "check": false});
        let out = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &track_op, fast_timeouts(), None)).unwrap();
        assert_eq!(out["committed"], json!(true), "{out}");
        assert_eq!(out["refill_timed_out"], json!(true), "{out}");
        assert_eq!(out["saved"], json!(false), "{out}");
        assert!(out["results"].as_array().is_some_and(|r| !r.is_empty()), "op results must be preserved: {out}");
        assert!(out["refill_error"].as_str().unwrap_or("").contains("RefillZones timed out"), "{out}");
        assert!(out["not_saved"].as_str().unwrap_or("").contains("do not send this call again"), "{out}");

        // 9. Commit timeout flags uncertain write so the caller inspects before retrying (#2422).
        let c = SlowCall { hang_ipc: Some("EndCommit"), hang_check_before: false, hang_check_after: false, hang_nets: false, ipc_delay_ms: 0, post_delay_ms: 0, base: fake(None) };
        let err = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &json!({"ops": [{"move": "R1", "by": [1, 0]}], "check": false}), fast_timeouts(), None)).unwrap_err();
        assert!(err.contains("commit timed out") && err.contains("may have already applied") && err.contains("inspect the document before retrying"), "{err}");

        // 10. Post-commit RefillZones and SaveDocument are not starved when op execution leaves less than their duration on `total` (#2422).
        let c = SlowCall { hang_ipc: None, hang_check_before: false, hang_check_after: false, hang_nets: false, ipc_delay_ms: 5, post_delay_ms: 80, base: fake(None) };
        let mut tight_post = fast_timeouts();
        tight_post.total = std::time::Duration::from_millis(120);
        tight_post.ipc = std::time::Duration::from_millis(200);
        tight_post.save = std::time::Duration::from_millis(200);
        let out = rt.block_on(run_with_timeouts(&c, "/p/b.kicad_pcb", &track_op, tight_post, None)).unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_pcb", "post-commit refill + save must finish even past tight op deadline: {out}");
    }
    #[test] fn transport_and_refusal_errors_preserve_commit_outcomes() {
        struct Failure(&'static str, &'static str, Fake);
        impl Call for Failure {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                if ty.ends_with(self.0) { return Box::pin(async move { Err(self.1.into()) }) }
                self.2.call(ty, msg)
            }
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let args = json!({"ops":[{"add":{"track":{"from":[1,2],"to":[3,2],"width":0.2,"layer":"F.Cu","net":"GND"}}}], "check":false, "timings":true});
        let run = |c: &Failure| rt.block_on(run_with_timeouts(c, "/p/b.kicad_pcb", &args, Timeouts::default(), None));
        let timeout = "KiCad did not answer in 30 s";
        for error in [timeout, "KiCad answered AS_BAD_REQUEST: refused"] {
            let c = Failure("RefillZones", error, fake(None));
            let out = run(&c).unwrap();
            assert_eq!(out["committed"], true);
            assert_eq!(out["saved"], false);
            assert!(out["refill_error"].as_str().unwrap().contains(error));
            assert_eq!(out["refill_timed_out"].as_bool(), (error == timeout).then_some(true));
            assert_eq!(out["results"].as_array().unwrap().len(), 1);
            assert_eq!(out["timings_ms"]["save"], 0);
            assert!(!c.2.log.lock().unwrap().iter().any(|(ty, _)| ty.ends_with("SaveDocument")));
        }
        assert!(run(&Failure("EndCommit", timeout, fake(None))).unwrap_err().contains("may have already applied"));
        let unsent = "KiCad did not answer in 30 s (request not sent)";
        assert_eq!(run(&Failure("EndCommit", unsent, fake(None))).unwrap_err(), unsent);
    }
    #[test] fn timeouts_from_lookup_and_optional_timings_breakdown() {
        let def = Timeouts::default();
        let unchanged = Timeouts::from_lookup(|_| None);
        assert_eq!((unchanged.total, unchanged.ipc, unchanged.route, unchanged.save), (def.total, def.ipc, def.route, def.save));
        let custom = Timeouts::from_lookup(|k| match k {
            "BACKPLANE_KICAD_HEAVY_TIMEOUT_SECS" => Some("180".into()),
            "BACKPLANE_KEDIT_TOTAL_TIMEOUT_SECS" => Some("480".into()),
            "BACKPLANE_KEDIT_IPC_TIMEOUT_SECS" => Some("120".into()),
            "BACKPLANE_KEDIT_ROUTE_TIMEOUT_SECS" => Some("300".into()),
            "BACKPLANE_KEDIT_SAVE_TIMEOUT_SECS" => Some("150".into()),
            _ => None,
        });
        assert_eq!(custom.heavy.unwrap().as_secs(), 185);
        assert_eq!(custom.total.as_secs(), 480);
        assert_eq!(custom.ipc.as_secs(), 120);
        assert_eq!(custom.route.as_secs(), 300);
        assert_eq!(custom.save.as_secs(), 150);
        // Optional timings breakdown is omitted by default and populated when timings: true.
        let f = fake(None);
        let plain = go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}], "check": false})).unwrap();
        assert!(plain.get("timings_ms").is_none(), "timings omitted unless requested: {plain}");
        let timed = go(&f, json!({"ops": [{"move": "R1", "by": [1, 0]}], "check": false, "timings": true})).unwrap();
        for key in ["ops", "route", "commit", "refill", "save", "total"] {
            assert!(timed["timings_ms"][key].is_u64(), "missing timings_ms.{key}: {timed}");
        }
    }

    #[test] fn flip_uses_native_board_operation_and_refills_only_on_change() {
        assert!(writes(&json!([{"flip":"R1"}])));
        let f = fake(None);
        let out = go(&f, json!({"ops":[{"flip":["R1","R2"]}]})).unwrap();
        assert_eq!(out["results"][0]["flipped"][1]["layer"], "F.Cu");
        let m = sent(&f, "FlipItems");
        assert_eq!(m["items"], json!([{"value":"id-R1"},{"value":"id-R2"}]));
        assert_eq!(m["direction"], "BFD_LEFT_RIGHT");
        assert_eq!(m["header"]["document"]["board_filename"], "b.kicad_pcb");
        assert_eq!(names(&f), ["GetOpenDocuments","OpenDocument","GetItems","BeginCommit","FlipItems","EndCommit","RefillZones","SaveDocument"]);
        let f = fake(None);
        let out = go(&f, json!({"ops":[{"set":"R1","side":"bottom"},{"set":"R2","layer":"F.Cu"}]})).unwrap();
        assert_eq!(out["results"][0]["updated"], json!([]));
        assert_eq!(sent(&f,"FlipItems")["items"], json!([{"value":"id-R2"}]));
        assert_eq!(out["results"][1]["updated"][0]["ref"], "R2");
        for op in [json!({"set":"R1","side":"In1.Cu"}), json!({"flip":{"kind":"track"}}), json!({"flip":["R1","R9"]})] {
            let f = fake(None);
            assert!(go(&f, json!({"ops":[op]})).is_err());
            assert!(sent(&f,"FlipItems").is_null());
        }
        assert!(go_on(&fake(None), "/p/b.kicad_sch", json!({"ops":[{"flip":"R1"}]})).unwrap_err().contains("PCB footprints"));
        let f = fake(Some("FlipItems"));
        assert!(go(&f, json!({"ops":[{"flip":"R1"}]})).is_err());
        assert_eq!(sent(&f, "EndCommit")["action"], "CMA_DROP");
        assert!(sent(&f, "RefillZones").is_null());
    }
    #[test] fn zone_description_round_trips_every_field_through_preflight_and_build() {
        let doc = describe::describe(&json!("add.zone"), Some(true), None, &[]).unwrap();
        let validate = |op: &Value| batch::validate_ops(std::slice::from_ref(op), true, "a.kicad_pcb");
        validate(&doc["example"]).unwrap();
        let points = json!([[0, 0], [2, 0], [2, 1]]);
        let samples = json!({
            "outline": points, "corners": points, "layers": ["B.Cu"], "layer": "B.Cu",
            "name": "PWR", "priority": 2, "net": "GND", "clearance": 0.18, "min_width": 0.22,
            "min_thickness": 0.22, "thermal_gap": 0.31, "thermal_width": 0.35,
            "thermal_bridge_width": 0.35, "thermal_spoke_width": 0.35, "pad_connection": "full",
            "connection": "full", "zone_connection": "full",
            "keepout": {"tracks": true, "vias": false, "copper": false, "pads": true, "footprints": true},
            "keepout_tracks": false, "keepout_vias": false, "keepout_copper": false, "keepout_pads": true, "keepout_footprints": true
        });
        assert_eq!(doc["fields"].as_object().unwrap().len(), samples.as_object().unwrap().len());
        for (key, field) in doc["fields"].as_object().unwrap() {
            let sample = samples.get(key).unwrap_or_else(|| panic!("missing zone test for {key}"));
            for value in field["values"].as_array().map_or(std::slice::from_ref(sample), Vec::as_slice) {
                let mut spec = json!({key: value});
                if key != "corners" { spec["outline"] = points.clone() }
                let item = json!({"zone": spec});
                validate(&json!({"add": [item]})).unwrap();
                let raw = build(&item).unwrap().remove(0);
                let row = row("zone", &raw, false);
                let canonical = match key.as_str() {
                    "outline" | "corners" => { assert_eq!(row["corners"], 3); continue }
                    "layer" => { assert_eq!(row["layers"], json!(["B.Cu"])); continue }
                    "keepout" => {
                        for (flag, v) in value.as_object().unwrap() { assert_eq!(raw["rule_area_settings"][format!("keepout_{flag}")], *v) }
                        continue
                    }
                    k if k.starts_with("keepout_") => { assert_eq!(raw["rule_area_settings"][k], *value); continue }
                    "thermal_width" | "thermal_spoke_width" => "thermal_bridge_width",
                    "connection" | "zone_connection" => "pad_connection",
                    "min_thickness" => "min_width",
                    k => k,
                };
                assert_eq!(row[canonical], *value, "{key}");
                validate(&json!({"set": {"kind": "zone", "name": "PWR"}, key: value})).unwrap();
            }
        }
        for bad in [json!({"corners": points}), json!({"thermal_width": 0.3, "thermal_bridge_width": 0.2}),
            json!({"teardrop": true}), json!({"keepout": {"track": true}}), json!({"keepout": {"tracks": "yes"}}),
            json!({"keepout": {"tracks": true}, "keepout_tracks": false})] {
            let mut spec = bad.clone(); spec["outline"] = points.clone();
            assert!(validate(&json!({"add": {"zone": spec}})).is_err(), "{bad}");
        }
    }

    #[test] fn zone_raw_settings_cannot_replace_typed_parent_objects() {
        for (patch, path) in [
            (json!({"copper_settings":false}), "raw.copper_settings"),
            (json!({"copper_settings":{"connection":[]}}), "raw.copper_settings.connection"),
            (json!({"copper_settings":{"connection":{"thermal_spokes":"oops"}}}), "raw.copper_settings.connection.thermal_spokes"),
            (json!(true), "raw"),
            (json!(null), "raw"),
        ] {
            let op = json!({"set":{"kind":"zone","name":"PWR"}, "raw":patch, "thermal_width":0.3});
            let err = batch::validate_ops(&[op], true, "a.kicad_pcb").unwrap_err();
            assert!(err.contains(path) && err.contains("object"), "{err}");
            let mut item = json!({"name":"PWR"});
            let err = apply("zone", &mut item, &json!({"raw":patch, "thermal_width":0.3})).unwrap_err();
            assert!(err.contains(path), "{err}");
            assert_eq!(item, json!({"name":"PWR"}), "reject before merging");
        }
        let mut broken = json!({"copper_settings":{"connection":false}});
        let err = apply("zone", &mut broken, &json!({"thermal_gap":0.2})).unwrap_err();
        assert!(err.contains("zone.copper_settings.connection"), "{err}");
        let valid = json!({"copper_settings":{"connection":{"thermal_spokes":{"gap":{"value_nm":"400000"}}}}});
        let mut item = json!({});
        apply("zone", &mut item, &json!({"raw":valid, "thermal_width":0.3})).unwrap();
        assert_eq!(item["copper_settings"]["connection"]["thermal_spokes"],
            json!({"width":{"value_nm":nm(0.3)}, "gap":{"value_nm":nm(0.4)}}));
    }

    #[test] fn zone_add_and_thermal_relief_settings_build_apply_and_refill() {
        let copper = build(&json!({
            "zone": {
                "name": "GND_POUR",
                "net": "GND",
                "layer": "In1.Cu",
                "clearance": 0.25,
                "min_width": 0.2,
                "thermal_gap": 0.3,
                "thermal_bridge_width": 0.35,
                "outline": [[0, 0], [50, 0], [50, 40], [0, 40]]
            }
        }))
        .unwrap();
        assert_eq!(copper.len(), 1);
        let mut z = copper[0].clone();
        assert_eq!(z["type"], "ZT_COPPER");
        assert_eq!(z["layers"], json!(["BL_In1_Cu"]));
        assert_eq!(z["copper_settings"]["connection"]["zone_connection"], "ZCS_THERMAL");
        assert_eq!(z["copper_settings"]["connection"]["thermal_spokes"]["gap"]["value_nm"], nm(0.3));
        assert_eq!(z["copper_settings"]["connection"]["thermal_spokes"]["width"]["value_nm"], nm(0.35));
        assert!(apply("zone", &mut z, &json!({"thermal_angle": 45})).is_err());
        for bad in [json!({"layers":[]}), json!({"layer":3}), json!({"layer":"In31.Cu"}), json!({"min_width":-1}), json!({"keepout":"yes"})] {
            let mut v = json!({"outline":[[0,0],[1,0],[1,1]]});
            merge(&mut v, &bad);
            assert!(build(&json!({"zone":v})).is_err(), "{bad}");
        }

        let r = row("zone", &z, false);
        assert_eq!(r["pad_connection"], "thermal");
        assert_eq!(r["thermal_gap"], 0.3);
        assert_eq!(r["thermal_bridge_width"], 0.35);

        apply("zone", &mut z, &json!({"pad_connection": "solid", "thermal_gap": 0.4, "thermal_spoke_width": 0.5, "min_thickness": 0.25})).unwrap();
        assert_eq!(z["copper_settings"]["connection"]["zone_connection"], "ZCS_FULL");
        assert_eq!(z["copper_settings"]["connection"]["thermal_spokes"]["gap"]["value_nm"], nm(0.4));
        assert_eq!(z["copper_settings"]["connection"]["thermal_spokes"]["width"]["value_nm"], nm(0.5));
        assert_eq!(z["copper_settings"]["min_thickness"]["value_nm"], nm(0.25));
        assert_eq!(row("zone", &z, false)["pad_connection"], "full");
        assert!(apply("zone", &mut z, &json!({"pad_connection": "bogus"})).is_err());

        // Rule area / keepout zone
        let ko = build(&json!({
            "zone": {
                "name": "ANT_KO",
                "layers": ["F.Cu", "B.Cu"],
                "keepout": true,
                "keepout_tracks": false,
                "outline": [[0, 0], [10, 0], [10, 10]]
            }
        }))
        .unwrap();
        assert_eq!(ko[0]["type"], "ZT_RULE_AREA");
        assert_eq!(ko[0]["layers"], json!(["BL_F_Cu", "BL_B_Cu"]));
        assert_eq!(ko[0]["rule_area_settings"]["keepout_copper"], true);
        assert_eq!(ko[0]["rule_area_settings"]["keepout_tracks"], false);
        assert!(build(&json!({"zone": {"outline": [[0, 0], [1, 1]]}})).is_err());

        // Adding a copper zone through kicad_edit triggers CreateItems + RefillZones.
        let f = fake(None);
        go(&f, json!({"ops": [{"add": [{"zone": {"net": "GND", "layer": "B.Cu", "outline": [[0, 0], [20, 0], [20, 20]]}}]}], "save": false})).unwrap();
        assert!(names(&f).contains(&"CreateItems".to_string()));
        assert!(names(&f).contains(&"RefillZones".to_string()));
    }

    #[test] fn p1_6_precommit_validation_optional_delete_and_resumable_split_report() {
        // 1. Pre-commit batch validation catches late-op schema/typo errors before ANY KiCad IPC call.
        let f = fake(None);
        let e = go(&f, json!({"ops": [
            {"import_netlist": true},
            {"move": "R1", "by": [1, 0]},
            {"set": "R2", "exclude_from_bom": true}
        ]})).unwrap_err();
        assert!(e.starts_with("op 3 (set):") && e.contains("exclude_from_bom"), "{e}");
        assert!(names(&f).is_empty(), "pre-commit validation must send zero IPC calls: {:?}", names(&f));

        let f = fake(None);
        let e = go(&f, json!({"ops": [
            {"move": "R1", "by": [1, 0]},
            {"delete": {"kind": "shape", "limit": 1, "optional": true}}
        ]})).unwrap_err();
        assert!(e.contains("delete needs more than a kind"), "{e}");
        assert!(names(&f).is_empty(), "unsafe delete must fail before any IPC call: {:?}", names(&f));

        // 2. `delete {optional: true}` returns `{deleted: 0}` on 0-match without aborting the batch.
        let f = fake(None);
        let out = go_on(&f, "/p/b.kicad_sch", json!({"ops": [
            {"add": [{"symbol": {"lib": "Device:R", "ref": "R9", "at": [1, 2]}}]},
            {"delete": {"kind": "junction", "near": [0, 0, 5000], "optional": true}},
            {"delete": {"kind": "symbol", "ref": "NOPE"}, "optional": true},
            {"set": "R1", "value": "4.7k"}
        ]})).unwrap();
        assert_eq!(out["results"][1], json!({"deleted": 0}));
        assert_eq!(out["results"][2], json!({"deleted": 0}));
        assert_eq!(out["results"][3]["updated"][0]["value"], json!("4.7k"));
        assert!(!names(&f).contains(&"DeleteItems".to_string()), "zero-match optional delete sends no DeleteItems");

        // `delete {optional: true}` by raw UUID skips IDS_NONEXISTENT cleanly and counts actual deletes.
        struct PartialDel;
        impl Call for PartialDel {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    Ok(match ty.rsplit('.').next().unwrap_or("") {
                        "GetOpenDocuments" => json!({"documents": [{"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}]}),
                        "BeginCommit" => json!({"id": {"value": "c1"}}),
                        "DeleteItems" => json!({"deleted_items": [
                            {"id": msg["item_ids"][0], "status": "IDS_OK"},
                            {"id": msg["item_ids"][1], "status": "IDS_NONEXISTENT"}
                        ]}),
                        _ => json!({}),
                    })
                })
            }
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(run(&PartialDel, "/p/b.kicad_pcb", &json!({"ops": [{"delete": ["u1", "u2"], "optional": true}]}))).unwrap();
        assert_eq!(out["results"][0], json!({"deleted": 1}));
        let err = rt.block_on(run(&PartialDel, "/p/b.kicad_pcb", &json!({"ops": [{"delete": ["u1", "u2"]}]}))).unwrap_err();
        assert!(err.contains("IDS_NONEXISTENT"), "{err}");

        // 3. Resumable split report (`committed_through` + `dropped_ops` + `attach_to_json`).
        let f = fake(None);
        let ops = json!([
            {"add": [{"symbol": {"lib": "Device:R", "ref": "R9", "at": [1, 2]}}]},
            {"delete": {"kind": "symbol", "ref": "R1"}},
            {"set": ["Q99"], "value": "1k"},
            {"set": ["R1"], "value": "2k"}
        ]);
        let run_err = rt.block_on(run_with_timeouts_err(&f, "/p/b.kicad_sch", &json!({"ops": ops}), Timeouts::default(), None)).unwrap_err();
        assert!(run_err.message.contains("committed_through: 1"), "{}", run_err.message);
        let rep = run_err.split.as_ref().expect("split report expected");
        assert_eq!(rep.committed_through, 1);
        assert_eq!(rep.failed_op, 3);
        assert_eq!(rep.saved, Some(true));
        assert_eq!(rep.dropped_op_indices, vec![2, 3, 4]);
        assert_eq!(rep.dropped_ops, ops.as_array().unwrap()[1..].to_vec());
        let mut tool_json = json!({"error": run_err.message, "served_by": "headless"});
        run_err.attach_to_json(&mut tool_json);
        assert_eq!(tool_json["committed_through"], json!(1));
        assert_eq!(tool_json["failed_op"], json!(3));
        assert_eq!(tool_json["committed_saved"], json!(true));
        assert_eq!(tool_json["dropped_op_indices"], json!([2, 3, 4]));
        assert_eq!(tool_json["dropped_ops"].as_array().unwrap().len(), 3);
    }

    #[test] fn p3_1_place_footprint_after_import_netlist_commits_before_update_items() {
        // Strict fake enforcing KiCad's real BOARD_COMMIT visibility rule:
        // `PlaceFootprintFromLibrary` inside an open `BeginCommit` stages the new footprint in
        // `staged` only; `board()->ResolveItem` (`UpdateItems`) returns `ISC_NONEXISTENT` until
        // `EndCommit(CMA_COMMIT)` moves `staged` into `committed`!
        struct StrictBoard {
            in_commit: std::sync::Mutex<bool>,
            staged: std::sync::Mutex<Vec<String>>,
            committed: std::sync::Mutex<Vec<String>>,
            log: std::sync::Mutex<Vec<String>>,
            fail_update: bool,
        }
        impl StrictBoard {
            fn new(fail_update: bool) -> Self {
                Self {
                    in_commit: false.into(),
                    staged: vec![].into(),
                    committed: vec![].into(),
                    log: vec![].into(),
                    fail_update,
                }
            }
        }
        impl Call for StrictBoard {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    let short = ty.rsplit('.').next().unwrap_or(ty).to_string();
                    self.log.lock().unwrap().push(short.clone());
                    Ok(match short.as_str() {
                        "GetOpenDocuments" => json!({"documents": [{"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}]}),
                        "ImportNetlist" => json!({"error_count": 0, "warning_count": 0, "new_footprint_count": 1, "report": "OK"}),
                        "BeginCommit" => {
                            *self.in_commit.lock().unwrap() = true;
                            json!({"id": {"value": "c1"}})
                        }
                        "PlaceFootprintFromLibrary" => {
                            let uuid = "3381aaaa-0000-0000-0000-000000000001".to_string();
                            if *self.in_commit.lock().unwrap() {
                                self.staged.lock().unwrap().push(uuid.clone());
                            } else {
                                self.committed.lock().unwrap().push(uuid.clone());
                            }
                            json!({"item": {
                                "id": {"value": uuid},
                                "@type": format!("{BT}FootprintInstance"),
                                "position": msg["position"],
                                "orientation": msg.get("orientation").cloned().unwrap_or(json!({"value_degrees": 0.0})),
                                "layer": msg["layer"],
                                "reference_field": {"text": {"text": {"text": "REF**"}}},
                                "value_field": {"text": {"text": {"text": msg["lib_id"]["entry_name"]}}},
                                "definition": {"id": msg["lib_id"], "items": []}
                            }})
                        }
                        "EndCommit" => {
                            *self.in_commit.lock().unwrap() = false;
                            let mut st = self.staged.lock().unwrap();
                            if msg["action"] == "CMA_COMMIT" {
                                self.committed.lock().unwrap().extend(st.drain(..));
                            } else {
                                st.clear();
                            }
                            json!({})
                        }
                        "UpdateItems" => {
                            let committed = self.committed.lock().unwrap();
                            let mut out = vec![];
                            for it in msg["items"].as_array().into_iter().flatten() {
                                let id = it["id"]["value"].as_str().unwrap_or("");
                                if self.fail_update {
                                    out.push(json!({"status": {"code": "ISC_INVALID_DATA", "error_message": "simulated update failure"}, "item": it}));
                                } else if committed.iter().any(|c| c == id) {
                                    out.push(json!({"status": {"code": "ISC_OK"}, "item": it}));
                                } else {
                                    out.push(json!({"status": {"code": "ISC_NONEXISTENT", "error_message": format!("an item with UUID {id} does not exist")}, "item": it}));
                                }
                            }
                            json!({"updated_items": out})
                        }
                        "DeleteItems" => {
                            let mut committed = self.committed.lock().unwrap();
                            for id in msg["item_ids"].as_array().into_iter().flatten() {
                                let s = id["value"].as_str().unwrap_or("");
                                committed.retain(|c| c != s);
                            }
                            json!({"deleted_items": msg["item_ids"].as_array().unwrap().iter().map(|i| json!({"id": i, "status": "IDS_OK"})).collect::<Vec<_>>()})
                        }
                        _ => json!({}),
                    })
                })
            }
            fn export_netlist<'a>(&'a self, _sch: &'a str) -> Fut<'a> {
                Box::pin(async { Ok(json!("/tmp/test-p3-1.net")) })
            }
        }

        let rt = tokio::runtime::Runtime::new().unwrap();

        // Exact P3-1 repro: `import_netlist` + `place_footprint` (with `ref` + `value`) in one call!
        let board = StrictBoard::new(false);
        let out = rt.block_on(run(&board, "/p/b.kicad_pcb", &json!({"ops": [
            {"import_netlist": true},
            {"place_footprint": {"lib": "TwistLock:TL6_Target", "at": [10.0, 20.0], "ref": "J1", "value": "TL6"}}
        ]}))).unwrap();
        assert_eq!(out["results"][1]["placed"][0]["ref"], json!("J1"));
        assert_eq!(out["results"][1]["placed"][0]["value"], json!("TL6"));
        assert_eq!(board.committed.lock().unwrap().len(), 1);
        let calls = board.log.lock().unwrap().clone();
        let place_i = calls.iter().position(|c| c == "PlaceFootprintFromLibrary").unwrap();
        let end_i = calls[place_i..].iter().position(|c| c == "EndCommit").unwrap() + place_i;
        let upd_i = calls.iter().position(|c| c == "UpdateItems").unwrap();
        assert!(end_i < upd_i, "placement commit must end before UpdateItems: {calls:?}");

        // Without post-placement updates (`ref`/`value`/`fields`), stays in a single commit.
        let board_plain = StrictBoard::new(false);
        rt.block_on(run(&board_plain, "/p/b.kicad_pcb", &json!({"ops": [
            {"place_footprint": {"lib": "TwistLock:TL6_Target", "at": [10.0, 20.0]}}
        ]}))).unwrap();
        let plain_calls = board_plain.log.lock().unwrap().clone();
        assert!(!plain_calls.contains(&"UpdateItems".to_string()));
        assert_eq!(plain_calls.iter().filter(|c| *c == "BeginCommit").count(), 1);

        // If UpdateItems fails after committing placement, the just-placed footprint is cleaned up via DeleteItems.
        let board_fail = StrictBoard::new(true);
        let err = rt.block_on(run(&board_fail, "/p/b.kicad_pcb", &json!({"ops": [
            {"place_footprint": {"lib": "TwistLock:TL6_Target", "at": [10.0, 20.0], "ref": "J1"}}
        ]}))).unwrap_err();
        assert!(err.contains("ISC_INVALID_DATA"), "{err}");
        assert!(board_fail.committed.lock().unwrap().is_empty(), "failed post-update must roll back placed footprint");

        // If rollback DeleteItems returns IDS_DEFERRED, disclose retained_ids and mark replay_unsafe (never claim clean drop).
        struct DeferredRollback;
        impl Call for DeferredRollback {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    Ok(match ty.rsplit('.').next().unwrap_or("") {
                        "GetOpenDocuments" => json!({"documents": [{"type": "DOCTYPE_PCB", "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}]}),
                        "BeginCommit" => json!({"id": {"value": "c1"}}),
                        "PlaceFootprintFromLibrary" => json!({"item": {
                            "id": {"value": "3381-deferred"},
                            "@type": format!("{BT}FootprintInstance"),
                            "position": msg["position"],
                            "layer": msg["layer"],
                            "reference_field": {"text": {"text": {"text": "REF**"}}},
                            "value_field": {"text": {"text": {"text": "TL6"}}},
                            "definition": {"id": msg["lib_id"], "items": []}
                        }}),
                        "UpdateItems" => json!({"updated_items": [{"status": {"code": "ISC_INVALID_DATA", "error_message": "fail"}, "item": msg["items"][0]}]}),
                        "DeleteItems" => json!({"deleted_items": [{"id": msg["item_ids"][0], "status": "IDS_DEFERRED"}]}),
                        _ => json!({}),
                    })
                })
            }
        }
        let derr = rt.block_on(run_with_timeouts_err(&DeferredRollback, "/p/b.kicad_pcb", &json!({"ops": [
            {"place_footprint": {"lib": "TwistLock:TL6_Target", "at": [10.0, 20.0], "ref": "J1"}}
        ]}), Timeouts::default(), None)).unwrap_err();
        assert!(derr.replay_unsafe && derr.retained_ids == vec!["3381-deferred".to_string()], "{derr:?}");
        assert!(derr.message.contains("3381-deferred") && !derr.message.contains("Nothing was saved"), "{}", derr.message);
        let mut dj = json!({"error": derr.message});
        derr.attach_to_json(&mut dj);
        assert_eq!(dj["replay_unsafe"], json!(true));
        assert_eq!(dj["retained_ids"], json!(["3381-deferred"]));
        assert!(dj.get("dropped_ops").is_none());
    }

    #[test]
    fn two_pcbs_sharing_project_open_exact_filename_and_verify_reply() {
        struct DualPcb {
            wrong_open_reply: bool,
            seen: std::sync::Mutex<Vec<String>>,
        }
        impl Call for DualPcb {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    let short = ty.rsplit('.').next().unwrap_or(ty).to_string();
                    self.seen.lock().unwrap().push(short.clone());
                    Ok(match short.as_str() {
                        "GetOpenDocuments" => json!({"documents": [
                            {"type": "DOCTYPE_PCB", "board_filename": "main.kicad_pcb", "project": {"name": "dual", "path": "/p"}}
                        ]}),
                        "OpenDocument" => {
                            let bf = if self.wrong_open_reply {
                                "main.kicad_pcb"
                            } else {
                                msg["path"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("")
                            };
                            json!({"document": {"type": "DOCTYPE_PCB", "board_filename": bf, "project": {"name": "dual", "path": "/p"}}})
                        }
                        "GetItems" => json!({"items": []}),
                        _ => json!({}),
                    })
                })
            }
        }
        let rt = tokio::runtime::Runtime::new().unwrap();
        // When main.kicad_pcb is open and aux.kicad_pcb is requested, OpenDocument is called for aux.kicad_pcb
        let ok_call = DualPcb { wrong_open_reply: false, seen: Default::default() };
        let res = rt.block_on(run(&ok_call, "/p/aux.kicad_pcb", &json!({"ops": [{"find": "footprint"}]})));
        assert!(res.is_ok(), "{res:?}");
        assert_eq!(*ok_call.seen.lock().unwrap(), vec!["GetOpenDocuments", "OpenDocument", "GetItems"]);

        // If OpenDocument itself returns the wrong board, Run::open refuses before any read/write
        let bad_call = DualPcb { wrong_open_reply: true, seen: Default::default() };
        let err = rt.block_on(run(&bad_call, "/p/aux.kicad_pcb", &json!({"ops": [{"find": "footprint"}]}))).unwrap_err();
        assert!(err.contains("returned a different document"), "{err}");
    }
}
