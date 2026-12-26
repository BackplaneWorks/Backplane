#!/usr/bin/env python3
"""Closing the Desktop over unsaved work in the built-in KiCad editor, as a person does, on copies of a project (Linux, Xvfb and i3).

  BACKPLANE_KICAD_BLOOD=<runtime> [HUB_BIN=..] [CLIENT_BIN=..] blood_close_e2e.py BOARD.kicad_pro FOOTPRINT SHEETS.kicad_pro SHEET.kicad_sch [CASE ...]

FOOTPRINT is a part of the first project's board, which the person turns. SHEET is a sub-sheet of the second project that nobody opens: an
agent writes a text on it and does not save. Then the window is closed (or the Desktop is sent SIGTERM), and the question is answered.
With KiCad's demos: ecc83/ecc83-pp.kicad_pro R1 video/video.kicad_pro graphic.kicad_sch"""
import ctypes, os, re, subprocess, sys, tempfile, threading, time
from pathlib import Path

from PIL import Image

from blood_desktop_input_e2e import Session, copy_project
from blood_edit_e2e import Hub, check, failed, remove_scratch
from blood_refill_e2e import blocks

# x: the window is closed; term: SIGTERM; away: another page is shown first; ro, rw: the folder takes no save, and takes it again
CASES = {
    "save": ("person", "x asked kept cancel runs kept x asked save ended saved"),
    "discard": ("person", "x asked discard ended kept"),
    "read-only": ("person", "ro x asked save asked kept rw save ended saved"),
    "away": ("person", "away x asked save ended saved"),
    "term": ("person", "term asked cancel runs term asked term ended kept"),
    "agent": ("agent", "x asked kept save ended saved"),
    "agent-away": ("agent", "away x asked save ended saved"),
    "agent-discard": ("agent", "away x asked discard ended kept"),
    "nothing": ("none", "x ended kept"),
}
BUTTONS = ("cancel", "discard", "save")  # from the bottom of the question


class Mouse:
    def __init__(self, env):
        self.x, self.t = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype, self.x.XStringToKeysym.restype = ctypes.c_void_p, ctypes.c_ulong
        self.d = ctypes.c_void_p(self.x.XOpenDisplay(env["DISPLAY"].encode()))

    def click(self, x, y):
        self.t.XTestFakeMotionEvent(self.d, -1, int(x), int(y), 0)
        self.x.XFlush(self.d)
        time.sleep(0.2)
        for down in (1, 0):
            self.t.XTestFakeButtonEvent(self.d, 1, down, 0)
            self.x.XFlush(self.d)
            time.sleep(0.05)

    def key(self, name):
        code = self.x.XKeysymToKeycode(self.d, ctypes.c_ulong(self.x.XStringToKeysym(name.encode())))
        for down in (1, 0):
            self.t.XTestFakeKeyEvent(self.d, code, down, 0)
            self.x.XFlush(self.d)
            time.sleep(0.05)


def until(what, wait):
    end = time.monotonic() + wait
    while not (got := what()) and time.monotonic() < end:
        time.sleep(0.1)
    return got


def question(desk, wait=6):
    """The bottom and the middle of the white box of gpui's own prompt, when it is up."""
    end = time.monotonic() + wait
    while True:
        desk.picture("question.png")
        im = Image.open(desk.out / "question.png").convert("L").point(lambda v: 255 if v > 250 else 0)
        mid = im.size[0] // 2
        rows = [y for y in range(0, im.size[1], 2) if sum(map(bool, im.crop((mid - 140, y, mid + 140, y + 1)).tobytes())) > 200]
        if len(rows) > 20:
            return rows[-1] + 1, mid
        if time.monotonic() > end:
            return None
        time.sleep(0.3)


