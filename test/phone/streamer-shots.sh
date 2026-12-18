#!/usr/bin/env bash
# Run on a test host with the debug app built and streamer-hub.ts on
# loopback (or SSH reverse forward). Android needs a disposable emulator.
# Usage: streamer-shots.sh ios|android APP OUT [PORT]
set -euo pipefail
platform=$1 app=$2 out=$3 port=${4:-4871}
fixture=http://127.0.0.1:$port
mkdir -p "$out"
change() { curl --fail --silent -X POST "$fixture/$1"; }
if [[ $platform == ios ]]; then
    export DEVELOPER_DIR=${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}
    sim=$(xcrun simctl create bp-streamer "com.apple.CoreSimulator.SimDeviceType.${DEVICE:-iPhone-16}" "${RUNTIME:-com.apple.CoreSimulator.SimRuntime.iOS-26-5}")
    trap 'xcrun simctl shutdown "$sim"; xcrun simctl delete "$sim"' EXIT
    xcrun simctl boot "$sim"
    xcrun simctl bootstatus "$sim" -b >/dev/null
    xcrun simctl install "$sim" "$app"
    # Let first-boot banners clear before taking navigation bar evidence.
    sleep 25
    export SIMCTL_CHILD_BACKPLANE_LINK=$fixture
    open_view() {
        case "$1" in
            home) export SIMCTL_CHILD_BACKPLANE_SELECT="" ;;
            settings) export SIMCTL_CHILD_BACKPLANE_SELECT="@settings.general" ;;
            accounts) export SIMCTL_CHILD_BACKPLANE_SELECT="@accounts" ;;
            machines) export SIMCTL_CHILD_BACKPLANE_SELECT="@settings.machines" ;;
            thread) export SIMCTL_CHILD_BACKPLANE_SELECT=t1 ;;
        esac
        xcrun simctl launch --terminate-running-process "$sim" dev.backplane.gpui
    }
    shot() { xcrun simctl io "$sim" screenshot "$out/$1.png"; }
elif [[ $platform == android && ${ANDROID_SERIAL:-} == emulator-* ]]; then
    pkg=dev.backplane.mobile.gpui
    activity=$pkg/dev.backplane.mobile.DataActivity
    # Use only a fresh AVD. Never replace a paired installation.
    if adb shell pm path "$pkg" | grep -q package:; then
        echo "Use a new disposable emulator" >&2
        exit 1
    fi
    adb install "$app"
    adb reverse tcp:"$port" tcp:"$port"
    adb shell run-as "$pkg" mkdir -p shared_prefs
    printf '<map><string name="link">%s</string></map>\n' "$fixture" |
        adb shell "run-as $pkg sh -c 'cat > shared_prefs/data.xml'"
    adb shell input keyevent 82
    adb shell svc bluetooth disable
    # The API 34 image sometimes leaves a Bluetooth crash dialog above the
    # launcher, even after its Bluetooth service has stopped.
    sleep 2
    adb shell input keyevent KEYCODE_BACK
    adb shell input keyevent KEYCODE_HOME
    sleep 1
    adb exec-out screencap -p > "$out/launcher.png"
    adb shell pm grant "$pkg" android.permission.POST_NOTIFICATIONS
    open_view() {
        adb shell am force-stop "$pkg"
        case "$1" in
            home) adb shell am start -W -n "$activity" ;;
            settings) adb shell am start -W -n "$activity" -a android.intent.action.VIEW -d bpgpui://settings/general ;;
            accounts|machines) adb shell am start -W -n "$activity" -a android.intent.action.VIEW -d "bpgpui://settings/$1" ;;
            thread) adb shell am start -W -n "$activity" --es thread t1 ;;
        esac
    }
    shot() {
        if [[ $1 != recents ]]; then
            focus=$(adb shell dumpsys window | grep 'mCurrentFocus=' || true)
            if [[ $focus == *bluetooth* || $focus == *Bluetooth* ]]; then
                adb shell input keyevent KEYCODE_BACK
                sleep 1
                focus=$(adb shell dumpsys window | grep 'mCurrentFocus=' || true)
            fi
            if [[ $focus != *"$activity"* ]]; then
                echo "Unexpected foreground window for $1: $focus" >&2
                return 1
            fi
        fi
        adb exec-out screencap -p > "$out/$1.png"
    }
else
    echo "Select ios or android with ANDROID_SERIAL set to a disposable emulator" >&2
    exit 1
fi
for view in home settings accounts machines thread; do
    change off
    open_view "$view"
    sleep 6
    shot "$view-off"
    change on
    sleep 3
    shot "$view-on"
    # Optional coordinates of the first message’s Copy button on the test AVD.
    if [[ $platform == android && $view == thread && -n ${COPY_TAP:-} ]]; then
        read -r x y <<< "$COPY_TAP"
        adb shell input tap "$x" "$y"
        sleep 0.5
        shot clipboard
        sleep 4
        if [[ -n ${COMPOSER_TAP:-} ]]; then
            read -r x y <<< "$COMPOSER_TAP"
            adb shell settings put secure show_ime_with_hard_keyboard 1
            adb shell input tap "$x" "$y"
            sleep 3
            shot clipboard-keyboard
            adb shell input keyevent KEYCODE_BACK
        fi
    fi
    change off
    sleep 1
done
if [[ $platform == ios ]]; then
    xcrun simctl ui "$sim" appearance dark
    change on
    sleep 3
    shot thread-dark
else
    change on
    if [[ ${CATCH_UP:-0} == 1 ]]; then
        # WorkManager's periodic job ID is allocated by the disposable device.
        sleep 2
        adb shell dumpsys jobscheduler > "$out/jobs.txt"
        jobs=$(awk -v pkg="$pkg/androidx.work.impl.background.systemjob.SystemJobService" '
            $1 == "JOB" && index($0, pkg) {print $2}' "$out/jobs.txt" | sort -u)
        [[ -n "$jobs" ]] || { echo "No scheduled catch-up worker" >&2; exit 1; }
        for job in $jobs; do
            id=${job##*/}
            if [[ $job == androidx.work.systemjobscheduler:* ]]; then
                adb shell cmd jobscheduler run -f -n androidx.work.systemjobscheduler "$pkg" "${id%:}"
            else
                adb shell cmd jobscheduler run -f "$pkg" "${id%:}"
            fi
        done
        sleep 5
        adb shell cmd statusbar expand-notifications
        sleep 2
        adb exec-out screencap -p > "$out/catch-up.png"
        adb shell cmd statusbar collapse
        sleep 2
    fi
    adb shell wm density 360
    adb shell cmd uimode night yes
    sleep 5
    shot narrow-dark
    adb shell wm user-rotation lock 1
    sleep 4
    shot landscape
    adb shell wm user-rotation free
    adb shell wm density reset
    open_view machines
    sleep 6
    shot machines-dark
    adb shell input keyevent KEYCODE_APP_SWITCH
    sleep 3
    shot recents
fi
