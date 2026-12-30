#!/usr/bin/env python3
"""The checks of embed_two_windows_e2e.sh: two_windows.py ENGINE OUT windows TAG | click KIND | edit. The last line is "OK ..." or "NO ..."."""
import glob
import json
import os
import re
import socket
import subprocess
import sys
import time
from pathlib import Path

LIB = Path(__file__).resolve().parent
engine, out, what, *rest = sys.argv[1:]
OUT, PROJ = Path(out), Path(out) / "proj"
PRO, NAMES = PROJ / "ecc83-pp.kicad_pro", {"SCH": "sch", "PCB": "pcb"}


def end(good, words):
    print(("OK " if good else "NO ") + words)
    sys.exit(0)


def run(*args):
    return subprocess.run([str(a) for a in args], capture_output=True, encoding="utf-8", timeout=30).stdout


def report(tag=None):
    found = {}
    for line in (OUT / "client.log").read_text(errors="replace").splitlines():
        if "GPUI_METRIC " in line and '"kicad"' in line:
            try:
                o = json.loads(line.split("GPUI_METRIC ", 1)[1])
            except ValueError:
                continue
            if o.get("event") == "kicad" and "want" in o and tag in (None, o.get("tag")):
                found = o
    return found


def tops():
    """Backplane's own windows on screen."""
    ws = json.loads(run(sys.executable, LIB / "x11_embed_driver.py", "list-windows"))
    main = next((w for w in ws if w["xid_int"] == report().get("window")), {})
    mine = [w for w in ws if main and w.get("pid") == main["pid"] and w.get("shown") and w["w"] > 300 and w["h"] > 200]
    return {w["xid_int"]: w for w in mine}


def hub(method, **params):
    text = run("bun", LIB / "hub_rpc.mjs", os.environ["HPORT"], OUT / "home/token", json.dumps([{"method": method, "params": params, "timeout_ms": 30000}]))
    got = json.loads(next(l for l in text.splitlines() if l.startswith("{")))
    return got


def blood(document, cmd):
    path, = glob.glob(str(OUT / "run/backplane-blood/*.sock"))
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(20)
        s.connect(path)
        s.sendall((json.dumps({"id": 1, "cmd": cmd, "document": document}) + "\n").encode())
        return json.loads(s.makefile().readline())


def refs_by_uuid(kind):
    """Every uuid inside a part's block of the file, to its reference."""
    text = (PROJ / f"ecc83-pp.kicad_{NAMES[kind]}").read_text()
    found, word = {}, "footprint" if kind == "PCB" else "symbol"
    for block in re.split(r"\n(?:\t|  )(?=\()", text):
        ref = re.search(r'\(property "Reference" "([^"]+)"', block)
        if block.startswith(f"({word}") and ref:
            found.update({u: ref[1] for u in re.findall(r'\(uuid "?([0-9a-f-]{36})', block)})
    return found


def selected(kind):
    if engine == "blood":
        got = blood(NAMES[kind], "selection.get").get("result") or {}
        names = refs_by_uuid(kind)
        return {names.get(u, u) for u in got.get("uuids", []) + [c.get("parent") for c in got.get("children", [])]}
    got = json.loads(run(sys.executable, LIB / "gui_ipc_probe.py", "selection", report()["sock"], NAMES[kind]) or "{}")
    # the part itself: KiCad takes a click on its name or value for that text, which it shows in no other editor
    return set(got.get("refs", [])) if any(re.search(r"\.(FootprintInstance|SchematicSymbol\w*)$", t) for t in got.get("types", [])) else set()


def pane_of(kind):
    r = report()
    return next((p for p in r.get("parts", []) if p.get("part") == kind), r)


def canvas(part):
    """Where the editor is in its window, as last drawn: the project's pane has the app beside it, a window of its own only the strip above."""
    last = None
    for line in (OUT / "client.log").read_text(errors="replace").splitlines():
        if '"rects"' in line and '"kicad:pane"' in line:
            for r in json.loads(line.split("GPUI_METRIC ", 1)[1])["rects"]:
                if r["id"] == "kicad:pane" and (r["x"] < 1) == part:
                    last = r
    return last


if what == "windows":
    tag, = rest
    out_now, home = {"sch_out": (["SCH"], "PCB"), "after_edit": (["SCH"], "PCB"), "both_out": (["PCB", "SCH"], None), "sch_back": (["PCB"], "SCH"), "pcb_back": ([], "PCB"), "key_out": (["PCB"], "SCH")}[tag]
    r = report(tag)
    parts = {p["part"]: p for p in r.get("parts", [])}
    if sorted(parts) != out_now:
        end(False, f"editors out: {sorted(parts)}, not {out_now}")
    if home and r.get("want") != home:
        end(False, f"the project's pane is on {r.get('want')}, not {home}")
    seen = {}
    for kind, p in [*parts.items(), *([(home, r)] if home else [])]:
        if engine == "fork":
            f = next((f for f in p["frames"] if f["xid"] == p.get("shown")), {})
            if not (f.get("shown") and f.get("painted") and f.get("in_tree") and f.get("kind") == kind):
                end(False, f"{kind} is not on screen in its window: {f}")
        seen[kind] = p.get("window")
    if engine == "fork" and len(set(seen.values())) != len(seen):
        end(False, f"two editors in one window: {seen}")
    n = len(tops())
    end(n == len(out_now) + 1, f"{n} windows; out {out_now or 'none'}, in the project's pane {home or 'neither'}")

