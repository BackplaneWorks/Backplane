//! The gates Backplane checks itself, read from KiCad's own report of the saved files (kicad-cli's JSON for an ERC or a DRC). No agent runs
//! for them and none is believed: a milestone that fails one goes back for fixes before any validator is started.
//! And the checks a task names for its own work (`crate::missions::CHECKS`): each has its argument's rule and a reader here. A reader
//! answers None when what it was given could not be read: nothing is assumed passed. The hub fetches what a reader reads.
use serde_json::Value;

/// The report a gate is read from: the schematic's ERC or the board's DRC. None: not a gate Backplane checks itself (the validator's).
pub fn report_of(gate: &str) -> Option<&'static str> { match gate { "erc_zero" => Some("erc"), "drc_zero" | "unrouted_zero" => Some("drc"), _ => None } }
/// Whether `report` is a report of that kind at all. kicad-cli's error text or an empty file passes nothing, and neither does a kind
/// nobody reads. "outline": Backplane's own reading of the board's Edge.Cuts (`is_outline`). "netlist": pin-to-net map object.
/// "bom": Backplane's own reading of the schematic's parts (`parts` array). "gerbers" / "gerbers:<folder>": fresh fab comparison.
pub fn is_report(kind: &str, report: &Value) -> bool {
    let base = kind.split_once(':').map_or(kind, |(k, _)| k);
    match base {
        "erc" => report["sheets"].is_array(),
        "drc" => report["violations"].is_array(),
        "outline" => is_outline(report),
        "netlist" => report.is_object(),
        "bom" => report["parts"].is_array(),
        "gerbers" => report["kept"].is_array() && report["fresh"].is_array() && report["holes"].is_object(),
        _ => false,
    }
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

/// What a task's check reads, as the hub fetches it: KiCad's ERC ("erc"), KiCad's DRC ("drc"), KiCad's netlist ("netlist"),
/// Backplane's own reading of the saved board's outline ("outline"), or Backplane's reading of the schematic's BOM ("bom").
/// None: not a check fetched by a shared kind (e.g. `params_match`).
pub fn reads(check: &str) -> Option<&'static str> {
    match check {
        "erc_sheet" => Some("erc"),
        "outline_closed" => Some("outline"),
        "parity_zero" => Some("drc"),
        "net" => Some("netlist"),
        "bom_complete" => Some("bom"),
        _ => None,
    }
}
/// A task's check (`check`, with its argument `arg`, as `crate::missions::check_of` reads them) read from what it reads (`reads`). None:
/// it could not be read, and nothing is assumed passed. An empty list: it passes. Else what fails it, a line each.
pub fn read(check: &str, arg: &str, input: &Value) -> Option<Vec<String>> {
    match check {
        "erc_sheet" => erc_sheet(input, arg),
        "outline_closed" => outline_closed(input),
        "parity_zero" => parity_zero(input),
        "net" => net(input, arg),
        "bom_complete" => bom_fields(arg).ok().and_then(|fs| bom_complete(input, &fs)),
        "gerbers_match" => gerbers_match(input),
        _ => None,
    }
}
/// What is said of a check whose reader answered None, though the hub had fetched what it reads.
pub fn unread(check: &str) -> &'static str {
    match check {
        "erc_sheet" => "kicad-cli's report of the schematic could not be read",
        "outline_closed" => "the board's outline could not be read",
        "params_match" => "the tasks it needs reported no number to compare",
        "parity_zero" => "kicad-cli's report of the board has no schematic parity list",
        "net" => "kicad-cli's netlist of the schematic could not be read",
        "bom_complete" => "Backplane's reading of the schematic could not be read",
        "gerbers_match" => "the comparison of the exported files could not be read",
        _ => "Backplane has no reader for this check",
    }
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
/// What `params_match` takes: a Python script's path from the project's folder, forward slashes, no drive, no `..`.
pub fn script_arg(arg: &str) -> Result<(), String> {
    if arg.is_empty() { return Err("params_match needs the script's path from the project's folder, e.g. params_match:mech/case.py".into()) }
    if arg.chars().count() > 200 || arg.chars().any(char::is_control) { return Err(format!("params_match: {arg} is not a path Backplane can read")) }
    if arg.contains('\\') || arg.contains(':') || arg.starts_with('/') || arg.starts_with('~') || arg.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(format!("params_match: {arg} must be a path inside the project's folder (forward slashes, no drive, no ..)"))
    }
    if !arg.to_ascii_lowercase().ends_with(".py") { return Err(format!("params_match reads a Python script (.py), not {arg}")) }
    Ok(())
}
/// What `parity_zero` takes: nothing. It compares the project's board with the schematic of the same name beside it.
pub fn parity_arg(arg: &str) -> Result<(), String> {
    if arg.is_empty() { Ok(()) } else { Err("parity_zero takes no argument: it compares the project's board with the schematic of the same name beside it".into()) }
}
/// What `net` takes: `<NET>=<REF.PIN>[,<REF.PIN>...]`. Split at the last `=` so net names may contain `=`, `,`, `/`, `:`, spaces.
pub fn net_arg(arg: &str) -> Result<(&str, Vec<(&str, &str)>), String> {
    let Some((net, pins_str)) = arg.rsplit_once('=') else { return Err("net needs a net and the pins on it, e.g. net:GND=U1.4,C3.2".into()) };
    let (net, pins_str) = (net.trim(), pins_str.trim());
    if net.is_empty() || pins_str.is_empty() { return Err("net needs a net and the pins on it, e.g. net:GND=U1.4,C3.2".into()) }
    let mut pins = vec![];
    for raw in pins_str.split(',') {
        let tok = raw.trim();
        if tok.is_empty() || tok.chars().any(char::is_whitespace) {
            return Err(format!("net: {tok} is not a pin (write REF.PIN with the pin's number, e.g. U1.4)"))
        }
        let Some((r, p)) = tok.rsplit_once('.') else {
            return Err(format!("net: {tok} is not a pin (write REF.PIN with the pin's number, e.g. U1.4)"))
        };
        if r.is_empty() || p.is_empty() {
            return Err(format!("net: {tok} is not a pin (write REF.PIN with the pin's number, e.g. U1.4)"))
        }
        pins.push((r, p));
    }
    Ok((net, pins))
}
/// The seven BOM field names Backplane's schematic reader keeps.
pub const BOM_FIELDS: [&str; 7] = ["mpn", "manufacturer", "lcsc", "mouser", "digikey", "value", "footprint"];
/// What `bom_complete` takes: a comma-separated list of field names from `BOM_FIELDS` (matched ASCII case-insensitively, shown as written).
pub fn bom_fields(arg: &str) -> Result<Vec<String>, String> {
    let arg = arg.trim();
    if arg.is_empty() { return Err("bom_complete needs the fields every part of the BOM must have, e.g. bom_complete:MPN or bom_complete:MPN,LCSC".into()) }
    let (mut out, mut seen) = (vec![], vec![]);
    for raw in arg.split(',') {
        let f = raw.trim();
        if f.is_empty() { return Err(format!("bom_complete: a field name is missing in \"{arg}\"")) }
        let low = f.to_ascii_lowercase();
        if !BOM_FIELDS.contains(&low.as_str()) { return Err(format!("bom_complete does not read the field {f}: it reads MPN, Manufacturer, LCSC, Mouser, DigiKey, Value and Footprint")) }
        if seen.contains(&low) { return Err(format!("bom_complete names {f} twice")) }
        seen.push(low); out.push(f.to_string());
    }
    Ok(out)
}
/// What `gerbers_match` takes: a folder path inside the project (forward slashes, trimmed, leading `./` and trailing `/` dropped).
pub fn folder_arg(arg: &str) -> Result<String, String> {
    let raw = arg.trim();
    if raw.is_empty() { return Err("gerbers_match needs the folder of the exported files, e.g. gerbers_match:mfg/gerbers".into()) }
    let s = raw.strip_prefix("./").unwrap_or(raw).trim_end_matches('/');
    let bad = format!("gerbers_match:{raw} must name a folder inside the project (a path from the project's folder, with no \"..\", no drive and no leading slash), e.g. gerbers_match:mfg/gerbers");
    if s.is_empty() || s.chars().count() > 200 || s.chars().any(char::is_control) || s.contains('\\') || s.contains(':') || s.starts_with('/') || s.starts_with('~') || s.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(bad)
    }
    Ok(s.to_string())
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

