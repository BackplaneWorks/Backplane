#!/bin/bash
# The build queue of scripts/lib-buildslot.sh: tickets, and who goes next. Stand-in jobs and a stand-in Boat; its own lock dir; about 15 s.
#   bash test/land/build_queue_test.sh [CASE...]     BQ_SCRIPTS=DIR: the scripts to test (default: this checkout's)
set -eu
S=$(cd "${BQ_SCRIPTS:-$(dirname "$0")/../../scripts}" && pwd); . "$S/lib-buildslot.sh"
root=$(mktemp -d "$BP_TMP/queue.XXXXXX"); pids=()
trap 'for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || :; done; rm -rf "$root"' EXIT
unset BQ_FAIR BQ_MAIN BQ_OFFLOAD BQ_OFFLOAD_AFTER BQ_WAIT_MAX BUILD_SLOTS BP_NO_BOAT BP_ON_BOAT
export BQ_NO_SCOPE=1 GPUI_DEV_DIR=$root/dev BQ_LOW_GB=0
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
bo_try() { case "$name" in bad*) flock -n -E 200 "$d/boat.0" true || return 200; return 98;; esac; flock -n -E 200 -o "$d/boat.0" env ON=boat "$@"; }
[ -z "${Q_SLOTS:-}" ] || bq_slots() { echo "$Q_SLOTS"; }   # (as sized by itself, whatever this machine has)
bq_run "" sh -c 'echo "$1 ${ON:-local}" >> "$BUILD_LOCK_DIR/order"; sleep "$2"; echo "$1" >> "$BUILD_LOCK_DIR/ended"' sh "$name" "$secs"
Q
q() { local n=$1 s=$2; shift 2; env BUILD_LOCK_DIR="$d" "$@" bash "$root/q" "$S" "$n" "$s" > "$d/$n.log" 2>&1 & pids+=($!); }
hold() { ( exec 7> "$d/$1"; flock 7; exec sleep "$2" ) > /dev/null 2>&1 & pids+=($!); sleep 0.2; }   # (the sleep itself holds it: killed, it lets go)
order() { local w=$1 i; for ((i = 0; i < 300; i++)); do [ -f "$d/order" ] && [ "$(wc -l < "$d/order")" -ge "$w" ] && break; sleep 0.1; done; [ ! -f "$d/order" ] || tr '\n' ',' < "$d/order"; }
new() { d=$root/$1; mkdir "$d"; }

# each case in its own lock dir, all at once
first_come() ( new first; hold slot.0 3   # one slot: strictly in the order they came
  for i in 1 2 3 4 5; do q "j$i" 0.1 BUILD_SLOTS=1; sleep 0.3; done
  o=$(order 5); [ "$o" = "j1 local,j2 local,j3 local,j4 local,j5 local," ] || fail "order: $o"
  sleep 0.5; [ -z "$(ls "$d" | grep line)" ] || fail "tickets left: $(ls "$d" | grep line)" )
newcomer() ( new newcomer; hold slot.0 2.5   # a job that comes as the slot frees does not pass the ones already waiting
  q old1 1.5 BUILD_SLOTS=1; sleep 0.3; q old2 0.1 BUILD_SLOTS=1; sleep 2.6; q new 0.1 BUILD_SLOTS=1
  o=$(order 3); [ "$o" = "old1 local,old2 local,new local," ] || fail "newcomer: $o" )
no_block() ( new noblock; hold slot.0 14   # a local-only job at the head of the slot line does not hold up the box, nor a Boat-only one the slot
  q localonly 0.1 BUILD_SLOTS=1; sleep 0.3; q either 0.1 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=1
  o=$(order 1); [ "$o" = "either boat," ] || fail "the box was held up: $o" )
boat_only() ( new boatonly; hold boat.0 12
  q gate 0.1 BUILD_SLOTS=0 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; sleep 0.3; q plain 0.1 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0
  o=$(order 1); [ "$o" = "plain local," ] || fail "the slot was held up: $o" )
box_turns() ( new boxturns; hold slot.0 25; hold boat.0 4   # a plain job that came after a gate does not take the box before it
  q gate 0.1 BUILD_SLOTS=0 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; sleep 0.5
  for i in 1 2 3; do q "plain$i" 0.1 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; sleep 0.3; done
  o=$(order 4); [ "$o" = "gate boat,plain1 boat,plain2 boat,plain3 boat," ] || fail "box order: $o" )
