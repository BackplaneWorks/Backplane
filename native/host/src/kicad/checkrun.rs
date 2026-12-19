//! The live DRC/ERC state of each project a client looks at (the desktop's checks panel and chip, the phones beside their viewers).
//! Per project and check: state (none / running / fresh / stale / failed), counts by severity, when it ran, how long, the design
//! revision it ran on, and its findings (kicad/findings.rs). Published as info `kicad.checks.<digest>` (the summary, small) and served
//! by RPC (the list):
//! - `kicad.checks.watch {project}`: the project's checks are kept live while some client asks at least every WATCH_MS; answers the summary.
//! - `kicad.checks.run {project, source?: "drc"|"erc", full?}`: run now (the Run button); `full` with the library checks too, which
//!   the background runs leave out (findings::library_rule), under the same memory guard with its own measured peak.
//! - `kicad.checks.list {project, source?, severity?, rule?, q?, offset?, limit?, rows?}`: {summary, total, findings: [...]}, errors first
//!   (`rows`: the panel's small rows, findings::row_json).
//! - The management panel "Checks" (kicad/mgmt.rs): info `mgmt.checks.<digest>`, the summary with `badge`, `total` and `groups`.
//! - `kicad.checks.focus {project, id}`: cross-probe the finding into the open KiCad (its items selected and zoomed, in the board for
//!   DRC, the schematic for ERC: `editor.kicad.select` with `show`) and light it in the viewers.
//! - `kicad.checks.fix {project, id}`: {text}: the message "Fix with agent" sends.
//! - `kicad.checks.set {project, source, findings, meta}`: another source's findings (`set_findings`, which the hub's own sources call).
//! Only explicit Run requests can use the open editor, where KiCad places markers on the canvas.
//! Background source: `kicad-cli pcb drc` / `sch erc` (JSON) on the saved files, DRC and ERC side by side when memory allows (findings::admit),
//! at low priority, cancelled when a newer save arrives. When it runs is findings::next (saves debounced, held while the
//! person works in KiCad or an agent's turn holds the document). Results are kept in `<home>/cache/checks/` (never beside the design),
//! so a restart shows the last result at once, fresh or stale. When this machine cannot take a run (memory) or is busy, and the setting
//! `checks.remote` names another machine of the person's with the same KiCad build, the run goes there (`Remote`); never to a Boat.
use super::{cad, embed, findings::{self as fd, Counts, Do, Finding, Sched}, ipc, kserve as ks, project};
use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap}, path::{Path, PathBuf}, sync::{Arc, Mutex, OnceLock, Weak}, time::Duration};

/// A project stays live this long after a client last asked (clients ask again while their panel or chip shows).
const WATCH_MS: u64 = 10 * 60_000;
const TICK_MS: u64 = 1000;
const RUN_SECS: u64 = 600;
pub const SOURCES: [&str; 2] = ["erc", "drc"];

// Other sources -------------------------------------------------------------------------------------------------------------------

/// The sources besides DRC and ERC (id, label), in the order they first put findings (or were registered).
static EXT_SOURCES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// Name a source and its label ahead of its first findings (optional: `set_findings` registers a new id itself, its label from
/// `meta.label`).
pub fn register_source(id: &str, label: &str) {
    let mut v = EXT_SOURCES.lock().unwrap();
    match v.iter_mut().find(|x| x.0 == id) { Some(x) => { if !label.is_empty() { x.1 = label.to_string() } } None => v.push((id.to_string(), if label.is_empty() { id.to_string() } else { label.to_string() })) }
}
fn ext_known(id: &str) -> bool { EXT_SOURCES.lock().unwrap().iter().any(|x| x.0 == id) }
fn known_source(id: &str) -> bool { SOURCES.contains(&id) || ext_known(id) }
/// A source's findings for a project (`pro`: any path of it), replacing the ones it set before (the design review's "fab", "bom",
/// "outputs", "assembly", "mech", ...). `meta` is kept and published as given; the panel reads `label` (the source's name, "Fab rules"),
/// `judged` (true: an agent's judgement, labelled so in every row) and `confidence`. Each finding's `source` becomes `source`; an empty
/// `id` is made from what it is about (findings::assign_ids), so give stable anchors (KIIDs, names) for ids that last across runs. The
/// set is of the design as it is now: it reads stale once the design on disk changes, as DRC's does.
pub async fn set_findings(hub: &Arc<Hub>, pro: &str, source: &str, mut findings: Vec<Finding>, meta: Value) -> Result<(), String> {
    if source.is_empty() || SOURCES.contains(&source) || source.len() > 32 { return Err(format!("{source:?} cannot be set from outside")) }
    register_source(source, meta["label"].as_str().unwrap_or(""));
    let pro = named(hub, &json!({"project": pro})).await?;
    let given: Vec<String> = findings.iter().map(|f| f.id.clone()).collect();
    for f in findings.iter_mut() { f.source = source.to_string(); }
    fd::assign_ids(&mut findings);
    for (f, g) in findings.iter_mut().zip(given) { if !g.is_empty() { f.id = g } }
    let files = with(&pro, |p| p.files.clone()).unwrap_or_default();
    let rev = tokio::task::spawn_blocking(move || disk_revs(&files)).await.map(|(e, d)| format!("{e}{d}")).unwrap_or_default();
    {
        let mut m = state().lock().unwrap();
        let Some(p) = m.get_mut(&pro) else { return Err("the project is not live".into()) };
        p.ext.insert(source.to_string(), Ext { at: now_ms(), counts: fd::counts(&findings), findings, rev, meta });
        save(hub, &pro, p);
    }
    publish(hub, &pro).await;
    Ok(())
}
/// What fixes a stale export (the summary's fix, and each of its differences'): the agent's task, not one place's.
pub const REEXPORT: &str = "Re-export the fab outputs (the Gerbers and drill files) from the board as it is now, to the same folder with the same settings";
/// A comparison's differences as findings. A set made before the board's last change (`older_ms` > 0) is one must-change, re-export,
/// saying how much differs on which layers; its differences are notes under it, by layer. A set made after that differs where it must
/// not: each difference a warning. A difference reads as what it is ("track on GND near U5"), which side has it and its size, anchored
/// to the set at its place (its id from layer and place).
pub fn gerber_findings(set: &str, places: &[(String, super::gerber::compare::Place)], older_ms: u64) -> Vec<Finding> {
    let mut out = vec![];
    if places.is_empty() { return out }
    let stale = older_ms > 0;
    if stale {
        let mut by: Vec<(String, usize)> = vec![];
        for (l, _) in places { match by.iter_mut().find(|x| &x.0 == l) { Some(x) => x.1 += 1, None => by.push((l.clone(), 1)) } }
        by.sort_by(|a, b| b.1.cmp(&a.1));
        // short, for one row (each layer's count is its group's heading)
        let n = places.len();
        out.push(Finding {
            severity: "error".into(), rule: "export".into(),
            title: format!("Export {} older than the board", super::gerber::span(older_ms)),
            detail: format!("{n} difference{} on {} layer{}: re-export", if n == 1 { "" } else { "s" }, by.len(), if by.len() == 1 { "" } else { "s" }), fix: REEXPORT.into(),
            anchors: vec![fd::Anchor { doc: "file".into(), text: set.to_string(), uuid: "export".into(), layer: by[0].0.clone(), ..Default::default() }],
            ..Default::default()
        });
    }
    for (layer, p) in places.iter().take(2000) {
        let b = p.b;
        let (x, y) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        let side = p.side(); let side = side[..1].to_uppercase() + &side[1..];
        out.push(Finding {
            severity: if stale { "info" } else { "warning" }.into(), rule: layer.clone(), title: p.what.clone(),
            detail: format!("{side} · {:.2} × {:.2} mm", b[2] - b[0], b[3] - b[1]),
            fix: if stale { REEXPORT.into() } else { "Find why the export differs from the board here (a plot setting, a zone not refilled, a layer left out) and export again".into() },
            anchors: vec![fd::Anchor { doc: "file".into(), text: set.to_string(), uuid: format!("{layer}@{x:.2},{y:.2}"), layer: layer.clone(), x: x as f64, y: y as f64, at: true, ..Default::default() }],
            ..Default::default()
        });
    }
    out
}
/// Convert an `iso_verify::Report` into Backplane `Finding`s (source `"outputs"` or `"gerbers"`),
/// with exact integer nm coordinates in `detail` and board-frame mm anchors for viewer cross-probing.
pub fn iso_findings(source: &str, set: &str, r: &super::gerber::iso_verify::Report) -> Vec<Finding> {
    use super::gerber::{self, iso_verify};
    let pad_ref = |pad: &str| pad.split_once('.').map(|(r, _)| r.to_string()).unwrap_or_default();
    let mut out = vec![];
    for s in &r.shorts {
        let hop = iso_verify::crossing_hop(s);
        let (detail, anchors) = match hop {
            Some(h) => {
                let (xm, ym) = gerber::iso_nm_mm(h.at);
                let bl = gerber::iso_board_layer(&h.layer);
                let claims = if h.claims.is_empty() { String::new() } else { format!(" (to copper claiming {})", h.claims) };
                let d = format!(
                    "Exact-geometry short across {} conductors ({}): joined at ({}, {}) nm ({xm:.3}, {ym:.3} mm) on {}{claims}.",
                    s.hops.len() + 1,
                    if s.checked { "chain certified" } else { "chain unverified" },
                    h.at.x, h.at.y, h.layer
                );
                let ancs = vec![
                    fd::Anchor {
                        doc: "file".into(),
                        text: set.to_string(),
                        uuid: format!("iso-short:{}:{}:{}:{},{}", s.net_a, s.net_b, bl, h.at.x, h.at.y),
                        reference: pad_ref(&s.a),
                        pin: s.a.clone(),
                        net: s.net_a.clone(),
                        layer: bl.clone(),
                        x: xm,
                        y: ym,
                        at: true,
                        ..Default::default()
                    },
                    fd::Anchor {
                        doc: "file".into(),
                        text: set.to_string(),
                        uuid: format!("iso-short-b:{}:{}", s.b, s.net_b),
                        reference: pad_ref(&s.b),
                        pin: s.b.clone(),
                        net: s.net_b.clone(),
                        layer: bl,
                        x: xm,
                        y: ym,
                        at: true,
                        ..Default::default()
                    },
                ];
                (d, ancs)
            }
            None => (
                format!("Exact-geometry short between {} [{}] and {} [{}].", s.a, s.net_a, s.b, s.net_b),
                vec![fd::Anchor { doc: "file".into(), text: set.to_string(), uuid: format!("iso-short:{}:{}", s.net_a, s.net_b), reference: pad_ref(&s.a), pin: s.a.clone(), net: s.net_a.clone(), ..Default::default() }],
            ),
        };
        out.push(Finding {
            source: source.to_string(),
            severity: "error".into(),
            rule: "gerber_iso_short".into(),
            title: format!("Gerber short: {} [{}] – {} [{}]", s.a, s.net_a, s.b, s.net_b),
            detail,
            anchors,
            fix: format!("Inspect the Gerber copper joining {} and {}, fix the layout/export clearance or sliver, and re-export the fab outputs", s.net_a, s.net_b),
            ..Default::default()
        });
    }
    for o in &r.opens {
        let (detail, anchors) = match (o.gap_nm, o.at) {
            (Some(g), Some(p)) => {
                let (xm, ym) = gerber::iso_nm_mm(p);
                (
                    format!("Exact-geometry open ({} copper islands): nearest {:.0} nm apart by ({}, {}) nm ({xm:.3}, {ym:.3} mm).", o.islands, g, p.x, p.y),
                    vec![fd::Anchor {
                        doc: "file".into(),
                        text: set.to_string(),
                        uuid: format!("iso-open:{}:{}:{}:{},{}", o.net, o.a, o.b, p.x, p.y),
                        reference: pad_ref(&o.a),
                        pin: o.a.clone(),
                        net: o.net.clone(),
                        x: xm,
                        y: ym,
                        at: true,
                        ..Default::default()
                    }],
                )
            }
            _ => (
                format!("Exact-geometry open ({} copper islands): {} and {} have no connecting copper/barrel path.", o.islands, o.a, o.b),
                vec![fd::Anchor {
                    doc: "file".into(),
                    text: set.to_string(),
                    uuid: format!("iso-open:{}:{}:{}", o.net, o.a, o.b),
                    reference: pad_ref(&o.a),
                    pin: o.a.clone(),
                    net: o.net.clone(),
                    ..Default::default()
                }],
            ),
        };
        out.push(Finding {
            source: source.to_string(),
            severity: "error".into(),
            rule: "gerber_iso_open".into(),
            title: format!("Gerber open on {}: {} disconnected from {}", o.net, o.a, o.b),
            detail,
            anchors,
            fix: format!("Inspect net {} between {} and {} (missing trace, unplated drill/via, or clear-polarity cut) and re-export the fab outputs", o.net, o.a, o.b),
            ..Default::default()
        });
    }
    if r.pads > 0 && !r.missing.is_empty() {
        let shown: Vec<String> = r.missing.iter().take(12).cloned().collect();
        let more = r.missing.len().saturating_sub(shown.len());
        out.push(Finding {
            source: source.to_string(),
            severity: "error".into(),
            rule: "gerber_iso_missing_pad".into(),
            title: format!("Gerber missing {} schematic pin pad{}", r.missing.len(), if r.missing.len() == 1 { "" } else { "s" }),
            detail: format!("Pins in the netlist with no matching copper pad: {}{}.", shown.join(", "), if more > 0 { format!(" (+{more} more)") } else { String::new() }),
            anchors: vec![fd::Anchor { doc: "file".into(), text: set.to_string(), uuid: format!("iso-missing:{}", shown.join(",")), ..Default::default() }],
            fix: "Sync the PCB from the schematic (update footprint pads) and re-export Gerbers with X2 attributes enabled".into(),
            ..Default::default()
        });
    }
    if r.verdict == iso_verify::Verdict::Inconclusive {
        let detail = if r.undecided.is_empty() { "Extraction could not certify exact connectivity on the nanometre lattice.".into() } else { r.undecided.iter().take(6).cloned().collect::<Vec<_>>().join("; ") };
        out.push(Finding {
            source: source.to_string(),
            severity: "warning".into(),
            rule: "gerber_iso_inconclusive".into(),
            title: "Gerber netlist isomorphism check inconclusive".into(),
            detail,
            anchors: vec![fd::Anchor { doc: "file".into(), text: set.to_string(), uuid: "iso-inconclusive".into(), ..Default::default() }],
            fix: "Inspect the marginal contact or clear-stroke geometry in the Gerber export and re-export cleanly".into(),
            ..Default::default()
        });
    }
    out
}
/// Every finding of a project: ERC, DRC, then the other sources in their order.
/// Lane J's standing warning (a runtime without `drc-zone-guard`, a board with filled zones) while J's review has not set its own
/// source: its finding, as J words it, so a zero-error DRC is never shown as clean. Once the review ran, its findings stand instead.
fn trust(p: &Proj) -> Vec<Finding> {
    use crate::review::stockdrc as sd;
    if !p.guard.unguarded || p.ext.contains_key(sd::SOURCE) || !p.has("drc") { return vec![] }
    let mut v = sd::findings(false, true, None).0;
    fd::assign_ids(&mut v);
    v
}
/// How many of the DRC-trust findings say the DRC cannot be trusted (they count against DRC's own chip and line).
fn untrusted(p: &Proj) -> usize {
    use crate::review::stockdrc as sd;
    let ext = p.ext.get(sd::SOURCE).map(|e| e.findings.as_slice()).unwrap_or(&[]);
    ext.iter().chain(trust(p).iter()).filter(|f| f.rule == sd::RULE_WARN).count()
}
fn all_findings(p: &Proj, only: &str) -> Vec<Finding> {
    let mut v: Vec<Finding> = vec![];
    if only.is_empty() || only == "erc" { v.extend(p.erc.findings.iter().cloned()) }
    if only.is_empty() || only == "drc" { v.extend(p.drc.findings.iter().cloned()) }
    for (id, _) in EXT_SOURCES.lock().unwrap().iter() { if only.is_empty() || only == id { if let Some(e) = p.ext.get(id) { v.extend(e.findings.iter().cloned()) } } }
    if only.is_empty() || only == crate::review::stockdrc::SOURCE { v.extend(trust(p)) }
    v
}

