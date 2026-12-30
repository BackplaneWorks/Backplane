//! The board as shapes, for `kicad_edit`'s `route` and `place` (docs/kicad-edit.md): pads, tracks, vias, holes, the board's edge and
//! keep-out areas from KiCad's own items, each with its copper layers and net; a grid router over them (A*, 45 degree steps, vias the
//! board already uses) that keeps the net class's clearance; and the search for a legal place for a part next to a pin.
//!
//! Pure: KiCad's items in, tracks and vias (or a place) out, tested without a KiCad. What it routes is checked by KiCad's own DRC in
//! the same call (kedit's `check`), so a rule this model does not know (a custom rule, a courtyard) is a finding in the answer, never
//! a silent violation. On signal layers the search and its final shortcuts protect other nets' pours.
mod curve;
mod diagnostics;
mod padstack;
pub mod corridor;
use super::kedit::mm;
use serde_json::Value;
use std::collections::{BinaryHeap, HashMap};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct P(pub f64, pub f64);
impl P {
    fn sub(self, o: P) -> P { P(self.0 - o.0, self.1 - o.1) }
    fn len(self) -> f64 { self.0.hypot(self.1) }
    pub fn dist(self, o: P) -> f64 { self.sub(o).len() }
}
fn pt(v: &Value) -> P { P(mm(&v["x_nm"]), mm(&v["y_nm"])) }
pub fn seg_dist(p: P, a: P, b: P) -> f64 { p.dist(seg_near(p, a, b)) }
fn seg_near(p: P, a: P, b: P) -> P {
    let d = b.sub(a); let l2 = d.0 * d.0 + d.1 * d.1;
    let t = if l2 == 0.0 { 0.0 } else { (((p.0 - a.0) * d.0 + (p.1 - a.1) * d.1) / l2).clamp(0.0, 1.0) };
    P(a.0 + t * d.0, a.1 + t * d.1)
}
/// How far a point is from a turned, rounded rectangle: its half sizes and corner radius, and the sine and cosine of its angle.
fn rect_dist(p: P, c: P, (hx, hy, r): (f64, f64, f64), (s, co): (f64, f64)) -> f64 {
    let d = p.sub(c); let (lx, ly) = (d.0 * co - d.1 * s, d.0 * s + d.1 * co);
    ((lx.abs() - (hx - r)).max(0.0).hypot((ly.abs() - (hy - r)).max(0.0)) - r).max(0.0)
}
fn crosses(a: P, b: P, p: P) -> bool {
    (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0
}
fn inside(poly: &[P], p: P) -> bool {
    let mut c = false; let n = poly.len();
    for i in 0..n { let (a, b) = (poly[i], poly[(i + n - 1) % n]); if crosses(a, b, p) { c = !c } }
    c
}

#[derive(Clone, Debug)]
pub enum Shape {
    Circle(P, f64),
    /// a track: two ends and half its width
    Capsule(P, P, f64),
    /// Circular track centerline and half its width.
    Arc(curve::Arc, f64),
    /// centre, half sizes, KiCad's angle in degrees (counter-clockwise on screen, y down), the corners' radius
    Rect(P, f64, f64, f64, f64),
    Poly(Vec<P>),
    /// An asymmetric pad keeps its anchor even when its bounding box moves.
    PadPoly(P, Vec<P>),
    /// One conductor with multiple pieces, possibly on different layers.
    PadStack(Vec<padstack::Part>),
    Zone(std::sync::Arc<ZonePolygon>),
}
impl Shape {
    /// How far a point is from the copper (0 inside).
    pub fn dist(&self, p: P) -> f64 {
        match self {
            Shape::Circle(c, r) => (p.dist(*c) - r).max(0.0),
            Shape::Arc(arc, r) => (p.dist(arc.nearest(p)) - r).max(0.0),
            Shape::Capsule(a, b, r) => (seg_dist(p, *a, *b) - r).max(0.0),
            Shape::Rect(c, hx, hy, deg, r) => rect_dist(p, *c, (*hx, *hy, *r), deg.to_radians().sin_cos()),
            Shape::PadStack(_) => self.dist_on(p, u64::MAX),
            Shape::Zone(zone) => zone.dist(p),
            Shape::Poly(v) | Shape::PadPoly(_, v) => if inside(v, p) { 0.0 } else { (0..v.len()).map(|i| seg_dist(p, v[i], v[(i + 1) % v.len()])).fold(f64::MAX, f64::min) },
        }
    }
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        match self {
            Shape::Circle(c, r) => (c.0 - r, c.1 - r, c.0 + r, c.1 + r),
            Shape::Arc(arc, r) => arc.bounds(*r),
            Shape::Capsule(a, b, r) => (a.0.min(b.0) - r, a.1.min(b.1) - r, a.0.max(b.0) + r, a.1.max(b.1) + r),
            Shape::Rect(c, hx, hy, ..) => { let r = hx.hypot(*hy); (c.0 - r, c.1 - r, c.0 + r, c.1 + r) }
            Shape::PadStack(_) => self.pieces(u64::MAX).map(|(_, s, _)| s.bbox()).reduce(|a, b|
                (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))).unwrap_or_default(),
            Shape::Zone(zone) => zone.bounds,
            Shape::Poly(v) | Shape::PadPoly(_, v) => v.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))),
        }
    }
    /// Placement uses pad centres. The routing anchor can slide along an oval.
    pub fn pad_center(&self) -> P {
        if let Shape::PadPoly(c, _) = self { return *c }
        if let Shape::PadStack(_) = self { if let Some((_, s, _)) = self.pieces(u64::MAX).next() { return s.pad_center() } }
        let (x0, y0, x1, y1) = self.bbox();
        P((x0 + x1) / 2.0, (y0 + y1) / 2.0)
    }
    /// The point a track joins it at, nearest to `p`: a pad's or via's centre, the nearest point of a track's centre line.
    pub fn anchor(&self, p: P) -> P {
        match self { Shape::PadStack(_) => self.pad_center(), Shape::Circle(c, _) | Shape::Rect(c, ..) | Shape::PadPoly(c, _) => *c, Shape::Capsule(a, b, _) => seg_near(p, *a, *b), Shape::Arc(arc, _) => arc.nearest(p), Shape::Poly(_) | Shape::Zone(_) => p }
    }
    /// Points on its outline (and its centre), `step` apart at most: what a clearance check of shape against shape samples.
    pub fn samples(&self, step: f64) -> Vec<P> {
        let line = |a: P, b: P, out: &mut Vec<P>| { let n = (a.dist(b) / step).ceil().max(1.0) as usize; for i in 0..=n { let t = i as f64 / n as f64; out.push(P(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)) } };
        let mut out = vec![];
        match self {
            Shape::Circle(c, r) => { out.push(*c); for i in 0..16 { let a = i as f64 * std::f64::consts::PI / 8.0; out.push(P(c.0 + r * a.cos(), c.1 + r * a.sin())) } }
            Shape::Arc(arc, r) => {
                for q in arc.points(|radius, angle| (radius * angle / step).ceil().max(1.) as usize) {
                    out.extend(Shape::Circle(q, *r).samples(step));
                }
            }
            Shape::Capsule(a, b, r) => { line(*a, *b, &mut out); for q in out.clone() { for i in 0..8 { let t = i as f64 * std::f64::consts::PI / 4.0; out.push(P(q.0 + r * t.cos(), q.1 + r * t.sin())) } } }
            Shape::Rect(c, ..) => { out.push(*c); let k = self.corners(); for i in 0..k.len() { line(k[i], k[(i + 1) % k.len()], &mut out) } }
            Shape::PadStack(_) => for (_, s, _) in self.pieces(u64::MAX) { out.extend(s.samples(step)) },
            Shape::Zone(zone) => for ring in &zone.rings {
                for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) { line(*a, *b, &mut out) }
            },
            Shape::Poly(v) | Shape::PadPoly(_, v) => for i in 0..v.len() { line(v[i], v[(i + 1) % v.len()], &mut out) },
        }
        out
    }
    fn corners(&self) -> Vec<P> {
        match self { Shape::Rect(c, hx, hy, deg, r) => { let (s, co) = deg.to_radians().sin_cos();
                // each corner as three points of its arc (one point when it is square)
                let mut out = vec![]; for (k, (a, b)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().enumerate() { let (ix, iy) = (a * (hx - r), b * (hy - r));
                    let arc: &[f64] = if *r > 0.0 { &[0.0, 45.0, 90.0] } else { &[45.0] }; let rr = if *r > 0.0 { *r } else { 0.0 };
                    for t in arc { let ang = (180.0 + 90.0 * k as f64 + t).to_radians(); let (lx, ly) = (ix + rr * ang.cos(), iy + rr * ang.sin()); out.push(P(c.0 + lx * co + ly * s, c.1 - lx * s + ly * co)) } }
                out }
            Shape::Poly(v) | Shape::PadPoly(_, v) => v.clone(), _ => vec![] }
    }
    /// The shape after its part turned by `deg` about `about` and moved by `by`.
    pub fn moved(&self, about: P, deg: f64, by: P) -> Shape {
        let (s, co) = deg.to_radians().sin_cos();
        let m = |p: P| { let d = p.sub(about); P(about.0 + d.0 * co + d.1 * s + by.0, about.1 - d.0 * s + d.1 * co + by.1) };
        match self { Shape::Circle(c, r) => Shape::Circle(m(*c), *r), Shape::Capsule(a, b, r) => Shape::Capsule(m(*a), m(*b), *r),
            Shape::PadStack(parts) => Shape::PadStack(parts.iter().map(|part| part.moved(about, deg, by)).collect()),
            Shape::PadPoly(c, v) => Shape::PadPoly(m(*c), v.iter().copied().map(m).collect()),
            Shape::Arc(arc, r) => Shape::Arc(arc.moved(m), *r),
            Shape::Rect(c, hx, hy, a, r) => Shape::Rect(m(*c), *hx, *hy, a + deg, *r), Shape::Poly(v) => Shape::Poly(v.iter().map(|p| m(*p)).collect()),
            Shape::Zone(zone) => Shape::Zone(ZonePolygon::new(
                zone.rings.iter().map(|ring| ring.iter().copied().map(m).collect()).collect(), zone.margin,
                zone.arcs.iter().map(|s| ArcSpan { arc: s.arc.moved(m), ..*s }).collect())) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind { Pad, Track, Via, Hole, LaserHole, Edge, KeepTracks, KeepVias }
impl Kind {
    fn is_hole(self) -> bool { matches!(self, Self::Hole | Self::LaserHole) }
}
#[derive(Clone, Debug)]
pub struct Item { pub shape: Shape, /** bit i: the board's i-th copper layer */ pub layers: u64, pub net: String, pub kind: Kind, /** the part and pad ("U1", "3"), a pad's */ pub of: (String, String), pub smd: bool }
/// One kind of via the board may use between two copper layers.
#[derive(Clone, Debug, PartialEq)]
pub struct Span { pub from: usize, pub to: usize, pub ty: String, pub size: f64, pub drill: f64, /** how many vias of this kind the board has (a kind the board hardly uses costs a route more) */ pub n: usize, /** one of the board's own vias of this kind (KiCad's item): a new one is made like it (filled, capped, tented as the board's are) */ pub like: Value }
#[derive(Clone, Debug, Default)]
pub struct Board {
    /// KIIDs of the original items in order. New, uncommitted copper has no KIID.
    pub ids: Vec<std::sync::Arc<str>>,
    /// copper layers, top to bottom, as KiCad shows them ("F.Cu")
    pub layers: Vec<String>, pub items: Vec<Item>,
    /// One entry per copper island and layer. Outline fallback protects
    /// other nets but only a fill can prove electrical connectivity.
    pours: Vec<Pour>,
    /// clearance by net (its class's), and the board's own minimums
    pub clearance: HashMap<String, f64>, pub min_clearance: f64, pub edge_clearance: f64, pub hole_clearance: f64,
    hole_to_hole_min: f64,
    /// Effective net-class drills in mm, mechanical then laser.
    via_drills: HashMap<String, [f64; 2]>,
    /// the via kinds the board already uses (the commonest size of each span)
    pub spans: Vec<Span>,
    /// copper layers that carry planes, not tracks (an inner layer with a zone and next to no tracks): never routed on unless asked
    pub planes: u64,
    /// each part's courtyard (reference, layer bit, outline)
    pub courtyards: Vec<(String, u64, Vec<P>)>,
}
fn copper_order(l: &str) -> i64 { match l { "F.Cu" => 0, "B.Cu" => 1000, _ => l.strip_prefix("In").and_then(|s| s.strip_suffix(".Cu")).and_then(|n| n.parse().ok()).unwrap_or(999) } }
fn arc_pts(a: P, m: P, b: P, steps: impl FnOnce(f64, f64) -> usize) -> Vec<P> {
    match curve::Arc::new(a, m, b) {
        Some(arc) => arc.points(steps),
        None => vec![a, m, b],
    }
}
fn outline(shape: &Value) -> Vec<Vec<P>> {
    if shape["segment"].is_object() { vec![vec![pt(&shape["segment"]["start"]), pt(&shape["segment"]["end"])]] }
    else if shape["arc"].is_object() { vec![arc_pts(pt(&shape["arc"]["start"]), pt(&shape["arc"]["mid"]), pt(&shape["arc"]["end"]), |_, _| 12)] }
    else if shape["rectangle"].is_object() { let (a, b) = (pt(&shape["rectangle"]["top_left"]), pt(&shape["rectangle"]["bottom_right"])); vec![vec![a, P(b.0, a.1), b, P(a.0, b.1), a]] }
    else if shape["circle"].is_object() { let (c, e) = (pt(&shape["circle"]["center"]), pt(&shape["circle"]["radius_point"])); let r = c.dist(e); vec![(0..=32).map(|i| { let t = i as f64 * std::f64::consts::TAU / 32.0; P(c.0 + r * t.cos(), c.1 + r * t.sin()) }).collect()] }
    else { shape["polygon"]["polygons"].as_array().into_iter().flatten().map(|p| { let mut v = nodes(&p["outline"], 0, &mut vec![]).0; if let Some(f) = v.first().copied() { v.push(f) } v }).collect() }
}
// Edges first..end in this ring approximate one original circular arc.
#[derive(Clone, Copy, Debug)]
struct ArcSpan { ring: usize, first: usize, end: usize, arc: curve::Arc }

/// Return the ring and a bound on its chord error in mm. For a segment
/// subtending t radians, sagitta = r * (1 - cos(t/2)) <= r * t² / 8.
/// Retain the actual bound even if a very large arc reaches the segment cap.
fn nodes(line: &Value, ring: usize, arcs: &mut Vec<ArcSpan>) -> (Vec<P>, f64) {
    const TOLERANCE: f64 = 0.001;
    let mut margin = 0.0_f64;
    let mut points = Vec::new();
    for node in line["nodes"].as_array().into_iter().flatten() {
        if node["point"].is_object() { points.push(pt(&node["point"])) }
        else if let Some(arc) = node.get("arc") {
            let (a, m, b) = (pt(&arc["start"]), pt(&arc["mid"]), pt(&arc["end"]));
            let Some(arc) = curve::Arc::new(a, m, b) else { points.extend([a, m, b]); continue };
            let first = points.len();
            points.extend(arc.points(|r, sweep| {
                let n = (sweep * (r / (8.0 * TOLERANCE)).sqrt()).ceil().clamp(4.0, 4096.0);
                margin = margin.max(r * (sweep / n).powi(2) / 8.0);
                n as usize
            }));
            arcs.push(ArcSpan { ring, first, end: points.len() - 1, arc });
        }
    }
    (points, margin)
}

/// Shared by filled pours and rule areas. The first ring is the outer boundary.
#[derive(Clone, Debug)]
pub struct ZonePolygon {
    rings: Vec<Vec<P>>,
    arcs: Vec<ArcSpan>,
    margin: f64,
    bounds: (f64, f64, f64, f64),
}

impl ZonePolygon {
    fn new(rings: Vec<Vec<P>>, margin: f64, arcs: Vec<ArcSpan>) -> std::sync::Arc<Self> {
        let (x0, y0, x1, y1) = rings[0].iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN),
            |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)));
        let bounds = (x0 - margin, y0 - margin, x1 + margin, y1 + margin);
        std::sync::Arc::new(Self { rings, arcs, margin, bounds })
    }

    fn parse(poly: &Value) -> Option<std::sync::Arc<Self>> {
        let mut arcs = vec![];
        let (outer, mut margin) = nodes(&poly["outline"], 0, &mut arcs);
        if outer.len() < 3 { return None }
        let mut rings = vec![outer];
        for hole in poly["holes"].as_array().into_iter().flatten() {
            let (ring, error) = nodes(hole, rings.len(), &mut arcs);
            if ring.len() < 3 { continue }
            rings.push(ring);
            margin = margin.max(error);
        }
        Some(Self::new(rings, margin, arcs))
    }

    fn contains(&self, p: P) -> bool {
        let (x0, y0, x1, y1) = self.bounds;
        p.0 >= x0 && p.0 <= x1 && p.1 >= y0 && p.1 <= y1
            && self.rings.iter().fold(false, |inside_zone, ring| inside_zone ^ inside(ring, p))
    }

    // An item wholly inside the island conducts. If a point on the item is
    // outside, it can still touch copper across the outer edge or a cutout.
    fn intersects(&self, shape: &Shape) -> bool {
        let (x0, y0, x1, y1) = shape.bbox();
        let (l, t, r, b) = self.bounds;
        if x1 < l || x0 > r || y1 < t || y0 > b { return false }
        let point = match shape {
            Shape::Circle(c, _) | Shape::Rect(c, ..) | Shape::Capsule(c, ..) => Some(*c),
            Shape::Arc(arc, _) => Some(arc.a),
            Shape::Poly(vertices) | Shape::PadPoly(_, vertices) => vertices.first().copied(),
            Shape::PadStack(_) => return shape.pieces(u64::MAX).any(|(_, s, copper)| copper && self.intersects(s)),
            Shape::Zone(zone) => zone.rings[0].first().copied(),
        };
        let Some(p) = point else { return false };
        // Trace the original edges for both boundary contact and ray parity.
        // A chord can cross a pad wholly inside a circular hole.
        let mut odd = false;
        let mut arcs = self.arcs.iter().peekable();
        for (index, ring) in self.rings.iter().enumerate() {
            let mut i = 0;
            while i < ring.len() {
                if let Some(span) = arcs.next_if(|s| s.ring == index && s.first == i) {
                    if span.arc.touches(shape) { return true }
                    odd ^= span.arc.crosses(p);
                    i = span.end;
                    continue
                }
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                if a.0.max(b.0) >= x0 && a.0.min(b.0) <= x1 && a.1.max(b.1) >= y0 && a.1.min(b.1) <= y1
                    && corridor::intersects_segment(shape, a, b) { return true }
                odd ^= crosses(a, b, p);
                i += 1;
            }
        }
        odd
    }

    fn dist(&self, p: P) -> f64 {
        if self.contains(p) { return 0.0 }
        let d = self.rings.iter().flat_map(|ring| ring.iter().zip(ring.iter().cycle().skip(1)))
            .map(|(&a, &b)| seg_dist(p, a, b)).fold(f64::MAX, f64::min);
        (d - self.margin).max(0.0)
    }
}

#[derive(Clone, Debug)]
struct Pour {
    layer: usize,
    filled: bool,
    net: String,
    clearance: f64,
    poly: std::sync::Arc<ZonePolygon>,
}

impl Pour {
    fn from_polygon(layer: usize, settings: &Value, poly: &Value, filled: bool) -> Option<Self> {
        Some(Self { layer, filled, net: settings["net"]["name"].as_str().unwrap_or("").into(),
            clearance: mm(&settings["clearance"]["value_nm"]), poly: ZonePolygon::parse(poly)? })
    }
}

fn keepouts(z: &Value, layers: u64, fp: Option<(&Value, P)>, items: &mut Vec<Item>) {
    let rules = &z["rule_area_settings"];
    if layers == 0 || (rules["keepout_tracks"] != true && rules["keepout_vias"] != true) { return }
    for p in z["outline"]["polygons"].as_array().into_iter().flatten() {
        let Some(poly) = ZonePolygon::parse(p) else { continue };
        let shape = if let Some((fp, scale)) = fp {
            // FOOTPRINT::Flip has already mirrored the local rings and swapped
            // layers. Match ZONE::GetBoardOutline by applying scale before rotation.
            let (s, c) = fp["orientation"]["value_degrees"].as_f64().unwrap_or(0.).to_radians().sin_cos();
            let origin = pt(&fp["position"]);
            let transform = |&P(x,y): &P| {
                let (x,y) = (x * scale.0, y * scale.1);
                P(origin.0 + x*c + y*s, origin.1 - x*s + y*c)
            };
            // Nonuniform scale turns circles into ellipses. Rule areas only
            // need the sampled rings and a conservative transformed error bound.
            let rings = poly.rings.iter().map(|ring| ring.iter().map(transform).collect()).collect();
            Shape::Zone(ZonePolygon::new(rings, poly.margin * scale.0.max(scale.1), vec![]))
        } else { Shape::Zone(poly) };
        for (flag, kind) in [("keepout_tracks", Kind::KeepTracks), ("keepout_vias", Kind::KeepVias)] {
            if rules[flag] == true {
                items.push(Item { shape: shape.clone(), layers, net: String::new(), kind, of: Default::default(), smd: false });
            }
        }
    }
}

// KiCad stores the pad's offset, corner choices and trapezoid delta in the
// unrotated pad frame. Rotate all of them together about the drill position.
fn pad_shape(cl: &Value, at: P, deg: f64) -> Shape {
    let c = pt(&cl["offset"]);
    let (x, y) = (mm(&cl["size"]["x_nm"]) / 2., mm(&cl["size"]["y_nm"]) / 2.);
    let ratio = |key: &str| cl[key].as_f64().unwrap_or(0.).clamp(0., 0.5) * 2. * x.min(y);
    let polygon = |v: Vec<P>| Shape::PadPoly(c, v.into_iter().map(|p| P(p.0 + c.0, p.1 + c.1)).collect());
    let local = match cl["shape"].as_str().unwrap_or("") {
        "PSS_CIRCLE" => Shape::Circle(c, x),
        "PSS_OVAL" => {
            let r = x.min(y);
            Shape::Capsule(P(c.0-(x-r), c.1-(y-r)), P(c.0+(x-r), c.1+(y-r)), r)
        }
        "PSS_ROUNDRECT" => Shape::Rect(c, x, y, 0., ratio("corner_rounding_ratio")),
        "PSS_CHAMFEREDRECT" => {
            let cut = ratio("chamfer_ratio");
            let radius = ratio("corner_rounding_ratio");
            let mut v = vec![];
            let corners = [("top_left", -1., -1.), ("top_right", 1., -1.),
                ("bottom_right", 1., 1.), ("bottom_left", -1., 1.)];
            for (i, (key, sx, sy)) in corners.into_iter().enumerate() {
                let corner = P(sx*x, sy*y);
                if cut > 0. && cl["chamfered_corners"][key] == true {
                    let a = P(sx*(x-cut), corner.1);
                    let b = P(corner.0, sy*(y-cut));
                    v.extend(if i % 2 == 0 { [b,a] } else { [a,b] });
                } else if radius > 0. {
                    // Inscribe the remaining round corners, as KiCad does.
                    let quarter = std::f64::consts::FRAC_PI_2;
                    let n = (quarter * (radius / 0.008).sqrt()).ceil().clamp(2., 4096.) as usize;
                    for j in 0..=n {
                        let (s, co) = (quarter * (2. + i as f64 + j as f64 / n as f64)).sin_cos();
                        v.push(P(sx*(x-radius) + radius*co, sy*(y-radius) + radius*s));
                    }
                } else { v.push(corner) }
            }
            polygon(v)
        }
        "PSS_TRAPEZOID" => {
            let d = pt(&cl["trapezoid_delta"]);
            let (dx, dy) = (d.0 / 2., d.1 / 2.);
            polygon(vec![P(-x-dy, y+dx), P(x+dy, y-dx), P(x-dy, -y+dx), P(-x+dy, -y-dx)])
        }
        "PSS_CUSTOM" if cl["custom_anchor_shape"] == "PSS_CIRCLE" => Shape::Circle(c, x),
        _ => Shape::Rect(c, x, y, 0., 0.),
    };
    local.moved(P(0., 0.), deg, at)
}

