//! Schematic capture (sch_sym, sch_audit, sch_plan, sch_tool) on a small symbol library written here: no KiCad, no network.
use super::sch_audit as au;
use super::sch_plan::{self as sp, It, Plan};
use super::sch_sym::{self as ss, Libs};
use super::sch_tool as st;
use serde_json::{json, Value};
use std::path::PathBuf;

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

#[test] fn pins_lists_each_unit_in_plan_units() {
    let d = libdir(); let v = ss::pins_op(&libs(&d), &json!(["T:REG", "T:DUAL"])).unwrap();
    let reg = &v["pins"][0]["units"][0]["pins"];
    let vin = reg.as_array().unwrap().iter().find(|p| p["name"] == "VIN").unwrap();
    assert_eq!((vin["at"].clone(), vin["side"].clone(), vin["type"].clone()), (json!([-6, -2]), json!("left"), json!("power_in")));
    assert_eq!(v["pins"][1]["units"].as_array().unwrap().len(), 3, "a dual op-amp lists its three units");
    // rotated 90: the left pin leaves from the bottom, at x +2 (KiCad turns a symbol counter-clockwise)
    let r = ss::pins_op(&libs(&d), &json!({"symbols": "T:REG", "rot": 90})).unwrap();
    let vin = r["pins"][0]["units"][0]["pins"].as_array().unwrap().iter().find(|p| p["name"] == "VIN").unwrap().clone();
    assert_eq!((vin["side"].clone(), vin["at"].clone()), (json!("bottom"), json!([-2, 6])));
    let mm = ss::pins_op(&libs(&d), &json!({"symbols": ["T:R"], "mm": true, "at": [10.16, 20.32]})).unwrap();
    assert_eq!(mm["pins"][0]["units"][0]["pins"][0]["at"], json!([10.16, 17.78]));
    let miss = ss::pins_op(&libs(&d), &json!("T:NOPE")).unwrap(); assert!(miss["pins"][0]["error"].is_string());
}

#[test] fn transforms_match_kicad() {
    // a library point (y up) to a sheet offset (y down): rotation counter-clockwise; mirror in library space first
    assert_eq!(ss::xf((1.0, 2.0), 0, ""), (1.0, -2.0)); assert_eq!(ss::xf((1.0, 2.0), 90, ""), (-2.0, -1.0));
    assert_eq!(ss::xf((1.0, 2.0), 180, ""), (-1.0, 2.0)); assert_eq!(ss::xf((1.0, 2.0), 270, ""), (2.0, 1.0));
    assert_eq!(ss::xf((1.0, 2.0), 0, "y"), (-1.0, -2.0)); assert_eq!(ss::xf((1.0, 2.0), 0, "x"), (1.0, 2.0));
    assert_eq!((ss::side_of((1, 0), 0, ""), ss::side_of((1, 0), 90, ""), ss::side_of((1, 0), 180, ""), ss::side_of((0, -1), 0, "")), ("left", "bottom", "right", "top"));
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

#[test] fn a_pin_type_that_fights_the_rail_is_named_before_kicad() {
    let d = libdir();
    let (k, _) = kinds(&libs(&d), &plan(vec![reg_block(true, Some("GND")), hdr_block()], json!({})), None);
    assert_eq!(k, vec!["label_once", "pin_conflict"], "a bidirectional pin strapped to a flagged rail: the one thing a drawing cannot cure");
    assert_eq!((sp::pin_conflict("bidirectional", "power_out"), sp::pin_conflict("passive", "power_out"), sp::pin_conflict("output", "output")), (Some("warning"), None, Some("error")));
}

#[test] fn missing_flags_and_free_wire_ends_are_found_before_kicad() {
    let d = libdir(); let l = libs(&d);
    assert!(kinds(&l, &plan(vec![reg_block(false, None), hdr_block()], json!({})), None).0.contains(&"needs_pwr_flag".to_string()));
    let mut b = reg_block(true, None); b["wires"].as_array_mut().unwrap().push(json!([[24, 12], [30, 12]]));
    assert!(kinds(&l, &plan(vec![b, hdr_block()], json!({})), None).0.contains(&"wire_end_free".to_string()));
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

