//! Library symbols for `kicad_edit`'s schematic capture ops (docs/kicad-edit.md, "Schematic capture"): a symbol read from the
//! project's own libraries or the installed ones, its pins and body box for a unit, placed through KiCad's exact transform
//! (rotation, mirror; library y up, sheet y down), the `pins` op's table, and `localsym`, the project copy of a symbol with pin
//! types changed. Nothing here talks to KiCad.
use super::sexpr::{self, Sx};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One plan unit: 50 mil. Plans and the `pins` table speak whole units; KiCad speaks millimetres.
pub const U: f64 = 1.27;
/// The electrical types of KiCad's pins, in the order of its pin conflict table.
pub const PIN_TYPES: [&str; 12] = ["input", "output", "bidirectional", "tri_state", "passive", "free", "unspecified", "power_in", "power_out", "open_collector", "open_emitter", "no_connect"];

pub type P = (f64, f64);
/// A point as a key: millimetres to 0.1 um (every point here is rounded to 4 decimals, as KiCad stores them).
pub fn key(p: P) -> (i64, i64) { ((p.0 * 1e4).round() as i64, (p.1 * 1e4).round() as i64) }
pub fn same(a: P, b: P) -> bool { key(a) == key(b) }
pub fn r4(v: f64) -> f64 { (v * 1e4).round() / 1e4 }

pub fn num(s: &str) -> f64 { s.trim().parse().unwrap_or(0.0) }
/// The i-th argument of a form as f64 (sexpr's own `f` is f32: too coarse for a coordinate compared on a grid).
pub fn fx(x: &Sx, i: usize) -> f64 { num(x.arg(i)) }
/// `(name yes)`, `(name)` or a bare `name` atom.
pub fn yes(x: &Sx, name: &str) -> bool {
    let k = x.get(name);
    if !matches!(k, Sx::End) { return k.args().is_empty() || k.arg(0) != "no" }
    x.args().iter().any(|a| matches!(a, Sx::Atom(s) if s == name))
}

/// How a text is drawn: size (mm), bold, justification, hidden.
#[derive(Clone, Debug, PartialEq)]
pub struct Eff { pub size: f64, pub bold: bool, pub hj: &'static str, pub vj: &'static str, pub hidden: bool }
pub fn effects(x: &Sx) -> Eff {
    let e = x.get("effects"); let f = e.get("font");
    let size = if matches!(f.get("size"), Sx::End) { 1.27 } else { fx(f.get("size"), 0) };
    let j = e.get("justify"); let has = |w: &str| j.args().iter().any(|a| a.text() == w);
    Eff { size, bold: yes(f, "bold"), hj: if has("left") { "left" } else if has("right") { "right" } else { "center" },
        vj: if has("top") { "top" } else if has("bottom") { "bottom" } else { "center" }, hidden: yes(x, "hide") || yes(e, "hide") }
}

#[derive(Clone, Debug)]
pub struct LibPin { pub number: String, pub name: String, pub ty: String, pub at: P, pub inner: P, pub dir: (i32, i32), pub hidden: bool, pub unit: u32, pub style: u32 }
#[derive(Clone, Debug)]
pub struct Prop { pub name: String, pub value: String, pub at: P, pub angle: f64, pub eff: Eff }
/// A library symbol, owned: what a placement needs of it.
#[derive(Clone, Debug)]
pub struct LibSym { pub name: String, pub power: bool, pub props: Vec<Prop>, pub pins: Vec<LibPin>, pub gfx: Vec<(u32, u32, Vec<P>)>, pub extends: String, pub sub_units: Vec<u32> }
/// One unit's pins and body box (library coordinates, y up).
#[derive(Clone, Debug)]
pub struct Geom { pub pins: Vec<LibPin>, pub body: (f64, f64, f64, f64) }

fn unit_style(name: &str) -> Option<(u32, u32)> {
    let (rest, s) = name.rsplit_once('_')?; let (_, u) = rest.rsplit_once('_')?;
    if u.is_empty() || s.is_empty() || !u.bytes().all(|b| b.is_ascii_digit()) || !s.bytes().all(|b| b.is_ascii_digit()) { return None }
    Some((u.parse().ok()?, s.parse().ok()?))
}

