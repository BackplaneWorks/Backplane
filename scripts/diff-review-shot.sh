#!/bin/sh
# The desktop Diff page, driven and screenshot on a messy diff (test/e2e/diff_review_fixture.py): the Rust hub on a temp home, the stand-in
# agent, loopback, the client in a private Xvfb (nothing maps on a real display). The script acts as a person does: it writes comments on
# lines (one kept for the review, one sent at once), picks lines by their numbers, opens the comment box, switches to two columns, presses
# keys as the page opens (no press in it first: real key events to the window, so they go where the focus is), asks
# for a Discard (and cancels), stages a file from the Unstaged scope and looks at Staged. One PNG per step and theme in OUTDIR.
# usage: diff-review-shot.sh CLIENT_BIN HUB_BIN ASSETS_DIR OUTDIR     env: GPUI_PORT (3852), GPUI_DISP (:72), THEMES ("dark light"), XVFB, VK_ICD, KEEP
set -eu
ME=$(cd "$(dirname "$0")/.." && pwd); CLIENT=$1; HUBBIN=$2; ASSETS=$3; OUT=$4; . "$ME/scripts/lib-bptmp.sh"; R=$(mktemp -d "$BP_TMP/diff-shot.XXXX")
PORT=${GPUI_PORT:-3852}; DISP=${GPUI_DISP:-:72}; XV=${XVFB:-$HOME/.local/xvfb-root/usr/bin/Xvfb}
[ -x "$CLIENT" ] && [ -x "$HUBBIN" ] && [ -x "$XV" ] || { echo "need CLIENT_BIN, HUB_BIN and Xvfb"; exit 2; }
[ ! -e "/tmp/.X11-unix/X${DISP#:}" ] || { echo "display $DISP is in use (set GPUI_DISP)"; exit 2; }
mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
PIDS=; cleanup() { for p in $PIDS; do kill "$p" 2>/dev/null || true; done; }; trap cleanup EXIT INT TERM
unset I3SOCK DBUS_SESSION_BUS_ADDRESS DISPLAY WAYLAND_DISPLAY
F=firmware/src/motor.rs
for th in ${THEMES:-dark light}; do
  W="$R/$th"; mkdir -p "$W/home" "$W/proj" "$W/bin" "$W/fakehome/.cache" "$W/run" "$W/shots"; chmod 700 "$W/run"
  printf '#!/bin/sh\nexec %s %s "$@"\n' "$(command -v bun)" "$ME/test/tools/claude_standin.ts" > "$W/bin/claude"; chmod +x "$W/bin/claude"
  for n in grok muse codex; do printf '#!/bin/sh\nexit 1\n' > "$W/bin/$n"; chmod +x "$W/bin/$n"; done
  python3 -I "$ME/test/e2e/diff_review_fixture.py" "$W/proj" t1
  python3 -I - "$W/home/events.jsonl" "$W/proj" <<'PY'
import json, sys, time
out, root = sys.argv[1], sys.argv[2]; now = int(time.time())
ev = [{"$": "ProjectCreated", "id": "p1", "title": "motor-driver", "root": root, "at": now - 7200},
      {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "Raise the over-current limit", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "claude-fable-5-2", "at": now - 3600},
      {"$": "SettingSet", "key": "account.thread.t1.claude", "value": json.dumps({"id": "", "epoch": 0}), "at": now - 3600},
      {"$": "MessagePosted", "thread": "t1", "msg": "m1", "role": "user", "text": "Raise the over-current trip to 4.5 A, add dead time, and show the limits on the bench panel.", "at": now - 3500},
      {"$": "MessagePosted", "thread": "t1", "msg": "m2", "role": "assistant", "text": "Done: the limit is a named constant now, the bridge has 120 ns of dead time, and the panel shows each rail's range. The constants are staged; the rest is in the work tree for you to look over.", "at": now - 600}]
