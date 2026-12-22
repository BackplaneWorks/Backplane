//! Deterministic placement engine. The public boundary is a board snapshot and
//! a validated spec in, scored absolute poses (or UNSAT certificate) out.
//! No file or IPC mutations.
pub mod geometry;
mod input;
mod legalize;
pub mod quality;
mod score;
pub mod side;
mod solve;
pub mod unsat;

use geometry::{Line, Outline, Rect};
pub use geometry::{Pose, P};
pub use input::read;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap as Map, BTreeSet};

/// Side policy for a component in `Spec.side`.
/// Backward compatible with `"F"` and `"B"`, plus full double-sided policies.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum SidePolicySpec {
    /// `"F"`, `"B"`, `"top_only"`, `"bottom_only"`, `"either"`, `"fixed_side"`.
    Simple(String),
    /// `{"same_side_as": "U1"}` or `{"opposite_side_of": "U1"}`.
    Relative(RelativeSideSpec),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RelativeSideSpec {
    SameSideAs(String),
    OppositeSideOf(String),
}

/// Side-specific keepout rectangle (`side`: `"F"`, `"B"`, or `"both"`).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct SideKeepoutSpec {
    pub rect: Rect,
    #[serde(default = "default_both_side")]
    pub side: String,
}

fn default_both_side() -> String {
    "both".to_owned()
}

/// Height-restricted zone on one or both sides (heights in mm).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct HeightZoneSpec {
    pub rect: Rect,
    #[serde(default = "default_both_side")]
    pub side: String,
    pub max_height: f64,
}

/// Explicit alignment group for passive arrays / rows / columns.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct AlignGroupSpec {
    pub parts: Vec<String>,
    /// Optional axis preference: `"row"` (align Y), `"col"` (align X), or `"auto"`.
    #[serde(default)]
    pub axis: Option<String>,
    /// Optional pitch in mm.
    #[serde(default)]
    pub pitch: Option<f64>,
    #[serde(default = "default_weight")]
    pub weight: f64,
}

/// Ordered bus specification (parts or pins arranged monotonically).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct BusSpec {
    pub name: String,
    pub parts: Vec<String>,
    #[serde(default = "default_weight")]
    pub weight: f64,
}

/// Critical electrical loop (crystal, buck converter, decap) to keep tight.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct LoopSpec {
    pub name: String,
    pub parts: Vec<String>,
    #[serde(default)]
    pub max_perimeter: Option<f64>,
    #[serde(default = "default_weight")]
    pub weight: f64,
}

fn default_weight() -> f64 {
    1.0
}

/// Position lock specification: `true` freezes current `(x, y)`, or `[x, y]` pins to a target coordinate.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum LockPositionSpec {
    Current(bool),
    At(P),
}

/// Orientation lock specification: `true` freezes current board angle, or an explicit angle in degrees.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum LockOrientationSpec {
    Current(bool),
    Degrees(f64),
}

/// Allowed placement region: `[x0, y0, x1, y1]`, `[[x0, y0], [x1, y1]]`, or polygon `[[x, y], ...]`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum AreaSpec {
    Box4([f64; 4]),
    Rect2(Rect),
    Polygon(Vec<P>),
}

/// Per-component composable placement constraints (location, orientation, area, side).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct PartConstraintSpec {
    pub lock_position: Option<LockPositionSpec>,
    pub lock_orientation: Option<LockOrientationSpec>,
    pub allowed_orientations: Option<Vec<f64>>,
    #[serde(alias = "region")]
    pub allowed_area: Option<AreaSpec>,
    pub lock_side: bool,
    pub side: Option<SidePolicySpec>,
}

fn signed_area2(a: P, b: P, c: P) -> f64 {
    let u = b - a;
    let v = c - a;
    u.0 * v.1 - u.1 * v.0
}

fn segs_touch(Line(a, b): Line, Line(c, d): Line) -> bool {
    let gap = Rect::new(a, b).penetration(Rect::new(c, d));
    gap.0 >= 0.
        && gap.1 >= 0.
        && signed_area2(a, b, c) * signed_area2(a, b, d) <= 0.
        && signed_area2(c, d, a) * signed_area2(c, d, b) <= 0.
}

/// Compiled allowed placement area for a component (rectangle or closed polygon).
#[derive(Debug, Serialize)]
pub(crate) enum AllowedArea {
    Rect(Rect),
    Polygon(Outline),
}

