# SolidCraft 0.80

## Find and inspect

- `solidcraft_find_commands {query:"fillet",fields:["id","input"]}`. Omit `fields` for notes and types. For schemas use `solidcraft_describe_command {id:"solid.box",schemas:true}`. Unfiltered `solidcraft_list_commands` lists IDs. Filter before `compact:false`.
- `inspect.measure({body:"Body1"})` measures one body. `inspect.measure({summary:true})` includes page `total.bbox` when available. Use `inspect.undercuts` for pull direction, `annotation.zone.check` for flat-face points and `annotation.query` for dimensions.
- Label and isolate with `solidcraft_capture_views {labels:"bodies",isolate:["Body1"]}`. For sections use `solidcraft_cross_section` (image) or `inspect.section.curves` (geometry). `timeline.inspect` lists created, changed and removed bodies.
- `frame.profile_file.inspect` reads DXF or SolidCraft sections. Pass project-relative `profile_file.path` to `frame.member`. `form.revolve` creates editable Forms.
- Lost closure fails mechanism load analysis. A null `sheet.flat_pattern` bend zone was cut away. An unnamed `solid.move {copy:true}` produces `Copy/Move1`. Use its returned feature ID.
- Preview repairs with `mesh.check` and gaps with `scan.mesh {preview:true}`. For smooth sketch corners use `sketch.fillet {type:"curvature"}`. Close offsets with `ends:"line"` or `"arc"`, wrap text with `width`, simplify with `sketch.spline.rebuild`.
- Use `inspect.weld_check` and `weld.procedure.check`.
- Only use `solidcraft_conjure_mode` on request. It changes shared verification, rollback and screenshot defaults.

## Import and export

- For one STEP per BOM part call `solidcraft_call_command {id:"file.export_parts",params:{folder:"mech/parts",name:"{component}",dry_run:true}}`. Check paths, skips and problems, then omit `dry_run`. Send separately after edits for output guards.
- Use `solidcraft_export` for one file, `solidcraft_finalize_part {path:"mech/plate.step"}` for a verified single-solid STEP round trip, or `file.export_step` with `units` (`mm`, `cm`, `m`, `in`, `ft`).
- For separate STL/3MF parts set `side_by_side:true`. For OBJ or grouping use `file.save_mesh`. Use `file.list` for one allowed folder and `file.save_as {create_folders:true}` for missing parents.
- GLB supports `face_ids:true`, USD physics `base_frame` and `read_back:true`, OpenSCAD `format:"scad"` (facets for unsupported features).
- Native STEP/IGES takes `sketch_curves:true` or sketch names. Curves alone require `sketch_curves_only:true` without `bodies`. Open `.stpx` beside its STEP parts. `.stpx`, `.stpz` and `.step.gz` are import-only. Save as `.sc` or plain STEP.

## Code Mode

Use `solidcraft_run_script` for TypeScript loops, picks and checks, otherwise `solidcraft_batch`. Read `solidcraft_summary` first. See `solidcraft_skill_reference {skill:"solidcraft-modeling",file:"code-mode.md"}` and `solidcraft_call_command {id:"engine.script_types",params:{commands:["solid.box"]}}`. On an empty saved design try

```json
{"design":"mech/plate.sc","source":"const w: number = 20; solid.box({length:40,width:w,height:3}); expect({bodies:1,volume_mm3:2400})","dry_run":true}
```

- Check the restored dry run before applying without `dry_run`. The last expression supplies the result. Use `check(condition,message)`. Keep deltas, omit clean steps with `steps:false`. Default 120 s, max `timeout_ms:600000`.
- Check prior console output, `error.line`, `failed_step` and `rolled_back` before retrying. A read-only dry run may need no rollback. Keep rollback enabled. `rollback_on_read_error:false` preserves edits after pure read failures only.
- Stay on the active design. Open, save and export via Backplane for checkpoints and path tracking. Saved designs auto-save applied edits. Check `backplane.saved`, `solidcraft_summary` and `solidcraft_look`.

## Recovery and older files

- Use `doc.recover` without `discard`, save before `doc.recovery_discard`, then check `kept_open` and `document_id`. Rolled-back engine batches keep copies. Check `recovery_kept`.
- Recheck Stitch picks after upstream changes (especially 0.77 or 0.78), repaired STEP dependencies, Pattern/Mirror mass with inherited materials, rebuilt weld sizes and dimensions/volume after spline, conic or ellipse tangencies shift.
- For broken split references after resaving 400+ features in 0.75 or 0.76, recover 0.74 or earlier from git. Avoid **Use Rebuilt Body**.
