//! Exact arc geometry for same-net copper contact. Chords are for the
//! obstacle grid, where clearance can absorb a bounded approximation error.
use super::{Shape, P};
use std::f64::consts::{FRAC_PI_2, TAU};

// Roundoff allowance in mm, a thousandth of KiCad's 1 nm coordinate unit.
const EPS: f64 = 1e-9;

#[derive(Clone, Copy, Debug)]
pub struct Arc {
    pub(super) a: P,
    pub(super) b: P,
    pub(super) c: P,
    pub(super) r: f64,
    sweep: f64,
}

impl Arc {
    /// Quarter turn from the vertical side of a rounded rectangle to the
    /// horizontal side. Both signs point outwards from the rectangle.
    pub(super) fn corner(c: P, r: f64, sx: f64, sy: f64) -> Self {
        Self {
            a: P(c.0 + sx * r, c.1),
            b: P(c.0, c.1 + sy * r),
            c,
            r,
            sweep: sx * sy * FRAC_PI_2,
        }
    }

    pub(super) fn new(a: P, m: P, b: P) -> Option<Self> {
        // KiCad's SHAPE_ARC with coincident endpoints is a full turn. Its mid
        // point is opposite the start on the diameter, even for a one-node ring.
        let c = if a == b {
            P((a.0 + m.0) / 2.0, (a.1 + m.1) / 2.0)
        } else {
            // Work relative to the start to avoid subtracting large board coordinates.
            let (u, v) = (m.sub(a), b.sub(a));
            let d = 2.0 * (u.0 * v.1 - u.1 * v.0);
            if d.abs() < 1e-9 {
                return None;
            }
            let s = |p: P| p.0 * p.0 + p.1 * p.1;
            P(
                a.0 + (s(u) * v.1 - s(v) * u.1) / d,
                a.1 + (s(v) * u.0 - s(u) * v.0) / d,
            )
        };
        let r = c.dist(a);
        let angle = |p: P| (p.1 - c.1).atan2(p.0 - c.0);
        let a0 = angle(a);
        let sweep = if a == b {
            TAU
        } else {
            let turn = (angle(b) - a0).rem_euclid(TAU);
            if (angle(m) - a0).rem_euclid(TAU) < turn {
                turn
            } else {
                turn - TAU
            }
        };

        Some(Self { a, b, c, r, sweep })
    }

    pub(super) fn moved(self, transform: impl Fn(P) -> P) -> Self {
        Self {
            a: transform(self.a),
            b: transform(self.b),
            c: transform(self.c),
            ..self
        }
    }

    pub(super) fn points(self, steps: impl FnOnce(f64, f64) -> usize) -> Vec<P> {
        let Self { a, b, c, r, sweep } = self;
        let a0 = (a.1 - c.1).atan2(a.0 - c.0);
        let n = steps(r, sweep.abs());
        let mut points = Vec::with_capacity(n + 1);
        points.push(a);
        for i in 1..n {
            let t = a0 + sweep * i as f64 / n as f64;
            points.push(P(c.0 + r * t.cos(), c.1 + r * t.sin()));
        }
        points.push(b);
        points
    }

    pub(super) fn nearest(self, p: P) -> P {
        let d = p.sub(self.c);
        let len = d.len();
        if len > 0. {
            let q = P(self.c.0 + d.0 * self.r / len, self.c.1 + d.1 * self.r / len);
            if self.on_sweep(q) {
                return q;
            }
        }
        if p.dist(self.a) <= p.dist(self.b) {
            self.a
        } else {
            self.b
        }
    }

