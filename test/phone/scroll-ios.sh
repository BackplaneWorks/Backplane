#!/usr/bin/env bash
# Run under mac-heavy on a test Mac with the unsigned simulator app built.
set -eu
cd "$(dirname "$0")/../.."
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
out=$(mktemp -d "$PWD/mobile/ios/build/scroll.XXXXXX")
echo "OUT=$out"
sim=$(xcrun simctl create bp-scroll-p1 com.apple.CoreSimulator.SimDeviceType.iPhone-17 com.apple.CoreSimulator.SimRuntime.iOS-26-5)
"$HOME/.bun/bin/bun" test/phone/scroll-hub.ts 4891 > "$out/fixture.log" 2>&1 &
fixture=$!
cleanup() {
    if [ -n "${record:-}" ]; then kill -INT "$record" 2>/dev/null || true; wait "$record" || true; fi
    kill "$fixture" 2>/dev/null || true
    xcrun simctl shutdown "$sim" || true
    xcrun simctl delete "$sim"
}
trap cleanup EXIT
xcrun simctl boot "$sim"
xcrun simctl bootstatus "$sim" -b >/dev/null
kill -0 "$fixture"
cd mobile/ios
xcrun simctl io "$sim" recordVideo --codec=h264 "$out/fling.mp4" >"$out/record.log" 2>&1 &
record=$!
rc=0
xcodebuild -quiet -project Backplane.xcodeproj -scheme StreamerUI -destination "platform=iOS Simulator,id=$sim" \
    -derivedDataPath build/dd -resultBundlePath "$out/run.xcresult" -parallel-testing-enabled NO \
    SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG GPUI_NATIVE DATA_APP" MARKETING_VERSION=0.17.1 COMPILER_INDEX_STORE_ENABLE=NO -only-testing:StreamerUI/ScrollUITests/testHistory test >"$out/test.log" 2>&1 || rc=$?
kill -INT "$record" 2>/dev/null || true
wait "$record" || true
record=
tail -n 12 "$out/test.log"
cat "$out/fixture.log"
xcrun xcresulttool export attachments --path "$out/run.xcresult" --output-path "$out/frames"
exit "$rc"
