#!/bin/sh
# The native iOS app to TestFlight, from a private staging directory on the Mac, signed with the existing App Store credentials (signing.env,
# ~/.bp-sign) and the bundle that builds already go to. Run under the mac-heavy lock.
#   scripts/ios-archive.sh version   print the resolved MARKETING_VERSION synced with the hub
#   scripts/ios-archive.sh check     a Release device build with GPUI_NATIVE, no signing, no upload (does it compile?)
#   scripts/ios-archive.sh upload    archive, sign and upload to App Store Connect; prints the version and build number
#   scripts/ios-archive.sh builds [--max | --build N [--wait S]]   what App Store Connect holds (scripts/mobile/asc_builds.py on the Mac; read-only, no lock)
# The build number is the Mac's date and minute, and always above every build Apple already holds for the app: before an upload the highest one is
# read from App Store Connect (and from ~/bp-gpui-ios/last-build-number, what this Mac uploaded last), and a date that is not above it (two uploads
# in a minute, a clock set back, a build uploaded from elsewhere) gives that number plus one. An upload that cannot read either stops.
# check and upload take the Mac's own heavy lock (lockf -k /tmp/bp-mac-heavy.lockf), like scripts/mac-build.sh. BP_MEASURE is never set here: that
# flag takes a pairing link from the environment, and an archive must not.
# Two things run `upload` by themselves when main's iOS sources change: .github/workflows/testflight.yml on the Mac's own runner (IOS_ARCHIVE_LOCAL=1:
# this machine is the Mac, nothing goes over ssh), and scripts/ios-testflight-auto.sh from the machine that builds main. They cannot upload the same
# thing twice: the Mac remembers what it uploaded last (the git trees of mobile/ios and i18n, and the version; ~/bp-gpui-ios/last-upload), and an
# upload of exactly that again says "already uploaded" with the build it went out as, and exits 0. IOS_ARCHIVE_FORCE=1 uploads anyway.
# After an upload the archive's dSYMs are kept on the Mac (~/bp-gpui-ios/dsyms/Backplane-<version>-<build>.dSYMs.zip, the newest 20; the line
# "dsyms PATH" says where), for symbolicating a crash log by hand; App Store Connect gets the symbols with the upload itself (mobile/ios/build.sh).
# IOS_SIGNING_ENV (with IOS_ARCHIVE_LOCAL=1): a signing.env to use for this run instead of the Mac's ~/backplane-ios/signing.env (testflight.yml
# writes one from the repo's secrets when they are set); it is taken out of the build folder again when the run ends.
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT" || exit 1

MODE=${1:-check}
case "$MODE" in
  version|check|upload|builds) ;;
  *) echo "usage: $0 [version|check|upload|builds]" >&2; exit 2 ;;
esac

