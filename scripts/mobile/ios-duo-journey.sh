#!/bin/sh
# Box select and an agent at work on the iPhone Duo's layouts (test_duo_* in test/e2e/ios/UITests): a hub of our own (scripts/mobile/data-hub.sh, stand-in
# agents) on this machine's tailnet address, the app driven in the Simulator with real drags. Shots land in $OUT/<phone|wide>.
#   scripts/mobile/ios-duo-journey.sh [phone|wide|duo]...        env: HUBBIN (this branch's hub), OUT, JOURNEYS, M (the ssh wrapper), APP_DIR (the app built already, on the Mac)
# D=<a folder on the Mac> for a run beside another one (default bp-duo-journey).
# MODEL=<a .glb> stands in the project's mech/ too, for a hub without a STEP converter.
# HUB_MAC=<a hub built on the Mac, from its home folder; scripts/mac-hub-build.sh> runs the hub there beside the Simulator, for when this machine has no hub or no memory to build one.
# SIM=<udid>: a simulator that is booted already, as it stands, for one shape (an iPhone Duo somebody opened in Device Hub: a boot or a clone comes back folded).
# Run it under the mac-heavy lock. It makes its own simulators and deletes them; one given with SIM it leaves as it is.
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"; . "$ROOT/scripts/lib-fleet.sh"; MAC_HOST=$(bp_mac_host)
MAIN=${MAIN:-$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")}; M=${M:-$MAIN/build/gpui/mac-ssh}
[ -x "$HOME/.bun/bin/bun" ] && PATH="$HOME/.bun/bin:$PATH"; export PATH
IP=$(tailscale ip -4 | head -1); D=${D:-bp-duo-journey}; APP_DIR=${APP_DIR:-bp-duo-live/ios}; OUT=${OUT:-$BP_TMP/duo-journey/shots}
export H=${H:-$BP_TMP/duo-journey/hub} PORT=${PORT:-3869} HOST=$IP HUBBIN=${HUBBIN:-$ROOT/native/host/target/fast/backplane-hub}
RT=${KICAD_RT:-$(ls -d "$HOME"/.backplane-gpui-fresh/home/kicad/* | tail -1)}; export BACKPLANE_KICAD_CLI=$RT/bin/kicad-cli
mkdir -p "$OUT" "$H"
trap '"$ROOT/scripts/mobile/data-hub.sh" stop >/dev/null 2>&1' EXIT
$M "$MAC_HOST" "mkdir -p $D"
if [ -n "${HUB_MAC:-}" ]; then
  # seeded here, with the same path on both sides (the project's root is in the seed); the hub of this start is a stand-in that ends at once
  case "$H" in /tmp/*) ;; *) echo "HUB_MAC needs H under /tmp"; exit 2;; esac
  HOST=127.0.0.1 HUBBIN=/bin/true "$ROOT/scripts/mobile/data-hub.sh" start >/dev/null 2>&1
  [ -s "$H/home/events.jsonl" ] || { echo "FAIL: no seed"; exit 1; }
  [ -n "${MODEL:-}" ] && cp "$MODEL" "$H/proj/mech/"
  IP=127.0.0.1
  $M "$MAC_HOST" "rm -rf $H; mkdir -p $H" && RSYNC_RSH=$M rsync -a "$H/" "$MAC_HOST":$H/ && RSYNC_RSH=$M rsync -a "$ROOT/test/tools/" "$MAC_HOST":$H/tools/ || exit 1
  $M "$MAC_HOST" 'printf "#!/bin/sh\nexec $HOME/.bun/bin/bun '$H'/tools/claude_standin.ts \"\$@\"\n" > '$H'/bin/claude; cd '$H'/proj
export BACKPLANE_AGENTS='$H'/bin BACKPLANE_NO_UPDATE=1 BP_STANDIN_MODE=stream BP_STREAM_N=8 BP_STREAM_MS=200
nohup $HOME/'$HUB_MAC' --home '$H'/home --port '$PORT' --host 127.0.0.1 --no-tailscale --foreground > '$H'/hub.log 2>&1 < /dev/null & echo $! > '$H'/pid; sleep 5; curl -s -m3 http://127.0.0.1:'$PORT'/hello | head -c 160; echo'
  RSYNC_RSH=$M rsync -a "$MAC_HOST":$H/home/token "$H/home/token" || { echo "FAIL: the hub did not start"; exit 1; }
  trap '$M "$MAC_HOST" "kill \$(cat $H/pid)"' EXIT
else
  "$ROOT/scripts/mobile/data-hub.sh" start >/dev/null || { echo "FAIL: the hub did not start"; exit 1; }
fi
RSYNC_RSH=$M rsync -a --delete "$ROOT/test/e2e/ios/" "$MAC_HOST":$D/e2e/ && RSYNC_RSH=$M rsync -a "$H/home/token" "$MAC_HOST":$D/token || exit 1
rc=0
for shape in ${*:-phone wide}; do
  wide=0; case "$shape" in wide) type="iPad mini (A17 Pro)" wide=1 ;; duo) type="iPhone Duo" ;; *) type="iPhone 17" ;; esac   # (a Duo simulator is folded: its own cover screen)
  $M "$MAC_HOST" 'export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; cd ~/'$D'/e2e || exit 1
U='"${SIM:-}"'
[ -n "$U" ] || { U=$(xcrun simctl create bp-duo-journey-'$shape' "'"$type"'") || exit 1
trap "xcrun simctl shutdown $U; xcrun simctl delete $U" EXIT; }
rm -rf ~/'$D'/out-'$shape'
lockf -k /tmp/bp-mac-heavy.lockf env TEST_RUNNER_DUO_MODEL='${MODEL:+mech/$(basename "${MODEL:-}")}' TEST_RUNNER_DUO_WIDE='$wide' SIM_UDID=$U OUT=$HOME/'$D'/out-'$shape' HUB_HOST='$IP' HUB_PORT='$PORT' HUB_TOKEN_FILE=$HOME/'$D'/token \
  APP=$HOME/'"$APP_DIR"'/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app E2E_DD=$HOME/'$D'/dd sh ./run.sh '"${JOURNEYS:-duo-box duo-live duo-solidcraft}"
  RSYNC_RSH=$M rsync -a --exclude "*.xcresult" --exclude "*.mp4" "$MAC_HOST":$D/out-$shape/ "$OUT/$shape/"
  for j in ${JOURNEYS:-duo-box duo-live duo-solidcraft}; do
    python3 -c 'import json,sys; j=json.load(open(sys.argv[1])); print(sys.argv[2], j["journey"], j["status"]); [print("  ", "ok  " if s["ok"] else "FAIL", s["do"]) for s in j["metrics"].get("steps",[])]; sys.exit(j["status"]!="pass")' "$OUT/$shape/$j.json" "$shape" || rc=1
  done
done
[ -n "${HUB_MAC:-}" ] && RSYNC_RSH=$M rsync -a "$MAC_HOST":$H/home/events.jsonl "$MAC_HOST":$H/hub.log "$H/home/"
# what a sent selection said to the agent
grep -o 'selection: board[^"]*' "$H/home/events.jsonl" | head -1
exit $rc
