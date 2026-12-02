//! The starting floorplan, from the board alone (docs/floorplanner.md, "The starting floorplan"): a board with no plan yet is shown with
//! one instead of an empty canvas. Pure: the parsed `.kicad_pcb` (`geom::CachedBoard`: parts, pads per net, copper layers, outline) in,
//! plan JSON out, in the plan file's own shape plus `placements` (component groups, `place.rs`) and `seed: true`.
//!
//! - Component groups: the parts with many pins (ICs, connectors) are anchors; every other part joins the anchor it shares the most
//!   signal nets with (near enough), else the nearest one.
//! - Corridors: the signal nets that run between two groups are one bundle; each bundle of two or more nets is a corridor between the
//!   pads' centres with a 45 degree dogleg, as wide as its nets, on the signal layer where it crosses the least, with a via cluster at
//!   each end when that layer is not the parts' own.
//! - Plane regions: ground gets the ground layers whole; the supply rails share a power layer, each cell of a grid over the board
//!   going to the rail whose pad is nearest along the board (so a region never jumps a cutout).
//!
//! Nothing here is approved: every item is `proposed`, `author: auto`. Laws `plan_seed_*`.
use super::geom::{CachedBoard, CopperLayer};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

const CORRIDOR_COLORS: &[&str] = &["#2fb5a8", "#4f8df5", "#e8a33d", "#57b65a", "#c46ad1", "#9aa0a6", "#e06c5a", "#d4c24a"];
const RAIL_COLORS: &[&str] = &["#c8553d", "#3d6fb8", "#d9913a", "#8f7a5a", "#3fa7a0", "#c46a9a", "#6aa84f", "#8e6bbf", "#b8b04a", "#5f8fa8"];
const GROUND_COLOR: &str = "#4a6a8a";
const GROUP_COLORS: &[&str] = &["#7aa2f7", "#9ece6a", "#e0af68", "#bb9af7", "#7dcfff", "#f7768e", "#73daca", "#c0caf5"];
const MAX_ANCHORS: usize = 28;
const MAX_CORRIDORS: usize = 20;
const MAX_RAILS: usize = 10;
/// The grid the rails are shared out on: cells along the board's longer side.
const GRID: f64 = 88.0;

/// What a net is, by its name (the last part of a hierarchical one).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum NetKind { Ground, Rail, Signal, Unconnected }
pub fn net_kind(name: &str) -> NetKind {
    let last = name.rsplit('/').next().unwrap_or(name);
    let u = last.to_ascii_uppercase();
    if u.is_empty() || u.starts_with("UNCONNECTED-") || u.starts_with("NO_CONNECT") { return NetKind::Unconnected }
    let ground = ["GND", "VSS", "AGND", "DGND", "PGND", "GNDA", "GNDD", "EARTH", "0V"];
    if ground.iter().any(|g| u == *g) || u.starts_with("GND") || u.ends_with("GND") || u.starts_with("VSS") { return NetKind::Ground }
    // a rail's name on a net that only measures or switches it
    if u.contains("SENSE") || ["_EN", "_FB", "_PG", "_MON", "_DET", "_ADC"].iter().any(|x| u.ends_with(x)) { return NetKind::Signal }
    let b = u.as_bytes();
    // +3V3, +5V, -12V, 3V3, 1V8, 12V
    let volts = |s: &[u8]| !s.is_empty() && s[0].is_ascii_digit() && s.iter().any(|c| *c == b'V') && s.iter().all(|c| c.is_ascii_digit() || matches!(c, b'V' | b'.' | b'_' | b'A' | b'D'));
    if (b[0] == b'+' || b[0] == b'-') && b.len() > 1 && (b[1].is_ascii_digit() || b[1] == b'V') { return NetKind::Rail }
    // 3V3, and a name that ends in one (VOUT_5V, SYS_1V8)
    if volts(b) || u.rsplit('_').next().is_some_and(|t| t.len() >= 2 && volts(t.as_bytes())) { return NetKind::Rail }
    let rails = ["VCC", "VDD", "VOUT", "VBUS", "VBAT", "VIN", "VSYS", "VPP", "VAA", "AVDD", "DVDD", "AVCC", "VCORE", "VIO", "VDDIO", "VMOT", "VM", "PWR", "V+", "V-", "VUSB", "VREG"];
    if rails.iter().any(|r| u == *r || u.starts_with(&format!("{r}_")) || u.ends_with(&format!("_{r}"))) || u.starts_with("VCC") || u.starts_with("VDD") || u.starts_with("VBAT") || u.starts_with("VBUS") { return NetKind::Rail }
    NetKind::Signal
}
fn short(name: &str) -> &str { name.rsplit('/').next().unwrap_or(name) }
fn r3(v: f64) -> f64 { (v * 1000.0).round() / 1000.0 }
fn san(s: &str) -> String { s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect::<String>().trim_matches('-').to_string() }
fn centre(b: [f64; 4]) -> [f64; 2] { [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5] }
fn dist(a: [f64; 2], b: [f64; 2]) -> f64 { ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt() }
/// The gap between two boxes (0 when they touch or overlap).
fn box_gap(a: [f64; 4], b: [f64; 4]) -> f64 {
    let dx = (a[0] - b[2]).max(b[0] - a[2]).max(0.0);
    let dy = (a[1] - b[3]).max(b[1] - a[3]).max(0.0);
    (dx * dx + dy * dy).sqrt()
}
fn is_anchor_prefix(r: &str) -> bool {
    let p: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_uppercase();
    matches!(p.as_str(), "U" | "IC" | "J" | "P" | "CN" | "CON" | "X" | "M" | "A" | "MOD" | "USB" | "SW" | "K")
}
/// The part of the names that a bus shares ("DDR_D" of DDR_D0..DDR_D7), when it says something.
pub fn bus_name(nets: &[String]) -> Option<String> {
    let names: Vec<&str> = nets.iter().map(|n| short(n)).filter(|n| !n.starts_with("Net-(")).collect();
    if names.len() < 2 || names.len() * 2 < nets.len() { return None }
    let first = names[0];
    let mut n = first.len();
    for s in &names[1..] { n = n.min(first.bytes().zip(s.bytes()).take_while(|(a, b)| a == b).count()) }
    while n > 0 && !first.is_char_boundary(n) { n -= 1 }
    let p = first[..n].trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '_' | '-' | '[' | '<' | '.' | '+'));
    (p.chars().count() >= 2).then(|| p.to_string())
}
/// A path between two points as a board routes it: straight, a 45 degree leg, straight.
pub fn dogleg(a: [f64; 2], b: [f64; 2]) -> Vec<[f64; 2]> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (ax, ay) = (dx.abs(), dy.abs());
    let mut pts = vec![a];
    if ax > 0.5 && ay > 0.5 && (ax - ay).abs() > 0.5 {
        let run = (ax - ay).abs() * 0.5;
        if ax > ay { pts.push([a[0] + run * dx.signum(), a[1]]); pts.push([b[0] - run * dx.signum(), b[1]]); }
        else { pts.push([a[0], a[1] + run * dy.signum()]); pts.push([b[0], b[1] - run * dy.signum()]); }
    }
    pts.push(b);
    pts.iter().map(|p| [r3(p[0]), r3(p[1])]).collect()
}
fn seg_cross(p: [f64; 2], q: [f64; 2], r: [f64; 2], s: [f64; 2]) -> bool {
    let o = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let (d1, d2, d3, d4) = (o(p, q, r), o(p, q, s), o(r, s, p), o(r, s, q));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}
