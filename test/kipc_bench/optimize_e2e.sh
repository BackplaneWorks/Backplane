#!/bin/sh
# kicad_edit's optimize (#2016) against a real KiCad, no model (optimize_e2e.py), on a copy of the runtime's pic_programmer demo:
#   test/kipc_bench/optimize_e2e.sh HUB_BIN RUNTIME [PORT]     e.g. native/host/target/fast/backplane-hub ~/.local/share/backplane/kicad/<version> 3878
# Starts a benchmark hub on a temp home (hub.mjs), runs the oracle in a turn of its own, and stops the hub (by its stop file, never a signal).
# Exit 0 and a last line "PASS n checks", or 1 with the failed check. KEEP=1 keeps the work folder (runs/snap: the board before and after).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
hub=${1:?optimize_e2e.sh HUB_BIN RUNTIME [PORT]}; rt=${2:?optimize_e2e.sh HUB_BIN RUNTIME [PORT]}; port=${3:-3878}
. "$here/../../scripts/lib-bptmp.sh"
work=$(mktemp -d "$BP_TMP/optimize-e2e.XXXXXX")
echo "{\"fixtures\":\"$work/fixtures\",\"cli\":\"$rt/bin/kicad-cli\"}" > "$work/bench.json"
mkdir -p "$work/runs/opt-pic"; cp "$rt/share/kicad/demos/pic_programmer/"*.kicad_p* "$work/runs/opt-pic/"
bun "$here/hub.mjs" "$hub" "$rt" "$port" "$work" > "$work/launch.log" 2>&1 &
trap 'touch "$work/stop"; wait 2>/dev/null || true; [ -n "${KEEP:-}" ] && echo "kept $work" || rm -rf "$work"' EXIT
i=0; while [ ! -f "$work/hub.json" ]; do i=$((i + 1)); [ "$i" -lt 600 ] || { echo "FAIL the hub did not start"; cat "$work/launch.log"; exit 1; }; python3 -c 'import time; time.sleep(0.1)'; done
log="$work/out/opt-pic.oracle.log"
# (a hub's first turn can start before it has found its agent, and then never reaches the oracle: asked once more)
for ms in 60000 300000; do [ -f "$log" ] || TURN_MS=$ms bun "$here/turn.mjs" "$work" "$work/runs/opt-pic" "ORACLE $here/optimize_e2e.py" || true; done
[ -f "$log" ] || { echo "FAIL no oracle log"; tail -20 "$work/hub.log"; exit 1; }
cat "$log"; tail -1 "$log" | grep -q '^PASS'
