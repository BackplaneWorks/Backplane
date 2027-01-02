#!/bin/bash
# The Android app on a Boat box (run there by scripts/boat-job.sh): the SDK once (the box keeps its disk), then the unit tests and the debug APK
# in one Gradle run, which compiles once for both. Arguments go to Gradle (-Pbp.appId=... for a test app beside the installed one).
#   scripts/boat-job.sh --artifact out-android -- bash scripts/boat-android.sh [GRADLE ARGS...]
set -euo pipefail
export ANDROID_HOME=$HOME/android-sdk ANDROID_SDK_ROOT=$HOME/android-sdk
J=/usr/lib/jvm/java-17-openjdk-amd64
# a box whose packages are in a bad state still builds: the JDK goes in the home folder then, and Python unpacks the SDK tools
if ! [ -x $J/bin/javac ]; then
  J=$HOME/jdk-17
  if ! [ -x "$J/bin/javac" ]; then
    rm -rf "$J" "$J.new"; mkdir -p "$J.new"
    curl -sSfL https://api.adoptium.net/v3/binary/latest/17/ga/linux/x64/jdk/hotspot/normal/eclipse | tar -xz -C "$J.new" --strip-components=1
    mv "$J.new" "$J"
  fi
fi
export JAVA_HOME=$J
S=$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager
if ! [ -x "$S" ]; then
  mkdir -p "$ANDROID_HOME/cmdline-tools"; t=$(mktemp -d)
  curl -sSfLo "$t/t.zip" https://dl.google.com/android/repository/commandlinetools-linux-13114758_latest.zip
  python3 -m zipfile -e "$t/t.zip" "$t"; chmod +x "$t"/cmdline-tools/bin/*; mv "$t/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
fi
if ! [ -d "$ANDROID_HOME/platforms/android-36" ] || ! [ -d "$ANDROID_HOME/build-tools/36.0.0" ]; then
  (yes || true) | "$S" --licenses > /dev/null 2>&1 || true
  "$S" --install "platforms;android-36" "build-tools;36.0.0" > /dev/null
fi
out=$PWD/out-android; mkdir -p "$out"
rc=0; (cd mobile/android && ./gradlew --no-daemon --build-cache --parallel --continue "$@" testDebugUnitTest assembleDebug) || rc=$?
cp mobile/android/app/build/outputs/apk/debug/app-debug.apk "$out/" 2>/dev/null || echo "no APK"
cp -r mobile/android/app/build/test-results/testDebugUnitTest "$out/tests" 2>/dev/null || echo "no test results"
exit $rc
