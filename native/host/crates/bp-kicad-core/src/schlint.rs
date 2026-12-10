//! Deterministic schematic geometry, bounds, overlap, and text-collision checker for `.kicad_sch` files.
//!
//! Runs directly on saved `.kicad_sch` S-expression text without spawning KiCad or rendering PNGs, so `kicad_edit`
//! immediately surfaces exact colliding references, labels, visible text, out-of-bounds items, and wires cutting
//! through unrelated symbol bodies.

use super::board::{arc_points, at, prop, rad, rot, Pt};
use super::fl;
use super::sexpr::{forms, parse, Sx};
use super::strokefont;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

/// Default cap on individual findings returned in tool output.
pub const MAX_FINDINGS: usize = 12;

/// Axis-aligned bounding box in schematic sheet millimetres (Y grows downward).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl BBox {
    fn empty() -> Self {
        Self { x0: f64::INFINITY, y0: f64::INFINITY, x1: f64::NEG_INFINITY, y1: f64::NEG_INFINITY }
    }

    fn from_pt(x: f64, y: f64) -> Self {
        Self { x0: x, y0: y, x1: x, y1: y }
    }

    fn is_valid(&self) -> bool {
        self.x0.is_finite() && self.y0.is_finite() && self.x1.is_finite() && self.y1.is_finite() && self.x0 <= self.x1 && self.y0 <= self.y1
    }

    fn add_pt(&mut self, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.x0 = self.x0.min(x);
        self.y0 = self.y0.min(y);
        self.x1 = self.x1.max(x);
        self.y1 = self.y1.max(y);
    }

    fn add_circle(&mut self, cx: f64, cy: f64, r: f64) {
        let r = r.abs();
        self.add_pt(cx - r, cy - r);
        self.add_pt(cx + r, cy + r);
    }

    fn union(&mut self, other: BBox) {
        if other.is_valid() {
            self.add_pt(other.x0, other.y0);
            self.add_pt(other.x1, other.y1);
        }
    }

    fn width(&self) -> f64 {
        (self.x1 - self.x0).max(0.0)
    }

    fn height(&self) -> f64 {
        (self.y1 - self.y0).max(0.0)
    }

    fn center(&self) -> (f64, f64) {
        ((self.x0 + self.x1) * 0.5, (self.y0 + self.y1) * 0.5)
    }

    fn contains_pt(&self, x: f64, y: f64, pad: f64) -> bool {
        x >= self.x0 - pad && x <= self.x1 + pad && y >= self.y0 - pad && y <= self.y1 + pad
    }

    fn padded(&self, pad_x: f64, pad_y: f64) -> Self {
        Self {
            x0: self.x0 - pad_x,
            y0: self.y0 - pad_y,
            x1: self.x1 + pad_x,
            y1: self.y1 + pad_y,
        }
    }

    fn inset(&self, dx: f64, dy: f64) -> Self {
        Self {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            x1: self.x1 - dx,
            y1: self.y1 - dy,
        }
    }

    /// Overlap `(ox, oy)` if strictly positive along both axes.
    fn intersection(&self, other: &BBox) -> Option<(f64, f64)> {
        let ox = self.x1.min(other.x1) - self.x0.max(other.x0);
        let oy = self.y1.min(other.y1) - self.y0.max(other.y0);
        (ox > 0.0 && oy > 0.0).then_some((ox, oy))
    }

    /// Pad zero-thickness degenerate axis for body-vs-body overlap comparison against non-degenerate bodies.
    fn body_for_overlap(&self) -> Self {
        let px = if self.width() < 0.1 { 0.05 } else { 0.0 };
        let py = if self.height() < 0.1 { 0.05 } else { 0.0 };
        self.padded(px, py)
    }
}

/// Classification of schematic geometry findings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    SymbolOverlap,
    OutOfBounds,
    WireThroughSymbol,
    LabelOverlap,
    TextOverlap,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::SymbolOverlap => "symbol_overlap",
            Kind::OutOfBounds => "out_of_bounds",
            Kind::WireThroughSymbol => "wire_through_symbol",
            Kind::LabelOverlap => "label_overlap",
            Kind::TextOverlap => "text_overlap",
        }
    }
}

/// One deterministic schematic geometry finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub kind: Kind,
    pub message: String,
    pub refs: Vec<String>,
}

/// Aggregated geometry lint report across one or more `.kicad_sch` sheets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub symbol_overlaps: usize,
    pub out_of_bounds: usize,
    pub label_overlaps: usize,
    pub wire_through_symbol: usize,
    pub text_overlaps: usize,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn total(&self) -> usize {
        self.findings.len()
    }

    fn push(&mut self, f: Finding) {
        match f.kind {
            Kind::SymbolOverlap => self.symbol_overlaps += 1,
            Kind::OutOfBounds => self.out_of_bounds += 1,
            Kind::LabelOverlap => self.label_overlaps += 1,
            Kind::WireThroughSymbol => self.wire_through_symbol += 1,
            Kind::TextOverlap => self.text_overlaps += 1,
        }
        self.findings.push(f);
    }

    fn merge(&mut self, other: Report) {
        self.symbol_overlaps += other.symbol_overlaps;
        self.out_of_bounds += other.out_of_bounds;
        self.label_overlaps += other.label_overlaps;
        self.wire_through_symbol += other.wire_through_symbol;
        self.text_overlaps += other.text_overlaps;
        self.findings.extend(other.findings);
    }

    /// Select up to `cap` findings using balanced category representation (2 per non-empty category first,
    /// then filling remaining slots in priority order) sorted deterministically.
    pub fn capped(&self, cap: usize) -> Vec<&Finding> {
        if self.findings.is_empty() || cap == 0 {
            return vec![];
        }
        let order = [
            Kind::SymbolOverlap,
            Kind::OutOfBounds,
            Kind::WireThroughSymbol,
            Kind::LabelOverlap,
            Kind::TextOverlap,
        ];
        let mut by_kind: [Vec<&Finding>; 5] = Default::default();
        for f in &self.findings {
            let idx = order.iter().position(|k| *k == f.kind).unwrap_or(4);
            by_kind[idx].push(f);
        }
        for bucket in &mut by_kind {
            bucket.sort_by(|a, b| a.message.cmp(&b.message).then_with(|| a.refs.cmp(&b.refs)));
        }

        let mut picked: Vec<&Finding> = Vec::with_capacity(cap.min(self.findings.len()));
        let mut cursors = [0usize; 5];

        // Pass 1: up to 2 findings per non-empty category so no issue class is starved.
        for round in 0..2 {
            let _ = round;
            for (k, bucket) in by_kind.iter().enumerate() {
                if picked.len() >= cap {
                    break;
                }
                if cursors[k] < bucket.len() {
                    picked.push(bucket[cursors[k]]);
                    cursors[k] += 1;
                }
            }
        }
        // Pass 2: fill remaining capacity in priority order.
        for (k, bucket) in by_kind.iter().enumerate() {
            while picked.len() < cap && cursors[k] < bucket.len() {
                picked.push(bucket[cursors[k]]);
                cursors[k] += 1;
            }
        }

        picked.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.message.cmp(&b.message)).then_with(|| a.refs.cmp(&b.refs)));
        picked
    }

    /// Actionable warning lines capped at `cap`, plus a summary tail if truncated.
    pub fn warning_lines(&self, cap: usize) -> Vec<String> {
        let shown = self.capped(cap);
        let mut out: Vec<String> = shown.iter().map(|f| f.message.clone()).collect();
        if self.findings.len() > shown.len() {
            let extra = self.findings.len() - shown.len();
            let mut parts = vec![];
            if self.symbol_overlaps > 0 {
                parts.push(format!("{} symbol overlap", self.symbol_overlaps));
            }
            if self.out_of_bounds > 0 {
                parts.push(format!("{} out-of-bounds", self.out_of_bounds));
            }
            if self.wire_through_symbol > 0 {
                parts.push(format!("{} wire-through-symbol", self.wire_through_symbol));
            }
            if self.label_overlaps > 0 {
                parts.push(format!("{} label overlap", self.label_overlaps));
            }
            if self.text_overlaps > 0 {
                parts.push(format!("{} text overlap", self.text_overlaps));
            }
            out.push(format!(
                "... plus {extra} more schematic geometry issue(s) (total {}: {}).",
                self.findings.len(),
                parts.join(", ")
            ));
        }
        out
    }

    /// Compact structured JSON representation for `schematic_lint.geometry`.
    pub fn to_json(&self, cap: usize) -> Option<Value> {
        if self.is_empty() {
            return None;
        }
        let shown = self.capped(cap);
        let items: Vec<Value> = shown
            .iter()
            .map(|f| {
                json!({
                    "kind": f.kind.as_str(),
                    "message": f.message,
                    "refs": f.refs,
                })
            })
            .collect();
        Some(json!({
            "total": self.findings.len(),
            "shown": items.len(),
            "counts": {
                "symbol_overlaps": self.symbol_overlaps,
                "out_of_bounds": self.out_of_bounds,
                "label_overlaps": self.label_overlaps,
                "wire_through_symbol": self.wire_through_symbol,
                "text_overlaps": self.text_overlaps,
            },
            "findings": items,
        }))
    }
}

