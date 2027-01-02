#!/bin/sh
# 10-check verification on the attached test iPhone (never an iPhone Duo) or on an iOS Simulator.
# Starts a throwaway desktop demo hub (stand-in agents, LINKS=1 SEARCH=1 FAVORITES=1) behind tcp-relay.py,
# builds/installs the Debug DATA_APP build, and runs BackplaneE2E/PhoneVerify
# (test/e2e/ios/UITests/PhoneVerifyTests.swift):
#   1. start time              6. scrolling a long chat
#   2. stream + first-tap link 7. board and 3D viewers
#   3. keyboard + composer     8. notifications
#   4. busy thread at newest   9. connection loss + reconnect
#   5. model picker star/Set  10. pair, read, answer, approve against desktop hub
#
# Run under `iphone-attached` (physical) and the Mac build lock.
#
# Usage:
#   scripts/mobile/ios-phone-verify.sh [--sim [DEVICE_NAME]] [--check-only] [test_phone_1_start ...]
# Env:
#   MAC_HOST        Mac holding the phone or Simulator (default: via bp_mac_host)
#   DEVICE          Explicit physical UDID (still refused if model is Duo)
#   HUBBIN          Path to backplane-hub binary (default: native/host/target/fast/backplane-hub)
#   OUT             Output directory for JSON/PNG/logs (default: $BP_TMP/ios-phone-verify[-sim])
#   SKIP_BUILD=1    Reuse an already-built Backplane.app on the Mac (APP_DIR overrides its ios dir)
#   PORT            Demo hub loopback port (default: 3871); relay uses PORT+1, ctl uses PORT+2
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
. "$ROOT/scripts/lib-bptmp.sh"
. "$ROOT/scripts/lib-fleet.sh"

MODE=physical
SIM_DEVICE="iPhone 17 Pro"
CHECK_ONLY=0
while [ $# -gt 0 ]; do
  case "$1" in
    --sim)
      MODE=simulator
      shift
      if [ $# -gt 0 ]; then
        case "$1" in
          --*|test_phone_*) ;;
          *) SIM_DEVICE=$1; shift ;;
        esac
      fi
      ;;
    --check-only)
      CHECK_ONLY=1
      shift
      ;;
    *)
      break
      ;;
  esac
done

MAC_HOST=${MAC_HOST:-$(bp_mac_host)}
MAIN=$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")
M=${M:-$MAIN/build/gpui/mac-ssh}
[ -x "$M" ] || M=ssh

SUFFIX=""; [ "$MODE" = simulator ] && SUFFIX="-sim"
OUT=${OUT:-$BP_TMP/ios-phone-verify$SUFFIX}
H=${H:-$BP_TMP/ios-phone-verify-hub$SUFFIX}
PORT=${PORT:-3871}
RELAY_PORT=$((PORT + 1))
CTL_PORT=$((PORT + 2))
CUT_FILE="$H/cut"
HUBBIN=${HUBBIN:-$ROOT/native/host/target/fast/backplane-hub}
if [ ! -x "$HUBBIN" ] && [ -x "$MAIN/native/host/target/fast/backplane-hub" ]; then
  HUBBIN="$MAIN/native/host/target/fast/backplane-hub"
fi
D=${D:-bp-phone-verify$SUFFIX}

mkdir -p "$OUT" "$H"

DEV_UDID=""
DEV_STATE=""
DEV_MODEL=""

if [ "$MODE" = physical ]; then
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
  echo "[PHYSICAL] phone on $MAC_HOST: udid=$DEV_UDID state=$DEV_STATE model=$DEV_MODEL"
else
  DEV_MODEL="$SIM_DEVICE (Simulator)"
  DEV_STATE="simulator"
  echo "[SIMULATOR] target on $MAC_HOST: $DEV_MODEL"
fi

if [ "$CHECK_ONLY" = 1 ]; then
  echo "hub binary: $HUBBIN ($([ -x "$HUBBIN" ] && echo present || echo MISSING))"
  if [ "$MODE" = physical ] && [ "$DEV_STATE" != "available" ] && [ "$DEV_STATE" != "connected" ]; then
    echo "phone is $DEV_STATE (unlock/connect USB cable to $MAC_HOST before running, or pass --sim)" >&2
    exit 3
  fi
  echo "preflight ok ($MODE)"
  exit 0
fi

if [ "$MODE" = physical ] && [ "$DEV_STATE" != "available" ] && [ "$DEV_STATE" != "connected" ]; then
  echo "ios-phone-verify: phone $DEV_UDID ($DEV_MODEL) is $DEV_STATE on $MAC_HOST; plug in and unlock it, or pass --sim" >&2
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

# 2. Start the throwaway desktop demo hub (stand-in agents only, slower stream for check 2) + TCP relay for check 9.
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

