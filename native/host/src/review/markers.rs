//! The design review's findings as markers in the open KiCad (Backplane KiCad bp.13: `SetHostMarkers`, the fork's BACKPLANE_EMBED.md):
//! one named set, "review", per editor (the board's findings in the PCB editor, the schematic's in the schematic editor), rings in the
//! host's colours by severity, never written to the design (host state: not in the file, DRC/ERC results or undo). Sent after each review
//! run, cleared when the run has none; only where the runtime has the command. A click on one (ET_MARKER_CLICKED, set "review") opens the
//! Checks panel on that finding. Pure `markers`, tested.
use crate::files::kicad::findings::Finding;
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

pub const SET: &str = "review";
/// Markers sent per editor at most (the worst first).
pub const MAX: usize = 400;

/// The markers of the findings for one editor ("pcb" or "sch"): each finding anchored there, its id, title, severity, items (KIIDs),
/// place (nanometres, when it has one and no items), layer, sheet, detail with the fix.
pub fn markers(fs: &[Finding], doc: &str) -> Vec<Value> {
    let mut v: Vec<(u8, Value)> = vec![];
    for f in fs {
        let mine: Vec<_> = f.anchors.iter().filter(|a| a.doc == doc).collect();
        if mine.is_empty() || f.severity == "excluded" { continue }
        let items: Vec<Value> = mine.iter().filter(|a| !a.uuid.is_empty()).map(|a| json!({"value": a.uuid})).collect();
        let at = mine.iter().find(|a| a.at);
        if items.is_empty() && at.is_none() { continue } // nowhere to put it
        let sev = match f.severity.as_str() { "error" => "MS_ERROR", "warning" => "MS_WARNING", _ => "MS_INFO" };
        let mut m = json!({"id": f.id, "title": format!("{} ({})", f.title, f.source), "severity": sev, "items": items,
            "detail": if f.fix.is_empty() { f.detail.clone() } else { format!("{} Fix: {}", f.detail, f.fix).trim().to_string() }});
        if let Some(a) = at { if items_empty(&m) { m["at_nm"] = json!({"x_nm": (a.x * 1e6).round() as i64, "y_nm": (a.y * 1e6).round() as i64}) } }
        if let Some(l) = mine.iter().map(|a| a.layer.as_str()).find(|l| !l.is_empty()) { if doc == "pcb" { m["layer"] = json!(l) } }
        // the sheet as KIIDs ("/<root>/<sheet>", the symbol's instance: the right one of a sheet used twice); a sheet named by its
        // names ("/Power/", ERC's) only for a marker without items, which carry their own
        if doc == "sch" { if let Some(s) = mine.iter().map(|a| a.sheet.as_str()).find(|s| kiid_path(s) || (s.starts_with('/') && items_empty(&m))) { m["sheet_path"] = json!(s) } }
        v.push((crate::files::kicad::findings::rank(&f.severity), m));
    }
    v.sort_by_key(|x| x.0);
    v.into_iter().take(MAX).map(|x| x.1).collect()
}
/// "/<uuid>/<uuid>": a sheet path of KIIDs
fn kiid_path(s: &str) -> bool { s.starts_with('/') && s.len() > 1 && s.trim_matches('/').split('/').all(|k| k.len() == 36 && k.chars().all(|c| c.is_ascii_hexdigit() || c == '-')) }
fn items_empty(m: &Value) -> bool { m["items"].as_array().map_or(true, Vec::is_empty) }
/// Whether the open KiCad shows host markers: its own GetCapabilities (the embedded editor's, not the headless server's) lists the
/// capability `embed-host-markers` or the command SetHostMarkers.
pub fn capable(caps: &Value) -> bool {
    let has = |k: &str, f: &dyn Fn(&str) -> bool| caps[k].as_array().map_or(false, |a| a.iter().filter_map(Value::as_str).any(|s| f(s)));
    has("capabilities", &|s| s == "embed-host-markers") || has("commands", &|s| s.ends_with("SetHostMarkers"))
}

/// Send a run's findings to the open KiCad of the project, if it can show them (the hub's own actor).
pub async fn send(_hub: &Arc<Hub>, pro: &str, fs: &[Finding]) {
    let Some(route) = crate::files::kicad::embed::gui_route(pro) else { return };
    // the route's capabilities (read when the editor came up), else the editor's own GetCapabilities
    let caps = if capable(&json!({"capabilities": route.caps})) { json!({"capabilities": route.caps}) } else {
        crate::files::kicad::embed::gui_call(&route, "kiapi.backplane.GetCapabilities", json!({})).await["message"].clone()
    };
    if !capable(&caps) { eprintln!("review: no markers: the open KiCad does not list embed-host-markers ({} capabilities)", route.caps.len()); return }
    let me = crate::files::kicad::coedit::client_name(&crate::files::kicad::coedit::Who::Hub("review"));
    for (doc, kind) in [("pcb", "FK_PCB"), ("sch", "FK_SCH")] {
        let ms = markers(fs, doc);
        let o = crate::files::kicad::embed::gui_call_as(&route, "kiapi.backplane.embed.SetHostMarkers", json!({"kind": kind, "set": SET, "markers": ms}), &me).await;
        if o["ok"].as_bool().unwrap_or(false) { eprintln!("review: {} {doc} markers sent to KiCad", ms.len()) } else { eprintln!("review: KiCad took no {doc} markers: {}", o["error"].as_str().unwrap_or("no answer")) }
    }
}

/// ET_MARKER_CLICKED on one of ours: the finding is published as the one to show (info `review.clicked.<digest>`: {id, title, at}); the
/// client shows it in an open Checks panel, else on the strip's chip (the panel is not opened: it would slide the canvas under the pointer).
/// Answers whether the event was ours.
pub fn on_event(pro: &str, ev: &Value) -> bool {
    if !(ev["type"] == "ET_MARKER_CLICKED" || ev["type"].as_i64() == Some(26)) || ev["marker"]["set"] != SET { return false }
    let id = ev["marker"]["id"].as_str().unwrap_or("").to_string();
    let title = ev["marker"]["title"].as_str().unwrap_or("").to_string();
    let Some(ag) = crate::agents::handle() else { return true };
    let (hub, pro) = (ag.hub.clone(), pro.to_string());
    tokio::spawn(async move {
        let _ = hub.set_info(&format!("review.clicked.{}", crate::files::kicad::kserve::digest(&pro)), &json!({"id": id, "title": title, "at": crate::hub::now_ms()}).to_string()).await;
    });
    true
}

