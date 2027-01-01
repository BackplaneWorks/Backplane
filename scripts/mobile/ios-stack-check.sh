#!/bin/sh
# Launches the built simulator app with a thread open from last time, on an iPhone's 1 MB main stack, and fails when it dies or comes near the end of it.
# An iPhone gives the main thread 1 MB and the simulator 8, so a screen too deep for a phone passed every test and crashed at launch on the phone
# (build 202612310920). Simulator builds are linked with the phone's size (OTHER_LDFLAGS in project.pbxproj); this also checks that they still are.
#   scripts/mobile/ios-stack-check.sh <Backplane.app> [device type]...     on a Mac; no hub needed (test/e2e/ios/stack/open-thread.json)
# A Debug build, or a Release one with BP_MEASURE: the pairing comes from BACKPLANE_LINK. It makes its own simulators and deletes them.
# A simulator can stop answering: on 2027-01-01 the app had started, its simulator never said so, and `simctl launch` waited 95 minutes for it. So each
# call has a time limit. A device type whose simulator hangs gets one more try, alone and on a new simulator; a second hang fails the check.
# A failure the check itself found is never tried again. test/ci/ios_stack_check_test.sh
# env: LIMIT_KB (default 640), SECS it is watched once the thread is open (default 6), SHOTS (a folder for a picture of each),
#      SIM_LIMIT, BOOT_LIMIT (seconds a simctl call may take: 180, and 300 to start a simulator)
set -u
[ "$(uname -s)" = Darwin ] || { echo "ios-stack-check.sh: must run on macOS" >&2; exit 2; }
APP=${1:?usage: ios-stack-check.sh <Backplane.app> [device type]...}; shift
[ -d "$APP" ] || { echo "no app at $APP" >&2; exit 2; }
xcrun -f simctl >/dev/null 2>&1 || export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer # (the command line tools alone have none)
SEED=$(cd "$(dirname "$0")/../.." && pwd)/test/e2e/ios/stack/open-thread.json; ID=dev.backplane.gpui; LIMIT_KB=${LIMIT_KB:-640}; SECS=${SECS:-6}
SIM_LIMIT=${SIM_LIMIT:-180}; BOOT_LIMIT=${BOOT_LIMIT:-300}
W=$(mktemp -d) || exit 2; HUNG=$W/hung
# lim SECONDS COMMAND...: 124 when it had to be ended (macOS has no timeout command)
lim() {
  perl -e 'my $s = shift; my $p = fork; defined $p or exit 125; if (!$p) { exec @ARGV or exit 127 }
    $SIG{ALRM} = sub { kill 9, $p; exit 124 }; $SIG{INT} = $SIG{TERM} = sub { kill 9, $p; exit 130 };
    alarm $s; waitpid $p, 0; exit($? & 127 ? 128 + ($? & 127) : $? >> 8)' "$@"
}
# simctl with its limit; a call that hangs is written to $HUNG (this also runs in subshells)
sim() {
  case $1 in bootstatus) t=$BOOT_LIMIT ;; *) t=$SIM_LIMIT ;; esac
  lim "$t" xcrun simctl "$@"; r=$?
  [ $r != 124 ] || echo "simctl $1 gave no answer in $t s" >> "$HUNG"
  return $r
}
# by default the newest ordinary iPhone, and the foldable one where this Xcode has it
[ $# -gt 0 ] || { IFS='
'; set -- $({ sim list -j devicetypes runtimes || sim list -j devicetypes runtimes; } | python3 -c '
import json,sys
j=json.load(sys.stdin); can={t["name"] for r in j["runtimes"] if r["isAvailable"] and r["platform"]=="iOS" for t in r["supportedDeviceTypes"]}
n=[t["name"] for t in j["devicetypes"] if t["name"] in can and t["name"].startswith("iPhone")]
one=[x for x in n if "Duo" not in x]; print("\n".join(one[:1]+[x for x in n if "Duo" in x][:1]))'); unset IFS; }
[ $# -gt 0 ] || { echo "no iPhone simulator can be made here" >&2; exit 2; }
rm -f "$HUNG"; rc=0
if [ -z "${STACK_ONE:-}" ]; then # side by side, one of these for each; it ends with 75 when its simulator hung, and leaves the simulator's id in $W/N.sim
  n=0; pids=; again=
  trap 'kill $pids 2>/dev/null; wait; rm -rf "$W"; exit 130' INT TERM
  for type in "$@"; do n=$((n + 1)); STACK_ONE="$W/$n.sim" sh "$0" "$APP" "$type" > "$W/$n" 2>&1 & pids="$pids $!"; done
  n=0; for p in $pids; do n=$((n + 1)); wait "$p"; one=$?; cat "$W/$n"; case $one in 0) ;; 75) again="$again $n" ;; *) rc=1 ;; esac; done
  n=0; for type in "$@"; do
    n=$((n + 1)); case " $again " in *" $n "*) ;; *) continue ;; esac
    echo "again: $type, alone and on a new simulator"
    [ ! -s "$W/$n.sim" ] || { sim shutdown "$(cat "$W/$n.sim")"; sim delete "$(cat "$W/$n.sim")"; } >/dev/null 2>&1
    STACK_ONE="$W/$n.sim" sh "$0" "$APP" "$type" > "$W/$n" 2>&1 & pids=$!
    wait "$pids"; one=$?; cat "$W/$n"
    case $one in 0) ;; 75) echo "FAIL $type: the simulator hung twice"; rc=1 ;; *) rc=1 ;; esac
  done
  rm -rf "$W"; exit $rc