# 3. Sync sources and run PhoneVerify on either the attached physical iPhone or an ephemeral Simulator.
$M "$MAC_HOST" "mkdir -p ~/$D/ios ~/$D/e2e ~/$D/out"
if [ "${SKIP_BUILD:-0}" != 1 ]; then
  RSYNC_RSH="$M" rsync -a --delete --exclude build --exclude signing.env --exclude Backplane/SolidCraftWeb.bundle \
    "$ROOT/mobile/ios/" "$MAC_HOST:$D/ios/"
fi
RSYNC_RSH="$M" rsync -a --delete "$ROOT/test/e2e/ios/" "$MAC_HOST:$D/e2e/"
RSYNC_RSH="$M" rsync -a "$H/home/token" "$MAC_HOST:$D/token"

TESTS="$*"
[ -n "$TESTS" ] || TESTS="test_phone_1_start test_phone_2_stream_links test_phone_3_keyboard_composer test_phone_4_busy_newest test_phone_5_model_picker test_phone_6_long_scroll test_phone_7_board_3d test_phone_8_notification test_phone_9_connection_loss test_phone_10_pair_read_answer_approve test_phone_11_home_needs_open"

APP_DIR=${APP_DIR:-$D/ios}
APP_PATH_OVERRIDE=${APP_PATH:-}

RC=0
$M "$MAC_HOST" sh -s -- "$MODE" "$D" "$APP_DIR" "$DEV_UDID" "$SIM_DEVICE" "$DEV_MODEL" "$IP" "$RELAY_PORT" "$CTL_PORT" "${SKIP_BUILD:-0}" "$TESTS" "$APP_PATH_OVERRIDE" <<'REMOTE' || RC=$?
set -eu
MODE=$1
D=$2
APP_DIR=$3
UDID=$4
SIM_DEVICE=$5
DEV_MODEL=$6
HUB_HOST=$7
HUB_PORT=$8
CTL_PORT=$9
shift 9
SKIP_BUILD=$1
TESTS=$2
APP_PATH_OVERRIDE=${3:-}

export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
OUT=~/"$D"/out
DD=~/"$D"/e2e-dd
rm -rf "$OUT"/phone-*.json "$OUT"/phone-*.png "$OUT"/phone-*.xcresult "$OUT"/phone-*.log "$OUT"/att-*