bad_job() ( new bad; hold slot.0 11; hold boat.0 3   # a job no box can take goes to the back of the Boat line; once it runs here it holds no ticket
  q bad 3 BUILD_SLOTS=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0; sleep 0.5; q good 0.1 BUILD_SLOTS=0 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0
  o=$(order 1); [ "$o" = "good boat," ] || fail "a bad job blocks the box: $o"
  o=$(order 2); [ "$o" = "good boat,bad local," ] || fail "the bad job never ran here: $o"; [ -z "$(ls "$d" | grep line)" ] || fail "it runs and still stands in line: $(ls "$d" | grep line)" )
unfair() ( new unfair; hold slot.0 4; hold slot.1 60   # BQ_FAIR=0 waits in no line; the main builder neither
  q a 0.1 BUILD_SLOTS=1; q free 0.1 BUILD_SLOTS=2 BQ_FAIR=0; q main 0.1 BUILD_SLOTS=1 BQ_MAIN=1
  for ((i = 0; i < 80; i++)); do [ "$(ls "$d" | grep -c '^line')" = 1 ] && grep -q 'place ' "$d/a.log" 2>/dev/null && break; sleep 0.05; done
  [ "$(ls "$d" | grep -c '^line')" = 1 ] || fail "tickets: $(ls "$d")"
  o=$(order 3); for j in a free main; do case "$o" in *"$j local"*) ;; *) fail "$j never ran: $o";; esac; done )
gone() ( new gone; hold slot.0 4   # a waiter killed outright holds nobody up; one that gives up says so (75) and leaves no ticket
  q dead 0.1 BUILD_SLOTS=1; k=${pids[${#pids[@]} - 1]}; for ((i = 0; i < 40; i++)); do grep -q 'place ' "$d/dead.log" 2>/dev/null && break; sleep 0.05; done
  q quits 0.1 BUILD_SLOTS=1 BQ_WAIT_MAX=1; w=$!; for ((i = 0; i < 40; i++)); do grep -q 'place ' "$d/quits.log" 2>/dev/null && break; sleep 0.05; done
  q after 0.1 BUILD_SLOTS=1; kill -9 "$k"
  rc=0; wait "$w" || rc=$?; [ "$rc" = 75 ] || fail "giving up: exit $rc"; grep -q 'place 2 in line' "$d/quits.log" || fail "its place is not said"
  o=$(order 1); [ "$o" = "after local," ] || fail "after a dead waiter: $o" )
# The main builder's loop is up (a stand-in of its name) and two slots, as sized by itself. lane NAME SECS, main NAME SECS; ended: who is done
loop_up() { new "$1"; mkdir -p "$d/dev"; echo 'sleep 40; :' > "$d/main-build.sh"; bash "$d/main-build.sh" > /dev/null 2>&1 & pids+=($!); echo "$!" > "$d/dev/.main-build.pid"; lane() { q "$1" "$2" Q_SLOTS=2 GPUI_DEV_DIR="$d/dev" "${@:3}"; }; main() { lane "$1" "$2" BQ_MAIN=1; }; }
BOX="BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=60"   # a box could take this job (it is not asked for in the time of a case)
ended() { [ ! -f "$d/ended" ] || tr '\n' ',' < "$d/ended"; }
main_low() ( loop_up mainlow; hold slot.1 1; main m 4; sleep 1.5; lane a 1; sleep 0.3; lane b 0.1   # main came while the last slot was busy and sits in slot 0: slot 1 is the lanes'
  o=$(order 2); [ "$o" = "m local,a local," ] && [ -z "$(ended)" ] || fail "no lane beside main in slot 0: $o ended: $(ended)"
  o=$(order 3); [ "$o" = "m local,a local,b local," ] && [[ "$(ended)" == a,* ]] || fail "three at once, or b waited for main: $o ended: $(ended)" )
main_high() ( loop_up mainhigh; main m 4; sleep 0.7; lane a 1; sleep 0.3; lane b 0.1   # main in slot 1
  o=$(order 3); [ "$o" = "m local,a local,b local," ] && [[ "$(ended)" == a,* ]] || fail "beside main in slot 1: $o ended: $(ended)" )
main_waits() ( loop_up mainwaits; hold slot.0 2; hold slot.1 5; lane a 1; sleep 0.3; main m 6; o=$(order 1); [ "$o" = "m local," ] || fail "a lane went before the waiting main: $o"
  o=$(order 2); [ "$o" = "m local,a local," ] && [ -z "$(ended)" ] || fail "the other slot is not the lanes' once main is in: $o ended: $(ended)" )
main_idle() ( loop_up mainidle; for i in 1 2 3; do lane "j$i" 0.7 $BOX; done; o=$(order 3); [ "$(ended | tr -cd , | wc -c)" -ge 2 ] || fail "lanes took the slot kept for main: $o ended: $(ended)"
  echo "0 1999999999.5" > "$d/main.slot"; lane a 1.5 $BOX; order 4 > /dev/null; lane b 0.1 $BOX; order 5 > /dev/null; case "$(ended)" in *a,*) ;; *) fail "what a dead main left counts: $(ended)";; esac )
main_over() ( loop_up mainover; hold slot.1 1; main m 2.5   # main ends in slot 0 while a lane sits in slot 1: slot 0 is kept for the next main
  [ "$(order 1)" = "m local," ] || fail "m did not start first: $(cat "$d/order")"
  lane a 6 $BOX; [ "$(order 2)" = "m local,a local," ] || fail "a did not start beside m: $(cat "$d/order")"
  lane b 0.1 $BOX
  for ((i = 0; i < 100; i++)); do case "$(ended)" in *m,*) break;; esac; sleep 0.05; done
  main m2 0.1
  o=$(order 4); [ "$o" = "m local,a local,m2 local,b local," ] || fail "the lanes held both slots: $o"; [[ "$(ended)" == m,m2,a,* ]] || fail "ended: $(ended)" )
