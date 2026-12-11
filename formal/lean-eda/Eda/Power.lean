import Eda.Graph
/-!
# Power-delivery invariants

* `Valid_Pdn`   — the copper network can carry the demanded current from source to load without
  any element exceeding its ampacity (a feasible flow exists). The checker runs an (unverified)
  max-flow search and then *verifies* its certificate; when the demand cannot be met the residual
  cut is a machine-checked refutation (`pdnCut_refutes`, weak max-flow/min-cut duality).
* `Valid_Decap` — a bypass capacitor is within a copper path length of the IC pin it serves and
  sits on a supply path rather than on a dangling stub (verified shortest paths).

Rust mirror: `native/host/src/kicad/formal/power.rs`.
-/
namespace Eda

/-! ## Ampacity table (IPC-2152 style, conservative step lookup) -/

/-- Largest table value whose knot is `≤ w` (0 below the first knot): a conservative step function. -/
def stepLookup : List (Int × Int) → Int → Int
  | [], _ => 0
  | (k, v) :: rest, w => if k ≤ w then max v (stepLookup rest w) else stepLookup rest w

theorem stepLookup_mono (tbl : List (Int × Int)) {w w' : Int} (h : w ≤ w') :
    stepLookup tbl w ≤ stepLookup tbl w' := by
  induction tbl with
  | nil => exact Int.le_refl _
  | cons kv rest ih =>
    obtain ⟨k, v⟩ := kv
    simp only [stepLookup]
    split <;> split <;> omega

/-- External 1 oz copper, 10 °C rise: trace width (nm) → ampacity (mA). Values are rounded down
from the IPC-2152 chart so the lookup never over-states capacity. -/
def ampTable : List (Int × Int) :=
  [(100000, 400), (127000, 500), (152400, 600), (200000, 750), (254000, 900), (300000, 1000),
   (381000, 1250), (508000, 1500), (635000, 1800), (762000, 2100), (1016000, 2600),
   (1270000, 3100), (1524000, 3500), (2032000, 4300), (2540000, 5000), (3810000, 6800),
   (5080000, 8400), (7620000, 11400), (10160000, 14000)]

/-- Ampacity of a trace of width `w` nm. -/
def traceAmpacity (w : Int) : Int := stepLookup ampTable w

/-- A wider trace is never rated for less current. -/
theorem traceAmpacity_mono {w w' : Int} (h : w ≤ w') : traceAmpacity w ≤ traceAmpacity w' :=
  stepLookup_mono ampTable h

/-- Plated via barrel: ampacity of a trace as wide as 3 × drill (≈ π d circumference, rounded down). -/
def viaAmpacity (drill : Int) : Int := traceAmpacity (3 * drill)

/-! ## PDN bottleneck -/

structure PdnSpec where
  id : Nat
  n : Nat
  /-- copper elements `(u, v, ampacity mA)` -/
  edges : List (Nat × Nat × Int)
  src : Nat
  dst : Nat
  /-- demanded current (mA) -/
  req : Int
  deriving Repr, Inhabited

/-- Some assignment of currents to the copper elements is Kirchhoff-feasible and delivers `req`. -/
def Valid_Pdn (s : PdnSpec) : Prop :=
  ∃ es : List FEdge, es.map (fun e => (e.u, e.v, e.cap)) = s.edges ∧
    ValidFlow s.n es s.src s.dst ∧ s.req ≤ netOut es s.src

/-- Residual capacity for pushing along element `i` out of node `x` (unverified search helper). -/
def residual (e : Nat × Nat × Int) (f : Int) (x : Nat) : Int :=
  if e.1 = x then e.2.2 - f else e.2.2 + f

/-- Breadth-first search in the residual graph. Returns for each node the element it was entered
through (`-1` = not reached, `-2` = the source). Unverified: only its certificate is trusted. -/
def residualBfs (n : Nat) (es : Array (Nat × Nat × Int)) (f : Array Int) (s : Nat) : Array Int := Id.run do
  let mut pred : Array Int := Array.replicate n (-1)
  if s < n then pred := pred.set! s (-2)
  let mut queue : Array Nat := #[s]
  let mut head := 0
  for _ in [0:n] do
    if head < queue.size then
      let x := queue[head]!
      head := head + 1
      for i in [0:es.size] do
        let e := es[i]!
        let fi := f[i]!
        if e.1 = x ∨ e.2.1 = x then
          let y := if e.1 = x then e.2.1 else e.1
          if y < n ∧ y ≠ x ∧ pred[y]! = -1 ∧ residual e fi x > 0 then
            pred := pred.set! y (Int.ofNat i)
            queue := queue.push y
  return pred

