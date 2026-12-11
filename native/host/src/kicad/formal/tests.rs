//! Lean == Rust, and what the checks find on real boards.
//!
//! A *case* is an IR text. `differ` runs the Rust report on it and compares, byte for byte, with
//!  - the Lean program's recorded report, `formal/lean-eda/golden/<name>.out`, always (a machine without Lean still tests parity);
//!  - the Lean program itself (`formal/lean-eda/.lake/build/bin/edacheck`), when it is built.
//! `FORMAL_WRITE_GOLDEN=1` rewrites the recorded cases from the Lean program; `FORMAL_REQUIRE_LEAN=1` fails without the program,
//! `FORMAL_REQUIRE_BOARDS=1` fails without the real boards (they are not in the repository; `FORMAL_ESD_REPO`, `FORMAL_RECEIVER`
//! and `FORMAL_MINER` say where they are). `formal/lean-eda/verify.sh` sets both.
use super::creepage::{Creep3Spec, CreepSpec};
use super::engineering::{DividerSpec, StackSpec, ThermalSpec};
use super::extract;
use super::geom::{pt, Pt, Rect};
use super::interval::{isqrt, Expr, I};
use super::ir::{self, Model, Spec};
use super::pcb::*;
use super::power::{DecapSpec, PdnSpec};
use super::schematic::*;
use super::signal::{ImpSpec, SkewSpec};
use super::Z;
use std::path::{Path, PathBuf};

fn lean_dir() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formal/lean-eda") }
fn env_on(k: &str) -> bool { std::env::var(k).is_ok_and(|v| !v.is_empty() && v != "0") }
/// The built Lean checker, if there is one.
fn lean_exe() -> Option<PathBuf> {
    let p = lean_dir().join(".lake/build/bin/edacheck");
    if p.is_file() { return Some(p) }
    assert!(!env_on("FORMAL_REQUIRE_LEAN"), "FORMAL_REQUIRE_LEAN is set and {} is not built (cd formal/lean-eda && lake build)", p.display());
    None
}
fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bp-formal-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}
fn lean_report(exe: &Path, ir_path: &Path) -> String {
    let o = std::process::Command::new(exe).arg(ir_path).output().expect("edacheck runs");
    assert!(o.status.success(), "edacheck failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}
/// The first lines two reports differ at, for a failure message.
fn first_diff(a: &str, b: &str) -> String {
    let (x, y): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    for i in 0..x.len().max(y.len()) { if x.get(i) != y.get(i) { return format!("line {}:\n  rust: {:?}\n  lean: {:?}", i + 1, x.get(i), y.get(i)) } }
    "same".into()
}
/// One recorded case: Rust against Lean's recorded report and against Lean itself. Returns the report.
fn differ(name: &str, ir_text: &str) -> String {
    let rust = ir::report_all(&ir::parse(ir_text));
    let (gi, go) = (lean_dir().join(format!("golden/{name}.ir")), lean_dir().join(format!("golden/{name}.out")));
    let exe = lean_exe();
    if env_on("FORMAL_WRITE_GOLDEN") {
        let exe = exe.as_ref().expect("FORMAL_WRITE_GOLDEN needs the Lean program");
        std::fs::create_dir_all(gi.parent().unwrap()).unwrap();
        std::fs::write(&gi, ir_text).unwrap();
        std::fs::write(&go, lean_report(exe, &gi)).unwrap();
    }
    let recorded_ir = std::fs::read_to_string(&gi).unwrap_or_else(|_| panic!("{} is not recorded: run with FORMAL_WRITE_GOLDEN=1", gi.display()));
    assert!(recorded_ir == ir_text, "case {name}: the recorded IR is not what the test makes now (FORMAL_WRITE_GOLDEN=1 records it again)");
    let recorded = std::fs::read_to_string(&go).unwrap();
    assert!(rust == recorded, "case {name}: Rust differs from Lean's recorded report at {}", first_diff(&rust, &recorded));
    if let Some(exe) = exe { let live = lean_report(&exe, &gi); assert!(rust == live, "case {name}: Rust differs from Lean at {}", first_diff(&rust, &live)) }
    assert!(!rust.is_empty(), "case {name} reports nothing");
    rust
}
/// A case that is not recorded (a real board): Rust against Lean itself when it is built. Returns the Rust report and whether Lean ran.
fn differ_live(name: &str, ir_text: &str) -> (String, bool) {
    let rust = ir::report_all(&ir::parse(ir_text));
    let Some(exe) = lean_exe() else { eprintln!("formal: {name}: the Lean program is not built, Rust only"); return (rust, false) };
    let p = tmp(&format!("{name}.ir"));
    std::fs::write(&p, ir_text).unwrap();
    let live = lean_report(&exe, &p);
    assert!(rust == live, "case {name}: Rust differs from Lean at {}", first_diff(&rust, &live));
    (rust, true)
}
fn line<'a>(report: &'a str, prefix: &str) -> &'a str { report.lines().find(|l| l.starts_with(prefix)).unwrap_or_else(|| panic!("no line {prefix:?} in\n{report}")) }

// Small deterministic generator (no dependency, the same cases on every machine)
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); self.0 >> 33 }
    fn range(&mut self, lo: Z, hi: Z) -> Z { lo + (self.next() % ((hi - lo + 1) as u64)) as Z }
    fn us(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
    fn pt(&mut self, r: Z) -> Pt { pt(self.range(-r, r), self.range(-r, r)) }
    fn rect(&mut self, r: Z) -> Rect { let (a, b) = (self.pt(r), self.pt(r)); Rect::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)) }
    fn iv(&mut self, r: Z) -> I { let (a, b) = (self.range(-r, r), self.range(-r, r)); I::new(a.min(b), a.max(b)) }
}

fn rect_poly(r: Rect) -> Vec<Pt> { vec![pt(r.x0, r.y0), pt(r.x1, r.y0), pt(r.x1, r.y1), pt(r.x0, r.y1)] }
/// A rectangle with a rectangular hole, as KiCad writes a fill with a hole: one outline that walks in along a bridge and back.
fn ring_poly(o: Rect, h: Rect) -> Vec<Pt> {
    vec![pt(o.x0, o.y0), pt(o.x1, o.y0), pt(o.x1, o.y1), pt(o.x0, o.y1), pt(o.x0, o.y0), pt(h.x0, h.y0), pt(h.x0, h.y1), pt(h.x1, h.y1), pt(h.x1, h.y0), pt(h.x0, h.y0)]
}

// Units ---------------------------------------------------------------------------------------------------------------------------

#[test] fn millimetres_read_exactly() {
    assert_eq!(extract::nm("12.5"), Some(12_500_000)); assert_eq!(extract::nm("-0.000001"), Some(-1)); assert_eq!(extract::nm("110.843518"), Some(110_843_518));
    assert_eq!(extract::nm("7"), Some(7_000_000)); assert_eq!(extract::nm(".5"), Some(500_000)); assert_eq!(extract::nm("1.2345678"), Some(1_234_567));
    assert_eq!(extract::nm(""), None); assert_eq!(extract::nm("1e3"), None); assert_eq!(extract::nm("a"), None);
    assert_eq!(extract::mm(-1_500_000), "-1.500"); assert_eq!(extract::mm(64_000_000), "64.000");
}

#[test] fn interval_ops_enclose_every_point() {
    // eval_mem_interval, by brute force on small boxes: every exact value lies in the computed interval
    let mut g = Rng(7);
    for _ in 0..300 {
        let (a, b) = (g.iv(9), g.iv(9));
        for x in a.lo..=a.hi { for y in b.lo..=b.hi {
            assert!(a.add(b).has(x + y) && a.sub(b).has(x - y) && a.mul(b).has(x * y) && a.neg().has(-x) && a.scale(y).has(y * x));
            if let Some(d) = a.div(b) { assert!(d.has(x.div_euclid(y)), "{a:?}/{b:?} at {x}/{y}") }
        } }
        assert_eq!(a.div(b).is_some(), b.lo > 0);
    }
    let e = Expr::Div(Box::new(Expr::Mul(Box::new(Expr::Var(0)), Box::new(Expr::Var(1)))), Box::new(Expr::Add(Box::new(Expr::Var(1)), Box::new(Expr::Const(3)))));
    let env = |i: usize| if i == 0 { I::new(-4, 6) } else { I::new(1, 5) };
    let r = e.ieval(&env).unwrap();
    for x in -4..=6 { for y in 1..=5 { assert!(r.has(e.eval(&|i| if i == 0 { x } else { y }))) } }
}

