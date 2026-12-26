#!/bin/bash
# A Boat build box stays on for as long as a job has it, and not much longer (scripts/lib-boat.sh bo_keep and bo_finish, scripts/boat-run.py,
# scripts/boat-pool.sh reap).
#   test/boat-stays-on.sh        exit 0 when it holds; every case at the same time
#   test/boat-stays-on.sh CASE   one case (the list is CASES below)
#   BOAT_SCRIPTS=DIR             the scripts to test (default: this checkout's)
# No Boat, no network. `boat` is the stand-in below, whose boxes switch off when their time is up, and an attach to a box that is off stays open and
# silent, as Boat's does. Seconds here stand for minutes there.
# The real boat is out of reach, also for a process that outlives its case: a copy of the scripts is tested in which every call names the stand-in by its
# full path, PATH has no real one, and in the real one's place is a trap that only writes down that it was called. (Dec 26: a leftover reaper of this
# test found the real boat and stopped nine build boxes.) A case ends when all it started has ended, and only then its folder goes.
set -eu
CASES="long next stopped silent mute killed brief grab middle giveup dead dead-mid reap-nofolder reap-empty reap-one reap-kept"
if [ $# = 0 ]; then
  pids=(); bad=0
  for c in $CASES; do bash "$0" "$c" & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || bad=1; done
  [ "$bad" = 0 ] || exit 1
  echo "boat-stays-on: ok"; exit 0
fi
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/boat-on.XXXXXX"); REAL=$(mktemp -d "$BP_TMP/boat-real.XXXXXX")   # REAL: the trap; it outlives T
S=$T/scripts; mkdir -p "$T/bin" "$T/locks" "$S"; cp -r "${BOAT_SCRIPTS:-$root/scripts}/." "$S"   # (/. : a link is not copied as one)
printf '#!/bin/bash\necho "$*" >> "%s/called"\nexit 1\n' "$REAL" > "$REAL/boat"; chmod +x "$REAL/boat"
sed -i "s|\bboat --no-update|$T/bin/boat --no-update|g; s|sleep 20 |sleep 1 |; s|sleep 5$|sleep 1|" "$S"/lib-boat.sh "$S"/boat-*.sh   # (and the reaper looks every second)
sed -i "s|\"boat\", \"--no-update\"|\"$T/bin/boat\", \"--no-update\"|g" "$S/boat-run.py"
export BOAT_API_URL=http://127.0.0.1:9   # and a real one could not get through
export PATH=$REAL:/usr/bin:/bin BOAT_T=$T S BUILD_LOCK_DIR=$T/locks BP_BOAT_POOL=2 BP_BOAT_TTL=6 BP_BOAT_QUIET=1 BP_BOAT_AFFINITY=0
IFS=: read -ra dirs <<< "$PATH"   # no boat but the trap, or this test does not run
for x in "${dirs[@]}"; do [ "$x" = "$REAL" ] || [ ! -e "$x/boat" ] || { echo "boat-stays-on: REFUSED: a boat that is not the stand-in is on PATH: $x/boat" >&2; rm -rf "$T" "$REAL"; exit 2; }; done
unset BP_BOAT_IDX BP_BOAT_KEY BP_BOAT_IDLE BP_NO_BOAT BP_ON_BOAT
: > "$T/calls"; : > "$T/err"; git init -q "$T/r"

# every process this case started: they all have BOAT_T in their environment
mine() { env -u BOAT_T bash -c 'grep -lsaF "BOAT_T=$1" /proc/[0-9]*/environ | cut -d/ -f3' _ "$T"; }   # (without it itself)
gone() { local n=0; while [ -n "$(mine)" ]; do n=$((n + 1)); [ "$n" -lt "$1" ] || return 1; sleep 0.2; done; }
cleanup() { trap - EXIT; : > "$T/over"; kill $(jobs -p) 2> /dev/null || :; gone 5 || { kill $(mine) 2> /dev/null || :; gone 10 || kill -9 $(mine) 2> /dev/null || :; }; rm -rf "$T" "$REAL"; }
trap cleanup EXIT; trap 'exit 143' TERM INT HUP
fail() { echo "boat-stays-on: FAILED: $case: $*" >&2; { echo "  calls:"; sed 's/^/    /' "$T/calls"; echo "  stderr:"; tail -20 "$T/err" | sed 's/^/    /'; } >&2; exit 1; }
case=$1

cat > "$T/bin/boat" <<'EOF'
#!/bin/bash
# boxes bx_0 and bx_1: a folder each, `until` (when it switches off), `off` (it is), pids; every call that matters goes to $BOAT_T/calls
unknown() { echo "UNKNOWN call: $*" | tee -a "$BOAT_T/calls" >&2; exit 64; }
all="$*"; [ "$1" = --no-update ] || unknown "$all"; shift
box() { case "$1" in bx_0|bx_1) ;; *) unknown "$all";; esac; }
off() { [ -e "$BOAT_T/$1/off" ] || { [ "$(date +%s)" -ge "$(cat "$BOAT_T/$1/until")" ] && echo "$1 off" >> "$BOAT_T/calls" && : > "$BOAT_T/$1/off"; }; }
state() { if [ -e "$BOAT_T/over" ] || off "$1"; then echo stopped; else echo idle; fi; }   # over: the case is done, the reaper may go
row() { echo "{\"id\":\"bx_$1\",\"name\":\"bp-build-$1\",\"state\":\"$(state "bx_$1")\",\"archiveAfter\":\"$(date -u -d "@$(cat "$BOAT_T/bx_$1/until")" +%FT%T.000Z)\"}"; }
case "$1 $#" in
  "list 3") [ "$2 $3" = "--all --json" ] || unknown "$all"; echo "{\"sandboxes\":[$(row 0),$(row 1)]}" ;;
  "info 3") box "$2"; [ "$3" = --json ] || unknown "$all"; echo "$2 asked" >> "$BOAT_T/calls"
    [ ! -e "$BOAT_T/mute" ] || { echo '{"code":"internal","status":500}'; exit 1; }; echo "{\"sandbox\":{\"id\":\"$2\",\"state\":\"$(state "$2")\"}}" ;;
  "resume 2") box "$2"; rm -f "$BOAT_T/$2/off"; echo $(( $(date +%s) + 900 )) > "$BOAT_T/$2/until" ;;
  "extend 4") box "$2"; [ "$3" = --ttl ] || unknown "$all"; off "$2" && exit 1; [ "$4" != 900 ] || [ ! -e "$BOAT_T/hiccup" ] || { rm "$BOAT_T/hiccup"; exit 1; }
    [ "$4" != 900 ] || [ ! -e "$BOAT_T/slow-short" ] || { : > "$BOAT_T/shortening"; sleep 2; }; echo "$2 ttl $4" >> "$BOAT_T/calls"; echo $(( $(date +%s) + $4 )) > "$BOAT_T/$2/until" ;;
  "stop 2") box "$2"; echo "$2 stop" >> "$BOAT_T/calls"; : > "$BOAT_T/$2/off" ;;
  "exec 5"|"exec 6") b=$2; box "$b"; [ "$3" = --json ] || unknown "$all"
    case "$4 $#" in
      "--detach 5") HOME=$BOAT_T/$b setsid bash -c "$5" > /dev/null 2>&1 < /dev/null & p=$!
        n=$(date +%s%N); echo "$p" > "$BOAT_T/$b/$n.pid"; echo "{\"pid\":$n}" ;;
      "--kill 5") kill -- "-$(cat "$BOAT_T/$b/$5.pid")" ;;
      "--attach 5") while :; do
          if off "$b"; then kill -- "-$(cat "$BOAT_T/$b/$5.pid")" 2> /dev/null; exec sleep 1000; fi   # silent for good
          [ -e "$BOAT_T/$b/done" ] && { rm "$BOAT_T/$b/done"; echo "{\"type\":\"stdout\",\"data\":\"built on $b\\n\"}"; echo '{"type":"exit","exitCode":7}'; exit; }
          sleep 0.2; done ;;
      "--timeout 6") sleep 2; echo '{"stdout":""}' ;;   # bo_finish's cleanup: slow enough for the next job to have begun
      *) unknown "$all" ;;
    esac ;;
  *) unknown "$all" ;;
