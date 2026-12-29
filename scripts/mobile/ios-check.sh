#!/bin/sh
# Compile-check the iOS data app on the Mac (own folder there, simulator Debug, DATA_APP): rsync mobile/ios, xcodebuild, print the errors. Nothing is run or installed.
# usage: scripts/mobile/ios-check.sh        (needs the ssh wrapper build/gpui/mac-ssh of the main checkout)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); MAIN=${MAIN:-$(dirname "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)")}; M=${M:-$MAIN/build/gpui/mac-ssh}; D=${D:-bp-gpui-ios-mobile}
. "$ROOT/scripts/lib-fleet.sh"; MAC_HOST=$(bp_mac_host)
RSYNC_RSH=$M rsync -rlpgoD --checksum --delete --exclude build $ROOT/mobile/ios/ "$MAC_HOST":$D/ios/ || exit 1
$M "$MAC_HOST" '
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
cd ~/'$D'/ios || exit 1
S=$(date +%s)
xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
  -derivedDataPath build/dd CODE_SIGNING_ALLOWED=NO COMPILER_INDEX_STORE_ENABLE=NO OTHER_SWIFT_FLAGS=-DDATA_APP SWIFT_ACTIVE_COMPILATION_CONDITIONS="GPUI_NATIVE DEBUG" build 2>&1 | grep -E "error:|warning: .*Data|BUILD|\*\* " | head -60
echo "build seconds: $(( $(date +%s) - S ))"
'
