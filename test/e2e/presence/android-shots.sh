#!/bin/bash
# The Android app drawing a bot's presence, as pictures from the real debug app on the headless emulator: for each state the two-hub rig
# holds (states.py `hold STATE`), the app paired with hub A (the emulator reaches this machine's 127.0.0.1 as 10.0.2.2), in English and
# Japanese (the app's own Settings > Language), on the main list (the row `home.away`) and on Settings > Home machine (where the bot
# lives, and its line).
#
#   android-shots.sh HUB_BIN APK OUT [states...]   -> OUT/android-<state>-<lang>-<screen>.png   lang: en ja   screen: home settings
#                                                     (asleep, unreachable: also `machines`, Settings > Machines at the machine that does not answer)
#
# The states `movehere`, `stale` and `dismiss` (not in the default list) press something instead: see movehere(), stale() and dismiss() below.
# `draining` (not in the default list either) lasts about 30 seconds from the rig's line: see draining() below.
#
# Beside each picture: <same name>.txt, the texts the screen holds (the whole strings, also where the picture cuts one), and per state
# android-<state>.presence.json, what hub A says its clients draw. A raw `presence.` key or the word "Boat" in a screen's texts fails the run.
# The fleet bar (the line under the presence line: which version the machines are on; none for one machine) is written under each screen's
# texts: `# fleet bar:` what the screen holds, `# hub fleet:` what hub A's hello makes it in that language (android-fleet.py), with
# `(calm)` after a line the hub marks calm. The list draws the hub's line unless it is calm (then no bar); Settings > Home machine draws it
# always. A raw `fleet.` key, a `{` in the bar, or one of those two screens not holding what the hub's line asks for fails the run.
# The hubs run on 127.0.0.1 with temp homes and stand-in agents (the rig); the emulator is this script's own unit (scripts/android-emu.sh,
# EMU_PORT/EMU_AVD) and is stopped at the end only if this run started it. Everything else is stopped by pid.
# env: EMU_PORT (5596), EMU_AVD (bp-presence-android), PRESENCE_PORT_A (3951), PRESENCE_PORT_B (3952).
set -u
HUB=$(realpath "${1:?hub binary}"); APK=$(realpath "${2:?debug apk}"); OUT=$(mkdir -p "${3:?out dir}" && cd "$3" && pwd); shift 3
STATES=${*:-awake1 awake2 awake3 cloud moving failed behind asleep unreachable}
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$HERE/../../.." && pwd)
. "$ROOT/scripts/lib-bptmp.sh"
export EMU_PORT=${EMU_PORT:-5596} EMU_AVD=${EMU_AVD:-bp-presence-android}
PA=${PRESENCE_PORT_A:-3951}; PB=${PRESENCE_PORT_B:-3952}
E="$ROOT/scripts/android-emu.sh"; A="$E adb shell"; PKG=dev.backplane.mobile.gpui; ACT=$PKG/dev.backplane.mobile.DataActivity
ui() { timeout 90 python3 "$ROOT/scripts/android-ui.py" "$@" 2>/dev/null; }
RIG=; W=; state=; OUR_EMU=

stop_rig() {
  [ -n "$RIG" ] || return 0
  exec 9>&-                       # the rig stops its hubs when its stdin closes
  for _ in $(seq 60); do kill -0 "$RIG" 2>/dev/null || break; sleep 1; done
  kill "$RIG" 2>/dev/null; RIG=
  [ -n "$W" ] && { cp "$W/A.log" "$OUT/android-$state.hub-a.log" 2>/dev/null; rm -rf "$W"; }; W=
}
cleanup() {
  stop_rig
  $A am broadcast -a com.android.systemui.demo -e command exit >/dev/null 2>&1
  [ -n "$OUR_EMU" ] && "$E" stop >/dev/null 2>&1
}
trap cleanup EXIT; trap "exit 143" INT TERM HUP

