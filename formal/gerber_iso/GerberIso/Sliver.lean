/-
  GerberIso.Sliver — what an exact nanometre predicate sees that a sampled one cannot.

  A raster checker (Backplane's `gerber/compare.rs`: 25 µm cells, a 2-cell slack, 0.3 mm specks
  dropped) knows a shape by the grid points it covers.  `RasterSees cell ox oy P`: some point of the
  grid of pitch `cell` through `(ox, oy)` lies in `P`.

  * `sliver_short_unseen`   for EVERY grid, a sliver thinner than the pitch (`t + 2 ≤ cell`, any length)
                            bridges two pads — a short, proved — and covers no grid point.
  * `hairline_cut_unseen`   for EVERY grid, a clear (LPC) slot thinner than the pitch cuts a plane in
                            two — no copper atom on one side touches any on the other, proved — and the
                            sampled image of the cut plane is the sampled image of the whole plane.
  * `one_nm_gap`, `disc_apart`
                            1 nm of gap is a gap; discs are apart exactly by the integer inequality.
-/
import GerberIso.Iso

namespace GerberIso

/-- The axis-aligned rectangle `[x0, x1] × [y0, y1]` (nm) as four half-planes. -/
def box (x0 y0 x1 y1 : Int) : List HP := [⟨1, 0, x1⟩, ⟨-1, 0, -x0⟩, ⟨0, 1, y1⟩, ⟨0, -1, -y0⟩]

theorem box_cov (x0 y0 x1 y1 : Int) (p : Pt) :
    polyCov (box x0 y0 x1 y1) p = true ↔ (x0 ≤ p.x ∧ p.x ≤ x1 ∧ y0 ≤ p.y ∧ p.y ≤ y1) := by
  simp only [polyCov, box, List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true, HP.test_iff]
  omega

/-- Some point of the sampling grid (pitch `cell`, through `(ox, oy)`) lies in the primitive. -/
def RasterSees (cell ox oy : Int) (P : Prim) : Prop :=
  ∃ i j : Int, P.covers ⟨ox + i * cell, oy + j * cell⟩ = true

/-- No multiple of `cell` falls in `[1, t + 1]` when `t + 2 ≤ cell`. -/
theorem no_multiple {cell t j : Int} (_ht : 0 ≤ t) (hc : t + 2 ≤ cell) : ¬ (1 ≤ j * cell ∧ j * cell ≤ 1 + t) := by
  rintro ⟨h1, h2⟩
  rcases Int.le_total j 0 with hj | hj
  · have : j * cell ≤ 0 * cell := Int.mul_le_mul_of_nonneg_right hj (by omega)
    omega
  · by_cases hj' : 0 < j
    · have : 1 * cell ≤ j * cell := Int.mul_le_mul_of_nonneg_right (by omega) (by omega)
      omega
    · have : j = 0 := by omega
      subst this; omega