#[test] fn blocks_are_sized_placed_clear_of_the_frame_and_fill_the_page() {
    let d = libdir(); let l = libs(&d);
    let p = Plan::new(&plan(vec![reg_block(true, None), hdr_block()], json!({"notes": ["1. A note."]})), &l, false);
    assert_eq!(p.paper, "A4"); let (w, h) = p.m.page;
    for (b, dx, dy, _) in &p.local {
        assert!(b.x0 >= 12.7 && b.y0 >= 12.7 && b.x1 <= w - 12.7 && b.y1 <= h - 12.7, "{b}");
        assert_eq!((dx.rem_euclid(2), dy.rem_euclid(2)), (0, 0), "a block is moved by whole 100 mil steps");
    }
    assert_eq!(p.local.len(), 2);
    // a finding names a point in its block's own units
    let (bx, dx, dy, t) = &p.local[0];
    assert_eq!(p.place_of(((bx.x0 / 1.27).round() * 1.27 + 2.54, bx.y0 + 0.0)), json!({"block": t, "at": [(bx.x0 / 1.27).round() as i64 + 2 - dx, (bx.y0 / 1.27).round() as i64 - dy]}));
}

#[test] fn many_blocks_find_an_arrangement_and_too_many_say_so() {
    let sizes = [(124, 55), (90, 45), (74, 47), (83, 83), (45, 30), (116, 127), (82, 45), (85, 47)];
    let items: Vec<It> = sizes.iter().enumerate().map(|(i, (w, h))| It { name: format!("b{i}"), w: *w, h: *h, plain: false }).collect();
    assert!(sp::groupings(&items, 212).into_iter().any(|c| sp::lay_rows(Some(c), None, "A3", false).1.is_empty()), "eight blocks of a real board fit A3 in their order");
    assert!(sp::groupings(&items, 140).into_iter().all(|c| !sp::lay_rows(Some(c), None, "A4", false).1.is_empty()));
    let d = libdir(); let l = libs(&d);
    let many: Vec<Value> = (0..40).map(|i| { let s = reg_block(true, Some("GND")).to_string().replace("U1", &format!("U{}", i + 1)).replace("C1", &format!("C{}", 2 * i + 1)).replace("C2", &format!("C{}", 2 * i + 2));
        let mut b: Value = serde_json::from_str(&s).unwrap(); b["title"] = json!(format!("Regulator {i}")); b }).collect();
    let k = kinds(&l, &plan(many, json!({"paper": "A4"})), None).0;
    assert!(k.contains(&"no_room".to_string()) && !k.contains(&"out_of_bounds".to_string()), "{k:?}");
}

#[test] fn units_of_one_part_share_fields_and_are_set_one_by_one() {
    let d = libdir(); let l = libs(&d);
    let b = json!({"title": "Dual", "parts": [{"ref": "U2", "lib": "T:DUAL", "value": "DUAL", "at": [0, 0], "unit": 1, "fp": "F:D", "mpn": "D-1"}, {"ref": "U2", "lib": "T:DUAL", "at": [0, 12], "unit": 2},
        {"ref": "U2", "lib": "T:DUAL", "at": [24, 6], "unit": 3, "text": "right"}],
        "labels": {"U2.1": "A", "U2.2": "B", "U2.3": "B", "U2.4": "C"}, "power": [{"pin": "U2.8", "net": "+5V"}, {"pin": "U2.5", "net": "GND"}]});
    let p = Plan::new(&plan(vec![b], json!({})), &l, false); assert_eq!(p.errors, Vec::<String>::new());
    let u2 = &p.parts["U2"];
    assert!(u2.iter().all(|i| p.m.symbols[*i].fields.get("MPN").map(String::as_str) == Some("D-1") && p.m.symbols[*i].fp == "F:D"));
    let sets: Vec<Value> = sp::ops(&p).into_iter().filter(|o| o.get("set").is_some()).collect();
    assert!(!sets.is_empty() && sets.iter().all(|o| o["set"] == json!({"kind": "symbol", "ref": "U2", "unit": 3})), "{sets:?}");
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

