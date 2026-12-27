//! The serialized board IR and the report. Lean: `formal/lean-eda/Eda/IR.lean`.
//! A line-oriented text of integers: a keyword, then integer fields (nanometres, layer indices, net ids). `parse` and `report_all`
//! are the same functions as Lean's `parse` and `reportAll`; the differential tests compare the two reports byte for byte.
use super::creepage::{Creep3Spec, CreepSpec};
#[cfg(test)] use super::creepage::{check_creepage, check_creepage3, creep_bound, creep_bound3};
use super::engineering::{DividerSpec, StackSpec, ThermalSpec};
#[cfg(test)] use super::engineering::{check_divider, check_stackup, check_thermal, stack_interval, tj_upper};
use super::geom::Pt;
#[cfg(test)] use super::geom::{pt, Rect};
use super::interval::I;
#[cfg(test)] use super::interval::isqrt;
use super::pcb::{Board, Box3, LoopSpec, Moat, ReturnSpec, StitchSpec};
#[cfg(test)] use super::pcb::{area2, collisions, loop_violations, moat_violations, return_violations, stitch_violations, Fill, Pad, Track, Via};
use super::power::{DecapSpec, PdnSpec};
#[cfg(test)] use super::power::{check_decap, decap_distances, pdn_analyse, trace_ampacity};
use super::schematic::Sheet;
#[cfg(test)] use super::schematic::{check_refine, sch_violations, PowerSym, SLabel, SPin, Wire};
use super::signal::{ImpSpec, SkewSpec};
#[cfg(test)] use super::signal::{check_skew, imp_violations, skew_interval};
use super::Z;
use std::fmt::Write;

/// Lean `Spec`: one record to check, in file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spec {
    Moat(Moat), Ret(ReturnSpec), Stitch(StitchSpec), Loop(LoopSpec), Keepout3d(usize), Creep(CreepSpec), Creep3(Creep3Spec), Pdn(PdnSpec), Decap(DecapSpec),
    Imp(ImpSpec), Skew(SkewSpec), Stack(StackSpec), Divider(DividerSpec), Thermal(ThermalSpec),
    #[cfg_attr(not(test), allow(dead_code))] Amp(usize, Z), #[cfg_attr(not(test), allow(dead_code))] Isqrt(usize, Z),
    #[cfg_attr(not(test), allow(dead_code))] Ival(usize, Z, I, I), #[cfg_attr(not(test), allow(dead_code))] Refine(usize, usize, usize), SchGeom(usize, usize),
}

/// Lean `Model`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model { pub board: Board, pub boxes: Vec<Box3>, pub sheets: Vec<(usize, Sheet)>, pub specs: Vec<Spec>, pub errors: Vec<String> }

#[cfg(test)]
fn n(x: Z) -> usize { x.max(0) as usize }
#[cfg(test)]
fn pts(a: &[Z]) -> Vec<Pt> { a.chunks_exact(2).map(|c| pt(c[0], c[1])).collect() }
#[cfg(test)]
fn triples(a: &[Z]) -> Vec<(usize, usize, Z)> { a.chunks_exact(3).map(|c| (n(c[0]), n(c[1]), c[2])).collect() }

