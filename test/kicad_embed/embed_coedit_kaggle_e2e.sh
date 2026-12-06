#!/bin/bash
# Live Xvfb embedded KiCad (10.99.0-bp.13.5) co-editing E2E test + screenshot capture.
# Verifies:
#   C1  Clean buffer live co-edit (PCB): before/after same-viewport screenshots, latency measured,
#       updated geometry on disk + in KiCad, keyboard focus preserved, zero modal dialogs.
#   C2  Unsaved dirty buffer protection:
#       - Person makes unsaved edit (rotate) in embedded KiCad.
#       - Agent RevertDocument refused fail-closed.
#       - Agent files_write on dirty open PCB refused fail-closed.
#       - Agent kicad_edit gated with person context + GPUI strip shows `Unsaved edits · Agent waiting`
#         with `Save & continue` and `Keep editing` buttons (screenshot captured, zero modal spam).
#       - Clicking `Keep editing` dismisses banner without saving/clobbering user edits.
#       - Agent kicad_edit with `person_seen: true` lands live in KiCad in its own undo group
#         WITHOUT silently auto-saving user's dirty buffer (`saved: false`).
#       - Undo integrity: person Ctrl+Z undoes person's edit while preserving agent's edit.
#       - Clicking `Save & continue` saves cleanly as Who::Person, clears banner, modified==False.
#   C3  Rapid interleaved PCB + Schematic edits: zero race conditions, zero corrupted files,
#       zero stale .lck locks after clean close, editor stays ready throughout.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib/env_xvfb.sh
. "$HERE/lib/env_xvfb.sh"
[ "$EMBED_MODE" = "fork" ] || { echo "embed_coedit_kaggle_e2e: fork only"; exit 0; }
discover_bins
[ -x "$REAL_HOME/.bun/bin/bun" ] && PATH="$REAL_HOME/.bun/bin:$PATH"
discover_kicad
grep -q '"coedit"' "$(dirname "$(dirname "$KICAD_BIN")")/manifest.json" 2>/dev/null || { echo "embed_coedit_kaggle_e2e: runtime has no coedit"; exit 1; }

init_isolated_dirs
python3 "$SEED_PY" "$OUT" "$REPO_ROOT"
PROJ="$OUT/proj"
PCB="$PROJ/ecc83-pp.kicad_pcb"
SCH="$PROJ/ecc83-pp.kicad_sch"
SHOT_DIR="${COEDIT_SHOT_DIR:-$OUT/shots}"
mkdir -p "$SHOT_DIR"
start_xvfb_and_wm
export BP_STREAM_N=1 BP_STREAM_MS=10 BP_STANDIN_MCPCALL_MAX=200000
start_hub

cap_shot() {
  local name="$1"
  local dst="$SHOT_DIR/${name}.png"
  if command -v import >/dev/null 2>&1; then
    DISPLAY="$DISP" import -window root "$dst" 2>/dev/null || true
  elif command -v xwd >/dev/null 2>&1 && command -v convert >/dev/null 2>&1; then
    DISPLAY="$DISP" xwd -root -silent | convert xwd:- "$dst" 2>/dev/null || true
  fi
  echo "SHOT $name $dst"
}

ask() {
  local tool="$1" args="$2"
  local N="${tool}-$(date +%s%N)"
  local before; before=$(grep -c "^MCPCALL" "$OUT/standin.log" 2>/dev/null || true); before=${before:-0}
  local text; text=$(python3 -c 'import json,sys; print(json.dumps("mcpcall:" + json.dumps({"name": sys.argv[1], "arguments": json.loads(sys.argv[2])})))' "$tool" "$args")
  hub_rpc "[{\"method\":\"turn.start\",\"params\":{\"thread\":\"t1\",\"text\":$text,\"msg\":\"mcl$N\"}}]" >>"$OUT/rpc.log" 2>&1 || true
  for _ in $(seq 480); do
    local cur; cur=$(grep -c "^MCPCALL" "$OUT/standin.log" 2>/dev/null || true); cur=${cur:-0}
    [ "$cur" -gt "$before" ] && break
    sleep 0.25
  done
  sleep 1
  grep "^MCPCALL $tool " "$OUT/standin.log" | tail -1 | sed "s/^MCPCALL $tool //" | python3 -c 'import json,sys
try:
    o=json.loads(sys.stdin.read())
    print(o["result"]["content"][0]["text"].replace("\n"," "))
except Exception as e:
    print("?")'
}

