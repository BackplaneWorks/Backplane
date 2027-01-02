# backplane-sexcrandr (SexyRendr) third-party notices

`backplane-sexcrandr` (Backplane's native GPU PCB studio renderer, source in
`native/sexcrandr_wgpu` and `native/sexcrandr`) ships with the following
third-party components:

| Component | Version | Licence | Text here |
|---|---|---|---|
| wgpu-native (https://github.com/gfx-rs/wgpu-native) | 29.0.1.1 | Apache-2.0 or MIT | `LICENSE-APACHE` |
| Intel Open Image Denoise (OIDN), oneTBB, and DPC++/UR runtimes (https://github.com/RenderKit/oidn; linux-x64, darwin-arm64, windows-x64) | 2.5.1 | Apache-2.0 and bundled third-party notices | `LICENSE-APACHE`, `oidn-third-party-programs.txt`, `oidn-third-party-programs-oneTBB.txt`, `oidn-third-party-programs-DPCPP.txt` |
| SDL2 (https://github.com/libsdl-org/SDL) | 2.32.10 | zlib | `SDL2-LICENSE.txt` |
| Dear ImGui (https://github.com/ocornut/imgui) | vendored | MIT | `imgui-LICENSE.txt` |
| nlohmann/json (https://github.com/nlohmann/json) | 3.11.3 | MIT | `nlohmann-json-LICENSE.txt` |
| cgltf (https://github.com/jkuhlmann/cgltf) | 1.15 | MIT | `cgltf-LICENSE.txt` |
| stb (`stb_image.h`, `stb_image_write.h`, https://github.com/nothings/stb) | vendored | MIT or Public Domain (Unlicense) | `stb-LICENSE.txt` |
| Roboto and Roboto Mono fonts (`sexcrandr-assets/fonts/`, Copyright 2011 The Roboto Project Authors / Copyright 2015 The Roboto Mono Project Authors) | vendored | SIL OFL-1.1 | `OFL-1.1.txt` |
| Poly Haven studio & environmental HDRIs (`sexcrandr-assets/hdris/`, `native/sexcrandr/assets_src/hdris/manifest.txt`) | pinned | CC0-1.0 | Public Domain |

Backplane modified the bundled OpenImageDenoise_core library by zeroing unused neural network weights, removing the original Windows signature and re-signing the macOS copy.