// ---------- S-expression & coordinate helpers (mirroring schematic.rs) ----------

fn is_atom(x: &Sx, a: &str) -> bool {
    matches!(x, Sx::Atom(s) if s == a)
}
fn atom(xs: &[Sx], a: &str) -> bool {
    xs.iter().any(|x| is_atom(x, a))
}
fn has(x: &Sx, n: &str) -> bool {
    x.get(n).name() == n
}
fn flag(x: &Sx, n: &str) -> bool {
    (has(x, n) && x.attr(n) != "no") || atom(x.args(), n)
}
fn or_f(v: f32, d: f32) -> f32 {
    if v > 0.0 { v } else { d }
}
fn deg(d: f32) -> f32 {
    d - 360.0 * (d / 360.0).floor()
}
fn vertical(d: f32) -> bool {
    let n = deg(d);
    (n - 90.0).abs() < 1.0 || (n - 270.0).abs() < 1.0
}

#[derive(Clone, Copy)]
struct Tx {
    h: f32,
    w: f32,
    pen: f32,
    hj: u32,
    vj: u32,
    hide: bool,
}

impl Tx {
    fn of(x: &Sx) -> Self {
        let e = x.get("effects");
        let f = e.get("font");
        let sz = f.get("size");
        let h = or_f(sz.f(0), 1.27);
        let js = e.get("justify").args();
        let thick = f.get("thickness").f(0);
        Self {
            h,
            w: or_f(sz.f(1), 1.27),
            pen: or_f(thick, h / if flag(f, "bold") { 5.0 } else { 8.0 }),
            hj: if atom(js, "left") { 0 } else if atom(js, "right") { 2 } else { 1 },
            vj: if atom(js, "top") { 0 } else if atom(js, "bottom") { 2 } else { 1 },
            hide: flag(e, "hide") || flag(x, "hide"),
        }
    }
}

#[derive(Clone, Copy)]
struct Xf {
    x: f32,
    y: f32,
    a: f32,
    mx: f32,
    my: f32,
    fy: f32,
    c: f32,
    s: f32,
}

impl Xf {
    fn new(x: f32, y: f32, a: f32, mx: f32, my: f32, fy: f32) -> Self {
        Self { x, y, a, mx, my, fy, c: fl::cos(a), s: fl::sin(a) }
    }
    fn turn(&self, dx: f32, dy: f32) -> Pt {
        let (px, py) = (dx * self.mx, dy * self.my);
        Pt { x: px * self.c + py * self.s, y: py * self.c - px * self.s }
    }
    fn unturn(&self, dx: f32, dy: f32) -> Pt {
        let r = rot(Pt { x: dx, y: dy }, -self.a);
        Pt { x: r.x * self.mx, y: r.y * self.my }
    }
    fn at(&self) -> Pt {
        Pt { x: self.x, y: self.y }
    }
    fn vec(&self, dx: f32, dy: f32) -> Pt {
        self.turn(dx, dy * self.fy)
    }
    fn pt(&self, px: f32, py: f32) -> Pt {
        let v = self.vec(px, py);
        Pt { x: self.x + v.x, y: self.y + v.y }
    }
    fn sx(&self, x: &Sx) -> Pt {
        self.pt(x.f(0), x.f(1))
    }
    fn get(&self, x: &Sx, n: &str) -> Pt {
        self.sx(x.get(n))
    }
    fn quarter(&self) -> bool {
        self.s.abs() > 0.5
    }
}

fn sym_mirror(x: &Sx) -> (f32, f32) {
    let args = x.get("mirror").args();
    let mx = if args.iter().any(|a| a.text() == "y" || a.text() == "xy") { -1.0 } else { 1.0 };
    let my = if args.iter().any(|a| a.text() == "x" || a.text() == "xy") { -1.0 } else { 1.0 };
    (mx, my)
}

fn sym_xf(at_sx: &Sx, m: (f32, f32)) -> Xf {
    Xf::new(at_sx.f(0), at_sx.f(1), rad(at_sx.f(2)), m.0, m.1, -1.0)
}

fn sym_num(x: &Sx, n: &str) -> u32 {
    fl::to_u32(or_f(x.get(n).f(0), 1.0))
}

fn sym_style(x: &Sx) -> u32 {
    fl::to_u32(or_f(x.get("body_style").f(0), or_f(x.get("convert").f(0), 1.0)))
}

fn wants(v: u32, want: u32) -> bool {
    v == 0 || v == want
}

fn suffix(units: u32, unit: u32) -> String {
    if units > 1 {
        char::from_u32(64u32.wrapping_add(unit)).unwrap_or('\u{fffd}').to_string()
    } else {
        String::new()
    }
}

fn cache_id<'s>(x: &'s Sx) -> &'s str {
    let name = x.attr("lib_name");
    if name.is_empty() { x.attr("lib_id") } else { name }
}

fn u32_read(s: &str) -> Option<u32> {
    if s.is_empty() {
        return None;
    }
    let mut acc = 0u32;
    for c in s.chars() {
        let d = (c as u32).wrapping_sub(48);
        if d > 9 {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(d)?;
    }
    Some(acc)
}

struct Part<'s> {
    u: u32,
    s: u32,
    xs: &'s [Sx<'s>],
}

struct Lib<'s> {
    units: u32,
    is_power: bool,
    extends: &'s str,
    parts: Vec<Part<'s>>,
}

fn lib_of<'s>(x: &'s Sx<'s>) -> Lib<'s> {
    let parts: Vec<Part> = x
        .all("symbol")
        .map(|p| {
            let name = p.arg(0);
            let r: Vec<&str> = name.rsplit('_').take(2).collect();
            if r.len() == 2 {
                Part { u: u32_read(r[1]).unwrap_or(0), s: u32_read(r[0]).unwrap_or(0), xs: p.args() }
            } else {
                Part { u: 0, s: 0, xs: p.args() }
            }
        })
        .collect();
    let mut units = 1u32;
    for p in parts.iter().rev() {
        units = p.u.max(units);
    }
    Lib {
        units,
        is_power: has(x, "power"),
        extends: x.attr("extends"),
        parts,
    }
}

fn lib_table<'s>(x: &'s Sx<'s>) -> HashMap<&'s str, Lib<'s>> {
    let mut m = HashMap::new();
    for l in x.all("symbol") {
        m.entry(l.arg(0)).or_insert_with(|| lib_of(l));
    }
    m
}

fn resolve_lib<'a, 's>(table: &'a HashMap<&'s str, Lib<'s>>, key: &'s str) -> Option<(u32, bool, Vec<&'a Part<'s>>)> {
    let mut cur_key = key;
    let mut visited = Vec::with_capacity(8);
    let mut is_power = false;
    let mut units = 1u32;
    let mut parts: Vec<&'a Part<'s>> = vec![];

    for _ in 0..8 {
        let Some(lib) = table.get(cur_key) else {
            break;
        };
        if visited.contains(&cur_key) {
            break;
        }
        visited.push(cur_key);
        is_power |= lib.is_power;
        units = units.max(lib.units);
        if parts.is_empty() && !lib.parts.is_empty() {
            parts.extend(lib.parts.iter());
        }
        if lib.extends.is_empty() {
            return Some((units, is_power, parts));
        }
        let next = lib.extends;
        if table.contains_key(next) {
            cur_key = next;
        } else if let Some((prefix, _)) = cur_key.split_once(':') {
            // Try matching same-library parent if extends omits library nickname.
            let candidate = table.keys().find(|k| k.strip_prefix(prefix).and_then(|rest| rest.strip_prefix(':')) == Some(next));
            match candidate {
                Some(k) => cur_key = k,
                None => return Some((units, is_power, parts)),
            }
        } else {
            return Some((units, is_power, parts));
        }
    }
    if visited.is_empty() { None } else { Some((units, is_power, parts)) }
}

fn bez_at(f: f32, a: Pt, b: Pt, c: Pt, d: Pt) -> Pt {
    let g = 1.0 - f;
    let wa = g * (g * g);
    let wb = 3.0 * (f * (g * g));
    let wc = 3.0 * (f * (f * g));
    let wd = f * (f * f);
    Pt {
        x: a.x * wa + b.x * wb + c.x * wc + d.x * wd,
        y: a.y * wa + b.y * wb + c.y * wc + d.y * wd,
    }
}

fn bez(ps: Vec<Pt>) -> Vec<Pt> {
    if ps.len() < 4 {
        return ps;
    }
    (0..=16u32).map(|i| bez_at(i as f32 / 16.0, ps[0], ps[1], ps[2], ps[3])).collect()
}

