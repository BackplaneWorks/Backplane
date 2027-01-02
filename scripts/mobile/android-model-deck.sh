#!/bin/sh
# The composer's model tapped on the Android app: the full picker (ModelDeckSheet.kt). Looking at other agents, choosing and starring leave the thread as it is;
# Cancel too; Set switches. What the thread is on is read from the hub, not from the screen. Against a running emulator (scripts/android-emu.sh, EMU_PORT) with
# the debug APK installed, and a hub of our own (scripts/mobile/data-hub.sh, H) started with FAVORITES=1.
#   LINK=<data-hub.sh link> scripts/mobile/android-model-deck.sh [name of the screen]      pictures: $OUT (build/mobile/shots)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); E=$ROOT/scripts/android-emu.sh; UI="python3 $ROOT/scripts/android-ui.py"; export UI_WINDOWS=1; S=${OUT:-$ROOT/build/mobile/shots}; mkdir -p "$S"
A="$E adb shell"; PKG=dev.backplane.mobile.gpui; N=${1:-phone}; LINK=${LINK:-$("$ROOT/scripts/mobile/data-hub.sh" link)}; [ -n "$LINK" ] || { echo "no link: is the hub up?"; exit 1; }
LOG=${H:-$ROOT/build/mobile/hub}/home/events.jsonl
shot() { $E adb exec-out screencap -p > "$S/android-deck-$N-$1.png"; }
fail() { echo "FAIL: $*"; shot fail; exit 1; }
want() { for i in 1 2 3 4 5 6 7 8; do $UI has "$@" 2>/dev/null && { echo "ok   $*"; return 0; }; sleep 1; done; fail "'$1' is not shown"; }
gone() { for i in 1 2 3 4; do $UI has "$@" 2>/dev/null || { echo "ok   gone: $*"; return 0; }; sleep 1; done; fail "'$1' is still shown"; }
tap() { p=$($UI find "$@" 2>/dev/null) || fail "no '$1' on screen"; $A input tap $p; sleep 1; }
# events that change what t1 runs on
moves() { grep '"t1"' "$LOG" | grep -cE '"(ProviderSet|ModelSet|EffortSet|SpeedSet|ModesSet)"'; }
same() { [ "$(moves)" = "$1" ] && echo "ok   the thread is as it was ($2)" || fail "the thread changed: $2"; }
ENC=$(python3 -c "import urllib.parse,sys;print(urllib.parse.quote(sys.argv[1],safe=''))" "$LINK")
$A pm clear $PKG >/dev/null; $A pm grant $PKG android.permission.POST_NOTIFICATIONS >/dev/null 2>&1
$A "am start -W -n $PKG/dev.backplane.mobile.DataActivity -d 'bpgpui://pair?url=$ENC'" >/dev/null; sleep 4
if $UI has "Pair with this hub?" 2>/dev/null; then set -- $($UI bounds "Pair" exact $(( $($UI count "Pair" exact) - 1 ))); $A input tap $(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 )); sleep 4; fi
want "demo"; $A "am start -n $PKG/dev.backplane.mobile.DataActivity --es thread t1" >/dev/null; want "Settle" exact
was=$(moves)
set -- $($UI bounds "Attach" exact); $A input tap "$(( $3 + ($3 - $1) / 2 ))" "$(( ($2 + $4) / 2 ))"; want "Effort"; sleep 1; shot open
tap "Codex"; want "GPT" ; sleep 1; shot a-browsing; same "$was" "looking at another agent"
tap "Add to favorites"; want "Remove from favorites"; shot c-starred; same "$was" "a star"
tap "GPT"; want "Next"; sleep 1; shot b-chosen; same "$was" "a model chosen"
tap "Cancel" exact; gone "Next"; same "$was" "Cancel"
set -- $($UI bounds "Attach" exact); $A input tap "$(( $3 + ($3 - $1) / 2 ))" "$(( ($2 + $4) / 2 ))"; want "Effort"
tap "Favorites"; want "Sonnet"; sleep 1; shot d-favorites; tap "Sonnet"; want "Next"; tap "Set" exact; gone "Cancel" exact; want "Sonnet"; shot e-set
[ "$(moves)" -gt "$was" ] && echo "ok   Set switched" || fail "Set did nothing"
echo "model deck on $N: all passed"
