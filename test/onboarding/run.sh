#!/bin/bash
# First run from a blank home, in a private window: Xvfb + i3, a temp HOME, stand-in agents, real clicks and keys. Nothing here touches the person's screen, home or sign-ins.
#   test/onboarding/run.sh BIN_DIR ASSETS_DIR OUT_DIR [XVFB]      BIN_DIR holds backplane-hub and backplane-gpui side by side
# DISP (:243) and PORT (a free one) pick the display and the hub's port. Screenshots land in OUT_DIR/shots. Prints PASS/FAIL lines; exit 1 on any FAIL.
# Temp files stay under OUT_DIR/rig, on the same disk as OUT_DIR: /tmp is a shared tmpfs with a quota.
set -u
BIN=$1; ASSETS=$2; OUT=$3; XVFB_ARG=${4:-}; D=$(cd "$(dirname "$0")" && pwd)
export DISPLAY=${DISP:-:243}
# a port nobody holds (other lanes run hubs and servers on this machine); PORT overrides
PORT=${PORT:-$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')}
R=$OUT/rig; rm -rf "$R"; mkdir -p "$R/home" "$R/home2" "$R/run" "$R/agents" "$R/noagents" "$OUT/shots"; chmod 700 "$R/run"
fails=0; pids=(); client=; hub_pid=
cleanup() {
  [ -n "$client" ] && kill "$client" 2>/dev/null || true
  [ -n "$hub_pid" ] && kill "$hub_pid" 2>/dev/null || true
  [ -f "$R/home/.backplane/hub/hub.lock" ] && kill "$(cut -d' ' -f1 "$R/home/.backplane/hub/hub.lock")" 2>/dev/null || true
  [ -f "$R/home2/.backplane/hub/hub.lock" ] && kill "$(cut -d' ' -f1 "$R/home2/.backplane/hub/hub.lock")" 2>/dev/null || true
  kill "${pids[@]}" 2>/dev/null || true
}
trap cleanup EXIT
ok() { echo "PASS $1"; }; bad() { echo "FAIL $1"; fails=$((fails+1)); }
HOME_DIR=$R/home; HUB_HOME=$HOME_DIR/.backplane/hub
HOME_DIR2=$R/home2; HUB_HOME2=$HOME_DIR2/.backplane/hub
case "$(realpath -m "$HOME_DIR")" in "$HOME"/.backplane*|"$HOME") echo "refused: not a temp home"; exit 2;; esac

# Auto-detect Xvfb (argument, XVFB_ROOT, ~/.local/xvfb-root, ~/.cache/xvfb-root, or PATH)
XVFB_ROOT_FOUND=""
XVFB_BIN=""
if [ -n "$XVFB_ARG" ] && [ -x "$XVFB_ARG" ]; then
  XVFB_BIN=$XVFB_ARG
else
  for cand in "${XVFB_ROOT:-}" "$HOME/.local/xvfb-root" "$HOME/.cache/xvfb-root" "/tmp/xvfb-root"; do
    if [ -n "$cand" ] && [ -x "$cand/usr/bin/Xvfb" ]; then
      XVFB_ROOT_FOUND=$cand
      XVFB_BIN="$cand/usr/bin/Xvfb"
      break
    fi
  done
  if [ -z "$XVFB_BIN" ]; then
    XVFB_BIN=$(command -v Xvfb 2>/dev/null || true)
  fi
fi
if [ -z "$XVFB_BIN" ]; then
  echo "FAIL no Xvfb binary found (set XVFB_ROOT or pass arg 4)"
  exit 1
fi

# stand-ins: each answers only what setup asks. They are the only agents/tools this run can find.
cat > "$R/agents/claude" <<'EOF'
#!/bin/sh
case "$1 $2" in
  "--version "*) echo "2.1.300 (Claude Code)";;
  "auth status") echo '{"loggedIn":true,"email":"alex@example.com","authMethod":"claude.ai"}';;
  *) exit 0;;
esac
EOF
cat > "$R/agents/codex" <<'EOF'
#!/bin/sh
case "$1 $2" in
  "--version "*) echo "codex-cli 0.200.0";;
  "login status") echo "Logged in using ChatGPT";;
  *) exit 0;;
esac
EOF
cat > "$R/agents/freecadcmd" <<'EOF'
#!/bin/sh
echo "FreeCAD 1.0.2 Revision: 39319 (Git)"
EOF
cat > "$R/agents/tsci" <<'EOF'
#!/bin/sh
echo "0.1.99"
EOF
chmod +x "$R/agents/"*

if [ -n "$XVFB_ROOT_FOUND" ]; then
  LD_LIBRARY_PATH="$XVFB_ROOT_FOUND/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    "$XVFB_BIN" "$DISPLAY" -screen 0 1600x1000x24 -nolisten tcp -xkbdir /usr/share/X11/xkb >"$R/xvfb.log" 2>&1 &
else
  "$XVFB_BIN" "$DISPLAY" -screen 0 1600x1000x24 -nolisten tcp >"$R/xvfb.log" 2>&1 &
