#!/bin/bash
# scripts/cargo-q's killed-compiler result, against a stand-in cargo (no build, no Boat): a hub harness compile whose rustc ended by SIGKILL is
# exit 95 on a Boat box (BP_ON_BOAT) with one line saying so, and stays 101 with the same line elsewhere; a compile error, a failing test and a
# pass are what they were (101, 101, 0), and the full suite runs once after a harness that compiled.
set -u
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../.." && pwd)
. "$ROOT/scripts/lib-bptmp.sh"
T=$(mktemp -d "${BP_TMP:-$HOME/.cache/bp-tmp}/cargo-q-oom.XXXXXX"); trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/w/native/host" "$T/target" "$T/bpt"
cat > "$T/bin/cargo" <<'EOS'
#!/bin/bash
echo "$*" >> "$CALLS"
case " $* " in *" --no-run "*) mode=$HARNESS;; *) mode=$SUITE;; esac
case "$mode" in
  killed) echo "error: could not compile \`backplane-hub\` (bin \"backplane-hub\" test); 298 warnings emitted" >&2; echo >&2; echo "Caused by:" >&2
          echo "  process didn't exit successfully: \`/home/user/ws/src/scripts/sccache-tmp /usr/local/rustup/toolchains/1.100.0/bin/rustc --crate-name backplane_hub --edition=2021 src/main.rs\` (signal: 9, SIGKILL: kill)" >&2; exit 101;;
  error)  echo "error[E0425]: cannot find value \`x\` in this scope" >&2; echo "error: could not compile \`backplane-hub\` (bin \"backplane-hub\" test) due to 1 previous error" >&2; exit 101;;
  testfail) echo "test result: FAILED. 1 passed; 1 failed" ; echo "error: test failed, to rerun pass \`-p backplane-hub --bin backplane-hub\`" >&2; exit 101;;
  ok) exit 0;;
esac
EOS
chmod +x "$T/bin/cargo"
fails=0; ok() { if [ "$1" = 0 ]; then echo "ok   $2"; else echo "FAIL $2"; fails=$((fails + 1)); fi; }
run() { # run HARNESS SUITE [ENV=VAL...]: cargo-q test --locked --offline in a stand-in native/host; its stderr in $T/err, its exit code returned
  local h=$1 s=$2; shift 2; : > "$T/calls"
  (cd "$T/w/native/host" && env -u BP_ON_BOAT -u BP_BOAT_IDX -u BP_TEST_REPORT_COMPILER PATH="$T/bin:$PATH" CALLS="$T/calls" HARNESS=$h SUITE=$s BQ_HELD=1 NO_SCCACHE=1 \
    CARGO_TARGET_DIR="$T/target" BPT_BASE="$T/bpt" BPT_KEEP=0 "$@" bash "$ROOT/scripts/cargo-q" test --locked --offline > "$T/out" 2> "$T/err"); }
line='cargo-q: the compiler was killed (SIGKILL), .*out of memory.*: this is not a result for the change'
run killed ok BP_ON_BOAT=1; rc=$?
[ $rc = 95 ] && grep -q "$line" "$T/err" && grep -q 'on a Boat box with [0-9]* GiB' "$T/err" && [ "$(wc -l < "$T/calls")" = 1 ]; ok $? "on a Boat box, a killed harness compile is exit 95, said in one line, and the suite does not run (rc $rc)"
grep -q 'signal: 9, SIGKILL' "$T/err"; ok $? "cargo's own log is still shown"
run killed ok; rc=$?
[ $rc = 101 ] && grep -q "$line" "$T/err" && ! grep -q 'Boat box' "$T/err"; ok $? "off Boat the same line is said and the exit code stays 101 (rc $rc)"
run error ok BP_ON_BOAT=1; rc=$?
[ $rc = 101 ] && ! grep -q 'compiler was killed' "$T/err" && [ "$(wc -l < "$T/calls")" = 1 ]; ok $? "a compile error on a Boat box stays 101, with no such line (rc $rc)"
run ok testfail BP_ON_BOAT=1; rc=$?
[ $rc = 101 ] && ! grep -q 'compiler was killed' "$T/err" && [ "$(wc -l < "$T/calls")" = 2 ]; ok $? "a failing test on a Boat box stays 101 (rc $rc)"
run ok ok BP_ON_BOAT=1; rc=$?
[ $rc = 0 ] && [ "$(wc -l < "$T/calls")" = 2 ] && sed -n 1p "$T/calls" | grep -q -- '--no-run --bin backplane-hub' && ! sed -n 2p "$T/calls" | grep -q -- '--no-run'; ok $? "a pass: the harness, then the whole suite once (rc $rc)"
[ "$fails" = 0 ] && echo "cargo-q-oom: all passed" || { echo "cargo-q-oom: $fails failed"; exit 1; }
