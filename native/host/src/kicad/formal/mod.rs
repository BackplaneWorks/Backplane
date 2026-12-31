//! Formally verified layout invariants: the checks KiCad's ERC and DRC do not make, each one proved sound in Lean 4.
//!
//! The Lean development is `formal/lean-eda/` (no `sorry`, no axiom beyond Lean's three standard ones; `Audit.lean` checks every
//! declaration). Each file here is the transposition of the Lean file of the same name, definition by definition, in exact
//! integer arithmetic (`Z`: nanometres, microvolts, milliohms, milliamps), and each public function names the Lean definition it
//! mirrors and the theorem that makes its answer mean something:
//!
//! | here | Lean | what a pass proves |
//! |---|---|---|
//! | `interval` | `Eda/Interval.lean` | `eval_mem_interval`: interval evaluation encloses the exact value |
//! | `geom` | `Eda/Geom.lean` | `capsuleClearsRect_sound`: no point of a track is in a rectangle |
//! | `polygon` | `Eda/Polygon.lean` | `insideEO_const_on_box`: a zone fill covers, or misses, a whole box |
//! | `graph` | `Eda/Graph.lean` | `components_spec`, `sssp_spec`, `flow_le_cut` |
//! | `pcb` | `Eda/Pcb.lean` | `checkMoat_sound`, `checkReturn_sound`, `checkStitch_iff`, `checkLoop_sound`, `checkKeepout3D_sound` |
//! | `creepage` | `Eda/Creepage.lean` | `checkCreepage_sound`, `checkCreepage3_sound`: every surface path round a slot, on one face or over both through the thickness, is long enough |
//! | `power` | `Eda/Power.lean` | `checkPdn_sound`, `pdnCut_refutes`, `checkDecap_sound` |
//! | `signal` | `Eda/Signal.lean` | `checkImpedance_sound`, `checkSkew_sound` |
//! | `engineering` | `Eda/Engineering.lean` | `checkStackup_sound`, `checkDivider_sound`, `checkThermal_sound` |
//! | `schematic` | `Eda/Schematic.lean` | `checkRefine_sound`, `checkSchGeom_sound` |
//! | `ir` | `Eda/IR.lean` | the serialized board and the report: Lean and Rust print the same text |
//!
//! `extract` reads a real .kicad_pcb / .kicad_sch through `kicad::sexpr` into that IR, and `findings` turns the report into
//! `checks::Finding`s. The agreement of the two implementations is tested (`tests.rs`): on written corner cases, on generated
//! ones, and on real boards, against the Lean program (`lake exe edacheck`) and against its recorded output.
pub mod creepage;
pub mod engineering;
pub mod extract;
pub mod geom;
pub mod graph;
pub mod interval;
pub mod ir;
pub mod pcb;
pub mod polygon;
pub mod power;
pub mod schematic;
pub mod signal;
#[cfg(test)] mod tests;

use super::checks::{finding, Finding};
use ir::{Model, Spec};

/// Exact integers: wide enough for the squares of squared nanometre distances on any board under a metre.
pub type Z = i128;

/// The findings source of these checks.
pub const SOURCE: &str = "formal";

