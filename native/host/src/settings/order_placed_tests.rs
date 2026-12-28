use super::*;
use serde_json::json;
use std::collections::HashMap;

fn put(p: impl AsRef<Path>, t: &str) { let p = p.as_ref(); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap() }
/// A part: reference, side, the board's attributes, the schematic's do-not-populate and in-parts-list marks.
pub type P<'a> = (&'a str, &'a str, &'a str, bool, bool);
pub const PLAIN: [P; 3] = [("R1", "F.Cu", "smd", false, true), ("R2", "F.Cu", "smd", false, true), ("R3", "B.Cu", "smd", false, true)];
/// R2 is marked in both.
pub const MARKED: [P; 3] = [("R1", "F.Cu", "smd", false, true), ("R2", "F.Cu", "smd dnp", true, true), ("R3", "B.Cu", "smd", false, true)];

/// A project as KiCad saves it: `ps` in a row on the board, and in its schematic.
pub fn project(dir: &Path, name: &str, ps: &[P]) {
    let u = |n: usize| format!("00000000-0000-4000-8000-{n:012}");
    let mut b = String::from("(kicad_pcb\n\t(version 20260206)\n\t(generator \"pcbnew\")\n\t(generator_version \"10.0\")\n\t(general\n\t\t(thickness 1.6)\n\t)\n\t(paper \"A4\")\n\t(layers\n\t\t(0 \"F.Cu\" signal)\n\t\t(2 \"B.Cu\" signal)\n\t\t(13 \"F.Paste\" user)\n\t\t(15 \"B.Paste\" user)\n\t\t(1 \"F.Mask\" user)\n\t\t(3 \"B.Mask\" user)\n\t\t(5 \"F.SilkS\" user)\n\t\t(7 \"B.SilkS\" user)\n\t\t(25 \"Edge.Cuts\" user)\n\t\t(35 \"F.Fab\" user)\n\t\t(33 \"B.Fab\" user)\n\t)\n");
    let fx = "(effects (font (size 1.27 1.27)))";
    let mut s = format!("(kicad_sch\n\t(version 20260306)\n\t(generator \"eeschema\")\n\t(generator_version \"10.0\")\n\t(uuid \"{}\")\n\t(paper \"A4\")\n\t(lib_symbols (symbol \"L:R\" (in_bom yes) (on_board yes) (property \"Reference\" \"R\" (at 0 2 0) {fx}) (property \"Value\" \"R\" (at 0 -2 0) {fx}) (symbol \"R_1_1\" (pin passive line (at -5.08 0 0) (length 2.54) (name \"1\" {fx}) (number \"1\" {fx})) (pin passive line (at 5.08 0 180) (length 2.54) (name \"2\" {fx}) (number \"2\" {fx})))))\n", u(9));
    for (i, (r, side, attr, dnp, bom)) in ps.iter().enumerate() {
        let f = &side[..1];
        b.push_str(&format!("\t(footprint \"L:P\"\n\t\t(layer \"{side}\")\n\t\t(uuid \"{}\")\n\t\t(at {} 20)\n\t\t(property \"Reference\" \"{r}\"\n\t\t\t(at 0 -3 0)\n\t\t\t(layer \"{f}.SilkS\")\n\t\t\t{fx}\n\t\t)\n\t\t(property \"Value\" \"10k, 1%\"\n\t\t\t(at 0 3 0)\n\t\t\t(layer \"{f}.Fab\")\n\t\t\t{fx}\n\t\t)\n\t\t(attr {attr})\n\t\t(pad \"1\" smd rect\n\t\t\t(at 0 0)\n\t\t\t(size 1 1)\n\t\t\t(layers \"{side}\" \"{f}.Mask\" \"{f}.Paste\")\n\t\t)\n\t)\n", u(100 + i), 25 + 15 * i));
        let yes = |v: bool| if v { "yes" } else { "no" }; let y = 25.4 * (i + 1) as f64;
        s.push_str(&format!("\t(symbol (lib_id \"L:R\") (at 50.8 {y:.2} 0) (unit 1) (in_bom {}) (on_board yes) (dnp {}) (uuid \"{}\") (property \"Reference\" \"{r}\" (at 50 {y:.2} 0) {fx}) (property \"Value\" \"10k, 1%\" (at 50 {y:.2} 0) {fx}) (property \"Footprint\" \"L:P\" (at 0 0 0) (hide yes) {fx}) (instances (project \"{name}\" (path \"/{}\" (reference \"{r}\") (unit 1)))))\n", yes(*bom), yes(*dnp), u(200 + i), u(9)));
    }
    b.push_str(")\n"); s.push_str("\t(sheet_instances (path \"/\" (page \"1\")))\n)\n");
    put(dir.join(format!("{name}.kicad_pcb")), &b); put(dir.join(format!("{name}.kicad_sch")), &s);
    put(dir.join(format!("{name}.kicad_pro")), &format!("{{\"meta\":{{\"filename\":\"{name}.kicad_pro\",\"version\":3}}}}"));
}
/// What kicad-cli answers for such a project: checked against the real one in `the_stand_in_answers_as_kicad_cli_does`.
pub fn answers(ps: &[P], args: &[&str]) -> String {
    if args[1] == "export" && args[2] == "pos" {
        let no = args.contains(&"--exclude-dnp");
        return std::iter::once("Ref,Val,Package,PosX,PosY,Rot,Side\n".to_string()).chain(ps.iter().enumerate().filter(|(_, p)| !p.2.contains("exclude_from_pos_files") && !(no && p.2.contains("dnp")))
            .map(|(i, p)| format!("\"{}\",\"10k, 1%\",\"P\",{:.6},-20.000000,0.000000,{}\n", p.0, (25 + 15 * i) as f64, if p.1 == "F.Cu" { "top" } else { "bottom" }))).collect()
    }
    let comps: String = ps.iter().map(|p| format!("    <comp ref=\"{}\">\n      <value>10k, 1%</value>\n{}{}    </comp>\n", p.0, if p.4 { "" } else { "      <property name=\"exclude_from_bom\"/>\n" }, if p.3 { "      <property name=\"dnp\"/>\n" } else { "" })).collect();
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<export version=\"E\">\n  <components>\n{comps}  </components>\n</export>\n")
}
const POS: &str = "Designator,Mid X,Mid Y,Rotation,Layer\nR1,25,-20,0,top\nR3,55,-20,0,bottom\n";
const BOM: &str = "Designator,Quantity,Value,Footprint,MPN,Manufacturer\n\"R1,R3\",2,\"10k, 1%\",P,MPN-A,X\n";
fn part(name: &str, assemble: Value) -> Value { json!({"name": name, "kind": "pcb", "qty": 5, "assemble": assemble, "files": {"gerbers": format!("{name}/gerbers"), "positions": format!("{name}/positions.csv"), "bom": format!("{name}/bom.csv")}}) }
/// One board `b` ordered with these files: what is said, and how many exports it took.
fn said(tag: &str, ps: &[P], pos: &str, bom: &str, assemble: Value) -> (Said, usize) {
    let t = crate::plat::tmp::dir(tag); project(&t, "b", ps); let o = t.join("mfg/1");
    put(o.join("b/positions.csv"), pos); put(o.join("b/bom.csv"), bom);
    let mut n = 0;
    let s = check(&t, &o, &json!({"parts": [part("b", assemble)]}), &mut |a, _| { n += 1; Ok(answers(ps, a)) });
    (s, n)
}