/-- **1 nm of gap is a gap.** Two rectangles a whole nanometre apart share no point. -/
theorem one_nm_gap {x0 y0 x1 y1 x0' y0' x1' y1' : Int} (hg : x1 + 1 ≤ x0') :
    ¬ Touch (.poly (box x0 y0 x1 y1)) (.poly (box x0' y0' x1' y1')) := by
  rintro ⟨p, h1, h2⟩
  simp only [Prim.covers, box_cov] at h1 h2
  omega

/-- **Discs, exactly.** Centres farther apart than the radii's sum (as integers: `4·dist² > (d1+d2)²`)
means no contact; there is no tolerance to tune. -/
theorem disc_apart {c1 c2 : Pt} {d1 d2 : Int} (h1 : 0 ≤ d1) (h2 : 0 ≤ d2)
    (h : (d1 + d2) * (d1 + d2) < 4 * ((c2.x - c1.x) * (c2.x - c1.x) + (c2.y - c1.y) * (c2.y - c1.y))) :
    ¬ Touch (.cap c1 c1 d1) (.cap c2 c2 d2) := fun ht => by
  have := disc_touch_dist h1 h2 ht
  omega

/-! ### Two nodes that do not touch are not connected -/

theorem two_apart {A B : Prim} (h : ¬ Touch A B) : ¬ Conn [.cu 0 A, .cu 0 B] 0 1 := by
  intro hr
  have : (0 : Nat) = 1 := by
    apply Reach.lab_const (E := J [.cu 0 A, .cu 0 B]) (lab := id) _ hr
    rintro a b ⟨x, y, hx, hy, _, ht⟩
    match a, b with
    | 0, 0 => rfl
    | 1, 1 => rfl
    | 0, 1 => simp at hx hy; subst hx hy; exact absurd ht h
    | 1, 0 => simp at hx hy; subst hx hy; exact absurd ht.symm h
    | (_ + 2), _ => simp at hx
    | 0, (_ + 2) => simp at hy
    | 1, (_ + 2) => simp at hy
  omega

/-! ### The sliver short -/

/-- **A sliver short that no grid sees.** Pads `A` and `B`, `g ≥ 1` nm apart, `2H + t` tall. A sliver
`S` of thickness `t` nm (`t = 100` is the 100 nm sliver) spans the gap. For any sampling grid with
`t + 2 ≤ cell`, put the sliver just above a grid row. Then

* without the sliver the pads are apart (not connected);
* with it they are connected: a short, with its two witness points in exact nm;
* no point of the grid lies in the sliver: the sampled image does not have it at all. -/
theorem sliver_short_unseen (cell ox oy x0 g W H t : Int)
    (hg : 1 ≤ g) (hW : 0 ≤ W) (hH : 0 ≤ H) (ht : 0 ≤ t) (hc : t + 2 ≤ cell) :
    let y := oy + 1
    let A := Prim.poly (box (x0 - W) (y - H) x0 (y + t + H))
    let B := Prim.poly (box (x0 + g) (y - H) (x0 + g + W) (y + t + H))
    let S := Prim.poly (box x0 y (x0 + g) (y + t))
    ¬ Conn [.cu 0 A, .cu 0 B] 0 1 ∧
    Conn [.cu 0 A, .cu 0 B, .cu 0 S] 0 1 ∧
    checkWit A S ⟨x0, y⟩ = true ∧ checkWit S B ⟨x0 + g, y⟩ = true ∧
    ¬ RasterSees cell ox oy S := by
  intro y A B S
  have wA : checkWit A S ⟨x0, y⟩ = true := by
    simp only [checkWit, Bool.and_eq_true, A, S, Prim.covers, box_cov, y]; omega
  have wB : checkWit S B ⟨x0 + g, y⟩ = true := by
    simp only [checkWit, Bool.and_eq_true, B, S, Prim.covers, box_cov, y]; omega
  refine ⟨two_apart (one_nm_gap (by omega)), ?_, wA, wB, ?_⟩
  · have e1 : J [.cu 0 A, .cu 0 B, .cu 0 S] 0 2 := ⟨_, _, rfl, rfl, rfl, checkWit_sound wA⟩
    have e2 : J [.cu 0 A, .cu 0 B, .cu 0 S] 2 1 := ⟨_, _, rfl, rfl, rfl, checkWit_sound wB⟩
    exact (Reach.of_edge e1).trans (Reach.of_edge e2)
  · rintro ⟨i, j, hcov⟩
    simp only [S, Prim.covers, box_cov, y] at hcov
    exact no_multiple (j := j) ht hc ⟨by omega, by omega⟩

/-! ### The hairline cut -/

/-- A plane `[0, L] × [0, H]` and, drawn after it in clear polarity, a slot `[s, s + t] × [−1, H + 1]`. -/
def cutPlane (L H s t : Int) : List Obj :=
  [⟨true, [.poly (box 0 0 L H)]⟩, ⟨false, [.poly (box s (-1) (s + t) (H + 1))]⟩]

theorem cutPlane_occ (L H s t : Int) (p : Pt) :
    occ (cutPlane L H s t) p = true ↔ (0 ≤ p.x ∧ p.x ≤ L ∧ 0 ≤ p.y ∧ p.y ≤ H ∧ (p.x < s ∨ s + t < p.x)) := by
  have hQ := box_cov 0 0 L H p
  have hC := box_cov s (-1) (s + t) (H + 1) p
  simp only [occ, occFrom, cutPlane, List.foldl_cons, List.foldl_nil, paint, Obj.covers, List.any_cons,
    List.any_nil, Bool.or_false, Prim.covers]
  by_cases h1 : polyCov (box 0 0 L H) p = true <;> by_cases h2 : polyCov (box s (-1) (s + t) (H + 1)) p = true
  · simp only [h1, h2, ite_true]; have := hQ.mp h1; have := hC.mp h2; simp; omega
  · simp only [h1, h2, ite_true]; have := hQ.mp h1; have h2' := mt hC.mpr h2; simp; omega
  · simp only [h1, h2, ite_true]; have := hC.mp h2; simp; omega
  · simp only [h1, h2]; have h1' := mt hQ.mpr h1; simp; omega

/-- The atoms the engine makes of the cut plane, by side: every atom lies wholly left of the slot
(`x ≤ s − 1`) or wholly right of it (`x ≥ s + t + 1`), whatever the seam overlap `k`. -/
theorem cutPlane_atoms_sided (k : Nat) (L H s t : Int) (a : Prim) (ha : a ∈ atoms k (cutPlane L H s t)) :
    (∀ p, a.covers p = true → p.x ≤ s - 1) ∨ (∀ p, a.covers p = true → s + t + 1 ≤ p.x) := by
  simp only [atoms, cutPlane, clearPolys, residPrim, residPoly, cutPoly, cutGo, box, ite_true,
    List.flatMap_cons, List.flatMap_nil, List.append_nil, List.map_cons, List.map_nil, List.filterMap_cons,
    List.filterMap_nil, Bool.false_eq_true, ite_false, List.nil_append, List.cons_append, List.mem_cons,
    List.not_mem_nil, or_false] at ha
  rcases ha with rfl | rfl | rfl | rfl
  · right; intro p hp
    simp only [Prim.covers, polyCov, List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true,
      HP.test_iff, HP.neg] at hp
    omega
  · left; intro p hp
    simp only [Prim.covers, polyCov, List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true,
      HP.test_iff, HP.neg, HP.relax, HP.seam] at hp
    omega
  · left; intro p hp
    simp only [Prim.covers, polyCov, List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true,
      HP.test_iff, HP.neg, HP.relax, HP.seam] at hp
    omega
  · left; intro p hp
    simp only [Prim.covers, polyCov, List.all_cons, List.all_nil, Bool.and_true, Bool.and_eq_true,
      HP.test_iff, HP.neg, HP.relax, HP.seam] at hp
    omega

/-- **A hairline cut that no grid sees.** A clear slot of thickness `t ≥ 0` nm across a plane
(`0 < s`, `s + t < L`):

* no lattice point of the slot's columns is copper;
* the copper is in two parts at least `t + 2` nm apart in `x`;
* an atom with a point left of the slot and an atom with a point right of it do not touch
  (so no chain of the plane's atoms crosses the slot: the plane is severed — an open);
* for any sampling grid with `t + 2 ≤ cell` and the slot just right of a grid column
  (`s = ox + 1`), every grid point has the same value in the cut plane as in the whole plane:
  the sampled images are identical. -/
theorem hairline_cut_unseen (k : Nat) (cell ox oy L H t : Int) (ht : 0 ≤ t) (hc : t + 2 ≤ cell) :
    let s := ox + 1
    let objs := cutPlane L H s t
    (∀ p : Pt, s ≤ p.x → p.x ≤ s + t → occ objs p = false) ∧
    (∀ p q : Pt, occ objs p = true → occ objs q = true → p.x < s → s ≤ q.x → p.x + t + 2 ≤ q.x) ∧
    (∀ a ∈ atoms k objs, ∀ b ∈ atoms k objs, ∀ p q : Pt, a.covers p = true → p.x < s →
        b.covers q = true → s + t < q.x → ¬ Touch a b) ∧
    (∀ i j : Int, occ objs ⟨ox + i * cell, oy + j * cell⟩
        = polyCov (box 0 0 L H) ⟨ox + i * cell, oy + j * cell⟩) := by
  intro s objs
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro p h1 h2
    cases h : occ objs p with
    | false => rfl
    | true => have := (cutPlane_occ L H s t p).mp h; omega
  · intro p q hp hq h1 h2
    have := (cutPlane_occ L H s t p).mp hp
    have := (cutPlane_occ L H s t q).mp hq
    omega
  · intro a ha b hb p q hap hpx hbq hqx ⟨w, hwa, hwb⟩
    rcases cutPlane_atoms_sided k L H s t a ha with hA | hA
    · rcases cutPlane_atoms_sided k L H s t b hb with hB | hB
      · have := hB q hbq; omega
      · have := hA w hwa; have := hB w hwb; omega
    · have := hA p hap; omega
  · intro i j
    have hno : ¬ (1 ≤ i * cell ∧ i * cell ≤ 1 + t) := no_multiple ht hc
    have hQ := box_cov 0 0 L H ⟨ox + i * cell, oy + j * cell⟩
    have hO := cutPlane_occ L H s t ⟨ox + i * cell, oy + j * cell⟩
    cases h1 : polyCov (box 0 0 L H) ⟨ox + i * cell, oy + j * cell⟩ with
    | true =>
      have := hQ.mp h1
      apply hO.mpr
      simp only at this ⊢
      omega
    | false =>
      cases h2 : occ objs ⟨ox + i * cell, oy + j * cell⟩ with
      | false => rfl
      | true =>
        have := hO.mp h2
        have : polyCov (box 0 0 L H) ⟨ox + i * cell, oy + j * cell⟩ = true := hQ.mpr (by simp only at this ⊢; omega)
        rw [h1] at this; cases this

end GerberIso
