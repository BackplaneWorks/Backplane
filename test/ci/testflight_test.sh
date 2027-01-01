#!/usr/bin/env bash
# The TestFlight upload as .github/workflows/testflight.yml runs it: scripts/ios-archive.sh with IOS_ARCHIVE_LOCAL=1 (the Mac's own runner, no ssh),
# in a made-up repository and home, with stand-ins for the Mac's tools (uname, lockf, ditto), for Xcode's part (mobile/ios/build.sh) and for App
# Store Connect (python3 asc_builds.py). Nothing is built, signed or uploaded. What is checked: the build number always goes up, the same sources
# are never uploaded twice (whichever of the two automatic paths comes second), a forced upload still goes, the dSYMs are kept, and a signing.env
# given for one run is gone after it. Then scripts/ios-testflight-auto.sh, the path from the machine that builds main, with a stand-in for the upload.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/testflight.XXXXXX"); trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
repo="$tmp/repo"; home="$tmp/home"; bin="$tmp/bin"; mkdir -p "$repo/scripts/mobile" "$repo/mobile/ios" "$repo/i18n" "$repo/native/host" "$home/backplane-ios" "$bin"
cp "$ROOT/scripts/ios-archive.sh" "$repo/scripts/"; cp "$ROOT/scripts/mobile/asc_builds.py" "$repo/scripts/mobile/"
printf '[package]\nname = "backplane-hub"\nversion = "0.17.2"\n' > "$repo/native/host/Cargo.toml"
echo '{}' > "$repo/i18n/en.json"; echo 'struct App {}' > "$repo/mobile/ios/App.swift"
# Stage the real gate inputs. Exercise the actual archive entry point with a failing Simulator stand-in.
mkdir -p "$repo/test/e2e/ios/stack" "$repo/test/mobile" "$repo/test/fixtures" "$repo/native/host/src/present" "$repo/native/gpui/src/screens"
touch "$repo/test/fixtures/"{voice-edits,skill_pills}.json "$repo/native/host/src/present/badge.rs" "$repo/native/gpui/src/"{part,screens/timeline}.rs
touch "$repo/scripts/"{i18n-ios,check-ios-stack}.py
cp "$ROOT/scripts/mobile/ios-ship-gate.sh" "$repo/scripts/mobile/"
echo 'echo units >> "$HOME/gates"' > "$repo/scripts/mobile/ios-unit-tests.sh"
cat > "$bin/xcodebuild" <<'SH'
#!/bin/sh
while [ "$1" != -configuration ]; do shift; done
echo "build $2" >> "$HOME/gates"
[ ! -e "$HOME/fail-$2-build" ] || { echo "broken build"; exit 65; }
SH
cat > "$repo/scripts/mobile/ios-stack-check.sh" <<'SH'
[ "$#" = 2 ] && [ "$LIMIT_KB" = 640 ] && [ "$SECS" = 6 ] || exit 2
case "$2" in
  "iPhone 17 Pro") device=phone;;
  "iPhone Duo") device=duo;;
  *) exit 2;;
esac
case "$1" in
  */Debug-iphonesimulator/Backplane.app) config=Debug;;
  */Release-iphonesimulator/Backplane.app) config=Release;;
  *) exit 2;;
