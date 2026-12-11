//! Verified graph kernels. Lean: `formal/lean-eda/Eda/Graph.lean`.
use super::Z;

/// Lean `lab`: a node outside the table is its own label.
pub fn lab(l: &[usize], v: usize) -> usize { l.get(v).copied().unwrap_or(v) }

/// Lean `components` (min-label propagation, `n + 1` passes at most). Theorem `components_spec`: two nodes get the same label
/// exactly when they are connected. `None` when no fixed point was reached.
pub fn components(n: usize, es: &[(usize, usize)]) -> Option<Vec<usize>> {
    let mut l: Vec<usize> = (0..n).collect();
    for _ in 0..=n {
        let before = l.clone();
        for &(u, v) in es {
            let m = lab(&l, u).min(lab(&l, v));
            if u < l.len() { l[u] = m }
            if v < l.len() { l[v] = m }
        }
        if l == before { break }
    }
    if es.iter().all(|&(u, v)| lab(&l, u) == lab(&l, v)) { Some(l) } else { None }
}

fn getd(d: &[Z], v: usize, inf: Z) -> Z { d.get(v).copied().unwrap_or(inf) }
/// Lean `relaxArc`.
fn relax_arc(inf: Z, d: &mut [Z], u: usize, v: usize, w: Z) {
    let du = getd(d, u, inf);
    if du < inf && du + w < getd(d, v, inf) && v < d.len() { d[v] = du + w }
}
/// Lean `sssp` (Bellman–Ford). Theorem `sssp_spec`: every entry other than `inf` is the length of a real walk from `s`, and no walk
/// is shorter. `None` when the table is not a feasible potential (Lean `feasible`).
pub fn sssp(n: usize, es: &[(usize, usize, Z)], s: usize, inf: Z) -> Option<Vec<Z>> {
    let mut d = vec![inf; n];
    if s < n { d[s] = 0 }
    for _ in 0..=n {
        let before = d.clone();
        for &(u, v, w) in es { relax_arc(inf, &mut d, u, v, w); relax_arc(inf, &mut d, v, u, w) }
        if d == before { break }
    }
    let ok = getd(&d, s, inf) <= 0 && es.iter().all(|&(u, v, w)| getd(&d, v, inf) <= getd(&d, u, inf) + w && getd(&d, u, inf) <= getd(&d, v, inf) + w);
    if ok { Some(d) } else { None }
}

/// Lean `FEdge`: a copper element with ampacity `cap` carrying the signed current `f` from `u` to `v`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FEdge { pub u: usize, pub v: usize, pub cap: Z, pub f: Z }

/// Lean `netOut`: net current leaving node `x`.
pub fn net_out(es: &[FEdge], x: usize) -> Z { es.iter().map(|e| (if e.u == x { e.f } else { 0 }) - (if e.v == x { e.f } else { 0 })).sum() }
/// Lean `checkFlow`; theorem `checkFlow_sound` gives `ValidFlow`.
pub fn check_flow(n: usize, es: &[FEdge], s: usize, t: usize) -> bool {
    es.iter().all(|e| e.u < n && e.v < n && -e.cap <= e.f && e.f <= e.cap) && (0..n).all(|x| x == s || x == t || net_out(es, x) == 0)
}
/// Lean `cutCap3`: the ampacity crossing the cut. Theorem `flow_le_cut`: no feasible flow exceeds it.
pub fn cut_cap(side: &dyn Fn(usize) -> bool, es: &[(usize, usize, Z)]) -> Z { es.iter().map(|&(u, v, c)| if side(u) != side(v) { c } else { 0 }).sum() }
