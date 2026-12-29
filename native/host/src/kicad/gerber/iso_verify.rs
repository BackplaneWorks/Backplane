//! Gerber-to-netlist isomorphism (translation validation): does the copper a fab output set draws, with its plated holes, connect the
//! pins the way the schematic does? Exact: every coordinate is an integer nanometre (`i64`), every test an integer inequality (`i128`),
//! no float decides anything. The checkers here are the definitions of `formal/gerber_iso/GerberIso/*.lean` written again in Rust, name
//! for name (`cap_cov` = `capCov`, `farkas`, `check_sep` = `checkSep`, `cut_poly` = `cutPoly`, `tree_ok`, `closed_ok`, `verify_iso`,
//! `check_short`, `check_open`...); what Lean proves of those (`verify_sound`, `short_sound`, `open_sound`) is what a verdict here means.
//!
//! Three parts:
//!  1. KERNEL: primitives (`Prim::Cap` a round stroke or disc, `Prim::Poly` a convex polygon of integer half-planes), membership, the two
//!     certificates (a WITNESS point that two primitives touch; a SEPARATION, Farkas multipliers on half-planes checked to enclose
//!     each, that they do not), the cut of a clear polygon out of a polygon, and the checks of an extraction and of the netlist.
//!  2. FRONT END (trusted, tested against brute force): `rs274x::Layer` and `excellon::Drills` to objects in nm; a region (G36/G37) cut into
//!     trapezoids with integer half-planes; LPD/LPC resolved into ATOMS (each dark piece less the clears drawn after it).
//!  3. SEARCH (not trusted): finds witnesses and separations with floats as a guide; a union-find. Whatever it finds is used only after
//!     the kernel has checked it; a pair it can neither witness nor separate is MARGINAL (contact thinner than the nm lattice) and
//!     makes the verdict "inconclusive" where it matters, never wrong.
//!
//! One difference from Lean: Lean's integers do not overflow. Coordinates are held to |c| <= 2^29 nm (536 mm) so membership never
//! overflows `i128`; a certificate whose arithmetic would overflow is refused (the check says false), which is the safe side.
#![allow(dead_code)] // also compiled standalone by formal/gerber_iso/harness; some kernel helpers are used only by tests and the harness
use super::{excellon, rs274x};
use std::collections::HashMap;

// ================================================================== 1. KERNEL ==================================================================

/// A point of the nanometre lattice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pt { pub x: i64, pub y: i64 }