if [ "$MODE" = physical ]; then
  cd ~/"$APP_DIR"
  [ -f signing.env ] || cp ~/backplane-ios/signing.env signing.env
  . ./signing.env
  : "${TEAM_ID:?signing.env must set TEAM_ID}"
  : "${BUNDLE_ID:=dev.backplane.works}"
  # Dedicated test bundle ID so a Debug test build never shares the TestFlight bundle ID or its pairings.
  VERIFY_BUNDLE_ID="$BUNDLE_ID.verify"

  # Ironclad fail-closed app guard: list ALL installed apps (including TestFlight) via devicectl JSON;
  # refuse if the list cannot be read, is empty, or contains BUNDLE_ID. No override flag; never uninstalls.
  check_phone_apps_safe() {
    af=$(mktemp /tmp/bp-apps.XXXXXX.json)
    if ! xcrun devicectl device info apps --device "$UDID" --include-all-apps --json-output "$af" </dev/null >/dev/null 2>&1; then
      rm -f "$af"
      echo "REFUSED: cannot read installed apps on $UDID; refusing physical run to protect existing apps/pairings" >&2
      exit 4
    fi
    python3 - "$af" "$BUNDLE_ID" <<'PY' || { rm -f "$af"; exit 4; }
import json, sys
data = json.load(open(sys.argv[1]))
prod = sys.argv[2]
apps = data.get("result", {}).get("apps")
if not isinstance(apps, list) or len(apps) == 0:
    print("REFUSED: devicectl apps JSON missing or empty result.apps list", file=sys.stderr)
    sys.exit(4)
for app in apps:
    bid = app.get("bundleIdentifier") or ""
    if bid == prod:
        print(f"REFUSED: {prod} is installed on this phone (existing/TestFlight app); refusing to run", file=sys.stderr)
        sys.exit(4)
PY
    rm -f "$af"
  }

  # Check 1: before building.
  check_phone_apps_safe

  if [ "$SKIP_BUILD" != 1 ]; then
    if [ "${SKIP_SOLIDCRAFT_WEB_BUNDLE:-0}" != 1 ]; then
      sh ./stage-solidcraft-web.sh </dev/null > "$OUT/stage.log" 2>&1 || { tail -40 "$OUT/stage.log" >&2; exit 1; }
    fi
    xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug \
      -destination "platform=iOS,id=$UDID" -derivedDataPath build/dd -allowProvisioningUpdates \
      DEVELOPMENT_TEAM="$TEAM_ID" BASE_BUNDLE_ID="$VERIFY_BUNDLE_ID" \
      MARKETING_VERSION="${MARKETING_VERSION:-0.18.0}" \
      SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG GPUI_NATIVE DATA_APP" build \
      </dev/null > "$OUT/app-build.log" 2>&1 || { tail -40 "$OUT/app-build.log" >&2; exit 1; }
    # Check 2: again right before installing.
    check_phone_apps_safe
    xcrun devicectl device install app --device "$UDID" build/dd/Build/Products/Debug-iphoneos/Backplane.app \
      </dev/null >> "$OUT/app-build.log" 2>&1 || { tail -40 "$OUT/app-build.log" >&2; exit 1; }
  fi

  cd ~/"$D"/e2e
  xcodebuild build-for-testing -quiet \
    -project E2E.xcodeproj -scheme BackplaneE2E -sdk iphoneos \
    -destination "platform=iOS,id=$UDID" -derivedDataPath "$DD" \
    CODE_SIGNING_ALLOWED=YES CODE_SIGN_STYLE=Automatic \
    DEVELOPMENT_TEAM="$TEAM_ID" PRODUCT_BUNDLE_IDENTIFIER="$VERIFY_BUNDLE_ID.e2e" \
    -allowProvisioningUpdates </dev/null > "$OUT/e2e-build.log" 2>&1 || { tail -40 "$OUT/e2e-build.log" >&2; exit 1; }

  # Demo hub token passed as value (never logged) because the physical runner cannot read Mac file paths.
  DEMO_TOKEN=$(cat "$HOME/$D/token")
  rc=0
  for fn in $TESTS; do
    echo "=== [PHYSICAL] running $fn on $UDID ($VERIFY_BUNDLE_ID) ==="
    TEST_RUNNER_TARGET_KIND=physical \
    TEST_RUNNER_TARGET_DEVICE="$DEV_MODEL" \
    TEST_RUNNER_APP_ID="$VERIFY_BUNDLE_ID" \
    TEST_RUNNER_HUB_HOST="$HUB_HOST" \
    TEST_RUNNER_HUB_PORT="$HUB_PORT" \
    TEST_RUNNER_HUB_TOKEN="$DEMO_TOKEN" \
    TEST_RUNNER_HUB_CTL="http://$HUB_HOST:$CTL_PORT" \
    xcodebuild test-without-building \
      -resultBundlePath "$OUT/$fn.xcresult" \
      -project E2E.xcodeproj -scheme BackplaneE2E -sdk iphoneos \
      -destination "platform=iOS,id=$UDID" -derivedDataPath "$DD" \
      CODE_SIGNING_ALLOWED=YES DEVELOPMENT_TEAM="$TEAM_ID" \
      PRODUCT_BUNDLE_IDENTIFIER="$VERIFY_BUNDLE_ID.e2e" \
      -parallel-testing-enabled NO \
      -only-testing:"BackplaneE2E/PhoneVerify/$fn" \
      </dev/null > "$OUT/$fn.xcodebuild.log" 2>&1 || rc=1

    # Extract JSON and PNG XCTAttachments out of the .xcresult bundle onto the Mac.
    if [ -d "$OUT/$fn.xcresult" ]; then
      att_dir="$OUT/att-$fn"
      mkdir -p "$att_dir"
      if xcrun xcresulttool export attachments --path "$OUT/$fn.xcresult" --output-path "$att_dir" </dev/null >/dev/null 2>&1; then
        python3 - "$att_dir" "$OUT" <<'PY' || true
import json, os, shutil, sys
att_dir, out_dir = sys.argv[1], sys.argv[2]
mf = os.path.join(att_dir, "manifest.json")
if not os.path.isfile(mf):
    sys.exit(0)
for entry in json.load(open(mf)):
    for att in entry.get("attachments", []):
        src = os.path.join(att_dir, att.get("exportedFileName", ""))
        name = os.path.basename(att.get("suggestedHumanReadableName", ""))
        if name.startswith("phone-") and (name.endswith(".json") or name.endswith(".png")) and os.path.isfile(src):
            shutil.copy2(src, os.path.join(out_dir, name))
PY
      fi
    fi
  done
  exit "$rc"
