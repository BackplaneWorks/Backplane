//! The gates Backplane checks itself, read from KiCad's own report of the saved files (kicad-cli's JSON for an ERC or a DRC). No agent runs
//! for them and none is believed: a milestone that fails one goes back for fixes before any validator is started.
//! And the checks a task names for its own work (`crate::missions::CHECKS`): each has its argument's rule and a reader here. A reader
//! answers None when what it was given could not be read: nothing is assumed passed. The hub fetches what a reader reads.
use serde_json::Value;

/// The report a gate is read from: the schematic's ERC or the board's DRC. None: not a gate Backplane checks itself (the validator's).
pub fn report_of(gate: &str) -> Option<&'static str> { match gate { "erc_zero" => Some("erc"), "drc_zero" | "unrouted_zero" => Some("drc"), _ => None } }
/// Whether `report` is a report of that kind at all. kicad-cli's error text or an empty file passes nothing, and neither does a kind
/// nobody reads. "outline": Backplane's own reading of the board's Edge.Cuts (`is_outline`).
pub fn is_report(kind: &str, report: &Value) -> bool {
    match kind { "erc" => report["sheets"].is_array(), "drc" => report["violations"].is_array(), "outline" => is_outline(report), _ => false }
}

/// A list's findings that count: what the person excluded in KiCad is theirs to exclude.
fn rows<'a>(list: &'a Value) -> impl Iterator<Item = &'a Value> + 'a { list.as_array().into_iter().flatten().filter(|v| v["excluded"] != true && v["severity"] != "exclusion") }
fn errors(list: &Value) -> Vec<String> { rows(list).filter(|v| v["severity"] == "error").map(line).collect() }
/// One finding in a line: what KiCad says, its rule, and the first items it is on.
fn line(v: &Value) -> String {
    let on: Vec<&str> = v["items"].as_array().into_iter().flatten().filter_map(|i| i["description"].as_str()).map(str::trim).filter(|t| !t.is_empty()).take(2).collect();
    let (what, rule) = (v["description"].as_str().unwrap_or("").trim(), v["type"].as_str().unwrap_or("").trim());
    let mut s = if what.is_empty() { rule.to_string() } else if rule.is_empty() { what.to_string() } else { format!("{what} [{rule}]") };
    if !on.is_empty() { s += &format!(": {}", on.join(" / ")) }
    s
}

/// What fails `gate` in `report`, a line each. None: the gate passes.
/// `erc_zero`: no ERC error on any sheet. `drc_zero`: no DRC error, schematic parity included. `unrouted_zero`: no connection left unrouted.
pub fn failures(gate: &str, report: &Value) -> Vec<String> {
    match gate {
        "erc_zero" => report["sheets"].as_array().into_iter().flatten().flat_map(|s| errors(&s["violations"])).collect(),
        "drc_zero" => { let mut v = errors(&report["violations"]); v.extend(errors(&report["schematic_parity"])); v }
        "unrouted_zero" => rows(&report["unconnected_items"]).map(line).collect(),
        _ => vec![],
    }
}

/// What a task's check reads, as the hub fetches it: KiCad's ERC of the saved schematic ("erc", the report `erc_zero` reads too), or
/// Backplane's own reading of the saved board's outline ("outline"). None: not a check Backplane has a reader for.
pub fn reads(check: &str) -> Option<&'static str> { match check { "erc_sheet" => Some("erc"), "outline_closed" => Some("outline"), _ => None } }
/// A task's check (`check`, with its argument `arg`, as `crate::missions::check_of` reads them) read from what it reads (`reads`). None:
/// it could not be read, and nothing is assumed passed. An empty list: it passes. Else what fails it, a line each.
pub fn read(check: &str, arg: &str, input: &Value) -> Option<Vec<String>> {
    match check { "erc_sheet" => erc_sheet(input, arg), "outline_closed" => outline_closed(input), _ => None }
}
/// What is said of a check whose reader answered None, though the hub had fetched what it reads.
pub fn unread(check: &str) -> &'static str {
    match check { "erc_sheet" => "kicad-cli's report of the schematic could not be read", "outline_closed" => "the board's outline could not be read", _ => "Backplane has no reader for this check" }
}

