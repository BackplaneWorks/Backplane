#!/bin/bash
# scripts/cargo-q's killed-compiler result, against a stand-in cargo (no build, no Boat): a hub harness compile whose rustc ended by SIGKILL is
# exit 95 on a Boat box (BP_ON_BOAT) with one line saying so, and stays 101 with the same line elsewhere; a compile error, a failing test and a
# pass are what they were (101, 101, 0), and the full suite runs once after a harness that compiled. A run with a filter or --bin builds
# the harness first on a small box, and only there, at the normal -j; when its compiler was killed (the
# plain suite too), once more at -j 1 without the incremental state it was killed with, and only a second kill is 95.
# --check-bins (the merge gate's): the harness, `check --bins`, the suite, in that order in one run; a failure of any ends it.
set -u
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../.." && pwd)
. "$ROOT/scripts/lib-bptmp.sh"
T=$(mktemp -d "${BP_TMP:-$HOME/.cache/bp-tmp}/cargo-q-oom.XXXXXX"); trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/w/native/host" "$T/target" "$T/bpt"
cat > "$T/bin/cargo" <<'EOS'
#!/bin/bash
echo "$*" >> "$CALLS"
case " $* " in *" --no-run "*) mode=$HARNESS; [ "$(grep -c -- --no-run "$CALLS")" = 1 ] || mode=${HARNESS2:-$HARNESS};; " check "*) mode=${BINS:-ok};; *) mode=$SUITE;; esac
# "state": killed as long as the state OLD marks is there, else a new state is written; both as rustc does (a session folder that stays s-*-working when killed)
inc=$CARGO_TARGET_DIR/debug/incremental; hub=$inc/backplane_hub-aaa
if [ "$mode" = state ]; then
  if [ "${CARGO_INCREMENTAL:-}" = 0 ]; then mode=ok
  elif [ -e "$hub/OLD" ]; then mkdir -p "$hub/s-new-1-working"; mode=killed; [ -z "${BUSY:-}" ] || { exec 7<"$CARGO_TARGET_DIR/debug/.cargo-build-lock"; flock 7; sleep 20 & }
  else mkdir -p "$hub/s-new-2-done"; mode=ok; fi
fi
echo "${CARGO_INCREMENTAL:-on}" >> "$CALLS.inc"
case "$mode" in
  killed) echo "error: could not compile \`backplane-hub\` (bin \"backplane-hub\" test); 298 warnings emitted" >&2; echo >&2; echo "Caused by:" >&2
          echo "  process didn't exit successfully: \`/home/user/ws/src/scripts/sccache-tmp /usr/local/rustup/toolchains/1.100.0/bin/rustc --crate-name backplane_hub --edition=2021 src/main.rs -C incremental=$inc -L x\` (signal: 9, SIGKILL: kill)" >&2; exit 101;;
  error)  echo "error[E0425]: cannot find value \`x\` in this scope" >&2; echo "error: could not compile \`backplane-hub\` (bin \"backplane-hub\" test) due to 1 previous error" >&2; exit 101;;
  testfail) echo "test result: FAILED. 1 passed; 1 failed" ; echo "error: test failed, to rerun pass \`-p backplane-hub --bin backplane-hub\`" >&2; exit 101;;
  ok) exit 0;;
esac
EOS
# the memory cargo-q reads (MemAvailable), in GB: MEM, 12 when not given
cat > "$T/bin/awk" <<'EOS'
#!/bin/bash
case "$1" in *MemAvailable*) echo "${MEM:-12}"; exit;; esac
exec "$REAL_AWK" "$@"
EOS
chmod +x "$T/bin/cargo" "$T/bin/awk"; REAL_AWK=$(command -v awk); export REAL_AWK
fails=0; ok() { if [ "$1" = 0 ]; then echo "ok   $2"; else echo "FAIL $2"; fails=$((fails + 1)); fi; }
args=(--locked --offline)
run() { # run HARNESS SUITE [ENV=VAL...]: cargo-q test "${args[@]}" in a stand-in native/host; its stderr in $T/err, its exit code returned
  local h=$1 s=$2; shift 2; : > "$T/calls"; : > "$T/calls.inc"
  (cd "$T/w/native/host" && env -u BP_ON_BOAT -u BP_BOAT_IDX -u BP_TEST_REPORT_COMPILER PATH="$T/bin:$PATH" CALLS="$T/calls" HARNESS=$h SUITE=$s BQ_HELD=1 NO_SCCACHE=1 \
    CARGO_TARGET_DIR="$T/target" BPT_BASE="$T/bpt" BPT_KEEP=0 "$@" bash "$ROOT/scripts/cargo-q" test "${args[@]}" > "$T/out" 2> "$T/err"); }
