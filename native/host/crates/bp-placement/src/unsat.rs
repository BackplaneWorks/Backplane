//! Sufficient conditions for infeasibility in the solver's rectangle model.
//! Failure to find a witness here is inconclusive. In particular, sampling
//! every point on the legalizer's grid is never a continuous-space proof.
use super::*;
use serde_json::{json, Value};
use std::fmt;

/// A conflict in the indicated relaxation. Minimal means deletion-minimal
/// for that proof, keeping board geometry and the stated domains constant.
/// It does not imply a minimum-cardinality conflict in the full problem.
#[derive(Clone, Debug, Serialize)]
pub struct Certificate {
    pub kind: &'static str,
    pub refs: Vec<String>,
    pub reason: String,
    pub relaxations: Vec<String>,
    pub details: Value,
    pub minimal: bool,
}

impl fmt::Display for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}): {}",
            self.kind,
            self.refs.join(", "),
            self.reason
        )?;
        for action in &self.relaxations {
            write!(f, " {action}")?;
        }
        Ok(())
    }
}

pub fn side_conflict(refs: Vec<String>, reason: String) -> Certificate {
    Certificate {
        kind: "side_conflict",
        refs,
        reason,
        relaxations: vec![
            "Remove a conflicting face relation or allow either face on an unlocked part.".into(),
        ],
        details: json!({}),
        minimal: false,
    }
}

// Rect::hits permits penetration of 1e-8 mm. Round every bound toward
// *more* freedom so that touching positions never disappear from a proof.
const EPS: f64 = 1e-7;

fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let lo = Rect::new(a.0, b.0).1;
    let hi = Rect::new(a.1, b.1).0;
    (lo.0 <= hi.0 && lo.1 <= hi.1).then_some(Rect(lo, hi))
}

// An obstacle forbids a rectangle of footprint translations (Minkowski
// difference). The inward rounding makes even its closed boundary illegal.
fn forbidden(body: Rect, obstacle: Rect) -> Rect {
    Rect(obstacle.0 - body.1, obstacle.1 - body.0).grow(-EPS)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Keepout(usize),
    HeightZone(usize),
    Fixed(usize),
}

struct Domain {
    origins: Rect,
    blockers: Vec<(Source, Rect)>,
}

impl Domain {
    // Subtract a union of rectangles, retaining a superset of the free
    // translations. A limit bounds fragmentation on pathological inputs.
    fn covered(&self, removed: &BTreeSet<Source>, truncated: &mut bool) -> bool {
        let mut free = vec![self.origins];
        let mut next = Vec::new();
        for &(source, obstacle) in &self.blockers {
            if removed.contains(&source) {
                continue;
            }
            for rect in free.drain(..) {
                if let Some(Rect(lo, hi)) = intersection(rect, obstacle) {
                    let Rect(a, b) = rect;
                    if a.0 < lo.0 {
                        next.push(Rect(a, P(lo.0, b.1)));
                    }
                    if b.0 > hi.0 {
                        next.push(Rect(P(hi.0, a.1), b));
                    }
                    if a.1 < lo.1 {
                        next.push(Rect(P(lo.0, a.1), P(hi.0, lo.1)));
                    }
                    if b.1 > hi.1 {
                        next.push(Rect(P(lo.0, hi.1), P(hi.0, b.1)));
                    }
                } else {
                    next.push(rect);
                }
                if next.len() > 4096 {
                    *truncated = true;
                    return false;
                }
            }
            if next.is_empty() {
                return true;
            }
            std::mem::swap(&mut free, &mut next);
        }
        false
    }
}

fn cover_core(domains: &[Domain]) -> Option<(Vec<Source>, bool)> {
    let mut removed = BTreeSet::new();
    let mut truncated = false;
    let mut covered = |removed: &_| domains.iter().all(|d| d.covered(removed, &mut truncated));
    if !covered(&removed) {
        return None;
    }
    let sources: BTreeSet<_> = domains
        .iter()
        .flat_map(|d| d.blockers.iter().map(|b| b.0))
        .collect();
    let minimize = sources.len() <= 64;
    if minimize {
        for &source in &sources {
            removed.insert(source);
            if !covered(&removed) {
                removed.remove(&source);
            }
        }
    }
    Some((
        sources.difference(&removed).copied().collect(),
        minimize && !truncated,
    ))
}

impl Board {
    /// Also check immutable input conflicts that solve() deliberately leaves
    /// untouched, such as a connector extending outside the board.
    pub fn strict_unsat(&self) -> Option<Certificate> {
        let poses = self.original();
        for (i, p) in self.parts.iter().enumerate().filter(|(_, p)| p.fixed) {
            let mut refs = vec![p.name.clone()];
            let (kind, reason) = if !self.inside(i, poses[i]) {
                (
                    "fixed_boundary",
                    "Fixed envelope violates Edge.Cuts clearance.",
                )
            } else if self.blocked(i, poses[i]) {
                (
                    "fixed_keepout",
                    "Fixed envelope intersects a restricted region.",
                )
            } else if let Some(j) =
                (0..i).find(|&j| self.parts[j].fixed && self.conflict(i, poses[i], j, poses[j]))
            {
                refs.push(self.parts[j].name.clone());
                (
                    "fixed_conflict",
                    "Fixed footprints violate clearance or a footprint keepout.",
                )
            } else {
                continue;
            };
            return Some(Certificate {
                kind, refs, reason: reason.into(),
                relaxations: vec!["Review the fixed pose and courtyard, then relocate the conflicting part if allowed.".into()],
                details: json!({"bounds":p.rect.placed(poses[i]),"clearance_mm":self.clearance}),
                minimal: true,
            });
        }
        self.unsat()
    }
}

#[derive(Clone, Copy)]
struct Variant {
    pose: Pose,
    body: Rect,
    mask: u8,
    origins: Rect,
}

impl Board {
    fn region_bounds(&self, i: usize) -> Option<Rect> {
        self.allowed_area(i).map(AllowedArea::bounds)
    }

