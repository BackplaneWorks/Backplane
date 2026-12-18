#!/bin/bash
# Runs on a Boat box, from the repo root: builds what the phones' pictures of a swarm across machines need from this tree and leaves it under
# out/swarm-mobile/ for the job to bring back: the hub (stripped) and the Android debug app with its unit tests run. The pictures themselves are
# taken where the emulator and the simulator are (test/e2e/swarm_xmachine_android.py, test/e2e/swarm_xmachine_ios.py).
set -u
[ -n "${CI:-}" ] || { echo "swarm_xmachine_mobile_boat_inner.sh: runs on a Boat box, not here" >&2; exit 3; }
O=$PWD/out/swarm-mobile; mkdir -p "$O"
(cd native/host && BP_NO_BOAT=1 ../../scripts/cargo-q build --offline -j 1 --bin backplane-hub) > "$O/build-hub.log" 2>&1 || { tail -30 "$O/build-hub.log"; echo "mobile: the hub did not build"; exit 2; }
HUB=$(ls -t "${CARGO_TARGET_DIR:-native/host/target}"/debug/backplane-hub native/host/target/debug/backplane-hub 2>/dev/null | head -1)
cp "$HUB" "$O/backplane-hub" && strip "$O/backplane-hub" 2>/dev/null; echo "mobile: hub $(stat -c %s "$O/backplane-hub") bytes"
[ -z "${MOBILE_HUB_ONLY:-}" ] || { echo "mobile: the hub alone (MOBILE_HUB_ONLY)"; exit 0; }  # (a change in the hub alone: the app is the one already built)
JH=$(ls -d /usr/lib/jvm/java-17-openjdk-amd64 /usr/lib/jvm/java-21-openjdk-amd64 /usr/lib/jvm/java-17* /usr/lib/jvm/java-21* $HOME/.local/opt/jdk17 2>/dev/null | while read d; do [ -x "$d/bin/javac" ] && echo "$d" && break; done)
if [ -z "$JH" ]; then mkdir -p $HOME/.local/opt && curl -fsSL -o /tmp/jdk17.tgz "https://api.adoptium.net/v3/binary/latest/17/ga/linux/x64/jdk/hotspot/normal/eclipse" && rm -rf $HOME/.local/opt/jdk17 && mkdir -p $HOME/.local/opt/jdk17 && tar -xzf /tmp/jdk17.tgz -C $HOME/.local/opt/jdk17 --strip-components=1; JH=$HOME/.local/opt/jdk17; fi
[ -x "$JH/bin/javac" ] || { echo "mobile: no JDK 17"; exit 90; }
export JAVA_HOME=$JH ANDROID_HOME=$HOME/android-sdk; export ANDROID_SDK_ROOT=$ANDROID_HOME
SM=$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager
if [ ! -x "$SM" ]; then
  mkdir -p "$ANDROID_HOME/cmdline-tools" && curl -fsSL -o "$HOME/clt.zip" https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip \
    && unzip -q -o "$HOME/clt.zip" -d "$ANDROID_HOME/cmdline-tools" && rm -rf "$ANDROID_HOME/cmdline-tools/latest" && mv "$ANDROID_HOME/cmdline-tools/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest" || { echo "mobile: no SDK tools"; exit 91; }
fi
yes | "$SM" --licenses >/dev/null 2>&1
"$SM" "platforms;android-36" "build-tools;36.0.0" "platform-tools" >/dev/null 2>&1 || { echo "mobile: sdkmanager failed"; exit 92; }
cd mobile/android || exit 93
export GRADLE_OPTS="-Xmx4g -Dorg.gradle.jvmargs=-Xmx6g"
./gradlew --no-daemon --console=plain testDebugUnitTest assembleDebug -Pkotlin.compiler.execution.strategy=in-process > "$O/gradle.log" 2>&1; rc=$?
grep -E "^e: |error:|FAILED|BUILD|What went wrong" -A6 "$O/gradle.log" | cut -c1-400 | head -80
python3 - <<'P'
import glob, xml.etree.ElementTree as ET
t=f=e=0
for p in glob.glob('app/build/test-results/testDebugUnitTest/*.xml'):
    r=ET.parse(p).getroot(); t+=int(r.get('tests',0)); f+=int(r.get('failures',0)); e+=int(r.get('errors',0))
print(f"mobile: Android unit tests: {t} tests, {f} failures, {e} errors")
P
cp app/build/outputs/apk/debug/*.apk "$O/" 2>/dev/null; ls -la "$O"
echo "mobile: gradle exit $rc"; exit $rc
