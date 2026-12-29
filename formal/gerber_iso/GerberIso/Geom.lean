/-
  GerberIso.Geom — copper primitives in exact integer nanometres.

  A point is a point of the nanometre lattice (RS-274X `FSLAX46Y46` coordinates are integer nm).
  There are two primitives, both convex:

  * `cap a b d`  — the round-ended stroke of diameter `d` along the segment `a b` (a flash of a
                   circular aperture is the stroke with `a = b`; an obround flash and every
                   D01 draw with a circular aperture is one; a plated barrel or slot is one);
  * `poly hs`    — a convex polygon given by closed integer half-planes `a·x + b·y ≤ c`
                   (rectangle flashes, the trapezoids a G36/G37 region is cut into, and what is
                   left of a polygon when a clear (LPC) polygon is taken out of it).

  Membership is decided with integer arithmetic only: no floats, no square roots, no division.
-/
import GerberIso.Arith

namespace GerberIso

structure Pt where
  x : Int
  y : Int
deriving DecidableEq, Repr

/-- The closed half-plane `a·x + b·y ≤ c`. -/
structure HP where
  a : Int
  b : Int
  c : Int
deriving DecidableEq, Repr

def HP.test (h : HP) (p : Pt) : Bool := decide (h.a * p.x + h.b * p.y ≤ h.c)

theorem HP.test_iff (h : HP) (p : Pt) : h.test p = true ↔ h.a * p.x + h.b * p.y ≤ h.c := by
  simp [HP.test]

/-- The lattice complement of a half-plane: `a·x + b·y ≥ c + 1`, exactly `¬ h` on integer points. -/
def HP.neg (h : HP) : HP := ⟨-h.a, -h.b, -h.c - 1⟩

theorem HP.neg_test (h : HP) (p : Pt) : h.neg.test p = !h.test p := by
  simp only [HP.test, HP.neg]
  by_cases hh : h.a * p.x + h.b * p.y ≤ h.c
  · have : ¬ (-h.a * p.x + -h.b * p.y ≤ -h.c - 1) := by
      have e : -h.a * p.x + -h.b * p.y = -(h.a * p.x + h.b * p.y) := by grind
      omega
    simp [hh, this]
  · have : (-h.a * p.x + -h.b * p.y ≤ -h.c - 1) := by
      have e : -h.a * p.x + -h.b * p.y = -(h.a * p.x + h.b * p.y) := by grind
      omega
    simp [hh, this]

/-- A half-plane loosened by `k ≥ 0`. -/
def HP.relax (h : HP) (k : Nat) : HP := ⟨h.a, h.b, h.c + k⟩

theorem HP.relax_test {h : HP} {p : Pt} (k : Nat) (hh : h.test p = true) : (h.relax k).test p = true := by
  rw [HP.test_iff] at hh
  rw [HP.test_iff]
  show h.a * p.x + h.b * p.y ≤ h.c + (k : Int)
  omega

/-- Point in the round-ended stroke of diameter `d` along `a b`: the exact point–segment distance
test, `4·dist² ≤ d²`, by cases on where the foot of the perpendicular falls. -/
def capCov (a b : Pt) (d : Int) (p : Pt) : Bool :=
  let ux := b.x - a.x; let uy := b.y - a.y
  let vx := p.x - a.x; let vy := p.y - a.y
  let t := ux * vx + uy * vy
  let l := ux * ux + uy * uy
  if t ≤ 0 then decide (4 * (vx * vx + vy * vy) ≤ d * d)
  else if l ≤ t then decide (4 * ((p.x - b.x) * (p.x - b.x) + (p.y - b.y) * (p.y - b.y)) ≤ d * d)
  else decide (4 * ((ux * vy - uy * vx) * (ux * vy - uy * vx)) ≤ d * d * l)

/-- A copper primitive, convex: a round stroke, a convex polygon, or a round stroke clipped by
half-planes (what is left of a track where a clear polygon is drawn over it). -/
inductive Prim
  | cap (a b : Pt) (d : Int)
  | poly (hs : List HP)
  | clip (a b : Pt) (d : Int) (hs : List HP)
deriving DecidableEq, Repr

def polyCov (hs : List HP) (p : Pt) : Bool := hs.all (·.test p)

def Prim.covers : Prim → Pt → Bool
  | .cap a b d, p => capCov a b d p
  | .poly hs, p => polyCov hs p
  | .clip a b d hs, p => capCov a b d p && polyCov hs p

/-- Two primitives touch when they share a lattice point. -/
def Touch (A B : Prim) : Prop := ∃ p, A.covers p = true ∧ B.covers p = true

