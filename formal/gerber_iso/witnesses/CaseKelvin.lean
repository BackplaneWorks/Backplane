/- Written by `iso_verify::lean_export` (native/host/src/kicad/gerber/iso_verify.rs): the extraction of one fab output set and the
   verdict on it, for Lean's kernel to check again. Not edited by hand. -/
import GerberIso.Iso
set_option maxRecDepth 100000
set_option maxHeartbeats 4000000
namespace GerberIso.Export.CaseKelvin
open GerberIso

def nodes : List Node := [
  .cu 1 (.cap ⟨0, 0⟩ ⟨0, 0⟩ 500000),
  .cu 1 (.cap ⟨1000000, 0⟩ ⟨1000000, 0⟩ 500000),
  .cu 1 (.cap ⟨(-1000000), 3000000⟩ ⟨(-1000000), 3000000⟩ 500000),
  .cu 1 (.poly [⟨1, 0, 1000000⟩, ⟨(-1), 0, 0⟩, ⟨0, 1, 100000⟩, ⟨0, (-1), 100000⟩]),
  .cu 1 (.poly [⟨1, 0, 100000⟩, ⟨(-1), 0, 100000⟩, ⟨0, 1, 2600000⟩, ⟨0, (-1), (-200000)⟩]),
  .cu 1 (.cap ⟨1000000, 0⟩ ⟨1000000, 3000000⟩ 200000),
  .cu 1 (.cap ⟨1000000, 3000000⟩ ⟨(-1000000), 3000000⟩ 200000)
]

def forest : Forest := {
  lab := [0, 0, 0, 0, 0, 0, 0],
  par := [0, 3, 6, 0, 0, 3, 5],
  dep := [0, 2, 4, 1, 1, 2, 3],
  wit := [⟨0, 0⟩, ⟨1000000, 0⟩, ⟨(-1000000), 3000000⟩, ⟨0, 0⟩, ⟨0, 200000⟩, ⟨1000000, 0⟩, ⟨1000000, 3000000⟩] }

def certTable : List (List (Option SepCert)) := [
  [none, some ⟨[(1, ⟨1, 0, 250000⟩)], [(1, ⟨(-1), 0, (-750000)⟩)]⟩, some ⟨[(1, ⟨0, 1, 250000⟩)], [(1, ⟨0, (-1), (-2750000)⟩)]⟩, none, none, some ⟨[(1, ⟨1, 0, 250000⟩)], [(1, ⟨(-1), 0, (-900000)⟩)]⟩, some ⟨[(1, ⟨0, 1, 250000⟩)], [(1, ⟨0, (-1), (-2900000)⟩)]⟩],
  [some ⟨[(1, ⟨(-1), 0, (-750000)⟩)], [(1, ⟨1, 0, 250000⟩)]⟩, none, none, none, some ⟨[(1, ⟨(-1), 0, (-750000)⟩)], [(1, ⟨1, 0, 100000⟩)]⟩, none, none],
  [some ⟨[(1, ⟨1, 0, (-750000)⟩)], [(1, ⟨(-1), 0, 250000⟩)]⟩, none, none, none, some ⟨[(1, ⟨1, 0, (-750000)⟩)], [(1, ⟨(-1), 0, 100000⟩)]⟩, none, none],
  [none, none, none, none, none, none, none],
  [none, some ⟨[(1, ⟨1, 0, 100000⟩)], [(1, ⟨(-1), 0, (-750000)⟩)]⟩, some ⟨[(1, ⟨0, 1, 2600000⟩)], [(1, ⟨0, (-1), (-2750000)⟩)]⟩, none, none, some ⟨[(1, ⟨1, 0, 100000⟩)], [(1, ⟨(-1), 0, (-900000)⟩)]⟩, some ⟨[(1, ⟨0, 1, 2600000⟩)], [(1, ⟨0, (-1), (-2900000)⟩)]⟩],
  [some ⟨[(1, ⟨(-1), 0, (-900000)⟩)], [(1, ⟨1, 0, 250000⟩)]⟩, none, none, none, some ⟨[(1, ⟨(-1), 0, (-900000)⟩)], [(1, ⟨1, 0, 100000⟩)]⟩, none, none],
  [some ⟨[(1, ⟨0, (-1), (-2900000)⟩)], [(1, ⟨0, 1, 250000⟩)]⟩, none, none, none, some ⟨[(1, ⟨0, (-1), (-2900000)⟩)], [(1, ⟨0, 1, 2600000⟩)]⟩, none, none]
]

def certs (i j : Nat) : Option SepCert := (certTable.getD i []).getD j none

def X : Extraction := ⟨nodes, forest, certs⟩

/-- 3 pad atoms: the node, and the number of the schematic net of its pin (0 = SENSE = FORCE, 1 = (tied) FORCE). -/
def pads : List Pad := [⟨0, 0⟩, ⟨1, 0⟩, ⟨2, 0⟩]

theorem certificates_check : (treeOK X.nodes X.forest && closedOK X.nodes X.forest.labOf X.certs) = true := by decide +kernel

def bridges : List Nat := [3]

/-- The verdict: certified. By `verify_sound`, two pads are connected exactly when the schematic has them on one net. -/
theorem certified : verifyGerberNetlistIso X pads = true := by decide +kernel

theorem meaning : ∀ p ∈ pads, ∀ q ∈ pads, Conn X.nodes p.node q.node ↔ p.net = q.net := (verify_sound certified).1

def originalPads : List Pad := [⟨0, 0⟩, ⟨1, 1⟩, ⟨2, 1⟩]
def liftedLabel (i : Nat) : Nat := ([0, 1, 1, 3, 0, 1, 1] : List Nat).getD i i

theorem isolated : checkIsolation nodes bridges liftedLabel certs originalPads = true := by decide +kernel
theorem isolation : ∀ p ∈ originalPads, ∀ q ∈ originalPads, WithoutBridges nodes bridges p.node q.node → p.net = q.net := isolation_sound isolated

#print axioms certificates_check
#print axioms meaning
#print axioms isolation
end GerberIso.Export.CaseKelvin
