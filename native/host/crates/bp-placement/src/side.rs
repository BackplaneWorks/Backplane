//! Which side each part is mounted on.
//!
//! `same_side`, `opposite_side` and `under_ic` links make side choice a
//! two-colouring problem. Parts joined by links form a group whose members'
//! sides are all determined by one of them, so a group has at most two
//! assignments: the one found by `seed`, and its mirror with every member
//! flipped. A flip move therefore toggles a whole group or nothing.
use crate::{Board, Pose, P};
use serde_json::{json, Value};

/// Extra parts on the second side cost this fraction of `two_sided_cost` each.
/// The rest is the one-off cost of a second assembly pass.
const PER_PART: f64 = 0.05;

pub struct Sides {
    /// Group index per part.
    group: Vec<usize>,
    /// Members per group in ascending part order.
    members: Vec<Vec<usize>>,
    /// Whether the mirror assignment of the group is also allowed.
    free: Vec<bool>,
    /// A feasible flip per part, with the fewest parts moved off their input side.
    start: Vec<bool>,
    /// Members of a group with no feasible assignment, for the UNSAT proof.
    conflict: Option<Vec<usize>>,
    links: Vec<Vec<(usize, bool)>>,
    /// (decoupler, IC) pairs that must overlap on opposite sides.
    under: Vec<(usize, usize)>,
    under_of: Vec<Vec<usize>>,
    two_sided_cost: f64,
}

