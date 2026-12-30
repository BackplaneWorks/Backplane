#!/bin/bash
# The schematic and the board in two windows at once (native/gpui/src/viewers/kicad_parts.rs), on one wide private screen.
#   W1  the schematic leaves for a window of its own; both editors are painted, in two top-level windows side by side
#   W2  a person's click on a part in the board selects it in the schematic, and the other way round
#   W3  an agent's edit reaches the board while the schematic is out, and undo takes it back; both editors stay on screen
#   W4  the hub's show of the board leaves the schematic's window on screen
#   W5  both out at once; then each docks back by itself: by Dock back, and by closing its window
#   W6  the shortcut (Ctrl+Alt+O) opens the editor on show in its own window
# Copies only (seed_project.py), a private Xvfb + i3. ENGINE=fork (KiCad in its own process, the default) or ENGINE=blood (Backplane-eCAD;
# BACKPLANE_KICAD_BLOOD=<package>).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ENGINE=${ENGINE:-fork}
[ "$ENGINE" = blood ] && export EMBED_MODE=blood || export EMBED_MODE=fork
export KEMBED_SCREEN=${KEMBED_SCREEN:-3200x1050}
# shellcheck source=lib/env_xvfb.sh
. "$HERE/lib/env_xvfb.sh"
[ "${1:-}" != "" ] && CLIENT_BIN=$1
[ "${2:-}" != "" ] && HUB_BIN=$2
[ "${3:-}" != "" ] && OUT=$(mkdir -p "$3" && cd "$3" && pwd)
discover_bins
[ "$ENGINE" = blood ] || discover_kicad
init_isolated_dirs
python3 "$SEED_PY" "$OUT" "$REPO_ROOT"
start_xvfb_and_wm
if [ "$ENGINE" = blood ]; then : "${BACKPLANE_KICAD_BLOOD:?the Backplane-eCAD package}"; export BACKPLANE_KICAD_BLOOD; unset KICAD_BLOOD_LIB BACKPLANE_KICAD_CLI BACKPLANE_KICAD_ENGINE; fi
start_hub
PRO="$OUT/proj/ecc83-pp.kicad_pro"
rm -rf "$OUT/go"; mkdir -p "$OUT/go"

# The app waits at each stage ("shot", 15 s at most) until this script has looked and says so (go); the clicks and the edit get a minute
cat >"$OUT/script.json" <<'JSON'
[{"select":0},{"wait":2000},{"click":"rail:Board"},{"wait":1500},{"click":"ui:Edit"},{"kicad":{"wait_painted":45000,"kind":"PCB","tag":"pcb"}},{"shot":"board"},
 {"click":"kicad:part:SCH"},{"wait":7000},{"kicad":{"report":true,"tag":"sch_out"}},{"shot":"sch-out"},{"wait":75000},
 {"kicad":{"report":true,"tag":"after_edit"}},{"shot":"after-edit"},
 {"click":"kicad:part:PCB"},{"wait":5000},{"kicad":{"report":true,"tag":"both_out"}},{"shot":"both-out"},
 {"click":"kicad:unpart:SCH"},{"wait":4000},{"kicad":{"report":true,"tag":"sch_back"}},{"shot":"sch-back"},
 {"click":"kicad:part-close:PCB"},{"wait":4000},{"kicad":{"report":true,"tag":"pcb_back"}},{"shot":"pcb-back"},
 {"keys":"ctrl-alt-o"},{"wait":5000},{"kicad":{"report":true,"tag":"key_out"}},{"shot":"key-out"}]
JSON
# (the report's painted frames are KiCad's own windows: the built-in editor has none to wait for)
[ "$ENGINE" = blood ] && sed -i 's/{"kicad":{"wait_painted":45000,"kind":"PCB","tag":"pcb"}}/{"wait":7000}/' "$OUT/script.json"
HOME="$OUT/fh" BACKPLANE_GPUI_ASSETS="$ASSETS_DIR" BACKPLANE_GPUI_RECTS=1 BACKPLANE_GPUI_HOLD=1 BACKPLANE_GPUI_SHOT_DIR="$OUT/go" \
  "$CLIENT_BIN" --url "http://127.0.0.1:$HPORT" --token-file "$OUT/home/token" --script "$OUT/script.json" --exit-after 420 >"$OUT/client.log" 2>&1 &
track_pid $!
stage() { wait_for_log "$OUT/client.log" "\"name\":\"$1\"" "${2:-240}" || { echo "FAIL the app did not reach $1"; tail -n 20 "$OUT/client.log"; exit 1; }; sleep 0.5; }
go() { touch "$OUT/go/$1.done"; }
probe() { python3 "$KEMBED_LIB/two_windows.py" "$ENGINE" "$OUT" "$@"; }
result() { local r; r=$(probe "$@" 2>&1 | tail -1) || true; check "$1${2:+ $2}: ${r#* }" "$([ "${r%% *}" = OK ] && echo 1 || echo 0)"; }

stage board 320; shot w0_board; go board
stage sch-out; shot w1_two_windows; go sch-out
result windows sch_out
result click PCB; shot w2_board_to_schematic
result click SCH; shot w2_schematic_to_board
result edit; shot w3_agent_edit
hub_rpc "[{\"method\":\"editor.kicad.show\",\"params\":{\"project\":\"$PRO\",\"frame\":\"PCB\"}}]" >"$OUT/show.log"; sleep 1.5
for tag in after_edit both_out sch_back pcb_back key_out; do
  stage "${tag//_/-}" 400; shot "w5_$tag"; result windows "$tag"; go "${tag//_/-}"
done
finish_suite embed_two_windows_e2e