theorem Touch.symm {A B : Prim} : Touch A B → Touch B A := fun ⟨p, h1, h2⟩ => ⟨p, h2, h1⟩

/-! ### A stroke inside a half-plane -/

/-- The check that the stroke `cap a b d` lies in the half-plane `h`: with `m` the larger of
`n·a`, `n·b` and `g = c − m`, it is `g ≥ 0` and `d²·|n|² ≤ 4·g²`  (that is `d/2·|n| ≤ g`). -/
def capInHalf (a b : Pt) (d : Int) (h : HP) : Bool :=
  let na := h.a * a.x + h.b * a.y
  let nb := h.a * b.x + h.b * b.y
  let g := h.c - max na nb
  decide (0 ≤ g) && decide (d * d * (h.a * h.a + h.b * h.b) ≤ 4 * (g * g))

/-- The disc step: a point within `d/2` of `q`, and `d/2·|n| ≤ g`, give `n·(p − q) ≤ g`. -/
theorem disc_support {nx ny vx vy d g : Int} (hg : 0 ≤ g)
    (hd : d * d * (nx * nx + ny * ny) ≤ 4 * (g * g))
    (hv : 4 * (vx * vx + vy * vy) ≤ d * d) : nx * vx + ny * vy ≤ g := by
  apply le_of_sq_le hg
  have cs := cauchy nx ny vx vy
  have hN : 0 ≤ nx * nx + ny * ny := Int.add_nonneg (sq_nn nx) (sq_nn ny)
  have h1 : (nx * nx + ny * ny) * (4 * (vx * vx + vy * vy)) ≤ (nx * nx + ny * ny) * (d * d) :=
    Int.mul_le_mul_of_nonneg_left hv hN
  grind

