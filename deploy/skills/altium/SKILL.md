---
name: altium
description: "Create/edit Altium Designer files. Offline (any OS): altium_write writes .PcbLib, .SchLib, .SchDoc, .PrjPcb. Live (Windows): altium_status and altium_script inspect/edit .PrjPcb/.SchDoc/.PcbDoc/libs/OutJob (ECO, placement, Situs autoroute, polygons, DRC, diff, Gerber/drill/ODB). Verified scripts in recipes/."
---

# Altium Designer

## Design rules: read KiStack first
This skill covers Altium tooling only. Before designing, read the matching KiStack skill (`<kistack_skills>`):
- Schematic: `kicad-schematic` (L→R flow, power symbols up / GND down, real wires for nearby pins, labels only for long/cross-sheet)
- Symbol / Footprint: `kicad-symbol`, `kicad-footprint`
- Board: `layout-placement`, `kicad-layout`, `kicad-pcb`
- Outputs/BOM/Renders: `kicad-bom`, `kicad-export`, `kicad-gerbers`, `kicad-panelize`, `pcb-product-render`

Apply those engineering rules using Altium tools here (`kicad-cli`/`kicad_edit`/`kicad_ipc` do not apply; skip KiCad-only steps and note why). Inspect finished sheets/boards with `viewer_show` or read-back scripts.

## Offline creation: `altium_write` (any OS, no Altium)
Creates/replaces `.PcbLib` footprints, `.SchLib` symbols, `.SchDoc` sheets (parts/wires/labels/power), and registers them in `.PrjPcb`, reading back every written object. Read `write.md` first.
- **Batch in one call**: pass `pcblib` + `schlib` + `schdoc` + `project` together in one JSON spec instead of per-part calls.
- Use `wires` between nearby pins and `power` ports for rails/GND (`connect` alone creates label-soup). Prefer installed Altium library parts over template symbols.
- On Windows with Altium running, follow with `recipes/project_netlist.pas` to verify compiled nets and ERC.

