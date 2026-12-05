#!/bin/sh
# The Mac side of ios-shots.sh (copied to ~/$MAC_DIR/ios-mac.sh on hs-mac-mini and run there under lockf /tmp/bp-mac-heavy.lockf).
#   ios-mac.sh build                 build the data/1 app (Debug, simulator) from ~/$MAC_DIR/mobile/ios
#   ios-mac.sh up                    make/boot the simulator $SIM, install the app
#   ios-mac.sh shoot STATE PORT      the token of hub A on stdin; -> out/ios-STATE-{en,ja}-{home,settings}.png
#   ios-mac.sh movehere LANG PORT   the token on stdin; a real press on "Move <bot> to this computer" by the UI test ios-uitest/ (XCUITest):
#                                    -> out/ios-movehere-LANG-{1-before,2-pressed,2-after}.png and -ui.txt (the labels the app drew)
#   ios-mac.sh dismiss LANG PORT    the token on stdin (hub A held in `failed`); the same UI test presses the line's × on the main list:
#                                    -> out/ios-failed-LANG-{dismiss-before,dismissed}.png and ios-dismiss-LANG-ui.txt
#   ios-mac.sh prompt LANG PORT ACT  the token on stdin (hub A held in `prompt`); the UI test presses the second-machine prompt's button
#                                    (ACT: allow | skip): -> out/ios-prompt-LANG-ACT-{1-before,2-after}.png and -ui.txt
#   ios-mac.sh machines LANG PORT STATE  the token on stdin; Settings > Machines & devices of the held STATE, nothing pressed:
#                                    -> out/ios-machines-STATE-LANG-{1-top,2-move,3-cost}.png and -ui.txt
#   ios-mac.sh tools LANG PORT       the token on stdin (hub A held in `prompt`, the prompt answered Allow); the UI test presses the row
#                                    "<bot> can run builds and tools on <machine>" of Settings > Machines both ways (Stop allowing, then Allow):
#                                    -> out/ios-tools-LANG-{1-allowed,2-stopped,3-allowed-again}.png and -ui.txt
#   ios-mac.sh down                  stop the app, shut the simulator down
# The simulator reaches hub A as 127.0.0.1:PORT through the driver's ssh -R. The token goes to the app in its environment only (BACKPLANE_LINK).
set -u
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
D=$(cd "$(dirname "$0")" && pwd); SIM=${SIM:-bp-presence}; APP_ID=${APP_ID:-dev.backplane.gpui}; O=$D/out
APP=$D/mobile/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app
udid() { xcrun simctl list devices available | grep -E "^ +$SIM \(" | grep -o "[0-9A-F-]\{36\}" | head -1; }
case "${1:-}" in
build)
  mkdir -p "$O"; cd "$D/mobile/ios" || exit 1
  sh ./stage-solidcraft-web.sh > "$O/stage.log" 2>&1 || { tail -5 "$O/stage.log"; exit 2; }
  nice -n 10 xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
    -derivedDataPath build/dd CODE_SIGNING_ALLOWED=NO OTHER_SWIFT_FLAGS=-DDATA_APP SWIFT_ACTIVE_COMPILATION_CONDITIONS="GPUI_NATIVE DEBUG" build > "$O/app-build.log" 2>&1 \
    || { grep -E "error:" "$O/app-build.log" | sort -u | head -40; exit 2; }
  # the UI test that presses Move here (it drives the installed app by its bundle id; no target in the app's project)
  cd "$D/ios-uitest" || exit 1
  nice -n 10 xcodebuild -quiet -project PresenceUITests.xcodeproj -scheme PresenceUITests -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
    -derivedDataPath build/dd build-for-testing > "$O/uitest-build.log" 2>&1 || { grep -E "error:" "$O/uitest-build.log" | sort -u | head -20; exit 2; }
  ls -d "$APP" ;;
up)
  mkdir -p "$O"; rm -f "$O"/ios-*.png "$O"/ios-*.txt
  U=$(udid); [ -n "$U" ] || U=$(xcrun simctl create "$SIM" "iPhone 17 Pro")
  xcrun simctl boot "$U" 2>/dev/null; xcrun simctl bootstatus "$U" -b >/dev/null 2>&1
  xcrun simctl ui "$U" appearance dark
  xcrun simctl uninstall "$U" "$APP_ID" 2>/dev/null; xcrun simctl install "$U" "$APP" || exit 3
  echo "simulator $U" ;;
