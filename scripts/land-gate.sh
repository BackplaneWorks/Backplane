#!/bin/bash
# The merge gate scripts/land.sh runs (its default LAND_TEST): fast, on a Boat box, for the crates the PR touches only.
# A crate is touched when the PR (origin/main...HEAD) changes a file under it, or a file outside it that its build or tests read
# (scripts/hub-outside-files.py --crate: #[path], include_*!, CARGO_MANIFEST_DIR joins, build.rs inputs, path dependencies).
# For each touched crate of native/{host,gpui,guard,voice}, through scripts/cargo-q on a Boat box (BUILD_SLOTS=0, BQ_OFFLOAD_AFTER=0):
#   1. cargo test --all-targets --locked --offline: compiles & checks every target (lib, bins, integration tests, examples, benches) and runs its unit/integration tests,
#      skipping every test whose name contains "e2e" (and, for the hub, scripts/gate-skip.txt) — one cargo invocation and one Boat sync instead of separate check + test runs.
#   2. host, gpui and guard: the Windows cross-compile check (scripts/windows-check.sh: cargo check --target x86_64-pc-windows-gnu --all-targets, with
#      llvm-mingw; on a Boat box, which fetches it once): runs in parallel with the Linux tests on Boat (and across touched crates + i18n).
# Not here (the release-candidate pass, docs/release-playbook.md): Windows and macOS runs, the e2e suites, the screenshot and size matrix,
# the KiCad embed suites. A PR touching no crate (docs, scripts, mobile, web sources) compiles nothing and passes. A PR touching i18n/*.msg, a
# catalog generator or a generated catalog: the catalogs made again and compared (below).
# Says what ran and how long each step took. Exit 0 passed, 1 a step failed.
# Env: LAND_GATE_CARGO (the cargo command; default scripts/cargo-q), LAND_GATE_WINCHECK (default bash scripts/windows-check.sh), LAND_GATE_BASE
# (origin/main), LAND_GATE_LOCAL=1 (no Boat).
set -u
ROOT=$(git rev-parse --show-toplevel); cd "$ROOT"
[ -f "$ROOT/scripts/lib-bptmp.sh" ] && . "$ROOT/scripts/lib-bptmp.sh"
cargo=${LAND_GATE_CARGO:-$ROOT/scripts/cargo-q}
# every local slot "taken": cargo-q goes to a Boat box at once, from a pool of LAND_GATE_BOATS (8) boxes (each stops itself after 5 idle minutes:
# boat-pool.sh reap). BP_NO_BOAT=1 (a lead's stopgap: build here) or LAND_GATE_LOCAL=1: the local slots, as for any build. The gate holds no lock
# (land.sh gates outside it), so a gate that finds no slot and no box waits its turn in a fair queue (BQ_FAIR: first come, first served, its place
# said) for up to LAND_GATE_WAIT_MAX (2700 s, 45 min), then says so.
on_boat=1
if [ -n "${LAND_GATE_LOCAL:-}${BP_NO_BOAT:-}" ]; then on_boat=0
else export BUILD_SLOTS=0 BQ_OFFLOAD_AFTER=0 BP_BOAT_POOL=${LAND_GATE_BOATS:-8}; fi
export BQ_WAIT_MAX=${LAND_GATE_WAIT_MAX:-2700} BQ_FAIR=1
base=$(git merge-base "${LAND_GATE_BASE:-origin/main}" HEAD) || { echo "gate: no merge base with ${LAND_GATE_BASE:-origin/main}" >&2; exit 1; }
changed=$(git diff --no-renames --name-only "$base" HEAD)   # a rename: both names (one out of a watched path still counts)
say() { echo "gate: $*" >&2; }
t0=$(date +%s); ran=; rc=0
GTMP=$(mktemp -d "${BP_TMP:-${TMPDIR:-/tmp}}/land-gate.XXXXXX") || { say "could not create temp dir"; exit 1; }
trap 'rm -rf "$GTMP"' EXIT
skips=(); [ -f "$ROOT/scripts/gate-skip.txt" ] && while IFS= read -r l; do case "$l" in ''|'#'*) ;; *) skips+=(--skip "$l");; esac; done < "$ROOT/scripts/gate-skip.txt"
pids=(); tasks=(); labels=()
run_task() { # run_task ID LABEL CMD...
  local id=$1 label=$2; shift 2
  tasks+=("$id"); labels+=("$label")
  ( s=$(date +%s)
    echo "gate: $label ..."
    if "$@"; then
      dt=$(( $(date +%s) - s ))
      echo "gate: $label: ok (${dt}s)"
      printf '%s %ds\n' "$label" "$dt" > "$GTMP/$id.ran"
      echo 0 > "$GTMP/$id.rc"
    else
      dt=$(( $(date +%s) - s ))
      echo "gate: $label: FAILED (${dt}s)"
      printf '%s FAILED\n' "$label" > "$GTMP/$id.ran"
      echo 1 > "$GTMP/$id.rc"
    fi
  ) > "$GTMP/$id.log" 2>&1 &
  pids+=($!)
}
run_crate_test() {
  local c=$1 d=$2
  if [ "$c" = host ]; then (cd "$d" && "$cargo" test --all-targets --locked --offline -- --skip e2e "${skips[@]}")
  elif [ "$c" = voice ]; then (cd "$d" && RUSTC_WRAPPER= "$cargo" test --all-targets --locked --offline -- --skip e2e)
  else (cd "$d" && "$cargo" test --all-targets --locked --offline -- --skip e2e); fi
}
run_wincheck() {
  local c=$1
  ${LAND_GATE_WINCHECK:-bash "$ROOT/scripts/windows-check.sh"} "$c"
}
for c in host gpui guard voice; do
  d=native/$c; [ -d "$d" ] || continue
  # what of the PR this crate builds from: a file under it, or one it reads outside it
  # what it reads outside it; not known (the scanner failed): every change counts, and the crate is built
  if out=$(python3 -I "$ROOT/scripts/hub-outside-files.py" --crate "$d" "$ROOT"); then scan=1; else say "$c: could not list what it reads outside $d: building it"; out=; scan=; fi
  if [ -z "$scan" ]; then hits=$(printf '%s\n' "$changed" | grep .); else
  hits=$(printf '%s\n' "$changed" | while IFS= read -r f; do [ -n "$f" ] || continue
    case "$f" in "$d"/*) echo "$f"; continue;; esac
    for i in $out; do if [ "$f" = "$i" ] || [ "${f#"$i"/}" != "$f" ]; then echo "$f"; break; fi; done; done); fi
  [ -n "$hits" ] || continue
  # web/dist alone (the hub embeds it, it does not compile it): no cargo, no build slot; a file the crate's sources name must not go
  if [ -n "$scan" ] && [ -z "$(printf '%s\n' "$hits" | grep -v '^web/dist/')" ]; then
    gone=; while IFS=$'\t' read -r st old _; do [ -n "$old" ] || continue; git grep -q -F "$(basename "$old")" HEAD -- "$d/src" && gone="$gone $old"; done \
      < <(git -c core.quotepath=off diff --name-status --diff-filter=DR "$base" HEAD -- web/dist)
    if [ -n "$gone" ]; then say "$c: it embeds a file the PR deletes or renames:$gone"; ran="${ran:+$ran, }$c embeds FAILED"; rc=1
    else say "$c: web/dist only: every file it names is there; no build"; ran="${ran:+$ran, }$c embeds ok"; fi
    continue
  fi
  if [ "$on_boat" = 1 ] || [ "$c" = voice ]; then
    run_task "${c}_test" "$c: unit tests" run_crate_test "$c" "$d"
    case "$c" in host|gpui|guard) run_task "${c}_win" "$c: Windows cross-compile check" run_wincheck "$c";; esac
  else
    # local mode: run crates in parallel, but keep a crate's Windows check after its Linux tests so two local slots do not contend on the same target/.cargo-lock
    id="${c}_local"; tasks+=("$id"); labels+=("$c")
    ( s=$(date +%s); r1=0; echo "gate: $c: unit tests ..."
      if run_crate_test "$c" "$d"; then dt1=$(( $(date +%s) - s )); echo "gate: $c: unit tests: ok (${dt1}s)"; tok="$c: unit tests ${dt1}s"
      else dt1=$(( $(date +%s) - s )); echo "gate: $c: unit tests: FAILED (${dt1}s)"; tok="$c: unit tests FAILED"; r1=1; fi
      s2=$(date +%s); r2=0; echo "gate: $c: Windows cross-compile check ..."
      if run_wincheck "$c"; then dt2=$(( $(date +%s) - s2 )); echo "gate: $c: Windows cross-compile check: ok (${dt2}s)"; tok="$tok, $c: Windows check ${dt2}s"
      else dt2=$(( $(date +%s) - s2 )); echo "gate: $c: Windows cross-compile check: FAILED (${dt2}s)"; tok="$tok, $c: Windows check FAILED"; r2=1; fi
      printf '%s\n' "$tok" > "$GTMP/$id.ran"
      [ "$r1" = 0 ] && [ "$r2" = 0 ] && echo 0 > "$GTMP/$id.rc" || echo 1 > "$GTMP/$id.rc"
    ) > "$GTMP/$id.log" 2>&1 &
    pids+=($!)
  fi
done
# the catalogs generated from i18n/*.msg (scripts/i18n-gate.sh: made again from the PR's tree and compared), for a PR touching the .msg files, a
# generator or a generated catalog. No build, ~1 s. land.sh runs it again in the land lock when its last rebase moved the branch.
if printf '%s\n' "$changed" | grep -q -x -E 'i18n/.*|scripts/i18n-(android|ios|check)\.py|scripts/i18n-gate\.sh|mobile/android/app/src/main/java/dev/backplane/mobile/.*|mobile/ios/Shared/.*|mobile/ios/Backplane/[a-z]+\.lproj/.*'; then
  run_task "i18n" "i18n catalogs" bash "$ROOT/scripts/i18n-gate.sh"
fi
if [ "${#pids[@]}" -gt 1 ]; then
  say "running ${#pids[@]} checks in parallel (${labels[*]}) ..."
fi
for i in "${!pids[@]}"; do
  wait "${pids[$i]}" || true
  id=${tasks[$i]}
  cat "$GTMP/$id.log" >&2
  tok=$(cat "$GTMP/$id.ran" 2>/dev/null || true)
  # keep compact Windows check label in the summary line
  tok=${tok//Windows cross-compile check/Windows check}
  [ -n "$tok" ] && ran="${ran:+$ran, }$tok"
  [ "$(cat "$GTMP/$id.rc" 2>/dev/null || echo 1)" = 0 ] || rc=1
done
dt=$(( $(date +%s) - t0 ))
if [ -z "$ran" ]; then say "nothing to compile: the PR touches no crate (docs, scripts, mobile, web sources) ($(git diff --name-only "$base" HEAD | wc -l) files); passed in ${dt}s"
elif [ "$rc" = 0 ]; then say "passed in $((dt / 60))m$((dt % 60))s: $ran"
else say "FAILED after $((dt / 60))m$((dt % 60))s: $ran"; fi
exit "$rc"
