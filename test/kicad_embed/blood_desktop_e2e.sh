#!/usr/bin/env bash
# Run the default Desktop build on an isolated display and test hub.
# Usage: BACKPLANE_KICAD_BLOOD=/path/to/runtime .../blood_desktop_e2e.sh BOARD.kicad_pcb
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/scripts/lib-bptmp.sh"
board=$(realpath "${1:?expected board path}")
stem=${board%.kicad_pcb}
test -f "$stem.kicad_pro" && test -f "$board" || exit 2
out=$(mktemp -d "$BP_TMP/bdesk.XXXXXXXX")
echo "Desktop artifacts $out"
mkdir -m700 "$out"/{run,home,hub,bin,project}
cp -- "$board" "$stem.kicad_pro" "$out/project/"
# Copy the full hierarchical schematic tree (root + all child sheets) so
# root-to-child navigation and Update PCB resolve real child sheets.
rsync -r --prune-empty-dirs --exclude='.*' --include='*/' --include='*.kicad_sch' \
    --exclude='*' "$(dirname "$board")/" "$out/project/"
source_sch="$stem.kicad_sch"
target_sch_rel="$(basename "$stem").kicad_sch"
if [[ -n ${BP_E2E_SCH_PIN:-} && $BP_E2E_SCH_PIN != 1 ]]; then
    # Probe a pin on a named child sheet while Desktop opens the ROOT schematic first.
    source_sch="$(dirname "$board")/$BP_E2E_SCH_PIN"
    target_sch_rel="$BP_E2E_SCH_PIN"
    test -f "$out/project/$target_sch_rel" || { echo "missing child sheet: $target_sch_rel" >&2; exit 2; }
fi
if [[ -n ${BP_E2E_REVIEW:-} ]]; then
    : "${BP_E2E_HOST_TEST:?review requires a Linux host test binary}"
fi
if [[ -n ${BP_E2E_HOST_TEST:-} || -n ${BP_E2E_SCH_PIN:-} ]]; then
    bun_bin=$(command -v bun || printf "%s" "$HOME/.bun/bin/bun")
    [[ -x $bun_bin ]] || { echo "Bun required for hub RPC tests" >&2; exit 1; }
fi
orig_home="$HOME"
export HOME="$out/home" XDG_RUNTIME_DIR="$out/run" BACKPLANE_AGENTS="$out/bin" BACKPLANE_NO_UPDATE=1
: "${BACKPLANE_KICAD_BLOOD:?expected Blood runtime}"
unset KICAD_BLOOD_LIB
unset DISPLAY WAYLAND_DISPLAY I3SOCK DBUS_SESSION_BUS_ADDRESS BACKPLANE_TEST_HUB_PID
unset BACKPLANE_KICAD_CLI KICAD_CLI BACKPLANE_KICAD_ENGINE
port=$(python3 - "$out" <<'PY'
import sys, json, socket, time
base=sys.argv[1]
now=int(time.time()*1000)
with open(base+'/hub/events.jsonl','w') as f:
    for event in [
        {'$':'ProjectCreated','id':'p1','title':'PCB','root':base+'/project','at':now},
        {'$':'ThreadCreated','id':'t1','project':'p1','title':'Embedded KiCad','env':'local',
         'branch':'','worktree':'','provider':'claude','model':'','at':now}]:
        print(json.dumps(event),file=f)
with socket.socket() as s:
    s.bind(('127.0.0.1',0))
    print(s.getsockname()[1])
PY
)
pids=()
cleanup() {
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
}
trap cleanup EXIT
url="http://127.0.0.1:$port"
"${HUB_BIN:-$root/native/host/target/debug/backplane-hub}" --home "$out/hub" --host 127.0.0.1 --port "$port" --no-tailscale --foreground >"$out/hub.log" 2>&1 &
pids+=("$!")
if ! command -v Xvfb >/dev/null 2>&1; then
    for xroot in "$orig_home/.local/xvfb-root" "$orig_home/.cache/xvfb-root"; do
        if [[ -x "$xroot/usr/bin/Xvfb" ]]; then
            export PATH="$xroot/usr/bin:$PATH"
            export LD_LIBRARY_PATH="$xroot/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
            break
        fi
    done