theorem cap_support {a b : Pt} {d : Int} {h : HP} {p : Pt}
    (hc : capCov a b d p = true) (hh : capInHalf a b d h = true) : h.test p = true := by
  obtain ⟨ax, ay⟩ := a; obtain ⟨bx, bybis⟩ := b; obtain ⟨px, py⟩ := p; obtain ⟨nx, ny, c⟩ := h
  simp only [capInHalf, Bool.and_eq_true, decide_eq_true_eq] at hh
  obtain ⟨hg, hd⟩ := hh
  simp only [HP.test, decide_eq_true_eq]
  simp only [capCov] at hc
  have hma : nx * ax + ny * ay ≤ max (nx * ax + ny * ay) (nx * bx + ny * bybis) := Int.le_max_left _ _
  have hmb : nx * bx + ny * bybis ≤ max (nx * ax + ny * ay) (nx * bx + ny * bybis) := Int.le_max_right _ _
  generalize max (nx * ax + ny * ay) (nx * bx + ny * bybis) = m at *
  split at hc
  · -- the foot is before `a`: within d/2 of `a`
    simp only [decide_eq_true_eq] at hc
    have := disc_support (nx := nx) (ny := ny) hg hd hc
    grind
  · split at hc
    · -- the foot is past `b`: within d/2 of `b`
      simp only [decide_eq_true_eq] at hc
      have := disc_support (nx := nx) (ny := ny) hg hd hc
      grind
    · -- the foot is inside the segment
      rename_i ht hl
      simp only [decide_eq_true_eq] at hc
      generalize hux : bx - ax = ux at *
      generalize huy : bybis - ay = uy at *
      generalize hvx : px - ax = vx at *
      generalize hvy : py - ay = vy at *
      have hbx : bx = ax + ux := by omega
      have hby : bybis = ay + uy := by omega
      have hpx : px = ax + vx := by omega
      have hpy : py = ay + vy := by omega
      subst hbx hby hpx hpy
      -- notation: t = u·v, l = |u|², cr = u×v, nu = n·u, w = n·u⊥, s = n·v
      have ht' : 0 < ux * vx + uy * vy := by omega
      have hl' : ux * vx + uy * vy < ux * ux + uy * uy := by omega
      have hlpos : 0 < ux * ux + uy * uy := by omega
      -- (1)  l·s = t·nu + cr·w
      have id1 : (ux * ux + uy * uy) * (nx * vx + ny * vy)
          = (ux * vx + uy * vy) * (nx * ux + ny * uy) + (ux * vy - uy * vx) * (ny * ux - nx * uy) := by grind
      -- (2)  t·nu ≤ l·(m − n·a)
      have h2 : (ux * vx + uy * vy) * (nx * ux + ny * uy) ≤ (ux * ux + uy * uy) * (m - (nx * ax + ny * ay)) := by
        rcases Int.le_total 0 (nx * ux + ny * uy) with hnu | hnu
        · have e1 : (ux * vx + uy * vy) * (nx * ux + ny * uy) ≤ (ux * ux + uy * uy) * (nx * ux + ny * uy) :=
            Int.mul_le_mul_of_nonneg_right (by omega) hnu
          have e2 : (ux * ux + uy * uy) * (nx * ux + ny * uy) ≤ (ux * ux + uy * uy) * (m - (nx * ax + ny * ay)) :=
            Int.mul_le_mul_of_nonneg_left (by grind) (by omega)
          omega
        · have e1 : (ux * vx + uy * vy) * (nx * ux + ny * uy) ≤ 0 :=
            Int.mul_nonpos_of_nonneg_of_nonpos (by omega) hnu
          have e2 : 0 ≤ (ux * ux + uy * uy) * (m - (nx * ax + ny * ay)) :=
            Int.mul_nonneg (by omega) (by omega)
          omega
      -- (3)  cr·w ≤ g·l
      have h3 : (ux * vy - uy * vx) * (ny * ux - nx * uy) ≤ (c - m) * (ux * ux + uy * uy) := by
        apply le_of_sq_le (Int.mul_nonneg hg (by omega))
        have cs : (ny * ux - nx * uy) * (ny * ux - nx * uy) ≤ (nx * nx + ny * ny) * (ux * ux + uy * uy) := by
          have := sq_nn (nx * ux + ny * uy); grind
        have hcr : 0 ≤ (ux * vy - uy * vx) * (ux * vy - uy * vx) := sq_nn _
        have e1 : (ux * vy - uy * vx) * (ux * vy - uy * vx) * ((ny * ux - nx * uy) * (ny * ux - nx * uy))
            ≤ (ux * vy - uy * vx) * (ux * vy - uy * vx) * ((nx * nx + ny * ny) * (ux * ux + uy * uy)) :=
          Int.mul_le_mul_of_nonneg_left cs hcr
        have hNl : 0 ≤ (nx * nx + ny * ny) * (ux * ux + uy * uy) :=
          Int.mul_nonneg (Int.add_nonneg (sq_nn nx) (sq_nn ny)) (by omega)
        have e2 : (4 * ((ux * vy - uy * vx) * (ux * vy - uy * vx))) * ((nx * nx + ny * ny) * (ux * ux + uy * uy))
            ≤ (d * d * (ux * ux + uy * uy)) * ((nx * nx + ny * ny) * (ux * ux + uy * uy)) :=
          Int.mul_le_mul_of_nonneg_right hc hNl
        have hll : 0 ≤ (ux * ux + uy * uy) * (ux * ux + uy * uy) := sq_nn _
        have e3 : (d * d * (nx * nx + ny * ny)) * ((ux * ux + uy * uy) * (ux * ux + uy * uy))
            ≤ (4 * ((c - m) * (c - m))) * ((ux * ux + uy * uy) * (ux * ux + uy * uy)) :=
          Int.mul_le_mul_of_nonneg_right hd hll
        grind
      -- together: l·s ≤ l·(c − n·a)
      have h4 : (ux * ux + uy * uy) * (nx * vx + ny * vy) ≤ (ux * ux + uy * uy) * (c - (nx * ax + ny * ay)) := by
        grind
      have h5 := le_of_mul_le_mul_pos hlpos h4
      grind

/-! ### Half-planes that enclose a primitive -/

/-- `A.encl h`: a check that passes only when all of `A` lies in the half-plane `h`. For a polygon
it is one of its own half-planes; for a stroke, `capInHalf`. -/
def Prim.encl : Prim → HP → Bool
  | .cap a b d, h => capInHalf a b d h
  | .poly hs, h => hs.contains h
  | .clip a b d hs, h => capInHalf a b d h || hs.contains h

theorem encl_sound {A : Prim} {h : HP} {p : Pt} (he : A.encl h = true) (hc : A.covers p = true) :
    h.test p = true := by
  cases A with
  | cap a b d => exact cap_support hc he
  | poly hs =>
    simp only [Prim.encl, List.contains_iff_mem] at he
    simp only [Prim.covers, polyCov, List.all_eq_true] at hc
    exact hc h he
  | clip a b d hs =>
    simp only [Prim.covers, Bool.and_eq_true] at hc
    simp only [Prim.encl, Bool.or_eq_true, List.contains_iff_mem] at he
    rcases he with he | he
    · exact cap_support hc.1 he
    · exact (List.all_eq_true.mp hc.2) h he

/-! ### Polygons inside a stroke

