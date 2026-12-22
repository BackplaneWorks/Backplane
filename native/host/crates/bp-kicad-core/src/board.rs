//! core/board, core/pcb2d and pcb3d's text in Rust: a .kicad_pcb's top-level forms as drawable items. Each Item keeps
//! key and signature. Items are appended in the order lists hold them: a piece's place among equals in a plot depends on it.
use super::fl;
use super::sexpr::Sx;
use super::strokefont;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt { pub x: f32, pub y: f32 }
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    Seg { a: Pt, b: Pt, w: f32 },
    Line { ps: Vec<Pt>, w: f32 },
    Circ { c: Pt, r: f32, w: f32, fill: bool },
    Poly { ps: Vec<Pt>, w: f32, fill: bool },
    Tint { ps: Vec<Pt>, color: u32, alpha: u32 },
}
pub type Info = Arc<str>;
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// File color in ARGB order. Zero uses the layer or the primitive's own tint.
    pub ink: u32,
    pub key: String, pub sig: u32, pub layer: u32, pub prim: Prim, pub info: Info,
}

// Tints: a coloured box's colour and opacity packed in 21 bits, never 0
fn q5(c: u32) -> u32 { (((c & 255).wrapping_mul(31)).wrapping_add(127)) / 255 }
fn e5(q: u32) -> u32 { (q.wrapping_mul(255).wrapping_add(15)) / 31 }
fn q6(a: u32) -> u32 { ((a.wrapping_mul(63).wrapping_add(127)) / 255).min(63).max(1) }
fn e6(q: u32) -> u32 { (q.wrapping_mul(255).wrapping_add(31)) / 63 }
pub fn tint_code(color: u32, alpha: u32) -> u32 { (q5(color >> 16) << 16) | (q5(color >> 8) << 11) | (q5(color) << 6) | q6(alpha.min(255)) }
pub fn tint_color(k: u32) -> u32 { (e5((k >> 16) & 31) << 16) | (e5((k >> 11) & 31) << 8) | e5((k >> 6) & 31) }
pub fn tint_alpha(k: u32) -> u32 { e6(k & 63) }
/// Tint.of: a filled polygon in a colour as viewers draw it
pub fn tint_of(ps: Vec<Pt>, color: u32, alpha: u32) -> Prim { let k = tint_code(color, alpha); Prim::Tint { ps, color: tint_color(k), alpha: tint_alpha(k) } }

/// a footprint's placement: origin and rotation, its sine and cosine worked once
#[derive(Clone, Copy, Debug)]
pub struct Place { pub x: f32, pub y: f32, pub c: f32, pub s: f32 }
impl Place {
    pub fn new(x: f32, y: f32, a: f32) -> Place { Place { x, y, c: fl::cos(a), s: fl::sin(a) } }
    pub fn at(&self, p: Pt) -> Pt { Pt { x: (p.x * self.c + p.y * self.s) + self.x, y: (p.y * self.c - p.x * self.s) + self.y } }
}
pub fn rad(deg: f32) -> f32 { deg * (fl::PI / 180.0) }
/// Geo.rot
pub fn rot(p: Pt, a: f32) -> Pt { let (c, s) = (fl::cos(a), fl::sin(a)); Pt { x: p.x * c + p.y * s, y: p.y * c - p.x * s } }
pub fn pt(x: &Sx) -> Pt { Pt { x: x.f(0), y: x.f(1) } }
pub fn at(x: &Sx, name: &str) -> Pt { pt(x.get(name)) }

// Arcs
fn norm(x: f32) -> f32 { let tau = 2.0 * fl::PI; x - tau * (x / tau).floor() }
#[allow(clippy::too_many_arguments)]
fn sweep(ux: f32, uy: f32, ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> Vec<Pt> {
    let a0 = fl::atan2(ay - uy, ax - ux);
    let s1 = norm(fl::atan2(cy - uy, cx - ux) - a0);
    let sm = norm(fl::atan2(by - uy, bx - ux) - a0);
    let r = fl::hypot(ax - ux, ay - uy);
    let sw = if sm < s1 { s1 } else { s1 - 2.0 * fl::PI };
    (0..=24u32).map(|i| { let a = a0 + sw * (i as f32 / 24.0); Pt { x: ux + r * fl::cos(a), y: uy + r * fl::sin(a) } }).collect()
}
/// Arc.points: points along the circle through a, b, c from a to c (b decides the way)
pub fn arc_points(a: Pt, b: Pt, c: Pt) -> Vec<Pt> {
    let d = 2.0 * ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x));
    if d.abs() < 0.000001 { return vec![a, c] }
    let (px, py, qx, qy) = (b.x - a.x, b.y - a.y, c.x - a.x, c.y - a.y);
    let (p2, q2) = (px * px + py * py, qx * qx + qy * qy);
    sweep(a.x + (qy * p2 - py * q2) / d, a.y + (px * q2 - qx * p2) / d, a.x, a.y, b.x, b.y, c.x, c.y)
}

const LAYERS: [&str; 25] = ["B.Fab", "B.CrtYd", "B.Paste", "B.SilkS", "B.Mask", "B.Cu", "In6.Cu", "In5.Cu", "In4.Cu", "In3.Cu", "In2.Cu", "In1.Cu", "F.Cu", "*.Cu", "F.Mask", "F.Paste", "F.SilkS", "F.CrtYd", "F.Fab", "Dwgs.User", "Cmts.User", "Margin", "Edge.Cuts", "via", "hole"];
/// Layer.id: a layer's paint index (unknown layers draw with Dwgs.User)
pub fn layer_id(s: &str) -> u32 { LAYERS.iter().position(|n| *n == s).map(|i| i as u32).unwrap_or(19) }
pub const EDGE: u32 = 22;

