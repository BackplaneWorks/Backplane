#!/bin/bash
# Build the hub and window and publish them with dev-cut.sh, keeping the app's progress strip (screens/devbar.rs) up to date.
#   scripts/dev-build.sh [--no-cut] [--gate]    release builds of native/host (backplane-hub), native/voice (backplane-voice) and native/gpui (backplane-gpui), then dev-cut.sh
#   --gate   run the tests of all three crates first (minus scripts/gate-skip.txt); a red test stops the build and nothing is published
# Whatever the flags, a build whose hub cannot start on a real-shaped home is not published (scripts/smoke-start.sh; SKIP_SMOKE=1 only when that script itself is what is broken).
# The strip estimates time from the last successful build with the same test suites outstanding: an incremental build compiles one crate, a full one
# hundreds, so counting crates says nothing. The bar stops at 95% until the build is done.
# When every local build slot is taken this queues locally, and runs the tests and builds on a Boat box after BQ_OFFLOAD_AFTER (default 0 s with a reserved main slot, 15 s otherwise) or with free memory under BQ_LOW_GB (8) (scripts/lib-boat.sh; BP_NO_BOAT=1 forces local) and copies the programs
# back to the paths a local run writes, after a sha256 check; the stage, the smoke start (always, SKIP_SMOKE is ignored for a box's build) and the publish happen here as ever.
# Env: GPUI_DEV_DIR (default ~/.backplane-gpui-dev), BACKPLANE_DEV_STATUS (the status file; default $DEV/BUILD), BUILD_ROOT (the checkout to build; default this one),
#      BP_GATE_TEST_SECS (positive seconds per test binary, default 600, also applies to isolated retries),
#      KEEP_STAGE=1 (with --no-cut: keep the staged build in $DEV/.stage.XXXX and print its path; without it the stage is removed like every other exit's),
#      PROFILE (cargo profile, default fast; release for fat LTO), HOST_TARGET / GPUI_TARGET / VOICE_TARGET (a CARGO_TARGET_DIR for each crate), ASSETS (an assets/ folder to ship; default the one in the build now current), JOBS (default: about 2 GB of free memory a job, a share of the cores, at most 28), BUILD_SLOTS / BUILD_LOCK_DIR / NO_SCCACHE (scripts/lib-buildslot.sh).
set -u
ROOT=${BUILD_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}; HERE=$(cd "$(dirname "$0")" && pwd)
DEV=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}; ST=${BACKPLANE_DEV_STATUS:-$DEV/BUILD}; J=${JOBS:-}  # cargo -j: JOBS, else sized from free memory once the build lock is held (below)
case " $* " in *" --no-cut "*) [ -n "${BACKPLANE_DEV_STATUS:-}" ] || ST=$DEV/BUILD.nocut.$$;; esac   # a build that publishes nothing must not write the person's progress strip
# A few heavy builds at a time on this machine (scripts/lib-buildslot.sh: slots from cores and free memory, three here): lanes cutting at once queue on a slot instead of all
# compiling together and filling RAM. This script runs again inside the slot (BQ_HELD); nothing it leaves behind can keep the slot.
if [ -z "${BQ_HELD:-}" ]; then . "$HERE/lib-buildslot.sh"; export BQ_HELD=1
  queued() { mkdir -p "$DEV"; printf '{"phase":"building","text":"Queued behind %s local builds","done":0,"total":0}\n' "${1:-other}" > "$ST"; }
  bq_boat && export BQ_OFFLOAD=1   # every slot taken: queue locally; a Boat box when eligible (lib-buildslot.sh bq_offload_now)
  [ "$(bq_slots)" != 0 ] || [ -n "${BQ_OFFLOAD:-}" ] || [ -n "${BQ_MAIN:-}" ] || { echo "dev-build: BUILD_SLOTS=0, and Boat is off, or boat, rsync or flock is missing: not waiting forever" >&2; exit 2; }
  bq_run queued "$0" "$@"; rc=$?; rm -f "$ST"; exit $rc; fi
. "$HERE/lib-buildslot.sh"; bp_notmp_target "${HOST_TARGET:-}" && bp_notmp_target "${GPUI_TARGET:-}" || exit 1   # lane temp and target dirs are on disk (lib-bptmp.sh)
declare -A KEY SKIP   # the gate's suite keys; read by the smoke start on every path (a Boat build has none: `${KEY[hub]:-}` on an undeclared name is an unbound variable under set -u)
BX=; [ -n "${BP_BOAT_IDX:-}" ] && { BX=$BP_BOAT_IDX; unset BP_BOAT_IDX; }   # started by bq_run under a Boat lease: the cargo steps run on that box (boat_core below)
OFFLINE=--offline; [ -z "${BP_REMOTE_CORE:-}" ] || OFFLINE=   # (a Boat box has the network and no registry copy)
PROFILE=${PROFILE:-fast}  # cargo profile: fast (no LTO, incremental; Cargo.toml) by default, PROFILE=release for the fat-LTO build
GATE=0; CUT=1; for a in "$@"; do case "$a" in --gate) GATE=1;; --no-cut) CUT=0;; esac; done
test_secs=${BP_GATE_TEST_SECS:-600}
if [ "$GATE" = 1 ] && ! [[ "$test_secs" =~ ^[1-9][0-9]*$ ]]; then echo "error: BP_GATE_TEST_SECS must be a positive integer" >&2; exit 1; fi
SECS=$DEV/.build-secs$([ "$GATE" = 1 ] && echo -gate)
[ -n "${HOST_TARGET:-}" ] || { bp_target_link "$ROOT/native/host"; bp_target_link "$ROOT/native/host" target-guard; }; [ -n "${GPUI_TARGET:-}" ] || bp_target_link "$ROOT/native/gpui"; [ -n "${VOICE_TARGET:-}" ] || bp_target_link "$ROOT/native/voice"
HT=${HOST_TARGET:-$ROOT/native/host/target}; GT=${GPUI_TARGET:-$ROOT/native/gpui/target}; VT=${VOICE_TARGET:-$ROOT/native/voice/target}; UT=${GUARD_TARGET:-$HT-guard}
mkdir -p "$DEV"
# what a build killed outright (SIGKILL: the OOM killer, a reaper; no trap runs) left in $DEV: stages (243 MB each), build-dir copies, logs and phase files untouched for 6 h.
# No build lives that long, and each of these is rewritten while its build runs (Nov 16: 535 stages had piled up, 130 GB).
find "$DEV" -maxdepth 1 -mindepth 1 \( -name '.stage.????' -o -name '.bl.????' -o -name '.pull.????' -o -name '.phase.????' -o -name '.haiku.????' -o -name '.buildlog.????' -o -name '.t.????' \) -mmin +360 \
  -exec rm -rf -- {} + 2>/dev/null
