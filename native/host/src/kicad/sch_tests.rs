//! Schematic capture (sch_sym, sch_audit, sch_plan, sch_tool) on a small symbol library written here: no KiCad, no network.
use super::sch_audit as au;
use super::sch_plan::{self as sp, Plan};
use super::sch_sym::{self as ss, Libs};
use super::sch_tool as st;
use serde_json::{json, Value};

const FONT: &str = "(effects (font (size 1.27 1.27)))";
fn prop(name: &str, value: &str, x: f64, y: f64, hide: bool) -> String { format!("(property \"{name}\" \"{value}\" (at {x} {y} 0) {}{FONT})", if hide { "(hide yes) " } else { "" }) }
fn pin(kind: &str, number: &str, name: &str, x: f64, y: f64, angle: i32, length: f64) -> String { format!("(pin {kind} line (at {x} {y} {angle}) (length {length}) (name \"{name}\" {FONT}) (number \"{number}\" {FONT}))") }
fn symbol(name: &str, refd: &str, body: Option<(f64, f64, f64, f64)>, units: &[(u32, Vec<String>)], power: bool) -> String {
    let vat = if !power { (3.81, 6.35) } else if name == "GND" { (0.0, -3.81) } else { (0.0, 3.81) };
    let mut out = vec![format!("(symbol \"{name}\""), if power { "(power global)".into() } else { String::new() }, prop("Reference", refd, -3.81, 6.35, power), prop("Value", name, vat.0, vat.1, false), prop("Footprint", "", 0.0, 0.0, true)];
    if let Some(b) = body { out.push(format!("(symbol \"{name}_0_1\" (rectangle (start {} {}) (end {} {}) (stroke (width 0.254) (type default)) (fill (type none))))", b.0, b.1, b.2, b.3)) }
    for (u, pins) in units { out.push(format!("(symbol \"{name}_{u}_1\" {})", pins.join(" "))) }
    out.join(" ") + ")"
}
fn library(symbols: &[String]) -> String { format!("(kicad_symbol_lib\n\t(version 20251024)\n\t(generator \"test\")\n\t{}\n)\n", symbols.join("\n\t")) }
fn two(name: &str, refd: &str) -> String { symbol(name, refd, Some((-0.762, 1.778, 0.762, -1.778)), &[(1, vec![pin("passive", "1", "", 0.0, 2.54, 270, 0.762), pin("passive", "2", "", 0.0, -2.54, 90, 0.762)])], false) }

/// A folder holding the libraries T and power, and a fresh folder per plan.
fn libdir() -> crate::plat::tmp::TempDir {
    let d = crate::plat::tmp::dir("sch-test");
    write_libs(&d); d
}
/// The test libraries T (R, C, REG, DUAL, HDR) and power (GND, +5V, +3V3, VDD, PWR_FLAG) written into `d`.
pub(crate) fn write_libs(d: &std::path::Path) {
    std::fs::create_dir_all(d).unwrap();
    let t = library(&[two("R", "R"), two("C", "C"),
        symbol("REG", "U", Some((-5.08, 5.08, 5.08, -5.08)), &[(1, vec![pin("power_in", "1", "VIN", -7.62, 2.54, 0, 2.54), pin("bidirectional", "4", "MODE", -7.62, -2.54, 0, 2.54), pin("power_out", "3", "VOUT", 7.62, 2.54, 180, 2.54), pin("power_in", "2", "GND", 0.0, -7.62, 90, 2.54)])], false),
        symbol("DUAL", "U", None, &[(1, vec![pin("input", "1", "A", -5.08, 0.0, 0, 2.54), pin("output", "2", "Y", 5.08, 0.0, 180, 2.54)]), (2, vec![pin("input", "3", "A", -5.08, 0.0, 0, 2.54), pin("output", "4", "Y", 5.08, 0.0, 180, 2.54)]),
            (3, vec![pin("power_in", "8", "V+", 0.0, 5.08, 270, 2.54), pin("power_in", "5", "V-", 0.0, -5.08, 90, 2.54)])], false),
        symbol("HDR", "J", Some((-1.27, 3.81, 1.27, -3.81)), &[(1, vec![pin("passive", "1", "P1", -5.08, 2.54, 0, 2.54), pin("passive", "2", "P2", -5.08, 0.0, 0, 2.54), pin("passive", "3", "P3", -5.08, -2.54, 0, 2.54)])], false)]);
    std::fs::write(d.join("T.kicad_sym"), t).unwrap();
    let p: Vec<String> = ["GND", "+5V", "+3V3", "VDD", "PWR_FLAG"].iter().map(|n| symbol(n, "#PWR", None, &[(1, vec![pin(if *n != "PWR_FLAG" { "power_in" } else { "power_out" }, "1", n, 0.0, 0.0, if *n != "GND" { 90 } else { 270 }, 0.0)])], true)).collect();
    std::fs::write(d.join("power.kicad_sym"), library(&p)).unwrap();
}
fn libs(d: &std::path::Path) -> Libs { Libs::installed_only(&[d.to_path_buf()]) }