impl LibSym {
    pub fn from_sx(s: &Sx) -> LibSym {
        let props = s.all("property").map(|p| { let at = p.get("at"); Prop { name: p.arg(0).into(), value: p.arg(1).into(), at: (fx(at, 0), fx(at, 1)), angle: fx(at, 2), eff: effects(p) } }).collect();
        let (mut pins, mut gfx, mut sub_units) = (vec![], vec![], vec![]);
        for sub in s.all("symbol") {
            let Some((u, st)) = unit_style(sub.arg(0)) else { continue };
            if u > 0 && !sub_units.contains(&u) { sub_units.push(u) }
            let mut pts = vec![];
            for g in sub.args() {
                match g.name() {
                    "pin" => {
                        let at = g.get("at"); let ln = fx(g.get("length"), 0); let (x, y) = (fx(at, 0), fx(at, 1));
                        let (dx, dy) = match (fx(at, 2).round() as i64).rem_euclid(360) { 90 => (0, 1), 180 => (-1, 0), 270 => (0, -1), _ => (1, 0) };
                        pins.push(LibPin { number: g.get("number").arg(0).into(), name: g.get("name").arg(0).into(), ty: g.arg(0).into(), at: (x, y), inner: (x + dx as f64 * ln, y + dy as f64 * ln), dir: (dx, dy), hidden: yes(g, "hide"), unit: u, style: st });
                    }
                    "rectangle" => { pts.push((fx(g.get("start"), 0), fx(g.get("start"), 1))); pts.push((fx(g.get("end"), 0), fx(g.get("end"), 1))) }
                    "polyline" | "bezier" => pts.extend(g.get("pts").all("xy").map(|p| (fx(p, 0), fx(p, 1)))),
                    "circle" => { let (c, r) = (g.get("center"), fx(g.get("radius"), 0)); pts.push((fx(c, 0) - r, fx(c, 1) - r)); pts.push((fx(c, 0) + r, fx(c, 1) + r)) }
                    "arc" => for k in ["start", "mid", "end"] { let p = g.get(k); if !matches!(p, Sx::End) { pts.push((fx(p, 0), fx(p, 1))) } },
                    _ => {}
                }
            }
            if !pts.is_empty() { gfx.push((u, st, pts)) }
        }
        sub_units.sort();
        LibSym { name: s.arg(0).into(), power: !matches!(s.get("power"), Sx::End), props, pins, gfx, extends: s.attr("extends").into(), sub_units }
    }
    /// The child's own properties over its parent's drawing and pins (`extends`).
    pub fn extended(self, parent: &LibSym) -> LibSym { LibSym { name: self.name, props: self.props, extends: String::new(), ..parent.clone() } }
    pub fn prop(&self, name: &str) -> Option<&Prop> { self.props.iter().find(|p| p.name == name) }
    /// The units a part is placed by (1 for a single-unit symbol).
    pub fn units(&self) -> Vec<u32> { if self.sub_units.is_empty() { vec![1] } else { self.sub_units.clone() } }
    pub fn geom(&self, unit: u32, style: u32) -> Geom {
        let ok = |u: u32, s: u32| (u == 0 || u == unit) && (s == 0 || s == style);
        let pins: Vec<LibPin> = self.pins.iter().filter(|p| ok(p.unit, p.style)).cloned().collect();
        let mut pts: Vec<P> = pins.iter().filter(|p| !p.hidden).map(|p| p.inner).collect();
        for (u, s, g) in &self.gfx { if ok(*u, *s) { pts.extend(g) } }
        if pts.is_empty() { pts = pins.iter().map(|p| p.at).collect() }
        if pts.is_empty() { pts.push((0.0, 0.0)) }
        let f = |sel: fn(&P) -> f64, m: fn(f64, f64) -> f64| pts.iter().map(sel).reduce(m).unwrap_or(0.0);
        Geom { pins, body: (f(|p| p.0, f64::min), f(|p| p.1, f64::min), f(|p| p.0, f64::max), f(|p| p.1, f64::max)) }
    }
    /// Two visible pins and one unit: a resistor, capacitor, LED... (their texts go beside the body).
    pub fn two_pin(&self) -> bool {
        let mut n: Vec<&str> = self.pins.iter().filter(|p| !p.hidden).map(|p| p.number.as_str()).collect(); n.sort(); n.dedup();
        n.len() == 2 && !self.sub_units.iter().any(|u| *u >= 2)
    }
}