## Live Altium (Windows): `altium_status` & `altium_script`
- Honor `~machine`/`machine_route`. If unpinned, you may offload live work to an online paired Windows peer with Altium and current files via `machine_list` + `thread_launch {machine}`. Keep one writer per design.
- If Altium isn't running, `altium_status`/`altium_script` auto-launches the newest install (~1 min). Open projects via `recipes/open_project.pas`; never ask the person to open them.
- Always address documents **by full path** (never focused/current document—Altium may hold the person's live work).

### Workflow
1. `altium_status` first; open unopened projects with `recipes/open_project.pas` (background, doesn't steal focus).
2. Read before writing (`sch_list_components`, `sch_list_objects`, `project_netlist`, `pcb_list`, `pcb_list_area`). Coords: schematic = mils, board = mm from board origin.
3. Copy a verified recipe, edit only its `const` block, run via `altium_script`. Keep each script focused on one change.
4. Verify by re-reading, never by trusting an edit's own log.
5. **Save immediately after every meaningful change** (`SD.DoFileSave('')` or `save_document.pas`)—unsaved memory edits are lost if a dialog or close interrupts, and Backplane viewers read saved files only.
6. Close only documents you opened (`close_document.pas`).

New design flow: `new_documents` → `pcblib_footprint`/`pcblib_ipc_batch` + `schlib_symbol` (`PrjPath` set) → `sch_place_part` + wires → `project_netlist` → `pcb_board_outline` → `pcb_update_from_sch` → `sch_pcb_diff` (0 diffs) → `pcb_move_component` → `pcb_autoroute` → `pcb_polygon` → `pcb_drc` → `save_document`.

### Space & wire efficiency
- Keep `Emit` concise: query targeted regions (`pcb_list_area`) or specific designators rather than dumping full boards/nets on every turn.
- Use simple extruded 3D bodies when detailed STEP isn't required; avoid re-running OutJob/Gerber/STEP exports when design files haven't changed.

## Recipes (`recipes/*.pas`, verified on AD 26.11)
| Group | Recipes |
|---|---|
| Project/Docs | `open_project` (open `.PrjPcb`, list docs), `new_documents` (new `.SchDoc`/`.PcbDoc` in project), `save_document`, `close_document`, `libraries_find` (project libs & symbol search) |
| Schematic | `sch_list_components`, `sch_list_objects`, `project_netlist` (compile, nets, ERC), `sch_edit_component`, `sch_place_wire_label_power`, `sch_place_part` (unique ID), `sch_delete` |
| Libraries | `schlib_symbol`, `schlib_list`, `pcblib_footprint` (pads/silk/assy/courtyard/extruded 3D; STEP untested), `pcblib_ipc_batch` (IPC-7351 via CSV, cols in `ipc_batch_columns.txt`), `pcblib_list` |
| PCB | `pcb_list`, `pcb_list_area`, `pcb_board_outline` (rect+chamfers+mech layer), `pcb_update_from_sch` (ECO with hub dialog driving), `pcb_from_schematic` (non-ECO fallback), `sch_pcb_diff`, `pcb_move_component`, `pcb_add_track_via`, `pcb_delete`, `pcb_autoroute` (Situs), `pcb_polygon` (pour/repour), `pcb_drc` (script DRC, no dialog), `pcb_violations`, `outjob_run` (headless Gerber/drill/ODB) |

## Rules that bite (details in `reference.md`)
- **Never ask the person to run Update PCB** or any scripted step: run `pcb_update_from_sch.pas` (or `pcb_from_schematic.pas` fallback); fix script errors and rerun yourself.
- **3D bodies on placed parts**: `C.AddPCBObject(Body)` alone can omit bodies on save. After saving, verify with `B.BoardIterator_Create` (`eComponentBodyObject`, `AllLayers`) before claiming 3D models exist (`B.AddPCBObject(Body)` is the likely fix, unverified).
- **Modal dialogs (`BpExpect(Title, Steps)` / `BpMayExpect`)**: call right before commands that open modals (ECO, Situs, IPC batch). Steps: `click <caption>` (trailing `*` = caption starts with), `wait <s>`, `text <n> = <val>`, `window <title>`, `gone <s>`. Write English titles/captions (hub matches translations & Windows Open/Save). Failed steps Cancel, list controls, and fail the run.
- **Locale-safe numbers**: always `BpNum(S)` / `BpFmt(Fmt, X)`, never `StrToFloat`/`FloatToStr`/`FormatFloat` (decimal-comma locales fail). Validate all numbers before mutating.
- **`BpFail(Msg)`**: fail explicitly on partial/bad checks (preserves prior `Emit` lines).
- **DelphiScript syntax**: `var` MUST precede `const`; never use reserved names (e.g. `Register`); never send uncompilable scripts (leaves an unhandled Error dialog that times out later runs); calling a method on `nil` throws `Undeclared identifier: <method>`.
- **Saving**: use `SD.DoFileSave('')`. `DoFileSave(SD.Kind)`, `DoSafeChangeFileNameAndSave` (on existing docs), and `WorkspaceManager:SaveObject` silently write nothing on background docs. New docs require `OpenNewDocument` then `DoSafeChangeFileNameAndSave(Path, Kind)`.
- **Board focus**: `PCBM_BoardRegisteration` attaches undo to the *current* board—PCB edit recipes must `Client.ShowDocument` first and abort if it fails. Schematic edits need no focus.
- **Object pitfalls**: register `LoadComponentFromLibrary` parts before `MoveToXY`; set a fresh `UniqueId` inside `SCHM_BeginModify`/`EndModify`; collect before deleting; set pad nets with both `Pad.Net := Net` AND `Net.AddPCBObject(Pad)`; read library footprint coords as `P.x - FP.x`; moving a schematic part does not drag its wires.
- **Units**: schematic = `MilsToCoord`/`CoordToMils`; board = `Board.XOrigin + MMsToCoord(x)` / `CoordToMMs(c - Board.XOrigin)`.

## What needs the person
- **Online/A365 parts**: web panels have no script API. Build from datasheet (`schlib_symbol` + `pcblib_ipc_batch`/`pcblib_footprint` with MPN/Manufacturer) unless the person specifically wants Altium's part (then ask them to Download/save to a library and give its path).
- **ActiveRoute**: requires mouse selection; use `pcb_autoroute.pas` (Situs) instead.
- **Full batch DRC**: `PCB:DesignRuleCheck` is modal; use `pcb_drc.pas`, note that Tools → Design Rule Check covers remaining rules, and read markers with `pcb_violations.pas` if they run it.
- **PDF OutJob**: `WorkspaceManager:Print` (`PublishToPDF`) errors headlessly; Gerber/drill/ODB via `outjob_run.pas` work.

## Interpreting results
Fields: `ok`, `output` (`Emit` lines), `error`, `dialogs`, `driven`. Hub auto-dismisses only script-engine errors (Cancel; `"did not compile"` = nothing ran) and single-button info boxes (`=> pressed OK`). Any other box is `left for the person: "<title>" [buttons]`. On timeout or `"Altium ended the script"`, don't retry blindly—check open docs, save/redo lost changes, or narrow work if `BP-LOOP-GUARD` triggered.
