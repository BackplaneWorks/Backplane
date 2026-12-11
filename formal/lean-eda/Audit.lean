import Eda
import Lean
/-!
# Axiom audit

`lake env lean Audit.lean` (also run by `./verify.sh`).

1. Walks **every** declaration in the `Eda` namespace and fails with an error if any of them
   depends on an axiom other than Lean's three standard ones (`propext`, `Classical.choice`,
   `Quot.sound`). In particular `sorryAx` and `Lean.ofReduceBool` (`native_decide`) are rejected.
2. Prints the axioms of each headline soundness theorem explicitly.
-/
open Lean Elab Command

def allowedAxioms : List Name := [``propext, ``Classical.choice, ``Quot.sound]

elab "#audit_eda" : command => do
  let env ← getEnv
  let mut nThm : Nat := 0
  let mut nDef : Nat := 0
  let mut bad : Array (Name × Name) := #[]
  for (name, info) in env.constants.toList do
    if name.getRoot == `Eda && !name.isInternal then
      match info with
      | .thmInfo _ => nThm := nThm + 1
      | _ => nDef := nDef + 1
      let axs ← collectAxioms name
      for a in axs do
        unless allowedAxioms.contains a do bad := bad.push (name, a)
  if bad.isEmpty then
    logInfo m!"AUDIT OK: {nThm} theorems and {nDef} other declarations in namespace Eda; axioms used ⊆ [propext, Classical.choice, Quot.sound]; no sorryAx, no Lean.ofReduceBool, no custom axioms"
  else
    throwError m!"AUDIT FAILED: {bad}"

#audit_eda

-- interval arithmetic
#print axioms Eda.eval_mem_interval
#print axioms Eda.I.mem_mul
#print axioms Eda.I.mem_div
#print axioms Eda.checkExprWithin_sound
#print axioms Eda.isqrt_spec
-- geometry
#print axioms Eda.capsule_bbox
#print axioms Eda.capsuleClearsRect_sound
#print axioms Eda.insideEO_const_on_box
#print axioms Eda.polyClearsRect_sound
#print axioms Eda.polyCoversRect_sound
-- graphs
#print axioms Eda.components_spec
#print axioms Eda.sssp_spec
#print axioms Eda.flow_le_cut
-- PCB invariants
#print axioms Eda.checkMoat_sound
#print axioms Eda.padInMoat_witness
#print axioms Eda.checkCreepage_sound
#print axioms Eda.checkCreepage3_sound
#print axioms Eda.checkReturn_sound
#print axioms Eda.checkStitch_iff
#print axioms Eda.checkLoop_sound
#print axioms Eda.area2_translate
#print axioms Eda.checkPdn_sound
#print axioms Eda.pdnCut_refutes
#print axioms Eda.checkDecap_sound
#print axioms Eda.decap_too_far
#print axioms Eda.checkKeepout3D_sound
#print axioms Eda.boxesClear_complete
#print axioms Eda.checkImpedance_sound
#print axioms Eda.checkSkew_sound
-- engineering bounds
#print axioms Eda.checkStackup_sound
#print axioms Eda.checkStackup_complete
#print axioms Eda.checkDivider_sound
#print axioms Eda.checkDivider_complete
#print axioms Eda.checkThermal_sound
-- schematic
#print axioms Eda.checkRefine_sound
#print axioms Eda.checkSchGeom_sound