fn page_named(n: &str) -> (f64, f64) {
    match n {
        "A5" => (210.0, 148.0),
        "A3" => (420.0, 297.0),
        "A2" => (594.0, 420.0),
        "A1" => (841.0, 594.0),
        "A0" => (1189.0, 841.0),
        "A" | "USLetter" => (279.4, 215.9),
        "B" | "USLedger" => (431.8, 279.4),
        "USLegal" => (355.6, 215.9),
        "C" => (558.8, 431.8),
        "D" => (863.6, 558.8),
        "E" => (1117.6, 863.6),
        _ => (297.0, 210.0),
    }
}

fn parse_paper(x: &Sx) -> (String, f64, f64, f64) {
    let raw = x.arg(0);
    let name = if raw.is_empty() { "A4" } else { raw };
    let (mut w, mut h) = if raw == "User" {
        let uw = x.f(1) as f64;
        let uh = x.f(2) as f64;
        if uw > 0.0 && uh > 0.0 { (uw, uh) } else { (297.0, 210.0) }
    } else {
        page_named(name)
    };
    if atom(x.args(), "portrait") {
        std::mem::swap(&mut w, &mut h);
    }
    let margin = 12.0_f64.min(w * 0.1).min(h * 0.1);
    (name.to_string(), w, h, margin)
}

// ---------- Extracted sheet geometry ----------

#[derive(Clone, Debug)]
struct PinGeom {
    conn: (f64, f64),
    body_end: (f64, f64),
    hidden: bool,
}

#[derive(Clone, Debug)]
struct SymGeom {
    ref_name: String,
    at: (f64, f64),
    is_power: bool,
    is_pwr_flag: bool,
    body_bb: Option<BBox>,
    full_bb: BBox,
    pins: Vec<PinGeom>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LabelKind {
    Local,
    Global,
    Hierarchical,
}

impl LabelKind {
    fn as_str(&self) -> &'static str {
        match self {
            LabelKind::Local => "label",
            LabelKind::Global => "global_label",
            LabelKind::Hierarchical => "hierarchical_label",
        }
    }
}

#[derive(Clone, Debug)]
struct LabelGeom {
    kind: LabelKind,
    text: String,
    at: (f64, f64),
    bb: BBox,
}

#[derive(Clone, Debug)]
struct TextGeom {
    desc: String,
    at: (f64, f64),
    bb: BBox,
    owner_sym: Option<usize>,
    is_free_note: bool,
}

fn instance_reference<'a>(x: &'a Sx<'a>) -> &'a str {
    for p in x.get("instances").all("project") {
        for path in p.all("path") {
            let r = path.attr("reference");
            if !r.is_empty() {
                return r;
            }
        }
    }
    ""
}

fn text_box_from_center(cx: f64, cy: f64, tw: f64, bh: f64, vert: bool) -> BBox {
    let (w, h) = if vert { (bh, tw) } else { (tw, bh) };
    BBox {
        x0: cx - w * 0.5,
        y0: cy - h * 0.5,
        x1: cx + w * 0.5,
        y1: cy + h * 0.5,
    }
}

fn text_box_from_anchor(ax: f64, ay: f64, tw: f64, bh: f64, hj: u32, vj: u32, vert: bool) -> BBox {
    let hjf = hj as f64 * 0.5;
    let vjf = vj as f64 * 0.5;
    if !vert {
        let x0 = ax - tw * hjf;
        let y0 = ay - bh * vjf;
        BBox { x0, y0, x1: x0 + tw, y1: y0 + bh }
    } else {
        // Matches strokefont::text_full at angle = PI/2: pt(u, v) = (ax + v, ay - u)
        let x0 = ax - bh * vjf;
        let y1 = ay + tw * hjf;
        BBox { x0, y0: y1 - tw, x1: x0 + bh, y1 }
    }
}

fn text_dims(s: &str, h: f32, w: f32) -> (f64, f64) {
    let lines = s.split('\n').count().max(1) as f64;
    let tw = strokefont::width(s, w) as f64;
    let bh = (h as f64) * (1.0 + (lines - 1.0) * 1.62);
    (tw.max(h as f64 * 0.4), bh)
}

fn fld_centre_exact(t: &Xf, at_sx: &Sx, tw: f32, tx: &Tx) -> Pt {
    let p = t.at();
    let l = t.unturn(at_sx.f(0) - p.x, at_sx.f(1) - p.y);
    let cu = tw * ((1.0 - tx.hj as f32) * 0.5);
    let cv = tx.h * ((1.0 - tx.vj as f32) * 0.5);
    let c = if vertical(at_sx.f(2)) {
        Pt { x: l.x + cv, y: l.y - cu }
    } else {
        Pt { x: l.x + cu, y: l.y + cv }
    };
    let turned = t.turn(c.x, c.y);
    Pt { x: p.x + turned.x, y: p.y + turned.y }
}

fn lbl_pt(x: f32, y: f32, a: f32, px: f32, py: f32) -> Pt {
    let (c, s) = (fl::cos(a), fl::sin(a));
    Pt { x: x + (px * c + py * s), y: (y + py * c) - px * s }
}

fn lbl_shape(s: &str) -> u32 {
    match s {
        "input" => 1,
        "output" => 2,
        "bidirectional" | "tri_state" => 3,
        _ => 0,
    }
}

fn glb_outline(k: u32, x: f32, y: f32, hs: f32) -> [(f32, f32); 6] {
    let ny = -y;
    match k {
        1 => [(0.0, 0.0), (hs, ny), (x + hs, ny), (x + hs, 0.0), (x + hs, y), (hs, y)],
        2 => [(0.0, 0.0), (0.0, ny), (x, ny), (x + hs, 0.0), (x, y), (0.0, y)],
        3 => [(0.0, 0.0), (hs, ny), (x + hs, ny), (x + 2.0 * hs, 0.0), (x + hs, y), (hs, y)],
        _ => [(0.0, 0.0), (0.0, ny), (x, ny), (x, 0.0), (x, y), (0.0, y)],
    }
}

fn parse_label(x: &Sx, kind: LabelKind) -> Option<LabelGeom> {
    let text = x.arg(0);
    if text.is_empty() {
        return None;
    }
    let tx = Tx::of(x);
    if tx.hide {
        return None;
    }
    let at_sx = x.get("at");
    if at_sx.name() != "at" {
        return None;
    }
    let (ax, ay, d) = (at_sx.f(0), at_sx.f(1), at_sx.f(2));
    let (tw, bh) = text_dims(text, tx.h, tx.w);

    let bb = match kind {
        LabelKind::Local => {
            let js = x.get("effects").get("justify").args();
            let hj = if atom(js, "left") {
                0
            } else if atom(js, "right") {
                2
            } else if atom(js, "center") {
                1
            } else {
                let n = deg(d);
                if n < 135.0 || n >= 315.0 { 0 } else { 2 }
            };
            let vj = if atom(js, "top") {
                0
            } else if atom(js, "bottom") {
                2
            } else if atom(js, "center") {
                1
            } else {
                2
            };
            let v = vertical(d);
            let off = (0.15 * tx.h + tx.pen) as f64;
            let ox = ax as f64 - if v { off } else { 0.0 };
            let oy = ay as f64 - if v { 0.0 } else { off };
            text_box_from_anchor(ox, oy, tw, bh, hj, vj, v)
        }
        LabelKind::Global => {
            let k = lbl_shape(x.attr("shape"));
            let margin = 0.375 * tx.h;
            let hs = tx.h / 2.0 + margin;
            let pen = 0.1524f32;
            let o = glb_outline(k, strokefont::width(text, tx.w) + (2.0 * margin + pen), hs + pen, hs);
            let a = rad(d);
            let mut bb = BBox::empty();
            for &(px, py) in &o {
                let pt = lbl_pt(ax, ay, a, px, py);
                bb.add_pt(pt.x as f64, pt.y as f64);
            }
            bb
        }
        LabelKind::Hierarchical => {
            let len = tx.h + 0.3 * tx.h + strokefont::width(text, tx.w);
            let half = tx.h * 0.5 + 0.15;
            let a = rad(d);
            let mut bb = BBox::empty();
            for &(px, py) in &[(0.0, -half), (len, -half), (len, half), (0.0, half)] {
                let pt = lbl_pt(ax, ay, a, px, py);
                bb.add_pt(pt.x as f64, pt.y as f64);
            }
            bb
        }
    };

    Some(LabelGeom {
        kind,
        text: text.to_string(),
        at: (ax as f64, ay as f64),
        bb,
    })
}

fn parse_free_text(x: &Sx) -> Option<TextGeom> {
    let raw = x.arg(0);
    if raw.is_empty() {
        return None;
    }
    let tx = Tx::of(x);
    if tx.hide {
        return None;
    }
    let at_sx = x.get("at");
    if at_sx.name() != "at" {
        return None;
    }
    let (ax, ay, d) = (at_sx.f(0) as f64, at_sx.f(1) as f64, at_sx.f(2));
    let js = x.get("effects").get("justify").args();
    let hj = if atom(js, "left") { 0 } else if atom(js, "right") { 2 } else if atom(js, "center") { 1 } else { 0 };
    let vj = if atom(js, "top") { 0 } else if atom(js, "bottom") { 2 } else if atom(js, "center") { 1 } else { 1 };
    let v = vertical(d);
    let (tw, bh) = text_dims(raw, tx.h, tx.w);
    let bb = text_box_from_anchor(ax, ay, tw, bh, hj, vj, v);
    Some(TextGeom {
        desc: format!("text \"{}\"", truncate_snippet(raw, 24)),
        at: (ax, ay),
        bb,
        owner_sym: None,
        is_free_note: true,
    })
}

