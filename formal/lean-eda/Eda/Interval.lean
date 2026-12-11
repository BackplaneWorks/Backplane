import Eda.Arith
/-!
# Sound integer interval arithmetic

Closed integer intervals `[lo, hi]` with outward-exact operations, an expression language, and the
fundamental soundness theorem `eval_mem_interval`: if every variable lies in its interval then the
exact value of the expression lies in the computed interval.

Rust mirror: `native/host/src/kicad/formal/interval.rs`.
-/
namespace Eda

structure I where
  lo : Int
  hi : Int
  deriving Repr, DecidableEq, Inhabited

namespace I

/-- Membership of an exact value in an interval. -/
def Mem (x : Int) (i : I) : Prop := i.lo ≤ x ∧ x ≤ i.hi

instance : Membership Int I := ⟨fun i x => Mem x i⟩

theorem mem_def {x : Int} {i : I} : x ∈ i ↔ i.lo ≤ x ∧ x ≤ i.hi := Iff.rfl

def point (c : Int) : I := ⟨c, c⟩
def add (a b : I) : I := ⟨a.lo + b.lo, a.hi + b.hi⟩
def neg (a : I) : I := ⟨-a.hi, -a.lo⟩
def sub (a b : I) : I := ⟨a.lo - b.hi, a.hi - b.lo⟩
def min4 (a b c d : Int) : Int := min (min a b) (min c d)
def max4 (a b c d : Int) : Int := max (max a b) (max c d)
def mul (a b : I) : I :=
  ⟨min4 (a.lo * b.lo) (a.lo * b.hi) (a.hi * b.lo) (a.hi * b.hi),
   max4 (a.lo * b.lo) (a.lo * b.hi) (a.hi * b.lo) (a.hi * b.hi)⟩
/-- Scale by an exact constant. -/
def scale (k : Int) (a : I) : I := if 0 ≤ k then ⟨k * a.lo, k * a.hi⟩ else ⟨k * a.hi, k * a.lo⟩
/-- Floor division by a strictly positive interval (`none` when the divisor may be `≤ 0`). -/
def div (a b : I) : Option I :=
  if 0 < b.lo then
    some ⟨min (a.lo / b.lo) (a.lo / b.hi), max (a.hi / b.lo) (a.hi / b.hi)⟩
  else none
def hull (a b : I) : I := ⟨min a.lo b.lo, max a.hi b.hi⟩
/-- `a ⊆ b` as a decidable check. -/
def subset (a b : I) : Bool := decide (b.lo ≤ a.lo) && decide (a.hi ≤ b.hi)

theorem mem_point (c : Int) : c ∈ point c := ⟨Int.le_refl _, Int.le_refl _⟩

theorem mem_add {x y : Int} {a b : I} (hx : x ∈ a) (hy : y ∈ b) : x + y ∈ add a b := by
  simp only [mem_def, add] at *; omega

theorem mem_neg {x : Int} {a : I} (hx : x ∈ a) : -x ∈ neg a := by
  simp only [mem_def, neg] at *; omega

theorem mem_sub {x y : Int} {a b : I} (hx : x ∈ a) (hy : y ∈ b) : x - y ∈ sub a b := by
  simp only [mem_def, sub] at *; omega

theorem mem_mul {x y : Int} {a b : I} (hx : x ∈ a) (hy : y ∈ b) : x * y ∈ mul a b := by
  simp only [mem_def, mul, min4, max4] at *
  have h1 := mul_between (k := y) hx.1 hx.2
  have h2 := mul_between (k := a.lo) hy.1 hy.2
  have h3 := mul_between (k := a.hi) hy.1 hy.2
  have e1 : b.lo * a.lo = a.lo * b.lo := Int.mul_comm _ _
  have e2 : b.hi * a.lo = a.lo * b.hi := Int.mul_comm _ _
  have e3 : b.lo * a.hi = a.hi * b.lo := Int.mul_comm _ _
  have e4 : b.hi * a.hi = a.hi * b.hi := Int.mul_comm _ _
  have e5 : y * a.lo = a.lo * y := Int.mul_comm _ _
  have e6 : y * a.hi = a.hi * y := Int.mul_comm _ _
  rw [e1, e2, e5] at h2; rw [e3, e4, e6] at h3
  omega

