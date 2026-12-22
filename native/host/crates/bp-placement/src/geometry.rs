//! Screen coordinates in mm. Offsets already include the input footprint rotation.
//! The annealer applies only exact quarter turns, even for an off-centre origin.
use crate::Board;
use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct P(pub f64, pub f64);
impl Add for P {
    type Output = Self;
    fn add(self, b: P) -> P {
        P(self.0 + b.0, self.1 + b.1)
    }
}
impl Sub for P {
    type Output = Self;
    fn sub(self, b: P) -> P {
        P(self.0 - b.0, self.1 - b.1)
    }
}
impl Mul<f64> for P {
    type Output = Self;
    fn mul(self, b: f64) -> P {
        P(self.0 * b, self.1 * b)
    }
}
impl P {
    pub fn turn(self, q: u8) -> P {
        match q % 4 {
            0 => self,
            1 => P(self.1, -self.0),
            2 => P(-self.0, -self.1),
            _ => P(-self.1, self.0),
        }
    }
    pub fn rotate(self, degrees: f64) -> P {
        if degrees % 90.0 == 0.0 {
            return self.turn((degrees.rem_euclid(360.0) / 90.0) as u8);
        }
        let (s, c) = degrees.to_radians().sin_cos();
        P(self.0 * c + self.1 * s, self.1 * c - self.0 * s)
    }
    pub fn sq(self) -> f64 {
        self.0 * self.0 + self.1 * self.1
    }
    pub fn dist(self, b: P) -> f64 {
        (self - b).sq().sqrt()
    }
    fn cross(self, b: P) -> f64 {
        self.0 * b.1 - self.1 * b.0
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Rect(pub P, pub P);
impl Rect {
    pub fn new(a: P, b: P) -> Self {
        Self(P(a.0.min(b.0), a.1.min(b.1)), P(a.0.max(b.0), a.1.max(b.1)))
    }
    pub fn bounds(mut points: impl Iterator<Item = P>) -> Option<Self> {
        let p = points.next()?;
        Some(points.fold(Self(p, p), |r, p| r.union(Self(p, p))))
    }
    pub fn union(self, r: Self) -> Self {
        Self(Self::new(self.0, r.0).0, Self::new(self.1, r.1).1)
    }
    pub fn center(self) -> P {
        (self.0 + self.1) * 0.5
    }
    pub fn size(self) -> P {
        self.1 - self.0
    }
    pub fn grow(self, d: f64) -> Self {
        Self(self.0 - P(d, d), self.1 + P(d, d))
    }
    pub fn placed(self, p: Pose) -> Self {
        Self::new(p.at(self.0), p.at(self.1))
    }
    pub fn corners(self) -> [P; 4] {
        let Self(a, b) = self;
        [a, P(b.0, a.1), b, P(a.0, b.1)]
    }
    pub fn nearest(self, p: P) -> P {
        P(
            p.0.clamp(self.0 .0, self.1 .0),
            p.1.clamp(self.0 .1, self.1 .1),
        )
    }
    pub fn penetration(self, b: Self) -> P {
        P(
            (self.1 .0 - b.0 .0).min(b.1 .0 - self.0 .0),
            (self.1 .1 - b.0 .1).min(b.1 .1 - self.0 .1),
        )
    }
    pub fn hits(self, b: Self) -> bool {
        let p = self.penetration(b);
        p.0 > 1e-8 && p.1 > 1e-8
    }
}
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
pub struct Pose {
    pub xy: P,
    pub q: u8,
    /// On the side opposite the input side. KiCad's flip mirrors the footprint
    /// top to bottom about its origin and negates its angle, so a board-frame
    /// offset (x, y) becomes (x, -y) before the quarter turns. KiCad's left to
    /// right flip is the same pose with two more quarter turns.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flip: bool,
}
impl Pose {
    pub fn new(xy: P, q: u8) -> Self {
        Self { xy, q, flip: false }
    }
    pub fn at(self, p: P) -> P {
        self.xy + if self.flip { P(p.0, -p.1) } else { p }.turn(self.q)
    }
    /// Footprint angle in degrees as KiCad stores it for this pose.
    pub fn angle(self, input: f64) -> f64 {
        (if self.flip { -input } else { input } + 90. * self.q as f64).rem_euclid(360.)
    }
}
/// Layer bits are F = 1 and B = 2. A flipped footprint swaps them.
pub fn layers(mask: u8, flip: bool) -> u8 {
    if flip {
        (mask & 1) << 1 | (mask & 2) >> 1
    } else {
        mask
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Line(pub P, pub P);
impl Line {
    // Proper intersections only. Collinear runs and coincident ends are not crossings.
    pub fn crosses(self, Line(c, d): Self) -> bool {
        let Self(a, b) = self;
        if a.0.max(b.0) <= c.0.min(d.0)
            || c.0.max(d.0) <= a.0.min(b.0)
            || a.1.max(b.1) <= c.1.min(d.1)
            || c.1.max(d.1) <= a.1.min(b.1)
        {
            return false;
        }
        let u = b - a;
        let v = d - c;
        u.cross(c - a) * u.cross(d - a) < -1e-12 && v.cross(a - c) * v.cross(b - c) < -1e-12
    }
    // Separating axes of a segment and a rectangle. Include a wholly enclosed cutout.
    fn intersects(self, r: Rect) -> bool {
        let Self(a, b) = self;
        let bounds = Rect::new(a, b);
        let p = bounds.penetration(r);
        if p.0 < 0.0 || p.1 < 0.0 {
            return false;
        }
        let v = b - a;
        let s = r.size();
        v.cross(r.center() - a).abs() * 2.0 <= v.0.abs() * s.1 + v.1.abs() * s.0
    }
}

#[derive(Debug, Serialize)]
pub struct Outline {
    pub bounds: Rect,
    pub edges: Vec<Line>,
    pub arc_margin: f64,
}
impl Outline {
    pub fn new(edges: Vec<Line>, arc_margin: f64) -> Result<Self, String> {
        let bounds =
            Rect::bounds(edges.iter().flat_map(|e| [e.0, e.1])).ok_or("missing Edge.Cuts")?;
        for (i, e) in edges.iter().enumerate() {
            for p in [e.0, e.1] {
                if edges
                    .iter()
                    .enumerate()
                    .filter(|(j, l)| *j != i && (p.dist(l.0) < 1e-5 || p.dist(l.1) < 1e-5))
                    .count()
                    != 1
                {
                    return Err(format!("open or branched outline at {p:?}"));
                }
            }
        }
        Ok(Self {
            bounds,
            edges,
            arc_margin,
        })
    }
    pub fn contains(&self, r: Rect) -> bool {
        let r = r.grow(self.arc_margin + 1e-7);
        if self.bounds.union(r) != self.bounds {
            return false;
        }
        let p = r.center();
        let mut inside = false;
        for &e in &self.edges {
            if e.intersects(r) {
                return false;
            }
            let Line(a, b) = e;
            if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) * (b.0 - a.0) / (b.1 - a.1) {
                inside = !inside
            }
        }
        inside
    }
}

// Every collision test reads side and shape through the pose, never from the
// input fields, so a flipped part collides on the layer it actually occupies.
impl Board {
    /// 1 on F.Cu, 2 on B.Cu.
    pub fn side_at(&self, i: usize, u: Pose) -> u8 {
        layers(self.parts[i].side, u.flip)
    }
    /// Layers the body occupies. Both for through-hole courtyards.
    pub fn mask_at(&self, i: usize, u: Pose) -> u8 {
        layers(self.parts[i].mask, u.flip)
    }
    pub fn rect_at(&self, i: usize, u: Pose) -> Rect {
        self.parts[i].rect.placed(u)
    }
    /// Board keepouts on the occupied layers, and height zones on the mounted side.
    pub(crate) fn blocked(&self, i: usize, u: Pose) -> bool {
        let r = self.rect_at(i, u).grow(self.clearance);
        let mask = self.mask_at(i, u);
        let side = self.side_at(i, u);
        let h = self.heights[i];
        self.obstacles
            .iter()
            .any(|k| mask & k.mask != 0 && k.r.hits(r))
            || self
                .height_zones
                .iter()
                .any(|z| side & z.mask != 0 && h > z.max_height && z.r.hits(r))
    }
    pub(crate) fn conflict(&self, i: usize, u: Pose, j: usize, v: Pose) -> bool {
        let (a, b) = (&self.parts[i], &self.parts[j]);
        let (ma, mb) = (self.mask_at(i, u), self.mask_at(j, v));
        let r = a.rect.placed(u).grow(self.clearance);
        let t = b.rect.placed(v);
        (ma & mb != 0 && r.hits(t))
            || b.keepouts
                .iter()
                .any(|k| ma & layers(k.mask, v.flip) != 0 && r.hits(k.r.placed(v)))
            || a.keepouts.iter().any(|k| {
                mb & layers(k.mask, u.flip) != 0 && t.grow(self.clearance).hits(k.r.placed(u))
            })
    }
    /// Within the outline, the part's own allowed area and its allowed sides.
    pub(crate) fn inside(&self, i: usize, u: Pose) -> bool {
        let r = self.rect_at(i, u).grow(self.clearance);
        (self.parts[i].fixed || self.allowed_sides[i] & self.side_at(i, u) != 0)
            && self.outline.contains(r)
            && self.in_allowed_area(i, r)
    }
}
