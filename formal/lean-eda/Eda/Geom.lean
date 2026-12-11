import Eda.Arith
/-!
# Exact planar geometry on the nanometre lattice

Points are integer nanometre coordinates. A routed track is a *capsule* (all points within half
the track width of the centre-line segment), characterised exactly with integer arithmetic. The
key results are

* `capsule_cross_sq` : a capsule point is within `r` of the supporting line (Lagrange identity);
* `capsule_bbox`     : a capsule point is within the `r`-inflated bounding box of the segment;
* `cross_ge_corner` / `cross_le_corner` : an affine form on a box is bounded by its corner values;
* `capsuleClearsRect_sound` : the separating-axis test certifies real Euclidean disjointness.

Rust mirror: `native/host/src/kicad/formal/geom.rs`.
-/
namespace Eda

structure Pt where
  x : Int
  y : Int
  deriving Repr, DecidableEq, Inhabited

/-- Closed axis-aligned rectangle `[x0,x1] × [y0,y1]`. -/
structure Rect where
  x0 : Int
  y0 : Int
  x1 : Int
  y1 : Int
  deriving Repr, DecidableEq, Inhabited

def Rect.Mem (p : Pt) (r : Rect) : Prop := r.x0 ≤ p.x ∧ p.x ≤ r.x1 ∧ r.y0 ≤ p.y ∧ p.y ≤ r.y1
instance : Membership Pt Rect := ⟨fun r p => Rect.Mem p r⟩
theorem Rect.mem_def {p : Pt} {r : Rect} :
    p ∈ r ↔ r.x0 ≤ p.x ∧ p.x ≤ r.x1 ∧ r.y0 ≤ p.y ∧ p.y ≤ r.y1 := Iff.rfl

def Rect.inflate (r : Rect) (d : Int) : Rect := ⟨r.x0 - d, r.y0 - d, r.x1 + d, r.y1 + d⟩

/-- Decidable AABB disjointness. -/
def rectsDisjoint (a b : Rect) : Bool :=
  decide (a.x1 < b.x0) || decide (b.x1 < a.x0) || decide (a.y1 < b.y0) || decide (b.y1 < a.y0)

/-- Soundness: disjoint boxes share no point. -/
theorem rectsDisjoint_sound {a b : Rect} (h : rectsDisjoint a b = true) :
    ∀ p : Pt, p ∈ a → p ∈ b → False := by
  intro p ha hb
  simp only [rectsDisjoint, Bool.or_eq_true, decide_eq_true_eq] at h
  simp only [Rect.mem_def] at ha hb; omega

/-- Completeness with witness: if the test fails on non-empty boxes, a common point exists. -/
theorem rectsDisjoint_complete {a b : Rect} (ha : a.x0 ≤ a.x1 ∧ a.y0 ≤ a.y1)
    (hb : b.x0 ≤ b.x1 ∧ b.y0 ≤ b.y1) (h : rectsDisjoint a b = false) :
    (⟨max a.x0 b.x0, max a.y0 b.y0⟩ : Pt) ∈ a ∧ (⟨max a.x0 b.x0, max a.y0 b.y0⟩ : Pt) ∈ b := by
  simp only [rectsDisjoint, Bool.or_eq_false_iff, decide_eq_false_iff_not] at h
  simp only [Rect.mem_def]; omega

