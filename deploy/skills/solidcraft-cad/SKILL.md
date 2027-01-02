---
name: solidcraft-cad
description: "Use for modelling, editing, measuring, rendering or exporting mechanical parts with SolidCraft (the solidcraft_* tools): .sc designs, STEP, STL, 3MF."
---

# solidcraft-cad

SolidCraft is the parametric CAD editor behind Backplane's 3D pane. The backplane tools `solidcraft_*` are SolidCraft's own MCP tools, run by Backplane: one session per project. Edits to the design shown in the pane are live. Opening another design or starting a new one runs headlessly and leaves the visible design in place. `solidcraft_status` says which. Units are millimetres and degrees, Z is up.

Files and editing discipline:
- **Edit the canonical `mech/<part>.sc` file in place.** Prefer working in the canonical `.sc` design directly (with its parameters and timeline), then export `mech/<part>.step` beside it via `solidcraft_export` (and `.stl` or `.3mf` for printing). When the person asked to see it, show it with `mech_tab {action: "show", paths, asked: true}`; else say it is ready and leave their view alone.
- **Never create revision-suffixed copies** (`*_B.sc`, `*_C.sc`, `*_D.sc`, `*_v2.sc`) to preserve prior versions — git and `solidcraft_checkpoint` already preserve history. Only create a separate named file if the person explicitly asks for an alternate variant or experiment.
- **Always use the `solidcraft_*` MCP tools, never shell `solidcraft-cli` runs**, to create and edit designs so edits land live in the person's open SolidCraft pane. Never write `.sc` files behind SolidCraft's back with `solidcraft-cli` or scripts while SolidCraft is open.
- Paths may be given from the project root. A STEP that is opened has no design file until you `solidcraft_save {path: "mech/<part>.sc"}`.

## Working with SolidCraft 0.80