/// A plain decimal literal (`allow_under`: Python's `_` between digits): length consumed, or None.
fn scan_digits(b: &[u8], i: usize, allow_under: bool) -> Option<usize> {
    if !b.get(i).is_some_and(u8::is_ascii_digit) { return None }
    let mut j = i + 1;
    while j < b.len() {
        if b[j].is_ascii_digit() { j += 1; }
        else if allow_under && b[j] == b'_' && b.get(j + 1).is_some_and(u8::is_ascii_digit) { j += 2; }
        else { break }
    }
    Some(j)
}
fn scan_num(b: &[u8], allow_under: bool) -> Option<usize> {
    let mut i = if matches!(b.first(), Some(b'+' | b'-')) { 1 } else { 0 };
    if b.get(i) == Some(&b'.') {
        i = scan_digits(b, i + 1, allow_under)?;
    } else {
        i = scan_digits(b, i, allow_under)?;
        if b.get(i) == Some(&b'.') {
            i += 1;
            if let Some(k) = scan_digits(b, i, allow_under) { i = k; }
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(b.get(j), Some(b'+' | b'-')) { j += 1; }
        i = scan_digits(b, j, allow_under)?;
    }
    Some(i)
}
/// A reported value read as a number: plain decimal with optional trailing `mm` (any case). Anything else is not compared.
fn reported_number(v: &str) -> Option<f64> {
    let mut s = v.trim();
    if s.len() >= 2 && s.is_char_boundary(s.len() - 2) && s[s.len() - 2..].eq_ignore_ascii_case("mm") {
        s = s[..s.len() - 2].trim_end_matches(|c| c == ' ' || c == '\t');
    }
    let n = scan_num(s.as_bytes(), false)?;
    if n != s.len() { return None }
    s.parse::<f64>().ok().filter(|x| x.is_finite())
}
enum Assign { Num(String, f64), Calc(String) }
/// Top-level assignments in a Python script (`NAME [: ann] = rhs` or augmented assignment at column 0, outside triple-quoted strings).
/// The last top-level assignment of a name decides.
fn py_assignments(text: &str) -> std::collections::BTreeMap<String, Assign> {
    let mut out = std::collections::BTreeMap::new();
    let mut inside: Option<&'static str> = None;
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    for raw in body.split('\n') {
        let line = raw.trim_end_matches('\r');
        let start_inside = inside.is_some();
        let mut i = 0;
        while i < line.len() {
            if let Some(q) = inside {
                let Some(j) = line[i..].find(q) else { break };
                inside = None; i += j + 3;
            } else {
                let a = line[i..].find("\"\"\"");
                let b = line[i..].find("'''");
                let hit = match (a, b) {
                    (Some(x), Some(y)) => if x <= y { Some((x, "\"\"\"")) } else { Some((y, "'''")) },
                    (Some(x), None) => Some((x, "\"\"\"")),
                    (None, Some(y)) => Some((y, "'''")),
                    (None, None) => None,
                };
                let Some((j, q)) = hit else { break };
                inside = Some(q); i += j + 3;
            }
        }
        if start_inside { continue }
        let b = line.as_bytes();
        if !b.first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') { continue }
        let mut p = 1;
        while b.get(p).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') { p += 1; }
        let name = &line[..p];
        while matches!(b.get(p), Some(b' ' | b'\t')) { p += 1; }
        if b.get(p) == Some(&b':') {
            p += 1;
            while matches!(b.get(p), Some(b' ' | b'\t')) { p += 1; }
            if !b.get(p).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') { continue }
            while b.get(p).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(*c, b'_' | b'.' | b'[' | b']' | b',' | b' ' | b'\t' | b'|')) { p += 1; }
        }
        const AUG: [&str; 12] = ["//=", "**=", "<<=", ">>=", "+=", "-=", "*=", "/=", "%=", "@=", "&=", "|="];
        let rest = &line[p..];
        let op = if rest.starts_with("^=") { Some("^=") }
            else if let Some(a) = AUG.iter().copied().find(|a| rest.starts_with(a)) { Some(a) }
            else if rest.starts_with('=') && !rest.starts_with("==") { Some("=") }
            else { None };
        let Some(op) = op else { continue };
        let rhs = &rest[op.len()..];
        if op != "=" {
            out.insert(name.to_string(), Assign::Calc(format!("{name} {op}{rhs}").trim().to_string()));
            continue
        }
        let r = rhs.trim();
        let plain = scan_num(r.as_bytes(), true).and_then(|n| {
            let tail = r[n..].trim_start_matches(|c| c == ' ' || c == '\t');
            if tail.is_empty() || tail.starts_with('#') {
                let lit = &r[..n];
                lit.replace('_', "").parse::<f64>().ok().filter(|x| x.is_finite()).map(|v| (lit.to_string(), v))
            } else { None }
        });
        if let Some((lit, val)) = plain {
            out.insert(name.to_string(), Assign::Num(lit, val));
        } else {
            let expr = if r.starts_with('"') || r.starts_with('\'') { r } else { r.split('#').next().unwrap_or("").trim() };
            out.insert(name.to_string(), Assign::Calc(expr.to_string()));
        }
    }
    out
}
fn same_num(x: f64, y: f64) -> bool { (x - y).abs() <= 1e-6 * x.abs().max(y.abs()).max(1.0) }
/// `params_match`: compare numeric values reported by needed tasks `(task, key, value)` against plain top-level assignments in a Python
/// script. None when no reported value is numeric (nothing to compare passes nothing). Two needed tasks disagreeing on one key is a finding.
pub fn params(reported: &[(String, String, String)], text: &str) -> Option<Vec<String>> {
    let mut keys: Vec<&str> = vec![];
    let mut by_key: std::collections::BTreeMap<&str, Vec<(&str, &str, f64)>> = std::collections::BTreeMap::new();
    let mut compared = 0usize;
    for (task, key, val) in reported {
        let Some(y) = reported_number(val) else { continue };
        compared += 1;
        if !by_key.contains_key(key.as_str()) { keys.push(key.as_str()); }
        by_key.entry(key.as_str()).or_default().push((task.as_str(), val.trim(), y));
    }
    if compared == 0 { return None }
    let got = py_assignments(text);
    let mut found = vec![];
    for key in keys {
        let entries = &by_key[key];
        let (task0, val0, y0) = entries[0];
        if let Some(&(task_b, val_b, _)) = entries[1..].iter().find(|&&(_, _, y)| !same_num(y0, y)) {
            found.push(format!("{key}: {task0} reported {val0} and {task_b} reported {val_b}"));
            continue
        }
        match got.get(key) {
            None => found.push(format!("{key}: the script does not assign it; the measurer ({task0}) reported {val0}")),
            Some(Assign::Calc(expr)) => {
                let short: String = expr.chars().take(60).collect();
                found.push(format!("{key}: the script computes it ({short}); the measurer ({task0}) reported {val0}, and only a plain number is compared"));
            }
            Some(Assign::Num(lit, x)) if !same_num(*x, y0) => found.push(format!("{key}: the script has {lit}, the measurer ({task0}) reported {val0}")),
            Some(Assign::Num(..)) => {}
        }
    }
    Some(found)
}

