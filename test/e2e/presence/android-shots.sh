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
# (`stale` needs the presence's own Move button; while the hub's Machines rows offer the same move the app draws theirs alone, and `stale`
# says NOT CAPTURED.)
# `draining` (not in the default list either) lasts about 30 seconds from the rig's line: see draining() below.
#
# Beside each picture: <same name>.txt, the texts the screen holds (the whole strings, also where the picture cuts one), and per state
# android-<state>.presence.json, what hub A says its clients draw. A raw `presence.` key or the word "Boat" in a screen's texts fails the run.
# The fleet bar (the line under the presence line: which version the machines are on; none for one machine) is written under each screen's
# texts: `# fleet bar:` what the screen holds, `# hub fleet:` what hub A's hello makes it in that language (android-fleet.py), with
# `(calm)` after a line the hub marks calm. The list draws the hub's line unless it is calm (then no bar); Settings > Home machine draws it
# always. A raw `fleet.` key, a `{` in the bar, or one of those two screens not holding what the hub's line asks for fails the run.
# The second-machine prompt (state `prompt`, not in the default list): see ask() below. The Cloud VM's price on Settings > Machines (state
# `cost`): see cost(). One button for one move in Settings (state `onemove`): see onemove(). Whether the bot may run builds and tools on a
# paired machine, on Settings > Machines, and the press that changes it (state `tools`): see tools().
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
  local driver="$HERE/states.py" args=(hold "$1")
  case "$1" in
    delivery|conflict) driver="$HERE/android-m3b-rig.py"; args=("$1");;
    policy) driver="$HERE/phone-policy-rig.py"; args=("$1");;
  esac
  env -u DISPLAY -u WAYLAND_DISPLAY -u BACKPLANE_AGENT_OWNER PRESENCE_PORT_A=$PA PRESENCE_PORT_B=$PB PRESENCE_DRAIN_GATE="$W/go" \
    python3 -I "$driver" "$W/hub" "$W" "${args[@]}" < "$W/in" > "$W/rig.out" 2>&1 & RIG=$!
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
  if [ "$state" = policy ]; then home "Add project"; else home "No projects yet"; fi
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

# the one button that moves the bot here, on screen: the presence's (Settings > Home machine), or the Machines row's under it, which the app
# draws alone when the hub's Machines rows offer the move (`machine-home`). Sets the caller's `btn` to its words; 1 when neither is found.
move_btn() {   # move_btn LANG
  local back; back=$(words "$1" android.hub.setup.uber.back)
  for _ in 1 2 3 4 5 6; do
    ui has "$btn" exact && return 0
    ui has "$back" exact && { btn=$back; return 0; }
    $A input swipe 540 1500 540 1150 600; sleep 1.5
  done
  return 1
}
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
  if settings "$chip" && move_btn "$L"; then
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

# one request to hub A over its view socket, the reply as JSON
hub_rpc() {
  grep '^{' "$W/rig.out" | python3 -I -c 'import json,sys; j=json.loads(sys.stdin.readline()); print(j["base"]); print(j["token"])' | {
    read -r base; read -r tok; python3 "$HERE/rpc.py" "$base" "$tok" "$@" 2>/dev/null; }
}
prompt_py() { python3 -I "$HERE/android-prompt.py" "$@"; }
hub_prompt() { grep '^{' "$W/rig.out" | prompt_py hello 2>/dev/null; }
# a screen's texts F.txt hold nothing a person must not see: a raw key, a brace, or one of the ids given after it; 1 (and a line) when they do
clean() {   # clean F [ID...]
  local f=$1 r=0 id; shift
  if grep -n -E '(presence|prompt|onboard|fleet)\.[a-z]|[{}]|Boat' "$f.txt"; then echo "FAIL $f.txt: a raw key, a brace or a word that must not be drawn"; r=1; fi
  for id in "$@"; do [ -n "$id" ] && grep -n -F "$id" "$f.txt" && { echo "FAIL $f.txt: an id on screen"; r=1; }; done
  return $r
}

