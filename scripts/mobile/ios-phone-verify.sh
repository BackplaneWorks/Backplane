#!/bin/sh
# Real-phone 9-check verification on the attached test iPhone (never an iPhone Duo).
# Starts a throwaway demo hub (stand-in agents, LINKS=1 SEARCH=1 FAVORITES=1) behind tcp-relay.py,
# installs a signed Debug build onto the attached iPhone 12 Pro Max on the Mac, and runs
# BackplaneE2E/PhoneVerify (test/e2e/ios/UITests/PhoneVerifyTests.swift).
#
# Run under the `iphone-attached` lock (and `mac-heavy` when building on the small Mac).
#
# Usage:
#   scripts/mobile/ios-phone-verify.sh [--check-only] [test_phone_1_start ...]
# Env:
#   MAC_HOST        Mac holding the attached phone (default: via bp_mac_host)
#   DEVICE          Explicit device UDID (still refused if model is Duo)
#   HUBBIN          Path to backplane-hub binary (default: native/host/target/fast/backplane-hub)
#   OUT             Output directory for JSON/PNG/logs (default: $BP_TMP/ios-phone-verify)
#   SKIP_BUILD=1    Reuse an already-built Debug-iphoneos/Backplane.app on the Mac
#   PORT            Demo hub loopback port (default: 3871); relay uses PORT+1, ctl uses PORT+2
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
. "$ROOT/scripts/lib-bptmp.sh"
. "$ROOT/scripts/lib-fleet.sh"

CHECK_ONLY=0
if [ "${1:-}" = "--check-only" ]; then
  CHECK_ONLY=1
  shift
fi

MAC_HOST=${MAC_HOST:-$(bp_mac_host)}
MAIN=$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")
M=${M:-$MAIN/build/gpui/mac-ssh}
[ -x "$M" ] || M=ssh

OUT=${OUT:-$BP_TMP/ios-phone-verify}
H=${H:-$BP_TMP/ios-phone-verify-hub}
PORT=${PORT:-3871}
RELAY_PORT=$((PORT + 1))
CTL_PORT=$((PORT + 2))
CUT_FILE="$H/cut"
HUBBIN=${HUBBIN:-$ROOT/native/host/target/fast/backplane-hub}
if [ ! -x "$HUBBIN" ] && [ -x "$MAIN/native/host/target/fast/backplane-hub" ]; then
  HUBBIN="$MAIN/native/host/target/fast/backplane-hub"
fi
D=${D:-bp-phone-verify}

mkdir -p "$OUT" "$H"

# 1. Probe attached physical phone on the Mac via devicectl JSON and enforce the no-Duo safety guard.
$M "$MAC_HOST" 'export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
f=$(mktemp /tmp/bp-devctl.XXXXXX.json)
xcrun devicectl list devices --json-output "$f" >/dev/null 2>&1 && cat "$f"
rm -f "$f"' > "$H/devctl.json"
DEV_INFO=$(python3 - "$H/devctl.json" "${DEVICE:-}" <<'PY'
import json, sys
data = json.load(open(sys.argv[1]))
want = sys.argv[2].strip().lower()
found = []
for dev in data.get("result", {}).get("devices", []):
    hw = dev.get("hardwareProperties", {})
    if hw.get("reality") != "physical":
        continue
    udid = hw.get("udid") or dev.get("identifier") or ""
    model = hw.get("marketingName") or ""
    product = hw.get("productType") or ""
    state = dev.get("connectionProperties", {}).get("tunnelState") or "unknown"
    if want and want not in (udid.lower(), (dev.get("identifier") or "").lower()):
        continue
    found.append((udid, state, f"{model} ({product})".strip()))

if not found:
    print("ERROR: no matching physical iPhone found in devicectl list devices")
    sys.exit(1)

for udid, state, desc in found:
    low = desc.lower()
    if "duo" in low or "iphone19," in low:
        print(f"REFUSED: {udid} ({desc}) is an iPhone Duo; never install directly on a Duo (TestFlight only)")
        sys.exit(2)

avail = [x for x in found if x[1] in ("available", "connected")]
pick = avail[0] if avail else found[0]
print(f"OK {pick[0]} {pick[1]} {pick[2]}")
PY
) || {
  echo "ios-phone-verify: device check failed: $DEV_INFO" >&2
  exit 1
}

DEV_UDID=$(printf '%s' "$DEV_INFO" | awk '{print $2}')
DEV_STATE=$(printf '%s' "$DEV_INFO" | awk '{print $3}')
DEV_MODEL=$(printf '%s' "$DEV_INFO" | cut -d' ' -f4-)
echo "phone on $MAC_HOST: udid=$DEV_UDID state=$DEV_STATE model=$DEV_MODEL"

