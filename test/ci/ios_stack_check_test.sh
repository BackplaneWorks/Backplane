#!/usr/bin/env bash
# scripts/mobile/ios-stack-check.sh when a simulator stops answering: it is ended, tried once more on a new simulator, and never counted as a pass.
# Runs anywhere, with stand-ins for xcrun and vmmap. A few seconds.
set -u
cd "$(dirname "$0")/../.." || exit 2
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT; mkdir -p "$T/bin" "$T/App.app"
cat > "$T/bin/uname" <<'X'
#!/bin/sh
echo Darwin
X
# Accelerate the polling intervals without relaxing SECS in the gate.
printf '#!/bin/sh\nexec /bin/sleep 0.04\n' > "$T/bin/sleep"
# HANG="call:device type:times" hangs that call so many times; BROKEN=call fails it
cat > "$T/bin/xcrun" <<'X'
#!/bin/sh
[ "$1" = simctl ] || exit 0
shift; echo "$*" >> "$S/calls"; c=$1
case $c in create) type=$3 ;; *) type=$(cat "$S/type-$2" 2>/dev/null) ;; esac
if [ "$c" = "${HANG%%:*}" ]; then
  r=${HANG#*:}; if [ "${r%%:*}" = "$type" ] && [ "$(wc -l < "$S/hung")" -lt "${r#*:}" ]; then echo $$ >> "$S/hung"; exec /bin/sleep 300; fi
fi
[ "$c" != "${BROKEN:-}" ] || exit 1
case $c in
  create) u=U$$; echo "$type" > "$S/type-$u"; mkdir -p "$S/data-$u"; echo "$u" ;;
  get_app_container) echo "$S/data-$2" ;;
  launch)
    if [ "$2" = --console-pty ]; then
      echo $$ > "$S/pid-$3"
      if [ -n "${SIMCTL_CHILD_BACKPLANE_LINK:-}" ]; then
        [ "${MISSING:-}" = cached ] || echo "Backplane open cached=true"
        [ "${MISSING:-}" = rich ] || echo "BP stack rich thread"
        ready=paired
      else
        ready=fresh
      fi
      while :; do
        if [ -e "$S/background-$3" ]; then echo "BP stack background"
        elif [ "${MISSING:-}" != heartbeat ]; then echo "BP stack ready $ready"; fi
        /bin/sleep 0.02
      done
    elif [ "$3" = com.apple.Preferences ]; then
      touch "$S/background-$2"
    else
      rm -f "$S/background-$2"
      echo "$3: ${REPLACEMENT:-$(cat "$S/pid-$2")}"
    fi ;;
  spawn)
    pid=$(cat "$S/pid-$2")
    if [ "$3" = log ]; then
      case "$*" in *"processIdentifier == $pid") echo "app log for fixture"; echo "Backplane open cached=true";; *) exit 1;; esac
    else
      echo "$pid 0 UIKitApplication:dev.backplane.gpui[fixture]"
    fi ;;
