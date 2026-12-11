//! A real KiCad board or schematic as the IR the proved checkers read (`ir::Model`), and a board's rules file as its specs.
//! Reading is by the hub's own S-expression parser (`kicad::sexpr`) and schematic geometry (`kicad::sch_audit`). Coordinates are
//! read as exact decimal millimetres into integer nanometres: no float is involved for anything at a right angle.
//!
//! This layer is not verified: the theorems are about the IR. What it assumes of KiCad is written at each step.
use super::geom::{dist2, pt, Pt, Rect};
use super::interval::{isqrt, I};
use super::ir::{Model, Spec};
use super::pcb::{Box3, Fill, LoopSpec, Moat, Pad, ReturnSpec, StitchSpec, Track, Via};
use super::polygon::{inside_eo, seg_avoids_rect};
use super::power::{trace_ampacity, via_ampacity, DecapSpec, PdnSpec};
use super::schematic::{on_seg, PowerSym, SLabel, SPin, Sheet, Wire};
use super::signal::{ImpSpec, SkewSpec};
use super::creepage::{Creep3Spec, CreepSpec};
use super::engineering::{DividerSpec, StackSpec, ThermalSpec};
use super::Z;
use super::super::sexpr::{self, Sx};
use std::collections::HashMap;

/// Exact decimal millimetres to nanometres ("12.5" → 12_500_000). More than six decimals are cut (KiCad writes at most six).
pub fn nm(s: &str) -> Option<Z> {
    let (neg, s) = match s.strip_prefix('-') { Some(r) => (true, r), None => (false, s.strip_prefix('+').unwrap_or(s)) };
    let (i, f) = s.split_once('.').unwrap_or((s, ""));
    if i.is_empty() && f.is_empty() || !i.bytes().all(|b| b.is_ascii_digit()) || !f.bytes().all(|b| b.is_ascii_digit()) { return None }
    let mut v: Z = if i.is_empty() { 0 } else { i.parse().ok()? };
    v *= 1_000_000;
    let mut scale = 100_000;
    for d in f.bytes().take(6) { v += (d - b'0') as Z * scale; scale /= 10 }
    Some(if neg { -v } else { v })
}
fn nmf(x: &Sx, i: usize) -> Z { nm(x.arg(i)).unwrap_or(0) }
fn xy(x: &Sx) -> Pt { pt(nmf(x, 0), nmf(x, 1)) }
/// Millimetres as text, for messages.
pub fn mm(v: Z) -> String { let s = if v < 0 { "-" } else { "" }; let a = v.abs(); format!("{}{}.{:03}", s, a / 1_000_000, a % 1_000_000 / 1000) }

/// A footprint pad as the rules name it ("U3.4"), with its index in `Board.pads`.
#[derive(Clone, Debug)]
pub struct PadRef { pub name: String, pub pad: usize, pub centre: Pt }

/// A board read from a .kicad_pcb.
#[derive(Clone, Debug, Default)]
pub struct Pcb {
    pub model: Model,
    /// copper layer names, top to bottom: a layer's IR index is its position here
    pub layers: Vec<String>,
    /// net names: a net's IR id is its position here (0 is "no net")
    pub nets: Vec<String>,
    pub pads: Vec<PadRef>,
    /// footprint references, by `Box3.id` and by the pad ids' footprint
    pub refs: Vec<String>,
    /// tracks as drawn (the IR's diagonal tracks are cut into collinear pieces, see `split`)
    pub raw_tracks: Vec<Track>,
    /// track drill of each via, by position in `Board.vias`
    pub drills: Vec<Z>,
    /// Edge.Cuts rectangles: the outline and milled slots drawn as rectangles or as four lines
    pub edge_rects: Vec<Rect>,
    pub thickness: Z,
    /// what a track, via, pad or fill id points at, for messages: (kind, text)
    pub what: HashMap<(usize, usize), String>,
}

impl Pcb {
    pub fn layer(&self, name: &str) -> Option<usize> { self.layers.iter().position(|l| l == name) }
    pub fn net(&self, name: &str) -> Option<usize> { self.nets.iter().position(|l| l == name) }
    pub fn pad(&self, name: &str) -> Option<&PadRef> { self.pads.iter().find(|p| p.name == name) }
    fn net_id(&mut self, name: &str) -> usize {
        if let Some(i) = self.net(name) { return i }
        self.nets.push(name.to_string());
        self.nets.len() - 1
    }
}

