#!/bin/sh
# Reference pills, screenshot on a temp home: a sent message and the draft in the box, each with every sigil's word (`@bot`, `>thread`, `%project`,
# `#room`, `&model`), a skill the agent loads (`$skill-creator`), one it reads from its file (`$board-review`), a word that names no skill
# (`$made-up-skill`) and words that name nothing (`@ghost`, `$HOME`). The Rust hub with stand-in agents only, loopback, the client in a private Xvfb
# (nothing maps on a real display). One shot per theme: OUTDIR/skill-pill-<theme>.png.
# usage: desktop-skill-pill-shot.sh CLIENT_BIN HUB_BIN ASSETS_DIR OUTDIR   env: GPUI_PORT (3848), GPUI_DISP (:68), THEMES ("light dark"), XVFB, VK_ICD, SHOT_AT (14), HOVER ("x,y": a second shot with the pointer there), CLICK (1: then a press there and a third shot), MODEL (a `&provider/model` word the hub knows; &claude/opus), KEEP
set -eu
ME=$(cd "$(dirname "$0")/.." && pwd); CLIENT=$1; HUBBIN=$2; ASSETS=$3; OUT=$4; . "$ME/scripts/lib-bptmp.sh"; R=$(mktemp -d "$BP_TMP/skill-pill-shot.XXXX")
PORT=${GPUI_PORT:-3848}; DISP=${GPUI_DISP:-:68}; XV=${XVFB:-$HOME/.local/xvfb-root/usr/bin/Xvfb}
[ -x "$CLIENT" ] && [ -x "$HUBBIN" ] && [ -x "$XV" ] || { echo "need CLIENT_BIN, HUB_BIN and Xvfb"; exit 2; }
[ ! -e "/tmp/.X11-unix/X${DISP#:}" ] || { echo "display $DISP is in use (set GPUI_DISP)"; exit 2; }
mkdir -p "$R/home" "$R/proj" "$R/bin" "$R/fakehome/.cache" "$R/run" "$OUT"; chmod 700 "$R/run"
mkdir -p "$R/fakehome/.claude/skills/skill-creator" "$R/fakehome/.agents/skills/board-review"
printf '#!/bin/sh\nexec %s %s "$@"\n' "$(command -v bun)" "$ME/test/tools/claude_standin.ts" > "$R/bin/claude"; chmod +x "$R/bin/claude"
printf -- '---\nname: skill-creator\ndescription: Create a new skill, improve one, and register it for every agent.\n---\n\n# Skill creator\n' > "$R/fakehome/.claude/skills/skill-creator/SKILL.md"
printf -- '---\nname: board-review\ndescription: Review a board layout before it is ordered.\n---\n\n# Board review\n' > "$R/fakehome/.agents/skills/board-review/SKILL.md"
python3 - "$R" "${MODEL:-&claude/opus}" <<'PY'
import json, sys, time
R = sys.argv[1]; MODEL = sys.argv[2]; now = int(time.time())
ev = [{"$": "ProjectCreated", "id": "p1", "title": "demo", "root": R + "/proj", "at": now - 900},
      {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "Skills", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now - 800},
      {"$": "ThreadCreated", "id": "t2", "project": "p1", "title": "Backplane chuddy", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now - 790},
      {"$": "ThreadCreated", "id": "tb1", "project": "p1", "title": "Bible Bot", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now - 780},
      {"$": "BotSet", "id": "b1", "name": "Bible Bot", "thread": "tb1", "look": 0, "color": "", "persona": "Reads the good book and quotes it.", "at": now - 770},
      {"$": "RoomSet", "id": "r1", "name": "Lab", "members": "bot:b1", "at": now - 760},
      {"$": "MessagePosted", "thread": "t1", "msg": "m1", "role": "user", "text": "Do we have a $skill-creator skill? would be good to have this and let it register for all skills. MCP/skill management/config should be part of Backplane Enterprise as well :D", "at": now - 600},
      {"$": "MessagePosted", "thread": "t1", "msg": "m2", "role": "assistant", "text": "Yes: `skill-creator` is installed for this thread.", "at": now - 590},
      {"$": "MessagePosted", "thread": "t1", "msg": "m3", "role": "user", "text": "Ask @bible-bot in #lab about >backplane-chuddy for %demo with " + MODEL + ", then run $skill-creator, read $board-review, and tell me about $made-up-skill (not $HOME or @ghost).", "at": now - 300},
      {"$": "MessagePosted", "thread": "t1", "msg": "m4", "role": "assistant", "text": "There is no skill named `made-up-skill` here.", "at": now - 290}]
