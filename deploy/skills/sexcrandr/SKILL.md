---
name: sexcrandr
description: Photoreal Cycles-grade PCB renders and interactive native 3D studio viewer (SexyRendr). Use when the user asks for sexy renders, SexyRendr, sexcrandr, photoreal PCB shots, marketing renders, studio board photos, or close-up PCB renders.
---

# SexyRendr (`sexcrandr`)

Native `wgpu-native` (Metal on macOS, Vulkan on Linux, D3D12 on Windows) + Dear ImGui photoreal PCB studio renderer featuring:
- **GPU Compute BVH2 4-Bounce MIS Path Tracer + OIDN v2.5.1** (`mode: "pathtrace"`, default) — matches Blender 5 Cycles (`31.75 dB PSNR / 0.9593 SSIM`) at **13–78× faster** render speeds (~0.55 s on Apple Silicon Metal, ~3.3 s on Intel Arc Vulkan) with real multi-softbox area shadows, true component-to-component and board clearcoat reflections, and multi-bounce diffuse GI.
- **Ultra-Fast Deferred PBR Mode** (`mode: "deferred"`) — 60+ FPS interactive orbiting that automatically settles into live progressive path tracing in the companion window.
- **Universal PCB Realism:** organic FR4 7628 fiberglass weave, micro-beveled copper traces, raised silkscreen, reflowed solder fillets, chamfered procedural 3D fallback components for missing footprints, automatic coplanar z-fighting elimination, physical bokeh DoF, and exact Blender 5 AgX Medium High Contrast tonemapping.

## Important Rules for Best Results

1. **Call `sexcrandr_render` directly — ZERO manual `kicad-cli` exports, DRC runs, or 3D model symlinks are needed.** `sexcrandr_render` automatically exports layers, synthesizes PBR textures, generates procedural 3D fallbacks for any unpopulated footprints, adds reflowed solder fillets, and caches the scene.
2. **Keep the default calibrated dark studio (`studio: "dark"`, `mode: "pathtrace"`, `mat: true`, omit `hdri`, omit `exposure`, keep `dof: true`)** for your primary hero and close-up renders! The default dark studio (`hdri: ""`) engages our Cycles-matched 4-softbox studio rig + negative-fill gobos and sleek matte-black metric cutting mat tabletop (pass `mat: false` only if the user asks for a plain dark obsidian tabletop without the cutting mat).
3. **Never disable `dof` or raise `exposure` on hero/closeup shots** unless the user specifically asks for flat/orthographic technical documentation (`ortho: true` for flat top/bottom views). If the foreground is slightly soft on a tall capacitor, try `fstop: 22` rather than turning DoF off.
4. **Only pass an alternate `hdri` (`machine_shop_02`, `studio_small_09`, `aerodynamics_workshop`, `venice_sunset`, etc.) or `studio: "light"`** when the user specifically asks for an environmental/alternate lighting mood or a white product backdrop.
5. **Use `watermark: true`** on presentation renders unless the user asks for clean unwatermarked plates.

## Tools

- **`sexcrandr_status`**: Probe native `backplane-sexcrandr`, GPU backend/engine (`wgpu`), `kicad-cli`, and available modes/shots/HDRIs.
- **`sexcrandr_render`**: Render a Cycles-grade studio PNG still of a `.kicad_pcb` (auto-detects the project's PCB if `pcb` is omitted).
  - **Modes**: `pathtrace` (default — GPU 4-bounce MIS path tracer + OIDN v2.5.1, default `32` spp), `deferred` (fast studio rasterizer, default `64` spp).
  - **Shots**: `hero` (default 3/4), `closeup` (macro), `corner`, `edge` (low grazing), `top`, `bottom`, `front`, `back`, `left`, `right`.
  - **Resolution & quality**: default `1920x1080` at `32` spp path-traced + OIDN (~0.6–4 s on GPU); supports up to `3840x2160` (4K) and `256` spp.
- **`sexcrandr_open`**: Launch the interactive **SexyRendr** companion OS window detached on the board (60 FPS realtime orbit + live progressive path-traced settle).

## Recommended One-Shot Workflow

1. Call `sexcrandr_render` with `{ "shot": "hero", "width": 1920, "height": 1080, "watermark": true }` (keep defaults for `mode`, `studio`, `hdri`, `dof`, `exposure`).
2. Optionally render `{ "shot": "closeup", "width": 1920, "height": 1080, "watermark": true }` and/or `{ "shot": "edge", "width": 1920, "height": 1080, "watermark": true }`.
3. Inspect the rendered PNGs and present them to the user.
