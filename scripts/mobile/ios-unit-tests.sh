#!/bin/sh
# The iOS app's unit tests: must run on macOS (locally on the macOS builder under the mac-heavy lock, or in the macOS CI job).
# Each step swiftc-compiles one app source with its test (mobile/ios/Tests, a main.swift) and runs it, no app and no simulator.
# First the catalog gates: every iOS word goes through i18n/*.msg and the generated TrCatalog.swift is current (docs/i18n/README.md).
set -eu
if [ "$(uname -s)" != "Darwin" ]; then
  echo "ios-unit-tests.sh: must run on macOS (Mac mini under the mac-heavy lock), not $(uname -s)" >&2
  exit 2
fi
ROOT=$(cd "$(dirname "$0")/../.." && pwd); S=$ROOT/mobile/ios/Backplane; T=$ROOT/mobile/ios/Tests
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT

python3 -I "$ROOT/scripts/check-ios-stack.py"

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
run wire-json WireJSONTests.swift "" WireJSON.swift DataModels.swift DataRows.swift HomeModel.swift SectionMenu.swift SwarmModel.swift FavoriteModels.swift FileFetch.swift ThreadGroups.swift TermModels.swift Outbox.swift Copyable.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift RefLinks.swift DataLinkGrammar.swift
run surface SurfaceTests.swift "" ../Shared/Glance.swift ../Shared/WidgetBlueprint.swift ../Shared/HubWire.swift ../Shared/SurfaceVault.swift ../Shared/SurfaceRoute.swift ../Shared/FocusFilter.swift ../Shared/HomeActions.swift ../Shared/ShareJob.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift
run hub-list HubListTests.swift "$ROOT/test/mobile/hubs_cases.json" HubList.swift
run hub-alerts HubAlertsTests.swift "" Hub.swift AppIdentity.swift HubList.swift EnterpriseLogic.swift
run byte-patch BytePatchTests.swift "$ROOT/test/mobile/byte_patch_cases.json" BytePatch.swift
run enterprise EnterpriseLogicTests.swift "$ROOT/test/mobile/enterprise_cases.json" EnterpriseLogic.swift
run thread-groups ThreadGroupsTests.swift "" ThreadGroups.swift
run badge-symbols BadgeSymbolsTests.swift "$ROOT/native/host/src/present/badge.rs" BadgeSymbols.swift
run voice-edit VoiceEditTests.swift "$ROOT/test/fixtures/voice-edits.json" VoiceEdit.swift
run picture-uploads PictureUploadsTests.swift "" PictureUploads.swift
run sent-photos SentPhotosTests.swift "" SentPhotos.swift
run plot-parts PlotPartsTests.swift "" Plot.swift PlotParts.swift BytePatch.swift
run model-patch ModelPatchTests.swift "$ROOT/test/mobile/model_patch_cases.json" Plot.swift PlotParts.swift BytePatch.swift
run bom-values BomValuesTests.swift "" MgmtLogic.swift
run plan-floorplanner-paths PlanFloorplannerPathTests.swift "" PlanFloorplannerModel.swift
run term-stream TermStreamTests.swift "" TermStream.swift
run vt VtTests.swift "$ROOT/test/mobile/term_snapshot_cases.json" Vt.swift
run copyable CopyableTests.swift "" Copyable.swift TermPrefill.swift Vt.swift
S=$ROOT/mobile/ios/Shared; run tr TrTests.swift "" Tr.swift TrCatalog.swift; S=$ROOT/mobile/ios/Backplane
S=$ROOT/mobile/ios/Shared; run web-cache WebCacheTests.swift "" WebCache.swift; S=$ROOT/mobile/ios/Backplane
run browser-input BrowserInputTests.swift "$ROOT/test/mobile/browser_input_cases.json" BrowserInput.swift
run google-loop GoogleLoopTests.swift "" GoogleLoopLogic.swift
run swarm-model SwarmModelTests.swift "" SwarmModel.swift Copyable.swift RefLinks.swift DataLinkGrammar.swift
run working-square WorkingSquareTests.swift "$ROOT/native/gpui/src" WorkingSquare.swift
run usage-chart UsageChartTests.swift "" UsageChartModel.swift
run section-menu SectionMenuTests.swift "" SectionMenu.swift
run mcp-page McpPageTests.swift "" McpPage.swift
run skill-pills SkillPillsTests.swift "$ROOT/test/fixtures/skill_pills.json" SkillPills.swift
run thread-find ThreadFindTests.swift "" ThreadFind.swift
run viewer-rail ViewerRailTests.swift "" ViewerRail.swift
run viewer-system ViewerSystemTests.swift "" ViewerSystem.swift ViewerRail.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift
run link-grammar LinkGrammarTests.swift "" DataLinkGrammar.swift
run conversation-markdown ConversationMarkdownTests.swift "" ConversationMarkdown.swift DataLinkGrammar.swift
run reply-images ReplyImagesTests.swift "" ReplyImages.swift
run ref-links RefLinksTests.swift "" RefLinks.swift DataLinkGrammar.swift
run file-fetch FileFetchTests.swift "" FileFetch.swift DataLinkGrammar.swift
run render-board RenderBoardTests.swift "" RenderBoard.swift
run diff-model DiffModelTests.swift "" DiffModel.swift
run design-review DesignReviewTests.swift "" DesignReview.swift
run design-marks DesignMarksTests.swift "" DesignMarks.swift DesignReview.swift
run review-model ReviewModelTests.swift "" ReviewModel.swift
run picture-tries PictureTriesTests.swift "" PictureTries.swift
run room-refresh RoomRefreshTests.swift "" RoomRefresh.swift
run room-posting RoomPostingTests.swift "" RoomPosting.swift
run solidcraft-web-policy SolidCraftWebPolicyTests.swift "" SolidCraftWebPolicy.swift
run chatrows ChatRowsTests.swift "" ChatRowModel.swift
run chat-decision ChatDecisionModelTests.swift "" ChatDecisionModel.swift
run thread-scroll-logic ThreadScrollLogicTests.swift "$ROOT/mobile/ios/Backplane/DataViews.swift" ThreadScrollLogic.swift
run open-lists OpenListsTests.swift "" OpenLists.swift
run home-feed HomeModelTests.swift "" HomeModel.swift HomeFeed.swift ../Shared/Glance.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift
run design-palette DesignPaletteTests.swift "" DesignPalette.swift
run duo-layout DuoLayoutTests.swift "" DuoLayout.swift DuoSplit.swift
run thread-bar ThreadBarTests.swift "" ThreadBar.swift
run composer-shape ComposerShapeTests.swift "" ComposerShape.swift
run composer-sizing ComposerSizingTests.swift "" ComposerSizing.swift
run thread-chrome ThreadChromeTests.swift "" ThreadChrome.swift
run conversation-activity ConversationActivityModelTests.swift "" ConversationActivityModel.swift
run conversation-tray ConversationTrayModelTests.swift "" ConversationTrayModel.swift
run thread-room ThreadRoomTests.swift "" ThreadRoom.swift
run favorite-models FavoriteModelsTests.swift "$ROOT/test/mobile/favorite_models_cases.json" FavoriteModels.swift
run model-deck ModelDeckTests.swift "$ROOT/test/mobile/model_deck_cases.json" ModelDeck.swift
run duo-split DuoSplitTests.swift "" DuoSplit.swift
run box-select BoxSelectTests.swift "" BoxSelect.swift
run connect-lifecycle ConnectLifecycleTests.swift "" ConnectLifecycle.swift
run settings-model SettingsModelTests.swift "" SettingsModel.swift
run live-paras LiveParasTests.swift "" LiveParas.swift
run spoken-answer SpokenAnswerTests.swift "" SpokenAnswer.swift ../Shared/Glance.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift
run spoken-turn SpokenTurnTests.swift "" SpokenTurn.swift SpokenAnswer.swift ../Shared/Glance.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift
run snapshot-store SnapshotStoreTests.swift "" SnapshotStore.swift DataModels.swift DataRows.swift SectionMenu.swift SwarmModel.swift HomeModel.swift WireJSON.swift FavoriteModels.swift FileFetch.swift ThreadGroups.swift TermModels.swift Outbox.swift Copyable.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift RefLinks.swift DataLinkGrammar.swift
run home-preview-fixtures HomePreviewFixturesTests.swift "" HomePreviewFixtures.swift DataModels.swift DataRows.swift SectionMenu.swift SwarmModel.swift HomeModel.swift WireJSON.swift FavoriteModels.swift FileFetch.swift ThreadGroups.swift TermModels.swift Outbox.swift Copyable.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift RefLinks.swift DataLinkGrammar.swift
run home-search HomeSearchModelTests.swift "" HomeSearchModel.swift HomePreviewFixtures.swift DataModels.swift DataRows.swift SectionMenu.swift SwarmModel.swift HomeModel.swift WireJSON.swift FavoriteModels.swift FileFetch.swift ThreadGroups.swift TermModels.swift Outbox.swift Copyable.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift RefLinks.swift DataLinkGrammar.swift
run home-new-thread HomeNewThreadModelTests.swift "" HomeNewThreadModel.swift
run home-focus HomeFocusModelTests.swift "" HomeFocusModel.swift

wait
# alone, after the others: it runs on a clock ten times as fast as life, so a Mac busy compiling beside it is a line that stalls for seconds
run voice-upload VoiceUploadTests.swift "" VoiceUpload.swift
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