impl Model {
    /// Lean `Model.sheet`: an absent sheet is the empty sheet.
    pub fn sheet(&self, k: usize) -> Sheet { self.sheets.iter().find(|s| s.0 == k).map(|s| s.1.clone()).unwrap_or_default() }
    #[cfg(test)]
    fn sheet_mut(&mut self, k: usize) -> &mut Sheet {
        if let Some(i) = self.sheets.iter().position(|s| s.0 == k) { return &mut self.sheets[i].1 }
        self.sheets.push((k, Sheet::default()));
        &mut self.sheets.last_mut().unwrap().1
    }
    /// Lean `addLine`.
    #[cfg(test)]
    fn add(&mut self, kw: &str, a: &[Z]) {
        let b = &mut self.board;
        match (kw, a) {
            ("track", &[id, net, layer, ax, ay, bx, by, w]) => b.tracks.push(Track { id: n(id), net: n(net), layer: n(layer), a: pt(ax, ay), b: pt(bx, by), w }),
            ("via", &[id, net, x, y, dia, l0, l1]) => b.vias.push(Via { id: n(id), net: n(net), c: pt(x, y), dia, l0: n(l0), l1: n(l1) }),
            ("pad", &[id, net, l0, l1, x0, y0, x1, y1]) => b.pads.push(Pad { id: n(id), net: n(net), l0: n(l0), l1: n(l1), r: Rect::new(x0, y0, x1, y1) }),
            ("fill", [id, net, layer, ps @ ..]) => b.fills.push(Fill { id: n(*id), net: n(*net), layer: n(*layer), poly: pts(ps) }),
            ("box3", &[id, x0, y0, z0, x1, y1, z1]) => self.boxes.push(Box3 { id: n(id), x0, y0, z0, x1, y1, z1 }),
            ("moat", &[id, l0, l1, x0, y0, x1, y1]) => self.specs.push(Spec::Moat(Moat { id: n(id), r: Rect::new(x0, y0, x1, y1), l0: n(l0), l1: n(l1) })),
            ("return", &[id, net, layer, rn, rl]) => self.specs.push(Spec::Ret(ReturnSpec { id: n(id), net: n(net), layer: n(layer), ref_net: n(rn), ref_layer: n(rl) })),
            ("stitch", &[id, net, rn, dmax]) => self.specs.push(Spec::Stitch(StitchSpec { id: n(id), net: n(net), ref_net: n(rn), dmax })),
            ("loop", [id, amax2, net, l0, l1, sens, kx0, ky0, kx1, ky1, ps @ ..]) => self.specs.push(Spec::Loop(LoopSpec { id: n(*id), poly: pts(ps), amax2: *amax2, net: n(*net), l0: n(*l0), l1: n(*l1), sens: n(*sens), keep: Rect::new(*kx0, *ky0, *kx1, *ky1) })),
            ("keepout3d", &[id]) => self.specs.push(Spec::Keepout3d(n(id))),
            ("creep", &[id, req, ax, ay, bx, by, sx0, sy0, sx1, sy1]) => self.specs.push(Spec::Creep(CreepSpec { id: n(id), a: pt(ax, ay), b: pt(bx, by), slot: Rect::new(sx0, sy0, sx1, sy1), req })),
            ("creep3", &[id, req, ax, ay, bx, by, sx0, sy0, sx1, sy1, t, opp]) => self.specs.push(Spec::Creep3(Creep3Spec { base: CreepSpec { id: n(id), a: pt(ax, ay), b: pt(bx, by), slot: Rect::new(sx0, sy0, sx1, sy1), req }, t, opposite: opp != 0 })),
            ("pdn", [id, nn, src, dst, req, es @ ..]) => self.specs.push(Spec::Pdn(PdnSpec { id: n(*id), n: n(*nn), edges: triples(es), src: n(*src), dst: n(*dst), req: *req })),
            ("decap", [id, nn, src, cap, pin, max_dist, slack, es @ ..]) => self.specs.push(Spec::Decap(DecapSpec { id: n(*id), n: n(*nn), edges: triples(es), src: n(*src), cap: n(*cap), pin: n(*pin), max_dist: *max_dist, slack: *slack })),
            ("imp", [id, net, layer, etch, zlo, zhi, ks @ ..]) => self.specs.push(Spec::Imp(ImpSpec { id: n(*id), net: n(*net), layer: n(*layer), table: ks.chunks_exact(2).map(|c| (c[0], c[1])).collect(), etch: *etch, target: I::new(*zlo, *zhi) })),
            ("skew", &[id, p, q, tlo, thi, budget]) => self.specs.push(Spec::Skew(SkewSpec { id: n(id), net_p: n(p), net_n: n(q), tpd: I::new(tlo, thi), budget })),
            ("stack", [id, glo, ghi, ls @ ..]) => self.specs.push(Spec::Stack(StackSpec { id: n(*id), links: ls.chunks_exact(3).map(|c| (c[0], I::new(c[1], c[2]))).collect(), gap: I::new(*glo, *ghi) })),
            ("divider", &[id, vlo, vhi, r1lo, r1hi, r2lo, r2hi, alo, ahi]) => self.specs.push(Spec::Divider(DividerSpec { id: n(id), vin: I::new(vlo, vhi), r1: I::new(r1lo, r1hi), r2: I::new(r2lo, r2hi), adc: I::new(alo, ahi) })),
            ("thermal", &[id, talo, tahi, vilo, vihi, volo, vohi, ilo, ihi, thlo, thhi, tj]) => self.specs.push(Spec::Thermal(ThermalSpec { id: n(id), ta: I::new(talo, tahi), vin: I::new(vilo, vihi), vout: I::new(volo, vohi), iload: I::new(ilo, ihi), theta: I::new(thlo, thhi), tj_max: tj })),
            ("amp", &[id, w]) => self.specs.push(Spec::Amp(n(id), w)),
            ("isqrt", &[id, x]) => self.specs.push(Spec::Isqrt(n(id), x)),
            ("ival", &[id, op, alo, ahi, blo, bhi]) => self.specs.push(Spec::Ival(n(id), op, I::new(alo, ahi), I::new(blo, bhi))),
            ("refine", &[id, old, new]) => self.specs.push(Spec::Refine(n(id), n(old), n(new))),
            ("schgeom", &[id, k]) => self.specs.push(Spec::SchGeom(n(id), n(k))),
            ("sheet", &[k, nn, grid]) => { let s = self.sheet_mut(n(k)); s.n = n(nn); s.grid = grid }
            ("swire", &[k, id, node, ax, ay, bx, by]) => self.sheet_mut(n(k)).wires.push(Wire { id: n(id), node: n(node), a: pt(ax, ay), b: pt(bx, by) }),
            ("spin", &[k, node, sym, pin, etype, x, y]) => self.sheet_mut(n(k)).pins.push(SPin { node: n(node), sym: n(sym), pin: n(pin), etype: n(etype), pos: pt(x, y) }),
            ("slabel", &[k, id, node, name, x, y]) => self.sheet_mut(n(k)).labels.push(SLabel { id: n(id), node: n(node), name: n(name), pos: pt(x, y) }),
            ("sjunc", &[k, x, y]) => self.sheet_mut(n(k)).juncs.push(pt(x, y)),
            ("sbox", &[k, id, x0, y0, x1, y1]) => self.sheet_mut(n(k)).boxes.push((n(id), Rect::new(x0, y0, x1, y1))),
            ("spower", &[k, id, kind, px, py, bx, by]) => self.sheet_mut(n(k)).powers.push(PowerSym { id: n(id), kind: n(kind), pin: pt(px, py), body: pt(bx, by) }),
            _ => self.errors.push(format!("bad record: {kw} ({} fields)", a.len())),
        }
    }
}

