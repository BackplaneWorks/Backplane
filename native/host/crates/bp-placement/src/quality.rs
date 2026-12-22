//! Layout-quality terms a designer sees at a glance: passives in rows and
//! columns, tight supply and crystal loops, open escape channels at dense ICs.
//!
//! Everything is a sum of terms over at most two parts, so the cost that
//! touches part `i` is exact: for a single-part move,
//! `local(i, after) - local(i, before) == total(after) - total(before)`.
//! `Quality` holds indices only, never poses, and is shared by all starts.
use super::*;
use serde_json::{json, Value};

/// Objective weights, in the solver's cost units (about mm of weighted wire).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Weights {
    /// Reward for one pair of row mates sharing a centre line.
    pub align: f64,
    /// Offset in mm at which that reward has faded to nothing.
    pub align_reach: f64,
    /// Mates farther apart than this do not form a row.
    pub align_radius: f64,
    /// Per mm of return path from a decoupler's second pad to the IC.
    pub return_path: f64,
    /// Per mm of perimeter of an explicit critical loop.
    pub loop_perimeter: f64,
    /// Per mm a part intrudes into the escape channel of a dense IC edge.
    pub escape: f64,
    /// Width in mm of that channel, measured from the IC's courtyard. Small
    /// ICs under 16 pads get half of it.
    pub escape_channel: f64,
}
impl Default for Weights {
    fn default() -> Self {
        Self {
            align: 0.2,
            align_reach: 0.8,
            align_radius: 6.,
            return_path: 0.4,
            loop_perimeter: 1.,
            escape: 3.,
            escape_channel: 0.3,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Any,
    Row,
    Col,
}
#[derive(Clone, Copy)]
struct Mate {
    other: usize,
    weight: f64,
    axis: Axis,
    pitch: f64,
}
struct Leg {
    a: Pin,
    b: Pin,
    weight: f64,
}
struct Hub {
    part: usize,
    reach: f64,
    /// Escape strips outside each pad row, in the footprint frame.
    strips: Vec<Rect>,
}
struct Ring {
    parts: Vec<usize>,
    weight: f64,
    max: f64,
}

pub struct Quality {
    w: Weights,
    centre: Vec<P>,
    reach: Vec<f64>,
    mates: Vec<Vec<Mate>>,
    legs: Vec<Leg>,
    legs_of: Vec<Vec<usize>>,
    hubs: Vec<Hub>,
    hub_of: Vec<Option<usize>>,
    rings: Vec<Ring>,
    rings_of: Vec<Vec<usize>>,
}

const HUB_PADS: usize = 8;
const ESCAPE_PADS: usize = 8;
const ROW: usize = 12;

fn body(p: &Part) -> (i64, i64) {
    let s = p.rect.size();
    let (a, b) = if s.0 < s.1 { (s.0, s.1) } else { (s.1, s.0) };
    ((a * 20.).round() as i64, (b * 20.).round() as i64)
}

impl Quality {
    pub fn new(b: &Board) -> Self {
        Self::with(b, Weights::default())
    }
    pub fn with(b: &Board, w: Weights) -> Self {
        let n = b.parts.len();
        let passive = |i: usize| b.parts[i].pads.len() == 2;
        let hub = |i: usize| b.parts[i].pads.len() >= HUB_PADS;
        let mut q = Self {
            w,
            centre: b.parts.iter().map(|p| p.rect.center()).collect(),
            reach: b
                .parts
                .iter()
                .map(|p| p.rect.0.sq().max(p.rect.1.sq()).sqrt())
                .collect(),
            mates: vec![vec![]; n],
            legs: vec![],
            legs_of: vec![vec![]; n],
            hubs: vec![],
            hub_of: vec![None; n],
            rings: vec![],
            rings_of: vec![vec![]; n],
        };
        // Rows: equal-bodied passives serving the same IC, by rule or small net.
        let mut serve: Map<(usize, (i64, i64)), BTreeSet<usize>> = Map::new();
        let mut add = |part: usize, to: usize| {
            if passive(part) && hub(to) && !b.parts[part].fixed {
                serve
                    .entry((to, body(&b.parts[part])))
                    .or_default()
                    .insert(part);
            }
        };
        for r in &b.rules {
            if r.mate.is_none() {
                add(r.a.part, r.b.part);
                add(r.b.part, r.a.part);
            }
        }
        for net in &b.nets {
            if net.pins.len() <= 4 {
                for u in &net.pins {
                    for v in &net.pins {
                        add(u.part, v.part)
                    }
                }
            }
        }
        let x = b.original();
        let at = |i: usize| x[i].at(q.centre[i]);
        let mut groups: Vec<(Vec<usize>, f64, Axis, f64)> = vec![];
        for ((to, _), set) in serve {
            // Neighbours around the IC share a row. Split long lists by bearing.
            let c = at(to);
            let mut list: Vec<_> = set.into_iter().collect();
            list.sort_by(|&i, &j| {
                let (u, v) = (at(i) - c, at(j) - c);
                u.1.atan2(u.0).total_cmp(&v.1.atan2(v.0)).then(i.cmp(&j))
            });
            for chunk in list.chunks(ROW) {
                if chunk.len() > 1 {
                    groups.push((chunk.to_vec(), 1., Axis::Any, 0.))
                }
            }
        }
        // Series parts on the two legs of a pair run side by side.
        for r in &b.rules {
            if let Some((c, d)) = r.mate {
                for (i, j) in [(r.a.part, c.part), (r.b.part, d.part)] {
                    if i != j && passive(i) && passive(j) && body(&b.parts[i]) == body(&b.parts[j])
                    {
                        groups.push((vec![i, j], 3., Axis::Any, 0.))
                    }
                }
            }
        }
        for g in &b.align_groups {
            let axis = match g.axis.as_deref() {
                Some("row") => Axis::Row,
                Some("col") | Some("column") => Axis::Col,
                _ => Axis::Any,
            };
            groups.push((g.parts.clone(), 2. * g.weight, axis, g.pitch.unwrap_or(0.)))
        }
        for g in &b.buses {
            groups.push((g.parts.clone(), 2. * g.weight, Axis::Any, 0.))
        }
        for (parts, weight, axis, pitch) in groups {
            for &i in &parts {
                for &j in &parts {
                    if i == j || b.parts[i].fixed && b.parts[j].fixed {
                        continue;
                    }
                    match q.mates[i].iter_mut().find(|m| m.other == j) {
                        Some(m) if m.weight >= weight => (),
                        Some(m) => {
                            *m = Mate {
                                other: j,
                                weight,
                                axis,
                                pitch,
                            }
                        }
                        None => q.mates[i].push(Mate {
                            other: j,
                            weight,
                            axis,
                            pitch,
                        }),
                    }
                }
            }
        }
        // Return path: the decoupler's other pad wants the IC's pin on that
        // net next to the supply pin, which closes the smallest current loop.
        for r in &b.rules {
            if r.mate.is_some() {
                continue;
            }
            for (cap, pin) in [(r.a, r.b), (r.b, r.a)] {
                let (c, h) = (&b.parts[cap.part], &b.parts[pin.part]);
                if !passive(cap.part) || passive(pin.part) || c.fixed && h.fixed {
                    continue;
                }
                let Some(other) = c.pads.iter().find(|p| p.offset != cap.offset) else {
                    continue;
                };
                let near = h
                    .pads
                    .iter()
                    .filter(|p| !other.net.is_empty() && p.net == other.net)
                    .map(|p| (p.offset.dist(pin.offset), p.offset))
                    .min_by(|u, v| u.0.total_cmp(&v.0));
                if let Some((d, offset)) = near.filter(|t| t.0 <= 3.) {
                    let _ = d;
                    q.legs_of[cap.part].push(q.legs.len());
                    q.legs_of[pin.part].push(q.legs.len());
                    q.legs.push(Leg {
                        a: Pin {
                            part: cap.part,
                            offset: other.offset,
                        },
                        b: Pin {
                            part: pin.part,
                            offset,
                        },
                        weight: r.weight,
                    });
                }
                break;
            }
        }
        // Escape channels: a strip outside every populated pad row of a dense IC.
        for (i, p) in b.parts.iter().enumerate() {
            if p.pads.len() < ESCAPE_PADS {
                continue;
            }
            let pads = Rect::bounds(p.pads.iter().map(|d| d.offset)).unwrap();
            let s = pads.size();
            let band = P(s.0 * 0.15, s.1 * 0.15);
            let count = |f: &dyn Fn(P) -> bool| p.pads.iter().filter(|d| f(d.offset)).count();
            let e = w.escape_channel * if p.pads.len() < 16 { 0.5 } else { 1. };
            let c = p.rect;
            let mut strips = vec![];
            if count(&|o| o.0 <= pads.0 .0 + band.0) >= 3 {
                strips.push(Rect(P(c.0 .0 - e, c.0 .1), P(c.0 .0, c.1 .1)))
            }
            if count(&|o| o.0 >= pads.1 .0 - band.0) >= 3 {
                strips.push(Rect(P(c.1 .0, c.0 .1), P(c.1 .0 + e, c.1 .1)))
            }
            if count(&|o| o.1 <= pads.0 .1 + band.1) >= 3 {
                strips.push(Rect(P(c.0 .0, c.0 .1 - e), P(c.1 .0, c.0 .1)))
            }
            if count(&|o| o.1 >= pads.1 .1 - band.1) >= 3 {
                strips.push(Rect(P(c.0 .0, c.1 .1), P(c.1 .0, c.1 .1 + e)))
            }
            // An area array has pads everywhere and escapes through vias.
            let inner = count(&|o| {
                o.0 > pads.0 .0 + band.0
                    && o.0 < pads.1 .0 - band.0
                    && o.1 > pads.0 .1 + band.1
                    && o.1 < pads.1 .1 - band.1
            });
            if strips.is_empty() || inner * 2 > p.pads.len() {
                continue;
            }
            q.hub_of[i] = Some(q.hubs.len());
            q.hubs.push(Hub {
                part: i,
                reach: c.0.sq().max(c.1.sq()).sqrt() + e * 1.5,
                strips,
            });
        }
        for l in &b.loops {
            for &i in &l.parts {
                q.rings_of[i].push(q.rings.len())
            }
            q.rings.push(Ring {
                parts: l.parts.clone(),
                weight: l.weight,
                max: l.max_perimeter.unwrap_or(0.),
            });
        }
        q
    }

    #[inline]
    fn at(&self, i: usize, x: &[Pose]) -> P {
        x[i].at(self.centre[i])
    }
    #[inline]
    fn pair(&self, m: Mate, a: P, qa: u8, c: P, qc: u8) -> f64 {
        let d = c - a;
        let (dx, dy) = (d.0.abs(), d.1.abs());
        let r = self.w.align_radius;
        if dx >= r || dy >= r {
            return 0.;
        }
        let off = match m.axis {
            Axis::Row => dy,
            Axis::Col => dx,
            Axis::Any => dx.min(dy),
        };
        if off >= self.w.align_reach {
            return 0.;
        }
        let along = dx.max(dy);
        let near = ((r - along) / (r * 0.5)).min(1.);
        let turn = if (qa ^ qc) & 1 == 0 { 1. } else { 0.4 };
        -self.w.align * m.weight * (1. - off / self.w.align_reach) * near * turn
    }
    #[inline]
    fn leg(&self, l: &Leg, x: &[Pose]) -> f64 {
        self.w.return_path * l.weight * l.a.at(x).dist(l.b.at(x))
    }
    #[inline]
    fn depth(&self, b: &Board, h: &Hub, j: usize, x: &[Pose]) -> f64 {
        let (u, v) = (x[h.part], x[j]);
        let d = v.xy - u.xy;
        let reach = h.reach + self.reach[j];
        if j == h.part || d.0.abs() > reach || d.1.abs() > reach {
            return 0.;
        }
        let (p, o) = (&b.parts[h.part], &b.parts[j]);
        if b.mask_at(h.part, u) & b.mask_at(j, v) == 0 || p.fixed && o.fixed {
            return 0.;
        }
        let r = o.rect.placed(v);
        let mut depth = 0.;
        for s in &h.strips {
            let pen = s.placed(u).penetration(r);
            if pen.0 > 0. && pen.1 > 0. {
                depth += pen.0.min(pen.1)
            }
        }
        depth
    }
    #[inline]
    fn intrusion(&self, b: &Board, h: &Hub, j: usize, x: &[Pose]) -> f64 {
        self.w.escape * self.depth(b, h, j, x)
    }
    fn ring(&self, r: &Ring, x: &[Pose]) -> f64 {
        let n = r.parts.len();
        let mut length = 0.;
        for k in 0..n {
            if n == 2 && k == 1 {
                break;
            }
            length += self
                .at(r.parts[k], x)
                .dist(self.at(r.parts[(k + 1) % n], x))
        }
        let over = if r.max > 0. {
            (length - r.max).max(0.)
        } else {
            0.
        };
        self.w.loop_perimeter * r.weight * (length + 2. * over)
    }

    /// Every term that involves part `i`.
    pub fn local(&self, b: &Board, i: usize, x: &[Pose]) -> f64 {
        self.touching(b, i, x, &[])
    }
    /// The same for a group move, each shared term counted once.
    pub fn local_many(&self, b: &Board, ids: &[usize], x: &[Pose]) -> f64 {
        let mut cost = 0.;
        for (k, &i) in ids.iter().enumerate() {
            cost += self.touching(b, i, x, &ids[..k])
        }
        cost
    }
    // Skip terms already counted for a part in `seen`.
    fn touching(&self, b: &Board, i: usize, x: &[Pose], seen: &[usize]) -> f64 {
        let mut cost = 0.;
        if !self.mates[i].is_empty() {
            let (a, qa) = (self.at(i, x), x[i].q);
            for &m in &self.mates[i] {
                if !seen.contains(&m.other) {
                    cost += self.pair(m, a, qa, self.at(m.other, x), x[m.other].q)
                }
            }
        }
        for &k in &self.legs_of[i] {
            let l = &self.legs[k];
            let other = if l.a.part == i { l.b.part } else { l.a.part };
            if !seen.contains(&other) {
                cost += self.leg(l, x)
            }
        }
        for &k in &self.rings_of[i] {
            let r = &self.rings[k];
            if !r.parts.iter().any(|p| seen.contains(p)) {
                cost += self.ring(r, x)
            }
        }
        for h in &self.hubs {
            if h.part != i && !seen.contains(&h.part) {
                cost += self.intrusion(b, h, i, x)
            }
        }
        if let Some(k) = self.hub_of[i] {
            for j in 0..x.len() {
                if !seen.contains(&j) {
                    cost += self.intrusion(b, &self.hubs[k], j, x)
                }
            }
        }
        cost
    }
    pub fn total(&self, b: &Board, x: &[Pose]) -> f64 {
        let mut cost = 0.;
        for i in 0..x.len() {
            if !self.mates[i].is_empty() {
                let (a, qa) = (self.at(i, x), x[i].q);
                for &m in &self.mates[i] {
                    if m.other > i {
                        cost += self.pair(m, a, qa, self.at(m.other, x), x[m.other].q)
                    }
                }
            }
        }
        cost += self.legs.iter().map(|l| self.leg(l, x)).sum::<f64>();
        cost += self.rings.iter().map(|r| self.ring(r, x)).sum::<f64>();
        for h in &self.hubs {
            for j in 0..x.len() {
                cost += self.intrusion(b, h, j, x)
            }
        }
        cost
    }

    /// A proposal that puts `i` on the centre line of its nearest row mate, at
    /// the mate's orientation, abutting it when already close. Otherwise the
    /// board grid. The caller checks legality and decides by cost.
    pub fn snap(&self, b: &Board, i: usize, x: &[Pose]) -> Option<Pose> {
        let p = &b.parts[i];
        let old = x[i];
        let a = self.at(i, x);
        let best = self.mates[i]
            .iter()
            .map(|&m| (m, self.at(m.other, x)))
            .filter(|(_, c)| {
                (c.0 - a.0).abs() < self.w.align_radius && (c.1 - a.1).abs() < self.w.align_radius
            })
            .min_by(|u, v| {
                u.1.dist(a)
                    .total_cmp(&v.1.dist(a))
                    .then(u.0.other.cmp(&v.0.other))
            });
        let mut u = old;
        if let Some((m, c)) = best {
            let j = m.other;
            if (x[j].q ^ u.q) & 1 == 1 && b.q_allowed_for_flip(i, x[j].q, u.flip) {
                u.q = x[j].q
            }
            let d = c - a;
            let row = match m.axis {
                Axis::Row => true,
                Axis::Col => false,
                Axis::Any => d.1.abs() <= d.0.abs(),
            };
            let (mine, theirs) = (p.rect.placed(u).size(), b.parts[j].rect.placed(x[j]).size());
            let gap = b.clearance.max(0.1);
            let step = |own: f64, other: f64| {
                if m.pitch > 0. {
                    m.pitch
                } else {
                    (own + other) * 0.5 + gap
                }
            };
            let mut target = a;
            if row {
                target.1 = c.1;
                let s = step(mine.0, theirs.0);
                if d.0.abs() < 1.6 * s {
                    target.0 = c.0 - s * if d.0 > 0. { 1. } else { -1. }
                }
            } else {
                target.0 = c.0;
                let s = step(mine.1, theirs.1);
                if d.1.abs() < 1.6 * s {
                    target.1 = c.1 - s * if d.1 > 0. { 1. } else { -1. }
                }
            }
            // Centre offsets turn with the part. Solve for the origin.
            u.xy = target - (u.at(self.centre[i]) - u.xy);
        } else if let Some(g) = b.grid {
            u.xy = P((u.xy.0 / g).round() * g, (u.xy.1 / g).round() * g)
        }
        (u.xy.dist(old.xy) > 1e-9 || u.q != old.q).then_some(u)
    }

    /// Every pose that lines `i` up with a mate in range: on its row, on its
    /// column, and abutting it on either side of each.
    pub(crate) fn lineups(&self, b: &Board, i: usize, x: &[Pose], out: &mut Vec<Pose>) {
        out.clear();
        let a = self.at(i, x);
        let gap = b.clearance.max(0.1);
        for &m in &self.mates[i] {
            let j = m.other;
            let c = self.at(j, x);
            if (c.0 - a.0).abs() >= self.w.align_radius || (c.1 - a.1).abs() >= self.w.align_radius
            {
                continue;
            }
            let theirs = b.parts[j].rect.placed(x[j]).size();
            for turn in [false, true] {
                let mut u = x[i];
                if turn {
                    if (x[j].q ^ u.q) & 1 == 0 || !b.q_allowed_for_flip(i, x[j].q, u.flip) {
                        continue;
                    }
                    u.q = x[j].q
                }
                let mine = b.parts[i].rect.placed(u).size();
                let shift = u.at(self.centre[i]) - u.xy;
                let step = |own: f64, other: f64| {
                    if m.pitch > 0. {
                        m.pitch
                    } else {
                        (own + other) * 0.5 + gap
                    }
                };
                if m.axis != Axis::Col {
                    let s = step(mine.0, theirs.0);
                    for px in [a.0, c.0 - s, c.0 + s] {
                        out.push(Pose {
                            xy: P(px, c.1) - shift,
                            ..u
                        })
                    }
                }
                if m.axis != Axis::Row {
                    let s = step(mine.1, theirs.1);
                    for py in [a.1, c.1 - s, c.1 + s] {
                        out.push(Pose {
                            xy: P(c.0, py) - shift,
                            ..u
                        })
                    }
                }
            }
        }
    }

    /// Metrics for the score and the monitor. Lengths in mm.
    pub fn report(&self, b: &Board, x: &[Pose]) -> Value {
        let (mut pairs, mut aligned, mut mixed, mut offset) = (0, 0, 0, 0.);
        let mut on_line = vec![false; x.len()];
        for i in 0..x.len() {
            // Judge each part against its nearest mate only.
            let a = self.at(i, x);
            let near = self.mates[i]
                .iter()
                .map(|m| (m, self.at(m.other, x)))
                .min_by(|u, v| u.1.dist(a).total_cmp(&v.1.dist(a)));
            if let Some((m, c)) = near {
                let d = c - a;
                let off = match m.axis {
                    Axis::Row => d.1.abs(),
                    Axis::Col => d.0.abs(),
                    Axis::Any => d.0.abs().min(d.1.abs()),
                };
                pairs += 1;
                offset += off.min(self.w.align_reach);
                on_line[i] = off < 0.011;
                aligned += on_line[i] as usize;
                mixed += ((x[i].q ^ x[m.other].q) & 1) as usize;
            }
        }
        let legs: f64 = self.legs.iter().map(|l| l.a.at(x).dist(l.b.at(x))).sum();
        let mut blocked = vec![];
        let mut depth = 0.;
        for h in &self.hubs {
            for j in 0..x.len() {
                let d = self.depth(b, h, j, x);
                if d > 1e-6 {
                    depth += d;
                    blocked.push([&b.parts[h.part].name, &b.parts[j].name])
                }
            }
        }
        json!({
            "cost": self.total(b, x),
            "row_parts": pairs, "row_aligned": aligned, "row_mixed_orientation": mixed,
            "row_offset_mean": if pairs == 0 { None } else { Some(offset / pairs as f64) },
            "return_paths": self.legs.len(),
            "return_path_mean": if self.legs.is_empty() { None } else { Some(legs / self.legs.len() as f64) },
            "loops": self.rings.iter().zip(&b.loops).map(|(r, l)| json!({"name": l.name, "cost": self.ring(r, x)})).collect::<Vec<_>>(),
            "escape_hubs": self.hubs.len(), "escape_intrusion": depth, "escape_blocked": blocked,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 16-pad IC with supply pads alternating with ground, six decouplers
    /// scattered around it, on a 30 mm square board.
    pub(crate) fn board(extra: serde_json::Value) -> Board {
        let mut s =
            String::from("(kicad_pcb (gr_rect (start 0 0)(end 30 30)(layer \"Edge.Cuts\"))\n");
        s += "(footprint \"ic\" (layer \"F.Cu\")(locked yes)(at 15 15)(property \"Reference\" \"U1\")\n (fp_rect (start -2.5 -2.5)(end 2.5 2.5)(layer \"F.CrtYd\"))\n";
        for k in 0..16 {
            let t = -1.5 + (k % 4) as f64;
            let (x, y) = [(t, -2.), (2., t), (-t, 2.), (-2., -t)][k / 4];
            let net = if k % 2 == 0 {
                format!("V{k}")
            } else {
                "GND".into()
            };
            s += &format!(
                " (pad \"{}\" smd rect (at {x} {y})(size 0.3 0.3)(net \"{net}\"))\n",
                k + 1
            );
        }
        s += ")\n";
        let mut spec = serde_json::json!({"decaps": {}, "clearance": 0.05});
        for k in 0..6 {
            let (x, y) = [
                (6., 7.),
                (9., 22.),
                (22., 9.3),
                (24., 21.),
                (15.4, 6.),
                (7., 15.2),
            ][k];
            s += &format!(
                "(footprint \"c\" (layer \"F.Cu\")(at {x} {y})(property \"Reference\" \"C{k}\")\n (fp_rect (start -0.9 -0.45)(end 0.9 0.45)(layer \"F.CrtYd\"))\n (pad \"1\" smd rect (at -0.5 0)(size 0.5 0.5)(net \"V{0}\"))\n (pad \"2\" smd rect (at 0.5 0)(size 0.5 0.5)(net \"GND\")))\n",
                2 * k
            );
            spec["decaps"][format!("C{k}.1")] = format!("U1.{}", 2 * k + 1).into();
        }
        s += ")";
        for (k, v) in extra.as_object().into_iter().flatten() {
            spec[k] = v.clone()
        }
        read(s.as_bytes(), serde_json::from_value(spec).unwrap()).unwrap()
    }
    pub(crate) struct Rng(pub u64);
    impl Rng {
        pub fn draw(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    #[test]
    fn infers_rows_return_paths_and_escape_channels() {
        let b = board(serde_json::json!({}));
        let q = Quality::new(&b);
        assert_eq!(q.hubs.len(), 1);
        assert_eq!(q.hubs[0].strips.len(), 4);
        assert_eq!(q.legs.len(), 6);
        // Every decoupler is a row mate of the other five.
        assert!((0..6).all(|i| q.mates[i].len() == 5));
        assert!(q.mates[6].is_empty());
    }
    #[test]
    fn local_change_equals_total_change() {
        let b = board(serde_json::json!({"loops": [{"name": "l", "parts": ["C0", "C1", "U1"]}]}));
        let q = Quality::new(&b);
        let mut x = b.original();
        let mut rng = Rng(0x9e3779b97f4a7c15);
        for step in 0..400 {
            // Mostly near the IC, where rows, return paths and channels all act.
            let i = (rng.draw() * 6.) as usize;
            let j = (i + 1 + (rng.draw() * 5.) as usize) % 6;
            let spot = |rng: &mut Rng| P(10. + rng.draw() * 10., 10. + rng.draw() * 10.);
            let (total, old) = (q.total(&b, &x), x.clone());
            if step % 3 == 0 {
                let before = q.local_many(&b, &[i, j], &x);
                x[i] = Pose {
                    xy: spot(&mut rng),
                    q: (rng.draw() * 4.) as u8,
                    ..x[i]
                };
                x[j] = Pose {
                    xy: spot(&mut rng),
                    q: (rng.draw() * 4.) as u8,
                    ..x[j]
                };
                let d = q.local_many(&b, &[i, j], &x) - before;
                assert!(
                    (q.total(&b, &x) - total - d).abs() < 1e-9,
                    "pair move {step}"
                );
            } else {
                let before = q.local(&b, i, &x);
                x[i] = Pose {
                    xy: spot(&mut rng),
                    q: (rng.draw() * 4.) as u8,
                    ..x[i]
                };
                let d = q.local(&b, i, &x) - before;
                assert!((q.total(&b, &x) - total - d).abs() < 1e-9, "move {step}");
            }
            if rng.draw() < 0.3 {
                x = old
            }
        }
    }
    #[test]
    fn rewards_rows_tight_returns_and_clear_channels() {
        let b = board(serde_json::json!({}));
        let q = Quality::new(&b);
        let mut x = b.original();
        // Two mates side by side, then on one line.
        x[0].xy = P(5., 5.);
        x[1].xy = P(7.2, 5.4);
        let rows = Quality::with(
            &b,
            Weights {
                return_path: 0.,
                ..Weights::default()
            },
        );
        let ragged = rows.total(&b, &x);
        x[1].xy = P(7.2, 5.);
        assert!(rows.total(&b, &x) < ragged);
        assert_eq!(q.report(&b, &x)["row_aligned"], 2);
        // Reversing a decoupler lengthens its return path.
        let straight = q.total(&b, &x);
        x[4].q = 2;
        assert!(q.total(&b, &x) > straight);
        x[4].q = 0;
        // Against the IC courtyard the part sits in the escape channel.
        x[5].xy = P(15. - 2.5 - 0.45 - 0.05, 15.);
        x[5].q = 1;
        let blocked = q.report(&b, &x);
        assert_eq!(blocked["escape_blocked"], serde_json::json!([["U1", "C5"]]));
        x[5].xy.0 -= 0.3;
        assert!(
            q.total(&b, &x)
                < q.total(&b, &{
                    let mut y = x.clone();
                    y[5].xy.0 += 0.3;
                    y
                })
        );
        assert_eq!(q.report(&b, &x)["escape_blocked"], serde_json::json!([]));
    }
    #[test]
    fn snap_lines_up_with_the_nearest_mate() {
        let b = board(serde_json::json!({}));
        let q = Quality::new(&b);
        let mut x = b.original();
        x[0].xy = P(5., 5.);
        x[1] = Pose {
            xy: P(7.3, 5.4),
            q: 1,
            ..x[1]
        };
        let u = q.snap(&b, 1, &x).unwrap();
        // Same orientation, same row, abutting at max(clearance, 0.1).
        assert_eq!(u.q & 1, 0);
        assert!((u.xy.1 - 5.).abs() < 1e-12);
        assert!((u.xy.0 - (5. + 1.8 + 0.1)).abs() < 1e-12);
        assert_eq!(q.snap(&b, 6, &x), None);
    }
    #[test]
    fn zero_weights_cost_nothing() {
        let b = board(serde_json::json!({"quality": {"align": 0, "return_path": 0, "escape": 0}}));
        assert_eq!(b.quality().total(&b, &b.original()), 0.);
    }
}