#[test] fn isqrt_is_the_floor_root() {
    for n in 0..5000 as Z { let s = isqrt(n).unwrap(); assert!(s * s <= n && n < (s + 1) * (s + 1)) }
    assert_eq!(isqrt(-1), None); assert_eq!(isqrt(1_000_000_000_000_000_000_000), Some(31_622_776_601));
}

#[test] fn capsule_test_is_sound_against_brute_force() {
    // capsuleClearsRect_sound: a pass means no lattice point of the rectangle is in the capsule
    let mut g = Rng(11);
    let (mut pass, mut fail) = (0, 0);
    for _ in 0..4000 {
        let (a, b, r, m) = (g.pt(12), g.pt(12), g.range(0, 4), g.rect(12));
        let hit = (m.x0..=m.x1).any(|x| (m.y0..=m.y1).any(|y| super::geom::in_capsule(a, b, r, pt(x, y))));
        if super::geom::capsule_clears_rect(a, b, r, &m) { pass += 1; assert!(!hit, "{a:?} {b:?} r={r} {m:?}") } else { fail += 1 }
    }
    assert!(pass > 500 && fail > 500, "{pass} {fail}");
}

#[test] fn box_lemma_holds_against_brute_force() {
    // insideEO_const_on_box: when no edge touches the box, every lattice point of it has the corner's parity
    let mut g = Rng(13);
    let (mut covers, mut clears) = (0, 0);
    for _ in 0..6000 {
        let n = 3 + g.us(5);
        let poly: Vec<Pt> = (0..n).map(|_| g.pt(10)).collect();
        let m = { let c = g.pt(9); Rect::new(c.x, c.y, c.x + g.range(0, 3), c.y + g.range(0, 3)) };
        let all = |want: bool| (m.x0..=m.x1).all(|x| (m.y0..=m.y1).all(|y| super::polygon::inside_eo(&poly, pt(x, y)) == want));
        if super::polygon::poly_covers_rect(&poly, &m) { covers += 1; assert!(all(true), "{poly:?} {m:?}") }
        if super::polygon::poly_clears_rect(&poly, &m) { clears += 1; assert!(all(false), "{poly:?} {m:?}") }
    }
    assert!(covers > 20 && clears > 500, "{covers} {clears}");
}

#[test] fn components_match_a_flood_fill() {
    let mut g = Rng(17);
    for _ in 0..300 {
        let n = 1 + g.us(12);
        let es: Vec<(usize, usize)> = (0..g.us(14)).map(|_| (g.us(n), g.us(n))).collect();
        let l = super::graph::components(n, &es).unwrap();
        for s in 0..n {
            let mut seen = vec![false; n]; seen[s] = true; let mut st = vec![s];
            while let Some(x) = st.pop() { for &(u, v) in &es { for (p, q) in [(u, v), (v, u)] { if p == x && !seen[q] { seen[q] = true; st.push(q) } } } }
            for t in 0..n { assert_eq!(l[s] == l[t], seen[t]) }
        }
    }
}

#[test] fn ir_text_round_trips() {
    let m = corner_model();
    let text = ir::write(&m);
    assert_eq!(ir::parse(&text), m);
    assert!(ir::parse("track 1 2 3\nvia x\n# c\n\nbox3 1 0 0 0 1 1 1").errors == vec!["bad record: track (3 fields)".to_string(), "non-integer field in: via".to_string()]);
}

// Written corner cases --------------------------------------------------------------------------------------------------------------

fn track(id: usize, net: usize, layer: usize, a: (Z, Z), b: (Z, Z), w: Z) -> Track { Track { id, net, layer, a: pt(a.0, a.1), b: pt(b.0, b.1), w } }