#[derive(Default)]
struct Src {
    sched: Sched,
    state: String,
    reason: String,
    findings: Vec<Finding>,
    counts: Counts,
    /// the last result: when (ms), how long it took, of what revision
    at: u64,
    took: u64,
    had: bool,
    cancel: Option<Arc<tokio::sync::Notify>>,
    /// why a run that may go waits for the machine ("" none), and the last run's peak memory (MB; 0 unknown)
    deferred: String,
    peak_mb: u64,
    /// a full run (the library checks too) was asked for; the last result was one; its measured peak
    full_next: bool,
    full: bool,
    peak_full_mb: u64,
    /// the machine the last result came from ("" this one)
    ran_on: String,
    /// the last result came from the open editor (kicad/edchecks.rs), of its unsaved edits; the running one's progress id there
    in_editor: bool, unsaved: bool, progress: String,
    /// the check this one waits for in the open editor ("ERC"), until it starts
    behind: String,
    /// A subsequent edit makes an editor result stale without scheduling another run.
    editor_stale: bool,
    /// the ids of the last kicad-cli result (an editor's rows the CLI did not have say so: edchecks EDITOR_ONLY)
    cli_ids: std::collections::HashSet<String>,
}
/// Findings another part of the hub puts in this list (the design review's sources: the fab's rules, the BOM, the fab outputs, the
/// datasheets...): their state and set, replaced whole each time (`put_findings`).
#[derive(Clone, Default)]
struct Ext { at: u64, findings: Vec<Finding>, counts: Counts, rev: String, meta: Value }
#[derive(Default)]
struct Proj { files: project::Files, drc: Src, erc: Src, asked: u64, loaded: bool, republish: bool, ext: BTreeMap<String, Ext>, guard: Guard }
/// Whether this runtime's DRC can be trusted on this board (review/stockdrc.rs): looked at again when the DRC result's revision changes.
#[derive(Default)]
struct Guard { rev: String, unguarded: bool }
impl Proj {
    fn request_run(&mut self, source: &str, full: bool) {
        for s in SOURCES {
            if (source.is_empty() || source == s) && self.has(s) {
                let x = self.src(s);
                x.sched.demand = true;
                x.full_next = full;
            }
        }
    }
    fn src(&mut self, s: &str) -> &mut Src { if s == "drc" { &mut self.drc } else { &mut self.erc } }
    fn has(&self, s: &str) -> bool { if s == "drc" { !self.files.pcb.is_empty() } else { !self.files.sch.is_empty() } }
}

static STATE: OnceLock<Mutex<HashMap<String, Proj>>> = OnceLock::new();
fn state() -> &'static Mutex<HashMap<String, Proj>> { STATE.get_or_init(Default::default) }
/// Which document a co-edit change is of (ET_DOCUMENT_EDITED's detail: {doc, actor, description, created, modified, deleted}): the board
/// (0) or the schematic (1); None for a library editor's (a footprint, a symbol), and for a change that touched nothing.
pub fn edit_doc(ev: &Value) -> Option<usize> {
    let d: Value = ev["detail"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
    let touched = |k: &str| match &d[k] { Value::Array(a) => !a.is_empty(), Value::Number(n) => n.as_u64().unwrap_or(0) > 0, Value::Null => false, _ => true };
    if d.is_object() && !["created", "modified", "deleted"].iter().any(|k| touched(k)) { return None }
    match d["doc"].as_str() {
        Some("pcb") => Some(0),
        Some("sch") | Some("schematic") => Some(1),
        Some(_) => None,
        None => Some(if ev["frame"]["kind"] == "FK_SCH" || ev["frame"]["kind"].as_i64() == Some(2) { 1 } else { 0 }),
    }
}
/// Canvas input delays background CLI work while the person is active.
pub fn person_touched(pro: &str) {
    PERSON.get_or_init(Default::default).lock().unwrap().insert(pro.to_string(), now_ms());
}
/// A requested check in KiCad waits for other clients using its task gate.
const OTHERS_QUIET_MS: u64 = 1_500;
/// The row of a clicked KiCad DRC/ERC marker (ET_MARKER_CLICKED's `drc_marker`) among the project's findings: (check, id).
fn clicked_row(pro: &str, ev: &Value, read: &dyn Fn(&str) -> Option<String>) -> Option<(&'static str, String, String)> {
    let m = &ev["drc_marker"];
    let kind = if ev["frame"]["kind"] == "FK_SCH" || ev["frame"]["kind"].as_i64() == Some(2) || !m["sheet_path"].as_str().unwrap_or("").is_empty() { "erc" } else { "drc" };
    let sch = with(pro, |p| p.files.sch.clone()).unwrap_or_default();
    let sheets = if kind == "erc" { super::edchecks::sheets(&sch, read) } else { HashMap::new() };
    with(pro, |p| { let fs = if kind == "drc" { &p.drc.findings } else { &p.erc.findings };
        super::edchecks::row_of(kind, m, &sheets, fs).map(|id| { let t = fs.iter().find(|f| f.id == id).map(|f| f.title.clone()).unwrap_or_default(); (kind, id, t) }) }).flatten()
}
fn marker_clicked(pro: &str, ev: &Value) {
    let (pro, ev) = (pro.to_string(), ev.clone());
    let Some(ag) = crate::agents::handle() else { eprintln!("checks: KiCad's marker clicked, no hub to show it"); return };
    let hub = ag.hub.clone();
    tokio::spawn(async move {
        let (p2, e2) = (pro.clone(), ev.clone());
        let Some((kind, id, title)) = tokio::task::spawn_blocking(move || clicked_row(&p2, &e2, &|f| std::fs::read_to_string(f).ok())).await.ok().flatten() else { eprintln!("checks: KiCad's marker clicked: no row of it in {pro}"); return };
        // the row only, not the panel: opening it beside the editor narrowed KiCad and slid the canvas under the person's pointer (their
        // next press, meant for the board, landed on the panel: Hubble, real_use). The client selects it in an open Checks panel, else
        // shows its title on the strip's checks chip, and the panel opens on it when the chip (or its tab) is pressed.
        let _ = hub.set_info(&format!("review.clicked.{}", ks::digest(&pro)), &json!({"id": id, "title": title, "at": now_ms()}).to_string()).await;
        eprintln!("checks: KiCad's {kind} marker clicked: row {id}");
    });
}
/// The person's last action in each project's KiCad (ms).
static PERSON: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);
static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
fn wake() { if let Some(n) = WAKE.get() { n.notify_one() } }
/// The runs going in the whole hub: (project|check, expected peak MB); fd::admit decides whether one more may start.
static RUNNING: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

pub fn start(hub: &Arc<Hub>) {
    *HUB.lock().unwrap() = Some(Arc::downgrade(hub));
    let _ = WAKE.set(tokio::sync::Notify::new());
    hub.register_rpc(Arc::new(ChecksRpc));
    super::mgmt::register(Arc::new(ChecksPanel));
    let h = Arc::downgrade(hub);
    tokio::spawn(async move {
        loop {
            let Some(hub) = h.upgrade() else { return };
            let wait = tick(&hub).await;
            drop(hub);
            let _ = tokio::time::timeout(Duration::from_millis(wait), WAKE.get().unwrap().notified()).await;
        }
    });
}

/// From the fork's events loop (embed.rs): the person acted in KiCad (a selection, an edit, a modified mark): runs wait QUIET_MS.
pub fn on_event(pro: &str, ev: &Value) {
    let ty = ev["type"].as_str().unwrap_or(""); let n = ev["type"].as_i64().unwrap_or(0);
    // Unsaved edits never advance the disk revision or request a check. Only a previous
    // editor result needs its state updated in the panel. Its counts stay unchanged.
    if ty == "ET_DOCUMENT_EDITED" || n == 20 {
        if let Some(k) = edit_doc(ev) {
            if let Some(p) = state().lock().unwrap().get_mut(pro) {
                let x = if k == 0 { &mut p.drc } else { &mut p.erc };
                if x.in_editor && !x.editor_stale { x.editor_stale = true; p.republish = true }
            }
        }
    }
    // a click on one of KiCad's own DRC/ERC markers: its row is the one to show
    if (ty == "ET_MARKER_CLICKED" || n == 26) && ev["drc_marker"].is_object() && ev["marker"]["set"].as_str().map_or(true, str::is_empty) { marker_clicked(pro, ev) }
    if matches!(ty, "ET_SELECTION_CHANGED" | "ET_DOCUMENT_EDITED" | "ET_MODIFIED_CHANGED" | "ET_FOCUS_IN") || matches!(n, 14 | 20 | 6 | 7) {
        person_touched(pro);
    }
}

// Revisions ----------------------------------------------------------------------------------------------------------------------

/// The schematic files of a project: every .kicad_sch in its folder and the folders below (3 deep), copies and hidden folders left out.
/// (A listing, not a read: it runs every second.)
fn sheet_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path(); let name = e.file_name().to_string_lossy().to_lowercase();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() { if depth > 0 && !name.starts_with('.') && !project::copies(&name) && !crate::plat::tcc_protected_dir(&p) { sheet_files(&p, depth - 1, out) } }
        else if name.ends_with(".kicad_sch") { out.push(p) }
        if out.len() > 256 { return }
    }
}
fn stamps(paths: &[PathBuf]) -> String {
    let mut v: Vec<String> = paths.iter().map(|p| { let s = p.to_string_lossy(); format!("{s}={:?}", super::watch::stamp(&s)) }).collect();
    v.sort();
    format!("{:016x}", v.join("\n").bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
}
/// The revisions on disk now: (ERC's: the project file and every sheet; DRC's: the board, its rules, and the sheets too, for the
/// schematic parity check).
fn disk_revs(f: &project::Files) -> (String, String) {
    let pro = PathBuf::from(&f.pro);
    let dir = pro.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut sch = vec![]; if !f.sch.is_empty() { sheet_files(&dir, 3, &mut sch) }
    let mut e = sch.clone(); e.push(pro.clone());
    let mut d = sch; d.push(pro.clone());
    if !f.pcb.is_empty() { d.push(PathBuf::from(&f.pcb)); d.push(Path::new(&f.pcb).with_extension("kicad_dru")) }
    (if f.sch.is_empty() { String::new() } else { stamps(&e) }, if f.pcb.is_empty() { String::new() } else { stamps(&d) })
}

// Cache --------------------------------------------------------------------------------------------------------------------------

fn cache_dir(hub: &Hub) -> PathBuf { hub.cfg.home.join("cache").join("checks") }
fn cache_file(hub: &Hub, pro: &str) -> PathBuf { cache_dir(hub).join(format!("{}.json", ks::digest(pro))) }
fn save(hub: &Hub, pro: &str, p: &Proj) {
    // Editor results can include unsaved changes. Never reload one as a check of the saved files.
    let one = |s: &Src| json!({"rev": s.sched.ran_rev, "at": s.at, "took": s.took, "had": s.had && !s.in_editor, "peak_mb": s.peak_mb, "peak_full_mb": s.peak_full_mb, "full": s.full, "failed": if s.state == "failed" { s.reason.clone() } else { String::new() }, "findings": s.findings.iter().map(fd::to_json).collect::<Vec<_>>()});
    let ext: serde_json::Map<String, Value> = p.ext.iter().map(|(k, e)| (k.clone(), json!({"rev": e.rev, "meta": e.meta, "at": e.at, "findings": e.findings.iter().map(fd::to_json).collect::<Vec<_>>()}))).collect();
    let v = json!({"pro": pro, "drc": one(&p.drc), "erc": one(&p.erc), "ext": ext});
    let f = cache_file(hub, pro);
    let _ = std::fs::create_dir_all(cache_dir(hub));
    let tmp = f.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() { let _ = crate::plat::fs::rename(&tmp, &f); }
}
fn load(hub: &Hub, pro: &str, p: &mut Proj) {
    let Some(v) = std::fs::read_to_string(cache_file(hub, pro)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return };
    if v["pro"] != pro { return }
    for s in SOURCES {
        let o = &v[s]; let src = p.src(s);
        src.peak_mb = o["peak_mb"].as_u64().unwrap_or(0); src.peak_full_mb = o["peak_full_mb"].as_u64().unwrap_or(0); src.full = o["full"].as_bool().unwrap_or(false);
        if !o["had"].as_bool().unwrap_or(false) { continue }
        src.findings = o["findings"].as_array().into_iter().flatten().map(fd::from_json).collect();
        src.counts = fd::counts(&src.findings);
        src.sched.ran_rev = o["rev"].as_str().unwrap_or("").into();
        src.at = o["at"].as_u64().unwrap_or(0); src.took = o["took"].as_u64().unwrap_or(0); src.had = true;
        let failed = o["failed"].as_str().unwrap_or("");
        if !failed.is_empty() { src.state = "failed".into(); src.reason = failed.into(); }
    }
    for (k, o) in v["ext"].as_object().into_iter().flatten() {
        let findings: Vec<Finding> = o["findings"].as_array().into_iter().flatten().map(fd::from_json).collect();
        register_source(k, o["meta"]["label"].as_str().unwrap_or(""));
        p.ext.insert(k.clone(), Ext { rev: o["rev"].as_str().unwrap_or("").into(), meta: o["meta"].clone(), at: o["at"].as_u64().unwrap_or(0), counts: fd::counts(&findings), findings });
    }
}

// Summary ------------------------------------------------------------------------------------------------------------------------

fn src_json(p: &Proj, s: &str, now: u64) -> Value {
    let x = if s == "drc" { &p.drc } else { &p.erc };
    if !p.has(s) { return Value::Null }
    let mut counts = x.counts; if s == "drc" { counts.warning += untrusted(p) }
    let st = state_word(x);
    let running = x.sched.running_since > 0;
    let reason = if st == "deferred" { x.deferred.trim_start_matches("deferred: ").to_string() } else { x.reason.clone() };
    let fraction = if !running || !x.behind.is_empty() { -1.0 } else { super::edchecks::fraction(&x.progress).filter(|f| *f >= 0.0).unwrap_or_else(|| fd::fraction(now.saturating_sub(x.sched.running_since), x.took)) };
    json!({"state": st, "reason": reason, "running": running, "fraction": fraction, "in_editor": x.in_editor, "unsaved": x.in_editor && x.unsaved, "behind": x.behind,
        "counts": counts.to_json(), "untrusted": s == "drc" && untrusted(p) > 0, "at": x.at, "took_ms": x.took, "rev": x.sched.ran_rev, "has_result": x.had, "peak_mb": x.peak_mb, "full": x.full, "full_next": x.full_next, "ran_on": x.ran_on, "note": if x.in_editor { super::edchecks::NOTE } else if x.full { "" } else { fd::LIBRARY_NOTE }})
}
/// none (no result yet), running, deferred (a run waits for memory or another heavy KiCad job), fresh (the result is of the design on
/// disk), stale (the design changed since), failed.
fn state_word(x: &Src) -> &'static str {
    if x.sched.running_since > 0 { "running" } else if !x.deferred.is_empty() { "deferred" } else if x.state == "failed" { "failed" } else if !x.had { "none" } else if x.editor_stale || (x.sched.ran_rev != x.sched.disk_rev && !x.sched.disk_rev.is_empty()) { "stale" } else { "fresh" }
}
fn summary(pro: &str, p: &Proj, now: u64) -> Value {
    let pick = |s: &str| { let x = if s == "drc" { &p.drc } else { &p.erc }; let mut c = x.counts; if s == "drc" { c.warning += untrusted(p) }
        p.has(s).then(|| (if x.state == "failed" && x.sched.running_since == 0 { "failed" } else { "ok" }, c, x.had)) };
    // the other sources, by id, in their order (`order`): stale once the design changed since their set
    let now_rev = format!("{}{}", p.erc.sched.disk_rev, p.drc.sched.disk_rev);
    let mut sources = serde_json::Map::new(); let mut order = vec![];
    for (id, label) in EXT_SOURCES.lock().unwrap().iter() {
        let Some(e) = p.ext.get(id) else { continue };
        let stale = !e.rev.is_empty() && !p.erc.sched.disk_rev.is_empty() && e.rev != now_rev;
        sources.insert(id.clone(), json!({"label": label, "state": if stale { "stale" } else { "fresh" }, "counts": e.counts.to_json(), "at": e.at, "rev": e.rev, "meta": e.meta, "judged": e.meta["judged"] == true}));
        order.push(id.clone());
    }
    let t = trust(p);
    if !t.is_empty() {
        use crate::review::stockdrc as sd;
        sources.insert(sd::SOURCE.into(), json!({"label": sd::LABEL, "state": "fresh", "counts": fd::counts(&t).to_json(), "at": p.drc.at, "rev": "", "meta": {"label": sd::LABEL}, "judged": false}));
        order.push(sd::SOURCE.into());
    }
    json!({"project": pro, "pcb": p.files.pcb, "sch": p.files.sch, "drc": src_json(p, "drc", now), "erc": src_json(p, "erc", now), "sources": sources, "order": order, "chip": fd::chip(pick("drc"), pick("erc"))})
}
async fn publish(hub: &Arc<Hub>, pro: &str) {
    // the DRC's trust (the runtime's capability, the board's fills), once per DRC result
    let look = with(pro, |p| (p.drc.had && p.guard.rev != p.drc.sched.ran_rev).then(|| (p.drc.sched.ran_rev.clone(), p.files.pcb.clone()))).flatten();
    if let Some((rev, pcb)) = look {
        let rt = ipc::runtime(hub).await;
        let guarded = crate::review::stockdrc::guarded(&rt.caps, &rt.version);
        let fills = guarded || tokio::task::spawn_blocking(move || std::fs::read_to_string(&pcb).map(|t| crate::review::stockdrc::has_fills(&t)).unwrap_or(false)).await.unwrap_or(false);
        if let Some(p) = state().lock().unwrap().get_mut(pro) { p.guard = Guard { rev, unguarded: !guarded && fills } }
        if !guarded && fills { use crate::review::stockdrc as sd; register_source(sd::SOURCE, sd::LABEL) }
    }
    let (v, panel) = { let m = state().lock().unwrap(); match m.get(pro) { Some(p) => { let v = summary(pro, p, now_ms()); (v.clone(), panel_json(p, v)) } None => return } };
    hub.set_info(&info_key(pro), &v.to_string()).await;
    super::mgmt::publish(hub, "checks", pro, panel).await;
}
/// The Checks panel's data (info `mgmt.checks.<digest>`): the summary, the tab's badge (errors red, else warnings amber) and the findings
/// grouped by rule, as many rows as fit (`kicad.checks.list` has the rest).
fn panel_json(p: &Proj, mut v: Value) -> Value {
    let all = all_findings(p, "");
    let c = fd::counts(&all);
    v["badge"] = json!({"n": c.error + c.warning, "tone": if c.error > 0 { "bad" } else { "warn" }});
    v["total"] = json!(all.len());
    v["groups"] = Value::Array(fd::groups_within(&all, 48_000));
    v
}
fn counts_of_slice(counts: Counts, findings: &[Finding]) -> Counts {
    if counts.error + counts.warning + counts.info + counts.excluded == findings.len() {
        counts
    } else {
        fd::counts(findings)
    }
}
fn trust_counts(p: &Proj) -> Counts {
    use crate::review::stockdrc as sd;
    if !p.guard.unguarded || p.ext.contains_key(sd::SOURCE) || !p.has("drc") {
        return Counts::default();
    }
    static TRUST_COUNTS: OnceLock<Counts> = OnceLock::new();
    *TRUST_COUNTS.get_or_init(|| fd::counts(&sd::findings(false, true, None).0))
}
fn open_counts_of(p: &Proj) -> (usize, bool) {
    let erc = counts_of_slice(p.erc.counts, &p.erc.findings);
    let drc = counts_of_slice(p.drc.counts, &p.drc.findings);
    let tr = trust_counts(p);
    let mut errors = erc.error + drc.error + tr.error;
    let mut warnings = erc.warning + drc.warning + tr.warning;
    if !p.ext.is_empty() {
        for (id, _) in EXT_SOURCES.lock().unwrap().iter() {
            if let Some(e) = p.ext.get(id) {
                let c = counts_of_slice(e.counts, &e.findings);
                errors += c.error;
                warnings += c.warning;
            }
        }
    }
    (errors + warnings, errors > 0)
}
/// Like `open_findings`, when the canonical `.kicad_pro` path is already resolved (skips `embed::resolve_pro` disk walk).
pub fn open_findings_for_pro(pro: &str) -> (usize, bool) {
    if pro.is_empty() { return (0, false) }
    with(pro, open_counts_of).unwrap_or((0, false))
}
/// The rail's Review badge (present/rail.rs): the Checks panel's own count (errors and warnings) and whether one is an error; (0, false) for
/// a project with no result. `project` is a project file or its folder.
pub fn open_findings(project: &str) -> (usize, bool) {
    let Ok(pro) = embed::resolve_pro(project) else { return (0, false) };
    open_findings_for_pro(&pro)
}
pub fn info_key(pro: &str) -> String { format!("kicad.checks.{}", ks::digest(pro)) }

