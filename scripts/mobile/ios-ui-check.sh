#!/bin/sh
# The UI test bundle has no target dependency. Install the same Debug product the stack check exercised.
set -eu
app=${1:?Debug simulator app required}
work=$(mktemp -d)
device=
cleanup() {
  if [ -n "$device" ]; then xcrun simctl delete "$device" || true; fi
  rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
cd "$(dirname "$0")/../../mobile/ios"
run_ui() {
  model=$1; shift
  device=$(xcrun simctl create bp-ship-ui "$model")
  xcrun simctl bootstatus "$device" -b >/dev/null
  xcrun simctl install "$device" "$app"
  result="$work/$device.xcresult"
  echo "UI: $model $*"
  xcodebuild -quiet -project Backplane.xcodeproj -scheme StreamerUI -destination "platform=iOS Simulator,id=$device" \
    -derivedDataPath "$work/dd" -parallel-testing-enabled NO -resultBundlePath "$result" \
    COMPILER_INDEX_STORE_ENABLE=NO "$@" test
  # An empty selection or skipped keyboard test can still leave xcodebuild green.
  xcrun xcresulttool get test-results summary --path "$result" > "$work/summary"
  python3 - "$work/summary" "$#" <<'PY'
import json, sys
summary = json.load(open(sys.argv[1]))
if summary["passedTests"] != int(sys.argv[2]) or summary["skippedTests"] or summary["failedTests"]:
    sys.exit(f"Missing, skipped or failed UI coverage: {summary}")
PY
  xcrun simctl delete "$device"
  device=
}
run_ui "iPhone 17 Pro" -only-testing:StreamerUI/ShipGateUITests/testPhone \
  -only-testing:StreamerUI/ShipGateUITests/testLatestDuringFling -only-testing:StreamerUI/ShipGateUITests/testRoomResume
run_ui "iPhone Duo" -only-testing:StreamerUI/ShipGateUITests/testPhone
run_ui "iPad Pro 13-inch (M4)" -only-testing:StreamerUI/ShipGateUITests/testDuoFrames