/// What `erc_sheet` takes: the sheet's path as KiCad's ERC names it, by the sheets' names (not their files') with a slash at each end;
/// the root sheet is `/`. It is matched exactly: its case and its spaces are the sheet's own.
pub fn sheet_arg(arg: &str) -> Result<(), String> {
    if arg.is_empty() || !arg.starts_with('/') || !arg.ends_with('/') { return Err("erc_sheet needs the sheet's path as KiCad's ERC names it, by sheet names with a slash at each end: erc_sheet:/Power Supply/ (the root sheet is /)".into()) }
    if arg.contains("//") { return Err(format!("erc_sheet:{arg} has an empty sheet name")) }
    Ok(())
}
/// What `outline_closed` takes: nothing. Which board it reads is not the plan's to say.
pub fn outline_arg(arg: &str) -> Result<(), String> {
    if arg.is_empty() { Ok(()) } else { Err("outline_closed takes no argument: it reads the project's board (the one Backplane's own DRC reads)".into()) }
}

/// The most sheet paths the finding of a sheet that is not in the schematic names.
const PATHS: usize = 12;
/// `erc_sheet`: the ERC errors on the one sheet `sheet` (its path as the report writes it). Warnings fail nothing, what the person
/// excluded is theirs, and the sheets below it are not read with it. Two sheets of one name have one path and are both read. A sheet
/// the report does not list is a finding that names the sheets it does list. None: this is no ERC report.
pub fn erc_sheet(report: &Value, sheet: &str) -> Option<Vec<String>> {
    if !is_report("erc", report) { return None }
    let sheets: Vec<&Value> = report["sheets"].as_array().into_iter().flatten().collect();
    if !sheets.iter().any(|s| s["path"] == sheet) {
        let mut paths: Vec<&str> = vec![];
        for p in sheets.iter().filter_map(|s| s["path"].as_str()) { if !paths.contains(&p) { paths.push(p) } }
        let mut shown: Vec<String> = paths.iter().take(PATHS).map(|p| p.to_string()).collect();
        if paths.len() > PATHS { shown.push(format!("and {} more", paths.len() - PATHS)) }
        return Some(vec![if shown.is_empty() { format!("sheet {sheet} is not in the schematic (KiCad's ERC lists no sheet)") } else { format!("sheet {sheet} is not in the schematic (KiCad's ERC lists: {})", shown.join(", ")) }])
    }
    Some(sheets.iter().filter(|s| s["path"] == sheet).flat_map(|s| errors(&s["violations"])).collect())
}

