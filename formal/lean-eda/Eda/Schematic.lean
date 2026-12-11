import Eda.Geom
import Eda.Graph
import Eda.Pcb
/-!
# Schematic layout: netlist refinement and drawing invariants

* `Valid_Refine` — a redrawn schematic has exactly the same netlist as the original: the same
  pins (by symbol and pin number, so polarity cannot flip), the same electrical types, the same
  pin-to-pin connectivity and the same net names. Connectivity is the mathematical
  reachability relation of the drawing (`Connected`), not an opaque net id; the checker is linked
  to it through `components_spec`.
* `Valid_SchGeom` — orthogonal wires, grid snap, no overlapping symbol/label boxes, no ambiguous
  four-way junctions, power symbols pointing the conventional way.

Rust mirror: `native/host/src/kicad/formal/schematic.rs`.
-/
namespace Eda

structure Wire where
  id : Nat
  node : Nat
  a : Pt
  b : Pt
  deriving Repr, Inhabited

structure SPin where
  node : Nat
  sym : Nat
  pin : Nat
  etype : Nat
  pos : Pt
  deriving Repr, Inhabited

structure SLabel where
  id : Nat
  node : Nat
  name : Nat
  pos : Pt
  deriving Repr, Inhabited

/-- A power symbol: kind 0 = ground, 1 = supply; its connection point and body centre. -/
structure PowerSym where
  id : Nat
  kind : Nat
  pin : Pt
  body : Pt
  deriving Repr, Inhabited

structure Sheet where
  n : Nat := 0
  grid : Int := 1
  wires : List Wire := []
  pins : List SPin := []
  labels : List SLabel := []
  juncs : List Pt := []
  boxes : List (Nat × Rect) := []
  powers : List PowerSym := []
  deriving Repr, Inhabited

/-- `p` lies on the closed segment `a b` (exact). -/
def onSeg (p a b : Pt) : Bool :=
  cross a b p == 0 && decide (min a.x b.x ≤ p.x) && decide (p.x ≤ max a.x b.x) &&
  decide (min a.y b.y ≤ p.y) && decide (p.y ≤ max a.y b.y)

/-- Two wires are joined: an end of one lies on the other, or a junction dot lies on both. -/
def wiresTouch (js : List Pt) (w v : Wire) : Bool :=
  onSeg w.a v.a v.b || onSeg w.b v.a v.b || onSeg v.a w.a w.b || onSeg v.b w.a w.b ||
  js.any fun j => onSeg j w.a w.b && onSeg j v.a v.b

/-- The electrical adjacency of a drawing. -/
def sheetEdges (sh : Sheet) : List Edge :=
  (sh.wires.flatMap fun w =>
    (sh.wires.filter fun v => decide (w.node < v.node) && wiresTouch sh.juncs w v).map fun v => (w.node, v.node)) ++
  (sh.pins.flatMap fun p =>
    (sh.wires.filter fun w => onSeg p.pos w.a w.b).map fun w => (p.node, w.node)) ++
  (sh.pins.flatMap fun p =>
    (sh.pins.filter fun q => decide (p.node < q.node) && p.pos == q.pos).map fun q => (p.node, q.node)) ++
  (sh.labels.flatMap fun l =>
    (sh.wires.filter fun w => onSeg l.pos w.a w.b).map fun w => (l.node, w.node)) ++
  (sh.labels.flatMap fun l =>
    (sh.pins.filter fun p => l.pos == p.pos).map fun p => (l.node, p.node)) ++
  (sh.labels.flatMap fun l =>
    (sh.labels.filter fun m => decide (l.node < m.node) && l.name == m.name).map fun m => (l.node, m.node))

/-- Two items of a sheet are on the same net. -/
def Connected (sh : Sheet) (x y : Nat) : Prop := Reach (sheetEdges sh) x y

def sameKey (p q : SPin) : Bool := p.sym == q.sym && p.pin == q.pin