/-- Bottleneck along the predecessor chain from `t` back to `s`, then push it. -/
def augment (n : Nat) (es : Array (Nat × Nat × Int)) (f : Array Int) (pred : Array Int) (t : Nat) :
    Array Int := Id.run do
  -- pass 1: bottleneck
  let mut x := t
  let mut bott : Int := -1
  for _ in [0:n] do
    let p := pred[x]!
    if p ≥ 0 then
      let i := p.toNat
      let e := es[i]!
      let from_ := if e.2.1 = x then e.1 else e.2.1
      let r := residual e f[i]! from_
      bott := if bott < 0 then r else min bott r
      x := from_
  if bott ≤ 0 then return f
  -- pass 2: push
  let mut g := f
  x := t
  for _ in [0:n] do
    let p := pred[x]!
    if p ≥ 0 then
      let i := p.toNat
      let e := es[i]!
      let from_ := if e.2.1 = x then e.1 else e.2.1
      g := if e.1 = from_ then g.set! i (g[i]! + bott) else g.set! i (g[i]! - bott)
      x := from_
  return g

/-- Edmonds–Karp max-flow (fuel-bounded, unverified). Returns flows and the final BFS tree. -/
def maxFlow (n : Nat) (es : Array (Nat × Nat × Int)) (s t : Nat) : Array Int × Array Int := Id.run do
  let mut f : Array Int := Array.replicate es.size 0
  let mut pred := residualBfs n es f s
  for _ in [0:(n * es.size + 1)] do
    if t < n ∧ s ≠ t ∧ pred[t]! ≠ -1 then
      f := augment n es f pred t
      pred := residualBfs n es f s
  return (f, pred)

def toFEdges (es : List (Nat × Nat × Int)) (f : Array Int) : List FEdge :=
  (List.range es.length).zipWith (fun i e => ⟨e.1, e.2.1, e.2.2, f.getD i 0⟩) es

theorem toFEdges_map (f : Array Int) (es : List (Nat × Nat × Int)) :
    (toFEdges es f).map (fun e => (e.u, e.v, e.cap)) = es := by
  simp only [toFEdges]
  have : ∀ (l : List Nat) (es : List (Nat × Nat × Int)), l.length = es.length →
      (l.zipWith (fun i e => (⟨e.1, e.2.1, e.2.2, f.getD i 0⟩ : FEdge)) es).map
        (fun e => (e.u, e.v, e.cap)) = es := by
    intro l
    induction l with
    | nil => intro es h; cases es <;> simp_all
    | cons a l ih =>
      intro es h
      cases es with
      | nil => simp at h
      | cons e es => simp only [List.zipWith_cons_cons, List.map_cons]; rw [ih es (by simpa using h)]
  exact this _ es (by simp)

/-- Outcome of the PDN analysis: delivered current, and the residual cut (nodes on the source side). -/
structure PdnResult where
  flow : List FEdge
  value : Int
  cutSide : Array Int
  deriving Inhabited

def pdnAnalyse (s : PdnSpec) : PdnResult :=
  let (f, pred) := maxFlow s.n s.edges.toArray s.src s.dst
  let es := toFEdges s.edges f
  ⟨es, netOut es s.src, pred⟩

def checkPdn (s : PdnSpec) : Bool :=
  let r := pdnAnalyse s
  checkFlow s.n r.flow s.src s.dst && decide (s.req ≤ r.value)

/-- **PDN soundness**: a passing check exhibits a feasible current distribution. -/
theorem checkPdn_sound {s : PdnSpec} (h : checkPdn s = true) : Valid_Pdn s := by
  simp only [checkPdn, pdnAnalyse, Bool.and_eq_true] at h
  exact ⟨_, toFEdges_map _ _, checkFlow_sound h.1, of_decide_eq_true h.2⟩

def cutCap3 (S : Nat → Bool) (es : List (Nat × Nat × Int)) : Int :=
  sumBy (fun e => if S e.1 != S e.2.1 then e.2.2 else 0) es

theorem cutCap_eq (S : Nat → Bool) (es : List FEdge) :
    cutCap S es = cutCap3 S (es.map fun e => (e.u, e.v, e.cap)) := by
  simp only [cutCap, cutCap3]
  induction es with
  | nil => rfl
  | cons e es ih => simp only [List.map_cons, sumBy, ih]

/-- The bottleneck certificate: source side of the cut and its total ampacity. -/
def cutSide (r : PdnResult) (x : Nat) : Bool := decide (r.cutSide.getD x (-1) ≠ -1)

/-- The residual cut is a valid bottleneck below the demand. -/
def checkPdnCut (s : PdnSpec) : Bool :=
  let r := pdnAnalyse s
  decide (s.src < s.n) && cutSide r s.src && !cutSide r s.dst &&
  decide (cutCap3 (cutSide r) s.edges < s.req)

