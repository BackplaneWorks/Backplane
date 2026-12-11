//! Head to head (tests only): the exact check (`iso_verify`: the fab output against the schematic's netlist, on the nm lattice, each
//! verdict with certificates) beside what Backplane does today with a fab output set (`compare`: the set rastered at 25 µm against
//! the board it came from). The two answer different questions, and that is the point of the table: a set can match its board cell for
//! cell and still not be the schematic's circuit, and a difference narrower than a few cells is not seen at all. Synthetic cases (each
//! one thing wrong, written to the nanometre) and, when `GERBER_ISO_REAL` names a folder made by
//! `formal/gerber_iso/scripts/real_boards.sh`, real boards and the same faults put into copies of their exports.
//!   scripts/cargo-q test --offline -j 2 iso_bench -- --nocapture --include-ignored
//! `GERBER_ISO_REPORT=<file>` also writes the tables there (Markdown).
use super::{compare, iso_verify as iv, read_set};
use std::{fmt::Write as _, path::{Path, PathBuf}, time::Instant};

fn scratch(name: &str) -> PathBuf {
    let base = std::env::var("BP_TMP").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("iso-bench-{}", std::process::id())).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn write_set(dir: &Path, files: &[(String, String)]) { for (n, t) in files { std::fs::write(dir.join(n), t).unwrap() } }
fn read_files(dir: &Path) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name().to_string_lossy().into_owned(), String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned())).collect();
    v.sort();
    v
}

/// What the raster comparison came to: differences in all, on which layers, and the time (reading the set and the board, comparing).
struct Base { differences: usize, on: String, ms: f64 }
fn base_of(layers: &[compare::Layer], t: Instant) -> Base {
    Base { differences: layers.iter().map(|l| l.places.len()).sum(), on: layers.iter().filter(|l| !l.places.is_empty()).map(|l| format!("{} {}", l.name, l.places.len())).collect::<Vec<_>>().join(", "), ms: t.elapsed().as_secs_f64() * 1e3 }
}
/// Today's check of a set against the set as designed (its "board"): both read as the Gerber viewer reads them.
fn baseline_sets(fab: &Path, golden: &Path) -> Base {
    let t = Instant::now();
    let (f, g) = (read_set(fab), read_set(golden));
    let (_, layers) = compare::compare(&f.items, &g.items);
    base_of(&layers, t)
}
/// Today's check of a set against its board file: exactly what the Gerber viewer's "compare with board" runs (`plot_in`).
fn baseline_board(fab: &Path, board: &Path) -> Base {
    let t = Instant::now();
    let f = read_set(fab);
    let bytes = std::fs::read(board).unwrap_or_default();
    let bi = super::super::sexpr::forms(&bytes).map(|fs| super::super::plotgen::board_items(&fs)).unwrap_or_default();
    let (_, layers) = compare::compare(&f.items, &bi);
    base_of(&layers, t)
}
fn function_of(_: &str) -> String { String::new() }
/// The exact check of a set of files: the report and the time (reading, extracting, verifying with its default audit).
fn iso_of(files: &[(String, String)], sch: Option<&iv::Netlist>) -> (iv::Report, f64) {
    let t = Instant::now();
    let b = iv::board_from_files(files, &function_of);
    let own;
    let sch = match sch { Some(s) => s, None => { own = iv::Netlist::from_attrs(&b); &own } };
    let r = iv::verify_gerber_netlist_iso(&b, sch);
    (r, t.elapsed().as_secs_f64() * 1e3)
}
fn iso_cell(r: &iv::Report) -> String {
    let mut s = format!("**{:?}**", r.verdict);
    if !r.shorts.is_empty() { let _ = write!(s, ", {} short{}", r.shorts.len(), if r.shorts.len() == 1 { "" } else { "s" }); }
    if !r.opens.is_empty() { let _ = write!(s, ", {} open{}", r.opens.len(), if r.opens.len() == 1 { "" } else { "s" }); }
    if !r.undecided.is_empty() { let _ = write!(s, ", {} undecided", r.undecided.len()); }
    if !r.missing.is_empty() { let _ = write!(s, ", {} pins without a pad", r.missing.len()); }
    if !r.ties.is_empty() { let _ = write!(s, ", {} net tie{}", r.ties.len(), if r.ties.len() == 1 { "" } else { "s" }); }
    s
}
/// The first finding with its exact coordinates.
fn iso_witness(r: &iv::Report) -> String {
    if let Some(s) = r.shorts.first() {
        let h = s.hops.iter().enumerate().find(|(k, h)| *k > 0 && !h.claims.is_empty() && s.hops[..*k].iter().rev().find(|p| !p.claims.is_empty()).map_or(false, |p| p.claims != h.claims)).map(|x| x.1).or(s.hops.first());
        return format!("short {} [{}] – {} [{}]{}", s.a, s.net_a, s.b, s.net_b, h.map_or(String::new(), |h| format!(", joined at ({}, {}) nm on {}", h.at.x, h.at.y, h.layer)))
    }
    if let Some(o) = r.opens.first() { return format!("open {}: {} | {}{}", o.net, o.a, o.b, match (o.gap_nm, o.at) { (Some(g), Some(p)) => format!(", {:.0} nm apart by ({}, {}) nm", g, p.x, p.y), _ => String::new() }) }
    String::new()
}
fn base_cell(b: &Base) -> String { if b.differences == 0 { "the same (0 differences)".into() } else { format!("{} difference{} ({})", b.differences, if b.differences == 1 { "" } else { "s" }, b.on) } }
fn report(name: &str, text: &str) {
    eprintln!("{text}");
    if let Ok(p) = std::env::var("GERBER_ISO_REPORT") { if !p.is_empty() { let _ = std::fs::write(format!("{p}.{name}.md"), text); } }
}
fn profile() -> &'static str { if cfg!(debug_assertions) { "unoptimised test build" } else { "optimised build" } }

