//! Power-delivery invariants. Lean: `formal/lean-eda/Eda/Power.lean`.
use super::graph::{check_flow, cut_cap, net_out, sssp, FEdge};
use super::Z;

/// Lean `ampTable`: external 1 oz copper, 10 °C rise, trace width (nm) → ampacity (mA), rounded down.
pub const AMP_TABLE: [(Z, Z); 19] = [(100000, 400), (127000, 500), (152400, 600), (200000, 750), (254000, 900), (300000, 1000), (381000, 1250),
    (508000, 1500), (635000, 1800), (762000, 2100), (1016000, 2600), (1270000, 3100), (1524000, 3500), (2032000, 4300), (2540000, 5000),
    (3810000, 6800), (5080000, 8400), (7620000, 11400), (10160000, 14000)];
/// Lean `stepLookup` / `traceAmpacity`; `traceAmpacity_mono`: a wider trace is never rated for less.
pub fn trace_ampacity(w: Z) -> Z { AMP_TABLE.iter().filter(|(k, _)| *k <= w).map(|(_, v)| *v).fold(0, Z::max) }
/// Lean `viaAmpacity`.
pub fn via_ampacity(drill: Z) -> Z { trace_ampacity(3 * drill) }

/// Lean `PdnSpec`: copper elements `(u, v, ampacity mA)`, source, load and the demanded current.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdnSpec { pub id: usize, pub n: usize, pub edges: Vec<(usize, usize, Z)>, pub src: usize, pub dst: usize, pub req: Z }

fn residual(e: (usize, usize, Z), f: Z, x: usize) -> Z { if e.0 == x { e.2 - f } else { e.2 + f } }
fn geti(v: &[Z], i: usize) -> Z { v.get(i).copied().unwrap_or(0) }
fn gete(es: &[(usize, usize, Z)], i: usize) -> (usize, usize, Z) { es.get(i).copied().unwrap_or((0, 0, 0)) }

/// Lean `residualBfs`: for each node the element it was entered through (-1 not reached, -2 the source).
fn residual_bfs(n: usize, es: &[(usize, usize, Z)], f: &[Z], s: usize) -> Vec<Z> {
    let mut pred: Vec<Z> = vec![-1; n];
    if s < n { pred[s] = -2 }
    let mut queue = vec![s];
    let mut head = 0;
    for _ in 0..n {
        if head < queue.len() {
            let x = queue[head];
            head += 1;
            for i in 0..es.len() {
                let e = es[i];
                if e.0 == x || e.1 == x {
                    let y = if e.0 == x { e.1 } else { e.0 };
                    if y < n && y != x && pred[y] == -1 && residual(e, geti(f, i), x) > 0 { pred[y] = i as Z; queue.push(y) }
                }
            }
        }
    }
    pred
}
/// Lean `augment`.
fn augment(n: usize, es: &[(usize, usize, Z)], f: &[Z], pred: &[Z], t: usize) -> Vec<Z> {
    let (mut x, mut bott) = (t, -1 as Z);
    for _ in 0..n {
        let p = geti(pred, x);
        if p >= 0 {
            let i = p as usize; let e = gete(es, i);
            let from = if e.1 == x { e.0 } else { e.1 };
            let r = residual(e, geti(f, i), from);
            bott = if bott < 0 { r } else { bott.min(r) };
            x = from;
        }
    }
    if bott <= 0 { return f.to_vec() }
    let mut g = f.to_vec();
    x = t;
    for _ in 0..n {
        let p = geti(pred, x);
        if p >= 0 {
            let i = p as usize; let e = gete(es, i);
            let from = if e.1 == x { e.0 } else { e.1 };
            if i < g.len() { if e.0 == from { g[i] += bott } else { g[i] -= bott } }
            x = from;
        }
    }
    g
}
/// Lean `maxFlow` (Edmonds–Karp). Its result is not trusted: `check_flow` and the cut are what the theorems speak about.
fn max_flow(n: usize, es: &[(usize, usize, Z)], s: usize, t: usize) -> (Vec<Z>, Vec<Z>) {
    let mut f: Vec<Z> = vec![0; es.len()];
    let mut pred = residual_bfs(n, es, &f, s);
    for _ in 0..(n * es.len() + 1) {
        if t < n && s != t && geti(&pred, t) != -1 { f = augment(n, es, &f, &pred, t); pred = residual_bfs(n, es, &f, s) } else { break }
    }
    (f, pred)
}

/// Lean `PdnResult` with the verdicts of `checkPdn` and `checkPdnCut`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdnResult { pub flow: Vec<FEdge>, pub value: Z, pub cut: Z, pub cut_side: Vec<bool>, pub ok: bool, pub cut_ok: bool }

/// Lean `pdnAnalyse`, `checkPdn`, `checkPdnCut`. Theorems: `checkPdn_sound` (`ok`: a Kirchhoff-feasible current distribution
/// within every ampacity delivers the demand) and `pdnCut_refutes` (`cut_ok`: the reported cut proves no distribution can).
pub fn pdn_analyse(s: &PdnSpec) -> PdnResult {
    let (f, pred) = max_flow(s.n, &s.edges, s.src, s.dst);
    let flow: Vec<FEdge> = s.edges.iter().enumerate().map(|(i, e)| FEdge { u: e.0, v: e.1, cap: e.2, f: geti(&f, i) }).collect();
    let value = net_out(&flow, s.src);
    let side = |x: usize| pred.get(x).copied().unwrap_or(-1) != -1;
    let cut = cut_cap(&side, &s.edges);
    let ok = check_flow(s.n, &flow, s.src, s.dst) && s.req <= value;
    let cut_ok = s.src < s.n && side(s.src) && !side(s.dst) && cut < s.req;
    let nodes = s.n.max(s.edges.iter().map(|e| e.0.max(e.1) + 1).max().unwrap_or(0));
    PdnResult { flow, value, cut, cut_side: (0..nodes).map(side).collect(), ok, cut_ok }
}

/// Lean `DecapSpec`: the supply net's copper as `(u, v, length nm)`, the source, capacitor and IC pin nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecapSpec { pub id: usize, pub n: usize, pub edges: Vec<(usize, usize, Z)>, pub src: usize, pub cap: usize, pub pin: usize, pub max_dist: Z, pub slack: Z }

/// Lean `decapDistances`: `(capacitor → pin, source → capacitor, source → pin)` copper distances, exact by `sssp_spec`.
pub fn decap_distances(s: &DecapSpec) -> Option<(Z, Z, Z)> {
    let inf: Z = 1 + s.edges.iter().map(|e| e.2.max(0)).sum::<Z>();
    let (dc, ds) = (sssp(s.n, &s.edges, s.cap, inf)?, sssp(s.n, &s.edges, s.src, inf)?);
    let g = |d: &[Z], v: usize| d.get(v).copied().unwrap_or(inf);
    if g(&dc, s.pin) != inf && g(&ds, s.cap) != inf && g(&ds, s.pin) != inf { Some((g(&dc, s.pin), g(&ds, s.cap), g(&ds, s.pin))) } else { None }
}
/// Lean `checkDecap`. Theorems `checkDecap_sound` (close along copper, and on a supply path within `slack` of the shortest, not on
/// a stub) and `decap_too_far` (a failure on distance means no copper path that short exists).
pub fn check_decap(s: &DecapSpec) -> bool { decap_distances(s).is_some_and(|(dcp, dsc, dsp)| dcp <= s.max_dist && dsc + dcp <= dsp + s.slack) }