def run(name, project, thing):
    who, steps = CASES[name][0], CASES[name][1].split()
    os.environ["BACKPLANE_GPUI_PLACE"] = "1"  # a scripted run does not watch for SIGTERM without it
    out = Path(tempfile.mkdtemp(prefix=f"close-{name}-", dir=os.environ.get("BP_TMP")))
    copy_project(project, out / project.stem)
    board = out / project.stem / f"{project.stem}.kicad_pcb"
    folder, sch = board.parent, who == "agent"
    hub, desk = Hub(out, [folder]), None
    try:
        away = [*({"shot": f"here-{n}"} for n in range(12)), {"click": "rail:Files"}, {"wait": 1500}, {"shot": "away"}] if "away" in steps else []
        desk = Session(hub, out, board.with_suffix(".kicad_sch") if sch else board, "sch" if sch else "pcb", [{"wait": 1000}, *away])
        app, mouse, leave = desk.pids[-1], Mouse(desk.env), threading.Event()

        def stay():
            # The client waits 15 s at a gate, then quits: it is let on every 10 s, and through the rest once the page may change.
            for n in range(12):
                leave.wait(10)
                desk.go(f"here-{n}")

        if away:
            threading.Thread(target=stay, daemon=True).start()
        files = lambda: {f.name: f.read_bytes() for f in folder.iterdir() if f.suffix in (".kicad_pcb", ".kicad_sch")}
        answers = lambda: (out / "client.log").read_text(errors="replace").count('GPUI_LOG {"close_asked"')
        time.sleep(3)
        was, mine, began = files(), [], 0
        wrote = lambda: sorted(k for k, v in files().items() if was[k] != v)
        if who == "agent":
            text = {"text": {"text": "UNOPENED", "at": [50.8, 50.8]}}
            said, mine = hub.edit(0, folder / thing, {"add": [text]}, save=False, person_seen=True), [thing]
            check(f"{name}: the agent's edit is taken", "results" in said, said)
            if "results" not in said:
                return out
        elif who == "person":
            block = next(b for b in blocks(board.read_text(), "footprint") if f'"Reference" "{thing}"' in b)
            mouse.click(1150, 640)
            desk.must("selection.set", ids=[re.search(r'\n\t\t\(uuid "([^"]+)"', block)[1]])
            time.sleep(0.5)
            mouse.key("r")
            time.sleep(1.5)
            mine = [board.name]
        check(f"{name}: nothing is on disk yet", not wrote(), wrote())
        for step in steps:
            if step == "x":
                subprocess.run(["i3-msg", "-s", out / "i3.sock", '[class=".*"] kill'], env=desk.env, capture_output=True)
                began = time.monotonic()
            elif step == "term":
                app.terminate()
                began = time.monotonic()
                time.sleep(1.5)
            elif step == "away":
                leave.set()
                desk.at("away")
                desk.go("away")
                time.sleep(1)
            elif step in ("ro", "rw"):
                folder.chmod(0o500 if step == "ro" else 0o700)
                for f in folder.glob("*.kicad_*"):
                    f.chmod(0o400 if step == "ro" else 0o600)
            elif step == "asked":
                asks = question(desk) and app.poll() is None
                check(f"{name}: it asks, and the Desktop runs", asks)
                if not asks:
                    check(f"{name}: what was unsaved is on disk", wrote() == mine, wrote())
                    break
            elif step in BUTTONS:
                bottom, middle = question(desk)
                n = answers()
                mouse.click(middle, bottom - 26 - 28 * BUTTONS.index(step))
                until(lambda: answers() > n or app.poll() is not None, 10)
                time.sleep(1)
            elif step == "ended":
                until(lambda: app.poll() is not None, 8)
                check(f"{name}: the Desktop has ended, {time.monotonic() - began:.1f} s", app.poll() is not None)
            elif step == "runs":
                check(f"{name}: the Desktop runs, with no question up", app.poll() is None and not question(desk, 0))
            elif step == "kept":
                check(f"{name}: nothing is written", not wrote(), wrote())
            elif step == "saved":
                check(f"{name}: what was unsaved is on disk, and nothing else", wrote() == mine and (not sch or b"UNOPENED" in files()[thing]), wrote())
    finally:
        folder.chmod(0o700)
        if desk:
            desk.stop()
        hub.stop()
    return out


def main():
    board, part, sheets, sheet, *names = sys.argv[1:]
    for name in names or CASES:
        begun = len(failed)
        first = (Path(sheets).resolve(), sheet) if CASES[name][0] == "agent" else (Path(board).resolve(), part)
        out = run(name, *first)
        if len(failed) == begun:
            remove_scratch(out)
        else:
            print("kept:", out)
    print(f"{len(failed)} failed" if failed else "all passed")
    sys.exit(bool(failed))


if __name__ == "__main__":
    if len(sys.argv) < 5:
        sys.exit(__doc__)
    main()