impl AllowedArea {
    pub(crate) fn from_spec(spec: AreaSpec) -> Result<Self, String> {
        match spec {
            AreaSpec::Box4([x0, y0, x1, y1]) => {
                if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
                    return Err("non-finite allowed_area coordinates".into());
                }
                let r = Rect::new(P(x0, y0), P(x1, y1));
                if !valid(r) {
                    return Err("degenerate allowed_area rectangle".into());
                }
                Ok(Self::Rect(r))
            }
            AreaSpec::Rect2(r) => {
                if ![r.0 .0, r.0 .1, r.1 .0, r.1 .1].iter().all(|v| v.is_finite()) {
                    return Err("non-finite allowed_area coordinates".into());
                }
                let r = Rect::new(r.0, r.1);
                if !valid(r) {
                    return Err("degenerate allowed_area rectangle".into());
                }
                Ok(Self::Rect(r))
            }
            AreaSpec::Polygon(mut pts) => {
                if pts.len() > 1 && pts.last() == pts.first() {
                    pts.pop();
                }
                let n = pts.len();
                if n < 3 || pts.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
                    return Err("allowed_area polygon needs at least 3 finite vertices".into());
                }
                let mut edges = Vec::with_capacity(n);
                let mut twice_area = 0.0;
                for i in 0..n {
                    let a = pts[i];
                    let b = pts[(i + 1) % n];
                    let c = pts[(i + 2) % n];
                    if a.dist(b) < 1e-5
                        || (signed_area2(a, b, c) == 0.0
                            && (a - b).sq() + (c - b).sq() > (a - c).sq())
                    {
                        return Err("duplicate vertex or retraced edge in allowed_area polygon".into());
                    }
                    let edge = Line(a, b);
                    for (j, &prev) in edges.iter().enumerate() {
                        if j + 1 != i && !(i == n - 1 && j == 0) && segs_touch(prev, edge) {
                            return Err("allowed_area polygon must not intersect itself".into());
                        }
                    }
                    edges.push(edge);
                    twice_area += signed_area2(pts[0], a, b);
                }
                if twice_area == 0.0 || !twice_area.is_finite() {
                    return Err("degenerate allowed_area polygon area".into());
                }
                Ok(Self::Polygon(Outline::new(edges, 0.0)?))
            }
        }
    }

    pub(crate) fn bounds(&self) -> Rect {
        match self {
            Self::Rect(r) => *r,
            Self::Polygon(o) => o.bounds,
        }
    }

    /// Strict interior containment (matching `Outline::contains` 1e-7 margin).
    pub(crate) fn contains(&self, r: Rect) -> bool {
        match self {
            Self::Rect(outer) => {
                r.0 .0 >= outer.0 .0 + 1e-7
                    && r.0 .1 >= outer.0 .1 + 1e-7
                    && r.1 .0 <= outer.1 .0 - 1e-7
                    && r.1 .1 <= outer.1 .1 - 1e-7
            }
            Self::Polygon(o) => o.contains(r),
        }
    }

    pub(crate) fn nearest(&self, p: P) -> P {
        self.bounds().nearest(p)
    }

    pub(crate) fn area(&self) -> f64 {
        match self {
            Self::Rect(r) => {
                let s = r.size();
                (s.0 * s.1).max(0.0)
            }
            Self::Polygon(o) => {
                let mut twice = 0.0;
                for &Line(a, b) in &o.edges {
                    twice += a.0 * b.1 - b.0 * a.1;
                }
                (twice * 0.5).abs()
            }
        }
    }
}

/// Compiled per-component lock and region constraints.
#[derive(Debug, Serialize)]
pub(crate) struct PartConstraint {
    /// If `Some(xy)`, part `(x, y)` is frozen at `xy` (independent of rotation/side).
    pub pinned_xy: Option<P>,
    /// Bitmask of allowed quarter-turns `q in 0..4` (`1 << q`) when unflipped.
    pub allowed_q_mask: u8,
    /// Bitmask of allowed quarter-turns `q in 0..4` (`1 << q`) when flipped (opposite side).
    pub allowed_q_mask_flipped: u8,
    /// Hard per-component allowed placement region (rectangle or polygon).
    pub allowed_area: Option<AllowedArea>,
}

