//! The design review's deterministic checkers: each reads the design's files (the board, the fab file, the outputs in mfg/, the BOM
//! the hub publishes) and answers findings in lane E's model (kicad/findings.rs), severity "error" (must change), "warning" (should)
//! or "info" (a note), each anchored to what it is about and with a fix an agent can act on. Pure: texts and values in, findings out.
//! Laws `review_check_*`.
use crate::fab::{drc, model::{self, Limit, Opts, Profile, Sel}, project::Choice};
use crate::files::kicad::findings::{Anchor, Finding};
use crate::settings::order_view::{csv_col, csv_rows, REF_COLS, SIDE_COLS};
#[cfg(test)] use serde_json::json;
use serde_json::Value;

pub fn finding(source: &str, severity: &str, rule: &str, title: String, detail: String, anchors: Vec<Anchor>, fix: &str) -> Finding {
    Finding { id: String::new(), source: source.into(), severity: severity.into(), rule: rule.into(), title, detail, anchors, fix: fix.into() }
}
pub fn file_anchor(path: &str) -> Anchor { Anchor { doc: "file".into(), text: path.into(), ..Default::default() } }
fn part_anchor(r: &str, layer: &str, x: f64, y: f64) -> Anchor { Anchor { doc: "pcb".into(), text: format!("Footprint {r}"), reference: r.into(), layer: layer.into(), x, y, at: true, ..Default::default() } }
fn mm(v: f64) -> String { let s = format!("{v:.4}"); format!("{} mm", s.trim_end_matches('0').trim_end_matches('.')) }
fn src(l: &Limit) -> String { format!("{}, read {}", l.source, l.fetched) }

// ---- what the board uses ----

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part { pub reference: String, pub layer: String, pub x: f64, pub y: f64, pub rot: f64, pub smd: bool, pub value: String,
    /// marked do-not-populate; kept out of placement files
    pub dnp: bool, pub no_pos: bool,
    /// distance (mm) from the footprint origin `(0, 0)` to the bounding-box centroid of its electrical pads
    pub pad_offset_mm: f64,
    /// board-space bounding-box centroid `(x, y)` of the footprint's electrical pads, if any pads were parsed
    pub pad_centroid: Option<(f64, f64)> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub copper_layers: usize, pub thickness: Option<f64>,
    /// the narrowest track and where, the smallest via (diameter, drill) and where, the smallest pad hole
    pub track_min: Option<(f64, Anchor)>, pub via_min: Option<(f64, f64, Anchor)>, pub drill_min: Option<(f64, Anchor)>,
    pub parts: Vec<Part>,
}
fn num_after(block: &str, key: &str) -> Option<f64> { let i = block.find(key)? + key.len(); block[i..].split(|c: char| c == ')' || c.is_whitespace()).find(|s| !s.is_empty())?.parse().ok() }
fn str_after(block: &str, key: &str) -> String { block.find(key).map(|i| block[i + key.len()..].split('"').nth(1).unwrap_or("").to_string()).unwrap_or_default() }
/// The top-level forms of a kind ("segment", "via", "footprint"): each from its start to the next top-level form.
fn blocks<'a>(text: &'a str, kind: &str) -> Vec<&'a str> {
    let open = format!("\n\t({kind}"); let mut v = vec![];
    let mut at = 0;
    while let Some(i) = text[at..].find(&open) {
        let s = at + i + 1; let e = text[s + 1..].find("\n\t(").map_or(text.len(), |j| s + 1 + j);
        v.push(&text[s..e]); at = e;
    }
    v
}
/// Scan a .kicad_pcb (stock or the fork's format) for what the review compares with the fab: layers, thickness, the narrowest
/// track, the smallest via and hole, and every footprint's side and place.
pub fn usage(pcb: &str) -> Usage {
    let mut u = Usage::default();
    let b = crate::fab::project::board_opts(pcb);
    u.copper_layers = b["layers"].as_u64().unwrap_or(0) as usize; u.thickness = b["thickness_mm"].as_f64();
    for s in blocks(pcb, "segment").into_iter().chain(blocks(pcb, "arc")) {
        if let Some(w) = num_after(s, "(width ") { if w > 0.0 && u.track_min.as_ref().map_or(true, |(m, _)| w < *m) {
            let a = Anchor { doc: "pcb".into(), text: format!("Track [{}] on {}", str_after(s, "(net "), str_after(s, "(layer ")), net: str_after(s, "(net "), layer: str_after(s, "(layer "), uuid: str_after(s, "(uuid "), x: num_after(s, "(start ").unwrap_or(0.0), y: s.find("(start ").and_then(|i| s[i + 7..].split_whitespace().nth(1)).and_then(|t| t.trim_end_matches(')').parse().ok()).unwrap_or(0.0), at: true, ..Default::default() };
            u.track_min = Some((w, a)) } }
    }
    for v in blocks(pcb, "via") {
        let (Some(d), Some(h)) = (num_after(v, "(size "), num_after(v, "(drill ")) else { continue };
        if u.via_min.as_ref().map_or(true, |(_, mh, _)| h < *mh) {
            let (x, y) = v.find("(at ").map(|i| { let mut it = v[i + 4..].split(|c: char| c.is_whitespace() || c == ')').filter(|s| !s.is_empty()); (it.next().and_then(|s| s.parse().ok()).unwrap_or(0.0), it.next().and_then(|s| s.parse().ok()).unwrap_or(0.0)) }).unwrap_or((0.0, 0.0));
            let micro = { let h = v.trim_start(); h.starts_with("(via micro") || h.starts_with("(via blind") || v.contains("(type micro)") || v.contains("(type blind)") };
            u.via_min = Some((d, h, Anchor { doc: "pcb".into(), text: format!("{}Via [{}]", if micro { "Micro " } else { "" }, str_after(v, "(net ")), net: str_after(v, "(net "), uuid: str_after(v, "(uuid "), x, y, at: true, ..Default::default() }))
        }
    }
    for f in blocks(pcb, "footprint") {
        let r = f.find("(property \"Reference\" ").map(|i| f[i + 22..].split('"').nth(1).unwrap_or("").to_string()).unwrap_or_default();
        let layer = f.find("(layer ").map(|i| f[i + 7..].split('"').nth(1).unwrap_or("").to_string()).unwrap_or_default();
        let place = f.find("(translate ").map(|i| i + 11).or_else(|| f.find("\n\t\t(at ").map(|i| i + 7));
        let mut it = place.map(|i| f[i..].split(|c: char| c.is_whitespace() || c == ')').filter(|s| !s.is_empty()).take(3).map(|s| s.parse::<f64>().unwrap_or(0.0)).collect::<Vec<_>>()).unwrap_or_default().into_iter();
        let (x, y) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
        let rot = f.find("(rotate ").and_then(|i| f[i + 8..].split(')').next()?.trim().parse().ok()).or(it.next()).unwrap_or(0.0);
        let value = f.find("(property \"Value\" ").map(|i| f[i + 18..].split('"').nth(1).unwrap_or("").to_string()).unwrap_or_default();
        let attr: Vec<&str> = f.find("(attr ").and_then(|i| f[i + 6..].split(')').next()).unwrap_or("").split_whitespace().collect();
        let (smd, dnp, no_pos) = (attr.contains(&"smd"), attr.contains(&"dnp"), attr.contains(&"exclude_from_pos_files"));
        let mut pad_bounds: Option<(f64, f64, f64, f64)> = None;
        for p in f.split("(pad ").skip(1) {
            if p.contains(" thru_hole ") || p.contains(" np_thru_hole ") { if let Some(d) = num_after(p, "(drill ").filter(|d| *d > 0.0) {
                if u.drill_min.as_ref().map_or(true, |(m, _)| d < *m) { u.drill_min = Some((d, Anchor { doc: "pcb".into(), text: format!("Pad {} of {r}", p.split('"').nth(1).unwrap_or("")), reference: r.clone(), pin: format!("{r}.{}", p.split('"').nth(1).unwrap_or("")), ..Default::default() })) }
            } }
            if !p.contains(" np_thru_hole ") {
                if let Some(i) = p.find("(at ") {
                    let mut pit = p[i + 4..].split(|c: char| c.is_whitespace() || c == ')').filter(|s| !s.is_empty());
                    if let (Some(px), Some(py)) = (pit.next().and_then(|s| s.parse::<f64>().ok()), pit.next().and_then(|s| s.parse::<f64>().ok())) {
                        pad_bounds = Some(match pad_bounds {
                            Some((x0, x1, y0, y1)) => (x0.min(px), x1.max(px), y0.min(py), y1.max(py)),
                            None => (px, px, py, py),
                        });
                    }
                }
            }
        }
        let (pad_offset_mm, pad_centroid) = match pad_bounds {
            Some((x0, x1, y0, y1)) => {
                let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
                let (s, c) = rot.to_radians().sin_cos();
                // KiCad board coordinates are Y-down with CCW footprint rotation:
                // local +X rotates to (cos, -sin), local +Y rotates to (sin, cos).
                (cx.hypot(cy), Some((x + cx * c + cy * s, y - cx * s + cy * c)))
            }
            None => (0.0, None),
        };
        if !r.is_empty() { u.parts.push(Part { reference: r, layer, x, y, rot, smd, value, dnp, no_pos, pad_offset_mm, pad_centroid }) }
    }
    u
}