no_box() ( loop_up nobox; lane a 2.5; sleep 0.3; lane b 4 $BOX Q_NOBOX=1; sleep 0.3; lane c 0.1; sleep 0.3   # no box for these, main idle: both slots are the lanes', and no third runs
  o=$(order 2); [ "$o" = "a local,b local," ] && [ -z "$(ended)" ] || fail "two lanes do not run at once: $o ended: $(ended)"; main m 2.5; sleep 0.5; lane e 0.1
  o=$(order 3); [ "$o" = "a local,b local,m local," ] && [[ "$(ended)" == a, ]] || fail "main is not next, after one build: $o ended: $(ended)"; order 5 > /dev/null; [[ "$(ended)" == a,b,* ]] || fail "three at once: $(ended)" )
main_fits() ( loop_up mainfits; w="BQ_FIT_MB=24342 BQ_SLICE_DIR=$d/none"; lane big 2 $w BQ_JOB_MB=14000; sleep 0.3; lane small 5 $w BQ_JOB_MB=3600; sleep 0.5; q m 0.1 Q_SLOTS=2 GPUI_DEV_DIR="$d/dev" BQ_MAIN=1 $w BQ_JOB_MB=15300
  sleep 0.5; lane c 0.1 $w BQ_JOB_MB=2000; o=$(order 3); [ "$o" = "big local,small local,m local," ] && [[ "$(ended)" == big,* ]] && [[ "$(ended)" != *small* ]] || fail "main waits for more than the large one: $o ended: $(ended)" )
old_head() ( loop_up oldhead; hold slot.1 1; main m 4; sleep 1.5; sleep 30 & p=$!; pids+=($p); : > "$d/line.5.$p.$(bq_start "$p")"   # an older worktree's ticket (no weight) sees slot 0 only
  lane a 1 BQ_FIT_MB=24342 BQ_JOB_MB=3000 BQ_SLICE_DIR="$d/none"; o=$(order 2); [ "$o" = "m local,a local," ] && [ -z "$(ended)" ] || fail "an old ticket holds up slot 1: $o ended: $(ended)"
  sleep 3; lane b 0.1 BQ_FIT_MB=24342 BQ_JOB_MB=3000 BQ_SLICE_DIR="$d/none"; sleep 1.5; o=$(order 2); [ "$o" = "m local,a local," ] || fail "an old ticket was passed for a slot it can use: $o" )
bpt_rm_safe() ( new bptrm; local out="$d/outside" t l err mb d2 ro; mkdir -p "$out"; echo keep > "$out/keep.txt"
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
  case "$(cat "$d/rm-args")" in *"-rf -x -- $d2"*) ;; *) fail "bsd -x not chosen: $(cat "$d/rm-args")";; esac )
all="first_come newcomer no_block boat_only box_turns bad_job unfair gone main_low main_high main_waits main_idle main_over no_box main_fits old_head bpt_rm_safe"; run=(${*:-$all}); jobs=(); bad=0
for c in "${run[@]}"; do ( trap 'for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || :; done' EXIT; pids=(); $c ) & jobs+=($!); done
for i in "${!run[@]}"; do if wait "${jobs[$i]}"; then echo "build_queue: ${run[$i]} ok"; else echo "build_queue: ${run[$i]} FAILED"; bad=1; fi; done
[ "$bad" = 0 ] && echo "build_queue_test: all passed"; exit "$bad"