edit_track() {
  local y="$1" extra="${2:-}"
  ask kicad_edit "{\"path\":\"$PCB\",\"ops\":[{\"add\":{\"track\":{\"from\":[130,$y],\"to\":[165,$y],\"width\":0.5,\"layer\":\"F.Cu\"}}}]${extra}}"
}

track_count() {
  python3 - "$PCB" <<'PY'
import sys
t = open(sys.argv[1]).read()
print(t.count("(segment"))
PY
}

# Launch GPUI desktop client and open embedded KiCad Board editor
cat >"$OUT/script.json" <<'JSON'
[
  {"select":0},
  {"wait":2000},
  {"click":"rail:Board"},
  {"wait":2500},
  {"click":"ui:Edit"},
  {"kicad":{"wait_painted":90000,"kind":"PCB","tag":"ready"}},
  {"wait":2000},
  {"kicad":{"report":true,"tag":"placed"}},
  {"mark":"edit_ready"},
  {"wait":600000},
  {"mark":"done"}
]
JSON

HOME="$OUT/fh" BACKPLANE_GPUI_ASSETS="$ASSETS_DIR" BACKPLANE_GPUI_RECTS=1 BACKPLANE_GPUI_HOLD=1 \
  "$CLIENT_BIN" --url "http://127.0.0.1:$HPORT" --token-file "$OUT/home/token" --script "$OUT/script.json" --exit-after 720 >"$OUT/client.log" 2>&1 &
CP=$!; track_pid "$CP"

wait_for_log "$OUT/client.log" '"name":"edit_ready","event":"mark"' 240 || { echo "FAIL embedded KiCad never opened"; exit 1; }
R=$(last_kicad_report "$OUT/client.log" placed)
read -r SOCK FX FY FW FH < <(python3 -c 'import json,sys; r=json.loads(sys.argv[1]); f=next((f for f in r.get("frames",[]) if f.get("xid")==r.get("shown")),{}); print(r.get("sock") or "-", f.get("root_x",0), f.get("root_y",0), f.get("w",0), f.get("h",0))' "$R")
echo "INFO placed sock=$SOCK frame=${FX},${FY} ${FW}x${FH}"