/// An integer as Lean's `String.toInt?` reads it: an optional `-`, then decimal digits.
#[cfg(test)]
fn int(s: &str) -> Option<Z> {
    let d = s.strip_prefix('-').unwrap_or(s);
    if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) { return None }
    s.parse().ok()
}

/// Lean `parse`.
#[cfg(test)]
pub fn parse(text: &str) -> Model {
    let mut m = Model::default();
    for line in text.split('\n') {
        let mut toks = line.split(' ').filter(|t| !t.is_empty());
        let Some(kw) = toks.next() else { continue };
        if kw.starts_with('#') { continue }
        match toks.map(int).collect::<Option<Vec<Z>>>() {
            Some(a) => m.add(kw, &a),
            None => m.errors.push(format!("non-integer field in: {kw}")),
        }
    }
    m
}

#[cfg(test)]
fn verdict(ok: bool) -> &'static str { if ok { "PASS" } else { "FAIL" } }
/// Lean `List.eraseDups`: each item once, in the order of first appearance.
#[cfg(test)]
fn once<T: Copy + std::hash::Hash + Eq>(l: &[T]) -> Vec<T> { let mut seen = std::collections::HashSet::new(); l.iter().copied().filter(|x| seen.insert(*x)).collect() }
#[cfg(test)]
fn pairs2(l: &[(usize, usize)]) -> String { once(l).iter().map(|(a, b)| format!(" {a}:{b}")).collect() }
#[cfg(test)]
fn ids(l: &[usize]) -> String { once(l).iter().map(|a| format!(" {a}")).collect() }

