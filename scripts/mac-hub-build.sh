#!/bin/sh
# Ship the committed tree (git archive of HEAD; the Mac has only openrsync) (native, assets, docs, test, i18n, deploy, web: the hub include_str!s or include_bytes!s from each; web/dist since Nov 19) to the Mac and build the hub and the client there. Never compiles locally.
# usage: scripts/mac-hub-build.sh [hub|gpui|both] [test | test:FILTER]   (default both; test:FILTER runs the matching tests only and prints their output)   -> $DEST/dist/{backplane-hub,backplane-gpui}
# MAC_DEST selects a dedicated build directory under ~ (default bp-e2e). Its src tree is replaced.
# MAC_HOST overrides the SSH destination (or configure BP_MAC_HOST in ~/.config/bp-ci/runners.env).
# Takes the Mac-side lock itself: lockf -k /tmp/bp-mac-heavy.lockf (the Mac has no flock; the hub has no named locks). Needs ~/.cargo or /opt/homebrew/bin cargo on the Mac.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHAT=${1:-both}; TEST=${2:-}
. "$ROOT/scripts/lib-fleet.sh"
HOST=$(bp_mac_host); DEST=${MAC_DEST:-bp-e2e}
case "$DEST" in ''|.|..|*[!A-Za-z0-9_.-]*) echo "invalid MAC_DEST" >&2; exit 2;; esac
SSH="ssh -o BatchMode=yes"; [ -f "$ROOT/build/gpui/mac-ssh" ] && SSH="$ROOT/build/gpui/mac-ssh"
$SSH $HOST "mkdir -p ~/$DEST/src ~/$DEST/dist ~/$DEST/logs"
# Cross-client palettes, recorded Lean reports and the release guard read
# these files at test time. Keep the regular build archive small.
set -- native assets docs test i18n deploy web
if [ -n "$TEST" ]; then
  set -- "$@" .gitignore .github/workflows scripts tools formal/lean-eda/golden \
    mobile/ios/Backplane/AeTheme.swift mobile/android/app/src/main/java/dev/backplane/mobile/AeTheme.kt
fi
git -C "$ROOT" archive --format=tar HEAD "$@" | $SSH $HOST "rm -rf ~/$DEST/src && mkdir -p ~/$DEST/src && tar -x -C ~/$DEST/src"
# the Mac gets no .git: stamp the commit into the binary (BP_COMMIT overrides; /hello then reports it)
COMMIT=${BP_COMMIT:-$(git -C "$ROOT" rev-parse --short=10 HEAD)}
$SSH $HOST "lockf -k /tmp/bp-mac-heavy.lockf sh -s" -- "$WHAT" "${TEST:--}" "$COMMIT" "$DEST" <<'REMOTE'
# Parse both cases before invoking commands that can consume SSH stdin.
(
set -eu
DEST=$HOME/$4
WHAT=${1:-both}; TEST=${2:--}; [ "$TEST" = - ] && TEST=; export BACKPLANE_COMMIT=${3:-unknown}
ulimit -n 10240 2>/dev/null || true
[ ! -d /Applications/Xcode.app/Contents/Developer ] || export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer # a Mac with only the Command Line Tools links with those
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
export CARGO_TARGET_DIR=$DEST/target CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-6}
df -h /System/Volumes/Data | tail -1; rustc --version
test_status=0
build() { # crate dir, binary
  cd "$DEST/src/native/$1"
  log="$DEST/logs/test-$1.log"
  case "$TEST" in
    test:*)
      cargo test --release --bin "$2" "${TEST#test:}" -- --nocapture --test-threads=1 >"$log" 2>&1 || test_status=$?
      grep -vE '^warning|^ *[|]|^ *=|^ *-->|^$' "$log" | tail -60
      return 0 ;;
  esac
  if [ -n "$TEST" ]; then
    cargo test --release --no-fail-fast >"$log" 2>&1 || test_status=$?
    grep -E '^test result|FAILED|failed|^error' "$log" | tail -15
  fi
  cargo build --release > $DEST/logs/build-$1.log 2>&1 || { tail -60 $DEST/logs/build-$1.log; exit 1; }
  rm -f $DEST/dist/$2; cp "$CARGO_TARGET_DIR/release/$2" $DEST/dist/; codesign -s - -f $DEST/dist/$2 >/dev/null 2>&1 || true; ls -l $DEST/dist/$2
}
# separate target dirs: the two crates are not in one workspace
case $WHAT in hub|both) CARGO_TARGET_DIR=$DEST/target-hub build host backplane-hub;; esac
case $WHAT in gpui|both) CARGO_TARGET_DIR=$DEST/target-gpui build gpui backplane-gpui;; esac
exit "$test_status"
) </dev/null
REMOTE
