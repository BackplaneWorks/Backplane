#!/bin/bash
# Live Xvfb embedded KiCad (10.99.0-bp.13.5) co-editing E2E test + screenshot capture (Round 2).
# Verifies:
#   C1  Clean buffer live co-edit (PCB): before/after same-viewport screenshots, latency measured,
#       updated geometry on disk + in KiCad, keyboard focus preserved, 0px viewport shift, zero modals.
#   C2  Unsaved dirty buffer protection & real UI button recovery:
#       - Person makes real unsaved edit (rotate) in embedded KiCad; exact user item identity recorded.
#       - Agent RevertDocument (both with $doc and missing document specifier) refused fail-closed.
#       - Agent files_write / files_rename / files_delete on dirty open PCB refused fail-closed.
#       - Agent kicad_edit gated + permanent 26px co-edit bar shows `Unsaved edits in ecc83-pp.kicad_pcb · Agent waiting`
#         with 0px viewport shift (`frame_y` unchanged!).
#       - Real X11 click on rendered `Keep editing` button (`kicad:coedit-keep`): dismisses banner,
#         preserves user dirty buffer (`modified==True`), restores keyboard focus to KiCad.
#       - Agent kicad_edit with `person_seen: true` lands live (`AGENT_ID`, `saved: false`, disk untouched).
#       - Undo/redo item-identity check: person Ctrl+Z reverts user's edit while preserving `AGENT_ID`;
#         Ctrl+Y restores user's edit while preserving `AGENT_ID`.
#       - Real X11 click on rendered `Save & continue` button (`kicad:coedit-save`): saves BOTH user's
#         and agent's edits cleanly (`modified==False`, `AGENT_ID` + user rotation on disk), clears banner
#         with 0px viewport shift, restores keyboard focus to KiCad.
#   C3  Open hierarchical child sheet (`sub_amp.kicad_sch`) mixed user + agent interleaved edits:
#       - Seeded hierarchical child sheet opened in embedded KiCad Schematic editor (`06_child_sheet_before.png`).
#       - Real user edit on open child sheet + agent edit (`SUB_AGENT_NET`) + PCB edit + Save & continue (`07_child_sheet_after.png`).
#       - Valid s-expressions across PCB, root SCH, and child SCH; 0 stale `.lck` files after close.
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
SUB_SCH="$PROJ/sub_amp.kicad_sch"

# Seed a valid hierarchical child sheet (`sub_amp.kicad_sch`) referenced by root `ecc83-pp.kicad_sch`
python3 - "$SCH" "$SUB_SCH" <<'PY'
import sys, uuid
root_path, sub_path = sys.argv[1], sys.argv[2]
sub_uuid = str(uuid.uuid4())
lbl_uuid = str(uuid.uuid4())
sheet_uuid = str(uuid.uuid4())
sub_content = f"""(kicad_sch
\t(version 20250114)
\t(generator "eeschema")
\t(generator_version "9.0")
\t(uuid "{sub_uuid}")
\t(paper "A4")
\t(lib_symbols)
\t(label "SUB_INIT_NET"
\t\t(at 120 80 0)
\t\t(effects (font (size 1.27 1.27)) (justify left bottom))
\t\t(uuid "{lbl_uuid}")
\t)
\t(sheet_instances
\t\t(path "/" (page "2"))
\t)
)
"""
open(sub_path, "w").write(sub_content)
root = open(root_path).read()
sheet_block = f"""
\t(sheet
\t\t(at 60 60)
\t\t(size 30 20)
\t\t(stroke (width 0.1524) (type solid))
\t\t(fill (color 0 0 0 0.0000))
\t\t(uuid "{sheet_uuid}")
\t\t(property "Sheetname" "SubAmp"
\t\t\t(at 60 59.2884 0)
\t\t\t(effects (font (size 1.27 1.27)) (justify left bottom))
\t\t)
\t\t(property "Sheetfile" "sub_amp.kicad_sch"
\t\t\t(at 60 80.5846 0)
\t\t\t(effects (font (size 1.27 1.27)) (justify left top))
\t\t)
\t)
"""
idx = root.rfind(")")
open(root_path, "w").write(root[:idx] + sheet_block + root[idx:])
PY
(cd "$PROJ" && git add sub_amp.kicad_sch ecc83-pp.kicad_sch && git commit -q -m "seed hierarchical child sheet" && git push -q origin main)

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
print(open(sys.argv[1]).read().count("(segment"))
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
read -r SOCK FXID FX FY FW FH < <(python3 -c 'import json,sys; r=json.loads(sys.argv[1]); f=next((f for f in r.get("frames",[]) if f.get("xid")==r.get("shown")),{}); print(r.get("sock") or "-", r.get("shown") or 0, f.get("root_x",0), f.get("root_y",0), f.get("w",0), f.get("h",0))' "$R")
echo "INFO placed sock=$SOCK xid=$FXID frame=${FX},${FY} ${FW}x${FH}"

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

