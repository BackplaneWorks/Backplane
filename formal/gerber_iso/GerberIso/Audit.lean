/-
  GerberIso.Audit — the axioms every headline theorem rests on, printed by `lake build`.
  Expected: a subset of `propext`, `Quot.sound`, `Classical.choice` (Lean's three standard axioms).
  `sorryAx` (a hole) or `Lean.ofReduceBool` / `Lean.trustCompiler` (`native_decide`) must not appear:
  `scripts/check.sh` fails the build if they do.
-/
import GerberIso.Sliver

namespace GerberIso

-- geometry
#print axioms cap_support
#print axioms encl_sound
#print axioms disc_touch_dist
-- certificates
#print axioms checkWit_sound
#print axioms farkas_sound
#print axioms checkSep_sound
#print axioms checkEmpty_sound
-- 1. exact polarity semantics
#print axioms occ_iff
#print axioms lpc_trap
#print axioms negative_layer
#print axioms cut_exact
#print axioms resid_exact
#print axioms atoms_exact
#print axioms cut_over_sound
#print axioms inner_sub
#print axioms cut_under_complete
-- 2. exact connectivity and PTH stitching
#print axioms Reach.equivalence
#print axioms tree_sound
#print axioms closed_sound
#print axioms extract_exact
#print axioms layerNode_copper
#print axioms copper_layerNode
-- 3. netlist isomorphism and diff soundness
#print axioms iso_bijection
#print axioms iso_inverse
#print axioms verify_sound
#print axioms short_sound
#print axioms isolation_sound
#print axioms bypass_sound
#print axioms open_sound
#print axioms diff_sound
#print axioms edgeWit_point
-- 4. slivers, sub-micron shorts, negative-polarity traps
#print axioms one_nm_gap
#print axioms disc_apart
#print axioms sliver_short_unseen
#print axioms hairline_cut_unseen

end GerberIso