tap() { $A input tap "$1" "$2"; }
# tap the first node with this exact text; 1 when it is not on screen
tapt() { local p; p=$(ui find "$1" exact) || return 1; tap $p; sleep 1.5; }
want() { for _ in $(seq 20); do ui has "$1" ${2:-} && return 0; sleep 1; done; return 1; }
# the screen's texts, whole (the tree holds a string the picture may cut), one per line
texts() {
  $A uiautomator dump /sdcard/ui.xml >/dev/null 2>&1
  $A cat /sdcard/ui.xml | python3 -I -c '
import sys, xml.etree.ElementTree as ET
x = sys.stdin.read()
try: t = ET.fromstring(x[x.index("<?xml"):])
except Exception: sys.exit(0)
for n in t.iter("node"):
    for k in ("text", "content-desc"):
        v = (n.get(k) or "").strip()
        if v: print(v.replace("\n", " / "))'
}
bad=
fleet() { python3 -I "$HERE/android-fleet.py" "$@"; }
hub_fleet() { grep '^{' "$W/rig.out" | fleet hub 2>/dev/null; }
# pic F: the picture F.png and the screen's texts F.txt, taken together
pic() { $E adb exec-out screencap -p > "$1.png"; texts > "$1.txt"; }
# under a screen's texts F.txt (language LANG): the fleet bar it holds and what the hub says it is; 1 on a raw key or a brace in it, and
# when the screen does not hold what the hub's line asks of it: WHERE = list (the bar under the presence line): the hub's line, none while
# it is calm; WHERE = settings (Settings > Home machine): the hub's line, calm or not
fleet_note() {   # fleet_note F LANG [list|settings]
  local f=$1 bar want calm= r=0 j
  j=$(hub_fleet)
  bar=$(fleet bar "$2" "$f.txt" | head -1); want=$(printf '%s\n' "$j" | fleet words "$2")
  [ -n "$(printf '%s\n' "$j" | fleet words "$2" list)" ] || { [ -z "$want" ] || calm=1; }
  if grep -n -E 'fleet\.[a-z]' "$f.txt"; then echo "FAIL $f.txt: a raw fleet key"; r=1; fi
  case "$bar" in *"{"*) echo "FAIL $f.txt: a brace in the fleet bar: $bar"; r=1 ;; esac
  if [ "${3:-}" = list ]; then
    if [ -n "$calm" ]; then [ -z "$bar" ] || { echo "FAIL $f.txt: the list draws the calm line \"$bar\" (it belongs in Settings alone)"; r=1; }
    elif [ "$bar" != "$want" ]; then echo "FAIL $f.txt: the fleet bar is \"$bar\", the hub says \"$want\""; r=1; fi
  elif [ "${3:-}" = settings ] && [ "$bar" != "$want" ]; then echo "FAIL $f.txt: Settings > Home machine holds \"$bar\", the hub says \"$want\""; r=1; fi
  printf '# fleet bar: %s\n# hub fleet: %s%s\n' "${bar:-(none)}" "${want:-(none)}" "${calm:+ (calm)}" >> "$f.txt"
  echo "fleet $(basename "$f"): ${bar:-(none)} | hub: ${want:-(none)}${calm:+ (calm)}"
  return $r
}
shot() {   # shot STATE LANG SCREEN
  local f="$OUT/android-$1-$2-$3" where=
  sleep 1.5; pic "$f"
  if grep -n -E 'presence\.[a-z]|Boat' "$f.txt"; then echo "FAIL $f.txt: a raw key or a word that must not be drawn"; bad="$bad $1-$2-$3"; fi
  case $3 in home) where=list ;; settings) where=settings ;; esac
  if ! fleet_note "$f" "$2" $where; then
    # the bar follows a push: one more look before it counts
    sleep 4; pic "$f"; fleet_note "$f" "$2" $where || bad="$bad $1-$2-$3-fleet"
  fi
  echo "shot $f.png"
}
# Settings > Machines at the machine that does not answer (asleep, unreachable), which is the section under Home machine: its row says its
# agents cannot be checked or signed in, with no Sign in agents under it, and the bot's row has no button to move it back.
# CHIP: the Home machine section's title in the app's language.
#   android-<state>-<lang>-machines.png
machines() {   # machines STATE LANG CHIP
  local f="$OUT/android-$1-$2-machines" w
  settings "$3" || { echo "FAIL $1 $2: Settings has no Home machine section to find Machines under"; bad="$bad $1-$2-machines"; return 1; }
  $A input swipe 540 1500 540 1150 600; sleep 2
  pic "$f"; fleet_note "$f" "$2" || bad="$bad $1-$2-machines-fleet"; echo "shot $f.png"
  fleet has "$2" android.hub.setup.notanswering.agents "$f.txt" || { echo "FAIL $1 $2: Machines does not say the agents cannot be checked or signed in"; bad="$bad $1-$2-machines"; }
  # no Sign in agents under that machine's words (a machine that answers keeps its own), and no button to move the bot back anywhere
  w=$(words "$2" android.hub.setup.signin.agents)
  if fleet under "$2" android.hub.setup.notanswering.agents "$f.txt" | grep -q -x -F "$w"; then echo "FAIL $1 $2: Machines offers \"$w\" on the machine that does not answer"; bad="$bad $1-$2-machines-button"; fi
  w=$(words "$2" android.hub.setup.uber.back)
  if grep -n -x -F "$w" "$f.txt"; then echo "FAIL $1 $2: Machines offers \"$w\" while the machine does not answer"; bad="$bad $1-$2-machines-button"; fi
  if grep -n -E 'presence\.[a-z]|Boat' "$f.txt"; then echo "FAIL $1 $2 machines: a raw key or a word that must not be drawn"; bad="$bad $1-$2-machines"; fi
}
# the app's home list (MARK: a text only it shows; the rig's hubs have no project) from wherever it is: a thread a pairing opened is left with Back, the app started again if Back left it
home() {
  local mark=$1 b
  for _ in $(seq 12); do
    if ui has "Pair with this hub?"; then   # a link that pairs asks first; its Pair is the last "Pair" on screen
      b=($(ui bounds "Pair" exact $(( $(ui count "Pair" exact) - 1 )))); tap $(( (b[0] + b[2]) / 2 )) $(( (b[1] + b[3]) / 2 )); sleep 4; continue
    fi
    if ui has Skip exact; then tapt Skip; sleep 1; continue; fi
    if ui has "Close app" exact; then tapt "Close app"; sleep 1; continue; fi   # the emulator's own "Bluetooth keeps stopping" over the app
    ui has "$mark" exact && return 0
    if $A dumpsys window | grep -q "mCurrentFocus.*$PKG"; then $A input keyevent KEYCODE_BACK; else $A am start -n $ACT >/dev/null 2>&1; fi
    sleep 2
  done
  return 1
}
# Settings, scrolled to a section by its chip in the index at the top (CHIP is the section's title in the app's language)
settings() {
  $A "am start -n $ACT -d bpgpui://settings" >/dev/null 2>&1; sleep 2
  for _ in 1 2 3 4 5 6 7 8; do $A input swipe 540 700 540 2200 80; done; sleep 1.5   # to the top: the page is long, and longer with a machine to set up
  for _ in 1 2 3 4 5; do tapt "$1" && { sleep 1.5; return 0; }; sleep 1; done
  return 1
}
# the app's language through its own Settings > Language (LANGCHIP: that section's title now; BUTTON: the language's own name)
lang() { settings "$1" || return 1; tapt "$2" || { $A input swipe 540 1800 540 1200 300; sleep 1; tapt "$2"; } || return 1; sleep 1.5; }