theorem mem_scale {x : Int} {a : I} (k : Int) (hx : x ∈ a) : k * x ∈ scale k a := by
  simp only [mem_def, scale] at *
  split
  · rename_i hk; exact ⟨mul_le_mul_left_nonneg hk hx.1, mul_le_mul_left_nonneg hk hx.2⟩
  · rename_i hk
    exact ⟨mul_le_mul_left_nonpos (by omega) hx.2, mul_le_mul_left_nonpos (by omega) hx.1⟩

theorem mem_div {x y : Int} {a b r : I} (hx : x ∈ a) (hy : y ∈ b) (h : div a b = some r) :
    x / y ∈ r := by
  simp only [div] at h
  split at h
  · rename_i hb
    cases h
    simp only [mem_def] at *
    have hy0 : 0 < y := by omega
    have hhi : 0 < b.hi := by omega
    constructor
    · -- lower bound
      have m1 : a.lo / y ≤ x / y := Int.ediv_le_ediv hy0 hx.1
      rcases Int.lt_or_le a.lo 0 with hn | hn
      · have := ediv_monotone_neg hn hb hy.1; omega
      · have := ediv_antitone_nonneg hn hy0 hy.2; omega
    · have m1 : x / y ≤ a.hi / y := Int.ediv_le_ediv hy0 hx.2
      rcases Int.lt_or_le a.hi 0 with hn | hn
      · have := ediv_upper_neg hn hy0 hy.2; omega
      · have := ediv_upper_nonneg hn hb hy.1; omega
  · cases h

theorem mem_hull_left {x : Int} {a b : I} (hx : x ∈ a) : x ∈ hull a b := by
  simp only [mem_def, hull] at *; omega

theorem mem_hull_right {x : Int} {a b : I} (hx : x ∈ b) : x ∈ hull a b := by
  simp only [mem_def, hull] at *; omega

theorem mem_of_subset {x : Int} {a b : I} (h : subset a b = true) (hx : x ∈ a) : x ∈ b := by
  simp only [subset, Bool.and_eq_true, decide_eq_true_eq] at h
  simp only [mem_def] at *; omega

/-- The bounds of `add` are attained: interval addition is exact, not merely sound. -/
theorem add_tight (a b : I) : (a.lo + b.lo = (add a b).lo) ∧ (a.hi + b.hi = (add a b).hi) := ⟨rfl, rfl⟩

end I

/-- Arithmetic expressions over integer variables (fixed-point quantities). -/
inductive Expr where
  | const (c : Int)
  | var (i : Nat)
  | add (a b : Expr)
  | sub (a b : Expr)
  | neg (a : Expr)
  | mul (a b : Expr)
  | div (a b : Expr)
  deriving Repr, Inhabited

namespace Expr

/-- Exact evaluation (`div` is floor division, the fixed-point quotient). -/
def eval (env : Nat → Int) : Expr → Int
  | const c => c
  | var i => env i
  | add a b => eval env a + eval env b
  | sub a b => eval env a - eval env b
  | neg a => -eval env a
  | mul a b => eval env a * eval env b
  | div a b => eval env a / eval env b

/-- Interval evaluation; `none` when a divisor interval is not strictly positive. -/
def ieval (ienv : Nat → I) : Expr → Option I
  | const c => some (I.point c)
  | var i => some (ienv i)
  | add a b => match ieval ienv a, ieval ienv b with
    | some x, some y => some (I.add x y) | _, _ => none
  | sub a b => match ieval ienv a, ieval ienv b with
    | some x, some y => some (I.sub x y) | _, _ => none
  | neg a => match ieval ienv a with
    | some x => some (I.neg x) | none => none
  | mul a b => match ieval ienv a, ieval ienv b with
    | some x, some y => some (I.mul x y) | _, _ => none
  | div a b => match ieval ienv a, ieval ienv b with
    | some x, some y => I.div x y | _, _ => none

end Expr