/// The synthetic cases: what each check says, and whether that is the truth of the case.
#[test] fn head_to_head_synthetic() {
    let mut t = format!("| # | case | truth | exact check (`iso_verify`) | its witness | ms | raster compare (`compare.rs`) | ms |\n|---|---|---|---|---|---:|---|---:|\n");
    let (mut iso_right, mut base_right, mut n) = (0, 0, 0);
    for c in iv::synth::cases() {
        let (fab, golden) = (scratch(&format!("{}-fab", c.id)), scratch(&format!("{}-golden", c.id)));
        write_set(&fab, &c.fab); write_set(&golden, &c.golden);
        let (r, ms) = iso_of(&c.fab, Some(&c.netlist));
        let b = baseline_sets(&fab, &golden);
        let bad = c.verdict != iv::Verdict::Certified;
        assert_eq!((r.verdict, r.shorts.len(), r.opens.len()), (c.verdict, c.shorts, c.opens), "case {}", c.id);
        n += 1; iso_right += 1;
        let base_ok = (b.differences > 0) == bad;
        if base_ok { base_right += 1 }
        let _ = writeln!(t, "| {} | {} | {} | {} | {} | {:.1} | {} {} | {:.1} |", c.id, c.what, if bad { "wrong" } else { "good" }, iso_cell(&r), iso_witness(&r), ms, base_cell(&b), if base_ok { "✓" } else { "✗ **missed**" }, b.ms);
        // what today's check is known to do, held so the table stays true: it sees the clean cases as clean and the ordinary track
        match c.id { "1a" | "1b" | "6" => assert_eq!(b.differences, 0, "case {}: {}", c.id, b.on), "0" => assert!(b.differences > 0, "the control"), _ => {} }
    }
    let _ = writeln!(t, "\nRight verdicts: exact check {iso_right} of {n}, raster compare {base_right} of {n}. Times: {} (both checks in the same binary), one run, reading the files included.", profile());
    report("synthetic", &t);
}

// ------------------------------------------------------------------ faults put into a real export ------------------------------------------------------------------

