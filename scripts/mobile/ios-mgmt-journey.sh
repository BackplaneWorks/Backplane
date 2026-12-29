#!/bin/sh
# The iOS BOM and Checks panels journey (test_mgmt in test/e2e/ios/UITests; DataMgmt.swift): a hub of our own (scripts/mobile/data-hub.sh, stand-in
# agents) on this machine's tailnet address with the stand-in parts search (test/kicad_embed/lib/pcbparts_stub.py: no lookup leaves the machine), the
# app built on the Mac and driven in the Simulator. Shots land in $OUT (default $BP_TMP/imgmt/shots). Under the Mac's heavy lock. Android's twin:
# scripts/mobile/android-mgmt.sh.
#   scripts/mobile/ios-mgmt-journey.sh        env: M (the ssh wrapper), SIM_UDID, OUT, HUBBIN, KICAD_RT
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"
. "$ROOT/scripts/lib-fleet.sh"; MAC_HOST=$(bp_mac_host)
[ -x "$HOME/.bun/bin/bun" ] && PATH="$HOME/.bun/bin:$PATH"; export PATH
M=${M:-/home/h/Documents/Backplane/Backplane/build/gpui/mac-ssh}; U=${SIM_UDID:-E3BC1B9E-AE4D-498C-97AF-B22FE897B41F}; OUT=${OUT:-$BP_TMP/imgmt/shots}
IP=$(tailscale ip -4 | head -1); D=bp-imgmt
export H=$BP_TMP/imgmt/hub PORT=${PORT:-3857} HOST=$IP HUBBIN=${HUBBIN:-$ROOT/native/host/target/fast/backplane-hub}
mkdir -p "$OUT" "$H"
SPORT=$(( PORT + 100 )); python3 "$ROOT/test/kicad_embed/lib/pcbparts_stub.py" $SPORT "$H/pcbparts.log" & STUB=$!
trap 'kill $STUB 2>/dev/null; "$ROOT/scripts/mobile/data-hub.sh" stop >/dev/null 2>&1' EXIT
export BACKPLANE_PCBPARTS_URL=http://127.0.0.1:$SPORT/mcp BACKPLANE_PARTS_GAP_MS=300 BACKPLANE_PARTS_LIFE_GAP_S=2 BACKPLANE_PARTS_DK_GAP_S=2
RT=${KICAD_RT:-$(ls -d "$HOME"/.backplane-gpui-fresh/home/kicad/* | tail -1)}; export BACKPLANE_KICAD_CLI=$RT/bin/kicad-cli
"$ROOT/scripts/mobile/data-hub.sh" start >/dev/null || { echo "FAIL: the hub did not start"; exit 1; }
# the board's own schematic, with MPNs the stand-in knows: R1 in stock, C1 out, C2 low
cp "$ROOT/test/files/fixtures/plot/ecc83-pp.kicad_sch" "$H/proj/ecc83.kicad_sch"
python3 - "$H/proj/ecc83.kicad_sch" <<'PY'
import sys
p = sys.argv[1]; s = open(p, encoding="utf-8").read()
for ref, mpn in (("R1", "E2E-FILE"), ("C1", "E2E-LIVE"), ("C2", "E2E-LOW")):
    k = s.index(f'(property "Reference" "{ref}"')
    s = s[:k] + f'(property "MPN" "{mpn}" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes))) ' + s[k:]
open(p, "w", encoding="utf-8").write(s)
PY
RSYNC_RSH=$M rsync -a --delete --exclude build "$ROOT/mobile/ios/" "$MAC_HOST":$D/ios/ || exit 1
RSYNC_RSH=$M rsync -a --delete "$ROOT/test/e2e/ios/" "$MAC_HOST":$D/e2e/ || exit 1
RSYNC_RSH=$M rsync -a "$H/home/token" "$MAC_HOST":$D/token || exit 1
$M "$MAC_HOST" '
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
cd ~/'$D'/ios || exit 1
lockf -k /tmp/bp-mac-heavy.lockf sh -c "
xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator -destination \"generic/platform=iOS Simulator\" \
  -derivedDataPath build/dd CODE_SIGNING_ALLOWED=NO OTHER_SWIFT_FLAGS=-DDATA_APP SWIFT_ACTIVE_COMPILATION_CONDITIONS=\"GPUI_NATIVE DEBUG\" build 2>&1 | grep -E \"error:\" | head -30
cd ~/'$D'/e2e && rm -rf ~/'$D'/out && SIM_UDID='$U' OUT=\$HOME/'$D'/out HUB_HOST='$IP' HUB_PORT='$PORT' HUB_TOKEN_FILE=\$HOME/'$D'/token \
  APP=\$HOME/'$D'/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app E2E_DD=\$HOME/'$D'/e2e-dd sh ./run.sh mgmt
xcrun simctl shutdown '$U'"
'
RSYNC_RSH=$M rsync -a --exclude "*.xcresult" --exclude "*.mp4" "$MAC_HOST":$D/out/ "$OUT/"
grep -c '"PHONE-MPN-1"' "$H/proj/ecc83.kicad_sch" | sed 's/^/PHONE-MPN-1 left in the schematic (want 0): /'
python3 -c 'import json,sys; j=json.load(open(sys.argv[1])); print(j["status"], [(s["do"][:60], s["ok"]) for s in j["metrics"]["steps"]]); sys.exit(0 if j["status"]=="pass" else 1)' "$OUT/mgmt.json" || { tail -20 "$OUT/mgmt.xcodebuild.log"; exit 1; }