/-- **Netlist refinement.** -/
def Valid_Refine (old new : Sheet) : Prop :=
  (∀ p ∈ old.pins, ∃ q ∈ new.pins, sameKey p q = true) ∧
  (∀ q ∈ new.pins, ∃ p ∈ old.pins, sameKey p q = true) ∧
  (∀ p ∈ old.pins, ∀ q ∈ new.pins, sameKey p q = true →
    p.etype = q.etype ∧
    ∀ s : Nat, (∃ l ∈ old.labels, l.name = s ∧ Connected old l.node p.node) ↔
               (∃ l ∈ new.labels, l.name = s ∧ Connected new l.node q.node)) ∧
  (∀ p ∈ old.pins, ∀ p' ∈ old.pins, ∀ q ∈ new.pins, ∀ q' ∈ new.pins,
    sameKey p q = true → sameKey p' q' = true →
    (Connected old p.node p'.node ↔ Connected new q.node q'.node))

/-- Net labels `(old, new)` of every key-matched pin pair. -/
def matched (old new : Sheet) (lo ln : Array Nat) : List (Nat × Nat) :=
  old.pins.flatMap fun p => (new.pins.filter fun q => sameKey p q).map fun q => (lab lo p.node, lab ln q.node)

/-- The matched labels form a one-to-one correspondence between old nets and new nets. -/
def bijective (m : List (Nat × Nat)) : Bool :=
  m.all fun x => m.all fun y => (x.1 == y.1) == (x.2 == y.2)

/-- Names of the net labels on the net of `node`. -/
def namesOf (sh : Sheet) (l : Array Nat) (node : Nat) : List Nat :=
  (sh.labels.filter fun x => lab l x.node == lab l node).map (·.name)

def refinePins (old new : Sheet) (lo ln : Array Nat) : Bool :=
  old.pins.all fun p => new.pins.all fun q => !sameKey p q ||
    (p.etype == q.etype &&
     (namesOf old lo p.node).all (fun s => (namesOf new ln q.node).contains s) &&
     (namesOf new ln q.node).all (fun s => (namesOf old lo p.node).contains s))

def checkRefine (old new : Sheet) : Bool :=
  match components old.n (sheetEdges old), components new.n (sheetEdges new) with
  | some lo, some ln =>
    (old.pins.all fun p => new.pins.any fun q => sameKey p q) &&
    (new.pins.all fun q => old.pins.any fun p => sameKey p q) &&
    refinePins old new lo ln && bijective (matched old new lo ln)
  | _, _ => false

theorem mem_namesOf {sh : Sheet} {l : Array Nat} {node s : Nat} :
    s ∈ namesOf sh l node ↔ ∃ x ∈ sh.labels, x.name = s ∧ lab l x.node = lab l node := by
  simp only [namesOf, List.mem_map, List.mem_filter, beq_iff_eq]
  constructor
  · rintro ⟨x, ⟨hx, hl⟩, hn⟩; exact ⟨x, hx, hn, hl⟩
  · rintro ⟨x, hx, hn, hl⟩; exact ⟨x, ⟨hx, hl⟩, hn⟩

