//! Legalization by contact. The nearest free site for a box among boxes puts
//! one of its edges against a neighbour, the outline or a keepout, so those
//! abutting positions are the candidates, nearest first. Parts end up flush at
//! exactly the clearance, which is also what makes rows. A grid scan remains
//! as the fallback for shapes the candidates cannot describe.
use super::*;
use quality::Quality;
use std::{cmp::Ordering, collections::BinaryHeap, ops::Range};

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
    let mut walk = Walk::default();
    let mut near = vec![];
    for &i in order {
        let c = Ctx {
            placed: &placed,
            done: &done,
        };
        let u = site(b, x, i, q, &c, &mut walk, &mut near).ok_or(i)?;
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
    #[cfg(test)]
    tests::TESTED.with(|n| n.set(n.get() + 1));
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

/// A candidate site, or a whole column of them that is not opened yet. Nearest
/// first, then by quarter turn, x and y. A column sorts by the least distance
/// its sites can have, and before a site at that distance.
struct Site {
    d: f64,
    u: Pose,
    column: Option<(usize, usize)>,
}
impl Ord for Site {
    // Reversed: `BinaryHeap` pops the greatest.
    fn cmp(&self, o: &Self) -> Ordering {
        o.d.total_cmp(&self.d)
            .then(self.column.is_some().cmp(&o.column.is_some()))
            .then(o.u.q.cmp(&self.u.q))
            .then(o.u.xy.0.total_cmp(&self.u.xy.0))
            .then(o.u.xy.1.total_cmp(&self.u.xy.1))
    }
}
impl PartialOrd for Site {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl PartialEq for Site {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o).is_eq()
    }
}
impl Eq for Site {}

/// The grid of candidate sites for one quarter turn, and the parts of it that
/// a neighbour's box covers.
struct Grid {
    u: Pose,
    xs: Vec<f64>,
    ys: Vec<f64>,
    covers: Vec<(Range<usize>, Range<usize>)>,
}
impl Grid {
    /// Cover the sites where the box `r` (as placed at the origin's pose `u`,
    /// grown by `clearance`) hits `o`. `Rect::hits` tests each axis on its own
    /// and each test is monotonic in the part's position, so the sites it
    /// refuses are exactly one range of `xs` by one range of `ys`.
    fn cover(&mut self, r: Rect, clearance: f64, o: Rect) {
        let u = self.u;
        let depth = |xy: P| {
            let r = r.placed(Pose { xy, ..u }).grow(clearance);
            (r.1 - o.0, o.1 - r.0)
        };
        let range = |v: &[f64], depth: &dyn Fn(f64) -> (f64, f64)| {
            v.partition_point(|&t| depth(t).0 <= 1e-8)..v.partition_point(|&t| depth(t).1 > 1e-8)
        };
        let x = range(&self.xs, &|t| {
            let (a, b) = depth(P(t, 0.));
            (a.0, b.0)
        });
        let y = range(&self.ys, &|t| {
            let (a, b) = depth(P(0., t));
            (a.1, b.1)
        });
        if !x.is_empty() && !y.is_empty() {
            self.covers.push((x, y))
        }
    }
}

/// Uncovered candidate sites in order of distance, made only as far out as
/// they are asked for.
#[derive(Default)]
struct Walk {
    grids: Vec<Grid>,
    heap: BinaryHeap<Site>,
}
impl Walk {
    fn clear(&mut self) {
        self.grids.clear();
        self.heap.clear();
    }
    fn add(&mut self, mut g: Grid, from: P) {
        g.covers.sort_unstable_by_key(|c| c.1.start);
        for (k, &px) in g.xs.iter().enumerate() {
            let xy = P(px, from.1);
            self.heap.push(Site {
                d: xy.dist(from),
                u: Pose { xy, ..g.u },
                column: Some((self.grids.len(), k)),
            })
        }
        self.grids.push(g)
    }
    /// The next site whose distance from `from` is in `tried..=radius`.
    fn next(&mut self, from: P, tried: f64, radius: f64) -> Option<(f64, Pose)> {
        loop {
            let s = self.heap.pop().filter(|s| s.d <= radius)?;
            let Some((grid, k)) = s.column else {
                return Some((s.d, s.u));
            };
            let g = &self.grids[grid];
            // The gaps between the covers of this column, which start in order.
            let end = g.ys.len();
            let covers = g.covers.iter().filter(|c| c.0.contains(&k));
            let mut at = 0;
            for y in covers.map(|c| c.1.clone()).chain([end..end]) {
                for &py in g.ys.get(at..y.start).unwrap_or_default() {
                    let xy = P(g.xs[k], py);
                    let d = xy.dist(from);
                    if d <= radius && d >= tried {
                        self.heap.push(Site {
                            d,
                            u: Pose { xy, ..g.u },
                            column: None,
                        })
                    }
                }
                at = at.max(y.end)
            }
        }
    }
}

