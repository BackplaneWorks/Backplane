#!/bin/bash
# The usage charts (Settings, Accounts) of the Android app on this desktop's headless emulator (scripts/android-emu.sh; set EMU_PORT and EMU_AVD to one of your own, started),
# against a hub on loopback with SIMULATED history (scripts/usage-history-shot.py --hub: made-up readings, stand-in agents). Pictures: dark, light, a finger held on the chart,
# a week, tokens, large text on a small screen.
#   scripts/mobile/usage-charts-android.sh HUB_BIN APK OUT_DIR      env: HUB_PORT (3877)
set -eu
cd "$(dirname "$0")/../.."; HUBBIN=$1; APK=$2; OUT=$3; PORT=${HUB_PORT:-3877}; . scripts/lib-bptmp.sh; P=dev.backplane.mobile.gpui
R=$(mktemp -d "$BP_TMP/usage-android.XXXX"); mkdir -p "$OUT"; H=; A() { scripts/android-emu.sh adb "$@"; }
# the emulator is left as it was found: not paired to this hub, its own text size, theme and screen
quiet() { "$@" >/dev/null 2>&1 || true; }
NIGHT=$(A shell cmd uimode night 2>/dev/null | tr -d '\r' | sed -n 's/^Night mode: //p'); FONT=$(A shell settings get system font_scale 2>/dev/null | tr -d '\r'); case "$FONT" in [0-9]*) ;; *) FONT=1.0;; esac
cleanup() { quiet A shell am start -W -a android.intent.action.VIEW -d "'bpgpui://unpair'" $P; quiet A shell settings put system font_scale "$FONT"; quiet A shell cmd uimode night "${NIGHT:-auto}"; quiet A shell wm density reset; quiet A shell wm size reset
  quiet A shell rm /sdcard/ui.xml; quiet A reverse --remove "tcp:$PORT"; [ -z "$H" ] || { kill "$H" 2>/dev/null || true; wait "$H" 2>/dev/null || true; }; rm -rf "$R"; }
trap cleanup EXIT; trap 'exit 143' INT TERM
python3 scripts/usage-history-shot.py --hub "$HUBBIN" "$PORT" "$R/hub" > "$R/hub.out" 2>&1 & H=$!
for _ in $(seq 1 120); do grep -q ready "$R/hub.out" && break; kill -0 "$H" 2>/dev/null || break; sleep 1; done
grep -q ready "$R/hub.out" || { cat "$R/hub.out"; exit 1; }
A install -r -g "$APK" >/dev/null; A reverse "tcp:$PORT" "tcp:$PORT" >/dev/null
link=$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote("http://127.0.0.1:%s/#token=%s" % (sys.argv[1], open(sys.argv[2]).read().strip()), safe=""))' "$PORT" "$R/hub/home/token")
view() { A shell am start -W -a android.intent.action.VIEW -d "'$1'" $P >/dev/null; }
shot() { A exec-out screencap -p > "$OUT/$1.png"; echo "shot $OUT/$1.png"; }
where() { python3 - "$1" <<'PY'   # the box of the node that says this ("5-hour: …" is the chart, whose description starts with its group's name)
import html, re, subprocess, sys
adb = ["scripts/android-emu.sh", "adb"]
subprocess.run(adb + ["shell", "uiautomator", "dump", "/sdcard/ui.xml"], capture_output=True)
x = subprocess.run(adb + ["shell", "cat", "/sdcard/ui.xml"], capture_output=True, text=True).stdout
want = sys.argv[1]
for n in re.findall(r"<node [^>]*>", x):
    said = [html.unescape(m) for m in re.findall(r' (?:text|content-desc)="([^"]*)"', n)]
    if any(w == want or (want == "chart" and re.match(r"(5-hour|Weekly|Tokens): ", w)) for w in said): print(*re.search(r'bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', n).groups()); break
PY
}
tap() { local l t r b; read -r l t r b <<< "$(where "$1")"; [ -n "${l:-}" ] || { echo "no \"$1\" on the screen"; shot "missing"; exit 1; }; A shell input tap $(((l + r) / 2)) $(((t + b) / 2)); sleep "${2:-1}"; }
hold() { # how far across the chart, then the picture's name: a finger drawn along it and held
  local l t r b; read -r l t r b <<< "$(where chart)"; [ -n "${l:-}" ] || { echo "no chart on the screen"; shot missing; exit 1; }; local y=$(((t + b) / 2)) x=$((l + (r - l) * $1 / 100))
  A shell "input motionevent DOWN $((x - 160)) $y; for i in 1 2 3 4 5 6 7 8; do input motionevent MOVE \$(($((x - 160)) + i * 20)) $y; done"; sleep 0.6; shot "$2"; A shell input motionevent UP $x $y; }
A shell cmd uimode night yes >/dev/null
view "bpgpui://unpair"; sleep 1; view "bpgpui://pair?url=$link"; sleep 3
tap Pair 3
sleep 3; view "bpgpui://settings/accounts"; sleep 5; shot dark-24h; hold 60 dark-read; hold 93 dark-ahead
tap Weekly; tap 7d 2; hold 55 dark-week-7d; tap Tokens; hold 50 dark-tokens-7d
A shell cmd uimode night no >/dev/null; sleep 2; tap 5-hour; tap 24h 2; shot light-24h; hold 60 light-read
A shell input swipe 500 1800 500 500 300; sleep 1; shot light-cards
A shell settings put system font_scale 1.6; A shell wm size 720x1280; A shell wm density 320; sleep 3; view "bpgpui://unpair"; sleep 1; view "bpgpui://pair?url=$link"; sleep 3; tap Pair 5; view "bpgpui://settings/accounts"; sleep 4; shot light-small-160; A shell input swipe 360 1000 360 300 300; sleep 1; shot light-small-160-rows; A shell input swipe 360 1000 360 200 300; sleep 1; shot light-small-160-cards
