import Eda.Arith
/-!
# Verified graph kernels

* **Connected components** by min-label propagation, with a full correctness theorem
  (`components_spec`): two nodes get the same label *iff* they are connected.
* **Single-source shortest paths** (Bellman–Ford) with `sssp_spec`: every finite distance is
  realised by a walk and no walk is shorter (potential certificate).
* **Max-flow / min-cut weak duality** (`flow_le_cut`): the value of any feasible flow is bounded
  by the capacity of any source–sink cut, so a flow certifies deliverable current and a cut
  certifies a bottleneck.

Rust mirror: `native/host/src/kicad/formal/graph.rs`.
-/
namespace Eda

/-! ## Connectivity -/

abbrev Edge := Nat × Nat

/-- Undirected reachability along edges. -/
inductive Reach (es : List Edge) : Nat → Nat → Prop
  | refl (v : Nat) : Reach es v v
  | step {u v w : Nat} : Reach es u v → ((v, w) ∈ es ∨ (w, v) ∈ es) → Reach es u w

theorem Reach.trans {es : List Edge} {u v w : Nat} (h1 : Reach es u v) (h2 : Reach es v w) :
    Reach es u w := by
  induction h2 with
  | refl => exact h1
  | step _ e ih => exact Reach.step ih e

theorem Reach.symm {es : List Edge} {u v : Nat} (h : Reach es u v) : Reach es v u := by
  induction h with
  | refl => exact Reach.refl _
  | step _ e ih => exact Reach.trans (Reach.step (Reach.refl _) (Or.symm e)) ih

theorem Reach.edge {es : List Edge} {u v : Nat} (h : (u, v) ∈ es) : Reach es u v :=
  Reach.step (Reach.refl u) (Or.inl h)

/-- Label of node `v` (a node outside the table is its own label). -/
def lab (L : Array Nat) (v : Nat) : Nat := L.getD v v

theorem getD_setIfInBounds (xs : Array Nat) (i j a d : Nat) :
    (xs.setIfInBounds i a).getD j d = if i = j ∧ j < xs.size then a else xs.getD j d := by
  simp only [Array.getD_eq_getD_getElem?, Array.getElem?_setIfInBounds]
  split <;> rename_i h
  · subst h
    by_cases hj : i < xs.size <;> simp [hj]
  · simp [h]

/-- Give both endpoints of an edge the smaller of their two labels. -/
def relax (L : Array Nat) (e : Edge) : Array Nat :=
  let m := min (lab L e.1) (lab L e.2)
  (L.setIfInBounds e.1 m).setIfInBounds e.2 m

def pass (es : List Edge) (L : Array Nat) : Array Nat := es.foldl relax L

def iter (es : List Edge) : Nat → Array Nat → Array Nat
  | 0, L => L
  | fuel + 1, L =>
    let L' := pass es L
    if L' == L then L else iter es fuel L'

/-- Every edge joins equal labels. -/
def closed (es : List Edge) (L : Array Nat) : Bool := es.all fun e => lab L e.1 == lab L e.2

/-- Connected-component labels (the smallest node index of each component), or `none` if the
fuel ran out before a fixed point (never happens with `n + 1` passes). -/
def components (n : Nat) (es : List Edge) : Option (Array Nat) :=
  let L := iter es (n + 1) (Array.range n)
  if closed es L then some L else none

/-- Invariant: every node is connected to its label. -/
def LabInv (es : List Edge) (L : Array Nat) : Prop := ∀ v, Reach es v (lab L v)

theorem lab_relax (L : Array Nat) (e : Edge) (v : Nat) :
    lab (relax L e) v = lab L v ∨
    ((v = e.1 ∨ v = e.2) ∧ (lab (relax L e) v = lab L e.1 ∨ lab (relax L e) v = lab L e.2)) := by
  simp only [lab, relax, getD_setIfInBounds, Array.size_setIfInBounds]
  have hm : min (L.getD e.1 e.1) (L.getD e.2 e.2) = L.getD e.1 e.1 ∨
      min (L.getD e.1 e.1) (L.getD e.2 e.2) = L.getD e.2 e.2 := by omega
  split
  · rename_i h; right; exact ⟨Or.inr h.1.symm, hm⟩
  · split
    · rename_i h; right; exact ⟨Or.inl h.1.symm, hm⟩
    · left; rfl

