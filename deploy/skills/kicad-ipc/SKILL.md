---
name: kicad-ipc
description: "Read only when kicad_edit lacks a required operation and raw KiCad IPC is needed."
---

# kicad-ipc

- Call `kicad_ipc_status` for the installed API, capabilities and command names. Send one command at a time with `kicad_ipc {path, type, message}`. Short types like `GetItems` work. The hub opens the document and manages its named lock.
- Target explicit item IDs. Headless editors have no selection or view state. Wrap mutations in `BeginCommit` and `EndCommit`, then `SaveDocument` at each milestone. Use `EndCommit` with `CMA_DROP` to discard an unfinished commit. Check `GetNotices` after a deferred change.
- If the runtime lacks `footprint-partial-update`, send the full FootprintInstance. If it lacks `symbol-from-libid`, use `LoadAllLibraries`, `GetLibraryStatuses`, then `PlaceSymbolFromLibrary`.
- With `runaction-frame`, set `RunAction.frame` to `FT_SCHEMATIC_EDITOR` or `FT_PCB_EDITOR` for actions shared by both editors, including undo and redo. Older builds can send a shared action to the board editor while it is open.
- Use the hub's IPC connection. If IPC is unavailable, report the tool's reason and follow its supported recovery. Direct file writes are forbidden while KiCad has the project open.

## Schematic net labels & inspection
- Local and global net labels placed on a pin or wire stub auto-orient by pin side in KiCad; do not probe `kiapi.schematic` for label spin/angle.
- Use `kicad_edit` `query_schematic` (instead of raw `grep`/`awk` on `.kicad_sch`) to get structured counts and coordinates of symbols, wires, labels, junctions, and no-connects.

## High-level MCP tools (prefer over shell scripts)
- `board_from_schematic`: generate or update a `.kicad_pcb` directly from a `.kicad_sch` netlist (resolves local `*.pretty` + bundled KiCad footprints, preserves existing positions, optional `outline_mm`).
- `board_render`: pure-Rust `.kicad_pcb` / `.kicad_sch` -> PNG render with zero Python/Cairo DLL dependencies.
- `drc_diff`: run KiCad DRC (`--refill-zones`, `--schematic-parity`) and diff against a baseline report or board.
- `outline_report`: check `Edge.Cuts` closed faces, holes, micron seams, and self-intersections.
- `copy_items`: exact affine copy (translate/rotate/mirror) of tracks/vias/polygons/zones with net remapping.
- `checkpoint` / `restore`: named SHA-256 board checkpoints with automatic pre-restore safety backup.

## Rigid-flex `GetBoardStructure` / `SetBoardStructure` (KiCad 10.99-bp)
- Commands: `kiapi.backplane.GetBoardStructure` and `kiapi.backplane.SetBoardStructure` (stored beside the board in `<board>.kicad_pcb.backplane.json` under `extensions.root.board_structure`). All polygon/point coordinates are integer **nanometres** (`1 mm = 1_000_000`).
- Top-level `board_structure` fields (`schema_version: 1`):
  - `stacks`: `[{ "id": "rigid4", "kind": "rigid"|"flex", "continuity_id": "flexcore", "copper_layers": [0, 4, 6, 2], "layers": [{ "global_copper_layer": 0|-1, "material_id": "...", "z_offset_nm": 0 }, ...] }]`
  - `boundaries`: `[{ "id": "b_main_flex", "polyline": [[x0_nm, y0_nm], [x1_nm, y1_nm]] }]` (lines splitting `Edge.Cuts` into regions)
  - `region_seeds`: `[{ "region_id": "main", "point": [x_nm, y_nm] }]` (interior point identifying each derived region)
  - `regions`: `[{ "id": "main", "stack_id": "rigid4" }, { "id": "flex", "stack_id": "flex2" }]`
  - `coverlays`: `[{ "id": "cv_top", "region_id": "flex", "top": true|false, "material": "Polyimide coverlay 1 mil", "material_id": "pi_core", "thickness_nm": 25000, "adhesive": "Epoxy", "adhesive_thickness_nm": 25000, "registration_tolerance_nm": 100000, "coverage": { "outline": [[x_nm, y_nm], ...], "holes": [] }, "openings": [] }]`
  - `bends`: `[{ "id": "bend1", "region_id": "flex", "sequence": 1, "start": [x0_nm, y0_nm], "end": [x1_nm, y1_nm], "angle_degrees": 90.0, "inner_radius_mm": 1.5, "moving_side_left": false, "neutral_axis_offset_mm": -1.0 }]`
  - `stiffeners`: `[]` (optional stiffener regions)
- Validate and export folded 3D STEP via `kicad-cli pcb structure` and `kicad-cli pcb export step` (check `--help` for folded export flags). Place exported `.step` files in `mech/` so Backplane's **Mech** tab displays them interactively.