/// The net an item names: KiCad 10 writes `(net "NAME")`, earlier formats `(net N "NAME")` or `(net N)` with a table up top.
fn net_name(x: &Sx, table: &HashMap<String, String>) -> String {
    let n = x.get("net");
    if !n.arg(1).is_empty() { return n.arg(1).to_string() }
    let a = n.arg(0);
    if matches!(n.args().first(), Some(Sx::Atom(_))) { if let Some(t) = table.get(a) { return t.clone() } }
    a.to_string()
}

/// A placement: `at` and a rotation in degrees. A local point is turned as KiCad turns it (y down, positive angles counter-clockwise).
#[derive(Clone, Copy)]
struct Place { at: Pt, deg: i64, rad: f64 }
impl Place {
    fn of(x: &Sx) -> Place {
        // KiCad 10 writes a footprint's origin and angle as a transform; its presence is authoritative (as `board::fp_place`)
        let tr = x.get("transform");
        let (a, d): (&Sx, f64) = if tr.name().is_empty() { let a = x.get("at"); (a, a.arg(2).parse().unwrap_or(0.0)) } else { (tr.get("translate"), tr.attr("rotate").parse().unwrap_or(0.0)) };
        Place { at: xy(a), deg: if d.fract() == 0.0 { (d as i64).rem_euclid(360) } else { -1 }, rad: d.to_radians() }
    }
    fn put(&self, p: Pt) -> Pt {
        let (x, y) = match self.deg {
            0 => (p.x, p.y), 90 => (p.y, -p.x), 180 => (-p.x, -p.y), 270 => (-p.y, p.x),
            _ => { let (s, c) = self.rad.sin_cos(); let (fx, fy) = (p.x as f64, p.y as f64); ((fx * c + fy * s).round() as Z, (fy * c - fx * s).round() as Z) }
        };
        pt(self.at.x + x, self.at.y + y)
    }
}

/// Cut a diagonal track into collinear pieces at lattice points of its own centre line, each about two widths long. The copper is
/// the same set of points (a capsule is the union of the capsules of its pieces); the pieces' bounding boxes hug the track, which
/// is what the return-path check covers with plane copper.
pub fn split(t: &Track) -> Vec<Track> {
    let (dx, dy) = (t.b.x - t.a.x, t.b.y - t.a.y);
    if dx == 0 || dy == 0 { return vec![t.clone()] }
    let g = gcd(dx.abs(), dy.abs());
    let len = isqrt(dx * dx + dy * dy).unwrap_or(0);
    let k = (len / (2 * t.w.max(1)).max(1)).clamp(1, 64).min(g);
    let (ux, uy) = (dx / g, dy / g);
    (0..k).map(|i| { let (j0, j1) = (i * g / k, (i + 1) * g / k); Track { a: pt(t.a.x + j0 * ux, t.a.y + j0 * uy), b: pt(t.a.x + j1 * ux, t.a.y + j1 * uy), ..t.clone() } }).collect()
}
fn gcd(a: Z, b: Z) -> Z { if b == 0 { a } else { gcd(b, a % b) } }