fn paths_cross(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool { a.windows(2).any(|x| b.windows(2).any(|y| seg_cross(x[0], x[1], y[0], y[1]))) }
fn in_ring(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    let n = ring.len();
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] { inside = !inside }
    }
    inside
}
fn ring_area(r: &[[f64; 2]]) -> f64 { (0..r.len()).map(|i| { let (a, b) = (r[i], r[(i + 1) % r.len()]); a[0] * b[1] - b[0] * a[1] }).sum::<f64>() * 0.5 }

/// The copper layers by what the seed uses them for: (signal layers, ground layers, power layers).
pub fn layer_roles(layers: &[CopperLayer]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let named: Vec<&CopperLayer> = layers.iter().filter(|l| l.role == "power").collect();
    let (mut sig, mut gnd, mut pwr) = (vec![], vec![], vec![]);
    if !named.is_empty() {
        for l in layers {
            if l.role != "power" { sig.push(l.layer.clone()); continue }
            if l.alias.to_ascii_uppercase().contains("GND") { gnd.push(l.layer.clone()) } else { pwr.push(l.layer.clone()) }
        }
        // power layers with no name saying which: the first is ground
        if gnd.is_empty() && pwr.len() > 1 { gnd.push(pwr.remove(0)) }
        return (sig, gnd, pwr)
    }
    let inner: Vec<&CopperLayer> = layers.iter().filter(|l| l.layer.starts_with("In")).collect();
    match inner.len() {
        0 => { sig = layers.iter().map(|l| l.layer.clone()).collect(); }
        1 => { gnd.push(inner[0].layer.clone()); }
        2 => { gnd.push(inner[0].layer.clone()); pwr.push(inner[1].layer.clone()); }
        n => { gnd.push(inner[0].layer.clone()); gnd.push(inner[n - 1].layer.clone()); pwr.push(inner[n / 2].layer.clone()); }
    }
    if sig.is_empty() { sig = layers.iter().filter(|l| !gnd.contains(&l.layer) && !pwr.contains(&l.layer)).map(|l| l.layer.clone()).collect() }
    (sig, gnd, pwr)
}

struct Grid { x0: f64, y0: f64, cell: f64, nx: usize, ny: usize, inside: Vec<bool> }
impl Grid {
    fn new(bbox: [f64; 4], outline: &[Vec<[f64; 2]>]) -> Grid {
        let (w, h) = ((bbox[2] - bbox[0]).max(1.0), (bbox[3] - bbox[1]).max(1.0));
        let cell = (w.max(h) / GRID).max(0.25);
        let (nx, ny) = ((w / cell).ceil() as usize, (h / cell).ceil() as usize);
        let rings: Vec<&Vec<[f64; 2]>> = outline.iter().filter(|r| r.len() >= 3).collect();
        let outer = rings.iter().copied().max_by(|a, b| ring_area(a).abs().partial_cmp(&ring_area(b).abs()).unwrap_or(std::cmp::Ordering::Equal));
        let mut inside = vec![true; nx * ny];
        if let Some(o) = outer {
            for j in 0..ny { for i in 0..nx {
                let p = [bbox[0] + (i as f64 + 0.5) * cell, bbox[1] + (j as f64 + 0.5) * cell];
                inside[j * nx + i] = in_ring(o, p) && !rings.iter().any(|r| !std::ptr::eq(*r, o) && in_ring(r, p));
            } }
        }
        Grid { x0: bbox[0], y0: bbox[1], cell, nx, ny, inside }
    }
    fn cell_of(&self, x: f64, y: f64) -> Option<usize> {
        let (i, j) = (((x - self.x0) / self.cell).floor(), ((y - self.y0) / self.cell).floor());
        (i >= 0.0 && j >= 0.0 && (i as usize) < self.nx && (j as usize) < self.ny).then(|| j as usize * self.nx + i as usize)
    }
    /// The cells of `mask` as polygons: one `[outer, holes...]` per connected piece (4-neighbours), collinear points dropped.
    fn polygons(&self, mask: &[bool]) -> Vec<Vec<Vec<[f64; 2]>>> {
        let (nx, ny) = (self.nx, self.ny);
        let mut seen = vec![false; nx * ny];
        let mut out = vec![];
        for start in 0..nx * ny {
            if !mask[start] || seen[start] { continue }
            let mut comp = vec![false; nx * ny];
            let mut q = VecDeque::from([start]); seen[start] = true; comp[start] = true;
            let mut n = 0usize;
            while let Some(c) = q.pop_front() {
                n += 1;
                let (i, j) = (c % nx, c / nx);
                let mut go = |k: usize| if mask[k] && !seen[k] { seen[k] = true; comp[k] = true; q.push_back(k) };
                if i > 0 { go(c - 1) } if i + 1 < nx { go(c + 1) } if j > 0 { go(c - nx) } if j + 1 < ny { go(c + nx) }
            }
            if n < 2 { continue }
            // boundary edges, the piece on their left; chained into loops
            let at = |i: isize, j: isize| i >= 0 && j >= 0 && (i as usize) < nx && (j as usize) < ny && comp[j as usize * nx + i as usize];
            let mut next: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
            for j in 0..ny { for i in 0..nx {
                if !comp[j * nx + i] { continue }
                let (ii, jj) = (i as isize, j as isize);
                if !at(ii, jj - 1) { next.entry((i, j)).or_default().push((i + 1, j)) }
                if !at(ii + 1, jj) { next.entry((i + 1, j)).or_default().push((i + 1, j + 1)) }
                if !at(ii, jj + 1) { next.entry((i + 1, j + 1)).or_default().push((i, j + 1)) }
                if !at(ii - 1, jj) { next.entry((i, j + 1)).or_default().push((i, j)) }
            } }
            let mut starts: Vec<(usize, usize)> = next.keys().copied().collect();
            starts.sort();
            let mut loops: Vec<Vec<[f64; 2]>> = vec![];
            for s in starts {
                while next.get(&s).is_some_and(|v| !v.is_empty()) {
                    let mut ring = vec![s];
                    let mut cur = s;
                    loop {
                        let Some(n) = next.get_mut(&cur).and_then(|v| v.pop()) else { break };
                        if n == s { break }
                        ring.push(n); cur = n;
                    }
                    let mut pts: Vec<(usize, usize)> = vec![];
                    for k in 0..ring.len() {
                        let (a, b, c) = (ring[(k + ring.len() - 1) % ring.len()], ring[k], ring[(k + 1) % ring.len()]);
                        if !((a.0 == b.0 && b.0 == c.0) || (a.1 == b.1 && b.1 == c.1)) { pts.push(b) }
                    }
                    if pts.len() >= 3 {
                        let ring: Vec<[f64; 2]> = pts.iter().map(|(i, j)| [self.x0 + *i as f64 * self.cell, self.y0 + *j as f64 * self.cell]).collect();
                        let ring = unstair(&ring, self.cell * 0.75);
                        if ring.len() >= 3 { loops.push(ring.iter().map(|p| [r3(p[0]), r3(p[1])]).collect()) }
                    }
                }
            }
            if loops.is_empty() { continue }
            loops.sort_by(|a, b| ring_area(b).abs().partial_cmp(&ring_area(a).abs()).unwrap_or(std::cmp::Ordering::Equal));
            out.push(loops);
        }
        out
    }
}