open(out, "w").write("".join(json.dumps(e) + "\n" for e in ev))
PY
  (
    export XDG_RUNTIME_DIR="$W/run" LC_ALL=C BACKPLANE_AGENTS="$W/bin" BACKPLANE_NO_UPDATE=1 BP_STANDIN_MODE=plain HOME="$W/fakehome" XDG_CACHE_HOME="$W/fakehome/.cache" XDG_CONFIG_HOME="$W/fakehome/.config" XDG_DATA_HOME="$W/fakehome/.local/share"
    cd "$W/proj"
    "$HUBBIN" --home "$W/home" --port "$PORT" --host 127.0.0.1 --no-tailscale --foreground > "$W/hub.log" 2>&1 & echo $! > "$W/hub.pid"
    "$XV" "$DISP" -screen 0 1600x1000x24 -nolisten tcp -extension GLX -xkbdir /usr/share/X11/xkb > "$W/xvfb.log" 2>&1 & echo $! > "$W/xvfb.pid"
    sleep 4
    printf 'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nbar {\n  mode invisible\n}\nipc-socket %s/i3.sock\n' "$W" > "$W/i3.conf"
    DISPLAY="$DISP" i3 -c "$W/i3.conf" > "$W/wm.log" 2>&1 & echo $! > "$W/i3.pid"
    sleep 1
    export DISPLAY="$DISP" VK_ICD_FILENAMES=${VK_ICD:-/usr/share/vulkan/icd.d/lvp_icd.json} LP_NUM_THREADS=4 BACKPLANE_GPUI_ASSETS="$ASSETS" BACKPLANE_GPUI_RECTS=1 BACKPLANE_GPUI_SHOT_DIR="$W/shots"
    cat > "$W/script.json" <<JSON
[{"wait":2500},{"select":0},{"wait":2000},{"action":["diff",""]},{"wait":3500},
 {"diff_key":"n"},{"diff_key":"shift-j"},{"wait":800},{"shot":"0-keys-as-the-page-opens"},{"diff_key":"escape"},{"wait":600},{"shot":"0b-esc-lets-go-and-the-page-stays"},
 {"action":["dc","{\"op\":\"add\",\"file\":\"$F\",\"side\":\"new\",\"l0\":15,\"l1\":16,\"text\":\"\`OVER_CURRENT_MA\` is used here but I do not see it **defined** anywhere in this diff. Is it in another module?\\\\n\\\\n- if it is new, put it beside \`MAX_DUTY\`\\\\n- and say the unit in its doc comment\"}"]},{"wait":1500},
 {"action":["dc","{\"op\":\"add\",\"file\":\"bench/src/panel.ts\",\"side\":\"new\",\"l0\":6,\"l1\":6,\"text\":\"This line is far too long to review. Please build the cells one per line.\",\"send\":true}"]},{"wait":5000},
 {"shot":"1-unified"},
 {"pointer":"dv:n:bench/src/panel.ts:12"},{"wait":400},{"pointer":"dv:n:bench/src/panel.ts:15","modifier":"shift"},{"wait":600},{"shot":"2-lines-picked"},
 {"pointer":"dv:diff-sel-comment"},{"wait":800},{"field":["dc","\`describe\` repeats the range check that \`summary\` already makes. **One helper**, please."]},{"wait":800},{"shot":"3-comment-box"},
 {"pointer":"dv:diff-write-add"},{"wait":2500},
 {"pointer":"dv:file-discard-bench/src/panel.ts"},{"wait":1500},{"shot":"4-discard-asks"},
 {"action":["hunk-no",""]},{"wait":800},
 {"diff_key":"n"},{"diff_key":"n"},{"diff_key":"n"},{"diff_key":"n"},{"diff_key":"n"},{"diff_key":"n"},{"wait":800},{"diff_key":"shift-j"},{"diff_key":"shift-j"},{"wait":800},{"shot":"5-keys-next-change"},
 {"diff_key":"escape"},{"action":["diff-mode","split"]},{"wait":1500},{"diff_key":"p"},{"diff_key":"p"},{"diff_key":"p"},{"diff_key":"p"},{"diff_key":"p"},{"diff_key":"p"},{"diff_key":"p"},{"diff_key":"p"},{"wait":1200},{"shot":"6-split"},{"diff_key":"escape"},{"wait":300},
 {"action":["diff-scope","unstaged"]},{"wait":2500},{"pointer":"dv:file-stage-firmware/limits.json"},{"wait":3000},{"shot":"7-unstaged-after-staging-a-file"},
 {"action":["diff-scope","staged"]},{"wait":2500},{"shot":"8-staged"},
 {"action":["diff-scope","thread"]},{"action":["diff-mode","unified"]},{"wait":2500},{"shot":"9-unified-review-pending"},
 {"wait":60000}]
JSON
    "$CLIENT" --url "http://127.0.0.1:$PORT" --token-file "$W/home/token" --theme "$th" --script "$W/script.json" --exit-after ${EXIT_AFTER:-150} > "$W/client.log" 2>&1 & C=$!
    # a {"shot":name} step waits: the client says shot-ready, the picture is taken here (the whole private display), and <name>.done lets it go on
    n=0; while kill -0 "$C" 2>/dev/null && [ "$n" -lt $((${EXIT_AFTER:-150} * 5)) ]; do
      for name in $(grep -o '"name":"[a-z0-9-]*","state":"[a-z]*","settled"' "$W/client.log" 2>/dev/null | cut -d'"' -f4); do
        [ -e "$W/shots/$name.done" ] || { import -window root "$W/shots/$name.png"; : > "$W/shots/$name.done"; }
      done
      [ -e "$W/shots/9-unified-review-pending.done" ] && break
      sleep 0.2; n=$((n + 1))
    done
    sleep 1; kill "$C" 2>/dev/null || true; wait "$C" 2>/dev/null || true
    for p in i3 xvfb hub; do kill "$(cat "$W/$p.pid")" 2>/dev/null || true; done; sleep 1
  )
  for f in "$W"/shots/*.png; do [ -e "$f" ] || continue; cp "$f" "$OUT/gpui-$(basename "$f" .png)-$th.png"; echo "shot $OUT/gpui-$(basename "$f" .png)-$th.png"; done
  grep -o '"shot".*' "$W/client.log" | head -20 || true
  (cd "$W/proj" && git status --short) > "$OUT/gpui-git-status-$th.txt"
done
[ -n "${KEEP:-}" ] && echo "kept $R" || rm -rf "$R"