else
  # Simulator mode: ephemeral simulator, always shut down and deleted on exit.
  cd ~/"$APP_DIR"
  if [ "$SKIP_BUILD" != 1 ]; then
    if [ "${SKIP_SOLIDCRAFT_WEB_BUNDLE:-0}" != 1 ]; then
      sh ./stage-solidcraft-web.sh </dev/null > "$OUT/stage.log" 2>&1 || { tail -40 "$OUT/stage.log" >&2; exit 1; }
    fi
    xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug \
      -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath build/dd \
      CODE_SIGNING_ALLOWED=NO MARKETING_VERSION="${MARKETING_VERSION:-0.18.0}" \
      SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG GPUI_NATIVE DATA_APP" build \
      </dev/null > "$OUT/app-build.log" 2>&1 || { tail -40 "$OUT/app-build.log" >&2; exit 1; }
  fi
  APP_PATH=${APP_PATH_OVERRIDE:-$HOME/$APP_DIR/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app}
  [ -d "$APP_PATH" ] || { echo "missing simulator app at $APP_PATH" >&2; exit 1; }

  SIM_UDID=$(xcrun simctl create "bp-phone-verify" "$SIM_DEVICE" </dev/null)
  trap 'xcrun simctl shutdown "$SIM_UDID" </dev/null >/dev/null 2>&1 || true; xcrun simctl delete "$SIM_UDID" </dev/null >/dev/null 2>&1 || true' EXIT
  xcrun simctl boot "$SIM_UDID" </dev/null >/dev/null 2>&1 || true
  xcrun simctl bootstatus "$SIM_UDID" -b </dev/null >/dev/null 2>&1
  xcrun simctl install "$SIM_UDID" "$APP_PATH" </dev/null

  cd ~/"$D"/e2e
  xcodebuild build-for-testing -quiet \
    -project E2E.xcodeproj -scheme BackplaneE2E -sdk iphonesimulator \
    -destination "platform=iOS Simulator,id=$SIM_UDID" -derivedDataPath "$DD" \
    CODE_SIGNING_ALLOWED=NO </dev/null > "$OUT/e2e-build.log" 2>&1 || { tail -40 "$OUT/e2e-build.log" >&2; exit 1; }

  rc=0
  for fn in $TESTS; do
    echo "=== [SIMULATOR] running $fn on $SIM_DEVICE ($SIM_UDID) ==="
    xcrun simctl terminate "$SIM_UDID" dev.backplane.gpui </dev/null >/dev/null 2>&1 || true
    TEST_RUNNER_TARGET_KIND=simulator \
    TEST_RUNNER_TARGET_DEVICE="$DEV_MODEL" \
    TEST_RUNNER_APP_ID="dev.backplane.gpui" \
    TEST_RUNNER_HUB_HOST="$HUB_HOST" \
    TEST_RUNNER_HUB_PORT="$HUB_PORT" \
    TEST_RUNNER_HUB_TOKEN_FILE="$HOME/$D/token" \
    TEST_RUNNER_HUB_CTL="http://$HUB_HOST:$CTL_PORT" \
    TEST_RUNNER_OUT="$OUT" \
    xcodebuild test-without-building \
      -resultBundlePath "$OUT/$fn.xcresult" \
      -project E2E.xcodeproj -scheme BackplaneE2E -sdk iphonesimulator \
      -destination "platform=iOS Simulator,id=$SIM_UDID" -derivedDataPath "$DD" \
      CODE_SIGNING_ALLOWED=NO -parallel-testing-enabled NO \
      -only-testing:"BackplaneE2E/PhoneVerify/$fn" \
      </dev/null > "$OUT/$fn.xcodebuild.log" 2>&1 || rc=1
  done
  exit "$rc"
fi
REMOTE

RSYNC_RSH="$M" rsync -a --exclude '*.xcresult' "$MAC_HOST:$D/out/" "$OUT/"

python3 - "$OUT" "$MODE" "$DEV_MODEL" <<'PY'
import glob, json, sys
out, mode, dev = sys.argv[1], sys.argv[2], sys.argv[3]
files = sorted(glob.glob(out + "/phone-*.json"))
if not files:
    print(f"No phone-*.json results produced ({mode}: {dev}).")
    sys.exit(1)
passed = 0
results = []
tag = "SIMULATOR" if mode == "simulator" else "PHYSICAL"
for f in files:
    r = json.load(open(f))
    r["target"] = mode
    r["device"] = dev
    json.dump(r, open(f, "w"), indent=2, sort_keys=True)
    results.append(r)
    st = r.get("status", "?")
    if st == "pass":
        passed += 1
    print(f"[{tag}] {st:7s} {r.get('journey', f)}")
    for s in r.get("metrics", {}).get("steps", []):
        mark = "ok  " if s.get("ok") else "FAIL"
        print(f"   {mark} {s.get('do')} ({s.get('result_ms')} ms)")
json.dump({"target": mode, "device": dev, "passed": passed, "total": len(files), "results": results},
          open(out + "/summary.json", "w"), indent=2)
print(f"[{tag}] Total: {passed}/{len(files)} passed on {dev} (artifacts in {out})")
PY

exit "$RC"