/// The closed half-plane `a x + b y <= c`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HP { pub a: i64, pub b: i64, pub c: i128 }
impl HP {
    pub fn test(&self, p: Pt) -> bool { self.a as i128 * p.x as i128 + self.b as i128 * p.y as i128 <= self.c }
    /// The lattice complement: `a x + b y >= c + 1`.
    pub fn neg(&self) -> HP { HP { a: -self.a, b: -self.b, c: -self.c - 1 } }
    pub fn relax(&self, k: u64) -> HP { HP { a: self.a, b: self.b, c: self.c + k as i128 } }
    /// Loosened by `k` lattice steps.
    pub fn seam(&self, k: u64) -> HP { self.relax(k * (self.a.unsigned_abs() + self.b.unsigned_abs())) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Prim {
    /// the round-ended stroke of diameter `d` along `a b` (a disc when `a == b`)
    Cap { a: Pt, b: Pt, d: i64 },
    /// a convex polygon: the points inside every half-plane
    Poly(Vec<HP>),
    /// a stroke inside half-planes: what is left of a track where a clear polygon is drawn over it
    Clip { a: Pt, b: Pt, d: i64, hs: Vec<HP> },
}

/// The largest coordinate (and diameter) the kernel takes: 2^29 nm.
pub const LIMIT: i64 = 1 << 29;

/// Point in stroke: `4 dist^2 <= d^2`, by where the foot of the perpendicular falls. (Lean: `capCov`.)
pub fn cap_cov(a: Pt, b: Pt, d: i64, p: Pt) -> bool {
    let (ux, uy) = ((b.x - a.x) as i128, (b.y - a.y) as i128);
    let (vx, vy) = ((p.x - a.x) as i128, (p.y - a.y) as i128);
    let (t, l, dd) = (ux * vx + uy * vy, ux * ux + uy * uy, d as i128 * d as i128);
    if t <= 0 { 4 * (vx * vx + vy * vy) <= dd }
    else if l <= t { let (wx, wy) = ((p.x - b.x) as i128, (p.y - b.y) as i128); 4 * (wx * wx + wy * wy) <= dd }
    else { let cr = ux * vy - uy * vx; 4 * (cr * cr) <= dd * l }
}
pub fn poly_cov(hs: &[HP], p: Pt) -> bool { hs.iter().all(|h| h.test(p)) }

/// The stroke lies in the half-plane: `g = c - max(n.a, n.b) >= 0` and `d^2 |n|^2 <= 4 g^2`. (Lean: `capInHalf`.)
pub fn cap_in_half(a: Pt, b: Pt, d: i64, h: &HP) -> bool {
    let (ha, hb) = (h.a as i128, h.b as i128);
    let na = ha * a.x as i128 + hb * a.y as i128;
    let nb = ha * b.x as i128 + hb * b.y as i128;
    let Some(g) = h.c.checked_sub(na.max(nb)) else { return false };
    if g < 0 { return false }
    let Some(lhs) = (d as i128 * d as i128).checked_mul(ha * ha + hb * hb) else { return false };
    // 4 g^2 past i128 is past any lhs that did not overflow
    match g.checked_mul(g).and_then(|x| x.checked_mul(4)) { Some(rhs) => lhs <= rhs, None => true }
}

impl Prim {
    pub fn covers(&self, p: Pt) -> bool { match self { Prim::Cap { a, b, d } => cap_cov(*a, *b, *d, p), Prim::Poly(hs) => poly_cov(hs, p), Prim::Clip { a, b, d, hs } => cap_cov(*a, *b, *d, p) && poly_cov(hs, p) } }
    /// A check that passes only when the whole primitive lies in `h`. (Lean: `Prim.encl`.)
    pub fn encl(&self, h: &HP) -> bool { match self { Prim::Cap { a, b, d } => cap_in_half(*a, *b, *d, h), Prim::Poly(hs) => hs.contains(h), Prim::Clip { a, b, d, hs } => cap_in_half(*a, *b, *d, h) || hs.contains(h) } }
}

/// The rectangle inside the stroke `a b`: between its ends along the axis, within `g/|u|` of it. (Lean: `capInner`, `capInnerOK`.)
pub fn cap_inner(a: Pt, b: Pt, g: i64) -> Vec<HP> {
    let (ux, uy) = (b.x - a.x, b.y - a.y);
    let ua = ux as i128 * a.x as i128 + uy as i128 * a.y as i128;
    let wa = -(uy as i128) * a.x as i128 + ux as i128 * a.y as i128;
    vec![HP { a: ux, b: uy, c: ua + (ux as i128 * ux as i128 + uy as i128 * uy as i128) }, HP { a: -ux, b: -uy, c: -ua }, HP { a: -uy, b: ux, c: wa + g as i128 }, HP { a: uy, b: -ux, c: -wa + g as i128 }]
}
pub fn cap_inner_ok(a: Pt, b: Pt, d: i64, g: i64) -> bool {
    let (ux, uy) = ((b.x - a.x) as i128, (b.y - a.y) as i128); let l = ux * ux + uy * uy;
    g >= 0 && l > 0 && match (4 * (g as i128 * g as i128), (d as i128 * d as i128).checked_mul(l)) { (x, Some(y)) => x <= y, _ => false }
}
/// A rectangle inside a disc, with all four corners checked. (Lean: `discInner`, `discInnerOK`.)
pub fn disc_inner(c: Pt, s: i64, t: i64) -> Vec<HP> { vec![HP { a: 1, b: 0, c: (c.x + s) as i128 }, HP { a: -1, b: 0, c: -((c.x - s) as i128) }, HP { a: 0, b: 1, c: (c.y + t) as i128 }, HP { a: 0, b: -1, c: -((c.y - t) as i128) }] }
pub fn disc_inner_ok(d: i64, s: i64, t: i64) -> bool {
    s >= 0 && t >= 0 && (s as i128).pow(2) <= (d as i128).pow(2) / 4 - (t as i128).pow(2)
}
impl Prim {
    /// A polygon inside the primitive, when the check says it is. (Lean: `Prim.inner`, `inner_sub`.)
    pub fn inner(&self, g: i64, t: i64) -> Option<Vec<HP>> {
        match self {
            Prim::Cap { a, b, d } => if a == b { disc_inner_ok(*d, g, t).then(|| disc_inner(*a, g, t)) } else { cap_inner_ok(*a, *b, *d, g).then(|| cap_inner(*a, *b, g)) },
            Prim::Poly(hs) => Some(hs.clone()),
            Prim::Clip { .. } => None,
        }
    }
}

/// A witness that two primitives touch: a lattice point in both. (Lean: `checkWit`.)
pub fn check_wit(a: &Prim, b: &Prim, p: Pt) -> bool { a.covers(p) && b.covers(p) }

/// Farkas: multipliers `l_i >= 0` with `sum l_i (a_i, b_i) = 0` and `sum l_i c_i < 0`. (Lean: `farkas`.)
pub fn farkas(ls: &[(i128, HP)]) -> bool {
    let (mut sa, mut sb, mut sc) = (0i128, 0i128, 0i128);
    for (l, h) in ls {
        if *l < 0 { return false }
        let (Some(x), Some(y), Some(z)) = (l.checked_mul(h.a as i128), l.checked_mul(h.b as i128), l.checked_mul(h.c)) else { return false };
        let (Some(x), Some(y), Some(z)) = (sa.checked_add(x), sb.checked_add(y), sc.checked_add(z)) else { return false };
        sa = x; sb = y; sc = z;
    }
    sa == 0 && sb == 0 && sc < 0
}

/// A separation certificate: multipliers on half-planes enclosing the first primitive, and on half-planes enclosing the second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SepCert { pub ha: Vec<(i128, HP)>, pub hb: Vec<(i128, HP)> }

/// (Lean: `checkSep`; `checkSep_sound`: when it passes the two primitives share no lattice point.)
pub fn check_sep(a: &Prim, b: &Prim, c: &SepCert) -> bool {
    if !(c.ha.iter().all(|lh| a.encl(&lh.1)) && c.hb.iter().all(|lh| b.encl(&lh.1))) { return false }
    let all: Vec<(i128, HP)> = c.ha.iter().chain(c.hb.iter()).cloned().collect();
    farkas(&all)
}
/// (Lean: `checkEmpty`: the primitive covers no lattice point.)
pub fn check_empty(a: &Prim, ls: &[(i128, HP)]) -> bool { ls.iter().all(|lh| a.encl(&lh.1)) && farkas(ls) }

/// The pieces of the polygon `q` outside the convex polygon `c`. (Lean: `cutPoly`, `cut_exact`: a lattice point is in a piece exactly
/// when it is in `q` and not in `c`.)
pub fn cut_poly(k: u64, q: &[HP], c: &[HP]) -> Vec<Vec<HP>> {
    let mut out = Vec::with_capacity(c.len());
    let mut done: Vec<HP> = vec![]; // newest first, as Lean's list
    for h in c {
        let mut piece = Vec::with_capacity(1 + done.len() + q.len());
        piece.push(h.neg()); piece.extend(done.iter().cloned()); piece.extend(q.iter().cloned());
        out.push(piece);
        done.insert(0, h.seam(k));
    }
    out
}

/// An object of the image: dark or clear, a union of convex pieces. (Lean: `Obj`.)
#[derive(Clone, Debug, PartialEq)]
pub struct Obj { pub dark: bool, pub pieces: Vec<Prim> }
impl Obj { pub fn covers(&self, p: Pt) -> bool { self.pieces.iter().any(|q| q.covers(p)) } }
/// The copper-occupancy predicate of a layer: its objects painted in order. (Lean: `occ`.)
pub fn occ(objs: &[Obj], p: Pt) -> bool { objs.iter().fold(false, |cu, o| if o.covers(p) { o.dark } else { cu }) }

/// A conductor: a copper atom on a layer (`lo == hi`, not a barrel) or a plated barrel through layers `lo..=hi`. (Lean: `Node`.)
#[derive(Clone, Debug, PartialEq)]
pub struct Node { pub barrel: bool, pub lo: u32, pub hi: u32, pub prim: Prim }
/// Whether the layers allow two nodes to join. (Lean: `compat`.)
pub fn compat(a: &Node, b: &Node) -> bool {
    match (a.barrel, b.barrel) {
        (false, false) => a.lo == b.lo,
        (false, true) => b.lo <= a.lo && a.lo <= b.hi,
        (true, false) => a.lo <= b.lo && b.lo <= a.hi,
        (true, true) => a.lo <= b.hi && b.lo <= a.hi,
    }
}
/// (Lean: `edgeWit`.)
pub fn edge_wit(nodes: &[Node], i: usize, j: usize, w: Pt) -> bool {
    match (nodes.get(i), nodes.get(j)) { (Some(a), Some(b)) => compat(a, b) && check_wit(&a.prim, &b.prim, w), _ => false }
}

/// A labelling with its spanning forest: each node a root labelled with its own number, or hung from a shallower node of the same
/// label by a witnessed join. (Lean: `Forest`, `treeOK`; `tree_sound`: nodes with one label are connected.)
#[derive(Clone, Debug, Default)]
pub struct Forest { pub lab: Vec<usize>, pub par: Vec<usize>, pub dep: Vec<usize>, pub wit: Vec<Pt> }
pub fn tree_ok(nodes: &[Node], f: &Forest) -> bool {
    if f.lab.len() != nodes.len() || f.par.len() != nodes.len() || f.dep.len() != nodes.len() || f.wit.len() != nodes.len() { return false }
    (0..nodes.len()).all(|i| {
        let p = f.par[i];
        if p == i { f.lab[i] == i } else { p < nodes.len() && f.dep[p] < f.dep[i] && f.lab[p] == f.lab[i] && edge_wit(nodes, i, p, f.wit[i]) }
    })
}
/// (Lean: `sepOK`.)
pub fn sep_ok(nodes: &[Node], certs: &dyn Fn(usize, usize) -> Option<SepCert>, i: usize, j: usize) -> bool {
    let (a, b) = (&nodes[i], &nodes[j]);
    !compat(a, b) || certs(i, j).map_or(false, |c| check_sep(&a.prim, &b.prim, &c))
}
/// Every pair of nodes has one label or is apart. (Lean: `closedOK`; `closed_sound`: connected nodes have one label.) Quadratic, as
/// the definition is: the audit of an extraction. `Extraction::closed_on_candidates` is the same over the pairs whose boxes meet.
pub fn closed_ok(nodes: &[Node], lab: &[usize], certs: &dyn Fn(usize, usize) -> Option<SepCert>) -> bool {
    (0..nodes.len()).all(|i| (0..nodes.len()).all(|j| lab[i] == lab[j] || sep_ok(nodes, certs, i, j)))
}

/// A pad: a conductor node that is a pin, and the number of the schematic net of that pin. (Lean: `Pad`.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pad { pub node: usize, pub net: usize }
/// The copper's partition of the pads is the schematic's. (Lean: `verifyIso`; `iso_bijection`.)
pub fn verify_iso(lab: &[usize], pads: &[Pad]) -> bool {
    pads.iter().all(|p| pads.iter().all(|q| (lab[p.node] == lab[q.node]) == (p.net == q.net)))
}
/// A chain of conductors from `i` to `j`: at each hop the next node and the witness point. (Lean: `checkPath`.)
pub fn check_path(nodes: &[Node], i: usize, hops: &[(usize, Pt)], j: usize) -> bool {
    let mut at = i;
    for (k, w) in hops { if !edge_wit(nodes, at, *k, *w) { return false } at = *k }
    at == j
}
/// (Lean: `checkShort`; `short_sound`: different schematic nets, and connected.)
pub fn check_short(nodes: &[Node], p: Pad, q: Pad, hops: &[(usize, Pt)]) -> bool { p.net != q.net && check_path(nodes, p.node, hops, q.node) }
/// (Lean: `checkOpen`; `open_sound`: one schematic net, and not connected.)
pub fn check_open(nodes: &[Node], lab: &[usize], certs: &dyn Fn(usize, usize) -> Option<SepCert>, p: Pad, q: Pad) -> bool {
    p.net == q.net && closed_ok(nodes, lab, certs) && lab[p.node] != lab[q.node]
}

// ================================================================== 3. SEARCH (not trusted) ==================================================================
// Floats are used here, and only here, to guess: where a common point may be, which direction may separate. Each guess is then put to
// the kernel's exact check; a wrong guess costs a certificate, never a wrong answer.

type F2 = (f64, f64);
fn fl(p: Pt, o: Pt) -> F2 { ((p.x - o.x) as f64, (p.y - o.y) as f64) }
fn in_limit(p: Pt) -> bool { p.x.abs() <= LIMIT && p.y.abs() <= LIMIT }
/// The lattice points about a real one (local to `o`): the nearest and the four around.
fn round4(v: F2, o: Pt, out: &mut Vec<Pt>) {
    if !(v.0.is_finite() && v.1.is_finite()) || v.0.abs() > 4e9 || v.1.abs() > 4e9 { return }
    out.push(Pt { x: o.x + v.0.round() as i64, y: o.y + v.1.round() as i64 });
    for (x, y) in [(v.0.floor(), v.1.floor()), (v.0.ceil(), v.1.floor()), (v.0.floor(), v.1.ceil()), (v.0.ceil(), v.1.ceil())] { out.push(Pt { x: o.x + x as i64, y: o.y + y as i64 }) }
}
/// The closest points of two segments.
fn seg_seg(p1: F2, q1: F2, p2: F2, q2: F2) -> (F2, F2) {
    let (d1, d2, r) = ((q1.0 - p1.0, q1.1 - p1.1), (q2.0 - p2.0, q2.1 - p2.1), (p1.0 - p2.0, p1.1 - p2.1));
    let (a, e, f) = (d1.0 * d1.0 + d1.1 * d1.1, d2.0 * d2.0 + d2.1 * d2.1, d2.0 * r.0 + d2.1 * r.1);
    let cl = |x: f64| x.clamp(0.0, 1.0);
    let (s, t);
    if a <= 0.0 && e <= 0.0 { s = 0.0; t = 0.0 }
    else if a <= 0.0 { s = 0.0; t = cl(f / e) }
    else {
        let c = d1.0 * r.0 + d1.1 * r.1;
        if e <= 0.0 { t = 0.0; s = cl(-c / a) }
        else {
            let b = d1.0 * d2.0 + d1.1 * d2.1; let den = a * e - b * b;
            let s0 = if den > 0.0 { cl((b * f - c * e) / den) } else { 0.0 };
            let t0 = (b * s0 + f) / e;
            if t0 < 0.0 { t = 0.0; s = cl(-c / a) } else if t0 > 1.0 { t = 1.0; s = cl((b - c) / a) } else { t = t0; s = s0 }
        }
    }
    ((p1.0 + d1.0 * s, p1.1 + d1.1 * s), (p2.0 + d2.0 * t, p2.1 + d2.1 * t))
}
/// A half-plane about `o`, as floats: (a, b, c - a o.x - b o.y), the offset taken exactly before it is rounded.
fn local(h: &HP, o: Pt) -> (f64, f64, f64) { (h.a as f64, h.b as f64, (h.c - h.a as i128 * o.x as i128 - h.b as i128 * o.y as i128) as f64) }
/// The corners (about `o`) of the polygon of these half-planes, near enough.
fn poly_verts(hs: &[HP], o: Pt) -> Vec<F2> {
    let l: Vec<(f64, f64, f64)> = hs.iter().map(|h| local(h, o)).collect();
    let mut out = vec![];
    for i in 0..l.len() { for j in i + 1..l.len() {
        let det = l[i].0 * l[j].1 - l[j].0 * l[i].1;
        if det.abs() < 1e-9 * (l[i].0.abs() + l[i].1.abs()) * (l[j].0.abs() + l[j].1.abs()) { continue }
        let (x, y) = ((l[i].2 * l[j].1 - l[j].2 * l[i].1) / det, (l[i].0 * l[j].2 - l[j].0 * l[i].2) / det);
        if l.iter().all(|h| h.0 * x + h.1 * y <= h.2 + 1e-6 * (h.0.abs() + h.1.abs()).max(1.0)) { out.push((x, y)) }
    } }
    out
}
fn centroid(v: &[F2]) -> F2 { let n = v.len().max(1) as f64; (v.iter().map(|p| p.0).sum::<f64>() / n, v.iter().map(|p| p.1).sum::<f64>() / n) }
fn toward(v: F2, c: F2, by: f64) -> F2 { let (dx, dy) = (c.0 - v.0, c.1 - v.1); let l = dx.hypot(dy); if l <= by { c } else { (v.0 + dx / l * by, v.1 + dy / l * by) } }

fn cap_poly_cands(a: Pt, b: Pt, d: i64, hs: &[HP], out: &mut Vec<Pt>) {
    out.push(a); out.push(b);
    let o = a; let (fa, fb) = ((0.0, 0.0), fl(b, o)); let r = d as f64 / 2.0;
    let l: Vec<(f64, f64, f64)> = hs.iter().map(|h| local(h, o)).collect();
    // the part of the axis inside the polygon
    let (mut t0, mut t1, mut some) = (0.0f64, 1.0f64, true);
    for h in &l {
        let (va, vb) = (h.0 * fa.0 + h.1 * fa.1 - h.2, h.0 * fb.0 + h.1 * fb.1 - h.2);
        if va <= 0.0 && vb <= 0.0 { continue }
        if va > 0.0 && vb > 0.0 { some = false; break }
        let t = va / (va - vb);
        if va > 0.0 { t0 = t0.max(t) } else { t1 = t1.min(t) }
    }
    if some && t0 <= t1 { for t in [(t0 + t1) / 2.0, t0, t1] { round4((fb.0 * t, fb.1 * t), o, out) } }
    // the polygon's corners and edges near the axis
    let v = poly_verts(hs, o);
    if v.is_empty() { return }
    let c = centroid(&v);
    let mut ord: Vec<F2> = v.clone();
    ord.sort_by(|p, q| (p.1 - c.1).atan2(p.0 - c.0).partial_cmp(&(q.1 - c.1).atan2(q.0 - c.0)).unwrap_or(std::cmp::Ordering::Equal));
    for k in 0..ord.len() {
        let (p, q) = (ord[k], ord[(k + 1) % ord.len()]);
        let (s, e) = seg_seg(fa, fb, p, q);
        if (s.0 - e.0).hypot(s.1 - e.1) <= r + 2.0 { round4(e, o, out); round4(toward(e, c, 1.0), o, out); round4(toward(e, s, 1.0), o, out) }
    }
}

/// How the search looks at a primitive: a clipped stroke as its stroke, and as the polygon of its half-planes closed by sides about
/// the stroke. (Guesses only: what is found is checked on the primitive itself.)
fn views(p: &Prim) -> Vec<Prim> {
    match p {
        Prim::Clip { a, b, d, hs } => { let mut all = hs.clone(); all.extend(outer_of_cap(*a, *b, *d).unwrap_or_else(|| box_hps(&cap_box(*a, *b, *d)).to_vec())); vec![Prim::Poly(all), Prim::Cap { a: *a, b: *b, d: *d }] }
        _ => vec![p.clone()],
    }
}
fn clipped(p: &Prim) -> bool { matches!(p, Prim::Clip { .. }) }
/// The guesses: the likeliest first.
fn wit_cands(a: &Prim, b: &Prim, o: Pt) -> Vec<Pt> {
    let mut c: Vec<Pt> = Vec::with_capacity(32);
    if clipped(a) || clipped(b) { for x in views(a) { for y in views(b) { c.extend(wit_cands(&x, &y, o)) } } return c }
    match (a, b) {
        (Prim::Cap { a: a1, b: b1, d: d1 }, Prim::Cap { a: a2, b: b2, d: d2 }) => {
            let o = *a1;
            let (p, q) = seg_seg(fl(*a1, o), fl(*b1, o), fl(*a2, o), fl(*b2, o));
            let (r1, r2) = (*d1 as f64 / 2.0, *d2 as f64 / 2.0);
            let k = if r1 + r2 > 0.0 { r1 / (r1 + r2) } else { 0.5 };
            round4((p.0 + (q.0 - p.0) * k, p.1 + (q.1 - p.1) * k), o, &mut c); round4(p, o, &mut c); round4(q, o, &mut c);
            c.extend([*a1, *b1, *a2, *b2]);
        }
        (Prim::Cap { a, b, d }, Prim::Poly(hs)) | (Prim::Poly(hs), Prim::Cap { a, b, d }) => cap_poly_cands(*a, *b, *d, hs, &mut c),
        (Prim::Poly(h1), Prim::Poly(h2)) => {
            let all: Vec<HP> = h1.iter().chain(h2.iter()).cloned().collect();
            let v = poly_verts(&all, o);
            if v.is_empty() { return c }
            let cen = centroid(&v);
            round4(cen, o, &mut c);
            for p in &v { round4(*p, o, &mut c); round4(toward(*p, cen, 1.0), o, &mut c) }
        }
        _ => {}
    }
    c
}

fn isqrt_ceil(n: u128) -> u128 {
    let mut x = (n as f64).sqrt() as u128;
    while x.checked_mul(x).map_or(true, |s| s > n) { x -= 1 }
    while (x + 1).checked_mul(x + 1).map_or(false, |s| s <= n) { x += 1 }
    if x * x == n { x } else { x + 1 }
}
/// An inscribed rectangle cut out for MAY. Fit it across the copper's narrow
/// dimension when a round tool can cut all the way across but a square cannot.
fn inner_of_cap(c: &Prim, bb: &Box4) -> Option<Vec<HP>> {
    let Prim::Cap { a, b, d } = c else { return None };
    let fl = |n: u128| { let s = isqrt_ceil(n); if s * s == n { s } else { s - 1 } };
    let d2 = (*d as u128).pow(2);
    if a == b {
        let square = fl(d2 / 8) as i64;
        let x = (a.x - bb[0]).max(bb[2] - a.x);
        let y = (a.y - bb[1]).max(bb[3] - a.y);
        let wide = x.min(y);
        if wide > square && wide <= d / 2 {
            let narrow = fl(d2 / 4 - (wide as u128).pow(2)) as i64;
            return if x < y { c.inner(wide, narrow) } else { c.inner(narrow, wide) }
        }
        return c.inner(square, square)
    }
    let (ux, uy) = ((b.x - a.x) as i128, (b.y - a.y) as i128);
    let g = fl(d2.checked_mul((ux * ux + uy * uy) as u128)?) / 2;
    c.inner(g.try_into().ok()?, 0)
}
/// The least half-plane of normal `n` the kernel accepts around a stroke.
fn cap_support(a: Pt, b: Pt, d: i64, n: (i64, i64)) -> Option<HP> {
    let (nx, ny) = (n.0 as i128, n.1 as i128);
    let m = (nx * a.x as i128 + ny * a.y as i128).max(nx * b.x as i128 + ny * b.y as i128);
    let n2 = (nx * nx + ny * ny) as u128;
    let s = isqrt_ceil((d as u128 * d as u128).checked_mul(n2)?);
    let h = HP { a: n.0, b: n.1, c: m.checked_add(((s + 1) / 2) as i128)? };
    cap_in_half(a, b, d, &h).then_some(h)
}
/// An upper bound of `n . p` over a primitive: multipliers on half-planes that enclose it, summing to `det n`.
struct Bound { ls: Vec<(i128, HP)>, det: i128 }
impl Bound { fn val(&self) -> f64 { self.ls.iter().map(|(l, h)| *l as f64 * h.c as f64).sum::<f64>() / self.det as f64 } }
fn bound(p: &Prim, n: (i64, i64)) -> Option<Bound> {
    match p {
        Prim::Cap { a, b, d } => cap_support(*a, *b, *d, n).map(|h| Bound { ls: vec![(1, h)], det: 1 }),
        // the stroke's own bound or its half-planes': each is of half-planes the kernel takes as enclosing it
        Prim::Clip { a, b, d, hs } => match (cap_support(*a, *b, *d, n).map(|h| Bound { ls: vec![(1, h)], det: 1 }), bound(&Prim::Poly(hs.clone()), n)) { (Some(x), Some(y)) => Some(if y.val() < x.val() { y } else { x }), (x, y) => x.or(y) },
        Prim::Poly(hs) => {
            let (nx, ny) = (n.0 as i128, n.1 as i128);
            let mut best: Option<Bound> = None;
            let take = |b: Bound, best: &mut Option<Bound>| { if best.as_ref().map_or(true, |x| b.val() < x.val()) { *best = Some(b) } };
            for h in hs {
                let (a, b) = (h.a as i128, h.b as i128);
                if a * ny - b * nx == 0 && a * nx + b * ny > 0 { take(Bound { ls: vec![(nx.abs() + ny.abs(), *h)], det: a.abs() + b.abs() }, &mut best) }
            }
            for i in 0..hs.len() { for j in i + 1..hs.len() {
                let (ai, bi, aj, bj) = (hs[i].a as i128, hs[i].b as i128, hs[j].a as i128, hs[j].b as i128);
                let mut det = ai * bj - aj * bi;
                if det == 0 { continue }
                let (mut li, mut lj) = (nx * bj - ny * aj, ai * ny - bi * nx);
                if det < 0 { det = -det; li = -li; lj = -lj }
                if li < 0 || lj < 0 { continue }
                take(Bound { ls: vec![(li, hs[i]), (lj, hs[j])], det }, &mut best);
            } }
            best
        }
    }
}
fn scaled(v: F2, to: f64) -> Option<(i64, i64)> {
    let m = v.0.abs().max(v.1.abs());
    if !(m > 0.0) || !m.is_finite() { return None }
    let n = ((v.0 / m * to).round() as i64, (v.1 / m * to).round() as i64);
    (n != (0, 0)).then_some(n)
}
fn gcd(a: i64, b: i64) -> i64 { let (mut a, mut b) = (a.abs(), b.abs()); while b != 0 { let t = a % b; a = b; b = t } a.max(1) }
/// A direction kept small enough that its multipliers stay inside `i128`.
fn tame(n: (i64, i64)) -> Option<(i64, i64)> {
    if n == (0, 0) { return None }
    let g = gcd(n.0, n.1); let n = (n.0 / g, n.1 / g);
    if n.0.abs().max(n.1.abs()) > 1 << 24 { scaled((n.0 as f64, n.1 as f64), (1u64 << 24) as f64) } else { Some(n) }
}

/// A separation certificate for two primitives, if the guesses find one.
pub fn find_sep(a: &Prim, b: &Prim, o: Pt) -> Option<SepCert> {
    let ns: Vec<(i64, i64)> = if clipped(a) || clipped(b) { views(a).iter().flat_map(|x| views(b).into_iter().flat_map(move |y| sep_dirs(x, &y)).collect::<Vec<_>>()).collect() } else { sep_dirs(a, b) };
    let _ = o;
    for n in ns {
        if n == (0, 0) { continue }
        let (Some(x), Some(y)) = (bound(a, n), bound(b, (-n.0, -n.1))) else { continue };
        if !(x.val() + y.val() < 0.0) { continue }
        let mul = |ls: &[(i128, HP)], k: i128| -> Option<Vec<(i128, HP)>> { ls.iter().map(|(l, h)| l.checked_mul(k).map(|l| (l, *h))).collect() };
        let (Some(ha), Some(hb)) = (mul(&x.ls, y.det), mul(&y.ls, x.det)) else { continue };
        let c = SepCert { ha, hb };
        if check_sep(a, b, &c) { return Some(c) }
    }
    None
}
/// Directions to try, `a` on the low side.
fn sep_dirs(a: &Prim, b: &Prim) -> Vec<(i64, i64)> {
    let mut ns: Vec<(i64, i64)> = Vec::with_capacity(24);
    let perp = |p: Pt, q: Pt| (-(q.y - p.y), q.x - p.x);
    match (a, b) {
        (Prim::Cap { a: a1, b: b1, .. }, Prim::Cap { a: a2, b: b2, .. }) => {
            let o = *a1;
            let (p, q) = seg_seg(fl(*a1, o), fl(*b1, o), fl(*a2, o), fl(*b2, o));
            ns.extend(scaled((q.0 - p.0, q.1 - p.1), (1u64 << 24) as f64));
            for (s, e) in [(a1, a2), (a1, b2), (b1, a2), (b1, b2)] { ns.push((e.x - s.x, e.y - s.y)) }
            for u in [perp(*a1, *b1), perp(*a2, *b2)] { let g = gcd(u.0, u.1); ns.push((u.0 / g, u.1 / g)); ns.push((-u.0 / g, -u.1 / g)) }
            ns.extend([(1, 0), (-1, 0), (0, 1), (0, -1)]);
        }
        (Prim::Poly(h1), Prim::Poly(h2)) => { ns.extend(h1.iter().map(|h| (h.a, h.b))); ns.extend(h2.iter().map(|h| (-h.a, -h.b))) }
        (Prim::Cap { a: ca, b: cb, .. }, Prim::Poly(hs)) | (Prim::Poly(hs), Prim::Cap { a: ca, b: cb, .. }) => {
            let cap_first = matches!(a, Prim::Cap { .. });
            let sg = if cap_first { 1 } else { -1 };
            // away from each side of the polygon; then from the axis towards each corner
            ns.extend(hs.iter().map(|h| (-sg * h.a, -sg * h.b)));
            let o = *ca; let (fa, fb) = ((0.0, 0.0), fl(*cb, o));
            for v in poly_verts(hs, o) { let (s, _) = seg_seg(fa, fb, v, v); ns.extend(scaled((sg as f64 * (v.0 - s.0), sg as f64 * (v.1 - s.1)), (1u64 << 22) as f64)) }
            let u = perp(*ca, *cb); ns.extend(tame(u)); ns.extend(tame((-u.0, -u.1)));
        }
        _ => {}
    }
    ns
}
/// A certificate that a polygon holds no lattice point (two opposed half-planes, or three), if there is one.
pub fn find_empty(p: &Prim) -> Option<Vec<(i128, HP)>> {
    // the half-planes to combine: a polygon's own; a clipped stroke's own and the stroke's sides facing each of them
    let es: Vec<HP> = match p {
        Prim::Poly(hs) => hs.clone(),
        Prim::Clip { a, b, d, hs } => { let mut es = hs.clone(); for h in hs { if let Some(n) = tame((-h.a, -h.b)) { es.extend(cap_support(*a, *b, *d, n)) } } es }
        Prim::Cap { .. } => return None,
    };
    let hs = &es[..];
    let cr = |x: &HP, y: &HP| x.a as i128 * y.b as i128 - x.b as i128 * y.a as i128;
    for i in 0..hs.len() { for j in i + 1..hs.len() {
        if cr(&hs[i], &hs[j]) == 0 && (hs[i].a as i128 * hs[j].a as i128 + hs[i].b as i128 * hs[j].b as i128) < 0 {
            let c = vec![((hs[j].a.abs() + hs[j].b.abs()) as i128, hs[i]), ((hs[i].a.abs() + hs[i].b.abs()) as i128, hs[j])];
            if check_empty(p, &c) { return Some(c) }
        }
    } }
    for i in 0..hs.len() { for j in i + 1..hs.len() { for k in j + 1..hs.len() {
        let (mut li, mut lj, mut lk) = (cr(&hs[j], &hs[k]), cr(&hs[k], &hs[i]), cr(&hs[i], &hs[j]));
        if li < 0 && lj < 0 && lk < 0 { li = -li; lj = -lj; lk = -lk }
        if li <= 0 || lj <= 0 || lk <= 0 { continue }
        let c = vec![(li, hs[i]), (lj, hs[j]), (lk, hs[k])];
        if check_empty(p, &c) { return Some(c) }
    } } }
    None
}

/// How two primitives stand: a point in both, a certificate that there is none, or neither found.
#[derive(Clone, Debug, PartialEq)]
pub enum Rel { Touch(Pt), Apart(SepCert), Marginal }
pub fn relate(a: &Prim, b: &Prim, o: Pt) -> Rel {
    let c = wit_cands(a, b, o);
    if let Some(p) = c.iter().copied().find(|p| in_limit(*p) && check_wit(a, b, *p)) { return Rel::Touch(p) }
    if let Some(s) = find_sep(a, b, o) { return Rel::Apart(s) }
    // neither: they meet in the plane in very little. The lattice points about the guesses, before giving up
    for q in c.iter().take(9) { for dy in -3..=3 { for dx in -3..=3 { let p = Pt { x: q.x + dx, y: q.y + dy }; if in_limit(p) && check_wit(a, b, p) { return Rel::Touch(p) } } } }
    Rel::Marginal
}

// ================================================================== 2. FRONT END (trusted) ==================================================================

pub type Box4 = [i64; 4];
fn boxes_meet(a: &Box4, b: &Box4) -> bool { a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3] }
/// A box as the four half-planes that are it.
pub fn box_hps(b: &Box4) -> [HP; 4] { [HP { a: 1, b: 0, c: b[2] as i128 }, HP { a: -1, b: 0, c: -(b[0] as i128) }, HP { a: 0, b: 1, c: b[3] as i128 }, HP { a: 0, b: -1, c: -(b[1] as i128) }] }
fn cap_box(a: Pt, b: Pt, d: i64) -> Box4 { let r = (d + 1) / 2; [a.x.min(b.x) - r, a.y.min(b.y) - r, a.x.max(b.x) + r, a.y.max(b.y) + r] }

/// One object of a copper file, in nm: its pieces (each with its box), and what the file says it is (X2 object attributes).
#[derive(Clone, Debug)]
pub struct ObjIn { pub dark: bool, pub pieces: Vec<(Prim, Box4)>, pub net: String, pub part: String, pub pin: String, pub line: usize }
/// A copper layer: its number (1 the top) and its objects in file order.
#[derive(Clone, Debug, Default)]
pub struct LayerIn { pub index: u32, pub name: String, pub objs: Vec<ObjIn> }
/// A drilled hole or slot, plated (a barrel through layers `lo..=hi`) or not.
#[derive(Clone, Debug)]
pub struct Hole { pub prim: Prim, pub bb: Box4, pub plated: bool, pub lo: u32, pub hi: u32, pub file: String, pub line: usize }
/// A fab output set as the engine takes it.
#[derive(Clone, Debug, Default)]
pub struct Board { pub layers: Vec<LayerIn>, pub holes: Vec<Hole>, pub notes: Vec<String>, /// coordinates moved onto the nm lattice (arc chords, formats finer than nm)
    pub off_grid: usize, /// First reason a partial image cannot decide connectivity.
    pub incomplete: Option<String> }

/// Millimetres as the parsers have them to nm. A file's coordinates are decimal with at most 6 places (FSLAX46: integer nm), so the
/// product is within a rounding of an integer and `round` gives that integer back; arc chords (the parser's) fall between and are moved.
fn nm(v: f64, off: &mut usize) -> i64 { let s = v * 1e6; let r = s.round(); if (s - r).abs() > 1e-3 { *off += 1 } r as i64 }

/// The half-plane `a x + b y <= c` of an edge with its normal made primitive and `c` floored: the same lattice points, small numbers,
/// and a level or upright edge comes out as the box's own side.
fn edge_hp(a: i128, b: i128, c: i128) -> HP { let g = gcd(a as i64, b as i64) as i128; HP { a: (a / g) as i64, b: (b / g) as i64, c: c.div_euclid(g) } }

/// A filled outline (any simple or cut-in polygon, even-odd) as convex pieces with integer half-planes: itself when it is convex and
/// small, else the trapezoids between the rows of its corners (left and right sides on two of its own edges), a trapezoid running on
/// down while the same two edges bound it. None when the outline does not close an area or is not one (an odd row).
pub fn region_pieces(pts: &[Pt]) -> Option<Vec<(Prim, Box4)>> {
    let mut v: Vec<Pt> = Vec::with_capacity(pts.len());
    for p in pts { if v.last() != Some(p) { v.push(*p) } }
    while v.len() > 1 && v.first() == v.last() { v.pop(); }
    if v.len() < 3 { return Some(vec![]) }
    let n = v.len();
    let area2: i128 = (0..n).map(|i| { let (p, q) = (v[i], v[(i + 1) % n]); p.x as i128 * q.y as i128 - q.x as i128 * p.y as i128 }).sum();
    if area2 == 0 && n <= 3 { return Some(vec![]) }
    let bb = v.iter().fold([i64::MAX, i64::MAX, i64::MIN, i64::MIN], |b, p| [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)]);
    // convex and small: its own edges
    if n <= 12 && area2 != 0 {
        let s = if area2 > 0 { 1i128 } else { -1 };
        // counter-clockwise: inside is left of each edge p->q: (q-p) x (r-p) >= 0, that is  dy x - dx y <= dy p.x - dx p.y
        let hs: Vec<HP> = (0..n).map(|i| { let (p, q) = (v[i], v[(i + 1) % n]); let (dx, dy) = (s * (q.x - p.x) as i128, s * (q.y - p.y) as i128); edge_hp(dy, -dx, dy * p.x as i128 - dx * p.y as i128) }).collect();
        if v.iter().all(|p| poly_cov(&hs, *p)) { let mut all = box_hps(&bb).to_vec(); for h in hs { if !all.contains(&h) { all.push(h) } } return Some(vec![(Prim::Poly(all), bb)]) }
    }
    // edges going up (y0 < y1); level ones bound nothing
    struct E { x0: i64, y0: i64, x1: i64, y1: i64 }
    let mut es: Vec<E> = (0..n).filter_map(|i| { let (p, q) = (v[i], v[(i + 1) % n]); if p.y == q.y { None } else if p.y < q.y { Some(E { x0: p.x, y0: p.y, x1: q.x, y1: q.y }) } else { Some(E { x0: q.x, y0: q.y, x1: p.x, y1: p.y }) } }).collect();
    es.sort_by_key(|e| e.y0);
    let mut ys: Vec<i64> = v.iter().map(|p| p.y).collect(); ys.sort_unstable(); ys.dedup();
    // x of edge e at height y, times e's rise: compared across edges by cross-multiplying
    let at = |e: &E, y2: i128| -> (i128, i128) { let dy = (e.y1 - e.y0) as i128; (2 * e.x0 as i128 * dy + (e.x1 - e.x0) as i128 * (y2 - 2 * e.y0 as i128), 2 * dy) };
    let cmp_at = |a: &E, b: &E, y2: i128| -> std::cmp::Ordering { let ((na, da), (nb, db)) = (at(a, y2), at(b, y2)); (na * db).cmp(&(nb * da)) };
    let mut out: Vec<(Prim, Box4)> = vec![];
    let mut open: HashMap<(usize, usize), usize> = HashMap::new(); // (left edge, right edge) -> the piece still running, ending at this row
    let (mut next, mut active): (usize, Vec<usize>) = (0, vec![]);
    for w in ys.windows(2) {
        let (ya, yb) = (w[0], w[1]);
        active.retain(|&k| es[k].y1 > ya);
        while next < es.len() && es[next].y0 <= ya { if es[next].y1 > ya { active.push(next) } next += 1 }
        let (lo2, mid2, hi2) = (2 * ya as i128, ya as i128 + yb as i128, 2 * yb as i128);
        active.sort_by(|&a, &b| cmp_at(&es[a], &es[b], mid2).then(cmp_at(&es[a], &es[b], lo2)).then(cmp_at(&es[a], &es[b], hi2)).then(a.cmp(&b)));
        if active.len() % 2 != 0 { return None }
        let mut now: HashMap<(usize, usize), usize> = HashMap::new();
        for pair in active.chunks_exact(2) {
            let (l, r) = (&es[pair[0]], &es[pair[1]]);
            // nothing between them (a cut-in's two sides, one on the other)
            if cmp_at(l, r, lo2).is_eq() && cmp_at(l, r, hi2).is_eq() { continue }
            if let Some(&k) = open.get(&(pair[0], pair[1])) {
                // the same two edges as in the row above: the piece runs on
                let (Prim::Poly(hs), bb) = &mut out[k] else { unreachable!() };
                let xs = [at(l, hi2), at(r, hi2)];
                bb[3] = yb; bb[0] = bb[0].min(xs[0].0.div_euclid(xs[0].1) as i64); bb[2] = bb[2].max(-((-xs[1].0).div_euclid(xs[1].1)) as i64);
                let nb = box_hps(bb); hs[..4].copy_from_slice(&nb);
                now.insert((pair[0], pair[1]), k);
                continue
            }
            let (xl, xr) = ([at(l, lo2), at(l, hi2)], [at(r, lo2), at(r, hi2)]);
            let x_min = xl.iter().map(|(n, d)| n.div_euclid(*d)).min().unwrap() as i64;
            let x_max = xr.iter().map(|(n, d)| -((-n).div_euclid(*d))).max().unwrap() as i64;
            let bb = [x_min, ya, x_max, yb];
            let mut hs = box_hps(&bb).to_vec();
            // right of the left edge (going up): dx (y - y0) - dy (x - x0) <= 0; left of the right edge: the other way
            let (dx, dy) = ((l.x1 - l.x0) as i128, (l.y1 - l.y0) as i128);
            let hl = edge_hp(-dy, dx, dx * l.y0 as i128 - dy * l.x0 as i128);
            let (dx, dy) = ((r.x1 - r.x0) as i128, (r.y1 - r.y0) as i128);
            let hr = edge_hp(dy, -dx, dy * r.x0 as i128 - dx * r.y0 as i128);
            // an upright edge is the box's own side (and stays so while the piece runs on: the same edge)
            for h in [hl, hr] { if h.b != 0 { hs.push(h) } }
            now.insert((pair[0], pair[1]), out.len());
            out.push((Prim::Poly(hs), bb));
        }
        open = now;
    }
    Some(out)
}