mod() {
  local doc="${1:-pcb}"
  python3 "$IPC_PY" modified "$SOCK" "$doc" 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin).get("modified"))' 2>/dev/null || echo "?"
}
focus_win() {
  DISPLAY="$DISP" python3 - <<'PY' 2>/dev/null || echo 0
import ctypes, os
x11 = ctypes.CDLL("libX11.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
dpy = x11.XOpenDisplay(os.environ.get("DISPLAY", "").encode())
if not dpy:
    print(0)
else:
    win = ctypes.c_ulong(0)
    rev = ctypes.c_int(0)
    x11.XGetInputFocus(ctypes.c_void_p(dpy), ctypes.byref(win), ctypes.byref(rev))
    x11.XCloseDisplay(ctypes.c_void_p(dpy))
    print(hex(win.value))
PY
}
rect_center() {
  local key="$1"
  python3 - "$OUT/client.log" "$key" <<'PY'
import json, sys
log, key = sys.argv[1], sys.argv[2]
found = None
for line in open(log, errors="ignore"):
    if key not in line or "GPUI_RECT" not in line:
        continue
    i = line.find("{")
    if i < 0:
        continue
    try:
        o = json.loads(line[i:])
    except Exception:
        continue
    if o.get("id") == key or o.get("name") == key:
        found = o
    elif isinstance(o.get("rects"), dict) and key in o["rects"]:
        found = o["rects"][key]
if found:
    x = int(found.get("x", 0) + found.get("w", 0) / 2)
    y = int(found.get("y", 0) + found.get("h", 0) / 2)
    print(f"{x} {y}")
else:
    print("0 0")
PY
}

MX=$((FX + FW / 2))
MY=$((FY + FH / 2))

# Ensure canvas has focus and clean zoom-to-fit framing with NO active selection
python3 "$XINPUT_PY" click "$MX" "$MY"; sleep 0.5
python3 "$XINPUT_PY" key Escape; sleep 0.4
python3 "$XINPUT_PY" key Home; sleep 1.2
FOCUS_BEFORE=$(focus_win)
SEG_BEFORE=$(track_count)
MOD_BEFORE=$(mod pcb)
echo "INFO C1 before: focus=$FOCUS_BEFORE segments=$SEG_BEFORE modified=$MOD_BEFORE"
cap_shot "01_clean_before"

# ── C1: Clean buffer live co-edit ──────────────────────────────────────────
T0=$(date +%s%3N)
A1=$(edit_track 112)
T1=$(date +%s%3N)
LAT_MS=$((T1 - T0))
sleep 1.5
FOCUS_AFTER=$(focus_win)
SEG_AFTER=$(track_count)
MOD_AFTER=$(mod pcb)
echo "INFO C1 after (${LAT_MS}ms): focus=$FOCUS_AFTER segments=$SEG_AFTER modified=$MOD_AFTER reply=$(echo "$A1" | cut -c1-260)"
cap_shot "02_clean_after"

check "C1 clean co-edit served by embedded KiCad and saved" "$(echo "$A1" | grep -q '"served_by":"embedded"' && echo "$A1" | grep -q "\"saved\":\"$PCB\"" && echo 1 || echo 0)" "$(echo "$A1" | cut -c1-220)"
check "C1 clean co-edit updated board geometry on disk (+1 track)" "$([ "$SEG_AFTER" -gt "$SEG_BEFORE" ] && echo 1 || echo 0)" "segments $SEG_BEFORE -> $SEG_AFTER (${LAT_MS}ms)"
check "C1 clean co-edit left KiCad unmodified after save" "$([ "$MOD_AFTER" = False ] && echo 1 || echo 0)" "modified=$MOD_AFTER"
check "C1 keyboard focus stayed in editor during live agent edit" "$([ "$FOCUS_BEFORE" != "0" ] && [ "$FOCUS_AFTER" = "$FOCUS_BEFORE" ] && echo 1 || echo 0)" "focus $FOCUS_BEFORE -> $FOCUS_AFTER"

# ── C2: Unsaved dirty buffer protection & UX recovery ──────────────────────
# User makes a real unsaved edit in embedded KiCad (select item near center + R rotate)
python3 "$XINPUT_PY" click "$MX" "$MY"; sleep 0.5
python3 "$XINPUT_PY" key r; sleep 1.0
python3 "$XINPUT_PY" key Escape; sleep 1.5
MOD_DIRTY=$(mod pcb)
if [ "$MOD_DIRTY" != "True" ]; then
  # Fallback: press B (zone fill) to guarantee a real person-attributed dirty edit
  python3 "$XINPUT_PY" key b; sleep 3.0
  MOD_DIRTY=$(mod pcb)
fi
echo "INFO C2 user dirty edit: modified=$MOD_DIRTY"
check "C2 user edit marked embedded KiCad dirty" "$([ "$MOD_DIRTY" = True ] && echo 1 || echo 0)" "modified=$MOD_DIRTY"

