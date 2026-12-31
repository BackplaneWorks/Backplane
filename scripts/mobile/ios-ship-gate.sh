#!/bin/sh
# CI and every archive enter here, under the caller's Mac lock. No measurement flags in Release.
set -eu
cd "$(dirname "$0")/../.."
root=$PWD
dd=${1:-"$root/mobile/ios/build/ship-dd"}
# CI has a job timeout. Direct uploads also need a deadline when Simulator or Xcode stops answering.
bounded() {
  python3 -I - "$@" <<'PYTHON'
import os, signal, subprocess, sys
proc = subprocess.Popen(sys.argv[2:], start_new_session=True, stdin=subprocess.DEVNULL)
try:
    sys.exit(proc.wait(timeout=int(sys.argv[1])))
except subprocess.TimeoutExpired:
    print(f"iOS gate timed out: {sys.argv[2:4]}", file=sys.stderr)
    os.killpg(proc.pid, signal.SIGTERM)
    try:
        proc.wait(timeout=15)
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
    sys.exit(124)
PYTHON
}
bounded 600 sh scripts/mobile/ios-unit-tests.sh
cd mobile/ios
for config in Debug Release; do
  conditions="GPUI_NATIVE DATA_APP"
  if [ "$config" = Debug ]; then conditions="DEBUG $conditions"; fi
  echo "Checking $config on iPhone and iPhone Duo"
  bounded 1200 xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration "$config" \
    -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath "$dd" \
    CODE_SIGNING_ALLOWED=NO COMPILER_INDEX_STORE_ENABLE=NO SWIFT_ACTIVE_COMPILATION_CONDITIONS="$conditions" build
  LIMIT_KB=640 SECS=6 bounded 600 sh "$root/scripts/mobile/ios-stack-check.sh" \
    "$dd/Build/Products/$config-iphonesimulator/Backplane.app" "iPhone 17 Pro" "iPhone Duo"
done
bounded 900 sh "$root/scripts/mobile/ios-ui-check.sh" "$dd/Build/Products/Debug-iphonesimulator/Backplane.app"