/-- **Fundamental theorem of interval arithmetic.** If every variable lies in its interval, the
exact value of an expression lies in the interval computed for it. -/
theorem eval_mem_interval (env : Nat → Int) (ienv : Nat → I) (henv : ∀ i, env i ∈ ienv i) :
    ∀ (e : Expr) (r : I), e.ieval ienv = some r → e.eval env ∈ r := by
  intro e
  induction e with
  | const c => intro r h; simp only [Expr.ieval, Option.some.injEq] at h; subst h; exact I.mem_point c
  | var i => intro r h; simp only [Expr.ieval, Option.some.injEq] at h; subst h; exact henv i
  | add a b iha ihb =>
    intro r h
    simp only [Expr.ieval] at h
    split at h
    · rename_i x y hx hy; cases h; exact I.mem_add (iha x hx) (ihb y hy)
    · cases h
  | sub a b iha ihb =>
    intro r h
    simp only [Expr.ieval] at h
    split at h
    · rename_i x y hx hy; cases h; exact I.mem_sub (iha x hx) (ihb y hy)
    · cases h
  | neg a iha =>
    intro r h
    simp only [Expr.ieval] at h
    split at h
    · rename_i x hx; cases h; exact I.mem_neg (iha x hx)
    · cases h
  | mul a b iha ihb =>
    intro r h
    simp only [Expr.ieval] at h
    split at h
    · rename_i x y hx hy; cases h; exact I.mem_mul (iha x hx) (ihb y hy)
    · cases h
  | div a b iha ihb =>
    intro r h
    simp only [Expr.ieval] at h
    split at h
    · rename_i x y hx hy; exact I.mem_div (iha x hx) (ihb y hy) h
    · cases h

/-- Checker: the expression is provably within `[lo, hi]` over the whole input box. -/
def checkExprWithin (ienv : Nat → I) (e : Expr) (bound : I) : Bool :=
  match e.ieval ienv with
  | some r => I.subset r bound
  | none => false

theorem checkExprWithin_sound {ienv : Nat → I} {e : Expr} {bound : I}
    (h : checkExprWithin ienv e bound = true) :
    ∀ env : Nat → Int, (∀ i, env i ∈ ienv i) → e.eval env ∈ bound := by
  intro env henv
  simp only [checkExprWithin] at h
  split at h
  · rename_i r hr; exact I.mem_of_subset h (eval_mem_interval env ienv henv e r hr)
  · cases h

/-- Integer square root certificate: `s` is the floor square root of `n`. -/
def IsSqrt (n s : Int) : Prop := 0 ≤ s ∧ s * s ≤ n ∧ n < (s + 1) * (s + 1)

/-- Newton iteration for the floor square root (fuel-bounded; the result is *checked*, see `isqrt`). -/
def isqrtIter : Nat → Int → Int → Int
  | 0, _, x => x
  | fuel + 1, n, x =>
    let y := (x + n / x) / 2
    if y < x then isqrtIter fuel n y else x

/-- Floor square root with a run-time certificate check, so soundness never depends on the
convergence argument for Newton's method. -/
def isqrt (n : Int) : Option Int :=
  if n < 0 then none
  else if n = 0 then some 0
  else
    let s := isqrtIter 200 n n
    if 0 ≤ s ∧ s * s ≤ n ∧ n < (s + 1) * (s + 1) then some s else none

theorem isqrt_spec {n s : Int} (h : isqrt n = some s) : IsSqrt n s := by
  simp only [isqrt] at h
  split at h; · cases h
  split at h
  · cases h; rename_i h0; subst h0; exact ⟨by omega, by omega, by omega⟩
  · split at h
    · rename_i hc; cases h; exact hc
    · cases h

/-- Any two floor square roots agree: the certificate pins the value uniquely. -/
theorem IsSqrt.unique {n s t : Int} (hs : IsSqrt n s) (ht : IsSqrt n t) : s = t := by
  rcases hs with ⟨hs0, hs1, hs2⟩; rcases ht with ⟨ht0, ht1, ht2⟩
  rcases Int.lt_trichotomy s t with h | h | h
  · have := sq_le_sq_of_abs (x := s + 1) (y := t) (by omega) (by omega); omega
  · exact h
  · have := sq_le_sq_of_abs (x := t + 1) (y := s) (by omega) (by omega); omega

end Eda