fn parse_text_box(x: &Sx) -> Option<TextGeom> {
    let at_sx = x.get("at");
    let sz_sx = x.get("size");
    if at_sx.name() != "at" || sz_sx.name() != "size" {
        return None;
    }
    let (ax, ay, d) = (at_sx.f(0), at_sx.f(1), at_sx.f(2));
    let (w, h) = (sz_sx.f(0), sz_sx.f(1));
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = rad(d);
    let (c, s) = (fl::cos(r), fl::sin(r));
    let mut bb = BBox::empty();
    for &(dx, dy) in &[(0.0f32, 0.0f32), (w, 0.0), (w, h), (0.0, h)] {
        let px = ax + dx * c + dy * s;
        let py = ay + dy * c - dx * s;
        bb.add_pt(px as f64, py as f64);
    }
    let snippet = truncate_snippet(x.arg(0), 24);
    let desc = if snippet.is_empty() {
        "text_box".to_string()
    } else {
        format!("text_box \"{snippet}\"")
    };
    Some(TextGeom {
        desc,
        at: (ax as f64, ay as f64),
        bb,
        owner_sym: None,
        is_free_note: true,
    })
}

fn truncate_snippet(s: &str, max_chars: usize) -> String {
    let clean: String = s.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).collect();
    let count = clean.chars().count();
    if count <= max_chars {
        clean
    } else {
        let prefix: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

// ---------- Geometry intersection helpers ----------

fn close_pt(a: (f64, f64), b: (f64, f64), tol: f64) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) <= tol
}