impl Board {
    fn identify(&mut self, raw: &Value) {
        if self.ids.len() < self.items.len() {
            self.ids.resize(self.items.len(), raw["id"]["value"].as_str().unwrap_or("").into());
        }
    }

    /// Drop only the items actually staged for deletion (never a graphic on the same net).
    pub fn stage_ripup(&mut self, ids: &std::collections::HashSet<&str>) {
        let mut i = 0;
        self.items.retain(|_| {
            let keep = self.ids.get(i).is_none_or(|id| !ids.contains(id.as_ref()));
            i += 1;
            keep
        });
        self.ids.retain(|id| !ids.contains(id.as_ref()));
    }

    /// The board from KiCad's own items: enabled layers (BL_ names), footprint instances paired with their X/Y scale, tracks, arcs, vias, zones and board-level shapes;
    /// `rules` is GetBoardDesignRules' `constraints`, `classes` GetNetClassForNets' `classes`.
    pub fn from_raw<'a>(enabled: &[String], fps: impl IntoIterator<Item=(&'a Value, P)>,
        tracks: impl IntoIterator<Item=&'a Value>, arcs: impl IntoIterator<Item=&'a Value>,
        vias: impl IntoIterator<Item=&'a Value>, zones: impl IntoIterator<Item=&'a Value> + Clone,
        shapes: impl IntoIterator<Item=&'a Value>, rules: &Value, classes: &Value) -> Board {
        let mut layers: Vec<String> = enabled.iter().map(|l| super::kedit::layer_name(l)).filter(|l| l.ends_with(".Cu")).collect();
        layers.sort_by_key(|l| copper_order(l)); layers.dedup();
        let idx = |l: &str| layers.iter().position(|x| *x == super::kedit::layer_name(l));
        let all: u64 = (1u64 << layers.len()) - 1;
        let bits = |ls: &Value| ls.as_array().into_iter().flatten().filter_map(|l| idx(l.as_str().unwrap_or(""))).fold(0u64, |m, i| m | 1 << i);
        let mut b = Board { layers: layers.clone(), min_clearance: mm(&rules["min_clearance"]["value_nm"]), edge_clearance: mm(&rules["copper_edge_clearance"]["value_nm"]),
            hole_clearance: mm(&rules["hole_clearance"]["value_nm"]), hole_to_hole_min: mm(&rules["hole_to_hole_min"]["value_nm"]), ..Default::default() };
        for (net, c) in classes.as_object().into_iter().flatten() {
            b.clearance.insert(net.clone(), mm(&c["board"]["clearance"]["value_nm"]));
            let drills = ["via_stack","microvia_stack"].map(|key| mm(&c["board"][key]["drill"]["diameter"]["x_nm"]));
            if drills.iter().any(|d| *d > 0.) { b.via_drills.insert(net.clone(), drills); }
        }
        let net = |v: &Value| v["net"]["name"].as_str().unwrap_or("").to_string();
        // copper drawn as a shape (a filled polygon, a line): it stands in the way as a track would
        let copper = |s: &Value, items: &mut Vec<Item>| {
            let Some(i) = idx(s["layer"].as_str().unwrap_or("")) else { return };
            let g = &s["shape"];
            let mut add = |shape| items.push(Item { shape, layers: 1 << i, net: net(s), kind: Kind::Track, of: Default::default(), smd: false });
            if g["rectangle"].is_object() || g["circle"].is_object() || g["arc"].is_object() {
                add(padstack::graphic(g, 1 << i));
                return
            }
            let w = mm(&g["attributes"]["stroke"]["width"]["value_nm"]) / 2.0;
            let filled = g["attributes"]["fill"]["fill_type"].as_str().is_some_and(|f| f != "GFT_UNFILLED");
            for line in outline(g) {
                if filled && line.len() > 3 { add(Shape::Poly(line[..line.len() - 1].to_vec())) }
                for k in line.windows(2) { add(Shape::Capsule(k[0], k[1], w)) }
            }
        };
        let edge = |shape: &Value, items: &mut Vec<Item>| for line in outline(shape) { for w in line.windows(2) { items.push(Item { shape: Shape::Capsule(w[0], w[1], 0.0), layers: all, net: String::new(), kind: Kind::Edge, of: Default::default(), smd: false }) } };
        for (fp, scale) in fps {
            let r = fp["reference_field"]["text"]["text"]["text"].as_str().unwrap_or("").to_string(); let mut yard: HashMap<u64, Vec<P>> = HashMap::new();
            for it in fp["definition"]["items"].as_array().into_iter().flatten() {
                let ty = it["@type"].as_str().unwrap_or("");
                if ty.ends_with(".Pad") {
                    let st = &it["pad_stack"]; let c = pt(&it["position"]); let cl = &st["copper_layers"][0]; let (sx, sy) = (mm(&cl["size"]["x_nm"]) / 2.0, mm(&cl["size"]["y_nm"]) / 2.0);
                    let pty = it["type"].as_str().unwrap_or(""); let hole = mm(&st["drill"]["diameter"]["x_nm"]) / 2.0;
                    if pty == "PT_NPTH" { b.items.push(Item { shape: Shape::Circle(c, hole.max(sx.min(sy))), layers: all, net: String::new(), kind: Kind::Hole, of: Default::default(), smd: false }); b.identify(it); continue }
                    let ls = if pty == "PT_PTH" { all } else { bits(&st["layers"]) };
                    let shape = padstack::resolve(st, &layers, ls, c);
                    let shape = if pty == "PT_PTH" { shape.plated(it, &layers, ls) } else { shape };
                    let drill = if pty == "PT_PTH" { padstack::drill(st, c) } else { None };
                    b.push_copper(Item { shape, layers: ls, net: net(it), kind: Kind::Pad, of: (r.clone(), it["number"].as_str().unwrap_or("").into()), smd: pty != "PT_PTH" }, drill, Kind::Hole);
                } else if ty.ends_with(".Zone") {
                    keepouts(it, bits(&it["layers"]), Some((fp, scale)), &mut b.items);
                } else if ty.ends_with(".BoardGraphicShape") {
                    match it["layer"].as_str().unwrap_or("") {
                        "BL_Edge_Cuts" => edge(&it["shape"], &mut b.items),
                        l if l.ends_with("_Cu") => copper(it, &mut b.items),
                        l @ ("BL_F_CrtYd" | "BL_B_CrtYd") => { let side = if l == "BL_F_CrtYd" { 1u64 } else { 1 << (layers.len().max(1) - 1) }; for line in outline(&it["shape"]) { yard.entry(side).or_default().extend(line) } }
                        _ => {}
                    }
                }
                b.identify(it);
            }
            for (side, pts) in yard { b.courtyards.push((r.clone(), side, hull(&pts))) }
        }
        for t in tracks { if let Some(i) = idx(t["layer"].as_str().unwrap_or("")) { b.items.push(Item { shape: Shape::Capsule(pt(&t["start"]), pt(&t["end"]), mm(&t["width"]["value_nm"]) / 2.0), layers: 1 << i, net: net(t), kind: Kind::Track, of: Default::default(), smd: false }) } b.identify(t); }
        for t in arcs {
            let Some(i) = idx(t["layer"].as_str().unwrap_or("")) else { continue };
            let (a, m, z) = (pt(&t["start"]), pt(&t["mid"]), pt(&t["end"]));
            let r = mm(&t["width"]["value_nm"]) / 2.0;
            let mut add = |shape| b.items.push(Item { shape, layers: 1 << i, net: net(t), kind: Kind::Track, of: Default::default(), smd: false });
            if let Some(arc) = curve::Arc::new(a, m, z) {
                add(Shape::Arc(arc, r));
            } else {
                add(Shape::Capsule(a, m, r));
                add(Shape::Capsule(m, z, r));
            }
            b.identify(t);
        }
        let mut seen: HashMap<(usize, usize, String, i64, i64), (usize, Value)> = HashMap::new();
        for v in vias {
            let st = &v["pad_stack"]; let (a, z) = (idx(st["drill"]["start_layer"].as_str().unwrap_or("")).unwrap_or(0), idx(st["drill"]["end_layer"].as_str().unwrap_or("")).unwrap_or(layers.len().max(1) - 1)); let (a, z) = (a.min(z), a.max(z));
            let explicit = mm(&st["drill"]["diameter"]["x_nm"]);
            let laser = v["type"] == "VT_MICRO";
            let name = net(v);
            let drill = b.via_drill(&name, laser, explicit);
            let raw_size = st["copper_layers"].as_array().into_iter().flatten()
                .map(|cl| mm(&cl["size"]["x_nm"]).max(mm(&cl["size"]["y_nm"])))
                .fold(0.0_f64, f64::max);
            let size = if raw_size > 0.0 { raw_size } else { (drill + 0.1).max(0.2) };
            let mask = (a..=z).fold(0, |m, i| m | 1 << i);
            let shape = padstack::via(v, &layers, mask, pt(&v["position"]), size);
            b.push_via(Item { shape, layers: mask, net: name, kind: Kind::Via, of: Default::default(), smd: false }, pt(&v["position"]), if drill > 0. { drill } else { size }, laser);
            b.identify(v);
            let e = seen.entry((a, z, v["type"].as_str().unwrap_or("VT_THROUGH").into(), (size * 1e6).round() as i64, (drill * 1e6).round() as i64)).or_insert((0, Value::Null));
            e.0 += 1;
            if e.1.is_null() {
                e.1 = v.clone();
                // A fill result belongs to this location, not the via template.
                if let Some(obj) = e.1.as_object_mut() { obj.remove("zone_layer_overrides"); }
            }
        }
        // of each kind the size the board uses most; of sizes used alike often (within a quarter of the commonest) the larger, which every rule of the board allows
        let mut spans: HashMap<(usize, usize, String), Vec<(usize, f64, f64, Value)>> = HashMap::new();
        for ((a, z, ty, s, d), (n, like)) in seen { spans.entry((a, z, ty)).or_default().push((n, s as f64 / 1e6, d as f64 / 1e6, like)) }
        b.spans = spans.into_iter().map(|((from, to, ty), mut v)| { let top = v.iter().map(|x| x.0).max().unwrap_or(0); let n: usize = v.iter().map(|x| x.0).sum(); v.retain(|x| x.0 * 4 >= top); v.sort_by(|a, z| z.1.partial_cmp(&a.1).unwrap()); let (_, size, drill, like) = v.remove(0); Span { from, to, ty, size, drill, n, like } }).collect(); b.spans.sort_by_key(|s| (s.from, s.to));
        let mut zoned = 0u64;
        for z in zones.clone() {
            let ls = bits(&z["layers"]);
            if z["type"] == "ZT_COPPER" { zoned |= ls }
            else { keepouts(z, ls, None, &mut b.items) }
            b.identify(z);
        }
        for s in shapes { if s["layer"] == "BL_Edge_Cuts" { edge(&s["shape"], &mut b.items) } else { copper(s, &mut b.items) } b.identify(s); }
        // a plane layer: an inner layer with a zone and under 2% of the board's tracks
        let total = b.items.iter().filter(|i| i.kind == Kind::Track).count().max(1);
        for i in 1..layers.len().saturating_sub(1) { if zoned & 1 << i != 0 && b.items.iter().filter(|x| x.kind == Kind::Track && x.layers == 1 << i).count() * 50 < total { b.planes |= 1 << i } }
        for z in zones.into_iter().filter(|z| z["type"] == "ZT_COPPER") {
            let ls = bits(&z["layers"]);
            let outlines = z["outline"]["polygons"].as_array().map_or(&[][..], Vec::as_slice);
            for i in 0..layers.len() {
                if ls & (1 << i) == 0 { continue }
                // ZONE::Serialize emits a PolySet for each layer even after UnFill.
                // Only a completed, explicitly empty set means all islands were removed.
                // A missing layer (or an unfilled empty set) still needs outline protection.
                let shapes = z["filled_polygons"].as_array().into_iter().flatten()
                    .find(|f| idx(f["layer"].as_str().unwrap_or("")) == Some(i))
                    .and_then(|f| f.get("shapes")).filter(|s| s.is_object());
                let filled = shapes.and_then(|s| s["polygons"].as_array());
                if z["filled"] == true && shapes.is_some() && filled.is_none_or(Vec::is_empty) { continue }

                let settings = &z["copper_settings"];
                let start = b.pours.len();
                b.pours.extend(filled.into_iter().flatten().filter_map(|p| Pour::from_polygon(i, settings, p, z["filled"] == true)));
                if b.pours.len() == start {
                    b.pours.extend(outlines.iter().filter_map(|p| Pour::from_polygon(i, settings, p, false)));
                }
            }
        }
        b
    }
    pub fn layer(&self, name: &str) -> Option<usize> { self.layers.iter().position(|l| l == name) }
    /// A track left behind by a moved pad can be the only bridge to one
    /// or more islands. A shorter track must still touch every one of them.
    pub(super) fn loses_pour_contact(&self, net: &str, layer: usize, old: &Shape, kept: Option<&Shape>) -> bool {
        self.pours.iter().any(|p| p.filled && p.net == net && p.layer == layer
            && p.poly.intersects(old) && kept.is_none_or(|s| !p.poly.intersects(s)))
    }
    fn clr(&self, own: f64, it: &Item) -> f64 {
        match it.kind { Kind::Edge => self.edge_clearance.max(own), Kind::Hole | Kind::LaserHole => self.hole_clearance.max(own), Kind::KeepTracks | Kind::KeepVias => 0.0, _ => own.max(self.clearance.get(&it.net).copied().unwrap_or(0.0)).max(self.min_clearance) }
    }
    pub fn net_clearance(&self, net: &str) -> f64 { self.clearance.get(net).copied().unwrap_or(0.0).max(self.min_clearance) }
}
/// The convex hull of points (a courtyard drawn as lines becomes its outline).
pub fn hull(pts: &[P]) -> Vec<P> {
    let mut p: Vec<P> = pts.to_vec(); p.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.1.partial_cmp(&b.1).unwrap())); p.dedup();
    if p.len() < 3 { return p }
    let cross = |o: P, a: P, b: P| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let half = |it: &mut dyn Iterator<Item = &P>| { let mut h: Vec<P> = vec![]; for q in it { while h.len() >= 2 && cross(h[h.len() - 2], h[h.len() - 1], *q) <= 0.0 { h.pop(); } h.push(*q) } h.pop(); h };
    let mut h = half(&mut p.iter()); h.extend(half(&mut p.iter().rev())); h
}
/// Whether two convex outlines overlap (separating axis).
pub fn overlap(a: &[P], b: &[P]) -> bool {
    if a.len() < 3 || b.len() < 3 { return false }
    for poly in [a, b] { for i in 0..poly.len() { let (p, q) = (poly[i], poly[(i + 1) % poly.len()]); let ax = P(-(q.1 - p.1), q.0 - p.0);
        let span = |v: &[P]| v.iter().fold((f64::MAX, f64::MIN), |m, x| { let d = x.0 * ax.0 + x.1 * ax.1; (m.0.min(d), m.1.max(d)) });
        let (s, t) = (span(a), span(b)); if s.1 <= t.0 + 1e-9 || t.1 <= s.0 + 1e-9 { return false } } }
    true
}

/// How to move convex `a` out of convex `b` by the shortest way (None: they do not overlap).
pub fn push_out(a: &[P], b: &[P]) -> Option<P> {
    if a.len() < 3 || b.len() < 3 { return None }
    let mid = |v: &[P]| { let n = v.len() as f64; P(v.iter().map(|p| p.0).sum::<f64>() / n, v.iter().map(|p| p.1).sum::<f64>() / n) };
    let mut best: Option<(f64, P)> = None;
    for poly in [a, b] { for i in 0..poly.len() { let (p, q) = (poly[i], poly[(i + 1) % poly.len()]); let l = p.dist(q); if l < 1e-9 { continue } let ax = P(-(q.1 - p.1) / l, (q.0 - p.0) / l);
        let span = |v: &[P]| v.iter().fold((f64::MAX, f64::MIN), |m, x| { let d = x.0 * ax.0 + x.1 * ax.1; (m.0.min(d), m.1.max(d)) });
        let (s, t) = (span(a), span(b)); let depth = (s.1.min(t.1)) - (s.0.max(t.0)); if depth <= 1e-9 { return None }
        if best.map_or(true, |x| depth < x.0) { best = Some((depth, ax)) } } }
    let (depth, ax) = best?; let d = mid(a).sub(mid(b)); let sign = if d.0 * ax.0 + d.1 * ax.1 >= 0.0 { 1.0 } else { -1.0 };
    Some(P(ax.0 * depth * sign, ax.1 * depth * sign))
}

// ---- Check.kroute: a proposed copper item against the board (kicad_edit's `check` op) ---------------------

/// One clearance violation: what it is against, the clearance the pair keeps, the distance found, where (mm).
#[derive(Clone, Debug, PartialEq)]
pub struct Viol { pub against: String, pub need: f64, pub actual: f64, pub at: P }

/// What an item of the board is called in a check's answer.
fn describe(it: &Item) -> String {
    match it.kind {
        Kind::Pad if it.net.is_empty() => format!("pad {} of {}", it.of.1, it.of.0),
        Kind::Pad => format!("pad {} [{}] of {}", it.of.1, it.net, it.of.0),
        Kind::Track if it.net.is_empty() => "a copper shape".into(),
        Kind::Track => format!("track [{}]", it.net),
        Kind::Via => format!("via [{}]", it.net),
        Kind::Hole | Kind::LaserHole => "a hole".into(),
        Kind::Edge => "the board edge".into(),
        Kind::KeepTracks => "a keep-out for tracks".into(),
        Kind::KeepVias => "a keep-out for vias".into(),
    }
}

/// Whether a proposed copper item (a track's capsule or a via's circle, `kicad_edit`'s `check` op)
/// keeps the board's clearances: the violations, nearest first, 8 at most. Same-net copper is allowed
/// (it connects); the edge and the holes keep the board's own numbers; a keep-out must not be
/// overlapped at all. A via's drill keeps the separate hole-to-hole minimum even on its own net.
pub fn check_item(b: &Board, shape: &Shape, layers: u64, net: &str, kind: Kind, drill: f64) -> Vec<Viol> {
    let own = b.net_clearance(net);
    let pts = shape.samples(0.05);
    let mut out: Vec<Viol> = vec![];
    for o in &b.items {
        if o.layers & layers == 0 { continue }
        if !net.is_empty() && o.net == net && matches!(kind, Kind::Pad | Kind::Track | Kind::Via) { continue }
        if matches!(o.kind, Kind::KeepTracks | Kind::KeepVias) {
            if (o.kind == Kind::KeepVias) != (kind == Kind::Via) { continue }
            // copper in the keep-out: a sample of the copper's surface inside or on it
            if pts.iter().any(|q| o.shape.dist(*q) <= 1e-9) { out.push(Viol { against: describe(o), need: 0.0, actual: 0.0, at: pts[0] }) }
            continue;
        }
        let need = b.clr(own, o);
        // the shapes' boxes a clearance apart in x or y: nothing to measure
        let (ax0, ay0, ax1, ay1) = shape.bbox(); let (bx0, by0, bx1, by1) = o.shape.bbox();
        if ax0 - bx1 >= need || bx0 - ax1 >= need || ay0 - by1 >= need || by0 - ay1 >= need { continue }
        let against = describe(o);
        let mut worst: Option<Viol> = None;
        let mut see = |d: f64, at: P| if d < need - 1e-9 && worst.as_ref().map_or(true, |w| d < w.actual) { worst = Some(Viol { against: against.clone(), need, actual: d, at }) };
        for (_, piece, _) in o.shape.pieces(layers & o.layers) {
            for q in &pts { see(piece.dist(*q), *q) }
            for q in piece.samples(0.05) { see(shape.dist(q), q) }
        }
        if let Some(v) = worst { out.push(v) }
    }
    if drill > 0.0 {
        if let Shape::Circle(c, _) = shape {
            for o in b.items.iter().filter(|o| o.kind.is_hole() && o.layers & layers != 0) {
                let need = b.hole_to_hole_min;
                let actual = (o.shape.dist(*c) - drill / 2.).max(0.);
                if actual < need - 1e-9 { out.push(Viol { against: describe(o), need, actual, at: *c }) }
            }
        }
    }
    out.sort_by(|a, z| a.actual.partial_cmp(&z.actual).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(8);
    out
}

// ---- the router ------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Opts { pub width: f64, /** copper layers to route on (indices); empty: the layers the net's pads are on, then every signal layer */ pub layers: Vec<usize>, /** false: no vias */ pub vias: bool, /** a via size to use instead of the board's */ pub via: Option<(f64, f64)>, /** plane layers too (a track there costs three times its length where it cuts another net's pour) */ pub planes: bool,
    /// when the routing stops: what it routed by then is kept (kicad_edit's route `budget`, so a long job answers with its finished
    /// copper inside the caller's tool limit instead of being killed whole). None: no budget.
    pub deadline: Option<std::time::Instant>,
    /// the search's step budget in each window (None: by the window's size, [`step_budget`])
    pub steps: Option<usize> }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Routed { pub diagnostics: Value, pub tracks: Vec<(P, P, usize)>, pub vias: Vec<(P, Span)>, pub length: f64 }

