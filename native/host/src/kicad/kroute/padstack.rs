//! Resolve the copper in a KiCad padstack while keeping one electrical item
//! (and one placement anchor) per pad.
use super::{curve, mm, nodes, pad_shape, pt, Board, Item, Kind, Shape, Span, P};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Part {
    layers: u64,
    // A track can flash a conditional ring. A zone needs a confirmed flash
    // before the nominal shape can prove contact with a filled island.
    pour_layers: u64,
    shape: Shape,
    // A conservative bound on a primitive cannot establish connectivity.
    copper: bool,
}

impl Shape {
    pub(super) fn touches_pour(&self, mask: u64, poly: &super::ZonePolygon) -> bool {
        match self {
            Self::PadStack(parts) => parts
                .iter()
                .any(|p| p.copper && p.pour_layers & mask != 0 && poly.intersects(&p.shape)),
            _ => mask != 0 && poly.intersects(self),
        }
    }

    // PAD::FlashLayer and PCB_VIA::FlashLayer distinguish rings that can
    // never exist from rings enabled by a connection. The separate hole
    // obstacle keeps its full physical span in either case.
    pub(super) fn plated(self, raw: &Value, layers: &[String], span: u64) -> Self {
        let stack = &raw["pad_stack"];
        let mode = stack["unconnected_layer_removal"].as_str().unwrap_or("");
        let bit = |v: &Value| {
            let name = super::super::kedit::layer_name(v.as_str()?);
            layers.iter().position(|l| l == &name).map(|i| 1u64 << i)
        };
        let mut allowed = span;
        if raw["type"] == "PT_PTH" {
            if let Some(ls) = stack["layers"].as_array().filter(|ls| !ls.is_empty()) {
                allowed &= ls.iter().filter_map(bit).fold(0, |m, b| m | b);
            }
        }
        if span == 0 {
            return self;
        }
        let start = bit(&stack["drill"]["start_layer"]).unwrap_or(1 << span.trailing_zeros());
        let end = bit(&stack["drill"]["end_layer"]).unwrap_or(1 << (63 - span.leading_zeros()));
        let ends = start | end;
        if mode == "ULR_START_END_ONLY" {
            allowed &= ends;
        }
        let mut flashed = match mode {
            "ULR_REMOVE" => 0,
            "ULR_REMOVE_EXCEPT_START_AND_END" => ends,
            _ => allowed,
        };
        for entry in raw["zone_layer_overrides"].as_array().into_iter().flatten() {
            let Some(layer) = bit(&entry["layer"]) else {
                continue;
            };
            match entry["override"].as_str() {
                Some("ZLO_FORCE_FLASHED") => flashed |= layer,
                Some("ZLO_FORCE_NO_ZONE_CONNECTION") => flashed &= !layer,
                _ => {}
            }
        }
        if allowed == span && flashed & span == span {
            return self;
        }
        let mut parts = match self {
            Self::PadStack(parts) => parts,
            shape => vec![Part {
                layers: span,
                pour_layers: span,
                shape,
                copper: true,
            }],
        };
        for part in &mut parts {
            part.layers &= allowed;
            part.pour_layers = part.layers & flashed;
        }
        parts.retain(|p| p.layers != 0);
        Self::PadStack(parts)
    }

    /// Each piece is on the intersection of its own layers and the requested mask.
    pub(in super::super) fn pieces(&self, mask: u64) -> impl Iterator<Item = (u64, &Shape, bool)> {
        let parts = match self {
            Shape::PadStack(v) => v.as_slice(),
            _ => &[],
        };
        let single =
            (!matches!(self, Shape::PadStack(_)) && mask != 0).then_some((mask, self, true));
        single.into_iter().chain(parts.iter().filter_map(move |p| {
            let layers = p.layers & mask;
            (layers != 0).then_some((layers, &p.shape, p.copper))
        }))
    }

    pub(super) fn dist_on(&self, p: P, mask: u64) -> f64 {
        if !matches!(self, Shape::PadStack(_)) {
            return self.dist(p);
        }
        self.pieces(mask)
            .map(|(_, s, _)| s.dist(p))
            .fold(f64::MAX, f64::min)
    }

    pub(super) fn conducts(&self, p: P, mask: u64) -> bool {
        if !matches!(self, Shape::PadStack(_)) {
            return self.dist(p) == 0.;
        }
        self.pieces(mask)
            .any(|(_, s, copper)| copper && s.dist(p) == 0.)
    }
}

