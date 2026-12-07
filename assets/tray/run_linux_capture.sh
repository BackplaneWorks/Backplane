#!/bin/sh
# Run a real Linux Xvfb + D-Bus SNI + GTK3 panel/menu live capture against a built backplane-hub binary.
# Seeds >= 7 messy needs-you threads (incl. a 120-char title and a markdown+URL title) and captures
# BOTH Dark and Light desktop bars with the live D-Bus menu popped open.
# Usage: assets/tray/run_linux_capture.sh <hub_bin> <out_dir>
set -eu
HUB_BIN=${1:?usage: run_linux_capture.sh <hub_bin> <out_dir>}
OUT_DIR=${2:?usage: run_linux_capture.sh <hub_bin> <out_dir>}
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
XVFB=${XVFB:-$HOME/.local/xvfb-root/usr/bin/Xvfb}
[ -x "$HUB_BIN" ] || { echo "missing hub binary: $HUB_BIN" >&2; exit 2; }
[ -x "$XVFB" ] || { echo "missing Xvfb: $XVFB" >&2; exit 2; }
mkdir -p "$OUT_DIR"

run_theme() {
  THEME=$1
  DISP=$2
  PORT=$3
  TMP=$(mktemp -d "$OUT_DIR/run-$THEME.XXXXXX")
  XV_PID=""
  HUB_PID=""
  HOST_PID=""
  cleanup_one() {
    for p in $HUB_PID $HOST_PID $XV_PID; do
      [ -n "$p" ] && kill "$p" 2>/dev/null || true
    done
    sleep 0.3
    rm -rf "$TMP"
  }
  trap cleanup_one EXIT

  cat > "$TMP/events.jsonl" <<'EOF'
{"$":"ProjectCreated","id":"p1","name":"Backplane","path":"/tmp/bp","at":1700000000}
{"$":"ThreadCreated","id":"t1","project":"p1","title":"**Deploy** https://example.com/pr/1234 — review `tray_icon` pixel alignment","at":1700000020}
{"$":"ThreadCreated","id":"t2","project":"p1","title":"This is a deliberately very long thread title exceeding one hundred and twenty characters to verify clean truncation without widening the native menu bar popover","at":1700000019}
{"$":"ThreadCreated","id":"t3","project":"p1","title":"KiCad DRC export for Rev B","at":1700000003}
{"$":"ThreadCreated","id":"t4","project":"p1","title":"Verify STEP enclosure clearance on USB-C","at":1700000004}
{"$":"ThreadCreated","id":"t5","project":"p1","title":"Confirm BOM stock for STM32H743VIT6","at":1700000005}
{"$":"ThreadCreated","id":"t6","project":"p1","title":"Review thermal relief pads on power plane","at":1700000006}
{"$":"ThreadCreated","id":"t7","project":"p1","title":"Check silkscreen polarity marks on D1..D4","at":1700000007}
{"$":"ThreadCreated","id":"t8","project":"p1","title":"Build STM32H7 firmware image","at":1700000008}
{"$":"TurnChanged","thread":"t8","state":"running","at":1700000009}
{"$":"PendingChanged","thread":"t1","count":1,"at":1700000010}
{"$":"PendingChanged","thread":"t2","count":1,"at":1700000011}
{"$":"PendingChanged","thread":"t3","count":1,"at":1700000012}
{"$":"PendingChanged","thread":"t4","count":1,"at":1700000013}
{"$":"PendingChanged","thread":"t5","count":1,"at":1700000014}
{"$":"PendingChanged","thread":"t6","count":1,"at":1700000015}
{"$":"PendingChanged","thread":"t7","count":1,"at":1700000016}
EOF

  LD_LIBRARY_PATH="$HOME/.local/xvfb-root/usr/lib/x86_64-linux-gnu:${LD_LIBRARY_PATH:-}" \
    "$XVFB" "$DISP" -screen 0 720x500x24 -nolisten tcp -xkbdir /usr/share/X11/xkb > "$TMP/xvfb.log" 2>&1 &
  XV_PID=$!
  sleep 1

  OUT_PNG="$OUT_DIR/linux-sni-$THEME.png"
  DISPLAY="$DISP" BACKPLANE_TRAY_THEME="$THEME" dbus-run-session -- sh -c '
    python3 "'"$SCRIPT_DIR"'/linux_sni_capture.py" --theme "'"$THEME"'" --out "'"$OUT_PNG"'" --ready-file "'"$TMP"'/watcher.ready" --timeout 18 > "'"$TMP"'/host.log" 2>&1 &
    HP=$!
    i=0
    while [ ! -f "'"$TMP"'/watcher.ready" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
    "'"$HUB_BIN"'" --home "'"$TMP"'" --port "'"$PORT"'" --no-tailscale --foreground > "'"$TMP"'/hub.log" 2>&1 &
    BP=$!
    wait $HP
    RC=$?
    kill -TERM $BP 2>/dev/null || true
    wait $BP 2>/dev/null || true
    exit $RC
  '
  cleanup_one
  trap - EXIT
}

run_theme dark :81 13931
run_theme light :82 13932
ls -la "$OUT_DIR"/linux-sni-*.png