line='cargo-q: the compiler was killed (SIGKILL), .*out of memory.*: this is not a result for the change'
run killed ok BP_ON_BOAT=1; rc=$?
[ $rc = 95 ] && grep -q "$line" "$T/err" && grep -q 'on a Boat box with [0-9]* GiB' "$T/err" && [ "$(grep -c -- '--no-run' "$T/calls")" = 2 ] && [ "$(wc -l < "$T/calls")" = 2 ]; ok $? "on a small Boat box, a twice killed harness compile is exit 95, and the suite does not run (rc $rc)"
grep -q 'signal: 9, SIGKILL' "$T/err"; ok $? "cargo's own log is still shown"
run killed ok; rc=$?
[ $rc = 101 ] && grep -q "$line" "$T/err" && ! grep -q 'Boat box' "$T/err"; ok $? "off Boat the same line is said and the exit code stays 101 (rc $rc)"
run error ok BP_ON_BOAT=1; rc=$?
[ $rc = 101 ] && ! grep -q 'compiler was killed' "$T/err" && [ "$(wc -l < "$T/calls")" = 1 ]; ok $? "a compile error on a Boat box stays 101, with no such line (rc $rc)"
run ok testfail BP_ON_BOAT=1; rc=$?
[ $rc = 101 ] && ! grep -q 'compiler was killed' "$T/err" && [ "$(wc -l < "$T/calls")" = 2 ]; ok $? "a failing test on a Boat box stays 101 (rc $rc)"
run ok ok BP_ON_BOAT=1; rc=$?
[ $rc = 0 ] && [ "$(wc -l < "$T/calls")" = 2 ] && sed -n 1p "$T/calls" | grep -q -- '--no-run --bin backplane-hub' && ! sed -n 2p "$T/calls" | grep -q -- '--no-run'; ok $? "a pass: the harness, then the whole suite once (rc $rc)"
# focused runs. first ARGS...: the first cargo call of `cargo-q test ARGS` when all goes well, and how many calls there were
first() { args=("$@"); run ok ok BP_ON_BOAT=1 MEM=${MEM:-12}; echo "$(wc -l < "$T/calls" | tr -d ' ') $(head -n 1 "$T/calls")"; }
h='--no-run --bin backplane-hub'
n=$(. "$ROOT/scripts/lib-buildslot.sh"; PATH="$T/bin:$PATH" bq_jobs)   # the normal -j with 12 GB
[ "$n" -gt 1 ]; ok $? "the normal -j is more than one here ($n)"
is() { [ "$2" = "$3" ]; ok $? "$1${4:+ }${4:-} ($2)"; }
is "a filter: the harness first, alone" "$(first --locked kicad::kedit)" "2 test -j $n --locked $h"
[ "$(sed 's/ -j [0-9]*//' "$T/calls" | sed -n 2p)" = 'test --locked kicad::kedit' ]; ok $? "then the run as it was asked for"
is "--bin backplane-hub with a filter" "$(first --locked --bin backplane-hub kicad::kedit -- --nocapture)" "2 test -j $n --locked $h"
is "--bins" "$(first --bins)" "2 test -j $n $h"
is "what decides the build goes along" "$(first --release --features a,b --target=t x)" "2 test -j $n --release --features a,b --target=t $h"
is "a name after an option is no choice of a target" "$(first --test one --bin backplane-hub)" "2 test -j $n $h"
for a in '--lib x' '--test one' '--bin other' '--bin=other' '--doc' '-p bp-plat' '--package=bp-plat x' '--workspace'; do
  r=$(first $a); case "$r" in "1 test "*"$a") r=0;; *) r=1;; esac; ok $r "no hub harness in it, or not known: as it was: $a"; done
