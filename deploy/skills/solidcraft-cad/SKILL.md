---
name: solidcraft-cad
description: "Use for modelling, editing, measuring, rendering or exporting mechanical parts with SolidCraft (the solidcraft_* tools): .sc designs, STEP, STL, 3MF."
---

# solidcraft-cad

Use one SolidCraft session per project. The 3D pane edits live. Other designs open headlessly (check `solidcraft_status`). Use mm, degrees, Z up and project-relative paths.

## Files

- **Edit `mech/<part>.sc` in place** and export `mech/<part>.step` beside it. An opened STEP has no design file until `solidcraft_save {path:"mech/<part>.sc"}`.
- **No revision copies** (`*_B.sc`, `*_v2.sc`): git and `solidcraft_checkpoint` keep history. Separate files only for requested variants.
- **Only `solidcraft_*` tools create or edit designs**, never shell `solidcraft-cli` or scripts that write `.sc`.
- `mech_tab {action:"show", paths, asked:true}` only when the person asked to see it; else say it is ready.
- One writer per design. Honor `~machine` or `machine_route`. Otherwise use `thread_launch {machine}` for independent checks only after verifying an online peer (`machine_list`), project, SolidCraft and current files.

## Working with SolidCraft 0.80

- Upgrade editing peers before resaving. Designs now use format 110 and drawings 40. Version 0.79 (109/39) can miss fields. Compare retained bodies with rebuilt chamfers, joint plates and contour flange bends. Verify Unstitch names before replay. Give inch weld formulas explicit units.
- In `solidcraft_batch`, use `coalesce_edits:true` for consecutive parameter and timeline edits with per-step deltas off. Check for earlier writes on failure.
- Get permission before changing the shared weld library. Design undo cannot restore it.
- See [commands](references/commands.md) for exports, sketches, inspection, recovery and Code Mode.

## Small files, fast edits

Each changed export costs git storage and viewer traffic. Two modelled M6 × 10 threads on a 60 × 40 × 12 plate grew STEP from 17 to 702 KB and GLB from 18 to 413 KB. One mesh took 9.5 MB as ASCII STL, 1.4 binary and 0.36 as 3MF. `finest` cost 7.5 × `standard`.

- Threads: `modeled:false`. Model one only if it is printed or cut from the mesh.
- Print from 3MF, else binary STL, at `standard`. Use a finer `quality` (or `chord`, mm) only where facets matter. No ASCII STL (`stla`) or OBJ unless asked. For a mesh viewer: GLB.
- Export at milestones and only parts that changed. Keep a mesh in the project only as a deliverable.
- Repeated parts: instances of one linked `.sc`. Repeated features: patterns. Never copied bodies.
- Rebuild once with `solidcraft_batch {coalesce_parameters:true}`.
- Small replies: `verbose:false`, `solidcraft_measure {summary:true}`, `solidcraft_body_topology {faces:"cylinders"}` for holes, `solidcraft_inspect_design {timeline:"summary", bodies:"names"}`, sketches by name only.
- Pictures: only the `views` that show the change. `solidcraft_screenshot` with `source:"model", grid:false` (the grid made one iso view 553 KB instead of 31). No PNGs in the project unless asked.

## Loop

1. **Read** `solidcraft_skill_reference {skill:"solidcraft-modeling"}` once before the first build (command shapes, ids, traps); `solidcraft-editing` for an existing design, `solidcraft-checking` for tests, `solidcraft-mechanisms` for joints. Then `solidcraft_summary`. Save unsaved headless work before `solidcraft_open` or `solidcraft_new_design`, which replace it.
2. **Plan in numbers:** parameters, placement (centred on the origin), features, and the volume and bounding box after each stage.
3. **Model** one stage per `solidcraft_batch` (reports the failing step). Name every feature. Sizes that follow a parameter are expressions (`"w/2 - 6"`). Put the planned `volume_mm3`, `bodies` and `bbox` in `expect`. Isolate risky steps like multi-edge fillets and booleans on touching curves.
4. **Look.** Every change returns `backplane`: `design` (with `failing`, `unsaved`), `checkpoint`, `saved`, `next`. When `next` says the geometry changed, call `solidcraft_look` and check proportions, positions, through holes, nothing missing or doubled. A cut that leaves the volume unchanged missed.
5. **Fix, do not rebuild:** `solidcraft_set_parameter`, `execute parameters.change` (feature input), `execute timeline.edit` (structure). `solidcraft_check_parameters` tries values and restores.
6. **Finish:** `solidcraft_summary` (nothing failing, all bodies closed, plausible mass), `solidcraft_export` the STEP, name its path.

## Safeguards

- **Checkpoints** are taken before each change, outside the project: `solidcraft_checkpoint {action:"list"}`, `{action:"restore", id}` (keeps the current state first), `{action:"save", note}`. Within a session: `solidcraft_session_checkpoint {name}`, `solidcraft_restore_checkpoint {name}`.
- Save new designs early for autosave after successful edits.
- **Stall:** the session reopens its last save. Follow `next`, run `solidcraft_summary`, then try a smaller change.
- **Interrupted call:** it may have been applied. Check first.
- **`stuck`** (same call failed three times): read the error, `solidcraft_describe_command {id}`, restore a checkpoint, take another route.
- **Failed batch:** normally rolled back; check. On `rollback_refused` or `restore_error`, inspect the live design and preserve edits made in between.

## Traps

- Numeric `edges: [[x,y,z]]` and `faces: [[x,y,z]]` snap to the nearest match. Compute picks or use `solidcraft_body_topology`.
- Fillet outside edges before a shell, inside features after it, then holes and cuts through walls. Give hole `targets` where bodies touch.
- An open body has no volume and does not print (`design.open_bodies`).
- `viewer_render` draws a file on disk; `solidcraft_look` draws the session as it is, saved or not.
- With a compact tool list, call by upstream name: `solidcraft_call {tool:"batch", arguments:{...}}`.
