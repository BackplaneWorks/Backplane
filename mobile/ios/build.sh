#!/bin/sh
# Build the iOS app with Xcode, on a Mac (docs/ios-build.md).
#   mobile/ios/build.sh sim       Debug, installed and launched on a booted iPhone Simulator
#   mobile/ios/build.sh device    Debug, signed for development, installed on a connected iPhone
#                                 (DEVICE=<id from `xcrun devicectl list devices`>, else the first)
#   mobile/ios/build.sh archive   a signed App Store archive, uploaded to TestFlight (BUILD_NUMBER=<n>
#                                 sets the build number, default the date and minute)
#                                 DRY_RUN=1 archives, signs and exports the .ipa into build/export, and uploads nothing.
#                                 Share to Backplane is embedded when ~/.bp-sign/share.mobileprovision is there and fits; without it
#                                 the archive is made without that extension, and the app does not mention it
#                                 CARPLAY_ENTITLEMENT=1|0 signs for CarPlay or not; unset, the App Store profile is looked at
# MARKETING_VERSION or BACKPLANE_VERSION overrides the app version; otherwise it is synced from the
# hub version (native/host/Cargo.toml / release git tags) when in a repo checkout, or project.pbxproj.
# device and archive read signing.env beside this script (never committed;
# mobile/README.md): TEAM_ID and BUNDLE_ID, and for archive the App Store
# Connect key (ASC_KEY_ID, ASC_ISSUER_ID, ASC_KEY_PATH).
#
# The shipped app is the data/1 native app (DataApp, -DDATA_APP, GPUI_NATIVE):
# no Bend bridge.js, no engine. Every mode builds it.
set -eu
cd "$(dirname "$0")"
MODE=${1:-sim}
export DEVELOPER_DIR=${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}
CONDS="GPUI_NATIVE DATA_APP"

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