// ---- (a) the DRC rules' fab section, (b) the fab's options and limits ----

/// The project's DRC rules against the fab: a missing or stale section (one click fixes it), the person's rules that allow less,
/// the board setup minimums under the fab's.
pub fn drc_section(plan: &drc::Plan, dru_text: &str, dru_rel: &str) -> Vec<Finding> {
    let mut v = vec![];
    if !drc::current(dru_text, plan) {
        let (t, d) = if !drc::present(dru_text) { ("The fab's limits are not in the project's DRC rules", "DRC does not check the board against the fab: tracks, holes, rings and clearances the fab cannot make pass unseen.") }
            else { ("The project's DRC rules have older fab limits", "The fab's profile, the board's options or its net classes changed since the section was written.") };
        v.push(finding("fab", "warning", "fab_rules_section", t.into(), d.into(), vec![file_anchor(dru_rel)], "Call fab_profile with action \"drc\" (the Fab panel's Write): it writes the fab's section and keeps every rule of the project's own"));
    }
    for c in &plan.conflicts { v.push(finding("fab", "warning", "fab_rule_conflict", format!("A project rule allows less than the fab: {c}"), "Where this rule matches, DRC passes what the fab cannot make (the project's rules win where they match).".into(), vec![file_anchor(dru_rel)], "Raise the rule's minimum to the fab's, or narrow its condition to where the design really needs it and confirm the fab can make it")) }
    for c in &plan.costs_more { v.push(finding("fab", "info", "fab_rule_costs_more", format!("A project rule allows what costs more: {c}"), "Not a must-change: the fab makes it, at a higher price.".into(), vec![file_anchor(dru_rel)], "Keep it if the design needs it; otherwise raise it to the fab's base-price limit")) }
    for s in &plan.suggestions {
        v.push(finding("fab", "info", "fab_setup_minimum", format!("Board setup minimum {} is {} mm, the fab's is {} mm", s["key"].as_str().unwrap_or(""), s["project"], s["fab"]),
            format!("Source: {}, read {}. The fab's section in the DRC rules already checks it; raising the board setup's own minimum keeps it if the section is ever removed.", s["source"].as_str().unwrap_or(""), s["fetched"].as_str().unwrap_or("")), vec![], "The person applies it from the Fab panel (Apply); an agent names it, never changes the board setup itself"))
    }
    v
}