# the emulator: ours, started here unless it is already up
if ! systemctl --user is-active -q "bp-emu-$EMU_PORT"; then
  [ -f "$ROOT/build/gpui/android/avd/$EMU_AVD.ini" ] || "$E" create >/dev/null 2>&1
  "$E" start | tail -1; OUR_EMU=1
fi
up=; for _ in $(seq 15); do "$E" status 2>/dev/null | grep -q '^booted' && { up=1; break; }; sleep 2; done   # an adb server just started lists it a moment later
[ -n "$up" ] || { echo "the emulator is not up (scripts/android-emu.sh create|start, EMU_PORT=$EMU_PORT EMU_AVD=$EMU_AVD)"; exit 3; }
$E adb uninstall $PKG >/dev/null 2>&1; $E adb install "$APK" | tail -1
$A pm grant $PKG android.permission.POST_NOTIFICATIONS >/dev/null 2>&1
$A cmd uimode night no >/dev/null
# the status bar the same in every picture (12:00, no notification); again before each state: the system drops it now and then
demo() {
  $A settings put global sysui_demo_allowed 1; $A am broadcast -a com.android.systemui.demo -e command enter >/dev/null
  $A am broadcast -a com.android.systemui.demo -e command clock -e hhmm 1200 >/dev/null; $A am broadcast -a com.android.systemui.demo -e command notifications -e visible false >/dev/null
}
demo
$A input keyevent KEYCODE_HOME; sleep 1

