# dev-profile: developer-only extreme profiling

For developers only. A compile-time Cargo feature, `dev-profile`, off by default in `native/host` and `native/gpui`, never in a nightly or release.
Built without it, the profiler crate (`native/host/crates/bp-prof`) is not even compiled in, and every hook is an empty macro.

## Turn it on (your own build)

```sh
BACKPLANE_DEV_PROFILE=1 scripts/dev-build.sh          # hub + window with dev-profile, published to your dev channel
BACKPLANE_DEV_PROFILE=1 scripts/main-build.sh         # the auto-builder, same
cd native/host && cargo build --features dev-profile  # by hand (the window: cd native/gpui && cargo build --features cef,dev-profile)
```

For a before/after comparison use `--profile fast` on both sides (`../../scripts/cargo-q test --profile fast --features dev-profile --bin backplane-hub`), not `--release`: a release build of the hub takes over 21 GB and runs alone (`scripts/lib-buildmem.sh`). Fast is opt-level 1 for our own code, so compare only fast with fast; take `--release` when the absolute time is the question.

The build is tagged with its commit (`BACKPLANE_COMMIT`) and whether the tree had uncommitted changes (`BACKPLANE_DEV_DIRTY`).
At start the hub says `dev-profile: ON (...)` on stderr.

## Read it

```sh
backplane-hub dev-profile report [--home DIR] [--top 25] [--traces 8] [--app hub|gpui] [--prefix rpc.] [--commit SHA] [--json]
backplane-hub dev-profile diff   [--home DIR] [--base SHA] [--head SHA] [--min-samples 30] [--rel 0.10] [--abs-ms 0.25] [--fail-on-regress] [--json]
backplane-hub dev-profile commits | path
```