    // The public helpers pin fully fixed parts to their original pose.
    // Read raw masks and targets as well, to expose incompatible requests.
    fn component_ok(&self, i: usize, pose: Pose) -> bool {
        let c = &self.part_constraints[i];
        let mask = if pose.flip {
            c.allowed_q_mask_flipped
        } else {
            c.allowed_q_mask
        };
        mask & (1 << (pose.q % 4)) != 0
            && c.pinned_xy.is_none_or(|xy| xy == pose.xy)
            && c.allowed_area
                .as_ref()
                .is_none_or(|r| r.contains(self.parts[i].rect.placed(pose)))
    }

    /// Hard zones contain the whole footprint envelope, excluding any
    /// additional board clearance. A soft cluster zone remains a preference.
    pub fn hard_site(&self, i: usize, pose: Pose, x: &[Pose], placed: Option<&[bool]>) -> bool {
        if !self.component_ok(i, pose) {
            return false;
        }
        if let Some(z) = self.hard_zone(i) {
            let r = self.parts[i].rect.placed(pose);
            if z.union(r) != z {
                return false;
            }
        }
        let at = |p: Pin| {
            if p.part == i {
                pose.at(p.offset)
            } else {
                p.at(x)
            }
        };
        self.parts[i].rules.iter().all(|&k| {
            let l = &self.rules[k];
            if !l.hard {
                return true;
            }
            let other = if i == l.a.part { l.b.part } else { l.a.part };
            (other != i && placed.is_some_and(|s| !s[other]))
                || at(l.a).dist(at(l.b)) <= l.max + 1e-8
        })
    }

    // Only an unchanged origin-pinned input can retain an existing
    // overhang. Never waive a keepout, height limit or neighbour conflict.
    fn inherited_pose(&self, i: usize, pose: Pose) -> bool {
        let p = &self.parts[i];
        self.part_constraints[i].pinned_xy == Some(p.xy)
            && pose == Pose::new(p.xy, 0)
            && self.allowed_sides[i] & p.side != 0
            && self.component_ok(i, pose)
            && self.in_allowed_area(i, self.rect_at(i, pose))
            && !self
                .outline
                .contains(self.rect_at(i, pose).grow(self.clearance))
    }

    // Pins with one angle and face can skip the move list entirely.
    // A requested target is still a proposal, even if it cannot move.
    fn pinned_ok(&self, i: usize, pose: Pose, x: &[Pose]) -> bool {
        if self.parts[i].fixed || self.part_constraints[i].pinned_xy.is_none() {
            return true;
        }
        (self.inside(i, pose) || self.inherited_pose(i, pose))
            && !self.blocked(i, pose)
            && !x
                .iter()
                .enumerate()
                .any(|(j, &other)| j != i && self.conflict(i, pose, j, other))
    }

    pub fn hard_pass(&self, x: &[Pose]) -> bool {
        if x.len() != self.parts.len() {
            return false;
        }
        let face = |i: usize| {
            if x[i].flip {
                3 - self.parts[i].side
            } else {
                self.parts[i].side
            }
        };
        x.iter().enumerate().all(|(i, &pose)| {
            self.allowed_sides[i] & face(i) != 0
                && self.hard_site(i, pose, x, None)
                && self.pinned_ok(i, pose, x)
        }) && self
            .side_links
            .iter()
            .all(|link| (face(link.a) == face(link.b)) == link.same)
    }

    fn hard_zone(&self, i: usize) -> Option<Rect> {
        self.parts[i].zone.filter(|_| self.hard_zones[i])
    }

    fn variants(&self, i: usize) -> Vec<Variant> {
        let p = &self.parts[i];
        if p.fixed {
            let pose = Pose::default();
            return vec![Variant {
                pose,
                body: p.rect,
                mask: p.mask,
                origins: Rect(p.xy, p.xy),
            }];
        }
        let mut variants = vec![];
        let original = Pose::new(p.xy, 0);
        if self.inherited_pose(i, original) {
            // This variant may lie outside even the board bounding box.
            variants.push(Variant {
                pose: Pose::default(),
                body: p.rect,
                mask: p.mask,
                origins: Rect(p.xy, p.xy),
            });
        }
        let mut bounds = self.outline.bounds.grow(-self.clearance);
        for z in [
            self.hard_zone(i),
            self.region_bounds(i).map(|r| r.grow(-self.clearance)),
        ]
        .into_iter()
        .flatten()
        {
            let Some(r) = intersection(bounds, z) else {
                return variants;
            };
            bounds = r;
        }
        for flip in [false, true] {
            if (if flip { 3 - p.side } else { p.side }) & self.allowed_sides[i] == 0 {
                continue;
            }
            for q in 0..4 {
                let pose = Pose {
                    xy: P::default(),
                    q,
                    flip,
                };
                let constraint = &self.part_constraints[i];
                if !self.q_allowed_for_flip(i, q, flip) {
                    continue;
                }
                let body = p.rect.placed(pose);
                // Both allowed-area shapes require strict interior containment.
                // Exact size equality therefore cannot admit even one site.
                if let Some(region) = self.region_bounds(i) {
                    let limit = region.size();
                    let size = body.grow(self.clearance).size();
                    if size.0 >= limit.0 || size.1 >= limit.1 {
                        continue;
                    }
                }
                let origins = Rect(bounds.0 - body.0, bounds.1 - body.1).grow(EPS);
                if !valid(origins) {
                    continue;
                }
                let origins = if let Some(xy) = constraint.pinned_xy {
                    let locked = Pose { xy, ..pose };
                    if !self.component_ok(i, locked)
                        || !self.inside(i, locked)
                        || !self
                            .hard_zone(i)
                            .is_none_or(|z| z.union(p.rect.placed(locked)) == z)
                    {
                        continue;
                    }
                    Rect(xy, xy)
                } else {
                    if let Some(region) = constraint.allowed_area.as_ref() {
                        let mut budget = 512;
                        if excludes_all(
                            origins,
                            body.grow(self.clearance),
                            &self.outline,
                            region,
                            &mut budget,
                        ) {
                            continue;
                        }
                    }
                    origins
                };
                variants.push(Variant {
                    pose,
                    body,
                    origins,
                    mask: self.mask_at(i, pose),
                });
            }
        }
        variants
    }

