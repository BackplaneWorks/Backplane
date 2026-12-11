//! PCB layout invariants DRC does not check. Lean: `formal/lean-eda/Eda/Pcb.lean`.
use super::geom::{capsule_clears_rect, dist2, rects_disjoint, Pt, Rect};
use super::polygon::{edges, poly_clears_rect, poly_covers_rect};
use super::Z;

/// Lean `Track`: copper is the capsule of half width `halfW w` around `a b` (`Track.Copper`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track { pub id: usize, pub net: usize, pub layer: usize, pub a: Pt, pub b: Pt, pub w: Z }
/// Lean `Via`: a disc on layers `l0..=l1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Via { pub id: usize, pub net: usize, pub c: Pt, pub dia: Z, pub l0: usize, pub l1: usize }
/// Lean `Pad`: its bounding rectangle on layers `l0..=l1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pad { pub id: usize, pub net: usize, pub l0: usize, pub l1: usize, pub r: Rect }
/// Lean `Fill`: one filled zone polygon (even-odd interior).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fill { pub id: usize, pub net: usize, pub layer: usize, pub poly: Vec<Pt> }
/// Lean `Board`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Board { pub tracks: Vec<Track>, pub vias: Vec<Via>, pub pads: Vec<Pad>, pub fills: Vec<Fill> }

/// Lean `halfW`: half the width, rounded up.
pub fn half_w(w: Z) -> Z { (w + 1).div_euclid(2) }

/// Lean `Moat`: keep-out rectangle on copper layers `l0..=l1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moat { pub id: usize, pub r: Rect, pub l0: usize, pub l1: usize }

/// Lean `moatViolations`: `(kind, id)` with 0 track, 1 via, 2 pad, 3 zone fill.
/// Theorem `checkMoat_sound`: an empty list means `Valid_Moat`, no copper point of any item on any layer in range lies in the moat.
pub fn moat_violations(b: &Board, m: &Moat) -> Vec<(usize, usize)> {
    let mut out = vec![];
    out.extend(b.tracks.iter().filter(|t| m.l0 <= t.layer && t.layer <= m.l1 && !capsule_clears_rect(t.a, t.b, half_w(t.w), &m.r)).map(|t| (0, t.id)));
    out.extend(b.vias.iter().filter(|v| m.l0 <= v.l1 && v.l0 <= m.l1 && !capsule_clears_rect(v.c, v.c, half_w(v.dia), &m.r)).map(|v| (1, v.id)));
    out.extend(b.pads.iter().filter(|p| m.l0 <= p.l1 && p.l0 <= m.l1 && !rects_disjoint(&p.r, &m.r)).map(|p| (2, p.id)));
    out.extend(b.fills.iter().filter(|f| m.l0 <= f.layer && f.layer <= m.l1 && !poly_clears_rect(&f.poly, &m.r)).map(|f| (3, f.id)));
    out
}

/// Lean `ReturnSpec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnSpec { pub id: usize, pub net: usize, pub layer: usize, pub ref_net: usize, pub ref_layer: usize }
/// Lean `Track.box`.
pub fn track_box(t: &Track) -> Rect {
    let h = half_w(t.w);
    Rect { x0: t.a.x.min(t.b.x) - h, y0: t.a.y.min(t.b.y) - h, x1: t.a.x.max(t.b.x) + h, y1: t.a.y.max(t.b.y) + h }
}
/// Lean `trackCovered`.
pub fn track_covered(b: &Board, s: &ReturnSpec, t: &Track) -> bool {
    0 <= t.w && b.fills.iter().any(|f| f.net == s.ref_net && f.layer == s.ref_layer && poly_covers_rect(&f.poly, &track_box(t)))
}
/// Lean `returnViolations`. Theorem `checkReturn_sound`: an empty list means every copper point of every such track lies over
/// reference copper (`Valid_Return`).
pub fn return_violations(b: &Board, s: &ReturnSpec) -> Vec<usize> {
    b.tracks.iter().filter(|t| t.net == s.net && t.layer == s.layer && !track_covered(b, s, t)).map(|t| t.id).collect()
}

/// Lean `StitchSpec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StitchSpec { pub id: usize, pub net: usize, pub ref_net: usize, pub dmax: Z }
/// Lean `stitchViolations`. Theorem `checkStitch_iff`: empty exactly when every signal via has a return via within `dmax`.
pub fn stitch_violations(b: &Board, s: &StitchSpec) -> Vec<usize> {
    b.vias.iter().filter(|v| v.net == s.net && !b.vias.iter().any(|g| g.net == s.ref_net && dist2(v.c, g.c) <= s.dmax * s.dmax)).map(|v| v.id).collect()
}

/// Lean `area2`: twice the signed area (shoelace); `area2_translate`: independent of the origin.
pub fn area2(poly: &[Pt]) -> Z { edges(poly).map(|(a, b)| a.x * b.y - b.x * a.y).sum() }

/// Lean `LoopSpec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopSpec { pub id: usize, pub poly: Vec<Pt>, pub amax2: Z, pub net: usize, pub l0: usize, pub l1: usize, pub sens: usize, pub keep: Rect }
/// Lean `loopViolations`: `(kind, id)` with 0 area exceeded, 1 loop track off its layers, 2 sensitive track in the keep-out,
/// 3 sensitive via in the keep-out. Theorem `checkLoop_sound`.
pub fn loop_violations(b: &Board, s: &LoopSpec) -> Vec<(usize, usize)> {
    let a = area2(&s.poly);
    let mut out = vec![];
    if !(-s.amax2 <= a && a <= s.amax2) { out.push((0, s.id)) }
    out.extend(b.tracks.iter().filter(|t| t.net == s.net && !(s.l0 <= t.layer && t.layer <= s.l1)).map(|t| (1, t.id)));
    out.extend(b.tracks.iter().filter(|t| t.net == s.sens && !capsule_clears_rect(t.a, t.b, half_w(t.w), &s.keep)).map(|t| (2, t.id)));
    out.extend(b.vias.iter().filter(|v| v.net == s.sens && !capsule_clears_rect(v.c, v.c, half_w(v.dia), &s.keep)).map(|v| (3, v.id)));
    out
}

/// Lean `Box3`: a component envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Box3 { pub id: usize, pub x0: Z, pub y0: Z, pub z0: Z, pub x1: Z, pub y1: Z, pub z1: Z }
/// Lean `boxesClear`: touching is allowed, interpenetration is not.
pub fn boxes_clear(a: &Box3, b: &Box3) -> bool { a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0 || a.z1 <= b.z0 || b.z1 <= a.z0 }
/// Lean `collisions`. Theorems `checkKeepout3D_sound` (empty: no two envelopes share an interior point) and `boxesClear_complete`
/// (a reported pair does share one).
pub fn collisions(bs: &[Box3]) -> Vec<(usize, usize)> {
    let mut out = vec![];
    for i in 0..bs.len() { for j in i + 1..bs.len() { if !boxes_clear(&bs[i], &bs[j]) { out.push((bs[i].id, bs[j].id)) } } }
    out
}
