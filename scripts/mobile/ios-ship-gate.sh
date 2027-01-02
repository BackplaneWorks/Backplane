#!/bin/sh
# CI and every archive enter here, under the caller's Mac lock. No measurement flags in Release.
#   ios-ship-gate.sh [DERIVED_DATA]         all of it: what every archive runs before it is signed (mobile/ios/build.sh), on the sources it uploads
#   ios-ship-gate.sh DERIVED_DATA merge     what blocks a merge (ci.yml's `ios`, about 8 minutes): the unit tests and catalog checks, the Debug
#                                           Simulator build, and both phones' launch and thread-stack check (a saved thread opens at its newest message). Not the Release build, not the UI tests.
set -eu
cd "$(dirname "$0")/../.."
root=$PWD
dd=${1:-"$root/mobile/ios/build/ship-dd"}
# CI has a job timeout. Direct uploads also need a deadline when Simulator or Xcode stops answering.
exec python3 -I - "$dd" "${2:-all}" <<'PYTHON'
import os
from pathlib import Path
import signal
import subprocess
import sys

root = Path.cwd()
scripts = root / "scripts/mobile"
dd = Path(sys.argv[1]).resolve()
devices = ("iPhone 17 Pro", "iPhone Duo")
mode = sys.argv[2]
if mode not in ("all", "merge"):
    sys.exit(f"ios-ship-gate: unknown mode {mode!r} (merge, or nothing for all of it)")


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
for config in ("Debug", "Release") if mode == "all" else ("Debug",):
    conditions = ("DEBUG " if config == "Debug" else "") + "GPUI_NATIVE DATA_APP"
    print(f"Checking {config} on iPhone and iPhone Duo", flush=True)
    bounded(1200 if config == "Debug" else 1800, "xcodebuild", "-quiet", "-project", "Backplane.xcodeproj", "-scheme", "Backplane",
            "-configuration", config, "-sdk", "iphonesimulator", "-destination", "generic/platform=iOS Simulator",
            "-derivedDataPath", dd, "CODE_SIGNING_ALLOWED=NO", "COMPILER_INDEX_STORE_ENABLE=NO",
            "SWIFT_ACTIVE_COMPILATION_CONDITIONS=" + conditions, "build")
    app = dd / "Build/Products" / (config + "-iphonesimulator") / "Backplane.app"
    # Keep just one Simulator resident at a time. Each has its own deadline.
    for device in devices:
        print(f"Launch checks: {config} {device}", flush=True)
        bounded(600, "sh", scripts / "ios-stack-check.sh", app, device, LIMIT_KB="640", SECS="6",
                END="1" if config == "Debug" else "")
if mode == "all":
    bounded(1800, "sh", scripts / "ios-ui-check.sh", dd)
PYTHON