fi
U=; gone() { [ -z "$U" ] || { sim shutdown "$U"; sim delete "$U" && rm -f "$STACK_ONE"; } >/dev/null 2>&1; U=; }
trap 'gone; rm -rf "$W"' EXIT; trap 'exit 130' INT TERM
fail() { [ ! -e "$HUNG" ] || return 0; echo "FAIL $*"; rc=1; } # (what follows from a hang is not a finding)
for type in "$@"; do
  U=$(sim create bp-stack-check "$type" 2>/dev/null) || { fail "$type: no simulator"; U=; break; }; echo "$U" > "$STACK_ONE"
  sim bootstatus "$U" -b >/dev/null 2>&1; [ ! -e "$HUNG" ] || break
  sim install "$U" "$APP" || { fail "$type: the app does not install"; break; }
  for what in fresh open again; do
    [ ! -e "$HUNG" ] || break
    if [ "$what" != fresh ]; then # (each time: the app writes its own state over it)
      sim terminate "$U" $ID >/dev/null 2>&1
      D=$(sim get_app_container "$U" $ID data) && [ -d "$D" ] || { fail "$type, $what: the app has no data folder"; continue; }
      python3 - "$SEED" "$D" <<'PY' || { fail "$type, $what: the saved thread was not written"; continue; }
import json,os,shutil,sys
seed=json.load(open(sys.argv[1])); hub=seed["shell"]["hub"]; base=sys.argv[2]+"/Library/Application Support/snapshots-v2"
shutil.rmtree(base,ignore_errors=True); d=base+"/"+hub.replace(":","_"); os.makedirs(d+"/threads")
json.dump(seed["shell"],open(d+"/shell.json","w")); json.dump(seed["thread"],open(d+"/threads/"+seed["thread"]["threadId"]+".json","w"))
PY
      export SIMCTL_CHILD_BACKPLANE_LINK="http://127.0.0.1:9/#token=stack-check"
    fi
    [ ! -e "$HUNG" ] || break
    P=$(sim launch "$U" $ID 2>&1); P=${P##*: }
    case $P in ''|*[!0-9]*) fail "$type, $what: did not launch: $P"; continue ;; esac
    # a thread is really open, from what was saved: else this says nothing about it (a busy Mac takes its time to get there)
    i=0; opened=
    while [ "$what" != fresh ] && [ -z "$opened" ] && [ $i -lt 45 ] && [ ! -e "$HUNG" ] && kill -0 "$P" 2>/dev/null; do
      sleep 1; i=$((i + 1))
      sim spawn "$U" log show --last 5m --style compact --predicate "processIdentifier == $P" > "$W/log" 2>/dev/null; grep -q "Backplane open cached=true" "$W/log" && opened=1
    done
    n=0; while [ $n -lt $((SECS * 4)) ] && kill -0 "$P" 2>/dev/null; do sleep 0.25; n=$((n + 1)); done
    kill -0 "$P" 2>/dev/null || { fail "$type, $what: the app died (see ~/Library/Logs/DiagnosticReports)"; continue; }
    if [ "$what" != fresh ] && [ -z "$opened" ]; then
      fail "$type, $what: the app did not open the saved thread (is stack/open-thread.json still what the app reads?)"; continue
    fi
    # "Stack  <range> [ 1024K  752K  752K  32K] … thread 0": its size, and what was ever touched of it (resident and swapped)
    line=; i=0
    while [ -z "$line" ] && [ $i -lt 6 ]; do # (a busy Mac has no "corpse slot" for it at times)
      [ $i = 0 ] || sleep 5; i=$((i + 1))
      line=$(lim 60 vmmap "$P" 2>/dev/null | grep -E '^Stack  .*thread 0$' | tr -d '[]K' | awk '{print $3, $4 + $6}')
    done
    size=${line% *}; used=${line#* }
    [ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && { f="$SHOTS/$(echo "$type-$what" | tr ' ' '-').png"; sim io "$U" screenshot "$f" || sim io "$U" screenshot --display=primary "$f"; } >/dev/null 2>&1
    if [ -z "$line" ]; then fail "$type, $what: vmmap shows no main stack"
    elif [ "$size" != 1024 ]; then fail "$type, $what: the main stack is ${size} KB, not a phone's 1024: is OTHER_LDFLAGS[sdk=iphonesimulator*] gone from project.pbxproj?"
    elif [ "$used" -gt "$LIMIT_KB" ]; then fail "$type, $what: $used KB of the main stack used, over $LIMIT_KB"
    else echo "ok   $type, $what: $used of 1024 KB of the main stack used"; fi
  done
  unset SIMCTL_CHILD_BACKPLANE_LINK
done
gone
# a hang is never a pass, wherever it came; what was found before it stays a failure
[ ! -e "$HUNG" ] || { sed "s/^/HUNG $type: /" "$HUNG"; [ $rc != 0 ] || rc=75; }
exit $rc