/// KiCad DRC rule keys that check schematic-to-board parity. If the board's setup ignores any of these, KiCad did not compare it.
const PARITY: [&str; 5] = ["missing_footprint", "extra_footprint", "duplicate_footprints", "net_conflict", "footprint_symbol_mismatch"];
/// `parity_zero`: the saved board matches the schematic of the same name beside it. Every non-excluded row of `schematic_parity`
/// counts at any severity (KiCad emits parity rows as warnings by default), and any parity check turned off in `ignored_checks` is
/// a finding too. None: not a DRC report with a `schematic_parity` array.
pub fn parity_zero(report: &Value) -> Option<Vec<String>> {
    if !is_report("drc", report) || !report["schematic_parity"].is_array() { return None }
    let mut out = vec![];
    for ig in report["ignored_checks"].as_array().into_iter().flatten() {
        let key = ig["key"].as_str().unwrap_or("");
        if PARITY.contains(&key) {
            let desc = ig["description"].as_str().unwrap_or(key).trim();
            out.push(format!("{desc} [{key}] is turned off in the board's setup: KiCad did not compare it"));
        }
    }
    out.extend(rows(&report["schematic_parity"]).map(line));
    Some(out)
}

/// `net`: every named pin is on the named net in KiCad's schematic netlist ("at least" rule: other pins may be on the net too).
/// A net without a leading `/` also matches `/<net>` if that exists. None: not a netlist object or invalid argument.
pub fn net(netlist: &Value, arg: &str) -> Option<Vec<String>> {
    let obj = netlist.as_object()?;
    let (want, pins) = net_arg(arg).ok()?;
    let has_net = |target: &str| obj.values().any(|m| m.as_object().is_some_and(|ps| ps.values().any(|v| v.as_str() == Some(target))));
    let (exists, shown) = if has_net(want) { (true, want.to_string()) }
        else if !want.starts_with('/') && has_net(&format!("/{want}")) { (true, format!("/{want}")) }
        else { (false, want.to_string()) };
    let mut out = vec![];
    if !exists { out.push(format!("the schematic has no net named {want}")); }
    for (r, p) in pins {
        let Some(pmap) = obj.get(r).and_then(Value::as_object) else {
            out.push(format!("{r}.{p}: the schematic has no part {r}"));
            continue
        };
        match pmap.get(p).and_then(Value::as_str) {
            None => {
                let mut ks: Vec<&str> = pmap.keys().map(String::as_str).collect();
                ks.sort();
                let list = if ks.is_empty() { "none".to_string() } else {
                    let head = ks.iter().take(8).copied().collect::<Vec<_>>().join(", ");
                    if ks.len() > 8 { format!("{head} and {} more", ks.len() - 8) } else { head }
                };
                out.push(format!("{r}.{p}: {r} has no pin {p} in the netlist (its pins: {list})"));
            }
            Some(actual) if actual == shown => {}
            Some(actual) if actual.starts_with("unconnected-(") => out.push(format!("{r}.{p} is not connected to anything ({actual}), not on {shown}")),
            Some(actual) => out.push(format!("{r}.{p} is on net {actual}, not on {shown}")),
        }
    }
    Some(out)
}