/// Read a .kicad_pcb. `None` when the file is not a finished board.
pub fn pcb(bytes: &[u8]) -> Option<Pcb> {
    let forms = sexpr::forms(bytes)?;
    let mut b = Pcb { nets: vec![String::new()], thickness: 1_600_000, ..Default::default() };
    let mut table: HashMap<String, String> = HashMap::new();
    let mut edge_lines: Vec<(Pt, Pt)> = vec![];
    let (mut tid, mut vid, mut fid) = (0usize, 0usize, 0usize);
    for f in &forms {
        let x = sexpr::parse(f);
        match x.name() {
            "general" => if let Some(t) = nm(x.attr("thickness")) { b.thickness = t },
            "layers" => {
                // (0 "F.Cu" signal) ...: the copper layers, front first, back last, inner layers by their number in between
                let mut cu: Vec<(i64, String)> = x.args().iter().filter(|l| l.arg(0).ends_with(".Cu")).map(|l| {
                    let name = l.arg(0).to_string();
                    let ord = match name.as_str() { "F.Cu" => 0, "B.Cu" => i64::MAX, n => n.trim_start_matches("In").trim_end_matches(".Cu").parse().unwrap_or(1) };
                    (ord, name)
                }).collect();
                cu.sort();
                b.layers = cu.into_iter().map(|l| l.1).collect();
            }
            "net" => { table.insert(x.arg(0).to_string(), x.arg(1).to_string()); }
            "segment" | "arc" => {
                let net = b.net_id(&net_name(&x, &table));
                let Some(layer) = b.layer(x.attr("layer")) else { continue };
                let w = nmf(x.get("width"), 0);
                // an arc track is read as its two chords (start-mid, mid-end)
                let ps: Vec<Pt> = if x.name() == "arc" { vec![xy(x.get("start")), xy(x.get("mid")), xy(x.get("end"))] } else { vec![xy(x.get("start")), xy(x.get("end"))] };
                for s in ps.windows(2) {
                    let t = Track { id: tid, net, layer, a: s[0], b: s[1], w };
                    b.what.insert((0, tid), format!("track [{}] on {} from ({}, {}) to ({}, {})", b.nets[net], b.layers[layer], mm(t.a.x), mm(t.a.y), mm(t.b.x), mm(t.b.y)));
                    b.model.board.tracks.extend(split(&t));
                    b.raw_tracks.push(t);
                    tid += 1;
                }
            }
            "via" => {
                let net = b.net_id(&net_name(&x, &table));
                let ls: Vec<usize> = x.get("layers").args().iter().filter_map(|l| b.layer(l.text())).collect();
                let (Some(l0), Some(l1)) = (ls.iter().min(), ls.iter().max()) else { continue };
                let c = xy(x.get("at"));
                b.what.insert((1, vid), format!("via [{}] at ({}, {})", b.nets[net], mm(c.x), mm(c.y)));
                b.model.board.vias.push(Via { id: vid, net, c, dia: nmf(x.get("size"), 0), l0: *l0, l1: *l1 });
                b.drills.push(nmf(x.get("drill"), 0));
                vid += 1;
            }
            "zone" => {
                let net = b.net_id(&net_name(&x, &table));
                for fp in x.all("filled_polygon") {
                    let Some(layer) = b.layer(fp.attr("layer")) else { continue };
                    let poly: Vec<Pt> = fp.get("pts").all("xy").map(xy).collect();
                    b.what.insert((3, fid), format!("zone fill [{}] on {}", b.nets[net], b.layers[layer]));
                    b.model.board.fills.push(Fill { id: fid, net, layer, poly });
                    fid += 1;
                }
            }
            "footprint" => footprint(&mut b, &x, &table),
            "gr_rect" if x.attr("layer") == "Edge.Cuts" => { let (s, e) = (xy(x.get("start")), xy(x.get("end"))); b.edge_rects.push(Rect::new(s.x.min(e.x), s.y.min(e.y), s.x.max(e.x), s.y.max(e.y))) }
            "gr_line" if x.attr("layer") == "Edge.Cuts" => edge_lines.push((xy(x.get("start")), xy(x.get("end")))),
            _ => {}
        }
    }
    b.edge_rects.extend(rects_of_lines(&edge_lines));
    if b.layers.is_empty() { return None }
    Some(b)
}

/// Rectangles drawn as four axis-aligned Edge.Cuts lines (a milled slot is usually drawn so).
fn rects_of_lines(ls: &[(Pt, Pt)]) -> Vec<Rect> {
    let has = |a: Pt, b: Pt| ls.iter().any(|l| (l.0 == a && l.1 == b) || (l.0 == b && l.1 == a));
    let mut out: Vec<Rect> = vec![];
    for l in ls {
        if l.0.y != l.1.y || l.0.x == l.1.x { continue }
        let (x0, x1, y0) = (l.0.x.min(l.1.x), l.0.x.max(l.1.x), l.0.y);
        for m in ls {
            if m.0.y != m.1.y || m.0.y <= y0 || m.0.x.min(m.1.x) != x0 || m.0.x.max(m.1.x) != x1 { continue }
            let y1 = m.0.y;
            if has(pt(x0, y0), pt(x0, y1)) && has(pt(x1, y0), pt(x1, y1)) { let r = Rect::new(x0, y0, x1, y1); if !out.contains(&r) { out.push(r) } }
        }
    }
    out
}

