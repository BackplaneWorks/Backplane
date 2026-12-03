#!/bin/sh
# kicad_edit's create and new sheets against a real KiCad, no model (create_e2e.py; docs/kicad-edit.md, "New files"):
#   test/kipc_bench/create_e2e.sh HUB_BIN RUNTIME [PORT]     e.g. native/host/target/fast/backplane-hub ~/.local/share/backplane/kicad/<version> 3877
# Starts a benchmark hub on a temp home (hub.mjs), builds a new project in an empty folder through the hub's MCP tools, and stops the hub
# (by its stop file, never a signal). Exit 0 and a last line "PASS n checks", or 1 with the failed check.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
hub=${1:?create_e2e.sh HUB_BIN RUNTIME [PORT]}; rt=${2:?create_e2e.sh HUB_BIN RUNTIME [PORT]}; port=${3:-3877}
. "$here/../../scripts/lib-bptmp.sh"
work=$(mktemp -d "$BP_TMP/create-e2e.XXXXXX")
echo "{\"fixtures\":\"$work/fixtures\",\"cli\":\"$rt/bin/kicad-cli\"}" > "$work/bench.json"
bun "$here/hub.mjs" "$hub" "$rt" "$port" "$work" > "$work/launch.log" 2>&1 &
trap 'touch "$work/stop"; wait 2>/dev/null || true; [ -n "${KEEP:-}" ] || rm -rf "$work"' EXIT
i=0; while [ ! -f "$work/hub.json" ]; do i=$((i + 1)); [ "$i" -lt 600 ] || { echo "FAIL the hub did not start"; cat "$work/launch.log"; exit 1; }; python3 -c 'import time; time.sleep(0.1)'; done
python3 "$here/bench.py" create "$work"
