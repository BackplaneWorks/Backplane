//! Surface creepage around a milled slot. Lean: `formal/lean-eda/Eda/Creepage.lean`.
use super::geom::{Pt, Rect};
use super::interval::fdiv;
use super::Z;

/// Lean `CreepSpec`: conductors `a` and `b`, the slot between them, the required creepage distance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreepSpec { pub id: usize, pub a: Pt, pub b: Pt, pub slot: Rect, pub req: Z }

/// Lean `dirTable`: integer directions `(α, β, k)` with `α² + β² ≤ k²`.
pub const DIR_TABLE: [(Z, Z, Z); 20] = [(1, 0, 1), (0, 1, 1), (3, 4, 5), (4, 3, 5), (5, 12, 13), (12, 5, 13), (8, 15, 17), (15, 8, 17),
    (7, 24, 25), (24, 7, 25), (20, 21, 29), (21, 20, 29), (9, 40, 41), (40, 9, 41), (28, 45, 53), (45, 28, 53), (11, 60, 61), (60, 11, 61), (33, 56, 65), (56, 33, 65)];

fn iabs(x: Z) -> Z { x.max(-x) }
/// Lean `slotBetween`.
pub fn slot_between(s: &CreepSpec) -> bool {
    s.a.x <= s.slot.x0 && s.slot.x0 < s.slot.x1 && s.slot.x1 <= s.b.x && s.slot.y0 < s.a.y && s.a.y < s.slot.y1 && s.slot.y0 < s.b.y && s.b.y < s.slot.y1
}
/// Lean `detour`: the shorter way round the two slot ends.
pub fn detour(s: &CreepSpec) -> Z { ((s.slot.y1 - s.a.y) + (s.slot.y1 - s.b.y)).min((s.a.y - s.slot.y0) + (s.b.y - s.slot.y0)) }
/// Lean `travel`: forced horizontal and vertical travel (`travel_le`, through `must_round_slot`).
pub fn travel(s: &CreepSpec) -> (Z, Z) { (iabs(s.b.x - s.a.x), if slot_between(s) { detour(s) } else { iabs(s.b.y - s.a.y) }) }
/// Lean `creepBound`: the best certified lower bound, `max ⌊(αH + βV)/k⌋`.
pub fn creep_bound(s: &CreepSpec) -> Z { let (h, v) = travel(s); DIR_TABLE.iter().fold(0, |best, &(al, be, k)| best.max(fdiv(al * h + be * v, k))) }
/// Lean `checkCreepage`. Theorem `checkCreepage_sound`: every surface path from `a` to `b` that stays out of the open slot has
/// Euclidean length at least `req`.
pub fn check_creepage(s: &CreepSpec) -> bool {
    let (h, v) = travel(s);
    DIR_TABLE.iter().any(|&(al, be, k)| 0 <= al && 0 <= be && 0 < k && al * al + be * be <= k * k && k * s.req <= al * h + be * v)
}

/// Lean `Creep3Spec`: the same requirement on a board `t` thick, the conductors on opposite faces or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Creep3Spec { pub base: CreepSpec, pub t: Z, pub opposite: bool }
/// Lean `lift`: what the thickness adds for certain (a path between faces goes down a wall at least once, `flips_pos`).
pub fn lift(s: &Creep3Spec) -> Z { if s.opposite { s.t } else { 0 } }
/// Lean `creepBound3`.
pub fn creep_bound3(s: &Creep3Spec) -> Z { creep_bound(&s.base) + lift(s) }
/// Lean `checkCreepage3`. Theorem `checkCreepage3_sound`: every path from `a` to `b` over the two faces, down slot walls and
/// over board edges any number of times, is at least `req` long (seen from above it is a plane path, `len3_proj`).
pub fn check_creepage3(s: &Creep3Spec) -> bool { 0 <= s.t && check_creepage(&CreepSpec { req: s.base.req - lift(s), ..s.base.clone() }) }
