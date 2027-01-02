# backplane-sexcrandr (SexyRendr)

Photorealistic PCB renderer and interactive 3D viewer for Backplane. Built on `wgpu-native`, with Intel Open Image Denoise (OIDN) for denoising and Dear ImGui for the UI.

| | |
| --- | --- |
| ![Jetson AGX Thor Baseboard — 64 spp path traced](media/jetson-thor-hero.jpg) | ![Isolated USB Hub macro close-up — 64 spp path traced](media/usb-hub-closeup.jpg) |
| ![CM5 Minima — 64 spp path traced](media/cm5-minima-hero.jpg) | ![Isolated USB Hub — Studio Small 09 HDRI](media/usb-hub-hdri.jpg) |

```sh
scripts/build-sexcrandr.sh                                    # -> dist/backplane-sexcrandr(.exe) + assets, libs, py
scripts/build-sexcrandr.sh --dev-cache                        # source-matched Linux bundle for opt-in dev installs
(cd native/host && ../../scripts/cargo-q test --offline sexcrandr)
```

## PCB panes

Choose **3D** or **Split** for a PCB. The regular interactive 3D view opens. Where the hub has the renderer, a row above it offers **Regular 3D** and **SexyRendr**; the choice is kept on the device (`board_3d` in the desktop's local settings, `bp.board3d` in the browser). While SexyRendr prepares a board or renders, the regular view or the previous picture stays and the row shows the progress with **Cancel**. Cancelling the desktop's scene preparation ends its processes on the hub.

The desktop and the hub look for the program and its assets by one rule (`native/host/crates/bp-plat/src/sexcrandr.rs`): `BACKPLANE_SEXCRANDR`, beside the running program, `<hub home>/sexcrandr`, then `PATH`.

On X11 and Windows the desktop launches the local companion with `BACKPLANE_SEXCRANDR_EMBED=1`. It starts hidden and borderless. Once the pane adopts the window, the desktop writes `1` on stdin to show the scene and `0` to suspend it. Pop out and Dock back move the same child between viewer windows.

Web, remote hub connections and desktops without native embedding use the hub’s headless capture API. Use the camera control to change views, then save the PNG. On Web, scroll to zoom, drag to pan and double-click to fit. **Render PNG** on desktop requests a high-resolution capture. STEP files keep their mechanical viewer.

## How it works

Rendering a board takes two steps.

**Scene prep** (`deploy/sexcrandr/cli.py`) is run by the hub and cached by content digest under `<project>/.kicad-mcp/sexcrandr/<digest>/`. It exports board and component GLBs through `kicad-cli`, generates PBR maps for soldermask, copper, FR4 weave and silkscreen, builds fallback models for footprints that have none, adds solder fillets and SMD markings, and writes `scene.json`. Progress goes to stderr as `SEXCRANDR_STAGE:<step>/<total>:<message>` lines for the hub to report during a capture.

**The renderer** (`native/sexcrandr_wgpu/`) has two modes:

- **Realtime:** deferred PBR with PCSS shadows, SSR, and either a 4-softbox studio or an HDRI. Used while the camera is moving.
- **Path traced:** a compute-shader path tracer (SAH BVH2, 4 bounces, MIS) denoised by OIDN with albedo and normal AOVs, plus depth of field and Blender's AgX Medium High Contrast tonemap. Used for `--pathtrace` renders and when the interactive view sits idle.

## Platforms

| Platform | GPU backend | OIDN device |
| --- | --- | --- |
| macOS arm64 | Metal | Metal GPU |
| Windows x64 | D3D12 | HIP / CUDA / SYCL / CPU |
| Linux x64 | Vulkan | CPU / SYCL / CUDA / HIP |

On Linux, the PNG save dialog needs `zenity` or `kdialog`.

## Building

`scripts/build-sexcrandr.sh` runs on macOS, Linux, and Windows (MSVC with Git Bash or MSYS2). It downloads its dependencies, checks their SHA-256, and caches them in `~/.cache/backplane/sexcrandr-deps/`:

- `wgpu-native` v29.0.1.1
- OIDN v2.5.1
- 13 Poly Haven CC0 HDRIs, listed in [`../sexcrandr/assets_src/hdris/manifest.txt`](../sexcrandr/assets_src/hdris/manifest.txt)

Environment overrides:

| Variable | Effect |
| --- | --- |
| `WGPU_ROOT` | Use a local `wgpu-native` SDK |
| `OIDN_ROOT` | Use a local OIDN SDK |
| `SEXCRANDR_NO_OIDN=1` | Build without OIDN |
| `HDRIS_DIR` | Use a local directory holding the 13 `.hdr` files |
| `SDL2_ROOT` | Use a local SDL2 dev kit (mainly for Windows) |

Output:

```text
dist/
  backplane-sexcrandr(.exe)
  sexcrandr-assets/          # ui_schema.json, mat_logo.png, fonts/, shaders/*.wgsl, hdris/*.hdr
  sexcrandr-lib/             # libwgpu_native + libOpenImageDenoise (on Windows the DLLs sit beside the .exe)
  sexcrandr-py/              # scene prep and watermark CLI
```

## CLI

```text
backplane-sexcrandr --scene <scene.json> [options]

Interactive (default):
  --shot <hero|closeup|corner|edge|top|bottom|front|back|left|right>
  --studio <dark|light|kicad|transparent>
  --hdri <name>              # bundled HDRI stem, or empty for the 4-softbox studio
  --width <px> --height <px> # window size (default 1600x1000)
  --no-mat                   # plain dark slate instead of the cutting mat
  --assets <dir>             # override sexcrandr-assets directory
  --shaders <dir>            # override WGSL shaders directory

Headless PNG capture:
  --headless --out <file.png>
  --pathtrace                # path trace instead of deferred
  --oidn                     # denoise before tonemapping
  --samples <1..256>         # sample count (default 32 path traced, 64 deferred)
  --ortho                    # orthographic projection (disables DoF)
  --no-dof                   # disable depth of field
  --fstop <1.4..64>          # aperture f-number
  --focus-offset <mm>        # focus nudge in mm
  --exposure <EV>            # exposure compensation
  --yaw <deg> --pitch <deg>  # camera orbit angles
```

## Controls

| Input | Action |
| --- | --- |
| LMB drag | Orbit |
| RMB / MMB / Shift+LMB drag | Pan |
| Wheel | Zoom |
| `F` | Fit board |
| `R` | Rotate 90° |
| `B` | Flip top/bottom |
| `I` | Inspector |
| `H` | HUD |
| `T` | Turntable |
| `1`–`5` | Shot presets |

The toolbar covers projection and shots, lighting and HDRIs, layer visibility, quality, and export. The inspector has three tabs:

- **Light:** environment and key light, exposure, AO, sample target
- **Surface:** soldermask preset and tint, copper relief, clearcoat, roughness, lens settings
- **Inspect:** component search, X/Y/Z cutaways, ruler, PNG export options

The UI layout is defined in [`../sexcrandr/assets_src/ui_schema.json`](../sexcrandr/assets_src/ui_schema.json).

## Backplane integration

The host exposes three MCP tools:

| Tool | What it does | Capability |
| --- | --- | --- |
| `sexcrandr_status` | Reports the binary, GPU API, `kicad-cli`, and available shots and HDRIs | `BoardsRead` |
| `sexcrandr_render` | Prepares the board if needed and renders a PNG, optionally watermarked | `BoardsWrite` |
| `sexcrandr_open` | Opens the interactive window on the active PCB | `ToolsShellExec` |

Agents get usage instructions from [`deploy/skills/sexcrandr/SKILL.md`](../../deploy/skills/sexcrandr/SKILL.md).

## Layout

| Path | Contents |
| --- | --- |
| `native/sexcrandr_wgpu/` | Renderer and WGSL shaders |
| `native/sexcrandr/` | Shared ImGui UI, macOS window styling, asset sources, `third_party/` |
| `deploy/sexcrandr/` | Python scene prep and watermark CLI |
| `deploy/skills/sexcrandr/SKILL.md` | Agent skill |
| `native/host/src/agents/sexcrandr/` | MCP tool handlers and prep runner |
| `native/gpui/src/viewers/studio.rs` | Embedded child and desktop capture controls |
| `web/src/viewers/sexcrandr.ts` | Web capture controls |
| `scripts/build-sexcrandr.sh` | Build script |