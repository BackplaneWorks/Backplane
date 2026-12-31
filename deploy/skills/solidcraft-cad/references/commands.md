# SolidCraft commands and version notes

Written for 0.79. If an option here is refused, the installed runtime is older: check `solidcraft_describe_command {id}`.

## Find and inspect

- `solidcraft_find_commands {query:"fillet", fields:["id","input"]}`; omit `fields` for notes and types. Full schemas: `solidcraft_describe_command {id:"solid.box", schemas:true}`. Filter `solidcraft_list_commands` before `compact:false`.
- `inspect.measure({body:"Body1"})`: one body. `inspect.measure({summary:true})`: compact, with `total.bbox` for the measured page when available. `inspect.undercuts`: a pull direction. `annotation.zone.check`: measured points on flat faces.
- Use `solidcraft_capture_views` with `labels:"bodies"` and `isolate:["Body1"]` for labelled views. Use `solidcraft_cross_section` for an image or `inspect.section.curves` for geometry. Check `timeline.inspect` for created, changed and removed bodies.
- `frame.profile_file.inspect` reads a DXF or SolidCraft section; then `frame.member` takes a project-relative `profile_file.path`. `form.revolve` makes editable Forms.
- Lost mechanism closure is a failed load analysis. A null `sheet.flat_pattern` bend zone was cut away.
- An unnamed `solid.move {copy:true}` makes `Copy/Move1`, not `Move1`. Use the returned feature ID.
- `solidcraft_conjure_mode` only when requested: it changes verification, rollback and screenshot defaults for the shared session.

## Import and export

- One STEP per BOM part: `solidcraft_call_command {id:"file.export_parts", params:{folder:"mech/parts", name:"{component}", dry_run:true}}`. Check paths, skipped parts and problems, then omit `dry_run`. Send it on its own after edits, so each output is guarded. One file: `solidcraft_export`.
- `solidcraft_finalize_part {path:"mech/part.step"}`: verified STEP round trip of a single solid.
- GLB `face_ids:true`; USD physics `base_frame` and `read_back:true` to verify joints; `format:"scad"` (facets for unsupported features). STEP or IGES (native writer) `sketch_curves:true` or sketch names; curves alone also need `sketch_curves_only:true` and no `bodies`.
- `.stpx` opens with its STEP parts beside it. `.stpx` and packed STEP (`.stpz`, `.step.gz`) are import-only: save as `.sc` or export plain STEP.

## Code Mode

`solidcraft_run_script` runs TypeScript on the same design, for loops, computed picks and checks. Without it, use `solidcraft_batch`. Check `solidcraft_summary` first. Examples: `solidcraft_skill_reference {skill:"solidcraft-modeling", file:"code-mode.md"}`. Declarations: `solidcraft_call_command {id:"engine.script_types", params:{commands:["solid.box"]}}`. On an empty design saved as `mech/plate.sc`:

```json
{"design":"mech/plate.sc","source":"const w: number = 20; solid.box({length:40,width:w,height:3}); expect({bodies:1,volume_mm3:2400})","dry_run":true}
```

- `dry_run:true` measures, then restores. Check it, then apply the same source without it. The last expression is returned; `check(condition, message)` adds a check.
- After a failure read `error.line`, `failed_step` and `rolled_back` before retrying. A read-only dry run may have nothing to roll back.
- `steps:false` omits clean steps; leave deltas on. Limit 120 s, `timeout_ms` up to 600000.
- Leave rollback on. `rollback_on_read_error:false` only keeps valid edits after a pure read fails; the call still reports failure, so check `backplane.saved` and `solidcraft_summary` before retrying.
- Stay on the active design. Open, save and export through Backplane's tools so paths and checkpoints are tracked. Applied changes to a saved design auto-save: confirm with `solidcraft_summary` and `solidcraft_look`.

## Recovery and older files

- `doc.recover` without `discard`; save before a separate `doc.recovery_discard`. After a desktop recovery check `kept_open` and `document_id`. Rolled-back engine batches keep copies: check `recovery_kept` after success.
- 0.79 writes designs in format 109 and drawings in 39 (previously 108 and 38). Upgrade editing peers first. Recheck edge picks after changing dimensions upstream of a Stitch, especially in files resaved in 0.77 or 0.78. Check features that depend on repaired STEP parts. In older files recheck mass on Pattern and Mirror copies that inherit material, rebuilt weld sizes, and dimensions and volume where tangencies to splines, conics or ellipses move on open.
- Broken split references in a 400+ feature history resaved in 0.75 or 0.76: recover the 0.74 or earlier revision from git. Do not press **Use Rebuilt Body** on the broken file.
