#!/bin/bash
# Two builds that do not fit in memory together never run at once (scripts/lib-buildmem.sh, scripts/lib-buildslot.sh bq_run). Stand-in jobs that say how much
# they need and only sleep: nothing is compiled, no memory is taken. Its own lock dir; every case at the same time, about 20 s. Linux.
#   bash test/land/build_memory_test.sh [CASE...]
#   BQ_SCRIPTS=DIR   the scripts to test (default: this checkout's)
set -eu
S=$(cd "${BQ_SCRIPTS:-$(dirname "$0")/../../scripts}" && pwd); . "$S/lib-buildslot.sh"
[ -r /proc/locks ] || { echo "build_memory_test: only on Linux"; exit 0; }
root=$(mktemp -d "$BP_TMP/mem.XXXXXX"); pids=(); trap 'rm -rf "$root"' EXIT
unset BQ_FAIR BQ_MAIN BQ_OFFLOAD BQ_OFFLOAD_AFTER BQ_WAIT_MAX BP_NO_BOAT BP_ON_BOAT BQ_JOB_MB BQ_JOB_NAME BQ_JOB_FILE BQ_JOB_ID BQ_FILE_MB
export BQ_NO_SCOPE=1 GPUI_DEV_DIR=$root/dev BUILD_SLOTS=2 BQ_FIT_MB=24342 BQ_SLICE_DIR=$root/noslice
cat > "$root/q" <<'Q'
#!/bin/bash
. "$1/lib-buildslot.sh"
bq_run "" sh -c 'echo "+$1" >> "$BUILD_LOCK_DIR/order"; sleep "$2"; echo "-$1" >> "$BUILD_LOCK_DIR/order"' sh "$2" "$3"
Q
new() { d=$root/$1; mkdir "$d"; : > "$d/order"; case=$1; }
fail() { echo "build_memory: FAILED: $case: $*" >&2; tail -n +1 "$d"/*.log >&2 2> /dev/null || :; exit 1; }
q() { local n=$1 mb=$2 s=$3; shift 3; env BUILD_LOCK_DIR="$d" BQ_JOB_MB="$mb" BQ_JOB_NAME="job $n" "$@" bash "$root/q" "$S" "$n" "$s" > "$d/$n.log" 2>&1 & pids+=($!); }
got() { tr '\n' ' ' < "$d/order"; }
await() { local i; for ((i = 0; i < 200; i++)); do ! grep -qxF -- "$1" "$d/order" || return 0; sleep 0.1; done; fail "no $1 in 20 s: $(got)"; }   # +NAME or -NAME
is() { [ "$(got)" = "$1 " ] || fail "order: $(got), not $1"; }

heavy() { q a 13000 2; await +a; q b 13000 0.1; await -b; is "+a -a +b -b"
  grep -q 'the memory is not free: job b (up to 12.7 GB) does not fit beside job a (12.7 GB)' "$d/b.log" || fail "why it waits is not said"
  [ -z "$(ls "$d" | grep -E '^(job|line)\.')" ] || fail "left behind: $(ls "$d")"; }
together() { q a 13000 3; await +a; q b 9000 0.1; await -a; is "+a +b -b -a"; }      # 13000 + 9000 + 2048 fits
at_once() { local i; for i in 1 2 3 4; do q "j$i" 13000 0.5; done; for i in 1 2 3 4; do await "-j$i"; done   # all look at the same moment
  [ "$(sed 's/[0-9]//' "$d/order" | uniq -d)" = "" ] || fail "two at once: $(got)"; }
alone() { q a 40000 0.1; await -a; is "+a -a"; }      # with nothing beside it, whatever it says
small_first() { q a 13000 4; await +a; q b 13000 0.1; sleep 1.5; q c 3000 0.1; await -b; is "+a +c -c -a +b -b"; }
# a later job goes only when it fits beside the first as well, so the first starts when `a` ends though the later one still runs
first_on_time() { q a 13000 4; await +a; q b 13000 0.1; sleep 1.5; q c 3000 9; await -b; is "+a +c -a +b -b"; await -c; [ ! -e "$d/passed" ] || fail "passed is left behind"; }
beside_first() { q a 6000 4; await +a; q b 19000 0.1; sleep 1; q c 4000 0.1; q e 1000 0.1; await -c; is "+a +e -e -a +b -b +c -c"; }   # c fits beside a, not beside b
long_wait() { q a 13000 3; await +a; sleep 9 & pids+=($!); echo 13000 > "$d/line.$(($(bq_now) - 1200000000000)).$!.$(bq_start $!)"; q c 3000 0.1; await -c; is "+a +c -c"; }   # the first came 20 minutes ago
one_passer() { q a 13000 9 BUILD_SLOTS=3; await +a; q b 13000 0.1 BUILD_SLOTS=3; sleep 1; q c 3000 1.5 BUILD_SLOTS=3; await +c; q e 3000 0.3 BUILD_SLOTS=3; sleep 0.3; q f 3000 0.3 BUILD_SLOTS=3
  await -b; is "+a +c -c +e -e +f -f -a +b -b"; }     # the oldest of those that may, and never two at a time, though a third slot is free
# a build whose scripts know no line is named, once, with its real folder; one of today's scripts, or of older ones with a line, is not
outside() { local k o; k=$(cd "$d" && pwd -P)
  for o in old line; do mkdir -p "$d/$o/scripts" "$d/$o/gpui-app"; printf '#!/bin/sh\nsleep 5\n' > "$d/$o/scripts/cargo-q"; chmod +x "$d/$o/scripts/cargo-q"; echo 'bq_run() { :; }' > "$d/$o/scripts/lib-buildslot.sh"; done
  echo 'bq_ahead() { :; }' >> "$d/line/scripts/lib-buildslot.sh"; ln -s old "$d/link"
  ( cd "$d/link/gpui-app"; exec flock -n -E 200 -o "$d/slot.0" ../scripts/cargo-q test ) & pids+=($!); ( cd "$d/line/gpui-app"; exec flock -n -E 200 -o "$d/slot.1" "$d/line/scripts/cargo-q" test ) & pids+=($!); sleep 0.5
  q b 3000 0.1; await -b; [ "$(grep -c 'outside the line' "$d/b.log")" = 1 ] || fail "to be said once"
  grep -qF "a viewer test of gpui-app (6.3 GB) builds outside the line, with the old scripts in $k/old/scripts:" "$d/b.log" || fail "not the job or its folder"
  q a 13000 3; await +a; q e 13000 0.1; await -e; ! grep -q 'outside' "$d/e.log" || fail "said of today's scripts"; }
main_first() { q a 13000 3; await +a; q main 16000 0.5 BQ_MAIN=1; sleep 0.7; q c 13000 0.1; q e 3000 0.1; await -c; await -e
  case "$(got)" in "+a -a +main "*|"+a -a +e -e +main "*) ;; *) fail "not main after a: $(got)";; esac; case "$(got)" in *"+main -main"*|*"+main +e"*|*"+e -e +main "*) ;; *) fail "beside main: $(got)";; esac; }
# a job of an older worktree says no weight: its command line does (where /proc/locks names no holders it counts as the heaviest: `unknown`)
older() { ( exec 6> "$d/probe"; flock -n 6; grep -q "FLOCK.*:$(stat -c %i "$d/probe") " /proc/locks ) || { echo "build_memory: older: no lock is listed in /proc/locks here: left out"; return 0; }
  local w=$root/r/.backplane/worktrees/w/native/host; mkdir -p "$w"; printf '#!/bin/sh\nsleep 3\necho -old >> "$BUILD_LOCK_DIR/order"\n' > "$root/cargo-q"; chmod +x "$root/cargo-q"
  ( cd "$w"; BUILD_LOCK_DIR=$d exec flock -n -E 200 -o "$d/slot.0" "$root/cargo-q" test --locked ) & pids+=($!); sleep 0.5
  q b 13000 0.1; q c 4000 0.1; await -b; is "+c -c -old +b -b"; grep -q 'beside a hub test of w (13.7 GB)' "$d/b.log" || fail "what it is beside is not said"; }
# and one that cannot be read counts as the heaviest (the process that took the lock is gone); what a dead job left does not count
unknown() { echo "100 1999999999.5 a dead job" > "$d/job.1"; ( exec 9> "$d/slot.1"; flock -n 9; sleep 3; echo -old >> "$d/order" ) & pids+=($!); sleep 0.5
  q b 9000 0.1; q c 4000 0.1; await -b; is "+c -c -old +b -b"; }
stuck() { local s=$d/slice i; mkdir "$s"; echo "$((24342 * 1048576))" > "$s/memory.high"
  put() { printf 'anon %s\nfile %s\nworkingset_refault_file %s\n' $((24192 * 1048576)) $((2 * 1048576)) "$1" > "$s/new"; mv "$s/new" "$s/memory.stat"; }
  put 1000; echo 'user_usec 5000000' > "$s/cpu.stat"; q a 13000 14; await +a
  ( i=0; while [ -d "$s" ] && [ $i -lt 40 ]; do i=$((i + 1)); put $((1000 + i * 350000)); sleep 0.5; done ) 2> /dev/null & pids+=($!)   # 2.7 GB/s
  q b 13000 0.1 BQ_SLICE_DIR="$s"; q c 3000 0.1 BQ_SLICE_DIR=$root/noslice; await -b
  [ "$(grep -c 'the builds here stand still: .*: job a (12.7 GB)' "$d/b.log")" = 1 ] || fail "that they stand still is to be said once, with the names"; ! grep -q 'stand still' "$d/c.log" || fail "said by one that sees no such thing"; }
# all is compiled once cargo runs a test program: the job in the slot says so, and another heavy one may start
tests_run() { local p; mkdir -p "$d/deps"; mkdir -p "$d/out"; for p in deps/backplane_hub out/build_script_build; do cp "$(readlink -f "$(command -v bash)")" "$d/$p-0123456789abcdef"; done
  q a 13000 9; await +a; ( exec sh -c '"$2" -c "sleep 2; :"; "$1" -c "sleep 5; :"; :' sh "$d/deps/backplane_hub-0123456789abcdef" "$d/out/build_script_build-0123456789abcdef" ) & p=$!; pids+=($p)
  read -r _ id _ < "$d/job.0"; q b 13000 0.1; sleep 1; [ "$(got)" = "+a " ] || fail "b too early: $(got)"
  BQ_JOB_FILE=$d/job.0 BQ_JOB_ID=$id bq_tests_run "$p"; await -b; is "+a +b -b"; [ "$(cut -d' ' -f1 "$d/job.0")" = "$BQ_MB_TESTS" ] || fail "weight: $(cat "$d/job.0")"; }
weights() { local w=/r/.backplane/worktrees/w
  is_() { local want=$1; shift; bq_weight "$@"; [ "${REPLY%% *}" = "$want" ] || fail "$*: $REPLY, not $want"; }
  is_ "$BQ_MB_HUB_TEST" $w/native/host /x/cargo-q test --locked; is_ "$BQ_MB_HUB" $w/native/host /x/cargo-q build --profile fast --bin backplane-hub; is_ "$BQ_MB_HUB_TEST" $w/native/host cargo-q test --bin backplane-hub -- check
  is_ "$BQ_MB_HUB_CHECK_ALL" $w/native/host /x/cargo-q check --all-targets; is_ "$BQ_MB_HUB_CHECK" $w/native/host /x/cargo-q check --locked; is_ "$BQ_MB_HUB_CHECK" $w/native/host /x/cargo-q clippy; is_ "$BQ_MB_WINDOW" $w/native/gpui flock -n -o s systemd-run -- sh -c 'exec "$@"' sh d /x/cargo-q test
  is_ "$BQ_MB_WINDOW_CHECK" $w/native/gpui /x/cargo-q check --target x86_64-pc-windows-gnu; is_ "$BQ_MB_OTHER" $w/native/host /x/cargo-q test -p bp-md; is_ "$BQ_MB_HUB_TEST" $w /x/cargo-q test --manifest-path native/host/Cargo.toml
  is_ "$BQ_MB_OTHER" $w/native/guard /x/cargo-q test; is_ "$BQ_MB_VIEWER" /k/gpui-app /x/cargo-q test; is_ "$BQ_MB_VIEWER_CHECK" /k/gpui-app /x/cargo-q check; is_ "$BQ_MB_FULL" $w /x/dev-build.sh --gate; is_ "$BQ_MB_FULL" $w sleep 3
  # on the desktop this is for (MemoryHigh 24,342 MB): beside a hub test or a full build a check, a viewer test or a window build may run, never a second hub compile
  local big small bw_fit=24342 bw_n=1 bw_used; for big in $BQ_MB_HUB_TEST $BQ_MB_HUB $BQ_MB_FULL; do bw_used=$big
    for small in $BQ_MB_HUB_CHECK $BQ_MB_VIEWER $BQ_MB_WINDOW; do bq_fits "$small" || fail "$small does not fit beside $big"; done
    for small in $BQ_MB_HUB_TEST $BQ_MB_HUB $BQ_MB_HUB_CHECK_ALL $BQ_MB_FULL; do ! bq_fits "$small" || fail "$small fits beside $big"; done; done; }
all="heavy together at_once alone small_first first_on_time beside_first long_wait one_passer outside main_first older unknown stuck tests_run weights"; run=(${*:-$all}); jobs=(); bad=0
for c in "${run[@]}"; do ( trap 'for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2> /dev/null || :; done' EXIT; pids=(); new "$c"; "$c" ) & jobs+=($!); done
for i in "${!run[@]}"; do if wait "${jobs[$i]}"; then echo "build_memory: ${run[$i]} ok"; else echo "build_memory: ${run[$i]} FAILED"; bad=1; fi; done
[ "$bad" = 0 ] && echo "build_memory_test: all passed"; exit "$bad"
