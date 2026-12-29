# Certified Gerber-to-netlist isomorphism: kernel, engine, benchmark

Integrated into Backplane's KiCad Gerber verification flow (`gerber/mod.rs` Gerbers-vs-board comparison, `review/` automated design review `outputs` source, and the `gerber_verify` MCP tool).

The question checked: **does the copper a fab output set draws, with its plated holes, connect the pins exactly as the schematic's
netlist does?** That is translation validation of the last step before a board is made: whatever the layout tool, the plotter and
the export settings did, the files that go to the fab are checked against the circuit that was meant.

Three layers:

| layer | where | what |
|---|---|---|
| 1. Lean 4 kernel | `formal/gerber_iso/` | The model uses exact integer nanometres. The audit covers 35 headline theorems, with 0 `sorry`, 0 `admit`, 0 `native_decide` and only Lean's three standard axioms. |
| 2. Rust engine | `native/host/src/kicad/gerber/iso_verify.rs` | the kernel's checkers written again name for name in `i64`/`i128`, a front end from `rs274x.rs`/`excellon.rs`, an untrusted search, verdicts, Lean witness export |
| 3. Benchmark | [Recorded results](#layer-3-head-to-head) | Comparison with `gerber/compare.rs` and KiCad's DRC on 12 synthetic cases, 5 real boards, and 12 faults put into copies of real exports. The original `iso_bench.rs` runner is absent from this tree. |

## Results in short

The first three rows summarize the historical benchmark in Layer 3. The proof row reflects the current Lean audit.

| | exact check (`iso_verify`) | raster comparison (`compare.rs`, 25 µm) | KiCad DRC (what `checks.rs` reads) |
|---|---|---|---|
| 12 synthetic cases (3 good, 9 with one fault each) | **12 of 12** right, every fault with nm witness coordinates | 4 of 12 right: the 3 good ones and the control (an ordinary 0.25 mm track); the 8 adversarial faults are not seen | not applicable (no board file: the fault is in the fab output) |
| 5 real boards, exported read-only | 3 Certified, 2 Failed (unfinished boards: 62 and 8 open nets, 1 short) | "the same" on all 5 (true: each export matches its board) | the same 3 clean; the same 62 and 8 nets with unconnected items; the same short, same two nets, same place |
| 12 faults put into copies of the 3 certified exports | **12 of 12** found, each with its witness | 0 of 12 | not applicable to 9 (made after export); the 3 pin exchanges are in its scope (schematic parity) but were not run |
| proof | Lean 4 checks 35 audited theorems and 14 witness files using only `propext`, `Quot.sound`, `Classical.choice` | none | none |

Read the middle column for what it is: `compare.rs` answers "is this set the picture of this board", and on that question it was
right every time here. It was never built to check a netlist, does not model plating, does not draw clear strokes, and cannot
see anything narrower than a few 25 µm cells. The benchmark measures that gap; it does not show a bug in `compare.rs`.

Two things found on the way, both in this experiment's own code and both fixed before these numbers:

- A clear polygon over a **track** made the verdict Inconclusive (the kernel could only cut polygons). The kernel now has a third
  primitive, a stroke clipped by half-planes (`Prim.clip`), and `atoms_exact` holds for every layer whose clears are polygons, with
  no condition on the dark objects.
- The first net-tie rule (a short whose chain passes a bridged jumper is a tie) could have accepted a real short that happened to
  run through a jumper. The rule is now local: only the nets of a part's own pads joined by that part's own pin-less copper
  (test `a_tie_joins_only_its_own_pads`).

## Layer 1: the Lean kernel (`formal/gerber_iso/`)

Lean 4.36.0, Lake 5.0.0, core only (no Mathlib). `scripts/check.sh` builds from clean and fails on any hole, any trusted escape
(`sorry`, `admit`, `native_decide`, `axiom`, `unsafe`, `implemented_by`, `extern`), or any axiom other than `propext`, `Quot.sound`,
`Classical.choice` under a headline theorem. `GerberIso/Audit.lean` prints the axioms of all 35.

```
check: lake build green; 35 theorems audited, axioms used: Classical.choice Quot.sound propext ; warnings: 0
  witness witnesses/Case0.lean: 3 theorems checked by the kernel
  witness witnesses/Case1a.lean: 2 theorems checked by the kernel
  witness witnesses/Case1b.lean: 2 theorems checked by the kernel
  witness witnesses/Case2a.lean: 3 theorems checked by the kernel
  witness witnesses/Case2b.lean: 3 theorems checked by the kernel
  witness witnesses/Case3a.lean: 1 theorems checked by the kernel
  witness witnesses/Case3b.lean: 3 theorems checked by the kernel
  witness witnesses/Case3c.lean: 3 theorems checked by the kernel
  witness witnesses/Case4.lean: 1 theorems checked by the kernel
  witness witnesses/Case5a.lean: 6 theorems checked by the kernel
  witness witnesses/Case5b.lean: 3 theorems checked by the kernel
  witness witnesses/CaseDrillCut.lean: 1 theorems checked by the kernel
  witness witnesses/CaseKelvin.lean: 3 theorems checked by the kernel
  witness witnesses/CaseKelvinBypass.lean: 3 theorems checked by the kernel
check: 14 witness files checked
```

### The model

Everything is on the nanometre lattice ℤ²; there is no float anywhere in the kernel.

- `Pt` is a pair of `Int` (nm). `HP` is a closed half-plane `a·x + b·y ≤ c` with integer `a b c`.
- A copper primitive `Prim` is one of three convex shapes:
  - `cap a b d`: every point within `d/2` of the segment `a b`. It is a draw with a round aperture, a round flash (`a = b`), a
    drill's barrel, a slot. Membership is the exact integer test `4·dist² ≤ d²` (`capCov`), with the foot of the perpendicular
    handled by cross-multiplying, never dividing.
  - `poly hs`: a convex polygon as a list of half-planes. It is a rectangular or polygonal flash, and a piece of a region.
  - `clip a b d hs`: the stroke `cap a b d` inside the half-planes `hs`. It is what is left of a track or a round pad where a
    clear polygon is drawn over it.
- An image is a list of `Obj` (dark or clear, each a union of primitives) in file order. `occ objs p` folds the paint over the list:
  the copper-occupancy predicate of a layer.
- A conductor is a `Node`: `cu layer prim` (copper of one layer) or `barrel lo hi prim` (a plated hole spanning layers `lo..hi`).
  A non-plated hole is no node: it joins nothing. Two nodes are `Joined` when their layers allow it (`compat`: same layer, or a
  barrel through that layer, or two barrels sharing a layer) and a lattice point lies in both. `Conn` is the equivalence closure.
- The schematic side is a list of `Pad` (a node and the number of the schematic net of its pin).

### What is proved

**1. Exact polarity semantics (LPD/LPC)** — `Polarity.lean`

| theorem | statement |
|---|---|
| `occ_iff` | `occ objs p = true ↔ LastDark objs p`: a point is copper exactly when the last object that covers it is dark |
| `lpc_trap` | a clear object covering `p` with nothing after it covering `p` makes `p` not copper, whatever dark copper is under it |
| `negative_layer` | a negative layer (`%TF.FilePolarity,Negative`) is the frame with every polarity flipped: `occ (frame :: objs.map flip) p = !occ objs p` inside the frame |
| `cut_exact` | the pieces of `cutPoly k q c` cover exactly the lattice points of polygon `q` not in the clear polygon `c` (the pieces overlap by `k` lattice steps along each seam, so a point-witness of their contact exists) |
| `resid_exact`, `residPrim_exact`, `atoms_exact` | for a layer whose clears are polygons (`PolyClears`; no condition on the dark objects): `occ objs p = true ↔ ∃ a ∈ atoms k objs, a.covers p` — the layer's copper is exactly the union of its atoms (convex, positive, no polarity left). A polygon is cut into polygons, a stroke into clipped strokes |
| `cut_over_sound`, `inner_sub`, `cut_under_complete` | for a clear **stroke** (not a polygon): cutting out a polygon that encloses it leaves only copper (MUST); cutting out a polygon inscribed in it leaves all the copper (MAY). The truth is bracketed |

For a round hole of diameter `d`, `discInner_sub` in `Geom.lean` proves that a centred rectangle with nonnegative
half-width `s` and half-height `t` lies inside the disc whenever `4(s² + t²) ≤ d²`. One extent can be zero, so the
rectangle can span a full diameter. This lets `inner_sub` cover cuts near the edge of the hole where an inscribed
square would leave a possible path across the track.

**2. Exact connectivity and PTH stitching** — `Geom.lean`, `Cert.lean`, `Conn.lean`

| theorem | statement |
|---|---|
| `Reach.equivalence` | `Conn` is an equivalence relation: its classes are the extracted nets |
| `checkWit_sound` | a witness point checked in both primitives proves they touch |
| `cap_support` | if `capInHalf a b d h` then every point of the stroke satisfies `h` (the one nonlinear proof: a round stroke inside a half-plane, by Cauchy–Schwarz over the integers) |
| `farkas_sound`, `checkSep_sound` | a separation certificate (non-negative multipliers on half-planes that enclose each primitive, summing to `0·x + 0·y ≤ negative`) proves no lattice point is in both |
| `tree_sound` | a checked spanning forest (every node's parent edge has a witness point, depth decreases) proves: same label ⇒ connected |
| `closed_sound` | a checked closure (every pair of nodes with different labels is layer-incompatible or has a separation certificate) proves: connected ⇒ same label |
| `extract_exact` | both checks pass ⇒ `lab i = lab j ↔ Conn nodes i j`: the labelling **is** the connectivity, barrels included |
| `layerNode_copper`, `copper_layerNode` | a point of a layer's node is copper of that layer, and every copper point is in a node |

**3. Netlist isomorphism and diff soundness** — `Iso.lean`

| theorem | statement |
|---|---|
| `verify_sound` | `verifyGerberNetlistIso X pads = true` ⇒ for all pads `p q`: `Conn p.node q.node ↔ p.net = q.net`, and `netOfLab`/`labOfNet` are mutually inverse maps between copper nets and schematic nets that carry every pad to its own net |
| `iso_bijection`, `iso_inverse` | the bijection, stated on its own |
| `short_sound` | `checkShort nodes p q hops = true` ⇒ `p.net ≠ q.net ∧ Conn p.node q.node`; every hop carries the nm point shared by the two conductors it joins (`edgeWit_point`) |
| `open_sound` | `checkOpen nodes lab certs p q = true` ⇒ `p.net = q.net ∧ ¬ Conn p.node q.node` |
| `verify_false_cex`, `diff_sound` | when the certificates check and the answer is "not isomorphic", there is a pair of pads that is a real short or a real open: the check never fails for a reason that is not on the board |

**4. Slivers, sub-micron shorts, negative-polarity traps** — `Sliver.lean`

| theorem | statement |
|---|---|
| `one_nm_gap` | two rectangles 1 nm apart do not touch; `disc_apart`: discs whose centres are farther than the radii's sum, as integers, do not touch. There is no tolerance to tune |
| `sliver_short_unseen` | for **every** grid pitch `cell` and origin, and every sliver thickness `t ≤ cell − 2`: there is a placement where the sliver joins two conductors (`Conn`, with both witness points) that are otherwise apart, and no sample point of the grid falls in the sliver (`¬ RasterSees`) |
| `hairline_cut_unseen` | for every grid and every clear strip of width `t ≤ cell − 2`: the plane is cut in two (no atom of one side touches an atom of the other) and every grid sample reads exactly as the uncut plane |

The last two are the formal content of "a raster check has a blind spot the size of its cell": not that `compare.rs` in particular is
wrong, but that any point-sampling comparison at a fixed pitch must miss some such defect, while the lattice check cannot.

### What is not proved (the trusted base)

- **Lean's kernel**, and the statements above meaning what they say.
- **The Rust kernel functions equal their Lean definitions.** They are short, written side by side with the Lean names, and tested
  against brute force (below), but the equality is by reading, not by proof. Mitigation: the engine exports an extraction as a
  Lean file and Lean's own kernel re-runs the checks (`witnesses/`, below), which takes the Rust checkers out of the trusted
  base for that set.
- **The front end**: `rs274x.rs` and `excellon.rs` (existing parsers, floats in mm), the conversion to nm, the decomposition of a
  region into convex pieces, the reading of X2 attributes. Tested, not proved.
- **The bridge from lattice to plane**: the kernel speaks of lattice points. Two shapes that meet in the plane but share no
  lattice point (a contact thinner than 1 nm) are "apart" on the lattice only if a separation certificate exists, which is a
  statement about the plane; otherwise the pair is *marginal* and reported as undecided. So a Certified verdict is not fooled by
  the lattice in either direction, but that argument is in this paragraph, not in Lean.

## Layer 2: the Rust engine (`native/host/src/kicad/gerber/iso_verify.rs`)

`gerber/mod.rs` exposes `iso_verify` and publishes the `Short.bypass` flag as `shorts[].bypasses_tie` in the JSON report.

### One to one with Lean

| Lean | Rust | |
|---|---|---|
| `Pt`, `HP`, `HP.test/neg/relax/seam` | `Pt`, `HP`, `HP::test/neg/relax/seam` | `i64` coordinates, `i128` offsets |
| `Prim.cap`, `Prim.poly`, `Prim.clip`, `capCov`, `polyCov`, `Prim.covers` | `Prim::Cap`, `Prim::Poly`, `Prim::Clip`, `cap_cov`, `poly_cov`, `Prim::covers` | |
| `capInHalf`, `Prim.encl` | `cap_in_half`, `Prim::encl` | checked arithmetic: overflow ⇒ `false` |
| `capInner`/`capInnerOK`, `discInner`/`discInnerOK`, `Prim.inner` | `cap_inner(_ok)`, `disc_inner(_ok)`, `Prim::inner` | |
| `checkWit`, `farkas`, `SepCert`, `checkSep`, `checkEmpty` | `check_wit`, `farkas`, `SepCert`, `check_sep`, `check_empty` | |
| `cutPoly`, `Obj`, `occ`, `atoms` | `cut_poly`, `Obj`, `occ`, `layer_atoms` | `layer_atoms` also drops a piece certified empty, skips a clear certified apart, and keeps a stroke no clear reaches as `Cap` (Lean: `clip` with no half-planes) |
| `Node`, `compat`, `edgeWit`, `Forest`, `treeOK`, `sepOK`, `closedOK` | `Node`, `compat`, `edge_wit`, `Forest`, `tree_ok`, `sep_ok`, `closed_ok` | |
| `Pad`, `verifyIso`, `verifyGerberNetlistIso` | `Pad`, `verify_iso`, `verify_gerber_netlist_iso` | |
| `checkPath`, `checkShort`, `checkOpen` | `check_path`, `check_short`, `check_open` | |

Lean's integers do not overflow. The engine holds every coordinate to |c| ≤ 2²⁹ nm (536 mm; a set beyond that is refused with a
note) so membership never overflows `i128`, and a certificate whose arithmetic would overflow is refused, which is the safe side.

### How a set is checked

1. **Read** (`board_from_files`, `board_from_dir`): copper layers by `TF.FileFunction` (else by name), drill files with their
   plating and layer span (`TF.FileFunction,Plated,1,4,PTH`; blind and buried spans are kept). mm → nm by rounding `v·10⁶`, which is
   exact for KiCad's 4.6 and 4.5 formats; a coordinate that does not land on the lattice (an arc's chord points) is counted and
   reported (`off the nm lattice: N coordinates`).