theorem labInv_relax {es : List Edge} {L : Array Nat} {e : Edge} (he : e ∈ es)
    (h : LabInv es L) : LabInv es (relax L e) := by
  intro v
  have huv : Reach es e.1 e.2 := Reach.edge (by cases e; exact he)
  rcases lab_relax L e v with h1 | ⟨hv, hl⟩
  · rw [h1]; exact h v
  · rcases hv with hv | hv <;> rcases hl with hl | hl <;> rw [hl, hv]
    · exact h e.1
    · exact Reach.trans huv (h e.2)
    · exact Reach.trans huv.symm (h e.1)
    · exact h e.2

theorem labInv_foldl {es : List Edge} : ∀ (l : List Edge) (L : Array Nat),
    (∀ e ∈ l, e ∈ es) → LabInv es L → LabInv es (l.foldl relax L) := by
  intro l
  induction l with
  | nil => intro L _ h; exact h
  | cons e l ih =>
    intro L hl h
    simp only [List.foldl_cons]
    exact ih _ (fun e' he' => hl e' (List.mem_cons_of_mem _ he'))
      (labInv_relax (hl e List.mem_cons_self) h)

theorem labInv_iter {es : List Edge} : ∀ (fuel : Nat) (L : Array Nat),
    LabInv es L → LabInv es (iter es fuel L) := by
  intro fuel
  induction fuel with
  | zero => intro L h; exact h
  | succ f ih =>
    intro L h
    simp only [iter]
    split
    · exact h
    · exact ih _ (labInv_foldl es L (fun _ he => he) h)

theorem labInv_range (es : List Edge) (n : Nat) : LabInv es (Array.range n) := by
  intro v
  have : lab (Array.range n) v = v := by
    simp only [lab, Array.getD_eq_getD_getElem?]
    by_cases hv : v < n <;> simp [hv]
  rw [this]; exact Reach.refl v

theorem closed_reach {es : List Edge} {L : Array Nat} (hc : closed es L = true) {u v : Nat}
    (h : Reach es u v) : lab L u = lab L v := by
  simp only [closed, List.all_eq_true, beq_iff_eq] at hc
  induction h with
  | refl => rfl
  | step _ e ih =>
    rcases e with e | e
    · rw [ih]; exact hc _ e
    · rw [ih]; exact (hc _ e).symm

/-- **Correctness of component labelling**: equal labels ⇔ connected. -/
theorem components_spec {n : Nat} {es : List Edge} {L : Array Nat}
    (h : components n es = some L) : ∀ u v, lab L u = lab L v ↔ Reach es u v := by
  simp only [components] at h
  split at h
  · rename_i hc
    cases h
    have inv := labInv_iter (n + 1) _ (labInv_range es n)
    intro u v
    constructor
    · intro e
      have h1 := inv u; have h2 := inv v
      rw [e] at h1; exact Reach.trans h1 h2.symm
    · exact closed_reach hc
  · cases h

/-! ## Shortest paths -/

abbrev WEdge := Nat × Nat × Int

/-- A walk from `s` of total length `d` along undirected weighted edges. -/
inductive Walk (es : List WEdge) (s : Nat) : Nat → Int → Prop
  | nil : Walk es s s 0
  | cons {v x : Nat} {d w : Int} : Walk es s v d → ((v, x, w) ∈ es ∨ (x, v, w) ∈ es) →
      Walk es s x (d + w)

theorem getD_setIfInBounds_int (xs : Array Int) (i j : Nat) (a d : Int) :
    (xs.setIfInBounds i a).getD j d = if i = j ∧ j < xs.size then a else xs.getD j d := by
  simp only [Array.getD_eq_getD_getElem?, Array.getElem?_setIfInBounds]
  split <;> rename_i h
  · subst h
    by_cases hj : i < xs.size <;> simp [hj]
  · simp [h]

/-- Relax a directed arc `u → v` of length `w`. -/
def relaxArc (inf : Int) (D : Array Int) (u v : Nat) (w : Int) : Array Int :=
  if D.getD u inf < inf ∧ D.getD u inf + w < D.getD v inf then D.setIfInBounds v (D.getD u inf + w)
  else D

def relaxW (inf : Int) (D : Array Int) (e : WEdge) : Array Int :=
  relaxArc inf (relaxArc inf D e.1 e.2.1 e.2.2) e.2.1 e.1 e.2.2

