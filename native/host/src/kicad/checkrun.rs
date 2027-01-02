//! The live DRC/ERC state of each project a client looks at (the desktop's checks panel and chip, the phones beside their viewers).
//! Per project and check: state (none / running / fresh / stale / failed), counts by severity, when it ran, how long, the design
//! revision it ran on, and its findings (kicad/findings.rs). Published as info `kicad.checks.<digest>` (the summary, small) and served
//! by RPC (the list):
//! - `kicad.checks.watch {project}`: the project's checks are kept live while some client asks at least every WATCH_MS; answers the summary.
//! - `kicad.checks.run {project, source?: "drc"|"erc", full?}`: run now (the Run button); `full` with the library checks too, which
//!   the background runs leave out (findings::library_rule), under the same memory guard with its own measured peak. A run asked for
//!   does not wait for a kicad-cli this hub did not start; a background run does (findings::machine_guard).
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
use crate::{agents::proc::file_work, api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap}, path::{Path, PathBuf}, sync::{Arc, Mutex, OnceLock, Weak}, time::Duration};

/// A project stays live this long after a client last asked (clients ask again while their panel or chip shows).
const WATCH_MS: u64 = 10 * 60_000;
const TICK_MS: u64 = if cfg!(test) { 200 } else { 1000 };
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
            title: if s.bypass { format!("Gerber short bypasses a net tie between {} and {}", s.net_a, s.net_b) }
                else { format!("Gerber short: {} [{}] – {} [{}]", s.a, s.net_a, s.b, s.net_b) },
            detail,
            anchors,
            fix: if s.bypass { "Keep the intended net tie. Inspect the second copper path at the marked location and re-export after fixing it.".into() }
                else { format!("Inspect the Gerber copper joining {} and {}, fix the layout/export clearance or sliver, and re-export the fab outputs", s.net_a, s.net_b) },
            ..Default::default()
        });
    }
    for o in &r.opens {
        let (detail, anchors) = match o.at {
            Some(p) => {
                let (xm, ym) = gerber::iso_nm_mm(p);
                let detail = match (&o.drill, o.gap_nm) {
                    (Some((file, line)), _) => format!("Open between {} and {}. Inspect the non-plated tool at ({xm:.3}, {ym:.3} mm) in {file}, line {line}.", o.a, o.b),
                    (_, Some(g)) => format!("Exact-geometry open ({} copper islands): nearest {:.0} nm apart by ({}, {}) nm ({xm:.3}, {ym:.3} mm).", o.islands, g, p.x, p.y),
                    _ => format!("Open between {} and {}. Inspect the copper near ({xm:.3}, {ym:.3} mm).", o.a, o.b),
                };
                (
                    detail,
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
    if !r.missing.is_empty() {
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
            fix: if r.pads == 0 { "Check the Gerber and drill files for read errors. Supply the matching schematic netlist or re-export the copper with X2 pad and net attributes.".into() }
                else { "Inspect marginal contacts, clear strokes and drill clearances, then re-export the fab outputs.".into() },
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
    /// the run asked for is to be of the saved files: kicad-cli, also with an editor open that checks itself (the design review's)
    saved_next: bool,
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
impl Src {
    /// The revision on disk was looked at: whether it is another than the one seen before.
    fn saw(&mut self, rev: &str, now: u64) -> bool {
        if self.sched.disk_rev == rev { return false }
        if !self.sched.disk_rev.is_empty() { self.sched.changed_at = now }
        self.sched.disk_rev = rev.into(); true
    }
}
impl Proj {
    /// `saved` (the review's): only what is missing. A check that is of the saved files, or running on them now, is not asked for again: a
    /// long DRC would start over as it ended, and its result be waited for in vain.
    fn request_run(&mut self, source: &str, full: bool, saved: bool) {
        for s in SOURCES {
            if (source.is_empty() || source == s) && self.has(s) {
                let x = self.src(s);
                let going = x.sched.running_since > 0 && !x.sched.running_editor && x.sched.running_rev == x.sched.disk_rev;
                if saved && (going || (state_word(x) == "fresh" && !(x.in_editor && x.unsaved))) { continue }
                x.sched.demand = true;
                x.deferred.clear(); // why an earlier run waits says nothing of this one: the loop looks at the machine again
                x.full_next = full;
                x.saved_next |= saved;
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
        let Some((kind, id, title)) = tokio::task::spawn_blocking(move || clicked_row(&p2, &e2, &|f| crate::plat::read_text(f).ok())).await.ok().flatten() else { eprintln!("checks: KiCad's marker clicked: no row of it in {pro}"); return };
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
pub(crate) fn stamps(paths: &[PathBuf]) -> String {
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

/// (ERC's, DRC's) revision on disk now of the project `pro`, as `kicad.checks.watch` gives a run's `rev`.
pub(crate) fn revs_now(pro: &str) -> (String, String) { super::xprobe::files_of(pro).map(|f| disk_revs(&f)).unwrap_or_default() }
/// `kicad.checks.watch` after a look at the files themselves. The loop sees a save only on its next round, seconds later; until then (and
/// before its first round) the plain summary calls the run of the older files "fresh". For who must know: the design review.
pub async fn watch_now(hub: &Arc<Hub>, pro: &str) -> Result<Value, String> {
    let pro = named(hub, &json!({"project": pro})).await?;
    let files = with(&pro, |p| p.files.clone()).unwrap_or_default();
    let (erc_rev, drc_rev) = tokio::task::spawn_blocking(move || disk_revs(&files)).await.map_err(|_| "the design's files could not be read".to_string())?;
    let (v, changed) = {
        let mut m = state().lock().unwrap();
        let Some(p) = m.get_mut(&pro) else { return Ok(Value::Null) };
        let now = now_ms(); let mut changed = false;
        for (s, rev) in [("erc", &erc_rev), ("drc", &drc_rev)] { if p.has(s) { changed |= p.src(s).saw(rev, now) } }
        if changed { p.republish = true }
        (summary(&pro, p, now), changed)
    };
    if changed { wake() }
    Ok(v)
}

// Cache --------------------------------------------------------------------------------------------------------------------------

/// `cache_dir`, there, made on the blocking pool: every check of an edit asks for it, and a runtime worker would wait out a busy disk.
async fn made_cache_dir(hub: &Hub) -> PathBuf {
    let dir = cache_dir(hub); let d = dir.clone();
    let _ = file_work(move || { #[cfg(test)] crate::agents::proc::tests::note(&d, "write"); let _ = std::fs::create_dir_all(&d); }).await;
    dir
}
/// A file kicad-cli wrote for one answer, read and removed on the blocking pool; None when it wrote none. Returns when it is gone.
async fn taken(file: PathBuf) -> Option<String> {
    file_work(move || { #[cfg(test)] crate::agents::proc::tests::note(&file, "remove"); let text = std::fs::read_to_string(&file).ok(); let _ = std::fs::remove_file(&file); text }).await.ok().flatten()
}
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
    json!({"state": st, "reason": reason, "running": running, "asked": x.sched.demand, "fraction": fraction, "in_editor": x.in_editor, "unsaved": x.in_editor && x.unsaved, "behind": x.behind,
        "counts": counts.to_json(), "untrusted": s == "drc" && untrusted(p) > 0, "at": x.at, "took_ms": x.took, "rev": x.sched.ran_rev, "has_result": x.had, "peak_mb": x.peak_mb, "full": x.full, "full_next": x.full_next, "ran_on": x.ran_on, "note": if x.in_editor { super::edchecks::NOTE } else if x.full { "" } else { fd::LIBRARY_NOTE }})
}
/// none (no result yet), running, deferred (a run waits for memory, a heavy job in KiCad or, when nobody asked for it, another kicad-cli), fresh (the result is of the design on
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
        let fills = guarded || tokio::task::spawn_blocking(move || crate::plat::read_text(&pcb).map(|t| crate::review::stockdrc::has_fills(&t)).unwrap_or(false)).await.unwrap_or(false);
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
/// `locks`: the names of the locks of the project's board and schematic.
async fn agent_since(hub: &Arc<Hub>, locks: &[String], held: &mut HashMap<String, u64>, pro: &str) -> u64 {
    let mut any = false;
    for d in locks {
        let l = crate::agents::lockrec::Lock::read(&hub.setting(&format!("lock.{d}")).await.unwrap_or_default());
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
        // (who has a KiCad open is asked before the lock every project's checks share)
        let all: Vec<String> = state().lock().unwrap().keys().cloned().collect();
        let open: std::collections::HashSet<String> = all.into_iter().filter(|k| embed::gui_route(k).is_some()).collect();
        let mut m = state().lock().unwrap();
        // live while a client asked lately, its panel is open, its KiCad is open, or a run goes
        m.retain(|k, p| now.saturating_sub(p.asked) < WATCH_MS || super::mgmt::is_open(k, "checks") || open.contains(k) || p.drc.sched.running_since > 0 || p.erc.sched.running_since > 0);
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
    let (free, heavy, other_cli, busy) = tokio::task::spawn_blocking(|| (free_mb(), heavy_job(), other_cli(), busy_now())).await.unwrap_or_default();
    let remote = remote_ready(hub).await;
    for (pro, files) in pros {
        // Its folder is asked first: while one does not answer, the other projects' checks go on. All that looks at its files is done here, on a thread that
        // may wait, and before the lock every project's checks share.
        let f2 = files.clone();
        let looked = crate::files::reach::apart(super::canonical::folder_of(&pro), move || async move {
            let locks: Vec<String> = [&f2.pcb, &f2.sch].into_iter().filter(|d| !d.is_empty()).map(|d| super::canonical::doc_lock(d)).collect();
            (locks, disk_revs(&f2), doc_bytes(&f2, "drc"), doc_bytes(&f2, "erc"))
        }).await;
        let Ok((locks, (erc_rev, drc_rev), drc_bytes, erc_bytes)) = looked else { continue };
        let bytes = |s: &str| if s == "drc" { drc_bytes } else { erc_bytes };
        let agent = { let mut held = HELD.get_or_init(Default::default).lock().unwrap().clone(); let a = agent_since(hub, &locks, &mut held, &pro).await; *HELD.get().unwrap().lock().unwrap() = held; a };
        let person = PERSON.get_or_init(Default::default).lock().unwrap().get(&pro).copied().unwrap_or(0);
        // Avoid even probing KiCad for background work. If a request arrives during
        // this tick its wake will let us probe on the next one.
        let requested = with(&pro, |p| p.erc.sched.demand || p.drc.sched.demand).unwrap_or(false);
        let ready = requested && super::edchecks::ready(&pro).await.is_some();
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
                if x.saw(rev, now) { changed = true }
                x.sched.agent_since = agent; x.sched.person_at = person; x.sched.free_mb = free; x.sched.heavy = heavy.clone(); x.sched.other_cli = other_cli;
                if x.sched.demand && !requested { continue }
                let next = fd::next_ignoring_machine(now, &x.sched, ready && !x.saved_next);
                let in_editor = next == Do::RunEditor;
                x.sched.need_mb = if in_editor { 0 } else if x.full_next { fd::need_full_mb(s, bytes(s), x.peak_full_mb) } else { fd::need_mb(s, bytes(s), x.peak_mb) };
                let was = std::mem::take(&mut x.deferred);
                // where a run that may go runs: here, on the person's other machine set up for checks, or not yet
                let start = |x: &mut Src, host: Option<Remote>, acts: &mut Vec<_>| {
                    if host.is_none() { RUNNING.lock().unwrap().push((format!("{pro}|{s}"), x.sched.need_mb)); }
                    x.sched.demand = false; x.saved_next = false; x.sched.running_editor = in_editor;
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
    let deep = if s == "drc" { refused(hub, &f.pcb).await } else { None };
    let (o, peak) = match &host {
        _ if deep.is_some() => (deep.map(Err), 0),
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
async fn run_editor(_hub: &Arc<Hub>, pro: &str, f: &project::Files, s: &str, cancel: &tokio::sync::Notify, full: bool) -> Option<(Outcome, bool)> {
    let route = super::edchecks::ready(pro).await?;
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
    let Some(c) = cad::CHECKS.iter().find(|c| c.id == s) else { return (None, 0) };
    let argv = cad::fill(c.argv, &[("cli", &rt.cli), ("pcb", &f.pcb), ("sch", &f.sch), ("out", &dir.to_string_lossy())]);
    let report = dir.join(c.report);
    let (h, old, version) = (hub.clone(), report.clone(), rt.version.clone());
    let Ok(config) = file_work(move || {
        #[cfg(test)] { crate::agents::proc::tests::note(&dir, "write"); crate::agents::proc::tests::note(&old, "remove"); }
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(&old); // before the run: what is there after it is this run's
        (!full).then(|| lib_free_config(&h, &version))
    }).await else { return (None, 0) };
    let mut cmd = low_priority(&argv);
    if let Some(d) = config { cmd.env("KICAD_CONFIG_HOME", d); }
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

/// Why the KiCad here does not check the board at `path` (a board with more copper layers than it knows); None for any other document.
pub async fn refused(hub: &Arc<Hub>, path: &str) -> Option<String> {
    if !super::deeplayers::is_board(path) { return None }
    let (cli, path) = (ipc::runtime(hub).await.cli.clone(), PathBuf::from(path));
    tokio::task::spawn_blocking(move || super::deeplayers::board_refused(&cli, &path)).await.ok().flatten()
}
/// KiCad's check of one saved document as kicad-cli reports it (JSON): DRC of a board, ERC of a schematic. For `kicad_edit`, which says
/// what an edit added to it (kedit::check_delta). None: no kicad-cli, or no report within 90 s.
pub async fn report_of(hub: &Arc<Hub>, path: &str) -> Option<Value> {
    let rt = ipc::runtime(hub).await; if rt.cli.is_empty() || refused(hub, path).await.is_some() { return None }
    let board = path.ends_with(".kicad_pcb"); let dir = made_cache_dir(hub).await;
    let out = dir.join(format!("edit-{}-{}.json", std::process::id(), ks::digest(&format!("{path}{:?}", std::time::Instant::now()))));
    let target = if board { path.to_string() } else { root_sch(path) };
    let argv: Vec<String> = [rt.cli.as_str(), if board { "pcb" } else { "sch" }, if board { "drc" } else { "erc" }, "--format", "json", "--units", "mm", "-o", &out.to_string_lossy(), &target].iter().map(|s| s.to_string()).chain(board.then(|| "--schematic-parity".to_string())).collect();
    let mut cmd = low_priority(&argv);
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let done = tokio::time::timeout(Duration::from_secs(90), async { cmd.spawn().ok()?.wait().await.ok() }).await;
    let text = taken(out).await;
    done.ok().flatten()?; serde_json::from_str(&text?).ok()
}
/// The last checks `kicad_edit` ran after its saves: (document, the revision of everything they read, when, the report). An edit that
/// follows one starts from it (`report_of_cached`) instead of running the same check on the same files again.
static KEPT: Mutex<Vec<(String, String, std::time::Instant, Value)>> = Mutex::new(vec![]);
const KEPT_MOST: usize = 4;
/// What cannot be seen in a file (a font installed meanwhile) is not carried on for long.
const KEPT_FOR: Duration = Duration::from_secs(600);
/// The revision of every file a check of `path` reads (traced: every file a real kicad-cli DRC and ERC opened or looked for): KiCad's files
/// beside the project (project, board, rules, drawing sheets, tables, `.kicad_prl`, `.kicad_plan`, `.backplane.json`), the sheets below it,
/// the libraries, KiCad's own settings and KiCad itself. None when that cannot be told: such a check is not kept. `followed` has the rest.
fn check_rev(path: &str, cli: &str, root: &str, version: &str, config: Option<&Path>) -> Option<String> {
    let pro = ipc::pro_of(path); if pro.is_empty() { return None }
    let dir = Path::new(&pro).parent()?;
    if !Path::new(&pro).with_extension("kicad_sch").exists() && Path::new(&pro).with_extension("sch").exists() { return None } // KiCad then reads the old-format schematic and its sheets
    let mut files = vec![]; sheet_files(dir, 3, &mut files); if files.len() > 256 { return None }
    for f in files.clone() { files.push(PathBuf::from(format!("{}.backplane.json", f.to_string_lossy()))) }
    for e in std::fs::read_dir(dir).ok()?.flatten() { let n = e.file_name().to_string_lossy().into_owned(); if !n.starts_with('~') && (n.contains(".kicad_") || n.ends_with("-lib-table")) { files.push(e.path()) } }
    let settings: Value = serde_json::from_slice(&crate::plat::read_file(&pro).ok()?).ok()?;
    for part in ["pcbnew", "schematic"] { match settings[part]["page_layout_descr_file"].as_str().unwrap_or("") { "" => {} s if s.contains(['/', '\\', '$']) => return None, s => files.push(PathBuf::from(s)) } } // KiCad looks in its own folder first, then in the project's
    files.extend([PathBuf::from(path), PathBuf::from(cli)]);
    files.extend(super::klib::LibIndex::check_inputs(dir, root, version, config)?);
    for e in std::fs::read_dir(config?.join(super::libtables::settings_version(version)?)).into_iter().flatten().flatten() { if e.file_type().is_ok_and(|t| !t.is_dir()) { files.push(e.path()) } }
    let mut v: Vec<String> = files.iter().map(|p| { let s = p.to_string_lossy(); format!("{s}={}", super::watch::file_stamp(&s).rev) }).collect();
    v.sort(); v.dedup();
    Some(ks::digest(&format!("{version}\n{}", v.join("\n"))))
}
/// What makes a check read more than `check_rev` looks at: simulation models (ERC opens them, and what they include), fonts, the clock,
/// the git repository.
const UNFOLLOWED: [&str; 6] = ["\"Sim.Library\"", "\"Spice_Lib_File\"", "(face ", "@{", "${CURRENT_", "${VCS"];
/// Whether `check_rev` looks at all a check of `path` reads: no `UNFOLLOWED` in the design, and no sheet outside the project's folders.
fn followed(path: &str) -> bool {
    let Some(dir) = Path::new(&ipc::pro_of(path)).parent().map(Path::to_path_buf) else { return false };
    let mut files = vec![]; sheet_files(&dir, 3, &mut files);
    let plain = |f: &Path| std::fs::read_to_string(f).ok().filter(|t| !UNFOLLOWED.iter().any(|u| t.contains(u)));
    let Ok(rd) = std::fs::read_dir(&dir) else { return false };
    if !rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| ["kicad_pro", "kicad_dru", "kicad_wks"].iter().any(|k| x == *k))).chain([PathBuf::from(path)]).all(|p| plain(&p).is_some()) { return false }
    files.iter().all(|f| plain(f).is_some_and(|t| t.split("\"Sheetfile\" \"").skip(1).all(|r| { let name = r.split('"').next().unwrap_or("");
        f.parent().and_then(|d| crate::plat::fs::canonicalize(&d.join(name)).ok()).is_some_and(|p| files.iter().any(|x| crate::plat::fs::canonicalize(x).is_ok_and(|x| x == p))) })))
}
async fn rev_of(hub: &Arc<Hub>, path: &str) -> Option<String> {
    if std::env::var("BACKPLANE_KEPT_CHECKS").is_ok_and(|v| v == "0") { return None } // off: a check before every edit, as before
    let rt = ipc::runtime(hub).await; let (p, target) = (path.to_string(), rt);
    tokio::task::spawn_blocking(move || check_rev(&p, &target.cli, &target.root, &target.version, super::libtables::config_root().as_deref())).await.ok().flatten()
}
fn kept(path: &str, rev: &str) -> Option<Value> { KEPT.lock().unwrap().iter().find(|(p, r, at, _)| p == path && r == rev && at.elapsed() < KEPT_FOR).map(|(.., v)| v.clone()) }
fn keep(path: &str, rev: String, report: Value) { let mut k = KEPT.lock().unwrap(); k.retain(|(p, ..)| p != path); if k.len() >= KEPT_MOST { k.remove(0); } k.push((path.into(), rev, std::time::Instant::now(), report)); }
/// `kicad_edit`'s check after its save: always run, and kept for the next edit's "before" when no file it reads changed meanwhile.
pub async fn report_after(hub: &Arc<Hub>, path: &str) -> Option<Value> {
    let rev = rev_of(hub, path).await;
    let report = report_of(hub, path).await?;
    if let Some(rev) = rev { if rev_of(hub, path).await.as_ref() == Some(&rev) {
        let p = path.to_string();
        if tokio::task::spawn_blocking(move || followed(&p)).await.unwrap_or(false) { keep(path, rev, report.clone()) }
    } }
    Some(report)
}
/// The `audit` op's ERC: the kept report of these very files (an edit's own check after its save, or the last audit), else a new one, kept.
/// Never the background check's, which may have run without the library checks.
pub async fn report_kept(hub: &Arc<Hub>, path: &str) -> Option<Value> {
    if KEPT.lock().unwrap().iter().any(|(p, ..)| p == path) { if let Some(v) = rev_of(hub, path).await.and_then(|r| kept(path, &r)) { return Some(v) } }
    report_after(hub, path).await
}
/// The netlists the `nets` op exported last, as `KEPT` keeps reports and by the same revision: the export opens no file that ERC does not
/// (traced). What is kept is what the op answers from, the parts and each net's pins, a small part of the file.
static KEPT_NETS: Mutex<Vec<(String, String, std::time::Instant, Arc<Nets>)>> = Mutex::new(vec![]);
/// The parts of a netlist, and the pins on each of its nets.
pub type Nets = (Vec<String>, std::collections::BTreeMap<String, Vec<String>>);
/// The largest netlist file whose nets are kept.
const NETLIST_MOST: usize = 32 << 20;
/// `export_netlist` read, or what was kept of it when no file it reads changed. A failed or incomplete export is never kept.
pub async fn netlist_kept(hub: &Arc<Hub>, path: &str) -> Result<Arc<Nets>, String> {
    let rev = rev_of(hub, path).await;
    if let Some(rev) = &rev { if let Some(b) = KEPT_NETS.lock().unwrap().iter().find(|(p, r, at, _)| p == path && r == rev && at.elapsed() < KEPT_FOR).map(|(.., b)| b.clone()) { return Ok(b) } }
    let file = export_netlist(hub, path).await?;
    let (bytes, nets) = tokio::task::spawn_blocking(move || { let b = std::fs::read(&file).unwrap_or_default(); let _ = std::fs::remove_file(&file); (b.len(), Arc::new(super::sch_audit::read_netlist(&b))) }).await.map_err(|e| e.to_string())?;
    if let Some(rev) = rev.filter(|_| bytes > 0 && bytes <= NETLIST_MOST) { if rev_of(hub, path).await.as_ref() == Some(&rev) {
        let p = path.to_string();
        if tokio::task::spawn_blocking(move || followed(&p)).await.unwrap_or(false) {
            let mut k = KEPT_NETS.lock().unwrap(); k.retain(|(p, ..)| p != path); if k.len() >= KEPT_MOST { k.remove(0); }
            k.push((path.into(), rev, std::time::Instant::now(), nets.clone()));
        }
    } }
    Ok(nets)
}
/// KiCad's check of one saved document, reusing the background check's finished report when its revision matches the files on disk
/// right now (`cached_report`), else the last edit's own check of these files (`report_after`), otherwise running kicad-cli
/// (`report_of`). Used for `kicad_edit`'s "before" check.
pub async fn report_of_cached(hub: &Arc<Hub>, path: &str) -> Option<Value> {
    let p = path.to_string();
    if let Ok(Some(v)) = tokio::task::spawn_blocking(move || cached_report(&p)).await { return Some(v) }
    if KEPT.lock().unwrap().iter().any(|(p, ..)| p == path) { if let Some(v) = rev_of(hub, path).await.and_then(|r| kept(path, &r)) { return Some(v) } }
    report_of(hub, path).await
}
/// The root schematic of the project `path` belongs to (a sub-sheet is checked and netlisted through its root).
pub(super) fn root_sch(path: &str) -> String { let pro = ipc::pro_of(path); let root = format!("{}.kicad_sch", pro.trim_end_matches(".kicad_pro")); if !pro.is_empty() && Path::new(&root).exists() { root } else { path.to_string() } }

/// A path as kicad-cli is given it. Windows: forward slashes and no `\\?\` lead, because a netlist exported from a path with
/// backslashes only can lose every child sheet and still exit 0. Elsewhere a backslash is part of a name, so the path stays as it is.
fn cli_path(path: &str) -> String { cli_path_in(path, cfg!(windows)) }
fn cli_path_in(path: &str, windows: bool) -> String { if windows { super::sch_tool::norm(path) } else { path.to_string() } }
/// Whether a file's bytes are one whole schematic: `(kicad_sch ...)` with every bracket closed (brackets inside quotes do not count).
fn whole_schematic(b: &[u8]) -> bool { b.trim_ascii_start().starts_with(b"(kicad_sch") && super::sexpr::forms(b).is_some() }
/// What a schematic's netlist must hold: a row for each use of a sheet, and the references placed for the board.
#[derive(Debug, Default, PartialEq)]
struct Drawn { sheets: usize, refs: std::collections::BTreeSet<String> }
/// One sheet file, as `drawn` needs it.
#[derive(Default)]
struct SheetFile { uuid: String, subs: Vec<(String, PathBuf, bool)>, parts: Vec<(bool, Vec<(String, String)>)> }
/// The whole hierarchy under `root`, or which sheet file is missing or damaged. KiCad's netlist export leaves out a sheet it cannot
/// load and exits 0 with no message, and an import of that netlist would take the sheet's parts for deleted ones. A child's name is
/// read as KiCad reads it: from the folder of the sheet naming it, with either slash, and with no variables.
fn drawn(root: &str) -> Result<Drawn, String> {
    let key = |f: &Path| crate::plat::fs::canonicalize(f).unwrap_or_else(|_| f.to_path_buf());
    let mut files = HashMap::<PathBuf, SheetFile>::new();
    let mut todo = vec![(PathBuf::from(root), String::new())];
    while let Some((file, from)) = todo.pop() {
        // one file under two spellings (`a.kicad_sch`, `../sub/a.kicad_sch`) is read once
        if files.contains_key(&key(&file)) { continue }
        let bad = |why: String| {
            let named = if from.is_empty() { String::new() } else { format!(" (named by {from})") };
            Err(format!("the schematic is incomplete: sheet file {}{named} {why}. The netlist could lack that sheet's parts and nets, so it was not exported. Restore the file, or correct or delete the sheet that names it, then try again", file.display()))
        };
        let bytes = match std::fs::read(&file) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return bad("is missing".into()),
            Err(e) => return bad(format!("cannot be read ({e})")),
        };
        if !whole_schematic(&bytes) { return bad("is damaged or is not a KiCad schematic".into()) }
        let x = super::sexpr::parse(&bytes);
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut f = SheetFile { uuid: x.attr("uuid").into(), ..Default::default() };
        for s in x.all("sheet") {
            let name = super::schematic::sheet_prop(s, "Sheetfile", "Sheet file");
            if name.is_empty() { continue }
            let child = dir.join(name.replace('\\', "/"));
            f.subs.push((s.attr("uuid").into(), key(&child), s.attr("on_board") != "no"));
            todo.push((child, file.display().to_string()));
        }
        // a rule area can keep the parts it touches off the board: which ones is KiCad's to say, so none of this sheet's are asked for
        let area = x.all("rule_area").any(|a| a.attr("on_board") == "no");
        for s in x.all("symbol") {
            let uses = s.get("instances").all("project").flat_map(|p| p.all("path")).map(|p| (p.arg(0).to_string(), p.attr("reference").to_string())).collect();
            f.parts.push((!area && s.attr("on_board") != "no", uses));
        }
        files.insert(key(&file), f);
    }
    // each use of each sheet; a sheet inside itself, or more uses than any design has, is left to KiCad
    let (mut out, mut off) = (Drawn::default(), std::collections::BTreeSet::new());
    let top = key(Path::new(root));
    let mut uses = vec![(vec![top.clone()], format!("/{}", files[&top].uuid), true)];
    while let Some((line, path, on)) = uses.pop() {
        out.sheets += 1;
        if out.sheets > 5000 { return Ok(Drawn::default()) }
        let f = &files[&line[line.len() - 1]];
        for (placed, refs) in &f.parts {
            // `#PWR01`: a power symbol or flag, never in a netlist
            let Some((_, r)) = refs.iter().find(|(p, r)| *p == path && !r.is_empty() && !r.starts_with('#')) else { continue };
            if on && *placed { out.refs.insert(r.clone()); } else { off.insert(r.clone()); }
        }
        for (id, child, placed) in &f.subs {
            if line.contains(child) { return Ok(Drawn::default()) }
            let mut line = line.clone(); line.push(child.clone());
            uses.push((line, format!("{path}/{id}"), on && *placed));
        }
    }
    out.refs.retain(|r| !off.contains(r));
    Ok(out)
}
/// Why an exported netlist is not its schematic's, None when it holds all of `want`.
fn netlist_lacks(net: &[u8], want: &Drawn) -> Option<String> {
    let x = super::sexpr::parse(net);
    let sheets = x.get("design").all("sheet").count();
    if sheets < want.sheets { return Some(format!("it has {sheets} of the schematic's {} sheets", want.sheets)) }
    let has: std::collections::HashSet<&str> = x.get("components").all("comp").map(|c| c.attr("ref")).collect();
    let lost: Vec<&str> = want.refs.iter().map(String::as_str).filter(|r| !has.contains(r)).collect();
    if !lost.is_empty() {
        let more = if lost.len() > 8 { format!(" and {} more", lost.len() - 8) } else { String::new() };
        return Some(format!("it lacks parts the schematic has: {}{more}", lost[..lost.len().min(8)].join(", ")))
    }
    (!netlist_has_its_nets(&x)).then(|| "it has parts but no nets".into())
}
/// An exported netlist with parts that have pins has nets too: KiCad gives every unconnected pin one. Parts without pins (mounting
/// holes, logos) may stand alone. A part whose library part is not listed counts as one with pins.
fn netlist_has_its_nets(x: &super::sexpr::Sx) -> bool {
    if x.all("nets").any(|n| n.all("net").next().is_some()) { return true }
    let mut without_pins = std::collections::HashSet::new();
    for p in x.all("libparts").flat_map(|l| l.all("libpart")) {
        if p.all("pins").any(|p| p.all("pin").next().is_some()) { return false }
        without_pins.insert((p.attr("lib"), p.attr("part")));
    }
    x.all("components").flat_map(|c| c.all("comp")).all(|c| { let l = c.get("libsource"); without_pins.contains(&(l.attr("lib"), l.attr("part"))) })
}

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
    let dir = made_cache_dir(hub).await;
    let out = dir.join(format!("edit-{}-{}.xml", std::process::id(), ks::digest(&format!("{path}{:?}", std::time::Instant::now()))));
    let argv: Vec<String> = [rt.cli.as_str(), "sch", "export", "netlist", "--format", "kicadxml", "-o", &cli_path(&out.to_string_lossy()), &cli_path(&root_sch(path))].iter().map(|s| s.to_string()).collect();
    let mut cmd = low_priority(&argv);
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let done = tokio::time::timeout(Duration::from_secs(90), async { cmd.spawn().ok()?.wait().await.ok() }).await;
    let text = taken(out).await;
    done.ok().flatten()?; Some(netlist_pins(&text?))
}
/// Export a schematic to a temporary KiCad S-expression `.net` file for `kicad_edit`'s `import_netlist`.
/// Caller is responsible for removing the returned temporary file after `ImportNetlist` finishes.
pub async fn export_netlist(hub: &Arc<Hub>, sch_path: &str) -> Result<String, String> {
    let rt = ipc::runtime(hub).await;
    if rt.cli.is_empty() { return Err("kicad-cli is not available to export a netlist from the schematic".into()) }
    let src = cli_path(&root_sch(sch_path));
    if !Path::new(&src).is_file() { return Err(format!("schematic not found: {src}")) }
    let root = src.clone();
    let want = tokio::task::spawn_blocking(move || drawn(&root)).await.map_err(|e| e.to_string())??;
    let dir = made_cache_dir(hub).await;
    let out = dir.join(format!("import-{}-{}.net", std::process::id(), ks::digest(&format!("{src}{:?}", std::time::Instant::now()))));
    let argv: Vec<String> = [rt.cli.as_str(), "sch", "export", "netlist", "--format", "kicadsexpr", "-o", &cli_path(&out.to_string_lossy()), &src].iter().map(|s| s.to_string()).collect();
    let mut cmd = low_priority(&argv);
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let output = tokio::time::timeout(Duration::from_secs(90), cmd.output()).await
        .map_err(|_| "kicad-cli sch export netlist timed out".to_string())?
        .map_err(|e| format!("kicad-cli sch export netlist failed to start: {e}"))?;
    if !output.status.success() {
        taken(out).await;
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("kicad-cli sch export netlist failed: {}", if err.is_empty() { output.status.to_string() } else { err }));
    }
    let made = out.clone();
    let lacks = tokio::task::spawn_blocking(move || std::fs::read(&made).map_or_else(|e| Some(format!("it cannot be read ({e})")), |b| netlist_lacks(&b, &want))).await.unwrap_or_else(|e| Some(e.to_string()));
    if let Some(why) = lacks {
        taken(out).await;
        return Err(format!("the netlist kicad-cli exported from {src} is incomplete, so it was not used: {why}"));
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
    #[cfg(target_os = "linux")] let mut c = {
        // only where the hub's probe found scopes usable (memscope.rs), with only the properties this systemd takes
        let sr = crate::scopeprobe::program();
        let scope = std::env::var_os("BACKPLANE_CHECKS_NO_SCOPE").is_none() && !NO_SCOPE.load(std::sync::atomic::Ordering::Relaxed) && crate::memscope::usable() && (Path::new(&sr).is_file() || on_path(&sr))
            && std::env::var_os("XDG_RUNTIME_DIR").map_or(false, |d| Path::new(&d).join("bus").exists());
        let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, if scope { sr.as_str() } else { "nice" });
        if scope {
            c.args(crate::scopeprobe::scope_base_args(crate::memscope::no_expand()));
            c.arg("--slice=bpkicad.slice");
            for p in ["MemoryMax=50%", "ManagedOOMPreference=none"] { if crate::memscope::takes(p) { c.args(["-p", p]); } }
            c.args(["--", "nice"]);
        }
        c.arg("-n").arg("15").args(argv); c
    };
    #[cfg(all(unix, not(target_os = "linux")))] let mut c = {
        let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, "nice");
        c.arg("-n").arg("15").args(argv); c
    };
    #[cfg(windows)] let mut c = { const BELOW_NORMAL: u32 = 0x0000_4000; let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &argv[0]); c.args(&argv[1..]); c.creation_flags(crate::plat::proc::NO_WINDOW | BELOW_NORMAL); c };
    c.current_dir(std::path::MAIN_SEPARATOR_STR);
    c
}

// Another machine ----------------------------------------------------------------------------------------------------------------

/// The person's other machine checks may run on: the setting `checks.remote` (an ssh destination, "user@linux-box"; empty, the default:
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
/// A long job in an open KiCad (a DRC, a zone fill, a load), in words ("" none).
fn heavy_job() -> String {
    super::progress::running().into_iter().next().map_or(String::new(), |t| if t.is_empty() { "a job in KiCad".into() } else { format!("{t} in KiCad") })
}
/// A test says whether one runs (1 yes, 2 no), whatever else is on the computer; 0: looked for.
#[cfg(test)] pub static PRETEND_OTHER_CLI: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Whether a kicad-cli runs on this machine that is not one of these checks (an agent's export, a release's checks, anybody's). Linux
/// reads /proc; elsewhere it is not known.
fn other_cli() -> bool {
    #[cfg(test)] match PRETEND_OTHER_CLI.load(std::sync::atomic::Ordering::SeqCst) { 0 => {} n => return n == 1 }
    let mine: Vec<u32> = OURS.get_or_init(Default::default).lock().unwrap().clone();
    let Ok(rd) = std::fs::read_dir("/proc") else { return false };
    rd.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .any(|pid| !mine.contains(&pid) && std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "kicad-cli"))
}
/// systemd would not make a scope here once: every run after goes without one.
static NO_SCOPE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(target_os = "linux")]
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
    let Some(fs) = tokio::task::spawn_blocking(move || super::formal::rules_path(&path).is_file().then(|| super::formal::check_file(&path))).await.unwrap_or_default() else { return };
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
    // (looked for apart, files/reach.rs: a request asks this, on a hub worker)
    let at = raw.to_string();
    let files = crate::files::reach::apart(super::canonical::folder_of(raw), move || async move { super::xprobe::files_of(&at) }).await.map_err(|s| s.to_string())?
        .ok_or_else(|| format!("no KiCad project (.kicad_pro) found for {raw}"))?;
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
            if let Some(x) = state().lock().unwrap().get_mut(&pro) { x.request_run(src, p["full"] == true, p["saved"] == true) }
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
            let route = super::edchecks::ready(&pro).await;
            mark("ready");
            if let Some(route) = route {
                // the sheets' names only when the editor has not given the sheet's path already (a big schematic is slow to read)
                let need = f.anchors.first().is_some_and(|a| a.doc == "sch" && super::edchecks::seen_path(&a.sheet).is_none());
                let sch = with(&pro, |p| p.files.sch.clone()).unwrap_or_default();
                let sheets = if need { tokio::task::spawn_blocking(move || super::edchecks::sheets(&sch, &|p| crate::plat::read_text(p).ok())).await.unwrap_or_default() } else { HashMap::new() };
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

/// A test's stand-in for DRC run in the open KiCad on unsaved edits: one finding, `title`.
#[cfg(test)]
pub(crate) fn pretend_unsaved_drc(pro: &str, title: &str) {
    let mut m = state().lock().unwrap(); let x = &mut m.get_mut(pro).expect("the project is live").drc;
    x.findings = vec![Finding { id: "u".into(), source: "drc".into(), severity: "warning".into(), title: title.into(), ..Default::default() }];
    x.in_editor = true; x.unsaved = true;
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_windows_path_reaches_kicad_cli_with_forward_slashes() {
        for (p, want) in [(r"C:\p\main.kicad_sch", "C:/p/main.kicad_sch"), (r"C:\p/main.kicad_sch", "C:/p/main.kicad_sch"), (r"\\?\C:\p\main.kicad_sch", "C:/p/main.kicad_sch"), ("C:/p/main.kicad_sch", "C:/p/main.kicad_sch")] {
            assert_eq!(cli_path_in(p, true), want);
        }
        assert_eq!(cli_path_in(r"/p/a\b.kicad_sch", false), r"/p/a\b.kicad_sch");
    }
    #[test] fn a_netlist_is_exported_only_from_a_whole_hierarchy() {
        let d = crate::plat::tmp::dir("checkrun-sheets"); let at = |f: &str| d.join(f);
        let sheet = |key: &str, f: &str| format!("(kicad_sch (title \"a ) b\") (sheet (property \"Sheetname\" \"S\") (property \"{key}\" \"{f}\")))");
        std::fs::create_dir(at("sub")).unwrap();
        // the root names sub/a (as Windows writes it), which names b beside itself with the old key; b names a again
        std::fs::write(at("r.kicad_sch"), sheet("Sheetfile", r"sub\\a.kicad_sch")).unwrap();
        std::fs::write(at("sub/a.kicad_sch"), sheet("Sheet file", "b.kicad_sch")).unwrap();
        std::fs::write(at("sub/b.kicad_sch"), sheet("Sheetfile", "../sub/a.kicad_sch")).unwrap();
        let root = at("r.kicad_sch").to_string_lossy().into_owned();
        assert_eq!(drawn(&root), Ok(Drawn::default()), "a sheet inside itself is left to KiCad");
        let says = |file: &str, by: &str, why: &str| { let e = drawn(&root).unwrap_err(); assert!(e.contains(file) && e.contains(by) && e.contains(why), "{e}") };
        // two levels down: damaged in each way KiCad drops without a word, then missing
        for text in ["", "hello", "(kicad_sch (sheet"] { std::fs::write(at("sub/b.kicad_sch"), text).unwrap(); says("b.kicad_sch", "a.kicad_sch", "damaged") }
        std::fs::remove_file(at("sub/b.kicad_sch")).unwrap(); says("b.kicad_sch", "a.kicad_sch", "is missing");
        std::fs::remove_file(at("sub/a.kicad_sch")).unwrap(); says("a.kicad_sch", "r.kicad_sch", "is missing");
    }
    #[test] fn a_netlist_without_its_schematics_sheets_or_parts_is_not_used() {
        let d = crate::plat::tmp::dir("checkrun-drawn"); let at = |f: &str| d.join(f);
        let part = |r: &str, more: &str, paths: &[&str]| format!("(symbol {more} (instances (project \"p\" {})))", paths.iter().enumerate().map(|(i, p)| format!("(path \"{p}\" (reference \"{r}{}\") (unit 1))", i + 1)).collect::<String>());
        let sheet = |id: &str, more: &str| format!("(sheet {more} (uuid \"{id}\") (property \"Sheetfile\" \"c.kicad_sch\"))");
        // the child is used three times, once kept off the board; the root has a fiducial, a power symbol, a part kept off the board
        // and one of another project's
        std::fs::write(at("r.kicad_sch"), format!("(kicad_sch (uuid \"r\") {} {} {} {} {} {} {})", part("FID", "", &["/r"]), part("#PWR", "", &["/r"]), part("X", "(on_board no)", &["/r"]), part("Z", "", &["/other"]), sheet("a", ""), sheet("b", ""), sheet("c", "(on_board no)"))).unwrap();
        std::fs::write(at("c.kicad_sch"), format!("(kicad_sch (uuid \"q\") {})", part("R", "", &["/r/a", "/r/b", "/r/c"]))).unwrap();
        let want = drawn(&at("r.kicad_sch").to_string_lossy()).unwrap();
        assert_eq!(want, Drawn { sheets: 4, refs: ["FID1", "R1", "R2"].map(String::from).into() });
        let net = |sheets: usize, refs: &[&str]| format!("(export (design {}) (components {}) (libparts) (nets (net (code \"1\"))))", "(sheet (name \"/\"))".repeat(sheets), refs.iter().map(|r| format!("(comp (ref \"{r}\"))")).collect::<String>());
        assert_eq!(netlist_lacks(net(4, &["FID1", "R1", "R2"]).as_bytes(), &want), None);
        // what a backslash path gave on Windows: the root's fiducials and holes, no pins, no nets, one sheet
        assert_eq!(netlist_lacks(b"(export (design (sheet (name \"/\"))) (components (comp (ref \"FID1\") (libsource (lib \"M\") (part \"F\")))) (libparts (libpart (lib \"M\") (part \"F\") (pins))) (nets))", &want).unwrap(), "it has 1 of the schematic's 4 sheets");
        assert_eq!(netlist_lacks(net(4, &["FID1", "R1"]).as_bytes(), &want).unwrap(), "it lacks parts the schematic has: R2");
        // a rule area that keeps parts off the board: only the sheets are compared
        std::fs::write(at("c.kicad_sch"), format!("(kicad_sch (uuid \"q\") (rule_area (on_board no)) {})", part("R", "", &["/r/a", "/r/b", "/r/c"]))).unwrap();
        assert_eq!(drawn(&at("r.kicad_sch").to_string_lossy()).unwrap(), Drawn { sheets: 4, refs: ["FID1"].map(String::from).into() });
    }
    #[test] fn a_netlist_with_pins_but_no_nets_is_not_used() {
        let net = |comps: &str, parts: &str, nets: &str| format!("(export (version \"E\") (components {comps}) (libparts {parts}) (nets {nets}))");
        let comp = "(comp (ref \"R1\") (libsource (lib \"D\") (part \"R\")))";
        let (pins, none) = ("(libpart (lib \"D\") (part \"R\") (pins (pin (num \"1\"))))", "(libpart (lib \"D\") (part \"R\"))");
        for (c, p, n, ok) in [(comp, pins, "(net (code \"1\") (name \"A\"))", true), (comp, pins, "", false), (comp, "", "", false), (comp, none, "", true), ("", "", "", true)] {
            assert_eq!(netlist_lacks(net(c, p, n).as_bytes(), &Drawn::default()).is_none(), ok, "{c} {p} {n}");
        }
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
        p.request_run("drc", true, false);
        assert_eq!(fd::next_ignoring_machine(person, &p.drc.sched, true), Do::RunEditor);
        assert!(p.drc.full_next);
        assert_eq!(fd::next_ignoring_machine(person, &p.erc.sched, true), Do::Nothing);
        p.request_run("", false, false);
        for s in SOURCES {
            let sched = &p.src(s).sched;
            assert_eq!(fd::next_ignoring_machine(person, sched, true), Do::RunEditor);
            assert_eq!(fd::next_ignoring_machine(person, sched, false), Do::Run);
        }
        assert!(!p.drc.saved_next && !p.erc.saved_next);
        p.request_run("", false, true); p.request_run("", false, false);
        assert!(p.drc.saved_next && p.erc.saved_next, "a press of Run beside it does not take the review's run back into KiCad");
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
    #[test] fn iso_findings_point_past_a_net_tie_and_surface_unmatched_inputs() {
        use super::super::gerber::{iso_report_json, iso_verify::{self, synth::{self, G, U}, Netlist}};
        let mut g = G::new("Copper,L1,Top");
        g.disc("AGND", "NT1.1", 0, 0, 500 * U);
        g.disc("DGND", "NT1.2", 1000 * U, 0, 500 * U);
        g.part_copper("NT1", [0, -250 * U, 1000 * U, 250 * U]);
        g.track("AGND", &[(0, 0), (0, -10000 * U), (1000 * U, -10000 * U)], 200 * U);
        g.track("DGND", &[(1000 * U, 0), (1000 * U, -10000 * U)], 200 * U);
        let b = synth::board(&[("test-F_Cu.gbr".into(), g.end())]);
        let check = |n: &Netlist| iso_verify::verify_gerber_netlist_iso(&b, n);
        let r = check(&Netlist::from_attrs(&b));
        let j = iso_report_json(&r, "fab", "x2_attrs", 0);
        assert_eq!(j["shorts"][0]["bypasses_tie"], true);
        let fs = iso_findings("outputs", "fab", &r);
        assert!(fs[0].title.contains("bypasses a net tie"));
        assert!(fs[0].anchors[0].at && (fs[0].anchors[0].y - 10.).abs() < 0.11);
        assert_eq!(j["shorts"][0]["crossing_board_mm"]["y"], fs[0].anchors[0].y);
        let missing = check(&Netlist::parse("ANT: J1.1"));
        assert_eq!(iso_findings("outputs", "fab", &missing)[0].rule, "gerber_iso_missing_pad");
        let empty = check(&Netlist::parse(""));
        assert_eq!(iso_findings("outputs", "fab", &empty)[0].rule, "gerber_iso_inconclusive");
    }
    #[test] fn iso_drill_finding_identifies_the_tool_in_board_coordinates() {
        use super::super::gerber::{iso_report_json, iso_verify::{self, synth::{self, G, U}, Netlist}};
        let mut g = G::new("Copper,L1,Top");
        g.disc("SIG", "J1.1", 47000 * U, -52000 * U, 600 * U);
        g.disc("SIG", "J2.1", 53000 * U, -52000 * U, 600 * U);
        g.track("SIG", &[(47000 * U, -52000 * U), (53000 * U, -52000 * U)], 200 * U);
        let tool = synth::drill(false, 1, 2, &[(50000 * U, -52000 * U, 1000 * U)]);
        let line = tool.lines().position(|s| s.starts_with('X')).unwrap() + 1;
        let b = synth::board(&[("track.gbr".into(), g.end()), ("tool.drl".into(), tool)]);
        let r = iso_verify::verify_gerber_netlist_iso(&b, &Netlist::from_attrs(&b));
        let j = iso_report_json(&r, "fab", "x2_attrs", 0);
        let open = &j["opens"][0];
        assert_eq!(open["non_plated_tool"], json!({"file":"tool.drl", "line":line}));
        assert_eq!(open["at_board_mm"], json!({"x":50.0, "y":52.0}));
        assert!(open["gap_nm"].is_null());
        let f = &iso_findings("outputs", "fab", &r)[0];
        assert!(f.detail.contains("tool.drl") && f.detail.contains(&format!("line {line}")));
        assert!(f.anchors[0].at && f.anchors[0].y == 52.0);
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

    /// Six edits in a row: each starts from the check the one before ended with, until any file that check read is another one.
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn an_edits_check_is_the_next_edits_before_until_a_file_it_read_changes() {
        let d = crate::plat::tmp::dir("checkrun-kept"); let (p, home) = (d.join("p"), d.join("hub"));
        for f in ["sheets", "own.pretty"] { std::fs::create_dir_all(p.join(f)).unwrap() } std::fs::create_dir_all(&home).unwrap();
        let table = |n: &str| format!("({n} (version 7) (lib (name \"own\")(type \"KiCad\")(uri \"${{KIPRJMOD}}/own.{}\")(options \"\")(descr \"\")))", if n == "fp_lib_table" { "pretty" } else { "kicad_sym" });
        for (f, t) in [("a.kicad_pro", "{}".to_string()), ("a.kicad_pcb", "(kicad_pcb)".into()), ("a.kicad_sch", "(kicad_sch (sheet (property \"Sheetfile\" \"sheets/io.kicad_sch\")))".into()), ("sheets/io.kicad_sch", "(kicad_sch)".into()),
            ("fp-lib-table", table("fp_lib_table")), ("sym-lib-table", table("sym_lib_table")), ("own.pretty/R.kicad_mod", "(footprint)".into()), ("own.kicad_sym", "(kicad_symbol_lib)".into())] { std::fs::write(p.join(f), t).unwrap() }
        let (cli, log) = (d.join("kicad/bin/kicad-cli"), d.join("runs.log")); std::fs::create_dir_all(d.join("kicad/bin")).unwrap();
        // A synthetic version so rev_of never reads the host user's live ~/.config/kicad/10.99 tables against this stub runtime.
        std::fs::write(d.join("kicad/manifest.json"), "{\"version\":\"99.99.0-test\"}").unwrap();
        let script = |mark: &str| format!("#!/bin/sh\n# {mark}\n[ \"$1\" = --version ] && {{ echo 10.0.9; exit 0; }}\nkind=$3; n=$(($(wc -l < '{log}') + 1)); echo \"$2\" >> '{log}'\n[ \"$kind\" = netlist ] && [ -e '{fail}' ] && exit 3\nwhile [ $# -gt 0 ]; do [ \"$1\" = -o ] && {{ if [ \"$kind\" = netlist ]; then echo \"(export (design (sheet) (sheet) (sheet)) (nets (net (name N$n))))\"; else echo \"{{\\\"n\\\": $n}}\"; fi > \"$2\"; }}; shift; done\n", log = log.display(), fail = d.join("fail").display());
        std::fs::write(&log, "").unwrap(); crate::plat::tmp::exe(&cli, script("a"));
        let cfg = crate::hub::Cfg { home, version: "0.0.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        hub.commit(&json!({"$":"SettingSet","key":"kicad.path","value":cli.to_string_lossy(),"at":1})).await.unwrap();
        let runs = || std::fs::read_to_string(&log).unwrap().lines().count();
        for doc in ["a.kicad_pcb", "a.kicad_sch"] {
            let doc = p.join(doc); let doc = doc.to_string_lossy(); let start = runs();
            for n in 0..6 {
                let before = report_of_cached(&hub, &doc).await.unwrap();
                assert_eq!(before["n"], start + 1 + n, "the report before edit {n} is the one after the edit before it");
                std::fs::write(&*doc, format!("{} ", std::fs::read_to_string(&*doc).unwrap())).unwrap(); // the edit, saved
                report_after(&hub, &doc).await.unwrap();
            }
            assert_eq!(runs() - start, 7, "one check an edit, and one before the first");
        }
        let doc = p.join("a.kicad_pcb"); let doc = doc.to_string_lossy();
        for (f, t) in [("a.kicad_pcb", "(kicad_pcb (x))"), ("a.kicad_sch", "(kicad_sch (x))"), ("sheets/io.kicad_sch", "(kicad_sch (x))"), ("new.kicad_sch", "(kicad_sch)"), ("a.kicad_pro", "{\"x\":1}"), ("a.kicad_dru", "(version 1)"), ("page.kicad_wks", "(kicad_wks)"),
            ("a.kicad_prl", "{}"), ("a.kicad_plan", "{}"), ("a.kicad_pcb.backplane.json", "{}"), ("a.kicad_sch.backplane.json", "{}"), ("sheets/io.kicad_sch.backplane.json", "{}"), ("design-block-lib-table", "(design_block_lib_table)"),
            ("own.pretty/R.kicad_mod", "(footprint (x))"), ("own.pretty/new.kicad_mod", "(footprint)"), ("own.kicad_sym", "(kicad_symbol_lib (x))"), ("fp-lib-table", "(fp_lib_table (version 7))"), ("sym-lib-table", "(sym_lib_table (version 7))"), ("../kicad/bin/kicad-cli", &script("b"))] {
            report_after(&hub, &doc).await.unwrap(); let n = runs();
            report_of_cached(&hub, &doc).await.unwrap(); assert_eq!(runs(), n, "nothing changed");
            std::fs::write(p.join(f), t).unwrap();
            report_of_cached(&hub, &doc).await.unwrap(); assert_eq!(runs(), n + 1, "{f} changed");
        }
        // `audit` and `nets` of the schematic: one run each until a file it reads changes, whichever; an edit's own check serves the next audit
        let sch = p.join("a.kicad_sch"); let sch = sch.to_string_lossy();
        for (f, t) in [("a.kicad_sch", "(kicad_sch (y))"), ("sheets/io.kicad_sch", "(kicad_sch (y))"), ("new2.kicad_sch", "(kicad_sch)"), ("a.kicad_pro", "{\"y\":1}"), ("page.kicad_wks", "(kicad_wks (y))"), ("a.kicad_prl", "{\"y\":1}"),
            ("a.kicad_sch.backplane.json", "{\"y\":1}"), ("own.kicad_sym", "(kicad_symbol_lib (y))"), ("own.pretty/R.kicad_mod", "(footprint (y))"), ("sym-lib-table", "(sym_lib_table (version 8))"), ("fp-lib-table", "(fp_lib_table (version 8))"), ("../kicad/bin/kicad-cli", &script("c"))] {
            report_after(&hub, &sch).await.unwrap(); let first = netlist_kept(&hub, &sch).await.unwrap(); let n = runs();
            for _ in 0..3 { report_kept(&hub, &sch).await.unwrap(); assert_eq!(netlist_kept(&hub, &sch).await.unwrap(), first); }
            assert_eq!(runs(), n, "nothing changed: no program is started");
            std::fs::write(p.join(f), t).unwrap();
            assert_eq!(report_kept(&hub, &sch).await.unwrap()["n"], n + 1, "{f} changed");
            assert_ne!(netlist_kept(&hub, &sch).await.unwrap(), first, "{f} changed"); assert_eq!(runs(), n + 2);
        }
        // a run that failed is not kept, and what cannot be followed is run each time
        std::fs::write(d.join("fail"), "").unwrap(); std::fs::write(&*sch, "(kicad_sch (z))").unwrap(); assert!(netlist_kept(&hub, &sch).await.is_err()); std::fs::remove_file(d.join("fail")).unwrap(); netlist_kept(&hub, &sch).await.unwrap();
        for t in ["(kicad_sch (property \"Sim.Library\" \"m.lib\"))", "(kicad_sch (text \"${CURRENT_DATE}\"))", "(kicad_sch (font (face \"Arial\")))"] {
            std::fs::write(&*sch, t).unwrap(); let n = runs();
            for _ in 0..2 { report_kept(&hub, &sch).await.unwrap(); netlist_kept(&hub, &sch).await.unwrap(); } assert_eq!(runs(), n + 4, "{t}");
        }
        std::fs::write(&*sch, "(kicad_sch)").unwrap();
        // KiCad's own settings files, each made and then changed
        let (cfg, at) = (d.join("cfg"), |cfg: &Path| check_rev(&doc, &cli.to_string_lossy(), "", "10.0.9", Some(cfg)).unwrap()); std::fs::create_dir_all(cfg.join("10.0")).unwrap();
        for f in ["kicad_common.json", "pcbnew.json", "eeschema.json", "kicad_advanced", "fp-lib-table", "sym-lib-table"] { for t in ["", "(x)"] { let old = at(&cfg); std::fs::write(cfg.join("10.0").join(f), t).unwrap(); assert_ne!(at(&cfg), old, "{f}"); } }
        // what this cannot follow is never kept: a library in a place only KiCad knows, a sheet outside the project's folders, a drawing
        // sheet elsewhere, and what reads more than the design's own files
        for (f, t) in [("fp-lib-table", "(fp_lib_table (lib (name \"x\")(type \"KiCad\")(uri \"${SOMEWHERE}/x.pretty\")))"), ("a.kicad_sch", "(kicad_sch (property \"Sheetfile\" \"../out.kicad_sch\"))"),
            ("a.kicad_pro", "{\"pcbnew\":{\"page_layout_descr_file\":\"../page.kicad_wks\"}}"), ("a.kicad_pro", "{\"text_variables\":{\"D\":\"${CURRENT_DATE}\"}}"), ("page.kicad_wks", "(kicad_wks (tbtext \"${CURRENT_TIME_LOCALE}\"))"),
            ("sheets/io.kicad_sch", "(kicad_sch (property \"Sim.Library\" \"m.lib\"))"), ("a.kicad_sch", "(kicad_sch (property \"Spice_Lib_File\" \"m.lib\"))"), ("a.kicad_pcb", "(kicad_pcb (font (face \"Arial\")))"),
            ("a.kicad_pcb", "(kicad_pcb (gr_text \"${VCSHASH}\"))"), ("a.kicad_pcb", "(kicad_pcb (gr_text \"@{vcsidentifier()}\"))")] {
            std::fs::write(d.join("out.kicad_sch"), "(kicad_sch)").unwrap(); let old = std::fs::read(p.join(f)).unwrap();
            std::fs::write(p.join(f), t).unwrap(); report_after(&hub, &doc).await.unwrap(); let n = runs();
            report_of_cached(&hub, &doc).await.unwrap(); assert_eq!(runs(), n + 1, "{f} is not followed"); std::fs::write(p.join(f), old).unwrap();
        }
        std::fs::remove_file(d.join("kicad/manifest.json")).unwrap(); // a KiCad of unknown version: its settings folder is not known
        report_after(&hub, &doc).await.unwrap(); let n = runs(); report_of_cached(&hub, &doc).await.unwrap(); assert_eq!(runs(), n + 1);
        // no schematic is fine, an old-format one in its place is not followed
        std::fs::remove_file(p.join("a.kicad_sch")).unwrap(); at(&cfg); std::fs::write(p.join("a.sch"), "").unwrap();
        assert!(check_rev(&doc, &cli.to_string_lossy(), "", "10.0.9", Some(&cfg)).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The files of an edit's checks, of a netlist and of the background check are made and removed on the blocking pool, and are gone with the answer.
    #[cfg(unix)] #[tokio::test] async fn a_checks_files_are_never_touched_on_a_hub_worker() {
        let d = crate::plat::tmp::dir("checkrun-pool"); let (p, home) = (d.join("p"), d.join("hub"));
        std::fs::create_dir_all(&p).unwrap(); std::fs::create_dir_all(&home).unwrap(); std::fs::create_dir_all(d.join("kicad/bin")).unwrap();
        for (f, t) in [("a.kicad_pro", "{}"), ("a.kicad_pcb", "(kicad_pcb)"), ("a.kicad_sch", "(kicad_sch)")] { std::fs::write(p.join(f), t).unwrap() }
        std::fs::write(d.join("kicad/manifest.json"), "{\"version\":\"99.99.0-test\"}").unwrap();
        let cli = d.join("kicad/bin/kicad-cli"); let fail = d.join("fail");
        crate::plat::tmp::exe(&cli, format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 10.0.9; exit 0; }}\nkind=$3\nwhile [ $# -gt 0 ]; do [ \"$1\" = -o ] && {{ if [ \"$kind\" = netlist ]; then echo '(export (design (sheet)) (nets))'; else echo '{{\"violations\": [], \"unconnected_items\": [], \"schematic_parity\": []}}'; fi > \"$2\"; }}; shift; done\n[ -e '{}' ] && exit 3\nexit 0\n", fail.display()));
        let cfg = crate::hub::Cfg { home: home.clone(), version: "0.0.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        hub.commit(&json!({"$":"SettingSet","key":"kicad.path","value":cli.to_string_lossy(),"at":1})).await.unwrap();
        let (pcb, sch, pro) = (p.join("a.kicad_pcb").to_string_lossy().into_owned(), p.join("a.kicad_sch").to_string_lossy().into_owned(), p.join("a.kicad_pro").to_string_lossy().into_owned());
        let left = || std::fs::read_dir(home.join("cache/checks")).unwrap().flatten().filter(|e| { let n = e.file_name().to_string_lossy().into_owned(); n.starts_with("edit-") || n.starts_with("import-") }).count();
        let touched = || crate::agents::proc::tests::touched(&home.join("cache/checks"));
        assert!(report_of(&hub, &pcb).await.unwrap()["violations"].is_array()); assert_eq!((touched(), left()), ((1, 1, 0), 0), "an edit's check");
        assert!(netlist_of(&hub, &sch).await.is_some()); assert_eq!((touched(), left()), ((2, 2, 0), 0), "the nets of an edit's parts");
        std::fs::write(&fail, "").unwrap(); assert!(export_netlist(&hub, &sch).await.unwrap_err().contains("failed")); std::fs::remove_file(&fail).unwrap();
        assert_eq!((touched(), left()), ((3, 3, 0), 0), "an export that failed leaves nothing");
        let made = export_netlist(&hub, &sch).await.unwrap(); assert!(Path::new(&made).is_file()); assert_eq!((touched(), left()), ((4, 3, 0), 1), "the caller's to remove");
        // the background check: an old report is never taken for this run's
        let f = project::Files { pro: pro.clone(), pcb: pcb.clone(), sch: sch.clone(), ..Default::default() }; let dir = home.join("cache/checks").join(ks::digest(&pro));
        assert!(matches!(run_cli(&hub, &pro, &f, "drc", &tokio::sync::Notify::new(), false).await.0, Some(Ok(v)) if v.is_empty()));
        assert_eq!(touched(), (5, 4, 0), "the background check");
        assert!(dir.join(cad::CHECKS.iter().find(|c| c.id == "drc").unwrap().report).is_file() && home.join("cache/checks/kicad-config/10.0/fp-lib-table").is_file());
        crate::plat::tmp::exe(&cli, "#!/bin/sh\n[ \"$1\" = --version ] && { echo 10.0.9; exit 0; }\nexit 3\n");
        assert!(matches!(run_cli(&hub, &pro, &f, "drc", &tokio::sync::Notify::new(), false).await.0, Some(Err(_))), "the last run's report was read");
    }
}