/// Every checker at its edges: the last nanometre before a failure and the first after it.
fn corner_model() -> Model {
    let mut m = Model::default();
    let b = &mut m.board;
    // moat 1 is x 1000..2000, y 0..1000 on layers 0..1
    b.tracks.push(track(1, 1, 0, (0, 500), (899, 500), 200));      // ends 101 short: half width 100, clear by 1
    b.tracks.push(track(2, 1, 0, (0, 600), (900, 600), 200));      // its cap touches x = 1000: copper on the boundary
    b.tracks.push(track(3, 1, 1, (500, -900), (2500, 1100), 100)); // a diagonal through the moat
    b.tracks.push(track(4, 1, 0, (0, 1200), (3000, 1200), 398));   // parallel above, half width 199: clear by 1
    b.tracks.push(track(5, 1, 0, (0, -200), (3000, -200), 400));   // parallel below, half width 200: touches y = 0
    b.tracks.push(track(6, 1, 2, (1500, 500), (1600, 500), 100));  // inside, but on a layer the moat does not cover
    b.tracks.push(track(7, 1, 0, (2300, 1300), (2600, 1000), 100)); // a diagonal past the corner: only the side test clears it
    b.vias.push(Via { id: 1, net: 1, c: pt(2200, 500), dia: 398, l0: 0, l1: 3 });  // clear by 1
    b.vias.push(Via { id: 2, net: 1, c: pt(2200, 700), dia: 400, l0: 0, l1: 3 });  // touches
    b.vias.push(Via { id: 3, net: 1, c: pt(1500, 500), dia: 100, l0: 2, l1: 3 });  // inside, layers below the moat's
    b.pads.push(Pad { id: 1, net: 2, l0: 0, l1: 0, r: Rect::new(900, 100, 999, 200) });   // clear by 1
    b.pads.push(Pad { id: 2, net: 2, l0: 0, l1: 0, r: Rect::new(900, 300, 1000, 400) });  // shares the edge
    b.fills.push(Fill { id: 1, net: 3, layer: 0, poly: ring_poly(Rect::new(-5000, -5000, 8000, 8000), Rect::new(999, -1, 2001, 1001)) }); // the moat sits in its hole
    b.fills.push(Fill { id: 2, net: 3, layer: 1, poly: rect_poly(Rect::new(-5000, -5000, 8000, 8000)) }); // a plane right over the moat
    b.fills.push(Fill { id: 3, net: 3, layer: 0, poly: vec![pt(1500, -3000), pt(1600, 500), pt(1400, 500)] }); // a spike into it
    m.specs.push(Spec::Moat(Moat { id: 1, r: Rect::new(1000, 0, 2000, 1000), l0: 0, l1: 1 }));
    m.specs.push(Spec::Moat(Moat { id: 2, r: Rect::new(20000, 20000, 21000, 21000), l0: 0, l1: 2 }));
    // return path: net 4 on layer 0 over net 3 on layer 1 (fill 2 is the plane -5000..8000)
    b.tracks.push(track(10, 4, 0, (-4000, 4000), (7000, 4000), 200));   // well inside
    b.tracks.push(track(11, 4, 0, (7000, 4500), (7900, 4500), 200));    // box reaches x = 8000: on the plane's edge
    b.tracks.push(track(12, 4, 0, (7000, 4800), (7899, 4800), 200));    // one short of it
    b.tracks.push(track(13, 4, 0, (6000, 6000), (9000, 6000), 200));    // runs off the plane
    m.specs.push(Spec::Ret(ReturnSpec { id: 3, net: 4, layer: 0, ref_net: 3, ref_layer: 1 }));
    m.specs.push(Spec::Ret(ReturnSpec { id: 4, net: 4, layer: 0, ref_net: 3, ref_layer: 0 })); // the ring: its bridge and hole
    m.specs.push(Spec::Ret(ReturnSpec { id: 5, net: 4, layer: 0, ref_net: 9, ref_layer: 1 })); // no such plane
    // stitching: net 5 vias need a net 3 via within 1000
    b.vias.push(Via { id: 10, net: 5, c: pt(0, 0), dia: 300, l0: 0, l1: 3 });
    b.vias.push(Via { id: 11, net: 3, c: pt(600, 800), dia: 300, l0: 0, l1: 3 });      // exactly 1000 away
    b.vias.push(Via { id: 12, net: 5, c: pt(-3000, 0), dia: 300, l0: 0, l1: 3 });
    b.vias.push(Via { id: 13, net: 3, c: pt(-3600, 801), dia: 300, l0: 0, l1: 3 });    // 1 too far
    m.specs.push(Spec::Stitch(StitchSpec { id: 6, net: 5, ref_net: 3, dmax: 1000 }));
    m.specs.push(Spec::Stitch(StitchSpec { id: 7, net: 5, ref_net: 3, dmax: 1001 }));
    // hot loop: a 300 x 200 rectangle, twice its area is 120000
    let lp = |id: usize, amax2: Z, l1: usize, keep: Rect| Spec::Loop(LoopSpec { id, poly: vec![pt(0, 0), pt(300, 0), pt(300, 200), pt(0, 200)], amax2, net: 4, l0: 0, l1, sens: 5, keep });
    m.specs.push(lp(8, 120000, 0, Rect::new(151, -1000, 2000, 1000)));
    m.specs.push(lp(9, 119999, 0, Rect::new(150, -1000, 2000, 1000)));
    m.specs.push(Spec::Loop(LoopSpec { id: 10, poly: vec![pt(0, 200), pt(300, 200), pt(300, 0), pt(0, 0)], amax2: 120000, net: 1, l0: 0, l1: 1, sens: 2, keep: Rect::new(0, 0, 1, 1) }));
    // envelopes: touching faces are fine, a shared interior is not
    m.boxes.push(Box3 { id: 1, x0: 0, y0: 0, z0: 0, x1: 10, y1: 10, z1: 10 });
    m.boxes.push(Box3 { id: 2, x0: 10, y0: 0, z0: 0, x1: 20, y1: 10, z1: 10 });
    m.boxes.push(Box3 { id: 3, x0: 5, y0: 5, z0: 10, x1: 15, y1: 15, z1: 30 });
    m.boxes.push(Box3 { id: 4, x0: 14, y0: 9, z0: 9, x1: 16, y1: 11, z1: 11 });
    m.boxes.push(Box3 { id: 5, x0: 0, y0: 0, z0: -20, x1: 10, y1: 10, z1: -16 });
    m.specs.push(Spec::Keepout3d(11));
    // creepage round a slot x 4000..6000, y 0..20000 between (0, 5000) and (10000, 5000): H = 10000, V = 10000
    let cr = |id: usize, req: Z, a: Pt, b: Pt, slot: Rect| Spec::Creep(CreepSpec { id, a, b, slot, req });
    let slot = Rect::new(4000, 0, 6000, 20000);
    m.specs.push(cr(12, 14137, pt(0, 5000), pt(10000, 5000), slot));
    m.specs.push(cr(13, 14138, pt(0, 5000), pt(10000, 5000), slot));
    m.specs.push(cr(14, 10000, pt(0, 5000), pt(10000, 25000), slot));   // b is past the slot's end: no detour forced
    m.specs.push(cr(15, 10000, pt(4000, 1), pt(6000, 1), slot));         // at the slot's very edge
    m.specs.push(cr(16, 2001, pt(4000, 0), pt(6000, 0), slot));          // on the end line: the slot is not between
    m.specs.push(cr(17, 0, pt(5, 5), pt(5, 5), Rect::new(0, 0, 0, 0)));
    // the same pair on a board 1600 thick: on opposite faces the thickness is added, on one face going over an edge gains nothing
    let c3 = |id: usize, req: Z, t: Z, opposite: bool| Spec::Creep3(Creep3Spec { base: CreepSpec { id, a: pt(0, 5000), b: pt(10000, 5000), slot, req }, t, opposite });
    m.specs.push(c3(120, 15737, 1600, true)); m.specs.push(c3(121, 15738, 1600, true));
    m.specs.push(c3(122, 14137, 1600, false)); m.specs.push(c3(123, 14138, 1600, false));
    m.specs.push(c3(124, 0, -1, true));        // a board of negative thickness proves nothing
    // power: two branches of 1000 into a 800 + 900 pair, a 100 cross link
    let es = vec![(0, 1, 1000), (0, 2, 1000), (1, 3, 800), (2, 3, 900), (1, 2, 100)];
    for (id, req) in [(18, 1700), (19, 1701), (20, 0)] { m.specs.push(Spec::Pdn(PdnSpec { id, n: 4, edges: es.clone(), src: 0, dst: 3, req })) }
    m.specs.push(Spec::Pdn(PdnSpec { id: 21, n: 4, edges: vec![(0, 1, 500), (2, 3, 500)], src: 0, dst: 3, req: 1 }));        // not joined
    m.specs.push(Spec::Pdn(PdnSpec { id: 22, n: 3, edges: vec![(0, 1, 300), (0, 1, 300), (0, 1, 300), (1, 2, 5000)], src: 0, dst: 2, req: 900 })); // three vias in parallel
    m.specs.push(Spec::Pdn(PdnSpec { id: 23, n: 2, edges: vec![(0, 1, 10)], src: 0, dst: 0, req: 5 }));                      // source is the load
    m.specs.push(Spec::Pdn(PdnSpec { id: 24, n: 2, edges: vec![(0, 5, 10), (1, 0, 7)], src: 1, dst: 0, req: 7 }));           // an element to a node that is not there
    // decoupling: source 0, cap 2, pin 3
    let de = vec![(0, 1, 1000), (1, 2, 500), (1, 3, 2000), (2, 3, 700)];
    let dc = |id: usize, edges: &[(usize, usize, Z)], max_dist: Z, slack: Z| Spec::Decap(DecapSpec { id, n: 5, edges: edges.to_vec(), src: 0, cap: 2, pin: 3, max_dist, slack });
    m.specs.push(dc(25, &de, 700, 0));
    m.specs.push(dc(26, &de, 699, 0));
    m.specs.push(dc(27, &[(0, 3, 1000), (3, 2, 400)], 400, 799));   // the cap hangs on a stub past the pin: 1400 + 400 against 1000
    m.specs.push(dc(28, &[(0, 3, 1000), (3, 2, 400)], 400, 800));
    m.specs.push(dc(29, &[(0, 1, 5), (2, 3, 5)], 100, 100));         // not joined
    m.specs.push(dc(30, &[(0, 2, 5), (2, 3, -5)], 100, 100));        // a negative length: no feasible potential
    // impedance: 150 µm → 60 Ω, 200 µm → 50 Ω, 300 µm → 42 Ω; tracks of net 6 are 200 and 180 µm wide, on layer 3 (out of the moats)
    b.tracks.push(track(20, 6, 3, (0, 9000), (500, 9000), 200000));
    b.tracks.push(track(21, 6, 3, (0, 9500), (500, 9500), 180000));
    let tbl = vec![(150000, 60000), (200000, 50000), (300000, 42000)];
    let im = |id: usize, table: &[(Z, Z)], etch: Z, lo: Z, hi: Z| Spec::Imp(ImpSpec { id, net: 6, layer: 3, table: table.to_vec(), etch, target: I::new(lo, hi) });
    m.specs.push(im(31, &tbl, 20000, 45000, 58000));
    m.specs.push(im(32, &tbl, 20000, 48400, 54000));
    m.specs.push(im(33, &tbl, 20000, 48401, 58000));
    m.specs.push(im(34, &tbl, 31000, 0, 99000));       // the etch takes a track off the table
    m.specs.push(im(35, &tbl[..1], 0, 0, 99000));      // a table of one knot interpolates nothing
    m.specs.push(im(36, &[(300000, 42000), (150000, 60000)], 0, 0, 99000)); // a table the wrong way round
    // skew: net 7 is 3000 + 4000 (a 3-4-5 corner), net 8 is a 5000 diagonal and a stub of 1999 and a bit; a length is enclosed within
    // a nanometre a segment, so the difference is in -1..3 and the skew in -7..21
    b.tracks.push(track(30, 7, 3, (0, 0), (3000, 0), 100)); b.tracks.push(track(31, 7, 3, (3000, 0), (3000, 4000), 100));
    b.tracks.push(track(32, 8, 3, (0, 0), (3000, 4000), 100)); b.tracks.push(track(33, 8, 3, (0, 0), (1999, 1), 100));
    m.specs.push(Spec::Skew(SkewSpec { id: 37, net_p: 7, net_n: 8, tpd: I::new(6, 7), budget: 21 }));
    m.specs.push(Spec::Skew(SkewSpec { id: 38, net_p: 7, net_n: 8, tpd: I::new(6, 7), budget: 20 }));
    m.specs.push(Spec::Skew(SkewSpec { id: 39, net_p: 7, net_n: 99, tpd: I::new(6, 7), budget: 1 }));
    // tolerance chain: enclosure 30.0..30.2, minus board 1.5..1.7, minus connector 27.9..28.1
    let st = |id: usize, lo: Z, hi: Z| Spec::Stack(StackSpec { id, links: vec![(1, I::new(30000, 30200)), (-1, I::new(1500, 1700)), (-1, I::new(27900, 28100))], gap: I::new(lo, hi) });
    m.specs.push(st(40, 200, 800)); m.specs.push(st(41, 201, 800)); m.specs.push(st(42, 200, 799));
    m.specs.push(Spec::Stack(StackSpec { id: 43, links: vec![], gap: I::new(0, 0) }));
    // divider: 3.0..3.6 V into 10k / 10k at 1 %, ADC 0..3.3 V and tighter
    let dv = |id: usize, vin: I, adc: I| Spec::Divider(DividerSpec { id, vin, r1: I::new(9900, 10100), r2: I::new(9900, 10100), adc });
    m.specs.push(dv(44, I::new(3000000, 3600000), I::new(0, 3300000)));
    m.specs.push(dv(45, I::new(3000000, 3600000), I::new(1485000, 1818000)));
    m.specs.push(dv(46, I::new(3000000, 3600000), I::new(1485001, 1818000)));
    m.specs.push(dv(47, I::new(3000000, 3600000), I::new(1485000, 1817999)));
    m.specs.push(dv(48, I::new(0, 0), I::new(0, 0)));
    m.specs.push(Spec::Divider(DividerSpec { id: 49, vin: I::new(1, 2), r1: I::new(0, 5), r2: I::new(1, 5), adc: I::new(0, 9) })); // a resistor that may be zero
    // LDO: 5.5 V in, 3.2 V out, 150 mA, 62 K/W, 85 °C ambient → 85 + 21.39 K
    let th = |id: usize, tj: Z| Spec::Thermal(ThermalSpec { id, ta: I::new(300000, 358150), vin: I::new(4500, 5500), vout: I::new(3200, 3400), iload: I::new(0, 150), theta: I::new(50000, 62000), tj_max: tj });
    m.specs.push(th(50, 379540)); m.specs.push(th(51, 379539));
    for (i, w) in [0, 99999, 100000, 126999, 127000, 254000, 10160000, 99999999, -5].into_iter().enumerate() { m.specs.push(Spec::Amp(52 + i, w)) }
    for (i, x) in [0, 1, 2, 3, 4, 15, 16, 17, -1, 999999999999, 1000000000000, 1000000000001, 170141183460469231731687303715884105].into_iter().enumerate() { m.specs.push(Spec::Isqrt(70 + i, x)) }
    for (i, (op, a, c)) in [(0, I::new(-3, 5), I::new(-7, 2)), (1, I::new(-3, 5), I::new(-7, 2)), (2, I::new(-3, 5), I::new(-7, 2)), (3, I::new(-7, 9), I::new(2, 5)), (3, I::new(-7, 9), I::new(0, 5)), (3, I::new(-7, -1), I::new(3, 3)), (3, I::new(7, 9), I::new(-2, -1)), (2, I::new(5, -3), I::new(2, 1)), (9, I::new(-9, -8), I::new(1, 1))].into_iter().enumerate() { m.specs.push(Spec::Ival(90 + i, op, a, c)) }
    // schematics
    let (s0, s1, s2, s3, s4, s5) = corner_sheets();
    m.sheets = vec![(0, s0), (1, s1), (2, s2), (3, s3), (4, s4), (5, s5)];
    for (id, (a, c)) in [(0, 0), (0, 1), (1, 0), (0, 2), (0, 3), (0, 4), (0, 9), (9, 9)].into_iter().enumerate() { m.specs.push(Spec::Refine(100 + id, a, c)) }
    for k in [0, 1, 5, 9] { m.specs.push(Spec::SchGeom(110 + k, k)) }
    m
}