fi
Xvfb -displayfd 3 -screen 0 1700x1000x24 -nolisten tcp 3>"$out/display" >"$out/x.log" 2>&1 &
pids+=("$!")
for _ in {1..100}; do
    if [[ -s "$out/display" && -s "$out/hub/token" ]] && curl -s -o /dev/null "$url/hello"; then break; fi
    sleep .1
done
test -s "$out/display" && test -s "$out/hub/token" || exit 1
export DISPLAY=:$(cat "$out/display")
printf 'font pango:monospace 8\ndefault_border none\nhide_edge_borders both\nipc-socket %s/i3.sock\n' "$out" > "$out/i3.conf"
i3 -c "$out/i3.conf" >"$out/i3.log" 2>&1 &
pids+=("$!")
sleep 1
rail=Board
if [[ -n ${BP_E2E_SCH_PIN:-} ]]; then
    rail=Schematic
fi
cat >"$out/script.json" <<JSON
[{"select":0},{"wait":2000},{"click":"rail:$rail"},{"wait":2500},{"click":"ui:Edit"},{"wait":60000}]
JSON
BACKPLANE_GPUI_ASSETS="$root/assets" BACKPLANE_GPUI_RECTS=1 BACKPLANE_GPUI_HOLD=1 \
"${CLIENT_BIN:-$root/native/gpui/target/debug/backplane-gpui}" --url "$url" --token-file "$out/hub/token" --script "$out/script.json" --exit-after 70 >"$out/client.log" 2>&1 &
pids+=("$!")
for _ in {1..100}; do
    if compgen -G "$out/run/backplane-blood/*.sock" >/dev/null; then break; fi
    sleep .25
done
sleep 3
import -window root "$out/desktop.png"
python3 - "$out" <<'PY'
import glob, socket, json, sys
path,=glob.glob(sys.argv[1]+'/run/backplane-blood/*.sock')
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(6)
    s.connect(path)
    s.sendall(b'{"id":1,"cmd":"ping"}\n')
    reply=json.loads(s.makefile().readline())
    assert reply.get('result')=='pong', reply
    print(reply)
PY
if [[ $rail == Schematic ]]; then
    root_fixture="$out/project/$(basename "$stem").kicad_sch"
    target_fixture="$out/project/$target_sch_rel"
    # Human requests must originate from the hub registered by the running shell.
    python3 - "$out" "$root_fixture" "$target_fixture" "$bun_bin" "$root/test/kicad_embed/lib/hub_rpc.mjs" "$port" "${BP_E2E_SCH_PIN_NAME:-}" "${BP_E2E_SCH_FILE_PIN:-}" <<'PY'
import glob, json, math, re, socket, subprocess, sys
out, root_fixture, target_fixture, bun, helper, port, want_pin, file_pin = sys.argv[1:]
def rpc(method, params):
    steps = json.dumps([dict(method=method, params=params)])
    line = subprocess.check_output([bun, helper, port, out+'/hub/token', steps]).splitlines()[0]
    reply = json.loads(line)
    assert reply['ok'], reply['error']
    return reply['result']

items = rpc('kicad.blood.scene', dict(root=out+'/project', path=target_fixture))['items']
pins = {}
for item in items:
    if item['kind'] != 21 or not 0 <= item['parent'] < len(items):
        continue
    # Exclude hidden and zero-length pins with only a point to highlight.
    if item['x0'] == item['x1'] and item['y0'] == item['y1']:
        continue
    part = items[item['parent']]
    name = part['ref'] + '.' + item['name']
    if re.fullmatch(r'[A-Za-z]{1,6}[0-9]{1,6}[A-Z]?\.[A-Za-z0-9_-]{1,16}', name):
        pins.setdefault(name, []).append((part, item))