/// A regulator between two capacitors; its MODE pin goes to the header through a label, or (strap) straight to a rail.
pub(crate) fn reg_block(flags: bool, strap: Option<&str>) -> Value {
    let mut b = json!({"title": "Regulator", "color": "red",
        "parts": [{"ref": "U1", "lib": "T:REG", "value": "REG", "at": [0, 0], "fp": "F:REG", "mpn": "REG-1"},
                  {"ref": "C1", "lib": "T:C", "value": "1uF", "at": [-28, 2], "fp": "F:C", "mpn": "C-1"},
                  {"ref": "C2", "lib": "T:C", "value": "1uF", "at": [16, 2], "fp": "F:C", "mpn": "C-1"}],
        "wires": [["C1.1", [-28, -2], "U1.1"], ["U1.3", [16, -2], "C2.1"], ["C2.2", [30, 4]]],
        "power": [{"at": [-28, -2], "net": "+5V"}, {"at": [16, -2], "net": "+3V3"}, {"pin": "C1.2", "net": "GND"}, {"pin": "C2.2", "net": "GND"}, {"pin": "U1.2", "net": "GND"}],
        "labels": [], "flags": if flags { json!([[-18, -2], [30, 4]]) } else { json!([]) }});
    match strap { Some(s) => { b["wires"].as_array_mut().unwrap().push(json!(["U1.4", [-10, 2], [-10, 8]])); b["power"].as_array_mut().unwrap().push(json!({"at": [-10, 8], "net": s})) }
        None => b["labels"].as_array_mut().unwrap().push(json!({"pin": "U1.4", "net": "MODE_SEL"})) }
    b
}
pub(crate) fn hdr_block() -> Value {
    json!({"title": "Header", "color": "green", "parts": [{"ref": "J1", "lib": "T:HDR", "value": "IO", "at": [0, 0], "fp": "F:HDR", "mpn": "H-1"}],
        "labels": {"J1.1": "MODE_SEL"}, "power": [{"pin": "J1.3", "net": "GND", "stub": 4}], "nc": ["J1.2"]})
}
fn plan(blocks: Vec<Value>, more: Value) -> Value {
    let mut p = json!({"path": "/home/user/x/x.kicad_sch", "paper": "auto", "title": "t", "blocks": blocks});
    for (k, v) in more.as_object().unwrap() { p[k] = v.clone() }
    p
}
fn kinds(l: &Libs, data: &Value, expect: Option<&[(String, Vec<String>)]>) -> (Vec<String>, std::collections::BTreeMap<String, Vec<String>>) {
    let mut p = Plan::new(data, l, false); let (f, nets) = sp::findings(&mut p, expect, false);
    let mut k: Vec<String> = f.iter().filter(|x| !x.advice).map(|x| x.kind.clone()).collect(); k.sort(); k.dedup(); (k, nets)
}

