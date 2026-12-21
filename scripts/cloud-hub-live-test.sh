#!/usr/bin/env bash
# Fast local GPUI / Web live test harness against Backplane Enterprise (default: https://enterprise.backplaneworks.com).
# Uses an isolated temp home under $BP_TMP, stand-in agents (BACKPLANE_AGENTS), port 3799+, and --no-tailscale.
# Never touches live user data (~/.backplane*) or live processes.
#
# Usage:
#   scripts/cloud-hub-live-test.sh --probe [--url https://enterprise.backplaneworks.com] [--hub-bin PATH]
#   scripts/cloud-hub-live-test.sh --interactive [--gpui] [--url https://enterprise.backplaneworks.com]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/lib-bptmp.sh
. "$ROOT/scripts/lib-bptmp.sh"

ENTERPRISE_URL="${ENTERPRISE_URL:-https://enterprise.backplaneworks.com}"
MODE="probe"
LAUNCH_GPUI=0
HUB_BIN="${HUB_BIN:-}"
GPUI_BIN="${GPUI_BIN:-}"
PORT="${PORT:-0}"

while [ $# -gt 0 ]; do
  case "$1" in
    --probe) MODE="probe" ;;
    --interactive) MODE="interactive" ;;
    --gpui) LAUNCH_GPUI=1 ;;
    --url) shift; ENTERPRISE_URL="${1:-}" ;;
    --hub-bin) shift; HUB_BIN="${1:-}" ;;
    --gpui-bin) shift; GPUI_BIN="${1:-}" ;;
    --port) shift; PORT="${1:-0}" ;;
    -h|--help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    *) echo "cloud-hub-live-test: unknown arg: $1" >&2; exit 2 ;;
  esac
  shift
done

# Validate Enterprise URL strictly (https:// or loopback http:// only, no userinfo/path/query/fragment).
python3 - "$ENTERPRISE_URL" <<'PY'
import sys, urllib.parse
u = sys.argv[1].strip().rstrip("/")
p = urllib.parse.urlsplit(u)
if p.scheme not in ("https", "http") or not p.hostname or p.username or p.password or p.path or p.query or p.fragment:
    sys.exit(f"cloud-hub-live-test: invalid --url: {u!r}")
if p.scheme == "http" and p.hostname not in ("127.0.0.1", "localhost", "::1"):
    sys.exit(f"cloud-hub-live-test: non-loopback http:// refused: {u!r}")
PY

find_bin() {
  local name="$1" override="$2"
  if [ -n "$override" ] && [ -x "$override" ]; then
    echo "$override"
    return 0
  fi
  for cand in \
    "$ROOT/native/host/target/fast/$name" \
    "$ROOT/native/host/target/debug/$name" \
    "$ROOT/native/host/target/release/$name" \
    "$ROOT/native/gpui/target/fast/$name" \
    "$ROOT/native/gpui/target/debug/$name" \
    "$ROOT/native/gpui/target/release/$name"; do
    if [ -x "$cand" ]; then
      echo "$cand"
      return 0
    fi
  done
  return 1
}

if ! HUB_BIN="$(find_bin backplane-hub "$HUB_BIN")"; then
  echo "cloud-hub-live-test: building backplane-hub via scripts/cargo-q..." >&2
  (cd "$ROOT/native/host" && "$ROOT/scripts/cargo-q" build --offline --profile fast --bin backplane-hub)
  HUB_BIN="$(find_bin backplane-hub "")"
fi

if [ "$LAUNCH_GPUI" -eq 1 ]; then
  if ! GPUI_BIN="$(find_bin backplane-gpui "$GPUI_BIN")"; then
    echo "cloud-hub-live-test: building backplane-gpui via scripts/cargo-q..." >&2
    (cd "$ROOT/native/gpui" && "$ROOT/scripts/cargo-q" build --offline --profile fast --bin backplane-gpui)
    GPUI_BIN="$(find_bin backplane-gpui "")"
  fi
fi

# Pick a free loopback port >= 3800 if not specified.
if [ "$PORT" -eq 0 ]; then
  PORT="$(python3 - <<'PY'
import socket
for port in range(3810, 3990):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        try:
            s.bind(("127.0.0.1", port))
            print(port)
            raise SystemExit(0)
        except OSError:
            continue
raise SystemExit("no free port in 3810..3990")
PY
)"
fi

WORK_DIR="$(mktemp -d "$BP_TMP/bp-cloud-live.XXXXXX")"
HUB_HOME="$WORK_DIR/home"
AGENTS_DIR="$WORK_DIR/standins"
mkdir -p "$HUB_HOME" "$AGENTS_DIR"

# Stand-in agent shims only (AGENTS.md: never invoke real agent CLIs from test harnesses).
for bin in claude codex antigravity agy; do
  cat > "$AGENTS_DIR/$bin" <<'SH'
#!/bin/sh
echo "standin-ok"
exit 0
SH
  chmod +x "$AGENTS_DIR/$bin"
