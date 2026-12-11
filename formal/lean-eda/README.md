# lean-eda: proved layout invariants

Lean 4 (core only, no Mathlib) definitions and proofs of schematic, PCB and engineering-bound checks, and the same checks in
Rust in `native/host/src/kicad/formal/`. Everything is exact integer arithmetic on the nanometre lattice; there is no float in a
checker.

| Lean module | What is proved | Rust |
|---|---|---|
| `Eda/Interval.lean` | interval arithmetic encloses (`eval_mem_interval`), checked integer square root | `interval.rs` |
| `Eda/Geom.lean` | track copper as an exact capsule; `capsuleClearsRect_sound` | `geom.rs` |
| `Eda/Polygon.lean` | even-odd fills; the discrete Jordan box lemma `insideEO_const_on_box`; seams cancel (`par_cancel`) | `polygon.rs` |
| `Eda/Graph.lean` | components (`components_spec`), shortest paths (`sssp_spec`), weak max-flow/min-cut duality (`flow_le_cut`) | `graph.rs` |
| `Eda/Pcb.lean` | HV moat, return path, stitching vias, hot loops, 3D keep-outs | `pcb.rs` |
| `Eda/Creepage.lean` | no surface path round a slot is shorter than the bound, on one face (`checkCreepage_sound`) or over both through the thickness (`checkCreepage3_sound`) | `creepage.rs` |
| `Eda/Power.lean` | PDN capacity by flow certificate, refutation by cut (`pdnCut_refutes`); decoupling on the supply path | `power.rs` |
| `Eda/Signal.lean` | impedance window over etch tolerance, skew budget, by intervals | `signal.rs` |
| `Eda/Engineering.lean` | tolerance stack-ups (sound and complete), divider into an ADC, junction temperature | `engineering.rs` |
| `Eda/Schematic.lean` | a redraw has the same netlist (`checkRefine_sound`); drawing invariants (`checkSchGeom_sound`) | `schematic.rs` |
| `Eda/IR.lean`, `Main.lean` | the text IR and `lake exe edacheck <file.ir>` | `ir.rs` |

`./verify.sh` builds the proofs, audits the axioms of every declaration, and runs the Rust tests, which compare Rust and Lean
byte for byte on `golden/` (recorded), on generated adversarial cases, and on real boards read by `extract.rs`. The real boards
are not in the repository; `FORMAL_ESD_REPO`, `FORMAL_RECEIVER` and `FORMAL_MINER` say where they are (see `verify.sh`).

## What is and is not proved

Proved: each checker, as a function of the IR, implies its stated property (`check*_sound`), for all inputs. The Rust is a
line-by-line transposition, tied to Lean by the differential tests, not by proof.

Not proved, and stated so:
- reading a `.kicad_pcb` into the IR (`extract.rs`): pads are their bounding rectangles, arcs two chords, a component is its
  courtyard box 1 mm high unless a rule says, a plane carries `PLANE_MA` between any two of its connections;
- the capsule-against-rectangle test is safe, not exact: it may report copper within a few nanometres of a corner that is clear;
- creepage is round one rectangular slot; walls (slot or board edge) are crossed straight down, each costing the thickness;
- impedance comes from the fabricator's width table, not from a field solver.

A board's rules are a text file beside it, `<board>.kicad_formal` (format in `extract.rs`); with one, the findings appear after
each DRC as the source `formal`.
