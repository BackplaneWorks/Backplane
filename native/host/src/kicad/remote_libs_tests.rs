use super::*;

const SYM: &str = r#"(kicad_symbol_lib (version 20231120) (generator "x")
  (symbol "R" (in_bom yes) (on_board yes)
    (property "Reference" "R" (at 0 2.54 0) (effects (font (size 1.27 1.27))))
    (property "Value" "R" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))
    (symbol "R_0_1" (rectangle (start -1 1) (end 1 -1) (stroke (width 0) (type default)) (fill (type none))))
    (symbol "R_1_1" (pin passive line (at 0 3.81 270) (length 1.27) (name "a \"b\"") (number "1")))))"#;
const MOD: &str = r#"(footprint "R_0402" (version 20240108) (generator "x") (layer "F.Cu")
  (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu"))
  (model "C:/Users/author/r.step" (offset (xyz 0 0 1)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 90))))"#;

fn part(n: &str) -> RemotePart {
    RemotePart { part_number: n.into(), mpn: format!("MPN-{n}"), value: "10k".into(), version: 3, lifecycle: "released".into(), in_bom: true, on_board: true, symbol: Some(SYM.into()), footprint: Some(MOD.into()), ..Default::default() }
}

#[test]
fn a_part_is_one_symbol_named_by_its_number_with_the_company_fields() {
    let mut p = part("ACME/R 1");
    p.attributes.insert("Tolerance".into(), "1%".into());
    p.attributes.insert("mpn".into(), "someone else's".into());
    p.in_bom = false;
    let b = build("acme-parts", &[p]);
    let lib = whole(&b.symbols, &["kicad_symbol_lib"]).unwrap();
    let s = lib.get("symbol");
    assert_eq!(s.arg(0), "ACME_R_1");
    assert_eq!(s.all("symbol").map(|u| u.arg(0).to_string()).collect::<Vec<_>>(), ["ACME_R_1_0_1", "ACME_R_1_1_1"]);
    let prop = |n: &str| s.all("property").filter(|p| p.arg(0) == n).map(|p| p.arg(1).to_string()).collect::<Vec<_>>();
    assert_eq!(prop("MPN"), ["MPN-ACME/R 1"]);
    assert_eq!(prop("mpn"), Vec::<String>::new(), "an attribute does not shadow a company field");
    assert_eq!((prop("Value"), prop("Internal_PN"), prop("Library_Version"), prop("Tolerance")), (vec!["10k".into()], vec!["ACME/R 1".into()], vec!["3".into()], vec!["1%".into()]));
    assert_eq!(prop("Footprint"), ["acme-parts:R_0402"]);
    assert_eq!(s.attr("in_bom"), "no");
    assert!(b.symbols.contains(r#"(name "a \"b\"")"#), "text with quotes stays text");
    assert_eq!(b.placed[0], Placed { symbol: "acme-parts:ACME_R_1".into(), footprint: "acme-parts:R_0402".into(), model: true, problem: String::new() });
}

#[test]
fn names_do_not_depend_on_the_order_parts_arrive() {
    let (a, mut b) = (part("A"), part("B"));
    b.footprint = Some(MOD.replace("(size 1 1)", "(size 2 2)"));
    let c = part("C");
    let one = build("n", &[a.clone(), b.clone(), c.clone()]);
    let two = build("n", &[c, b, a]);
    assert_eq!((&one.symbols, &one.footprints), (&two.symbols, &two.footprints));
    assert_eq!(one.footprints.keys().collect::<Vec<_>>(), ["R_0402", "R_0402_B"]);
    assert_eq!(one.placed.iter().map(|p| p.footprint.as_str()).collect::<Vec<_>>(), ["n:R_0402", "n:R_0402_B", "n:R_0402"], "the same footprint is there once");
}

#[test]
fn a_symbol_that_extends_another_arrives_whole() {
    let src = SYM.trim_end().strip_suffix(')').unwrap().to_string() + r#"(symbol "R_Small" (extends "R") (property "Value" "small" (at 0 0 0)) (property "Extra" "e" (at 0 0 0))))"#;
    let mut p = part("X");
    p.symbol = Some(src);
    let b = build("n", &[p]);
    let lib = whole(&b.symbols, &["kicad_symbol_lib"]).unwrap();
    assert_eq!(lib.all("symbol").count(), 1);
    let s = lib.get("symbol");
    assert_eq!((s.attr("extends"), s.all("symbol").count()), ("", 2));
    assert!(s.all("property").any(|p| p.arg(0) == "Extra"));
}

#[test]
fn a_bad_file_costs_that_part_only_and_says_why() {
    let (mut a, mut b, good) = (part("A"), part("B"), part("C"));
    a.symbol = Some("(kicad_symbol_lib (symbol".into());
    b.symbol = None; b.footprint = None; b.footprint_ref = "Package_SO:SOIC-8".into();
    let out = build("n", &[a, b, good]);
    assert_eq!(out.placed[0].problem, "its symbol file cannot be read");
    assert_eq!((out.placed[1].problem.as_str(), out.placed[1].footprint.as_str()), ("it has no symbol file", "Package_SO:SOIC-8"));
    assert_eq!(out.placed[2].symbol, "n:C");
    assert!(whole(&out.symbols, &["kicad_symbol_lib"]).is_some());
}

#[test]
fn the_model_travels_inside_the_footprint_and_keeps_its_place() {
    let step = "ISO-10303-21;\n".repeat(20_000).into_bytes();
    let mut p = part("A");
    p.model = Some(("r 0402.step".into(), step.clone()));
    let b = build("n", &[p]);
    let t = &b.footprints["R_0402"];
    assert!(!t.contains("C:/Users"));
    let x = whole(t, &["footprint"]).unwrap();
    assert_eq!(x.get("model").arg(0), "kicad-embed://r_0402.step");
    assert_eq!(x.get("model").get("rotate").get("xyz").arg(2), "90");
    let f = x.get("embedded_files").get("file");
    assert_eq!((f.attr("name"), f.attr("checksum").len()), ("r_0402.step", 64));
    let data: String = f.get("data").args().iter().map(|a| a.text()).collect::<String>().replace('|', "");
    use base64::Engine;
    let z = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
    assert!(z.len() < step.len() / 10, "it is compressed");
    assert_eq!(z[4] >> 6, 2);
    assert_eq!(u32::from_le_bytes(z[6..10].try_into().unwrap()) as usize, step.len(), "KiCad needs the size in the frame");
    let mut back = vec![];
    std::io::Read::read_to_end(&mut ruzstd::decoding::StreamingDecoder::new(&z[..]).unwrap(), &mut back).unwrap();
    assert_eq!(back, step);
}

#[test]
fn a_sync_without_changes_writes_nothing_and_a_gone_part_goes() {
    let d = crate::plat::tmp::dir("remote-libs-write");
    let mut b2 = part("B");
    b2.footprint = Some(MOD.replace("R_0402", "R_0603"));
    let two = build("n", &[part("A"), b2]);
    assert!(write(&d, "n", &two).unwrap());
    assert!(!write(&d, "n", &two).unwrap());
    assert!(write(&d, "n", &build("n", &[part("A")])).unwrap());
    let left: Vec<String> = std::fs::read_dir(footprint_dir(&d, "n")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert_eq!(left, ["R_0402.kicad_mod"]);
}

#[test]
fn the_tables_keep_the_persons_rows_and_choices() {
    let d = crate::plat::tmp::dir("remote-libs-tables");
    let (home, tables, dir) = (d.join("hub"), d.join("kicad/10.99"), d.join("lib"));
    std::fs::create_dir_all(&tables).unwrap();
    assert_eq!(add_rows(&tables, &home, &dir, "acme-parts", "Acme", false, false), Ok(InKicad::NoKicad));
    let mine = |h: &str| format!("({h}\n\t(version 7)\n\t(lib (name \"mine\")(type \"KiCad\")(uri \"/mine\")(options \"\")(descr \"\"))\n)\n");
    for k in [TableKind::Symbol, TableKind::Footprint] { std::fs::write(tables.join(k.filename()), mine(k.head())).unwrap() }
    let names = |k: TableKind| libtables::parse_rows(&std::fs::read_to_string(tables.join(k.filename())).unwrap(), k.head()).unwrap().into_iter().map(|r| r.name).collect::<Vec<_>>();
    assert_eq!(add_rows(&tables, &home, &dir, "acme-parts", "Acme", false, false), Ok(InKicad::Yes));
    assert_eq!(names(TableKind::Symbol), ["mine", "acme-parts"]);
    assert_eq!(add_rows(&tables, &home, &dir, "acme-parts", "Acme", true, false), Ok(InKicad::Yes), "twice is once");
    // the person takes it out of one table: it stays out until they ask
    let k = TableKind::Footprint;
    std::fs::write(tables.join(k.filename()), mine(k.head())).unwrap();
    assert_eq!(add_rows(&tables, &home, &dir, "acme-parts", "Acme", true, false), Ok(InKicad::Removed));
    assert_eq!(add_rows(&tables, &home, &dir, "acme-parts", "Acme", true, true), Ok(InKicad::Yes));
    remove_rows(&tables, &home, &dir, "acme-parts").unwrap();
    for k in [TableKind::Symbol, k] { assert_eq!(std::fs::read_to_string(tables.join(k.filename())).unwrap(), mine(k.head()), "as it was before") }
    // a library of theirs with this name is theirs
    std::fs::write(tables.join(k.filename()), mine(k.head()).replace("\"mine\"", "\"acme-parts\"")).unwrap();
    assert_eq!(add_rows(&tables, &home, &dir, "acme-parts", "Acme", false, true), Ok(InKicad::NameTaken));
    remove_rows(&tables, &home, &dir, "acme-parts").unwrap();
    assert_eq!(names(k), ["acme-parts"]);
}

#[test]
fn names_are_safe_as_files_everywhere() {
    for (raw, want) in [("../../etc", "_.._etc"), ("a:b/c\\d", "a_b_c_d"), ("", "_"), ("con.x", "_con.x"), ("RP2350A", "RP2350A")] { assert_eq!(plain_name(raw), want, "{raw}") }
}