fn width(x: &Sx) -> f32 { let w = x.get("width").f(0); if w > 0.0 { w } else { x.get("stroke").get("width").f(0) } }
fn filled(x: &Sx) -> bool { let f = x.get("fill").arg(0); f == "yes" || f == "solid" }
/// Board.key: the uuid, else the tstamp, else the fallback
pub fn key(x: &Sx, fallback: impl FnOnce() -> String) -> String {
    let u = x.attr("uuid"); if !u.is_empty() { return u.to_string() }
    let t = x.attr("tstamp"); if !t.is_empty() { return t.to_string() }
    fallback()
}
fn pts(xs: &[Sx], pl: &Place) -> Vec<Pt> {
    let mut o = Vec::with_capacity(xs.len());
    for x in xs {
        match x.name() {
            "xy" => o.push(pl.at(pt(x))),
            "arc" => {
                let v = arc_points(pl.at(at(x, "start")), pl.at(at(x, "mid")), pl.at(at(x, "end")));
                for (i, p) in v.into_iter().enumerate() {
                    if i == 0 && o.last().is_some_and(|l| (l.x - p.x).abs() < 1e-4 && (l.y - p.y).abs() < 1e-4) { continue; }
                    o.push(p);
                }
            }
            _ => {}
        }
    }
    o
}
/// Ensure a filled polygon ring has positive signed area (clockwise in KiCad's Y-down frame)
/// using origin-shifted f64 shoelace accumulation so large board coordinates never cancel.
/// Reversing a KiCad fractured ring (outer boundary + zero-width bridge holes) preserves holes
/// while ensuring overlapping pads, teardrops, and pours always union under nonzero fill.
pub fn normalize_winding(ps: &mut [Pt]) {
    if ps.len() < 3 { return; }
    let (x0, y0) = (ps[0].x as f64, ps[0].y as f64);
    let mut area2 = 0.0f64;
    for i in 0..ps.len() {
        let j = (i + 1) % ps.len();
        area2 += (ps[i].x as f64 - x0) * (ps[j].y as f64 - y0) - (ps[j].x as f64 - x0) * (ps[i].y as f64 - y0);
    }
    if area2 < 0.0 { ps.reverse(); }
}
fn dist(a: Pt, b: Pt) -> f32 { fl::hypot(b.x - a.x, b.y - a.y) }
fn rect(a: Pt, b: Pt, pl: &Place) -> Vec<Pt> { vec![pl.at(a), pl.at(Pt { x: b.x, y: a.y }), pl.at(b), pl.at(Pt { x: a.x, y: b.y })] }

/// Info.kv
pub fn kv(k: &str, v: &str) -> String { if v.is_empty() { String::new() } else { format!(";{k}={v}") } }
fn net<'s>(x: &'s Sx) -> &'s str { let n = x.get("net"); let name = n.arg(1); if name.is_empty() { n.arg(0) } else { name } }
fn info_graphic(name: &str, x: &Sx, ctx: &str) -> Info {
    let n = if name == "segment" || name == "arc" { "track" } else { name };
    Arc::from(format!("{n}{}{}{}{ctx}", kv("net", net(x)), kv("layer", x.attr("layer")), kv("width", &fl::show(width(x)))))
}
/// Info.prop: a footprint property ("Reference", "Value")
pub fn prop<'s>(x: &'s Sx, k: &str) -> &'s str { x.args().iter().find(|c| c.name() == "property" && c.arg(0) == k).map(|c| c.arg(1)).unwrap_or("") }
fn fp_text_val<'s>(x: &'s Sx, kind: &str) -> &'s str { x.args().iter().find(|c| c.name() == "fp_text" && c.arg(0) == kind).map(|c| c.arg(1)).unwrap_or("") }
fn fp_ref_val<'s>(x: &'s Sx) -> (&'s str, &'s str) {
    let r = prop(x, "Reference"); let v = prop(x, "Value");
    (if r.is_empty() { fp_text_val(x, "reference") } else { r }, if v.is_empty() { fp_text_val(x, "value") } else { v })
}
fn info_footprint(x: &Sx) -> String { let (r, v) = fp_ref_val(x); format!("{}{}{}{}", kv("ref", r), kv("value", v), kv("footprint", x.arg(0)), part_kv(x)) }
/// Field names a part number goes by (case aside), as the BOM reads them (kicad/bom.rs).
const MPN_FIELDS: [&str; 9] = ["mpn", "manufacturer_part_number", "manufacturer part number", "mfr pn", "pn", "mfr part number", "mfr. part #", "part number", "partnumber"];
const LCSC_FIELDS: [&str; 6] = ["lcsc", "lcsc part", "lcsc part #", "lcsc part number", "jlcpcb part #", "jlc part"];
/// A part's own numbers for its card: `;mpn=`, `;lcsc=` and `;datasheet=` (a web address only; KiCad's "~" and file paths are left out),
/// from a footprint's or a symbol's properties. A value with the info's separators in it is left out rather than cut.
pub fn part_kv(x: &Sx) -> String {
    // the first of its names with a value (an empty field or KiCad's "~" is no value)
    let named = |names: &[&str]| x.args().iter().filter(|c| c.name() == "property" && names.iter().any(|n| c.arg(0).eq_ignore_ascii_case(n))).map(|c| c.arg(1).trim()).find(|v| !v.is_empty() && *v != "~").unwrap_or("");
    fn clean(v: &str) -> &str { if v.contains([';', '\0', '\u{1}', '\n', '\r']) { "" } else { v } }
    let ds = prop(x, "Datasheet").trim();
    let web = (ds.starts_with("https://") || ds.starts_with("http://")) && !ds.contains(char::is_whitespace);
    format!("{}{}{}", kv("mpn", clean(named(&MPN_FIELDS))), kv("lcsc", clean(named(&LCSC_FIELDS))), kv("datasheet", if web { clean(ds) } else { "" }))
}

