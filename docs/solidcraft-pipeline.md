# SolidCraft pipeline (proposal)

**Status: proposal only — nothing here is built yet.** This document scopes a
two-way pipeline between Backplane and SolidCraft: boards going into SolidCraft
as proper 3D models, SolidCraft materials coming back into Backplane's viewers,
and agents that understand what they are looking at in both. Comments wanted
before implementation starts.

## Why

Backplane already embeds SolidCraft for viewing and modelling (`docs/mechanical.md`,
`docs/SOLIDCRAFT-AGENTS.md`), but the connection stops at single parts: a KiCad
board and its components never become a SolidCraft design, Backplane's viewers
throw every authored material away (`docs/viewer-materials.md`: the compact wire
keeps no material IDs, shading is a colour estimate), and an agent asked about
the board's 3D side has no way to say what an occurrence is. A closing loop
gives three concrete payoffs:

1. **Better 3D viewing** — the board in SolidCraft is an exact B-rep solid with
   modelled copper, drilled holes and named component occurrences, not just the
   mesher's GLB.
2. **Marketing and documentation renders** — SolidCraft is not going into 3D
   animation, but still product shots (isometric, exploded, per-component) are
   a render-script away.
3. **Agent understanding** — occurrences named after footprint references plus a
   board manifest in the tool results let `solidcraft_*` tool calls talk about
   `R33`, not "mesh 47".

## What exists today (the pipeline builds on this)

- Board 3D and meshes: `native/host/src/kicad/pcb3d/` (`glbw.rs` writes board
  GLB, `models.rs` converts footprint STEP/VRML to cached GLB), the STEP mesher
  `native/step2glb/`, mech renders `kicad/stepglb.rs` (`mech.render`).
- SolidCraft runtime: `native/host/src/solidcraft/` (embed, remote, web), the
  pane `native/gpui/src/viewers/solidcraft_pane.rs`, the `solidcraft_*` tool
  harness `native/host/src/agents/solidcad.rs` and `solidcad/`.
- SolidCraft itself (upstream `tangency-labs/solidcraft`, pinned v0.52.0) reads
  KiCad boards directly (`doc.open` with a `.kicad_pcb`/`.kicad_pro` path):
  substrate as a B-rep solid from Edge.Cuts, drilled pad/via holes, copper as
  overlay or 0.035 mm mesh solids, silkscreen, and footprint 3D models as
  components named after the model file with one occurrence per footprint
  **named after the footprint's reference** (`R33`, `U2`, …). Its MCP `open`
  tool takes only a path and default options; the full option set
  (`components`, `copper: "overlay"|"mesh"|"none"`, `holes`, `silkscreen`,
  `color`, `thickness`, `representation`) is on `doc.open` (CLI scripts,
  control channel `engine.execute`, `solidcraft_call`).
- SolidCraft material libraries are portable JSON: `solidcraft-library/2`
  single-file (`*.sclibrary.json`, ≤1024 entries) or folder form, entries
  carrying a look (colour, opacity, optional PBR parameters) and physical
  material cards (density, elasticity). Designs also carry per-body materials
  as looks.

## Phase 1 — board into SolidCraft

Goal: one command that produces a SolidCraft design of the current board and
lands it in the project's parts list.

- New hub command `mech.board_design` (beside `mech.render` in `kicad/stepglb.rs`,
  or a sibling module under `kicad/`): opens the board in the project's
  SolidCraft (pane child via `solidcraft::embed::control`, else headless CLI)
  with `doc.open`, deriving the options from the board's own data:
  - `color` from the stackup's soldermask colour where `.kicad_pcb` carries one
    (`kicad/drawings.rs` already parses the stackup), else SolidCraft's default;
  - `copper: "overlay"` for viewing, `"mesh"` when the caller asks for a
    manufacturing-faithful model;
  - `holes: "mounting"` default, `"all"` opt-in;
  - `components: true` — Backplane's own footprint-model cache
    (`pcb3d/models.rs`) stays the model source, so nothing new is downloaded.
