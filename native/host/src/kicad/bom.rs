//! core/bom in Rust: a schematic's placed symbols as parts (one per instance reference), natural order (C2 before C10), BOM lines,
//! a diff by reference, the rules, CSV and GFM tables. Pure: `Sheet` holds a file's bytes. Laws `bom_*`.
use super::sexpr::{forms, parse, Sx};
use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq)]
pub struct Fld { pub k: String, pub v: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Part { pub reference: String, pub value: String, pub footprint: String, pub mpn: String, pub mfr: String, pub fields: Vec<Fld>, pub dnp: bool, pub inbom: bool, pub lib: String, pub sheet: String, pub unit: u128 }
pub struct Sheet { pub path: String, pub text: Vec<u8> }
#[derive(Clone, Debug, PartialEq)]
pub struct Line { pub refs: Vec<String>, pub qty: usize, pub value: String, pub footprint: String, pub mpn: String, pub mfr: String, pub dnp: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct Dl { pub field: String, pub was: String, pub now: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Chg { pub reference: String, pub kind: &'static str, pub deltas: Vec<Dl> }
#[derive(Clone, Debug, PartialEq)]
pub struct Sum { pub part: String, pub was: usize, pub now: usize }
#[derive(Clone, Debug, PartialEq)]
pub struct Fnd { pub id: &'static str, pub sev: &'static str, pub reference: String, pub msg: String }

// Natural order
/// Bom.rk: "R12a" is ("R", "12", "a"): the digits kept without leading zeros, so numbers of any size compare exactly
fn rk(s: &str) -> (&str, &str, &str) {
    let b = s.as_bytes();
    let d0 = b.iter().position(|c| c.is_ascii_digit()).unwrap_or(b.len());
    let d1 = b[d0..].iter().position(|c| !c.is_ascii_digit()).map_or(b.len(), |i| d0 + i);
    (&s[..d0], s[d0..d1].trim_start_matches('0'), &s[d1..])
}
fn nat(a: &str, b: &str) -> Ordering { a.len().cmp(&b.len()).then_with(|| a.cmp(b)) }
/// Bom.cmp.ref
pub fn cmp_ref(a: &str, b: &str) -> Ordering { let (x, y) = (rk(a), rk(b)); x.0.cmp(y.0).then_with(|| nat(x.1, y.1)).then_with(|| x.2.cmp(y.2)) }
/// Bom.before
pub fn before(a: &str, b: &str) -> bool { cmp_ref(a, b) == Ordering::Less }
fn cmp_part(a: &Part, b: &Part) -> Ordering { cmp_ref(&a.reference, &b.reference).then(a.unit.cmp(&b.unit)).then_with(|| a.sheet.cmp(&b.sheet)).then_with(|| a.lib.cmp(&b.lib)) }
/// Bom.sort: stable, as List.sort is
fn sorted(ps: &[Part]) -> Vec<Part> { let mut v = ps.to_vec(); v.sort_by(cmp_part); v }
/// Bom.uniq: the first part of each reference of a sorted list
fn uniq(ps: Vec<Part>) -> Vec<Part> { let mut o: Vec<Part> = vec![]; for p in ps { if o.last().map(|l| l.reference != p.reference).unwrap_or(p.reference != "\0") { o.push(p) } } o }
/// Bom.norm: what a diff compares
fn norm(ps: &[Part]) -> Vec<Part> { uniq(sorted(ps)) }
/// Bom.fold: another unit of the same reference folds into the first; a unit seen twice stays (the duplicate rule reports it)
fn fold(ps: Vec<Part>) -> Vec<Part> {
    let (mut o, mut lr, mut lu) = (vec![], "\0".to_string(), 0u128);
    for p in ps { let (r, u) = (p.reference.clone(), p.unit); if !(r == lr && u != lu) { o.push(p) } lr = r; lu = u }
    o
}

// Reading a symbol
/// Bom.nz: KiCad writes "~" for an empty field
fn nz(s: &str) -> String { if s == "~" { String::new() } else { s.to_string() } }
/// Bom.get: the value of the first field called name (case-insensitive), "" when none
fn get<'a>(fs: &'a [Fld], name: &str) -> &'a str { fs.iter().find(|f| f.k.eq_ignore_ascii_case(name)).map(|f| f.v.as_str()).unwrap_or("") }
/// Bom.first: the first of several names that has a value
fn first(names: &[&str], fs: &[Fld]) -> String { let mut acc = String::new(); for n in names { if acc.is_empty() { acc = nz(get(fs, n)) } } acc }
const MPN: [&str; 5] = ["mpn", "manufacturer_part_number", "manufacturer part number", "mfr pn", "pn"];
const MFR: [&str; 2] = ["manufacturer", "mfr"];
fn supplier(k: &str) -> bool { k.eq_ignore_ascii_case("lcsc") || k.eq_ignore_ascii_case("mouser") || k.eq_ignore_ascii_case("digikey") }
/// Bom.num: a number written in digits, d when blank or malformed
fn num(s: &str, d: u128) -> u128 { s.trim().parse::<u128>().unwrap_or(d) }
/// Bom.insts: every instance of a symbol; those of `project` when it has any, else all
fn insts(x: &Sx, project: &str) -> Vec<(String, u128)> {
    let i = x.get("instances");
    let all: Vec<&Sx> = i.all("project").collect();
    let mine: Vec<&Sx> = all.iter().copied().filter(|p| p.arg(0) == project).collect();
    (if mine.is_empty() { all } else { mine }).iter().flat_map(|p| p.all("path").map(|q| (q.attr("reference").to_string(), num(q.attr("unit"), 1))).collect::<Vec<_>>()).collect()
}
/// Bom.sym
fn sym(sheet: &str, project: &str, x: &Sx) -> Vec<Part> {
    let lib = x.attr("lib_id");
    let fs: Vec<Fld> = x.all("property").map(|p| Fld { k: p.arg(0).to_string(), v: p.arg(1).to_string() }).collect();
    let (dnp, inbom) = (x.attr("dnp") == "yes", x.attr("in_bom") != "no");
    let mut ins = insts(x, project);
    if ins.is_empty() { ins.push((get(&fs, "reference").to_string(), num(x.attr("unit"), 1))) }
    ins.into_iter().filter(|(r, _)| !(lib.starts_with("power:") || r.starts_with('#'))).map(|(reference, unit)| Part {
        reference, value: nz(get(&fs, "value")), footprint: nz(get(&fs, "footprint")), mpn: first(&MPN, &fs), mfr: first(&MFR, &fs),
        fields: fs.iter().filter(|f| supplier(&f.k) && !nz(&f.v).is_empty()).cloned().collect(), dnp, inbom, lib: lib.to_string(), sheet: sheet.to_string(), unit }).collect()
}
/// Bom.issym: "(symbol " and not "(symbol_instances" or "(lib_symbols"
fn is_sym(b: &[u8]) -> bool { b.len() >= 8 && &b[..7] == b"(symbol" && matches!(b[7], b' ' | b'\n' | b'\t' | b'\r') }
/// Bom.sheet: every part of one sheet file, unsorted; project "" takes all instances
fn sheet(project: &str, sh: &Sheet) -> Vec<Part> {
    if crate::files::altium::is_cfb(&sh.text) { return altium_sheet(sh) }
    forms(&sh.text).map(|fs| fs.into_iter().filter(|f| is_sym(f)).flat_map(|f| sym(&sh.path, project, &parse(f))).collect()).unwrap_or_default()
}
/// An Altium design's parts, sheets from the root (`shs[0]`): a sheet placed by several sheet symbols (a multi-channel design) is
/// counted once per placement, its parts named as Altium names them on the board by default ($Component_$RoomName: `IC1_CAN1`).
fn altium_parts(shs: &[Sheet]) -> Vec<Part> {
    use std::collections::HashMap;
    let kids: HashMap<&str, Vec<(String, String)>> = shs.iter().map(|s| (s.path.as_str(), super::plotread::kids(&s.path, &s.text).sheets)).collect();
    // each sheet's placements: the suffixes its parts get ("" for the root and for a sheet placed once along a single path)
    let mut inst: HashMap<String, Vec<String>> = HashMap::new();
    let Some(root) = shs.first() else { return vec![] };
    let mut todo = vec![(root.path.clone(), String::new(), 0)];
    while let Some((p, suffix, depth)) = todo.pop() {
        inst.entry(p.clone()).or_default().push(suffix.clone());
        if depth > 16 { continue }
        let ks = kids.get(p.as_str()).cloned().unwrap_or_default();
        for (name, f) in &ks {
            let many = ks.iter().filter(|(_, g)| g == f).count() > 1 || !suffix.is_empty();
            todo.push((f.clone(), if many { format!("{suffix}_{name}") } else { String::new() }, depth + 1));
        }
    }
    let mut out = vec![];
    for sh in shs {
        let ps = altium_sheet(sh);
        let sfx = inst.get(&sh.path).cloned().unwrap_or_else(|| vec![String::new()]);
        let mut seen = std::collections::HashSet::new();
        for s in sfx { if !seen.insert(s.clone()) { continue } for p in &ps { let mut q = p.clone(); q.reference = format!("{}{s}", p.reference); out.push(q) } }
    }
    out
}
/// An Altium sheet's parts (altium::sch::parts): MPN and maker from Altium's usual parameter names; a part whose designator is unset
/// ("R?") or a graphic with none is left out, as KiCad leaves out its power symbols.
fn altium_sheet(sh: &Sheet) -> Vec<Part> {
    const MPN: [&str; 6] = ["Manufacturer Part Number", "Manufacturer Part Number 1", "MPN", "Part Number", "Mfr Part Number", "PartNumber"];
    const MFR: [&str; 5] = ["Manufacturer", "Manufacturer 1", "Manufacturer Name", "MFR", "Mfr"];
    let get = |fs: &[(String, String)], ks: &[&str]| ks.iter().find_map(|k| fs.iter().find(|(n, v)| n.eq_ignore_ascii_case(k) && !v.trim().is_empty() && !v.starts_with('=')).map(|(_, v)| v.trim().to_string())).unwrap_or_default();
    crate::files::altium::sch::parts(&sh.text).into_iter().filter(|p| !p.refdes.is_empty() && !p.refdes.ends_with('?')).map(|p| {
        let dnp = p.fields.iter().any(|(n, v)| (n.eq_ignore_ascii_case("DNP") || n.eq_ignore_ascii_case("Not Fitted")) && matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "yes" | "true" | "dnp"));
        Part { reference: p.refdes.clone(), value: p.value.clone(), footprint: p.footprint.clone(), mpn: get(&p.fields, &MPN), mfr: get(&p.fields, &MFR),
            fields: p.fields.iter().map(|(k, v)| Fld { k: k.clone(), v: v.clone() }).collect(), dnp, inbom: true, lib: p.lib_ref.clone(), sheet: sh.path.clone(), unit: 0 }
    }).collect()
}
/// Where each placed symbol is, by reference: its KIID and the instance's sheet path (KIIDs, "/<root>/<sheet>"), for findings that
/// name a symbol (a missing MPN) to be shown on it. The instances of `project` when a symbol has any, else all; symbols without an
/// `(instances ...)` block (single-sheet / KiCad 6 schematics) fall back to `(property "Reference" ...)` on the sheet's root path.
/// The first place of a reference wins (another unit of the same part is the same symbol for a marker's purpose).
pub fn places(project: &str, shs: &[Sheet]) -> std::collections::HashMap<String, (String, String)> {
    fn is_uuid(b: &[u8]) -> bool { b.len() >= 6 && &b[..5] == b"(uuid" && matches!(b[5], b' ' | b'\n' | b'\t' | b'\r') }
    let mut m = std::collections::HashMap::new();
    for sh in shs {
        let Some(fs) = forms(&sh.text) else { continue };
        let root_path = fs.iter().find(|f| is_uuid(f))
            .map(|f| parse(f).arg(0).to_string())
            .filter(|u| !u.is_empty())
            .map(|u| format!("/{u}"))
            .unwrap_or_default();
        for f in fs.into_iter().filter(|f| is_sym(f)) {
            let x = parse(f); let uuid = x.attr("uuid").to_string();
            if uuid.is_empty() || x.attr("lib_id").starts_with("power:") { continue }
            let i = x.get("instances"); let all: Vec<&Sx> = i.all("project").collect();
            let mine: Vec<&Sx> = all.iter().copied().filter(|p| p.arg(0) == project).collect();
            let mut has_inst = false;
            for q in (if mine.is_empty() { all } else { mine }).iter().flat_map(|p| p.all("path")) {
                has_inst = true;
                let r = q.attr("reference"); if r.is_empty() || r.starts_with('#') { continue }
                m.entry(r.to_string()).or_insert_with(|| (uuid.clone(), q.arg(0).to_string()));
            }
            if !has_inst {
                let r = x.all("property").find(|p| p.arg(0).eq_ignore_ascii_case("reference")).map(|p| p.arg(1)).unwrap_or("");
                if !r.is_empty() && !r.starts_with('#') {
                    m.entry(r.to_string()).or_insert_with(|| (uuid.clone(), root_path.clone()));
                }
            }
        }
    }
    m
}
/// Bom.parts: natural order, a multi-unit part once, parts KiCad leaves out of the BOM dropped; a reference two symbols share stays twice
pub fn parts(project: &str, shs: &[Sheet]) -> Vec<Part> {
    if shs.first().map_or(false, |s| crate::files::altium::is_cfb(&s.text)) { return fold(sorted(&altium_parts(shs))) }
    let ps: Vec<Part> = shs.iter().flat_map(|s| sheet(project, s)).filter(|p| p.inbom).collect();
    fold(sorted(&ps))
}

// BOM lines
fn cmp_key(a: &Part, b: &Part) -> Ordering { a.value.cmp(&b.value).then_with(|| a.footprint.cmp(&b.footprint)).then_with(|| a.mpn.cmp(&b.mpn)).then(a.dnp.cmp(&b.dnp)) }
fn line_of(p: &Part) -> Line { Line { refs: vec![p.reference.clone()], qty: 1, value: p.value.clone(), footprint: p.footprint.clone(), mpn: p.mpn.clone(), mfr: p.mfr.clone(), dnp: p.dnp } }
/// Bom.group: parts with the same value, footprint, MPN and DNP together, the lines by their first reference. The finished lines build
/// newest first, so lines whose first references compare equal ("R1", "R01") come out as Bom.group.go leaves them.
pub fn group(ps: &[Part]) -> Vec<Line> {
    let mut v = uniq(sorted(ps)); v.sort_by(|a, b| cmp_key(a, b).then_with(|| cmp_part(a, b)));
    let mut it = v.iter();
    let Some(p0) = it.next() else { return vec![] };
    let (mut cur, mut acc): (Line, Vec<Line>) = (line_of(p0), vec![]);
    for p in it {
        let same = cur.value == p.value && cur.footprint == p.footprint && cur.mpn == p.mpn && cur.dnp == p.dnp;
        if same { cur.refs.push(p.reference.clone()); cur.qty += 1 } else { acc.push(std::mem::replace(&mut cur, line_of(p))) }
    }
    acc.push(cur); acc.reverse();
    acc.sort_by(|a, b| cmp_ref(a.refs.first().map(String::as_str).unwrap_or(""), b.refs.first().map(String::as_str).unwrap_or("")));
    acc
}
/// Bom.qty.ok: every line's quantity is the number of its references
pub fn qty_ok(ls: &[Line]) -> bool { ls.iter().all(|l| l.qty == l.refs.len()) }

// Diff
fn dl(out: &mut Vec<Dl>, field: &str, was: &str, now: &str) { if was != now { out.push(Dl { field: field.into(), was: was.into(), now: now.into() }) } }
/// fields of the old part, then those only the new one has
fn fdiff(o: &[Fld], n: &[Fld], out: &mut Vec<Dl>) {
    for f in o { dl(out, &f.k, &f.v, get(n, &f.k)) }
    for f in n { if get(o, &f.k).is_empty() { out.push(Dl { field: f.k.clone(), was: String::new(), now: f.v.clone() }) } }
}
fn yes(b: bool) -> &'static str { if b { "yes" } else { "no" } }
fn yes_if(b: bool) -> &'static str { if b { "yes" } else { "" } }
/// Bom.changes
fn changes(o: &Part, n: &Part) -> Vec<Dl> {
    let mut v = vec![];
    dl(&mut v, "value", &o.value, &n.value); dl(&mut v, "footprint", &o.footprint, &n.footprint); dl(&mut v, "mpn", &o.mpn, &n.mpn); dl(&mut v, "mfr", &o.mfr, &n.mfr); dl(&mut v, "dnp", yes(o.dnp), yes(n.dnp));
    fdiff(&o.fields, &n.fields, &mut v); v
}
/// Bom.facts: what a part is, as deltas from nothing
fn facts(p: &Part) -> Vec<Dl> {
    let mut v = vec![];
    dl(&mut v, "value", "", &p.value); dl(&mut v, "footprint", "", &p.footprint); dl(&mut v, "mpn", "", &p.mpn); dl(&mut v, "mfr", "", &p.mfr); dl(&mut v, "dnp", "", yes_if(p.dnp));
    fdiff(&[], &p.fields, &mut v); v
}
/// Bom.diff: the changes from one BOM to another, by reference, in natural order
pub fn diff(old: &[Part], new: &[Part]) -> Vec<Chg> {
    let (os, ns) = (norm(old), norm(new));
    let (mut i, mut j, mut acc) = (0, 0, vec![]);
    while i < os.len() || j < ns.len() {
        let side = match (os.get(i), ns.get(j)) { (Some(o), Some(n)) => cmp_ref(&o.reference, &n.reference), (Some(_), None) => Ordering::Less, _ => Ordering::Greater };
        match side {
            Ordering::Equal => { let ds = changes(&os[i], &ns[j]); if !ds.is_empty() { acc.push(Chg { reference: os[i].reference.clone(), kind: "changed", deltas: ds }) } i += 1; j += 1 }
            Ordering::Less => { let ds = facts(&os[i]).into_iter().map(|d| Dl { field: d.field, was: d.now, now: d.was }).collect(); acc.push(Chg { reference: os[i].reference.clone(), kind: "removed", deltas: ds }); i += 1 }
            Ordering::Greater => { acc.push(Chg { reference: ns[j].reference.clone(), kind: "added", deltas: facts(&ns[j]) }); j += 1 }
        }
    }
    acc
}
fn count(kind: &str, cs: &[Chg]) -> usize { cs.iter().filter(|c| c.kind == kind).count() }

// Parts summary
/// Bom.label: a part as the buyer sees it: its MPN, else its value and footprint
fn label(p: &Part) -> String { if p.mpn.is_empty() { format!("{} {}", p.value, p.footprint) } else { p.mpn.clone() } }
/// Bom.tally: quantity of each part (by label), labels ascending
fn tally(ps: &[Part]) -> Vec<(String, usize)> {
    let mut ls: Vec<String> = uniq(sorted(ps)).iter().map(label).collect(); ls.sort();
    let mut o: Vec<(String, usize)> = vec![];
    for l in ls { match o.last_mut() { Some(t) if t.0 == l => t.1 += 1, _ => o.push((l, 1)) } }
    o
}
/// Bom.summary: each part's quantity in the old BOM and the new
pub fn summary(old: &[Part], new: &[Part]) -> Vec<Sum> {
    let (os, ns) = (tally(old), tally(new));
    let (mut i, mut j, mut acc) = (0, 0, vec![]);
    while i < os.len() || j < ns.len() {
        let side = match (os.get(i), ns.get(j)) { (Some(o), Some(n)) => o.0.cmp(&n.0), (Some(_), None) => Ordering::Less, _ => Ordering::Greater };
        match side {
            Ordering::Equal => { acc.push(Sum { part: os[i].0.clone(), was: os[i].1, now: ns[j].1 }); i += 1; j += 1 }
            Ordering::Less => { acc.push(Sum { part: os[i].0.clone(), was: os[i].1, now: 0 }); i += 1 }
            Ordering::Greater => { acc.push(Sum { part: ns[j].0.clone(), was: 0, now: ns[j].1 }); j += 1 }
        }
    }
    acc
}

// Rules
fn fnd(id: &'static str, sev: &'static str, r: &str, msg: &str) -> Fnd { Fnd { id, sev, reference: r.into(), msg: msg.into() } }
/// Bom.r.mpnfp: one MPN on parts of different footprints; a run's references newest first, the newest finished run first
fn mpnfp(ps: &[Part]) -> Vec<Fnd> {
    let mut v = uniq(sorted(ps)); v.sort_by(|a, b| a.mpn.cmp(&b.mpn).then_with(|| cmp_part(a, b)));
    let (mut mpn, mut fp, mut mixed, mut refs, mut out): (String, String, bool, Vec<String>, Vec<Fnd>) = (String::new(), String::new(), false, vec![], vec![]);
    fn flush(mixed: bool, refs: &[String], mpn: &str, out: Vec<Fnd>) -> Vec<Fnd> {
        if !mixed { return out }
        let mut o: Vec<Fnd> = refs.iter().rev().map(|r| fnd("bom_mpn_footprint", "error", r, &format!("MPN {mpn} is used with different footprints"))).collect();
        o.extend(out); o
    }
    for p in &v {
        if p.mpn.is_empty() { continue }
        if p.mpn == mpn { mixed = mixed || fp != p.footprint; refs.push(p.reference.clone()) }
        else { out = flush(mixed, &refs, &mpn, out); mpn = p.mpn.clone(); fp = p.footprint.clone(); mixed = false; refs = vec![p.reference.clone()] }
    }
    flush(mixed, &refs, &mpn, out)
}
/// Bom.rules: every finding of the design checks, over `parts`
pub fn rules(ps: &[Part]) -> Vec<Fnd> {
    let mut o = vec![];
    let (mut last, mut rep) = ("\0".to_string(), false);
    for p in sorted(ps) { let same = p.reference == last; if same && !rep { o.push(fnd("bom_duplicate_ref", "error", &p.reference, "reference used twice")) } rep = same; last = p.reference }
    for p in ps { if p.reference.is_empty() || p.reference.ends_with('?') { o.push(fnd("bom_unannotated", "error", &p.reference, "reference not annotated")) } }
    for p in ps { if p.footprint.is_empty() { o.push(fnd("bom_missing_footprint", "warning", &p.reference, "no footprint")) } }
    for p in ps { if p.value.is_empty() { o.push(fnd("bom_missing_value", "warning", &p.reference, "no value")) } }
    if ps.iter().any(|p| !p.mpn.is_empty()) { for p in ps { if p.inbom && p.mpn.is_empty() { o.push(fnd("bom_missing_mpn", "warning", &p.reference, "no MPN, though other parts have one")) } } }
    o.extend(mpnfp(ps)); o
}

// Output
/// Bom.q: a CSV cell, quoted when it holds a comma, a quote or a line break
pub fn q(s: &str) -> String { if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() } }
/// Bom.csv
pub fn csv(ls: &[Line]) -> String {
    let mut o = String::from("Reference,Qty,Value,Footprint,MPN,Manufacturer,DNP\n");
    for l in ls { o.push_str(&format!("{},{},{},{},{},{},{}\n", q(&l.refs.join(", ")), l.qty, q(&l.value), q(&l.footprint), q(&l.mpn), q(&l.mfr), yes_if(l.dnp))) }
    o
}
/// Bom.c: a Markdown table cell: a pipe as "/", line breaks flattened
pub fn c(s: &str) -> String { s.chars().filter(|c| *c != '\r').map(|c| match c { '|' => '/', '\n' => ' ', c => c }).collect() }
fn row(cs: &[&str]) -> String { let mut o = String::new(); for x in cs { o.push_str("| "); o.push_str(&c(x)); o.push(' ') } o.push_str("|\n"); o }
/// Bom.md: a BOM's lines as a GFM table; MPN, Manufacturer and DNP only when some line has one
pub fn md(ls: &[Line]) -> String {
    let (km, kf, kd) = (ls.iter().any(|l| !l.mpn.is_empty()), ls.iter().any(|l| !l.mfr.is_empty()), ls.iter().any(|l| l.dnp));
    let pick = |cs: [&str; 7]| -> String {
        let mut v: Vec<&str> = cs[..4].to_vec();
        if km { v.push(cs[4]) } if kf { v.push(cs[5]) } if kd { v.push(cs[6]) }
        row(&v)
    };
    let mut o = pick(["Reference", "Qty", "Value", "Footprint", "MPN", "Manufacturer", "DNP"]) + &pick(["---"; 7]);
    for l in ls { let (r, n) = (l.refs.join(", "), l.qty.to_string()); o.push_str(&pick([&r, &n, &l.value, &l.footprint, &l.mpn, &l.mfr, yes_if(l.dnp)])) }
    o
}
/// Bom.line: "3 added, 1 removed, 2 changed", or "No changes"
pub fn line(a: usize, r: usize, ch: usize) -> String { if a + r + ch == 0 { "No changes".into() } else { format!("{a} added, {r} removed, {ch} changed") } }
fn dls(ds: &[Dl], was: bool) -> String { ds.iter().filter_map(|d| { let v = if was { &d.was } else { &d.now }; if v.is_empty() { None } else { Some(format!("{}: {v}", d.field)) } }).collect::<Vec<_>>().join("; ") }
/// Bom.diff.md: the summary line, the changes by reference, and the parts whose quantity moved
pub fn diff_md(old: &[Part], new: &[Part]) -> String {
    let (cs, ss) = (diff(old, new), summary(old, new));
    if cs.is_empty() { return "No changes".into() }
    let mut o = format!("{}\n\n{}| --- | --- | --- | --- |\n", line(count("added", &cs), count("removed", &cs), count("changed", &cs)), row(&["Ref", "Change", "Was", "Now"]));
    for ch in &cs { o.push_str(&row(&[&ch.reference, ch.kind, &dls(&ch.deltas, true), &dls(&ch.deltas, false)])) }
    if ss.iter().any(|s| s.was != s.now) {
        o.push('\n'); o.push_str(&row(&["Part", "Was", "Now"])); o.push_str("| --- | --- | --- |\n");
        for s in ss.iter().filter(|s| s.was != s.now) { o.push_str(&row(&[&s.part, &s.was.to_string(), &s.now.to_string()])) }
    }
    o
}
/// Rvc.one: one BOM: how many parts in how many lines, the lines, what the BOM rules found
pub fn one(ps: &[Part]) -> String {
    if ps.is_empty() { return "No parts.".into() }
    let ls = group(ps); let fs = rules(ps);
    let found = if fs.is_empty() { String::new() } else { format!("\n\nChecks\n\n{}", fs.iter().map(|f| format!("- **{}** {} _({})_", f.reference, f.msg, f.sev)).collect::<Vec<_>>().join("\n")) };
    format!("{} parts in {} lines\n\n{}{found}", ps.len(), ls.len(), md(&ls))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mk(r: &str, v: &str, f: &str) -> Part { Part { reference: r.into(), value: v.into(), footprint: f.into(), mpn: String::new(), mfr: String::new(), fields: vec![], dnp: false, inbom: true, lib: String::new(), sheet: String::new(), unit: 1 } }
    /// Bom.sample
    fn sample() -> Vec<Part> { vec![mk("R2", "10k", "0603"), mk("R1", "10k", "0603"), mk("C1", "1u", "0402")] }
    #[test] fn bom_nat_c2_c10() { assert!(before("C2", "C10")) }
    #[test] fn bom_places_symbols_by_reference_with_their_instance_sheet() {
        let s = |u: &str, insts: &str| format!("(symbol (lib_id \"Device:R\") (at 0 0 0) (unit 1) (uuid \"{u}\") (property \"Reference\" \"R?\" (at 0 0 0)) (pin \"1\" (uuid \"p-{u}\")) (instances {insts}))");
        let sub = format!("(kicad_sch {} {})", s("u1", "(project \"a\" (path \"/r/s1\" (reference \"R5\") (unit 1)) (path \"/r/s2\" (reference \"R6\") (unit 1))) (project \"old\" (path \"/x\" (reference \"R9\") (unit 1)))"),
            s("u2", "(project \"a\" (path \"/r/s1\" (reference \"#PWR01\") (unit 1)))"));
        let m = places("a", &[Sheet { path: "sub.kicad_sch".into(), text: sub.into_bytes() }]);
        assert_eq!(m.get("R5"), Some(&("u1".to_string(), "/r/s1".to_string())));
        assert_eq!(m.get("R6"), Some(&("u1".to_string(), "/r/s2".to_string())), "a sheet used twice: each reference its own instance");
        assert!(m.get("R9").is_none() && m.get("#PWR01").is_none(), "another project's instances and power symbols are not placed");
    }
    #[test] fn bom_nat_r10_r2() { assert!(!before("R10", "R2")) }
    #[test] fn bom_diff_self() { assert!(diff(&sample(), &sample()).is_empty()) }
    #[test] fn bom_group_qty() { assert!(qty_ok(&group(&sample()))) }
    #[test] fn bom_group_csv() { assert_eq!(csv(&group(&sample())), "Reference,Qty,Value,Footprint,MPN,Manufacturer,DNP\nC1,1,1u,0402,,,\n\"R1, R2\",2,10k,0603,,,\n") }
    #[test] fn bom_csv_quote() { assert_eq!(q("a,b"), "\"a,b\"") }
    #[test] fn bom_csv_quote_inner() { assert_eq!(q("5\" x"), "\"5\"\" x\"") }
    #[test] fn bom_csv_plain() { assert_eq!(q("10k"), "10k") }
    #[test] fn bom_diff_line() { assert_eq!(line(3, 1, 2), "3 added, 1 removed, 2 changed") }
    #[test] fn bom_diff_md_none() { assert_eq!(diff_md(&sample(), &sample()), "No changes") }
    #[test] fn bom_md_pipe() { assert_eq!(c("a|b"), "a/b") }

