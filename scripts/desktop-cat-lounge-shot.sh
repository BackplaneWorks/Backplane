#!/bin/sh
# The cat lounge, screenshots on a seeded hub of made-up bots (test/e2e/cat_lounge_seed.py): the Rust hub on a temp home, stand-in agents that start
# nothing, loopback, the client in a private Xvfb (nothing maps on a real display); the pointer is the script's own events, not the X server's.
# Shots in OUTDIR: desktop-settings-paw-<theme>.png (the end of a bot's Settings), desktop-lounge-<theme>.png (its cat being petted).
# (one theme takes about half a minute: give each its own THEMES, GPUI_PORT and GPUI_DISP to take them side by side)
# usage: desktop-cat-lounge-shot.sh CLIENT_BIN HUB_BIN ASSETS_DIR OUTDIR   env: GPUI_PORT (3853), GPUI_DISP (:73), THEMES ("dark light"), BOTS (6), XVFB, VK_ICD
set -eu
ME=$(cd "$(dirname "$0")/.." && pwd); CLIENT=$1; HUBBIN=$2; ASSETS=$3; OUT=$4; . "$ME/scripts/lib-bptmp.sh"; R=$(mktemp -d "$BP_TMP/lounge-shot.XXXX")
PORT=${GPUI_PORT:-3853}; DISP=${GPUI_DISP:-:73}; XV=${XVFB:-$HOME/.local/xvfb-root/usr/bin/Xvfb}
[ -x "$CLIENT" ] && [ -x "$HUBBIN" ] && [ -x "$XV" ] && [ -d "$ASSETS/cat-rigs" ] || { echo "need CLIENT_BIN, HUB_BIN, the repo's assets folder and Xvfb"; exit 2; }
case "$DISP" in :0|:0.*) echo "never the person's display"; exit 2;; esac
[ ! -e "/tmp/.X11-unix/X${DISP#:}" ] || { echo "display $DISP is in use (set GPUI_DISP)"; exit 2; }
mkdir -p "$R/home" "$R/proj" "$R/bin" "$R/fakehome/.cache" "$R/run" "$OUT"; chmod 700 "$R/run"
for n in claude grok muse codex; do printf '#!/bin/sh\nexit 1\n' > "$R/bin/$n"; chmod +x "$R/bin/$n"; done
python3 "$ME/test/e2e/cat_lounge_seed.py" "$R/home/events.jsonl" "${BOTS:-6}"
PIDS=; cleanup() { for p in $PIDS; do kill "$p" 2>/dev/null || true; done; [ -n "${KEEP:-}" ] && echo "kept $R" || rm -rf "$R"; }; trap cleanup EXIT INT TERM
unset I3SOCK DBUS_SESSION_BUS_ADDRESS DISPLAY WAYLAND_DISPLAY
export XDG_RUNTIME_DIR="$R/run" LC_ALL=C BACKPLANE_AGENTS="$R/bin" BACKPLANE_NO_UPDATE=1 HOME="$R/fakehome" XDG_CACHE_HOME="$R/fakehome/.cache" XDG_CONFIG_HOME="$R/fakehome/.config" XDG_DATA_HOME="$R/fakehome/.local/share"
cd "$R/proj"
"$HUBBIN" --home "$R/home" --port "$PORT" --host 127.0.0.1 --no-tailscale --foreground > "$R/hub.log" 2>&1 & PIDS="$!"; sleep 4
"$XV" "$DISP" -screen 0 1440x900x24 -nolisten tcp -extension GLX -xkbdir /usr/share/X11/xkb > "$R/xvfb.log" 2>&1 & PIDS="$! $PIDS"; sleep 2
printf 'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nbar {\n  mode invisible\n}\nipc-socket %s/i3.sock\n' "$R" > "$R/i3.conf"
DISPLAY="$DISP" i3 -c "$R/i3.conf" > "$R/wm.log" 2>&1 & PIDS="$! $PIDS"; sleep 1
export DISPLAY="$DISP" VK_ICD_FILENAMES=${VK_ICD:-/usr/share/vulkan/icd.d/lvp_icd.json} LP_NUM_THREADS=4 BACKPLANE_GPUI_ASSETS="$ASSETS" BACKPLANE_GPUI_RECTS=1 BACKPLANE_GPUI_METRICS=1
# the hand's way, as the script's steps: to and fro over AT (the bot's own cat on the rug), for as long as the shot takes
python3 - "$R/script.json" "${AT:-816,715}" <<'PY'
import json, math, sys
x, y = map(float, sys.argv[2].split(","))
st = [{"wait": 1500}, {"action": ["bot", "bot1"]}, {"wait": 1500}, {"action": ["bot-tab", "settings"]}, {"wait": 2500}, {"mark": "paw"}, {"wait": 2500}, {"pointer": "ui:Secret"}, {"wait": 1500}, {"mark": "room"}, {"wait": 1500}]
for i in range(46):  # a step waits for its frame, a tenth of a second and more on a software renderer
    st.append({"mouse": "move", "at": [x + math.sin(i * 1.1) * 40, y + math.sin(i * .21) * 6]})
    if i == 36: st.append({"mark": "petted"})
json.dump(st + [{"escape": True}, {"wait": 800}, {"mark": "left"}, {"wait": 9000}], open(sys.argv[1], "w"))
PY
said() { for k in $(seq 1 120); do grep -q "\"name\":\"$1\"" "$2" && return 0; sleep .25; done; echo "no $1 in $2"; tail -5 "$2"; return 1; }
for th in ${THEMES:-dark light}; do
  "$CLIENT" --url "http://127.0.0.1:$PORT" --token-file "$R/home/token" --theme "$th" --script "$R/script.json" --exit-after 50 > "$R/client-$th.log" 2>&1 & C=$!; PIDS="$C $PIDS"
  said paw "$R/client-$th.log"; sleep .6; import -window root "$OUT/desktop-settings-paw-$th.png"
  said room "$R/client-$th.log"; sleep .6; import -window root "$OUT/desktop-lounge-quiet-$th.png"
  said petted "$R/client-$th.log"; import -window root "$OUT/desktop-lounge-$th.png"
  said left "$R/client-$th.log"; sleep .3; import -window root "$OUT/desktop-left-$th.png"
  kill "$C" 2>/dev/null || true; wait "$C" 2>/dev/null || true; cp "$R/client-$th.log" "$OUT/desktop-$th.log"
done
echo "shots in $OUT"