impl Sides {
    pub fn new(b: &Board) -> Self {
        let n = b.parts.len();
        let mut links = vec![vec![]; n];
        let mut under = vec![];
        let mut under_of = vec![vec![]; n];
        for l in &b.side_links {
            links[l.a].push((l.b, l.same));
            links[l.b].push((l.a, l.same));
            if l.under_ic {
                under_of[l.a].push(under.len());
                under_of[l.b].push(under.len());
                under.push((l.a, l.b));
            }
        }
        // Breadth-first from the lowest part of each group. `odd[i]` says whether
        // i must be on the other board side than the group's first part.
        let mut group = vec![usize::MAX; n];
        let mut odd = vec![false; n];
        let mut members: Vec<Vec<usize>> = vec![];
        let mut free = vec![];
        let mut start = vec![false; n];
        let mut conflict = None;
        for root in 0..n {
            if group[root] != usize::MAX {
                continue;
            }
            let g = members.len();
            let mut list = vec![root];
            group[root] = g;
            let mut consistent = true;
            let mut next = 0;
            while next < list.len() {
                let i = list[next];
                next += 1;
                for &(j, same) in &links[i] {
                    // Links compare board sides, and parts may start on different ones.
                    let want = odd[i] ^ !same;
                    if group[j] == usize::MAX {
                        group[j] = g;
                        odd[j] = want;
                        list.push(j)
                    } else if odd[j] != want {
                        consistent = false
                    }
                }
            }
            list.sort_unstable();
            // Try the first part on F, then on B. Each fixes every member's side.
            let mut options = [None; 2];
            for (k, option) in options.iter_mut().enumerate() {
                let side = |i: usize| if odd[i] ^ (k == 1) { 2u8 } else { 1 };
                if consistent
                    && list.iter().all(|&i| {
                        let p = &b.parts[i];
                        b.allowed_sides[i] & side(i) != 0 && (!p.fixed || p.side == side(i))
                    })
                {
                    *option = Some(list.iter().filter(|&&i| b.parts[i].side != side(i)).count())
                }
            }
            let pick = match options {
                [Some(a), Some(b)] => usize::from(b < a),
                [Some(_), None] => 0,
                [None, Some(_)] => 1,
                [None, None] => {
                    conflict.get_or_insert_with(|| list.clone());
                    // Leave the group where it is. The proof reports it.
                    free.push(false);
                    members.push(list);
                    continue;
                }
            };
            for &i in &list {
                start[i] = b.parts[i].side != if odd[i] ^ (pick == 1) { 2 } else { 1 }
            }
            free.push(options[0].is_some() && options[1].is_some());
            members.push(list);
        }
        Self {
            group,
            members,
            free,
            start,
            conflict,
            links,
            under,
            under_of,
            two_sided_cost: b.two_sided_cost,
        }
    }
    /// Put every part on a side that satisfies its policy and links, moving the
    /// fewest parts. On failure return one group that has no assignment.
    pub fn seed(&self, x: &mut [Pose]) -> Result<(), &[usize]> {
        if let Some(c) = &self.conflict {
            return Err(c);
        }
        for (u, &flip) in x.iter_mut().zip(&self.start) {
            u.flip = flip
        }
        Ok(())
    }
    /// Parts that change side together with `i`, including `i`.
    pub fn group(&self, i: usize) -> &[usize] {
        &self.members[self.group[i]]
    }
    /// Whether `group(i)` may be toggled as a whole.
    pub fn can_flip(&self, i: usize) -> bool {
        self.free[self.group[i]]
    }
    /// Direct links of `i`: the other part and whether it shares the side.
    pub fn linked(&self, i: usize) -> &[(usize, bool)] {
        &self.links[i]
    }
    /// True if any part may be on either side, so flip moves are worth drawing.
    pub fn any_free(&self) -> bool {
        self.free.iter().any(|&f| f)
    }
    /// Policies and links hold for these poses.
    pub fn ok(&self, b: &Board, x: &[Pose]) -> bool {
        (0..x.len()).all(|i| {
            let side = b.side_at(i, x[i]);
            (b.parts[i].fixed || b.allowed_sides[i] & side != 0)
                && self.links[i]
                    .iter()
                    .all(|&(j, same)| (side == b.side_at(j, x[j])) == same)
        })
    }
    fn under_cost(&self, b: &Board, k: usize, x: &[Pose]) -> f64 {
        let (cap, ic) = self.under[k];
        let body = b.rect_at(ic, x[ic]);
        let cap = b.rect_at(cap, x[cap]);
        // Zero once the decoupler's courtyard is wholly beneath the IC's.
        let P(w, h) = (cap.size() - body.size()) * 0.5;
        let d = cap.center() - body.center();
        let out = P((d.0.abs() + w).max(0.), (d.1.abs() + h).max(0.));
        4. * (out.0 + out.1)
    }
    /// Under-IC terms touching part `i`. After minus before is the exact change
    /// of `total` for a move of `i` that keeps its side.
    pub fn local(&self, b: &Board, i: usize, x: &[Pose]) -> f64 {
        self.under_of[i]
            .iter()
            .map(|&k| self.under_cost(b, k, x))
            .sum()
    }
    /// Movable parts per side.
    pub fn counts(&self, b: &Board, x: &[Pose]) -> [usize; 2] {
        let mut n = [0; 2];
        for (i, p) in b.parts.iter().enumerate() {
            n[usize::from(b.side_at(i, x[i]) == 2)] += usize::from(!p.fixed)
        }
        n
    }
    /// Assembly cost of a population. The side with fixed parts, or else the
    /// fuller one, is the first pass; anything on the other needs a second.
    pub fn assembly(&self, b: &Board, [top, bottom]: [usize; 2]) -> f64 {
        if self.two_sided_cost == 0. {
            return 0.;
        }
        let fixed = |side| b.parts.iter().filter(|p| p.fixed && p.side == side).count();
        let (f, g) = (fixed(1), fixed(2));
        let second = if f > 0 && g > 0 {
            return self.two_sided_cost * (1. + PER_PART * top.min(bottom) as f64);
        } else if f > 0 {
            bottom
        } else if g > 0 {
            top
        } else {
            top.min(bottom)
        };
        if second == 0 {
            0.
        } else {
            self.two_sided_cost * (1. + PER_PART * second as f64)
        }
    }
    pub fn total(&self, b: &Board, x: &[Pose]) -> f64 {
        (0..self.under.len())
            .map(|k| self.under_cost(b, k, x))
            .sum::<f64>()
            + self.assembly(b, self.counts(b, x))
    }
    pub fn report(&self, b: &Board, x: &[Pose]) -> Value {
        let [top, bottom] = self.counts(b, x);
        let moved: Vec<_> = (0..x.len())
            .filter(|&i| x[i].flip)
            .map(|i| &b.parts[i].name)
            .collect();
        let under: Vec<_> = (0..self.under.len())
            .map(|k| {
                let (cap, ic) = self.under[k];
                json!({"part":b.parts[cap].name,"under":b.parts[ic].name,
                    "covered":self.under_cost(b, k, x) == 0.})
            })
            .collect();
        json!({"movable_top":top,"movable_bottom":bottom,"flipped":moved,
            "links_ok":self.ok(b, x),"under_ic":under,
            "assembly_cost":self.assembly(b, [top, bottom])})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{geometry::Rect, read, Spec};
    use serde_json::json;

    fn spec(v: Value) -> Spec {
        serde_json::from_value(v).unwrap()
    }
    // Pad 3 is through-hole. The courtyard is off-centre in both axes.
    const BOARD: &[u8] = br#"(kicad_pcb
(gr_rect (start 0 0)(end 40 30)(layer "Edge.Cuts"))
(footprint "ic" (layer "F.Cu")(at 20 15 90)(property "Reference" "U1")
 (fp_rect (start -2.2 -1.2)(end 2.9 2.4)(layer "F.CrtYd"))
 (pad "1" smd rect (at -1.5 -0.7 90)(size 0.6 0.4)(net "A"))
 (pad "2" smd rect (at 2.1 0.3 90)(size 0.5 0.9)(net "B"))
 (pad "3" thru_hole rect (at 0.4 1.6 90)(size 1 1)(net "C")))
(footprint "cap" (layer "F.Cu")(at 30 15)(property "Reference" "C1")
 (fp_rect (start -1 -0.5)(end 1 0.5)(layer "F.CrtYd"))
 (pad "1" smd rect (at -0.5 0)(size 0.4 0.4)(net "A"))
 (pad "2" smd rect (at 0.5 0)(size 0.4 0.4)(net "B")))
(footprint "res" (layer "F.Cu")(at 35 25)(property "Reference" "R1")
 (fp_rect (start -1 -0.5)(end 1 0.5)(layer "F.CrtYd"))
 (pad "1" smd rect (at -0.5 0)(size 0.4 0.4)(net "A"))
 (pad "2" smd rect (at 0.5 0)(size 0.4 0.4)(net "C"))))"#;
    const C1: usize = 0;
    const R1: usize = 1;
    const U1: usize = 2;