resolve_marketing_version() {
  if [ -n "${MARKETING_VERSION:-}" ]; then
    normalize_version "$MARKETING_VERSION" || { echo "invalid MARKETING_VERSION: $MARKETING_VERSION" >&2; return 1; }
    return 0
  fi
  if [ -n "${BACKPLANE_VERSION:-}" ]; then
    normalize_version "$BACKPLANE_VERSION" || { echo "invalid BACKPLANE_VERSION: $BACKPLANE_VERSION" >&2; return 1; }
    return 0
  fi

  if [ -f "../../native/host/Cargo.toml" ]; then
    head_tags=$(git -C ../.. tag --points-at HEAD 'v[0-9]*' 2>/dev/null || true)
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
    raw_cargo=$(awk '
      /^\[/ { in_pkg = ($0 ~ /^\[package\]([[:space:]]*(#.*)?)?$/) }
      in_pkg && /^[[:space:]]*version[[:space:]]*=/ {
        sub(/^[^"]*"/, ""); sub(/".*$/, ""); print; exit
      }
    ' "../../native/host/Cargo.toml")
    if [ -n "$raw_cargo" ]; then
      best=$(normalize_version "$raw_cargo") || { echo "invalid version '$raw_cargo' in native/host/Cargo.toml" >&2; return 1; }
    fi
    rel_tags=$(git -C ../.. tag -l 'v[0-9]*.[0-9]*.[0-9]*' 2>/dev/null || true)
    for tag in $rel_tags; do
      case "$tag" in *-*) continue ;; esac
      norm=$(normalize_version "$tag" 2>/dev/null) || continue
      if [ -z "$best" ] || semver_gt "$norm" "$best"; then best=$norm; fi
    done
    [ -n "$best" ] && { printf '%s\n' "$best"; return 0; }
  fi

  pbx_ver=$(sed -n 's/.*MARKETING_VERSION = \([^;]*\);.*/\1/p' Backplane.xcodeproj/project.pbxproj | head -n 1)
  normalize_version "$pbx_ver" || { echo "could not determine valid MARKETING_VERSION (pbxproj='$pbx_ver')" >&2; return 1; }
}

signing() {
  [ -f signing.env ] || { echo "no signing.env beside $0 (see mobile/README.md)"; exit 1; }
  . ./signing.env
  : "${TEAM_ID:?signing.env sets TEAM_ID}" "${BUNDLE_ID:=dev.backplane.mobile}"
}

# The installed profile called $1, as a plist on stdout: the newest, as Xcode takes it.
profile() {
  for f in $(ls -t "$HOME/Library/MobileDevice/Provisioning Profiles/"*.mobileprovision "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles/"*.mobileprovision "$HOME/.bp-sign/"*.mobileprovision 2>/dev/null | tr ' ' '?'); do
    plist=$(security cms -D -i "$(echo "$f" | tr '?' ' ')" 2>/dev/null) || continue
    if [ "$(printf '%s' "$plist" | plutil -extract Name raw -o - - 2>/dev/null)" = "$1" ]; then printf '%s' "$plist"; return 0; fi
  done
  return 1
}
# Every entitlement $1 (an .app or .appex) was signed with has to be in the profile inside it: said here, before an upload Apple would refuse.
signed_within_profile() {
  codesign -d --entitlements - --xml "$1" 2>/dev/null > build/signed.plist
  security cms -D -i "$1/embedded.mobileprovision" 2>/dev/null > build/profile.plist
  python3 - "$1" <<'PY'
import plistlib, sys
signed = plistlib.load(open("build/signed.plist", "rb")); allowed = plistlib.load(open("build/profile.plist", "rb"))["Entitlements"]
def ok(v, a):
    if isinstance(v, list): return isinstance(a, list) and all(any(ok(x, y) for y in a) for x in v)
    if isinstance(v, str) and isinstance(a, str) and a.endswith("*"): return v.startswith(a[:-1])
    return v == a or (isinstance(a, list) and v in a)
shared = plistlib.load(open(sys.argv[1] + "/Info.plist", "rb")).get("BPShared", "")
if shared not in signed.get("keychain-access-groups", []): sys.exit(f"{sys.argv[1]}: BPShared is {shared!r}, which it is not signed for: the app and its extensions would not find the hubs")
bad = [k for k, v in signed.items() if k not in allowed or not ok(v, allowed[k])]
if bad: sys.exit(f"{sys.argv[1]}: signed with what its profile does not hold: {', '.join(bad)}")
print(f"{sys.argv[1].rsplit('/', 1)[-1]}: {len(signed)} entitlements, all in its profile")
PY
}

# The App Store profile of the share extension, as "<name>": printed when ~/.bp-sign holds one that fits this app, and put where Xcode looks for it.
share_profile() {
  f=$HOME/.bp-sign/share.mobileprovision
  [ -f "$f" ] || { echo "no $f: archived without Share to Backplane" >&2; return 1; }
  plist=$(security cms -D -i "$f" 2>/dev/null) || { echo "$f cannot be read: archived without Share to Backplane" >&2; return 1; }
  val() { printf '%s' "$plist" | plutil -extract "$1" raw -o - - 2>/dev/null; }
  id=$(val 'Entitlements.application-identifier'); name=$(val Name); uuid=$(val UUID)
  [ "$id" = "$TEAM_ID.$BUNDLE_ID.share" ] && [ -n "$name" ] && [ -n "$uuid" ] || { echo "$f is for $id, not $TEAM_ID.$BUNDLE_ID.share: archived without Share to Backplane" >&2; return 1; }
  left=$(python3 -c 'import datetime,plistlib,sys; print(int((plistlib.loads(sys.stdin.buffer.read())["ExpirationDate"]-datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)).total_seconds()))' <<EOF
$plist
EOF
) || left=0
  [ "$left" -gt 0 ] || { echo "$f has expired: archived without Share to Backplane" >&2; return 1; }
  d="$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"; mkdir -p "$d"; [ -f "$d/$uuid.mobileprovision" ] || cp "$f" "$d/$uuid.mobileprovision"
  printf '%s' "$name"
}

case $MODE in
  sim|device|archive) ;;
  *) echo "usage: $0 [sim|device|archive]" >&2; exit 2 ;;
esac

ver=$(resolve_marketing_version)

if [ "${SKIP_SOLIDCRAFT_WEB_BUNDLE:-0}" != 1 ]; then
  sh ./stage-solidcraft-web.sh
fi

case $MODE in
sim)
  xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug \
    -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath build/dd \
    COMPILER_INDEX_STORE_ENABLE=NO MARKETING_VERSION="$ver" SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG $CONDS" build
  app=build/dd/Build/Products/Debug-iphonesimulator/Backplane.app
  dev=$(xcrun simctl list devices booted | grep -o '[0-9A-F-]\{36\}' | head -1)
  if [ -z "$dev" ]; then
    dev=$(xcrun simctl list devices available | grep 'iPhone' | grep -o '[0-9A-F-]\{36\}' | head -1)
    xcrun simctl boot "$dev"
  fi
  xcrun simctl install "$dev" "$app"
  xcrun simctl launch "$dev" dev.backplane.mobile
  echo "simulator $dev: $app"
  ;;
device)
  signing
  xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug \
    -destination 'generic/platform=iOS' -derivedDataPath build/dd -allowProvisioningUpdates \
    COMPILER_INDEX_STORE_ENABLE=NO DEVELOPMENT_TEAM="$TEAM_ID" BASE_BUNDLE_ID="$BUNDLE_ID" MARKETING_VERSION="$ver" build
  app=build/dd/Build/Products/Debug-iphoneos/Backplane.app
  dev=${DEVICE:-$(xcrun devicectl list devices 2>/dev/null | grep -o '[0-9A-F]\{8\}-[0-9A-F-]\{27\}' | head -1)}
  [ -n "$dev" ] || { echo "no iPhone found: connect one (and trust this Mac), or set DEVICE"; exit 1; }
  xcrun devicectl device install app --device "$dev" "$app"
  xcrun devicectl device process launch --device "$dev" "$BUNDLE_ID" || true
  echo "iPhone $dev: $app"
  ;;
archive)
  # The last common path for direct, automatic, forced, tag and manual uploads.
  # A partial source staging without the gate must also fail here.
  sh ../../scripts/mobile/ios-ship-gate.sh
  signing
  auth="-allowProvisioningUpdates -authenticationKeyPath $ASC_KEY_PATH -authenticationKeyID $ASC_KEY_ID -authenticationKeyIssuerID $ASC_ISSUER_ID"
  n=${BUILD_NUMBER:-$(date +%Y%m%d%H%M)}
  # ~/.bp-sign (a keychain password and App Store profiles, never
  # committed): sign by hand with the Distribution identity in the
  # backplane-signing keychain, which works over SSH; else let Xcode sign
  kc=$HOME/Library/Keychains/backplane-signing.keychain-db
  share=""; share_export=""
  if [ -f "$HOME/.bp-sign/kcpass" ] && [ -f "$kc" ]; then
    security unlock-keychain -p "$(cat "$HOME/.bp-sign/kcpass")" "$kc"
    set -- CODE_SIGN_STYLE=Manual CODE_SIGN_IDENTITY="Apple Distribution" OTHER_CODE_SIGN_FLAGS="--keychain $kc" \
      'PROVISIONING_PROFILE_SPECIFIER=$(BP_PROFILE_$(TARGET_NAME))' \
      BP_PROFILE_Backplane="Backplane AppStore" BP_PROFILE_BackplaneIsland="Backplane Island AppStore"
    if share=$(share_profile); then
      set -- "$@" BP_SHARE=YES BP_PROFILE_BackplaneShare="$share"
      share_export="<key>$BUNDLE_ID.share</key><string>$share</string>"
      echo "Share to Backplane is embedded ($share)"
    else share=""; fi
    style="<key>signingStyle</key><string>manual</string>
  <key>signingCertificate</key><string>Apple Distribution</string>
  <key>provisioningProfiles</key><dict>
    <key>$BUNDLE_ID</key><string>Backplane AppStore</string>
    <key>$BUNDLE_ID.island</key><string>Backplane Island AppStore</string>
    $share_export
  </dict>"
  else
    set --
    style="<key>signingStyle</key><string>automatic</string>"
  fi
  # CarPlay needs Apple's approval for this app; the day the profile holds it, the build is signed for it, and until then it is left out
  car=${CARPLAY_ENTITLEMENT:-}
  if [ -z "$car" ]; then
    car=0
    if profile "Backplane AppStore" | grep -q 'com.apple.developer.carplay-voice-based-conversation'; then car=1; fi
  fi
  if [ "$car" = 1 ]; then set -- "$@" BP_ENTITLEMENTS=BackplaneCarPlay.entitlements BP_CARPLAY=YES; echo "signed for CarPlay"; else echo "not signed for CarPlay (the profile does not hold it)"; fi
  dest=upload; [ "${DRY_RUN:-0}" = 1 ] && dest=export
  rm -rf build/Backplane.xcarchive
  xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Release \
    -destination 'generic/platform=iOS' -archivePath build/Backplane.xcarchive -derivedDataPath build/dd-archive \
    COMPILER_INDEX_STORE_ENABLE=NO DEVELOPMENT_TEAM="$TEAM_ID" BASE_BUNDLE_ID="$BUNDLE_ID" MARKETING_VERSION="$ver" CURRENT_PROJECT_VERSION="$n" \
    SWIFT_ACTIVE_COMPILATION_CONDITIONS="$CONDS" \
    "$@" $auth archive
  apps=build/Backplane.xcarchive/Products/Applications/Backplane.app
  if [ -n "$share" ]; then [ -d "$apps/PlugIns/BackplaneShare.appex" ] || { echo "the share extension is missing from the archive" >&2; exit 1; }
  elif [ -d "$apps/PlugIns/BackplaneShare.appex" ]; then echo "an unsigned share extension is in the archive" >&2; exit 1; fi
  for plist in \
    ${share:+"$apps/PlugIns/BackplaneShare.appex/Info.plist"} \
    build/Backplane.xcarchive/Products/Applications/Backplane.app/Info.plist \
    build/Backplane.xcarchive/Products/Applications/Backplane.app/PlugIns/BackplaneIsland.appex/Info.plist
  do
    [ -f "$plist" ] || { echo "missing archive Info.plist: $plist" >&2; exit 1; }
    got_short=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$plist") || { echo "missing CFBundleShortVersionString in $plist" >&2; exit 1; }
    got_build=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$plist") || { echo "missing CFBundleVersion in $plist" >&2; exit 1; }
    [ "$got_short" = "$ver" ] || { echo "version mismatch in $plist: got $got_short, want $ver" >&2; exit 1; }
    [ "$got_build" = "$n" ] || { echo "build mismatch in $plist: got $got_build, want $n" >&2; exit 1; }
  done
  cat > build/export.plist <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>method</key><string>app-store-connect</string>
  <key>destination</key><string>$dest</string>
  <key>teamID</key><string>$TEAM_ID</string>
  $style
  <key>manageAppVersionAndBuildNumber</key><false/>
  <key>uploadSymbols</key><true/>
</dict></plist>
PLIST
  rm -rf build/export
  xcodebuild -exportArchive -archivePath build/Backplane.xcarchive -exportOptionsPlist build/export.plist \
    -exportPath build/export $auth
  if [ "$dest" = export ]; then
    rm -rf build/ipa && mkdir -p build/ipa && unzip -q build/export/Backplane.ipa -d build/ipa
    signed_within_profile build/ipa/Payload/Backplane.app
    signed_within_profile build/ipa/Payload/Backplane.app/PlugIns/BackplaneIsland.appex
    [ -z "$share" ] || signed_within_profile build/ipa/Payload/Backplane.app/PlugIns/BackplaneShare.appex
    echo "exported Backplane $ver ($n) to build/export; nothing was uploaded"
    exit 0
  fi
  echo "uploaded Backplane $ver ($n) to App Store Connect (TestFlight)"
  ;;
esac