#[test] fn transforms_match_kicad() {
    // a library point (y up) to a sheet offset (y down): rotation counter-clockwise first, then mirror in sheet space
    let cases = [
        (0, "", (1.0, -2.0)), (90, "", (-2.0, -1.0)), (180, "", (-1.0, 2.0)), (270, "", (2.0, 1.0)),
        (0, "x", (1.0, 2.0)), (90, "x", (-2.0, 1.0)), (180, "x", (-1.0, -2.0)), (270, "x", (2.0, -1.0)),
        (0, "y", (-1.0, -2.0)), (90, "y", (2.0, -1.0)), (180, "y", (1.0, 2.0)), (270, "y", (-2.0, 1.0)),
    ];
    for (rot, mir, exp) in cases {
        assert_eq!(ss::xf((1.0, 2.0), rot, mir), exp, "rot={rot} mir={mir:?}");
    }
    // Issue #3312: Transistor_FET:AO3401A at rot=270 + (mirror x)
    assert_eq!(ss::xf((-5.08, 0.0), 270, "x"), (0.0, 5.08));
    assert_eq!(ss::xf((2.54, -5.08), 270, "x"), (-5.08, -2.54));
    assert_eq!(ss::xf((2.54, 5.08), 270, "x"), (5.08, -2.54));
    assert_eq!((ss::side_of((1, 0), 270, "x"), ss::side_of((0, 1), 270, "x"), ss::side_of((0, -1), 270, "x")), ("bottom", "left", "right"));
    assert_eq!((ss::side_of((1, 0), 0, ""), ss::side_of((1, 0), 90, ""), ss::side_of((1, 0), 180, ""), ss::side_of((0, -1), 0, "")), ("left", "bottom", "right", "top"));

    // Verify sch_audit field boxes (hj + vj) across all 48 symbol rot x mirror x stored field angles (0/90/180/270).
    for rot in [0i64, 90, 180, 270] {
        for mir in ["", "x", "y"] {
            let mf = if mir.is_empty() { String::new() } else { format!("(mirror {mir})") };
            let sch = format!(r#"(kicad_sch (paper "A4") (lib_symbols (symbol "T:A" (symbol "A_1_1" (pin passive line (at 0 0 0) (length 0) (name "1") (number "1")))))
                (symbol (lib_id "T:A") (at 100 100 {rot}) {mf} (unit 1)
                    (property "Reference" "QQQQ" (at 130 90 0) (effects (font (size 1.27 1.27)) (justify left top)))
                    (property "Value" "VVVV" (at 130 110 90) (effects (font (size 1.27 1.27)) (justify left top)))
                    (property "P180" "PPPP" (at 130 120 180) (effects (font (size 1.27 1.27)) (justify left top)))
                    (property "P270" "RRRR" (at 130 130 270) (effects (font (size 1.27 1.27)) (justify left top)))
                ))"#);
            let m = au::sheet("t.kicad_sch", sch.as_bytes());
            for (name, anchor, fang) in [("Reference", (130.0, 90.0), 0i64), ("Value", (130.0, 110.0), 90), ("P180", (130.0, 120.0), 180), ("P270", (130.0, 130.0), 270)] {
                let t = m.texts.iter().find(|t| t.name == name).expect("field text");
                let c = t.bx.centre();
                let (dx, dy) = (c.0 - anchor.0, c.1 - anchor.1);
                // Local left-top offset in sheet-like frame before symbol transform: (+1, +0.3), rotated CCW by fang, then transformed by S*R(rot).
                let (lx, ly) = match fang { 90 => (0.3, -1.0), 180 => (-1.0, -0.3), 270 => (-0.3, 1.0), _ => (1.0, 0.3) };
                let (ex, ey) = ss::xf((lx, -ly), rot, mir);
                assert!(dx * ex > 0.0 && dy * ey > 0.0, "rot={rot} mir={mir:?} field {name}({fang}): got=({dx:.2},{dy:.2}) exp=({ex:.2},{ey:.2})");
            }
        }
    }
}

#[test] fn a_good_plan_is_clean_and_blocks_join_through_local_labels() {
    let d = libdir(); let l = libs(&d);
    let data = plan(vec![reg_block(true, None), hdr_block()], json!({"netclasses": [{"name": "Power", "color": "red", "nets": ["+3V3", "+5V"]}], "notes": ["1. A note."]}));
    let (k, nets) = kinds(&l, &data, None);
    assert_eq!(k, Vec::<String>::new());
    assert_eq!(nets["MODE_SEL"], vec!["J1.1", "U1.4"]);
    let p = Plan::new(&data, &l, false);
    assert_eq!(p.m.labels.iter().filter(|x| x.text == "MODE_SEL").map(|x| x.kind).collect::<Vec<_>>(), ["label", "label"]);
}

#[test] fn a_plan_cannot_request_global_labels_even_with_force() {
    let d = libdir(); let l = libs(&d);
    let mut data = plan(vec![reg_block(true, None), hdr_block()], json!({}));
    data["blocks"][0]["labels"][0]["global"] = json!(false);
    assert!(kinds(&l, &data, None).0.is_empty());
    data["blocks"][1]["labels"]["J1.1"] = json!({"net": "MODE_SEL", "global": true});
    let e = st::plan_apply(&l, &json!({"plan": data, "force": true}), None).unwrap_err();
    assert!(e["error"].as_str().unwrap().contains("global labels are forbidden"), "{e}");
}

