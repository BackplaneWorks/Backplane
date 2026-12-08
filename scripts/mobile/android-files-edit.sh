#!/bin/bash
# The Android app's Files quick-edit, through real taps on this desktop's headless emulator (scripts/android-emu.sh, never on the screen), against a
# private hub on a temp home (HUB_BIN, a project with README.md and firmware/motor.rs, stand-in agents): open the thread's Files tab, open
# README.md, Edit, type, see "Unsaved", Save (checked on disk: the hub's guarded save wrote it), then Share opens the OS share sheet with the file.
#   scripts/mobile/android-files-edit.sh HUB_BIN APK [OUT]      EMU_PORT (default 5596: this lane's own emulator)
# Screens in OUT/shots: 01-files 02-read 03-edit-dirty 04-saved 05-share-sheet. Exit 1 when a step failed.
set -u
HUB=$(realpath "${1:?hub binary}"); APK=$(realpath "${2:?debug apk}"); ROOT=$(cd "$(dirname "$0")/../.." && pwd); . "$ROOT/scripts/lib-bptmp.sh"
OUT=${3:-$BP_TMP/android-files-edit}; rm -rf "$OUT"; mkdir -p "$OUT/shots"
export EMU_PORT=${EMU_PORT:-5596}; E=$ROOT/scripts/android-emu.sh; UI="python3 $ROOT/scripts/android-ui.py"; A="$E adb shell"; PKG=dev.backplane.mobile.gpui
PORT=${PORT:-$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));p=s.getsockname()[1];s.close();print(p)')}
pids=(); fails=0
stop() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null; done; $E adb reverse --remove tcp:$PORT >/dev/null 2>&1; }
trap stop EXIT; trap "exit 143" INT TERM HUP
shot() { $E adb exec-out screencap -p > "$OUT/shots/$1.png"; }
xy() { $UI find "$@" 2>/dev/null; }
has() { $UI has "$@" 2>/dev/null; }
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails+1)); shot "fail-$fails"; }
want() { local what=$1; shift; for i in $(seq 12); do has "$@" && { ok "$what"; return 0; }; sleep 1; done; bad "$what ('$1' not shown)"; return 1; }
tapt() { local p; p=$(xy "$@") || { bad "no '$1' to tap"; return 1; }; $A input tap $p; sleep 1.5; }
nobt() { for i in 1 2 3; do has "keeps stopping" || return 0; tapt "Close app" exact; sleep 1; done; }
# the hub on a temp home, its project, stand-in agents only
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
(cd "$P" && BACKPLANE_AGENTS=$H/bin BACKPLANE_NO_UPDATE=1 HOME=$H/fh XDG_CONFIG_HOME=$H/fh/.config XDG_DATA_HOME=$H/fh/.local XDG_CACHE_HOME=$H/fh/.cache \
  exec "$HUB" --home "$H/home" --port "$PORT" --host 127.0.0.1 --no-tailscale --foreground > "$H/hub.log" 2>&1) & pids+=($!)
for _ in $(seq 30); do [ -s "$H/home/token" ] && break; sleep 1; done
[ -s "$H/home/token" ] || { echo "the hub did not start"; tail -5 "$H/hub.log"; exit 1; }
sh "$E" start >/dev/null || exit 1
$E adb install -r "$APK" >/dev/null || { echo "install failed"; exit 1; }
$E adb reverse tcp:$PORT tcp:$PORT >/dev/null
ENC=$(python3 -c "import urllib.parse,sys;print(urllib.parse.quote(sys.argv[1],safe=''))" "http://127.0.0.1:$PORT/#token=$(cat "$H/home/token")")
$A pm clear $PKG >/dev/null; $A pm grant $PKG android.permission.POST_NOTIFICATIONS >/dev/null 2>&1
$A "am start -n $PKG/dev.backplane.mobile.DataActivity -d 'bpgpui://pair?url=$ENC'" >/dev/null; sleep 7; nobt
if has "Pair with this hub?"; then set -- $($UI bounds "Pair" exact $(( $($UI count "Pair" exact) - 1 ))); $A input tap $(( ($1 + $3) / 2 )) $(( ($2 + $4) / 2 )); sleep 4; fi
nobt; has "Skip" exact && tapt "Skip" exact; nobt
$A "am start -n $PKG/dev.backplane.mobile.DataActivity -d 'bpgpui://thread/t1'" >/dev/null; sleep 4; nobt
[ -n "${DUMP_ONLY:-}" ] && { shot 00-thread; $UI dump; exit 0; }
want "the thread is open" "driver bring-up"
# the viewer's Files tab
has "Files" exact || tapt "Viewer" exact
tapt "Files" exact; want "the Files tab lists the project" "README.md" exact; shot 01-files
tapt "README.md" exact; want "the note opens, read" "Motor driver board"; shot 02-read
tapt "Edit" exact; want "Edit turns it into a field" "Motor driver board"
p=$(xy "Motor driver board") && { set -- $p; $A input tap $1 $2; sleep 1; $A input keyevent KEYCODE_MOVE_HOME; $A input text "Rev%sB%s-%s"; sleep 1.5; }
want "the bar says Unsaved" "Unsaved"; shot 03-edit-dirty
tapt "Save" exact; sleep 2
grep -q "Rev B - " "$P/README.md" && ok "Save wrote the file through the hub (on disk)" || bad "the file on disk does not hold the edit"
has "Unsaved" && bad "still Unsaved after Save" || ok "Unsaved is gone"; shot 04-saved
tapt "Share" exact; sleep 2; want "Share opens the OS share sheet" "README.md"; shot 05-share-sheet
$A input keyevent KEYCODE_BACK; sleep 1
echo "$fails failed; shots in $OUT/shots"
[ "$fails" = 0 ]