    // Pad centres and angle from pcbnew 10.0.8 for the same footprint after
    // FOOTPRINT::Flip(origin, TOP_BOTTOM) and then Rotate(origin, 90 q).
    #[test]
    fn flip_matches_kicad() {
        let b = read(BOARD, Spec::default()).unwrap();
        let kicad = [
            (270., [(19.3, 13.5), (20.3, 17.1), (21.6, 15.4)]),
            (0., [(18.5, 15.7), (22.1, 14.7), (20.4, 13.4)]),
            (90., [(20.7, 16.5), (19.7, 12.9), (18.4, 14.6)]),
            (180., [(21.5, 14.3), (17.9, 15.3), (19.6, 16.6)]),
        ];
        let p = &b.parts[U1];
        for (q, (angle, pads)) in kicad.into_iter().enumerate() {
            let u = Pose {
                xy: p.xy,
                q: q as u8,
                flip: true,
            };
            assert_eq!(u.angle(p.angle), angle);
            assert_eq!(b.side_at(U1, u), 2);
            for (pad, want) in p.pads.iter().zip(pads) {
                assert!(u.at(pad.offset).dist(P(want.0, want.1)) < 1e-9, "{q} {}", pad.id);
            }
        }
        // The courtyard mirrors with the pads: local y 2.4 is board x -2.4 at
        // 90 degrees on the front and x +2.4 once flipped.
        let front = b.rect_at(U1, Pose::new(p.xy, 0));
        let back = b.rect_at(
            U1,
            Pose {
                flip: true,
                ..Pose::new(p.xy, 0)
            },
        );
        let near = |r: Rect, x0: f64, y0, x1, y1| {
            r.0.dist(P(x0, y0)) < 1e-9 && r.1.dist(P(x1, y1)) < 1e-9
        };
        assert!(near(front, 18.8, 12.1, 22.4, 17.2), "{front:?}");
        assert!(near(back, 18.8, 12.8, 22.4, 17.9), "{back:?}");
    }