- Find commands with `solidcraft_find_commands {query:"fillet",fields:["id","input"]}`. Omit `fields` to include notes and types.
- Open a STEP XML assembly (`.stpx`) with its STEP parts beside it. Save edits as `.sc` or export plain STEP. For STEP or IGES with the native writer, set `sketch_curves:true` for visible sketches or specify sketch names. To export curves alone, also set `sketch_curves_only:true` and omit `bodies`.
- SolidCraft 0.80 saves designs in format 110 and drawings in 40 (up from 109 and 39). Upgrade editing peers before resaving. Version 0.79 may open newer files without understanding every field. Compare retained bodies with rebuilds before accepting new chamfers, joint plates or contour flange bends. Check Unstitch body names before replaying scripts. Give weld formulas explicit units in inch designs.
- Use `solidcraft_call_command {id:"file.export_step",params:{path:"mech/part.step",units:"in"}}` for STEP in a specified unit (`mm`, `cm`, `m`, `in`, `ft`). For printing separate parts use `solidcraft_export` with `side_by_side:true` for STL or 3MF. Use `file.save_mesh` for OBJ or mesh grouping. Use `file.list` for one allowed folder and `file.save_as` with `create_folders:true` for missing parents.
- Query face dimensions with `annotation.query`, preview repairs with `mesh.check` and preview scan gaps with `scan.mesh {preview:true}`. For a smooth sketch corner use `sketch.fillet` with `type:"curvature"`. Close offsets with `ends:"line"` or `"arc"`, set text `width` for wrapping and use `sketch.spline.rebuild` to simplify splines. Inspect welds with `inspect.weld_check` and `weld.procedure.check`. Get explicit permission before changing the shared weld library, which design undo cannot restore.
- In `solidcraft_batch`, set `coalesce_edits:true` for runs of parameter and timeline edits when per-step deltas are off. Check for earlier writes on failure.
- Recheck edge picks after changing dimensions upstream of a Stitch, particularly in older designs resaved in 0.77 or 0.78. Check features that depend on repaired STEP parts. Recheck mass on older Pattern and Mirror copies that inherit material, and check rebuilt weld sizes. Check dimensions and volume when tangencies to splines, conics or ellipses move on open. For broken split references in 400+ feature histories resaved in 0.75 or 0.76, recover the original 0.74 or earlier revision from git. Avoid **Use Rebuilt Body** on the broken file.
- Use `inspect.measure({body:"Body1"})` for one body and `inspect.undercuts` to check a pull direction. An unnamed `solid.move` with `copy:true` now produces `Copy/Move1` instead of `Move1`. Prefer the returned feature ID.
- For one STEP per BOM part, call `solidcraft_call_command {id:"file.export_parts",params:{folder:"mech/parts",name:"{component}",dry_run:true}}`. Check paths, skipped parts and problems, then omit `dry_run`. Send it separately after edits so Backplane can guard each output. Use `solidcraft_export` for a single file. GLB accepts `face_ids:true`, USD physics accepts `base_frame` and `read_back:true` to verify joint settings, and `format:"scad"` exports OpenSCAD with facets for unsupported features.
- Inspect DXF or SolidCraft frame sections with `frame.profile_file.inspect`, then give `frame.member` a project-relative `profile_file.path`. Try `form.revolve` for editable Forms and `annotation.zone.check` for measured points on flat faces. Specify hole `targets` where bodies touch. Treat loss of mechanism closure as a failed load analysis. A null `sheet.flat_pattern` bend zone means it was cut away.
- Recover with `doc.recover` without `discard`. Save before calling `doc.recovery_discard` separately. Rolled-back engine batches retain recovery copies. Check `recovery_kept` after success.
- Use `solidcraft_describe_command {id:"solid.box", schemas:true}` for full schemas. The default description is short. Unfiltered `solidcraft_list_commands` returns IDs. Filter it first and use `compact:false` for details.
- Use `solidcraft_capture_views` with `labels:"bodies"` and `isolate:["Body1"]` for labelled views. Use `solidcraft_cross_section` for an image or `inspect.section.curves` for section geometry. Check `timeline.inspect` for created, changed and removed bodies. For a verified single-solid STEP round trip, use `solidcraft_finalize_part {path:"mech/part.step"}`. Packed STEP is import-only.
- Use `solidcraft_session_checkpoint {name:"base"}` with `solidcraft_restore_checkpoint {name:"base"}` for experiments within one session. Use `solidcraft_checkpoint` for durable file history. Enable `solidcraft_conjure_mode` only when requested. It changes verification, rollback and screenshot defaults for the shared session.
- `inspect.measure({summary:true})` returns compact measurements and the measured page’s `total.bbox` when available. Leave rollback enabled. Use `rollback_on_read_error:false` only to keep valid edits after a pure read fails. The call still reports failure. Check `backplane.saved` and `solidcraft_summary` before retrying so you do not repeat edits.
- Set `steps:false` on `solidcraft_run_script` to omit successful steps without warnings. Leave deltas enabled to keep per-step checks. A script has 120 seconds by default. Set `timeout_ms` up to 600000 for longer work. Failure output includes earlier console messages. On `rollback_refused` or `restore_error`, inspect the live design and preserve intervening edits. A read-only dry run may have zero commands and nothing to roll back.

## Code Mode

Use `solidcraft_run_script` for a sequence with loops, computed picks or checks. It runs TypeScript inside SolidCraft's MCP server, on the same design as the other tools. No UI switch is required. Check `solidcraft_summary` first. Read `solidcraft_skill_reference {skill:"solidcraft-modeling", file:"code-mode.md"}` for examples. Get declarations with `solidcraft_call_command {id:"engine.script_types",params:{commands:["solid.box"]}}`.

On an empty design already saved as `mech/plate.sc`, try

```json
{"design":"mech/plate.sc","source":"const w: number = 20; solid.box({length:40,width:w,height:3}); expect({bodies:1,volume_mm3:2400})","dry_run":true}
```

- `dry_run:true` measures the steps and restores the model. Check the result before applying the same source without `dry_run`. The last expression returns a value. Use `check(condition, message)` for custom checks. A failed run normally rolls back. Check `error.line`, `failed_step` and `rolled_back` before retrying.
- Keep scripts on the active design. Open, save and export separately through Backplane's tools so paths and checkpoints are tracked. Never generate or overwrite the design with a shell script. An applied change to a saved design is auto-saved. Confirm it with `solidcraft_summary` and `solidcraft_look`.
- If the tool list is compact, use `solidcraft_call {tool:"run_script", arguments:{source:"inspect.measure({})", dry_run:true}}`. For a runtime without Code Mode, use `solidcraft_batch`.

