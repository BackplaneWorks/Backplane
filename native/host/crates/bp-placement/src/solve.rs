use super::*;
use rayon::prelude::*;
use score::Incremental;
use side::Sides;
use std::sync::atomic::{AtomicBool, Ordering};

// Deterministic xorshift64* PRNG: fixed stream + move budget, never a wall-clock deadline.
struct Rng(u64);
impl Rng {
    #[inline]
    fn new(seed: u64) -> Self {
        let s = mix64(seed);
        Self(if s == 0 { 0x9e3779b97f4a7c15 } else { s })
    }
    #[inline]
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545f4914f6cdd1d)
    }
    #[inline]
    fn draw(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
    #[inline]
    fn index(&mut self, len: usize) -> usize {
        ((self.next_u64() as u128 * len as u128) >> 64) as usize
    }
}

#[inline]
fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

#[inline]
fn start_seed(base: u64, start_id: usize) -> u64 {
    const DEFAULT_SEEDS: [u64; 4] = [0, 0x1234567, 0x9876543, 0xa17b89];
    if base == 0 && start_id < DEFAULT_SEEDS.len() {
        DEFAULT_SEEDS[start_id]
    } else {
        mix64(base ^ (start_id as u64).wrapping_mul(0x9e3779b97f4a7c15))
    }
}

#[inline]
fn snap_grid(p: P, g: f64) -> P {
    P((p.0 / g).round() * g, (p.1 / g).round() * g)
}

/// Exact pairwise overlap energy matching `Incremental::overlap` (side-aware).
#[inline]
fn pair_overlap(b: &Board, i: usize, u: Pose, j: usize, v: Pose) -> f64 {
    let r = b.rect_at(i, u).grow(b.clearance);
    let t = b.rect_at(j, v);
    let d = r.penetration(t);
    if b.mask_at(i, u) & b.mask_at(j, v) != 0 && d.0 > 0. && d.1 > 0. {
        0.1 + d.0.min(d.1) + d.0 * d.1
    } else if (!b.parts[i].keepouts.is_empty() || !b.parts[j].keepouts.is_empty())
        && b.conflict(i, u, j, v)
    {
        1.0
    } else {
        0.0
    }
}

/// Build per-part swap candidates: movable (non-position-locked) parts of similar
/// size (within 2.5x area) with compatible allowed sides, deterministic order.
fn build_swap_mates(b: &Board, moves: &[usize]) -> Vec<Vec<usize>> {
    let mut mates = vec![Vec::new(); b.parts.len()];
    let areas: Vec<f64> = b
        .parts
        .iter()
        .map(|p| {
            let s = p.rect.size();
            (s.0 * s.1).max(1e-4)
        })
        .collect();
    for (idx_a, &i) in moves.iter().enumerate() {
        if b.position_locked(i) {
            continue;
        }
        let ai = areas[i];
        let si = b.allowed_sides[i];
        for &j in &moves[idx_a + 1..] {
            if b.position_locked(j) || (b.allowed_sides[j] & si) == 0 {
                continue;
            }
            let aj = areas[j];
            let ratio = if ai > aj { ai / aj } else { aj / ai };
            if ratio <= 2.5 {
                mates[i].push(j);
                mates[j].push(i);
            }
        }
    }
    mates
}

#[inline]
fn first_allowed_q(mask: u8, fallback: u8) -> u8 {
    for q in 0..4u8 {
        if (mask & (1 << q)) != 0 {
            return q;
        }
    }
    fallback
}

#[inline]
fn pick_other_q(mask: u8, cur_q: u8, rng: &mut Rng) -> u8 {
    let other = mask & !(1 << (cur_q & 3));
    let count = other.count_ones() as usize;
    if count == 0 {
        return cur_q;
    }
    let mut pick = rng.index(count);
    for q in 0..4u8 {
        if (other & (1 << q)) != 0 {
            if pick == 0 {
                return q;
            }
            pick -= 1;
        }
    }
    cur_q
}

enum AttemptResult {
    Solved { poses: Vec<Pose>, cost: f64 },
    Failed { failed_ref: String, partial: Vec<Pose> },
    Cancelled(String),
}

impl Board {
    /// Full single-part geometric + per-component constraint admissibility check.
    /// `self.inside(i, u)` checks outline, `in_allowed_area`, and `allowed_sides`.
    /// `self.blocked(i, u)` checks side keepouts and height zones.
    #[inline]
    fn pose_ok(&self, i: usize, u: Pose) -> bool {
        self.q_allowed_for_flip(i, u.q, u.flip) && self.inside(i, u) && !self.blocked(i, u)
    }

    /// Project initial poses onto feasible sides, pinned xy, allowed orientations,
    /// and allowed areas. Returns `Err(group)` if side policies/links contradict.
    fn initial_poses(&self, sides: &Sides) -> Result<Vec<Pose>, Vec<usize>> {
        let mut x = self.original();
        if let Err(group) = sides.seed(&mut x) {
            return Err(group.to_vec());
        }
        for (i, u) in x.iter_mut().enumerate() {
            if let Some(pin) = self.pinned_xy(i) {
                u.xy = pin;
            } else if let Some(area) = self.allowed_area(i) {
                u.xy = area.nearest(u.xy);
            }
            if !self.q_allowed_for_flip(i, u.q, u.flip) {
                let mask = self.allowed_q_mask_for_flip(i, u.flip);
                u.q = first_allowed_q(mask, u.q);
            }
        }
        Ok(x)
    }

    /// Non-wire, non-overlap local cost for a single part `i`: rules + anchor + soft zone + under-IC.
    #[inline]
    fn part_local_cost(&self, sides: &Sides, x: &[Pose], i: usize) -> f64 {
        let p = &self.parts[i];
        let c = self.rect_at(i, x[i]).center();
        let mut cost = sides.local(self, i, x) + self.quality().local(self, i, x);
        for &k in &p.rules {
            cost += self.rules[k].cost(x);
        }
        if let Some(a) = p.anchor {
            cost += c.dist(a) * 0.08;
        }
        if let Some(z) = p.zone {
            cost += c.dist(z.nearest(c)) * 2.0;
        }
        cost
    }