/// Kestrel report 08: a plan aimed at a sub-sheet's file is drawn and cleared on that sheet alone.
#[test] fn plan_apply_draws_on_the_sheet_of_its_path() {
    let d = libdir(); let l = libs(&d);
    let good = plan(vec![reg_block(true, None), hdr_block()], json!({}));
    let old = br#"(kicad_sch (version 20250114) (paper "A4") (symbol (lib_id "Device:R") (at 10 10 0) (property "Reference" "R9" (at 0 0 0))) (wire (pts (xy 0 0) (xy 1 0))) (junction (at 0 0)) (label "X" (at 0 0 0)) (text "Hi" (at 1 1 0) (uuid "abc-1")))"#;
    let a = st::expand(&json!({"path": "/p/sub.kicad_sch", "ops": [{"find": {"kind": "symbol"}}, {"plan_apply": {"plan": good}}]}), &l, Some(old), "/Sub/").unwrap();
    let o = a["ops"].as_array().unwrap();
    // the call's own ops are left as they are
    assert_eq!(o[0], json!({"find": {"kind": "symbol"}}));
    for x in &o[1..] {
        if let Some(sel) = x["delete"].as_object() { assert_eq!(sel["sheet"], json!("/Sub/"), "{x}"); continue }
        if x.get("set").is_some() { assert_eq!(x["set"]["sheet"], json!("/Sub/"), "{x}"); assert_eq!(x["set"]["kind"], json!("symbol")); continue }
        if x.get("ipc").is_some() { continue }
        assert_eq!(x["sheet"], json!("/Sub/"), "{x}");
    }
    assert!(o.iter().filter(|x| x["delete"].is_object()).count() >= 4 && o.iter().any(|x| x.get("set").is_some()) && o.iter().any(|x| x.get("add").is_some()));
    // the ops on that sheet still pass kicad_edit's check of the whole call, made before anything is sent
    super::kedit::batch::validate_ops(o, false, "/p/sub.kicad_sch").unwrap();
}

/// Kestrel report 08: a key the plan format does not have is refused by name, in the op, the plan, a block and a part.
#[test] fn unknown_keys_are_refused() {
    let d = libdir(); let l = libs(&d);
    let good = plan(vec![reg_block(true, None), hdr_block()], json!({}));
    let e = st::plan_apply(&l, &json!({"plan": good, "sheet": "Sub"}), None).unwrap_err();
    assert!(e["error"].as_str().unwrap().contains("plan_apply has no `sheet`: the sheet drawn on is the one whose file is the call's path"), "{e}");
    let e = st::plan_check(&l, &json!({"plan": good, "force": true})).unwrap_err(); assert!(e.contains("plan_check has no `force`"), "{e}");
    // the op itself as the plan: its own keys are not the plan's
    assert_eq!(st::plan_check(&l, &json!({"blocks": good["blocks"], "paper": "auto", "title": "t", "layout": true})).unwrap()["clean"].clone(), json!(true));
    let mut bad = good.clone(); bad["papr"] = json!("A4"); bad["blocks"][0]["colour"] = json!("red"); bad["blocks"][1]["parts"][0]["rotate"] = json!(90);
    bad["blocks"][0]["power"][0]["stubb"] = json!(2); bad["blocks"][1]["labels"] = json!({"J1.1": {"net": "MODE_SEL", "glob": true}}); bad["netclasses"] = json!([{"name": "P", "nets": [], "colour": "red"}]);
    let c = st::plan_check(&l, &json!({"plan": bad})).unwrap(); let text: String = c["findings"].as_array().unwrap().iter().flat_map(|g| g["items"].as_array().unwrap().iter().map(|i| format!("{}\n", i["message"].as_str().unwrap_or("")))).collect();
    assert_eq!(c["clean"], json!(false));
    for want in ["plan: no key `papr`", "block \"Regulator\": no key `colour`", "block \"Header\" parts[0] (J1): no key `rotate`", "block \"Regulator\" power +5V: no key `stubb`", "block \"Header\" labels MODE_SEL: no key `glob`", "netclasses[0]: no key `colour`"] { assert!(text.contains(want), "{want} in {text}") }
    let e = st::plan_apply(&l, &json!({"plan": bad}), None).unwrap_err(); assert!(e["error"].as_str().unwrap().contains("NOT APPLIED"), "{e}");
}

