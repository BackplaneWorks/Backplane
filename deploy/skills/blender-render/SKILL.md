---
name: blender-render
description: Render product shots of PCBs and mechanical parts in Cycles with blender_* tools, hardware finishes and studio lighting. Inspect, preview, refine and hand off a Blender scene.
---

# Hardware product photography

Use Blender for presentation. Continue editing source geometry in KiCad or SolidCraft.
Read the model from the current project. Keep render output outside fabrication folders.

- Call `blender_runtime {}` to check availability without launching a worker. Auto prefers a system Blender 4.5+ and falls back to the managed LTS. If needed, explain the large download and get permission before `blender_runtime {"action":"install","consent":true}`. To switch use `{"action":"select","runtime":"managed"}`, "system" or "auto". These settings apply across projects. Avoid opening a newer scene with an older Blender. Use a new scene when changing versions.
- `blender_status` starts a headless worker and reports selected GPU or CPU. `blender_library` works offline even without Blender. Its material rows give sRGB hex, metallic, roughness and texture size in micrometres.
- Choose a short unique scene name and reuse it on every call. Imports append. Scenes persist across restarts. Inspect before retrying a disconnected request.
- For KiCad, export GLB with pads, tracks, zones, soldermask, silkscreen and substituted component models. Check the export log for missing models. KiCad layer names drive automatic assignments. Component finishes are estimates from imported colours. Inspect the result before presenting it.
- Import STL and OBJ in mm and Z up, standard GLTF in metres and Y up. Override units when needed. STEP uses Backplane's mesher. WRL uses KiCad model units. Check the returned dimensions against the design.

For a complete material chart use `blender_swatches {"scene":"finishes"}` in a fresh scene and then `blender_render {"scene":"finishes","view":"top","width":2048,"height":2048,"path":"finishes.png"}`. The labels are editable text.

## Missing models and details

Include `expect_refs` as a space-separated list on import and examine `missing_refs`. For a KiCad GLB exported at the absolute origin, mount a missing STEP using its footprint position and rotation. Example with the footprint at X 25 mm, Y 18 mm follows.

```
blender_import {"scene":"adapter","path":"board.glb","expect_refs":"J1 U1"}
blender_import {"scene":"adapter","path":"socket.step","reference":"J1","x_mm":25,"y_mm":18,"rotation_deg":90,"side":"top","lift_mm":0.05,"expect_refs":"J1 U1"}
blender_render {"scene":"adapter","stage":"macro","view":"macro","focus":"J1 *","context":2,"path":"detail.png"}
```

Use the original KiCad position in mm with Y down. Lift is measured outwards from the FR-4 surface. Check the model's local seating plane and pin orientation against the footprint. A focus glob intentionally crops the surrounding assembly, and context enlarges the frame around the selection. Omit focus to keep the whole assembly visible.

## Example

```
blender_import {"scene":"adapter","path":"board.glb","mask":"mask_green"}
blender_inspect {"scene":"adapter"}
blender_render {"scene":"adapter","path":"proof.png"}
blender_stage {"scene":"adapter","stage":"dark","view":"hero_iso"}
blender_render {"scene":"adapter","path":"product.png","quality":"final"}
blender_import {"scene":"case","path":"mech/body.step","material":"6061_clear","stage":"rim"}
blender_material {"scene":"case","target":"*","material":"6061_olive"}
blender_render {"scene":"case","path":"case.jpg","quality":"final"}
```

Open each preview and check edge clearance, markings, highlights and missing parts. Show the returned absolute image path on its own line. Use a new filename for each render. Missing project subdirectories are created automatically. Preview defaults to 1200 × 750 at 14 samples. Final uses 1920 × 1200 at 256 samples. Both use denoised Cycles. If noise persists increase samples.

- Use studio for neutral colour, dark for contrast, rim for anodized aluminium, grid for engineering views (5 mm), macro for close lighting. Top and bottom show layer detail. Turntable takes angle in radians for a single frame. A .mp4 render makes a full orbit at 24 fps with an automatic camera. Start with even dimensions and 24 frames at preview quality. Macro keeps the entire part in frame.
- Target mesh names with case-sensitive globs. A material replaces **every** slot of matching objects by default. To keep other finishes intact pass a material name glob such as `"material_match":"BP tin"`. Avoid "*" on an assembled board. Use mask_green, mask_black, mask_white, mask_blue, mask_red or mask_purple on *soldermask*.
- For custom rigs use blender_exec only with trusted code. This runs unsandboxed Python with local user permissions. Set result to JSON-compatible data. An exception discards scene changes and returns a traceback. Files and other external effects cannot be rolled back. Set keep_camera true to render a custom camera without restaging.
- Only when requested, use blender_open with a new .blend path. It opens a separate editable snapshot in Blender. GUI changes stay in that copy. Keep external textures accessible.
