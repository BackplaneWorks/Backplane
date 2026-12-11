import Eda.Geom
/-!
# Filled polygons: even–odd interior and a discrete Jordan box lemma

Zone copper in KiCad is a filled polygon. Its interior is defined here by the even–odd crossing
rule with exact integer orientation predicates (`insideEO`). The central result is the

  **box lemma** (`insideEO_const_on_box`): if no polygon edge touches a rectangle, then the
  even–odd parity is the same at every lattice point of the rectangle.

It is what turns one sampled corner into a statement about *every* point: a zone fill that passes
`polyClearsRect` has no copper anywhere in a moat, and one that passes `polyCoversRect` leaves no
gap anywhere under a trace. The proof is a discrete Jordan-curve argument: for a unit step the
change in the crossing indicator of each edge is a coboundary `g a ⊕ g b` of a vertex potential
`g`, and a coboundary sums to zero around a closed chain.

Rust mirror: `native/host/src/kicad/formal/polygon.rs`.
-/
namespace Eda

/-- Half-open crossing rule: the rightward ray from `p` crosses edge `a b`. -/
def crosses (a b p : Pt) : Bool :=
  (decide (a.y ≤ p.y) && decide (p.y < b.y) && decide (0 < cross a b p)) ||
  (decide (b.y ≤ p.y) && decide (p.y < a.y) && decide (cross a b p < 0))

theorem crosses_iff (a b p : Pt) : crosses a b p = true ↔
    (a.y ≤ p.y ∧ p.y < b.y ∧ 0 < cross a b p) ∨ (b.y ≤ p.y ∧ p.y < a.y ∧ cross a b p < 0) := by
  simp only [crosses, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, and_assoc]

/-- Reversing an edge does not change whether a ray crosses it. -/
theorem crosses_symm (a b p : Pt) : crosses a b p = crosses b a p := by
  have e := cross_swap a b p
  rw [Bool.eq_iff_iff, crosses_iff, crosses_iff]; omega

/-- Parity (xor-fold) of an indicator over a list of edges. -/
def par (f : Pt × Pt → Bool) : List (Pt × Pt) → Bool
  | [] => false
  | e :: es => f e ^^ par f es

/-- Consecutive vertex pairs, closing back to `first`. -/
def chain (first : Pt) : List Pt → List (Pt × Pt)
  | [] => []
  | [v] => [(v, first)]
  | v :: w :: rest => (v, w) :: chain first (w :: rest)

/-- The closed edge cycle of a polygon given by its vertex list. -/
def edges : List Pt → List (Pt × Pt)
  | [] => []
  | v :: rest => chain v (v :: rest)

/-- Even–odd interior test (exact). -/
def insideEO (poly : List Pt) (p : Pt) : Bool := par (fun e => crosses e.1 e.2 p) (edges poly)

theorem par_xor (f f' : Pt × Pt → Bool) (es : List (Pt × Pt)) :
    (par f es ^^ par f' es) = par (fun e => f e ^^ f' e) es := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    simp only [par]; rw [← ih]
    cases f e <;> cases f' e <;> cases par f es <;> cases par f' es <;> rfl

theorem par_congr {f f' : Pt × Pt → Bool} {es : List (Pt × Pt)} (h : ∀ e ∈ es, f e = f' e) :
    par f es = par f' es := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    simp only [par]
    rw [h e (List.mem_cons_self), ih (fun e' he' => h e' (List.mem_cons_of_mem _ he'))]

/-- A coboundary telescopes along a chain. -/
theorem par_chain (g : Pt → Bool) (first : Pt) : ∀ (l : List Pt) (v : Pt),
    par (fun e => g e.1 ^^ g e.2) (chain first (v :: l)) = (g v ^^ g first) := by
  intro l
  induction l with
  | nil => intro v; simp [chain, par]
  | cons w rest ih =>
    intro v
    simp only [chain, par]; rw [ih w]
    cases g v <;> cases g w <;> cases g first <;> rfl

