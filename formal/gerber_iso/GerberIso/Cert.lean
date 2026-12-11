/-
  GerberIso.Cert — the two certificates every verdict rests on.

  * a WITNESS that two primitives touch: a lattice point (exact nm coordinates) in both;
  * a SEPARATION certificate that they do not: half-planes checked to enclose each of them, and
    non-negative integer multipliers that combine those half-planes into `0 ≤ −k`, `k > 0`
    (Farkas' lemma, the easy direction).  The same certificate with one primitive shows a
    polygon is empty.

  The search for either (closest points, separating axes, multipliers) is not trusted: only these
  checkers are, and they are proved sound here.
-/
import GerberIso.Geom

namespace GerberIso

def checkWit (A B : Prim) (p : Pt) : Bool := A.covers p && B.covers p

theorem checkWit_sound {A B : Prim} {p : Pt} (h : checkWit A B p = true) : Touch A B := by
  simp only [checkWit, Bool.and_eq_true] at h
  exact ⟨p, h.1, h.2⟩

/-! ### Farkas -/

def sumA : List (Int × HP) → Int
  | [] => 0
  | lh :: t => lh.1 * lh.2.a + sumA t
def sumB : List (Int × HP) → Int
  | [] => 0
  | lh :: t => lh.1 * lh.2.b + sumB t
def sumC : List (Int × HP) → Int
  | [] => 0
  | lh :: t => lh.1 * lh.2.c + sumC t

/-- Multipliers `λᵢ ≥ 0` with `Σ λᵢ·(aᵢ, bᵢ) = 0` and `Σ λᵢ·cᵢ < 0`. -/
def farkas (ls : List (Int × HP)) : Bool :=
  ls.all (fun lh => decide (0 ≤ lh.1)) && decide (sumA ls = 0) && decide (sumB ls = 0) && decide (sumC ls < 0)

theorem farkas_comb {ls : List (Int × HP)} {p : Pt}
    (h : ∀ lh ∈ ls, 0 ≤ lh.1 ∧ lh.2.test p = true) : sumA ls * p.x + sumB ls * p.y ≤ sumC ls := by
  induction ls with
  | nil => simp [sumA, sumB, sumC]
  | cons lh t ih =>
    have ht := ih (fun x hx => h x (List.mem_cons_of_mem _ hx))
    obtain ⟨hl, htest⟩ := h lh (List.mem_cons_self ..)
    rw [HP.test_iff] at htest
    have := Int.mul_le_mul_of_nonneg_left htest hl
    simp only [sumA, sumB, sumC]
    grind

/-- No point satisfies all the half-planes of a list that passes `farkas`. -/
theorem farkas_sound {ls : List (Int × HP)} (hf : farkas ls = true) (p : Pt) :
    ¬ ∀ lh ∈ ls, lh.2.test p = true := by
  intro hall
  simp only [farkas, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hf
  obtain ⟨⟨⟨hl, ha⟩, hb⟩, hc⟩ := hf
  have := farkas_comb (ls := ls) (p := p) (fun lh hm => ⟨hl lh hm, hall lh hm⟩)
  rw [ha, hb] at this
  omega

/-! ### Separation -/

/-- A separation certificate: multipliers on half-planes enclosing the first primitive, and on
half-planes enclosing the second. -/
structure SepCert where
  ha : List (Int × HP)
  hb : List (Int × HP)
deriving Repr

def checkSep (A B : Prim) (c : SepCert) : Bool :=
  c.ha.all (fun lh => A.encl lh.2) && c.hb.all (fun lh => B.encl lh.2) && farkas (c.ha ++ c.hb)

theorem checkSep_sound {A B : Prim} {c : SepCert} (h : checkSep A B c = true) : ¬ Touch A B := by
  simp only [checkSep, Bool.and_eq_true, List.all_eq_true] at h
  obtain ⟨⟨hA, hB⟩, hf⟩ := h
  rintro ⟨p, hp1, hp2⟩
  apply farkas_sound hf p
  intro lh hm
  rcases List.mem_append.mp hm with hm | hm
  · exact encl_sound (hA lh hm) hp1
  · exact encl_sound (hB lh hm) hp2

/-- The same certificate for one primitive: it covers no lattice point. -/
def checkEmpty (A : Prim) (ls : List (Int × HP)) : Bool :=
  ls.all (fun lh => A.encl lh.2) && farkas ls

theorem checkEmpty_sound {A : Prim} {ls : List (Int × HP)} (h : checkEmpty A ls = true) (p : Pt) :
    A.covers p = false := by
  simp only [checkEmpty, Bool.and_eq_true, List.all_eq_true] at h
  cases hc : A.covers p with
  | false => rfl
  | true => exact absurd (fun lh hm => encl_sound (h.1 lh hm) hc) (farkas_sound h.2 p)

/-- A primitive inside a half-plane, and another inside the complement: the simplest separation
(one multiplier each). Used for "this stroke clears that edge". -/
theorem sep_of_encl {A B : Prim} {h : HP} (hA : A.encl h = true) (hB : B.encl h.neg = true) : ¬ Touch A B := by
  rintro ⟨p, hp1, hp2⟩
  have h1 := encl_sound hA hp1
  have h2 := encl_sound hB hp2
  rw [HP.neg_test, h1] at h2
  exact absurd h2 (by decide)

end GerberIso