fn get<'a>(sel: &'a [Sel], k: &str) -> Option<&'a Sel> { sel.iter().find(|s| s.key == k) }
/// One measured value against a limit: under the free one but within the one that costs more is a note with the cost; under both a
/// must-change; between the fab's and Backplane's recommendation a note.
fn against(out: &mut Vec<Finding>, sel: &[Sel], key: &str, what: &str, v: f64, a: Anchor, recommend: Option<f64>) {
    let Some(s) = get(sel, key) else { return };
    let free = s.free.as_ref().and_then(|l| l.num().map(|n| (n, l))); let extra = s.extra.as_ref().and_then(|l| l.num().map(|n| (n, l)));
    let fix = "Widen it to the fab's free limit, or keep it and accept the extra cost (the fab's profile, tier \"extra\")";
    match (free, extra) {
        (Some((f, l)), _) if v >= f - 1e-9 => if let Some(r) = recommend.filter(|r| v < r - 1e-9) {
            out.push(finding("fab", "info", "fab_recommended", format!("{what} {} meets the fab's {}, under the recommended {}", mm(v), mm(f), mm(r)), format!("Not a must-change. Source of the fab's limit: {}.", src(l)), vec![a], "Widen it where there is room"))
        },
        (Some((f, _)), Some((e, le))) if v >= e - 1e-9 => out.push(finding("fab", "info", "fab_costs_more", format!("{what} {} is under the fab's {} and costs more", mm(v), mm(f)), format!("The fab makes down to {} for more: {}. {}", mm(e), src(le), le.note), vec![a], fix)),
        (Some((f, l)), _) => out.push(finding("fab", "error", "fab_limit", format!("{what} {} is under what the fab can make ({})", mm(v), mm(extra.map_or(f, |x| x.0))), format!("Source: {}. {}", src(l), l.note), vec![a], "Make it at least the fab's limit")),
        (None, Some((e, le))) if v < e - 1e-9 => out.push(finding("fab", "error", "fab_limit", format!("{what} {} is under what the fab can make ({})", mm(v), mm(e)), format!("Source: {}.", src(le)), vec![a], "Make it at least the fab's limit")),
        _ => {}
    }
}
/// The board's options and what it uses against the fab's profile (what DRC rules cannot say): layer count, thickness, finish and
/// colour offered for this board, its size, the narrowest track, the smallest via and hole.
pub fn fab_checks(p: &Profile, c: &Choice, fab_json: &Value, fab_rel: &str, u: &Usage) -> Vec<Finding> {
    let mut v = vec![]; let o: Opts = c.opts(); let sel = model::select(p, &c.kind, &o);
    let fa = || vec![file_anchor(fab_rel)];
    if let Some(m) = get(&sel, "layers_max").and_then(|s| s.free.as_ref()).and_then(Limit::num) { if o.layers > m { v.push(finding("fab", "error", "fab_option", format!("{} copper layers: the fab makes this board kind with at most {m}", o.layers), String::new(), fa(), "Choose another fab or board kind, or fewer layers")) } }
    if u.copper_layers > 0 && (u.copper_layers as f64 - o.layers).abs() > 0.5 { v.push(finding("fab", "error", "fab_option_board", format!("The fab file says {} layers, the board has {}", o.layers, u.copper_layers), "The fab would make what the fab file says.".into(), fa(), "Set options.layers in the fab file to the board's copper layer count")) }
    if let Some(t) = u.thickness.filter(|_| !fab_json["options"]["thickness_mm"].is_null()) { if (t - o.thickness_mm).abs() > 0.05 { v.push(finding("fab", "warning", "fab_option_board", format!("The fab file says {} thick, the board's stackup {}", mm(o.thickness_mm), mm(t)), String::new(), fa(), "Make the fab file's thickness_mm and the board's stackup thickness agree")) } }
    for (key, val) in [("thicknesses", fab_json["options"]["thickness_mm"].clone()), ("finishes", fab_json["options"]["finish"].clone())] {
        if val.is_null() { continue }
        if let Some(l) = get(&sel, key).and_then(|s| s.free.as_ref()) { if let Some(a) = l.value.as_array() { if !a.iter().any(|x| x == &val || x.as_f64().zip(val.as_f64()).map_or(false, |(a, b)| (a - b).abs() < 1e-9)) {
            v.push(finding("fab", "error", "fab_option", format!("{} {val} is not one the fab offers for this board ({})", if key == "finishes" { "Finish" } else { "Thickness" }, a.iter().map(|x| x.to_string().trim_matches('"').to_string()).collect::<Vec<_>>().join(", ")), format!("Source: {}. {}", src(l), l.note), fa(), "Choose one the fab offers"))
        } } }
    }
    let (w, h) = (fab_json["features"]["width_mm"].as_f64(), fab_json["features"]["height_mm"].as_f64());
    if let (Some(w), Some(h)) = (w, h) {
        let (long, short) = if w >= h { (w, h) } else { (h, w) };
        if let Some(l) = get(&sel, "board_min").and_then(|s| s.free.as_ref()) { if short < l.num().unwrap_or(0.0) { v.push(finding("fab", "error", "fab_board_size", format!("The board's {} side is under the fab's smallest, {}", mm(short), mm(l.num().unwrap_or(0.0))), format!("Source: {}.", src(l)), fa(), "Panelize it, or make it bigger")) } }
        let (mx, my) = (get(&sel, "board_max_x").and_then(|s| s.free.as_ref()).and_then(Limit::num), get(&sel, "board_max_y").and_then(|s| s.free.as_ref()).and_then(Limit::num));
        if let (Some(mx), Some(my)) = (mx, my) { if long > mx || short > my { v.push(finding("fab", "error", "fab_board_size", format!("The board, {} by {}, is over the fab's largest {} by {}", mm(long), mm(short), mm(mx), mm(my)), String::new(), fa(), "Make it smaller or split it")) } }
    }
    if let Some((w, a)) = &u.track_min { against(&mut v, &sel, "track_min", "The narrowest track,", *w, a.clone(), model::recommended("track_min").map(|r| r.0)) }
    if let Some((d, h, a)) = &u.via_min {
        let micro = a.text.starts_with("Micro");
        if micro { against(&mut v, &sel, "microvia_hole_min", "The smallest microvia hole,", *h, a.clone(), None) } else {
            against(&mut v, &sel, "via_hole_min", "The smallest via hole,", *h, a.clone(), model::recommended("via_hole_min").map(|r| r.0));
            against(&mut v, &sel, "via_diameter_min", "The smallest via diameter,", *d, a.clone(), model::recommended("via_diameter_min").map(|r| r.0));
        }
    }
    if let Some((d, a)) = &u.drill_min { against(&mut v, &sel, "drill_min", "The smallest pad hole,", *d, a.clone(), None) }
    v.extend(stale(&sel, &crate::fab::gather::today()));
    v
}
/// One note naming each of the board's profile values (its kind and options) that was read more than model::MAX_AGE_DAYS ago (the fab's page could not be read
/// again since): the value may no longer be the fab's.
pub fn stale(sel: &[Sel], today: &str) -> Vec<Finding> {
    let now = model::day(today);
    let old: Vec<String> = sel.iter().flat_map(|s| s.free.iter().chain(s.extra.iter())).filter(|l| now - model::day(&l.fetched) > model::MAX_AGE_DAYS)
        .map(|l| format!("{} ({}, read {}, {} days ago)", model::label(&l.key), l.cost, l.fetched, now - model::day(&l.fetched))).collect();
    if old.is_empty() { return vec![] }
    vec![finding("fab", "info", "fab_stale", format!("{} of the fab's values for this board were read more than {} days ago", old.len(), model::MAX_AGE_DAYS), format!("The fab's pages could not be read again since, so these may no longer be its limits: {}.", old.join("; ")), vec![], "Refresh the fab profile (fab_profile action \"refresh\"); check the values against the fab's pages if it still cannot read them")]
}

// ---- (c) the BOM ----

