#!/bin/sh
# CI and every archive enter here, under the caller's Mac lock. No measurement flags in Release.
set -eu
cd "$(dirname "$0")/../.."
root=$PWD
dd=${1:-"$root/mobile/ios/build/ship-dd"}
sh scripts/mobile/ios-unit-tests.sh
cd mobile/ios
for config in Debug Release; do
  conditions="GPUI_NATIVE DATA_APP"
  if [ "$config" = Debug ]; then conditions="DEBUG $conditions"; fi
  echo "Checking $config on iPhone and iPhone Duo"
  xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration "$config" \
    -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath "$dd" \
    CODE_SIGNING_ALLOWED=NO COMPILER_INDEX_STORE_ENABLE=NO SWIFT_ACTIVE_COMPILATION_CONDITIONS="$conditions" build
  LIMIT_KB=640 SECS=6 sh "$root/scripts/mobile/ios-stack-check.sh" \
    "$dd/Build/Products/$config-iphonesimulator/Backplane.app" "iPhone 17 Pro" "iPhone Duo"
done
sh "$root/scripts/mobile/ios-ui-check.sh" "$dd/Build/Products/Debug-iphonesimulator/Backplane.app"