start=$(date +%s); PH=$(mktemp "$DEV/.phase.XXXX"); echo "hub" > "$PH"; LOG=$(mktemp "$DEV/.buildlog.XXXX")
status() { printf '{"phase":"%s","text":"%s","done":%s,"total":%s}\n' "$1" "$2" "${3:-0}" "${4:-0}" > "$ST.$$" && mv -f "$ST.$$" "$ST"; }
# every 2 s: the phase, the seconds, the bar; it is also what keeps the file fresh while one crate compiles for a minute
# the phase: the one being built here, or, on a Boat box, the last one its build said (lines "bp-phase: NAME" in the log)
phase() { if [ -n "$BX" ] && [ "$(cat "$PH" 2>/dev/null)" = boat ]; then local p; p=$(tail -c 30000 "$LOG" 2>/dev/null | sed -n 's/^bp-phase: //p' | tail -1); cat "$PH" > /dev/null; echo "${p:-$(cat "$PH" 2>/dev/null)}"; else cat "$PH" 2>/dev/null; fi; }
ticker() { while :; do e=$(( $(date +%s) - start )); d=$e; [ "$d" -gt $((est*95/100)) ] && d=$((est*95/100)); left=$((est-e)); [ "$left" -lt 0 ] && left=0
  [ -n "${BP_REMOTE_CORE:-}" ] && { p=$(cat "$PH" 2>/dev/null); [ "$p" = "${lastp:-}" ] || { echo "bp-phase: $p" >&2; lastp=$p; }; }   # on a Boat box: the phase goes to the caller on stderr
  eta=; [ "$left" -gt 0 ] && eta=", about ${left}s to go"
  status building "Building $(phase): ${e}s$eta" "$d" "$est"; sleep 2; done; }
# per-phase seconds, one line each in the build log ("time: compiling tests 41s"), so a slow build says where it went; a phase skipped because its inputs are the last good build's says so ("skip: ...")
TP=$(date +%s.%N); TN=; mark() { local n; n=$(date +%s.%N); [ -z "$TN" ] || printf 'time: %s %.0fs\n' "$TN" "$(awk -v a="$n" -v b="$TP" 'BEGIN{print a-b}')"; TP=$n; TN=$1; [ -z "$1" ] || echo "$1" > "$PH"; }
TK=
# a haiku on what this build adds (commits since MAIN_PREV, the tip built before), made by Haiku while the build runs; a miss costs nothing
HK=$(mktemp "$DEV/.haiku.XXXX"); HKP=
if [ -n "${MAIN_PREV:-}" ]; then timeout -k 2 30 "$HERE/build-haiku.sh" "$ROOT" "$MAIN_PREV" "$(git -C "$ROOT" rev-parse HEAD)" > "$HK" 2>/dev/null & HKP=$!; fi
cleanup() { kill $TK $HKP $(jobs -p) 2>/dev/null; [ -z "${BL:-}" ] || rm -rf "$BL"; rm -f "$ST" "$ST.$$" "$PH" "$HK"; [ -n "${D:-}" ] && rm -rf "$D"; [ -n "${BOXID:-}" ] && bo_finish "$BX" "$BOXID" "$BJOB"; rm -f "$LOG"
  for t in "${tds[@]}"; do [ -e "$t/.bpt-failed" ] || bpt_rm "$t"; done; }  # test temp dirs (below): a passing, interrupted or killed run leaves none; a failed one's stays
tds=()
trap cleanup EXIT
# The slot is held by the wrapper at the top (below); the compiler cache and the cargo -j (about 2 GB of free memory a job) are set here.
bq_cc; [ -n "$J" ] || J=$(bq_jobs)
mark "hub"
fail() { kill $TK 2>/dev/null
  why=$(grep -m1 '^error: gate test ' "$LOG" | cut -c1-110)
  [ -n "$why" ] || why=$(grep -m1 -E '^(error|test .* FAILED)' "$LOG" | cut -c1-110); printf '%s\n' "$1: ${why:-see the log}" > "$DEV/.last-failure"; cp "$LOG" "$DEV/.last-failure.log" 2>/dev/null
  status failed "Build failed in $1: ${why:-see $DEV/.last-failure.log}" 0 0; tail -20 "$LOG" >&2; [ -n "${BP_REMOTE_CORE:-}" ] || sleep 8; exit 1; }
skips=(); while IFS= read -r l; do case "$l" in ''|'#'*) ;; *) skips+=(--skip "$l");; esac; done < "$HERE/gate-skip.txt"
# cargo runs the tests and the builds one after another; here the tests of both crates are compiled at once (--no-run), then every test program runs at the same time, then the two fast builds
# (a running test program holds no cargo lock). Every test still runs and a red one still stops the build before anything is published.
# the hub says which commit it was compiled from (main.rs commit_of): the guard checks an update against it, so it is set here, not when the build is started
# Resolve once here. A Boat worker has no .git, so it gets both values from the caller.
if [ -z "${BP_REMOTE_CORE:-}" ]; then
  BACKPLANE_COMMIT=$(git -C "$ROOT" rev-parse --short HEAD) || exit 1
  BACKPLANE_DEV_VERSION=$(python3 "$HERE/dev-version.py" "$ROOT" "$BACKPLANE_COMMIT") || exit 1
  export BACKPLANE_COMMIT BACKPLANE_DEV_VERSION
  echo "build: dev $BACKPLANE_COMMIT based on $BACKPLANE_DEV_VERSION"