/// What a failed spec says, for a person: the invariant, the items that break it, and the theorem a pass would have rested on.
fn explain(b: Option<&extract::Pcb>, m: &Model, s: &Spec) -> Option<(String, String, String)> {
    let what = |kind: usize, id: usize| b.and_then(|b| b.what.get(&(kind, id)).cloned()).unwrap_or_else(|| format!("item {kind}:{id}"));
    let list = |v: Vec<String>| { let mut v = v; v.dedup(); let n = v.len(); let mut s = v.into_iter().take(6).collect::<Vec<_>>().join("; "); if n > 6 { s.push_str(&format!("; and {} more", n - 6)) } s };
    let mm = extract::mm;
    Some(match s {
        Spec::Moat(x) => { let v = pcb::moat_violations(&m.board, x); if v.is_empty() { return None }
            ("moat".into(), format!("copper inside keep-out {}: {} (checkMoat_sound)", x.id, list(v.iter().map(|(k, i)| what(*k, *i)).collect())), format!("({}, {}) to ({}, {})", mm(x.r.x0), mm(x.r.y0), mm(x.r.x1), mm(x.r.y1))) }
        Spec::Ret(x) => { let v = pcb::return_violations(&m.board, x); if v.is_empty() { return None }
            ("return-path".into(), format!("rule {}: not wholly over reference copper: {} (checkReturn_sound)", x.id, list(v.iter().map(|i| what(0, *i)).collect())), String::new()) }
        Spec::Stitch(x) => { let v = pcb::stitch_violations(&m.board, x); if v.is_empty() { return None }
            ("stitching".into(), format!("rule {}: no return via within {} mm of {} (checkStitch_iff)", x.id, mm(x.dmax), list(v.iter().map(|i| what(1, *i)).collect())), String::new()) }
        Spec::Loop(x) => { let v = pcb::loop_violations(&m.board, x); if v.is_empty() { return None }
            ("hot-loop".into(), format!("rule {}: {} (checkLoop_sound)", x.id, list(v.iter().map(|(k, i)| match k { 0 => format!("loop area {} mm² over the limit {} mm²", pcb::area2(&x.poly).abs() / 2_000_000_000_000, x.amax2 / 2_000_000_000_000), 1 => format!("off the loop's layers: {}", what(0, *i)), 2 => format!("sensitive copper in the keep-out: {}", what(0, *i)), _ => format!("sensitive copper in the keep-out: {}", what(1, *i)) }).collect())), String::new()) }
        Spec::Keepout3d(id) => { let v = pcb::collisions(&m.boxes); if v.is_empty() { return None }
            let r = |i: usize| b.and_then(|b| b.refs.get(i).cloned()).unwrap_or_else(|| i.to_string());
            ("keepout-3d".into(), format!("rule {}: component envelopes interpenetrate: {} (checkKeepout3D_sound, boxesClear_complete)", id, list(v.iter().map(|(a, c)| format!("{} and {}", r(*a), r(*c))).collect())), String::new()) }
        Spec::Creep(x) => { if creepage::check_creepage(x) { return None }
            ("creepage".into(), format!("rule {}: surface creepage can only be shown to be at least {} mm, {} mm required (checkCreepage_sound)", x.id, mm(creepage::creep_bound(x)), mm(x.req)), format!("({}, {})", mm(x.a.x), mm(x.a.y))) }
        Spec::Creep3(x) => { if creepage::check_creepage3(x) { return None }
            ("creepage".into(), format!("rule {}: creepage over the board's faces and through its thickness can only be shown to be at least {} mm, {} mm required (checkCreepage3_sound)", x.base.id, mm(creepage::creep_bound3(x)), mm(x.base.req)), format!("({}, {})", mm(x.base.a.x), mm(x.base.a.y))) }
        Spec::Pdn(x) => { let r = power::pdn_analyse(x); if r.ok { return None }
            ("pdn".into(), if r.cut_ok { format!("rule {}: the copper can carry {} mA, {} mA demanded; the bottleneck is a cut of {} mA (pdnCut_refutes)", x.id, r.value, x.req, r.cut) } else { format!("rule {}: {} mA demanded, no feasible current distribution was found", x.id, x.req) }, String::new()) }
        Spec::Decap(x) => { if power::check_decap(x) { return None }
            ("decoupling".into(), match power::decap_distances(x) { Some((d, sc, sp)) => format!("rule {}: capacitor to pin along copper {} mm (limit {} mm); source to capacitor to pin {} mm against {} mm direct (decap_too_far)", x.id, mm(d), mm(x.max_dist), mm(sc + d), mm(sp)), None => format!("rule {}: capacitor, pin and source are not joined by the net's copper", x.id) }, String::new()) }
        Spec::Imp(x) => { let v = signal::imp_violations(&m.board, x); if v.is_empty() { return None }
            ("impedance".into(), format!("rule {}: width out of the {}..{} mΩ window over the etch tolerance: {} (checkImpedance_sound)", x.id, x.target.lo, x.target.hi, list(v.iter().map(|i| what(0, *i)).collect())), String::new()) }
        Spec::Skew(x) => { if signal::check_skew(&m.board, x) { return None }
            ("skew".into(), match signal::skew_interval(&m.board, x) { Some(i) => format!("rule {}: skew may be anywhere in {}..{} fs, budget ±{} fs (checkSkew_sound)", x.id, i.lo / 1_000_000, i.hi / 1_000_000, x.budget / 1_000_000), None => format!("rule {}: a routed length could not be enclosed", x.id) }, String::new()) }
        Spec::Stack(x) => { if engineering::check_stackup(x) { return None } let i = engineering::stack_interval(&x.links);
            ("stackup".into(), format!("rule {}: the gap ranges over {}..{}, allowed {}..{} (checkStackup_complete: both ends are real builds)", x.id, i.lo, i.hi, x.gap.lo, x.gap.hi), String::new()) }
        Spec::Divider(x) => { if engineering::check_divider(x) { return None }
            ("divider".into(), format!("rule {}: the divider output leaves {}..{} µV at a tolerance corner (checkDivider_complete)", x.id, x.adc.lo, x.adc.hi), String::new()) }
        Spec::Thermal(x) => { if engineering::check_thermal(x) { return None }
            ("thermal".into(), match engineering::tj_upper(x) { Some(u) => format!("rule {}: junction may reach {} mK, limit {} mK (checkThermal_sound)", x.id, u / 1_000_000, x.tj_max), None => format!("rule {}: not evaluable", x.id) }, String::new()) }
        Spec::Refine(id, old, new) => { if schematic::check_refine(&m.sheet(*old), &m.sheet(*new)) { return None }
            ("netlist".into(), format!("rule {id}: the redrawn sheet does not have the original's netlist (checkRefine_sound)"), String::new()) }
        Spec::SchGeom(id, k) => { let v = schematic::sch_violations(&m.sheet(*k)); if v.is_empty() { return None }
            let names = ["wire not orthogonal", "wire off grid", "pin off grid", "label off grid", "boxes overlap", "four-way junction", "four-way junction at a wire end", "power symbol upside down"];
            let mut c = [0usize; 8]; for (kind, _, _) in &v { c[(*kind).min(7)] += 1 }
            ("schematic-geometry".into(), format!("rule {}: {} (checkSchGeom_sound)", id, c.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, n)| format!("{} × {}", n, names[i])).collect::<Vec<_>>().join(", ")), String::new()) }
        Spec::Amp(..) | Spec::Isqrt(..) | Spec::Ival(..) => return None,
    })
}

