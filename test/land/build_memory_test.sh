#!/bin/bash
# Two builds that do not fit in memory together never run at once (scripts/lib-buildmem.sh, scripts/lib-buildslot.sh bq_run). Stand-in jobs that say how much
# they need and only sleep: nothing is compiled, no memory is taken. Its own lock dir; every case at the same time, about 20 s. Linux.
#   bash test/land/build_memory_test.sh [CASE...]
#   BQ_SCRIPTS=DIR   the scripts to test (default: this checkout's)
set -eu
S=$(cd "${BQ_SCRIPTS:-$(dirname "$0")/../../scripts}" && pwd); . "$S/lib-buildslot.sh"
[ -r /proc/locks ] || { echo "build_memory_test: only on Linux"; exit 0; }
root=$(mktemp -d "$BP_TMP/mem.XXXXXX"); pids=(); trap 'for _ in 1 2 3 4 5; do rm -rf "$root" 2>/dev/null && break; sleep 0.2; done; [ ! -e "$root" ] || echo "left behind: $root" >&2' EXIT
unset BQ_FAIR BQ_MAIN BQ_OFFLOAD BQ_OFFLOAD_AFTER BQ_WAIT_MAX BP_NO_BOAT BP_ON_BOAT BQ_JOB_MB BQ_JOB_NAME BQ_JOB_FILE BQ_JOB_ID BQ_FILE_MB BQ_AVAIL_WAIT
export BQ_NO_SCOPE=1 GPUI_DEV_DIR=$root/dev BUILD_SLOTS=2 BQ_FIT_MB=24342 BQ_SLICE_DIR=$root/noslice BQ_MEMINFO=$root/meminfo
avail() { printf 'MemTotal: 62316544 kB\nMemAvailable: %s kB\n' $(($2 * 1024)) > "$1.new"; mv "$1.new" "$1"; }; avail "$BQ_MEMINFO" 60000   # FILE MB: what the machine has left
cat > "$root/q" <<'Q'
#!/bin/bash
. "$1/lib-buildslot.sh"
bq_run "" sh -c 'echo "+$1" >> "$BUILD_LOCK_DIR/order"; case "$2" in @*) i=0; while [ ! -e "$BUILD_LOCK_DIR/${2#@}" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done;; *) sleep "$2";; esac; echo "-$1" >> "$BUILD_LOCK_DIR/order"' sh "$2" "$3"
Q
new() { d=$root/$1; mkdir "$d"; : > "$d/order"; case=$1; }
fail() { echo "build_memory: FAILED: $case: $*" >&2; tail -n +1 "$d"/*.log >&2 2> /dev/null || :; exit 1; }
q() { local n=$1 mb=$2 s=$3; shift 3; env BUILD_LOCK_DIR="$d" BQ_JOB_MB="$mb" BQ_JOB_NAME="job $n" "$@" bash "$root/q" "$S" "$n" "$s" > "$d/$n.log" 2>&1 & pids+=($!); }
got() { tr '\n' ' ' < "$d/order"; }
await() { local i; for ((i = 0; i < 200; i++)); do ! grep -qxF -- "$1" "$d/order" || return 0; sleep 0.1; done; fail "no $1 in 20 s: $(got)"; }   # +NAME or -NAME
await_log() { local i; for ((i = 0; i < 300; i++)); do grep -qF -- "$2" "$d/$1.log" 2> /dev/null && return 0; sleep 0.1; done; fail "$1 never logged '$2'"; }
await_log_re() { local i; for ((i = 0; i < 300; i++)); do grep -qE -- "$2" "$d/$1.log" 2> /dev/null && return 0; sleep 0.1; done; fail "$1 never logged /$2/"; }
await_slot() { local i; for ((i = 0; i < 200; i++)); do bq_slot_busy "$d/$1" && return 0; sleep 0.05; done; fail "slot $1 never locked"; }
await_gone() { local i; for ((i = 0; i < 100; i++)); do [ ! -e "$1" ] && return 0; sleep 0.05; done; return 1; }
is() { [ "$(got)" = "$1 " ] || fail "order: $(got), not $1"; }

heavy() { local i; q a 13000 @a; await +a; q b 13000 0.1
  await_log b 'the memory is not free: job b (up to 12.7 GB) does not fit beside job a (12.7 GB)'
  : > "$d/a"; await -b; is "+a -a +b -b"
  for ((i = 0; i < 100; i++)); do [ -z "$(ls "$d" | grep -E '^(job|line)\.')" ] && break; sleep 0.05; done
  [ -z "$(ls "$d" | grep -E '^(job|line)\.')" ] || fail "left behind: $(ls "$d")"; }
together() { q a 13000 @a; await +a; q b 9000 0.1; await -b; : > "$d/a"; await -a; is "+a +b -b -a"; }      # 13000 + 9000 + 2048 fits
at_once() { local i; for i in 1 2 3 4; do q "j$i" 13000 0.5; done; for i in 1 2 3 4; do await "-j$i"; done   # all look at the same moment
  [ "$(sed 's/[0-9]//' "$d/order" | uniq -d)" = "" ] || fail "two at once: $(got)"; }
alone() { q a 40000 0.1; await -a; is "+a -a"; }      # with nothing beside it, whatever it says
small_first() { q a 13000 @a; await +a; q b 13000 0.1; await_log b 'waiting for '; q c 3000 0.1; await -c; : > "$d/a"; await -b; is "+a +c -c -a +b -b"; }
# a later job goes only when it fits beside the first as well, so the first starts when `a` ends though the later one still runs
first_on_time() { q a 13000 @a; await +a; q b 13000 0.1; await_log b 'waiting for '; q c 3000 @c; await +c; : > "$d/a"; await -b; is "+a +c -a +b -b"; : > "$d/c"; await -c; await_gone "$d/passed" || fail "passed is left behind"; }
beside_first() { q a 6000 @a; await +a; q b 19000 0.1; await_log b 'waiting for '; q c 4000 0.1; await_log c 'waiting for '; q e 1000 0.1; await -e; : > "$d/a"; await -c; is "+a +e -e -a +b -b +c -c"; }   # c fits beside a, not beside b
long_wait() { q a 13000 @a; await +a; sleep 30 & pids+=($!); echo 13000 > "$d/line.$(($(bq_now) - 1200000000000)).$!.$(bq_start $!)"; q c 3000 0.1; await -c; is "+a +c -c"; : > "$d/a"; }   # the first came 20 minutes ago
one_passer() { q a 13000 @a BUILD_SLOTS=3; await +a; q b 13000 0.1 BUILD_SLOTS=3; await_log b 'waiting for '; q c 3000 @c BUILD_SLOTS=3; await +c
  q e 3000 @e BUILD_SLOTS=3; await_log e 'waiting for '; q f 3000 0.1 BUILD_SLOTS=3; await_log f 'waiting for '
  : > "$d/c"; await +e; is "+a +c -c +e"; : > "$d/e"; await -f; : > "$d/a"; await -b; is "+a +c -c +e -e +f -f -a +b -b"; }     # the oldest of those that may, and never two at a time, though a third slot is free
# a build whose scripts know no line is named, once, with its real folder; one of today's scripts, or of older ones with a line, is not
outside() { local k o; k=$(cd "$d" && pwd -P)
  for o in old line; do mkdir -p "$d/$o/scripts" "$d/$o/gpui-app"; printf '#!/bin/sh\ni=0; while [ ! -e "%s/out" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done\n' "$d" > "$d/$o/scripts/cargo-q"; chmod +x "$d/$o/scripts/cargo-q"; echo 'bq_run() { :; }' > "$d/$o/scripts/lib-buildslot.sh"; done
  echo 'bq_ahead() { :; }' >> "$d/line/scripts/lib-buildslot.sh"; ln -s old "$d/link"
  ( cd "$d/link/gpui-app"; exec flock -o "$d/slot.0" ../scripts/cargo-q test ) & pids+=($!); ( cd "$d/line/gpui-app"; exec flock -o "$d/slot.1" "$d/line/scripts/cargo-q" test ) & pids+=($!)
  await_slot slot.0; await_slot slot.1
  q b 3000 0.1; await_log b 'outside the line'; sleep 1.5; : > "$d/out"; await -b; [ "$(grep -c 'outside the line' "$d/b.log")" = 1 ] || fail "to be said once"
  grep -qF "a viewer test of gpui-app (6.3 GB) builds outside the line, with the old scripts in $k/old/scripts:" "$d/b.log" || fail "not the job or its folder"
  q a 13000 @a; await +a; q e 13000 0.1; await_log e 'waiting for '; : > "$d/a"; await -e; ! grep -q 'outside' "$d/e.log" || fail "said of today's scripts"; }
main_first() { q a 13000 @a; await +a; q main 16000 0.5 BQ_MAIN=1; await_log main 'waiting'; q c 13000 0.1; await_log c 'waiting for '; q e 3000 0.1; await_log e 'waiting for '; : > "$d/a"; await -c; await -e
  case "$(got)" in "+a -a +main "*|"+a -a +e -e +main "*|"+a -a +e +main "*) ;; *) fail "not main after a: $(got)";; esac; case "$(got)" in *"-main "*"+c "*) ;; *) fail "beside main: $(got)";; esac; }
# main looks once a second: a heavy job that looks first, once what main waits for has ended, does not take main's memory (main is stopped here meanwhile)
main_kept() { q a 13000 @a; await +a; q main 16000 0.1 BQ_MAIN=1 setsid; local m=$!; pids[${#pids[@]}-1]=-$m; await_log main 'waiting'; q c 13000 0.1; await_log c 'waiting for '
  kill -STOP -- "-$m"; : > "$d/a"; await -a; sleep 3; local early; early=$(got); kill -CONT -- "-$m"
  await -c; [ "$early" = "+a -a " ] || fail "a heavy job took the memory main waits for: $early"; is "+a -a +main -main +c -c"; }
# a job of an older worktree says no weight: its command line does (where /proc/locks names no holders it counts as the heaviest: `unknown`)
older() { ( exec 6> "$d/probe"; flock -n 6; grep -q "FLOCK.*:$(stat -c %i "$d/probe") " /proc/locks ) || { echo "build_memory: older: no lock is listed in /proc/locks here: left out"; return 0; }
  local w=$root/r/.backplane/worktrees/w/native/host; mkdir -p "$w"
  printf '#!/bin/sh\ni=0; while [ ! -e "$BUILD_LOCK_DIR/go" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done\necho -old >> "$BUILD_LOCK_DIR/order"\n' > "$root/cargo-q"; chmod +x "$root/cargo-q"
  ( cd "$w"; BUILD_LOCK_DIR=$d exec flock -o "$d/slot.0" "$root/cargo-q" test --locked ) & pids+=($!); await_slot slot.0
  q b 13000 0.1; await_log b 'beside a hub test of w (13.7 GB)'; q c 4000 0.1; await -c; : > "$d/go"; await -b; is "+c -c -old +b -b"; }
# and one that cannot be read counts as the heaviest (the process that took the lock is gone); what a dead job left does not count
unknown() { echo "100 1999999999.5 a dead job" > "$d/job.1"
  ( exec 9> "$d/slot.1"; flock 9; i=0; while [ ! -e "$d/go" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done; echo -old >> "$d/order" ) & pids+=($!); await_slot slot.1
  q b 9000 0.1; await_log b 'waiting for '; q c 4000 0.1; await -c; : > "$d/go"; await -b; is "+c -c -old +b -b"; }
stuck() { local s=$d/slice i; mkdir "$s"; echo "$((24342 * 1048576))" > "$s/memory.high"
  put() { printf 'anon %s\nfile %s\nworkingset_refault_file %s\n' $((24192 * 1048576)) $((2 * 1048576)) "$1" > "$s/new"; mv "$s/new" "$s/memory.stat"; }
  put 1000; echo 'user_usec 5000000' > "$s/cpu.stat"; q a 13000 @a; await +a
  ( i=0; while [ -d "$s" ] && [ $i -lt 80 ]; do i=$((i + 1)); put $((1000 + i * 350000)); sleep 0.5; done ) 2> /dev/null & pids+=($!)   # 2.7 GB/s
  q b 13000 0.1 BQ_SLICE_DIR="$s"; q c 3000 0.1 BQ_SLICE_DIR=$root/noslice; await_log_re b 'the builds here stand still: .*: job a \(12\.7 GB\)'; await -c; : > "$d/a"; await -b
  [ "$(grep -c 'the builds here stand still: .*: job a (12.7 GB)' "$d/b.log")" = 1 ] || fail "that they stand still is to be said once, with the names"; ! grep -q 'stand still' "$d/c.log" || fail "said by one that sees no such thing"; }
# all is compiled once cargo runs a test program: the job in the slot says so, and another heavy one may start
tests_run() { local p; mkdir -p "$d/deps"; mkdir -p "$d/out"; for p in deps/backplane_hub out/build_script_build; do cp "$(readlink -f "$(command -v bash)")" "$d/$p-0123456789abcdef"; done
  q a 13000 @a; await +a; ( exec sh -c '"$2" -c "sleep 2; :"; "$1" -c "sleep 15; :"; :' sh "$d/deps/backplane_hub-0123456789abcdef" "$d/out/build_script_build-0123456789abcdef" ) & p=$!; pids+=($p)
  read -r _ id _ < "$d/job.0"; q b 13000 0.1; await_log b 'waiting for '; [ "$(got)" = "+a " ] || fail "b too early: $(got)"
  BQ_JOB_FILE=$d/job.0 BQ_JOB_ID=$id bq_tests_run "$p"; await -b; is "+a +b -b"; [ "$(cut -d' ' -f1 "$d/job.0")" = "$BQ_MB_TESTS" ] || fail "weight: $(cat "$d/job.0")"; : > "$d/a"; }
# a release build of the hub's tests is as heavy as it is: neither a hub test nor a hub check starts beside it, as they do not fit
release() { local mb w=/r/.backplane/worktrees/w/native/host; bq_weight $w /x/cargo-q test --release --bin backplane-hub; mb=${REPLY%% *}
  q a "$mb" @a; await +a; q b $BQ_MB_HUB_TEST 0.1; await_log b 'does not fit beside job a'; q c $BQ_MB_HUB_CHECK 0.1; await_log c 'waiting for '; sleep 2
  [ "$(got)" = "+a " ] || fail "beside a release build of the hub's tests (weighed $mb): $(got)"; : > "$d/a"; await -b; await -c; }
# the machine has too little left: a heavy job waits, says why, and starts once there is enough; nobody goes before it meanwhile
short() { local m=$d/meminfo; avail "$m" 20000; q a 22100 0.1 BQ_MEMINFO="$m"; await_log a 'this machine is short of memory: job a needs 23.7 GB available, and 19.6 GB is'
  q c 3000 0.1 BQ_MEMINFO="$m"; await_log c 'waiting for '; sleep 2; [ -z "$(got)" ] || fail "started with too little: $(got)"; avail "$m" 24200; await -a; await -c; case "$(got)" in "+a "*) ;; *) fail "not a first: $(got)";; esac
  ! grep -q 'all the same' "$d/a.log" || fail "a did not wait for the memory"; }
# but not for good: with nothing in a slot it starts after BQ_AVAIL_WAIT, and says so once
short_alone() { local m=$d/meminfo s=$SECONDS; avail "$m" 5000; q a 22100 0.1 BQ_MEMINFO="$m" BQ_AVAIL_WAIT=4; await -a; [ $((SECONDS - s)) -ge 4 ] || fail "it did not wait"
  [ "$(grep -c 'short of memory: .*: starting all the same after 4 s' "$d/a.log")" = 1 ] || fail "to be said once"; }
# beside another job the wait has no end of its own (that job ends), and what it has yet to take is counted: its weight less what the slice holds
short_beside() { local m=$d/meminfo s=$d/slice; mkdir "$s"; avail "$m" 18000; echo "anon $((1000 * 1048576))" > "$s/memory.stat"; set -- BQ_MEMINFO="$m" BQ_SLICE_DIR="$s" BQ_AVAIL_WAIT=1
  q a 6000 @a "$@"; await +a; q b 13300 0.1 "$@"; await_log b 'job b needs 19.9 GB available beside job a (5.9 GB), and 17.6 GB is'; sleep 3; [ "$(got)" = "+a " ] || fail "b took what a has yet to take: $(got)"
  echo "anon $((5000 * 1048576))" > "$s/memory.stat"; await -b; is "+a +b -b"; : > "$d/a"; }
# the main builder and a light job do not look: they start at once
short_others() { local m=$d/meminfo; avail "$m" 3000; q main 15300 @main BQ_MAIN=1 BQ_MEMINFO="$m"; await +main; q c 3000 0.1 BQ_MEMINFO="$m"; await -c; : > "$d/main"; ! grep -q 'short of memory' "$d"/*.log || fail "they looked"; }
weights() { local w=/r/.backplane/worktrees/w
  is_() { local want=$1; shift; bq_weight "$@"; [ "${REPLY%% *}" = "$want" ] || fail "$*: $REPLY, not $want"; }
  is_ "$BQ_MB_HUB_TEST" $w/native/host /x/cargo-q test --locked; is_ "$BQ_MB_HUB" $w/native/host /x/cargo-q build --profile fast --bin backplane-hub; is_ "$BQ_MB_HUB_TEST" $w/native/host cargo-q test --bin backplane-hub -- check
  is_ "$BQ_MB_HUB_CHECK_ALL" $w/native/host /x/cargo-q check --all-targets; is_ "$BQ_MB_HUB_CHECK" $w/native/host /x/cargo-q check --locked; is_ "$BQ_MB_HUB_CHECK" $w/native/host /x/cargo-q clippy; is_ "$BQ_MB_WINDOW" $w/native/gpui flock -n -o s systemd-run -- sh -c 'exec "$@"' sh d /x/cargo-q test
  is_ "$BQ_MB_WINDOW_CHECK" $w/native/gpui /x/cargo-q check --target x86_64-pc-windows-gnu; is_ "$BQ_MB_OTHER" $w/native/host /x/cargo-q test -p bp-md; is_ "$BQ_MB_HUB_TEST" $w /x/cargo-q test --manifest-path native/host/Cargo.toml
  is_ "$BQ_MB_OTHER" $w/native/guard /x/cargo-q test; is_ "$BQ_MB_VIEWER" /k/gpui-app /x/cargo-q test; is_ "$BQ_MB_VIEWER_CHECK" /k/gpui-app /x/cargo-q check; is_ "$BQ_MB_FULL" $w /x/dev-build.sh --gate; is_ "$BQ_MB_FULL" $w sleep 3
  local a; for a in "test --release" "test -r --bin backplane-hub x" "test --profile release" "test --profile=release --features dev-profile --no-run" "build --release" "run --release" "bench" "bench --profile bench"; do is_ "${BQ_MB_HUB_RELEASE:-22100}" $w/native/host /x/cargo-q $a; done
  for a in "test --profile fast" "test --profile=dev" "test x -- --release" "bench --profile fast"; do is_ "$BQ_MB_HUB_TEST" $w/native/host /x/cargo-q $a; done; is_ "$BQ_MB_HUB_CHECK" $w/native/host /x/cargo-q check --release; is_ "$BQ_MB_OTHER" $w/native/host /x/cargo-q test --release -p bp-md
  # on the desktop this is for (MemoryHigh 24,342 MB): beside a hub test or a full build a check, a viewer test or a window build may run, never a second hub compile
  local big small bw_fit=24342 bw_n=1 bw_used; for big in $BQ_MB_HUB_TEST $BQ_MB_HUB $BQ_MB_FULL; do bw_used=$big
    for small in $BQ_MB_HUB_CHECK $BQ_MB_VIEWER $BQ_MB_WINDOW; do bq_fits "$small" || fail "$small does not fit beside $big"; done
    for small in $BQ_MB_HUB_TEST $BQ_MB_HUB $BQ_MB_HUB_CHECK_ALL $BQ_MB_FULL; do ! bq_fits "$small" || fail "$small fits beside $big"; done; done
  bw_used=$BQ_MB_HUB_RELEASE; for small in $BQ_MB_TESTS $BQ_MB_WINDOW $BQ_MB_HUB_CHECK $BQ_MB_HUB_TEST; do ! bq_fits "$small" || fail "$small fits beside a release hub build"; done; }
all="heavy together at_once alone small_first first_on_time beside_first long_wait one_passer outside main_first main_kept older unknown stuck tests_run release short short_alone short_beside short_others weights"; run=(${*:-$all}); jobs=(); bad=0
for c in "${run[@]}"; do ( trap 'for p in ${pids[@]+"${pids[@]}"}; do kill -CONT -- "$p" 2> /dev/null || :; kill -- "$p" 2> /dev/null || :; done' EXIT; pids=(); new "$c"; "$c" ) & jobs+=($!); done
for i in "${!run[@]}"; do if wait "${jobs[$i]}"; then echo "build_memory: ${run[$i]} ok"; else echo "build_memory: ${run[$i]} FAILED"; bad=1; fi; done
[ "$bad" = 0 ] && echo "build_memory_test: all passed"; exit "$bad"
