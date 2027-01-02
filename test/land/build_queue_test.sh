#!/bin/bash
# The build queue of scripts/lib-buildslot.sh: tickets, and who goes next. Stand-in jobs and a stand-in Boat; its own lock dir; about 15 s.
#   bash test/land/build_queue_test.sh [CASE...]     BQ_SCRIPTS=DIR: the scripts to test (default: this checkout's)
set -eu
S=$(cd "${BQ_SCRIPTS:-$(dirname "$0")/../../scripts}" && pwd); . "$S/lib-buildslot.sh"
root=$(mktemp -d "$BP_TMP/queue.XXXXXX"); pids=()
trap 'for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || :; done; for _ in 1 2 3 4 5; do rm -rf "$root" 2>/dev/null && break; sleep 0.2; done; [ ! -e "$root" ] || echo "left behind: $root" >&2' EXIT
unset BQ_FAIR BQ_MAIN BQ_OFFLOAD BQ_OFFLOAD_AFTER BQ_WAIT_MAX BUILD_SLOTS BP_NO_BOAT BP_ON_BOAT
export BQ_NO_SCOPE=1 GPUI_DEV_DIR=$root/dev BQ_LOW_GB=0 BQ_MEMINFO=$root/nomeminfo   # (what the machine has left: build_memory_test.sh)
fail() { echo "build_queue: FAILED: $*" >&2; tail -n +1 "$d"/*.log "$d/order" >&2 2>/dev/null || :; exit 1; }

# tickets: only live ones count, only older ones, and a dead one (another start time) is swept away
d=$root/tickets; mkdir "$d"
stamp=$(bq_start $$)
if [ -r "/proc/$$/stat" ]; then [ "$stamp" = "$(sed 's/^.*) //' "/proc/$$/stat" | cut -d' ' -f20)" ] || fail "start time"; fi
for n in 13 11 12; do touch "$d/line.$n.$$.$stamp"; done
touch "$d/line.10.$$.0" "$d/boatline.14.$$.$stamp"
bq_ahead "$d" line; [ "$REPLY" = 3 ] || fail "all live tickets: $REPLY"
[ ! -e "$d/line.10.$$.0" ] || fail "a dead ticket stays"
bq_ahead "$d" line 13; [ "$REPLY" = 2 ] || fail "two before the third: $REPLY"
bq_ahead "$d" line 13 first; [ "$REPLY" = 1 ] || fail "first stops at one: $REPLY"
bq_ahead "$d" line 11; [ "$REPLY" = 0 ] || fail "none before the oldest: $REPLY"
bq_ahead "$d" boatline; [ "$REPLY" = 1 ] || fail "the lines are separate: $REPLY"

# a stand-in Boat: one box (boat.0). A job named bad* gets 98 there, as when its worktree cannot be copied.
cat > "$root/q" <<'Q'
#!/bin/bash
. "$1/lib-buildslot.sh"; name=$2; secs=$3
bo_ready() { [ -z "${Q_NOBOX:-}" ]; }
bo_try() { case "$name" in bad*) flock -n -E 200 "$d/boat.0" true || return 200; return 98;; esac; flock -n -E 200 -o "$d/boat.0" sh -c '[ -z "$2" ] || rm -f -- "$1"/line.*."$2" "$1"/boatline.*."$2"; shift 2; exec env ON=boat "$@"' sh "${BQ_UNTAKE_DIR:-}" "${BQ_UNTAKE_ME:-}" "$@"; }
[ -z "${Q_SLOTS:-}" ] || bq_slots() { echo "$Q_SLOTS"; }   # (as sized by itself, whatever this machine has)
bq_run "" sh -c 'echo "$1 ${ON:-local}" >> "$BUILD_LOCK_DIR/order"; case "$2" in @*) i=0; while [ ! -e "$BUILD_LOCK_DIR/${2#@}" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i + 1)); done;; *) sleep "$2";; esac; echo "$1" >> "$BUILD_LOCK_DIR/ended"' sh "$name" "$secs"
Q
q() { local n=$1 s=$2; shift 2; env BUILD_LOCK_DIR="$d" "$@" bash "$root/q" "$S" "$n" "$s" > "$d/$n.log" 2>&1 & pids+=($!); }
await_slot() { local i; for ((i = 0; i < 200; i++)); do bq_slot_busy "$d/$1" && return 0; sleep 0.05; done; fail "slot $1 never locked"; }
hold() { ( exec 7> "$d/$1"; flock 7; exec sleep "$2" ) > /dev/null 2>&1 & pids+=($!); await_slot "$1"; }   # (the sleep itself holds it: killed, it lets go)
unhold() { kill "$1" 2>/dev/null || :; wait "$1" 2>/dev/null || :; local i; for ((i = 0; i < 100; i++)); do ! bq_slot_busy "$d/$2" && return 0; sleep 0.05; done; }
await_wait() { local i; for ((i = 0; i < 200; i++)); do grep -q 'place ' "$d/$1.log" 2>/dev/null && return 0; sleep 0.05; done; fail "$1 never queued"; }
await_end() { local i; for ((i = 0; i < 200; i++)); do case "$(ended)" in *"$1",*) return 0;; esac; sleep 0.05; done; fail "$1 never ended: $(ended)"; }
await_free() { local i; for ((i = 0; i < 200; i++)); do ! bq_slot_busy "$d/$1" && return 0; sleep 0.05; done; fail "slot $1 stayed locked"; }
order() { local w=$1 i; for ((i = 0; i < 300; i++)); do [ -f "$d/order" ] && [ "$(wc -l < "$d/order")" -ge "$w" ] && break; sleep 0.1; done; [ ! -f "$d/order" ] || tr '\n' ',' < "$d/order"; }
new() { d=$root/$1; mkdir "$d"; }

# each case in its own lock dir, all at once
first_come() { new first; hold slot.0 30; local h=${pids[${#pids[@]} - 1]} i o   # one slot: strictly in the order they came
  for i in 1 2 3 4 5; do q "j$i" 0.1 BUILD_SLOTS=1; await_wait "j$i"; done
  unhold "$h" slot.0
  o=$(order 5); [ "$o" = "j1 local,j2 local,j3 local,j4 local,j5 local," ] || fail "order: $o"
  for ((i = 0; i < 40; i++)); do [ -z "$(ls "$d" | grep line)" ] && break; sleep 0.05; done
  [ -z "$(ls "$d" | grep line)" ] || fail "tickets left: $(ls "$d" | grep line)"; }
newcomer() { new newcomer; hold slot.0 30; local h=${pids[${#pids[@]} - 1]} o   # a job that comes as the slot frees does not pass the ones already waiting
  q old1 1.5 BUILD_SLOTS=1; await_wait old1; q old2 0.1 BUILD_SLOTS=1; await_wait old2
  unhold "$h" slot.0; q new 0.1 BUILD_SLOTS=1
  o=$(order 3); [ "$o" = "old1 local,old2 local,new local," ] || fail "newcomer: $o"; }
no_block() { new noblock; hold slot.0 30; local o   # a local-only job at the head of the slot line does not hold up the box, nor a Boat-only one the slot
  q localonly 0.1 BUILD_SLOTS=1; await_wait localonly; q either 0.1 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=1
  o=$(order 1); [ "$o" = "either boat," ] || fail "the box was held up: $o"; }
boat_only() { new boatonly; hold boat.0 30; local o
  q gate 0.1 BUILD_SLOTS=0 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; await_wait gate; q plain 0.1 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0
  o=$(order 1); [ "$o" = "plain local," ] || fail "the slot was held up: $o"; }
box_turns() { new boxturns; hold slot.0 40; hold boat.0 30; local hb=${pids[${#pids[@]} - 1]} i o   # a plain job that came after a gate does not take the box before it
  q gate 0.1 BUILD_SLOTS=0 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; await_wait gate
  for i in 1 2 3; do q "plain$i" 0.1 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; await_wait "plain$i"; done
  unhold "$hb" boat.0
  o=$(order 4); [ "$o" = "gate boat,plain1 boat,plain2 boat,plain3 boat," ] || fail "box order: $o"; }
bad_job() { new bad; hold slot.0 40; local hs=${pids[${#pids[@]} - 1]} hb o i   # a job no box can take goes to the back of the Boat line; once it runs here it holds no ticket
  hold boat.0 30; hb=${pids[${#pids[@]} - 1]}
  q bad 1 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; await_wait bad; q good 0.1 BUILD_SLOTS=0 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; await_wait good
  unhold "$hb" boat.0
  o=$(order 1); [ "$o" = "good boat," ] || fail "a bad job blocks the box: $o"
  unhold "$hs" slot.0
  o=$(order 2); [ "$o" = "good boat,bad local," ] || fail "the bad job never ran here: $o"
  for ((i = 0; i < 40; i++)); do [ -z "$(ls "$d" | grep line)" ] && break; sleep 0.05; done
  [ -z "$(ls "$d" | grep line)" ] || fail "it runs and still stands in line: $(ls "$d" | grep line)"; }
unfair() { new unfair; hold slot.0 30; local hs=${pids[${#pids[@]} - 1]} o j; hold slot.1 60   # BQ_FAIR=0 waits in no line; the main builder neither
  q a 0.1 BUILD_SLOTS=1; q free 0.1 BUILD_SLOTS=2 BQ_FAIR=0; q main 0.1 BUILD_SLOTS=1 BQ_MAIN=1
  await_wait a; await_slot slot.main
  [ "$(ls "$d" | grep -c '^line')" = 1 ] || fail "tickets: $(ls "$d")"
  unhold "$hs" slot.0
  o=$(order 3); for j in a free main; do case "$o" in *"$j local"*) ;; *) fail "$j never ran: $o";; esac; done; }
gone() { new gone; hold slot.0 30; local hs=${pids[${#pids[@]} - 1]} k w rc o   # a waiter killed outright holds nobody up; one that gives up says so (75) and leaves no ticket
  q dead 0.1 BUILD_SLOTS=1; k=${pids[${#pids[@]} - 1]}; await_wait dead
  q quits 0.1 BUILD_SLOTS=1 BQ_WAIT_MAX=1; w=${pids[${#pids[@]} - 1]}; await_wait quits
  q after 0.1 BUILD_SLOTS=1; await_wait after; kill -9 "$k"
  rc=0; wait "$w" || rc=$?; [ "$rc" = 75 ] || fail "giving up: exit $rc"; grep -q 'place 2 in line' "$d/quits.log" || fail "its place is not said"
  unhold "$hs" slot.0
  o=$(order 1); [ "$o" = "after local," ] || fail "after a dead waiter: $o"; }
# The main builder's loop is up (a stand-in of its name) and two slots, as sized by itself. lane NAME SECS, main NAME SECS; ended: who is done
loop_up() { new "$1"; mkdir -p "$d/dev"; printf 'sleep 40 & p=$!; trap '\''kill "$p" 2>/dev/null'\'' EXIT TERM INT; wait "$p"\n' > "$d/main-build.sh"; bash "$d/main-build.sh" > /dev/null 2>&1 & pids+=($!); echo "$!" > "$d/dev/.main-build.pid"; lane() { q "$1" "$2" Q_SLOTS=2 GPUI_DEV_DIR="$d/dev" "${@:3}"; }; main() { lane "$1" "$2" BQ_MAIN=1; }; }
BOX="BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=60"   # a box could take this job (it is not asked for in the time of a case)
ended() { [ ! -f "$d/ended" ] || tr '\n' ',' < "$d/ended"; }
main_low() { loop_up mainlow; hold slot.1 30; local h=${pids[${#pids[@]} - 1]} o; main m @m   # main came while the last slot was busy and sits in slot 0: slot 1 is the lanes'
  [ "$(order 1)" = "m local," ] || fail "m did not start: $(cat "$d/order" 2>/dev/null)"
  unhold "$h" slot.1; lane a @a
  o=$(order 2); [ "$o" = "m local,a local," ] && [ -z "$(ended)" ] || fail "no lane beside main in slot 0: $o ended: $(ended)"
  lane b 0.1; await_wait b; : > "$d/a"
  o=$(order 3); [ "$o" = "m local,a local,b local," ] && [[ "$(ended)" == a,* ]] || fail "three at once, or b waited for main: $o ended: $(ended)"
  : > "$d/m"; }
main_high() { loop_up mainhigh; local o; main m @m   # main in slot 1
  [ "$(order 1)" = "m local," ] || fail "m did not start: $(cat "$d/order" 2>/dev/null)"
  lane a @a; o=$(order 2); [ "$o" = "m local,a local," ] && [ -z "$(ended)" ] || fail "no lane beside main in slot 1: $o ended: $(ended)"
  lane b 0.1; await_wait b; : > "$d/a"
  o=$(order 3); [ "$o" = "m local,a local,b local," ] && [[ "$(ended)" == a,* ]] || fail "beside main in slot 1: $o ended: $(ended)"
  : > "$d/m"; }
main_waits() { loop_up mainwaits; hold slot.0 30; local h0=${pids[${#pids[@]} - 1]} h1 o; hold slot.1 30; h1=${pids[${#pids[@]} - 1]}
  lane a @a; await_wait a; main m @m; await_slot slot.main
  unhold "$h0" slot.0; o=$(order 1); [ "$o" = "m local," ] || fail "a lane went before the waiting main: $o"
  unhold "$h1" slot.1; o=$(order 2); [ "$o" = "m local,a local," ] && [ -z "$(ended)" ] || fail "the other slot is not the lanes' once main is in: $o ended: $(ended)"
  : > "$d/a"; : > "$d/m"; }
main_idle() { loop_up mainidle; local i o; for i in 1 2 3; do lane "j$i" 0.7 $BOX; done; o=$(order 3); [ "$(ended | tr -cd , | wc -c)" -ge 2 ] || fail "lanes took the slot kept for main: $o ended: $(ended)"
  echo "0 1999999999.5" > "$d/main.slot"; lane a 1.5 $BOX; order 4 > /dev/null; lane b 0.1 $BOX; order 5 > /dev/null; case "$(ended)" in *a,*) ;; *) fail "what a dead main left counts: $(ended)";; esac; }
main_over() { loop_up mainover; hold slot.1 30; local h=${pids[${#pids[@]} - 1]} o; main m @m   # main ends in slot 0 while a lane sits in slot 1: slot 0 is kept for the next main
  [ "$(order 1)" = "m local," ] || fail "m did not start first: $(cat "$d/order" 2>/dev/null)"
  unhold "$h" slot.1
  lane a @a $BOX; [ "$(order 2)" = "m local,a local," ] || fail "a did not start beside m: $(cat "$d/order" 2>/dev/null)"
  lane b 0.1 $BOX; await_wait b
  : > "$d/m"; await_end m; await_free slot.0
  main m2 0.1; [ "$(order 3)" = "m local,a local,m2 local," ] || fail "the lanes held both slots: $(cat "$d/order" 2>/dev/null)"
  await_end m2; : > "$d/a"
  o=$(order 4); [ "$o" = "m local,a local,m2 local,b local," ] || fail "the lanes held both slots: $o"; [[ "$(ended)" == m,m2,a,* ]] || fail "ended: $(ended)"; }
no_box() { loop_up nobox; local o; lane a @a   # no box for these, main idle: both slots are the lanes', and no third runs
  [ "$(order 1)" = "a local," ] || fail "a did not start: $(cat "$d/order" 2>/dev/null)"
  lane b @b $BOX Q_NOBOX=1; o=$(order 2); [ "$o" = "a local,b local," ] && [ -z "$(ended)" ] || fail "two lanes do not run at once: $o ended: $(ended)"
  lane c 0.1; await_wait c; main m @m; await_slot slot.main; lane e 0.1; await_wait e
  : > "$d/a"; o=$(order 3); [ "$o" = "a local,b local,m local," ] && [[ "$(ended)" == a, ]] || fail "main is not next, after one build: $o ended: $(ended)"
  : > "$d/b"; await_end b; : > "$d/m"; order 5 > /dev/null; [[ "$(ended)" == a,b,* ]] || fail "three at once: $(ended)"; }
main_fits() { loop_up mainfits; local w="BQ_FIT_MB=24342 BQ_SLICE_DIR=$d/none" o
  lane big @big $w BQ_JOB_MB=14000; [ "$(order 1)" = "big local," ] || fail "big did not start: $(cat "$d/order" 2>/dev/null)"
  lane small @small $w BQ_JOB_MB=3600; [ "$(order 2)" = "big local,small local," ] || fail "small did not start: $(cat "$d/order" 2>/dev/null)"
  q m 0.1 Q_SLOTS=2 GPUI_DEV_DIR="$d/dev" BQ_MAIN=1 $w BQ_JOB_MB=15300; await_slot slot.main
  lane c 0.1 $w BQ_JOB_MB=2000; await_wait c; : > "$d/big"
  o=$(order 3); [ "$o" = "big local,small local,m local," ] && [[ "$(ended)" == big,* ]] && [[ "$(ended)" != *small* ]] || fail "main waits for more than the large one: $o ended: $(ended)"
  : > "$d/small"; }
old_head() { loop_up oldhead; hold slot.1 30; local h=${pids[${#pids[@]} - 1]} p o i; main m @m
  [ "$(order 1)" = "m local," ] || fail "m did not start: $(cat "$d/order" 2>/dev/null)"
  unhold "$h" slot.1
  sleep 30 & p=$!; pids+=($p); : > "$d/line.5.$p.$(bq_start "$p")"   # an older worktree's ticket (no weight) sees slot 0 only
  lane a @a BQ_FIT_MB=24342 BQ_JOB_MB=3000 BQ_SLICE_DIR="$d/none"
  o=$(order 2); [ "$o" = "m local,a local," ] && [ -z "$(ended)" ] || fail "an old ticket holds up slot 1: $o ended: $(ended)"
  : > "$d/a"; : > "$d/m"; await_end m; await_free slot.0
  lane b 0.1 BQ_FIT_MB=24342 BQ_JOB_MB=3000 BQ_SLICE_DIR="$d/none"
  for ((i = 0; i < 200; i++)); do { grep -q 'place ' "$d/b.log" 2>/dev/null || [ "$(wc -l < "$d/order")" -ge 3 ]; } && break; sleep 0.05; done
  sleep 0.5; o=$(tr '\n' ',' < "$d/order"); [ "$o" = "m local,a local," ] || fail "an old ticket was passed for a slot it can use: $o"; }
bpt_rm_safe() { new bptrm; local out="$d/outside" t l err mb d2 ro; mkdir -p "$out"; echo keep > "$out/keep.txt"
  t=$(BPT_BASE="$d" bpt_new); mkdir -p "$t/ro"; echo x > "$t/ro/f"; chmod 0500 "$t/ro"; ln -s "$out" "$t/link-out"
  bpt_rm "$t" && [ ! -e "$t" ] && [ "$(cat "$out/keep.txt")" = keep ] || fail "real dir + ro child + inner link"
  ln -s "$out" "$d/top-link"; ln -s "$d/nonexistent" "$d/broken-link"; echo plain > "$d/plain"
  for l in "$d/top-link" "$d/broken-link"; do ! err=$(bpt_rm "$l" 2>&1) && case "$err" in *"refusing symlink"*) ;; *) false;; esac || fail "symlink not refused: $l: $err"; done
  [ "$(cat "$out/keep.txt")" = keep ] || fail "symlink target touched"
  ! err=$(bpt_rm "$d/plain" 2>&1) && case "$err" in *"refusing non-directory"*) ;; *) false;; esac && [ -f "$d/plain" ] || fail "non-dir not refused: $err"
  if [ "$(id -u)" != 0 ]; then ro="$d/ro-parent"; mkdir -p "$ro/victim"; echo x > "$ro/victim/a"; chmod 0500 "$ro"
    ! err=$(bpt_rm "$ro/victim" 2>&1) && case "$err" in *"bpt_rm: failed to remove"*) ;; *) false;; esac && [ -d "$ro/victim" ] || { chmod 0700 "$ro"; fail "failed removal not reported: $err"; }
    chmod 0700 "$ro"; fi
  mb="$d/mockbin"; mkdir -p "$mb"
  printf '#!/bin/bash\ncase "$1" in --help) echo "rm: illegal option -- -" >&2; exit 64;; esac\nprintf "%%s\\n" "$*" > "%s/rm-args"\nexec /bin/rm -rf "${@: -1}"\n' "$d" > "$mb/rm"
  chmod +x "$mb/rm"; d2="$d/bsd-case"; mkdir -p "$d2"; echo hi > "$d2/f"
  PATH="$mb:$PATH" bpt_rm "$d2" && [ ! -e "$d2" ] || fail "bsd mock rm failed"
  case "$(cat "$d/rm-args")" in *"-rf -x -- $d2"*) ;; *) fail "bsd -x not chosen: $(cat "$d/rm-args")";; esac; }
# the merge gate's hub step (scripts/land-gate.sh, scripts/cargo-q) with a stand-in cargo, on one slot. gate_start: a PR that touches native/host, its gate in
# the background ($gp, $d/gate.log); each cargo call goes to $d/order with the weight the job has in the slot then: for the check
# and the suite once a program like a test's has run under them for a while (scripts/lib-buildmem.sh bq_tests_run looks every 2 s). FAILS: the phase that fails.
gate_start() { local r=$d/repo c; mkdir -p "$r/native/host/src" "$d/bin" "$d/target"; ln -s "$S" "$r/scripts"
  cat > "$d/bin/cargo" <<'C'
#!/bin/bash
case " $* " in *" check "*" --bins "*) p=check;; *" --no-run "*) p=harness;; *" test "*) p=tests;; *) p="? $*";; esac
echo "$*" >> "$BUILD_LOCK_DIR/calls"; weight() { cut -d' ' -f1 "$BUILD_LOCK_DIR/job.0" 2> /dev/null; }; w=$(weight)
[ "$p" = harness ] || [ -n "${FAILS:-}" ] || { "$BUILD_LOCK_DIR/deps/backplane_hub-0123456789abcdef" -c 'read -rt 60 <> "$1"' sh "$BUILD_LOCK_DIR/fifo" & i=0
  while [ "$w" = "$(weight)" ] && [ $i -lt $([ "$p" = check ] && echo 60 || echo 600) ]; do sleep 0.05; i=$((i + 1)); done; w=$(weight); kill $!; }
echo "$p $w" >> "$BUILD_LOCK_DIR/order"
i=0; while [ "$p" = harness ] && [ ! -e "$BUILD_LOCK_DIR/go" ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i + 1)); done
[ "$p" != "${FAILS:-}" ] || { echo "error[E0425]: stand-in error of $p" >&2; exit 101; }
[ "$p" != tests ] || echo "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
C
  chmod +x "$d/bin/cargo"; mkdir "$d/deps"; mkfifo "$d/fifo"; cp "$(readlink -f "$(command -v bash)")" "$d/deps/backplane_hub-0123456789abcdef"
  ( cd "$r"; export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
    git init -q; git config core.hooksPath /dev/null; git config commit.gpgsign false
    for c in a b; do echo "fn $c() {}" > "native/host/src/$c.rs"; git add -A; git commit -qm "$c"; done ) > /dev/null 2>&1 || fail "no repository for the gate"
  ( cd "$r"; exec env -u BQ_HELD -u BP_BOAT_IDX -u BP_TEST_REPORT_COMPILER -u LAND_GATE_CARGO -u LAND_GATE_ENGINE -u LAND_GATE_WAIT_MAX PATH="$d/bin:$PATH" BUILD_LOCK_DIR="$d" \
    BUILD_SLOTS=1 LAND_GATE_LOCAL=1 BP_NO_BOAT=1 NO_SCCACHE=1 BQ_FIT_MB=24342 BQ_SLICE_DIR="$d/none" CARGO_TARGET_DIR="$d/target" BPT_BASE="$d/bpt" BPT_KEEP=0 BP_TMP="$d" \
    LAND_GATE_BASE=HEAD~1 LAND_GATE_WINCHECK=true "$@" bash scripts/land-gate.sh ) > "$d/gate.log" 2>&1 & gp=$!; pids+=($gp); }
gate_once() { new gateonce; hold slot.0 120; local h=${pids[${#pids[@]} - 1]} gp rc=0 o i   # the gate's hub step stands in the line once: a job that came meanwhile goes after all of it
  gate_start; for ((i = 0; i < 1200; i++)); do [ -z "$(ls "$d" | grep '^line')" ] || break; sleep 0.05; done; [ "$i" -lt 1200 ] || fail "the gate never queued"; unhold "$h" slot.0
  [ "$(order 1)" = "harness $BQ_MB_HUB_TEST," ] || fail "the harness is not first: $(order 1)"
  q other 0.1 BUILD_SLOTS=1; await_wait other; : > "$d/go"
  o=$(order 4); wait "$gp" || rc=$?
  [ "$o" = "harness $BQ_MB_HUB_TEST,check $BQ_MB_HUB_TEST,tests $BQ_MB_TESTS,other local," ] || fail "the gate's step is not one job, or its weight is not a hub test's until the tests run: $o"
  [ "$rc" = 0 ] && tail -n 1 "$d/gate.log" | grep -qE '^gate: passed in [0-9]+m[0-9]+s: host: unit tests [0-9]+s, host: Windows check [0-9]+s$' || fail "the gate: exit $rc"
  [ "$(grep -c 'queued behind' "$d/gate.log")" = 1 ] || fail "it queued more than once"
  sed 's/ -j [0-9]*//' "$d/calls" | sed -n 2p | grep -qx 'check --locked --offline --bins' || fail "the check is not what it was: $(cat "$d/calls")"
  sed 's/ -j [0-9]*//' "$d/calls" | sed -n 3p | grep -qE '^test --locked --offline --( --skip |$)' || fail "the suite is not what it was: $(cat "$d/calls")"; }