fi
ncpu=$(nproc); [ "$ncpu" -gt 28 ] && ncpu=28
CG() { (
  # Match land-gate's tests. A new commit alone must not dirty the test
  # harness or the debug hub Cargo builds for integration tests.
  if [ "$3" = test ]; then unset BACKPLANE_COMMIT BACKPLANE_DEV_VERSION; fi
  cd "$1" && CARGO_TARGET_DIR="$2" taskset -c 0-$((ncpu - 1)) nice -n 10 cargo "${@:3}" ) 9>&-; }  # fd 9 is the build slot (lib-buildslot.sh): this shell keeps it, no child may
# The window is built WITH the embedded Chromium (feature cef; docs/browser-gpui-cef.md) unless GPUI_FEATURES is set to something else (empty: none). CEF's distribution is cached once in
# CEF_PATH (the cef crate downloads it on the first build); if that build fails the window is built without it and says so in the Browser tab ("embedded browser unavailable").
FEATURES=${GPUI_FEATURES-cef}; export CEF_PATH=${CEF_PATH:-$HOME/.cache/backplane/cef-rs}
# BACKPLANE_DEV_PROFILE=1: a developer's own build with extreme profiling (feature dev-profile in the hub and the window; docs/DEV-PROFILE.md). Never set by
# a nightly or release (release.yml refuses a binary built with it: scripts/check-no-dev-profile.sh). Snapshots go to <home>/dev-profile/; read them with
# `backplane-hub dev-profile report`. The build is tagged with its commit and whether the tree had uncommitted changes (BACKPLANE_DEV_DIRTY).
DEVF=; HOSTF=()
if [ "${BACKPLANE_DEV_PROFILE:-}" = 1 ]; then DEVF=dev-profile; HOSTF=(--features dev-profile); FEATURES=${FEATURES:+$FEATURES,}dev-profile
  export BACKPLANE_DEV_DIRTY=$(git -C "$ROOT" diff --quiet HEAD 2>/dev/null && echo 0 || echo 1); echo "dev-build: dev-profile ON (hub, window and web; dirty=$BACKPLANE_DEV_DIRTY)" >&2
  # the web client with its profiler, into web/dist-dev-profile/ (never web/dist): the dev-profile hub serves it from there
  (cd "$ROOT/web" && bun build.ts --dev-profile) >&2 || echo "warning: the web client's dev-profile bundle did not build: the hub serves the plain one" >&2; fi
# the voice helper: the hub looks for `backplane-voice` beside itself
winstep() {
  mark "window"
  local BACKPLANE_COMMIT=   # the profiler reads the staged COMMIT for dev cuts
  if [ -n "$FEATURES" ] && ! CG "$ROOT/native/gpui" "$GT" build --profile "$PROFILE" $OFFLINE -j "$J" --features "$FEATURES" > "$LOG" 2>&1; then
    cp "$LOG" "$DEV/.cef-build.log" 2>/dev/null; echo "warning: the window did not build with $FEATURES (see $DEV/.cef-build.log): building it without${DEVF:+ cef}" >&2; FEATURES=$DEVF; FAILED_CEF=1
  fi
  if [ -z "$FEATURES" ] || [ -n "${FAILED_CEF:-}" ]; then CG "$ROOT/native/gpui" "$GT" build --profile "$PROFILE" $OFFLINE -j "$J" ${DEVF:+--features "$DEVF"} > "$LOG" 2>&1 || fail window; fi
  grep 'Finished .* profile' "$LOG" | tail -1 | sed 's/^ */build: window /'
}
# `backplane`, the guard (native/guard): a small crate of its own, built first
# the four builds: four crates, four target dirs, so no cargo lock is shared. When free memory is tight (under BQ_SEQ_BUILD_GB, default 24 GiB or 14 on warm Boat fast builds),
# finish host+guard+voice before linking/building the window so hub and gpui do not double peak RSS and trigger systemd-oomd.
buildall() {
  mark "builds"; local i jp=$(( (J + 1) / 2 )); [ "$jp" -lt 1 ] && jp=1; BL=$(mktemp -d "$DEV/.bl.XXXX"); local -a bp=() bn=()
  local seq=0; [ "$(bq_mem_gb)" -lt "$(bq_parallel_build_gb "$PROFILE" "$HT" "$GT")" ] && seq=1
  echo "build: jobs=$J sequential=$seq"
  if [ "$seq" = 1 ]; then
    ( CG "$ROOT/native/guard" "$UT" build --profile "$PROFILE" $OFFLINE -j "$jp" > "$BL/guard" 2>&1 ) & bp+=($!); bn+=(guard)
    ( CG "$ROOT/native/voice" "$VT" build --profile "$PROFILE" $OFFLINE -j "$jp" --bin backplane-voice > "$BL/voice" 2>&1 ) & bp+=($!); bn+=(voice)
    ( CG "$ROOT/native/host" "$HT" build --profile "$PROFILE" $OFFLINE -j "$J" --bin backplane-hub "${HOSTF[@]}" > "$BL/hub" 2>&1 ) & bp+=($!); bn+=(hub)
    for i in "${!bp[@]}"; do wait "${bp[$i]}" || { cp "$BL/${bn[$i]}" "$LOG"; rm -rf "$BL"; fail "${bn[$i]}"; }; done
    grep 'Finished .* profile' "$BL/hub" | tail -1 | sed 's/^ */build: hub /'
    rm -rf "$BL"; winstep
  else
    ( CG "$ROOT/native/guard" "$UT" build --profile "$PROFILE" $OFFLINE -j "$jp" > "$BL/guard" 2>&1 ) & bp+=($!); bn+=(guard)
    ( CG "$ROOT/native/host" "$HT" build --profile "$PROFILE" $OFFLINE -j "$jp" --bin backplane-hub "${HOSTF[@]}" > "$BL/hub" 2>&1 ) & bp+=($!); bn+=(hub)
    ( CG "$ROOT/native/voice" "$VT" build --profile "$PROFILE" $OFFLINE -j "$jp" --bin backplane-voice > "$BL/voice" 2>&1 ) & bp+=($!); bn+=(voice)
    local saved_j=$J; J=$jp; winstep; J=$saved_j; mark "waiting for hub and helpers"
    for i in "${!bp[@]}"; do wait "${bp[$i]}" || { cp "$BL/${bn[$i]}" "$LOG"; rm -rf "$BL"; fail "${bn[$i]}"; }; done
    grep 'Finished .* profile' "$BL/hub" | tail -1 | sed 's/^ */build: hub /'
    rm -rf "$BL"
  fi; }
