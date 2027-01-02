---
name: kicad-ipc
description: "Read only when kicad_edit lacks a required operation and raw KiCad IPC is needed."
---

# kicad-ipc

- **Use `kicad_edit` first (batched & leaner)**: covers stackup (`{stackup}`), lib tables (`{lib_table}`), plugin/stock libs (`{lib_items}`, `{lib_item}`, `{lib_save}`, `{lib_import}`), and offline discovery (`kicad_edit {ops: [{describe: true}]}` or `kicad_edit {ops: [{describe: "<op>"}]}`). Use `kicad_ipc` only when `kicad_edit` lacks a command.
- **Zero-guesswork discovery** (never `strings` binaries or guess protobuf fields):
  - `kicad_ipc {describe: ""}` (all) | `{describe: "stackup"}` (search) | `{describe: "GetItems"}` (fields) | `{describe: "DocumentType"}` (enums).
  - Omit `path`/`type` for offline discovery (pass `path` for live capabilities). Call `kicad_ipc_status {path}` for runtime version & server state.
- **Calls & wire hygiene**: one command per call (`kicad_ipc {path, type, message}`; short types work). Hub manages doc open & locks. Target explicit item IDs (headless editors have no selection) and filter `GetItems` by type/ID—never dump whole boards.
- **Commits & notices**: wrap edits in `BeginCommit`/`EndCommit` (`CMA_DROP` to abort), `SaveDocument` at milestones, check `GetNotices` after deferred edits. If IPC is unavailable, report the tool's reason and follow its supported recovery; never write files directly while KiCad has the project open.
- **Runtime quirks**: without `footprint-partial-update`, send full `FootprintInstance`; without `symbol-from-libid`, run `LoadAllLibraries` → `GetLibraryStatuses` → `PlaceSymbolFromLibrary`. With `runaction-frame`, set `RunAction.frame` to `FT_SCHEMATIC_EDITOR`/`FT_PCB_EDITOR` for shared actions (undo/redo).
- **Keepouts**: never conflate mechanical component keepouts (`Dwgs.User`/`Eco1.User`) with copper keepouts, nor apply single-sided `F.Cu` keepouts to `B.Cu` SMDs unless through-board mechanics require it. Always inspect `Dwgs.User`/`Eco1.User` mechanical outlines before placing components.

## Windows placement checks
Use native `kicad_edit` for placement/moves/flips/routing (no Python; skip KiStack's Unix `run.sh`). For optional read-only `pin_sides.py`/`placement_audit.py`/`route_check.py`, use the canonical board path in the main checkout: open via `kicad_edit` find, get `api_socket` from `kicad_ipc_status {path}`, run:
```powershell
py -3.12 -I -B "<this skill directory>\placement_windows.py" "<api_socket>" pin_sides.py "<absolute board path>" U1
```
Needs Python 3.12+ with pip (caches hash-checked wheels in hub home). Re-query status on editor restart; fall back to native tools if unavailable. Never start another server or install into global/KiCad Python.
