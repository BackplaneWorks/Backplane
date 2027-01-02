# SolidCraft for agents

How agents model with SolidCraft: its own MCP server behind the hub, and the harness round it. The pane and the runtime are in
`native/host/src/solidcraft/`; this is `native/host/src/agents/solidcad.rs` and `solidcad/`.

## The tools

SolidCraft ships an MCP server, `solidcraft-cli mcp` (JSON-RPC over stdio). The hub does not hand that server to each agent CLI.
It runs one child per project and serves the child's tools from the hub's own MCP endpoint as `solidcraft_<tool>`
(`solidcraft_batch`, `solidcraft_measure`, ...), so that every provider gets them the same way, a thread on another machine is
routed like the KiCad tools (`agents/far.rs`), and every call passes through the harness. Tools that act on the person's app
rather than the design (`quit_app`, `preferences`, `agent_cursor`, `crash_reports`, `documents`) are not offered.

The harness adds five of its own: `solidcraft_look`, `solidcraft_summary`, `solidcraft_checkpoint`, `solidcraft_status` and
`solidcraft_call` (any upstream tool by name, a plugin's included).

A project gets the whole list when it holds a CAD file (`.sc`, `.solidcraft`, `.step`, `.stp`, packed STEP, `.stpx`, `.osd`, `.iges`, `.igs`, `.stl`, `.3mf`,
`.obj`, `.glb`), a `mech` folder, no KiCad or Altium file yet, or has SolidCraft open in its pane. Any other project lists only
`solidcraft_call` and `solidcraft_status` (`harness::wanted`, applied in `agents/mcp.rs` `tools/list`). The tool definitions are
read from the program once, when it is installed; before that only the harness's own are listed.

## SolidCraft 0.80 compatibility

The [release](https://github.com/tangency-labs/solidcraft/releases/tag/v0.80.0) keeps the six desktop archive layouts and the web bundle. The desktop app ID is `io.tangencylabs.solidcraft`. The CLI and control channel keep their names. The ZIP container stays at `solidcraft-container/1`. Its `document.json` advances from `solidcraft/109` in 0.79 to **`solidcraft/110`**. Save As JSON uses the same document version. Drawing format advances from 39 to 40. Upgrade editing peers before saving shared work. See [migration notes](mechanical.md) for saved bodies, Unstitch picks, weld formulas, STEP repairs and Assistant permissions.

Packed STEP (`.stpz`, `.stepz`, `.step.gz`, `.stp.gz`) is import-only. Save edits as a design or export plain STEP. SprutCAM `.osd` meshes support import and export. Native Creo imports use `doc.open` on the host.

The all-tools headless catalog keeps 42 tools and grows from 1,304 to 1,346 command IDs with no removals. Backplane loads schemas from the installed runtime. For discovery, unfiltered `list_commands` returns IDs by default. Use `compact:false` for details and `describe_command {id, schemas:true}` for full input and output schemas. In particular, `drawing.revision_table` requires `sheet`, and `pointcloud.deviation` can measure a mesh so its output need not include cloud metadata.

- A batch can read a project or session JSON file with `path` instead of `commands`. Supply an array or an object containing a `commands` array. The hub reads the file once (32 MiB maximum), checks the steps as an inline batch and sends those same steps. Relative output paths start at the project root.
- `solidcraft_batch` accepts `coalesce_edits:true` for parameter changes and timeline edits and deletions. It defers eligible rebuilds and replays failed groups step by step. Per-step deltas disable this optimization. A failed CLI run now reports files written by earlier steps. Check those files before retrying.
- Use `solidcraft_export` with `side_by_side:true` for STL, ASCII STL or 3MF. For STEP units, use `solidcraft_call_command {id:"file.export_step",params:{path:"mech/part.step",units:"in"}}`. Choose `mm` (default), `cm`, `m`, `in` or `ft`. Generic `file.export` accepts `units` for STL and OBJ only. `file.save_mesh` also accepts OBJ and grouping by face or named selection.
- `file.list` lists one allowed folder with an optional wildcard pattern and limit. `file.save`, `file.save_as`, `file.copy` and `file.move` can create missing parent folders with `create_folders:true`. Send these as commands. The `save` tool has no such switch. Backplane resolves `destination` from the project and tracks both sides of a move.
- `annotation.query`, `mesh.check`, `scan.mesh_source`, `scan.mesh {preview:true}` and `frame.joint_plate.joints` are queries. Omitting the preview creates a mesh. Use `inspect.classify_points` with `classes_only:true` for hole tips. Saving a section with `inspect.section` changes the design, including when replacing a single plane with `save_plane`.
- Use `inspect.weld_check` for the bead overlay, `weld.part.library` and `weld.part.place` for weld-on parts, and `weld.procedure.*` for procedures in a design. The separate `weld.library.set`, `.delete` and `.import` change the shared embedded profile outside undo. `weld.library.export`, `weld.export` and `assembly.bom` write files only with a path. The BOM accepts `welds`.
- The embedded editor supplies two-key shortcuts, sketch mirroring, stop at contact, face mating, cable branches, joint callouts and shaded sections. Discover face and instance selection through `select.tangent_faces`, `select.region` and `select.components`. Form tools include `form.prototype.merge_edge` and `form.prototype.slide_edge`, whose `path` means `straight` or `curved`.
- Plugin panels can read the camera, schedule timers and undo their own step. Optional capabilities and command namespaces are reviewed by SolidCraft. Approval records the expanded command IDs, so later additions need another review. `plugin.own_grants` returns null outside a plugin. Backplane does not grant plugin permissions.
- `solidcraft_capture_views` accepts `labels:"bodies"`, `isolate`, `hide` and `opacity` for the capture. For USD physics exports, `read_back:true` checks written joint settings.
- Other queries include `inspect.section.curves`, `timeline.inspect_pick`, `annotation.check.compare`, `annotation.datum_system.list`, `drawing.dimension.compare`, `motion.motor_check`, `tolerance.study.evaluate` and `tolerance.study.simulate`. The hub skips checkpoints and autosaves for these queries. With a non-null `output_path`, `motion.motor_check`, `motion.simulate` and `motion.load_case` write reports. Backplane resolves these paths from the project and guards them in direct calls and batches. `timeline.inspect` can report created, changed and removed bodies.
- Use `browser.name_order` to save assembly order and `route.guide` to add a guide. Also available are `browser.see_through`, `select.same_surface`, `sketch.snap.hold`, `view.roll_left` and `view.roll_right`.
- `inspect.measure` accepts one `body` by name or a `bodies` list. `inspect.undercuts` checks release along a pull direction. `inspect.value_at`, `measurement.list`, `annotation.check.audit`, `annotation.graphics.read` and `canvas.check_dimensions` are also reads. Use `measurement.add`, `measurement.edit` and `measurement.delete` for saved measurements.
- `solidcraft_export` adds OpenSCAD (`format:"scad"`), GLB face numbers (`face_ids:true` writes `_FACE_ID`) and USD physics `base_frame`. OpenSCAD may approximate unsupported features with facets.
- For one STEP per BOM part, send `solidcraft_call_command {id:"file.export_parts", params:{folder:"mech/parts", name:"{component}", dry_run:true}}`. Check `files`, `skipped` and `problems`, then omit `dry_run`. The default template needs part numbers and revisions. Existing files require `overwrite:true`. Use a separate call after edits. Backplane previews the file list to guard each output before writing. Earlier batch steps could change that list.
- A desktop `file.new` or `doc.recover` over unsaved work opens beside it. The reply can identify the previous tab in `kept_open` and the new one in `document_id`. Headless sessions still replace the design. When a design is on display, Backplane starts new designs headlessly to leave the window in place. For calls routed to the desktop, it still requests a fresh tab over unsaved work for older runtimes. Explicit discards target the verified tab. Recovery copies survive rolled-back engine batches. Check `recovery_kept` after a committed batch.
- Scripts referring to the default `Move1` after `solid.move {copy:true}` must use `Copy/Move1`, an explicit name or the returned ID. Check units and rebuild warnings before replaying older scripts. CLI `eval --fail-on-warnings` makes warnings fatal. `compare` compares bodies in two saved designs. CLI `render` requires `--overwrite` to replace a PNG. Backplane uses `snapshot` and MCP screenshots.
- `solidcraft_find_commands {query:"box", fields:["id","input"]}` returns selected fields per match. The available fields are `id`, `label`, `planned`, `input`, `types` and `doc`.
- STEP XML (`.stpx`) references separate STEP files and is import-only. Keep the parts beside the assembly. The browser stages up to 200 distinct sibling files under temporary names and warns about missing parts while opening the rest. Use the desktop for subfolders. On iOS the hub serves this format so it can stage the parts.
- For STEP or IGES with the native writer, `solidcraft_export` accepts `sketch_curves:true` for visible sketches or a sketch name or list of names or IDs. Add `sketch_curves_only:true` to omit solids and leave out `bodies`.
- `solidcraft_session_checkpoint {name}` calls the engine's `checkpoint`. `solidcraft_restore_checkpoint {name}` restores that session's milestone. Restarting the session loses those milestones. `solidcraft_checkpoint` still manages Backplane's file copies.
- `solidcraft_conjure_mode {enable:true, text_only:true}` opts the current session into automatic verification without automatic images. Omit `text_only` to include images. Use `enable:false` to leave it.
- `solidcraft_capture_views` and `solidcraft_cross_section` inspect the model. `solidcraft_finalize_part {path:"mech/part.step"}` exports and verifies a STEP round trip under the same file guards as export.
- `open` accepts KiCad stackup, mask and component-body options. Screenshots can isolate, hide, fit and change opacity, camera, transparency and cosmetic threads. The export schema includes OpenUSD and robot physics options. For a render in progress, `call_command {id:"render.status", wait_s:30}` can wait up to 300 seconds.

## Code Mode

SolidCraft 0.80 exposes TypeScript through MCP `run_script`. The desktop Mech pane's **Code Mode** button and agents' `solidcraft_run_script` calls share the project's serialized session. Agents can run scripts with the pane closed. The desktop editor requires an open, local, saved design and rejects a tab switch or stale disk revision. It uses Backplane's multiline code input, so Enter inserts a line and Tab indents. Only **Run** and **Dry run** submit code.

```json
{"design":"mech/plate.sc","source":"const m = inspect.measure({summary:true}); console.log(m.body_count); m.total","dry_run":true}
```

Set `steps:false` to return only steps with problems or warnings. The command count still includes all steps. Keep deltas enabled for per-step checks. The summary includes `total.bbox` for the measured page when bounds are available. By default an error rolls back edits. An agent can opt into `rollback_on_read_error:false` to keep valid edits after a pure read fails. Backplane still reports the error and runs the normal guarded save when SolidCraft confirms it retained edits. Check `backplane.saved` before retrying. Dry runs always request rollback.

The default script limit is 120 seconds. Agents can set `timeout_ms` from 1 through 600000. A command in progress finishes before cancellation. A read-only dry run can report `rolled_back:false` with zero commands. On `rollback_refused` or a batch's `restore_error`, inspect the current design before retrying. This protects an intervening user edit.

The last expression supplies `value`, and console messages appear in `output`. A dry run holds the document lock through rollback and skips Backplane's checkpoint and autosave. A normal run keeps the edit safeguards and saves a dirty file. Use separate open, save and export tools for file operations. A rollback restores geometry and cannot undo external writes. See the [upstream guide](https://github.com/tangency-labs/solidcraft/blob/v0.80.0/skills/solidcraft-modeling/code-mode.md).

Backplane sets `SOLIDCRAFT_MCP_ALL_TOOLS=1` so the catalog includes open, save and export. Runtime changes refresh the catalog. The Web and phone viewers use the WebAssembly bundle. The native MCP runtime on the project hub runs agent scripts.

## Headless or the pane

`solidcraft::embed::control(root)` gives the control port and token of the SolidCraft running in the project's pane. With one, the
child is started `mcp --connect 127.0.0.1:PORT` (the token in `SOLIDCRAFT_CONTROL_TOKEN`, never an argument) and every call acts
on the design in the window, as SolidCraft's commands go to the tab in front. A call that opens another design than the one on show would
turn the window to it, so that work is done by a headless child and the person goes on seeing theirs. It joins the window again when both are
on the same file. Without a pane it is `mcp --headless` and works on the design's file, which the viewers follow. The mode
is checked before each call: when the pane opens or closes, the child is replaced and the answer says so. A headless child reopens
the design's file when it starts. Both get `--allow-path` for the project's design folder and the session's checkpoint folder, and
`--compact`.

In 0.80 a bare `solidcraft-cli mcp` has unrestricted file access. Backplane passes `--require-allow-path` on every launch. Discovery gets a dedicated catalog directory and rendering gets the source directory. The CLI refuses to start without a usable folder. Avoid `--allow-any-path` as it overrides folder limits. The desktop control protocol still accepts `allow_paths` on bridged requests. SolidCraft's own Assistant has separate [permissions](mechanical.md).

Headless programs stay open by default to preserve undo history. Set `BACKPLANE_SOLIDCAD_IDLE_S` to a positive number of seconds to close unused programs (1800 for 30 minutes). Zero disables idle closure.

## Around a call (`session.rs`)

| Step | What happens |
| --- | --- |
| Paths | `path`, `reference`, motion `output_path` and the parts export `folder` are made absolute from the project's design folder. |
| Snapshot | Files the call writes inside the project go through `files_write_guard`, as any project file write (the turn's snapshot; refused for a design file in review). |
| Checkpoint | Before a call that changes or replaces the design, the design's file is copied to `<home>/solidcad/<digest of the root>/<id>.sc` when its bytes differ from the newest checkpoint. The last 24 are kept. Machine-local, never in the project. |
| Budget | The hub allows 600 s for open, export, finalization and batches. Scripts get 630 s to allow time for rollback after timeout. |
| Stall | No answer inside the budget: bridged, the app is asked to `cancel` through a second server; the child is killed and replaced; headless, the design is reopened from its last save. The agent gets `{error, recovery, next}`. |
| Crash | The child ended: replaced the same way. A read is asked again of the new child; a change never is. |
| Interrupted | A changing call whose caller went away (the turn was interrupted) is said to the next caller, once. |
| Save | An edit that went through is saved at once when the design has a file, so the last save is at most one call old. |
| Digest | After a change: `inspect_design` and `measure {summary}` boiled down to bodies, volume, bounding box, failing features. |
| Look | When the geometry changed since the agent last saw it, `next` says to call `solidcraft_look`. |
| Stuck | The same tool and arguments failing three times in a row adds `stuck`: stop repeating, take another route. |

A hub on a copied log (`BACKPLANE_COPY=1`) writes no checkpoint and refuses the tools that write files.

## Provenance

The harness's ideas (a snapshot before each change, a dangling tool call resolved to an explicit error the model can act on, a
worker that outlives any one caller, parameter summaries, a render and inspect step in the loop) are common to chat-driven CAD
tools; CADAM (GPL-3.0) was read for which problems such a harness must solve. No code, text or structure was taken from it:
everything here is written from scratch in Rust against SolidCraft's documented MCP interface. The bundled `solidcraft-cad` skill
draws on SolidCraft's own agent documentation (Apache-2.0).

## Tests

From `native/host`, `../../scripts/cargo-q test --offline solidcad` runs the harness's pure functions and the session against a stand-in server (a shell script): an edit, a
stall, a crash, an interrupted caller, a repeated failure, the pane opening mid-session. The isolated pane and co-editing suites in `test/e2e/solidcraft-*-e2e.py` use the real runtime via `SOLIDCRAFT_BIN_DIR` and stand-in agents.