impl Part {
    pub(super) fn moved(&self, about: P, deg: f64, by: P) -> Self {
        Self {
            shape: self.shape.moved(about, deg, by),
            layers: self.layers,
            pour_layers: self.pour_layers,
            copper: self.copper,
        }
    }
}

// Pads and vias both use PADSTACK::CopperLayer. Resolve each named entry
// once, including when all inner layers share one definition.
fn for_layers(stack: &Value, layers: &[String], mask: u64, mut add: impl FnMut(&Value, u64)) {
    let definitions = stack["copper_layers"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let first = &stack["copper_layers"][0];
    if definitions.len() <= 1 || stack["type"] == "PST_NORMAL" || mask == 0 {
        add(first, mask);
        return;
    }
    // PADSTACK::CopperLayer uses F.Cu as ALL_LAYERS and In1.Cu as
    // INNER_LAYERS. CUSTOM entries can arrive in any order.
    let keys: Vec<_> = definitions
        .iter()
        .map(|cl| super::super::kedit::layer_name(cl["layer"].as_str().unwrap_or("")))
        .collect();
    let lookup = |key: &str| keys.iter().position(|k| k == key);
    let default = lookup("F.Cu").unwrap_or(0);
    let mut groups: Vec<(usize, u64)> = vec![];
    for (i, name) in layers.iter().enumerate() {
        let bit = 1u64 << i;
        if mask & bit == 0 {
            continue;
        }
        let key = if stack["type"] == "PST_FRONT_INNER_BACK" && name.starts_with("In") {
            "In1.Cu"
        } else {
            name.as_str()
        };
        let index = lookup(key).unwrap_or(default);
        if let Some((_, bits)) = groups.iter_mut().find(|(k, _)| *k == index) {
            *bits |= bit;
        } else {
            groups.push((index, bit));
        }
    }
    for (index, bits) in groups {
        add(&definitions[index], bits);
    }
}

fn combined(mut parts: Vec<Part>) -> Shape {
    if parts.len() == 1 && parts[0].copper {
        parts.remove(0).shape
    } else {
        Shape::PadStack(parts)
    }
}

// PAD::BuildEffectiveShapes rotates a slot around GetPosition(). The
// per-layer copper offsets never move the drill.
pub(super) fn drill(stack: &Value, at: P) -> Option<Shape> {
    let drill = &stack["drill"];
    let P(x, y) = pt(&drill["diameter"]);
    if x <= 0. {
        return None;
    }
    if drill["shape"] != "DS_OBLONG" || y <= 0. || x == y {
        return Some(Shape::Circle(at, x / 2.));
    }
    let r = x.min(y) / 2.;
    let (dx, dy) = (x / 2. - r, y / 2. - r);
    let deg = stack["angle"]["value_degrees"].as_f64().unwrap_or(0.);
    Some(Shape::Capsule(P(-dx, -dy), P(dx, dy), r).moved(P(0., 0.), deg, at))
}

pub(super) fn resolve(stack: &Value, layers: &[String], mask: u64, at: P) -> Shape {
    let deg = stack["angle"]["value_degrees"].as_f64().unwrap_or(0.);
    let first = &stack["copper_layers"][0];
    if mask == 0
        || (first["shape"] != "PSS_CUSTOM"
            && stack["copper_layers"]
                .as_array()
                .is_none_or(|v| v.len() <= 1))
    {
        return pad_shape(first, at, deg);
    }
    let mut parts = vec![];
    for_layers(stack, layers, mask, |cl, bits| {
        add_layer(&mut parts, cl, bits, at, deg)
    });
    combined(parts)
}

// PCB_VIA::GetWidth uses the layer's X diameter. The largest diameter
// remains the clearance envelope for placing a new via of this type.
pub(super) fn via(raw: &Value, layers: &[String], mask: u64, at: P, fallback: f64) -> Shape {
    let mut parts = vec![];
    for_layers(&raw["pad_stack"], layers, mask, |cl, bits| {
        let d = mm(&cl["size"]["x_nm"]);
        let diameter = if d > 0. { d } else { fallback };
        parts.push(Part {
            layers: bits,
            pour_layers: bits,
            shape: Shape::Circle(at, diameter / 2.),
            copper: true,
        });
    });
    combined(parts).plated(raw, layers, mask)
}

impl Span {
    /// Model each new via exactly like the template kedit will emit.
    pub fn item_at(&self, at: P, net: &str, layers: &[String]) -> Item {
        let mask = (self.from..=self.to).fold(0, |m, i| m | 1 << i);
        let shape = via(&self.like, layers, mask, at, self.size);
        Item {
            shape,
            layers: mask,
            net: net.into(),
            kind: Kind::Via,
            of: Default::default(),
            smd: false,
        }
    }
}

fn add_layer(parts: &mut Vec<Part>, cl: &Value, layers: u64, at: P, deg: f64) {
    let anchor = pad_shape(cl, at, deg);
    let origin = anchor.pad_center();
    parts.push(Part {
        layers,
        pour_layers: layers,
        shape: anchor,
        copper: true,
    });
    if cl["shape"] != "PSS_CUSTOM" {
        return;
    }
    // PAD::buildEffectiveShapes rotates the primitive about the local origin
    // then translates by ShapePos, including the layer's rotated offset.
    for raw in cl["custom_shapes"].as_array().into_iter().flatten() {
        let options = &raw["pad_custom_shape_options"];
        if options["is_number_box"] == true || options["is_thermal_spoke_template"] == true {
            continue;
        }
        primitive(&raw["shape"], |shape, copper| {
            parts.push(Part {
                layers,
                pour_layers: layers,
                shape: shape.moved(P(0., 0.), deg, origin),
                copper,
            })
        });
    }
}

// The stroke of a rounded rectangle is a single connected conductor.
// Keep its pieces together even when the track grid misses their joins.
pub(super) fn graphic(g: &Value, layers: u64) -> Shape {
    let mut parts = vec![];
    primitive(g, |shape, copper| {
        parts.push(Part {
            layers,
            pour_layers: layers,
            shape,
            copper,
        })
    });
    combined(parts)
}

fn primitive(g: &Value, mut add: impl FnMut(Shape, bool)) {
    let attributes = &g["attributes"];
    let w = mm(&attributes["stroke"]["width"]["value_nm"]).max(0.) / 2.;
    let fill = attributes["fill"]["fill_type"].as_str().unwrap_or("");
    let solid = matches!(
        fill,
        "GFT_FILLED" | "GFT_FILLED_WITH_COLOR" | "GFT_FILLED_WITH_BACKGROUND_BODY_COLOR"
    );
    let filled = !matches!(fill, "" | "GFT_UNFILLED" | "GFT_UNKNOWN");
    if let Some(s) = g.get("segment") {
        add(Shape::Capsule(pt(&s["start"]), pt(&s["end"]), w), true);
    } else if let Some(s) = g.get("rectangle") {
        let (a, b) = (pt(&s["top_left"]), pt(&s["bottom_right"]));
        let c = P((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
        let (x, y) = ((a.0 - b.0).abs() / 2., (a.1 - b.1).abs() / 2.);
        let r = mm(&s["corner_radius"]["value_nm"]).clamp(0., x.min(y));
        if filled {
            add(Shape::Rect(c, x + w, y + w, 0., r + w), solid);
        }
        if !solid {
            let (dx, dy) = (x - r, y - r);
            for sign in [-1., 1.] {
                let (u, v) = (c.0 + sign * x, c.1 + sign * y);
                if dx > 0. {
                    add(Shape::Capsule(P(c.0 - dx, v), P(c.0 + dx, v), w), true);
                }
                if dy > 0. {
                    add(Shape::Capsule(P(u, c.1 - dy), P(u, c.1 + dy), w), true);
                }
                if r > 0. {
                    for sy in [-1., 1.] {
                        let center = P(c.0 + sign * dx, c.1 + sy * dy);
                        add(Shape::Arc(curve::Arc::corner(center, r, sign, sy), w), true);
                    }
                }
            }
        }
    } else if let Some(s) = g.get("circle") {
        let (c, a) = (pt(&s["center"]), pt(&s["radius_point"]));
        if filled {
            add(Shape::Circle(c, c.dist(a) + w), solid)
        }
        if !solid {
            let b = P(2. * c.0 - a.0, 2. * c.1 - a.1);
            if let Some(arc) = curve::Arc::new(a, b, a) {
                add(Shape::Arc(arc, w), true)
            }
        }
    } else if let Some(s) = g.get("arc") {
        let (a, m, b) = (pt(&s["start"]), pt(&s["mid"]), pt(&s["end"]));
        if let Some(arc) = curve::Arc::new(a, m, b) {
            add(Shape::Arc(arc, w), true)
        } else {
            add(Shape::Capsule(a, m, w), true);
            add(Shape::Capsule(m, b, w), true);
        }
    } else if let Some(s) = g.get("polygon") {
        for poly in s["polygons"].as_array().into_iter().flatten() {
            let (v, margin) = nodes(&poly["outline"], 0, &mut vec![]);
            let holes = poly["holes"].as_array().is_some_and(|h| !h.is_empty());
            if filled && v.len() >= 3 {
                add(Shape::Poly(v.clone()), solid && !holes && margin == 0.)
            }
            if !solid || holes || w + margin > 0. {
                for (&a, &b) in v.iter().zip(v.iter().cycle().skip(1)) {
                    add(Shape::Capsule(a, b, w + margin), margin == 0.);
                }
            }
        }
    } else if let Some(s) = g.get("bezier") {
        // A cubic Bezier stays inside the convex hull of its control points.
        let v = ["start", "control1", "control2", "end"].map(|key| pt(&s[key]));
        let (x, y, right, bottom) = Shape::Poly(v.to_vec()).bbox();
        add(
            Shape::Rect(
                P((x + right) / 2., (y + bottom) / 2.),
                (right - x) / 2. + w,
                (bottom - y) / 2. + w,
                0.,
                0.,
            ),
            false,
        );
    } else if let Some(s) = g.get("ellipse").or_else(|| g.get("ellipse_arc")) {
        let r = mm(&s["major_radius"]["value_nm"]).max(mm(&s["minor_radius"]["value_nm"]));
        add(Shape::Circle(pt(&s["center"]), r + w), false);
    }
}

impl Item {
    pub(super) fn belongs_to_pad(&self, reference: &str) -> bool {
        matches!(self.kind, Kind::Pad | Kind::Hole)
            && !reference.is_empty()
            && self.of.0 == reference
    }
}

impl Board {
    /// Other placements in the same batch must see both parts of a plated pad move.
    pub fn move_pads(&mut self, reference: &str, at: P, turn: f64, by: P) {
        for item in self
            .items
            .iter_mut()
            .filter(|i| i.belongs_to_pad(reference))
        {
            item.shape = item.shape.moved(at, turn, by);
        }
    }

    // Keep the electrical item and its drill on the same layers with the
    // same net and KIID. Only the electrical item can join a copper island.
    pub(super) fn push_copper(&mut self, item: Item, drill: Option<Shape>, kind: Kind) {
        let hole = drill.map(|shape| Item {
            shape,
            layers: item.layers,
            net: item.net.clone(),
            kind,
            of: item.of.clone(),
            smd: false,
        });
        self.items.push(item);
        self.items.extend(hole);
    }

    // PCB_VIA::GetDrillValue uses the net class for a non-positive diameter.
    pub(super) fn via_drill(&self, net: &str, laser: bool, explicit: f64) -> f64 {
        if explicit > 0. {
            return explicit;
        }
        self.via_drills.get(net).map_or(0., |d| d[laser as usize])
    }

    pub(super) fn push_via(&mut self, item: Item, at: P, diameter: f64, laser: bool) {
        // A uniform annulus on every layer already protects the hole
        // unless a stricter drill rule applies.
        let separate = self.hole_clearance > self.min_clearance
            || self.hole_to_hole_min > 0.
            || matches!(item.shape, Shape::PadStack(_));
        self.push_copper(
            item,
            (diameter > 0. && separate).then_some(Shape::Circle(at, diameter / 2.)),
            if laser { Kind::LaserHole } else { Kind::Hole },
        );
    }

    /// Only confirmed pad geometry on a common layer can justify an automatic
    /// ripup. A primitive's conservative bounds can block a new route but
    /// cannot justify deleting an existing track.
    pub fn crossing_nets(&self, refs: &[String]) -> Vec<String> {
        let mut crossing = vec![];
        for r in refs {
            for pad in self.items.iter().filter(|it| it.belongs_to_pad(r)) {
                let need = if pad.kind == Kind::Hole {
                    self.hole_clearance
                } else {
                    self.net_clearance(&pad.net)
                };
                for (mask, piece, copper) in pad.shape.pieces(pad.layers) {
                    if !copper {
                        continue;
                    }
                    let pts = piece.samples(0.1);
                    let Some(&first) = pts.first() else { continue };
                    for other in self.items.iter().filter(|it| {
                        matches!(it.kind, Kind::Track | Kind::Via)
                            && !it.net.is_empty()
                            && it.net != pad.net
                            && it.layers & mask != 0
                    }) {
                        if !crossing.contains(&other.net)
                            && other.shape.pieces(other.layers & mask).any(|(_, s, _)| {
                                pts.iter().any(|q| s.dist(*q) < need - 1e-6)
                                    || piece.dist(s.anchor(first)) < need - 1e-6
                            })
                        {
                            crossing.push(other.net.clone());
                        }
                    }
                }
            }
        }
        crossing
    }
}