/// Whether `a` is Backplane's reading of a board's outline (the hub's kicad/outline_report.rs `analyze`) at all.
pub fn is_outline(a: &Value) -> bool { a["face_count"].is_u64() && a["faces"].is_array() && a["open_gaps"].is_array() && a["self_intersections"].is_array() }
/// A number of millimetres as a finding writes it: to the micron, without the zeros that say nothing.
fn mm(x: f64) -> String { let s = format!("{x:.3}"); let s = s.trim_end_matches('0').trim_end_matches('.'); if s == "-0" || s.is_empty() { "0".into() } else { s.to_string() } }
fn point(p: &Value) -> String { match (p[0].as_f64(), p[1].as_f64()) { (Some(x), Some(y)) => format!("({}, {})", mm(x), mm(y)), _ => "a point that was not read".into() } }
/// `outline_closed`: the board has one closed outline on Edge.Cuts. What fails it: nothing drawn there, nothing that encloses an area,
/// two or more separate closed shapes (a cutout inside the board is a hole of its face and is no finding), a run of lines whose ends do
/// not meet, and a shape that crosses itself or another. A seam the reading closed by itself (a few microns) is no finding.
/// None: this is no reading of an outline, or the reading says the board has shapes on Edge.Cuts it did not follow
/// (`unread_edge_items`: a curve, a shape inside a footprint), so its faces and gaps are not the whole board edge.
pub fn outline_closed(a: &Value) -> Option<Vec<String>> {
    if !is_outline(a) || a["unread_edge_items"].as_u64().unwrap_or(0) > 0 { return None }
    let real = a["faces"].as_array().into_iter().flatten().filter(|f| f["area_mm2"].as_f64().is_some_and(|x| x > 0.0)).count();
    let mut out = vec![];
    if real == 0 { out.push(if a["edge_cuts_items"].as_u64().unwrap_or(0) == 0 { "nothing is drawn on Edge.Cuts: the board has no outline".to_string() } else { "no closed outline: what is drawn on Edge.Cuts encloses no area".to_string() }) }
    if real > 1 { out.push(format!("{real} separate closed outlines, where one board shape is expected")) }
    for g in a["open_gaps"].as_array().into_iter().flatten() {
        out.push(format!("open run on Edge.Cuts: its ends at {} and {} are {:.3} mm apart", point(&g["from"]), point(&g["to"]), g["distance_um"].as_f64().unwrap_or(0.0) / 1000.0))
    }
    for x in a["self_intersections"].as_array().into_iter().flatten() {
        out.push(if x["loop_a"] == x["loop_b"] { format!("a shape on Edge.Cuts crosses itself at {}", point(&x["at"])) } else { format!("two shapes on Edge.Cuts cross each other at {}", point(&x["at"])) })
    }
    Some(out)
}

