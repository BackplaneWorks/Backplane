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
python3 "$ROOT/scripts/i18n-check.py"
python3 "$ROOT/scripts/i18n-ios.py" --check
python3 "$ROOT/scripts/check-ios-i18n.py"
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
run() { # name, args for the test, then the app sources
  name=$1; test=$2; shift 2; args=$1; shift
  mkdir "$W/$name"; cp "$T/$test" "$W/$name/main.swift"
  for f in "$@"; do cp "$S/$f" "$W/$name/"; done
  (cd "$W/$name" && xcrun swiftc -O -o t *.swift && ./t $args)
  echo "ok $name"
}
run hub-list HubListTests.swift "$ROOT/test/mobile/hubs_cases.json" HubList.swift
run enterprise EnterpriseLogicTests.swift "$ROOT/test/mobile/enterprise_cases.json" EnterpriseLogic.swift
run thread-groups ThreadGroupsTests.swift "" ThreadGroups.swift
run badge-symbols BadgeSymbolsTests.swift "$ROOT/native/host/src/present/badge.rs" BadgeSymbols.swift
run provider-mark ProviderMarkTests.swift "" ProviderMark.swift
run thread-find ThreadFindTests.swift "" ThreadFind.swift
run voice-edit VoiceEditTests.swift "$ROOT/test/fixtures/voice-edits.json" VoiceEdit.swift
run plot-parts PlotPartsTests.swift "" Plot.swift PlotParts.swift
run wire-json WireJSONTests.swift "" WireJSON.swift DataModels.swift FileFetch.swift ThreadGroups.swift TermModels.swift Outbox.swift Copyable.swift ../Shared/Tr.swift ../Shared/TrCatalog.swift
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
run viewer-rail ViewerRailTests.swift "" ViewerRail.swift
run hub-restart HubRestartTests.swift "" HubRestart.swift
run link-grammar LinkGrammarTests.swift "" DataLinkGrammar.swift
run file-fetch FileFetchTests.swift "" FileFetch.swift DataLinkGrammar.swift
run plan-floorplanner PlanFloorplannerTests.swift "" PlanFloorplannerModel.swift
sh "$ROOT/scripts/mobile/ios-outbox-test.sh" && echo "ok outbox"
run home-model HomeModelTests.swift "" HomeModel.swift
run diff-model DiffModelTests.swift "" DiffModel.swift
run solidcraft-web-policy SolidCraftWebPolicyTests.swift "" SolidCraftWebPolicy.swift