    // the fixtures and the expected text are test/bom_test's
    fn symu(lib: &str, r: &str, v: &str, fp: &str, extra: &str, flags: &str, inst: &str, unit: &str) -> String {
        format!("(symbol (lib_id \"{lib}\") (at 10 10 0) (unit {unit}) {flags} (uuid \"u-{r}\") (property \"Reference\" \"{r}\" (at 0 0 0) (effects (font (size 1 1)))) (property \"Value\" \"{v}\" (at 0 0 0)) (property \"Footprint\" \"{fp}\" (at 0 0 0) (effects (hide yes))) (property \"Datasheet\" \"~\" (at 0 0 0)) {extra}{inst})\n")
    }
    fn sym(lib: &str, r: &str, v: &str, fp: &str, extra: &str, flags: &str, inst: &str) -> String { symu(lib, r, v, fp, extra, flags, inst, "1") }
    fn flags(dnp: &str) -> String { format!("(exclude_from_sim no) (in_bom yes) (on_board yes) (dnp {dnp})") }
    fn prop(k: &str, v: &str) -> String { format!("(property \"{k}\" \"{v}\" (at 0 0 0)) ") }
    fn r(rf: &str, v: &str, extra: &str, dnp: &str) -> String { sym("Device:R", rf, v, "Resistor_SMD:R_0603", extra, &flags(dnp), "") }
    fn sheet_of(path: &str, body: &str) -> Sheet {
        Sheet { path: path.into(), text: format!("(kicad_sch (version 20250114) (generator \"eeschema\") (uuid \"root\") (lib_symbols (symbol \"Device:R\" (property \"Reference\" \"R\" (at 0 0 0)) (symbol \"R_0_1\" (rectangle (start 0 0) (end 1 1))))) {body} (sheet_instances (path \"/\" (page \"1\"))))\n").into_bytes() }
    }
    fn u1() -> String { let (m, f) = (prop("MPN", "OPA2134"), flags("no")); sym("MCU:Dual", "U1", "OPA2", "Package_SO:SOIC-8", &m, &f, "") + &symu("MCU:Dual", "U1", "OPA2", "Package_SO:SOIC-8", &m, &f, "", "2") }
    fn pwr() -> String { let f = flags("no"); sym("power:GND", "#PWR01", "GND", "", "", &f, "") + &sym("Device:R", "#FLG02", "X", "", "", &f, "") }
    fn v1() -> String {
        r("R10", "22k", &prop("MPN", "RC-B"), "no") + &r("R2", "10k", &prop("MPN", "RC-A"), "no") + &r("R1", "10k", &prop("mpn", "RC-A"), "no") + &sym("Device:C", "C1", "100n", "Capacitor_SMD:C_0402", "", &flags("no"), "")
            + &sym("Device:LED", "D1", "LED", "LED_SMD:LED_0603", &(prop("Manufacturer", "Acme") + &prop("Datasheet", "x")), &flags("no"), "") + &u1() + &pwr()
    }
    fn v2() -> String {
        r("R10", "22k", &prop("MPN", "RC-B"), "yes") + &r("R2", "10k", &prop("MPN", "RC-A"), "no") + &r("R1", "4k7", &prop("MPN", "RC-C"), "no") + &sym("Device:C", "C2", "1u", "Capacitor_SMD:C_0603", "", &flags("no"), "")
            + &sym("Device:LED", "D1", "LED", "LED_SMD:LED_0603", &(prop("Manufacturer", "Acme") + &prop("LCSC", "C2286")), &flags("no"), "") + &u1() + &pwr()
    }
    fn p(body: &str) -> Vec<Part> { parts("", &[sheet_of("a.kicad_sch", body)]) }
    fn refs(ps: &[Part]) -> String { ps.iter().map(|x| format!("{} ", x.reference)).collect() }
    fn fnds(fs: &[Fnd]) -> String { fs.iter().map(|f| format!("{}/{}/{} ", f.id, f.sev, f.reference)).collect() }
    fn chg(cs: &[Chg]) -> String { cs.iter().map(|c| format!("{}:{}:{} ", c.reference, c.kind, c.deltas.iter().map(|d| format!("{}[{}>{}]", d.field, d.was, d.now)).collect::<String>())).collect() }
    #[test] fn parts_as_bom_test_says() {
        assert_eq!(refs(&p(&v1())), "C1 D1 R1 R2 R10 U1 ");
        let vals: String = p(&v1()).iter().map(|x| format!("{}={}/{}/{} ", x.reference, x.value, x.mpn, x.mfr)).collect();
        assert_eq!(vals, "C1=100n// D1=LED//Acme R1=10k/RC-A/ R2=10k/RC-A/ R10=22k/RC-B/ U1=OPA2/OPA2134/ ");
        assert_eq!(p(&v1()).iter().filter(|x| x.reference == "U1").count(), 1);
        let multi = sym("Device:R_Potentiometer", "RV?", "10k", "Potentiometer_THT:Pot", "", &flags("no"), "(instances (project \"main\" (path \"/a/b\" (reference \"RV201\") (unit 1)) (path \"/a/c\" (reference \"RV301\") (unit 1))) (project \"old\" (path \"/z\" (reference \"RV9\") (unit 1))))");
        assert_eq!(refs(&parts("main", &[sheet_of("m.kicad_sch", &multi)])), "RV201 RV301 "); assert_eq!(refs(&parts("", &[sheet_of("m.kicad_sch", &multi)])), "RV9 RV201 RV301 ");
        assert_eq!(refs(&parts("", &[sheet_of("a.kicad_sch", &r("R1", "1k", "", "no")), sheet_of("b.kicad_sch", &r("R2", "1k", "", "no"))])), "R1 R2 ");
        assert_eq!(refs(&p(&(sym("Mech:Hole", "H1", "M3", "", "", "(in_bom no) (dnp no)", "") + &r("R1", "1k", "", "no")))), "R1 ");
        assert!(before("C9", "R1"));
        assert_eq!(parts("", &[Sheet { path: "x".into(), text: b"(kicad_sch (symbol".to_vec() }]).len(), 0); // a file still being written
    }
    #[test] fn tables_as_bom_test_says() {
        assert_eq!(csv(&group(&p(&v1()))), "Reference,Qty,Value,Footprint,MPN,Manufacturer,DNP\nC1,1,100n,Capacitor_SMD:C_0402,,,\nD1,1,LED,LED_SMD:LED_0603,,Acme,\n\"R1, R2\",2,10k,Resistor_SMD:R_0603,RC-A,,\nR10,1,22k,Resistor_SMD:R_0603,RC-B,,\nU1,1,OPA2,Package_SO:SOIC-8,OPA2134,,\n");
        assert_eq!(md(&group(&p(&v2()))), "| Reference | Qty | Value | Footprint | MPN | Manufacturer | DNP |\n| --- | --- | --- | --- | --- | --- | --- |\n| C2 | 1 | 1u | Capacitor_SMD:C_0603 |  |  |  |\n| D1 | 1 | LED | LED_SMD:LED_0603 |  | Acme |  |\n| R1 | 1 | 4k7 | Resistor_SMD:R_0603 | RC-C |  |  |\n| R2 | 1 | 10k | Resistor_SMD:R_0603 | RC-A |  |  |\n| R10 | 1 | 22k | Resistor_SMD:R_0603 | RC-B |  | yes |\n| U1 | 1 | OPA2 | Package_SO:SOIC-8 | OPA2134 |  |  |\n");
        assert_eq!(md(&[Line { refs: vec!["R1".into()], qty: 1, value: "10k".into(), footprint: "R_0603".into(), mpn: String::new(), mfr: String::new(), dnp: false }]), "| Reference | Qty | Value | Footprint |\n| --- | --- | --- | --- |\n| R1 | 1 | 10k | R_0603 |\n");
    }
    #[test] fn diffs_as_bom_test_says() {
        let (a, b) = (p(&v1()), p(&v2())); let d = diff(&a, &b);
        assert_eq!(chg(&d), "C1:removed:value[100n>]footprint[Capacitor_SMD:C_0402>] C2:added:value[>1u]footprint[>Capacitor_SMD:C_0603] D1:changed:LCSC[>C2286] R1:changed:value[10k>4k7]mpn[RC-A>RC-C] R10:changed:dnp[no>yes] ");
        let sums: String = summary(&a, &b).iter().map(|s| format!("{}:{}>{} ", s.part, s.was, s.now)).collect();
        assert_eq!(sums, "100n Capacitor_SMD:C_0402:1>0 1u Capacitor_SMD:C_0603:0>1 LED LED_SMD:LED_0603:1>1 OPA2134:1>1 RC-A:2>1 RC-B:1>1 RC-C:0>1 ");
        assert_eq!(diff_md(&a, &b), "1 added, 1 removed, 3 changed\n\n| Ref | Change | Was | Now |\n| --- | --- | --- | --- |\n| C1 | removed | value: 100n; footprint: Capacitor_SMD:C_0402 |  |\n| C2 | added |  | value: 1u; footprint: Capacitor_SMD:C_0603 |\n| D1 | changed |  | LCSC: C2286 |\n| R1 | changed | value: 10k; mpn: RC-A | value: 4k7; mpn: RC-C |\n| R10 | changed | dnp: no | dnp: yes |\n\n| Part | Was | Now |\n| --- | --- | --- |\n| 100n Capacitor_SMD:C_0402 | 1 | 0 |\n| 1u Capacitor_SMD:C_0603 | 0 | 1 |\n| RC-A | 2 | 1 |\n| RC-C | 0 | 1 |\n");
        assert_eq!(diff_md(&a, &a), "No changes");
    }
    #[test] fn rules_as_bom_test_says() {
        let dup = r("R1", "1k", "", "no") + &r("R1", "2k", "", "no") + &r("R4?", "", "", "no") + &r("R5", "1k", &prop("MPN", "X1"), "yes") + &sym("Device:R", "R6", "1k", "Resistor_SMD:R_0402", &prop("MPN", "X1"), &flags("no"), "");
        assert_eq!(fnds(&rules(&parts("", &[sheet_of("d.kicad_sch", &dup)]))), "bom_duplicate_ref/error/R1 bom_unannotated/error/R4? bom_missing_value/warning/R4? bom_missing_mpn/warning/R1 bom_missing_mpn/warning/R1 bom_missing_mpn/warning/R4? bom_mpn_footprint/error/R6 bom_mpn_footprint/error/R5 ");
        assert_eq!(fnds(&rules(&p(&v1()))), "bom_missing_mpn/warning/C1 bom_missing_mpn/warning/D1 ");
        assert_eq!(fnds(&rules(&parts("", &[sheet_of("a.kicad_sch", &r("R1", "1k", "", "no")), sheet_of("b.kicad_sch", &r("R2", "1k", "", "no"))]))), "");
        assert_eq!(one(&[]), "No parts."); assert!(one(&p(&v1())).starts_with("6 parts in 5 lines\n\n| Reference | Qty |")); assert!(one(&p(&v1())).ends_with("\n\nChecks\n\n- **C1** no MPN, though other parts have one _(warning)_\n- **D1** no MPN, though other parts have one _(warning)_"));
    }
    #[test] fn numbers_of_any_size_order_exactly() {
        assert!(before("R99999999999999999999999999999999999998", "R99999999999999999999999999999999999999")); assert_eq!(cmp_ref("R007", "R7"), Ordering::Equal); assert!(before("R1", "R1a")); assert!(before("R", "R0") == false); assert_eq!(cmp_ref("R", "R0"), Ordering::Equal);
        assert!(before("µ2", "µ10"), "non-ASCII prefix splits on UTF-8 boundary cleanly");
        assert!(before("R1_2", "R1_10") || before("R1_10", "R1_2")); // deterministic suffix compare
        assert_eq!(num("", 1), 1);
        assert_eq!(num("bad", 1), 1);
        assert_eq!(num("2", 1), 2);
    }
    #[test] fn bom_places_falls_back_to_reference_property_without_instances() {
        let s = "(kicad_sch (version 20231120) (uuid \"root-uuid\") \
            (symbol (lib_id \"Device:R\") (at 0 0 0) (unit 1) (uuid \"u-r1\") (property \"Reference\" \"R1\" (at 0 0 0))) \
            (symbol (lib_id \"power:GND\") (at 0 0 0) (unit 1) (uuid \"u-gnd\") (property \"Reference\" \"GND1\" (at 0 0 0))) \
            (symbol (lib_id \"Device:R\") (at 0 0 0) (unit 1) (uuid \"u-pwr\") (property \"Reference\" \"#PWR01\" (at 0 0 0))))";
        let m = places("proj", &[Sheet { path: "single.kicad_sch".into(), text: s.as_bytes().to_vec() }]);
        assert_eq!(m.get("R1"), Some(&("u-r1".to_string(), "/root-uuid".to_string())));
        assert!(m.get("GND1").is_none(), "power:* symbols without instances are excluded");
        assert!(m.get("#PWR01").is_none(), "#* symbols without instances are excluded");
    }
}
