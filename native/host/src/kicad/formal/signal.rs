//! Impedance and skew budgets by interval arithmetic. Lean: `formal/lean-eda/Eda/Signal.lean`.
use super::geom::{dist2, Pt};
use super::interval::{check_expr_within, isqrt, Expr, I};
use super::pcb::{Board, Track};
use super::Z;

/// Lean `Knot`: `(trace width nm, Z0 mΩ)`.
pub type Knot = (Z, Z);

/// Lean `interpExpr`: fixed-point linear interpolation on one table piece (`interpExpr_eval`).
pub fn interp_expr(a: Knot, b: Knot) -> Expr {
    use Expr::*;
    Add(Box::new(Const(a.1)), Box::new(Div(Box::new(Mul(Box::new(Const(b.1 - a.1)), Box::new(Sub(Box::new(Var(0)), Box::new(Const(a.0)))))), Box::new(Const(b.0 - a.0)))))
}
/// Lean `pieceOK`.
fn piece_ok(w: I, tgt: I, a: Knot, b: Knot) -> bool {
    w.hi < a.0 || b.0 < w.lo || check_expr_within(&|_| I::new(w.lo.max(a.0), w.hi.min(b.0)), &interp_expr(a, b), tgt)
}
/// Lean `checkWidth`. Theorem `checkWidth_sound`: for every width in `w`, the table covers it and the interpolated impedance lies
/// in `tgt` (`Valid_Width`).
pub fn check_width(tbl: &[Knot], w: I, tgt: I) -> bool {
    tbl.len() >= 2 && tbl[0].0 <= w.lo && w.hi <= tbl[tbl.len() - 1].0 && tbl.windows(2).all(|p| piece_ok(w, tgt, p[0], p[1]))
}

/// Lean `ImpSpec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImpSpec { pub id: usize, pub net: usize, pub layer: usize, pub table: Vec<Knot>, pub etch: Z, pub target: I }
/// Lean `impViolations`. Theorem `checkImpedance_sound`.
pub fn imp_violations(b: &Board, s: &ImpSpec) -> Vec<usize> {
    b.tracks.iter().filter(|t| t.net == s.net && t.layer == s.layer && !check_width(&s.table, I::new(t.w - s.etch, t.w + s.etch), s.target)).map(|t| t.id).collect()
}

/// Lean `segLen`: the enclosure `[s, s+1]` of a segment's length (`segLen_encloses`).
pub fn seg_len(a: Pt, b: Pt) -> Option<I> { isqrt(dist2(a, b)).map(|s| I::new(s, s + 1)) }
/// Lean `netLen`: routed length enclosure of a net.
pub fn net_len(ts: &[Track], net: usize) -> Option<I> {
    let mut acc = I::point(0);
    for t in ts.iter().filter(|t| t.net == net) { acc = seg_len(t.a, t.b)?.add(acc) }
    Some(acc)
}
/// Lean `SkewSpec`: propagation delay interval (zs/nm) and the allowed skew (zs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkewSpec { pub id: usize, pub net_p: usize, pub net_n: usize, pub tpd: I, pub budget: Z }
/// Lean `skewInterval`: `tpd × (Lp − Ln)`.
pub fn skew_interval(b: &Board, s: &SkewSpec) -> Option<I> { Some(s.tpd.mul(net_len(&b.tracks, s.net_p)?.sub(net_len(&b.tracks, s.net_n)?))) }
/// Lean `checkSkew`. Theorem `checkSkew_sound`.
pub fn check_skew(b: &Board, s: &SkewSpec) -> bool { skew_interval(b, s).is_some_and(|i| i.subset(I::new(-s.budget, s.budget))) }
