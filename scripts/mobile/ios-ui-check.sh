#!/bin/sh
# StreamerUI builds its target app. Use the same Debug conditions and DerivedData as the stack check.
set -eu
dd=${1:?DerivedData directory required}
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
  echo "Booting $model for UI tests"
  device=$(xcrun simctl create bp-ship-ui "$model")
  xcrun simctl bootstatus "$device" -b >/dev/null
  result="$work/$device.xcresult"
  echo "UI: $model $*"
  xcodebuild -project Backplane.xcodeproj -scheme StreamerUI -destination "platform=iOS Simulator,id=$device" \
    -derivedDataPath "$dd" -parallel-testing-enabled NO -resultBundlePath "$result" \
    SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG GPUI_NATIVE DATA_APP" COMPILER_INDEX_STORE_ENABLE=NO "$@" test || {
    rc=$?
    # A runner restart can leave just the failed test name on stdout.
    # Show the result before cleanup, preserving xcodebuild's failure even if the bundle is incomplete.
    xcrun xcresulttool get test-results summary --path "$result" >&2 || true
    exit "$rc"
  }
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
  -only-testing:StreamerUI/LinkStreamUITests/testOneOpenPerTap \
  -only-testing:StreamerUI/ShipGateUITests/testLatestDuringFling -only-testing:StreamerUI/ShipGateUITests/testRoomResume \
  -only-testing:StreamerUI/ShipGateUITests/testOpensAtEnd
run_ui "iPhone Duo" -only-testing:StreamerUI/ShipGateUITests/testPhone -only-testing:StreamerUI/ShipGateUITests/testOpensAtEnd
run_ui "iPad Pro 13-inch (M4)" -only-testing:StreamerUI/ShipGateUITests/testDuoFrames
