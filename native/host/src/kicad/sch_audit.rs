//! The drawing of a schematic as geometry, and what must be zero before it is done (`kicad_edit`'s `audit` and `nets` ops, and the
//! geometry half of `plan_check`): symbols with their bodies and pins placed by KiCad's transform, texts with the boxes KiCad's stroke
//! font gives them, wires, labels, block rectangles; off-grid points, overlaps (symbol/symbol, text/text, text over a body or a pin,
//! wire through a body or text), power symbols the wrong way up, parts outside their block, the frame and title block. Also KiCad's
//! own ERC report and netlist read into findings, and an expected netlist compared with the real one. Millimetres, y down.
use super::sch_sym::{effects, fx, num, same, side_of, xf, LibSym, P};
use super::sexpr::{self, Sx};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

pub(super) const GLOBAL_LABEL_FIX: &str = "Replace global labels with local labels on one sheet, buses for groups, hierarchical sheet pins and matching labels between sheets, or power symbols for rails.";
pub const GRID: f64 = 1.27;
/// Average glyph advance of KiCad's stroke font as a fraction of the text size, and a line's height.
pub const CHAR_W: f64 = 0.9;
pub const CHAR_H: f64 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct B { pub x0: f64, pub y0: f64, pub x1: f64, pub y1: f64 }
impl B {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> B { B { x0: x0.min(x1), y0: y0.min(y1), x1: x0.max(x1), y1: y0.max(y1) } }
    pub fn grow(&self, d: f64) -> B { B { x0: self.x0 - d, y0: self.y0 - d, x1: self.x1 + d, y1: self.y1 + d } }
    pub fn hits(&self, o: &B, slack: f64) -> bool { self.x0 < o.x1 - slack && o.x0 < self.x1 - slack && self.y0 < o.y1 - slack && o.y0 < self.y1 - slack }
    pub fn overlap(&self, o: &B) -> f64 { (self.x1.min(o.x1) - self.x0.max(o.x0)).max(0.0) * (self.y1.min(o.y1) - self.y0.max(o.y0)).max(0.0) }
    pub fn has(&self, p: P, tol: f64) -> bool { self.x0 - tol <= p.0 && p.0 <= self.x1 + tol && self.y0 - tol <= p.1 && p.1 <= self.y1 + tol }
    pub fn inside(&self, o: &B) -> bool { o.x0 <= self.x0 && self.x1 <= o.x1 && o.y0 <= self.y0 && self.y1 <= o.y1 }
    pub fn area(&self) -> f64 { (self.x1 - self.x0) * (self.y1 - self.y0) }
    pub fn centre(&self) -> P { ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0) }
    fn empty(&self) -> bool { self.x1 <= self.x0 || self.y1 <= self.y0 }
}
impl std::fmt::Display for B { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "[{:.2},{:.2} .. {:.2},{:.2}]", self.x0, self.y0, self.x1, self.y1) } }