shoot)
  STATE=$2; PORT=$3; IFS= read -r TOK; U=$(udid); [ -n "$U" ] || exit 3
  # a fresh install for each state: every state is another hub home, and nothing of the last one may be drawn
  xcrun simctl terminate "$U" "$APP_ID" >/dev/null 2>&1; xcrun simctl uninstall "$U" "$APP_ID" 2>/dev/null; xcrun simctl install "$U" "$APP" || exit 3
  for lang in en ja; do
    for screen in home settings; do
      xcrun simctl terminate "$U" "$APP_ID" >/dev/null 2>&1
      sel=; [ "$screen" = settings ] && sel=@settings.machines
      SIMCTL_CHILD_BACKPLANE_LINK="http://127.0.0.1:$PORT/#token=$TOK" SIMCTL_CHILD_BACKPLANE_SELECT="$sel" \
        xcrun simctl launch "$U" "$APP_ID" -AppleLanguages "($lang)" -AppleLocale "$lang" -app.lang "$lang" >/dev/null || exit 4
      sleep "${WAIT:-10}"
      xcrun simctl io "$U" screenshot "$O/ios-$STATE-$lang-$screen.png" >/dev/null 2>&1 || exit 5
      echo "shot ios-$STATE-$lang-$screen.png"
    done
  done
  xcrun simctl terminate "$U" "$APP_ID" >/dev/null 2>&1 ;;
movehere|dismiss|prompt|machines|tools|delivery|delivery-big|memory|policy)
  T=testMoveHere; [ "$1" = dismiss ] && T=testDismiss; [ "$1" = prompt ] && T=testPrompt; [ "$1" = machines ] && T=testMachines; [ "$1" = tools ] && T=testTools
  case "$1" in delivery|delivery-big) T=testDelivery ;; memory) T=testMemoryConflict ;; policy) T=testPolicy ;; esac
  K=$1; L=$2; PORT=$3; X=${4:-}; IFS= read -r TOK; U=$(udid); [ -n "$U" ] || exit 3
  UI=$O/ios-$K-$L-ui.txt; [ "$K" = prompt ] && UI=$O/ios-prompt-$L-$X-ui.txt; [ "$K" = machines ] && UI=$O/ios-machines-$X-$L-ui.txt
  xcrun simctl terminate "$U" "$APP_ID" >/dev/null 2>&1; xcrun simctl uninstall "$U" "$APP_ID" 2>/dev/null; xcrun simctl install "$U" "$APP" || exit 3
  cd "$D/ios-uitest" || exit 1
  # TEST_RUNNER_<name> reaches the test as <name>: the token stays in the environment
  state=$X; [ "$K" = delivery-big ] && state=big
  TEST_RUNNER_BP_LINK="http://127.0.0.1:$PORT/#token=$TOK" TEST_RUNNER_BP_LANG="$L" TEST_RUNNER_BP_OUT="$O" TEST_RUNNER_BP_APP="$APP_ID" TEST_RUNNER_BP_ACT="$X" TEST_RUNNER_BP_STATE="$state" \
    xcodebuild -project PresenceUITests.xcodeproj -scheme PresenceUITests -destination "id=$U" -derivedDataPath build/dd -only-testing:PresenceUITests/MoveHere/$T test-without-building > "$O/$K-$L$X.log" 2>&1
  rc=$?
  grep -E "error:|Test Case .*(passed|failed)|XCTAssert" "$O/$K-$L$X.log" | sed "s/token=[A-Za-z0-9_-]*/token=…/g" | head -12
  cat "$UI" 2>/dev/null
  xcrun simctl terminate "$U" "$APP_ID" >/dev/null 2>&1
  [ $rc = 0 ] || exit 6 ;;
down)
  U=$(udid); [ -n "$U" ] || exit 0
  xcrun simctl terminate "$U" "$APP_ID" >/dev/null 2>&1; xcrun simctl uninstall "$U" "$APP_ID" 2>/dev/null; xcrun simctl shutdown "$U" 2>/dev/null; echo "simulator down" ;;
*) echo "usage: ios-mac.sh build|up|shoot STATE PORT|movehere LANG PORT|dismiss LANG PORT|prompt LANG PORT ACT|machines LANG PORT STATE|tools LANG PORT|down"; exit 64 ;;
esac