fi
pids+=($!); sleep 2
printf 'ipc-socket %s/i3.sock\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\n' "$R" >"$R/i3.conf"
env -u I3SOCK -u DBUS_SESSION_BUS_ADDRESS XDG_RUNTIME_DIR="$R/run" i3 -c "$R/i3.conf" >"$R/i3.log" 2>&1 & pids+=($!); sleep 1

launch() { # launch HOME_TARGET AGENTS LOGFILE [extra env...]
  local hdir=$1 agents=$2 logfile=$3; shift 3
  env -i HOME="$hdir" XDG_CONFIG_HOME="$hdir/.config" XDG_RUNTIME_DIR="$R/run" DISPLAY="$DISPLAY" PATH="$agents:/usr/bin:/bin" TMPDIR="$R" \
    BACKPLANE_AGENTS="$agents" BACKPLANE_NO_TAILSCALE=1 BACKPLANE_PORT="$PORT" BACKPLANE_NO_UPDATE=1 BACKPLANE_ORDER_SERVER=http://127.0.0.1:9 BACKPLANE_PEERS= \
    BACKPLANE_GPUI_ASSETS="$ASSETS" BACKPLANE_GPUI_RECTS=1 LP_NUM_THREADS=2 VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json "$@" "$BIN/backplane-gpui" >>"$logfile" 2>&1 &
  client=$!
}
X() { python3 "$D/../bub-send/xdo.py" "$@"; }
shot() { import -window root "$OUT/shots/$1.png"; }
setting_in() { # setting_in HUB_HOME KEY
  cat "$1/events.jsonl" 2>/dev/null | python3 -c "
import sys,json
v=''
for l in sys.stdin:
    try: e=json.loads(l)
    except Exception: continue
    if e.get('\$')=='SettingSet' and e.get('key')=='$2': v=e.get('value','')
print(v)"
}
has_event() { # has_event HUB_HOME KIND
  cat "$1/events.jsonl" 2>/dev/null | python3 -c "
import sys,json
want='$2'
for l in sys.stdin:
    try: e=json.loads(l)
    except Exception: continue
    if e.get('\$')==want: sys.exit(0)
sys.exit(1)"
}
wait_for() { local n=0; until eval "$1"; do sleep 0.5; n=$((n+1)); [ $n -gt ${2:-60} ] && return 1; done; return 0; }
hub_port_of() { local p; p=$(cut -d' ' -f2 "$1/hub.lock" 2>/dev/null); echo "${p:-$PORT}"; }
hub_up_of() { curl --noproxy "*" -sf -m 3 "http://127.0.0.1:$(hub_port_of "$1")/hello" >/dev/null; }
pos_in() { python3 "$D/pos.py" "$1" "$2"; }

# =====================================================================
# PHASE A: Blank / 0-agent gated state (Continue MUST be blocked)
# =====================================================================
[ ! -e "$HUB_HOME" ] && ok "blank home does not exist before first launch" || bad "home existed before first launch"
launch "$HOME_DIR" "$R/noagents" "$R/win1.log" BACKPLANE_KICAD_CLI=/nonexistent/kicad-cli
sleep 6; shot 00-choose-home
hub_up_of "$HUB_HOME" && bad "hub started before home chosen" || ok "no hub runs until home chosen"

X click $(pos_in "$R/win1.log" first-use)
wait_for 'hub_up_of "$HUB_HOME"' 120 && ok "Use this folder started hub (phase A)" || bad "phase A hub did not start"
hub_pid=$(cut -d' ' -f1 "$HUB_HOME/hub.lock" 2>/dev/null || true)
wait_for '[ -n "$(setting_in "$HUB_HOME" onboard.checks)" ]' 80 && ok "phase A checks ran" || bad "phase A checks missing"
sleep 2; shot 01-step1-gated-dark

# Verify hard Continue gate: pressing Return must NOT advance past setup when 0 agents are set up
X key Return; sleep 1.5
st_after=$(setting_in "$HUB_HOME" onboard.step)
if [ "$st_after" = "project" ] || [ "$st_after" = "bots" ]; then
  bad "Continue gate bypassed on 0 agents (step=$st_after)"
else
  ok "Continue gate blocks advancing with 0 configured agents (step=${st_after:-setup})"
fi

# Stop phase A cleanly
kill "$client" 2>/dev/null || true; wait "$client" 2>/dev/null || true; client=
[ -n "$hub_pid" ] && kill "$hub_pid" 2>/dev/null || true; hub_pid=
sleep 1

# =====================================================================
# PHASE B: Configured agents + hardware tools + star + 3-step progression
# =====================================================================
PORT2=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
PORT=$PORT2
launch "$HOME_DIR2" "$R/agents" "$R/win2.log" BACKPLANE_FREECAD="$R/agents/freecadcmd" BACKPLANE_KICAD_CLI=/nonexistent/kicad-cli
sleep 6
X click $(pos_in "$R/win2.log" first-use)
wait_for 'hub_up_of "$HUB_HOME2"' 120 && ok "phase B hub started" || bad "phase B hub did not start"
hub_pid=$(cut -d' ' -f1 "$HUB_HOME2/hub.lock" 2>/dev/null || true)
wait_for '[ -n "$(setting_in "$HUB_HOME2" onboard.checks)" ]' 80 && ok "phase B checks ran" || bad "phase B checks missing"
sleep 2; shot 02-step1-configured-dark