    /// Deduplicated non-wire, non-overlap local cost for a pair of distinct parts `(i, j)`.
    #[inline]
    fn pair_local_cost(&self, sides: &Sides, x: &[Pose], i: usize, j: usize) -> f64 {
        let pi = &self.parts[i];
        let pj = &self.parts[j];
        let ci = self.rect_at(i, x[i]).center();
        let cj = self.rect_at(j, x[j]).center();
        let mut cost = sides.local(self, i, x)
            + sides.local(self, j, x)
            + self.quality().local_many(self, &[i, j], x);
        for &k in &pi.rules {
            cost += self.rules[k].cost(x);
        }
        for &k in &pj.rules {
            if !pi.rules.contains(&k) {
                cost += self.rules[k].cost(x);
            }
        }
        if let Some(a) = pi.anchor {
            cost += ci.dist(a) * 0.08;
        }
        if let Some(z) = pi.zone {
            cost += ci.dist(z.nearest(ci)) * 2.0;
        }
        if let Some(a) = pj.anchor {
            cost += cj.dist(a) * 0.08;
        }
        if let Some(z) = pj.zone {
            cost += cj.dist(z.nearest(cj)) * 2.0;
        }
        cost
    }

    /// Deduplicated non-wire, non-overlap local cost for an arbitrary group `ids`
    /// (used for coupled multi-part flip moves).
    fn group_local_cost(&self, sides: &Sides, x: &[Pose], ids: &[usize]) -> f64 {
        if ids.len() == 1 {
            return self.part_local_cost(sides, x, ids[0]);
        }
        let mut cost = sides.total(self, x) + self.quality().local_many(self, ids, x);
        let mut seen_rules = Vec::new();
        for &i in ids {
            let p = &self.parts[i];
            let c = self.rect_at(i, x[i]).center();
            for &k in &p.rules {
                if !seen_rules.contains(&k) {
                    seen_rules.push(k);
                    cost += self.rules[k].cost(x);
                }
            }
            if let Some(a) = p.anchor {
                cost += c.dist(a) * 0.08;
            }
            if let Some(z) = p.zone {
                cost += c.dist(z.nearest(c)) * 2.0;
            }
        }
        cost
    }