/// Liang–Barsky clipping of segment `a -> b` against `bb`. Returns `(t0, t1)` in `[0, 1]` when intersecting.
fn segment_clip_bbox(a: (f64, f64), b: (f64, f64), bb: &BBox) -> Option<(f64, f64)> {
    if !bb.is_valid() {
        return None;
    }
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    for &(p, q) in &[
        (-dx, a.0 - bb.x0),
        (dx, bb.x1 - a.0),
        (-dy, a.1 - bb.y0),
        (dy, bb.y1 - a.1),
    ] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

fn segment_bbox_intersection_len(a: (f64, f64), b: (f64, f64), bb: &BBox) -> f64 {
    let Some((t0, t1)) = segment_clip_bbox(a, b, bb) else {
        return 0.0;
    };
    let len = (b.0 - a.0).hypot(b.1 - a.1);
    (t1 - t0).max(0.0) * len
}

// ---------- Per-sheet checks ----------

/// Check a single `.kicad_sch` file text for geometry overlaps, bounds violations, wire crossings, and text collisions.
pub fn check_sheet(text: &str) -> Report {
    let mut report = Report::default();
    let Some(top_forms) = forms(text.as_bytes()) else {
        return report;
    };

    let mut parsed_forms: Vec<Sx<'_>> = Vec::with_capacity(top_forms.len());
    for raw in top_forms {
        if !matches!(
            super::schematic::head(raw),
            b"paper" | b"lib_symbols" | b"symbol" | b"label" | b"global_label" | b"hierarchical_label" | b"text" | b"text_box" | b"wire"
        ) {
            continue;
        }
        let sx = parse(raw);
        if !matches!(sx, Sx::End) {
            parsed_forms.push(sx);
        }
    }

    let mut paper_name = "A4".to_string();
    let mut paper_w = 297.0f64;
    let mut paper_h = 210.0f64;
    let mut margin = 12.0f64;

    if let Some(p) = parsed_forms.iter().find(|x| x.name() == "paper") {
        (paper_name, paper_w, paper_h, margin) = parse_paper(p);
    }

    let lib = parsed_forms
        .iter()
        .find(|x| x.name() == "lib_symbols")
        .map(lib_table)
        .unwrap_or_default();

    let mut symbols: Vec<SymGeom> = vec![];
    let mut labels: Vec<LabelGeom> = vec![];
    let mut texts: Vec<TextGeom> = vec![];
    let mut wire_segs: Vec<(usize, (f64, f64), (f64, f64))> = vec![];
    let mut wire_idx = 0usize;

    for sx in &parsed_forms {
        match sx.name() {
            "symbol" => {
                let at_sx = sx.get("at");
                if at_sx.name() != "at" {
                    continue;
                }
                let t = sym_xf(at_sx, sym_mirror(sx));
                let lib_id = sx.attr("lib_id");
                let cid = cache_id(sx);
                let resolved = resolve_lib(&lib, cid);
                let units = resolved.as_ref().map(|r| r.0).unwrap_or(1);
                let lib_power = resolved.as_ref().map(|r| r.1).unwrap_or(false);
                let unit = sym_num(sx, "unit");
                let style = sym_style(sx);
                let suf = suffix(units, unit);

                let raw_ref = {
                    let p = prop(sx, "Reference");
                    if !p.is_empty() { p } else { instance_reference(sx) }
                };
                let ref_name = if raw_ref.is_empty() {
                    if lib_id.is_empty() { "symbol".to_string() } else { lib_id.to_string() }
                } else {
                    format!("{raw_ref}{suf}")
                };
                let is_pwr_flag = raw_ref.starts_with("#FLG") || lib_id == "PWR_FLAG" || lib_id.ends_with(":PWR_FLAG");
                let is_power = lib_power || raw_ref.starts_with('#') || (lib_id.len() >= 6 && lib_id.as_bytes()[..6].eq_ignore_ascii_case(b"power:"));

                let mut body_bb = BBox::empty();
                let mut full_bb = BBox::empty();
                let mut pins: Vec<PinGeom> = vec![];

                if let Some((_, _, parts)) = resolved {
                    for part in parts {
                        if !(wants(part.u, unit) && wants(part.s, style)) {
                            continue;
                        }
                        for s in part.xs {
                            match s.name() {
                                "rectangle" => {
                                    let a = at(s, "start");
                                    let b = at(s, "end");
                                    for &(px, py) in &[(a.x, a.y), (b.x, a.y), (b.x, b.y), (a.x, b.y)] {
                                        let q = t.pt(px, py);
                                        body_bb.add_pt(q.x as f64, q.y as f64);
                                    }
                                }
                                "polyline" => {
                                    for xy in s.get("pts").all("xy") {
                                        let q = t.sx(xy);
                                        body_bb.add_pt(q.x as f64, q.y as f64);
                                    }
                                }
                                "circle" => {
                                    let c = t.get(s, "center");
                                    let r = s.get("radius").f(0) as f64;
                                    body_bb.add_circle(c.x as f64, c.y as f64, r);
                                }
                                "arc" => {
                                    for q in arc_points(t.get(s, "start"), t.get(s, "mid"), t.get(s, "end")) {
                                        body_bb.add_pt(q.x as f64, q.y as f64);
                                    }
                                }
                                "bezier" => {
                                    let pts: Vec<Pt> = s.get("pts").all("xy").map(|xy| t.sx(xy)).collect();
                                    for q in bez(pts) {
                                        body_bb.add_pt(q.x as f64, q.y as f64);
                                    }
                                }
                                "pin" => {
                                    let pat = s.get("at");
                                    let a = rad(pat.f(2));
                                    let len = s.get("length").f(0);
                                    let p = t.sx(pat);
                                    let d = t.vec(fl::cos(a), fl::sin(a));
                                    let e = Pt { x: p.x + d.x * len, y: p.y + d.y * len };
                                    let hidden = flag(s, "hide");
                                    let pg = PinGeom {
                                        conn: (p.x as f64, p.y as f64),
                                        body_end: (e.x as f64, e.y as f64),
                                        hidden,
                                    };
                                    if !hidden {
                                        full_bb.add_pt(pg.conn.0, pg.conn.1);
                                        full_bb.add_pt(pg.body_end.0, pg.body_end.1);
                                    }
                                    pins.push(pg);
                                }
                                _ => {}
                            }
                        }
                    }
                }

                full_bb.union(body_bb);
                let sym_at = (at_sx.f(0) as f64, at_sx.f(1) as f64);
                if !full_bb.is_valid() {
                    full_bb = BBox::from_pt(sym_at.0, sym_at.1);
                }

                let sym_idx = symbols.len();
                let body_opt = body_bb.is_valid().then_some(body_bb);

                // Extract visible symbol properties as TextGeom items.
                for p in sx.all("property") {
                    let pname = p.arg(0);
                    let pval = p.arg(1);
                    if pname.is_empty() || pval.is_empty() {
                        continue;
                    }
                    let tx = Tx::of(p);
                    if tx.hide {
                        continue;
                    }
                    let pat = p.get("at");
                    if pat.name() != "at" {
                        continue;
                    }
                    let v = format!("{pval}{}", if pname == "Reference" { suf.as_str() } else { "" });
                    let displayed = if flag(p, "show_name") { format!("{pname}: {v}") } else { v };
                    if displayed.is_empty() {
                        continue;
                    }
                    let (tw, bh) = text_dims(&displayed, tx.h, tx.w);
                    let c = fld_centre_exact(&t, pat, tw as f32, &tx);
                    let vert = vertical(pat.f(2)) ^ t.quarter();
                    let bb = text_box_from_center(c.x as f64, c.y as f64, tw, bh, vert);
                    let desc = if pname == "Reference" {
                        format!("{ref_name} ref \"{displayed}\"")
                    } else if pname == "Value" {
                        format!("{ref_name} value \"{displayed}\"")
                    } else {
                        format!("{ref_name} {pname} \"{displayed}\"")
                    };
                    texts.push(TextGeom {
                        desc,
                        at: (c.x as f64, c.y as f64),
                        bb,
                        owner_sym: Some(sym_idx),
                        is_free_note: false,
                    });
                }

                symbols.push(SymGeom {
                    ref_name,
                    at: sym_at,
                    is_power,
                    is_pwr_flag,
                    body_bb: body_opt,
                    full_bb,
                    pins,
                });
            }
            "label" => {
                if let Some(l) = parse_label(sx, LabelKind::Local) {
                    labels.push(l);
                }
            }
            "global_label" => {
                if let Some(l) = parse_label(sx, LabelKind::Global) {
                    labels.push(l);
                }
            }
            "hierarchical_label" => {
                if let Some(l) = parse_label(sx, LabelKind::Hierarchical) {
                    labels.push(l);
                }
            }
            "text" => {
                if let Some(t) = parse_free_text(sx) {
                    texts.push(t);
                }
            }
            "text_box" => {
                if let Some(t) = parse_text_box(sx) {
                    texts.push(t);
                }
            }
            "wire" => {
                let pts: Vec<(f64, f64)> = sx.get("pts").all("xy").map(|xy| (xy.f(0) as f64, xy.f(1) as f64)).collect();
                for seg in pts.windows(2) {
                    if !close_pt(seg[0], seg[1], 1e-4) {
                        wire_segs.push((wire_idx, seg[0], seg[1]));
                    }
                }
                wire_idx += 1;
            }
            _ => {}
        }
    }

    // 1. Symbol-to-symbol body overlaps.
    for i in 0..symbols.len() {
        let Some(raw_a) = symbols[i].body_bb else { continue };
        let bb_a = raw_a.body_for_overlap();
        for j in (i + 1)..symbols.len() {
            let Some(raw_b) = symbols[j].body_bb else { continue };
            let bb_b = raw_b.body_for_overlap();
            let Some((ox, oy)) = bb_a.intersection(&bb_b) else { continue };
            if ox <= 0.05 || oy <= 0.05 {
                continue;
            }
            if is_benign_power_pair(&symbols[i], &symbols[j], raw_a, raw_b) {
                continue;
            }
            let a = &symbols[i];
            let b = &symbols[j];
            report.push(Finding {
                kind: Kind::SymbolOverlap,
                message: format!(
                    "Symbol overlap: {} @({:.1}, {:.1}) and {} @({:.1}, {:.1}) bodies overlap by {:.1}x{:.1}mm",
                    a.ref_name, a.at.0, a.at.1, b.ref_name, b.at.0, b.at.1, ox, oy
                ),
                refs: vec![a.ref_name.clone(), b.ref_name.clone()],
            });
        }
    }

    // 2. Out-of-page-border placements.
    let min_x = margin;
    let min_y = margin;
    let max_x = paper_w - margin;
    let max_y = paper_h - margin;
    let border_tol = 0.05;

    for sym in &symbols {
        let bb = sym.full_bb;
        if bb.x0 < min_x - border_tol
            || bb.y0 < min_y - border_tol
            || bb.x1 > max_x + border_tol
            || bb.y1 > max_y + border_tol
        {
            report.push(Finding {
                kind: Kind::OutOfBounds,
                message: format!(
                    "Out-of-bounds: {} @({:.1}, {:.1}) extends to [{:.1}..{:.1}, {:.1}..{:.1}] outside {} drawing border [{:.1}..{:.1}, {:.1}..{:.1}]",
                    sym.ref_name, sym.at.0, sym.at.1, bb.x0, bb.x1, bb.y0, bb.y1, paper_name, min_x, max_x, min_y, max_y
                ),
                refs: vec![sym.ref_name.clone()],
            });
        }
    }
    for lbl in &labels {
        let bb = lbl.bb;
        if bb.x0 < min_x - border_tol
            || bb.y0 < min_y - border_tol
            || bb.x1 > max_x + border_tol
            || bb.y1 > max_y + border_tol
        {
            report.push(Finding {
                kind: Kind::OutOfBounds,
                message: format!(
                    "Out-of-bounds: {} \"{}\" @({:.1}, {:.1}) extends to [{:.1}..{:.1}, {:.1}..{:.1}] outside {} drawing border [{:.1}..{:.1}, {:.1}..{:.1}]",
                    lbl.kind.as_str(), lbl.text, lbl.at.0, lbl.at.1, bb.x0, bb.x1, bb.y0, bb.y1, paper_name, min_x, max_x, min_y, max_y
                ),
                refs: vec![lbl.text.clone()],
            });
        }
    }
    for txt in &texts {
        if !txt.is_free_note {
            continue;
        }
        let bb = txt.bb;
        if bb.x0 < min_x - border_tol
            || bb.y0 < min_y - border_tol
            || bb.x1 > max_x + border_tol
            || bb.y1 > max_y + border_tol
        {
            report.push(Finding {
                kind: Kind::OutOfBounds,
                message: format!(
                    "Out-of-bounds: {} @({:.1}, {:.1}) extends to [{:.1}..{:.1}, {:.1}..{:.1}] outside {} drawing border [{:.1}..{:.1}, {:.1}..{:.1}]",
                    txt.desc, txt.at.0, txt.at.1, bb.x0, bb.x1, bb.y0, bb.y1, paper_name, min_x, max_x, min_y, max_y
                ),
                refs: vec![],
            });
        }
    }

    // 3. Wires cutting through unrelated symbol bodies.
    let mut wire_sym_seen: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (sym_idx, sym) in symbols.iter().enumerate() {
        if sym.is_power {
            continue;
        }
        let Some(body) = sym.body_bb else { continue };
        let (bw, bh) = (body.width(), body.height());
        if bw < 0.2 || bh < 0.2 {
            continue;
        }
        let inner = body.inset((bw * 0.25).min(0.25), (bh * 0.25).min(0.25));
        for &(widx, a, b) in &wire_segs {
            if !wire_sym_seen.contains(&(sym_idx, widx))
                && !sym_owns_endpoint(sym, a)
                && !sym_owns_endpoint(sym, b)
                && segment_bbox_intersection_len(a, b, &inner) > 0.1
            {
                wire_sym_seen.insert((sym_idx, widx));
                report.push(Finding {
                    kind: Kind::WireThroughSymbol,
                    message: format!(
                        "Wire through symbol: wire ({:.1}, {:.1})->({:.1}, {:.1}) cuts through {} @({:.1}, {:.1})",
                        a.0, a.1, b.0, b.1, sym.ref_name, sym.at.0, sym.at.1
                    ),
                    refs: vec![sym.ref_name.clone()],
                });
            }
        }
    }

    // 4. Label-to-symbol and label-to-label overlaps.
    for lbl in &labels {
        for sym in &symbols {
            let Some(body) = sym.body_bb else { continue };
            let Some((ox, oy)) = lbl.bb.intersection(&body) else { continue };
            if ox > 0.15 && oy > 0.15 {
                report.push(Finding {
                    kind: Kind::LabelOverlap,
                    message: format!(
                        "Label-symbol overlap: {} \"{}\" @({:.1}, {:.1}) overlaps {} @({:.1}, {:.1})",
                        lbl.kind.as_str(), lbl.text, lbl.at.0, lbl.at.1, sym.ref_name, sym.at.0, sym.at.1
                    ),
                    refs: vec![lbl.text.clone(), sym.ref_name.clone()],
                });
            }
        }
    }
    for i in 0..labels.len() {
        for j in (i + 1)..labels.len() {
            let Some((ox, oy)) = labels[i].bb.intersection(&labels[j].bb) else { continue };
            if ox > 0.15 && oy > 0.15 {
                report.push(Finding {
                    kind: Kind::LabelOverlap,
                    message: format!(
                        "Label overlap: \"{}\" @({:.1}, {:.1}) and \"{}\" @({:.1}, {:.1})",
                        labels[i].text, labels[i].at.0, labels[i].at.1, labels[j].text, labels[j].at.0, labels[j].at.1
                    ),
                    refs: vec![labels[i].text.clone(), labels[j].text.clone()],
                });
            }
        }
    }

    // 5. Visible text overlaps (text-on-text, label-on-text, text-on-symbol-body, text-on-pin, text-on-wire).
    for i in 0..texts.len() {
        for j in (i + 1)..texts.len() {
            let Some((ox, oy)) = texts[i].bb.intersection(&texts[j].bb) else { continue };
            if ox > 0.15 && oy > 0.15 {
                let mut refs = vec![];
                if let Some(s) = texts[i].owner_sym {
                    refs.push(symbols[s].ref_name.clone());
                }
                if let Some(s) = texts[j].owner_sym {
                    if !refs.contains(&symbols[s].ref_name) {
                        refs.push(symbols[s].ref_name.clone());
                    }
                }
                report.push(Finding {
                    kind: Kind::TextOverlap,
                    message: format!(
                        "Text overlap: {} @({:.1}, {:.1}) overlaps {} @({:.1}, {:.1})",
                        texts[i].desc, texts[i].at.0, texts[i].at.1, texts[j].desc, texts[j].at.0, texts[j].at.1
                    ),
                    refs,
                });
            }
        }
    }

    for lbl in &labels {
        for txt in &texts {
            let Some((ox, oy)) = lbl.bb.intersection(&txt.bb) else { continue };
            if ox > 0.15 && oy > 0.15 {
                let mut refs = vec![lbl.text.clone()];
                if let Some(s) = txt.owner_sym {
                    refs.push(symbols[s].ref_name.clone());
                }
                report.push(Finding {
                    kind: Kind::TextOverlap,
                    message: format!(
                        "Text overlap: {} \"{}\" @({:.1}, {:.1}) overlaps {} @({:.1}, {:.1})",
                        lbl.kind.as_str(), lbl.text, lbl.at.0, lbl.at.1, txt.desc, txt.at.0, txt.at.1
                    ),
                    refs,
                });
            }
        }
    }

    let mut text_pin_seen: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut text_wire_seen: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (ti, txt) in texts.iter().enumerate() {
        let tw = txt.bb.width();
        let th = txt.bb.height();
        let txt_inner = txt.bb.inset((tw * 0.2).min(0.15), (th * 0.2).min(0.15));

        for (si, sym) in symbols.iter().enumerate() {
            let is_owner = txt.owner_sym == Some(si);
            let mut body_hit = false;
            if !is_owner {
                if let Some(body) = sym.body_bb {
                    if let Some((ox, oy)) = txt.bb.intersection(&body) {
                        if ox > 0.15 && oy > 0.15 {
                            body_hit = true;
                            report.push(Finding {
                                kind: Kind::TextOverlap,
                                message: format!(
                                    "Text overlap: {} @({:.1}, {:.1}) overlaps {} body @({:.1}, {:.1})",
                                    txt.desc, txt.at.0, txt.at.1, sym.ref_name, sym.at.0, sym.at.1
                                ),
                                refs: text_sym_refs(txt, sym, &symbols),
                            });
                        }
                    }
                }
            }
            if body_hit || text_pin_seen.contains(&(ti, si)) {
                continue;
            }
            for pin in &sym.pins {
                if pin.hidden {
                    continue;
                }
                let pin_len = (pin.body_end.0 - pin.conn.0).hypot(pin.body_end.1 - pin.conn.1);
                if pin_len <= 0.1 {
                    continue;
                }
                if let Some((t0, t1)) = segment_clip_bbox(pin.conn, pin.body_end, &txt_inner) {
                    let hit_len = (t1 - t0).max(0.0) * pin_len;
                    if hit_len <= 0.25 {
                        continue;
                    }
                    // For an owning symbol's centered Reference/Value inside its body, ignore internal pin stubs inside body_bb.
                    if is_owner {
                        if let Some(body) = sym.body_bb {
                            let mx = pin.conn.0 + (pin.body_end.0 - pin.conn.0) * ((t0 + t1) * 0.5);
                            let my = pin.conn.1 + (pin.body_end.1 - pin.conn.1) * ((t0 + t1) * 0.5);
                            if body.contains_pt(mx, my, 0.05) {
                                continue;
                            }
                        }
                    }
                    text_pin_seen.insert((ti, si));
                    report.push(Finding {
                        kind: Kind::TextOverlap,
                        message: format!(
                            "Text overlap: {} @({:.1}, {:.1}) overlaps {} pin @({:.1}, {:.1})",
                            txt.desc, txt.at.0, txt.at.1, sym.ref_name, sym.at.0, sym.at.1
                        ),
                        refs: text_sym_refs(txt, sym, &symbols),
                    });
                    break;
                }
            }
        }

        for &(widx, a, b) in &wire_segs {
            if !text_wire_seen.contains(&(ti, widx)) && segment_bbox_intersection_len(a, b, &txt_inner) > 0.3 {
                text_wire_seen.insert((ti, widx));
                let refs = txt.owner_sym.map(|s| vec![symbols[s].ref_name.clone()]).unwrap_or_default();
                report.push(Finding {
                    kind: Kind::TextOverlap,
                    message: format!(
                        "Text overlap: {} @({:.1}, {:.1}) overlaps wire ({:.1}, {:.1})->({:.1}, {:.1})",
                        txt.desc, txt.at.0, txt.at.1, a.0, a.1, b.0, b.1
                    ),
                    refs,
                });
            }
        }
    }

    report
}

/// Check all `.kicad_sch` sheet texts in a schematic hierarchy, keeping each sheet independent.
pub fn check_sheets(texts: &[String]) -> Report {
    let mut out = Report::default();
    for t in texts {
        out.merge(check_sheet(t));
    }
    out
}

fn text_sym_refs(txt: &TextGeom, sym: &SymGeom, symbols: &[SymGeom]) -> Vec<String> {
    let mut refs = vec![];
    if let Some(owner) = txt.owner_sym {
        refs.push(symbols[owner].ref_name.clone());
    }
    if !refs.contains(&sym.ref_name) {
        refs.push(sym.ref_name.clone());
    }
    refs
}

fn sym_owns_endpoint(sym: &SymGeom, pt: (f64, f64)) -> bool {
    sym.pins
        .iter()
        .any(|p| close_pt(pt, p.conn, 0.15) || close_pt(pt, p.body_end, 0.15))
}

fn is_benign_power_pair(a: &SymGeom, b: &SymGeom, raw_a: BBox, raw_b: BBox) -> bool {
    if a.is_power && b.is_power {
        if a.is_pwr_flag || b.is_pwr_flag {
            return power_pins_coincide(a, b, 0.2);
        }
        return false;
    }
    let (pwr, other, pwr_raw, other_raw) = if a.is_power && !b.is_power {
        (a, b, raw_a, raw_b)
    } else if b.is_power && !a.is_power {
        (b, a, raw_b, raw_a)
    } else {
        return false;
    };
    let pwr_attached = other.pins.iter().any(|op| {
        close_pt(pwr.at, op.conn, 0.2)
            || pwr.pins.iter().any(|pp| close_pt(pp.conn, op.conn, 0.2))
    });
    if !pwr_attached {
        return false;
    }
    let (cx, cy) = pwr_raw.center();
    !other_raw.contains_pt(cx, cy, 0.05)
}

fn power_pins_coincide(a: &SymGeom, b: &SymGeom, tol: f64) -> bool {
    if close_pt(a.at, b.at, tol) {
        return true;
    }
    for pa in &a.pins {
        if close_pt(pa.conn, b.at, tol) || b.pins.iter().any(|pb| close_pt(pa.conn, pb.conn, tol)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn std_lib_symbols() -> &'static str {
        r##"
        (lib_symbols
            (symbol "Device:R_Small_US"
                (pin_numbers (hide yes))
                (pin_names (offset 0))
                (symbol "R_Small_US_0_1"
                    (polyline
                        (pts
                            (xy 0 2.286) (xy 0 2.032) (xy 0.762 1.778) (xy -0.762 1.27)
                            (xy 0.762 0.762) (xy -0.762 0.254) (xy 0.762 -0.254) (xy -0.762 -0.762)
                            (xy 0.762 -1.27) (xy -0.762 -1.778) (xy 0 -2.032) (xy 0 -2.286)
                        )
                    )
                )
                (symbol "R_Small_US_1_1"
                    (pin passive line (at 0 3.81 270) (length 1.524) (name "~") (number "1"))
                    (pin passive line (at 0 -3.81 90) (length 1.524) (name "~") (number "2"))
                )
            )
            (symbol "Device:R_Alias"
                (extends "Device:R_Small_US")
            )
            (symbol "Device:C_Small"
                (pin_numbers (hide yes))
                (pin_names (offset 0.254))
                (symbol "C_Small_0_1"
                    (polyline (pts (xy -1.524 0.508) (xy 1.524 0.508)))
                    (polyline (pts (xy -1.524 -0.508) (xy 1.524 -0.508)))
                )
                (symbol "C_Small_1_1"
                    (pin passive line (at 0 2.54 270) (length 2.032) (name "~") (number "1"))
                    (pin passive line (at 0 -2.54 90) (length 2.032) (name "~") (number "2"))
                )
            )
            (symbol "Custom:IC_U"
                (symbol "IC_U_0_1"
                    (rectangle (start -5.08 5.08) (end 5.08 -5.08))
                )
                (symbol "IC_U_1_1"
                    (pin power_in line (at 0 7.62 270) (length 2.54) (name "VCC") (number "1"))
                    (pin power_in line (at 0 -7.62 90) (length 2.54) (name "GND") (number "2"))
                    (pin input line (at -7.62 0 0) (length 2.54) (name "IN") (number "3"))
                    (pin output line (at 7.62 0 180) (length 2.54) (name "OUT") (number "4"))
                )
            )
            (symbol "Custom:DualGate"
                (symbol "DualGate_1_1"
                    (rectangle (start -2.54 2.54) (end 2.54 -2.54))
                    (pin input line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
                    (pin output line (at 5.08 0 180) (length 2.54) (name "Y") (number "2"))
                )
                (symbol "DualGate_2_1"
                    (rectangle (start -2.54 2.54) (end 2.54 -2.54))
                    (pin input line (at -5.08 0 0) (length 2.54) (name "A") (number "3"))
                    (pin output line (at 5.08 0 180) (length 2.54) (name "Y") (number "4"))
                )
            )
            (symbol "Custom:ArcCircle"
                (symbol "ArcCircle_0_1"
                    (circle (center 0 0) (radius 3.0))
                    (arc (start -3 0) (mid 0 4) (end 3 0))
                )
                (symbol "ArcCircle_1_1"
                    (pin passive line (at -5.08 0 0) (length 2.08) (name "1") (number "1"))
                )
            )
            (symbol "power:GND"
                (power)
                (symbol "GND_0_1"
                    (polyline (pts (xy 0 0) (xy 0 -1.27) (xy 1.27 -1.27) (xy 0 -2.54) (xy -1.27 -1.27) (xy 0 -1.27)))
                )
                (symbol "GND_1_1"
                    (pin power_in line (at 0 0 270) (length 0) (hide yes) (name "GND") (number "1"))
                )
            )
            (symbol "power:+3V3"
                (power)
                (symbol "+3V3_0_1"
                    (polyline (pts (xy -0.762 1.27) (xy 0 2.54)))
                    (polyline (pts (xy 0 2.54) (xy 0.762 1.27)))
                    (polyline (pts (xy 0 0) (xy 0 2.54)))
                )
                (symbol "+3V3_1_1"
                    (pin power_in line (at 0 0 90) (length 0) (hide yes) (name "+3V3") (number "1"))
                )
            )
            (symbol "power:PWR_FLAG"
                (power)
                (symbol "PWR_FLAG_0_1"
                    (polyline (pts (xy 0 0) (xy 0 1.27) (xy -1.016 1.778) (xy 0 2.286) (xy 1.016 1.778) (xy 0 1.27)))
                )
                (symbol "PWR_FLAG_1_1"
                    (pin power_out line (at 0 0 90) (length 0) (hide yes) (name "pwr") (number "1"))
                )
            )
        )"##
    }

    #[test]
    fn clean_schematic_has_zero_findings() {
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            (rectangle (start 40 35) (end 140 100))
            (text "CORE BLOCK" (at 44 40 0) (effects (font (size 1.5 1.5) (bold yes))))
            (symbol (lib_id "Custom:IC_U") (at 70 65 0) (unit 1)
                (property "Reference" "U1" (at 67 63 0) (effects (font (size 1.27 1.27))))
                (property "Value" "REG" (at 70 66 0) (effects (font (size 1.27 1.27))))
            )
            (symbol (lib_id "power:+3V3") (at 70 57.38 0) (unit 1)
                (property "Reference" "#PWR01" (at 70 60 0) (effects (font (size 1.27 1.27)) (hide yes)))
                (property "Value" "+3V3" (at 70 53.5 0) (effects (font (size 1.27 1.27))))
            )
            (symbol (lib_id "power:GND") (at 70 72.62 0) (unit 1)
                (property "Reference" "#PWR02" (at 70 70 0) (effects (font (size 1.27 1.27)) (hide yes)))
                (property "Value" "GND" (at 70 77.2 0) (effects (font (size 1.27 1.27))))
            )
            (symbol (lib_id "Device:R_Small_US") (at 95 65 90) (unit 1)
                (property "Reference" "R1" (at 95 61.5 0) (effects (font (size 1.27 1.27))))
                (property "Value" "10k" (at 95 68.5 0) (effects (font (size 1.27 1.27))))
            )
            (symbol (lib_id "Device:C_Small") (at 115 65 0) (unit 1)
                (property "Reference" "C1" (at 119 63.5 0) (effects (font (size 1.27 1.27)) (justify left)))
                (property "Value" "100nF" (at 119 66.5 0) (effects (font (size 1.27 1.27)) (justify left)))
            )
            (wire (pts (xy 77.62 65) (xy 91.19 65)))
            (wire (pts (xy 98.81 65) (xy 115 62.46)))
            (wire (pts (xy 115 67.54) (xy 115 72.62) (xy 70 72.62)))
            (label "OUT_SIG" (at 125 62.46 0) (effects (font (size 1.27 1.27)) (justify left bottom)))
            (wire (pts (xy 115 62.46) (xy 125 62.46)))
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert!(r.is_empty(), "expected clean schematic, got: {:?}", r.findings);
    }

    #[test]
    fn symbol_body_overlap_with_rotation_mirror_and_extends() {
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            (symbol (lib_id "Custom:IC_U") (at 80 80 90) (unit 1)
                (property "Reference" "U1" (at 80 72 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            (symbol (lib_id "Device:R_Alias") (at 82 80 0) (mirror x) (unit 1)
                (property "Reference" "R1" (at 82 75 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            (symbol (lib_id "Custom:ArcCircle") (at 120 80 0) (unit 1)
                (property "Reference" "D1" (at 120 74 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            (symbol (lib_id "Custom:DualGate") (at 123 77 0) (unit 2)
                (property "Reference" "U2" (at 123 72 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert_eq!(r.symbol_overlaps, 2, "expected 2 symbol overlaps: {:?}", r.findings);
        assert!(r.findings.iter().any(|f| f.kind == Kind::SymbolOverlap && f.refs == vec!["U1", "R1"]));
        assert!(r.findings.iter().any(|f| f.kind == Kind::SymbolOverlap && f.refs == vec!["D1", "U2B"]));
    }

    #[test]
    fn benign_power_symbol_attachments_ignored_while_inward_power_flagged() {
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            (symbol (lib_id "Custom:IC_U") (at 80 80 0) (unit 1)
                (property "Reference" "U1" (at 80 80 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; Benign: GND attached to bottom pin (80, 87.62) pointing down away from IC body
            (symbol (lib_id "power:GND") (at 80 87.62 0) (unit 1)
                (property "Reference" "#PWR01" (at 80 90 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; Benign: PWR_FLAG attached to the same GND pin
            (symbol (lib_id "power:PWR_FLAG") (at 80 87.62 0) (unit 1)
                (property "Reference" "#FLG01" (at 80 90 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; Bad: +3V3 rotated 180 degrees pointing DOWN into U1's body (y = 73.5..76.04 overlaps U1 y = 74.92..85.08)
            (symbol (lib_id "power:+3V3") (at 80 73.5 180) (unit 1)
                (property "Reference" "#PWR02" (at 80 70 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert_eq!(r.symbol_overlaps, 1, "only inward power symbol should overlap: {:?}", r.findings);
        assert!(r.findings[0].message.contains("U1") && r.findings[0].message.contains("#PWR02"));
    }

    #[test]
    fn out_of_page_border_placements() {
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            ;; Negative X / near left border (< 12mm)
            (symbol (lib_id "Custom:IC_U") (at 10 50 0) (unit 1)
                (property "Reference" "U1" (at 10 50 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; Past right border on A4 (297 - 12 = 285)
            (symbol (lib_id "Device:R_Small_US") (at 286 100 0) (unit 1)
                (property "Reference" "R1" (at 286 100 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; Label extending past bottom border (210 - 12 = 198)
            (global_label "TOO_LOW" (at 100 198 0) (shape input) (effects (font (size 1.27 1.27))))
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert_eq!(r.out_of_bounds, 3, "expected 3 out-of-bounds findings: {:?}", r.findings);
        assert!(r.findings.iter().any(|f| f.refs == vec!["U1"]));
        assert!(r.findings.iter().any(|f| f.refs == vec!["R1"]));
        assert!(r.findings.iter().any(|f| f.refs == vec!["TOO_LOW"]));

        // Portrait USLetter: width = 215.9, height = 279.4, margin = 12.0 -> valid at (190, 250)
        let portrait_ok = format!(
            r##"(kicad_sch
            (paper "USLetter" portrait)
            {}
            (symbol (lib_id "Device:R_Small_US") (at 190 250 0) (unit 1)
                (property "Reference" "R1" (at 193 250 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
        )"##,
            std_lib_symbols()
        );
        assert!(check_sheet(&portrait_ok).is_empty());
    }

    #[test]
    fn label_symbol_and_label_label_overlaps() {
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            (symbol (lib_id "Custom:IC_U") (at 80 80 0) (unit 1)
                (property "Reference" "U1" (at 80 80 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; Local label placed directly inside U1 body
            (label "INSIDE_IC" (at 77 80 0) (effects (font (size 1.27 1.27)) (justify left bottom)))
            ;; Two colliding global labels stacked too tightly (1.2mm apart, height ~2.53mm)
            (global_label "SPI_MOSI" (at 130 80 0) (shape input) (effects (font (size 1.27 1.27))))
            (global_label "SPI_MISO" (at 130 81.2 0) (shape output) (effects (font (size 1.27 1.27))))
            ;; Properly pitched 2.54mm apart 50mil global label must NOT collide with SPI_MISO
            (global_label "SPI_CLK" (at 130 83.74 0) (shape input) (effects (font (size 1.27 1.27))))
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert_eq!(r.label_overlaps, 2, "expected 1 label-symbol and 1 label-label overlap: {:?}", r.findings);
        assert!(r.findings.iter().any(|f| f.message.contains("Label-symbol overlap") && f.message.contains("INSIDE_IC") && f.message.contains("U1")));
        assert!(r.findings.iter().any(|f| f.message.contains("Label overlap") && f.message.contains("SPI_MOSI") && f.message.contains("SPI_MISO")));
        assert!(!r.findings.iter().any(|f| f.message.contains("SPI_CLK")));
    }

    #[test]
    fn wire_cutting_through_unrelated_symbol_body() {
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            (symbol (lib_id "Custom:IC_U") (at 80 80 0) (unit 1)
                (property "Reference" "U1" (at 80 80 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; Bad: wire cuts straight horizontally across U1's body without ending at any U1 pin
            (wire (pts (xy 60 82) (xy 100 82)))
            ;; Good: wire ends at U1's own left pin (72.38, 80)
            (wire (pts (xy 60 80) (xy 72.38 80)))
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert_eq!(r.wire_through_symbol, 1, "expected 1 wire-through-symbol: {:?}", r.findings);
        assert!(r.findings[0].message.contains("U1") && r.findings[0].message.contains("60.0, 82.0"));
    }

    #[test]
    fn text_on_text_text_on_symbol_text_on_label_and_text_on_wire_overlaps() {
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            ;; U1 with benign centered Value inside its own body (must NOT trigger text-on-own-body or internal pin)
            (symbol (lib_id "Custom:IC_U") (at 80 80 0) (unit 1)
                (property "Reference" "U1" (at 77 73 0) (effects (font (size 1.27 1.27))))
                (property "Value" "MCU" (at 80 80 0) (effects (font (size 1.27 1.27))))
                ;; Hidden property at colliding coords must be ignored
                (property "Footprint" "Package_QFP:LQFP-48" (at 110 80 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            ;; R1's visible Reference collides with R2's visible Reference; R1's visible Value collides with U1's body
            (symbol (lib_id "Device:R_Small_US") (at 110 80 0) (unit 1)
                (property "Reference" "R1" (at 110 77 0) (effects (font (size 1.27 1.27))))
                (property "Value" "10k" (at 82 77 0) (effects (font (size 1.27 1.27))))
            )
            (symbol (lib_id "Device:R_Small_US") (at 125 80 0) (unit 1)
                (property "Reference" "R2" (at 110.2 77 0) (effects (font (size 1.27 1.27))))
                (property "Value" "4k7" (at 128 80 0) (effects (font (size 1.27 1.27))))
            )
            ;; Label overlapping R2's visible Value text
            (label "ALERT_N" (at 127 80.5 0) (effects (font (size 1.27 1.27)) (justify left bottom)))
            ;; Wire passing straight through R1's visible Reference text
            (wire (pts (xy 105 77) (xy 116 77)))
            ;; Free note text colliding with another free text_box
            (text "POWER RAIL NOTE" (at 150 60 0) (effects (font (size 1.27 1.27))))
            (text_box "REGULATOR NOTES" (at 152 58 0) (size 15 6) (effects (font (size 1.27 1.27))))
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert!(r.text_overlaps >= 5, "expected >= 5 text overlap findings, got {}: {:?}", r.text_overlaps, r.findings);
        assert!(r.findings.iter().any(|f| f.kind == Kind::TextOverlap && f.message.contains("R1 ref") && f.message.contains("R2 ref")), "{:?}", r.findings);
        assert!(r.findings.iter().any(|f| f.kind == Kind::TextOverlap && f.message.contains("R1 value") && f.message.contains("U1 body")), "{:?}", r.findings);
        assert!(r.findings.iter().any(|f| f.kind == Kind::TextOverlap && f.message.contains("ALERT_N") && f.message.contains("R2 value")), "{:?}", r.findings);
        assert!(r.findings.iter().any(|f| f.kind == Kind::TextOverlap && f.message.contains("R1 ref") && f.message.contains("wire")), "{:?}", r.findings);
        assert!(r.findings.iter().any(|f| f.kind == Kind::TextOverlap && f.message.contains("POWER RAIL NOTE") && f.message.contains("REGULATOR NOTES")), "{:?}", r.findings);
        assert!(!r.findings.iter().any(|f| f.message.contains("Footprint")), "hidden property must be skipped: {:?}", r.findings);
        assert!(!r.findings.iter().any(|f| f.message.contains("U1 value") && f.message.contains("U1 body")), "benign centered Value inside own body must not warn: {:?}", r.findings);
    }

    #[test]
    fn real_world_overlapping_schematic_and_capping() {
        let mut syms = String::new();
        for i in 0..8 {
            let x = 60.0 + (i as f64) * 1.5;
            syms.push_str(&format!(
                r#"(symbol (lib_id "Custom:IC_U") (at {x} 80 0) (unit 1)
                    (property "Reference" "U{}" (at {x} 80 0) (effects (font (size 1.27 1.27))))
                )"#,
                i + 1
            ));
        }
        let sch = format!(
            r##"(kicad_sch
            (paper "A4")
            {}
            {syms}
            (symbol (lib_id "Device:R_Small_US") (at 5 50 0) (unit 1)
                (property "Reference" "R99" (at 5 50 0) (effects (font (size 1.27 1.27)) (hide yes)))
            )
            (label "LBL_IN_IC" (at 61 80 0) (effects (font (size 1.27 1.27))))
            (wire (pts (xy 50 81) (xy 90 81)))
        )"##,
            std_lib_symbols()
        );
        let r = check_sheet(&sch);
        assert!(r.total() > MAX_FINDINGS, "expected > {} findings, got {}", MAX_FINDINGS, r.total());
        let lines = r.warning_lines(MAX_FINDINGS);
        assert_eq!(lines.len(), MAX_FINDINGS + 1, "12 capped lines + summary tail: {lines:?}");
        assert!(lines.last().unwrap().contains("more schematic geometry issue(s)"));

        let j = r.to_json(MAX_FINDINGS).expect("json report");
        assert_eq!(j["shown"], MAX_FINDINGS);
        assert_eq!(j["total"], r.total());
        assert!(j["counts"]["symbol_overlaps"].as_u64().unwrap() > 0);
        assert!(j["counts"]["out_of_bounds"].as_u64().unwrap() > 0);
        assert!(j["counts"]["label_overlaps"].as_u64().unwrap() > 0);
        assert!(j["counts"]["wire_through_symbol"].as_u64().unwrap() > 0);
        assert!(j["counts"]["text_overlaps"].as_u64().unwrap() > 0);
    }

    #[test]
    fn real_kicad_fixture_rectifier_sanity() {
        let rectifier = include_str!("../../../../../test/files/fixtures/plot/rectifier.kicad_sch");
        let r = check_sheet(rectifier);
        assert_eq!(r.symbol_overlaps, 0, "rectifier should have 0 symbol overlaps: {:?}", r.findings);
        assert_eq!(r.out_of_bounds, 0, "rectifier should have 0 out-of-bounds: {:?}", r.findings);
        assert_eq!(r.wire_through_symbol, 0, "rectifier should have 0 wire-through-symbol: {:?}", r.findings);
        assert_eq!(r.label_overlaps, 0, "rectifier should have 0 label overlaps: {:?}", r.findings);

        let ecc83 = include_str!("../../../../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        let e = check_sheet(ecc83);
        assert_eq!(e.symbol_overlaps, 0, "ecc83-pp should have 0 symbol overlaps: {:?}", e.findings);
        assert_eq!(e.out_of_bounds, 0, "ecc83-pp should have 0 out-of-bounds: {:?}", e.findings);
        assert_eq!(e.wire_through_symbol, 0, "ecc83-pp should have 0 wire-through-symbol: {:?}", e.findings);
    }
}
