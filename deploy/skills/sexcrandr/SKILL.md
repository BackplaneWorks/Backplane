---
name: sexcrandr
description: "Photoreal Cycles-grade PCB renders and interactive native 3D viewer (SexyRendr). Use for sexy renders, marketing renders, photoreal PCB shots, studio board photos, or close-ups."
---

# SexyRendr (`sexcrandr`)

Native `wgpu` (Metal/Vulkan/D3D12) + ImGui PCB renderer: `pathtrace` (default, GPU BVH2 4-bounce MIS + OIDN v2.5.1, 32 spp, Cycles-matched) and `deferred` (60+ FPS rasterizer, 64 spp; settles to pathtrace in companion window). Auto-synthesizes FR4 weave, beveled copper, silkscreen, solder fillets, procedural 3D fallbacks, z-fighting fix, DoF, AgX tonemapping.

## Rules & Lean Defaults
1. **Call `sexcrandr_render` directly**—no manual `kicad-cli` exports, DRC, or 3D symlinks; it auto-exports, caches the scene, and adds procedural fallbacks (avoids redundant STEP/GLB files).
2. **Keep default dark studio** (`studio: "dark"`, `mode: "pathtrace"`, `mat: true`, omit `hdri`/`exposure`, `dof: true`) for hero/closeup shots; `mat: false` only for plain obsidian tabletop.
3. **Keep `dof: true` and default `exposure`** on hero/closeup (`fstop: 22` if tall parts soften foreground); disable DoF or set `ortho: true` only for flat technical docs.
4. **Alternate `hdri`** (`machine_shop_02`, `studio_small_09`, `aerodynamics_workshop`, `venice_sunset`, etc.) or `studio: "light"` only when requested.
5. **Pass `watermark: true`** on presentation renders unless unwatermarked plates are requested.
6. **Stay lean:** keep default `1920x1080` @ `32` spp unless print/4K (`3840x2160`, up to `256` spp) is requested—minimizes render time and PNG wire size.

## Tools & Workflow
- `sexcrandr_status`: probe `backplane-sexcrandr`, GPU backend, `kicad-cli`, modes, shots, HDRIs.
- `sexcrandr_render`: studio PNG of `.kicad_pcb` (auto-detects if `pcb` omitted). Shots: `hero` (default 3/4), `closeup`, `corner`, `edge`, `top`, `bottom`, `front`, `back`, `left`, `right`.
- `sexcrandr_open`: detached interactive window (60 FPS orbit + live pathtrace settle).

Workflow: `sexcrandr_render {"shot":"hero","width":1920,"height":1080,"watermark":true}` (optionally `closeup`/`edge`), inspect PNGs, present.