- Save the result as `mech/<board>.sc` (and optionally `mech/<board>.step`) so
  it joins the parts list and the existing mech renders; the design is
  self-contained (SolidCraft stores the built solids at import, so the board
  file is no longer needed to reopen it).
- The turn's snapshot and the design-file write guard (`solidcad/session.rs`)
  apply as for any mechanical file; the command refuses while the board is in
  review, and re-running replaces the design only on explicit ask.
- MCP wiring: expose as `solidcraft_board_design` through the same hub endpoint
  (list it only for projects with a board, mirroring `harness::wanted`).

## Phase 2 — materials, both ways

- **SolidCraft → Backplane.** When a `.sc` design or `.sclibrary.json` is in the
  project, read its looks (colour, opacity; PBR parameters recorded but unused
  at first) and map them onto what Backplane's pipeline can carry today: GLB
  `baseColorFactor` at `pcb3d/glbw.rs` for board exports, and the mech viewer's
  colour estimate for `mech/` models. Store the mapping in the exported GLB's
  material names so the viewer's existing name-stem rules
  (`docs/viewer-pathtrace.md` material roles) keep working. PBR
  (metallic/roughness/textures) lands with the viewer material work, not here;
  this phase only stops the **loss** of colour intent on round-trips.
- **Backplane → SolidCraft.** The stackup's plies (FR4, copper, mask, silk)
  become a generated `solidcraft-library/2` file (`<project>/mech/board-materials.sclibrary.json`)
  so parts modelled in SolidCraft can pick the board's actual materials, and
  the substrate colour of Phase 1 has a source of truth.

## Phase 3 — agent context

- Extend the harness digest that follows a change (`solidcad/harness.rs`):
  when the open design came from a board import (Phase 1 writes a small
  manifest next to the design — board file digest, layer count, per-reference
  component table), `solidcraft_summary` and `solidcraft_look` include the
  named occurrences (reference, value, side) so the model can aim edits at
  `R33`'s occurrence instead of a body name.
- One new harness tool, `solidcraft_board` (handler + `def()` in
  `agents/solidcad.rs`, added to `IMPLEMENTED` and
  `test/agents/fixtures/mcp-tools.json`): returns the manifest and the board's
  summary (size, thickness, layer count, component count, BOM lines from
  `kicad/bom.rs`) without touching the design.
- Prompt block updates in `agents/prompt.rs` (SOLIDCRAFT section) and
  `docs/SOLIDCRAFT-AGENTS.md`.

## Phase 4 — exploded views and marketing renders (later)

A script (SolidCraft JSON commands via the existing `solidcraft_call`) that
offsets component occurrences outward from the board plane in N steps and
renders each state (`solidcraft-cli render` / snapshot through the existing
render path), writing `mech/renders/exploded-<step>.png`. Deliberately still
images only — no animation. Depends on upstream confirmation that occurrence
transforms are script-addressable per occurrence (open question below).

## Tests

- Hub unit tests beside the new command: option derivation from a stackup
  fixture, manifest shape, guard/refusal paths (`BACKPLANE_COPY=1` refuses
  writes as today).
- `cargo test solidcad` extends to the new tool with the stand-in server; the
  real-CLI test (`real_solidcraft -- --ignored`) gains a board-import case.
- Material mapping gets pure-function tests (look → baseColorFactor) with a
  fixture library.

## Non-goals

- No animation or video; SolidCraft renders stay stills.
- No STEP geometry diffing (mechanical.md already notes none exists).
- No change to the KiCad editing tools or the board viewers' GLB pipeline
  beyond material colour passthrough.
- No upstream SolidCraft changes required for Phases 1–3 (they work over
  documented formats and commands); Phase 4 may need one upstream ask.

## Open questions

1. Does SolidCraft expose per-occurrence transforms to scripts today, or is an
   upstream `occurrence.move`-style command needed for Phase 4?
2. Should `mech/<board>.sc` regenerate automatically when the board file
   changes (the viewer-follows-saves path makes this cheap), or stay explicit?
3. Where do PBR parameters surface first: the GLB export (KHR materials), the
   viewer's Realistic policy, or both?