// The loop -----------------------------------------------------------------------------------------------------------------------

/// Whether an agent's turn holds the lock of one of the project's documents, since when (ms; 0 none).
async fn agent_since(hub: &Arc<Hub>, f: &project::Files, held: &mut HashMap<String, u64>, pro: &str) -> u64 {
    let mut any = false;
    for d in [&f.pcb, &f.sch] {
        if d.is_empty() { continue }
        let l = crate::agents::lockrec::Lock::read(&hub.setting(&format!("lock.{}", super::canonical::doc_lock(d))).await.unwrap_or_default());
        if l.holder.is_some() { any = true }
    }
    if !any { held.remove(pro); return 0 }
    *held.entry(pro.to_string()).or_insert_with(now_ms)
}
static HELD: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

/// One look at every live project: revisions, then each check's next step. Returns how long to sleep.
async fn tick(hub: &Arc<Hub>) -> u64 {
    let now = now_ms();
    let pros: Vec<(String, project::Files)> = {
        let mut m = state().lock().unwrap();
        // live while a client asked lately, its panel is open, its KiCad is open, or a run goes
        m.retain(|k, p| now.saturating_sub(p.asked) < WATCH_MS || super::mgmt::is_open(k, "checks") || embed::gui_route(k).is_some() || p.drc.sched.running_since > 0 || p.erc.sched.running_since > 0);
        m.iter().map(|(k, p)| (k.clone(), p.files.clone())).collect()
    };
    if pros.is_empty() { return 60_000 }
    let mut sleep = TICK_MS * 5;
    // Gerbers vs board's differences (kicad/gerber/compare.rs) + exact-geometry netlist checks (iso_verify.rs), made by the plot reader, into the one list as their own source
    let diffs: Vec<super::gerber::Diffs> = std::mem::take(&mut *super::gerber::DIFFS.lock().unwrap());
    let mut iso_reports = std::mem::take(&mut *super::gerber::ISO_REPORTS.lock().unwrap());
    for (set, board, places, older) in diffs {
        let mut fs = vec![];
        if let Some(pos) = iso_reports.iter().position(|x| x.0 == set && x.1 == board) {
            let rep = iso_reports.remove(pos).2;
            fs.extend(iso_findings("gerbers", &set, &rep));
        }
        fs.extend(gerber_findings(&set, &places, older));
        let _ = set_findings(hub, &board, "gerbers", fs, json!({"label": "Gerbers vs board"})).await;
    }
    let (free, heavy, busy) = tokio::task::spawn_blocking(|| (free_mb(), heavy_job(), busy_now())).await.unwrap_or_default();
    let remote = remote_ready(hub).await;
    for (pro, files) in pros {
        let f2 = files.clone();
        let (erc_rev, drc_rev) = tokio::task::spawn_blocking(move || disk_revs(&f2)).await.unwrap_or_default();
        let agent = { let mut held = HELD.get_or_init(Default::default).lock().unwrap().clone(); let a = agent_since(hub, &files, &mut held, &pro).await; *HELD.get().unwrap().lock().unwrap() = held; a };
        let person = PERSON.get_or_init(Default::default).lock().unwrap().get(&pro).copied().unwrap_or(0);
        // Avoid even probing KiCad for background work. If a request arrives during
        // this tick its wake will let us probe on the next one.
        let requested = with(&pro, |p| p.erc.sched.demand || p.drc.sched.demand).unwrap_or(false);
        let ready = requested && super::edchecks::ready(hub, &pro).await.is_some();
        let others_busy = ready && embed::gui_route(&pro).is_some_and(|r| embed::others_busy(&r.sock, OTHERS_QUIET_MS));
        let mut acts = vec![]; let mut changed;
        {
            let mut m = state().lock().unwrap();
            let Some(p) = m.get_mut(&pro) else { continue };
            changed = std::mem::take(&mut p.republish);
            for s in SOURCES {
                if !p.has(s) { continue }
                let rev = if s == "drc" { &drc_rev } else { &erc_rev };
                let x = p.src(s);
                if x.sched.disk_rev != *rev { if !x.sched.disk_rev.is_empty() { x.sched.changed_at = now } x.sched.disk_rev = rev.clone(); changed = true }
                x.sched.agent_since = agent; x.sched.person_at = person; x.sched.free_mb = free; x.sched.heavy = heavy.clone();
                if x.sched.demand && !requested { continue }
                let next = fd::next_ignoring_machine(now, &x.sched, ready);
                let in_editor = next == Do::RunEditor;
                x.sched.need_mb = if in_editor { 0 } else if x.full_next { fd::need_full_mb(s, doc_bytes(&files, s), x.peak_full_mb) } else { fd::need_mb(s, doc_bytes(&files, s), x.peak_mb) };
                let was = std::mem::take(&mut x.deferred);
                // where a run that may go runs: here, on the person's other machine set up for checks, or not yet
                let start = |x: &mut Src, host: Option<Remote>, acts: &mut Vec<_>| {
                    if host.is_none() { RUNNING.lock().unwrap().push((format!("{pro}|{s}"), x.sched.need_mb)); }
                    x.sched.demand = false; x.sched.running_editor = in_editor;
                    let full = std::mem::take(&mut x.full_next); x.sched.running_since = now; x.sched.running_rev = rev.clone();
                    let c = Arc::new(tokio::sync::Notify::new()); x.cancel = Some(c.clone()); acts.push((s, rev.clone(), c, full, host, in_editor));
                };
                match next {
                    Do::RunEditor if others_busy => sleep = sleep.min(300),
                    Do::Run | Do::RunEditor => match if in_editor { fd::Place::Here } else { fd::place(&fd::machine_guard(&x.sched), remote.is_some(), busy) } {
                        fd::Place::Here if !fd::admit(free, &RUNNING.lock().unwrap().iter().map(|r| r.1).collect::<Vec<_>>(), x.sched.need_mb) => sleep = sleep.min(300),
                        fd::Place::Here => { start(x, None, &mut acts); changed = true }
                        fd::Place::There => { start(x, remote.clone(), &mut acts); changed = true }
                        fd::Place::Defer(why) => { x.deferred = why; sleep = sleep.min(fd::DEFER_MS) }
                    },
                    Do::Defer(why, ms) => { x.deferred = why; sleep = sleep.min(ms) }
                    Do::Cancel => { if let Some(c) = &x.cancel { c.notify_one() } }
                    Do::Wait(ms) => sleep = sleep.min(ms.max(100)),
                    Do::Nothing => {}
                }
                if x.deferred != was { changed = true }
                if x.sched.running_since > 0 { sleep = sleep.min(TICK_MS) }
            }
        }
        if changed { publish(hub, &pro).await }
        // in KiCad the two checks take its main thread one after the other: ERC (the short one) first, so its result shows at once, then
        // DRC, which says it waits for ERC until then (each with its own progress and time); elsewhere they run side by side
        if acts.len() == 2 && acts.iter().all(|a| a.5) {
            acts.sort_by_key(|a| if a.0 == "erc" { 0 } else { 1 });
            if let Some(p) = state().lock().unwrap().get_mut(&pro) { p.src(acts[1].0).behind = acts[0].0.to_uppercase() }
            let (h, p, f) = (hub.clone(), pro.clone(), files.clone());
            tokio::spawn(async move { for (s, rev, c, full, host, in_editor) in acts { run(&h, &p, &f, s, &rev, c, full, host, in_editor).await } });
        } else {
            for (s, rev, c, full, host, in_editor) in acts { let (h, p, f) = (hub.clone(), pro.clone(), files.clone()); tokio::spawn(async move { run(&h, &p, &f, s, &rev, c, full, host, in_editor).await }); }
        }
    }
    sleep
}

/// What one run found: its findings, or why it failed (None: cancelled).
type Outcome = Option<Result<Vec<Finding>, String>>;

/// Keep the scheduled backend even if KiCad opens between scheduling and dispatch.
async fn run(hub: &Arc<Hub>, pro: &str, f: &project::Files, s: &'static str, rev: &str, cancel: Arc<tokio::sync::Notify>, full: bool, host: Option<Remote>, in_editor: bool) {
    // its own turn now (it may have waited for the other check in the editor): its time and bar start here
    let waited = { let mut m = state().lock().unwrap(); m.get_mut(pro).map(|p| { let x = p.src(s); let w = !std::mem::take(&mut x.behind).is_empty(); if w { x.sched.running_since = now_ms() } w }).unwrap_or(false) };
    if waited { publish(hub, pro).await }
    let t0 = now_ms();
    let mut editor = None;
    let (o, peak) = match &host {
        Some(r) => (run_remote(hub, r, pro, f, s, &cancel, full).await, 0),
        None if in_editor => match run_editor(hub, pro, f, s, &cancel, full).await {
            Some((o, unsaved)) => { editor = Some(unsaved); (o, 0) }
            None => run_cli(hub, pro, f, s, &cancel, full).await,
        },
        None => run_cli(hub, pro, f, s, &cancel, full).await,
    };
    let took = now_ms() - t0;
    if let Some(p) = state().lock().unwrap().get_mut(pro) {
        let x = p.src(s);
        if peak > 0 { if full { x.peak_full_mb = peak } else { x.peak_mb = peak } }
        x.progress.clear();
        if let Some(Ok(fs)) = &o { x.full = full; x.ran_on = host.as_ref().map(|r| r.host.clone()).unwrap_or_default(); x.in_editor = editor.is_some(); x.editor_stale = false; x.unsaved = editor.unwrap_or(false);
            if editor.is_none() { x.cli_ids = fs.iter().map(|f| f.id.clone()).collect() } }
    }
    finish(hub, pro, s, rev, o, took).await
}