failed=
miss() { echo "NOT CAPTURED $state: $1"; $E adb exec-out screencap -p > "$OUT/android-$state.not-captured.png"; failed="$failed $state"; }
# the two-hub rig (states.py) on its way to HOLD: started, not waited for
rig_start() {
  W=$(mktemp -d "$BP_TMP/bp-presence-android.XXXXXX"); cp "$HUB" "$W/hub"; mkfifo "$W/in"
  env -u DISPLAY -u WAYLAND_DISPLAY -u BACKPLANE_AGENT_OWNER PRESENCE_PORT_A=$PA PRESENCE_PORT_B=$PB PRESENCE_DRAIN_GATE="$W/go" \
    python3 -I "$HERE/states.py" "$W/hub" "$W" hold "$1" < "$W/in" > "$W/rig.out" 2>&1 & RIG=$!
  exec 9> "$W/in"
}
# until the rig holds HOLD (its JSON line; looked for every 0.2 s: `draining` is short); 1 (and the rig stopped) when it never did
rig_held() {
  local hold=$1 held=
  for _ in $(seq 1200); do
    grep -q '^{' "$W/rig.out" 2>/dev/null && { held=1; break; }
    kill -0 "$RIG" 2>/dev/null || break; sleep 0.2
  done
  grep '^fail' "$W/rig.out" | cut -c1-300
  if [ -z "$held" ]; then
    echo "NOT CAPTURED $state: the rig did not reach $hold"; tail -3 "$W/rig.out" | cut -c1-300; cp "$W/rig.out" "$OUT/android-$state.rig.txt"; failed="$failed $state"; stop_rig; return 1
  fi
  # what hub A says its clients draw, beside the pictures (the token is not kept)
  grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; j=json.loads(sys.stdin.readline()); print(json.dumps(j.get("presence"), ensure_ascii=False, indent=1))' > "$OUT/android-$state.presence.json"
}
# the app paired with hub A by A's own token (the file in its home: the same one the rig's line carries) and on its list; 1 when it did not get there
pair() {
  local ENC
  ENC=$(python3 -I -c 'import sys,urllib.parse; print(urllib.parse.quote("http://10.0.2.2:%s/#token=%s" % (sys.argv[1], open(sys.argv[2]).read().strip()), safe=""))' "$PA" "$W/A/token")
  demo
  $A "am start -n $ACT -d 'bpgpui://pair?url=$ENC'" >/dev/null 2>&1; sleep 5
  home "No projects yet"
}
# the two-hub rig holding HOLD (states.py), then the app paired with hub A and on its list; 1 (and the rig stopped) when either did not happen
rig() {
  rig_start "$1"; rig_held "$1" || return 1
  if ! pair; then miss "the app did not reach its list after pairing"; unpair; stop_rig; return 1; fi
  sleep 3   # the hello's presence and the list's rows
}
unpair() { $A "am start -n $ACT -d bpgpui://unpair" >/dev/null 2>&1; sleep 2; }   # forgets hub A in the app's own process (no pm clear)
# hub A's presence now, asked of the hub itself (its view socket), as JSON
hub_presence() {
  grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; j=json.loads(sys.stdin.readline()); print(j["base"]); print(j["token"])' | {
    read -r base; read -r tok; python3 "$HERE/rpc.py" "$base" "$tok" presence.get 2>/dev/null; }
}
hub_says() {   # a few words of it: where the home is, the state, the line's key, what may be pressed
  hub_presence | python3 -I -c 'import json,sys
try: p = json.load(sys.stdin).get("presence") or {}
except Exception: p = {}
h = p.get("home") or {}
print("home=%s here=%s state=%s label_key=%s actions=%s" % (h.get("name"), h.get("here"), p.get("state"), p.get("label_key"), [a.get("id") for a in p.get("allowed_actions", [])]))'
}
# a catalog's words for a key, {bot} filled in (what the app draws on the button)
words() { python3 -I -c 'import sys
for l in open(sys.argv[1], encoding="utf8"):
    k, s, v = l.rstrip("\n").partition(" = ")
    if s and k == sys.argv[2]: print(v.replace("{bot}", "Bub")); break' "$ROOT/i18n/$1.msg" "$2"; }

# The Move here press (state `movehere`): the home on hub-b, the app on hub A, Settings > Home machine offers the button; it is pressed, and hub A
# is asked where the home is before and after. Per language a rig of its own (the press moves the home).
#   android-movehere-<lang>-1-before.png   the section with the button
#   android-movehere-<lang>-2-after.png    right after the press (the move running, or already done)
#   android-movehere-<lang>-3-done.png     once hub A says the home is here
#   android-movehere-<lang>.hub.txt        what hub A said before the press and after
movehere() {
  local L=$1 chip btn p ok=
  rig awake2 || return 1
  if [ "$L" = ja ]; then lang "Language" "日本語" || { miss "the language did not switch"; unpair; stop_rig; return 1; }; chip="ホームマシン"; else chip="Home machine"; fi
  btn=$(words "$L" presence.act.move.here)
  if settings "$chip" && want "$btn" exact; then
    echo "before: $(hub_says)" | tee "$OUT/android-movehere-$L.hub.txt"
    shot movehere "$L" 1-before
    p=$(ui find "$btn" exact) && tap $p
    for _ in $(seq 15); do ui has "$btn" exact || break; done   # the press took: the button is gone (each look takes a second or two)
    pic "$OUT/android-movehere-$L-2-after"; fleet_note "$OUT/android-movehere-$L-2-after" "$L" || bad="$bad movehere-$L-2-after-fleet"; echo "shot $OUT/android-movehere-$L-2-after.png"
    for _ in $(seq 90); do hub_says | grep -q 'here=True state=awake' && { ok=1; break; }; sleep 2; done
    echo "after: $(hub_says)" | tee -a "$OUT/android-movehere-$L.hub.txt"
    [ -n "$ok" ] || { echo "FAIL movehere $L: hub A does not say the home is here"; failed="$failed movehere-$L"; }
    sleep 2; shot movehere "$L" 3-done
    ui has "$btn" exact && { echo "FAIL movehere $L: the button is still offered"; failed="$failed movehere-$L-button"; }
  else
    miss "Settings > Home machine does not offer \"$btn\" ($L)"
  fi
  [ "$L" = ja ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  cp "$W/A.log" "$OUT/android-movehere-$L.hub-a.log" 2>/dev/null
  stop_rig
}

# A press on a state that is gone (state `stale`, best effort: a race the app may win). The app is stopped (SIGSTOP to its own pid, by run-as),
# the home is moved back from hub A's side, the button the frozen screen still shows is tapped, the app goes on: when the press leaves with the
# old revision the hub does nothing and the app draws the quiet line (presence.stale) under the fresh state.
#   android-stale-<lang>.png, or a line `NOT CAPTURED stale` (never a made-up picture)
stale() {
  local L=$1 chip btn p pid line got=
  rig awake2 || return 1
  if [ "$L" = ja ]; then lang "Language" "日本語" || { miss "the language did not switch"; unpair; stop_rig; return 1; }; chip="ホームマシン"; else chip="Home machine"; fi
  btn=$(words "$L" presence.act.move.here); line=$(words "$L" presence.stale)
  if settings "$chip" && p=$(ui find "$btn" exact); then
    pid=$($A pidof $PKG | tr -d '\r')
    if [ -n "$pid" ] && $A run-as $PKG kill -STOP "$pid"; then
      grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; j=json.loads(sys.stdin.readline()); print(j["base"]); print(j["token"])' | {
        read -r base; read -r tok; python3 "$HERE/rpc.py" "$base" "$tok" home.move '{"to":"back"}' >/dev/null 2>&1; }
      for _ in $(seq 90); do hub_says | grep -q 'here=True state=awake' && break; sleep 2; done
      echo "behind the app's back: $(hub_says)" | tee "$OUT/android-stale-$L.hub.txt"
      $A input tap $p & sleep 1.5
      $A run-as $PKG kill -CONT "$pid"; wait $! 2>/dev/null
      for _ in 1 2 3 4; do ui has "$line" exact && { got=1; break; }; sleep 1; done
    fi
    if [ -n "$got" ]; then pic "$OUT/android-stale-$L"; fleet_note "$OUT/android-stale-$L" "$L" || bad="$bad stale-$L-fleet"; echo "shot $OUT/android-stale-$L.png"
    else echo "NOT CAPTURED stale $L: the app had the fresh state before the press left"; $E adb exec-out screencap -p > "$OUT/android-stale-$L.not-captured.png"; fi
  else
    miss "Settings > Home machine does not offer \"$btn\" ($L)"
  fi
  [ "$L" = ja ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  cp "$W/A.log" "$OUT/android-stale-$L.hub-a.log" 2>/dev/null
  stop_rig
}

# The × on a failed move's line (state `dismiss`, after `failed`: its pictures are named with it): the list with the line and its ×, the × pressed,
# the list without the line, and hub A asked before and after. Per language a rig of its own (the press clears the failure for every client).
#   android-failed-<lang>-dismissed.png, android-failed-<lang>-dismissed.hub.txt
dismiss() {
  local L=$1 x p mark="No projects yet" line gone=
  rig failed || return 1
  if [ "$L" = ja ]; then lang "Language" "日本語" || { miss "the language did not switch"; unpair; stop_rig; return 1; }; mark="プロジェクトはまだありません"; fi
  x=$(words "$L" presence.act.dismiss); line=$(words "$L" presence.move.failed.provider.missing | cut -c1-8)
  if home "$mark" && ui has "$line" && p=$(ui find "$x" exact); then
    echo "before: $(hub_says)" | tee "$OUT/android-failed-$L-dismissed.hub.txt"
    tap $p
    for _ in $(seq 15); do ui has "$line" || { gone=1; break; }; done
    echo "after: $(hub_says)" | tee -a "$OUT/android-failed-$L-dismissed.hub.txt"
    [ -n "$gone" ] || { echo "FAIL dismiss $L: the line is still drawn"; failed="$failed dismiss-$L"; }
    pic "$OUT/android-failed-$L-dismissed"; fleet_note "$OUT/android-failed-$L-dismissed" "$L" list || bad="$bad dismiss-$L-fleet"; echo "shot $OUT/android-failed-$L-dismissed.png"
  else
    miss "the list has no failed line with a \"$x\" to press ($L)"
  fi
  [ "$L" = ja ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  stop_rig
}

# A machine restarting for an update (state `draining`): hub-b, which is not the home, is ended with its planned-restart announcement, and for
# about 30 seconds hub A's fleet bar says it is restarting (`fleet.draining`); Bub lives on hub A and stays awake. The rig's line comes when
# that window has begun, so the app is paired BEFORE it (with hub A's token from its home, while the rig sets hub-b up), put in its language
# and left on its list; the rig ends hub-b only once this script makes the file it waits for (PRESENCE_DRAIN_GATE). At the rig's line the list
# is photographed at once, then Settings > Home machine if the hub still says the same after that picture. Per language a rig of its own. A picture counts only when hub A said `fleet.draining` before AND after
# it was taken; else `NOT CAPTURED` with what the hub said (never a made-up picture).
#   android-draining-<lang>-home.png, android-draining-<lang>-settings.png
#   android-draining-<lang>.hub.txt    hub A's fleet and presence at the rig's line and after each picture, with the seconds since the line
draining() {
  local L=$1 mark="No projects yet" chip="Home machine" t0 f h="$OUT/android-draining-$1.hub.txt" ok=
  now() { date +%s.%N; }
  said() {   # one line of what hub A says now; 0 while its fleet is fleet.draining
    local j; j=$(hub_fleet)
    printf '%s (+%.1f s): fleet=%s | %s\n' "$1" "$(echo "$(now) - $t0" | bc)" "$j" "$(hub_says)" >> "$h"
    case "$j" in *'"fleet.draining"'*) return 0 ;; esac; return 1
  }
  rm -f "$h"; rig_start draining
  for _ in $(seq 240); do   # hub A's token, and the hub answering (setup is over for it: the app opens on its list, as the rig says later too)
    [ -s "$W/A/token" ] && python3 "$HERE/rpc.py" "http://127.0.0.1:$PA" "$(cat "$W/A/token")" setting.set '{"key":"onboard.done","value":"1"}' >/dev/null 2>&1 && { ok=1; break; }
    kill -0 "$RIG" 2>/dev/null || break; sleep 0.5
  done
  if [ -z "$ok" ] || ! pair; then miss "the app did not reach hub A's list before the state began ($L)"; unpair; stop_rig; return 1; fi
  if [ "$L" = ja ]; then
    mark="プロジェクトはまだありません"; chip="ホームマシン"
    lang "Language" "日本語" && home "$mark" || { miss "the language did not switch"; lang "言語" "English"; home "No projects yet" >/dev/null; unpair; stop_rig; return 1; }
  fi
  : > "$W/go"   # the app is ready: the rig may end hub-b now
  rig_held draining || { [ "$L" = ja ] && lang "言語" "English"; home "No projects yet" >/dev/null; unpair; return 1; }
  t0=$(now); said "at the rig's line"
  # the list: the push has to arrive, so a few looks while the hub still says so
  f="$OUT/android-draining-$L-home"; ok=
  for _ in 1 2 3 4; do
    # the bar comes with a push: the picture counts once the screen held the bar before it was taken (the texts of the look before) and after
    texts > "$f.txt"
    if fleet has "$L" fleet.draining "$f.txt"; then pic "$f"; fleet has "$L" fleet.draining "$f.txt" && { ok=1; break; }; fi
    said "the list does not draw it yet" || break
  done
  [ -f "$f.png" ] || pic "$f"
  if [ -n "$ok" ] && said "after the list's picture"; then
    if grep -n -E 'presence\.[a-z]|Boat' "$f.txt"; then echo "FAIL $f.txt: a raw key or a word that must not be drawn"; bad="$bad draining-$L-home"; fi
    fleet_note "$f" "$L" list || bad="$bad draining-$L-home-fleet"; echo "shot $f.png"
  else
    mv "$f.png" "$OUT/android-draining-$L-home.not-captured.png"; mv "$f.txt" "$OUT/android-draining-$L-home.not-captured.txt"
    echo "NOT CAPTURED draining $L home: $(tail -1 "$h")"; failed="$failed draining-$L-home"
  fi
  # Settings > Home machine, when the window is still open after getting there
  f="$OUT/android-draining-$L-settings"
  if settings "$chip" && pic "$f" && said "after the Settings picture"; then
    if grep -n -E 'presence\.[a-z]|Boat' "$f.txt"; then echo "FAIL $f.txt: a raw key or a word that must not be drawn"; bad="$bad draining-$L-settings"; fi
    fleet_note "$f" "$L" settings || bad="$bad draining-$L-settings-fleet"; echo "shot $f.png"
  else
    [ -f "$f.png" ] && { mv "$f.png" "$OUT/android-draining-$L-settings.not-captured.png"; mv "$f.txt" "$OUT/android-draining-$L-settings.not-captured.txt"; }
    echo "NOT CAPTURED draining $L settings: the window was over: $(tail -1 "$h")"; failed="$failed draining-$L-settings"
  fi
  cat "$h"
  [ "$L" = ja ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  cp "$W/A.log" "$OUT/android-draining-$L.hub-a.log" 2>/dev/null
  stop_rig
}

for state in $STATES; do
  if [ "$state" = dismiss ]; then dismiss en; dismiss ja; continue; fi
  rm -f "$OUT"/android-$state-*.png "$OUT"/android-$state-*.txt "$OUT/android-$state.not-captured.png"
  if [ "$state" = movehere ]; then movehere en; movehere ja; continue; fi
  if [ "$state" = stale ]; then stale en; stale ja; continue; fi
  if [ "$state" = draining ]; then rm -f "$OUT"/android-draining*; draining en; draining ja; continue; fi
  rig "$state" || continue
  shot "$state" en home
  if settings "Home machine"; then shot "$state" en settings; else miss "Settings has no Home machine section (en)"; fi
  case $state in asleep|unreachable) machines "$state" en "Home machine" ;; esac
  if lang "Language" "日本語"; then
    if settings "ホームマシン"; then shot "$state" ja settings; else miss "Settings has no Home machine section (ja)"; fi
    case $state in asleep|unreachable) machines "$state" ja "ホームマシン" ;; esac
    if home "プロジェクトはまだありません"; then shot "$state" ja home; else miss "the list did not come back (ja)"; fi
    lang "言語" "English" || echo "warn: the language did not go back to English"
  else
    miss "the language did not switch"
  fi
  home "No projects yet" >/dev/null
  unpair
  stop_rig
done
n=$(ls "$OUT"/android-*-*-*.png 2>/dev/null | wc -l)
echo "$n pictures in $OUT${failed:+; not captured:$failed}${bad:+; bad texts:$bad}"
[ -z "$failed" ] && [ -z "$bad" ]