# On a Boat box (every local slot taken, lib-boat.sh): this same script runs there with BP_REMOTE_CORE=1 (the tests and the four builds, no stage, no publish), its output
# comes back into $LOG, and the programs are copied back to $HT/$GT/$VT/$UT/$PROFILE, hashed on the box and again here. The stage, the smoke start and the publish below stay local.
boat_core() {
  BJOB="$(date +%s)-$$"; mark "boat"; local pullcef=0 ver RT body rc PULL f
  BOXID=$(bo_box "$BX") || { [ $? = 2 ] && { rc=$BOXID; BOXID=; bo_down "no box${rc:+: $rc}"; exit 98; }; BOXID=; bo_fault "$BX" "bp-build-$BX cannot be used"; exit 200; }
  bo_say "all build slots are busy: $([ "$GATE" = 1 ] && echo 'testing and ')building on Boat bp-build-$BX ($BOXID)"
  bo_keep "$BX" "$BOXID" "$BJOB"
  bo_sync "$BOXID" "$ROOT" "$BJOB" || { bo_fault "$BX" "could not copy the worktree to $BOXID"; exit 200; }
  if [ -n "$FEATURES" ]; then ver=$(sed -n 's/^pub const VERSION: &str = "\(.*\)";.*/\1/p' "$ROOT/native/gpui/src/viewers/cef.rs" | head -1); RT=${XDG_CACHE_HOME:-$HOME/.cache}/backplane/cef-runtime/$ver
    { [ -f "$RT/libcef.so" ] && [ -f "$RT/icudtl.dat" ]; } || pullcef=1; fi   # the Chromium runtime is already cached here, or it comes back with the window
  body="export BP_REMOTE_CORE=1 BQ_HELD=1 BACKPLANE_DEV_PROFILE=${BACKPLANE_DEV_PROFILE:-} BP_PULL_CEF=$pullcef PROFILE=$PROFILE BACKPLANE_COMMIT=${BACKPLANE_COMMIT:-} BACKPLANE_DEV_VERSION=$BACKPLANE_DEV_VERSION BUILD_ROOT=\$HOME/ws/src GPUI_DEV_DIR=\$BP_JOB/dev CEF_PATH=\$HOME/.cache/backplane/cef-rs"
  sk=; for k in hub window voice guard; do [ "${SKIP[$k]:-0}" = 1 ] && sk+="$k "; done; body+=" GATE_SKIP_SUITES='${sk% }'"
  [ "$GATE" = 0 ] || body+=" BP_GATE_TEST_SECS=$test_secs BP_TEST_REPORT_COMPILER=1"
  body+=" HOST_TARGET=\$HOME/target/native-host GPUI_TARGET=\$HOME/target/native-gpui VOICE_TARGET=\$HOME/target/native-voice GUARD_TARGET=\$HOME/target/native-guard"$'\n'"exec bash ~/ws/src/scripts/dev-build.sh$([ "$GATE" = 1 ] && echo ' --gate') --no-cut"
  bo_run "$BOXID" "$BJOB" "" "$body" > "$LOG" 2>&1; rc=$?
  [ "$rc" = 98 ] && { bo_fault "$BX" "the build could not run on $BOXID"; exit 200; }
  [ "$rc" = 0 ] || fail "$(phase)"
  grep -E '^(gate: |build: |time: (compiling tests|testing) )' "$LOG"
  if [ "$GATE" = 1 ] && [ "${ok:-0}" = 1 ] && [ "$(gate_clean_head)" = "$GATE_HEAD" ] && grep -Fxq "gate-compiler: $GATE_COMPILER" "$LOG"; then for k in hub window voice guard; do [ "${SKIP[$k]:-0}" = 1 ] || { g=$(grep "^gate: $k tests" "$LOG" | tail -1); case "$g" in *" 0 failed"*) gok_put "$k" "${KEY[$k]}" "$(git -C "$ROOT" rev-parse --short HEAD)" "$g (on Boat bp-build-$BX)";; esac; }; done; fi
  f=$(sed -n 's/^bp-features: //p' "$LOG" 2>/dev/null | tail -1); [ -z "$f" ] || FEATURES=$f   # (what the box ended up building the window with)
  mark "copying"; PULL=$(mktemp -d "$DEV/.pull.XXXX") || fail "create download directory"
  # The previous executables are a read-only basis for rsync. Reconstruct
  # into a separate directory and verify the complete files before installing.
  local basis=$PULL/basis
  mkdir -p "$basis"
  ln -sr "$HT" "$basis/native-host"; ln -sr "$GT" "$basis/native-gpui"
  ln -sr "$VT" "$basis/native-voice"; ln -sr "$UT" "$basis/native-guard"
  bo_pull "$BOXID" "$BJOB" /home/user/target "$PULL/files" "$basis" >> "$LOG" 2>&1 || { rm -rf "$PULL"; fail "copy from the box"; }
  # Cargo hard-links these names into deps/. Never overwrite those inodes.
  cpart() { mkdir -p "$2/$PROFILE" && cp --remove-destination "$PULL/files/$1/$PROFILE/$3" "$2/$PROFILE/" || fail "install $3"; }
  cpart native-host "$HT" backplane-hub; cpart native-gpui "$GT" backplane-gpui; cpart native-voice "$VT" backplane-voice; cpart native-guard "$UT" backplane
  if [ "$pullcef" = 1 ]; then cp -a --remove-destination "$PULL/files/native-gpui/$PROFILE/." "$GT/$PROFILE/" || fail "install CEF"; fi
  rm -rf "$PULL"; echo "built on Boat bp-build-$BX ($BOXID)" > "$DEV/.built-on-boat"; }