fn footprint(b: &mut Pcb, x: &Sx, table: &HashMap<String, String>) {
    let pl = Place::of(x);
    let refd = x.args().iter().find(|c| c.name() == "property" && c.arg(0) == "Reference").map(|c| c.arg(1).to_string())
        .or_else(|| x.args().iter().find(|c| c.name() == "fp_text" && c.arg(0) == "reference").map(|c| c.arg(1).to_string())).unwrap_or_default();
    let fp_index = b.refs.len();
    b.refs.push(refd.clone());
    let back = x.attr("layer") == "B.Cu";
    let last = b.layers.len() - 1;
    for p in x.all("pad") {
        let ls: Vec<&str> = p.get("layers").args().iter().map(|l| l.text()).collect();
        let span = if ls.iter().any(|l| *l == "*.Cu") { Some((0, last)) } else {
            let v: Vec<usize> = ls.iter().filter_map(|l| b.layer(l)).collect();
            v.iter().min().map(|lo| (*lo, *v.iter().max().unwrap()))
        };
        let Some((l0, l1)) = span else { continue }; // no copper: a mounting hole, a paste-only aperture
        let net = b.net_id(&net_name(p, table));
        let c = pl.put(xy(p.get("at")));
        let (w, h) = (nmf(p.get("size"), 0), nmf(p.get("size"), 1));
        // the pad's own angle is written absolute; its box is exact at right angles, the circumscribed square otherwise
        let pd: f64 = p.get("at").arg(2).parse().unwrap_or(0.0);
        let (hx, hy) = if pd.fract() == 0.0 && (pd as i64).rem_euclid(180) == 0 { ((w + 1) / 2, (h + 1) / 2) }
            else if pd.fract() == 0.0 && (pd as i64).rem_euclid(180) == 90 { ((h + 1) / 2, (w + 1) / 2) }
            else { let d = isqrt(w * w + h * h).unwrap_or(0) / 2 + 1; (d, d) };
        let id = b.model.board.pads.len();
        let name = format!("{}.{}", refd, p.arg(0));
        b.what.insert((2, id), format!("pad {} [{}]", name, b.nets[net]));
        b.model.board.pads.push(Pad { id, net, l0, l1, r: Rect::new(c.x - hx, c.y - hy, c.x + hx, c.y + hy) });
        b.pads.push(PadRef { name, pad: id, centre: c });
    }
    // the courtyard's bounding box, as a component envelope of the default height (a rule `height REF MM` sets it)
    let side = if back { "B.CrtYd" } else { "F.CrtYd" };
    let mut ps: Vec<Pt> = vec![];
    for g in x.args() {
        if g.attr("layer") != side { continue }
        match g.name() {
            "fp_rect" | "fp_line" => { ps.push(pl.put(xy(g.get("start")))); ps.push(pl.put(xy(g.get("end")))) }
            "fp_poly" => ps.extend(g.get("pts").all("xy").map(|q| pl.put(xy(q)))),
            "fp_circle" => { let (c, e) = (xy(g.get("center")), xy(g.get("end"))); let r = isqrt(dist2(c, e)).unwrap_or(0) + 1; let c = pl.put(c); ps.push(pt(c.x - r, c.y - r)); ps.push(pt(c.x + r, c.y + r)) }
            _ => {}
        }
    }
    if let (Some(x0), Some(x1), Some(y0), Some(y1)) = (ps.iter().map(|p| p.x).min(), ps.iter().map(|p| p.x).max(), ps.iter().map(|p| p.y).min(), ps.iter().map(|p| p.y).max()) {
        let (z0, z1) = if back { (-b.thickness - DEFAULT_HEIGHT, -b.thickness) } else { (0, DEFAULT_HEIGHT) };
        b.model.boxes.push(Box3 { id: fp_index, x0, y0, z0, x1, y1, z1 });
    }
}
/// A component's height when no rule gives one.
pub const DEFAULT_HEIGHT: Z = 1_000_000;

/// The ampacity given to a path through a filled zone (a plane's own necks are not modelled; see `net_graph`).
pub const PLANE_MA: Z = 20_000;
const JOIN_MA: Z = 1_000_000;