/-- **A coboundary sums to zero around a closed polygon.** -/
theorem par_coboundary (g : Pt → Bool) (poly : List Pt) :
    par (fun e => g e.1 ^^ g e.2) (edges poly) = false := by
  cases poly with
  | nil => rfl
  | cons v rest => simp only [edges]; rw [par_chain]; cases g v <;> rfl

/-- Sign rules for a product, packaged for `omega`. -/
theorem mul_sign (x y : Int) :
    (0 < x → 0 < y → 0 < x * y) ∧ (x < 0 → y < 0 → 0 < x * y) ∧
    (0 < x → y < 0 → x * y < 0) ∧ (x < 0 → 0 < y → x * y < 0) ∧
    (x = 0 → x * y = 0) ∧ (y = 0 → x * y = 0) := by
  refine ⟨Int.mul_pos, Int.mul_pos_of_neg_of_neg, Int.mul_neg_of_pos_of_neg,
    Int.mul_neg_of_neg_of_pos, ?_, ?_⟩
  · intro h; subst h; exact Int.zero_mul y
  · intro h; subst h; exact Int.mul_zero x

/-- The edge stays clear of the rectangle: bounding boxes separated, or the whole rectangle lies
strictly on one side of the supporting line. -/
def Avoid (a b : Pt) (m : Rect) : Prop :=
  (max a.x b.x < m.x0 ∨ m.x1 < min a.x b.x ∨ max a.y b.y < m.y0 ∨ m.y1 < min a.y b.y) ∨
  (∀ c ∈ m.corners, 0 < cross a b c) ∨ (∀ c ∈ m.corners, cross a b c < 0)

/-- Decidable edge-vs-rectangle clearance (the capsule test with zero radius). -/
def segAvoidsRect (a b : Pt) (m : Rect) : Bool := capsuleClearsRect a b 0 m

theorem avoid_of_segAvoidsRect {a b : Pt} {m : Rect} (h : segAvoidsRect a b m = true) :
    Avoid a b m := by
  simp only [segAvoidsRect, capsuleClearsRect, Bool.and_eq_true, decide_eq_true_eq,
    Bool.or_eq_true] at h
  rcases h.2 with h | h
  · left
    simp only [bboxSeparated, Bool.or_eq_true, decide_eq_true_eq] at h; omega
  · right
    simp only [sideSeparated, Bool.or_eq_true, List.all_eq_true, Bool.and_eq_true,
      decide_eq_true_eq] at h
    rcases h with h | h
    · exact Or.inl fun c hc => (h c hc).1
    · exact Or.inr fun c hc => (h c hc).1

/-- Under `Avoid`, the sign of `cross` is locked on the box or the bounding boxes are separated. -/
theorem avoid_cases {a b : Pt} {m : Rect} (h : Avoid a b m) (p q : Pt) (hp : p ∈ m) (hq : q ∈ m) :
    (max a.x b.x < m.x0 ∨ m.x1 < min a.x b.x ∨ max a.y b.y < m.y0 ∨ m.y1 < min a.y b.y) ∨
    (0 < cross a b p ∧ 0 < cross a b q) ∨ (cross a b p < 0 ∧ cross a b q < 0) := by
  rcases h with h | h | h
  · exact Or.inl h
  · right; left
    obtain ⟨c, hc, h1⟩ := cross_ge_corner a b hp
    obtain ⟨c', hc', h2⟩ := cross_ge_corner a b hq
    have := h c hc; have := h c' hc'; omega
  · right; right
    obtain ⟨c, hc, h1⟩ := cross_le_corner a b hp
    obtain ⟨c', hc', h2⟩ := cross_le_corner a b hq
    have := h c hc; have := h c' hc'; omega

/-- An upward-spanning edge strictly to the right of `p` is crossed with positive orientation. -/
theorem cross_up_right {a b p : Pt} (h1 : a.y ≤ p.y) (h2 : p.y < b.y) (h3 : p.x < a.x)
    (h4 : p.x < b.x) : 0 < cross a b p := by
  rw [cross_alt]
  have e1 : 0 < (a.x - p.x) * (b.y - p.y) := Int.mul_pos (by omega) (by omega)
  have e2 : 0 ≤ (p.y - a.y) * (b.x - p.x) := Int.mul_nonneg (by omega) (by omega)
  omega

