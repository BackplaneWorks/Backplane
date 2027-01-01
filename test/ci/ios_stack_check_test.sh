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
# HANG="call:device type:times" hangs that call so many times; BROKEN=call fails it
cat > "$T/bin/xcrun" <<'X'
#!/bin/sh
[ "$1" = simctl ] || exit 0
shift; echo "$*" >> "$S/calls"; c=$1
case $c in create) type=$3 ;; *) type=$(cat "$S/type-$2" 2>/dev/null) ;; esac
if [ "$c" = "${HANG%%:*}" ]; then
  r=${HANG#*:}; if [ "${r%%:*}" = "$type" ] && [ "$(wc -l < "$S/hung")" -lt "${r#*:}" ]; then echo $$ >> "$S/hung"; exec sleep 300; fi
fi
[ "$c" != "${BROKEN:-}" ] || exit 1
case $c in
  create) u=U$$; echo "$type" > "$S/type-$u"; mkdir -p "$S/data-$u"; echo "$u" ;;
  get_app_container) echo "$S/data-$2" ;;
  launch) sleep 30 >/dev/null 2>&1 & echo "$!" >> "$S/apps"; echo "$3: $!" ;;
  spawn) echo "Backplane open cached=true" ;;
esac
exit 0
X
cat > "$T/bin/vmmap" <<'X'
#!/bin/sh
echo "Stack  1-2 [ 1024K  ${USED:-500}K  ${USED:-500}K  0K] rw thread 0"
X
chmod +x "$T"/bin/*
# check NAME EXIT TEXT-THAT-MUST-BE-THERE CREATES [VAR=value]... -- type...
check() {
  name=$1 want=$2 text=$3 creates=$4; shift 4; vars=(); while [ "$1" != -- ]; do vars+=("$1"); shift; done; shift
  export S="$T/$name"; mkdir -p "$S"; : > "$S/calls"; : > "$S/hung"; : > "$S/apps"
  env PATH="$T/bin:$PATH" SIM_LIMIT=2 BOOT_LIMIT=2 SECS=0 "${vars[@]}" sh scripts/mobile/ios-stack-check.sh "$T/App.app" "$@" > "$S/out" 2>&1; got=$?
  made=$(grep -c '^create' "$S/calls"); gone=$(grep '^delete' "$S/calls" | sort -u | wc -l)
  why=
  [ "$got" = "$want" ] || why="ended with $got, not $want"
  grep -q -- "$text" "$S/out" || why="$why; no '$text'"
  [ "$made" = "$creates" ] || why="$why; $made simulators made, not $creates"
  [ "$gone" -ge "$made" ] || [ "${vars[0]}" = HANG=create:Phone:1 ] || why="$why; $gone of $made simulators deleted"
  while read -r p; do ! kill -0 "$p" 2>/dev/null || why="$why; a hung call still runs"; done < "$S/hung"
  while read -r p; do kill "$p" 2>/dev/null; done < "$S/apps"
  if [ -z "$why" ]; then echo "ok   $name"; else echo "FAIL $name: $why"; sed 's/^/     /' "$S/out"; touch "$T/bad"; fi
}
check plain 0 "ok   Duo, again" 2 X=1 -- Phone Duo &
check launch-hangs-once 0 "again: Duo, alone" 3 HANG=launch:Duo:1 -- Phone Duo &
check launch-hangs-twice 1 "FAIL Duo: the simulator hung twice" 3 HANG=launch:Duo:2 -- Phone Duo &
check one-type-hangs-twice 1 "FAIL Phone: the simulator hung twice" 2 HANG=launch:Phone:9 -- Phone &
check boot-hangs-once 0 "HUNG Phone: simctl bootstatus" 2 HANG=bootstatus:Phone:1 -- Phone &
check create-hangs-once 0 "HUNG Phone: simctl create" 2 HANG=create:Phone:1 -- Phone &
check log-hangs-once 0 "HUNG Phone: simctl spawn" 2 HANG=spawn:Phone:1 -- Phone &
check delete-hangs-twice 1 "hung twice" 2 HANG=shutdown:Phone:9 -- Phone &
check too-deep-is-not-tried-again 1 "over 640" 1 USED=900 -- Phone &
check too-deep-then-a-hang 1 "over 640" 1 USED=900 HANG=terminate:Phone:1 -- Phone &
check does-not-install 1 "does not install" 1 BROKEN=install -- Phone &
wait
[ ! -e "$T/bad" ]