/// The failed specs of a model as findings (source `formal`, kind `formal/<invariant>`). `board` gives the items their names.
pub fn findings(board: Option<&extract::Pcb>, m: &Model) -> Vec<Finding> {
    let mut out: Vec<Finding> = m.errors.iter().map(|e| finding(SOURCE, "error", "formal/input", e, "")).collect();
    out.extend(m.specs.iter().filter_map(|s| explain(board, m, s)).map(|(kind, text, place)| finding(SOURCE, "error", &format!("formal/{kind}"), &text, &place)));
    out
}

/// A board and its rules, checked: the findings, and the IR text that `lake exe edacheck` reads to print the same report.
pub fn check_board(pcb: &[u8], rules: &str) -> Result<(Vec<Finding>, String), String> {
    let mut b = extract::pcb(pcb).ok_or("not a finished .kicad_pcb")?;
    let errs = extract::rules(&mut b, rules);
    let mut fs: Vec<Finding> = errs.iter().map(|e| finding(SOURCE, "error", "formal/rules", e, "")).collect();
    fs.extend(findings(Some(&b), &b.model));
    Ok((fs, ir::write(&b.model)))
}

/// The rules file of a board: `<board>.kicad_formal` beside `<board>.kicad_pcb`.
pub fn rules_path(pcb: &std::path::Path) -> std::path::PathBuf { pcb.with_extension("kicad_formal") }

/// The findings of a saved board with a rules file beside it (none without one), and of its schematic if the rules ask.
pub fn check_file(pcb: &std::path::Path) -> Vec<Finding> {
    let Ok(rules) = crate::plat::read_text(rules_path(pcb)) else { return vec![] };
    let mut fs = match crate::plat::read_file(pcb).map_err(|e| e.to_string()).and_then(|bytes| check_board(&bytes, &rules)) {
        Ok((fs, _)) => fs,
        Err(e) => vec![finding(SOURCE, "error", "formal/input", &e, &pcb.to_string_lossy())],
    };
    // a `schematic` line asks for the drawing invariants of the sheet beside the board
    if rules.lines().any(|l| l.split('#').next().unwrap_or("").trim() == "schematic") {
        let sch = pcb.with_extension("kicad_sch");
        if let Ok(bytes) = crate::plat::read_file(&sch) { fs.extend(check_sheet(&sch.to_string_lossy(), &bytes)) }
    }
    fs
}

/// A schematic sheet's drawing invariants as findings.
pub fn check_sheet(path: &str, bytes: &[u8]) -> Vec<Finding> {
    let mut names = vec![];
    let mut m = Model::default();
    m.sheets.push((0, extract::sheet(path, bytes, &mut names)));
    m.specs.push(Spec::SchGeom(0, 0));
    findings(None, &m)
}