if [ "$CHECK_ONLY" = 1 ]; then
  echo "hub binary: $HUBBIN ($([ -x "$HUBBIN" ] && echo present || echo MISSING))"
  [ "$DEV_STATE" = "available" ] || [ "$DEV_STATE" = "connected" ] || {
    echo "phone is $DEV_STATE (unlock/connect USB cable to $MAC_HOST before running)" >&2
    exit 3
  }
  echo "preflight ok"
  exit 0
fi

if [ "$DEV_STATE" != "available" ] && [ "$DEV_STATE" != "connected" ]; then
  echo "ios-phone-verify: phone $DEV_UDID ($DEV_MODEL) is $DEV_STATE on $MAC_HOST; plug in and unlock it first" >&2
  exit 3
fi

[ -x "$HUBBIN" ] || { echo "ios-phone-verify: missing backplane-hub binary at $HUBBIN" >&2; exit 1; }

IP=$(tailscale ip -4 | head -1)
[ -n "$IP" ] || { echo "ios-phone-verify: no Tailscale IPv4 address" >&2; exit 1; }

RELAY_PID=""
cleanup() {
  [ -n "$RELAY_PID" ] && kill "$RELAY_PID" 2>/dev/null || true
  rm -f "$CUT_FILE"
  H="$H" PORT="$PORT" "$ROOT/scripts/mobile/data-hub.sh" stop >/dev/null 2>&1 || true
}
trap cleanup EXIT