/// A divider (R1 pins 1,2; R2 pins 1,2; a diode D1) drawn once, redrawn elsewhere, and redrawn wrong three ways.
fn corner_sheets() -> (Sheet, Sheet, Sheet, Sheet, Sheet, Sheet) {
    let g = 100;
    let pin = |node, sym, pin, x: Z, y: Z| SPin { node, sym, pin, etype: 1, pos: pt(x * g, y * g) };
    let wire = |id, node, a: (Z, Z), b: (Z, Z)| Wire { id, node, a: pt(a.0 * g, a.1 * g), b: pt(b.0 * g, b.1 * g) };
    let label = |id, node, name, x: Z, y: Z| SLabel { id, node, name, pos: pt(x * g, y * g) };
    // VIN -R1- MID -R2- GND, D1 anode on MID, cathode on VIN
    let s0 = Sheet { n: 12, grid: g, wires: vec![wire(0, 0, (0, 0), (2, 0)), wire(1, 1, (4, 0), (6, 0)), wire(2, 2, (5, 0), (5, 3)), wire(3, 3, (8, 0), (9, 0)), wire(4, 4, (0, 0), (0, 3))],
        pins: vec![pin(5, 1, 1, 2, 0), pin(6, 1, 2, 4, 0), pin(7, 2, 1, 6, 0), pin(8, 2, 2, 8, 0), pin(9, 3, 1, 5, 3), pin(10, 3, 2, 0, 3)],
        labels: vec![label(0, 11, 7, 1, 0), label(1, 12, 8, 9, 0)], juncs: vec![pt(5 * g, 0)],
        boxes: vec![(1, Rect::new(2 * g, -50, 4 * g, 50)), (2, Rect::new(6 * g, -50, 8 * g, 50))],
        powers: vec![PowerSym { id: 1, kind: 0, pin: pt(9 * g, 0), body: pt(9 * g, 1) }, PowerSym { id: 2, kind: 1, pin: pt(0, 0), body: pt(0, -1) }] };
    let s0 = Sheet { n: 13, ..s0 };
    // the same circuit moved by (10, 20) grid steps, drawn in another order with other node numbers and a wire cut in two
    let mv = |p: Pt| pt(p.x + 10 * g, p.y + 20 * g);
    let mut s1 = s0.clone();
    for w in s1.wires.iter_mut() { w.a = mv(w.a); w.b = mv(w.b); w.node += 20 }
    for p in s1.pins.iter_mut() { p.pos = mv(p.pos); p.node += 20 }
    for l in s1.labels.iter_mut() { l.pos = mv(l.pos); l.node += 20 }
    s1.juncs = s1.juncs.iter().map(|j| mv(*j)).collect();
    for b in s1.boxes.iter_mut() { b.1 = Rect::new(b.1.x0 + 10 * g, b.1.y0 + 20 * g, b.1.x1 + 10 * g, b.1.y1 + 20 * g) }
    for p in s1.powers.iter_mut() { p.pin = mv(p.pin); p.body = mv(p.body) }
    let w0 = s1.wires.remove(0);
    s1.wires.push(Wire { id: 10, node: 40, a: w0.a, b: pt(w0.a.x + g, w0.a.y) }); s1.wires.push(Wire { id: 11, node: 41, a: pt(w0.a.x + g, w0.a.y), b: w0.b });
    s1.pins.reverse(); s1.n = 42;
    // wrong: the diode turned round (its pins swap places)
    let mut s2 = s0.clone(); let (a, c) = (s2.pins[4].pos, s2.pins[5].pos); s2.pins[4].pos = c; s2.pins[5].pos = a;
    // wrong: the junction dot dropped where a wire end sits mid-wire is still joined (an end on a wire), so drop the wire itself
    let mut s3 = s0.clone(); s3.wires.remove(2);
    // wrong: a net renamed, and a pin's electrical type changed
    let mut s4 = s0.clone(); s4.labels[1].name = 9;
    // a drawing with every geometry fault: a diagonal, off-grid ends, overlapping boxes, a four-way dot, a power symbol upside down
    let s5 = Sheet { n: 9, grid: g, wires: vec![wire(0, 0, (0, 0), (2, 1)), Wire { id: 1, node: 1, a: pt(50, 0), b: pt(250, 0) }, wire(2, 2, (10, 8), (10, 12)), wire(3, 3, (8, 10), (12, 10)), wire(4, 4, (20, 10), (21, 10)), wire(5, 5, (20, 10), (19, 10)), wire(6, 6, (20, 10), (20, 11)), wire(7, 7, (20, 10), (20, 9))],
        pins: vec![SPin { node: 8, sym: 1, pin: 1, etype: 1, pos: pt(7, 0) }], labels: vec![SLabel { id: 3, node: 9, name: 1, pos: pt(0, 33) }], juncs: vec![pt(10 * g, 10 * g), pt(-5, -5)],
        boxes: vec![(1, Rect::new(0, 0, 100, 100)), (2, Rect::new(100, 100, 200, 200)), (3, Rect::new(101, 0, 200, 99)), (4, Rect::new(150, 50, 160, 60))],
        powers: vec![PowerSym { id: 1, kind: 0, pin: pt(0, 0), body: pt(0, -1) }, PowerSym { id: 2, kind: 1, pin: pt(0, 0), body: pt(0, 1) }, PowerSym { id: 3, kind: 0, pin: pt(0, 0), body: pt(0, 0) }] };
    (s0, s1, s2, s3, s4, s5)
}

