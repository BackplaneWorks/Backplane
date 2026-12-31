#!/bin/sh
# Launches the built simulator app with a thread open from last time, on an iPhone's 1 MB main stack, and fails when it dies or comes near the end of it.
# An iPhone gives the main thread 1 MB and the simulator 8, so a screen too deep for a phone passed every test and crashed at launch on the phone
# (build 202612310920). Simulator builds are linked with the phone's size (OTHER_LDFLAGS in project.pbxproj); this also checks that they still are.
#   scripts/mobile/ios-stack-check.sh <Backplane.app> [device type]...     on a Mac; no hub needed (test/e2e/ios/stack/open-thread.json)
# A Debug build, or a Release one with BP_MEASURE: the pairing comes from BACKPLANE_LINK. It makes its own simulators and deletes them.
# env: LIMIT_KB (default 640), SECS it is watched once the thread is open (default 6), SHOTS (a folder for a picture of each)
set -u
[ "$(uname -s)" = Darwin ] || { echo "ios-stack-check.sh: must run on macOS" >&2; exit 2; }
APP=${1:?usage: ios-stack-check.sh <Backplane.app> [device type]...}; shift
[ -d "$APP" ] || { echo "no app at $APP" >&2; exit 2; }
xcrun -f simctl >/dev/null 2>&1 || export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer # (the command line tools alone have none)
SEED=$(cd "$(dirname "$0")/../.." && pwd)/test/e2e/ios/stack/open-thread.json; ID=dev.backplane.gpui; LIMIT_KB=${LIMIT_KB:-640}; SECS=${SECS:-6}
# by default the newest ordinary iPhone, and the foldable one where this Xcode has it
[ $# -gt 0 ] || { IFS='
'; set -- $(xcrun simctl list -j devicetypes runtimes | python3 -c '
import json,sys
j=json.load(sys.stdin); can={t["name"] for r in j["runtimes"] if r["isAvailable"] and r["platform"]=="iOS" for t in r["supportedDeviceTypes"]}
n=[t["name"] for t in j["devicetypes"] if t["name"] in can and t["name"].startswith("iPhone")]
one=[x for x in n if "Duo" not in x]; print("\n".join(one[:1]+[x for x in n if "Duo" in x][:1]))'); unset IFS; }
[ $# -gt 0 ] || { echo "no iPhone simulator can be made here" >&2; exit 2; }
rc=0
if [ $# -gt 1 ]; then # side by side, one of these for each
  L=$(mktemp -d); n=0; pids=
  trap 'kill $pids 2>/dev/null; wait; rm -rf "$L"; exit 130' INT TERM
  for type in "$@"; do n=$((n + 1)); sh "$0" "$APP" "$type" > "$L/$n" 2>&1 & pids="$pids $!"; done
  n=0; for p in $pids; do n=$((n + 1)); wait "$p" || rc=1; cat "$L/$n"; done; rm -rf "$L"; exit $rc
fi
U=; trap '[ -n "$U" ] && xcrun simctl delete "$U" >/dev/null 2>&1' EXIT; trap 'exit 130' INT TERM
fail() { echo "FAIL $*"; rc=1; }
for type in "$@"; do
  U=$(xcrun simctl create bp-stack-check "$type" 2>/dev/null) || { fail "$type: no simulator"; U=; continue; }
  xcrun simctl bootstatus "$U" -b >/dev/null 2>&1; xcrun simctl install "$U" "$APP" || { fail "$type: the app does not install"; xcrun simctl delete "$U"; U=; continue; }
  for what in fresh open again; do
    if [ "$what" != fresh ]; then # (each time: the app writes its own state over it)
      xcrun simctl terminate "$U" $ID >/dev/null 2>&1
      D=$(xcrun simctl get_app_container "$U" $ID data) && [ -d "$D" ] || { fail "$type, $what: the app has no data folder"; continue; }
      python3 - "$SEED" "$D" <<'PY' || { fail "$type, $what: the saved thread was not written"; continue; }
import json,os,shutil,sys
seed=json.load(open(sys.argv[1])); hub=seed["shell"]["hub"]; base=sys.argv[2]+"/Library/Application Support/snapshots-v2"
shutil.rmtree(base,ignore_errors=True); d=base+"/"+hub.replace(":","_"); os.makedirs(d+"/threads")
json.dump(seed["shell"],open(d+"/shell.json","w")); json.dump(seed["thread"],open(d+"/threads/"+seed["thread"]["threadId"]+".json","w"))
PY
      export SIMCTL_CHILD_BACKPLANE_LINK="http://127.0.0.1:9/#token=stack-check"
    fi
    P=$(xcrun simctl launch "$U" $ID 2>&1); P=${P##*: }
    case $P in ''|*[!0-9]*) fail "$type, $what: did not launch: $P"; continue ;; esac
    # a thread is really open, from what was saved: else this says nothing about it (a busy Mac takes its time to get there)
    i=0; opened=
    while [ "$what" != fresh ] && [ -z "$opened" ] && [ $i -lt 45 ] && kill -0 "$P" 2>/dev/null; do
      sleep 1; i=$((i + 1))
      xcrun simctl spawn "$U" log show --last 5m --style compact --predicate "processIdentifier == $P" 2>/dev/null | grep -q "Backplane open cached=true" && opened=1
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
      line=$(vmmap "$P" 2>/dev/null | grep -E '^Stack  .*thread 0$' | tr -d '[]K' | awk '{print $3, $4 + $6}')
    done
    size=${line% *}; used=${line#* }
    [ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && { f="$SHOTS/$(echo "$type-$what" | tr ' ' '-').png"; xcrun simctl io "$U" screenshot "$f" || xcrun simctl io "$U" screenshot --display=primary "$f"; } >/dev/null 2>&1
    if [ -z "$line" ]; then fail "$type, $what: vmmap shows no main stack"
    elif [ "$size" != 1024 ]; then fail "$type, $what: the main stack is ${size} KB, not a phone's 1024: is OTHER_LDFLAGS[sdk=iphonesimulator*] gone from project.pbxproj?"
    elif [ "$used" -gt "$LIMIT_KB" ]; then fail "$type, $what: $used KB of the main stack used, over $LIMIT_KB"
    else echo "ok   $type, $what: $used of 1024 KB of the main stack used"; fi
  done
  unset SIMCTL_CHILD_BACKPLANE_LINK
  xcrun simctl shutdown "$U" >/dev/null 2>&1; xcrun simctl delete "$U" >/dev/null 2>&1; U=
done
exit $rc