unique = [name for name in pins if len(pins[name]) == 1]
assert unique, 'No unique visible pins in ' + target_fixture
lookup_pin = file_pin or want_pin or min(unique, key=lambda n: not n.startswith('U'))
assert lookup_pin in pins and len(pins[lookup_pin]) == 1, f'Pin {lookup_pin} not uniquely found in {target_fixture}'
(part, item), = pins[lookup_pin]
pin = want_pin or lookup_pin
# Always pass the ROOT schematic to editor.kicad.select so Desktop must navigate
# from root -> child sheet when target_fixture != root_fixture.
result = rpc('editor.kicad.select', dict(project=root_fixture, pins=[pin], zoom=True, show='SCH', **{'from':'viewer'}))
assert result['via'] == 'blood' and result['found']['pins'] == [pin], result

path, = glob.glob(out+'/run/backplane-blood/*.sock')
with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(6)
    sock.connect(path)
    reader = sock.makefile()
    def read(cmd):
        sock.sendall((json.dumps(dict(id=1, cmd=cmd, document='sch'))+'\n').encode())
        reply = json.loads(reader.readline())
        assert reply['ok'], reply
        return reply['result']
    selected = read('selection.get')
    assert selected['uuids'] == [], selected
    child, = selected['children']
    assert child['parent'] == part['uuid'] and child['number'] == item['name'], selected
    camera = read('camera.get')
    center = [(item[a+'0'] + item[a+'1']) / 2e6 for a in 'xy']
    scale = min(40, 420 / max(.01, (item['x1'] - item['x0']) / 1e6),
                    315 / max(.01, (item['y1'] - item['y0']) / 1e6))
    assert math.dist(center, camera['center_mm']) < 1e-5, camera
    assert math.isclose(camera['px_per_mm'], max(.5, scale)), camera
    print('Selected SCH pin (root -> ' + target_fixture + ')', pin, camera)
PY
    sleep 1
    import -window root "$out/pin.png"
    cmp "$source_sch" "$target_fixture"
    exit 0
fi
# Optional Linux host test binary with the same actor used by the browser suite.
# The running GUI must learn the real hub PID from a picture, never a test env var.
if [[ -n ${BP_E2E_HOST_TEST:-} ]]; then
    fixture="$out/project/${board##*/}"
    BACKPLANE_BLOOD_FIXTURE="$fixture" "$BP_E2E_HOST_TEST" --ignored --nocapture blood::browser_takeover_agent >"$out/agent.log" 2>&1 &
    agent=$!
    pids+=("$agent")
    for _ in {1..100}; do
        if grep -q 'Agent lease ready ' "$out/agent.log"; then break; fi
        sleep .1
    done
    token=$(sed -n 's/^Agent lease ready //p' "$out/agent.log")
    test -n "$token"
    steps=$(python3 - "$fixture" "$token" <<'PY'
import json, os, sys
path, token = sys.argv[1:]
print(json.dumps([{"method":"kicad.blood.takeover","params":{
    "root":os.path.dirname(path), "path":path, "actor":"agent:browser-fixture",
    "human":True, "token":token}}]))
PY
)
    "$bun_bin" "$root/test/kicad_embed/lib/hub_rpc.mjs" "$port" "$out/hub/token" "$steps" >"$out/reply.log"
    grep '"m":"kicad.blood.takeover","ok":true' "$out/reply.log"
    wait "$agent"
    unset 'pids[-1]'
    grep '1 passed' "$out/agent.log"