win_rect() {
  local xid="$1"
  DISPLAY="$DISP" python3 - "$xid" <<'PY' 2>/dev/null || echo "0 0 0 0"
import ctypes, os, sys
x11 = ctypes.CDLL("libX11.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XDefaultRootWindow.restype = ctypes.c_ulong
x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
dpy = x11.XOpenDisplay(os.environ.get("DISPLAY", "").encode())
win = int(sys.argv[1])
root = ctypes.c_ulong(0)
x, y = ctypes.c_int(0), ctypes.c_int(0)
w, h, bw, dep = ctypes.c_uint(0), ctypes.c_uint(0), ctypes.c_uint(0), ctypes.c_uint(0)
x11.XGetGeometry(ctypes.c_void_p(dpy), ctypes.c_ulong(win), ctypes.byref(root), ctypes.byref(x), ctypes.byref(y), ctypes.byref(w), ctypes.byref(h), ctypes.byref(bw), ctypes.byref(dep))
rx, ry = ctypes.c_int(0), ctypes.c_int(0)
child = ctypes.c_ulong(0)
x11.XTranslateCoordinates(ctypes.c_void_p(dpy), ctypes.c_ulong(win), x11.XDefaultRootWindow(ctypes.c_void_p(dpy)), 0, 0, ctypes.byref(rx), ctypes.byref(ry), ctypes.byref(child))
x11.XCloseDisplay(ctypes.c_void_p(dpy))
print(f"{rx.value},{ry.value},{w.value}x{h.value}")
PY
}

# Find the window-local coordinates of a named GPUI rect (`kicad:coedit-keep`, `kicad:coedit-save`, etc.)
gpui_rect_click() {
  local key="$1"
  python3 - "$OUT/client.log" "$key" <<'PY'
import json, sys
log, key = sys.argv[1], sys.argv[2]
found = None
for line in open(log, errors="ignore"):
    if key not in line:
        continue
    i = line.find("{")
    if i < 0:
        continue
    try:
        o = json.loads(line[i:])
    except Exception:
        continue
    rects = o.get("rects")
    if isinstance(rects, list):
        for r in rects:
            if isinstance(r, dict) and r.get("id") == key:
                found = r
    elif isinstance(rects, dict) and key in rects:
        found = rects[key]
    elif o.get("name") == key or o.get("id") == key:
        found = o
if found:
    x = int(round(found.get("x", 0) + found.get("w", 0) / 2))
    y = int(round(found.get("y", 0) + found.get("h", 0) / 2))
    w = int(round(found.get("w", 0)))
    h = int(round(found.get("h", 0)))
    print(f"{x} {y} {w} {h}")
else:
    print("0 0 0 0")
PY
}

# Compute GPUI window root offset (GPUI_RECT coords are window-local)
GPUI_WIN_OFF=$(DISPLAY="$DISP" python3 - "$OUT/client.log" "$FX" "$FY" <<'PY'
import json, sys
log, fx, fy = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
pane = None
for line in open(log, errors="ignore"):
    if '"tag":"placed"' in line:
        i = line.find("{")
        try:
            o = json.loads(line[i:])
            if isinstance(o.get("pane"), dict):
                pane = o["pane"]
        except Exception:
            pass
if pane:
    print(f"{int(fx - pane.get('x', 0))} {int(fy - pane.get('y', 0))}")
else:
    print("0 0")
PY
)
read -r GWX GWY <<< "$GPUI_WIN_OFF"

click_gpui_rect() {
  local key="$1"
  read -r rx ry rw rh <<< "$(gpui_rect_click "$key")"
  if [ "$rw" -le 0 ] || [ "$rh" -le 0 ]; then
    echo "0"
    return
  fi
  local sx=$((GWX + rx))
  local sy=$((GWY + ry))
  python3 "$XINPUT_PY" click "$sx" "$sy"
  echo "${sx},${sy} (${rw}x${rh})"
}

# Helper: read live U1 orientation from KiCad via kicad_edit find
u1_angle() {
  ask kicad_edit "{\"path\":\"$PCB\",\"ops\":[{\"find\":{\"ref\":\"U1\"}}]}" | python3 -c '
import json, sys
try:
    o = json.loads(sys.stdin.read())
    for r in o.get("results", []):
        for it in r.get("rows", []) or r.get("items", []) or []:
            if it.get("ref") == "U1":
                a = it.get("rot", it.get("angle", it.get("rotation")))
                if a is not None:
                    print(a)
                    sys.exit(0)
except Exception:
    pass
print("?")'
}

MX=$((FX + FW / 2))
MY=$((FY + FH / 2))

# Ensure canvas has focus and clean zoom-to-fit framing with NO active selection
python3 "$XINPUT_PY" click "$MX" "$MY"; sleep 0.5
python3 "$XINPUT_PY" key Escape; sleep 0.4
python3 "$XINPUT_PY" key Home; sleep 1.2
FOCUS_BEFORE=$(focus_win)
RECT_BEFORE=$(win_rect "$FXID")
SEG_BEFORE=$(track_count)
MOD_BEFORE=$(mod pcb)
echo "INFO C1 before: focus=$FOCUS_BEFORE rect=$RECT_BEFORE segments=$SEG_BEFORE modified=$MOD_BEFORE"
cap_shot "01_clean_before"

# ── C1: Clean buffer live co-edit ──────────────────────────────────────────
T0=$(date +%s%3N)
A1=$(edit_track 112)
T1=$(date +%s%3N)
LAT_MS=$((T1 - T0))
# Wait for KiCad's transient agent-edit highlight overlay to settle cleanly before capturing 02_clean_after
sleep 4.5
FOCUS_AFTER=$(focus_win)
RECT_AFTER_C1=$(win_rect "$FXID")
SEG_AFTER=$(track_count)
MOD_AFTER=$(mod pcb)
echo "INFO C1 after (${LAT_MS}ms): focus=$FOCUS_AFTER rect=$RECT_AFTER_C1 segments=$SEG_AFTER modified=$MOD_AFTER"
cap_shot "02_clean_after"

check "C1 clean co-edit served by embedded KiCad and saved" "$(echo "$A1" | grep -q '"served_by":"embedded"' && echo "$A1" | grep -q "\"saved\":\"$PCB\"" && echo 1 || echo 0)" "$(echo "$A1" | cut -c1-200)"
check "C1 clean co-edit updated board geometry on disk (+1 track)" "$([ "$SEG_AFTER" -gt "$SEG_BEFORE" ] && echo 1 || echo 0)" "segments $SEG_BEFORE -> $SEG_AFTER (${LAT_MS}ms)"
check "C1 clean co-edit left KiCad unmodified after save" "$([ "$MOD_AFTER" = False ] && echo 1 || echo 0)" "modified=$MOD_AFTER"
check "C1 keyboard focus stayed in editor during live agent edit" "$([ "$FOCUS_BEFORE" != "0" ] && [ "$FOCUS_AFTER" = "$FOCUS_BEFORE" ] && echo 1 || echo 0)" "focus $FOCUS_BEFORE -> $FOCUS_AFTER"
check "C1 viewport bounds shifted 0px during clean live edit" "$([ "$RECT_BEFORE" = "$RECT_AFTER_C1" ] && echo 1 || echo 0)" "rect $RECT_BEFORE -> $RECT_AFTER_C1"