esac
exit 0
X
cat > "$T/bin/sample" <<'X'
#!/bin/sh
[ "$1" = "$(cat "$S"/pid-*)" ] && [ "$4" = -file ] || exit 1
[ "${MISSING:-}" != heartbeat ] || exit 1
printf 'private header\nCall graph:\n  main-thread fixture /Users/example/private-source\nBinary Images:\nprivate images\n' > "$5"
X
cat > "$T/bin/vmmap" <<'X'
#!/bin/sh
echo "Stack  1-2 [ 1024K  ${USED:-500}K  ${USED:-500}K  0K] rw thread 0"
X
chmod +x "$T"/bin/*
# check NAME EXIT TEXT-THAT-MUST-BE-THERE CREATES [VAR=value]... -- type...
check() {
  name=$1 want=$2 text=$3 creates=$4; shift 4; vars=(); while [ "$1" != -- ]; do vars+=("$1"); shift; done; shift
  export S="$T/$name"; mkdir -p "$S"; : > "$S/calls"; : > "$S/hung"
  env PATH="$T/bin:$PATH" SIM_LIMIT=2 BOOT_LIMIT=2 SECS=6 "${vars[@]}" sh scripts/mobile/ios-stack-check.sh "$T/App.app" "$@" > "$S/out" 2>&1; got=$?
  made=$(grep -c '^create' "$S/calls"); gone=$(grep '^delete' "$S/calls" | sort -u | wc -l)
  why=
  [ "$got" = "$want" ] || why="ended with $got, not $want"
  grep -q -- "$text" "$S/out" || why="$why; no '$text'"
  if [ "$name" = missing-cached ]; then
    grep -q 'main-thread fixture' "$S/out" && grep -q 'app log for fixture' "$S/out" || why="$why; missing timeout diagnostics"
    ! grep -q 'private' "$S/out" || why="$why; private sample details"
  fi
  if [ "$name" = hung-app ]; then
    grep -q 'App sample unavailable' "$S/out" || why="$why; missing sample failure"
  fi
  [ "$made" = "$creates" ] || why="$why; $made simulators made, not $creates"
  [ "$gone" -ge "$made" ] || [ "${vars[0]}" = HANG=create:Phone:1 ] || why="$why; $gone of $made simulators deleted"
  while read -r p; do ! kill -0 "$p" 2>/dev/null || why="$why; a hung call still runs"; done < "$S/hung"
  if [ -z "$why" ]; then echo "ok   $name"; else echo "FAIL $name: $why"; sed 's/^/     /' "$S/out"; touch "$T/bad"; fi
}
check plain 0 "ok   Duo, warm" 2 X=1 -- Phone Duo &
check launch-hangs-once 0 "again: Duo, alone" 3 HANG=launch:Duo:1 -- Phone Duo &
check launch-hangs-twice 1 "FAIL Duo: the simulator hung twice" 3 HANG=launch:Duo:2 -- Phone Duo &
check one-type-hangs-twice 1 "FAIL Phone: the simulator hung twice" 2 HANG=launch:Phone:9 -- Phone &
check boot-hangs-once 0 "HUNG Phone: simctl bootstatus" 2 HANG=bootstatus:Phone:1 -- Phone &
check create-hangs-once 0 "HUNG Phone: simctl create" 2 HANG=create:Phone:1 -- Phone &
check pid-query-hangs-once 0 "HUNG Phone: simctl spawn" 2 HANG=spawn:Phone:1 -- Phone &
check delete-hangs-twice 1 "hung twice" 2 HANG=shutdown:Phone:9 -- Phone &
check too-deep-is-not-tried-again 1 "over 640" 1 USED=900 -- Phone &
check too-deep-then-a-hang 1 "over 640" 1 USED=900 HANG=terminate:Phone:1 -- Phone &
check missing-rich-thread 1 "timed out waiting for BP stack rich thread" 1 MISSING=rich -- Phone &
check missing-cached 1 "timed out waiting for Backplane open cached=true" 1 MISSING=cached -- Phone &
check hung-app 1 "timed out waiting for BP stack ready fresh" 1 MISSING=heartbeat -- Phone &
check lost-warm-process 1 "lost the warm process" 1 REPLACEMENT=0 -- Phone &
check does-not-install 1 "does not install" 1 BROKEN=install -- Phone &
wait
[ ! -e "$T/bad" ] || exit 1

# XCTest can lose the whole Simulator while setting up automation. Preserve the
# failing exit code even when the result bundle is absent or reports a pass.
cat > "$T/bin/xcodebuild" <<'X'
#!/bin/sh
echo test >> "$S/builds"
exit "$BUILD_RC"
X
cat > "$T/bin/xcrun" <<'X'
#!/bin/sh
case "$1 $2" in
  'simctl create') echo device ;;
  'simctl delete') echo deleted >> "$S/cleanup" ;;
  'xcresulttool get') echo "summary requested" >&2; echo "$SUMMARY"; exit "$SUMMARY_RC" ;;
esac
X
chmod +x "$T/bin/xcodebuild" "$T/bin/xcrun"
ui_failure() {
  export S="$T/$1"; mkdir "$S"
  env PATH="$T/bin:$PATH" BUILD_RC="$2" SUMMARY_RC="$3" SUMMARY="$4" sh scripts/mobile/ios-ui-check.sh "$S" > "$S/out" 2>&1
  got=$?
  if [ "$got" != "$5" ] || ! grep -q 'summary requested' "$S/out" ||
     [ "$(cat "$S/builds")" != test ] || [ "$(cat "$S/cleanup")" != deleted ]; then
    echo "FAIL $1: exit $got"; cat "$S/out"; exit 1
  fi
  echo "ok   $1"
}
ui_failure runner-exit 65 0 '{"passedTests":3,"skippedTests":0,"failedTests":0}' 65
ui_failure no-result 65 1 '' 65
ui_failure skipped-ui 0 0 '{"passedTests":2,"skippedTests":1,"failedTests":0}' 1
