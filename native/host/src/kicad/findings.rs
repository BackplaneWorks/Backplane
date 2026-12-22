//! Design findings: one list for everything that checks a design (DRC and ERC now; later the design review's datasheet, BOM, Gerber
//! and fab-rule checks), each finding anchored to the items and the place it is about, so any client (desktop panel, phones beside
//! their viewers) can list it, light it and cross-probe it, and an agent can be handed it to fix. Pure: kicad-cli's JSON reports in,
//! findings, counts, the re-run policy and the messages out. The hub side (runs, state, RPCs) is kicad/checkrun.rs.
use serde_json::{json, Value};
use std::collections::HashMap;

/// What a finding points at: one item of the design (a pad, a symbol pin, a track, a label), or only a place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Anchor {
    /// "pcb" or "sch"
    pub doc: String,
    /// KiCad's own words for the item ("Pad 1 [GND] of C21 on B.Cu")
    pub text: String,
    /// the item's KIID, when the report has it
    pub uuid: String,
    pub reference: String,
    /// "<reference>.<pin>" ("U3.4")
    pub pin: String,
    pub net: String,
    pub layer: String,
    /// the schematic sheet's path ("/Power/")
    pub sheet: String,
    /// millimetres, in the document's own frame; `at` false when the report gave no position
    pub x: f64,
    pub y: f64,
    pub at: bool,
}

/// One finding. `source` says which check made it ("drc", "erc"; later "datasheet", "bom", "gerber", "fab"); `severity` is
/// "error", "warning", "info" or "excluded"; `rule` the checker's own name for it ("clearance", "pin_not_driven"); `id` is stable
/// across runs while the same items keep the same problem.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Finding { pub id: String, pub source: String, pub severity: String, pub rule: String, pub title: String, pub detail: String, pub anchors: Vec<Anchor>, pub fix: String }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts { pub error: usize, pub warning: usize, pub info: usize, pub excluded: usize }
impl Counts {
    pub fn to_json(&self) -> Value { json!({"error": self.error, "warning": self.warning, "info": self.info, "excluded": self.excluded}) }
    /// What is not excluded.
    pub fn open(&self) -> usize { self.error + self.warning + self.info }
}
pub fn counts(fs: &[Finding]) -> Counts {
    let mut c = Counts::default();
    for f in fs { match f.severity.as_str() { "error" => c.error += 1, "warning" => c.warning += 1, "excluded" => c.excluded += 1, _ => c.info += 1 } }
    c
}

// Reading KiCad's words for an item -------------------------------------------------------------------------------------------

fn is_ref(s: &str) -> bool { super::xprobe::is_reference(s) }
/// The word after the last " on " up to a comma or " - " ("Micro via [GND] on F.Cu - In1.Cu" -> "F.Cu").
fn layer_of(d: &str) -> String {
    let Some(i) = d.rfind(" on ") else { return String::new() };
    d[i + 4..].split([',', ' ']).next().unwrap_or("").to_string()
}
/// The first [..]: a board item's net ("<no net>" is none).
fn bracket(d: &str) -> String {
    let (Some(a), Some(b)) = (d.find('['), d.find(']')) else { return String::new() };
    if b <= a { return String::new() }
    let n = &d[a + 1..b];
    if n.starts_with('<') { String::new() } else { n.to_string() }
}
fn quoted(d: &str) -> String { let mut it = d.splitn(3, '\''); it.next(); match (it.next(), it.next()) { (Some(q), Some(_)) => q.to_string(), _ => String::new() } }
fn words(d: &str) -> Vec<&str> { d.split(|c: char| c == ' ' || c == ',').filter(|w| !w.is_empty()).collect() }

/// A board item: its part ("of C21", "Footprint C64"), pad ("Pad 1 ... of C21", "PTH pad SH ... of J5"), net, layer.
pub fn pcb_anchor(d: &str) -> Anchor {
    let ws = words(d);
    let mut a = Anchor { doc: "pcb".into(), text: d.into(), layer: layer_of(d), net: bracket(d), ..Default::default() };
    if let Some(i) = ws.iter().position(|w| *w == "of") { if let Some(r) = ws.get(i + 1).filter(|r| is_ref(r)) { a.reference = r.to_string() } }
    if a.reference.is_empty() && ws.first() == Some(&"Footprint") { if let Some(r) = ws.get(1).filter(|r| is_ref(r)) { a.reference = r.to_string() } }
    if !a.reference.is_empty() {
        if let Some(i) = ws.iter().position(|w| w.eq_ignore_ascii_case("pad")) {
            if let Some(n) = ws.get(i + 1).filter(|n| !n.starts_with('[') && **n != "of") { a.pin = format!("{}.{n}", a.reference) }
        }
    }
    a
}
/// A schematic item: "Symbol U5 Pin F2 [~{RESET}, Input, Line]", "Symbol D1 [LED_ARGB]", "Label 'SWD.CLK'", "Global Label 'X'".
pub fn sch_anchor(d: &str, sheet: &str) -> Anchor {
    let ws = words(d);
    let mut a = Anchor { doc: "sch".into(), text: d.into(), sheet: sheet.into(), ..Default::default() };
    if ws.first() == Some(&"Symbol") {
        if let Some(r) = ws.get(1).filter(|r| is_ref(r)) {
            a.reference = r.to_string();
            if ws.get(2) == Some(&"Pin") { if let Some(n) = ws.get(3).filter(|n| !n.starts_with('[')) { a.pin = format!("{r}.{n}") } }
        }
    } else if ws.iter().any(|w| *w == "Label") {
        a.net = quoted(d);
    } else if let Some(i) = ws.iter().position(|w| *w == "of") {
        if let Some(r) = ws.get(i + 1).filter(|r| is_ref(r)) { a.reference = r.to_string() }
    }
    a
}

// Ids, fixes, the reports ------------------------------------------------------------------------------------------------------