def iterW (inf : Int) (es : List WEdge) : Nat → Array Int → Array Int
  | 0, D => D
  | fuel + 1, D =>
    let D' := es.foldl (relaxW inf) D
    if D' == D then D else iterW inf es fuel D'

/-- The distance table is a feasible potential: source at `≤ 0`, no edge can be relaxed. -/
def feasible (inf : Int) (es : List WEdge) (s : Nat) (D : Array Int) : Bool :=
  decide (D.getD s inf ≤ 0) &&
  es.all fun e => decide (D.getD e.2.1 inf ≤ D.getD e.1 inf + e.2.2) &&
    decide (D.getD e.1 inf ≤ D.getD e.2.1 inf + e.2.2)

/-- Bellman–Ford distances from `s` (entries equal to `inf` mean "not reached"). -/
def sssp (n : Nat) (es : List WEdge) (s : Nat) (inf : Int) : Option (Array Int) :=
  let D := iterW inf es (n + 1) ((Array.replicate n inf).setIfInBounds s 0)
  if feasible inf es s D then some D else none

def DistInv (inf : Int) (es : List WEdge) (s : Nat) (D : Array Int) : Prop :=
  ∀ v, D.getD v inf = inf ∨ Walk es s v (D.getD v inf)

theorem distInv_relaxArc {inf : Int} {es : List WEdge} {s : Nat} {D : Array Int} {u v : Nat}
    {w : Int} (he : (u, v, w) ∈ es ∨ (v, u, w) ∈ es) (h : DistInv inf es s D) :
    DistInv inf es s (relaxArc inf D u v w) := by
  intro x
  simp only [relaxArc]
  split
  · rename_i hc
    rw [getD_setIfInBounds_int]
    split
    · rename_i hx
      right
      rcases h u with hu | hu
      · omega
      · rw [← hx.1]; exact Walk.cons hu he
    · exact h x
  · exact h x

theorem distInv_relaxW {inf : Int} {es : List WEdge} {s : Nat} {D : Array Int} {e : WEdge}
    (he : e ∈ es) (h : DistInv inf es s D) : DistInv inf es s (relaxW inf D e) := by
  obtain ⟨u, v, w⟩ := e
  exact distInv_relaxArc (Or.inr he) (distInv_relaxArc (Or.inl he) h)

theorem distInv_foldl {inf : Int} {es : List WEdge} {s : Nat} : ∀ (l : List WEdge) (D : Array Int),
    (∀ e ∈ l, e ∈ es) → DistInv inf es s D → DistInv inf es s (l.foldl (relaxW inf) D) := by
  intro l
  induction l with
  | nil => intro D _ h; exact h
  | cons e l ih =>
    intro D hl h
    simp only [List.foldl_cons]
    exact ih _ (fun e' he' => hl e' (List.mem_cons_of_mem _ he'))
      (distInv_relaxW (hl e List.mem_cons_self) h)

theorem distInv_iter {inf : Int} {es : List WEdge} {s : Nat} : ∀ (fuel : Nat) (D : Array Int),
    DistInv inf es s D → DistInv inf es s (iterW inf es fuel D) := by
  intro fuel
  induction fuel with
  | zero => intro D h; exact h
  | succ f ih =>
    intro D h
    simp only [iterW]
    split
    · exact h
    · exact ih _ (distInv_foldl es D (fun _ he => he) h)

theorem distInv_init (inf : Int) (es : List WEdge) (s n : Nat) :
    DistInv inf es s ((Array.replicate n inf).setIfInBounds s 0) := by
  intro v
  rw [getD_setIfInBounds_int]
  split
  · rename_i h; right; rw [← h.1]; exact Walk.nil
  · left
    simp only [Array.getD_eq_getD_getElem?]
    by_cases hv : v < n <;> simp [hv]

