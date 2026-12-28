#!/bin/sh
# The desktop client's sandbox screens, from a real hub with real sandboxes, on a temp home (never the store copy), loopback only, an
# isolated Xvfb display (llvmpipe), its own scope. The agent is test/agents/standin-sandbox.sh, never a model: it really writes in its
# workspace and really tries to write outside, so a refusal in the pictures is the system's own.
#   BP_TMP=<scratch> scripts/desktop-sandbox-shot.sh CLIENT_BIN HUB_BIN OUT_DIR [enforced|blocked|degraded|off]   -> OUT_DIR/gpui-<mode>-<mark>.png, .log
#   enforced (default): Workspace on this machine's mechanism: the thread's shield, its sheet with the refusal, Allow, Settings.
#   degraded: Workspace with no Bubblewrap (Landlock alone).   off: the profile Off.
#   blocked: the hub is pointed at a bwrap that is not there (BACKPLANE_BWRAP), as on a machine without Bubblewrap, with Strict and the
#            network off: Landlock alone cannot close UDP, so the agent is not started, and the thread, the shield and Settings say so.
# XVFB=<Xvfb program> when none is installed (an unpacked xvfb package: XVFB=<dir>/usr/bin/Xvfb). THEME=dark|light.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd); CLIENT=$1; HUB=$2; OUT=$3; MODE=${4:-enforced}
[ -n "${BP_TMP:-}" ] || { echo "set BP_TMP"; exit 2; }
[ -x "$CLIENT" ] && [ -x "$HUB" ] || { echo "no client or hub binary"; exit 2; }
XVFB=${XVFB:-$(command -v Xvfb || true)}; [ -x "$XVFB" ] || { echo "no Xvfb (set XVFB)"; exit 2; }
N=${GPUI_DISP:-73}; DISP=:$N; PORT=${PORT:-3843}
[ ! -e /tmp/.X11-unix/X$N ] || { echo "display $DISP is in use"; exit 2; }
R=$(mktemp -d "$BP_TMP/sbx-desktop.XXXXXX"); mkdir -p "$OUT" "$R/home" "$R/proj" "$R/sensor-node" "$R/bin" "$R/user/.cache" "$R/user/Documents/notes" "$R/user/.ssh" "$R/tmp"
echo '{}' > "$R/proj/amp.kicad_pro"
cp "$ROOT/test/agents/standin-sandbox.sh" "$R/bin/codex"; chmod +x "$R/bin/codex"
for n in claude grok muse; do printf '#!/bin/sh\nexit 1\n' > "$R/bin/$n"; chmod +x "$R/bin/$n"; done
python3 - "$R" "$MODE" <<'PY'
import json,sys,time
R,mode=sys.argv[1],sys.argv[2]; NOW=int(time.time())-30
ev=[{"$":"ProjectCreated","id":"p1","title":"Amp board","root":R+"/proj","at":NOW},{"$":"ProjectCreated","id":"p2","title":"Sensor node","root":R+"/sensor-node","at":NOW},
    {"$":"ThreadCreated","id":"t1","project":"p1","title":"Bias check notes","env":"local","branch":"","worktree":"","provider":"codex","model":"","at":NOW},
    {"$":"SettingSet","key":"sandbox.profile","value":{"blocked":"strict","off":"off"}.get(mode,"workspace"),"at":NOW}]
if mode=="blocked": ev.append({"$":"SettingSet","key":"sandbox.net","value":"off","at":NOW})
open(R+"/home/events.jsonl","w").write("".join(json.dumps(e,separators=(",",":"))+"\n" for e in ev))
say="Keep notes of the bias check in ~/Documents/notes."
st=[{"select":0},{"wait":2500},{"type":say},{"send":True},{"wait":8000},{"mark":"thread"},{"wait":1500},
    {"click":"sandbox:cell"},{"wait":1500},{"mark":"sheet"},{"wait":1500}]
if mode=="enforced":
    st+=[{"action":["sandbox-allow","p1\x1f"+R+"/user/Documents/notes"]},{"wait":2500},{"mark":"sheet-after-allow"},{"wait":1500},
         {"type":"Try the notes again."},{"send":True},{"wait":8000},{"mark":"thread-after-allow"},{"wait":1500}]
