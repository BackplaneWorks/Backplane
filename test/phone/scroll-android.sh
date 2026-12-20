#!/usr/bin/env bash
# Fresh disposable AVD + bun test/phone/scroll-hub.ts 4891 on this host.
# ANDROID_SERIAL=emulator-... bash test/phone/scroll-android.sh APK OUTPUT_DIR
set -euo pipefail
[[ ${ANDROID_SERIAL:-} == emulator-* ]] || exit 2
pkg=dev.backplane.mobile.gpui
if adb shell pm path "$pkg" | grep -q package:; then
    echo "Use a fresh emulator without a paired app" >&2
    exit 1
fi
adb install "$1"
mkdir -p "$2"
cd "$2"
adb reverse tcp:4891 tcp:4891
adb shell run-as "$pkg" mkdir -p shared_prefs
printf '<map><string name="link">http://127.0.0.1:4891</string></map>\n' |
    adb shell "run-as $pkg sh -c 'cat > shared_prefs/data.xml'"
adb shell input keyevent 82
adb shell pm grant "$pkg" android.permission.POST_NOTIFICATIONS
adb shell am start -W -n "$pkg/dev.backplane.mobile.DataActivity" --es thread t1
shot() { adb exec-out screencap -p >"a-$1.png"; }
action() { curl -fsSX POST "http://127.0.0.1:4891/$1"; }
sleep 3
shot start
action stream
sleep 2
shot pinned
sleep 2
shot end
action image
sleep 1
shot image
for i in 1 2 3 4 5; do
    adb shell input swipe 520 520 520 1730 520
    sleep .6
    if action status | grep -q '"pages":1'; then break; fi
done
sleep .6
action status | grep '"pages":1'
shot before
action release
sleep 1
shot after
action stream
sleep 4
shot detached
action auto
for clip in 1 2; do
    adb shell screenrecord --time-limit 10 --bit-rate 6500000 /sdcard/scroll.mp4 &
    recorder=$!
    sleep 1
    for i in 1 2 3 4 5; do
        date +%s
        adb shell input swipe 570 430 570 1850 130
        sleep 1.3
        action status
    done
    wait "$recorder"
    adb pull /sdcard/scroll.mp4 "pages-$clip.mp4"
    shot "mid$clip"
done
