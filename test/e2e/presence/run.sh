#!/bin/bash
# A bot's presence end to end on two temp hubs (states.py): runs the hub this checkout built and prints the checks.
set -u
WT=$(cd "$(dirname "$0")/../../.." && pwd); . "$WT/scripts/lib-bptmp.sh"
W=$BP_TMP/bp-presence-e2e; rm -rf "$W"; mkdir -p "$W"
cp "$WT/native/host/target/debug/backplane-hub" "$W/hub" || { echo "build the hub first: scripts/cargo-q build --bin backplane-hub"; exit 2; }
timeout 900 python3 -I "$WT/test/e2e/presence/states.py" "$W/hub" "$W" "$@"; rc=$?
[ -n "${KEEP:-}" ] || rm -rf "$W"
exit $rc