#[derive(Clone, Debug)]
pub struct Pin { pub number: String, pub name: String, pub ty: String, pub at: P, pub inner: P, pub side: &'static str, pub hidden: bool, pub refd: String }
#[derive(Clone, Debug, Default)]
pub struct Sym {
    pub refd: String, pub value: String, pub lib: String, pub at: P, pub rot: i64, pub mirror: String, pub unit: u32, pub body: B, pub full: B, pub pins: Vec<Pin>, pub power: bool,
    pub props: BTreeMap<String, String>, pub on_board: bool,
    // a plan's part: its own fields, footprint, whether it is a two-pin part, one of several units, the library's text justification
    pub fields: BTreeMap<String, String>, pub fp: String, pub two_pin: bool, pub multi: bool, pub lib_hj: HashMap<String, (&'static str, i64)>,
}
impl Default for B { fn default() -> B { B { x0: 0.0, y0: 0.0, x1: 0.0, y1: 0.0 } } }
#[derive(Clone, Debug)]
pub struct Text { pub kind: &'static str, pub owner: String, pub name: String, pub text: String, pub bx: B, pub size: f64, pub at: P, pub bold: bool, pub note: bool, pub color: Option<(f64, f64, f64)> }
#[derive(Clone, Debug)]
pub struct Label { pub kind: &'static str, pub text: String, pub at: P, pub angle: i64, pub size: f64, pub bx: B, pub side: &'static str }
#[derive(Clone, Copy, Debug)]
pub struct Wire { pub a: P, pub b: P }
/// One sheet's drawing.
#[derive(Clone, Debug, Default)]
pub struct Model { pub name: String, pub page: P, pub symbols: Vec<Sym>, pub texts: Vec<Text>, pub wires: Vec<Wire>, pub labels: Vec<Label>, pub junctions: Vec<P>, pub noconn: Vec<P>, pub rects: Vec<B>, pub subsheets: Vec<String> }

#[derive(Clone, Debug, PartialEq)]
pub struct Finding { pub kind: String, pub ty: String, pub message: String, pub at: Option<P>, pub fix: String, pub advice: bool }
impl Finding {
    pub fn new(kind: &str, message: String, at: Option<P>, fix: &str) -> Finding { Finding { kind: kind.into(), ty: String::new(), message, at, fix: fix.into(), advice: false } }
    pub fn advice(kind: &str, message: String, at: Option<P>, fix: &str) -> Finding { Finding { advice: true, ..Finding::new(kind, message, at, fix) } }
    /// `kind`, or `kind:type` for KiCad's own ERC items.
    pub fn label(&self) -> String { if self.ty.is_empty() { self.kind.clone() } else { format!("{}:{}", self.kind, self.ty) } }
}

pub fn pt(p: P) -> String { format!("({:.2}, {:.2})", p.0, p.1) }

/// The box of a text drawn at its anchor; angle 0 or 90 (a vertical text reads upward).
pub fn text_box(text: &str, x: f64, y: f64, size: f64, angle: i64, hj: &str, vj: &str, bold: bool) -> B {
    let lines: Vec<&str> = text.split('\n').collect();
    let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f64 * size * CHAR_W * if bold { 1.08 } else { 1.0 };
    let h = lines.len() as f64 * size * CHAR_H;
    if angle.rem_euclid(180) == 0 {
        let x0 = match hj { "left" => x, "right" => x - w, _ => x - w / 2.0 }; let y0 = match vj { "top" => y, "bottom" => y - h, _ => y - h / 2.0 };
        return B::new(x0, y0, x0 + w, y0 + h)
    }
    let y1 = match hj { "left" => y, "right" => y + w, _ => y + w / 2.0 }; let x0 = match vj { "top" => x, "bottom" => x - h, _ => x - h / 2.0 };
    B::new(x0, y1 - w, x0 + h, y1)
}

/// Ground and negative rails: their symbols point down.
pub fn power_down(net: &str) -> bool {
    let u = net.to_ascii_uppercase();
    ["GND", "VSS", "VEE", "AGND", "DGND", "PGND", "GNDA", "GNDD", "GNDPWR", "GNDREF", "EARTH"].iter().any(|p| u.starts_with(p)) || (net.starts_with('-') && net[1..].starts_with(|c: char| c.is_ascii_digit()))
}

pub fn on_grid(v: f64) -> bool { let q = v / GRID; (q - q.round()).abs() < 1e-3 }

/// Length of the segment a-b inside a box (Liang-Barsky).
pub fn seg_box_len(a: P, b: P, bx: &B) -> f64 {
    let (mut t0, mut t1) = (0.0f64, 1.0f64); let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    for (p, q) in [(-dx, a.0 - bx.x0), (dx, bx.x1 - a.0), (-dy, a.1 - bx.y0), (dy, bx.y1 - a.1)] {
        if p.abs() < 1e-12 { if q < 0.0 { return 0.0 } } else { let t = q / p; if p < 0.0 { t0 = t0.max(t) } else { t1 = t1.min(t) } }
    }
    if t1 > t0 { (t1 - t0) * dx.hypot(dy) } else { 0.0 }
}
/// p strictly inside the axis-aligned segment a-b.
pub fn on_segment(p: P, a: P, b: P) -> bool {
    if same(p, a) || same(p, b) { return false }
    if (a.0 - b.0).abs() < 1e-6 { return (p.0 - a.0).abs() < 1e-6 && a.1.min(b.1) + 1e-6 < p.1 && p.1 < a.1.max(b.1) - 1e-6 }
    if (a.1 - b.1).abs() < 1e-6 { return (p.1 - a.1).abs() < 1e-6 && a.0.min(b.0) + 1e-6 < p.0 && p.0 < a.0.max(b.0) - 1e-6 }
    false
}
fn dist(a: P, b: P) -> f64 { (a.0 - b.0).hypot(a.1 - b.1) }

/// The page of a `(paper ...)` form in mm (landscape unless it says portrait).
pub fn paper_mm(p: &Sx) -> P {
    let sizes: &[(&str, P)] = &[("A5", (210.0, 148.0)), ("A4", (297.0, 210.0)), ("A3", (420.0, 297.0)), ("A2", (594.0, 420.0)), ("A1", (841.0, 594.0)), ("A0", (1189.0, 841.0)), ("A", (279.4, 215.9)), ("B", (431.8, 279.4)), ("C", (558.8, 431.8)), ("D", (863.6, 558.8)), ("USLetter", (279.4, 215.9)), ("USLegal", (355.6, 215.9)), ("USLedger", (431.8, 279.4))];
    if p.arg(0) == "User" { return (fx(p, 1), fx(p, 2)) }
    match sizes.iter().find(|(n, _)| *n == p.arg(0)) { Some((_, (w, h))) => if p.args().iter().any(|a| a.text() == "portrait") { (*h, *w) } else { (*w, *h) }, None => (297.0, 210.0) }
}

/// A placed symbol's body, full box (body and visible pin tips) and pins, from its library geometry.
pub fn place(ls: Option<&LibSym>, at: P, rot: i64, mirror: &str, unit: u32, style: u32, refd: &str) -> (B, B, Vec<Pin>) {
    let Some(ls) = ls else { let b = B::new(at.0 - 1.0, at.1 - 1.0, at.0 + 1.0, at.1 + 1.0); return (b, b, vec![]) };
    let g = ls.geom(unit, style); let b = g.body;
    let (c0, c1) = (xf((b.0, b.1), rot, mirror), xf((b.2, b.3), rot, mirror));
    let body = B::new(at.0 + c0.0, at.1 + c0.1, at.0 + c1.0, at.1 + c1.1);
    let mut full = body; let mut pins = vec![];
    for p in &g.pins {
        let (o, i) = (xf(p.at, rot, mirror), xf(p.inner, rot, mirror));
        let tip = (super::sch_sym::r4(at.0 + o.0), super::sch_sym::r4(at.1 + o.1));
        pins.push(Pin { number: p.number.clone(), name: p.name.clone(), ty: p.ty.clone(), at: tip, inner: (super::sch_sym::r4(at.0 + i.0), super::sch_sym::r4(at.1 + i.1)), side: side_of(p.dir, rot, mirror), hidden: p.hidden, refd: refd.into() });
        if !p.hidden { full = B::new(full.x0.min(tip.0), full.y0.min(tip.1), full.x1.max(tip.0), full.y1.max(tip.1)) }
    }
    (body, full, pins)
}

/// One saved sheet as geometry.
pub fn sheet(path: &str, text: &[u8]) -> Model {
    let mut m = Model { name: path.rsplit(['/', '\\']).next().unwrap_or(path).to_string(), page: (297.0, 210.0), ..Default::default() };
    let Some(forms) = sexpr::forms(text) else { return m };
    let forms: Vec<Sx> = forms.iter().map(|f| sexpr::parse(f)).collect();
    let mut libs: HashMap<String, LibSym> = HashMap::new();
    for f in &forms {
        match f.name() {
            "paper" => m.page = paper_mm(f),
            "lib_symbols" => for s in f.all("symbol") { libs.insert(s.arg(0).to_string(), LibSym::from_sx(s)); },
            _ => {}
        }
    }
    // a child symbol embedded with its parent: the parent's drawing
    let keys: Vec<String> = libs.keys().cloned().collect();
    for k in keys { let e = libs[&k].extends.clone(); if !e.is_empty() { if let Some(p) = libs.get(&e).cloned() { let c = libs.remove(&k).unwrap(); libs.insert(k, c.extended(&p)); } } }
    let dir = std::path::Path::new(path).parent().map(|p| p.to_path_buf()).unwrap_or_default();
    for f in &forms {
        match f.name() {
            "symbol" => {
                let lib_id = f.attr("lib_id").to_string(); let lib_name = if f.attr("lib_name").is_empty() { lib_id.clone() } else { f.attr("lib_name").to_string() };
                let at = f.get("at"); let (x, y, rot) = (fx(at, 0), fx(at, 1), fx(at, 2).round() as i64);
                let mirror = f.attr("mirror").to_string();
                let unit = if f.attr("unit").is_empty() { 1 } else { num(f.attr("unit")) as u32 };
                let style = if f.attr("body_style").is_empty() { 1 } else { num(f.attr("body_style")) as u32 };
                let ls = libs.get(&lib_name).or_else(|| libs.get(&lib_id));
                let props: Vec<&Sx> = f.all("property").collect();
                let prop = |n: &str| props.iter().find(|p| p.arg(0) == n).map(|p| p.arg(1).to_string());
                let refd = prop("Reference").unwrap_or_else(|| "?".into());
                let (body, full, pins) = place(ls, (x, y), rot, &mirror, unit, style, &refd);
                let power = ls.is_some_and(|l| l.power) || refd.starts_with('#');
                let on_board = f.attr("on_board") != "no";
                for p in &props {
                    let e = effects(p); let txt = p.arg(1);
                    if e.hidden || txt.is_empty() { continue }
                    let pat = p.get("at"); if matches!(pat, Sx::End) { continue }
                    let stored = fx(pat, 2).round() as i64;
                    let (ang0, ang) = field_angle(stored, rot);
                    let hj = field_hj(e.hj, stored, ang0, ang, rot, &mirror);
                    let vj = field_vj(e.vj, stored, ang0, ang, rot, &mirror);
                    m.texts.push(Text { kind: "field", owner: refd.clone(), name: p.arg(0).into(), text: txt.into(), bx: text_box(txt, fx(pat, 0), fx(pat, 1), e.size, ang, hj, vj, e.bold), size: e.size, at: (fx(pat, 0), fx(pat, 1)), bold: e.bold, note: false, color: None });
                }
                m.symbols.push(Sym { value: prop("Value").unwrap_or_default(), refd, lib: lib_id, at: (x, y), rot, mirror, unit, body, full, pins, power, props: props.iter().map(|p| (p.arg(0).to_string(), p.arg(1).to_string())).collect(), on_board, ..Default::default() });
            }
            "wire" | "bus" => { let pts: Vec<P> = f.get("pts").all("xy").map(|p| (fx(p, 0), fx(p, 1))).collect(); for w in pts.windows(2) { m.wires.push(Wire { a: w[0], b: w[1] }) } }
            "label" | "global_label" | "hierarchical_label" => {
                let at = f.get("at"); let (x, y, ang) = (fx(at, 0), fx(at, 1), fx(at, 2).round() as i64);
                let e = effects(f); let kind = match f.name() { "label" => "label", "global_label" => "global_label", _ => "hierarchical_label" };
                let (bx, side) = label_box(kind, f.arg(0), (x, y), ang, e.size);
                m.labels.push(Label { kind, text: f.arg(0).into(), at: (x, y), angle: ang, size: e.size, bx, side });
            }
            "junction" => m.junctions.push((fx(f.get("at"), 0), fx(f.get("at"), 1))),
            "no_connect" => m.noconn.push((fx(f.get("at"), 0), fx(f.get("at"), 1))),
            "rectangle" => m.rects.push(B::new(fx(f.get("start"), 0), fx(f.get("start"), 1), fx(f.get("end"), 0), fx(f.get("end"), 1))),
            "polyline" => { let pts: Vec<P> = f.get("pts").all("xy").map(|p| (fx(p, 0), fx(p, 1))).collect();
                if pts.len() >= 4 && dist(pts[0], pts[pts.len() - 1]) < 0.05 { m.rects.push(B::new(pts.iter().map(|p| p.0).fold(f64::MAX, f64::min), pts.iter().map(|p| p.1).fold(f64::MAX, f64::min), pts.iter().map(|p| p.0).fold(f64::MIN, f64::max), pts.iter().map(|p| p.1).fold(f64::MIN, f64::max))) } }
            "text" => { let e = effects(f); if e.hidden { continue } let at = f.get("at");
                m.texts.push(Text { kind: "text", owner: String::new(), name: String::new(), text: f.arg(0).into(), bx: text_box(f.arg(0), fx(at, 0), fx(at, 1), e.size, fx(at, 2).round() as i64, e.hj, e.vj, e.bold), size: e.size, at: (fx(at, 0), fx(at, 1)), bold: e.bold, note: false, color: None }) }
            "text_box" => { let e = effects(f); let (at, sz) = (f.get("at"), f.get("size"));
                let (a, b) = if !matches!(at, Sx::End) && !matches!(sz, Sx::End) { ((fx(at, 0), fx(at, 1)), (fx(at, 0) + fx(sz, 0), fx(at, 1) + fx(sz, 1))) } else { ((fx(f.get("start"), 0), fx(f.get("start"), 1)), (fx(f.get("end"), 0), fx(f.get("end"), 1))) };
                m.texts.push(Text { kind: "text", owner: String::new(), name: String::new(), text: f.arg(0).into(), bx: B::new(a.0, a.1, b.0, b.1), size: e.size, at: a, bold: e.bold, note: false, color: None }) }
            "sheet" => for p in f.all("property") { if p.arg(0) == "Sheetfile" || p.arg(0) == "Sheet file" { m.subsheets.push(dir.join(p.arg(1)).to_string_lossy().into_owned()) } },
            _ => {}
        }
    }
    m
}
/// A field's stored angle and the angle it is drawn at through its symbol's transform (at 90/270 horizontal and vertical swap).
fn field_angle(stored: i64, rot: i64) -> (i64, i64) { let s = stored.rem_euclid(180); (s, if rot.rem_euclid(180) == 90 { (s + 90).rem_euclid(180) } else { s }) }
/// Whether the rotation (including a 180/270 stored field angle) flips the field's text alignment before sheet-space mirroring.
fn field_rot_flip(stored_raw: i64, stored180: i64, rot: i64) -> bool {
    let r = rot.rem_euclid(360);
    let s360 = stored_raw.rem_euclid(360);
    (r == 180 || (r == 90 && stored180 == 90) || (r == 270 && stored180 == 0)) ^ (s360 >= 180)
}
/// Its horizontal justification as drawn: rotated, then mirrored in sheet space.
fn field_hj(hj: &'static str, stored_raw: i64, stored: i64, ang: i64, rot: i64, mirror: &str) -> &'static str {
    let mut flip = field_rot_flip(stored_raw, stored, rot);
    if mirror == "y" && ang.rem_euclid(180) == 0 { flip = !flip }
    if mirror == "x" && ang.rem_euclid(180) == 90 { flip = !flip }
    if flip { match hj { "left" => "right", "right" => "left", o => o } } else { hj }
}
/// Its vertical justification as drawn: rotated, then mirrored in sheet space.
fn field_vj(vj: &'static str, stored_raw: i64, stored: i64, ang: i64, rot: i64, mirror: &str) -> &'static str {
    let mut flip = field_rot_flip(stored_raw, stored, rot);
    if mirror == "x" && ang.rem_euclid(180) == 0 { flip = !flip }
    if mirror == "y" && ang.rem_euclid(180) == 90 { flip = !flip }
    if flip { match vj { "top" => "bottom", "bottom" => "top", o => o } } else { vj }
}
/// A label's text box from its anchor and angle (0 runs right, 180 left, 90 up, 270 down), and that direction's name.
pub fn label_box(kind: &str, text: &str, at: P, ang: i64, size: f64) -> (B, &'static str) {
    let (x, y) = at; let w = text.chars().count() as f64 * size * CHAR_W; let h = size * CHAR_H;
    let side = match ang.rem_euclid(360) { 180 => "left", 90 => "top", 270 => "bottom", _ => "right" };
    let bx = if kind == "label" { match side { "right" => B::new(x, y - h, x + w, y), "left" => B::new(x - w, y - h, x, y), "top" => B::new(x - h, y - w, x, y), _ => B::new(x - h, y, x, y + w) } }
        else { let (hh, pad) = (size * 0.9, size * 1.6); match side { "right" => B::new(x, y - hh, x + w + pad, y + hh), "left" => B::new(x - w - pad, y - hh, x, y + hh), "top" => B::new(x - hh, y - w - pad, x + hh, y), _ => B::new(x - hh, y, x + hh, y + w + pad) } };
    (bx, side)
}

/// The root sheet and every sheet below it, each once.
pub fn all_sheets(root: &str) -> Vec<Model> {
    let mut seen: Vec<String> = vec![]; let mut todo = vec![root.to_string()]; let mut out = vec![];
    while !todo.is_empty() {
        let p = todo.remove(0);
        if seen.contains(&p) { continue }
        let Ok(b) = crate::plat::read_file(&p) else { continue };
        seen.push(p.clone()); let s = sheet(&p, &b); todo.extend(s.subsheets.iter().cloned()); out.push(s);
    }
    out
}

/// What a text or label is called in a finding, and its kind.
struct Item<'a> { bx: B, name: String, at: P, kind: &'static str, owner: &'a str, text: &'a str }
fn items(m: &Model) -> Vec<Item<'_>> {
    m.texts.iter().map(|t| Item { bx: t.bx, name: if t.kind == "field" { format!("{} {} \"{}\"", t.owner, t.name, t.text.chars().take(20).collect::<String>()) } else { format!("text \"{}\"", t.text.chars().take(20).collect::<String>()) }, at: t.at, kind: if t.kind == "field" { "field" } else { "text" }, owner: &t.owner, text: &t.text })
        .chain(m.labels.iter().map(|l| Item { bx: l.bx, name: format!("label {}", l.text), at: l.at, kind: l.kind, owner: "", text: &l.text })).collect()
}
fn who(s: &Sym) -> &str { if s.power { &s.value } else { &s.refd } }

/// Everything wrong with one sheet's geometry: grid, wires, overlaps, power symbols, blocks, page bounds, hygiene.
pub fn audit(m: &Model, out: &mut Vec<Finding>) {
    let mut add = |k: &str, msg: String, at: Option<P>, fix: &str| out.push(Finding::new(k, msg, at, fix));
    let parts: Vec<&Sym> = m.symbols.iter().filter(|x| !x.power).collect();
    // the grid
    for x in &m.symbols {
        if let Some(p) = x.pins.iter().find(|p| !(on_grid(p.at.0) && on_grid(p.at.1))) {
            add("off_grid", format!("{} pin {} at {} is off the 1.27 mm grid (symbol at {})", x.refd, p.number, pt(p.at), pt(x.at)), Some(p.at), "move the symbol so its origin is a multiple of 1.27 (use multiples of 2.54)");
        }
    }
    for w in &m.wires { for e in [w.a, w.b] { if !(on_grid(e.0) && on_grid(e.1)) { add("off_grid", format!("wire end {} is off the 1.27 mm grid", pt(e)), Some(e), "delete the wire and redraw between on-grid points") } } }
    for l in &m.labels { if !(on_grid(l.at.0) && on_grid(l.at.1)) { add("off_grid", format!("label {} at {} is off the 1.27 mm grid", l.text, pt(l.at)), Some(l.at), "") } }
    for j in m.junctions.iter().chain(&m.noconn) { if !(on_grid(j.0) && on_grid(j.1)) { add("off_grid", format!("junction/no-connect at {} is off the 1.27 mm grid", pt(*j)), Some(*j), "") } }
    // wires
    let horiz = |w: &Wire| (w.a.1 - w.b.1).abs() < 1e-3; let vert = |w: &Wire| (w.a.0 - w.b.0).abs() < 1e-3;
    for w in &m.wires { if !horiz(w) && !vert(w) { add("diagonal_wire", format!("wire {} -> {} is not horizontal or vertical", pt(w.a), pt(w.b)), Some(w.a), "redraw it as two square segments") } }
    let segs: Vec<&Wire> = m.wires.iter().filter(|w| horiz(w) || vert(w)).collect();
    for (i, a) in segs.iter().enumerate() {
        for b in &segs[i + 1..] {
            let (ah, bh) = (horiz(a), horiz(b)); if ah != bh { continue }
            let c = |p: P, k: usize| if k == 0 { p.0 } else { p.1 };
            let k = if ah { 1 } else { 0 };
            if (c(a.a, k) - c(b.a, k)).abs() > 1e-3 { continue }
            let o = 1 - k;
            let lo = c(a.a, o).min(c(a.b, o)).max(c(b.a, o).min(c(b.b, o))); let hi = c(a.a, o).max(c(a.b, o)).min(c(b.a, o).max(c(b.b, o)));
            if hi - lo > 0.1 { add("wire_overlap", format!("wires {} -> {} and {} -> {} lie on top of each other", pt(a.a), pt(a.b), pt(b.a), pt(b.b)), Some(a.a), "draw each stretch of wire once: start the second wire where the first one ends or branches") }
        }
    }
    // symbols over symbols
    for (i, a) in m.symbols.iter().enumerate() {
        for b in &m.symbols[i + 1..] {
            if a.refd == b.refd && a.unit != b.unit && !a.body.hits(&b.body, 0.05) { continue }
            if a.power && b.power {
                if same(a.at, b.at) { continue }
                if a.body.grow(0.2).hits(&b.body.grow(0.2), 0.0) && a.value != b.value { add("symbol_overlap", format!("power symbols {} at {} and {} at {} overlap", a.value, pt(a.at), b.value, pt(b.at)), Some(a.at), "") }
                continue
            }
            if a.power || b.power {
                if a.body.hits(&b.body, 0.3) { add("symbol_overlap", format!("{} and {} overlap near {}", who(a), who(b), pt(b.at)), Some(b.at), "give the power symbol a longer stub or move it clear of the part") }
                continue
            }
            if a.full.hits(&b.full, 0.05) && (a.body.hits(&b.full, 0.05) || b.body.hits(&a.full, 0.05)) {
                add("symbol_overlap", format!("{} at {} overlaps {} at {}", a.refd, pt(a.at), b.refd, pt(b.at)), Some(b.at), "move one of them ({pins: ...} gives body boxes)");
            }
        }
    }
    // wires through bodies and text
    for w in &m.wires {
        for x in m.symbols.iter().filter(|x| !x.power) {
            let inner = x.body.grow(-0.3); if inner.empty() { continue }
            if seg_box_len(w.a, w.b, &inner) > 0.6 { add("wire_through_symbol", format!("wire {} -> {} runs through the body of {}", pt(w.a), pt(w.b), x.refd), Some(x.at), "route around the part or move the part") }
        }
        for t in &m.texts {
            let inner = t.bx.grow(-0.25); if inner.empty() { continue }
            if seg_box_len(w.a, w.b, &inner) > 0.8 {
                let n = if t.kind == "field" { format!("{} {} \"{}\"", t.owner, t.name, t.text.chars().take(24).collect::<String>()) } else { format!("text \"{}\"", t.text.chars().take(24).collect::<String>()) };
                add("wire_over_text", format!("wire {} -> {} runs through {} at {}", pt(w.a), pt(w.b), n, pt(t.at)), Some(t.at), "move the text (set the field's position) or reroute the wire");
            }
        }
        for l in &m.labels {
            if dist(l.at, w.a) < 0.01 || dist(l.at, w.b) < 0.01 { continue }
            let inner = l.bx.grow(-0.3); if inner.empty() { continue }
            let own = (horiz(w) && (w.a.1 - l.at.1).abs() < 1e-3 && l.angle.rem_euclid(180) == 0) || (vert(w) && (w.a.0 - l.at.0).abs() < 1e-3 && l.angle.rem_euclid(180) == 90);
            if own && l.kind == "label" { continue } // a local label sits on its own wire
            if seg_box_len(w.a, w.b, &inner) > 0.8 { add("wire_over_text", format!("wire {} -> {} runs through label {} at {}", pt(w.a), pt(w.b), l.text, pt(l.at)), Some(l.at), "move the label to the free end of a stub") }
        }
    }
    let its = items(m);
    // text over text
    for (i, a) in its.iter().enumerate() {
        for b in &its[i + 1..] {
            if a.bx.grow(-0.15).hits(&b.bx.grow(-0.15), 0.0) && a.bx.overlap(&b.bx) > 0.25 {
                if a.kind.ends_with("label") && a.kind == b.kind && a.text == b.text && dist(a.at, b.at) < 0.01 { continue }
                add("text_overlap", format!("{} at {} overlaps {} at {}", a.name, pt(a.at), b.name, pt(b.at)), Some(b.at), "move one of the texts or parts");
            }
        }
    }
    // text over bodies
    for t in &its {
        for x in &m.symbols {
            if t.owner == x.refd && t.kind == "field" && x.power { continue }
            let inner = x.body.grow(-0.2); if inner.empty() { continue }
            if t.bx.grow(-0.2).hits(&inner, 0.0) && t.bx.overlap(&inner) > 0.4 {
                if t.owner == x.refd && t.kind == "field" && (x.body.area() > 60.0 || t.bx.overlap(&inner) < 0.35 * t.bx.area()) { continue } // a value inside its own IC's box is normal
                add("text_over_symbol", format!("{} at {} lies over {} at {}", t.name, pt(t.at), who(x), pt(x.at)), Some(t.at), "move the text or the part");
            }
        }
    }
    // text over a pin of another part
    for t in &its {
        'sym: for x in &m.symbols {
            if x.power || (t.owner == x.refd && t.kind == "field") { continue }
            for q in &x.pins {
                if q.hidden || dist(q.at, q.inner) < 0.5 { continue }
                if dist(q.at, t.at) < 0.01 && t.kind != "field" && t.kind != "text" { continue } // a label anchored on the pin tip
                if seg_box_len(q.at, q.inner, &t.bx.grow(-0.15)) > 0.7 { add("text_over_pin", format!("{} at {} lies over pin {} of {}", t.name, pt(t.at), q.number, x.refd), Some(t.at), "move the text, or what carries it (a flag or power symbol needs about 4 units of clear space on its text side)"); break 'sym }
            }
        }
    }
    // power symbols upright
    for x in m.symbols.iter().filter(|x| x.power && x.value != "PWR_FLAG" && !x.lib.ends_with(":PWR_FLAG")) {
        if x.rot != 0 || x.mirror == "x" {
            let down = power_down(&x.value);
            add("power_orientation", format!("{} at {} is rotated {}{}: {} (rot 0)", x.value, pt(x.at), x.rot, if x.mirror.is_empty() { "" } else { " mirrored" }, if down { "ground and negative rails point DOWN" } else { "positive rails point UP" }), Some(x.at), "set rot 0 and reach it with a wire stub");
        }
    }
    // blocks
    let big: Vec<&B> = m.rects.iter().filter(|r| r.area() > 150.0).collect();
    if parts.len() >= 4 {
        if big.is_empty() { add("no_blocks", format!("{} parts and no block rectangle: draw one rectangle per functional block with a bold title inside", parts.len()), None, "") }
        else {
            for x in &parts { if !big.iter().any(|r| r.has(x.at, 0.0)) { add("outside_block", format!("{} at {} is inside no block rectangle", x.refd, pt(x.at)), Some(x.at), "move it into its block or grow the block") } }
            for r in &big {
                let titled = m.texts.iter().any(|t| t.kind == "text" && r.has(t.at, 1.0) && t.at.1 < r.y0 + 8f64.max(0.25 * (r.y1 - r.y0)) && t.size >= 1.7);
                if !titled { add("untitled_block", format!("block rectangle {r} has no title text (size >= 2 mm, bold) near its top-left corner"), Some((r.x0, r.y0)), "") }
            }
            for (i, a) in big.iter().enumerate() { for b in &big[i + 1..] { if a.hits(b, 0.1) && !a.inside(b) && !b.inside(a) { add("block_overlap", format!("block rectangles {a} and {b} overlap"), Some((a.x0.max(b.x0), a.y0.max(b.y0))), "") } } }
            for x in m.symbols.iter().filter(|x| !x.power) {
                if let Some(r) = big.iter().find(|r| x.body.hits(r, 0.0) && !x.body.inside(&r.grow(0.01))) { add("block_edge", format!("{} at {} straddles the edge of block {r}", x.refd, pt(x.at)), Some(x.at), "move it fully inside or grow the block") }
            }
            for t in its.iter().filter(|t| t.kind != "text") {
                if let Some(r) = big.iter().find(|r| t.bx.hits(r, 0.2) && !t.bx.inside(&r.grow(0.3))) { add("block_edge", format!("{} at {} crosses the edge of block {r}", t.name, pt(t.at)), Some(t.at), "shorten the stub, move the text, or grow the block") }
            }
            for w in &m.wires {
                if let Some(r) = big.iter().find(|r| r.has(w.a, 0.0) != r.has(w.b, 0.0)) { add("block_edge", format!("wire {} -> {} crosses the edge of block {r}", pt(w.a), pt(w.b)), Some(w.a), "connect blocks with local labels, buses or power symbols across block borders") }
            }
        }
    }
    // the page: inside the frame, clear of the title block
    let (w_, h_) = m.page; let page = B::new(12.0, 12.0, w_ - 12.0, h_ - 12.0);
    for x in &m.symbols { if !x.full.inside(&page) { add("out_of_bounds", format!("{} at {} is outside the drawing area ({:.0} x {:.0} mm sheet, 12 mm margin)", who(x), pt(x.at), w_, h_), Some(x.at), "") } }
    for r in &m.rects { if !r.inside(&B::new(12.4, 12.4, w_ - 12.4, h_ - 12.4)) { add("out_of_bounds", format!("block rectangle {r} touches or crosses the sheet frame (its inner line is 12 mm from the paper edge)"), Some((r.x0, r.y0)), "keep block rectangles at least 12.7 mm inside the paper edge") } }
    let tb = B::new(w_ - 120.0, h_ - 45.0, w_ - 10.0, h_ - 10.0);
    for x in &m.symbols { if x.full.hits(&tb, 0.0) { add("out_of_bounds", format!("{} at {} lies over the title block (bottom right {tb})", who(x), pt(x.at)), Some(x.at), "") } }
    for r in &big { if r.hits(&tb, 0.5) { add("out_of_bounds", format!("block rectangle {r} lies over the title block (bottom right {tb})"), Some((r.x0, r.y0)), "") } }
    // hygiene
    for l in &m.labels {
        if l.kind == "global_label" { add("global_label", format!("global label {} at {}", l.text, pt(l.at)), Some(l.at), GLOBAL_LABEL_FIX) }
        if (l.size - 1.27).abs() > 0.01 { add("label_size", format!("label {} at {} has text size {} (use 1.27)", l.text, pt(l.at), l.size), Some(l.at), "") }
    }
    for x in &parts {
        if x.on_board && x.props.get("Footprint").map_or(true, |f| f.is_empty()) && !x.lib.starts_with("power:") { add("no_footprint", format!("{} ({}) has no Footprint", x.refd, x.value), Some(x.at), "{set: [ref], footprint: \"Lib:Name\"}") }
        if x.refd.ends_with('?') { add("unannotated", format!("{} at {} has reference {}", x.lib, pt(x.at), x.refd), Some(x.at), "") }
    }
    let mut seen: HashMap<(String, u32), P> = HashMap::new();
    for x in &parts {
        let k = (x.refd.clone(), x.unit);
        if let Some(p) = seen.get(&k) { add("duplicate_ref", format!("{} is placed twice: {} and {}", x.refd, pt(*p), pt(x.at)), Some(x.at), "") }
        seen.insert(k, x.at);
    }
}

/// What to do about each of KiCad's ERC items.
pub fn erc_fix(ty: &str) -> &'static str {
    match ty {
        "power_pin_not_driven" => "put one power:PWR_FLAG on this net at its source (connector, regulator output)",
        "pin_not_connected" => "wire the pin, or add {no_connect: at} if it is unused by design",
        "pin_not_driven" => "an input has no driver: check the net, or add a PWR_FLAG if it is a rail",
        "label_dangling" => "the label touches no wire or pin: put its anchor exactly on a wire end or pin",
        "wire_dangling" | "unconnected_wire_endpoint" => "a wire end touches nothing: delete it or finish it",
        "endpoint_off_grid" => "the item is off the 1.27 mm grid: move the symbol to a multiple of 1.27 and redraw its wires",
        "lib_symbol_mismatch" => "the placed symbol differs from its library: delete it and add it again from the library",
        "lib_symbol_issues" => "the symbol library is not found: use a symbol from the installed libraries or the project's",
        "footprint_link_issues" => "the Footprint does not exist: pick a real Lib:Name footprint",
        "multiple_net_names" => "two different labels/power symbols are on one net: remove one or separate the nets",
        "pin_to_pin" => "two pin types KiCad does not allow on one net: check the net against the circuit; if it is right, copy the symbol with the pin typed for this use ({localsym: ...})",
        "similar_labels" => "labels differ only in case: make them identical",
        "single_global_label" | "global_label_dangling" => GLOBAL_LABEL_FIX,
        "isolated_pin_label" => "a label is attached to one pin only: the other end is missing",
        "no_connect_connected" => "a no-connect marker sits on a connected pin: remove it",
        "no_connect_dangling" => "a no-connect marker touches no pin: delete it",
        "unannotated" => "give the symbol a reference number",
        "duplicate_reference" => "two symbols share a reference",
        _ => "",
    }
}

/// KiCad's ERC report (kicad-cli's JSON) as findings, excluded items left out.
pub fn erc_findings(report: &Value) -> Vec<Finding> {
    let mut out = vec![];
    for sh in report["sheets"].as_array().into_iter().flatten() {
        for v in sh["violations"].as_array().into_iter().flatten() {
            if v["excluded"].as_bool() == Some(true) { continue }
            let items = v["items"].as_array().cloned().unwrap_or_default();
            let at = items.first().and_then(|i| Some((i["pos"]["x"].as_f64()?, i["pos"]["y"].as_f64()?)));
            let ty = v["type"].as_str().unwrap_or("").to_string();
            out.push(Finding { kind: format!("erc_{}", v["severity"].as_str().unwrap_or("error")), message: format!("{ty}: {} [{}]", v["description"].as_str().unwrap_or(""), items.iter().map(|i| i["description"].as_str().unwrap_or("")).collect::<Vec<_>>().join("; ")),
                at, fix: erc_fix(&ty).into(), advice: false, ty });
        }
    }
    out
}

/// Findings as the answer gives them: hard ones first by kind, then advice; counts by kind; positions through `place`.
pub fn report(findings: &[Finding], max: usize, place: &dyn Fn(P) -> Value) -> Value {
    let mut order: Vec<&Finding> = findings.iter().collect();
    let rank = |f: &Finding| if f.advice { 9 } else if matches!(f.kind.as_str(), "plan_error" | "no_room") { 0 } else if f.kind.starts_with("erc_error") { 1 } else if f.kind.starts_with("erc") { 2 } else if f.kind.starts_with("net_") || f.kind.starts_with("pin_") || f.kind.starts_with("part_") { 3 } else { 4 };
    order.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.label().cmp(&b.label())));
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for f in findings { *counts.entry(f.label()).or_default() += 1 }
    let cap = if max == 0 { usize::MAX } else { max };
    // grouped by kind: one fix per kind, the messages under it
    let mut groups: Vec<Value> = vec![];
    for f in order.iter().take(cap) {
        let row = { let mut r = json!({"message": f.message}); if let Some(a) = f.at { r["at"] = place(a) } r };
        match groups.last_mut() { Some(g) if g["kind"] == f.label() => g["items"].as_array_mut().unwrap().push(row),
            _ => { let mut g = json!({"kind": f.label(), "items": [row]}); if !f.fix.is_empty() { g["fix"] = json!(f.fix) } if f.advice { g["advice"] = json!(true) } groups.push(g) } }
    }
    let mut v = json!({"counts": counts, "findings": groups});
    if order.len() > cap { v["more"] = json!(order.len() - cap) }
    v
}

