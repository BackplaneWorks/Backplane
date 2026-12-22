#!/bin/sh
# The iOS app's unit tests: must run on macOS (locally on hs-mac-mini under the mac-heavy lock, or in the macOS CI job).
# Each step swiftc-compiles one app source with its test (mobile/ios/Tests, a main.swift) and runs it, no app and no simulator.
# The ios-*-test.sh scripts here do the same through the Mac mini over ssh.
# First the catalog gates: every iOS word goes through i18n/*.msg and the generated TrCatalog.swift is current (docs/i18n/README.md).
set -eu
if [ "$(uname -s)" != "Darwin" ]; then
  echo "ios-unit-tests.sh: must run on macOS (Mac mini under the mac-heavy lock), not $(uname -s)" >&2
  exit 2
fi
ROOT=$(cd "$(dirname "$0")/../.." && pwd); S=$ROOT/mobile/ios/Backplane; T=$ROOT/mobile/ios/Tests
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT

# Run the 3 independent i18n checks concurrently.
python3 "$ROOT/scripts/i18n-check.py" >"$W/i18n-1.log" 2>&1 & p1=$!
python3 "$ROOT/scripts/i18n-ios.py" --check >"$W/i18n-2.log" 2>&1 & p2=$!
python3 "$ROOT/scripts/check-ios-i18n.py" >"$W/i18n-3.log" 2>&1 & p3=$!
i18n_rc=0
for pair in "1:$p1" "2:$p2" "3:$p3"; do
  idx=${pair%%:*}; pid=${pair#*:}
  if ! wait "$pid"; then i18n_rc=1; fi
  cat "$W/i18n-$idx.log"
done
[ "$i18n_rc" -eq 0 ] || exit "$i18n_rc"

JOBS=${IOS_TEST_JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || echo 4)}
SWIFT_OPT=${IOS_TEST_SWIFT_OPT:--Onone}
NAMES=""
ACTIVE=0

wait_slot() {
  while [ "$ACTIVE" -ge "$JOBS" ]; do
    # Wait for any finished job marker, or brief sleep if none yet.
    done_any=0
    for n in $NAMES; do
      if [ -f "$W/$n.done" ] && [ ! -f "$W/$n.reaped" ]; then
        : > "$W/$n.reaped"
        ACTIVE=$((ACTIVE - 1))
        done_any=1
      fi
    done
    [ "$done_any" -eq 1 ] || sleep 0.05
  done
}

run() { # name, args for the test, then the app sources
  name=$1; test=$2; shift 2; args=$1; shift
  src_dir=$S
  wait_slot
  NAMES="$NAMES $name"
  ACTIVE=$((ACTIVE + 1))
  mkdir "$W/$name"
  cp "$T/$test" "$W/$name/main.swift"
  for f in "$@"; do cp "$src_dir/$f" "$W/$name/"; done
  (
    rc=0
    (cd "$W/$name" && xcrun swiftc $SWIFT_OPT -o t *.swift && ./t $args) >"$W/$name.log" 2>&1 || rc=$?
    printf '%s\n' "$rc" >"$W/$name.rc"
    : >"$W/$name.done"
  ) &
}

run_outbox() {
  name="outbox"
  wait_slot
  NAMES="$NAMES $name"
  ACTIVE=$((ACTIVE + 1))
  (
    rc=0
    sh "$ROOT/scripts/mobile/ios-outbox-test.sh" >"$W/$name.log" 2>&1 || rc=$?
    printf '%s\n' "$rc" >"$W/$name.rc"
    : >"$W/$name.done"
  ) &
}