2. **Regions** (`region_pieces`): a convex outline is its own half-planes; any other outline (not convex, cut in to make holes) is
   cut into trapezoids between the rows of its corners, each side an integer half-plane on one of the outline's own edges (normal
   made primitive, offset floored: the same lattice points).
3. **Polarity** (`layer_atoms`): each dark piece less every clear drawn after it. Polygon clears are cut exactly (`cut_poly`):
   a polygon into polygons, a stroke into clipped strokes. A clear stroke is bracketed: the engine keeps MUST atoms (an enclosing polygon cut out) and MAY atoms (an inscribed polygon cut
   out). A negative layer is a frame with the polarities flipped.
4. **Search** (untrusted): candidate pairs by a sweep over boxes; for each pair a witness point (guessed with floats, then checked
   by `check_wit`) or a separation certificate (guessed, then checked by `check_sep`), else *marginal*. A union-find over the
   witnessed pairs gives labels and a spanning forest.
5. **Verdict** (`verify_gerber_netlist_iso`):
   - **Certified** requires an exact extraction, at least one compared pad, every expected pin present, passing `tree_ok`
     and `verify_iso` checks and no independent connection around an inferred net tie. A marginal pair inside a single
     copper class can still matter when the bridge is lifted. An unresolved possible bypass makes the result inconclusive.
   - **Failed**: at least one short (a chain of conductors with a witness point per link, re-checked by `check_short`), open (two
     pads of one net in different classes of the MAY graph), or schematic pin with no pad in the copper.
   - **Inconclusive** covers detected incomplete inputs and unresolved contacts or cuts when no fault can be established.
