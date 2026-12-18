#!/usr/bin/env bash
# On a newly created test emulator, start worker-fixture.mjs with Bun first.
# The fixture never emits socket alerts. Only PendingPush can post its two rows.
set -eu
serial=${1:?dedicated emulator serial}
apk=${2:?debug APK}
case "$serial" in emulator-*) ;; *) echo "Use a dedicated emulator" >&2; exit 2;; esac
pkg=dev.backplane.mobile.gpui
device() { adb -s "$serial" "$@"; }
if device shell pm path "$pkg" | grep -q package; then
    echo "Use a fresh emulator" >&2
    exit 2
fi
device install -g "$apk"
device reverse tcp:3973 tcp:3973
device shell run-as "$pkg" mkdir -p shared_prefs
device shell "run-as $pkg sh -c 'cat > shared_prefs/data.xml'" <<'XML'
<?xml version='1.0' encoding='utf-8' standalone='yes' ?>
<map><string name="link">http://127.0.0.1:3973/#token=standin</string></map>
XML
device shell am start -W -n "$pkg/dev.backplane.mobile.DataActivity"
device shell input keyevent HOME
sleep 8
device shell cmd statusbar expand-notifications
sleep 2
device shell dumpsys notification --noredact | grep -F 'Allow the charger footprint change'
