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
- External tscircuit autorouter: `kicad_edit`'s `route` op accepts `"engine": "tscircuit"` (running tscircuit's latest `AutoroutingPipelineSolver` Pipeline 9 with built-in `LengthMatchingPostProcessingSolver`, or `"solver": "bga"` for `AutoroutingPipelineSolver10_BgaFanout` on 2-BGA boards). Supports: (1) **Native accordion length-tuning on already-routed traces** via `"mode": "tune"` (powered by `@tscircuit/length-matching-solver`, e.g. `{"route": ["DQ0", "...", "DQS0_P", "DQS0_N"], "engine": "tscircuit", "mode": "tune", "buses": [{"id": "lane0", "nets": [...], "max_skew": 0.5}], "differential_pairs": [{"nets": ["DQS0_P", "DQS0_N"], "tolerance": 0.15}]}` — replaces only the tuned nets' tracks with DRC-clean meanders in ~1–3 s without re-routing the board!); (2) **Ordered DDR3 fly-by chains** via `"flyby": {"/DDR_A0": ["U1", "U2", "U7", "R7"]}` or `"order": ["U1", "U2", "U7", "R7"]`; and (3) **Route + tune together** by passing `"buses"` and `"differential_pairs"` directly on `"route"`. Best practices: route power rails & solid planes first (plane layers are auto-blocked via `board.planes`, and `"layers"` restricts routing further), keep batches compact (1–6 nets) with `"timeout": 50` on dense BGA boards, avoid ripping up the entire board when only 1–2 nets are boxed in, and verify with full DRC.