impl Default for PartConstraint {
    fn default() -> Self {
        Self {
            pinned_xy: None,
            allowed_q_mask: 0b1111,
            allowed_q_mask_flipped: 0b1111,
            allowed_area: None,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Spec {
    pub fixed: Vec<String>,
    pub power: Vec<String>,
    pub side: Map<String, SidePolicySpec>,
    pub constraints: Map<String, PartConstraintSpec>,
    pub lock_position: Vec<String>,
    pub pin_position: Map<String, P>,
    pub lock_orientation: Vec<String>,
    pub allowed_orientations: Map<String, Vec<f64>>,
    #[serde(alias = "regions")]
    pub allowed_area: Map<String, AreaSpec>,
    pub lock_side: Vec<String>,
    pub keepouts: Vec<Rect>,
    pub side_keepouts: Vec<SideKeepoutSpec>,
    pub height_zones: Vec<HeightZoneSpec>,
    pub part_heights: Map<String, f64>,
    pub same_side: Vec<[String; 2]>,
    pub opposite_side: Vec<[String; 2]>,
    /// Under-IC decaps: maps decap ref (or `ref.pad`) to IC ref (or `ref.pad`).
    pub under_ic: Map<String, String>,
    pub allow_flip: bool,
    pub two_sided_cost: f64,
    pub clearance: f64,
    pub clusters: Map<String, Cluster>,
    pub flow: Vec<[String; 2]>,
    pub nets: Map<String, [f64; 2]>,
    pub decaps: Map<String, String>,
    pub hard_decaps: bool,
    pub near: Vec<(String, String, f64, f64)>,
    pub hard_near: Vec<(String, String, f64)>,
    pub pairs: Vec<[String; 4]>,
    pub grid: Option<f64>,
    pub align: Vec<AlignGroupSpec>,
    pub buses: Vec<BusSpec>,
    pub loops: Vec<LoopSpec>,
    /// Weights of the layout-quality terms: rows, return paths, escape channels.
    pub quality: quality::Weights,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cluster {
    pub parts: Vec<String>,
    #[serde(default)]
    pub zone: Option<Rect>,
    #[serde(default)]
    pub hard_zone: bool,
}

/// Solver execution options (deterministic across thread counts).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SolveOptions {
    pub seed: u64,
    pub starts: usize,
    /// `None` uses Rayon's default pool; `Some(n)` runs on an `n`-thread pool.
    pub threads: Option<usize>,
    /// Multiplier for SA step budgets (default `1.0`).
    pub budget_scale: f64,
    /// Run UNSAT pre-check before searching and on failure (default `true`).
    pub check_unsat: bool,
}

impl Default for SolveOptions {
    fn default() -> Self {
        Self {
            seed: 0,
            starts: 4,
            threads: None,
            budget_scale: 1.0,
            check_unsat: true,
        }
    }
}

/// Progress event emitted at phase boundaries / batches for Wing 2 monitoring.
#[derive(Clone, Debug)]
pub struct SolveEvent<'a> {
    pub phase: &'static str,
    pub start_id: usize,
    pub step: usize,
    pub total: usize,
    pub temperature: Option<f64>,
    pub cost: Option<f64>,
    pub poses: Option<&'a [Pose]>,
}

/// Thread-safe observer hook for live monitoring and cancellation (Wing 2).
pub trait SolveObserver: Sync {
    /// Return `Err(reason)` to cancel the solve.
    fn poll(&self) -> Result<(), String> {
        Ok(())
    }
    /// Called at phase boundaries or coarse batches (never inside the inner SA hot loop).
    fn on_event(&self, board: &Board, event: SolveEvent<'_>) -> Result<(), String>;
}

/// Typed outcome distinguishing solved, proven UNSAT, search exhaustion, and cancellation.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SolveOutcome {
    Solved {
        poses: Vec<Pose>,
        cost: f64,
        start_id: usize,
        threads_used: usize,
    },
    Unsat {
        certificate: unsat::Certificate,
    },
    Exhausted {
        reason: String,
        failed_ref: Option<String>,
        best_partial: Option<Vec<Pose>>,
        starts_tried: usize,
        threads_used: usize,
    },
    Cancelled {
        reason: String,
    },
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct HeightZone {
    pub r: Rect,
    pub mask: u8,
    pub max_height: f64,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct SideLink {
    pub a: usize,
    pub b: usize,
    pub same: bool,
    pub under_ic: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct AlignGroup {
    pub parts: Vec<usize>,
    pub axis: Option<String>,
    pub pitch: Option<f64>,
    pub weight: f64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Bus {
    pub name: String,
    pub parts: Vec<usize>,
    pub weight: f64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct CriticalLoop {
    pub name: String,
    pub parts: Vec<usize>,
    pub max_perimeter: Option<f64>,
    pub weight: f64,
}

#[derive(Serialize)]
pub(crate) struct Pad {
    pub id: String,
    pub net: String,
    pub offset: P,
}
#[derive(Clone, Copy, Serialize)]
pub(crate) struct Obstacle {
    pub r: Rect,
    pub mask: u8,
}
#[derive(Serialize)]
pub(crate) struct Part {
    #[serde(skip)]
    pub uuid: String,
    pub name: String,
    pub xy: P,
    pub angle: f64,
    pub side: u8,
    pub mask: u8,
    pub fixed: bool,
    pub rect: Rect,
    pub fallback: bool,
    pub pads: Vec<Pad>,
    pub keepouts: Vec<Obstacle>,
    pub power: bool,
    pub zone: Option<Rect>,
    pub anchor: Option<P>,
    #[serde(skip)]
    pub nets: Vec<usize>,
    #[serde(skip)]
    pub rules: Vec<usize>,
}
#[derive(Clone, Copy)]
pub(crate) struct Pin {
    pub part: usize,
    pub offset: P,
}
impl Pin {
    pub(crate) fn at(self, x: &[Pose]) -> P {
        x[self.part].at(self.offset)
    }
}
pub(crate) struct Net {
    pub pins: Vec<Pin>,
    pub width: f64,
    pub weight: f64,
}
pub(crate) struct Rule {
    pub a: Pin,
    pub b: Pin,
    pub max: f64,
    pub weight: f64,
    pub hard: bool,
    pub mate: Option<(Pin, Pin)>,
    pub decap: Option<(String, String)>,
}
pub struct Board {
    pub(crate) ignored_copper: Map<String, usize>,
    pub(crate) parts: Vec<Part>,
    /// Per-part lock and region constraints (position, orientation, allowed area).
    pub(crate) part_constraints: Vec<PartConstraint>,
    /// Bitmask of allowed placement sides per part: `1` = F.Cu, `2` = B.Cu, `3` = either.
    pub(crate) allowed_sides: Vec<u8>,
    /// Component heights in mm per part (0.0 if unspecified).
    pub(crate) heights: Vec<f64>,
    /// Whether `parts[i].zone` is a hard feasibility constraint (for UNSAT proofs).
    pub(crate) hard_zones: Vec<bool>,
    pub(crate) outline: Outline,
    pub(crate) obstacles: Vec<Obstacle>,
    pub(crate) height_zones: Vec<HeightZone>,
    pub(crate) side_links: Vec<SideLink>,
    pub(crate) two_sided_cost: f64,
    pub(crate) clearance: f64,
    pub(crate) grid: Option<f64>,
    pub(crate) nets: Vec<Net>,
    pub(crate) rules: Vec<Rule>,
    pub(crate) align_groups: Vec<AlignGroup>,
    pub(crate) buses: Vec<Bus>,
    pub(crate) loops: Vec<CriticalLoop>,
    pub(crate) quality_weights: quality::Weights,
    pub(crate) quality: std::sync::OnceLock<quality::Quality>,
}

fn valid(r: Rect) -> bool {
    r.size().0 > 0. && r.size().1 > 0.
}

fn parse_side_mask(s: &str) -> Result<u8, String> {
    match s {
        "F" | "F.Cu" | "top" | "top_only" => Ok(1),
        "B" | "B.Cu" | "bottom" | "bottom_only" => Ok(2),
        "both" | "either" | "*.Cu" | "F&B.Cu" => Ok(3),
        _ => Err(format!("invalid side specifier {s}")),
    }
}

/// Saved footprint identity and pose for clients applying a solution to a live document.
pub struct InputFootprint<'a> {
    pub name: &'a str,
    pub uuid: &'a str,
    pub xy: P,
    pub angle: f64,
    pub bottom: bool,
    pub fixed: bool,
}

impl Board {
    /// Ordered like the poses returned by the solver.
    pub fn footprints(&self) -> impl Iterator<Item = InputFootprint<'_>> {
        self.parts.iter().map(|p| InputFootprint {
            name: &p.name,
            uuid: &p.uuid,
            xy: p.xy,
            angle: p.angle,
            bottom: p.side == 2,
            fixed: p.fixed,
        })
    }

    /// Existing routes, pours and copper graphics outside the solver's obstacle model.
    pub fn ignored_copper(&self) -> &Map<String, usize> {
        &self.ignored_copper
    }

    fn compile(
        mut parts: Vec<Part>,
        outline: Outline,
        mut obstacles: Vec<Obstacle>,
        s: Spec,
    ) -> Result<Self, String> {
        let mut ids = Map::new();
        let mut pads = Map::new();
        let mut nets: Map<String, Vec<Pin>> = Map::new();
        for (i, p) in parts.iter().enumerate() {
            if p.name.is_empty() || ids.insert(p.name.clone(), i).is_some() {
                return Err(format!("missing or duplicate reference {}", p.name));
            }
            for pad in &p.pads {
                let pin = Pin {
                    part: i,
                    offset: pad.offset,
                };
                let key = format!("{}.{}", p.name, pad.id);
                pads.entry(key)
                    .and_modify(|v| *v = None)
                    .or_insert(Some((pin, pad.net.clone())));
                if !pad.net.is_empty() {
                    nets.entry(pad.net.clone()).or_default().push(pin)
                }
            }
        }
        if parts.is_empty() || s.clearance < 0. {
            return Err("empty board or negative clearance".into());
        }
        if s.two_sided_cost < 0. {
            return Err("negative two_sided_cost".into());
        }
        if let Some(g) = s.grid {
            if !g.is_finite() || g <= 0. {
                return Err("invalid grid spacing".into());
            }
        }
        let id = |r: &String| {
            ids.get(r)
                .copied()
                .ok_or_else(|| format!("unknown reference {r}"))
        };
        for r in &s.fixed {
            parts[id(r)?].fixed = true;
        }
        for r in &s.power {
            parts[id(r)?].power = true;
        }
        let mut heights = vec![0.0; parts.len()];
        for (r, h) in &s.part_heights {
            if !h.is_finite() || *h < 0. {
                return Err(format!("invalid height for {r}"));
            }
            heights[id(r)?] = *h;
        }
        // Default allowed sides: keep original side unless allow_flip is enabled.
        let mut allowed_sides: Vec<u8> = parts
            .iter()
            .map(|p| if s.allow_flip && !p.fixed { 3 } else { p.side })
            .collect();
        let mut side_explicit = vec![false; parts.len()];
        let mut side_links = vec![];
        let set_or_intersect_side =
            |idx: usize, mask: u8, allowed_sides: &mut [u8], side_explicit: &mut [bool]| {
                if side_explicit[idx] {
                    allowed_sides[idx] &= mask;
                } else {
                    allowed_sides[idx] = mask;
                    side_explicit[idx] = true;
                }
            };
        let apply_side_policy = |idx: usize,
                                 r: &str,
                                 policy: SidePolicySpec,
                                 allowed_sides: &mut [u8],
                                 side_explicit: &mut [bool],
                                 side_links: &mut Vec<SideLink>|
         -> Result<(), String> {
            match policy {
                SidePolicySpec::Simple(ref tag) => match tag.as_str() {
                    "F" | "top_only" => {
                        if parts[idx].fixed && parts[idx].side != 1 {
                            return Err(format!("{r} must already be on F"));
                        }
                        if tag == "F" && parts[idx].side != 1 && !s.allow_flip {
                            return Err(format!("{r} must already be on F"));
                        }
                        set_or_intersect_side(idx, 1, allowed_sides, side_explicit);
                    }
                    "B" | "bottom_only" => {
                        if parts[idx].fixed && parts[idx].side != 2 {
                            return Err(format!("{r} must already be on B"));
                        }
                        if tag == "B" && parts[idx].side != 2 && !s.allow_flip {
                            return Err(format!("{r} must already be on B"));
                        }
                        set_or_intersect_side(idx, 2, allowed_sides, side_explicit);
                    }
                    "either" => {
                        let m = if parts[idx].fixed {
                            parts[idx].side
                        } else {
                            3
                        };
                        set_or_intersect_side(idx, m, allowed_sides, side_explicit);
                    }
                    "fixed_side" => {
                        set_or_intersect_side(idx, parts[idx].side, allowed_sides, side_explicit);
                    }
                    other => return Err(format!("invalid side policy {other} for {r}")),
                },
                SidePolicySpec::Relative(RelativeSideSpec::SameSideAs(ref target)) => {
                    let b = id(target)?;
                    if idx == b {
                        return Err(format!("{r} cannot reference itself in same_side_as"));
                    }
                    side_links.push(SideLink {
                        a: idx,
                        b,
                        same: true,
                        under_ic: false,
                    });
                }
                SidePolicySpec::Relative(RelativeSideSpec::OppositeSideOf(ref target)) => {
                    let b = id(target)?;
                    if idx == b {
                        return Err(format!("{r} cannot reference itself in opposite_side_of"));
                    }
                    side_links.push(SideLink {
                        a: idx,
                        b,
                        same: false,
                        under_ic: false,
                    });
                }
            }
            Ok(())
        };
        for (r, policy) in s.side {
            let idx = id(&r)?;
            apply_side_policy(
                idx,
                &r,
                policy,
                &mut allowed_sides,
                &mut side_explicit,
                &mut side_links,
            )?;
        }
        // Per-component lock and region constraints (composable & independent).
        let mut part_constraints: Vec<PartConstraint> = parts
            .iter()
            .map(|p| {
                if p.fixed {
                    PartConstraint {
                        pinned_xy: Some(p.xy),
                        allowed_q_mask: 1 << 0,
                        allowed_q_mask_flipped: 0,
                        allowed_area: None,
                    }
                } else {
                    PartConstraint::default()
                }
            })
            .collect();
        // KiCad flip mirrors X about footprint origin (angle -> -angle mod 360) before adding 90*q.
        let orientations_masks = |base_angle: f64, angles: &[f64]| -> Result<(u8, u8), String> {
            if angles.iter().any(|a| !a.is_finite()) {
                return Err("non-finite angle in allowed_orientations".into());
            }
            let matches_any = |rot: f64| {
                angles.iter().any(|&deg| {
                    let target = deg.rem_euclid(360.0);
                    let d = (rot - target).abs().min(360.0 - (rot - target).abs());
                    d < 1e-3
                })
            };
            let mut unflipped = 0u8;
            let mut flipped = 0u8;
            for q in 0..4u8 {
                let rot_u = (base_angle + 90.0 * q as f64).rem_euclid(360.0);
                if matches_any(rot_u) {
                    unflipped |= 1 << q;
                }
                let rot_f = (-base_angle + 90.0 * q as f64).rem_euclid(360.0);
                if matches_any(rot_f) {
                    flipped |= 1 << q;
                }
            }
            Ok((unflipped, flipped))
        };
        for r in &s.lock_position {
            let idx = id(r)?;
            part_constraints[idx].pinned_xy = Some(parts[idx].xy);
        }
        for (r, xy) in &s.pin_position {
            if !xy.0.is_finite() || !xy.1.is_finite() {
                return Err(format!("non-finite pin_position for {r}"));
            }
            let idx = id(r)?;
            part_constraints[idx].pinned_xy = Some(*xy);
        }
        for r in &s.lock_orientation {
            let idx = id(r)?;
            let (u, f) = orientations_masks(parts[idx].angle, &[parts[idx].angle])?;
            part_constraints[idx].allowed_q_mask &= u;
            part_constraints[idx].allowed_q_mask_flipped &= f;
        }
        for (r, angles) in &s.allowed_orientations {
            let idx = id(r)?;
            let (u, f) = orientations_masks(parts[idx].angle, angles)?;
            part_constraints[idx].allowed_q_mask &= u;
            part_constraints[idx].allowed_q_mask_flipped &= f;
        }
        for (r, area) in s.allowed_area {
            let idx = id(&r)?;
            part_constraints[idx].allowed_area = Some(AllowedArea::from_spec(area)?);
        }
        for r in &s.lock_side {
            let idx = id(r)?;
            set_or_intersect_side(idx, parts[idx].side, &mut allowed_sides, &mut side_explicit);
        }
        for (r, c) in s.constraints {
            let idx = id(&r)?;
            if let Some(lp) = c.lock_position {
                match lp {
                    LockPositionSpec::Current(true) => {
                        part_constraints[idx].pinned_xy = Some(parts[idx].xy);
                    }
                    LockPositionSpec::Current(false) => {}
                    LockPositionSpec::At(xy) => {
                        if !xy.0.is_finite() || !xy.1.is_finite() {
                            return Err(format!("non-finite lock_position for {r}"));
                        }
                        part_constraints[idx].pinned_xy = Some(xy);
                    }
                }
            }
            if let Some(lo) = c.lock_orientation {
                match lo {
                    LockOrientationSpec::Current(true) => {
                        let (u, f) = orientations_masks(parts[idx].angle, &[parts[idx].angle])?;
                        part_constraints[idx].allowed_q_mask &= u;
                        part_constraints[idx].allowed_q_mask_flipped &= f;
                    }
                    LockOrientationSpec::Current(false) => {}
                    LockOrientationSpec::Degrees(deg) => {
                        let (u, f) = orientations_masks(parts[idx].angle, &[deg])?;
                        part_constraints[idx].allowed_q_mask &= u;
                        part_constraints[idx].allowed_q_mask_flipped &= f;
                    }
                }
            }
            if let Some(ref angles) = c.allowed_orientations {
                let (u, f) = orientations_masks(parts[idx].angle, angles)?;
                part_constraints[idx].allowed_q_mask &= u;
                part_constraints[idx].allowed_q_mask_flipped &= f;
            }
            if let Some(area) = c.allowed_area {
                part_constraints[idx].allowed_area = Some(AllowedArea::from_spec(area)?);
            }
            if c.lock_side {
                set_or_intersect_side(idx, parts[idx].side, &mut allowed_sides, &mut side_explicit);
            }
            if let Some(policy) = c.side {
                apply_side_policy(
                    idx,
                    &r,
                    policy,
                    &mut allowed_sides,
                    &mut side_explicit,
                    &mut side_links,
                )?;
            }
        }
        for [a, b] in &s.same_side {
            let i = id(a)?;
            let j = id(b)?;
            if i == j {
                return Err(format!("self same_side link on {a}"));
            }
            side_links.push(SideLink {
                a: i,
                b: j,
                same: true,
                under_ic: false,
            });
        }
        for [a, b] in &s.opposite_side {
            let i = id(a)?;
            let j = id(b)?;
            if i == j {
                return Err(format!("self opposite_side link on {a}"));
            }
            side_links.push(SideLink {
                a: i,
                b: j,
                same: false,
                under_ic: false,
            });
        }
        for (cap, ic) in &s.under_ic {
            let cap_ref = cap.split('.').next().unwrap_or(cap).to_owned();
            let ic_ref = ic.split('.').next().unwrap_or(ic).to_owned();
            let i = id(&cap_ref)?;
            let j = id(&ic_ref)?;
            if i == j {
                return Err(format!("self under_ic link on {cap}"));
            }
            if !side_explicit[i] && !parts[i].fixed {
                allowed_sides[i] = 3;
            }
            side_links.push(SideLink {
                a: i,
                b: j,
                same: false,
                under_ic: true,
            });
        }
        for r in s.keepouts {
            if !valid(r) {
                return Err("invalid keepout".into());
            }
            obstacles.push(Obstacle { mask: 3, r });
        }
        for k in s.side_keepouts {
            if !valid(k.rect) {
                return Err("invalid side_keepout".into());
            }
            obstacles.push(Obstacle {
                mask: parse_side_mask(&k.side)?,
                r: k.rect,
            });
        }
        let mut height_zones = vec![];
        for hz in s.height_zones {
            if !valid(hz.rect) || !hz.max_height.is_finite() || hz.max_height < 0. {
                return Err("invalid height_zone".into());
            }
            height_zones.push(HeightZone {
                r: hz.rect,
                mask: parse_side_mask(&hz.side)?,
                max_height: hz.max_height,
            });
        }
        // Longest-path ranks separate stages. Branches at the same rank share
        // the long axis, with independent transverse lanes or explicit zones.
        let mut rank = Map::new();
        for [a, b] in &s.flow {
            if !s.clusters.contains_key(a) || !s.clusters.contains_key(b) {
                return Err(format!("unknown flow {a} -> {b}"));
            }
        }
        while rank.len() < s.clusters.len() {
            let count = rank.len();
            for name in s.clusters.keys() {
                if rank.contains_key(name) {
                    continue;
                }
                let mut depth = 0usize;
                let mut ready = true;
                for [a, b] in &s.flow {
                    if name == b {
                        if let Some(&d) = rank.get(a) {
                            depth = depth.max(d + 1)
                        } else {
                            ready = false
                        }
                    }
                }
                if ready {
                    rank.insert(name.clone(), depth);
                }
            }
            if rank.len() == count {
                return Err("cyclic flow".into());
            }
        }
        let levels = rank.values().max().copied().unwrap_or(0) + 1;
        let mut hard_zones = vec![false; parts.len()];
        let mut lanes = vec![0; levels];
        let mut seen = BTreeSet::new();
        for (name, c) in s.clusters {
            if c.zone.is_some_and(|z| !valid(z)) {
                return Err(format!("invalid zone {name}"));
            }
            let d = rank[&name];
            lanes[d] += 1;
            let u = (d as f64 + 0.5) / levels as f64;
            let v = lanes[d] as f64 / (1 + rank.values().filter(|&&r| r == d).count()) as f64;
            let size = outline.bounds.size();
            let (x, y) = if size.0 > size.1 { (u, v) } else { (v, u) };
            let target = outline.bounds.0 + P(x * size.0, y * size.1);
            // Explicit zones override the generic lane. A fixed cluster member
            // also gives the group a physical anchor on the actual connector.
            let members = c.parts.iter().map(id).collect::<Result<Vec<_>, _>>()?;
            let fixed = Rect::bounds(
                members
                    .iter()
                    .filter(|&&i| parts[i].fixed)
                    .map(|&i| parts[i].xy),
            );
            let anchor = if let Some(zone) = c.zone {
                zone.center() * 0.8 + zone.nearest(target) * 0.2
            } else {
                fixed.map_or(target, Rect::center)
            };
            for i in members {
                if !seen.insert(i) {
                    return Err(format!("multiple clusters for {}", parts[i].name));
                }
                parts[i].anchor = Some(anchor);
                parts[i].zone = c.zone;
                hard_zones[i] = c.hard_zone && c.zone.is_some();
            }
        }
        for key in s.nets.keys() {
            if !nets.contains_key(key) {
                return Err(format!("unknown net {key}"));
            }
        }
        let mut signals = vec![];
        for (name, pins) in nets {
            let [width, weight] = s.nets.get(&name).copied().unwrap_or([0.15, 1.]);
            if width <= 0. || weight < 0. {
                return Err(format!("bad width/weight {name}"));
            }
            if !pins.iter().any(|p| p.part != pins[0].part) {
                continue;
            }
            for pin in &pins {
                let ids = &mut parts[pin.part].nets;
                if ids.last() != Some(&signals.len()) {
                    ids.push(signals.len())
                }
            }
            signals.push(Net {
                pins,
                width,
                weight,
            });
        }
        let link = |a: &str, b: &str| -> Result<(Pin, Pin), String> {
            let get = |key: &str| {
                pads.get(key)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| format!("missing or ambiguous pad {key}"))
            };
            let (i, n) = get(a)?;
            let (j, m) = get(b)?;
            if n != m || n.is_empty() || i.part == j.part {
                return Err(format!("invalid connection {a} to {b}"));
            }
            Ok((*i, *j))
        };
        let mut rules = vec![];
        for (from, to) in s.decaps {
            let (a, b) = link(&from, &to)?;
            rules.push(Rule {
                a,
                b,
                max: 2.,
                weight: 2.,
                hard: s.hard_decaps,
                mate: None,
                decap: Some((from, to)),
            })
        }
        for (from, to, max, weight) in s.near {
            if max < 0. || weight <= 0. {
                return Err("bad proximity parameters".into());
            }
            let (a, b) = link(&from, &to)?;
            rules.push(Rule {
                a,
                b,
                max,
                weight,
                hard: false,
                mate: None,
                decap: None,
            })
        }
        for (from, to, max) in s.hard_near {
            if max < 0. {
                return Err("bad hard_near parameters".into());
            }
            let (a, b) = link(&from, &to)?;
            rules.push(Rule {
                a,
                b,
                max,
                weight: 4.,
                hard: true,
                mate: None,
                decap: None,
            })
        }
        for [p, q, r, t] in s.pairs {
            let (a, b) = link(&p, &q)?;
            rules.push(Rule {
                a,
                b,
                max: 0.,
                weight: 1.,
                hard: false,
                mate: Some(link(&r, &t)?),
                decap: None,
            })
        }
        for (k, r) in rules.iter().enumerate() {
            let (u, v) = r.mate.unwrap_or((r.a, r.b));
            for pin in [r.a, r.b, u, v] {
                let ids = &mut parts[pin.part].rules;
                if ids.last() != Some(&k) {
                    ids.push(k)
                }
            }
        }
        let mut align_groups = vec![];
        for g in s.align {
            if g.weight < 0. || g.pitch.is_some_and(|p| !p.is_finite() || p <= 0.) {
                return Err("invalid align group parameters".into());
            }
            let members = g.parts.iter().map(id).collect::<Result<Vec<_>, _>>()?;
            if members.len() >= 2 {
                align_groups.push(AlignGroup {
                    parts: members,
                    axis: g.axis,
                    pitch: g.pitch,
                    weight: g.weight,
                });
            }
        }
        let mut buses = vec![];
        for b in s.buses {
            if b.weight < 0. {
                return Err(format!("invalid bus weight {}", b.name));
            }
            let members = b.parts.iter().map(id).collect::<Result<Vec<_>, _>>()?;
            if members.len() >= 2 {
                buses.push(Bus {
                    name: b.name,
                    parts: members,
                    weight: b.weight,
                });
            }
        }
        let mut loops = vec![];
        for lp in s.loops {
            if lp.weight < 0. || lp.max_perimeter.is_some_and(|m| !m.is_finite() || m <= 0.) {
                return Err(format!("invalid loop parameters {}", lp.name));
            }
            let members = lp.parts.iter().map(id).collect::<Result<Vec<_>, _>>()?;
            if members.len() >= 2 {
                loops.push(CriticalLoop {
                    name: lp.name,
                    parts: members,
                    max_perimeter: lp.max_perimeter,
                    weight: lp.weight,
                });
            }
        }
        Ok(Self {
            ignored_copper: Map::new(),
            parts,
            part_constraints,
            allowed_sides,
            heights,
            hard_zones,
            outline,
            obstacles,
            height_zones,
            side_links,
            two_sided_cost: s.two_sided_cost,
            clearance: s.clearance,
            grid: s.grid,
            nets: signals,
            rules,
            align_groups,
            buses,
            loops,
            quality_weights: s.quality,
            quality: Default::default(),
        })
    }
    /// Stable reference order, shared by solve and score.
    pub fn original(&self) -> Vec<Pose> {
        self.parts.iter().map(|p| Pose::new(p.xy, 0)).collect()
    }
    pub fn geometry(&self) -> serde_json::Value {
        serde_json::json!({
            "parts": self.parts,
            "outline": self.outline,
            "keepouts": self.obstacles,
            "height_zones": self.height_zones
        })
    }
    /// Layout-quality terms, built on first use and shared by every start.
    pub fn quality(&self) -> &quality::Quality {
        self.quality
            .get_or_init(|| quality::Quality::with(self, self.quality_weights))
    }
    /// Number of footprints on the board.
    pub fn part_count(&self) -> usize {
        self.parts.len()
    }
    /// Reference designator of part `i`.
    pub fn part_name(&self, i: usize) -> &str {
        &self.parts[i].name
    }
    /// True if part `i`'s `(x, y)` location is frozen (fixed or `lock_position` / `pin_position`).
    pub(crate) fn position_locked(&self, i: usize) -> bool {
        self.parts[i].fixed || self.part_constraints[i].pinned_xy.is_some()
    }
    /// Pinned `(x, y)` coordinate if part `i`'s location is locked.
    pub(crate) fn pinned_xy(&self, i: usize) -> Option<P> {
        if self.parts[i].fixed {
            Some(self.parts[i].xy)
        } else {
            self.part_constraints[i].pinned_xy
        }
    }
    /// Bitmask of allowed quarter turns `q in 0..4` (`1 << q`) for unflipped (`flip == false`) or flipped (`flip == true`).
    pub(crate) fn allowed_q_mask_for_flip(&self, i: usize, flip: bool) -> u8 {
        if self.parts[i].fixed {
            if flip {
                0
            } else {
                1 << 0
            }
        } else if flip {
            self.part_constraints[i].allowed_q_mask_flipped
        } else {
            self.part_constraints[i].allowed_q_mask
        }
    }
    /// Bitmask of allowed quarter turns `q in 0..4` (`1 << q`) when unflipped.
    pub(crate) fn allowed_q_mask(&self, i: usize) -> u8 {
        self.allowed_q_mask_for_flip(i, false)
    }
    /// True if quarter turn `q` is permitted for part `i` (unflipped).
    pub(crate) fn q_allowed(&self, i: usize, q: u8) -> bool {
        self.q_allowed_for_flip(i, q, false)
    }
    /// True if quarter turn `q` is permitted for part `i` on the given `flip` state.
    pub(crate) fn q_allowed_for_flip(&self, i: usize, q: u8, flip: bool) -> bool {
        (self.allowed_q_mask_for_flip(i, flip) & (1 << (q % 4))) != 0
    }
    /// True if part `i` has at most one allowed rotation (on its current side).
    pub(crate) fn orientation_locked(&self, i: usize) -> bool {
        self.allowed_q_mask(i).count_ones() <= 1
    }
    /// Per-component allowed placement area, if specified.
    pub(crate) fn allowed_area(&self, i: usize) -> Option<&AllowedArea> {
        self.part_constraints[i].allowed_area.as_ref()
    }
    /// True if placed rectangle `r` (already grown by clearance if desired) satisfies
    /// both per-component `allowed_area` and any hard cluster zone.
    pub(crate) fn in_allowed_area(&self, i: usize, r: Rect) -> bool {
        if let Some(area) = &self.part_constraints[i].allowed_area {
            if !area.contains(r) {
                return false;
            }
        }
        if self.hard_zones[i] {
            if let Some(z) = self.parts[i].zone {
                if r.0 .0 < z.0 .0 - 1e-7
                    || r.0 .1 < z.0 .1 - 1e-7
                    || r.1 .0 > z.1 .0 + 1e-7
                    || r.1 .1 > z.1 .1 + 1e-7
                {
                    return false;
                }
            }
        }
        true
    }
    /// True if part `i` cannot change position, rotation, or side.
    pub(crate) fn is_fully_fixed(&self, i: usize) -> bool {
        self.parts[i].fixed
            || (self.position_locked(i)
                && self.orientation_locked(i)
                && self.allowed_sides[i].count_ones() <= 1)
    }
}

#[cfg(test)]
mod tests;
