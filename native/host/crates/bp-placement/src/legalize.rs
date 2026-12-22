//! Legalization by contact. The nearest free site for a box among boxes puts
//! one of its edges against a neighbour, the outline or a keepout, so those
//! abutting positions are the candidates, nearest first. Parts end up flush at
//! exactly the clearance, which is also what makes rows. A grid scan remains
//! as the fallback for shapes the candidates cannot describe.
use super::*;
use quality::Quality;

const EPS: f64 = 1e-6;
/// Candidates this much farther than the nearest free one still compete on cost.
const SLACK: f64 = 0.35;

struct Ctx<'a> {
    placed: &'a [Placed],
    /// Parts already at their final site, for hard proximity rules.
    done: &'a [bool],
}

struct Placed {
    part: usize,
    /// Box and footprint keepouts together.
    hull: Rect,
    plain: bool,
}

fn hull(b: &Board, i: usize, u: Pose) -> Rect {
    let p = &b.parts[i];
    p.keepouts
        .iter()
        .fold(p.rect.placed(u), |r, k| r.union(k.r.placed(u)))
}

/// Legal sites for the parts in `order`, taken in that order. Parts outside
/// `order` stay where they are and are obstacles from the start. On failure
/// returns the part that found no site, with earlier parts already placed.
pub(crate) fn legalize(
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

fn free(b: &Board, x: &[Pose], i: usize, u: Pose, near: &[usize], c: &Ctx) -> bool {
    let placed = c.placed;
    let mine = hull(b, i, u).grow(b.clearance);
    near.iter().all(|&k| {
        let o = &placed[k];
        !mine.hits(o.hull) || !b.conflict(i, u, o.part, x[o.part])
    }) && b.inside(i, u)
        && !b.blocked(i, u)
        && b.hard_site(i, u, x, Some(c.done))
}

fn cost(b: &Board, x: &mut [Pose], i: usize, u: Pose, q: &Quality, moved: f64) -> f64 {
    let p = &b.parts[i];
    let old = std::mem::replace(&mut x[i], u);
    let mut cost = moved * moved + q.local(b, i, x);
    for &k in &p.rules {
        cost += b.rules[k].cost(x)
    }
    for &k in &p.nets {
        let net = &b.nets[k];
        let s = Rect::bounds(net.pins.iter().map(|pin| pin.at(x)))
            .unwrap()
            .size();
        cost += (s.0 + s.1) * net.width * net.weight
    }
    x[i] = old;
    cost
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

// Square rings on a fixed pitch, for sites bounded by something other than a
// box edge: a slanted outline, a round cutout, a polygonal allowed area.
fn scan(
    b: &Board,
    x: &mut [Pose],
    i: usize,
    turns: &[Pose],
    q: &Quality,
    all: &[usize],
    ctx: &Ctx,
) -> Option<Pose> {
    let old = x[i];
    let pitch = b.grid.unwrap_or(0.2).max(0.05);
    let size = b.outline.bounds.size();
    let limit = (size.0.max(size.1) / pitch).ceil() as i32 + 1;
    for ring in 1..=limit {
        let mut best: Option<(f64, Pose)> = None;
        for index in 0..8 * ring {
            let d = P((index % (ring * 2) - ring) as f64, -ring as f64)
                .turn((index / (2 * ring)) as u8)
                * pitch;
            for &t in turns {
                let u = Pose {
                    xy: old.xy + d,
                    ..t
                };
                if free(b, x, i, u, all, ctx) {
                    let f = cost(b, x, i, u, q, d.sq().sqrt());
                    if best.map_or(true, |t| f < t.0) {
                        best = Some((f, u))
                    }
                }
            }
        }
        if best.is_some() {
            return best.map(|t| t.1);
        }
    }
    None
}

/// Straighten rows on a legal placement. Each part tries the poses that line
/// it up with a row mate and takes the cheapest legal one that lowers the
/// exact objective: wire, crossings, rules and quality. Deterministic, keeps
/// the placement legal and `idx` current. Returns the number of parts moved.
pub(crate) fn tidy(
    b: &Board,
    x: &mut [Pose],
    moves: &[usize],
    q: &Quality,
    idx: &mut score::Incremental<'_>,
) -> usize {
    let own = |x: &[Pose], i: usize| {
        let p = &b.parts[i];
        let c = p.rect.placed(x[i]).center();
        let mut cost = q.local(b, i, x);
        for &k in &p.rules {
            cost += b.rules[k].cost(x)
        }
        if let Some(a) = p.anchor {
            cost += c.dist(a) * 0.08
        }
        if let Some(z) = p.zone {
            cost += c.dist(z.nearest(c)) * 2.
        }
        cost
    };
    let mut tries = vec![];
    let mut moved = 0;
    for _ in 0..3 {
        let before = moved;
        for &i in moves {
            if b.position_locked(i) {
                continue;
            }
            q.lineups(b, i, x, &mut tries);
            if tries.is_empty() {
                continue;
            }
            let old = x[i];
            let base = own(x, i);
            let mut best = (-1e-9, old);
            for &u in &tries {
                if u.xy.dist(old.xy) < 1e-9 && u.q == old.q
                    || !b.inside(i, u)
                    || b.blocked(i, u)
                    || !b.hard_site(i, u, x, None)
                    || !idx.free(i, u, x, None)
                {
                    continue;
                }
                x[i] = u;
                let f = own(x, i) - base + idx.delta(i, x);
                x[i] = old;
                if f < best.0 {
                    best = (f, u)
                }
            }
            if best.1 != old {
                x[i] = best.1;
                idx.delta(i, x);
                idx.accept(i, x);
                moved += 1
            }
        }
        if moved == before {
            break;
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::tests::{board, Rng};
    use serde_json::json;

    fn conflicts(b: &Board, x: &[Pose]) -> usize {
        b.score(x)["movable_conflicts"].as_u64().unwrap() as usize
    }
    #[test]
    fn piles_become_legal_and_flush() {
        let b = board(json!({}));
        let q = b.quality();
        let mut x = b.original();
        for i in 0..6 {
            x[i].xy = P(9. + 0.1 * i as f64, 9.)
        }
        assert!(conflicts(&b, &x) > 0);
        let order: Vec<_> = (0..6).collect();
        let mut y = x.clone();
        legalize(&b, &mut y, &order, q).unwrap();
        assert_eq!(conflicts(&b, &y), 0);
        let mut z = x.clone();
        legalize(&b, &mut z, &order, q).unwrap();
        assert_eq!(y, z);
        // Nothing wandered: the pile resolves within a few body lengths.
        assert!((0..6).all(|i| y[i].xy.dist(x[i].xy) < 4.));
        // Contact sites leave exactly the clearance between some pair.
        let gap = |i: usize, j: usize| {
            let p = b.rect_at(i, y[i]).penetration(b.rect_at(j, y[j]));
            -p.0.min(p.1)
        };
        assert!((0..6).any(|i| (0..i).any(|j| (gap(i, j) - b.clearance).abs() < 1e-5)));
    }
    #[test]
    fn random_piles_always_legalize() {
        let b = board(json!({}));
        let q = b.quality();
        let order: Vec<_> = (0..6).collect();
        let mut rng = Rng(42);
        for _ in 0..40 {
            let mut x = b.original();
            for i in 0..6 {
                // On and around the fixed IC.
                x[i] = Pose {
                    xy: P(12. + 6. * rng.draw(), 12. + 6. * rng.draw()),
                    q: (rng.draw() * 4.) as u8,
                    ..x[i]
                }
            }
            legalize(&b, &mut x, &order, q).unwrap();
            assert_eq!(conflicts(&b, &x), 0);
        }
    }
    #[test]
    fn reports_the_part_without_a_site() {
        // A keepout over the whole board leaves no site for anything.
        let b = board(json!({"keepouts": [[[0, 0], [30, 30]]]}));
        let mut x = b.original();
        assert_eq!(legalize(&b, &mut x, &[3, 1], b.quality()), Err(3));
    }
    #[test]
    fn honours_locks_and_allowed_areas() {
        let b = board(json!({"constraints": {
            "C0": {"lock_orientation": true, "allowed_area": [2, 2, 8, 8]},
            "C1": {"lock_position": true}}}));
        let mut x = b.original();
        let pinned = x[1].xy;
        x[0].xy = P(15., 15.);
        x[2].xy = pinned;
        legalize(&b, &mut x, &[1, 0, 2], b.quality()).unwrap();
        assert_eq!(conflicts(&b, &x), 0);
        assert_eq!(x[1].xy, pinned);
        assert_eq!(x[0].q, 0);
        let r = b.rect_at(0, x[0]);
        assert!(r.0 .0 >= 2. && r.0 .1 >= 2. && r.1 .0 <= 8. && r.1 .1 <= 8.);
    }
    #[test]
    fn tidy_straightens_a_ragged_row_and_stays_legal() {
        let b = board(json!({}));
        let q = b.quality();
        let mut x = b.original();
        for i in 0..4 {
            x[i].xy = P(4. + 2.2 * i as f64, 4. + [0., 0.3, -0.25, 0.2][i])
        }
        assert_eq!(conflicts(&b, &x), 0);
        let before = q.total(&b, &x);
        let moves: Vec<_> = (0..6).collect();
        let mut idx = score::Incremental::new(&b, &x);
        assert!(tidy(&b, &mut x, &moves, q, &mut idx) > 0);
        assert_eq!(conflicts(&b, &x), 0);
        assert!(q.total(&b, &x) < before);
        let c = |i: usize| b.rect_at(i, x[i]).center();
        let rows = (1..4)
            .filter(|&i| (c(i).1 - c(i - 1).1).abs() < 1e-9)
            .count();
        assert!(rows >= 2, "{:?}", (0..4).map(c).collect::<Vec<_>>());
        assert_eq!(q.report(&b, &x)["row_aligned"].as_u64().unwrap() >= 3, true);
    }
}