/// `bom_complete`: every fitted (`dnp != true`) BOM part has a non-blank, non-`~` value in each named field. None: not a BOM object.
pub fn bom_complete(parts: &Value, fields: &[String]) -> Option<Vec<String>> {
    let list = parts["parts"].as_array()?;
    if list.is_empty() { return Some(vec!["the saved schematic has no part in its BOM".to_string()]) }
    let mut out = vec![];
    for p in list {
        if p["dnp"].as_bool() == Some(true) { continue }
        let r = p["ref"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("a part without a reference");
        let missing: Vec<&str> = fields.iter().filter(|f| {
            let v = p["fields"][f.to_ascii_lowercase()].as_str().map(str::trim).unwrap_or("");
            v.is_empty() || v == "~"
        }).map(String::as_str).collect();
        if missing.len() == 1 { out.push(format!("{r}: no value in field {}", missing[0])); }
        else if missing.len() > 1 { out.push(format!("{r}: no value in fields {}", missing.join(", "))); }
    }
    Some(out)
}

/// `gerbers_match`: compare exported fab files (`kept`) and drill holes against a fresh export (`fresh`) of the saved board.
/// Compares copper, soldermask, paste (when kept), profile, and Excellon drill holes; silkscreen/drawing layers remain the validator's job.
/// Returns None when the report is malformed, has no fresh copper, has duplicate fab keys, or mixes coordinate formats.
pub fn gerbers_match(report: &Value) -> Option<Vec<String>> {
    if !is_report("gerbers", report) { return None }
    let folder = report["folder"].as_str().unwrap_or("the folder");
    let kept = report["kept"].as_array()?;
    let fresh = report["fresh"].as_array()?;
    let holes = &report["holes"];
    let hole_files = holes["files"].as_array()?;
    if kept.is_empty() && hole_files.is_empty() { return Some(vec![format!("no Gerber or drill file in {folder}")]) }
    let fab_kind = |v: &Value| v["function"].as_str().unwrap_or("").split(',').next().unwrap_or("").trim().to_ascii_lowercase();
    let fab_key = |v: &Value| v["function"].as_str().unwrap_or("").trim().to_ascii_lowercase();
    let is_fab = |k: &str| matches!(k, "copper" | "soldermask" | "paste" | "profile");
    let is_needed = |k: &str| matches!(k, "copper" | "soldermask" | "profile");
    let mut fresh_map: std::collections::BTreeMap<String, &Value> = std::collections::BTreeMap::new();
    let mut has_copper = false;
    let mut first_fresh_writer = "";
    for fr in fresh {
        let k = fab_kind(fr);
        if !is_fab(&k) { continue }
        if k == "copper" { has_copper = true; }
        if first_fresh_writer.is_empty() { first_fresh_writer = fr["writer"].as_str().unwrap_or(""); }
        let key = fab_key(fr);
        if fresh_map.insert(key, fr).is_some() { return None }
    }
    if !has_copper { return None }
    let mut kept_map: std::collections::BTreeMap<String, &Value> = std::collections::BTreeMap::new();
    let mut first_kept_writer = "";
    for kr in kept {
        let k = fab_kind(kr);
        if !is_fab(&k) { continue }
        if first_kept_writer.is_empty() { first_kept_writer = kr["writer"].as_str().unwrap_or(""); }
        let key = fab_key(kr);
        if kept_map.insert(key, kr).is_some() { return None }
    }
    let mut out = vec![];
    for fr in fresh {
        let k = fab_kind(fr);
        if !is_needed(&k) { continue }
        let key = fab_key(fr);
        if !kept_map.contains_key(&key) {
            let func = fr["function"].as_str().unwrap_or(&key);
            out.push(format!("{func}: no file in {folder} is this layer"));
        }
    }
    for kr in kept {
        let k = fab_kind(kr);
        if !is_fab(&k) { continue }
        let key = fab_key(kr);
        let func = kr["function"].as_str().unwrap_or(&key);
        let name = kr["name"].as_str().unwrap_or("");
        match fresh_map.get(&key) {
            None => out.push(format!("{func} ({name}): the saved board plots no such layer")),
            Some(fr) => {
                if kr["format"].as_str() != fr["format"].as_str() { return None }
                if kr["drawing"].as_str() != fr["drawing"].as_str() {
                    out.push(format!("{func} ({name}): not what the saved board plots now"));
                }
            }
        }
    }
    let (kh, fh, mn, en) = (holes["kept"].as_u64()?, holes["fresh"].as_u64()?, holes["missing_n"].as_u64()?, holes["extra_n"].as_u64()?);
    if kh < en || fh < mn || (kh - en) != (fh - mn) { return None }
    if hole_files.is_empty() && fh > 0 {
        out.push(format!("no drill file in {folder}: the saved board has {fh} hole{}", if fh == 1 { "" } else { "s" }));
    } else {
        if mn > 0 {
            let first3: Vec<&str> = holes["missing"].as_array().into_iter().flatten().filter_map(Value::as_str).take(3).collect();
            out.push(format!("{mn} hole{} of the saved board {} not in the drill files: {}", if mn == 1 { "" } else { "s" }, if mn == 1 { "is" } else { "are" }, first3.join("; ")));
        }
        if en > 0 {
            let first3: Vec<&str> = holes["extra"].as_array().into_iter().flatten().filter_map(Value::as_str).take(3).collect();
            out.push(format!("{en} hole{} in the drill files {} not on the saved board: {}", if en == 1 { "" } else { "s" }, if en == 1 { "is" } else { "are" }, first3.join("; ")));
        }
    }
    if !out.is_empty() && !first_kept_writer.is_empty() && !first_fresh_writer.is_empty() && first_kept_writer != first_fresh_writer {
        out.push(format!("the files in {folder} were written by {first_kept_writer}; Backplane plots with {first_fresh_writer}: export again with Backplane's kicad-cli"));
    }
    Some(out)
}

/// The most findings of one gate a note carries.
pub const SHOWN: usize = 8;
/// Where a gate's or a check's findings come from, as the words that end the first line of its note: `name` is a gate, a check, or
/// a check as a milestone fails on it (`erc_sheet:/Power Supply/ (s1)`), and is read up to its first colon or space.
fn source(name: &str) -> &'static str {
    match name.split([':', ' ']).next().unwrap_or("") {
        "outline_closed" => "in Backplane's own reading of the saved board.",
        "params_match" => "in Backplane's own reading of the saved script.",
        "net" => "in KiCad's own netlist of the saved schematic.",
        "bom_complete" => "in Backplane's own reading of the saved schematic.",
        "gerbers_match" => "in a fresh export of the saved board.",
        _ => "in KiCad's own check of the saved files.",
    }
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
        assert!(note("params_match:mech/case.py (c1)", &one).starts_with("params_match:mech/case.py (c1): 1 finding in Backplane's own reading of the saved script.\n"));
        assert!(note("parity_zero (l1)", &one).starts_with("parity_zero (l1): 1 finding in KiCad's own check of the saved files.\n"));
        assert!(note("net:GND=U1.4,C3.2 (w1)", &one).starts_with("net:GND=U1.4,C3.2 (w1): 1 finding in KiCad's own netlist of the saved schematic.\n"));
        assert!(note("bom_complete:MPN (b1)", &one).starts_with("bom_complete:MPN (b1): 1 finding in Backplane's own reading of the saved schematic.\n"));
        assert!(note("gerbers_match:mfg/gerbers (g1)", &one).starts_with("gerbers_match:mfg/gerbers (g1): 1 finding in a fresh export of the saved board.\n"));
        // the gates read as they always did
        for g in ["erc_zero", "drc_zero", "unrouted_zero"] { assert_eq!(note(g, &one), format!("{g}: 1 finding in KiCad's own check of the saved files.\n- {}", one[0])) }
    }

    fn rep(rows: &[(&str, &str, &str)]) -> Vec<(String, String, String)> { rows.iter().map(|(t, k, v)| (t.to_string(), k.to_string(), v.to_string())).collect() }
    const SCRIPT: &str = "WIDTH = 80.0  # mm\nBASE: float = 40.0\nUP = 30.0\nT = float(spec[\"thickness\"]) * 25.4\n";
    #[test] fn a_parameter_typed_wrong_is_found() {
        assert_eq!(params(&rep(&[("m1", "WIDTH", "80"), ("m1", "BASE", "40.0 mm"), ("m1", "UP", "3e1")]), SCRIPT), Some(vec![]));
        assert_eq!(params(&rep(&[("m1", "WIDTH", "80"), ("m1", "UP", "31")]), SCRIPT), Some(vec!["UP: the script has 30.0, the measurer (m1) reported 31".to_string()]));
    }
    #[test] fn a_parameter_that_is_missing_is_found() {
        assert_eq!(params(&rep(&[("m1", "WIDTH", "80"), ("m1", "hole_d", "4.5")]), SCRIPT), Some(vec!["hole_d: the script does not assign it; the measurer (m1) reported 4.5".to_string()]));
        assert_eq!(params(&rep(&[("m1", "width", "80")]), SCRIPT), Some(vec!["width: the script does not assign it; the measurer (m1) reported 80".to_string()]), "names match case");
    }
    #[test] fn a_parameter_the_script_computes_is_not_believed() {
        assert_eq!(params(&rep(&[("m1", "T", "1.6")]), SCRIPT), Some(vec!["T: the script computes it (float(spec[\"thickness\"]) * 25.4); the measurer (m1) reported 1.6, and only a plain number is compared".to_string()]));
        let aug = "W = 10.0\nW += 2.0\n";
        assert_eq!(params(&rep(&[("m1", "W", "12.0")]), aug), Some(vec!["W: the script computes it (W += 2.0); the measurer (m1) reported 12.0, and only a plain number is compared".to_string()]));
    }
    #[test] fn only_top_level_code_counts_and_the_last_assignment_decides() {
        let s = "\"\"\"\nW = 999\n\"\"\"\nW = 10\ndef f():\n    W = 20\n    H = 5\nW = 30_0.5 # final\n";
        assert_eq!(params(&rep(&[("m1", "W", "300.5")]), s), Some(vec![]));
        assert_eq!(params(&rep(&[("m1", "H", "5")]), s), Some(vec!["H: the script does not assign it; the measurer (m1) reported 5".to_string()]));
    }
    #[test] fn numbers_are_compared_within_a_millionth() {
        assert_eq!(params(&rep(&[("m1", "WIDTH", "80.0000004")]), SCRIPT), Some(vec![]));
        assert_eq!(params(&rep(&[("m1", "WIDTH", "80.001")]), SCRIPT), Some(vec!["WIDTH: the script has 80.0, the measurer (m1) reported 80.001".to_string()]));
    }
    #[test] fn reports_without_a_number_pass_nothing() {
        assert_eq!(params(&rep(&[("m1", "SKU", "ALU-063"), ("m1", "vout", "3.3 V")]), SCRIPT), None);
        assert_eq!(params(&[], SCRIPT), None);
        assert_eq!(unread("params_match"), "the tasks it needs reported no number to compare");
    }
    #[test] fn two_measurers_that_disagree_are_a_finding() {
        assert_eq!(params(&rep(&[("m1", "WIDTH", "80"), ("m2", "WIDTH", "80.0 mm")]), SCRIPT), Some(vec![]), "agreeing measurers pass");
        assert_eq!(params(&rep(&[("m1", "WIDTH", "80"), ("m2", "WIDTH", "81")]), SCRIPT), Some(vec!["WIDTH: m1 reported 80 and m2 reported 81".to_string()]));
    }
    #[test] fn script_and_parity_arguments_are_checked() {
        assert_eq!(script_arg("mech/case.py"), Ok(())); assert_eq!(script_arg("case.PY"), Ok(()));
        assert_eq!(script_arg("").unwrap_err(), "params_match needs the script's path from the project's folder, e.g. params_match:mech/case.py");
        assert_eq!(script_arg(&format!("{}.py", "a".repeat(200))).unwrap_err(), format!("params_match: {}.py is not a path Backplane can read", "a".repeat(200)));
        for bad in ["mech\\case.py", "C:case.py", "/etc/case.py", "~/case.py", "../case.py", "./case.py", "a//b.py"] {
            assert_eq!(script_arg(bad).unwrap_err(), format!("params_match: {bad} must be a path inside the project's folder (forward slashes, no drive, no ..)"), "{bad}");
        }
        assert_eq!(script_arg("mech/case.scad").unwrap_err(), "params_match reads a Python script (.py), not mech/case.scad");
        assert_eq!(parity_arg(""), Ok(()));
        assert_eq!(parity_arg("board.kicad_pcb").unwrap_err(), "parity_zero takes no argument: it compares the project's board with the schematic of the same name beside it");
    }

    #[test] fn every_parity_finding_counts_whatever_its_severity() {
        let r = json!({"violations":[],"ignored_checks":[{"description":"Footprint doesn't match symbol's footprint filters","key":"footprint_filters_mismatch"},{"description":"Footprint component type doesn't match footprint pads","key":"footprint_type_mismatch"}],
            "schematic_parity":[
                {"type":"missing_footprint","severity":"warning","description":"Missing footprint R1 (1.5K)","items":[]},
                {"type":"net_conflict","severity":"warning","description":"Pad net differs","items":[{"description":"PTH pad 1 of R4"}]},
                {"type":"extra_footprint","severity":"warning","description":"Extra","items":[],"excluded":true}]});
        assert_eq!(parity_zero(&r), Some(vec!["Missing footprint R1 (1.5K) [missing_footprint]".to_string(), "Pad net differs [net_conflict]: PTH pad 1 of R4".to_string()]));
        assert!(failures("drc_zero", &r).is_empty(), "drc_zero only reads errors, while parity_zero catches warnings");
    }
    #[test] fn a_board_that_matches_its_schematic_has_no_parity_finding() {
        let r = json!({"violations":[],"ignored_checks":[{"description":"Footprint doesn't match symbol's footprint filters","key":"footprint_filters_mismatch"}],"schematic_parity":[]});
        assert_eq!(parity_zero(&r), Some(vec![]));
        assert_eq!(read("parity_zero", "", &r), Some(vec![]));
        assert_eq!(reads("parity_zero"), Some("drc"));
    }
    #[test] fn a_parity_check_the_project_turned_off_is_a_finding() {
        let r = json!({"violations":[],"ignored_checks":[{"description":"Missing footprint","key":"missing_footprint"},{"description":"Footprint doesn't match symbol's footprint filters","key":"footprint_filters_mismatch"}],"schematic_parity":[]});
        assert_eq!(parity_zero(&r), Some(vec!["Missing footprint [missing_footprint] is turned off in the board's setup: KiCad did not compare it".to_string()]));
    }
    #[test] fn parity_findings_the_project_made_errors_fail_both_checks() {
        let r = json!({"violations":[],"ignored_checks":[],"schematic_parity":[{"type":"missing_footprint","severity":"error","description":"Missing footprint R1 (1.5K)","items":[]}]});
        assert_eq!(parity_zero(&r), Some(vec!["Missing footprint R1 (1.5K) [missing_footprint]".to_string()]));
        assert_eq!(failures("drc_zero", &r), vec!["Missing footprint R1 (1.5K) [missing_footprint]".to_string()]);
    }
    #[test] fn a_report_without_a_parity_list_passes_nothing() {
        for v in [Value::Null, json!({"violations":[]}), json!({"schematic_parity":[]}), json!({"violations":[],"schematic_parity":"no"})] {
            assert_eq!(parity_zero(&v), None, "{v}");
        }
        assert_eq!(unread("parity_zero"), "kicad-cli's report of the board has no schematic parity list");
    }

    fn rect_pins() -> Value { json!({"C1":{"1":"/rect_out","2":"GND"},"D1":{"1":"/rect_out","2":"Net-(D1-A)"},"R1":{"1":"/signal_in","2":"Net-(D1-A)"},"R2":{"1":"/rect_out","2":"GND"},"V1":{"1":"/signal_in","2":"GND"}}) }
    #[test] fn the_named_pins_must_all_be_on_the_net() {
        assert_eq!(net(&rect_pins(), "GND=C1.2,R2.2,V1.2"), Some(vec![]));
        assert_eq!(read("net", "GND=C1.2,R2.2", &rect_pins()), Some(vec![]), "at-least rule: V1.2 may also be on GND");
        assert_eq!(reads("net"), Some("netlist"));
    }
    #[test] fn a_net_may_be_named_without_its_leading_slash() {
        assert_eq!(net(&rect_pins(), "rect_out=C1.1,D1.1,R2.1"), Some(vec![]));
        assert_eq!(net(&rect_pins(), "/rect_out=C1.1,D1.1,R2.1"), Some(vec![]));
    }
    #[test] fn a_pin_on_another_net_or_on_none_is_said_with_where_it_is() {
        assert_eq!(net(&rect_pins(), "VBUS=C1.1,D1.1"), Some(vec![
            "the schematic has no net named VBUS".to_string(),
            "C1.1 is on net /rect_out, not on VBUS".to_string(),
            "D1.1 is on net /rect_out, not on VBUS".to_string()]));
        let mut cut = rect_pins(); cut["C1"]["1"] = json!("unconnected-(C1-Pad1)");
        assert_eq!(net(&cut, "rect_out=C1.1,D1.1"), Some(vec!["C1.1 is not connected to anything (unconnected-(C1-Pad1)), not on /rect_out".to_string()]));
    }
    #[test] fn a_part_or_a_pin_the_netlist_does_not_have_is_a_finding() {
        assert_eq!(net(&rect_pins(), "GND=C1.2,R9.1,D1.3"), Some(vec![
            "R9.1: the schematic has no part R9".to_string(),
            "D1.3: D1 has no pin 3 in the netlist (its pins: 1, 2)".to_string()]));
    }
    #[test] fn a_net_name_may_hold_commas_and_equal_signs() {
        let p = json!({"C201":{"1":"/ampli_ht_vertical/Vpil_0_3,3V"},"U201":{"3":"/ampli_ht_vertical/Vpil_0_3,3V","4":"V=3.3"}});
        assert_eq!(net(&p, "/ampli_ht_vertical/Vpil_0_3,3V=C201.1,U201.3"), Some(vec![]));
        assert_eq!(net(&p, "V=3.3=U201.4"), Some(vec![]));
    }
    #[test] fn what_is_no_netlist_passes_nothing() {
        for v in [Value::Null, json!("err"), json!([])] { assert_eq!(net(&v, "GND=C1.2"), None, "{v}"); assert!(!is_report("netlist", &v)) }
        assert_eq!(net(&rect_pins(), "bad"), None);
        assert_eq!(unread("net"), "kicad-cli's netlist of the schematic could not be read");
    }

    fn mini_bom() -> Value { json!({"parts":[
        {"ref":"R1","dnp":false,"fields":{"lcsc":"C98220","value":"10k","footprint":"R_0603","mpn":"RC0603FR-0710KL"}},
        {"ref":"R2","dnp":false,"fields":{"value":"10k","footprint":"R_0603","mpn":"RC0603FR-0710KL"}},
        {"ref":"R3","dnp":false,"fields":{"value":"4k7","footprint":"R_0603"}},
        {"ref":"R4","dnp":true,"fields":{"value":"0R","footprint":"R_0603"}}]}) }
    #[test] fn every_fitted_part_needs_each_named_field() {
        assert_eq!(read("bom_complete", "Value,Footprint", &mini_bom()), Some(vec![]));
        assert_eq!(read("bom_complete", "MPN", &mini_bom()), Some(vec!["R3: no value in field MPN".to_string()]));
        assert_eq!(read("bom_complete", "MPN,LCSC", &mini_bom()), Some(vec!["R2: no value in field LCSC".to_string(), "R3: no value in fields MPN, LCSC".to_string()]));
        assert_eq!(reads("bom_complete"), Some("bom"));
    }
    #[test] fn a_blank_value_is_no_value_and_a_name_is_read_whatever_its_case() {
        let b = json!({"parts":[{"ref":"U1","dnp":false,"fields":{"mpn":"~","lcsc":"   "}},{"ref":"","dnp":false,"fields":{}}]});
        assert_eq!(read("bom_complete", "mpn,lcsc", &b), Some(vec!["U1: no value in fields mpn, lcsc".to_string(), "a part without a reference: no value in fields mpn, lcsc".to_string()]));
    }
    #[test] fn a_schematic_with_no_part_and_a_reading_that_is_none_pass_nothing() {
        assert_eq!(bom_complete(&json!({"parts":[]}), &["MPN".to_string()]), Some(vec!["the saved schematic has no part in its BOM".to_string()]));
        for v in [Value::Null, json!({}), json!({"parts":"no"})] { assert_eq!(bom_complete(&v, &["MPN".to_string()]), None, "{v}"); assert!(!is_report("bom", &v)) }
        assert_eq!(unread("bom_complete"), "Backplane's reading of the schematic could not be read");
    }

    fn gb_row(name: &str, func: &str, draw: &str) -> Value {
        json!({"name": name, "function": func, "format": "%FSLAX46Y46*%", "writer": "KiCad,Pcbnew,10.99", "drawing": draw, "lines": 10})
    }
    fn gb_rep(kept: Vec<Value>, fresh: Vec<Value>, holes: Value) -> Value { json!({"folder": "mfg/gerbers", "kept": kept, "fresh": fresh, "holes": holes}) }
    fn ok_holes() -> Value { json!({"files": ["b-PTH.drl"], "kept": 33, "fresh": 33, "missing_n": 0, "missing": [], "extra_n": 0, "extra": []}) }
    #[test] fn a_fresh_set_matches() {
        let rows = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaaaaaaaaaaaaaa"), gb_row("bot.gbl", "Copper,L2,Bot", "bbbbbbbbbbbbbbbb"), gb_row("edge.gm1", "Profile,NP", "cccccccccccccccc"), gb_row("silk.gto", "Legend,Top", "dddddddddddddddd")];
        let mut fresh = rows.clone(); fresh[3]["drawing"] = json!("eeeeeeeeeeeeeeee");
        let r = gb_rep(rows, fresh, ok_holes());
        assert!(is_report("gerbers:mfg/gerbers", &r));
        assert_eq!(gerbers_match(&r), Some(vec![]), "silkscreen differences are ignored");
    }
    #[test] fn a_changed_track_is_found() {
        let kept = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaaaaaaaaaaaaaa"), gb_row("bot.gbl", "Copper,L2,Bot", "1111111111111111")];
        let fresh = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaaaaaaaaaaaaaa"), gb_row("bot.gbl", "Copper,L2,Bot", "2222222222222222")];
        assert_eq!(gerbers_match(&gb_rep(kept, fresh, ok_holes())), Some(vec!["Copper,L2,Bot (bot.gbl): not what the saved board plots now".to_string()]));
    }
    #[test] fn a_changed_hole_is_found_though_no_gerber_changed() {
        let rows = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaaaaaaaaaaaaaa")];
        let holes = json!({"files": ["b-PTH.drl"], "kept": 33, "fresh": 33, "missing_n": 1, "missing": ["1.200 mm at 141.605, -99.695"], "extra_n": 1, "extra": ["1.000 mm at 141.605, -99.695"]});
        assert_eq!(gerbers_match(&gb_rep(rows.clone(), rows, holes)), Some(vec![
            "1 hole of the saved board is not in the drill files: 1.200 mm at 141.605, -99.695".to_string(),
            "1 hole in the drill files is not on the saved board: 1.000 mm at 141.605, -99.695".to_string()]));
    }
    #[test] fn a_missing_layer_or_drill_file_is_found() {
        let kept = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaaaaaaaaaaaaaa")];
        let fresh = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaaaaaaaaaaaaaa"), gb_row("bot.gbl", "Copper,L2,Bot", "bbbbbbbbbbbbbbbb")];
        let nodrill = json!({"files": [], "kept": 0, "fresh": 5, "missing_n": 5, "missing": [], "extra_n": 0, "extra": []});
        assert_eq!(gerbers_match(&gb_rep(kept, fresh.clone(), nodrill)), Some(vec![
            "Copper,L2,Bot: no file in mfg/gerbers is this layer".to_string(),
            "no drill file in mfg/gerbers: the saved board has 5 holes".to_string()]));
        assert_eq!(gerbers_match(&gb_rep(vec![], fresh, json!({"files": [], "kept": 0, "fresh": 0, "missing_n": 0, "missing": [], "extra_n": 0, "extra": []}))), Some(vec!["no Gerber or drill file in mfg/gerbers".to_string()]));
    }
    #[test] fn two_files_for_one_layer_pass_nothing() {
        let kept = vec![gb_row("a.gtl", "Copper,L1,Top", "aaaa"), gb_row("b.gtl", "Copper,L1,Top", "aaaa")];
        let fresh = vec![gb_row("a.gtl", "Copper,L1,Top", "aaaa")];
        assert_eq!(gerbers_match(&gb_rep(kept, fresh, ok_holes())), None);
    }
    #[test] fn another_coordinate_format_passes_nothing() {
        let mut kept = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaa")]; kept[0]["format"] = json!("%FSLAX45Y45*%");
        let fresh = vec![gb_row("top.gtl", "Copper,L1,Top", "aaaa")];
        assert_eq!(gerbers_match(&gb_rep(kept, fresh, ok_holes())), None);
    }
}
