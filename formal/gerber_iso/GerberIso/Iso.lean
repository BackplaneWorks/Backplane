/-
  GerberIso.Iso — the netlist isomorphism, and what a counterexample is.

  A PAD is a conductor node that the Gerber set says is a pin (X2 `TO.P,<ref>,<pin>`), with the net
  the SCHEMATIC gives that pin.  `verifyGerberNetlistIso` checks the extraction certificates
  (GerberIso.Conn) and that the copper's partition of the pads is the schematic's.

  * `verify_sound`     true  ⇒  two pads are connected by copper/barrels  ⇔  the schematic has them on
                               one net; and there is a bijection between the extracted nets and the
                               schematic nets that keeps every pad's membership.
  * `short_sound`      a short it reports is real: different schematic nets, and a chain of
                       conductors from one pad to the other, a witness point (nm) at every link.
  * `open_sound`       an open it reports is real: one schematic net, and no chain at all.
  * `verify_false_cex` false ⇒ there is such a pair of pads.
-/
import GerberIso.Conn

namespace GerberIso

structure Pad where
  node : Nat
  net : Nat
deriving Repr, DecidableEq

/-- The copper's partition of the pads is the schematic's: for every two pads, one label ⇔ one net. -/
def verifyIso (lab : Nat → Nat) (pads : List Pad) : Bool :=
  pads.all fun p => pads.all fun q => (lab p.node == lab q.node) == (p.net == q.net)

theorem verifyIso_iff {lab : Nat → Nat} {pads : List Pad} (h : verifyIso lab pads = true)
    {p q : Pad} (hp : p ∈ pads) (hq : q ∈ pads) : lab p.node = lab q.node ↔ p.net = q.net := by
  have := List.all_eq_true.mp (List.all_eq_true.mp h p hp) q hq
  by_cases h1 : lab p.node = lab q.node <;> by_cases h2 : p.net = q.net <;> simp_all

/-- The schematic net of an extracted net: the net of the first pad carrying that label. -/
def netOfLab (lab : Nat → Nat) (pads : List Pad) (l : Nat) : Nat :=
  match pads.find? (fun p => lab p.node == l) with
  | some p => p.net
  | none => 0

/-- The extracted net of a schematic net: the label of the first pad on that net. -/
def labOfNet (lab : Nat → Nat) (pads : List Pad) (s : Nat) : Nat :=
  match pads.find? (fun p => p.net == s) with
  | some p => lab p.node
  | none => 0

/-- **The bijection.** If the partitions agree, `netOfLab` and `labOfNet` are inverse maps between
the extracted nets (the labels of the pads) and the schematic nets (the nets of the pads), and they
keep every pad where it is: a pad with label `l` is on the net `netOfLab l`, a pad on the net `s`
has the label `labOfNet s`. -/
theorem iso_bijection {lab : Nat → Nat} {pads : List Pad} (h : verifyIso lab pads = true) :
    (∀ p ∈ pads, netOfLab lab pads (lab p.node) = p.net) ∧
    (∀ p ∈ pads, labOfNet lab pads p.net = lab p.node) := by
  constructor
  · intro p hp
    unfold netOfLab
    cases hf : pads.find? (fun q => lab q.node == lab p.node) with
    | none =>
      have := List.find?_eq_none.mp hf p hp
      simp at this
    | some q =>
      have hq := List.mem_of_find?_eq_some hf
      have hl : lab q.node = lab p.node := by simpa using List.find?_some hf
      exact (verifyIso_iff h hq hp).mp hl
  · intro p hp
    unfold labOfNet
    cases hf : pads.find? (fun q => q.net == p.net) with
    | none =>
      have := List.find?_eq_none.mp hf p hp
      simp at this
    | some q =>
      have hq := List.mem_of_find?_eq_some hf
      have hl : q.net = p.net := by simpa using List.find?_some hf
      exact (verifyIso_iff h hq hp).mpr hl

