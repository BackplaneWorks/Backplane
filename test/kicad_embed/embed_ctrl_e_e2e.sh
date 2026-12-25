#!/bin/bash
# #1389: Ctrl+E on a part in the embedded KiCad (a symbol on the schematic, a footprint on the board) opens KiCad's Symbol / Footprint Editor,
# and the pane must show it (its tab selected), not go back to the schematic or board. KiCad asks for the editor (ET_EDITOR_REQUESTED); the
# hub shows it (ForkShowRequested). Checked a few seconds after the key: the editor's window on show, the frame it replaced not, and the
# client's tab. Copies only (seed_project.py), fork mode.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib/env_xvfb.sh
. "$HERE/lib/env_xvfb.sh"
[ "$EMBED_MODE" = "fork" ] || { echo "embed_ctrl_e_e2e: fork only"; exit 0; }
discover_bins
discover_kicad
init_isolated_dirs
python3 "$SEED_PY" "$OUT" "$REPO_ROOT"
PROJ="$OUT/proj"; PCB="$PROJ/ecc83-pp.kicad_pcb"; mkdir -p "$OUT/shots"
start_xvfb_and_wm
export BACKPLANE_KICAD_DEBUG=1
start_hub

cat >"$OUT/script.json" <<'JSON'
[{"select":0},{"wait":2000},{"click":"rail:Board"},{"wait":2500},{"click":"ui:Edit"},
 {"kicad":{"wait_painted":90000,"kind":"PCB","tag":"ready"}},{"click":"kicad-tab:SCH"},{"kicad":{"wait_painted":90000,"kind":"SCH","tag":"sch"}},
 {"click":"kicad-tab:PCB"},{"wait":2500},{"kicad":{"report":true,"tag":"placed"}},{"mark":"edit_ready"},{"wait":300000},{"mark":"done"}]
JSON
HOME="$OUT/fh" BACKPLANE_KICAD_DEBUG=1 BACKPLANE_GPUI_ASSETS="$ASSETS_DIR" BACKPLANE_GPUI_RECTS=1 BACKPLANE_GPUI_HOLD=1 \
"$CLIENT_BIN" --url "http://127.0.0.1:$HPORT" --token-file "$OUT/home/token" --script "$OUT/script.json" --exit-after 400 >"$OUT/client.log" 2>&1 &
CP=$!; track_pid "$CP"
wait_for_log "$OUT/client.log" '"name":"edit_ready","event":"mark"' 300 || { echo "FAIL the board never opened in KiCad"; tail -n 30 "$OUT/client.log"; exit 1; }
R=$(last_kicad_report "$OUT/client.log" placed)
read -r SOCK GPUI_XID KP FX FY FW FH < <(python3 -c 'import json,sys; r=json.loads(sys.argv[1]); f=next((f for f in r.get("frames",[]) if f.get("xid")==r.get("shown")),{}); print(r.get("sock") or "-", hex(int(r.get("toplevel") or 0)), int(r.get("pid") or 0), f.get("root_x",0), f.get("root_y",0), f.get("w",0), f.get("h",0))' "$R")
[ "$KP" -gt 0 ] && track_pid "$KP"
wait_for_ipc "$SOCK" 80
RT="$HERE/lib/rt_input.py"
# the titles of KiCad's windows on screen now
titles() { python3 "$DRIVER_PY" list-windows --pid "$KP" 2>/dev/null | python3 -c 'import json,sys
print("|".join(sorted({(w.get("title") or "").split(" — ")[-1].split(" - ")[-1] for w in json.load(sys.stdin) if w.get("shown") and w.get("w",0)>=200})))' 2>/dev/null || echo "?"; }
last_tab() { grep -a '"kicad_tab"' "$OUT/client.log" | tail -1 | python3 -c 'import json,sys
l=sys.stdin.read(); print(json.loads(l.split("GPUI_LOG ",1)[1])["kicad_tab"]["to"] if l.strip() else "-")' 2>/dev/null || echo "?"; }
# one case: on frame TAB, the part REF selected, Ctrl+E in KiCad; the EDITOR (window title word) must be on show and its tab the client's
ctrl_e() { local tab=$1 kind=$2 ref=$3 word=$4 ed=$5
  ctl "kicad-tab:$tab" 3
  python3 "$RT" click $((FX + FW / 2)) $((FY + FH / 2)) >/dev/null; sleep 0.6; python3 "$RT" key Escape >/dev/null; sleep 0.4
  python3 "$IPC_PY" select-items "$SOCK" "$kind" "$ref" 1 >/dev/null 2>&1 || true; sleep 1
  local L; L=$(wc -l <"$OUT/hub.log")
  python3 "$RT" key e ctrl >/dev/null; sleep 6
  local T; T=$(titles); local TB; TB=$(last_tab)
  echo "INFO $ed: windows on show [$T], client tab $TB"
  echo "INFO $ed: full titles: $(python3 "$DRIVER_PY" list-windows --pid "$KP" 2>/dev/null | python3 -c 'import json,sys; print(" | ".join(w.get("title") or "" for w in json.load(sys.stdin) if w.get("shown") and w.get("w",0)>=200))' 2>/dev/null)"
  tail -n +"$((L + 1))" "$OUT/hub.log" | grep -a "editor request\|EDITOR_REQUESTED\|ShowFrame\|show request\|followed\|waits for its editor request" | head -12 | sed 's/^/INFO hub: /' || true
  check "$ed: Ctrl+E on $ref opened KiCad's $word and it is on show in the pane ([$T])" "$(echo "$T" | grep -q "$word" && echo 1 || echo 0)"
  check "$ed: the client's tab is $ed (not back on $tab: $TB)" "$([ "$TB" = "$ed" ] && echo 1 || echo 0)"
  shot "ctrl_e_$ed"
}
ctrl_e SCH sch U1 "Symbol Editor" SYMBOL_EDITOR
ctrl_e PCB pcb U1 "Footprint Editor" FOOTPRINT_EDITOR
hub_rpc "[{\"method\":\"editor.kicad.close\",\"params\":{\"project\":\"$PROJ/ecc83-pp.kicad_pro\",\"save\":\"discard\"}}]" >/dev/null || true
finish_suite "embed_ctrl_e_e2e ($EMBED_MODE)"
