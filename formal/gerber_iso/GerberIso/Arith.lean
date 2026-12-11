/-
  GerberIso.Arith — the few facts of integer arithmetic the geometry needs.
  Core Lean only (no Mathlib): `omega` for the linear part, `grind` for ring identities.
-/
namespace GerberIso

theorem sq_nn (x : Int) : 0 ≤ x * x := by
  rcases Int.le_total 0 x with h | h
  · exact Int.mul_nonneg h h
  · exact Int.mul_nonneg_of_nonpos_of_nonpos h h

/-- `x² ≤ g²` and `0 ≤ g` give `x ≤ g` (no square roots anywhere in the kernel). -/
theorem le_of_sq_le {x g : Int} (hg : 0 ≤ g) (h : x * x ≤ g * g) : x ≤ g := by
  apply Int.not_lt.mp; intro hlt
  have : g * g < x * x := Int.mul_self_lt_mul_self hg hlt
  omega

/-- Cauchy–Schwarz in the plane, as an integer inequality. -/
theorem cauchy (a b c d : Int) : (a * c + b * d) * (a * c + b * d) ≤ (a * a + b * b) * (c * c + d * d) := by
  have h : 0 ≤ (a * d - b * c) * (a * d - b * c) := sq_nn _
  grind

theorem mul_le_mul_left' {a b c : Int} (h : a ≤ b) (hc : 0 ≤ c) : c * a ≤ c * b :=
  Int.mul_le_mul_of_nonneg_left h hc

theorem le_of_mul_le_mul_pos {a b c : Int} (hc : 0 < c) (h : c * a ≤ c * b) : a ≤ b :=
  Int.le_of_mul_le_mul_left h hc

end GerberIso
