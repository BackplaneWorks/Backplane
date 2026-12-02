#!/bin/sh
# On the Mac (ios-enterprise-journey.sh copies it there): the Enterprise account and its Cloud Hubs in the Simulator, against an Enterprise server reached
# at SERVER on this Mac (the journey forwards it). The app is driven by BACKPLANE_ENTERPRISE (DataViews.swift, DEBUG): no hands. A screenshot at each
# moment, and what the app said (BPENT lines; they never carry the token).
#   ios-enterprise-mac.sh DIR UDID SERVER       DIR holds ios/ (the app, built), token (the account token), out/ (shots and logs)
set -u
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
D=$1; U=$2; S=$3; OUT=$D/out; APP=$D/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app; B=dev.backplane.gpui
T=$(cat "$D/token"); rm -rf "$OUT"; mkdir -p "$OUT"
trap 'xcrun simctl terminate "$U" $B >/dev/null 2>&1; rm -f "$D/token"' EXIT
xcrun simctl boot "$U" 2>/dev/null; xcrun simctl bootstatus "$U" -b >/dev/null 2>&1
xcrun simctl terminate "$U" $B >/dev/null 2>&1; xcrun simctl uninstall "$U" $B >/dev/null 2>&1; xcrun simctl install "$U" "$APP" || exit 1
# launch [what] [select]: with the account's journey, or (no what) as the person would find the app next time
launch() { xcrun simctl terminate "$U" $B >/dev/null 2>&1; sleep 1
  env ${1:+SIMCTL_CHILD_BACKPLANE_ENTERPRISE="$S $T $1"} ${2:+SIMCTL_CHILD_BACKPLANE_SELECT="$2"} xcrun simctl launch "$U" $B -app.alerts '<false/>' >/dev/null; }
shot() { xcrun simctl io "$U" screenshot "$OUT/$1.png" >/dev/null 2>&1; echo "shot $1"; }
log() { xcrun simctl spawn "$U" log show --last "$1" --predicate 'process == "Backplane"' --style compact 2>/dev/null | grep -E "BPENT" | sed 's/.*BPENT/BPENT/' | grep -v 'bpe_u_'; }
# 1. a phone with no hub: the pairing screen offers the account
launch; sleep 6; shot 1-pairing-screen
# 2. signed in, the account's sheet: the Cloud Hubs with what each is doing
launch sheet; sleep 10; shot 2-account-cloud-hubs
# 3. connect: the Cloud Hub is the hub in use, its threads on the screen
launch connect; sleep 25; shot 3-connected-threads
# 4. the next start, nothing given: still signed in, still on the Cloud Hub; Settings > Hubs shows both
launch "" @settings.hubs; sleep 12; shot 4-next-start-settings-hubs
log 3m > "$OUT/bpent.log"; echo "-- the app said:"; cat "$OUT/bpent.log"
grep -q 'BPENT signin ok' "$OUT/bpent.log" && grep -q 'BPENT conn online' "$OUT/bpent.log"
