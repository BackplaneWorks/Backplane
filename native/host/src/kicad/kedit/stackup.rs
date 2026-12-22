//! The board's physical stackup as one `kicad_edit` op (`stackup`): read it, set it from a fab's published build (`preset`), or change
//! single values, all in mm and by the names KiCad's Board Setup shows.
//!
//!   {stackup: "get"}                                  the stackup as rows, top to bottom
//!   {stackup: "presets"}                              the fab builds known here
//!   {stackup: {preset: "JLC04161H-7628"}}             a whole build: copper count, copper and dielectric thicknesses, materials, er
//!   {stackup: {finish: "ENIG", impedance_controlled: true, layers: {"dielectric 1": {thickness: 0.2104, epsilon_r: 4.4}}}}
//!
//! Two ways to the board, the same rows either way:
//! - live (`run`): KiCad's `GetBoardStackup` reads; `UpdateBoardStackup` writes where the runtime handles it. A runtime that does not
//!   (the message is in every KiCad 10 proto, its handler is not) answers with `NEEDS_FILE`, never a silent no-op.
//! - the saved file (`run_file`): the `(stackup ...)` block, the board thickness and the copper rows of `(layers ...)` are rewritten in the
//!   .kicad_pcb, which the open KiCad reloads by itself. The caller guards it (`embed::file_edit_refused`, the turn's write guard): this
//!   module only reads and splices text.
//!
//! Everything but `run` is pure, so the whole grammar is tested without KiCad.
use super::super::sexpr::{self, Sx};
use super::{json, Call, Value, B};
use serde_json::Map;

pub const VERB: &str = "stackup";
/// KiCad's own finish names (the ones a .gbrjob carries); anything else is stored as written but no fab reads it.
pub const FINISHES: &[&str] = &["None", "ENIG", "ENEPIG", "HAL SnPb", "HAL lead-free", "Hard gold", "Immersion tin", "Immersion nickel", "Immersion silver", "Immersion gold", "HT_OSP", "OSP", "User defined"];
pub const EDGE_CONNECTORS: &[&str] = &["none", "yes", "bevelled"];
pub const DIELECTRIC_TYPES: &[&str] = &["core", "prepreg"];
pub const SET_KEYS: &[&str] = &["preset", "copper_layers", "thickness", "outer_copper", "inner_copper", "copper", "dielectrics", "layers", "mask", "silk", "finish", "impedance_controlled", "edge_connector", "edge_plating"];
const DIELECTRIC_KEYS: &[&str] = &["type", "thickness", "material", "epsilon_r", "loss_tangent", "locked", "color", "sublayers"];
const MASK_KEYS: &[&str] = &["thickness", "material", "epsilon_r", "loss_tangent", "color"];
const SILK_KEYS: &[&str] = &["material", "color"];
/// What a live write answers on a KiCad without the handler: the caller (and the agent reading it) sends the op alone instead.
pub const NEEDS_FILE: &str = "this change requires the saved board (layer removal or missing live stackup support): send the stackup op in a kicad_edit call of its own (no other ops) and Backplane writes it to the saved board, which KiCad reloads. Nothing was changed";

#[derive(Clone, Debug, PartialEq)]
pub struct Sub { pub thickness: f64, pub locked: bool, pub material: String, pub epsilon_r: f64, pub loss_tangent: f64, pub color: Option<String>, pub spec_frequency: Option<f64>, pub model: Option<String> }
impl Sub { fn fr4(thickness: f64) -> Self { Sub { thickness, locked: false, material: "FR4".into(), epsilon_r: 4.5, loss_tangent: 0.02, color: None, spec_frequency: None, model: None } } }
#[derive(Clone, Debug, PartialEq)]
pub struct Dielectric { pub kind: String, pub subs: Vec<Sub> }
impl Dielectric { pub fn thickness(&self) -> f64 { self.subs.iter().map(|s| s.thickness).sum() } }
#[derive(Clone, Debug, PartialEq)]
pub struct Mask { pub thickness: f64, pub material: Option<String>, pub epsilon_r: f64, pub loss_tangent: f64, pub color: Option<String> }
impl Default for Mask { fn default() -> Self { Mask { thickness: 0.01, material: None, epsilon_r: 3.3, loss_tangent: 0.0, color: None } } }
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Silk { pub material: Option<String>, pub color: Option<String> }
/// A board's stackup: `copper[i]` is the i-th copper layer from the top, `dielectrics[i]` what lies under it. Index 0 of the pairs is the top side.
#[derive(Clone, Debug, PartialEq)]
pub struct Stackup {
    pub copper: Vec<f64>, pub dielectrics: Vec<Dielectric>, pub mask: [Option<Mask>; 2], pub silk: [Option<Silk>; 2], pub paste: [bool; 2],
    pub finish: String, pub impedance_controlled: bool, pub edge_connector: String, pub edge_plating: bool,
    /// false: the board has no stackup of its own yet, and these are KiCad's defaults for its layers and thickness
    pub defined: bool,
}

fn r(v: f64) -> f64 { (v * 1e6).round() / 1e6 }
fn num(v: f64) -> String { let s = format!("{:.6}", v); let s = s.trim_end_matches('0').trim_end_matches('.'); if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() } }
fn q(s: &str) -> String { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) }
pub fn cu_name(i: usize, n: usize) -> String { if i == 0 { "F.Cu".into() } else if i + 1 == n { "B.Cu".into() } else { format!("In{i}.Cu") } }
const SIDE: [&str; 2] = ["F", "B"];
const SIDE_WORD: [&str; 2] = ["Top", "Bottom"];

impl Stackup {
    /// What KiCad itself gives a board of `n` copper layers and that thickness: 35 um copper, 10 um masks, FR4 sharing the rest.
    pub fn default_for(n: usize, thickness: f64) -> Self {
        let n = n.max(2);
        let each = ((thickness - n as f64 * 0.035 - 0.02) / (n - 1) as f64).max(0.01);
        Stackup { copper: vec![0.035; n], dielectrics: (1..n).map(|i| Dielectric { kind: if n == 2 || i % 2 == 0 { "core" } else { "prepreg" }.into(), subs: vec![Sub::fr4(r(each))] }).collect(),
            mask: [Some(Mask::default()), Some(Mask::default())], silk: [Some(Silk::default()), Some(Silk::default())], paste: [true, true],
            finish: "None".into(), impedance_controlled: false, edge_connector: "none".into(), edge_plating: false, defined: false }
    }
    /// The finished board's thickness: copper, dielectrics and masks (what KiCad's Board Setup totals).
    pub fn thickness(&self) -> f64 { r(self.copper.iter().sum::<f64>() + self.dielectrics.iter().map(Dielectric::thickness).sum::<f64>() + self.mask.iter().flatten().map(|m| m.thickness).sum::<f64>()) }
    /// BOARD_STACKUP::Deserialize requires each rounded thickness to be positive
    /// and their sum to fit an int. Count each dielectric ply exactly once.
    fn check_thicknesses(&self) -> Result<(), String> {
        let masks = self.mask.iter().flatten().map(|m| m.thickness);
        let plies = self.dielectrics.iter().flat_map(|d| d.subs.iter().map(|s| s.thickness));
        let mut total = 0_i64;
        for mm in self.copper.iter().copied().chain(masks).chain(plies) {
            let nm = (mm * 1e6).round() as i64;
            if nm <= 0 { return Err("every copper, mask and dielectric ply thickness must round to at least 1 nm".into()) }
            if nm > i32::MAX as i64 - total { return Err("total stackup thickness exceeds KiCad's limit of 2147483647 nm".into()) }
            total += nm;
        }
        Ok(())
    }

    /// The names a `layers` patch may use, top to bottom.
    pub fn names(&self) -> Vec<String> {
        let n = self.copper.len(); let mut v = vec![];
        if self.silk[0].is_some() { v.push("F.SilkS".to_string()) } if self.mask[0].is_some() { v.push("F.Mask".into()) }
        for i in 0..n { v.push(cu_name(i, n)); if i + 1 < n { v.push(format!("dielectric {}", i + 1)) } }
        if self.mask[1].is_some() { v.push("B.Mask".into()) } if self.silk[1].is_some() { v.push("B.SilkS".into()) }
        v
    }
    /// The rows an agent reads: one per physical layer, top to bottom, lengths in mm.
    pub fn to_json(&self) -> Value {
        let n = self.copper.len(); let mut rows = vec![];
        let opt = |o: &mut Map<String, Value>, k: &str, v: &Option<String>| { if let Some(s) = v { o.insert(k.into(), json!(s)); } };
        let silk = |rows: &mut Vec<Value>, s: usize| if let Some(k) = &self.silk[s] { let mut o = Map::new(); o.insert("name".into(), json!(format!("{}.SilkS", SIDE[s]))); o.insert("type".into(), json!("silkscreen")); opt(&mut o, "material", &k.material); opt(&mut o, "color", &k.color); rows.push(Value::Object(o)) };
        let mask = |rows: &mut Vec<Value>, s: usize| if let Some(m) = &self.mask[s] { let mut o = Map::new(); o.insert("name".into(), json!(format!("{}.Mask", SIDE[s]))); o.insert("type".into(), json!("soldermask")); o.insert("thickness".into(), json!(r(m.thickness)));
            opt(&mut o, "material", &m.material); o.insert("epsilon_r".into(), json!(m.epsilon_r)); o.insert("loss_tangent".into(), json!(m.loss_tangent)); opt(&mut o, "color", &m.color); rows.push(Value::Object(o)) };
        silk(&mut rows, 0); mask(&mut rows, 0);
        for i in 0..n {
            rows.push(json!({"name": cu_name(i, n), "type": "copper", "thickness": r(self.copper[i])}));
            if let Some(d) = self.dielectrics.get(i) {
                let sub = |s: &Sub| { let mut o = Map::new(); o.insert("thickness".into(), json!(r(s.thickness))); o.insert("material".into(), json!(s.material)); o.insert("epsilon_r".into(), json!(s.epsilon_r)); o.insert("loss_tangent".into(), json!(s.loss_tangent));
                    if s.locked { o.insert("locked".into(), json!(true)); } opt(&mut o, "color", &s.color); o };
                let mut o = Map::new(); o.insert("name".into(), json!(format!("dielectric {}", i + 1))); o.insert("type".into(), json!(d.kind));
                if d.subs.len() == 1 { o.extend(sub(&d.subs[0])) } else { o.insert("thickness".into(), json!(r(d.thickness()))); o.insert("sublayers".into(), json!(d.subs.iter().map(|s| Value::Object(sub(s))).collect::<Vec<_>>())); }
                rows.push(Value::Object(o));
            }
        }
        mask(&mut rows, 1); silk(&mut rows, 1);
        let mut out = json!({"copper_layers": n, "thickness": self.thickness(), "finish": self.finish, "impedance_controlled": self.impedance_controlled, "edge_connector": self.edge_connector, "edge_plating": self.edge_plating, "layers": rows});
        if !self.defined { out["note"] = json!("this board has no stackup of its own yet: these are KiCad's defaults for its layers and thickness. Set one with {stackup: {preset: ...}} (see {stackup: \"presets\"}) or the fab's own values") }
        out
    }

    // ---- the saved file ----

