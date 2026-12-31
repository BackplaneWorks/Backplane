---
name: kicad-ipc
description: "Read only when kicad_edit lacks a required operation and raw KiCad IPC is needed."
---

# kicad-ipc

- **Prefer `kicad_edit` first:** `kicad_edit` now covers physical stackup (`{stackup}`), library tables (`{lib_table}`), live plugin/stock library listing/inspection/save/import (`{lib_items}`, `{lib_item}`, `{lib_save}`, `{lib_import}`), and offline op discovery (`kicad_edit {ops: [{describe: true}]}` or `kicad_edit {ops: [{describe: "<op>"}]}`). Drop down to `kicad_ipc` only when `kicad_edit` lacks a specific command.
- **Zero-guesswork discovery (never run `strings` on KiCad binaries or guess protobuf fields):**
  - `kicad_ipc {describe: ""}` — list all available IPC commands.
  - `kicad_ipc {describe: "stackup"}` — search commands, messages, and enums by keyword.
  - `kicad_ipc {describe: "GetItems"}` — inspect exact request/response fields and types.
  - `kicad_ipc {describe: "DocumentType"}` — list valid enum values.
  - Omit `path` and `type` for pure offline discovery (or pass `path` to include live editor capabilities). Call `kicad_ipc_status {path}` for the installed runtime version and live server state.
- Send one command at a time with `kicad_ipc {path, type, message}`. Short types like `GetItems` work. The hub opens the document and manages its named lock.
- Target explicit item IDs. Headless editors have no selection or view state. Wrap mutations in `BeginCommit` and `EndCommit`, then `SaveDocument` at each milestone. Use `EndCommit` with `CMA_DROP` to discard an unfinished commit. Check `GetNotices` after a deferred change.
- If the runtime lacks `footprint-partial-update`, send the full FootprintInstance. If it lacks `symbol-from-libid`, use `LoadAllLibraries`, `GetLibraryStatuses`, then `PlaceSymbolFromLibrary`.
- With `runaction-frame`, set `RunAction.frame` to `FT_SCHEMATIC_EDITOR` or `FT_PCB_EDITOR` for actions shared by both editors, including undo and redo. Older builds can send a shared action to the board editor while it is open.
- Use the hub's IPC connection. If IPC is unavailable, report the tool's reason and follow its supported recovery. Direct file writes are forbidden while KiCad has the project open.
- **Keepout semantics:** Never conflate a mechanical **component** keepout (e.g. a plastic battery pocket, camera envelope, or enclosure boss on `Dwgs.User`/`Eco1.User`) with a **copper trace/via** keepout, and never apply a single-sided `F.Cu` pad/contact keepout to opposite-side `B.Cu` SMD components unless an explicit through-board height/mechanical constraint requires it. Always inspect `Dwgs.User`/`Eco1.User` mechanical outlines before placing components.

## Windows placement checks

Use native `kicad_edit` for placement, local moves, flips and routing. These operations need no Python.
Skip KiStack's Unix `run.sh` and direct Python imports on Windows.

For an optional read-only `pin_sides.py`, `placement_audit.py` or `route_check.py` analysis,
use the canonical board path in the main checkout throughout, even from a code worktree.
First open the board with a `kicad_edit` find. Call `kicad_ipc_status {path}` for that board.
Pass its current `api_socket` unchanged to the runner beside this skill, for example

```powershell
py -3.12 -I -B "<this skill directory>\placement_windows.py" "<api_socket>" pin_sides.py "<absolute board path>" U1
```

The runner caches hash-checked wheels in the hub home. Use an installed Python 3.12+ with pip.
If the editor restarted, ask for status again. If the launcher, packages or socket are unavailable,
continue with native tools. Never start another server or install packages into a global or KiCad Python.