/-- The two maps are inverse on the nets that have pads. -/
theorem iso_inverse {lab : Nat → Nat} {pads : List Pad} (h : verifyIso lab pads = true) :
    (∀ p ∈ pads, labOfNet lab pads (netOfLab lab pads (lab p.node)) = lab p.node) ∧
    (∀ p ∈ pads, netOfLab lab pads (labOfNet lab pads p.net) = p.net) := by
  obtain ⟨h1, h2⟩ := iso_bijection h
  exact ⟨fun p hp => by rw [h1 p hp, h2 p hp], fun p hp => by rw [h2 p hp, h1 p hp]⟩

/-- If the partitions disagree, two pads show it. -/
theorem verify_false_cex {lab : Nat → Nat} {pads : List Pad} (h : verifyIso lab pads = false) :
    ∃ p ∈ pads, ∃ q ∈ pads,
      (lab p.node = lab q.node ∧ p.net ≠ q.net) ∨ (lab p.node ≠ lab q.node ∧ p.net = q.net) := by
  unfold verifyIso at h
  obtain ⟨p, hp, hp'⟩ := List.all_eq_false.mp h
  have hp'' : (pads.all fun q => (lab p.node == lab q.node) == (p.net == q.net)) = false := by simpa using hp'
  obtain ⟨q, hq, hne⟩ := List.all_eq_false.mp hp''
  have hne' : ¬ ((lab p.node == lab q.node) = (p.net == q.net)) := by simpa using hne
  refine ⟨p, hp, q, hq, ?_⟩
  by_cases h1 : lab p.node = lab q.node
  · by_cases h2 : p.net = q.net
    · exact absurd (by rw [beq_iff_eq.mpr h1, beq_iff_eq.mpr h2]) hne'
    · exact Or.inl ⟨h1, h2⟩
  · by_cases h2 : p.net = q.net
    · exact Or.inr ⟨h1, h2⟩
    · exact absurd (by rw [beq_eq_false_iff_ne.mpr h1, beq_eq_false_iff_ne.mpr h2]) hne'

/-! ### The whole check -/

/-- An extraction with its certificates. -/
structure Extraction where
  nodes : List Node
  forest : Forest
  certs : Nat → Nat → Option SepCert

def padsOK (X : Extraction) (pads : List Pad) : Bool := pads.all fun p => decide (p.node < X.nodes.length)

/-- **`verify_gerber_netlist_iso`.** -/
def verifyGerberNetlistIso (X : Extraction) (pads : List Pad) : Bool :=
  padsOK X pads && treeOK X.nodes X.forest && closedOK X.nodes X.forest.labOf X.certs
    && verifyIso X.forest.labOf pads

/-- **Netlist isomorphism.** When the check passes:
1. two pads are connected (by copper atoms and plated barrels) exactly when the schematic puts them
   on one net — no open, no short, anywhere between pads;
2. the maps between extracted nets and schematic nets are inverse bijections keeping every pad. -/
theorem verify_sound {X : Extraction} {pads : List Pad} (h : verifyGerberNetlistIso X pads = true) :
    (∀ p ∈ pads, ∀ q ∈ pads, Conn X.nodes p.node q.node ↔ p.net = q.net) ∧
    (∀ p ∈ pads, netOfLab X.forest.labOf pads (X.forest.labOf p.node) = p.net) ∧
    (∀ p ∈ pads, labOfNet X.forest.labOf pads p.net = X.forest.labOf p.node) := by
  simp only [verifyGerberNetlistIso, Bool.and_eq_true] at h
  obtain ⟨⟨⟨hpads, ht⟩, hc⟩, hv⟩ := h
  have hlt : ∀ p ∈ pads, p.node < X.nodes.length := fun p hp => by
    simpa using List.all_eq_true.mp hpads p hp
  refine ⟨?_, iso_bijection hv⟩
  intro p hp q hq
  rw [← extract_exact ht hc (hlt p hp) (hlt q hq)]
  exact verifyIso_iff hv hp hq