esac
EOF
# the job on the box: as long as `secs` says (the job script sets a T of its own, hence BOAT_T)
cat > "$T/job" <<'EOF'
#!/bin/bash
b=$(basename "$HOME"); echo "$b start" >> "$BOAT_T/calls"; sleep "$(cat "$BOAT_T/secs")"; echo "$b end" >> "$BOAT_T/calls"; : > "$HOME/done"
EOF
# scripts/cargo-q under the lease; only the copy is left out
cat > "$T/bin/cq" <<'EOF'
#!/bin/bash
. "$S/lib-boat.sh"; bo_sync() { mkdir -p "$BOAT_T/$1/.bpjobs/$3"; }
echo $$ > "$BOAT_T/jobpid"; echo "bx_$BP_BOAT_IDX taken" >> "$BOAT_T/calls"
if [ -e "$BOAT_T/slow-begin" ]; then eval "real_$(declare -f bo_box)"; bo_box() { sleep 5; real_bo_box "$@"; }; fi   # the lease is held long before bo_keep
bo_cargo "$@"
EOF
chmod +x "$T/bin/boat" "$T/bin/cq" "$T/job"

boxes() { local b; for b in bx_0 bx_1; do mkdir -p "$T/$b/ws/src/scripts"; cp "$T/job" "$T/$b/ws/src/scripts/cargo-q"; echo $(( $(date +%s) + $1 )) > "$T/$b/until"; done; }   # with $1 seconds left
run() { rc=0; out=$(cd "$T/r" && timeout 50 bash -c '. "$S/lib-boat.sh"; bo_try "$BOAT_T/bin/cq" test' 2>> "$T/err") || rc=$?; }
started() { until grep -q start "$T/calls"; do sleep 0.2; done; sleep 1; }
last() { grep "^$1 ttl " "$T/calls" | tail -1; }
short() { local n=0; until [ "$(last "$1")" = "$1 ttl 900" ]; do n=$((n + 1)); [ "$n" -lt 60 ] || fail "no short time after the last job"; sleep 0.2; done
  sleep 3; [ "$(last "$1")" = "$1 ttl 900" ] || fail "the time was made long again after the last job"; }