theorem cross_up_left {a b p : Pt} (h1 : a.y ≤ p.y) (h2 : p.y < b.y) (h3 : a.x < p.x)
    (h4 : b.x < p.x) : cross a b p < 0 := by
  rw [cross_alt]
  have e1 : (a.x - p.x) * (b.y - p.y) < 0 := Int.mul_neg_of_neg_of_pos (by omega) (by omega)
  have e2 : 0 ≤ (p.y - a.y) * (p.x - b.x) := Int.mul_nonneg (by omega) (by omega)
  have e3 : (p.y - a.y) * (b.x - p.x) = -((p.y - a.y) * (p.x - b.x)) := by grind
  omega

theorem cross_down_right {a b p : Pt} (h1 : b.y ≤ p.y) (h2 : p.y < a.y) (h3 : p.x < a.x)
    (h4 : p.x < b.x) : cross a b p < 0 := by
  have := cross_up_right (a := b) (b := a) h1 h2 h4 h3
  have := cross_swap a b p; omega

theorem cross_down_left {a b p : Pt} (h1 : b.y ≤ p.y) (h2 : p.y < a.y) (h3 : a.x < p.x)
    (h4 : b.x < p.x) : 0 < cross a b p := by
  have := cross_up_left (a := b) (b := a) h1 h2 h4 h3
  have := cross_swap a b p; omega

/-- Sign of `cross` at a point level with `b`: decided by which side of `p` the vertex `b` is. -/
theorem cross_level_b {a b p : Pt} (h : b.y = p.y) :
    (a.y < p.y → ((p.x < b.x ↔ 0 < cross a b p) ∧ (b.x < p.x ↔ cross a b p < 0))) ∧
    (p.y < a.y → ((p.x < b.x ↔ cross a b p < 0) ∧ (b.x < p.x ↔ 0 < cross a b p))) ∧
    (a.y = p.y → cross a b p = 0) := by
  have e : cross a b p = (p.y - a.y) * (b.x - p.x) := by rw [cross_alt]; grind
  have s := mul_sign (p.y - a.y) (b.x - p.x)
  rw [e]; generalize (p.y - a.y) * (b.x - p.x) = t at *
  refine ⟨fun h1 => ?_, fun h1 => ?_, fun h1 => ?_⟩ <;>
    rcases Int.lt_trichotomy p.x b.x with h2 | h2 | h2 <;> omega

/-- Sign of `cross` at a point level with `a`. -/
theorem cross_level_a {a b p : Pt} (h : a.y = p.y) :
    (p.y < b.y → ((p.x < a.x ↔ 0 < cross a b p) ∧ (a.x < p.x ↔ cross a b p < 0))) ∧
    (b.y < p.y → ((p.x < a.x ↔ cross a b p < 0) ∧ (a.x < p.x ↔ 0 < cross a b p))) := by
  have e : cross a b p = (a.x - p.x) * (b.y - p.y) := by rw [cross_alt]; grind
  have s := mul_sign (a.x - p.x) (b.y - p.y)
  rw [e]; generalize (a.x - p.x) * (b.y - p.y) = t at *
  refine ⟨fun h1 => ?_, fun h1 => ?_⟩ <;>
    rcases Int.lt_trichotomy p.x a.x with h2 | h2 | h2 <;> omega

