//! `outline_report(board)` MCP tool: analyzes a `.kicad_pcb`'s `Edge.Cuts` geometry so agents can
//! inspect closed faces, inner holes, micron gaps, self-intersections, bounding boxes, and arc radii
//! instead of relying on text/paren checks.
use super::sexpr::{forms, parse, Sx};
use serde_json::{json, Value};
use std::path::Path;

#[derive(Clone, Copy, Debug)]
struct Pt { x: f64, y: f64 }

impl Pt {
    fn dist(self, o: Pt) -> f64 { ((self.x - o.x).powi(2) + (self.y - o.y).powi(2)).sqrt() }
}

#[derive(Clone, Debug)]
struct ArcInfo {
    start: Pt,
    mid: Pt,
    end: Pt,
    center: Pt,
    radius_mm: f64,
}

fn num(s: &str) -> f64 { s.trim().parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(0.0) }
fn pt_of(x: &Sx) -> Pt { Pt { x: num(x.arg(0)), y: num(x.arg(1)) } }
fn round4(v: f64) -> f64 { (v * 10_000.0).round() / 10_000.0 }
fn round2(v: f64) -> f64 { (v * 100.0).round() / 100.0 }

/// Circumcircle of 3 points (start, mid, end) -> (center, radius), or None if collinear.
fn arc_circle(a: Pt, b: Pt, c: Pt) -> Option<(Pt, f64)> {
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    if d.abs() < 1e-12 { return None }
    let a2 = a.x * a.x + a.y * a.y;
    let b2 = b.x * b.x + b.y * b.y;
    let c2 = c.x * c.x + c.y * c.y;
    let ux = (a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d;
    let uy = (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d;
    let center = Pt { x: ux, y: uy };
    Some((center, center.dist(a)))
}

/// Tessellate a KiCad `gr_arc` (start, mid, end) into a polyline.
fn tessellate_arc(a: Pt, b: Pt, c: Pt) -> (Vec<Pt>, Option<ArcInfo>) {
    let Some((ctr, r)) = arc_circle(a, b, c) else { return (vec![a, b, c], None) };
    let ang = |p: Pt| (p.y - ctr.y).atan2(p.x - ctr.x);
    let (a0, am, a1) = (ang(a), ang(b), ang(c));
    let norm = |t: f64| t.rem_euclid(std::f64::consts::TAU);
    let ccw_to_m = norm(am - a0);
    let ccw_to_1 = norm(a1 - a0);
    let sweep = if ccw_to_m <= ccw_to_1 { ccw_to_1 } else { -(std::f64::consts::TAU - ccw_to_1) };
    let steps = ((sweep.abs() * r / 0.25).ceil() as usize).clamp(8, 96);
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = a0 + sweep * (i as f64 / steps as f64);
        pts.push(Pt { x: ctr.x + r * t.cos(), y: ctr.y + r * t.sin() });
    }
    pts[0] = a;
    if let Some(last) = pts.last_mut() { *last = c; }
    (pts, Some(ArcInfo { start: a, mid: b, end: c, center: ctr, radius_mm: r }))
}

fn tessellate_circle(ctr: Pt, end: Pt) -> Vec<Pt> {
    let r = ctr.dist(end);
    let steps = ((std::f64::consts::TAU * r / 0.25).ceil() as usize).clamp(24, 128);
    (0..steps).map(|i| {
        let t = std::f64::consts::TAU * (i as f64 / steps as f64);
        Pt { x: ctr.x + r * t.cos(), y: ctr.y + r * t.sin() }
    }).collect()
}

fn signed_area(pts: &[Pt]) -> f64 {
    if pts.len() < 3 { return 0.0 }
    let mut s = 0.0;
    for i in 0..pts.len() {
        let j = (i + 1) % pts.len();
        s += pts[i].x * pts[j].y - pts[j].x * pts[i].y;
    }
    0.5 * s
}

fn perimeter(pts: &[Pt]) -> f64 {
    if pts.len() < 2 { return 0.0 }
    (0..pts.len()).map(|i| pts[i].dist(pts[(i + 1) % pts.len()])).sum()
}

fn bbox_of(pts: &[Pt]) -> [f64; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in pts { x0 = x0.min(p.x); y0 = y0.min(p.y); x1 = x1.max(p.x); y1 = y1.max(p.y); }
    if !x0.is_finite() { [0.0; 4] } else { [round4(x0), round4(y0), round4(x1), round4(y1)] }
}

fn point_in_poly(p: Pt, poly: &[Pt]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 { return false }
    let mut j = n - 1;
    for i in 0..n {
        let (pi, pj) = (poly[i], poly[j]);
        if ((pi.y > p.y) != (pj.y > p.y))
            && (p.x < (pj.x - pi.x) * (p.y - pi.y) / (pj.y - pi.y + 1e-30) + pi.x)
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Proper segment-segment intersection (excluding shared endpoints within `eps`).
fn seg_intersect(a1: Pt, a2: Pt, b1: Pt, b2: Pt) -> Option<Pt> {
    let eps = 1e-6;
    if a1.dist(b1) < eps || a1.dist(b2) < eps || a2.dist(b1) < eps || a2.dist(b2) < eps { return None }
    let (dx1, dy1) = (a2.x - a1.x, a2.y - a1.y);
    let (dx2, dy2) = (b2.x - b1.x, b2.y - b1.y);
    let denom = dx1 * dy2 - dy1 * dx2;
    if denom.abs() < 1e-12 { return None }
    let t = ((b1.x - a1.x) * dy2 - (b1.y - a1.y) * dx2) / denom;
    let u = ((b1.x - a1.x) * dy1 - (b1.y - a1.y) * dx1) / denom;
    if t > 1e-5 && t < 1.0 - 1e-5 && u > 1e-5 && u < 1.0 - 1e-5 {
        Some(Pt { x: a1.x + t * dx1, y: a1.y + t * dy1 })
    } else {
        None
    }
}

/// Chain open polylines into closed loops and remaining open chains within `tol_mm`.
fn chain_polylines(chains_in: &[Vec<Pt>], tol_mm: f64) -> (Vec<Vec<Pt>>, Vec<Vec<Pt>>) {
    let mut rem: Vec<Vec<Pt>> = chains_in.iter().filter(|c| c.len() >= 2).cloned().collect();
    let mut closed = Vec::new();
    let mut open = Vec::new();
    while let Some(mut cur) = rem.pop() {
        loop {
            let Some(&first) = cur.first() else { break };
            let Some(&last) = cur.last() else { break };
            if cur.len() >= 3 && first.dist(last) <= tol_mm {
                cur.pop();
                closed.push(cur);
                break;
            }
            // Find closest remaining chain endpoint to `last`
            let mut best: Option<(usize, bool, f64)> = None;
            for (i, c) in rem.iter().enumerate() {
                let d0 = last.dist(c[0]);
                if d0 <= tol_mm && best.map_or(true, |b| d0 < b.2) { best = Some((i, false, d0)); }
                let d1 = last.dist(*c.last().unwrap());
                if d1 <= tol_mm && best.map_or(true, |b| d1 < b.2) { best = Some((i, true, d1)); }
            }
            if let Some((idx, rev, _)) = best {
                let mut next = rem.swap_remove(idx);
                if rev { next.reverse(); }
                cur.extend_from_slice(&next[1..]);
                continue;
            }
            // Try prepending to `first`
            let mut best_front: Option<(usize, bool, f64)> = None;
            for (i, c) in rem.iter().enumerate() {
                let d1 = first.dist(*c.last().unwrap());
                if d1 <= tol_mm && best_front.map_or(true, |b| d1 < b.2) { best_front = Some((i, false, d1)); }
                let d0 = first.dist(c[0]);
                if d0 <= tol_mm && best_front.map_or(true, |b| d0 < b.2) { best_front = Some((i, true, d0)); }
            }
            if let Some((idx, rev, _)) = best_front {
                let mut prev = rem.swap_remove(idx);
                if rev { prev.reverse(); }
                prev.extend_from_slice(&cur[1..]);
                cur = prev;
                continue;
            }
            open.push(cur);
            break;
        }
    }
    (closed, open)
}

/// Endpoint join tolerance in microns when the caller names none: the tool's default, and what Backplane's own check of a saved board uses.
pub const SNAP_UM: f64 = 10.0;

/// Analyze a `.kicad_pcb`'s `Edge.Cuts` bytes and return a structured geometry report.
/// `unread_edge_items` counts what is drawn on `Edge.Cuts` that this analysis does not read: a Bezier curve (`gr_curve`) and any
/// shape inside a footprint. KiCad takes those as part of the board edge, so when the count is not zero the faces and gaps here are
/// not the whole outline, and a reader must not take them for it.
pub fn analyze(bytes: &[u8], snap_um: f64) -> Result<Value, String> {
    let snap_um = snap_um.clamp(0.5, 500.0);
    let Some(top_forms) = forms(bytes) else { return Err("board file is incomplete or has unbalanced parentheses".into()) };

    let mut closed_loops: Vec<Vec<Pt>> = Vec::new();
    let mut raw_chains: Vec<Vec<Pt>> = Vec::new();
    let mut arcs: Vec<ArcInfo> = Vec::new();
    let mut item_count = 0usize;
    let mut unread = 0usize;

    for f in top_forms {
        let sx = parse(f);
        let name = sx.name();
        if name == "gr_curve" && sx.attr("layer") == "Edge.Cuts" { unread += 1; }
        if matches!(name, "footprint" | "module") {
            unread += sx.args().iter().filter(|c| c.name().starts_with("fp_") && c.name() != "fp_text" && c.attr("layer") == "Edge.Cuts").count();
        }
        if !matches!(name, "gr_line" | "gr_arc" | "gr_rect" | "gr_circle" | "gr_poly") { continue }
        if sx.attr("layer") != "Edge.Cuts" { continue }
        item_count += 1;
        match name {
            "gr_line" => {
                let a = pt_of(sx.get("start"));
                let b = pt_of(sx.get("end"));
                if a.dist(b) > 1e-9 { raw_chains.push(vec![a, b]); }
            }
            "gr_arc" => {
                let (pts, info) = tessellate_arc(pt_of(sx.get("start")), pt_of(sx.get("mid")), pt_of(sx.get("end")));
                if pts.len() >= 2 { raw_chains.push(pts); }
                if let Some(i) = info { arcs.push(i); }
            }
            "gr_rect" => {
                let a = pt_of(sx.get("start"));
                let b = pt_of(sx.get("end"));
                closed_loops.push(vec![a, Pt { x: b.x, y: a.y }, b, Pt { x: a.x, y: b.y }]);
            }
            "gr_circle" => {
                let ctr = pt_of(sx.get("center"));
                let end = pt_of(sx.get("end"));
                let r = ctr.dist(end);
                if r > 1e-6 {
                    closed_loops.push(tessellate_circle(ctr, end));
                    arcs.push(ArcInfo { start: end, mid: end, end, center: ctr, radius_mm: r });
                }
            }
            "gr_poly" => {
                let pts: Vec<Pt> = sx.get("pts").args().iter().filter(|c| c.name() == "xy").map(pt_of).collect();
                if pts.len() >= 3 { closed_loops.push(pts); }
            }
            _ => {}
        }
    }

    // First try tight 1 µm snap to detect micron-scale seams, then fall back to `snap_um`.
    let (c_tight, open_tight) = chain_polylines(&raw_chains, 0.001);
    let (joined_closed, open_chains, snap_used_um) = if open_tight.is_empty() || snap_um <= 1.0 {
        (c_tight, open_tight.clone(), 1.0)
    } else {
        let (c_snap, o_snap) = chain_polylines(&raw_chains, snap_um / 1000.0);
        (c_snap, o_snap, snap_um)
    };
    closed_loops.extend(joined_closed);

    // Record micron seams closed between 1 µm and `snap_um`
    let mut micron_seams = Vec::new();
    if snap_used_um > 1.0 {
        for c in &open_tight {
            if let (Some(&a), Some(&b)) = (c.first(), c.last()) {
                let d_um = a.dist(b) * 1000.0;
                if d_um > 1.0 && d_um <= snap_used_um {
                    micron_seams.push(json!({
                        "from": [round4(a.x), round4(a.y)],
                        "to": [round4(b.x), round4(b.y)],
                        "distance_um": round2(d_um),
                    }));
                }
            }
        }
    }

    // Remaining open gaps
    let mut gaps = Vec::new();
    for c in &open_chains {
        if let (Some(&a), Some(&b)) = (c.first(), c.last()) {
            gaps.push(json!({
                "from": [round4(a.x), round4(a.y)],
                "to": [round4(b.x), round4(b.y)],
                "distance_um": round2(a.dist(b) * 1000.0),
                "vertices": c.len(),
            }));
        }
    }

    // Nest closed loops into outer faces + holes (by containment depth)
    let mut loop_info: Vec<(usize, f64)> = closed_loops.iter().enumerate()
        .map(|(i, p)| (i, signed_area(p).abs()))
        .collect();
    loop_info.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let mut parent: Vec<Option<usize>> = vec![None; closed_loops.len()];
    for &(idx, area) in &loop_info {
        let Some(&probe) = closed_loops[idx].first() else { continue };
        for &(cand, cand_area) in &loop_info {
            if cand != idx && cand_area > area && point_in_poly(probe, &closed_loops[cand]) {
                parent[idx] = Some(cand);
            }
        }
    }

    let mut faces = Vec::new();
    for &(idx, area) in &loop_info {
        let mut depth = 0usize;
        let mut cur = parent[idx];
        while let Some(p) = cur { depth += 1; cur = parent[p]; }
        if depth % 2 != 0 { continue } // hole, attached to its outer face below
        let poly = &closed_loops[idx];
        let mut holes = Vec::new();
        for &(h_idx, h_area) in &loop_info {
            if parent[h_idx] == Some(idx) {
                let hp = &closed_loops[h_idx];
                holes.push(json!({
                    "area_mm2": round4(h_area),
                    "perimeter_mm": round4(perimeter(hp)),
                    "bbox": bbox_of(hp),
                    "vertices": hp.len(),
                }));
            }
        }
        faces.push(json!({
            "area_mm2": round4(area),
            "perimeter_mm": round4(perimeter(poly)),
            "bbox": bbox_of(poly),
            "vertices": poly.len(),
            "holes": holes,
        }));
    }

    // Self-intersections across all closed-loop segments (capped at 32)
    let mut segs: Vec<(usize, usize, Pt, Pt)> = Vec::new();
    for (li, poly) in closed_loops.iter().enumerate() {
        for si in 0..poly.len() {
            segs.push((li, si, poly[si], poly[(si + 1) % poly.len()]));
        }
    }
    let mut self_intersections = Vec::new();
    'outer: for i in 0..segs.len() {
        let (li, si, a1, a2) = segs[i];
        let n_i = closed_loops[li].len();
        for j in (i + 1)..segs.len() {
            let (lj, sj, b1, b2) = segs[j];
            if li == lj && (sj == si + 1 || (si == 0 && sj + 1 == n_i)) { continue }
            if let Some(hit) = seg_intersect(a1, a2, b1, b2) {
                self_intersections.push(json!({
                    "at": [round4(hit.x), round4(hit.y)],
                    "loop_a": li,
                    "loop_b": lj,
                }));
                if self_intersections.len() >= 32 { break 'outer }
            }
        }
    }

    let min_radius_mm = arcs.iter().map(|a| a.radius_mm).fold(f64::INFINITY, f64::min);
    let arc_rows: Vec<Value> = arcs.iter().take(64).map(|a| json!({
        "radius_mm": round4(a.radius_mm),
        "center": [round4(a.center.x), round4(a.center.y)],
        "start": [round4(a.start.x), round4(a.start.y)],
        "mid": [round4(a.mid.x), round4(a.mid.y)],
        "end": [round4(a.end.x), round4(a.end.y)],
    })).collect();

    Ok(json!({
        "edge_cuts_items": item_count,
        "unread_edge_items": unread,
        "snap_um_used": snap_used_um,
        "face_count": faces.len(),
        "faces": faces,
        "micron_seams": micron_seams,
        "open_gaps": gaps,
        "self_intersections": self_intersections,
        "min_radius_mm": if min_radius_mm.is_finite() { json!(round4(min_radius_mm)) } else { Value::Null },
        "arc_count": arcs.len(),
        "arcs": arc_rows,
    }))
}

pub fn def() -> Value {
    json!({
        "name": "outline_report",
        "description": "Analyze a KiCad board's Edge.Cuts geometry: returns closed outer faces with areas and bounding boxes, inner holes, open gaps (with snap tolerance), micron seams, self-intersections, and arc radii (min_radius_mm + per-arc summary). Call after any outline edit to verify geometry visually and numerically.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "board": { "type": "string", "description": "Path to the .kicad_pcb file (absolute or relative to the project root)" },
                "snap_um": { "type": "number", "description": "Endpoint join tolerance in microns (default 10.0, range 0.5..500)" }
            },
            "required": ["board"]
        }
    })
}

pub fn call(cwd: &str, a: &Value) -> (bool, Value) {
    let raw = a.get("board").and_then(Value::as_str).unwrap_or("").trim();
    if raw.is_empty() { return (false, json!({"error": "board path is required"})) }
    let p = Path::new(raw);
    let full = if p.is_absolute() || cwd.is_empty() { p.to_path_buf() } else { Path::new(cwd).join(p) };
    let bytes = match std::fs::read(&full) {
        Ok(b) => b,
        Err(e) => return (false, json!({"error": format!("could not read {}: {e}", full.display())})),
    };
    let snap = a.get("snap_um").and_then(Value::as_f64).unwrap_or(SNAP_UM);
    match analyze(&bytes, snap) {
        Ok(mut v) => { v["board"] = json!(full.to_string_lossy()); (true, v) }
        Err(e) => (false, json!({"error": e})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_outer_face_with_inner_aperture_and_arcs() {
        let pcb = r#"(kicad_pcb (version 20260206)
            (gr_rect (start 0 0) (end 40 30) (layer "Edge.Cuts"))
            (gr_rect (start 10 10) (end 20 20) (layer "Edge.Cuts"))
            (gr_arc (start 5 0) (mid 8.535534 1.464466) (end 10 5) (layer "Edge.Cuts"))
        )"#;
        let r = analyze(pcb.as_bytes(), 10.0).unwrap();
        assert_eq!(r["face_count"], 1);
        assert_eq!(r["faces"][0]["area_mm2"], 1200.0);
        assert_eq!(r["faces"][0]["holes"].as_array().unwrap().len(), 1);
        assert_eq!(r["faces"][0]["holes"][0]["area_mm2"], 100.0);
        assert_eq!(r["self_intersections"].as_array().unwrap().len(), 0);
        assert!((r["min_radius_mm"].as_f64().unwrap() - 5.0).abs() < 0.01);
    }

    #[test]
    fn micron_gap_is_reported_and_snapped_at_10um() {
        let pcb = r#"(kicad_pcb (version 20261031)
            (gr_line (start 0 0) (end 10 0) (layer "Edge.Cuts"))
            (gr_line (start 10 0) (end 10 10) (layer "Edge.Cuts"))
            (gr_line (start 10 10) (end 0 10) (layer "Edge.Cuts"))
            (gr_line (start 0 10) (end 0.0025 0) (layer "Edge.Cuts"))
        )"#;
        let r = analyze(pcb.as_bytes(), 10.0).unwrap();
        assert_eq!(r["face_count"], 1);
        assert_eq!(r["snap_um_used"], 10.0);
        assert_eq!(r["open_gaps"].as_array().unwrap().len(), 0);
        assert_eq!(r["micron_seams"].as_array().unwrap().len(), 1);
        assert!((r["micron_seams"][0]["distance_um"].as_f64().unwrap() - 2.5).abs() < 0.1);
    }

    #[test]
    fn a_curve_or_a_footprint_shape_on_edge_cuts_is_counted_as_unread() {
        let plain = r#"(kicad_pcb (version 20260206)
            (gr_rect (start 0 0) (end 40 30) (layer "Edge.Cuts"))
            (gr_curve (pts (xy 0 0) (xy 1 1) (xy 2 1) (xy 3 0)) (layer "F.SilkS"))
            (footprint "lib:part" (layer "F.Cu") (at 5 5)
                (fp_text reference "J1" (at 0 0) (layer "Edge.Cuts"))
                (fp_line (start 0 0) (end 1 0) (layer "F.SilkS"))
                (pad "1" thru_hole circle (at 0 0) (size 1 1) (drill 0.5) (layers "*.Cu" "Edge.Cuts")))
        )"#;
        let r = analyze(plain.as_bytes(), SNAP_UM).unwrap();
        assert_eq!(r["unread_edge_items"], 0, "a curve on another layer, a footprint's text and its pads are no part of the board edge: {r}");
        assert_eq!(r["face_count"], 1);
        // three lines and a curve that closes them: without the curve the analysis sees an open run, so it says the curve is unread
        let curved = r#"(kicad_pcb (version 20260206)
            (gr_line (start 0 0) (end 10 0) (layer "Edge.Cuts"))
            (gr_line (start 10 0) (end 10 10) (layer "Edge.Cuts"))
            (gr_line (start 10 10) (end 0 10) (layer "Edge.Cuts"))
            (gr_curve (pts (xy 0 10) (xy -3 7) (xy -3 3) (xy 0 0)) (layer "Edge.Cuts"))
        )"#;
        let r = analyze(curved.as_bytes(), SNAP_UM).unwrap();
        assert_eq!(r["unread_edge_items"], 1, "{r}");
        assert_eq!(r["face_count"], 0);
        assert_eq!(r["open_gaps"].as_array().unwrap().len(), 1);
        // an outline drawn inside a footprint: every shape of it on Edge.Cuts is counted, and the analysis itself sees nothing
        let inside = r#"(kicad_pcb (version 20260206)
            (footprint "lib:edge" (layer "F.Cu") (at 5 5)
                (fp_rect (start 0 0) (end 40 30) (layer "Edge.Cuts"))
                (fp_circle (center 5 5) (end 6 5) (layer "Edge.Cuts"))
                (fp_line (start 0 0) (end 1 0) (layer "F.Fab")))
        )"#;
        let r = analyze(inside.as_bytes(), SNAP_UM).unwrap();
        assert_eq!(r["unread_edge_items"], 2, "{r}");
        assert_eq!(r["edge_cuts_items"], 0);
        assert_eq!(r["face_count"], 0);
    }

    #[test]
    fn self_intersection_is_detected() {
        let pcb = r#"(kicad_pcb (version 20260206)
            (gr_poly (pts (xy 0 0) (xy 10 10) (xy 10 0) (xy 0 10)) (layer "Edge.Cuts"))
        )"#;
        let r = analyze(pcb.as_bytes(), 10.0).unwrap();
        let hits = r["self_intersections"].as_array().unwrap();
        assert_eq!(hits.len(), 1, "bowtie crosses at (5,5): {r}");
        assert!((hits[0]["at"][0].as_f64().unwrap() - 5.0).abs() < 0.01);
        assert!((hits[0]["at"][1].as_f64().unwrap() - 5.0).abs() < 0.01);
    }
}