# The second-machine prompt (state `prompt`): Bub lives on hub-a and hub-b was just paired, so hub A offers the prompt (its hello's
# `secondMachinePrompt`). The app's list draws it as a Needs-you item: the section's head with its count, the two sentences, Allow and
# Not now, and the dim line saying where to change it later; the list does not say all is clear, and the Focus pane counts it. One button is
# pressed (HOW: allow | skip), the item leaves, and hub A is asked before and after: its hello, `prompt.second_machine.get`, and what its
# own log holds for the decision (`bot.tools.<machine>`: allow | skip). Per language and button a rig of its own (the press answers it for good).
#   android-prompt-<lang>-<how>-1-before.png   the list with the item
#   android-prompt-<lang>-<how>-2-after.png    the list once the press is answered
#   android-prompt-<lang>-<how>.hub.txt        what hub A said before the press and after
ask() {   # ask LANG allow|skip
  local L=$1 how=$2 mark="No projects yet" want_dec=$2 f="$OUT/android-prompt-$1-$2" h p mid says sentence allow skip hint btn xy dec after gone= w n
  h="$f.hub.txt"; rm -f "$f"-*.png "$f"-*.txt "$h"
  rig prompt || return 1
  if [ "$L" = ja ]; then
    mark="プロジェクトはまだありません"
    lang "Language" "日本語" && home "$mark" || { miss "the language did not switch"; lang "言語" "English"; home "No projects yet" >/dev/null; unpair; stop_rig; return 1; }
  fi
  p=$(hub_prompt); mid=$(printf '%s\n' "$p" | python3 -I -c 'import json,sys; print((json.load(sys.stdin) or {}).get("target_mid", ""))' 2>/dev/null)
  says=$(printf '%s\n' "$p" | prompt_py says "$L")
  sentence=$(printf '%s\n' "$says" | sed -n 1p); allow=$(printf '%s\n' "$says" | sed -n 2p); skip=$(printf '%s\n' "$says" | sed -n 3p); hint=$(printf '%s\n' "$says" | sed -n 4p)
  { echo "before: hello.secondMachinePrompt = $p"; echo "before: prompt.second_machine.get = $(hub_rpc prompt.second_machine.get)"
    echo "before: hub A's log, bot.tools.$mid = $(prompt_py decision "$W/A" "$mid")"; } > "$h"
  if [ -n "$mid" ] && want "$hint" exact; then
    f="$f-1-before"; sleep 1.5; pic "$f"; echo "shot $f.png"
    for w in "$sentence" "$allow" "$skip" "$hint"; do grep -q -x -F "$w" "$f.txt" || { echo "FAIL $f.txt: the list does not hold \"$w\""; bad="$bad prompt-$L-$how-before"; }; done
    # Needs you holds it: the section's head is drawn with it, the list does not say all is clear, and a count is drawn (the pane's, the section's)
    w=$(words "$L" sidebar.sections.needs); grep -q -i -x -F "$w" "$f.txt" || { echo "FAIL $f.txt: no \"$w\" head over the item"; bad="$bad prompt-$L-$how-head"; }
    for w in "$(words "$L" mobile.inbox.clear)" "$(words "$L" mobile.inbox.clear.note)"; do grep -n -x -F "$w" "$f.txt" && { echo "FAIL $f.txt: the list says \"$w\" over the item"; bad="$bad prompt-$L-$how-clear"; }; done
    grep -qx 'hub-a' "$f.txt" && ! grep -q '10\.0\.2\.2:' "$f.txt" || bad="$bad prompt-$L-header"
    n=$(grep -c -x 1 "$f.txt"); [ "$n" -ge 2 ] || { echo "FAIL $f.txt: the item is not counted (the Focus pane's 1 and the section's 1: $n found)"; bad="$bad prompt-$L-$how-count"; }
    clean "$f" "$mid" || bad="$bad prompt-$L-$how-before-raw"
    if [ "$how" = allow ]; then btn=$allow; else btn=$skip; fi
    xy=$(ui find "$btn" exact) && tap $xy
    for _ in $(seq 15); do ui has "$hint" exact || { gone=1; break; }; done   # the item leaves with the hub's answer (each look takes a second or two)
    f="$OUT/android-prompt-$L-$how-2-after"; sleep 1.5; pic "$f"; echo "shot $f.png"
    [ -n "$gone" ] || { echo "FAIL prompt $L $how: the item is still drawn after \"$btn\""; failed="$failed prompt-$L-$how"; }
    for w in "$sentence" "$allow" "$skip" "$hint"; do grep -n -x -F "$w" "$f.txt" && { echo "FAIL $f.txt: still holds \"$w\""; bad="$bad prompt-$L-$how-after"; }; done
    clean "$f" "$mid" || bad="$bad prompt-$L-$how-after-raw"
    after=$(hub_prompt); dec=$(prompt_py decision "$W/A" "$mid")
    { echo "pressed: \"$btn\" ($L)"; echo "after: hello.secondMachinePrompt = $after"; echo "after: prompt.second_machine.get = $(hub_rpc prompt.second_machine.get)"
      echo "after: hub A's log, bot.tools.$mid = $dec"; } >> "$h"
    [ "$after" = null ] || { echo "FAIL prompt $L $how: hub A still offers the prompt"; failed="$failed prompt-$L-$how-hub"; }
    [ "$dec" = "$want_dec" ] || { echo "FAIL prompt $L $how: hub A's log says \"$dec\", not $want_dec"; failed="$failed prompt-$L-$how-decision"; }
    cat "$h"
  else
    miss "the list does not draw the prompt ($L; hub A's hello: $p)"
  fi
  [ "$L" = ja ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  cp "$W/A.log" "$OUT/android-prompt-$L-$how.hub-a.log" 2>/dev/null
  stop_rig
}

# The Cloud VM's price before it is made (state `cost`): Settings > Machines on a hub with no hosting account (the rig's `awake1`). The row
# "New always-on Cloud VM" carries a `costCard` when the hub prices it; the app draws under it two quiet lines (what it is and costs; who
# bills) and no button of its own. What the hub sent is kept beside the pictures, and the card's lines are what the catalog makes of it.
#   android-cost.rows.json            the rows of hub A's machines.page that carry a costCard, as sent ([] when it sends none: then no card is
#                                     expected, and the picture shows the row without one)
#   android-cost-<lang>-machines.png  Settings > Machines at that row
cost() {
  local L f rows want label l1 l2 chip langchip=Language n
  rm -f "$OUT"/android-cost*
  rig awake1 || return 1
  hub_rpc machines.page | prompt_py costrows > "$OUT/android-cost.rows.json"
  rows=$(cat "$OUT/android-cost.rows.json"); n=$(printf '%s\n' "$rows" | python3 -I -c 'import json,sys; print(len(json.load(sys.stdin)))' 2>/dev/null)
  echo "cost: hub A's machines.page has ${n:-0} row(s) with a costCard (android-cost.rows.json)"
  for L in en ja; do
    f="$OUT/android-cost-$L-machines"
    if [ "$L" = ja ]; then lang "Language" "日本語" || { miss "the language did not switch"; break; }; langchip="言語"; fi
    if [ "$L" = ja ]; then chip="マシン"; else chip="Machines"; fi   # the index chip: the section's title (android.machines.head) as the index writes it
    label=$(words "$L" android.hub.setup.cloud.new)
    want=$(printf '%s\n' "$rows" | prompt_py cost "$L"); l1=$(printf '%s\n' "$want" | sed -n 2p); l2=$(printf '%s\n' "$want" | sed -n 3p)
    if settings "$chip"; then
      # down to the row and what stands under it (the card, then the next row)
      for _ in 1 2 3 4 5 6 7 8 9 10; do ui has "${l2:-$label}" exact && break; $A input swipe 540 1500 540 1150 600; sleep 1.2; done
      $A input swipe 540 1500 540 1300 600; sleep 1.5
      pic "$f"; echo "shot $f.png"
      if [ "${n:-0}" -gt 0 ]; then
        for w in "$l1" "$l2"; do grep -q -x -F "$w" "$f.txt" || { echo "FAIL $f.txt: the card's line \"$w\" is not drawn"; bad="$bad cost-$L"; }; done
      fi
      # the card adds no button: the catalog's own words for the card's presses are nowhere
      for w in "$(words "$L" onboard.cloud.cost.confirm)"; do grep -n -x -F "$w" "$f.txt" && { echo "FAIL $f.txt: the card drew a button of its own"; bad="$bad cost-$L-button"; }; done
      clean "$f" || bad="$bad cost-$L-raw"
    else
      miss "Settings has no \"$chip\" section ($L)"
    fi
  done
  [ "$langchip" = "言語" ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  stop_rig
}

# One button for one move (state `onemove`): the home is on hub-b (the rig's `awake2`), so hub A's presence offers `move_here` and its Machines
# rows offer the same move (`machine-home`). Settings draws one: the Machines row's; the presence's own ("Move Bub to this computer") is not drawn.
#   android-onemove-<lang>-settings.png   Settings > Home machine and the Machines rows under it
#   android-onemove.hub.txt               what hub A offers: the presence's actions, and the Machines rows' buttons
onemove() {
  local L f chip langchip=Language own back n
  rm -f "$OUT"/android-onemove*
  rig awake2 || return 1
  { echo "presence: $(hub_says)"; echo "machines.page buttons:"; hub_rpc machines.page | python3 -I -c 'import json,sys
for r in json.load(sys.stdin).get("rows", []):
    for b in r.get("buttons", []): print("  %s | %s | action=%s" % (r.get("label"), b.get("label"), b.get("action")))'; } > "$OUT/android-onemove.hub.txt"
  cat "$OUT/android-onemove.hub.txt"
  for L in en ja; do
    f="$OUT/android-onemove-$L-settings"
    if [ "$L" = ja ]; then lang "Language" "日本語" || { miss "the language did not switch"; break; }; langchip="言語"; chip="ホームマシン"; else chip="Home machine"; fi
    own=$(words "$L" presence.act.move.here); back=$(words "$L" android.hub.setup.uber.back)
    if settings "$chip"; then
      for _ in 1 2 3 4 5 6; do ui has "$back" exact && break; $A input swipe 540 1500 540 1300 600; sleep 1.2; done
      sleep 1.5; pic "$f"; echo "shot $f.png"
      n=$(grep -c -x -F "$back" "$f.txt")
      [ "$n" = 1 ] || { echo "FAIL $f.txt: \"$back\" is drawn $n times, not once"; bad="$bad onemove-$L"; }
      grep -n -x -F "$own" "$f.txt" && { echo "FAIL $f.txt: the same move is offered twice (\"$own\" beside \"$back\")"; bad="$bad onemove-$L-twice"; }
      clean "$f" || bad="$bad onemove-$L-raw"
    else
      miss "Settings has no Home machine section ($L)"
    fi
  done
  [ "$langchip" = "言語" ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  stop_rig
}

# Whether the bot may run builds and tools on a paired machine, where the prompt's hint says it can be changed (state `tools`): Settings >
# Machines. The rig holds `prompt` (Bub lives on hub-a, hub-b was just paired); the prompt is answered Allow on hub A's side
# (`prompt.second_machine.act`, what the app's own Allow sends: state `prompt`), and from then on hub A's `machines.page` carries under hub-b's
# row a `sub` row: the sentence with the two names, a note, and one button for the other answer. The app draws it set in under the machine's
# row; its button is pressed twice (Stop allowing, then Allow), and hub A is asked before and after each press: the row as `machines.page`
# sends it, its hello's `secondMachinePrompt` (null throughout: stopping here does not ask again), and its own log's `bot.tools.<machine>`.
# One rig for both languages (the second press puts back what the first changed).
#   android-tools-<lang>-0-setup.png          the set-up list for the paired machine above it, with its lead sentence
#   android-tools-<lang>-1-allowed.png        the row saying the bot may, with "Stop allowing"
#   android-tools-<lang>-2-stopped.png        after that press: the bot may not, with "Allow"
#   android-tools-<lang>-3-allowed-again.png  after that press
#   android-tools-<lang>.hub.txt              what hub A said before and after each press
tools_row() { hub_rpc machines.page | prompt_py toolsrow 2>/dev/null; }
# one picture of the row as hub A has it now: tools_look LANG N-NAME WANT_ACTION MID; sets the caller's `btn` (the button's words); 1 when the row is not drawn
tools_look() {
  local L=$1 f="$OUT/android-tools-$1-$2" want=$3 mid=$4 row says label note name act w mb lb bb nb ok= other i
  for _ in $(seq 20); do row=$(tools_row); case "$row" in *"\"$want\""*) ok=1; break ;; esac; sleep 0.5; done
  says=$(printf '%s\n' "$row" | prompt_py tools "$L" 2>/dev/null)
  label=$(printf '%s\n' "$says" | sed -n 1p); note=$(printf '%s\n' "$says" | sed -n 2p); btn=$(printf '%s\n' "$says" | sed -n 3p); act=$(printf '%s\n' "$says" | sed -n 4p); name=$(printf '%s\n' "$says" | sed -n 6p)
  { echo "$2: machines.page row = $row"; echo "$2: hello.secondMachinePrompt = $(hub_prompt)"; echo "$2: prompt.second_machine.get = $(hub_rpc prompt.second_machine.get)"
    echo "$2: hub A's log, bot.tools.$mid = $(prompt_py decision "$W/A" "$mid")"; } >> "$OUT/android-tools-$L.hub.txt"
  [ -n "$ok" ] && [ "$act" = "$want" ] || { echo "FAIL tools $L $2: hub A's machines.page has no row with $want: $row"; failed="$failed tools-$L-$2-hub"; return 1; }
  case "$row" in *'"sub": true'*) ;; *) echo "FAIL tools $L $2: hub A's row is not a sub row"; failed="$failed tools-$L-$2-sub" ;; esac
  # the whole row on screen with its machine's row over it: the sentence, the note, the button, and the machine's name above them
  # (the machine's name brought to the upper half, so the row under it is clear of the screen's lower edge)
  ok=
  for i in $(seq 14); do
    if ui has "$label" exact && ui has "$btn" exact && mb=($(ui bounds "$name" exact)) && [ -n "${mb[1]:-}" ]; then
      if [ "${mb[1]}" -gt 1000 ]; then $A input swipe 540 1700 540 $(( 1700 - (mb[1] - 700) )) 2500; sleep 1.5; continue; fi
      ok=1; break
    fi
    # slow drags (no fling): down the page to the row, or back up when the machine's name went off the top
    if ui has "$label" exact && ! ui has "$name" exact; then $A input swipe 540 1000 540 1300 2000; else $A input swipe 540 1500 540 1200 2000; fi; sleep 1.2
  done
  sleep 1.5; pic "$f"; echo "shot $f.png"
  [ -n "$ok" ] || { echo "FAIL $f.txt: the row is not drawn whole under its machine (\"$name\", \"$label\", \"$btn\")"; failed="$failed tools-$L-$2"; return 1; }
  for w in "$label" "$note" "$btn"; do grep -q -x -F "$w" "$f.txt" || { echo "FAIL $f.txt: the row does not hold \"$w\""; bad="$bad tools-$L-$2"; }; done
  [ "$(grep -c -x -F "$btn" "$f.txt")" = 1 ] || { echo "FAIL $f.txt: \"$btn\" is not drawn exactly once"; bad="$bad tools-$L-$2-button"; }
  # the other answer's sentence and button are gone
  if [ "$want" = machine-tools-stop ]; then other="cannot.run.builds.and.tools"; else other="can.run.builds.and.tools"; fi
  w=$(words "$L" "android.hub.tools.$other" | sed "s/{name}/$name/")
  grep -n -x -F "$w" "$f.txt" && { echo "FAIL $f.txt: still holds the other answer \"$w\""; bad="$bad tools-$L-$2-other"; }
  # in the texts' order: the machine's name, then the sentence, its note, its button; on screen: the sentence under the name and set in from it,
  # the button inside the screen
  w=$(grep -n -x -F -e "$name" -e "$label" -e "$note" -e "$btn" "$f.txt" | cut -d: -f2- | tr '\n' '|')
  [ "$w" = "$name|$label|$note|$btn|" ] || { echo "FAIL $f.txt: not in the order machine, sentence, note, button: $w"; bad="$bad tools-$L-$2-order"; }
  mb=($(ui bounds "$name" exact)); lb=($(ui bounds "$label" exact)); nb=($(ui bounds "$note" exact)); bb=($(ui bounds "$btn" exact))
  echo "$2: on screen (l t r b): machine \"$name\" ${mb[*]} | sentence ${lb[*]} | note ${nb[*]} | button ${bb[*]}" | tee -a "$OUT/android-tools-$L.hub.txt"
  [ "${lb[1]:-0}" -gt "${mb[1]:-9999}" ] && [ "${lb[0]:-0}" -gt "${mb[0]:-9999}" ] && [ "${nb[0]:-0}" = "${lb[0]:-1}" ] || { echo "FAIL tools $L $2: the row is not set in under its machine's row"; bad="$bad tools-$L-$2-sub"; }
  [ "${bb[3]:-9999}" -lt 2200 ] && [ "${mb[1]:-0}" -gt 250 ] || { echo "FAIL tools $L $2: the row or its machine is at the screen's edge"; bad="$bad tools-$L-$2-cut"; }
  # in another language the row has no English left: nothing in Latin letters but the two names
  if [ "$L" != en ]; then
    w=$(printf '%s\n%s\n%s\n' "$label" "$note" "$btn" | sed "s/Bub//g; s/$name//g" | grep -o '[A-Za-z][A-Za-z]*' | tr '\n' ' ')
    [ -z "$w" ] || { echo "FAIL tools $L $2: English left in the row: $w"; bad="$bad tools-$L-$2-english"; }
    grep -n -E 'builds and tools|Allowed|Not allowed|^Allow$|^Stop allowing$' "$f.txt" && { echo "FAIL $f.txt: the hub's English is drawn"; bad="$bad tools-$L-$2-english"; }
  fi
  clean "$f" "$mid" || bad="$bad tools-$L-$2-raw"
  grep -n -E 'android\.hub|machine-tools' "$f.txt" && { echo "FAIL $f.txt: a raw key or an action's id"; bad="$bad tools-$L-$2-raw"; }
  return 0
}
# The set-up list's lead sentence for the paired machine ("<machine> is a computer of yours. Two steps ..."), as Settings > Machines stands
# before the row is scrolled to: android-tools-<lang>-0-setup.png. The sentence whole, in the app's language, is asked of the screen's texts.
tools_setup() {   # tools_setup LANG
  local L=$1 f="$OUT/android-tools-$1-0-setup" w
  w=$(words "$L" android.hub.setup.setup.note | sed "s/{name}/hub-b/")
  for _ in 1 2 3 4 5 6; do ui has "$w" exact && break; $A input swipe 540 1500 540 1200 2000; sleep 1.2; done
  sleep 1; pic "$f"; echo "shot $f.png"
  grep -q -x -F "$w" "$f.txt" || { echo "FAIL $f.txt: the set-up sentence is not drawn: \"$w\""; bad="$bad tools-$L-0-setup"; }
  clean "$f" || bad="$bad tools-$L-0-setup-raw"
  grep -n -E 'android\.hub|machine-tools' "$f.txt" && { echo "FAIL $f.txt: a raw key or an action's id"; bad="$bad tools-$L-0-setup-raw"; }
}
tools() {
  local L f chip langchip=Language p mid btn xy dec
  rm -f "$OUT"/android-tools*
  rig prompt || return 1
  p=$(hub_prompt); mid=$(printf '%s\n' "$p" | python3 -I -c 'import json,sys; print((json.load(sys.stdin) or {}).get("target_mid", ""))' 2>/dev/null)
  [ -n "$mid" ] || { miss "hub A offers no second-machine prompt to answer (its hello: $p)"; unpair; stop_rig; return 1; }
  echo "tools: the prompt answered Allow on hub A: $(hub_rpc prompt.second_machine.act "{\"mid\":\"$mid\",\"action\":\"allow_tools\"}")" | tee "$OUT/android-tools.hub.txt"
  for L in en ja; do
    : > "$OUT/android-tools-$L.hub.txt"
    if [ "$L" = ja ]; then lang "Language" "日本語" || { miss "the language did not switch"; break; }; langchip="言語"; chip="マシン"; else chip="Machines"; fi
    if ! settings "$chip"; then miss "Settings has no \"$chip\" section ($L)"; continue; fi
    tools_setup "$L"
    tools_look "$L" 1-allowed machine-tools-stop "$mid" || continue
    xy=$(ui find "$btn" exact) && tap $xy
    echo "pressed: \"$btn\" ($L)" >> "$OUT/android-tools-$L.hub.txt"
    tools_look "$L" 2-stopped machine-tools-allow "$mid" || continue
    dec=$(prompt_py decision "$W/A" "$mid"); [ "$dec" = skip ] || { echo "FAIL tools $L: after \"Stop allowing\" hub A's log says \"$dec\", not skip"; failed="$failed tools-$L-stop"; }
    p=$(hub_prompt); [ "$p" = null ] || { echo "FAIL tools $L: hub A offers the prompt again after \"Stop allowing\": $p"; failed="$failed tools-$L-asked-again"; }
    xy=$(ui find "$btn" exact) && tap $xy
    echo "pressed: \"$btn\" ($L)" >> "$OUT/android-tools-$L.hub.txt"
    tools_look "$L" 3-allowed-again machine-tools-stop "$mid" || continue
    dec=$(prompt_py decision "$W/A" "$mid"); [ "$dec" = allow ] || { echo "FAIL tools $L: after \"Allow\" hub A's log says \"$dec\", not allow"; failed="$failed tools-$L-allow"; }
    p=$(hub_prompt); [ "$p" = null ] || { echo "FAIL tools $L: hub A offers the prompt again after \"Allow\": $p"; failed="$failed tools-$L-asked-again"; }
    cat "$OUT/android-tools-$L.hub.txt"
  done
  [ "$langchip" = "言語" ] && { lang "言語" "English" || echo "warn: the language did not go back to English"; }
  home "No projects yet" >/dev/null; unpair
  cp "$W/A.log" "$OUT/android-tools.hub-a.log" 2>/dev/null
  stop_rig
}

# Ask the data/1 rig for live evidence. The first JSON line contains pairing
# credentials and stays in the temporary rig directory.
m3b_query() {
  local count line
  count=$(grep -c '^{' "$W/rig.out")
  printf '%s\n' "$*" >&9
  for _ in $(seq 600); do
    if [ "$(grep -c '^{' "$W/rig.out")" -gt "$count" ]; then
      line=$(grep '^{' "$W/rig.out" | tail -1)
      printf '%s\n' "$line"
      ! printf '%s\n' "$line" | grep -q '"error":'
      return
    fi
    kill -0 "$RIG" 2>/dev/null || return 1
    sleep 0.3
  done
  return 1
}

m3b_capture() {
  local f="$OUT/android-$state-$1-$2"
  pic "$f"
  clean "$f" && ! grep -n -E '(delivery|memory\.conflict)\.[a-z]' "$f.txt" || bad="$bad $state-$1-$2-text"
  shift 2
  for expected in "$@"; do
    grep -qxF "$expected" "$f.txt" || { echo "FAIL $f.txt: missing $expected"; bad="$bad $f"; }
  done
}

m3b_send() {
  local p
  p=$(ui edit) || return 1
  tap $p
  sleep 1
  $A input text "${2// /%s}" || return 1
  want "$2" exact && tapt "$(words "$1" composer.send)"
}

delivery_looks() {
  local l=$1 thread before remove edit wait failed text delivered big log
  log="$OUT/android-delivery-$l.hub.jsonl"
  before="$OUT/android-delivery-$l-before.txt"
  : > "$log"
  thread=$(grep '^{' "$W/rig.out" | head -1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["thread"])')
  [ -n "$thread" ] || return 1
  remove=$(words "$l" delivery.action.remove); edit=$(words "$l" delivery.action.edit)
  wait=$(words "$l" delivery.home.asleep | sed 's/{machine}/hub-b/g;s/{bot}/Bub/g')
  failed=$(words "$l" delivery.failed.too.large | sed 's/{bot}/Bub/g')
  text=PCB; delivered=DFM; big=BOM
  $A "am start -n $ACT -d 'bpgpui://thread/$thread'" >/dev/null 2>&1
  sleep 3
  m3b_query sleep >> "$log" || return 1
  m3b_query queue >> "$log" || return 1
  m3b_send "$l" "$text" && want "$wait" exact || return 1
  m3b_query queue >> "$log" || return 1
  m3b_capture "$l" before "$wait" "$text" "$edit" "$remove"
  for label in "$edit" "$remove" "$text"; do
    [ "$(grep -cxF "$label" "$before")" = 1 ] || bad="$bad delivery-$l-duplicate"
  done
  tapt "$remove" || return 1
  m3b_query queue >> "$log" || return 1
  m3b_capture "$l" removed
  grep -qxF -e "$wait" -e "$text" "$OUT/android-delivery-$l-removed.txt" && bad="$bad delivery-$l-remains"
  m3b_query queue >> "$log" || return 1
  m3b_send "$l" "$delivered" && want "$wait" exact || return 1
  m3b_query queue >> "$log" || return 1
  m3b_capture "$l" awaiting-home "$wait" "$delivered"
  m3b_query wake "$delivered" >> "$log" || return 1
  want "$delivered" exact || return 1
  sleep 3
  m3b_capture "$l" delivered "$delivered"
  grep -qxF "$wait" "$OUT/android-delivery-$l-delivered.txt" && bad="$bad delivery-$l-still-waiting"
  m3b_query big "$big" >> "$log" || return 1
  want "$failed" exact || return 1
  m3b_capture "$l" too-large "$failed" "$big" "$edit" "$remove"
}

conflict_looks() {
  local l=$1 log="$OUT/android-conflict-$1.hub.jsonl" keep other head clear
  keep=$(words "$l" memory.conflict.keep | sed 's/{machine}/hub-a/g')
  other=$(words "$l" memory.conflict.keep | sed 's/{machine}/hub-b/g')
  head=$(words "$l" sidebar.sections.needs)
  [ "$l" != en ] || head=${head^^}
  m3b_query before > "$log" || return 1
  want "$keep" exact || return 1
  m3b_capture "$l" before "$keep" "$other" "$head" "0.12 mm" "0.15 mm"
  [ "$(grep -cx 1 "$OUT/android-conflict-$l-before.txt")" -ge 2 ] || bad="$bad conflict-$l-counts"
  if [ "${M3B_CONFLICT_REMOTE:-0}" = 1 ]; then
    m3b_query resolve >> "$log" || return 1
  else
    tapt "$keep" || return 1
    m3b_query after >> "$log" || return 1
  fi
  python3 - "$log" <<'CHECK' || return 1
import json, sys
with open(sys.argv[1], encoding="utf8") as f:
    before, after = [json.loads(line)["reply"] for line in f]
assert before["helloUid"] == before["promoted"]["result"]["uid"] != "uber"
assert before["helloConflicts"] == before["promoted"]["result"]["conflicts"]
assert before["helloConflicts"]
assert not after["promoted"]["result"]["conflicts"]
event = json.loads(after["resolutionEvent"]["op"])
assert event["resolve"] is True and event["value"] == "0.12 mm"
CHECK
  clear=$(words "$l" mobile.inbox.clear)
  want "$clear" exact || return 1
  m3b_capture "$l" resolved "$clear"
  if grep -qxF "$keep" "$OUT/android-conflict-$l-resolved.txt" ||
     grep -qx 1 "$OUT/android-conflict-$l-resolved.txt"; then
    bad="$bad conflict-$l-remains"
  fi
}

policy_looks() {
  local l=$1 task longer title revoke confirm prefs log lead session scope
  task=$(words "$l" task.predispatch.statement | sed 's/{machine}/Lab Mac/g;s@{project}@acme/psu@g')
  longer=$(words "$l" approval.action.allow.longer)
  lead=$(words "$l" approval.action.longer.tool | sed 's/{tool}/Bash/g')
  session=$(words "$l" approval.action.session.tool | sed 's/{tool}/Bash/g')
  title=$(words "$l" approval.grants.head)
  revoke=$(words "$l" approval.grants.revoke)
  confirm=$(words "$l" approval.grants.confirm)
  prefs=$(words "$l" approval.grants.note)
  log="$OUT/android-policy-$l.hub.jsonl"
  $A "am start -n $ACT -d bpgpui://thread/t-bub" >/dev/null 2>&1
  want "$task" exact && want "$longer" exact || return 1
  m3b_capture "$l" before "$task" "$longer" "$lead" "$session"
  m3b_query before > "$log" || return 1
  tapt "$longer" || return 1
  local preset
  preset=$(texts | awk -v template="$(words "$l" approval.action.allow.until)" '
    BEGIN { split(template, parts, /\{until\}/) }
    index($0, parts[1]) == 1 && (parts[2] == "" || index($0, parts[2]) > 0) { print; exit }
  ')
  [ -n "$preset" ] && tapt "$preset" || return 1
  m3b_query allowed >> "$log" || return 1
  settings "$title" && want "$prefs" exact && want "$revoke" exact || return 1
  scope=$(words "$l" approval.grants.thread.named | sed 's/{thread}/Bub/g')
  m3b_capture "$l" granted "$prefs" "$revoke" "$scope"
  tapt "$revoke" && want "$confirm" exact || return 1
  m3b_capture "$l" confirm "$confirm"
  m3b_query confirm >> "$log" || return 1
  tapt "$confirm" && want "$(words "$l" approval.grants.revoked)" exact || return 1
  m3b_capture "$l" revoked "$(words "$l" approval.grants.revoked)"
  m3b_query revoked >> "$log" || return 1
  python3 - "$log" <<'CHECK' || return 1
import json, sys
with open(sys.argv[1], encoding="utf8") as f:
    before, allowed, confirm, revoked = [json.loads(line)["reply"] for line in f]
assert len(before["cards"]) == 1 and before["cards"][0]["status"] == "pending"
assert before["tasks"][0]["state"] == "reserved"
assert not allowed["cards"] and allowed["grants"][0]["scope"] == "until_time"
assert allowed["grants"][0]["status"] == confirm["grants"][0]["status"] == "active"
assert revoked["grants"][0]["status"] == "revoked"
CHECK
}

m3b_looks() {
  local l mark
  for l in ${M3B_LANGS:-en ja}; do
    rig "$state" || continue
    if [ "$l" = ja ]; then
      mark="プロジェクトはまだありません"
      [ "$state" != policy ] || mark=$(words ja sidebar.add.project)
      lang "Language" "日本語" && home "$mark" || miss "language switch failed"
    fi
    if [ "$state" = delivery ]; then
      delivery_looks "$l" || miss "delivery proof stopped ($l)"
    elif [ "$state" = policy ]; then
      policy_looks "$l" || miss "policy proof stopped ($l)"
    else
      conflict_looks "$l" || miss "conflict proof stopped ($l)"
    fi
    if [ "$l" = ja ]; then lang "言語" "English"; fi
    unpair
    stop_rig
  done
}

for state in $STATES; do
  if [ "$state" = delivery ] || [ "$state" = conflict ] || [ "$state" = policy ]; then m3b_looks; continue; fi
  if [ "$state" = prompt ]; then for how in ${PROMPT_HOW:-allow skip}; do for l in ${PROMPT_LANGS:-en ja}; do ask "$l" "$how"; done; done; continue; fi
  if [ "$state" = cost ]; then cost; continue; fi
  if [ "$state" = onemove ]; then onemove; continue; fi
  if [ "$state" = tools ]; then tools; continue; fi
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