/// A library point (y up) to a sheet offset (y down) for a placed rotation; a mirror is applied after rotation (in sheet space), matching KiCad's SCH_SYMBOL transform.
pub fn xf(p: P, rot: i64, mirror: &str) -> P {
    let (x, y) = p;
    let (a, b, c, d) = match rot.rem_euclid(360) { 90 => (0.0, -1.0, -1.0, 0.0), 180 => (-1.0, 0.0, 0.0, 1.0), 270 => (0.0, 1.0, 1.0, 0.0), _ => (1.0, 0.0, 0.0, -1.0) };
    let (mut sx, mut sy) = (a * x + b * y + 0.0, c * x + d * y + 0.0);
    if mirror == "x" { sy = -sy + 0.0 }
    if mirror == "y" { sx = -sx + 0.0 }
    (sx, sy)
}
/// The side of the body a pin leaves from once placed (`dir` points from the pin's tip into the body).
pub fn side_of(dir: (i32, i32), rot: i64, mirror: &str) -> &'static str {
    let (dx, dy) = xf((dir.0 as f64, dir.1 as f64), rot, mirror);
    match (dx.round() as i32, dy.round() as i32) { (1, 0) => "left", (-1, 0) => "right", (0, 1) => "top", (0, -1) => "bottom", _ => "?" }
}

/// Where symbol libraries are found: the project's sym-lib-table and folder first (a project library wins, as in KiCad), then the
/// installed libraries. Symbols read are kept for the life of this value.
pub struct Libs { pub project: Option<PathBuf>, pub tables: Vec<(String, PathBuf)>, pub dirs: Vec<PathBuf>, cache: RefCell<HashMap<String, Option<LibSym>>> }

impl Libs {
    /// `project`: the project folder (the schematic's); `installed`: the installed symbol folders (KiCad's `share/kicad/symbols`).
    pub fn new(project: Option<&Path>, installed: &[PathBuf]) -> Libs {
        let mut dirs: Vec<PathBuf> = vec![];
        for v in ["KICAD_SYMBOL_DIR", "KICAD10_SYMBOL_DIR", "KICAD9_SYMBOL_DIR"] { if let Ok(d) = std::env::var(v) { if !d.is_empty() { dirs.push(d.into()) } } }
        dirs.extend(installed.iter().cloned());
        dirs.retain(|d| d.is_dir());
        let tables = project.map(|p| read_table(&p.join("sym-lib-table"), p, dirs.first())).unwrap_or_default();
        Libs { project: project.map(Path::to_path_buf), tables, dirs, cache: RefCell::new(HashMap::new()) }
    }
    /// The installed folders only (for tests and `localsym`'s source).
    #[cfg(test)]
    pub fn installed_only(dirs: &[PathBuf]) -> Libs { Libs { project: None, tables: vec![], dirs: dirs.to_vec(), cache: RefCell::new(HashMap::new()) } }
    fn installed_has(&self, lib: &str) -> bool { self.dirs.iter().any(|d| d.join(format!("{lib}.kicad_sym")).is_file() || d.join(format!("{lib}.kicad_symdir")).is_dir()) }
    /// The files that may hold lib:name, in KiCad's order: the project's table, the project folder, the installed folders.
    fn candidates(&self, lib: &str, name: &str, installed: bool) -> Vec<PathBuf> {
        let mut out = vec![];
        let mut add = |base: PathBuf| { if base.is_dir() { out.push(base.join(format!("{name}.kicad_sym"))) } else { out.push(base) } };
        if !installed {
            for (n, p) in &self.tables { if n == lib { add(p.clone()) } }
            if let Some(p) = &self.project { add(p.join(format!("{lib}.kicad_sym"))) }
        }
        for d in &self.dirs { add(d.join(format!("{lib}.kicad_symdir"))); add(d.join(format!("{lib}.kicad_sym"))) }
        out.into_iter().filter(|p| p.is_file()).collect()
    }
    /// lib:name with `extends` resolved, or None.
    pub fn load(&self, lib: &str, name: &str) -> Option<LibSym> {
        let k = format!("{lib}:{name}");
        if let Some(v) = self.cache.borrow().get(&k) { return v.clone() }
        let got = self.read(lib, name, 0);
        self.cache.borrow_mut().insert(k, got.clone());
        got
    }
    fn read(&self, lib: &str, name: &str, depth: u32) -> Option<LibSym> {
        if depth > 8 { return None }
        for path in self.candidates(lib, name, false) {
            let Ok(bytes) = crate::plat::read_file(&path) else { continue };
            let Some((s, sib)) = find_in(&bytes, name) else { continue };
            if s.extends.is_empty() { return Some(s) }
            let parent = sib.or_else(|| self.read(lib, &s.extends.clone(), depth + 1))?;
            return Some(s.extended(&parent));
        }
        None
    }
    /// Names in lib close to `name` (a `pins` lookup that missed).
    pub fn near(&self, lib: &str, name: &str) -> Vec<String> {
        let mut all: Vec<String> = vec![];
        for d in &self.dirs {
            if let Ok(rd) = std::fs::read_dir(d.join(format!("{lib}.kicad_symdir"))) { all.extend(rd.flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".kicad_sym").map(str::to_string))) }
        }
        let low = name.to_lowercase();
        let mut scored: Vec<(usize, String)> = all.into_iter().map(|n| (distance(&n.to_lowercase(), &low), n)).filter(|(d, n)| *d <= n.len().max(name.len()) / 2).collect();
        scored.sort(); scored.into_iter().take(6).map(|(_, n)| n).collect()
    }
}

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() { cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1])) }
        prev = cur;
    }
    prev[b.len()]
}