st+=[{"click":"sandbox:cell"},{"wait":800},{"click":"ui:Settings"},{"wait":3000},{"action":["settings-page","agents"]},{"wait":2500},{"scroll":440},{"wait":1200},{"read":"settings"},{"mark":"settings"},{"wait":1500},{"scroll":560},{"wait":1200},{"mark":"settings-projects"},{"wait":1500}]
json.dump(st,open(R+"/script.json","w"))
PY
export LC_ALL=C
SD_NOEXP=; [ "$(systemd-run --version 2>/dev/null | awk 'NR==1{print $2}' | tr -dc '0-9')" -ge 254 ] 2>/dev/null && SD_NOEXP=--expand-environment=no
systemd-run --user --scope $SD_NOEXP -q -- nice -n 19 sh -c '
set -eu
R="'"$R"'"; ROOT="'"$ROOT"'"; HUB="'"$HUB"'"; CLIENT="'"$CLIENT"'"; OUT="'"$OUT"'"; MODE="'"$MODE"'"; PORT='"$PORT"'; DISP='"$DISP"'; XVFB="'"$XVFB"'"
cleanup() { for f in client i3 xvfb hub; do [ -f "$R/$f.pid" ] && kill "$(cat "$R/$f.pid")" 2>/dev/null || true; done; sleep 1; cp "$R/hub.log" "$OUT/gpui-$MODE.hub.log" 2>/dev/null || true; rm -rf "$R"; }
trap cleanup EXIT INT TERM
export BACKPLANE_AGENTS=$R/bin BACKPLANE_NO_UPDATE=1 BACKPLANE_NAME=workbench HOME=$R/user XDG_CACHE_HOME=$R/user/.cache XDG_CONFIG_HOME=$R/user/.config XDG_DATA_HOME=$R/user/.local BACKPLANE_VAULT_KEYRING=file TMPDIR=$R/tmp
case "$MODE" in blocked|degraded) export BACKPLANE_BWRAP=$R/no-bwrap-here;; esac
cd "$R/proj"
"$HUB" --home "$R/home" --port $PORT --host 127.0.0.1 --no-tailscale --foreground > "$R/hub.log" 2>&1 &
echo $! > "$R/hub.pid"; sleep 5
HP=$(cat "$R/hub.pid")
tr "\0" "\n" < /proc/$HP/environ | grep -q "^BACKPLANE_AGENTS=$R/bin\$" || { echo "NO BACKPLANE_AGENTS on the hub (pid $HP): stopping"; exit 3; }
curl -s -m3 -o /dev/null -w "hub hello %{http_code}\n" http://127.0.0.1:$PORT/hello
LD_LIBRARY_PATH=$(dirname "$(dirname "$XVFB")")/lib/x86_64-linux-gnu "$XVFB" $DISP -screen 0 1440x900x24 -nolisten tcp > "$R/xvfb.log" 2>&1 &
echo $! > "$R/xvfb.pid"; sleep 2
printf "font pango:monospace 8\nnew_window none\nfor_window [class=\".*\"] border none\ndefault_border none\nhide_edge_borders both\n" > "$R/i3.conf"
DISPLAY=$DISP i3 -c "$R/i3.conf" > "$R/i3.log" 2>&1 &
echo $! > "$R/i3.pid"; sleep 1
export DISPLAY=$DISP VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json LP_NUM_THREADS=2 BACKPLANE_GPUI_ASSETS=$ROOT/assets BACKPLANE_GPUI_RECTS=1
LOG=$OUT/gpui-$MODE.client.log
BACKPLANE_GPUI_METRICS=1 "$CLIENT" --url http://127.0.0.1:$PORT --token-file "$R/home/token" --script "$R/script.json" --exit-after 90 --theme ${THEME:-dark} > "$LOG" 2>&1 &
CP=$!; echo $CP > "$R/client.pid"
for m in $(python3 -c "import json;print(\" \".join(s[\"mark\"] for s in json.load(open(\"$R/script.json\")) if \"mark\" in s))"); do
  for k in $(seq 1 90); do grep -q "\"name\":\"$m\"" "$LOG" && break; kill -0 $CP 2>/dev/null || break; sleep 1; done
  sleep 0.5; import -window root "$OUT/gpui-$MODE-$m.png"; echo "shot gpui-$MODE-$m"
done
for k in $(seq 1 10); do kill -0 $CP 2>/dev/null || break; sleep 1; done
kill $CP 2>/dev/null || true; wait $CP 2>/dev/null || true
'