/// The nm of a pad: the middle of its box.
fn mid(o: &iv::ObjIn) -> Option<iv::Pt> { let b = o.pieces.first()?.1; Some(iv::Pt { x: (b[0] + b[2]) / 2, y: (b[1] + b[3]) / 2 }) }
/// Gerber words added before the end of a file (FSLAX46 in mm: a coordinate is its nm).
fn add_to(text: &str, words: &str) -> String {
    assert!(text.contains("%FSLAX46Y46*%") && text.contains("%MOMM*%"), "the export is 4.6 mm");
    let at = text.rfind("M02*").expect("an end");
    format!("{}%TD*%\n%LPD*%\nG01*\n{words}{}", &text[..at], &text[at..])
}
/// A 100 nm wide draw between two pads of different nets on the top layer: the two nearest such pads.
fn with_sliver(files: &[(String, String)], b: &iv::Board) -> Option<(Vec<(String, String)>, String)> {
    let l = b.layers.iter().min_by_key(|l| l.index)?;
    let pads: Vec<(&iv::ObjIn, iv::Pt)> = l.objs.iter().filter(|o| o.dark && !o.pin.is_empty() && !o.net.is_empty() && !o.net.starts_with("unconnected-")).filter_map(|o| Some((o, mid(o)?))).collect();
    let mut best: Option<(i128, usize, usize)> = None;
    for i in 0..pads.len() { for j in i + 1..pads.len() {
        if pads[i].0.net == pads[j].0.net { continue }
        let d = ((pads[i].1.x - pads[j].1.x) as i128).pow(2) + ((pads[i].1.y - pads[j].1.y) as i128).pow(2);
        if best.map_or(true, |x| d < x.0) { best = Some((d, i, j)) }
    } }
    let (_, i, j) = best?;
    let (p, q) = (pads[i].1, pads[j].1);
    let mut out = files.to_vec();
    let f = out.iter_mut().find(|f| f.0 == l.name)?;
    f.1 = add_to(&f.1, &format!("%ADD998C,0.000100*%\nD998*\nX{}Y{}D02*\nX{}Y{}D01*\n", p.x, p.y, q.x, q.y));
    Some((out, format!("100 nm draw from {}.{} [{}] to {}.{} [{}], {:.3} mm long, on {}", pads[i].0.part, pads[i].0.pin, pads[i].0.net, pads[j].0.part, pads[j].0.pin, pads[j].0.net, (best?.0 as f64).sqrt() / 1e6, l.name)))
}
/// A clear (LPC) region 20 µm wide across the whole top layer, by the middle of its copper.
fn with_hairline(files: &[(String, String)], b: &iv::Board) -> Option<(Vec<(String, String)>, String)> {
    let l = b.layers.iter().min_by_key(|l| l.index)?;
    let bb = l.objs.iter().flat_map(|o| o.pieces.iter()).fold([i64::MAX, i64::MAX, i64::MIN, i64::MIN], |a, p| [a[0].min(p.1[0]), a[1].min(p.1[1]), a[2].max(p.1[2]), a[3].max(p.1[3])]);
    let x = (bb[0] + bb[2]) / 2;
    let (x0, x1, y0, y1) = (x - 10_000, x + 10_000, bb[1] - 100_000, bb[3] + 100_000);
    let mut out = files.to_vec();
    let f = out.iter_mut().find(|f| f.0 == l.name)?;
    f.1 = add_to(&f.1, &format!("%LPC*%\nG36*\nX{x0}Y{y0}D02*\nX{x1}Y{y0}D01*\nX{x1}Y{y1}D01*\nX{x0}Y{y1}D01*\nX{x0}Y{y0}D01*\nG37*\n%LPD*%\n"));
    Some((out, format!("LPC region 20 µm wide down the whole of {} at x = {:.3} mm", l.name, x as f64 / 1e6)))
}
/// One plated hole moved to a non-plated file: the first whose barrel some net needs (the check then has an open).
fn with_unplated(files: &[(String, String)], b: &iv::Board, sch: &iv::Netlist) -> Option<(Vec<(String, String)>, String)> {
    let layers = b.layers.iter().map(|l| l.index).max()?;
    let mut tried = 0;
    for h in b.holes.iter().filter(|h| h.plated) {
        let iv::Prim::Cap { a, b: e, d } = &h.prim else { continue };
        if a != e { continue }
        let Some(fi) = files.iter().position(|f| f.0 == h.file) else { continue };
        let mut lines: Vec<&str> = files[fi].1.lines().collect();
        if h.line == 0 || h.line > lines.len() || !lines[h.line - 1].starts_with('X') { continue }
        lines[h.line - 1] = "";
        let mut out = files.to_vec();
        out[fi].1 = lines.join("\n") + "\n";
        out.push(("mutant-NPTH.drl".into(), iv::synth::drill(false, 1, layers, &[(a.x, a.y, *d)])));
        tried += 1;
        let mb = iv::board_from_files(&out, &function_of);
        if mb.holes.iter().filter(|x| x.plated).count() + 1 != b.holes.iter().filter(|x| x.plated).count() { continue }
        if !iv::verify_gerber_netlist_iso(&mb, sch).opens.is_empty() { return Some((out, format!("the {:.2} mm plated hole at ({:.3}, {:.3}) mm ({} line {}) moved to a non-plated file", *d as f64 / 1e6, a.x as f64 / 1e6, a.y as f64 / 1e6, h.file, h.line))) }
        if tried >= 60 { break }
    }
    None
}
/// Two pins of one part, on different nets, exchanged in the netlist (the schematic changed, the board not).
fn with_swap(sch: &iv::Netlist, b: &iv::Board) -> Option<(iv::Netlist, String)> {
    let on_board: std::collections::BTreeSet<(String, String)> = b.layers.iter().flat_map(|l| l.objs.iter()).filter(|o| !o.pin.is_empty()).map(|o| (o.part.clone(), o.pin.clone())).collect();
    let mut keys: Vec<&(String, String)> = sch.pin_net.keys().filter(|k| on_board.contains(*k)).collect(); keys.sort();
    for (i, p) in keys.iter().enumerate() { for q in &keys[i + 1..] {
        if p.0 != q.0 { break }
        let (np, nq) = (sch.pin_net[*p], sch.pin_net[*q]);
        // both nets with other pins on them, so the exchange is seen
        if np == nq || sch.pin_net.values().filter(|v| **v == np).count() < 2 || sch.pin_net.values().filter(|v| **v == nq).count() < 2 { continue }
        let mut s = sch.clone();
        s.pin_net.insert((*p).clone(), nq); s.pin_net.insert((*q).clone(), np);
        return Some((s, format!("pins {}.{} [{}] and {}.{} [{}] exchanged in the schematic", p.0, p.1, sch.nets[np], q.0, q.1, sch.nets[nq])))
    } }
    None
}

