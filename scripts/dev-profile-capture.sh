#!/bin/sh
# dev-profile-capture.sh CLIENT_BIN HUB_BIN ASSETS_DIR OUTDIR: a real session of the hub and the window (docs/DEV-PROFILE.md) on a temp home with a
# synthetic log (4 projects, 24 threads, 600 messages), stand-in agents only, loopback, the client in a private Xvfb with its own i3. A script drives the
# window like a person (thread switches, typing, a sigil popup, the palette, scrolling, the HUD on Ctrl+Alt+P) while screenshots are taken; then the
# hub's report is read from the snapshots both apps wrote. Built without dev-profile, the same run shows no HUD and leaves no dev-profile folder.
# env: GPUI_PORT (3851), GPUI_DISP (:71), XVFB, SHOTS_AT (seconds after start for each shot: "14 24 34"), RUN_S (60)
set -eu
ME=$(cd "$(dirname "$0")/.." && pwd); CLIENT=$1; HUBBIN=$2; ASSETS=$3; R=$4
PORT=${GPUI_PORT:-3851}; DISP=${GPUI_DISP:-:71}; XV=${XVFB:-$HOME/.local/xvfb-root/usr/bin/Xvfb}; RUN=${RUN_S:-60}
[ -x "$CLIENT" ] && [ -x "$HUBBIN" ] && [ -x "$XV" ] || { echo "need CLIENT_BIN, HUB_BIN and Xvfb"; exit 2; }
[ ! -e "/tmp/.X11-unix/X${DISP#:}" ] || { echo "display $DISP is in use (set GPUI_DISP)"; exit 2; }
rm -rf "$R"; mkdir -p "$R/home" "$R/proj" "$R/bin" "$R/fakehome/.cache" "$R/shots" "$R/run"; chmod 700 "$R/run"
printf '#!/bin/sh\nexec %s %s "$@"\n' "$(command -v bun)" "$ME/test/tools/claude_standin.ts" > "$R/bin/claude"; chmod +x "$R/bin/claude"
for n in codex grok muse; do printf '#!/bin/sh\nexit 1\n' > "$R/bin/$n"; chmod +x "$R/bin/$n"; done
NOW=$(date +%s)
python3 - "$R" "$NOW" > "$R/home/events.jsonl" <<'EOF'
import json, sys
r, now = sys.argv[1], int(sys.argv[2]); at = now - 86400
for p in range(4):
    print(json.dumps({"$": "ProjectCreated", "id": f"p{p}", "title": ["amp board", "motor driver", "sensor hub", "power supply"][p], "root": f"{r}/proj", "at": at}))
for t in range(24):
    print(json.dumps({"$": "ThreadCreated", "id": f"t{t}", "project": f"p{t % 4}", "title": f"thread {t}: " + ["route the USB pair", "pick a buck regulator", "fix ERC on the amp", "BOM review"][t % 4], "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "opus", "at": at + t}))
for m in range(600):
    t = m % 24; role = "user" if m % 2 == 0 else "assistant"
    text = f"Message {m} about [the layout](https://example.com/{m}) with `code` and a longer line so the timeline wraps: " + "lorem ipsum dolor sit amet " * (1 + m % 5)
    print(json.dumps({"$": "MessagePosted", "thread": f"t{t}", "msg": f"m{m}", "role": role, "text": text, "at": at + 100 + m}))
EOF
# the window's run: thread switches, typing and a sigil popup, the palette, scrolling, the HUD (Ctrl+Alt+P; does nothing in a default build)
cat > "$R/script.json" <<'EOF'
[{"wait":4000},{"select":0},{"wait":1500},{"select":1},{"wait":1500},{"select":2},{"wait":1200},{"keys":"ctrl-alt-p"},{"wait":1500},
 {"type":"checking the layout "},{"wait":800},{"type":"$"},{"wait":1500},{"keys":"escape"},{"wait":600},
 {"select":3},{"wait":1200},{"scroll":-600},{"wait":400},{"scroll":-600},{"wait":400},{"scroll":1200},{"wait":800},
 {"keys":"ctrl-k"},{"wait":1200},{"keys":"escape"},{"wait":800},{"select":5},{"wait":1200},{"select":0},{"wait":1500},
 {"type":"@"},{"wait":1500},{"keys":"escape"},{"wait":1000},{"select":7},{"wait":1500},{"select":1},{"wait":60000}]
EOF
PIDS=; cleanup() { for p in $PIDS; do kill "$p" 2>/dev/null || true; done; }; trap cleanup EXIT INT TERM
unset I3SOCK DBUS_SESSION_BUS_ADDRESS
export XDG_RUNTIME_DIR="$R/run" LC_ALL=C BACKPLANE_AGENTS="$R/bin" BACKPLANE_NO_UPDATE=1 BP_STANDIN_MODE=plain HOME="$R/fakehome" XDG_CACHE_HOME="$R/fakehome/.cache" XDG_CONFIG_HOME="$R/fakehome/.config" XDG_DATA_HOME="$R/fakehome/.local/share"
export BACKPLANE_DEV_PROFILE_INTERVAL=${BACKPLANE_DEV_PROFILE_INTERVAL:-5} BACKPLANE_HOME="$R/home"
cd "$R/proj"
"$HUBBIN" --home "$R/home" --port "$PORT" --host 127.0.0.1 --no-tailscale --foreground > "$R/hub.log" 2>&1 & H=$!; PIDS="$H"; sleep 4
"$XV" "$DISP" -screen 0 1440x900x24 -nolisten tcp -xkbdir /usr/share/X11/xkb > "$R/xvfb.log" 2>&1 & V=$!; PIDS="$V $PIDS"; sleep 2
printf 'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket %s/i3.sock\n' "$R" > "$R/i3.conf"
DISPLAY="$DISP" i3 -c "$R/i3.conf" > "$R/i3.log" 2>&1 & I=$!; PIDS="$I $PIDS"; sleep 1
export DISPLAY="$DISP" VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json LP_NUM_THREADS=2 BACKPLANE_GPUI_ASSETS="$ASSETS"
"$CLIENT" --url "http://127.0.0.1:$PORT" --token-file "$R/home/token" --script "$R/script.json" --exit-after "$RUN" > "$R/client.log" 2>&1 & C=$!; PIDS="$C $PIDS"
t=0; for s in ${SHOTS_AT:-14 24 34}; do sleep $((s - t)); t=$s; import -window root "$R/shots/at-${s}s.png" 2>/dev/null || true; done
wait "$C" 2>/dev/null || true; sleep 1; kill -TERM "$H" 2>/dev/null || true; sleep 2
echo "home: $R/home"; ls -la "$R/home/dev-profile" 2>/dev/null || echo "no dev-profile folder (a default build)"