    fn empty_domain(
        &self,
        i: usize,
        variants: &[Variant],
        fixed: &[(usize, Pose)],
    ) -> Option<Certificate> {
        let p = &self.parts[i];
        let domains = variants
            .iter()
            .map(|v| {
                let mut blockers = vec![];
                // Mirror Board::blocked and Board::conflict. Every obstacle
                // is expressed in the same space of translations of v.
                let mut add = |src, body: Rect, obstacle| {
                    let excluded = forbidden(body.grow(self.clearance), obstacle);
                    if let Some(r) = intersection(excluded, v.origins) {
                        blockers.push((src, r));
                    }
                };
                for (k, obs) in self.obstacles.iter().enumerate() {
                    if obs.mask & v.mask != 0 {
                        add(Source::Keepout(k), v.body, obs.r);
                    }
                }
                for (k, zone) in self.height_zones.iter().enumerate() {
                    if self.heights[i] > zone.max_height && self.side_at(i, v.pose) & zone.mask != 0
                    {
                        add(Source::HeightZone(k), v.body, zone.r);
                    }
                }
                for &(j, pose) in fixed {
                    let mask = self.mask_at(j, pose);
                    let r = self.rect_at(j, pose);
                    if mask & v.mask != 0 {
                        add(Source::Fixed(j), v.body, r);
                    }
                    for obs in &self.parts[j].keepouts {
                        if geometry::layers(obs.mask, pose.flip) & v.mask != 0 {
                            add(Source::Fixed(j), v.body, obs.r.placed(pose));
                        }
                    }
                    // A moving through-hole pad can hit the fixed body
                    // even when the two courtyards occupy opposite faces.
                    for obs in &p.keepouts {
                        if geometry::layers(obs.mask, v.pose.flip) & mask != 0 {
                            add(Source::Fixed(j), obs.r.placed(v.pose), r);
                        }
                    }
                }
                Domain {
                    origins: v.origins,
                    blockers,
                }
            })
            .collect::<Vec<_>>();
        let (sources, minimal) = cover_core(&domains)?;
        let mut refs = vec![p.name.clone()];
        for &source in &sources {
            if let Source::Fixed(j) = source {
                refs.push(self.parts[j].name.clone());
            }
        }
        let zone = self.hard_zone(i);
        let (kind, reason, action) = if variants.is_empty() {
            if self.part_constraints[i].pinned_xy.is_some() || self.region_bounds(i).is_some() {
                (
                    "component_domain",
                    "No allowed orientation or face fits the position, region and board.",
                    format!(
                        "Review {}'s pinned origin, enlarge its allowed area or permit another rotation.",
                        p.name
                    ),
                )
            } else if zone.is_some() {
                (
                    "cluster_domain",
                    "No orientation fits inside the hard zone and board bounds.",
                    format!(
                        "Expand the hard zone for {} or move it inside the outline.",
                        p.name
                    ),
                )
            } else {
                (
                    "empty_domain",
                    "No allowed orientation fits the board bounds on a permitted face.",
                    format!(
                        "Allow another rotation or face for {}, or enlarge the board.",
                        p.name
                    ),
                )
            }
        } else if sources.iter().any(|s| matches!(s, Source::HeightZone(_))) {
            (
                "empty_domain",
                "Height limits and placement obstacles exclude every allowed site.",
                format!(
                    "Review {}'s {:.3} mm height, allow another face or choose a lower-profile package.",
                    p.name, self.heights[i]
                ),
            )
        } else {
            (
                "empty_domain",
                "Fixed parts and keepouts cover every possible origin on every permitted face.",
                format!(
                    "Free a site for {} by moving a listed obstruction or allowing another face.",
                    p.name
                ),
            )
        };
        Some(Certificate {
            kind,
            refs,
            reason: reason.into(),
            relaxations: vec![action],
            minimal,
            details: json!({"envelope_mm":p.rect.size(),"board":self.outline.bounds,"zone":zone,
            "height_mm": self.heights[i],
            "position_mm":self.part_constraints[i].pinned_xy,"region_bounds":self.region_bounds(i),
            "clearance_mm":self.clearance,"orientations":variants.len(),"blockers":sources}),
        })
    }
}

// A positive-area core common to every translated body must lie inside
// both outlines. Bisect the continuous origin domain when the core is too
// small to decide. Budget exhaustion always means unknown.
fn excludes_all(
    origins: Rect,
    body: Rect,
    board: &Outline,
    region: &AllowedArea,
    budget: &mut usize,
) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    let core = Rect(body.0 + origins.1, body.1 + origins.0).grow(-EPS);
    if valid(core) && (!board.contains(core) || !region.contains(core)) {
        return true;
    }
    let c = origins.center();
    let mid = Rect(body.0 + c, body.1 + c);
    if board.contains(mid) && region.contains(mid) {
        return false;
    }
    let Rect(lo, hi) = origins;
    let (a, b) = if origins.size().0 > origins.size().1 {
        if !(lo.0 < c.0 && c.0 < hi.0) {
            return false;
        }
        (Rect(lo, P(c.0, hi.1)), Rect(P(c.0, lo.1), hi))
    } else {
        if !(lo.1 < c.1 && c.1 < hi.1) {
            return false;
        }
        (Rect(lo, P(hi.0, c.1)), Rect(P(lo.0, c.1), hi))
    };
    excludes_all(a, body, board, region, budget) && excludes_all(b, body, board, region, budget)
}

