#!/bin/sh
# Sync native/gpui to the Mac and build there. Never compiles locally.
# usage: scripts/mac-build.sh [cold|check] [extra cargo args...]
#   MAC_DEST=<dir under ~ on the Mac> (default bp-gpui-desktop): a lane's own copy, so lanes do not build each other's sources
#   GPUI_FEATURES (default cef, as dev-build.sh): with cef, dist/ also gets the embedded Chromium's framework and helper apps (scripts/cef-mac-helpers.sh)
# MAC_HOST overrides the SSH destination (or configure BP_MAC_HOST in ~/.config/bp-ci/runners.env).
# Takes the Mac-side lock itself: lockf -k /tmp/bp-mac-heavy.lockf (the Mac has no flock; the hub has no named locks).
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SSH=${MAC_SSH:-$ROOT/build/gpui/mac-ssh}; [ -x "$SSH" ] || SSH=$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")/build/gpui/mac-ssh
# MAC_SSH may also be a command name (ssh), and a checkout without build/gpui/mac-ssh falls back to the ssh on PATH
[ -x "$SSH" ] || SSH=$(command -v "${MAC_SSH:-ssh}" 2>/dev/null || command -v ssh)
. "$ROOT/scripts/lib-fleet.sh"
HOST=$(bp_mac_host); DEST=${MAC_DEST:-bp-gpui-desktop}; FEAT=${GPUI_FEATURES-cef}
case "$DEST" in ''|.|..|*[!A-Za-z0-9_.-]*) echo "invalid MAC_DEST" >&2; exit 2;; esac
COLD=0; CHECK=0; [ "${1:-}" = cold ] && { COLD=1; shift; }; [ "${1:-}" = check ] && { CHECK=1; shift; }
export RSYNC_RSH="$SSH"
$SSH $HOST "mkdir -p ~/$DEST/src/i18n ~/$DEST/src/native/host/src/term ~/$DEST/src/assets/web ~/$DEST/src/scripts ~/$DEST/dist ~/$DEST/logs"
rsync -a --delete --exclude target --exclude target-wincheck --exclude '*.rs.bk' "$ROOT/native/gpui/" $HOST:$DEST/src/native/gpui/
# every file outside native/gpui the client's build reads (its #[path] modules and include_str!/include_bytes!, followed): derived from the
# sources each time (scripts/gpui-outside-files.py), so a fresh copy builds (Nov 20: native/winres.rs and three hub files were missing)
OUTSIDE=$(python3 -I "$ROOT/scripts/gpui-outside-files.py" "$ROOT")
# Cargo resolves local path dependencies, including the optional profiler,
# even when no Rust file references them through an explicit path attribute.
{
    printf '%s\n' "$OUTSIDE"
    git -C "$ROOT" ls-files native/host/crates/bp-plat native/host/crates/bp-prof
} | rsync -a --files-from=- "$ROOT/" $HOST:$DEST/src/
rsync -a "$ROOT/assets/" $HOST:$DEST/src/assets/   # the client compiles in fonts, provider marks and the web colours
rsync -a --delete "$ROOT/i18n/" $HOST:$DEST/src/i18n/   # the client compiles in the language catalogs (i18n.rs include_str!)
rsync -a "$ROOT/scripts/cef-mac-helpers.sh" "$ROOT/scripts/cef-runtime-files.sh" $HOST:$DEST/src/scripts/
# ssh joins its arguments into one command line for the remote shell: each one quoted here, so an empty GPUI_FEATURES stays an empty
# argument (unquoted it vanished and the remote script stopped on "$4: unbound variable") and a cargo argument with a space stays one
q() { printf "'%s'" "$(printf %s "$1" | sed "s/'/'\\\\''/g")"; }
ARGS=; for a in "$DEST" "$FEAT" "$COLD" "$CHECK" "$@"; do ARGS="$ARGS $(q "$a")"; done
$SSH $HOST "lockf -k /tmp/bp-mac-heavy.lockf sh -s --$ARGS" <<'REMOTE'
set -eu
DEST=$HOME/$1; FEAT=${2-}; COLD=${3:-0}; CHECK=${4:-0}; shift 4
[ ! -d /Applications/Xcode.app/Contents/Developer ] || export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
cd $DEST/src/native/gpui
export CARGO_TARGET_DIR=$DEST/target CEF_PATH=$HOME/.cache/backplane/cef-rs
[ "$COLD" = 1 ] && rm -rf "$CARGO_TARGET_DIR"
df -h /System/Volumes/Data | tail -1
rustc --version; cargo --version
F=; [ -n "$FEAT" ] && F="--features $FEAT"
[ "$CHECK" = 1 ] && { rc=0; cargo check --release $F "$@" > $DEST/logs/check.log 2>&1 || rc=$?; grep -vE "^\s+(Compiling|Checking)" $DEST/logs/check.log | head -120; exit $rc; }
/usr/bin/time -l cargo build --release $F "$@" 2> $DEST/logs/build.err || { tail -60 $DEST/logs/build.err; exit 1; }
tail -25 $DEST/logs/build.err
cp "$CARGO_TARGET_DIR/release/backplane-gpui" $DEST/dist/backplane-gpui
case " $FEAT " in *" cef "*)
  # the framework from the cef crate's distribution (CEF_PATH/<version>/cef_macos_aarch64), the helper apps around backplane-cef-helper
  fw=$(find "$CEF_PATH" -maxdepth 4 -type d -name 'Chromium Embedded Framework.framework' | head -1)
  [ -n "$fw" ] || { echo "no Chromium Embedded Framework.framework under $CEF_PATH"; exit 1; }
  sh $DEST/src/scripts/cef-runtime-files.sh "$(dirname "$fw")" $DEST/dist macos
  sh $DEST/src/scripts/cef-mac-helpers.sh $DEST/dist "$CARGO_TARGET_DIR/release/backplane-cef-helper"
  du -sh $DEST/dist/*.framework $DEST/dist/*.app ;;
esac
ls -l $DEST/dist/backplane-gpui
otool -L $DEST/dist/backplane-gpui
REMOTE
