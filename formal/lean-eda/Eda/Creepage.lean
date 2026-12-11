import Eda.Geom
/-!
# Surface creepage around a milled slot

Creepage is the shortest path *along the board surface* between two conductors. A milled slot
removes surface, so a path from one side to the other must go around a slot end. This file proves
a machine-checked lower bound on the length of **every** such path:

* a path is any polyline of lattice points whose segments miss the open slot (`PathOK`);
* its length is handled without square roots: `LenLe c path U` says "`c ×` (Euclidean length)
  `≤ U`" through per-segment upper bounds, for an arbitrary positive scale `c`, so the statement
  quantifies over all real lengths;
* a path between conductors on opposite sides of the slot must visit a vertex beyond a slot end
  (`must_round_slot`), which forces vertical travel `V`, on top of the horizontal travel `H`;
* Cauchy–Schwarz with an integer direction `(α, β, k)`, `α² + β² ≤ k²`, turns `(H, V)` into a
  Euclidean bound `(αH + βV)/k` (`creepage_lower_bound`).

Rust mirror: `native/host/src/kicad/formal/creepage.rs`.
-/
namespace Eda

def iabs (x : Int) : Int := max x (-x)

/-- Total horizontal / vertical variation of a polyline. -/
def tvx : List Pt → Int
  | p :: q :: r => iabs (q.x - p.x) + tvx (q :: r)
  | _ => 0
def tvy : List Pt → Int
  | p :: q :: r => iabs (q.y - p.y) + tvy (q :: r)
  | _ => 0

/-- `c ×` (Euclidean length of the polyline) `≤ U`, witnessed segment by segment. -/
inductive LenLe (c : Int) : List Pt → Int → Prop
  | single (p : Pt) : LenLe c [p] 0
  | cons {p q : Pt} {r : List Pt} {u U : Int} : 0 ≤ u → c * c * dist2 p q ≤ u * u →
      LenLe c (q :: r) U → LenLe c (p :: q :: r) (u + U)

/-- Segment `p q` does not enter the open slot. -/
def SegOK (s : Rect) (p q : Pt) : Prop :=
  (p.x ≤ s.x0 ∧ q.x ≤ s.x0) ∨ (s.x1 ≤ p.x ∧ s.x1 ≤ q.x) ∨
  (p.y ≤ s.y0 ∧ q.y ≤ s.y0) ∨ (s.y1 ≤ p.y ∧ s.y1 ≤ q.y) ∨
  (∀ c ∈ s.corners, 0 ≤ cross p q c) ∨ (∀ c ∈ s.corners, cross p q c ≤ 0)

def PathOK (s : Rect) : List Pt → Prop
  | p :: q :: r => SegOK s p q ∧ PathOK s (q :: r)
  | _ => True

/-- A valid integer direction for the Cauchy–Schwarz bound. -/
def DirOK (al be k : Int) : Prop := 0 ≤ al ∧ 0 ≤ be ∧ 0 < k ∧ al * al + be * be ≤ k * k

