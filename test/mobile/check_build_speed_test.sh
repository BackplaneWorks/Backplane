#!/bin/sh
# Regression guard for Android, iOS, and Web build-speed invariants.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
fail() { echo "FAIL: $*" >&2; exit 1; }

# 1. Android Gradle caching, parallel, configuration cache, and daemon defaults
GP="$ROOT/mobile/android/gradle.properties"
for prop in \
  "org.gradle.caching=true" \
  "org.gradle.parallel=true" \
  "org.gradle.configuration-cache=true" \
  "org.gradle.vfs.watch=true" \
  "kotlin.incremental=true" \
  "kotlin.incremental.useClasspathSnapshot=true"
do
  grep -Fxq "$prop" "$GP" || fail "$GP missing $prop"
done
! grep -Eq '^org\.gradle\.daemon=false' "$GP" || fail "$GP must not hard-disable the local Gradle daemon (CI passes --no-daemon)"

# 2. Android i18nCheck must remain cacheable/incremental (no outputs.upToDateWhen { false })
BG="$ROOT/mobile/android/app/build.gradle.kts"
grep -q 'outputs\.file(stamp)' "$BG" || fail "$BG i18nCheck missing cacheable outputs.file(stamp)"
! grep -q 'outputs\.upToDateWhen { false }' "$BG" || fail "$BG must not disable up-to-date checks on i18nCheck"
grep -q 'scripts/i18n-check\.py' "$BG" || fail "$BG missing i18n-check.py"
grep -q 'scripts/i18n-android\.py --check' "$BG" || fail "$BG missing i18n-android.py --check"
grep -q 'scripts/check-android-i18n\.py' "$BG" || fail "$BG missing check-android-i18n.py"

# 3. iOS scripts: checksum rsync without -t (preserves Mac mtimes/DerivedData) & index store disabled
for f in scripts/ios-archive.sh scripts/ios-build.sh scripts/mobile/ios-check.sh; do
  sh -n "$ROOT/$f" || fail "syntax error in $f"
  grep -q 'rsync -rlpgoD --checksum' "$ROOT/$f" || fail "$f must use rsync -rlpgoD --checksum"
  grep -q 'COMPILER_INDEX_STORE_ENABLE=NO' "$ROOT/$f" || fail "$f missing COMPILER_INDEX_STORE_ENABLE=NO"
done
grep -q 'DEBUG_INFORMATION_FORMAT=dwarf' "$ROOT/scripts/ios-archive.sh" || fail "ios-archive.sh check missing DEBUG_INFORMATION_FORMAT=dwarf"

sh -n "$ROOT/mobile/ios/build.sh" || fail "syntax error in mobile/ios/build.sh"
grep -q 'build/dd-archive' "$ROOT/mobile/ios/build.sh" || fail "mobile/ios/build.sh archive should isolate build/dd-archive"
grep -q 'COMPILER_INDEX_STORE_ENABLE=NO' "$ROOT/mobile/ios/build.sh" || fail "mobile/ios/build.sh missing COMPILER_INDEX_STORE_ENABLE=NO"

sh -n "$ROOT/mobile/ios/stage-solidcraft-web.sh" || fail "syntax error in mobile/ios/stage-solidcraft-web.sh"
grep -q 'STAGED_STAMP' "$ROOT/mobile/ios/stage-solidcraft-web.sh" || fail "stage-solidcraft-web.sh missing fast-path STAGED_STAMP"

# 4. iOS unit test runner: parallel execution + -Onone default + all 3 i18n gates intact
IUT="$ROOT/scripts/mobile/ios-unit-tests.sh"
sh -n "$IUT" || fail "syntax error in scripts/mobile/ios-unit-tests.sh"
grep -q 'IOS_TEST_JOBS' "$IUT" || fail "ios-unit-tests.sh missing parallel IOS_TEST_JOBS"
grep -q 'IOS_TEST_SWIFT_OPT:--Onone' "$IUT" || fail "ios-unit-tests.sh missing -Onone default"
grep -q 'i18n-check\.py' "$IUT" || fail "ios-unit-tests.sh missing i18n-check.py"
grep -q 'i18n-ios\.py.*--check' "$IUT" || fail "ios-unit-tests.sh missing i18n-ios.py --check"
grep -q 'check-ios-i18n\.py' "$IUT" || fail "ios-unit-tests.sh missing check-ios-i18n.py"

# 5. Web tsconfig incremental mode
grep -q '"incremental": true' "$ROOT/web/tsconfig.json" || fail "web/tsconfig.json missing incremental: true"

echo "ok: mobile & web build-speed invariants verified"