/// A net's copper as a graph: nodes are pads, vias, zone fills and track ends; an edge is `(u, v, ampacity mA, length nm)`.
///  - a track is cut at every track end and via of the net lying on its centre line, each piece an edge of the track's ampacity
///    (`trace_ampacity`) and floor length;
///  - a track end or via inside a pad joins it (no limit, no length); a track crossing a pad joins it at the track's ampacity; a track end on a via joins it at the barrel's ampacity
///    (`via_ampacity`), so vias in parallel add up and one via is a neck;
///  - everything of the net inside one zone fill on its layer (a pad also when the fill's thermal spokes reach into it) is joined pairwise at `PLANE_MA`, by the straight distance between
///    the two (a lower bound of the way through the plane).
pub struct NetGraph { pub n: usize, pub edges: Vec<(usize, usize, Z, Z)>, pub pad_node: HashMap<usize, usize> }

pub fn net_graph(b: &Pcb, net: usize) -> NetGraph {
    let bd = &b.model.board;
    let mut n = 0usize;
    let mut edges: Vec<(usize, usize, Z, Z)> = vec![];
    let mut pad_node: HashMap<usize, usize> = HashMap::new();
    let pads: Vec<&Pad> = bd.pads.iter().filter(|p| p.net == net).collect();
    for p in &pads { pad_node.insert(p.id, n); n += 1 }
    let vias: Vec<(usize, &Via)> = bd.vias.iter().enumerate().filter(|v| v.1.net == net).collect();
    let via_node: Vec<usize> = vias.iter().map(|_| { n += 1; n - 1 }).collect();
    let mut point: HashMap<(usize, Pt), usize> = HashMap::new();
    let tracks: Vec<&Track> = b.raw_tracks.iter().filter(|t| t.net == net).collect();
    for t in &tracks { for e in [t.a, t.b] { point.entry((t.layer, e)).or_insert_with(|| { n += 1; n - 1 }); } }
    let len = |a: Pt, c: Pt| isqrt(dist2(a, c)).unwrap_or(0);
    // tracks, cut where another end or a via sits on them
    for t in &tracks {
        let mut on: Vec<(Z, usize)> = point.iter().filter(|((l, p), _)| *l == t.layer && on_seg(*p, t.a, t.b)).map(|((_, p), i)| (dist2(t.a, *p), *i)).collect();
        on.extend(vias.iter().zip(&via_node).filter(|((_, v), _)| v.l0 <= t.layer && t.layer <= v.l1 && on_seg(v.c, t.a, t.b) && !point.contains_key(&(t.layer, v.c))).map(|((_, v), i)| (dist2(t.a, v.c), *i)));
        on.sort();
        for w in on.windows(2) { if w[0].1 != w[1].1 { edges.push((w[0].1, w[1].1, trace_ampacity(t.w), isqrt(w[1].0).unwrap_or(0) - isqrt(w[0].0).unwrap_or(0))) } }
    }
    // joins
    for ((layer, p), i) in &point {
        for pd in &pads { if pd.l0 <= *layer && *layer <= pd.l1 && pd.r.has(*p) { edges.push((*i, pad_node[&pd.id], JOIN_MA, 0)) } }
        for ((vi, v), vn) in vias.iter().zip(&via_node) { if v.l0 <= *layer && *layer <= v.l1 && dist2(v.c, *p) <= (v.dia / 2) * (v.dia / 2) { edges.push((*i, *vn, via_ampacity(b.drills[*vi]), 0)) } }
    }
    // a track that runs across a pad without ending in it (a row of pins strapped by one track) joins it where it passes
    for t in &tracks { for pd in &pads {
        if pd.l0 <= t.layer && t.layer <= pd.l1 && !pd.r.has(t.a) && !pd.r.has(t.b) && !seg_avoids_rect(t.a, t.b, &pd.r) {
            let c = pt((pd.r.x0 + pd.r.x1) / 2, (pd.r.y0 + pd.r.y1) / 2);
            edges.push((point[&(t.layer, t.a)], pad_node[&pd.id], trace_ampacity(t.w), len(t.a, c)));
        }
    } }
    for ((vi, v), vn) in vias.iter().zip(&via_node) { for pd in &pads { if pd.l0 <= v.l1 && v.l0 <= pd.l1 && pd.r.has(v.c) { edges.push((*vn, pad_node[&pd.id], via_ampacity(b.drills[*vi]), 0)) } } }
    // planes
    for f in bd.fills.iter().filter(|f| f.net == net) {
        let mut inside: Vec<(usize, Pt)> = vec![];
        for ((layer, p), i) in &point { if *layer == f.layer && inside_eo(&f.poly, *p) { inside.push((*i, *p)) } }
        for ((_, v), vn) in vias.iter().zip(&via_node) { if v.l0 <= f.layer && f.layer <= v.l1 && inside_eo(&f.poly, v.c) { inside.push((*vn, v.c)) } }
        // a pad in a zone: the fill runs over it, or stops short and reaches in with thermal spokes (fill corners inside the pad)
        for pd in &pads { let c = pt((pd.r.x0 + pd.r.x1) / 2, (pd.r.y0 + pd.r.y1) / 2); if pd.l0 <= f.layer && f.layer <= pd.l1 && (inside_eo(&f.poly, c) || f.poly.iter().any(|v| pd.r.has(*v))) { inside.push((pad_node[&pd.id], c)) } }
        inside.sort();
        for i in 0..inside.len() { for j in i + 1..inside.len() { edges.push((inside[i].0, inside[j].0, PLANE_MA, len(inside[i].1, inside[j].1))) } }
    }
    edges.sort();
    NetGraph { n, edges, pad_node }
}

