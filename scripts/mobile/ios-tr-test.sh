#!/bin/sh
# Check the iOS app's message catalog (mobile/ios/Shared/Tr.swift, TrCatalog.swift) on the Mac: swiftc compiles them with
# mobile/ios/Tests/TrTests.swift (no app, no simulator) and runs it: the `tr` step of ios-unit-tests.sh alone (the fleet bar's keys, the
# second-machine prompt's and the Cloud VM's price line are there, with the money and day-and-time the phone writes itself).
# Then the `wire-json` step alone (mobile/ios/Tests/WireJSONTests.swift with the app's models): what the hub hands a client to say, decoded
# as the app decodes it (typed values, the prompt's card, the cost card's two lines).
# usage: scripts/mobile/ios-tr-test.sh [tr|wire]...   (default: both; needs the ssh wrapper build/gpui/mac-ssh of the main checkout; hold the mac-heavy lock)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); MAIN=${MAIN:-$(dirname "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)")}; M=${M:-$MAIN/build/gpui/mac-ssh}; D=${D:-bp-tr-test}
S=$ROOT/mobile/ios/Shared; A=$ROOT/mobile/ios/Backplane; rc=0
for step in ${*:-tr wire}; do
  case $step in
    tr) test=TrTests.swift; src="$S/Tr.swift $S/TrCatalog.swift" ;;
    wire) test=WireJSONTests.swift; src="$A/WireJSON.swift $A/DataModels.swift $A/FileFetch.swift $A/ThreadGroups.swift $A/TermModels.swift $A/Outbox.swift $A/Copyable.swift $S/Tr.swift $S/TrCatalog.swift" ;;
    *) echo "usage: ios-tr-test.sh [tr|wire]..."; exit 64 ;;
  esac
  $M hs-mac-mini "rm -rf $D-$step && mkdir -p $D-$step" || exit 1
  # shellcheck disable=SC2086
  RSYNC_RSH=$M rsync -a $src hs-mac-mini:$D-$step/ || exit 1
  # top-level code must be main.swift when swiftc gets several files
  RSYNC_RSH=$M rsync -a "$ROOT/mobile/ios/Tests/$test" hs-mac-mini:$D-$step/main.swift || exit 1
  $M hs-mac-mini "export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; cd $D-$step && xcrun swiftc -O -o t *.swift && ./t ; r=\$?; cd && rm -rf $D-$step; exit \$r" && echo "ok $step" || { echo "FAILED $step"; rc=1; }
done
exit $rc