/-! ### Counterexamples -/

/-- A chain of conductors from node `i` to node `j`: at each hop the next node and the witness point. -/
def checkPath (nodes : List Node) : Nat → List (Nat × Pt) → Nat → Bool
  | i, [], j => i == j
  | i, (k, w) :: t, j => edgeWit nodes i k w && checkPath nodes k t j

theorem path_sound {nodes : List Node} : ∀ (hops : List (Nat × Pt)) (i j : Nat),
    checkPath nodes i hops j = true → Conn nodes i j := by
  intro hops
  induction hops with
  | nil => intro i j h; have : i = j := by simpa [checkPath] using h
           subst this; exact .refl _
  | cons kw t ih =>
    intro i j h
    obtain ⟨k, w⟩ := kw
    simp only [checkPath, Bool.and_eq_true] at h
    exact Reach.trans (Reach.of_edge (edgeWit_sound h.1)) (ih k j h.2)

/-- A reported short: two pads on different schematic nets, and a chain between them. -/
def checkShort (nodes : List Node) (p q : Pad) (hops : List (Nat × Pt)) : Bool :=
  p.net != q.net && checkPath nodes p.node hops q.node

/-- **A reported short is a real short**, and every link of the chain has a point, in exact
nanometres, that lies in both conductors (`edgeWit_point`). -/
theorem short_sound {nodes : List Node} {p q : Pad} {hops : List (Nat × Pt)}
    (h : checkShort nodes p q hops = true) : p.net ≠ q.net ∧ Conn nodes p.node q.node := by
  simp only [checkShort, Bool.and_eq_true, bne_iff_ne] at h
  exact ⟨h.1, path_sound hops _ _ h.2⟩

/-- A reported open: two pads on one schematic net with different labels, under a checked closure. -/
def checkOpen (nodes : List Node) (lab : Nat → Nat) (certs : Nat → Nat → Option SepCert) (p q : Pad) : Bool :=
  p.net == q.net && closedOK nodes lab certs && lab p.node != lab q.node

/-- **A reported open is a real open**: no chain of conductors joins the two pads. -/
theorem open_sound {nodes : List Node} {lab : Nat → Nat} {certs : Nat → Nat → Option SepCert} {p q : Pad}
    (h : checkOpen nodes lab certs p q = true) : p.net = q.net ∧ ¬ Conn nodes p.node q.node := by
  simp only [checkOpen, Bool.and_eq_true, bne_iff_ne, beq_iff_eq] at h
  exact ⟨h.1.1, fun hr => h.2 (closed_sound h.1.2 hr)⟩

/-- When the certificates check and the partitions disagree, the pair that shows it is a real short
or a real open: the check never fails for a reason that is not on the board. -/
theorem diff_sound {X : Extraction} {pads : List Pad}
    (hpads : padsOK X pads = true) (ht : treeOK X.nodes X.forest = true)
    (hc : closedOK X.nodes X.forest.labOf X.certs = true) (hv : verifyIso X.forest.labOf pads = false) :
    ∃ p ∈ pads, ∃ q ∈ pads,
      (p.net ≠ q.net ∧ Conn X.nodes p.node q.node) ∨ (p.net = q.net ∧ ¬ Conn X.nodes p.node q.node) := by
  obtain ⟨p, hp, q, hq, hcase⟩ := verify_false_cex hv
  have hlt : ∀ p ∈ pads, p.node < X.nodes.length := fun p hp => by
    simpa using List.all_eq_true.mp hpads p hp
  refine ⟨p, hp, q, hq, ?_⟩
  rcases hcase with ⟨hl, hn⟩ | ⟨hl, hn⟩
  · exact Or.inl ⟨hn, tree_sound ht (hlt p hp) (hlt q hq) hl⟩
  · exact Or.inr ⟨hn, fun hr => hl (closed_sound hc hr)⟩

/-! ### Net ties