/// Board.kind: "gr_line" -> 0 line, ... "poly" 4; "segment" 0, "arc" 1; anything else 9
fn kind(name: &str) -> u8 {
    if name.starts_with("gr_") || name.starts_with("fp_") { match &name[3..] { "line" => 0, "arc" => 1, "circle" => 2, "rect" => 3, "poly" => 4, _ => 9 } }
    else if name == "segment" { 0 } else if name == "arc" { 1 } else { 9 }
}
fn graphic(out: &mut Vec<Item>, x: &Sx, key: String, sig: u32, pl: &Place, ctx: &str) {
    let Some(prim) = prim_of(x, pl) else { return };
    out.push(Item { ink: 0, key, sig, layer: layer_id(x.attr("layer")), prim, info: info_graphic(x.name(), x, ctx) });
}
/// A drawing's shape (a line, arc, circle, rectangle or polygon: gr_, fp_, or a custom pad's primitive) placed by `pl`; None for others.
fn prim_of(x: &Sx, pl: &Place) -> Option<Prim> {
    Some(match kind(x.name()) {
        0 => Prim::Seg { a: pl.at(at(x, "start")), b: pl.at(at(x, "end")), w: width(x) },
        1 => Prim::Line { ps: arc_points(pl.at(at(x, "start")), pl.at(at(x, "mid")), pl.at(at(x, "end"))), w: width(x) },
        2 => Prim::Circ { c: pl.at(at(x, "center")), r: dist(at(x, "center"), at(x, "end")), w: width(x), fill: filled(x) },
        3 => { let fill = filled(x); let mut ps = rect(at(x, "start"), at(x, "end"), pl); if fill { normalize_winding(&mut ps); } Prim::Poly { ps, w: width(x), fill } }
        4 => { let fill = filled(x); let mut ps = pts(x.get("pts").args(), pl); if fill { normalize_winding(&mut ps); } Prim::Poly { ps, w: width(x), fill } }
        _ => return None,
    })
}
fn via(out: &mut Vec<Item>, x: &Sx, key: String, sig: u32) {
    let c = at(x, "at");
    let info: Info = Arc::from(format!("via{}{}{}", kv("net", net(x)), kv("size", x.get("size").arg(0)), kv("drill", x.get("drill").arg(0))));
    let hole = format!("{key}/h");
    out.push(Item { ink: 0, key, sig, layer: 23, prim: Prim::Circ { c, r: x.get("size").f(0) / 2.0, w: 0.0, fill: true }, info: info.clone() });
    out.push(Item { ink: 0, key: hole, sig, layer: 24, prim: Prim::Circ { c, r: x.get("drill").f(0) / 2.0, w: 0.0, fill: true }, info });
}
fn pad(out: &mut Vec<Item>, x: &Sx, key: String, sig: u32, pl: &Place, ctx: &str) {
    let info: Info = Arc::from(format!("pad {}{}{}{}{ctx}", x.arg(0), kv("net", net(x)), kv("type", x.arg(1)), kv("shape", x.arg(2))));
    let a = x.get("at");
    let c = pl.at(pt(a));
    let (size, shape, d) = (x.get("size"), x.arg(2), x.get("drill"));
    let (w, h, ang) = (size.f(0), size.f(1), rad(a.f(2)));
    let (dw, dh) = if d.arg(0) == "oval" { (d.f(1), d.f(2)) } else { let r = d.f(0); (r, r) };
    let hole = if dw > 0.0 && dh > 0.0 {
        let hprim = if (dw - dh).abs() <= 1e-4 {
            Prim::Circ { c, r: dw / 2.0, w: 0.0, fill: true }
        } else {
            let dfr = Place::new(c.x, c.y, ang);
            let horiz = dw >= dh;
            let (big, small) = if horiz { (dw, dh) } else { (dh, dw) };
            let half = (big - small) / 2.0;
            let (p, q) = if horiz { (Pt { x: -half, y: 0.0 }, Pt { x: half, y: 0.0 }) } else { (Pt { x: 0.0, y: -half }, Pt { x: 0.0, y: half }) };
            Prim::Seg { a: dfr.at(p), b: dfr.at(q), w: small }
        };
        Some((format!("{key}/h"), hprim))
    } else { None };
    // The dark knockout alone disappears against the canvas. Trace the drill
    // on the drawing layer, with no copper or copper offset for an NPTH.
    if x.arg(1) == "np_thru_hole" {
        if let Some((k, drill)) = hole {
            let stroke = (dw.min(dh) * 0.06).clamp(0.10, 0.20);
            let r = (dw.min(dh) + stroke) * 0.5;
            let ring = if let Prim::Seg { a, b, .. } = drill {
                let angle = fl::atan2(b.y - a.y, b.x - a.x);
                let mut ps = Vec::with_capacity(26);
                for (center, start) in [(b, angle - fl::PI * 0.5), (a, angle + fl::PI * 0.5)] {
                    for i in 0..=12 {
                        let t = start + fl::PI * i as f32 / 12.0;
                        ps.push(Pt { x: center.x + r * fl::cos(t), y: center.y + r * fl::sin(t) });
                    }
                }
                Prim::Poly { ps, w: stroke, fill: false }
            } else {
                Prim::Circ { c, r, w: stroke, fill: false }
            };
            out.push(Item { ink: 0, key, sig, layer: layer_id("Dwgs.User"), prim: ring, info: info.clone() });
            out.push(Item { ink: 0, key: k, sig, layer: 24, prim: drill, info });
        }
        return;
    }
    // KiCad serializes the copper offset inside drill. PAD::ShapePos rotates
    // it about the hole, which remains at the pad position.
    let pad_off = if d.get("offset").name().is_empty() { x.get("offset") } else { d.get("offset") };
    let pad_c = if pad_off.name().is_empty() { c } else { let o = rot(pt(pad_off), ang); Pt { x: c.x + o.x, y: c.y + o.y } };
    let fr = Place::new(pad_c.x, pad_c.y, ang);
    // a custom pad: its anchor (a circle or a rectangle, options' anchor) and its primitives, in the pad's frame, on its layer
    let layer = layer_id(x.get("layers").arg(0));
    let shape = if shape == "custom" {
        for (i, p) in x.get("primitives").args().iter().enumerate() {
            // a primitive's polygon is filled unless it says otherwise (KiCad's default for pad primitives)
            let Some(mut prim) = prim_of(p, &fr) else { continue };
            if let Prim::Poly { ps, fill, .. } = &mut prim { if p.get("fill").name().is_empty() { *fill = true; normalize_winding(ps); } }
            out.push(Item { ink: 0, key: format!("{key}/p{i}"), sig, layer, prim, info: info.clone() });
        }
        if x.get("options").get("anchor").arg(0) == "circle" { "circle" } else { "rect" }
    } else { shape };
    let prim = if shape == "circle" { Prim::Circ { c: pad_c, r: w / 2.0, w: 0.0, fill: true } }
    else if shape == "oval" {
        let horiz = w >= h;
        let (big, small) = if horiz { (w, h) } else { (h, w) };
        let half = (big - small) / 2.0;
        let (p, q) = if horiz { (Pt { x: -half, y: 0.0 }, Pt { x: half, y: 0.0 }) } else { (Pt { x: 0.0, y: -half }, Pt { x: 0.0, y: half }) };
        Prim::Seg { a: fr.at(p), b: fr.at(q), w: if horiz { h } else { w } }
    } else if shape == "roundrect" {
        let rr = x.get("roundrect_rratio").f(0);
        let ratio = if rr > 0.0 { rr.clamp(0.0, 0.5) } else { 0.25 };
        let r = w.min(h) * ratio;
        let (hw, hh) = (w / 2.0, h / 2.0);
        if r <= 1e-4 {
            Prim::Poly { ps: vec![fr.at(Pt { x: -hw, y: -hh }), fr.at(Pt { x: hw, y: -hh }), fr.at(Pt { x: hw, y: hh }), fr.at(Pt { x: -hw, y: hh })], w: 0.0, fill: true }
        } else {
            let (ix, iy) = (hw - r, hh - r);
            // 8 segments per corner (32 total) so rounded SMD pads stay smooth even at 100x macro zoom
            let segs = 8u32;
            let corners = [
                (ix, -iy, -fl::PI * 0.5, 0.0),
                (ix, iy, 0.0, fl::PI * 0.5),
                (-ix, iy, fl::PI * 0.5, fl::PI),
                (-ix, -iy, fl::PI, fl::PI * 1.5),
            ];
            let mut ps = Vec::with_capacity((segs as usize + 1) * 4);
            for (cx0, cy0, a0, a1) in corners {
                for i in 0..=segs {
                    let a = a0 + (a1 - a0) * (i as f32 / segs as f32);
                    ps.push(fr.at(Pt { x: cx0 + r * fl::cos(a), y: cy0 + r * fl::sin(a) }));
                }
            }
            Prim::Poly { ps, w: 0.0, fill: true }
        }
    } else {
        let (hw, hh) = (w / 2.0, h / 2.0);
        Prim::Poly { ps: vec![fr.at(Pt { x: -hw, y: -hh }), fr.at(Pt { x: hw, y: -hh }), fr.at(Pt { x: hw, y: hh }), fr.at(Pt { x: -hw, y: hh })], w: 0.0, fill: true }
    };
    out.push(Item { ink: 0, key, sig, layer, prim, info: info.clone() });
    if let Some((k, hprim)) = hole { out.push(Item { ink: 0, key: k, sig, layer: 24, prim: hprim, info }) }
}
/// Fp.place: 10.99 writes the footprint origin and angle as a TRS transform; its presence is authoritative.
pub fn fp_place(x: &Sx) -> Place {
    let tr = x.get("transform");
    if tr.name().is_empty() { let a = x.get("at"); Place::new(a.f(0), a.f(1), rad(a.f(2))) }
    else { let t = tr.get("translate"); Place::new(t.f(0), t.f(1), rad(fl::num(tr.attr("rotate")))) }
}
fn footprint(out: &mut Vec<Item>, x: &Sx, fp: &str, sig: u32) {
    let (pl, ctx) = (fp_place(x), info_footprint(x));
    for (i, c) in x.args().iter().enumerate() {
        let k = format!("{fp}/{}", key(c, || i.to_string()));
        if c.name() == "pad" { pad(out, c, k, sig, &pl, &ctx) } else { graphic(out, c, k, sig, &pl, &ctx) }
    }
}
fn zone(out: &mut Vec<Item>, x: &Sx, key: &str, sig: u32) {
    let nn = x.attr("net_name");
    let base = format!("zone{}", kv("net", if nn.is_empty() { net(x) } else { nn }));
    let home = Place::new(0.0, 0.0, 0.0);
    for (i, c) in x.args().iter().enumerate() {
        if c.name() == "filled_polygon" {
            let mut ps = pts(c.get("pts").args(), &home);
            normalize_winding(&mut ps);
            out.push(Item { ink: 0, key: format!("{key}/f{i}"), sig, layer: layer_id(c.attr("layer")), prim: Prim::Poly { ps, w: 0.0, fill: true }, info: Arc::from(format!("{base}{}", kv("layer", c.attr("layer")))) });
        }
    }
}