/// A parsed copper Gerber as a layer in nm.
pub fn layer_in(index: u32, name: &str, g: &rs274x::Layer, notes: &mut Vec<String>, off: &mut usize) -> LayerIn {
    let mut objs = Vec::with_capacity(g.objs.len());
    let pt = |p: (f64, f64), off: &mut usize| Pt { x: nm(p.0, off), y: nm(p.1, off) };
    let mut out_of_range = 0usize;
    for o in &g.objs {
        let pieces: Vec<(Prim, Box4)> = match &o.shape {
            rs274x::Shape::Disc { c, r } => { let (c, d) = (pt(*c, off), nm(2.0 * r, off)); vec![(Prim::Cap { a: c, b: c, d }, cap_box(c, c, d))] }
            rs274x::Shape::Stroke { ps, w } => {
                let d = nm(*w, off); let q: Vec<Pt> = ps.iter().map(|p| pt(*p, off)).collect();
                if q.len() == 1 { vec![(Prim::Cap { a: q[0], b: q[0], d }, cap_box(q[0], q[0], d))] } else { q.windows(2).map(|s| (Prim::Cap { a: s[0], b: s[1], d }, cap_box(s[0], s[1], d))).collect() }
            }
            rs274x::Shape::Poly { ps } => {
                let q: Vec<Pt> = ps.iter().map(|p| pt(*p, off)).collect();
                match region_pieces(&q) { Some(v) => v, None => { notes.push(format!("{name}:{}: a region that is not a closed outline: not read", o.line)); vec![] } }
            }
        };
        if pieces.iter().any(|(_, b)| b.iter().any(|c| c.abs() > LIMIT - 4)) { out_of_range += 1; continue }
        if pieces.is_empty() { continue }
        objs.push(ObjIn { dark: o.dark, pieces, net: o.owner.net.clone(), part: o.owner.part.clone(), pin: o.owner.pin.clone(), line: o.line });
    }
    if out_of_range > 0 { notes.push(format!("{name}: {out_of_range} objects beyond {} mm of the origin: not read (the kernel's range)", LIMIT / 1_000_000)) }
    for (line, e) in g.errors.iter().take(8) { notes.push(format!("{name}:{line}: {e}")) }
    LayerIn { index, name: name.to_string(), objs }
}

/// The copper layer number a file is, by its X2 function ("Copper,L2,Inr"), else by its name; 0 for the bottom when only the name says
/// so (it is put after the last inner layer), None for a file that is not copper.
pub fn copper_index(function: &str, name: &str) -> Option<u32> {
    let p: Vec<&str> = function.split(',').map(str::trim).collect();
    if p.first().map_or(false, |x| x.eq_ignore_ascii_case("copper")) { return p.get(1).and_then(|l| l.strip_prefix('L')).and_then(|l| l.parse().ok()) }
    if !function.is_empty() { return None }
    let n = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let (stem, ext) = n.rsplit_once('.').unwrap_or((n, ""));
    let ext = ext.to_ascii_lowercase();
    if stem.ends_with("F_Cu") || ext == "gtl" { return Some(1) }
    if stem.ends_with("B_Cu") || ext == "gbl" { return Some(0) }
    if let Some(p) = stem.rfind("In") { if let Some(k) = stem[p + 2..].strip_suffix("_Cu").and_then(|d| d.parse::<u32>().ok()) { return Some(k + 1) } }
    if let Some(k) = ext.strip_prefix('g').and_then(|d| d.parse::<u32>().ok()) { return Some(k + 1) }
    None
}
fn is_drill_name(n: &str) -> bool { let n = n.to_ascii_lowercase(); n.ends_with(".drl") || n.ends_with(".xln") || n.ends_with(".exc") || n.ends_with(".drd") }

/// A set's files (name, text) as a board: the copper layers and the drills. `function_of` gives a file's X2 function from the job
/// file when the set has one (else "").
pub fn board_from_files(files: &[(String, String)], function_of: &dyn Fn(&str) -> String) -> Board {
    let mut b = Board::default();
    let mut drills = vec![];
    for (name, text) in files {
        if is_drill_name(name) {
            drills.push((name.clone(), excellon::parse(text)));
            continue
        }
        let low = name.to_ascii_lowercase();
        if low.ends_with(".gbrjob") || !(low.ends_with(".gbr") || low.rsplit('.').next().map_or(false, |e| e.starts_with('g'))) { continue }
        let g = rs274x::parse(text);
        let job = function_of(name);
        let Some(index) = copper_index(if job.is_empty() { &g.function } else { &job }, name) else { continue };
        if g.negative { b.notes.push(format!("{name}: a negative copper layer: read as the complement inside the set's extent")) }
        let before = b.notes.len();
        let mut l = layer_in(index, name, &g, &mut b.notes, &mut b.off_grid);
        if let Some(problem) = b.notes.get(before) { b.incomplete.get_or_insert_with(|| problem.clone()); }
        if g.negative { l.name.push_str(" (negative)") }
        b.layers.push(l);
    }
    // the bottom, when only its name said so, after the last layer numbered
    let last = b.layers.iter().map(|l| l.index).max().unwrap_or(1);
    for l in b.layers.iter_mut() { if l.index == 0 { l.index = last.max(1) + 1 } }
    b.layers.sort_by_key(|l| l.index);
    let (lo, hi) = (b.layers.first().map_or(1, |l| l.index), b.layers.last().map_or(1, |l| l.index));
    // a negative layer: the frame (the set's extent) dark, then every object turned over (Lean: `negative_layer`)
    let ext = b.layers.iter().flat_map(|l| l.objs.iter()).flat_map(|o| o.pieces.iter()).fold([i64::MAX, i64::MAX, i64::MIN, i64::MIN], |e, (_, q)| [e[0].min(q[0]), e[1].min(q[1]), e[2].max(q[2]), e[3].max(q[3])]);
    for l in b.layers.iter_mut().filter(|l| l.name.ends_with(" (negative)")) {
        for o in l.objs.iter_mut() { o.dark = !o.dark }
        l.objs.insert(0, ObjIn { dark: true, pieces: vec![(Prim::Poly(box_hps(&ext).to_vec()), ext)], net: String::new(), part: String::new(), pin: String::new(), line: 0 });
    }
    for (name, d) in drills {
        let fallback = d.file_plating(&name);
        if let Some((line, e)) = d.errors.first() { b.incomplete.get_or_insert_with(|| format!("{name}:{line}: {e}")); }
        let (l0, l1) = d.span.unwrap_or((lo, hi));
        for (h, line, tool) in &d.holes {
            let Some(plated) = tool.or(fallback) else {
                b.incomplete.get_or_insert_with(|| format!("{name}:{line}: unknown tool plating. Export separate plated and non-plated drill files"));
                continue
            };
            let (a, c, dia) = match h { excellon::Hole::Drill { c, d } => (*c, *c, *d), excellon::Hole::Slot { a, b, d } => (*a, *b, *d) };
            if [a.0, a.1, c.0, c.1, dia].iter().any(|v| !v.is_finite() || v.abs() * 1e6 > LIMIT as f64) {
                b.incomplete.get_or_insert_with(|| format!("{name}:{line}: drill outside the kernel's range"));
                continue
            }
            let (a, c, dia) = (Pt { x: nm(a.0, &mut b.off_grid), y: nm(a.1, &mut b.off_grid) }, Pt { x: nm(c.0, &mut b.off_grid), y: nm(c.1, &mut b.off_grid) }, nm(dia, &mut b.off_grid));
            let bb = cap_box(a, c, dia);
            if dia <= 0 || bb.iter().any(|v| v.abs() > LIMIT - 4) {
                b.incomplete.get_or_insert_with(|| format!("{name}:{line}: drill outside the kernel's range"));
                continue
            }
            b.holes.push(Hole { prim: Prim::Cap { a, b: c, d: dia }, bb, plated, lo: l0, hi: l1, file: name.clone(), line: *line });
        }
        for (line, e) in d.errors.iter().take(8) { b.notes.push(format!("{name}:{line}: {e}")) }
    }
    b
}

/// Whether an atom counts for what is certainly connected (MUST), for what may be (MAY), or both (exact).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Both, MustOnly, MayOnly }

/// A conductor of the board with where it came from.
#[derive(Clone, Debug)]
pub struct Atom { pub node: Node, pub bb: Box4, pub kind: Kind, /// (layer, object) in `Board::layers`, None for a barrel
    pub src: Option<(usize, usize)> }

/// The seam overlap of cut pieces, in lattice steps.
pub const SEAM: u64 = 1;