// Separate from TRACK so continuous shortcut checks can reuse the rasterized
// zone boundaries while measuring distances to other obstacles directly.
const ZONE_TRACK: u8 = 128;
const TRACK: u8 = 1; const VIA: u8 = 2; const POUR: u8 = 4; const OWNPAD: u8 = 8; const UVIA: u8 = 16; const NEAR: u8 = 32; const COURT: u8 = 64;
/// How much room a track is given over its clearance where there is room (a cell nearer than this to other copper costs more).
const ROOM: f64 = 0.1;
/// The search's step budget in one window of `cells` grid cells over all its layers: four steps a cell (half its states), at least 8 and at
/// most 20 million, so a long net's wide window is searched far enough and memory and time stay bounded (the states are capped at 40 million).
pub fn step_budget(cells: usize) -> usize { cells.saturating_mul(4).clamp(8_000_000, 20_000_000) }
/// Queued states beyond which the search gives up as out of budget (8 bytes each).
const HEAP_MAX: usize = 64_000_000;
const DIRS: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
struct Grid { x0: f64, y0: f64, g: f64, nx: usize, ny: usize, nl: usize, block: Vec<u8>, own: Vec<u32> }
impl Grid {
    fn at(&self, c: usize) -> P { P(self.x0 + (c % self.nx) as f64 * self.g, self.y0 + (c / self.nx) as f64 * self.g) }
    fn cells(&self, bb: (f64, f64, f64, f64), pad: f64) -> (usize, usize, usize, usize) {
        let f = |v: f64, o: f64, n: usize| (((v - o) / self.g).floor().max(0.0) as usize).min(n - 1);
        (f(bb.0 - pad, self.x0, self.nx), f(bb.1 - pad, self.y0, self.ny), f(bb.2 + pad + self.g, self.x0, self.nx), f(bb.3 + pad + self.g, self.y0, self.ny))
    }
    /// Add `bits(p)` to every cell of the box that does not hold all of `full` yet. Bits are only ever added, so a cell that holds every
    /// bit the shape can set is left unmeasured: on a crowded board that is most of them.
    fn stamp(&mut self, layer: usize, (x0, y0, x1, y1): (usize, usize, usize, usize), full: u8, bits: impl Fn(P) -> u8) {
        for y in y0..=y1 { for x in x0..=x1 {
            let c = y * self.nx + x; let lc = layer * self.nx * self.ny + c;
            if self.block[lc] & full != full { #[cfg(test)] MEASURED.set(MEASURED.get() + 1); self.block[lc] |= bits(self.at(c)) }
        } }
    }

    /// Even-odd scan across the outer ring and cutouts. Build crossings per row so a
    /// detailed refill is not walked in full at every grid point (or every row).
    fn paint(&mut self, rings: &[Vec<P>], layer: usize, mask: u8) {
        let (lo, hi) = rings[0].iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
        let (_, first, _, last) = self.cells((0.0, lo, 0.0, hi), 0.0);
        let mut rows = vec![Vec::new(); last - first + 1];
        for poly in rings {
            for (a, z) in poly.iter().zip(poly.iter().cycle().skip(1)) {
                let (_, y0, _, y1) = self.cells((0.0, a.1.min(z.1), 0.0, a.1.max(z.1)), 0.0);
                for cy in y0.max(first)..=y1.min(last) {
                    let y = self.y0 + cy as f64 * self.g;
                    if (a.1 > y) != (z.1 > y) {
                        rows[cy - first].push(a.0 + (y - a.1) / (z.1 - a.1) * (z.0 - a.0));
                    }
                }
            }
        }
        for (cy, xs) in rows.iter_mut().enumerate() {
            xs.sort_unstable_by(f64::total_cmp);
            let row = (layer * self.ny + first + cy) * self.nx;
            for span in xs.chunks_exact(2) {
                let left = ((span[0] - self.x0) / self.g).ceil().max(0.0) as usize;
                let end = (((span[1] - self.x0) / self.g).floor() + 1.0).clamp(0.0, self.nx as f64) as usize;
                for x in left..end { self.block[row + x] |= mask }
            }
        }
    }

    /// Block the filled interior and inflate just the boundaries by each kind of
    /// copper's radius and clearance. The grid margin covers diagonal steps and
    /// the nearest-cell lookup during shortcut sampling (at most half a cell apart).
    /// Add the curve approximation error to the grid margin on outer and inner rings.
    fn protect(&mut self, poly: &ZonePolygon, layer: usize, mask: u8, track: f64, via: f64, micro: f64) {
        let margin = self.g + poly.margin;
        let pad = track.max(via).max(micro) + margin;
        let (x0, y0, x1, y1) = poly.bounds;
        let end = self.at(self.nx * self.ny - 1);
        if x1 < self.x0 - pad || y1 < self.y0 - pad || x0 > end.0 + pad || y0 > end.1 + pad { return }
        let mask = if mask & TRACK != 0 { mask | ZONE_TRACK } else { mask };
        self.paint(&poly.rings, layer, mask);
        let full = mask & (TRACK | ZONE_TRACK | VIA | UVIA);
        let bits = |[t, v, u]: [bool; 3]| full & ((if t { TRACK | ZONE_TRACK } else { 0 }) | (if v { VIA } else { 0 }) | (if u { UVIA } else { 0 }));
        let limits = [track, via, micro].map(|r| (r + margin).powi(2));
        for ring in &poly.rings {
            for (&a, &z) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                let bb = Shape::Capsule(a, z, 0.0).bbox();
                if bb.2 < self.x0 - pad || bb.3 < self.y0 - pad || bb.0 > end.0 + pad || bb.1 > end.1 + pad { continue }
                let (x0, y0, x1, y1) = self.cells(bb, pad);
                let (dx, dy) = (z.0 - a.0, z.1 - a.1); let half = pad * dx.hypot(dy) / dy.abs() + self.g;
                for y in y0..=y1 {
                    // the part of the row within reach of the edge's line: the box of a long diagonal edge is mostly empty
                    let (mut from, mut to) = (x0, x1);
                    if half.is_finite() { let mid = a.0 + (self.y0 + y as f64 * self.g - a.1) * dx / dy - self.x0;
                        from = from.max(((mid - half) / self.g).max(0.0) as usize); to = to.min(((mid + half) / self.g).max(0.0) as usize + 1) }
                    if from > to { continue }
                    self.stamp(layer, (from, y, to, y), full, |p| { let q = p.sub(seg_near(p, a, z)); let d2 = q.0 * q.0 + q.1 * q.1;
                        // Squares settle all but a cell within a billionth of a limit: that one is measured in full, so the rounding decides.
                        let (inner, outer) = (limits.map(|l| d2 < l * (1.0 - 1e-9)), limits.map(|l| d2 < l * (1.0 + 1e-9)));
                        if inner == outer { bits(inner) } else { let d = q.len() - margin; bits([d < track, d < via, d < micro]) } });
                }
            }
        }
    }

    fn clear_of_zones(&self, p: P, layer: usize) -> bool {
        let x = ((p.0 - self.x0) / self.g).round().clamp(0.0, (self.nx - 1) as f64) as usize;
        let y = ((p.1 - self.y0) / self.g).round().clamp(0.0, (self.ny - 1) as f64) as usize;
        self.block[(layer * self.ny + y) * self.nx + x] & ZONE_TRACK == 0
    }
}
// Tests: how many cells were measured against a shape
#[cfg(test)] thread_local! { static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) } }
// Tests: (search with no estimate at all, then every search's steps and the cost of the way it found)
#[cfg(test)] thread_local! { static SEARCHED: std::cell::RefCell<(bool, Vec<(usize, Option<f32>)>)> = const { std::cell::RefCell::new((false, vec![])) } }
/// The cheapest way found to each state so far, f32::MAX for none. Kept with the bits of f32::MAX turned round, so that "none" is all
/// zeros: the memory comes zeroed, and the part of a window the search never reaches is never written, nor even mapped.
struct Costs(Vec<u32>);
impl Costs {
    fn new(states: usize) -> Self { Costs(vec![0; states]) }
    fn get(&self, s: usize) -> f32 { f32::from_bits(self.0[s] ^ f32::MAX.to_bits()) }
    fn set(&mut self, s: usize, cost: f32) { self.0[s] = cost.to_bits() ^ f32::MAX.to_bits() }
    /// Was any of this cell's eight directions reached?
    fn reached(&self, cell: usize) -> bool { (cell * 8..cell * 8 + 8).any(|s| self.get(s) < f32::MAX) }
}
#[derive(PartialEq)] struct Node(f32, u32);
impl Eq for Node {}
impl Ord for Node { fn cmp(&self, o: &Self) -> std::cmp::Ordering { o.0.partial_cmp(&self.0).unwrap_or(std::cmp::Ordering::Equal) } }
impl PartialOrd for Node { fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(o)) } }

/// The windows a connection is searched in, round the net's box `bb`: 1.5 mm, then 5 mm, then (when those find no way) a wide one for a long
/// detour, half the net's larger side round it and 15 mm at least, bounded by the board's outline `ob` (none without an outline, or when the
/// outline leaves it no larger than the 5 mm one). The search's grid coarsens to keep the wide one under the same 40 million states.
pub fn windows(bb: (f64, f64, f64, f64), ob: Option<(f64, f64, f64, f64)>) -> Vec<(f64, f64, f64, f64)> {
    let round = |m: f64| (bb.0 - m, bb.1 - m, bb.2 + m, bb.3 + m);
    let mut out = vec![round(1.5), round(5.0)];
    if let Some(ob) = ob { let (m, f) = ((0.5 * (bb.2 - bb.0).max(bb.3 - bb.1)).max(15.0), round(5.0));
        let w = ((bb.0 - m).max(ob.0 - 0.5).min(f.0), (bb.1 - m).max(ob.1 - 0.5).min(f.1), (bb.2 + m).min(ob.2 + 0.5).max(f.2), (bb.3 + m).min(ob.3 + 0.5).max(f.3));
        if f.0 - w.0 > 1.0 || f.1 - w.1 > 1.0 || w.2 - f.2 > 1.0 || w.3 - f.3 > 1.0 { out.push(w) } }
    out
}

/// At least how much a way from each grid cell to the nearest target cell costs (`target`: is this item of the net one?), whatever the
/// layer: the eight-way distance over an empty grid. No step costs less than its length and a via only adds, so it is never more than the
/// true cost and the way found stays a cheapest one. Two passes over the grid, however many pads the net has. Whole ten-thousandths of
/// a cell (a diagonal step is 1.4142, as in the search), so nothing is lost to rounding on the way. No target on the grid: 0 everywhere.
fn to_go(gr: &Grid, target: impl Fn(u32) -> bool) -> Vec<f32> {
    const FAR: u32 = u32::MAX / 2; let (nx, ny) = (gr.nx, gr.ny); let n = nx * ny;
    let mut d = vec![FAR; n];
    for (lc, id) in gr.own.iter().enumerate() { if *id != 0 && target(*id) { d[lc % n] = 0 } }
    for y in 0..ny { for x in 0..nx { let c = y * nx + x; let mut m = d[c];
        if x > 0 { m = m.min(d[c - 1] + 10_000) }
        if y > 0 { m = m.min(d[c - nx] + 10_000); if x > 0 { m = m.min(d[c - nx - 1] + 14_142) } if x + 1 < nx { m = m.min(d[c - nx + 1] + 14_142) } }
        d[c] = m } }
    for y in (0..ny).rev() { for x in (0..nx).rev() { let c = y * nx + x; let mut m = d[c];
        if x + 1 < nx { m = m.min(d[c + 1] + 10_000) }
        if y + 1 < ny { m = m.min(d[c + nx] + 10_000); if x > 0 { m = m.min(d[c + nx - 1] + 14_142) } if x + 1 < nx { m = m.min(d[c + nx + 1] + 14_142) } }
        d[c] = m } }
    d.into_iter().map(|v| if v >= FAR { 0.0 } else { (v as f64 * gr.g / 10_000.0) as f32 }).collect()
}

/// Steps after which a search asks [`flood`] whether there is a way at all: an easy net is done before that and pays nothing.
const FLOOD_AFTER: usize = 200_000;
/// [`FLOOD_AFTER`], or never with `BACKPLANE_ROUTE_FLOOD=0`: a search without a way then runs until its queue or its step budget is empty.
fn flood_after() -> usize {
    #[cfg(test)] if let Some(n) = ASK_AFTER.get() { return n }
    static AFTER: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *AFTER.get_or_init(|| if std::env::var("BACKPLANE_ROUTE_FLOOD").is_ok_and(|v| v == "0") { usize::MAX } else { FLOOD_AFTER })
}
#[cfg(test)] thread_local! { static ASK_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) }; static SHUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
/// A set of grid cells, one bit each.
struct Cells(Vec<u64>);
impl Cells {
    fn new(n: usize) -> Self { Cells(vec![0; n.div_ceil(64)]) }
    fn has(&self, i: usize) -> bool { self.0[i / 64] >> (i % 64) & 1 != 0 }
    /// Put in; true when it was not in yet.
    fn add(&mut self, i: usize) -> bool { let (w, b) = (&mut self.0[i / 64], 1u64 << (i % 64)); let new = *w & b == 0; *w |= b; new }
}
/// Every cell a way from `starts` can come to, when none of them is a target: there is no way then. None: a target can be reached, or `stop`
/// said the time is up. It makes every move the search makes (`hops`: the layers a via leads to from this cell and layer) and does not hold
/// it to the search's rule on sharp turns, so it never misses a way the search would find. One visit a cell where the search has eight states.
fn flood(gr: &Grid, starts: impl Iterator<Item = usize>, tracks: impl Fn(usize) -> bool, hops: impl Fn(usize, usize, &mut dyn FnMut(usize)), target: impl Fn(usize) -> bool, stop: impl Fn() -> bool) -> Option<Cells> {
    let n = gr.nx * gr.ny; let mut seen = Cells::new(n * gr.nl); let mut todo: Vec<u32> = vec![];
    for lc in starts { if seen.add(lc) { todo.push(lc as u32) } }
    let mut visits = 0usize;
    while let Some(lc) = todo.pop() {
        let lc = lc as usize; let (l, c) = (lc / n, lc % n);
        if target(lc) { return None }
        visits += 1; if visits & 65_535 == 0 && stop() { return None }
        if tracks(l) {
            let (x, y) = (c % gr.nx, c / gr.nx);
            for cy in y.saturating_sub(1)..=(y + 1).min(gr.ny - 1) { for cx in x.saturating_sub(1)..=(x + 1).min(gr.nx - 1) {
                let to = l * n + cy * gr.nx + cx; if gr.block[to] & TRACK == 0 && seen.add(to) { todo.push(to as u32) } } }
        }
        hops(l, c, &mut |l2| { let to = l2 * n + c; if gr.block[to] & TRACK == 0 && seen.add(to) { todo.push(to as u32) } });
    }
    Some(seen)
}

/// The items a point can be too near to, by where it is: each square of the box `bb` lists the items whose own box comes within their reach of
/// it (how near a point may matter to them). An item not listed for a point is further from it than its reach, so it need not be measured.
struct Near { x0: f64, y0: f64, side: f64, nx: usize, ny: usize, lists: Vec<Vec<u32>> }
impl Near {
    fn new(bb: (f64, f64, f64, f64), items: impl Iterator<Item = ((f64, f64, f64, f64), f64)>) -> Self {
        let (w, h) = ((bb.2 - bb.0).max(0.0), (bb.3 - bb.1).max(0.0)); let side = (w * h / 40_000.0).sqrt().max(w.max(h) / 1_000.0).max(0.25);
        let (nx, ny) = ((w / side) as usize + 1, (h / side) as usize + 1);
        let mut near = Near { x0: bb.0, y0: bb.1, side, nx, ny, lists: vec![vec![]; nx * ny] };
        for (i, (ib, reach)) in items.enumerate() { let m = reach + 0.001; // (over what rounding can do)
            if ib.2 + m < bb.0 || ib.0 - m > bb.2 || ib.3 + m < bb.1 || ib.1 - m > bb.3 { continue }
            let ((x0, y0), (x1, y1)) = (near.square(P(ib.0 - m, ib.1 - m)), near.square(P(ib.2 + m, ib.3 + m)));
            for y in y0..=y1 { for x in x0..=x1 { near.lists[y * nx + x].push(i as u32) } } }
        near
    }
    fn square(&self, p: P) -> (usize, usize) { ((((p.0 - self.x0) / self.side).max(0.0) as usize).min(self.nx - 1), (((p.1 - self.y0) / self.side).max(0.0) as usize).min(self.ny - 1)) }
    fn at(&self, p: P) -> &[u32] { let (x, y) = self.square(p); &self.lists[y * self.nx + x] }
}

fn find(u: &mut Vec<usize>, mut i: usize) -> usize { while u[i] != i { u[i] = u[u[i]]; i = u[i] } i }

