#!/bin/sh
# Check the iOS app's message catalog (mobile/ios/Shared/Tr.swift, TrCatalog.swift) on the Mac: swiftc compiles them with
# mobile/ios/Tests/TrTests.swift (no app, no simulator) and runs it: the `tr` step of ios-unit-tests.sh alone (the fleet bar's keys are there).
# usage: scripts/mobile/ios-tr-test.sh        (needs the ssh wrapper build/gpui/mac-ssh of the main checkout; hold the mac-heavy lock)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); MAIN=${MAIN:-$(dirname "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)")}; M=${M:-$MAIN/build/gpui/mac-ssh}; D=${D:-bp-tr-test}
$M hs-mac-mini "mkdir -p $D" || exit 1
RSYNC_RSH=$M rsync -a $ROOT/mobile/ios/Shared/Tr.swift $ROOT/mobile/ios/Shared/TrCatalog.swift hs-mac-mini:$D/ || exit 1
# top-level code must be main.swift when swiftc gets several files
RSYNC_RSH=$M rsync -a $ROOT/mobile/ios/Tests/TrTests.swift hs-mac-mini:$D/main.swift || exit 1
$M hs-mac-mini "export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; cd $D && xcrun swiftc -O -o tr-test Tr.swift TrCatalog.swift main.swift && ./tr-test ; r=\$?; cd && rm -rf $D; exit \$r"