#[test] fn a_do_not_populate_part_in_the_placement_file_stops_the_order() {
    let (s, _) = said("pl-pos", &MARKED, &format!("{POS}R2,40,-20,0,top\n"), BOM, json!(2));
    assert_eq!(s.stops.len(), 1, "{s:?}"); assert!(s.stops[0].starts_with("b/positions.csv names R2 (row 4), marked do-not-populate in the design. Export this board's files again"), "{s:?}");
}
#[test] fn a_do_not_populate_part_in_the_parts_list_stops_the_order_however_it_is_written() {
    for row in ["\"R1,R2,R3\",3,\"10k, 1%\",P,MPN-A,X", "R1 R2 R3,3,10k,P,MPN-A,X", "R1-R3,3,10k,P,MPN-A,X"] {
        let (s, _) = said("pl-bom", &MARKED, POS, &format!("Designator,Quantity,Value,Footprint,MPN,Manufacturer\n{row}\n"), json!("2"));
        assert_eq!(s.stops.len(), 1, "{row}: {s:?}"); assert!(s.stops[0].starts_with("b/bom.csv names R2 (row 2)"), "{s:?}");
    }
    // KiCad's own list, its DNP column saying so: what reads that column is not known here
    let (s, _) = said("pl-bom2", &MARKED, POS, "\"Reference\",\"Value\",\"DNP\"\n\"R1\",\"10k\",\"\"\n\"R2\",\"10k\",\"DNP\"\n", json!(2));
    assert!(s.stops[0].starts_with("b/bom.csv names R2 (row 3)"), "{s:?}");
}
#[test] fn files_without_the_part_go_on() { assert_eq!(said("pl-ok", &MARKED, POS, BOM, json!(2)).0, Said::default()) }
#[test] fn a_file_that_cannot_be_read_stops_the_order_and_says_why() {
    for (pos, why) in [("", "it is empty"), ("R1,25,-20,0,top\n", "it has no Designator column"), ("Designator,Layer\n\"R1,top\n", "a quote in it is never closed")] {
        let (s, _) = said("pl-bad", &MARKED, pos, BOM, json!(2)); assert!(s.stops[0].starts_with("b/positions.csv could not be read: ") && s.stops[0].contains(why), "{s:?}");
    }
}
#[test] fn a_bare_board_and_a_project_without_such_parts_are_as_before() {
    for bare in [json!(0), json!("0"), Value::Null, json!(false)] { assert_eq!(said("pl-bare", &MARKED, "nothing", "nothing", bare), (Said::default(), 0)) }
    assert_eq!(said("pl-none", &PLAIN, "nothing", "nothing", json!(2)), (Said::default(), 0), "no export, and no file read");
}
#[test] fn the_schematic_and_the_board_disagreeing_stops_the_order() {
    let mut a = MARKED; a[1].2 = "smd"; let (s, _) = said("pl-dis1", &a, POS, BOM, json!(2));
    assert_eq!(s.stops.len(), 1); assert!(s.stops[0].contains("disagree about do-not-populate: R2 only in the schematic") && s.stops[0].contains("updated from the schematic"), "{s:?}");
    // excluded from the parts list as well: KiCad's parts list does not name it, its mark counts all the same
    a[1].4 = false; let (s, _) = said("pl-dis3", &a, POS, BOM, json!(2)); assert!(s.stops.len() == 1 && s.stops[0].contains("R2 only in the schematic"), "{s:?}");
    let mut b = MARKED; b[1].3 = false; let (s, _) = said("pl-dis2", &b, POS, BOM, json!(2)); assert!(s.stops[0].contains("R2 only on the board"), "{s:?}");
}
#[test] fn parts_kept_out_on_purpose_and_soldered_by_hand_never_stop_an_order() {
    // R2 marked; R4 not in placement files (in the parts list: by hand); R5 not in the parts list (placed); R6 in neither
    let ps = [MARKED[0], MARKED[1], MARKED[2], ("R4", "F.Cu", "smd exclude_from_pos_files", false, true), ("R5", "F.Cu", "smd exclude_from_bom", false, false), ("R6", "F.Cu", "smd exclude_from_pos_files exclude_from_bom", false, false)];
    let (s, _) = said("pl-excl", &ps, &format!("{POS}R5,85,-20,0,top\n"), &format!("{BOM}R4,1,10k,P,MPN-B,X\n"), json!(2));
    assert_eq!(s, Said { stops: vec![], notes: vec!["b: in the parts list with no position (to be soldered by hand?): R4".into()] });
    // marked, and kept out of placement files as well: the board's export says nothing of its mark, which is no disagreement
    let mut q = MARKED; q[1].2 = "smd exclude_from_pos_files dnp"; assert_eq!(said("pl-excl2", &q, POS, BOM, json!(2)).0, Said::default());
    let (s, _) = said("pl-miss", &MARKED, "Designator,Layer\nR1,top\n", BOM, json!(2)); assert_eq!(s, Said { stops: vec![], notes: vec!["b: on the board but not in the placement file: R3".into()] });
}
#[test] fn a_mark_that_no_export_shows_is_read_from_the_board() {
    // marked and excluded from position files: both placement exports leave it out
    let with = format!("{BOM}R2,1,10k,P,MPN-B,X\n"); let ps = |attr, dnp| { let mut p = MARKED; p[1].2 = attr; p[1].3 = dnp; p };
    let (s, _) = said("pl-hid1", &ps("smd exclude_from_pos_files dnp", false), POS, &with, json!(2)); assert!(s.stops.len() == 1 && s.stops[0].contains("disagree about do-not-populate: R2 only on the board"), "{s:?}");
    let (s, _) = said("pl-hid2", &ps("smd exclude_from_pos_files", true), POS, BOM, json!(2)); assert!(s.stops.len() == 1 && s.stops[0].contains("R2 only in the schematic"), "{s:?}");
    let (s, _) = said("pl-hid3", &ps("smd exclude_from_pos_files dnp", true), POS, &with, json!(2)); assert!(s.stops.len() == 1 && s.stops[0].starts_with("b/bom.csv names R2"), "{s:?}");
}
#[cfg(unix)]
#[test] fn a_kicad_cli_that_hangs_is_ended_and_stops_the_order() {
    let t = crate::plat::tmp::dir("pl-hang"); project(&t.join("x"), "one", &MARKED); project(&t.join("x"), "two", &MARKED); let o = t.join("mfg/1");
    for n in ["one", "two"] { put(o.join(n).join("positions.csv"), POS); put(o.join(n).join("bom.csv"), BOM); put(o.join(n).join("gerbers").join(format!("{n}-F_Cu.gtl")), "G04*") }
    let cli = t.join("kicad-cli"); crate::plat::tmp::exe(&cli, &format!("#!/bin/sh\necho $$ >> '{}'\nexec sleep 600\n", t.join("pids").display()));
    let from = Instant::now(); let s = check_with(&cli.to_string_lossy(), Duration::from_secs(5), &t.join("home"), &t, &o, &json!({"parts": [part("one", json!(2)), part("two", json!(2))]}));
    assert_eq!(s.stops.len(), 2, "{s:?}"); assert!(s.stops.iter().all(|x| x.contains("kicad-cli took longer than 5 s") && x.contains("nothing was sent")), "{s:?}");
    assert!(from.elapsed() < Duration::from_secs(300), "ended, not waited for"); let pids = std::fs::read_to_string(t.join("pids")).unwrap(); assert_eq!(pids.lines().count(), 1, "the second board does not wait for it again");
    assert_ne!(unsafe { libc::kill(pids.trim().parse().unwrap(), 0) }, 0, "the one it started is gone");
}
#[test] fn a_design_that_cannot_be_exported_stops_the_order() {
    let t = crate::plat::tmp::dir("pl-fail"); project(&t, "b", &MARKED); let o = t.join("mfg/1"); put(o.join("b/positions.csv"), POS); put(o.join("b/bom.csv"), BOM);
    let s = check_with("", LIMIT, &t.join("home"), &t, &o, &json!({"parts": [part("b", json!(2))]}));
    assert!(s.stops[0].contains("there is no kicad-cli to export with") && s.stops[0].contains("nothing was sent"), "{s:?}");
    std::fs::remove_file(t.join("b.kicad_pcb")).unwrap(); assert_eq!(check_with("", LIMIT, &t.join("home"), &t, &o, &json!({"parts": [part("b", json!(2))]})), Said::default(), "no KiCad board: nothing to hold the files against");
}
#[test] fn each_board_of_an_order_is_held_against_its_own_design() {
    let t = crate::plat::tmp::dir("pl-two"); project(&t.join("x"), "main", &MARKED); project(&t.join("y"), "main", &PLAIN); project(&t, "main-io", &PLAIN);
    for (d, n) in [("x", "X board"), ("y", "Y board")] { put(t.join(d).join("p.fab.json"), &json!({"kind": "pcb", "name": n}).to_string()) }
    let o = t.join("mfg/1"); let with = format!("{POS}R2,40,-20,0,top\n");
    for n in ["X board", "Y board", "IO", "What"] { put(o.join(n).join("positions.csv"), &with); put(o.join(n).join("bom.csv"), BOM) }
    for (n, f) in [("X board", "main-F_Cu.gtl"), ("Y board", "main-F_Cu.gtl"), ("IO", "main-io-F_Cu.gtl"), ("What", "top.gtl")] { put(o.join(n).join("gerbers").join(f), "G04*") }
    let mut of: HashMap<PathBuf, usize> = HashMap::new();
    let mut run = |n: &str| check(&t, &o, &json!({"parts": [part(n, json!(2))]}), &mut |a, f| { *of.entry(f.to_path_buf()).or_default() += 1; Ok(answers(&MARKED, a)) });
    assert!(run("X board").stops[0].starts_with("X board/positions.csv names R2")); assert_eq!(run("Y board"), Said::default()); assert_eq!(run("IO"), Said::default());
    assert!(run("What").stops[0].contains("cannot tell which of the project's boards"), "never a guess");
    assert!(of.keys().all(|f| f.starts_with(t.join("x"))), "{of:?}");
}
#[test] fn the_buy_skill_makes_the_placement_file_as_it_is_checked() {
    let t = include_str!("../../../../deploy/skills/backplane-buy/SKILL.md");
    assert!(t.contains(&format!("`kicad-cli {POSITIONS}`")) && t.contains("do-not-populate") && t.contains("`kicad-cli sch export bom --exclude-dnp`"));
}
/// A real kicad-cli: BP_TEST_KICAD_CLI, else the system's. On a busy computer it takes its time.
fn real_cli() -> Option<String> {
    let cli = std::env::var("BP_TEST_KICAD_CLI").unwrap_or("/usr/bin/kicad-cli".into());
    if Path::new(&cli).is_file() { Some(cli) } else { eprintln!("no kicad-cli here: not compared"); None }
}
const SLOW: Duration = Duration::from_secs(120);
#[test] fn a_sheet_marked_do_not_populate_marks_its_parts() {
    let Some(cli) = real_cli() else { return };
    let t = crate::plat::tmp::dir("pl-sheet"); project(&t, "b", &PLAIN); let o = t.join("mfg/1"); put(o.join("b/positions.csv"), POS); put(o.join("b/bom.csv"), BOM);
    let id = |n: usize| format!("00000000-0000-4000-8000-{n:012}"); let s = std::fs::read_to_string(t.join("b.kicad_sch")).unwrap(); let at = format!("(path \"/{}\"", id(9)); assert_eq!(s.matches(&at).count(), 3);
    // the three parts, none of them marked, in a sheet that is
    put(t.join("s.kicad_sch"), &s.replacen(&id(9), &id(7), 1).replace(&at, &format!("(path \"/{}/{}\"", id(9), id(8))).replace("\t(sheet_instances (path \"/\" (page \"1\")))\n", ""));
    let fx = "(effects (font (size 1.27 1.27)))";
    put(t.join("b.kicad_sch"), &format!("(kicad_sch\n\t(version 20260306)\n\t(generator \"eeschema\")\n\t(generator_version \"10.0\")\n\t(uuid \"{}\")\n\t(paper \"A4\")\n\t(lib_symbols)\n\t(sheet (at 100 50) (size 20 20) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp yes) (stroke (width 0.15) (type solid)) (fill (color 0 0 0 0)) (uuid \"{}\") (property \"Sheetname\" \"S\" (at 100 49 0) {fx}) (property \"Sheetfile\" \"s.kicad_sch\" (at 100 71 0) {fx}) (instances (project \"b\" (path \"/{}\" (page \"2\")))))\n\t(sheet_instances (path \"/\" (page \"1\")))\n)\n", id(9), id(8), id(9)));
    let s = check_with(&cli, SLOW, &t.join("home"), &t, &o, &json!({"parts": [part("b", json!(2))]}));
    assert!(s.stops.len() == 1 && s.stops[0].contains("R1, R2, R3 only in the schematic"), "{s:?}");
}
#[test] fn the_base_designs_mark_counts_and_not_a_variants() {
    let Some(cli) = real_cli() else { return };
    let t = crate::plat::tmp::dir("pl-var"); project(&t, "b", &MARKED); let o = t.join("mfg/1"); put(o.join("b/bom.csv"), BOM);
    // the variant marks R1 and fits R2, which the base design does not
    let mut s = std::fs::read_to_string(t.join("b.kicad_sch")).unwrap();
    for (r, v) in [("R1", "yes"), ("R2", "no")] { let a = format!("(reference \"{r}\") (unit 1)"); assert_eq!(s.matches(&a).count(), 1); s = s.replace(&a, &format!("{a} (variant (name \"Proto\") (dnp {v}))")); }
    put(t.join("b.kicad_sch"), &s); put(t.join("b.kicad_pro"), "{\"meta\":{\"filename\":\"b.kicad_pro\",\"version\":3},\"schematic\":{\"variants\":[{\"name\":\"Proto\",\"description\":\"\"}]}}");
    let mut with = |pos: &str| { put(o.join("b/positions.csv"), pos); check_with(&cli, SLOW, &t.join("home"), &t, &o, &json!({"parts": [part("b", json!(2))]})) };
    assert_eq!(with(POS), Said::default()); let s = with(&format!("{POS}R2,40,-20,0,top\n")); assert!(s.stops.len() == 1 && s.stops[0].starts_with("b/positions.csv names R2"), "{s:?}");
}
/// The stand-in above against a real kicad-cli, and the whole check with it.
#[test] fn the_stand_in_answers_as_kicad_cli_does() {
    let Some(cli) = real_cli() else { return };
    let ps = [MARKED[0], MARKED[1], MARKED[2], ("R4", "F.Cu", "smd exclude_from_pos_files", false, true), ("R5", "F.Cu", "smd exclude_from_bom", false, false), ("R6", "F.Cu", "smd dnp exclude_from_bom", true, false)];
    let t = crate::plat::tmp::dir("pl-real"); project(&t, "b", &ps); let o = t.join("mfg/1"); let m = json!({"parts": [part("b", json!(2))]});
    put(o.join("b/positions.csv"), &format!("{POS}R5,85,-20,0,top\n")); put(o.join("b/bom.csv"), BOM);
    let d = |export: &mut dyn FnMut(&[&str], &Path) -> Result<String, String>| { let d = design(&t.join("b.kicad_pcb"), &t.join("b.kicad_sch"), export).unwrap(); (d.placed, d.marked, d.plain, d.sch) };
    let real = d(&mut |a, f| { let out = t.join("o.csv"); let r = crate::proc::std_cmd(crate::proc::Kind::Local, &cli).args(a).arg("-o").arg(&out).arg(f).output().unwrap(); assert!(r.status.success(), "{a:?}: {}", String::from_utf8_lossy(&r.stderr)); Ok(std::fs::read_to_string(&out).unwrap()) });
    assert_eq!(real, d(&mut |a, _| Ok(answers(&ps, a))));
    assert_eq!(check_with(&cli, SLOW, &t.join("home"), &t, &o, &m), Said::default());
    put(o.join("b/positions.csv"), &format!("{POS}R2,40,-20,0,top\n")); assert!(check_with(&cli, SLOW, &t.join("home"), &t, &o, &m).stops[0].starts_with("b/positions.csv names R2"));
    assert!(std::fs::read_dir(t.join("home/cache/order")).unwrap().next().is_none(), "its exports are removed");
}
#[test] fn a_field_that_somebody_named_dnp_is_no_mark() {
    let x = "<export><comp ref=\"R1\"><fields><field name=\"dnp\">no</field></fields><property name=\"dnp\" value=\"no\"/><property name=\"DNP\" value=\"\"/></comp><comp ref=\"R&amp;2\"><property name=\"dnp\"/></comp></export>";
    let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Refs>(); assert_eq!(marks_in(x), (set(&["R1", "R&2"]), set(&["R&2"])));
}
#[test] fn a_csv_is_read_with_its_quotes() {
    let v = |t: &str| csv_rows(t).unwrap();
    assert_eq!(v("\u{feff}a,\"b, \"\"c\"\"\nd\",e\r\n\r\n,,\n1,2,3"), [["a", "b, \"c\"\nd", "e"], ["1", "2", "3"]]);
    assert_eq!((csv_rows("a,\"b"), v("")), (None, Vec::<Vec<String>>::new()));
    assert_eq!(csv_refs("R1, R2;C3  D4-D6 X-1 R9-R7 R1-C3"), ["R1", "R2", "C3", "D4", "D5", "D6", "X-1", "R9-R7", "R1-C3"]);
    use crate::settings::order_view::sides_in_csv;
    assert_eq!(sides_in_csv("Ref,Val,Side\n\"R1\",\"10k, 1%\",bottom\n"), "Bottom side"); assert_eq!(sides_in_csv("Designator,Layer\nR1,F.Cu\nR2,B.Cu\n"), "Both sides"); assert_eq!(sides_in_csv("Designator\nR1\n"), "");
}