/// The complete BOM against what ordering needs: an MPN on every line that is placed; with
/// stock data (`stock`, `lifecycle`, `library` on a line, from the BOM's own publisher; never asked of the parts service here) the
/// stock at the project's quantity, a lifecycle that is not ending, and extended parts named. Answers the findings and what it could not check.
pub fn bom(lines: &[Value], boards: u64) -> (Vec<Finding>, Vec<String>) {
    let mut v = vec![]; let mut skipped = vec![];
    let refs = |l: &Value| l["refs"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let anchors = |l: &Value| refs(l).into_iter().map(|r| Anchor { doc: "sch".into(), text: format!("Symbol {r}"), reference: r, ..Default::default() }).collect::<Vec<_>>();
    let describe = |ls: &[&Value], field: &str| ls.iter().map(|l| format!("{} ({})", l[field].as_str().unwrap_or(""), refs(l).join(", "))).collect::<Vec<_>>().join(", ");
    for (fab, group) in crate::files::kicad::bompanel::conflicting_mpns(lines) {
        v.push(finding("bom", "error", "bom_fab_mpn", format!("{fab} is assigned to different part numbers"),
            describe(&group, "mpn"), group.into_iter().flat_map(anchors).collect(),
            "Check the manufacturer's part number against the supplier listing and correct the LCSC or MPN field"));
    }
    let mut footprints = std::collections::BTreeMap::<_, Vec<_>>::new();
    for l in lines.iter().filter(|l| l["dnp"] != true) {
        let mpn = l["mpn"].as_str().unwrap_or("").trim();
        let fp = l["footprint"].as_str().unwrap_or("").trim();
        if !mpn.is_empty() && !fp.is_empty() {
            let maker = l["mfr"].as_str().unwrap_or("").trim();
            footprints.entry((maker, mpn)).or_default().push(l);
        }
    }
    for ((_, mpn), group) in footprints {
        // Alternative land patterns can be intentional. The library name alone cannot prove a bad package.
        if group.iter().skip(1).any(|l| l["footprint"] != group[0]["footprint"]) {
            v.push(finding("bom", "warning", "bom_mpn_footprint", format!("{mpn} has different footprints"),
                describe(&group, "footprint"), group.into_iter().flat_map(anchors).collect(),
                "Check the package dimensions and pin numbering against the datasheet for each footprint"));
        }
    }
    let has_stock = lines.iter().any(|l| l["stock"].is_object() || l["lifecycle"].is_object());
    // Recompute pooled demand at the review's authoritative board quantity so a BOM snapshot
    // published for a different quantity (or unpooled) cannot hide a parts shortage.
    let boards = boards.max(1);
    let mut pool_need: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for l in lines.iter().filter(|l| l["dnp"] != true && !l["stock"]["conflict"].is_object()) {
        if let Some(pool) = crate::files::kicad::bompanel::stock_key(l) {
            let line_need = l["qty"].as_u64().unwrap_or(1).saturating_mul(boards);
            let e = pool_need.entry(pool).or_insert(0);
            *e = e.saturating_add(line_need);
        }
    }
    let mut unchecked = 0usize; let mut pending: Vec<String> = vec![];
    for l in lines.iter().filter(|l| l["dnp"] != true) {
        let rs = refs(l).join(", "); let mpn = l["mpn"].as_str().unwrap_or("").trim();
        if mpn.is_empty() { v.push(finding("bom", "error", "bom_no_mpn", format!("{rs}: no manufacturer part number"), format!("{} {} has no MPN field, so it cannot be bought or assembled.", l["value"].as_str().unwrap_or(""), l["footprint"].as_str().unwrap_or("")), anchors(l), "Find the part (prefer the fab's basic or preferred parts: pcbparts jlc_search) and set the symbol's MPN field")); continue }
        let s = &l["stock"];
        let fallback_need = l["qty"].as_u64().unwrap_or(1).saturating_mul(boards);
        let pooled = crate::files::kicad::bompanel::stock_key(l).and_then(|k| pool_need.get(&k).copied()).unwrap_or(fallback_need);
        if let Some(field) = s["conflict"]["field"].as_str() {
            let (rule, severity) = match field {
                "LCSC" => ("bom_catalog_fab", "error"),
                "manufacturer" => ("bom_catalog_mfr", "warning"),
                _ => ("bom_catalog_mpn", "error"),
            };
            let (asked, got) = (s["conflict"]["asked"].as_str().unwrap_or(""), s["conflict"]["got"].as_str().unwrap_or(""));
            v.push(finding("bom", severity, rule, format!("{rs}: supplier part and {field} disagree"),
                format!("The catalogue lists {got}. The schematic specifies {field} {asked}."),
                anchors(l), "Verify the manufacturer and exact orderable part, including its package suffix, against the supplier listing"));
            continue
        }
        let published_need = s["need"].as_u64();
        let (need, status) = match s["stock"].as_i64() {
            Some(stock) if stock >= 0 && (published_need != Some(pooled) || (stock as u64) < pooled) => {
                (pooled, crate::files::kicad::parts::status(stock, pooled))
            }
            _ => (published_need.unwrap_or(pooled), s["status"].as_str().unwrap_or("")),
        };
        match status {
            "out" => v.push(finding("bom", "error", "bom_stock", format!("{rs} ({mpn}) is out of stock: {need} needed"), format!("Checked {}.", s["checked"]), anchors(l), "Choose an alternative in stock (pcbparts jlc_find_alternatives) and update the MPN")),
            "low" => v.push(finding("bom", "info", "bom_stock_low", format!("{rs} ({mpn}): {} in stock, under five builds' worth", s["stock"]), format!("{need} needed for this order. Checked {}.", s["checked"]), anchors(l), "Order soon, or choose an alternative with more stock")),
            "in" => {}
            "checking" => pending.push(rs.clone()),
            "" if s.is_null() => unchecked += 1,
            _ => unchecked += 1,
        }
        let lc = &l["lifecycle"]; let words = lc["words"].as_str().unwrap_or("");
        match lc["status"].as_str().unwrap_or("") {
            "nrnd" => v.push(finding("bom", "warning", "bom_lifecycle", format!("{rs} ({mpn}) is not recommended for new designs{}", if words.is_empty() { String::new() } else { format!(" ({words})") }), format!("Source: {}.", lc["source"].as_str().unwrap_or("")), anchors(l), "Choose an active alternative")),
            "eol" => v.push(finding("bom", "error", "bom_lifecycle", format!("{rs} ({mpn}) is {}", if words.is_empty() { "at its end of life" } else { words }), format!("Source: {}.", lc["source"].as_str().unwrap_or("")), anchors(l), "Choose an active alternative")),
            _ => {}
        }
        if l["library"]["class"] == "extended" { v.push(finding("bom", "info", "bom_extended", format!("{rs} ({mpn}) is an extended part of the fab's stock"), "The fab charges a loading fee per extended part.".into(), anchors(l), "A basic or preferred equivalent saves the fee (pcbparts jlc_find_alternatives)")) }
    }
    if !pending.is_empty() { skipped.push(format!("BOM stock: lookup pending for {}", pending.iter().take(12).cloned().collect::<Vec<_>>().join("; "))) }
    if has_stock && unchecked > 0 { skipped.push(format!("BOM stock: {unchecked} lines not checked (no lookup key or no answer)")) }
    if lines.is_empty() { skipped.push("BOM: the schematic has no parts to check".into()) }
    else if !has_stock { skipped.push("BOM stock, lifecycle and the fab's library class: no stock data published for this BOM yet".into()) }
    (v, skipped)
}

// ---- (d) the fab outputs ----

/// One set of outputs in mfg/: its folder, files, the board layers its Gerbers say they are, and the drill files' names and texts.
pub struct Outputs { pub dir: String, pub files: Vec<String>, pub layers: Vec<String>, pub drills: Vec<(String, String)> }
/// A layer's Gerber in a set: KiCad's names ("-F_Cu.gtl", "-In1_Cu.g1", "-Edge_Cuts.gm1") or Protel extensions.
fn has_layer(files: &[String], kicad: &str, protel: &str) -> bool {
    files.iter().any(|f| { let l = f.to_ascii_lowercase(); l.contains(&format!("-{}", kicad.to_ascii_lowercase())) || l.ends_with(&format!(".{protel}")) })
}
/// The newest outputs against the board: present, every copper layer, outline, mask and silkscreen, drill files, holes within the fab's.
pub fn outputs(o: Option<&Outputs>, copper: usize, sel: &[Sel]) -> Vec<Finding> {
    let mut v = vec![];
    let Some(o) = o else {
        v.push(finding("outputs", "info", "outputs_none", "No Gerber and drill files in mfg/ yet".into(), "A buy thread exports them when it orders; nothing to check before.".into(), vec![], "Export Gerbers and drill files into mfg/<date>/ (kicad-cli pcb export gerbers / drill)"));
        return v
    };
    let a = || vec![file_anchor(&o.dir)];
    let mut missing: Vec<String> = vec![];
    // (a renamed layer is known by its Gerber's own words, not by the file's name)
    let has = |k: &str| o.layers.contains(&k.replace('_', "."));
    for i in 0..copper {
        let (k, p) = if i == 0 { ("F_Cu".to_string(), "gtl".to_string()) } else if i + 1 == copper { ("B_Cu".to_string(), "gbl".to_string()) } else { (format!("In{i}_Cu"), format!("g{i}")) };
        if !has(&k) && !has_layer(&o.files, &k, &p) { missing.push(k.replace('_', ".")) }
    }
    for (k, p) in [("Edge_Cuts", "gm1"), ("F_Mask", "gts"), ("B_Mask", "gbs")] { if !has(k) && !has_layer(&o.files, k, p) && !(k == "Edge_Cuts" && has_layer(&o.files, "Edge_Cuts", "gko")) { missing.push(k.replace('_', ".")) } }
    if !missing.is_empty() { v.push(finding("outputs", "error", "outputs_layers", format!("The outputs in {} miss {}", o.dir, missing.join(", ")), format!("The board has {copper} copper layers."), a(), "Export every copper layer, the outline (Edge.Cuts), both masks and silkscreens again")) }
    if o.drills.is_empty() { v.push(finding("outputs", "error", "outputs_drill", format!("No drill file in {}", o.dir), String::new(), a(), "Export the drill files (kicad-cli pcb export drill)")) }
    // the smallest tool in the drill files against the fab's smallest hole (laser microvia files against the microvia minimum)
    let floor = |k: &str| get(sel, k).and_then(|s| s.extra.as_ref().or(s.free.as_ref())).and_then(Limit::num);
    for (name, text) in &o.drills {
        let tools: Vec<f64> = text.lines().filter(|l| l.starts_with('T') && l.contains('C')).filter_map(|l| l.split('C').nth(1)?.trim().parse().ok()).collect();
        let Some(min) = tools.iter().cloned().fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t)))) else { continue };
        let laser = !name.contains("PTH") && !name.contains("NPTH") && name.contains('-') && name.to_ascii_lowercase().contains("in");
        let lim = if laser { floor("microvia_hole_min").or(floor("drill_min")) } else { floor("drill_min") };
        if let Some(l) = lim { if min < l - 1e-9 { v.push(finding("outputs", "error", "outputs_drill_size", format!("{name} drills {}, under the fab's smallest {}", mm(min), mm(l)), String::new(), vec![file_anchor(&format!("{}/{name}", o.dir))], "Enlarge those holes on the board and export again")) } }
    }
    v
}