/-- **PDN refutation (min-cut witness)**: when the cut certificate checks, *no* current
distribution can deliver the demand — the reported neck is a real bottleneck. -/
theorem pdnCut_refutes {s : PdnSpec} (h : checkPdnCut s = true) : ¬ Valid_Pdn s := by
  simp only [checkPdnCut, Bool.and_eq_true, decide_eq_true_eq, Bool.not_eq_true'] at h
  obtain ⟨⟨⟨hs, hS⟩, hT⟩, hc⟩ := h
  intro ⟨es, hmap, hv, hr⟩
  rw [← hmap, ← cutCap_eq] at hc
  exact cut_refutes (cutSide (pdnAnalyse s)) hs hS hT hc ⟨hv, hr⟩

/-! ## Decoupling proximity along copper -/

structure DecapSpec where
  id : Nat
  n : Nat
  /-- copper segments `(u, v, length nm)` of the supply net -/
  edges : List WEdge
  src : Nat
  cap : Nat
  pin : Nat
  /-- maximum copper path length capacitor → pin -/
  maxDist : Int
  /-- allowed detour of source → capacitor → pin over the shortest source → pin path -/
  slack : Int
  deriving Repr, Inhabited

def Valid_Decap (s : DecapSpec) : Prop :=
  (∃ d, Walk s.edges s.cap s.pin d ∧ d ≤ s.maxDist) ∧
  (∃ d1 d2, Walk s.edges s.src s.cap d1 ∧ Walk s.edges s.cap s.pin d2 ∧
    ∀ d, Walk s.edges s.src s.pin d → d1 + d2 ≤ d + s.slack)

def infOf (es : List WEdge) : Int := 1 + sumBy (fun e => max e.2.2 0) es

/-- `(capacitor → pin distance, source → capacitor distance, source → pin distance)`. -/
def decapDistances (s : DecapSpec) : Option (Int × Int × Int) :=
  let inf := infOf s.edges
  match sssp s.n s.edges s.cap inf, sssp s.n s.edges s.src inf with
  | some dc, some ds =>
    if dc.getD s.pin inf ≠ inf ∧ ds.getD s.cap inf ≠ inf ∧ ds.getD s.pin inf ≠ inf then
      some (dc.getD s.pin inf, ds.getD s.cap inf, ds.getD s.pin inf)
    else none
  | _, _ => none

def checkDecap (s : DecapSpec) : Bool :=
  match decapDistances s with
  | some (dcp, dsc, dsp) => decide (dcp ≤ s.maxDist) && decide (dsc + dcp ≤ dsp + s.slack)
  | none => false

theorem decapDistances_spec {s : DecapSpec} {dcp dsc dsp : Int}
    (h : decapDistances s = some (dcp, dsc, dsp)) :
    Walk s.edges s.cap s.pin dcp ∧ Walk s.edges s.src s.cap dsc ∧
    (∀ d, Walk s.edges s.cap s.pin d → dcp ≤ d) ∧ (∀ d, Walk s.edges s.src s.pin d → dsp ≤ d) := by
  simp only [decapDistances] at h
  split at h
  · rename_i dc ds hdc hds
    split at h
    · rename_i hne
      simp only [Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨h1, h2, h3⟩ := h
      subst h1 h2 h3
      exact ⟨(sssp_spec hdc s.pin).1 hne.1, (sssp_spec hds s.cap).1 hne.2.1,
        (sssp_spec hdc s.pin).2, (sssp_spec hds s.pin).2⟩
    · cases h
  · cases h

/-- **Decoupling soundness**: the capacitor is close to the pin along copper and on a supply path. -/
theorem checkDecap_sound {s : DecapSpec} (h : checkDecap s = true) : Valid_Decap s := by
  simp only [checkDecap] at h
  split at h
  · rename_i dcp dsc dsp hd
    simp only [Bool.and_eq_true, decide_eq_true_eq] at h
    obtain ⟨w1, w2, _, lb⟩ := decapDistances_spec hd
    exact ⟨⟨dcp, w1, h.1⟩, ⟨dsc, dcp, w2, w1, fun d hw => by have := lb d hw; omega⟩⟩
  · cases h

/-- **Decoupling refutation**: if the computed copper distance exceeds the limit, no copper path
within the limit exists at all. -/
theorem decap_too_far {s : DecapSpec} {dcp dsc dsp : Int}
    (h : decapDistances s = some (dcp, dsc, dsp)) (hfar : s.maxDist < dcp) :
    ¬ ∃ d, Walk s.edges s.cap s.pin d ∧ d ≤ s.maxDist := by
  intro ⟨d, hw, hd⟩
  have := (decapDistances_spec h).2.2.1 d hw; omega

end Eda
