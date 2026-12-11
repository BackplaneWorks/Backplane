//! Filled polygons by the even-odd rule, and the box tests justified by the discrete Jordan box lemma.
//! Lean: `formal/lean-eda/Eda/Polygon.lean`.
use super::geom::{capsule_clears_rect, cross, pt, Pt, Rect};

/// Lean `crosses`: the rightward ray from `p` crosses edge `a b` (half-open rule).
pub fn crosses(a: Pt, b: Pt, p: Pt) -> bool {
    (a.y <= p.y && p.y < b.y && 0 < cross(a, b, p)) || (b.y <= p.y && p.y < a.y && cross(a, b, p) < 0)
}
/// Lean `edges`: the closed edge cycle of a vertex list.
pub fn edges(poly: &[Pt]) -> impl Iterator<Item = (Pt, Pt)> + '_ {
    (0..poly.len()).map(move |i| (poly[i], poly[if i + 1 == poly.len() { 0 } else { i + 1 }]))
}
/// Lean `insideEO`.
pub fn inside_eo(poly: &[Pt], p: Pt) -> bool { edges(poly).fold(false, |acc, (a, b)| acc ^ crosses(a, b, p)) }
/// Lean `segAvoidsRect`.
pub fn seg_avoids_rect(a: Pt, b: Pt, m: &Rect) -> bool { capsule_clears_rect(a, b, 0, m) }
/// Lean `boundary` (`cancel (edges poly)`), as a multiset: the cycle without its seams. A filled zone with holes is one outline
/// whose holes hang on seams, segments walked once each way; an edge and its reverse cancel (theorem `par_cancel`: no parity
/// count sees them). What is left of a segment is the surplus of one direction over the other (of a point edge, its parity).
pub fn boundary(poly: &[Pt]) -> Vec<(Pt, Pt)> {
    let mut n: std::collections::HashMap<(Pt, Pt), i64> = std::collections::HashMap::new();
    for (a, b) in edges(poly) { if (a.x, a.y) <= (b.x, b.y) { *n.entry((a, b)).or_insert(0) += 1 } else { *n.entry((b, a)).or_insert(0) -= 1 } }
    let mut out = vec![];
    for ((a, b), k) in n { let k = if a == b { k % 2 } else { k }; for _ in 0..k.abs() { out.push(if k > 0 { (a, b) } else { (b, a) }) } }
    out
}
/// Lean `polyAvoidsRect`: every bounding edge avoids the rectangle (seams may run through it).
pub fn poly_avoids_rect(poly: &[Pt], m: &Rect) -> bool { boundary(poly).iter().all(|(a, b)| seg_avoids_rect(*a, *b, m)) }
/// Lean `polyClearsRect`. Theorem `polyClearsRect_sound` (through `insideEO_const_on_box`): no lattice point of `m` is inside.
pub fn poly_clears_rect(poly: &[Pt], m: &Rect) -> bool { poly_avoids_rect(poly, m) && !inside_eo(poly, pt(m.x0, m.y0)) }
/// Lean `polyCoversRect`. Theorem `polyCoversRect_sound`: every lattice point of `m` is inside.
pub fn poly_covers_rect(poly: &[Pt], m: &Rect) -> bool { m.nonempty() && poly_avoids_rect(poly, m) && inside_eo(poly, pt(m.x0, m.y0)) }
