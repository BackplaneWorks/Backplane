#!/bin/sh
# Check the iOS app's Enterprise sign-in and Cloud Hub rules (mobile/ios/Backplane/EnterpriseLogic.swift) on the Mac:
# swiftc compiles EnterpriseLogic.swift with mobile/ios/Tests/EnterpriseLogicTests.swift (no app, no simulator) and runs it.
# usage: scripts/mobile/ios-enterprise-test.sh        (needs the ssh wrapper build/gpui/mac-ssh of the main checkout)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); MAIN=${MAIN:-$(git -C "$ROOT" worktree list --porcelain | awk 'NR==1{print substr($0,10)}')}; M=${M:-$MAIN/build/gpui/mac-ssh}; D=${D:-bp-enterprise-test}
$M hs-mac-mini "mkdir -p $D" || exit 1
RSYNC_RSH=$M rsync -a $ROOT/mobile/ios/Backplane/EnterpriseLogic.swift $ROOT/test/mobile/enterprise_cases.json hs-mac-mini:$D/ || exit 1
# top-level code must be main.swift when swiftc gets several files
RSYNC_RSH=$M rsync -a $ROOT/mobile/ios/Tests/EnterpriseLogicTests.swift hs-mac-mini:$D/main.swift || exit 1
$M hs-mac-mini "export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; cd $D && xcrun swiftc -O -o enterprise-test EnterpriseLogic.swift main.swift && ./enterprise-test enterprise_cases.json ; r=\$?; cd && rm -rf $D; exit \$r"
