/- Written by `iso_verify::lean_export` (native/host/src/kicad/gerber/iso_verify.rs): the opens of one fab output set whose copper is
   cut by a round clear, for Lean's kernel to check again. The conductors are the MAY pieces: each clear draw taken as a polygon
   inside it (`inner_sub`, `cut_under_complete`), so they hold all the copper there may be. Not edited by hand. -/
import GerberIso.Iso
set_option maxRecDepth 100000
set_option maxHeartbeats 4000000
namespace GerberIso.Export.CaseDrillCut
open GerberIso

def nodes : List Node := [
  .cu 1 (.cap ⟨(-3000000), 0⟩ ⟨(-3000000), 0⟩ 600000),
  .cu 1 (.cap ⟨3000000, 0⟩ ⟨3000000, 0⟩ 600000),
  .cu 1 (.clip ⟨(-3000000), 0⟩ ⟨3000000, 0⟩ 200000 [⟨(-1), 0, (-1000)⟩]),
  .cu 1 (.clip ⟨(-3000000), 0⟩ ⟨3000000, 0⟩ 200000 [⟨1, 0, (-1000)⟩, ⟨1, 0, 1000⟩])
]

def labs : List Nat := [0, 1, 1, 0]
def lab (i : Nat) : Nat := labs.getD i i

def certTable : List (List (Option SepCert)) := [
  [none, some ⟨[(1, ⟨1, 0, (-2700000)⟩)], [(1, ⟨(-1), 0, (-2700000)⟩)]⟩, some ⟨[(1, ⟨1, 0, (-2700000)⟩)], [(1, ⟨(-1), 0, (-1000)⟩)]⟩, none],
  [some ⟨[(1, ⟨(-1), 0, (-2700000)⟩)], [(1, ⟨1, 0, (-2700000)⟩)]⟩, none, none, some ⟨[(1, ⟨(-1), 0, (-2700000)⟩)], [(1, ⟨1, 0, (-1000)⟩)]⟩],
  [some ⟨[(1, ⟨(-1), 0, (-1000)⟩)], [(1, ⟨1, 0, (-2700000)⟩)]⟩, none, none, some ⟨[(1, ⟨(-1), 0, (-1000)⟩)], [(1, ⟨1, 0, (-1000)⟩)]⟩],
  [none, some ⟨[(1, ⟨1, 0, (-1000)⟩)], [(1, ⟨(-1), 0, (-2700000)⟩)]⟩, some ⟨[(1, ⟨1, 0, (-1000)⟩)], [(1, ⟨(-1), 0, (-1000)⟩)]⟩, none]
]

def certs (i j : Nat) : Option SepCert := (certTable.getD i []).getD j none

/-- A verified open: J1.1 and J2.1 are on the net SIG and no chain of conductors joins them. -/
theorem open_0 : checkOpen nodes lab certs ⟨0, 0⟩ ⟨1, 0⟩ = true := by decide +kernel
theorem open_0_real : (0 : Nat) = 0 ∧ ¬ Conn nodes 0 1 := open_sound open_0
#print axioms open_0_real

end GerberIso.Export.CaseDrillCut
