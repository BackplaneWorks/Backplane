#!/bin/bash
# The iOS System tab journey (test_system in test/e2e/ios/UITests; DataViewer.swift DataSystemTab): a private hub on a temp home here with a two-board
# system for its project, reached from the Mac through an SSH reverse tunnel, the app built on the Mac (ios-check.sh's folder) and driven in the
# Simulator by real taps: the list, a board from it, the 3D assembly from it. Shots land in OUT (default $BP_TMP/ios-system).
# Run under the mac-heavy lock.   scripts/mobile/ios-system-journey.sh HUB_BIN SYSTEM
#   SYSTEM: a folder with a .kicad_mbsch, its .kicad_mbasm and their boards (Backplane-eCAD's examples/multiboard_sample)
#   env: KICAD_RUNTIME_DIR (an unpacked KiCad or Backplane-eCAD package the hub draws with), OUT
# It makes its own simulator and deletes it.
set -u
HUB=$(realpath "${1:?hub binary}"); SYSTEM=$(realpath "${2:?folder of a multi-board system}")
ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"; . "$ROOT/scripts/lib-fleet.sh"
OUT=${OUT:-$BP_TMP/ios-system}; rm -rf "$OUT"; mkdir -p "$OUT"; D=bp-gpui-ios-mobile; E=$D/system-journey; MAC=$(bp_mac_host)
S="ssh -o BatchMode=yes $MAC"; PRE="export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer;"
PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));p=s.getsockname()[1];s.close();print(p)')
H=$OUT/hub; P=$OUT/proj; mkdir -p "$H/home/kicad" "$H/bin" "$H/fh"; cp -r "$SYSTEM" "$P"
if [ -n "${KICAD_RUNTIME_DIR:-}" ]; then
  R=$(realpath "$KICAD_RUNTIME_DIR"); for c in kicad-cli blood-kicad-cli; do [ -x "$R/bin/$c" ] && export BACKPLANE_KICAD_CLI=$R/bin/$c; done
  [ -n "${BACKPLANE_KICAD_CLI:-}" ] || { echo "no kicad-cli in $R/bin"; exit 1; }
fi
for n in claude codex grok muse; do printf '#!/bin/sh\nexit 1\n' > "$H/bin/$n"; chmod +x "$H/bin/$n"; done
python3 - "$H/home" "$P" <<'PY'
import json, sys, time
H, P = sys.argv[1], sys.argv[2]; NOW = int(time.time())
ev = [{"$": "ProjectCreated", "id": "p1", "title": "mezzanine", "root": P, "at": NOW}, {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "Two boards", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": NOW}]
open(H + "/events.jsonl", "w").write("".join(json.dumps(e, separators=(",", ":")) + "\n" for e in ev))
PY
pids=(); trap 'for p in "${pids[@]}"; do kill $p 2>/dev/null; done' EXIT
(cd "$P" && BACKPLANE_AGENTS=$H/bin BACKPLANE_NO_UPDATE=1 HOME=$H/fh XDG_CONFIG_HOME=$H/fh/.config XDG_DATA_HOME=$H/fh/.local XDG_CACHE_HOME=$H/fh/.cache \
  exec "$HUB" --home "$H/home" --port "$PORT" --host 127.0.0.1 --no-tailscale --foreground > "$H/hub.log" 2>&1) & pids+=($!)
for _ in $(seq 30); do [ -s "$H/home/token" ] && break; sleep 1; done
[ -s "$H/home/token" ] || { echo "the hub did not start"; exit 1; }
[ "${HUB_ONLY:-}" != 1 ] || { echo "hub on $PORT, token in $H/home/token"; wait; exit 0; }
ssh -o BatchMode=yes -o ExitOnForwardFailure=yes -N -R 127.0.0.1:$PORT:127.0.0.1:$PORT "$MAC" & pids+=($!); sleep 2
rsync -rlpgoD --checksum --delete --exclude build --exclude Backplane/SolidCraftWeb.bundle -e "ssh -o BatchMode=yes" "$ROOT/mobile/ios/" "$MAC:$D/ios/" || exit 1
$S "mkdir -p $E" && rsync -a --delete -e "ssh -o BatchMode=yes" "$ROOT/test/e2e/ios/" "$MAC:$E/e2e/" && rsync -a -e "ssh -o BatchMode=yes" "$H/home/token" "$MAC:$E/token" || exit 1
$S "$PRE cd ~/$D/ios && mkdir -p Backplane/SolidCraftWeb.bundle && lockf -k /tmp/bp-mac-heavy.lockf xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath build/dd COMPILER_INDEX_STORE_ENABLE=NO CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- OTHER_SWIFT_FLAGS=-DDATA_APP \
  SWIFT_ACTIVE_COMPILATION_CONDITIONS='GPUI_NATIVE DEBUG' build 2>&1 | grep -E ' error:|BUILD' | head -20
  U=\$(xcrun simctl create bp-ios-system 'iPhone 17') || exit 1; trap \"xcrun simctl shutdown \$U; xcrun simctl delete \$U; rm -rf \$HOME/$E/dd\" EXIT
  cd ~/$E/e2e && rm -rf ~/$E/out && SIM_UDID=\$U OUT=\$HOME/$E/out HUB_HOST=127.0.0.1 HUB_PORT=$PORT HUB_TOKEN_FILE=\$HOME/$E/token \
    APP=\$HOME/$D/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app E2E_DD=\$HOME/$E/dd sh ./run.sh system | tail -3"
rsync -a --exclude '*.xcresult' --exclude '*.mp4' -e "ssh -o BatchMode=yes" "$MAC:$E/out/" "$OUT/"
python3 - "$OUT/system.json" <<'PY' || { for f in build.log system.xcodebuild.log; do [ -s "$OUT/$f" ] && grep -E "error:" "$OUT/$f" | head -5; done; exit 1; }
import json, sys
j = json.load(open(sys.argv[1])); print(j["status"])
for s in j["metrics"].get("steps", []): print(("ok   " if s["ok"] else "FAIL ") + s["do"])
sys.exit(j["status"] != "pass")
PY
ls "$OUT"/*.png