esac
echo "stack $config $device" >> "$HOME/gates"
[ ! -e "$HOME/fail-$config-$device-stack" ] || { echo "stack exceeded"; exit 42; }
SH
echo 'echo ui >> "$HOME/gates"; echo "UI failed"; exit 1' > "$repo/scripts/mobile/ios-ui-check.sh"
# Xcode's part: says what it was asked to build, and leaves an archive with dSYMs (or fails when told to)
cat > "$repo/mobile/ios/build.sh" <<'SH'
[ "$1" = archive ] || exit 9
[ ! -e "$HOME/fail-archive" ] || { echo "xcodebuild: error: signing failed"; exit 65; }
. ./signing.env
echo "$MARKETING_VERSION $BUILD_NUMBER $TEAM_ID" >> "$HOME/archived"
mkdir -p build/Backplane.xcarchive/dSYMs/Backplane.app.dSYM; echo dwarf > build/Backplane.xcarchive/dSYMs/Backplane.app.dSYM/sym
echo "uploaded Backplane $MARKETING_VERSION ($BUILD_NUMBER) to App Store Connect (TestFlight)"
SH
git -C "$repo" init -q -b main; git -C "$repo" -c user.name=t -c user.email=t@example.com add -A; git -C "$repo" -c user.name=t -c user.email=t@example.com commit -qm one
printf 'TEAM_ID=MACTEAM\nBUNDLE_ID=dev.backplane.mobile\n' > "$home/backplane-ios/signing.env"
# the Mac's tools
# shellcheck disable=SC2016  # the stand-ins' own variables
{
printf '#!/bin/sh\ncase "$1" in -s) echo Darwin;; -m) echo arm64;; *) echo Darwin;; esac\n' > "$bin/uname"
printf '#!/bin/sh\n[ "$1" = -k ] && shift 2\nexec "$@"\n' > "$bin/lockf"
printf '#!/bin/sh\n# ditto -c -k --keepParent SRC ZIP\n[ -d "$4" ] && echo zip > "$5"\n' > "$bin/ditto"
}
# App Store Connect: --max answers $HOME/asc-max (nothing: unreachable); --build N answers a line; --env PATH is recorded
cat > "$bin/python3" <<'SH'
#!/bin/sh
case "$1" in */asc_builds.py) ;; *) exec /usr/bin/python3 "$@";; esac
shift; echo "$*" >> "$HOME/asc-calls"
case "$1" in
  --max) [ -f "$HOME/asc-max" ] && cat "$HOME/asc-max"; exit 0;;
  --build) echo "{\"build\": \"$2\", \"processing\": \"VALID\"}"; exit 0;;