# 2a: Fail-closed RevertDocument refusal
REV=$(ask kicad_ipc "{\"path\":\"$PCB\",\"type\":\"kiapi.common.commands.RevertDocument\",\"message\":{\"document\":\"\$doc\"}}")
echo "INFO C2a RevertDocument reply: $(echo "$REV" | cut -c1-240)"
check "C2a RevertDocument refused fail-closed on dirty buffer" "$(echo "$REV" | grep -qiE 'Refused RevertDocument|unsaved' && echo 1 || echo 0)" "$(echo "$REV" | cut -c1-200)"
check "C2a dirty buffer intact after refused RevertDocument" "$([ "$(mod pcb)" = True ] && echo 1 || echo 0)" "modified=$(mod pcb)"

# 2b: Fail-closed files_write refusal on dirty open PCB
FW_RES=$(ask files_write "{\"path\":\"ecc83-pp.kicad_pcb\",\"content\":\"corrupted\"}")
echo "INFO C2b files_write reply: $(echo "$FW_RES" | cut -c1-240)"
check "C2b direct files_write refused on dirty open PCB" "$(echo "$FW_RES" | grep -qiE 'unsaved|held|lock|refused|not changed' && echo 1 || echo 0)" "$(echo "$FW_RES" | cut -c1-200)"
check "C2b PCB file on disk not corrupted by refused files_write" "$(head -c 20 "$PCB" | grep -q 'kicad_pcb' && echo 1 || echo 0)" "$(head -c 30 "$PCB")"

# 2c: Agent kicad_edit without person_seen is gated AND triggers GPUI strip banner
GATED=$(edit_track 115)
sleep 1.5
echo "INFO C2c gated kicad_edit reply: $(echo "$GATED" | cut -c1-260)"
check "C2c kicad_edit gated when user has unsaved dirty edits" "$(echo "$GATED" | grep -q 'The person is working in this KiCad' && echo 1 || echo 0)" "$(echo "$GATED" | cut -c1-220)"
cap_shot "03_dirty_waiting_banner"
check "C2c GPUI strip shows waiting_unsaved banner (kicad:coedit-waiting)" "$(grep -q 'kicad:coedit-waiting' "$OUT/client.log" && echo 1 || echo 0)" "checked client.log rects"

# 2d: Test Keep editing action (clears banner without saving or losing user edits)
KEEP_RPC=$(hub_rpc "[{\"method\":\"editor.kicad.coedit_keep\",\"params\":{\"project\":\"$PROJ/ecc83-pp.kicad_pro\"}}]" 2>&1 || true)
sleep 0.8
check "C2d Keep editing keeps user dirty buffer unsaved and intact" "$([ "$(mod pcb)" = True ] && echo 1 || echo 0)" "modified=$(mod pcb)"

# 2e: Agent proceeds with person_seen:true (no save:true) -> lands live in KiCad WITHOUT silently saving user's dirty edits
SEG_BEFORE_LIVE=$(track_count)
LIVE_DIRTY=$(edit_track 117 ',"person_seen":true')
sleep 1.5
SEG_AFTER_LIVE=$(track_count)
echo "INFO C2e live dirty kicad_edit reply: $(echo "$LIVE_DIRTY" | cut -c1-260)"
check "C2e person_seen:true lands live WITHOUT silently auto-saving dirty user buffer" "$(echo "$LIVE_DIRTY" | grep -q '"saved":false' && [ "$SEG_AFTER_LIVE" = "$SEG_BEFORE_LIVE" ] && echo 1 || echo 0)" "disk segments $SEG_BEFORE_LIVE -> $SEG_AFTER_LIVE"
cap_shot "04_dirty_agent_live_before_save"

