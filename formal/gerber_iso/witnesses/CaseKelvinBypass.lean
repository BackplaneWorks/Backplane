/- Written by `iso_verify::lean_export` (native/host/src/kicad/gerber/iso_verify.rs): the extraction of one fab output set and the
   verdict on it, for Lean's kernel to check again. Not edited by hand. -/
import GerberIso.Iso
set_option maxRecDepth 100000
set_option maxHeartbeats 4000000
namespace GerberIso.Export.CaseKelvinBypass
open GerberIso

def nodes : List Node := [
  .cu 1 (.cap ⟨0, 0⟩ ⟨0, 0⟩ 500000),
  .cu 1 (.cap ⟨1000000, 0⟩ ⟨1000000, 0⟩ 500000),
  .cu 1 (.cap ⟨(-1000000), 3000000⟩ ⟨(-1000000), 3000000⟩ 500000),
  .cu 1 (.poly [⟨1, 0, 1000000⟩, ⟨(-1), 0, 0⟩, ⟨0, 1, 100000⟩, ⟨0, (-1), 100000⟩]),
  .cu 1 (.poly [⟨1, 0, 100000⟩, ⟨(-1), 0, 100000⟩, ⟨0, 1, 3100000⟩, ⟨0, (-1), (-200000)⟩]),
  .cu 1 (.cap ⟨1000000, 0⟩ ⟨1000000, 3000000⟩ 200000),
  .cu 1 (.cap ⟨1000000, 3000000⟩ ⟨(-1000000), 3000000⟩ 200000)
]

def forest : Forest := {
  lab := [0, 0, 0, 0, 0, 0, 0],
  par := [0, 3, 6, 0, 0, 6, 4],
  dep := [0, 2, 3, 1, 1, 3, 2],
  wit := [⟨0, 0⟩, ⟨1000000, 0⟩, ⟨(-1000000), 3000000⟩, ⟨0, 0⟩, ⟨0, 200000⟩, ⟨1000000, 3000000⟩, ⟨0, 3000000⟩] }

def certTable : List (List (Option SepCert)) := [
  [none, none, none, none, none, none, none],
  [none, none, none, none, none, none, none],
  [none, none, none, none, none, none, none],
  [none, none, none, none, none, none, none],
  [none, none, none, none, none, none, none],
  [none, none, none, none, none, none, none],
  [none, none, none, none, none, none, none]
]

def certs (i j : Nat) : Option SepCert := (certTable.getD i []).getD j none

def X : Extraction := ⟨nodes, forest, certs⟩

/-- 3 pad atoms: the node, and the number of the schematic net of its pin (0 = SENSE = FORCE, 1 = (tied) FORCE). -/
def pads : List Pad := [⟨0, 0⟩, ⟨1, 0⟩, ⟨2, 0⟩]

theorem certificates_check : (treeOK X.nodes X.forest && closedOK X.nodes X.forest.labOf X.certs) = true := by decide +kernel

def bridges : List Nat := [3]

def hops_0 : List (Nat × Pt) := [(4, ⟨0, 200000⟩), (6, ⟨0, 3000000⟩), (5, ⟨1000000, 3000000⟩), (1, ⟨1000000, 0⟩)]
theorem avoids_ties_0 : (0 :: hops_0.map Prod.fst).all (fun i => decide (i ∉ bridges)) = true := by decide +kernel

/-- A verified short: NT1.1 [SENSE] and NT1.2 [FORCE], joined through 5 conductors; each link's witness point in nm. -/
theorem short_0 : checkShort nodes ⟨0, 0⟩ ⟨1, 1⟩ hops_0 = true := by decide +kernel
theorem short_0_real : (0 : Nat) ≠ 1 ∧ Conn nodes 0 1 := short_sound short_0

theorem bypass_0 : (0 : Nat) ≠ 1 ∧ WithoutBridges nodes bridges 0 1 := bypass_sound short_0 avoids_ties_0

#print axioms certificates_check
#print axioms short_0_real
#print axioms bypass_0
end GerberIso.Export.CaseKelvinBypass