// ---- (e) assembly ----

fn parse_mm_cell(s: &str) -> Option<f64> {
    let trimmed = s.trim().trim_end_matches("mm").trim_end_matches("MM").trim();
    trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
}
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n == 0 { 0.0 } else if n % 2 == 1 { v[n / 2] } else { 0.5 * (v[n / 2 - 1] + v[n / 2]) }
}

/// Placements against the board: parts on both sides (the economic service places one), the placement file in the outputs (every
/// placed part of the board in it, each at the board's side, and off-center footprint origins audited against pad centroids),
/// fiducials when the standard service is needed.
pub fn assembly(u: &Usage, pos: Option<(&str, &str)>, assembled: bool) -> Vec<Finding> {
    const CENTROID_WARN_MM: f64 = 0.5;
    let mut v = vec![];
    if !assembled || u.parts.is_empty() { return v }
    let back: Vec<&Part> = u.parts.iter().filter(|p| p.layer == "B.Cu" && p.smd).collect();
    let front = u.parts.iter().filter(|p| p.layer == "F.Cu" && p.smd).count();
    if !back.is_empty() && front > 0 {
        v.push(finding("assembly", "info", "asm_two_sides", format!("Parts on both sides ({front} on top, {} on the bottom)", back.len()), "Only the standard assembly service places both sides: it costs more and needs edge rails and fiducials.".into(),
            back.iter().take(12).map(|p| part_anchor(&p.reference, &p.layer, p.x, p.y)).collect(), "Move the bottom parts to the top where they fit, or order the standard service"));
        if !u.parts.iter().any(|p| p.reference.to_ascii_uppercase().starts_with("FID")) { v.push(finding("assembly", "warning", "asm_fiducials", "No fiducials, and the standard assembly service needs them".into(), "Three or four 1 mm copper fiducials in a 2 mm mask opening, 3.35 mm or more from the edge (or on the panel's rails).".into(), vec![], "Add fiducials (Fiducial footprints) or ask for them on the panel rails")) }
    }
    if let Some((name, text)) = pos {
        const AGAIN: &str = "Export the placement file again from the saved board, with --exclude-dnp";
        let table = csv_rows(text).unwrap_or_default();
        let Some(at) = table.first().and_then(|h| csv_col(h, &REF_COLS)) else {
            v.push(finding("assembly", "warning", "asm_pos_unread", format!("{name} could not be read: it has no Designator column, or a quote in it is never closed"), "Its parts were not compared with the board.".into(), vec![file_anchor(name)], AGAIN));
            return v
        };
        let side = csv_col(&table[0], &SIDE_COLS);
        let x_col = csv_col(&table[0], &["posx", "mid x", "pos x", "x", "center-x(mm)", "midx"]);
        let y_col = csv_col(&table[0], &["posy", "mid y", "pos y", "y", "center-y(mm)", "midy"]);
        if side.is_none() { v.push(finding("assembly", "warning", "asm_pos_no_side", format!("{name} has no Layer or Side column"), "Which side its parts go on is not said in it, so that was not compared with the board.".into(), vec![file_anchor(name)], AGAIN)) }
        let cell = |r: &Vec<String>, i: usize| r.get(i).map_or(String::new(), |c| c.trim().to_string());
        let rows: Vec<(String, Option<String>, Option<(f64, f64)>)> = table[1..].iter().map(|r| {
            let xy = x_col.and_then(|xi| parse_mm_cell(&cell(r, xi))).zip(y_col.and_then(|yi| parse_mm_cell(&cell(r, yi))));
            (cell(r, at), side.map(|i| cell(r, i)), xy)
        }).collect();
        let off: Vec<&Part> = u.parts.iter().filter(|p| p.dnp && rows.iter().any(|(r, _, _)| r == &p.reference)).collect();
        if !off.is_empty() { v.push(finding("assembly", "warning", "asm_pos_dnp", format!("{name} places {} parts marked do-not-populate: {}", off.len(), off.iter().take(8).map(|p| p.reference.as_str()).collect::<Vec<_>>().join(", ")), "The assembler may fit them.".into(), off.iter().take(12).map(|p| part_anchor(&p.reference, &p.layer, p.x, p.y)).collect(), AGAIN)) }
        let missing: Vec<&Part> = u.parts.iter().filter(|p| p.smd && !p.dnp && !p.no_pos && !p.reference.to_ascii_uppercase().starts_with("FID") && !rows.iter().any(|(r, _, _)| r == &p.reference)).collect();
        if !missing.is_empty() { v.push(finding("assembly", "warning", "asm_pos_missing", format!("{} placed parts are not in {name}: {}", missing.len(), missing.iter().take(8).map(|p| p.reference.as_str()).collect::<Vec<_>>().join(", ")), "The placement file is older than the board.".into(), missing.iter().take(12).map(|p| part_anchor(&p.reference, &p.layer, p.x, p.y)).collect(), "Export the placement file again from the saved board")) }
        let wrong: Vec<String> = rows.iter().filter_map(|(r, side, _)| { let p = u.parts.iter().find(|p| &p.reference == r)?; let bot = side.as_ref()?.to_ascii_lowercase().starts_with('b'); ((p.layer == "B.Cu") != bot).then(|| r.clone()) }).collect();
        if !wrong.is_empty() { v.push(finding("assembly", "error", "asm_pos_side", format!("{name} puts {} on the other side than the board: {}", wrong.len(), wrong.iter().take(8).cloned().collect::<Vec<_>>().join(", ")), String::new(), vec![file_anchor(name)], "Export the placement file again from the saved board")) }

        // Estimate board-to-placement frame transform `(x_sign, y_sign, dx, dy)` from centered placed SMD parts
        // (separately per side to handle mirrored bottom-side exports, falling back to combined anchors when both sides share a frame).
        // Require >=2 anchors with distinct Y spread and unambiguous fit separation so a single-anchor or collinear board never guesses the sign.
        let fit_frame = |subset: &[(&Part, (f64, f64))]| -> Option<(f64, f64, f64, f64)> {
            if subset.len() < 2 { return None }
            let y_min = subset.iter().map(|(p, _)| p.y).fold(f64::INFINITY, f64::min);
            let y_max = subset.iter().map(|(p, _)| p.y).fold(f64::NEG_INFINITY, f64::max);
            if (y_max - y_min) < 1.0 { return None }
            let eval = |x_sign: f64, y_sign: f64| -> (f64, f64, f64) {
                let dxs: Vec<f64> = subset.iter().map(|(p, (px, _))| px - x_sign * p.x).collect();
                let dys: Vec<f64> = subset.iter().map(|(p, (_, py))| py - y_sign * p.y).collect();
                let (dx, dy) = (median(dxs), median(dys));
                let err: f64 = subset.iter().map(|(p, (px, py))| (px - (x_sign * p.x + dx)).hypot(py - (y_sign * p.y + dy))).sum();
                (err, dx, dy)
            };
            let mut cands = [
                (1.0, -1.0, eval(1.0, -1.0)),
                (1.0, 1.0, eval(1.0, 1.0)),
                (-1.0, -1.0, eval(-1.0, -1.0)),
                (-1.0, 1.0, eval(-1.0, 1.0)),
            ];
            cands.sort_by(|a, b| a.2.0.total_cmp(&b.2.0));
            let (xs, ys, (best_err, dx, dy)) = cands[0];
            let second_err = cands[1].2.0;
            // Reject ambiguous ties or poorly fitting anchor sets.
            if (second_err - best_err) <= 1e-3 || best_err / (subset.len() as f64) > 0.25 {
                return None;
            }
            Some((xs, ys, dx, dy))
        };
        let anchors: Vec<(&Part, (f64, f64))> = rows.iter().filter_map(|(r, _, xy)| {
            let xy = (*xy)?;
            let p = u.parts.iter().find(|p| &p.reference == r)?;
            (p.smd && !p.dnp && !p.no_pos && p.pad_centroid.is_some() && p.pad_offset_mm < 0.1).then_some((p, xy))
        }).collect();
        let top_anchors: Vec<(&Part, (f64, f64))> = anchors.iter().copied().filter(|(p, _)| p.layer != "B.Cu").collect();
        let bot_anchors: Vec<(&Part, (f64, f64))> = anchors.iter().copied().filter(|(p, _)| p.layer == "B.Cu").collect();
        let shared_frame = fit_frame(&anchors);
        let top_frame = fit_frame(&top_anchors).or(shared_frame);
        let bot_frame = fit_frame(&bot_anchors).or(shared_frame);

        let mut off_center: Vec<(&Part, f64)> = vec![];
        for (r, _, xy) in &rows {
            let Some(p) = u.parts.iter().find(|p| &p.reference == r) else { continue };
            if !p.smd || p.dnp || p.no_pos || p.pad_offset_mm < CENTROID_WARN_MM { continue }
            let frame = if p.layer == "B.Cu" { bot_frame } else { top_frame };
            let (Some((x_sign, y_sign, dx, dy)), Some((px, py)), Some((bx, by))) = (frame, *xy, p.pad_centroid) else { continue };
            let drift = (px - (x_sign * bx + dx)).hypot(py - (y_sign * by + dy));
            if drift >= CENTROID_WARN_MM {
                off_center.push((p, drift));
            }
        }
        if !off_center.is_empty() {
            let listed = off_center.iter().take(8).map(|(p, d)| format!("{} ({})", p.reference, mm(*d))).collect::<Vec<_>>().join(", ");
            v.push(finding(
                "assembly",
                "warning",
                "asm_pos_centroid",
                format!("{} placement centroid{} off-center from pad group in {name}: {listed}", off_center.len(), if off_center.len() == 1 { "" } else { "s" }),
                "Footprints whose origin is offset from their pads (such as pin-1 origins or asymmetric connectors) export an off-center pick-and-place coordinate that can misalign during assembly.".into(),
                off_center.iter().take(12).map(|(p, _)| part_anchor(&p.reference, &p.layer, p.x, p.y)).collect(),
                "Verify each listed part in the exported positions file and renders, and adjust its Mid X/Mid Y to the pad-group centroid (or re-center the footprint origin)",
            ));
        }
    }
    v
}

