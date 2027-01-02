# main: merge, build, relaunch

A thread lands its own work on upstream main (`origin/main`). Every move of `origin/main` is built here, on this machine, and the running app relaunches on the result.

    scripts/install-hooks.sh           once per clone: a hook that starts the builder whenever main moves
    scripts/main-build.sh              the builder: stays running; --once builds the tip now if it is new
    scripts/main-build.sh ensure       start it detached unless it already runs (the hook calls this)
    scripts/main-build.sh status       running or not; main, the tip built last, the tip that failed

## Merging

From your own worktree: `scripts/land.sh`. It fetches, rebases onto `origin/main`, tests, pushes to origin main as a fast-forward, then fast-forwards local `main` (`docs/git.md`, Landing). No lock, no review step. Never force, never merge-commit, never move local `main` by hand.

## The builder

- Follows `origin/main`, never local `main`: a commit that is not on GitHub is never built. It fetches origin every `MAIN_FETCH` s (60), and the main hook starts it when `main` or `origin/main` moves. Builds in its own checkout (`.backplane/worktrees/main-build` in the main checkout, detached at the tip) with one target directory per crate (`/data/main-build` with a data drive, else `~/.cache/main-build`). Untracked files from other checkouts stay out of the build.
- Per new tip: the tests of both crates (minus `scripts/gate-skip.txt`), then builds of `backplane-hub` and `backplane-gpui`, then `dev-cut.sh`. A red test or a failed compile publishes nothing, marks that tip bad and leaves the bar red with the reason until a newer tip lands. So a bad merge never reaches the app, and the next merge fixes it.
- Coalesces, never drops: a merge while a build runs lets that build finish and publish (if it passed), then the newest tip is built.
- On Linux with Python 3.11+, run `scripts/worktree-gc.sh --main-incremental-only --dry-run` to list eligible groups and bytes. Below 150 GiB free the builder trims old rustc incremental caches on `/data/main-build` before a build, at most daily unless below the build minimum. It stops at 150 GiB free. The gate and trim lock the target directory against each other. The trim checks for readers across login sessions. If a worker denies access to its process details, the trim retries the full scan for up to three seconds, then stops without deleting anything if access is still denied. Each target and profile keeps the two newest groups per crate and everything used in the last week. Cargo outputs stay in place. A returning old variant can cost a cold compile of that crate.
- Waits (bar red) when under 20 GB is free (`MAIN_MIN_FREE_GB`), after trying `scripts/worktree-gc.sh --apply`. Takes one build slot like every `dev-build.sh` and `scripts/cargo-q` (`scripts/lib-buildslot.sh`), `-j` from free memory, at low priority; when it does not fit in memory beside a lane's build it waits for that one to end, and no other build starts before it (it does not wait for the rest of the machine's memory, as a lane's heavy build does; `scripts/lib-buildmem.sh`); compiled dependencies come from `sccache`.
- On a two-slot desktop a waiting main builder is next: no lane starts before it, so it waits for one running build at most. While its loop is up and builds nothing, one slot is kept free for it only from builds that a Boat box could take, and their overflow goes straight to Boat; with no box (`BP_NO_BOAT=1`, the boxes paused, no money there) lanes use every slot. While it builds, the other slots are the lanes'. An explicit `BUILD_SLOTS` keeps the original shared pool. `BQ_OFFLOAD_AFTER` sets the wait before offload and `BP_NO_BOAT=1` keeps work local. Existing builds retain their slots until they finish.
- Runs without `BACKPLANE_AGENT_OWNER` (the hub reaps marked processes).

## Version and commit

For a dev cut, `scripts/dev-version.py` picks the highest stable, beta or nightly version tagged in the commit’s history, with the hub’s Cargo package version as the minimum. A release branch can carry a newer version that main never inherited. With no reachable release tags, the package version applies.

`dev-build.sh` passes this baseline as `BACKPLANE_DEV_VERSION` to the hub, desktop app and guard, including on a Boat worker without Git history. GPUI compares it with the hub’s `update.status.current`. To identify the exact local build, compare the commit in `/hello` with the staged `COMMIT` file. Several cuts can share a version. Plain Cargo builds and signed releases retain their manifest versions.

## Where the time goes, and what is skipped

The builder logs phase times in `~/.backplane-gpui-dev/main-build.log`. Cargo builds the window alongside the hub and helpers when memory permits. Their Cargo times overlap. A warm Boat worker with both fast binaries can overlap these builds with 14 GiB available. Cold workers and desktops keep the 24 GiB threshold. Set `BQ_SEQ_BUILD_GB` to override it. The bar estimates remaining time from the last successful run with the same set of test suites outstanding, including staging and smoke time.

Each test binary gets 1200 seconds by default, including a fresh deadline for an isolated retry. Set `BP_GATE_TEST_SECS` to a positive whole number of seconds to change it. The timer starts after compilation. On timeout the gate sends TERM to the test process group, escalates to KILL after 10 seconds if needed, and records the binary in `$GPUI_DEV_DIR/.last-failure.log`. A timed-out run fails the gate even if individual tests printed failures eligible for retry.

The merge gate always runs its selected checks. For plain hub suites, `cargo-q` compiles the test harness first, alone, so two large compiler jobs never compete for memory. Cargo reuses the harness in the full test command. The merge gate adds `--check-bins`: between the two, in the same build slot, `cargo check --bins` checks the hub’s programs without `cfg(test)`, which no test builds. Explicit job counts and filtered commands keep their own scheduling. After all of them pass, `land-gate.sh` records the Linux suites it actually ran (never a part of the hub's, which `scripts/ci-scope.py` chose). An older Boat worker tries the caller’s stable Rust version for that job only. A compiler or Cargo mismatch prevents reuse. The main builder recomputes each key after the merge. A different commit ID with unchanged inputs can reuse the result. A changed shared module invalidates both consumers. Missing records, local edits, custom compiler flags and dependency scan failures fall back to running tests. Use `GATE_FULL=1` for a full rerun.

`scripts/lib-gate-cache.sh` hashes tracked inputs, build scripts and toolchain versions. The guard also runs on changes to the Rust sources its temp-path check scans. Those files affect guard test results independently of the guard executable used for smoke checks. The window key includes external modules and assets from `hub-outside-files.py`. The hub includes the embedded web bundle, freshness checks, external modules and the window files read by its resource tests. Successful runs are stored under `BP_GATE_OK` (default `~/.backplane-gpui-dev/.gate-ok`). The log identifies the passing commit and suite counts.

The hub still embeds the actual commit for the guard’s update check. Test executables omit that volatile tag. The window profiler reads the staged `COMMIT` beside its executable so Cargo can reuse an unchanged window. Only a previous successful smoke run on matching hub, guard and profiling inputs can satisfy the smoke check. A build returned from Boat always runs smoke locally.

## The bar

While a build runs, `scripts/build-haiku.sh` has Haiku write a haiku on the commits since the tip built before (`MAIN_PREV`). It ships beside the build as `HAIKU` and the green bar shows it after the text. No `claude`, no commits or a slow answer: no haiku, the build is not held up.

`$GPUI_DEV_DIR/BUILD` is the builder's status (testing, building, failed); `STATUS` is the watcher's (a build waits for turns to end: green, with Restart now and a confirming click). The app shows the watcher's first. See `docs/DEV-RELOAD.md`.