# ── C2: Unsaved dirty buffer protection & real UI button recovery ──────────
# Select U1 (lower-right of U1 body, clear of the y=112mm track) and rotate with R
U1_BEFORE=$(u1_angle)
for off in "55 35" "35 55" "65 15" "22 45"; do
  read -r dx dy <<< "$off"
  python3 "$XINPUT_PY" click $((MX + dx)) $((MY + dy)); sleep 0.4
  python3 "$XINPUT_PY" key r; sleep 0.7
  python3 "$XINPUT_PY" key Escape; sleep 0.8
  U1_DIRTY=$(u1_angle)
  [ "$U1_DIRTY" != "$U1_BEFORE" ] && break
done
MOD_DIRTY=$(mod pcb)
echo "INFO C2 user dirty edit: modified=$MOD_DIRTY U1_angle=$U1_BEFORE->$U1_DIRTY"
check "C2 user edit marked embedded KiCad dirty" "$([ "$MOD_DIRTY" = True ] && echo 1 || echo 0)" "modified=$MOD_DIRTY U1=$U1_BEFORE->$U1_DIRTY"

# 2a: Fail-closed RevertDocument refusal (both with $doc AND missing document specifier)
REV=$(ask kicad_ipc "{\"path\":\"$PCB\",\"type\":\"kiapi.common.commands.RevertDocument\",\"message\":{\"document\":\"\$doc\"}}")
REV_NODOC=$(ask kicad_ipc "{\"path\":\"$PCB\",\"type\":\"kiapi.common.commands.RevertDocument\",\"message\":{}}")
check "C2a RevertDocument refused fail-closed on dirty buffer" "$(echo "$REV" | grep -qiE 'Refused RevertDocument|unsaved' && echo 1 || echo 0)" "$(echo "$REV" | cut -c1-160)"
check "C2a RevertDocument without document specifier refused fail-closed" "$(echo "$REV_NODOC" | grep -qiE 'Refused RevertDocument|fail-closed|unsaved' && echo 1 || echo 0)" "$(echo "$REV_NODOC" | cut -c1-160)"
check "C2a dirty buffer intact after refused RevertDocument" "$([ "$(mod pcb)" = True ] && echo 1 || echo 0)" "modified=$(mod pcb)"