/// One run in the open editor (kicad/edchecks.rs): its outcome and whether it is of unsaved edits; None to run kicad-cli instead
/// (no editor that checks itself, or it could not take the run now).
async fn run_editor(hub: &Arc<Hub>, pro: &str, f: &project::Files, s: &str, cancel: &tokio::sync::Notify, full: bool) -> Option<(Outcome, bool)> {
    let route = super::edchecks::ready(hub, pro).await?;
    // ERC in KiCad only where its schematic editor is open: without one, RunChecks{FK_SCH} answers AS_UNHANDLED (lane B, bp.13 batch 4),
    // so kicad-cli runs it on the saved files; asked here, with no round trip.
    // DRC too before batch 6: its parity test opened a schematic editor inside the check, which asked to be shown, and a message box
    // there held KiCad's task gate (lane D, batch 4: minutes of AS_BUSY). From batch 6 the parity loads the schematic hidden.
    if !embed::has_frame(pro, "SCH") && !(s == "drc" && super::edchecks::drc_without_sch(pro)) {
        eprintln!("checks: {s} with kicad-cli: KiCad has no schematic editor open"); return None }
    // DRC's parity in KiCad would load the schematic, and bp.13 opens it over another live KiCad's lock without asking: kicad-cli then
    // (it reads the saved files, takes no lock)
    if s == "drc" && !embed::has_frame(pro, "SCH") && !f.sch.is_empty() {
        if let v @ super::locks::Verdict::Foreign { .. } = embed::lock_verdict(&f.sch) {
            eprintln!("checks: drc with kicad-cli: the schematic is held by {} (KiCad's parity would open it over that lock)", super::locks::holder_words(&v)); return None
        }
    }
    eprintln!("checks: {s} in KiCad starts (requested)");
    let pro2 = pro.to_string(); let s2 = s.to_string();
    let r = super::edchecks::run(&route, s, &f.sch, cancel, move |id| { if let Some(p) = state().lock().unwrap().get_mut(&pro2) { p.src(&s2).progress = id.to_string() } }).await;
    match r {
        super::edchecks::Ran::Found(mut fs, unsaved) => {
            if !full { fs.retain(|x| !fd::library_rule(s, &x.rule)) }
            let cli = with(pro, |p| if s == "drc" { p.drc.cli_ids.clone() } else { p.erc.cli_ids.clone() }).unwrap_or_default();
            super::edchecks::mark_editor_only(&mut fs, &cli);
            Some((Some(Ok(fs)), unsaved))
        }
        super::edchecks::Ran::Cancelled => Some((None, false)),
        super::edchecks::Ran::Failed(why) => Some((Some(Err(why)), false)),
        super::edchecks::Ran::Cli(why) => { eprintln!("checks: {s} with kicad-cli: {why}"); None }
    }
}
/// One kicad-cli run: its outcome and its peak memory (MB; 0 when this platform cannot say).
async fn run_cli(hub: &Arc<Hub>, pro: &str, f: &project::Files, s: &str, cancel: &tokio::sync::Notify, full: bool) -> (Outcome, u64) {
    let rt = ipc::runtime(hub).await;
    if rt.cli.is_empty() { return (Some(Err("KiCad is not installed on this machine (no kicad-cli)".into())), 0) }
    let dir = cache_dir(hub).join(ks::digest(pro));
    let _ = std::fs::create_dir_all(&dir);
    let Some(c) = cad::CHECKS.iter().find(|c| c.id == s) else { return (None, 0) };
    let argv = cad::fill(c.argv, &[("cli", &rt.cli), ("pcb", &f.pcb), ("sch", &f.sch), ("out", &dir.to_string_lossy())]);
    let report = dir.join(c.report);
    let _ = std::fs::remove_file(&report);
    let mut cmd = low_priority(&argv);
    if !full { cmd.env("KICAD_CONFIG_HOME", lib_free_config(hub, &rt.version)); }
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let child = match cmd.spawn() { Ok(c) => c, Err(e) => return (Some(Err(format!("could not start kicad-cli: {e}"))), 0) };
    let pid = child.id().unwrap_or(0);
    OURS.get_or_init(Default::default).lock().unwrap().push(pid);
    struct Unlist(u32);
    impl Drop for Unlist { fn drop(&mut self) { if let Some(o) = OURS.get() { o.lock().unwrap().retain(|p| *p != self.0) } } }
    let _unlist = Unlist(pid);
    let mut peak = 0u64;
    let wait = tokio::time::timeout(Duration::from_secs(RUN_SECS), child.wait_with_output());
    tokio::pin!(wait);
    let mut every = tokio::time::interval(Duration::from_millis(200));
    let res = loop {
        tokio::select! {
            r = &mut wait => break r,
            _ = cancel.notified() => return (None, peak), // the child is killed as it is dropped
            _ = every.tick() => { peak = peak.max(rss_peak_mb(pid)) }
        }
    };
    let o = match res { Ok(Ok(o)) => o, Ok(Err(e)) => return (Some(Err(format!("kicad-cli: {e}"))), peak), Err(_) => return (Some(Err(format!("{} took longer than {RUN_SECS} s", s.to_uppercase()))), peak) };
    let text = std::fs::read_to_string(&report).unwrap_or_default();
    let parsed = if s == "drc" { fd::drc(&text) } else { fd::erc(&text) };
    let out = match parsed {
        Some(mut fs) => { if !full { fs.retain(|x| !fd::library_rule(s, &x.rule)) } Some(Ok(fs)) }
        None if crate::scopeprobe::scope_failure(&String::from_utf8_lossy(&o.stderr)) && !NO_SCOPE.swap(true, std::sync::atomic::Ordering::Relaxed) => {
            eprintln!("checks: systemd made no scope ({}); runs go without one", String::from_utf8_lossy(&o.stderr).trim());
            return Box::pin(run_cli(hub, pro, f, s, cancel, full)).await
        }
        None if killed(&o.status) => Some(Err("stopped at its memory limit (the machine needed the memory)".into())),
        None => {
            let why = String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("").to_string();
            let why = if why.is_empty() { String::from_utf8_lossy(&o.stdout).trim().lines().last().unwrap_or("").to_string() } else { why };
            Some(Err(format!("kicad-cli {} failed (exit {}){}", s, o.status.code().unwrap_or(-1), if why.is_empty() { String::new() } else { format!(": {why}") })))
        }
    };
    (out, peak)
}
#[cfg(unix)] fn killed(st: &std::process::ExitStatus) -> bool { use std::os::unix::process::ExitStatusExt; st.signal() == Some(9) }
#[cfg(not(unix))] fn killed(_: &std::process::ExitStatus) -> bool { false }

/// KiCad's check of one saved document as kicad-cli reports it (JSON): DRC of a board, ERC of a schematic. For `kicad_edit`, which says
/// what an edit added to it (kedit::check_delta). None: no kicad-cli, or no report within 90 s.
pub async fn report_of(hub: &Arc<Hub>, path: &str) -> Option<Value> {
    let rt = ipc::runtime(hub).await; if rt.cli.is_empty() { return None }
    let board = path.ends_with(".kicad_pcb"); let dir = cache_dir(hub); let _ = std::fs::create_dir_all(&dir);
    let out = dir.join(format!("edit-{}-{}.json", std::process::id(), ks::digest(&format!("{path}{:?}", std::time::Instant::now()))));
    let target = if board { path.to_string() } else { root_sch(path) };
    let argv: Vec<String> = [rt.cli.as_str(), if board { "pcb" } else { "sch" }, if board { "drc" } else { "erc" }, "--format", "json", "--units", "mm", "-o", &out.to_string_lossy(), &target].iter().map(|s| s.to_string()).chain(board.then(|| "--schematic-parity".to_string())).collect();
    let mut cmd = low_priority(&argv);
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let done = tokio::time::timeout(Duration::from_secs(90), async { cmd.spawn().ok()?.wait().await.ok() }).await;
    let text = std::fs::read_to_string(&out).ok(); let _ = std::fs::remove_file(&out);
    done.ok().flatten()?; serde_json::from_str(&text?).ok()
}
/// KiCad's check of one saved document, reusing the background check's finished report when its revision matches the files on disk
/// right now (`cached_report`), otherwise running kicad-cli (`report_of`). Used for `kicad_edit`'s "before" check; the "after" check
/// always calls `report_of` directly.
pub async fn report_of_cached(hub: &Arc<Hub>, path: &str) -> Option<Value> {
    let p = path.to_string();
    if let Ok(Some(v)) = tokio::task::spawn_blocking(move || cached_report(&p)).await { return Some(v) }
    report_of(hub, path).await
}
/// The root schematic of the project `path` belongs to (a sub-sheet is checked and netlisted through its root).
fn root_sch(path: &str) -> String { let pro = ipc::pro_of(path); let root = format!("{}.kicad_sch", pro.trim_end_matches(".kicad_pro")); if !pro.is_empty() && Path::new(&root).exists() { root } else { path.to_string() } }

/// The background check's finished findings for this document, as kicad-cli's JSON would carry them (`"lib": false` when the run kept
/// no library rules, as the background's do not), when the last run is of the exact files on disk right now: fresh (its revision
/// matches the live `disk_revs` on disk and `disk_rev`, not failed, not a run in flight, and `path` is the project's canonical board
/// or root schematic). `kicad_edit`'s "before" list reads back by the words KiCad wrote (kedit::findings), which an anchor's text and
/// place carry whole; the marker makes the "after" list the same size (kedit::run drops the library rules from it too). None: run
/// kicad-cli as before.
fn cached_report(path: &str) -> Option<Value> {
    let board = path.ends_with(".kicad_pcb");
    let pro = ipc::pro_of(path); if pro.is_empty() { return None }
    let target = if board { path.to_string() } else { root_sch(path) };
    let files = with(&pro, |p| {
        let matched = if board { !p.files.pcb.is_empty() && Path::new(&p.files.pcb) == Path::new(&target) }
            else { !p.files.sch.is_empty() && Path::new(&p.files.sch) == Path::new(&target) };
        matched.then(|| p.files.clone())
    }).flatten()?;
    let (erc_rev, drc_rev) = disk_revs(&files);
    let live_rev = if board { drc_rev } else { erc_rev };
    if live_rev.is_empty() { return None }
    with(&pro, |p| {
        let x = if board { &p.drc } else { &p.erc };
        // only a local kicad-cli run on saved files matches kedit's kicad-cli after-check population (in-editor, unsaved, or remote runs differ)
        if !(x.had && x.state.is_empty() && !x.in_editor && !x.unsaved && x.ran_on.is_empty() && x.sched.running_since == 0 && !x.sched.disk_rev.is_empty() && x.sched.ran_rev == x.sched.disk_rev && x.sched.ran_rev == live_rev) { return None }
        let mut violations = vec![]; let mut unconnected = vec![];
        for f in &x.findings {
            let items: Vec<Value> = f.anchors.iter().map(|a| { let mut i = json!({"description": a.text}); if a.at { i["pos"] = json!({"x": a.x, "y": a.y}); } i }).collect();
            let v = json!({"type": f.rule, "severity": f.severity, "description": f.title, "items": items});
            if f.rule == "unconnected_items" { unconnected.push(v) } else { violations.push(v) }
        }
        // (the schematic parity's findings stand among the violations: kedit::findings reads both the same way)
        if board { Some(json!({"violations": violations, "unconnected_items": unconnected, "lib": x.full})) }
        else { Some(json!({"sheets": [{"violations": violations}], "lib": x.full})) }
    }).flatten()
}
/// The saved schematic's netlist as {reference: {pin: net}}, from kicad-cli's export (for `kicad_edit`: the nets of the parts an edit added).
pub async fn netlist_of(hub: &Arc<Hub>, path: &str) -> Option<Value> {
    let rt = ipc::runtime(hub).await; if rt.cli.is_empty() { return None }
    let dir = cache_dir(hub); let _ = std::fs::create_dir_all(&dir);
    let out = dir.join(format!("edit-{}-{}.xml", std::process::id(), ks::digest(&format!("{path}{:?}", std::time::Instant::now()))));
    let argv: Vec<String> = [rt.cli.as_str(), "sch", "export", "netlist", "--format", "kicadxml", "-o", &out.to_string_lossy(), &root_sch(path)].iter().map(|s| s.to_string()).collect();
    let mut cmd = low_priority(&argv);
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let done = tokio::time::timeout(Duration::from_secs(90), async { cmd.spawn().ok()?.wait().await.ok() }).await;
    let text = std::fs::read_to_string(&out).ok(); let _ = std::fs::remove_file(&out);
    done.ok().flatten()?; Some(netlist_pins(&text?))
}
/// Export a schematic to a temporary KiCad S-expression `.net` file for `kicad_edit`'s `import_netlist`.
/// Caller is responsible for removing the returned temporary file after `ImportNetlist` finishes.
pub async fn export_netlist(hub: &Arc<Hub>, sch_path: &str) -> Result<String, String> {
    let rt = ipc::runtime(hub).await;
    if rt.cli.is_empty() { return Err("kicad-cli is not available to export a netlist from the schematic".into()) }
    let src = root_sch(sch_path);
    if !Path::new(&src).is_file() { return Err(format!("schematic not found: {src}")) }
    let dir = cache_dir(hub);
    let _ = std::fs::create_dir_all(&dir);
    let out = dir.join(format!("import-{}-{}.net", std::process::id(), ks::digest(&format!("{src}{:?}", std::time::Instant::now()))));
    let argv: Vec<String> = [rt.cli.as_str(), "sch", "export", "netlist", "--format", "kicadsexpr", "-o", &out.to_string_lossy(), &src].iter().map(|s| s.to_string()).collect();
    let mut cmd = low_priority(&argv);
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let output = tokio::time::timeout(Duration::from_secs(90), cmd.output()).await
        .map_err(|_| "kicad-cli sch export netlist timed out".to_string())?
        .map_err(|e| format!("kicad-cli sch export netlist failed to start: {e}"))?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&out);
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("kicad-cli sch export netlist failed: {}", if err.is_empty() { output.status.to_string() } else { err }));
    }
    Ok(out.to_string_lossy().into_owned())
}
/// {reference: {pin: net}} from KiCad's XML netlist: each `<net name="N">`'s `<node ref="R" pin="P">`.
pub fn netlist_pins(xml: &str) -> Value {
    let attr = |tag: &str, k: &str| -> Option<String> { let i = tag.find(&format!(" {k}=\""))? + k.len() + 3; let e = tag[i..].find('"')?; Some(tag[i..i + e].replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"")) };
    let mut out = serde_json::Map::new(); let mut net = String::new();
    for tag in xml.split('<').skip(1) { let tag = tag.split('>').next().unwrap_or("");
        if tag.starts_with("net ") { net = attr(tag, "name").unwrap_or_default() }
        else if tag.starts_with("node ") { if let (Some(r), Some(p)) = (attr(tag, "ref"), attr(tag, "pin")) { out.entry(r).or_insert_with(|| json!({}))[p] = json!(net) } } }
    Value::Object(out)
}
/// A KiCad settings folder whose global footprint and symbol tables are empty (`KICAD_CONFIG_HOME`, every platform): kicad-cli then
/// loads only the project's own libraries (fd::library_rule). KiCad reads `<KICAD_CONFIG_HOME>/<major.minor>/`.
fn lib_free_config(hub: &Hub, version: &str) -> PathBuf {
    let root = cache_dir(hub).join("kicad-config");
    let mm: String = { let mut it = version.split(['.', '-']); match (it.next(), it.next()) { (Some(a), Some(b)) if !a.is_empty() => format!("{a}.{b}"), _ => String::new() } };
    for v in ["10.99", "10.0", "9.0"].into_iter().map(String::from).chain((!mm.is_empty()).then_some(mm)) {
        let d = root.join(&v);
        if d.join("fp-lib-table").is_file() { continue }
        let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::write(d.join("fp-lib-table"), "(fp_lib_table\n  (version 7)\n)\n");
        let _ = std::fs::write(d.join("sym-lib-table"), "(sym_lib_table\n  (version 7)\n)\n");
    }
    root
}

/// kicad-cli at a low priority, in a scope of its own outside the hub's where systemd can make one (Linux: `systemd-run --user --scope`
/// in bpkicad.slice, MemoryMax 50%, so a runaway run is stopped alone and the hub's scope is never the one picked), then `nice -n 15`;
/// below-normal priority on Windows. Its folder is the root: every path is absolute.
pub(crate) fn low_priority(argv: &[String]) -> tokio::process::Command {
    #[cfg(unix)] let mut c = {
        // only where the hub's probe found scopes usable (memscope.rs), with only the properties this systemd takes
        let scope = cfg!(target_os = "linux") && std::env::var_os("BACKPLANE_CHECKS_NO_SCOPE").is_none() && !NO_SCOPE.load(std::sync::atomic::Ordering::Relaxed) && crate::memscope::usable() && on_path("systemd-run")
            && std::env::var_os("XDG_RUNTIME_DIR").map_or(false, |d| Path::new(&d).join("bus").exists());
        let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, if scope { "systemd-run" } else { "nice" });
        if scope {
            c.args(["--user", "--scope", "-q", "--collect", "--slice=bpkicad.slice"]);
            for p in ["MemoryMax=50%", "ManagedOOMPreference=none"] { if crate::memscope::takes(p) { c.args(["-p", p]); } }
            c.args(["--", "nice"]);
        }
        c.arg("-n").arg("15").args(argv); c
    };
    #[cfg(windows)] let mut c = { const BELOW_NORMAL: u32 = 0x0000_4000; let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &argv[0]); c.args(&argv[1..]); c.creation_flags(crate::plat::proc::NO_WINDOW | BELOW_NORMAL); c };
    c.current_dir(std::path::MAIN_SEPARATOR_STR);
    c
}

// Another machine ----------------------------------------------------------------------------------------------------------------