#[test] fn corners_agree_with_lean_and_mean_what_they_should() {
    let r = differ("corners", &ir::write(&corner_model()));
    // the last nanometre: tracks 2, 3, 5, via 2, pad 2, the plane (fill 2) and the spike (fill 3) are in the moat, nothing else is
    assert_eq!(line(&r, "moat 1 "), "moat 1 FAIL 0:2 0:3 0:5 1:2 2:2 3:2 3:3");
    assert_eq!(line(&r, "moat 2 "), "moat 2 PASS");
    assert_eq!(line(&r, "return 3 "), "return 3 FAIL 11 13");
    assert_eq!(line(&r, "return 5 "), "return 5 FAIL 10 11 12 13");
    assert_eq!(line(&r, "stitch 6 "), "stitch 6 FAIL 12");
    assert_eq!(line(&r, "stitch 7 "), "stitch 7 PASS");
    assert_eq!(line(&r, "loop 8 "), "loop 8 PASS area2=120000");
    assert!(line(&r, "loop 9 ").starts_with("loop 9 FAIL area2=120000 0:9 3:10"));
    assert_eq!(line(&r, "keepout3d 11 "), "keepout3d 11 FAIL 2:4 3:4");
    assert_eq!(line(&r, "creep 12 "), "creep 12 PASS bound=14137");
    assert_eq!(line(&r, "creep 13 "), "creep 13 FAIL bound=14137");
    assert_eq!(line(&r, "creep3 120 "), "creep3 120 PASS bound=15737"); assert_eq!(line(&r, "creep3 121 "), "creep3 121 FAIL bound=15737");
    assert_eq!(line(&r, "creep3 122 "), "creep3 122 PASS bound=14137"); assert_eq!(line(&r, "creep3 123 "), "creep3 123 FAIL bound=14137");
    assert!(line(&r, "creep3 124 ").starts_with("creep3 124 FAIL"));
    assert_eq!(line(&r, "pdn 18 "), "pdn 18 PASS value=1700 cut=1700 cert=flow");
    assert_eq!(line(&r, "pdn 19 "), "pdn 19 FAIL value=1700 cut=1700 cert=cut");
    assert_eq!(line(&r, "pdn 21 "), "pdn 21 FAIL value=0 cut=0 cert=cut");
    assert_eq!(line(&r, "pdn 22 "), "pdn 22 PASS value=900 cut=900 cert=flow");
    assert_eq!(line(&r, "decap 25 "), "decap 25 PASS d=700 sc=1500 sp=2200");
    assert_eq!(line(&r, "decap 26 "), "decap 26 FAIL d=700 sc=1500 sp=2200");
    assert_eq!(line(&r, "decap 27 "), "decap 27 FAIL d=400 sc=1400 sp=1000");
    assert_eq!(line(&r, "decap 28 "), "decap 28 PASS d=400 sc=1400 sp=1000");
    assert_eq!(line(&r, "decap 29 "), "decap 29 FAIL unreachable");
    assert_eq!(line(&r, "imp 31 "), "imp 31 PASS"); assert_eq!(line(&r, "imp 33 "), "imp 33 FAIL 20"); assert_eq!(line(&r, "imp 34 "), "imp 34 FAIL 21"); assert_eq!(line(&r, "imp 35 "), "imp 35 FAIL 20 21");
    assert_eq!(line(&r, "skew 37 "), "skew 37 PASS lo=-7 hi=21"); assert_eq!(line(&r, "skew 38 "), "skew 38 FAIL lo=-7 hi=21");
    assert_eq!(line(&r, "stack 40 "), "stack 40 PASS lo=200 hi=800"); assert_eq!(line(&r, "stack 41 "), "stack 41 FAIL lo=200 hi=800");
    assert_eq!(line(&r, "divider 45 "), "divider 45 PASS"); assert_eq!(line(&r, "divider 46 "), "divider 46 FAIL"); assert_eq!(line(&r, "divider 47 "), "divider 47 FAIL");
    assert_eq!(line(&r, "thermal 50 "), "thermal 50 PASS tj6=379540000000"); assert_eq!(line(&r, "thermal 51 "), "thermal 51 FAIL tj6=379540000000");
    // the redraw is the same netlist; a turned diode, a dropped wire, a renamed net are not
    assert_eq!(line(&r, "refine 100 "), "refine 100 PASS"); assert_eq!(line(&r, "refine 101 "), "refine 101 PASS"); assert_eq!(line(&r, "refine 102 "), "refine 102 PASS");
    assert_eq!(line(&r, "refine 103 "), "refine 103 FAIL"); assert_eq!(line(&r, "refine 104 "), "refine 104 FAIL"); assert_eq!(line(&r, "refine 105 "), "refine 105 FAIL");
    assert_eq!(line(&r, "schgeom 110 "), "schgeom 110 PASS"); assert_eq!(line(&r, "schgeom 111 "), "schgeom 111 PASS");
    assert_eq!(line(&r, "schgeom 115 "), "schgeom 115 FAIL 0:0:0 1:1:0 2:1:1 3:3:0 4:1:2 4:3:4 5:1000:1000 6:4:0 6:5:0 6:6:0 6:7:0 7:1:0 7:2:0 7:3:0");
}

#[test] fn malformed_input_agrees_with_lean() {
    let r = differ("malformed", "track 1 2 3\nvia a b c\nmoat 1 0 0 0 0 5\n  moat  2 0 3 -5 -5 5 5  \n#moat 3 0 0 0 0 0 0\nnonsense\npdn 1 2 0 1 5 0 1\nfill 1 1 0 3\nfill 2 1 0\nmoat 4 0 0 0 0 0 0\nloop 1 5 0 0 0 0 0 0 0\nival 1 3 1 2 0 0\nisqrt 1 -0\namp 2 +5\nstack 3 0 0 1 2\nrefine 1 7 8\nschgeom 2 7\nkeepout3d 5\nmoat 5 0 9 1 1 0 0\n");
    assert_eq!(r.lines().filter(|l| l.starts_with("error ")).count(), 6, "{r}");
}

// Generated cases --------------------------------------------------------------------------------------------------------------------

fn fuzz_board(g: &mut Rng) -> Model {
    let mut m = Model::default();
    let r = 14;
    for i in 0..g.us(7) { m.board.tracks.push(Track { id: i, net: g.us(3), layer: g.us(3), a: g.pt(r), b: g.pt(r), w: g.range(-1, 6) }) }
    for i in 0..g.us(5) { let l0 = g.us(3); m.board.vias.push(Via { id: i, net: g.us(3), c: g.pt(r), dia: g.range(0, 7), l0, l1: l0 + g.us(3) }) }
    for i in 0..g.us(4) { let l0 = g.us(3); m.board.pads.push(Pad { id: i, net: g.us(3), l0, l1: l0 + g.us(2), r: g.rect(r) }) }
    for i in 0..g.us(4) {
        let poly = match g.us(4) { 0 => rect_poly(g.rect(r)), 1 => { let o = g.rect(r); ring_poly(o, Rect::new(o.x0 + 1, o.y0 + 1, o.x1 - 1, o.y1 - 1)) } _ => (0..g.us(7)).map(|_| g.pt(r)).collect() };
        m.board.fills.push(Fill { id: i, net: g.us(3), layer: g.us(3), poly });
    }
    for i in 0..g.us(5) { let (a, b) = (g.pt(8), g.pt(8)); m.boxes.push(Box3 { id: i, x0: a.x.min(b.x), y0: a.y.min(b.y), z0: g.range(-3, 0), x1: a.x.max(b.x), y1: a.y.max(b.y), z1: g.range(0, 4) }) }
    for id in 0..6 {
        m.specs.push(match g.us(6) {
            0 | 1 => { let l0 = g.us(3); Spec::Moat(Moat { id, r: g.rect(r), l0, l1: l0 + g.us(3) }) }
            2 => Spec::Ret(ReturnSpec { id, net: g.us(3), layer: g.us(3), ref_net: g.us(3), ref_layer: g.us(3) }),
            3 => Spec::Stitch(StitchSpec { id, net: g.us(3), ref_net: g.us(3), dmax: g.range(-1, 12) }),
            4 => Spec::Loop(LoopSpec { id, poly: (0..g.us(6)).map(|_| g.pt(r)).collect(), amax2: g.range(-5, 300), net: g.us(3), l0: g.us(3), l1: g.us(3), sens: g.us(3), keep: g.rect(r) }),
            _ => Spec::Keepout3d(id),
        });
    }
    m
}
fn fuzz_text(seed: u64, n: usize, make: fn(&mut Rng) -> Model) -> String {
    // many small models in one file: the records of each are checked together, so each model is its own file section
    let mut g = Rng(seed);
    let mut out = vec![];
    for _ in 0..n { out.push(make(&mut g)) }
    out.iter().map(ir::write).collect::<Vec<_>>().join("")
}