/// A board's rules: one per line, names and millimetres, `#` starts a comment. Read into IR specs against the board:
/// ```text
/// moat ID X0 Y0 X1 Y1 [LAYER0 LAYER1]                  no copper in the rectangle (all copper layers by default)
/// return ID NET LAYER REFNET REFLAYER                   NET's tracks on LAYER run over REFNET copper on REFLAYER
/// stitch ID NET REFNET DMAX                             every via of NET has a REFNET via within DMAX
/// loop ID AMAX_MM2 NET LAYER0 LAYER1 SENSNET KX0 KY0 KX1 KY1 PAD PAD PAD...
/// keepout3d ID                                          component envelopes do not interpenetrate
/// schematic                                             also check the drawing invariants of the board's schematic
/// height REF MM                                         a component's height (default 1 mm)
/// creep ID REQ PAD_A PAD_B SX0 SY0 SX1 SY1              creepage from PAD_A to PAD_B round the slot is at least REQ
/// creep3 ID REQ PAD_A PAD_B SX0 SY0 SX1 SY1             the same over both faces and through the board's thickness
/// pdn ID NET SRC_PAD DST_PAD MILLIAMPS
/// decap ID NET SRC_PAD CAP_PAD PIN_PAD MAXDIST SLACK
/// imp ID NET LAYER ETCH ZLO_OHM ZHI_OHM W_MM:Z_OHM W_MM:Z_OHM...
/// skew ID NETP NETN TPD_LO TPD_HI BUDGET                ps/mm, ps/mm, ps
/// stack ..., divider ..., thermal ...                   integer fields as in the IR
/// ```
/// Errors (an unknown net, pad or layer) are returned as lines; a rule with an error is left out.
pub fn rules(b: &mut Pcb, text: &str) -> Vec<String> {
    let mut errs = vec![];
    for (ln, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("");
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.is_empty() { continue }
        match rule(b, &t) { Ok(Some(s)) => b.model.specs.push(s), Ok(None) => {}, Err(e) => errs.push(format!("line {}: {}", ln + 1, e)) }
    }
    errs
}