## The loop

1. Read. `solidcraft_skill_reference {skill: "solidcraft-modeling"}` holds the command shapes, ids and known traps of this version: read it before the first build (`solidcraft-editing` when changing an existing design, `solidcraft-checking` for tests, `solidcraft-mechanisms` for joints). Then `solidcraft_summary`: the file, parameters, features and mass properties of what is open. Preserve unsaved headless work before calling `solidcraft_open` or `solidcraft_new_design` because these calls replace the headless design. For a desktop recovery, check `kept_open` and `document_id` in the reply.
2. Plan in numbers: the parameters, the placement (centre the part on the origin), each feature, and the volume and bounding box you expect after each stage.
3. Model one stage per `solidcraft_batch` (`verbose: false`; all-or-nothing, the reply names the failing step). Name every feature. Sizes that must follow a parameter are expressions (`"w/2 - 6"`), never plain numbers. Put the expected values in `expect` (`volume_mm3`, `bodies`, `bbox`) so a miss is an error, not a silent success. Put a risky step (a fillet over many edges, a boolean between touching curved faces) in a batch of its own.
4. Look. Every answer to a change ends with a `backplane` block: `design` (bodies, volume, bounding box, `failing` features, whether it is `unsaved`), the `checkpoint` taken before it, where it was `saved`, and `next`. When `next` says the geometry changed since you last saw it, call `solidcraft_look` (iso, front, top and right in one answer) and compare the pictures with the intent: proportions, positions, holes that go through, nothing missing or doubled. A cut that leaves the volume unchanged has missed.
5. Fix, do not rebuild: `solidcraft_set_parameter` for a user parameter, `execute parameters.change` for a feature input, `execute timeline.edit` for structure. `solidcraft_check_parameters` tries values and puts the design back.
6. Finish: `solidcraft_summary` once more (no failing feature, every body closed, the mass plausible), `solidcraft_export` the STEP, and tell the person where it is. Show it (`mech_tab`, `asked: true`) when they asked to see it.

## What Backplane does around each call

- Checkpoint: before a call that changes the design, its file is copied to a checkpoint outside the project. `solidcraft_checkpoint {action: "list"}` shows them, `{action: "restore", id}` puts one back and reopens it (the current state is kept as a checkpoint first), `{action: "save", note}` marks a state you may want back. Inside one session, `execute edit.checkpoint` and `edit.restore_checkpoint` also work, and a failed `batch` normally rolls back. Check its result.
- Save: once the design has a file, a change that goes through is saved at once. Give a new design its file early.
- A stalled kernel: a call that does not answer in time is ended, the session is replaced and the design is reopened from its last save. The error says so under `recovery`. Do what `next` says: `solidcraft_summary` first, then send the change again in a smaller or simpler form. Never resend the same call blindly.
- An interrupted call: if an earlier call was cut off, the next answer says it may or may not have been applied. Check before relying on it.
- `stuck`: the same call failed three times in a row. Stop repeating it: read the error, `solidcraft_describe_command {id}`, restore a checkpoint, take another route.
- A project with nothing mechanical yet lists only `solidcraft_call {tool, arguments}` and `solidcraft_status`: every tool is reachable through `solidcraft_call` by its upstream name (`batch`, `measure`, `open`, ...).

## Traps

- Picks (`edges: [[x, y, z]]`, `faces: [[x, y, z]]`) are plain numbers that snap to the nearest edge or face: compute the exact point, or take it from `solidcraft_body_topology`.
- Fillet outside edges before a shell; build inside features after it; then holes and cuts through walls.
- An open body has no volume and does not print: `design.open_bodies` in the answer names the count.
- `viewer_render` gives pictures of a file on disk; `solidcraft_look` gives the session's design as it is now, saved or not.
- SolidCraft works on local files. Honor any `~machine` or `machine_route` pin. Otherwise you may offload independent checks via `thread_launch {machine}`. First check `machine_list` for an online peer with the project and verify SolidCraft and the current files are there. Keep one writer per design.