reap() { bash "$S/boat-pool.sh" reap 2>> "$T/err" & }
seen() { local n=0; until [ -s "$T/locks/boat.$1.last" ]; do n=$((n + 1)); [ "$n" -lt 50 ] || fail "no record was written for box $1"; sleep 0.1; done; [ $(( $(date +%s) - $(cat "$T/locks/boat.$1.last") )) -lt 20 ] || fail "the record of box $1 is not the time now"; }
stopped() { local n=0; until grep -q "^bx_$1 stop" "$T/calls"; do n=$((n + 1)); [ "$n" -lt 75 ] || fail "idle box $1 was not stopped"; sleep 0.2; done; }

case "$case" in
long) # a job longer than the box has left, and longer than any one time that is set (and Boat fails once when the short time is set after it)
  : > "$T/hiccup"
  boxes 3; echo 12 > "$T/secs"; run
  [ "$rc:$out" = "7:built on bx_0" ] || fail "rc $rc, '$out'"
  ! grep -q '^bx_0 off' "$T/calls" || fail "the box switched off under its job"; [ "$(grep -v taken "$T/calls" | head -1)" = "bx_0 ttl 6" ] || fail "the time was not set before the job"
  short bx_0; [ ! -e "$T/hiccup" ] || fail "Boat did not fail once" ;;