/-- Horizontal unit step: no avoided edge changes its crossing indicator. -/
theorem crosses_step_h {a b : Pt} {m : Rect} (h : Avoid a b m) (p q : Pt) (hp : p ∈ m) (hq : q ∈ m)
    (hx : q.x = p.x + 1) (hy : q.y = p.y) : crosses a b p = crosses a b q := by
  have hc := avoid_cases h p q hp hq
  simp only [Rect.mem_def] at hp hq
  rw [Bool.eq_iff_iff, crosses_iff, crosses_iff]
  rcases hc with (hc | hc | hc | hc) | hc | hc
  · -- edge entirely left of the box
    by_cases u : a.y ≤ p.y ∧ p.y < b.y
    · have := cross_up_left (a := a) (b := b) (p := p) u.1 u.2 (by omega) (by omega)
      have := cross_up_left (a := a) (b := b) (p := q) (by omega) (by omega) (by omega) (by omega); omega
    · by_cases d : b.y ≤ p.y ∧ p.y < a.y
      · have := cross_down_left (a := a) (b := b) (p := p) d.1 d.2 (by omega) (by omega)
        have := cross_down_left (a := a) (b := b) (p := q) (by omega) (by omega) (by omega) (by omega); omega
      · omega
  · by_cases u : a.y ≤ p.y ∧ p.y < b.y
    · have := cross_up_right (a := a) (b := b) (p := p) u.1 u.2 (by omega) (by omega)
      have := cross_up_right (a := a) (b := b) (p := q) (by omega) (by omega) (by omega) (by omega); omega
    · by_cases d : b.y ≤ p.y ∧ p.y < a.y
      · have := cross_down_right (a := a) (b := b) (p := p) d.1 d.2 (by omega) (by omega)
        have := cross_down_right (a := a) (b := b) (p := q) (by omega) (by omega) (by omega) (by omega); omega
      · omega
  · omega
  · omega
  · omega
  · omega

/-- Vertex potential for a vertical unit step from `p`. -/
def stepPot (p v : Pt) : Bool := decide (v.y = p.y + 1) && decide (p.x < v.x)

set_option maxHeartbeats 2000000 in
/-- Vertical unit step: the change of the crossing indicator is the coboundary of `stepPot`. -/
theorem crosses_step_v {a b : Pt} {m : Rect} (h : Avoid a b m) (p q : Pt) (hp : p ∈ m) (hq : q ∈ m)
    (hx : q.x = p.x) (hy : q.y = p.y + 1) :
    (crosses a b p ^^ crosses a b q) = (stepPot p a ^^ stepPot p b) := by
  have hc := avoid_cases h p q hp hq
  simp only [Rect.mem_def] at hp hq
  have key : ((crosses a b p = true ↔ crosses a b q = true) ↔
      (stepPot p a = true ↔ stepPot p b = true)) := by
    simp only [crosses_iff, stepPot, Bool.and_eq_true, decide_eq_true_eq]
    rcases hc with (hc | hc | hc | hc) | hc
    · -- edge entirely left of the box: both potentials vanish, both crossings fail
      have f1 : a.y ≤ p.y → p.y < b.y → cross a b p < 0 :=
        fun h1 h2 => cross_up_left h1 h2 (by omega) (by omega)
      have f2 : a.y ≤ q.y → q.y < b.y → cross a b q < 0 :=
        fun h1 h2 => cross_up_left h1 h2 (by omega) (by omega)
      have f3 : b.y ≤ p.y → p.y < a.y → 0 < cross a b p :=
        fun h1 h2 => cross_down_left h1 h2 (by omega) (by omega)
      have f4 : b.y ≤ q.y → q.y < a.y → 0 < cross a b q :=
        fun h1 h2 => cross_down_left h1 h2 (by omega) (by omega)
      generalize cross a b p = cp at *; generalize cross a b q = cq at *
      rcases Int.lt_trichotomy a.y q.y with h1 | h1 | h1 <;>
        rcases Int.lt_trichotomy b.y q.y with h2 | h2 | h2 <;> omega
    · have f1 : a.y ≤ p.y → p.y < b.y → 0 < cross a b p :=
        fun h1 h2 => cross_up_right h1 h2 (by omega) (by omega)
      have f2 : a.y ≤ q.y → q.y < b.y → 0 < cross a b q :=
        fun h1 h2 => cross_up_right h1 h2 (by omega) (by omega)
      have f3 : b.y ≤ p.y → p.y < a.y → cross a b p < 0 :=
        fun h1 h2 => cross_down_right h1 h2 (by omega) (by omega)
      have f4 : b.y ≤ q.y → q.y < a.y → cross a b q < 0 :=
        fun h1 h2 => cross_down_right h1 h2 (by omega) (by omega)
      generalize cross a b p = cp at *; generalize cross a b q = cq at *
      rcases Int.lt_trichotomy a.y q.y with h1 | h1 | h1 <;>
        rcases Int.lt_trichotomy b.y q.y with h2 | h2 | h2 <;> omega
    · omega
    · omega
    · -- the box is strictly on one side of the supporting line
      rcases Int.lt_trichotomy a.y q.y with h1 | h1 | h1 <;>
        rcases Int.lt_trichotomy b.y q.y with h2 | h2 | h2
      · omega
      · have := (cross_level_b (a := a) (b := b) (p := q) h2).1 h1; omega
      · omega
      · have := (cross_level_a (a := a) (b := b) (p := q) h1).2 h2; omega
      · have := (cross_level_b (a := a) (b := b) (p := q) h2).2.2 h1; omega
      · have := (cross_level_a (a := a) (b := b) (p := q) h1).1 h2; omega
      · omega
      · have := (cross_level_b (a := a) (b := b) (p := q) h2).2.1 h1; omega
      · omega
  revert key
  cases crosses a b p <;> cases crosses a b q <;> cases stepPot p a <;> cases stepPot p b <;> simp

