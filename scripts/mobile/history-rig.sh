#!/bin/sh
# The history checks' hub (stand-in agents, loopback, a temp home) with threads of many pages, behind history-relay.py, which counts older-page
# requests and can delay, refuse or cut them. Phones pair through the relay.
# usage: scripts/mobile/history-rig.sh start | stop | link       (HUBBIN: a backplane-hub; PORT default 3861, the relay on PORT+1, its control on PORT+2)
# iOS: HistoryUITests with HISTORY_LINK=<link> HISTORY_CTL=http://127.0.0.1:<PORT+2>/ (from the Mac through ssh -R).
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"
PORT=${PORT:-3861}; R=$((PORT + 1)); H=${H:-$BP_TMP/history-rig-$PORT}; export PORT H
case "${1:-}" in
start) [ -z "${HUBBIN:-}" ] || [ -x "$HUBBIN" ] || { echo "history-rig: no hub at HUBBIN=$HUBBIN" >&2; exit 1; }
  mkdir -p "$H"; python3 -I "$ROOT/scripts/mobile/history-seed.py" > "$H/extra.jsonl"
  EXTRA=$H/extra.jsonl sh "$ROOT/scripts/mobile/data-hub.sh" start
  : > "$H/pages"; : > "$H/mode"
  nohup python3 -I "$ROOT/scripts/mobile/history-relay.py" "$R" "$PORT" "$H" > "$H/relay.log" 2>&1 & echo $! > "$H/relay.pid"
  sleep 1; curl -s -m3 "http://127.0.0.1:$R/hello" | head -c 60; echo ;;
link) echo "http://${LINKHOST:-127.0.0.1}:$R/#token=$(cat "$H/home/token")" ;;
stop) [ ! -f "$H/relay.pid" ] || kill "$(cat "$H/relay.pid")" 2>/dev/null || true; sh "$ROOT/scripts/mobile/data-hub.sh" stop; rm -rf "$H" ;;
*) echo "usage: $0 start | stop | link" >&2; exit 2 ;;
esac