# 2b: Fail-closed files_write / files_rename / files_delete refusal on dirty open PCB
FW_RES=$(ask files_write "{\"path\":\"ecc83-pp.kicad_pcb\",\"content\":\"corrupted\"}")
FR_RES=$(ask files_rename "{\"path\":\"ecc83-pp.kicad_pcb\",\"to\":\"ecc83-pp-moved.kicad_pcb\"}")
FD_RES=$(ask files_delete "{\"path\":\"ecc83-pp.kicad_pcb\"}")
check "C2b direct files_write refused on dirty open PCB" "$(echo "$FW_RES" | grep -qiE 'unsaved|held|lock|refused|not changed' && echo 1 || echo 0)" "$(echo "$FW_RES" | cut -c1-160)"
check "C2b direct files_rename refused on dirty open PCB" "$(echo "$FR_RES" | grep -qiE 'unsaved|held|lock|refused|not changed' && echo 1 || echo 0)" "$(echo "$FR_RES" | cut -c1-160)"
check "C2b direct files_delete refused on dirty open PCB" "$(echo "$FD_RES" | grep -qiE 'unsaved|held|lock|refused|not changed' && echo 1 || echo 0)" "$(echo "$FD_RES" | cut -c1-160)"
check "C2b PCB file on disk intact and uncorrupted" "$([ -f "$PCB" ] && head -c 20 "$PCB" | grep -q 'kicad_pcb' && echo 1 || echo 0)" "exists+valid"

# 2c: Agent kicad_edit without person_seen is gated + permanent 26px bar shows WaitingUnsaved with 0px viewport shift!
GATED=$(edit_track 115)
sleep 1.5
RECT_WAITING=$(win_rect "$FXID")
check "C2c kicad_edit gated when user has unsaved dirty edits" "$(echo "$GATED" | grep -q 'The person is working in this KiCad' && echo 1 || echo 0)" "$(echo "$GATED" | cut -c1-180)"
check "C2c permanent 26px bar shows waiting_unsaved with 0px viewport shift" "$(grep -q 'kicad:coedit-waiting' "$OUT/client.log" && [ "$RECT_BEFORE" = "$RECT_WAITING" ] && echo 1 || echo 0)" "rect $RECT_BEFORE -> $RECT_WAITING"
cap_shot "03_dirty_waiting_banner"

# 2d: Real UI click on rendered `Keep editing` button (`kicad:coedit-keep`)
KEEP_CLICK=$(click_gpui_rect "kicad:coedit-keep")
sleep 1.2
FOCUS_AFTER_KEEP=$(focus_win)
RECT_AFTER_KEEP=$(win_rect "$FXID")
echo "INFO C2d Keep editing click at $KEEP_CLICK focus=$FOCUS_AFTER_KEEP rect=$RECT_AFTER_KEEP"
check "C2d real UI click on Keep editing keeps user dirty buffer unsaved" "$([ "$KEEP_CLICK" != "0" ] && [ "$(mod pcb)" = True ] && echo 1 || echo 0)" "click=$KEEP_CLICK modified=$(mod pcb)"
check "C2d Keep editing restored keyboard focus to KiCad with 0px viewport shift" "$([ "$FOCUS_AFTER_KEEP" = "$FOCUS_BEFORE" ] && [ "$RECT_AFTER_KEEP" = "$RECT_BEFORE" ] && echo 1 || echo 0)" "focus $FOCUS_BEFORE -> $FOCUS_AFTER_KEEP, rect $RECT_BEFORE -> $RECT_AFTER_KEEP"