r=$(first -j 3 --bin backplane-hub x); is "an explicit -j is kept" "$r" "1 test -j 3 --bin backplane-hub x"
r=$(MEM=28 first --bin backplane-hub x); case "$r" in "1 test "*) r=0;; *) r=1;; esac; ok $r "a large box: as it was"
args=(--locked --bin backplane-hub x)
jobs() { sed -n 's/^test -j \([0-9]*\) .*/\1/p' "$T/calls" | tr '\n' ' '; }
lines() { grep -c 'the compiler was killed' "$T/err"; }
run killed ok BP_ON_BOAT=1 HARNESS2=ok; rc=$?
[ $rc = 0 ] && [ "$(grep -c -- --no-run "$T/calls")" = 2 ] && [ "$(wc -l < "$T/calls")" = 3 ] && [ "$(jobs)" = "$n 1 $n " ] && [ "$(sed -n 3p "$T/calls")" = "test -j $n --locked --bin backplane-hub x" ]
ok $? "killed once: compiled again at -j 1, then the run as asked for, exit 0 (rc $rc, -j $(jobs))"
[ "$(lines)" = 1 ] && grep -q "$line.*; .*, compiling it once more here at -j 1" "$T/err"; ok $? "and said in one line"
run killed ok BP_ON_BOAT=1; rc=$?
[ $rc = 95 ] && [ "$(wc -l < "$T/calls")" = 2 ] && [ "$(jobs)" = "$n 1 " ] && [ "$(lines)" = 2 ]; ok $? "killed twice is exit 95, and no test runs (rc $rc)"
run killed ok BP_ON_BOAT=1 HARNESS2=error; rc=$?
[ $rc = 101 ] && [ "$(wc -l < "$T/calls")" = 2 ] && grep -q 'E0425' "$T/err"; ok $? "a compile error in the second try is 101, and shown (rc $rc)"
run killed ok BP_ON_BOAT=1 MEM=28; rc=$?; [ "$(wc -l < "$T/calls")" = 1 ]; ok $? "a large box: no second try of a focused run"
# the old state: killed only while it is there
inc=$T/target/debug/incremental
old() { rm -rf "$T/target/debug"; mkdir -p "$inc/backplane_hub-aaa/s-old-0-x" "$inc/backplane_hub-bbb/s-old-0-working" "$inc/bp_plat-ccc/s-old-0-x"; touch "$inc/backplane_hub-aaa/OLD" "$T/target/debug/.cargo-lock" "$T/target/debug/.cargo-build-lock"
  touch -d '1 hour ago' "$inc/backplane_hub-bbb/s-old-0-working"; }
others() { [ -d "$inc/backplane_hub-bbb/s-old-0-working" ] && [ -d "$inc/bp_plat-ccc/s-old-0-x" ]; }
for a in '--locked' '--locked --bin backplane-hub x'; do args=($a); old; run state ok BP_ON_BOAT=1; rc=$?
  [ $rc = 0 ] && [ "$(grep -c -- --no-run "$T/calls")" = 2 ] && [ "$(wc -l < "$T/calls")" = 3 ] && sed -n 2p "$T/calls" | grep -q '^test -j 1 '; ok $? "$a: killed on an old state, the second try passes (rc $rc)"
  [ ! -e "$inc/backplane_hub-aaa/OLD" ] && [ ! -e "$inc/backplane_hub-aaa/s-old-0-x" ] && [ -d "$inc/backplane_hub-aaa/s-new-2-done" ]; ok $? "$a: the state is a new one"
  others; ok $? "$a: the state of the other build of the hub and of another crate is untouched"
  [ "$(lines)" = 1 ] && grep -q "$line.*; its old incremental state is removed, compiling it once more" "$T/err" && [ "$(sort -u "$T/calls.inc")" = on ]; ok $? "$a: said in one line, incremental stays on"