/-- **Refinement soundness**: a redraw that passes the verifier has the same netlist. -/
theorem checkRefine_sound {old new : Sheet} (h : checkRefine old new = true) :
    Valid_Refine old new := by
  simp only [checkRefine] at h
  split at h
  · rename_i lo ln hlo hln
    have so := components_spec hlo
    have sn := components_spec hln
    simp only [Bool.and_eq_true, List.all_eq_true, List.any_eq_true] at h
    obtain ⟨⟨⟨ht1, ht2⟩, hp⟩, hb⟩ := h
    refine ⟨ht1, fun q hq => ?_, fun p hp' q hq hk => ?_, fun p hp1 p' hp2 q hq1 q' hq2 hk hk' => ?_⟩
    · exact ht2 q hq
    · have := hp
      simp only [refinePins, List.all_eq_true, Bool.or_eq_true, Bool.not_eq_true',
        Bool.and_eq_true, beq_iff_eq, List.contains_iff_mem] at this
      rcases this p hp' q hq with hf | ⟨⟨het, hn1⟩, hn2⟩
      · rw [hk] at hf; cases hf
      · refine ⟨het, fun s => ?_⟩
        constructor
        · rintro ⟨l, hl, hname, hc⟩
          have := hn1 s (mem_namesOf.mpr ⟨l, hl, hname, (so _ _).mpr hc⟩)
          obtain ⟨x, hx, hxn, hxl⟩ := mem_namesOf.mp this
          exact ⟨x, hx, hxn, (sn _ _).mp hxl⟩
        · rintro ⟨l, hl, hname, hc⟩
          have := hn2 s (mem_namesOf.mpr ⟨l, hl, hname, (sn _ _).mpr hc⟩)
          obtain ⟨x, hx, hxn, hxl⟩ := mem_namesOf.mp this
          exact ⟨x, hx, hxn, (so _ _).mp hxl⟩
    · have m1 : (lab lo p.node, lab ln q.node) ∈ matched old new lo ln := by
        simp only [matched, List.mem_flatMap, List.mem_map, List.mem_filter]
        exact ⟨p, hp1, q, ⟨hq1, hk⟩, rfl⟩
      have m2 : (lab lo p'.node, lab ln q'.node) ∈ matched old new lo ln := by
        simp only [matched, List.mem_flatMap, List.mem_map, List.mem_filter]
        exact ⟨p', hp2, q', ⟨hq2, hk'⟩, rfl⟩
      simp only [bijective, List.all_eq_true, beq_iff_eq] at hb
      have hb' := hb _ m1 _ m2
      simp only at hb'
      unfold Connected
      rw [← so, ← sn]
      constructor
      · intro e; have : (lab lo p.node == lab lo p'.node) = true := by simpa using e
        rw [hb'] at this; simpa using this
      · intro e; have : (lab ln q.node == lab ln q'.node) = true := by simpa using e
        rw [← hb'] at this; simpa using this
  · cases h

/-! ## Drawing invariants -/

/-- Number of wire arms meeting at `p`: an end counts one, a pass-through counts two. -/
def arms (ws : List Wire) (p : Pt) : Nat :=
  (ws.map fun w =>
    if w.a == p || w.b == p then 1 else if onSeg p w.a w.b then 2 else 0).sum

/-- Pairwise disjointness of labelled boxes. -/
def boxClashes : List (Nat × Rect) → List (Nat × Nat)
  | [] => []
  | a :: rest => ((rest.filter fun b => !rectsDisjoint a.2 b.2).map fun b => (a.1, b.1)) ++ boxClashes rest

def BoxesDisjoint : List (Nat × Rect) → Prop
  | [] => True
  | a :: rest => (∀ b ∈ rest, ∀ p : Pt, p ∈ a.2 → p ∈ b.2 → False) ∧ BoxesDisjoint rest

theorem boxClashes_sound : ∀ {bs : List (Nat × Rect)}, boxClashes bs = [] → BoxesDisjoint bs := by
  intro bs
  induction bs with
  | nil => intro _; trivial
  | cons a rest ih =>
    intro h
    simp only [boxClashes, List.append_eq_nil_iff] at h
    refine ⟨fun b hb p ha hb' => ?_, ih h.2⟩
    have := filter_map_nil h.1 b hb
    simp only [Bool.not_eq_false'] at this
    exact rectsDisjoint_sound this p ha hb'

def onGrid (g : Int) (p : Pt) : Bool := p.x % g == 0 && p.y % g == 0

def powerOK (pw : PowerSym) : Bool :=
  if pw.kind = 0 then decide (pw.pin.y < pw.body.y) else decide (pw.body.y < pw.pin.y)

def Valid_SchGeom (sh : Sheet) : Prop :=
  (∀ w ∈ sh.wires, w.a.x = w.b.x ∨ w.a.y = w.b.y) ∧
  (∀ w ∈ sh.wires, sh.grid ∣ w.a.x ∧ sh.grid ∣ w.a.y ∧ sh.grid ∣ w.b.x ∧ sh.grid ∣ w.b.y) ∧
  (∀ p ∈ sh.pins, sh.grid ∣ p.pos.x ∧ sh.grid ∣ p.pos.y) ∧
  (∀ l ∈ sh.labels, sh.grid ∣ l.pos.x ∧ sh.grid ∣ l.pos.y) ∧
  BoxesDisjoint sh.boxes ∧
  (∀ j ∈ sh.juncs, arms sh.wires j ≤ 3) ∧
  (∀ w ∈ sh.wires, arms sh.wires w.a ≤ 3 ∧ arms sh.wires w.b ≤ 3) ∧
  (∀ pw ∈ sh.powers, (pw.kind = 0 → pw.pin.y < pw.body.y) ∧ (pw.kind ≠ 0 → pw.body.y < pw.pin.y))

/-- Witnesses `(kind, id, id2)`: 0 = non-orthogonal wire, 1 = wire off grid, 2 = pin off grid,
3 = label off grid, 4 = overlapping boxes, 5 = four-way junction (index in the junction list),
6 = four-way at a wire end, 7 = power symbol upside down. -/
def schViolations (sh : Sheet) : List (Nat × Nat × Nat) :=
  ((sh.wires.filter fun w => !(w.a.x == w.b.x || w.a.y == w.b.y)).map fun w => (0, w.id, 0)) ++
  ((sh.wires.filter fun w => !(onGrid sh.grid w.a && onGrid sh.grid w.b)).map fun w => (1, w.id, 0)) ++
  ((sh.pins.filter fun p => !onGrid sh.grid p.pos).map fun p => (2, p.sym, p.pin)) ++
  ((sh.labels.filter fun l => !onGrid sh.grid l.pos).map fun l => (3, l.id, 0)) ++
  ((boxClashes sh.boxes).map fun c => (4, c.1, c.2)) ++
  ((sh.juncs.filter fun j => decide (3 < arms sh.wires j)).map fun j => (5, j.x.toNat, j.y.toNat)) ++
  ((sh.wires.filter fun w => decide (3 < arms sh.wires w.a) || decide (3 < arms sh.wires w.b)).map
    fun w => (6, w.id, 0)) ++
  ((sh.powers.filter fun pw => !powerOK pw).map fun pw => (7, pw.id, 0))

def checkSchGeom (sh : Sheet) : Bool := (schViolations sh).isEmpty

theorem onGrid_dvd {g : Int} {p : Pt} (h : onGrid g p = true) : g ∣ p.x ∧ g ∣ p.y := by
  simp only [onGrid, Bool.and_eq_true, beq_iff_eq] at h
  exact ⟨Int.dvd_of_emod_eq_zero h.1, Int.dvd_of_emod_eq_zero h.2⟩

theorem checkSchGeom_sound {sh : Sheet} (h : checkSchGeom sh = true) : Valid_SchGeom sh := by
  simp only [checkSchGeom, schViolations, List.isEmpty_iff, List.append_eq_nil_iff] at h
  obtain ⟨⟨⟨⟨⟨⟨⟨h0, h1⟩, h2⟩, h3⟩, h4⟩, h5⟩, h6⟩, h7⟩ := h
  refine ⟨fun w hw => ?_, fun w hw => ?_, fun p hp => ?_, fun l hl => ?_, ?_, fun j hj => ?_,
    fun w hw => ?_, fun pw hpw => ?_⟩
  · have := filter_map_nil h0 w hw
    simp only [Bool.not_eq_false', Bool.or_eq_true, beq_iff_eq] at this; exact this
  · have := filter_map_nil h1 w hw
    simp only [Bool.not_eq_false', Bool.and_eq_true] at this
    exact ⟨(onGrid_dvd this.1).1, (onGrid_dvd this.1).2, (onGrid_dvd this.2).1, (onGrid_dvd this.2).2⟩
  · have := filter_map_nil h2 p hp
    simp only [Bool.not_eq_false'] at this; exact onGrid_dvd this
  · have := filter_map_nil h3 l hl
    simp only [Bool.not_eq_false'] at this; exact onGrid_dvd this
  · exact boxClashes_sound (by simpa using h4)
  · have := filter_map_nil h5 j hj
    simp only [decide_eq_false_iff_not] at this; omega
  · have := filter_map_nil h6 w hw
    simp only [Bool.or_eq_false_iff, decide_eq_false_iff_not] at this; omega
  · have := filter_map_nil h7 pw hpw
    simp only [Bool.not_eq_false', powerOK] at this
    constructor
    · intro hk; simp only [hk, ite_true] at this; exact of_decide_eq_true this
    · intro hk; simp only [hk, ite_false] at this; exact of_decide_eq_true this

end Eda