/// The symbol `name` among a library file's top-level forms, and (for a child) its parent when the same file has it.
fn find_in(bytes: &[u8], name: &str) -> Option<(LibSym, Option<LibSym>)> {
    let forms = sexpr::forms(bytes)?;
    let named = |want: &str| -> Option<LibSym> {
        let head = format!("(symbol \"{}\"", want.replace('\\', "\\\\").replace('"', "\\\""));
        // (KiCad writes `(symbol "Name"` at the start of each form: only that one is parsed; anything else is read in full)
        forms.iter().find(|f| f.starts_with(head.as_bytes())).map(|f| LibSym::from_sx(&sexpr::parse(f)))
            .or_else(|| forms.iter().map(|f| sexpr::parse(f)).find(|x| x.name() == "symbol" && x.arg(0) == want).map(|x| LibSym::from_sx(&x)))
    };
    let s = named(name)?;
    let parent = if s.extends.is_empty() { None } else { named(&s.extends) };
    Some((s, parent))
}

/// A sym-lib-table's (nickname, file) pairs, `${KIPRJMOD}` as the project folder and KiCad's symbol folder variables as the installed one.
fn read_table(path: &Path, project: &Path, installed: Option<&PathBuf>) -> Vec<(String, PathBuf)> {
    let Ok(bytes) = crate::plat::read_file(path) else { return vec![] };
    let t = sexpr::parse(&bytes);
    t.all("lib").filter_map(|l| {
        let mut uri = l.attr("uri").to_string();
        while let Some(i) = uri.find("${") {
            let Some(j) = uri[i..].find('}') else { break };
            let var = uri[i + 2..i + j].to_string();
            let val = if var == "KIPRJMOD" { project.to_string_lossy().into_owned() } else if var.ends_with("SYMBOL_DIR") { installed.map(|p| p.to_string_lossy().into_owned()).or_else(|| std::env::var(&var).ok()).unwrap_or_default() } else { std::env::var(&var).unwrap_or_default() };
            uri.replace_range(i..i + j + 1, &val);
        }
        (!uri.is_empty()).then(|| (l.attr("name").to_string(), PathBuf::from(uri)))
    }).collect()
}