/-- Cauchy–Schwarz for one segment. -/
theorem seg_functional {al be k c u : Int} {p q : Pt} (hd : DirOK al be k) (hc : 0 < c)
    (hu : 0 ≤ u) (h : c * c * dist2 p q ≤ u * u) :
    c * (al * iabs (q.x - p.x) + be * iabs (q.y - p.y)) ≤ k * u := by
  obtain ⟨ha, hb, hk, hab⟩ := hd
  have hX : 0 ≤ iabs (q.x - p.x) := by simp only [iabs]; omega
  have hY : 0 ≤ iabs (q.y - p.y) := by simp only [iabs]; omega
  have eX : iabs (q.x - p.x) * iabs (q.x - p.x) = (q.x - p.x) * (q.x - p.x) := by
    simp only [iabs]; rcases Int.le_total 0 (q.x - p.x) with h1 | h1
    · rw [Int.max_eq_left (by omega)]
    · rw [Int.max_eq_right (by omega)]; grind
  have eY : iabs (q.y - p.y) * iabs (q.y - p.y) = (q.y - p.y) * (q.y - p.y) := by
    simp only [iabs]; rcases Int.le_total 0 (q.y - p.y) with h1 | h1
    · rw [Int.max_eq_left (by omega)]
    · rw [Int.max_eq_right (by omega)]; grind
  generalize iabs (q.x - p.x) = X at *
  generalize iabs (q.y - p.y) = Y at *
  have hd2 : dist2 p q = X * X + Y * Y := by simp only [dist2]; omega
  have hL : 0 ≤ c * (al * X + be * Y) :=
    Int.mul_nonneg (by omega) (by have := Int.mul_nonneg ha hX; have := Int.mul_nonneg hb hY; omega)
  have hR : 0 ≤ k * u := Int.mul_nonneg (by omega) hu
  apply (sq_le_sq_bound hR ?_).2
  -- (c(αX+βY))² ≤ c²(α²+β²)(X²+Y²) ≤ k² u²
  have cs := sq_nonneg (al * Y - be * X)
  have h1 : (al * al + be * be) * (c * c * (X * X + Y * Y)) ≤ k * k * (c * c * (X * X + Y * Y)) :=
    mul_le_mul_right_nonneg (by rw [← hd2]; exact Int.mul_nonneg (sq_nonneg c) (dist2_nonneg p q)) hab
  have h2 : k * k * (c * c * (X * X + Y * Y)) ≤ k * k * (u * u) :=
    mul_le_mul_left_nonneg (sq_nonneg k) (by rw [← hd2]; exact h)
  have h3 : 0 ≤ c * c * ((al * Y - be * X) * (al * Y - be * X)) := Int.mul_nonneg (sq_nonneg c) cs
  grind

/-- A length bound controls any positive combination of the two variations. -/
theorem len_functional {al be k c : Int} (hd : DirOK al be k) (hc : 0 < c) :
    ∀ {path : List Pt} {U : Int}, LenLe c path U → c * (al * tvx path + be * tvy path) ≤ k * U := by
  intro path U h
  induction h with
  | single p => simp [tvx, tvy]
  | cons hu hseg _ ih =>
    have := seg_functional hd hc hu hseg
    simp only [tvx, tvy]; grind

def lastPt : List Pt → Pt → Pt
  | [], d => d
  | [p], _ => p
  | _ :: q :: r, d => lastPt (q :: r) d