/// The person's other machine checks may run on: the setting `checks.remote` (an ssh destination, "h@backplane"; empty, the default:
/// never), and its kicad-cli, the same build as this machine's (its `--version` the same): `checks.remote.cli`, else the runtime of
/// the same name in `~/.cache/bp-kembed-remote/kicad/` or `~/.backplane-gpui-fresh/home/kicad/` there. Only the project's design files
/// go there (its .kicad_pro, board, rules, sheets and project library tables), into `~/.cache/backplane-checks/<digest>/`. A Boat is
/// never used for this: design files leave the person's machines only where they say so.
#[derive(Clone, Debug, PartialEq)]
pub struct Remote { pub host: String, pub cli: String }
fn remote_version_probe_script(cands: &str, timeout_secs: u64) -> String {
    format!(
        "t=$(mktemp -d) || exit 1; trap 'rm -rf \"$t\"' EXIT; trap 'rm -rf \"$t\"; exit 129' HUP; trap 'rm -rf \"$t\"; exit 130' INT; trap 'rm -rf \"$t\"; exit 143' TERM; \
         for s in 10.99:7 10.0:6 9.0:3 8.0:3; do d=${{s%:*}}; sv=${{s#*:}}; mkdir -p \"$t/$d\"; printf '{{\"api\":{{\"enable_server\":false,\"interpreter_path\":\"/nonexistent/bp-probe-python\"}},\"meta\":{{\"filename\":\"kicad_common.json\",\"version\":%s}}}}' \"$sv\" > \"$t/$d/kicad_common.json\"; done; \
         export KICAD_CONFIG_HOME=\"$t\" KICAD_CACHE_HOME=\"$t/cache\" KICAD_DOCUMENTS_HOME=\"$t/documents\" KICAD_INHIBIT_SETTINGS_WRITES=1; \
         if command -v python3 >/dev/null 2>&1 && python3 -c \"\" >/dev/null 2>&1; then \
           run_bounded() {{ python3 -c 'import os,signal,subprocess,sys,time
p=subprocess.Popen([sys.argv[1],\"--version\"],stdout=subprocess.PIPE,stderr=subprocess.PIPE,start_new_session=True)
try:
 o,_=p.communicate(timeout={timeout_secs})
except subprocess.TimeoutExpired:
 try: os.killpg(p.pid,signal.SIGTERM)
 except OSError: pass
 time.sleep(0.2)
 try: os.killpg(p.pid,signal.SIGKILL)
 except OSError: pass
 p.wait()
 sys.exit(124)
sys.stdout.buffer.write(o)
sys.exit(p.returncode)' \"$1\"; }}; \
         else \
           exit 127; \
         fi; \
         for c in {cands}; do if [ -x \"$c\" ]; then \
           v=$(run_bounded \"$c\") || continue; \
           [ -n \"$v\" ] || continue; \
           printf '%s\\t%s\\n' \"$c\" \"$v\"; exit 0; \
         fi; done; exit 1"
    )
}

fn remote_probe_ssh_secs(cands: &str, per_cand_secs: u64) -> u64 {
    let count = cands.split_whitespace().count().max(1) as u64;
    count.saturating_mul(per_cand_secs.saturating_add(2)).saturating_add(10)
}

/// (host, remote cli, local cli, local version) -> the probe's answer, so a host is asked once per local build version
static PROBED: Mutex<Option<((String, String, String, String), Option<Remote>)>> = Mutex::new(None);
async fn remote_ready(hub: &Arc<Hub>) -> Option<Remote> {
    const REMOTE_PROBE_SECS: u64 = 15;
    let host = hub.setting("checks.remote").await.unwrap_or_default();
    if host.is_empty() || crate::copy::on() { return None }
    let cli_set = hub.setting("checks.remote.cli").await.unwrap_or_default();
    let rt = ipc::runtime(hub).await;
    if rt.cli.is_empty() { return None }
    let cli = rt.cli.clone();
    let here = tokio::task::spawn_blocking(move || ipc::cli_version_output(&cli)).await.ok().flatten().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if here.is_empty() {
        eprintln!("checks: local kicad-cli at {} did not report a version; checks stay on this machine", rt.cli);
        return None;
    }
    let key = (host.clone(), cli_set.clone(), rt.cli.clone(), here.clone());
    if let Some((k, v)) = PROBED.lock().unwrap().clone() { if k == key { return v } }
    let name = Path::new(&rt.cli).parent().and_then(Path::parent).and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let cands = if cli_set.is_empty() { format!("$HOME/.cache/bp-kembed-remote/kicad/{name}/bin/kicad-cli $HOME/.backplane-gpui-fresh/home/kicad/{name}/bin/kicad-cli") } else { cli_set.clone() };
    let script = remote_version_probe_script(&cands, REMOTE_PROBE_SECS);
    let out = ssh(&host, &script, remote_probe_ssh_secs(&cands, REMOTE_PROBE_SECS)).await;
    let found = out.ok().and_then(|o| { let (c, v) = o.trim().split_once('\t')?; (v.trim() == here).then(|| Remote { host: host.clone(), cli: c.to_string() }) });
    if found.is_none() { eprintln!("checks: {host} has no kicad-cli of this build ({here}); checks stay on this machine"); }
    *PROBED.lock().unwrap() = Some((key, found.clone()));
    found
}
/// A shell script run on the other machine (ssh, no prompts), its output; Err on failure or after `secs`.
async fn ssh(host: &str, script: &str, secs: u64) -> Result<String, String> {
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Net, "ssh");
    c.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", host, "sh", "-c", &shell_quote(script)]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(secs), c.output()).await {
        Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
        Ok(Ok(o)) => Err(String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("ssh failed").to_string()),
        Ok(Err(e)) => Err(e.to_string()), Err(_) => Err(format!("{host} did not answer in {secs} s")),
    }
}
/// A word for a remote shell: single-quoted.
pub fn shell_quote(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }
/// The project's design files the checks read, relative to its folder: the project file, board, rules, every sheet, project library tables.
pub fn design_files(dir: &Path, f: &project::Files) -> Vec<String> {
    let rel = |p: &Path| p.strip_prefix(dir).ok().map(|r| r.to_string_lossy().replace('\\', "/"));
    let mut v: Vec<String> = vec![];
    let mut add = |p: PathBuf| if p.is_file() { if let Some(r) = rel(&p) { if !v.contains(&r) { v.push(r) } } };
    add(PathBuf::from(&f.pro));
    if !f.pcb.is_empty() { add(PathBuf::from(&f.pcb)); add(Path::new(&f.pcb).with_extension("kicad_dru")); }
    let mut sch = vec![]; if !f.sch.is_empty() { sheet_files(dir, 3, &mut sch) }
    for p in sch { add(p) }
    add(dir.join("fp-lib-table")); add(dir.join("sym-lib-table"));
    v
}
/// One check on the other machine: the design files copied there, the same command as here, its report read back.
async fn run_remote(hub: &Arc<Hub>, r: &Remote, pro: &str, f: &project::Files, s: &str, cancel: &tokio::sync::Notify, full: bool) -> Outcome {
    let Some(c) = cad::CHECKS.iter().find(|c| c.id == s) else { return None };
    let dir = Path::new(&f.pro).parent().map(Path::to_path_buf).unwrap_or_default();
    let list = { let (d, f) = (dir.clone(), f.clone()); tokio::task::spawn_blocking(move || design_files(&d, &f)).await.unwrap_or_default() };
    let rdir = format!(".cache/backplane-checks/{}", ks::digest(pro));
    let tmp = cache_dir(hub).join(format!("{}.files", ks::digest(pro)));
    let _ = std::fs::create_dir_all(cache_dir(hub));
    if let Err(e) = std::fs::write(&tmp, list.join("\n")) { return Some(Err(format!("the list of design files: {e}"))) }
    if let Err(e) = ssh(&r.host, &format!("mkdir -p $HOME/{rdir}/proj $HOME/{rdir}/out"), 20).await { return Some(Err(format!("{} cannot be reached: {e}", r.host))) }
    let mut rs = crate::proc::tokio_cmd(crate::proc::Kind::Net, "rsync");
    rs.args(["-a", "--files-from"]).arg(&tmp).arg("-e").arg("ssh -o BatchMode=yes -o ConnectTimeout=5").arg(format!("{}/", dir.display())).arg(format!("{}:{rdir}/proj/", r.host)).kill_on_drop(true);
    match tokio::select! { o = rs.output() => o, _ = cancel.notified() => return None } {
        Ok(o) if o.status.success() => {}
        Ok(o) => return Some(Err(format!("copying the design to {} failed: {}", r.host, String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("")))),
        Err(e) => return Some(Err(format!("rsync: {e}"))),
    }
    let rel = |p: &str| Path::new(p).strip_prefix(&dir).map(|x| format!("$HOME/{rdir}/proj/{}", x.to_string_lossy())).unwrap_or_default();
    let argv = cad::fill(c.argv, &[("cli", &r.cli), ("pcb", &rel(&f.pcb)), ("sch", &rel(&f.sch)), ("out", &format!("$HOME/{rdir}/out"))]);
    let cmd = argv.iter().map(|a| if a.contains("$HOME") { format!("\"{a}\"") } else { shell_quote(a) }).collect::<Vec<_>>().join(" ");
    let cfg = if full { String::new() } else { format!("K=$HOME/{rdir}/../kicad-config; for v in 10.99 10.0 9.0; do mkdir -p $K/$v; [ -f $K/$v/fp-lib-table ] || printf '(fp_lib_table\\n  (version 7)\\n)\\n' > $K/$v/fp-lib-table; [ -f $K/$v/sym-lib-table ] || printf '(sym_lib_table\\n  (version 7)\\n)\\n' > $K/$v/sym-lib-table; done; export KICAD_CONFIG_HOME=$K; ") };
    let script = format!("{cfg}mkdir -p $HOME/{rdir}/out && rm -f $HOME/{rdir}/out/{rep} && nice -n 10 {cmd} >/dev/null 2>&1; cat $HOME/{rdir}/out/{rep}", rep = c.report);
    let text = tokio::select! { o = ssh(&r.host, &script, RUN_SECS) => o, _ = cancel.notified() => return None };
    let text = match text { Ok(t) => t, Err(e) => return Some(Err(format!("{s} on {} failed: {e}", r.host))) };
    match if s == "drc" { fd::drc(&text) } else { fd::erc(&text) } {
        Some(mut fs) => { if !full { fs.retain(|x| !fd::library_rule(s, &x.rule)) } Some(Ok(fs)) }
        None => Some(Err(format!("{s} on {} gave no report", r.host))),
    }
}

// The machine ----------------------------------------------------------------------------------------------------------------------

/// Whether this machine is busy now: its load at or past its cores (Linux; never elsewhere).
fn busy_now() -> bool {
    let load = std::fs::read_to_string("/proc/loadavg").ok().and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0);
    load > 0.0 && load >= std::thread::available_parallelism().map_or(1, |n| n.get()) as f64
}
/// Memory available now (MB; 0 when this platform cannot say: the guard then does not hold runs back).
fn free_mb() -> u64 {
    // a test hub says how much is free (embed_checks_e2e's low-memory case)
    if let Some(n) = std::env::var("BACKPLANE_CHECKS_FREE_MB").ok().and_then(|v| v.parse().ok()) { return n }
    std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| m.lines().find(|l| l.starts_with("MemAvailable:"))?.split_whitespace().nth(1)?.parse::<u64>().ok()).map_or(0, |kb| kb / 1024)
}
/// A process's peak resident memory so far (MB; Linux, 0 elsewhere).
fn rss_peak_mb(pid: u32) -> u64 {
    if pid == 0 { return 0 }
    std::fs::read_to_string(format!("/proc/{pid}/status")).ok().and_then(|t| t.lines().find(|l| l.starts_with("VmHWM:"))?.split_whitespace().nth(1)?.parse::<u64>().ok()).map_or(0, |kb| kb / 1024)
}
/// Another heavy KiCad job on this machine, in words ("" none): a long job in an open KiCad (a DRC, a zone fill, a load), or a
/// kicad-cli this hub did not start (an agent's export, a release's checks). Linux reads /proc; elsewhere only the open KiCad's jobs.
fn heavy_job() -> String {
    if let Some(t) = super::progress::running().into_iter().next() { return if t.is_empty() { "a job in KiCad".into() } else { format!("{t} in KiCad") } }
    let mine: Vec<u32> = OURS.get_or_init(Default::default).lock().unwrap().clone();
    let Ok(rd) = std::fs::read_dir("/proc") else { return String::new() };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if mine.contains(&pid) { continue }
        if std::fs::read_to_string(format!("/proc/{pid}/comm")).map_or(false, |c| c.trim() == "kicad-cli") { return "another kicad-cli".into() }
    }
    String::new()
}
/// systemd would not make a scope here once: every run after goes without one.
static NO_SCOPE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn on_path(c: &str) -> bool { std::env::var_os("PATH").map_or(false, |p| std::env::split_paths(&p).any(|d| d.join(c).is_file())) }
/// The kicad-cli runs this hub has going (their PIDs).
static OURS: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
fn doc_bytes(f: &project::Files, s: &str) -> u64 { std::fs::metadata(if s == "drc" { &f.pcb } else { &f.sch }).map_or(0, |m| m.len()) }

async fn finish(hub: &Arc<Hub>, pro: &str, s: &str, rev: &str, o: Outcome, took: u64) {
    { let k = format!("{pro}|{s}"); RUNNING.lock().unwrap().retain(|r| r.0 != k); }
    let ran = matches!(o, Some(Ok(_)));
    {
        let mut m = state().lock().unwrap();
        let Some(p) = m.get_mut(pro) else { return };
        let x = p.src(s);
        x.sched.running_since = 0; x.sched.running_editor = false; x.sched.running_rev.clear(); x.cancel = None;
        match o {
            None => {} // cancelled: the newer revision runs next
            Some(Ok(fs)) => { x.counts = fd::counts(&fs); x.findings = fs; x.sched.ran_rev = rev.into(); x.at = now_ms(); x.took = took; x.had = true; x.state.clear(); x.reason.clear(); }
            Some(Err(why)) => { x.state = "failed".into(); x.reason = why; x.sched.ran_rev = rev.into(); x.at = now_ms(); }
        }
        save(hub, pro, p);
    }
    publish(hub, pro).await;
    if s == "drc" && ran { formal_after_drc(hub, pro).await }
    wake();
}
/// The proved invariants (kicad/formal: what DRC does not check, each check sound by a Lean theorem) of a board that has a rules
/// file beside it (`<board>.kicad_formal`), as their own source, read again after each DRC of the board. No rules file: nothing.
async fn formal_after_drc(hub: &Arc<Hub>, pro: &str) {
    let Some(pcb) = with(pro, |p| p.files.pcb.clone()).filter(|p| !p.is_empty()) else { return };
    let path = std::path::PathBuf::from(pcb);
    if !super::formal::rules_path(&path).is_file() { return }
    let fs = tokio::task::spawn_blocking(move || super::formal::check_file(&path)).await.unwrap_or_default();
    let _ = set_findings(hub, pro, super::formal::SOURCE, fs.iter().map(formal_finding).collect(), json!({"label": "Proved invariants"})).await;
}
/// A proved check's finding in the list's form: its invariant as the rule, its place as the anchor.
pub fn formal_finding(f: &super::checks::Finding) -> Finding {
    let rule = f.kind.strip_prefix("formal/").unwrap_or(&f.kind).to_string();
    Finding { severity: f.severity.clone(), title: format!("Proved invariant broken: {rule}"), rule, detail: f.text.clone(),
        anchors: if f.place.is_empty() { vec![] } else { vec![fd::Anchor { doc: "pcb".into(), text: f.place.clone(), ..Default::default() }] },
        fix: "Move the copper or parts named here, or change the rule in the board's .kicad_formal file if the design intent changed".into(), ..Default::default() }
}

// Requests -----------------------------------------------------------------------------------------------------------------------