fn fnv64(s: &str) -> u64 { s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)) }
/// A finding's id from what it is about, not how big it is: source, rule, sheet and the items' KIIDs (sorted), or with no KIIDs the
/// items' words. The measured numbers in the title ("actual 0.0250 mm") are left out, so moving a track a little keeps the id.
/// A missing connection is keyed by its nets: kicad-cli names any one of the equally short ratsnest edges, so the items (and their KIIDs)
/// of the same missing connection change from run to run (Hubble_DK: 1 to 3 of 251 in every run, 2026-11-12).
pub fn base_id(f: &Finding) -> String {
    let by_net = f.rule == "unconnected_items" && f.anchors.iter().any(|a| !a.net.is_empty());
    let mut keys: Vec<String> = f.anchors.iter().map(|a| if by_net { a.net.clone() } else if a.uuid.is_empty() { a.text.clone() } else { a.uuid.clone() }).collect();
    keys.sort();
    if by_net { keys.dedup() }
    let sheet = f.anchors.first().map(|a| a.sheet.as_str()).unwrap_or("");
    let what = if keys.is_empty() { f.title.clone() } else { keys.join("\u{1}") };
    format!("{}:{:016x}", f.source, fnv64(&format!("{}\u{2}{}\u{2}{sheet}\u{2}{what}", f.source, f.rule)))
}
/// Ids for a whole run: a repeat of the same id (two findings of one rule on the same items) gets "~2", "~3"... in report order.
pub fn assign_ids(fs: &mut [Finding]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for f in fs.iter_mut() {
        let b = base_id(f);
        let n = seen.entry(b.clone()).or_insert(0); *n += 1;
        f.id = if *n == 1 { b } else { format!("{b}~{n}") };
    }
}
/// A short hint of the usual fix, for the person and the agent (empty when there is no general one).
pub fn fix_hint(source: &str, rule: &str) -> &'static str {
    match (source, rule) {
        ("drc", "clearance") | ("drc", "hole_clearance") | ("drc", "hole_to_hole") => "Move the items apart, or set the clearance the design really needs in the board's rules",
        ("drc", "shorting_items") => "Two nets touch: move or reroute one of the items",
        ("drc", "unconnected_items") => "Route the missing connection (or refill the zones if a zone should join them)",
        ("drc", "track_dangling") | ("drc", "via_dangling") => "Remove the stub, or route it to where it was going",
        ("drc", "courtyards_overlap") | ("drc", "pth_inside_courtyard") | ("drc", "npth_inside_courtyard") => "Move the parts apart so their courtyards no longer overlap",
        ("drc", "copper_outside_board") | ("drc", "copper_edge_clearance") => "Move the copper inside the board outline, keeping the edge clearance",
        ("drc", "silk_overlap") | ("drc", "silk_over_copper") | ("drc", "silk_edge_clearance") => "Move or shrink the silkscreen text or graphic",
        ("drc", "solder_mask_bridge") => "Separate the pads or adjust the solder mask expansion",
        ("drc", "lib_footprint_mismatch") | ("drc", "lib_footprint_issues") => "Update the footprint from its library, or accept the local change",
        ("drc", "isolated_copper") => "Remove the island or connect it (zone settings: remove islands)",
        ("drc", "starved_thermal") => "Give the pad more thermal spokes or a direct connection",
        ("drc", "extra_footprint") | ("drc", "missing_footprint") | ("drc", "footprint_symbol_mismatch") | ("drc", "net_conflict") => "Update the board from the schematic",
        ("erc", "pin_not_connected") => "Connect the pin, or place a no-connect flag on it",
        ("erc", "pin_not_driven") | ("erc", "power_pin_not_driven") => "Drive the net from an output or power pin, or add a power flag",
        ("erc", "single_global_label" | "global_label_dangling") => super::sch_audit::GLOBAL_LABEL_FIX,
        ("erc", "label_dangling") => "Connect the label to a wire, or remove it",
        ("erc", "wire_dangling") | ("erc", "unconnected_wire_endpoint") => "Connect or remove the dangling wire",
        ("erc", "lib_symbol_mismatch") | ("erc", "lib_symbol_issues") => "Update the symbol from its library, or accept the local change",
        ("erc", "footprint_link_issues") => "Set a footprint that exists in the libraries",
        ("erc", "duplicate_reference") => "Annotate the schematic again",
        ("erc", "pin_to_pin") => "Check the two pins' electrical types; one of them may be set wrong",
        _ => "",
    }
}
fn severity_of(v: &Value) -> String {
    if v["excluded"].as_bool().unwrap_or(false) { return "excluded".into() }
    match v["severity"].as_str().unwrap_or("warning") { "error" => "error", "exclusion" | "excluded" | "ignore" => "excluded", "info" | "action" => "info", _ => "warning" }.into()
}
/// The detail of a stored exclusion whose sheet is no longer in the schematic.
pub const STALE_SHEET_NOTE: &str = "Excluded for a sheet no longer in the schematic";
fn finding_of(source: &str, v: &Value, anchor: impl Fn(&str) -> Anchor) -> Finding {
    let anchors: Vec<Anchor> = v["items"].as_array().into_iter().flatten().map(|i| {
        let mut a = anchor(i["description"].as_str().unwrap_or(""));
        a.uuid = i["uuid"].as_str().unwrap_or("").into();
        if let (Some(x), Some(y)) = (i["pos"]["x"].as_f64(), i["pos"]["y"].as_f64()) { a.x = x; a.y = y; a.at = true }
        a
    }).collect();
    let rule = v["type"].as_str().unwrap_or("").to_string();
    let mut detail = anchors.iter().map(|a| a.text.as_str()).collect::<Vec<_>>().join("; ");
    // an ERC exclusion stored for a sheet no longer in the schematic (bp.13 batch 8, lane P): on the root sheet, no items; it says why
    if let Some(p) = v["unresolved_sheet_path"].as_str().filter(|p| !p.is_empty()) { detail = format!("{STALE_SHEET_NOTE} ({p})") }
    Finding { id: String::new(), source: source.into(), severity: severity_of(v), fix: fix_hint(source, &rule).into(), rule, title: v["description"].as_str().unwrap_or("").into(), detail, anchors }
}
/// A report's units to millimetres (KiCad's JSON says "mm" or "in"; a mils report says "mils").
fn scale(j: &Value) -> f64 { match j["coordinate_units"].as_str().unwrap_or("mm") { "in" => 25.4, "mils" => 0.0254, _ => 1.0 } }
fn scaled(mut fs: Vec<Finding>, k: f64) -> Vec<Finding> { if k != 1.0 { for f in &mut fs { for a in &mut f.anchors { a.x *= k; a.y *= k } } } fs }

/// `kicad-cli pcb drc --format json` read into findings (violations, unconnected items, schematic parity), with ids; None when it is
/// no DRC report (a failed run must never read as a clean board).
pub fn drc(text: &str) -> Option<Vec<Finding>> {
    let j: Value = serde_json::from_str(text).ok()?;
    if !j["violations"].is_array() || !j["unconnected_items"].is_array() { return None }
    let mut fs: Vec<Finding> = ["violations", "unconnected_items", "schematic_parity"].iter()
        .flat_map(|k| j[*k].as_array().cloned().unwrap_or_default()).map(|v| finding_of("drc", &v, pcb_anchor)).collect();
    assign_ids(&mut fs);
    Some(scaled(fs, scale(&j)))
}
/// `kicad-cli sch erc --format json` read into findings, each item with its sheet; None when it is no ERC report.
pub fn erc(text: &str) -> Option<Vec<Finding>> {
    let j: Value = serde_json::from_str(text).ok()?;
    let sheets = j["sheets"].as_array()?;
    let mut fs = vec![];
    for s in sheets {
        let path = s["path"].as_str().unwrap_or("/").to_string();
        for v in s["violations"].as_array().into_iter().flatten() { fs.push(finding_of("erc", v, |d| sch_anchor(d, &path))) }
    }
    assign_ids(&mut fs);
    Some(scaled(fs, scale(&j)))
}

