#!/bin/sh
# Launches the built simulator app with a thread open from last time, on an iPhone's 1 MB main stack, and fails when it dies or comes near the end of it.
# An iPhone gives the main thread 1 MB and the simulator 8, so a screen too deep for a phone passed every test and crashed at launch on the phone
# (build 202612310920). Simulator builds are linked with the phone's size (OTHER_LDFLAGS in project.pbxproj); this also checks that they still are.
#   scripts/mobile/ios-stack-check.sh <Backplane.app> [device type]...     on a Mac; no hub needed (test/e2e/ios/stack/open-thread.json)
# A Debug or Release Simulator build: the pairing comes from BACKPLANE_LINK. It makes its own simulators and deletes them.
# env: LIMIT_KB (default 640), SECS it is watched once the thread is open (default 6), SHOTS (a folder for a picture of each)
set -u
[ "$(uname -s)" = Darwin ] || { echo "ios-stack-check.sh: must run on macOS" >&2; exit 2; }
APP=${1:?usage: ios-stack-check.sh <Backplane.app> [device type]...}; shift
[ -d "$APP" ] || { echo "no app at $APP" >&2; exit 2; }
xcrun -f simctl >/dev/null 2>&1 || export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer # (the command line tools alone have none)
SEED=$(cd "$(dirname "$0")/../.." && pwd)/test/e2e/ios/stack/open-thread.json; ID=dev.backplane.gpui; LIMIT_KB=${LIMIT_KB:-640}; SECS=${SECS:-6}
[ "$#" -gt 0 ] || set -- "iPhone 17 Pro" "iPhone Duo"
[ "$LIMIT_KB" -gt 0 ] && [ "$LIMIT_KB" -le 640 ] && [ "$SECS" -ge 6 ] || exit 2
export SIMCTL_CHILD_BP_STACK_CHECK=1
unset SIMCTL_CHILD_BACKPLANE_LINK
rc=0
if [ $# -gt 1 ]; then # side by side, one of these for each
  L=$(mktemp -d); n=0; pids=
  trap 'kill $pids 2>/dev/null; wait; rm -rf "$L"; exit 130' INT TERM
  for type in "$@"; do n=$((n + 1)); sh "$0" "$APP" "$type" > "$L/$n" 2>&1 & pids="$pids $!"; done
  n=0; for p in $pids; do n=$((n + 1)); wait "$p" || rc=1; cat "$L/$n"; done; rm -rf "$L"; exit $rc
fi
U=; CON=; OUT=$(mktemp); trap '[ -n "$CON" ] && kill $CON 2>/dev/null; [ -n "$U" ] && xcrun simctl delete "$U" >/dev/null 2>&1; rm -f "$OUT"' EXIT; trap 'exit 130' INT TERM
fail() { echo "FAIL $*"; tail -n 15 "$OUT" | cut -c1-200; exit 1; }
# A living process can be stuck. Require a new message from the main actor.
await_line() {
  i=0
  while [ "$i" -lt "$3" ]; do
    kill -0 "$P" 2>/dev/null && kill -0 "$CON" 2>/dev/null || fail "$type, $what: app or console died"
    [ "$(grep -Fc "$1" "$OUT")" -gt "$2" ] && return
    sleep 0.5; i=$((i + 1))
  done
  fail "$type, $what: timed out waiting for $1"
}
for type in "$@"; do
  U=$(xcrun simctl create bp-stack-check "$type" 2>/dev/null) || fail "$type: no simulator"
  xcrun simctl bootstatus "$U" -b >/dev/null || fail "$type: boot failed"
  xcrun simctl install "$U" "$APP" || fail "$type: the app does not install"
  for what in fresh open warm; do
    if [ "$what" = open ]; then
      xcrun simctl terminate "$U" $ID >/dev/null 2>&1
      D=$(xcrun simctl get_app_container "$U" $ID data) && [ -d "$D" ] || fail "$type, $what: the app has no data folder"
      python3 - "$SEED" "$D" <<'PY' || fail "$type, $what: the saved thread was not written"
import json,os,shutil,sys
seed=json.load(open(sys.argv[1])); hub=seed["shell"]["hub"]; base=sys.argv[2]+"/Library/Application Support/snapshots-v2"
shutil.rmtree(base,ignore_errors=True); d=base+"/"+hub.replace(":","_"); os.makedirs(d+"/threads")
json.dump(seed["shell"],open(d+"/shell.json","w")); json.dump(seed["thread"],open(d+"/threads/"+seed["thread"]["threadId"]+".json","w"))
PY
      export SIMCTL_CHILD_BACKPLANE_LINK="http://127.0.0.1:9/#token=stack-check"
    fi
    if [ "$what" = warm ]; then
      xcrun simctl launch "$U" com.apple.Preferences >/dev/null || fail "$type: cannot background app"
      await_line "BP stack background" 0 40
      prev=$(grep -Fc "$marker" "$OUT")
      resumed=$(xcrun simctl launch "$U" "$ID") || fail "$type: cannot resume"
      [ "${resumed##*: }" = "$P" ] || fail "$type: lost the warm process"
    else
      # its own output, not the system's log: on GitHub's Macs `log show` did not have the app's lines
      [ -z "$CON" ] || { kill $CON; wait $CON; } 2>/dev/null
      rm -f "$OUT"; OUT=$(mktemp); xcrun simctl launch --console-pty "$U" $ID > "$OUT" 2>&1 < /dev/null & CON=$!
      P=; i=0; while [ -z "$P" ] && [ $i -lt 60 ] && kill -0 $CON 2>/dev/null; do
        sleep 1; i=$((i + 1)); P=$(xcrun simctl spawn "$U" launchctl list 2>/dev/null | awk -v a="UIKitApplication:$ID[" 'index($3, a) == 1 && $1 != "-" { print $1; exit }')
      done
      [ -n "$P" ] || fail "$type, $what: it did not launch, or died at once"
      prev=0
      marker="BP stack ready fresh"
      if [ "$what" = open ]; then
        await_line "Backplane open cached=true" 0 180
        await_line "BP stack rich thread" 0 8
        marker="BP stack ready paired"
      fi
    fi
    await_line "$marker" "$prev" 90
    sleep "$SECS"
    await_line "$marker" "$(grep -Fc "$marker" "$OUT")" 8
    # "Stack  <range> [ 1024K  752K  752K  32K] … thread 0": its size, and what was ever touched of it (resident and swapped)
    line=; i=0
    while [ -z "$line" ] && [ $i -lt 6 ]; do # (a busy Mac has no "corpse slot" for it at times)
      [ $i = 0 ] || sleep 5; i=$((i + 1))
      line=$(vmmap "$P" 2>/dev/null | grep -E '^Stack  .*thread 0$' | tr -d '[]' | awk '$3 ~ /^[0-9]+K$/ && $4 ~ /^[0-9]+K$/ && $6 ~ /^([0-9]+K|0)$/ {print $3+0, $4 + $6}')
    done
    size=${line% *}; used=${line#* }
    [ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && { f="$SHOTS/$(echo "$type-$what" | tr ' ' '-').png"; xcrun simctl io "$U" screenshot "$f" || xcrun simctl io "$U" screenshot --display=primary "$f"; } >/dev/null 2>&1
    await_line "$marker" "$(grep -Fc "$marker" "$OUT")" 8
    if [ -z "$line" ] || ! [ "$used" -gt 0 ]; then fail "$type, $what: vmmap shows no main stack"
    elif [ "$size" != 1024 ]; then fail "$type, $what: the main stack is ${size} KB, not a phone's 1024: is OTHER_LDFLAGS[sdk=iphonesimulator*] gone from project.pbxproj?"
    elif [ "$used" -gt "$LIMIT_KB" ]; then fail "$type, $what: $used KB of the main stack used, over $LIMIT_KB"
    else echo "ok   $type, $what: $used of 1024 KB of the main stack used"; fi
  done
  unset SIMCTL_CHILD_BACKPLANE_LINK
  xcrun simctl shutdown "$U" >/dev/null 2>&1; xcrun simctl delete "$U" >/dev/null 2>&1; U=
done
exit $rc