# land-gate and this builder share only successful suites on clean, matching trees.
. "$HERE/lib-gate-cache.sh"
if [ "$GATE" = 1 ]; then
  if [ "${BP_TEST_REPORT_COMPILER:-}" = 1 ] && signature=$(gate_compiler); then echo "gate-compiler: $signature"; fi
  if gate_keys; then ok=1; else ok=0; KEY=(); fi
  for k in hub window voice guard; do SKIP[$k]=0
    # a Boat box runs only what the caller has no pass for (GATE_SKIP_SUITES, set by boat_core): nothing is tested twice for one tree
    case " ${GATE_SKIP_SUITES:-} " in *" $k "*) SKIP[$k]=1; echo "skip: $k tests: the caller has a pass for these inputs"; continue;; esac
    if [ -n "${KEY[$k]:-}" ] && [ -z "${GATE_FULL:-}" ] && r=$(gok_get "$k" "${KEY[$k]}"); then SKIP[$k]=1
      echo "skip: $k tests: inputs identical (${KEY[$k]}) to the run that passed at $(printf '%s\n' "$r" | sed -n 2p); $(printf '%s\n' "$r" | sed -n 3p)"; fi; done
fi
# A green merge gate normally leaves no tests to run. Do not price it
# like the last full gate, or use a cache hit to predict a full rerun.
guess=150
if [ "$GATE" = 1 ]; then
  SECS+=".${SKIP[hub]}${SKIP[window]}${SKIP[voice]}${SKIP[guard]}"
  if [ "${SKIP[hub]}" = 1 ]; then guess=90; fi
