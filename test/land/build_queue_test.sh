#!/bin/bash
# The build queue of scripts/lib-buildslot.sh: tickets, and who goes next. Stand-in jobs and a stand-in Boat; its own lock dir; about 15 s.
#   bash test/land/build_queue_test.sh
set -eu
. "$(dirname "$0")/../../scripts/lib-buildslot.sh"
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
. "$1/scripts/lib-buildslot.sh"; name=$2; secs=$3
bo_ready() { return 0; }
bo_try() { case "$name" in bad*) flock -n -E 200 "$d/boat.0" true || return 200; return 98;; esac; flock -n -E 200 -o "$d/boat.0" env ON=boat "$@"; }
bq_run "" sh -c 'echo "$1 ${ON:-local}" >> "$BUILD_LOCK_DIR/order"; sleep "$2"' sh "$name" "$secs"
Q
repo=$(cd "$(dirname "$0")/../.." && pwd)
q() { local n=$1 s=$2; shift 2; env BUILD_LOCK_DIR="$d" "$@" bash "$root/q" "$repo" "$n" "$s" > "$d/$n.log" 2>&1 & pids+=($!); }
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
unfair() ( new unfair; hold slot.0 1.5; hold slot.1 60   # BQ_FAIR=0 waits in no line; the main builder neither
  q a 0.1 BUILD_SLOTS=1; q free 0.1 BUILD_SLOTS=2 BQ_FAIR=0; q main 0.1 BUILD_SLOTS=1 BQ_MAIN=1; sleep 0.8
  [ "$(ls "$d" | grep -c '^line')" = 1 ] || fail "tickets: $(ls "$d")"
  o=$(order 3); for j in a free main; do case "$o" in *"$j local"*) ;; *) fail "$j never ran: $o";; esac; done )
gone() ( new gone; hold slot.0 4   # a waiter killed outright holds nobody up; one that gives up says so (75) and leaves no ticket
  q dead 0.1 BUILD_SLOTS=1; k=${pids[${#pids[@]} - 1]}; sleep 0.6; q quits 0.1 BUILD_SLOTS=1 BQ_WAIT_MAX=1; w=$!; sleep 0.3; q after 0.1 BUILD_SLOTS=1; kill -9 "$k"
  rc=0; wait "$w" || rc=$?; [ "$rc" = 75 ] || fail "giving up: exit $rc"; grep -q 'place 2 in line' "$d/quits.log" || fail "its place is not said"
  o=$(order 1); [ "$o" = "after local," ] || fail "after a dead waiter: $o" )
run=(first_come newcomer no_block boat_only box_turns bad_job unfair gone); jobs=(); bad=0
for c in "${run[@]}"; do ( trap 'for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || :; done' EXIT; pids=(); $c ) & jobs+=($!); done
for i in "${!run[@]}"; do if wait "${jobs[$i]}"; then echo "build_queue: ${run[$i]} ok"; else echo "build_queue: ${run[$i]} FAILED"; bad=1; fi; done
[ "$bad" = 0 ] && echo "build_queue_test: all passed"; exit "$bad"
