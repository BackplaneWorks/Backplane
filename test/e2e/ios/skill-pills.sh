#!/bin/bash
# Reference pills (`$skill`, `>thread`, `%project`, `@bot`, `#room`, `&model`) on an iOS simulator on the Mac, headless (simctl only), through real taps
# and typing (XCUITest SkillPillRows, UITests/SkillPillTests.swift) against a private hub with skills in its project, a second thread, a bot and a room
# (skill-hub.mjs, thread t5) on a temp home here: test/e2e/ios/skill-pills.sh HUB_BIN [OUT]. Take the work_run lock mac-heavy around it.
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
HUBJS=skill-hub.mjs CLASS=SkillPillRows MAC_DIR=${MAC_DIR:-bp-skill-pill-e2e} SIM=${SIM:-bp-skill-pills} exec "$ROOT/test/e2e/ios/copy-rows.sh" "${1:?hub binary}" "${2:-$ROOT/build/e2e-ios-skill-pills}" test_skill_pills
