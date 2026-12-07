//! External tscircuit autorouter bridge (`@tscircuit/capacity-autorouter`) over `SimpleRouteJson`.
//!
//! Converts Backplane's live KiCad IPC `kroute::Board` directly into tscircuit's `SimpleRouteJson`
//! (with per-net `nominalTraceWidth`, board clearances, and polygon `outline`), invokes an external
//! runner over stdin/stdout JSON (`BACKPLANE_TSCIRCUIT_RUNNER`, or `bun`/`node` with the bundled
//! `scripts/tscircuit-autoroute.mjs`), and converts the returned `SimplifiedPcbTrace[]` back into
//! `kroute::Routed` tracks and vias for `kicad_edit` to commit via live KiCad IPC.

use super::kroute::{Board, Kind, Routed, Shape, Span, P};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const RUNNER_SCRIPT: &str = include_str!("../../../../scripts/tscircuit-autoroute.mjs");

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub installed: bool,
    pub version: String,
    pub runtime: String,
    pub error: String,
}

static CACHED_STATUS: std::sync::OnceLock<tokio::sync::Mutex<Option<Status>>> = std::sync::OnceLock::new();

fn status_cache() -> &'static tokio::sync::Mutex<Option<Status>> {
    CACHED_STATUS.get_or_init(|| tokio::sync::Mutex::new(None))
}

/// Decide which routing engine to run given an optional explicit `engine` field on the `route` op,
/// the hub's `kicad.autorouter` setting (`"builtin"` | `"tscircuit"` | `"off"`), and net count.
pub fn resolve_engine(explicit: Option<&str>, setting: &str, net_count: usize) -> Result<&'static str, String> {
    let eff = if setting.is_empty() { "builtin" } else { setting };
    match explicit {
        Some("tscircuit") => {
            if eff == "off" {
                Err("External tscircuit autorouter is disabled (`kicad.autorouter` is `off`). Enable it in Settings → CAD → PCB autorouter (or propose `kicad.autorouter: builtin` or `tscircuit`).".into())
            } else {
                Ok("tscircuit")
            }
        }
        Some("builtin") => Ok("builtin"),
        Some(other) => Err(format!("unknown route engine `{other}`: expected `builtin` or `tscircuit`")),
        None => {
            if eff == "tscircuit" && net_count >= 2 { Ok("tscircuit") } else { Ok("builtin") }
        }
    }
}

/// Map a KiCad copper layer name (`F.Cu`, `In1.Cu`, ..., `B.Cu`) to tscircuit's `SimpleRouteJson` layer name.
pub fn kicad_to_tsci_layer(kicad: &str, layers: &[String]) -> String {
    if kicad == "F.Cu" { return "top".into() }
    if kicad == "B.Cu" { return "bottom".into() }
    if let Some(n) = kicad.strip_prefix("In").and_then(|s| s.strip_suffix(".Cu")) {
        return format!("inner{n}");
    }
    match layers.iter().position(|l| l == kicad) {
        Some(0) => "top".into(),
        Some(i) if i + 1 == layers.len() => "bottom".into(),
        Some(i) => format!("inner{i}"),
        None => "top".into(),
    }
}

/// Map a tscircuit `SimpleRouteJson` layer name (`top`, `bottom`, `inner1`, ...) back to an index in `board.layers`.
pub fn tsci_to_kicad_layer(tsci: &str, layers: &[String]) -> Option<usize> {
    if layers.is_empty() { return None }
    match tsci {
        "top" | "F.Cu" => layers.iter().position(|l| l == "F.Cu").or(Some(0)),
        "bottom" | "B.Cu" => layers.iter().position(|l| l == "B.Cu").or(Some(layers.len() - 1)),
        other => {
            if let Some(idx) = layers.iter().position(|l| l == other) { return Some(idx) }
            if let Some(n) = other.strip_prefix("inner").and_then(|s| s.parse::<usize>().ok()) {
                let name = format!("In{n}.Cu");
                if let Some(idx) = layers.iter().position(|l| l == &name) { return Some(idx) }
                if n < layers.len() { return Some(n) }
            }
            None
        }
    }
}

/// Compute the ordered list of routable KiCad copper layer indices.
/// When 2 or more (but not all) layers are routable (e.g. a 6-layer board with 3 solid plane
/// layers), compacting the stack to only those active signal layers makes tscircuit's
/// `MultiGraphTopologyPlannerSolver` up to 13x faster and guarantees traces never land on planes.
pub fn compute_active_layers(board: &Board, allowed_layers: &[usize]) -> Vec<usize> {
    let n = board.layers.len();
    if n == 0 { return vec![]; }
    let mut active: Vec<usize> = if !allowed_layers.is_empty() {
        let mut v: Vec<usize> = allowed_layers.iter().copied().filter(|&i| i < n).collect();
        v.sort_unstable();
        v.dedup();
        v
    } else {
        (0..n).filter(|&i| i >= 64 || (board.planes & (1u64 << i)) == 0).collect()
    };
    // tscircuit expects at least 2 layers in its stack; if caller restricted to a single layer,
    // keep the full board stack and rely on keepout rectangles for the disallowed layers.
    if active.len() < 2 {
        active = (0..n).collect();
    }
    active
}

/// Map a KiCad layer index into a compacted tscircuit layer name given `active_layers`.
fn active_kicad_idx_to_tsci(kicad_idx: usize, active_layers: &[usize]) -> Option<String> {
    let pos = active_layers.iter().position(|&i| i == kicad_idx)?;
    let len = active_layers.len();
    if pos == 0 {
        Some("top".into())
    } else if pos + 1 == len && len >= 2 {
        Some("bottom".into())
    } else {
        Some(format!("inner{pos}"))
    }
}

/// Map a KiCad copper layer name into a compacted tscircuit layer name given `active_layers`.
fn active_kicad_name_to_tsci(kicad: &str, board_layers: &[String], active_layers: &[usize]) -> String {
    if let Some(idx) = board_layers.iter().position(|l| l == kicad) {
        if let Some(mapped) = active_kicad_idx_to_tsci(idx, active_layers) {
            return mapped;
        }
    }
    kicad_to_tsci_layer(kicad, board_layers)
}

/// Map a compacted tscircuit layer name back to a KiCad layer index in `board.layers`.
pub fn tsci_to_kicad_layer_mapped(tsci: &str, board_layers: &[String], active_layers: &[usize]) -> Option<usize> {
    if active_layers.is_empty() || active_layers.len() == board_layers.len() {
        return tsci_to_kicad_layer(tsci, board_layers);
    }
    let len = active_layers.len();
    match tsci {
        "top" => active_layers.first().copied(),
        "bottom" => active_layers.last().copied(),
        other => {
            if let Some(idx) = board_layers.iter().position(|l| l == other) {
                return Some(idx);
            }
            if let Some(n) = other.strip_prefix("inner").and_then(|s| s.parse::<usize>().ok()) {
                if n > 0 && n < len {
                    return Some(active_layers[n]);
                }
            }
            tsci_to_kicad_layer(other, board_layers)
        }
    }
}

fn layer_names_for_mask_mapped(mask: u64, active_layers: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    for (pos, &kicad_idx) in active_layers.iter().enumerate() {
        if kicad_idx < 64 && (mask & (1u64 << kicad_idx)) != 0 {
            let len = active_layers.len();
            let name = if pos == 0 {
                "top".into()
            } else if pos + 1 == len && len >= 2 {
                "bottom".into()
            } else {
                format!("inner{pos}")
            };
            out.push(name);
        }
    }
    out
}

fn shape_center_and_size(s: &Shape) -> (f64, f64, f64, f64) {
    let (x0, y0, x1, y1) = s.bbox();
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let w = (x1 - x0).max(0.05);
    let h = (y1 - y0).max(0.05);
    (cx, cy, w, h)
}

/// Join `Kind::Edge` segments into a single closed polygon outline if they form one.
fn extract_closed_outline(board: &Board) -> Option<Vec<Value>> {
    let mut segs: Vec<(P, P)> = board.items.iter().filter_map(|it| {
        if it.kind != Kind::Edge { return None }
        match it.shape {
            Shape::Capsule(a, b, _) if a.dist(b) > 1e-4 => Some((a, b)),
            _ => None,
        }
    }).collect();
    if segs.len() < 3 { return None }
    let (start, mut cur) = segs.remove(0);
    let mut pts = vec![start, cur];
    let tol = 0.05;
    while !segs.is_empty() {
        if let Some(idx) = segs.iter().position(|(a, b)| a.dist(cur) <= tol || b.dist(cur) <= tol) {
            let (a, b) = segs.remove(idx);
            let next = if a.dist(cur) <= tol { b } else { a };
            cur = next;
            if cur.dist(start) <= tol { break }
            pts.push(cur);
        } else {
            return None;
        }
    }
    if cur.dist(start) > tol || pts.len() < 3 { return None }
    Some(pts.into_iter().map(|p| json!({ "x": p.0, "y": p.1 })).collect())
}

/// Export a `kroute::Board` and requested `nets` (with per-net widths `wof`) into tscircuit's `SimpleRouteJson`.
/// Compacts away solid plane layers and excluded layers whenever 2+ signal layers remain so
/// tscircuit's topology mesh stays compact and never routes onto power/ground planes.
pub fn to_simple_route_json(
    board: &Board,
    nets: &[String],
    wof: &HashMap<String, f64>,
    min_via_diameter: f64,
    allowed_layers: &[usize],
) -> Value {
    to_simple_route_json_with_layers(board, nets, wof, min_via_diameter, allowed_layers).0
}

/// Same as `to_simple_route_json`, also returning the compacted `active_layers` mapping so callers
/// can translate tscircuit output layers back into exact `board.layers` indices.
pub fn to_simple_route_json_with_layers(
    board: &Board,
    nets: &[String],
    wof: &HashMap<String, f64>,
    min_via_diameter: f64,
    allowed_layers: &[usize],
) -> (Value, Vec<usize>) {
    to_simple_route_json_with_opts(board, nets, wof, min_via_diameter, allowed_layers, false, 8.0)
}

