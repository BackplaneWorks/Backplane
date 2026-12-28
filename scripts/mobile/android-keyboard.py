#!/usr/bin/env python3
"""The end of a conversation with the keyboard up on an Android emulator: the newest message rests right over the composer, whatever comes in or goes
away. The same checks as the iOS app's KeyboardGapUITests. Needs scripts/mobile/history-rig.sh, the debug app installed and paired, and nobody else on it.
usage: android-keyboard.py CTL SHOTS [ADB...]      CTL the relay's control URL"""
import atexit, json, re, subprocess, sys, time, urllib.parse, urllib.request
import xml.etree.ElementTree as ET

ctl_url, shots, adb = sys.argv[1], sys.argv[2], sys.argv[3:] or ["adb"]
PKG = "dev.backplane.mobile.gpui"
LINE = "Routed the next net and checked its clearance to the pour."
bad, room = 0, None


def sh(*a): return subprocess.run([*adb, "shell", *a], capture_output=True).stdout.decode(errors="replace")
def play(t, steps):
    f = [[ms, {"t": "d", **o, **({} if o["k"] == "thread" else {"thread": t})}] for ms, o in steps]
    urllib.request.urlopen(ctl_url + "play?" + urllib.parse.quote(json.dumps(f), safe=""), timeout=15).read()
    time.sleep(sum(ms for ms, _ in steps) / 1000)


def entry(i, text, kind="assistant", **more): return {"k": "entry", "entry": {"id": i, "kind": kind, "text": text, "at": 1790000000000, **more}}
def gone(i): return {"k": "entry.removed", "id": i}
def state(t, s): return {"k": "thread", "thread": {"id": t, "project": "p1", "title": "Keyboard", "state": s, "provider": "claude", "chip": "claude / opus / high", "status": s if s == "working" else "finished"}}
def tall(n): return "\n\n".join([LINE] * n)
def turn(t, n, lines, after=0):
    return [(after, state(t, "working")), *[(40, entry(f"tool-{n}-{i}", "kicad-cli pcb drc", "tool", tool={"name": "Bash"})) for i in range(3)],
            (40, entry(f"final-{n}", tall(lines) + f" Ending {n}.")), (40, state(t, "idle"))]


def gap(last):
    """From the line under the newest message (its time and Reply) to the bottom of the list; None when the message that holds `last` is not on screen."""
    for _ in range(5):
        sh("uiautomator", "dump", "/sdcard/ui.xml"); x = sh("cat", "/sdcard/ui.xml")
        try: nodes = list(ET.fromstring(x[x.index("<?xml"):]).iter("node")); break
        except Exception: time.sleep(0.5)
    else: return None
    b = lambda n: list(map(int, re.findall(r"-?\d+", n.get("bounds"))))
    ends = [b(n)[3] for n in nodes if n.get("text") == "Reply"] if any(last in (n.get("text") or "") for n in nodes) else []
    lists = [b(n)[3] for n in nodes if n.get("scrollable") == "true" and b(n)[3] - b(n)[1] > 250]
    return lists[0] - max(ends) if ends and lists else None


def rests(last, what):
    global bad, room
    g = gap(last)
    if room is None: room = g
    ok = g is not None and room is not None and abs(g - room) <= 2
    open(f"{shots}/android-{what}.png", "wb").write(subprocess.run([*adb, "exec-out", "screencap", "-p"], capture_output=True).stdout)
    print(("ok   " if ok else "FAIL ") + f"{what}: {g} px under the newest message (at rest {room})", flush=True); bad += not ok


def ime(): return "mInputShown=true" in sh("dumpsys", "input_method")
def tap_box():
    x = sh("cat", "/sdcard/ui.xml"); m = re.search(r'class="android.widget.EditText"[^>]*bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', x)
    l, t, r, b = map(int, m.groups()); sh("input", "tap", str((l + r) // 2), str((t + b) // 2))


def start(t):
    sh("am", "force-stop", PKG); sh("am", "start", "-n", f"{PKG}/dev.backplane.mobile.DataActivity", "--es", "thread", t); time.sleep(6)


serial = subprocess.run([*adb, "get-serialno"], capture_output=True, text=True).stdout.strip()
if not serial.startswith("emulator-"): sys.exit(f"not an emulator: {serial or 'no device'}; nothing was changed")
# a fresh image's Bluetooth crashes over the app now and then
had = {k: sh("settings", "get", "global", k).strip() for k in ("bluetooth_on", "hide_error_dialogs")}
@atexit.register
def put_back():
    if had["bluetooth_on"] == "1": sh("cmd", "bluetooth_manager", "enable")
    sh("settings", *(("delete", "global", "hide_error_dialogs") if had["hide_error_dialogs"] in ("", "null") else ("put", "global", "hide_error_dialogs", had["hide_error_dialogs"])))
sh("cmd", "bluetooth_manager", "disable"); sh("settings", "put", "global", "hide_error_dialogs", "1")
t = "keys1"; start(t); rests("Step 60 ", "open")
tap_box(); time.sleep(2); up = ime(); print(("ok   " if up else "FAIL ") + "the keyboard is up"); bad += not up; rests("Step 60 ", "keyboard")
for n, l in (("short", 1), ("long", 12)): play(t, turn(t, n, l)); time.sleep(1.5); rests(f"Ending {n}.", n)
play(t, [(0, entry("tall", tall(8))), (400, gone("tall")), (0, entry("after", "Ending gone."))]); time.sleep(1.5); rests("Ending gone.", "gone")
play(t, [(0, entry("swap", tall(8))), (400, entry("swap", "Ending swap."))]); time.sleep(1.5); rests("Ending swap.", "swap")
sh("input", "keyevent", "KEYCODE_BACK"); time.sleep(1.5); rests("Ending swap.", "keyboard-away")
t = "keys2"; start(t); gap("Step 60 ")
for i, ms in enumerate((0, 200, 500)):   # the turn ends as the keyboard comes up
    down = not ime(); tap_box(); play(t, turn(t, f"rise{i}", 6, ms)); time.sleep(1.5); rests(f"Ending rise{i}.", f"rise{i}")
    if not (down and ime()): bad += 1; print("FAIL the keyboard did not come up")
    sh("input", "keyevent", "KEYCODE_BACK")
    time.sleep(1); gap("x")
print("android keyboard:", "FAILED" if bad else "ok"); sys.exit(1 if bad else 0)
