#!/bin/sh
# Sign in with Backplane Enterprise and connect to a Cloud Hub on the iOS Simulator (scripts/mobile/ios-enterprise-mac.sh on the Mac, its own folder and
# Simulator), against an Enterprise server running on this machine: its port is forwarded to the Mac for the run. The shots come back to OUT.
# usage: SERVER=http://127.0.0.1:18280 TOKEN_FILE=/tmp/mobile-rig/token scripts/mobile/ios-enterprise-journey.sh [OUT]
#        (hold the mac-heavy lock; needs the ssh wrapper build/gpui/mac-ssh of the main checkout; the rig: backplane-enterprise e2e/mobile-hub)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); MAIN=${MAIN:-$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")}; M=${M:-$MAIN/build/gpui/mac-ssh}
. "$ROOT/scripts/lib-fleet.sh"; MAC_HOST=$(bp_mac_host)
D=${D:-bp-enterprise-ios}; OUT=${1:-${BP_TMP:-$HOME/.cache/bp-tmp}/ios-enterprise}; SIM=${SIM:-bp-enterprise}
SERVER=${SERVER:-http://127.0.0.1:18280}; TOKEN_FILE=${TOKEN_FILE:-/tmp/mobile-rig/token}; PORT=${SERVER##*:}
[ -s "$TOKEN_FILE" ] || { echo "no account token at $TOKEN_FILE" >&2; exit 2; }
RSYNC_RSH=$M rsync -a --delete --exclude build $ROOT/mobile/ios/ "$MAC_HOST":$D/ios/ || exit 1
RSYNC_RSH=$M rsync -a $ROOT/scripts/mobile/ios-enterprise-mac.sh "$MAC_HOST":$D/ || exit 1
RSYNC_RSH=$M rsync -a --chmod=600 "$TOKEN_FILE" "$MAC_HOST":$D/token || exit 1
$M -R "$PORT:127.0.0.1:$PORT" "$MAC_HOST" '
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
# signed to run locally (not CODE_SIGNING_ALLOWED=NO): an unsigned app has no Keychain, and the account token lives there
cd ~/'$D'/ios && xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
  -derivedDataPath build/dd CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=NO DEVELOPMENT_TEAM= OTHER_SWIFT_FLAGS=-DDATA_APP SWIFT_ACTIVE_COMPILATION_CONDITIONS="GPUI_NATIVE DEBUG" build 2>&1 | grep -E "error:" | head -30
U=$(xcrun simctl list devices | grep "'$SIM' (" | head -1 | sed -E "s/.*\(([0-9A-F-]{36})\).*/\1/")
[ -n "$U" ] || U=$(xcrun simctl create '$SIM' "iPhone 17")
sh ~/'$D'/ios-enterprise-mac.sh ~/'$D' "$U" '$SERVER'; r=$?; xcrun simctl shutdown "$U" 2>/dev/null; exit $r
'; r=$?
mkdir -p "$OUT"; RSYNC_RSH=$M rsync -a "$MAC_HOST":$D/out/ "$OUT/"
echo "shots in $OUT"; exit $r
