#!/bin/sh
# CI and every archive enter here, under the caller's Mac lock. No measurement flags in Release.
set -eu
cd "$(dirname "$0")/../.."
root=$PWD
dd=${1:-"$root/mobile/ios/build/ship-dd"}
# CI has a job timeout. Direct uploads also need a deadline when Simulator or Xcode stops answering.
exec python3 -I - "$dd" <<'PYTHON'
import os
from pathlib import Path
import signal
import subprocess
import sys

root = Path.cwd()
scripts = root / "scripts/mobile"
dd = Path(sys.argv[1]).resolve()
devices = ("iPhone 17 Pro", "iPhone Duo")


def bounded(seconds, *args, **env):
    proc = subprocess.Popen(args, start_new_session=True, stdin=subprocess.DEVNULL, env={**os.environ, **env})
    try:
        result = proc.wait(timeout=seconds)
    except (subprocess.TimeoutExpired, SystemExit) as error:
        # The lock must not be released with a detached Xcode process still running.
        for sig in signals:
            signal.signal(sig, signal.SIG_IGN)
        try:
            os.killpg(proc.pid, signal.SIGTERM)
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                pass
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.wait()
        if isinstance(error, SystemExit):
            raise
        print(f"iOS gate timed out: {args[:2]}", file=sys.stderr)
        sys.exit(124)
    if result:
        sys.exit(result)


def cancel(signum, frame):
    sys.exit(128 + signum)


signals = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
for sig in signals:
    signal.signal(sig, cancel)

bounded(600, "sh", scripts / "ios-unit-tests.sh")
os.chdir(root / "mobile/ios")
for config in ("Debug", "Release"):
    conditions = ("DEBUG " if config == "Debug" else "") + "GPUI_NATIVE DATA_APP"
    print(f"Checking {config} on iPhone and iPhone Duo", flush=True)
    bounded(1200 if config == "Debug" else 1800, "xcodebuild", "-quiet", "-project", "Backplane.xcodeproj", "-scheme", "Backplane",
            "-configuration", config, "-sdk", "iphonesimulator", "-destination", "generic/platform=iOS Simulator",
            "-derivedDataPath", dd, "CODE_SIGNING_ALLOWED=NO", "COMPILER_INDEX_STORE_ENABLE=NO",
            "SWIFT_ACTIVE_COMPILATION_CONDITIONS=" + conditions, "build")
    app = dd / "Build/Products" / (config + "-iphonesimulator") / "Backplane.app"
    # Keep one Simulator resident at a time on small hosted runners. Each has its own deadline.
    for device in devices:
        print(f"Launch checks: {config} {device}", flush=True)
        bounded(600, "sh", scripts / "ios-stack-check.sh", app, device, LIMIT_KB="640", SECS="6")
bounded(1800, "sh", scripts / "ios-ui-check.sh", dd)
PYTHON