normalize_version() {
  raw=$1
  v=${raw#v}
  v=${v%%-*}
  case "$v" in
    ''|*[!0-9.]*|.*|*.|*..*) return 1 ;;
  esac
  old_ifs=$IFS; IFS=.
  set -- $v
  IFS=$old_ifs
  [ $# -eq 2 ] || [ $# -eq 3 ] || return 1
  printf '%s\n' "$v"
}

semver_gt() {
  lhs=$1 rhs=$2
  old_ifs=$IFS; IFS=.
  set -- $lhs
  a1=${1:-0} a2=${2:-0} a3=${3:-0}
  set -- $rhs
  b1=${1:-0} b2=${2:-0} b3=${3:-0}
  IFS=$old_ifs
  for n in a1 a2 a3 b1 b2 b3; do
    eval "val=\$$n"
    while case "$val" in 0[0-9]*) val=${val#0} ;; *) false ;; esac; do :; done
    eval "$n=\$val"
  done
  [ "$a1" -gt "$b1" ] && return 0
  [ "$a1" -lt "$b1" ] && return 1
  [ "$a2" -gt "$b2" ] && return 0
  [ "$a2" -lt "$b2" ] && return 1
  [ "$a3" -gt "$b3" ] && return 0
  return 1
}

resolve_version() {
  if [ -n "${MARKETING_VERSION:-}" ]; then
    normalize_version "$MARKETING_VERSION" || { echo "ios-archive: invalid MARKETING_VERSION: $MARKETING_VERSION" >&2; return 1; }
    return 0
  fi
  if [ -n "${BACKPLANE_VERSION:-}" ]; then
    normalize_version "$BACKPLANE_VERSION" || { echo "ios-archive: invalid BACKPLANE_VERSION: $BACKPLANE_VERSION" >&2; return 1; }
    return 0
  fi

  head_tags=$(git -C "$ROOT" tag --points-at HEAD 'v[0-9]*' 2>/dev/null || true)
  best_stable=""
  best_pre=""
  for tag in $head_tags; do
    case "$tag" in
      *-*)
        norm=$(normalize_version "$tag" 2>/dev/null) || continue
        if [ -z "$best_pre" ] || semver_gt "$norm" "$best_pre"; then best_pre=$norm; fi
        ;;
      *)
        norm=$(normalize_version "$tag" 2>/dev/null) || continue
        if [ -z "$best_stable" ] || semver_gt "$norm" "$best_stable"; then best_stable=$norm; fi
        ;;
    esac
  done
  if [ -n "$best_stable" ]; then printf '%s\n' "$best_stable"; return 0; fi
  if [ -n "$best_pre" ]; then printf '%s\n' "$best_pre"; return 0; fi

  best=""
  if [ -f "$ROOT/native/host/Cargo.toml" ]; then
    raw_cargo=$(awk '
      /^\[/ { in_pkg = ($0 ~ /^\[package\]([[:space:]]*(#.*)?)?$/) }
      in_pkg && /^[[:space:]]*version[[:space:]]*=/ {
        sub(/^[^"]*"/, ""); sub(/".*$/, ""); print; exit
      }
    ' "$ROOT/native/host/Cargo.toml")
    if [ -n "$raw_cargo" ]; then
      best=$(normalize_version "$raw_cargo") || { echo "ios-archive: invalid version '$raw_cargo' in native/host/Cargo.toml" >&2; return 1; }
    fi
  fi

  rel_tags=$(git -C "$ROOT" tag -l 'v[0-9]*.[0-9]*.[0-9]*' 2>/dev/null || true)
  for tag in $rel_tags; do
    case "$tag" in *-*) continue ;; esac
    norm=$(normalize_version "$tag" 2>/dev/null) || continue
    if [ -z "$best" ] || semver_gt "$norm" "$best"; then best=$norm; fi
  done

  [ -n "$best" ] || { echo "ios-archive: could not resolve hub version from Cargo.toml or git tags" >&2; return 1; }
  printf '%s\n' "$best"
}

if [ "$MODE" != builds ]; then
  VER=$(resolve_version)
  if [ "$MODE" = version ]; then
    printf '%s\n' "$VER"
    exit 0
  fi
fi

# on_mac CMD: run a command line on the Mac (its stdin is ours). Each archive gets a private snapshot, including all gate inputs.
if [ "${IOS_ARCHIVE_LOCAL:-0}" = 1 ]; then
  [ "$(uname -s)" = Darwin ] || { echo "ios-archive: IOS_ARCHIVE_LOCAL=1 is for the Mac itself (this is $(uname -s))" >&2; exit 1; }
  on_mac() { sh -c "$1"; }
  mac_prefix="$HOME/"
else
  M=${MAC_SSH:-$ROOT/build/gpui/mac-ssh}
  if [ ! -x "$M" ]; then
    common=$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
    [ -n "$common" ] && [ -x "$(dirname "$common")/build/gpui/mac-ssh" ] && M="$(dirname "$common")/build/gpui/mac-ssh"
  fi
  [ -x "$M" ] || M=ssh
  . "$ROOT/scripts/lib-fleet.sh"
  MAC_ARCHIVE_HOST=$(bp_mac_host)
  on_mac() { "$M" "$MAC_ARCHIVE_HOST" "$1"; }
  mac_prefix="$MAC_ARCHIVE_HOST:"
  export RSYNC_RSH="$M"
fi
# a signing.env for this run only (local mode); "-" stands for none, so the argument is never empty on its way to the Mac's shell
SIGNING=-
if [ -n "${IOS_SIGNING_ENV:-}" ]; then
  [ "${IOS_ARCHIVE_LOCAL:-0}" = 1 ] || { echo "ios-archive: IOS_SIGNING_ENV needs IOS_ARCHIVE_LOCAL=1" >&2; exit 2; }
  case "$IOS_SIGNING_ENV" in /*) ;; *) echo "ios-archive: IOS_SIGNING_ENV must be an absolute path" >&2; exit 2 ;; esac
  case "$IOS_SIGNING_ENV" in *[!A-Za-z0-9._/-]*) echo "ios-archive: IOS_SIGNING_ENV has a character outside A-Za-z0-9._/-" >&2; exit 2 ;; esac
  [ -f "$IOS_SIGNING_ENV" ] || { echo "ios-archive: no file $IOS_SIGNING_ENV" >&2; exit 2; }
  SIGNING=$IOS_SIGNING_ENV
fi

on_mac 'mkdir -p ~/bp-gpui-ios/ios && cat > ~/bp-gpui-ios/asc_builds.py' < scripts/mobile/asc_builds.py
if [ "$MODE" = builds ]; then
  shift
  for arg in "$@"; do case "$arg" in *[!A-Za-z0-9=-]*) echo "ios-archive: bad argument: $arg" >&2; exit 2 ;; esac; done
  [ "$SIGNING" = - ] || set -- "$@" --env "$SIGNING"
  on_mac "python3 ~/bp-gpui-ios/asc_builds.py $*"
  exit $?
fi

# What is being uploaded, for the Mac's "already uploaded" check: the committed trees of the app's sources and the version. A tree with
# uncommitted changes there has no name, so it is never taken for an earlier upload.
KEY=-
if [ "$MODE" = upload ] && git -C "$ROOT" diff --quiet HEAD -- mobile/ios i18n 2>/dev/null && [ -z "$(git -C "$ROOT" status --porcelain -- mobile/ios i18n 2>/dev/null)" ]; then
  t1=$(git -C "$ROOT" rev-parse -q --verify HEAD:mobile/ios 2>/dev/null || true); t2=$(git -C "$ROOT" rev-parse -q --verify HEAD:i18n 2>/dev/null || true)
  [ -z "$t1" ] || [ -z "$t2" ] || KEY=$t1.$t2.$VER
fi
FORCE=0; [ "${IOS_ARCHIVE_FORCE:-0}" != 1 ] || FORCE=1

# Never rsync into another job's sources while it tests or signs. Keep the repo layout for build.sh archive.
stage=$(on_mac 'cd ~/bp-gpui-ios && dir=$(mktemp -d archive.XXXXXXXX) && touch "$dir/.ios-stage" && echo "$dir"')
printf '%s\n' "$stage" | grep -Eq '^archive[.][[:alnum:]]{8}$' || exit 1
case "$stage" in *[!a-zA-Z0-9.]*) exit 1;; esac
trap 'on_mac "rm -rf ~/bp-gpui-ios/$stage"' EXIT
rsync -rlpgoD --checksum --relative --exclude build --exclude signing.env --exclude SolidCraftWeb.bundle \
  mobile/ios i18n scripts/mobile/ios-*.sh scripts/i18n-*.py scripts/check-ios-*.py \
  test/mobile test/e2e/ios/stack test/fixtures/voice-edits.json test/fixtures/skill_pills.json \
  native/host/src/present/badge.rs native/gpui/src/part.rs native/gpui/src/screens/timeline.rs \
  "${mac_prefix}bp-gpui-ios/$stage/"

on_mac "lockf -k /tmp/bp-mac-heavy.lockf sh -s -- $MODE $VER $KEY $FORCE $SIGNING $stage" <<'REMOTE'
set -u
MODE=$1
VER=$2
KEY=$3
FORCE=$4
SIGNING=$5
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
# Reap only abandoned staging folders created by this script, under the archive lock.
cd "$HOME/bp-gpui-ios" || exit 1
for old in archive.????????; do
  [ "$old" != "$6" ] && [ -d "$old" ] && [ ! -L "$old" ] && [ -f "$old/.ios-stage" ] || continue
  find "$old" -prune -mtime +1 -exec rm -rf {} \; || exit 1
done
cd "$6/mobile/ios" || exit 1
log=
asc_env=
if [ "$SIGNING" != - ]; then
  # this run's own signing.env: used, and taken out again whatever happens (the Mac's own, if it has one, comes back for the next run)
  trap 'rm -f signing.env "$log"' EXIT
  cp "$SIGNING" signing.env || exit 1
  asc_env="--env $SIGNING"
else
  trap 'rm -f "$log"' EXIT
  cp ~/backplane-ios/signing.env signing.env || cp ~/bp-gpui-ios/ios/signing.env signing.env || { echo "ios-archive: no signing.env on this Mac (docs/ios-build.md), and none given" >&2; exit 1; }
fi
if [ "$MODE" = upload ] && [ "$KEY" != - ] && [ "$FORCE" != 1 ] && [ -f ~/bp-gpui-ios/last-upload ]; then
  # "<key> <build>", written after the last upload that App Store Connect took
  read -r was_key was_n < ~/bp-gpui-ios/last-upload || true
  case "$was_n" in ''|*[!0-9]*) was_n= ;; esac
  if [ "$was_key" = "$KEY" ] && [ -n "$was_n" ]; then
    echo "already uploaded: these sources at this version went to App Store Connect as build $was_n (IOS_ARCHIVE_FORCE=1 uploads again)"
    echo "version $VER, build number $was_n"
    exit 0
  fi
fi
mkdir -p build
if [ "${SKIP_SOLIDCRAFT_WEB_BUNDLE:-0}" != 1 ]; then
  sh ./stage-solidcraft-web.sh || exit 1
fi
log=$(mktemp build/ios-archive.XXXXXX)
case "$MODE" in
check)
  s=$(date +%s)
  xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Release -sdk iphoneos -destination 'generic/platform=iOS' \
    -derivedDataPath build/ddc CODE_SIGNING_ALLOWED=NO COMPILER_INDEX_STORE_ENABLE=NO DEBUG_INFORMATION_FORMAT=dwarf \
    MARKETING_VERSION="$VER" SWIFT_ACTIVE_COMPILATION_CONDITIONS="GPUI_NATIVE DATA_APP" build </dev/null >"$log" 2>&1
  rc=$?
  tail -40 "$log"
  [ "$rc" -eq 0 ] && echo "check done (version $VER, $(( $(date +%s) - s ))s)"
  exit "$rc"
  ;;
upload)
  n=$(date +%Y%m%d%H%M)
  # shellcheck disable=SC2086  # asc_env is "--env PATH" or nothing
  held=$(python3 ~/bp-gpui-ios/asc_builds.py --max $asc_env 2>/dev/null | tail -1)
  mine=$(cat ~/bp-gpui-ios/last-build-number 2>/dev/null)
  case "$held" in ''|*[!0-9]*) held= ;; esac
  case "$mine" in ''|*[!0-9]*) mine= ;; esac
  [ -n "$held$mine" ] || { echo "ios-archive: cannot read the builds App Store Connect holds, and no last-build-number here: not choosing a build number blind" >&2; exit 1; }
  for floor in $held $mine; do [ "$n" -gt "$floor" ] || n=$((floor + 1)); done
  MARKETING_VERSION="$VER" BUILD_NUMBER="$n" sh build.sh archive </dev/null >"$log" 2>&1
  rc=$?
  tail -30 "$log"
  [ "$rc" -eq 0 ] || exit "$rc"
  printf '%s\n' "$n" > ~/bp-gpui-ios/last-build-number
  [ "$KEY" = - ] || printf '%s %s\n' "$KEY" "$n" > ~/bp-gpui-ios/last-upload
  # the dSYMs of exactly this build, kept for symbolicating a crash log by hand (the newest 20 stay)
  if [ -d build/Backplane.xcarchive/dSYMs ] && [ -n "$(ls -A build/Backplane.xcarchive/dSYMs 2>/dev/null)" ]; then
    mkdir -p ~/bp-gpui-ios/dsyms
    z=$HOME/bp-gpui-ios/dsyms/Backplane-$VER-$n.dSYMs.zip
    if ditto -c -k --keepParent build/Backplane.xcarchive/dSYMs "$z"; then
      echo "dsyms $z"
      ls -t ~/bp-gpui-ios/dsyms/*.dSYMs.zip 2>/dev/null | tail -n +21 | while read -r old; do rm -f "$old"; done
    else
      echo "ios-archive: could not keep the dSYMs (the upload itself is done)" >&2
    fi
  else
    echo "ios-archive: the archive has no dSYMs (the upload itself is done)" >&2
  fi
  echo "version $VER, build number $n"
  exit 0
  ;;
*)
  echo "unknown mode: $MODE" >&2
  exit 2
  ;;
esac
REMOTE
