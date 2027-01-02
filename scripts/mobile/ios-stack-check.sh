#!/bin/sh
# Launches the built simulator app with a thread open from last time, on an iPhone's 1 MB main stack, and fails when it dies or comes near the end of it.
# An iPhone gives the main thread 1 MB and the simulator 8, so a screen too deep for a phone passed every test and crashed at launch on the phone
# (build 202612310920). Simulator builds are linked with the phone's size (OTHER_LDFLAGS in project.pbxproj); this also checks that they still are.
#   scripts/mobile/ios-stack-check.sh <Backplane.app> [device type]...     on a Mac; no hub needed (test/e2e/ios/stack/open-thread.json)
# A Debug or Release Simulator build: the pairing comes from BACKPLANE_LINK. It makes its own simulators and deletes them.
# A simctl command that times out gets one fresh Simulator. Never retry an app failure.
# SIM_LIMIT and BOOT_LIMIT bound individual Simulator calls (seconds).
# A Debug build also says how far from its newest message the thread opened (EndGate.swift): the saved one is long, and was last left further up, as an
# older app kept it. END=1: a build that says nothing of it fails too.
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
# One Simulator at a time. A console is a live stream, bounded by the launch,
# heartbeat and whole-device deadlines, not by the limit on individual commands.
if [ -z "${STACK_ONE:-}" ]; then
  for type in "$@"; do
    STACK_ONE=1 sh "$0" "$APP" "$type"; rc=$?
    if [ "$rc" = 75 ]; then
      echo "again: $type, alone and on a new simulator"
      STACK_ONE=1 sh "$0" "$APP" "$type"; rc=$?
      [ "$rc" != 75 ] || echo "FAIL $type: the simulator hung twice"
    fi
    [ "$rc" = 0 ] || exit 1
  done
  exit 0