/// The most findings of one gate a note carries.
pub const SHOWN: usize = 8;
/// Where a gate's or a check's findings come from, as the words that end the first line of its note: `name` is a gate, a check, or
/// a check as a milestone fails on it (`erc_sheet:/Power Supply/ (s1)`), and is read up to its first colon or space.
fn source(name: &str) -> &'static str {
    match name.split([':', ' ']).next().unwrap_or("") { "outline_closed" => "in Backplane's own reading of the saved board.", _ => "in KiCad's own check of the saved files." }
}
/// A failed gate, or a task's failed check, as the orchestrator is told it: how many, where they come from, and the first of them.
pub fn note(gate: &str, found: &[String]) -> String {
    let mut s = format!("{gate}: {} finding{} {}", found.len(), if found.len() == 1 { "" } else { "s" }, source(gate));
    for f in found.iter().take(SHOWN) { s += &format!("\n- {f}") }
    if found.len() > SHOWN { s += &format!("\n- and {} more", found.len() - SHOWN) }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn drc() -> Value { json!({
        "violations": [
            {"type":"clearance","severity":"error","description":"Clearance violation (0.1 mm; actual 0.08 mm)","items":[{"description":"Via [GND] on F.Cu - B.Cu"},{"description":"Pad 1 [/SH] of SW3 on F.Cu"},{"description":"a third"}]},
            {"type":"track_dangling","severity":"warning","description":"Track has unconnected end","items":[]},
            {"type":"silk_overlap","severity":"error","description":"Silkscreen clearance","items":[],"excluded":true}],
        "unconnected_items": [{"type":"unconnected_items","severity":"error","description":"Missing connection between items","items":[{"description":"PTH pad SH [GND] of J5"},{"description":"Zone [GND] on B.Cu"}]}],
        "schematic_parity": [{"type":"missing_footprint","severity":"error","description":"Missing footprint","items":[{"description":"Symbol R9"}]}, {"type":"net_conflict","severity":"warning","description":"x","items":[]}]}) }
    #[test] fn each_gate_reads_its_own_report() {
        assert_eq!((report_of("erc_zero"), report_of("drc_zero"), report_of("unrouted_zero"), report_of("gerber_clean"), report_of("validator")), (Some("erc"), Some("drc"), Some("drc"), None, None));
        assert!(is_report("drc", &drc()) && !is_report("erc", &drc()) && is_report("erc", &json!({"sheets":[]})) && !is_report("drc", &Value::Null) && !is_report("erc", &json!("kicad-cli: no such file")));
    }
    #[test] fn only_errors_fail_a_board_and_what_the_person_excluded_does_not() {
        let d = drc();
        assert_eq!(failures("drc_zero", &d), ["Clearance violation (0.1 mm; actual 0.08 mm) [clearance]: Via [GND] on F.Cu - B.Cu / Pad 1 [/SH] of SW3 on F.Cu", "Missing footprint [missing_footprint]: Symbol R9"]);
        assert_eq!(failures("unrouted_zero", &d), ["Missing connection between items [unconnected_items]: PTH pad SH [GND] of J5 / Zone [GND] on B.Cu"]);
        let clean = json!({"violations":[{"type":"t","severity":"warning","description":"w"}],"unconnected_items":[{"severity":"error","excluded":true}],"schematic_parity":[]});
        assert!(failures("drc_zero", &clean).is_empty() && failures("unrouted_zero", &clean).is_empty() && failures("validator", &d).is_empty());
    }
    #[test] fn an_erc_error_on_any_sheet_fails_the_schematic() {
        let e = json!({"sheets":[{"path":"/","violations":[{"type":"lib_symbol_issues","severity":"warning","description":"w"}]},
            {"path":"/power/","violations":[{"type":"pin_not_connected","severity":"error","description":"Pin not connected","items":[{"description":"Symbol U1 Pin 3"}]},{"type":"","severity":"error","description":" Odd "},{"type":"x","severity":"exclusion","description":"gone"}]}]});
        assert_eq!(failures("erc_zero", &e), ["Pin not connected [pin_not_connected]: Symbol U1 Pin 3", "Odd"]);
        assert!(failures("erc_zero", &json!({"sheets":[{"violations":[]}]})).is_empty());
    }
    #[test] fn a_failed_gate_is_told_with_its_first_findings() {
        assert_eq!(note("erc_zero", &["Pin not connected [pin_not_connected]: Symbol U1 Pin 3".to_string()]), "erc_zero: 1 finding in KiCad's own check of the saved files.\n- Pin not connected [pin_not_connected]: Symbol U1 Pin 3");
        let many: Vec<String> = (0..SHOWN + 3).map(|i| format!("f{i}")).collect(); let n = note("drc_zero", &many);
        assert!(n.starts_with(&format!("drc_zero: {} findings in", SHOWN + 3)) && n.contains(&format!("\n- f{}\n- and 3 more", SHOWN - 1)) && !n.contains(&format!("- f{SHOWN}\n")), "{n}");
    }
    /// KiCad's ERC of a small hierarchy, in the shape kicad-cli writes it (trimmed to what is read): a sheet with a warning only, one with
    /// errors, the sheet below that one, and a clean one.
    fn hier() -> Value { json!({"$schema":"https://schemas.kicad.org/erc.v1.json","source":"top.kicad_sch","sheets":[
        {"path":"/","uuid_path":"/a","violations":[{"type":"lib_symbol_issues","severity":"warning","description":"w","items":[]}]},
        {"path":"/Power Supply/","uuid_path":"/a/b","violations":[
            {"type":"label_dangling","severity":"error","description":"Label not connected","items":[{"description":"Label 'PSU_DANGLE'","pos":{"x":1.0,"y":2.0},"uuid":"u1"}]},
            {"type":"pin_not_driven","severity":"warning","description":"Input pin not driven","items":[{"description":"Symbol U1 Pin 3"}]},
            {"type":"hier_label_mismatch","severity":"error","description":"Hierarchical label EN has no matching sheet pin in the parent sheet","items":[{"description":"Hierarchical Label 'EN'"}]},
            {"type":"x","severity":"error","description":"gone","excluded":true}]},
        {"path":"/Power Supply/LDO/","uuid_path":"/a/b/c","violations":[{"type":"label_dangling","severity":"error","description":"Label not connected","items":[{"description":"Label 'LDO_DANGLE'"}]}]},
        {"path":"/mcu/","uuid_path":"/a/d","violations":[]}]}) }
    #[test] fn a_sheet_check_reads_only_its_own_sheet() {
        let e = hier();
        assert_eq!(erc_sheet(&e, "/Power Supply/"), Some(vec!["Label not connected [label_dangling]: Label 'PSU_DANGLE'".to_string(), "Hierarchical label EN has no matching sheet pin in the parent sheet [hier_label_mismatch]: Hierarchical Label 'EN'".to_string()]),
            "its errors only: not its warning, not what the person excluded, not the sheet below it");
        assert_eq!(erc_sheet(&e, "/Power Supply/LDO/"), Some(vec!["Label not connected [label_dangling]: Label 'LDO_DANGLE'".to_string()]));
        assert_eq!((erc_sheet(&e, "/"), erc_sheet(&e, "/mcu/")), (Some(vec![]), Some(vec![])), "a warning fails nothing, and a clean sheet passes");
        // the whole schematic still fails its gate on any of them, and the path is matched as it is written
        assert_eq!(failures("erc_zero", &e).len(), 3); assert!(erc_sheet(&e, "/power supply/").is_some_and(|f| f.len() == 1 && f[0].starts_with("sheet /power supply/ is not in the schematic")));
        assert_eq!((reads("erc_sheet"), reads("outline_closed"), reads("erc_zero"), reads("vibes")), (Some("erc"), Some("outline"), None, None));
        assert_eq!(read("erc_sheet", "/mcu/", &e), Some(vec![])); assert_eq!(read("erc_sheet", "/Power Supply/LDO/", &e).map(|f| f.len()), Some(1)); assert_eq!(read("vibes", "", &e), None, "a check nobody reads passes nothing");
    }
    #[test] fn a_sheet_that_is_not_in_the_schematic_fails_and_names_the_sheets_there_are() {
        assert_eq!(erc_sheet(&hier(), "/nope/"), Some(vec!["sheet /nope/ is not in the schematic (KiCad's ERC lists: /, /Power Supply/, /Power Supply/LDO/, /mcu/)".to_string()]));
        // two top-level sheets: KiCad lists no "/" then, and says so here
        assert_eq!(erc_sheet(&json!({"sheets":[{"path":"/Main/","violations":[]},{"path":"/Second/","violations":[]}]}), "/"), Some(vec!["sheet / is not in the schematic (KiCad's ERC lists: /Main/, /Second/)".to_string()]));
        // many sheets: the first dozen, each once, and how many more
        let many = json!({"sheets": (0..15).flat_map(|i| [json!({"path":format!("/s{i}/"),"violations":[]}), json!({"path":format!("/s{i}/"),"violations":[]})]).collect::<Vec<_>>()});
        let f = erc_sheet(&many, "/x/").unwrap(); assert!(f.len() == 1 && f[0].ends_with("(KiCad's ERC lists: /s0/, /s1/, /s2/, /s3/, /s4/, /s5/, /s6/, /s7/, /s8/, /s9/, /s10/, /s11/, and 3 more)"), "{f:?}");
        assert_eq!(erc_sheet(&json!({"sheets":[]}), "/"), Some(vec!["sheet / is not in the schematic (KiCad's ERC lists no sheet)".to_string()]));
    }
    #[test] fn two_sheets_of_one_name_are_both_read() {
        let err = |on: &str| json!({"type":"pin_not_connected","severity":"error","description":"Pin not connected","items":[{"description":on}]});
        let e = json!({"sheets":[{"path":"/","violations":[]},{"path":"/ch/","uuid_path":"/a/1","violations":[err("Symbol U1 Pin 3")]},{"path":"/ch/","uuid_path":"/a/2","violations":[err("Symbol U2 Pin 3")]}]});
        assert_eq!(erc_sheet(&e, "/ch/"), Some(vec!["Pin not connected [pin_not_connected]: Symbol U1 Pin 3".to_string(), "Pin not connected [pin_not_connected]: Symbol U2 Pin 3".to_string()]));
    }
    #[test] fn a_report_that_is_no_erc_report_passes_nothing() {
        for v in [Value::Null, json!("kicad-cli: no such file"), json!({"violations":[]}), json!({"sheets":"none"}), json!({})] { assert_eq!(erc_sheet(&v, "/"), None, "{v}"); assert_eq!(read("erc_sheet", "/", &v), None) }
        assert!(is_report("erc", &hier()) && !is_report("outline", &hier()) && !is_report("vibes", &hier()) && !is_report("", &hier()), "a kind nobody reads is no report");
        assert_eq!((unread("erc_sheet"), unread("outline_closed")), ("kicad-cli's report of the schematic could not be read", "the board's outline could not be read"));
    }
    #[test] fn a_sheet_path_stands_between_slashes() {
        for ok in ["/", "/power/", "/Power Supply/", "/Power Supply/LDO/", "/a b/c.d/"] { assert_eq!(sheet_arg(ok), Ok(()), "{ok}") }
        for bad in ["", "power", "/power", "power/", "Power Supply/LDO"] { assert_eq!(sheet_arg(bad).unwrap_err(), "erc_sheet needs the sheet's path as KiCad's ERC names it, by sheet names with a slash at each end: erc_sheet:/Power Supply/ (the root sheet is /)", "{bad}") }
        assert_eq!(sheet_arg("/a//b/").unwrap_err(), "erc_sheet:/a//b/ has an empty sheet name"); assert_eq!(sheet_arg("//").unwrap_err(), "erc_sheet:// has an empty sheet name");
        assert_eq!(outline_arg(""), Ok(())); assert_eq!(outline_arg("board.kicad_pcb").unwrap_err(), "outline_closed takes no argument: it reads the project's board (the one Backplane's own DRC reads)");
    }
    /// Backplane's reading of a board's outline, in the shape the hub's analysis writes it (its arcs left out): `faces` are the closed
    /// shapes by their areas, `gaps` the open runs as (from, to, microns), `hits` the crossings as (at, loop, loop).
    fn outline(items: u64, faces: &[f64], gaps: &[([f64; 2], [f64; 2], f64)], hits: &[([f64; 2], u64, u64)]) -> Value {
        json!({"edge_cuts_items": items, "snap_um_used": 10.0, "face_count": faces.len(),
            "faces": faces.iter().map(|a| json!({"area_mm2": a, "perimeter_mm": 140.0, "bbox": [100.0, 100.0, 140.0, 130.0], "vertices": 4, "holes": []})).collect::<Vec<_>>(), "micron_seams": [],
            "open_gaps": gaps.iter().map(|(a, b, d)| json!({"from": a, "to": b, "distance_um": d, "vertices": 5})).collect::<Vec<_>>(),
            "self_intersections": hits.iter().map(|(at, a, b)| json!({"at": at, "loop_a": a, "loop_b": b})).collect::<Vec<_>>(), "min_radius_mm": null, "arc_count": 0, "unread_edge_items": 0})
    }
    #[test] fn a_closed_outline_passes_and_an_open_one_says_where() {
        assert_eq!(outline_closed(&outline(1, &[1200.0], &[], &[])), Some(vec![]));
        assert_eq!(outline_closed(&outline(4, &[], &[([100.0, 100.0], [100.05, 100.0], 50.0)], &[])), Some(vec!["no closed outline: what is drawn on Edge.Cuts encloses no area".to_string(), "open run on Edge.Cuts: its ends at (100, 100) and (100.05, 100) are 0.050 mm apart".to_string()]));
        // a closed board with a stray open run beside it still fails, and says where; a seam the reading closed itself and a cutout are no findings
        assert_eq!(outline_closed(&outline(6, &[1200.0], &[([10.0, 20.5], [30.1234, -0.0001], 36123.4)], &[])), Some(vec!["open run on Edge.Cuts: its ends at (10, 20.5) and (30.123, 0) are 36.123 mm apart".to_string()]));
        let mut seam = outline(4, &[100.0], &[], &[]); seam["micron_seams"] = json!([{"from":[0.0, 10.0],"to":[0.0025, 0.0],"distance_um":2.5}]); seam["faces"][0]["holes"] = json!([{"area_mm2":100.0,"perimeter_mm":40.0,"bbox":[10.0, 10.0, 20.0, 20.0],"vertices":4}]);
        assert_eq!(outline_closed(&seam), Some(vec![])); assert_eq!(read("outline_closed", "", &seam), Some(vec![]));
        // a reading made before the guard existed has no count of unread shapes: it is read as it always was
        let mut old = outline(1, &[1200.0], &[], &[]); old.as_object_mut().unwrap().remove("unread_edge_items"); assert_eq!(outline_closed(&old), Some(vec![]));
    }
    #[test] fn no_outline_and_an_outline_that_crosses_itself_fail() {
        assert_eq!(outline_closed(&outline(0, &[], &[], &[])), Some(vec!["nothing is drawn on Edge.Cuts: the board has no outline".to_string()]));
        assert_eq!(outline_closed(&outline(1, &[0.0], &[], &[([105.0, 105.0], 0, 0)])), Some(vec!["no closed outline: what is drawn on Edge.Cuts encloses no area".to_string(), "a shape on Edge.Cuts crosses itself at (105, 105)".to_string()]), "a bow tie encloses nothing");
        assert_eq!(outline_closed(&outline(2, &[1200.0], &[], &[([120.0, 100.0], 0, 1)])), Some(vec!["two shapes on Edge.Cuts cross each other at (120, 100)".to_string()]));
    }
    #[test] fn two_outlines_are_not_one_board() {
        assert_eq!(outline_closed(&outline(2, &[1200.0, 400.0], &[], &[])), Some(vec!["2 separate closed outlines, where one board shape is expected".to_string()]));
        assert_eq!(outline_closed(&outline(3, &[1200.0, 400.0, 0.0], &[], &[])), Some(vec!["2 separate closed outlines, where one board shape is expected".to_string()]), "a shape that encloses nothing is not counted as a board");
    }
    #[test] fn an_outline_backplane_cannot_read_passes_nothing() {
        for v in [Value::Null, json!("the saved board could not be read"), json!({"face_count":1}), json!({"face_count":"1","faces":[],"open_gaps":[],"self_intersections":[]}), json!({"sheets":[]})] { assert_eq!(outline_closed(&v), None, "{v}"); assert!(!is_outline(&v) && !is_report("outline", &v)) }
        // a closed face, and a curve or a footprint's shape on Edge.Cuts beside it that the reading did not follow: not passed, not failed
        let mut a = outline(2, &[1200.0], &[], &[]); assert!(is_outline(&a) && is_report("outline", &a)); a["unread_edge_items"] = json!(1); assert_eq!(outline_closed(&a), None);
        let mut b = outline(3, &[], &[([0.0, 0.0], [5.0, 0.0], 5000.0)], &[]); b["unread_edge_items"] = json!(2); assert_eq!(outline_closed(&b), None, "nor is its gap a finding: the curve may close it");
        assert_eq!(read("outline_closed", "", &a), None);
    }
    #[test] fn each_check_is_told_with_where_its_findings_come_from() {
        let one = ["Label not connected [label_dangling]: Label 'PSU_DANGLE'".to_string()];
        assert_eq!(note("erc_sheet:/Power Supply/ (s1)", &one), "erc_sheet:/Power Supply/ (s1): 1 finding in KiCad's own check of the saved files.\n- Label not connected [label_dangling]: Label 'PSU_DANGLE'");
        assert_eq!(note("outline_closed (pl)", &["no closed outline: what is drawn on Edge.Cuts encloses no area".to_string(), "x".to_string()]), "outline_closed (pl): 2 findings in Backplane's own reading of the saved board.\n- no closed outline: what is drawn on Edge.Cuts encloses no area\n- x");
        assert!(note("outline_closed", &one).starts_with("outline_closed: 1 finding in Backplane's own reading of the saved board.\n"));
        // the gates read as they always did
        for g in ["erc_zero", "drc_zero", "unrouted_zero"] { assert_eq!(note(g, &one), format!("{g}: 1 finding in KiCad's own check of the saved files.\n- {}", one[0])) }
    }
}