/-! ### Seams

A filled zone with holes is written as one outline: each hole is joined to the outer boundary by a
*seam*, a segment walked once in each direction. A seam bounds nothing — its two passes cancel in
every parity count — so the edges that matter are those left after cancelling such pairs. -/

/-- One step of seam cancellation: an edge meets its own reverse and both go. -/
def cancelStep (e : Pt × Pt) (r : List (Pt × Pt)) : List (Pt × Pt) :=
  if (e.2, e.1) ∈ r then r.erase (e.2, e.1) else e :: r

/-- The edges of a cycle with every seam (an edge and its reverse) removed. -/
def cancel : List (Pt × Pt) → List (Pt × Pt)
  | [] => []
  | e :: es => cancelStep e (cancel es)

theorem par_erase (f : Pt × Pt → Bool) (x : Pt × Pt) :
    ∀ l : List (Pt × Pt), x ∈ l → par f l = (f x ^^ par f (l.erase x)) := by
  intro l
  induction l with
  | nil => intro h; cases h
  | cons y ys ih =>
    intro h
    by_cases hxy : y = x
    · subst hxy; simp [par]
    · have hx : x ∈ ys := by
        rcases List.mem_cons.mp h with h' | h'
        · exact absurd h'.symm hxy
        · exact h'
      have e : (y :: ys).erase x = y :: ys.erase x := by
        simp [hxy]
      rw [e]; simp only [par]; rw [ih hx]
      cases f y <;> cases f x <;> cases par f (ys.erase x) <;> rfl

/-- **Seams are invisible to any direction-blind parity count.** -/
theorem par_cancel (f : Pt × Pt → Bool) (hf : ∀ a b : Pt, f (a, b) = f (b, a)) :
    ∀ es : List (Pt × Pt), par f (cancel es) = par f es := by
  intro es
  induction es with
  | nil => rfl
  | cons e es ih =>
    simp only [cancel, cancelStep, par]
    by_cases h : (e.2, e.1) ∈ cancel es
    · simp only [h, ↓reduceIte]; rw [← ih, par_erase f _ _ h, hf e.2 e.1]
      cases f (e.1, e.2) <;> cases par f ((cancel es).erase (e.2, e.1)) <;> rfl
    · simp only [h, ↓reduceIte, par]; rw [ih]

/-- The edges of the polygon that bound something: its cycle without the seams. -/
def boundary (poly : List Pt) : List (Pt × Pt) := cancel (edges poly)

theorem insideEO_boundary (poly : List Pt) (p : Pt) :
    insideEO poly p = par (fun e => crosses e.1 e.2 p) (boundary poly) := by
  simp only [insideEO, boundary]
  exact (par_cancel (fun e => crosses e.1 e.2 p) (fun a b => crosses_symm a b p) _).symm