A clear stroke (a routed slot, a round antipad) is not a polygon, so it cannot be cut out of a polygon
exactly. The engine brackets it: a polygon that encloses it (`Prim.encl`, above) for what is certainly
still copper, and a polygon inside it (below) for what may still be. -/

theorem sq_le_of_abs {x g : Int} (h1 : -g ≤ x) (h2 : x ≤ g) : x * x ≤ g * g := by
  have : 0 ≤ (g - x) * (g + x) := Int.mul_nonneg (by omega) (by omega)
  grind

/-- The rectangle inside the stroke `a b`: between its two ends along the axis, within `g/|u|` of the axis. -/
def capInner (a b : Pt) (g : Int) : List HP :=
  let ux := b.x - a.x; let uy := b.y - a.y
  let ua := ux * a.x + uy * a.y
  let wa := -uy * a.x + ux * a.y
  [⟨ux, uy, ua + (ux * ux + uy * uy)⟩, ⟨-ux, -uy, -ua⟩, ⟨-uy, ux, wa + g⟩, ⟨uy, -ux, -wa + g⟩]

def capInnerOK (a b : Pt) (d g : Int) : Bool :=
  let ux := b.x - a.x; let uy := b.y - a.y
  decide (0 ≤ g) && decide (4 * (g * g) ≤ d * d * (ux * ux + uy * uy)) && decide (0 < ux * ux + uy * uy)

theorem capInner_sub {a b : Pt} {d g : Int} {p : Pt} (hok : capInnerOK a b d g = true)
    (hp : polyCov (capInner a b g) p = true) : capCov a b d p = true := by
  obtain ⟨ax, ay⟩ := a; obtain ⟨bx, bybis⟩ := b; obtain ⟨px, py⟩ := p
  simp only [capInnerOK, Bool.and_eq_true, decide_eq_true_eq] at hok
  obtain ⟨⟨hg, hd⟩, hl⟩ := hok
  simp only [polyCov, capInner, List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true, HP.test_iff] at hp
  obtain ⟨h1, h2, h3, h4⟩ := hp
  simp only [capCov]
  generalize hux : bx - ax = ux at *
  generalize huy : bybis - ay = uy at *
  have hbx : bx = ax + ux := by omega
  have hby : bybis = ay + uy := by omega
  subst hbx hby
  generalize hvx : px - ax = vx at *
  generalize hvy : py - ay = vy at *
  have hpx : px = ax + vx := by omega
  have hpy : py = ay + vy := by omega
  subst hpx hpy
  -- t = u·v in [0, l];  cr = u×v in [−g, g]
  have ht0 : 0 ≤ ux * vx + uy * vy := by grind
  have ht1 : ux * vx + uy * vy ≤ ux * ux + uy * uy := by grind
  have hc1 : ux * vy - uy * vx ≤ g := by grind
  have hc2 : -g ≤ ux * vy - uy * vx := by grind
  have hcr := sq_le_of_abs hc2 hc1
  -- Lagrange: l·|v|² = t² + cr²
  have lag : (ux * ux + uy * uy) * (vx * vx + vy * vy)
      = (ux * vx + uy * vy) * (ux * vx + uy * vy) + (ux * vy - uy * vx) * (ux * vy - uy * vx) := by grind
  split
  · rename_i ht
    have t0 : ux * vx + uy * vy = 0 := by omega
    rw [t0] at lag
    simp only [decide_eq_true_eq]
    apply le_of_mul_le_mul_pos hl
    grind
  · split
    · rename_i _ ht
      have t1 : ux * vx + uy * vy = ux * ux + uy * uy := by omega
      simp only [decide_eq_true_eq]
      -- w = v − u:  l·|w|² = cr²
      have lagw : (ux * ux + uy * uy) * ((ax + vx - (ax + ux)) * (ax + vx - (ax + ux)) + (ay + vy - (ay + uy)) * (ay + vy - (ay + uy)))
          = (ux * vy - uy * vx) * (ux * vy - uy * vx) := by
        have e1 : ax + vx - (ax + ux) = vx - ux := by omega
        have e2 : ay + vy - (ay + uy) = vy - uy := by omega
        rw [e1, e2]; grind
      apply le_of_mul_le_mul_pos hl
      grind
    · simp only [decide_eq_true_eq]
      grind

/-- A rectangle inside a disc, including a diameter when one half-extent is zero. -/
def discInner (c : Pt) (s t : Int) : List HP :=
  [⟨1, 0, c.x + s⟩, ⟨-1, 0, -(c.x - s)⟩, ⟨0, 1, c.y + t⟩, ⟨0, -1, -(c.y - t)⟩]