fi
SIM_LIMIT=${SIM_LIMIT:-180}; BOOT_LIMIT=${BOOT_LIMIT:-300}
W=$(mktemp -d) || exit 2; HUNG=$W/hung
# lim SECONDS COMMAND...: 124 when it had to be ended (macOS has no timeout command)
lim() {
  perl -e 'my $s = shift; my $p = fork; defined $p or exit 125; if (!$p) { exec @ARGV or exit 127 }
    $SIG{ALRM} = sub { kill 9, $p; waitpid $p, 0; exit 124 }; $SIG{INT} = $SIG{TERM} = sub { kill 9, $p; waitpid $p, 0; exit 130 };
    alarm $s; waitpid $p, 0; exit($? & 127 ? 128 + ($? & 127) : $? >> 8)' "$@"
}
# simctl with its limit; a call that hangs is written to $HUNG (this also runs in subshells)
sim() {
  case $1 in bootstatus) t=$BOOT_LIMIT ;; *) t=$SIM_LIMIT ;; esac
  lim "$t" xcrun simctl "$@"; r=$?
  [ $r != 124 ] || echo "simctl $1 gave no answer in $t s" >> "$HUNG"
  return $r
}
U=; CON=; OUT=$W/console
cleanup() {
  [ -z "$CON" ] || kill "$CON" 2>/dev/null
  [ -z "$U" ] || sim delete "$U" >/dev/null 2>&1
  rm -rf "$W"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
check_sim() {
  [ ! -s "$HUNG" ] || { sed "s/^/HUNG $type: /" "$HUNG"; exit 75; }
}
# Keep machine paths out of the public job log. Only this disposable app's
# console, stack and recent messages are relevant, never the Mac's system log.
excerpt() {
  LC_ALL=C sed -E 's@/(Users|Volumes|private|opt|var|home)/[^[:space:]]+@<path>@g; s@^@  @' | cut -c1-300
}
fail() {
  check_sim
  echo "FAIL $*"
  if [ -s "$OUT" ]; then tail -n 15 "$OUT" | excerpt; else echo "No app console output"; fi
  exit 1
}
# Best effort only. Never use sim() here: a failure to diagnose an app hang
# must not turn it into a retryable Simulator timeout.
diagnose_timeout() {
  echo "App sample for $type, $what (pid $P)"
  if lim 15 sample "$P" 2 10 -file "$W/sample" >/dev/null 2>&1 && [ -s "$W/sample" ]; then
    # Start with the main thread. Omit the process header and binary paths.
    awk '/^Call graph:/ {show=1} /^(Total number|Sort by|Binary Images:)/ {exit} show' "$W/sample" | head -n 120 | excerpt
  else
    echo "App sample unavailable"
  fi
  echo "Recent Simulator log for pid $P"
  lim 10 xcrun simctl spawn "$U" log show --last 3m --style compact --predicate "processIdentifier == $P" > "$W/messages" 2>/dev/null ||
    echo "Simulator log unavailable or incomplete"
  tail -n 30 "$W/messages" | excerpt
}
# A living process can be stuck. Require a new message from the main actor.
await_line() {
  i=0
  while [ "$i" -lt "$3" ]; do
    kill -0 "$P" 2>/dev/null && kill -0 "$CON" 2>/dev/null || fail "$type, $what: app or console died"
    [ "$(grep -Fc "$1" "$OUT")" -gt "$2" ] && return
    sleep 0.5; i=$((i + 1))
  done
  diagnose_timeout
  fail "$type, $what: timed out waiting for $1"
}
for type in "$@"; do
  echo "Booting $type"
  U=$(sim create bp-stack-check "$type" 2>/dev/null) || fail "$type: no simulator"
  sim bootstatus "$U" -b >/dev/null || fail "$type: boot failed"
  echo "Installing on $type"
  sim install "$U" "$APP" || fail "$type: the app does not install"
  for what in fresh open warm; do
    echo "Launching $type, $what"
    if [ "$what" = open ]; then
      sim terminate "$U" $ID >/dev/null 2>&1 || fail "$type: cannot terminate fresh app"
      D=$(sim get_app_container "$U" $ID data) && [ -d "$D" ] || fail "$type, $what: the app has no data folder"
      python3 - "$SEED" "$D" <<'PY' || fail "$type, $what: the saved thread was not written"
import json,os,shutil,sys
seed=json.load(open(sys.argv[1])); t=seed["thread"]; first=t["entries"][0]
t["entries"]=[{**first,"id":f"old{n}","kind":"assistant" if n%2 else "user","text":f"Earlier message {n}. "+"Routed the next net and checked its clearance. "*(n%5),"attachments":[],"h":f"old{n}"} for n in range(80)]+t["entries"]
hub=seed["shell"]["hub"]; base=sys.argv[2]+"/Library/Application Support/snapshots-v2"
shutil.rmtree(base,ignore_errors=True); d=base+"/"+hub.replace(":","_"); os.makedirs(d+"/threads")
json.dump(seed["shell"],open(d+"/shell.json","w")); json.dump(seed["thread"],open(d+"/threads/"+seed["thread"]["threadId"]+".json","w"))
PY
      export SIMCTL_CHILD_BACKPLANE_LINK="http://127.0.0.1:9/#token=stack-check" SIMCTL_CHILD_BP_END_LOG="$W/end"
    fi
    if [ "$what" = warm ]; then
      sim launch "$U" com.apple.Preferences >/dev/null || fail "$type: cannot background app"
      await_line "BP stack background" 0 40
      prev=$(grep -Fc "$marker" "$OUT")
      resumed=$(sim launch "$U" "$ID") || fail "$type: cannot resume"
      [ "${resumed##*: }" = "$P" ] || fail "$type: lost the warm process"
    else
      # its own output, not the system's log: on GitHub's Macs `log show` did not have the app's lines
      [ -z "$CON" ] || { kill $CON; wait $CON; } 2>/dev/null
      rm -f "$OUT"; xcrun simctl launch --console-pty "$U" $ID > "$OUT" 2>&1 < /dev/null & CON=$!
      P=; i=0; while [ -z "$P" ] && [ $i -lt 60 ] && kill -0 $CON 2>/dev/null; do
        sleep 1; i=$((i + 1)); P=$(sim spawn "$U" launchctl list 2>/dev/null | awk -v a="UIKitApplication:$ID[" 'index($3, a) == 1 && $1 != "-" { print $1; exit }')
        check_sim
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
    echo "Measuring $type, $what"
    line=; i=0
    while [ -z "$line" ] && [ $i -lt 6 ]; do # (a busy Mac has no "corpse slot" for it at times)
      [ $i = 0 ] || sleep 5; i=$((i + 1))
      line=$(lim 60 vmmap "$P" 2>/dev/null | grep -E '^Stack  .*thread 0$' | tr -d '[]' | awk '$3 ~ /^[0-9]+K$/ && $4 ~ /^[0-9]+K$/ && $6 ~ /^([0-9]+K|0)$/ {print $3+0, $4 + $6}')
    done
    size=${line% *}; used=${line#* }
    [ -n "${SHOTS:-}" ] && mkdir -p "$SHOTS" && { f="$SHOTS/$(echo "$type-$what" | tr ' ' '-').png"; sim io "$U" screenshot "$f" || sim io "$U" screenshot --display=primary "$f"; } >/dev/null 2>&1
    await_line "$marker" "$(grep -Fc "$marker" "$OUT")" 8
    if [ -z "$line" ] || ! [ "$used" -gt 0 ]; then fail "$type, $what: vmmap shows no main stack"
    elif [ "$size" != 1024 ]; then fail "$type, $what: the main stack is ${size} KB, not a phone's 1024: is OTHER_LDFLAGS[sdk=iphonesimulator*] gone from project.pbxproj?"
    elif [ "$used" -gt "$LIMIT_KB" ]; then fail "$type, $what: $used KB of the main stack used, over $LIMIT_KB"
    else echo "ok   $type, $what: $used of 1024 KB of the main stack used"; fi
    if [ "$what" != fresh ] && { [ -n "${END:-}" ] || [ -s "$W/end" ]; }; then python3 - "$W/end" <<'PY' || fail "$type, $what: the thread is not at its newest message"
import json,sys
at=[o for o in map(json.loads,open(sys.argv[1])) if "t" in o]
print("     from its newest message, pt:", " ".join(f"{o['t']}s={o['gap']:g}" for o in at)); sys.exit(not any(o["t"]>=3 for o in at) or any(abs(o["gap"])>8 for o in at))
PY
    fi
  done
  unset SIMCTL_CHILD_BACKPLANE_LINK SIMCTL_CHILD_BP_END_LOG
  sim shutdown "$U" >/dev/null 2>&1
  sim delete "$U" || fail "$type: cannot delete simulator"
  U=
  check_sim
done
exit 0