/// Kestrel report 08: `mirror` on a part is read, its pins placed through it, and sent.
#[test] fn a_mirrored_part_has_its_pins_mirrored_and_is_drawn_so() {
    let d = libdir(); let l = libs(&d);
    let part = |m: Value| json!({"parts": [{"ref": "U1", "lib": "T:REG", "value": "REG", "at": [100, 100], "fp": "F:REG", "mpn": "REG-1", "mirror": m}]});
    let p = Plan::new(&part(json!("y")), &l, false); assert!(p.errors.is_empty(), "{:?}", p.errors);
    let s = &p.m.symbols[0]; let pin = |n: &str| s.pins.iter().find(|x| x.number == n).unwrap().clone();
    // VIN (library x -7.62, leaving left) is on the right once mirrored left to right; GND stays at the bottom
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    assert!(near(pin("1").at.0, 134.62) && near(pin("1").at.1, 124.46) && pin("1").side == "right", "{:?}", pin("1"));
    assert!(near(pin("3").at.0, 119.38) && pin("3").side == "left" && pin("2").side == "bottom");
    let px = Plan::new(&part(json!("x")), &l, false); let s = &px.m.symbols[0];
    assert!(s.pins.iter().find(|x| x.number == "2").unwrap().side == "top" && near(s.pins.iter().find(|x| x.number == "1").unwrap().at.1, 129.54));
    // sent with the symbol; its texts are placed (and set) rather than left at the library's unmirrored places
    let ops = sp::ops(&p);
    assert!(ops.iter().any(|o| o["add"].as_array().is_some_and(|a| a.iter().any(|i| i["symbol"]["ref"] == "U1" && i["symbol"]["mirror"] == "y"))), "{ops:?}");
    assert!(ops.iter().any(|o| o["set"] == json!(["U1"])), "{ops:?}");
    super::kedit::batch::validate_ops(&ops, false, "/p/x.kicad_sch").unwrap();
    assert!(Plan::new(&part(json!("z")), &l, false).errors.iter().any(|e| e.contains("U1: mirror \"z\" must be")));
}

#[test] fn the_target_sheet_is_found_from_the_file() {
    let root = "/p/r.kicad_sch";
    let read = |path: &str| match path {
        "/p/r.kicad_sch" => Some(r#"(kicad_sch
            (sheet (property "Sheetname" "Sub") (property "Sheetfile" "sub.kicad_sch"))
            (sheet (property "Sheetname" "A") (property "Sheetfile" "twice.kicad_sch"))
            (sheet (property "Sheetname" "B") (property "Sheetfile" "./twice.kicad_sch")))"#.into()),
        "/p/sub.kicad_sch" => Some(r#"(kicad_sch (sheet (property "Sheetname" "Inner") (property "Sheetfile" "inner/deep.kicad_sch")))"#.into()),
        _ => None,
    };
    let target = |path| st::plan_target(root, path, st::sheet_instances(root, path, &read));
    assert_eq!(target("/p/sub.kicad_sch").unwrap(), (root.into(), "/Sub/".into()));
    assert_eq!(target("/p/inner/deep.kicad_sch").unwrap(), (root.into(), "/Sub/Inner/".into()));
    let e = target("/p/twice.kicad_sch").unwrap_err();
    assert!(e.contains("2 sheets") && e.contains("/A/") && e.contains("/B/"), "{e}");
    assert!(target("/p/orphan.kicad_sch").unwrap_err().contains("no sheet of its hierarchy"));
}