    pub(super) fn bounds(self, half_width: f64) -> (f64, f64, f64, f64) {
        let Self { a, b, c, r, .. } = self;
        let (mut x0, mut y0, mut x1, mut y1) =
            (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
        for p in [
            P(c.0 + r, c.1),
            P(c.0 - r, c.1),
            P(c.0, c.1 + r),
            P(c.0, c.1 - r),
        ] {
            if self.on_sweep(p) {
                x0 = x0.min(p.0);
                x1 = x1.max(p.0);
                y0 = y0.min(p.1);
                y1 = y1.max(p.1);
            }
        }
        (
            x0 - half_width,
            y0 - half_width,
            x1 + half_width,
            y1 + half_width,
        )
    }

    // Once endpoints are ruled out, a minimum between two arcs is either
    // an intersection or lies along the line joining their centers.
    fn touches_arc(self, other: Self, width: f64) -> bool {
        let limit = width + EPS;
        if [other.a, other.b]
            .iter()
            .any(|&p| self.nearest(p).dist(p) <= limit)
        {
            return true;
        }
        let v = other.c.sub(self.c);
        let d = v.len();
        if d == 0. {
            return false;
        }
        let u = P(v.0 / d, v.1 / d);
        let point = |x: f64, y: f64| P(self.c.0 + x * u.0 - y * u.1, self.c.1 + x * u.1 + y * u.0);
        for x in [-self.r, self.r] {
            let p = point(x, 0.);
            if self.on_sweep(p) && p.dist(other.nearest(p)) <= limit {
                return true;
            }
        }
        if d > self.r + other.r || d < (self.r - other.r).abs() {
            return false;
        }
        let x = ((self.r - other.r) * (self.r + other.r) + d * d) / (2. * d);
        let y = ((self.r - x) * (self.r + x)).max(0.).sqrt();
        [point(x, y), point(x, -y)]
            .iter()
            .any(|&p| self.on_sweep(p) && other.on_sweep(p))
    }

    // Ray parity as for straight edges. Split at the two possible extrema
    // so each piece crosses a given horizontal line at most once.
    pub(super) fn crosses(self, p: P) -> bool {
        let Self { a, b, c, r, sweep } = self;
        if a == b {
            return p.dist(c) < r;
        }
        let dy = p.1 - c.1;
        if dy.abs() > r {
            return false;
        }
        let dx = ((r - dy) * (r + dy)).sqrt();
        let crosses = |y: f64, z: f64| {
            let right = (z > y) == (sweep > 0.);
            (y > p.1) != (z > p.1) && p.0 < if right { c.0 + dx } else { c.0 - dx }
        };
        let start = (a.1 - c.1).atan2(a.0 - c.0);
        let turn = |angle: f64| ((angle - start) * sweep.signum()).rem_euclid(TAU);
        let mut extrema = [(turn(FRAC_PI_2), c.1 + r), (turn(-FRAC_PI_2), c.1 - r)];
        if extrema[0].0 > extrema[1].0 {
            extrema.swap(0, 1)
        }
        let mut last = a.1;
        let mut odd = false;
        for (angle, y) in extrema {
            if angle > 0. && angle < sweep.abs() {
                odd ^= crosses(last, y);
                last = y;
            }
        }
        odd ^ crosses(last, b.1)
    }

    // The chord splits the circle into the two possible sweeps.
    fn on_sweep(self, v: P) -> bool {
        let chord = self.b.sub(self.a);
        let d = v.sub(self.a);
        (chord.0 * d.1 - chord.1 * d.0) * self.sweep.signum() <= EPS * chord.len()
    }

    // Once the arc endpoints are ruled out, the nearest point of the
    // arc to a disk center must lie on the radial line through the center.
    fn disk(self, center: P, radius: f64) -> bool {
        let v = center.sub(self.c);
        let d = v.len();
        if (d - self.r).abs() > radius + EPS {
            return false;
        }
        if d == 0. {
            return true;
        }
        self.on_sweep(P(self.c.0 + v.0 * self.r / d, self.c.1 + v.1 * self.r / d))
    }

    // A rounded stroke consists of its end disks and the strip between
    // them. Check the two long edges against the circle.
    fn stroke(self, a: P, b: P, radius: f64) -> bool {
        if self.disk(a, radius) || self.disk(b, radius) {
            return true;
        }
        let d = b.sub(a);
        let len = d.len();
        if len == 0. {
            return false;
        }
        let u = P(d.0 / len, d.1 / len);
        let rel = self.c.sub(a);
        let x = rel.0 * u.0 + rel.1 * u.1;
        let y = rel.1 * u.0 - rel.0 * u.1;
        for offset in [radius, -radius] {
            let h = offset - y;
            if h.abs() > self.r + EPS {
                continue;
            }
            let dx = ((self.r - h) * (self.r + h)).max(0.).sqrt();
            for t in [x - dx, x + dx] {
                if t >= -EPS
                    && t <= len + EPS
                    && self.on_sweep(P(
                        a.0 + t * u.0 - offset * u.1,
                        a.1 + t * u.1 + offset * u.0,
                    ))
                {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn touches(self, shape: &Shape) -> bool {
        if shape.dist(self.a) <= EPS || shape.dist(self.b) <= EPS {
            return true;
        }
        let edges = |v: &[P], radius: f64| {
            v.iter()
                .zip(v.iter().cycle().skip(1))
                .any(|(&a, &b)| self.stroke(a, b, radius))
        };
        match shape {
            Shape::Circle(c, r) => self.disk(*c, *r),
            Shape::Capsule(a, b, r) => self.stroke(*a, *b, *r),
            Shape::Arc(arc, r) => self.touches_arc(*arc, *r),
            Shape::Rect(c, w, h, angle, r) => {
                // The rounded rectangle is its inset core expanded by r.
                let core = Shape::Rect(*c, w - r, h - r, *angle, 0.);
                edges(&core.corners(), *r)
            }
            Shape::Poly(v) | Shape::PadPoly(_, v) => edges(v, 0.),
            Shape::PadStack(_) => shape
                .pieces(u64::MAX)
                .any(|(_, s, copper)| copper && self.touches(s)),
            Shape::Zone(zone) => zone.rings.iter().any(|ring| edges(ring, 0.)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curved_tracks_touch_curved_pours_only_on_their_sweep() {
        let upper = Arc::new(P(-2., 0.), P(0., 2.), P(2., 0.)).unwrap();
        let lower = Arc::new(P(-2., 0.), P(0., -2.), P(2., 0.)).unwrap();
        for (y, hit) in [(3., true), (4.1, true), (4.100001, false)] {
            let edge = Arc::new(P(-2., y), P(0., y - 2.), P(2., y)).unwrap();
            assert_eq!(edge.touches(&Shape::Arc(upper, 0.1)), hit);
            assert!(!edge.touches(&Shape::Arc(lower, 0.1)));
        }
        let circle = Arc::new(P(1., 0.), P(-1., 0.), P(1., 0.)).unwrap();
        assert!(!circle.touches(&Shape::Arc(upper, 0.99)));
        assert!(circle.touches(&Shape::Arc(upper, 1.)));
    }

    #[test]
    fn complementary_arcs_have_the_ray_parity_of_a_circle() {
        // Two arcs with shared endpoints. The longer sweep crosses both
        // extrema, and only the shorter sweep can touch the right-hand pad.
        for (a, b) in [(P(3., 4.), P(3., -4.)), (P(3., -4.), P(3., 4.))] {
            let long = Arc::new(a, P(-5., 0.), b).unwrap();
            let short = Arc::new(a, P(5., 0.), b).unwrap();
            for y in [-5., -4., -3., 0., 3., 4., 5.] {
                for x in [-6., -4.5, -2., 0., 2., 4.5, 6.] {
                    let p = P(x, y);
                    assert_eq!(long.crosses(p) ^ short.crosses(p), p.len() < 5., "{p:?}");
                }
            }
            let pad = Shape::Circle(P(5.1, 0.), 0.1);
            assert!(short.touches(&pad));
            assert!(!long.touches(&pad));
        }
    }
}