/// A polygon that encloses a clear stroke (each half-plane checked by the kernel): what is cut out in its place for MUST.
fn outer_of_cap(a: Pt, b: Pt, d: i64) -> Option<Vec<HP>> {
    let mut ns: Vec<(i64, i64)> = vec![(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];
    if a != b { let u = (b.x - a.x, b.y - a.y); for n in [(-u.1, u.0), (u.1, -u.0), u, (-u.0, -u.1)] { ns.extend(tame(n)) } }
    let hs: Vec<HP> = ns.into_iter().filter_map(|n| cap_support(a, b, d, n)).collect();
    (hs.len() >= 8).then_some(hs)
}

/// The atoms of one layer: every dark piece less the clear pieces drawn after it (Lean: `atoms`, `atoms_exact`). Under clear polygons
/// the cut is exact (`cut_poly`: a polygon into polygons, a stroke into clipped strokes; a piece with a certificate that it is empty is
/// dropped, a clear with a certificate that it is apart is skipped: neither changes the points covered; a stroke no clear reaches
/// stays `Cap`, which is `Clip` with no half-planes). Under a clear STROKE the cut is not exact, and the result is two sets: MUST
/// pieces that are copper for certain, MAY pieces that hold all the copper there is.
pub fn layer_atoms(li: usize, l: &LayerIn, holes: &[Hole], out: &mut Vec<Atom>) {
    // Drilling follows all polarity changes, including dark objects drawn over a clear.
    // Index just the cuts so a single tooling hole doesn't make a dark layer quadratic.
    let cuts: Vec<_> = l.objs.iter().enumerate().filter(|(_, o)| !o.dark)
        .flat_map(|(i, o)| o.pieces.iter().map(move |(p, bb)| (i, p, bb)))
        .chain(holes.iter().filter(|h| !h.plated && h.lo <= l.index && l.index <= h.hi)
            .map(|h| (usize::MAX, &h.prim, &h.bb))).collect();
    let node = |prim: Prim| Node { barrel: false, lo: l.index, hi: l.index, prim };
    for (oi, o) in l.objs.iter().enumerate() {
        if !o.dark { continue }
        for (prim, bb) in &o.pieces {
            let mut clears = cuts.iter().filter(|(i, _, cb)| *i > oi && boxes_meet(bb, cb)).peekable();
            if clears.peek().is_none() { out.push(Atom { node: node(prim.clone()), bb: *bb, kind: Kind::Both, src: Some((li, oi)) }); continue }
            let centre = Pt { x: (bb[0] + bb[2]) / 2, y: (bb[1] + bb[3]) / 2 };
            // the piece as half-planes, about a stroke when it is one: a clear cuts the half-planes, the stroke stays
            let (base, q): (Option<(Pt, Pt, i64)>, Vec<HP>) = match prim { Prim::Cap { a, b, d } => (Some((*a, *b, *d)), vec![]), Prim::Poly(q) => (None, q.clone()), Prim::Clip { a, b, d, hs } => (Some((*a, *b, *d)), hs.clone()) };
            let mk = |r: Vec<HP>| match base { Some((a, b, d)) => if r.is_empty() { Prim::Cap { a, b, d } } else { Prim::Clip { a, b, d, hs: r } }, None => Prim::Poly(r) };
            let (mut must, mut may, mut split): (Vec<Vec<HP>>, Vec<Vec<HP>>, bool) = (vec![q], vec![], false);
            let cut = |list: &mut Vec<Vec<HP>>, c: &Prim, by: &[HP]| {
                let mut next = Vec::with_capacity(list.len() + 3);
                for r in list.drain(..) {
                    if find_sep(&mk(r.clone()), c, centre).is_some() { next.push(r); continue }
                    for piece in cut_poly(SEAM, &r, by) { if find_empty(&mk(piece.clone())).is_none() { next.push(piece) } }
                }
                *list = next;
            };
            for &(_, c, _) in clears {
                match c {
                    Prim::Poly(chs) => { cut(&mut must, c, chs); if split { cut(&mut may, c, chs) } }
                    // a clear stroke (were it a clipped one, the same: its whole stroke out of MUST, nothing out of MAY)
                    Prim::Cap { a, b, d } | Prim::Clip { a, b, d, .. } => {
                        if must.iter().all(|r| find_sep(&mk(r.clone()), c, centre).is_some()) { continue }
                        if !split { may = must.clone() }
                        split = true;
                        // MUST: an enclosing polygon cut out (more than the stroke: what is left is copper); MAY: a polygon inside it (less: all the copper is left)
                        match outer_of_cap(*a, *b, *d) { Some(o) => cut(&mut must, &Prim::Poly(o.clone()), &o), None => must.clear() }
                        if let Some(i) = inner_of_cap(c, bb) { cut(&mut may, &Prim::Poly(i.clone()), &i) }
                    }
                }
            }
            if split {
                for r in must { out.push(Atom { node: node(mk(r)), bb: *bb, kind: Kind::MustOnly, src: Some((li, oi)) }) }
                for r in may { out.push(Atom { node: node(mk(r)), bb: *bb, kind: Kind::MayOnly, src: Some((li, oi)) }) }
            } else { for r in must { out.push(Atom { node: node(mk(r)), bb: *bb, kind: Kind::Both, src: Some((li, oi)) }) } }
        }
    }
}

// ================================================================== The extraction ==================================================================

/// The pairs of `idx` whose boxes meet, by a sweep along the axis the boxes are shorter on.
fn sweep(idx: &[usize], atoms: &[Atom], f: &mut dyn FnMut(usize, usize)) {
    let (sx, sy) = idx.iter().fold((0i128, 0i128), |s, &i| (s.0 + (atoms[i].bb[2] - atoms[i].bb[0]) as i128, s.1 + (atoms[i].bb[3] - atoms[i].bb[1]) as i128));
    let ax = if sx <= sy { 0 } else { 1 };
    let mut v: Vec<usize> = idx.to_vec();
    v.sort_by_key(|&i| atoms[i].bb[ax]);
    for (k, &i) in v.iter().enumerate() {
        let hi = atoms[i].bb[ax + 2];
        for &j in &v[k + 1..] {
            if atoms[j].bb[ax] > hi { break }
            if boxes_meet(&atoms[i].bb, &atoms[j].bb) { f(i, j) }
        }
    }
}
struct Uf(Vec<u32>);
impl Uf {
    fn new(n: usize) -> Uf { Uf((0..n as u32).collect()) }
    fn find(&mut self, mut i: usize) -> usize { while self.0[i] as usize != i { let p = self.0[i] as usize; self.0[i] = self.0[p]; i = p } i }
    fn union(&mut self, a: usize, b: usize) -> bool { let (a, b) = (self.find(a), self.find(b)); if a == b { return false } if a < b { self.0[b] = a as u32 } else { self.0[a] = b as u32 } true }
}

/// What the search found, with its certificates: the conductors, the joins with their witness points, the labelling of what is
/// certainly connected with its forest, and the labelling of what may be.
#[derive(Clone, Debug, Default)]
pub struct Extraction {
    pub atoms: Vec<Atom>,
    /// (i, j, point): a lattice point in both
    pub touch: Vec<(u32, u32, Pt)>,
    /// pairs neither witnessed nor separated
    pub marginal: Vec<(u32, u32)>,
    /// Marginal pairs joined by another path. That path might run through a net tie.
    redundant: Vec<(u32, u32)>,
    /// candidate pairs with a separation certificate the kernel passed
    pub apart: usize,
    pub pairs: usize,
    pub must: Forest,
    pub may: Vec<usize>,
    /// every atom exact and no marginal pair: one labelling, `lab i = lab j` exactly when connected (Lean: `extract_exact`)
    pub exact: bool,
}
impl Extraction {
    pub fn nodes(&self) -> Vec<Node> { self.atoms.iter().map(|a| a.node.clone()).collect() }
    /// A separation certificate for a pair, made anew: by their boxes when those are apart, else by search.
    pub fn cert(&self, i: usize, j: usize) -> Option<SepCert> {
        let (a, b) = (&self.atoms[i], &self.atoms[j]);
        let (ha, hb) = (box_hps(&a.bb), box_hps(&b.bb));
        // a's high side below b's low side, on x then y; then the other way round
        for (p, q) in [(0usize, 1usize), (2, 3), (1, 0), (3, 2)] {
            let c = SepCert { ha: vec![(1, ha[p])], hb: vec![(1, hb[q])] };
            if ha[p].c + hb[q].c < 0 && check_sep(&a.node.prim, &b.node.prim, &c) { return Some(c) }
        }
        let o = Pt { x: (a.bb[0].max(b.bb[0]) + a.bb[2].min(b.bb[2])) / 2, y: (a.bb[1].max(b.bb[1]) + a.bb[3].min(b.bb[3])) / 2 };
        find_sep(&a.node.prim, &b.node.prim, o)
    }
    /// The whole audit, as Lean states it: the forest checks, and every pair of nodes has one label or a certificate (quadratic).
    pub fn audit(&self) -> bool {
        let nodes = self.nodes();
        if !tree_ok(&nodes, &self.must) { return false }
        if self.exact { return closed_ok(&nodes, &self.must.lab, &|i, j| self.cert(i, j)) }
        // not exact: what is joined is the forest's word (above); what is apart is said of the MAY conductors, which hold all the
        // copper there may be: every two of them in different classes have a certificate
        let idx: Vec<usize> = (0..nodes.len()).filter(|&i| self.atoms[i].kind != Kind::MustOnly).collect();
        let (sub, lab): (Vec<Node>, Vec<usize>) = (idx.iter().map(|&i| nodes[i].clone()).collect(), idx.iter().map(|&i| self.may[i]).collect());
        closed_ok(&sub, &lab, &|i, j| self.cert(idx[i], idx[j]))
    }
}

/// The conductors of a board and how they stand to each other.
pub fn extract(b: &Board) -> Extraction {
    let mut x = Extraction::default();
    for (li, l) in b.layers.iter().enumerate() { layer_atoms(li, l, &b.holes, &mut x.atoms) }
    let first_barrel = x.atoms.len();
    let tools: Vec<_> = b.holes.iter().filter(|h| !h.plated).collect();
    for h in b.holes.iter().filter(|h| h.plated) {
        // A drill through a barrel can interrupt its plating. Keep the whole barrel only
        // in the upper bound, so it can prove neither a connection nor a disconnection.
        let damaged = tools.iter().any(|t| t.lo <= h.hi && h.lo <= t.hi && boxes_meet(&t.bb, &h.bb)
            && find_sep(&h.prim, &t.prim, Pt { x: h.bb[0], y: h.bb[1] }).is_none());
        let kind = if damaged { Kind::MayOnly } else { Kind::Both };
        x.atoms.push(Atom { node: Node { barrel: true, lo: h.lo, hi: h.hi, prim: h.prim.clone() }, bb: h.bb, kind, src: None })
    }
    let n = x.atoms.len();
    // candidates: the atoms of a layer with each other and with the barrels through it; the barrels with each other
    let mut cands: Vec<(usize, usize)> = vec![];
    for l in &b.layers {
        let idx: Vec<usize> = (0..n).filter(|&i| { let a = &x.atoms[i].node; if a.barrel { a.lo <= l.index && l.index <= a.hi } else { a.lo == l.index } }).collect();
        sweep(&idx, &x.atoms, &mut |i, j| if !(x.atoms[i].node.barrel && x.atoms[j].node.barrel) { cands.push((i.min(j), i.max(j))) });
    }
    let bar: Vec<usize> = (first_barrel..n).collect();
    sweep(&bar, &x.atoms, &mut |i, j| if compat(&x.atoms[i].node, &x.atoms[j].node) { cands.push((i.min(j), i.max(j))) });
    x.pairs = cands.len();
    // each candidate: a witness, a separation, or neither (on as many threads as the machine gives, the order kept)
    let atoms = &x.atoms;
    let one = |&(i, j): &(usize, usize)| -> Option<Rel> {
        let (a, c) = (&atoms[i], &atoms[j]);
        if matches!((a.kind, c.kind), (Kind::MustOnly, Kind::MayOnly) | (Kind::MayOnly, Kind::MustOnly)) { return None }
        let o = Pt { x: (a.bb[0].max(c.bb[0]) + a.bb[2].min(c.bb[2])) / 2, y: (a.bb[1].max(c.bb[1]) + a.bb[3].min(c.bb[3])) / 2 };
        Some(relate(&a.node.prim, &c.node.prim, o))
    };
    let threads = std::thread::available_parallelism().map_or(1, |t| t.get()).min(8).max(1);
    let chunk = (cands.len() / threads).max(4096);
    let rels: Vec<Option<Rel>> = std::thread::scope(|sc| {
        let hs: Vec<_> = cands.chunks(chunk).map(|part| sc.spawn(move || part.iter().map(one).collect::<Vec<_>>())).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    for (&(i, j), r) in cands.iter().zip(rels) {
        match r { Some(Rel::Touch(p)) => x.touch.push((i as u32, j as u32, p)), Some(Rel::Apart(_)) => x.apart += 1, Some(Rel::Marginal) => x.marginal.push((i as u32, j as u32)), None => {} }
    }
    // MUST: the witnessed joins between atoms that are copper for certain; a spanning forest from each class's first node
    let ok_must = |i: usize| atoms[i].kind != Kind::MayOnly;
    let ok_may = |i: usize| atoms[i].kind != Kind::MustOnly;
    let mut uf = Uf::new(n);
    let mut adj: Vec<Vec<(u32, Pt)>> = vec![vec![]; n];
    for &(i, j, p) in &x.touch {
        let (i, j) = (i as usize, j as usize);
        if ok_must(i) && ok_must(j) && uf.union(i, j) { adj[i].push((j as u32, p)); adj[j].push((i as u32, p)) }
    }
    let mut f = Forest { lab: (0..n).map(|i| uf.find(i)).collect(), par: (0..n).collect(), dep: vec![0; n], wit: vec![Pt { x: 0, y: 0 }; n] };
    let mut queue: std::collections::VecDeque<usize> = (0..n).filter(|&i| f.lab[i] == i).collect();
    let mut seen: Vec<bool> = (0..n).map(|i| f.lab[i] == i).collect();
    while let Some(i) = queue.pop_front() {
        for &(j, p) in &adj[i] { let j = j as usize; if !seen[j] { seen[j] = true; f.par[j] = i; f.dep[j] = f.dep[i] + 1; f.wit[j] = p; queue.push_back(j) } }
    }
    x.must = f;
    // MAY: those, and the marginal pairs, between atoms that hold all the copper there may be
    let mut uf = Uf::new(n);
    for &(i, j, _) in &x.touch { if ok_may(i as usize) && ok_may(j as usize) { uf.union(i as usize, j as usize); } }
    for &(i, j) in &x.marginal { if ok_may(i as usize) && ok_may(j as usize) { uf.union(i as usize, j as usize); } }
    x.may = (0..n).map(|i| uf.find(i)).collect();
    // a pair left undecided between two conductors that are joined for certain some other way decides nothing
    let lab = &x.must.lab;
    x.marginal.retain(|&(i, j)| {
        let joined = ok_must(i as usize) && ok_must(j as usize) && lab[i as usize] == lab[j as usize];
        if joined { x.redundant.push((i, j)) }
        !joined
    });
    x.exact = x.marginal.is_empty() && x.atoms.iter().all(|a| a.kind == Kind::Both);
    x
}

// ================================================================== The netlist and the verdict ==================================================================

/// The schematic's netlist: each pin (reference, pin number) and the net it is on.
#[derive(Clone, Debug, Default)]
pub struct Netlist { pub nets: Vec<String>, pub pin_net: HashMap<(String, String), usize> }
impl Netlist {
    pub fn add(&mut self, net: &str, part: &str, pin: &str) {
        let k = match self.nets.iter().position(|n| n == net) { Some(k) => k, None => { self.nets.push(net.to_string()); self.nets.len() - 1 } };
        self.pin_net.insert((part.to_string(), pin.to_string()), k);
    }
    /// A netlist as KiCad exports it (`kicad-cli sch export netlist`: `(net (code ..) (name "GND") (node (ref "C1") (pin "2") ..`), or as
    /// lines `NET: R1.1 C2.2` (`#` a comment).
    pub fn parse(text: &str) -> Netlist {
        let mut n = Netlist::default();
        let quoted = |s: &str, key: &str| -> Option<String> { let p = s.find(key)? + key.len(); let r = s[p..].trim_start(); if let Some(q) = r.strip_prefix('"') { Some(q[..q.find('"')?].to_string()) } else { Some(r[..r.find([')', ' ']).unwrap_or(r.len())].to_string()) } };
        if let Some(start) = text.find("(nets") {
            // one space between words (KiCad 9 writes a net on a line, KiCad 10 a word on a line), what is quoted kept
            let mut flat = String::with_capacity(text.len() - start);
            let (mut quote, mut esc, mut gap) = (false, false, false);
            for ch in text[start..].chars() {
                if quote { flat.push(ch); if esc { esc = false } else if ch == '\\' { esc = true } else if ch == '"' { quote = false } continue }
                if ch.is_whitespace() { gap = true; continue }
                if gap && ch != ')' { flat.push(' ') }
                gap = false;
                if ch == '"' { quote = true }
                flat.push(ch);
            }
            let mut by_name: HashMap<String, usize> = HashMap::new();
            for chunk in flat.split("(net ").skip(1) {
                let Some(name) = quoted(chunk, "(name ") else { continue };
                let k = *by_name.entry(name.clone()).or_insert_with(|| { n.nets.push(name.clone()); n.nets.len() - 1 });
                for node in chunk.split("(node ").skip(1) { if let (Some(r), Some(p)) = (quoted(node, "(ref "), quoted(node, "(pin ")) { n.pin_net.insert((r, p), k); } }
            }
            return n
        }
        let mut by_name: HashMap<String, usize> = HashMap::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((name, pins)) = line.split_once(':') else { continue };
            let k = *by_name.entry(name.trim().to_string()).or_insert_with(|| { n.nets.push(name.trim().to_string()); n.nets.len() - 1 });
            for p in pins.split_whitespace() { if let Some((r, pin)) = p.rsplit_once('.') { n.pin_net.insert((r.to_string(), pin.to_string()), k); } }
        }
        n
    }
    /// The netlist the Gerbers themselves claim (each pad's X2 net attribute): what the board was exported with.
    pub fn from_attrs(b: &Board) -> Netlist {
        let mut n = Netlist::default();
        let mut by_name: HashMap<String, usize> = HashMap::new();
        for o in b.layers.iter().flat_map(|l| l.objs.iter()) {
            if o.part.is_empty() || o.pin.is_empty() || o.net.is_empty() || o.net == "N/C" { continue }
            let k = *by_name.entry(o.net.clone()).or_insert_with(|| { n.nets.push(o.net.clone()); n.nets.len() - 1 });
            n.pin_net.insert((o.part.clone(), o.pin.clone()), k);
        }
        n
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hop { pub node: usize, pub layer: String, pub at: Pt, /// the net the file itself says this conductor is (X2 `TO.N`), "" when it says none
    pub claims: String }
/// A short: two pads on different schematic nets and the chain of conductors that joins them, a witness point (nm) at each link.
#[derive(Clone, Debug)]
pub struct Short { pub a: String, pub b: String, pub net_a: String, pub net_b: String, pub from: usize, pub hops: Vec<Hop>, /// the part whose own etched copper (a closed solder jumper, a net tie) is in the chain, "" when none is
    pub tie: String, /// the chain joins two tied nets without going through their bridges
    pub bypass: bool, /// the kernel's `check_short` passed
    pub checked: bool }
/// An open: two pads on one schematic net with no chain of conductors between them.
#[derive(Clone, Debug)]
pub struct Open { pub net: String, pub a: String, pub b: String, pub islands: usize, /// the nearest the two islands come (nm, for the reader: the proof is the certificates), and where
    pub gap_nm: Option<f64>, pub at: Option<Pt>, /// Non-plated tool at the break, if identified (file, line).
    pub drill: Option<(String, usize)>, pub node_a: usize, pub node_b: usize }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict { /// the copper and barrels connect the pads exactly as the schematic does
    Certified, /// at least one verified short, open or missing pad
    Failed, /// nothing verified wrong, and something could not be decided on the nm lattice
    Inconclusive }
#[derive(Clone, Debug)]
pub struct Report {
    pub verdict: Verdict,
    pub shorts: Vec<Short>, pub opens: Vec<Open>,
    /// what could not be decided, said
    pub undecided: Vec<String>,
    /// pins of the netlist with no pad in the copper; pads of the copper the netlist does not have
    pub missing: Vec<String>, pub unlisted: Vec<String>,
    /// nets joined by a part's own etched copper (a closed solder jumper, a net tie), taken as one net: "A = B (JP1)"
    pub ties: Vec<String>,
    pub atoms: usize, pub barrels: usize, pub pairs: usize, pub touch: usize, pub apart: usize, pub marginal: usize,
    pub pads: usize, pub pad_atoms: usize, pub nets_schematic: usize, pub nets_copper: usize,
    pub exact: bool,
    /// the forest passed `tree_ok`, and (exact, and small enough or asked for) the whole audit passed
    pub forest_ok: bool, pub audited: Option<bool>,
    pub notes: Vec<String>,
}
impl Report {
    pub fn line(&self) -> String {
        format!("{:?}: {} shorts, {} opens, {} undecided, {} missing pads · {} atoms, {} barrels, {} pads on {} nets ({} in copper) · {} pairs: {} touch, {} apart, {} marginal · {}{}",
            self.verdict, self.shorts.len(), self.opens.len(), self.undecided.len(), self.missing.len(), self.atoms, self.barrels, self.pads, self.nets_schematic, self.nets_copper,
            self.pairs, self.touch, self.apart, self.marginal, if self.exact { "exact" } else { "must/may" }, match self.audited { Some(true) => " · audited", Some(false) => " · AUDIT FAILED", None => "" })
    }
}

/// The nearest two primitives come, for the reader (floats): the gap and a lattice point by it.
fn gap(a: &Atom, b: &Atom) -> (f64, Pt) {
    let o = Pt { x: a.bb[0], y: a.bb[1] };
    let segs = |p: &Prim| -> (Vec<(F2, F2)>, f64) { match p {
        Prim::Cap { a, b, d } => (vec![(fl(*a, o), fl(*b, o))], *d as f64 / 2.0),
        Prim::Clip { .. } => { let Prim::Poly(hs) = &views(p)[0] else { unreachable!() }; let v = poly_verts(hs, o); let c = centroid(&v); let mut v = v; v.sort_by(|p, q| (p.1 - c.1).atan2(p.0 - c.0).partial_cmp(&(q.1 - c.1).atan2(q.0 - c.0)).unwrap_or(std::cmp::Ordering::Equal)); ((0..v.len()).map(|k| (v[k], v[(k + 1) % v.len()])).collect(), 0.0) }
        Prim::Poly(hs) => { let v = poly_verts(hs, o); let c = centroid(&v); let mut v = v; v.sort_by(|p, q| (p.1 - c.1).atan2(p.0 - c.0).partial_cmp(&(q.1 - c.1).atan2(q.0 - c.0)).unwrap_or(std::cmp::Ordering::Equal)); ((0..v.len()).map(|k| (v[k], v[(k + 1) % v.len()])).collect(), 0.0) }
    } };
    let ((sa, ra), (sb, rb)) = (segs(&a.node.prim), segs(&b.node.prim));
    let mut best = (f64::MAX, o);
    for (p1, q1) in &sa { for (p2, q2) in &sb {
        let (s, e) = seg_seg(*p1, *q1, *p2, *q2);
        let d = (s.0 - e.0).hypot(s.1 - e.1) - ra - rb;
        if d < best.0 { best = (d, Pt { x: o.x + ((s.0 + e.0) / 2.0).round() as i64, y: o.y + ((s.1 + e.1) / 2.0).round() as i64 }) }
    } }
    best
}

/// A pad atom: the conductor, the pin it is, and the schematic net of that pin.
#[derive(Clone, Debug)]
pub struct PadAtom { pub node: usize, pub name: String, pub net: usize }

/// The pads of an extraction under a netlist, with the pins that have no pad and the pads that have no pin.
pub fn pads_of(b: &Board, x: &Extraction, sch: &Netlist) -> (Vec<PadAtom>, Vec<String>, Vec<String>) {
    let (mut pads, mut seen, mut unlisted) = (vec![], std::collections::HashSet::new(), std::collections::BTreeSet::new());
    for (i, a) in x.atoms.iter().enumerate() {
        let Some((li, oi)) = a.src else { continue };
        let o = &b.layers[li].objs[oi];
        if o.part.is_empty() || o.pin.is_empty() { continue }
        match sch.pin_net.get(&(o.part.clone(), o.pin.clone())) {
            Some(&net) => { seen.insert((o.part.clone(), o.pin.clone())); pads.push(PadAtom { node: i, name: format!("{}.{}", o.part, o.pin), net }) }
            None => { unlisted.insert(format!("{}.{}", o.part, o.pin)); }
        }
    }
    let mut missing: Vec<String> = sch.pin_net.keys().filter(|k| !seen.contains(*k)).map(|(r, p)| format!("{r}.{p}")).collect();
    missing.sort();
    (pads, missing, unlisted.into_iter().collect())
}

/// The largest extraction audited in full without being asked (the audit is quadratic in the conductors).
pub const AUDIT_MAX: usize = 1500;

/// **`verify_gerber_netlist_iso`**: the copper of the set against the schematic's netlist. Certified: every two pads are joined by
/// copper and barrels exactly when the schematic has them on one net (Lean: `verify_sound`). Else what is wrong, each short with its
/// chain and witness points, each open with its two pads (Lean: `short_sound`, `open_sound`).
pub fn verify_gerber_netlist_iso(b: &Board, sch: &Netlist) -> Report { verify_with(b, &extract(b), sch, None) }

/// A bridge is a connected piece of one footprint's pin-less copper touching its own pads on
/// different nets. Pads are terminals here. Joining *through* a pad would swallow e.g. a separate
/// sense spur on that pad, making an external short to the spur disappear with the bridge.
/// A pin-less piece that touches external copper outside its own pads is never lifted as a bridge;
/// if a tie cannot be lifted without such a piece, the tie is marked ambiguous so it cannot certify.
fn tie_groups(b: &Board, x: &Extraction, sch: &Netlist) -> (Vec<(usize, usize, String)>, Vec<bool>, Vec<usize>, Vec<String>) {
    let own = |i: usize| x.atoms[i].src.map(|(li, oi)| &b.layers[li].objs[oi])
        .filter(|o| !o.part.is_empty() && x.atoms[i].kind != Kind::MayOnly);
    if !(0..x.atoms.len()).any(|i| own(i).is_some_and(|o| o.pin.is_empty())) { return (vec![], vec![], vec![], vec![]) }
    let mut own_pads: HashMap<&str, Vec<usize>> = HashMap::new();
    for i in 0..x.atoms.len() {
        if let Some(o) = own(i) { if !o.pin.is_empty() { own_pads.entry(o.part.as_str()).or_default().push(i); } }
    }
    let covered_by_own_pad = |part: &str, layer: u32, p: Pt| {
        own_pads.get(part).is_some_and(|ps| ps.iter().any(|&k| x.atoms[k].node.lo == layer && x.atoms[k].node.prim.covers(p)))
    };
    let mut dirty = vec![false; x.atoms.len()];
    let mut uf = Uf::new(x.atoms.len());
    let mut contacts = vec![];
    for &(i, j, p) in &x.touch {
        let (i, j) = (i as usize, j as usize);
        let (oa, ob) = (own(i), own(j));
        if let Some(a) = oa {
            if a.pin.is_empty() && ob.is_none_or(|o| o.part != a.part) && !covered_by_own_pad(&a.part, x.atoms[i].node.lo, p) {
                dirty[i] = true;
            }
        }
        if let Some(b_obj) = ob {
            if b_obj.pin.is_empty() && oa.is_none_or(|o| o.part != b_obj.part) && !covered_by_own_pad(&b_obj.part, x.atoms[j].node.lo, p) {
                dirty[j] = true;
            }
        }
        let (Some(a), Some(b_obj)) = (oa, ob) else { continue };
        if a.part != b_obj.part { continue }
        match (a.pin.is_empty(), b_obj.pin.is_empty()) {
            (true, true) => { uf.union(i, j); }
            (true, false) => contacts.push((i, b_obj)),
            (false, true) => contacts.push((j, a)),
            (false, false) => {}
        }
    }
    // A concave Gerber polygon is decomposed into multiple convex atoms sharing `src`.
    // If any piece touches external copper outside the part's pads, the whole object does.
    let dirty_srcs: std::collections::HashSet<(usize, usize)> = dirty.iter().enumerate()
        .filter(|(_, d)| **d).filter_map(|(i, _)| x.atoms[i].src).collect();
    if !dirty_srcs.is_empty() {
        for (i, a) in x.atoms.iter().enumerate() {
            if a.src.is_some_and(|s| dirty_srcs.contains(&s)) { dirty[i] = true; }
        }
    }
    let mut by = std::collections::BTreeMap::<_, Vec<usize>>::new();
    let mut atom_nets: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, pad) in contacts {
        if let Some(&net) = sch.pin_net.get(&(pad.part.clone(), pad.pin.clone())) {
            by.entry((uf.find(i), &pad.part)).or_default().push(net);
            atom_nets.entry(i).or_default().push(net);
        }
    }
    for ns in atom_nets.values_mut() { ns.sort_unstable(); ns.dedup(); }
    let mut comp_atoms: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..x.atoms.len() {
        if own(i).is_some_and(|o| o.pin.is_empty()) { comp_atoms.entry(uf.find(i)).or_default().push(i); }
    }
    let mut out = vec![];
    let mut bridges = vec![false; x.atoms.len()];
    let mut ambiguous_nets = vec![];
    let mut ambiguous_parts = vec![];
    let mut any_bridge = false;
    for ((root, part), mut nets) in by {
        nets.sort_unstable(); nets.dedup();
        if nets.len() <= 1 { continue }
        for n in nets.iter().skip(1) { out.push((nets[0], *n, part.clone())) }
        let members = comp_atoms.get(&root).map(Vec::as_slice).unwrap_or(&[]);
        let has_dirty = members.iter().any(|&i| dirty[i]);
        if !has_dirty {
            for &i in members { bridges[i] = true; any_bridge = true; }
        } else {
            // Only lift clean atoms that themselves bridge distinct nets; leave branches
            // reaching external copper in place so any bypass remains visible.
            let mut clean_nets = vec![];
            for &i in members {
                if !dirty[i] {
                    if let Some(ns) = atom_nets.get(&i) {
                        if ns.len() > 1 {
                            bridges[i] = true; any_bridge = true;
                            clean_nets.extend_from_slice(ns);
                        }
                    }
                }
            }
            clean_nets.sort_unstable(); clean_nets.dedup();
            if clean_nets != nets {
                ambiguous_nets.extend_from_slice(&nets);
                if !ambiguous_parts.contains(part) { ambiguous_parts.push(part.clone()); }
            }
        }
    }
    if !any_bridge { bridges.clear(); }
    (out, bridges, ambiguous_nets, ambiguous_parts)
}

/// The netlist with its tied nets made one, and the ties as said in a report ("A = B (JP1)").
fn tied(sch: &Netlist, pairs: Vec<(usize, usize, String)>) -> (Netlist, Vec<String>, Vec<usize>) {
    let (mut sch, mut ties) = (sch.clone(), vec![]);
    // each tie against the nets as they stand (an earlier tie may have moved one of its two)
    let mut now: Vec<usize> = (0..sch.nets.len()).collect();
    for (a, c, part) in pairs {
        let (ka, kb) = (now[a], now[c]);
        if ka == kb { continue }
        ties.push(format!("{} = {} ({})", sch.nets[ka], sch.nets[kb], part));
        let (keep, gone) = (ka.min(kb), ka.max(kb));
        for v in now.iter_mut() { if *v == gone { *v = keep } }
        for v in sch.pin_net.values_mut() { if *v == gone { *v = keep } }
        sch.nets[keep] = format!("{} = {}", sch.nets[keep], sch.nets[gone]);
        sch.nets[gone] = format!("(tied) {}", sch.nets[gone]);
    }
    (sch, ties, now)
}
fn layer_name(b: &Board, x: &Extraction, i: usize) -> String {
    let a = &x.atoms[i];
    match a.src { Some((li, _)) => b.layers[li].name.clone(), None => format!("barrel L{}-L{}", a.node.lo, a.node.hi) }
}

/// Search exactly the graph used to form the classes. A shorter route through a legitimate
/// tie would prove continuity but would say nothing about the extra connection.
fn short_paths<'a>(b: &Board, x: &Extraction, nodes: &[Node], sch: &Netlist, classes: impl Iterator<Item = Vec<&'a PadAtom>>, bridges: &[bool]) -> Vec<Short> {
    let mut shorts = vec![];
    let allowed = |i: usize| x.atoms[i].kind != Kind::MayOnly && (bridges.is_empty() || !bridges[i]);
    let mut adj: Option<Vec<Vec<(u32, Pt)>>> = None;
    for ps in classes {
        let first = ps[0];
        let mut nets_seen = vec![first.net];
        for q in ps.iter().filter(|q| q.net != first.net) {
            if nets_seen.contains(&q.net) { continue }
            nets_seen.push(q.net);
            // the shortest chain, over every witnessed join
            let adj = adj.get_or_insert_with(|| { let mut a = vec![vec![]; nodes.len()]; for &(i, j, p) in &x.touch { if allowed(i as usize) && allowed(j as usize) { a[i as usize].push((j, p)); a[j as usize].push((i, p)) } } a });
            let mut prev: HashMap<usize, (usize, Pt)> = HashMap::new();
            let mut queue = std::collections::VecDeque::from([first.node]);
            while let Some(i) = queue.pop_front() { if i == q.node { break } for &(j, p) in &adj[i] { let j = j as usize; if j != first.node && !prev.contains_key(&j) { prev.insert(j, (i, p)); queue.push_back(j) } } }
            let mut hops = vec![]; let mut at = q.node;
            while at != first.node { let Some(&(i, p)) = prev.get(&at) else { break }; hops.push((at, p)); at = i }
            hops.reverse();
            let checked = check_short(nodes, Pad { node: first.node, net: first.net }, Pad { node: q.node, net: q.net }, &hops);
            let part_of = |k: usize| x.atoms[k].src.map(|(li, oi)| &b.layers[li].objs[oi]).filter(|o| !o.part.is_empty() && o.pin.is_empty()).map(|o| o.part.clone());
            let tie = if bridges.is_empty() { hops.iter().find_map(|(k, _)| part_of(*k)).unwrap_or_default() } else { String::new() };
            shorts.push(Short { a: first.name.clone(), b: q.name.clone(), net_a: sch.nets[first.net].clone(), net_b: sch.nets[q.net].clone(), from: first.node, tie, bypass: !bridges.is_empty(),
                hops: hops.iter().map(|(k, p)| Hop { node: *k, layer: layer_name(b, x, *k), at: *p, claims: x.atoms[*k].src.map_or(String::new(), |(li, oi)| b.layers[li].objs[oi].net.clone()) }).collect(), checked });
        }
    }
    shorts
}

/// Only the intentional bridge nodes are lifted. Keep pads, traces and plated barrels.
fn lifted(x: &Extraction, bridges: &[bool]) -> Uf {
    let mut uf = Uf::new(x.atoms.len());
    for &(i, j, _) in &x.touch {
        let (i, j) = (i as usize, j as usize);
        if !bridges[i] && !bridges[j] && x.atoms[i].kind != Kind::MayOnly && x.atoms[j].kind != Kind::MayOnly { uf.union(i, j); }
    }
    uf
}

/// The full closure already checked every pair with different full labels. A lifted
/// bridge can split one of those classes. Check the newly separated pairs as well.
fn split(bridges: &[bool], labels: &[usize], i: usize, j: usize) -> bool {
    !bridges[i] && !bridges[j] && labels[i] != labels[j]
}

/// The full graph checks continuity and shorts to unrelated nets. Check the original
/// nets within each tied group for a second connection, independent of the bridges.
fn bypasses(b: &Board, x: &Extraction, nodes: &[Node], original: &Netlist, group: &[usize], bridges: &[bool], skip_groups: &std::collections::HashSet<usize>, mut uf: Uf) -> (Vec<Short>, bool) {
    let (pads, _, _) = pads_of(b, x, original);
    let mut classes = std::collections::BTreeMap::<_, Vec<_>>::new();
    for p in pads.iter().filter(|p| x.atoms[p.node].kind != Kind::MayOnly && !skip_groups.contains(&group[p.net])) {
        classes.entry((uf.find(p.node), group[p.net])).or_default().push(p);
    }
    let shorts = short_paths(b, x, nodes, original, classes.into_values(), bridges);
    // A contact redundant in the full graph can be the only possible bypass.
    if x.exact && shorts.is_empty() && !x.redundant.is_empty() {
        for &(i, j) in &x.redundant {
            if !bridges[i as usize] && !bridges[j as usize] { uf.union(i as usize, j as usize); }
        }
        let mut seen = HashMap::new();
        for p in pads.iter().filter(|p| !skip_groups.contains(&group[p.net])) {
            if seen.insert((uf.find(p.node), group[p.net]), p.net).is_some_and(|n| n != p.net) { return (shorts, true) }
        }
    }
    (shorts, false)
}

/// The same over an extraction already made; `audit`: Some(true) to run the quadratic audit whatever the size, Some(false) never.
/// Check joined nets for continuity, then look for independent paths around their bridges.
pub fn verify_with(b: &Board, x: &Extraction, original: &Netlist, audit: Option<bool>) -> Report {
    // Missing geometry can invent both shorts (a lost cut) and opens (a lost barrel).
    if let Some(problem) = &b.incomplete {
        return Report { verdict: Verdict::Inconclusive, undecided: vec![format!("incomplete fab output: {problem}")],
            shorts: vec![], opens: vec![], missing: vec![], unlisted: vec![], ties: vec![], notes: b.notes.clone(),
            atoms: x.atoms.iter().filter(|a| !a.node.barrel).count(), barrels: x.atoms.iter().filter(|a| a.node.barrel).count(),
            pairs: x.pairs, touch: x.touch.len(), apart: x.apart, marginal: x.marginal.len(), pads: 0, pad_atoms: 0,
            nets_schematic: 0, nets_copper: 0, exact: false, forest_ok: false, audited: None }
    }
    let (pairs, bridges, ambiguous_nets, ambiguous_parts) = tie_groups(b, x, original);
    let (merged, ties, group) = tied(original, pairs);
    let sch = &merged;
    let nodes = x.nodes();
    let n = nodes.len();
    let (pads, missing, unlisted) = pads_of(b, x, sch);
    let forest_ok = tree_ok(&nodes, &x.must);
    let must_ok = |p: &PadAtom| x.atoms[p.node].kind != Kind::MayOnly;
    let may_ok = |p: &PadAtom| x.atoms[p.node].kind != Kind::MustOnly;
    let (mut opens, mut undecided) = (vec![], vec![]);
    // shorts: a class of what is certainly connected holding pads of two nets
    let mut by_must = std::collections::BTreeMap::<usize, Vec<&PadAtom>>::new();
    for p in pads.iter().filter(|p| must_ok(p)) { by_must.entry(x.must.lab[p.node]).or_default().push(p) }
    let mut shorts = short_paths(b, x, &nodes, sch, by_must.into_values(), &[]);
    // opens: a net whose pads are in more than one class of what may be connected
    let mut by_net: HashMap<usize, Vec<&PadAtom>> = HashMap::new();
    // A MAY-only remnant of a clipped pad need not exist. Prove an open between
    // intact terminals only, using the full MAY graph for every possible path.
    for p in pads.iter().filter(|p| may_ok(p) && must_ok(p)) { by_net.entry(p.net).or_default().push(p) }
    let mut nets: Vec<(&usize, &Vec<&PadAtom>)> = by_net.iter().collect(); nets.sort_by_key(|c| *c.0);
    for (net, ps) in nets {
        let mut islands: Vec<(usize, &PadAtom)> = vec![];
        for p in ps { let l = x.may[p.node]; if !islands.iter().any(|i| i.0 == l) { islands.push((l, p)) } }
        if islands.len() < 2 { continue }
        let (a, c) = (islands[0].1, islands[1].1);
        // the nearest the two islands come
        let (ia, ib): (Vec<usize>, Vec<usize>) = ((0..n).filter(|&i| x.may[i] == islands[0].0).collect(), (0..n).filter(|&i| x.may[i] == islands[1].0).collect());
        let mut best: Option<(f64, Pt, usize, usize)> = None;
        if ia.len() * ib.len() <= 4_000_000 { for &i in &ia { for &j in &ib {
            let (p, q) = (&x.atoms[i], &x.atoms[j]);
            if !compat(&p.node, &q.node) { continue }
            let far = ((p.bb[0] - q.bb[2]).max(q.bb[0] - p.bb[2]).max(0) as f64).hypot((p.bb[1] - q.bb[3]).max(q.bb[1] - p.bb[3]).max(0) as f64);
            if best.map_or(false, |b| far >= b.0) { continue }
            let g = gap(p, q); if best.map_or(true, |b| g.0 < b.0) { best = Some((g.0, g.1, i, j)) }
        } } }
        // The distance between MAY polygons is not the physical width of a cut.
        // Point at the drill if both sides of the break belong to the same clipped object.
        let mut at = best.map(|g| g.1);
        let drill = best.and_then(|(_, near, i, j)| {
            let (p, q) = (&x.atoms[i], &x.atoms[j]);
            if p.src.is_none() || p.src != q.src || p.kind != Kind::MayOnly || q.kind != Kind::MayOnly { return None }
            let h = b.holes.iter().find(|h| !h.plated && h.lo <= p.node.lo && p.node.lo <= h.hi && h.prim.covers(near))?;
            if let Prim::Cap { a, b, .. } = &h.prim { if a == b { at = Some(*a) } }
            Some((h.file.clone(), h.line))
        });
        opens.push(Open { net: sch.nets[*net].clone(), a: a.name.clone(), b: c.name.clone(), islands: islands.len(),
            gap_nm: best.filter(|_| x.exact).map(|g| g.0), at, drill, node_a: a.node, node_b: c.node });
    }
    // what is neither: one net, may be joined, not certainly; or a pad not certainly there
    if !x.exact {
        let mut by: HashMap<usize, Vec<&PadAtom>> = HashMap::new();
        for p in &pads { by.entry(p.net).or_default().push(p) }
        let mut nets: Vec<(&usize, &Vec<&PadAtom>)> = by.iter().collect(); nets.sort_by_key(|c| *c.0);
        for (net, ps) in nets {
            let must: std::collections::BTreeSet<usize> = ps.iter().filter(|p| must_ok(p)).map(|p| x.must.lab[p.node]).collect();
            let may: std::collections::BTreeSet<usize> = ps.iter().filter(|p| may_ok(p)).map(|p| x.may[p.node]).collect();
            if may.len() == 1 && (must.len() > 1 || ps.iter().any(|p| !must_ok(p))) { undecided.push(format!("net {}: its pads may be joined, but not for certain (copper cut by a round clear, or a contact thinner than 1 nm)", sch.nets[*net])) }
        }
        // two nets that may be joined and are not certainly
        let mut by_may: HashMap<usize, Vec<&PadAtom>> = HashMap::new();
        for p in pads.iter().filter(|p| may_ok(p)) { by_may.entry(x.may[p.node]).or_default().push(p) }
        let mut cls: Vec<(&usize, &Vec<&PadAtom>)> = by_may.iter().collect(); cls.sort_by_key(|c| *c.0);
        for (_, ps) in cls {
            let first = ps[0];
            if let Some(q) = ps.iter().find(|q| q.net != first.net && !(must_ok(first) && must_ok(q) && x.must.lab[first.node] == x.must.lab[q.node])) {
                undecided.push(format!("nets {} and {} ({} and {}): may be joined, but not for certain", sch.nets[first.net], sch.nets[q.net], first.name, q.name))
            }
        }
        for &(i, j) in x.marginal.iter().take(6) { let g = gap(&x.atoms[i as usize], &x.atoms[j as usize]); undecided.push(format!("marginal contact on {} at ({}, {}) nm", layer_name(b, x, i as usize), g.1.x, g.1.y)) }
    }
    let exact_pads: Vec<Pad> = pads.iter().map(|p| Pad { node: p.node, net: p.net }).collect();
    let iso = x.exact && verify_iso(&x.must.lab, &exact_pads);
    // the kernel's word and the grouping above must agree
    debug_assert!(!x.exact || iso == (shorts.is_empty() && opens.is_empty()));
    let mut audited = match audit { Some(false) => None, Some(true) => Some(x.audit()), None => (x.exact && n <= AUDIT_MAX).then(|| x.audit()) };
    if pads.is_empty() && missing.is_empty() {
        undecided.push("no pads could be compared with the netlist".into());
    }
    if !ties.is_empty() {
        for part in &ambiguous_parts {
            undecided.push(format!("net tie {part} touches external copper outside its pads"));
        }
        if !bridges.is_empty() {
            let mut uf = lifted(x, &bridges);
            if x.exact && audited == Some(true) {
                let labels: Vec<_> = (0..n).map(|i| uf.find(i)).collect();
                let closed = (0..n).all(|i| (0..n).all(|j| x.must.lab[i] != x.must.lab[j] ||
                    !split(&bridges, &labels, i, j) || sep_ok(&nodes, &|a, b| x.cert(a, b), i, j)));
                if !closed {
                    audited = Some(false);
                    undecided.push("could not prove separation with the net ties lifted".into());
                }
            }
            let skip_groups: std::collections::HashSet<usize> = ambiguous_nets.iter().map(|&n| group[n]).collect();
            let (extra, uncertain) = bypasses(b, x, &nodes, original, &group, &bridges, &skip_groups, uf);
            shorts.extend(extra);
            if uncertain { undecided.push("a marginal contact may bypass a net tie".into()) }
        }
    }
    let failed = !shorts.is_empty() || !opens.is_empty() || !missing.is_empty();
    let verdict = if failed { Verdict::Failed } else if iso && undecided.is_empty() && forest_ok && audited != Some(false) && shorts.iter().all(|s| s.checked) { Verdict::Certified } else { Verdict::Inconclusive };
    if !failed && !iso && undecided.is_empty() {
        undecided.push(if b.holes.iter().any(|h| !h.plated) && x.atoms.iter().any(|a| a.kind != Kind::Both) {
            "copper is bounded by a round cut. Inspect non-plated drills, slots and clear strokes".into()
        } else { "the extraction is not exact".into() })
    }
    let labs: std::collections::HashSet<usize> = pads.iter().map(|p| x.must.lab[p.node]).collect();
    let names: std::collections::HashSet<&str> = pads.iter().map(|p| p.name.as_str()).collect();
    let nets_s: std::collections::HashSet<usize> = pads.iter().map(|p| p.net).collect();
    Report { verdict, shorts, opens, undecided, missing, unlisted, atoms: x.atoms.iter().filter(|a| !a.node.barrel).count(), barrels: x.atoms.iter().filter(|a| a.node.barrel).count(),
        pairs: x.pairs, touch: x.touch.len(), apart: x.apart, marginal: x.marginal.len(), pads: names.len(), pad_atoms: pads.len(), nets_schematic: nets_s.len(), nets_copper: labs.len(),
        exact: x.exact, forest_ok, audited, ties, notes: b.notes.clone() }
}

// ================================================================== Reading a set, saying a verdict, and the Lean witness ==================================================================

/// A set folder (every Gerber and drill file in it) as a board; the job file's functions are used when there is one.
pub fn board_from_dir(dir: &std::path::Path) -> Board {
    let mut files: Vec<(String, String)> = vec![];
    let mut job = String::new();
    let mut unread = None;
    let mut names: Vec<std::path::PathBuf> = std::fs::read_dir(dir).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect()).unwrap_or_default();
    names.sort();
    for p in names {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = match std::fs::read(&p) {
            Ok(bytes) => bytes,
            Err(e) => {
                let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                if is_drill_name(&name) || ext.starts_with('g') { unread.get_or_insert_with(|| format!("{name}: {e}")); }
                continue
            }
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if name.to_ascii_lowercase().ends_with(".gbrjob") { job = text } else { files.push((name, text)) }
    }
    // "Path": "b-F_Cu.gbr", ... "FileFunction": "Copper,L1,Top"
    let function_of = |name: &str| -> String {
        let Some(p) = job.find(&format!("\"{name}\"")) else { return String::new() };
        let rest = &job[p..job[p..].find('}').map_or(job.len(), |e| p + e)];
        rest.split("\"FileFunction\"").nth(1).and_then(|r| r.split('"').nth(1)).unwrap_or("").to_string()
    };
    let mut b = board_from_files(&files, &function_of);
    b.incomplete = b.incomplete.or(unread);
    b
}

/// Whether the board's copper layers carry any Gerber X2 pad attributes (`TO.P,<ref>,<pin>`).
pub fn has_x2_pads(b: &Board) -> bool {
    b.layers.iter().any(|l| l.objs.iter().any(|o| !o.part.is_empty() && !o.pin.is_empty()))
}

/// The hop in a short's conductor chain where the claimed X2 net first crosses to another net (else the first hop).
pub fn crossing_hop(s: &Short) -> Option<&Hop> {
    let mut prev = s.net_a.as_str();
    for h in &s.hops {
        if !h.claims.is_empty() {
            if h.claims != prev { return Some(h) }
            prev = h.claims.as_str();
        }
    }
    s.hops.first()
}

/// A report as a person reads it.
pub fn describe(r: &Report) -> String {
    let mut s = r.line();
    let mm = |p: Pt| format!("({:.6}, {:.6}) mm", p.x as f64 / 1e6, p.y as f64 / 1e6);
    for x in r.shorts.iter().take(12) {
        s.push_str(&format!("\n  SHORT {} [{}] -- {} [{}]: {} conductors{}", x.a, x.net_a, x.b, x.net_b, x.hops.len() + 1, if x.checked { ", chain checked" } else { ", CHAIN NOT CHECKED" }));
        if x.bypass { s.push_str(", bypasses the net tie") }
        // the links where the file's own net claim changes are where the short is; the rest are said in brief
        let mut prev = x.net_a.clone(); let mut shown = 0;
        for (k, h) in x.hops.iter().enumerate() {
            let turn = !h.claims.is_empty() && h.claims != prev;
            if turn || k == 0 || k + 1 == x.hops.len() { shown += 1; if shown <= 10 { s.push_str(&format!("\n      {} at x={} y={} nm {} on {}{}", if turn { "CROSSES" } else { "joined " }, h.at.x, h.at.y, mm(h.at), h.layer, if h.claims.is_empty() { String::new() } else { format!(" (to copper claiming {})", h.claims) })) } }
            if !h.claims.is_empty() { prev = h.claims.clone() }
        }
    }
    for x in r.opens.iter().take(12) {
        s.push_str(&format!("\n  OPEN  net {}: {} | {} ({} islands)", x.net, x.a, x.b, x.islands));
        if let (Some(g), Some(p)) = (x.gap_nm, x.at) { s.push_str(&format!(": nearest {:.0} nm apart by x={} y={} nm {}", g, p.x, p.y, mm(p))) }
        if let (Some((file, line)), Some(p)) = (&x.drill, x.at) { s.push_str(&format!(": non-plated tool {file}:{line} at {}", mm(p))) }
    }
    for u in r.undecided.iter().take(8) { s.push_str(&format!("\n  UNDECIDED {u}")) }
    for t in &r.ties { s.push_str(&format!("\n  TIE   {t}: joined by the part's own copper, taken as one net")) }
    if !r.missing.is_empty() { s.push_str(&format!("\n  MISSING pads ({}): {}", r.missing.len(), r.missing.iter().take(12).cloned().collect::<Vec<_>>().join(" "))) }
    if !r.unlisted.is_empty() { s.push_str(&format!("\n  not in the netlist ({}): {}", r.unlisted.len(), r.unlisted.iter().take(12).cloned().collect::<Vec<_>>().join(" "))) }
    for n in r.notes.iter().take(6) { s.push_str(&format!("\n  note: {n}")) }
    s
}

/// The largest extraction written out for Lean (its kernel checks every pair of conductors).
pub const LEAN_MAX: usize = 256;

/// The extraction as a Lean file that states, and has Lean's kernel check, the verdict: for a set that passes,
/// `verifyGerberNetlistIso X pads = true`; for one that fails, `checkShort` / `checkOpen` of what was found. Checked with
/// `lake env lean <file>` in `formal/gerber_iso` (`decide +kernel`: evaluation in the kernel, no `native_decide`).
pub fn lean_export(b: &Board, x: &Extraction, sch: &Netlist, name: &str) -> Result<String, String> {
    if !x.exact { return lean_export_may(b, x, sch, name) }
    let n = x.atoms.len();
    if n > LEAN_MAX { return Err(format!("{n} conductors: more than {LEAN_MAX}")) }
    let r = verify_with(b, x, sch, Some(true));
    if r.audited != Some(true) { return Err("the audit did not pass".into()) }
    if r.verdict == Verdict::Inconclusive || !r.missing.is_empty() { return Err("incomplete connectivity or missing pads".into()) }
    let (pairs, bridges, _, _) = tie_groups(b, x, sch);
    let (tied_sch, _, _) = tied(sch, pairs);
    let labels: Vec<_> = if !bridges.is_empty() && r.verdict == Verdict::Certified {
        let mut uf = lifted(x, &bridges);
        (0..n).map(|i| uf.find(i)).collect()
    } else { vec![] };
    let original = sch;
    let sch = &tied_sch;
    let (pads, _, _) = pads_of(b, x, sch);
    let int = |v: i128| if v < 0 { format!("({v})") } else { v.to_string() };
    let pt = |p: Pt| format!("⟨{}, {}⟩", int(p.x as i128), int(p.y as i128));
    let hp = |h: &HP| format!("⟨{}, {}, {}⟩", int(h.a as i128), int(h.b as i128), int(h.c));
    let prim = |p: &Prim| match p { Prim::Cap { a, b, d } => format!(".cap {} {} {}", pt(*a), pt(*b), d), Prim::Poly(hs) => format!(".poly [{}]", hs.iter().map(&hp).collect::<Vec<_>>().join(", ")), Prim::Clip { a, b, d, hs } => format!(".clip {} {} {} [{}]", pt(*a), pt(*b), d, hs.iter().map(&hp).collect::<Vec<_>>().join(", ")) };
    let lh = |v: &[(i128, HP)]| format!("[{}]", v.iter().map(|(l, h)| format!("({}, {})", int(*l), hp(h))).collect::<Vec<_>>().join(", "));
    let mut s = format!("/- Written by `iso_verify::lean_export` (native/host/src/kicad/gerber/iso_verify.rs): the extraction of one fab output set and the\n   verdict on it, for Lean's kernel to check again. Not edited by hand. -/\nimport GerberIso.Iso\nset_option maxRecDepth 100000\nset_option maxHeartbeats 4000000\nnamespace GerberIso.Export.{name}\nopen GerberIso\n\n");
    s.push_str("def nodes : List Node := [\n");
    for (i, a) in x.atoms.iter().enumerate() {
        let node = if a.node.barrel { format!(".barrel {} {} ({})", a.node.lo, a.node.hi, prim(&a.node.prim)) } else { format!(".cu {} ({})", a.node.lo, prim(&a.node.prim)) };
        s.push_str(&format!("  {node}{}\n", if i + 1 < n { "," } else { "" }));
    }
    s.push_str("]\n\n");
    let list = |v: Vec<String>| format!("[{}]", v.join(", "));
    s.push_str(&format!("def forest : Forest := {{\n  lab := {},\n  par := {},\n  dep := {},\n  wit := {} }}\n\n", list(x.must.lab.iter().map(|v| v.to_string()).collect()), list(x.must.par.iter().map(|v| v.to_string()).collect()), list(x.must.dep.iter().map(|v| v.to_string()).collect()), list(x.must.wit.iter().map(|p| pt(*p)).collect())));
    // a certificate for every ordered pair with different labels that the layers allow
    s.push_str("def certTable : List (List (Option SepCert)) := [\n");
    for i in 0..n {
        let row: Vec<String> = (0..n).map(|j| {
            let apart = x.must.lab[i] != x.must.lab[j] || (!labels.is_empty() && split(&bridges, &labels, i, j));
            if !apart || !compat(&x.atoms[i].node, &x.atoms[j].node) { return "none".to_string() }
            match x.cert(i, j) { Some(c) => format!("some ⟨{}, {}⟩", lh(&c.ha), lh(&c.hb)), None => "none".to_string() }
        }).collect();
        s.push_str(&format!("  [{}]{}\n", row.join(", "), if i + 1 < n { "," } else { "" }));
    }
    s.push_str("]\n\ndef certs (i j : Nat) : Option SepCert := (certTable.getD i []).getD j none\n\n");
    s.push_str("def X : Extraction := ⟨nodes, forest, certs⟩\n\n");
    s.push_str(&format!("/-- {} pad atoms: the node, and the number of the schematic net of its pin ({}). -/\ndef pads : List Pad := {}\n\n", pads.len(),
        sch.nets.iter().enumerate().map(|(k, nme)| format!("{k} = {nme}")).collect::<Vec<_>>().join(", ").replace("-/", "- /"),
        list(pads.iter().map(|p| format!("⟨{}, {}⟩", p.node, p.net)).collect())));
    s.push_str("theorem certificates_check : (treeOK X.nodes X.forest && closedOK X.nodes X.forest.labOf X.certs) = true := by decide +kernel\n\n");
    let bypass = r.shorts.iter().any(|sh| sh.bypass);
    let mismatch = r.shorts.iter().any(|sh| !sh.bypass) || !r.opens.is_empty();
    let original_pads = if bypass || !labels.is_empty() {
        s.push_str(&format!("def bridges : List Nat := {}\n\n", list(bridges.iter().enumerate().filter(|(_, v)| **v).map(|(i, _)| i.to_string()).collect())));
        pads_of(b, x, original).0
    } else { vec![] };
    if !mismatch && !bypass {
        s.push_str("/-- The verdict: certified. By `verify_sound`, two pads are connected exactly when the schematic has them on one net. -/\ntheorem certified : verifyGerberNetlistIso X pads = true := by decide +kernel\n\n");
        s.push_str("theorem meaning : ∀ p ∈ pads, ∀ q ∈ pads, Conn X.nodes p.node q.node ↔ p.net = q.net := (verify_sound certified).1\n\n");
        if !labels.is_empty() {
            s.push_str(&format!("def originalPads : List Pad := {}\n", list(original_pads.iter().map(|p| format!("⟨{}, {}⟩", p.node, p.net)).collect())));
            s.push_str(&format!("def liftedLabel (i : Nat) : Nat := ({} : List Nat).getD i i\n\n", list(labels.iter().map(|i| i.to_string()).collect())));
            s.push_str("theorem isolated : checkIsolation nodes bridges liftedLabel certs originalPads = true := by decide +kernel\n");
            s.push_str("theorem isolation : ∀ p ∈ originalPads, ∀ q ∈ originalPads, WithoutBridges nodes bridges p.node q.node → p.net = q.net := isolation_sound isolated\n\n");
        }
    } else {
        if mismatch { s.push_str("/-- The verdict: not isomorphic. -/\ntheorem not_isomorphic : verifyGerberNetlistIso X pads = false := by decide +kernel\n\n"); }
        for (k, sh) in r.shorts.iter().enumerate() {
            let pads = if sh.bypass { &original_pads } else { &pads };
            let mut chain = list(sh.hops.iter().map(|h| format!("({}, {})", h.node, pt(h.at))).collect());
            if sh.bypass {
                s.push_str(&format!("def hops_{k} : List (Nat × Pt) := {chain}\n"));
                s.push_str(&format!("theorem avoids_ties_{k} : ({} :: hops_{k}.map Prod.fst).all (fun i => decide (i ∉ bridges)) = true := by decide +kernel\n\n", sh.from));
                chain = format!("hops_{k}");
            }
            let (p, q) = (pads.iter().find(|p| p.node == sh.from).unwrap(), sh.hops.last().map_or(sh.from, |h| h.node));
            let qn = pads.iter().find(|p| p.node == q).unwrap();
            s.push_str(&format!("/-- A verified short: {} [{}] and {} [{}], joined through {} conductors; each link's witness point in nm. -/\ntheorem short_{k} : checkShort nodes ⟨{}, {}⟩ ⟨{}, {}⟩ {} = true := by decide +kernel\ntheorem short_{k}_real : ({} : Nat) ≠ {} ∧ Conn nodes {} {} := short_sound short_{k}\n\n",
                sh.a, sh.net_a, sh.b, sh.net_b, sh.hops.len() + 1, p.node, p.net, qn.node, qn.net, chain, p.net, qn.net, p.node, qn.node));
            if sh.bypass {
                s.push_str(&format!("theorem bypass_{k} : ({} : Nat) ≠ {} ∧ WithoutBridges nodes bridges {} {} := bypass_sound short_{k} avoids_ties_{k}\n\n", p.net, qn.net, p.node, qn.node));
            }
        }
        for (k, op) in r.opens.iter().enumerate() {
            let (p, q) = (pads.iter().find(|p| p.node == op.node_a).unwrap(), pads.iter().find(|p| p.node == op.node_b).unwrap());
            s.push_str(&format!("/-- A verified open: {} and {} are on the net {} and no chain of conductors joins them. -/\ntheorem open_{k} : checkOpen nodes forest.labOf certs ⟨{}, {}⟩ ⟨{}, {}⟩ = true := by decide +kernel\ntheorem open_{k}_real : ({} : Nat) = {} ∧ ¬ Conn nodes {} {} := open_sound open_{k}\n\n",
                op.a, op.b, op.net, p.node, p.net, q.node, q.net, p.net, q.net, p.node, q.node));
        }
    }
    let mut audit = vec!["certificates_check".to_string()];
    if !mismatch && !bypass { audit.push("meaning".into()) }
    if !labels.is_empty() { audit.push("isolation".into()) }
    if mismatch { audit.push("not_isomorphic".into()) }
    for (k, sh) in r.shorts.iter().enumerate() {
        audit.push(format!("short_{k}_real"));
        if sh.bypass { audit.push(format!("bypass_{k}")) }
    }
    audit.extend((0..r.opens.len()).map(|k| format!("open_{k}_real")));
    for a in audit { s.push_str(&format!("#print axioms {a}\n")) }
    s.push_str(&format!("end GerberIso.Export.{name}\n"));
    Ok(s)
}
/// The same for an extraction that is not exact (copper cut by a round clear), of its opens: the conductors written are the MAY
/// ones, which between them hold all the copper there may be, so two pads apart among them are apart on the board.
fn lean_export_may(b: &Board, x: &Extraction, sch: &Netlist, name: &str) -> Result<String, String> {
    let idx: Vec<usize> = (0..x.atoms.len()).filter(|&i| x.atoms[i].kind != Kind::MustOnly).collect();
    let n = idx.len();
    if n > LEAN_MAX { return Err(format!("{n} conductors: more than {LEAN_MAX}")) }
    let r = verify_with(b, x, sch, Some(true));
    if r.audited != Some(true) { return Err("the audit did not pass".into()) }
    if r.opens.is_empty() { return Err("the extraction is not exact (must/may) and has no open to state".into()) }
    let pos = |node: usize| idx.iter().position(|&i| i == node);
    let (tied_sch, _, _) = tied(sch, tie_groups(b, x, sch).0);
    let sch = &tied_sch;
    let (pads, _, _) = pads_of(b, x, sch);
    let int = |v: i128| if v < 0 { format!("({v})") } else { v.to_string() };
    let pt = |p: Pt| format!("⟨{}, {}⟩", int(p.x as i128), int(p.y as i128));
    let hp = |h: &HP| format!("⟨{}, {}, {}⟩", int(h.a as i128), int(h.b as i128), int(h.c));
    let prim = |p: &Prim| match p { Prim::Cap { a, b, d } => format!(".cap {} {} {}", pt(*a), pt(*b), d), Prim::Poly(hs) => format!(".poly [{}]", hs.iter().map(&hp).collect::<Vec<_>>().join(", ")), Prim::Clip { a, b, d, hs } => format!(".clip {} {} {} [{}]", pt(*a), pt(*b), d, hs.iter().map(&hp).collect::<Vec<_>>().join(", ")) };
    let lh = |v: &[(i128, HP)]| format!("[{}]", v.iter().map(|(l, h)| format!("({}, {})", int(*l), hp(h))).collect::<Vec<_>>().join(", "));
    let mut s = format!("/- Written by `iso_verify::lean_export` (native/host/src/kicad/gerber/iso_verify.rs): the opens of one fab output set whose copper is\n   cut by a round clear, for Lean's kernel to check again. The conductors are the MAY pieces: each clear draw taken as a polygon\n   inside it (`inner_sub`, `cut_under_complete`), so they hold all the copper there may be. Not edited by hand. -/\nimport GerberIso.Iso\nset_option maxRecDepth 100000\nset_option maxHeartbeats 4000000\nnamespace GerberIso.Export.{name}\nopen GerberIso\n\n");
    s.push_str("def nodes : List Node := [\n");
    for (k, &i) in idx.iter().enumerate() {
        let a = &x.atoms[i];
        let node = if a.node.barrel { format!(".barrel {} {} ({})", a.node.lo, a.node.hi, prim(&a.node.prim)) } else { format!(".cu {} ({})", a.node.lo, prim(&a.node.prim)) };
        s.push_str(&format!("  {node}{}\n", if k + 1 < n { "," } else { "" }));
    }
    s.push_str(&format!("]\n\ndef labs : List Nat := [{}]\ndef lab (i : Nat) : Nat := labs.getD i i\n\n", idx.iter().map(|&i| pos(x.may[i]).map_or(n, |v| v).to_string()).collect::<Vec<_>>().join(", ")));
    s.push_str("def certTable : List (List (Option SepCert)) := [\n");
    for (k, &i) in idx.iter().enumerate() {
        let row: Vec<String> = idx.iter().map(|&j| {
            if x.may[i] == x.may[j] || !compat(&x.atoms[i].node, &x.atoms[j].node) { return "none".to_string() }
            match x.cert(i, j) { Some(c) => format!("some ⟨{}, {}⟩", lh(&c.ha), lh(&c.hb)), None => "none".to_string() }
        }).collect();
        s.push_str(&format!("  [{}]{}\n", row.join(", "), if k + 1 < n { "," } else { "" }));
    }
    s.push_str("]\n\ndef certs (i j : Nat) : Option SepCert := (certTable.getD i []).getD j none\n\n");
    for (k, op) in r.opens.iter().enumerate() {
        let (Some(p), Some(q)) = (pads.iter().find(|p| p.node == op.node_a), pads.iter().find(|p| p.node == op.node_b)) else { continue };
        let (Some(pn), Some(qn)) = (pos(p.node), pos(q.node)) else { continue };
        s.push_str(&format!("/-- A verified open: {} and {} are on the net {} and no chain of conductors joins them. -/\ntheorem open_{k} : checkOpen nodes lab certs ⟨{pn}, {}⟩ ⟨{qn}, {}⟩ = true := by decide +kernel\ntheorem open_{k}_real : ({} : Nat) = {} ∧ ¬ Conn nodes {pn} {qn} := open_sound open_{k}\n#print axioms open_{k}_real\n\n", op.a, op.b, op.net, p.net, q.net, p.net, q.net));
    }
    s.push_str(&format!("end GerberIso.Export.{name}\n"));
    Ok(s)
}

// ================================================================== Synthetic boards (tests and the benchmark) ==================================================================

/// Fab output written from scratch, to the nanometre: a small board in 2 or 4 layers with one thing wrong at a time, and a dense one.
/// Each case is the set under test (`fab`), the set as designed (`golden`: what the raster comparison is given as the board), the
/// schematic's netlist, and what is expected of the check.
#[cfg(test)]
pub(crate) mod synth {
    use super::*;
    use std::fmt::Write;
    /// 1 µm in nm: positions below are written in µm.
    pub const U: i64 = 1000;
    fn mm(v: i64) -> String { format!("{}{}.{:06}", if v < 0 { "-" } else { "" }, v.abs() / 1_000_000, v.abs() % 1_000_000) }

    /// A copper Gerber being written (FSLAX46: integer nm).
    pub struct G { s: String, aps: HashMap<String, u32>, cur: u32 }
    impl G {
        pub fn new(function: &str) -> G { G { s: format!("%TF.GenerationSoftware,Backplane,iso_verify,synth*%\n%TF.FileFunction,{function}*%\n%TF.FilePolarity,Positive*%\n%FSLAX46Y46*%\n%MOMM*%\n%LPD*%\nG01*\n"), aps: HashMap::new(), cur: 0 } }
        fn ap(&mut self, def: String) { let n = self.aps.len() as u32 + 10; let d = *self.aps.entry(def.clone()).or_insert_with(|| { let _ = writeln!(self.s, "%ADD{n}{def}*%"); n }); if d != self.cur { let _ = writeln!(self.s, "D{d}*"); self.cur = d } }
        fn own(&mut self, net: &str, part: &str, pin: &str) { self.s.push_str("%TD*%\n"); if !part.is_empty() { let _ = writeln!(self.s, "%TO.P,{part},{pin}*%"); } if !net.is_empty() { let _ = writeln!(self.s, "%TO.N,{net}*%"); } }
        /// a rectangular pad `w` by `h` at (x, y)
        pub fn rect(&mut self, net: &str, pad: &str, x: i64, y: i64, w: i64, h: i64) { let (part, pin) = pad.split_once('.').unwrap_or(("", "")); self.own(net, part, pin); self.ap(format!("R,{}X{}", mm(w), mm(h))); let _ = writeln!(self.s, "X{x}Y{y}D03*"); }
        /// a round pad (a via's, a through-hole pin's) of diameter `d`
        pub fn disc(&mut self, net: &str, pad: &str, x: i64, y: i64, d: i64) { let (part, pin) = pad.split_once('.').unwrap_or(("", "")); self.own(net, part, pin); self.ap(format!("C,{}", mm(d))); let _ = writeln!(self.s, "X{x}Y{y}D03*"); }
        pub fn track(&mut self, net: &str, pts: &[(i64, i64)], w: i64) { self.own(net, "", ""); self.ap(format!("C,{}", mm(w))); let _ = writeln!(self.s, "X{}Y{}D02*", pts[0].0, pts[0].1); for p in &pts[1..] { let _ = writeln!(self.s, "X{}Y{}D01*", p.0, p.1); } }
        pub fn region(&mut self, net: &str, pts: &[(i64, i64)]) { self.own(net, "", ""); self.s.push_str("G36*\n"); let _ = writeln!(self.s, "X{}Y{}D02*", pts[0].0, pts[0].1); for p in pts[1..].iter().chain(std::iter::once(&pts[0])) { let _ = writeln!(self.s, "X{}Y{}D01*", p.0, p.1); } self.s.push_str("G37*\n"); }
        /// copper of a part that is no pin of it (a closed solder jumper's bridge): `TO.C`
        pub fn part_copper(&mut self, part: &str, b: Box4) { self.part_poly(part, &[(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])]) }
        pub fn part_poly(&mut self, part: &str, pts: &[(i64, i64)]) { let _ = writeln!(self.s, "%TD*%\n%TO.C,{part}*%"); self.s.push_str("G36*\n"); let _ = writeln!(self.s, "X{}Y{}D02*", pts[0].0, pts[0].1); for p in pts[1..].iter().chain(std::iter::once(&pts[0])) { let _ = writeln!(self.s, "X{}Y{}D01*", p.0, p.1); } self.s.push_str("G37*\n"); }
        pub fn boxr(&mut self, net: &str, b: Box4) { self.region(net, &[(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])]) }
        pub fn dark(&mut self, d: bool) { self.s.push_str(if d { "%LPD*%\n" } else { "%LPC*%\n" }) }
        pub fn end(mut self) -> String { self.s.push_str("%TD*%\nM02*\n"); self.s }
    }
    /// A drill file: hits (x, y, diameter).
    pub fn drill(plated: bool, lo: u32, hi: u32, hits: &[(i64, i64, i64)]) -> String {
        let mut ds: Vec<i64> = hits.iter().map(|h| h.2).collect(); ds.sort_unstable(); ds.dedup();
        let mut s = format!("M48\n; DRILL file synth\n; #@! TF.FileFunction,{},{lo},{hi},{}\nFMAT,2\nMETRIC\n", if plated { "Plated" } else { "NonPlated" }, if plated { "PTH" } else { "NPTH" });
        for (k, d) in ds.iter().enumerate() { let _ = writeln!(s, "T{}C{}", k + 1, mm(*d)); }
        s.push_str("%\nG90\nG05\n");
        for (k, d) in ds.iter().enumerate() { let _ = writeln!(s, "T{}", k + 1); for h in hits.iter().filter(|h| h.2 == *d) { let _ = writeln!(s, "X{}Y{}", mm(h.0), mm(h.1)); } }
        s.push_str("M30\n"); s
    }
    /// A rectangle less some rectangles, as rectangles side by side (a pour with its clearances, drawn as tiles).
    pub fn tiles(b: Box4, holes: &[Box4]) -> Vec<Box4> {
        let (mut xs, mut ys) = (vec![b[0], b[2]], vec![b[1], b[3]]);
        for h in holes { xs.extend([h[0].clamp(b[0], b[2]), h[2].clamp(b[0], b[2])]); ys.extend([h[1].clamp(b[1], b[3]), h[3].clamp(b[1], b[3])]) }
        xs.sort_unstable(); xs.dedup(); ys.sort_unstable(); ys.dedup();
        let mut out = vec![];
        for y in ys.windows(2) {
            let mut run: Option<Box4> = None;
            for x in xs.windows(2) {
                let (cx, cy) = ((x[0] + x[1]) / 2, (y[0] + y[1]) / 2);
                if holes.iter().any(|h| h[0] < cx && cx < h[2] && h[1] < cy && cy < h[3]) { out.extend(run.take()); continue }
                run = Some(match run { Some(r) => [r[0], r[1], x[1], r[3]], None => [x[0], y[0], x[1], y[1]] });
            }
            out.extend(run);
        }
        out
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Fault { None, /// an ordinary 0.25 mm track from a pad to a track of another net (the control: any checker should see it)
        Bridge, /// a 100 nm wide draw from a pad to a track of another net
        Sliver, /// the same as a 100 nm wide region
        SliverRegion, /// a clear (LPC) draw 0.2 mm wide across the ground pour
        LpcStroke, /// a clear region 20 µm wide across it
        LpcRegion, /// a clear region 20 µm wide across a track on the top layer
        LpcTrack, /// a via's hole in the non-plated file
        Unplated, /// a copper speck 240 by 50 µm between two pads of a fine-pitch part
        Ghost }

    /// The small board: R1, C1, U1 (4 pads), U2 (2 pads, 0.5 mm pitch), J1 (2 through-hole pins); nets VCC, GND, SIG1, SIG2; ground
    /// through vias V1 and V2 to a pour on the bottom (and, in 4 layers, a ground plane on L2 and a VCC plane on L3 fed by via V3).
    pub fn small(layers: u32, f: Fault) -> Vec<(String, String)> {
        let (w, pad_v, pad_j) = (250 * U, 600 * U, 1600 * U);
        let (v1, v2, v3) = ((106_000 * U, 96_500 * U), (103_500 * U, 96_000 * U), (100_000 * U, 102_000 * U));
        let (j1, j2) = ((114_000 * U, 98_000 * U), (114_000 * U, 95_000 * U));
        let mut top = G::new("Copper,L1,Top");
        for (net, pad, x, y, pw, ph) in [("VCC", "R1.1", 100_000, 100_000, 1000, 1200), ("SIG1", "R1.2", 102_000, 100_000, 1000, 1200), ("SIG1", "U1.1", 106_000, 100_000, 600, 600), ("GND", "U1.2", 106_000, 98_000, 600, 600),
            ("SIG2", "U1.3", 110_000, 98_000, 600, 600), ("VCC", "U1.4", 110_000, 100_000, 600, 600), ("VCC", "C1.1", 100_000, 96_000, 1000, 1200), ("GND", "C1.2", 102_000, 96_000, 1000, 1200),
            ("SIG1", "U2.1", 104_000, 99_000, 300, 800), ("GND", "U2.2", 104_500, 99_000, 300, 800)] { top.rect(net, pad, x * U, y * U, pw * U, ph * U) }
        top.disc("SIG2", "J1.1", j1.0, j1.1, pad_j); top.disc("GND", "J1.2", j2.0, j2.1, pad_j);
        top.disc("GND", "", v1.0, v1.1, pad_v); top.disc("GND", "", v2.0, v2.1, pad_v);
        if layers == 4 { top.disc("VCC", "", v3.0, v3.1, pad_v) }
        let t = |g: &mut G, net: &str, pts: &[(i64, i64)]| g.track(net, &pts.iter().map(|p| (p.0 * U, p.1 * U)).collect::<Vec<_>>(), w);
        t(&mut top, "SIG1", &[(102_000, 100_000), (106_000, 100_000)]); t(&mut top, "SIG1", &[(104_000, 99_000), (104_000, 100_000)]);
        t(&mut top, "SIG2", &[(110_000, 98_000), (114_000, 98_000)]);
        t(&mut top, "VCC", &[(100_000, 100_000), (100_000, 102_000), (110_000, 102_000), (110_000, 100_000)]); t(&mut top, "VCC", &[(100_000, 96_000), (100_000, 100_000)]);
        t(&mut top, "GND", &[(106_000, 98_000), (106_000, 96_500)]); t(&mut top, "GND", &[(102_000, 96_000), (103_500, 96_000)]); t(&mut top, "GND", &[(104_500, 99_000), (104_500, 98_000), (106_000, 98_000)]);
        match f {
            Fault::Bridge => top.track("", &[(102_000 * U, 100_500 * U), (102_000 * U, 102_000 * U)], w),
            Fault::Sliver => top.track("", &[(102_000 * U, 100_500 * U), (102_000 * U, 102_000 * U)], 100),
            Fault::SliverRegion => top.boxr("", [102_000 * U, 100_500 * U, 102_000 * U + 100, 102_000 * U]),
            Fault::Ghost => top.boxr("", [104_130 * U, 98_975 * U, 104_370 * U, 99_025 * U]),
            Fault::LpcTrack => { top.dark(false); top.boxr("", [111_990 * U, 97_000 * U, 112_010 * U, 99_000 * U]); top.dark(true) }
            _ => {}
        }
        let bounds = [98_000 * U, 93_000 * U, 116_000 * U, 103_000 * U];
        let hole = |c: (i64, i64), r: i64| [c.0 - r * U, c.1 - r * U, c.0 + r * U, c.1 + r * U];
        let mut bot = G::new(&format!("Copper,L{layers},Bot"));
        if layers == 2 {
            // one outline with the clearance about J1.1 cut in from a corner (the way a pour with a hole is drawn)
            let h = hole(j1, 1200);
            bot.region("GND", &[(bounds[0], bounds[1]), (bounds[2], bounds[1]), (bounds[2], bounds[3]), (bounds[0], bounds[3]), (bounds[0], bounds[1]), (h[0], h[1]), (h[0], h[3]), (h[2], h[3]), (h[2], h[1]), (h[0], h[1])]);
        } else { for b in tiles(bounds, &[hole(j1, 1200), hole(v3, 600)]) { bot.boxr("GND", b) } }
        bot.disc("SIG2", "J1.1", j1.0, j1.1, pad_j); bot.disc("GND", "J1.2", j2.0, j2.1, pad_j);
        bot.disc("GND", "", v1.0, v1.1, pad_v); bot.disc("GND", "", v2.0, v2.1, pad_v);
        if layers == 4 { bot.disc("VCC", "", v3.0, v3.1, pad_v) }
        match f {
            Fault::LpcStroke => { bot.dark(false); bot.track("", &[(104_750 * U, 92_000 * U), (104_750 * U, 104_000 * U)], 200 * U); bot.dark(true) }
            Fault::LpcRegion => { bot.dark(false); bot.boxr("", [104_740 * U, 92_000 * U, 104_760 * U, 104_000 * U]); bot.dark(true) }
            _ => {}
        }
        let mut files = vec![("synth-F_Cu.gbr".to_string(), top.end())];
        if layers == 4 {
            let mut in1 = G::new("Copper,L2,Inr");
            for b in tiles(bounds, &[hole(j1, 1200), hole(v3, 600)]) { in1.boxr("GND", b) }
            let mut in2 = G::new("Copper,L3,Inr");
            for b in tiles(bounds, &[hole(j1, 1200), hole(j2, 1200), hole(v1, 600), hole(v2, 600)]) { in2.boxr("VCC", b) }
            files.push(("synth-In1_Cu.gbr".into(), in1.end())); files.push(("synth-In2_Cu.gbr".into(), in2.end()));
        }
        files.push(("synth-B_Cu.gbr".into(), bot.end()));
        let mut pth = vec![(v2.0, v2.1, 300 * U), (j1.0, j1.1, 800 * U), (j2.0, j2.1, 800 * U)];
        if layers == 4 { pth.push((v3.0, v3.1, 300 * U)) }
        if f == Fault::Unplated { files.push(("synth-NPTH.drl".into(), drill(false, 1, layers, &[(v1.0, v1.1, 300 * U)]))) } else { pth.push((v1.0, v1.1, 300 * U)) }
        files.push(("synth-PTH.drl".into(), drill(true, 1, layers, &pth)));
        files
    }
    pub fn small_netlist(swapped: bool) -> Netlist {
        let (a, b) = if swapped { ("U1.3", "U1.1") } else { ("U1.1", "U1.3") };
        Netlist::parse(&format!("VCC: R1.1 U1.4 C1.1\nSIG1: R1.2 {a} U2.1\nSIG2: {b} J1.1\nGND: U1.2 C1.2 J1.2 U2.2\n"))
    }

    /// The dense board: 42 mm square in 4 layers, a 21 by 21 grid of ground stitching vias through pours on every layer, and 19
    /// signals each running across the top, down a via, along the bottom and up another.
    pub fn dense() -> (Vec<(String, String)>, Netlist) {
        let m = 1000 * U;
        let bounds = [99 * m, 99 * m, 141 * m, 141 * m];
        let mut net = String::new();
        let (mut top, mut in1, mut in2, mut bot) = (G::new("Copper,L1,Top"), G::new("Copper,L2,Inr"), G::new("Copper,L3,Inr"), G::new("Copper,L4,Bot"));
        let (mut top_holes, mut bot_holes, mut in_holes, mut pth) = (vec![], vec![], vec![], vec![]);
        for k in 0..19i64 {
            let y = (101 + 2 * k) * m;
            top_holes.push([100_200 * U, y - 600 * U, 137_800 * U, y + 600 * U]);
            bot_holes.push([118_200 * U, y - 600 * U, 121_800 * U, y + 600 * U]);
            for x in [119 * m, 121 * m] { in_holes.push([x - 500 * U, y - 500 * U, x + 500 * U, y + 500 * U]); pth.push((x, y, 300 * U)) }
        }
        for b in tiles(bounds, &top_holes) { top.boxr("GND", b) }
        for b in tiles(bounds, &in_holes) { in1.boxr("GND", b); in2.boxr("GND", b) }
        for b in tiles(bounds, &bot_holes) { bot.boxr("GND", b) }
        for i in 0..21i64 { for j in 0..21i64 {
            let (x, y) = ((100 + 2 * i) * m, (100 + 2 * j) * m);
            top.disc("GND", "", x, y, 600 * U); bot.disc("GND", "", x, y, 600 * U); pth.push((x, y, 300 * U));
        } }
        // ground pads on both sides, far apart: joined only through the pours and the stitching
        let _ = write!(net, "GND:");
        for (k, (i, j)) in [(0, 0), (20, 0), (0, 20), (20, 20), (10, 10)].iter().enumerate() {
            let (x, y) = ((100 + 2 * i) * m, (100 + 2 * j) * m);
            top.rect("GND", &format!("TP{k}.1"), x, y, 800 * U, 800 * U); bot.rect("GND", &format!("TPB{k}.1"), x, y, 800 * U, 800 * U);
            let _ = write!(net, " TP{k}.1 TPB{k}.1");
        }
        net.push('\n');
        for k in 0..19i64 {
            let (y, name) = ((101 + 2 * k) * m, format!("NET{k}"));
            top.rect(&name, &format!("R{k}.1"), 101 * m, y, 800 * U, 800 * U); top.rect(&name, &format!("R{k}.2"), 137 * m, y, 800 * U, 800 * U);
            top.track(&name, &[(101 * m, y), (119 * m, y)], 200 * U); top.track(&name, &[(121 * m, y), (137 * m, y)], 200 * U);
            // the bottom leg bends, so strokes at an angle are in it
            bot.track(&name, &[(119 * m, y), (119_500 * U, y + 300 * U), (120_500 * U, y - 300 * U), (121 * m, y)], 200 * U);
            for x in [119 * m, 121 * m] { top.disc(&name, "", x, y, 600 * U); bot.disc(&name, "", x, y, 600 * U) }
            let _ = writeln!(net, "{name}: R{k}.1 R{k}.2");
        }
        (vec![("dense-F_Cu.gbr".into(), top.end()), ("dense-In1_Cu.gbr".into(), in1.end()), ("dense-In2_Cu.gbr".into(), in2.end()), ("dense-B_Cu.gbr".into(), bot.end()), ("dense-PTH.drl".into(), drill(true, 1, 4, &pth))], Netlist::parse(&net))
    }

    pub struct Case { pub id: &'static str, pub what: &'static str, pub fab: Vec<(String, String)>, pub golden: Vec<(String, String)>, pub netlist: Netlist, pub verdict: Verdict, pub shorts: usize, pub opens: usize }
    /// The benchmark's cases.
    pub fn cases() -> Vec<Case> {
        let c = |id, what, layers: u32, f: Fault, verdict, shorts, opens| Case { id, what, fab: small(layers, f), golden: small(layers, Fault::None), netlist: small_netlist(false), verdict, shorts, opens };
        let (d, dn) = dense();
        vec![
            c("1a", "clean, 2 layers", 2, Fault::None, Verdict::Certified, 0, 0),
            c("1b", "clean, 4 layers", 4, Fault::None, Verdict::Certified, 0, 0),
            c("0", "control: an ordinary 0.25 mm track from pad R1.2 [SIG1] to a VCC track", 2, Fault::Bridge, Verdict::Failed, 1, 0),
            c("2a", "100 nm sliver (a draw) from pad R1.2 [SIG1] to a VCC track", 2, Fault::Sliver, Verdict::Failed, 1, 0),
            c("2b", "100 nm sliver (a region) from pad R1.2 [SIG1] to a VCC track", 2, Fault::SliverRegion, Verdict::Failed, 1, 0),
            c("3a", "LPC draw 0.2 mm wide cuts the ground pour in two", 2, Fault::LpcStroke, Verdict::Failed, 0, 1),
            c("3b", "LPC region 20 µm wide cuts the ground pour in two", 2, Fault::LpcRegion, Verdict::Failed, 0, 1),
            c("3c", "LPC region 20 µm wide cuts the SIG2 track on the top layer", 2, Fault::LpcTrack, Verdict::Failed, 0, 1),
            c("4", "via V1's hole is in the non-plated drill file (4 layers)", 4, Fault::Unplated, Verdict::Failed, 0, 1),
            Case { id: "5a", what: "U1 pins 1 and 3 swapped in the schematic, board not updated (Gerbers = board)", fab: small(2, Fault::None), golden: small(2, Fault::None), netlist: small_netlist(true), verdict: Verdict::Failed, shorts: 2, opens: 2 },
            c("5b", "copper speck 240 x 50 µm bridging U2.1 [SIG1] and U2.2 [GND]", 2, Fault::Ghost, Verdict::Failed, 1, 0),
            Case { id: "6", what: "dense: 4 layers, 441 stitching vias, pours on every layer, 19 signals", fab: d.clone(), golden: d, netlist: dn, verdict: Verdict::Certified, shorts: 0, opens: 0 },
        ]
    }
    pub fn board(files: &[(String, String)]) -> Board { board_from_files(files, &|_| String::new()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
        fn range(&mut self, lo: i64, hi: i64) -> i64 { lo + (self.next() % (hi - lo + 1) as u64) as i64 }
        fn pt(&mut self, lo: i64, hi: i64) -> Pt { Pt { x: self.range(lo, hi), y: self.range(lo, hi) } }
    }
    fn window(lo: i64, hi: i64) -> impl Iterator<Item = Pt> { (lo..=hi).flat_map(move |y| (lo..=hi).map(move |x| Pt { x, y })) }
    fn rand_prim(r: &mut Rng) -> Prim {
        match r.range(0, 4) {
            4 => { // a stroke inside one or two half-planes
                let (a, b, d) = (r.pt(-12, 12), r.pt(-12, 12), r.range(1, 12));
                let hs = (0..r.range(1, 2)).map(|_| { let n = loop { let n = (r.range(-3, 3), r.range(-3, 3)); if n != (0, 0) { break n } }; HP { a: n.0, b: n.1, c: (n.0 * (a.x + b.x) / 2 + n.1 * (a.y + b.y) / 2 + r.range(-6, 6)) as i128 } }).collect();
                Prim::Clip { a, b, d, hs }
            }
            0 => { let a = r.pt(-12, 12); Prim::Cap { a, b: a, d: r.range(0, 14) } }
            1 => Prim::Cap { a: r.pt(-12, 12), b: r.pt(-12, 12), d: r.range(0, 9) },
            2 => { let (a, b) = (r.pt(-14, 10), (r.range(0, 9), r.range(0, 9))); Prim::Poly(box_hps(&[a.x, a.y, a.x + b.0, a.y + b.1]).to_vec()) }
            _ => { // a triangle, with its box
                loop {
                    let v = [r.pt(-13, 13), r.pt(-13, 13), r.pt(-13, 13)];
                    if let Some(p) = region_pieces(&v) { if p.len() == 1 { return p[0].0.clone() } }
                }
            }
        }
    }

    /// `cap_in_half`, `check_sep`, `check_empty` say only what is so (brute force over the lattice points near), and the search rarely
    /// leaves a pair undecided.
    #[test] fn certificates_are_sound_by_brute_force() {
        let mut r = Rng(0xD1B54A32D192ED03);
        let (mut touch, mut apart, mut marginal, mut truly_apart, mut missed) = (0, 0, 0, 0, 0);
        for _ in 0..6000 {
            let (a, b) = (rand_prim(&mut r), rand_prim(&mut r));
            let common = window(-40, 40).find(|p| a.covers(*p) && b.covers(*p));
            match relate(&a, &b, Pt { x: 0, y: 0 }) {
                Rel::Touch(p) => { touch += 1; assert!(check_wit(&a, &b, p)); assert!(common.is_some()) }
                Rel::Apart(c) => { apart += 1; assert!(check_sep(&a, &b, &c)); assert_eq!(common, None, "a separation certificate for {a:?} {b:?}, which share {common:?}") }
                Rel::Marginal => { marginal += 1; if common.is_some() { missed += 1 } }
            }
            if common.is_none() { truly_apart += 1 }
            // a half-plane the kernel says holds a stroke holds every lattice point of it
            if let Prim::Cap { a: ca, b: cb, d } = &a {
                let h = HP { a: r.range(-5, 5), b: r.range(-5, 5), c: r.range(-60, 60) as i128 };
                if cap_in_half(*ca, *cb, *d, &h) { assert!(window(-40, 40).filter(|p| a.covers(*p)).all(|p| h.test(p))) }
                // and a polygon the kernel says is inside it is
                for g in 0..6 { for t in [g, 5 - g] { if let Some(i) = a.inner(g, t) {
                    assert!(window(-40, 40).filter(|p| poly_cov(&i, *p)).all(|p| a.covers(p)), "{a:?} inner {g} {t}")
                } } }
            }
        }
        eprintln!("certificates: {touch} touch, {apart} apart, {marginal} undecided ({missed} of them with a lattice point in common the search missed; {truly_apart} pairs have none)");
        // undecided pairs meet in the plane and hardly or not on the lattice: a few in a hundred among shapes this small, none wrong
        assert!(marginal * 10 < apart && missed * 200 <= touch, "{marginal} undecided, {missed} missed");
    }

    /// Lean's `cut_exact` and `atoms_exact`, on random layers of dark and clear polygons and strokes: a lattice point is copper exactly
    /// when an exact atom covers it; with strokes cut, every MUST atom is copper and all the copper is in the MAY atoms.
    #[test] fn atoms_are_the_copper() {
        let mut r = Rng(0xA0761D6478BD642F);
        for round in 0..400 {
            let polys_only = round % 2 == 0;
            let objs: Vec<ObjIn> = (0..r.range(2, 6)).map(|k| {
                let dark = k == 0 || r.range(0, 2) > 0;
                let p = loop { let p = rand_prim(&mut r); if !polys_only || matches!(p, Prim::Poly(_)) { break p } };
                let bb = match &p { Prim::Cap { a, b, d } | Prim::Clip { a, b, d, .. } => cap_box(*a, *b, *d), Prim::Poly(_) => [-40, -40, 40, 40] };
                ObjIn { dark, pieces: vec![(p, bb)], net: String::new(), part: String::new(), pin: String::new(), line: 0 }
            }).collect();
            let l = LayerIn { index: 1, name: "t".into(), objs };
            let image: Vec<Obj> = l.objs.iter().map(|o| Obj { dark: o.dark, pieces: o.pieces.iter().map(|p| p.0.clone()).collect() }).collect();
            let mut atoms = vec![];
            layer_atoms(0, &l, &[], &mut atoms);
            // exact whenever every clear is a polygon, whatever the dark pieces are
            if l.objs.iter().all(|o| o.dark || matches!(o.pieces[0].0, Prim::Poly(_))) { assert!(atoms.iter().all(|a| a.kind == Kind::Both)) }
            for p in window(-30, 30) {
                let cu = occ(&image, p);
                let (must, may) = (atoms.iter().any(|a| a.kind != Kind::MayOnly && a.node.prim.covers(p)), atoms.iter().any(|a| a.kind != Kind::MustOnly && a.node.prim.covers(p)));
                assert!(!must || cu, "round {round}: an atom covers {p:?}, which is not copper");
                assert!(!cu || may, "round {round}: {p:?} is copper and no atom covers it");
            }
        }
    }

    /// A net tie joins the nets of its own part's pads and nothing more: a short elsewhere on a tied net is still a short.
    #[test] fn a_tie_joins_only_its_own_pads() {
        use synth::{G, U};
        let set = |short: bool| {
            let mut g = G::new("Copper,L1,Top");
            g.rect("A", "JP1.1", 0, 0, 1000 * U, 1000 * U); g.rect("B", "JP1.2", 1500 * U, 0, 1000 * U, 1000 * U);
            g.part_copper("JP1", [200 * U, -200 * U, 1300 * U, 200 * U]);
            g.rect("A", "R1.1", 0, 3000 * U, 800 * U, 800 * U); g.rect("B", "R2.1", 1500 * U, 3000 * U, 800 * U, 800 * U); g.rect("C", "R3.1", 5000 * U, 3000 * U, 800 * U, 800 * U);
            g.rect("C", "R4.1", 5000 * U, 0, 800 * U, 800 * U);
            g.track("A", &[(0, 0), (0, 3000 * U)], 200 * U); g.track("B", &[(1500 * U, 0), (1500 * U, 3000 * U)], 200 * U); g.track("C", &[(5000 * U, 0), (5000 * U, 3000 * U)], 200 * U);
            if short { g.track("", &[(1500 * U, 3000 * U), (5000 * U, 3000 * U)], 200 * U) }
            synth::board(&[("tie-F_Cu.gbr".to_string(), g.end())])
        };
        let sch = Netlist::parse("A: JP1.1 R1.1\nB: JP1.2 R2.1\nC: R3.1 R4.1\n");
        let r = verify_gerber_netlist_iso(&set(false), &sch);
        assert_eq!((r.verdict, r.ties.clone()), (Verdict::Certified, vec!["A = B (JP1)".to_string()]), "{}", describe(&r));
        // B shorted to C: the chain from an A pad to a C pad passes the jumper, and is a short all the same
        let r = verify_gerber_netlist_iso(&set(true), &sch);
        assert_eq!((r.verdict, r.shorts.len(), r.ties.len()), (Verdict::Failed, 1, 1), "{}", describe(&r));
        assert!(r.shorts[0].checked && (r.shorts[0].net_a == "C" || r.shorts[0].net_b == "C"));
        // and a jumper left open ties nothing: without the bridge, A and B are two nets and the set is as the schematic says
        let mut g = G::new("Copper,L1,Top");
        g.rect("A", "JP1.1", 0, 0, 1000 * U, 1000 * U); g.rect("B", "JP1.2", 1500 * U, 0, 1000 * U, 1000 * U);
        let r = verify_gerber_netlist_iso(&synth::board(&[("tie-F_Cu.gbr".to_string(), g.end())]), &Netlist::parse("A: JP1.1\nB: JP1.2\n"));
        assert_eq!((r.verdict, r.ties.len()), (Verdict::Certified, 0));
    }

    #[test] fn a_second_connection_outside_the_net_tie_is_a_short() {
        use synth::{G, U};
        let set = |bypass: bool, second_tie: bool| {
            let mut g = G::new("Copper,L1,Top");
            for (y, part) in [(0, "NT1"), (10000 * U, "NT2")] {
                g.disc("AGND", &format!("{part}.1"), 0, y, 500 * U);
                g.disc("DGND", &format!("{part}.2"), 1000 * U, y, 500 * U);
                if y == 0 || second_tie { g.part_copper(part, [0, y - 250 * U, 1000 * U, y + 250 * U]) }
            }
            g.track("AGND", &[(0, 0), (0, 10000 * U)], 200 * U);
            g.track("DGND", &[(1000 * U, 0), (1000 * U, 10000 * U)], 200 * U);
            if bypass { g.track("AGND", &[(0, 7000 * U), (1000 * U, 7000 * U)], 200 * U) }
            synth::board(&[("tie-F_Cu.gbr".to_string(), g.end())])
        };
        let sch = Netlist::parse("AGND: NT1.1 NT2.1\nDGND: NT1.2 NT2.2\n");
        for second_tie in [false, true] {
            let clean = verify_gerber_netlist_iso(&set(false, second_tie), &sch);
            assert_eq!(clean.verdict, Verdict::Certified, "{}", describe(&clean));
            let b = set(true, second_tie);
            let x = extract(&b);
            let r = verify_with(&b, &x, &sch, Some(true));
            assert_eq!((r.verdict, r.shorts.len()), (Verdict::Failed, 1), "{}", describe(&r));
            let s = &r.shorts[0];
            assert!(s.checked && s.tie.is_empty(), "the witness must avoid both intentional bridges");
            assert_eq!((&*s.net_a, &*s.net_b), ("AGND", "DGND"));
            assert!(s.hops.iter().any(|h| (h.at.y - 7000 * U).abs() <= 100 * U));
            let lean = lean_export(&b, &x, &sch, "Bypass").unwrap();
            assert!(lean.contains("theorem short_0") && !lean.contains("theorem certified"));
            // Lose both candidate edges on the remote cross-track, but keep the full forest.
            // Its single label is still valid. The lifted closure has to reject the omission.
            let mut lost = x;
            lost.touch.retain(|(_, _, p)| (p.y - 7000 * U).abs() > 100 * U);
            assert!(lost.audit());
            let r = verify_with(&b, &lost, &sch, Some(true));
            assert_eq!((r.verdict, r.audited), (Verdict::Inconclusive, Some(false)));
            assert!(lean_export(&b, &lost, &sch, "Omitted").is_err());
        }
    }

    // A plated barrel may connect layers. A non-plated tool removes copper even on one layer.
    fn drilled(drill: String) -> Board {
        use synth::{G, U};
        let mut g = G::new("Copper,L1,Top");
        g.disc("SIG", "J1.1", -3000 * U, 0, 600 * U);
        g.disc("SIG", "J2.1", 3000 * U, 0, 600 * U);
        g.track("SIG", &[(-3000 * U, 0), (3000 * U, 0)], 200 * U);
        synth::board(&[("link-F_Cu.gbr".into(), g.end()), ("holes.drl".into(), drill)])
    }

    #[test] fn a_non_plated_tool_can_sever_a_track() {
        use synth::{drill, U};
        let hit = |y| drill(false, 1, 2, &[(0, y * U, 1000 * U)]);
        let slot = drill(false, 1, 2, &[(0, -1000 * U, 400 * U)])
            .replace("Y-1.000000", "Y-1.000000G85X0.000000Y1.000000");
        for (d, want) in [(hit(800), Verdict::Certified), (hit(0), Verdict::Failed),
            (drill(false, 1, 2, &[(0, -399999, 1000 * U)]), Verdict::Failed),
            (hit(400), Verdict::Failed), (drill(false, 1, 2, &[(0, 400001, 1000 * U)]), Verdict::Inconclusive),
            (hit(550), Verdict::Inconclusive), (slot, Verdict::Failed),
            (drill(false, 2, 3, &[(0, 0, 1000 * U)]), Verdict::Certified),
            (format!("{}{}", "; note\n".repeat(40), drill(false, 3, 2, &[(0, 0, 1000 * U)])), Verdict::Certified),
            (drill(true, 1, 2, &[(0, 0, 1000 * U)]), Verdict::Certified)] {
            let b = drilled(d);
            let sch = Netlist::from_attrs(&b);
            let x = extract(&b);
            let r = verify_with(&b, &x, &sch, Some(true));
            assert_eq!(r.verdict, want, "{}", describe(&r));
            assert_eq!(r.audited, Some(true));
            assert!(r.shorts.is_empty() && r.missing.is_empty());
            assert_eq!(r.opens.len(), usize::from(want == Verdict::Failed));
            if want == Verdict::Failed {
                assert_eq!(r.opens[0].net, "SIG");
                assert_eq!(r.opens[0].gap_nm, None);
                assert_eq!(r.opens[0].drill.as_ref().unwrap().0, "holes.drl");
                assert!(lean_export(&b, &x, &sch, "Severed").is_ok());
            }
        }
    }

    #[test] fn mixed_drills_follow_the_tool_even_for_equal_diameters() {
        let mixed = "M48\n; #@! TF.FileFunction,MixedPlating,1,2\nMETRIC\n\
            ; #@! TA.AperFunction,Plated,PTH,ComponentDrill\nT1C1.000\n\
            ; #@! TA.AperFunction,NonPlated,NPTH,ComponentDrill\nT2C1.000\n%\n\
            T2\nX0.0Y0.0\nT1\nX0.0Y2.0\nM30\n";
        let b = drilled(mixed.into());
        let sch = Netlist::from_attrs(&b);
        let r = verify_gerber_netlist_iso(&b, &sch);
        assert_eq!(r.verdict, Verdict::Failed, "{}", describe(&r));
        assert_eq!((r.barrels, r.opens.len()), (1, 1));
        assert_eq!(r.opens[0].drill, Some(("holes.drl".into(), 10)));
        for variant in [mixed.replace("; #@! TA.AperFunction,NonPlated,NPTH,ComponentDrill\n", ""),
            mixed.replace("T2\nX", "T9\nX"), mixed.replace("X0.0Y0.0", "X600.0Y0.0")] {
            let b = drilled(variant);
            let r = verify_gerber_netlist_iso(&b, &sch);
            assert_eq!(r.verdict, Verdict::Inconclusive, "{}", describe(&r));
            assert!(!r.undecided.is_empty() && r.undecided[0].contains("holes.drl"));
            assert!(lean_export(&b, &extract(&b), &sch, "Incomplete").is_err());
        }
    }

    #[test] fn unsupported_or_incomplete_drilling_cannot_certify_the_uncut_track() {
        let header = "M48\n; #@! TF.FileFunction,NonPlated,1,2,NPTH\nMETRIC\nT1C0.4\n";
        for body in ["%\nT1\nG00X0.0Y-1.0\nM15\nG02X0.0Y1.0I0.0J1.0\nM16", "%\nT1\nG00X?Y1.0",
            "T1\nX0.0Y0.0", "%\nT1\nG91\nX1.0Y1.0", "ICI,ON\n%\nT1\nX1.0Y1.0\nX-1.0Y-1.0",
            "G91\n%\nT1\nX1.0Y1.0\nX-1.0Y-1.0", "%\nT1\nG00X0.0Y-1.0\nM15\nG01X0.0Y1.0"] {
            let b = drilled(format!("{header}{body}\nM30\n"));
            let r = verify_gerber_netlist_iso(&b, &Netlist::from_attrs(&b));
            assert_eq!(r.verdict, Verdict::Inconclusive, "{body}: {}", describe(&r));
            assert!(r.undecided[0].contains("holes.drl"));
        }
        // Truncated (no M30/M00) and empty drill files must not certify an uncut track.
        for truncated in [format!("{header}%\nT1\n"), String::new()] {
            let b = drilled(truncated.clone());
            let r = verify_gerber_netlist_iso(&b, &Netlist::from_attrs(&b));
            assert_eq!(r.verdict, Verdict::Inconclusive, "{truncated:?}: {}", describe(&r));
            assert!(r.undecided[0].contains("holes.drl"));
        }
        // An explicitly ended empty drill program still certifies cleanly.
        let empty_ok = drilled(format!("{header}%\nG90\nG05\nM30\n"));
        let r = verify_gerber_netlist_iso(&empty_ok, &Netlist::from_attrs(&empty_ok));
        assert_eq!(r.verdict, Verdict::Certified, "{}", describe(&r));
    }

    #[test] fn a_drill_over_a_barrel_cannot_prove_a_short_or_an_open() {
        use synth::{drill, G, U};
        let mut top = G::new("Copper,L1,Top");
        let mut bot = G::new("Copper,L2,Bot");
        top.disc("A", "J1.1", -2000 * U, 0, 500 * U);
        bot.disc("B", "J2.1", 2000 * U, 0, 500 * U);
        top.track("A", &[(-2000 * U, 0), (0, 0)], 300 * U);
        bot.track("B", &[(0, 0), (2000 * U, 0)], 300 * U);
        let b = synth::board(&[("top.gbr".into(), top.end()), ("bot.gbr".into(), bot.end()),
            ("via.drl".into(), drill(true, 1, 2, &[(0, 0, 500 * U)])),
            ("tool.drl".into(), drill(false, 1, 2, &[(0, 0, 200 * U)]))]);
        for sch in [Netlist::from_attrs(&b), Netlist::parse("A: J1.1 J2.1")] {
            let r = verify_with(&b, &extract(&b), &sch, Some(true));
            assert_eq!(r.verdict, Verdict::Inconclusive, "{}", describe(&r));
            assert!(r.shorts.is_empty() && r.opens.is_empty());
        }
    }

    #[test] fn skipped_copper_cannot_certify_the_remaining_image() {
        use synth::{G, U};
        let mut g = G::new("Copper,L1,Top");
        g.disc("SIG", "J1.1", 0, 0, 500 * U);
        g.disc("SIG", "J2.1", 600000 * U, 0, 500 * U);
        let b = synth::board(&[("far.gbr".into(), g.end())]);
        let x = extract(&b);
        let sch = Netlist::from_attrs(&b);
        let r = verify_with(&b, &x, &sch, Some(true));
        assert_eq!(r.verdict, Verdict::Inconclusive);
        assert!(r.undecided[0].contains("far.gbr") && r.audited.is_none());
        assert!(lean_export(&b, &x, &sch, "Partial").is_err());
    }

    #[test] fn lifting_a_bridge_preserves_plated_paths_but_never_invents_a_contact() {
        use synth::{G, U};
        let set = |plated| {
            let mut top = G::new("Copper,L1,Top");
            top.disc("SENSE", "NT1.1", 0, 0, 500 * U);
            top.disc("LOAD", "NT1.2", 2000 * U, 0, 500 * U);
            top.part_copper("NT1", [0, -200 * U, 2000 * U, 200 * U]);
            let mut bot = G::new("Copper,L2,Bot");
            bot.track("", &[(0, 0), (2000 * U, 0)], 200 * U);
            synth::board(&[("top-F_Cu.gbr".into(), top.end()), ("bot-B_Cu.gbr".into(), bot.end()),
                ("link.drl".into(), synth::drill(plated, 1, 2, &[(0, 0, 200 * U), (2000 * U, 0, 200 * U)]))])
        };
        let b = set(true);
        let r = verify_gerber_netlist_iso(&b, &Netlist::from_attrs(&b));
        assert_eq!(r.verdict, Verdict::Failed, "{}", describe(&r));
        assert!(r.shorts[0].bypass && r.shorts[0].checked);
        assert_eq!(r.shorts[0].hops.iter().filter(|h| h.layer.starts_with("barrel")).count(), 2);
        let mut b = set(false);
        let sch = Netlist::from_attrs(&b);
        let r = verify_gerber_netlist_iso(&b, &sch);
        assert!(r.shorts.is_empty() && r.opens.is_empty());
        assert_eq!(r.verdict, Verdict::Inconclusive);
        b.holes.clear();
        let mut x = extract(&b);
        assert_eq!(verify_with(&b, &x, &sch, None).verdict, Verdict::Certified);
        let (ps, _, _) = pads_of(&b, &x, &sch);
        // Model a marginal contact discarded because the full graph already connects these two pads.
        x.redundant.push((ps[0].node as u32, ps[1].node as u32));
        let r = verify_with(&b, &x, &sch, None);
        assert_eq!(r.verdict, Verdict::Inconclusive);
        assert!(r.shorts.is_empty() && lean_export(&b, &x, &sch, "Uncertain").is_err());
    }

    // A separate strip of the footprint reaches the sense pad, but never the
    // intended link. Extending it half a millimetre reaches the FORCE trace.
    fn kelvin(bypass: bool) -> Board {
        use synth::{G, U};
        let mut g = G::new("Copper,L1,Top");
        g.disc("SENSE", "NT1.1", 0, 0, 500 * U);
        g.disc("FORCE", "NT1.2", 1000 * U, 0, 500 * U);
        g.disc("FORCE", "J1.1", -1000 * U, 3000 * U, 500 * U);
        g.part_copper("NT1", [0, -100 * U, 1000 * U, 100 * U]);
        let end = if bypass { 3100 } else { 2600 };
        g.part_copper("NT1", [-100 * U, 200 * U, 100 * U, end * U]);
        g.track("FORCE", &[(1000 * U, 0), (1000 * U, 3000 * U), (-1000 * U, 3000 * U)], 200 * U);
        synth::board(&[("sense-F_Cu.gbr".to_string(), g.end())])
    }

    #[test] fn a_spur_touching_the_bridge_inside_the_pad_still_catches_a_bypass() {
        use synth::{G, U};
        // Spur starts at y=0 (inside NT1.1 pad), so it overlaps the intentional bridge directly.
        let build = |bypass: bool, two_hop: bool, sense_trace: bool| {
            let mut g = G::new("Copper,L1,Top");
            g.disc("SENSE", "NT1.1", 0, 0, 500 * U);
            g.disc("FORCE", "NT1.2", 1000 * U, 0, 500 * U);
            g.disc("FORCE", "J1.1", -1000 * U, 3000 * U, 500 * U);
            g.part_copper("NT1", [0, -100 * U, 1000 * U, 100 * U]);
            if two_hop {
                g.part_copper("NT1", [-100 * U, 0, 100 * U, 1500 * U]);
                g.part_copper("NT1", [-100 * U, 1400 * U, 100 * U, 3100 * U]);
            } else {
                let end = if bypass { 3100 } else { 2600 };
                g.part_copper("NT1", [-100 * U, 0, 100 * U, end * U]);
            }
            if sense_trace {
                g.disc("SENSE", "TP1.1", 0, 2600 * U, 400 * U);
                g.track("SENSE", &[(0, 2000 * U), (0, 2600 * U)], 200 * U);
            }
            g.track("FORCE", &[(1000 * U, 0), (1000 * U, 3000 * U), (-1000 * U, 3000 * U)], 200 * U);
            synth::board(&[("sense-F_Cu.gbr".into(), g.end())])
        };
        for two_hop in [false, true] {
            let b = build(true, two_hop, false);
            let sch = Netlist::from_attrs(&b);
            let x = extract(&b);
            let r = verify_with(&b, &x, &sch, Some(true));
            assert_eq!((r.verdict, r.shorts.len()), (Verdict::Failed, 1), "two_hop={two_hop}: {}", describe(&r));
            assert!(r.shorts[0].bypass && r.shorts[0].checked && r.shorts[0].tie.is_empty());
            let lean = lean_export(&b, &x, &sch, "TouchBypass").unwrap();
            assert!(lean.contains("theorem bypass_0") && !lean.contains("theorem certified"));
        }
        // Clean spur touching the bridge inside the pad (with or without a benign SENSE trace) still certifies.
        for sense_trace in [false, true] {
            let b = build(false, false, sense_trace);
            let sch = Netlist::from_attrs(&b);
            let r = verify_with(&b, &extract(&b), &sch, Some(true));
            assert_eq!(r.verdict, Verdict::Certified, "sense_trace={sense_trace}: {}", describe(&r));
        }
        // A single merged concave L-shaped polygon (decomposed into multiple bands sharing `src`)
        // touching both pads AND external copper outside the pads cannot certify.
        let mut g = G::new("Copper,L1,Top");
        g.disc("SENSE", "NT1.1", 0, 0, 500 * U);
        g.disc("FORCE", "NT1.2", 1000 * U, 0, 500 * U);
        g.disc("FORCE", "J1.1", -1000 * U, 3000 * U, 500 * U);
        g.part_poly("NT1", &[(-100 * U, -100 * U), (1000 * U, -100 * U), (1000 * U, 300 * U),
            (100 * U, 300 * U), (100 * U, 3100 * U), (-100 * U, 3100 * U)]);
        g.track("FORCE", &[(1000 * U, 0), (1000 * U, 3000 * U), (-1000 * U, 3000 * U)], 200 * U);
        let merged = synth::board(&[("merged-F_Cu.gbr".into(), g.end())]);
        let r = verify_gerber_netlist_iso(&merged, &Netlist::from_attrs(&merged));
        assert_eq!(r.verdict, Verdict::Inconclusive, "{}", describe(&r));
    }

    #[test] fn a_spur_on_a_kelvin_pad_is_not_part_of_the_bridge() {
        use synth::U;
        for bypass in [false, true] {
            let b = kelvin(bypass);
            let r = verify_gerber_netlist_iso(&b, &Netlist::from_attrs(&b));
            assert_eq!(r.ties.len(), 1);
            if bypass {
                assert_eq!(r.verdict, Verdict::Failed, "{}", describe(&r));
                assert!(r.shorts[0].bypass && r.shorts[0].checked && r.shorts[0].tie.is_empty());
                assert!(r.shorts[0].hops.iter().any(|h| h.at.y >= 2900 * U && h.at.x.abs() <= 100 * U));
            } else {
                assert_eq!(r.verdict, Verdict::Certified, "{}", describe(&r));
            }
        }
    }

    #[test] fn no_certificate_without_any_compared_pads() {
        let mut g = synth::G::new("Copper,L1,Top");
        g.disc("GND", "TP1.1", 0, 0, 500 * synth::U);
        let b = synth::board(&[("test-F_Cu.gbr".into(), g.end())]);
        let empty = Netlist::parse("invalid input");
        assert_eq!(verify_gerber_netlist_iso(&b, &empty).verdict, Verdict::Inconclusive);
        assert!(lean_export(&b, &extract(&b), &empty, "Empty").is_err());
        let missing = Netlist::parse("GND: TP1.1 TP2.1");
        assert_eq!(verify_gerber_netlist_iso(&b, &missing).verdict, Verdict::Failed);
        assert!(lean_export(&b, &extract(&b), &missing, "Missing").is_err());
    }

    /// The Lean witness files of the small cases (GERBER_ISO_LEAN=<formal/gerber_iso/GerberIso/Export>): written for `lake build` to check.
    #[test] fn lean_witnesses() {
        let Ok(dir) = std::env::var("GERBER_ISO_LEAN") else { eprintln!("skipped: no GERBER_ISO_LEAN"); return };
        std::fs::create_dir_all(&dir).unwrap();
        let mut names = vec![];
        for c in synth::cases() {
            let b = synth::board(&c.fab);
            let x = extract(&b);
            let name = format!("Case{}", c.id);
            match lean_export(&b, &x, &c.netlist, &name) {
                Ok(s) => { std::fs::write(format!("{dir}/{name}.lean"), s).unwrap(); names.push(name) }
                Err(e) => eprintln!("case {}: no Lean witness: {e}", c.id),
            }
        }
        let cut = drilled(synth::drill(false, 1, 2, &[(0, 399999, 1000 * synth::U)]));
        for (name, b) in [("CaseKelvin", kelvin(false)), ("CaseKelvinBypass", kelvin(true)), ("CaseDrillCut", cut)] {
            let s = lean_export(&b, &extract(&b), &Netlist::from_attrs(&b), name).unwrap();
            std::fs::write(format!("{dir}/{name}.lean"), s).unwrap();
            names.push(name.into());
        }
        eprintln!("lean witnesses: {names:?}");
        assert!(names.len() >= 5);
    }
}
