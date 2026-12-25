//! The contact search as it was before the ordered walk: every x edge times
//! every y edge, sorted, tested in order. Kept as the oracle for `legalize`.
use super::*;

pub(super) fn legalize(
    b: &Board,
    x: &mut [Pose],
    order: &[usize],
    q: &Quality,
) -> Result<(), usize> {
    let mut waiting = vec![false; x.len()];
    for &i in order {
        waiting[i] = true
    }
    let mut placed: Vec<Placed> = (0..x.len())
        .filter(|&j| !waiting[j])
        .map(|j| Placed {
            part: j,
            hull: hull(b, j, x[j]),
            plain: b.parts[j].keepouts.is_empty(),
        })
        .collect();
    let mut done: Vec<bool> = waiting.iter().map(|w| !w).collect();
    let mut sites = vec![];
    let mut near = vec![];
    for &i in order {
        let c = Ctx {
            placed: &placed,
            done: &done,
        };
        let u = site(b, x, i, q, &c, &mut sites, &mut near).ok_or(i)?;
        x[i] = u;
        done[i] = true;
        placed.push(Placed {
            part: i,
            hull: hull(b, i, u),
            plain: b.parts[i].keepouts.is_empty(),
        });
    }
    Ok(())
}

fn site(
    b: &Board,
    x: &mut [Pose],
    i: usize,
    q: &Quality,
    ctx: &Ctx,
    sites: &mut Vec<(f64, Pose)>,
    near: &mut Vec<usize>,
) -> Option<Pose> {
    let placed = ctx.placed;
    let old = x[i];
    let turns: Vec<Pose> = (0..4)
        .map(|t| Pose {
            q: (old.q + t) % 4,
            ..old
        })
        .filter(|u| b.q_allowed_for_flip(i, u.q, u.flip))
        .collect();
    let all: Vec<usize> = (0..placed.len()).collect();
    if b.position_locked(i) {
        let mut best: Option<(f64, Pose)> = None;
        for u in turns {
            if free(b, x, i, u, &all, ctx) {
                let f = cost(b, x, i, u, q, 0.);
                if best.map_or(true, |t| f < t.0) {
                    best = Some((f, u))
                }
            }
        }
        return best.map(|t| t.1);
    }
    let c = b.clearance + EPS;
    let bounds = b.outline.bounds;
    let edge = c + b.outline.arc_margin + 2. * EPS;
    let span = bounds.size().0.max(bounds.size().1);
    let reach = hull(
        b,
        i,
        Pose {
            xy: P::default(),
            ..old
        },
    );
    let reach = reach.0.sq().max(reach.1.sq()).sqrt();
    let mut radius = reach.max(0.75);
    let mut tried = 0.;
    loop {
        // Neighbours and keepouts whose edges can bound a site within `radius`.
        let window = Rect(old.xy, old.xy).grow(radius + reach + c);
        near.clear();
        near.extend((0..placed.len()).filter(|&k| window.hits(placed[k].hull)));
        sites.clear();
        for &u in &turns {
            let r = b.parts[i].rect.placed(Pose {
                xy: P::default(),
                ..u
            });
            let mask = b.mask_at(i, u);
            let (mut xs, mut ys) = (vec![old.xy.0], vec![old.xy.1]);
            let mut wall = |o: Rect, gap: f64| {
                xs.extend([o.0 .0 - gap - r.1 .0, o.1 .0 + gap - r.0 .0]);
                ys.extend([o.0 .1 - gap - r.1 .1, o.1 .1 + gap - r.0 .1]);
                // Shared centre lines keep unequal neighbours in one row.
                let m = o.center() - r.center();
                xs.push(m.0);
                ys.push(m.1);
            };
            for &k in near.iter() {
                let o = &placed[k];
                if b.mask_at(o.part, x[o.part]) & mask != 0 || !o.plain {
                    wall(b.parts[o.part].rect.placed(x[o.part]), c);
                    if !o.plain {
                        wall(o.hull, c)
                    }
                }
            }
            for k in &b.obstacles {
                if k.mask & mask != 0 && window.hits(k.r) {
                    wall(k.r, c)
                }
            }
            // The outline's bounding box, facing inward.
            xs.extend([bounds.0 .0 + edge - r.0 .0, bounds.1 .0 - edge - r.1 .0]);
            ys.extend([bounds.0 .1 + edge - r.0 .1, bounds.1 .1 - edge - r.1 .1]);
            if let Some(g) = b.grid {
                let snap = |v: f64| (v / g).round() * g;
                xs.push(snap(old.xy.0));
                ys.push(snap(old.xy.1));
            }
            xs.retain(|v| (v - old.xy.0).abs() <= radius);
            ys.retain(|v| (v - old.xy.1).abs() <= radius);
            for &px in &xs {
                for &py in &ys {
                    let d = P(px, py).dist(old.xy);
                    if d <= radius && d >= tried {
                        sites.push((d, Pose { xy: P(px, py), ..u }))
                    }
                }
            }
        }
        sites.sort_by(|u, v| {
            u.0.total_cmp(&v.0)
                .then(u.1.q.cmp(&v.1.q))
                .then(u.1.xy.0.total_cmp(&v.1.xy.0))
                .then(u.1.xy.1.total_cmp(&v.1.xy.1))
        });
        let mut best: Option<(f64, Pose)> = None;
        let mut limit = f64::INFINITY;
        for k in 0..sites.len() {
            let (d, u) = sites[k];
            if d > limit {
                break;
            }
            if k > 0 && sites[k - 1].1 == u || !free(b, x, i, u, near, ctx) {
                continue;
            }
            if limit.is_infinite() {
                limit = d + SLACK
            }
            let f = cost(b, x, i, u, q, d);
            if best.map_or(true, |t| f < t.0) {
                best = Some((f, u))
            }
        }
        if let Some((_, u)) = best {
            return Some(u);
        }
        if radius > span {
            break;
        }
        tried = radius;
        radius *= 2.;
    }
    scan(b, x, i, &turns, q, &all, ctx)
}
