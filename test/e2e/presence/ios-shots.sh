#!/bin/bash
# The iOS app drawing a bot's presence, as pictures from the real app on the iOS Simulator: for each state the two-hub rig holds
# (states.py `hold STATE`), the app paired with hub A through its debug hook BACKPLANE_LINK, in English and Japanese, on the main list
# (the row `data.home.away`) and on Settings > Machines & devices (where the bot lives, and its line).
#
#   ios-shots.sh HUB_BIN OUT [states...]   -> OUT/ios-<state>-<lang>-<screen>.png   lang: en ja   screen: home settings
#                                             OUT/ios-<state>.presence.json, .fleet.json (what hub A says its clients draw)
#
# Two more "states" are a press, not a picture of a held state: `movehere-<lang>` holds awake2 (Bub lives on hub-b, the phone is on hub-a),
# a UI test (ios-uitest/, XCUITest) presses "Move Bub to this computer" for real, and hub A is asked where Bub lives before and after:
#   -> OUT/ios-movehere-<lang>-{1-before,2-pressed,2-after}.png, -ui.txt (the labels the app drew), ios-movehere-<lang>.hub.json (hub A's say).
#
# `behind` (hub-b on an older version) is the fleet bar's state: the main list draws the bar only while the line is not calm (there: "Updating:
# 1 of 2 machines on … · hub-b is next"); every machine on one version (awake2) is said in Settings alone (`settings.home.fleet`).
#
# `dismiss-<lang>` holds failed (the move hub-b refused): the same UI test presses the line's × on the main list, and hub A's say is kept
# before and after: -> OUT/ios-failed-<lang>-{dismiss-before,dismissed}.png, ios-dismiss-<lang>-ui.txt, ios-dismiss-<lang>.hub.json.
#
# `allow-<lang>` and `skip-<lang>` hold prompt (Bub lives on hub-a, hub-b was just paired: the second-machine prompt is offered): the UI test
# presses Allow or Not now on the main list's Needs-you item, and hub A's prompt (its hello and `prompt.second_machine.get`) and what its log
# holds as decided are kept before and after: -> OUT/ios-prompt-<lang>-{allow,skip}-{1-before,2-after}.png, -ui.txt, ios-{allow,skip}-<lang>.hub.json.
#
# `machines-<state>-<lang>` holds <state> and pictures Settings > Machines & devices, nothing pressed: its top, the one button that moves the
# bot's home back (awake2) and the Cloud VM's price card under "New always-on Cloud VM": -> OUT/ios-machines-<state>-<lang>-{1-top,2-move,
# 3-cost}.png, -ui.txt, and ios-machines-<state>.page.json (`machines.page` as the phone is sent it, the rows with a `costCard` as the frame's text).
#
# `tools-<lang>` holds prompt, answers the prompt with Allow through hub A's socket (ios-hub-says.py answer: the call the phone's Allow sends),
# and the UI test presses the row Settings > Machines then has under hub-b, "Bub can run builds and tools on hub-b", both ways: Stop allowing,
# then Allow: -> OUT/ios-tools-<lang>-{0-setup,1-allowed,2-stopped,3-allowed-again}.png, -ui.txt, and ios-tools-<lang>.hub.json: the row as
# `machines.page` sends it and the prompt (hello and get) before, after, and `during`: each change hub A showed while the test pressed.
#
# The hubs run here on 127.0.0.1 with temp homes and stand-in agents; an ssh reverse tunnel gives the Mac mini's loopback hub A's port, so
# the simulator reaches it as 127.0.0.1 too. The app is built on the Mac from this checkout (mobile/ios, the data/1 app, Debug); the Mac
# side is ios-mac.sh, each call under the Mac's lockf. Start it with work_run {lock: "mac-heavy"}. Stops what it started, by pid.
# env: PRESENCE_PORT_A (3961), PRESENCE_PORT_B (3962), SKIP_BUILD=1 (the app is already built in ~/$MAC_DIR), MAC_DIR (bp-presence-ios),
#      SIM (bp-presence), WAIT (seconds from launch to the picture, 10).
set -u
HUB=$(realpath "${1:?hub binary}"); OUT=$(mkdir -p "${2:?out dir}" && cd "$2" && pwd); shift 2
STATES=${*:-awake1 awake2 awake3 cloud moving failed behind asleep unreachable movehere-en movehere-ja dismiss-en dismiss-ja}
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../../.." && pwd)
M=${MAC_SSH:-$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")/build/gpui/mac-ssh}
MAC_DIR=${MAC_DIR:-bp-presence-ios}; SIM=${SIM:-bp-presence}; PA=${PRESENCE_PORT_A:-3961}; PB=${PRESENCE_PORT_B:-3962}
. "$ROOT/scripts/lib-bptmp.sh"
mac() { "$M" hs-mac-mini "SIM=$SIM WAIT=${WAIT:-10} lockf -k /tmp/bp-mac-heavy.lockf sh \$HOME/$MAC_DIR/ios-mac.sh $*"; }
TUN=; RIG=; W=
stop_rig() {
  [ -n "$RIG" ] || return 0
  exec 9>&-                       # the rig stops its hubs when its stdin closes
  for _ in $(seq 60); do kill -0 "$RIG" 2>/dev/null || break; sleep 1; done
  kill "$RIG" 2>/dev/null; RIG=
  [ -n "$W" ] && { cp "$W/A.log" "$OUT/ios-$state.hub-a.log" 2>/dev/null; rm -rf "$W"; }; W=
}
cleanup() { stop_rig; [ -n "$TUN" ] && kill "$TUN" 2>/dev/null; mac down 2>/dev/null | tail -1; }
trap cleanup EXIT; trap "exit 143" INT TERM HUP

"$M" hs-mac-mini "mkdir -p $MAC_DIR/mobile" || exit 1
RSYNC_RSH=$M rsync -a --delete --exclude build --exclude Backplane/SolidCraftWeb.bundle "$ROOT/mobile/ios/" hs-mac-mini:$MAC_DIR/mobile/ios/ || exit 1
RSYNC_RSH=$M rsync -a "$HERE/ios-mac.sh" hs-mac-mini:$MAC_DIR/ios-mac.sh || exit 1
RSYNC_RSH=$M rsync -a --delete --exclude build --exclude xcuserdata "$HERE/ios-uitest/" hs-mac-mini:$MAC_DIR/ios-uitest/ || exit 1
if [ "${SKIP_BUILD:-0}" != 1 ]; then
  S=$(date +%s); mac build || { echo "the app did not build"; RSYNC_RSH=$M rsync -a hs-mac-mini:$MAC_DIR/out/app-build.log "$OUT/" 2>/dev/null; exit 2; }
  echo "app built in $(( $(date +%s) - S )) s"
fi
mac up || { echo "the simulator did not start"; exit 3; }
"$M" -N -o ExitOnForwardFailure=yes -R 127.0.0.1:$PA:127.0.0.1:$PA hs-mac-mini & TUN=$!
sleep 3; kill -0 "$TUN" 2>/dev/null || { echo "the tunnel did not start"; exit 1; }

failed=
for state in $STATES; do
  rig=$state; press=
  verb=movehere; extra=; key=presence
  case $state in
    movehere-*) rig=awake2; press=${state#movehere-} ;;
    dismiss-*) rig=failed; press=${state#dismiss-}; verb=dismiss ;;
    allow-*) rig=prompt; press=${state#allow-}; verb=prompt; extra=allow; key=prompt ;;
    skip-*) rig=prompt; press=${state#skip-}; verb=prompt; extra=skip; key=prompt ;;
    tools-*) rig=prompt; press=${state#tools-}; verb=tools; key=tools ;;
    machines-*-*) rig=${state#machines-}; rig=${rig%-*}; press=${state##*-}; verb=machines; extra=$rig; key=machines ;;
  esac
  W=$(mktemp -d "$BP_TMP/bp-presence-ios.XXXXXX"); cp "$HUB" "$W/hub"; mkfifo "$W/in"
  env -u DISPLAY -u WAYLAND_DISPLAY -u BACKPLANE_AGENT_OWNER PRESENCE_PORT_A=$PA PRESENCE_PORT_B=$PB \
    python3 -I "$HERE/states.py" "$W/hub" "$W" hold "$rig" < "$W/in" > "$W/rig.out" 2>&1 & RIG=$!
  exec 9> "$W/in"
  held=
  for _ in $(seq 240); do
    grep -q '^{' "$W/rig.out" 2>/dev/null && { held=1; break; }
    kill -0 "$RIG" 2>/dev/null || break; sleep 1
  done
  grep '^fail' "$W/rig.out" | cut -c1-300
  if [ -z "$held" ]; then
    echo "NOT CAPTURED $state: the rig did not reach it"; tail -3 "$W/rig.out" | cut -c1-300; cp "$W/rig.out" "$OUT/ios-$state.rig.txt"; failed="$failed $state"; stop_rig; continue
  fi
  # what hub A says its clients draw, beside the pictures (the token is not kept)
  grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; j=json.loads(sys.stdin.readline()); print(json.dumps(j.get("presence"), ensure_ascii=False, indent=1))' > "$OUT/ios-$state.presence.json"
  # and its fleet bar, asked now (null for one machine or while a version is unknown)
  grep '^{' "$W/rig.out" | python3 -I "$HERE/ios-hub-says.py" fleet > "$OUT/ios-$state.fleet.json"
  if [ -n "$press" ]; then
    says() { grep '^{' "$W/rig.out" | python3 -I "$HERE/ios-hub-says.py" $key; }
    if [ "$verb" = machines ]; then
      # nothing is pressed: the page as the phone is sent it, beside the pictures
      says > "$OUT/ios-machines-$rig.page.json"
      grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; print(json.loads(sys.stdin.readline())["token"])' | mac machines "$press" "$PA" "$rig" || { echo "NOT CAPTURED $state: the Mac side failed ($?)"; failed="$failed $state"; }
      python3 -I -c 'import json,sys; j=json.load(open(sys.argv[1])); rows=j.get("rows") or []; print("hub A machines.page:", len(rows), "rows; machine-home presses:", sum(1 for r in rows for b in r.get("buttons", []) if b.get("action") == "machine-home"), "; rows with a costCard:", [r.get("label") for r in rows if r.get("costCard")])' "$OUT/ios-machines-$rig.page.json"
      stop_rig; continue
    fi
    H=$OUT/ios-$state.hub.json
    if [ "$verb" = tools ]; then
      # the prompt is answered Allow, as the phone's own Allow does: from here Machines carries the row, and the prompt is over
      { echo '{"answer": '; grep '^{' "$W/rig.out" | python3 -I "$HERE/ios-hub-says.py" answer; echo ', "before": '; says; echo ', "during": '; } > "$H"
      grep '^{' "$W/rig.out" | python3 -I "$HERE/ios-hub-says.py" tools-watch "$W/watch.stop" > "$W/watch.json" & WATCH=$!
      grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; print(json.loads(sys.stdin.readline())["token"])' | mac tools "$press" "$PA" || { echo "NOT CAPTURED $state: the press failed ($?)"; failed="$failed $state"; }
      : > "$W/watch.stop"; wait "$WATCH"
      { cat "$W/watch.json"; echo ', "after": '; says; echo '}'; } >> "$H"
      python3 -I -c 'import json,sys; j=json.load(open(sys.argv[1])); says=lambda p: ((p.get("row") or {}).get("label"), [(b.get("label"), b.get("action")) for b in (p.get("row") or {}).get("buttons", [])], "sub", (p.get("row") or {}).get("sub"), "under", p.get("under"), "hello prompt", json.dumps(p.get("hello")), "get", json.dumps(p.get("get")), "decided", json.dumps(p.get("decisions")))
print("hub A says, before:", *says(j["before"]))
for p in j["during"]: print("  at", p.get("at"), "s:", *says(p))
print("hub A says, after:", *says(j["after"]))' "$H"
      stop_rig; continue
    fi
    { echo '{"before": '; says; echo ', "after": '; } > "$H"
    grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; print(json.loads(sys.stdin.readline())["token"])' | mac $verb "$press" "$PA" $extra || { echo "NOT CAPTURED $state: the press failed ($?)"; failed="$failed $state"; }
    { says; echo '}'; } >> "$H"
    if [ "$key" = prompt ]; then
      python3 -I -c 'import json,sys; j=json.load(open(sys.argv[1])); says=lambda p: ("hello", (p.get("hello") or {}).get("label_key"), "get", (p.get("get") or {}).get("label_key"), "decided", json.dumps(p.get("decisions"))); print("hub A says, before:", *says(j["before"]), "| after:", *says(j["after"]))' "$H"
      stop_rig; continue
    fi
    python3 -I -c 'import json,sys; j=json.load(open(sys.argv[1])); says=lambda p: (json.dumps(p.get("home")), p.get("state"), p.get("label_key"), [a["id"] for a in p.get("allowed_actions", [])]); print("hub A says, before:", *says(j["before"]), "| after:", *says(j["after"]))' "$H"
    stop_rig; continue
  fi
  grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; print(json.loads(sys.stdin.readline())["token"])' | mac shoot "$state" "$PA" || { echo "NOT CAPTURED $state: the Mac side failed ($?)"; failed="$failed $state"; }
  stop_rig
done
RSYNC_RSH=$M rsync -a --include 'ios-*.png' --include 'ios-*-ui.txt' --exclude '*' hs-mac-mini:$MAC_DIR/out/ "$OUT/"
n=$(ls "$OUT"/ios-*.png 2>/dev/null | wc -l)
echo "$n pictures in $OUT${failed:+; not captured:$failed}"
[ -z "$failed" ]