// ---- (f) mechanical parts ----

/// Parts made elsewhere than the board (fab files of 3dp, cnc, sheetmetal): the checks a fab file already carries (a SendCutSend part's
/// DFM result with each rule's source). Geometry rules (walls, radii) need the model: they are the agent-judged review's.
pub fn mech(files: &[(String, Value)]) -> (Vec<Finding>, Vec<String>) {
    let mut v = vec![]; let mut skipped = vec![];
    for (path, j) in files {
        let k = j["kind"].as_str().unwrap_or("");
        if !matches!(k, "3dp" | "cnc" | "sheetmetal") || j["order"] == false { continue }
        let rows = j.pointer("/sendcutsend/dfm/rows").and_then(Value::as_array);
        match rows {
            Some(rows) => for r in rows.iter().filter(|r| matches!(r["status"].as_str(), Some("FAIL") | Some("WARN"))) {
                v.push(finding("mech", if r["status"] == "FAIL" { "error" } else { "warning" }, "mech_dfm", format!("{}: {}", j["name"].as_str().unwrap_or(path), r["rule"].as_str().unwrap_or("")), format!("{} Source: {}", r["detail"].as_str().unwrap_or(""), r["source"].as_str().unwrap_or("")), vec![file_anchor(path)], "Change the part model, run the sendcutsend skill's dfm again and write its fab file"))
            },
            None => skipped.push(format!("{path}: walls, flanges and inside radii need the model (agent-judged review)")),
        }
    }
    (v, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test] fn review_check_bom_keeps_conflicting_part_numbers_and_footprints_visible() {
        let lines = vec![
            json!({"refs":["U1","U2"],"mpn":"IC-123","fab":"C12","footprint":"Lib:QFN-32"}),
            json!({"refs":["U3"],"mpn":"IC-456","fab":" c12 ","footprint":"Lib:QFN-32"}),
            json!({"refs":["U4"],"mpn":"IC-123","fab":"C13","footprint":"Lib:SO-8"}),
            json!({"refs":["U5"],"mpn":"IC-123","fab":"C12","footprint":"Lib:TSSOP-8","dnp":true}),
            json!({"refs":["U6"],"mpn":"IC-123","fab":"C14","footprint":"Lib:QFN-32"}),
        ];
        let (fs, _) = bom(&lines, 1);
        let refs = |rule: &str| fs.iter().find(|f| f.rule == rule).unwrap().anchors.iter().map(|a| a.reference.clone()).collect::<Vec<_>>();
        assert_eq!(fs.len(), 2);
        assert_eq!(refs("bom_fab_mpn"), ["U1", "U2", "U3"]);
        assert_eq!(refs("bom_mpn_footprint"), ["U1", "U2", "U4", "U6"]);
        assert!(fs.iter().any(|f| f.severity == "error" && f.detail.contains("IC-456")));
        assert!(fs.iter().any(|f| f.severity == "warning" && f.detail.contains("SO-8")));
    }
    #[test] fn review_check_bom_recomputes_pooled_stock_for_authoritative_board_count() {
        // BOM panel published for 1 board (need 3 vs 12 stock -> "in"), while review checks 5 boards (need 15 > 12 -> "out").
        let lines = vec![
            json!({"refs":["C1"],"qty":1,"mpn":"CAP1","fab":"C10","dnp":false,"stock":{"status":"in","stock":12,"need":3,"fab":"C10","checked":1}}),
            json!({"refs":["C2"],"qty":1,"mpn":"CAP1","fab":"C10","dnp":false,"stock":{"status":"in","stock":12,"need":3,"fab":"C10","checked":1}}),
            json!({"refs":["C3"],"qty":1,"mpn":"CAP1","fab":"","dnp":false,"stock":{"status":"in","stock":12,"need":3,"fab":"C10","checked":1}}),
            json!({"refs":["C4"],"qty":1,"mpn":"CAP1","fab":"C10","dnp":true}),
        ];
        let (fs, _) = bom(&lines, 5);
        let stock_errs: Vec<_> = fs.iter().filter(|f| f.rule == "bom_stock").collect();
        assert_eq!(stock_errs.len(), 3, "{fs:?}");
        assert!(stock_errs.iter().all(|f| f.severity == "error" && f.title.contains("15 needed")));
    }
    #[test] fn review_check_the_bom_needs_mpns_and_says_what_it_could_not_check() {
        let lines = vec![json!({"refs": ["R1", "R2"], "qty": 2, "value": "10k", "mpn": "", "dnp": false}), json!({"refs": ["R9"], "qty": 1, "mpn": "", "dnp": true}), json!({"refs": ["U1"], "qty": 1, "mpn": "NRF54", "dnp": false})];
        let (fs, sk) = bom(&lines, 5);
        assert_eq!(fs.iter().map(|f| (f.rule.as_str(), f.anchors.len())).collect::<Vec<_>>(), [("bom_no_mpn", 2)], "a DNP line needs no MPN"); assert_eq!(sk.len(), 1);
        let lines = vec![json!({"refs": ["U1"], "qty": 2, "mpn": "X", "stock": {"status": "out", "stock": 7, "need": 10, "checked": 1}, "lifecycle": {"status": "nrnd", "words": "NRND", "source": "Mouser"}, "library": {"class": "extended"}}),
            json!({"refs": ["U2"], "qty": 1, "mpn": "Y", "stock": {"status": "low", "stock": 30, "need": 5, "checked": 1}}), json!({"refs": ["U3"], "qty": 1, "mpn": "Z", "stock": {"status": "checking"}})];
        let (fs, sk) = bom(&lines, 5);
        assert_eq!(fs.iter().map(|f| (f.rule.as_str(), f.severity.as_str())).collect::<Vec<_>>(), [("bom_stock", "error"), ("bom_lifecycle", "warning"), ("bom_extended", "info"), ("bom_stock_low", "info")]);
        assert_eq!(sk, ["BOM stock: lookup pending for U3"], "a lookup still running is said per line, never guessed");
        assert_eq!(bom(&[], 5).1.len(), 1);
    }
    #[test] fn review_check_the_placement_file_against_the_boards_marks_and_sides() {
        use crate::settings::order_placed::tests::{answers, project, MARKED};
        let t = crate::plat::tmp::dir("review-pos"); let ps = [MARKED[0], MARKED[1], MARKED[2], ("R4", "F.Cu", "smd exclude_from_pos_files", false, true), ("R5", "F.Cu", "smd exclude_from_bom", false, false)];
        project(&t, "b", &ps); let u = usage(&std::fs::read_to_string(t.join("b.kicad_pcb")).unwrap()); assert_eq!(u.parts.len(), 5);
        let rules = |text: &str| assembly(&u, Some(("p.csv", text)), true).into_iter().filter(|f| f.rule.starts_with("asm_pos")).map(|f| (f.rule.clone(), f.title.rsplit(": ").next().unwrap().to_string())).collect::<Vec<_>>();
        let one = |r: &str, t: &str| vec![(r.to_string(), t.to_string())];
        // KiCad's own columns, a comma in every value, R3 on the bottom; then the Buy it skill's columns
        assert_eq!(rules(&answers(&ps, &["pcb", "export", "pos", "--exclude-dnp"])), vec![], "as exported: nothing to say, neither of the part left out nor of the ones kept out on purpose");
        assert_eq!(rules("Designator,Mid X,Mid Y,Rotation,Layer\nR1,25,-20,0,top\nR3,55,-20,90,bottom\nR5,85,-20,0,top\n"), vec![]);
        assert_eq!(rules(&answers(&ps, &["pcb", "export", "pos"])), one("asm_pos_dnp", "R2"));
        assert_eq!(rules("Designator,Mid X,Mid Y,Rotation,Layer\nR1,25,-20,0,top\nR3,55,-20,90,top\nR5,85,-20,0,top\n"), one("asm_pos_side", "R3"));
        assert_eq!(rules("Designator,Mid X\nR1,25\nR3,55\nR5,85\n"), one("asm_pos_no_side", "p.csv has no Layer or Side column"));
        assert_eq!(rules("R1,25,-20,0,top\n")[0].0, "asm_pos_unread"); assert_eq!(rules("Ref,Side\nR1,top\nR5,top\n"), one("asm_pos_missing", "R3"));
    }

    #[test] fn review_check_assembly_flags_off_center_cpl_centroids() {
        let pcb = r#"(kicad_pcb (version 20241229)
	(footprint "Resistor_SMD:R_0402"
		(layer "F.Cu")
		(at 10.0 20.0 0)
		(attr smd)
		(property "Reference" "R1")
		(property "Value" "10k")
		(pad "1" smd roundrect (at -0.5 0.0) (size 0.5 0.5))
		(pad "2" smd roundrect (at 0.5 0.0) (size 0.5 0.5))
	)
	(footprint "Custom:OffCenterConnector"
		(layer "F.Cu")
		(at 30.0 40.0 90)
		(attr smd)
		(property "Reference" "J1")
		(property "Value" "USB-C")
		(pad "1" smd roundrect (at 0.0 0.0) (size 0.5 0.5))
		(pad "2" smd roundrect (at 4.0 0.0) (size 0.5 0.5))
	)
	(footprint "Capacitor_SMD:C_0402"
		(layer "B.Cu")
		(at 15.0 25.0 0)
		(attr smd)
		(property "Reference" "C1")
		(property "Value" "100nF")
		(pad "1" smd roundrect (at -0.5 0.0) (size 0.5 0.5))
		(pad "2" smd roundrect (at 0.5 0.0) (size 0.5 0.5))
	)
	(footprint "Custom:OffCenterBottom"
		(layer "B.Cu")
		(at 50.0 30.0 180)
		(attr smd)
		(property "Reference" "J2")
		(property "Value" "Header")
		(pad "1" smd roundrect (at 0.0 0.0) (size 0.5 0.5))
		(pad "2" smd roundrect (at 2.0 0.0) (size 0.5 0.5))
	)
)"#;
        let u = usage(pcb);
        let j1 = u.parts.iter().find(|p| p.reference == "J1").unwrap();
        assert!((j1.pad_offset_mm - 2.0).abs() < 1e-6, "J1 pad centroid is 2.0 mm from origin: {}", j1.pad_offset_mm);
        let (bx, by) = j1.pad_centroid.unwrap();
        assert!((bx - 30.0).abs() < 1e-6 && (by - 38.0).abs() < 1e-6, "got ({bx}, {by})");
        let j2 = u.parts.iter().find(|p| p.reference == "J2").unwrap();
        let (b2x, b2y) = j2.pad_centroid.unwrap();
        assert!((b2x - 49.0).abs() < 1e-6 && (b2y - 30.0).abs() < 1e-6, "J2 rotated 180: got ({b2x}, {b2y})");

        let kicad_pos = "Ref,Val,Package,PosX,PosY,Rot,Side\n\"R1\",\"10k\",\"R_0402\",10.0,-20.0,0.0,top\n\"J1\",\"USB-C\",\"OffCenterConnector\",30.0,-40.0,90.0,top\n\"C1\",\"100nF\",\"C_0402\",15.0,-25.0,0.0,top\n\"J2\",\"Header\",\"OffCenterBottom\",50.0,-30.0,180.0,bottom\n";
        let findings = assembly(&u, Some(("mfg/board-all-pos.csv", kicad_pos)), true);
        let rules: Vec<String> = findings.iter().map(|f| f.rule.clone()).collect();
        assert!(rules.iter().any(|r| r == "asm_pos_side"), "must catch C1 wrong side: {rules:?}");
        let cent = findings.iter().find(|f| f.rule == "asm_pos_centroid").expect("must catch off-center J1 and J2");
        assert!(cent.title.contains("J1") && cent.title.contains("J2"), "{}", cent.title);

        let fixed_cpl = "Designator,Mid X,Mid Y,Layer,Rotation\nR1,10.0mm,-20.0mm,Top,0\nJ1,30.0mm,-38.0mm,Top,90\nC1,15.0mm,-25.0mm,Bottom,0\nJ2,49.0mm,-30.0mm,Bottom,180\n";
        let rules2: Vec<String> = assembly(&u, Some(("mfg/cpl.csv", fixed_cpl)), true).into_iter().map(|f| f.rule).collect();
        assert!(!rules2.iter().any(|r| r == "asm_pos_side"), "unexpected side warning: {rules2:?}");
        assert!(!rules2.iter().any(|r| r == "asm_pos_centroid"), "corrected CPL centroids must not false-positive: {rules2:?}");
    }
}