#[test] fn a_local_label_cannot_stand_in_for_a_power_symbol_in_another_block() {
    let d = libdir(); let l = libs(&d);
    let mut data = plan(vec![reg_block(true, None), hdr_block()], json!({}));
    data["blocks"][1]["labels"]["J1.1"] = json!("+3V3");
    let (k, nets) = kinds(&l, &data, None);
    assert!(k.iter().any(|x| x == "name_mix"), "{k:?}");
    assert!(nets.is_empty(), "do not report a spurious connection to the rail");
    assert!(st::plan_apply(&l, &json!({"plan": data}), None).is_err());
}

#[test] fn the_netlist_is_compared_with_what_is_expected() {
    let d = libdir(); let l = libs(&d); let data = plan(vec![reg_block(true, None), hdr_block()], json!({}));
    let good = "+5V: C1.1 U1.1\n+3V3: C2.1 U1.3\nGND: C1.2 C2.2 U1.2 J1.3  # the ground\nMODE_SEL: U1.4 J1.1\n";
    let e = au::read_expect(&json!(good)).unwrap();
    assert_eq!(kinds(&l, &data, Some(&e)).0, Vec::<String>::new());
    let e = au::read_expect(&json!(good.replace("MODE_SEL: U1.4 J1.1", "MODE: U1.4 J1.1 J1.2"))).unwrap();
    let k = kinds(&l, &data, Some(&e)).0;
    assert!(k.iter().any(|k| k.starts_with("net_") || k.starts_with("pin_")), "{k:?}");
    // a file of them reads the same
    let f = d.join("nets.txt"); std::fs::write(&f, good).unwrap();
    assert_eq!(st::load_expect(&json!(f.to_string_lossy())).unwrap().unwrap().len(), 4);
}

#[test] fn apply_writes_the_ops_and_refuses_a_plan_with_findings() {
    let d = libdir(); let l = libs(&d);
    let bad = plan(vec![reg_block(false, None), hdr_block()], json!({}));
    let e = st::plan_apply(&l, &json!({"plan": bad}), None).unwrap_err();
    assert!(e["error"].as_str().unwrap().contains("NOT APPLIED"), "{e}");
    assert!(st::expand(&json!({"path": "/x.kicad_sch", "ops": [{"plan_apply": {"plan": bad}}]}), &l, None, "/").is_err());
    let good = plan(vec![reg_block(true, None), hdr_block()], json!({"netclasses": [{"name": "Power", "color": "red", "nets": ["+3V3"]}], "notes": ["1. A note."]}));
    let c = st::plan_check(&l, &json!({"plan": good, "layout": true})).unwrap();
    assert_eq!(c["clean"], json!(true), "{c}"); assert!(c["summary"].as_str().unwrap().starts_with("PLAN CLEAN"));
    assert_eq!(c["blocks"].as_array().unwrap().len(), 2);
    // a new file: create takes the plan's paper and title block, and the ops draw it
    let a = st::expand(&json!({"path": "/x.kicad_sch", "create": true, "ops": [{"plan_apply": {"plan": good}}]}), &l, None, "/").unwrap();
    let date = a["create"]["date"].as_str().unwrap();
    assert!(date.len() == 10 && date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-', "{date}");
    assert_eq!((a["create"]["paper"].clone(), a["create"]["title"].clone()), (json!("A4"), json!("t")));
    let text = a["ops"].to_string();
    assert!(!text.contains("\"type\":\"global\""));
    for want in ["\"type\":\"local\"", "DESIGN NOTES", "NET COLOURS", "SetNetClasses", "\"no_connect\"", "\"fit\":false", "#PWR001", "#FLG001", "\"MPN\":\"REG-1\""] { assert!(text.contains(want), "{want} in {text}") }
    assert!(a["ops"].as_array().unwrap().iter().all(|o| o.get("plan_apply").is_none() && o.get("delete").is_none() && o.get("page_settings").is_none()));
    // every op is one kicad_edit already knows
    for o in a["ops"].as_array().unwrap() { assert!(["add", "set", "ipc"].iter().any(|k| o.get(*k).is_some()), "{o}") }
    // an existing sheet: cleared first, page and title block set
    let old = br#"(kicad_sch (version 20250114) (paper "A4") (symbol (lib_id "Device:R") (at 10 10 0) (property "Reference" "R1" (at 0 0 0))) (wire (pts (xy 0 0) (xy 1 0))) (label "X" (at 0 0 0)) (text "Hi" (at 1 1 0) (uuid "abc-1")) (rectangle (start 0 0) (end 5 5) (uuid "abc-2")))"#;
    let a = st::expand(&json!({"path": "/x.kicad_sch", "ops": [{"plan_apply": {"plan": good}}]}), &l, Some(old), "/").unwrap();
    let o = a["ops"].as_array().unwrap();
    assert_eq!(o[0], json!({"delete": {"kind": "symbol", "ref": "*", "sheet": "/"}, "optional": true}));
    assert!(o.contains(&json!({"delete": ["abc-1", "abc-2"], "sheet": "/", "optional": true})) && o.iter().filter(|x| x.get("delete").is_some()).all(|x| x["optional"] == json!(true)) && o.iter().any(|x| x.get("page_settings").is_some()) && o.iter().any(|x| x["title_block"]["title"] == "t"));
    let keep = st::expand(&json!({"path": "/x.kicad_sch", "ops": [{"plan_apply": {"plan": good, "clear": false}}]}), &l, Some(old), "/").unwrap();
    assert!(keep["ops"].as_array().unwrap().iter().all(|x| x.get("delete").is_none()));
}

