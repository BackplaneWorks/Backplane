# Builds on Boat when the local slots are taken

`scripts/cargo-q` and `scripts/dev-build.sh` take one of the machine's build slots (`scripts/lib-buildslot.sh`). When none is free they used to wait. Now they run the
same command on a Boat sandbox and the caller cannot tell, except for a line on stderr: `boat: all build slots are busy: ... on Boat bp-build-0 (bx_...)`.

## Flow (`scripts/lib-boat.sh`)

1. `bq_run` finds every slot taken and `BQ_OFFLOAD=1` → `bo_try` runs the script again under a Boat lease (`BUILD_LOCK_DIR/boat.N`, N < `BP_BOAT_POOL`).
2. `bo_box`: pool box `bp-build-N`, running (resumed if stopped, created from the snapshot `bp-build-base` if missing; `boat list --all`, stopped boxes are not in the plain list).
   A list that fails, hangs (`BP_BOAT_LIST_SECS`, 15 s) or makes no sense is asked again after 2, 4 and 8 s (`BP_BOAT_LIST_WAITS`). Only four in a row, 14 to 82 s, are an outage: offloading pauses,
   and `BUILD_LOCK_DIR/boat.pause` holds the reason. (`boat.down` is the mark of older scripts, which old worktrees still run: it is neither read nor written.) `boat new` is never repeated: that could make a second paid box (`bash test/boat-list.sh`, a stand-in only).
   `bo_keep` then sets the box's switch-off time to `BP_BOAT_TTL` (3600 s) from now, before the copy, and a background process sets it again every sixth of that until the job is over, however long it takes.
   When the job goes without `bo_finish` (^C, killed), that process runs it.
3. `bo_sync`: `git ls-files --cached --others --exclude-standard` → rsync over `boat ssh` (`scripts/boat-ssh.sh`) into `~/ws/src`, by checksum, mtimes not kept (cargo sees a changed file as new);
   `scripts/boat-prune.py` removes what the worktree does not have. Targets live in `~/target/*`, outside the copy, so they stay warm. sccache: `~/.cache/sccache` on the box.
   A copy that stands still for `BP_BOAT_COPY_QUIET` (300 s without a byte either way) has failed: another box is tried (`bash test/boat-shim.sh`, stand-ins only).
   Then `bo_guard` runs `scripts/boat-disk.py guard` there: stale cargo `incremental/` state older than a day always goes, and over `BP_BOAT_DISK_HIGH` % (70) it removes, oldest first, until under `BP_BOAT_DISK_LOW` % (55):
   the rest of `incremental/` outside target dirs used in the last hour, then dependency artifacts unused for 3 days, then whole cold target dirs; sccache is trimmed to
   `SCCACHE_CACHE_SIZE`. What it removed goes to `BUILD_LOCK_DIR/boat.log`. The box's home is a lazy FUSE mount whose `df` shows only what was hydrated: the guard measures with du.
4. `bo_run`: the job script (build knobs only, `bo_env`) runs `scripts/cargo-q ...` / `scripts/dev-build.sh` on the box through `scripts/boat-run.py` (detached, attached, re-attached after a cut connection without repeating output; ^C or TERM kills the remote command).
   Boat leaves the attach to a box that was switched off open and silent, so after a minute without output `boat-run.py` asks for the box's state; off or gone, twice, is a lost run (another box is tried). A silent build on a running box is left alone.
   First it removes agent CLIs a job left in the box's home (`scripts/boat-agents-clean.sh`). That script, `boat-prune.py`, `boat-artifacts.py` and `boat-disk.py guard` refuse to run anywhere but on a box (`bash test/boat-box-only.sh`).
   stdout and stderr stay separate; the exit code is the command's. `--offline` is dropped there (the box has the network, no registry copy).