    fn global(&self, x: &mut [Pose]) {
        let n = x.len();
        let mut forces = vec![P::default(); n];
        let mut masses = vec![0.0; n];
        let mut boxes = vec![Rect(P::default(), P::default()); n];
        let mut masks = vec![0u8; n];
        let mut idx = Incremental::boxes(self, x);

        for step in 0..45 {
            forces.fill(P::default());
            masses.fill(0.0);
            for net in &self.nets {
                let count = net.pins.len() as f64;
                let mut sum = P::default();
                for pin in &net.pins {
                    sum = sum + pin.at(x);
                }
                let c = sum * (1.0 / count);
                let w = net.width * net.weight / count.sqrt();
                for pin in &net.pins {
                    forces[pin.part] = forces[pin.part] + (c - pin.at(x)) * w;
                    masses[pin.part] += w;
                }
            }
            for r in &self.rules {
                let d = (r.b.at(x) - r.a.at(x)) * r.weight;
                forces[r.a.part] = forces[r.a.part] + d;
                forces[r.b.part] = forces[r.b.part] - d;
                masses[r.a.part] += r.weight;
                masses[r.b.part] += r.weight;
            }
            for i in 0..n {
                boxes[i] = self.rect_at(i, x[i]);
                masks[i] = self.mask_at(i, x[i]);
            }
            let decay = 1.0 - step as f64 / 50.0;
            let mut next_xy = vec![P::default(); n];
            for (i, p) in self.parts.iter().enumerate() {
                if self.position_locked(i) {
                    next_xy[i] = x[i].xy;
                    continue;
                }
                let center = boxes[i].center();
                let mut delta = (forces[i] + (p.anchor.unwrap_or(p.xy) - center) * 0.45)
                    * (0.18 / (masses[i] + 0.6));
                if let Some(z) = p.zone {
                    delta = delta + (z.nearest(center) - center) * 0.3;
                }
                if let Some(area) = self.allowed_area(i) {
                    delta = delta + (area.nearest(center) - center) * 0.6;
                }
                let mut push = P::default();
                let mi = masks[i];
                let grown = boxes[i].grow(self.clearance);
                idx.query(grown, mi, |j| {
                    if i == j || mi & masks[j] == 0 {
                        return;
                    }
                    let r = boxes[j];
                    let depth = grown.penetration(r);
                    if depth.0 <= 0.0 || depth.1 <= 0.0 {
                        return;
                    }
                    let d = center - r.center();
                    let sign = |a: f64| if a > 0.0 || (a == 0.0 && i > j) { 1.0 } else { -1.0 };
                    push = push
                        + if depth.0 < depth.1 {
                            P(depth.0 * sign(d.0), 0.0)
                        } else {
                            P(0.0, depth.1 * sign(d.1))
                        };
                });
                let v = delta * decay + push * 0.35;
                let norm = v.sq().sqrt().max(1.0);
                let mut cand = self.outline.bounds.nearest(x[i].xy + v * (1.0 / norm));
                if let Some(area) = self.allowed_area(i) {
                    cand = area.nearest(cand);
                } else if self.hard_zones[i] {
                    if let Some(z) = p.zone {
                        cand = z.nearest(cand);
                    }
                }
                next_xy[i] = cand;
            }
            for (i, &xy) in next_xy.iter().enumerate() {
                if xy != x[i].xy {
                    x[i].xy = xy;
                    idx.update_box(i, x[i]);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn anneal(
        &self,
        x: &mut [Pose],
        idx: &mut Incremental<'_>,
        sides: &Sides,
        moves: &[usize],
        swap_mates: &[Vec<usize>],
        legal: bool,
        warm: bool,
        seed: u64,
        budget_scale: f64,
        start_id: usize,
        observer: Option<&dyn SolveObserver>,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        if moves.is_empty() {
            return Ok(());
        }
        let mut rng = Rng::new(seed ^ if legal { 71491 } else { 274621 });
        let base_mult = if legal { 200.0 } else { 380.0 };
        let steps = ((moves.len() as f64) * base_mult * budget_scale.max(0.05)).round() as usize;
        if steps == 0 {
            return Ok(());
        }
        let inv_steps = 1.0 / steps as f64;
        let phase = if legal { "legal_anneal" } else { "coarse_anneal" };

        let mut t = if legal {
            0.18
        } else if warm {
            0.8
        } else {
            2.0
        };
        let t_decay = 0.002f64.powf(inv_steps);
        let mut scale = if legal {
            1.3
        } else if warm {
            2.8
        } else {
            7.0
        };
        let scale_decay = 0.012f64.powf(inv_steps);

        let mut placed = if legal {
            vec![true; x.len()]
        } else {
            Vec::new()
        };
        let any_free_side = sides.any_free();
        let mut side_counts = sides.counts(self, x);
        let mut grp_old = Vec::new();
        let mut grp_new = Vec::new();

        for step in 0..steps {
            if step & 2047 == 0 {
                if cancelled.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                if let Some(obs) = observer {
                    if let Err(e) = obs.poll() {
                        cancelled.store(true, Ordering::Relaxed);
                        return Err(e);
                    }
                    if let Err(e) = obs.on_event(
                        self,
                        SolveEvent {
                            phase,
                            start_id,
                            step,
                            total: steps,
                            temperature: Some(t),
                            cost: None,
                            poses: None,
                        },
                    ) {
                        cancelled.store(true, Ordering::Relaxed);
                        return Err(e);
                    }
                }
            }

            let f = step as f64 * inv_steps;
            let i = moves[rng.index(moves.len())];

            // ~8% double-sided group flip moves when part `i` is in a free side group.
            if any_free_side && sides.can_flip(i) && rng.draw() < 0.08 {
                let grp = sides.group(i);
                grp_old.clear();
                grp_new.clear();
                let mut feasible = true;
                let mut new_counts = side_counts;
                for &m in grp {
                    if self.is_fully_fixed(m) {
                        feasible = false;
                        break;
                    }
                    let old_m = x[m];
                    let new_flip = !old_m.flip;
                    let q_mask = self.allowed_q_mask_for_flip(m, new_flip);
                    if q_mask == 0 {
                        feasible = false;
                        break;
                    }
                    let mut u = Pose {
                        xy: old_m.xy,
                        q: if (q_mask & (1 << (old_m.q & 3))) != 0 {
                            old_m.q
                        } else {
                            first_allowed_q(q_mask, old_m.q)
                        },
                        flip: new_flip,
                    };
                    if q_mask.count_ones() > 1 && rng.draw() < 0.3 {
                        u.q = pick_other_q(q_mask, u.q, &mut rng);
                    }
                    if !self.pose_ok(m, u) {
                        feasible = false;
                        break;
                    }
                    if !self.parts[m].fixed {
                        let old_idx = usize::from(self.side_at(m, old_m) == 2);
                        let new_idx = usize::from(self.side_at(m, u) == 2);
                        new_counts[old_idx] -= 1;
                        new_counts[new_idx] += 1;
                    }
                    grp_old.push(old_m);
                    grp_new.push(u);
                }
                if feasible {
                    let legal_ok = if legal {
                        let mut ok = true;
                        for (a_idx, &a) in grp.iter().enumerate() {
                            for (b_idx, &b) in grp[a_idx + 1..].iter().enumerate() {
                                if self.conflict(a, grp_new[a_idx], b, grp_new[a_idx + 1 + b_idx]) {
                                    ok = false;
                                    break;
                                }
                            }
                            if !ok {
                                break;
                            }
                        }
                        if ok {
                            for &m in grp {
                                placed[m] = false;
                            }
                            for (k, &m) in grp.iter().enumerate() {
                                if !idx.free(m, grp_new[k], x, Some(&placed)) {
                                    ok = false;
                                    break;
                                }
                            }
                            for &m in grp {
                                placed[m] = true;
                            }
                        }
                        ok
                    } else {
                        true
                    };
                    if legal_ok {
                        let old_local = if grp.len() == 1 {
                            self.part_local_cost(sides, x, grp[0])
                                + sides.assembly(self, side_counts)
                        } else {
                            self.group_local_cost(sides, x, grp)
                        };
                        let ov_delta = if legal {
                            0.0
                        } else {
                            let penalty = 0.8 + 24.0 * f * f;
                            let mut ov_old = 0.0;
                            let mut ov_new = 0.0;
                            for (a_idx, &a) in grp.iter().enumerate() {
                                ov_old += idx.overlap(a, grp_old[a_idx], x);
                                ov_new += idx.overlap(a, grp_new[a_idx], x);
                                for (b_idx, &b) in grp.iter().enumerate() {
                                    if a_idx != b_idx {
                                        ov_new -= pair_overlap(
                                            self,
                                            a,
                                            grp_new[a_idx],
                                            b,
                                            grp_old[b_idx],
                                        );
                                    }
                                    if b_idx > a_idx {
                                        ov_old -= pair_overlap(
                                            self,
                                            a,
                                            grp_old[a_idx],
                                            b,
                                            grp_old[b_idx],
                                        );
                                        ov_new += pair_overlap(
                                            self,
                                            a,
                                            grp_new[a_idx],
                                            b,
                                            grp_new[b_idx],
                                        );
                                    }
                                }
                            }
                            penalty * (ov_new - ov_old)
                        };
                        for (k, &m) in grp.iter().enumerate() {
                            x[m] = grp_new[k];
                        }
                        let hard_ok = !legal
                            || grp
                                .iter()
                                .enumerate()
                                .all(|(k, &m)| self.hard_site(m, grp_new[k], x, None));
                        if hard_ok {
                            let new_local = if grp.len() == 1 {
                                self.part_local_cost(sides, x, grp[0])
                                    + sides.assembly(self, new_counts)
                            } else {
                                self.group_local_cost(sides, x, grp)
                            };
                            let local_diff = new_local - old_local + ov_delta;
                            let max_diff = -t * rng.draw().max(1e-300).ln();
                            let wire_delta = idx.delta_bounded(grp, x, max_diff - local_diff);
                            if wire_delta.is_finite() && local_diff + wire_delta <= max_diff {
                                idx.accept_many(grp, x);
                                side_counts = new_counts;
                            } else {
                                for (k, &m) in grp.iter().enumerate() {
                                    x[m] = grp_old[k];
                                }
                            }
                        } else {
                            for (k, &m) in grp.iter().enumerate() {
                                x[m] = grp_old[k];
                            }
                        }
                    }
                }
                t *= t_decay;
                scale *= scale_decay;
                continue;
            }

            // ~6% nearby pairwise swap moves in legal phase (and late coarse phase):
            // untangles crossings between adjacent passives/bus elements on the same side.
            let mates = &swap_mates[i];
            if (legal || f > 0.55) && !mates.is_empty() && rng.draw() < 0.06 {
                let j = mates[rng.index(mates.len())];
                let old_i = x[i];
                let old_j = x[j];
                if self.side_at(i, old_i) == self.side_at(j, old_j) {
                    let ci = self.rect_at(i, old_i).center();
                    let cj = self.rect_at(j, old_j).center();
                    let max_swap_dist = 2.0 * scale + 8.0;
                    if (ci - cj).sq() <= max_swap_dist * max_swap_dist {
                        let mut ui = Pose {
                            xy: old_i.xy + (cj - ci),
                            ..old_i
                        };
                        let mut uj = Pose {
                            xy: old_j.xy + (ci - cj),
                            ..old_j
                        };
                        if let Some(g) = self.grid {
                            if legal {
                                ui.xy = snap_grid(ui.xy, g);
                                uj.xy = snap_grid(uj.xy, g);
                            }
                        }
                        if rng.draw() < 0.25 {
                            let qi = (ui.q + 2) % 4;
                            let qj = (uj.q + 2) % 4;
                            if self.q_allowed_for_flip(i, qi, ui.flip) {
                                ui.q = qi;
                            }
                            if self.q_allowed_for_flip(j, qj, uj.flip) {
                                uj.q = qj;
                            }
                        }
                        if self.pose_ok(i, ui) && self.pose_ok(j, uj) {
                            let legal_ok = if legal {
                                if self.conflict(i, ui, j, uj) {
                                    false
                                } else {
                                    placed[i] = false;
                                    placed[j] = false;
                                    let ok = idx.free(i, ui, x, Some(&placed))
                                        && idx.free(j, uj, x, Some(&placed));
                                    placed[i] = true;
                                    placed[j] = true;
                                    ok
                                }
                            } else {
                                true
                            };
                            if legal_ok {
                                let old_local = self.pair_local_cost(sides, x, i, j);
                                let ov_delta = if legal {
                                    0.0
                                } else {
                                    let penalty = 0.8 + 24.0 * f * f;
                                    let ov_old = idx.overlap(i, old_i, x)
                                        + idx.overlap(j, old_j, x)
                                        - pair_overlap(self, i, old_i, j, old_j);
                                    let ov_new = (idx.overlap(i, ui, x)
                                        - pair_overlap(self, i, ui, j, old_j))
                                        + (idx.overlap(j, uj, x)
                                            - pair_overlap(self, j, uj, i, old_i))
                                        + pair_overlap(self, i, ui, j, uj);
                                    penalty * (ov_new - ov_old)
                                };
                                x[i] = ui;
                                x[j] = uj;
                                let hard_ok = !legal
                                    || (self.hard_site(i, ui, x, None)
                                        && self.hard_site(j, uj, x, None));
                                if hard_ok {
                                    let local_diff =
                                        self.pair_local_cost(sides, x, i, j) - old_local + ov_delta;
                                    let max_diff = -t * rng.draw().max(1e-300).ln();
                                    let ids = [i, j];
                                    let wire_delta =
                                        idx.delta_bounded(&ids, x, max_diff - local_diff);
                                    if wire_delta.is_finite()
                                        && local_diff + wire_delta <= max_diff
                                    {
                                        idx.accept_many(&ids, x);
                                    } else {
                                        x[i] = old_i;
                                        x[j] = old_j;
                                    }
                                } else {
                                    x[i] = old_i;
                                    x[j] = old_j;
                                }
                            }
                        }
                        t *= t_decay;
                        scale *= scale_decay;
                        continue;
                    }
                }
            }

            // Standard single-part move: respects lock_position, allowed_orientations,
            // allowed_area, and side; includes early guided pull toward connected pins/decaps.
            let old = x[i];
            let mut u = old;
            let pos_locked = self.position_locked(i);
            let q_mask = self.allowed_q_mask_for_flip(i, u.flip);
            let can_rotate = q_mask.count_ones() > 1;
            if pos_locked {
                if !can_rotate {
                    t *= t_decay;
                    scale *= scale_decay;
                    continue;
                }
                u.q = pick_other_q(q_mask, u.q, &mut rng);
            } else {
                let choice = rng.draw();
                if !legal && f < 0.65 && choice < 0.08 {
                    let p = &self.parts[i];
                    let mut sum = P::default();
                    let mut wsum = 0.0;
                    for &k in &p.rules {
                        let r = &self.rules[k];
                        let target = if r.a.part == i {
                            let off = u.at(r.a.offset) - u.xy;
                            r.b.at(x) - off
                        } else if r.b.part == i {
                            let off = u.at(r.b.offset) - u.xy;
                            r.a.at(x) - off
                        } else {
                            continue;
                        };
                        let w = r.weight * 3.0;
                        sum = sum + target * w;
                        wsum += w;
                    }
                    for &k in &p.nets {
                        let net = &self.nets[k];
                        if net.pins.len() > 12 {
                            continue;
                        }
                        let mut c = P::default();
                        let mut cnt = 0.0;
                        for pin in &net.pins {
                            if pin.part != i {
                                c = c + pin.at(x);
                                cnt += 1.0;
                            }
                        }
                        if cnt > 0.0 {
                            let w = net.width * net.weight;
                            sum = sum + (c * (1.0 / cnt)) * w;
                            wsum += w;
                        }
                    }
                    if wsum > 0.0 {
                        let target = sum * (1.0 / wsum);
                        let alpha = 0.25 + 0.5 * rng.draw();
                        u.xy = old.xy
                            + (target - old.xy) * alpha
                            + P(rng.draw() - 0.5, rng.draw() - 0.5) * (0.6 * scale);
                        if can_rotate && rng.draw() < 0.4 {
                            u.q = pick_other_q(q_mask, u.q, &mut rng);
                        }
                    } else {
                        u.xy = u.xy + P(rng.draw() - 0.5, rng.draw() - 0.5) * (2.0 * scale);
                    }
                    if let Some(g) = self.grid {
                        if legal && rng.draw() < 0.35 {
                            u.xy = snap_grid(u.xy, g);
                        }
                    }
                } else {
                    if can_rotate && choice < 0.40 {
                        u.q = pick_other_q(q_mask, u.q, &mut rng);
                    }
                    if !can_rotate || choice > 0.26 {
                        u.xy = u.xy + P(rng.draw() - 0.5, rng.draw() - 0.5) * (2.0 * scale);
                        if let Some(g) = self.grid {
                            if legal && rng.draw() < 0.35 {
                                u.xy = snap_grid(u.xy, g);
                            }
                        }
                    }
                }
                if let Some(area) = self.allowed_area(i) {
                    if !self.in_allowed_area(i, self.rect_at(i, u)) {
                        u.xy = area.nearest(u.xy);
                    }
                }
            }
            if !self.pose_ok(i, u) {
                t *= t_decay;
                scale *= scale_decay;
                continue;
            }
            if legal && (!idx.free(i, u, x, None) || !self.hard_site(i, u, x, None)) {
                t *= t_decay;
                scale *= scale_decay;
                continue;
            }

            let old_local = self.part_local_cost(sides, x, i);
            let ov_delta = if legal {
                0.0
            } else {
                let penalty = 0.8 + 24.0 * f * f;
                penalty * (idx.overlap(i, u, x) - idx.overlap(i, old, x))
            };
            x[i] = u;
            let local_diff = self.part_local_cost(sides, x, i) - old_local + ov_delta;
            // Exact Metropolis threshold inversion: skips crossing grid on definite rejects.
            let max_diff = -t * rng.draw().max(1e-300).ln();
            let wire_delta = idx.delta_bounded(&[i], x, max_diff - local_diff);
            if wire_delta.is_finite() && local_diff + wire_delta <= max_diff {
                idx.accept(i, x);
            } else {
                x[i] = old;
            }
            t *= t_decay;
            scale *= scale_decay;
        }

        if let Some(obs) = observer {
            obs.on_event(
                self,
                SolveEvent {
                    phase,
                    start_id,
                    step: steps,
                    total: steps,
                    temperature: Some(t),
                    cost: None,
                    poses: Some(x),
                },
            )?;
        }
        Ok(())
    }

    fn spiral(
        &self,
        i: usize,
        x: &mut [Pose],
        idx: &mut Incremental<'_>,
        sides: &Sides,
        placed: &[bool],
    ) -> Option<Pose> {
        let p = &self.parts[i];
        let old = x[i];
        let pos_locked = self.position_locked(i);
        let pitch = if let Some(g) = self.grid {
            g.max(0.05)
        } else if p.rect.size().sq() > 25.0 {
            0.25
        } else {
            0.12
        };
        let size = self.outline.bounds.size();
        let limit = if pos_locked {
            0
        } else {
            (size.0.max(size.1) / pitch).ceil() as i32 + 1
        };
        let can_solo_flip = sides.can_flip(i) && sides.group(i).len() == 1;
        let flips: &[bool] = if can_solo_flip {
            if old.flip {
                &[true, false]
            } else {
                &[false, true]
            }
        } else if old.flip {
            &[true]
        } else {
            &[false]
        };

        for ring in 0..=limit {
            let mut best = None;
            let mut best_cost = f64::INFINITY;
            let count = (8 * ring).max(1);
            for index in 0..count {
                let (a, b) = if ring == 0 {
                    (0, 0)
                } else {
                    (index % (ring * 2) - ring, -ring)
                };
                let delta =
                    P(a as f64, b as f64).turn((index / (2 * ring).max(1)) as u8) * pitch;
                let xy = old.xy + delta;
                for &flip in flips {
                    for q in 0..4 {
                        let u = Pose {
                            xy,
                            q: (old.q + q) % 4,
                            flip,
                        };
                        if !self.pose_ok(i, u)
                            || !idx.free(i, u, x, Some(placed))
                            || !self.hard_site(i, u, x, Some(placed))
                        {
                            continue;
                        }
                        x[i] = u;
                        let mut score = delta.sq() + sides.local(self, i, x);
                        for &k in &p.rules {
                            score += self.rules[k].cost(x);
                        }
                        for &k in &p.nets {
                            let net = &self.nets[k];
                            let mut min_x = f64::INFINITY;
                            let mut max_x = f64::NEG_INFINITY;
                            let mut min_y = f64::INFINITY;
                            let mut max_y = f64::NEG_INFINITY;
                            for pin in &net.pins {
                                let pt = pin.at(x);
                                min_x = min_x.min(pt.0);
                                max_x = max_x.max(pt.0);
                                min_y = min_y.min(pt.1);
                                max_y = max_y.max(pt.1);
                            }
                            score += ((max_x - min_x) + (max_y - min_y)) * net.width * net.weight;
                        }
                        if score < best_cost {
                            best = Some(u);
                            best_cost = score;
                        }
                    }
                }
            }
            if best.is_some() {
                x[i] = old;
                return best;
            }
        }
        // Inherited-overhang tolerance for lock_position parts pinned at their original
        // board coordinates (e.g. edge connectors overhanging Edge.Cuts): if no legal
        // rotation fits, retain the unchanged original pose iff all explicit hard
        // orientation/side/area/proximity rules and neighbor clearance hold.
        if pos_locked && (old.xy - p.xy).sq() < 1e-12 {
            let orig = Pose::new(p.xy, 0);
            if orig.flip == old.flip
                && !self.outline.contains(self.rect_at(i, orig).grow(self.clearance))
                && !self.blocked(i, orig)
                && self.q_allowed_for_flip(i, orig.q, orig.flip)
                && (self.allowed_sides[i] & self.side_at(i, orig)) != 0
                && self.in_allowed_area(i, self.rect_at(i, orig))
                && idx.free(i, orig, x, Some(placed))
                && self.hard_site(i, orig, x, Some(placed))
            {
                x[i] = old;
                return Some(orig);
            }
        }
        x[i] = old;
        None
    }

    /// Post-legalization deterministic polish:
    /// 1) 0-T greedy rotation + small cardinal nudge descent over all movable parts.
    /// 2) Capped nearby pairwise swap pass.
    /// 3) Explicit decap supply-pad orientation guarantee (eliminates 180° reversals).
    fn polish(
        &self,
        x: &mut [Pose],
        idx: &mut Incremental<'_>,
        sides: &Sides,
        moves: &[usize],
        swap_mates: &[Vec<usize>],
    ) {
        const NUDGES: [P; 8] = [
            P(0.15, 0.0),
            P(-0.15, 0.0),
            P(0.0, 0.15),
            P(0.0, -0.15),
            P(0.05, 0.0),
            P(-0.05, 0.0),
            P(0.0, 0.05),
            P(0.0, -0.05),
        ];
        for &i in moves {
            let mut cur = x[i];
            let mut cur_local = self.part_local_cost(sides, x, i);
            for q in 0..4 {
                if q == cur.q || !self.q_allowed_for_flip(i, q, cur.flip) {
                    continue;
                }
                let u = Pose { q, ..cur };
                if !self.pose_ok(i, u)
                    || !idx.free(i, u, x, None)
                    || !self.hard_site(i, u, x, None)
                {
                    continue;
                }
                x[i] = u;
                let new_local = self.part_local_cost(sides, x, i);
                let local_diff = new_local - cur_local;
                let wire_delta = idx.delta_bounded(&[i], x, -1e-9 - local_diff);
                if wire_delta.is_finite() && local_diff + wire_delta < -1e-9 {
                    idx.accept(i, x);
                    cur = u;
                    cur_local = new_local;
                } else {
                    x[i] = cur;
                }
            }
            if self.position_locked(i) {
                continue;
            }
            for &d in &NUDGES {
                let u = Pose {
                    xy: cur.xy + d,
                    ..cur
                };
                if !self.pose_ok(i, u)
                    || !idx.free(i, u, x, None)
                    || !self.hard_site(i, u, x, None)
                {
                    continue;
                }
                x[i] = u;
                let new_local = self.part_local_cost(sides, x, i);
                let local_diff = new_local - cur_local;
                let wire_delta = idx.delta_bounded(&[i], x, -1e-9 - local_diff);
                if wire_delta.is_finite() && local_diff + wire_delta < -1e-9 {
                    idx.accept(i, x);
                    cur = u;
                    cur_local = new_local;
                } else {
                    x[i] = cur;
                }
            }
        }

        // 0-T greedy nearby pairwise swap pass (capped to 8 nearby mates per part).
        let mut placed = vec![true; x.len()];
        for &i in moves {
            if self.position_locked(i) {
                continue;
            }
            let mut tried = 0usize;
            for &j in &swap_mates[i] {
                if j <= i || self.position_locked(j) {
                    continue;
                }
                let old_i = x[i];
                let old_j = x[j];
                if self.side_at(i, old_i) != self.side_at(j, old_j) {
                    continue;
                }
                let ci = self.rect_at(i, old_i).center();
                let cj = self.rect_at(j, old_j).center();
                if (ci - cj).sq() > 64.0 {
                    continue;
                }
                tried += 1;
                if tried > 8 {
                    break;
                }
                let ui = Pose {
                    xy: old_i.xy + (cj - ci),
                    ..old_i
                };
                let uj = Pose {
                    xy: old_j.xy + (ci - cj),
                    ..old_j
                };
                if !self.pose_ok(i, ui) || !self.pose_ok(j, uj) || self.conflict(i, ui, j, uj) {
                    continue;
                }
                placed[i] = false;
                placed[j] = false;
                let ok = idx.free(i, ui, x, Some(&placed)) && idx.free(j, uj, x, Some(&placed));
                placed[i] = true;
                placed[j] = true;
                if !ok {
                    continue;
                }
                let old_local = self.pair_local_cost(sides, x, i, j);
                x[i] = ui;
                x[j] = uj;
                if !self.hard_site(i, ui, x, None) || !self.hard_site(j, uj, x, None) {
                    x[i] = old_i;
                    x[j] = old_j;
                    continue;
                }
                let local_diff = self.pair_local_cost(sides, x, i, j) - old_local;
                let ids = [i, j];
                let wire_delta = idx.delta_bounded(&ids, x, -1e-9 - local_diff);
                if wire_delta.is_finite() && local_diff + wire_delta < -1e-9 {
                    idx.accept_many(&ids, x);
                } else {
                    x[i] = old_i;
                    x[j] = old_j;
                }
            }
        }

        // Decoupler supply-pad orientation guarantee (recheck allowed quarter-turns).
        for r in &self.rules {
            if r.decap.is_none() {
                continue;
            }
            let i = r.a.part;
            if self.is_fully_fixed(i) || self.orientation_locked(i) {
                continue;
            }
            let mut best = r.distance(x);
            let mut u = x[i];
            for q in 0..4 {
                if !self.q_allowed_for_flip(i, q, u.flip) {
                    continue;
                }
                let v = Pose { q, ..u };
                let d = v.at(r.a.offset).dist(r.b.at(x));
                if d + 1e-7 < best
                    && self.pose_ok(i, v)
                    && idx.free(i, v, x, None)
                    && self.hard_site(i, v, x, None)
                {
                    best = d;
                    u = v;
                }
            }
            if u != x[i] {
                x[i] = u;
                idx.update_box(i, u);
            }
        }
    }

    // Exact objective ranking complete legal candidates (with per-trace AABB pre-filter).
    fn objective(&self, sides: &Sides, x: &[Pose]) -> f64 {
        let mut total = sides.total(self, x) + self.quality().total(self, x);
        let mut trees: Vec<(score::Trace, Option<Rect>)> = Vec::with_capacity(self.nets.len());
        for n in &self.nets {
            let t = n.trace(x);
            total += t.cost(n);
            let bbox = Rect::bounds(t.links.iter().flat_map(|l| [l.0, l.1]));
            if let Some(tb) = bbox {
                for (prev, pb) in &trees {
                    if let Some(pb) = pb {
                        if tb.hits(*pb) {
                            total += 0.32 * t.crossings(prev) as f64;
                        }
                    }
                }
            }
            trees.push((t, bbox));
        }
        for r in &self.rules {
            total += r.cost(x);
        }
        for (i, p) in self.parts.iter().enumerate() {
            let c = self.rect_at(i, x[i]).center();
            if let Some(a) = p.anchor {
                total += c.dist(a) * 0.08;
            }
            if let Some(z) = p.zone {
                total += c.dist(z.nearest(c)) * 2.0;
            }
        }
        total
    }

    /// Deterministic multi-start placement with configurable options and observer hook.
    /// Results are bit-identical across any thread count.
    pub fn solve_with(
        &self,
        opts: &SolveOptions,
        observer: Option<&dyn SolveObserver>,
    ) -> SolveOutcome {
        let starts = opts.starts.max(1);
        let budget_scale = if opts.budget_scale.is_finite() && opts.budget_scale > 0.0 {
            opts.budget_scale
        } else {
            1.0
        };

        if let Some(obs) = observer {
            if let Err(reason) = obs.poll() {
                return SolveOutcome::Cancelled { reason };
            }
        }

        // Fast O(N) side contradiction preflight before any search work.
        if opts.check_unsat {
            if let Some(cert) = self.side_unsat() {
                return SolveOutcome::Unsat { certificate: cert };
            }
        }

        let sides = Sides::new(self);
        let initial = match self.initial_poses(&sides) {
            Ok(x) => x,
            Err(group) => {
                if opts.check_unsat {
                    let cert = self.unsat().unwrap_or_else(|| {
                        let refs = group.iter().map(|&i| self.parts[i].name.clone()).collect();
                        unsat::side_conflict(refs, "contradictory side policies or links".into())
                    });
                    return SolveOutcome::Unsat { certificate: cert };
                }
                return SolveOutcome::Exhausted {
                    reason: "contradictory side policies or links".into(),
                    failed_ref: group.first().map(|&i| self.parts[i].name.clone()),
                    best_partial: None,
                    starts_tried: 0,
                    threads_used: 1,
                };
            }
        };

        let mut global = initial.clone();
        self.global(&mut global);
        if let Some(obs) = observer {
            if let Err(reason) = obs.on_event(
                self,
                SolveEvent {
                    phase: "global",
                    start_id: 0,
                    step: 1,
                    total: 1,
                    temperature: None,
                    cost: None,
                    poses: Some(&global),
                },
            ) {
                return SolveOutcome::Cancelled { reason };
            }
        }

        let mut moves: Vec<_> = (0..global.len())
            .filter(|&i| !self.is_fully_fixed(i))
            .collect();
        let size = |i: usize| {
            let p = &self.parts[i];
            let a = p.rect.size();
            (
                self.position_locked(i),
                p.power || a.0 * a.1 > 12.0,
                a.0 * a.1,
                !p.rules.is_empty(),
            )
        };
        moves.sort_by(|&i, &j| size(j).partial_cmp(&size(i)).unwrap());
        let swap_mates = build_swap_mates(self, &moves);
        let global_idx = Incremental::new(self, &global);
        let initial_idx = (starts >= 2).then(|| Incremental::new(self, &initial));
        let cancelled = AtomicBool::new(false);

        let run_start = |start_id: usize| -> AttemptResult {
            let seed = start_seed(opts.seed, start_id);
            let warm = start_id % 2 == 1 && initial_idx.is_some();
            let (start_x, start_idx) = if warm {
                (initial.clone(), initial_idx.as_ref().unwrap().clone())
            } else {
                (global.clone(), global_idx.clone())
            };
            self.attempt(
                start_x,
                start_idx,
                &sides,
                &moves,
                &swap_mates,
                warm,
                seed,
                budget_scale,
                start_id,
                observer,
                &cancelled,
            )
        };

        let (results, threads_used): (Vec<AttemptResult>, usize) = match opts.threads {
            Some(1) => ((0..starts).map(run_start).collect(), 1),
            _ if starts <= 1 => ((0..starts).map(run_start).collect(), 1),
            Some(n) => {
                let n = n.max(1).min(starts);
                match rayon::ThreadPoolBuilder::new().num_threads(n).build() {
                    Ok(pool) => (
                        pool.install(|| (0..starts).into_par_iter().map(run_start).collect()),
                        n,
                    ),
                    Err(_) => ((0..starts).map(run_start).collect(), 1),
                }
            }
            None => {
                let used = rayon::current_num_threads().min(starts).max(1);
                ((0..starts).into_par_iter().map(run_start).collect(), used)
            }
        };

        // Deterministic reduction in fixed 0..starts order.
        let mut best: Option<(usize, f64, Vec<Pose>)> = None;
        let mut first_fail: Option<(String, Vec<Pose>)> = None;
        for (start_id, res) in results.into_iter().enumerate() {
            match res {
                AttemptResult::Cancelled(reason) => {
                    return SolveOutcome::Cancelled { reason };
                }
                AttemptResult::Solved { poses, cost } => {
                    if best.as_ref().is_none_or(|b| cost < b.1) {
                        best = Some((start_id, cost, poses));
                    }
                }
                AttemptResult::Failed {
                    failed_ref,
                    partial,
                } => {
                    if first_fail.is_none() {
                        first_fail = Some((failed_ref, partial));
                    }
                }
            }
        }

        if let Some((start_id, cost, poses)) = best {
            if let Some(obs) = observer {
                if let Err(reason) = obs.on_event(
                    self,
                    SolveEvent {
                        phase: "done",
                        start_id,
                        step: starts,
                        total: starts,
                        temperature: None,
                        cost: Some(cost),
                        poses: Some(&poses),
                    },
                ) {
                    return SolveOutcome::Cancelled { reason };
                }
            }
            SolveOutcome::Solved {
                poses,
                cost,
                start_id,
                threads_used,
            }
        } else {
            // Run full UNSAT prover only after all attempts fail so solvable boards pay zero cost.
            if opts.check_unsat {
                if let Some(cert) = self.unsat() {
                    return SolveOutcome::Unsat { certificate: cert };
                }
            }
            let (failed_ref, partial) = match first_fail {
                Some((r, p)) => (Some(r), Some(p)),
                None => (None, None),
            };
            let reason = match &failed_ref {
                Some(r) => format!("no legal site for {r}"),
                None => "no finite placement".into(),
            };
            SolveOutcome::Exhausted {
                reason,
                failed_ref,
                best_partial: partial,
                starts_tried: starts,
                threads_used,
            }
        }
    }

    /// Return a proposal. Immutable conflicts survive and are reported by score.
    /// Fail if any movable part could not be legalized.
    pub fn solve(&self) -> Result<Vec<Pose>, String> {
        match self.solve_with(&SolveOptions::default(), None) {
            SolveOutcome::Solved { poses, .. } => Ok(poses),
            SolveOutcome::Unsat { certificate } => Err(certificate.to_string()),
            SolveOutcome::Exhausted { reason, .. } | SolveOutcome::Cancelled { reason } => {
                Err(reason)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn attempt(
        &self,
        mut x: Vec<Pose>,
        mut idx: Incremental<'_>,
        sides: &Sides,
        moves: &[usize],
        swap_mates: &[Vec<usize>],
        warm: bool,
        seed: u64,
        budget_scale: f64,
        start_id: usize,
        observer: Option<&dyn SolveObserver>,
        cancelled: &AtomicBool,
    ) -> AttemptResult {
        // Phase 1: coarse overlap-penalized anneal.
        if let Err(reason) = self.anneal(
            &mut x,
            &mut idx,
            sides,
            moves,
            swap_mates,
            false,
            warm,
            seed,
            budget_scale,
            start_id,
            observer,
            cancelled,
        ) {
            return AttemptResult::Cancelled(reason);
        }

        // Phase 2: legalization by contact, which packs flush at the clearance.
        // The ring scan handles what it declines: inherited overhangs and
        // sites that no neighbouring edge defines.
        let mut contact = x.clone();
        if crate::legalize::legalize(self, &mut contact, moves, self.quality()).is_ok() {
            x = contact;
        } else {
            let mut box_idx = Incremental::boxes(self, &x);
            let mut placed: Vec<_> = (0..self.parts.len())
                .map(|i| self.is_fully_fixed(i))
                .collect();
            for &i in moves {
                match self.spiral(i, &mut x, &mut box_idx, sides, &placed) {
                    Some(u) => {
                        x[i] = u;
                        box_idx.update_box(i, u);
                        placed[i] = true;
                    }
                    None => {
                        return AttemptResult::Failed {
                            failed_ref: self.parts[i].name.clone(),
                            partial: x,
                        };
                    }
                }
            }
        }
        if let Some(obs) = observer {
            if self.hard_pass(&x) && sides.ok(self, &x) {
                let legal_cost = self.objective(sides, &x);
                if let Err(reason) = obs.on_event(
                    self,
                    SolveEvent {
                        phase: "legalized",
                        start_id,
                        step: 1,
                        total: 1,
                        temperature: None,
                        cost: Some(legal_cost),
                        poses: Some(&x),
                    },
                ) {
                    return AttemptResult::Cancelled(reason);
                }
            }
        }

        // Phase 3: legal anneal + 0-T greedy polish.
        let mut legal_idx = Incremental::new(self, &x);
        if let Err(reason) = self.anneal(
            &mut x,
            &mut legal_idx,
            sides,
            moves,
            swap_mates,
            true,
            warm,
            seed,
            budget_scale,
            start_id,
            observer,
            cancelled,
        ) {
            return AttemptResult::Cancelled(reason);
        }
        self.polish(&mut x, &mut legal_idx, sides, moves, swap_mates);
        crate::legalize::tidy(self, &mut x, moves, self.quality(), &mut legal_idx);
        if !self.hard_pass(&x) || !sides.ok(self, &x) {
            return AttemptResult::Failed {
                failed_ref: moves
                    .first()
                    .map(|&i| self.parts[i].name.clone())
                    .unwrap_or_default(),
                partial: x,
            };
        }
        let cost = self.objective(sides, &x);
        if let Some(obs) = observer {
            if let Err(reason) = obs.on_event(
                self,
                SolveEvent {
                    phase: "polish",
                    start_id,
                    step: 1,
                    total: 1,
                    temperature: None,
                    cost: Some(cost),
                    poses: Some(&x),
                },
            ) {
                return AttemptResult::Cancelled(reason);
            }
        }
        AttemptResult::Solved { poses: x, cost }
    }
}
