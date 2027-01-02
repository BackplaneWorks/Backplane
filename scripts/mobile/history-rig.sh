#!/bin/sh
# The history checks' hub (stand-in agents, loopback, a temp home) with threads of many pages, behind history-relay.py, which counts older-page
# requests and can delay, refuse or cut them. Phones pair through the relay.
# usage: scripts/mobile/history-rig.sh start | stop | link       (HUBBIN: a backplane-hub; PORT default 3861, the relay on PORT+1, its control on PORT+2)
# END=1: also the threads OpenAtEndUITests opens, with agents that never stop writing (end-turns.mjs).
# iOS: HistoryUITests with HISTORY_LINK=<link> HISTORY_CTL=http://127.0.0.1:<PORT+2>/ (from the Mac through ssh -R).
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"
PORT=${PORT:-3861}; R=$((PORT + 1)); H=${H:-$BP_TMP/history-rig-$PORT}; export PORT H
case "${1:-}" in
start) [ -z "${HUBBIN:-}" ] || [ -x "$HUBBIN" ] || { echo "history-rig: no hub at HUBBIN=$HUBBIN" >&2; exit 1; }
  mkdir -p "$H"; python3 -I "$ROOT/scripts/mobile/history-seed.py" > "$H/extra.jsonl"
  if [ "${END:-}" = 1 ]; then export STREAM_N=45 STREAM_MS=450 STREAM_SEP=" routed the next net, checked its clearance to the pour and went on to the one after it.

"; fi
  EXTRA=$H/extra.jsonl sh "$ROOT/scripts/mobile/data-hub.sh" start
  : > "$H/pages"; : > "$H/mode"
  nohup python3 -I "$ROOT/scripts/mobile/history-relay.py" "$R" "$PORT" "$H" > "$H/relay.log" 2>&1 & echo $! > "$H/relay.pid"
  if [ "${END:-}" = 1 ]; then
    python3 -I - "$H/proj/docs" <<'PY'
import struct, sys, zlib   # four pictures of unlike shapes, heavy enough to take a moment on a slow line
import random
def png(path, w, h):
    r = random.Random(w); raw = b"".join(b"\0" + r.randbytes(w * 3) for _ in range(h))
    part = lambda k, d: struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(raw, 1)) + part(b"IEND", b""))
for i, (w, h) in enumerate(((640, 420), (300, 700), (900, 200), (420, 420))): png(f"{sys.argv[1]}/shot{i}.png", w, h)
PY
    nohup bun "$ROOT/scripts/mobile/end-turns.mjs" "$PORT" "$H/home/token" > "$H/turns.log" 2>&1 & echo $! > "$H/turns.pid"
  fi
  sleep 1; curl -s -m3 "http://127.0.0.1:$R/hello" | head -c 60; echo ;;
link) echo "http://${LINKHOST:-127.0.0.1}:$R/#token=$(cat "$H/home/token")" ;;
stop) [ ! -f "$H/turns.pid" ] || kill "$(cat "$H/turns.pid")" 2>/dev/null || true
  [ ! -f "$H/relay.pid" ] || kill "$(cat "$H/relay.pid")" 2>/dev/null || true; sh "$ROOT/scripts/mobile/data-hub.sh" stop; rm -rf "$H" ;;
*) echo "usage: $0 start | stop | link" >&2; exit 2 ;;
esac
