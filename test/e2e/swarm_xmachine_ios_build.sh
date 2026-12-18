#!/bin/sh
# Builds this tree's iPhone app (the data/1 app, Debug, simulator) on the Mac in a folder of its own (~/bp-xswarm-p2-ios), so nobody else's
# build is written over. Start with work_run {lock: "mac-heavy"}. The pictures are taken by test/e2e/swarm_xmachine_ios.py.
cd "$(dirname "$0")/../.." || exit 1
D=${IOS_DIR:-bp-xswarm-p2-ios}
ssh -o BatchMode=yes hs-mac-mini "mkdir -p ~/$D/ios ~/$D/shots" || exit 1
rsync -rlpgoD --checksum --delete --exclude build --exclude Backplane/SolidCraftWeb.bundle mobile/ios/ hs-mac-mini:$D/ios/ || exit 1
ssh -o BatchMode=yes hs-mac-mini '
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
cd ~/'"$D"'/ios || exit 1
# (the SolidCraft web bundle is not in the tree: the one already staged on this Mac is cloned, no bytes copied)
[ -d Backplane/SolidCraftWeb.bundle ] || cp -Rc ~/bp-gpui-ios/ios/Backplane/SolidCraftWeb.bundle Backplane/ 2>/dev/null || sh ./stage-solidcraft-web.sh || exit 1
S=$(date +%s)
xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator \
  -destination "generic/platform=iOS Simulator" -derivedDataPath build/dd COMPILER_INDEX_STORE_ENABLE=NO CODE_SIGNING_ALLOWED=NO OTHER_SWIFT_FLAGS=-DDATA_APP build 2>&1 | tail -40
ls -d build/dd/Build/Products/Debug-iphonesimulator/Backplane.app && du -sh build/dd/Build/Products/Debug-iphonesimulator/Backplane.app
echo "build seconds: $(( $(date +%s) - S ))"; df -h / | tail -1
'