esac
SH
chmod +x "$bin"/*
# shellcheck disable=SC2086  # ARGS is a list of words
arch() { ( cd "$repo" && env -i PATH="$bin:$PATH" HOME="$home" IOS_ARCHIVE_LOCAL=1 SKIP_SOLIDCRAFT_WEB_BUNDLE=1 "$@" sh scripts/ios-archive.sh "${MODE:-upload}" ${ARGS:-} ); }
build_of() { sed -n 's/^version [0-9.]*, build number \([0-9]*\)$/\1/p' <<<"$1" | tail -1; }

cp "$repo/mobile/ios/build.sh" "$tmp/fake-build"
cp "$ROOT/mobile/ios/build.sh" "$repo/mobile/ios/build.sh"
echo 999912310000 > "$home/asc-max"
# A gate that prints a failure but continues into signing must fail this test too.
echo 'touch "$HOME/signing-started"' >> "$home/backplane-ios/signing.env"
for check in Debug-build Debug-phone-stack Debug-duo-stack Release-build Release-phone-stack Release-duo-stack ui; do
  : > "$home/gates"; touch "$home/fail-$check"
  if out=$(arch IOS_ARCHIVE_FORCE=1 2>&1); then fail "forced upload ignored $check"; fi
  case "$check" in
    *-build) want="broken build";;
    *-stack) want="stack exceeded";;
    ui) want="UI failed";;
  esac
  grep -q "$want" <<<"$out" || { echo "$out"; fail "$check failure did not reach caller"; }
  [ ! -e "$home/bp-gpui-ios/last-upload" ] && [ ! -e "$home/bp-gpui-ios/last-build-number" ] || fail "failed gate recorded an upload"
  [ ! -e "$home/signing-started" ] || fail "signing started after $check failed"
  rm "$home/fail-$check"
done
[ "$(cat "$home/gates")" = $'units\nbuild Debug\nstack Debug phone\nstack Debug duo\nbuild Release\nstack Release phone\nstack Release duo\nui' ] || fail "missing Simulator coverage"
# What blocks a merge is the quick part, and only an explicit word asks for it: an archive gives none (build.sh, above), so it can never go out on it.
: > "$home/gates"; PATH="$bin:$PATH" HOME="$home" sh "$repo/scripts/mobile/ios-ship-gate.sh" "$tmp/dd" merge > /dev/null || fail "the merge part"
[ "$(cat "$home/gates")" = $'units\nbuild Debug\nstack Debug phone\nstack Debug duo' ] || fail "the merge part ran $(tr '\n' ',' < "$home/gates")"
for check in Debug-build Debug-phone-stack Debug-duo-stack; do
  touch "$home/fail-$check"; ! PATH="$bin:$PATH" HOME="$home" sh "$repo/scripts/mobile/ios-ship-gate.sh" "$tmp/dd" merge > /dev/null || fail "the merge part ignored $check"; rm "$home/fail-$check"
done
: > "$home/gates"; ! HOME="$home" sh "$repo/scripts/mobile/ios-ship-gate.sh" "$tmp/dd" quick 2> /dev/null && [ ! -s "$home/gates" ] || fail "an unknown part must stop the gate"
grep -qx '  sh ../../scripts/mobile/ios-ship-gate.sh' "$ROOT/mobile/ios/build.sh" || fail "an archive must run the whole gate"
mv "$repo/scripts/mobile/ios-ship-gate.sh" "$tmp/gate"
if out=$(arch IOS_ARCHIVE_FORCE=1 2>&1); then fail "forced upload without a gate"; fi
grep -q "ios-ship-gate.sh" <<<"$out" || fail "missing gate did not reach archive entry point"
[ ! -e "$home/signing-started" ] || fail "missing gate allowed signing"
mv "$tmp/gate" "$repo/scripts/mobile/ios-ship-gate.sh"
mv "$tmp/fake-build" "$repo/mobile/ios/build.sh"

# Only abandoned private stages are removed.
stages="$home/bp-gpui-ios"
mkdir -p "$stages"/archive.{aaaaaaaa,bbbbbbbb,cccccccc}
touch "$stages"/archive.{aaaaaaaa,bbbbbbbb}/.ios-stage
touch -d '4 days ago' "$stages"/archive.{aaaaaaaa,cccccccc}
# 1. the first upload: the build number is above what App Store Connect holds (far in the future here), the dSYMs are kept
echo 999912310000 > "$home/asc-max"
out=$(arch) || { echo "$out"; fail "the first upload"; }
[ ! -e "$stages/archive.aaaaaaaa" ] && [ -d "$stages/archive.bbbbbbbb" ] && [ -d "$stages/archive.cccccccc" ] || fail "archive cleanup"
n1=$(build_of "$out"); [ "$n1" = 999912310001 ] || { echo "$out"; fail "build number $n1, want one above App Store Connect's 999912310000"; }
grep -qx "0.17.2 999912310001 MACTEAM" "$home/archived" || fail "build.sh did not get the version, the build number and the Mac's signing.env"
z="$home/bp-gpui-ios/dsyms/Backplane-0.17.2-$n1.dSYMs.zip"; [ -f "$z" ] || fail "no dSYMs kept at $z"
grep -qxF "dsyms $z" <<<"$out" || fail "the dSYMs' path was not said"
[ "$(cat "$home/bp-gpui-ios/last-build-number")" = "$n1" ] || fail "last-build-number"

# 2. the same sources again (the other automatic path, or a run started twice): nothing is archived, the same build is named, exit 0
out=$(arch) || fail "an already uploaded tree must exit 0"
grep -q "^already uploaded" <<<"$out" || { echo "$out"; fail "the second upload of the same sources was not recognised"; }
[ "$(build_of "$out")" = "$n1" ] || fail "an already uploaded tree must name the build it went out as"
[ "$(wc -l < "$home/archived")" = 1 ] || fail "the same sources were archived twice"

# 3. forced: uploads again, one above
out=$(arch IOS_ARCHIVE_FORCE=1) || fail "a forced upload"
[ "$(build_of "$out")" = 999912310002 ] || { echo "$out"; fail "a forced upload takes the next build number"; }

# 4. a change under i18n is a new upload; a change elsewhere is not
echo '{"a": 1}' > "$repo/i18n/en.json"; git -C "$repo" -c user.name=t -c user.email=t@example.com commit -qam two
out=$(arch) || fail "an upload after an i18n change"
[ "$(build_of "$out")" = 999912310003 ] || { echo "$out"; fail "an i18n change must upload"; }
echo x > "$repo/README.md"; git -C "$repo" -c user.name=t -c user.email=t@example.com add -A; git -C "$repo" -c user.name=t -c user.email=t@example.com commit -qm three
out=$(arch) || fail "exit 0"; grep -q "^already uploaded" <<<"$out" || fail "a commit that leaves the app's sources alone must not upload"
# a new version of the same sources (a release tag) is a new upload
out=$(arch MARKETING_VERSION=0.18.0) || fail "an upload at a new version"
grep -qx "version 0.18.0, build number 999912310004" <<<"$out" || { echo "$out"; fail "a new version of the same sources must upload"; }
# uncommitted changes to the app are never taken for an earlier upload
echo 'struct App2 {}' >> "$repo/mobile/ios/App.swift"
out=$(arch) || fail "an upload of a changed tree"; grep -q "^already uploaded" <<<"$out" && fail "a tree with uncommitted changes was taken for an earlier upload"
git -C "$repo" checkout -q -- mobile/ios

# 5. App Store Connect unreachable: the Mac's own record is the floor; with neither, no number is chosen blind
rm "$home/asc-max"
out=$(arch IOS_ARCHIVE_FORCE=1) || fail "an upload with App Store Connect unreachable"
[ "$(build_of "$out")" = 999912310006 ] || { echo "$out"; fail "the floor must be the Mac's last-build-number"; }
rm "$home/bp-gpui-ios/last-build-number"; before=$(wc -l < "$home/archived")
if out=$(arch IOS_ARCHIVE_FORCE=1 2>&1); then fail "a build number was chosen blind"; fi
[ "$(wc -l < "$home/archived")" = "$before" ] || fail "an archive was made without a build number floor"
echo 999912310006 > "$home/bp-gpui-ios/last-build-number"

# 6. a failed archive: non-zero, no record, so the next run tries again
: > "$home/fail-archive"; cp "$home/bp-gpui-ios/last-upload" "$tmp/last-upload.before"
echo '{"b": 2}' > "$repo/i18n/en.json"; git -C "$repo" -c user.name=t -c user.email=t@example.com commit -qam four
if out=$(arch 2>&1); then fail "a failed archive must fail the upload"; fi
grep -q "signing failed" <<<"$out" || fail "the archive's own error was not shown"
cmp -s "$home/bp-gpui-ios/last-upload" "$tmp/last-upload.before" || fail "a failed archive was recorded as uploaded"
rm "$home/fail-archive"

# 7. a signing.env for this run only (testflight.yml writes one from the repo's secrets): used for the archive and for App Store Connect, and gone after
mkdir -p "$tmp/asc"; printf 'TEAM_ID=SECRETTEAM\nBUNDLE_ID=dev.backplane.mobile\n' > "$tmp/asc/signing.env"; : > "$home/asc-calls"
rm -f "$home/bp-gpui-ios/ios/signing.env"
out=$(arch IOS_SIGNING_ENV="$tmp/asc/signing.env") || { echo "$out"; fail "an upload with a signing.env of its own"; }
tail -1 "$home/archived" | grep -q " SECRETTEAM$" || fail "the given signing.env was not the one used"
grep -qxF -- "--max --env $tmp/asc/signing.env" "$home/asc-calls" || fail "App Store Connect was not asked with the given signing.env"
[ ! -e "$home/bp-gpui-ios/ios/signing.env" ] || fail "the run's signing.env was left in the build folder"
n=$(build_of "$out")
out=$(MODE=builds ARGS="--build $n --wait 5" arch IOS_SIGNING_ENV="$tmp/asc/signing.env") || fail "builds"
grep -q '"processing": "VALID"' <<<"$out" || fail "builds --build did not answer"
grep -qxF -- "--build $n --wait 5 --env $tmp/asc/signing.env" "$home/asc-calls" || fail "builds did not pass the given signing.env"
for bad in "relative/signing.env" "$tmp/asc/no such" "/etc/passwd;id" "$tmp/asc/missing.env"; do
  if arch IOS_SIGNING_ENV="$bad" >/dev/null 2>&1; then fail "IOS_SIGNING_ENV=$bad was accepted"; fi
done
if (cd "$repo" && env -i PATH="$bin:$PATH" HOME="$home" IOS_SIGNING_ENV="$tmp/asc/signing.env" MAC_SSH=/bin/false sh scripts/ios-archive.sh upload >/dev/null 2>&1); then fail "IOS_SIGNING_ENV without IOS_ARCHIVE_LOCAL"; fi
# and off a Mac, local mode refuses
if (cd "$repo" && env -i PATH="$PATH" HOME="$home" IOS_ARCHIVE_LOCAL=1 sh scripts/ios-archive.sh upload >/dev/null 2>&1) && [ "$(uname -s)" != Darwin ]; then fail "IOS_ARCHIVE_LOCAL=1 ran off a Mac"; fi

# 8. only the newest 20 dSYM archives stay
for i in $(seq 1 25); do : > "$home/bp-gpui-ios/dsyms/Backplane-0.0.$i-1.dSYMs.zip"; touch -d "$((40 - i)) days ago" "$home/bp-gpui-ios/dsyms/Backplane-0.0.$i-1.dSYMs.zip"; done
arch IOS_ARCHIVE_FORCE=1 >/dev/null || fail "an upload"
c=$(find "$home/bp-gpui-ios/dsyms" -name '*.dSYMs.zip' | wc -l); [ "$c" = 20 ] || fail "$c dSYM archives kept, want 20"

# the workflow's own upload settings: Xcode sends the symbols with the build
grep -q '<key>uploadSymbols</key><true/>' "$ROOT/mobile/ios/build.sh" || fail "mobile/ios/build.sh must upload symbols"

# 9. ios-testflight-auto.sh: a change goes up without a wait, merges that land during an upload go up together in the next, and nothing else uploads
a="$tmp/auto"; mkdir -p "$a/src/scripts" "$a/src/mobile/ios" "$a/dev"; git init -q --bare -b main "$a/origin.git"
cp "$ROOT/scripts/ios-testflight-auto.sh" "$a/src/scripts/"
printf '#!/bin/sh\nshift 2\nexec "$@"\n' > "$a/src/scripts/bp-lock.sh"   # bp-lock.sh NAME -- CMD...
chmod +x "$a/src/scripts/"*
git -C "$a/src" init -q -b main; git -C "$a/src" remote add origin "$a/origin.git"
cat > "$a/merge" <<'SH'
#!/bin/sh
# merge FILE TEXT: a commit on origin's main
cd "$(dirname "$0")/src" && echo "$2" > "$1" && git add -A && git -c user.name=t -c user.email=t@example.com commit -qm "$2" && git push -q origin main
SH
chmod +x "$a/merge"; merge() { "$a/merge" "$@"; }
# the upload: records the commit it was given; $AUTO/during runs once in the middle of it; $AUTO/fail fails it
cat > "$a/upload" <<'SH'
#!/usr/bin/env bash
[ "$1" = upload ] || { echo '{"processing": "VALID"}'; exit 0; }
git -C "$TESTFLIGHT_WT" rev-parse HEAD >> "$AUTO/uploads"
[ ! -e "$AUTO/fail" ] || exit 1
if [ -e "$AUTO/during" ]; then mv "$AUTO/during" "$AUTO/during.ran"; . "$AUTO/during.ran"; fi
echo "version 1.0.0, build number $(wc -l < "$AUTO/uploads" | tr -d ' ')"
SH
chmod +x "$a/upload"; cp "$a/upload" "$a/src/scripts/ios-archive.sh"; : > "$a/uploads"
auto() { env AUTO="$a" GPUI_DEV_DIR="$a/dev" TESTFLIGHT_WT="$a/wt" timeout 60 "$a/src/scripts/ios-testflight-auto.sh" "$@"; }
head_of() { git -C "$a/src" rev-parse HEAD; }
ups() { wc -l < "$a/uploads" | tr -d ' '; }
merge mobile/ios/App.swift one
auto run >/dev/null || fail "auto: the first start"; [ "$(ups)" = 0 ] || fail "auto: a first start must only seed"
merge README.md two; auto run >/dev/null || fail "auto: run"; [ "$(ups)" = 0 ] || fail "auto: a commit outside the app uploaded"
merge mobile/ios/App.swift three; first=$(head_of)
echo '"$AUTO/merge" mobile/ios/App.swift four; "$AUTO/merge" README.md five; "$AUTO/merge" mobile/ios/App.swift six' > "$a/during"
out=$(auto run) || { echo "$out"; fail "auto: an upload (a wait before it runs into the timeout)"; }
[ "$(cat "$a/uploads")" = "$first"$'\n'"$(head_of)" ] || { echo "$out"; fail "auto: want the change, then the three merges during its upload as one"; }
auto run >/dev/null || fail "auto: run"; [ "$(ups)" = 2 ] || fail "auto: an uploaded tip went up again"
# a failed tip is not tried again by itself; now tries it, seed skips a change, status says where it stands
merge mobile/ios/App.swift seven; : > "$a/fail"; if auto run >/dev/null; then fail "auto swallowed gate failure"; fi; auto run >/dev/null; [ "$(ups)" = 3 ] || fail "auto: a failed tip must be tried once"
rm "$a/fail"; auto now >/dev/null || fail "auto: now"; [ "$(ups)" = 4 ] || fail "auto: now must try a failed tip again"
merge mobile/ios/App.swift eight; auto seed >/dev/null || fail "auto: seed"; auto run >/dev/null; [ "$(ups)" = 4 ] || fail "auto: a seeded tip uploaded"
out=$(auto status); grep -qx "not running" <<<"$out" && grep -q "^uploaded: $(head_of | cut -c1-10)" <<<"$out" || { echo "$out"; fail "auto: status"; }
# ensure: the same run, detached
merge mobile/ios/App.swift nine; auto ensure || fail "auto: ensure"
for _ in $(seq 1 100); do [ "$(cat "$a/dev/.testflight-uploaded")" = "$(head_of)" ] && break; sleep 0.1; done
[ "$(ups)" = 5 ] || fail "auto: ensure did not upload"; flock "$a/dev/.testflight.lock" true
# A failing gate must not strand a newer tip that arrived while the lock was held.
merge mobile/ios/App.swift ten
echo '"$AUTO/merge" mobile/ios/App.swift eleven; exit 1' > "$a/during"
if auto run >/dev/null; then fail "lost failure when a newer revision arrived"; fi
[ "$(ups)" = 7 ] && [ "$(cat "$a/dev/.testflight-uploaded")" = "$(head_of)" ] || fail "failed upload stranded next revision"

# Cancellation must stop the detached test process before the ship gate returns.
cat > "$repo/scripts/mobile/ios-unit-tests.sh" <<'SH'
trap 'echo stopped > "$HOME/stopped"; exit 1' TERM
echo started > "$HOME/started"
while :; do sleep 1; done
SH
HOME="$home" sh "$repo/scripts/mobile/ios-ship-gate.sh" &
gate_pid=$!
for _ in $(seq 1 100); do [ ! -f "$home/started" ] || break; sleep 0.05; done
kill -TERM "$gate_pid"
if wait "$gate_pid"; then fail "cancelled gate succeeded"; fi
[ -f "$home/stopped" ] || fail "detached test survived cancellation"
echo "testflight_test: ok"