#[test] fn plan_findings_speak_block_units() {
    let d = libdir(); let l = libs(&d);
    let mut b = reg_block(true, None); b["wires"].as_array_mut().unwrap().push(json!([[24, 12], [30, 12]]));
    let c = st::plan_check(&l, &json!({"plan": plan(vec![b, hdr_block()], json!({}))})).unwrap();
    let g = c["findings"].as_array().unwrap().iter().find(|g| g["kind"] == "wire_end_free").unwrap();
    assert!(g["items"][0]["message"].as_str().unwrap().contains("in \"Regulator\""), "{g}");
    assert_eq!(g["items"][0]["at"]["block"], json!("Regulator"));
    assert!(st::plan_check(&l, &json!({"plan": {"blocks": [{"title": "A", "parts": [{"ref": "U9", "lib": "T:NOPE", "at": [0, 0]}]}]}})).unwrap()["findings"][0]["kind"] == "plan_error");
}

#[test] fn localsym_copies_a_symbol_with_a_pin_retyped() {
    let d = libdir(); let l = libs(&d); let proj = d.join("proj");
    let v = ss::localsym_op(&l, &proj, &json!({"symbol": "T:REG", "pins": {"4": "input"}})).unwrap();
    assert_eq!(v["localsym"], json!("proj:REG"));
    let text = std::fs::read_to_string(proj.join("proj.kicad_sym")).unwrap();
    assert!(text.contains("(pin input line") && !text.contains("bidirectional"), "{text}");
    assert!(std::fs::read_to_string(proj.join("sym-lib-table")).unwrap().contains("(name \"proj\")"));
    // the copy is read back from the project's own table, with the pin's new type
    let pl = Libs::new(Some(&proj), &[d.to_path_buf()]);
    assert_eq!(pl.load("proj", "REG").unwrap().pins.iter().find(|p| p.number == "4").unwrap().ty, "input");
    // again: replaced, not added twice
    ss::localsym_op(&l, &proj, &json!({"symbol": "T:REG", "pins": ["4=passive"]})).unwrap();
    let text = std::fs::read_to_string(proj.join("proj.kicad_sym")).unwrap();
    assert_eq!(text.matches("(symbol \"REG\"").count(), 1); assert!(text.contains("(pin passive line"));
    assert!(ss::localsym_op(&l, &proj, &json!({"symbol": "T:REG", "pins": {"4": "input"}, "nick": "T"})).is_err(), "a project library may not take an installed library's name");
    assert!(ss::localsym_op(&l, &proj, &json!({"symbol": "T:REG", "pins": {"9": "input"}})).unwrap_err().contains("no pin 9"));
    assert!(ss::localsym_op(&l, &proj, &json!({"symbol": "T:REG", "pins": {"4": "sideways"}})).is_err());
}

/// A saved sheet with the library symbols embedded, as KiCad writes it.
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