fn saved(d: &std::path::Path, body: &str) -> String {
    let lib = std::fs::read_to_string(d.join("T.kicad_sym")).unwrap();
    let r = lib.find("(symbol \"R\"").unwrap(); let end = lib[r..].find("(symbol \"C\"").unwrap() + r;
    let lr = lib[r..end].trim().replacen("(symbol \"R\"", "(symbol \"T:R\"", 1);
    let p = d.join("s.kicad_sch");
    std::fs::write(&p, format!("(kicad_sch (version 20250114) (generator \"eeschema\") (paper \"A4\") (lib_symbols {lr}) {body})")).unwrap();
    p.to_string_lossy().into_owned()
}

#[test] fn audit_reads_legacy_labels_and_flags_each_global_even_when_paired() {
    let d = libdir();
    let p = saved(&d, &format!(r#"
        (label "LOCAL" (at 50.8 50.8 0) {FONT})
        (hierarchical_label "IN" (at 50.8 63.5 0) (shape input) {FONT})
        (global_label "CLK" (at 50.8 76.2 0) (shape input) {FONT})
        (global_label "CLK" (at 50.8 88.9 0) (shape output) {FONT})"#));
    let v = au::audit_answer(&p, None, 0);
    assert_eq!(v["stats"]["labels"], 4);
    assert_eq!(v["clean"], false);
    assert_eq!(v["counts"], json!({"global_label": 2}), "{v}");
    assert_eq!(v["findings"][0]["fix"], au::GLOBAL_LABEL_FIX);
    assert_eq!(au::erc_fix("single_global_label"), au::GLOBAL_LABEL_FIX);
}
#[test] fn a_netlist_reads_and_diffs() {
    let net = br#"(export (version "E") (components (comp (ref "R1") (value "10k")) (comp (ref "R2") (value "1k")))
      (nets (net (code "1") (name "/SIG") (node (ref "R1") (pin "2")) (node (ref "R2") (pin "1"))) (net (code "2") (name "GND") (node (ref "R2") (pin "2"))) (net (code "3") (name "Net-(R1-Pad1)") (node (ref "R1") (pin "1")))))"#;
    let (comps, nets) = au::read_netlist(net);
    assert_eq!(comps, vec!["R1", "R2"]); assert_eq!(nets["/SIG"], vec!["R1.2", "R2.1"]);
    let ok = au::read_expect(&json!("SIG: R1.2 R2.1\nGND: R2.2\n-: R1.1")).unwrap();
    assert_eq!(au::nets_answer(&comps, &nets, Some(&ok))["matches"], json!(true));
    let bad = au::read_expect(&json!({"SIG": ["R1.2", "R2.1", "R3.1"], "VCC": ["R2.2"]})).unwrap();
    let v = au::nets_answer(&comps, &nets, Some(&bad));
    let k: Vec<&str> = v["differences"].as_array().unwrap().iter().map(|d| d["kind"].as_str().unwrap()).collect();
    assert!(k.contains(&"pin_missing") && k.contains(&"net_name") && k.contains(&"part_missing"), "{k:?}");
    assert_eq!(au::nets_answer(&comps, &nets, None)["nets"], json!(["SIG: R1.2 R2.1", "GND: R2.2", "Net-(R1-Pad1): R1.1"]));
}