/// Lean `report`: one verdict line. Every `PASS` is the hypothesis of the spec's `*_sound` theorem.
#[cfg(test)]
pub fn report(m: &Model, s: &Spec) -> String {
    match s {
        Spec::Moat(x) => { let v = moat_violations(&m.board, x); format!("moat {} {}{}", x.id, verdict(v.is_empty()), pairs2(&v)) }
        Spec::Ret(x) => { let v = return_violations(&m.board, x); format!("return {} {}{}", x.id, verdict(v.is_empty()), ids(&v)) }
        Spec::Stitch(x) => { let v = stitch_violations(&m.board, x); format!("stitch {} {}{}", x.id, verdict(v.is_empty()), ids(&v)) }
        Spec::Loop(x) => { let v = loop_violations(&m.board, x); format!("loop {} {} area2={}{}", x.id, verdict(v.is_empty()), area2(&x.poly), pairs2(&v)) }
        Spec::Keepout3d(id) => { let v = collisions(&m.boxes); format!("keepout3d {} {}{}", id, verdict(v.is_empty()), pairs2(&v)) }
        Spec::Creep(x) => format!("creep {} {} bound={}", x.id, verdict(check_creepage(x)), creep_bound(x)),
        Spec::Creep3(x) => format!("creep3 {} {} bound={}", x.base.id, verdict(check_creepage3(x)), creep_bound3(x)),
        Spec::Pdn(x) => { let r = pdn_analyse(x); format!("pdn {} {} value={} cut={} cert={}", x.id, verdict(r.ok), r.value, r.cut, if r.ok { "flow" } else if r.cut_ok { "cut" } else { "none" }) }
        Spec::Decap(x) => match decap_distances(x) {
            Some((d, sc, sp)) => format!("decap {} {} d={} sc={} sp={}", x.id, verdict(check_decap(x)), d, sc, sp),
            None => format!("decap {} FAIL unreachable", x.id),
        },
        Spec::Imp(x) => { let v = imp_violations(&m.board, x); format!("imp {} {}{}", x.id, verdict(v.is_empty()), ids(&v)) }
        Spec::Skew(x) => match skew_interval(&m.board, x) {
            Some(i) => format!("skew {} {} lo={} hi={}", x.id, verdict(check_skew(&m.board, x)), i.lo, i.hi),
            None => format!("skew {} FAIL none", x.id),
        },
        Spec::Stack(x) => { let i = stack_interval(&x.links); format!("stack {} {} lo={} hi={}", x.id, verdict(check_stackup(x)), i.lo, i.hi) }
        Spec::Divider(x) => format!("divider {} {}", x.id, verdict(check_divider(x))),
        Spec::Thermal(x) => match tj_upper(x) {
            Some(u) => format!("thermal {} {} tj6={}", x.id, verdict(check_thermal(x)), u),
            None => format!("thermal {} FAIL none", x.id),
        },
        Spec::Amp(id, w) => format!("amp {} {}", id, trace_ampacity(*w)),
        Spec::Isqrt(id, x) => match isqrt(*x) { Some(r) => format!("isqrt {id} {r}"), None => format!("isqrt {id} none") },
        Spec::Ival(id, op, a, b) => {
            let r = match op { 0 => Some(a.add(*b)), 1 => Some(a.sub(*b)), 2 => Some(a.mul(*b)), _ => a.div(*b) };
            match r { Some(i) => format!("ival {} {} {}", id, i.lo, i.hi), None => format!("ival {id} none") }
        }
        Spec::Refine(id, old, new) => format!("refine {} {}", id, verdict(check_refine(&m.sheet(*old), &m.sheet(*new)))),
        Spec::SchGeom(id, k) => {
            let v = sch_violations(&m.sheet(*k));
            format!("schgeom {} {}{}", id, verdict(v.is_empty()), v.iter().map(|(a, b, c)| format!(" {a}:{b}:{c}")).collect::<String>())
        }
    }
}