fi
est=$(cat "$SECS" 2>/dev/null)
[[ "$est" =~ ^[1-9][0-9]*$ ]] || est=$guess
ticker & TK=$!
if [ -n "$BX" ]; then boat_core
elif [ "$GATE" = 1 ]; then
  mark "compiling tests"; LH=$(mktemp "$DEV/.t.XXXX"); LW=$(mktemp "$DEV/.t.XXXX"); LV=$(mktemp "$DEV/.t.XXXX"); LG=$(mktemp "$DEV/.t.XXXX"); ph=; pw=; pv=; pg=
  # Compile host+voice+guard tests first, then window (gpui) tests: running host and gpui `rustc --test` in parallel doubles peak RSS (~14-20 GiB) and pins bpbuild.slice at MemoryHigh.
  # Within host, pre-compile `--bin backplane-hub` (unit tests) before full `test --no-run` so Cargo does not run two ~7 GiB `src/main.rs` rustc processes in parallel (~14.4 GiB -> ~7.7 GiB) while still listing every workspace member and integration test in $LH.
  [ "${SKIP[hub]}" = 1 ] || { { CG "$ROOT/native/host" "$HT" test --locked $OFFLINE -j "$J" --no-run --bin backplane-hub > "$LH" 2>&1 && CG "$ROOT/native/host" "$HT" test --locked $OFFLINE -j "$J" --no-run > "$LH" 2>&1; } & ph=$!; }
  # the voice tests take env!("CARGO_BIN_EXE_backplane-voice"), which came out undefined through sccache ("not defined at compile time") and is fine without it; its deps are already built in $VT
  [ "${SKIP[voice]}" = 1 ] || { RUSTC_WRAPPER= CG "$ROOT/native/voice" "$VT" test --locked $OFFLINE -j "$J" --no-run > "$LV" 2>&1 & pv=$!; }
  [ "${SKIP[guard]:-0}" = 1 ] || { CG "$ROOT/native/guard" "$UT" test --locked $OFFLINE -j "$J" --no-run > "$LG" 2>&1 & pg=$!; }
  [ -z "$ph" ] || wait $ph || { cp "$LH" "$LOG"; rm -f "$LH" "$LW" "$LV" "$LG"; fail "hub tests"; }
  [ "${SKIP[window]}" = 1 ] || { CG "$ROOT/native/gpui" "$GT" test --locked $OFFLINE -j "$J" --no-run > "$LW" 2>&1 & pw=$!; }
  [ -z "$pw" ] || wait $pw || { cp "$LW" "$LOG"; rm -f "$LH" "$LW" "$LV" "$LG"; fail "window tests"; }
  [ -z "$pv" ] || wait $pv || { cp "$LV" "$LOG"; rm -f "$LH" "$LW" "$LV" "$LG"; fail "voice tests"; }
  [ -z "$pg" ] || wait $pg || { cp "$LG" "$LOG"; rm -f "$LH" "$LW" "$LV" "$LG"; fail "guard tests"; }
  [ -z "$ph" ] || grep 'Finished .* profile' "$LH" | tail -1 | sed 's/^ */build: hub tests /'
  [ -z "$pw" ] || grep 'Finished .* profile' "$LW" | tail -1 | sed 's/^ */build: window tests /'
  mark "testing"; names=(); pids=(); logs=(); st=(); dirs=(); bins=()
  # Cap per-binary libtest threads so concurrent test binaries (hub+window+voice+guard) do not spawn 6*32=192 threads on 32 cores and starve timing-sensitive tests.
  TT=${BP_TEST_THREADS:-$(( ncpu / 3 ))}; [ "$TT" -lt 4 ] && TT=4; [ "$TT" -gt 12 ] && TT=12
  # Bound execution, not compilation. Give each binary its own process group and escalate
  # if it ignores TERM. exec keeps the job PID pointing at timeout for cleanup.
  gate_test() {
    cd "$1" || exit 1
    export CARGO_MANIFEST_DIR="$1" TMPDIR="$2"; shift 2
    exec timeout --verbose --kill-after=10s "${test_secs}s" "$@"
  }
  gate_timeout() {
    local reason
    case "$1" in
      124) reason="timed out after ${test_secs}s";;
      137) reason="killed by SIGKILL (timeout ${test_secs}s + 10s grace or external kill)";;
      *) return 1;;
    esac
    echo "error: gate test ${2##*/} $reason" | tee -a "$3" >&2
    return 0
  }
  # each test program gets its own TMPDIR (tests make dirs under temp_dir() and never remove them; lib-buildslot.sh bpt_new), removed after a pass, kept (bounded) after a failure
  run() { n=$1; dir=$2; bin=$3; shift 3; l=$(mktemp "$DEV/.t.XXXX"); t=$(bpt_new); tds+=("$t"); RUST_TEST_THREADS="$TT" gate_test "$dir" "$t" "$bin" "$@" > "$l" 2>&1 9>&- & pids+=($!); names+=("$n"); logs+=("$l"); dirs+=("$dir"); bins+=("$bin")
    # a machine with fewer than 16 cores (a Boat box) runs the test programs one after another: side by side they starve each other's timing-sensitive tests (a recorder "that fails at once" is judged within 500 ms)
    if [ "$ncpu" -lt 16 ]; then wait "${pids[-1]}"; st[${#pids[@]}-1]=$?; fi; }
  if [ "${SKIP[hub]}" != 1 ]; then for x in $(sed -n 's/^ *Executable .*(\(.*\))$/\1/p' "$LH"); do run "hub tests" "$ROOT/native/host" "$x" "${skips[@]}"; done; fi
  if [ "${SKIP[window]}" != 1 ]; then for x in $(sed -n 's/^ *Executable .*(\(.*\))$/\1/p' "$LW"); do run "window tests" "$ROOT/native/gpui" "$x"; done; fi
  if [ "${SKIP[voice]}" != 1 ]; then for x in $(sed -n 's/^ *Executable .*(\(.*\))$/\1/p' "$LV"); do run "voice tests" "$ROOT/native/voice" "$x"; done; fi
  if [ "${SKIP[guard]:-0}" != 1 ]; then for x in $(sed -n 's/^ *Executable .*(\(.*\))$/\1/p' "$LG"); do run "guard tests" "$ROOT/native/guard" "$x"; done; fi
  rm -f "$LH" "$LW" "$LV" "$LG"
  for k in hub window voice guard; do
    [ "${SKIP[$k]}" = 1 ] || [[ " ${names[*]} " = *" $k tests "* ]] || { echo "error: no $k test binary discovered" > "$LOG"; fail "test discovery"; }
  done
  bad=; for i in "${!pids[@]}"; do
    if [ -n "${st[$i]+x}" ]; then rc=${st[$i]}; else wait "${pids[$i]}"; rc=$?; fi
    # If 1-3 tests failed under parallel desktop load, re-run only those exact tests isolated (--test-threads=1) before failing the gate.
    # A stalled binary may have printed FAILED for other tests before it hung.
    # Passing those alone can never certify the incomplete run.
    if [ "$rc" != 0 ] && ! gate_timeout "$rc" "${bins[$i]}" "${logs[$i]}" && [ -z "${BP_NO_FLAKE_RETRY:-}" ]; then
      mapfile -t ftests < <(sed -n 's/^test \([^ ]*\) \.\.\. FAILED$/\1/p' "${logs[$i]}")
      if [ "${#ftests[@]}" -ge 1 ] && [ "${#ftests[@]}" -le 3 ]; then
        rt=$(bpt_new); rl=$(mktemp "$DEV/.t.XXXX")
        if ( gate_test "${dirs[$i]}" "$rt" "${bins[$i]}" "${ftests[@]}" --exact --test-threads=1 ) > "$rl" 2>&1 9>&-; then
          echo "flake-retry passed (${names[$i]}): ${ftests[*]}"
          sed -i 's/^\(test result: \)FAILED\. \([0-9]*\) passed; \([0-9]*\) failed;/\1ok. \2 passed; 0 failed;/' "${logs[$i]}"
          rc=0; bpt_rm "$rt"
        else
          gate_timeout "$?" "${bins[$i]}" "$rl"
          cat "$rl" >> "${logs[$i]}"; bpt_end "$rt" 1
        fi
        rm -f "$rl"
      fi
    fi
    if [ "$rc" = 0 ]; then bpt_end "${tds[$i]}" 0; else [ -n "$bad" ] || bad=$i; bpt_end "${tds[$i]}" 1; fi
  done
  if [ -n "$bad" ]; then cp "${logs[$bad]}" "$LOG"; rm -f "${logs[@]}"; fail "${names[$bad]}"; fi
  # what ran, per suite (so two runs, here and on a Boat box, can be compared): "gate: hub tests 1234 passed, 0 failed, 3 ignored"
  GL=$(for n in "hub tests" "window tests" "voice tests" "guard tests"; do [ "${SKIP[${n% tests}]:-0}" = 1 ] && continue; for i in "${!names[@]}"; do [ "${names[$i]}" = "$n" ] && cat "${logs[$i]}"; done | awk -v n="$n" '/^test result:/ {p+=$4; f+=$6; g+=$8} END {printf "gate: %s %d passed, %d failed, %d ignored\n", n, p, f, g}'; done); [ -z "$GL" ] || echo "$GL"
  rm -f "${logs[@]}"
  if [ "$ok" = 1 ] && [ "$(gate_clean_head)" = "$GATE_HEAD" ]; then
    for k in hub window voice guard; do
      summary=$(printf '%s\n' "$GL" | grep -E "^gate: $k tests [1-9][0-9]* passed, 0 failed,") || continue
      gok_put "$k" "${KEY[$k]}" "${GATE_HEAD:0:10}" "$summary"
    done
  fi
  # the builds come after the tests, not beside them: a build at -j28 starves the timing-sensitive hub tests (reconnect_loses_nothing_under_streaming_load and others fail under that load)
  buildall
else
  buildall
fi
if [ -n "${BP_REMOTE_CORE:-}" ]; then   # on a Boat box: the programs and their hashes, for the caller to copy back (lib-boat.sh bo_pull); no stage here
  kill $TK 2>/dev/null; echo "bp-features: $FEATURES" >&2; T=$HOME/target; cd "$T" || exit 1
  fl=("${HT#$T/}/$PROFILE/backplane-hub" "${GT#$T/}/$PROFILE/backplane-gpui" "${VT#$T/}/$PROFILE/backplane-voice" "${UT#$T/}/$PROFILE/backplane")
  if [ "${BP_PULL_CEF:-0}" = 1 ] && [ -f "$GT/$PROFILE/libcef.so" ]; then for f in libcef.so resources.pak chrome_100_percent.pak chrome_200_percent.pak icudtl.dat v8_context_snapshot.bin; do fl+=("${GT#$T/}/$PROFILE/$f"); done
    for f in "$GT/$PROFILE/locales/"*.pak; do fl+=("${f#$T/}"); done; fi
  printf '%s\n' "${fl[@]}" > "$BP_JOB/artifacts"; sha256sum "${fl[@]}" > "$BP_JOB/sha256"; exit 0
fi
mark ""; rm -f "$DEV/.last-failure" "$DEV/.last-failure.log"
D=$(mktemp -d "$DEV/.stage.XXXX"); mark "stage"
cp "$HT/$PROFILE/backplane-hub" "$GT/$PROFILE/backplane-gpui" "$VT/$PROFILE/backplane-voice" "$UT/$PROFILE/backplane" "$D/"
cp "$ROOT/native/voice/vad/silero_vad.onnx" "$D/"   # dictation's VAD beside the helper, as in a release: local-install takes it (no download) when it matches its pin
# the embedded Chromium: libcef.so beside the window (it is linked with RUNPATH $ORIGIN); the rest of CEF's runtime (paks, icudtl.dat, locales, snapshot) is found in
# ~/.cache/backplane/cef-runtime/<version>, which is made once here from the build (libcef stripped: 1.4 GB with symbols, ~270 MB without), and builds link to that one libcef.
ver=$(sed -n 's/^pub const VERSION: &str = "\(.*\)";.*/\1/p' "$ROOT/native/gpui/src/viewers/cef.rs" | head -1); RT=${XDG_CACHE_HOME:-$HOME/.cache}/backplane/cef-runtime/$ver
if [ -n "$FEATURES" ] && { [ -f "$GT/$PROFILE/libcef.so" ] || [ -f "$RT/libcef.so" ]; }; then
  if [ ! -f "$RT/libcef.so" ] || [ ! -f "$RT/icudtl.dat" ]; then
    mkdir -p "$RT/locales"; for f in resources.pak chrome_100_percent.pak chrome_200_percent.pak icudtl.dat v8_context_snapshot.bin; do [ -f "$RT/$f" ] || cp "$GT/$PROFILE/$f" "$RT/"; done
    cp -n "$GT/$PROFILE/locales/"*.pak "$RT/locales/" 2>/dev/null; cp "$GT/$PROFILE/libcef.so" "$RT/libcef.so.tmp" && strip --strip-unneeded "$RT/libcef.so.tmp" 2>/dev/null; mv "$RT/libcef.so.tmp" "$RT/libcef.so"
  fi
  # CEF looks for icudtl.dat, the paks and the snapshot beside the libcef.so it was loaded from (the link's own directory, not the target's): link them all
  for f in libcef.so resources.pak chrome_100_percent.pak chrome_200_percent.pak icudtl.dat v8_context_snapshot.bin locales; do ln -s "$RT/$f" "$D/$f"; done
fi
mark "browser helper"
# the browser helper (tools/browser, bun): the hub looks for `backplane-browser` beside itself, and without one every Browser tab fails to open
command -v bun >/dev/null 2>&1 || { [ -x "${BUN_INSTALL:-$HOME/.bun}/bin/bun" ] && PATH=${BUN_INSTALL:-$HOME/.bun}/bin:$PATH; }   # bun's installer puts it here, on PATH only in login shells (a builder a hook started has none)
command -v bun >/dev/null 2>&1 && { . "$ROOT/scripts/bun-pin.sh"; bun_pin_check bun; }   # a release builds it with deploy/bun-version's Bun
if command -v bun >/dev/null 2>&1 && ( cd "$ROOT/tools/browser" && bun install --frozen-lockfile >/dev/null 2>&1 && bun build.ts "$D/backplane-browser" >/dev/null 2>&1 ); then :
else prev=$DEV/builds/$(head -1 "$DEV/CURRENT" 2>/dev/null)/backplane-browser; [ -x "$prev" ] && cp "$prev" "$D/" || echo "warning: no browser helper built (bun missing or the build failed) and none to reuse" >&2; fi
# Keep the opt-in dev Python environment, but stage the matching native
# renderer when available. An explicit release bundle still takes priority.
if [ -z "${SEXCRANDR_BUNDLE:-}" ] && [ -x "$DEV/sexcrandr/backplane-sexcrandr" ]; then
  studio=$(sh "$ROOT/scripts/build-sexcrandr.sh" --dev-path)
  if [ -x "$studio/backplane-sexcrandr" ]; then
    cp -a "$studio/." "$D/" || exit 1
    if [ -d "$DEV/sexcrandr/sexcrandr-venv" ]; then cp -a "$DEV/sexcrandr/sexcrandr-venv" "$D/" || exit 1; fi
  fi
fi
mark "step mesher"
# the STEP mesher (native/step2glb, OpenCascade natively): the hub looks for `backplane-step2glb` beside itself; without one every STEP goes to
# FreeCAD, seconds each. Built against the system's OpenCascade here (libocct-*-dev), kept between builds of the same sources.
if sh "$ROOT/scripts/build-step2glb.sh" "$D/backplane-step2glb" > /dev/null 2> "$DEV/.step2glb-build.log"; then :
else prev=$DEV/builds/$(head -1 "$DEV/CURRENT" 2>/dev/null)/backplane-step2glb; [ -x "$prev" ] && cp "$prev" "$D/" || echo "warning: no STEP mesher built (see $DEV/.step2glb-build.log) and none to reuse: STEP files go to FreeCAD" >&2; fi
mark "kicad blood"
# KiCad Blood's CLI, IPC server and library beside the hub and the client, from the commit the client's editor is pinned to. A build before is
# reused only at that same commit: another one may speak a different ABI.
if bash "$ROOT/scripts/build-kicad-blood.sh" "$D/kicad-blood" > "$DEV/.kicad-blood-build.log" 2>&1; then :
else prev=$DEV/builds/$(head -1 "$DEV/CURRENT" 2>/dev/null)/kicad-blood; rm -rf "$D/kicad-blood"
  if [ -s "$prev/REVISION" ] && [ "$(cat "$prev/REVISION")" = "$(. "$ROOT/scripts/lib-blood.sh"; blood_rev)" ]; then cp -r "$prev" "$D/kicad-blood"
  else echo "warning: no KiCad Blood runtime built (see $DEV/.kicad-blood-build.log) and none of this commit to reuse: the native KiCad editor will not start" >&2; fi; fi
mark "assets"
A=${ASSETS:-$DEV/builds/$(head -1 "$DEV/CURRENT" 2>/dev/null)/assets}; [ -d "$A" ] && cp -r "$A" "$D/assets"
# the generated assets the client draws come from this checkout (assets/GENERATED.md: kept in the repo), never only from the build before: a build that carried the
# old icons.json forward drew nothing for the icons added since (usb, plug, presentation: four blank project marks on Nov 11)
mkdir -p "$D/assets"; cp "$ROOT/assets/icons.json" "$D/assets/icons.json" || { echo "dev-build: assets/icons.json missing from the checkout" >&2; exit 1; }
[ -d "$ROOT/assets/cat-rigs" ] && { rm -rf "$D/assets/cat-rigs"; cp -r "$ROOT/assets/cat-rigs" "$D/assets/cat-rigs"; }
mark "kistack"
sh "$ROOT/scripts/build-kistack.sh" "$D/kistack" >/dev/null || { echo "dev-build: KiStack missing or not the pinned commit (deploy/kistack.lock)" >&2; exit 1; }
printf '%s\n' "$BACKPLANE_COMMIT" > "$D/COMMIT"
# a build without the Browser is not published: the person's Browser tab and the agents' preview_* tools would stop working with no error until the next build
# (the window built without cef, the runtime missing or a link to it broken, or no browser helper). GPUI_FEATURES set to something without cef opts out.
case " ${GPUI_FEATURES-cef} " in *cef*) miss=
  case " $FEATURES " in *cef*) ;; *) miss="the window built without cef (see $DEV/.cef-build.log)";; esac
  for f in libcef.so resources.pak icudtl.dat v8_context_snapshot.bin locales/en-US.pak backplane-browser; do [ -e "$D/$f" ] || miss="$miss${miss:+, }no $f"; done
  if [ -n "$miss" ]; then case " $FEATURES " in *cef*) echo "error: $miss" > "$LOG";; *) cp "$DEV/.cef-build.log" "$LOG" 2>/dev/null;; esac; fail "browser: $miss"; fi;;