6. **Audit** (`Extraction::audit`) runs by default for exact extractions up to 1500 conductors. Request `--audit` for
   larger or bounded extractions. The audit checks the forest of definite joins and verifies separation between classes
   with a quadratic closure check. For bounded geometry it checks closure on the MAY graph. An audit can pass even
   when the verdict is Inconclusive.

Pads are the objects carrying `TO.P,<ref>,<pin>`. The netlist is KiCad's s-expression export (`kicad-cli sch export netlist`),
or lines `NET: R1.1 C2.2`, or `Netlist::from_attrs` (the nets the Gerbers themselves claim: checks the copper against the
board's own belief, when no schematic is at hand).

**Net ties** (`tie_groups`). First group connected pinless copper belonging to one component (`TO.C`). Treat each group that
joins its own pads on different nets as an intentional bridge. Pads are terminals in this step. A separate strip that only
touches one pad remains in the circuit. Check continuity with the tied nets joined, then lift the bridges and check isolation
between the original nets. An alternate path yields a checked chain, a crossing location and `bypasses_tie: true` in the
short report. The full audit also checks separation for classes split by lifting the bridges.

For a Kelvin example, run `python3 formal/gerber_iso/scripts/kelvin.py formal/gerber_iso/harness/target/debug/gerber-iso`
from the repository root after building the harness. With KiCad 10.0.9, both test boards had zero DRC violations and
zero unconnected items. A 0.5 mm extension of the sense spur reaches the FORCE trace at (49.5, 53) mm on the board.
Only that board fails the copper check. The script compares the plots with a separate pin list and repeats using X2 alone.
Use `--keep NEW_DIRECTORY` to inspect the boards, local footprints, plots and DRC reports.

**Drilling.** In a mixed Excellon file, each tool's `TA.AperFunction` determines plating for round hits, `G85` slots
and straight routed slots, even when two tools have the same diameter. A `MixedPlating` file has no default plating.
For single-plating files the parser can use `TF.FileFunction` or a final `PTH` or `NPTH` filename token.
The declared layer span includes both endpoints in either order. Without a span the engine uses the full range of
supplied copper layers. The hole viewer shows each tool's plating. The export freshness check compares plating and
layer spans when both exports declare them.

After the last Gerber draw, the engine cuts non-plated holes and slots from the copper on the affected layers.
If two intact pads on one net are disconnected even in MAY, the cut proves an open. When the engine identifies the tool that split
a copper object, `opens[].non_plated_tool` gives its file and line and `at_board_mm` locates the finding on the board.
For bounded geometry, `gap_nm` is null because the bounds do not measure the physical gap.

Detected incomplete input yields Inconclusive without open or short claims. Examples include unknown or conflicting
plating, an undefined tool, an invalid layer span, an unfinished header, incremental or curved drill routes, a read
error or skipped out-of-range geometry. Check that the set includes all drill files. The directory reader recognises
`.drl`, `.xln`, `.exc` and `.drd` and cannot detect an omitted file.

### Lean witness export

`lean_export` writes an extraction (nodes, forest, certificate table, pads) and its verdict as a Lean file whose theorems are
closed by `decide +kernel`: Lean's kernel evaluates `treeOK`, `closedOK`, `verifyGerberNetlistIso`, `checkShort`, `checkOpen` on
the actual data, and the `_real` corollaries apply `verify_sound` / `short_sound` / `open_sound` to it. No `native_decide`.
Limited to 256 conductors (the closure is quadratic in Lean's kernel: 7 to 8 s for the 71-conductor four-layer case).
`formal/gerber_iso/witnesses/Case*.lean` cover 11 benchmark cases, the two synthetic Kelvin cases and `CaseDrillCut`.
`scripts/check.sh` re-checks every one with `lake env lean` and audits their axioms. `Case4` and `CaseDrillCut` each
prove one open on the supplied MAY graph using `open_sound`. The parser, tool selection and construction of that
graph from the files remain outside these proofs.

For ties, `isolation_sound` proves that any path avoiding the supplied bridges stays on one original net.
`bypass_sound` proves that the reported short uses no such bridge. These claims take the bridge mask and the
original pin assignments as inputs. Inferring intent from the X2 attributes remains outside the proof.

### Tests in `iso_verify.rs`

The four rows marked historical record the original benchmark. Those test functions are absent from this checkout.

| test | what it holds |
|---|---|
| `stroke_membership_is_the_distance_to_the_segment` (historical) | `cap_cov` against the definition in exact rationals, 4000 random cases |
| `certificates_are_sound_by_brute_force` | 6000 random pairs of primitives (strokes, discs, boxes, triangles, clipped strokes): every witness is in both, no separation certificate exists for a pair with a common lattice point (enumerated), `cap_in_half` and `Prim::inner` hold for every lattice point; last run 1952 touch, 3835 apart, 213 undecided (shapes a few nm across, many with no lattice point at all), 0 common points missed |
| `atoms_are_the_copper` | 400 random layers of dark and clear polygons, strokes and clipped strokes: when every clear is a polygon the atoms are exact and cover exactly `occ`; under clear strokes MUST ⊆ copper ⊆ MAY, on every lattice point of a window |
| `region_pieces_are_the_region` (historical) | convex, L-shaped, cut-in with one and two holes, slanted, clockwise, and random star-shaped outlines: the pieces cover exactly the even-odd interior and boundary |
| `nm_is_exact_for_file_coordinates` (historical) | file integers survive the parser's mm; both netlist formats |
| `synthetic_cases` (historical) | the 12 cases below come out as expected with the full audit, each case's golden set certifies, and every open of an exact extraction passes the kernel's `check_open` |
| `a_tie_joins_only_its_own_pads` | a bridged jumper ties its two nets; a short from one of them to a third net is still reported; an open jumper ties nothing |
| `a_second_connection_outside_the_net_tie_is_a_short` | a bypass survives one or two legitimate ties, and the audit detects omitted candidate edges |
| `a_spur_on_a_kelvin_pad_is_not_part_of_the_bridge` | the sense spur counts even when it belongs to the same footprint as the intended bridge |
| `a_non_plated_tool_can_sever_a_track` | a complete cut proves an open at the limiting offset, a partial cut can remain inconclusive and a tool on other layers leaves the track intact |
| `mixed_drills_follow_the_tool_even_for_equal_diameters` | plating follows the selected tool and unknown plating prevents certification |
| `unsupported_or_incomplete_drilling_cannot_certify_the_uncut_track` | incomplete headers, malformed coordinates, incremental moves and curved routes prevent certification |
| `a_drill_over_a_barrel_cannot_prove_a_short_or_an_open` | an uncertain barrel connection leaves both possibilities open |
| `skipped_copper_cannot_certify_the_remaining_image` | a partial image cannot establish connectivity |
| `lifting_a_bridge_preserves_plated_paths_but_never_invents_a_contact` | plated barrels carry the path, unplated holes do not, and an uncertain contact prevents certification |
| `no_certificate_without_any_compared_pads` | missing pins fail and an empty comparison remains inconclusive |
| `lean_witnesses` | writes `witnesses/Case*.lean` (when `GERBER_ISO_LEAN` is set) |

`formal/gerber_iso/harness/` is a standalone crate that includes the three source files by path, so the engine builds and tests in
seconds without the hub: `gerber-iso <set folder> [netlist] [--audit] [--probe X Y] [--list] [--lean out.lean Name]`.

### Drill and slot checks

The standalone run passed 20 tests. A focused hub run passed 85, including checks for tool plating in the hole
viewer and drill findings in board coordinates. With KiCad 10.0.9, all 80 audited checks in `drilling.py --slots`
matched the expected verdicts using combined and separate drill files, each with X2 attributes or a separate pin list.

- The 16 round-hole checks used a 1 mm drill and a 0.2 mm track. Offsets of 0 and 0.399 mm from the centreline
  produced one open each. A 0.55 mm graze was Inconclusive and a 2 mm offset was Certified. KiCad reported
  `hole_clearance` for both cuts and the graze.
- The 64 slot checks each found one open from a 0.4 × 2.4 mm slot. They covered millimetres and inches, four coordinate
  formats and both `G85` and straight routed slots.

A separate sweep of 744 horizontal and vertical track cases matched all expected verdicts. The 192 clear cases
were Certified, 240 complete cuts Failed and 312 partial or tangent cases were Inconclusive. For the 1 mm drill
on a 0.2 mm track, a 400,000 nm offset still cuts the full width. At 400,001 nm the result was Inconclusive.

## Layer 3: head to head

**Historical benchmark.** The tables and timings in this section come from the original run before non-plated
drill subtraction. They were not rerun for this change. The comparison used two other checks.

- `gerber/compare.rs`: the Gerber viewer's "compare with board". Both sides are rastered at 25 µm (`CELL`), a difference must
  survive an erosion of 2 cells (`SLACK`) and be at least 0.3 mm in one dimension (`MIN`), and the result is a list of places where
  the set and the board differ. Board items are `f32` mm. Clear strokes are not drawn (`gerber_items`: "a clearing draw: rare in
  fab output, not drawn"), and plated and non-plated holes are compared on one layer.
- `checks.rs` (in `crates/bp-kicad-core`): reads the JSON of KiCad's own ERC and DRC (`kicad-cli pcb drc`). It has no geometry of
  its own, and it looks at the board file, not at the fab output.

Neither answers the question above, and that is the gap this experiment measures: `compare.rs` asks "is the set the same
picture as the board, to within a few cells", DRC asks "is the board consistent with the schematic, by KiCad's own
connectivity". A set can pass both and not be the circuit.

### Synthetic cases

Written to the nanometre by `iso_verify::synth` (a small 2- or 4-layer board: R1, C1, U1, U2 at 0.5 mm pitch, J1 through-hole;
VCC, GND, SIG1, SIG2; a ground pour drawn as a cut-in region; vias; in 4 layers a ground and a VCC plane). The raster compare is
given the set under test as the Gerbers and the same design without the fault as the board, which is the most it could be given.

| # | case | truth | exact check (`iso_verify`) | its witness | ms | raster compare (`compare.rs`) | ms |
|---|---|---|---|---|---:|---|---:|
| 1a | clean, 2 layers | good | **Certified** |  | 1.1 | the same (0 differences) ✓ | 27.1 |
| 1b | clean, 4 layers | good | **Certified** |  | 2.7 | the same (0 differences) ✓ | 28.5 |
| 0 | control: an ordinary 0.25 mm track from pad R1.2 [SIG1] to a VCC track | wrong | **Failed**, 1 short | short R1.1 [VCC] – R1.2 [SIG1], joined at (102000000, 100500000) nm on synth-F_Cu.gbr | 1.0 | 1 difference (F.Cu 1) ✓ | 27.0 |
| 2a | 100 nm sliver (a draw) from pad R1.2 [SIG1] to a VCC track | wrong | **Failed**, 1 short | short R1.1 [VCC] – R1.2 [SIG1], joined at (102000000, 100500000) nm on synth-F_Cu.gbr | 0.9 | the same (0 differences) ✗ **missed** | 27.4 |
| 2b | 100 nm sliver (a region) from pad R1.2 [SIG1] to a VCC track | wrong | **Failed**, 1 short | short R1.1 [VCC] – R1.2 [SIG1], joined at (102000050, 100550000) nm on synth-F_Cu.gbr | 0.9 | the same (0 differences) ✗ **missed** | 26.7 |
| 3a | LPC draw 0.2 mm wide cuts the ground pour in two | wrong | **Failed**, 1 open | open GND: U1.2 | C1.2, 200000 nm apart by (104750000, 103000000) nm | 5.5 | the same (0 differences) ✗ **missed** | 28.4 |
| 3b | LPC region 20 µm wide cuts the ground pour in two | wrong | **Failed**, 1 open | open GND: U1.2 | C1.2, 20002 nm apart by (104750000, 94735676) nm | 1.8 | the same (0 differences) ✗ **missed** | 31.9 |
| 3c | LPC region 20 µm wide cuts the SIG2 track on the top layer | wrong | **Failed**, 1 open | open SIG2: U1.3 | J1.1, 20002 nm apart by (112000000, 97875000) nm | 1.6 | the same (0 differences) ✗ **missed** | 27.0 |
| 4 | via V1's hole is in the non-plated drill file (4 layers) | wrong | **Failed**, 1 open | open GND: U1.2 | C1.2, 1811068 nm apart by (104000000, 97000000) nm | 1.9 | the same (0 differences) ✗ **missed** | 37.9 |
| 5a | U1 pins 1 and 3 swapped in the schematic, board not updated (Gerbers = board) | wrong | **Failed**, 2 shorts, 2 opens | short R1.2 [SIG1] – U1.1 [SIG2], joined at (102000000, 100000000) nm on synth-F_Cu.gbr | 1.2 | the same (0 differences) ✗ **missed** | 26.9 |
| 5b | copper speck 240 x 50 µm bridging U2.1 [SIG1] and U2.2 [GND] | wrong | **Failed**, 1 short | short R1.2 [SIG1] – U1.2 [GND], joined at (104360000, 99000000) nm on synth-F_Cu.gbr | 1.0 | the same (0 differences) ✗ **missed** | 27.0 |
| 6 | dense: 4 layers, 441 stitching vias, pours on every layer, 19 signals | good | **Certified** |  | 16.1 | the same (0 differences) ✓ | 285.9 |

Right verdicts: exact check 12 of 12, raster compare 4 of 12. Times: unoptimised test build (both checks in the same binary), one run, reading the files included.

The task's six cases are rows 1a/1b (1), 2a/2b (2), 3a/3b/3c (3), 4 (4), 5a/5b (5) and 6 (6); row 0 is a control added to show
the raster compare working on a fault of ordinary size. Coordinates are nm in the Gerber's own frame.

Why the raster compare says "the same" in each missed row (read from `compare.rs` and `gerber/mod.rs`, not guessed):

| rows | reason |
|---|---|
| 2a, 2b | a 100 nm feature is 1/250 of a cell. A stroke is widened to one cell so that it is drawn at all (`capsule`: `r.max(CELL / 2)`), a region that thin covers no cell centre; either way the difference must then survive 2 cells of erosion (`SLACK`) |
| 3a | `gerber_items` skips a clear stroke (`(Stroke, false) => continue`), so a 0.2 mm cut is never drawn |
| 3b, 3c | a clear region is drawn, but 20 µm is under one cell: at most one column of cells changes, which the erosion removes |
| 4 | plated and non-plated holes are drawn on the same `hole` layer; whether a hole is plated is in the item's info text only |
| 5a | the set **is** the board; nothing differs. Only a netlist can show it (KiCad's DRC with schematic parity would, on the board file) |
| 5b | 240 × 50 µm: both sides are under `MIN` (0.3 mm), so it is dropped as a speck "a fab would not make" |

`sliver_short_unseen` and `hairline_cut_unseen` (above) say rows 2 and 3 are not a matter of tuning: at any cell size there is
such a fault that no sample point sees.

### Real boards

Read-only: `formal/gerber_iso/scripts/real_boards.sh` copies each project's KiCad files into `$BP_TMP/iso-real/<name>/src` and
exports from the copy (copper Gerbers with X2 attributes, PTH and NPTH drill files and, for the 8-layer board, its blind and buried
spans, the schematic's netlist). The source project folders were only ever read, never written.

| board | copper layers | conductors · barrels · pads · nets | exact check vs the schematic's netlist | ms | raster compare vs the board file | ms |
|---|---:|---|---|---:|---|---:|
| esd_gun | 4 | 22465 · 113 · 537 · 151 | **Failed**, 1 short, 62 opens | 265 | the same (0 differences) | 1479 |
| ethernet_fin | 4 | 10743 · 80 · 127 · 41 | **Certified**, 1 net tie (Net-(J1-Pin_20) = VDDIO (JP1)) | 90 | the same (0 differences) | 421 |
| ir_emitter | 2 | 1477 · 17 · 39 · 11 | **Certified** | 317 | the same (0 differences) | 52 |
| ir_receiver | 4 | 2665 · 22 · 104 · 39 | **Certified** | 31 | the same (0 differences) | 1704 |
| vpg | 8 | 2507 · 176 · 204 · 73 | **Failed**, 8 opens | 19 | the same (0 differences) | 229 |

Times: unoptimised test build (both checks in the same binary), one run, reading and parsing the files included.

Board names: `esd_gun` = Open_ESD_Gun `hw/esd_gun`, `ethernet_fin` = SoftEthernetMAC `hardware/Ethernet-Fin`, `ir_receiver` and
`ir_emitter` = MSPM0G_940nm_Receiver and its `emitter/` board, `vpg` = Wireless_VPG_Sensor `pcb/vpg` (8 layers, blind and buried
vias in four drill spans). The set SoftEthernetMAC itself shipped (`mfg/Ethernet-Fin/gerbers`, an older export: 8517 conductors)
also certifies against the current schematic netlist, with the same tie, under the full audit.

All five pass the full quadratic audit in the optimised build (`--audit`; times below): every pair of conductors in different
classes has a separation certificate the kernel checked, 0 marginal pairs, 0 undecided. The `ir_emitter` time includes that
audit by default (1494 conductors, under the 1500 limit), which is why it is slower here than larger boards.

The two Failed boards are work in progress, and the failures are real.

**Cross-check with KiCad's DRC** (`kicad-cli pcb drc --schematic-parity --severity-all`, which is what `checks.rs` would read),
run on the same copies. The two were computed independently: KiCad from its board model, the exact check from the exported
files alone.

| board | KiCad DRC: nets with unconnected items | KiCad DRC: shorts | exact check: nets with opens | exact check: shorts | parity issues |
|---|---|---|---|---|---:|
| esd_gun | 62 (150 items) | 1: `Net-(D17-A)` / `OVP_OK_ISO`, a via at (76.534825, 18.075) and a B.Cu track at (76.87989, 18.55011) mm | 62, **the same 62 nets** | 1: `Net-(D17-A)` / `OVP_OK_ISO`, crossing at (76876565, −18416740) nm on B.Cu | 0 |
| vpg | 8 (66 items) | 0 | 8, **the same 8 nets** | 0 | 0 |
| ir_receiver | 0 | 0 | 0 | 0 | 0 |
| ir_emitter | 0 | 0 | 0 | 0 | 0 |
| ethernet_fin | 0 | 0 | 0 (1 net tie, JP1) | 0 | 0 |

(KiCad's y axis points down, Gerber's up: 18.417 mm and −18416740 nm are the same place.) The net sets were compared by name
with `gerber-iso --list` against the DRC JSON: no net in one list and not the other, on either board. KiCad counts more *items*
than there are nets because it lists every missing link, including stitching vias with no pad on their island, which a
pad-to-pad netlist check has no reason to report.

This agreement is the strongest evidence that the front end reads real fab output correctly: 5 boards, 39 857 copper conductors, 408
plated holes in 9 drill files, 1011 pads on 315 nets, and not one disagreement with KiCad's connectivity engine.

### The same faults, put into copies of real exports

For each board whose export certifies, four faults are made in a copy of the set (never in the project): a 100 nm draw between
the two nearest pads of different nets; a clear region 20 µm wide down the whole top layer; one plated hole that a net needs
moved to a non-plated drill file; two pins of a part exchanged in the netlist. The raster compare is run against the unchanged
board file, so any new difference is the fault's.

| board | fault put into a copy of its export | exact check | its witness | ms | raster compare vs the board file | ms |
|---|---|---|---|---:|---|---:|
| ethernet_fin | 100 nm draw from U1.1 [+3.3VA] to U1.24 [Net-(U1-RBIAS)], 0.354 mm long, on Ethernet-Fin-F_Cu.gbr | **Failed**, 1 short, 1 net tie | short J3.4 [+3.3VA] – R5.1 [Net-(U1-RBIAS)], joined at (148687500, -89937500) nm on Ethernet-Fin-F_Cu.gbr | 93 | the same (0 differences) ✗ **missed** | 419 |
| ethernet_fin | LPC region 20 µm wide down the whole of Ethernet-Fin-F_Cu.gbr at x = 147.500 mm | **Failed**, 14 opens, 1 net tie | open +3.3VA: J3.4 | U1.1, 20002 nm apart by (147500000, -90331421) nm | 107 | the same (0 differences) ✗ **missed** | 404 |
| ethernet_fin | the 0.30 mm plated hole at (139.000, -65.400) mm (Ethernet-Fin-PTH.drl line 38) moved to a non-plated file | **Failed**, 1 open, 1 net tie | open /LED_LINK: R8.2 | U1.3, 26482402 nm apart by (142950000, -78300000) nm | 87 | the same (0 differences) ✗ **missed** | 402 |
| ethernet_fin | pins C1.1 [+5V] and C1.2 [GND] exchanged in the schematic | **Failed**, 2 shorts, 2 opens, 1 net tie | short C11.2 [GND] – C1.2 [+5V], joined at (146250000, -94850000) nm on Ethernet-Fin-F_Cu.gbr | 98 | the same (0 differences) ✗ **missed** | 407 |
| ir_emitter | 100 nm draw from C4.1 [NRST] to C4.2 [GND], 0.680 mm long, on IR_940nm_Emitter-F_Cu.gbr | **Failed**, 1 short | short R3.2 [GND] – C4.1 [NRST], joined at (107940000, -112630000) nm on IR_940nm_Emitter-F_Cu.gbr | 295 | the same (0 differences) ✗ **missed** | 51 |
| ir_emitter | LPC region 20 µm wide down the whole of IR_940nm_Emitter-F_Cu.gbr at x = 109.000 mm | **Failed**, 2 opens | open EN_TRIG: J3.1 | R4.2, 20002 nm apart by (109000000, -113514890) nm | 43 | the same (0 differences) ✗ **missed** | 51 |
| ir_emitter | the 0.30 mm plated hole at (106.482, -108.685) mm (IR_940nm_Emitter-PTH.drl line 22) moved to a non-plated file | **Failed**, 1 open | open VDD: R4.1 | J2.1 | 317 | the same (0 differences) ✗ **missed** | 51 |
| ir_emitter | pins C1.1 [VDD] and C1.2 [GND] exchanged in the schematic | **Failed**, 2 shorts, 2 opens | short R3.2 [GND] – C1.2 [VDD], joined at (115710000, -112400000) nm on IR_940nm_Emitter-F_Cu.gbr | 325 | the same (0 differences) ✗ **missed** | 47 |
| ir_receiver | 100 nm draw from U1.3 [NRST] to U1.4 [VDD], 0.375 mm long, on MSPM0G_940nm_Receiver-F_Cu.gbr | **Failed**, 1 short | short C8.1 [NRST] – R3.1 [VDD], joined at (107387500, -105587535) nm on MSPM0G_940nm_Receiver-F_Cu.gbr | 31 | the same (0 differences) ✗ **missed** | 1721 |
| ir_receiver | LPC region 20 µm wide down the whole of MSPM0G_940nm_Receiver-F_Cu.gbr at x = 108.928 mm | **Failed**, 4 opens | open GND: Q2.2 | J2.MP, 20002 nm apart by (108928156, -114675000) nm | 36 | the same (0 differences) ✗ **missed** | 1714 |
| ir_receiver | the 0.30 mm plated hole at (100.696, -105.656) mm (MSPM0G_940nm_Receiver-PTH.drl line 15) moved to a non-plated file | **Failed**, 1 open | open VBAT: R1.1 | C1.1, 2400000 nm apart by (100696312, -107156312) nm | 29 | the same (0 differences) ✗ **missed** | 1720 |
| ir_receiver | pins C1.1 [VBAT] and C1.2 [/PMOS_GATE] exchanged in the schematic | **Failed**, 2 shorts, 2 opens | short R1.1 [VBAT] – C1.1 [/PMOS_GATE], joined at (100790000, -104400000) nm on MSPM0G_940nm_Receiver-F_Cu.gbr | 32 | the same (0 differences) ✗ **missed** | 1759 |

The exact check found all 12 and named the nets and the place; the raster compare reported no new difference for any. For the
pin exchanges that is by construction (the Gerbers did not change); for the other nine the fault is in the file and is not
seen, for the reasons in the table above. KiCad's DRC cannot see those nine either, because it checks the board file and they
were made after the export; that is the argument for checking the fab output itself.

The hairline rows show one side effect worth knowing: a cut that passes through a pad splits it, and the check reports the two
halves as an open on that pad's own net (seen on `ir_receiver`, pin U1.10).

### Timing

Exact check alone, optimised build (`formal/gerber_iso/harness`, `--release`), one run, this desktop, up to 8 threads for the
pair search:

| board | conductors | read | extract | verify (default) | verify with full audit | peak memory |
|---|---:|---:|---:|---:|---:|---:|
| ir_emitter | 1 494 | 1.5 ms | 4.4 ms | 54 ms (audited by default) | 46 ms | 5.6 MB |
| ir_receiver | 2 687 | 1.7 ms | 3.2 ms | 0.7 ms | 103 ms | 7 MB |
| vpg (8 layers) | 2 683 | 1.8 ms | 1.8 ms | 0.4 ms | 139 ms | 6 MB |
| ethernet_fin | 10 823 | 8.2 ms | 6.9 ms | 1.2 ms | 0.77 s | 18 MB |
| esd_gun | 22 578 | 18 ms | 12 ms | 15 ms | 9.9 s | 38 MB |

Head to head, the only fair comparison is the one in the tables above: both checks in the same unoptimised test binary (the
hub's `cargo test` profile). There the exact check took 19 to 317 ms per real board (the 317 ms is the smallest board, with its default audit) and the
raster compare 52 to 1704 ms; on the dense synthetic board 16 ms against 286 ms. No optimised build of the hub was made for this benchmark, so
there is no optimised number for `compare.rs`; the unoptimised ratio should not be read as the optimised one.

Lean re-check of a witness file: 2.7 s for 38 conductors, 7 to 8 s for 71 (quadratic closure evaluated in Lean's kernel).

## Assumptions and limitations

Decisions taken without asking, as the task required:

1. **Semantics on the nm lattice.** Copper is a set of lattice points. A contact thinner than 1 nm is "undecided", not a join and
   not a gap.
2. **Arcs.** `rs274x.rs` turns an arc into chords (at most 6° each) before the engine sees it. The chord end points are rounded
   to nm and counted as off-lattice; the copper checked is the chorded copper. On the five real boards this touched 2
   coordinates in all (the 8-layer board).
3. **Apertures drawn as strokes are round.** The parser gives a stroke a width; a draw with a rectangular aperture is treated as
   round (KiCad draws tracks with round apertures only).
4. **Drilling.** Non-plated holes and slots remove copper within their layer span. A plated hole is modelled as a
   conducting barrel. If a non-plated tool could damage the barrel, the barrel belongs only to MAY. That connection
   alone can establish neither a short nor an open.
5. **Pads are what X2 says they are.** Design review and `gerber_verify` skip sets with no X2 pad attributes (`TO.P`).
   The standalone engine reports missing pins when supplied a netlist. With no expected pins or compared pads it returns Inconclusive.
6. **A pin with several pads** (thermal pad split in several, a connector's shell) must all be on one copper net; that is what
   the check requires, and it is what the schematic means.
7. **Net ties are recognised by `TO.C` copper without a pin** joining pads of its own part. A tie built another way (two pads of
   a net-tie footprint simply overlapping) is reported as a short. That is the conservative side.
8. **The closure audit is quadratic** and is skipped by default above 1500 conductors; the default verdict on a large board then
   trusts the box sweep for "apart". `--audit` removes that trust at a cost that grows with the square of the conductor count.
9. **Lean export is limited to 256 conductors.** Real boards (1.5 k to 22 k conductors) are beyond what `decide +kernel` checks in
   reasonable time with a quadratic closure; for them the Rust audit is the check.
10. **Not checked at all:** clearances and widths (this is connectivity, not DRC), solder mask, the outline, impedance, anything
    about the stackup except which layers each drill spans.
11. **`board.rs` / `checks.rs` live in `native/host/crates/bp-kicad-core/src/`**, not in `native/host/src/kicad/` as the task named
    them; `checks.rs` has no geometry to benchmark, so its side of the comparison is KiCad's DRC output.

## Reproducing

```sh
# Layer 1: the Lean kernel and the witness files (about 40 s)
formal/gerber_iso/scripts/check.sh

# Layer 2: the standalone engine, Kelvin boards and drilling checks (requires kicad-cli)
(cd formal/gerber_iso/harness && ../../../scripts/cargo-q test --offline -j 2)
(cd formal/gerber_iso/harness && ../../../scripts/cargo-q build --offline -j 2)
python3 formal/gerber_iso/scripts/kelvin.py formal/gerber_iso/harness/target/debug/gerber-iso
# Omit --slots for just the 16 round-hole checks. Add --keep NEW_DIRECTORY to retain the exports.
python3 formal/gerber_iso/scripts/drilling.py formal/gerber_iso/harness/target/debug/gerber-iso --slots
# Optional: rewrite the witness files
(cd formal/gerber_iso/harness && GERBER_ISO_LEAN="$PWD/../witnesses" ../../../scripts/cargo-q test --offline -j 2 lean_witnesses)

# Check a copy of your own board and run the hub's finding tests
. scripts/lib-bptmp.sh
formal/gerber_iso/scripts/real_boards.sh "$BP_TMP/iso-real" \
  board_a=/home/user/projects/board_a/board_a.kicad_pcb:/home/user/projects/board_a/board_a.kicad_sch
formal/gerber_iso/harness/target/debug/gerber-iso "$BP_TMP/iso-real/board_a/gerbers" "$BP_TMP/iso-real/board_a/netlist.net" --audit
(cd native/host && ../../scripts/cargo-q test --offline -j 2 --bin backplane-hub checkrun::tests::iso_)
```