/// A corridor's path over the board's grid, as a board routes a bus: straight and 45 degree runs, few bends, around the big parts in its way
/// (`cost`: what a cell costs to cross; a cell off the board costs most). None when an end is off the grid.
fn route(grid: &Grid, cost: &[f64], a: [f64; 2], z: [f64; 2]) -> Option<Vec<[f64; 2]>> {
    use std::cmp::Reverse;
    let (start, goal) = (grid.cell_of(a[0], a[1])?, grid.cell_of(z[0], z[1])?);
    if start == goal { return None }
    const DIRS: [(isize, isize); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
    let n = grid.nx * grid.ny;
    let (gi, gj) = ((goal % grid.nx) as f64, (goal / grid.nx) as f64);
    let h = |c: usize| { let (dx, dy) = (((c % grid.nx) as f64 - gi).abs(), ((c / grid.nx) as f64 - gj).abs()); dx.max(dy) + 0.4142 * dx.min(dy) };
    // state: cell * 9 + the direction come by (8 = none yet); costs in thousandths so the heap orders whole numbers
    let mut best = vec![u64::MAX; n * 9];
    let mut from = vec![usize::MAX; n * 9];
    let mut heap = std::collections::BinaryHeap::new();
    best[start * 9 + 8] = 0;
    heap.push(Reverse(((h(start) * 1000.0) as u64, start * 9 + 8)));
    let mut end = None;
    while let Some(Reverse((_, st))) = heap.pop() {
        let (c, d) = (st / 9, st % 9);
        if c == goal { end = Some(st); break }
        let g = best[st];
        let (i, j) = ((c % grid.nx) as isize, (c / grid.nx) as isize);
        for (k, (di, dj)) in DIRS.iter().enumerate() {
            let (x, y) = (i + di, j + dj);
            if x < 0 || y < 0 || x as usize >= grid.nx || y as usize >= grid.ny { continue }
            let to = y as usize * grid.nx + x as usize;
            let step = if di * dj != 0 { 1.4142 } else { 1.0 };
            // a bend costs; a sharp one more
            let turn = if d == 8 { 0.0 } else { let t = (k as isize - d as isize).rem_euclid(8); let t = t.min(8 - t); match t { 0 => 0.0, 1 => 2.5, 2 => 6.0, _ => 20.0 } };
            let ng = g + ((step * (1.0 + cost[to]) + turn) * 1000.0) as u64;
            let ns = to * 9 + k;
            if ng < best[ns] { best[ns] = ng; from[ns] = st; heap.push(Reverse((ng + (h(to) * 1000.0) as u64, ns))) }
        }
    }
    let mut st = end?;
    let mut cells = vec![];
    while st != usize::MAX { cells.push(st / 9); st = from[st] }
    cells.reverse();
    let pt = |c: usize| [grid.x0 + ((c % grid.nx) as f64 + 0.5) * grid.cell, grid.y0 + ((c / grid.nx) as f64 + 0.5) * grid.cell];
    let mut pts: Vec<[f64; 2]> = vec![a];
    for k in 1..cells.len().saturating_sub(1) {
        let (p, c, q) = (cells[k - 1] as isize, cells[k] as isize, cells[k + 1] as isize);
        if c - p != q - c { pts.push(pt(cells[k])) }
    }
    pts.push(z);
    // the ends are the pads' own centres, not cell centres: a bend within a cell of an end only kinks
    if pts.len() > 2 && dist(pts[0], pts[1]) < grid.cell * 1.5 { pts.remove(1); }
    if pts.len() > 2 && dist(pts[pts.len() - 1], pts[pts.len() - 2]) < grid.cell * 1.5 { pts.remove(pts.len() - 2); }
    Some(pts.iter().map(|p| [r3(p[0]), r3(p[1])]).collect())
}

/// A ring of grid steps as the outline it stands for: the points within `tol` of the line between their neighbours kept go (Douglas-Peucker,
/// from the ring's two far ends), so a diagonal border is one edge and not a staircase.
fn unstair(ring: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    if ring.len() < 5 { return ring.to_vec() }
    let far = (1..ring.len()).max_by(|a, b| dist(ring[0], ring[*a]).partial_cmp(&dist(ring[0], ring[*b])).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(ring.len() / 2);
    fn dp(pts: &[[f64; 2]], tol: f64, out: &mut Vec<[f64; 2]>) {
        let (a, b) = (pts[0], pts[pts.len() - 1]);
        let len = dist(a, b).max(1e-9);
        let (mut worst, mut at) = (0.0f64, 0usize);
        for (i, p) in pts.iter().enumerate().skip(1).take(pts.len().saturating_sub(2)) {
            let d = ((b[0] - a[0]) * (a[1] - p[1]) - (a[0] - p[0]) * (b[1] - a[1])).abs() / len;
            if d > worst { worst = d; at = i }
        }
        if worst > tol { dp(&pts[..=at], tol, out); dp(&pts[at..], tol, out) } else { out.push(a) }
    }
    let mut out = vec![];
    dp(&ring[..=far], tol, &mut out);
    let mut back: Vec<[f64; 2]> = ring[far..].to_vec(); back.push(ring[0]);
    dp(&back, tol, &mut out);
    out
}

/// The starting floorplan of a board. Empty (`{}`-like, no items) for a board with no parts.
pub fn seed(b: &CachedBoard) -> Value {
    let g = &b.geom;
    let diag = dist([g.bbox[0], g.bbox[1]], [g.bbox[2], g.bbox[3]]).max(1.0);
    let boxes: HashMap<&str, [f64; 4]> = g.parts.iter().map(|p| (p.r.as_str(), p.b)).collect();
    // nets in a stable order
    let nets: BTreeMap<&str, &Vec<(String, f64, f64)>> = b.pad_nets.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let kinds: HashMap<&str, NetKind> = nets.keys().map(|n| (*n, net_kind(n))).collect();
    let signal = |n: &str| kinds.get(n) == Some(&NetKind::Signal);

    // ---- anchors and component groups ----
    let mut pads: HashMap<&str, usize> = HashMap::new();
    let mut signets: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (n, ps) in &nets { for (r, _, _) in ps.iter() {
        *pads.entry(r.as_str()).or_default() += 1;
        if signal(n) && ps.len() >= 2 { signets.entry(r.as_str()).or_default().insert(n); }
    } }
    let mut anchors: Vec<&str> = boxes.keys().copied().filter(|r| {
        let (p, s) = (pads.get(r).copied().unwrap_or(0), signets.get(r).map_or(0, HashSet::len));
        s >= 6 || (is_anchor_prefix(r) && p >= 4)
    }).collect();
    anchors.sort_by(|a, b| pads.get(b).cmp(&pads.get(a)).then(natural(a).cmp(&natural(b))));
    anchors.truncate(MAX_ANCHORS);
    if anchors.is_empty() { if let Some(r) = boxes.keys().copied().max_by(|a, b| pads.get(a).cmp(&pads.get(b)).then(natural(b).cmp(&natural(a)))) { anchors.push(r) } }
    anchors.sort_by_key(|a| natural(a));
    let anchor_ix: HashMap<&str, usize> = anchors.iter().enumerate().map(|(i, r)| (*r, i)).collect();
    let reach = (diag * 0.15).max(8.0);
    let mut member: HashMap<&str, usize> = anchor_ix.clone();
    let mut refs: Vec<&str> = boxes.keys().copied().filter(|r| !anchor_ix.contains_key(r)).collect();
    refs.sort_by_key(|a| natural(a));
    for r in &refs {
        let bx = boxes[r];
        let mut score = vec![0.0f64; anchors.len()];
        for n in signets.get(r).into_iter().flatten() {
            let ps = nets[n];
            let w = 1.0 / (ps.len().max(2) - 1) as f64;
            let mut hit: HashSet<usize> = HashSet::new();
            for (o, _, _) in ps.iter() { if let Some(i) = anchor_ix.get(o.as_str()) { hit.insert(*i); } }
            for i in hit { score[i] += w }
        }
        let mut best: Option<(usize, f64)> = None;
        for (i, a) in anchors.iter().enumerate() {
            let d = box_gap(bx, boxes[a]);
            if d > reach { continue }
            // a shared net pulls; with none, the nearest within a short reach (a decoupling capacitor shares only rails)
            let v = if score[i] > 0.0 { 10.0 + score[i] / (1.0 + d / 10.0) } else if d <= reach * 0.5 { 1.0 / (1.0 + d) } else { continue };
            if best.map_or(true, |(_, bv)| v > bv) { best = Some((i, v)) }
        }
        if let Some((i, _)) = best { member.insert(r, i); }
    }
    // a part that stretches its group's region over its neighbours goes to the group it lies in or beside: each move must make the
    // regions' area smaller by a good part of the group's own (a part that only shares rails with its anchor moves for less)
    for _ in 0..3 {
        let mut moved = false;
        for r in &refs {
            let Some(&i) = member.get(r) else { continue };
            let bx = boxes[r];
            let area = |b: Option<[f64; 4]>| b.map_or(0.0, |b| (b[2] - b[0]) * (b[3] - b[1]));
            let without = |g: usize| -> Option<[f64; 4]> {
                let mut bb: Option<[f64; 4]> = None;
                for (o, k) in &member { if *k == g && o != r { let x = boxes[o]; bb = Some(bb.map_or(x, |b| [b[0].min(x[0]), b[1].min(x[1]), b[2].max(x[2]), b[3].max(x[3])])) } }
                bb
            };
            let with = |b: Option<[f64; 4]>| b.map_or(bx, |b| [b[0].min(bx[0]), b[1].min(bx[1]), b[2].max(bx[2]), b[3].max(bx[3])]);
            let own = without(i);
            let saved = area(Some(with(own))) - area(own);
            let bound = signets.get(r).is_some_and(|ns| ns.iter().any(|n| nets[n].iter().any(|(o, _, _)| o == anchors[i])));
            let need = area(Some(with(own))) * if bound { 0.45 } else { 0.2 };
            if saved < need.max(2.0) { continue }
            let mut best: Option<(usize, f64)> = None;
            for j in 0..anchors.len() {
                if j == i { continue }
                let o = without(j);
                let grow = area(Some(with(o))) - area(o);
                if grow < saved * 0.5 && best.map_or(true, |(_, g)| grow < g) { best = Some((j, grow)) }
            }
            if let Some((j, _)) = best { member.insert(r, j); moved = true }
        }
        if !moved { break }
    }
    // a group that lies mostly inside another is part of it (a relay bank, a key matrix, an IC beside its connector): the fewer parts join
    // the more, until the regions stand apart
    let bounds_of = |member: &HashMap<&str, usize>, n: usize| -> Vec<Option<[f64; 4]>> {
        let mut bb: Vec<Option<[f64; 4]>> = vec![None; n];
        for (r, i) in member { let x = boxes[r]; bb[*i] = Some(bb[*i].map_or(x, |b| [b[0].min(x[0]), b[1].min(x[1]), b[2].max(x[2]), b[3].max(x[3])])) }
        bb
    };
    for _ in 0..anchors.len() {
        let bb = bounds_of(&member, anchors.len());
        let mut size = vec![0usize; anchors.len()];
        for i in member.values() { size[*i] += 1 }
        let area = |b: [f64; 4]| ((b[2] - b[0]) * (b[3] - b[1])).max(1e-6);
        let mut best: Option<(usize, usize, f64)> = None;
        for i in 0..anchors.len() { for j in 0..anchors.len() {
            let (Some(a), Some(c)) = (bb[i], bb[j]) else { continue };
            // i joins j: i is the lesser (fewer parts, then fewer pads, then the later name)
            if i == j || (size[i], pads.get(anchors[i]).copied().unwrap_or(0), std::cmp::Reverse(i)) >= (size[j], pads.get(anchors[j]).copied().unwrap_or(0), std::cmp::Reverse(j)) { continue }
            let (w, h) = (a[2].min(c[2]) - a[0].max(c[0]), a[3].min(c[3]) - a[1].max(c[1]));
            if w <= 0.0 || h <= 0.0 { continue }
            let f = w * h / area(a);
            if f > 0.4 && best.map_or(true, |(_, _, bf)| f > bf) { best = Some((i, j, f)) }
        } }
        let Some((i, j, _)) = best else { break };
        for v in member.values_mut() { if *v == i { *v = j } }
    }
    {
        let mut size = vec![0usize; anchors.len()];
        for i in member.values() { size[*i] += 1 }
        let mut map = vec![usize::MAX; anchors.len()];
        let mut kept = vec![];
        for (i, a) in anchors.iter().enumerate() { if size[i] > 0 { map[i] = kept.len(); kept.push(*a) } }
        for v in member.values_mut() { *v = map[*v] }
        anchors = kept;
    }
    let mut placements = vec![];
    let mut group_parts: Vec<Vec<&str>> = vec![vec![]; anchors.len()];
    for (r, i) in &member { group_parts[*i].push(r) }
    for (i, a) in anchors.iter().enumerate() {
        let ps = &mut group_parts[i];
        ps.sort_by_key(|r| (*r != *a, natural(r)));
        let mut bb = boxes[a];
        for r in ps.iter() { let x = boxes[r]; bb = [bb[0].min(x[0]), bb[1].min(x[1]), bb[2].max(x[2]), bb[3].max(x[3])] }
        let pad = 0.6;
        placements.push(json!({"id": format!("pg-{}", san(a)), "name": a, "anchor": a, "color": GROUP_COLORS[i % GROUP_COLORS.len()], "parts": ps,
            "bounds": [r3(bb[0] - pad), r3(bb[1] - pad), r3(bb[2] + pad), r3(bb[3] + pad)], "locked": false, "status": "proposed", "author": "auto"}));
    }

    // ---- bundles between groups ----
    let gcentre: Vec<[f64; 2]> = anchors.iter().map(|a| centre(boxes[a])).collect();
    let mut bundles: BTreeMap<(usize, usize), Vec<&str>> = BTreeMap::new();
    for (n, ps) in &nets {
        if !signal(n) || ps.len() < 2 { continue }
        let mut gs: Vec<usize> = ps.iter().filter_map(|(r, _, _)| member.get(r.as_str()).copied()).collect::<HashSet<_>>().into_iter().collect();
        gs.sort();
        if gs.len() < 2 || gs.len() > 8 { continue }
        // the net's groups joined as a tree, shortest edges first (Prim)
        let mut inn = vec![gs[0]];
        while inn.len() < gs.len() {
            let mut best: Option<(usize, usize, f64)> = None;
            for a in &inn { for c in gs.iter().filter(|c| !inn.contains(c)) {
                let d = dist(gcentre[*a], gcentre[*c]);
                if best.map_or(true, |(_, _, bd)| d < bd) { best = Some((*a, *c, d)) }
            } }
            let Some((a, c, _)) = best else { break };
            bundles.entry((a.min(c), a.max(c))).or_default().push(n);
            inn.push(c);
        }
    }
    let mut bl: Vec<((usize, usize), Vec<&str>)> = bundles.into_iter().collect();
    let min_nets = if bl.iter().any(|(_, v)| v.len() >= 2) { 2 } else { 1 };
    bl.retain(|(_, v)| v.len() >= min_nets);
    bl.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    bl.truncate(MAX_CORRIDORS);

    let (sig_layers, gnd_layers, pwr_layers) = layer_roles(&g.copper_layers);
    let grid = Grid::new(g.bbox, &g.outline);
    // what a corridor pays to cross a cell: off the board most, a big part much (its own ends' anchors are free below)
    let big: Vec<(&str, [f64; 4])> = g.parts.iter().filter(|p| (p.b[2] - p.b[0]) * (p.b[3] - p.b[1]) >= 9.0).map(|p| (p.r.as_str(), p.b)).collect();
    let cell_cost = |skip: [&str; 2]| -> Vec<f64> {
        let mut c: Vec<f64> = grid.inside.iter().map(|i| if *i { 0.0 } else { 12.0 }).collect();
        for (r, b) in &big {
            if skip.contains(r) { continue }
            let (i0, j0) = ((((b[0] - grid.x0) / grid.cell).floor().max(0.0)) as usize, (((b[1] - grid.y0) / grid.cell).floor().max(0.0)) as usize);
            let (i1, j1) = ((((b[2] - grid.x0) / grid.cell).ceil() as usize).min(grid.nx), (((b[3] - grid.y0) / grid.cell).ceil() as usize).min(grid.ny));
            for j in j0..j1 { for i in i0..i1 { c[j * grid.nx + i] += 6.0 } }
        }
        c
    };
    let side_of: HashMap<&str, &str> = g.parts.iter().map(|p| (p.r.as_str(), p.s)).collect();
    let mut groups = vec![];
    let mut corridors = vec![];
    let mut placed: Vec<(String, Vec<[f64; 2]>, usize)> = vec![];
    let mut used_layers: Vec<String> = vec![];
    // the cells the corridors placed so far run over: the next one runs beside them, not on top
    let mut taken = vec![0.0f64; grid.nx * grid.ny];
    for (k, ((ga, gb), ns)) in bl.iter().enumerate() {
        let set: HashSet<&str> = ns.iter().copied().collect();
        let end = |gi: usize| -> [f64; 2] {
            let (mut sx, mut sy, mut c) = (0.0, 0.0, 0.0);
            for n in &set { for (r, x, y) in nets[n].iter() { if member.get(r.as_str()) == Some(&gi) { sx += x; sy += y; c += 1.0 } } }
            if c > 0.0 { [sx / c, sy / c] } else { gcentre[gi] }
        };
        let (a, z) = (end(*ga), end(*gb));
        let mut cost = cell_cost([anchors[*ga], anchors[*gb]]);
        for (c, u) in cost.iter_mut().zip(&taken) { *c += u }
        let path = route(&grid, &cost, a, z).filter(|p| p.len() <= 12).unwrap_or_else(|| dogleg(a, z));
        let width = r3((ns.len() as f64 * 0.45).clamp(1.2, (diag * 0.06).max(1.6)));
        // the layer where it crosses the fewest nets already placed, then the least used
        let layer = sig_layers.iter().min_by_key(|l| {
            let cross: usize = placed.iter().filter(|(pl, pp, _)| pl == *l && paths_cross(pp, &path)).map(|(_, _, n)| *n).sum();
            let load: usize = placed.iter().filter(|(pl, _, _)| pl == *l).map(|(_, _, n)| *n).sum();
            (cross, load)
        }).cloned().unwrap_or_else(|| "F.Cu".into());
        let names: Vec<String> = { let mut v: Vec<String> = ns.iter().map(|n| n.to_string()).collect(); v.sort_by_key(|n| natural(n)); v };
        let (ra, rb) = (anchors[*ga], anchors[*gb]);
        let name = bus_name(&names).map(|p| format!("{p} · {ra}–{rb}")).unwrap_or_else(|| format!("{ra}–{rb}"));
        let gid = format!("g-{}-{}", san(ra), san(rb));
        // a via cluster at each end whose parts are not on the corridor's layer
        let mut vias: Vec<[f64; 2]> = vec![];
        for (p, q, anchor) in [(path[0], path[1], ra), (path[path.len() - 1], path[path.len() - 2], rb)] {
            let own = if side_of.get(anchor) == Some(&"B") { "B.Cu" } else { "F.Cu" };
            if layer == own { continue }
            let len = dist(p, q).max(1e-6);
            let (ux, uy) = ((q[0] - p[0]) / len, (q[1] - p[1]) / len);
            let n = ns.len().min(8);
            let (rows, pitch) = (if n > 4 { 2 } else { 1 }, 0.8f64.max(width / 6.0));
            let per = (n + rows - 1) / rows;
            for i in 0..n {
                let (row, col) = (i / per, i % per);
                let along = (len * 0.25).min(1.5 + pitch) + row as f64 * pitch;
                let across = (col as f64 - (per as f64 - 1.0) * 0.5) * pitch;
                vias.push([r3(p[0] + ux * along - uy * across), r3(p[1] + uy * along + ux * across)]);
            }
        }
        groups.push(json!({"id": gid, "name": name, "color": CORRIDOR_COLORS[k % CORRIDOR_COLORS.len()], "nets": names, "status": "proposed"}));
        corridors.push(json!({"id": format!("c-{}-{}", san(ra), san(rb)), "group": gid, "layer": layer, "order": k + 1, "path": path, "width": width, "vias": vias,
            "from": [ra], "to": [rb], "status": "proposed", "author": "auto"}));
        if !used_layers.contains(&layer) { used_layers.push(layer.clone()) }
        for w in path.windows(2) {
            let steps = (dist(w[0], w[1]) / (grid.cell * 0.5)).ceil().max(1.0) as usize;
            let reach = ((width * 0.5 / grid.cell).ceil() as isize).max(1);
            for t in 0..=steps {
                let f = t as f64 / steps as f64;
                let Some(c) = grid.cell_of(w[0][0] + (w[1][0] - w[0][0]) * f, w[0][1] + (w[1][1] - w[0][1]) * f) else { continue };
                let (i, j) = ((c % grid.nx) as isize, (c / grid.nx) as isize);
                for dj in -reach..=reach { for di in -reach..=reach {
                    let (x, y) = (i + di, j + dj);
                    if x >= 0 && y >= 0 && (x as usize) < grid.nx && (y as usize) < grid.ny { let k = y as usize * grid.nx + x as usize; taken[k] = taken[k].max(2.0) }
                } }
            }
        }
        placed.push((layer, path, ns.len()));
    }

    // ---- planes ----
    let count = |n: &str| nets.get(n).map_or(0, |v| v.len());
    let ground: Option<&str> = nets.keys().copied().filter(|n| kinds[n] == NetKind::Ground).max_by_key(|n| (count(n), std::cmp::Reverse(*n)));
    let mut rails: Vec<&str> = nets.keys().copied().filter(|n| kinds[n] == NetKind::Rail && count(n) >= 2).collect();
    rails.sort_by(|a, b| count(b).cmp(&count(a)).then(a.cmp(b)));
    rails.truncate(MAX_RAILS);
    // an id by the rail's short name, by its whole path when two sheets have a rail of that name (/USB_Output1/PORT_VBUS, /USB_Output2/PORT_VBUS)
    let slug = |n: &str| if rails.iter().filter(|r| short(r) == short(n)).count() > 1 { san(n) } else { san(short(n)) };
    let all = grid.polygons(&grid.inside);
    let mut planes = vec![];
    let mut plane_layers: Vec<String> = vec![];
    let neighbour = |l: &str| -> Value {
        let i = g.copper_layers.iter().position(|c| c.layer == l);
        let near = i.and_then(|i| [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|k| g.copper_layers.get(k)).find(|c| gnd_layers.contains(&c.layer) || c.role == "power").or_else(|| i.checked_sub(1).and_then(|k| g.copper_layers.get(k)).or(g.copper_layers.get(i + 1))));
        near.map_or(Value::Null, |c| json!(c.layer))
    };
    let whole = |planes: &mut Vec<Value>, layer: &str, net: &str, color: &str, priority: usize| {
        for (i, rings) in all.iter().enumerate() {
            planes.push(json!({"id": format!("p-{}-{}{}", san(layer), slug(net), if i == 0 { String::new() } else { format!("-{}", i + 1) }), "net": net, "layer": layer, "outline": rings,
                "color": color, "priority": priority, "reference": neighbour(layer), "status": "proposed", "author": "auto"}));
        }
    };
    if let Some(gn) = ground {
        // two copper layers: ground under the board on the back
        let ls: Vec<String> = if gnd_layers.is_empty() && pwr_layers.is_empty() { g.copper_layers.last().map(|l| vec![l.layer.clone()]).unwrap_or_default() } else { gnd_layers.clone() };
        for l in &ls { whole(&mut planes, l, gn, GROUND_COLOR, 0); plane_layers.push(l.clone()) }
    }
    if let (Some(l), false) = (pwr_layers.first(), rails.is_empty()) {
        // each inside cell to the rail whose pad is nearest, walking the board (never across a cutout)
        let mut owner: Vec<Option<usize>> = vec![None; grid.nx * grid.ny];
        let mut q = VecDeque::new();
        for (ri, n) in rails.iter().enumerate() { for (_, x, y) in nets[n].iter() {
            if let Some(c) = grid.cell_of(*x, *y) { if grid.inside[c] && owner[c].is_none() { owner[c] = Some(ri); q.push_back(c) } }
        } }
        while let Some(c) = q.pop_front() {
            let (i, j) = (c % grid.nx, c / grid.nx);
            let o = owner[c];
            let mut go = |k: usize| if grid.inside[k] && owner[k].is_none() { owner[k] = o; q.push_back(k) };
            if i > 0 { go(c - 1) } if i + 1 < grid.nx { go(c + 1) } if j > 0 { go(c - grid.nx) } if j + 1 < grid.ny { go(c + grid.nx) }
        }
        // borders straightened: a cell most of whose eight neighbours are another rail's joins it
        for _ in 0..3 {
            let prev = owner.clone();
            for c in 0..grid.nx * grid.ny {
                let Some(o) = prev[c] else { continue };
                let (i, j) = ((c % grid.nx) as isize, (c / grid.nx) as isize);
                let mut cnt: HashMap<usize, usize> = HashMap::new();
                for (di, dj) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                    let (x, y) = (i + di, j + dj);
                    if x < 0 || y < 0 || x as usize >= grid.nx || y as usize >= grid.ny { continue }
                    if let Some(n) = prev[y as usize * grid.nx + x as usize] { *cnt.entry(n).or_default() += 1 }
                }
                let all: usize = cnt.values().sum();
                if let Some((to, n)) = cnt.into_iter().filter(|(k, _)| *k != o).max_by_key(|(k, n)| (*n, std::cmp::Reverse(*k))) { if n * 2 > all && n >= 3 { owner[c] = Some(to) } }
            }
        }
        // a sliver with one pad of its rail in it is no region: it goes to the rail around it (a via reaches the pad)
        let total = grid.inside.iter().filter(|x| **x).count().max(1);
        for _ in 0..3 {
            let mut seen = vec![false; grid.nx * grid.ny];
            let mut changed = false;
            for start in 0..grid.nx * grid.ny {
                let Some(o) = owner[start] else { continue };
                if seen[start] { continue }
                let (mut piece, mut q, mut border) = (vec![], VecDeque::from([start]), HashMap::<usize, usize>::new());
                seen[start] = true;
                while let Some(c) = q.pop_front() {
                    piece.push(c);
                    let (i, j) = (c % grid.nx, c / grid.nx);
                    let mut go = |k: usize| match owner[k] { Some(x) if x == o => if !seen[k] { seen[k] = true; q.push_back(k) }, Some(x) => *border.entry(x).or_default() += 1, None => {} };
                    if i > 0 { go(c - 1) } if i + 1 < grid.nx { go(c + 1) } if j > 0 { go(c - grid.nx) } if j + 1 < grid.ny { go(c + grid.nx) }
                }
                if piece.len() * 100 >= total { continue }
                let here = nets[rails[o]].iter().filter(|(_, x, y)| grid.cell_of(*x, *y).is_some_and(|c| piece.contains(&c))).count();
                if here >= 2 { continue }
                let Some((to, _)) = border.into_iter().max_by_key(|(k, n)| (*n, std::cmp::Reverse(*k))) else { continue };
                for c in piece { owner[c] = Some(to) }
                changed = true;
            }
            if !changed { break }
        }
        for (ri, n) in rails.iter().enumerate() {
            let mask: Vec<bool> = owner.iter().map(|o| *o == Some(ri)).collect();
            for (i, rings) in grid.polygons(&mask).into_iter().enumerate() {
                planes.push(json!({"id": format!("p-{}-{}{}", san(l), slug(n), if i == 0 { String::new() } else { format!("-{}", i + 1) }), "net": n, "layer": l, "outline": rings,
                    "color": RAIL_COLORS[ri % RAIL_COLORS.len()], "priority": ri + 1, "reference": neighbour(l), "status": "proposed", "author": "auto"}));
            }
        }
        plane_layers.push(l.clone());
        // further power layers: the busiest rail, whole
        for l in pwr_layers.iter().skip(1) { whole(&mut planes, l, rails[0], RAIL_COLORS[0], 1); plane_layers.push(l.clone()) }
    }

    // ---- layers, in the board's order ----
    let layers: Vec<Value> = g.copper_layers.iter().filter(|c| used_layers.contains(&c.layer) || plane_layers.contains(&c.layer)).map(|c| {
        let role = if plane_layers.contains(&c.layer) && !used_layers.contains(&c.layer) { "power" } else { "signal" };
        json!({"layer": c.layer, "role": role, "status": "proposed"})
    }).collect();
    json!({"revision": 0, "seed": true, "layers": layers, "groups": groups, "corridors": corridors, "planes": planes, "placements": placements})
}
/// Whether a seed has anything to show.
pub fn is_empty(seed: &Value) -> bool { ["corridors", "planes", "placements"].iter().all(|k| seed[*k].as_array().map_or(true, Vec::is_empty)) }

/// A reference or net name ordered as a person reads it: U2 before U10.
fn natural(s: &str) -> (String, u64, String) {
    let head: String = s.chars().take_while(|c| !c.is_ascii_digit()).collect();
    let digits: String = s.chars().skip(head.chars().count()).take_while(char::is_ascii_digit).collect();
    (head, digits.parse().unwrap_or(0), s.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::plan::geom::parse_board;

    fn board() -> CachedBoard { parse_board(board_text().as_bytes()).expect("the board parses") }
    pub(crate) fn board_text() -> String {
        // U1 (8 signal pins) between J1 and U2; C1 decouples U1; a 4-layer stack with a cutout-free 40 x 30 outline
        let mut s = String::from(r#"(kicad_pcb (layers (0 "F.Cu" signal) (4 "In1.Cu" power "GND") (6 "In2.Cu" power "PWR") (2 "B.Cu" signal))
            (net 0 "") (net 1 "GND") (net 2 "+3V3") (net 3 "+5V")
            (gr_rect (start 0 0) (end 40 30) (layer "Edge.Cuts"))"#);
        for i in 0..8 { s.push_str(&format!("(net {} \"/BUS_D{}\")", 10 + i, i)) }
        for i in 0..3 { s.push_str(&format!("(net {} \"/SPI_{}\")", 20 + i, ["SCK", "MOSI", "MISO"][i])) }
        let fp = |r: &str, x: f64, y: f64, pads: &[(f64, f64, usize, &str)]| {
            let mut f = format!("(footprint \"x\" (layer \"F.Cu\") (at {x} {y}) (property \"Reference\" \"{r}\")");
            for (i, (px, py, n, name)) in pads.iter().enumerate() { f.push_str(&format!("(pad \"{}\" smd rect (at {px} {py}) (size 0.4 0.4) (layers \"F.Cu\") (net {n} \"{name}\"))", i + 1)) }
            f.push(')'); f
        };
        let bus: Vec<(f64, f64, usize, String)> = (0..8).map(|i| (-2.0, i as f64 * 0.5 - 2.0, 10 + i, format!("/BUS_D{i}"))).collect();
        let spi: Vec<(f64, f64, usize, String)> = (0..3).map(|i| (2.0, i as f64 * 0.5, 20 + i, format!("/SPI_{}", ["SCK", "MOSI", "MISO"][i]))).collect();
        let v = |x: &[(f64, f64, usize, String)]| x.iter().map(|(a, b, c, d)| (*a, *b, *c, d.clone())).collect::<Vec<_>>();
        let mut u1 = v(&bus); u1.extend(v(&spi)); u1.push((0.0, 2.5, 2, "+3V3".into())); u1.push((0.0, -2.5, 1, "GND".into()));
        let mut j1 = v(&bus); j1.push((0.0, 3.0, 3, "+5V".into())); j1.push((0.0, -3.0, 1, "GND".into())); j1.push((0.5, 3.0, 3, "+5V".into()));
        let mut u2 = v(&spi); u2.push((0.0, 2.0, 2, "+3V3".into())); u2.push((0.0, -2.0, 1, "GND".into())); u2.push((0.5, 2.0, 2, "+3V3".into()));
        fn as_ref(x: &[(f64, f64, usize, String)]) -> Vec<(f64, f64, usize, &str)> { x.iter().map(|(a, b, c, d)| (*a, *b, *c, d.as_str())).collect() }
        s.push_str(&fp("U1", 20.0, 15.0, &as_ref(&u1)));
        s.push_str(&fp("J1", 5.0, 15.0, &as_ref(&j1)));
        s.push_str(&fp("U2", 34.0, 8.0, &as_ref(&u2)));
        s.push_str(&fp("C1", 20.0, 19.0, &[(-0.4, 0.0, 2, "+3V3"), (0.4, 0.0, 1, "GND")]));
        s.push(')');
        s
    }

    #[test] fn plan_seed_routes_around_what_is_in_the_way() {
        let grid = Grid::new([0.0, 0.0, 40.0, 40.0], &[]);
        let mut cost = vec![0.0; grid.nx * grid.ny];
        // a part in the middle of the straight way
        for j in 0..grid.ny { for i in 0..grid.nx { let (x, y) = (i as f64 * grid.cell, j as f64 * grid.cell); if (15.0..25.0).contains(&x) && (12.0..28.0).contains(&y) { cost[j * grid.nx + i] = 6.0 } } }
        let p = route(&grid, &cost, [5.0, 20.0], [35.0, 20.0]).unwrap();
        assert_eq!((p[0], p[p.len() - 1]), ([5.0, 20.0], [35.0, 20.0]), "from pad centre to pad centre");
        assert!(p.len() >= 4 && p.len() <= 8, "{p:?}");
        assert!(p.windows(2).all(|w| (0..=8).all(|t| { let f = t as f64 / 8.0; let (x, y) = (w[0][0] + (w[1][0] - w[0][0]) * f, w[0][1] + (w[1][1] - w[0][1]) * f); !((16.0..24.0).contains(&x) && (13.0..27.0).contains(&y)) })), "around the part: {p:?}");
        // the inner runs are straight or 45 degrees
        for w in p[1..p.len() - 1].windows(2) { let (dx, dy) = ((w[1][0] - w[0][0]).abs(), (w[1][1] - w[0][1]).abs()); assert!(dx < 1e-6 || dy < 1e-6 || (dx - dy).abs() < 1e-6, "{w:?}") }
        // nothing in the way: one straight run
        assert_eq!(route(&grid, &vec![0.0; grid.nx * grid.ny], [5.0, 20.2], [35.0, 20.2]).unwrap().len(), 2);
    }
    #[test] fn plan_seed_ids_are_one_per_item() {
        // two sheets with a rail of the same name: two regions, two ids
        let t = board_text().replace("\"+5V\"", "\"/a/VOUT_5V\"").replace("\"+3V3\"", "\"/b/VOUT_5V\"");
        let s = seed(&parse_board(t.as_bytes()).unwrap());
        for k in ["corridors", "planes", "placements", "groups"] {
            let ids: Vec<&str> = s[k].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap()).collect();
            let mut u = ids.clone(); u.sort(); u.dedup();
            assert_eq!(u.len(), ids.len(), "{k}: {ids:?}");
        }
        assert!(s["planes"].as_array().unwrap().iter().filter(|p| p["net"].as_str().unwrap().ends_with("VOUT_5V")).count() >= 2, "{}", s["planes"]);
    }
    #[test] fn plan_seed_names_nets_by_kind() {
        for n in ["GND", "/pwr/GNDA", "VSS", "AGND"] { assert_eq!(net_kind(n), NetKind::Ground, "{n}") }
        for n in ["+3V3", "+5V", "VCC", "/x/VDD_IO", "VBUS", "3V3", "1V8", "-12V", "VBAT"] { assert_eq!(net_kind(n), NetKind::Rail, "{n}") }
        for n in ["/BUS_D0", "Net-(U1-PA0)", "SDA", "VSYNC", "USB_DP", "V_SENSE"] { assert_eq!(net_kind(n), NetKind::Signal, "{n}") }
        assert_eq!(net_kind("unconnected-(U1-NC-Pad4)"), NetKind::Unconnected);
    }
    #[test] fn plan_seed_names_a_bus_by_what_its_nets_share() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(bus_name(&v(&["/a/DDR_D0", "/a/DDR_D1", "/a/DDR_D7"])).as_deref(), Some("DDR_D"));
        assert_eq!(bus_name(&v(&["USB_DP", "USB_DM"])).as_deref(), Some("USB_D"));
        assert_eq!(bus_name(&v(&["SDA", "RESET"])), None);
        assert_eq!(bus_name(&v(&["Net-(U1-A)", "Net-(U1-B)"])), None, "KiCad's own names say nothing");
    }
    #[test] fn plan_seed_doglegs_at_45_degrees() {
        assert_eq!(dogleg([0.0, 0.0], [10.0, 4.0]), vec![[0.0, 0.0], [3.0, 0.0], [7.0, 4.0], [10.0, 4.0]]);
        assert_eq!(dogleg([0.0, 0.0], [10.0, 0.0]), vec![[0.0, 0.0], [10.0, 0.0]]);
        assert_eq!(dogleg([0.0, 0.0], [5.0, 5.0]).len(), 2, "already diagonal");
    }
    #[test] fn plan_seed_groups_parts_bundles_nets_and_shares_out_rails() {
        let s = seed(&board());
        assert_eq!(s["seed"], true);
        // groups: U1 with its capacitor, J1, U2
        let pl = s["placements"].as_array().unwrap();
        assert_eq!(pl.iter().map(|p| p["name"].as_str().unwrap()).collect::<Vec<_>>(), ["J1", "U1", "U2"]);
        assert_eq!(pl[1]["parts"], json!(["U1", "C1"]), "the decoupling capacitor joins the IC beside it");
        let b = pl[1]["bounds"].as_array().unwrap(); assert!(b[3].as_f64().unwrap() > 19.0, "the group's bounds hold its parts: {b:?}");
        // corridors: the 8-net bus J1–U1 first, then SPI U1–U2, named by their nets
        let (gs, cs) = (s["groups"].as_array().unwrap(), s["corridors"].as_array().unwrap());
        assert_eq!(gs.iter().map(|g| (g["name"].as_str().unwrap(), g["nets"].as_array().unwrap().len())).collect::<Vec<_>>(), [("BUS_D · J1–U1", 8), ("SPI · U1–U2", 3)]);
        assert_eq!(cs[0]["id"], "c-j1-u1"); assert_eq!((cs[0]["from"].clone(), cs[0]["to"].clone()), (json!(["J1"]), json!(["U1"])));
        assert!(cs.iter().all(|c| c["status"] == "proposed" && c["path"].as_array().unwrap().len() >= 2));
        assert!(cs[0]["width"].as_f64().unwrap() > cs[1]["width"].as_f64().unwrap(), "more nets, wider");
        assert!(cs.iter().all(|c| ["F.Cu", "B.Cu"].contains(&c["layer"].as_str().unwrap())), "corridors on signal layers only");
        // planes: ground whole on the ground layer; the rails share the power layer and cover the board between them
        let ps = s["planes"].as_array().unwrap();
        let on = |l: &str| ps.iter().filter(|p| p["layer"] == l).collect::<Vec<_>>();
        assert_eq!(on("In1.Cu").len(), 1); assert_eq!(on("In1.Cu")[0]["net"], "GND");
        let rails: Vec<&str> = on("In2.Cu").iter().map(|p| p["net"].as_str().unwrap()).collect();
        assert!(rails.contains(&"+3V3") && rails.contains(&"+5V"), "{rails:?}");
        let area: f64 = on("In2.Cu").iter().map(|p| ring_area(&p["outline"][0].as_array().unwrap().iter().map(|q| [q[0].as_f64().unwrap(), q[1].as_f64().unwrap()]).collect::<Vec<_>>()).abs()).sum();
        assert!((area - 1200.0).abs() < 60.0, "the rails cover the 40 x 30 board: {area}");
        assert_eq!(s["layers"].as_array().unwrap().iter().map(|l| (l["layer"].as_str().unwrap(), l["role"].as_str().unwrap())).collect::<Vec<_>>().iter().filter(|(_, r)| *r == "power").count(), 2);
        // the same board, the same seed
        assert_eq!(seed(&board()), s);
    }
    #[test] fn plan_seed_puts_vias_where_a_corridor_leaves_the_parts_layer() {
        let s = seed(&board());
        for c in s["corridors"].as_array().unwrap() {
            let n = c["vias"].as_array().unwrap().len();
            if c["layer"] == "F.Cu" { assert_eq!(n, 0, "parts are on the front") } else { assert!(n >= 2, "a cluster at each end: {c}") }
        }
    }
    #[test] fn plan_seed_guesses_unnamed_inner_layers() {
        let l = |n: &str| CopperLayer { layer: n.into(), index: 0, role: "signal".into(), alias: String::new(), title: String::new(), subtitle: String::new(), above: None, below: None };
        let (s, g, p) = layer_roles(&[l("F.Cu"), l("In1.Cu"), l("In2.Cu"), l("B.Cu")]);
        assert_eq!((s, g, p), (vec!["F.Cu".to_string(), "B.Cu".into()], vec!["In1.Cu".to_string()], vec!["In2.Cu".to_string()]));
        let (s, g, p) = layer_roles(&[l("F.Cu"), l("B.Cu")]);
        assert_eq!((s.len(), g.len(), p.len()), (2, 0, 0));
    }
    #[test] fn plan_seed_traces_cells_into_rings_with_holes() {
        let g = Grid { x0: 0.0, y0: 0.0, cell: 1.0, nx: 3, ny: 3, inside: vec![true; 9] };
        let mut mask = vec![true; 9]; mask[4] = false;
        let p = g.polygons(&mask);
        assert_eq!(p.len(), 1); assert_eq!(p[0].len(), 2, "an outer ring and the hole");
        assert_eq!((ring_area(&p[0][0]).abs(), ring_area(&p[0][1]).abs()), (9.0, 1.0));
        assert_eq!(p[0][0].len(), 4, "collinear points dropped");
    }
}

#[cfg(test)]
mod real_boards {
    /// A real board through the seed, for looking at: `PLAN_SEED_BOARD=<.kicad_pcb> PLAN_SEED_OUT=<.json> cargo test plan_seed_real -- --ignored`.
    #[test] #[ignore] fn plan_seed_real_board_probe() {
        let (Ok(pcb), Ok(out)) = (std::env::var("PLAN_SEED_BOARD"), std::env::var("PLAN_SEED_OUT")) else { return };
        let b = super::super::geom::load(&pcb).expect("the board reads");
        let t = std::time::Instant::now();
        let mut v = super::seed(&b);
        v["probe"] = serde_json::json!({"ms": t.elapsed().as_millis() as u64, "parts": b.geom.parts.iter().map(|p| serde_json::json!({"r": p.r, "b": p.b})).collect::<Vec<_>>()});
        std::fs::write(out, serde_json::to_string(&v).unwrap()).unwrap();
    }
}