open(R + "/home/events.jsonl", "w").write("".join(json.dumps(e, separators=(",", ":")) + "\n" for e in ev))
PY
PIDS=; cleanup() { for p in $PIDS; do kill "$p" 2>/dev/null || true; done; }; trap cleanup EXIT INT TERM
unset I3SOCK DBUS_SESSION_BUS_ADDRESS DISPLAY WAYLAND_DISPLAY
export XDG_RUNTIME_DIR="$R/run" LC_ALL=C BACKPLANE_AGENTS="$R/bin" BACKPLANE_NO_UPDATE=1 HOME="$R/fakehome" XDG_CACHE_HOME="$R/fakehome/.cache" XDG_CONFIG_HOME="$R/fakehome/.config" XDG_DATA_HOME="$R/fakehome/.local/share"
cd "$R/proj"
"$HUBBIN" --home "$R/home" --port "$PORT" --host 127.0.0.1 --no-tailscale --foreground > "$R/hub.log" 2>&1 & H=$!; PIDS="$H"; sleep 4
tr '\0' '\n' < "/proc/$H/environ" | grep -q "^BACKPLANE_AGENTS=$R/bin\$" || { echo "the hub has no BACKPLANE_AGENTS: stopping"; exit 3; }
"$XV" "$DISP" -screen 0 1280x800x24 -nolisten tcp -extension GLX -xkbdir /usr/share/X11/xkb > "$R/xvfb.log" 2>&1 & V=$!; PIDS="$V $PIDS"; sleep 2
printf 'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nbar {\n  mode invisible\n}\nipc-socket %s/i3.sock\n' "$R" > "$R/i3.conf"
DISPLAY="$DISP" i3 -c "$R/i3.conf" > "$R/wm.log" 2>&1 & I=$!; PIDS="$I $PIDS"; sleep 1
export DISPLAY="$DISP" VK_ICD_FILENAMES=${VK_ICD:-/usr/share/vulkan/icd.d/lvp_icd.json} LP_NUM_THREADS=4 BACKPLANE_GPUI_ASSETS="$ASSETS"
for th in ${THEMES:-light dark}; do
  printf '[{"select":0},{"wait":3000},{"type":"Use @bible-bot >backplane-chuddy %%demo #lab %s $skill-creator and $made-up-skill, not @gh"},{"wait":60000}]' "${MODEL:-&claude/opus}" > "$R/script.json"
  "$CLIENT" --url "http://127.0.0.1:$PORT" --token-file "$R/home/token" --theme "$th" --script "$R/script.json" --exit-after 40 > "$R/client-$th.log" 2>&1 & C=$!
  sleep "${SHOT_AT:-14}"; import -window root "$OUT/skill-pill-$th.png"; echo "shot $OUT/skill-pill-$th.png"
  # HOVER="x,y": the pointer goes there (onto a pill of a message) and a second shot shows what the pill says: OUTDIR/skill-pill-<theme>-hover.png
  if [ -n "${HOVER:-}" ]; then
    python3 -c 'import ctypes, sys
x = ctypes.CDLL("libX11.so.6"); x.XOpenDisplay.restype = ctypes.c_void_p; d = x.XOpenDisplay(None)
x.XDefaultRootWindow.argtypes = [ctypes.c_void_p]; x.XDefaultRootWindow.restype = ctypes.c_ulong
x.XWarpPointer.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong] + [ctypes.c_int] * 4 + [ctypes.c_uint] * 0 + [ctypes.c_int] * 2
x.XFlush.argtypes = [ctypes.c_void_p]
px, py = (int(v) for v in sys.argv[1].split(","))
for dx in (6, 3, 0): x.XWarpPointer(d, 0, x.XDefaultRootWindow(d), 0, 0, 0, 0, px - dx, py); x.XFlush(d); __import__("time").sleep(0.3)' "$HOVER"
    sleep 1; import -window root "$OUT/skill-pill-$th-hover.png"; echo "shot $OUT/skill-pill-$th-hover.png"
    # CLICK=1: a press there too, and a third shot shows where the pill went (a thread, a bot, a project, a room): OUTDIR/skill-pill-<theme>-click.png
    if [ -n "${CLICK:-}" ]; then
      python3 -c 'import ctypes, time
x = ctypes.CDLL("libX11.so.6"); t = ctypes.CDLL("libXtst.so.6"); x.XOpenDisplay.restype = ctypes.c_void_p; d = x.XOpenDisplay(None)
t.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]; x.XFlush.argtypes = [ctypes.c_void_p]
t.XTestFakeButtonEvent(d, 1, 1, 0); x.XFlush(d); time.sleep(0.1); t.XTestFakeButtonEvent(d, 1, 0, 0); x.XFlush(d)'
      sleep 3; import -window root "$OUT/skill-pill-$th-click.png"; echo "shot $OUT/skill-pill-$th-click.png"
    fi
  fi
  kill "$C" 2>/dev/null || true; wait "$C" 2>/dev/null || true
done
if [ -n "${KEEP:-}" ]; then echo "kept $R"; else rm -rf "$R"; fi
