#!/bin/sh
# Issue #3948 on the Android app: the first sub-sheet opened after a cold app start must draw. On the local headless emulator, against a hub of our
# own (scripts/mobile/data-hub.sh) whose schematic has two sub-sheets. The app's debug log (tag bpview) names the plot on show.
# usage: scripts/mobile/android-subsheet.sh [APK]   (APK default: mobile/android's debug build; HUBBIN: a hub build; ROUNDS: cold starts, default 2)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"
export EMU_PORT=${EMU_PORT:-5604} PORT=${PORT:-3867}
OUT=$(mktemp -d "$BP_TMP/android-subsheet-XXXXXX") || exit 1; S=$OUT/shots; mkdir -p "$S"; export H=$OUT/hub HUBBIN=${HUBBIN:-$ROOT/native/host/target/fast/backplane-hub}
E=$ROOT/scripts/android-emu.sh; PKG=dev.backplane.mobile.gpui; APK=${1:-$ROOT/mobile/android/app/build/outputs/apk/debug/app-debug.apk}; FAILS=0
ui() { python3 "$ROOT/scripts/android-ui.py" "$@" 2>/dev/null; }
shot() { "$E" adb exec-out screencap -p > "$S/$1.png"; }
ok() { echo "ok   $1"; }
bad() { echo "FAIL: $1"; shot "fail-$FAILS"; FAILS=$((FAILS+1)); }
# tap TEXT [exact]: once it is on screen
tap() { for _ in 1 2 3 4 5 6 7 8; do p=$(ui find "$@") && { "$E" adb shell input tap $p; return 0; }; sleep 1; done; echo "not on screen: $1"; return 1; }
plots() { "$E" adb logcat -d -s bpview | sed -n 's/.*bpview *: schematic drew: //p' | tr -d '\r'; }
# drawn PATTERN: the renderer drew a file whose key ends so within 15 s (an error of that key is not drawn)
drawn() { for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do plots | tail -n 1 | grep -q "$1" && return 0; sleep 1; done; return 1; }

"$ROOT/scripts/mobile/data-hub.sh" start >/dev/null || { echo "FAIL: the hub did not start"; exit 1; }
trap '"$ROOT/scripts/mobile/data-hub.sh" stop >/dev/null 2>&1' EXIT
F=$ROOT/test/files/fixtures/plot; cp "$F/complex_hierarchy.kicad_sch" "$H/proj/ecc83.kicad_sch"; cp "$F/ampli_ht.kicad_sch" "$H/proj/"
"$E" start >/dev/null && "$E" adb install -r "$APK" >/dev/null || { echo "FAIL: emulator or install"; exit 1; }
"$E" adb shell pm clear $PKG >/dev/null; "$E" adb shell pm grant $PKG android.permission.POST_NOTIFICATIONS
ENC=$(python3 -c "import urllib.parse,sys;print(urllib.parse.quote(sys.argv[1],safe=''))" "$("$ROOT/scripts/mobile/data-hub.sh" link)")
"$E" adb shell "am start -W -n $PKG/dev.backplane.mobile.DataActivity -d 'bpgpui://pair?url=$ENC'" >/dev/null
tap "Pair" exact; sleep 3; ui has "Not now" exact && tap "Not now" exact

r=1; while [ $r -le "${ROUNDS:-2}" ]; do
  "$E" adb shell am force-stop $PKG; "$E" adb logcat -c; "$E" adb shell am start -W -n $PKG/dev.backplane.mobile.DataActivity >/dev/null; sleep 2
  ui has "Fix the ecc83 board" || tap "demo" exact
  tap "Fix the ecc83 board" && tap "Viewer" exact && tap "Schematic" exact
  drawn '|$' && ok "cold start $r: the top sheet" || bad "cold start $r: no top sheet"
  sleep 1; [ $r = 1 ] && shot "top"
  # the ampli_ht_horizontal box of complex_hierarchy, where the fitted sheet has it on this device (1080x2400). It is the second sheet of one file:
  # a handler that does not know the sheets opens the file, and names it after the first
  "$E" adb shell input tap ${SHEET_AT:-652 1396}
  drawn 'ampli_ht.kicad_sch$' && ok "cold start $r: the first sub-sheet opened draws" || bad "cold start $r: the first sub-sheet never draws (drawn last: $(plots | tail -n 1))"
  ui has "ampli_ht_horizontal" exact && ok "cold start $r: it is the sheet tapped" || bad "cold start $r: another sheet is named"
  shot "sub-$r"; r=$((r+1))
done
# a sub-sheet whose file is gone: the hub's words, no endless spinner
if [ "${GONE:-1}" = 1 ]; then
  tap "ecc83.kicad_sch" exact; drawn '|$' || bad "the Up arrow: no top sheet"   # the arrow is named for the sheet above
  rm "$H/proj/ampli_ht.kicad_sch"; tap "Change"; tap "ampli_ht_vertical"
  n=0; until ui has "no longer in the folder"; do n=$((n+1)); [ $n -gt 6 ] && break; sleep 1; done
  [ $n -le 6 ] && ok "a sub-sheet that is gone says so" || bad "a sub-sheet that is gone says nothing"
  shot "gone"
fi
echo "$FAILS failed; pictures in $S"; [ $FAILS = 0 ]