next) # two jobs right after each other: the first one's end does not touch the second's time
  boxes 3; echo 5 > "$T/secs"; run; run
  [ "$rc:$out" = "7:built on bx_0" ] || fail "rc $rc, '$out'"
  ! grep -q '^bx_0 off' "$T/calls" || fail "the box switched off under its job"; [ "$(grep -c '^bx_0 end' "$T/calls")" = 2 ] || fail "not two jobs on the box"
  ! awk '/start/{n++} /end/{e++} n == 2 && e < 2 && /ttl 900/{f=1} END{exit !f}' "$T/calls" || fail "the box was given the short time while the second job ran"
  short bx_0 ;;
stopped) # the box is stopped half way: the job goes to the other box, and the result is that one's
  boxes 900; echo 4 > "$T/secs"; { started; : > "$T/bx_0/off"; } & run
  [ "$rc:$out" = "7:built on bx_1" ] || fail "rc $rc, '$out'"
  ! grep -q 'bx_0 end' "$T/calls" || fail "the job on the stopped box ended"
  [ -e "$T/locks/boat.0.down" ] && [ ! -e "$T/locks/boat.pause" ] || fail "the stopped box, and it alone, is to be left out"
  short bx_1 ;;
silent|mute) # a silent job on a living box is left alone (40 times as long as the first question), also when Boat gives no answer about the box
  boxes 900; [ "$case" = silent ] || : > "$T/mute"; echo 8 > "$T/secs"; BP_BOAT_QUIET=0.2 run
  [ "$rc:$out" = "7:built on bx_0" ] && [ "$(grep -c start "$T/calls")" = 1 ] || fail "rc $rc, '$out'"
  [ "$(grep -c asked "$T/calls")" -gt 5 ] || fail "Boat was not asked" ;;
killed) # a job that goes without a word (killed) does not leave its box on for long
  boxes 900; echo 30 > "$T/secs"; { started; kill -9 "$(cat "$T/jobpid")"; } &
  rc=0; (cd "$T/r"; exec timeout 50 bash -c '. "$S/lib-boat.sh"; bo_try "$BOAT_T/bin/cq" test') > "$T/out" 2>> "$T/err" || rc=$?   # (to a file: its runner lives on)
  [ "$rc" = 137 ] || fail "rc $rc"
  short bx_0; ! grep -q end "$T/calls" || fail "the short time came only when the command had ended"
  kill -- "-$(cat "$T"/bx_0/*.pid)" ;;
brief) # someone holds the lease for a moment just when the short time is due: it is set after that
  export BP_BOAT_TTL=40; boxes 900; echo 1 > "$T/secs"; { until grep -q end "$T/calls"; do sleep 0.05; done; flock "$T/locks/boat.0" sleep 6; echo "let go" >> "$T/calls"; } & run
  [ "$rc" = 7 ] || fail "rc $rc"; short bx_0; [ "$(grep -E 'let go|ttl 900' "$T/calls" | tr '\n' ' ')" = "let go bx_0 ttl 900 " ] || fail "the order" ;;
grab|middle) # the next job takes the box long before it says so (grab), or in the very moment the short time is set (middle): never the short time while it has it
  export BP_BOAT_POOL=1 BP_BOAT_TTL=40; boxes 900; echo 4 > "$T/secs"; [ "$case" = grab ] || : > "$T/slow-short"; run; [ "$rc" = 7 ] || fail "rc $rc"
  [ "$case" = grab ] || until [ -e "$T/shortening" ]; do sleep 0.05; done; [ "$case" = middle ] || : > "$T/slow-begin"
  rc=200; n=0; while [ "$rc" = 200 ]; do n=$((n + 1)); [ "$n" -lt 100 ] || fail "the box was never free"; run; [ "$rc" != 200 ] || sleep 0.1; done; [ "$rc:$out" = "7:built on bx_0" ] || fail "second job: rc $rc"
  [ "$case" = grab ] || [ "$n" -gt 1 ] || fail "the second job did not come in the middle"
  awk '/taken/{n++} /end/{e++} n == 2 && e < 2 && /ttl 900/{f=1} END{exit f}' "$T/calls" || fail "the short time was set on the second job"
  [ "$case" = middle ] && [ "$(grep -c 'ttl 900' "$T/calls")" != 1 ] && fail "the first job's short time was not the one before the second"
  ! grep -q '^bx_0 off' "$T/calls" || fail "the box switched off under its job"; short bx_0 ;;
