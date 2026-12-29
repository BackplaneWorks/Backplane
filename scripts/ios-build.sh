#!/bin/sh
# Build the GPUI iOS app on the Mac (run under the mac-heavy lock). Usage: [ADHOC=1] ios-build.sh [clean|release]
# The data/1 app (DataApp is @main, under DATA_APP; without it nothing links). ADHOC=1: the Debug simulator build is ad-hoc signed so its entitlements (the keychain, which holds a pairing) are embedded; unsigned,
# every keychain call fails with -34018 and a pairing made from an invitation is lost
# release: an optimised (Release) simulator build with GPUI_NATIVE and BP_MEASURE (the measurement hooks: the pairing link from the
# environment, BPPerf and Boot marks), in build/ddr; the Debug build stays in build/dd.
# Exits as xcodebuild does. Its whole log stays on the Mac: ~/bp-gpui-ios/ios/build/ios-build.log (ios-build-release.log).
cd "$(dirname "$0")/.." || exit 1
. "$PWD/scripts/lib-fleet.sh"
HOST=$(bp_mac_host)
M=build/gpui/mac-ssh
RSYNC_RSH=$PWD/$M rsync -rlpgoD --checksum --delete --exclude build --exclude signing.env --exclude Backplane/SolidCraftWeb.bundle mobile/ios/ "$HOST:bp-gpui-ios/ios/" || exit 1
$M "$HOST" '
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
cd ~/bp-gpui-ios/ios || exit 1
if [ "${SKIP_SOLIDCRAFT_WEB_BUNDLE:-0}" != 1 ]; then
  sh ./stage-solidcraft-web.sh || exit 1
fi
SIGNARGS="CODE_SIGNING_ALLOWED=NO"; [ "'"$ADHOC"'" = 1 ] && SIGNARGS="CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=-"
CONDS="OTHER_SWIFT_FLAGS=-DDATA_APP"; LOG=build/ios-build.log; mkdir -p build
[ "'"$1"'" = clean ] && rm -rf build/dd
S=$(date +%s)
if [ "'"$1"'" = release ]; then
LOG=build/ios-build-release.log; APP=build/ddr/Build/Products/Release-iphonesimulator/Backplane.app
xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Release -sdk iphonesimulator \
  -destination "generic/platform=iOS Simulator" -derivedDataPath build/ddr CODE_SIGNING_ALLOWED=NO COMPILER_INDEX_STORE_ENABLE=NO $CONDS \
  SWIFT_ACTIVE_COMPILATION_CONDITIONS="GPUI_NATIVE BP_MEASURE" build > $LOG 2>&1; RC=$?
else
APP=build/dd/Build/Products/Debug-iphonesimulator/Backplane.app
xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator \
  -destination "generic/platform=iOS Simulator" -derivedDataPath build/dd COMPILER_INDEX_STORE_ENABLE=NO $SIGNARGS $CONDS build > $LOG 2>&1; RC=$?
fi
if [ $RC = 0 ]; then tail -60 $LOG; du -sh $APP; else grep -E "error:|Undefined symbols" -A3 $LOG | head -60; echo "BUILD FAILED: xcodebuild ended with $RC; an app still in build/ is an older one"; fi
echo "build seconds: $(( $(date +%s) - S )); whole log on the Mac: $PWD/$LOG"
exit $RC
'
