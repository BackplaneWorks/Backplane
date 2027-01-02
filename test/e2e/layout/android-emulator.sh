#!/bin/bash
# An emulator of this job's own around a command, on our Linux runner: its image carries the SDK, the emulator and the API 34 system image, read-only
# (scripts/ci-linux/Dockerfile.ci), and /dev/kvm is passed in. The device is made in the job's temp directory and gone with it.
#   android-emulator.sh COMMAND [ARGS...]     the command sees one booted device, emulator-5554; its exit status is this script's
set -euo pipefail
: "${ANDROID_HOME:?}" "${RUNNER_TEMP:?}"
[ -w /dev/kvm ] || { echo "::error::no /dev/kvm for this account: the emulator would take hours"; exit 1; }
export ANDROID_AVD_HOME="$RUNNER_TEMP/avd" ANDROID_EMULATOR_HOME="$RUNNER_TEMP/emu"; mkdir -p "$ANDROID_AVD_HOME" "$ANDROID_EMULATOR_HOME"
log="$RUNNER_TEMP/emulator.log"
echo no | avdmanager create avd --force -n ci --package 'system-images;android-34;google_apis;x86_64' --device pixel_6 > "$log" 2>&1 || { cat "$log"; exit 1; }
emulator -port 5554 -avd ci -no-window -gpu swiftshader_indirect -no-snapshot -noaudio -no-boot-anim -memory 3072 -cores 3 >> "$log" 2>&1 & emu=$!
stop() { adb -s emulator-5554 emu kill > /dev/null 2>&1 || true; for _ in $(seq 20); do kill -0 "$emu" 2>/dev/null || break; sleep 1; done; kill -9 "$emu" 2>/dev/null || true; adb kill-server > /dev/null 2>&1 || true; }
trap stop EXIT
booted() { [ "$(timeout 10 adb -s emulator-5554 shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = 1 ]; }
for _ in $(seq 150); do
  booted && break
  kill -0 "$emu" 2>/dev/null || { echo "::error::the emulator ended while booting"; tail -40 "$log"; exit 1; }
  sleep 2
done
booted || { echo "::error::the emulator did not boot in 5 minutes"; tail -40 "$log"; exit 1; }
"$@"
