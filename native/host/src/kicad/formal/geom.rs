//! Exact planar geometry on the nanometre lattice. Lean: `formal/lean-eda/Eda/Geom.lean`.
use super::Z;

/// Lean `Eda.Pt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pt { pub x: Z, pub y: Z }
pub fn pt(x: Z, y: Z) -> Pt { Pt { x, y } }

/// Lean `Eda.Rect`: closed `[x0,x1] × [y0,y1]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect { pub x0: Z, pub y0: Z, pub x1: Z, pub y1: Z }

impl Rect {
    pub fn new(x0: Z, y0: Z, x1: Z, y1: Z) -> Rect { Rect { x0, y0, x1, y1 } }
    /// Lean `Rect.Mem`.
    pub fn has(&self, p: Pt) -> bool { self.x0 <= p.x && p.x <= self.x1 && self.y0 <= p.y && p.y <= self.y1 }
    /// Lean `Rect.corners` (same order).
    pub fn corners(&self) -> [Pt; 4] { [pt(self.x0, self.y0), pt(self.x1, self.y0), pt(self.x0, self.y1), pt(self.x1, self.y1)] }
    /// Lean `Rect.nonempty`.
    pub fn nonempty(&self) -> bool { self.x0 <= self.x1 && self.y0 <= self.y1 }
}

/// Lean `rectsDisjoint`; `rectsDisjoint_sound` (no common point) and `rectsDisjoint_complete` (a common point when it fails).
pub fn rects_disjoint(a: &Rect, b: &Rect) -> bool { a.x1 < b.x0 || b.x1 < a.x0 || a.y1 < b.y0 || b.y1 < a.y0 }

/// Lean `cross`: twice the signed area of `a b p`.
pub fn cross(a: Pt, b: Pt, p: Pt) -> Z { (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x) }
/// Lean `dot`.
#[cfg(test)]
pub fn dot(a: Pt, b: Pt, p: Pt) -> Z { (b.x - a.x) * (p.x - a.x) + (b.y - a.y) * (p.y - a.y) }
/// Lean `dist2`.
pub fn dist2(a: Pt, b: Pt) -> Z { (b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y) }

/// Lean `InCapsule`: `p` is within Euclidean distance `r` of segment `a b` (exact, denominators cleared).
#[cfg(test)]
pub fn in_capsule(a: Pt, b: Pt, r: Z, p: Pt) -> bool {
    let t = dot(a, b, p);
    if t <= 0 { dist2(a, p) <= r * r }
    else if dist2(a, b) <= t { dist2(b, p) <= r * r }
    else { let c = cross(a, b, p); c * c <= r * r * dist2(a, b) }
}

/// Lean `bboxSeparated`.
pub fn bbox_separated(a: Pt, b: Pt, r: Z, m: &Rect) -> bool {
    a.x.max(b.x) + r < m.x0 || m.x1 < a.x.min(b.x) - r || a.y.max(b.y) + r < m.y0 || m.y1 < a.y.min(b.y) - r
}
/// Lean `sideSeparated`: all four corners strictly more than `r` to one side of the line.
pub fn side_separated(a: Pt, b: Pt, r: Z, m: &Rect) -> bool {
    let lim = r * r * dist2(a, b);
    let cs = m.corners().map(|c| cross(a, b, c));
    cs.iter().all(|c| 0 < *c && lim < c * c) || cs.iter().all(|c| *c < 0 && lim < c * c)
}
/// Lean `capsuleClearsRect`. Theorem `capsuleClearsRect_sound`: when true, no lattice point of `m` is within `r` of the segment.
pub fn capsule_clears_rect(a: Pt, b: Pt, r: Z, m: &Rect) -> bool { 0 <= r && (bbox_separated(a, b, r, m) || side_separated(a, b, r, m)) }
