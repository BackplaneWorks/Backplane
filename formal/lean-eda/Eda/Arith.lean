/-!
# Exact integer arithmetic helpers

Every quantity in this development is an exact integer in a fixed unit (nanometres, microvolts,
milliohms, ...). There is no floating point anywhere, so the Rust transposition (`i128` arithmetic)
is bit-for-bit identical to what is proved here. Lean core has no `nlinarith`; the nonlinear facts
below are proved from product-sign lemmas and then closed by `grind`'s linear arithmetic over
monomials.
-/
namespace Eda

theorem sq_le_sq_bound {x r : Int} (hr : 0 ≤ r) (h : x * x ≤ r * r) : -r ≤ x ∧ x ≤ r := by
  constructor
  · apply Int.not_lt.mp; intro hlt
    have h1 : 0 < -x - r := by omega
    have h2 : 0 < (-x - r) * (-x - r) := Int.mul_pos h1 h1
    have h3 : 0 ≤ r * (-x - r) := Int.mul_nonneg hr (by omega)
    grind
  · apply Int.not_lt.mp; intro hlt
    have h1 : 0 < x - r := by omega
    have h2 : 0 < (x - r) * (x - r) := Int.mul_pos h1 h1
    have h3 : 0 ≤ r * (x - r) := Int.mul_nonneg hr (by omega)
    grind

theorem sq_nonneg (x : Int) : 0 ≤ x * x := by
  rcases Int.le_total 0 x with h | h
  · exact Int.mul_nonneg h h
  · exact Int.mul_nonneg_of_nonpos_of_nonpos h h

theorem sq_le_sq_of_abs {x y : Int} (h0 : 0 ≤ x) (h : x ≤ y) : x * x ≤ y * y :=
  Int.mul_le_mul h h h0 (by omega)

theorem sq_lt_sq_of_pos {x y : Int} (h0 : 0 ≤ x) (h : x < y) : x * x < y * y := by
  have h1 : 0 < (y - x) * (y - x) := Int.mul_pos (by omega) (by omega)
  have h2 : 0 ≤ x * (y - x) := Int.mul_nonneg h0 (by omega)
  grind

theorem mul_le_mul_left_nonneg {a b c : Int} (ha : 0 ≤ a) (h : b ≤ c) : a * b ≤ a * c := by
  have := Int.mul_nonneg ha (show 0 ≤ c - b by omega); grind

theorem mul_le_mul_left_nonpos {a b c : Int} (ha : a ≤ 0) (h : b ≤ c) : a * c ≤ a * b := by
  have := Int.mul_nonneg (show 0 ≤ -a by omega) (show 0 ≤ c - b by omega); grind

theorem mul_le_mul_right_nonneg {a b c : Int} (ha : 0 ≤ a) (h : b ≤ c) : b * a ≤ c * a := by
  have := Int.mul_nonneg ha (show 0 ≤ c - b by omega); grind

theorem mul_le_mul_right_nonpos {a b c : Int} (ha : a ≤ 0) (h : b ≤ c) : c * a ≤ b * a := by
  have := Int.mul_nonneg (show 0 ≤ -a by omega) (show 0 ≤ c - b by omega); grind

theorem le_of_mul_le_mul_pos {k x y : Int} (hk : 0 < k) (h : k * x ≤ k * y) : x ≤ y := by
  apply Int.not_lt.mp; intro hlt
  have := Int.mul_pos hk (show 0 < x - y by omega); grind

/-- `x * k` lies between `lo * k` and `hi * k` (in whichever order the sign of `k` gives). -/
theorem mul_between {x lo hi k : Int} (h1 : lo ≤ x) (h2 : x ≤ hi) :
    (lo * k ≤ x * k ∧ x * k ≤ hi * k) ∨ (hi * k ≤ x * k ∧ x * k ≤ lo * k) := by
  rcases Int.le_total 0 k with hk | hk
  · exact Or.inl ⟨mul_le_mul_right_nonneg hk h1, mul_le_mul_right_nonneg hk h2⟩
  · exact Or.inr ⟨mul_le_mul_right_nonpos hk h2, mul_le_mul_right_nonpos hk h1⟩

/-- Floor division is antitone in a positive divisor for a non-negative numerator. -/
theorem ediv_antitone_nonneg {x y d : Int} (hx : 0 ≤ x) (hy : 0 < y) (hyd : y ≤ d) : x / d ≤ x / y := by
  have hd : 0 < d := by omega
  rw [Int.le_ediv_iff_mul_le hy]
  have h1 : 0 ≤ x / d := Int.ediv_nonneg hx (by omega)
  have h2 : x / d * y ≤ x / d * d := mul_le_mul_left_nonneg h1 hyd
  have h3 : x / d * d ≤ x := Int.ediv_mul_le x (by omega)
  omega

/-- Floor division is monotone in a positive divisor for a negative numerator. -/
theorem ediv_monotone_neg {x c y : Int} (hx : x < 0) (hc : 0 < c) (hcy : c ≤ y) : x / c ≤ x / y := by
  have hy : 0 < y := by omega
  rw [Int.le_ediv_iff_mul_le hy]
  have h1 : x / c < 0 := Int.ediv_neg_of_neg_of_pos hx hc
  have h2 : x / c * y ≤ x / c * c := mul_le_mul_left_nonpos (by omega) hcy
  have h3 : x / c * c ≤ x := Int.ediv_mul_le x (by omega)
  omega

theorem ediv_upper_nonneg {x c y : Int} (hx : 0 ≤ x) (hc : 0 < c) (hcy : c ≤ y) : x / y ≤ x / c := by
  have hy : 0 < y := by omega
  have h0 : 0 ≤ x / c := Int.ediv_nonneg hx (by omega)
  have h1 : x / y < x / c + 1 := by
    rw [Int.ediv_lt_iff_lt_mul hy]
    have h2 : x < (x / c + 1) * c := Int.lt_ediv_add_one_mul_self x hc
    have h3 : (x / c + 1) * c ≤ (x / c + 1) * y := mul_le_mul_left_nonneg (by omega) hcy
    omega
  omega

theorem ediv_upper_neg {x y d : Int} (hx : x < 0) (hy : 0 < y) (hyd : y ≤ d) : x / y ≤ x / d := by
  have hd : 0 < d := by omega
  have h0 : x / d < 0 := Int.ediv_neg_of_neg_of_pos hx hd
  have h1 : x / y < x / d + 1 := by
    rw [Int.ediv_lt_iff_lt_mul hy]
    have h2 : x < (x / d + 1) * d := Int.lt_ediv_add_one_mul_self x hd
    have h3 : (x / d + 1) * d ≤ (x / d + 1) * y := mul_le_mul_left_nonpos (by omega) hyd
    omega
  omega

end Eda
