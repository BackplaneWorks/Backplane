#!/bin/bash
# The merge gate scripts/land.sh runs (its default LAND_TEST): fast, on a Boat box, for the crates the PR touches only.
# A crate is touched when the PR (origin/main...HEAD) changes a file under it, or a file outside it that its build or tests read
# (scripts/hub-outside-files.py --crate: #[path], include_*!, CARGO_MANIFEST_DIR joins, build.rs inputs, path dependencies).
# Less than that, when it is sure (scripts/ci-scope.py --gate, the same rules as CI's plan): a Rust file where only comments changed, and prose, count as not
# changed; a small crate the hub is not built with runs its own tests, not the hub's; a change of the hub's test files alone runs the tests of their modules.
# For each touched crate of native/{host,gpui,guard,voice}, through scripts/cargo-q on a Boat box (BUILD_SLOTS=0, BQ_OFFLOAD_AFTER=0):
#   1. cargo test --locked --offline: compiles and runs every test in one pass while respecting `test = false` on helper binaries (native/host's, whose
#      modules the hub's own tests cover; `voice` adds `--all-targets` for its `examples/`), matching scripts/dev-build.sh --gate (every in-crate test
#      including `::e2e::` stand-in suites, minus scripts/gate-skip.txt for the hub) so a PR cannot pass land.sh and then break main-build.sh.
#      For the hub, in the same build slot or Boat box (cargo-q's --check-bins): the test harness is compiled, then `cargo check --locked --offline --bins`
#      checks its programs without cfg(test), then the tests run. As a job of its own the check went to the back of the line after the tests.
#   2. host, gpui and guard: the Windows cross-compile check (scripts/windows-check.sh: cargo check --target x86_64-pc-windows-gnu --all-targets, with
#      llvm-mingw; on a Boat box, which fetches it once): runs in parallel with the Linux tests on Boat (and across touched crates + i18n).
#   3. gpui: scripts/engine-check.sh, a cargo check with the embedded browser engine (feature cef), which 1 and 2 leave out: in parallel too. When
#      the engine's files cannot be fetched the summary says NOT CHECKED: that alone does not fail the gate.
# The gpui tests lay every screen out headlessly at the usual monitor and tiled sizes and at text sizes from 80% to 160%, and judge what was
# painted (native/gpui/src/screens/size_matrix.rs, docs/e2e/SIZES.md "In the merge gate").
# Not here (the release-candidate pass, docs/release-playbook.md): Windows and macOS runs, the e2e suites, the screenshot suites and the size matrix over the real client and hub,
# the KiCad embed suites. A PR touching no crate (docs, scripts, mobile, web sources) compiles nothing and passes. A PR touching i18n/*.msg, a
# catalog generator or a generated catalog: the catalogs made again and compared (below).
# Says what ran and how long each step took. Exit 0 passed, 1 a step failed or ended without a result.
# Env: LAND_GATE_CARGO (in place of scripts/cargo-q; for the hub it is given cargo-q's own --check-bins), LAND_GATE_WINCHECK (default bash scripts/windows-check.sh), LAND_GATE_ENGINE
# (default bash scripts/engine-check.sh), LAND_GATE_BASE (origin/main), LAND_GATE_LOCAL=1 (no Boat).
set -u
ROOT=$(git rev-parse --show-toplevel); cd "$ROOT"
[ -f "$ROOT/scripts/lib-bptmp.sh" ] && . "$ROOT/scripts/lib-bptmp.sh"
cargo=${LAND_GATE_CARGO:-$ROOT/scripts/cargo-q}
# every local slot "taken": cargo-q goes to a Boat box at once, from a pool of LAND_GATE_BOATS (the whole pool, 11) boxes (each stops itself after 5 idle minutes:
# boat-pool.sh reap). BP_NO_BOAT=1 (a lead's stopgap: build here) or LAND_GATE_LOCAL=1: the local slots, as for any build. The gate holds no lock
# (land.sh gates outside it), so a gate that finds no slot and no box waits its turn in a fair queue (BQ_FAIR: first come, first served, its place
# said) for up to LAND_GATE_WAIT_MAX (2700 s, 45 min), then says so.
[ -n "${LAND_GATE_LOCAL:-}${BP_NO_BOAT:-}" ] || export BUILD_SLOTS=0 BQ_OFFLOAD_AFTER=0 BP_BOAT_POOL=${LAND_GATE_BOATS:-${BP_BOAT_POOL:-11}}
export BQ_WAIT_MAX=${LAND_GATE_WAIT_MAX:-2700} BQ_FAIR=1
base=$(git merge-base "${LAND_GATE_BASE:-origin/main}" HEAD) || { echo "gate: no merge base with ${LAND_GATE_BASE:-origin/main}" >&2; exit 1; }
changed=$(git diff --no-renames --name-only "$base" HEAD)   # a rename: both names (one out of a watched path still counts)
say() { echo "gate: $*" >&2; }
# what ci-scope.py leaves out; when it cannot say, nothing
unread=; host_args=
if narrow=$(python3 -I "$ROOT/scripts/ci-scope.py" "$base" HEAD --gate 2>/dev/null); then
  quiet=$(printf '%s\n' "$narrow" | sed -n 's/^quiet\t//p'); unread=$(printf '%s\n' "$narrow" | sed -n 's/^unread\t//p')
  host_args=$(printf '%s\n' "$narrow" | sed -n 's/^host\t//p')
  if [ -n "$quiet" ]; then
    changed=$(printf '%s\n' "$changed" | grep -vxF -e "$quiet" || true)
    say "only comments or prose changed, nothing is built for: $(printf '%s ' $quiet)"
  fi
