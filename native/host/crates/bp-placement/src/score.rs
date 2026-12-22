use super::*;
use serde_json::{json, Value};

#[path = "incremental.rs"]
mod incremental;
pub(crate) use incremental::Incremental;

const LIMIT: usize = 12;

#[derive(Clone, Default)]
pub(super) struct Trace {
    length: f64,
    pub links: Vec<Line>,
}
impl Trace {
    pub fn crossings(&self, b: &Self) -> usize {
        let mut count = 0;
        for &a in &self.links {
            for &l in &b.links {
                count += a.crosses(l) as usize
            }
        }
        count
    }
    pub fn cost(&self, n: &Net) -> f64 {
        self.length * n.width * n.weight
    }
}
impl Net {
    pub fn trace(&self, x: &[Pose]) -> Trace {
        let mut trace = Trace::default();
        self.fill_trace(x, &mut trace);
        trace
    }
    fn fill_trace(&self, x: &[Pose], trace: &mut Trace) {
        trace.links.clear();
        let n = self.pins.len();
        if n == 2 {
            let a = self.pins[0].at(x);
            let b = self.pins[1].at(x);
            trace.length = (a.0 - b.0).abs() + (a.1 - b.1).abs();
            if self.pins[0].part != self.pins[1].part {
                trace.links.push(Line(a, b));
            }
            return;
        }
        // Plane-like fanouts contribute HPWL but no arbitrary star.
        if n > LIMIT {
            let size = Rect::bounds(self.pins.iter().map(|p| p.at(x)))
                .unwrap()
                .size();
            trace.length = size.0 + size.1;
            return;
        }
        let mut points = [P::default(); LIMIT];
        for (pt, pin) in points.iter_mut().zip(&self.pins) {
            *pt = pin.at(x);
        }
        let size = Rect::bounds(points[..n].iter().copied()).unwrap().size();
        trace.length = size.0 + size.1;
        // Prim's tree, with ties broken in input pad order.
        let mut d = [f64::INFINITY; LIMIT];
        let mut src = [0; LIMIT];
        let mut i = 0;
        for _ in 1..n {
            d[i] = -1.;
            let a = points[i];
            let mut best = f64::INFINITY;
            let mut next = 0;
            for j in 0..n {
                if d[j] < 0. {
                    continue;
                }
                let dist = (points[j] - a).sq();
                if dist < d[j] {
                    d[j] = dist;
                    src[j] = i
                }
                if d[j] < best {
                    best = d[j];
                    next = j
                }
            }
            i = next;
            if self.pins[i].part != self.pins[src[i]].part {
                trace.links.push(Line(points[src[i]], points[i]));
            }
        }
    }
}
impl Rule {
    pub fn distance(&self, x: &[Pose]) -> f64 {
        self.a.at(x).dist(self.b.at(x))
    }
    pub fn cost(&self, x: &[Pose]) -> f64 {
        let d = self.distance(x);
        if let Some((a, b)) = self.mate {
            let e = a.at(x).dist(b.at(x));
            // Equal lengths and similar directed vectors on the two legs.
            return (d - e).abs()
                + ((self.a.at(x) - self.b.at(x)) - (a.at(x) - b.at(x)))
                    .sq()
                    .sqrt()
                    * 0.4;
        }
        self.weight * (d + (d - self.max).max(0.) * 1.5)
    }
}
impl Board {
    /// Evaluate absolute positions and quarter turns relative to the input pose.
    /// The caller supplies one pose per footprint in original() order.
    pub fn score(&self, x: &[Pose]) -> Value {
        assert_eq!(x.len(), self.parts.len(), "expected one pose per footprint");
        let mut hpwl = 0.;
        let mut wire_area = 0.;
        let mut weighted_area = 0.;
        let mut crossings = 0;
        let mut traces = vec![];
        for n in &self.nets {
            let t = n.trace(x);
            hpwl += t.length;
            wire_area += t.length * n.width;
            weighted_area += t.cost(n);
            for prev in &traces {
                crossings += t.crossings(prev)
            }
            traces.push(t);
        }
        let mut overlaps = vec![];
        let mut boundary = vec![];
        let mut blocked = vec![];
        let mut poses = Map::new();
        let mut movable_conflicts = 0;
        for (i, p) in self.parts.iter().enumerate() {
            let u = x[i];
            poses.insert(
                &p.name,
                json!({"xy":u.xy,"rot":u.angle(p.angle),"q":u.q,"flip":u.flip,
                    "side":if self.side_at(i, u) == 1 { "F" } else { "B" }}),
            );
            let inherited_pin = !p.fixed
                && self.pinned_xy(i) == Some(p.xy)
                && u == Pose::new(p.xy, 0)
                && self.q_allowed_for_flip(i, u.q, u.flip)
                && (self.allowed_sides[i] & self.side_at(i, u)) != 0
                && self.in_allowed_area(i, self.rect_at(i, u).grow(self.clearance));
            if !self.inside(i, u) {
                movable_conflicts += usize::from(!p.fixed && !inherited_pin);
                boundary.push(&p.name)
            }
            if self.blocked(i, u) {
                movable_conflicts += usize::from(!p.fixed);
                blocked.push(vec![&p.name])
            }
            for (j, b) in self.parts[..i].iter().enumerate() {
                if self.conflict(i, u, j, x[j]) {
                    movable_conflicts += usize::from(!p.fixed || !b.fixed);
                    let r = p.rect.placed(u);
                    let t = b.rect.placed(x[j]);
                    if self.mask_at(i, u) & self.mask_at(j, x[j]) != 0 && r.hits(t) {
                        overlaps.push([&p.name, &b.name])
                    } else {
                        blocked.push(vec![&p.name, &b.name])
                    }
                }
            }
        }
        let mut decaps = Map::new();
        let mut sum = 0.;
        let mut flipped = 0;
        let mut violations = 0;
        for rule in &self.rules {
            let d = rule.distance(x);
            if rule.mate.is_none() && d > rule.max {
                violations += 1
            }
            if let Some((name, pin)) = &rule.decap {
                let u = x[rule.a.part];
                let other = u.at(rule.a.offset * -1.).dist(rule.b.at(x));
                sum += d;
                flipped += (d > other + 1e-7) as usize;
                decaps.insert(name, json!({"to":pin,"mm":d,"flipped_mm":other}));
            }
        }
        let sides = side::Sides::new(self).report(self, x);
        json!({"ignored_copper":self.ignored_copper, "strict_geometry_pass":overlaps.is_empty() && boundary.is_empty() && blocked.is_empty(),
            "movable_conflicts":movable_conflicts, "hpwl":hpwl,"wire_area":wire_area,"weighted_area":weighted_area,"crossings":crossings,
            "decap_mean":if decaps.is_empty(){None}else{Some(sum/decaps.len() as f64)},
            "wrong_way":flipped,"decaps":decaps,"proximity_violations":violations,
            "sides":sides,
            "quality":self.quality().report(self, x),
            "overlaps":overlaps,"boundary":boundary,"clearance_or_keepout":blocked,"poses":poses})
    }
}

#[test]
fn an_inherited_overhang_does_not_exempt_a_keepout_or_height_violation() {
    let pcb = br#"(kicad_pcb
        (gr_rect (start 0 0)(end 20 12)(layer "Edge.Cuts"))
        (footprint "jack" (layer "F.Cu")(at 19.6 6)(property "Reference" "J1")
          (fp_rect (start -1 -1)(end 1 1)(layer "F.CrtYd"))
          (pad "1" smd rect (at 0 0)(size 0.4 0.4)(net "V"))))"#;
    for spec in [
        json!({"lock_position":["J1"],"side_keepouts":[{"side":"F","rect":[[18,5],[20,7]]}]}),
        json!({"lock_position":["J1"],"part_heights":{"J1":3},
               "height_zones":[{"side":"F","rect":[[18,5],[20,7]],"max_height":2}]}),
    ] {
        let board = read(pcb, serde_json::from_value(spec).unwrap()).unwrap();
        let report = board.score(&board.original());
        assert_eq!(report["boundary"], json!(["J1"]));
        assert_eq!(report["clearance_or_keepout"], json!([["J1"]]));
        assert_eq!(report["movable_conflicts"], 1);
    }
}