    /// The stackup a .kicad_pcb's text holds (its `(setup (stackup ...))`), or KiCad's default for its copper layers when it has none.
    pub fn from_file(text: &str) -> Result<Self, String> {
        let root = sexpr::parse(text.as_bytes());
        if root.name() != "kicad_pcb" { return Err("not a KiCad board file (.kicad_pcb)".into()) }
        let n = root.get("layers").args().iter().filter(|l| l.args().first().map_or(false, |a| a.text().ends_with(".Cu"))).count().max(2);
        let total = root.get("general").attr("thickness").parse::<f64>().unwrap_or(1.6);
        let st = root.get("setup").get("stackup");
        if st.name() != "stackup" { return Ok(Self::default_for(n, total)) }
        let mut s = Stackup { copper: vec![], dielectrics: vec![], mask: [None, None], silk: [None, None], paste: [false, false], finish: "None".into(), impedance_controlled: false, edge_connector: "none".into(), edge_plating: false, defined: true };
        for l in st.all("layer") {
            let (name, ty) = (l.arg(0), l.attr("type"));
            // the layer's values, one group per sublayer (`addsublayer` starts the next)
            let mut groups: Vec<Vec<&Sx>> = vec![vec![]];
            for a in l.args().iter().skip(1) { if a.text() == "addsublayer" { groups.push(vec![]) } else if let Some(g) = groups.last_mut() { g.push(a) } }
            let val = |g: &[&Sx], k: &str| g.iter().find(|x| x.name() == k).map(|x| x.arg(0).to_string());
            let f = |g: &[&Sx], k: &str, d: f64| val(g, k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(d);
            let top = name.starts_with("F.");
            let side = if top { 0 } else { 1 };
            match ty {
                "copper" => s.copper.push(f(&groups[0], "thickness", 0.035)),
                t if t.ends_with("Silk Screen") => s.silk[side] = Some(Silk { material: val(&groups[0], "material"), color: val(&groups[0], "color") }),
                t if t.ends_with("Solder Paste") => s.paste[side] = true,
                t if t.ends_with("Solder Mask") => s.mask[side] = Some(Mask { thickness: f(&groups[0], "thickness", 0.01), material: val(&groups[0], "material"), epsilon_r: f(&groups[0], "epsilon_r", 3.3), loss_tangent: f(&groups[0], "loss_tangent", 0.0), color: val(&groups[0], "color") }),
                _ => s.dielectrics.push(Dielectric { kind: if ty == "prepreg" { "prepreg" } else { "core" }.into(), subs: groups.iter().map(|g| Sub {
                    thickness: f(g, "thickness", 0.1), locked: g.iter().any(|x| x.name() == "thickness" && x.arg(1) == "locked"), material: val(g, "material").unwrap_or_else(|| "FR4".into()),
                    epsilon_r: f(g, "epsilon_r", 4.5), loss_tangent: f(g, "loss_tangent", 0.02), color: val(g, "color"), spec_frequency: val(g, "spec_frequency").and_then(|v| v.parse().ok()), model: val(g, "dielectric_model") }).collect() }),
            }
        }
        if s.copper.len() < 2 || s.dielectrics.len() + 1 != s.copper.len() { return Err(format!("the board's stackup is not one this op reads: {} copper and {} dielectric layers (open Board Setup > Physical Stackup in KiCad once and save, then try again)", s.copper.len(), s.dielectrics.len())) }
        s.finish = match st.attr("copper_finish") { "" => "None".into(), f => f.to_string() };
        s.impedance_controlled = st.attr("dielectric_constraints") == "yes";
        s.edge_connector = match st.attr("edge_connector") { "yes" => "yes", "bevelled" => "bevelled", _ => "none" }.into();
        s.edge_plating = st.attr("edge_plating") == "yes";
        Ok(s)
    }
    /// The `(stackup ...)` block as KiCad writes it, at the depth it has inside `(setup`.
    pub fn to_sexpr(&self) -> String {
        let n = self.copper.len(); let mut o = String::from("(stackup\n");
        let layer = |o: &mut String, name: &str, ty: &str, body: &str| *o += &format!("\t\t\t(layer {}\n\t\t\t\t(type {})\n{body}\t\t\t)\n", q(name), q(ty));
        let line = |k: &str, v: String| format!("\t\t\t\t({k} {v})\n");
        let silk = |o: &mut String, s: usize| if let Some(k) = &self.silk[s] { let mut b = String::new(); if let Some(c) = &k.color { b += &line("color", q(c)) } if let Some(m) = &k.material { b += &line("material", q(m)) } layer(o, &format!("{}.SilkS", SIDE[s]), &format!("{} Silk Screen", SIDE_WORD[s]), &b) };
        let paste = |o: &mut String, s: usize| if self.paste[s] { layer(o, &format!("{}.Paste", SIDE[s]), &format!("{} Solder Paste", SIDE_WORD[s]), "") };
        let mask = |o: &mut String, s: usize| if let Some(m) = &self.mask[s] { let mut b = String::new(); if let Some(c) = &m.color { b += &line("color", q(c)) } b += &line("thickness", num(m.thickness));
            if let Some(mat) = &m.material { b += &line("material", q(mat)); b += &line("epsilon_r", num(m.epsilon_r)); b += &line("loss_tangent", num(m.loss_tangent)) } layer(o, &format!("{}.Mask", SIDE[s]), &format!("{} Solder Mask", SIDE_WORD[s]), &b) };
        silk(&mut o, 0); paste(&mut o, 0); mask(&mut o, 0);
        for i in 0..n {
            layer(&mut o, &cu_name(i, n), "copper", &line("thickness", num(self.copper[i])));
            if let Some(d) = self.dielectrics.get(i) {
                let mut b = String::new();
                for (k, s) in d.subs.iter().enumerate() {
                    if k > 0 { b += "\t\t\t\taddsublayer\n" }
                    if let Some(c) = &s.color { b += &line("color", q(c)) }
                    b += &line("thickness", format!("{}{}", num(s.thickness), if s.locked { " locked" } else { "" }));
                    b += &line("material", q(&s.material)); b += &line("epsilon_r", num(s.epsilon_r)); b += &line("loss_tangent", num(s.loss_tangent));
                    if let Some(f) = s.spec_frequency { b += &line("spec_frequency", num(f)); b += &line("dielectric_model", s.model.clone().unwrap_or_else(|| "constant".into())) }
                }
                layer(&mut o, &format!("dielectric {}", i + 1), &d.kind, &b);
            }
        }
        mask(&mut o, 1); paste(&mut o, 1); silk(&mut o, 1);
        o += &format!("\t\t\t(copper_finish {})\n\t\t\t(dielectric_constraints {})\n", q(&self.finish), if self.impedance_controlled { "yes" } else { "no" });
        if self.edge_connector != "none" { o += &format!("\t\t\t(edge_connector {})\n", self.edge_connector) }
        if self.edge_plating { o += "\t\t\t(edge_plating yes)\n" }
        o + "\t\t)"
    }
    /// The board file's text with this stackup in it: the `(stackup` block, the board thickness, and the copper rows of `(layers` when the
    /// count changed. Refused when a copper layer that would go still has something on it.
    pub fn splice(&self, text: &str) -> Result<String, String> {
        let n = self.copper.len();
        let layers = block(text, "(layers", 0).ok_or("the board file has no (layers table")?;
        let setup = block(text, "(setup", layers.1).ok_or("the board file has no (setup block")?;
        let stack = block(&text[..setup.1], "(stackup", setup.0);
        let mut edits: Vec<(usize, usize, String)> = vec![];
        match stack { Some((a, b)) => edits.push((a, b, self.to_sexpr())), None => { let at = setup.0 + "(setup".len(); edits.push((at, at, format!("\n\t\t{}", self.to_sexpr()))) } }
        if let Some(g) = block(&text[..layers.0], "(general", 0) { if let Some((a, b)) = block(&text[..g.1], "(thickness", g.0) { edits.push((a, b, format!("(thickness {})", num(self.thickness())))) } }
        // the copper rows of the layer table
        let table = sexpr::parse(text[layers.0..layers.1].as_bytes());
        let rows: Vec<(String, String, String, String)> = table.args().iter().map(|l| { let v = match l { Sx::List(v) => v.as_slice(), _ => &[] }; let t = |i: usize| v.get(i).map(|x| x.text().to_string()).unwrap_or_default(); (t(0), t(1), t(2), t(3)) }).collect();
        let old: Vec<&(String, String, String, String)> = rows.iter().filter(|r| r.1.ends_with(".Cu")).collect();
        if old.len() != n {
            let stack_span = stack.unwrap_or((0, 0));
            for k in (n - 1)..old.len().saturating_sub(1) {
                let name = format!("\"In{k}.Cu\""); let used = text.match_indices(&name).filter(|(i, _)| !(layers.0..layers.1).contains(i) && !(stack_span.0..stack_span.1).contains(i)).count();
                if used > 0 { return Err(format!("In{k}.Cu would be removed going from {} to {n} copper layers, but {used} item(s) are still on it: delete or move them first ({{find: {{layer: \"In{k}.Cu\"}}}} lists them). Nothing was changed", old.len())) }
            }
            let kept = |name: &str| old.iter().find(|r| r.1 == name).map(|r| (r.2.clone(), r.3.clone())).unwrap_or(("signal".into(), String::new()));
            let mut t = String::from("(layers\n");
            for i in 0..n { let name = cu_name(i, n); let id = if i == 0 { 0 } else if i + 1 == n { 2 } else { 2 * i + 2 }; let (ty, user) = kept(&name);
                t += &format!("\t\t({id} {} {ty}{})\n", q(&name), if user.is_empty() { String::new() } else { format!(" {}", q(&user)) }) }
            for r in rows.iter().filter(|r| !r.1.ends_with(".Cu")) { t += &format!("\t\t({} {} {}{})\n", r.0, q(&r.1), r.2, if r.3.is_empty() { String::new() } else { format!(" {}", q(&r.3)) }) }
            edits.push((layers.0, layers.1, t + "\t)"));
        }
        edits.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out = text.to_string();
        for (a, b, new) in edits { out.replace_range(a..b, &new) }
        Self::from_file(&out).map_err(|e| format!("the stackup written would not read back ({e}): nothing was changed"))?;
        Ok(out)
    }

    // ---- KiCad's IPC message ----

    /// The stackup of a `GetBoardStackup` answer (`BoardStackupResponse`, or its `stackup`).
    pub fn from_ipc(resp: &Value) -> Result<Self, String> {
        let st = if resp["stackup"].is_object() { &resp["stackup"] } else { resp };
        let all: Vec<&Value> = st["layers"].as_array().ok_or("KiCad's answer has no stackup layers")?.iter().collect();
        // proto3 JSON leaves `enabled: false` out, so the enabled layers are the ones that say so (all of them when none does)
        let any = all.iter().any(|l| l["enabled"] == true);
        let mm = |v: &Value| super::mm(&v["value_nm"]);
        let s_opt = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let mut s = Stackup { copper: vec![], dielectrics: vec![], mask: [None, None], silk: [None, None], paste: [false, false], finish: "None".into(), impedance_controlled: false, edge_connector: "none".into(), edge_plating: false, defined: true };
        for l in all.into_iter().filter(|l| !any || l["enabled"] == true) {
            let side = if l["layer"].as_str().unwrap_or("").starts_with("BL_B_") { 1 } else { 0 };
            // KiCad sends the native name alongside its numeric preview. An
            // explicitly empty name clears the colour, even if a preview exists.
            let color = match l.get("color_name") {
                Some(name) => s_opt(name),
                None => color_text(&l["color"]),
            };
            match l["type"].as_str().unwrap_or("") {
                "BSLT_COPPER" => s.copper.push(mm(&l["thickness"])),
                "BSLT_SILKSCREEN" => s.silk[side] = Some(Silk { material: s_opt(&l["silkscreen"]["material_name"]).or(s_opt(&l["material_name"])), color }),
                "BSLT_SOLDERPASTE" => s.paste[side] = true,
                "BSLT_SOLDERMASK" => { let m = &l["soldermask"]; s.mask[side] = Some(Mask { thickness: if m["thickness"].is_object() { mm(&m["thickness"]) } else { mm(&l["thickness"]) }, material: s_opt(&m["material_name"]), epsilon_r: m["epsilon_r"].as_f64().unwrap_or(0.0), loss_tangent: m["loss_tangent"].as_f64().unwrap_or(0.0), color }) }
                "BSLT_DIELECTRIC" => { let d = &l["dielectric"];
                    let subs: Vec<Sub> = d["layer"].as_array().into_iter().flatten().enumerate().map(|(i, p)| Sub { thickness: mm(&p["thickness"]), locked: p["thickness_locked"] == true, material: p["material_name"].as_str().unwrap_or("").to_string(), epsilon_r: p["epsilon_r"].as_f64().unwrap_or(0.0), loss_tangent: p["loss_tangent"].as_f64().unwrap_or(0.0),
                        color: if i == 0 { color.clone() } else { s_opt(&p["color_name"]) }, spec_frequency: p["spec_frequency"].as_f64(), model: match p["dielectric_model"].as_str() { Some("DM_DJORDJEVIC_SARKAR") => Some("djordjevic_sarkar".into()), Some("DM_CONSTANT") => Some("constant".into()), _ => None } }).collect();
                    s.dielectrics.push(Dielectric { kind: if d["type"] == "BSDT_PREPREG" { "prepreg" } else { "core" }.into(), subs: if subs.is_empty() { vec![Sub { color, ..Sub::fr4(mm(&l["thickness"])) }] } else { subs } }) }
                _ => {}
            }
        }
        if s.copper.len() < 2 || s.dielectrics.len() + 1 != s.copper.len() { return Err(format!("KiCad's stackup is not one this op reads: {} copper and {} dielectric layers", s.copper.len(), s.dielectrics.len())) }
        s.finish = s_opt(&st["finish"]["type_name"]).unwrap_or_else(|| "None".into());
        s.impedance_controlled = st["impedance"]["is_controlled"] == true;
        s.edge_connector = match st["edge"]["connector"]["type"].as_str() { Some("BECT_PLAIN") => "yes", Some("BECT_BEVELED") => "bevelled", _ => "none" }.into();
        s.edge_plating = st["edge"]["plating"]["has_edge_plating"] == true;
        Ok(s)
    }
    /// The `kiapi.board.BoardStackup` of an `UpdateBoardStackup`.
    pub fn to_ipc(&self) -> Value {
        let n = self.copper.len(); let nm = |v: f64| json!({"value_nm": super::nm(v)}); let mut ls = vec![];
        let with_color = |mut v: Value, c: &Option<String>| {
            if let Some(name) = c {
                v["color_name"] = json!(name);
                if let Some(rgba) = color_value(name) { v["color"] = rgba }
            }
            v
        };
        let silk = |ls: &mut Vec<Value>, s: usize| if let Some(k) = &self.silk[s] { ls.push(with_color(json!({"layer": format!("BL_{}_SilkS", SIDE[s]), "enabled": true, "type": "BSLT_SILKSCREEN", "silkscreen": {"material_name": k.material.clone().unwrap_or_default()}}), &k.color)) };
        let paste = |ls: &mut Vec<Value>, s: usize| if self.paste[s] { ls.push(json!({"layer": format!("BL_{}_Paste", SIDE[s]), "enabled": true, "type": "BSLT_SOLDERPASTE"})) };
        let mask = |ls: &mut Vec<Value>, s: usize| if let Some(m) = &self.mask[s] { ls.push(with_color(json!({"layer": format!("BL_{}_Mask", SIDE[s]), "enabled": true, "type": "BSLT_SOLDERMASK", "thickness": nm(m.thickness),
            "soldermask": {"epsilon_r": m.epsilon_r, "loss_tangent": m.loss_tangent, "material_name": m.material.clone().unwrap_or_default(), "thickness": nm(m.thickness)}}), &m.color)) };
        silk(&mut ls, 0); paste(&mut ls, 0); mask(&mut ls, 0);
        for i in 0..n {
            ls.push(json!({"layer": super::layer_enum(&cu_name(i, n)), "enabled": true, "type": "BSLT_COPPER", "thickness": nm(self.copper[i]), "material_name": "copper"}));
            if let Some(d) = self.dielectrics.get(i) {
                let subs: Vec<Value> = d.subs.iter().enumerate().map(|(i, s)| { let mut p = json!({"epsilon_r": s.epsilon_r, "loss_tangent": s.loss_tangent, "material_name": s.material, "thickness": nm(s.thickness), "thickness_locked": s.locked});
                    // KiCad puts the first ply's colour on the layer, subsequent ones on the ply.
                    if i > 0 { if let Some(name) = &s.color { p["color_name"] = json!(name) } }
                    if let Some(f) = s.spec_frequency { p["spec_frequency"] = json!(f); p["dielectric_model"] = json!(if s.model.as_deref() == Some("djordjevic_sarkar") { "DM_DJORDJEVIC_SARKAR" } else { "DM_CONSTANT" }) } p }).collect();
                ls.push(with_color(json!({"layer": "BL_UNDEFINED", "enabled": true, "type": "BSLT_DIELECTRIC", "thickness": nm(d.subs.first().map_or(0.0, |s| s.thickness)),
                    "dielectric": {"type": if d.kind == "prepreg" { "BSDT_PREPREG" } else { "BSDT_CORE" }, "layer": subs}}), &d.subs.first().and_then(|s| s.color.clone())));
            }
        }
        mask(&mut ls, 1); paste(&mut ls, 1); silk(&mut ls, 1);
        json!({"copper_layer_count": n, "finish": {"type_name": self.finish}, "impedance": {"is_controlled": self.impedance_controlled},
            "edge": {"connector": {"type": match self.edge_connector.as_str() { "yes" => "BECT_PLAIN", "bevelled" => "BECT_BEVELED", _ => "BECT_NONE" }}, "plating": {"has_edge_plating": self.edge_plating}}, "layers": ls})
    }
}

/// An IPC Color {r, g, b, a} (0..1) as the `#RRGGBBAA` a board file stores for a user colour.
fn color_text(c: &Value) -> Option<String> {
    if !c.is_object() { return None }
    let p = |k: &str, d: f64| (c[k].as_f64().unwrap_or(d).clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(format!("#{:02X}{:02X}{:02X}{:02X}", p("r", 0.0), p("g", 0.0), p("b", 0.0), p("a", 0.0)))
}
/// Numeric preview for a custom hex colour. Named colours only need color_name.
fn color_value(s: &str) -> Option<Value> {
    let h = s.strip_prefix('#')?; if h.len() != 6 && h.len() != 8 || !h.is_ascii() { return None }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok().map(|v| (v as f64 / 255.0 * 1e4).round() / 1e4);
    Some(json!({"r": p(0)?, "g": p(2)?, "b": p(4)?, "a": if h.len() == 8 { p(6)? } else { 1.0 }}))
}

/// The byte span of the first list that starts with `head` (as a whole word) at or after `from`, strings skipped.
fn block(text: &str, head: &str, from: usize) -> Option<(usize, usize)> {
    let b = text.as_bytes(); let mut at = from;
    loop {
        let i = at + text.get(at..)?.find(head)?;
        let next = b.get(i + head.len()).copied().unwrap_or(b')');
        if !(next.is_ascii_whitespace() || next == b')' || next == b'(') { at = i + head.len(); continue }
        let (mut depth, mut in_str, mut j) = (0i32, false, i);
        while j < b.len() {
            match b[j] { b'\\' if in_str => j += 1, b'"' => in_str = !in_str, b'(' if !in_str => depth += 1, b')' if !in_str => { depth -= 1; if depth == 0 { return Some((i, j + 1)) } } _ => {} }
            j += 1;
        }
        return None;
    }
}

// ---- fab builds ----

pub struct Preset { pub name: &'static str, pub copper_layers: usize, pub about: &'static str, build: fn() -> Stackup }
fn fab(outer: f64, inner: f64, d: &[(&str, f64, &str, f64)]) -> Stackup {
    let n = d.len() + 1;
    Stackup { copper: (0..n).map(|i| if i == 0 || i + 1 == n { outer } else { inner }).collect(),
        dielectrics: d.iter().map(|(kind, t, mat, er)| Dielectric { kind: (*kind).into(), subs: vec![Sub { thickness: *t, locked: false, material: (*mat).into(), epsilon_r: *er, loss_tangent: 0.02, color: None, spec_frequency: None, model: None }] }).collect(),
        mask: [Some(Mask { thickness: 0.01524, material: Some("LPI solder mask".into()), epsilon_r: 3.8, loss_tangent: 0.0, color: None }), Some(Mask { thickness: 0.01524, material: Some("LPI solder mask".into()), epsilon_r: 3.8, loss_tangent: 0.0, color: None })],
        silk: [Some(Silk::default()), Some(Silk::default())], paste: [true, true], finish: "None".into(), impedance_controlled: false, edge_connector: "none".into(), edge_plating: false, defined: true }
}
/// Nominal builds from fabs' published impedance stackups. A fab revises these: the answer of a preset says to check its current table.
pub const PRESETS: &[Preset] = &[
    Preset { name: "JLC04161H-7628", copper_layers: 4, about: "4 layers, 1.6 mm, 1 oz outer / 0.5 oz inner, 7628 prepreg 0.2104 mm (er 4.4) over a 1.065 mm core: the fab's default 4-layer build", build: || fab(0.035, 0.0152, &[("prepreg", 0.2104, "7628", 4.4), ("core", 1.065, "FR4 core", 4.6), ("prepreg", 0.2104, "7628", 4.4)]) },
    Preset { name: "JLC04161H-3313", copper_layers: 4, about: "4 layers, 1.6 mm, 1 oz outer / 0.5 oz inner, 3313 prepreg 0.0994 mm (er 4.1) over a 1.265 mm core: thin outer dielectric for narrow controlled-impedance traces (USB 3, PCIe, HDMI)", build: || fab(0.035, 0.0152, &[("prepreg", 0.0994, "3313", 4.1), ("core", 1.265, "FR4 core", 4.6), ("prepreg", 0.0994, "3313", 4.1)]) },
    Preset { name: "JLC04161H-2116", copper_layers: 4, about: "4 layers, 1.6 mm, 1 oz outer / 0.5 oz inner, 2116 prepreg 0.1164 mm (er 4.16) over a 1.265 mm core", build: || fab(0.035, 0.0152, &[("prepreg", 0.1164, "2116", 4.16), ("core", 1.265, "FR4 core", 4.6), ("prepreg", 0.1164, "2116", 4.16)]) },
    Preset { name: "JLC06161H-3313", copper_layers: 6, about: "6 layers, 1.6 mm, 1 oz outer / 0.5 oz inner, 3313 prepreg 0.0994 mm (er 4.1) outside, two 0.55 mm cores around a 2116 prepreg 0.1088 mm", build: || fab(0.035, 0.0152, &[("prepreg", 0.0994, "3313", 4.1), ("core", 0.55, "FR4 core", 4.6), ("prepreg", 0.1088, "2116", 4.16), ("core", 0.55, "FR4 core", 4.6), ("prepreg", 0.0994, "3313", 4.1)]) },
    Preset { name: "JLC02161H", copper_layers: 2, about: "2 layers, 1.6 mm, 1 oz copper on a 1.5 mm FR4 core (er 4.6)", build: || fab(0.035, 0.035, &[("core", 1.5, "FR4 core", 4.6)]) },
    Preset { name: "generic-4-1.6", copper_layers: 4, about: "4 layers, 1.6 mm, 1 oz everywhere, FR4 er 4.5: a placeholder until the fab's build is known (not for impedance control)", build: || { let mut s = Stackup::default_for(4, 1.6); s.defined = true; s } },
];
pub fn preset(name: &str) -> Result<Stackup, String> {
    let want = name.trim().to_ascii_lowercase();
    PRESETS.iter().find(|p| p.name.to_ascii_lowercase() == want).map(|p| (p.build)())
        .ok_or_else(|| format!("no stackup preset \"{name}\". Presets: {}. For any other build give the values: {{stackup: {{copper_layers: 4, outer_copper: 0.035, inner_copper: 0.0152, dielectrics: [{{type: \"prepreg\", thickness: 0.2104, material: \"7628\", epsilon_r: 4.4}}, ...]}}}}", PRESETS.iter().map(|p| p.name).collect::<Vec<_>>().join(", ")))
}
pub fn presets_json() -> Value {
    json!({"presets": PRESETS.iter().map(|p| { let s = (p.build)(); json!({"name": p.name, "copper_layers": p.copper_layers, "thickness": s.thickness(), "about": p.about}) }).collect::<Vec<_>>(),
        "use": "{stackup: {preset: \"<name>\", finish: \"ENIG\", impedance_controlled: true}}", "note": PRESET_NOTE})
}
const PRESET_NOTE: &str = "Preset values are the fab's published nominal build; fabs revise them. Before ordering controlled impedance, compare with the fab's current stackup table and its impedance calculator.";

// ---- the op's argument ----

fn keys(o: &Map<String, Value>, valid: &[&str], what: &str) -> Result<(), String> {
    match o.keys().find(|k| !valid.contains(&k.as_str())) { None => Ok(()), Some(k) => Err(format!("{what} has no \"{k}\". Its keys: {}", valid.join(", "))) }
}
/// A length in mm: a number, or text with a unit ("35um", "0.2mm", "1.4mil"; "1oz" where `oz`, for copper weight).
fn length(v: &Value, what: &str, oz: bool) -> Result<f64, String> {
    let bad = || format!("{what} is a thickness in mm (a number > 0{}), not {v}", if oz { ", or a copper weight like \"1oz\" / \"0.5oz\"" } else { "" });
    let x = match v {
        Value::Number(n) => n.as_f64().ok_or_else(bad)?,
        Value::String(s) => { let t = s.trim().to_ascii_lowercase().replace(' ', ""); let take = |suffix: &str, k: f64| t.strip_suffix(suffix).and_then(|n| n.parse::<f64>().ok()).map(|n| n * k);
            if oz { if let Some(x) = take("oz", 0.035) { x } else { take("um", 0.001).or(take("mil", 0.0254)).or(take("mm", 1.0)).or(t.parse().ok()).ok_or_else(bad)? } }
            else { take("um", 0.001).or(take("mil", 0.0254)).or(take("mm", 1.0)).or(t.parse().ok()).ok_or_else(bad)? } }
        _ => return Err(bad()),
    };
    if !(x > 0.0 && x <= 10.0) { return Err(bad()) }
    let rounded = r(x);
    if rounded == 0.0 { return Err(format!("{what} gives a zero thickness at KiCad's 1 nm resolution")) }
    Ok(rounded)
}
fn ratio(v: &Value, what: &str, min: f64) -> Result<f64, String> { v.as_f64().filter(|x| *x >= min && *x < 1000.0).ok_or(format!("{what} is a number >= {min}, not {v}")) }
fn text(v: &Value, what: &str) -> Result<String, String> { v.as_str().map(str::to_string).ok_or(format!("{what} is text, not {v}")) }
fn flag(v: &Value, what: &str) -> Result<bool, String> { v.as_bool().ok_or(format!("{what} is true or false, not {v}")) }
fn one_of(v: &Value, what: &str, valid: &[&str]) -> Result<String, String> {
    let s = v.as_str().unwrap_or(""); valid.iter().find(|x| x.eq_ignore_ascii_case(s)).map(|x| x.to_string()).ok_or(format!("{what} is one of {}, not {v}", valid.join(", ")))
}
fn patch_sub(s: &mut Sub, o: &Map<String, Value>, what: &str) -> Result<(), String> {
    if let Some(v) = o.get("thickness") { s.thickness = length(v, &format!("{what}.thickness"), false)? }
    if let Some(v) = o.get("material") { s.material = text(v, &format!("{what}.material"))? }
    if let Some(v) = o.get("epsilon_r") { s.epsilon_r = ratio(v, &format!("{what}.epsilon_r"), 1.0)? }
    if let Some(v) = o.get("loss_tangent") { s.loss_tangent = ratio(v, &format!("{what}.loss_tangent"), 0.0)? }
    if let Some(v) = o.get("locked") { s.locked = flag(v, &format!("{what}.locked"))? }
    if let Some(v) = o.get("color") { s.color = Some(text(v, &format!("{what}.color"))?) }
    Ok(())
}
fn patch_dielectric(d: &mut Dielectric, v: &Value, what: &str) -> Result<(), String> {
    let o = v.as_object().ok_or(format!("{what} is an object with {}", DIELECTRIC_KEYS.join(", ")))?;
    keys(o, DIELECTRIC_KEYS, what)?;
    if let Some(v) = o.get("type") { d.kind = one_of(v, &format!("{what}.type"), DIELECTRIC_TYPES)? }
    if let Some(subs) = o.get("sublayers") {
        let a = subs.as_array().filter(|a| !a.is_empty()).ok_or(format!("{what}.sublayers is a list of {{thickness, material, epsilon_r, loss_tangent}}, top to bottom"))?;
        if o.contains_key("thickness") { return Err(format!("{what} has sublayers: give each its own thickness, not one for the whole")) }
        // New plies may inherit material properties but have their own colour.
        let base = Sub { color: None, ..d.subs.first().cloned().unwrap_or_else(|| Sub::fr4(0.1)) };
        d.subs = a.iter().enumerate().map(|(k, sv)| { let w = format!("{what}.sublayers[{k}]"); let so = sv.as_object().ok_or(format!("{w} is an object"))?; keys(so, &DIELECTRIC_KEYS[1..7], &w)?;
            let mut s = d.subs.get(k).cloned().unwrap_or_else(|| base.clone()); patch_sub(&mut s, so, &w)?; Ok(s) }).collect::<Result<_, String>>()?;
    } else if d.subs.len() == 1 { patch_sub(&mut d.subs[0], o, what)? }
    else if o.keys().any(|k| k != "type") { return Err(format!("{what} is made of {} sublayers: set them with sublayers: [{{thickness, material, epsilon_r, loss_tangent}}, ...]", d.subs.len())) }
    Ok(())
}
fn patch_mask(m: &mut Mask, v: &Value, what: &str) -> Result<(), String> {
    let o = v.as_object().ok_or(format!("{what} is an object with {}", MASK_KEYS.join(", ")))?; keys(o, MASK_KEYS, what)?;
    if let Some(v) = o.get("thickness") { m.thickness = length(v, &format!("{what}.thickness"), false)? }
    if let Some(v) = o.get("material") { m.material = Some(text(v, &format!("{what}.material"))?) }
    if let Some(v) = o.get("epsilon_r") { m.epsilon_r = ratio(v, &format!("{what}.epsilon_r"), 1.0)?; if m.material.is_none() { m.material = Some("Solder mask".into()) } }
    if let Some(v) = o.get("loss_tangent") { m.loss_tangent = ratio(v, &format!("{what}.loss_tangent"), 0.0)? }
    if let Some(v) = o.get("color") { m.color = Some(text(v, &format!("{what}.color"))?) }
    Ok(())
}
fn patch_silk(k: &mut Silk, v: &Value, what: &str) -> Result<(), String> {
    let o = v.as_object().ok_or(format!("{what} is an object with {}", SILK_KEYS.join(", ")))?; keys(o, SILK_KEYS, what)?;
    if let Some(v) = o.get("material") { k.material = Some(text(v, &format!("{what}.material"))?) }
    if let Some(v) = o.get("color") { k.color = Some(text(v, &format!("{what}.color"))?) }
    Ok(())
}

/// What the op asks: a read of the stackup, the list of presets, or a change.
#[derive(Debug, PartialEq)]
pub enum Ask { Get, Presets, Set }
pub fn ask(arg: &Value) -> Result<Ask, String> {
    match arg {
        Value::String(s) if s == "get" => Ok(Ask::Get), Value::String(s) if s == "presets" => Ok(Ask::Presets), Value::Bool(true) => Ok(Ask::Get),
        Value::Object(o) if o.is_empty() => Ok(Ask::Get),
        Value::Object(o) => { keys(o, SET_KEYS, "stackup")?; Ok(Ask::Set) }
        _ => Err(format!("stackup is \"get\" (the board's stackup), \"presets\" (the fab builds known here), or an object that changes it, with any of: {}. Example: {{stackup: {{preset: \"JLC04161H-7628\", finish: \"ENIG\"}}}}", SET_KEYS.join(", "))),
    }
}
/// Whether the op changes the board (false also for an argument `ask` refuses: that fails before anything is written).
pub fn writes(arg: &Value) -> bool { matches!(ask(arg), Ok(Ask::Set)) }
/// The check before anything is opened or sent: the argument's shape, keys, enums and units (against KiCad's default stackup, since the
/// board's own is not read yet; what depends on the board, such as a layer's name, is checked again when it runs).
pub fn validate(arg: &Value, board: bool) -> Result<(), String> {
    if !board { return Err("stackup is a board op: send it with the .kicad_pcb's path".into()) }
    if ask(arg)? != Ask::Set { return Ok(()) }
    let o = arg.as_object().unwrap();
    // names of a `layers` patch depend on the board's layer count, which only a preset or copper_layers in the same op says here
    if o.contains_key("layers") && !o.contains_key("preset") && !o.contains_key("copper_layers") { let mut rest = o.clone(); rest.remove("layers"); return apply(&Stackup::default_for(2, 1.6), &Value::Object(rest)).map(|_| ()) }
    if o.contains_key("dielectrics") || o.contains_key("copper") { if !o.contains_key("preset") && !o.contains_key("copper_layers") { return Ok(()) } }
    apply(&Stackup::default_for(2, 1.6), arg).map(|_| ())
}

/// The stackup after the change `arg` asks of `cur`. Order: preset, layer count, whole lists, single layers, then the board's totals.
pub fn apply(cur: &Stackup, arg: &Value) -> Result<Stackup, String> {
    let o = arg.as_object().ok_or("stackup takes an object to change the stackup")?;
    keys(o, SET_KEYS, "stackup")?;
    let mut s = cur.clone(); s.defined = true;
    if let Some(p) = o.get("preset") {
        let p = preset(p.as_str().ok_or("preset is a name; {stackup: \"presets\"} lists them")?)?;
        // the build is the fab's; the colours, finish and edge settings stay the board's
        let color = |i: usize| cur.mask[i].as_ref().and_then(|m| m.color.clone());
        s.copper = p.copper; s.dielectrics = p.dielectrics;
        s.mask = [p.mask[0].clone().map(|m| Mask { color: color(0), ..m }), p.mask[1].clone().map(|m| Mask { color: color(1), ..m })];
    }
    if let Some(v) = o.get("copper_layers") {
        let n = v.as_u64().filter(|n| *n >= 2 && *n <= 32 && n % 2 == 0).ok_or(format!("copper_layers is the number of copper layers: 2, or an even number up to 32, not {v}"))? as usize;
        if n != s.copper.len() {
            if o.contains_key("preset") { return Err(format!("preset {} is a {}-layer build, and copper_layers asks for {n}: leave copper_layers out, or pick a preset of {n} layers ({{stackup: \"presets\"}})", o["preset"], s.copper.len())) }
            let (outer, inner) = (s.copper[0], if s.copper.len() > 2 { s.copper[1] } else { s.copper[0] });
            let total = match o.get("thickness") { Some(t) => length(t, "thickness", false)?, None => cur.thickness() };
            let masks: f64 = s.mask.iter().flatten().map(|m| m.thickness).sum();
            let each = (total - 2.0 * outer - (n - 2) as f64 * inner - masks) / (n - 1) as f64;
            if each < 0.02 { return Err(format!("a {total} mm board has no room for {n} copper layers: give a larger thickness, or the dielectrics themselves")) }
            let like = s.dielectrics.first().and_then(|d| d.subs.first()).cloned().unwrap_or_else(|| Sub::fr4(each));
            s.copper = (0..n).map(|i| if i == 0 || i + 1 == n { outer } else { inner }).collect();
            s.dielectrics = (1..n).map(|i| Dielectric { kind: if n == 2 || i % 2 == 0 { "core" } else { "prepreg" }.into(), subs: vec![Sub { thickness: r(each), locked: false, color: None, ..like.clone() }] }).collect();
        }
    }
    let n = s.copper.len();
    if let Some(v) = o.get("dielectrics") {
        let a = v.as_array().filter(|a| a.len() == n - 1).ok_or(format!("dielectrics lists the {} dielectric(s) between the {n} copper layers, top to bottom, each {{type: core|prepreg, thickness, material, epsilon_r, loss_tangent}}; it has {}. To change the layer count too, send copper_layers with it",
            n - 1, v.as_array().map_or("no list".to_string(), |a| a.len().to_string())))?;
        for (i, dv) in a.iter().enumerate() { patch_dielectric(&mut s.dielectrics[i], dv, &format!("dielectrics[{i}]"))? }
    }
    if let Some(v) = o.get("copper") {
        let a = v.as_array().filter(|a| a.len() == n).ok_or(format!("copper lists the thickness of each of the {n} copper layers, top to bottom (mm, or \"1oz\"); for all outer or all inner layers use outer_copper / inner_copper"))?;
        for (i, cv) in a.iter().enumerate() { s.copper[i] = length(cv, &format!("copper[{i}]"), true)? }
    }
    if let Some(v) = o.get("outer_copper") { let t = length(v, "outer_copper", true)?; s.copper[0] = t; s.copper[n - 1] = t }
    if let Some(v) = o.get("inner_copper") {
        if n == 2 { return Err("inner_copper: a 2-layer board has no inner copper (copper_layers: 4 adds some)".into()) }
        let t = length(v, "inner_copper", true)?; for c in &mut s.copper[1..n - 1] { *c = t }
    }
    if let Some(v) = o.get("mask") { for i in 0..2 { patch_mask(s.mask[i].get_or_insert_with(Mask::default), v, "mask")? } }
    if let Some(v) = o.get("silk") { for i in 0..2 { patch_silk(s.silk[i].get_or_insert_with(Silk::default), v, "silk")? } }
    if let Some(v) = o.get("layers") {
        let m = v.as_object().ok_or("layers is an object of the layers to change by name: {\"dielectric 1\": {thickness: 0.2104, epsilon_r: 4.4}, \"F.Cu\": {thickness: 0.035}}")?;
        for (name, pv) in m {
            let what = format!("layers[\"{name}\"]");
            let unknown = || format!("the stackup has no layer \"{name}\". Its layers, top to bottom: {}", s.names().join(", "));
            if let Some(k) = name.strip_prefix("dielectric ").and_then(|k| k.trim().parse::<usize>().ok()) {
                if k < 1 || k >= n { return Err(unknown()) }
                patch_dielectric(&mut s.dielectrics[k - 1], pv, &what)?
            } else if name.ends_with(".Cu") {
                let i = (0..n).find(|i| cu_name(*i, n) == *name).ok_or_else(unknown)?;
                let po = pv.as_object().ok_or(format!("{what} is {{thickness}}"))?; keys(po, &["thickness"], &what)?;
                if let Some(t) = po.get("thickness") { s.copper[i] = length(t, &format!("{what}.thickness"), true)? }
            } else { match name.as_str() {
                "F.Mask" => patch_mask(s.mask[0].get_or_insert_with(Mask::default), pv, &what)?, "B.Mask" => patch_mask(s.mask[1].get_or_insert_with(Mask::default), pv, &what)?,
                "F.SilkS" => patch_silk(s.silk[0].get_or_insert_with(Silk::default), pv, &what)?, "B.SilkS" => patch_silk(s.silk[1].get_or_insert_with(Silk::default), pv, &what)?,
                _ => return Err(unknown()) } }
        }
    }
    // Restore matching colours only after both forms of dielectric patch
    // have rebuilt the plies. An explicit colour (even an empty one) wins.
    if o.contains_key("preset") || s.copper.len() != cur.copper.len() {
        for (new, old) in s.dielectrics.iter_mut().zip(&cur.dielectrics) {
            for (ply, previous) in new.subs.iter_mut().zip(&old.subs) {
                if ply.color.is_none() { ply.color.clone_from(&previous.color) }
            }
        }
    }
    if let Some(v) = o.get("finish") { s.finish = one_of(v, "finish", FINISHES)? }
    if let Some(v) = o.get("impedance_controlled") { s.impedance_controlled = flag(v, "impedance_controlled")? }
    if let Some(v) = o.get("edge_connector") { s.edge_connector = match v { Value::Bool(b) => if *b { "yes" } else { "none" }.to_string(), _ => one_of(v, "edge_connector", EDGE_CONNECTORS)? } }
    if let Some(v) = o.get("edge_plating") { s.edge_plating = flag(v, "edge_plating")? }
    if let Some(v) = o.get("thickness") {
        let want = length(v, "thickness", false)?; let gap = want - s.thickness();
        let explicit = o.contains_key("dielectrics") || o.contains_key("preset") || o.get("layers").and_then(Value::as_object).is_some_and(|m| m.keys().any(|k| k.starts_with("dielectric ")));
        if explicit { if gap.abs() > 0.1 * want.max(0.1) { return Err(format!("thickness {want} mm is not what these layers add up to ({} mm): leave thickness out (it is the sum of the layers), or change a dielectric", s.thickness())) } }
        else if gap.abs() > 1e-6 {
            // the finished thickness is reached the way a fab reaches it: in the cores (every dielectric when there is no core), not in what sets the impedance
            let pick = |d: &Dielectric| d.kind == "core";
            let any_core = s.dielectrics.iter().any(|d| pick(d) && d.subs.iter().any(|x| !x.locked));
            let mut free: Vec<&mut Sub> = s.dielectrics.iter_mut().filter(|d| !any_core || pick(d)).flat_map(|d| d.subs.iter_mut()).filter(|x| !x.locked).collect();
            if free.is_empty() { return Err("thickness cannot be reached: every dielectric's thickness is locked".into()) }
            let each = gap / free.len() as f64;
            if free.iter().any(|x| x.thickness + each < 0.02) { return Err(format!("a {want} mm board has no room for this copper and these dielectrics (they need at least {} mm): give a larger thickness or thinner layers", num(r(want - gap - free.iter().map(|x| x.thickness - 0.02).sum::<f64>())))) }
            for x in free.iter_mut() { x.thickness = r(x.thickness + each) }
        }
    }
    s.check_thicknesses()?;
    Ok(s)
}

/// What a change answers: the stackup now, what differs from before in words, and what to do next.
fn changed(before: &Stackup, after: &Stackup, arg: &Value) -> Value {
    let (a, b) = (before.to_json(), after.to_json());
    let mut diff = vec![];
    for k in ["copper_layers", "thickness", "finish", "impedance_controlled", "edge_connector", "edge_plating"] { if a[k] != b[k] { diff.push(format!("{k}: {} -> {}", a[k], b[k])) } }
    let rows = |v: &Value| -> Vec<(String, Value)> { v["layers"].as_array().into_iter().flatten().map(|l| (l["name"].as_str().unwrap_or("").to_string(), l.clone())).collect() };
    let (ra, rb) = (rows(&a), rows(&b));
    for (name, row) in &rb { match ra.iter().find(|x| x.0 == *name) {
        None => diff.push(format!("{name}: added")),
        Some((_, old)) => for (k, v) in row.as_object().into_iter().flatten() { if old[k] != *v { diff.push(format!("{name}.{k}: {} -> {v}", old[k])) } } } }
    for (name, _) in &ra { if !rb.iter().any(|x| x.0 == *name) { diff.push(format!("{name}: removed")) } }
    let mut out = json!({"stackup": b, "changed": diff});
    let mut next = vec![];
    if arg.get("preset").is_some() { out["note"] = json!(PRESET_NOTE) }
    if before.copper.len() != after.copper.len() || before.dielectrics != after.dielectrics || before.copper != after.copper {
        next.push("Track widths for a target impedance depend on these values: set the net classes' widths and gaps for this stackup ({netclass: ...}), then refill zones.".to_string()) }
    if !next.is_empty() { out["next"] = json!(next.join(" ")) }
    out
}

/// A KiCad without the write handler, by its refusal.
pub fn unhandled(e: &str) -> bool { e.contains("AS_UNHANDLED") || e.contains("no handler") || e.contains("not yet implemented") || e.contains("not implemented") || e.contains("Read-only for now") }
/// Whether the runtime says it writes stackups (its capability list), for a caller choosing between `run` and `run_file` ahead of time.
pub fn live_capable(caps: &[String]) -> bool { caps.iter().any(|c| { let c = c.to_ascii_lowercase(); c.contains("updateboardstackup") || c == "stackup-write" || c == "board.stackup.write" }) }

/// A write replaces the entire layer set. Preserve every technical/user layer and
/// never let SetBoardEnabledLayers delete items (removals use splice's occupancy guard).
fn enabled_layers(response: &Value) -> Result<(usize, Vec<String>), String> {
    let n = response["copper_layer_count"].as_u64().filter(|n| (2..=32).contains(n) && n % 2 == 0)
        .ok_or("KiCad returned no valid copper_layer_count")? as usize;
    let layers = response["layers"].as_array().ok_or("KiCad returned no enabled layer list")?;
    let mut other = Vec::new();
    for layer in layers {
        let name = layer.as_str().filter(|l| l.starts_with("BL_")).ok_or("unknown enabled layer in KiCad response")?;
        if !name.ends_with("_Cu") { other.push(name.to_owned()) }
    }
    if layers.len() - other.len() != n || (0..n).any(|i| !layers.contains(&json!(super::layer_enum(&cu_name(i, n))))) {
        return Err(format!("KiCad's enabled copper layers disagree with its count of {n}"));
    }
    Ok((n, other))
}

/// KiCad validates the stackup against its design settings. SetBoardEnabledLayers updates
/// the copper count there, and UpdateBoardStackup derives board thickness from the rows.
/// Replacing unrelated minimum constraints with SetBoardDesignRules would lose project rules.
async fn enable_copper(c: &dyn Call, doc: &Value, n: usize, stack: &Value, unconfirmed: &mut bool) -> Result<bool, String> {
    let get = format!("{B}GetBoardEnabledLayers");
    let (old, mut other) = enabled_layers(&c.call(&get, json!({"board": doc})).await?)?;
    if old == n { return Ok(false) }
    if old > n { return Err(NEEDS_FILE.into()) }
    for (i, row) in stack["layers"].as_array().into_iter().flatten().enumerate() {
        // Values inherited from an existing stack bypass the argument parser.
        // Check them against the live write handler before growing the board.
        let plies = row["dielectric"]["layer"].as_array().into_iter().flatten();
        for material in row.get("soldermask").into_iter().chain(plies) {
            if material["epsilon_r"].as_f64().unwrap_or_default() < 1.0
                || material["loss_tangent"].as_f64().unwrap_or_default() < 0.0
                || material["spec_frequency"].as_f64().unwrap_or_default() < 0.0 {
                return Err(format!("stackup.layers[{i}] needs epsilon_r >= 1 and nonnegative loss_tangent and spec_frequency before enabling more layers"));
            }
        }
        if matches!(row["type"].as_str(), Some("BSLT_SILKSCREEN" | "BSLT_SOLDERMASK" | "BSLT_SOLDERPASTE")) {
            let layer = row["layer"].as_str().unwrap().to_owned();
            if !other.contains(&layer) { other.push(layer) }
        }
    }
    let msg = json!({"board": doc, "copper_layer_count": n, "layers": other});
    *unconfirmed = true;
    if let Err(e) = c.call(&format!("{B}SetBoardEnabledLayers"), msg).await {
        if unhandled(&e) { *unconfirmed = false; return Err(NEEDS_FILE.into()) }
        return Err(format!("could not confirm enabled layers in KiCad: {e}"))
    }
    let response = c.call(&get, json!({"board": doc})).await
        .map_err(|e| format!("requested {n} copper layers in the open board but could not verify them: {e}"))?;
    let (actual, kept) = enabled_layers(&response)?;
    if actual != n || !other.iter().all(|l| kept.contains(l)) {
        return Err(format!("requested {n} copper layers with the board's technical layers preserved, KiCad reports {actual} copper layers and {kept:?}"));
    }
    Ok(true)
}

/// Live writes bypass item commits. From the first setter until verification, even a
/// lost IPC reply can mean the open board changed. Only an unsupported first setter
/// can safely fall back to the file without verification.
pub(super) async fn run(c: &dyn Call, doc: &Value, arg: &Value, unconfirmed: &mut bool) -> Result<Value, String> {
    match ask(arg)? {
        Ask::Presets => Ok(presets_json()),
        Ask::Get => Ok(json!({"stackup": Stackup::from_ipc(&c.call(&format!("{B}GetBoardStackup"), json!({"board": doc})).await?)?.to_json()})),
        Ask::Set => {
            let current = c.call(&format!("{B}GetBoardStackup"), json!({"board": doc})).await?;
            let before = Stackup::from_ipc(&current)?;
            let want = apply(&before, arg)?;
            let n = want.copper.len();
            let stack = want.to_ipc();
            // The count on BoardStackup was introduced with the write handler. Don't
            // modify layers on a read-only runtime before taking the file fallback.
            let resize = if arg.get("preset").is_some() || arg.get("copper_layers").is_some() {
                if current["stackup"].get("copper_layer_count").is_none() && current.get("copper_layer_count").is_none() && !live_capable(&c.caps()) {
                    return Err(NEEDS_FILE.into())
                }
                enable_copper(c, doc, n, &stack, unconfirmed).await?
            } else { false };
            if !resize && want == before { return Ok(json!({"stackup": before.to_json(), "changed": [], "note": "the stackup already has these values"})) }
            *unconfirmed = true;
            let resp = match c.call(&format!("{B}UpdateBoardStackup"), json!({"board": doc, "stackup": stack})).await {
                Ok(v) => v,
                Err(e) if resize => return Err(format!("KiCad enabled {n} copper layers in the open board but the physical stackup update was not confirmed: {e}")),
                Err(e) if unhandled(&e) => { *unconfirmed = false; return Err(NEEDS_FILE.into()) }
                Err(e) => return Err(e),
            };
            // Read the actual board after a layer change, even when the update echoed the requested build.
            let after = match Stackup::from_ipc(&resp) {
                Ok(s) if !resize => s,
                _ => Stackup::from_ipc(&c.call(&format!("{B}GetBoardStackup"), json!({"board": doc})).await?)?,
            };
            if after.copper.len() != n { return Err(format!("requested {n} copper layers, but the open board's stackup has {}", after.copper.len())) }
            *unconfirmed = false;
            let mut out = changed(&before, &after, arg);
            if after.to_json() != want.to_json() { out["differs"] = json!("KiCad kept some values differently from what was asked: `stackup` is what the board has now") }
            Ok(out)
        }
    }
}

/// The ops on the saved board file's text (a call of stackup ops alone): the answer of each, and the new text when one changed it.
/// Pure: the caller reads and writes the file, and refuses first when the open KiCad holds unsaved edits of it.
pub fn run_text(text: &str, args: &[&Value]) -> Result<(Vec<Value>, Option<String>), String> {
    let mut cur: Option<Stackup> = None; let (mut out, mut new) = (vec![], None::<String>);
    for arg in args {
        match ask(arg)? {
            Ask::Presets => out.push(presets_json()),
            Ask::Get => { let s = match &cur { Some(s) => s.clone(), None => Stackup::from_file(text)? }; out.push(json!({"stackup": s.to_json()})); cur = Some(s) }
            Ask::Set => {
                let before = match &cur { Some(s) => s.clone(), None => Stackup::from_file(text)? };
                let after = apply(&before, arg)?;
                if after == before { out.push(json!({"stackup": before.to_json(), "changed": [], "note": "the stackup already has these values"})) }
                else { new = Some(after.splice(new.as_deref().unwrap_or(text))?); out.push(changed(&before, &after, arg)) }
                cur = Some(after);
            }
        }
    }
    Ok((out, new))
}
/// `run_text` on a file: read, and when changed, written beside itself and renamed over it (never a half-written board).
pub fn run_file(path: &str, args: &[&Value]) -> Result<(Vec<Value>, bool), String> {
    if !path.ends_with(".kicad_pcb") { return Err("stackup is a board op: send it with the .kicad_pcb's path".into()) }
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let (out, new) = run_text(&text, args)?;
    let Some(new) = new else { return Ok((out, false)) };
    let tmp = format!("{path}.stackup.tmp");
    std::fs::write(&tmp, new).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| { let _ = std::fs::remove_file(&tmp); format!("cannot write {path}: {e}") })?;
    Ok((out, true))
}

/// The op's own documentation, for `describe` and for errors: every key, its values and an example of each form.
pub fn doc() -> Value {
    json!({
        "op": VERB, "on": "board", "summary": "Read or set the board's physical stackup (Board Setup > Physical Stackup): copper count and thicknesses, dielectric type/thickness/material/epsilon_r/loss_tangent, solder mask, finish, impedance control. Lengths in mm.",
        "forms": {
            "\"get\"": "the stackup as rows, top to bottom (read only)",
            "\"presets\"": "the fab builds known here (read only, no board needed)",
            "{...}": "a change: any of the keys below, applied in this order: preset, copper_layers, dielectrics, copper, layers, finish and flags, thickness",
        },
        "keys": {
            "preset": {"type": "string", "values": PRESETS.iter().map(|p| p.name).collect::<Vec<_>>(), "does": "a fab's whole build (sets the copper count too); the board's colours, finish and edge settings stay"},
            "copper_layers": {"type": "integer", "values": "2, 4, 6 ... 32", "does": "changes the number of copper layers; refused while a layer that would go still has items"},
            "thickness": {"type": "mm", "does": "the finished board thickness: reached by resizing the cores (ignored as a target when the dielectrics are given, where it must match their sum)"},
            "outer_copper": {"type": "mm | \"1oz\"", "does": "F.Cu and B.Cu"}, "inner_copper": {"type": "mm | \"0.5oz\"", "does": "every inner copper layer"},
            "copper": {"type": "[mm | oz, ...]", "does": "every copper layer, top to bottom"},
            "dielectrics": {"type": "[{type, thickness, material, epsilon_r, loss_tangent, locked?, color?, sublayers?}, ...]", "does": "every dielectric between copper, top to bottom (one fewer than copper layers)", "type_values": DIELECTRIC_TYPES},
            "layers": {"type": "{name: {...}}", "does": "single layers by name (\"dielectric 1\", \"F.Cu\", \"In1.Cu\", \"F.Mask\", \"F.SilkS\" ...) with the keys of their kind"},
            "mask": {"type": "{thickness, material, epsilon_r, loss_tangent, color}", "does": "both solder masks"}, "silk": {"type": "{material, color}", "does": "both silkscreens"},
            "finish": {"type": "string", "values": FINISHES}, "impedance_controlled": {"type": "boolean"}, "edge_connector": {"type": "string", "values": EDGE_CONNECTORS}, "edge_plating": {"type": "boolean"},
        },
        "examples": [
            {"stackup": "get"},
            {"stackup": {"preset": "JLC04161H-7628", "finish": "ENIG", "impedance_controlled": true}},
            {"stackup": {"copper_layers": 4, "thickness": 1.6, "outer_copper": "1oz", "inner_copper": "0.5oz"}},
            {"stackup": {"layers": {"dielectric 1": {"type": "prepreg", "thickness": 0.0994, "material": "3313", "epsilon_r": 4.1}}}},
        ],
        "notes": ["Sent with other ops it is written through KiCad (UpdateBoardStackup) where the runtime has that; sent alone it also works on a KiCad without it, by the saved board file.", PRESET_NOTE],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::kicad::knew;

    fn board(n: u32) -> String { knew::pcb_text(&knew::Board { copper: n, thickness: 1.6, outline: None }, None, None, "00000000-0000-0000-0000-000000000001") }

    #[test] fn a_new_boards_stackup_reads_as_rows() {
        let s = Stackup::from_file(&board(4)).unwrap();
        assert_eq!((s.copper.len(), s.dielectrics.len(), s.defined), (4, 3, true));
        let j = s.to_json();
        assert_eq!(j["copper_layers"], 4); assert_eq!(j["thickness"], 1.6);
        let names: Vec<&str> = j["layers"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["F.SilkS", "F.Mask", "F.Cu", "dielectric 1", "In1.Cu", "dielectric 2", "In2.Cu", "dielectric 3", "B.Cu", "B.Mask", "B.SilkS"]);
        assert_eq!(j["layers"][3], json!({"name": "dielectric 1", "type": "prepreg", "thickness": 0.48, "material": "FR4", "epsilon_r": 4.5, "loss_tangent": 0.02}));
    }
    #[test] fn a_board_without_a_stackup_reads_as_kicads_default_and_says_so() {
        let t = board(2); let (a, b) = block(&t, "(stackup", 0).unwrap();
        let bare = format!("{}{}", &t[..a], &t[b..]);
        let s = Stackup::from_file(&bare).unwrap();
        assert!(!s.defined); assert_eq!(s.copper.len(), 2);
        assert!(s.to_json()["note"].as_str().unwrap().contains("no stackup of its own"));
        // and a change puts the block in
        let (out, new) = run_text(&bare, &[&json!({"finish": "ENIG"})]).unwrap();
        assert_eq!(out[0]["stackup"]["finish"], "ENIG");
        assert!(Stackup::from_file(&new.unwrap()).unwrap().defined);
    }
    #[test] fn a_preset_is_written_to_the_file_and_reads_back_the_same() {
        let t = board(4);
        let (out, new) = run_text(&t, &[&json!({"preset": "JLC04161H-7628", "finish": "ENIG", "impedance_controlled": true})]).unwrap();
        let new = new.unwrap();
        let s = Stackup::from_file(&new).unwrap();
        assert_eq!(s.copper, vec![0.035, 0.0152, 0.0152, 0.035]);
        assert_eq!(s.dielectrics.iter().map(|d| (d.kind.as_str(), d.thickness(), d.subs[0].material.as_str(), d.subs[0].epsilon_r)).collect::<Vec<_>>(), vec![("prepreg", 0.2104, "7628", 4.4), ("core", 1.065, "FR4 core", 4.6), ("prepreg", 0.2104, "7628", 4.4)]);
        assert_eq!((s.finish.as_str(), s.impedance_controlled), ("ENIG", true));
        assert_eq!(out[0]["stackup"], s.to_json());
        assert!(out[0]["changed"].as_array().unwrap().iter().any(|c| c == "dielectric 1.thickness: 0.48 -> 0.2104"), "{}", out[0]["changed"]);
        assert!(out[0]["note"].as_str().unwrap().contains("fab's current stackup table"));
        // the board thickness follows the layers; everything outside the three blocks is untouched
        let x = sexpr::parse(new.as_bytes());
        assert_eq!(x.get("general").attr("thickness"), num(s.thickness()));
        assert_eq!(x.get("setup").attr("pad_to_mask_clearance"), "0");
        assert_eq!(new.matches("(stackup").count(), 1);
        // the same op again changes nothing and writes nothing
        let (out, again) = run_text(&new, &[&json!({"preset": "jlc04161h-7628"})]).unwrap();
        assert!(again.is_none()); assert_eq!(out[0]["changed"], json!([]));
    }
    #[test] fn every_preset_builds_a_board_near_its_nominal_thickness() {
        for p in PRESETS { let s = (p.build)(); assert_eq!(s.copper.len(), p.copper_layers, "{}", p.name); assert_eq!(s.dielectrics.len() + 1, s.copper.len()); assert!((s.thickness() - 1.6).abs() < 0.08, "{} is {} mm", p.name, s.thickness()); assert!(preset(p.name).is_ok()) }
        let e = preset("JLC04161H-9999").unwrap_err();
        assert!(e.contains("JLC04161H-7628") && e.contains("JLC04161H-3313") && e.contains("dielectrics:"), "{e}");
    }
    #[test] fn the_layer_count_changes_with_the_layer_table() {
        let t = board(2);
        let (out, new) = run_text(&t, &[&json!({"copper_layers": 4})]).unwrap();
        let new = new.unwrap(); let x = sexpr::parse(new.as_bytes());
        let cu: Vec<(String, String)> = x.get("layers").args().iter().filter_map(|l| match l { Sx::List(v) if v[1].text().ends_with(".Cu") => Some((v[0].text().to_string(), v[1].text().to_string())), _ => None }).collect();
        assert_eq!(cu, [("0".to_string(), "F.Cu".to_string()), ("4".into(), "In1.Cu".into()), ("6".into(), "In2.Cu".into()), ("2".into(), "B.Cu".into())]);
        assert_eq!(x.get("layers").args().len(), 22); // the 18 technical layers are kept
        assert_eq!(out[0]["stackup"]["copper_layers"], 4);
        assert_eq!(out[0]["stackup"]["thickness"], 1.6); // the board keeps its thickness
        assert!(out[0]["next"].as_str().unwrap().contains("net classes"));
        // back to 2 is allowed while the inner layers are empty...
        let (_, back) = run_text(&new, &[&json!({"copper_layers": 2})]).unwrap();
        assert_eq!(Stackup::from_file(&back.unwrap()).unwrap().copper.len(), 2);
        // ...and refused, with nothing written, once something is on one
        let used = new.replacen("\t(embedded_fonts no)", "\t(segment (start 0 0) (end 1 0) (width 0.2) (layer \"In2.Cu\") (net 0))\n\t(embedded_fonts no)", 1);
        let e = run_text(&used, &[&json!({"copper_layers": 2})]).unwrap_err();
        assert!(e.contains("In2.Cu") && e.contains("1 item(s)") && e.contains("Nothing was changed"), "{e}");
    }
    #[test] fn single_values_are_patched_by_name_and_wrong_names_list_the_right_ones() {
        let cur = Stackup::from_file(&board(4)).unwrap();
        let s = apply(&cur, &json!({"layers": {"dielectric 1": {"thickness": "99.4um", "material": "3313", "epsilon_r": 4.1}, "In1.Cu": {"thickness": "0.5oz"}, "F.Mask": {"color": "Black"}}, "outer_copper": "1oz"})).unwrap();
        assert_eq!((s.dielectrics[0].subs[0].thickness, s.dielectrics[0].subs[0].material.as_str(), s.dielectrics[0].subs[0].loss_tangent), (0.0994, "3313", 0.02));
        assert_eq!(s.copper, vec![0.035, 0.0175, 0.035, 0.035]);
        assert_eq!(s.mask[0].as_ref().unwrap().color.as_deref(), Some("Black"));
        assert_eq!(s.dielectrics[1], cur.dielectrics[1]);
        let e = apply(&cur, &json!({"layers": {"dielectric 4": {"thickness": 0.1}}})).unwrap_err();
        assert!(e.contains("no layer \"dielectric 4\"") && e.contains("dielectric 3, B.Cu"), "{e}");
        let e = apply(&cur, &json!({"layers": {"dielectric 1": {"er": 4.1}}})).unwrap_err();
        assert!(e.contains("has no \"er\"") && e.contains("epsilon_r"), "{e}");
        let e = apply(&cur, &json!({"finish": "gold"})).unwrap_err();
        assert!(e.contains("ENIG") && e.contains("Immersion gold"), "{e}");
        let e = apply(&cur, &json!({"dielectrics": [{"thickness": 0.2}]})).unwrap_err();
        assert!(e.contains("lists the 3 dielectric(s)") && e.contains("it has 1"), "{e}");
        let e = apply(&cur, &json!({"stack": 1})).unwrap_err();
        assert!(e.contains("stackup has no \"stack\"") && e.contains("preset, copper_layers"), "{e}");
        let e = apply(&cur, &json!({"copper_layers": 3})).unwrap_err();
        assert!(e.contains("even number"), "{e}");
        let e = apply(&cur, &json!({"preset": "JLC04161H-7628", "copper_layers": 6})).unwrap_err();
        assert!(e.contains("4-layer build"), "{e}");
    }
    #[test] fn a_target_thickness_is_reached_in_the_cores() {
        let cur = apply(&Stackup::from_file(&board(4)).unwrap(), &json!({"preset": "JLC04161H-3313"})).unwrap();
        let s = apply(&cur, &json!({"thickness": 1.2})).unwrap();
        assert!((s.thickness() - 1.2).abs() < 1e-6, "{}", s.thickness());
        assert_eq!(s.dielectrics[0], cur.dielectrics[0]); assert_eq!(s.dielectrics[2], cur.dielectrics[2]); // what sets the impedance stays
        assert!(s.dielectrics[1].thickness() < cur.dielectrics[1].thickness());
        let e = apply(&cur, &json!({"thickness": 0.3})).unwrap_err();
        assert!(e.contains("no room"), "{e}");
        // with the dielectrics given it is their sum, and a thickness far from it is a mistake to say, not to hide
        let e = apply(&cur, &json!({"preset": "JLC04161H-7628", "thickness": 0.8})).unwrap_err();
        assert!(e.contains("add up to"), "{e}");
        assert!(apply(&cur, &json!({"preset": "JLC04161H-7628", "thickness": 1.6})).is_ok());
    }
    #[test] fn sublayers_colours_and_frequency_models_survive_a_rewrite() {
        let t = board(2).replace("(layer \"dielectric 1\"\n\t\t\t\t(type \"core\")\n", "(layer \"dielectric 1\"\n\t\t\t\t(type \"core\")\n\t\t\t\t(color \"FR4 natural\")\n")
            .replace("(loss_tangent 0.02)\n\t\t\t)", "(loss_tangent 0.02)\n\t\t\t\t(spec_frequency 1000000000)\n\t\t\t\t(dielectric_model djordjevic_sarkar)\n\t\t\t\taddsublayer\n\t\t\t\t(thickness 0.2 locked)\n\t\t\t\t(material \"PP\")\n\t\t\t\t(epsilon_r 4.2)\n\t\t\t\t(loss_tangent 0.015)\n\t\t\t)")
            .replace("(copper_finish \"None\")", "(copper_finish \"ENIG\")\n\t\t\t(dielectric_constraints yes)\n\t\t\t(edge_connector bevelled)\n\t\t\t(edge_plating yes)").replace("\t\t\t(dielectric_constraints no)\n", "");
        let s = Stackup::from_file(&t).unwrap();
        assert_eq!(s.dielectrics[0].subs.len(), 2);
        assert_eq!((s.dielectrics[0].subs[0].color.as_deref(), s.dielectrics[0].subs[0].spec_frequency, s.dielectrics[0].subs[0].model.as_deref()), (Some("FR4 natural"), Some(1e9), Some("djordjevic_sarkar")));
        assert!(s.dielectrics[0].subs[1].locked);
        assert_eq!((s.finish.as_str(), s.impedance_controlled, s.edge_connector.as_str(), s.edge_plating), ("ENIG", true, "bevelled", true));
        assert_eq!(s.to_json()["layers"][3]["sublayers"].as_array().unwrap().len(), 2);
        let (_, new) = run_text(&t, &[&json!({"outer_copper": 0.07})]).unwrap();
        let back = Stackup::from_file(&new.unwrap()).unwrap();
        assert_eq!(back.dielectrics, s.dielectrics); assert_eq!((back.edge_connector.as_str(), back.edge_plating, back.copper[0]), ("bevelled", true, 0.07));
        // one thickness for a layer made of two is ambiguous, and says how to say it
        let e = apply(&s, &json!({"layers": {"dielectric 1": {"thickness": 1.0}}})).unwrap_err();
        assert!(e.contains("2 sublayers") && e.contains("sublayers: ["), "{e}");
    }
    #[test] fn the_ipc_message_round_trips_and_omitted_defaults_are_read() {
        let s = apply(&Stackup::from_file(&board(4)).unwrap(), &json!({"preset": "JLC04161H-7628", "finish": "ENIG", "impedance_controlled": true, "edge_connector": "yes", "mask": {"color": "#11223380"}})).unwrap();
        let m = s.to_ipc();
        assert_eq!(m["layers"][3], json!({"layer": "BL_F_Cu", "enabled": true, "type": "BSLT_COPPER", "thickness": {"value_nm": "35000"}, "material_name": "copper"}));
        assert_eq!(m["layers"][4]["dielectric"], json!({"type": "BSDT_PREPREG", "layer": [{"epsilon_r": 4.4, "loss_tangent": 0.02, "material_name": "7628", "thickness": {"value_nm": "210400"}, "thickness_locked": false}]}));
        assert_eq!(m["layers"][2]["color"], json!({"r": 0.0667, "g": 0.1333, "b": 0.2, "a": 0.502}));
        assert_eq!((&m["finish"]["type_name"], &m["impedance"]["is_controlled"], &m["edge"]["connector"]["type"]), (&json!("ENIG"), &json!(true), &json!("BECT_PLAIN")));
        assert_eq!(m["layers"][2]["color_name"], "#11223380");
        let mut numeric_only = m.clone();
        for row in numeric_only["layers"].as_array_mut().unwrap() { row.as_object_mut().unwrap().remove("color_name"); }
        assert_eq!(Stackup::from_ipc(&numeric_only).unwrap(), s);
        let back = Stackup::from_ipc(&json!({"stackup": m})).unwrap();
        assert_eq!(back, s);
        // KiCad's answer as the bridge decodes it: false, 0 and "" are left out, numbers of nm may be numbers, unused inner layers are listed but not enabled
        let wire = json!({"stackup": {"finish": {"type_name": "None"}, "impedance": {}, "edge": {"connector": {"type": "BECT_NONE"}, "plating": {}}, "layers": [
            {"layer": "BL_F_SilkS", "enabled": true, "type": "BSLT_SILKSCREEN", "silkscreen": {}},
            {"layer": "BL_F_Mask", "enabled": true, "type": "BSLT_SOLDERMASK", "thickness": {"value_nm": 10000}, "soldermask": {"epsilon_r": 3.3, "thickness": {"value_nm": 10000}}},
            {"layer": "BL_F_Cu", "enabled": true, "type": "BSLT_COPPER", "thickness": {"value_nm": "35000"}, "material_name": "copper"},
            {"layer": "BL_UNDEFINED", "enabled": true, "type": "BSLT_DIELECTRIC", "thickness": {"value_nm": "1510000"}, "dielectric": {"type": "BSDT_CORE", "layer": [{"epsilon_r": 4.5, "loss_tangent": 0.02, "material_name": "FR4", "thickness": {"value_nm": "1510000"}, "dielectric_model": "DM_CONSTANT"}]}},
            {"layer": "BL_In1_Cu", "type": "BSLT_COPPER", "thickness": {"value_nm": "35000"}},
            {"layer": "BL_B_Cu", "enabled": true, "type": "BSLT_COPPER", "thickness": {"value_nm": "35000"}},
            {"layer": "BL_B_Mask", "enabled": true, "type": "BSLT_SOLDERMASK", "thickness": {"value_nm": "10000"}, "soldermask": {"epsilon_r": 3.3, "thickness": {"value_nm": "10000"}}},
        ]}});
        let s = Stackup::from_ipc(&wire).unwrap();
        assert_eq!((s.copper.len(), s.thickness(), s.impedance_controlled, s.edge_plating, s.dielectrics[0].subs[0].locked), (2, 1.6, false, false, false));
        assert_eq!(s.to_json()["layers"].as_array().unwrap().len(), 6);
    }

    struct Fake { handles_update: bool, board: std::sync::Mutex<Value>, sent: std::sync::Mutex<Vec<String>> }
    impl Call for Fake {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> super::super::Fut<'a> {
            Box::pin(async move {
                self.sent.lock().unwrap().push(ty.rsplit('.').next().unwrap().to_string());
                match ty.rsplit('.').next().unwrap() {
                    "GetBoardStackup" => Ok(json!({"stackup": self.board.lock().unwrap().clone()})),
                    "GetBoardEnabledLayers" => Ok(json!({"copper_layer_count": 4, "layers": ["BL_F_Cu", "BL_In1_Cu", "BL_In2_Cu", "BL_B_Cu"]})),
                    "UpdateBoardStackup" if self.handles_update => { assert_eq!(msg["board"], json!({"type": "DOCTYPE_PCB"})); *self.board.lock().unwrap() = msg["stackup"].clone(); Ok(json!({"stackup": msg["stackup"]})) }
                    "UpdateBoardStackup" => Err("KiCad answered AS_UNHANDLED: no handler available for request of type kiapi.board.commands.UpdateBoardStackup".into()),
                    other => Err(format!("unexpected {other}")),
                }
            })
        }
    }
    fn fake(handles_update: bool) -> Fake { Fake { handles_update, board: std::sync::Mutex::new(Stackup::from_file(&board(4)).unwrap().to_ipc()), sent: Default::default() } }
    fn go(f: &Fake, arg: Value) -> Result<Value, String> { tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(run(f, &json!({"type": "DOCTYPE_PCB"}), &arg, &mut false)) }

    // KiCad validates the stackup against the enabled layer set, independently of the saved descriptor.
    struct LayerBoard { count: std::sync::Mutex<usize>, stack: std::sync::Mutex<Value>, ignore: bool }
    impl LayerBoard {
        fn new() -> Self {
            Self { count: 2.into(), stack: Stackup::default_for(2, 1.6).to_ipc().into(), ignore: false }
        }
        fn set(&self, arg: Value) -> Result<Value, String> {
            tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(run(self, &json!({"type": "DOCTYPE_PCB"}), &arg, &mut false))
        }
    }
    impl Call for LayerBoard {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> super::super::Fut<'a> {
            Box::pin(async move {
                assert_eq!(msg["board"]["type"], "DOCTYPE_PCB");
                let mut n = self.count.lock().unwrap();
                let mut stack = self.stack.lock().unwrap();
                let tech = ["BL_F_SilkS", "BL_B_SilkS", "BL_User_3", "BL_F_Mask", "BL_B_Mask", "BL_F_Paste", "BL_B_Paste"];
                match ty.rsplit('.').next().unwrap() {
                    "GetBoardStackup" => { stack["copper_layer_count"] = json!(*n); Ok(json!({"stackup": *stack})) }
                    "GetBoardEnabledLayers" | "SetBoardEnabledLayers" => {
                        if ty.ends_with("SetBoardEnabledLayers") {
                            let requested = msg["copper_layer_count"].as_u64().unwrap() as usize;
                            assert!(requested > *n, "never remove populated layers through this IPC");
                            for name in tech { assert!(msg["layers"].as_array().unwrap().contains(&json!(name)), "{msg}") }
                            if !self.ignore { *n = requested }
                        }
                        let mut layers: Vec<_> = (0..*n).map(|i| super::super::layer_enum(&cu_name(i, *n))).collect();
                        layers.extend(tech.map(String::from));
                        Ok(json!({"copper_layer_count": *n, "layers": layers}))
                    }
                    "UpdateBoardStackup" => {
                        if Stackup::from_ipc(&msg)?.copper.len() != *n { return Err("Layer count mismatch. Use SetBoardEnabledLayers first".into()) }
                        *stack = msg["stackup"].clone();
                        Ok(json!({"stackup": *stack}))
                    }
                    other => panic!("unexpected {other}"),
                }
            })
        }
    }

    #[test] fn live_stackup_enables_copper_before_writing_the_physical_build() {
        let f = LayerBoard::new();
        let v = f.set(json!({"preset": "JLC04161H-7628", "finish": "ENIG"})).unwrap();
        assert_eq!(v["stackup"]["copper_layers"], 4);
        assert_eq!(v["stackup"]["layers"][3]["material"], "7628");
        assert_eq!(*f.count.lock().unwrap(), 4);
        let v = f.set(json!({"copper_layers": 8, "thickness": 2.0})).unwrap();
        assert_eq!(v["stackup"]["finish"], "ENIG");
        assert_eq!(v["stackup"]["copper_layers"], 8);
        assert_eq!(*f.count.lock().unwrap(), 8);
        assert_eq!(f.set(json!({"copper_layers": 2})).unwrap_err(), NEEDS_FILE);
        assert_eq!(*f.count.lock().unwrap(), 8);
    }
    #[test] fn live_stackup_growth_preserves_named_colors_over_numeric_previews() {
        for arg in [json!({"copper_layers":4}), json!({"preset":"JLC04161H-7628"})] {
            let f = LayerBoard::new();
            {
                let mut board = f.stack.lock().unwrap();
                board["layers"][0]["color_name"] = json!("White");
                board["layers"][2]["color_name"] = json!("Green");
                board["layers"][2]["color"] = json!({"g":1.0,"a":1.0});
                board["layers"][4]["color_name"] = json!("FR4 natural");
                board["layers"][6]["color_name"] = json!("Blue");
            }
            let answer = f.set(arg).unwrap();
            assert_eq!(answer["stackup"]["layers"][1]["color"], "Green");
            let board = f.stack.lock().unwrap();
            let rows = &board["layers"];
            for (index, name) in [(0, "White"), (2, "Green"), (4, "FR4 natural"), (10, "Blue")] {
                assert_eq!(rows[index]["color_name"], name, "{rows}");
            }
            assert!(rows[6].get("color_name").is_none(), "a new layer should not inherit the first layer's color");
        }
    }

    #[test] fn growth_keeps_rebuilt_ply_colors_and_respects_overrides() {
        let plies = json!([{"thickness":0.1}, {"thickness":0.11}]);
        for (arg, expected) in [
            (json!({"copper_layers":4, "layers":{"dielectric 1":{"sublayers":plies}}}), "Blue"),
            (json!({"preset":"JLC04161H-7628", "dielectrics":[{"sublayers":plies},{},{}]}), "Blue"),
            (json!({"copper_layers":4, "layers":{"dielectric 1":{"sublayers":[{"thickness":0.1},{"thickness":0.11,"color":"Green"}]}}}), "Green"),
        ] {
            let f = LayerBoard::new();
            {
                let mut board = f.stack.lock().unwrap();
                let row = &mut board["layers"][4];
                row["color_name"] = json!("Amber");
                let mut ply = row["dielectric"]["layer"][0].clone();
                ply["color_name"] = json!("Blue");
                row["dielectric"]["layer"].as_array_mut().unwrap().push(ply);
            }
            f.set(arg).unwrap();
            let board = f.stack.lock().unwrap();
            assert_eq!(board["layers"][4]["color_name"], "Amber");
            assert_eq!(board["layers"][4]["dielectric"]["layer"][1]["color_name"], expected);
        }
    }

    #[test] fn stackup_ipc_keeps_additional_ply_colors_independent() {
        let mut wire = Stackup::default_for(2, 1.6).to_ipc();
        let row = &mut wire["layers"][4];
        row["color_name"] = json!("FR4 natural");
        let ply = row["dielectric"]["layer"][0].clone();
        row["dielectric"]["layer"] = json!([ply, ply, ply]);
        row["dielectric"]["layer"][1]["color_name"] = json!("Amber");
        let s = Stackup::from_ipc(&wire).unwrap();
        let colors: Vec<_> = s.dielectrics[0].subs.iter().map(|s| s.color.as_deref()).collect();
        assert_eq!(colors, [Some("FR4 natural"), Some("Amber"), None]);
        assert_eq!(s.to_ipc(), wire);
    }

    #[test] fn live_stackup_refuses_unrepresentable_thickness_before_layer_growth() {
        for arg in [
            json!({"copper_layers":4, "outer_copper":0.0000001}),
            json!({"copper_layers":4, "mask":{"thickness":"0.0001um"}}),
            json!({"copper_layers":4, "layers":{"dielectric 2":{"sublayers":[{"thickness":0.1}, {"thickness":"1e-7mm"}]}}}),
            json!({"copper_layers":4, "layers":{"dielectric 2":{"sublayers":vec![json!({"thickness":10}); 215]}}}),
        ] {
            let f = LayerBoard::new();
            let result = f.set(arg.clone());
            assert_eq!(*f.count.lock().unwrap(), 2, "invalid stackup grew the live board");
            assert!(result.unwrap_err().contains("thickness"));
            assert!(validate(&arg, true).is_err());
        }
        assert_eq!(length(&json!(0.0000005), "thickness", false).unwrap(), 0.000001);
    }

    #[test] fn live_stackup_checks_inherited_material_before_enabling_layers() {
        let f = LayerBoard::new();
        f.stack.lock().unwrap()["layers"][2]["soldermask"]["epsilon_r"] = json!(0);
        let err = f.set(json!({"copper_layers":4})).unwrap_err();
        assert!(err.contains("epsilon_r"), "{err}");
        assert_eq!(*f.count.lock().unwrap(), 2);
        f.set(json!({"copper_layers":4, "mask":{"epsilon_r":3.3}})).unwrap();
        assert_eq!(*f.count.lock().unwrap(), 4);
    }

    #[test] fn live_stackup_detects_ignored_layer_change() {
        let f = LayerBoard { ignore: true, ..LayerBoard::new() };
        let err = f.set(json!({"copper_layers": 6})).unwrap_err();
        assert!(err.contains("6") && err.contains("2"), "{err}");
    }

    #[test] fn live_it_reads_writes_and_reads_back_through_kicad() {
        let f = fake(true);
        assert_eq!(go(&f, json!("get")).unwrap()["stackup"]["copper_layers"], 4);
        let out = go(&f, json!({"preset": "JLC04161H-3313", "finish": "ENIG"})).unwrap();
        assert_eq!(out["stackup"]["layers"][3], json!({"name": "dielectric 1", "type": "prepreg", "thickness": 0.0994, "material": "3313", "epsilon_r": 4.1, "loss_tangent": 0.02}));
        assert!(out.get("differs").is_none(), "{out}");
        assert_eq!(*f.sent.lock().unwrap(), ["GetBoardStackup", "GetBoardStackup", "GetBoardEnabledLayers", "UpdateBoardStackup"]);
        // nothing to change: nothing sent
        let out = go(&f, json!({"finish": "ENIG"})).unwrap();
        assert_eq!(out["changed"], json!([])); assert_eq!(f.sent.lock().unwrap().len(), 5);
        // presets need no KiCad at all
        assert_eq!(go(&f, json!("presets")).unwrap()["presets"].as_array().unwrap().len(), PRESETS.len()); assert_eq!(f.sent.lock().unwrap().len(), 5);
    }
    #[test] fn a_kicad_without_the_write_handler_says_how_to_do_it_instead() {
        let f = fake(false);
        assert!(go(&f, json!("get")).is_ok());
        let e = go(&f, json!({"finish": "ENIG"})).unwrap_err();
        assert_eq!(e, NEEDS_FILE); assert!(e.contains("call of its own") && e.contains("Nothing was changed"));
        // a wrong argument fails before KiCad is asked to change anything
        let e = go(&f, json!({"finish": "shiny"})).unwrap_err();
        assert!(e.contains("finish is one of"), "{e}");
        assert!(!live_capable(&["checks".into()])); assert!(live_capable(&["kiapi.board.commands.UpdateBoardStackup".into()]));
    }
    #[test] fn the_argument_is_checked_before_anything_is_opened() {
        assert!(validate(&json!("get"), true).is_ok()); assert!(validate(&json!("presets"), true).is_ok());
        assert!(validate(&json!({"preset": "JLC04161H-7628", "layers": {"dielectric 3": {"epsilon_r": 4.4}}}), true).is_ok());
        assert!(validate(&json!({"layers": {"dielectric 3": {"epsilon_r": 4.4}}, "finish": "ENIG"}), true).is_ok()); // the board says whether it has a dielectric 3
        assert!(validate(&json!({"dielectrics": [{"thickness": 0.1}, {"thickness": 1.2}, {"thickness": 0.1}]}), true).is_ok());
        assert!(validate(&json!({"layers": {"F.Cu": {"thickness": 0.035}}, "finish": "shiny"}), true).unwrap_err().contains("finish is one of"));
        assert!(validate(&json!({"preset": "nope"}), true).unwrap_err().contains("Presets: JLC04161H-7628"));
        assert!(validate(&json!("set"), true).unwrap_err().contains("\"get\""));
        assert!(validate(&json!("get"), false).unwrap_err().contains(".kicad_pcb"));
        assert!(!writes(&json!("get"))); assert!(!writes(&json!("presets"))); assert!(writes(&json!({"finish": "ENIG"}))); assert!(!writes(&json!(7)));
    }
    #[test] fn the_file_is_rewritten_whole_or_not_at_all() {
        let dir = crate::plat::tmp::dir("kedit-stackup");
        let p = dir.join("b.kicad_pcb"); std::fs::write(&p, board(4)).unwrap(); let path = p.to_string_lossy().to_string();
        let (out, wrote) = run_file(&path, &[&json!("get")]).unwrap();
        assert!(!wrote); assert_eq!(out[0]["stackup"]["copper_layers"], 4);
        let (out, wrote) = run_file(&path, &[&json!({"preset": "JLC04161H-7628"}), &json!({"finish": "ENIG"}), &json!("get")]).unwrap();
        assert!(wrote); assert_eq!(out.len(), 3); assert_eq!(out[2]["stackup"]["finish"], "ENIG"); assert_eq!(out[2]["stackup"]["layers"][3]["material"], "7628");
        let on_disk = Stackup::from_file(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(on_disk.to_json(), out[2]["stackup"]);
        let before = std::fs::read_to_string(&p).unwrap();
        assert!(run_file(&path, &[&json!({"finish": "ENIG"}), &json!({"finish": "shiny"})]).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
        assert!(!dir.join("b.kicad_pcb.stackup.tmp").exists());
        assert!(run_file(&dir.join("b.kicad_sch").to_string_lossy(), &[&json!("get")]).unwrap_err().contains(".kicad_pcb"));
    }
    #[test] fn the_ops_own_documentation_names_every_key_it_takes() {
        let d = doc(); let k = d["keys"].as_object().unwrap();
        for key in SET_KEYS { assert!(k.contains_key(*key), "{key}") } assert_eq!(k.len(), SET_KEYS.len());
        for ex in d["examples"].as_array().unwrap() { validate(&ex["stackup"], true).unwrap() }
    }
}