/// `nets.txt`: one net per line, `NAME: REF.PIN REF.PIN ...`, `-:` (or any `Net-(...)`) for a net that needs no name, `#` comments.
/// Also accepts {name: [pins]} or [[name, [pins]]].
pub fn read_expect(v: &Value) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut nets = vec![];
    let norm = |ps: Vec<String>| { let mut p = ps; p.sort(); p.dedup(); p };
    match v {
        Value::String(text) => for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((name, pins)) = line.split_once(':') else { continue };
            nets.push((name.trim().to_string(), norm(pins.replace(',', " ").split_whitespace().map(str::to_string).collect())));
        },
        Value::Object(o) => for (n, ps) in o { nets.push((n.clone(), norm(ps.as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect()))) },
        Value::Array(a) => for x in a { nets.push((x[0].as_str().unwrap_or("-").to_string(), norm(x[1].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect()))) },
        _ => return Err("expect: the expected netlist as text (`NAME: REF.PIN ...` lines), the path of such a file, or {name: [pins]}".into()),
    }
    Ok(nets)
}
pub fn norm_name(n: &str) -> &str { let n = n.trim(); n.strip_prefix('/').unwrap_or(n) }
pub fn auto_name(n: &str) -> bool { n.starts_with("Net-(") || n.starts_with("unconnected-(") || n == "-" || n.is_empty() }