/// The real boards (`GERBER_ISO_REAL=<folder made by real_boards.sh>`): each export against its own schematic's netlist and against
/// its board; then the four faults put into copies of the export.
#[test] #[ignore] fn head_to_head_real() {
    let Ok(root) = std::env::var("GERBER_ISO_REAL") else { eprintln!("skipped: no GERBER_ISO_REAL"); return };
    let mut names: Vec<String> = std::fs::read_dir(&root).unwrap().flatten().filter(|e| e.path().join("gerbers").is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let mut t = String::from("| board | copper layers | conductors · barrels · pads · nets | exact check vs the schematic's netlist | ms | raster compare vs the board file | ms |\n|---|---:|---|---|---:|---|---:|\n");
    let mut m = String::from("| board | fault put into a copy of its export | exact check | its witness | ms | raster compare vs the board file | ms |\n|---|---|---|---|---:|---|---:|\n");
    let unexpected = std::cell::RefCell::new(Vec::<String>::new());
    for name in &names {
        let d = Path::new(&root).join(name);
        let files: Vec<(String, String)> = read_files(&d.join("gerbers")).into_iter().filter(|f| !f.0.ends_with(".gbrjob")).collect();
        let board_file = d.join("board.kicad_pcb");
        let b = iv::board_from_files(&files, &function_of);
        let sch = std::fs::read_to_string(d.join("netlist.net")).map(|s| iv::Netlist::parse(&s)).unwrap_or_else(|_| iv::Netlist::from_attrs(&b));
        let (r, ms) = iso_of(&files, Some(&sch));
        let base = baseline_board(&d.join("gerbers"), &board_file);
        let _ = writeln!(t, "| {name} | {} | {} · {} · {} · {} | {}{} | {:.0} | {} | {:.0} |", b.layers.len(), r.atoms, r.barrels, r.pads, r.nets_schematic, iso_cell(&r), if r.ties.is_empty() { String::new() } else { format!(" ({})", r.ties.join("; ")) }, ms, base_cell(&base), base.ms);
        eprintln!("{name}: {}", iv::describe(&r).lines().take(6).collect::<Vec<_>>().join("\n"));
        // the faults: only into a set that passes (else what is found is not the fault's alone)
        if r.verdict != iv::Verdict::Certified { continue }
        let one = |what: String, files: &[(String, String)], sch: &iv::Netlist, tag: &str| -> String {
            let dir = scratch(&format!("{name}-{tag}"));
            write_set(&dir, files);
            let (mr, mms) = iso_of(files, Some(sch));
            let mb = baseline_board(&dir, &board_file);
            let extra = mb.differences.saturating_sub(base.differences);
            let row = format!("| {name} | {what} | {} | {} | {:.0} | {} | {:.0} |\n", iso_cell(&mr), iso_witness(&mr), mms, if extra > 0 { format!("{extra} new difference{} ✓", if extra == 1 { "" } else { "s" }) } else { format!("{} ✗ **missed**", if mb.differences == base.differences && base.differences > 0 { "no new difference".to_string() } else { base_cell(&mb) }) }, mb.ms);
            if mr.verdict != iv::Verdict::Failed { unexpected.borrow_mut().push(format!("{name}: {what}: {:?}", mr.verdict)) }
            let _ = std::fs::remove_dir_all(&dir);
            row
        };
        if let Some((f, what)) = with_sliver(&files, &b) { m.push_str(&one(what, &f, &sch, "sliver")) }
        if let Some((f, what)) = with_hairline(&files, &b) { m.push_str(&one(what, &f, &sch, "hairline")) }
        match with_unplated(&files, &b, &sch) { Some((f, what)) => m.push_str(&one(what, &f, &sch, "unplated")), None => { let _ = writeln!(m, "| {name} | a plated hole moved to a non-plated file | (no single hole whose barrel a net needs among the first 60) | | | | |"); } }
        if let Some((s, what)) = with_swap(&sch, &b) { m.push_str(&one(what, &files, &s, "swap")) }
    }
    let _ = writeln!(t, "\nTimes: {} (both checks in the same binary), one run, reading and parsing the files included.", profile());
    report("real", &t);
    report("real-faults", &m);
    // every fault put in is a fault found
    assert!(unexpected.borrow().is_empty(), "{:?}", unexpected.borrow());
}