// For each pair of orientations, either axis must be able to separate
// same-face rectangles. The requirement also bounds pad-to-pad distance
// even if the two pads' reachable coordinate intervals overlap.
fn minimum_distance(a: Variant, b: Variant, pa: P, pb: P, gap: f64) -> f64 {
    let pa = a.pose.at(pa);
    let pb = b.pose.at(pb);
    let delta = Rect(b.origins.0 - a.origins.1, b.origins.1 - a.origins.0);
    let target = pa - pb;
    if a.mask & b.mask == 0 {
        return target.dist(delta.nearest(target));
    }
    let excluded = forbidden(b.body.grow(gap), a.body);
    let mut best = f64::INFINITY;
    for region in [
        Rect(delta.0, P(excluded.0 .0, delta.1 .1)),
        Rect(P(excluded.1 .0, delta.0 .1), delta.1),
        Rect(delta.0, P(delta.1 .0, excluded.0 .1)),
        Rect(P(delta.0 .0, excluded.1 .1), delta.1),
    ] {
        if let Some(r) = intersection(delta, region) {
            best = best.min(target.dist(r.nearest(target)));
        }
    }
    best
}

impl Board {
    fn pair_bound(&self, variants: &[Vec<Variant>], a: Pin, b: Pin) -> f64 {
        if a.part == b.part {
            return a.offset.dist(b.offset);
        }
        if self.parts[a.part].fixed && self.parts[b.part].fixed {
            let pos = |pin: Pin| self.parts[pin.part].xy + pin.offset;
            return pos(a).dist(pos(b));
        }
        let mut best = f64::INFINITY;
        for &va in &variants[a.part] {
            for &vb in &variants[b.part] {
                best = best.min(minimum_distance(va, vb, a.offset, b.offset, self.clearance));
            }
        }
        best
    }

    fn area_proof(
        &self,
        variants: &[Vec<Variant>],
        region: Rect,
        faces: u8,
    ) -> Option<Certificate> {
        // Exclude immutable envelopes, which may overlap and overhang. A
        // freely flippable SMD still consumes one of the two face areas.
        let size = region.size();
        let capacity = size.0 * size.1 * faces.count_ones() as f64;
        let mut required = vec![];
        let mut squares = vec![];
        for (i, p) in self.parts.iter().enumerate() {
            if p.fixed
                || (self.part_constraints[i].pinned_xy == Some(p.xy)
                    && region.union(self.rect_at(i, Pose::new(p.xy, 0))) != region)
                || (region != self.outline.bounds
                    && ![self.hard_zone(i), self.region_bounds(i)]
                        .into_iter()
                        .flatten()
                        .any(|z| z.union(region) == region))
            {
                continue;
            }
            let count = variants[i]
                .iter()
                .map(|v| (v.mask & faces).count_ones())
                .min()?;
            let size = p.rect.grow(-EPS).size();
            let area = size.0.max(0.) * size.1.max(0.) * count as f64;
            if area > 0. {
                required.push((area, i));
                squares.push((size.0.min(size.1), i));
            }
        }
        required.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut area = 0.;
        let mut refs = vec![];
        for (d, i) in required {
            area += d;
            refs.push(self.parts[i].name.clone());
            // Largest demands first: dropping any member leaves at most
            // the previous prefix, so this area witness is irreducible.
            if area > capacity + EPS * capacity.max(1.) {
                return Some(Certificate {
                    kind: "area",
                    refs,
                    reason: format!("At least {area:.4} mm² required in {capacity:.4} mm² of available face area."),
                    relaxations: vec![format!(
                        "Free at least {:.4} mm² on the indicated faces, enlarge the region or relax side constraints.",
                        area - capacity
                    )],
                    details: json!({
                        "required_mm2":area,"capacity_mm2":capacity,"region":region,"face_mask":faces
                    }),
                    minimal: true,
                });
            }
        }
        // Each body contains a square of its shorter dimension. Partition
        // the allowed lower-left corners of size-d squares by floor(x/d)
        // and floor(y/d). Two in one cell would overlap on both axes.
        // Ignoring the second face of a thru part only weakens the bound.
        squares.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (k, &(d, _)) in squares.iter().enumerate() {
            let cols = (size.0 / d).floor();
            let rows = (size.1 / d).floor();
            let capacity = cols * rows * faces.count_ones() as f64;
            if capacity < (k + 1) as f64 {
                let refs = squares[..=k]
                    .iter()
                    .map(|&(_, i)| self.parts[i].name.clone())
                    .collect();
                return Some(Certificate {
                    kind: "packing",
                    refs,
                    reason: format!("Only {capacity} envelopes of minimum width and height {d:.6} mm fit."),
                    relaxations: vec![format!(
                        "Allow another face or expand the region to at least {:.6} mm wide or {:.6} mm tall.",
                        (cols + 1.) * d, (rows + 1.) * d
                    )],
                    details: json!({"capacity":capacity,"region":region,"face_mask":faces,"inscribed_square_mm":d}),
                    minimal: true,
                });
            }
        }
        None
    }