/// The `pins` op: each symbol's units, body box and pins (number, name, type, side, connection point) after `rot`/`mirror`, as offsets
/// from the symbol origin in plan units (x right, y down), or millimetres with `mm: true`, or sheet places with `at`.
pub fn pins_op(libs: &Libs, v: &Value) -> Result<Value, String> {
    let names: Vec<String> = match v { Value::String(s) => vec![s.clone()], Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Value::Object(o) => match o.get("symbols").or_else(|| o.get("symbol")).or_else(|| o.get("lib")) { Some(Value::String(s)) => vec![s.clone()], Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(), _ => vec![] }, _ => vec![] };
    if names.is_empty() { return Err("pins: \"Lib:Symbol\", a list of them, or {symbols: [...], rot?, mirror?, at?: [x, y], mm?, unit?}".into()) }
    let rot = v["rot"].as_i64().unwrap_or(0); let mirror = v["mirror"].as_str().unwrap_or("");
    if ![0, 90, 180, 270].contains(&rot) { return Err(format!("pins.rot is 0, 90, 180 or 270, not {rot}")) }
    if !["", "x", "y"].contains(&mirror) { return Err("pins.mirror is \"x\" or \"y\"".into()) }
    let in_mm = v["mm"].as_bool() == Some(true); let k = if in_mm { 1.0 } else { 1.0 / U };
    let at = v["at"].as_array().map(|a| (a.first().and_then(Value::as_f64).unwrap_or(0.0) / k, a.get(1).and_then(Value::as_f64).unwrap_or(0.0) / k)).unwrap_or((0.0, 0.0));
    let only = v["unit"].as_u64().map(|u| u as u32);
    let r = |x: f64| { let q = x * k; let q = (q * 1e4).round() / 1e4; json!(if q == q.trunc() && q.abs() < 1e12 { json!(q as i64) } else { json!(q) }) };
    let mut out = vec![];
    for full in &names {
        let Some((lib, name)) = full.split_once(':') else { out.push(json!({"symbol": full, "error": "give Library:Symbol"})); continue };
        let Some(s) = libs.load(lib, name) else {
            let mut e = json!({"symbol": full, "error": format!("not found in the project's libraries or the installed ones ({})", libs.dirs.iter().map(|d| d.to_string_lossy()).collect::<Vec<_>>().join(", "))});
            let near = libs.near(lib, name); if !near.is_empty() { e["did_you_mean"] = json!(near.iter().map(|n| format!("{lib}:{n}")).collect::<Vec<_>>()) }
            out.push(e); continue
        };
        let mut units = vec![];
        for u in s.units() {
            if only.is_some_and(|o| o != u) { continue }
            let g = s.geom(u, 1); let b = g.body;
            let (c0, c1) = (xf((b.0, b.1), rot, mirror), xf((b.2, b.3), rot, mirror));
            let mut pins: Vec<(&'static str, P, &LibPin)> = g.pins.iter().map(|p| (side_of(p.dir, rot, mirror), xf(p.at, rot, mirror), p)).collect();
            let order = |s: &str| ["left", "right", "top", "bottom", "?"].iter().position(|x| *x == s).unwrap_or(4);
            pins.sort_by(|a, b| order(a.0).cmp(&order(b.0)).then(a.1 .1.partial_cmp(&b.1 .1).unwrap()).then(a.1 .0.partial_cmp(&b.1 .0).unwrap()));
            let rows: Vec<Value> = pins.iter().map(|(side, p, lp)| { let mut o = json!({"number": lp.number, "name": lp.name, "type": lp.ty, "side": side, "at": [r(p.0 + at.0), r(p.1 + at.1)]}); if lp.hidden { o["hidden"] = json!(true) } o }).collect();
            units.push(json!({"unit": u, "body": {"x": [r(c0.0.min(c1.0) + at.0), r(c0.0.max(c1.0) + at.0)], "y": [r(c0.1.min(c1.1) + at.1), r(c0.1.max(c1.1) + at.1)]}, "pins": rows}));
        }
        let mut o = json!({"symbol": full, "units": units});
        if let Some(d) = s.prop("Description").filter(|p| !p.value.is_empty()) { o["description"] = json!(d.value.chars().take(120).collect::<String>()) }
        if let Some(f) = s.prop("Footprint").filter(|p| !p.value.is_empty()) { o["footprint"] = json!(f.value) }
        if s.power { o["power"] = json!(true) }
        out.push(o);
    }
    Ok(json!({"pins": out, "units": if in_mm { "mm" } else { "units of 1.27 mm (50 mil)" }, "rot": rot,
        "about": if v["at"].is_array() { "sheet places" } else { "offsets from the symbol's `at`; x right, y DOWN; a hidden pin is stacked on the visible pin of the same name" }}))
}

/// End (exclusive) of the parenthesised form starting at `text[i]`, strings respected.
fn form_end(text: &str, i: usize) -> Option<usize> {
    let b = text.as_bytes(); let (mut depth, mut j, mut instr) = (0i32, i, false);
    while j < b.len() {
        let c = b[j];
        if instr { if c == b'\\' { j += 1 } else if c == b'"' { instr = false } }
        else if c == b'"' { instr = true }
        else if c == b'(' { depth += 1 }
        else if c == b')' { depth -= 1; if depth == 0 { return Some(j + 1) } }
        j += 1;
    }
    None
}
/// The text of the top-level `(symbol "name" ...)` in a library, the file's header before its first symbol, and the file.
fn symbol_text(libs: &Libs, lib: &str, name: &str) -> Option<(String, String, PathBuf)> {
    for path in libs.candidates(lib, name, false) {
        let Ok(text) = crate::plat::read_text(&path) else { continue };
        let head = format!("(symbol \"{name}\"");
        let mut from = 0;
        while let Some(i) = text[from..].find(&head).map(|i| i + from) {
            // a top-level symbol: one level deep in the file
            let depth = { let mut d = 0i32; let mut s = false; let mut e = false; for c in text[..i].bytes() { if s { if e { e = false } else if c == b'\\' { e = true } else if c == b'"' { s = false } } else if c == b'"' { s = true } else if c == b'(' { d += 1 } else if c == b')' { d -= 1 } } d };
            if depth == 1 { let end = form_end(&text, i)?; let first = text.find("(symbol ").unwrap_or(i); return Some((text[..first].to_string(), text[i..end].to_string(), path)) }
            from = i + head.len();
        }
    }
    None
}

fn existing_text(path: &Path) -> Result<Option<String>, String> {
    match crate::plat::read_text(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("localsym: could not read {}: {e}. Nothing written.", path.display())),
    }
}