/// Connect everything of `net` that is not connected yet, with tracks `o.width` wide that keep the clearance of the net's class (and
/// of each neighbour's) to all other copper, holes and the board's edge. What was routed joins the board (the next net sees it).
/// Err names what is still apart when no way was found; the copper routed before that stays in `Routed` of the error's first field.
pub fn route_net(b: &mut Board, net: &str, o: &Opts) -> Result<Routed, (Routed, String)> {
    prof!("kicad.route.net");
    let mut out = Routed::default();
    for _ in 0..64 {
        if o.deadline.map_or(false, |d| std::time::Instant::now() >= d) { return Err((out, "the time budget ran out".into())) }
        match step(b, net, o, &mut out.diagnostics) { Ok(None) => return Ok(out), Err(e) => return Err((out, e)),
            Ok(Some(r)) => { for (a, z, l) in &r.tracks { b.items.push(Item { shape: Shape::Capsule(*a, *z, o.width / 2.0), layers: 1 << l, net: net.into(), kind: Kind::Track, of: Default::default(), smd: false }) }
                for (p, s) in &r.vias { b.push_via(s.item_at(*p, net, &b.layers), *p, s.drill, s.ty == "VT_MICRO") }
                out.length += r.length; out.tracks.extend(r.tracks); out.vias.extend(r.vias) } }
    }
    Err((out, "more than 64 connections on one net".into()))
}
fn name(it: &Item, layers: &[String]) -> String {
    let l = (0..layers.len()).find(|i| it.layers & 1 << i != 0).map(|i| layers[i].as_str()).unwrap_or("");
    match it.kind { Kind::Pad => format!("{}.{}", it.of.0, it.of.1), Kind::Via => { let c = it.shape.anchor(P(0.0, 0.0)); format!("the via at {:.3},{:.3}", c.0, c.1) }, _ => { let c = it.shape.anchor(P(0.0, 0.0)); format!("the track near {:.3},{:.3} on {l}", c.0, c.1) } }
}
/// One connection: from the net's first group of joined copper to the nearest other group. None: the net is all one group.
fn step(b: &Board, net: &str, o: &Opts, diagnostics: &mut Value) -> Result<Option<Routed>, String> {
    let own: Vec<usize> = (0..b.items.len()).filter(|i| b.items[*i].net == net && matches!(b.items[*i].kind, Kind::Pad | Kind::Track | Kind::Via)).collect();
    if own.len() < 2 { return if own.is_empty() { Err(format!("no pad, track or via is on net `{net}`")) } else { Ok(None) } }
    let clr = b.net_clearance(net); let nl = b.layers.len();
    let padl = own.iter().map(|i| &b.items[*i]).flat_map(|it| it.shape.pieces(it.layers))
        .fold(0u64, |m, (bits,_,_)| m | bits);
    let spans: Vec<Span> = if !o.vias { vec![] } else { let mut s: Vec<Span> = b.spans.clone();
        if s.is_empty() && nl > 1 { s.push(Span { from: 0, to: nl - 1, ty: "VT_THROUGH".into(), size: 0.6, drill: 0.3, n: 0, like: Value::Null }) }
        for x in &mut s {
            if let Some((size, drill)) = o.via { x.size = size; x.drill = drill; x.like = Value::Null }
            else if x.like.is_object() {
                // An inherited drill follows the destination net, even when
                // the template came from a different class.
                let explicit = mm(&x.like["pad_stack"]["drill"]["diameter"]["x_nm"]);
                x.drill = b.via_drill(net, x.ty == "VT_MICRO", explicit);
                if x.drill <= 0. { x.drill = x.size }
            }
        }
        s };
    let (all_vias, has_micro) = (spans.iter().map(|s| s.n).sum::<usize>(), spans.iter().any(|s| s.ty == "VT_MICRO"));
    // A via's drill crosses the span, but only layers with a ring can
    // terminate a trace. A size override above emits a fresh normal stack.
    let landings: Vec<u64> = spans.iter().map(|s| {
        if s.ty == "VT_MICRO" || s.like["pad_stack"]["unconnected_layer_removal"] == "ULR_START_END_ONLY" {
            (1 << s.from) | (1 << s.to)
        } else { (s.from..=s.to).fold(0, |m, i| m | 1 << i) }
    }).collect();
    // A through pad or existing via must not implicitly enable plane tracks.
    let route: u64 = if o.layers.is_empty() { (1u64 << nl) - 1 } else { o.layers.iter().fold(0, |m, l| m | 1 << l) | padl };
    let track_blocked = if o.planes { 0 } else { o.layers.iter().fold(b.planes, |m, l| m & !(1u64 << l)) };
    // The grid has separate masks for mechanical and laser vias. In each
    // group the widest copper and largest drill may belong to different spans.
    let micro = |s: &&Span| s.ty == "VT_MICRO";
    let viar = spans.iter().filter(|s| !micro(s)).map(|s| s.size / 2.0).fold(0.0, f64::max); let drillr = spans.iter().filter(|s| !micro(s)).map(|s| s.drill / 2.0).fold(0.0, f64::max);
    let uviar = spans.iter().filter(micro).map(|s| s.size / 2.0).fold(0.0, f64::max);
    // the bits this search reads: without a via of a kind, its cells need no measuring
    let used = TRACK | (if spans.len() > spans.iter().filter(micro).count() { VIA } else { 0 }) | (if has_micro { UVIA } else { 0 });
    let udrillr = spans.iter().filter(micro).map(|s| s.drill / 2.0).fold(0.0, f64::max);
    // the board's own conventions: a layer it hardly routes on costs a quarter more, a drilled via on a board of laser micro vias costs by how
    // rare its kind is there
    let per: Vec<usize> = (0..nl).map(|l| b.items.iter().filter(|i| i.kind == Kind::Track && i.layers == 1 << l).count()).collect(); let most = per.iter().copied().max().unwrap_or(0);
    // (when planes: true, a plane layer costs two and a half times the length so tracks still prefer signal layers)
    let lm: Vec<f32> = (0..nl).map(|l| if !o.layers.is_empty() || padl & 1 << l != 0 { 1.0 } else if b.planes & 1 << l != 0 { 2.5 } else if per[l] * 10 >= most { 1.0 } else { 1.25 }).collect();
    let rare: Vec<f32> = spans.iter().map(|s| if has_micro && s.ty != "VT_MICRO" && all_vias > 0 { 6.0 * (1.0 - s.n as f32 / all_vias as f32) } else { 0.0 }).collect();
    let bb = own.iter().map(|i| b.items[*i].shape.bbox()).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, x| (m.0.min(x.0), m.1.min(x.1), m.2.max(x.2), m.3.max(x.3)));
    let mut last = String::new();
    let out_of = |d: Option<std::time::Instant>| d.map_or(false, |d| std::time::Instant::now() >= d);
    let mut timed_out = false;
    // the finest grid searched so far, and whether a search there gave up: a coarser grid (the wide window's, on a large board) inflates
    // every obstacle by up to 0.75 of its cell, so its "no way" or "no room" proves nothing and never replaces an earlier "gave up"
    let (mut fine, mut gave) = (f64::MAX, false);
    // the board's outline (its box): what bounds the wide window
    let ob = b.items.iter().filter(|i| i.kind == Kind::Edge).map(|i| i.shape.bbox()).reduce(|m, x| (m.0.min(x.0), m.1.min(x.1), m.2.max(x.2), m.3.max(x.3)));
    for win in windows(bb, ob) {
        if timed_out || out_of(o.deadline) { timed_out = true; break }
        prof!("kicad.route.window");
        let (w, h) = (win.2 - win.0, win.3 - win.1);
        // a cell is a quarter of the track or finer; the whole search stays under 40 million states
        let mut g = (o.width / 8.0).clamp(0.0125, 0.025); // All layers have storage, even when the request restricts the tracks to one.
        let cap = 40_000_000 / (8 * nl);
        g = g.max((w * h / cap as f64).sqrt());
        while ((w / g).ceil() + 1.0) * ((h / g).ceil() + 1.0) > cap as f64 { g *= 1.001; }
        let (coarse, finer) = (g > fine * 1.001, fine); fine = fine.min(g);
        let mut gr = Grid { x0: win.0, y0: win.1, g, nx: (w / g).ceil() as usize + 1, ny: (h / g).ceil() as usize + 1, nl, block: vec![], own: vec![] };
        let n = gr.nx * gr.ny; gr.block = vec![0; n * nl]; gr.own = vec![0; n * nl];
        let eps = 0.75 * g; let mut uf: Vec<usize> = (0..own.len()).collect();
        let region = (gr.x0, gr.y0, gr.x0 + w, gr.y0 + h);
        let cull = (o.width * 0.5 + clr + viar + 1.0).max(2.0)
            .max((o.width / 2.).max(viar).max(uviar) + b.hole_clearance.max(b.hole_to_hole_min) + eps);
        for (k, it) in b.items.iter().enumerate() {
            let ib = it.shape.bbox(); if ib.2 < region.0 - cull || ib.0 > region.2 + cull || ib.3 < region.1 - cull || ib.1 > region.3 + cull { continue }
            if it.net == net && matches!(it.kind, Kind::Pad | Kind::Track | Kind::Via) {
                let me = own.iter().position(|x| *x == k).unwrap(); let (cx0, cy0, cx1, cy1) = gr.cells(ib, 0.0);
                for l in 0..nl { if it.layers & 1 << l == 0 { continue }
                    for cy in cy0..=cy1 { for cx in cx0..=cx1 { let c = cy * gr.nx + cx;
                        if !it.shape.conducts(gr.at(c), 1 << l) {
                            if it.smd && matches!(it.shape, Shape::PadStack(_)) && it.shape.dist_on(gr.at(c), 1 << l) == 0. {
                                gr.block[l * n + c] |= OWNPAD;
                            }
                            continue
                        }
                        let cell = &mut gr.own[l * n + c]; if *cell != 0 { let (a, z) = (find(&mut uf, *cell as usize - 1), find(&mut uf, me)); uf[a] = z } *cell = me as u32 + 1;
                        // no drilled via in an SMD pad of the net (a filled micro via may stand in one)
                        if it.kind == Kind::Pad && it.smd { gr.block[l * n + c] |= OWNPAD } } } }
                continue
            }
            if let Shape::Zone(poly) = &it.shape {
                let mask = used & if it.kind == Kind::KeepVias { VIA | UVIA } else { TRACK };
                for l in 0..nl {
                    if it.layers & (1 << l) != 0 {
                        gr.protect(poly, l, mask, o.width / 2.0, viar.max(drillr + b.hole_clearance), uviar);
                    }
                }
                continue
            }
            // A plated hole admits its own tracks, but a new drilled via still
            // has to clear the hole. Stacked laser vias may share a center.
            let own_hole = it.kind.is_hole() && it.net == net && !net.is_empty();
            let c0 = b.clr(clr, it);
            let (kt, kv) = (!own_hole && it.kind != Kind::KeepVias, it.kind != Kind::KeepTracks);
            let drill_gap = match it.kind { Kind::Edge => 0., Kind::Hole | Kind::LaserHole => b.hole_to_hole_min, _ => b.hole_clearance };
            let it_t = o.width / 2.0 + c0 + eps;
            let it_v = (if own_hole { 0. } else { viar + c0 }).max(drillr + drill_gap) + eps;
            let it_u = if own_hole && it.kind == Kind::LaserHole { 0. }
                else if it.kind == Kind::Hole { (if own_hole { 0. } else { uviar + c0 }).max(udrillr + drill_gap) + eps }
                else { uviar + c0 + eps };
            // (NEAR says nothing in a cell a track may not enter, so a cell with the other bits is done)
            let full = used & ((if kt { TRACK } else { 0 }) | (if kv { VIA | UVIA } else { 0 })); let near = matches!(it.kind, Kind::Pad | Kind::Track | Kind::Via);
            let bits = |d: f64| (if kt && d < it_t { TRACK } else if kt && near && d < it_t + ROOM { NEAR } else { 0 }) | full & ((if d < it_v { VIA } else { 0 }) | (if d < it_u { UVIA } else { 0 }));
            let cells = gr.cells(ib, (it_t + ROOM).max(it_v).max(it_u));
            for l in 0..nl { if it.layers & 1 << l == 0 { continue }
                if let Shape::Rect(c, hx, hy, deg, r) = &it.shape { let turn = deg.to_radians().sin_cos(); gr.stamp(l, cells, full, |p| bits(rect_dist(p, *c, (*hx, *hy, *r), turn))) }
                else { gr.stamp(l, cells, full, |p| bits(it.shape.dist_on(p, 1 << l))) } }
        }
        for pour in &b.pours {
            if pour.net == net {
                // An outline cannot establish that KiCad connected these pads.
                // Pad overrides, clearance and island removal all affect the fill.
                if !pour.filled { continue }
                // A pad or track can bridge islands, but the space between
                // them does not conduct. Group only items touching this island.
                let mut first = None;
                for (me, k) in own.iter().enumerate() {
                    let it = &b.items[*k];
                    if !it.shape.touches_pour(it.layers & (1 << pour.layer), &pour.poly) { continue }
                    if let Some(f) = first {
                        let (a, z) = (find(&mut uf, f), find(&mut uf, me));
                        uf[a] = z;
                    } else { first = Some(me) }
                }
                continue
            }
            // Inferred planes still allow through vias and penalize tracks on a plane retry.
            if b.planes & (1 << pour.layer) != 0 {
                let pb = pour.poly.bounds;
                if pb.2 < region.0 || pb.0 > region.2 || pb.3 < region.1 || pb.1 > region.3 { continue }
                gr.paint(&pour.poly.rings, pour.layer, POUR);
                continue
            }
            let gap = clr.max(b.net_clearance(&pour.net)).max(pour.clearance);
            // KiCad's filler clears both the annulus and the drill on a
            // foreign net, including when the drill belongs to a microvia.
            let via_gap = |copper: f64, drill: f64| (copper + gap).max(drill + b.hole_clearance);
            gr.protect(&pour.poly, pour.layer, used, o.width / 2.0 + gap,
                via_gap(viar, drillr), via_gap(uviar, udrillr));
        }
        // under a part with eight pads or more (an IC): a drilled via there costs more (kept on the first layer's cells: a drilled via is in every layer)
        for (r, _, poly) in &b.courtyards { if b.items.iter().filter(|i| i.kind == Kind::Pad && i.of.0 == *r).count() < 8 { continue }
            let pb = Shape::Poly(poly.clone()).bbox(); if poly.len() < 3 || pb.2 < region.0 || pb.0 > region.2 || pb.3 < region.1 || pb.1 > region.3 { continue }
            gr.paint(std::slice::from_ref(poly), 0, COURT); }
        // pads of one part and number are one (a part's two pads "1")
        let roots: Vec<usize> = (0..own.len()).map(|i| find(&mut uf, i)).collect();
        let src = roots[0]; if roots.iter().all(|r| *r == src) { return Ok(None) }
        let other = (0..own.len()).find(|i| roots[*i] != src).unwrap();
        let what = format!("{} and {}", name(&b.items[own[0]], &b.layers), name(&b.items[own[other]], &b.layers));
        // the box round every target, for what a failed search says
        let tb = (0..own.len()).filter(|i| roots[*i] != src).map(|i| b.items[own[i]].shape.bbox()).fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, x| (m.0.min(x.0), m.1.min(x.1), m.2.max(x.2), m.3.max(x.3)));
        let est = |p: P| { let (dx, dy) = ((tb.0 - p.0).max(p.0 - tb.2).max(0.0), (tb.1 - p.1).max(p.1 - tb.3).max(0.0)); (dx.max(dy) + 0.4142 * dx.min(dy)) as f32 };
        // the search's own estimate: a box round several pads says 0 everywhere between them, and the search would flood it
        let to_go = to_go(&gr, |id| roots[id as usize - 1] != src);
        #[cfg(test)] let to_go = if SEARCHED.with_borrow(|t| t.0) { vec![0.0; n] } else { to_go };
        prof!("kicad.route.search");
        let states = n * nl * 8; let mut cost = Costs::new(states); let mut from = vec![0u32; states]; /* the state before, plus one; 0: none */ let mut how = vec![0u8; states]; let mut heap = BinaryHeap::new();
        // start: every free cell of the source group, as a move in no direction yet (kept as all eight directions at once)
        for l in 0..nl { if route & 1 << l == 0 { continue } for c in 0..n { let id = gr.own[l * n + c]; if id != 0 && roots[id as usize - 1] == src && gr.block[l * n + c] & TRACK == 0 {
            for d in 0..8 { let s = (l * n + c) * 8 + d; cost.set(s, 0.0); heap.push(Node(to_go[c], s as u32)) } } } }
        let no_start = heap.is_empty();
        let ask = flood_after(); let mut shut: Option<Cells> = None; // the cells the source can come to, when the flood found no way out of them
        let (mut goal, mut pops, mut gave_up) = (None, 0usize, false); let steps = o.steps.unwrap_or_else(|| step_budget(n * route.count_ones() as usize));
        while let Some(Node(f, s)) = heap.pop() {
            let s = s as usize; let (lc, d) = (s / 8, s % 8); let (l, c) = (lc / n, lc % n); let gc = cost.get(s);
            if f > gc + to_go[c] + 1e-3 { continue }
            let id = gr.own[lc]; if id != 0 && roots[id as usize - 1] != src { goal = Some(s); break }
            pops += 1; if pops > steps || heap.len() >= HEAP_MAX { gave_up = true; break }
            if pops & 4095 == 0 && out_of(o.deadline) { timed_out = true; break }
            if pops == ask {
                prof!("kicad.route.flood");
                let source = (0..nl).filter(|l| route & 1 << l != 0).flat_map(|l| l * n..(l + 1) * n).filter(|lc| { let id = gr.own[*lc]; id != 0 && roots[id as usize - 1] == src && gr.block[*lc] & TRACK == 0 });
                let hops = |l: usize, c: usize, go: &mut dyn FnMut(usize)| for (si, sp) in spans.iter().enumerate().take(250) { if landings[si] & (1 << l) == 0 { continue }
                    if (sp.from..=sp.to).any(|k| gr.block[k * n + c] & (if sp.ty == "VT_MICRO" { UVIA } else { VIA | OWNPAD }) != 0) { continue }
                    for l2 in sp.from..=sp.to { if l2 != l && route & landings[si] & (1 << l2) != 0 { go(l2) } } };
                shut = flood(&gr, source, |l| track_blocked & (1u64 << l) == 0, hops, |lc| { let id = gr.own[lc]; id != 0 && roots[id as usize - 1] != src }, || out_of(o.deadline));
                #[cfg(test)] SHUT.set(SHUT.get() + shut.is_some() as usize);
                if shut.is_some() { break }
            }
            let (cx, cy) = ((c % gr.nx) as i32, (c / gr.nx) as i32);
            if track_blocked & (1u64 << l) == 0 {
                for (nd, (dx, dy)) in DIRS.iter().enumerate() {
                    let turn = { let t = (nd as i32 - d as i32).rem_euclid(8); t.min(8 - t) };
                    if turn > 2 && gc > 0.0 { continue }
                    let (x, y) = (cx + dx, cy + dy); if x < 0 || y < 0 || x >= gr.nx as i32 || y >= gr.ny as i32 { continue }
                    let c2 = y as usize * gr.nx + x as usize; if gr.block[l * n + c2] & TRACK != 0 { continue }
                    let fl = gr.block[l * n + c2]; let stepc = if dx * dy != 0 { 1.4142 * g } else { g } as f32 * lm[l] * if fl & POUR != 0 { 3.0 } else { 1.0 } * if fl & NEAR != 0 { 1.08 } else { 1.0 };
                    let nc = gc + stepc + if gc > 0.0 { [0.0, 0.08, 0.35][turn as usize] } else { 0.0 }; let s2 = (l * n + c2) * 8 + nd;
                    if nc < cost.get(s2) { cost.set(s2, nc); from[s2] = s as u32 + 1; how[s2] = 0; heap.push(Node(nc + to_go[c2], s2 as u32)) }
                }
            }
            for (si, sp) in spans.iter().enumerate().take(250) { if landings[si] & (1 << l) == 0 { continue }
                if (sp.from..=sp.to).any(|k| gr.block[k * n + c] & (if sp.ty == "VT_MICRO" { UVIA } else { VIA | OWNPAD }) != 0) { continue }
                for l2 in sp.from..=sp.to { if l2 == l || route & landings[si] & (1 << l2) == 0 || gr.block[l2 * n + c] & TRACK != 0 { continue }
                    // a via costs its detour's worth, more the more layers it drills through
                    let nc = gc + 1.0 + 0.4 * (sp.to - sp.from) as f32 + rare[si] + if sp.ty != "VT_MICRO" && gr.block[c] & COURT != 0 { 3.0 } else { 0.0 }; for nd in 0..8 { let s2 = (l2 * n + c) * 8 + nd; if nc < cost.get(s2) { cost.set(s2, nc); from[s2] = s as u32 + 1; how[s2] = si as u8 + 1; heap.push(Node(nc + to_go[c], s2 as u32)) } } } }
        }
        #[cfg(test)] SEARCHED.with_borrow_mut(|t| t.1.push((pops, goal.map(|s| cost.get(s)))));
        let Some(goal) = goal else {
            // Diagnose only a failed search. No obstacle maps or per-node logging in A*.
            if timed_out || out_of(o.deadline) { timed_out = true; break }
            if coarse && (no_start || (gave && !gave_up)) { continue }
            *diagnostics = diagnostics::failure(b, net, o, &gr, |lc| shut.as_ref().map_or_else(|| cost.reached(lc), |s| s.has(lc)), &own, &roots, est,
                route, no_start, !gave_up);
            if no_start { last = format!("{what}: the net's copper there has no room for a {} mm track at {clr} mm clearance", o.width); }
            else if gave_up { gave = true; last = format!("{what}: the search gave up after {pops} steps over a {w:.1} x {h:.1} mm window ({g:.3} mm grid): not proven unroutable (a way may need more layers or vias)") }
            else if coarse { last = format!("{what}: no way for a {} mm track at {clr} mm clearance on a {finer:.3} mm grid round the net, nor on a coarser {g:.3} mm one over a {w:.1} x {h:.1} mm window: not proven unroutable", o.width) }
            else { last = format!("{what}: no way for a {} mm track at {clr} mm clearance{}", o.width, if spans.is_empty() { " without vias" } else { "" }) }; continue };
        // the way back, as (point, layer)
        let mut path: Vec<(P, usize)> = vec![]; let mut via_at: HashMap<usize, usize> = HashMap::new(); let mut s = goal;
        loop { let lc = s / 8; path.push((gr.at(lc % n), lc / n)); if how[s] != 0 { via_at.insert(path.len() - 1, how[s] as usize - 1); } if from[s] == 0 { break } s = from[s] as usize - 1 }
        // (indices counted from the goal: turned round with the path)
        let last = path.len() - 1; let via_at: HashMap<usize, usize> = via_at.into_iter().map(|(k, v)| (last - k, v)).collect();
        path.reverse();
        // each end joins the copper it stands on at that copper's own point (a pad's centre, a track's centre line) when the short way there is clear
        let clear = |a: P, z: P, l: usize| { let k = (a.dist(z) / (g / 2.0)).ceil().max(1.0) as usize;
            (0..=k).all(|i| { let p = P(a.0 + (z.0 - a.0) * i as f64 / k as f64, a.1 + (z.1 - a.1) * i as f64 / k as f64);
                gr.clear_of_zones(p, l) && b.items.iter().all(|it| it.net == net || it.layers & 1 << l == 0 || it.kind == Kind::KeepVias || matches!(it.shape, Shape::Zone(_)) || it.shape.dist_on(p, 1 << l) >= o.width / 2.0 + b.clr(clr, it) - 1e-6) }) };
        let join = |(p, l): (P, usize)| -> Option<P> { let id = gr.own[l * n + (((p.1 - gr.y0) / g).round() as usize) * gr.nx + ((p.0 - gr.x0) / g).round() as usize]; if id == 0 { return None }
            let item = &b.items[own[id as usize - 1]];
            let (_, piece, _) = item.shape.pieces(1 << l).find(|(_, s, copper)| *copper && s.dist(p) == 0.)?;
            // A filled graphic has no pad centre to target. The grid endpoint is already on copper.
            if item.kind == Kind::Track && matches!(piece, Shape::Rect(..) | Shape::Circle(..)) { return None }
            let a = piece.anchor(p); (a != p && clear(p, a, l)).then_some(a) };
        let (head, tail) = (join(path[0]), join(*path.last().unwrap()));
        let lead = head.is_some() as usize;
        let mut pts: Vec<(P, usize)> = vec![]; if let Some(a) = head { pts.push((a, path[0].1)) } pts.extend(path); if let Some(a) = tail { let l = pts.last().unwrap().1; pts.push((a, l)) }
        // the way as runs of points, one a layer, with the via between each two
        let mut runs: Vec<(usize, Vec<P>)> = vec![(pts[0].1, vec![pts[0].0])]; let mut hops: Vec<usize> = vec![];
        for i in 1..pts.len() { if pts[i].1 != pts[i - 1].1 { hops.push(via_at.get(&(i - lead)).copied().unwrap_or(0)); runs.push((pts[i].1, vec![pts[i].0])) } else { runs.last_mut().unwrap().1.push(pts[i].0) } }
        // pulled tight: the grid's small steps become one or two straight tracks (0, 45 or 90 degrees) wherever those keep the clearance
        // and a little over it, and no corner is made sharper than a right angle
        let pb = pts.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |m, (p, _)| (m.0.min(p.0), m.1.min(p.1), m.2.max(p.0), m.3.max(p.1)));
        let by: Vec<&Item> = b.items.iter().filter(|it| it.net != net && it.kind != Kind::KeepVias && !matches!(it.shape, Shape::Zone(_)) && { let ib = it.shape.bbox(); ib.0 < pb.2 + cull && ib.2 > pb.0 - cull && ib.1 < pb.3 + cull && ib.3 > pb.1 - cull }).collect();
        const ROOMS: [f64; 2] = [0.02, 0.003];
        // each item's clearance (none to a keepout), and the few items near each point: a long way asks for millions of points
        let gaps: Vec<Option<f64>> = by.iter().map(|it| (!matches!(it.kind, Kind::KeepTracks)).then(|| b.clr(clr, it))).collect();
        let near = Near::new(pb, by.iter().zip(&gaps).map(|(it, c)| (it.shape.bbox(), o.width / 2.0 + c.map_or(0.0, |c| c + ROOMS[0]))));
        let free = |a: P, z: P, l: usize, extra: f64| { let k = (a.dist(z) / (g / 2.0)).ceil().max(1.0) as usize;
            (0..=k).all(|i| { let p = P(a.0 + (z.0 - a.0) * i as f64 / k as f64, a.1 + (z.1 - a.1) * i as f64 / k as f64);
                gr.clear_of_zones(p, l) && near.at(p).iter().all(|i| { let it = by[*i as usize]; it.layers & 1 << l == 0 || it.shape.dist_on(p, 1 << l) >= o.width / 2.0 + gaps[*i as usize].map_or(0.0, |c| c + extra) - 1e-6 }) }) };
        let dirv = |p: P, q: P| { let d = q.sub(p); let n = d.len().max(1e-12); P(d.0 / n, d.1 / n) };
        let turn_ok = |u: Option<P>, v: P| u.map_or(true, |u| u.0 * v.0 + u.1 * v.1 >= -1e-6);
        let ways = |a: P, z: P| -> Vec<Vec<P>> { let (dx, dy) = (z.0 - a.0, z.1 - a.1);
            if dx.abs() < 1e-9 || dy.abs() < 1e-9 || (dx.abs() - dy.abs()).abs() < 1e-9 { return vec![vec![z]] }
            let m = dx.abs().min(dy.abs()); let d = P(dx.signum() * m, dy.signum() * m); vec![vec![P(a.0 + d.0, a.1 + d.1), z], vec![P(z.0 - d.0, z.1 - d.1), z]] };
        // (a long way among much copper takes this many seconds: it keeps to the time budget too, and a way not finished by then is not laid)
        'tight: for (l, v) in runs.iter_mut() { for _pass in 0..3 { if v.len() < 3 { break } let before = v.len();
            let mut out: Vec<P> = vec![v[0]]; let mut i = 0;
            while i + 1 < v.len() {
                let prev = (out.len() >= 2).then(|| dirv(out[out.len() - 2], out[out.len() - 1])); let mut took = None;
                // (first with a little room over the clearance; where the way itself has none, at the clearance)
                'far: for extra in ROOMS { let stride = ((v.len() - i) / 80).max(1); for j in (i + 2..v.len()).rev().step_by(stride) {
                    if out_of(o.deadline) { timed_out = true; break 'tight }
                    let after = (j + 1 < v.len()).then(|| dirv(v[j], v[j + 1]));
                    for w in ways(v[i], v[j]) { let mut a = v[i]; let mut u = prev; let mut ok = true;
                        for q in &w { if a.dist(*q) < 1e-9 { continue } let d = dirv(a, *q); if !turn_ok(u, d) || !free(a, *q, *l, extra) { ok = false; break } u = Some(d); a = *q }
                        if ok && after.map_or(true, |d| turn_ok(u, d)) { took = Some((j, w)); break 'far } } } }
                match took { Some((j, w)) => { out.extend(w); i = j } None => { out.push(v[i + 1]); i += 1 } }
            }
            out.dedup_by(|a, z| a.dist(*z) < 1e-9); *v = out; if v.len() >= before { break } } }
        if timed_out { break }
        let mut r = Routed::default();
        for (k, (l, v)) in runs.iter().enumerate() {
            if k > 0 { r.vias.push((v[0], spans[hops[k - 1]].clone())) }
            let mut i = 0;
            while i + 1 < v.len() { let a = v[i]; let mut j = i + 1; if a.dist(v[j]) < 1e-9 { i = j; continue } let d0 = dirv(a, v[j]);
                // run on while the direction holds
                while j + 1 < v.len() { if v[j].dist(v[j + 1]) < 1e-9 { j += 1; continue } let d1 = dirv(v[j], v[j + 1]); if (d0.0 - d1.0).abs() > 1e-6 || (d0.1 - d1.1).abs() > 1e-6 { break } j += 1 }
                r.length += a.dist(v[j]); r.tracks.push((a, v[j], *l)); i = j }
        }
        return Ok(Some(r));
    }
    if timed_out || out_of(o.deadline) { *diagnostics = Value::Null; return Err("the time budget ran out before a way was found".into()) }
    if diagnostics["pad_escape_impossible"] == true { last.push_str("; pad escape impossible on every allowed layer") }
    Err(last)
}

// ---- a place for a part ----------------------------------------------------------------------------------------------------

