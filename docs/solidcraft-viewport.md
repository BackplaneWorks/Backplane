# SolidCraft CPU viewport patch

[The patch](../deploy/solidcraft/viewport.patch) targets [SolidCraft v0.79.0](https://github.com/tangency-labs/solidcraft/tree/5aa5a2321c2b3c37799ce69174d7ccbf438618ff). Backplane's downloaded binaries remain unchanged. The patch needs a rebuilt SolidCraft runtime to affect snapshots and CPU-rendered thumbnails.

- Close views can project entire edges outside the picture. Intersecting each segment's sample range with the padded viewport skips invisible work while keeping the original depth samples and blending order.
- For meshes with more than 16 triangles and more than 16 paint entries, a sparse index replaces a linear search per triangle. The first matching paint wins. Small palettes retain linear lookup. Visibility passes skip paint lookup.

## Reproduce

Use a clean, disposable upstream v0.79.0 checkout with its pinned Rust toolchain. Set `BACKPLANE` to the checkout containing this patch. The commands below keep the timing probes in both builds and use the original renderer first. The second build includes the two new regression tests.

```sh
set -eu
patch_file="$BACKPLANE/deploy/solidcraft/viewport.patch"
source_file=crates/viewport/src/raster.rs
export SC_VIEW_STL="$PWD/tests/oracle/42-overlapping-patterns/reference.stl"
git apply --check "$patch_file"
git apply "$patch_file"
python3 - <<'PY'
from pathlib import Path
import subprocess
src = Path("crates/viewport/src/raster.rs")
base = subprocess.check_output(["git", "show", "HEAD:" + str(src)], text=True)
patched = src.read_text()
marker = "    /// A square panel facing"
start = patched.index('    #[test]\n    #[ignore = "timing')
src.write_text(base.replace(marker, patched[start:patched.index(marker)] + marker, 1))
PY
probe() {
    cargo test --locked --release -p solidcraft-viewport --lib view_timing -- --ignored --nocapture --test-threads=1
}
probe
git restore -- "$source_file"
git apply "$patch_file"
cargo test --locked --release -p solidcraft-viewport --lib
probe
cargo build --locked --release -p solidcraft-cli
```

Each probe warms up once and reports the median of seven 320 × 240 RGBA renders. Compare checksums across builds. The oracle probe draws a close top view of the upstream overlapping-patterns STL as triangle outlines. The synthetic probes exercise 25,600 painted squares and 1,001 long lines. Timing excludes file I/O, model evaluation, mesh generation and PNG encoding. It measures CPU rendering only.

## Measured rendering time

An isolated release build compiled the original and patched rasterizers side by side in the viewport crate, with one test thread. All 164 tests passed, including both versions of the raster tests. The harness compared the full RGBA buffers byte for byte across versions outside the timed loop. All three matched.

| Scene | Original median | Patched median | Speedup | RGBA checksum |
| --- | ---: | ---: | ---: | --- |
| 7,868-triangle STL wireframe | 150.04 ms | 7.60 ms | 19.7× | `14716dde98e3b400` |
| Painted squares | 518.69 ms | 18.34 ms | 28.3× | `82b8a46615c77970` |
| Long lines | 48.46 ms | 7.09 ms | 6.8× | `b5389e8d76380540` |

The commands above run the probes in separate builds so they can be repeated without the isolated harness. The timings do not establish a speedup for opening a document, editing a parameter, or drawing in the GPU viewport.