5. `bo_pull`: `build` → executables (`scripts/boat-artifacts.py`); `dev-build.sh` → hub, window, voice, guard (and Chromium's files only when this machine has no cached runtime). Hashed on the box, rsynced, `sha256sum -c` here.
   This copy, and that of `boat-job.sh`'s artifacts, is given up after `BP_BOAT_COPY_QUIET` (300) seconds without a byte (`scripts/boat-line.py`; not a limit on its length), tried once more, and then has failed. Test: `bash test/boat-pull.sh`.
   `dev-build.sh` then stages, **smoke-starts** (always, for a box's build) and publishes locally as ever.
6. `bo_finish`: removes the job, saves `scripts/boat-disk.py report` as `BUILD_LOCK_DIR/boat.N.disk` (`boat-pool.sh status` shows it while the box is stopped), sets the box's own TTL (`BP_BOAT_IDLE`+600 s; not when the next job has the box already; a lease that is only held is tried again for 5 minutes) and starts `scripts/boat-pool.sh reap`, which stops a box idle for `BP_BOAT_IDLE` (300 s). A box without a record (`boat.N.last`) counts as idle from now, and one with more time left than `bo_finish` sets has a job on it, wherever its lease is: neither is stopped. (Nobody renews that time below three quarters of `BP_BOAT_TTL`: then it counts as idle when a job of this machine had it.) A stopped box keeps its disk (14 days): the next job resumes it warm.

Anything wrong before the command starts is exit 98: the caller waits for a local slot as before, and offloading is off for `BP_BOAT_COOLDOWN` (300 s).
A box that fails a job (it cannot be had, the copy fails, the run is lost) is left out for as long, and the job goes to the next. One job leaves out at most two: when a third fails for it, the fault is
probably on this side (ssh, rsync, the network). It says so with the error, tries no more boxes, and builds here or, with no local slot, ends with 94. When Boat starts no box because the plan and the wallet are empty (`billing_required`), it says so in words, leaves no box out, tries no other one, and goes on in the same way. Test: `bash test/boat-fault.sh`.
A job with no local slot (`BUILD_SLOTS=0`: the merge gate), also one that starts during such a pause, says so once, waits for the pause to end and asks again; it gives up (75) only at its own limit, `BQ_WAIT_MAX`. With `BP_NO_BOAT=1` it fails at once.
Test: `bash test/boat-pause.sh`. A command that cannot give the same result on a box is never offloaded
(`bo_cargo_ok`). Not offloaded: the main builder (`BQ_MAIN`), iOS/macOS (Mac mini, `mac-heavy`).

## Secrets

The snapshot is made by `scripts/boat-pool.sh base` on a sandbox created with `--no-env` and the environment `bp-build` (it injects nothing); boxes are created `--no-env`. Only `git ls-files` sources are copied (no `.git`, no home).
The job gets `RUST_*`, `CARGO_*` knobs, `PROFILE`, `BACKPLANE_COMMIT`, ...; a name with TOKEN, KEY, SECRET, PASS, CRED, AUTH, COOKIE or SESSION never goes, even in `BP_BOAT_PASS`.

## Cost

Large box (8 vCPU, 16 GB) at the plan's rate; `scripts/boat-pool.sh status` shows seconds and dollars per box. Idle stop after 300 s, a pool of 11 (`bp-build-0`..`10`, their disks kept), boxes only when slots have been busy for 15 s (`BQ_OFFLOAD_AFTER`).
Waiting builds take turns, oldest first: one line for the local slots, one for the boxes, and a job that can use either stands in both (`bq_run`; `BQ_FAIR=0` stands in none, for a build a person waits for). A waiting main builder is next. While its loop runs and it builds nothing, one slot is kept for it from builds a box could take; with no box, and once it builds, every other slot is the lanes'. Test: `bash test/land/build_queue_test.sh`.
A free slot is not enough on this machine: a job starts only when its peak memory and those of the jobs already in a slot leave 2 GB of the builds' `MemoryHigh` for file pages (`scripts/lib-buildmem.sh`: the weights, and what counts for a job of an older worktree). Else it waits and says beside what it does not fit. A release build of the hub or its tests (`--release`) weighs 22,100 MB, so nothing else runs beside it. A job as heavy as a hub compile also waits until the machine has its memory available (`MemAvailable`, less what the jobs in the slots have yet to take); with no job in a slot it starts anyway after 10 minutes (`BQ_AVAIL_WAIT`) and says so. The main builder and lighter jobs do not look at that. A later job may go before it when it fits now and will fit beside the first in line as well, one such job at a time: the first still starts as soon as what it waits for ends. A build in a slot whose worktree's scripts know no line is named by the waiting ones, once, with its folder. Test: `bash test/land/build_memory_test.sh`.
Env: `BP_NO_BOAT`, `BP_BOAT_POOL`, `BP_BOAT_TYPE`, `BP_BOAT_IDLE`, `BP_BOAT_TTL`, `BP_BOAT_COOLDOWN`, `BP_BOAT_PASS`, `BP_BOAT_BASE`, `BP_BOAT_DISK_HIGH`, `BP_BOAT_DISK_LOW`, `BP_BOAT_LIST_SECS`, `BP_BOAT_LIST_WAITS`.
The remote Linux builder (`scripts/bp-slot.sh`) runs the same guard before each job with `--lanes ~/bp-gpui-build`: lane trees unused for two days go whole after stale incremental state, never the job's own lane or one a running process is in (`BP_DISK_HIGH` / `BP_DISK_LOW`, log `~/bp-gpui-build/.disk.log`).
Tests: `bash test/boat-disk.sh` (CI, the `author` job), `bash test/boat-stays-on.sh` (the switch-off time, a box that stops half way, the reaper; a stand-in `boat`, the real one out of its reach).
