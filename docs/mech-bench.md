# Mechanical load and edit benchmark

On Linux, use Python 3.10+ and uv with a test build of the hub, the matching
backplane-step2glb helper and a SolidCraft bin directory containing both programs.
Set HUB, MESHER and SC_BIN to their paths. The script declares pinned Python
dependencies. Run from the repository root.

```sh
. scripts/lib-bptmp.sh
python3 -B test/e2e/test_mech_bench.py
uv run test/e2e/mech_bench.py "$HUB" "$MESHER" "$SC_BIN" --runs 5 > "$BP_TMP/base.json"
```

For a bandwidth-limited comparison add `--mbps 20` to both commands. A loopback
relay paces actual WebSocket downloads at 20 Mbit/s with browser Origin headers.
This includes hub processing, packing and transfer to the receiver. It adds no
network latency, packet loss or TLS. MCP calls stay local. Omit the flag for
direct desktop timings. The comparison checks that both rates match.

Repeat with the candidate binaries on the same idle machine. Keep the Python
environment, fixture and build profile constant. Use the same runner revision
on both builds. For example, allow 10% extra wire bytes and 20% slower timings.

```sh
uv run test/e2e/mech_bench.py "$NEW_HUB" "$NEW_MESHER" "$NEW_SC_BIN" --runs 5 \
  --baseline "$BP_TMP/base.json" --max-wire-ratio 1.10 --min-speedup 0.8333 \
  > "$BP_TMP/candidate.json"
```

The JSON contains samples, medians and comparison failures. A gate failure exits
1. Speedup is baseline / candidate for each time, including warm loads and edits.
Use `--min-speedup 10` for a strict tenfold goal. Size ratios are candidate /
baseline for each raw and zlib byte count. Omit either threshold to report that
metric without gating. Triangle counts are informational across versions because
tessellation can change. Review geometry when they differ.

## Reading a sample

* Each trial starts a fresh loopback hub with isolated home, caches, project and
  stand-in agents. Cold means first viewer request for that file. OS page caches
  stay intact. Warm is an unwatch and immediate reopen on the same hub.
* The default input is the small tracked bracket in
  `test/files/fixtures/mesh/bracket.step`. For representative results add
  `--step FILE` to both commands with the same large self-contained STEP.
  Comparison checks its SHA-256. GLB is generated from that STEP after its
  cold and warm runs. SolidCraft MCP builds a separate parametric block with
  a cylindrical cut, saves the SC and exports the STL. Files appear only as
  needed so STEP read-ahead cannot preload the other cases.
* Load time spans the data/1 viewer.watch send to receipt of the full binary
  model on the WebSocket. GPU draw and user-interface scheduling are outside
  this interval. Each reopen must match the original mesh hash and triangle
  count. Empty, incomplete or instanced models fail this full-frame test.
* Both runs request `pack: true` as desktop and web clients do. Each sample's
  `packed` flag records whether the final frame actually used the codec.
  Older hubs can send plain meshes. Use the same script for both runs.
* `wire_bytes` counts geometry payloads including streamed parts and the final
  frame, excluding progress, RPC envelopes for watch control and transport
  headers. For the edit it counts the MCP JSON response body. `zlib_bytes`
  measures independent level-6 compression of each captured payload offline.
  It estimates compression potential, without claiming negotiated transport
  savings. Captures are limited to 512 MiB or 100,000 geometry messages per
  load and 16 MiB per MCP response. Reports omit raw assets and tool replies.
* `edit.ms` times the parameter change through the real hub MCP endpoint.
  `edited.ms` measures a new watch of the saved SC. `edit.through_reload_ms`
  includes the call and reload through model receipt. The test requires a
  changed mesh and verifies that the X maximum moved from 40 to 55 mm.

## What a viewer shows while a STEP loads

`step_levels_bench.py` times one opening as a viewer sees it: the first thing drawn, the rough picture (`level: 0`) and the finished
model, each with its triangles and the bytes sent up to then. Any build of the hub can be measured; `--levels N` asks for a rough
picture of at most N triangles, and without it the client takes no levels. `cold` is the first opening, `warm` a second one.

```sh
. scripts/lib-bptmp.sh
uv run test/e2e/step_levels_bench.py "$HUB" "$MESHER" part.step assembly.step --runs 3 --levels 260000 --mbps 20
```