theorem lastPt_default (q : Pt) (r : List Pt) (d d' : Pt) : lastPt (q :: r) d = lastPt (q :: r) d' := by
  induction r generalizing q with
  | nil => rfl
  | cons x r ih => simp only [lastPt]; exact ih x

theorem tvx_ge : ∀ (r : List Pt) (a : Pt),
    iabs ((lastPt (a :: r) a).x - a.x) ≤ tvx (a :: r) := by
  intro r
  induction r with
  | nil => intro a; simp [lastPt, tvx, iabs]
  | cons q r ih =>
    intro a
    have := ih q
    simp only [lastPt, tvx]
    rw [lastPt_default q r a q]
    simp only [iabs] at this ⊢; omega

/-- Vertical variation is at least the excursion to any visited vertex and back. -/
theorem tvy_via : ∀ (r : List Pt) (a v : Pt), v ∈ a :: r →
    iabs (v.y - a.y) + iabs (v.y - (lastPt (a :: r) a).y) ≤ tvy (a :: r) := by
  intro r
  induction r with
  | nil =>
    intro a v hv
    simp only [List.mem_singleton] at hv; subst hv
    simp [lastPt, tvy, iabs]
  | cons q r ih =>
    intro a v hv
    simp only [lastPt, tvy]
    rw [lastPt_default q r a q]
    rcases List.mem_cons.mp hv with h | h
    · subst h
      have := ih q q List.mem_cons_self
      simp only [iabs] at this ⊢; omega
    · have := ih q v h
      simp only [iabs] at this ⊢; omega

/-- A segment that starts left of the slot and ends beyond its left edge, with both ends strictly
inside the slot's vertical extent, cuts through the open slot. -/
theorem seg_cuts_slot {s : Rect} {p q : Pt} (hp : p.x ≤ s.x0) (hq : s.x0 < q.x) (hx : s.x0 < s.x1)
    (hpy : s.y0 < p.y ∧ p.y < s.y1) (hqy : s.y0 < q.y ∧ q.y < s.y1) : ¬ SegOK s p q := by
  intro h
  have top : 0 < cross p q ⟨s.x0, s.y1⟩ := by
    rw [cross_alt]
    have e1 : 0 ≤ (p.x - s.x0) * (q.y - s.y1) := Int.mul_nonneg_of_nonpos_of_nonpos (by omega) (by omega)
    have e2 : 0 < (s.y1 - p.y) * (q.x - s.x0) := Int.mul_pos (by omega) (by omega)
    show 0 < (p.x - s.x0) * (q.y - s.y1) + (s.y1 - p.y) * (q.x - s.x0); omega
  have bot : cross p q ⟨s.x0, s.y0⟩ < 0 := by
    rw [cross_alt]
    have e1 : 0 ≤ (s.x0 - p.x) * (q.y - s.y0) := Int.mul_nonneg (by omega) (by omega)
    have e2 : 0 < (p.y - s.y0) * (q.x - s.x0) := Int.mul_pos (by omega) (by omega)
    have e3 : (p.x - s.x0) * (q.y - s.y0) = -((s.x0 - p.x) * (q.y - s.y0)) := by grind
    have e4 : (s.y0 - p.y) * (q.x - s.x0) = -((p.y - s.y0) * (q.x - s.x0)) := by grind
    show (p.x - s.x0) * (q.y - s.y0) + (s.y0 - p.y) * (q.x - s.x0) < 0; omega
  rcases h with h | h | h | h | h | h
  · omega
  · omega
  · omega
  · omega
  · have := h ⟨s.x0, s.y0⟩ (by simp [Rect.corners]); omega
  · have := h ⟨s.x0, s.y1⟩ (by simp [Rect.corners]); omega

/-- **Topological step.** A surface path from the left of the slot to its right must have a
vertex at or beyond one of the slot ends. -/
theorem must_round_slot {s : Rect} (hx : s.x0 < s.x1) : ∀ (r : List Pt) (a : Pt),
    a.x ≤ s.x0 → s.x1 ≤ (lastPt (a :: r) a).x → PathOK s (a :: r) →
    ∃ v ∈ a :: r, s.y1 ≤ v.y ∨ v.y ≤ s.y0 := by
  intro r
  induction r with
  | nil => intro a ha hb _; simp only [lastPt] at hb; omega
  | cons q r ih =>
    intro a ha hb hok
    by_cases hay : s.y0 < a.y ∧ a.y < s.y1
    · simp only [lastPt] at hb
      rw [lastPt_default q r a q] at hb
      obtain ⟨hseg, hrest⟩ := hok
      by_cases hqx : q.x ≤ s.x0
      · obtain ⟨v, hv, h⟩ := ih q hqx hb hrest
        exact ⟨v, List.mem_cons_of_mem _ hv, h⟩
      · by_cases hqy : s.y0 < q.y ∧ q.y < s.y1
        · exact absurd hseg (seg_cuts_slot ha (by omega) hx hay hqy)
        · exact ⟨q, by simp, by omega⟩
    · exact ⟨a, List.mem_cons_self, by omega⟩

/-- Creepage problem: conductors at `a` (left of the slot) and `b` (right of it). -/
structure CreepSpec where
  id : Nat
  a : Pt
  b : Pt
  slot : Rect
  /-- required creepage distance -/
  req : Int
  deriving Repr, Inhabited

/-- Forced vertical travel: the shorter way around the two slot ends. -/
def detour (s : CreepSpec) : Int :=
  min ((s.slot.y1 - s.a.y) + (s.slot.y1 - s.b.y)) ((s.a.y - s.slot.y0) + (s.b.y - s.slot.y0))

/-- The slot really separates the two conductors. -/
def slotBetween (s : CreepSpec) : Bool :=
  decide (s.a.x ≤ s.slot.x0) && decide (s.slot.x0 < s.slot.x1) && decide (s.slot.x1 ≤ s.b.x) &&
  decide (s.slot.y0 < s.a.y) && decide (s.a.y < s.slot.y1) &&
  decide (s.slot.y0 < s.b.y) && decide (s.b.y < s.slot.y1)

/-- Integer directions `(α, β, k)` with `α² + β² ≤ k²` (Pythagorean triples and the axes). -/
def dirTable : List (Int × Int × Int) :=
  [(1, 0, 1), (0, 1, 1), (3, 4, 5), (4, 3, 5), (5, 12, 13), (12, 5, 13), (8, 15, 17), (15, 8, 17),
   (7, 24, 25), (24, 7, 25), (20, 21, 29), (21, 20, 29), (9, 40, 41), (40, 9, 41),
   (28, 45, 53), (45, 28, 53), (11, 60, 61), (60, 11, 61), (33, 56, 65), (56, 33, 65)]

def dirOK (d : Int × Int × Int) : Bool :=
  decide (0 ≤ d.1) && decide (0 ≤ d.2.1) && decide (0 < d.2.2) &&
  decide (d.1 * d.1 + d.2.1 * d.2.1 ≤ d.2.2 * d.2.2)

/-- Forced horizontal and vertical travel `(H, V)`. -/
def travel (s : CreepSpec) : Int × Int :=
  (iabs (s.b.x - s.a.x), if slotBetween s then detour s else iabs (s.b.y - s.a.y))

/-- Best certified lower bound on the creepage distance, `max ⌊(αH + βV)/k⌋`. -/
def creepBound (s : CreepSpec) : Int :=
  dirTable.foldl (fun best d => max best ((d.1 * (travel s).1 + d.2.1 * (travel s).2) / d.2.2)) 0

def checkCreepage (s : CreepSpec) : Bool :=
  dirTable.any fun d => dirOK d && decide (d.2.2 * s.req ≤ d.1 * (travel s).1 + d.2.1 * (travel s).2)

/-- Every surface path from `a` to `b`, of any shape, has Euclidean length at least `req`
(stated for all scales `c`, i.e. for real-valued lengths). -/
def Valid_Creepage (s : CreepSpec) : Prop :=
  ∀ (c : Int), 0 < c → ∀ (r : List Pt) (U : Int),
    lastPt (s.a :: r) s.a = s.b → PathOK s.slot (s.a :: r) → LenLe c (s.a :: r) U → c * s.req ≤ U

theorem travel_le {s : CreepSpec} (r : List Pt) (hl : lastPt (s.a :: r) s.a = s.b)
    (hok : PathOK s.slot (s.a :: r)) :
    (travel s).1 ≤ tvx (s.a :: r) ∧ (travel s).2 ≤ tvy (s.a :: r) := by
  have hx := tvx_ge r s.a
  rw [hl] at hx
  refine ⟨hx, ?_⟩
  simp only [travel]
  split
  · rename_i hb
    simp only [slotBetween, Bool.and_eq_true, decide_eq_true_eq] at hb
    obtain ⟨v, hv, hvy⟩ := must_round_slot (s := s.slot) (by omega) r s.a (by omega)
      (by rw [hl]; omega) hok
    have := tvy_via r s.a v hv
    rw [hl] at this
    simp only [iabs, detour] at this ⊢; omega
  · have := tvy_via r s.a s.a List.mem_cons_self
    rw [hl] at this
    simp only [iabs] at this ⊢; omega

/-- **Creepage soundness**: a passing check bounds the length of every admissible surface path. -/
theorem checkCreepage_sound {s : CreepSpec} (h : checkCreepage s = true) : Valid_Creepage s := by
  simp only [checkCreepage, List.any_eq_true, Bool.and_eq_true, decide_eq_true_eq] at h
  obtain ⟨⟨al, be, k⟩, _, hd, hreq⟩ := h
  simp only [dirOK, Bool.and_eq_true, decide_eq_true_eq] at hd
  have hdir : DirOK al be k := ⟨hd.1.1.1, hd.1.1.2, hd.1.2, hd.2⟩
  intro c hc r U hl hok hlen
  have hf := len_functional hdir hc hlen
  obtain ⟨hH, hV⟩ := travel_le r hl hok
  simp only at hreq
  have h1 : al * (travel s).1 ≤ al * tvx (s.a :: r) := mul_le_mul_left_nonneg hdir.1 hH
  have h2 : be * (travel s).2 ≤ be * tvy (s.a :: r) := mul_le_mul_left_nonneg hdir.2.1 hV
  have h3 : c * (k * s.req) ≤ c * (al * tvx (s.a :: r) + be * tvy (s.a :: r)) :=
    mul_le_mul_left_nonneg (by omega) (by omega)
  apply le_of_mul_le_mul_pos hdir.2.2.1
  have e : k * (c * s.req) = c * (k * s.req) := by grind
  omega

/-! ## Both faces of the board

A surface path may also leave its face: down a wall (the slot's, or the board's edge) through the
thickness `t`, and on along the other face. Seen from above such a path is still a path that stays
out of the open slot, and each wall adds `t` to it. So two conductors on opposite faces are apart
by the single-face bound plus `t`, and going over an edge never shortens a same-face path. -/

/-- Wall crossings of a path of (point, face) stations. -/
def flips : List (Pt × Bool) → Int
  | p :: q :: r => (if p.2 = q.2 then 0 else 1) + flips (q :: r)
  | _ => 0

theorem flips_nonneg : ∀ l : List (Pt × Bool), 0 ≤ flips l
  | [] => by simp [flips]
  | [_] => by simp [flips]
  | p :: q :: r => by
    have := flips_nonneg (q :: r)
    simp only [flips]; split <;> omega

/-- `c ×` (length of a path over both faces) `≤ U`: a step along a face is a segment, a step
between faces stays in place and costs the thickness. -/
inductive Len3 (c t : Int) : List (Pt × Bool) → Int → Prop
  | single (p : Pt × Bool) : Len3 c t [p] 0
  | walk {p q : Pt} {f : Bool} {r : List (Pt × Bool)} {u U : Int} : 0 ≤ u →
      c * c * dist2 p q ≤ u * u → Len3 c t ((q, f) :: r) U → Len3 c t ((p, f) :: (q, f) :: r) (u + U)
  | wall {p : Pt} {f g : Bool} {r : List (Pt × Bool)} {U : Int} : f ≠ g →
      Len3 c t ((p, g) :: r) U → Len3 c t ((p, f) :: (p, g) :: r) (c * t + U)

theorem LenLe.cast {c : Int} {l : List Pt} {U U' : Int} (h : LenLe c l U) (e : U = U') :
    LenLe c l U' := e ▸ h

/-- **Seen from above**, a path over both faces is a plane path shorter by its wall crossings. -/
theorem len3_proj {c t : Int} : ∀ {l : List (Pt × Bool)} {U : Int}, Len3 c t l U →
    LenLe c (l.map Prod.fst) (U - c * t * flips l) := by
  intro l U h
  induction h with
  | single p => exact (LenLe.single p.1).cast (by simp [flips])
  | walk hu hseg _ ih =>
    simp only [List.map_cons] at ih ⊢
    exact (LenLe.cons hu hseg ih).cast (by simp only [flips]; simp; omega)
  | @wall p f g r U hfg _ ih =>
    simp only [List.map_cons] at ih ⊢
    have hz : c * c * dist2 p p ≤ 0 * 0 := by simp [dist2]
    refine (LenLe.cons (Int.le_refl 0) hz ih).cast ?_
    have e : flips ((p, f) :: (p, g) :: r) = 1 + flips ((p, g) :: r) := by
      simp only [flips]; simp [hfg]
    rw [e]
    have : c * t * (1 + flips ((p, g) :: r)) = c * t + c * t * flips ((p, g) :: r) := by grind
    omega

def lastFace : List (Pt × Bool) → Bool → Bool
  | [], d => d
  | [p], _ => p.2
  | _ :: q :: r, d => lastFace (q :: r) d

theorem lastFace_default (q : Pt × Bool) (r : List (Pt × Bool)) (d d' : Bool) :
    lastFace (q :: r) d = lastFace (q :: r) d' := by
  induction r generalizing q with
  | nil => rfl
  | cons x r ih => simp only [lastFace]; exact ih x

/-- A path that ends on the other face went through the thickness at least once. -/
theorem flips_pos : ∀ (r : List (Pt × Bool)) (a : Pt × Bool),
    lastFace (a :: r) a.2 ≠ a.2 → 1 ≤ flips (a :: r) := by
  intro r
  induction r with
  | nil => intro a h; simp [lastFace] at h
  | cons q r ih =>
    intro a h
    have hn := flips_nonneg (q :: r)
    simp only [flips]
    by_cases e : a.2 = q.2
    · simp only [lastFace] at h
      rw [lastFace_default q r a.2 q.2, e] at h
      have := ih q h
      simp only [e, ite_true]; omega
    · simp only [e, ite_false]; omega

/-- A creepage requirement between conductors that may sit on opposite faces of a board `t` thick. -/
structure Creep3Spec where
  base : CreepSpec
  t : Int
  /-- the conductors are on opposite faces -/
  opposite : Bool

/-- What the thickness adds for certain. -/
def lift (s : Creep3Spec) : Int := if s.opposite then s.t else 0

def creepBound3 (s : Creep3Spec) : Int := creepBound s.base + lift s

def checkCreepage3 (s : Creep3Spec) : Bool :=
  decide (0 ≤ s.t) && checkCreepage { s.base with req := s.base.req - lift s }

/-- Every path from `a` to `b` over the two faces and through the thickness, of any shape and with
any number of wall crossings, is at least `req` long. -/
def Valid_Creepage3 (s : Creep3Spec) : Prop :=
  ∀ (c : Int), 0 < c → ∀ (fa : Bool) (r : List (Pt × Bool)) (U : Int),
    lastPt (s.base.a :: r.map Prod.fst) s.base.a = s.base.b →
    (s.opposite = true → lastFace ((s.base.a, fa) :: r) fa ≠ fa) →
    PathOK s.base.slot (s.base.a :: r.map Prod.fst) →
    Len3 c s.t ((s.base.a, fa) :: r) U → c * s.base.req ≤ U

/-- **Creepage over both faces is sound.** -/
theorem checkCreepage3_sound {s : Creep3Spec} (h : checkCreepage3 s = true) :
    Valid_Creepage3 s := by
  simp only [checkCreepage3, Bool.and_eq_true, decide_eq_true_eq] at h
  obtain ⟨ht, hb⟩ := h
  have hv := checkCreepage_sound hb
  intro c hc fa r U hl hop hok hlen
  have hp := len3_proj hlen
  simp only [List.map_cons] at hp
  have h1 := hv c hc (r.map Prod.fst) _ hl hok hp
  simp only at h1
  have hct : 0 ≤ c * s.t := Int.mul_nonneg (by omega) ht
  have hF := flips_nonneg ((s.base.a, fa) :: r)
  have hlift : c * lift s ≤ c * s.t * flips ((s.base.a, fa) :: r) := by
    simp only [lift]
    by_cases ho : s.opposite = true
    · have h1' := flips_pos r (s.base.a, fa) (hop ho)
      have := mul_le_mul_left_nonneg hct h1'
      simp only [ho, ite_true]; omega
    · have := Int.mul_nonneg hct hF
      simp only [ho]; simp; omega
  have e : c * (s.base.req - lift s) = c * s.base.req - c * lift s := by grind
  omega

end Eda
