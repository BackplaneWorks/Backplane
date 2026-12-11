import Eda.Interval
import Eda.Pcb
/-!
# Impedance and skew budgets by interval arithmetic

* `Valid_Impedance` — for every etched width inside the fabrication tolerance, the stack-up's
  characteristic impedance (piecewise-linear over the fab's width→Z0 table, fixed-point) stays
  inside `Z0 ± tol`. Proved through `eval_mem_interval`.
* `Valid_Skew` — for every routed length inside its certified enclosure and every propagation
  delay inside its interval, the intra-pair skew stays inside the protocol budget.

Rust mirror: `native/host/src/kicad/formal/signal.rs`.
-/
namespace Eda

/-- A knot of the stack-up table: `(trace width nm, Z0 mΩ)`. -/
abbrev Knot := Int × Int

def pieces : List Knot → List (Knot × Knot)
  | a :: b :: r => (a, b) :: pieces (b :: r)
  | _ => []

/-- Fixed-point linear interpolation on one table piece. -/
def interp (pc : Knot × Knot) (w : Int) : Int :=
  pc.1.2 + (pc.2.2 - pc.1.2) * (w - pc.1.1) / (pc.2.1 - pc.1.1)

def interpExpr (pc : Knot × Knot) : Expr :=
  .add (.const pc.1.2) (.div (.mul (.const (pc.2.2 - pc.1.2)) (.sub (.var 0) (.const pc.1.1)))
    (.const (pc.2.1 - pc.1.1)))

theorem interpExpr_eval (pc : Knot × Knot) (env : Nat → Int) :
    (interpExpr pc).eval env = interp pc (env 0) := rfl

def Valid_Width (tbl : List Knot) (W tgt : I) : Prop :=
  ∀ w : Int, w ∈ W →
    (∃ pc ∈ pieces tbl, pc.1.1 ≤ w ∧ w ≤ pc.2.1) ∧
    (∀ pc ∈ pieces tbl, pc.1.1 ≤ w → w ≤ pc.2.1 → interp pc w ∈ tgt)

/-- One table piece is fine: either it does not overlap the width interval, or interval
evaluation of the interpolant over the overlap lands inside the target. -/
def pieceOK (W tgt : I) (pc : Knot × Knot) : Bool :=
  decide (W.hi < pc.1.1) || decide (pc.2.1 < W.lo) ||
  checkExprWithin (fun _ => ⟨max W.lo pc.1.1, min W.hi pc.2.1⟩) (interpExpr pc) tgt

def firstKnot : List Knot → Option Int
  | [] => none
  | a :: _ => some a.1
def lastKnot : List Knot → Option Int
  | [] => none
  | [a] => some a.1
  | _ :: b :: r => lastKnot (b :: r)

def checkWidth (tbl : List Knot) (W tgt : I) : Bool :=
  decide (2 ≤ tbl.length) &&
  (match firstKnot tbl, lastKnot tbl with
   | some f, some l => decide (f ≤ W.lo) && decide (W.hi ≤ l)
   | _, _ => false) && (pieces tbl).all (pieceOK W tgt)

/-- A width between the first and last knots falls on some table piece. -/
theorem piece_covers : ∀ (r : List Knot) (a b : Knot) (l w : Int), lastKnot (a :: b :: r) = some l →
    a.1 ≤ w → w ≤ l → ∃ pc ∈ pieces (a :: b :: r), pc.1.1 ≤ w ∧ w ≤ pc.2.1 := by
  intro r
  induction r with
  | nil =>
    intro a b l w hl h1 h2
    simp only [lastKnot, Option.some.injEq] at hl
    exact ⟨(a, b), by simp [pieces], h1, by show w ≤ b.1; omega⟩
  | cons c r ih =>
    intro a b l w hl h1 h2
    simp only [lastKnot] at hl
    by_cases hb : w ≤ b.1
    · exact ⟨(a, b), by simp [pieces], h1, hb⟩
    · obtain ⟨pc, hpc, h⟩ := ih b c l w hl (by omega) h2
      exact ⟨pc, by simp only [pieces]; exact List.mem_cons_of_mem _ hpc, h⟩

theorem pieceOK_sound {W tgt : I} {pc : Knot × Knot} (h : pieceOK W tgt pc = true) {w : Int}
    (hw : w ∈ W) (h1 : pc.1.1 ≤ w) (h2 : w ≤ pc.2.1) : interp pc w ∈ tgt := by
  simp only [pieceOK, Bool.or_eq_true, decide_eq_true_eq] at h
  simp only [I.mem_def] at hw
  rcases h with (h | h) | h
  · omega
  · omega
  · have := checkExprWithin_sound h (fun _ => w) (fun _ => by simp only [I.mem_def]; omega)
    rwa [interpExpr_eval] at this

/-- **Width → impedance soundness.** -/
theorem checkWidth_sound {tbl : List Knot} {W tgt : I} (h : checkWidth tbl W tgt = true) :
    Valid_Width tbl W tgt := by
  simp only [checkWidth, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at h
  obtain ⟨⟨hlen, hr⟩, hp⟩ := h
  intro w hw
  refine ⟨?_, fun pc hpc h1 h2 => pieceOK_sound (hp pc hpc) hw h1 h2⟩
  simp only [I.mem_def] at hw
  match tbl, hlen, hr with
  | [], hlen, _ => simp at hlen
  | [_], hlen, _ => simp at hlen
  | a :: b :: r, _, hr =>
    split at hr
    · rename_i f l hf hl
      simp only [Bool.and_eq_true, decide_eq_true_eq] at hr
      simp only [firstKnot, Option.some.injEq] at hf
      exact piece_covers r a b l w hl (by omega) (by omega)
    · cases hr

/-! ## Impedance of routed tracks -/

structure ImpSpec where
  id : Nat
  net : Nat
  layer : Nat
  /-- stack-up table for this layer -/
  table : List Knot
  /-- etch tolerance on the finished width (nm) -/
  etch : Int
  /-- allowed impedance window (mΩ) -/
  target : I
  deriving Repr, Inhabited

def Valid_Impedance (b : Board) (s : ImpSpec) : Prop :=
  ∀ t ∈ b.tracks, t.net = s.net → t.layer = s.layer →
    Valid_Width s.table ⟨t.w - s.etch, t.w + s.etch⟩ s.target

def impViolations (b : Board) (s : ImpSpec) : List Nat :=
  (b.tracks.filter fun t => t.net == s.net && t.layer == s.layer &&
    !checkWidth s.table ⟨t.w - s.etch, t.w + s.etch⟩ s.target).map (·.id)

def checkImpedance (b : Board) (s : ImpSpec) : Bool := (impViolations b s).isEmpty

theorem checkImpedance_sound {b : Board} {s : ImpSpec} (h : checkImpedance b s = true) :
    Valid_Impedance b s := by
  simp only [checkImpedance, impViolations, List.isEmpty_iff] at h
  intro t ht hn hl
  have := filter_map_nil h t ht
  simp only [hn, hl, beq_self_eq_true, Bool.true_and, Bool.not_eq_false'] at this
  exact checkWidth_sound this

/-! ## Skew -/

/-- Certified enclosure `[s, s+1]` of a segment's Euclidean length. -/
def segLen (a b : Pt) : Option I := (isqrt (dist2 a b)).map fun s => ⟨s, s + 1⟩

/-- The enclosure is correct: `lo² ≤ |ab|² ≤ hi²`. -/
theorem segLen_encloses {a b : Pt} {i : I} (h : segLen a b = some i) :
    0 ≤ i.lo ∧ i.lo * i.lo ≤ dist2 a b ∧ dist2 a b ≤ i.hi * i.hi := by
  simp only [segLen, Option.map_eq_some_iff] at h
  obtain ⟨s, hs, rfl⟩ := h
  have := isqrt_spec hs
  exact ⟨this.1, this.2.1, by have := this.2.2; show dist2 a b ≤ (s + 1) * (s + 1); omega⟩

/-- Routed length enclosure of a net: sum over its tracks. -/
def netLen (ts : List Track) (net : Nat) : Option I :=
  ts.foldr (fun t acc =>
    if t.net = net then
      match segLen t.a t.b, acc with
      | some i, some a => some (I.add i a)
      | _, _ => none
    else acc) (some (I.point 0))

structure SkewSpec where
  id : Nat
  netP : Nat
  netN : Nat
  /-- propagation delay per nm (zs/nm) -/
  tpd : I
  /-- allowed skew magnitude (zs) -/
  budget : Int
  deriving Repr, Inhabited

/-- Worst-case skew interval `tpd × (Lp − Ln)`. -/
def skewInterval (b : Board) (s : SkewSpec) : Option I :=
  match netLen b.tracks s.netP, netLen b.tracks s.netN with
  | some lp, some ln => some (I.mul s.tpd (I.sub lp ln))
  | _, _ => none

def Valid_Skew (b : Board) (s : SkewSpec) : Prop :=
  ∃ lp ln : I, netLen b.tracks s.netP = some lp ∧ netLen b.tracks s.netN = some ln ∧
    ∀ p n t : Int, p ∈ lp → n ∈ ln → t ∈ s.tpd → -s.budget ≤ t * (p - n) ∧ t * (p - n) ≤ s.budget

def checkSkew (b : Board) (s : SkewSpec) : Bool :=
  match skewInterval b s with
  | some i => I.subset i ⟨-s.budget, s.budget⟩
  | none => false

theorem checkSkew_sound {b : Board} {s : SkewSpec} (h : checkSkew b s = true) : Valid_Skew b s := by
  simp only [checkSkew, skewInterval] at h
  split at h
  · rename_i i hi
    split at hi
    · rename_i lp ln hp hn
      cases hi
      refine ⟨lp, ln, hp, hn, fun p n t hp' hn' ht => ?_⟩
      have := I.mem_of_subset h (I.mem_mul ht (I.mem_sub hp' hn'))
      exact this
    · cases hi
  · cases h

end Eda