// Text
/// Sx.flag: a bare word among the arguments (hide, dnp, ...), or (name yes)
fn flag(x: &Sx, name: &str) -> bool { x.args().iter().any(|c| c.text() == name || (c.name() == name && c.arg(0) != "no")) }
fn norm_deg(a: f32) -> f32 { a - 360.0 * ((a + 179.999) / 360.0).floor() }
#[allow(clippy::too_many_arguments)]
fn draw(out: &mut Vec<Item>, s: &str, p: Pt, a: f32, x: &Sx, up: bool, key: &str, sig: u32, ctx: &str) {
    if s.is_empty() || flag(x, "hide") || flag(x.get("effects"), "hide") { return }
    let (fx, layer) = (x.get("effects"), layer_id(x.attr("layer")));
    let (font, j) = (fx.get("font"), fx.get("justify"));
    let (h, w, th) = (font.get("size").f(0), font.get("size").f(1), font.get("thickness").f(0));
    let pen = if th > 0.0 { th } else { h / 8.0 };
    let na = norm_deg(a);
    let unlock = flag(x, "unlocked") || flag(x.get("at"), "unlocked");
    let turn = up && !unlock && (na > 90.001 || na <= -89.999);
    let hj = if flag(j, "left") { 0 } else if flag(j, "right") { 2 } else { 1 };
    let vj = if flag(j, "top") { 0 } else if flag(j, "bottom") { 2 } else { 1 };
    let ang = rad(if turn { na + 180.0 } else { na });
    let info: Info = Arc::from(format!("text{}{ctx}", kv("text", s)));
    let ps = strokefont::text_full(s, p.x, p.y, h, w, pen, ang, if turn { 2u32.wrapping_sub(hj) } else { hj }, if turn { 2u32.wrapping_sub(vj) } else { vj }, flag(j, "mirror"), flag(font, "italic"));
    for (i, prim) in ps.into_iter().enumerate() { out.push(Item { ink: 0, key: format!("{key}/{i}"), sig, layer, prim, info: info.clone() }) }
}
fn text_form(out: &mut Vec<Item>, x: &Sx, key: &str, sig: u32) {
    match x.name() {
        "gr_text" => { let a = x.get("at"); draw(out, x.arg(0), pt(a), a.f(2), x, false, &format!("{key}/text"), sig, "") }
        "footprint" | "module" => {
            let (pl, (r, v), ctx) = (fp_place(x), fp_ref_val(x), info_footprint(x));
            for (i, c) in x.args().iter().enumerate() {
                if c.name() == "fp_text" || c.name() == "property" {
                    let k = format!("{key}/text/{}", self::key(c, || i.to_string()));
                    let a = c.get("at");
                    let raw = c.arg(1);
                    let expanded;
                    let s = if raw.contains("${") { expanded = raw.replace("${REFERENCE}", r).replace("${VALUE}", v); expanded.as_str() } else { raw };
                    draw(out, s, pl.at(pt(a)), a.f(2), c, true, &k, sig, &ctx);
                }
            }
        }
        _ => {}
    }
}
/// Board.hash: FNV-1a over a form's bytes, its signature
pub fn hash(bs: &[u8], mut h: u32) -> u32 { for b in bs { h = (h ^ *b as u32).wrapping_mul(16777619) } h }
pub const FNV: u32 = 2166136261;