#[test] fn audit_reads_a_saved_sheet() {
    let d = libdir();
    let r = |refd: &str, x: f64, y: f64| format!("(symbol (lib_id \"T:R\") (at {x} {y} 0) (unit 1) (property \"Reference\" \"{refd}\" (at {} {y} 0) {FONT}) (property \"Value\" \"10k\" (at {} {} 0) {FONT}) (property \"Footprint\" \"R:R0603\" (at 0 0 0) (hide yes) {FONT}))", x + 2.54, x + 2.54, y + 2.54);
    // R1 on the grid, R2 off it and on top of R1's neighbour R3; a diagonal wire; a label of the wrong size
    let p = saved(&d, &format!("{} {} {} (wire (pts (xy 50.8 50.8) (xy 60.96 55.88))) (label \"N\" (at 50.8 50.8 0) (effects (font (size 2 2))))", r("R1", 50.8, 60.96), r("R2", 101.0, 101.6), r("R3", 101.6, 101.6)));
    let v = au::audit_answer(&p, None, 0);
    let k: Vec<String> = v["findings"].as_array().unwrap().iter().map(|g| g["kind"].as_str().unwrap().to_string()).collect();
    for want in ["off_grid", "diagonal_wire", "label_size", "symbol_overlap"] { assert!(k.contains(&want.to_string()), "{want} in {k:?}") }
    assert_eq!(v["clean"], json!(false)); assert_eq!(v["stats"]["parts"], json!(3));
    let m = au::sheet(&p, &std::fs::read(&p).unwrap());
    let r1 = m.symbols.iter().find(|s| s.refd == "R1").unwrap();
    assert_eq!(r1.pins.iter().map(|p| p.at).collect::<Vec<_>>(), vec![(50.8, 58.42), (50.8, 63.5)], "pin 1 above (library y up), pin 2 below");
    // KiCad's ERC report joins the findings, its off-grid item dropped when the grid check names the items
    let erc = json!({"sheets": [{"path": "/", "violations": [{"type": "pin_not_connected", "severity": "error", "description": "Pin not connected", "items": [{"description": "R1 pin 1", "pos": {"x": 50.8, "y": 58.42}}]},
        {"type": "endpoint_off_grid", "severity": "warning", "description": "off grid", "items": []}, {"type": "x", "severity": "error", "excluded": true, "items": []}]}]});
    let v = au::audit_answer(&p, Some(Ok(erc)), 0);
    assert_eq!(v["counts"]["erc_error:pin_not_connected"], json!(1)); assert!(v["counts"].get("erc_warning:endpoint_off_grid").is_none());
    assert_eq!(v["findings"][0]["kind"], json!("erc_error:pin_not_connected"), "ERC errors come first");
    assert!(au::audit_answer(&p, Some(Err("no kicad-cli".into())), 0)["counts"]["erc_failed"] == json!(1));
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

#[test] fn the_offline_ops_are_known() {
    assert_eq!(st::offline_verb(&json!({"pins": "Device:R"})), Some("pins"));
    assert_eq!(st::offline_verb(&json!({"add": []})), None);
    assert!(st::has_plan_apply(&json!([{"find": {}}, {"plan_apply": {}}])) && !st::has_plan_apply(&json!([{"find": {}}])));
    assert!(sp::rgb("red").is_ok() && sp::rgb("#00ff00").unwrap() == (0.0, 1.0, 0.0) && sp::rgb("chartreuse").is_err());
}

/// A plan checked and expanded against real libraries, written out for comparison with another implementation:
/// `SCH_PLAN=plan.json SCH_LIBDIR=<KiCad>/share/kicad/symbols SCH_OUT=dir cargo test -- --ignored sch_tests::dump`.
#[test] #[ignore] fn dump() {
    let (Ok(p), Ok(l), Ok(o)) = (std::env::var("SCH_PLAN"), std::env::var("SCH_LIBDIR"), std::env::var("SCH_OUT")) else { return };
    let libs = Libs::installed_only(&[PathBuf::from(l)]); let plan = st::load_plan(&json!(p)).unwrap();
    let expect = std::env::var("SCH_EXPECT").ok().map(|e| json!(e)).unwrap_or(Value::Null);
    let c = st::plan_check(&libs, &json!({"plan": plan, "layout": true, "nets": true, "expect": expect})).unwrap();
    std::fs::write(format!("{o}/check.json"), serde_json::to_string_pretty(&c).unwrap()).unwrap();
    let a = st::expand(&json!({"path": plan["path"], "create": true, "ops": [{"plan_apply": {"plan": plan, "force": true}}]}), &libs, None, "/").unwrap();
    std::fs::write(format!("{o}/ops.json"), serde_json::to_string_pretty(&a).unwrap()).unwrap();
}
