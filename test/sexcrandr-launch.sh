#!/usr/bin/env bash
# Linux, Xvfb + i3. Run once per build on the same machine with the same PCB.
# bash test/sexcrandr-launch.sh BUNDLE BOARD.kicad_pcb RESULTS_DIRECTORY [REPLACEMENT.kicad_pcb]
# BUNDLE contains backplane-{hub,gpui,sexcrandr} and renderer assets.
# Set BACKPLANE_GPUI_ASSETS, BACKPLANE_KICAD_CLI, BACKPLANE_SEXCRANDR_PYTHON
# and BENCH_PYTHON (python-xlib, numpy, Pillow) to absolute paths.
set -euo pipefail
bundle=$(realpath "${1:?bundle}")
board=$(realpath "${2:?board}")
mkdir -p "${3:?output}"
out=$(realpath "$3")
replacement=()
if [[ -n ${4:-} ]]; then replacement=(--replace-with "$(realpath "$4")"); fi
cd "$(dirname "$0")/.."
. scripts/lib-bptmp.sh
rig=$(mktemp -d)
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || :; done
  wait || :
  rm -rf "${rig:?}"
}
trap cleanup EXIT
unset DISPLAY WAYLAND_DISPLAY
mkdir -p "$rig"/{home,proj,bin,user}
cp "$board" "$rig/proj/board.kicad_pcb"
if [[ -f ${board%.kicad_pcb}.kicad_pro ]]; then
  cp "${board%.kicad_pcb}.kicad_pro" "$rig/proj/board.kicad_pro"
fi
export HOME="$rig/user" XDG_CACHE_HOME="$rig/user/cache" XDG_CONFIG_HOME="$rig/user/config"
export XDG_DATA_HOME="$rig/user/data" BACKPLANE_LOCK_DIR="$rig" BACKPLANE_NO_UPDATE=1
export BACKPLANE_AGENTS="$rig/bin" BACKPLANE_GPUI_LOCAL="$rig/local.json" BACKPLANE_GPUI_RECTS=1
export QT_QPA_PLATFORM=offscreen
echo '{"board_3d":"sexyrendr"}' >"$rig/local.json"  # the regular 3D view is the default
port=$(python3 - "$rig" <<'PY'
import json, socket, sys, time
r = sys.argv[1]
events = [{"$":"SettingSet","key":key,"value":value} for key,value in
          [("restart.continue","off"),("onboard.done","1"),("onboard.uber","1")]]
events += [{"$":"ProjectCreated","id":"p1","title":"Controller","root":r+"/proj"},
           {"$":"ThreadCreated","id":"t1","project":"p1","title":"Board work",
            "env":"local","branch":"","worktree":"","provider":"claude","model":""}]
with open(r+"/home/events.jsonl","w") as f:
    for row in events:
        print(json.dumps(dict(row,at=int(time.time()))),file=f)
with socket.socket() as s:
    s.bind(("127.0.0.1",0))
    print(s.getsockname()[1])
PY
)
Xvfb -displayfd 3 -screen 0 1580x980x24 -nolisten tcp 3>"$rig/display" >"$out/x.log" 2>&1 &
pids+=("$!")
"$bundle/backplane-hub" --home "$rig/home" --port "$port" --host 127.0.0.1 --no-tailscale --foreground >"$out/hub.log" 2>&1 &
pids+=("$!")
for _ in {1..100}; do [[ -s "$rig/display" && -s "$rig/home/token" ]] && break; sleep .1; done
[[ -s "$rig/display" && -s "$rig/home/token" ]]
export DISPLAY=:$(cat "$rig/display")
printf 'ipc-socket %s/i3.sock\nfont pango:monospace 8\ndefault_border none\nhide_edge_borders both\n' "$rig" >"$rig/i3.conf"
i3 -c "$rig/i3.conf" >"$out/i3.log" 2>&1 &
pids+=("$!")
sleep 1
LP_NUM_THREADS=8 "$bundle/backplane-gpui" --url "http://127.0.0.1:$port" --token-file "$rig/home/token" --open-thread t1 --theme dark >"$out/gpui.log" 2>&1 &
gpui=$!
pids+=("$gpui")
sleep 5
"${BENCH_PYTHON:-python3}" test/sexcrandr-launch.py "$out" "$DISPLAY" "$gpui" --board "$rig/proj/board.kicad_pcb" "${replacement[@]}" | tee "$out/times.log"
i3-msg -s "$rig/i3.sock" '[class="backplane"] kill'