/// Pcb2.form: the items one top-level form draws. Board.index answers 9 for gr_poly and for what it does not know alike, and form 9 draws
/// nothing, so a top-level gr_poly draws nothing here either, as in (kept for parity; reported).
pub fn form(out: &mut Vec<Item>, x: &Sx, i: usize, sig: u32) { form_named(out, x, i, sig, &Nets::new()) }
/// The board's net table (`(net 12 "GND")` at the top): a track, via or zone of a KiCad 9 file names its net by number, a pad by name.
pub type Nets = std::collections::HashMap<String, String>;
/// The net table of a board's top-level forms (only the `(net ` ones are parsed).
pub fn nets(fs: &[&[u8]]) -> Nets {
    fs.iter().filter(|f| f.starts_with(b"(net ")).map(|f| super::sexpr::parse(f)).filter(|x| !x.arg(1).is_empty()).map(|x| (x.arg(0).to_string(), x.arg(1).to_string())).collect()
}
/// `form`, with every `net=<number>` its items carry named from `nets`: a track's net is then the same word as its pads' (the cross-probe lights the whole net).
pub fn form_named(out: &mut Vec<Item>, x: &Sx, i: usize, sig: u32, nets: &Nets) {
    let from = out.len();
    form_raw(out, x, i, sig);
    if nets.is_empty() { return }
    for it in &mut out[from..] {
        let named: Option<String> = it.info.split(';').find_map(|f| f.strip_prefix("net=")).filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).and_then(|n| nets.get(n)).map(|name| {
            it.info.split(';').map(|f| if f.starts_with("net=") { format!("net={name}") } else { f.to_string() }).collect::<Vec<_>>().join(";") });
        if let Some(v) = named { it.info = Arc::from(v) }
    }
}
fn form_raw(out: &mut Vec<Item>, x: &Sx, i: usize, sig: u32) {
    let k = key(x, || format!("n{i}"));
    let name = x.name();
    match name {
        "via" => via(out, x, k.clone(), sig),
        "footprint" | "module" => footprint(out, x, &k, sig),
        "zone" => zone(out, x, &k, sig),
        "segment" | "arc" | "gr_line" | "gr_arc" | "gr_circle" | "gr_rect" | "gr_poly" => graphic(out, x, k.clone(), sig, &Place::new(0.0, 0.0, 0.0), ""),
        _ => {}
    }
    text_form(out, x, &k, sig);
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::sexpr::parse;
    // law pcb2_hidden_text_draws_nothing
    #[test] fn pcb2_hidden_text_draws_nothing() {
        for t in [&b"(gr_text \"A\" (at 1 2) (layer \"F.SilkS\") (hide yes) (effects (font (size 1 1))))"[..], b"(gr_text \"A\" (at 1 2) (layer \"F.SilkS\") (effects (font (size 1 1)) hide))", b"(gr_text \"\" (at 1 2) (layer \"F.SilkS\") (effects (font (size 1 1))))"] {
            let mut o = vec![]; form(&mut o, &parse(t), 0, 0); assert!(o.is_empty());
        }
        let mut o = vec![]; form(&mut o, &parse(b"(gr_text \"A\" (at 1 2) (layer \"F.SilkS\") (effects (font (size 1 1))))"), 0, 0); assert!(!o.is_empty());
    }
    // law fork_footprint_legacy_at: a stock file's footprint stands where its (at) says; 10.99's transform wins when present
    #[test] fn fork_footprint_legacy_at() {
        let x = parse(b"(footprint \"F\" (at 10 20 90))"); let (p, q) = (fp_place(&x), Place::new(10.0, 20.0, rad(90.0)));
        assert_eq!((p.x, p.y, p.c, p.s), (q.x, q.y, q.c, q.s));
        let x = parse(b"(footprint \"F\" (at 1 2 3) (transform (translate 0 0) (rotate 0)))"); let p = fp_place(&x); assert_eq!((p.x, p.y, p.c, p.s), (0.0, 0.0, 1.0, 0.0));
    }
    /// A tapped part's card carries its part number, LCSC number and datasheet address, under any of the names a BOM reads (issue #2581).
    #[test] fn a_parts_card_carries_its_numbers_and_datasheet() {
        let x = parse(b"(footprint \"R:R_0402\" (property \"Reference\" \"R6\") (property \"Value\" \"220k\") (property \"Datasheet\" \"https://example.com/r.pdf?x=1\") (property \"Manufacturer Part Number\" \"RC0402\") (property \"LCSC\" \"C25768\"))");
        assert_eq!(info_footprint(&x), ";ref=R6;value=220k;footprint=R:R_0402;mpn=RC0402;lcsc=C25768;datasheet=https://example.com/r.pdf?x=1");
        // KiCad's "no datasheet" (~), a file path and a value with the info's separator in it say nothing
        for ds in ["~", "${KIPRJMOD}/r.pdf", "https://a;b"] {
            let t = format!("(footprint \"F\" (property \"Reference\" \"U1\") (property \"Datasheet\" \"{ds}\") (property \"MPN\" \"A;B\"))");
            assert_eq!(info_footprint(&parse(t.as_bytes())), ";ref=U1;footprint=F", "{ds}");
        }
        // an empty or "~" field under one name gives way to a value under another
        let x = parse(b"(footprint \"F\" (property \"MPN\" \"~\") (property \"Manufacturer Part Number\" \"\") (property \"PN\" \"AP2112K\"))");
        assert_eq!(part_kv(&x), ";mpn=AP2112K");
    }
    #[test] fn a_track_names_its_net_as_its_pads_do() {
        let fs: Vec<&[u8]> = vec![b"(net 0 \"\")", b"(net 12 \"GND\")", b"(segment (start 0 0) (end 1 0) (width 0.25) (layer \"B.Cu\") (net 12) (uuid \"s\"))", b"(via (at 1 1) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net 12) (uuid \"v\"))", b"(segment (start 0 0) (end 1 0) (width 0.25) (layer \"B.Cu\") (net \"VCC\") (uuid \"t\"))"];
        let ns = nets(&fs); assert_eq!(ns.get("12").map(String::as_str), Some("GND"));
        let mut o = vec![]; for (i, f) in fs.iter().enumerate() { form_named(&mut o, &parse(f), i, 0, &ns) }
        let infos: Vec<&str> = o.iter().map(|it| &*it.info).collect();
        assert_eq!(infos, ["track;net=GND;layer=B.Cu;width=0.25", "via;net=GND;size=0.6;drill=0.3", "via;net=GND;size=0.6;drill=0.3", "track;net=VCC;layer=B.Cu;width=0.25"], "a KiCad 10 track names it already");
    }
    /// A top-level polygon (copper poured by hand, an outline drawn as one) draws as itself: fab output has it, so the board view does.
    #[test] fn a_top_level_gr_poly_draws() {
        let mut o = vec![]; form(&mut o, &parse(b"(gr_poly (pts (xy 0 0) (xy 1 1) (xy 2 0)) (stroke (width 0.1) (type solid)) (fill yes) (layer \"F.Cu\") (uuid \"p\"))"), 0, 0);
        assert_eq!(o.len(), 1); assert_eq!(o[0].layer, layer_id("F.Cu"));
        assert!(matches!(&o[0].prim, Prim::Poly { ps, fill: true, .. } if ps.len() == 3));
        assert!(o[0].info.starts_with("gr_poly"));
    }
    /// A custom pad draws its anchor and its primitives, turned and placed with the pad, on its layer.
    #[test] fn a_custom_pad_draws_its_primitives() {
        let fp = b"(footprint \"X\" (layer \"F.Cu\") (at 10 20) (property \"Reference\" \"U5\") (pad \"1\" smd custom (at 1 0 90) (size 0.5 0.5) (layers \"F.Cu\" \"F.Mask\") (options (clearance outline) (anchor circle)) (primitives (gr_poly (pts (xy 0 0) (xy 2 0) (xy 2 1) (xy 0 1)) (width 0)) (gr_line (start 0 0) (end 0 3) (width 0.2))) (uuid \"q\")))";
        let mut o = vec![]; form(&mut o, &parse(fp), 0, 0);
        let pads: Vec<&Item> = o.iter().filter(|i| i.info.starts_with("pad 1")).collect();
        assert_eq!(pads.len(), 3, "the anchor and two primitives");
        assert!(pads.iter().all(|i| i.layer == layer_id("F.Cu")));
        assert!(pads.iter().any(|i| matches!(i.prim, Prim::Circ { r, .. } if (r - 0.25).abs() < 1e-6)), "anchor circle");
        // the polygon, filled, turned with the pad (+90° CCW in KiCad's y-down frame: (2,0) -> (0,-2)) and moved to it at (11, 20)
        let poly = pads.iter().find_map(|i| match &i.prim { Prim::Poly { ps, fill: true, .. } => Some(ps.clone()), _ => None }).expect("the polygon");
        assert!((poly[0].x - 11.0).abs() < 1e-4 && (poly[0].y - 20.0).abs() < 1e-4, "{poly:?}");
        let far = poly[1]; assert!((far.x - 11.0).abs() < 1e-4 && (far.y - 18.0).abs() < 1e-4, "turned +90° CCW in Y-down: {far:?}");
    }
    #[test] fn npth_mounting_hole_draws_visible_outline_ring_and_hole_knockout() {
        let fp = b"(footprint \"MH\" (layer \"B.Cu\") (transform (translate 10 20) (rotate 0) (scale 1 1)) \
            (pad \"\" np_thru_hole circle (at 0 0) (size 2.65 2.65) (drill 2.65) (layers \"*.Cu\" \"*.Mask\") (uuid \"gp2\")))";
        let mut o = vec![]; form(&mut o, &parse(fp), 0, 0);
        assert!(o.iter().all(|i| i.layer != layer_id("*.Cu")), "NPTH must not emit fake copper");
        let ring = o.iter().find(|i| i.layer == layer_id("Dwgs.User")).expect("NPTH outline ring on Dwgs.User");
        assert!(matches!(ring.prim, Prim::Circ { c, r, w, fill: false } if (c.x - 10.0).abs() < 1e-4 && (c.y - 20.0).abs() < 1e-4 && r > 1.325 && w >= 0.10));
        let hole = o.iter().find(|i| i.layer == 24).expect("NPTH hole knockout on layer 24");
        assert!(matches!(hole.prim, Prim::Circ { r, fill: true, .. } if (r - 1.325).abs() < 1e-4));

        // Oval / slotted NPTH mounting hole draws a closed stadium outline ring + slotted drill knockout.
        let slot = b"(footprint \"Slot\" (layer \"F.Cu\") (at 5 5) \
            (pad \"\" np_thru_hole oval (at 0 0 90) (size 4.0 2.0) (drill oval 4.0 2.0 (offset 1 0)) (layers \"*.Cu\" \"*.Mask\") (uuid \"s1\")))";
        let mut os = vec![]; form(&mut os, &parse(slot), 0, 0);
        let sring = os.iter().find(|i| i.layer == layer_id("Dwgs.User")).expect("slotted NPTH ring");
        assert!(matches!(&sring.prim, Prim::Poly { ps, fill: false, .. } if ps.len() >= 24));
        let shole = os.iter().find(|i| i.layer == 24).expect("slotted NPTH hole");
        assert!(matches!(shole.prim, Prim::Seg { w, .. } if (w - 2.0).abs() < 1e-4));
        if let Prim::Poly { ps, .. } = &sring.prim {
            let extents = |f: fn(&Pt) -> f32| ps.iter().map(f).fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let (x0, x1) = extents(|p| p.x);
            let (y0, y1) = extents(|p| p.y);
            assert!((x0 - 3.94).abs() < 1e-4 && (x1 - 6.06).abs() < 1e-4);
            assert!((y0 - 2.94).abs() < 1e-4 && (y1 - 7.06).abs() < 1e-4);
        }
    }
    #[test] fn pad_rotation_offset_and_oval_drill_match_kicad_convention() {
        // 45° rect pad: KiCad positive angle turns +x toward -y (CCW on screen)
        let fp = b"(footprint \"X\" (layer \"F.Cu\") (at 0 0) (pad \"1\" smd rect (at 0 0 45) (size 4 1) (layers \"F.Cu\") (uuid \"r45\")))";
        let mut o = vec![]; form(&mut o, &parse(fp), 0, 0);
        let Prim::Poly { ps, .. } = &o[0].prim else { panic!("expected rect poly") };
        // Local corner (+2, -0.5) rotated +45° CCW in Y-down: x = 2*c - 0.5*s > 0, y = -0.5*c - 2*s < -1.5
        let c45 = std::f32::consts::FRAC_1_SQRT_2;
        assert!((ps[1].x - (2.0 * c45 - 0.5 * c45)).abs() < 1e-4 && (ps[1].y - (-0.5 * c45 - 2.0 * c45)).abs() < 1e-4, "45° rect corner: {:?}", ps[1]);

        // Through-hole pad with copper offset and oval slotted drill rotated 90°
        let slot = b"(footprint \"J\" (layer \"F.Cu\") (at 10 20) (pad \"1\" thru_hole oval (at 0 0 90) (size 2 1) (drill oval 1.6 0.8 (offset 1 0)) (layers \"*.Cu\") (uuid \"sl\")))";
        let mut o = vec![]; form(&mut o, &parse(slot), 0, 0);
        assert_eq!(o.len(), 2, "copper pad + oval drill slot");
        // Copper center shifted by rot((1, 0), +90°) = (0, -1) -> (10, 19); oval long axis along -y/+y
        let Prim::Seg { a, b, w } = o[0].prim else { panic!("expected oval copper seg") };
        assert!(((a.x + b.x) * 0.5 - 10.0).abs() < 1e-4 && ((a.y + b.y) * 0.5 - 19.0).abs() < 1e-4 && (w - 1.0).abs() < 1e-4, "copper offset: {a:?} {b:?}");
        // Oval drill slot remains at (10, 20), width 0.8, length 1.6 (half-span 0.4 along y)
        assert_eq!(o[1].layer, 24);
        let Prim::Seg { a: da, b: db, w: dw } = o[1].prim else { panic!("expected oval drill seg") };
        assert!((da.x - 10.0).abs() < 1e-4 && (db.x - 10.0).abs() < 1e-4 && ((da.y + db.y) * 0.5 - 20.0).abs() < 1e-4 && ((da.y - db.y).abs() - 0.8).abs() < 1e-4 && (dw - 0.8).abs() < 1e-4, "oval drill: {da:?} {db:?} w={dw}");
    }
    #[test] fn legacy_module_and_fp_text_expand_reference_and_value() {
        let legacy = b"(module \"R_0603\" (layer \"F.Cu\") (at 5 6) (fp_text reference \"R42\" (at 0 -1) (layer \"F.SilkS\") (effects (font (size 1 1)))) (fp_text value \"4k7\" (at 0 1) (layer \"F.Fab\") (effects (font (size 1 1)))) (fp_text user \"${REFERENCE}_${VALUE}\" (at 0 3) (layer \"F.SilkS\") (effects (font (size 1 1)))) (pad \"1\" smd rect (at 0 0) (size 1 1) (layers \"F.Cu\")))";
        let mut o = vec![]; form(&mut o, &parse(legacy), 0, 0);
        assert!(o.iter().any(|it| it.info.contains("ref=R42") && it.info.contains("value=4k7") && it.info.starts_with("pad 1")), "legacy module pad must carry ref and value metadata");
        assert!(o.iter().any(|it| it.info.contains("text=R42_4k7")), "fp_text must expand ${{REFERENCE}} and ${{VALUE}} from legacy fp_text");
    }
    #[test] fn arcs_run_from_a_to_c() {
        let ps = arc_points(Pt { x: 1.0, y: 0.0 }, Pt { x: 0.0, y: 1.0 }, Pt { x: -1.0, y: 0.0 }); assert_eq!(ps.len(), 25);
        assert!((ps[12].y - 1.0).abs() < 1e-5 && ps[12].x.abs() < 1e-5);
        assert_eq!(arc_points(Pt { x: 0.0, y: 0.0 }, Pt { x: 1.0, y: 0.0 }, Pt { x: 2.0, y: 0.0 }).len(), 2);
    }
    #[test] fn a_roundrect_pad_has_smooth_rounded_corners() {
        let fp = b"(footprint \"X\" (layer \"F.Cu\") (at 0 0) (pad \"1\" smd roundrect (at 0 0) (size 2.0 1.0) (layers \"F.Cu\") (roundrect_rratio 0.25) (uuid \"rr\")))";
        let mut o = vec![]; form(&mut o, &parse(fp), 0, 0);
        let poly = o.iter().find_map(|i| match &i.prim { Prim::Poly { ps, fill: true, .. } => Some(ps.clone()), _ => None }).expect("roundrect poly");
        assert_eq!(poly.len(), 36, "4 corners x 9 points each");
        // No vertex sits at the sharp corner (1.0, 0.5) because r = 0.25 mm trims it
        assert!(poly.iter().all(|p| !(p.x > 0.98 && p.y > 0.48)), "sharp corner must be rounded: {poly:?}");
    }
    #[test] fn teardrop_filled_polygon_normalizes_ccw_winding_and_discretizes_arcs() {
        let signed_area2 = |ps: &[Pt]| -> f64 {
            let (x0, y0) = (ps[0].x as f64, ps[0].y as f64);
            (0..ps.len()).map(|i| {
                let j = (i + 1) % ps.len();
                (ps[i].x as f64 - x0) * (ps[j].y as f64 - y0) - (ps[j].x as f64 - x0) * (ps[i].y as f64 - y0)
            }).sum()
        };
        // Real CCW KiCad teardrop zone at ~150 mm board offset (negative raw signed area in KiCad Y-down).
        let ccw_td = b"(zone (net 1) (net_name \"VBUS\") (layer \"F.Cu\") (attr (teardrop (type padvia))) (filled_polygon (layer \"F.Cu\") (pts (xy 146.86 100.495) (xy 147.16 100.495) (xy 147.46 99.917886) (xy 147.01 99.594) (xy 146.56 99.917886))))";
        let mut o = vec![]; form(&mut o, &parse(ccw_td), 0, 0);
        let Prim::Poly { ps, fill: true, .. } = &o[0].prim else { panic!("expected filled poly") };
        assert_eq!(ps.len(), 5);
        assert!(signed_area2(ps) > 0.0, "CCW teardrop must be normalized to positive signed area (CW in Y-down)");

        // Concave curved teardrop with (arc ...) segments inside (pts ...), CCW raw winding.
        let arc_td = b"(zone (net 1) (layer \"F.Cu\") (attr (teardrop (type padvia))) (filled_polygon (layer \"F.Cu\") (pts (xy 10.0 10.1) (arc (start 10.0 10.1) (mid 10.5 10.2) (end 11.0 10.6)) (xy 11.4 10.0) (arc (start 11.0 9.4) (mid 10.5 9.8) (end 10.0 9.9)))))";
        let mut o2 = vec![]; form(&mut o2, &parse(arc_td), 0, 0);
        let Prim::Poly { ps: aps, fill: true, .. } = &o2[0].prim else { panic!("expected filled poly") };
        assert!(aps.len() > 20, "arc segments inside (pts ...) must be discretized, got {}", aps.len());
        assert!(signed_area2(aps) > 0.0, "curved teardrop must have positive signed area");

        // Fractured copper pour (CCW outer 10x10 square with CW 2x2 hole joined by zero-width bridge).
        let mut pour = vec![
            Pt { x: 0.0, y: 0.0 }, Pt { x: 0.0, y: 10.0 }, Pt { x: 10.0, y: 10.0 }, Pt { x: 10.0, y: 0.0 },
            Pt { x: 4.0, y: 4.0 }, Pt { x: 6.0, y: 4.0 }, Pt { x: 6.0, y: 6.0 }, Pt { x: 4.0, y: 6.0 },
            Pt { x: 4.0, y: 4.0 }, Pt { x: 10.0, y: 0.0 },
        ];
        normalize_winding(&mut pour);
        let a = signed_area2(&pour);
        assert!((a - 2.0 * (100.0 - 4.0)).abs() < 1e-3, "fractured pour must keep outer minus hole area (96*2=192), got {a}");
    }
}