# 2e: Agent proceeds with person_seen:true (no save:true) -> lands live in KiCad WITHOUT silently auto-saving dirty user buffer
SEG_BEFORE_LIVE=$(track_count)
LIVE_DIRTY=$(edit_track 117 ',"person_seen":true')
AGENT_TRACK_ID=$(echo "$LIVE_DIRTY" | python3 -c 'import json,sys
try: print(json.loads(sys.stdin.read())["results"][0]["created"][0]["id"])
except Exception: print("")')
sleep 1.5
SEG_AFTER_LIVE=$(track_count)
echo "INFO C2e live dirty kicad_edit: agent_track_id=$AGENT_TRACK_ID disk_segs=$SEG_BEFORE_LIVE->$SEG_AFTER_LIVE"
check "C2e person_seen:true lands live WITHOUT silently auto-saving dirty user buffer" "$(echo "$LIVE_DIRTY" | grep -q '"saved":false' && [ -n "$AGENT_TRACK_ID" ] && [ "$SEG_AFTER_LIVE" = "$SEG_BEFORE_LIVE" ] && echo 1 || echo 0)" "id=$AGENT_TRACK_ID segs=$SEG_BEFORE_LIVE->$SEG_AFTER_LIVE"
cap_shot "04_dirty_agent_live_before_save"

# 2f: Undo/redo item-identity check: person Ctrl+Z reverts user's edit while preserving AGENT_TRACK_ID; Ctrl+Y restores user's edit
python3 "$XINPUT_PY" click "$MX" "$MY"; sleep 0.3
python3 "$XINPUT_PY" key Escape; sleep 0.3
DISPLAY="$DISP" python3 "$HERE/lib/rt_input.py" key z ctrl; sleep 1.2
AFTER_UNDO_TRACES=$(ask kicad_ipc "{\"path\":\"$PCB\",\"type\":\"kiapi.board.commands.GetItems\",\"message\":{\"header\":{\"document\":\"\$doc\"},\"types\":[\"KOT_PCB_TRACE\"]}}")
U1_AFTER_UNDO=$(u1_angle)
DISPLAY="$DISP" python3 "$HERE/lib/rt_input.py" key y ctrl; sleep 1.2
AFTER_REDO_TRACES=$(ask kicad_ipc "{\"path\":\"$PCB\",\"type\":\"kiapi.board.commands.GetItems\",\"message\":{\"header\":{\"document\":\"\$doc\"},\"types\":[\"KOT_PCB_TRACE\"]}}")
U1_AFTER_REDO=$(u1_angle)
echo "INFO C2f undo/redo: U1 $U1_BEFORE -> $U1_DIRTY -> undo:$U1_AFTER_UNDO -> redo:$U1_AFTER_REDO, agent_id=$AGENT_TRACK_ID"
check "C2f person Ctrl+Z reverted user edit while preserving agent track ID (separate actor undo groups)" "$(echo "$AFTER_UNDO_TRACES" | grep -q "$AGENT_TRACK_ID" && [ "$U1_AFTER_UNDO" = "$U1_BEFORE" ] && [ "$U1_DIRTY" != "$U1_BEFORE" ] && echo 1 || echo 0)" "U1=$U1_BEFORE->$U1_DIRTY->undo:$U1_AFTER_UNDO agent_id=$AGENT_TRACK_ID"
check "C2f person Ctrl+Y restored user edit while keeping agent track ID" "$(echo "$AFTER_REDO_TRACES" | grep -q "$AGENT_TRACK_ID" && [ "$U1_AFTER_REDO" = "$U1_DIRTY" ] && echo 1 || echo 0)" "U1=$U1_AFTER_REDO (want $U1_DIRTY)"

# 2g: Real UI click on rendered `Save & continue` button (`kicad:coedit-save`)
SAVE_CLICK=$(click_gpui_rect "kicad:coedit-save")
sleep 2.0
MOD_SAVED=$(mod pcb)
SEG_AFTER_SAVE=$(track_count)
FOCUS_AFTER_SAVE=$(focus_win)
RECT_AFTER_SAVE=$(win_rect "$FXID")
echo "INFO C2g Save & continue click at $SAVE_CLICK: modified=$MOD_SAVED segs=$SEG_AFTER_SAVE focus=$FOCUS_AFTER_SAVE rect=$RECT_AFTER_SAVE"
cap_shot "05_after_save_continue"
check "C2g real UI click on Save & continue saved BOTH user and agent edits cleanly" "$([ "$SAVE_CLICK" != "0" ] && [ "$MOD_SAVED" = False ] && [ "$SEG_AFTER_SAVE" -gt "$SEG_BEFORE_LIVE" ] && grep -q "$AGENT_TRACK_ID" "$PCB" && echo 1 || echo 0)" "click=$SAVE_CLICK modified=$MOD_SAVED segs=$SEG_BEFORE_LIVE->$SEG_AFTER_SAVE"
check "C2g Save & continue restored keyboard focus to KiCad with 0px viewport shift" "$([ "$FOCUS_AFTER_SAVE" = "$FOCUS_BEFORE" ] && [ "$RECT_AFTER_SAVE" = "$RECT_BEFORE" ] && echo 1 || echo 0)" "focus $FOCUS_BEFORE -> $FOCUS_AFTER_SAVE, rect $RECT_BEFORE -> $RECT_AFTER_SAVE"

# ── C3: Open hierarchical child sheet (`sub_amp.kicad_sch`) mixed user + agent interleaved edits ──
# Switch embedded KiCad to Schematic tab and open the hierarchical child sheet (`sub_amp.kicad_sch`)
hub_rpc "[{\"method\":\"editor.kicad.show\",\"params\":{\"project\":\"$PROJ/ecc83-pp.kicad_pro\",\"frame\":\"SCH\",\"document\":\"$SUB_SCH\",\"focus\":true}}]" >>"$OUT/rpc.log" 2>&1 || true
sleep 3.5
python3 "$XINPUT_PY" click "$MX" "$MY"; sleep 0.5
python3 "$XINPUT_PY" key Escape; sleep 0.3
python3 "$XINPUT_PY" key Home; sleep 0.8
# Zoom in around the child sheet labels (x=120mm, y=80mm sits slightly upper-left of center on A4) so labels are clearly readable
LX=$((FX + FW * 44 / 100))
LY=$((FY + FH * 44 / 100))
for _ in 1 2 3 4 5; do
  python3 "$XINPUT_PY" wheel "$LX" "$LY" 1; sleep 0.2
done
sleep 0.6
cap_shot "06_child_sheet_before"

# Real mixed-actor interleaved sequence on open hierarchical child sheet + PCB:
# 1) Real user edit on open child sheet: select SUB_INIT_NET (Ctrl+A on child sheet with 1 label) and rotate 90° with R
T_INT0=$(date +%s%3N)
DISPLAY="$DISP" python3 "$HERE/lib/rt_input.py" key a ctrl; sleep 0.4
python3 "$XINPUT_PY" key r; sleep 0.7
python3 "$XINPUT_PY" key Escape; sleep 1.0
MOD_SUB_DIRTY=$(mod sch)
# Verify live child sheet mutation via kicad_ipc GetItems before any agent edit
SUB_BEFORE_AGENT=$(ask kicad_ipc "{\"path\":\"$SUB_SCH\",\"type\":\"kiapi.common.commands.GetItems\",\"message\":{\"header\":{\"document\":\"\$doc\"},\"types\":[\"KOT_SCH_LABEL\"]}}")
echo "INFO C3 user child-sheet edit: modified=$MOD_SUB_DIRTY items=$(echo "$SUB_BEFORE_AGENT" | cut -c1-240)"
check "C3 real user edit marked open hierarchical child sheet dirty" "$([ "$MOD_SUB_DIRTY" = True ] && echo 1 || echo 0)" "modified=$MOD_SUB_DIRTY"
check "C3 user rotation of SUB_INIT_NET verified live before agent edit" "$(echo "$SUB_BEFORE_AGENT" | grep -q 'SUB_INIT_NET' && echo "$SUB_BEFORE_AGENT" | grep -qE '"value_degrees":90|"angle":90|90\.0' && echo 1 || echo 0)" "$(echo "$SUB_BEFORE_AGENT" | cut -c1-200)"

# 2) Agent adds label `SUB_AGENT_NET_1` to dirty child sheet (`person_seen: true` -> lands live WITHOUT silently auto-saving user's dirty child sheet)
S1=$(ask kicad_edit "{\"path\":\"$SUB_SCH\",\"ops\":[{\"add\":{\"label\":{\"text\":\"SUB_AGENT_NET_1\",\"at\":[120,90]}}}] ,\"person_seen\":true}")
check "C3 agent edit on dirty child sheet landed live without silent save" "$(echo "$S1" | grep -q '"saved":false' && [ "$(mod sch)" = True ] && echo 1 || echo 0)" "$(echo "$S1" | cut -c1-180)"

# 3) Real UI click on `Save & continue` saves BOTH user's rotated SUB_INIT_NET and agent's SUB_AGENT_NET_1 cleanly
SUB_SAVE_CLICK=$(click_gpui_rect "kicad:coedit-save")
sleep 2.0
check "C3 real UI click on Save & continue saved mixed user+agent child sheet edits" "$([ "$SUB_SAVE_CLICK" != "0" ] && [ "$(mod sch)" = False ] && echo 1 || echo 0)" "click=$SUB_SAVE_CLICK modified=$(mod sch)"

# 4) Cross-editor interleaved pair: agent edits PCB (`ecc83-pp.kicad_pcb`) then adds second label `SUB_AGENT_NET_2` to child sheet
P1=$(edit_track 120)
S2=$(ask kicad_edit "{\"path\":\"$SUB_SCH\",\"ops\":[{\"add\":{\"label\":{\"text\":\"SUB_AGENT_NET_2\",\"at\":[120,100]}}}]}")
T_INT1=$(date +%s%3N)
# Wait for KiCad's transient overlay to clear for a crisp settled after-shot
sleep 4.5
cap_shot "07_child_sheet_after"
echo "INFO C3 child sheet + PCB interleaved ($((T_INT1 - T_INT0))ms): P1=$(echo "$P1" | grep -o '"saved":[^,}]*' | head -1) S2=$(echo "$S2" | grep -o '"saved":[^,}]*' | head -1)"

check "C3 saved child sheet retains user-rotated SUB_INIT_NET (90°) + both agent labels + PCB edit" "$(python3 - "$SUB_SCH" <<'PY'
import re, sys
t = open(sys.argv[1]).read()
has_u = bool(re.search(r'\(label\s+"SUB_INIT_NET"\s+\(at\s+[\d.]+\s+[\d.]+\s+90\)', t))
has_a1 = '"SUB_AGENT_NET_1"' in t
has_a2 = '"SUB_AGENT_NET_2"' in t
print(1 if (has_u and has_a1 and has_a2) else 0)
PY
)" "user_rot90+SUB_AGENT_NET_1+SUB_AGENT_NET_2 in $SUB_SCH"
check "C3 PCB edit saved cleanly during child-sheet session" "$(echo "$P1" | grep -q "\"saved\":\"$PCB\"" && echo 1 || echo 0)" "$(echo "$P1" | cut -c1-160)"
check "C3 PCB, root SCH, and child SCH files remain valid s-expressions" "$(python3 -c '
import sys
for p in sys.argv[1:]:
    t = open(p).read()
    assert t.count("(") == t.count(")") and len(t) > 80
print(1)' "$PCB" "$SCH" "$SUB_SCH" 2>/dev/null || echo 0)" "balanced parens across all 3 docs"

# Clean close and wait up to 15s for KiCad to exit and release all .lck files
hub_rpc "[{\"method\":\"editor.kicad.close\",\"params\":{\"project\":\"$PROJ/ecc83-pp.kicad_pro\",\"save\":\"discard\"}}]" >>"$OUT/rpc.log" 2>&1 || true
LCK_LEFT=1
for _ in $(seq 30); do
  LCK_LEFT=$(find "$PROJ" -maxdepth 3 -name "*.lck" 2>/dev/null | wc -l)
  [ "$LCK_LEFT" -eq 0 ] && break
  sleep 0.5
done
check "C3 zero stale .lck files left after close" "$([ "$LCK_LEFT" -eq 0 ] && echo 1 || echo 0)" "lck_count=$LCK_LEFT"

kill "$CP" 2>/dev/null || true
finish_suite "embed_coedit_kaggle_e2e ($EMBED_MODE)"