/// The differences between an expected netlist and the real one {name: pins}: (kind, net, message).
pub fn diff_nets(expect: &[(String, Vec<String>)], nets: &BTreeMap<String, Vec<String>>) -> Vec<(String, String, String)> {
    let pin_net: HashMap<&str, &str> = nets.iter().flat_map(|(n, ps)| ps.iter().map(move |p| (p.as_str(), n.as_str()))).collect();
    let mut out = vec![]; let mut used: Vec<&str> = vec![]; let mut exp_pins: Vec<&str> = vec![];
    for (name, pins) in expect {
        exp_pins.extend(pins.iter().map(String::as_str));
        let missing: Vec<&str> = pins.iter().map(String::as_str).filter(|p| !pin_net.contains_key(p)).collect();
        let mut got: Vec<(&str, Vec<&str>)> = vec![];
        for p in pins { if let Some(n) = pin_net.get(p.as_str()) { match got.iter_mut().find(|g| g.0 == *n) { Some(g) => g.1.push(p), None => got.push((n, vec![p])) } } }
        if !missing.is_empty() { out.push(("pin_missing".into(), name.clone(), format!("{name}: pin(s) not in the netlist at all (part missing, wrong pin number, or pin left unconnected): {}", missing.join(" ")))) }
        if got.len() > 1 {
            let mut g = got.clone(); g.sort_by(|a, b| b.1.len().cmp(&a.1.len()));
            out.push(("net_split".into(), name.clone(), format!("{name}: should be ONE net but is split into {}: {}", got.len(), g.iter().map(|(n, ps)| format!("{} has {}", norm_name(n), ps.join(" "))).collect::<Vec<_>>().join("; "))));
        }
        for (n, _) in &got {
            let extra: Vec<&str> = nets[*n].iter().map(String::as_str).filter(|p| !pins.iter().any(|q| q == p)).collect();
            if !extra.is_empty() && !used.contains(n) { out.push(("net_extra".into(), name.clone(), format!("{name}: net {} also connects {} (a short to another net, or pins that should not be here)", norm_name(n), extra.join(" ")))) }
            used.push(n);
        }
        if !auto_name(name) {
            if let Some((main, _)) = got.iter().max_by(|a, b| a.1.len().cmp(&b.1.len()).then(std::cmp::Ordering::Greater)) {
                if norm_name(main) != name { out.push(("net_name".into(), name.clone(), format!("{name}: the net is named {} in the schematic (label or power symbol missing or misnamed)", norm_name(main)))) }
            }
        }
    }
    for (n, ps) in nets {
        if !used.contains(&n.as_str()) && ps.len() > 1 && ps.iter().any(|p| !exp_pins.contains(&p.as_str())) { out.push(("net_unexpected".into(), norm_name(n).into(), format!("{}: not in the expected list, connects {}", norm_name(n), ps.join(" ")))) }
    }
    out
}