fn rule(b: &mut Pcb, t: &[&str]) -> Result<Option<Spec>, String> {
    let id = |i: usize| t.get(i).and_then(|s| s.parse::<usize>().ok()).ok_or(format!("{}: field {} is not a number", t[0], i));
    let d = |i: usize| t.get(i).and_then(|s| nm(s)).ok_or(format!("{}: field {} is not a length", t[0], i));
    let int = |i: usize| t.get(i).and_then(|s| s.parse::<Z>().ok()).ok_or(format!("{}: field {} is not an integer", t[0], i));
    let net = |i: usize| t.get(i).and_then(|s| b.net(s)).ok_or(format!("{}: no net {}", t[0], t.get(i).unwrap_or(&"")));
    let layer = |i: usize| t.get(i).and_then(|s| b.layer(s)).ok_or(format!("{}: no copper layer {}", t[0], t.get(i).unwrap_or(&"")));
    let pad = |i: usize| t.get(i).and_then(|s| b.pad(s)).cloned().ok_or(format!("{}: no pad {}", t[0], t.get(i).unwrap_or(&"")));
    let rect = |i: usize| -> Result<Rect, String> { let (x0, y0, x1, y1) = (d(i)?, d(i + 1)?, d(i + 2)?, d(i + 3)?); Ok(Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))) };
    let iv = |i: usize| -> Result<I, String> { Ok(I::new(int(i)?, int(i + 1)?)) };
    Ok(Some(match t[0] {
        "moat" => { let (l0, l1) = if t.len() >= 8 { (layer(6)?, layer(7)?) } else { (0, b.layers.len() - 1) }; Spec::Moat(Moat { id: id(1)?, r: rect(2)?, l0, l1 }) }
        "return" => Spec::Ret(ReturnSpec { id: id(1)?, net: net(2)?, layer: layer(3)?, ref_net: net(4)?, ref_layer: layer(5)? }),
        "stitch" => Spec::Stitch(StitchSpec { id: id(1)?, net: net(2)?, ref_net: net(3)?, dmax: d(4)? }),
        "loop" => {
            let poly = (11..t.len()).map(|i| pad(i).map(|p| p.centre)).collect::<Result<Vec<Pt>, String>>()?;
            // mm² to twice nm²
            Spec::Loop(LoopSpec { id: id(1)?, amax2: d(2)? * 2_000_000, net: net(3)?, l0: layer(4)?, l1: layer(5)?, sens: net(6)?, keep: rect(7)?, poly })
        }
        "keepout3d" => Spec::Keepout3d(id(1)?),
        "schematic" => return Ok(None), // read by `check_file`: the sheet beside the board
        "height" => {
            let (r, h) = (t.get(1).copied().unwrap_or(""), d(2)?);
            let i = b.refs.iter().position(|x| x == r).ok_or(format!("height: no footprint {r}"))?;
            for bx in b.model.boxes.iter_mut().filter(|bx| bx.id == i) { if bx.z0 >= 0 { bx.z1 = bx.z0 + h } else { bx.z0 = bx.z1 - h } }
            return Ok(None)
        }
        // `creep`: along one face. `creep3`: over both faces and through the board's thickness; the pads are on opposite faces
        // when one is on the front only and the other on the back only (a through-hole pad is on both)
        "creep" | "creep3" => {
            // the conductors as the rule orders them, the one on the slot's low-x side first
            let (pa, pb) = (pad(3)?, pad(4)?);
            let (p, q) = (pa.centre, pb.centre);
            let (a, c) = if p.x <= q.x { (p, q) } else { (q, p) };
            let base = CreepSpec { id: id(1)?, req: d(2)?, a, b: c, slot: rect(5)? };
            if t[0] == "creep" { Spec::Creep(base) } else {
                let last = b.layers.len() - 1;
                let face = |r: &PadRef| { let p = &b.model.board.pads[r.pad]; if p.l1 == 0 { Some(false) } else if p.l0 == last && last > 0 { Some(true) } else { None } };
                let opposite = matches!((face(&pa), face(&pb)), (Some(x), Some(y)) if x != y);
                Spec::Creep3(Creep3Spec { base, t: b.thickness, opposite })
            }
        }
        "pdn" => {
            let g = net_graph(b, net(2)?);
            let (s, e) = (pad(3)?, pad(4)?);
            let node = |p: &PadRef| g.pad_node.get(&p.pad).copied().ok_or(format!("pdn: pad {} is not on net {}", p.name, t[2]));
            Spec::Pdn(PdnSpec { id: id(1)?, n: g.n, src: node(&s)?, dst: node(&e)?, req: int(5)?, edges: g.edges.iter().map(|e| (e.0, e.1, e.2)).collect() })
        }
        "decap" => {
            let g = net_graph(b, net(2)?);
            let node = |i: usize| -> Result<usize, String> { let p = pad(i)?; g.pad_node.get(&p.pad).copied().ok_or(format!("decap: pad {} is not on net {}", p.name, t[2])) };
            Spec::Decap(DecapSpec { id: id(1)?, n: g.n, src: node(3)?, cap: node(4)?, pin: node(5)?, max_dist: d(6)?, slack: d(7)?, edges: g.edges.iter().map(|e| (e.0, e.1, e.3)).collect() })
        }
        "imp" => {
            let ohm = |s: &str| nm(s).map(|v| v / 1000).ok_or(format!("imp: {s} is not an impedance"));
            let table = t[7.min(t.len())..].iter().map(|k| { let (w, z) = k.split_once(':').ok_or(format!("imp: {k} is not WIDTH:OHMS"))?; Ok((nm(w).ok_or(format!("imp: {w} is not a width"))?, ohm(z)?)) }).collect::<Result<Vec<_>, String>>()?;
            Spec::Imp(ImpSpec { id: id(1)?, net: net(2)?, layer: layer(3)?, etch: d(4)?, target: I::new(ohm(t.get(5).unwrap_or(&""))?, ohm(t.get(6).unwrap_or(&""))?), table })
        }
        // ps/mm is 1000 zs/nm; a picosecond is 10^9 zs
        "skew" => { let ps = |i: usize| -> Result<Z, String> { Ok(d(i)? / 1000) }; Spec::Skew(SkewSpec { id: id(1)?, net_p: net(2)?, net_n: net(3)?, tpd: I::new(ps(4)?, ps(5)?), budget: d(6)? * 1000 }) }
        "stack" => Spec::Stack(StackSpec { id: id(1)?, gap: iv(2)?, links: (4..t.len()).step_by(3).map(|i| Ok((int(i)?, iv(i + 1)?))).collect::<Result<Vec<_>, String>>()? }),
        "divider" => Spec::Divider(DividerSpec { id: id(1)?, vin: iv(2)?, r1: iv(4)?, r2: iv(6)?, adc: iv(8)? }),
        "thermal" => Spec::Thermal(ThermalSpec { id: id(1)?, ta: iv(2)?, vin: iv(4)?, vout: iv(6)?, iload: iv(8)?, theta: iv(10)?, tj_max: int(12)? }),
        other => return Err(format!("unknown rule {other}")),
    }))
}