/// Where a part may stand so that its pad `pad` is as near to the point `to` as it can be (at most `within` mm): no courtyard over
/// another part's, no pad nearer to other nets' copper than the clearance. Answers the part's move (dx, dy), the turn in degrees
/// about its own place and the distance pad to point; `at` is the part's place now and `turns` the rotations to try.
pub fn place(b: &Board, reference: &str, pad: &str, at: P, to: P, within: f64, turns: &[f64]) -> Result<(P, f64, f64), String> {
    let mine: Vec<&Item> = b.items.iter().filter(|i| i.kind == Kind::Pad && i.of.0 == reference).collect();
    let anchor = mine.iter().find(|i| i.of.1 == pad).ok_or(format!("{reference} has no pad `{pad}`"))?.shape.pad_center();
    let yards: Vec<&(String, u64, Vec<P>)> = b.courtyards.iter().filter(|c| c.0 == reference).collect();
    let reach = within + mine.iter().map(|i| { let bb = i.shape.bbox(); (bb.2 - bb.0).max(bb.3 - bb.1) }).fold(0.0, f64::max) + 0.5;
    let moving: Vec<_> = b.items.iter().filter(|i| i.belongs_to_pad(reference)).collect();
    let near: Vec<&Item> = b.items.iter().filter(|i| !i.belongs_to_pad(reference) && !matches!(i.kind, Kind::KeepTracks | Kind::KeepVias) && { let bb = i.shape.bbox(); bb.0 < to.0 + reach + 3.0 && bb.2 > to.0 - reach - 3.0 && bb.1 < to.1 + reach + 3.0 && bb.3 > to.1 - reach - 3.0 }).collect();
    let step = 0.05; let k = (within / step).ceil() as i32; let mut cands: Vec<(f64, f64, P)> = vec![];
    for t in turns { for iy in -k..=k { for ix in -k..=k { let goal = P(to.0 + ix as f64 * step, to.1 + iy as f64 * step); let d = goal.dist(to); if d > within { continue }
        // the pad lands on `goal`: the part turns about `at`, then moves
        let (s, co) = t.to_radians().sin_cos(); let rel = anchor.sub(at); let turned = P(at.0 + rel.0 * co + rel.1 * s, at.1 - rel.0 * s + rel.1 * co);
        cands.push((d, *t, goal.sub(turned))) } } }
    cands.sort_by(|a, z| a.0.partial_cmp(&z.0).unwrap());
    let mut why: HashMap<String, usize> = HashMap::new();
    'c: for (_, t, by0) in cands {
        // a courtyard that overlaps another is pushed out of it the shortest way (a slot between two parts is found so), six times at most
        let mut by = by0; let mut last: Option<P> = None;
        for y in &yards { for round in 0..7 { let mv: Vec<P> = Shape::Poly(y.2.clone()).moved(at, t, by).corners();
            let Some((o, out)) = b.courtyards.iter().filter(|o| o.0 != reference && o.1 & y.1 != 0).find_map(|o| push_out(&mv, &o.2).map(|v| (o, v))) else { break };
            if round == 6 { *why.entry(format!("its courtyard would overlap {}'s", o.0)).or_default() += 1; continue 'c }
            let l = out.len().max(1e-9); last = Some(P(out.0 / l, out.1 / l)); by = P(by.0 + out.0 * (1.0 + 0.002 / l), by.1 + out.1 * (1.0 + 0.002 / l)) } }
        // pushed out of one part and close to the next (a slot): stand in the slot's middle, where the pads' gaps are even
        if let (Some(u), Some(y)) = (last, yards.first()) { let free = |s: f64| { let mv: Vec<P> = Shape::Poly(y.2.clone()).moved(at, t, P(by.0 + u.0 * s, by.1 + u.1 * s)).corners(); !b.courtyards.iter().any(|o| o.0 != reference && o.1 & y.1 != 0 && overlap(&mv, &o.2)) };
            let room = (1..=100).map(|k| k as f64 * 0.001).take_while(|s| free(*s)).last().unwrap_or(0.0); if room < 0.0995 { by = P(by.0 + u.0 * room / 2.0, by.1 + u.1 * room / 2.0) } }
        let d = { let (s, co) = t.to_radians().sin_cos(); let rel = anchor.sub(at); P(at.0 + rel.0 * co + rel.1 * s + by.0, at.1 - rel.0 * s + rel.1 * co + by.1).dist(to) };
        if d > within { *why.entry("the free places next to it are farther".to_string()).or_default() += 1; continue }
        // a pad too near other copper moves off it by what is missing (a track between a part's own pads leaves a few hundredths), five times at most
        let yard_free = |by: P| yards.iter().all(|y| { let mv: Vec<P> = Shape::Poly(y.2.clone()).moved(at, t, by).corners(); !b.courtyards.iter().any(|o| o.0 != reference && o.1 & y.1 != 0 && overlap(&mv, &o.2)) });
        let worst = |by: P| -> Option<(f64, P, String)> { let mut w: Option<(f64, P, String)> = None;
            for p in &moving {
                let own = b.net_clearance(&p.net);
                for (mask, piece, _) in p.shape.pieces(p.layers) {
                    let sh = piece.moved(at, t, by);
                    let bb = sh.bbox();
                    let mut pts = None;
                    for o in &near {
                        if o.layers & mask == 0 { continue }
                        let need = if p.kind.is_hole() && o.kind.is_hole() { b.hole_to_hole_min }
                            else if o.net == p.net && !o.net.is_empty() { continue }
                            else if p.kind.is_hole() && o.kind != Kind::Edge { b.hole_clearance }
                            else { b.clr(own, o) } + 0.0005;
                        let ob = o.shape.bbox();
                        if ob.0 > bb.2 + need || ob.2 < bb.0 - need || ob.1 > bb.3 + need || ob.3 < bb.1 - need { continue }
                        let pts = pts.get_or_insert_with(|| sh.samples(0.04));
                        let Some(&first) = pts.first() else { continue };
                        for (_, obstacle, _) in o.shape.pieces(o.layers & mask) {
                            let anchor = obstacle.anchor(first);
                            for q in pts.iter().copied().chain((sh.dist(anchor) == 0.).then_some(anchor)) {
                                let d0 = obstacle.dist(q);
                                if d0 < need && w.as_ref().is_none_or(|x| need - d0 > x.0) {
                                    let e = 1e-4;
                                    let gr = P(obstacle.dist(P(q.0 + e, q.1)) - obstacle.dist(P(q.0 - e, q.1)),
                                        obstacle.dist(P(q.0, q.1 + e)) - obstacle.dist(P(q.0, q.1 - e)));
                                    let l = gr.len();
                                    w = Some((need - d0, if l > 1e-12 { P(gr.0 / l, gr.1 / l) } else { P(0.0, 0.0) },
                                        format!("its pad {} would be too near {}", p.of.1, name(o, &b.layers))));
                                }
                            }
                        }
                    }
                }
            }
            w };
        for round in 0..6 { match worst(by) { None => break,
            Some((miss, dir, what)) => { if round == 5 || miss > 0.08 || dir == P(0.0, 0.0) { *why.entry(what).or_default() += 1; continue 'c }
                by = P(by.0 + dir.0 * (miss + 0.001), by.1 + dir.1 * (miss + 0.001)); if !yard_free(by) { *why.entry(what).or_default() += 1; continue 'c } } } }
        let d = { let (s, co) = t.to_radians().sin_cos(); let rel = anchor.sub(at); P(at.0 + rel.0 * co + rel.1 * s + by.0, at.1 - rel.0 * s + rel.1 * co + by.1).dist(to) };
        if d > within { *why.entry("the free places next to it are farther".to_string()).or_default() += 1; continue }
        // A courtyard or clearance adjustment can push the selected pad past its
        // partner. Compare the final pad centres, including for an explicit pad 2.
        if let [a, b] = mine.as_slice() {
            if a.of.1 != b.of.1 && !a.of.1.is_empty() && !b.of.1.is_empty() {
                let other = if a.of.1 == pad { b } else { a };
                if other.shape.moved(at, t, by).pad_center().dist(to) + 1e-6 < d {
                    *why.entry(format!("pad {} would face the pin instead of {pad}", other.of.1)).or_default() += 1;
                    continue;
                }
            }
        }
        return Ok((by, t, d));
    }
    let mut top: Vec<(String, usize)> = why.into_iter().collect(); top.sort_by(|a, z| z.1.cmp(&a.1));
    Err(format!("{reference}: no place within {within} mm of that point ({}): give a larger `within`, or move it yourself", top.iter().take(if std::env::var_os("KROUTE_DEBUG").is_some() { 12 } else { 3 }).map(|x| if std::env::var_os("KROUTE_DEBUG").is_some() { format!("{} x{}", x.0, x.1) } else { x.0.clone() }).collect::<Vec<_>>().join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pad(r: &str, n: &str, net: &str, c: P, hx: f64, hy: f64, deg: f64) -> Item { Item { shape: Shape::Rect(c, hx, hy, deg, 0.0), layers: 1, net: net.into(), kind: Kind::Pad, of: (r.into(), n.into()), smd: true } }
    fn board(items: Vec<Item>) -> Board { Board { layers: vec!["F.Cu".into(), "B.Cu".into()], items, min_clearance: 0.15, spans: vec![Span { from: 0, to: 1, ty: "VT_THROUGH".into(), size: 0.5, drill: 0.3, n: 1, like: Value::Null }], ..Default::default() } }
    fn opts() -> Opts { Opts { width: 0.2, layers: vec![], vias: true, via: None, planes: false, deadline: None, steps: None } }
    /// every routed track keeps its clearance to every other net's copper (the model's own check, exact)
    fn clean(b: &Board, net: &str, r: &Routed, w: f64) -> bool {
        r.tracks.iter().all(|(a, z, l)| Shape::Capsule(*a, *z, 0.0).samples(0.01).iter().all(|p| b.items.iter().all(|it| it.net == net || it.layers & 1 << l == 0 || it.shape.dist(*p) >= w / 2.0 + 0.15 - 1e-6)))
    }
    #[test] fn shapes() {
        assert!((Shape::Rect(P(0.0, 0.0), 1.0, 0.5, 0.0, 0.0).dist(P(2.0, 0.0)) - 1.0).abs() < 1e-9);
        // KiCad's angle: 90 degrees turns the long side onto y
        assert!(Shape::Rect(P(0.0, 0.0), 1.0, 0.1, 90.0, 0.0).dist(P(0.0, 0.9)) == 0.0 && Shape::Rect(P(0.0, 0.0), 1.0, 0.1, 90.0, 0.0).dist(P(0.9, 0.0)) > 0.7);
        // 45 degrees, counter-clockwise on a screen whose y runs down: the long side points up and to the right
        assert!(Shape::Rect(P(0.0, 0.0), 1.0, 0.1, 45.0, 0.0).dist(P(0.6, -0.6)) == 0.0 && Shape::Rect(P(0.0, 0.0), 1.0, 0.1, 45.0, 0.0).dist(P(0.6, 0.6)) > 0.5);
        assert!((Shape::Capsule(P(0.0, 0.0), P(1.0, 0.0), 0.1).dist(P(0.5, 0.3)) - 0.2).abs() < 1e-9);
        // a rounded corner is farther from a point off the corner than a square one, and its outline's samples are on it
        let rr = Shape::Rect(P(0.0, 0.0), 1.0, 0.5, 0.0, 0.2); assert!((rr.dist(P(2.0, 0.0)) - 1.0).abs() < 1e-9 && rr.dist(P(1.1, 0.6)) > 0.2 && rr.dist(P(0.9, 0.4)) == 0.0);
        assert!(rr.samples(0.1).iter().all(|q| rr.dist(*q) < 1e-9) && rr.samples(0.1).iter().any(|q| (q.0 - 1.0).abs() < 1e-9));
        let a = arc_pts(P(1.0, 0.0), P(0.0, 1.0), P(-1.0, 0.0), |_, _| 4); assert!(a.iter().all(|p| (p.len() - 1.0).abs() < 1e-9) && a[2].dist(P(0.0, 1.0)) < 1e-9);
        assert_eq!(hull(&[P(0.0, 0.0), P(1.0, 0.0), P(1.0, 1.0), P(0.0, 1.0), P(0.5, 0.5)]).len(), 4);
        let sq = |x: f64| vec![P(x, 0.0), P(x + 1.0, 0.0), P(x + 1.0, 1.0), P(x, 1.0)];
        assert!(overlap(&sq(0.0), &sq(0.5)) && !overlap(&sq(0.0), &sq(1.2)));
    }
    /// Check.kroute: a planned copper item against the board's own numbers.
    #[test] fn a_check_says_what_a_planned_track_would_violate() {
        let other = Item { shape: Shape::Capsule(P(0.0, 0.0), P(10.0, 0.0), 0.1), layers: 1, net: "A".into(), kind: Kind::Track, of: Default::default(), smd: false };
        let b = board(vec![other]);
        // 0.10 between the surfaces (centres 0.35 apart, radii 0.1 + 0.2): a violation naming the track, at the nearest point
        let v = check_item(&b, &Shape::Capsule(P(0.0, 0.35), P(10.0, 0.35), 0.2), 1, "B", Kind::Track, 0.0);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].against, "track [A]"); assert!((v[0].need - 0.15).abs() < 1e-9);
        assert!((v[0].actual - 0.05).abs() < 1e-6, "{}", v[0].actual); assert!((v[0].at.1 - 0.15).abs() < 1e-6);
        // 0.35 between the surfaces: clean, and the clearance the pair keeps is the board's minimum
        assert!(check_item(&b, &Shape::Capsule(P(0.0, 0.55), P(10.0, 0.55), 0.2), 1, "B", Kind::Track, 0.0).is_empty());
        // its own net's copper is allowed: it connects
        assert!(check_item(&b, &Shape::Capsule(P(0.0, 0.15), P(10.0, 0.15), 0.2), 1, "A", Kind::Track, 0.0).is_empty());
        // another copper layer: nothing to measure
        assert!(check_item(&b, &Shape::Capsule(P(0.0, 0.35), P(10.0, 0.35), 0.2), 2, "B", Kind::Track, 0.0).is_empty());
    }
    #[test] fn a_check_keeps_the_boards_own_numbers_for_the_edge_the_holes_and_the_keepouts() {
        let edge = Item { shape: Shape::Capsule(P(-1.0, -5.0), P(-1.0, 5.0), 0.0), layers: 1, net: String::new(), kind: Kind::Edge, of: Default::default(), smd: false };
        let hole = Item { shape: Shape::Circle(P(5.0, 0.0), 0.3), layers: 1, net: String::new(), kind: Kind::Hole, of: Default::default(), smd: false };
        let keep = Item { shape: Shape::Poly(vec![P(8.0, -1.0), P(10.0, -1.0), P(10.0, 1.0), P(8.0, 1.0)]), layers: 1, net: String::new(), kind: Kind::KeepTracks, of: Default::default(), smd: false };
        let b = Board { layers: vec!["F.Cu".into()], items: vec![edge, hole, keep], min_clearance: 0.15, edge_clearance: 0.3, hole_clearance: 0.3, ..Default::default() };
        // 0.2 of copper surface to the edge's line (centre 0.3 from it, the track 0.2 wide = radius 0.1): the board's own 0.3 is what is kept, not the net's 0.15
        let v = check_item(&b, &Shape::Capsule(P(-0.7, 0.0), P(4.0, 0.0), 0.1), 1, "A", Kind::Track, 0.0);
        assert_eq!(v.len(), 1, "{v:?}"); assert_eq!(v[0].against, "the board edge"); assert!((v[0].need - 0.3).abs() < 1e-9);
        assert!((v[0].actual - 0.2).abs() < 1e-6, "{}", v[0].actual);
        // the same track clear of the edge, but over the hole: copper-to-hole at the hole clearance
        let v = check_item(&b, &Shape::Capsule(P(0.0, 0.0), P(4.6, 0.0), 0.1), 1, "A", Kind::Track, 0.0);
        assert!(v.iter().any(|x| x.against == "a hole" && (x.need - 0.3).abs() < 1e-9), "{v:?}");
        // a keep-out for tracks: crossing it is a violation at 0, passing beside it is none, and a via does not care about this one
        let across = check_item(&b, &Shape::Capsule(P(6.0, 0.0), P(9.0, 0.0), 0.1), 1, "A", Kind::Track, 0.0);
        assert!(across.iter().any(|x| x.against == "a keep-out for tracks" && x.actual == 0.0), "{across:?}");
        let beside = check_item(&b, &Shape::Capsule(P(0.0, 2.0), P(9.0, 2.0), 0.2), 1, "A", Kind::Track, 0.0);
        assert!(!beside.iter().any(|x| x.against.contains("keep-out")), "{beside:?}");
        let via = check_item(&b, &Shape::Circle(P(9.0, 3.0), 0.3), 1, "A", Kind::Via, 0.15);
        assert!(!via.iter().any(|x| x.against.contains("keep-out")), "{via:?}");
        // a via's drill keeps the hole clearance to the holes (hole to hole), its copper the copper's
        let v = check_item(&b, &Shape::Circle(P(5.6, 0.0), 0.4), 1, "A", Kind::Via, 0.4);
        assert!(v.iter().any(|x| x.against == "a hole" && x.actual < 0.3), "{v:?}");
        assert!(check_item(&b, &Shape::Circle(P(7.0, 0.0), 0.4), 1, "A", Kind::Via, 0.4).iter().all(|x| x.against != "a hole"));
    }
    fn zone_fixture(spec: Value) -> Value {
        super::super::kedit::build(&serde_json::json!({"zone": spec})).unwrap().remove(0)
    }
    fn across(fps: &[Value], zones: &[Value], net: &str, layer: usize) -> Routed {
        let mut b = Board::from_raw(&["BL_F_Cu".into(), "BL_B_Cu".into()], fps.iter().map(|fp| (fp, P(1.,1.))), &[], &[], &[], zones, &[], &Value::Null, &Value::Null);
        for (r, x) in [("R1", 0.0), ("R2", 4.0)] {
            let mut p = pad(r, "1", net, P(x, 0.0), 0.2, 0.2, 0.0);
            p.layers = 1 << layer;
            b.items.push(p);
        }
        route_net(&mut b, net, &Opts { vias: false, layers: vec![layer], ..opts() }).unwrap()
    }
    fn avoids_center(r: &Routed, margin: f64) {
        let rect = Shape::Rect(P(2.0, 0.0), 0.5, 1.0, 0.0, 0.0);
        assert!(r.tracks.len() >= 3, "{r:?}");
        for (a, z, _) in &r.tracks {
            for p in Shape::Capsule(*a, *z, 0.0).samples(0.01) {
                assert!(rect.dist(p) >= margin - 1e-6, "{p:?} on {r:?}");
            }
        }
    }
    #[test] fn route_respects_rotated_and_flipped_footprint_keepouts() {
        use serde_json::json;
        // The instance on B.Cu already carries the flipped layer and mirrored local Y in KiCad IPC.
        for (side, sign, layer) in [("F.Cu", 1.0, 0), ("B.Cu", -1.0, 1)] {
            let zone = zone_fixture(json!({"keepout": true, "layer": side,
                "outline": [[1, 1.5*sign], [3, 1.5*sign], [3, 2.5*sign], [1, 2.5*sign]]}));
            let fp = json!({"layer": super::super::kedit::layer_enum(side),
                "position": {"x_nm": if layer == 0 { "0" } else { "4000000" }, "y_nm": "2000000"},
                "orientation": {"value_degrees": 90}, "definition": {"items": [zone]}});
            avoids_center(&across(std::slice::from_ref(&fp), &[], "ESP_EN", layer), 0.1);
            assert_eq!(across(&[fp], &[], "UART_TX", 1-layer).length, 4.0);
        }
    }
    #[test] fn rotated_footprint_preserves_the_routable_cutout() {
        use serde_json::json;
        let mut zone = zone_fixture(json!({"keepout": true, "layer": "F.Cu",
            "outline": [[0,-2], [4,-2], [4,6], [0,6]]}));
        let hole = zone_fixture(json!({"outline": [[1,-1], [3,-1], [3,5], [1,5]]}));
        zone["outline"]["polygons"][0]["holes"] = json!([hole["outline"]["polygons"][0]["outline"]]);
        let fp = json!({"position": {"y_nm": "2000000"}, "orientation": {"value_degrees": 90},
            "definition": {"items": [zone]}});
        let b = Board::from_raw(&["BL_F_Cu".into()], [(&fp,P(1.,1.))], &[], &[], &[], &[], &[], &Value::Null, &Value::Null);
        assert_eq!(b.items.len(), 2);
        for item in &b.items {
            assert!((item.shape.dist(P(2.0, 0.0)) - 1.0).abs() < 1e-9);
            assert_eq!(item.shape.dist(P(2.0, 1.5)), 0.0);
        }
        let cut = corridor::measure(&b, &json!({"EN": {}}),
            &json!({"net":"EN", "layer":"F.Cu", "from":[2,-3], "to":[2,3], "width":0.1, "gap":0.1})).unwrap();
        assert_eq!(cut["available_mm"], 2.0);
        assert_eq!(across(&[fp], &[], "EN", 0).length, 4.0);
    }

    #[test] fn full_circle_arc_blocks_the_disk_in_footprints_and_pours() {
        use serde_json::json;
        // A horizontal diameter above the route. A straight path misses the
        // diameter entirely but passes through the lower half of the disk.
        let start = json!({"x_nm": "1000000", "y_nm": "-400000"});
        let mid = json!({"x_nm": "3000000", "y_nm": "-400000"});
        let circle = json!({"polygons":[{"outline":{"closed":true,
            "nodes":[{"arc":{"start":start, "mid":mid, "end":start}}]}}]});
        let mut zone = zone_fixture(json!({"keepout": true, "outline": [[0,0], [1,0], [1,1]]}));
        zone["outline"] = circle.clone();
        let fp = json!({"definition":{"items":[zone]}});
        let mut pour = zone_fixture(json!({"net":"VIN_PWR", "clearance":0.2, "outline":[[-1,-2], [5,-2], [5,2], [-1,2]]}));
        pour["filled"] = json!(true);
        pour["filled_polygons"] = json!([{"layer":"BL_F_Cu", "shapes":circle}]);
        for (r, gap) in [(across(&[fp], &[], "ESP_EN", 0), 0.1), (across(&[], &[pour], "UART_TX", 0), 0.3)] {
            assert!(r.length > 4.0, "{r:?}");
            for (a, b, _) in r.tracks {
                assert!(seg_dist(P(2.0, -0.4), a, b) >= 1.0 + gap - 1e-6);
            }
        }
    }

    #[test] fn provisional_zone_does_not_connect_excluded_pads() {
        use serde_json::json;
        let zone = zone_fixture(json!({"net":"GND", "pad_connection":"none", "outline":[[0,0],[10,0],[10,10],[0,10]]}));
        let mut b = Board::from_raw(&["BL_F_Cu".into()], [], &[], &[], &[], &[zone], &[], &Value::Null, &Value::Null);
        for (reference, y) in [("R1",2.), ("R2",8.)] {
            let c = P(-0.2, y);
            let mut p = pad(reference, "1", "GND", c, 0.5, 0.5, 0.);
            p.shape = Shape::Circle(c, 0.5);
            b.items.push(p);
        }
        let r = route_net(&mut b, "GND", &Opts { vias:false, ..opts() }).unwrap();
        assert!(!r.tracks.is_empty(), "{r:?}");
    }

    fn ground_island(points: Value) -> Value {
        use serde_json::json;
        let mut z = zone_fixture(json!({"net":"GND", "outline":points}));
        z["filled"] = json!(true);
        z["filled_polygons"] = json!([{"layer":"BL_F_Cu","shapes":z["outline"]}]);
        z
    }

    fn pad_stack_board(kind: &str, stack: Value) -> Board {
        use serde_json::json;
        let fp = json!({"reference_field":{"text":{"text":{"text":"U1"}}},"definition":{"items":[{"@type":"kiapi.board.types.Pad", "number":"1",
            "id":{"value":"pad-one"}, "type":kind, "position":{}, "net":{"name":"GND"}, "pad_stack":stack}]}});
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_In2_Cu","BL_B_Cu"].map(str::to_owned);
        Board::from_raw(&layers, [(&fp,P(1.,1.))], &[], &[], &[], &[], &[], &json!({"min_clearance":{"value_nm":100000}}), &Value::Null)
    }

    fn offset_pth() -> Board {
        use serde_json::json;
        let mut b = pad_stack_board("PT_PTH", json!({"type":"PST_NORMAL",
            "drill":{"shape":"DS_CIRCLE","diameter":{"x_nm":1000000,"y_nm":1000000}},
            "copper_layers":[{"shape":"PSS_CIRCLE","offset":{"x_nm":350000},
                "size":{"x_nm":2000000,"y_nm":2000000}}]}));
        b.hole_clearance = 0.5;
        b
    }

    #[test] fn drill_clearance_routes_around_the_hole_of_an_offset_pad() {
        for layer in [0,1,3] {
            let mut b = offset_pth();
            for (r, y) in [("J1",-2.),("J2",2.)] {
                let mut pin = pad(r, "1", "SIG", P(-0.95,y), 0.1, 0.1, 0.);
                pin.layers = 1 << layer;
                b.items.push(pin);
            }
            let route = route_net(&mut b, "SIG", &Opts { vias:false, layers:vec![layer], ..opts() }).unwrap();
            assert!(!route.tracks.is_empty());
            for (a,z,l) in &route.tracks {
                assert_eq!(*l,layer);
                let gap = seg_dist(P(0.,0.), *a, *z) - 0.5 - 0.1;
                assert!(gap >= 0.5 - 1e-6, "drill gap {gap} on {layer}: {route:?}");
            }
        }
    }

    #[test] fn drill_clearance_is_independent_of_offset_copper_and_preserves_own_net_access() {
        let mut b = offset_pth();
        // A 0.2 mm trace clears the copper by 0.2 mm but the hole by only 0.35 mm.
        let line = |x| Shape::Capsule(P(x,-2.), P(x,2.), 0.1);
        let violations = check_item(&b, &line(-0.95), 1, "SIG", Kind::Track, 0.);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!((violations[0].actual - 0.35).abs() < 1e-6 && violations[0].need == 0.5);
        assert!(check_item(&b, &line(-1.11), 1, "SIG", Kind::Track, 0.).is_empty());
        assert!(check_item(&b, &line(0.), 1, "GND", Kind::Track, 0.).is_empty());
        b.hole_to_hole_min = 0.25;
        let via = |x| check_item(&b, &Shape::Circle(P(x,0.), 0.2), 1, "GND", Kind::Via, 0.2);
        assert_eq!(via(-0.8)[0].need, 0.25);
        assert!(via(-0.9).is_empty());
        assert!(place(&b,"U1","1",P(0.,0.),P(0.35,0.),0.1,&[0.]).is_ok());
        b.items.push(pad("J1","1","GND",P(-3.,0.),0.1,0.1,0.));
        let route = route_net(&mut b, "GND", &Opts { vias:false, ..opts() }).unwrap();
        assert!(!route.tracks.is_empty());
    }

    #[test] fn drill_clearance_follows_a_moved_pad_in_the_same_batch() {
        let mut b = offset_pth();
        b.items.push(Item { shape:Shape::Capsule(P(-0.95,-2.),P(-0.95,2.),0.1), layers:1,
            net:"SIG".into(), kind:Kind::Track, of:Default::default(), smd:false });
        // Only the drill clearance prevents this placement.
        assert!(place(&b,"U1","1",P(0.,0.),P(0.35,0.),0.01,&[0.]).is_err());
        assert_eq!(b.crossing_nets(&["U1".into()]), ["SIG"]);
        b.move_pads("U1", P(0.,0.), 90., P(3.,2.));
        assert!(b.crossing_nets(&["U1".into()]).is_empty());
        assert!(b.items[0].shape.pad_center().dist(P(3.,1.65)) < 1e-9);
        assert_eq!(b.items[1].shape.pad_center(), P(3.,2.));
    }

    #[test] fn drill_clearance_rotates_a_plated_slot_about_the_drill_position() {
        use serde_json::json;
        let mut b = pad_stack_board("PT_PTH", json!({"angle":{"value_degrees":90},
            "drill":{"shape":"DS_OBLONG","diameter":{"x_nm":1600000,"y_nm":600000}},
            "copper_layers":[{"shape":"PSS_OVAL","offset":{"x_nm":100000},
                "size":{"x_nm":2000000,"y_nm":1000000}}]}));
        b.hole_clearance = 0.5;
        let slot = b.items.iter().find(|it| it.kind == Kind::Hole).unwrap();
        assert!((slot.shape.dist(P(0.,1.2)) - 0.4).abs() < 1e-6);
        assert!((slot.shape.dist(P(1.2,0.)) - 0.9).abs() < 1e-6);
        assert_eq!(slot.layers, 0b1111);
        b.stage_ripup(&["pad-one"].into_iter().collect());
        assert!(b.items.is_empty());
    }

    fn route_pad_corner(mut board: Board, layer: usize, square: bool) {
        // The direct diagonal x + y = -1.8 clears a circle or a cut corner.
        // It goes through a square. Check the actual route after straightening.
        for (r, p) in [("J1", P(-2.4,0.6)), ("J2", P(0.6,-2.4))] {
            let mut item = pad(r, "1", "SIG", p, 0.1, 0.1, 0.);
            item.layers = 1 << layer;
            board.items.push(item);
        }
        let r = route_net(&mut board, "SIG", &Opts { vias:false, width:0.1, layers:vec![layer], ..opts() }).unwrap();
        let rect = Shape::Rect(P(0.,0.), 1.,1.,0.,0.);
        assert!(!r.tracks.is_empty());
        let mut gap = f64::MAX;
        for (a, b, l) in &r.tracks {
            assert_eq!(*l, layer);
            for p in Shape::Capsule(*a, *b, 0.).samples(0.01) { gap = gap.min(rect.dist(p)) }
        }
        assert_eq!(gap >= 0.15 - 1e-6, square, "layer {layer}, gap {gap}, {r:?}");
    }

    #[test] fn pad_stack_routes_with_the_copper_of_each_layer() {
        use serde_json::json;
        let size = json!({"x_nm":2000000,"y_nm":2000000});
        let mut stack = json!({"type":"PST_FRONT_INNER_BACK", "copper_layers":[
            {"layer":"BL_F_Cu", "shape":"PSS_CHAMFEREDRECT", "size":size, "chamfer_ratio":0.4, "chamfered_corners":{"top_left":true}},
            {"layer":"BL_In1_Cu", "shape":"PSS_CIRCLE", "size":size},
            {"layer":"BL_B_Cu", "shape":"PSS_RECTANGLE", "size":size}]});
        let mut b = pad_stack_board("PT_PTH", stack.clone());
        route_pad_corner(b.clone(), 3, true);
        for l in 0..3 { route_pad_corner(b.clone(), l, false) }
        // One plated barrel joins all the layers, even with vias forbidden.
        assert!(route_net(&mut b, "GND", &Opts { vias:false, ..opts() }).unwrap().tracks.is_empty());
        stack["type"] = json!("PST_CUSTOM");
        stack["copper_layers"].as_array_mut().unwrap().insert(0, json!({"layer":"BL_In2_Cu","shape":"PSS_RECTANGLE","size":size}));
        let b = pad_stack_board("PT_PTH", stack);
        for l in 0..4 { route_pad_corner(b.clone(), l, l >= 2) }
    }

    #[test] fn pad_stack_custom_copper_extends_beyond_a_circular_anchor() {
        use serde_json::json;
        let stack = json!({"type":"PST_NORMAL", "layers":["BL_F_Cu"], "copper_layers":[
            {"shape":"PSS_CUSTOM", "custom_anchor_shape":"PSS_CIRCLE", "size":{"x_nm":2000000,"y_nm":2000000},
             "custom_shapes":[{"shape":{"attributes":{"fill":{"fill_type":"GFT_FILLED"}},
                 "rectangle":{"top_left":{"x_nm":-1000000,"y_nm":-1000000},"bottom_right":{"x_nm":1000000,"y_nm":1000000}}}}]}]});
        let b = pad_stack_board("PT_SMD", stack);
        route_pad_corner(b.clone(), 0, true);
        route_pad_corner(b, 3, false);
    }

    #[test] fn pour_contact_uses_rounded_graphic_corners_on_the_board_and_in_footprints() {
        use serde_json::json;
        let layers = ["BL_F_Cu"].map(str::to_owned);
        for in_footprint in [false,true] {
            // At 109.03 only the island reaches the curved stroke. The pad
            // itself is well outside, so a direct grid contact cannot join it.
            for (fill, x, joined) in [
                ("GFT_FILLED",110.,false), ("GFT_FILLED",109.03,true),
                ("GFT_UNFILLED",110.,false), ("GFT_UNFILLED",109.03,true),
                ("GFT_UNFILLED",105.,false), ("GFT_FILLED",105.,true),
            ] {
                let graphic = json!({"@type":"kiapi.board.types.BoardGraphicShape",
                    "layer":"BL_F_Cu","net":{"name":"GND"},
                    "shape":{"attributes":{"fill":{"fill_type":fill},"stroke":{"width":{"value_nm":200000}}},
                        "rectangle":{"top_left":{"x_nm":100000000,"y_nm":100000000},
                        "bottom_right":{"x_nm":110000000,"y_nm":110000000},"corner_radius":{"value_nm":4000000}}}});
                let fp = json!({"definition":{"items":[graphic]}});
                let z = ground_island(json!([[x-0.2,x-0.2],[x+0.2,x-0.2],[x+0.2,x+0.2],[x-0.2,x+0.2]]));
                let shapes = if in_footprint { vec![] } else { vec![graphic] };
                let mut b = Board::from_raw(&layers,in_footprint.then_some((&fp,P(1.,1.))),&[],&[],&[],&[z],&shapes,&Value::Null,&Value::Null);
                b.items.push(pad("R2","1","GND",P(x,x),0.05,0.05,0.));
                let r = route_net(&mut b,"GND",&Opts { vias:false,..opts() }).unwrap();
                assert_eq!(r.tracks.is_empty(),joined,"{in_footprint} {fill} {x} {r:?}");
            }
        }
    }

    fn ring_board(mode: &str, layer: usize, zone_override: &str) -> Board {
        use serde_json::json;
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_In2_Cu","BL_B_Cu"].map(str::to_owned);
        let mut via = json!({"type":"VT_THROUGH","net":{"name":"GND"},"position":{},
            "pad_stack":{"type":"PST_NORMAL","unconnected_layer_removal":mode,
                "drill":{"start_layer":"BL_F_Cu","end_layer":"BL_B_Cu","diameter":{"x_nm":300000}},
                "copper_layers":[{"layer":"BL_F_Cu","size":{"x_nm":1200000,"y_nm":1200000}}]}});
        if !zone_override.is_empty() {
            via["zone_layer_overrides"] = json!([{"layer":layers[layer],"override":zone_override}]);
        }
        let mut island = ground_island(json!([[0.4,-1.],[4.,-1.],[4.,1.],[0.4,1.]]));
        island["layers"] = json!([layers[layer]]);
        island["filled_polygons"][0]["layer"] = json!(layers[layer]);
        let mut b = Board::from_raw(&layers, [], &[], &[], &[via], &[island], &[], &Value::Null, &Value::Null);
        let mut other = pad("R2","1","GND",P(3.,0.),0.2,0.2,0.);
        other.layers = 1 << layer;
        b.items.push(other);
        b
    }

    #[test] fn ring_removal_cannot_bridge_to_an_inner_island_or_allow_a_new_inner_landing() {
        // The nominal 0.6 mm radius overlaps the island. The 0.15 mm barrel does not.
        let mut b = ring_board("ULR_START_END_ONLY",1,"");
        let opts = Opts { layers:vec![1], steps:Some(3000), ..opts() };
        let result = route_net(&mut b,"GND",&opts);
        assert!(result.is_err(), "an endpoint-only template cannot reach In1.Cu: {result:?}");
        for layer in [0,3] {
            let mut b = ring_board("ULR_START_END_ONLY",layer,"");
            assert!(route_net(&mut b,"GND",&opts).unwrap().tracks.is_empty());
        }
        // A plain via is an available way to reach the inner pad.
        let mut b = ring_board("ULR_START_END_ONLY",1,"");
        let r = route_net(&mut b,"GND",&Opts { via:Some((0.5,0.2)), steps:None, ..opts }).unwrap();
        assert!(!r.tracks.is_empty() && !r.vias.is_empty(), "{r:?}");
    }

    #[test] fn ring_removal_applies_to_plated_pads_and_planned_blind_vias() {
        use serde_json::json;
        let mut stack = json!({"type":"PST_NORMAL","unconnected_layer_removal":"ULR_START_END_ONLY",
            "drill":{"start_layer":"BL_F_Cu","end_layer":"BL_B_Cu","diameter":{"x_nm":300000}},
            "copper_layers":[{"layer":"BL_F_Cu","shape":"PSS_CIRCLE","size":{"x_nm":1200000,"y_nm":1200000}}]});
        let b = pad_stack_board("PT_PTH",stack.clone());
        let p = P(0.45,0.);
        assert!(b.items[0].shape.conducts(p,1));
        assert!(b.items[0].shape.conducts(p,8));
        assert!(!b.items[0].shape.conducts(p,6));
        assert_eq!(b.items[1].layers,0b1111);
        stack["drill"]["start_layer"] = json!("BL_In1_Cu");
        let via = json!({"type":"VT_BLIND_BURIED","net":{"name":"GND"},"position":{},"pad_stack":stack});
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_In2_Cu","BL_B_Cu"].map(str::to_owned);
        let b = Board::from_raw(&layers, [], &[], &[], &[via], &[], &[], &Value::Null, &Value::Null);
        let planned = b.spans[0].item_at(P(0.,0.),"SIG",&b.layers);
        for item in [&b.items[0],&planned] {
            assert!(item.shape.conducts(p,2) && item.shape.conducts(p,8));
            assert!(!item.shape.conducts(p,4));
        }
        assert!(b.items.iter().any(|it| it.kind == Kind::Hole && it.layers == 0b1110));
    }

    #[test] fn ring_removal_keeps_net_class_drills_on_layers_without_rings() {
        use serde_json::json;
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_In2_Cu","BL_B_Cu"].map(str::to_owned);
        let via = json!({"type":"VT_THROUGH","net":{"name":"GND"},"position":{},
            "pad_stack":{"unconnected_layer_removal":"ULR_START_END_ONLY",
                "drill":{"start_layer":"BL_F_Cu","end_layer":"BL_B_Cu","diameter":{"x_nm":0}},
                "copper_layers":[{"layer":"BL_F_Cu","size":{"x_nm":1200000}}]}});
        let rules = json!({"hole_clearance":{"value_nm":200000}});
        let classes = json!({"GND":{"board":{"via_stack":{"drill":{"diameter":{"x_nm":300000}}},
            "microvia_stack":{"drill":{"diameter":{"x_nm":100000}}}}},
            "SIG":{"board":{"via_stack":{"drill":{"diameter":{"x_nm":400000}}}}}});
        let b = Board::from_raw(&layers, [], &[], &[], &[via], &[], &[], &rules, &classes);
        let line = |x| Shape::Capsule(P(x,-1.),P(x,1.),0.1);
        assert!(!check_item(&b,&line(0.44),2,"SIG",Kind::Track,0.).is_empty());
        assert!(check_item(&b,&line(0.46),2,"SIG",Kind::Track,0.).is_empty());
        assert_eq!(b.via_drill("GND",true,0.),0.1);
        assert_eq!(b.via_drill("SIG",false,0.),0.4);
        assert_eq!(b.via_drill("SIG",false,0.25),0.25);
    }

    #[test] fn ring_removal_uses_the_fill_override_for_conditional_connections() {
        for (mode, layer, state, connected) in [
            ("ULR_REMOVE",1,"ZLO_FORCE_NO_ZONE_CONNECTION",false),
            ("ULR_REMOVE",1,"ZLO_FORCE_FLASHED",true),
            ("ULR_REMOVE_EXCEPT_START_AND_END",2,"",false),
            ("ULR_REMOVE_EXCEPT_START_AND_END",0,"",true),
            ("ULR_KEEP",1,"",true),
        ] {
            let mut b = ring_board(mode,layer,state);
            assert!(b.spans[0].like.get("zone_layer_overrides").is_none());
            let r = route_net(&mut b,"GND",&Opts { layers:vec![layer], vias:false, ..opts() }).unwrap();
            assert_eq!(r.tracks.is_empty(),connected,"{mode} {layer} {state} {r:?}");
        }
    }

    #[test] fn variable_via_needs_contact_on_the_filled_layer() {
        use serde_json::json;
        let via = json!({"type":"VT_THROUGH","net":{"name":"GND"},"position":{},
            "pad_stack":{"type":"PST_FRONT_INNER_BACK","drill":{"start_layer":"BL_F_Cu","end_layer":"BL_B_Cu","diameter":{"x_nm":200000}},
                "copper_layers":[{"layer":"BL_F_Cu","size":{"x_nm":1000000,"y_nm":1000000}},
                    {"layer":"BL_In1_Cu","size":{"x_nm":600000,"y_nm":600000}},
                    {"layer":"BL_B_Cu","size":{"x_nm":500000,"y_nm":500000}}]}});
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_In2_Cu","BL_B_Cu"].map(str::to_owned);
        for (l, gap, connected) in [(3,0.4,false),(3,0.24,true),(0,0.4,true),(2,0.31,false),(2,0.29,true)] {
            let mut z = ground_island(json!([[gap,-1.],[4.,-1.],[4.,1.],[gap,1.]]));
            z["layers"] = json!([layers[l]]);
            z["filled_polygons"][0]["layer"] = json!(layers[l]);
            let mut b = Board::from_raw(&layers, [], &[], &[], std::slice::from_ref(&via), &[z], &[], &Value::Null, &Value::Null);
            let mut other = pad("R2","1","GND",P(3.,0.),0.2,0.2,0.);
            other.layers = 1 << l;
            b.items.push(other);
            let r = route_net(&mut b,"GND",&Opts { vias:false, layers:vec![l], ..opts() }).unwrap();
            assert_eq!(r.tracks.is_empty(),connected,"{l} {gap} {r:?}");
        }
    }

    #[test] fn drill_clearance_on_the_small_end_of_a_variable_via_respects_its_span() {
        use serde_json::json;
        let via = json!({"id":{"value":"via-one"},"type":"VT_BLIND_BURIED","net":{"name":"GND"},"position":{},
            "pad_stack":{"type":"PST_CUSTOM","drill":{"start_layer":"BL_In1_Cu","end_layer":"BL_B_Cu","diameter":{"x_nm":200000}},
                "copper_layers":[{"layer":"BL_In1_Cu","size":{"x_nm":1000000}},
                    {"layer":"BL_B_Cu","size":{"x_nm":500000}}]}});
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_B_Cu"].map(str::to_owned);
        let rules = json!({"hole_clearance":{"value_nm":400000},"min_clearance":{"value_nm":100000}});
        let mut b = Board::from_raw(&layers, [], &[], &[], &[via], &[], &[], &rules, &Value::Null);
        let line = Shape::Capsule(P(0.5,-1.),P(0.5,1.),0.1);
        assert!(check_item(&b,&line,1,"SIG",Kind::Track,0.).is_empty());
        let violations = check_item(&b,&line,4,"SIG",Kind::Track,0.);
        assert_eq!(violations.len(),1);
        assert!((violations[0].actual - 0.3).abs() < 1e-6 && violations[0].need == 0.4);
        b.stage_ripup(&["via-one"].into_iter().collect());
        assert!(b.items.is_empty());
        let span = &b.spans[0];
        let at = P(0.,0.);
        b.push_via(span.item_at(at,"GND",&b.layers), at, span.drill, false);
        assert_eq!(check_item(&b,&line,4,"SIG",Kind::Track,0.).len(),1);
        assert!(check_item(&b,&line,1,"SIG",Kind::Track,0.).is_empty());
    }

    #[test] fn variable_via_template_preserves_span_and_layer_diameters() {
        use serde_json::json;
        let via = json!({"type":"VT_BLIND_BURIED","net":{"name":"GND"},"position":{},
            "pad_stack":{"type":"PST_CUSTOM","drill":{"start_layer":"BL_In1_Cu","end_layer":"BL_B_Cu","diameter":{"x_nm":200000}},
                "copper_layers":[{"layer":"BL_B_Cu","size":{"x_nm":500000}},
                    {"layer":"BL_In2_Cu","size":{"x_nm":800000}},
                    {"layer":"BL_F_Cu","size":{"x_nm":600000}}]}});
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_In2_Cu","BL_B_Cu"].map(str::to_owned);
        let b = Board::from_raw(&layers, [], &[], &[], &[via], &[], &[], &Value::Null, &Value::Null);
        let planned = b.spans[0].item_at(P(2.,3.),"SIG",&b.layers);
        assert_eq!(planned.layers,0b1110);
        for (layer,radius) in [(1,0.3),(2,0.4),(3,0.25)] {
            assert!(planned.shape.conducts(P(2.+radius-0.001,3.),1 << layer));
            assert!(!planned.shape.conducts(P(2.+radius+0.001,3.),1 << layer));
            assert!((planned.shape.dist_on(P(3.,3.),1 << layer) - (1.-radius)).abs() < 1e-9);
        }
    }

    #[test] fn pad_stack_joins_only_real_islands_on_the_matching_layer() {
        use serde_json::json;
        let size = json!({"x_nm":2000000,"y_nm":2000000});
        let stack = json!({"type":"PST_CUSTOM","copper_layers":[
            {"layer":"BL_B_Cu","shape":"PSS_RECTANGLE","size":size},
            {"layer":"BL_F_Cu","shape":"PSS_CIRCLE","size":size}]});
        for layer in [0,1,2,3] {
            let mut b = pad_stack_board("PT_PTH", stack.clone());
            // Missing inner definitions inherit F.Cu. Only the back square touches.
            let z = ground_island(json!([[0.8,0.8],[4.,0.8],[4.,4.],[0.8,4.]]));
            b.pours.push(Pour::from_polygon(layer, &z["copper_settings"], &z["outline"]["polygons"][0], true).unwrap());
            let mut other = pad("R2", "1", "GND", P(3.,3.), 0.2,0.2,0.);
            other.layers = 1 << layer;
            b.items.push(other);
            let r = route_net(&mut b,"GND",&Opts { vias:false,..opts() }).unwrap();
            assert_eq!(r.tracks.is_empty(),layer==3,"{layer} {r:?}");
        }
    }

    #[test] fn pad_stack_custom_shape_transform_proxies_and_bounds() {
        use serde_json::json;
        let stack = json!({"type":"PST_NORMAL", "angle":{"value_degrees":90}, "layers":["BL_B_Cu"], "copper_layers":[
            {"shape":"PSS_CUSTOM", "custom_anchor_shape":"PSS_CIRCLE", "size":{"x_nm":500000,"y_nm":500000},
             "offset":{"x_nm":1000000},"custom_shapes":[
                {"shape":{"segment":{"start":{},"end":{"x_nm":1500000}},"attributes":{"stroke":{"width":{"value_nm":200000}}}}},
                {"pad_custom_shape_options":{"is_number_box":true},"shape":{"rectangle":{"top_left":{},"bottom_right":{"x_nm":5000000,"y_nm":5000000}}}},
                {"pad_custom_shape_options":{"is_thermal_spoke_template":true},"shape":{"segment":{"start":{},"end":{"y_nm":4000000}}}},
                {"shape":{"bezier":{"start":{},"control1":{"y_nm":2000000},"control2":{"x_nm":1000000},"end":{"x_nm":1000000}}}}
            ]}]});
        let b = pad_stack_board("PT_SMD", stack);
        let s = &b.items[0].shape;
        assert!(s.pad_center().dist(P(0.,-1.)) < 1e-10);
        assert!(s.conducts(P(0.09,-2.5),8));
        assert!(s.dist_on(P(0.11,-2.5),8) > 0.);
        assert!(s.dist_on(P(4.,-1.),8) > 1.);
        // Bezier control bounds block other nets but never join an island.
        assert_eq!(s.dist_on(P(1.9,-1.5),8), 0.);
        assert!(!s.conducts(P(1.9,-1.5),8));
        let rotated = s.moved(P(0.,0.), -90., P(1.,2.));
        assert!(rotated.conducts(P(3.5,2.09),8));
    }

    #[test] fn pad_stack_ripup_requires_copper_on_the_track_layer() {
        use serde_json::json;
        let size = json!({"x_nm":2000000,"y_nm":2000000});
        let stack = json!({"type":"PST_CUSTOM","copper_layers":[
            {"layer":"BL_F_Cu","shape":"PSS_CUSTOM","custom_anchor_shape":"PSS_CIRCLE","size":size,
             "custom_shapes":[{"shape":{"bezier":{"start":{},"control1":{"y_nm":3000000},"control2":{"x_nm":1000000},"end":{"x_nm":1000000}}}}]},
            {"layer":"BL_B_Cu","shape":"PSS_RECTANGLE","size":size}]});
        let mut b = pad_stack_board("PT_PTH", stack);
        for (net, pos, layers) in [("FRONT",P(0.9,0.9),1),("BACK",P(0.9,0.9),8),("BOUND",P(0.8,2.9),1)] {
            b.items.push(Item {shape:Shape::Circle(pos,0.05),kind:Kind::Via,net:net.into(),layers,of:Default::default(),smd:false});
        }
        assert_eq!(b.crossing_nets(&["U1".into()]), ["BACK"]);
    }

    #[test] fn chamfered_pad_needs_real_copper_contact() {
        use serde_json::json;
        let fp = json!({"definition":{"items":[{"@type":"kiapi.board.types.Pad", "number":"1",
            "type":"PT_SMD","position":{}, "net":{"name":"GND"},
            "pad_stack":{"layers":["BL_F_Cu"],"copper_layers":[{"shape":"PSS_CHAMFEREDRECT",
                "size":{"x_nm":2000000,"y_nm":2000000},"chamfer_ratio":0.5,"chamfered_corners":{"bottom_right":true}}]}}]}});
        for (angle, edge, connected) in [(0.,0.8,false), (0.,0.49,true), (90.,0.8,true)] {
            let mut placed = fp.clone();
            placed["definition"]["items"][0]["pad_stack"]["angle"] = json!({"value_degrees":angle});
            let z = ground_island(json!([[edge,edge],[4,edge],[4,4],[edge,4]]));
            let mut b = Board::from_raw(&["BL_F_Cu".into()], [(&placed,P(1.,1.))], &[], &[], &[], &[z], &[], &Value::Null, &Value::Null);
            b.items.push(pad("R2", "1", "GND", P(3.,3.), 0.2, 0.2, 0.));
            let r = route_net(&mut b, "GND", &Opts { vias:false, ..opts() }).unwrap();
            assert_eq!(r.tracks.is_empty(), connected, "{angle} {edge} {r:?}");
        }
    }

    #[test] fn pad_corner_flags_offsets_and_rotation_follow_the_pad_frame() {
        use serde_json::json;
        let mut layer = json!({"shape":"PSS_CHAMFEREDRECT", "size":{"x_nm":2000000,"y_nm":2000000},
            "offset":{"x_nm":1000000}, "chamfer_ratio":0.5, "corner_rounding_ratio":0.1});
        for (key, sx, sy) in [("top_left",-1.,-1.), ("top_right",1.,-1.),
            ("bottom_right",1.,1.), ("bottom_left",-1.,1.)] {
            layer["chamfered_corners"] = json!({(key): true});
            let shape = pad_shape(&layer, P(2.,3.), 90.);
            assert_eq!(shape.pad_center(), P(2.,2.));
            assert!(shape.dist(P(2.+sy*0.8, 2.-sx*0.8)) > 0.4);
            assert_eq!(shape.dist(P(2.-sy*0.8, 2.+sx*0.8)), 0.);
            assert!(shape.dist(P(2.-sy*0.99, 2.+sx*0.99)) > 0.);
        }
        layer["shape"] = json!("PSS_TRAPEZOID");
        layer["trapezoid_delta"] = json!({"y_nm":1000000});
        let trap = pad_shape(&layer, P(-1.,0.), 0.);
        assert_eq!(trap.dist(P(1.3,0.9)), 0.);
        assert!(trap.dist(P(0.9,-0.9)) > 0.);
    }

    #[test] fn track_arc_contacts_the_pour_on_its_curve_only() {
        use serde_json::json;
        let arc = json!({"id":{"value":"arc1"}, "net":{"name":"GND"}, "layer":"BL_F_Cu","width":{"value_nm":100000},
            "start":{"x_nm":120000000,"y_nm":100000000}, "mid":{"x_nm":100000000,"y_nm":120000000},
            "end":{"x_nm":80000000,"y_nm":100000000}});
        // The first chord of an eight-segment approximation crosses x=119.239.
        // The copper of the actual 20 mm arc is beyond x=119.5 at this height.
        for (edge, connected) in [(119.3,false), (119.7,true)] {
            let z = ground_island(json!([[117,103.7],[edge,103.7],[edge,103.95],[117,103.95]]));
            let mut b = Board::from_raw(&["BL_F_Cu".into()], [], &[], std::slice::from_ref(&arc), &[], &[z], &[], &Value::Null, &Value::Null);
            b.items.push(pad("R2", "1", "GND", P(118.,103.8), 0.1, 0.1, 0.));
            let r = route_net(&mut b, "GND", &Opts { vias:false, ..opts() }).unwrap();
            assert_eq!(r.tracks.is_empty(), connected, "{edge} {r:?}");
        }
    }

    #[test] fn same_net_circular_pour_does_not_connect_a_pad_in_a_cutout() {
        use serde_json::json;
        let circle = |radius: i64| {
            let start = json!({"x_nm": radius, "y_nm": 0});
            json!({"closed":true, "nodes":[{"arc":{"start":start, "mid":{"x_nm":-radius, "y_nm":0}, "end":start}}]})
        };
        // The pads are at (0,0) and (4,0). Only the second touches the annulus.
        let mut z = zone_fixture(json!({"net":"GND", "outline":[[-5,-5], [5,-5], [5,5], [-5,5]]}));
        z["outline"] = json!({"polygons":[{"outline":circle(5_000_000)}]});
        let mut disk = z.clone();
        disk["filled"] = json!(true);
        disk["filled_polygons"] = json!([{"layer":"BL_F_Cu", "shapes":z["outline"]}]);
        assert!(across(&[], &[disk], "GND", 0).tracks.is_empty());
        assert_eq!(across(&[], std::slice::from_ref(&z), "GND", 0).length, 4.0, "only the fill proves connectivity");
        let mut ring = z["outline"].clone();
        ring["polygons"][0]["holes"] = json!([circle(1_000_000)]);
        let mut unfilled = z.clone();
        unfilled["outline"] = ring.clone();
        z["filled"] = json!(true);
        z["filled_polygons"] = json!([{"layer":"BL_F_Cu", "shapes":ring}]);
        for zone in [unfilled, z] {
            let r = across(&[], &[zone], "GND", 0);
            assert_eq!(r.length, 4.0, "the center pad needs a real track: {r:?}");
        }
    }

    #[test] fn same_net_arc_contact_distinguishes_a_submicron_gap_from_an_overlap() {
        use serde_json::json;
        let start = json!({"x_nm":1_000_000,"y_nm":0});
        let mid = json!({"x_nm":-1_000_000,"y_nm":0});
        let mut zone = zone_fixture(json!({"net":"GND", "outline":[[-2,-2], [6,-2], [6,2], [-2,2]]}));
        let mut fill = zone["outline"].clone();
        fill["polygons"][0]["holes"] = json!([{"closed":true, "nodes":[{"arc":{"start":start,"mid":mid,"end":start}}]}]);
        zone["filled"] = json!(true);
        zone["filled_polygons"] = json!([{"layer":"BL_F_Cu", "shapes":fill}]);
        let board = Board::from_raw(&["BL_F_Cu".into()], [], &[], &[], &[], &[zone], &[], &Value::Null, &Value::Null);
        for (radius, connected) in [(0.9995, false), (0.999999, false), (1., true), (1.000001, true)] {
            let mut b = board.clone();
            let mut p = pad("R1", "1", "GND", P(0., 0.), radius, radius, 0.);
            p.shape = Shape::Circle(P(0., 0.), radius);
            b.items.push(p);
            b.items.push(pad("R2", "1", "GND", P(4., 0.), 0.2, 0.2, 0.));
            let r = route_net(&mut b, "GND", &Opts { vias:false, ..opts() }).unwrap();
            assert_eq!(r.tracks.is_empty(), connected, "radius={radius} {r:?}");
        }
    }

    #[test] fn semicircle_contact_and_containment_use_the_arc_in_either_direction() {
        use serde_json::json;
        let top = json!({"x_nm":0, "y_nm":-1_000_000});
        let bottom = json!({"x_nm":0, "y_nm":1_000_000});
        let mid = json!({"x_nm":1_000_000, "y_nm":0});
        for (a, b) in [(&top, &bottom), (&bottom, &top)] {
            // The straight closing edge is the vertical diameter.
            let ring = ZonePolygon::parse(&json!({"outline":{"nodes":[{"arc":{"start":a, "mid":mid, "end":b}}]}})).unwrap();
            let (s, c) = (std::f64::consts::PI / 72.).sin_cos();
            // A small disk just inside the arc but outside the chord.
            assert!(ring.intersects(&Shape::Circle(P(0.9995*c, 0.9995*s), 0.0001)));
            assert!(!ring.intersects(&Shape::Circle(P(1.0005*c, 1.0005*s), 0.0001)));
            for (x, hit) in [(1.099999, true), (1.1, true), (1.100001, false)] {
                assert_eq!(ring.intersects(&Shape::Capsule(P(x,-0.5), P(x,0.5), 0.1)), hit);
                assert_eq!(ring.intersects(&Shape::Rect(P(x,0.), 0.5, 0.1, 90., 0.04)), hit);
            }
            assert!(ring.intersects(&Shape::Circle(P(-0.05,0.), 0.1)));
            assert!(!ring.intersects(&Shape::Circle(P(-0.15,0.), 0.1)));
        }
    }

    #[test] fn same_net_fill_contacts_the_edge_of_a_pad_even_with_its_center_in_a_hole() {
        use serde_json::json;
        // Both pad centers are fixed. Only the right wall of the cutout moves.
        for (wall, connected) in [(0.1, true), (0.499, true), (0.501, false)] {
            let mut z = zone_fixture(json!({"net":"GND", "outline":[[-2,-2], [6,-2], [6,2], [-2,2]]}));
            let mut fill = z["outline"].clone();
            let hole = zone_fixture(json!({"outline":[[-1,-1], [wall,-1], [wall,1], [-1,1]]}));
            fill["polygons"][0]["holes"] = json!([hole["outline"]["polygons"][0]["outline"]]);
            z["filled"] = json!(true);
            z["filled_polygons"] = json!([{"layer":"BL_F_Cu", "shapes":fill}]);
            let mut b = Board::from_raw(&["BL_F_Cu".into()], [], &[], &[], &[], &[z], &[], &Value::Null, &Value::Null);
            for (reference, x) in [("R1", 0.0), ("R2", 4.0)] {
                let c = P(x, 0.0);
                let mut item = pad(reference, "1", "GND", c, 0.5, 0.5, 0.0);
                item.shape = Shape::Circle(c, 0.5);
                b.items.push(item);
            }
            let r = route_net(&mut b, "GND", &Opts { vias:false, ..opts() }).unwrap();
            assert_eq!(r.tracks.is_empty(), connected, "wall={wall} {r:?}");
        }
    }

    #[test] fn pour_contact_uses_copper_geometry_at_the_outer_edge() {
        let island = ZonePolygon::new(vec![vec![P(0.1,-1.), P(1.,-1.), P(1.,1.), P(0.1,1.)]], 0., vec![]);
        let origin = P(0., 0.);
        for shape in [
            Shape::Rect(origin, 0.2, 0.1, 45., 0.05),
            Shape::Capsule(P(-0.2, 0.), P(1.2, 0.), 0.05),
            Shape::Poly(vec![P(-0.2, 0.), P(0.2, 0.), P(-0.2, 0.1)]),
        ] {
            assert!(island.intersects(&shape), "{shape:?}");
            assert!(!island.intersects(&shape.moved(origin, 0., P(-2., 0.))), "{shape:?}");
        }
        // A rounded pad's bounding box alone does not imply contact.
        assert!(!island.intersects(&Shape::Rect(origin, 0.2, 0.05, 90., 0.02)));
    }

    #[test] fn same_net_connectivity_stays_within_one_filled_island() {
        use serde_json::json;
        let mut z = zone_fixture(json!({"net":"GND", "outline":[[-1,-1], [5,-1], [5,1], [-1,1]]}));
        let island = |x: i32| zone_fixture(json!({"outline":[[x-1,-1], [x+1,-1], [x+1,1], [x-1,1]]}))["outline"]["polygons"][0].clone();
        z["filled"] = json!(true);
        z["filled_polygons"] = json!([{"layer":"BL_F_Cu","shapes":{"polygons":[island(0), island(4)]}}]);
        assert_eq!(across(&[], &[z], "GND", 0).length, 4.0);
    }

    #[test] fn completed_empty_fill_is_distinct_from_an_unavailable_layer() {
        use serde_json::json;
        let mut zone = zone_fixture(json!({"net":"VIN_PWR", "layers":["F.Cu","B.Cu"], "clearance":0.2,
            "outline":[[1.5,-1], [2.5,-1], [2.5,1], [1.5,1]]}));
        for empty in [json!({}), json!({"polygons":[]})] {
            zone["filled_polygons"] = json!([{"layer":"BL_F_Cu", "shapes":empty}]);
            zone["filled"] = json!(true);
            let zs = std::slice::from_ref(&zone);
            let b = Board::from_raw(&["BL_F_Cu".into(), "BL_B_Cu".into()], [], &[], &[], &[], zs, &[], &Value::Null, &Value::Null);
            assert_eq!(b.pours.len(), 1);
            assert_eq!(b.pours[0].layer, 1);
            assert_eq!(across(&[], zs, "EN", 0).length, 4.0);
            avoids_center(&across(&[], zs, "EN", 1), 0.3);
            let mut cleared = zone.clone();
            cleared["outline"] = zone_fixture(json!({"outline":[[-1,-1],[5,-1],[5,1],[-1,1]]}))["outline"].clone();
            assert_eq!(across(&[], &[cleared], "VIN_PWR", 0).length, 4.0, "empty copper cannot connect pads");
            zone["filled"] = json!(false);
            avoids_center(&across(&[], std::slice::from_ref(&zone), "EN", 0), 0.3);
        }
    }

    #[test] fn straightened_tracks_clear_large_curved_keepouts_and_pours() {
        use serde_json::json;
        // Tilt a 50 mm semicircle so its apex is midway along a chord of a
        // 32-segment approximation. The chord would allow 0.02 mm of intrusion.
        for keepout in [true, false] {
            let gap = if keepout { 0.0 } else { 0.2 };
            let center = P(2.0, 50.08 + gap);
            let point = |angle: f64| {
                let a = angle + std::f64::consts::PI / 64.0;
                json!({"x_nm": ((center.0 + 50.0 * a.cos()) * 1e6).round() as i64,
                    "y_nm": ((center.1 + 50.0 * a.sin()) * 1e6).round() as i64})
            };
            let mut settings = if keepout { json!({"keepout":true}) } else { json!({"net":"VIN_PWR", "clearance":gap}) };
            settings["outline"] = json!([[0,0], [1,0], [1,1]]);
            let mut z = zone_fixture(settings);
            z["outline"]["polygons"][0]["outline"]["nodes"] = json!([{"arc":{
                "start":point(-std::f64::consts::PI), "mid":point(-std::f64::consts::FRAC_PI_2), "end":point(0.0)}}]);
            let poly = ZonePolygon::parse(&z["outline"]["polygons"][0]).unwrap();
            assert!(poly.margin > 0.0 && poly.margin <= 0.001);
            for chord in poly.rings[0].windows(2) {
                assert!(50.0 - seg_dist(center, chord[0], chord[1]) <= poly.margin + 1e-6);
            }
            let r = across(&[], &[z], "UART_TX", 0);
            assert!(!r.tracks.is_empty());
            for (a, end, _) in &r.tracks {
                assert!(seg_dist(center, *a, *end) >= 50.1 + gap - 1e-6, "keepout={keepout}: {r:?}");
            }
        }
    }

    #[test] fn route_protects_foreign_signal_pours_before_and_after_refill() {
        use serde_json::json;
        let zone = zone_fixture(json!({"net": "VIN_PWR", "layer": "F.Cu", "clearance": 0.2,
            "outline": [[1.5,-1], [2.5,-1], [2.5,1], [1.5,1]]}));
        let mut filled = zone_fixture(json!({"net": "VIN_PWR", "layer": "F.Cu", "clearance": 0.2,
            "outline": [[-1,-2], [5,-2], [5,2], [-1,2]]}));
        filled["filled"] = json!(true);
        filled["filled_polygons"] = json!([{"layer": "BL_F_Cu", "shapes": zone["outline"]}]);
        assert_eq!(across(&[], std::slice::from_ref(&zone), "VIN_PWR", 0).length, 4.0);
        for z in [zone, filled] {
            let zones = std::slice::from_ref(&z);
            avoids_center(&across(&[], zones, "UART_TX", 0), 0.3);
            assert_eq!(across(&[], zones, "UART_TX", 1).length, 4.0);
        }
    }

    #[test] fn foreign_pours_clear_both_the_microvia_drill_and_the_copper() {
        use serde_json::json;
        // Two aligned pads 0.25 mm from a pour. A direct laser via fits the
        // copper clearance but its drill must move out when hole clearance wins.
        let outline = zone_fixture(json!({"net":"VIN_PWR", "clearance":0.1,
            "outline":[[-2,-2],[0,-2],[0,2],[-2,2]]}));
        let mut filled = outline.clone();
        filled["filled"] = json!(true);
        filled["filled_polygons"] = json!([{"layer":"BL_F_Cu","shapes":outline["outline"]}]);
        for zone in [filled, outline] {
            for (size, hole_clearance, required) in [(0.2,0.3,0.35), (0.5,0.1,0.35), (0.2,0.1,0.2)] {
                let mut b = Board::from_raw(&["BL_F_Cu".into(),"BL_B_Cu".into()], [], &[], &[], &[],
                    std::slice::from_ref(&zone), &[], &Value::Null, &Value::Null);
                b.hole_clearance = hole_clearance;
                b.spans.push(Span { from:0, to:1, ty:"VT_MICRO".into(), size, drill:0.1, n:1, like:Value::Null });
                let front = pad("U1","1","SIG",P(0.25,0.),0.04,0.04,0.);
                let mut back = pad("U2","1","SIG",P(0.25,0.),0.04,0.04,0.);
                back.layers = 2;
                b.items.extend([front, back]);
                let r = route_net(&mut b,"SIG",&Opts { width:0.1, ..opts() }).unwrap();
                assert_eq!(r.vias.len(),1,"{r:?}");
                let distance = b.pours[0].poly.dist(r.vias[0].0);
                assert!(distance >= required && distance < required + 0.1,
                    "filled={}, size={size}, hole clearance={hole_clearance}, distance={distance}: {r:?}",zone["filled"]);
            }
        }
    }

    #[test] fn signal_pours_keep_cutouts_and_layer_specific_fills() {
        use serde_json::json;
        let mut zone = zone_fixture(json!({"net": "VIN_PWR", "layers": ["F.Cu", "B.Cu"],
            "outline": [[-2,-3], [6,-3], [6,3], [-2,3]]}));
        let mut fill = zone["outline"].clone();
        let hole = zone_fixture(json!({"outline": [[-1,-1], [5,-1], [5,1], [-1,1]]}));
        fill["polygons"][0]["holes"] = json!([hole["outline"]["polygons"][0]["outline"]]);
        zone["filled_polygons"] = json!([{"layer": "BL_F_Cu", "shapes": fill}]);
        let b = Board::from_raw(&["BL_F_Cu".into(), "BL_B_Cu".into()], [], &[], &[], &[], std::slice::from_ref(&zone), &[], &Value::Null, &Value::Null);
        assert_eq!(b.pours.len(), 2);
        assert_eq!(b.pours[1].poly.rings.len(), 1, "B.Cu has only the outline");
        assert_eq!(across(&[], &[zone], "EN", 0).length, 4.0);

        // The edge of a hole reserves room for the track, via and microvia independently.
        let mut gr = Grid { x0: 0.0, y0: 0.0, g: 0.05, nx: 80, ny: 50, nl: 1, block: vec![0; 4000], own: vec![] };
        gr.protect(&b.pours[0].poly, 0, TRACK | VIA | UVIA, 0.3, 0.5, 0.2);
        let at = |y: usize| gr.block[y * gr.nx + 40] & (TRACK | VIA | UVIA);
        assert_eq!(at(0), 0);
        assert_eq!(at(12), VIA);
        assert_eq!(at(14), TRACK | VIA);
        assert_eq!(at(26), TRACK | VIA | UVIA);
    }

    /// The grid is the one that measuring every cell against every edge gives, bit for bit, for far fewer measurements.
    #[test] fn a_pour_is_drawn_without_measuring_a_blocked_cell_again() {
        let (mut measured, mut plain) = (0, 0);
        for seed in 1..=24u64 { let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15); let mut r = move || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) as f64 / (1u64 << 53) as f64 };
            // a ragged outline of short edges with a hole, one long diagonal cut, and corners exactly on the grid's lines
            let ring = |n: usize, rad: f64, r: &mut dyn FnMut() -> f64| (0..n).map(|i| { let a = i as f64 / n as f64 * std::f64::consts::TAU; let d = rad * (0.8 + 0.2 * r());
                let (x, y) = (3.0 + d * a.cos(), 2.0 + d * a.sin()); if i % 3 == 0 { P((x / 0.05).round() * 0.05, (y / 0.05).round() * 0.05) } else { P(x, y) } }).collect::<Vec<_>>();
            let rings = vec![ring(if seed % 4 == 0 { 3 } else { 90 }, 1.0 + 3.0 * r(), &mut r), ring(24, 0.6, &mut r)];
            let poly = ZonePolygon::new(rings.clone(), if seed % 2 == 0 { 0.004 } else { 0.0 }, vec![]);
            let (track, via, micro) = (0.1 + 0.3 * r(), 0.3 + 0.3 * r(), 0.1 + 0.2 * r()); let mask = if seed % 5 == 0 { TRACK | VIA } else { TRACK | VIA | UVIA };
            let new = || Grid { x0: 0.0, y0: 0.0, g: 0.05, nx: 121, ny: 81, nl: 2, block: vec![0; 121 * 81 * 2], own: vec![] };
            let (mut gr, mut all) = (new(), new()); MEASURED.set(0); gr.protect(&poly, 1, mask, track, via, micro); measured += MEASURED.get();
            all.paint(&rings, 1, mask | ZONE_TRACK); let margin = all.g + poly.margin; let pad = track.max(via).max(micro) + margin;
            for ring in &rings { for i in 0..ring.len() { let (a, z) = (ring[i], ring[(i + 1) % ring.len()]); let (x0, y0, x1, y1) = all.cells(Shape::Capsule(a, z, 0.0).bbox(), pad);
                for y in y0..=y1 { for x in x0..=x1 { plain += 1; let c = y * all.nx + x; let d = seg_dist(all.at(c), a, z) - margin;
                    all.block[121 * 81 + c] |= mask & ((if d < track { TRACK } else { 0 }) | (if d < via { VIA } else { 0 }) | (if d < micro { UVIA } else { 0 })) | if d < track { ZONE_TRACK } else { 0 } } } } }
            assert!(gr.block == all.block, "board {seed}: another grid") }
        assert!(measured * 4 < plain, "{measured} measured, {plain} cells round the edges");
    }

    #[test] fn footprint_rule_area_respects_independent_track_and_via_flags() {
        use serde_json::json;
        let zone = zone_fixture(json!({"keepout": {"vias": true}, "layers": ["F.Cu","In2.Cu"],
            "outline": [[1,-1], [3,-1], [3,1], [1,1]]}));
        let fp = json!({"definition": {"items": [zone]}});
        let layers = ["BL_F_Cu","BL_In1_Cu","BL_In2_Cu","BL_B_Cu"].map(str::to_owned);
        let b = Board::from_raw(&layers, [(&fp,P(1.,1.))], &[], &[], &[], &[], &[], &Value::Null, &Value::Null);
        assert_eq!(b.items.len(), 1);
        assert_eq!((b.items[0].layers, b.items[0].kind), (0b0101, Kind::KeepVias));
        assert_eq!(across(&[fp], &[], "UART_TX", 0).length, 4.0);
    }

    #[test] fn routes_two_pads_around_a_third() {
        let mut b = board(vec![pad("R1", "1", "A", P(0.0, 0.0), 0.2, 0.2, 0.0), pad("R2", "1", "A", P(4.0, 0.0), 0.2, 0.2, 0.0), pad("X", "1", "B", P(2.0, 0.0), 0.3, 1.0, 0.0)]);
        let r = route_net(&mut b, "A", &Opts { vias: false, ..opts() }).unwrap();
        assert!(r.vias.is_empty() && r.tracks.len() >= 3 && r.length > 4.5 && r.length < 9.0, "{r:?}");
        assert!(clean(&b, "A", &r, 0.2));
        // the ends are the pads' centres, and all of it is one chain
        assert_eq!(r.tracks[0].0, P(0.0, 0.0)); assert_eq!(r.tracks.last().unwrap().1, P(4.0, 0.0));
        assert!(r.tracks.windows(2).all(|w| w[0].1 == w[1].0));
        // routed copper is on the board: the net is now one group
        assert_eq!(route_net(&mut b, "A", &opts()).unwrap(), Routed::default());
    }
    #[test] fn a_wall_needs_a_via_and_without_one_it_says_so() {
        let wall = Item { shape: Shape::Capsule(P(2.0, -30.0), P(2.0, 30.0), 0.1), layers: 1, net: "B".into(), kind: Kind::Track, of: Default::default(), smd: false };
        let items = vec![pad("R1", "1", "A", P(0.0, 0.0), 0.2, 0.2, 0.0), pad("R2", "1", "A", P(4.0, 0.0), 0.2, 0.2, 0.0), wall];
        let mut b = board(items.clone());
        let r = route_net(&mut b, "A", &opts()).unwrap();
        assert_eq!(r.vias.len(), 2, "{r:?}"); assert!(r.tracks.iter().any(|t| t.2 == 1)); assert!(clean(&b, "A", &r, 0.2));
        let mut blocked = board(items);
        blocked.ids = vec!["a".into(), "b".into(), "wall".into()];
        let (partial,e) = route_net(&mut blocked, "A", &Opts { vias: false, ..opts() }).unwrap_err();
        let d = partial.diagnostics;
        assert_eq!(d["blockers"][0]["id"], "wall", "{d}");
        assert_eq!(d["blockers"][0]["layer"], "F.Cu");
        assert_eq!(d["pad_escape_impossible"], false);
        assert!(d["frontier"]["at"][0].as_f64().unwrap() < 2.);
        assert!(e.contains("R1.1 and R2.1") && e.contains("without vias"), "{e}");
    }
    /// What each search for `A`'s first connection took (steps, the found way's cost), without an estimate or with it.
    fn searched(b: &Board, o: &Opts, blind: bool) -> (bool, Vec<(usize, Option<f32>)>) {
        SEARCHED.set((blind, vec![])); let ok = step(b, "A", o, &mut Value::Null).is_ok(); (ok, SEARCHED.take().1)
    }
    /// The estimate is the distance to the nearest target cell: exact over an empty grid, so never more than a way costs.
    #[test] fn the_estimate_is_the_distance_to_the_nearest_target() {
        let (nx, ny, g) = (37, 23, 0.025); let mut gr = Grid { x0: 0.0, y0: 0.0, g, nx, ny, nl: 2, block: vec![], own: vec![0; nx * ny * 2] };
        assert!(to_go(&gr, |_| true).iter().all(|d| *d == 0.0), "no target on the grid: no estimate");
        let at = [(3usize, 4usize, 0usize), (30, 20, 1), (18, 2, 1), (36, 0, 0)]; for (x, y, l) in at { gr.own[l * nx * ny + y * nx + x] = 2 }
        gr.own[10 * nx + 10] = 1; // the net's own side: not a target
        let d = to_go(&gr, |id| id == 2);
        for y in 0..ny { for x in 0..nx {
            let near = at.iter().map(|t| { let (a, b) = (x.abs_diff(t.0) as f64, y.abs_diff(t.1) as f64); (a.max(b) + 0.4142 * a.min(b)) * g }).fold(f64::MAX, f64::min);
            assert!((d[y * nx + x] as f64 - near).abs() < 1e-6, "{x},{y}: {} not {near}", d[y * nx + x]) } }
    }
    /// The way found costs the same as one searched with no estimate, on boards with pads, tracks, holes in the way, a plane and vias.
    #[test] fn the_estimate_never_changes_what_a_way_costs() {
        let mut found = 0;
        for seed in 1..=14u64 { let (b, o) = some_board(seed);
            let (blind, sees) = (searched(&b, &o, true), searched(&b, &o, false));
            assert_eq!(blind.0, sees.0, "board {seed}"); assert_eq!(blind.1.len(), sees.1.len(), "board {seed}: as many windows");
            for (p, q) in blind.1.iter().zip(&sees.1) { match (p.1, q.1) {
                (Some(c), Some(d)) => { found += 1; assert!((c - d).abs() < 1e-3, "board {seed}: {d} not {c}"); assert!(q.0 <= p.0, "board {seed}: {} steps, {} blind", q.0, p.0) }
                (c, d) => assert_eq!(c, d, "board {seed}") } } }
        assert!(found >= 8, "{found} ways found");
    }
    /// Pads, tracks and holes strewn about, two layers or four, the net `A` in several pieces.
    fn some_board(seed: u64) -> (Board, Opts) { let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15); let mut r = move || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) as f64 / (1u64 << 53) as f64 };
        let four = seed % 3 == 0; let nl = if four { 4 } else { 2 }; let mut items = vec![];
        for k in 0..14 { let c = P(4.0 * r(), 3.0 * r()); let mut p = pad(&format!("R{k}"), "1", if k < 5 { "A" } else { "B" }, c, 0.1 + 0.25 * r(), 0.1 + 0.25 * r(), (r() * 4.0).floor() * 45.0);
            if r() < 0.3 { p.layers = (1 << nl) - 1; p.smd = false } else if r() < 0.4 { p.layers = 1 << (nl - 1) } items.push(p) }
        for _ in 0..6 { let c = P(4.0 * r(), 3.0 * r()); items.push(Item { shape: Shape::Capsule(c, P(c.0 + 1.5 * r(), c.1 + 1.5 * r()), 0.1), layers: 1 << (r() * nl as f64) as usize, net: if r() < 0.3 { "A" } else { "B" }.into(), kind: Kind::Track, of: Default::default(), smd: false }) }
        let mut b = board(items); if four { b.layers = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].map(String::from).to_vec(); b.spans[0].to = 3; b.planes = 2 }
        (b, Opts { planes: seed % 2 == 0, ..opts() })
    }
    /// Four tracks of `B` round `c`, on `layers`.
    fn walled(c: P, r: f64, layers: u64) -> impl Iterator<Item = Item> {
        let q = [P(c.0 - r, c.1 - r), P(c.0 + r, c.1 - r), P(c.0 + r, c.1 + r), P(c.0 - r, c.1 + r)];
        (0..4).map(move |i| Item { shape: Shape::Capsule(q[i], q[(i + 1) % 4], 0.1), layers, net: "B".into(), kind: Kind::Track, of: Default::default(), smd: false })
    }
    /// The question whether there is a way at all, asked at a search's first step, changes nothing that is found, nor what a net without a
    /// way is told; it is answered with "none" only where the whole search finds none.
    #[test] fn asking_first_whether_there_is_a_way_changes_no_answer() {
        SHUT.set(0); let mut ways = 0;
        for seed in 1..=60u64 { let (mut b, o) = some_board(seed); if seed % 2 == 0 { let c = b.items[0].shape.pad_center(); let all = (1 << b.layers.len()) - 1; b.items.extend(walled(c, 0.9, all)) } let o = Opts { vias: seed % 4 != 1, ..o };
            let run = |after: usize| { ASK_AFTER.set(Some(after)); let mut d = Value::Null; let r = step(&b, "A", &o, &mut d); ASK_AFTER.set(None); (r, d) };
            let (whole, asked) = (run(usize::MAX), run(1)); ways += matches!(whole.0, Ok(Some(_))) as usize;
            assert_eq!(whole, asked, "board {seed}") }
        assert!(SHUT.get() >= 10 && ways >= 20, "{} searches without a way, {ways} boards with one", SHUT.get());
    }
    /// A pad walled in: from the other side the search would fill all of the window's states before it says so (over a million steps here).
    #[test] fn a_net_without_a_way_is_told_so_after_few_steps() {
        let mut items = vec![pad("R1", "1", "A", P(0.0, 0.0), 0.2, 0.2, 0.0), pad("R2", "1", "A", P(8.0, 0.0), 0.2, 0.2, 0.0)];
        items.extend(walled(P(8.0, 0.0), 1.0, 3)); let b = board(items);
        let run = |after: Option<usize>| { ASK_AFTER.set(after); SEARCHED.set((false, vec![])); let mut d = Value::Null; let r = step(&b, "A", &opts(), &mut d); ASK_AFTER.set(None); (r, d, SEARCHED.take().1) };
        let (whole, asked) = (run(Some(usize::MAX)), run(None));
        assert!(whole.0.as_ref().unwrap_err().contains("no way"), "{:?}", whole.0); assert_eq!((&whole.0, &whole.1), (&asked.0, &asked.1));
        assert!(whole.2.iter().any(|s| s.0 > 1_000_000), "{:?}", whole.2); assert!(asked.2.iter().all(|s| s.0 <= FLOOD_AFTER), "{:?}", asked.2);
    }
    /// A net's search heads for its nearest pad. (An estimate to the one box round all the other pads was 0 between them, and
    /// the search flooded the whole net: here 2.8 million steps.)
    #[test] fn a_net_of_many_pads_does_not_flood_the_space_between_them() {
        let pads: Vec<Item> = [(0.0, 0.0), (8.0, 0.0), (-8.0, 1.0), (1.0, 7.0), (0.5, -7.0), (7.0, 6.0), (-7.0, -6.0)].iter().enumerate()
            .map(|(i, p)| pad(&format!("R{i}"), "1", "A", P(p.0, p.1), 0.2, 0.2, 0.0)).collect();
        let (ok, s) = searched(&board(pads), &opts(), false);
        assert!(ok && s.len() == 1 && s[0].1.is_some(), "{s:?}"); assert!(s[0].0 < 60_000, "{} steps", s[0].0);
    }
    /// A detour wider than 5 mm round the net is found in the wide window, which the board's outline bounds.
    #[test] fn a_long_detour_inside_the_outline() {
        let wall = Item { shape: Shape::Capsule(P(2.0, -7.0), P(2.0, 7.0), 0.1), layers: 1, net: "B".into(), kind: Kind::Track, of: Default::default(), smd: false };
        let edge = |a: P, z: P| Item { shape: Shape::Capsule(a, z, 0.0), layers: 3, net: String::new(), kind: Kind::Edge, of: Default::default(), smd: false };
        let (a, z) = (P(-10.0, -10.0), P(14.0, 10.0));
        let outline = vec![edge(a, P(z.0, a.1)), edge(P(z.0, a.1), z), edge(z, P(a.0, z.1)), edge(P(a.0, z.1), a)];
        let pads = || vec![pad("R1", "1", "A", P(0.0, 0.0), 0.2, 0.2, 0.0), pad("R2", "1", "A", P(4.0, 0.0), 0.2, 0.2, 0.0), wall.clone()];
        // no outline: the 5 mm window is the widest, and the wall reaches past it
        assert!(route_net(&mut board(pads()), "A", &Opts { vias: false, ..opts() }).unwrap_err().1.contains("no way"));
        let mut b = board([pads(), outline].concat());
        let r = route_net(&mut b, "A", &Opts { vias: false, ..opts() }).unwrap();
        assert!(r.length > 14.0 && r.tracks.iter().all(|t| t.0 .1.abs() < 10.0 && t.1 .1.abs() < 10.0), "{r:?}"); assert!(clean(&b, "A", &r, 0.2));
        // the windows: the wide one clipped to the outline, never smaller than the 5 mm one, and none without an outline
        let bb = (0.0, 0.0, 4.0, 0.0);
        assert_eq!(windows(bb, None).len(), 2);
        assert_eq!(windows(bb, Some((-10.0, -10.0, 14.0, 10.0)))[2], (-10.5, -10.5, 14.5, 10.5));
        assert_eq!(windows(bb, Some((-100.0, -100.0, 100.0, 100.0)))[2], (-15.0, -15.0, 19.0, 15.0));
        assert_eq!(windows(bb, Some((-2.0, -2.0, 6.0, 2.0))).len(), 2, "an outline inside the 5 mm window: no wide try");
        assert_eq!(windows((0.0, 0.0, 60.0, 10.0), Some((-100.0, -100.0, 100.0, 100.0)))[2], (-30.0, -30.0, 90.0, 40.0));
    }
    /// Straightening measures only the items listed for a point: every item within its reach of the point is listed (so no answer changes),
    /// for each kind of shape and at the box's own edges too, and most others are not.
    #[test] fn the_items_near_a_point_miss_none_within_reach() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64; let mut r = move || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 11) as f64 / (1u64 << 53) as f64 };
        for (w, h) in [(60.0, 40.0), (30.0, 0.0), (0.0, 0.0), (0.4, 90.0)] {
            let bb = (-5.0, 3.0, -5.0 + w, 3.0 + h);
            let items: Vec<(Shape, f64)> = (0..300).map(|k| { let c = P(bb.0 - 2.0 + (w + 4.0) * r(), bb.1 - 2.0 + (h + 4.0) * r()); let q = P(c.0 + 6.0 * r() - 3.0, c.1 + 6.0 * r() - 3.0);
                (match k % 4 { 0 => Shape::Circle(c, 0.5 * r()), 1 => Shape::Capsule(c, q, 0.2 * r()), 2 => Shape::Rect(c, r(), 0.5 * r(), 360.0 * r(), 0.0), _ => Shape::Poly(vec![c, q, P(q.0, c.1)]) }, 0.1 + 0.5 * r()) }).collect();
            let near = Near::new(bb, items.iter().map(|(s, m)| (s.bbox(), *m))); let (mut listed, mut within) = (0, 0);
            for k in 0..2_000 { let (u, v) = match k % 10 { 0 => (0.0, r()), 1 => (1.0, r()), 2 => (r(), 0.0), 3 => (r(), 1.0), _ => (r(), r()) }; let p = P(bb.0 + w * u, bb.1 + h * v);
                let list = near.at(p); listed += list.len();
                for (i, (s, reach)) in items.iter().enumerate() { if s.dist(p) < *reach { within += 1; assert!(list.contains(&(i as u32)), "{p:?} is within {reach} of {s:?}") } } }
            assert!(within > 200, "{within}"); if w * h > 1_000.0 { assert!(listed < 2_000 * 300 / 10, "{listed} listed") }
        }
    }
    /// Route.budget: a deadline in the past stops the router at once with its word, one far off changes nothing, and a budget cut
    /// mid-net keeps the copper the earlier connections routed (Err's first field, which kicad_edit commits).
    #[test] fn a_budget_cut_stops_the_router_and_keeps_what_it_routed() {
        let wall = Item { shape: Shape::Capsule(P(2.0, -30.0), P(2.0, 30.0), 0.1), layers: 1, net: "B".into(), kind: Kind::Track, of: Default::default(), smd: false };
        let items = || vec![pad("R1", "1", "A", P(0.0, 0.0), 0.2, 0.2, 0.0), pad("R2", "1", "A", P(4.0, 0.0), 0.2, 0.2, 0.0), wall.clone()];
        // out at once: the error says the budget, and nothing was routed
        let e = route_net(&mut board(items()), "A", &Opts { deadline: Some(std::time::Instant::now()), ..opts() }).unwrap_err();
        assert!(e.1.contains("budget"), "{e:?}"); assert!(e.0.tracks.is_empty() && e.0.vias.is_empty());
        // a deadline far off: the same route as without one
        let mut b = board(items());
        let r = route_net(&mut b, "A", &Opts { deadline: Some(std::time::Instant::now() + std::time::Duration::from_secs(60)), ..opts() }).unwrap();
        assert_eq!(r.vias.len(), 2, "{r:?}");
        // out mid-net: the search stops, the error says the budget, and the copper routed before it (none of this net's first step) is kept
        let mut b = board(items());
        let e = route_net(&mut b, "A", &Opts { deadline: Some(std::time::Instant::now() + std::time::Duration::from_millis(1)), ..opts() }).unwrap_err();
        assert!(e.1.contains("budget"), "{e:?}");
        // (the copper routed stays in the Board too: a caller routes again on top of it)
        assert!(b.items.iter().any(|it| it.net == "A" && it.kind == Kind::Track) || e.0.tracks.is_empty(), "either the board keeps it or nothing was routed yet");
    }
    #[test] fn plane_layers_block_horizontal_tracks_when_planes_false_and_via_fallback_avoids_zero_radius() {
        // 1. 4-layer board with In1.Cu (layer 1) as a solid plane and a blocking track on F.Cu:
        //    with planes=false, routing must jump to In2.Cu or B.Cu and place 0 horizontal tracks on In1.Cu.
        let wall = Item { shape: Shape::Capsule(P(3.0, -10.0), P(3.0, 10.0), 0.1), layers: 1, net: "B".into(), kind: Kind::Track, of: Default::default(), smd: false };
        let mut b = Board {
            layers: ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].iter().map(|l| l.to_string()).collect(),
            items: vec![
                pad("R1", "1", "A", P(0.0, 0.0), 0.25, 0.25, 0.0),
                pad("R2", "1", "A", P(6.0, 0.0), 0.25, 0.25, 0.0),
                wall,
            ],
            min_clearance: 0.15,
            planes: 1 << 1,
            ..Default::default()
        };
        b.items[0].layers = 0b1111;
        b.items[0].smd = false;
        let r = route_net(&mut b, "A", &Opts { planes: false, ..opts() }).unwrap();
        assert!(r.tracks.iter().any(|t| t.2 == 2 || t.2 == 3));
        assert!(r.tracks.iter().all(|t| t.2 != 1), "must not place horizontal tracks on plane In1.Cu when planes=false: {r:?}");
        assert!(clean(&b, "A", &r, 0.2), "route must clear all obstacles");

        // 2. Board::from_raw: a via with 0-sized copper_layers[0] falls back to max across copper_layers or (drill + 0.1).max(0.2).
        let raw_vias = vec![
            serde_json::json!({
                "type": "VT_THROUGH",
                "position": {"x_nm": 1_000_000, "y_nm": 2_000_000},
                "net": {"name": "GND"},
                "pad_stack": {
                    "drill": {"start_layer": "BL_F_Cu", "end_layer": "BL_B_Cu", "diameter": {"x_nm": 300_000}},
                    "copper_layers": [{"size": {"x_nm": 0, "y_nm": 0}}, {"size": {"x_nm": 600_000, "y_nm": 600_000}}]
                }
            }),
            serde_json::json!({
                "type": "VT_THROUGH",
                "position": {"x_nm": 5_000_000, "y_nm": 2_000_000},
                "net": {"name": "GND"},
                "pad_stack": {
                    "drill": {"start_layer": "BL_F_Cu", "end_layer": "BL_B_Cu", "diameter": {"x_nm": 300_000}},
                    "copper_layers": []
                }
            }),
        ];
        let parsed = Board::from_raw(&["BL_F_Cu".into(), "BL_B_Cu".into()], [], &[], &[], &raw_vias, &[], &[], &serde_json::json!({}), &serde_json::json!({}));
        assert_eq!(parsed.items.len(), 2);
        match parsed.items[0].shape {
            Shape::Circle(_, rad) => assert!((rad - 0.3).abs() < 1e-6, "expected max copper_layer radius 0.3, got {rad}"),
            _ => panic!("expected Circle via"),
        }
        match parsed.items[1].shape {
            Shape::Circle(_, rad) => assert!((rad - 0.2).abs() < 1e-6, "expected fallback (drill+0.1)/2 = 0.2, got {rad}"),
            _ => panic!("expected Circle via"),
        }
    }
}