/// KiCad's netlist (kicad-cli `--format kicadsexpr`): the parts by reference and the nets {name: sorted REF.PIN}.
pub fn read_netlist(text: &[u8]) -> (Vec<String>, BTreeMap<String, Vec<String>>) {
    let t = sexpr::parse(text);
    let comps: Vec<String> = t.get("components").all("comp").map(|c| c.attr("ref").to_string()).collect();
    let mut nets = BTreeMap::new();
    for n in t.get("nets").all("net") {
        let mut ps: Vec<String> = n.all("node").map(|d| format!("{}.{}", d.attr("ref"), d.attr("pin"))).collect(); ps.sort();
        nets.insert(n.attr("name").to_string(), ps);
    }
    (comps, nets)
}

/// The `nets` answer: the netlist, or its differences from what is expected.
pub fn nets_answer(comps: &[String], nets: &BTreeMap<String, Vec<String>>, expect: Option<&[(String, Vec<String>)]>) -> Value {
    let Some(expect) = expect else {
        let mut named: Vec<(&String, &Vec<String>)> = nets.iter().collect(); named.sort_by_key(|(n, _)| (auto_name(n), n.to_string()));
        return json!({"nets": named.iter().map(|(n, ps)| format!("{}: {}", norm_name(n), ps.join(" "))).collect::<Vec<_>>(), "parts": comps.len()})
    };
    let mut d = diff_nets(expect, nets);
    let mut refs: Vec<&str> = expect.iter().flat_map(|(_, ps)| ps.iter().map(|p| p.split('.').next().unwrap_or(""))).collect(); refs.sort(); refs.dedup();
    for r in refs { if !comps.iter().any(|c| c == r) { d.push(("part_missing".into(), String::new(), format!("{r}: expected part is not in the schematic"))) } }
    let pins: usize = expect.iter().map(|(_, ps)| ps.len()).sum();
    if d.is_empty() { return json!({"matches": true, "summary": format!("NETLIST MATCHES: {} nets, {pins} pins, all as expected", expect.len())}) }
    json!({"matches": false, "summary": format!("{} difference(s) against the expected {} nets, {pins} pins", d.len(), expect.len()), "differences": d.iter().map(|(k, _, m)| json!({"kind": k, "message": m})).collect::<Vec<_>>()})
}

