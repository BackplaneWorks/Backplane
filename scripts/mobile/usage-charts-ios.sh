#!/bin/bash
# The iOS app's unit tests, its simulator build, and the usage charts (Settings, Accounts) on a simulator of their own, against a hub on this machine with SIMULATED
# history (scripts/usage-history-shot.py --hub: made-up readings, stand-in agents). The hub stays on loopback: the Mac reaches it through this ssh connection.
#   scripts/mobile/usage-charts-ios.sh HUB_BIN OUT_DIR      start it with work_run {lock: "mac-heavy"}     env: MAC (or ~/.config/bp-ci/runners.env), HUB_PORT (3876), DEVICE ("iPhone 17"),
#   STEPS ("tests build shots"), KEEP=1 (the copy of the tree and its build stay on the Mac for the next run)
set -eu
cd "$(dirname "$0")/../.."; ROOT=$PWD; HUBBIN=$1; OUT=$2; . scripts/lib-fleet.sh; MAC=$(bp_mac_host); PORT=${HUB_PORT:-3876}; DIR=bp-usage-graphs; . scripts/lib-bptmp.sh
R=$(mktemp -d "$BP_TMP/usage-ios.XXXX"); mkdir -p "$OUT"; H=
cleanup() { [ -z "$H" ] || { kill "$H" 2>/dev/null || true; wait "$H" 2>/dev/null || true; }; rm -rf "$R"; [ -n "${KEEP:-}" ] || ssh "$MAC" "rm -rf ~/${DIR:?}" 2>/dev/null || true; }; trap cleanup EXIT; trap 'exit 143' INT TERM
rsync -a --delete --exclude target --exclude node_modules --exclude /build --exclude /mobile/ios/build --exclude .git --exclude /mobile/android --exclude /marketing --exclude 'SolidCraftWeb.bundle' ./ "$MAC:$DIR/"
python3 scripts/usage-history-shot.py --hub "$HUBBIN" "$PORT" "$R/hub" > "$R/hub.out" 2>&1 & H=$!
for _ in $(seq 1 120); do grep -q ready "$R/hub.out" && break; kill -0 "$H" 2>/dev/null || break; sleep 1; done
grep -q ready "$R/hub.out" || { cat "$R/hub.out"; exit 1; }
{ printf 'PORT=%q TOK=%q DEVICE=%q STEPS=%q DIR=%q\n' "$PORT" "$(cat "$R/hub/home/token")" "${DEVICE:-iPhone 17}" "${STEPS:-tests build shots}" "$DIR"; cat <<'MAC'
set -eu
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; cd ~/$DIR; mkdir -p shots; rm -f shots/*.png
case " $STEPS " in *" tests "*) sh scripts/mobile/ios-unit-tests.sh > unit.log 2>&1 && echo "unit tests: $(grep -c '^ok ' unit.log) ok" || { grep -A12 "FAIL" unit.log | tail -n 60; exit 1; };; esac
APP=mobile/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app
case " $STEPS " in *" build "*) cd mobile/ios; sh ./stage-solidcraft-web.sh > ../../stage.log 2>&1 || { tail -n 5 ../../stage.log; exit 1; }
  xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath build/dd COMPILER_INDEX_STORE_ENABLE=NO \
    CODE_SIGNING_ALLOWED=NO SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG GPUI_NATIVE DATA_APP" build > ../../xcode.log 2>&1 || { grep -E "error:" ../../xcode.log | sort -u | head -n 30; exit 1; }
  cd ../..; echo "built"; { grep -E "UsageChart.*warning:" xcode.log || true; } | sort -u | head;; esac
case " $STEPS " in *" shots "*) ;; *) exit 0;; esac
B=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$APP/Info.plist")
U=$(xcrun simctl create bp-usage-graphs "$DEVICE"); trap 'xcrun simctl shutdown "$U" >/dev/null 2>&1; xcrun simctl delete "$U"' EXIT
xcrun simctl boot "$U"; xcrun simctl bootstatus "$U" >/dev/null; xcrun simctl install "$U" "$APP"
xcrun simctl status_bar "$U" override --time 9:41 --batteryState charged --batteryLevel 100 >/dev/null 2>&1 || true
export SIMCTL_CHILD_BACKPLANE_LINK="http://127.0.0.1:$PORT/#token=$TOK" SIMCTL_CHILD_BACKPLANE_SELECT=@accounts
shot() { # name appearance text-size group,range[,finger] [wait]
  xcrun simctl ui "$U" appearance "$2"; xcrun simctl ui "$U" content_size "$3"; xcrun simctl terminate "$U" "$B" >/dev/null 2>&1 || true
  # one that has only just booted may refuse the first launch
  for n in 1 2 3; do SIMCTL_CHILD_BACKPLANE_USAGE="$4" xcrun simctl launch "$U" "$B" -app.alerts '<false/>' -theme "$2" >/dev/null 2>launch.log && break; [ $n -lt 3 ] || { cat launch.log; exit 1; }; sleep 8; done
  sleep "${5:-6}"; xcrun simctl io "$U" screenshot "shots/$1.png" >/dev/null 2>&1; echo "shot $1"
}
shot dark-24h dark large 300,24h 14
shot dark-read dark large 300,24h,0.62
shot light-24h light large 300,24h
shot light-week-7d light large 10080,7d,0.55
shot dark-tokens-7d dark large tokens,7d,0.5
shot dark-ahead dark large 300,5h,0.9
shot light-xxxl light accessibility-extra-extra-extra-large 300,24h
MAC
} | ssh -o ExitOnForwardFailure=yes -R "127.0.0.1:$PORT:127.0.0.1:$PORT" "$MAC" 'bash -s'
case " ${STEPS:-tests build shots} " in *" shots "*) ;; *) exit 0;; esac
rsync -a "$MAC:$DIR/shots/" "$OUT/"
for n in dark-24h dark-read light-24h light-week-7d dark-tokens-7d dark-ahead light-xxxl; do [ -s "$OUT/$n.png" ] || { echo "no picture $n"; exit 1; }; echo "$OUT/$n.png"; done
