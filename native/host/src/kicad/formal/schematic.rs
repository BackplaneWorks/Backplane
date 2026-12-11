//! Schematic netlist refinement and drawing invariants. Lean: `formal/lean-eda/Eda/Schematic.lean`.
use super::geom::{cross, rects_disjoint, Pt, Rect};
use super::graph::{components, lab};
use super::Z;

/// Lean `Wire`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wire { pub id: usize, pub node: usize, pub a: Pt, pub b: Pt }
/// Lean `SPin`: a symbol pin, keyed by `(sym, pin)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SPin { pub node: usize, pub sym: usize, pub pin: usize, pub etype: usize, pub pos: Pt }
/// Lean `SLabel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SLabel { pub id: usize, pub node: usize, pub name: usize, pub pos: Pt }
/// Lean `PowerSym`: kind 0 ground, 1 supply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowerSym { pub id: usize, pub kind: usize, pub pin: Pt, pub body: Pt }
/// Lean `Sheet`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet { pub n: usize, pub grid: Z, pub wires: Vec<Wire>, pub pins: Vec<SPin>, pub labels: Vec<SLabel>, pub juncs: Vec<Pt>, pub boxes: Vec<(usize, Rect)>, pub powers: Vec<PowerSym> }
impl Default for Sheet { fn default() -> Sheet { Sheet { n: 0, grid: 1, wires: vec![], pins: vec![], labels: vec![], juncs: vec![], boxes: vec![], powers: vec![] } } }

/// Lean `onSeg`.
pub fn on_seg(p: Pt, a: Pt, b: Pt) -> bool { cross(a, b, p) == 0 && a.x.min(b.x) <= p.x && p.x <= a.x.max(b.x) && a.y.min(b.y) <= p.y && p.y <= a.y.max(b.y) }
/// Lean `wiresTouch`.
pub fn wires_touch(js: &[Pt], w: &Wire, v: &Wire) -> bool {
    on_seg(w.a, v.a, v.b) || on_seg(w.b, v.a, v.b) || on_seg(v.a, w.a, w.b) || on_seg(v.b, w.a, w.b) || js.iter().any(|j| on_seg(*j, w.a, w.b) && on_seg(*j, v.a, v.b))
}
/// Lean `sheetEdges`: the electrical adjacency of a drawing (same order).
pub fn sheet_edges(sh: &Sheet) -> Vec<(usize, usize)> {
    let mut es = vec![];
    for w in &sh.wires { for v in &sh.wires { if w.node < v.node && wires_touch(&sh.juncs, w, v) { es.push((w.node, v.node)) } } }
    for p in &sh.pins { for w in &sh.wires { if on_seg(p.pos, w.a, w.b) { es.push((p.node, w.node)) } } }
    for p in &sh.pins { for q in &sh.pins { if p.node < q.node && p.pos == q.pos { es.push((p.node, q.node)) } } }
    for l in &sh.labels { for w in &sh.wires { if on_seg(l.pos, w.a, w.b) { es.push((l.node, w.node)) } } }
    for l in &sh.labels { for p in &sh.pins { if l.pos == p.pos { es.push((l.node, p.node)) } } }
    for l in &sh.labels { for m in &sh.labels { if l.node < m.node && l.name == m.name { es.push((l.node, m.node)) } } }
    es
}
fn same_key(p: &SPin, q: &SPin) -> bool { p.sym == q.sym && p.pin == q.pin }
/// Lean `namesOf`.
fn names_of(sh: &Sheet, l: &[usize], node: usize) -> Vec<usize> { sh.labels.iter().filter(|x| lab(l, x.node) == lab(l, node)).map(|x| x.name).collect() }

/// Lean `checkRefine`. Theorem `checkRefine_sound`: the redraw has the same pins (by symbol and pin number, so polarity cannot
/// flip), the same electrical types, the same pin-to-pin connectivity and the same net names (`Valid_Refine`).
pub fn check_refine(old: &Sheet, new: &Sheet) -> bool {
    let (Some(lo), Some(ln)) = (components(old.n, &sheet_edges(old)), components(new.n, &sheet_edges(new))) else { return false };
    if !old.pins.iter().all(|p| new.pins.iter().any(|q| same_key(p, q))) { return false }
    if !new.pins.iter().all(|q| old.pins.iter().any(|p| same_key(p, q))) { return false }
    // Lean `refinePins`
    for p in &old.pins { for q in &new.pins { if same_key(p, q) {
        let (a, b) = (names_of(old, &lo, p.node), names_of(new, &ln, q.node));
        if !(p.etype == q.etype && a.iter().all(|s| b.contains(s)) && b.iter().all(|s| a.contains(s))) { return false }
    } } }
    // Lean `matched` and `bijective`
    let mut m: Vec<(usize, usize)> = vec![];
    for p in &old.pins { for q in &new.pins { if same_key(p, q) { m.push((lab(&lo, p.node), lab(&ln, q.node))) } } }
    m.sort_unstable(); m.dedup();
    m.iter().all(|x| m.iter().all(|y| (x.0 == y.0) == (x.1 == y.1)))
}

/// Lean `arms`: wire arms meeting at `p` (an end counts one, a pass-through two).
pub fn arms(ws: &[Wire], p: Pt) -> usize { ws.iter().map(|w| if w.a == p || w.b == p { 1 } else if on_seg(p, w.a, w.b) { 2 } else { 0 }).sum() }
fn on_grid(g: Z, p: Pt) -> bool { g != 0 && p.x.rem_euclid(g) == 0 && p.y.rem_euclid(g) == 0 || g == 0 && p.x == 0 && p.y == 0 }

/// Lean `schViolations`: `(kind, a, b)` with 0 non-orthogonal wire, 1 wire off grid, 2 pin off grid, 3 label off grid,
/// 4 overlapping boxes, 5 four-way junction, 6 four-way at a wire end, 7 power symbol upside down.
/// Theorem `checkSchGeom_sound`: an empty list means `Valid_SchGeom`.
pub fn sch_violations(sh: &Sheet) -> Vec<(usize, usize, usize)> {
    let mut out = vec![];
    out.extend(sh.wires.iter().filter(|w| !(w.a.x == w.b.x || w.a.y == w.b.y)).map(|w| (0, w.id, 0)));
    out.extend(sh.wires.iter().filter(|w| !(on_grid(sh.grid, w.a) && on_grid(sh.grid, w.b))).map(|w| (1, w.id, 0)));
    out.extend(sh.pins.iter().filter(|p| !on_grid(sh.grid, p.pos)).map(|p| (2, p.sym, p.pin)));
    out.extend(sh.labels.iter().filter(|l| !on_grid(sh.grid, l.pos)).map(|l| (3, l.id, 0)));
    for i in 0..sh.boxes.len() { for j in i + 1..sh.boxes.len() { if !rects_disjoint(&sh.boxes[i].1, &sh.boxes[j].1) { out.push((4, sh.boxes[i].0, sh.boxes[j].0)) } } }
    out.extend(sh.juncs.iter().filter(|j| 3 < arms(&sh.wires, **j)).map(|j| (5, j.x.max(0) as usize, j.y.max(0) as usize)));
    out.extend(sh.wires.iter().filter(|w| 3 < arms(&sh.wires, w.a) || 3 < arms(&sh.wires, w.b)).map(|w| (6, w.id, 0)));
    out.extend(sh.powers.iter().filter(|pw| !(if pw.kind == 0 { pw.pin.y < pw.body.y } else { pw.body.y < pw.pin.y })).map(|pw| (7, pw.id, 0)));
    out
}