/-- A feasible potential lower-bounds every walk. -/
theorem feasible_lower {inf : Int} {es : List WEdge} {s : Nat} {D : Array Int}
    (hf : feasible inf es s D = true) {v : Nat} {d : Int} (h : Walk es s v d) :
    D.getD v inf ≤ d := by
  simp only [feasible, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hf
  induction h with
  | nil => exact hf.1
  | cons _ e ih =>
    rcases e with e | e
    · have := (hf.2 _ e).1; simp only at this; omega
    · have := (hf.2 _ e).2; simp only at this; omega

/-- **Correctness of shortest paths**: each finite entry is the length of a real walk, and no
walk to that node is shorter. -/
theorem sssp_spec {n : Nat} {es : List WEdge} {s : Nat} {inf : Int} {D : Array Int}
    (h : sssp n es s inf = some D) :
    ∀ v, (D.getD v inf ≠ inf → Walk es s v (D.getD v inf)) ∧
      (∀ d, Walk es s v d → D.getD v inf ≤ d) := by
  simp only [sssp] at h
  split at h
  · rename_i hf
    cases h
    intro v
    refine ⟨fun hne => ?_, fun d hw => feasible_lower hf hw⟩
    rcases distInv_iter (n + 1) _ (distInv_init inf es s n) v with h1 | h1
    · exact absurd h1 hne
    · exact h1
  · cases h

/-! ## Flows and cuts -/

def sumBy {α : Type} (f : α → Int) : List α → Int
  | [] => 0
  | a :: l => f a + sumBy f l

theorem sumBy_append {α : Type} (f : α → Int) (l l' : List α) :
    sumBy f (l ++ l') = sumBy f l + sumBy f l' := by
  induction l with
  | nil => simp [sumBy]
  | cons a l ih => simp only [List.cons_append, sumBy, ih]; omega

theorem sumBy_congr {α : Type} {f g : α → Int} {l : List α} (h : ∀ a ∈ l, f a = g a) :
    sumBy f l = sumBy g l := by
  induction l with
  | nil => rfl
  | cons a l ih =>
    simp only [sumBy]
    rw [h a List.mem_cons_self, ih (fun b hb => h b (List.mem_cons_of_mem _ hb))]

theorem sumBy_add {α : Type} (f g : α → Int) (l : List α) :
    sumBy (fun a => f a + g a) l = sumBy f l + sumBy g l := by
  induction l with
  | nil => rfl
  | cons a l ih => simp only [sumBy, ih]; omega

theorem sumBy_sub {α : Type} (f g : α → Int) (l : List α) :
    sumBy (fun a => f a - g a) l = sumBy f l - sumBy g l := by
  induction l with
  | nil => rfl
  | cons a l ih => simp only [sumBy, ih]; omega

theorem sumBy_le {α : Type} {f g : α → Int} {l : List α} (h : ∀ a ∈ l, f a ≤ g a) :
    sumBy f l ≤ sumBy g l := by
  induction l with
  | nil => exact Int.le_refl _
  | cons a l ih =>
    simp only [sumBy]
    have := h a List.mem_cons_self
    have := ih (fun b hb => h b (List.mem_cons_of_mem _ hb)); omega

theorem sumBy_zero {α : Type} (l : List α) : sumBy (fun _ => (0 : Int)) l = 0 := by
  induction l with
  | nil => rfl
  | cons a l ih => simp only [sumBy, ih]; omega

/-- Summing an indicator over `0..n-1` picks out one value. -/
theorem sumBy_indicator (g : Nat → Int) (a : Nat) : ∀ n, a < n →
    sumBy (fun v => if a = v then g v else 0) (List.range n) = g a := by
  intro n
  induction n with
  | zero => intro h; omega
  | succ n ih =>
    intro h
    rw [List.range_succ, sumBy_append]
    simp only [sumBy]
    by_cases han : a = n
    · subst han
      have : sumBy (fun v => if a = v then g v else 0) (List.range a) = 0 := by
        rw [sumBy_congr (g := fun _ => 0)]
        · exact sumBy_zero _
        · intro v hv; have := List.mem_range.mp hv
          simp only [show ¬ a = v by omega, ite_false]
      rw [this]; simp
    · rw [ih (by omega)]; simp [han]

/-- A copper element carrying a signed current `f` with ampacity `cap` (both directions). -/
structure FEdge where
  u : Nat
  v : Nat
  cap : Int
  f : Int
  deriving Repr, Inhabited

/-- Net current leaving node `x`. -/
def netOut (es : List FEdge) (x : Nat) : Int :=
  sumBy (fun e => (if e.u = x then e.f else 0) - (if e.v = x then e.f else 0)) es

/-- Kirchhoff-feasible flow from `s` to `t` on `n` nodes: within ampacity, conserved elsewhere. -/
def ValidFlow (n : Nat) (es : List FEdge) (s t : Nat) : Prop :=
  (∀ e ∈ es, e.u < n ∧ e.v < n ∧ -e.cap ≤ e.f ∧ e.f ≤ e.cap) ∧
  (∀ x, x < n → x ≠ s → x ≠ t → netOut es x = 0)

def checkFlow (n : Nat) (es : List FEdge) (s t : Nat) : Bool :=
  (es.all fun e => decide (e.u < n) && decide (e.v < n) && decide (-e.cap ≤ e.f) && decide (e.f ≤ e.cap)) &&
  (List.range n).all fun x => x == s || x == t || netOut es x == 0

theorem checkFlow_sound {n : Nat} {es : List FEdge} {s t : Nat} (h : checkFlow n es s t = true) :
    ValidFlow n es s t := by
  simp only [checkFlow, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq, Bool.or_eq_true,
    beq_iff_eq, List.mem_range] at h
  refine ⟨fun e he => ?_, fun x hx hs ht => ?_⟩
  · have := h.1 e he; omega
  · rcases h.2 x hx with (h1 | h1) | h1
    · exact absurd h1 hs
    · exact absurd h1 ht
    · exact h1

/-- Total ampacity of the elements crossing the cut `S`. -/
def cutCap (S : Nat → Bool) (es : List FEdge) : Int :=
  sumBy (fun e => if S e.u != S e.v then e.cap else 0) es

theorem cut_sum (S : Nat → Bool) (n : Nat) : ∀ es : List FEdge, (∀ e ∈ es, e.u < n ∧ e.v < n) →
    sumBy (fun x => if S x then netOut es x else 0) (List.range n) =
    sumBy (fun e => (if S e.u then e.f else 0) - (if S e.v then e.f else 0)) es := by
  intro es
  induction es with
  | nil =>
    intro _
    simp only [netOut, sumBy]
    rw [sumBy_congr (g := fun _ => 0) (by intro a _; simp)]; exact sumBy_zero _
  | cons e es ih =>
    intro hb
    have hb' := hb e List.mem_cons_self
    have split : ∀ x, (if S x then netOut (e :: es) x else 0) =
        ((if e.u = x then (if S x then e.f else 0) else 0) -
          (if e.v = x then (if S x then e.f else 0) else 0)) +
        (if S x then netOut es x else 0) := by
      intro x
      simp only [netOut, sumBy]
      by_cases h1 : S x = true <;> by_cases h2 : e.u = x <;> by_cases h3 : e.v = x <;>
        simp [h1, h2, h3]
    rw [sumBy_congr (fun x _ => split x), sumBy_add, sumBy_sub,
      sumBy_indicator (fun x => if S x then e.f else 0) e.u n hb'.1,
      sumBy_indicator (fun x => if S x then e.f else 0) e.v n hb'.2,
      ih (fun e' he' => hb e' (List.mem_cons_of_mem _ he'))]
    simp only [sumBy]

/-- **Weak max-flow/min-cut duality.** No feasible flow carries more current from `s` to `t`
than the ampacity of any cut separating them. -/
theorem flow_le_cut {n : Nat} {es : List FEdge} {s t : Nat} (S : Nat → Bool) (hs : s < n)
    (hS : S s = true) (hT : S t = false) (hv : ValidFlow n es s t) :
    netOut es s ≤ cutCap S es := by
  have e1 : sumBy (fun x => if S x then netOut es x else 0) (List.range n) = netOut es s := by
    rw [sumBy_congr (g := fun x => if s = x then netOut es x else 0)]
    · exact sumBy_indicator (netOut es) s n hs
    · intro x hx
      have hxn := List.mem_range.mp hx
      by_cases h1 : s = x
      · subst h1; simp [hS]
      · by_cases h2 : x = t
        · subst h2; simp [hT, h1]
        · simp [h1, hv.2 x hxn (fun h => h1 h.symm) h2]
  rw [← e1, cut_sum S n es (fun e he => ⟨(hv.1 e he).1, (hv.1 e he).2.1⟩)]
  apply sumBy_le
  intro e he
  have := hv.1 e he
  cases h1 : S e.u <;> cases h2 : S e.v <;> simp <;> omega

/-- A cut whose ampacity is below the demand refutes every feasible flow of that value. -/
theorem cut_refutes {n : Nat} {es : List FEdge} {s t : Nat} (S : Nat → Bool) (hs : s < n)
    (hS : S s = true) (hT : S t = false) {req : Int} (hc : cutCap S es < req) :
    ¬ (ValidFlow n es s t ∧ req ≤ netOut es s) := by
  intro ⟨hv, hr⟩
  have := flow_le_cut S hs hS hT hv; omega

end Eda