def discInnerOK (d s t : Int) : Bool :=
  decide (0 ≤ s) && decide (0 ≤ t) && decide (4 * (s * s + t * t) ≤ d * d)

theorem discInner_sub {c : Pt} {d s t : Int} {p : Pt} (hok : discInnerOK d s t = true)
    (hp : polyCov (discInner c s t) p = true) : capCov c c d p = true := by
  simp only [discInnerOK, Bool.and_eq_true, decide_eq_true_eq] at hok
  simp only [polyCov, discInner, List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true, HP.test_iff] at hp
  obtain ⟨h1, h2, h3, h4⟩ := hp
  simp only [capCov, Int.sub_self, Int.zero_mul, Int.add_zero, Int.le_refl, ite_true, decide_eq_true_eq]
  have hx := sq_le_of_abs (x := p.x - c.x) (g := s) (by omega) (by omega)
  have hy := sq_le_of_abs (x := p.y - c.y) (g := t) (by omega) (by omega)
  omega

/-- A polygon inside a primitive, by the check that says so. -/
def Prim.inner (C : Prim) (g t : Int) : Option (List HP) :=
  match C with
  | .cap a b d =>
    if a = b then (if discInnerOK d g t then some (discInner a g t) else none)
    else (if capInnerOK a b d g then some (capInner a b g) else none)
  | .poly hs => some hs
  | .clip .. => none

theorem inner_sub {C : Prim} {g t : Int} {i : List HP} {p : Pt} (hi : C.inner g t = some i)
    (hp : polyCov i p = true) : C.covers p = true := by
  cases C with
  | poly hs => simp only [Prim.inner, Option.some.injEq] at hi; subst hi; exact hp
  | clip a b d hs => simp [Prim.inner] at hi
  | cap a b d =>
    simp only [Prim.inner] at hi
    split at hi
    · rename_i hab; subst hab
      split at hi
      · rename_i hok; simp only [Option.some.injEq] at hi; subst hi; exact discInner_sub hok hp
      · cases hi
    · split at hi
      · rename_i hok; simp only [Option.some.injEq] at hi; subst hi; exact capInner_sub hok hp
      · cases hi

/-! ### Discs: the exact clearance inequality -/

/-- Two discs (diameters `d1 d2 ≥ 0`) that share a point have centres no farther apart than the
sum of their radii: `4·|c1 c2|² ≤ (d1 + d2)²`. So `4·|c1 c2|² > (d1 + d2)²` is an exact
"no contact" test, to the nanometre, with no tolerance. -/
theorem disc_touch_dist {c1 c2 : Pt} {d1 d2 : Int} (h1 : 0 ≤ d1) (h2 : 0 ≤ d2)
    (ht : Touch (.cap c1 c1 d1) (.cap c2 c2 d2)) :
    4 * ((c2.x - c1.x) * (c2.x - c1.x) + (c2.y - c1.y) * (c2.y - c1.y)) ≤ (d1 + d2) * (d1 + d2) := by
  obtain ⟨p, hp1, hp2⟩ := ht
  obtain ⟨x1, y1⟩ := c1; obtain ⟨x2, y2⟩ := c2; obtain ⟨px, py⟩ := p
  simp only [Prim.covers, capCov, Int.sub_self, Int.zero_mul, Int.add_zero, Int.le_refl, ite_true,
    decide_eq_true_eq] at hp1 hp2
  generalize hux : px - x1 = ux at *
  generalize huy : py - y1 = uy at *
  generalize hvx : px - x2 = vx at *
  generalize hvy : py - y2 = vy at *
  have e1 : x2 - x1 = ux - vx := by omega
  have e2 : y2 - y1 = uy - vy := by omega
  simp only [e1, e2]
  -- −4·u·v ≤ d1·d2
  have key : -(4 * (ux * vx + uy * vy)) ≤ d1 * d2 := by
    apply le_of_sq_le (Int.mul_nonneg h1 h2)
    have cs := cauchy ux uy vx vy
    have a1 : 4 * (ux * ux + uy * uy) * (4 * (vx * vx + vy * vy)) ≤ d1 * d1 * (4 * (vx * vx + vy * vy)) :=
      Int.mul_le_mul_of_nonneg_right hp1 (by have := sq_nn vx; have := sq_nn vy; omega)
    have a2 : d1 * d1 * (4 * (vx * vx + vy * vy)) ≤ d1 * d1 * (d2 * d2) :=
      Int.mul_le_mul_of_nonneg_left hp2 (sq_nn d1)
    grind
  grind

end GerberIso
