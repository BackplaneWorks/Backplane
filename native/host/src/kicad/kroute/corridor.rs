//! Straight cut through the router model. Measure the opening containing the
//! midpoint. This uses the board constraints and resolved net classes, like check.
use super::*;
use serde_json::json;

struct Cut {
    a: P,
    u: P,
    len: f64,
}
impl Cut {
    // Coordinates along and normal to the cut.
    fn local(&self, p: P) -> P {
        let d = p.sub(self.a);
        P(
            d.0 * self.u.0 + d.1 * self.u.1,
            d.1 * self.u.0 - d.0 * self.u.1,
        )
    }
    fn ranges(&self, shape: &Shape, mut add: impl FnMut(f64, f64)) {
        self.shape_ranges(shape, &mut add)
    }
    fn shape_ranges(&self, shape: &Shape, mut add: &mut dyn FnMut(f64, f64)) {
        let disk = |p: P, r: f64, add: &mut dyn FnMut(f64, f64)| {
            let P(x, y) = self.local(p);
            if y.abs() <= r {
                let h = (r * r - y * y).max(0.).sqrt();
                add(x - h, x + h);
            }
        };
        let polygon = |outer: &[P], holes: &[Vec<P>], add: &mut dyn FnMut(f64, f64)| {
            let mut crosses = vec![];
            for pts in std::iter::once(outer).chain(holes.iter().map(Vec::as_slice)) {
                for i in 0..pts.len() {
                    let P(x, y) = self.local(pts[i]);
                    let P(a, b) = self.local(pts[(i + 1) % pts.len()]);
                    if y == 0. {
                        add(x, x);
                        if b == 0. {
                            add(x.min(a), x.max(a))
                        }
                    }
                    if (y > 0.) != (b > 0.) {
                        crosses.push(x - y * (a - x) / (b - y))
                    }
                }
            }
            crosses.sort_by(f64::total_cmp);
            for pair in crosses.chunks_exact(2) {
                add(pair[0], pair[1])
            }
        };
        match shape {
            Shape::PadStack(_) => {
                for (_, s, _) in shape.pieces(u64::MAX) {
                    self.shape_ranges(s, add);
                }
            }
            Shape::Circle(c, r) => disk(*c, *r, &mut add),
            Shape::Poly(pts) | Shape::PadPoly(_, pts) => polygon(pts, &[], &mut add),
            Shape::Zone(zone) => polygon(&zone.rings[0], &zone.rings[1..], &mut add),
            Shape::Arc(arc, r) => {
                // The cut can enter or leave the stroke only on an end cap
                // or on one of the two concentric offset circles.
                let arc = arc.moved(|p| self.local(p));
                let mut xs = vec![];
                for (P(x, y), radius) in [
                    (arc.a, *r),
                    (arc.b, *r),
                    (arc.c, arc.r + r),
                    (arc.c, arc.r - r),
                ] {
                    if y.abs() <= radius {
                        let dx = ((radius - y) * (radius + y)).sqrt();
                        xs.extend([x - dx, x + dx]);
                    }
                }
                xs.sort_by(f64::total_cmp);
                let hit = |x| {
                    let p = P(x, 0.);
                    p.dist(arc.nearest(p)) <= r + 1e-9
                };
                for &x in &xs {
                    if hit(x) {
                        add(x, x)
                    }
                }
                for w in xs.windows(2) {
                    if hit((w[0] + w[1]) / 2.) {
                        add(w[0], w[1])
                    }
                }
            }
            Shape::Capsule(a, b, r) => {
                disk(*a, *r, &mut add);
                disk(*b, *r, &mut add);
                let d = b.sub(*a);
                if d.len() > 0. {
                    let n = P(-d.1 * r / d.len(), d.0 * r / d.len());
                    let other = P(-n.0, -n.1);
                    polygon(
                        &[a.sub(n), b.sub(n), b.sub(other), a.sub(other)],
                        &[],
                        &mut add,
                    )
                }
            }
            Shape::Rect(c, w, h, deg, r) => {
                let (s, co) = deg.to_radians().sin_cos();
                let corners = |x: f64, y: f64| {
                    [(-x, -y), (x, -y), (x, y), (-x, y)]
                        .map(|(x, y)| P(c.0 + x * co + y * s, c.1 - x * s + y * co))
                };
                polygon(&corners(*w, h - r), &[], &mut add);
                if *r > 0. {
                    polygon(&corners(w - r, *h), &[], &mut add);
                    for p in corners(w - r, h - r) {
                        disk(p, *r, &mut add)
                    }
                }
            }
        }
    }
}