#[test] fn generated_boards_agree_with_lean() {
    // each generated board is a case of its own (the records of a file are one board)
    let mut g = Rng(101);
    let mut fails = 0;
    for i in 0..60 { let r = differ(&format!("board{i:02}"), &ir::write(&fuzz_board(&mut g))); fails += r.matches("FAIL").count() }
    assert!(fails > 40, "the generator makes too few failures to be a test: {fails}");
}

fn fuzz_numbers(g: &mut Rng) -> Model {
    let mut m = Model::default();
    for i in 0..3 { m.board.tracks.push(Track { id: i, net: g.us(2), layer: 0, a: g.pt(4000), b: g.pt(4000), w: g.range(90000, 320000) }) }
    for id in 0..40 {
        m.specs.push(match g.us(12) {
            0 => Spec::Ival(id, g.range(0, 3), g.iv(40), g.iv(40)),
            1 => Spec::Ival(id, 3, g.iv(1000), { let lo = g.range(-2, 9); I::new(lo, lo + g.range(0, 9)) }),
            2 => Spec::Isqrt(id, if g.us(4) == 0 { let s = g.range(0, 1 << 40); s * s + g.range(-1, 1) } else { g.range(-3, 1 << 50) }),
            3 => Spec::Amp(id, g.range(0, 11000000)),
            4 => Spec::Stack(StackSpec { id, links: (0..g.us(5)).map(|_| (g.range(-3, 3), g.iv(50))).collect(), gap: g.iv(400) }),
            5 => Spec::Divider(DividerSpec { id, vin: { let lo = g.range(-1, 50); I::new(lo, lo + g.range(0, 20)) }, r1: { let lo = g.range(0, 20); I::new(lo, lo + g.range(0, 5)) }, r2: { let lo = g.range(0, 20); I::new(lo, lo + g.range(0, 5)) }, adc: { let lo = g.range(-1, 20); I::new(lo, lo + g.range(-1, 30)) } }),
            6 => Spec::Thermal(ThermalSpec { id, ta: g.iv(100), vin: g.iv(60), vout: g.iv(60), iload: g.iv(60), theta: g.iv(1000), tj_max: g.range(-50, 200) }),
            7 => Spec::Imp(ImpSpec { id, net: g.us(2), layer: 0, table: { let mut w = g.range(50000, 120000); (0..g.us(5)).map(|_| { w += g.range(-10000, 120000); (w, g.range(30000, 90000)) }).collect() }, etch: g.range(0, 30000), target: I::new(g.range(30000, 60000), g.range(50000, 95000)) }),
            8 => Spec::Skew(SkewSpec { id, net_p: g.us(3), net_n: g.us(3), tpd: { let lo = g.range(-1, 8); I::new(lo, lo + g.range(0, 2)) }, budget: g.range(0, 60000) }),
            9 => { let slot = g.rect(30); let base = CreepSpec { id, a: g.pt(40), b: g.pt(40), slot, req: g.range(0, 120) }; if g.us(2) == 0 { Spec::Creep(base) } else { Spec::Creep3(Creep3Spec { base, t: g.range(-2, 30), opposite: g.us(2) == 0 }) } }
            10 => { let n = 2 + g.us(5); Spec::Pdn(PdnSpec { id, n, edges: (0..g.us(9)).map(|_| (g.us(n), g.us(n + 1), g.range(0, 9))).collect(), src: g.us(n), dst: g.us(n), req: g.range(0, 14) }) }
            _ => { let n = 2 + g.us(5); Spec::Decap(DecapSpec { id, n, edges: (0..g.us(9)).map(|_| (g.us(n), g.us(n), g.range(0, 9))).collect(), src: g.us(n), cap: g.us(n), pin: g.us(n), max_dist: g.range(0, 12), slack: g.range(0, 6) }) }
        });
    }
    m
}
#[test] fn generated_numbers_graphs_and_budgets_agree_with_lean() {
    let mut g = Rng(202);
    let (mut pass, mut fail) = (0, 0);
    for i in 0..25 { let r = differ(&format!("numbers{i:02}"), &ir::write(&fuzz_numbers(&mut g))); pass += r.matches("PASS").count(); fail += r.matches("FAIL").count() }
    assert!(pass > 80 && fail > 80, "{pass} {fail}");
}

fn fuzz_sheets(g: &mut Rng) -> Model {
    let mut m = Model::default();
    let grid = 10;
    let gp = |g: &mut Rng| pt(g.range(0, 5) * grid, g.range(0, 5) * grid);
    let mut s = Sheet { grid, ..Default::default() };
    let mut node = 0;
    for id in 0..g.us(9) { let a = gp(g); let b = if g.us(5) == 0 { gp(g) } else if g.us(2) == 0 { pt(a.x, g.range(0, 5) * grid) } else { pt(g.range(0, 5) * grid, a.y) }; s.wires.push(Wire { id, node, a, b }); node += 1 }
    for i in 0..g.us(7) { s.pins.push(SPin { node, sym: i / 2, pin: i % 2, etype: g.us(2), pos: gp(g) }); node += 1 }
    for id in 0..g.us(4) { s.labels.push(SLabel { id, node, name: g.us(2), pos: gp(g) }); node += 1 }
    for _ in 0..g.us(3) { s.juncs.push(gp(g)) }
    for id in 0..g.us(4) { let c = gp(g); s.boxes.push((id, Rect::new(c.x, c.y, c.x + g.range(0, 12), c.y + g.range(0, 12)))) }
    for id in 0..g.us(3) { let c = gp(g); s.powers.push(PowerSym { id, kind: g.us(2), pin: c, body: pt(c.x, c.y + g.range(-1, 1)) }) }
    s.n = node;
    // a redraw: moved, and then perhaps damaged
    let (dx, dy) = (g.range(-3, 3) * grid, g.range(-3, 3) * grid);
    let mut t = s.clone();
    for w in t.wires.iter_mut() { w.a = pt(w.a.x + dx, w.a.y + dy); w.b = pt(w.b.x + dx, w.b.y + dy) }
    for p in t.pins.iter_mut() { p.pos = pt(p.pos.x + dx, p.pos.y + dy) }
    for l in t.labels.iter_mut() { l.pos = pt(l.pos.x + dx, l.pos.y + dy) }
    t.juncs = t.juncs.iter().map(|j| pt(j.x + dx, j.y + dy)).collect();
    t.wires.reverse(); let k = if t.pins.is_empty() { 0 } else { 1 }; t.pins.rotate_left(k);
    let mut u = t.clone();
    match g.us(6) {
        0 if !u.wires.is_empty() => { let i = g.us(u.wires.len()); u.wires.remove(i); }
        1 if u.pins.len() >= 2 => { let (i, j) = (g.us(u.pins.len()), g.us(u.pins.len())); let (a, b) = (u.pins[i].pos, u.pins[j].pos); u.pins[i].pos = b; u.pins[j].pos = a }
        2 if !u.labels.is_empty() => { let i = g.us(u.labels.len()); u.labels[i].name = 2 }
        3 if !u.pins.is_empty() => { let i = g.us(u.pins.len()); u.pins[i].etype = 5 }
        4 if !u.juncs.is_empty() => { u.juncs.clear() }
        5 if !u.pins.is_empty() => { u.pins.pop(); }
        _ => { let a = gp(g); u.wires.push(Wire { id: 99, node: u.n, a, b: gp(g) }); u.n += 1 }
    }
    m.sheets = vec![(0, s), (1, t), (2, u)];
    m.specs = vec![Spec::Refine(0, 0, 1), Spec::Refine(1, 0, 2), Spec::Refine(2, 2, 1), Spec::SchGeom(3, 0), Spec::SchGeom(4, 2)];
    m
}
#[test] fn generated_schematics_agree_with_lean() {
    let mut g = Rng(303);
    let (mut same, mut differs) = (0, 0);
    for i in 0..60 {
        let r = differ(&format!("sheet{i:02}"), &ir::write(&fuzz_sheets(&mut g)));
        // a redraw that is only moved and reordered always refines
        assert_eq!(line(&r, "refine 0 "), "refine 0 PASS");
        if line(&r, "refine 1 ").ends_with("PASS") { same += 1 } else { differs += 1 }
    }
    assert!(same > 5 && differs > 15, "{same} {differs}");
}
#[test] fn fuzz_text_is_used() { assert!(!fuzz_text(1, 2, fuzz_board).is_empty()) }