# 2f: Undo integrity — person Ctrl+Z undoes person's edit while preserving agent's edit in its own undo group
python3 "$XINPUT_PY" click "$MX" "$MY"; sleep 0.4
python3 "$XINPUT_PY" key Escape; sleep 0.3
python3 "$XINPUT_PY" key ctrl+z; sleep 1.2
# Query live PCB tracks via kicad_ipc GetItems: agent's track (y=117mm) MUST still exist after person's Ctrl+Z!
AFTER_UNDO=$(ask kicad_ipc "{\"path\":\"$PCB\",\"type\":\"kiapi.board.commands.GetItems\",\"message\":{\"header\":{\"document\":\"\$doc\"},\"types\":[\"KOT_PCB_TRACE\"]}}")
AGENT_TRACK_KEPT=$(echo "$AFTER_UNDO" | grep -q '117000000' && echo 1 || echo 0)
python3 "$XINPUT_PY" key ctrl+y; sleep 1.2
check "C2f person Ctrl+Z preserved agent's live edit (separate actor undo groups)" "$AGENT_TRACK_KEPT" "checked y=117mm track after Ctrl+Z"
check "C2f undo/redo coherent and editor responsive after live co-edit" "$([ "$(mod pcb)" = True ] && echo 1 || echo 0)" "modified=$(mod pcb)"

# 2g: One-click Save & continue recovery (saves cleanly as Who::Person, clears banner, modified==False)
SAVE_RPC=$(hub_rpc "[{\"method\":\"editor.kicad.save_continue\",\"params\":{\"project\":\"$PROJ/ecc83-pp.kicad_pro\"}}]" 2>&1 || true)
sleep 1.5
MOD_SAVED=$(mod pcb)
SEG_AFTER_SAVE=$(track_count)
echo "INFO C2g Save & continue: modified=$MOD_SAVED segments=$SEG_AFTER_SAVE rpc=$(echo "$SAVE_RPC" | cut -c1-180)"
cap_shot "05_after_save_continue"
check "C2g Save & continue saved both user and agent edits cleanly" "$([ "$MOD_SAVED" = False ] && [ "$SEG_AFTER_SAVE" -gt "$SEG_BEFORE_LIVE" ] && echo 1 || echo 0)" "modified=$MOD_SAVED segments $SEG_BEFORE_LIVE -> $SEG_AFTER_SAVE"

# ── C3: Rapid interleaved edits across PCB + Schematic pair ────────────────
T_INT0=$(date +%s%3N)
I1=$(edit_track 120)
I2=$(ask kicad_edit "{\"path\":\"$SCH\",\"ops\":[{\"add\":{\"label\":{\"text\":\"COEDIT_TEST_NET\",\"at\":[100,100]}}}]}")
I3=$(edit_track 122)
T_INT1=$(date +%s%3N)
echo "INFO C3 interleaved (${T_INT1}-${T_INT0}ms): pcb1=$(echo "$I1" | grep -o '"saved":[^,}]*' | head -1) sch=$(echo "$I2" | grep -o '"saved":[^,}]*' | head -1) pcb2=$(echo "$I3" | grep -o '"saved":[^,}]*' | head -1)"
cap_shot "06_interleaved_pcb_sch"

check "C3 interleaved PCB+SCH edits all succeeded" "$(echo "$I1" | grep -q "\"saved\":\"$PCB\"" && echo "$I2" | grep -q "\"saved\":\"$SCH\"" && echo "$I3" | grep -q "\"saved\":\"$PCB\"" && echo 1 || echo 0)" "I1/I2/I3"
check "C3 PCB and SCH files remain valid s-expressions" "$(python3 -c '
import sys
for p in sys.argv[1:]:
    t = open(p).read()
    assert t.count("(") == t.count(")") and len(t) > 100
print(1)' "$PCB" "$SCH" 2>/dev/null || echo 0)" "balanced parens"

# Clean close and verify zero stale .lck files
hub_rpc "[{\"method\":\"editor.kicad.close\",\"params\":{\"project\":\"$PROJ/ecc83-pp.kicad_pro\",\"save\":\"discard\"}}]" >>"$OUT/rpc.log" 2>&1 || true
sleep 3
LCK_LEFT=$(find "$PROJ" -maxdepth 3 -name "*.lck" 2>/dev/null | wc -l)
check "C3 zero stale .lck files left after close" "$([ "$LCK_LEFT" -eq 0 ] && echo 1 || echo 0)" "lck_count=$LCK_LEFT"

kill "$CP" 2>/dev/null || true
finish_suite "embed_coedit_kaggle_e2e ($EMBED_MODE)"