done
old; run state ok BP_ON_BOAT=1 BUSY=1; rc=$?
[ $rc = 0 ] && [ -e "$inc/backplane_hub-aaa/OLD" ] && others && grep -q 'so none is used' "$T/err" && [ "$(tr '\n' ' ' < "$T/calls.inc")" = 'on 0 0 ' ]; ok $? "cargo's lock is taken: nothing is removed, the second try and the run go without a state (rc $rc)"
old; run state ok; rc=$?; [ "$(wc -l < "$T/calls")" = 1 ] && [ -e "$inc/backplane_hub-aaa/OLD" ]; ok $? "off Boat nothing is removed"
args=(--locked); old; run state ok; rc=$?; [ $rc = 101 ] && [ "$(wc -l < "$T/calls")" = 1 ] && [ -e "$inc/backplane_hub-aaa/OLD" ]; ok $? "nor by a plain suite there (rc $rc)"
old; run error ok BP_ON_BOAT=1; [ -e "$inc/backplane_hub-aaa/OLD" ] && others; ok $? "a compile error removes nothing"
rm -rf "$T/target/debug"; args=(--locked --bin backplane-hub x)
run error ok BP_ON_BOAT=1; rc=$?
[ $rc = 101 ] && ! grep -q 'compiler was killed' "$T/err"; ok $? "its compile error stays 101 (rc $rc)"
run ok testfail BP_ON_BOAT=1; rc=$?
[ $rc = 101 ] && ! grep -q 'compiler was killed' "$T/err"; ok $? "its failing test stays 101 (rc $rc)"
run ok ok; rc=$?
[ $rc = 0 ] && [ "$(wc -l < "$T/calls")" = 1 ] && ! grep -q 'hub harness' "$T/err"; ok $? "off Boat a focused run is one call, as before, also with little memory (rc $rc)"
# --check-bins
args=(--locked --offline --check-bins -- --skip a --check-bins)
steps() { sed 's/ -j [0-9]*//' "$T/calls" | tr '\n' '|'; }
h='test --locked --offline --no-run --bin backplane-hub|'; c='check --locked --offline --bins|'; s='test --locked --offline -- --skip a --check-bins|'
run ok ok; is "--check-bins: the harness, the programs, the suite (what follows -- is the tests')" "$? $(steps)" "0 $h$c$s"
run ok ok BP_ON_BOAT=1; is "the same on a small Boat box" "$? $(steps)" "0 $h$c$s"
[ "$(jobs)" = "1 $n " ] && grep -q "^check -j $n " "$T/calls"; ok $? "there the harness alone is compiled at -j 1"
args=(--locked --offline --check-bins -- --skip 'x -jobs'); run ok ok; is "a skip that looks like a job count changes nothing" "$? $(steps)" "0 $h${c}test --locked --offline -- --skip x -jobs|"
args=(--locked --offline --check-bins -- --skip a --check-bins)
run ok ok BINS=error; is "a program that does not compile without cfg(test) is 101, and no test runs" "$? $(steps)" "101 $h$c"
grep -q 'E0425' "$T/err"; ok $? "its compiler output is shown"
run ok testfail; is "a failing test is 101" "$? $(steps)" "101 $h$c$s"
run error ok; is "a harness that does not compile is 101, and nothing else runs" "$? $(steps)" "101 $h"
run killed ok BP_ON_BOAT=1; is "a harness killed twice on a small box is 95, and nothing else runs" "$? $(steps)" "95 $h$h"
run killed ok BP_ON_BOAT=1 HARNESS2=ok; is "killed once, the second try goes on with the programs and the suite" "$? $(steps)" "0 $h$h$c$s"
for a in '--locked --check-bins x' '--check-bins --bin backplane-hub' '-j 3 --check-bins' '--check-bins --release'; do args=($a)
  run ok ok; rc=$?; [ $rc = 2 ] && [ ! -s "$T/calls" ] && grep -q -- '--check-bins goes only with the plain suite' "$T/err"; ok $? "refused, never left out: $a (rc $rc)"; done
(cd "$ROOT/native/host" && . "$ROOT/scripts/lib-buildslot.sh" && bo_cargo_ok test --locked --offline --check-bins -- --skip a && [ "$(bo_key test --locked --offline --check-bins -- --skip a)" = native-host.build ] && bq_weight "$PWD" cargo-q test --locked --offline --check-bins -- --skip a && [ "${REPLY%% *}" = "$BQ_MB_HUB_TEST" ])
ok $? "a Boat box may take it, as the hub's test build, and it weighs what a hub test does"
[ "$fails" = 0 ] && echo "cargo-q-oom: all passed" || { echo "cargo-q-oom: $fails failed"; exit 1; }