# Advance Step 1 (setup) -> Step 2 (project)
X key Return; sleep 2
[ "$(setting_in "$HUB_HOME2" onboard.step)" = "project" ] && ok "Step 1 unlocked and advanced to project" || bad "expected step=project, got $(setting_in "$HUB_HOME2" onboard.step)"
shot 03-step2-project-dark

# An example fills the prompt box and names the project
X click $(pos_in "$R/win2.log" setup-example-motor); sleep 1.5
shot 03-step2-example-dark

# Advance Step 2 (project) -> creates project and moves to Step 3 (bots). Enter works from anywhere but the prompt box, where it is a new line
X key Return; sleep 2.5
[ "$(setting_in "$HUB_HOME2" onboard.step)" = "bots" ] && ok "Step 2 advanced to bots" || bad "expected step=bots, got $(setting_in "$HUB_HOME2" onboard.step)"
has_event "$HUB_HOME2" ProjectCreated && ok "Step 2 created a real project in the hub" || bad "no ProjectCreated event after Step 2"
grep -q 'Design a 24 V, 15 A driver' "$HUB_HOME2/events.jsonl" && ok "its first thread starts with the example's prompt" || bad "the example's prompt did not reach the hub"
grep -q 'motor-driver' "$HUB_HOME2/events.jsonl" && ok "the example named the project" || bad "the project is not named after the example"
shot 04-step3-bots-dark

# A colour is on the cat at once; Skip then ends setup with no bot made
X click $(pos_in "$R/win2.log" cat-color-8) move 800 800; sleep 1.2
shot 04-step3-colour-dark
X click $(pos_in "$R/win2.log" setup-later); sleep 3
has_event "$HUB_HOME2" BotSet && bad "Skip for now made a bot" || ok "Skip for now ends setup with no bot"
[ "$(setting_in "$HUB_HOME2" onboard.done)" = "1" ] && ok "Step 3 finished onboarding (onboard.done=1)" || bad "onboard.done=$(setting_in "$HUB_HOME2" onboard.done)"
# Verify the newly created project's thread is the one open in GPUI (not the empty "Pick a thread" screen)
python3 - "$HUB_HOME2/events.jsonl" "$R/win2.log" <<'EOF' && ok "workspace landed inside the new project's thread" || bad "workspace did not open the new project's thread"
import json, re, sys
events_path, log_path = sys.argv[1], sys.argv[2]
proj_ids = set()
thread_ids = set()
for l in open(events_path, errors="replace"):
    try: e = json.loads(l)
    except Exception: continue
    if e.get("$") == "ProjectCreated": proj_ids.add(e.get("id", ""))
    elif e.get("$") == "ThreadCreated" and e.get("project") in proj_ids: thread_ids.add(e.get("id", ""))
assert thread_ids, f"no ThreadCreated for projects {proj_ids}"
opened = None
for l in open(log_path, errors="replace"):
    if '"view_open"' not in l: continue
    m = re.search(r"\{.*\}", l)
    if not m: continue
    try: v = json.loads(m.group(0))
    except Exception: continue
    t = v.get("thread")
    if isinstance(t, str) and t: opened = t.rsplit("|", 1)[-1]
assert opened in thread_ids, f"last view_open thread={opened!r} not in project threads {thread_ids}"
EOF
shot 05-finished-workspace

# The app offers Create Uberbot while there is none: the same cat and colours, and the bot is made with them
X click $(pos_in "$R/win2.log" "ui:Create Uberbot"); sleep 1.5
X click $(pos_in "$R/win2.log" cat-color-5) move 800 800; sleep 1.2
shot 07-create-uberbot-dark
X click $(pos_in "$R/win2.log" form-go); sleep 4
python3 - "$HUB_HOME2/events.jsonl" <<'EOF' && ok "Create Uberbot made the uberbot in the colour picked" || bad "Create Uberbot did not make it"
import json, sys
ev = [json.loads(l) for l in open(sys.argv[1], errors="replace") if l.strip().startswith("{")]
bots = [e for e in ev if e.get("$") == "BotSet"]; uber = [e for e in ev if e.get("$") == "UberSet"]
assert len({b["id"] for b in bots}) == 1 and bots[-1].get("color") == "#6fb3f2" and bots[-1]["name"] == "Assistant", bots
assert uber and uber[-1]["bot"] == bots[-1]["id"], uber
EOF
shot 08-uberbot-created-dark

# Relaunch stays out of the way
kill "$client" 2>/dev/null || true; wait "$client" 2>/dev/null || true; client=
launch "$HOME_DIR2" "$R/agents" "$R/win2.log" BACKPLANE_FREECAD="$R/agents/freecadcmd"
sleep 6; shot 06-second-launch

echo "fails=$fails"
[ "$fails" = 0 ]