esac
[ -z "$HKP" ] || wait "$HKP" 2>/dev/null; [ -s "$HK" ] && cp "$HK" "$D/HAIKU"
# the last gate: this hub, under this guard, starts and restarts on a real-shaped home, and the build now current can still read what it wrote. Nothing is published otherwise.
if [ -z "${SKIP_SMOKE:-}" ] || [ -n "$BX" ]; then   # (a build made on a Boat box is always smoke-started here, whatever SKIP_SMOKE says)
  # The smoke start can be skipped when the hub's inputs and the guard's are those of the last smoke start that passed (the binaries differ only in the commit they name); logged
  SK=; [ -n "${KEY[hub]:-}" ] && SK="${KEY[guard_build]}-${KEY[hub]}-${DEVF:-default}-$BACKPLANE_DEV_VERSION"
  if [ -n "$SK" ] && [ -z "${GATE_FULL:-}" ] && [ -z "$BX" ] && r=$(gok_get smoke "$SK"); then echo "skip: smoke start: hub and guard inputs identical ($SK) to the smoke start that passed at $(printf '%s\n' "$r" | sed -n 2p)"
  else
  mark "smoke start"
  SMOKE_DIR="$DEV" "$HERE/smoke-start.sh" "$D" "$DEV/builds/$(head -1 "$DEV/CURRENT" 2>/dev/null)" > "$LOG" 2>&1 || fail "smoke start"
  [ -z "$SK" ] || [ "$(gate_clean_head)" != "$GATE_HEAD" ] || gok_put smoke "$SK" "$(git -C "$ROOT" rev-parse --short HEAD)" ""
  fi
fi
# --no-cut (land.sh's and e2e-linux.sh's gate): nothing reads the stage afterwards, so the EXIT trap removes it (it was kept, one 243 MB folder per land, and 535 piled up by Nov 16); KEEP_STAGE=1 keeps it
finish_time() {
  local elapsed=$(( $(date +%s) - start ))
  echo "time: total ${elapsed}s"
  [ "$elapsed" -lt 1 ] || echo "$elapsed" > "$SECS"
}
kill "$TK" 2>/dev/null; wait "$TK" 2>/dev/null; TK=
[ "$CUT" = 0 ] && { mark ""; finish_time; if [ -n "${KEEP_STAGE:-}" ]; then echo "built in $D"; D=; fi; exit 0; }
status ready "Build $(cat "$D/COMMIT") ready: publishing" "$est" "$est"; mark "publish"
"$HERE/dev-cut.sh" "$D" 9>&-; rc=$?; mark ""; [ "$rc" != 0 ] || finish_time; exit $rc
