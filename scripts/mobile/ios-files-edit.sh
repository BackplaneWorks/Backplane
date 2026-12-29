#!/bin/bash
# The iOS Files quick-edit journey (test_files_edit in test/e2e/ios/UITests; DataViewer.swift DataQuickEdit), in the light appearance: a private hub
# on a temp home here (HUB_BIN; README.md and firmware/motor.rs, stand-in agents, loopback) reached from the Mac through an SSH reverse tunnel, the app
# built on the Mac (its own folder) and driven in the Simulator by real taps. Checks the save on this disk. Shots land in OUT (default $BP_TMP/ios-files-edit).
# Run under the mac-heavy lock.   scripts/mobile/ios-files-edit.sh HUB_BIN      env: SIM_UDID (default the booted iPhone 17 Pro), OUT
set -u
HUB=$(realpath "${1:?hub binary}"); ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"; . "$ROOT/scripts/lib-fleet.sh"
OUT=${OUT:-$BP_TMP/ios-files-edit}; rm -rf "$OUT"; mkdir -p "$OUT"; D=bp-ios-p2files; MAC=$(bp_mac_host)
S="ssh -o BatchMode=yes $MAC"; PRE="export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer;"
U=${SIM_UDID:-$($S "$PRE xcrun simctl list devices booted" | awk -F'[()]' '/iPhone 17 Pro \(/ {print $2; exit}')}
[ -n "$U" ] || { echo "no booted iPhone 17 Pro"; exit 1; }
PORT=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));p=s.getsockname()[1];s.close();print(p)')
H=$OUT/hub; P=$OUT/proj; mkdir -p "$H/home" "$P/firmware" "$H/bin" "$H/fh"
printf '# Motor driver board\n\nA 3-phase BLDC driver for the **gimbal** axis.\n\n- [x] 24 V rail current-limited\n- [ ] Check the gate drive on phase A\n' > "$P/README.md"
printf 'pub const TRIP_MA: u32 = 4_200;\npub const MAX_DUTY: u32 = 950;\n' > "$P/firmware/motor.rs"
printf '#!/bin/sh\nexec %s %s "$@"\n' "$(command -v bun)" "$ROOT/test/tools/claude_standin.ts" > "$H/bin/claude"; chmod +x "$H/bin/claude"
for n in codex grok muse; do printf '#!/bin/sh\nexit 1\n' > "$H/bin/$n"; chmod +x "$H/bin/$n"; done
python3 - "$H/home" "$P" <<'PY'
import json, sys, time
H, P = sys.argv[1], sys.argv[2]; NOW = int(time.time())
ev = [{"$": "ProjectCreated", "id": "p1", "title": "driver", "root": P, "at": NOW}, {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "driver bring-up", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": NOW}]
open(H + "/events.jsonl", "w").write("".join(json.dumps(e, separators=(",", ":")) + "\n" for e in ev))
PY
pids=(); trap 'for p in "${pids[@]}"; do kill $p 2>/dev/null; done' EXIT
(cd "$P" && BACKPLANE_AGENTS=$H/bin BACKPLANE_NO_UPDATE=1 HOME=$H/fh XDG_CONFIG_HOME=$H/fh/.config XDG_DATA_HOME=$H/fh/.local XDG_CACHE_HOME=$H/fh/.cache \
  exec "$HUB" --home "$H/home" --port "$PORT" --host 127.0.0.1 --no-tailscale --foreground > "$H/hub.log" 2>&1) & pids+=($!)
for _ in $(seq 30); do [ -s "$H/home/token" ] && break; sleep 1; done
[ -s "$H/home/token" ] || { echo "the hub did not start"; exit 1; }
ssh -o BatchMode=yes -o ExitOnForwardFailure=yes -N -R 127.0.0.1:$PORT:127.0.0.1:$PORT $MAC & pids+=($!); sleep 2
rsync -rlpgoD --checksum --delete --exclude build --exclude Backplane/SolidCraftWeb.bundle -e "ssh -o BatchMode=yes" "$ROOT/mobile/ios/" $MAC:$D/ios/ || exit 1
rsync -a --delete -e "ssh -o BatchMode=yes" "$ROOT/test/e2e/ios/" $MAC:$D/e2e/ || exit 1
rsync -a -e "ssh -o BatchMode=yes" "$H/home/token" $MAC:$D/token || exit 1
$S "$PRE cd ~/$D/ios && mkdir -p Backplane/SolidCraftWeb.bundle && xcodebuild -quiet -project Backplane.xcodeproj -scheme Backplane -configuration Debug -sdk iphonesimulator \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath build/dd COMPILER_INDEX_STORE_ENABLE=NO CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- OTHER_SWIFT_FLAGS=-DDATA_APP \
  SWIFT_ACTIVE_COMPILATION_CONDITIONS='GPUI_NATIVE DEBUG' build 2>&1 | grep -E ' error:' | head -20
  xcrun simctl ui $U appearance light; xcrun simctl uninstall $U dev.backplane.gpui >/dev/null 2>&1
  cd ~/$D/e2e && rm -rf ~/$D/out && SIM_UDID=$U OUT=\$HOME/$D/out HUB_HOST=127.0.0.1 HUB_PORT=$PORT HUB_TOKEN_FILE=\$HOME/$D/token \
    APP=\$HOME/$D/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app E2E_DD=\$HOME/$D/e2e-dd sh ./run.sh files-edit | tail -3"
rsync -a --exclude '*.xcresult' --exclude '*.mp4' -e "ssh -o BatchMode=yes" $MAC:$D/out/ "$OUT/"
grep -q "Rev B " "$P/README.md" && echo "ok   the save is on this disk: $(head -1 "$P/README.md")" || echo "FAIL the file on disk does not hold the edit"
python3 -c 'import json,sys; j=json.load(open(sys.argv[1])); print(j["status"]); [print(("ok   " if s["ok"] else "FAIL ")+s["do"]) for s in j["metrics"]["steps"]]' "$OUT/files-edit.json" 2>/dev/null || { tail -20 "$OUT/files-edit.xcodebuild.log"; exit 1; }
ls "$OUT"/*.png