/// The `audit` answer for a root schematic and every sheet below it: geometry findings, and KiCad's ERC when given (its off-grid item
/// is dropped when the grid check already names the items).
pub fn audit_answer(root: &str, erc: Option<Result<Value, String>>, max: usize) -> Value {
    let sheets = all_sheets(root);
    let mut f = vec![]; let mut st = BTreeMap::new();
    for s in &sheets {
        *st.entry("sheets").or_insert(0) += 1; *st.entry("parts").or_insert(0) += s.symbols.iter().filter(|x| !x.power).count(); *st.entry("power_symbols").or_insert(0) += s.symbols.iter().filter(|x| x.power).count();
        *st.entry("wire_segments").or_insert(0) += s.wires.len(); *st.entry("labels").or_insert(0) += s.labels.len(); *st.entry("blocks").or_insert(0) += s.rects.iter().filter(|r| r.area() > 150.0).count();
        let mut mine = vec![]; audit(s, &mut mine);
        if sheets.len() > 1 { for x in &mut mine { x.message = format!("{}: {}", s.name, x.message) } }
        f.extend(mine);
    }
    if sheets.is_empty() { return json!({"error": format!("{root} could not be read")}) }
    match erc {
        Some(Ok(r)) => { let grid = f.iter().any(|x| x.kind == "off_grid"); let mut e = erc_findings(&r); e.retain(|x| x.ty != "endpoint_off_grid" || !grid); e.extend(f); f = e }
        Some(Err(why)) => f.insert(0, Finding::new("erc_failed", format!("KiCad's ERC did not run: {why}"), None, "")),
        None => {}
    }
    let mut v = report(&f, max, &|p| json!([(p.0 * 100.0).round() / 100.0, (p.1 * 100.0).round() / 100.0]));
    v["clean"] = json!(f.is_empty()); v["stats"] = json!(st); v["units"] = json!("mm");
    v["summary"] = json!(if f.is_empty() { "AUDIT CLEAN: 0 findings (ERC 0 errors, 0 warnings; grid, overlaps, power symbols, blocks all pass)".to_string() } else { format!("{} finding(s)", f.len()) });
    v
}