/-- Twice the signed area of triangle `a b p` (orientation predicate). -/
def cross (a b p : Pt) : Int := (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
def dot (a b p : Pt) : Int := (b.x - a.x) * (p.x - a.x) + (b.y - a.y) * (p.y - a.y)
def dist2 (a b : Pt) : Int := (b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y)

theorem dist2_nonneg (a b : Pt) : 0 ≤ dist2 a b := by
  have := sq_nonneg (b.x - a.x); have := sq_nonneg (b.y - a.y); simp only [dist2]; omega

theorem cross_swap (a b p : Pt) : cross b a p = -cross a b p := by simp only [cross]; grind

/-- Alternate form of `cross` based at `p`; every sign argument in the parity proof uses it. -/
theorem cross_alt (a b p : Pt) :
    cross a b p = (a.x - p.x) * (b.y - p.y) + (p.y - a.y) * (b.x - p.x) := by
  simp only [cross]; grind

/-- **Exact capsule membership.** `p` is within Euclidean distance `r` of segment `a b`. The
three branches are the two end caps and the slab, each cleared of denominators. -/
def InCapsule (a b : Pt) (r : Int) (p : Pt) : Prop :=
  if dot a b p ≤ 0 then dist2 a p ≤ r * r
  else if dist2 a b ≤ dot a b p then dist2 b p ≤ r * r
  else cross a b p * cross a b p ≤ r * r * dist2 a b

instance (a b : Pt) (r : Int) (p : Pt) : Decidable (InCapsule a b r p) := by
  unfold InCapsule; infer_instance

/-- Lagrange identity: `cross² + dot² = |b-a|² |p-a|²`. -/
theorem lagrange (a b p : Pt) :
    cross a b p * cross a b p + dot a b p * dot a b p = dist2 a b * dist2 a p := by
  simp only [cross, dot, dist2]; grind

theorem lagrange_b (a b p : Pt) :
    cross a b p * cross a b p + (dot a b p - dist2 a b) * (dot a b p - dist2 a b)
      = dist2 a b * dist2 b p := by
  simp only [cross, dot, dist2]; grind

/-- A capsule point is within `r` of the supporting line (in cleared-denominator form). -/
theorem capsule_cross_sq {a b : Pt} {r : Int} {p : Pt} (h : InCapsule a b r p) :
    cross a b p * cross a b p ≤ r * r * dist2 a b := by
  unfold InCapsule at h
  have hL := dist2_nonneg a b
  split at h
  · have e := lagrange a b p
    have h1 := sq_nonneg (dot a b p)
    have h2 : dist2 a b * dist2 a p ≤ dist2 a b * (r * r) := mul_le_mul_left_nonneg hL h
    grind
  · split at h
    · have e := lagrange_b a b p
      have h1 := sq_nonneg (dot a b p - dist2 a b)
      have h2 : dist2 a b * dist2 b p ≤ dist2 a b * (r * r) := mul_le_mul_left_nonneg hL h
      grind
    · exact h

theorem abs_le_of_dist2 {a p : Pt} {r : Int} (hr : 0 ≤ r) (h : dist2 a p ≤ r * r) :
    (-r ≤ p.x - a.x ∧ p.x - a.x ≤ r) ∧ (-r ≤ p.y - a.y ∧ p.y - a.y ≤ r) := by
  simp only [dist2] at h
  have h1 := sq_nonneg (p.x - a.x); have h2 := sq_nonneg (p.y - a.y)
  exact ⟨sq_le_sq_bound hr (by omega), sq_le_sq_bound hr (by omega)⟩

/-- A capsule point lies in the bounding box of the segment inflated by the radius. -/
theorem capsule_bbox {a b : Pt} {r : Int} {p : Pt} (hr : 0 ≤ r) (h : InCapsule a b r p) :
    min a.x b.x - r ≤ p.x ∧ p.x ≤ max a.x b.x + r ∧ min a.y b.y - r ≤ p.y ∧ p.y ≤ max a.y b.y + r := by
  have hc := capsule_cross_sq h
  unfold InCapsule at h
  split at h
  · have := abs_le_of_dist2 hr h; omega
  · rename_i ht
    split at h
    · have := abs_le_of_dist2 hr h; omega
    · rename_i htL
      -- slab: decompose p - a along the segment and its normal
      have hL : 0 < dist2 a b := by omega
      have hrL : 0 ≤ r * dist2 a b := Int.mul_nonneg hr (by omega)
      have ex : dist2 a b * (p.x - a.x) = dot a b p * (b.x - a.x) - cross a b p * (b.y - a.y) := by
        simp only [cross, dot, dist2]; grind
      have ey : dist2 a b * (p.y - a.y) = dot a b p * (b.y - a.y) + cross a b p * (b.x - a.x) := by
        simp only [cross, dot, dist2]; grind
      have hdy2 : (b.y - a.y) * (b.y - a.y) ≤ dist2 a b := by
        have := sq_nonneg (b.x - a.x); simp only [dist2]; omega
      have hdx2 : (b.x - a.x) * (b.x - a.x) ≤ dist2 a b := by
        have := sq_nonneg (b.y - a.y); simp only [dist2]; omega
      have hcc := sq_nonneg (cross a b p)
      have bnd : ∀ d : Int, d * d ≤ dist2 a b →
          -(r * dist2 a b) ≤ cross a b p * d ∧ cross a b p * d ≤ r * dist2 a b := by
        intro d hd
        apply sq_le_sq_bound hrL
        have s1 : cross a b p * cross a b p * (d * d) ≤ cross a b p * cross a b p * dist2 a b :=
          mul_le_mul_left_nonneg hcc hd
        have s2 : cross a b p * cross a b p * dist2 a b ≤ r * r * dist2 a b * dist2 a b :=
          mul_le_mul_right_nonneg (by omega) hc
        grind
      have bx := bnd _ hdy2
      have by' := bnd _ hdx2
      -- t * d between 0 and L * d
      have tb : ∀ d : Int, (0 ≤ dot a b p * d ∧ dot a b p * d ≤ dist2 a b * d) ∨
          (dist2 a b * d ≤ dot a b p * d ∧ dot a b p * d ≤ 0) := by
        intro d
        have := mul_between (x := dot a b p) (lo := 0) (hi := dist2 a b) (k := d) (by omega) (by omega)
        simp only [Int.zero_mul] at this; exact this
      have sg : ∀ d : Int, (0 ≤ d → 0 ≤ dist2 a b * d) ∧ (d ≤ 0 → dist2 a b * d ≤ 0) := by
        intro d
        exact ⟨fun h => Int.mul_nonneg (by omega) h,
          fun h => by have := mul_le_mul_left_nonneg (a := dist2 a b) (by omega) h; omega⟩
      have tx := tb (b.x - a.x)
      have ty := tb (b.y - a.y)
      have sx := sg (b.x - a.x)
      have sy := sg (b.y - a.y)
      have key : ∀ (u d : Int), dist2 a b * u ≤ dist2 a b * (max 0 d + r) → u ≤ max 0 d + r :=
        fun u d hh => le_of_mul_le_mul_pos hL hh
      have key2 : ∀ (u d : Int), dist2 a b * (min 0 d - r) ≤ dist2 a b * u → min 0 d - r ≤ u :=
        fun u d hh => le_of_mul_le_mul_pos hL hh
      have m1 : dist2 a b * (max 0 (b.x - a.x) + r) =
          dist2 a b * max 0 (b.x - a.x) + r * dist2 a b := by grind
      have m2 : dist2 a b * (min 0 (b.x - a.x) - r) =
          dist2 a b * min 0 (b.x - a.x) - r * dist2 a b := by grind
      have m3 : dist2 a b * (max 0 (b.y - a.y) + r) =
          dist2 a b * max 0 (b.y - a.y) + r * dist2 a b := by grind
      have m4 : dist2 a b * (min 0 (b.y - a.y) - r) =
          dist2 a b * min 0 (b.y - a.y) - r * dist2 a b := by grind
      have mx : ∀ d : Int, (max 0 d = 0 ∧ min 0 d = d ∧ d ≤ 0) ∨ (max 0 d = d ∧ min 0 d = 0 ∧ 0 ≤ d) := by
        intro d; omega
      have z : dist2 a b * 0 = 0 := Int.mul_zero _
      have X1 : p.x - a.x ≤ max 0 (b.x - a.x) + r := by
        apply key; rw [m1, ex]
        rcases mx (b.x - a.x) with ⟨e1, _, _⟩ | ⟨e1, _, _⟩ <;> rw [e1] <;> omega
      have X2 : min 0 (b.x - a.x) - r ≤ p.x - a.x := by
        apply key2; rw [m2, ex]
        rcases mx (b.x - a.x) with ⟨_, e1, _⟩ | ⟨_, e1, _⟩ <;> rw [e1] <;> omega
      have Y1 : p.y - a.y ≤ max 0 (b.y - a.y) + r := by
        apply key; rw [m3, ey]
        rcases mx (b.y - a.y) with ⟨e1, _, _⟩ | ⟨e1, _, _⟩ <;> rw [e1] <;> omega
      have Y2 : min 0 (b.y - a.y) - r ≤ p.y - a.y := by
        apply key2; rw [m4, ey]
        rcases mx (b.y - a.y) with ⟨_, e1, _⟩ | ⟨_, e1, _⟩ <;> rw [e1] <;> omega
      omega

def Rect.corners (r : Rect) : List Pt := [⟨r.x0, r.y0⟩, ⟨r.x1, r.y0⟩, ⟨r.x0, r.y1⟩, ⟨r.x1, r.y1⟩]

/-- An affine form on a box is at least its value at some corner. -/
theorem cross_ge_corner (a b : Pt) {p : Pt} {r : Rect} (hp : p ∈ r) :
    ∃ c ∈ r.corners, cross a b c ≤ cross a b p := by
  simp only [Rect.mem_def] at hp
  have key : ∀ cx cy : Int, 0 ≤ (b.x - a.x) * (p.y - cy) → 0 ≤ (b.y - a.y) * (cx - p.x) →
      cross a b ⟨cx, cy⟩ ≤ cross a b p := by
    intro cx cy h1 h2; simp only [cross]; grind
  rcases Int.le_total 0 (b.x - a.x) with hA | hA <;> rcases Int.le_total 0 (b.y - a.y) with hB | hB
  · exact ⟨⟨r.x1, r.y0⟩, by simp [Rect.corners],
      key _ _ (Int.mul_nonneg hA (by omega)) (Int.mul_nonneg hB (by omega))⟩
  · exact ⟨⟨r.x0, r.y0⟩, by simp [Rect.corners],
      key _ _ (Int.mul_nonneg hA (by omega)) (Int.mul_nonneg_of_nonpos_of_nonpos hB (by omega))⟩
  · exact ⟨⟨r.x1, r.y1⟩, by simp [Rect.corners],
      key _ _ (Int.mul_nonneg_of_nonpos_of_nonpos hA (by omega)) (Int.mul_nonneg hB (by omega))⟩
  · exact ⟨⟨r.x0, r.y1⟩, by simp [Rect.corners],
      key _ _ (Int.mul_nonneg_of_nonpos_of_nonpos hA (by omega))
        (Int.mul_nonneg_of_nonpos_of_nonpos hB (by omega))⟩

/-- An affine form on a box is at most its value at some corner. -/
theorem cross_le_corner (a b : Pt) {p : Pt} {r : Rect} (hp : p ∈ r) :
    ∃ c ∈ r.corners, cross a b p ≤ cross a b c := by
  obtain ⟨c, hc, h⟩ := cross_ge_corner b a hp
  exact ⟨c, hc, by have e1 := cross_swap a b c; have e2 := cross_swap a b p; omega⟩

/-- Bounding boxes (inflated by `r`) are separated. -/
def bboxSeparated (a b : Pt) (r : Int) (m : Rect) : Bool :=
  decide (max a.x b.x + r < m.x0) || decide (m.x1 < min a.x b.x - r) ||
  decide (max a.y b.y + r < m.y0) || decide (m.y1 < min a.y b.y - r)

/-- All four corners of `m` are strictly more than `r` to the same side of line `a b`. -/
def sideSeparated (a b : Pt) (r : Int) (m : Rect) : Bool :=
  (m.corners.all fun c => decide (0 < cross a b c) && decide (r * r * dist2 a b < cross a b c * cross a b c)) ||
  (m.corners.all fun c => decide (cross a b c < 0) && decide (r * r * dist2 a b < cross a b c * cross a b c))

/-- Separating-axis clearance test between a track capsule and a rectangle. -/
def capsuleClearsRect (a b : Pt) (r : Int) (m : Rect) : Bool :=
  decide (0 ≤ r) && (bboxSeparated a b r m || sideSeparated a b r m)

/-- **Soundness of the clearance test**: no lattice point of the rectangle is within Euclidean
distance `r` of the segment. -/
theorem capsuleClearsRect_sound {a b : Pt} {r : Int} {m : Rect}
    (h : capsuleClearsRect a b r m = true) : ∀ p : Pt, p ∈ m → ¬ InCapsule a b r p := by
  intro p hp hcap
  simp only [capsuleClearsRect, Bool.and_eq_true, decide_eq_true_eq, Bool.or_eq_true] at h
  obtain ⟨hr, h⟩ := h
  rcases h with h | h
  · have hb := capsule_bbox hr hcap
    simp only [bboxSeparated, Bool.or_eq_true, decide_eq_true_eq] at h
    simp only [Rect.mem_def] at hp; omega
  · have hc := capsule_cross_sq hcap
    simp only [sideSeparated, Bool.or_eq_true, List.all_eq_true, Bool.and_eq_true,
      decide_eq_true_eq] at h
    rcases h with h | h
    · obtain ⟨c, hcm, hle⟩ := cross_ge_corner a b hp
      obtain ⟨h1, h2⟩ := h c hcm
      have := sq_le_sq_of_abs (x := cross a b c) (y := cross a b p) (by omega) hle
      omega
    · obtain ⟨c, hcm, hle⟩ := cross_le_corner a b hp
      obtain ⟨h1, h2⟩ := h c hcm
      have := sq_le_sq_of_abs (x := -cross a b c) (y := -cross a b p) (by omega) (by omega)
      have e1 : -cross a b c * -cross a b c = cross a b c * cross a b c := by grind
      have e2 : -cross a b p * -cross a b p = cross a b p * cross a b p := by grind
      omega

/-- Witness-producing partial converse: a segment endpoint inside the rectangle is a real violation. -/
theorem endpoint_in_capsule (a b : Pt) {r : Int} (hr : 0 ≤ r) : InCapsule a b r a := by
  unfold InCapsule
  have h0 : dot a b a = 0 := by simp only [dot]; grind
  have h1 : dist2 a a = 0 := by simp only [dist2]; grind
  rw [h0, h1]; simp only [Int.le_refl, ite_true]; exact Int.mul_nonneg hr hr

end Eda