fi
if [[ -n ${BP_E2E_REVIEW:-} ]]; then
    # The normal review.get refreshes the pane. Query frame statistics alone
    # while waiting for the compositor so the test cannot trigger its own frames.
    review_frame() {
        python3 - "$out" "$1" <<'END'
import glob, json, socket, sys, time
path, = glob.glob(sys.argv[1]+'/run/backplane-blood/*.sock')
deadline = time.monotonic() + 15
while True:
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(5)
        s.connect(path)
        s.sendall(b'{"id":1,"cmd":"review.get","document":"pcb","params":{"frame_stats_only":true}}\n')
        reply = json.loads(s.makefile().readline())
        assert reply.get("ok"), reply
        frame = reply["result"]
    if frame["complete"] and frame["presented"] > int(sys.argv[2]):
        print(frame["presented"])
        break
    if time.monotonic() > deadline:
        raise TimeoutError(frame)
    time.sleep(.025)
END
    }
    check_review() {
        python3 - "$out" "$1" <<'END'
import glob, json, socket, sys
path, = glob.glob(sys.argv[1]+'/run/backplane-blood/*.sock')
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(8)
    s.connect(path)
    s.sendall(b'{"id":1,"cmd":"review.get","document":"pcb","params":{}}\n')
    reply = json.loads(s.makefile().readline())
    assert reply.get("ok"), reply
    state = reply["result"]
    if sys.argv[2] == "active":
        assert state["active"] and state["nets"] and state["refs"], state
        assert {c["label"] for c in state["callouts"]} == {"Check escape", "Trace path"}, state
    else:
        assert state["active"] is False and state["spec"] is None, state
END
    }
    before=$(review_frame 0)
    BACKPLANE_TEST_REVIEW=1 BACKPLANE_BLOOD_FIXTURE="$fixture" "$BP_E2E_HOST_TEST" \
        --ignored --nocapture xprobe::tests::live_blood_desktop_probe >"$out/review.log" 2>&1 || {
        tail -20 "$out/review.log"
        exit 1
    }
    grep 'Review focus applied' "$out/review.log"
    check_review active
    focused=$(review_frame "$before")
    import -window root "$out/review.png"
    clear=$(python3 - "$fixture" <<'END'
import json, os, sys
path=sys.argv[1]
print(json.dumps([{"method":"kicad.blood.review_focus","params":{
    "root":os.path.dirname(path),"path":path,"clear":True}}]))
END
)
    "$bun_bin" "$root/test/kicad_embed/lib/hub_rpc.mjs" "$port" "$out/hub/token" "$clear" >"$out/clear.log"
    python3 - "$out/clear.log" <<'END'
import json, sys
reply=json.loads(open(sys.argv[1]).readline())
assert reply["ok"] and reply["result"]["active"] is False and reply["result"]["blood_revision"] > 1, reply
END
    check_review cleared
    review_frame "$focused" >"$out/cleared.frame"
    import -window root "$out/cleared.png"
    cmp "$board" "$fixture"
fi
if grep -E 'editor\.kicad\.(attach|warm)' "$out/client.log"; then
    echo "Unexpected legacy KiCad window request" >&2
    exit 1
fi
# Opt-in visual check on the 1700x1000 Xvfb display. Ask for the update
# preview only. Press the physical key since xdotool can add Alt to F8.
if [[ -n ${BP_E2E_UPDATE_PREVIEW:-} ]]; then
    python3 - <<'END'
import ctypes as c, time
x = c.CDLL("libX11.so.6")
test = c.CDLL("libXtst.so.6")
x.XOpenDisplay.restype = c.c_void_p
display = c.c_void_p(x.XOpenDisplay(None))
assert display
test.XTestFakeMotionEvent(display, -1, 1080, 530, 0)
for down in [1, 0]:
    test.XTestFakeButtonEvent(display, 1, down, 0)
x.XSync(display, 0)
time.sleep(.5)
code = x.XKeysymToKeycode(display, 0xffc5)  # XK_F8
assert code
for down in [1, 0]:
    test.XTestFakeKeyEvent(display, code, down, 0)
x.XSync(display, 0)
END
    sleep 4
    import -window root "$out/update.png"
    cmp "$board" "$out/project/$(basename "$board")"
fi
