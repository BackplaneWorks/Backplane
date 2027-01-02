# Third-party notices

Backplane itself is MIT-licensed (`LICENSE`, here). This folder holds the
notices for everything else in this archive, one folder per component.
`scripts/licenses.sh` in Backplane's repository builds it for each release
(release.yml), and a release that lacks any file listed below is refused.

| Folder | What | Where it is in the archive | Licence |
|---|---|---|---|
| `rust/` | The Rust crates compiled into each program: `hub.txt` (backplane-hub, bp-sh), `client.txt` (backplane-gpui), `guard.txt` (backplane), `voice.txt` (backplane-voice). Made at release time by cargo-about for this platform | the programs | MIT, Apache-2.0, BSD and others, each text in full |
| `altiumsharp/` | AltiumSharp's pad record template and footprint record layouts, ported into the hub's Altium writer (`NOTICE.md`) | backplane-hub | Apache-2.0 |
| `kicad-blood/` | Backplane-eCAD, the built-in KiCad-compatible editor, checks and exports (`LICENSE`, `LICENSE.README` for the work it builds on, `REVISION` for the commit of its source). Boards and schematics made with it are not covered by its licence | kicad-blood/, and its editor compiled into backplane-gpui | GPL-3.0-or-later |
| in `kicad-blood/share/kicad/` | KiCad's stock symbols, footprints and templates, with their licences, KiCad's exception for designs made with them, and their source commits beside them | kicad-blood/share/kicad | CC-BY-SA-4.0 with KiCad's exception |
| `gpui/` | gpui 0.2.2 by Zed Industries, vendored with the changes in `PATCH.md` | backplane-gpui | Apache-2.0 |
| `bun/` | The Bun runtime, with JavaScriptCore/WebKit and tinycc, in the program built with `bun build --compile` | backplane-browser | MIT; LGPL-2 and LGPL-2.1 (see `NOTICE.md`) |
| `playwright-core/` | Playwright's core library, bundled into the Browser tab's helper | backplane-browser | Apache-2.0 |
| `step2glb/` | Open CASCADE Technology 7.9.2, linked statically into the STEP mesher (`NOTICE.md`: its source and how to relink) | backplane-step2glb | LGPL-2.1 with Open CASCADE's exception |
| `sexcrandr/` | SexyRendr's runtime and libraries: wgpu-native 29.0.1.1, Intel Open Image Denoise 2.5.1 + oneTBB (x64 & macOS arm64), SDL2 2.32.10, Dear ImGui, nlohmann/json, cgltf, stb, Roboto/Roboto Mono fonts, Poly Haven CC0 HDRIs | backplane-sexcrandr, sexcrandr-lib/ (or adjacent DLLs on Windows), sexcrandr-assets/ | Apache-2.0, MIT, zlib, OFL-1.1, CC0-1.0 |
| `jemalloc/` | jemalloc 5.3.0, the memory allocator, compiled in through the tikv-jemalloc-sys crate. Linux x64 only | backplane-hub | BSD-2-Clause |
| `cef/` | Chromium Embedded Framework (`LICENSE.txt`) and Chromium's own credits for every library it carries (`CREDITS.html`). Linux only | libcef.so and its files | BSD-3-Clause; Chromium's are listed in `CREDITS.html` |
| `7zip/` | 7-Zip 25.01's `7zr.exe`, unchanged, which Backplane-Setup.exe unpacks the release with (source: https://github.com/ip7z/7zip/releases/tag/25.01). Windows only | Backplane-Setup.exe | LGPL-2.1-or-later, parts BSD-2-Clause and BSD-3-Clause (see `License.txt`) |
| `silero-vad/` | Silero VAD, the model dictation finds speech with | silero_vad.onnx | MIT |
| `voice-engine/` | Dictation's local engine (sherpa-onnx, ONNX Runtime, the Parakeet models): downloaded when you turn it on, not shipped | not in the archive | Apache-2.0, MIT, CC-BY-4.0 |
| `fonts/` | JetBrains Mono (`OFL.txt`), Spleen (`SPLEEN-LICENSE`) | assets/fonts, and compiled into backplane-gpui | OFL-1.1, BSD-2-Clause |
| `fonts/noto-sans-cjk-jp/` | Noto Sans CJK JP, subset to JIS X 0208 and the catalog's Japanese (`OFL.txt`, `SOURCE.txt`) | assets/fonts/noto-sans-cjk-jp, compiled into the Linux backplane-gpui | OFL-1.1 |
| `fonts/dinish/` | DINish (`OFL.txt`, `SOURCE.txt`), the Studio editor interface's headings | assets/fonts/dinish, compiled into backplane-gpui | OFL-1.1 |
| `fonts/roboto/` | Roboto, static weights (`OFL.txt`, `SOURCE.txt`), the Studio editor interface's text | assets/fonts/roboto, compiled into backplane-gpui | OFL-1.1 |
| `fonts/strokefont-cjk/` | The CJK ideographs of KiCad's newstroke stroke font, drawn from Source Han Sans by Lingdong Huang's code (`strokefont_cjk.LICENSE`): Chinese and Japanese text on Altium and KiCad sheets and boards | compiled into backplane-hub | OFL-1.1, MIT |
| `icons/` | Lucide's icons (`lucide-LICENSE`), drawn from assets/icons.json; simple-icons' provider marks (`simple-icons.md`) | assets/icons.json, assets/providers | ISC (and MIT for the Feather icons); CC0-1.0 |

Settings → About in the desktop client shows where this folder is on your machine.