/// A schematic sheet read by `sch_audit::sheet` as an IR sheet. Names (symbol references, pin numbers, pin types, net names) are
/// numbered through `names`, shared between the sheets of one comparison so the same name has the same number in both.
///  - a wire is one node; a symbol pin is a node at its tip, keyed by (reference, pin number);
///  - net labels of every kind are labels; a power symbol is a label named by its value at its pin, and a `PowerSym` for the
///    orientation rule (ground-like names down, supplies up); power symbols are not pins of the netlist;
///  - the boxes are the symbols' bodies; the grid is KiCad's 1.27 mm.
pub fn sheet(path: &str, bytes: &[u8], names: &mut Vec<String>) -> Sheet {
    use super::super::sch_audit;
    let m = sch_audit::sheet(path, bytes);
    let q = |v: f64| (v * 1e6).round() as Z;
    let p2 = |p: (f64, f64)| pt(q(p.0), q(p.1));
    let mut name = |s: &str| -> usize { match names.iter().position(|n| n == s) { Some(i) => i, None => { names.push(s.to_string()); names.len() - 1 } } };
    let mut sh = Sheet { grid: 1_270_000, ..Default::default() };
    let mut node = 0usize;
    for (i, w) in m.wires.iter().enumerate() { sh.wires.push(Wire { id: i, node, a: p2(w.a), b: p2(w.b) }); node += 1 }
    for (i, l) in m.labels.iter().enumerate() { sh.labels.push(SLabel { id: i, node, name: name(&format!("net:{}", l.text)), pos: p2(l.at) }); node += 1 }
    for (i, s) in m.symbols.iter().enumerate() {
        if s.power {
            for pin in &s.pins {
                sh.labels.push(SLabel { id: m.labels.len() + i, node, name: name(&format!("net:{}", s.value)), pos: p2(pin.at) }); node += 1;
                sh.powers.push(PowerSym { id: i, kind: if sch_audit::power_down(&s.value) { 0 } else { 1 }, pin: p2(pin.at), body: p2(s.body.centre()) });
            }
            continue
        }
        let sym = name(&format!("sym:{}", s.refd));
        for pin in &s.pins { sh.pins.push(SPin { node, sym, pin: name(&format!("pin:{}", pin.number)), etype: name(&format!("type:{}", pin.ty)), pos: p2(pin.at) }); node += 1 }
        sh.boxes.push((i, Rect::new(q(s.body.x0), q(s.body.y0), q(s.body.x1), q(s.body.y1))));
    }
    sh.juncs = m.junctions.iter().map(|j| p2(*j)).collect();
    sh.n = node;
    sh
}