# Start outbox (swift test) early since it is the longest single test.
run_outbox
run wire-json WireJSONTests.swift "" WireJSON.swift DataModels.swift FileFetch.swift ThreadGroups.swift TermModels.swift Outbox.swift Copyable.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift
run hub-list HubListTests.swift "$ROOT/test/mobile/hubs_cases.json" HubList.swift
run enterprise EnterpriseLogicTests.swift "$ROOT/test/mobile/enterprise_cases.json" EnterpriseLogic.swift
run thread-groups ThreadGroupsTests.swift "" ThreadGroups.swift
run badge-symbols BadgeSymbolsTests.swift "$ROOT/native/host/src/present/badge.rs" BadgeSymbols.swift
run provider-mark ProviderMarkTests.swift "" ProviderMark.swift
run thread-find ThreadFindTests.swift "" ThreadFind.swift
run voice-edit VoiceEditTests.swift "$ROOT/test/fixtures/voice-edits.json" VoiceEdit.swift
run plot-parts PlotPartsTests.swift "" Plot.swift PlotParts.swift
run term-stream TermStreamTests.swift "" TermStream.swift
run vt VtTests.swift "" Vt.swift
run term-card TermCardTests.swift "" Vt.swift TermCard.swift
run copyable CopyableTests.swift "" Copyable.swift TermPrefill.swift Vt.swift
run migration MigrationTests.swift "" Migration.swift
S=$ROOT/mobile/ios/Shared; run tr TrTests.swift "" Tr.swift TrCatalog.swift; S=$ROOT/mobile/ios/Backplane
run viewer-backdrop ViewerBackdropTests.swift "" ViewerBackdrop.swift
run browser-input BrowserInputTests.swift "$ROOT/test/mobile/browser_input_cases.json" BrowserInput.swift
run google-loop GoogleLoopTests.swift "" GoogleLoopLogic.swift
run swarm-model SwarmModelTests.swift "" SwarmModel.swift Copyable.swift
run clone-model CloneModelTests.swift "" CloneModel.swift
run section-menu SectionMenuTests.swift "" SectionMenu.swift
run mcp-page McpPageTests.swift "" McpPage.swift
run cat-pick CatPickTests.swift "" CatPick.swift
run reply-images ReplyImagesTests.swift "" ReplyImages.swift
run reply-draft ReplyDraftTests.swift "" ReplyDraft.swift
run skill-pills SkillPillsTests.swift "$ROOT/test/fixtures/skill_pills.json" SkillPills.swift
run message-delete MessageDeleteTests.swift "" MessageDelete.swift
run mgmt-logic MgmtLogicTests.swift "" MgmtLogic.swift
run design-review DesignReviewTests.swift "" DesignReview.swift
run viewer-rail ViewerRailTests.swift "" ViewerRail.swift
run board-preference BoardPreferenceTests.swift "" BoardPreference.swift
run hub-restart HubRestartTests.swift "" HubRestart.swift
run link-grammar LinkGrammarTests.swift "" DataLinkGrammar.swift
run file-fetch FileFetchTests.swift "" FileFetch.swift DataLinkGrammar.swift
run plan-floorplanner PlanFloorplannerTests.swift "" PlanFloorplannerModel.swift
run render-board RenderBoardTests.swift "" RenderBoard.swift
run home-model HomeModelTests.swift "" HomeModel.swift
run diff-model DiffModelTests.swift "" DiffModel.swift
run review-model ReviewModelTests.swift "" ReviewModel.swift
run solidcraft-web-policy SolidCraftWebPolicyTests.swift "" SolidCraftWebPolicy.swift
run composer-sizing ComposerSizingTests.swift "" ComposerSizing.swift
run thread-scroll-logic ThreadScrollLogicTests.swift "" ThreadScrollLogic.swift
run connect-lifecycle ConnectLifecycleTests.swift "" ConnectLifecycle.swift
run snapshot-store SnapshotStoreTests.swift "" SnapshotStore.swift DataModels.swift HomeModel.swift WireJSON.swift FileFetch.swift ThreadGroups.swift TermModels.swift Outbox.swift Copyable.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift

wait

rc=0
for n in $NAMES; do
  job_rc=$(cat "$W/$n.rc" 2>/dev/null || echo 1)
  if [ "$job_rc" -eq 0 ]; then
    [ -s "$W/$n.log" ] && cat "$W/$n.log"
    echo "ok $n"
  else
    echo "FAIL $n (exit $job_rc)" >&2
    cat "$W/$n.log" >&2
    rc=1
  fi
done
exit "$rc"