done

HUB_PID=""
GPUI_PID=""
cleanup() {
  if [ -n "$GPUI_PID" ] && kill -0 "$GPUI_PID" 2>/dev/null; then
    kill "$GPUI_PID" 2>/dev/null || true
    wait "$GPUI_PID" 2>/dev/null || true
  fi
  if [ -n "$HUB_PID" ] && kill -0 "$HUB_PID" 2>/dev/null; then
    kill "$HUB_PID" 2>/dev/null || true
    wait "$HUB_PID" 2>/dev/null || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT INT TERM HUP

echo "==> 1. Probing Enterprise control plane: $ENTERPRISE_URL"
T0_MS="$(date +%s%3N)"
SIGNUP_HTTP="$(curl -sS -o "$WORK_DIR/signup_config.json" -w "%{http_code}" --max-time 10 "$ENTERPRISE_URL/v1/signup/config" || echo "000")"
T1_MS="$(date +%s%3N)"
ENT_MS=$((T1_MS - T0_MS))
echo "    GET $ENTERPRISE_URL/v1/signup/config -> HTTP $SIGNUP_HTTP (${ENT_MS}ms)"
if [ "$SIGNUP_HTTP" = "200" ]; then
  python3 - "$WORK_DIR/signup_config.json" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1]))
    print(f"    social enabled={d.get('enabled')} providers={d.get('providers')}")
except Exception as e:
    print(f"    (non-JSON body: {e})")
PY
fi

echo "==> 2. Starting isolated backplane-hub on 127.0.0.1:$PORT (home: $HUB_HOME)"
T2_MS="$(date +%s%3N)"
BACKPLANE_AGENTS="$AGENTS_DIR" \
BACKPLANE_ENTERPRISE_URL="$ENTERPRISE_URL" \
QT_QPA_PLATFORM=offscreen \
  "$HUB_BIN" --home "$HUB_HOME" --port "$PORT" --no-tailscale --foreground \
  >"$WORK_DIR/hub.log" 2>&1 &
HUB_PID=$!

# Wait for /hello up to 15s
READY=0
for _ in $(seq 1 75); do
  if ! kill -0 "$HUB_PID" 2>/dev/null; then
    echo "cloud-hub-live-test: hub exited early; tail hub.log:" >&2
    tail -n 40 "$WORK_DIR/hub.log" >&2
    exit 1
  fi
  if curl -sS -f --max-time 2 "http://127.0.0.1:$PORT/hello" -o "$WORK_DIR/hello.bin" 2>/dev/null; then
    READY=1
    break
  fi
  sleep 0.2
done
if [ "$READY" -ne 1 ]; then
  echo "cloud-hub-live-test: hub did not answer /hello within 15s" >&2
  tail -n 40 "$WORK_DIR/hub.log" >&2
  exit 1
fi
T3_MS="$(date +%s%3N)"
HUB_BOOT_MS=$((T3_MS - T2_MS))
echo "    hub /hello ready in ${HUB_BOOT_MS}ms (PID $HUB_PID)"

# Check Web surface (served by hub on /)
WEB_HTTP="$(curl -sS -o "$WORK_DIR/web.html" -w "%{http_code}" --max-time 5 "http://127.0.0.1:$PORT/" || echo "000")"
echo "    GET http://127.0.0.1:$PORT/ -> HTTP $WEB_HTTP ($(wc -c < "$WORK_DIR/web.html") bytes)"

# Check /hello CBOR/JSON busy & commit fields (without leaking any token)
python3 - "$WORK_DIR/hello.bin" <<'PY'
import sys
raw = open(sys.argv[1], "rb").read()
has_busy = b"busy" in raw
has_commit = b"commit" in raw
print(f"    /hello payload: {len(raw)} bytes, has_busy_key={has_busy}, has_commit_key={has_commit}")
if not has_busy:
    sys.exit("FAIL: /hello response missing 'busy' key")
PY

if [ "$MODE" = "probe" ]; then
  echo "==> Probe passed."
  echo "    Enterprise probe: ${ENT_MS}ms (HTTP $SIGNUP_HTTP)"
  echo "    Local hub boot:   ${HUB_BOOT_MS}ms"
  echo "    Web surface:      HTTP $WEB_HTTP"
  exit 0
fi

echo "==> 3. Interactive live test ready"
echo "    Web URL (local): http://127.0.0.1:$PORT/"
echo "    Enterprise URL:  $ENTERPRISE_URL"
echo "    Temp home:       $HUB_HOME (deleted on exit)"
if [ "$LAUNCH_GPUI" -eq 1 ]; then
  echo "    Launching backplane-gpui -> http://127.0.0.1:$PORT ..."
  BACKPLANE_URL="http://127.0.0.1:$PORT" "$GPUI_BIN" >"$WORK_DIR/gpui.log" 2>&1 &
  GPUI_PID=$!
fi
echo "    Press Ctrl+C to stop and clean up."
wait "$HUB_PID"
