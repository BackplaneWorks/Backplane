#!/bin/sh
# The composer's model held on the Android app: one continuous touch brings the favorites up, slides onto a row and lets go (FavoriteModelsMenu.kt), without
# and with the keyboard. Against a running emulator (scripts/android-emu.sh, EMU_PORT) with the debug APK installed, and a hub of our own (scripts/mobile/data-hub.sh)
# started with FAVORITES=1.
#   LINK=<the hub's link, data-hub.sh link> scripts/mobile/android-favorites.sh [name of the screen]      pictures: $OUT (build/mobile/shots)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); E=$ROOT/scripts/android-emu.sh; UI="python3 $ROOT/scripts/android-ui.py"; export UI_WINDOWS=1; S=${OUT:-$ROOT/build/mobile/shots}; mkdir -p "$S"
A="$E adb shell"; PKG=dev.backplane.mobile.gpui; N=${1:-phone}; LINK=${LINK:-$("$ROOT/scripts/mobile/data-hub.sh" link)}; [ -n "$LINK" ] || { echo "no link: is the hub up?"; exit 1; }
shot() { $E adb exec-out screencap -p > "$S/android-$N-$1.png"; }
fail() { echo "FAIL: $*"; shot fail; exit 1; }
want() { for i in 1 2 3 4 5 6 7 8; do $UI has "$@" 2>/dev/null && { echo "ok   $*"; return 0; }; sleep 1; done; fail "'$1' is not shown"; }
gone() { for i in 1 2 3 4; do $UI has "$@" 2>/dev/null || { echo "ok   gone: $*"; return 0; }; sleep 1; done; fail "'$1' is still shown"; }
at() { $UI find "$@" 2>/dev/null || fail "no '$1' on screen"; }
keys() { $A dumpsys input_method | grep -q "mInputShown=true" && echo up || echo down; }
touch_() { $A input motionevent "$@"; }
# hold the model, come to X Y in steps, and let go (KEEP=name: a picture first)
slide() { set -- $CHIP "$@"; x=$1 y=$2 X=$3 Y=$4
  $A "input motionevent DOWN $x $y; sleep 0.7; for i in 1 2 3 4; do input motionevent MOVE \$(( $x + ($X - $x) * i / 4 )) \$(( $y + ($Y - $y) * i / 4 )); done; sleep 0.3"
  [ -n "${KEEP:-}" ] && shot "$KEEP"; touch_ UP "$X" "$Y"; sleep 1; }
hold() { $A "input motionevent DOWN $CHIP; sleep 0.7; input motionevent UP $CHIP"; sleep 1; }
ENC=$(python3 -c "import urllib.parse,sys;print(urllib.parse.quote(sys.argv[1],safe=''))" "$LINK")
$A pm clear $PKG >/dev/null; $A pm grant $PKG android.permission.POST_NOTIFICATIONS >/dev/null 2>&1
$A "am start -W -n $PKG/dev.backplane.mobile.DataActivity -d 'bpgpui://pair?url=$ENC'" >/dev/null; sleep 4
if $UI has "Pair with this hub?" 2>/dev/null; then set -- $($UI bounds "Pair" exact $(( $($UI count "Pair" exact) - 1 ))); $A input tap $(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 )); sleep 4; fi
want "demo"; $A "am start -n $PKG/dev.backplane.mobile.DataActivity --es thread t1" >/dev/null; want "Settle" exact
# the chip is the leftmost of the composer's buttons, whatever it says ("default", "Sonnet 5.5")
chip() { set -- $($UI bounds "Plan" exact) ; echo "$(( $1 / 3 )) $(( ($2 + $4) / 2 ))"; }
for k in down up; do
  n=$k; [ $k = up ] && { $A input tap $($UI edit); sleep 2; }
  [ "$(keys)" = $k ] || fail "the keyboard is not $k"
  CHIP=$(chip); hold; want "Sonnet"; gone "EFFORT"; shot "$n-open"
  SONNET=$(at "Sonnet"); OFF=$(at "glm-5"); set -- $SONNET; OUTSIDE="$1 $(( $(echo $OFF | cut -d' ' -f2) - 300 ))"
  $A input tap $OUTSIDE; gone "glm-5"
  KEEP=$n-lit slide $SONNET; gone "glm-5"; want "Sonnet"; CHIP=$(chip)
  slide $OUTSIDE; gone "glm-5"; want "Sonnet"
  slide $OFF; gone "glm-5"; want "Sonnet"
  hold; $A input tap $(at "Opus"); gone "glm-5"; want "Opus"; CHIP=$(chip)
  [ "$(keys)" = $k ] && echo "ok   the keyboard is still $k" || fail "the keyboard is no longer $k"
done
$A input tap $CHIP; want "EFFORT"; want "Remove from favorites"; shot picker
echo "favorites on $N: all passed"
