#!/bin/sh
# The iPhone journey `paras` (a reply shown as it is written) in the Simulator, against this machine's stand-in hub (ios-paras.mjs). Run under the Backplane lock mac-heavy.
#   BP_TMP=<scratch> HUB=<backplane-hub> [APP=<Backplane.app on the Mac>] [OUT=…] scripts/mobile/ios-paras-journey.sh
# APP is what scripts/ios-build.sh built (its default place). The simulator is made for the run and deleted after it. Results and pictures in $OUT.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); : "${BP_TMP:?}" "${HUB:?}"
. "$ROOT/scripts/lib-fleet.sh"; MAC_HOST=$(bp_mac_host)
M=${M:-$ROOT/build/gpui/mac-ssh}; OUT=${OUT:-$BP_TMP/ios-paras}; D=bp-paras-ios; PORT=${PORT:-3871}
IP=$(tailscale ip -4 | head -1); APP=${APP:-bp-gpui-ios/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app}; mkdir -p "$OUT"
BP_TMP=$BP_TMP IP=$IP PORT=$PORT "$HOME/.bun/bin/bun" "$ROOT/scripts/mobile/ios-paras.mjs" "$HUB" > "$OUT/hub.txt" 2>&1 & H=$!
trap 'kill $H 2>/dev/null; wait $H 2>/dev/null' EXIT
i=0; until grep -q ready "$OUT/hub.txt"; do i=$((i+1)); [ $i -gt 60 ] && { cat "$OUT/hub.txt"; exit 1; }; sleep 1; done
"$M" "$MAC_HOST" "mkdir -p $D"
RSYNC_RSH=$M rsync -a --delete "$ROOT/test/e2e/ios/" "$MAC_HOST":$D/e2e/ && RSYNC_RSH=$M rsync -a "$BP_TMP/ios-paras.token" "$MAC_HOST":$D/token || exit 1
"$M" "$MAC_HOST" "export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; U=\$(xcrun simctl create bp-paras 'iPhone 17') || exit 1; defaults write com.apple.iphonesimulator ConnectHardwareKeyboard -bool false; cd ~/$D/e2e && rm -rf ~/$D/out && SIM_UDID=\$U OUT=\$HOME/$D/out HUB_HOST=$IP HUB_PORT=$PORT HUB_TOKEN_FILE=\$HOME/$D/token HUB_CTL=http://$IP:$((PORT+1)) APP=\$HOME/$APP E2E_DD=\$HOME/$D/e2e-dd sh ./run.sh paras; xcrun simctl shutdown \$U; xcrun simctl delete \$U; rm -f ~/$D/token"
RSYNC_RSH=$M rsync -a --exclude '*.xcresult' "$MAC_HOST":$D/out/ "$OUT/"
python3 -c 'import json,sys; j=json.load(open(sys.argv[1])); print(j["status"], j["notes"][:-1]); m=j["metrics"]; [print(" ", "ok  " if s["ok"] else "FAIL", s["do"]) for s in m["steps"]]; print({k:v for k,v in m.items() if k.endswith("_pt") or k.endswith("_looks")}); sys.exit(j["status"]!="pass")' "$OUT/paras.json" || { tail -15 "$OUT/paras.xcodebuild.log"; exit 1; }