if what == "click":
    kind, = rest
    other = {"SCH": "PCB", "PCB": "SCH"}[kind]
    # both editors go to R1; then nothing of it is selected in either, so what is found after the click comes from the click
    hub("editor.kicad.select", project=str(PRO), references=["R1"], zoom=True)
    time.sleep(1)
    if engine == "blood":
        hub("editor.kicad.select", project=str(PRO), references=["C1"], zoom=False)
    else:
        for name in NAMES.values():
            run(sys.executable, LIB / "gui_ipc_probe.py", "select-items", report()["sock"], name, "", 0)
    time.sleep(0.6)
    if "R1" in selected(kind) | selected(other):
        end(False, f"R1 is still selected before the click: {selected(kind)} {selected(other)}")
    pane, wins = pane_of(kind), tops()
    w, there = wins.get(pane.get("window")), wins.get(pane_of(other).get("window"))
    if not w or not there:
        end(False, f"a window is missing: {list(wins)}")
    box = pane.get("container") or {}
    if box.get("w"):
        x, y, bw, bh = box["root_x"], box["root_y"], box["w"], box["h"]
    else:
        r = canvas("part" in pane) or {"x": 0, "y": 0, "w": w["w"], "h": w["h"]}
        x, y, bw, bh = (int(n) for n in (w["root_x"] + r["x"], w["root_y"] + r["y"], r["w"], r["h"]))
    xinput = LIB.parents[1] / "cef/xinput.py"
    shots = [OUT / "shots" / f"probe_{kind}_{n}.png" for n in (0, 1)]
    run("import", "-window", "root", shots[0])
    # R1 is in the middle of the drawing, which is not quite the middle of the editor
    chosen = None
    for dx, dy in sorted(((a, b) for a in range(-3, 4) for b in range(-2, 3)), key=lambda p: abs(p[0]) + abs(p[1])):
        run(sys.executable, xinput, "click", x + bw // 2 + dx * 40, y + bh // 2 + dy * 40)
        time.sleep(0.6)
        if "R1" in selected(kind):
            chosen = "R1"
            break
    if not chosen:
        end(False, f"no click chose R1 in {kind}: {selected(kind)}")
    if engine == "blood":
        # the built-in editor lights the part in the other window and leaves what is selected there: seen in its picture
        time.sleep(1.2)
        run("import", "-window", "root", shots[1])
        seen = json.loads(run(sys.executable, LIB / "x11_embed_driver.py", "img-diff", *shots, there["root_x"], there["root_y"], there["w"], there["h"]) or "{}")
        end(seen.get("changed_ratio", 0) > 0.0002, f"a click on {chosen} in {kind} lights it in {other}: {seen.get('changed_ratio')}")
    for _ in range(20):
        if chosen in selected(other):
            end(True, f"a click on {chosen} in {kind} selected it in {other}")
        time.sleep(0.15)
    end(False, f"{chosen} is selected in {kind}, and {other} has {selected(other)}")

if what == "edit":
    pcb = PROJ / "ecc83-pp.kicad_pcb"
    if engine == "blood":
        def count():
            return len((hub("kicad.blood.scene", root=str(PROJ), path=str(pcb)).get("result") or {}).get("items", []))
        n = count()
        did = hub("kicad.blood.edit", root=str(PROJ), path=str(pcb), ops=[{"add": {"track": {"from": [130, 100], "to": [140, 100], "width": 0.5, "layer": "F.Cu"}}}], message="Track")
        more = count()
        back = hub("kicad.blood.edit", root=str(PROJ), path=str(pcb), ops=[{"undo": True}])
        end(did.get("ok") and more > n and back.get("ok") and count() == n, f"a track added and undone with both windows open ({n}, {more}, {count()}) {str(did.get('error') or back.get('error') or '')[:200]}")
    sock = report()["sock"]
    probe = lambda *a: json.loads(run(sys.executable, LIB / "gui_ipc_probe.py", *a) or "{}")
    did = probe("agent-add-track", sock, 130, 100, 140, 100, 0.5)
    back = probe("undo-agent-latest", sock)
    end(did.get("ok") and back.get("ok"), f"a track added and undone with both windows open {str(did)[:120]} {str(back)[:120]}")