elif [ -f "$ROOT/scripts/ci-scope.py" ]; then say "the change could not be read more closely (scripts/ci-scope.py): every test of every crate it touches"; fi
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
    "$@"; r=$?
    if [ "$r" = 0 ]; then
      dt=$(( $(date +%s) - s ))
      echo "gate: $label: ok (${dt}s)"
      printf '%s %ds\n' "$label" "$dt" > "$GTMP/$id.ran"
      echo 0 > "$GTMP/$id.rc"
    elif [ "$r" = 3 ] && [ "$id" = gpui_engine ]; then   # engine-check.sh: no result, for a reason that is not the PR's
      echo "gate: $label: NOT CHECKED (above)"
      printf '%s NOT CHECKED (could not be fetched)\n' "$label" > "$GTMP/$id.ran"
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
# Only the stock, unfiltered gate may give main-build reusable test results.
# Collect them after all checks, including Windows, pass. Never read the cache here.
declare -A KEY
cache=0
if [ -z "${LAND_GATE_CARGO:-}${LAND_GATE_WINCHECK:-}" ] && [ -f "$ROOT/scripts/lib-gate-cache.sh" ]; then
  . "$ROOT/scripts/lib-gate-cache.sh"
  if gate_keys; then cache=1; fi
fi
# The tests leave the source tree as it was. Only where they run here: from a Boat box nothing they write comes back (.github/workflows/ci-hub.yml looks too).
here=${LAND_GATE_LOCAL:-}${BP_NO_BOAT:-}
tree() { GIT_OPTIONAL_LOCKS=0 git -C "$ROOT" status --porcelain --untracked-files=all -- "$1"; }
run_crate_test() {
  if [ "$cache" = 1 ]; then
    export BP_TEST_REPORT_COMPILER=1
    BP_TEST_RUST=$(rustc -V | awk '{print $2}'); export BP_TEST_RUST
  fi
  local c=$1 d=$2 was=; [ -z "$here" ] || was=$(tree "$d")
  # --check-bins: the hub's own programs without cfg(test) too: its tests build none of them, so product code that names a test-only item would pass
  if [ "$c" = host ] && [ -n "$host_args" ]; then
    echo "gate: host: only what this change reaches: $host_args"
    case "$host_args" in
      *' -- '*|'-- '*) (cd "$d" && "$cargo" test --locked --offline $host_args "${skips[@]}");;
      *) (cd "$d" && "$cargo" test --locked --offline $host_args);; esac
  elif [ "$c" = host ]; then (cd "$d" && "$cargo" test --locked --offline --check-bins -- "${skips[@]}")
  elif [ "$c" = voice ]; then (cd "$d" && RUSTC_WRAPPER= "$cargo" test --all-targets --locked --offline)
  else (cd "$d" && "$cargo" test --locked --offline); fi || return
  if [ -n "$here" ] && [ "$(tree "$d")" != "$was" ]; then
    echo "gate: $c: files changed in the source tree while its tests ran (a test that writes there, or an edit meanwhile):"
    diff <(printf '%s\n' "$was") <(tree "$d") | grep '^[<>]'; return 1
  fi
}
run_wincheck() {
  local c=$1
  local more=; case "$c $host_args" in 'host -p '*) more=$host_args;; esac
  ${LAND_GATE_WINCHECK:-bash "$ROOT/scripts/windows-check.sh"} "$c" $more
}
for c in host gpui guard voice; do
  d=native/$c; [ -d "$d" ] || continue
  # what of the PR this crate builds from: a file under it, or one it reads outside it
  # what it reads outside it; not known (the scanner failed): every change counts, and the crate is built
  if out=$(python3 -I "$ROOT/scripts/hub-outside-files.py" --crate "$d" "$ROOT"); then scan=1; else say "$c: could not list what it reads outside $d: building it"; out=; scan=; fi
  for u in $(printf '%s\n' "$unread" | sed -n "s/^$c\t//p"); do out=$(printf '%s\n' "$out" | grep -vxF -e "$u" || true); done   # named in its manifest, not built into it
  if [ -z "$scan" ]; then hits=$(printf '%s\n' "$changed" | grep .); else
  hits=$(printf '%s\n' "$changed" | while IFS= read -r f; do [ -n "$f" ] || continue
    case "$f" in "$d"/*) echo "$f"; continue;; esac
    for i in $out; do if [ "$f" = "$i" ] || [ "${f#"$i"/}" != "$f" ]; then echo "$f"; break; fi; done; done); fi
  # The guard's temp-path audit walks these Rust sources at test time.
  # If only the scanned files changed, the guard binary itself is unchanged.
  if [ "$c" = guard ] && [ -z "$hits" ] && [ -f "$d/src/scripts.rs" ] &&
     printf '%s\n' "$changed" | grep -Eq '^native/(host|gpui)/src/.*[.]rs$'; then
    run_task guard_test "guard: unit tests" run_crate_test guard "$d"
    continue
  fi
  [ -n "$hits" ] || continue
  # web/dist alone (the hub embeds it, it does not compile it): no cargo, no build slot; a file the crate's sources name must not go
  if [ -n "$scan" ] && [ -z "$(printf '%s\n' "$hits" | grep -v '^web/dist/')" ]; then
    gone=; while IFS=$'\t' read -r st old _; do [ -n "$old" ] || continue; git grep -q -F "$(basename "$old")" HEAD -- "$d/src" && gone="$gone $old"; done \
      < <(git -c core.quotepath=off diff --name-status --diff-filter=DR "$base" HEAD -- web/dist)
    if [ -n "$gone" ]; then say "$c: it embeds a file the PR deletes or renames:$gone"; ran="${ran:+$ran, }$c embeds FAILED"; rc=1
    else say "$c: web/dist only: every file it names is there; no build"; ran="${ran:+$ran, }$c embeds ok"; fi
    continue
  fi
  # windows-check.sh uses its own target-wincheck dir, so Linux tests and Windows cross-check never contend on .cargo-lock locally or on Boat
  run_task "${c}_test" "$c: unit tests" run_crate_test "$c" "$d"
  case "$c" in host|gpui|guard) run_task "${c}_win" "$c: Windows cross-compile check" run_wincheck "$c";; esac
  [ "$c" != gpui ] || run_task gpui_engine "gpui: with the browser engine" ${LAND_GATE_ENGINE:-bash "$ROOT/scripts/engine-check.sh"}
done
if printf '%s\n' "$changed" | grep -Eq '^(mobile/ios/|scripts/(mobile/ios-|ios-|check-ios-)|test/mobile/test_ios_stack|test/e2e/ios/stack/|[.]github/workflows/(ci|testflight)[.]yml)'; then
  run_task ios_policy "iOS SwiftUI stack policy" python3 -I "$ROOT/test/mobile/test_ios_stack.py"
fi
# the catalogs generated from i18n/*.msg (scripts/i18n-gate.sh: made again from the PR's tree and compared), for a PR touching the .msg files, a
# generator or a generated catalog. No build, ~1 s. land.sh runs it again in the land lock when its last rebase moved the branch.
if printf '%s\n' "$changed" | grep -q -x -E 'i18n/.*|scripts/i18n-(android|ios|check)\.py|scripts/i18n-gate\.sh|mobile/android/app/src/main/java/dev/backplane/mobile/.*|mobile/ios/Shared/.*|mobile/ios/Backplane/[a-z]+\.lproj/.*'; then
  run_task "i18n" "i18n catalogs" bash "$ROOT/scripts/i18n-gate.sh"
fi
if printf '%s\n' "$changed" | grep -q -x -E '\.github/workflows/release\.yml|native/sexcrandr_wgpu/CMakeLists\.txt|scripts/build-sexcrandr\.sh|scripts/backplane-verify-release-assets\.py|scripts/check-linux-archive\.sh|scripts/mac-sign-payload\.sh|scripts/mac-dmg\.sh|scripts/licenses\.sh|deploy/licenses/sexcrandr/.*|test/ci/release_sexcrandr_test\.py|test/ci/check_linux_archive_test\.sh|test/update/rc-smoke\.sh'; then
  run_task "release_sexcrandr" "SexyRendr release packaging gate" python3 -I "$ROOT/test/ci/release_sexcrandr_test.py"
fi
if [ "${#pids[@]}" -gt 1 ]; then
  say "running ${#pids[@]} checks in parallel (${labels[*]}) ..."
fi
for i in "${!pids[@]}"; do
  wait "${pids[$i]}" || true
  id=${tasks[$i]}
  cat "$GTMP/$id.log" >&2
  tok=$(cat "$GTMP/$id.ran" 2>/dev/null || true)
  got=$(cat "$GTMP/$id.rc" 2>/dev/null || true)
  # ended from outside (killed, out of memory): it wrote no result, and a time it may have written says nothing
  if [ -z "$got" ]; then say "${labels[$i]}: FAILED: ended before it reported a result"; tok="${labels[$i]} FAILED (no result)"; fi
  # keep compact Windows check label in the summary line
  tok=${tok//Windows cross-compile check/Windows check}
  [ -n "$tok" ] && ran="${ran:+$ran, }$tok"
  [ "$got" = 0 ] || rc=1
done
if [ "$rc" = 0 ] && [ "$cache" = 1 ] && [ "$(gate_clean_head)" = "$GATE_HEAD" ]; then
  for c in host gpui guard voice; do
    log=$GTMP/${c}_test.log
    [ -f "$log" ] || continue
    [ "$c" != host ] || [ -z "$host_args" ] || continue   # a part of the hub's tests says nothing about the rest
    grep -Fxq "gate-compiler: $GATE_COMPILER" "$log" || continue
    case $c in host) k=hub;; gpui) k=window;; *) k=$c;; esac
    summary=$(awk -v k="$k" '/^test result: ok[.] / {p+=$4; f+=$6; g+=$8}
      END {if (!p || f) exit 1; printf "gate: %s tests %d passed, 0 failed, %d ignored (land-gate)", k,p,g}' "$log") || continue
    gok_put "$k" "${KEY[$k]}" "${GATE_HEAD:0:10}" "$summary" && say "recorded $k tests (${KEY[$k]})"
  done
fi
dt=$(( $(date +%s) - t0 ))
if [ "${#pids[@]}" = 0 ] && [ -z "$ran" ]; then say "nothing to compile: the PR touches no crate (docs, scripts, mobile, web sources) ($(git diff --name-only "$base" HEAD | wc -l) files); passed in ${dt}s"
elif [ "$rc" = 0 ]; then say "passed in $((dt / 60))m$((dt % 60))s: $ran"
else say "FAILED after $((dt / 60))m$((dt % 60))s: $ran"; fi
exit "$rc"