/// Does this finite segment touch the copper? Reuse the corridor's shape
/// cross-sections so that even a thin overlap between sample points counts.
pub(super) fn intersects_segment(shape: &Shape, a: P, b: P) -> bool {
    if let Shape::Arc(arc, r) = shape {
        return arc.touches(&Shape::Capsule(a, b, *r));
    }
    let d = b.sub(a);
    let len = d.len();
    if len == 0. {
        return shape.dist(a) == 0.;
    }
    let cut = Cut {
        a,
        u: P(d.0 / len, d.1 / len),
        len,
    };
    let mut hit = false;
    cut.ranges(shape, |lo, hi| hit |= hi >= 0. && lo <= len);
    hit
}

fn point(v: &Value) -> Result<P, String> {
    match (v[0].as_f64(), v[1].as_f64()) {
        (Some(x), Some(y)) if v.as_array().is_some_and(|a| a.len() == 2) => Ok(P(x, y)),
        _ => Err("corridor needs from and to as [x,y] in mm".into()),
    }
}
pub fn measure(b: &Board, classes: &Value, c: &Value) -> Result<Value, String> {
    let a = point(&c["from"])?;
    let d = point(&c["to"])?.sub(a);
    let len = d.len();
    if !len.is_finite() || len < 1e-6 {
        return Err("corridor needs a nonzero cross-section".into());
    }
    let cut = Cut {
        a,
        u: P(d.0 / len, d.1 / len),
        len,
    };
    let layer = b
        .layer(c["layer"].as_str().unwrap_or(""))
        .ok_or("corridor needs an enabled copper layer")?;
    let names = match c.get("nets") {
        Some(Value::Array(v)) if (1..=2).contains(&v.len()) => v.as_slice(),
        None => std::slice::from_ref(&c["net"]),
        _ => return Err("corridor takes net or nets:[positive,negative]".into()),
    };
    let mut nets = vec![];
    for name in names {
        let n = name
            .as_str()
            .filter(|n| !n.is_empty())
            .ok_or("corridor needs net names")?;
        if classes.get(n).is_none() {
            return Err(format!("unknown corridor net {n}"));
        }
        nets.push(n);
    }
    let rule = |key: &str, field: &str| -> Result<f64, String> {
        let value = match c.get(key) {
            Some(x) => x.as_f64().unwrap_or(-1.),
            None => nets
                .iter()
                .map(|n| mm(&classes[*n]["board"][field]["value_nm"]))
                .fold(0., f64::max),
        };
        if value <= 0. {
            return Err(format!("give a positive corridor {key} in mm"));
        }
        Ok(value)
    };
    let width = rule("width", "diff_pair_track_width")?;
    let gap = rule("gap", "diff_pair_gap")?;
    let own = nets.iter().map(|n| b.net_clearance(n)).fold(0., f64::max);
    let mid = cut.len / 2.;
    let mut left = (0., None);
    let mut right = (cut.len, None);
    for (i, it) in b.items.iter().enumerate() {
        if it.layers & (1 << layer) == 0
            || it.kind == Kind::KeepVias
            || nets.contains(&it.net.as_str())
        {
            continue;
        }
        for (_, piece, _) in it.shape.pieces(1 << layer) {
            cut.ranges(piece, |lo, hi| {
                if hi < 0. || lo > cut.len {
                    return;
                }
                if lo <= mid && hi.min(mid) >= left.0 {
                    left = (hi.min(mid), Some(i))
                }
                if hi >= mid && lo.max(mid) <= right.0 {
                    right = (lo.max(mid), Some(i))
                }
            });
        }
    }
    let flank = |id: Option<usize>| id.map(|i| diagnostics::obstacle(b, i, layer));
    let clear = |id: Option<usize>| id.map_or(own, |i| b.clr(own, &b.items[i]));
    let outer = [clear(left.1), clear(right.1)];
    let available = right.0 - left.0;
    let required = width * 2. + gap + outer[0] + outer[1];
    let nm = |v: f64| (v * 1e6).round() / 1e6;
    Ok(
        json!({"layer":b.layers[layer],"nets":nets,"width_mm":width,"gap_mm":gap,
        "outer_clearances_mm":outer,"available_mm":nm(available),"required_mm":nm(required),
        "deficit_mm":nm((required-available).max(0.)),"flanks":[flank(left.1),flank(right.1)],
        "basis":"midpoint opening in router geometry, board constraints and net classes; custom rules and route feasibility not checked"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn via_row_clearance_and_ripup_identity() {
        let via = |id: &str, x: &str| {
            json!({"id":{"value":id},"position":{"x_nm":x},"net":{"name":"V"},
            "pad_stack":{"copper_layers":[{"size":{"x_nm":"400000","y_nm":"400000"}}]}})
        };
        let classes = json!({"D":{"board":{"diff_pair_track_width":{"value_nm":"100000"},"diff_pair_gap":{"value_nm":"130000"}}},"V":{"board":{"clearance":{"value_nm":"100000"}}}});
        let mut b = Board::from_raw(
            &["BL_F_Cu".into()],
            &[],
            &[],
            &[],
            &[via("first", "-375000"), via("second", "375000")],
            &[],
            &[],
            &Value::Null,
            &classes,
        );
        let op = json!({"from":[-1,0],"to":[1,0],"layer":"F.Cu","net":"D"});
        let r = measure(&b, &classes, &op).unwrap();
        assert_eq!(r["deficit_mm"], 0.18, "{r}");
        assert_eq!(r["available_mm"], 0.35);
        assert_eq!(r["required_mm"], 0.53);
        assert_eq!(r["flanks"][0]["id"], "first");
        b.stage_ripup(&["first"].into_iter().collect());
        let r = measure(&b, &classes, &op).unwrap();
        assert!(r["flanks"][0].is_null());
        assert_eq!(r["flanks"][1]["id"], "second");
        assert_eq!(r["deficit_mm"], 0.);
    }
    #[test]
    fn cut_through_a_track_arc_excludes_its_chord() {
        let arc = curve::Arc::new(P(-2., 0.), P(0., 2.), P(2., 0.)).unwrap();
        let shape = Shape::Arc(arc, 0.1);
        let cut = Cut {
            a: P(0., -3.),
            u: P(0., 1.),
            len: 6.,
        };
        let mut spans = vec![];
        cut.ranges(&shape, |a, b| {
            if b > a {
                spans.push((a, b))
            }
        });
        assert_eq!(spans.len(), 1);
        assert!((spans[0].0 - 4.9).abs() < 1e-9 && (spans[0].1 - 5.1).abs() < 1e-9);
        assert!(!intersects_segment(&shape, P(0., -1.), P(0., 1.)));
        assert!(intersects_segment(&shape, P(0., 1.), P(0., 3.)));
    }

    #[test]
    fn oblique_cut_through_rotated_pad_and_track() {
        let q = 0.5f64.sqrt();
        let cut = Cut {
            a: P(-2. * q, -2. * q),
            u: P(q, q),
            len: 4.,
        };
        for s in [
            Shape::Rect(P(0., 0.), 1., 0.3, -45., 0.1),
            Shape::Capsule(P(-q * 0.8, -q * 0.8), P(q * 0.8, q * 0.8), 0.2),
        ] {
            let mut hi = 0f64;
            cut.ranges(&s, |_, x| hi = hi.max(x));
            assert!((hi - 3.).abs() < 1e-9, "{hi}");
        }
    }
}
