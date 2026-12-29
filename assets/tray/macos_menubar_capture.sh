#!/bin/sh
# Capture real macOS menu bar icon (Dark & Light appearance) + open NSMenu on the macOS build host.
# Must be run under the mac-heavy lock (via lockf -k /tmp/bp-mac-heavy.lockf on the macOS host).
# Usage: assets/tray/macos_menubar_capture.sh <out_dir_local>
set -eu
OUT_LOCAL=${1:?usage: macos_menubar_capture.sh <out_dir_local>}
. "$(cd "$(dirname "$0")/../.." && pwd)/scripts/lib-fleet.sh"
HOST=$(bp_mac_host)
SSH="ssh -o BatchMode=yes"
mkdir -p "$OUT_LOCAL"

$SSH "$HOST" 'lockf -k /tmp/bp-mac-heavy.lockf sh -s' <<'REMOTE'
set -eu
HUB="$HOME/bp-e2e/dist/backplane-hub"
[ -x "$HUB" ] || { echo "missing $HUB: build with scripts/mac-hub-build.sh hub first" >&2; exit 2; }
TMP=$(mktemp -d "$HOME/bp-e2e/tray-shot.XXXXXX")
ORIG_DARK=$(osascript -e 'tell application "System Events" to tell appearance preferences to get dark mode' 2>/dev/null || echo "true")
PID=""
cleanup() {
  [ -n "$PID" ] && kill "$PID" 2>/dev/null || true
  [ -n "$PID" ] && wait "$PID" 2>/dev/null || true
  osascript -e "tell application \"System Events\" to tell appearance preferences to set dark mode to $ORIG_DARK" >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

# Seed realistic messy data: 7 needs-you threads (long 120-char title + markdown/URL title + 5 more so "2 more..." renders)
cat > "$TMP/events.jsonl" <<'EOF'
{"$":"ProjectAdded","id":"p1","name":"Backplane","path":"/tmp/bp","at":1700000000}
{"$":"ThreadCreated","id":"t1","project":"p1","title":"**Deploy** https://example.com/pr/1234 — review `tray_icon` pixel alignment","at":1700000001}
{"$":"ThreadCreated","id":"t2","project":"p1","title":"This is a deliberately very long thread title exceeding one hundred and twenty characters to verify clean truncation without widening the native menu bar popover","at":1700000002}
{"$":"ThreadCreated","id":"t3","project":"p1","title":"Approve KiCad DRC export for Rev B","at":1700000003}
{"$":"ThreadCreated","id":"t4","project":"p1","title":"Verify STEP enclosure clearance on USB-C","at":1700000004}
{"$":"ThreadCreated","id":"t5","project":"p1","title":"Confirm BOM stock for STM32H743VIT6","at":1700000005}
{"$":"ThreadCreated","id":"t6","project":"p1","title":"Review thermal relief pads on power plane","at":1700000006}
{"$":"ThreadCreated","id":"t7","project":"p1","title":"Check silkscreen polarity marks on D1..D4","at":1700000007}
{"$":"AskOpened","id":"a1","thread":"t1","tool":"ask_user","question":"Ship icon?","at":1700000010}
{"$":"AskOpened","id":"a2","thread":"t2","tool":"ask_user","question":"Approve build?","at":1700000011}
{"$":"AskOpened","id":"a3","thread":"t3","tool":"permission_prompt","question":"Run DRC?","at":1700000012}
{"$":"AskOpened","id":"a4","thread":"t4","tool":"ask_user","question":"Confirm clearance?","at":1700000013}
{"$":"AskOpened","id":"a5","thread":"t5","tool":"permission_prompt","question":"Order BOM?","at":1700000014}
{"$":"AskOpened","id":"a6","thread":"t6","tool":"ask_user","question":"Approve pads?","at":1700000015}
{"$":"AskOpened","id":"a7","thread":"t7","tool":"ask_user","question":"Approve silkscreen?","at":1700000016}
EOF

# Start real backplane-hub in foreground (macOS NSStatusItem runs on main thread)
"$HUB" --home "$TMP" --port 3893 --no-tailscale --foreground > "$TMP/hub.log" 2>&1 &
PID=$!
sleep 3

mkdir -p "$HOME/bp-e2e/tray-shots"

# 1. Dark menu bar capture (top-right strip)
osascript -e 'tell application "System Events" to tell appearance preferences to set dark mode to true' >/dev/null 2>&1 || true
sleep 1
screencapture -x -R 900,0,600,48 "$HOME/bp-e2e/tray-shots/macos-menubar-dark.png"

# 2. Light menu bar capture (top-right strip)
osascript -e 'tell application "System Events" to tell appearance preferences to set dark mode to false' >/dev/null 2>&1 || true
sleep 1
screencapture -x -R 900,0,600,48 "$HOME/bp-e2e/tray-shots/macos-menubar-light.png"

# 3. Open the Backplane status item menu via System Events accessibility click and capture
osascript -e "tell application \"System Events\" to tell menu bar 1 of (first process whose unix id is $PID) to click menu bar item 1" >/dev/null 2>&1 || true
sleep 1
screencapture -x -R 800,0,640,420 "$HOME/bp-e2e/tray-shots/macos-menubar-menu.png"
ls -la "$HOME/bp-e2e/tray-shots/"
REMOTE

scp -o BatchMode=yes "$HOST:~/bp-e2e/tray-shots/macos-menubar-*.png" "$OUT_LOCAL/"
ls -la "$OUT_LOCAL"/macos-menubar-*.png