// To clients -------------------------------------------------------------------------------------------------------------------

pub fn anchor_json(a: &Anchor) -> Value {
    let mut o = json!({"doc": a.doc, "text": a.text});
    for (k, v) in [("uuid", &a.uuid), ("reference", &a.reference), ("pin", &a.pin), ("net", &a.net), ("layer", &a.layer), ("sheet", &a.sheet)] { if !v.is_empty() { o[k] = json!(v) } }
    if a.at { o["x"] = json!(a.x); o["y"] = json!(a.y) }
    o
}
pub fn to_json(f: &Finding) -> Value {
    json!({"id": f.id, "source": f.source, "severity": f.severity, "rule": f.rule, "title": f.title, "detail": f.detail, "fix": f.fix, "anchors": f.anchors.iter().map(anchor_json).collect::<Vec<_>>()})
}
pub fn from_json(v: &Value) -> Finding {
    let s = |o: &Value, k: &str| o[k].as_str().unwrap_or("").to_string();
    Finding { id: s(v, "id"), source: s(v, "source"), severity: s(v, "severity"), rule: s(v, "rule"), title: s(v, "title"), detail: s(v, "detail"), fix: s(v, "fix"),
        anchors: v["anchors"].as_array().into_iter().flatten().map(|a| Anchor { doc: s(a, "doc"), text: s(a, "text"), uuid: s(a, "uuid"), reference: s(a, "reference"), pin: s(a, "pin"), net: s(a, "net"),
            layer: s(a, "layer"), sheet: s(a, "sheet"), x: a["x"].as_f64().unwrap_or(0.0), y: a["y"].as_f64().unwrap_or(0.0), at: a["x"].is_number() }).collect() }
}

/// Severity order: errors first, exclusions last.
pub fn rank(sev: &str) -> u8 { match sev { "error" => 0, "warning" => 1, "info" => 2, _ => 3 } }
/// The list a client asked for: `severity` ("" all, or "error" / "warning" / "info" / "excluded"), `q` words (each must appear in
/// the rule, title, detail or a name, any case), sorted by severity then rule (report order within a rule, so ids keep their place).
pub fn filter<'a>(fs: &'a [Finding], severity: &str, q: &str) -> Vec<&'a Finding> {
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    let mut out: Vec<&Finding> = fs.iter().filter(|f| severity.is_empty() || f.severity == severity).filter(|f| {
        if words.is_empty() { return true }
        let hay = format!("{} {} {} {}", f.rule, f.title, f.detail, f.anchors.iter().map(|a| format!("{} {} {}", a.reference, a.pin, a.net)).collect::<Vec<_>>().join(" ")).to_lowercase();
        words.iter().all(|w| hay.contains(w))
    }).collect();
    out.sort_by(|a, b| rank(&a.severity).cmp(&rank(&b.severity)).then_with(|| a.rule.cmp(&b.rule)));
    out
}