/// The project a request names, known to this hub; it is kept live from now on.
async fn named(hub: &Arc<Hub>, p: &Value) -> Result<String, String> {
    let raw = p["project"].as_str().or_else(|| p["path"].as_str()).unwrap_or("");
    if !crate::plat::fs::is_abs(raw) { return Err("project must be an absolute path (.kicad_pro, .kicad_pcb, .kicad_sch, or project folder)".into()) }
    let files = super::xprobe::files_of(raw).ok_or_else(|| format!("no KiCad project (.kicad_pro) found for {raw}"))?;
    let root = Path::new(&files.pro).parent().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
    if !super::known_root(hub, &root, "").await { return Err(format!("{} is not in a project this hub knows", files.pro)) }
    let pro = files.pro.clone();
    let fresh = {
        let mut m = state().lock().unwrap();
        let e = m.entry(pro.clone()).or_default();
        e.files = files; e.asked = now_ms();
        let first = !e.loaded; e.loaded = true; first
    };
    if fresh {
        let mut tmp = Proj::default();
        load(hub, &pro, &mut tmp);
        let mut m = state().lock().unwrap();
        if let Some(e) = m.get_mut(&pro) { for s in SOURCES { let (a, b) = (e.src(s), tmp.src(s)); if !a.had && b.had { std::mem::swap(a, b) } } for (k, x) in tmp.ext { e.ext.entry(k).or_insert(x); } }
        drop(m);
        wake();
    }
    Ok(pro)
}
fn with<T>(pro: &str, f: impl FnOnce(&Proj) -> T) -> Option<T> { state().lock().unwrap().get(pro).map(f) }
fn find(pro: &str, id: &str) -> Option<Finding> {
    with(pro, |p| all_findings(p, "").into_iter().find(|f| f.id == id)).flatten()
}

pub async fn request(hub: &Arc<Hub>, method: &str, p: &Value) -> Result<Value, String> {
    let pro = named(hub, p).await?;
    let src = p["source"].as_str().unwrap_or("");
    if !src.is_empty() && !known_source(src) && method != "kicad.checks.set" { return Err(format!("unknown source {src}")) }
    match method {
        "kicad.checks.watch" => Ok(with(&pro, |x| summary(&pro, x, now_ms())).unwrap_or(Value::Null)),
        "kicad.checks.run" => {
            if let Some(x) = state().lock().unwrap().get_mut(&pro) { x.request_run(src, p["full"] == true) }
            wake();
            Ok(json!({"project": pro, "queued": true}))
        }
        "kicad.checks.list" => {
            let (sev, q, rule) = (p["severity"].as_str().unwrap_or(""), p["q"].as_str().unwrap_or(""), p["rule"].as_str().unwrap_or(""));
            let offset = p["offset"].as_u64().unwrap_or(0) as usize; let limit = p["limit"].as_u64().unwrap_or(500).min(2000) as usize;
            Ok(with(&pro, |x| {
                let all = all_findings(x, src);
                let mut l = fd::filter(&all, sev, q);
                if !rule.is_empty() { l.retain(|f| f.rule == rule) }
                let rows = p["rows"] == true;
                json!({"summary": summary(&pro, x, now_ms()), "total": l.len(), "offset": offset, "findings": l.iter().skip(offset).take(limit).map(|f| if rows { fd::row_json(f) } else { fd::to_json(f) }).collect::<Vec<_>>()})
            }).unwrap_or(Value::Null))
        }
        "kicad.checks.set" => {
            let fs: Vec<Finding> = p["findings"].as_array().into_iter().flatten().map(fd::from_json).collect();
            let n = fs.len();
            set_findings(hub, &pro, src, fs, p["meta"].clone()).await?;
            Ok(json!({"project": pro, "source": src, "findings": n}))
        }
        "kicad.checks.focus" => {
            // each step's time (BACKPLANE_HUB_TIMING=1: one HUB_TIMING line, as xprobe's), and in the reply
            let t0 = std::time::Instant::now(); let mut steps: Vec<(&str, u64)> = vec![];
            let mut mark = |s: &'static str| steps.push((s, t0.elapsed().as_micros() as u64 / 100));
            let f = find(&pro, p["id"].as_str().unwrap_or("")).ok_or("no such finding (the checks ran again: list them anew)")?;
            mark("found");
            // an editor that selects by item and place (bp.13 embed-checks): the exact items (a track, a via, a zone), the box round them
            let route = super::edchecks::ready(hub, &pro).await;
            mark("ready");
            if let Some(route) = route {
                // the sheets' names only when the editor has not given the sheet's path already (a big schematic is slow to read)
                let need = f.anchors.first().is_some_and(|a| a.doc == "sch" && super::edchecks::seen_path(&a.sheet).is_none());
                let sch = with(&pro, |p| p.files.sch.clone()).unwrap_or_default();
                let sheets = if need { tokio::task::spawn_blocking(move || super::edchecks::sheets(&sch, &|p| std::fs::read_to_string(p).ok())).await.unwrap_or_default() } else { HashMap::new() };
                if let Some(m) = super::edchecks::select_items(&f, &sheets) {
                    mark("sheets");
                    let frame = if m["kind"] == "FK_SCH" { "SCH" } else { "PCB" };
                    let _ = embed::show_for(&pro, frame, "").await;
                    mark("shown");
                    let o = embed::gui_call(&route, "kiapi.backplane.embed.SelectItems", m.clone()).await;
                    mark("selected");
                    let timing: Vec<Value> = steps.iter().map(|(s, t)| json!([s, *t as f64 / 10.0])).collect();
                    if std::env::var_os("BACKPLANE_HUB_TIMING").is_some() { eprintln!("HUB_TIMING {}", json!({"what": "kicad.checks.focus", "steps": timing})) }
                    if o["ok"].as_bool().unwrap_or(false) {
                        let missing = o["message"]["ids_not_found"].as_array().map_or(0, |a| a.len());
                        return Ok(json!({"project": pro, "id": f.id, "kicad": true, "select": m, "ids_not_found": missing, "timing": timing}))
                    }
                }
            }
            let mut sel = fd::select_params(&f);
            sel["project"] = json!(pro);
            sel["quick"] = json!(true); // a person's press: answered once the frame on screen has it (xprobe.rs), hidden frames after
            let empty = ["references", "pins", "nets"].iter().all(|k| sel[*k].as_array().map_or(true, |a| a.is_empty()));
            if empty {
                // nothing with a name (a board edge, a drawing): show the editor
                let shown = embed::show_for(&pro, sel["show"].as_str().unwrap_or("PCB"), "").await.is_ok();
                return Ok(json!({"project": pro, "id": f.id, "kicad": shown, "select": sel}))
            }
            let mut out = super::xprobe::select(hub, &sel).await?;
            out["id"] = json!(f.id); out["select"] = sel;
            Ok(out)
        }
        "kicad.checks.fix" => {
            let f = find(&pro, p["id"].as_str().unwrap_or("")).ok_or("no such finding (the checks ran again: list them anew)")?;
            Ok(json!({"project": pro, "id": f.id, "text": fd::fix_message(&f, &pro)}))
        }
        _ => Err("unknown method".into()),
    }
}

/// The Checks tab of the management panels (kicad/mgmt.rs): a client shows the project, so its checks are kept live and published.
pub struct ChecksPanel;
impl super::mgmt::Panel for ChecksPanel {
    fn id(&self) -> &'static str { "checks" }
    fn label(&self) -> &'static str { "Checks" }
    fn watch(&self, hub: &Arc<Hub>, project: &str) {
        let (hub, p) = (hub.clone(), json!({"project": project}));
        tokio::spawn(async move { if let Ok(pro) = named(&hub, &p).await { publish(&hub, &pro).await } });
    }
}