// Real boards ------------------------------------------------------------------------------------------------------------------------
// The boards are not in the repository: each test reads its board from this machine and is skipped (loudly) without it.

// Where they are is the machine's business, told through the environment:
//   FORMAL_ESD_REPO   a clone of the Open ESD Gun repository (the test reads rev F from its history)
//   FORMAL_RECEIVER   the photodiode receiver's .kicad_pcb (its .kicad_sch is beside it)
//   FORMAL_MINER      the six-layer USB miner's .kicad_pcb
fn place(var: &str) -> Option<String> {
    let v = std::env::var(var).ok().filter(|v| !v.is_empty());
    if v.is_none() { assert!(!env_on("FORMAL_REQUIRE_BOARDS"), "FORMAL_REQUIRE_BOARDS is set and {var} is not"); eprintln!("formal: {var} is not set, skipped") }
    v
}

fn missing(what: &str) -> Option<Vec<u8>> {
    assert!(!env_on("FORMAL_REQUIRE_BOARDS"), "FORMAL_REQUIRE_BOARDS is set and {what} is not on this machine");
    eprintln!("formal: {what} is not on this machine, skipped");
    None
}
fn on_disk(path: &str) -> Option<Vec<u8>> { std::fs::read(path).ok().or_else(|| missing(path)) }
/// A file as a commit has it (a board's history is evidence: the revision with the fault, the revision without).
fn at_commit(repo: &str, spec: &str) -> Option<Vec<u8>> {
    std::process::Command::new("git").args(["-C", repo, "show", spec]).output().ok().filter(|o| o.status.success()).map(|o| o.stdout).or_else(|| missing(&format!("{repo} {spec}")))
}
/// A real board and its rules: read, checked in Rust, the same IR checked by Lean. The rules must all read.
fn real_board(name: &str, bytes: &[u8], rules: &str) -> (extract::Pcb, String, Vec<super::Finding>) {
    let mut b = extract::pcb(bytes).unwrap_or_else(|| panic!("{name} is not a board"));
    let errs = extract::rules(&mut b, rules);
    assert!(errs.is_empty(), "{name}: rules do not read: {errs:?}");
    let text = ir::write(&b.model);
    let (report, lean) = differ_live(name, &text);
    let fs = super::findings(Some(&b), &b.model);
    eprintln!("formal: {name}: {} tracks ({} pieces), {} vias, {} pads, {} fills, {} envelopes; IR {} bytes; Lean {}\n{report}", b.raw_tracks.len(), b.model.board.tracks.len(), b.model.board.vias.len(), b.model.board.pads.len(), b.model.board.fills.len(), b.model.boxes.len(), text.len(), if lean { "agrees" } else { "not built" });
    for f in &fs { eprintln!("  {} {}", f.kind, f.text) }
    (b, report, fs)
}
/// The items of one kind a moat line names.
fn named(l: &str, kind: usize) -> Vec<usize> { l.split_whitespace().filter_map(|w| w.split_once(':')).filter(|(k, _)| k.parse() == Ok(kind)).map(|(_, i)| i.parse().unwrap()).collect() }

/// Every track a return-path rule fails has a lattice point of its box that no reference fill covers: on these boards the
/// check's verdicts are exact, not just safe.
fn voids_are_real(b: &extract::Pcb, report: &str, rules: &[usize]) {
    for s in &b.model.specs {
        let Spec::Ret(x) = s else { continue };
        if !rules.contains(&x.id) { continue }
        let l = line(report, &format!("return {} ", x.id));
        let fills: Vec<&Fill> = b.model.board.fills.iter().filter(|f| f.net == x.ref_net && f.layer == x.ref_layer).collect();
        for id in l.split_whitespace().skip(3).map(|w| w.parse::<usize>().unwrap()) {
            let found = b.model.board.tracks.iter().filter(|t| t.id == id && t.net == x.net && t.layer == x.layer).any(|t| {
                let m = track_box(t);
                let step = 10_000;
                (0..=(m.x1 - m.x0) / step).any(|i| (0..=(m.y1 - m.y0) / step).any(|j| { let p = pt(m.x0 + i * step, m.y0 + j * step); !fills.iter().any(|f| super::polygon::inside_eo(&f.poly, p)) }))
            });
            assert!(found, "return {}: track {id} is reported but a void under it was not found", x.id);
        }
    }
}

const ESD_RULES: &str = "\
# the HV isolation moat of the interface control document: no copper on any layer in X = 64..76 mm
moat 1 64 0 76 42
moat 2 64 0 76 42 F.Cu F.Cu
moat 3 64 0 76 42 In1.Cu In1.Cu
moat 4 64 0 76 42 In2.Cu In2.Cu
moat 5 64 0 76 42 B.Cu B.Cu
# across the milled slot (x 68..72, y 4..38): the sense divider's last pad to the transformer's secondary, along the surface
creep 6 25 R71.2 T1.3 68 4 72 38
creep 7 35 R71.2 T1.3 68 4 72 38
# the same pair over both faces: the divider is on the back and the transformer on the front, so the 1.6 mm board is added
creep3 8 25 R71.2 T1.3 68 4 72 38
";

/// Rev F of the ESD gun (commit 51d49fd) leaks: its own insulation review found 17 In1.Cu segments of 6 nets crossing the moat,
/// with the outer layers clean. The checker finds exactly those, and Lean agrees item for item.
#[test] fn esd_gun_rev_f_moat_leak_is_caught() {
    let Some(repo) = place("FORMAL_ESD_REPO") else { return };
    let Some(bytes) = at_commit(&repo, "51d49fd:hw/esd_gun/esd_gun.kicad_pcb") else { return };
    let (b, r, fs) = real_board("esd-rev-f", &bytes, ESD_RULES);
    assert!(line(&r, "moat 1 ").starts_with("moat 1 FAIL"));
    assert_eq!(line(&r, "moat 2 "), "moat 2 PASS");
    assert_eq!(line(&r, "moat 4 "), "moat 4 PASS");
    // The review calls B.Cu copper-free in the moat, going by centre lines. Three HV_SENSE tracks run along x = 63.947 mm, 53 µm
    // outside it, and are wider than 106 µm: their copper is inside. A capsule is tested, not a line.
    let back: Vec<usize> = named(line(&r, "moat 5 "), 0);
    assert_eq!(back.len(), 3, "{}", line(&r, "moat 5 "));
    for i in &back { let t = &b.raw_tracks[*i]; assert!(b.nets[t.net] == "HV_SENSE" && t.a.x.max(t.b.x) < 64_000_000 && t.a.x.max(t.b.x) + t.w / 2 >= 64_000_000, "{t:?}") }
    assert_eq!(named(line(&r, "moat 1 "), 0).len(), 20);
    // 16.8 mm apart in a straight line; round the slot's end no path is shorter than the proved bound
    let bound: Z = line(&r, "creep 6 ").rsplit('=').next().unwrap().parse().unwrap();
    assert!(line(&r, "creep 6 ").starts_with("creep 6 PASS") && line(&r, "creep 7 ").starts_with("creep 7 FAIL") && (25_000_000..35_000_000).contains(&bound), "{bound}");
    assert_eq!(b.thickness, 1_600_000);
    assert_eq!(line(&r, "creep3 8 "), format!("creep3 8 PASS bound={}", bound + b.thickness));
    let leak = named(line(&r, "moat 3 "), 0);
    let ids = leak.clone();
    assert_eq!(ids.len(), 17, "{}", line(&r, "moat 3 "));
    let in1 = b.layer("In1.Cu").unwrap();
    let mut nets: Vec<&str> = ids.iter().map(|i| { let t = &b.raw_tracks[*i]; assert_eq!(t.layer, in1); b.nets[t.net].as_str() }).collect();
    nets.sort(); nets.dedup();
    assert_eq!(nets, ["+5V_HV_COIL", "+VBAT_HV", "FIRE_GATE_DRV", "GND", "HV_SENSE", "Net-(D3-A)"]);
    assert!(fs.iter().any(|f| f.kind == "formal/moat" && f.text.contains("In1.Cu")), "{fs:?}");
}