fn site(
    b: &Board,
    x: &mut [Pose],
    i: usize,
    q: &Quality,
    ctx: &Ctx,
    walk: &mut Walk,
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
        walk.clear();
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
            for v in [&mut xs, &mut ys] {
                v.sort_by(f64::total_cmp);
                v.dedup()
            }
            let mut g = Grid {
                u,
                xs,
                ys,
                covers: vec![],
            };
            let rect = b.parts[i].rect;
            for &k in near.iter() {
                let (o, v) = (&b.parts[placed[k].part], x[placed[k].part]);
                if b.mask_at(placed[k].part, v) & mask != 0 {
                    g.cover(rect, b.clearance, o.rect.placed(v))
                }
                for k in &o.keepouts {
                    if geometry::layers(k.mask, v.flip) & mask != 0 {
                        g.cover(rect, b.clearance, k.r.placed(v))
                    }
                }
            }
            for k in &b.obstacles {
                if k.mask & mask != 0 && window.hits(k.r) {
                    g.cover(rect, b.clearance, k.r)
                }
            }
            walk.add(g, old.xy);
        }
        let mut best: Option<(f64, Pose)> = None;
        let mut limit = f64::INFINITY;
        while let Some((d, u)) = walk.next(old.xy, tried, radius.min(limit)) {
            if !free(b, x, i, u, near, ctx) {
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
#[path = "legalize_reference.rs"]
mod reference;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::tests::{board, Rng};
    use serde_json::json;

    thread_local! {
        /// Sites given to `free`: the unit of work of the contact search.
        pub(super) static TESTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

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
    /// A board to compare the searches on: `n` parts of mixed sizes on a
    /// `side` mm board, with everything that can refuse a site.
    fn varied(rng: &mut Rng, n: usize, side: f64) -> Board {
        let pick = |rng: &mut Rng, p: f64| rng.draw() < p;
        let mut s = if pick(rng, 0.2) {
            let r = side / 2.;
            format!("(kicad_pcb (gr_circle (center {r} {r})(end {side} {r})(layer \"Edge.Cuts\"))\n")
        } else {
            format!("(kicad_pcb (gr_rect (start 0 0)(end {side} {side})(layer \"Edge.Cuts\"))\n")
        };
        let (back, holes, rules) = (pick(rng, 0.5), pick(rng, 0.4), pick(rng, 0.4));
        let clearance = [0., 0.05, 0.15, 0.2][(rng.draw() * 4.) as usize];
        let mut spec = json!({"clearance": clearance,
            "allow_flip": pick(rng, 0.5), "fixed": [], "keepouts": [], "side_keepouts": [], "hard_near": [],
            "lock_orientation": [], "lock_position": [], "allowed_area": {}});
        let add = |spec: &mut serde_json::Value, key: &str, v: serde_json::Value| {
            spec[key].as_array_mut().unwrap().push(v)
        };
        // Half the boards sit on a coarse grid, which makes many exact ties.
        let coarse = pick(rng, 0.5);
        for k in 0..n {
            let (mut w, mut h) = (0.4 + 1.2 * rng.draw(), 0.3 + 0.6 * rng.draw());
            if pick(rng, 0.05) {
                (w, h) = (w * 2., h * 3.)
            }
            let (mut x, mut y) = (side * rng.draw(), side * rng.draw());
            if coarse {
                [w, h, x, y] = [w, h, x, y].map(|v| (v * 2.).round().max(1.) / 2.)
            }
            // Off-centre bodies: an edge is not symmetric about the origin.
            let off = if pick(rng, 0.3) { 0.35 * w } else { 0. };
            let angle = [0., 0., 0., 90., 180., 270., 45., 17.][(rng.draw() * 8.) as usize];
            let side = if back && pick(rng, 0.4) { "B" } else { "F" };
            let pad = if holes && pick(rng, 0.3) {
                "thru_hole"
            } else {
                "smd"
            };
            s += &format!(
                "(footprint \"p\" (layer \"{side}.Cu\")(at {x} {y} {angle})(property \"Reference\" \"P{k}\")\n (fp_rect (start {} {})(end {} {})(layer \"{side}.CrtYd\"))\n (pad \"1\" {pad} rect (at 0 0)(size 0.2 0.2)(net \"N{}\")))\n",
                off - w, -h, off + w, h, k / 3
            );
            let name = format!("P{k}");
            if pick(rng, 0.1) {
                add(&mut spec, "fixed", name.clone().into())
            } else if rules && pick(rng, 0.05) {
                add(&mut spec, "lock_position", name.clone().into())
            } else if pick(rng, 0.1) {
                add(&mut spec, "lock_orientation", name.clone().into())
            } else if rules && pick(rng, 0.05) {
                spec["allowed_area"][&name] = json!([[0, 0], [side_of(n), 1], [2, side_of(n)]])
            }
            if rules && k % 3 == 1 && pick(rng, 0.1) {
                let near = json!([format!("{name}.1"), format!("P{}.1", k - 1), 4.]);
                add(&mut spec, "hard_near", near)
            }
        }
        s += ")";
        for _ in 0..(rng.draw() * 4.) as usize {
            let (x, y) = (side * rng.draw(), side * rng.draw());
            let r = json!([[x, y], [x + 1. + 3. * rng.draw(), y + 1. + 3. * rng.draw()]]);
            if pick(rng, 0.5) {
                add(&mut spec, "keepouts", r)
            } else {
                add(&mut spec, "side_keepouts", json!({"rect": r, "side": "B"}))
            }
        }
        if pick(rng, 0.3) {
            spec["grid"] = 0.25.into()
        }
        read(s.as_bytes(), serde_json::from_value(spec).unwrap()).unwrap()
    }
    /// A length that makes a triangular allowed area large enough for some
    /// parts and too small for others.
    fn side_of(n: usize) -> f64 {
        6. + n as f64 / 4.
    }
    type Run = fn(&Board, &mut [Pose], &[usize], &Quality) -> Result<(), usize>;
    fn tested(
        run: Run,
        b: &Board,
        x: &[Pose],
        order: &[usize],
    ) -> (Result<(), usize>, Vec<[u64; 4]>, usize) {
        let mut x = x.to_vec();
        TESTED.with(|n| n.set(0));
        let r = run(b, &mut x, order, b.quality());
        let bits = |u: &Pose| [u.xy.0.to_bits(), u.xy.1.to_bits(), u.q as u64, u.flip as u64];
        (r, x.iter().map(bits).collect(), TESTED.with(|n| n.get()))
    }
    #[test]
    fn every_site_is_the_one_the_full_search_takes() {
        let mut rng = Rng(0x2545f4914f6cdd1d);
        let (mut ok, mut stuck) = (0, 0);
        for case in 0..CASES {
            let n = 3 + (rng.draw() * 40.) as usize;
            // From roomy boards to ones the parts cannot all fit on.
            let side = (n as f64).sqrt() * (1.2 + 4. * rng.draw());
            let b = varied(&mut rng, n, side.max(4.));
            let mut x = b.original();
            let pile = rng.draw() < 0.3;
            for i in 0..n {
                if b.position_locked(i) {
                    continue;
                }
                x[i].q = (rng.draw() * 4.) as u8;
                x[i].flip = b.allowed_sides[i] == 3 && rng.draw() < 0.5;
                if pile {
                    x[i].xy = P(side / 2., side / 2.) + P(rng.draw(), rng.draw()) * 0.5
                }
            }
            let mut order: Vec<_> = (0..n).filter(|&i| !b.parts[i].fixed).collect();
            let turn = (rng.draw() * order.len() as f64) as usize;
            order.rotate_left(turn);
            let old = tested(reference::legalize, &b, &x, &order);
            let new = tested(legalize, &b, &x, &order);
            assert_eq!((old.0, &old.1), (new.0, &new.1), "case {case}");
            assert!(new.2 <= old.2, "case {case}: {} > {}", new.2, old.2);
            if old.0.is_ok() {
                ok += 1
            } else {
                stuck += 1
            }
        }
        // Both outcomes are common, or the comparison proves little.
        assert!(ok * 5 > CASES && stuck * 5 > CASES, "{ok} ok, {stuck} stuck");
    }
    const CASES: usize = 300;
    #[test]
    fn covered_sites_are_not_tested() {
        // 120 equal parts in one pile: nearly every contact site is covered.
        let mut s = String::from(
            "(kicad_pcb (gr_rect (start 0 0)(end 40 40)(layer \"Edge.Cuts\"))\n",
        );
        for k in 0..120 {
            let (x, y) = (20. + 0.01 * (k % 11) as f64, 20. + 0.013 * (k % 7) as f64);
            s += &format!("(footprint \"p\" (layer \"F.Cu\")(at {x} {y})(property \"Reference\" \"P{k}\")\n (pad \"1\" smd rect (at 0 0)(size 1.6 0.8)(net \"\")))\n");
        }
        s += ")";
        let spec = serde_json::from_value(json!({"clearance": 0.15})).unwrap();
        let b = read(s.as_bytes(), spec).unwrap();
        let order: Vec<_> = (0..120).collect();
        let old = tested(reference::legalize, &b, &b.original(), &order);
        let new = tested(legalize, &b, &b.original(), &order);
        assert_eq!((old.0, old.1), (new.0, new.1));
        assert!(new.2 * 20 < old.2, "{} of {} sites tested", new.2, old.2);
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
