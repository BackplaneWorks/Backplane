---
name: blender-render
description: "Cycles product shots of PCBs and mechanical parts with blender_* tools, hardware finishes, and studio lighting."
---

# Hardware Product Photography (`blender_*`)

Presentation only—edit geometry in KiCad/SolidCraft. Prefer `sexcrandr` for fast PCB-only renders unless custom Blender staging, assemblies, or materials are needed. Keep outputs outside fabrication folders.

- **Runtime:** `blender_runtime {}` checks availability without starting a worker (`auto` prefers system 4.5+, else managed LTS). Explain download & get consent before `{"action":"install","consent":true}`. Switch globally via `{"action":"select","runtime":"managed"|"system"|"auto"}`. Never open a newer scene in older Blender (use a new scene). `blender_status` starts worker & reports GPU/CPU; `blender_library` is offline (sRGB hex, metallic, roughness, texture µm).
- **Scenes:** reuse one short unique `scene` name (imports append; persists across restarts). Never re-import unchanged STEP/GLB—inspect before retrying disconnected calls.
- **Import & units:** STL/OBJ mm Z-up; GLTF/GLB m Y-up (override if needed); STEP via Backplane mesher; WRL KiCad units. Verify returned dims. KiCad GLB: export pads, tracks, zones, soldermask, silkscreen, 3D models; check log for missing models (layer names drive auto-materials; component finishes are color estimates).
- **Missing refs:** pass `expect_refs` (space-separated), check `missing_refs`. Mount missing STEP at KiCad origin (`x_mm`, `y_mm` Y-down, `rotation_deg`, `side`, `lift_mm` outward from FR-4); verify seating plane & pin orientation:
  `blender_import {"scene":"a","path":"board.glb","expect_refs":"J1 U1"}`
  `blender_import {"scene":"a","path":"sock.step","reference":"J1","x_mm":25,"y_mm":18,"rotation_deg":90,"side":"top","lift_mm":0.05,"expect_refs":"J1 U1"}`
  `blender_render {"scene":"a","stage":"macro","view":"macro","focus":"J1 *","context":2,"path":"detail.png"}` (`focus` glob crops; `context` widens; omit for full assembly).
- **Stages/views & sequence:** `studio` (neutral), `dark` (contrast), `rim` (anodized Al), `grid` (5 mm), `macro` (close, full part), `top`/`bottom`, `turntable` (radians). `.mp4` = 24 fps orbit (even dims, 24 frames, preview first). Typical sequence: `blender_import` (with `"mask":"mask_green"` or `"material":"6061_clear","stage":"rim"`) → `blender_inspect` → preview `blender_render` → `blender_stage {"scene","stage":"dark","view":"hero_iso"}` / `blender_material {"scene","target","material"}` → final `blender_render`.
- **Materials:** case-sensitive mesh globs replace **all** slots unless `material_match` (e.g. `"BP tin"`) is set. Avoid `"*"` on assembled boards. Use `mask_green|black|white|blue|red|purple` on `*soldermask*`. Swatches: `blender_swatches {"scene":"finishes"}` (fresh scene) → `blender_render {"scene":"finishes","view":"top","width":2048,"height":2048,"path":"finishes.png"}` (editable text).
- **Lean loop:** iterate at preview (`1200x750`, 14 spp, denoised Cycles) until clearances, markings, highlights, and parts pass; then `quality: "final"` (`1920x1200`, 256 spp; raise if noisy). Prefer `.jpg` for opaque finals to cut wire/repo size. New filename/render (subdirs auto-created); write absolute path on its own line.
- **Advanced:** `blender_exec` (trusted code only, unsandboxed Python, JSON `result`; exceptions roll back scene, not files/side effects; `keep_camera: true` preserves custom camera). `blender_open` only when asked (separate `.blend` snapshot; keep external textures accessible).