giveup) # the lease stays held and no job says so: it stops trying, with one line in the log
  export BP_BOAT_SHORT_TRY=3 BP_BOAT_TTL=40; boxes 900; echo 1 > "$T/secs"; { until grep -q end "$T/calls"; do sleep 0.05; done; flock "$T/locks/boat.0" sleep 12; } & h=$!; run; [ "$rc" = 7 ] || fail "rc $rc"
  wait $h; sleep 2; ! grep -q 'ttl 900' "$T/calls" || fail "it went on trying"; [ "$(grep -c 'bp-build-0 (bx_0): could not set its short time (its lease was held)' "$T/locks/boat.log")" = 1 ] || fail "not said once: $(cat "$T/locks/boat.log")" ;;
dead|dead-mid) # everything here is killed, right after the job or during it: a later reaper leaves the box while its time could still be a job's, then stops it
  boxes 900; echo 2 > "$T/secs"; if [ "$case" = dead ]; then run; [ "$rc" = 7 ] || fail "rc $rc"; else { started; kill -9 $(mine); } 2> /dev/null & run; fi
  kill -9 $(mine) 2> /dev/null || :; gone 25 || fail "not all killed"; ! grep -q 'ttl 900' "$T/calls" || fail "it was shortened: nothing to see here"
  [ -e "$T/locks/boat.0.last" ] || echo 1000 > "$T/locks/boat.0.last"; echo $(( $(date +%s) + 3000 )) > "$T/bx_0/until"; : > "$T/bx_1/off"
  BP_BOAT_TTL=3600 BP_BOAT_IDLE=2 reap; sleep 5; ! grep -q stop "$T/calls" || fail "stopped while its time could be a running job's"
  echo $(( $(date +%s) + 2600 )) > "$T/bx_0/until"; stopped 0 ;;
reap-nofolder|reap-empty) # a reaper that knows nothing about the boxes stops none, and looks again later
  boxes 900; [ "$case" = reap-empty ] || rm -r "$T/locks"
  BP_BOAT_IDLE=300 reap; seen 0; seen 1; sleep 3; ! grep -q stop "$T/calls" || fail "a box without a record was stopped" ;;
reap-one) # one box has no record: only the other one, idle for long, is stopped; the first counts from now and is stopped in its turn
  boxes 300; echo 1000 > "$T/locks/boat.0.last"
  BP_BOAT_IDLE=6 reap; stopped 0; seen 1; ! grep -q 'bx_1 stop' "$T/calls" || fail "the box without a record was stopped with the other"
  stopped 1 ;;
reap-kept) # a box a job keeps on, whose lease is not in this folder: not stopped, however old the record; when its time is a finished job's, it is
  boxes 3000; echo 1000 > "$T/locks/boat.0.last"; echo 1000 > "$T/locks/boat.1.last"
  echo $(( $(date +%s) + 2000 )) > "$T/bx_1/until"   # (also when its time runs low: no job of this folder was ever on it)
  BP_BOAT_TTL=3600 BP_BOAT_IDLE=300 reap; sleep 4; ! grep -q stop "$T/calls" || fail "a box with a job on it was stopped"
  echo $(( $(date +%s) + 900 )) > "$T/bx_0/until"; stopped 0; ! grep -q 'bx_1 stop' "$T/calls" || fail "the box with the job was stopped too" ;;
*) fail "no such case" ;;
esac
# the end: everything this case started ends by itself, and nobody asked the stand-in for something it does not know, or reached for the real boat
: > "$T/over"; gone 75 || fail "still running: $(for p in $(mine); do tr '\0' ' ' < "/proc/$p/cmdline" | cut -c1-120 | head -1; done)"
! grep UNKNOWN "$T/calls" || fail "a call the stand-in does not know"
[ ! -e "$REAL/called" ] || fail "the real boat would have been called: $(cat "$REAL/called")"
echo "ok: $case"