gate_red() { new "gatered$1"; local gp rc=0; : > "$d/go"; gate_start FAILS=$1; wait "$gp" || rc=$?   # either command's failure is the gate's, with its output
  [ "$rc" = 1 ] && grep -q "stand-in error of $1" "$d/gate.log" && tail -n 1 "$d/gate.log" | grep -q '^gate: FAILED after .*host: unit tests FAILED' || fail "$1 fails, the gate: exit $rc"; }
gate_red_check() { gate_red check; [ "$(tr '\n' ' ' < "$d/order" | tr -d '0-9')" = "harness  check  " ] || fail "after a failed check: $(cat "$d/order")"; }
gate_red_tests() { gate_red tests; grep -q '^check' "$d/order" || fail "the programs were not checked: $(cat "$d/order")"; }
all="first_come newcomer no_block boat_only box_turns bad_job unfair gone main_low main_high main_waits main_idle main_over no_box main_fits old_head bpt_rm_safe gate_once gate_red_check gate_red_tests"; run=(${*:-$all}); jobs=(); bad=0
for c in "${run[@]}"; do ( trap 'for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || :; done' EXIT; pids=(); $c ) & jobs+=($!); done
for i in "${!run[@]}"; do if wait "${jobs[$i]}"; then echo "build_queue: ${run[$i]} ok"; else echo "build_queue: ${run[$i]} FAILED"; bad=1; fi; done
[ "$bad" = 0 ] && echo "build_queue_test: all passed"; exit "$bad"