# 2. Start the throwaway demo hub (stand-in agents only, slower stream for check 2) + TCP relay for check 9.
RT=${KICAD_RT:-$(ls -d "$HOME"/.backplane-gpui-fresh/home/kicad/* 2>/dev/null | tail -1 || true)}
[ -n "$RT" ] && export BACKPLANE_KICAD_CLI="$RT/bin/kicad-cli"

rm -f "$CUT_FILE"
H="$H" PORT="$PORT" HOST=127.0.0.1 HUBBIN="$HUBBIN" \
  LINKS=1 SEARCH=1 FAVORITES=1 STANDIN=stream BP_STREAM_N=25 BP_STREAM_MS=400 \
  "$ROOT/scripts/mobile/data-hub.sh" start || {
    echo "ios-phone-verify: demo hub failed to start" >&2
    exit 1
  }

python3 "$ROOT/scripts/mobile/tcp-relay.py" "$IP" "$RELAY_PORT" 127.0.0.1 "$PORT" "$CUT_FILE" >"$OUT/relay.log" 2>&1 &
RELAY_PID=$!
sleep 1
curl -s -m3 "http://$IP:$RELAY_PORT/hello" >/dev/null || {
  echo "ios-phone-verify: relay on $IP:$RELAY_PORT did not answer" >&2
  exit 1
}

# 3. Sync sources, build + install signed Debug build on the attached phone (unless SKIP_BUILD=1), and run PhoneVerify.
$M "$MAC_HOST" "mkdir -p ~/$D/ios ~/$D/e2e ~/$D/out"
if [ "${SKIP_BUILD:-0}" != 1 ]; then
  RSYNC_RSH="$M" rsync -a --delete --exclude build --exclude signing.env --exclude Backplane/SolidCraftWeb.bundle \
    "$ROOT/mobile/ios/" "$MAC_HOST:$D/ios/"
fi
RSYNC_RSH="$M" rsync -a --delete "$ROOT/test/e2e/ios/" "$MAC_HOST:$D/e2e/"
RSYNC_RSH="$M" rsync -a "$H/home/token" "$MAC_HOST:$D/token"

TESTS="$*"
[ -n "$TESTS" ] || TESTS="test_phone_1_start test_phone_2_stream_links test_phone_3_keyboard_composer test_phone_4_busy_newest test_phone_5_model_picker test_phone_6_long_scroll test_phone_7_board_3d test_phone_8_notification test_phone_9_connection_loss"

$M "$MAC_HOST" sh -s -- "$D" "$DEV_UDID" "$IP" "$RELAY_PORT" "$CTL_PORT" "${SKIP_BUILD:-0}" "$TESTS" <<'REMOTE'
set -eu
D=$1
UDID=$2
HUB_HOST=$3
HUB_PORT=$4
CTL_PORT=$5
SKIP_BUILD=$6
TESTS=$7

export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
cd ~/"$D"/ios
[ -f signing.env ] || cp ~/backplane-ios/signing.env signing.env
. ./signing.env
: "${TEAM_ID:?signing.env must set TEAM_ID}"
: "${BUNDLE_ID:=dev.backplane.works}"

if [ "$SKIP_BUILD" != 1 ]; then
  if [ "${SKIP_SOLIDCRAFT_WEB_BUNDLE:-0}" != 1 ]; then
    sh ./stage-solidcraft-web.sh > ~/"$D"/out/stage.log 2>&1 || {
      tail -40 ~/"$D"/out/stage.log >&2
      exit 1
    }
  fi
  xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug \
    -destination "platform=iOS,id=$UDID" -derivedDataPath build/dd -allowProvisioningUpdates \
    DEVELOPMENT_TEAM="$TEAM_ID" BASE_BUNDLE_ID="$BUNDLE_ID" \
    MARKETING_VERSION="${MARKETING_VERSION:-0.18.0}" \
    SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG GPUI_NATIVE DATA_APP" build \
    > ~/"$D"/out/app-build.log 2>&1 || {
      tail -40 ~/"$D"/out/app-build.log >&2
      exit 1
    }
  xcrun devicectl device install app --device "$UDID" build/dd/Build/Products/Debug-iphoneos/Backplane.app \
    >> ~/"$D"/out/app-build.log 2>&1 || {
      tail -40 ~/"$D"/out/app-build.log >&2
      exit 1
    }
fi

cd ~/"$D"/e2e
DD=~/"$D"/e2e-dd
OUT=~/"$D"/out
rm -rf "$OUT"/phone-*.json "$OUT"/phone-*.png "$OUT"/phone-*.xcresult "$OUT"/phone-*.log

xcodebuild build-for-testing -quiet \
  -project E2E.xcodeproj -scheme BackplaneE2E -sdk iphoneos \
  -destination "platform=iOS,id=$UDID" -derivedDataPath "$DD" \
  CODE_SIGNING_ALLOWED=YES CODE_SIGN_STYLE=Automatic \
  DEVELOPMENT_TEAM="$TEAM_ID" PRODUCT_BUNDLE_IDENTIFIER="$BUNDLE_ID.e2e" \
  -allowProvisioningUpdates > "$OUT/e2e-build.log" 2>&1 || {
    tail -40 "$OUT/e2e-build.log" >&2
    exit 1
  }

rc=0
for fn in $TESTS; do
  echo "=== running $fn on $UDID ==="
  TEST_RUNNER_APP_ID="$BUNDLE_ID" \
  TEST_RUNNER_HUB_HOST="$HUB_HOST" \
  TEST_RUNNER_HUB_PORT="$HUB_PORT" \
  TEST_RUNNER_HUB_TOKEN_FILE="$HOME/$D/token" \
  TEST_RUNNER_HUB_CTL="http://$HUB_HOST:$CTL_PORT" \
  TEST_RUNNER_OUT="$OUT" \
  xcodebuild test-without-building \
    -resultBundlePath "$OUT/$fn.xcresult" \
    -project E2E.xcodeproj -scheme BackplaneE2E -sdk iphoneos \
    -destination "platform=iOS,id=$UDID" -derivedDataPath "$DD" \
    CODE_SIGNING_ALLOWED=YES DEVELOPMENT_TEAM="$TEAM_ID" \
    PRODUCT_BUNDLE_IDENTIFIER="$BUNDLE_ID.e2e" \
    -parallel-testing-enabled NO \
    -only-testing:"BackplaneE2E/PhoneVerify/$fn" \
    > "$OUT/$fn.xcodebuild.log" 2>&1 || rc=1
done
exit "$rc"
REMOTE
RC=$?

RSYNC_RSH="$M" rsync -a --exclude '*.xcresult' "$MAC_HOST:$D/out/" "$OUT/"

python3 - "$OUT" <<'PY'
import glob, json, sys
out = sys.argv[1]
files = sorted(glob.glob(out + "/phone-*.json"))
if not files:
    print("No phone-*.json results produced.")
    sys.exit(1)
passed = 0
for f in files:
    r = json.load(open(f))
    st = r.get("status", "?")
    if st == "pass":
        passed += 1
    print(f"{st:7s} {r.get('journey', f)}")
    for s in r.get("metrics", {}).get("steps", []):
        mark = "ok  " if s.get("ok") else "FAIL"
        print(f"   {mark} {s.get('do')} ({s.get('result_ms')} ms)")
print(f"Total: {passed}/{len(files)} passed (artifacts in {out})")
PY

exit "$RC"