    /// Run after failure. None includes cases where no supported proof
    /// applies, even if the actual board is infeasible.
    pub fn unsat(&self) -> Option<Certificate> {
        if let Some(c) = self.side_unsat() {
            return Some(c);
        }
        let fixed = self
            .original()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| self.parts[*i].fixed)
            .collect::<Vec<_>>();
        for &(i, pose) in &fixed {
            if !self.component_ok(i, pose) {
                let p = &self.parts[i];
                return Some(Certificate {
                    kind: "fixed_constraint",
                    refs: vec![p.name.clone()],
                    reason: "The locked pose conflicts with a component constraint.".into(),
                    relaxations: vec![format!(
                        "Review {}'s required location, angle, side and region.",
                        p.name
                    )],
                    details: json!({"fixed":pose,"position_mm":self.part_constraints[i].pinned_xy,"region_bounds":self.region_bounds(i)}),
                    minimal: true,
                });
            }
            if let Some(z) = self.hard_zone(i) {
                let p = &self.parts[i];
                if z.union(p.rect.placed(pose)) != z {
                    return Some(Certificate {
                        kind: "fixed_zone",
                        refs: vec![p.name.clone()],
                        reason: "Fixed envelope extends beyond its hard zone.".into(),
                        relaxations: vec![format!(
                            "Expand the zone to contain {} or review its lock.",
                            p.name
                        )],
                        details: json!({"zone":z,"bounds":p.rect.placed(pose)}),
                        minimal: true,
                    });
                }
            }
        }
        let variants: Vec<_> = (0..self.parts.len()).map(|i| self.variants(i)).collect();
        for (i, v) in variants.iter().enumerate() {
            if !self.parts[i].fixed {
                if let Some(cert) = self.empty_domain(i, v, &fixed) {
                    return Some(cert);
                }
            }
        }
        for (index, l) in self.rules.iter().enumerate().filter(|(_, r)| r.hard) {
            let min = self.pair_bound(&variants, l.a, l.b);
            if min.is_finite() && min > l.max + EPS {
                let mut refs = vec![
                    self.parts[l.a.part].name.clone(),
                    self.parts[l.b.part].name.clone(),
                ];
                refs.dedup();
                let [a, b] = [&self.parts[l.a.part].name, &self.parts[l.b.part].name];
                return Some(Certificate {
                    kind: "proximity",
                    refs,
                    reason: format!("{a} and {b} cannot be closer than {min:.6} mm."),
                    relaxations: vec![format!("Raise the hard distance limit to at least {min:.6} mm or relax the endpoint constraints.")],
                    details: json!({"rule_index":index,"offsets":[l.a.offset,l.b.offset],"lower_bound_mm":min,"limit_mm":l.max}),
                    minimal: true,
                });
            }
        }
        let mut regions = vec![self.outline.bounds];
        for z in (0..self.parts.len())
            .flat_map(|i| [self.hard_zone(i), self.region_bounds(i)])
            .flatten()
        {
            if !regions.contains(&z) {
                regions.push(z);
            }
        }
        for r in regions {
            for faces in [1, 2, 3] {
                if let Some(cert) = self.area_proof(&variants, r, faces) {
                    return Some(cert);
                }
            }
        }
        // This check can catch e.g. two 6x6 squares on a 10x10 board,
        // where the area bound is silent. Fixed-vs-movable is handled by
        // empty_domain above.
        for (i, p) in self.parts.iter().enumerate().filter(|(_, p)| !p.fixed) {
            for (j, q) in self.parts[..i].iter().enumerate().filter(|(_, p)| !p.fixed) {
                // With two pinned origins the domain is finite. Enumerate
                // every angle and face, including far-side pad keepouts.
                if let (Some(xy), Some(other)) = (
                    self.part_constraints[i].pinned_xy,
                    self.part_constraints[j].pinned_xy,
                ) {
                    if variants[i].iter().all(|a| {
                        variants[j].iter().all(|b| {
                            self.conflict(
                                i,
                                Pose { xy, ..a.pose },
                                j,
                                Pose {
                                    xy: other,
                                    ..b.pose
                                },
                            )
                        })
                    }) {
                        return Some(Certificate {
                            kind:"packing",
                            refs:vec![q.name.clone(),p.name.clone()],
                            reason:"The pinned locations conflict for every permitted orientation and face.".into(),
                            relaxations:vec!["Move one pinned location or relax an angle or face restriction.".into()],
                            details:json!({"positions_mm":[other,xy],"combinations":variants[i].len()*variants[j].len(),"clearance_mm":self.clearance}),
                            minimal:true,
                        });
                    }
                    continue;
                }
                let inseparable = variants[i].iter().all(|a| {
                    variants[j].iter().all(|b| {
                        let forbidden = forbidden(b.body.grow(self.clearance), a.body);
                        let delta = Rect(b.origins.0 - a.origins.1, b.origins.1 - a.origins.0);
                        a.mask & b.mask != 0 && forbidden.union(delta) == forbidden
                    })
                });
                if inseparable {
                    return Some(Certificate {
                        kind: "packing",
                        refs: vec![q.name.clone(), p.name.clone()],
                        reason: "No permitted face and orientation combination separates these envelopes on either axis.".into(),
                        relaxations: vec!["Separate pinned positions, allow opposite faces or enlarge the usable width or height.".into()],
                        details: json!({
                            "board":self.outline.bounds,"sizes_mm":[q.rect.size(),p.rect.size()],
                            "clearance_mm":self.clearance,
                            "positions_mm":[self.part_constraints[j].pinned_xy,self.part_constraints[i].pinned_xy],
                            "regions":[self.region_bounds(j), self.region_bounds(i)]
                        }),
                        minimal: true,
                    });
                }
            }
        }
        None
    }
}