/-- Every bounding edge of the polygon avoids the rectangle (seams may run through it). -/
def polyAvoidsRect (poly : List Pt) (m : Rect) : Bool :=
  (boundary poly).all fun e => segAvoidsRect e.1 e.2 m

theorem insideEO_step_h {poly : List Pt} {m : Rect} (h : polyAvoidsRect poly m = true)
    (p q : Pt) (hp : p ∈ m) (hq : q ∈ m) (hx : q.x = p.x + 1) (hy : q.y = p.y) :
    insideEO poly p = insideEO poly q := by
  simp only [polyAvoidsRect, List.all_eq_true] at h
  rw [insideEO_boundary, insideEO_boundary]
  exact par_congr fun e he => crosses_step_h (avoid_of_segAvoidsRect (h e he)) p q hp hq hx hy

theorem insideEO_step_v {poly : List Pt} {m : Rect} (h : polyAvoidsRect poly m = true)
    (p q : Pt) (hp : p ∈ m) (hq : q ∈ m) (hx : q.x = p.x) (hy : q.y = p.y + 1) :
    insideEO poly p = insideEO poly q := by
  simp only [polyAvoidsRect, List.all_eq_true] at h
  have e1 : (insideEO poly p ^^ insideEO poly q) = false := by
    rw [insideEO_boundary, insideEO_boundary, par_xor]
    rw [par_congr (f' := fun e => stepPot p e.1 ^^ stepPot p e.2)
      (fun e he => crosses_step_v (avoid_of_segAvoidsRect (h e he)) p q hp hq hx hy)]
    -- the potential's coboundary is direction-blind, so the seams drop out of it too
    simp only [boundary]
    rw [par_cancel (fun e => stepPot p e.1 ^^ stepPot p e.2)
      (fun a b => by cases stepPot p a <;> cases stepPot p b <;> rfl)]
    exact par_coboundary (stepPot p) poly
  revert e1; cases insideEO poly p <;> cases insideEO poly q <;> simp

theorem insideEO_shift_x {poly : List Pt} {m : Rect} (h : polyAvoidsRect poly m = true) :
    ∀ (n : Nat) (p : Pt), p ∈ m → (⟨p.x + n, p.y⟩ : Pt) ∈ m →
      insideEO poly p = insideEO poly ⟨p.x + n, p.y⟩ := by
  intro n
  induction n with
  | zero => intro p _ _; cases p; simp
  | succ n ih =>
    intro p hp hq
    have hmid : (⟨p.x + n, p.y⟩ : Pt) ∈ m := by
      simp only [Rect.mem_def] at hp hq ⊢; omega
    rw [ih p hp hmid]
    exact insideEO_step_h h _ _ hmid hq (by simp only [Int.natCast_add]; omega) rfl

theorem insideEO_shift_y {poly : List Pt} {m : Rect} (h : polyAvoidsRect poly m = true) :
    ∀ (n : Nat) (p : Pt), p ∈ m → (⟨p.x, p.y + n⟩ : Pt) ∈ m →
      insideEO poly p = insideEO poly ⟨p.x, p.y + n⟩ := by
  intro n
  induction n with
  | zero => intro p _ _; cases p; simp
  | succ n ih =>
    intro p hp hq
    have hmid : (⟨p.x, p.y + n⟩ : Pt) ∈ m := by
      simp only [Rect.mem_def] at hp hq ⊢; omega
    rw [ih p hp hmid]
    exact insideEO_step_v h _ _ hmid hq rfl (by simp only [Int.natCast_add]; omega)

/-- **Box lemma (discrete Jordan).** If no bounding edge of the polygon touches the rectangle, the
even–odd parity is constant over all lattice points of the rectangle. -/
theorem insideEO_const_on_box {poly : List Pt} {m : Rect} (h : polyAvoidsRect poly m = true)
    (c p : Pt) (hc : c ∈ m) (hp : p ∈ m) : insideEO poly c = insideEO poly p := by
  -- go horizontally from `c` to `(p.x, c.y)`, then vertically to `p`
  have hmid : (⟨p.x, c.y⟩ : Pt) ∈ m := by simp only [Rect.mem_def] at hc hp ⊢; omega
  have hh : insideEO poly c = insideEO poly ⟨p.x, c.y⟩ := by
    rcases Int.le_total c.x p.x with hle | hle
    · have := insideEO_shift_x h (p.x - c.x).toNat c hc
        (by rw [Int.toNat_of_nonneg (by omega)]; simpa [show c.x + (p.x - c.x) = p.x by omega] using hmid)
      rw [Int.toNat_of_nonneg (by omega)] at this
      simpa [show c.x + (p.x - c.x) = p.x by omega] using this
    · have := insideEO_shift_x h (c.x - p.x).toNat ⟨p.x, c.y⟩ hmid
        (by rw [Int.toNat_of_nonneg (by omega)]
            simpa [show p.x + (c.x - p.x) = c.x by omega] using hc)
      rw [Int.toNat_of_nonneg (by omega)] at this
      have e : (⟨p.x + (c.x - p.x), c.y⟩ : Pt) = c := by
        cases c; simp; omega
      simp only [e] at this; exact this.symm
  have hv : insideEO poly ⟨p.x, c.y⟩ = insideEO poly p := by
    rcases Int.le_total c.y p.y with hle | hle
    · have := insideEO_shift_y h (p.y - c.y).toNat ⟨p.x, c.y⟩ hmid
        (by rw [Int.toNat_of_nonneg (by omega)]
            simpa [show c.y + (p.y - c.y) = p.y by omega] using hp)
      rw [Int.toNat_of_nonneg (by omega)] at this
      have e : (⟨p.x, c.y + (p.y - c.y)⟩ : Pt) = p := by
        cases p; simp; omega
      simp only [e] at this; exact this
    · have := insideEO_shift_y h (c.y - p.y).toNat p hp
        (by rw [Int.toNat_of_nonneg (by omega)]
            simpa [show p.y + (c.y - p.y) = c.y by omega] using hmid)
      rw [Int.toNat_of_nonneg (by omega)] at this
      simp only [show p.y + (c.y - p.y) = c.y by omega] at this; exact this.symm
  rw [hh, hv]

def Rect.nonempty (m : Rect) : Bool := decide (m.x0 ≤ m.x1) && decide (m.y0 ≤ m.y1)

/-- Checker: the filled polygon has no copper anywhere in the rectangle. -/
def polyClearsRect (poly : List Pt) (m : Rect) : Bool :=
  polyAvoidsRect poly m && !insideEO poly ⟨m.x0, m.y0⟩

/-- Checker: the filled polygon covers the whole rectangle. -/
def polyCoversRect (poly : List Pt) (m : Rect) : Bool :=
  m.nonempty && polyAvoidsRect poly m && insideEO poly ⟨m.x0, m.y0⟩

theorem polyClearsRect_sound {poly : List Pt} {m : Rect} (h : polyClearsRect poly m = true) :
    ∀ p : Pt, p ∈ m → insideEO poly p = false := by
  intro p hp
  simp only [polyClearsRect, Bool.and_eq_true, Bool.not_eq_true'] at h
  have hc : (⟨m.x0, m.y0⟩ : Pt) ∈ m := by simp only [Rect.mem_def] at hp ⊢; omega
  rw [← insideEO_const_on_box h.1 _ p hc hp]; exact h.2

theorem polyCoversRect_sound {poly : List Pt} {m : Rect} (h : polyCoversRect poly m = true) :
    ∀ p : Pt, p ∈ m → insideEO poly p = true := by
  intro p hp
  simp only [polyCoversRect, Bool.and_eq_true] at h
  have hc : (⟨m.x0, m.y0⟩ : Pt) ∈ m := by simp only [Rect.mem_def] at hp ⊢; omega
  rw [← insideEO_const_on_box h.1.2 _ p hc hp]; exact h.2

end Eda