/// The names a row shows for a finding's items: pins, else parts, else nets, else KiCad's words for the first item ("SW3.1 · GND").
pub fn names(f: &Finding) -> String {
    // a file's finding (a Gerber set's difference) says itself in its detail: "Board only · 0.40 × 1.20 mm"
    if f.anchors.first().map_or(false, |a| a.doc == "file") && !f.detail.is_empty() { return f.detail.clone() }
    let mut v: Vec<String> = vec![];
    for a in &f.anchors {
        // a place in a file (a Gerber set's difference): its layer and where
        if a.doc == "file" && a.at { let n = format!("{} · {:.2}, {:.2}", a.layer, a.x, a.y); if !v.contains(&n) { v.push(n) } continue }
        let n = if !a.pin.is_empty() { a.pin.clone() } else if !a.reference.is_empty() { a.reference.clone() } else if !a.net.is_empty() { a.net.clone() } else { String::new() };
        if !n.is_empty() && !v.contains(&n) { v.push(n) }
    }
    if v.is_empty() { f.anchors.first().map(|a| a.text.clone()).unwrap_or_default() } else { v.join(" · ") }
}
/// A row as the panel draws it: small, so a large board's groups fit in the hub's info.
pub fn row_json(f: &Finding) -> Value {
    let doc = f.anchors.first().map(|a| a.doc.as_str()).unwrap_or(if f.source == "erc" { "sch" } else { "pcb" });
    let mut v = json!({"id": f.id, "source": f.source, "severity": f.severity, "rule": f.rule, "title": f.title, "names": names(f), "doc": doc});
    // a place in a file: the file (a Gerber set), its layer and where, for the viewer to open and zoom on
    if let Some(a) = f.anchors.first().filter(|a| a.doc == "file") { v["file"] = json!(a.text); v["layer"] = json!(a.layer); if a.at { v["at"] = json!(format!("{:.2},{:.2}", a.x, a.y)) } }
    // the fix is not this one finding's but the whole output's: re-export it (the fix button says so)
    if f.fix.starts_with("Re-export") { v["fix_kind"] = json!("reexport") }
    v
}
/// Findings bucketed by (check, rule, excluded) once, in first-seen order, each bucket's rows errors first; then the worst severity
/// first, then the most findings (a stable sort: ties keep first-seen order). `groups_within` renders these at each row budget
/// without walking `fs` again per group.
type Bucket<'a> = (u8, &'a str, &'a str, bool, String, Vec<&'a Finding>);
fn sorted_buckets(fs: &[Finding]) -> Vec<Bucket<'_>> {
    let mut index: std::collections::HashMap<(&str, &str, bool), usize> = std::collections::HashMap::new();
    let mut buckets: Vec<(&str, &str, bool, Vec<&Finding>)> = Vec::new();
    for f in fs {
        let key = (f.source.as_str(), f.rule.as_str(), f.severity == "excluded");
        let i = *index.entry(key).or_insert_with(|| { buckets.push((key.0, key.1, key.2, Vec::new())); buckets.len() - 1 });
        buckets[i].3.push(f);
    }
    let mut gs: Vec<Bucket<'_>> = buckets.into_iter().map(|(src, rule, ex, mut items)| {
        items.sort_by_key(|f| rank(&f.severity));
        let worst = items.first().map(|f| rank(&f.severity)).unwrap_or(3);
        let sev = items.first().map(|f| f.severity.clone()).unwrap_or_default();
        (worst, src, rule, ex, sev, items)
    }).collect();
    gs.sort_by(|a, b| a.0.cmp(&b.0).then(b.5.len().cmp(&a.5.len())));
    gs
}
fn render_groups(buckets: &[Bucket<'_>], per: usize) -> Vec<Value> {
    buckets.iter().map(|(_, src, rule, ex, sev, items)| {
        json!({"source": src, "rule": rule, "severity": sev, "excluded": ex, "n": items.len(), "rows": items.iter().take(per).map(|f| row_json(f)).collect::<Vec<_>>()})
    }).collect()
}
/// The panel's groups: one per check and rule, the worst severity first, then the most findings; each with its count and its first
/// `per` rows (errors first within it). Excluded findings are their own groups, last.
pub fn groups(fs: &[Finding], per: usize) -> Vec<Value> { render_groups(&sorted_buckets(fs), per) }
/// The panel's groups within `budget` bytes of JSON: as many rows per group as fit (at most 25, at least none).
pub fn groups_within(fs: &[Finding], budget: usize) -> Vec<Value> {
    let buckets = sorted_buckets(fs);
    for per in [25usize, 12, 6, 3, 1, 0] { let g = render_groups(&buckets, per); if serde_json::to_string(&g).map_or(0, |t| t.len()) <= budget || per == 0 { return g } }
    vec![]
}

/// What `editor.kicad.select` gets for a finding: its parts, pins and nets, in the editor it belongs to (DRC: the board, ERC: the
/// schematic). A pad selects the pad, not its whole part; a net only when the item has no part (a track, a via, a label), so a
/// clearance between a via and a pad zooms to the pad and the via's net, not to every item of the net. An item
/// with no name at all (a board edge) gives an empty selection: only the editor is shown.
pub fn select_params(f: &Finding) -> Value {
    let (mut refs, mut pins, mut nets): (Vec<String>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
    let push = |v: &mut Vec<String>, s: &str| if !s.is_empty() && !v.iter().any(|x| x == s) { v.push(s.to_string()) };
    for a in &f.anchors {
        if !a.pin.is_empty() { push(&mut pins, &a.pin) } else if !a.reference.is_empty() { push(&mut refs, &a.reference) } else if !a.net.is_empty() { push(&mut nets, &a.net) }
    }
    let doc = f.anchors.first().map(|a| a.doc.as_str()).unwrap_or(if f.source == "erc" { "sch" } else { "pcb" });
    json!({"references": refs, "pins": pins, "nets": nets, "show": if doc == "sch" { "SCH" } else { "PCB" }, "zoom": true})
}

/// The message "Fix with agent" sends: everything the agent needs to find and fix this one finding, by name and place.
pub fn fix_message(f: &Finding, pro: &str) -> String {
    // a file's finding (fab output against its board): the fix is the task (re-export), the finding where and why
    if let Some(a) = f.anchors.first().filter(|a| a.doc == "file") {
        let mut m = format!("{} for {pro}.\n\nWhy: {}", f.fix, f.title);
        if !f.detail.is_empty() { m.push_str(&format!(" ({})", f.detail)) }
        m.push_str(&format!("\nOutput: {}\n", a.text));
        if a.at { m.push_str(&format!("Where: {} at ({:.2}, {:.2}) mm\n", a.layer, a.x, a.y)) }
        m.push_str("\nThen open the Gerbers against the board (Gerbers, vs board) and confirm no differences remain.");
        return m
    }
    let what = match f.source.as_str() { "drc" => "DRC", "erc" => "ERC", s => s };
    let file = std::path::Path::new(pro).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut m = format!("Fix this {what} {} in {file} ({}): {}\n\nRule: {}\nFinding: {}\n", f.severity, pro, f.title, f.rule, f.id);
    if !f.anchors.is_empty() {
        m.push_str("Items:\n");
        for a in &f.anchors {
            let mut line = format!("- {}", a.text);
            let mut bits = vec![];
            if !a.sheet.is_empty() { bits.push(format!("sheet {}", a.sheet)) }
            if a.at { bits.push(format!("at ({:.3}, {:.3}) mm", a.x, a.y)) }
            if !a.uuid.is_empty() { bits.push(format!("KIID {}", a.uuid)) }
            if !bits.is_empty() { line.push_str(&format!(" ({})", bits.join(", "))) }
            m.push_str(&line); m.push('\n');
        }
    }
    if !f.fix.is_empty() { m.push_str(&format!("Usual fix: {}.\n", f.fix)) }
    m.push_str(&format!("\nChange only what this needs, save, and run {what} again to confirm it is gone."));
    m
}

// When to run ----------------------------------------------------------------------------------------------------------------

/// Quiet time after the last save before a run (saves come in bursts: Ctrl+S, an agent's several SaveDocuments).
pub const DEBOUNCE_MS: u64 = 1500;
/// No run while the person worked in KiCad this recently (a drag, a selection): the run takes cores and gigabytes.
pub const QUIET_MS: u64 = 1200;
/// How long a save waits for the agent turn that holds the document to end before it runs anyway.
pub const AGENT_MAX_MS: u64 = 120_000;

/// One check's schedule. Times are the hub's milliseconds; 0 is "never".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sched {
    /// the design revision the last result is of, and the one on disk now
    pub ran_rev: String,
    pub disk_rev: String,
    /// when `disk_rev` was first seen differing from the one before it (the last save)
    pub changed_at: u64,
    /// an explicit Run request from the person or an agent
    pub demand: bool,
    /// an agent turn holds the document's lock, since when
    pub agent_since: u64,
    /// the person's last action in the open KiCad
    pub person_at: u64,
    /// a run going: since when, and of which revision
    pub running_since: u64,
    pub running_rev: String,
    /// An explicit check in KiCad finishes even if a save arrives while it runs.
    pub running_editor: bool,
    /// memory available now (MB; 0 unknown: this platform cannot say), what a run is expected to take at its peak (MB)
    pub free_mb: u64,
    pub need_mb: u64,
    /// another heavy KiCad job running on this machine now, in words ("" none): a DRC or zone fill in the open KiCad, a kicad-cli
    /// that is not ours
    pub heavy: String,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Do { Nothing, Wait(u64), Run, RunEditor, Cancel, /** not now, for this reason; look again in ms */ Defer(String, u64) }

/// Memory kept free for the person's desktop, the hub and KiCad itself beside a run (MB).
pub const MEM_MARGIN_MB: u64 = 1536;
/// How often a deferred run looks again.
pub const DEFER_MS: u64 = 5000;
/// A run's expected peak before it ever ran here (MB), from the document's size (with the library checks left out, a 2.5 MB board's
/// DRC peaked at 0.40 GB and its ERC at 0.27 GB, 2026-11-12). After a run, its measured peak and a tenth.
pub fn need_mb(source: &str, doc_bytes: u64, last_peak_mb: u64) -> u64 {
    if last_peak_mb > 0 { return last_peak_mb + last_peak_mb / 10 }
    let mb = doc_bytes / 1_048_576;
    if source == "drc" { 500 + 150 * mb } else { 500 + 50 * mb }
}
/// The same for a full run (the library checks too: every library of the global tables is loaded).
pub fn need_full_mb(source: &str, doc_bytes: u64, last_peak_mb: u64) -> u64 {
    if last_peak_mb > 0 { return last_peak_mb + last_peak_mb / 10 }
    let mb = doc_bytes / 1_048_576;
    if source == "drc" { 1500 + 1000 * mb } else { 1500 + 500 * mb }
}
/// The library checks (a footprint or symbol against its library copy, a footprint that is in no library) are left out of the hub's
/// kicad-cli runs: they load every library of the global tables (a 2.5 MB board's DRC took 3.8 GB with them, 0.40 GB without;
/// its ERC 1.8 GB and 0.27 GB). KiCad's own checks in the open editor (bp.13 RunChecks) have them.
pub fn library_rule(source: &str, rule: &str) -> bool {
    match source { "drc" => matches!(rule, "lib_footprint_issues" | "lib_footprint_mismatch"), "erc" => matches!(rule, "lib_symbol_issues" | "lib_symbol_mismatch" | "footprint_link_issues"), _ => false }
}
pub const LIBRARY_NOTE: &str = "Library checks are not in the background runs";
/// The most checks that run at once (DRC and ERC side by side: Hubble_DK 1.32 s one after the other, 0.98 s together, the same
/// findings; DRC split into rule groups was slower and took memory per group, so it is not done).
pub const MAX_AT_ONCE: usize = 2;
/// Whether one more run may start now, beside the ones running (their expected peaks, MB): fewer than MAX_AT_ONCE, and memory for all
/// of them at their peaks plus the margin (the running ones may not have reached theirs). free_mb 0 (unknown) counts only.
pub fn admit(free_mb: u64, running: &[u64], need: u64) -> bool {
    running.len() < MAX_AT_ONCE && (free_mb == 0 || free_mb >= running.iter().sum::<u64>() + need + MEM_MARGIN_MB)
}
/// Why a run must wait for the machine ("" when it may go): too little memory free for its expected peak, or another heavy KiCad job.
pub fn machine_guard(s: &Sched) -> String {
    if !s.heavy.is_empty() { return format!("deferred: {} is running", s.heavy) }
    if s.free_mb > 0 && s.free_mb < s.need_mb + MEM_MARGIN_MB { return format!("deferred: low memory ({} MB free, needs about {} MB)", s.free_mb, s.need_mb) }
    String::new()
}

/// The re-run policy: Run when the design on disk differs from the last result's (a save, an agent's turn end) and it has been quiet
/// for DEBOUNCE_MS, the person has not touched KiCad for QUIET_MS and no agent turn holds the document (or it has held it for
/// AGENT_MAX_MS); Run at once on demand. A run of a revision that is no longer the one on disk is cancelled (a newer save arrived);
/// never two runs of one check at once. Wait(ms) is when to look again. A run that may go is still Deferred while the machine cannot
/// take it (machine_guard), on demand too.
pub fn next(now: u64, s: &Sched) -> Do {
    match next_ignoring_machine(now, s, false) {
        Do::Run => { let why = machine_guard(s); if why.is_empty() { Do::Run } else { Do::Defer(why, DEFER_MS) } }
        d => d,
    }
}
/// Only an explicit request may put markers on the canvas. A watch, save or turn end always
/// uses kicad-cli (Run), even when the project has an editor that supports RunChecks.
pub fn next_ignoring_machine(now: u64, s: &Sched, editor_ready: bool) -> Do {
    let pending = s.disk_rev != s.ran_rev;
    if s.running_since > 0 {
        return if !s.running_editor && pending && !s.running_rev.is_empty() && s.running_rev != s.disk_rev { Do::Cancel } else { Do::Nothing }
    }
    if s.demand { return if editor_ready { Do::RunEditor } else { Do::Run } }
    if !pending { return Do::Nothing }
    let mut wait = 0u64;
    let until = |t: u64, d: u64| (t + d).saturating_sub(now);
    if s.changed_at > 0 { wait = wait.max(until(s.changed_at, DEBOUNCE_MS)) }
    if s.person_at > 0 { wait = wait.max(until(s.person_at, QUIET_MS)) }
    if s.agent_since > 0 && now < s.agent_since + AGENT_MAX_MS { wait = wait.max(until(s.agent_since, AGENT_MAX_MS).min(5000)) }
    if wait > 0 { Do::Wait(wait) } else { Do::Run }
}

/// Where a run that may go runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Place { Here, There, Defer(String) }
/// Here when this machine can take it (machine_guard is ""), unless it is busy (load at or past its cores) and another machine of the
/// person's is set up for checks (`remote`: a host with the same KiCad runtime); there when this machine cannot take it and one is;
/// else deferred with the guard's reason.
pub fn place(guard: &str, remote: bool, busy: bool) -> Place {
    if guard.is_empty() { if busy && remote { Place::There } else { Place::Here } } else if remote { Place::There } else { Place::Defer(guard.to_string()) }
}

/// A run's progress for the bar: kicad-cli says nothing while it runs, so the time so far against the last run's (capped below 1;
/// -1 when there was no last run).
pub fn fraction(elapsed_ms: u64, last_ms: u64) -> f64 { if last_ms == 0 { -1.0 } else { (elapsed_ms as f64 / last_ms as f64).min(0.95) } }

/// The chip's words: "DRC 12 · ERC 3" (errors and warnings, not exclusions), "DRC ✓" when clean, "DRC …" until a first result,
/// "DRC !" when the last run failed; a check the project has not got (no board) is left out. Each check: (state, counts, has a result).
pub fn chip(drc: Option<(&str, Counts, bool)>, erc: Option<(&str, Counts, bool)>) -> String {
    let one = |name: &str, x: Option<(&str, Counts, bool)>| x.map(|(st, c, had)| {
        if st == "failed" { format!("{name} !") } else if !had { format!("{name} …") } else if c.open() == 0 { format!("{name} ✓") } else { format!("{name} {}", c.open()) }
    });
    [one("DRC", drc), one("ERC", erc)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    const DRC: &str = r#"{"coordinate_units":"mm","violations":[
      {"description":"Clearance violation (netclass 'Ground' clearance 0.1000 mm; actual 0.0250 mm)","items":[{"description":"Micro via [GND] on F.Cu - In1.Cu","pos":{"x":103.5,"y":131.5},"uuid":"25be"},{"description":"Pad 1 [/SHPHLD] of SW3 on F.Cu","pos":{"x":103.725,"y":132.175},"uuid":"b3a2"}],"severity":"error","type":"clearance"},
      {"description":"Courtyards overlap","items":[{"description":"Footprint C76","uuid":"c76"},{"description":"Footprint U3","uuid":"u3"}],"severity":"error","type":"courtyards_overlap"},
      {"description":"Track has unconnected end","items":[{"description":"Track [VDD_SENS] on F.Cu, length 1.4500 mm","uuid":"t1"}],"severity":"warning","type":"track_dangling"},
      {"description":"Silkscreen clearance","items":[],"severity":"exclusion","type":"silk_overlap"},
      {"description":"Silkscreen clearance","items":[],"severity":"warning","type":"silk_overlap","excluded":true}],
     "unconnected_items":[{"description":"Missing connection between items","items":[{"description":"PTH pad SH [GND] of J5","uuid":"j5sh"},{"description":"Zone [GND] on B.Cu, priority 0","uuid":"z"}],"severity":"error","type":"unconnected_items"}],
     "schematic_parity":[]}"#;
    const ERC: &str = r#"{"coordinate_units":"mm","sheets":[{"path":"/","violations":[]},{"path":"/Debugger/","violations":[
      {"description":"Input pin not driven by any Output pins","items":[{"description":"Symbol U5 Pin F2 [~{RESET}, Input, Line]","pos":{"x":129.54,"y":137.16},"uuid":"p1"}],"severity":"error","type":"pin_not_driven"},
      {"description":"Label not connected","items":[{"description":"Label 'SWD.CLK'","pos":{"x":63.5,"y":114.3},"uuid":"l1"}],"severity":"error","type":"label_dangling"},
      {"description":"Symbol 'LED_ARGB' doesn't match copy in library 'Device'","items":[{"description":"Symbol D1 [LED_ARGB]","uuid":"d1"}],"severity":"warning","type":"lib_symbol_mismatch"}]}]}"#;

    #[test] fn board_items_are_read_into_names() {
        let a = pcb_anchor("Pad 1 [/SHPHLD] of SW3 on F.Cu");
        assert_eq!((a.reference.as_str(), a.pin.as_str(), a.net.as_str(), a.layer.as_str()), ("SW3", "SW3.1", "/SHPHLD", "F.Cu"));
        let a = pcb_anchor("PTH pad SH [GND] of J5"); assert_eq!((a.pin.as_str(), a.net.as_str()), ("J5.SH", "GND"));
        let a = pcb_anchor("NPTH pad of J5"); assert_eq!((a.reference.as_str(), a.pin.as_str()), ("J5", ""));
        let a = pcb_anchor("Footprint C64"); assert_eq!(a.reference, "C64");
        let a = pcb_anchor("Micro via [GND] on F.Cu - In1.Cu"); assert_eq!((a.reference.as_str(), a.net.as_str(), a.layer.as_str()), ("", "GND", "F.Cu"));
        let a = pcb_anchor("Track [VDD_SENS] on F.Cu, length 1.4500 mm"); assert_eq!((a.net.as_str(), a.layer.as_str()), ("VDD_SENS", "F.Cu"));
        let a = pcb_anchor("Zone 'ref 3V3_DBG (U5)' [3V3_DBG] on In5.Cu, priority 5"); assert_eq!((a.net.as_str(), a.layer.as_str(), a.reference.as_str()), ("3V3_DBG", "In5.Cu", ""));
        let a = pcb_anchor("Segment of U6 on F.Silkscreen"); assert_eq!((a.reference.as_str(), a.layer.as_str()), ("U6", "F.Silkscreen"));
        let a = pcb_anchor("Pad 2 [<no net>] of R1 on F.Cu"); assert_eq!((a.net.as_str(), a.pin.as_str()), ("", "R1.2"));
    }
    #[test] fn schematic_items_are_read_into_names() {
        let a = sch_anchor("Symbol U5 Pin F2 [~{RESET}, Input, Line]", "/Debugger/");
        assert_eq!((a.reference.as_str(), a.pin.as_str(), a.net.as_str(), a.sheet.as_str()), ("U5", "U5.F2", "", "/Debugger/"));
        let a = sch_anchor("Symbol D1 [LED_ARGB]", "/"); assert_eq!((a.reference.as_str(), a.pin.as_str(), a.net.as_str()), ("D1", "", ""));
        assert_eq!(sch_anchor("Label 'SWD.CLK'", "/").net, "SWD.CLK");
        assert_eq!(sch_anchor("Global Label 'VBUS'", "/").net, "VBUS");
    }
    #[test] fn reports_are_read_with_severity_and_places() {
        let d = drc(DRC).unwrap();
        assert_eq!(d.len(), 6);
        let c = counts(&d); assert_eq!((c.error, c.warning, c.excluded), (3, 1, 2));
        assert_eq!(d[0].anchors[1].x, 103.725); assert!(d[0].anchors[1].at); assert!(!d[1].anchors[0].at);
        assert_eq!(d[0].fix, fix_hint("drc", "clearance")); assert!(!d[0].fix.is_empty());
        assert_eq!(d[5].rule, "unconnected_items");
        let e = erc(ERC).unwrap(); assert_eq!(e.len(), 3); assert_eq!(e[0].anchors[0].sheet, "/Debugger/"); assert_eq!(counts(&e).error, 2);
        assert!(drc("{}").is_none() && drc("nope").is_none() && erc("{}").is_none());
        assert_eq!(drc(r#"{"violations":[],"unconnected_items":[]}"#).unwrap().len(), 0);
        let inch = drc(r#"{"coordinate_units":"in","violations":[{"type":"x","severity":"error","description":"d","items":[{"description":"Footprint U1","pos":{"x":1,"y":2}}]}],"unconnected_items":[]}"#).unwrap();
        assert_eq!((inch[0].anchors[0].x, inch[0].anchors[0].y), (25.4, 50.8));
    }
    #[test] fn ids_are_stable_across_runs_and_unique_in_one() {
        let a = drc(DRC).unwrap();
        // the same report again, and one where the via moved (other numbers) and another violation came first
        let moved = DRC.replace("actual 0.0250 mm", "actual 0.0600 mm").replace("103.5", "103.4")
            .replace(r#""violations":["#, r#""violations":[{"description":"Hole clearance","items":[{"description":"Footprint R9","uuid":"r9"}],"severity":"error","type":"hole_clearance"},"#);
        let b = drc(&moved).unwrap();
        assert_eq!(a.iter().map(|f| f.id.clone()).collect::<Vec<_>>(), drc(DRC).unwrap().iter().map(|f| f.id.clone()).collect::<Vec<_>>());
        assert_eq!(b[1].id, a[0].id, "the clearance keeps its id when its numbers change and another finding comes first");
        let mut ids: Vec<&str> = a.iter().map(|f| f.id.as_str()).collect(); ids.sort(); ids.dedup(); assert_eq!(ids.len(), a.len());
        assert!(a[4].id.ends_with("~2"), "two silk findings with no items are told apart: {}", a[4].id);
        assert!(a[0].id.starts_with("drc:"));
        // the same items under another rule, or (ERC) on another sheet, are other findings
        let e1 = erc(ERC).unwrap(); let e2 = erc(&ERC.replace("/Debugger/", "/Debugger2/")).unwrap();
        assert_ne!(e1[0].id, e2[0].id);
        assert_eq!(from_json(&to_json(&a[0])), a[0]);
        // a missing connection keeps its id when kicad-cli names another edge of the same nets
        let other = DRC.replace(r#"{"description":"PTH pad SH [GND] of J5","uuid":"j5sh"}"#, r#"{"description":"Micro via [GND] on In6.Cu - B.Cu","uuid":"v9"}"#);
        assert_eq!(drc(&other).unwrap()[5].id, a[5].id);
    }
    #[test] fn a_finding_selects_its_pads_parts_and_bare_nets() {
        let d = drc(DRC).unwrap();
        assert_eq!(select_params(&d[0]), json!({"references": [], "pins": ["SW3.1"], "nets": ["GND"], "show": "PCB", "zoom": true}));
        assert_eq!(select_params(&d[1])["references"], json!(["C76", "U3"]));
        assert_eq!(select_params(&d[3])["show"], "PCB");
        let e = erc(ERC).unwrap();
        assert_eq!(select_params(&e[0]), json!({"references": [], "pins": ["U5.F2"], "nets": [], "show": "SCH", "zoom": true}));
        assert_eq!(select_params(&e[1])["nets"], json!(["SWD.CLK"]));
    }
    #[test] fn the_fix_message_carries_everything() {
        let d = drc(DRC).unwrap();
        let m = fix_message(&d[0], "/p/Hubble_DK.kicad_pro");
        for want in ["Fix this DRC error in Hubble_DK", "/p/Hubble_DK.kicad_pro", "Clearance violation", "Rule: clearance", &d[0].id, "Pad 1 [/SHPHLD] of SW3 on F.Cu", "at (103.725, 132.175) mm", "KIID b3a2", "Usual fix:"] {
            assert!(m.contains(want), "{want} in {m}")
        }
        assert!(fix_message(&erc(ERC).unwrap()[0], "/p/a.kicad_pro").contains("sheet /Debugger/"));
    }
    #[test] fn the_panel_groups_by_rule_worst_first() {
        let d = drc(DRC).unwrap();
        let g = groups(&d, 25);
        let heads: Vec<(String, u64)> = g.iter().map(|x| (x["rule"].as_str().unwrap().to_string(), x["n"].as_u64().unwrap())).collect();
        assert_eq!(heads[..3].iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), ["clearance", "courtyards_overlap", "unconnected_items"]);
        assert_eq!(heads.last().unwrap(), &("silk_overlap".to_string(), 2), "the excluded ones last");
        assert_eq!(g[0]["rows"][0]["names"], "GND · SW3.1"); assert_eq!(g[0]["rows"][0]["doc"], "pcb");
        assert_eq!(names(&d[1]), "C76 · U3");
        let big: Vec<Finding> = (0..600).map(|i| Finding { id: format!("drc:{i}"), source: "drc".into(), severity: "warning".into(), rule: format!("r{}", i % 15), title: "x".repeat(60), ..Default::default() }).collect();
        let g = groups_within(&big, 40_000); assert!(serde_json::to_string(&g).unwrap().len() <= 40_000); assert_eq!(g.iter().map(|x| x["n"].as_u64().unwrap()).sum::<u64>(), 600, "every finding is counted");
    }
    // The O(groups x findings) grouping as it was before #2010: the bucketed one must give the very same groups, in the same order.
    /// The panel's groups: one per check and rule, the worst severity first, then the most findings; each with its count and its first
    /// `per` rows (errors first within it). Excluded findings are their own groups, last.
    fn old_groups(fs: &[Finding], per: usize) -> Vec<Value> {
        let mut keys: Vec<(String, String, bool)> = vec![];
        for f in fs { let k = (f.source.clone(), f.rule.clone(), f.severity == "excluded"); if !keys.contains(&k) { keys.push(k) } }
        let mut gs: Vec<(u8, usize, Value)> = keys.into_iter().map(|(src, rule, ex)| {
            let mut items: Vec<&Finding> = fs.iter().filter(|f| f.source == src && f.rule == rule && (f.severity == "excluded") == ex).collect();
            items.sort_by_key(|f| rank(&f.severity));
            let worst = items.first().map(|f| rank(&f.severity)).unwrap_or(3);
            let sev = items.first().map(|f| f.severity.clone()).unwrap_or_default();
            (worst, items.len(), json!({"source": src, "rule": rule, "severity": sev, "excluded": ex, "n": items.len(), "rows": items.iter().take(per).map(|f| row_json(f)).collect::<Vec<_>>()}))
        }).collect();
        gs.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        gs.into_iter().map(|g| g.2).collect()
    }
    /// The panel's groups within `budget` bytes of JSON: as many rows per group as fit (at most 25, at least none).
    fn old_groups_within(fs: &[Finding], budget: usize) -> Vec<Value> {
        for per in [25usize, 12, 6, 3, 1, 0] { let g = old_groups(fs, per); if serde_json::to_string(&g).map_or(0, |t| t.len()) <= budget || per == 0 { return g } }
        vec![]
    }
    fn gen_findings(n: usize, seed: u64) -> Vec<Finding> {
        let mut x = seed; let mut r = move |m: u64| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (x >> 33) % m };
        let sevs = ["error", "warning", "info", "excluded", "other"];
        (0..n).map(|i| Finding { id: format!("f{i}"), source: ["drc", "erc", "bom"][r(3) as usize].into(), severity: sevs[r(5) as usize].into(),
            rule: format!("rule{}", r(40)), title: format!("t{}", r(1000)), detail: "d".repeat(r(30) as usize), fix: format!("fix {i}"), ..Default::default() }).collect()
    }
    #[test] fn bucketed_groups_match_the_old_grouping() {
        for (n, seed) in [(0usize, 1u64), (1, 2), (7, 3), (60, 4), (500, 5), (2000, 6)] {
            let fs = gen_findings(n, seed);
            for per in [0usize, 1, 3, 25] { assert_eq!(groups(&fs, per), old_groups(&fs, per), "n={n} per={per}") }
            for budget in [0usize, 500, 5_000, 40_000, usize::MAX] { assert_eq!(groups_within(&fs, budget), old_groups_within(&fs, budget), "n={n} budget={budget}") }
        }
        let d = drc(DRC).unwrap(); assert_eq!(groups(&d, 25), old_groups(&d, 25));
        // timing on 5k findings (report only; `--nocapture` shows it)
        let fs = gen_findings(5000, 42);
        let t = std::time::Instant::now(); for _ in 0..5 { std::hint::black_box(old_groups_within(&fs, 20_000)); } let old_ms = t.elapsed().as_secs_f64() * 1e3 / 5.0;
        let t = std::time::Instant::now(); for _ in 0..5 { std::hint::black_box(groups_within(&fs, 20_000)); } let new_ms = t.elapsed().as_secs_f64() * 1e3 / 5.0;
        eprintln!("perf#2010 findings groups_within 5k: old {old_ms:.2} ms, new {new_ms:.2} ms");
    }
    #[test] fn the_list_filters_and_sorts() {
        let d = drc(DRC).unwrap();
        let all = filter(&d, "", ""); assert_eq!(all.len(), 6);
        assert_eq!(all.iter().map(|f| f.severity.as_str()).collect::<Vec<_>>(), ["error", "error", "error", "warning", "excluded", "excluded"]);
        assert_eq!(filter(&d, "error", "").len(), 3);
        assert_eq!(filter(&d, "", "sw3").len(), 1); assert_eq!(filter(&d, "", "GND clearance").len(), 1); assert_eq!(filter(&d, "", "J5.SH").len(), 1);
        assert_eq!(filter(&d, "warning", "nothing").len(), 0);
    }
    #[test] fn background_checks_use_cli_even_with_a_capable_editor() {
        let mut s = Sched { disk_rev: "a".into(), ..Default::default() };
        let step = |s: &Sched| next_ignoring_machine(20_000, s, true);
        assert_eq!(step(&s), Do::Run, "initial watch");
        s.ran_rev = "a".into();
        s.person_at = 10_000;
        assert_eq!(step(&s), Do::Nothing, "activity alone");
        s.changed_at = 18_000;
        s.disk_rev = "b".into();
        assert_eq!(step(&s), Do::Run, "save after debounce");
        s.agent_since = 12_000;
        assert!(matches!(step(&s), Do::Wait(_)));
        s.agent_since = 0;
        assert_eq!(step(&s), Do::Run, "agent released the document");
        s.running_since = 19_000;
        s.running_rev = "a".into();
        assert_eq!(step(&s), Do::Cancel, "a new save supersedes a CLI run");
        s.running_editor = true;
        assert_eq!(step(&s), Do::Nothing, "finish an explicit editor run first");
    }
    #[test] fn the_rerun_policy() {
        let fresh = Sched { ran_rev: "a".into(), disk_rev: "a".into(), ..Default::default() };
        assert_eq!(next(10_000, &fresh), Do::Nothing);
        assert_eq!(next(10_000, &Sched { demand: true, ..fresh.clone() }), Do::Run, "Run runs a fresh design too");
        // a save: wait out the burst, then run
        let saved = Sched { disk_rev: "b".into(), changed_at: 10_000, ..fresh.clone() };
        assert_eq!(next(10_500, &saved), Do::Wait(1000)); assert_eq!(next(11_500, &saved), Do::Run);
        // the person dragging in KiCad holds it back
        assert_eq!(next(11_500, &Sched { person_at: 11_000, ..saved.clone() }), Do::Wait(700));
        // an agent's turn holds the document: wait for its end (looked at again every 5 s), but not forever
        let agent = Sched { agent_since: 9_000, ..saved.clone() };
        assert_eq!(next(11_500, &agent), Do::Wait(5000));
        assert_eq!(next(9_000 + AGENT_MAX_MS, &agent), Do::Run);
        assert_eq!(next(11_500, &Sched { agent_since: 0, ..agent.clone() }), Do::Run, "the turn ended: run");
        // a run of "b" while "c" is saved is cancelled; a run of the newest is left alone; never two at once
        let running = Sched { running_since: 11_600, running_rev: "b".into(), ..saved.clone() };
        assert_eq!(next(12_000, &running), Do::Nothing);
        assert_eq!(next(12_000, &Sched { disk_rev: "c".into(), ..running.clone() }), Do::Cancel);
        assert_eq!(next(12_000, &Sched { demand: true, ..running.clone() }), Do::Nothing);
        // a first result (none ran yet) is pending too
        assert_eq!(next(20_000, &Sched { ran_rev: String::new(), disk_rev: "a".into(), ..Default::default() }), Do::Run);
        // the machine: a run that may go waits while memory is short or another heavy KiCad job runs; on demand too
        let go = Sched { free_mb: 16_000, need_mb: 4_000, ..saved.clone() };
        assert_eq!(next(11_500, &go), Do::Run);
        let low = Sched { free_mb: 5_000, ..go.clone() };
        assert_eq!(next(11_500, &low), Do::Defer("deferred: low memory (5000 MB free, needs about 4000 MB)".into(), DEFER_MS));
        assert!(matches!(next(11_500, &Sched { demand: true, ..low.clone() }), Do::Defer(..)));
        assert_eq!(next(11_500, &Sched { free_mb: 0, ..low.clone() }), Do::Run, "a platform that cannot say how much is free is not held back");
        assert_eq!(next(11_500, &Sched { heavy: "a DRC in KiCad".into(), ..go.clone() }), Do::Defer("deferred: a DRC in KiCad is running".into(), DEFER_MS));
        assert_eq!(next(10_500, &low), Do::Wait(1000), "the debounce comes first");
        assert_eq!(next(12_000, &Sched { running_since: 11_600, running_rev: "b".into(), disk_rev: "c".into(), ..low.clone() }), Do::Cancel, "a cancel is never held back");
        assert_eq!(need_mb("drc", 2_520_857, 0), 800); assert_eq!(need_mb("erc", 25_418, 0), 500);
        assert!(library_rule("drc", "lib_footprint_mismatch") && library_rule("erc", "footprint_link_issues") && !library_rule("drc", "clearance") && !library_rule("x", "lib_footprint_issues")); assert_eq!(need_mb("drc", 0, 3800), 4180); assert_eq!(need_full_mb("drc", 2_520_857, 0), 3500);
        assert!(admit(16_000, &[], 400) && admit(16_000, &[400], 300) && !admit(16_000, &[400, 300], 100), "two at once at most");
        assert!(!admit(2_000, &[400], 300), "memory for both peaks and the margin"); assert!(admit(2_300, &[400], 300));
        assert!(admit(0, &[400], 300) && !admit(0, &[1, 1], 1));
        assert_eq!(place("", false, true), Place::Here); assert_eq!(place("", true, false), Place::Here); assert_eq!(place("", true, true), Place::There);
        assert_eq!(place("deferred: low memory", true, false), Place::There); assert_eq!(place("deferred: low memory", false, false), Place::Defer("deferred: low memory".into()));
        assert_eq!(fraction(500, 0), -1.0); assert_eq!(fraction(500, 1000), 0.5); assert_eq!(fraction(5000, 1000), 0.95);
    }
    #[test] fn the_chip() {
        let c = |e, w, x| Counts { error: e, warning: w, info: 0, excluded: x };
        assert_eq!(chip(Some(("fresh", c(2, 10, 3), true)), Some(("stale", c(0, 3, 0), true))), "DRC 12 · ERC 3");
        assert_eq!(chip(Some(("fresh", c(0, 0, 4), true)), Some(("failed", c(0, 0, 0), true))), "DRC ✓ · ERC !");
        assert_eq!(chip(Some(("running", c(0, 0, 0), false)), None), "DRC …");
        assert_eq!(chip(Some(("running", c(1, 0, 0), true)), None), "DRC 1");
        assert_eq!(chip(None, None), "");
    }
}
