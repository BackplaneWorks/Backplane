//! The gates Backplane checks itself, read from KiCad's own report of the saved files (kicad-cli's JSON for an ERC or a DRC). No agent runs
//! for them and none is believed: a milestone that fails one goes back for fixes before any validator is started.
use serde_json::Value;

/// The report a gate is read from: the schematic's ERC or the board's DRC. None: not a gate Backplane checks itself (the validator's).
pub fn report_of(gate: &str) -> Option<&'static str> { match gate { "erc_zero" => Some("erc"), "drc_zero" | "unrouted_zero" => Some("drc"), _ => None } }
/// Whether `report` is a report of that kind at all. kicad-cli's error text or an empty file passes nothing.
pub fn is_report(kind: &str, report: &Value) -> bool { if kind == "erc" { report["sheets"].is_array() } else { report["violations"].is_array() } }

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

/// The most findings of one gate a note carries.
pub const SHOWN: usize = 8;
/// A failed gate as the orchestrator is told it: how many, and the first of them.
pub fn note(gate: &str, found: &[String]) -> String {
    let mut s = format!("{gate}: {} finding{} in KiCad's own check of the saved files.", found.len(), if found.len() == 1 { "" } else { "s" });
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
}