impl Board {
    /// Model face restrictions as parity edges from an extra F.Cu node.
    /// The two paths to a contradiction, minus their common prefix, form
    /// a simple cycle of odd parity. Every proper subset is a forest.
    pub fn side_unsat(&self) -> Option<Certificate> {
        let n = self.parts.len();
        let mut graph = vec![vec![]; n + 1];
        let mut edge = |a: usize, b: usize, opposite: bool| {
            graph[a].push((b, opposite));
            graph[b].push((a, opposite));
        };
        for (i, p) in self.parts.iter().enumerate() {
            let mut allowed = self.allowed_sides[i] & if p.fixed { p.side } else { 3 };
            for flip in [false, true] {
                let side = if flip { 3 - p.side } else { p.side };
                if allowed & side != 0 && self.allowed_q_mask_for_flip(i, flip) == 0 {
                    allowed &= !side;
                }
            }
            match allowed {
                0 => {
                    let mut cert = side_conflict(
                        vec![p.name.clone()],
                        "No permitted face and angle combination remains.".into(),
                    );
                    cert.relaxations.push(format!(
                        "Review {}'s orientation lock and allowed angles.",
                        p.name
                    ));
                    cert.minimal = true;
                    return Some(cert);
                }
                1 | 2 => edge(n, i, allowed == 2),
                _ => (),
            }
        }
        for link in &self.side_links {
            edge(link.a, link.b, !link.same);
        }
        let mut back = vec![None; n + 1];
        let mut parent: Vec<_> = (0..=n).collect();
        for root in (0..=n).rev() {
            if back[root].is_some() {
                continue;
            }
            back[root] = Some(false);
            let mut stack = vec![root];
            while let Some(i) = stack.pop() {
                for &(j, opposite) in &graph[i] {
                    let required = back[i].unwrap() ^ opposite;
                    match back[j] {
                        None => {
                            parent[j] = i;
                            back[j] = Some(required);
                            stack.push(j);
                        }
                        Some(v) if v != required => {
                            let path = |mut k: usize| {
                                let mut chain = vec![k];
                                while parent[k] != k {
                                    k = parent[k];
                                    chain.push(k);
                                }
                                chain
                            };
                            let mut a = path(i);
                            let mut b = path(j);
                            while a.len() > 1 && b.len() > 1 && a[a.len() - 2] == b[b.len() - 2] {
                                a.pop();
                                b.pop();
                            }
                            b.pop();
                            a.extend(b.into_iter().rev());
                            let name = |k: usize| {
                                if k == n {
                                    "F.Cu".into()
                                } else {
                                    self.parts[k].name.clone()
                                }
                            };
                            let refs = a.iter().copied().filter(|&k| k != n).map(name).collect();
                            let mut links: Vec<_> = a.windows(2).map(|w| {
                                json!({"a":name(w[0]),"b":name(w[1]),"same":back[w[0]]==back[w[1]]})
                            }).collect();
                            links.push(json!({"a":name(j),"b":name(i),"same":!opposite}));
                            let mut cert = side_conflict(
                                refs,
                                "Following the face requirements around the cycle reverses the starting face.".into(),
                            );
                            cert.details = json!({"cycle":links});
                            cert.minimal = true;
                            return Some(cert);
                        }
                        _ => (),
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(n: usize, size: f64, spec: Value) -> Board {
        let mut bytes =
            String::from(r#"(kicad_pcb (gr_rect (start 0 0)(end 10 10)(layer "Edge.Cuts"))"#);
        for i in 0..n {
            let h = size / 2.;
            let x = 2 + i * 3;
            bytes.push_str(&format!(
                r#"(footprint "test" (layer "F.Cu")(at {x} 5)
            (property "Reference" "R{i}")(fp_rect (start -{h} -{h})(end {h} {h})(layer "F.CrtYd"))
            (pad "1" smd rect (at 0 0)(size 0.2 0.2)(net "N")))"#
            ));
        }
        bytes.push(')');
        read(bytes.as_bytes(), serde_json::from_value(spec).unwrap()).unwrap()
    }

    #[test]
    fn shortest_area_prefix_and_packing_without_area_excess() {
        let cert = board(5, 6., json!({})).unsat().unwrap();
        assert_eq!(cert.kind, "area");
        assert_eq!(cert.refs.len(), 3);
        assert!(cert.minimal);
        let grid = board(5, 4., json!({})).unsat().unwrap();
        assert_eq!(grid.kind, "packing");
        assert_eq!(grid.refs.len(), 5);
        assert!(board(4, 4., json!({})).unsat().is_none());
        assert_eq!(board(2, 6., json!({})).unsat().unwrap().kind, "packing");
        assert!(board(2, 6., json!({"side":{"R1":"either"}}))
            .unsat()
            .is_none());
    }

    #[test]
    fn keepout_union_drops_redundant_constraint_and_respects_touching() {
        let mut b = board(
            1,
            2.,
            json!({"keepouts":[[[0,0],[4.1,10]],[[6,0],[10,10]],[[0,0],[1,1]]]}),
        );
        let cert = b.unsat().unwrap();
        assert_eq!(cert.kind, "empty_domain");
        assert_eq!(cert.details["blockers"].as_array().unwrap().len(), 2);
        assert!(cert.minimal);
        b.obstacles[0].r.1 .0 = 4.;
        assert!(b.unsat().is_none());
        b.obstacles[0].r.1 .0 = 5.;
        b.obstacles[0].mask = 2;
        assert!(b.unsat().is_none());
    }

    #[test]
    fn height_limit_applies_only_to_mounted_face_even_for_two_face_body() {
        let mut b = board(
            1,
            1.,
            json!({"height_zones":[{"rect":[[0,0],[10,10]],"side":"F","max_height":1.0}],
            "part_heights":{"R0":1.5}}),
        );
        b.parts[0].mask = 3;
        let cert = b.unsat().unwrap();
        assert_eq!(cert.details["blockers"], json!([{"height_zone":0}]));
        b.allowed_sides[0] = 3;
        assert!(b.unsat().is_none());
        b.allowed_sides[0] = 1;
        b.heights[0] = 1.;
        assert!(b.unsat().is_none());
    }

    #[test]
    fn moving_through_hole_blocks_fixed_part_on_far_face_after_y_mirror() {
        let mut b = board(
            2,
            1.,
            json!({"fixed":["R0"],"side":{"R1":"bottom_only"},
            "constraints":{"R1":{"lock_position":[2,7],"lock_orientation":true}}}),
        );
        b.parts[1].keepouts.push(Obstacle {
            mask: 2,
            r: Rect(P(-0.25, 1.75), P(0.25, 2.25)),
        });
        let mut u = Pose {
            xy: P(2., 7.),
            flip: true,
            ..Pose::default()
        };
        assert!(b.conflict(1, u, 0, b.original()[0]));
        let cert = b.unsat().unwrap();
        assert_eq!(cert.refs, ["R1", "R0"]);
        assert_eq!(cert.kind, "empty_domain");
        u.xy = P(2., 3.);
        b.part_constraints[1].pinned_xy = Some(u.xy);
        assert!(!b.conflict(1, u, 0, b.original()[0]));
        assert!(b.unsat().is_none());
    }

    #[test]
    fn hard_distance_uses_both_body_separation_and_fixed_pins() {
        let soft = board(2, 2., json!({"near":[["R0.1","R1.1",1,2]]}));
        assert!(soft.unsat().is_none());
        let mut b = board(2, 2., json!({"hard_near":[["R0.1","R1.1",1]]}));
        assert_eq!(b.unsat().unwrap().kind, "proximity");
        let poses = b.original();
        assert!(b.hard_site(0, poses[0], &poses, Some(&[true, false])));
        assert!(!b.hard_pass(&poses));
        b.rules[0].max = 2.;
        assert!(b.unsat().is_none());
        b.parts[0].fixed = true;
        b.parts[1].fixed = true;
        assert_eq!(b.unsat().unwrap().details["lower_bound_mm"], 3.);
        b.rules[0].max = 3.;
        assert!(b.hard_pass(&poses));
    }

    #[test]
    fn inherited_overhang_is_not_a_proof_but_new_targets_still_obey_edges() {
        let mut b = board(1, 12., json!({"lock_position":["R0"]}));
        let x = b.original();
        assert!(b.hard_pass(&x));
        assert!(b.unsat().is_none());
        b.part_constraints[0].pinned_xy = Some(P(5., 5.));
        assert!(!b.hard_pass(&[Pose::new(P(5., 5.), 0)]));
        assert_eq!(b.unsat().unwrap().kind, "component_domain");
    }

    #[test]
    fn in_bounds_pin_cannot_waive_required_area_clearance() {
        let b = board(
            1,
            2.,
            json!({"lock_position":["R0"],"lock_orientation":["R0"],
            "clearance":0.2,"allowed_area":{"R0":[0.9,3.9,3.1,6.1]}}),
        );
        assert!(!b.hard_pass(&b.original()));
        assert_eq!(b.unsat().unwrap().kind, "component_domain");
    }

    #[test]
    fn fully_pinned_proposals_are_checked_even_when_no_moves_remain() {
        let opts = SolveOptions {
            starts: 1,
            threads: Some(1),
            ..Default::default()
        };
        let b = board(
            2,
            1.,
            json!({"pin_position":{"R0":[4,5],"R1":[4,5]},
            "lock_orientation":["R0","R1"]}),
        );
        assert!(matches!(
            b.solve_with(&opts, None),
            SolveOutcome::Unsat { .. }
        ));
        let b = board(
            1,
            1.,
            json!({"lock_position":["R0"],"lock_orientation":["R0"],
            "keepouts":[[[1,4],[3,6]]]}),
        );
        assert!(matches!(
            b.solve_with(&opts, None),
            SolveOutcome::Unsat { .. }
        ));
    }

    #[test]
    fn pinned_pad_collision_requires_a_proof_for_unsat() {
        let mut b = board(
            2,
            1.,
            json!({
                "pin_position":{"R0":[4,5],"R1":[4,5]},
                "lock_orientation":["R0","R1"],"side":{"R1":"bottom_only"}
            }),
        );
        let opts = SolveOptions {
            starts: 1,
            threads: Some(1),
            ..Default::default()
        };
        assert!(matches!(
            b.solve_with(&opts, None),
            SolveOutcome::Solved { .. }
        ));
        // With both locations pinned even the far-side pad keepout can
        // be proven by finite enumeration. Disable proof to check status.
        let r = b.parts[1].rect;
        b.parts[0].keepouts.push(Obstacle { mask: 2, r });
        assert_eq!(b.unsat().unwrap().kind, "packing");
        assert!(matches!(
            b.solve_with(&opts, None),
            SolveOutcome::Unsat { .. }
        ));
        let opts = SolveOptions {
            check_unsat: false,
            ..opts
        };
        assert!(matches!(
            b.solve_with(&opts, None),
            SolveOutcome::Exhausted { .. }
        ));
    }

    #[test]
    fn immutable_pose_cannot_follow_an_explicit_target() {
        let b = board(
            1,
            1.,
            json!({"fixed":["R0"],"constraints":{"R0":{"lock_position":[7,5]}}}),
        );
        assert_eq!(b.unsat().unwrap().kind, "fixed_constraint");
        assert!(!b.hard_pass(&b.original()));
        let b = board(
            1,
            1.,
            json!({"fixed":["R0"],"constraints":{"R0":{"lock_orientation":90}}}),
        );
        assert_eq!(b.unsat().unwrap().kind, "fixed_constraint");
        let b = board(1, 1., json!({"constraints":{"R0":{"lock_position":[7,5]}}}));
        assert!(b.unsat().is_none());
        assert!(!b.hard_pass(&b.original()));
        assert!(!b.hard_site(0, b.original()[0], &b.original(), None));
        assert!(b.hard_pass(&[Pose {
            xy: P(7., 5.),
            ..Pose::default()
        }]));
    }

    #[test]
    fn pinned_sites_respect_position_rotation_and_side() {
        let mut b = board(
            2,
            2.,
            json!({"constraints":{
                "R0":{"lock_position":true,"lock_orientation":true},
                "R1":{"lock_position":[2,5],"allowed_orientations":[0,180]}
            }}),
        );
        assert_eq!(b.variants(0).len(), 1);
        assert_eq!(b.variants(1).len(), 2);
        assert_eq!(b.unsat().unwrap().kind, "packing");
        b.allowed_sides[1] = 3;
        assert!(b.unsat().is_none());
        let mut x = b.original();
        x[1].xy = x[0].xy;
        x[1].flip = true;
        assert!(b.hard_pass(&x));
        x[1].q = 1;
        assert!(!b.hard_pass(&x));
    }

    #[test]
    fn side_lock_and_angle_can_independently_eliminate_last_face() {
        let b = board(
            2,
            1.,
            json!({"allow_flip":true,"opposite_side":[["R0","R1"]],
                "constraints":{"R0":{"lock_side":true},"R1":{"lock_side":true}}}),
        );
        assert_eq!(b.unsat().unwrap().kind, "side_conflict");
        let b = board(
            1,
            1.,
            json!({"constraints":{"R0":{"lock_orientation":true,"allowed_orientations":[90]}}}),
        );
        assert!(b.unsat().is_some());
    }

    #[test]
    fn allowed_regions_detect_bounds_polygon_notches_and_occlusion() {
        for area in [
            json!([1, 1, 2, 5]),
            json!([1, 1, 3, 3]),
            json!([11, 11, 14, 14]),
            json!([[1, 1], [8, 1], [8, 2], [2, 2], [2, 8], [1, 8]]),
        ] {
            let b = board(1, 2., json!({"constraints":{"R0":{"allowed_area":area}}}));
            assert_eq!(b.unsat().unwrap().kind, "component_domain");
        }
        let b = board(
            1,
            2.,
            json!({"constraints":{"R0":{"region":[1,1,5,5]}},
            "keepouts":[[[1,1],[5,5]]]}),
        );
        assert_eq!(b.unsat().unwrap().kind, "empty_domain");
        let b = board(
            1,
            2.,
            json!({"constraints":{"R0":{"allowed_area":[[1,1],[9,1],[9,9],[1,9]]}}}),
        );
        assert!(b.unsat().is_none());
    }

    #[test]
    fn allowed_area_must_fit_clearance_as_well_as_the_body() {
        let mut b = board(
            1,
            2.,
            json!({"clearance":0.2,"allowed_area":{"R0":[1.,1.,3.25,3.25]}}),
        );
        assert_eq!(b.unsat().unwrap().kind, "component_domain");
        b.clearance = 0.1;
        assert!(b.unsat().is_none());
        assert!(b.inside(0, Pose::new(P(2.125, 2.125), 0)));
    }

    #[test]
    fn region_inside_a_board_cutout_has_no_site() {
        let mut b = board(
            1,
            1.,
            json!({"constraints":{"R0":{"allowed_area":[3,3,7,7]}}}),
        );
        let c = Rect(P(2., 2.), P(8., 8.)).corners();
        let mut edges = b.outline.edges.clone();
        edges.extend((0..4).map(|k| Line(c[k], c[(k + 1) % 4])));
        b.outline = Outline::new(edges, 0.).unwrap();
        assert_eq!(b.unsat().unwrap().kind, "component_domain");
    }

    #[test]
    fn soft_and_hard_cluster_zones() {
        let mut b = board(
            1,
            2.,
            json!({"clusters":{"group":{"parts":["R0"],"zone":[[3,3],[4,4]]}}}),
        );
        assert!(b.unsat().is_none());
        b.hard_zones[0] = true;
        assert_eq!(b.unsat().unwrap().kind, "cluster_domain");
        b.parts[0].fixed = true;
        assert_eq!(b.unsat().unwrap().kind, "fixed_zone");
    }

    #[test]
    fn face_proof_matches_enumeration_for_all_three_part_graphs() {
        let mut b = board(3, 1., json!({}));
        // Three face masks per node, and absent/same/opposite per edge.
        for mut code in 0..3usize.pow(6) {
            for mask in &mut b.allowed_sides {
                *mask = 1 + (code % 3) as u8;
                code /= 3;
            }
            b.side_links.clear();
            for (a, c) in [(0, 1), (1, 2), (2, 0)] {
                if code % 3 != 0 {
                    b.side_links.push(SideLink {
                        a,
                        b: c,
                        same: code % 3 == 1,
                        under_ic: false,
                    });
                }
                code /= 3;
            }
            let mut x = b.original();
            let feasible = (0..8).any(|bits| {
                for (i, pose) in x.iter_mut().enumerate() {
                    pose.flip = bits & (1 << i) != 0;
                }
                b.hard_pass(&x)
            });
            assert_eq!(b.side_unsat().is_none(), feasible);
        }
    }

    #[test]
    fn pair_lower_bound_never_exceeds_a_legal_pin_distance() {
        let mut b = board(2, 1., json!({"allow_flip":true,"clearance":0.15}));
        b.parts[0].rect = Rect(P(-1.2, -0.4), P(0.5, 0.7));
        b.parts[1].rect = Rect(P(-0.8, -0.3), P(1.2, 0.9));
        let pa = P(-0.9, 0.1);
        let pb = P(0.8, -0.1);
        let mut checked = 0;
        for a in b.variants(0) {
            for c in b.variants(1) {
                let bound = minimum_distance(a, c, pa, pb, b.clearance);
                for x in -4..=4 {
                    for y in -4..=4 {
                        let u = Pose {
                            xy: P(5., 5.),
                            ..a.pose
                        };
                        let v = Pose {
                            xy: P(5. + x as f64 * 0.65, 5. + y as f64 * 0.65),
                            ..c.pose
                        };
                        if a.mask & c.mask != 0
                            && b.parts[0]
                                .rect
                                .placed(u)
                                .grow(b.clearance)
                                .hits(b.parts[1].rect.placed(v))
                        {
                            continue;
                        }
                        assert!(bound <= u.at(pa).dist(v.at(pb)) + EPS);
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 3000);
    }

    #[test]
    fn parity_cycle_excludes_unrelated_parts() {
        let b = board(
            4,
            1.,
            json!({"allow_flip":true,"opposite_side":[["R0","R1"],["R1","R2"],["R2","R0"]]}),
        );
        let cert = b.unsat().unwrap();
        assert_eq!(cert.kind, "side_conflict");
        assert_eq!(cert.refs.len(), 3);
        assert_eq!(cert.details["cycle"].as_array().unwrap().len(), 3);
        assert!(!cert.refs.contains(&"R3".to_string()));
        assert!(!b.hard_pass(&b.original()));
    }

    #[test]
    fn fixed_violations_are_separate_from_movable_feasibility() {
        let b = board(2, 3.5, json!({"fixed":["R0","R1"]}));
        assert!(b.unsat().is_none());
        assert_eq!(b.strict_unsat().unwrap().kind, "fixed_conflict");
        let b = board(1, 1., json!({"fixed":["R0"],"keepouts":[[[1,4],[3,6]]]}));
        assert_eq!(b.strict_unsat().unwrap().kind, "fixed_keepout");
        assert!(b.unsat().is_none());
    }
}