The bridge nodes are an input, just like the pin assignments. Full connectivity uses
the joined nets. Here we keep the original nets and disallow steps through a bridge.
We require isolation only, as lifting a bridge can also split a single net. -/

abbrev WithoutBridges (nodes : List Node) (bridges : List Nat) : Nat → Nat → Prop :=
  Reach (fun i j => i ∉ bridges ∧ j ∉ bridges ∧ J nodes i j)

def checkIsolation (nodes : List Node) (bridges : List Nat) (lab : Nat → Nat)
    (certs : Nat → Nat → Option SepCert) (pads : List Pad) : Bool :=
  ((List.range nodes.length).all fun i => (List.range nodes.length).all fun j =>
    decide (i ∈ bridges) || decide (j ∈ bridges) || lab i == lab j || sepOK nodes certs i j) &&
  (pads.all fun p => decide (p.node < nodes.length) && decide (p.node ∉ bridges) &&
    pads.all fun q => lab p.node != lab q.node || p.net == q.net)

theorem isolation_sound {nodes : List Node} {bridges : List Nat} {lab : Nat → Nat}
    {certs : Nat → Nat → Option SepCert} {pads : List Pad}
    (h : checkIsolation nodes bridges lab certs pads = true) :
    ∀ p ∈ pads, ∀ q ∈ pads, WithoutBridges nodes bridges p.node q.node → p.net = q.net := by
  intro p hp q hq path
  simp only [checkIsolation, Bool.and_eq_true] at h
  have eq : lab p.node = lab q.node := by
    apply Reach.lab_const _ path
    rintro i j ⟨hi, hj, join⟩
    have lt : i < nodes.length ∧ j < nodes.length := by
      obtain ⟨_, _, a, b, _⟩ := join
      exact ⟨(List.getElem?_eq_some_iff.mp a).1, (List.getElem?_eq_some_iff.mp b).1⟩
    have edge := List.all_eq_true.mp (List.all_eq_true.mp h.1 i (List.mem_range.mpr lt.1)) j (List.mem_range.mpr lt.2)
    simp [hi, hj] at edge
    exact edge.resolve_right (fun sep => sepOK_sound sep join)
  have row := List.all_eq_true.mp h.2 p hp
  simp only [Bool.and_eq_true] at row
  have pair := List.all_eq_true.mp row.2 q hq
  simpa [eq] using pair

/-- The very same path that witnessed a short avoids every bridge, including at its endpoints. -/
theorem bypass_sound {nodes : List Node} {bridges : List Nat} {p q : Pad} {hops : List (Nat × Pt)}
    (h : checkShort nodes p q hops = true)
    (avoid : (p.node :: hops.map Prod.fst).all (fun i => decide (i ∉ bridges)) = true) :
    p.net ≠ q.net ∧ WithoutBridges nodes bridges p.node q.node := by
  simp only [checkShort, Bool.and_eq_true, bne_iff_ne] at h
  refine ⟨h.1, ?_⟩
  suffices ∀ (xs : List (Nat × Pt)) (i : Nat), checkPath nodes i xs q.node = true →
      (i :: xs.map Prod.fst).all (fun k => decide (k ∉ bridges)) = true →
      WithoutBridges nodes bridges i q.node from this hops p.node h.2 avoid
  intro xs
  induction xs with
  | nil =>
    intro i hp _
    have e : i = q.node := by simpa [checkPath] using hp
    rw [e]
    exact .refl _
  | cons kw t ih =>
    obtain ⟨k, w⟩ := kw
    intro i hp ok
    simp only [checkPath, Bool.and_eq_true] at hp
    rw [List.map_cons, List.all_cons, Bool.and_eq_true] at ok
    have step := ok.2
    rw [List.all_cons, Bool.and_eq_true] at step
    exact Reach.trans (Reach.of_edge ⟨of_decide_eq_true ok.1, of_decide_eq_true step.1, edgeWit_sound hp.1⟩)
      (ih k hp.2 ok.2)

end GerberIso