/// The block rectangles of a saved sheet with their titles, for zoomed renders: (name, x, y, w, h) in mm with a 4 mm margin.
pub fn block_boxes(m: &Model) -> Vec<(String, f64, f64, f64, f64)> {
    let mut big: Vec<&B> = m.rects.iter().filter(|r| r.area() > 150.0).collect();
    big.sort_by(|a, b| ((a.y0 / 40.0).round() as i64, a.x0 as i64).cmp(&((b.y0 / 40.0).round() as i64, b.x0 as i64)));
    let mut out = vec![];
    for (i, r) in big.iter().enumerate() {
        let mut ts: Vec<&Text> = m.texts.iter().filter(|t| t.kind == "text" && r.has(t.at, 1.0) && t.size >= 1.7).collect(); ts.sort_by(|a, b| a.at.1.partial_cmp(&b.at.1).unwrap());
        let title = ts.first().map(|t| t.text.lines().next().unwrap_or("").to_string()).unwrap_or_default();
        let slug: String = title.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect::<String>().split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
        out.push((if slug.is_empty() { format!("block-{}", i + 1) } else { slug }, r.x0 - 4.0, r.y0 - 4.0, r.x1 - r.x0 + 8.0, r.y1 - r.y0 + 8.0));
    }
    out
}