`DIR` defaults to `$BACKPLANE_HOME`. In the window: **Ctrl+Alt+P** (or the palette's *Dev profiler HUD*) shows the HUD, top right of the thread: frame
p50/p95/p99/max, jank, the per-frame split, the top spans of the last 5 s, what triggered repaints and at what rate, the slowest
input-to-paint, and the hub's top RPCs (`dev.profile.report`, asked every 2 s while the HUD is up).

The web client: `cd web && bun build.ts --dev-profile` (dev-build.sh does it with `BACKPLANE_DEV_PROFILE=1`) writes `web/dist-dev-profile/` (git-ignored,
never `web/dist`); a dev-profile hub serves its assets from there (or `BACKPLANE_DEV_WEB_DIST`). It measures each RPC's round trip (`rpc.<method>`),
each animation frame (`frame`, `frame.jank16/50`), long tasks and each hub frame's handling (`ws.frame`), and posts them every 10 s
(`dev.profile.web`) to `<home>/dev-profile/web.jsonl`. Every other web build defines `__BP_DEV_PROFILE__` false: the minifier drops the
profiler, and build.ts refuses a production bundle that still holds its marker.

## What is measured (all real wall-clock spans)

| Where | Spans |
| --- | --- |
| hub RPCs | `rpc.<method>` for every request (`view.update`, `mentions.list`, `thread.*`, `kicad.*`...), a trace root with its nested children |
| hub locks | `lock.wait.<l>` and `lock.hold.<l>` for `model.read`/`model.write`, `state.read`/`state.write` (the policies, pebble's index included), `agents.world`, `bots.world`, `store.idx.read`/`store.idx.write`/`store.write` |
| hub presenter | `present.view` (carried into the blocking pool under its RPC), `present.recent` (its parts: `.setup`, `.mirrors`, `.marks`, `.scan`, `.join`, then after `present.unified` `.release`, `.warm`, `.drop`), `present.unified`, `present.sidebar.{prepare,plan,rows}`, `present.timeline`, `present.settings`, `present.settings.focus`, `present.sections(.page)`, `present.fleet(.now)`, `present.rail`, `present.viewer.*`, `present.swarm`, `present.keys`, `present.panels`, `view.window_for`, `view.program_pages` (the program's own pages, dropped from memory, read back before a draw: `progpages.rs`), `view.assemble`, `sigil.rows`, `slash.rows`, `pebble.rebuild` |
| board router | `kicad.route.net` (one net of a `route`, all its connections), `kicad.route.window` (one try in one window: drawing the grid, then `kicad.route.search`, the search and what follows it) |
| hub commits and disk | `commit.wait` (a caller's), `commit.batch`, `commit.transforms`, `io.append`, `commit.model_apply`, `commit.observers`, `commit.presenter_fold`, `store.get`/`get_many`/`range`/`append`/`save_index`; `commit.queue` gauge, `commit.events` |
| window frames | `frame` (trace root) = `frame.build` + `frame.layout` + `frame.prepaint` + `frame.paint` + `frame.present` (end to end, nothing unattributed); `frame.cpu` (without the present/vsync wait); `panel.<region>.{prepaint,paint}`; `frame.jank16`/`frame.jank50` counters |
| window panels | `ui.sidebar`, `ui.crew(.top)`, `ui.projects(.page)`, `ui.focus(.page)`, `ui.timeline(.view/.row/.page_item)`, `ui.composer`, `ui.viewer(.kicad/.solidcraft/.browser/.files/.preview/.tiles)`, `ui.settings`, `ui.palette` |
| repaint attribution | every `cx.notify()`/`window.refresh()` by its caller, `repaint.notify.<file>:<line>` (the vendored gpui's `track_caller` hook, dev-profile only), plus named causes: |
| | `repaint.<cause>` per frame: `input.key/mouse/scroll`, `ws.<event>`, `anim.cat`, `anim.part`, `composer.blink`, `voice.*`, `kicad.pane_timer`, `perf.overlay`, `devprof.hud`, else `repaint.unattributed` |
| interaction to paint | `interact.input.{key,mouse,scroll}`; `interact.thread_switch`, `interact.sigil_popup`, `interact.send`, `interact.page`, `interact.action.<a>` (tab switches are `interact.action.view`...) = `ui.input_to_send` + `hub.wait` + `ui.apply` + `ui.apply_to_frame` + `frame.cpu` + `frame.present` (the waits: `hub.wait`, `ui.apply_to_frame`, `frame.present`) |
| hub events | `ws.<kind>` handling, `ws.picture.{rtt,decode,merge,apply,queue}`, `ws.frames`/`ws.bytes`, `ws.event_queue` gauge, `ws.outbox.pending.max` (hub) |

Slow traces: a root over its threshold (`frame` 16.6 ms, `rpc.*` 25 ms, `interact.*` 50 ms; `BACKPLANE_DEV_PROFILE_SLOW_MS=rpc=10,frame=8,*=20`)
is kept whole, with each node's total and self time; same-name siblings (a loop of store reads) are one node with a count.

## Files (bounded)

`<home>/dev-profile/{hub,gpui}.jsonl`: one snapshot per `BACKPLANE_DEV_PROFILE_INTERVAL` seconds (default 10) with anything in it, rotated at
4 MB keeping 5 files per app (at most 40 MB). A window with a call of 250 ms or more, or with a long hold, is also written to
`<home>/dev-profile/slowest/`, with the same rotation (at most 40 MB more): the ordinary windows do not push it out, and the reports do not
read that folder. In memory: per-thread histograms of 498 buckets per span name, at most 2048 dynamic names,
64 slow traces of at most 256 nodes, 10 s of recent windows.

Snapshot (`schema_version` 1, `kind` `bp-prof.snapshot`): `app`, `commit`, `dirty`, `ts_ms`, `started_ms`, `window_ms`, `pid`, `platform`
{os, arch, debug}, `rss_bytes`, `scale` (hub: threads, projects, settings, bots, rooms, log_lines, clients; window: projects, sidebar_threads,
entries, bots), `spans` [{name, site "file:line", module, n, sum_ns, max_ns, b: sparse log-linear buckets}], `counters`, `gauges` {last, max},
`slow` [{name, dur_ns, at_ms, note, nodes: [name, parent, start_ns, dur_ns, count], overflow, cost}],
  `cost` {on_ns, cpu_ns, runq_ns, blocked_ns, majflt, minflt} (Linux, else null): what the time went to on the threads that ran the trace, each
  while it had it. `runq_ns` is time in line for a processor; `blocked_ns` is the rest of `on_ns`: a lock, a read, or a fault. Many `majflt` (page
  faults that read the disk: memory in swap, or a part of the program that was dropped) with long blocked time is a computer short of memory. Work on two
  threads at once counts on both.
`long_holds` [{name, at_ms, dur_ns, moved, by}]: the up to 16 longest holds of a `prof_lock!` guard of 50 ms or more, longest first. `by` is our
part of the stack where the guard was let go, the holder first; `moved` says it was let go on another thread, so the holder waited in between.
On a thread in a trace (every RPC), `by` is instead the spans open there, innermost first, and the trace's name: taking a stack reads the unwind
tables, on a loaded machine from disk (100 ms and more), which would be the request's time. Any other thread's stack is taken after the lock is
let go, and that time is the span `prof.hold_stack`.
(Windows profiles have no holder names because releases ship without `.pdb` symbol files.)

## For the optimizer bot

- `report --json` (`kind` `bp-prof.report`): `hotspots` ranked by total ms (n, total, mean, p50/p95/p99/max, budget, `pct_budget`, `over_budget`,
  `busy_pct`, `rate_per_s`, site), `over_budget`, `frames` (fps, jank), `repaint`, `locks`, `slow_traces` (tree with `self_ms` and a one-line
  `breakdown`), `slow_roots`, `apps` (scale, rss, dirty).
- `diff --json --fail-on-regress` (`kind` `bp-prof.diff`): every span of base vs head aggregated over all their snapshots; `verdict` is
  `regressed`/`improved` only with `min_samples` a side and a p95 move over both `rel` and `abs_ms`, otherwise `noise` or `insufficient`
  (`new`/`gone` for spans on one side). Exit 3 on a regression. Base defaults to the newest other commit seen.
- Span names are stable keys; budgets by prefix: `frame`/`panel` 16.6 ms, `interact` 50, `rpc`/`present` 25, `lock` 5, `commit`/`io` 10, `ws` 4.

## Never in a nightly or release

- The feature is off by default; `dev-profile = ["dep:bp-prof"]` with `bp-prof` optional.
- `scripts/check-no-dev-profile.sh` refuses a workflow or release/land script that turns it on, and any binary carrying `backplane-dev-profile-enabled`
  (the marker only bp-prof holds). release.yml runs it on the built hub and window; nightly.yml builds through release.yml.
- `native/host/src/devprof_gate_tests.rs` checks all of that in the hub's tests, and scans its own test binary: the marker is there only with the feature.
- Without the feature: no `dev-profile` subcommand, no `dev.profile.*` RPC (answered "unknown method", tested), no HUD, key, palette entry or folder.