/// The `localsym` op: a symbol (installed, or of another project library) copied into the project's library `<nick>.kicad_sym` (the project folder's name unless `nick`
/// is given) with the pins' electrical types changed, and the library added to the project's sym-lib-table. For an ERC pin conflict
/// the circuit itself causes (a strap pin typed bidirectional tied to a rail). Answers what changed and the new lib id.
pub fn localsym_op(libs: &Libs, project: &Path, v: &Value) -> Result<Value, String> {
    let sym = v["symbol"].as_str().or_else(|| v["lib"].as_str()).ok_or("localsym: {symbol: \"Lib:Symbol\", pins: {\"5\": \"input\"}, nick?}")?;
    let (lib, name) = sym.split_once(':').ok_or("localsym.symbol is Library:Symbol")?;
    let folder = project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let nick: String = v["nick"].as_str().map(str::to_string).unwrap_or_else(|| folder.chars().map(|c| if c.is_ascii_alphanumeric() || "_.-".contains(c) { c } else { '_' }).collect());
    if nick.is_empty() { return Err("localsym: give nick, the project library's name".into()) }
    if nick == lib || libs.installed_has(&nick) { return Err(format!("{nick} is the name of an installed library: a project library of that name would hide it. Give another nick.")) }
    let mut changes: Vec<(String, String)> = vec![];
    match &v["pins"] {
        Value::Object(o) => for (n, t) in o { changes.push((n.clone(), t.as_str().unwrap_or("").to_string())) },
        Value::Array(a) => for c in a { let s = c.as_str().unwrap_or(""); let (n, t) = s.split_once('=').unwrap_or((s, "")); changes.push((n.trim().into(), t.trim().into())) },
        _ => {}
    }
    if changes.is_empty() { return Err("localsym: nothing to change: give pins: {\"N\": \"type\"}".into()) }
    for (n, t) in &changes { if !PIN_TYPES.contains(&t.as_str()) { return Err(format!("localsym pin {n}: the type is one of {}", PIN_TYPES.join(", "))) } }
    let (head, body, src) = symbol_text(libs, lib, name).ok_or_else(|| format!("{sym} is not in the project's libraries or the installed ones"))?;
    let mut blocks = vec![];
    let parent = { let x = sexpr::parse(body.as_bytes()); x.attr("extends").to_string() };
    if !parent.is_empty() { blocks.push(symbol_text(libs, lib, &parent).ok_or_else(|| format!("{sym} extends {parent}, which was not found"))?.1) }
    blocks.push(body);
    let mut done: Vec<(String, String, String)> = vec![];
    let retype = |text: &str, done: &mut Vec<(String, String, String)>| -> String {
        let mut out = String::new(); let mut i = 0;
        while let Some(j) = text[i..].find("(pin ").map(|j| j + i) {
            let Some(end) = form_end(text, j) else { break };
            let pin = &text[j..end];
            let ty = pin[5..].split_whitespace().next().unwrap_or("").to_string();
            let number = pin.find("(number \"").map(|k| { let s = &pin[k + 9..]; s[..s.find('"').unwrap_or(0)].to_string() }).unwrap_or_default();
            out.push_str(&text[i..j]);
            match changes.iter().find(|(n, _)| *n == number) {
                Some((_, t)) if PIN_TYPES.contains(&ty.as_str()) => { done.push((number.clone(), ty.clone(), t.clone())); out.push_str("(pin "); out.push_str(t); out.push_str(&pin[5 + ty.len()..]) }
                _ => out.push_str(pin),
            }
            i = end;
        }
        out.push_str(&text[i..]); out
    };
    let blocks: Vec<String> = blocks.iter().map(|b| retype(b, &mut done)).collect();
    let missing: Vec<&str> = changes.iter().filter(|(n, _)| !done.iter().any(|d| d.0 == *n)).map(|(n, _)| n.as_str()).collect();
    if !missing.is_empty() { return Err(format!("{sym} has no pin {} (see {{pins: \"{sym}\"}})", missing.join(", "))) }
    let path = project.join(format!("{nick}.kicad_sym"));
    let table = project.join("sym-lib-table");
    let t = existing_text(&table)?;
    let text = if let Some(mut text) = existing_text(&path)? {
        for b in &blocks {
            let nm = sexpr::parse(b.as_bytes()).arg(0).to_string();
            match text.find(&format!("(symbol \"{nm}\"")) { Some(m) => { let e = form_end(&text, m).ok_or("the project library is malformed")?; text.replace_range(m..e, b) }
                None => { let t = text.trim_end(); let t = t.strip_suffix(')').unwrap_or(t).trim_end().to_string(); text = format!("{t}\n\t{b}\n)\n") } }
        }
        text
    } else { format!("{head}{}\n)\n", blocks.join("\n\t")) };
    if sexpr::forms(text.as_bytes()).is_none() { return Err("the project library would not be one well-formed form: nothing written".into()) }
    std::fs::create_dir_all(project).map_err(|e| e.to_string())?;
    std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    let entry = format!("  (lib (name \"{nick}\")(type \"KiCad\")(uri \"${{KIPRJMOD}}/{nick}.kicad_sym\")(options \"\")(descr \"Project symbols: installed symbols with pin types set for this design\"))");
    let new_table = match t { Some(t) if t.contains(&format!("(name \"{nick}\")")) => None,
        Some(t) => { let s = t.trim_end(); Some(format!("{}\n{entry}\n)\n", s.strip_suffix(')').unwrap_or(s).trim_end())) }
        None => Some(format!("(sym_lib_table\n  (version 7)\n{entry}\n)\n")) };
    if let Some(nt) = new_table { std::fs::write(&table, nt).map_err(|e| format!("{}: {e}", table.display()))? }
    Ok(json!({"localsym": format!("{nick}:{name}"), "file": path.to_string_lossy(), "from": src.to_string_lossy(),
        "changed": done.iter().map(|(n, a, b)| json!({"pin": n, "was": a, "now": b})).collect::<Vec<_>>(),
        "next": format!("Use \"{nick}:{name}\" as the part's lib (same drawing and pins). KiCad reads the new library on its next load: send {{reload_library: \"{nick}\"}} first in the call that places it. Say in your report which pin types you changed and why.")}))
}

#[test]
fn localsym_refuses_unreadable_inputs_before_writing_either_file() {
    let d = crate::plat::tmp::dir("localsym-read");
    let project = d.join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(d.join("Base.kicad_sym"), r#"(kicad_symbol_lib (symbol "X" (pin passive line (number "1"))))"#).unwrap();
    let libs = Libs::installed_only(&[d.path().to_owned()]);
    let op = json!({"symbol":"Base:X","nick":"Local","pins":{"1":"input"}});
    for (bad, other) in [("sym-lib-table", "Local.kicad_sym"), ("Local.kicad_sym", "sym-lib-table")] {
        let file = project.join(bad);
        std::fs::write(&file, [0xff]).unwrap();
        let err = localsym_op(&libs, &project, &op).unwrap_err();
        assert!(err.contains("could not read") && err.contains(bad), "{err}");
        assert_eq!(std::fs::read(&file).unwrap(), [0xff]);
        assert!(!project.join(other).exists());
        std::fs::remove_file(file).unwrap();
    }
    localsym_op(&libs, &project, &op).unwrap();
}