fn to_simple_route_json_with_opts(
    board: &Board,
    nets: &[String],
    wof: &HashMap<String, f64>,
    min_via_diameter: f64,
    allowed_layers: &[usize],
    full_board: bool,
    corridor_margin: f64,
) -> (Value, Vec<usize>) {
    let active_layers = compute_active_layers(board, allowed_layers);
    let compacted = active_layers.len() < board.layers.len();
    let layer_count = active_layers.len().max(2);
    let min_trace_width = wof.values().copied().fold(f64::MAX, f64::min);
    let min_trace_width = if min_trace_width.is_finite() && min_trace_width > 0.0 { min_trace_width } else { 0.15 };

    let edge_bb = board.items.iter()
        .filter(|it| it.kind == Kind::Edge)
        .map(|it| it.shape.bbox())
        .fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, x| {
            (m.0.min(x.0), m.1.min(x.1), m.2.max(x.2), m.3.max(x.3))
        });
    let (board_min_x, board_min_y, board_max_x, board_max_y) = if edge_bb.0 < edge_bb.2 && edge_bb.1 < edge_bb.3 {
        edge_bb
    } else {
        let all_bb = board.items.iter()
            .map(|it| it.shape.bbox())
            .fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, x| {
                (m.0.min(x.0), m.1.min(x.1), m.2.max(x.2), m.3.max(x.3))
            });
        if all_bb.0 <= all_bb.2 && all_bb.1 <= all_bb.3 {
            (all_bb.0 - 2.0, all_bb.1 - 2.0, all_bb.2 + 2.0, all_bb.3 + 2.0)
        } else {
            (0.0, 0.0, 50.0, 50.0)
        }
    };

    // Only emit explicit keepout rectangles for blocked layers when compaction did not apply
    // (e.g. caller explicitly asked for a single copper layer on a 2+ layer board).
    let mut blocked_layers: Vec<String> = Vec::new();
    if !compacted {
        for (i, name) in board.layers.iter().enumerate() {
            let disallowed = if !allowed_layers.is_empty() {
                !allowed_layers.contains(&i)
            } else {
                i < 64 && (board.planes & (1u64 << i)) != 0
            };
            if disallowed {
                blocked_layers.push(kicad_to_tsci_layer(name, &board.layers));
            }
        }
    }

    // Compute a routing corridor around requested nets' pads/vias so dense multi-BGA boards
    // don't feed thousands of irrelevant faraway obstacles or huge empty areas into tscircuit's mesh.
    let req_set: std::collections::HashSet<&str> = nets.iter().map(String::as_str).collect();
    let mut rx0 = f64::MAX;
    let mut ry0 = f64::MAX;
    let mut rx1 = f64::MIN;
    let mut ry1 = f64::MIN;
    for it in &board.items {
        if matches!(it.kind, Kind::Pad | Kind::Via) && req_set.contains(it.net.as_str()) {
            let (ix0, iy0, ix1, iy1) = it.shape.bbox();
            rx0 = rx0.min(ix0);
            ry0 = ry0.min(iy0);
            rx1 = rx1.max(ix1);
            ry1 = ry1.max(iy1);
        }
    }
    let use_corridor = !full_board && board.items.len() > 400 && rx0 <= rx1 && ry0 <= ry1;
    let corridor_margin = corridor_margin.clamp(1.0, 200.0);
    let (min_x, min_y, max_x, max_y) = if use_corridor {
        (
            board_min_x.max(rx0 - corridor_margin),
            board_min_y.max(ry0 - corridor_margin),
            board_max_x.min(rx1 + corridor_margin),
            board_max_y.min(ry1 + corridor_margin),
        )
    } else {
        (board_min_x, board_min_y, board_max_x, board_max_y)
    };

    let mut obstacles = Vec::new();
    for it in &board.items {
        if it.kind == Kind::Edge { continue }
        let mut ls = layer_names_for_mask_mapped(it.layers, &active_layers);
        // Drop obstacles that lie solely on blocked plane/excluded layers.
        if !blocked_layers.is_empty() {
            ls.retain(|l| !blocked_layers.contains(l));
        }
        if ls.is_empty() { continue }
        if use_corridor && !req_set.contains(it.net.as_str()) {
            let (ix0, iy0, ix1, iy1) = it.shape.bbox();
            if ix1 < min_x || ix0 > max_x || iy1 < min_y || iy0 > max_y {
                continue;
            }
        }
        let connected: Vec<String> = match it.kind {
            Kind::Pad | Kind::Track | Kind::Via if !it.net.is_empty() => vec![it.net.clone()],
            _ => vec![],
        };
        // Subdivide diagonal capsules (routed tracks) into compact axis-aligned boxes so they
        // don't turn into huge AABBs OR explode into 64 tiny rects per segment on dense BGA boards.
        if let Shape::Capsule(a, b, r) = it.shape {
            let dx = (b.0 - a.0).abs();
            let dy = (b.1 - a.1).abs();
            let w_cap = (2.0 * r).max(0.05);
            if dx > 0.05 && dy > 0.05 {
                let len = a.dist(b);
                let steps = ((len / w_cap.max(0.6)).ceil() as usize).clamp(2, 8);
                for s in 0..steps {
                    let t0 = s as f64 / steps as f64;
                    let t1 = (s + 1) as f64 / steps as f64;
                    let x0 = a.0 + (b.0 - a.0) * t0;
                    let y0 = a.1 + (b.1 - a.1) * t0;
                    let x1 = a.0 + (b.0 - a.0) * t1;
                    let y1 = a.1 + (b.1 - a.1) * t1;
                    obstacles.push(json!({
                        "type": "rect",
                        "layers": ls,
                        "center": { "x": (x0 + x1) * 0.5, "y": (y0 + y1) * 0.5 },
                        "width": ((x1 - x0).abs() + w_cap).max(0.05),
                        "height": ((y1 - y0).abs() + w_cap).max(0.05),
                        "connectedTo": connected,
                    }));
                }
                continue;
            }
        }
        let (cx, cy, w, h) = shape_center_and_size(&it.shape);
        obstacles.push(json!({
            "type": "rect",
            "layers": ls,
            "center": { "x": cx, "y": cy },
            "width": w,
            "height": h,
            "connectedTo": connected,
        }));
    }

    if !blocked_layers.is_empty() {
        obstacles.push(json!({
            "type": "rect",
            "layers": blocked_layers,
            "center": { "x": (min_x + max_x) * 0.5, "y": (min_y + max_y) * 0.5 },
            "width": (max_x - min_x).max(1.0),
            "height": (max_y - min_y).max(1.0),
            "connectedTo": [],
        }));
    }

    let mut connections = Vec::new();
    for net in nets {
        // Collect existing vias on this net so BGA dogbone fanout vias become the routing terminals
        // (allowing tscircuit to route cleanly on inner signal layers & run length matching).
        let net_vias: Vec<(f64, f64, Vec<String>)> = board.items.iter()
            .filter(|it| it.kind == Kind::Via && it.net == *net)
            .map(|it| {
                let (vx, vy, _, _) = shape_center_and_size(&it.shape);
                let mut vls = layer_names_for_mask_mapped(it.layers, &active_layers);
                if !blocked_layers.is_empty() {
                    vls.retain(|l| !blocked_layers.contains(l));
                }
                (vx, vy, vls)
            })
            .filter(|(_, _, vls)| !vls.is_empty())
            .collect();

        let mut raw_pts: Vec<(f64, f64, Vec<String>, String)> = Vec::new();
        for it in &board.items {
            if it.kind != Kind::Pad || it.net != *net { continue }
            let (cx, cy, _, _) = shape_center_and_size(&it.shape);
            let mut ls = layer_names_for_mask_mapped(it.layers, &active_layers);
            if !blocked_layers.is_empty() {
                let unblocked: Vec<String> = ls.iter().filter(|l| !blocked_layers.contains(l)).cloned().collect();
                if !unblocked.is_empty() {
                    ls = unblocked;
                }
            }
            if ls.is_empty() {
                ls.push("top".into());
            }
            // If this SMD pad already has a nearby dogbone fanout via on the same net (<= 1.25 mm),
            // route from that dogbone via across all its unblocked signal layers instead of the buried pad.
            let (px, py, pls) = if ls.len() == 1 {
                if let Some((vx, vy, vls)) = net_vias.iter()
                    .min_by(|a, b| {
                        let da = (a.0 - cx).hypot(a.1 - cy);
                        let db = (b.0 - cx).hypot(b.1 - cy);
                        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .filter(|(vx, vy, _)| (vx - cx).hypot(vy - cy) <= 1.25)
                {
                    (*vx, *vy, vls.clone())
                } else {
                    (cx, cy, ls)
                }
            } else {
                (cx, cy, ls)
            };
            let pid = if !it.of.0.is_empty() && !it.of.1.is_empty() {
                format!("{}.{}", it.of.0, it.of.1)
            } else if !it.of.0.is_empty() {
                it.of.0.clone()
            } else {
                format!("pt_{}", raw_pts.len())
            };
            if !raw_pts.iter().any(|(ex, ey, _, _)| (ex - px).hypot(ey - py) < 0.05) {
                raw_pts.push((px, py, pls, pid));
            }
        }
        let mut pts = Vec::new();
        for (px, py, ls, pid) in raw_pts {
            // tscircuit requires `layer` XOR `layers` on each pointToConnect (never both).
            let pt = if ls.len() > 1 {
                json!({ "pointId": pid, "x": px, "y": py, "layers": ls })
            } else {
                let layer = ls.first().cloned().unwrap_or_else(|| "top".into());
                json!({ "pointId": pid, "x": px, "y": py, "layer": layer })
            };
            pts.push(pt);
        }
        if pts.len() >= 2 {
            let mut conn = json!({
                "name": net,
                "pointsToConnect": pts,
            });
            if let Some(&w) = wof.get(net) {
                if w > 0.0 {
                    conn["nominalTraceWidth"] = json!(w);
                }
            }
            connections.push(conn);
        }
    }

    let via_d = min_via_diameter.max(0.2);
    let mut srj = json!({
        "layerCount": layer_count,
        "minTraceWidth": min_trace_width.max(0.05),
        "defaultViaDiameter": via_d,
        "minViaDiameter": via_d,
        "bounds": {
            "minX": min_x,
            "maxX": max_x,
            "minY": min_y,
            "maxY": max_y,
        },
        "obstacles": obstacles,
        "connections": connections,
    });
    if board.min_clearance > 0.0 {
        srj["minTraceToPadEdgeClearance"] = json!(board.min_clearance);
    }
    if board.edge_clearance > 0.0 {
        srj["minBoardEdgeClearance"] = json!(board.edge_clearance);
    }
    if board.hole_clearance > 0.0 {
        srj["minTraceToHoleEdgeClearance"] = json!(board.hole_clearance);
    }
    if !use_corridor {
        if let Some(poly) = extract_closed_outline(board) {
            srj["outline"] = Value::Array(poly);
        }
    }
    (srj, active_layers)
}

fn default_via_span(board: &Board, from: usize, to: usize, via_override: Option<(f64, f64)>, diam_hint: Option<f64>) -> Span {
    let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
    if let Some((size, drill)) = via_override {
        return Span { from: lo, to: hi, ty: "VT_THROUGH".into(), size, drill, n: 1, like: Value::Null };
    }
    if let Some(s) = board.spans.iter().find(|s| s.from == lo && s.to == hi) {
        return s.clone();
    }
    if let Some(s) = board.spans.first() {
        let mut c = s.clone();
        c.from = lo;
        c.to = hi;
        return c;
    }
    let size = diam_hint.filter(|d| *d >= 0.2).unwrap_or(0.6);
    let drill = (size * 0.5).clamp(0.15, size - 0.15);
    Span { from: lo, to: hi, ty: "VT_THROUGH".into(), size, drill, n: 1, like: Value::Null }
}

/// Parse tscircuit `SimplifiedPcbTrace[]` JSON output into `kroute::Routed` results per requested net.
pub fn parse_traces(
    out: &Value,
    board: &Board,
    nets: &[String],
    via_override: Option<(f64, f64)>,
) -> Vec<(String, Result<Routed, (Routed, String)>)> {
    let full: Vec<usize> = (0..board.layers.len()).collect();
    parse_traces_mapped(out, board, nets, via_override, &full, true)
}

/// Same as `parse_traces`, mapping compacted tscircuit layer names back via `active_layers`.
/// When `allow_new_vias` is `false` (standalone `mode: "tune"`), never emits new vias so
/// existing BGA/layer-change vias are preserved untouched with zero `hole_to_hole` errors.
pub fn parse_traces_mapped(
    out: &Value,
    board: &Board,
    nets: &[String],
    via_override: Option<(f64, f64)>,
    active_layers: &[usize],
    allow_new_vias: bool,
) -> Vec<(String, Result<Routed, (Routed, String)>)> {
    let mut by_net: HashMap<String, Routed> = HashMap::new();
    let traces = out["traces"].as_array().into_iter().flatten();
    for tr in traces {
        let net = tr["connection_name"].as_str()
            .or_else(|| tr["net"].as_str())
            .unwrap_or("")
            .to_string();
        if net.is_empty() { continue }
        let net_name = net.clone();
        let entry = by_net.entry(net).or_default();
        let Some(route) = tr["route"].as_array() else { continue };
        let mut prev_wire: Option<(P, usize, f64)> = None;
        for step in route {
            let rty = step["route_type"].as_str().unwrap_or("");
            let (Some(x), Some(y)) = (step["x"].as_f64(), step["y"].as_f64()) else { continue };
            let p = P(x, y);
            if rty == "wire" {
                let Some(lidx) = step["layer"].as_str().and_then(|l| tsci_to_kicad_layer_mapped(l, &board.layers, active_layers)) else {
                    prev_wire = None;
                    continue;
                };
                let step_w = step["width"].as_f64().filter(|w| w.is_finite() && *w > 0.0).unwrap_or(0.0);
                if let Some((a, prev_l, prev_w)) = prev_wire {
                    let seg_w = if step_w > 0.0 { step_w } else { prev_w };
                    if prev_l == lidx {
                        let d = a.dist(p);
                        if d > 1e-4 {
                            entry.tracks.push((a, p, lidx));
                            entry.track_widths.push(seg_w);
                            entry.length += d;
                        }
                    } else {
                        // Implicit layer transition without an explicit "via" step: ensure a via exists
                        // at `a` (when new vias are allowed and no existing board via sits nearby).
                        if allow_new_vias {
                            let has_existing_via = entry.vias.iter().any(|(vp, _)| vp.dist(a) < 0.25)
                                || board.items.iter().any(|it| {
                                    it.kind == Kind::Via && it.net == net_name && {
                                        let (vx, vy, _, _) = shape_center_and_size(&it.shape);
                                        P(vx, vy).dist(a) < 0.25
                                    }
                                });
                            if !has_existing_via {
                                let span = default_via_span(board, prev_l, lidx, via_override, None);
                                entry.vias.push((a, span));
                            }
                        }
                        let d = a.dist(p);
                        if d > 1e-4 {
                            entry.tracks.push((a, p, lidx));
                            entry.track_widths.push(seg_w);
                            entry.length += d;
                        }
                    }
                }
                prev_wire = Some((p, lidx, step_w));
            } else if rty == "via" {
                let from_l = step["from_layer"].as_str().and_then(|l| tsci_to_kicad_layer_mapped(l, &board.layers, active_layers)).unwrap_or(0);
                let to_l = step["to_layer"].as_str().and_then(|l| tsci_to_kicad_layer_mapped(l, &board.layers, active_layers))
                    .unwrap_or_else(|| board.layers.len().saturating_sub(1));
                if allow_new_vias {
                    let diam = step["via_diameter"].as_f64();
                    let span = default_via_span(board, from_l, to_l, via_override, diam);
                    let has_existing_via = entry.vias.iter().any(|(vp, _)| vp.dist(p) < 0.25)
                        || board.items.iter().any(|it| {
                            it.kind == Kind::Via && it.net == net_name && {
                                let (vx, vy, _, _) = shape_center_and_size(&it.shape);
                                P(vx, vy).dist(p) < 0.25
                            }
                        });
                    if !has_existing_via {
                        entry.vias.push((p, span));
                    }
                }
                prev_wire = Some((p, to_l, 0.0));
            }
        }
    }

    nets.iter().map(|net| {
        match by_net.remove(net) {
            Some(r) if !r.tracks.is_empty() || !r.vias.is_empty() => (net.clone(), Ok(r)),
            _ => (net.clone(), Err((Routed::default(), "tscircuit autorouter produced no route for this net".into()))),
        }
    }).collect()
}

fn materialize_runner_script() -> Result<std::path::PathBuf, String> {
    let p = crate::plat::tmp::base().join("backplane-tscircuit-autoroute.mjs");
    if std::fs::read_to_string(&p).ok().as_deref() != Some(RUNNER_SCRIPT) {
        std::fs::write(&p, RUNNER_SCRIPT).map_err(|e| format!("failed to write tscircuit runner script: {e}"))?;
    }
    Ok(p)
}

/// Find an executable JS runtime (`bun` preferred, then `node`).
/// On Windows, explicitly resolves `.exe` binaries and checks `%USERPROFILE%\.bun\bin\bun.exe`
/// so we never pick up extensionless POSIX npm shims (e.g. `AppData\Roaming\npm\bun`) that
/// `CreateProcess` cannot launch.
fn find_js_runtime() -> Option<String> {
    #[cfg(windows)]
    {
        if let Some(p) = crate::mcpx::svc::which("bun.exe") {
            return Some(p.to_string_lossy().into_owned());
        }
        if let Ok(bun_inst) = std::env::var("BUN_INSTALL") {
            let bun = std::path::PathBuf::from(&bun_inst).join("bin").join("bun.exe");
            if bun.is_file() {
                return Some(bun.to_string_lossy().into_owned());
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            for bun in [
                std::path::PathBuf::from(&profile).join(".bun").join("bin").join("bun.exe"),
                std::path::PathBuf::from(&profile).join(".local").join("bin").join("bun.exe"),
            ] {
                if bun.is_file() {
                    return Some(bun.to_string_lossy().into_owned());
                }
            }
        }
        if let Some(p) = crate::mcpx::svc::which("node.exe") {
            return Some(p.to_string_lossy().into_owned());
        }
        let prog_node = std::path::PathBuf::from(r"C:\Program Files\nodejs\node.exe");
        if prog_node.is_file() {
            return Some(prog_node.to_string_lossy().into_owned());
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let local_node = std::path::PathBuf::from(&local).join("Programs").join("nodejs").join("node.exe");
            if local_node.is_file() {
                return Some(local_node.to_string_lossy().into_owned());
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        if let Some(p) = crate::mcpx::svc::which("bun") {
            return Some(p.to_string_lossy().into_owned());
        }
        if let Ok(bun_inst) = std::env::var("BUN_INSTALL") {
            let bun = std::path::PathBuf::from(&bun_inst).join("bin").join("bun");
            if bun.is_file() {
                return Some(bun.to_string_lossy().into_owned());
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            for bun in [
                std::path::PathBuf::from(&home).join(".bun").join("bin").join("bun"),
                std::path::PathBuf::from(&home).join(".local").join("bin").join("bun"),
            ] {
                if bun.is_file() {
                    return Some(bun.to_string_lossy().into_owned());
                }
            }
        }
        for p in ["/opt/homebrew/bin/bun", "/usr/local/bin/bun"] {
            if std::path::Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
        if let Some(p) = crate::mcpx::svc::which("node") {
            return Some(p.to_string_lossy().into_owned());
        }
        if let Ok(home) = std::env::var("HOME") {
            let local_node = std::path::PathBuf::from(&home).join(".local").join("bin").join("node");
            if local_node.is_file() {
                return Some(local_node.to_string_lossy().into_owned());
            }
        }
        for p in ["/opt/homebrew/bin/node", "/usr/local/bin/node", "/usr/bin/node"] {
            if std::path::Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
        None
    }
}

fn resolve_runner() -> Result<(String, Vec<String>), String> {
    if let Ok(custom) = std::env::var("BACKPLANE_TSCIRCUIT_RUNNER") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok((trimmed.to_string(), vec![]));
        }
    }
    let script = materialize_runner_script()?;
    let script_s = script.to_string_lossy().into_owned();
    if let Some(rt) = find_js_runtime() {
        return Ok((rt, vec![script_s]));
    }
    Err("tscircuit autorouter requires `bun` or `node` (or set BACKPLANE_TSCIRCUIT_RUNNER)".into())
}

/// Probe whether `@tscircuit/capacity-autorouter` (or `BACKPLANE_TSCIRCUIT_RUNNER`) is installed.
/// Positive results are cached for the hub's lifetime; negative results are NOT cached so
/// installing `bun` or `@tscircuit/capacity-autorouter` takes effect immediately without restart.
pub async fn probe_cached() -> Status {
    if cfg!(test) {
        return Status { installed: false, version: String::new(), runtime: String::new(), error: "unit test".into() };
    }
    {
        let guard = status_cache().lock().await;
        if let Some(st) = guard.as_ref() {
            return st.clone();
        }
    }
    let st = probe_now().await;
    if st.installed {
        let mut guard = status_cache().lock().await;
        *guard = Some(st.clone());
    }
    st
}

async fn probe_now() -> Status {
    let Ok((prog, mut args)) = resolve_runner() else {
        return Status { installed: false, version: String::new(), runtime: String::new(), error: "bun/node not found".into() };
    };
    if std::env::var("BACKPLANE_TSCIRCUIT_RUNNER").ok().filter(|s| !s.trim().is_empty()).is_some() {
        return Status { installed: true, version: "custom".into(), runtime: prog, error: String::new() };
    }
    args.push("--probe".into());
    let mut cmd = crate::proc::tokio_cmd(crate::proc::Kind::Agent, &prog);
    cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let Ok(mut child) = cmd.spawn() else {
        return Status { installed: false, version: String::new(), runtime: prog, error: "failed to spawn probe".into() };
    };
    let mut out_buf = Vec::new();
    let res = tokio::time::timeout(Duration::from_secs(5), async {
        if let Some(mut so) = child.stdout.take() { let _ = so.read_to_end(&mut out_buf).await; }
        crate::proc::wait(&mut child).await
    }).await;
    if res.is_err() { crate::proc::kill_wait(child, Duration::from_secs(1)).await; }
    let v: Value = serde_json::from_slice(&out_buf).unwrap_or(Value::Null);
    if v["installed"] == true {
        Status { installed: true, version: v["version"].as_str().unwrap_or("unknown").into(), runtime: prog, error: String::new() }
    } else {
        Status { installed: false, version: String::new(), runtime: prog, error: v["error"].as_str().unwrap_or("not installed").into() }
    }
}

pub async fn is_available() -> bool { probe_cached().await.installed }

/// Structured status block embedded in `kicad_ipc_status` so agents know without probing Bash.
pub async fn status_json(setting: &str) -> Value {
    let eff = if setting.is_empty() { "builtin" } else { setting };
    let st = probe_cached().await;
    let mut o = json!({
        "setting": eff,
        "tscircuit_installed": st.installed,
        "version": st.version,
        "runtime": st.runtime,
    });
    if !st.installed {
        o["install_hint"] = json!("Install once with `bun add -g @tscircuit/capacity-autorouter` (or `npm i -g @tscircuit/capacity-autorouter`), or set BACKPLANE_TSCIRCUIT_RUNNER.");
    }
    o
}

fn live_status_path() -> Option<std::path::PathBuf> {
    if cfg!(test) { return None; }
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from)?;
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
    Some(base.join("Backplane").join("hub").join("autorouter-live.json"))
}

struct LiveStatusGuard(Option<std::path::PathBuf>);
impl Drop for LiveStatusGuard {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn write_live_status(path: &Option<std::path::PathBuf>, payload: &Value) {
    let Some(p) = path else { return };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = p.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec(payload) {
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

/// Run the external tscircuit autorouter on `srj` over stdin/stdout JSON, streaming live progress.
pub async fn run_external(srj: &Value, timeout_secs: u64) -> Result<Value, String> {
    let (prog, args) = resolve_runner()?;
    let mut cmd = crate::proc::tokio_cmd(crate::proc::Kind::Agent, &prog);
    cmd.args(&args);
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let net_count = srj["connections"].as_array().map(|a| a.len()).unwrap_or(0);
    let solver_hint = srj["_solver"].as_str().unwrap_or("default").to_string();
    let status_path = live_status_path();
    let _guard = LiveStatusGuard(status_path.clone());
    let is_tune = srj["_mode"].as_str() == Some("length_match");
    let initial_solver = if is_tune {
        "LengthMatchingSolver"
    } else if solver_hint == "bga" {
        "AutoroutingPipelineSolver10_BgaFanout"
    } else {
        "AutoroutingPipelineSolver"
    };
    write_live_status(&status_path, &json!({
        "active": true,
        "engine": "tscircuit",
        "solver": initial_solver,
        "nets": net_count,
        "progress": Value::Null,
        "iterations": 0,
        "elapsed_ms": 0,
    }));

    let mut child = cmd.spawn().map_err(|e| format!("failed to start tscircuit autorouter (`{prog}`): {e}"))?;
    let payload = serde_json::to_vec(srj).map_err(|e| format!("serialize SimpleRouteJson: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&payload).await.map_err(|e| format!("write SimpleRouteJson to runner: {e}"))?;
        let _ = stdin.shutdown().await;
    }

    let mut stdout = child.stdout.take().ok_or("tscircuit runner stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("tscircuit runner stderr unavailable")?;
    let limit = Duration::from_secs(timeout_secs.clamp(5, 600));
    let fut = async {
        let mut out_buf = Vec::new();
        let err_fut = async {
            let mut lines = BufReader::new(stderr).lines();
            let mut acc = String::new();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                    if v.get("solver").is_some() || v.get("iterations").is_some() {
                        write_live_status(&status_path, &json!({
                            "active": true,
                            "engine": "tscircuit",
                            "solver": v["solver"].as_str().unwrap_or("AutoroutingPipelineSolver"),
                            "nets": net_count,
                            "progress": v["progress"],
                            "iterations": v["iterations"],
                            "elapsed_ms": v["elapsed_ms"],
                        }));
                    }
                }
                if acc.len() < 8192 {
                    acc.push_str(&line);
                    acc.push('\n');
                }
            }
            acc.into_bytes()
        };
        let (r1, err_buf) = tokio::join!(stdout.read_to_end(&mut out_buf), err_fut);
        let _ = r1;
        let status = crate::proc::wait(&mut child).await.map_err(|e| format!("tscircuit runner wait: {e}"))?;
        Ok::<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String>((status, out_buf, err_buf))
    };

    let (status, out_buf, err_buf) = match tokio::time::timeout(limit, fut).await {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => { crate::proc::kill_wait(child, Duration::from_secs(2)).await; return Err(e) }
        Err(_) => {
            crate::proc::kill_wait(child, Duration::from_secs(2)).await;
            return Err(format!("tscircuit autorouter timed out after {}s", limit.as_secs()));
        }
    };

    let out_str = String::from_utf8_lossy(&out_buf);
    let parsed: Value = serde_json::from_str(out_str.trim()).unwrap_or(Value::Null);
    if !status.success() || parsed["ok"] != true {
        let msg = parsed["error"].as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let err_s = String::from_utf8_lossy(&err_buf);
                format!("tscircuit autorouter failed (exit {:?}): {}", status.code(), err_s.trim())
            });
        return Err(msg);
    }
    Ok(parsed)
}

pub struct RouteOutcome {
    pub results: Vec<(String, Result<Routed, (Routed, String)>)>,
    pub elapsed_ms: u64,
    pub version: String,
    pub solver: String,
    pub outliers: Vec<Value>,
    pub relaxed_nets: Vec<Value>,
    pub power_rails_thickened: Vec<Value>,
    pub rules_applied: bool,
    pub hook_applied: bool,
}

/// Summary of custom `tscircuit` rules applied to a `SimpleRouteJson` before solving.
#[derive(Clone, Debug, Default)]
pub struct RuleReport {
    pub applied: bool,
    /// Effective clearance override per net (or `"*"` for a global clearance override).
    pub clearance_overrides: HashMap<String, f64>,
    /// Nets whose clearance was explicitly relaxed below their netclass clearance (always disclosed).
    pub relaxed_nets: Vec<Value>,
    /// Power/ground rails whose target routing width was automatically thickened above thin signal defaults.
    pub power_rails_thickened: Vec<Value>,
    pub hook_path: Option<String>,
    pub project_rules_path: Option<String>,
}

/// Classify whether a KiCad net name is a power or ground delivery rail that should default to
/// thicker copper (and trigger `PowerTraceExpansionSolver`) rather than thin signal trace widths.
/// Strips hierarchical `/` sheet prefixes and excludes control/status/sense signals (`_EN`, `_PG`, etc.).
pub fn is_power_rail_net(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name).trim();
    if base.is_empty() { return false; }
    let up = base.to_ascii_uppercase();
    // Reject control, enable, power-good, fault, sense, and clock/bus lines whose names contain a rail token.
    const EXCLUDE_SUFFIXES: &[&str] = &[
        "_EN", "_ENABLE", "_PG", "_PGOOD", "_GOOD", "_OK", "_FLT", "_FAULT",
        "_SENSE", "_SENS", "_MON", "_DET", "_STAT", "_STATUS", "_RST", "_RESET",
        "_SHDN", "_CTRL", "_FLAG", "_INT", "_ALERT", "_CLK", "_SCL", "_SDA", "_SW_EN",
    ];
    if EXCLUDE_SUFFIXES.iter().any(|s| up.ends_with(s)) {
        return false;
    }
    // Check voltage-encoded rail names: +3V3, 3V3, +3.3V, +5V, 5V0, +5V_RAW, -12V, P3V3, V3V3, V1V8, etc.
    let stripped = up.trim_start_matches(['+', '-']);
    let has_sign = up.starts_with('+') || up.starts_with('-');
    let first_tok = stripped.split(['_', ' ']).next().unwrap_or(stripped);
    let is_voltage_tok = |tok: &str| -> bool {
        let b = tok.as_bytes();
        if b.len() < 2 { return false; }
        // Forms like 3V3, 5V, 12V, 3.3V, 1V8, 24V, 5V0
        if b[0].is_ascii_digit() {
            let has_v = tok.contains('V');
            let valid = tok.bytes().all(|c| c.is_ascii_digit() || c == b'V' || c == b'.');
            return has_v && valid;
        }
        // Forms like P3V3, P5V, P12V, V3V3, V5V, V1V8, V12
        if (b[0] == b'P' || b[0] == b'V') && b.len() >= 3 && b[1].is_ascii_digit() {
            let rest = &tok[1..];
            return rest.contains('V') && rest.bytes().all(|c| c.is_ascii_digit() || c == b'V' || c == b'.');
        }
        false
    };
    if is_voltage_tok(first_tok) || (has_sign && first_tok.bytes().any(|c| c.is_ascii_digit())) {
        return true;
    }
    // Exact or stem-prefix matches for standard power & ground rails.
    const EXACT_OR_PREFIX: &[&str] = &[
        "GND", "AGND", "DGND", "PGND", "GNDA", "GNDD", "GNDPWR", "VSS", "AVSS", "DVSS",
        "VDD", "VDDA", "VDDD", "VDDIO", "VDDCORE", "VCC", "AVCC", "DVCC", "VCCIO",
        "VBUS", "VBAT", "VBATT", "VIN", "VOUT", "VSYS", "VREG", "VMAIN", "VRAW",
        "VSW", "VPWR", "PWR", "POWER", "COM", "NEG",
    ];
    EXACT_OR_PREFIX.iter().any(|stem| {
        first_tok == *stem
            || (first_tok.starts_with(stem) && first_tok[stem.len()..].chars().all(|c| c.is_ascii_digit() || c == 'V'))
    })
}

/// Locate a project-local `.backplane/<rel>` file starting from `board_path`'s folder
/// (and checking one parent folder when `.backplane.json` or `.backplane/` lives at the project root).
fn find_project_backplane_file(board_path: Option<&str>, rel: &str) -> Option<std::path::PathBuf> {
    let dir = board_path.and_then(|p| std::path::Path::new(p).parent())?;
    let direct = dir.join(".backplane").join(rel);
    if direct.is_file() {
        return Some(direct);
    }
    if let Some(parent) = dir.parent() {
        let up = parent.join(".backplane").join(rel);
        if up.is_file() {
            return Some(up);
        }
    }
    None
}

/// Load persisted per-project autorouter rules from `.backplane/tscircuit-rules.json` so board-specific
/// rules can be reused across revisions (Rev B -> Rev C) without re-specifying them on every turn.
pub fn load_project_rules(board_path: Option<&str>) -> Option<(std::path::PathBuf, Value)> {
    let p = find_project_backplane_file(board_path, "tscircuit-rules.json")?;
    let text = std::fs::read_to_string(&p).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    if val.is_object() {
        Some((p, val))
    } else {
        None
    }
}

/// Merge persisted project rules with inline `op["rules"]` overrides (inline takes precedence).
/// `net_rules` and `solver_options` are deep-merged; `keepouts` and `priority_nets` concatenate
/// with inline priority nets placed ahead of project defaults.
pub fn merge_rules(project: Option<&Value>, inline: Option<&Value>) -> Value {
    let mut out = match project.and_then(Value::as_object) {
        Some(m) => m.clone(),
        None => serde_json::Map::new(),
    };
    let Some(inl) = inline.and_then(Value::as_object) else {
        return Value::Object(out);
    };
    for (k, v) in inl {
        match k.as_str() {
            "net_rules" | "solver_options" | "power_rails" => {
                if let Some(im) = v.as_object() {
                    let entry = out.entry(k.clone()).or_insert_with(|| Value::Object(serde_json::Map::new()));
                    if let Some(om) = entry.as_object_mut() {
                        for (nk, nv) in im {
                            om.insert(nk.clone(), nv.clone());
                        }
                    } else {
                        *entry = v.clone();
                    }
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            "keepouts" => {
                let mut combined = out.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
                if let Some(ia) = v.as_array() {
                    combined.extend(ia.iter().cloned());
                }
                out.insert(k.clone(), Value::Array(combined));
            }
            "priority_nets" => {
                let mut combined: Vec<Value> = v.as_array().cloned().unwrap_or_default();
                if let Some(pa) = out.get(k).and_then(Value::as_array) {
                    for item in pa {
                        if !combined.contains(item) {
                            combined.push(item.clone());
                        }
                    }
                }
                out.insert(k.clone(), Value::Array(combined));
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// Resolve and validate an optional project-local rules/stage hook (`.mjs` / `.js` / `.ts`)
/// ensuring it remains strictly inside the board/project directory (no path traversal).
pub fn resolve_rules_hook(board_path: Option<&str>, rules: &Value) -> Result<Option<String>, String> {
    let explicit = rules.get("hook")
        .or_else(|| rules.get("rules_hook"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Some(board_dir) = board_path.and_then(|p| std::path::Path::new(p).parent()) else {
        if explicit.is_some() {
            return Err("tscircuit rules.hook requires a board path on disk".into());
        }
        return Ok(None);
    };
    let project_root = board_dir
        .parent()
        .filter(|p| p.join(".backplane.json").is_file() || p.join(".backplane").is_dir())
        .unwrap_or(board_dir);
    let root_canon = std::fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());

    if let Some(raw) = explicit {
        let cand = {
            let p = std::path::Path::new(raw);
            if p.is_absolute() { p.to_path_buf() } else { board_dir.join(p) }
        };
        if !cand.is_file() {
            return Err(format!("tscircuit rules hook not found: `{raw}`"));
        }
        let canon = std::fs::canonicalize(&cand)
            .map_err(|e| format!("failed to resolve tscircuit rules hook `{raw}`: {e}"))?;
        if !canon.starts_with(&root_canon) {
            return Err(format!("tscircuit rules hook `{raw}` must stay inside the project folder"));
        }
        return Ok(Some(canon.to_string_lossy().into_owned()));
    }

    if rules.get("use_project_hook").and_then(Value::as_bool) == Some(false) {
        return Ok(None);
    }
    if let Some(auto) = find_project_backplane_file(board_path, "routers/tscircuit-hook.mjs") {
        let canon = std::fs::canonicalize(&auto).unwrap_or(auto);
        if canon.starts_with(&root_canon) {
            return Ok(Some(canon.to_string_lossy().into_owned()));
        }
    }
    Ok(None)
}

/// Apply customizable `tscircuit` rules (clearances, keepouts, per-net overrides, priority ordering,
/// solver tuning knobs, and optional project rules hook) onto `srj` without requiring the agent to
/// write an autorouter from scratch.
pub fn apply_custom_rules_mapped(
    srj: &mut Value,
    board: &Board,
    rules: &Value,
    active_layers: &[usize],
    wof: &mut HashMap<String, f64>,
    board_path: Option<&str>,
) -> Result<RuleReport, String> {
    let mut report = RuleReport::default();
    let empty_map = serde_json::Map::new();
    let obj = rules.as_object().unwrap_or(&empty_map);

    let allow_below_min = obj.get("allow_below_board_min").and_then(Value::as_bool).unwrap_or(false);
    let clamp_clr = |c: f64| -> f64 {
        if !allow_below_min && board.min_clearance > 0.0 {
            c.max(board.min_clearance)
        } else {
            c.max(0.05)
        }
    };

    // 1. Global clearance & geometry overrides on SimpleRouteJson.
    if let Some(c) = obj.get("clearance").or_else(|| obj.get("default_obstacle_margin")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        let eff = clamp_clr(c);
        srj["defaultObstacleMargin"] = json!(eff);
        srj["minTraceToPadEdgeClearance"] = json!(eff);
        report.clearance_overrides.insert("*".into(), eff);
        report.applied = true;
    }
    if let Some(c) = obj.get("trace_to_pad_clearance").or_else(|| obj.get("minTraceToPadEdgeClearance")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        srj["minTraceToPadEdgeClearance"] = json!(clamp_clr(c));
        report.applied = true;
    }
    if let Some(c) = obj.get("trace_to_hole_clearance").or_else(|| obj.get("minTraceToHoleEdgeClearance")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        srj["minTraceToHoleEdgeClearance"] = json!(c.max(0.05));
        report.applied = true;
    }
    if let Some(c) = obj.get("board_edge_clearance").or_else(|| obj.get("minBoardEdgeClearance")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        srj["minBoardEdgeClearance"] = json!(c.max(0.05));
        report.applied = true;
    }
    if let Some(c) = obj.get("via_to_pad_clearance").or_else(|| obj.get("minViaEdgeToPadEdgeClearance")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        srj["minViaEdgeToPadEdgeClearance"] = json!(clamp_clr(c));
        report.applied = true;
    }
    if let Some(c) = obj.get("via_to_via_clearance").or_else(|| obj.get("minViaHoleEdgeToViaHoleEdgeClearance")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        srj["minViaHoleEdgeToViaHoleEdgeClearance"] = json!(c.max(0.05));
        report.applied = true;
    }
    if let Some(d) = obj.get("min_via_hole").or_else(|| obj.get("minViaHoleDiameter")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        srj["minViaHoleDiameter"] = json!(d);
        srj["min_via_hole_diameter"] = json!(d);
        report.applied = true;
    }
    if let Some(d) = obj.get("min_via_pad").or_else(|| obj.get("minViaPadDiameter")).and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        srj["minViaPadDiameter"] = json!(d);
        srj["min_via_pad_diameter"] = json!(d);
        srj["minViaDiameter"] = json!(d);
        report.applied = true;
    }
    if let Some(v) = obj.get("allow_via_in_pad").or_else(|| obj.get("allowViaInPad")).and_then(Value::as_bool) {
        srj["allowViaInPad"] = json!(v);
        report.applied = true;
    }
    if let Some(v) = obj.get("allow_blind_vias").or_else(|| obj.get("allowBlindAndBuriedVias")).and_then(Value::as_bool) {
        srj["allowBlindAndBuriedVias"] = json!(v);
        report.applied = true;
    }

    // 2. Extra guard / keepout areas injected as obstacles on requested (or all active) layers.
    if let Some(keepouts) = obj.get("keepouts").and_then(Value::as_array) {
        let all_active_names: Vec<String> = active_layers.iter().enumerate().map(|(pos, _)| {
            if pos == 0 { "top".into() }
            else if pos + 1 == active_layers.len() && active_layers.len() >= 2 { "bottom".into() }
            else { format!("inner{pos}") }
        }).collect();
        if let Some(obs) = srj.get_mut("obstacles").and_then(Value::as_array_mut) {
            for ko in keepouts {
                let geom = if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
                    ko.get("x0").and_then(Value::as_f64),
                    ko.get("y0").and_then(Value::as_f64),
                    ko.get("x1").and_then(Value::as_f64),
                    ko.get("y1").and_then(Value::as_f64),
                ) {
                    Some(((x0 + x1) * 0.5, (y0 + y1) * 0.5, (x1 - x0).abs(), (y1 - y0).abs()))
                } else if let (Some(c), Some(w), Some(h)) = (
                    ko.get("center").and_then(Value::as_array).filter(|a| a.len() == 2),
                    ko.get("width").and_then(Value::as_f64),
                    ko.get("height").and_then(Value::as_f64),
                ) {
                    c[0].as_f64().zip(c[1].as_f64()).map(|(cx, cy)| (cx, cy, w.abs(), h.abs()))
                } else {
                    None
                };
                let Some((cx, cy, w, h)) = geom else { continue };
                if w < 0.05 || h < 0.05 { continue; }
                let ls: Vec<String> = match ko.get("layers").and_then(Value::as_array) {
                    Some(arr) if !arr.is_empty() => arr.iter().filter_map(Value::as_str)
                        .map(|l| active_kicad_name_to_tsci(l, &board.layers, active_layers))
                        .collect(),
                    _ => all_active_names.clone(),
                };
                if ls.is_empty() { continue; }
                obs.push(json!({
                    "type": "rect",
                    "layers": ls,
                    "center": { "x": cx, "y": cy },
                    "width": w,
                    "height": h,
                    "connectedTo": [],
                }));
                report.applied = true;
            }
        }
    }

    // 3. Per-net rule overrides (`net_rules: { "<glob>": { width?, clearance?, priority? } }`).
    let mut explicit_priority: HashMap<String, i64> = HashMap::new();
    let mut explicit_net_widths: std::collections::HashSet<String> = std::collections::HashSet::new();
    let conn_names: Vec<String> = srj.get("connections").and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|c| c.get("name").and_then(Value::as_str).map(str::to_string)).collect())
        .unwrap_or_default();

    if let Some(nr) = obj.get("net_rules").and_then(Value::as_object) {
        for (pat, spec) in nr {
            let Some(so) = spec.as_object() else { continue };
            for net in &conn_names {
                if !super::kedit::net_match(pat, net) { continue; }
                if let Some(w) = so.get("width").and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
                    wof.insert(net.clone(), w);
                    explicit_net_widths.insert(net.clone());
                    if let Some(conns) = srj.get_mut("connections").and_then(Value::as_array_mut) {
                        for c in conns.iter_mut() {
                            if c.get("name").and_then(Value::as_str) == Some(net.as_str()) {
                                c["nominalTraceWidth"] = json!(w);
                            }
                        }
                    }
                    report.applied = true;
                }
                if let Some(clr) = so.get("clearance").and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
                    let eff = clamp_clr(clr);
                    let orig = board.clearance.get(net).copied().unwrap_or(board.min_clearance);
                    report.clearance_overrides.insert(net.clone(), eff);
                    if orig > 0.0 && eff + 1e-6 < orig {
                        report.relaxed_nets.push(json!({
                            "net": net,
                            "from_mm": (orig * 1000.0).round() / 1000.0,
                            "to_mm": (eff * 1000.0).round() / 1000.0,
                        }));
                    }
                    report.applied = true;
                }
                if let Some(pr) = so.get("priority").and_then(Value::as_i64) {
                    explicit_priority.insert(net.clone(), pr);
                    report.applied = true;
                }
            }
        }
    }

    // Track global clearance relaxation disclosure too (when `rules.clearance` is below netclass clearances).
    if let Some(&global_clr) = report.clearance_overrides.get("*") {
        for net in &conn_names {
            if report.clearance_overrides.contains_key(net) { continue; }
            let orig = board.clearance.get(net).copied().unwrap_or(board.min_clearance);
            if orig > 0.0 && global_clr + 1e-6 < orig {
                report.relaxed_nets.push(json!({
                    "net": net,
                    "from_mm": (orig * 1000.0).round() / 1000.0,
                    "to_mm": (global_clr * 1000.0).round() / 1000.0,
                }));
            }
        }
    }

    // Keep `srj["minTraceWidth"]` <= smallest overridden width so tscircuit honors narrower per-net rules
    // (and so PowerTraceExpansionSolver can neck down into tight pads while widening open power runs).
    if let Some(min_w) = wof.values().copied().filter(|w| w.is_finite() && *w > 0.0).reduce(f64::min) {
        let cur = srj.get("minTraceWidth").and_then(Value::as_f64).unwrap_or(min_w);
        if min_w < cur {
            srj["minTraceWidth"] = json!(min_w);
        }
    }

    // 3b. Power rail default thickening & `PowerTraceExpansionSolver` wiring:
    // Automatically ensures power/ground rails default to wider copper (>= 0.40 mm or 2x signal width)
    // and activates Pipeline 9's PowerTraceExpansionSolver (neck-down at pads, wide in open corridors)
    // unless disabled via `rules.power_rails.auto_thicken: false`.
    let pr_obj = obj.get("power_rails").and_then(Value::as_object);
    let auto_thicken = pr_obj.and_then(|m| m.get("auto_thicken")).and_then(Value::as_bool).unwrap_or(true);
    let min_sig_w = srj.get("minTraceWidth").and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()).unwrap_or(0.15);
    let default_pwr_w = pr_obj
        .and_then(|m| m.get("default_width"))
        .and_then(Value::as_f64)
        .filter(|v| *v > 0.0 && v.is_finite())
        .unwrap_or_else(|| (min_sig_w * 2.0).max(0.40));
    let extra_pwr_pats: Vec<String> = pr_obj
        .and_then(|m| m.get("nets"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let explicit_pwr_widths = pr_obj.and_then(|m| m.get("widths")).and_then(Value::as_object);

    let mut expanded_power_nets: Vec<String> = Vec::new();
    for net in &conn_names {
        let matched_width = explicit_pwr_widths.and_then(|wm| {
            wm.iter().find_map(|(pat, v)| {
                if super::kedit::net_match(pat, net) {
                    v.as_f64().filter(|x| x.is_finite() && *x > 0.0)
                } else {
                    None
                }
            })
        });
        let matched_extra = extra_pwr_pats.iter().any(|p| super::kedit::net_match(p, net));
        let is_pwr = matched_width.is_some() || matched_extra || (auto_thicken && is_power_rail_net(net));
        if !is_pwr { continue; }
        let target_w = matched_width.unwrap_or(default_pwr_w);
        let cur_w = wof.get(net).copied().unwrap_or(min_sig_w);
        // Respect explicit `net_rules` width overrides; otherwise thicken rails that are below target_w.
        if !explicit_net_widths.contains(net) && cur_w + 1e-6 < target_w {
            wof.insert(net.clone(), target_w);
            if let Some(conns) = srj.get_mut("connections").and_then(Value::as_array_mut) {
                for c in conns.iter_mut() {
                    if c.get("name").and_then(Value::as_str) == Some(net.as_str()) {
                        c["nominalTraceWidth"] = json!(target_w);
                    }
                }
            }
            report.power_rails_thickened.push(json!({
                "net": net,
                "from_mm": (cur_w * 1000.0).round() / 1000.0,
                "to_mm": (target_w * 1000.0).round() / 1000.0,
            }));
            report.applied = true;
        }
        expanded_power_nets.push(net.clone());
    }

    // 4. Priority ordering (`priority_nets` globs + `net_rules.*.priority`): critical/failed nets first.
    let priority_pats: Vec<String> = obj.get("priority_nets").and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    if !priority_pats.is_empty() || !explicit_priority.is_empty() {
        if let Some(conns) = srj.get_mut("connections").and_then(Value::as_array_mut) {
            let mut indexed: Vec<(usize, i64, usize, Value)> = conns.drain(..).enumerate().map(|(orig_i, c)| {
                let name = c.get("name").and_then(Value::as_str).unwrap_or("");
                let list_rank = priority_pats.iter().position(|p| super::kedit::net_match(p, name))
                    .map(|idx| idx as i64)
                    .unwrap_or(i64::MAX / 2);
                let num_rank = explicit_priority.get(name).copied().unwrap_or(i64::MAX / 2);
                let bucket = if list_rank < i64::MAX / 2 || num_rank < i64::MAX / 2 { 0usize } else { 1usize };
                let rank = num_rank.min(list_rank);
                (bucket, rank, orig_i, c)
            }).collect();
            indexed.sort_by_key(|(bucket, rank, orig_i, _)| (*bucket, *rank, *orig_i));
            for (_, _, _, c) in indexed {
                conns.push(c);
            }
            report.applied = true;
        }
    }

    // 5. Solver tuning options (`solver_options` + top-level `effort`) forwarded to `new SolverClass(srj, opts)`.
    let mut s_opts = serde_json::Map::new();
    fn take_f64(dst: &mut serde_json::Map<String, Value>, src: &serde_json::Map<String, Value>, snake: &str, camel: &str) {
        if let Some(v) = src.get(snake).or_else(|| src.get(camel)).and_then(Value::as_f64).filter(|x| x.is_finite() && *x > 0.0) {
            dst.insert(camel.into(), json!(v));
        }
    }
    if let Some(so) = obj.get("solver_options").and_then(Value::as_object) {
        take_f64(&mut s_opts, so, "effort", "effort");
        take_f64(&mut s_opts, so, "capacity_depth", "capacityDepth");
        take_f64(&mut s_opts, so, "target_min_capacity", "targetMinCapacity");
        take_f64(&mut s_opts, so, "max_node_dimension", "maxNodeDimension");
        take_f64(&mut s_opts, so, "max_node_ratio", "maxNodeRatio");
        take_f64(&mut s_opts, so, "min_node_area", "minNodeArea");
    }
    if !s_opts.contains_key("effort") {
        take_f64(&mut s_opts, obj, "effort", "effort");
    }
    let expand_val = pr_obj.and_then(|m| m.get("expand"));
    let expand_enabled = expand_val.and_then(Value::as_bool).unwrap_or(true);
    if expand_enabled && !expanded_power_nets.is_empty() {
        let mut pte = serde_json::Map::new();
        pte.insert("onlyConnectionNames".into(), json!(expanded_power_nets));
        pte.insert("widenInPlaceAtSearchLimit".into(), json!(true));
        pte.insert("allowNewVias".into(), json!(false));
        if let Some(eo) = expand_val.and_then(Value::as_object) {
            if let Some(v) = eo.get("allow_new_vias").or_else(|| eo.get("allowNewVias")).and_then(Value::as_bool) {
                pte.insert("allowNewVias".into(), json!(v));
            }
            if let Some(v) = eo.get("widen_in_place_at_search_limit").or_else(|| eo.get("widenInPlaceAtSearchLimit")).and_then(Value::as_bool) {
                pte.insert("widenInPlaceAtSearchLimit".into(), json!(v));
            }
        }
        s_opts.insert("powerTraceExpansion".into(), Value::Object(pte));
    }
    if !s_opts.is_empty() {
        srj["_solver_options"] = Value::Object(s_opts);
        report.applied = true;
    }

    // 6. Optional project-local rules/stage hook (`.backplane/routers/tscircuit-hook.mjs` or `rules.hook`).
    if let Some(hp) = resolve_rules_hook(board_path, rules)? {
        srj["_rules_hook"] = json!(hp);
        report.hook_path = Some(hp);
        report.applied = true;
    }

    Ok(report)
}

/// Check that a routed net's tracks and vias don't short or violate copper clearance against
/// pads/tracks/vias/holes belonging to other nets on `board`.
fn check_routed_clearance(board: &Board, net: &str, r: &Routed, width: f64) -> Result<(), String> {
    check_routed_clearance_with_override(board, net, r, width, None, None)
}

/// Same as `check_routed_clearance`, with tune-mode awareness:
/// - Skips unchanged segments that lie directly along `net`'s own existing pre-tune tracks
///   (preserving existing DRC-clean dogbone leads without false-rejecting the whole net).
/// - Skips old pre-tune `Kind::Track` items of other nets in `replaced_batch` that are being
///   replaced simultaneously (already mutually validated by `LengthMatchingSolver`).
fn check_routed_clearance_opts(
    board: &Board,
    net: &str,
    r: &Routed,
    width: f64,
    replaced_batch: Option<&std::collections::HashSet<&str>>,
) -> Result<(), String> {
    check_routed_clearance_with_override(board, net, r, width, replaced_batch, None)
}

fn check_routed_clearance_with_override(
    board: &Board,
    net: &str,
    r: &Routed,
    width: f64,
    replaced_batch: Option<&std::collections::HashSet<&str>>,
    clearance_override: Option<f64>,
) -> Result<(), String> {
    let min_clr = clearance_override
        .unwrap_or_else(|| board.clearance.get(net).copied().unwrap_or(board.min_clearance))
        .max(0.0);
    let orig_own_tracks: Vec<(P, P, u64)> = if replaced_batch.is_some() {
        board.items.iter().filter_map(|it| {
            if it.kind == Kind::Track && it.net == net {
                if let Shape::Capsule(a, b, _) = it.shape {
                    return Some((a, b, it.layers));
                }
            }
            None
        }).collect()
    } else {
        vec![]
    };
    let on_orig_track = |a: P, b: P, mask: u64| -> bool {
        orig_own_tracks.iter().any(|&(oa, ob, om)| {
            (om & mask) != 0
                && super::kroute::seg_dist(a, oa, ob) <= 0.01
                && super::kroute::seg_dist(b, oa, ob) <= 0.01
        })
    };
    for (idx, (a, b, layer)) in r.tracks.iter().enumerate() {
        let seg_w = r.track_widths.get(idx).copied().filter(|w| w.is_finite() && *w > 0.0).unwrap_or(width);
        // Allow a tiny 0.02 mm tolerance for solver grid rounding; reject real shorts/clearance violations.
        let req_track = (seg_w * 0.5 + min_clr - 0.02).max(0.0);
        let mask = 1u64 << (*layer).min(63);
        if !orig_own_tracks.is_empty() && on_orig_track(*a, *b, mask) {
            continue;
        }
        let len = a.dist(*b);
        let steps = ((len / (seg_w.max(0.15) * 0.5)).ceil() as usize).clamp(1, 128);
        for it in &board.items {
            if it.kind == Kind::Edge || it.net == net || (it.layers & mask) == 0 { continue }
            if matches!(it.kind, Kind::KeepVias) { continue }
            if it.kind == Kind::Track {
                if let Some(batch) = replaced_batch {
                    if batch.contains(it.net.as_str()) { continue }
                }
            }
            // Quick AABB reject
            let (x0, y0, x1, y1) = it.shape.bbox();
            let tmin_x = a.0.min(b.0) - req_track;
            let tmax_x = a.0.max(b.0) + req_track;
            let tmin_y = a.1.min(b.1) - req_track;
            let tmax_y = a.1.max(b.1) + req_track;
            if tmax_x < x0 || tmin_x > x1 || tmax_y < y0 || tmin_y > y1 { continue }
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let p = P(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let d = it.shape.dist(p);
                if d < req_track {
                    let other = if it.net.is_empty() { format!("{:?}", it.kind) } else { it.net.clone() };
                    return Err(format!("tscircuit track violated clearance against `{other}` ({:.3} mm < {:.3} mm)", d, req_track));
                }
            }
        }
    }
    for (vp, span) in &r.vias {
        let req_via = (span.size * 0.5 + min_clr - 0.02).max(0.0);
        let mut mask = 0u64;
        for l in span.from..=span.to.min(63) { mask |= 1u64 << l; }
        for it in &board.items {
            if it.kind == Kind::Edge || it.net == net || (it.layers & mask) == 0 { continue }
            if matches!(it.kind, Kind::KeepTracks) { continue }
            if it.kind == Kind::Track {
                if let Some(batch) = replaced_batch {
                    if batch.contains(it.net.as_str()) { continue }
                }
            }
            let d = it.shape.dist(*vp);
            if d < req_via {
                let other = if it.net.is_empty() { format!("{:?}", it.kind) } else { it.net.clone() };
                return Err(format!("tscircuit via violated clearance against `{other}` ({:.3} mm < {:.3} mm)", d, req_via));
            }
        }
    }
    Ok(())
}

/// Apply optional high-speed routing constraints (`differential_pairs` and `buses` with `max_skew`)
/// from a `kicad_edit` `route` op onto `SimpleRouteJson` so `AutoroutingPipelineSolver`'s built-in
/// `LengthMatchingPostProcessingSolver` generates DRC-clean accordion/serpentine meanders natively.
pub fn apply_high_speed_constraints(srj: &mut Value, board: &Board, op: &Value) {
    let full: Vec<usize> = (0..board.layers.len()).collect();
    apply_high_speed_constraints_mapped(srj, board, op, &full);
}

pub fn apply_high_speed_constraints_mapped(srj: &mut Value, board: &Board, op: &Value, active_layers: &[usize]) {
    let map_layer = |name: &str| -> String { active_kicad_name_to_tsci(name, &board.layers, active_layers) };

    // 1. Differential pairs: [{ nets: [p, n], tolerance: 0.15, gap?: 0.15, max_uncoupled?: 2.0 }]
    let raw_pairs = op.get("differential_pairs")
        .or_else(|| op.get("differentialPairs"))
        .and_then(Value::as_array);
    if let Some(pairs) = raw_pairs {
        let mut out_pairs = Vec::new();
        for p in pairs {
            let names = p.get("nets")
                .or_else(|| p.get("connectionNames"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>())
                .unwrap_or_default();
            if names.len() != 2 { continue; }
            let tol = p.get("tolerance")
                .or_else(|| p.get("lengthTolerance"))
                .and_then(Value::as_f64)
                .unwrap_or(0.15)
                .max(0.01);
            let mut dp = json!({
                "connectionNames": [names[0], names[1]],
                "lengthTolerance": tol,
            });
            if let Some(gap) = p.get("gap").or_else(|| p.get("traceGap")).and_then(Value::as_f64).filter(|&g| g > 0.0) {
                dp["traceGap"] = json!(gap);
            }
            if let Some(mu) = p.get("max_uncoupled").or_else(|| p.get("maxUncoupledLength")).and_then(Value::as_f64).filter(|&v| v > 0.0) {
                dp["maxUncoupledLength"] = json!(mu);
            }
            out_pairs.push(dp);
        }
        if !out_pairs.is_empty() {
            srj["differentialPairs"] = Value::Array(out_pairs);
        }
    }

    // 2. Buses: [{ id: "lane0", nets: [...], max_skew?: 0.5, width?: 0.12, layers?: [...], preferred_layer?: "In2.Cu" }]
    let raw_buses = op.get("buses").and_then(Value::as_array);
    if let Some(buses) = raw_buses {
        let mut out_buses = Vec::new();
        let mut net_to_bus: HashMap<String, String> = HashMap::new();
        for (idx, b) in buses.iter().enumerate() {
            let names: Vec<String> = b.get("nets")
                .or_else(|| b.get("connectionNames"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            if names.len() < 2 { continue; }
            let bus_id = b.get("id")
                .or_else(|| b.get("busId"))
                .or_else(|| b.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("bus_{idx}"));
            for n in &names {
                net_to_bus.insert(n.clone(), bus_id.clone());
            }
            let mut bus = json!({
                "busId": bus_id,
                "name": b.get("name").and_then(Value::as_str).unwrap_or(&bus_id),
                "connectionNames": names,
            });
            if let Some(skew) = b.get("max_skew").or_else(|| b.get("maxLengthSkew")).and_then(Value::as_f64).filter(|&v| v > 0.0) {
                bus["maxLengthSkew"] = json!(skew);
            }
            if let Some(w) = b.get("width").or_else(|| b.get("traceWidth")).and_then(Value::as_f64).filter(|&v| v > 0.0) {
                bus["traceWidth"] = json!(w);
            }
            if let Some(ls) = b.get("layers").or_else(|| b.get("allowedLayers")).and_then(Value::as_array) {
                let mapped: Vec<String> = ls.iter().filter_map(Value::as_str).map(map_layer).collect();
                if !mapped.is_empty() { bus["allowedLayers"] = json!(mapped); }
            }
            if let Some(pl) = b.get("preferred_layer").or_else(|| b.get("preferredLayer")).and_then(Value::as_str) {
                bus["preferredLayer"] = json!(map_layer(pl));
            }
            if let Some(pls) = b.get("preferred_layers").or_else(|| b.get("preferredLayers")).and_then(Value::as_array) {
                let mapped: Vec<String> = pls.iter().filter_map(Value::as_str).map(map_layer).collect();
                if !mapped.is_empty() { bus["preferredLayers"] = json!(mapped); }
            }
            out_buses.push(bus);
        }
        if !out_buses.is_empty() {
            if let Some(conns) = srj.get_mut("connections").and_then(Value::as_array_mut) {
                for c in conns.iter_mut() {
                    if let Some(name) = c.get("name").and_then(Value::as_str) {
                        if let Some(bid) = net_to_bus.get(name) {
                            c["busId"] = json!(bid);
                        }
                    }
                }
            }
            srj["buses"] = Value::Array(out_buses);
        }
    }

    // 3. Ordered fly-by / daisy-chain routing:
    //    `flyby: { "/DDR_A0": ["U1", "U2", "U7", "R7"] }` or `order: ["U1", "U2", "U7", "R7"]`.
    //    Maps component refs to connection `pointId`s and sets `connection.path` so tscircuit's
    //    NetToPointPairsSolver routes hops in exact written order (zero-weight MST edges).
    let flyby_map = op.get("flyby").and_then(Value::as_object);
    let global_order = op.get("order")
        .or_else(|| op.get("flyby_order"))
        .and_then(Value::as_array);
    if flyby_map.is_some() || global_order.is_some() {
        if let Some(conns) = srj.get_mut("connections").and_then(Value::as_array_mut) {
            for c in conns.iter_mut() {
                let name = c.get("name").and_then(Value::as_str).unwrap_or("");
                let order_arr = flyby_map
                    .and_then(|m| m.get(name))
                    .and_then(Value::as_array)
                    .or(global_order);
                let Some(order_arr) = order_arr else { continue };
                let pts = c.get("pointsToConnect").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut ordered_ids: Vec<String> = Vec::new();
                for ref_v in order_arr {
                    let Some(rname) = ref_v.as_str() else { continue };
                    let prefix = format!("{rname}.");
                    if let Some(pid) = pts.iter().filter_map(|p| p.get("pointId").and_then(Value::as_str)).find(|pid| {
                        (*pid == rname || pid.starts_with(&prefix)) && !ordered_ids.iter().any(|x| x == pid)
                    }) {
                        ordered_ids.push(pid.to_string());
                    }
                }
                if ordered_ids.len() >= 2 {
                    c["path"] = json!(ordered_ids);
                }
            }
        }
    }
}

/// Parse cumulative copper-layer Z coordinates (in mm, F.Cu center = 0.0) from a KiCad PCB
/// `(stackup ...)` block so standalone length tuning accounts for real vertical via-barrel lengths.
/// Falls back cleanly to uniform spacing across 1.6 mm if `(stackup ...)` is unavailable.
pub fn parse_stackup_layer_z_mm(pcb_text: Option<&str>, board_layers: &[String]) -> Vec<f64> {
    let n = board_layers.len();
    if n <= 1 { return vec![0.0; n]; }
    if let Some(text) = pcb_text {
        if let Some(start) = text.find("(stackup") {
            // Scan balanced parens for the (stackup ...) block.
            let bytes = text.as_bytes();
            let mut depth = 0i32;
            let mut end = start;
            for (idx, &b) in bytes[start..].iter().enumerate() {
                if b == b'(' { depth += 1; }
                else if b == b')' {
                    depth -= 1;
                    if depth == 0 { end = start + idx + 1; break; }
                }
            }
            if end > start {
                let block = &text[start..end];
                let mut z_by_name: HashMap<String, f64> = HashMap::new();
                let mut cursor = 0usize;
                let mut running_z = 0.0f64;
                let mut seen_first_copper = false;
                while let Some(rel) = block[cursor..].find("(layer ") {
                    let ls = cursor + rel;
                    let mut d = 0i32;
                    let mut le = ls;
                    for (idx, &b) in block.as_bytes()[ls..].iter().enumerate() {
                        if b == b'(' { d += 1; }
                        else if b == b')' {
                            d -= 1;
                            if d == 0 { le = ls + idx + 1; break; }
                        }
                    }
                    if le <= ls { break; }
                    let lblk = &block[ls..le];
                    cursor = le;
                    // Extract quoted layer name: `(layer "F.Cu"`
                    let name = lblk.split('"').nth(1).unwrap_or("");
                    let is_copper = lblk.contains("(type \"copper\")") || board_layers.iter().any(|l| l == name);
                    let is_dielectric = lblk.contains("(type \"core\")") || lblk.contains("(type \"prepreg\")") || name.starts_with("dielectric");
                    // Extract sum of `(thickness <num>)` tokens in this layer entry (handles multi-sublayer prepreg).
                    let mut thick = 0.0f64;
                    let mut tc = 0usize;
                    while let Some(tr) = lblk[tc..].find("(thickness ") {
                        let ts = tc + tr + "(thickness ".len();
                        let val_s: String = lblk[ts..].chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
                        if let Ok(v) = val_s.parse::<f64>() {
                            if v > 0.0 && v.is_finite() { thick += v; }
                        }
                        tc = ts;
                    }
                    if is_copper {
                        if !seen_first_copper {
                            seen_first_copper = true;
                            running_z = 0.0;
                            z_by_name.insert(name.to_string(), 0.0);
                            running_z += thick * 0.5;
                        } else {
                            let center = running_z + thick * 0.5;
                            z_by_name.insert(name.to_string(), center);
                            running_z += thick;
                        }
                    } else if is_dielectric && seen_first_copper {
                        running_z += thick;
                    }
                }
                if z_by_name.len() >= 2 {
                    let mut out = Vec::with_capacity(n);
                    let max_z = z_by_name.values().copied().fold(1.6f64, f64::max);
                    for (i, lname) in board_layers.iter().enumerate() {
                        let z = z_by_name.get(lname).copied()
                            .unwrap_or_else(|| (i as f64) * max_z / ((n - 1) as f64));
                        out.push(z);
                    }
                    return out;
                }
            }
        }
    }
    let total = 1.6f64;
    (0..n).map(|i| (i as f64) * total / ((n - 1) as f64)).collect()
}

/// Check pairwise track-to-track clearance between two tuned `Routed` nets on the same layer.
fn check_pair_tracks_clearance(
    net_a: &str,
    a: &Routed,
    w_a: f64,
    net_b: &str,
    b: &Routed,
    w_b: f64,
    min_clr: f64,
) -> Result<(), String> {
    let req = ((w_a + w_b) * 0.5 + min_clr - 0.02).max(0.0);
    for &(a0, a1, la) in &a.tracks {
        let amin_x = a0.0.min(a1.0) - req;
        let amax_x = a0.0.max(a1.0) + req;
        let amin_y = a0.1.min(a1.1) - req;
        let amax_y = a0.1.max(a1.1) + req;
        for &(b0, b1, lb) in &b.tracks {
            if la != lb { continue }
            if b0.0.max(b1.0) < amin_x || b0.0.min(b1.0) > amax_x
                || b0.1.max(b1.1) < amin_y || b0.1.min(b1.1) > amax_y
            {
                continue;
            }
            let d = seg_seg_dist(a0, a1, b0, b1);
            if d < req {
                return Err(format!(
                    "tscircuit tuned track `{net_a}` violated clearance against tuned `{net_b}` ({:.3} mm < {:.3} mm)",
                    d, req
                ));
            }
        }
    }
    Ok(())
}

fn seg_seg_dist(a0: P, a1: P, b0: P, b1: P) -> f64 {
    // Check intersection first, then endpoint-to-segment distances.
    let cross = |o: P, u: P, v: P| (u.0 - o.0) * (v.1 - o.1) - (u.1 - o.1) * (v.0 - o.0);
    let d1 = cross(b0, b1, a0);
    let d2 = cross(b0, b1, a1);
    let d3 = cross(a0, a1, b0);
    let d4 = cross(a0, a1, b1);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return 0.0;
    }
    super::kroute::seg_dist(a0, b0, b1)
        .min(super::kroute::seg_dist(a1, b0, b1))
        .min(super::kroute::seg_dist(b0, a0, a1))
        .min(super::kroute::seg_dist(b1, a0, a1))
}

/// Stitch a net's existing KiCad tracks into an ordered polyline (`[{x, y, z}]`) for standalone
/// `@tscircuit/length-matching-solver` (`mode: "tune"`).
/// Walks all connected components via explicit via-center nodes so dogbone stubs are preserved,
/// layer transitions sit at exact existing via centers, and Z-axis via-barrel length is accumulated.
fn stitch_net_hd_route(board: &Board, net: &str, width: f64, via_diam: f64) -> Option<Value> {
    let full: Vec<usize> = (0..board.layers.len()).collect();
    let zs = parse_stackup_layer_z_mm(None, &board.layers);
    stitch_net_hd_route_mapped(board, net, width, via_diam, &full, &zs)
}

fn stitch_net_hd_route_mapped(
    board: &Board,
    net: &str,
    width: f64,
    via_diam: f64,
    active_layers: &[usize],
    layer_z_mm: &[f64],
) -> Option<Value> {
    // Collect (a, b, compacted_z) for all Track capsules on `net`.
    let mut segs: Vec<(P, P, usize)> = Vec::new();
    for it in &board.items {
        if it.kind != Kind::Track || it.net != net { continue }
        if let Shape::Capsule(a, b, _) = it.shape {
            let lidx = it.layers.trailing_zeros() as usize;
            if lidx < board.layers.len() && a.dist(b) > 1e-4 {
                if let Some(z) = active_layers.iter().position(|&al| al == lidx) {
                    segs.push((a, b, z));
                }
            }
        }
    }
    if segs.is_empty() { return None; }

    // Build an undirected graph over quantized (x, y, z) vertices plus explicit via-center bridges.
    let quant = |p: P| -> (i64, i64) { ((p.0 * 100.0).round() as i64, (p.1 * 100.0).round() as i64) };
    let mut nodes: Vec<(P, usize)> = Vec::new();
    let mut node_id: HashMap<(i64, i64, usize), usize> = HashMap::new();
    let mut adj: Vec<Vec<(usize, f64)>> = Vec::new();

    let get_node = |p: P, z: usize, nodes: &mut Vec<(P, usize)>, node_id: &mut HashMap<(i64, i64, usize), usize>, adj: &mut Vec<Vec<(usize, f64)>>| -> usize {
        let (qx, qy) = quant(p);
        if let Some(&id) = node_id.get(&(qx, qy, z)) {
            return id;
        }
        let id = nodes.len();
        nodes.push((p, z));
        node_id.insert((qx, qy, z), id);
        adj.push(Vec::new());
        id
    };

    for &(a, b, z) in &segs {
        let u = get_node(a, z, &mut nodes, &mut node_id, &mut adj);
        let v = get_node(b, z, &mut nodes, &mut node_id, &mut adj);
        if u != v {
            let d = a.dist(b);
            adj[u].push((v, d));
            adj[v].push((u, d));
        }
    }
    // Bridge tracks across layers ONLY where a real Via or through-hole (non-SMD) Pad of `net`
    // exists. Never create phantom vertical bridges just because an inner-layer track happens to
    // pass directly underneath an SMD pad or another layer's track (which would bypass dogbones).
    for it in &board.items {
        let is_vertical_conn = (it.kind == Kind::Via || (it.kind == Kind::Pad && !it.smd)) && it.net == net;
        if !is_vertical_conn { continue }
        let (vx, vy, vw, vh) = shape_center_and_size(&it.shape);
        let vp = P(vx, vy);
        let vr = (vw.max(vh) * 0.5).clamp(0.15, 0.30);
        let mut by_z: HashMap<usize, Vec<usize>> = HashMap::new();
        for (idx, &(p, z)) in nodes.iter().enumerate() {
            if p.dist(vp) <= vr {
                by_z.entry(z).or_default().push(idx);
            }
        }
        if by_z.len() > 1 {
            let zs: Vec<usize> = by_z.keys().copied().collect();
            let mut center_ids: Vec<usize> = Vec::new();
            for z in zs {
                let cid = get_node(vp, z, &mut nodes, &mut node_id, &mut adj);
                if let Some(us) = by_z.get(&z) {
                    for &u in us {
                        if u != cid && !adj[u].iter().any(|&(x, _)| x == cid) {
                            let d = nodes[u].0.dist(vp);
                            adj[u].push((cid, d));
                            adj[cid].push((u, d));
                        }
                    }
                }
                center_ids.push(cid);
            }
            for i in 0..center_ids.len() {
                for j in (i + 1)..center_ids.len() {
                    let u = center_ids[i];
                    let v = center_ids[j];
                    if !adj[u].iter().any(|&(x, _)| x == v) {
                        adj[u].push((v, 0.0));
                        adj[v].push((u, 0.0));
                    }
                }
            }
        }
    }

    // Two-pass DFS diameter on each connected component to pick the longest simple path.
    let farthest = |start: usize, visited_global: &mut [bool]| -> (usize, f64, Vec<Option<usize>>) {
        let n = nodes.len();
        let mut seen = vec![false; n];
        let mut dist = vec![0.0f64; n];
        let mut parent = vec![None; n];
        let mut stack = vec![start];
        seen[start] = true;
        visited_global[start] = true;
        let mut best = start;
        let mut best_d = 0.0;
        while let Some(u) = stack.pop() {
            if dist[u] > best_d {
                best_d = dist[u];
                best = u;
            }
            for &(v, w) in &adj[u] {
                if !seen[v] {
                    seen[v] = true;
                    visited_global[v] = true;
                    dist[v] = dist[u] + w;
                    parent[v] = Some(u);
                    stack.push(v);
                }
            }
        }
        (best, best_d, parent)
    };

    let mut visited_global = vec![false; nodes.len()];
    let mut best_path: Vec<usize> = Vec::new();
    let mut best_len = -1.0f64;
    for s in 0..nodes.len() {
        if visited_global[s] { continue; }
        let (end1, _, _) = farthest(s, &mut visited_global);
        let (end2, d2, parent) = farthest(end1, &mut visited_global);
        if d2 > best_len {
            best_len = d2;
            let mut path = Vec::new();
            let mut cur = Some(end2);
            while let Some(u) = cur {
                path.push(u);
                cur = parent[u];
            }
            path.reverse();
            best_path = path;
        }
    }
    if best_path.len() < 2 { return None; }

    let route: Vec<(P, usize)> = best_path.into_iter().map(|id| nodes[id]).collect();
    let mut vias = Vec::new();
    let mut via_barrel_mm = 0.0f64;
    for w in route.windows(2) {
        if w[0].1 != w[1].1 {
            vias.push(json!({ "x": w[0].0.0, "y": w[0].0.1 }));
            let k0 = active_layers.get(w[0].1).copied().unwrap_or(0);
            let k1 = active_layers.get(w[1].1).copied().unwrap_or(0);
            let z0 = layer_z_mm.get(k0).copied().unwrap_or(0.0);
            let z1 = layer_z_mm.get(k1).copied().unwrap_or(0.0);
            via_barrel_mm += (z1 - z0).abs();
        }
    }
    let route_json: Vec<Value> = route.into_iter().map(|(p, z)| json!({ "x": p.0, "y": p.1, "z": z })).collect();
    Some(json!({
        "connectionName": net,
        "rootConnectionName": net,
        "traceThickness": width.max(0.05),
        "viaDiameter": via_diam.max(0.2),
        "extraLength": via_barrel_mm,
        "vias": vias,
        "route": route_json,
    }))
}

/// Standalone length-tuning mode (`"mode": "tune"`) using `@tscircuit/length-matching-solver`
/// directly on already-routed KiCad tracks (inserting DRC-clean accordion meanders without re-routing).
pub async fn tune_board(
    board: &Board,
    nets: &[String],
    wof: &HashMap<String, f64>,
    via_override: Option<(f64, f64)>,
    allowed_layers: &[usize],
    op: &Value,
    timeout_secs: u64,
    board_path: Option<&str>,
) -> Result<RouteOutcome, String> {
    let min_via = via_override.map(|(s, _)| s)
        .or_else(|| board.spans.first().map(|s| s.size))
        .unwrap_or(0.45);
    let pcb_text = board_path.and_then(|p| std::fs::read_to_string(p).ok());
    let layer_z_mm = parse_stackup_layer_z_mm(pcb_text.as_deref(), &board.layers);
    let (mut srj, active_layers) = to_simple_route_json_with_layers(board, nets, wof, min_via, allowed_layers);
    apply_high_speed_constraints_mapped(&mut srj, board, op, &active_layers);

    let mut hd_routes = Vec::new();
    let mut stitched_set: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut barrel_by_net: HashMap<String, f64> = HashMap::new();
    for net in nets {
        let w = wof.get(net).copied().unwrap_or(0.15);
        if let Some(hr) = stitch_net_hd_route_mapped(board, net, w, min_via, &active_layers, &layer_z_mm) {
            if let Some(extra) = hr.get("extraLength").and_then(Value::as_f64) {
                barrel_by_net.insert(net.clone(), extra);
            }
            stitched_set.insert(net.as_str());
            hd_routes.push(hr);
        }
    }
    if hd_routes.len() < 2 {
        return Err("tscircuit tune mode requires at least 2 already-routed nets to length-match".into());
    }

    // Strip ONLY the stitched target nets' own tracks from obstacles so any unstitched net
    // remains a solid obstacle and no meander can ever short across it.
    if let Some(obs) = srj.get_mut("obstacles").and_then(Value::as_array_mut) {
        obs.retain(|o| {
            let conn = o.get("connectedTo").and_then(Value::as_array);
            !conn.is_some_and(|a| a.iter().any(|n| n.as_str().is_some_and(|s| stitched_set.contains(s))))
        });
    }

    srj["_mode"] = json!("length_match");
    srj["hdRoutes"] = Value::Array(hd_routes);
    // Give LengthMatchingSolver a slight safety buffer over board min_clearance so curved
    // Bézier meander chords stay comfortably DRC-clean in KiCad.
    let eff_margin = op.get("obstacle_margin")
        .or_else(|| op.get("obstacleMargin"))
        .and_then(Value::as_f64)
        .unwrap_or_else(|| (board.min_clearance + 0.025).max(0.125));
    srj["obstacleMargin"] = json!(eff_margin);
    if let Some(s) = op.get("max_skew").or_else(|| op.get("maxLengthSkew")).and_then(Value::as_f64) {
        srj["maxLengthSkew"] = json!(s);
    }
    if let Some(t) = op.get("target_length").or_else(|| op.get("targetLength")).and_then(Value::as_f64) {
        srj["targetLength"] = json!(t);
    }
    if let Some(g) = op.get("min_meander_gap").or_else(|| op.get("minMeanderGap")).and_then(Value::as_f64) {
        srj["minMeanderGap"] = json!(g);
    }
    if let Some(d) = op.get("max_meander_depth").or_else(|| op.get("maximumMeanderDepth")).and_then(Value::as_f64) {
        srj["maximumMeanderDepth"] = json!(d);
    }
    if let Some(p) = op.get("min_tooth_pitch").or_else(|| op.get("minimumToothPitch")).and_then(Value::as_f64) {
        srj["minimumToothPitch"] = json!(p);
    }

    let out = run_external(&srj, timeout_secs).await?;
    let elapsed_ms = out["elapsed_ms"].as_u64().unwrap_or(0);
    let version = out["version"].as_str().unwrap_or("").to_string();
    let solver = out["solver"].as_str().unwrap_or("LengthMatchingSolver").to_string();
    let outliers = out["outliers"].as_array().cloned().unwrap_or_default();

    // Never emit brand-new vias in standalone tune mode: existing board vias stay untouched.
    // Include each net's real stackup via-barrel copper in `r.length` so reported lengths match
    // actual pad-to-pad electrical lengths (planar + Z-axis via barrels).
    let mut parsed = parse_traces_mapped(&out, board, nets, via_override, &active_layers, false);
    for (net, res) in &mut parsed {
        if let Ok(r) = res {
            if let Some(&barrel) = barrel_by_net.get(net) {
                r.length += barrel;
            }
        }
    }

    // Pass 1: validate every parsed net against all non-batch items (pads, vias, unrelated tracks).
    let mut results: Vec<(String, Result<Routed, (Routed, String)>)> = parsed.into_iter().map(|(net, res)| {
        match res {
            Ok(r) => {
                let w = wof.get(&net).copied().unwrap_or(0.15);
                match check_routed_clearance_opts(board, &net, &r, w, Some(&stitched_set)) {
                    Ok(()) => (net, Ok(r)),
                    Err(why) => (net, Err((Routed::default(), why))),
                }
            }
            Err(e) => (net, Err(e)),
        }
    }).collect();

    // Pass 1b: validate mutual clearance between every pair of accepted tuned nets' NEW tracks.
    let mut pair_rejects: Vec<(usize, String)> = Vec::new();
    for i in 0..results.len() {
        let Ok(ra) = &results[i].1 else { continue };
        let na = &results[i].0;
        let wa = wof.get(na).copied().unwrap_or(0.15);
        for j in (i + 1)..results.len() {
            let Ok(rb) = &results[j].1 else { continue };
            let nb = &results[j].0;
            let wb = wof.get(nb).copied().unwrap_or(0.15);
            let min_clr = board.clearance.get(na).copied().unwrap_or(board.min_clearance)
                .max(board.clearance.get(nb).copied().unwrap_or(board.min_clearance))
                .max(0.0);
            if let Err(why) = check_pair_tracks_clearance(na, ra, wa, nb, rb, wb, min_clr) {
                pair_rejects.push((j, why));
            }
        }
    }
    for (idx, why) in pair_rejects {
        results[idx].1 = Err((Routed::default(), why));
    }

    // Pass 2 (fixed-point): any rejected net keeps its OLD copper on the board!
    // Re-check all still-accepted nets against the OLD `board.items` tracks of every rejected net
    // so a tuned meander can NEVER short over a rejected net's retained copper.
    loop {
        let active_replaced: std::collections::HashSet<&str> = results.iter()
            .filter_map(|(n, r)| if r.is_ok() && stitched_set.contains(n.as_str()) { Some(n.as_str()) } else { None })
            .collect();
        let mut newly_rejected: Vec<(usize, String)> = Vec::new();
        for (idx, (net, res)) in results.iter().enumerate() {
            if let Ok(r) = res {
                let w = wof.get(net).copied().unwrap_or(0.15);
                if let Err(why) = check_routed_clearance_opts(board, net, r, w, Some(&active_replaced)) {
                    newly_rejected.push((idx, why));
                }
            }
        }
        if newly_rejected.is_empty() { break; }
        for (idx, why) in newly_rejected {
            results[idx].1 = Err((Routed::default(), why));
        }
    }

    Ok(RouteOutcome {
        results,
        elapsed_ms,
        version,
        solver,
        outliers,
        relaxed_nets: Vec::new(),
        power_rails_thickened: Vec::new(),
        rules_applied: false,
        hook_applied: false,
    })
}

/// Full end-to-end helper called by `kicad_edit` `"route"` when `"engine": "tscircuit"`.
pub async fn route_board(
    board: &Board,
    nets: &[String],
    wof: &mut HashMap<String, f64>,
    via_override: Option<(f64, f64)>,
    allowed_layers: &[usize],
    op: &Value,
    timeout_secs: u64,
    board_path: Option<&str>,
) -> Result<RouteOutcome, String> {
    let project_rules = load_project_rules(board_path);
    let mut inline_rules = op.get("rules").cloned().unwrap_or(Value::Null);
    if let Some(eff) = op.get("effort").and_then(Value::as_f64).filter(|v| *v > 0.0 && v.is_finite()) {
        if !inline_rules.is_object() {
            inline_rules = json!({});
        }
        if inline_rules.get("effort").is_none() {
            inline_rules["effort"] = json!(eff);
        }
    }
    let merged_rules = merge_rules(project_rules.as_ref().map(|(_, v)| v), if inline_rules.is_null() { None } else { Some(&inline_rules) });
    let full_board = merged_rules.get("full_board").and_then(Value::as_bool).unwrap_or(false);
    let corridor_margin = merged_rules.get("corridor_margin").and_then(Value::as_f64).unwrap_or(8.0);

    let min_via = via_override.map(|(s, _)| s)
        .or_else(|| board.spans.first().map(|s| s.size))
        .unwrap_or(0.6);
    let (mut srj, active_layers) = to_simple_route_json_with_opts(board, nets, wof, min_via, allowed_layers, full_board, corridor_margin);
    apply_high_speed_constraints_mapped(&mut srj, board, op, &active_layers);
    let mut rule_report = apply_custom_rules_mapped(&mut srj, board, &merged_rules, &active_layers, wof, board_path)?;
    if let Some((pp, _)) = project_rules {
        rule_report.project_rules_path = Some(pp.to_string_lossy().into_owned());
    }
    if let Some(sh) = op["solver"].as_str().filter(|s| !s.trim().is_empty()) {
        srj["_solver"] = json!(sh.trim());
    }
    if srj["connections"].as_array().map_or(true, |a| a.is_empty()) {
        return Ok(RouteOutcome {
            results: nets.iter().map(|n| (n.clone(), Err((Routed::default(), "net has fewer than 2 pads to connect".into())))).collect(),
            elapsed_ms: 0,
            version: String::new(),
            solver: String::new(),
            outliers: Vec::new(),
            relaxed_nets: rule_report.relaxed_nets,
            power_rails_thickened: rule_report.power_rails_thickened,
            rules_applied: rule_report.applied,
            hook_applied: false,
        });
    }
    let out = run_external(&srj, timeout_secs).await?;
    let elapsed_ms = out["elapsed_ms"].as_u64().unwrap_or(0);
    let version = out["version"].as_str().unwrap_or("").to_string();
    let solver = out["solver"].as_str().unwrap_or("").to_string();
    let outliers = out["length_matching"]["outliers"].as_array().cloned().unwrap_or_default();
    let hook_applied = out["hook_applied"].as_bool().unwrap_or(false);
    let parsed = parse_traces_mapped(&out, board, nets, via_override, &active_layers, true);
    let results = parsed.into_iter().map(|(net, res)| {
        match res {
            Ok(r) => {
                let w = wof.get(&net).copied().unwrap_or(0.15);
                let clr_ov = rule_report.clearance_overrides.get(&net)
                    .or_else(|| rule_report.clearance_overrides.get("*"))
                    .copied();
                match check_routed_clearance_with_override(board, &net, &r, w, None, clr_ov) {
                    Ok(()) => (net, Ok(r)),
                    Err(why) => (net, Err((Routed::default(), why))),
                }
            }
            Err(e) => (net, Err(e)),
        }
    }).collect();
    Ok(RouteOutcome {
        results,
        elapsed_ms,
        version,
        solver,
        outliers,
        relaxed_nets: rule_report.relaxed_nets,
        power_rails_thickened: rule_report.power_rails_thickened,
        rules_applied: rule_report.applied,
        hook_applied,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::kicad::kroute::Item;

    fn sample_board() -> Board {
        let layers = vec!["F.Cu".into(), "In1.Cu".into(), "In2.Cu".into(), "B.Cu".into()];
        let items = vec![
            Item { shape: Shape::Capsule(P(0.0, 0.0), P(30.0, 0.0), 0.0), layers: 0b1111, net: String::new(), kind: Kind::Edge, of: Default::default(), smd: false },
            Item { shape: Shape::Capsule(P(30.0, 0.0), P(30.0, 20.0), 0.0), layers: 0b1111, net: String::new(), kind: Kind::Edge, of: Default::default(), smd: false },
            Item { shape: Shape::Capsule(P(30.0, 20.0), P(0.0, 20.0), 0.0), layers: 0b1111, net: String::new(), kind: Kind::Edge, of: Default::default(), smd: false },
            Item { shape: Shape::Capsule(P(0.0, 20.0), P(0.0, 0.0), 0.0), layers: 0b1111, net: String::new(), kind: Kind::Edge, of: Default::default(), smd: false },
            Item { shape: Shape::Rect(P(5.0, 10.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "SDA".into(), kind: Kind::Pad, of: ("U1".into(), "1".into()), smd: true },
            Item { shape: Shape::Rect(P(25.0, 10.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "SDA".into(), kind: Kind::Pad, of: ("R1".into(), "1".into()), smd: true },
            Item { shape: Shape::Rect(P(15.0, 10.0), 2.0, 4.0, 0.0, 0.0), layers: 0b0001, net: String::new(), kind: Kind::KeepTracks, of: Default::default(), smd: false },
        ];
        Board { layers, items, min_clearance: 0.15, edge_clearance: 0.3, hole_clearance: 0.25, ..Default::default() }
    }

    #[test]
    fn layer_mapping_roundtrips_2l_and_4l() {
        let l4: Vec<String> = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].iter().map(|s| s.to_string()).collect();
        assert_eq!(kicad_to_tsci_layer("F.Cu", &l4), "top");
        assert_eq!(kicad_to_tsci_layer("In1.Cu", &l4), "inner1");
        assert_eq!(kicad_to_tsci_layer("In2.Cu", &l4), "inner2");
        assert_eq!(kicad_to_tsci_layer("B.Cu", &l4), "bottom");
        assert_eq!(tsci_to_kicad_layer("top", &l4), Some(0));
        assert_eq!(tsci_to_kicad_layer("inner1", &l4), Some(1));
        assert_eq!(tsci_to_kicad_layer("inner2", &l4), Some(2));
        assert_eq!(tsci_to_kicad_layer("bottom", &l4), Some(3));
    }

    #[test]
    fn to_simple_route_json_exports_bounds_outline_clearances_and_per_net_widths() {
        let mut b = sample_board();
        // Mark In1.Cu (bit 1) as a solid plane layer and add a THT pad pair on UART_TX
        b.planes = 1u64 << 1;
        b.items.push(Item { shape: Shape::Circle(P(8.0, 15.0), 0.5), layers: 0b1111, net: "UART_TX".into(), kind: Kind::Pad, of: ("J2".into(), "1".into()), smd: false });
        b.items.push(Item { shape: Shape::Circle(P(22.0, 15.0), 0.5), layers: 0b1111, net: "UART_TX".into(), kind: Kind::Pad, of: ("U1".into(), "9".into()), smd: false });
        let mut wof = HashMap::new();
        wof.insert("SDA".into(), 0.25);
        wof.insert("UART_TX".into(), 0.15);
        let (srj, active) = to_simple_route_json_with_layers(&b, &["SDA".into(), "UART_TX".into()], &wof, 0.6, &[]);
        // In1.Cu (bit 1) is a solid plane so active layers compact to [0 (F.Cu), 2 (In2.Cu), 3 (B.Cu)] -> layerCount = 3
        assert_eq!(active, vec![0, 2, 3]);
        assert_eq!(srj["layerCount"], 3);
        assert_eq!(srj["bounds"]["maxX"], 30.0);
        assert_eq!(srj["minTraceToPadEdgeClearance"], 0.15);
        assert_eq!(srj["minBoardEdgeClearance"], 0.3);
        assert_eq!(srj["minTraceToHoleEdgeClearance"], 0.25);
        assert_eq!(srj["outline"].as_array().unwrap().len(), 4);
        let conns = srj["connections"].as_array().unwrap();
        assert_eq!(conns.len(), 2);
        assert_eq!(conns[0]["name"], "SDA");
        assert_eq!(conns[0]["nominalTraceWidth"], 0.25);
        // Single-layer SMD pad has `layer` only; multi-layer THT pad has `layers` only (never both)
        assert!(conns[0]["pointsToConnect"][0].get("layer").is_some());
        assert!(conns[0]["pointsToConnect"][0].get("layers").is_none());
        let tht_pt = &conns[1]["pointsToConnect"][0];
        assert!(tht_pt.get("layer").is_none(), "THT point must not carry both layer and layers");
        assert_eq!(tht_pt["layers"], json!(["top", "inner1", "bottom"]));
    }

    #[test]
    fn engine_policy_respects_setting_and_explicit_override() {
        assert_eq!(resolve_engine(None, "builtin", 5).unwrap(), "builtin");
        assert_eq!(resolve_engine(Some("tscircuit"), "builtin", 1).unwrap(), "tscircuit");
        assert_eq!(resolve_engine(None, "tscircuit", 1).unwrap(), "builtin");
        assert_eq!(resolve_engine(None, "tscircuit", 3).unwrap(), "tscircuit");
        assert!(resolve_engine(Some("tscircuit"), "off", 3).is_err());
        assert_eq!(resolve_engine(Some("builtin"), "tscircuit", 3).unwrap(), "builtin");
    }

    #[test]
    fn parse_traces_converts_wires_and_vias_into_kroute_routed() {
        let b = sample_board();
        let out = json!({
            "ok": true,
            "traces": [{
                "type": "pcb_trace",
                "connection_name": "SDA",
                "route": [
                    { "route_type": "wire", "x": 5.0, "y": 10.0, "width": 0.2, "layer": "top" },
                    { "route_type": "wire", "x": 10.0, "y": 10.0, "width": 0.2, "layer": "top" },
                    { "route_type": "via", "x": 10.0, "y": 10.0, "from_layer": "top", "to_layer": "bottom", "via_diameter": 0.6 },
                    { "route_type": "wire", "x": 20.0, "y": 10.0, "width": 0.2, "layer": "bottom" },
                    { "route_type": "via", "x": 20.0, "y": 10.0, "from_layer": "bottom", "to_layer": "top", "via_diameter": 0.6 },
                    { "route_type": "wire", "x": 25.0, "y": 10.0, "width": 0.2, "layer": "top" }
                ]
            }]
        });
        let res = parse_traces(&out, &b, &["SDA".into(), "MISSING".into()], None);
        assert_eq!(res.len(), 2);
        let sda = res[0].1.as_ref().expect("SDA routed");
        assert_eq!(sda.tracks.len(), 3);
        assert_eq!(sda.vias.len(), 2);
        assert!((sda.length - 20.0).abs() < 1e-6);
        assert!(res[1].1.is_err());
    }

    #[test]
    fn high_speed_constraints_map_buses_diff_pairs_and_layers() {
        let mut b = sample_board();
        b.layers = vec!["F.Cu".into(), "In1.Cu".into(), "In2.Cu".into(), "B.Cu".into()];
        let mut srj = json!({
            "connections": [
                { "name": "DQ0", "pointsToConnect": [] },
                { "name": "DQS0_P", "pointsToConnect": [] },
                { "name": "DQS0_N", "pointsToConnect": [] }
            ]
        });
        let op = json!({
            "differential_pairs": [
                { "nets": ["DQS0_P", "DQS0_N"], "tolerance": 0.15, "gap": 0.12 }
            ],
            "buses": [
                { "id": "lane0", "nets": ["DQ0", "DQS0_P", "DQS0_N"], "max_skew": 0.5, "preferred_layer": "In2.Cu" }
            ]
        });
        apply_high_speed_constraints(&mut srj, &b, &op);
        assert_eq!(srj["differentialPairs"][0]["connectionNames"], json!(["DQS0_P", "DQS0_N"]));
        assert_eq!(srj["differentialPairs"][0]["lengthTolerance"], json!(0.15));
        assert_eq!(srj["differentialPairs"][0]["traceGap"], json!(0.12));
        assert_eq!(srj["buses"][0]["busId"], json!("lane0"));
        assert_eq!(srj["buses"][0]["maxLengthSkew"], json!(0.5));
        assert_eq!(srj["buses"][0]["preferredLayer"], json!("inner2"));
        assert_eq!(srj["connections"][0]["busId"], json!("lane0"));
    }

    #[test]
    fn implicit_layer_transition_emits_via_and_keeps_trace_connected() {
        let b = sample_board();
        let out = json!({
            "ok": true,
            "traces": [{
                "type": "pcb_trace",
                "connection_name": "DQS0_P",
                "route": [
                    { "route_type": "wire", "x": 5.0, "y": 10.0, "width": 0.12, "layer": "top" },
                    { "route_type": "wire", "x": 12.0, "y": 10.0, "width": 0.12, "layer": "top" },
                    { "route_type": "wire", "x": 20.0, "y": 10.0, "width": 0.12, "layer": "bottom" }
                ]
            }]
        });
        let res = parse_traces(&out, &b, &["DQS0_P".into()], None);
        let dqs = res[0].1.as_ref().expect("DQS0_P routed");
        assert_eq!(dqs.tracks.len(), 2, "both top and bottom segments kept");
        assert_eq!(dqs.vias.len(), 1, "implicit layer hop emitted a via at (12, 10)");
        assert!((dqs.vias[0].0.0 - 12.0).abs() < 1e-6);
    }

    #[test]
    fn dogbone_vias_become_endpoints_and_plane_obstacles_are_dropped() {
        let mut b = sample_board();
        b.layers = vec!["F.Cu".into(), "In1.Cu".into(), "In2.Cu".into(), "B.Cu".into()];
        b.planes = 1u64 << 1; // In1.Cu is a solid GND plane
        b.items.push(Item {
            kind: Kind::Via,
            net: "SDA".into(),
            layers: 0b1111,
            shape: Shape::Circle(P(5.6, 10.0), 0.2),
            of: (String::new(), String::new()),
            smd: false,
        });
        // An obstacle solely on the blocked In1.Cu plane layer should be skipped.
        b.items.push(Item {
            kind: Kind::Track,
            net: "GND".into(),
            layers: 1u64 << 1,
            shape: Shape::Capsule(P(1.0, 1.0), P(20.0, 1.0), 0.2),
            of: (String::new(), String::new()),
            smd: false,
        });
        let (srj, active) = to_simple_route_json_with_layers(&b, &["SDA".into()], &HashMap::new(), 0.4, &[]);
        // Active layers compacted from [F.Cu, In1.Cu(plane), In2.Cu, B.Cu] to [0, 2, 3]
        assert_eq!(active, vec![0, 2, 3]);
        assert_eq!(srj["layerCount"], 3);
        // SDA's first pad at (5,10) has a dogbone via at (5.6,10) -> endpoint should move to (5.6,10) with multi-layer `layers`
        let pts = srj["connections"][0]["pointsToConnect"].as_array().unwrap();
        assert!((pts[0]["x"].as_f64().unwrap() - 5.6).abs() < 1e-6, "dogbone via became endpoint: {pts:?}");
        assert_eq!(pts[0]["layers"], json!(["top", "inner1", "bottom"]));
        // GND track solely on the blocked In1.Cu plane layer is dropped completely.
        let plane_gnd = srj["obstacles"].as_array().unwrap().iter().any(|o| {
            o["connectedTo"].as_array().is_some_and(|c| c.iter().any(|n| n == "GND"))
        });
        assert!(!plane_gnd, "plane-only obstacles should be dropped");
    }

    #[test]
    fn six_layer_plane_compaction_roundtrips_and_stitch_ignores_stubs() {
        let mut b = sample_board();
        b.layers = vec!["F.Cu".into(), "In1.Cu".into(), "In2.Cu".into(), "In3.Cu".into(), "In4.Cu".into(), "B.Cu".into()];
        // In1 (bit 1), In3 (bit 3), In4 (bit 4) are solid power/GND planes
        b.planes = (1u64 << 1) | (1u64 << 3) | (1u64 << 4);
        let active = compute_active_layers(&b, &[]);
        assert_eq!(active, vec![0, 2, 5]);
        assert_eq!(tsci_to_kicad_layer_mapped("top", &b.layers, &active), Some(0));
        assert_eq!(tsci_to_kicad_layer_mapped("inner1", &b.layers, &active), Some(2));
        assert_eq!(tsci_to_kicad_layer_mapped("bottom", &b.layers, &active), Some(5));

        // Add a disconnected 0.5mm stray stub + a real 15mm main trace on In2.Cu for DQS0_N
        b.items.push(Item {
            kind: Kind::Track,
            net: "DQS0_N".into(),
            layers: 1u64 << 2,
            shape: Shape::Capsule(P(1.0, 1.0), P(1.5, 1.0), 0.05),
            of: (String::new(), String::new()),
            smd: false,
        });
        b.items.push(Item {
            kind: Kind::Track,
            net: "DQS0_N".into(),
            layers: 1u64 << 2,
            shape: Shape::Capsule(P(10.0, 10.0), P(25.0, 10.0), 0.05),
            of: (String::new(), String::new()),
            smd: false,
        });
        let zs = parse_stackup_layer_z_mm(None, &b.layers);
        let hr = stitch_net_hd_route_mapped(&b, "DQS0_N", 0.1, 0.45, &active, &zs).expect("stitched DQS0_N");
        let pts = hr["route"].as_array().unwrap();
        assert_eq!(pts.len(), 2);
        assert_eq!(pts[0]["z"], 1, "In2.Cu compacts to z=1");
        assert!((pts[0]["x"].as_f64().unwrap() - 10.0).abs() < 0.1 || (pts[1]["x"].as_f64().unwrap() - 10.0).abs() < 0.1);
    }

    #[test]
    fn flyby_order_maps_refs_to_point_ids_and_stitch_builds_polyline() {
        let mut b = sample_board();
        let mut srj = json!({
            "connections": [{
                "name": "/DDR_A0",
                "pointsToConnect": [
                    { "pointId": "R7.1", "x": 40.0, "y": 10.0, "layer": "top" },
                    { "pointId": "U1.A3", "x": 10.0, "y": 10.0, "layer": "top" },
                    { "pointId": "U7.M3", "x": 30.0, "y": 10.0, "layer": "top" },
                    { "pointId": "U2.M3", "x": 20.0, "y": 10.0, "layer": "top" }
                ]
            }]
        });
        let op = json!({ "flyby": { "/DDR_A0": ["U1", "U2", "U7", "R7"] } });
        apply_high_speed_constraints(&mut srj, &b, &op);
        assert_eq!(srj["connections"][0]["path"], json!(["U1.A3", "U2.M3", "U7.M3", "R7.1"]));

        // Stitch two connected track segments into an ordered polyline
        b.items.push(Item {
            kind: Kind::Track,
            net: "DQ0".into(),
            layers: 1u64 << 0,
            shape: Shape::Capsule(P(10.0, 10.0), P(20.0, 10.0), 0.06),
            of: (String::new(), String::new()),
            smd: false,
        });
        b.items.push(Item {
            kind: Kind::Track,
            net: "DQ0".into(),
            layers: 1u64 << 0,
            shape: Shape::Capsule(P(20.0, 10.0), P(30.0, 10.0), 0.06),
            of: (String::new(), String::new()),
            smd: false,
        });
        let hr = stitch_net_hd_route(&b, "DQ0", 0.12, 0.4).expect("stitched DQ0");
        assert_eq!(hr["route"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn tune_mode_skips_existing_vias_and_batch_replaced_tracks() {
        let mut b = sample_board();
        // Existing via on DQS0_N at (10, 15) must NOT be duplicated when parse_traces emits a via there.
        b.items.push(Item {
            kind: Kind::Via,
            net: "DQS0_N".into(),
            layers: 0b1111,
            shape: Shape::Circle(P(10.0, 15.0), 0.225),
            of: (String::new(), String::new()),
            smd: false,
        });
        // Existing track of DQ2 close to DQS0_N (both in same tune batch).
        b.items.push(Item {
            kind: Kind::Track,
            net: "DQ2".into(),
            layers: 1u64 << 0,
            shape: Shape::Capsule(P(5.0, 15.16), P(20.0, 15.16), 0.05),
            of: (String::new(), String::new()),
            smd: false,
        });
        let out = json!({
            "ok": true,
            "traces": [{
                "type": "pcb_trace",
                "connection_name": "DQS0_N",
                "route": [
                    { "route_type": "wire", "x": 5.0, "y": 15.0, "width": 0.1, "layer": "top" },
                    { "route_type": "wire", "x": 10.0, "y": 15.0, "width": 0.1, "layer": "top" },
                    { "route_type": "via", "x": 10.0, "y": 15.0, "from_layer": "top", "to_layer": "bottom", "via_diameter": 0.45 },
                    { "route_type": "wire", "x": 20.0, "y": 15.0, "width": 0.1, "layer": "bottom" }
                ]
            }]
        });
        let res = parse_traces(&out, &b, &["DQS0_N".into()], None);
        let dqs = res[0].1.as_ref().expect("DQS0_N parsed");
        assert_eq!(dqs.vias.len(), 0, "existing board via at (10,15) must not be duplicated");
        let batch: std::collections::HashSet<&str> = ["DQS0_N", "DQ2"].into_iter().collect();
        assert!(
            check_routed_clearance_opts(&b, "DQS0_N", dqs, 0.1, Some(&batch)).is_ok(),
            "batch-replaced DQ2 track should not false-reject DQS0_N"
        );
        // When DQ2 is rejected (removed from active_replaced), DQS0_N colliding with DQ2's
        // retained old copper MUST be rejected (prevents Lane 3 DQS3_N/DM3 short!).
        let only_dqs: std::collections::HashSet<&str> = ["DQS0_N"].into_iter().collect();
        assert!(
            check_routed_clearance_opts(&b, "DQS0_N", dqs, 0.1, Some(&only_dqs)).is_err(),
            "retained old track of a rejected net must block meanders from shorting over it"
        );
    }

    #[test]
    fn stackup_via_barrel_z_and_dogbone_via_center_stitching() {
        let layers: Vec<String> = ["F.Cu", "In1.Cu", "In2.Cu", "In3.Cu", "In4.Cu", "B.Cu"]
            .iter().map(|s| s.to_string()).collect();
        let stackup_pcb = r#"(kicad_pcb (setup (stackup
            (layer "F.Cu" (type "copper") (thickness 0.035))
            (layer "dielectric 1" (type "prepreg") (thickness 0.1))
            (layer "In1.Cu" (type "copper") (thickness 0.035))
            (layer "dielectric 2" (type "core") (thickness 0.4))
            (layer "In2.Cu" (type "copper") (thickness 0.035))
            (layer "dielectric 3" (type "prepreg") (thickness 0.38))
            (layer "In3.Cu" (type "copper") (thickness 0.035))
            (layer "dielectric 4" (type "core") (thickness 0.4))
            (layer "In4.Cu" (type "copper") (thickness 0.035))
            (layer "dielectric 5" (type "prepreg") (thickness 0.1))
            (layer "B.Cu" (type "copper") (thickness 0.035))
        )))"#;
        let zs = parse_stackup_layer_z_mm(Some(stackup_pcb), &layers);
        assert!((zs[0] - 0.0).abs() < 1e-4);
        assert!((zs[2] - 0.570).abs() < 1e-3, "F.Cu->In2.Cu = 0.570 mm, got {}", zs[2]);
        assert!((zs[3] - 0.985).abs() < 1e-3, "F.Cu->In3.Cu = 0.985 mm, got {}", zs[3]);
        assert!((zs[5] - 1.555).abs() < 1e-3, "F.Cu->B.Cu = 1.555 mm, got {}", zs[5]);

        // Verify dogbone stub on F.Cu + trunk on In3.Cu bridges through the EXACT via center
        // (10.3, 10.3) without dropping the F.Cu pad-to-via stub, and accumulates exact barrel Z.
        let mut b = sample_board();
        b.layers = layers;
        b.items.push(Item {
            kind: Kind::Via,
            net: "DQ17".into(),
            layers: 0b111111,
            shape: Shape::Circle(P(10.3, 10.3), 0.225),
            of: (String::new(), String::new()),
            smd: false,
        });
        b.items.push(Item {
            kind: Kind::Track,
            net: "DQ17".into(),
            layers: 1u64 << 0, // F.Cu dogbone stub from pad (10.0, 10.0) to via edge (10.25, 10.25)
            shape: Shape::Capsule(P(10.0, 10.0), P(10.25, 10.25), 0.05),
            of: (String::new(), String::new()),
            smd: false,
        });
        b.items.push(Item {
            kind: Kind::Track,
            net: "DQ17".into(),
            layers: 1u64 << 3, // In3.Cu trunk from via center (10.3, 10.3) to (25.0, 10.3)
            shape: Shape::Capsule(P(10.3, 10.3), P(25.0, 10.3), 0.05),
            of: (String::new(), String::new()),
            smd: false,
        });
        let active = vec![0, 2, 3, 5];
        let hr = stitch_net_hd_route_mapped(&b, "DQ17", 0.1, 0.45, &active, &zs).expect("stitched DQ17");
        let pts = hr["route"].as_array().unwrap();
        // Must preserve pad endpoint (10.0, 10.0) on F.Cu (z=0) AND hop to In3.Cu (z=2) at (10.3, 10.3)
        let has_pad_fcu = pts.iter().any(|p| (p["x"].as_f64().unwrap() - 10.0).abs() < 0.02 && p["z"] == 0);
        assert!(has_pad_fcu, "F.Cu dogbone pad endpoint must be preserved: {pts:?}");
        let vias = hr["vias"].as_array().unwrap();
        assert_eq!(vias.len(), 1);
        assert!((vias[0]["x"].as_f64().unwrap() - 10.3).abs() < 0.02, "via must stay at exact dogbone via center");
        let extra = hr["extraLength"].as_f64().unwrap();
        assert!((extra - 0.985).abs() < 0.01, "expected 0.985mm F.Cu->In3.Cu via barrel, got {extra}");

        // parse_traces_mapped with allow_new_vias=false (tune mode) must NEVER emit new vias.
        let out = json!({
            "ok": true,
            "traces": [{
                "type": "pcb_trace",
                "connection_name": "DQ17",
                "route": [
                    { "route_type": "wire", "x": 10.0, "y": 10.0, "width": 0.1, "layer": "top" },
                    { "route_type": "via", "x": 10.55, "y": 10.55, "from_layer": "top", "to_layer": "inner2", "via_diameter": 0.45 },
                    { "route_type": "wire", "x": 25.0, "y": 10.3, "width": 0.1, "layer": "inner2" }
                ]
            }]
        });
        let parsed = parse_traces_mapped(&out, &b, &["DQ17".into()], None, &active, false);
        assert_eq!(parsed[0].1.as_ref().unwrap().vias.len(), 0, "tune mode must never emit new vias");
    }

    #[test]
    fn apply_custom_rules_overrides_clearances_keepouts_priority_and_solver_options() {
        let mut b = sample_board();
        b.clearance.insert("SDA".into(), 0.25);
        b.clearance.insert("CLK".into(), 0.20);
        b.items.push(Item { shape: Shape::Rect(P(5.0, 15.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "CLK".into(), kind: Kind::Pad, of: ("U1".into(), "2".into()), smd: true });
        b.items.push(Item { shape: Shape::Rect(P(25.0, 15.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "CLK".into(), kind: Kind::Pad, of: ("R2".into(), "1".into()), smd: true });
        let mut wof = HashMap::new();
        wof.insert("SDA".into(), 0.20);
        wof.insert("CLK".into(), 0.20);
        let nets = vec!["SDA".into(), "CLK".into()];
        let (mut srj, active) = to_simple_route_json_with_layers(&b, &nets, &wof, 0.5, &[]);
        let obs_before = srj["obstacles"].as_array().unwrap().len();

        let rules = json!({
            "clearance": 0.18,
            "board_edge_clearance": 0.4,
            "allow_via_in_pad": true,
            "priority_nets": ["CLK"],
            "keepouts": [{ "x0": 10.0, "y0": 2.0, "x1": 14.0, "y1": 6.0, "layers": ["F.Cu"] }],
            "net_rules": {
                "SDA": { "width": 0.12, "clearance": 0.15 }
            },
            "solver_options": { "effort": 2.5, "capacity_depth": 6 }
        });
        let rep = apply_custom_rules_mapped(&mut srj, &b, &rules, &active, &mut wof, None).unwrap();
        assert!(rep.applied);
        assert_eq!(srj["defaultObstacleMargin"], 0.18);
        assert_eq!(srj["minBoardEdgeClearance"], 0.4);
        assert_eq!(srj["allowViaInPad"], true);
        assert_eq!(srj["obstacles"].as_array().unwrap().len(), obs_before + 1);
        // CLK promoted ahead of SDA via priority_nets
        let conns = srj["connections"].as_array().unwrap();
        assert_eq!(conns[0]["name"], "CLK");
        assert_eq!(conns[1]["name"], "SDA");
        // Per-net width override updated both wof and SRJ nominalTraceWidth + minTraceWidth
        assert!((wof["SDA"] - 0.12).abs() < 1e-9);
        assert_eq!(conns[1]["nominalTraceWidth"], 0.12);
        assert_eq!(srj["minTraceWidth"], 0.12);
        // Both SDA (0.25 -> 0.15) and CLK (0.20 -> 0.18 global) disclosed in relaxed_nets
        assert_eq!(rep.relaxed_nets.len(), 2);
        assert_eq!(rep.clearance_overrides["SDA"], 0.15);
        assert_eq!(srj["_solver_options"]["effort"], 2.5);
        assert_eq!(srj["_solver_options"]["capacityDepth"], 6.0);
    }

    #[test]
    fn custom_clearance_override_is_honored_by_post_route_validator() {
        let mut b = sample_board();
        b.min_clearance = 0.15;
        b.clearance.insert("SDA".into(), 0.25);
        // Place an unrelated pad well away from sample_board's KeepTracks box at (15, 10),
        // with pad bottom edge at y=4.28 and track centerline at y=4.0 (0.18 mm copper gap).
        b.items.push(Item { shape: Shape::Rect(P(7.0, 4.78), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "OTHER".into(), kind: Kind::Pad, of: ("U2".into(), "1".into()), smd: true });
        let r = Routed { tracks: vec![(P(4.0, 4.0), P(10.0, 4.0), 0)], track_widths: vec![], vias: vec![], length: 6.0 };
        assert!(check_routed_clearance(&b, "SDA", &r, 0.20).is_err(), "strict 0.25 mm netclass must reject 0.18 mm gap");
        assert!(check_routed_clearance_with_override(&b, "SDA", &r, 0.20, None, Some(0.15)).is_ok(), "explicit 0.15 mm rule override must accept 0.18 mm gap");
    }

    #[test]
    fn load_project_rules_and_hook_resolution_enforce_project_boundary() {
        let root = crate::plat::tmp::dir("tsci-rules");
        let _ = std::fs::remove_dir_all(&root);
        let bp = root.join(".backplane");
        let routers = bp.join("routers");
        std::fs::create_dir_all(&routers).unwrap();
        let board_file = root.join("main.kicad_pcb");
        std::fs::write(&board_file, "(kicad_pcb)").unwrap();
        std::fs::write(
            bp.join("tscircuit-rules.json"),
            r#"{"clearance": 0.18, "priority_nets": ["CLK"], "net_rules": {"A": {"width": 0.25}}, "solver_options": {"effort": 1.5}}"#,
        ).unwrap();
        let hook_file = routers.join("tscircuit-hook.mjs");
        std::fs::write(&hook_file, "export function transformSrj(srj) { return srj; }\n").unwrap();

        let board_s = board_file.to_string_lossy().into_owned();
        let (_, proj) = load_project_rules(Some(&board_s)).expect("project rules loaded");
        let inline = json!({
            "priority_nets": ["USB_DP"],
            "net_rules": { "B": { "width": 0.12 } },
            "solver_options": { "capacity_depth": 7 }
        });
        let merged = merge_rules(Some(&proj), Some(&inline));
        assert_eq!(merged["clearance"], 0.18);
        assert_eq!(merged["priority_nets"], json!(["USB_DP", "CLK"]));
        assert_eq!(merged["net_rules"]["A"]["width"], 0.25);
        assert_eq!(merged["net_rules"]["B"]["width"], 0.12);
        assert_eq!(merged["solver_options"]["effort"], 1.5);
        assert_eq!(merged["solver_options"]["capacity_depth"], 7);

        // Auto-discovers `.backplane/routers/tscircuit-hook.mjs`
        let auto_hook = resolve_rules_hook(Some(&board_s), &merged).unwrap();
        assert!(auto_hook.is_some());
        // Opting out disables auto-discovery
        let disabled = resolve_rules_hook(Some(&board_s), &json!({"use_project_hook": false})).unwrap();
        assert!(disabled.is_none());
        // Path traversal outside project folder is rejected
        let outside = root.parent().unwrap().join(format!("bp-outside-hook-{}.mjs", std::process::id()));
        std::fs::write(&outside, "export default {};").unwrap();
        let bad = resolve_rules_hook(Some(&board_s), &json!({"hook": outside.to_string_lossy()}));
        assert!(bad.is_err(), "hook outside project directory must be refused");

        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn is_power_rail_net_classifies_rails_and_excludes_control_signals() {
        for pwr in ["GND", "AGND", "VDD", "/Power/+3V3", "+5V_RAW", "VBUS", "VBAT", "+12V", "-5V", "3V3", "P1V8", "VSYS", "COM", "NEG", "PWR_D10"] {
            assert!(is_power_rail_net(pwr), "expected `{pwr}` to be classified as power rail");
        }
        for sig in ["SDA", "SCL", "SPI_CLK", "USB_DP", "VDD_EN", "PWR_GOOD", "VBUS_SENSE", "VCC_PG", "+3V3_FLT", "BAT_MON", "GPIO_12"] {
            assert!(!is_power_rail_net(sig), "expected `{sig}` NOT to be classified as power rail");
        }
    }

    #[test]
    fn power_rails_auto_thicken_bumps_power_width_and_enables_power_trace_expansion() {
        let mut b = sample_board();
        b.items.push(Item { shape: Shape::Rect(P(5.0, 15.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "VBUS".into(), kind: Kind::Pad, of: ("J1".into(), "1".into()), smd: true });
        b.items.push(Item { shape: Shape::Rect(P(25.0, 15.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "VBUS".into(), kind: Kind::Pad, of: ("U2".into(), "1".into()), smd: true });
        b.items.push(Item { shape: Shape::Rect(P(5.0, 5.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "+3V3".into(), kind: Kind::Pad, of: ("U2".into(), "2".into()), smd: true });
        b.items.push(Item { shape: Shape::Rect(P(25.0, 5.0), 0.5, 0.5, 0.0, 0.0), layers: 0b0001, net: "+3V3".into(), kind: Kind::Pad, of: ("U1".into(), "2".into()), smd: true });
        let mut wof = HashMap::new();
        wof.insert("SDA".into(), 0.20);
        wof.insert("VBUS".into(), 0.20);
        wof.insert("+3V3".into(), 0.20);
        let nets = vec!["SDA".into(), "VBUS".into(), "+3V3".into()];
        let (mut srj, active) = to_simple_route_json_with_layers(&b, &nets, &wof, 0.5, &[]);

        // Even with only a per-rail custom width for VBUS, +3V3 auto-thickens to 0.40 mm while SDA stays 0.20 mm.
        let rules = json!({
            "power_rails": {
                "widths": { "VBUS": 0.65 }
            }
        });
        let rep = apply_custom_rules_mapped(&mut srj, &b, &rules, &active, &mut wof, None).unwrap();
        assert!((wof["SDA"] - 0.20).abs() < 1e-9, "signal net stays at 0.20 mm");
        assert!((wof["+3V3"] - 0.40).abs() < 1e-9, "+3V3 auto-thickens to 0.40 mm default");
        assert!((wof["VBUS"] - 0.65).abs() < 1e-9, "VBUS honors explicit 0.65 mm power width");
        // minTraceWidth stays at 0.20 mm so PowerTraceExpansionSolver can neck down into tight pads
        assert_eq!(srj["minTraceWidth"], 0.20);
        assert_eq!(rep.power_rails_thickened.len(), 2);
        let pte = &srj["_solver_options"]["powerTraceExpansion"];
        assert_eq!(pte["widenInPlaceAtSearchLimit"], true);
        let only = pte["onlyConnectionNames"].as_array().unwrap();
        assert_eq!(only.len(), 2);
        assert!(only.contains(&json!("VBUS")) && only.contains(&json!("+3V3")));
    }

    #[test]
    fn parse_traces_preserves_per_segment_expanded_widths() {
        let b = sample_board();
        let active = vec![0, 1, 2, 3];
        let out = json!({
            "ok": true,
            "traces": [{
                "type": "pcb_trace",
                "connection_name": "VBUS",
                "route": [
                    { "route_type": "wire", "x": 5.0, "y": 10.0, "width": 0.20, "layer": "top" },
                    { "route_type": "wire", "x": 7.0, "y": 10.0, "width": 0.20, "layer": "top" },
                    { "route_type": "wire", "x": 23.0, "y": 10.0, "width": 0.60, "layer": "top" },
                    { "route_type": "wire", "x": 25.0, "y": 10.0, "width": 0.20, "layer": "top" }
                ]
            }]
        });
        let parsed = parse_traces_mapped(&out, &b, &["VBUS".into()], None, &active, true);
        let r = parsed[0].1.as_ref().unwrap();
        assert_eq!(r.tracks.len(), 3);
        assert_eq!(r.track_widths, vec![0.20, 0.60, 0.20]);
    }
}