/// Lean `reportAll`.
#[cfg(test)]
pub fn report_all(m: &Model) -> String {
    let mut out = String::new();
    for e in &m.errors { let _ = writeln!(out, "error {e}"); }
    for s in &m.specs { out.push_str(&report(m, s)); out.push('\n') }
    out
}

/// The IR text of a model (`parse(&write(m)) == m` for a model without errors; tested).
pub fn write(m: &Model) -> String {
    let mut o = String::new();
    let p = |ps: &[Pt]| ps.iter().map(|q| format!(" {} {}", q.x, q.y)).collect::<String>();
    let e3 = |es: &[(usize, usize, Z)]| es.iter().map(|e| format!(" {} {} {}", e.0, e.1, e.2)).collect::<String>();
    for t in &m.board.tracks { let _ = writeln!(o, "track {} {} {} {} {} {} {} {}", t.id, t.net, t.layer, t.a.x, t.a.y, t.b.x, t.b.y, t.w); }
    for v in &m.board.vias { let _ = writeln!(o, "via {} {} {} {} {} {} {}", v.id, v.net, v.c.x, v.c.y, v.dia, v.l0, v.l1); }
    for d in &m.board.pads { let _ = writeln!(o, "pad {} {} {} {} {} {} {} {}", d.id, d.net, d.l0, d.l1, d.r.x0, d.r.y0, d.r.x1, d.r.y1); }
    for f in &m.board.fills { let _ = writeln!(o, "fill {} {} {}{}", f.id, f.net, f.layer, p(&f.poly)); }
    for b in &m.boxes { let _ = writeln!(o, "box3 {} {} {} {} {} {} {}", b.id, b.x0, b.y0, b.z0, b.x1, b.y1, b.z1); }
    for (k, s) in &m.sheets {
        let _ = writeln!(o, "sheet {} {} {}", k, s.n, s.grid);
        for w in &s.wires { let _ = writeln!(o, "swire {} {} {} {} {} {} {}", k, w.id, w.node, w.a.x, w.a.y, w.b.x, w.b.y); }
        for q in &s.pins { let _ = writeln!(o, "spin {} {} {} {} {} {} {}", k, q.node, q.sym, q.pin, q.etype, q.pos.x, q.pos.y); }
        for l in &s.labels { let _ = writeln!(o, "slabel {} {} {} {} {} {}", k, l.id, l.node, l.name, l.pos.x, l.pos.y); }
        for j in &s.juncs { let _ = writeln!(o, "sjunc {} {} {}", k, j.x, j.y); }
        for (id, r) in &s.boxes { let _ = writeln!(o, "sbox {} {} {} {} {} {}", k, id, r.x0, r.y0, r.x1, r.y1); }
        for w in &s.powers { let _ = writeln!(o, "spower {} {} {} {} {} {} {}", k, w.id, w.kind, w.pin.x, w.pin.y, w.body.x, w.body.y); }
    }
    for s in &m.specs {
        let _ = match s {
            Spec::Moat(x) => writeln!(o, "moat {} {} {} {} {} {} {}", x.id, x.l0, x.l1, x.r.x0, x.r.y0, x.r.x1, x.r.y1),
            Spec::Ret(x) => writeln!(o, "return {} {} {} {} {}", x.id, x.net, x.layer, x.ref_net, x.ref_layer),
            Spec::Stitch(x) => writeln!(o, "stitch {} {} {} {}", x.id, x.net, x.ref_net, x.dmax),
            Spec::Loop(x) => writeln!(o, "loop {} {} {} {} {} {} {} {} {} {}{}", x.id, x.amax2, x.net, x.l0, x.l1, x.sens, x.keep.x0, x.keep.y0, x.keep.x1, x.keep.y1, p(&x.poly)),
            Spec::Keepout3d(id) => writeln!(o, "keepout3d {id}"),
            Spec::Creep(x) => writeln!(o, "creep {} {} {} {} {} {} {} {} {} {}", x.id, x.req, x.a.x, x.a.y, x.b.x, x.b.y, x.slot.x0, x.slot.y0, x.slot.x1, x.slot.y1),
            Spec::Creep3(c) => { let x = &c.base; writeln!(o, "creep3 {} {} {} {} {} {} {} {} {} {} {} {}", x.id, x.req, x.a.x, x.a.y, x.b.x, x.b.y, x.slot.x0, x.slot.y0, x.slot.x1, x.slot.y1, c.t, c.opposite as u8) }
            Spec::Pdn(x) => writeln!(o, "pdn {} {} {} {} {}{}", x.id, x.n, x.src, x.dst, x.req, e3(&x.edges)),
            Spec::Decap(x) => writeln!(o, "decap {} {} {} {} {} {} {}{}", x.id, x.n, x.src, x.cap, x.pin, x.max_dist, x.slack, e3(&x.edges)),
            Spec::Imp(x) => writeln!(o, "imp {} {} {} {} {} {}{}", x.id, x.net, x.layer, x.etch, x.target.lo, x.target.hi, x.table.iter().map(|k| format!(" {} {}", k.0, k.1)).collect::<String>()),
            Spec::Skew(x) => writeln!(o, "skew {} {} {} {} {} {}", x.id, x.net_p, x.net_n, x.tpd.lo, x.tpd.hi, x.budget),
            Spec::Stack(x) => writeln!(o, "stack {} {} {}{}", x.id, x.gap.lo, x.gap.hi, x.links.iter().map(|l| format!(" {} {} {}", l.0, l.1.lo, l.1.hi)).collect::<String>()),
            Spec::Divider(x) => writeln!(o, "divider {} {} {} {} {} {} {} {} {}", x.id, x.vin.lo, x.vin.hi, x.r1.lo, x.r1.hi, x.r2.lo, x.r2.hi, x.adc.lo, x.adc.hi),
            Spec::Thermal(x) => writeln!(o, "thermal {} {} {} {} {} {} {} {} {} {} {} {}", x.id, x.ta.lo, x.ta.hi, x.vin.lo, x.vin.hi, x.vout.lo, x.vout.hi, x.iload.lo, x.iload.hi, x.theta.lo, x.theta.hi, x.tj_max),
            Spec::Amp(id, w) => writeln!(o, "amp {id} {w}"),
            Spec::Isqrt(id, x) => writeln!(o, "isqrt {id} {x}"),
            Spec::Ival(id, op, a, b) => writeln!(o, "ival {} {} {} {} {} {}", id, op, a.lo, a.hi, b.lo, b.hi),
            Spec::Refine(id, a, b) => writeln!(o, "refine {id} {a} {b}"),
            Spec::SchGeom(id, k) => writeln!(o, "schgeom {id} {k}"),
        };
    }
    o
}