pub struct ChecksRpc;
impl RpcHandler for ChecksRpc {
    fn methods(&self) -> &'static [&'static str] { &["kicad.checks.watch", "kicad.checks.run", "kicad.checks.list", "kicad.checks.focus", "kicad.checks.fix", "kicad.checks.set"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if method == "kicad.checks.focus" && crate::copy::on() { return vec![json!({"t":"reply","id":id,"ok":false,"error":"a hub on a copied log (BACKPLANE_COPY=1) does not control GUI KiCad"})] }
            match request(hub, method, p).await {
                Ok(v) => vec![json!({"t":"reply","id":id,"ok":true,"result":v})],
                Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A runtime without drc-zone-guard on a board with fills: a clean DRC shows lane J's warning (as J words it) and is not "DRC ✓";
    /// once J's review set its source, its findings stand instead (a second-opinion note leaves DRC clean).
    /// A real ET_MARKER_CLICKED (Collar on bp.13 batch 3, run 5) finds its row among the project's DRC findings, the same as the
    /// editor's run gave them (items_detail in the event, KIIDs in the row); a host marker's click is not this one's.
    #[test] fn a_kicad_marker_click_finds_its_row() {
        let ev: Value = serde_json::from_str(r#"{"seq":"68","type":"ET_MARKER_CLICKED","frame":{"kind":"FK_PCB","document":"/c/collar_main.kicad_pcb"},"selection":{},
            "drc_marker":{"type":"clearance","severity":"error","message":"Clearance violation (netclass 'Default' clearance 0.1000 mm; actual 0.0809 mm)","at_nm":{"x_nm":"97870000","y_nm":"99485000"},
            "items":[{"value":"c9f15f8a-bf39-4aea-963b-9c8e4dd436e9"},{"value":"d91667ae-f923-50be-ade8-fe5056fa2eb3"}],"id":{"value":"d5e72a3b-ba7d-40f1-9233-49be5b27d386"},"layer":"F.Cu",
            "items_detail":[{"id":{"value":"c9f15f8a-bf39-4aea-963b-9c8e4dd436e9"},"description":"Track [<no net>] on F.Cu, length 10.0000 mm","at_nm":{"x_nm":"95000000","y_nm":"99690945"}},{"id":{"value":"d91667ae-f923-50be-ade8-fe5056fa2eb3"},"description":"Pad 2 [GND] of U3 on F.Cu","at_nm":{"x_nm":"98170000","y_nm":"99350000"}}],"group":"violation"}}"#).unwrap();
        let rep = super::super::edchecks::report("drc", &[ev["drc_marker"].clone(), json!({"type": "track_dangling", "severity": "warning", "message": "Track has unconnected end", "items": [{"value": "c9f15f8a-bf39-4aea-963b-9c8e4dd436e9"}]})], &super::super::edchecks::detail_of_markers(&[ev["drc_marker"].clone()]), &HashMap::new());
        let fs = fd::drc(&rep.to_string()).unwrap();
        let hit = fs.iter().find(|f| f.rule == "clearance").unwrap(); let (want, title) = (hit.id.clone(), hit.title.clone());
        let pro = "/c/collar_main.kicad_pro";
        { let mut m = state().lock().unwrap(); let mut p = Proj::default(); p.files.pcb = "/c/collar_main.kicad_pcb".into(); p.drc.findings = fs; m.insert(pro.into(), p); }
        assert_eq!(clicked_row(pro, &ev, &|_| None), Some(("drc", want, title)), "its row and its title (the strip's chip says it while the Checks panel is shut)");
        assert_eq!(clicked_row("/other.kicad_pro", &ev, &|_| None), None, "another project's");
        state().lock().unwrap().remove(pro);
    }
    /// Which edits make an editor result stale: a board or schematic change that touched something; not a library editor's, not an empty one.
    #[test] fn an_edit_event_counts_for_its_document_only() {
        let ev = |d: Value| json!({"type": "ET_DOCUMENT_EDITED", "frame": {}, "detail": d.to_string()});
        assert_eq!(edit_doc(&ev(json!({"doc": "pcb", "actor": "person", "modified": ["a"]}))), Some(0));
        assert_eq!(edit_doc(&ev(json!({"doc": "sch", "actor": "agent:t1", "created": ["b"]}))), Some(1));
        assert_eq!(edit_doc(&ev(json!({"doc": "footprint", "modified": ["c"]}))), None, "a library editor's");
        assert_eq!(edit_doc(&ev(json!({"doc": "pcb", "description": "DRC", "created": [], "modified": [], "deleted": []}))), None, "nothing touched");
        assert_eq!(edit_doc(&json!({"type": "ET_DOCUMENT_EDITED", "frame": {"kind": "FK_SCH"}})), Some(1), "no detail: the frame says");
    }
    #[test] fn human_edits_only_age_editor_results_until_run_is_requested() {
        let pro = "/checkrun-test/edits/a.kicad_pro";
        let mut p = Proj::default();
        p.files.pcb = "a.kicad_pcb".into();
        p.files.sch = "a.kicad_sch".into();
        for s in SOURCES {
            let x = p.src(s);
            x.had = true;
            x.in_editor = true;
            x.sched.ran_rev = "saved".into();
            x.sched.disk_rev = "saved".into();
        }
        let before = summary(pro, &p, 0);
        state().lock().unwrap().insert(pro.into(), p);
        for (ty, doc, actor) in [(json!("ET_DOCUMENT_EDITED"), "pcb", ""), (json!(20), "sch", "person:bom")] {
            on_event(pro, &json!({"type": ty, "detail": json!({"doc": doc, "actor": actor, "modified": ["a"]}).to_string()}));
        }
        let mut p = state().lock().unwrap().remove(pro).unwrap();
        let person = PERSON.get().unwrap().lock().unwrap().remove(pro).unwrap();
        let after = summary(pro, &p, person);
        assert_eq!(before["chip"], after["chip"]);
        for s in SOURCES {
            assert_eq!(after[s]["state"], "stale");
            assert_eq!(after[s]["rev"], before[s]["rev"]);
            let sched = &mut p.src(s).sched;
            sched.person_at = person;
            assert_eq!(fd::next_ignoring_machine(person + 60_000, sched, true), Do::Nothing);
        }
        p.request_run("drc", true);
        assert_eq!(fd::next_ignoring_machine(person, &p.drc.sched, true), Do::RunEditor);
        assert!(p.drc.full_next);
        assert_eq!(fd::next_ignoring_machine(person, &p.erc.sched, true), Do::Nothing);
        p.request_run("", false);
        for s in SOURCES {
            let sched = &p.src(s).sched;
            assert_eq!(fd::next_ignoring_machine(person, sched, true), Do::RunEditor);
            assert_eq!(fd::next_ignoring_machine(person, sched, false), Do::Run);
        }
    }
    #[test] fn an_unguarded_clean_drc_is_not_shown_clean() {
        use crate::review::stockdrc as sd;
        let mut p = Proj::default(); p.files.pcb = "b.kicad_pcb".into(); p.drc.had = true;
        let chip = |p: &Proj| summary("x.kicad_pro", p, 0)["chip"].as_str().unwrap().to_string();
        assert_eq!(chip(&p), "DRC ✓");
        p.guard.unguarded = true;
        let all = all_findings(&p, "");
        assert_eq!(all.len(), 1); assert_eq!(all[0].title, sd::WARN); assert_eq!(all[0].source, sd::SOURCE); assert!(!all[0].id.is_empty());
        assert_eq!(chip(&p), "DRC 1");
        let v = summary("x.kicad_pro", &p, 0);
        assert_eq!(v["drc"]["counts"]["warning"], 1); assert_eq!(v["drc"]["untrusted"], true); assert_eq!(v["sources"][sd::SOURCE]["label"], sd::LABEL);
        // the review's own result: a note (stock ran, nothing more) leaves DRC clean, and nothing is added beside it
        let (note, _) = sd::findings(false, true, Some(Ok(("10.0.8".into(), vec![]))));
        p.ext.insert(sd::SOURCE.into(), Ext { findings: note, ..Default::default() });
        assert!(trust(&p).is_empty()); assert_eq!(chip(&p), "DRC ✓");
        let (warn, _) = sd::findings(false, true, None);
        p.ext.insert(sd::SOURCE.into(), Ext { findings: warn, ..Default::default() });
        assert!(trust(&p).is_empty()); assert_eq!(chip(&p), "DRC 1");
    }
    #[test] fn revisions_follow_saves_of_any_sheet_and_ignore_copies() {
        let d = crate::plat::tmp::dir("checkrun");
        std::fs::create_dir_all(d.join("sheets")).unwrap(); std::fs::create_dir_all(d.join("backups")).unwrap();
        for (f, t) in [("a.kicad_pro", "{}"), ("a.kicad_pcb", "(kicad_pcb)"), ("a.kicad_sch", "(kicad_sch)"), ("sheets/io.kicad_sch", "(kicad_sch)"), ("backups/old.kicad_sch", "x")] { std::fs::write(d.join(f), t).unwrap() }
        let s = |p: &str| d.join(p).to_string_lossy().to_string();
        let files = project::Files { pro: s("a.kicad_pro"), pcb: s("a.kicad_pcb"), sch: s("a.kicad_sch"), all: vec![] };
        let (e0, d0) = disk_revs(&files);
        assert_eq!(disk_revs(&files), (e0.clone(), d0.clone()));
        std::fs::write(d.join("backups/old.kicad_sch"), "changed").unwrap();
        assert_eq!(disk_revs(&files), (e0.clone(), d0.clone()), "a backup copy is no part of the design");
        std::fs::write(d.join("sheets/io.kicad_sch"), "(kicad_sch (x))").unwrap();
        let (e1, d1) = disk_revs(&files); assert_ne!(e1, e0); assert_ne!(d1, d0, "the schematic is in DRC's parity check");
        std::fs::write(d.join("a.kicad_pcb"), "(kicad_pcb (x))").unwrap();
        let (e2, d2) = disk_revs(&files); assert_eq!(e2, e1, "a board save leaves ERC fresh"); assert_ne!(d2, d1);
        let no_board = project::Files { pcb: String::new(), ..files.clone() };
        assert_eq!(disk_revs(&no_board).1, "");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn another_source_joins_the_one_list() {
        register_source("fabtest", "Fab rules");
        let mut p = Proj::default();
        p.erc.findings = vec![Finding { id: "erc:1".into(), source: "erc".into(), severity: "error".into(), ..Default::default() }];
        let f = Finding { id: "fabtest:1".into(), source: "fabtest".into(), severity: "warning".into(), rule: "min_drill".into(), title: "Drill 0.15 mm under the fab's 0.2 mm".into(), anchors: vec![fd::Anchor { doc: "pcb".into(), uuid: "v1".into(), ..Default::default() }], ..Default::default() };
        p.erc.sched.disk_rev = "e1".into(); p.drc.sched.disk_rev = "d1".into();
        p.ext.insert("fabtest".into(), Ext { counts: fd::counts(&[f.clone()]), findings: vec![f], rev: "e1d1".into(), meta: json!({"label": "Fab rules", "judged": false}), ..Default::default() });
        let all = all_findings(&p, ""); assert_eq!(all.len(), 2); assert_eq!(all_findings(&p, "fabtest").len(), 1); assert!(all_findings(&p, "drc").is_empty());
        let v = summary("/p/a.kicad_pro", &p, 0);
        assert_eq!(v["sources"]["fabtest"]["label"], "Fab rules"); assert_eq!(v["sources"]["fabtest"]["counts"]["warning"], 1); assert_eq!(v["sources"]["fabtest"]["state"], "fresh");
        p.drc.sched.disk_rev = "d2".into();
        assert_eq!(summary("/p/a.kicad_pro", &p, 0)["sources"]["fabtest"]["state"], "stale", "the design changed since the set");
        let pj = panel_json(&p, v); assert_eq!(pj["total"], 2); assert_eq!(pj["badge"]["n"], 2);
        assert!(pj["groups"].as_array().unwrap().iter().any(|g| g["source"] == "fabtest" && g["rule"] == "min_drill"));
        assert!(known_source("fabtest") && known_source("drc") && !known_source("nope"));
    }
    #[test] fn only_the_design_goes_to_another_machine() {
        let d = crate::plat::tmp::dir("checkrun-files");
        std::fs::create_dir_all(d.join("sheets")).unwrap(); std::fs::create_dir_all(d.join("backups")).unwrap(); std::fs::create_dir_all(d.join("mfg")).unwrap();
        for f in ["a.kicad_pro", "a.kicad_pcb", "a.kicad_dru", "a.kicad_sch", "sheets/io.kicad_sch", "backups/old.kicad_sch", "fp-lib-table", "mfg/a.zip", "a.kicad_prl", "notes.md"] { std::fs::write(d.join(f), "x").unwrap() }
        let s = |p: &str| d.join(p).to_string_lossy().to_string();
        let files = project::Files { pro: s("a.kicad_pro"), pcb: s("a.kicad_pcb"), sch: s("a.kicad_sch"), all: vec![] };
        let mut got = design_files(&d, &files); got.sort();
        assert_eq!(got, ["a.kicad_dru", "a.kicad_pcb", "a.kicad_pro", "a.kicad_sch", "fp-lib-table", "sheets/io.kicad_sch"]);
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        let _ = std::fs::remove_dir_all(&d);
    }
    /// A fresh background check stands in for kicad_edit's "before" run: its findings read back as kicad-cli's report would
    /// (kedit::findings), and a stale (either in state or on disk), alternate-board, failed or running one stands in for nothing.
    #[test] fn a_fresh_background_check_stands_in_for_the_edit_before_run() {
        let d = crate::plat::tmp::dir("checkrun-cached");
        std::fs::write(d.join("p.kicad_pro"), "{}").unwrap(); std::fs::write(d.join("p.kicad_pcb"), "(kicad_pcb)").unwrap(); std::fs::write(d.join("p.kicad_sch"), "(kicad_sch)").unwrap();
        let (pro, pcb, sch) = (d.join("p.kicad_pro").to_string_lossy().into_owned(), d.join("p.kicad_pcb").to_string_lossy().into_owned(), d.join("p.kicad_sch").to_string_lossy().into_owned());
        let files = project::Files { pro: pro.clone(), pcb: pcb.clone(), sch: sch.clone(), all: vec![] };
        let (e_rev, d_rev) = disk_revs(&files);
        let anchor = |text: &str, at: bool| fd::Anchor { doc: "pcb".into(), text: text.into(), x: 1.0, y: 2.0, at, ..Default::default() };
        let mut p = Proj { files: files.clone(), ..Default::default() };
        p.drc.had = true; p.drc.full = false; p.drc.sched.ran_rev = d_rev.clone(); p.drc.sched.disk_rev = d_rev.clone();
        p.drc.findings = vec![
            Finding { id: "drc:1".into(), source: "drc".into(), severity: "error".into(), rule: "clearance".into(), title: "Clearance violation (actual 0.0250 mm)".into(),
                anchors: vec![anchor("Track [A]", true), anchor("Pad 1 [B] of C2", false)], ..Default::default() },
            Finding { id: "drc:2".into(), source: "drc".into(), severity: "error".into(), rule: "unconnected_items".into(), title: "Missing connection between items".into(),
                anchors: vec![anchor("Pad 1 [N] of R1", false)], ..Default::default() },
        ];
        state().lock().unwrap().insert(pro.clone(), p);
        let v = cached_report(&pcb).unwrap();
        assert_eq!(v["lib"], false, "a background run keeps no library rules: the after is asked the same size");
        let lines = super::super::kedit::findings(&v);
        // (the same finding reads back to the same key a fresh report gives: kedit::finding_key keeps the type and the items' names,
        // and leaves the place out, so a whole-number position shown as 1.0 against a fresh 1 never mismatches)
        assert_eq!(lines, vec!["clearance: Track [A] / Pad 1 [B] of C2 @1.0,2.0", "unconnected: Pad 1 [N] of R1"], "{lines:?}");
        assert_eq!(super::super::kedit::finding_key_pub(&lines[0]), super::super::kedit::finding_key_pub("clearance: Track [A] / Pad 1 [B] of C2 @1,2"));
        // an alternate board in the same folder never reuses the canonical board's DRC
        let alt_pcb = d.join("alt.kicad_pcb").to_string_lossy().into_owned();
        std::fs::write(&alt_pcb, "(kicad_pcb)").unwrap();
        assert!(cached_report(&alt_pcb).is_none(), "alternate board must not reuse canonical board's DRC");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.sched.disk_rev = "r2".into(); } // (the lock goes before each look: cached_report takes it too)
        assert!(cached_report(&pcb).is_none(), "stale: the files changed since the run");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.sched.disk_rev = d_rev.clone(); x.drc.state = "failed".into(); }
        assert!(cached_report(&pcb).is_none(), "a failed run is no report");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.state.clear(); x.drc.sched.running_since = 5; }
        assert!(cached_report(&pcb).is_none(), "a run in flight says nothing yet");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.sched.running_since = 0; x.drc.sched.ran_rev.clear(); x.drc.sched.disk_rev.clear(); x.drc.had = false; }
        assert!(cached_report(&pcb).is_none(), "never run: nothing");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.had = true; x.drc.sched.ran_rev = d_rev.clone(); x.drc.sched.disk_rev = d_rev.clone(); x.drc.in_editor = true; }
        assert!(cached_report(&pcb).is_none(), "in-editor check population differs from kicad-cli");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.in_editor = false; x.drc.unsaved = true; }
        assert!(cached_report(&pcb).is_none(), "unsaved check does not match saved file");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.unsaved = false; x.drc.ran_on = "other-host".into(); }
        assert!(cached_report(&pcb).is_none(), "remote check is not reused as local before-check");
        { let mut m = state().lock().unwrap(); let x = m.get_mut(&pro).unwrap();
            x.drc.ran_on.clear(); }
        // a file saved on disk before the background poller ticks invalidates the cache immediately
        std::fs::write(&pcb, "(kicad_pcb (version 20240101))").unwrap();
        assert!(cached_report(&pcb).is_none(), "on-disk edit before poll tick must not return stale cached report");
        // the schematic's check answers through its project too, with the sheets shape the ERC wording rides on (kedit::check_delta's `by`)
        let mut p2 = Proj { files: files.clone(), ..Default::default() };
        p2.erc.had = true; p2.erc.full = true; p2.erc.sched.ran_rev = e_rev.clone(); p2.erc.sched.disk_rev = e_rev;
        p2.erc.findings = vec![Finding { id: "erc:1".into(), source: "erc".into(), severity: "error".into(), rule: "label_dangling".into(), title: "Label not connected".into(),
            anchors: vec![fd::Anchor { doc: "sch".into(), text: "Label 'SWD.CLK'".into(), ..Default::default() }], ..Default::default() }];
        state().lock().unwrap().insert(pro.clone(), p2);
        let v = cached_report(&sch).unwrap();
        assert_eq!(v["lib"], true, "a full run's list is the whole report");
        assert!(v["sheets"].is_array(), "{}", v);
        assert_eq!(super::super::kedit::findings(&v), vec!["label_dangling: Label 'SWD.CLK'"]);
        state().lock().unwrap().remove(&pro);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_comparisons_differences_are_findings_with_steady_ids() {
        use super::super::gerber::compare::Place;
        let pl = |b: [f32; 4], board: bool, gerbers: bool, what: &str| Place { b, board, gerbers, what: what.into() };
        let ps = vec![("F.Cu".to_string(), pl([1.0, 2.0, 1.4, 2.2], true, false, "track on GND near U5")), ("B.Cu".to_string(), pl([5.0, 5.0, 6.0, 6.0], false, true, "copper")), ("B.Cu".to_string(), pl([8.0, 5.0, 9.0, 6.0], true, true, "pad C12.1 on VBUS"))];
        let mut a = gerber_findings("/p/mfg/g", &ps, 0); fd::assign_ids(&mut a);
        let mut b = gerber_findings("/p/mfg/g", &ps.iter().rev().cloned().collect::<Vec<_>>(), 0); fd::assign_ids(&mut b);
        assert_eq!(a[0].id, b[2].id, "the same place keeps its id whatever the order");
        // a row reads without a click: what it is, which side and its size
        assert_eq!((a[0].title.as_str(), fd::row_json(&a[0])["names"].as_str().unwrap()), ("track on GND near U5", "Board only · 0.40 × 0.20 mm"));
        assert_eq!(fd::row_json(&a[0])["at"], "1.20,2.10"); assert_eq!(fd::row_json(&a[0])["file"], "/p/mfg/g");
        assert_eq!(a.iter().map(|f| f.detail.split(' ').next().unwrap()).collect::<Vec<_>>(), ["Board", "Gerbers", "Changed"]);
        assert!(a.iter().all(|f| f.severity == "warning"), "a fresh export that differs: each difference must be looked at");
        // a stale export: one must-change, re-export, the differences notes under it by layer
        let s = gerber_findings("/p/mfg/g", &ps, 26 * 3_600_000);
        assert_eq!((s[0].severity.as_str(), s[0].title.as_str(), s[0].detail.as_str()), ("error", "Export 26 h older than the board", "3 differences on 2 layers: re-export"));
        assert_eq!(fd::counts(&s).error, 1); assert!(s[1..].iter().all(|f| f.severity == "info" && f.fix == REEXPORT));
        assert_eq!(fd::row_json(&s[0])["layer"], "B.Cu"); assert!(fd::row_json(&s[0]).get("at").is_none(), "the summary opens the comparison on its worst layer");
        assert!(fd::fix_message(&s[0], "/p/a.kicad_pro").starts_with("Re-export the fab outputs"), "{}", fd::fix_message(&s[0], "/p/a.kicad_pro"));
    }
    #[test] fn iso_findings_carry_exact_nm_coordinates_and_board_anchors() {
        use super::super::gerber::iso_verify::{self, synth};
        let cases = synth::cases();
        let c2a = cases.iter().find(|c| c.id == "2a").unwrap();
        let b2a = iso_verify::board_from_files(&c2a.fab, &|_| String::new());
        let r2a = iso_verify::verify_gerber_netlist_iso(&b2a, &c2a.netlist);
        let mut fs = iso_findings("gerbers", "/p/mfg/g", &r2a);
        fd::assign_ids(&mut fs);
        assert_eq!(fs.len(), 1);
        assert_eq!((fs[0].severity.as_str(), fs[0].rule.as_str()), ("error", "gerber_iso_short"));
        assert!(fs[0].title.contains("VCC") && fs[0].title.contains("SIG1"), "{}", fs[0].title);
        assert!(fs[0].detail.contains("(102000000, 100500000) nm"), "{}", fs[0].detail);
        assert_eq!(fs[0].anchors[0].layer, "F.Cu");
        assert!(fs[0].anchors[0].at && (fs[0].anchors[0].x - 102.0).abs() < 1e-6 && (fs[0].anchors[0].y + 100.5).abs() < 1e-6);

        let c3b = cases.iter().find(|c| c.id == "3b").unwrap();
        let b3b = iso_verify::board_from_files(&c3b.fab, &|_| String::new());
        let r3b = iso_verify::verify_gerber_netlist_iso(&b3b, &c3b.netlist);
        let fs_open = iso_findings("outputs", "mfg/g", &r3b);
        assert!(fs_open.iter().any(|f| f.rule == "gerber_iso_open" && f.severity == "error" && f.title.contains("GND") && f.detail.contains("nm")), "{fs_open:?}");
    }
    #[test] fn the_state_word() {
        let mut x = Src::default();
        assert_eq!(state_word(&x), "none");
        x.had = true; x.sched.ran_rev = "a".into(); x.sched.disk_rev = "a".into(); assert_eq!(state_word(&x), "fresh");
        x.sched.disk_rev = "b".into(); assert_eq!(state_word(&x), "stale");
        x.sched.running_since = 5; assert_eq!(state_word(&x), "running");
        x.sched.running_since = 0; x.state = "failed".into(); assert_eq!(state_word(&x), "failed");
    }

    #[cfg(unix)]
    #[test]
    fn remote_version_probe_script_isolates_and_bounds_probes() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        use std::process::Command;

        fn find_bin(name: &str) -> Option<PathBuf> {
            let path = std::env::var_os("PATH")?;
            std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
        }

        let d = crate::plat::tmp::dir("remote-probe");
        let (bad, ok, cfg_rec) = (d.join("bad-cli"), d.join("ok-cli"), d.join("cfg.path"));
        std::fs::write(&bad, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::write(
            &ok,
            format!(
                "#!/bin/sh\n\
                 [ \"$1\" = --version ] || exit 2\n\
                 [ \"$KICAD_INHIBIT_SETTINGS_WRITES\" = 1 ] || exit 3\n\
                 grep -q '/nonexistent/bp-probe-python' \"$KICAD_CONFIG_HOME/10.99/kicad_common.json\" || exit 4\n\
                 printf '%s' \"$KICAD_CONFIG_HOME\" > '{}'\n\
                 echo 10.99.0\n",
                cfg_rec.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&ok, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Case 1: skips failing candidate, seeds & isolates settings, removes temp folder on exit.
        let cands = format!("{} {}", bad.display(), ok.display());
        let out = Command::new("/bin/sh").args(["-c", &remote_version_probe_script(&cands, 5)]).output().unwrap();
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("{}\t10.99.0", ok.display()));
        let cfg_home = std::fs::read_to_string(&cfg_rec).unwrap();
        assert!(!Path::new(&cfg_home).exists(), "remote probe temp folder leaked: {cfg_home}");

        // Helper restricted bin without timeout/gtimeout (only core POSIX tools + sleep).
        let no_watchdog_bin = d.join("bin-none");
        std::fs::create_dir_all(&no_watchdog_bin).unwrap();
        for tool in ["mktemp", "mkdir", "rm", "sleep"] {
            if let Some(src) = find_bin(tool) {
                symlink(src, no_watchdog_bin.join(tool)).unwrap();
            }
        }

        // Case 2: when neither timeout nor gtimeout is on PATH, python3 watchdog bounds & kills sleeper.
        if let Some(py3) = find_bin("python3") {
            let py_bin = d.join("bin-py");
            std::fs::create_dir_all(&py_bin).unwrap();
            for tool in ["mktemp", "mkdir", "rm", "sleep", "grep"] {
                if let Some(src) = find_bin(tool) {
                    symlink(src, py_bin.join(tool)).unwrap();
                }
            }
            symlink(py3, py_bin.join("python3")).unwrap();

            let started_rec = d.join("hang.started");
            let hang = d.join("hang-cli");
            std::fs::write(
                &hang,
                format!("#!/bin/sh\n: > '{}'\nexec sleep 30\n", started_rec.display()),
            )
            .unwrap();
            std::fs::set_permissions(&hang, std::fs::Permissions::from_mode(0o755)).unwrap();

            let t0 = std::time::Instant::now();
            let hang_out = Command::new("/bin/sh")
                .args(["-c", &remote_version_probe_script(&hang.to_string_lossy(), 1)])
                .env("PATH", &py_bin)
                .output()
                .unwrap();
            let elapsed = t0.elapsed();
            assert!(!hang_out.status.success(), "hanging remote probe should fail");
            assert!(started_rec.is_file(), "hanging probe never started before timeout");
            assert!(elapsed < Duration::from_secs(5), "python3 watchdog took too long: {elapsed:?}");
        }

        // Case 3: without a working python3 process-group watchdog (empty PATH, timeout-only PATH, or failing python3 stub),
        // script exits 127 without executing any candidate.
        let ran_rec = d.join("unbounded.ran");
        let touch = d.join("touch-cli");
        std::fs::write(&touch, format!("#!/bin/sh\n: > '{}'\necho 10.99.0\n", ran_rec.display())).unwrap();
        std::fs::set_permissions(&touch, std::fs::Permissions::from_mode(0o755)).unwrap();
        let skipped = Command::new("/bin/sh")
            .args(["-c", &remote_version_probe_script(&touch.to_string_lossy(), 1)])
            .env("PATH", &no_watchdog_bin)
            .output()
            .unwrap();
        assert_eq!(skipped.status.code(), Some(127));
        assert!(!ran_rec.exists(), "unbounded remote probe must not execute without a watchdog");

        if let Some(to) = find_bin("timeout") {
            let to_bin = d.join("bin-timeout");
            std::fs::create_dir_all(&to_bin).unwrap();
            for tool in ["mktemp", "mkdir", "rm", "sleep", "grep"] {
                if let Some(src) = find_bin(tool) {
                    symlink(src, to_bin.join(tool)).unwrap();
                }
            }
            symlink(to, to_bin.join("timeout")).unwrap();
            let skipped_to = Command::new("/bin/sh")
                .args(["-c", &remote_version_probe_script(&touch.to_string_lossy(), 1)])
                .env("PATH", &to_bin)
                .output()
                .unwrap();
            assert_eq!(skipped_to.status.code(), Some(127));
            assert!(!ran_rec.exists(), "non-process-group timeout watchdog must not run probe without python3");
        }

        let stub_bin = d.join("bin-py-stub");
        std::fs::create_dir_all(&stub_bin).unwrap();
        for tool in ["mktemp", "mkdir", "rm", "sleep", "grep"] {
            if let Some(src) = find_bin(tool) {
                symlink(src, stub_bin.join(tool)).unwrap();
            }
        }
        let py_stub = stub_bin.join("python3");
        std::fs::write(&py_stub, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&py_stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let skipped_stub = Command::new("/bin/sh")
            .args(["-c", &remote_version_probe_script(&touch.to_string_lossy(), 1)])
            .env("PATH", &stub_bin)
            .output()
            .unwrap();
        assert_eq!(skipped_stub.status.code(), Some(127));
        assert!(!ran_rec.exists(), "failing python3 stub must not run probe");

        // Case 4: multi-candidate SSH budget gives every candidate its timeout window plus SSH overhead.
        assert_eq!(remote_probe_ssh_secs("/a/kicad-cli", 15), 27);
        assert_eq!(remote_probe_ssh_secs("/a/kicad-cli /b/kicad-cli", 15), 44);

        // Case 5: descendant holding stdout open while ignoring SIGTERM is killed on both restricted-python3 and
        // default PATHs, allowing a healthy second candidate to be discovered cleanly with zero orphan processes.
        let run_pipe_leak_case = |label: &str, path_env: Option<&Path>| {
            let pid_rec = d.join(format!("{label}.pid"));
            let fallback_cfg = d.join(format!("{label}.cfg"));
            let leak = d.join(format!("{label}-leak-cli"));
            let fallback = d.join(format!("{label}-ok-cli"));
            std::fs::write(
                &leak,
                format!(
                    "#!/bin/sh\n\
                     echo 10.99.0\n\
                     (trap '' TERM; exec sleep 30) &\n\
                     echo $! > '{}'\n\
                     exit 0\n",
                    pid_rec.display()
                ),
            )
            .unwrap();
            std::fs::write(
                &fallback,
                format!(
                    "#!/bin/sh\n\
                     printf '%s' \"$KICAD_CONFIG_HOME\" > '{}'\n\
                     echo 10.99.0\n",
                    fallback_cfg.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&leak, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&fallback, std::fs::Permissions::from_mode(0o755)).unwrap();

            let cands = format!("{} {}", leak.display(), fallback.display());
            let t0 = std::time::Instant::now();
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", &remote_version_probe_script(&cands, 1)]);
            if let Some(p) = path_env {
                cmd.env("PATH", p);
            }
            let out = cmd.output().unwrap();
            let elapsed = t0.elapsed();
            assert!(out.status.success(), "{label} failed: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("{}\t10.99.0", fallback.display()), "{label}");
            assert!(elapsed < Duration::from_secs(6), "{label} took too long: {elapsed:?}");

            let cfg_dir = std::fs::read_to_string(&fallback_cfg).unwrap();
            assert!(!Path::new(&cfg_dir).exists(), "{label} temp config dir leaked: {cfg_dir}");

            let desc_pid = std::fs::read_to_string(&pid_rec).unwrap().trim().to_string();
            assert!(!desc_pid.is_empty() && desc_pid.bytes().all(|b| b.is_ascii_digit()), "{label} bad pid: {desc_pid:?}");
            let reap_deadline = std::time::Instant::now() + Duration::from_millis(800);
            while crate::proc::is_live_non_zombie(&desc_pid) {
                assert!(std::time::Instant::now() < reap_deadline, "{label} descendant pid {desc_pid} survived watchdog");
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        if find_bin("python3").is_some() {
            run_pipe_leak_case("py3", Some(&d.join("bin-py")));
            run_pipe_leak_case("default", None);
        }

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn open_findings_for_pro_matches_open_findings() {
        let d = crate::plat::tmp::canonical("checkrun-open-findings-pro");
        let pro = d.join("board.kicad_pro");
        let pcb = d.join("board.kicad_pcb");
        let sch = d.join("board.kicad_sch");
        std::fs::write(&pro, "{}").unwrap();
        std::fs::write(&pcb, "(kicad_pcb)").unwrap();
        std::fs::write(&sch, "(kicad_sch)").unwrap();
        let root_str = d.to_string_lossy().to_string();
        let pro_str = pro.to_string_lossy().to_string();

        // Empty / missing paths
        assert_eq!(open_findings_for_pro(""), (0, false));
        assert_eq!(open_findings(""), (0, false));
        assert_eq!(open_findings_for_pro("/nonexistent/does-not-exist.kicad_pro"), (0, false));
        assert_eq!(open_findings("/nonexistent/does-not-exist"), (0, false));

        // Valid project with no findings yet
        assert_eq!(open_findings_for_pro(&pro_str), open_findings(&root_str));
        assert_eq!(open_findings_for_pro(&pro_str), (0, false));

        // Inject 1 error + 2 warnings for this project
        {
            let mut m = state().lock().unwrap();
            let mut proj = Proj::default();
            proj.drc.findings = vec![
                Finding { source: "drc".into(), severity: "error".into(), rule: "r1".into(), title: "e1".into(), ..Default::default() },
                Finding { source: "drc".into(), severity: "warning".into(), rule: "r2".into(), title: "w1".into(), ..Default::default() },
                Finding { source: "drc".into(), severity: "warning".into(), rule: "r3".into(), title: "w2".into(), ..Default::default() },
            ];
            m.insert(pro_str.clone(), proj);
        }
        assert_eq!(open_findings_for_pro(&pro_str), (3, true));
        assert_eq!(open_findings(&root_str), (3, true));
        assert_eq!(open_findings_for_pro(&pro_str), open_findings(&root_str));

        // Cleanup state + temp dir
        state().lock().unwrap().remove(&pro_str);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn open_counts_of_matches_all_findings_across_sources_and_trust() {
        register_source("fab-test", "Fab rules");
        let mut p = Proj::default();
        p.files.pcb = "/tmp/board.kicad_pcb".into();
        p.erc.findings = vec![
            Finding { source: "erc".into(), severity: "warning".into(), rule: "r1".into(), title: "w".into(), ..Default::default() },
            Finding { source: "erc".into(), severity: "info".into(), rule: "r2".into(), title: "i".into(), ..Default::default() },
        ];
        p.erc.counts = fd::counts(&p.erc.findings);
        p.drc.findings = vec![
            Finding { source: "drc".into(), severity: "error".into(), rule: "r3".into(), title: "e".into(), ..Default::default() },
            Finding { source: "drc".into(), severity: "excluded".into(), rule: "r4".into(), title: "x".into(), ..Default::default() },
        ];
        p.drc.counts = fd::counts(&p.drc.findings);
        let ext_fs = vec![
            Finding { source: "fab-test".into(), severity: "warning".into(), rule: "r5".into(), title: "w2".into(), ..Default::default() },
        ];
        p.ext.insert("fab-test".into(), Ext { at: 1, counts: fd::counts(&ext_fs), findings: ext_fs, rev: String::new(), meta: json!({}) });
        let expected = |proj: &Proj| { let c = fd::counts(&all_findings(proj, "")); (c.error + c.warning, c.error > 0) };
        assert_eq!(open_counts_of(&p), expected(&p));
        assert_eq!(open_counts_of(&p), (3, true));

        // Unguarded DRC adds trust warning without cloning findings
        p.guard.unguarded = true;
        assert_eq!(open_counts_of(&p), expected(&p));
        assert_eq!(open_counts_of(&p), (4, true));

        // Un-synced findings (like a test fixture mutating findings directly) still match
        p.drc.findings.push(Finding { source: "drc".into(), severity: "warning".into(), rule: "r6".into(), title: "w3".into(), ..Default::default() });
        assert_eq!(open_counts_of(&p), expected(&p));
        assert_eq!(open_counts_of(&p), (5, true));
    }

    #[test]
    fn bench_viewer_kicad_editing_hotpath() {
        let d = crate::plat::tmp::canonical("bench-viewer-kicad-hot");
        let pro = d.join("board.kicad_pro");
        let pcb = d.join("board.kicad_pcb");
        let sch = d.join("board.kicad_sch");
        std::fs::write(&pro, "{}").unwrap();
        std::fs::write(&pcb, "(kicad_pcb)").unwrap();
        std::fs::write(&sch, "(kicad_sch)").unwrap();
        let mfg = d.join("mfg");
        std::fs::create_dir_all(&mfg).unwrap();
        std::fs::write(mfg.join("board-F_Cu.gbr"), "G04 test*\nM02*\n").unwrap();
        std::fs::write(mfg.join("board-B_Cu.gbr"), "G04 test*\nM02*\n").unwrap();
        for i in 0..50 {
            std::fs::write(d.join(format!("note_{i:02}.txt")), format!("file content {i}\n")).unwrap();
        }
        let root_str = d.to_string_lossy().to_string();
        let pro_str = pro.to_string_lossy().to_string();
        let pcb_str = pcb.to_string_lossy().to_string();

        // Seed 200 DRC + 100 ERC findings with realistic anchors & counts
        {
            let mut m = state().lock().unwrap();
            let mut proj = Proj::default();
            proj.files.pro = pro_str.clone();
            proj.files.pcb = pcb_str.clone();
            proj.files.sch = sch.to_string_lossy().to_string();
            let make = |src: &str, n: usize| -> Vec<Finding> {
                (0..n).map(|i| Finding {
                    id: format!("{src}:{i}"),
                    source: src.into(),
                    severity: if i % 10 == 0 { "error" } else if i % 3 == 0 { "warning" } else { "info" }.into(),
                    rule: format!("clearance_{}", i % 12),
                    title: format!("Clearance violation between Track [Net-(U1-Pad{i})] and Pad {i}"),
                    detail: format!("Actual 0.12mm < required 0.15mm on F.Cu at ({i}.0, 12.5) mm"),
                    fix: "Widen clearance or reroute track away from pad".into(),
                    anchors: vec![fd::Anchor {
                        doc: src.into(),
                        uuid: format!("00000000-0000-0000-0000-{i:012}"),
                        reference: format!("U{}", i % 20),
                        pin: format!("{}", i % 16),
                        net: format!("NET_{i}"),
                        layer: "F.Cu".into(),
                        x: i as f64,
                        y: 12.5,
                        at: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                }).collect()
            };
            proj.drc.findings = make("drc", 200);
            proj.drc.counts = fd::counts(&proj.drc.findings);
            proj.erc.findings = make("erc", 100);
            proj.erc.counts = fd::counts(&proj.erc.findings);
            m.insert(pro_str.clone(), proj);
        }

        let mut st = crate::state::State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"MainBoard","root":root_str,"at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Route","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
        let layout = json!({
            "version": 1,
            "root": {
                "type": "split", "id": "s1", "axis": "row", "ratio": 0.65,
                "a": {"type": "tile", "id": "x1", "kind": "board", "source": "board.kicad_pcb"},
                "b": {"type": "tile", "id": "x2", "kind": "files", "source": ""}
            },
            "focus": "x1", "maximized": null
        });
        let sess = json!({
            "sel": "t1", "rid": 1, "panel": false, "info": {},
            "drafts": {
                "@view:t1": "board",
                "@view.board:t1": "board.kicad_pcb",
                "@view.layout:t1": layout.to_string()
            }
        });
        let tmpl = json!({"open":"","key":"","layers":"","choices":[]});

        // Warm caches once
        let first = crate::present::viewer::viewer_json_with_defer(&st, &tmpl, &sess, true).unwrap().0;
        assert_eq!(first["designPanels"]["checks"]["project"], pro_str);
        assert!(first["tiles"]["x2"]["files"]["rows"].as_array().is_some_and(|r| r.len() >= 50));

        let iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(open_findings_for_pro(&pro_str));
        }
        let open_findings_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::present::viewer::design_panels(&pcb_str, ""));
        }
        let design_panels_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(crate::present::viewer::viewer_json_with_defer(&st, &tmpl, &sess, true));
        }
        let viewer_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        eprintln!(
            "VIEWER_KICAD_BENCH ({iters} iters): open_findings_for_pro={open_findings_us:.1}us | design_panels(pcb)={design_panels_us:.1}us | viewer_json_with_defer={viewer_us:.1}us"
        );

        state().lock().unwrap().remove(&pro_str);
        crate::files::watch_dir::forget_root(&root_str);
        crate::present::viewer::forget_root_scan(&root_str);
        let _ = std::fs::remove_dir_all(&d);
    }
}