const RECEIVER_RULES: &str = "\
keepout3d 1
# the photodiode's transimpedance node and the amplifier outputs run over ground
return 2 OPA0_INN F.Cu GND In1.Cu
return 3 OPA0_OUT F.Cu GND In1.Cu
return 4 OPA1_INN F.Cu GND In1.Cu
stitch 5 OPA0_OUT GND 3
stitch 6 VDD GND 3
# the battery switch to the MCU supply pin: 200 mA; the battery connector to the switch: 500 mA
pdn 7 VDD Q1.3 U1.4 200
pdn 8 VBAT J1.1 Q1.4 500
pdn 9 VDD Q1.3 U1.4 50000
# the 100 nF at the MCU supply pin, fed from the switch
decap 10 VDD Q1.3 C4.1 U1.4 4 2
decap 11 VDD Q1.3 C4.1 U1.4 0.2 0
# the transimpedance loop: photodiode, feedback resistor, amplifier input; nothing switching (SWCLK) near it
loop 12 40 OPA0_INN F.Cu F.Cu SWCLK 100 100 104 104 D1.1 R8.1 U1.31
loop 13 0.01 OPA0_INN F.Cu F.Cu SWCLK 100 100 104 104 D1.1 R8.1 U1.31
moat 14 100 100 100.2 116
";

#[test] fn receiver_board_agrees_with_lean() {
    let Some(pcb) = place("FORMAL_RECEIVER") else { return };
    let Some(bytes) = on_disk(&pcb) else { return };
    let (b, r, fs) = real_board("receiver", &bytes, RECEIVER_RULES);
    assert_eq!(r.lines().count(), 14);
    assert_eq!(line(&r, "keepout3d 1 "), "keepout3d 1 PASS");
    assert_eq!(line(&r, "return 4 "), "return 4 PASS");
    voids_are_real(&b, &r, &[2, 3, 4]);
    // the supply path carries what the MCU draws and its bottleneck is a certified cut; the capacitor is on the way to the pin
    assert!(line(&r, "pdn 7 ").starts_with("pdn 7 PASS") && line(&r, "pdn 7 ").ends_with("cert=flow"));
    assert!(line(&r, "pdn 9 ").starts_with("pdn 9 FAIL") && line(&r, "pdn 9 ").ends_with("cert=cut"));
    assert!(line(&r, "decap 10 ").starts_with("decap 10 PASS") && line(&r, "decap 11 ").starts_with("decap 11 FAIL"));
    assert!(line(&r, "loop 12 ").starts_with("loop 12 PASS") && line(&r, "loop 13 ").starts_with("loop 13 FAIL"));
    assert!(fs.iter().all(|f| f.source == "formal" && f.kind.starts_with("formal/")));
}

fn shifted(sh: &Sheet, dx: Z, dy: Z) -> Sheet {
    let m = |p: Pt| pt(p.x + dx, p.y + dy);
    let mut t = sh.clone();
    for w in &mut t.wires { w.a = m(w.a); w.b = m(w.b) }
    for p in &mut t.pins { p.pos = m(p.pos) }
    for l in &mut t.labels { l.pos = m(l.pos) }
    for j in &mut t.juncs { *j = m(*j) }
    for b in &mut t.boxes { b.1 = Rect::new(b.1.x0 + dx, b.1.y0 + dy, b.1.x1 + dx, b.1.y1 + dy) }
    for p in &mut t.powers { p.pin = m(p.pin); p.body = m(p.body) }
    t
}

/// The receiver's schematic: moved as a whole and redrawn in another order it is the same netlist; with a wire at a pin taken
/// out, or one net label renamed, it is not. Its drawing invariants are checked as drawn.
#[test] fn receiver_schematic_agrees_with_lean() {
    let Some(pcb) = place("FORMAL_RECEIVER") else { return };
    let path = Path::new(&pcb).with_extension("kicad_sch").to_string_lossy().into_owned();
    let Some(bytes) = on_disk(&path) else { return };
    let mut names = vec![];
    let s0 = extract::sheet(&path, &bytes, &mut names);
    assert!(s0.wires.len() > 50 && s0.pins.len() > 50, "{} wires, {} pins", s0.wires.len(), s0.pins.len());
    let mut moved = shifted(&s0, 40 * s0.grid, -12 * s0.grid);
    moved.wires.reverse(); moved.pins.reverse(); moved.labels.reverse();
    // a wire that ends on a pin
    let k = s0.wires.iter().position(|w| s0.pins.iter().any(|p| p.pos == w.a || p.pos == w.b)).expect("a wire at a pin");
    let mut cut = s0.clone(); cut.wires.remove(k);
    let mut renamed = s0.clone();
    let fresh = names.len(); names.push("net:__renamed__".into());
    let old = renamed.labels[0].name;
    for l in &mut renamed.labels { if l.name == old { l.name = fresh } }
    let mut m = Model::default();
    m.sheets = vec![(0, s0.clone()), (1, moved), (2, cut), (3, renamed)];
    m.specs = vec![Spec::Refine(1, 0, 0), Spec::Refine(2, 0, 1), Spec::Refine(3, 1, 0), Spec::Refine(4, 0, 2), Spec::Refine(5, 0, 3), Spec::SchGeom(6, 0), Spec::SchGeom(7, 1)];
    let (r, _) = differ_live("receiver-sch", &ir::write(&m));
    eprintln!("formal: receiver-sch: {} wires, {} pins, {} labels, {} junctions, {} bodies, {} power symbols\n{r}", s0.wires.len(), s0.pins.len(), s0.labels.len(), s0.juncs.len(), s0.boxes.len(), s0.powers.len());
    for f in super::findings(None, &m) { eprintln!("  {} {}", f.kind, f.text) }
    assert_eq!(line(&r, "refine 1 "), "refine 1 PASS");
    assert_eq!(line(&r, "refine 2 "), "refine 2 PASS");
    assert_eq!(line(&r, "refine 3 "), "refine 3 PASS");
    assert_eq!(line(&r, "refine 4 "), "refine 4 FAIL");
    assert_eq!(line(&r, "refine 5 "), "refine 5 FAIL");
    assert_eq!(line(&r, "schgeom 6 ").split_whitespace().nth(2), line(&r, "schgeom 7 ").split_whitespace().nth(2));
}

const MINER_RULES: &str = "\
keepout3d 1
return 2 /USB_D+ F.Cu GND In1.Cu
return 3 /USB_D- F.Cu GND In1.Cu
skew 4 /USB_D+ /USB_D- 6.5 7.2 5
skew 5 /USB_D+ /USB_D- 6.5 7.2 0.05
imp 6 /USB_D+ F.Cu 0.02 40 55 0.1:62 0.15:54 0.2:48 0.25:43 0.3:39 0.4:33
pdn 7 VBUS J1.A4 U3.3 500
pdn 8 VBUS J1.A4 Q1.5 3000
pdn 9 +5V L1.2 U4.1 300
pdn 10 +3V3 U4.5 U8.4 150
decap 11 +3V3 U4.5 C42.1 U8.4 5 3
stitch 12 /USB_D+ GND 2
stitch 13 +3V3 GND 4
moat 14 100 100 100.3 132
";

#[test] fn miner_board_agrees_with_lean() {
    let Some(pcb) = place("FORMAL_MINER") else { return };
    let Some(bytes) = on_disk(&pcb) else { return };
    let (b, r, _fs) = real_board("miner", &bytes, MINER_RULES);
    assert_eq!(r.lines().count(), 14);
    voids_are_real(&b, &r, &[2, 3]);
    // the pair is matched to the loose budget and not to the absurd one; the VBUS feed is good for 0.5 A, not for 3 A
    assert!(line(&r, "skew 4 ").starts_with("skew 4 PASS") && line(&r, "skew 5 ").starts_with("skew 5 FAIL"));
    assert!(line(&r, "pdn 7 ").starts_with("pdn 7 PASS") && line(&r, "pdn 7 ").ends_with("cert=flow"));
    assert!(line(&r, "pdn 8 ").starts_with("pdn 8 FAIL") && line(&r, "pdn 8 ").ends_with("cert=cut"));
    // the plug's pads are the only copper within 0.3 mm of the left edge
    assert!(named(line(&r, "moat 14 "), 2).iter().all(|i| b.pads.iter().any(|p| p.pad == *i && p.name.starts_with("J1."))));
    assert!(named(line(&r, "moat 14 "), 0).is_empty() && named(line(&r, "moat 14 "), 3).is_empty());
}