    #[test]
    fn under_ic_decoupler_goes_to_the_back() {
        let b = read(BOARD, spec(json!({"fixed":["U1"],"side":{"C1":"either"},"under_ic":{"C1":"U1"}}))).unwrap();
        let s = Sides::new(&b);
        let mut x = b.original();
        s.seed(&mut x).unwrap();
        assert!(x[C1].flip && !x[U1].flip && !x[R1].flip);
        assert_eq!(s.group(C1), [C1, U1]);
        assert!(!s.can_flip(C1) && !s.can_flip(R1) && !s.any_free());
        assert_eq!(s.linked(U1), [(C1, false)]);
        assert!(s.ok(&b, &x));
        let far = s.total(&b, &x);
        // Clear of the through-hole pad at (21.6, 14.6), which blocks both sides.
        x[C1].xy = P(20., 16.);
        assert_eq!(s.total(&b, &x), 0.);
        assert!(far > 0. && s.local(&b, C1, &x) == 0.);
        assert!(!b.conflict(C1, x[C1], U1, x[U1]) && b.inside(C1, x[C1]));
        x[C1].xy = P(21.6, 14.6);
        assert!(b.conflict(C1, x[C1], U1, x[U1]));
        // On the front the same site is an ordinary courtyard collision.
        x[C1] = Pose::new(P(20., 16.), 0);
        assert!(b.conflict(C1, x[C1], U1, x[U1]) && !s.ok(&b, &x));
        assert_eq!(s.report(&b, &x)["links_ok"], false);
    }

    #[test]
    fn through_hole_blocks_both_sides_after_its_own_flip() {
        let b = read(BOARD, spec(json!({"allow_flip":true}))).unwrap();
        let mut x = b.original();
        x[U1].flip = true;
        // Flipped pad 3 sits at (21.6, 15.4). Its body is on the back, its pin on both.
        x[R1].xy = P(21.6, 15.4);
        assert!(b.conflict(R1, x[R1], U1, x[U1]));
        x[R1].flip = true;
        assert!(b.conflict(R1, x[R1], U1, x[U1]));
        // Beside the pin, only the part on the body's side collides.
        x[R1].xy = P(19.8, 16.8);
        assert!(b.conflict(R1, x[R1], U1, x[U1]));
        x[R1].flip = false;
        assert!(!b.conflict(R1, x[R1], U1, x[U1]));
    }

    #[test]
    fn contradictory_links_name_their_group() {
        let v = json!({"allow_flip":true,"same_side":[["C1","U1"]],"opposite_side":[["U1","C1"]]});
        let b = read(BOARD, spec(v)).unwrap();
        let s = Sides::new(&b);
        let mut x = b.original();
        assert_eq!(s.seed(&mut x), Err(&[C1, U1][..]));
        // A chain is fine, and the cheaper of its two assignments wins.
        let v = json!({"allow_flip":true,"side":{"R1":"bottom_only"},
            "same_side":[["C1","U1"]],"opposite_side":[["U1","R1"]]});
        let b = read(BOARD, spec(v)).unwrap();
        let s = Sides::new(&b);
        s.seed(&mut x).unwrap();
        assert_eq!([x[C1].flip, x[R1].flip, x[U1].flip], [false, true, false]);
        assert!(s.ok(&b, &x) && !s.can_flip(U1) && s.group(R1).len() == 3);
    }

    #[test]
    fn side_keepouts_height_zones_and_assembly_cost() {
        let zone = [[28, 13], [32, 17]];
        let v = json!({"allow_flip":true,"two_sided_cost":10,
            "side_keepouts":[{"rect":[[33,23],[37,27]],"side":"B"}],
            "height_zones":[{"rect":zone,"side":"F","max_height":1.0}],
            "part_heights":{"C1":1.5,"R1":0.5}});
        let b = read(BOARD, spec(v)).unwrap();
        let s = Sides::new(&b);
        let mut x = b.original();
        assert!(s.any_free() && s.total(&b, &x) == 0.);
        assert!(b.blocked(C1, x[C1]) && !b.blocked(R1, x[R1]));
        x[C1].flip = true;
        x[R1].flip = true;
        assert!(!b.blocked(C1, x[C1]) && b.blocked(R1, x[R1]));
        assert_eq!(s.counts(&b, &x), [1, 2]);
        assert_eq!(s.total(&b, &x), 10.5);
        x[U1].flip = true;
        assert_eq!(s.total(&b, &x), 0.);
    }
}
