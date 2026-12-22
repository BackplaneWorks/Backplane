"""Measure real GPUI click-to-visible PCB latency on an isolated X server.

Use the GPUI i18n rig with an empty temp home and the same KiCad board in
each run. Start on a thread with the viewer closed, 1580x980, 100% scale,
English, dark theme, i3 without decorations. Use a new project directory
for cold, repeat with an existing scene for warm. Requires python-xlib,
Pillow and numpy. The sample rectangle covers the center of the 3D tile.
Run with DISPLAY set to the private Xvfb display, never the live desktop.
"""
import argparse
import shutil
import time
from pathlib import Path

import numpy as np
from PIL import Image
from Xlib import X, display
from Xlib.ext import xtest

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("output", type=Path)
parser.add_argument("display", help="private X display, e.g. :181")
parser.add_argument("gpui_pid", type=int)
parser.add_argument("--board", type=Path, help="temporary fixture in the launch rig")
parser.add_argument("--replace-with", type=Path, help="another fixture with visibly different geometry")
args = parser.parse_args()
assert args.display not in (":0", ":0.0")
d = display.Display(args.display)
root = d.screen().root
assert (d.screen().width_in_pixels, d.screen().height_in_pixels) == (1580, 980)
args.output.mkdir(parents=True, exist_ok=True)


def click(x, y):
    xtest.fake_input(d, X.MotionNotify, x=x, y=y)
    xtest.fake_input(d, X.ButtonPress, 1)
    xtest.fake_input(d, X.ButtonRelease, 1)
    d.sync()


def pixels(rect=(1030, 400, 264, 200)):
    data = root.get_image(*rect, X.ZPixmap, 0xffffffff)
    return np.frombuffer(data.data, np.uint8).reshape(-1, 4)[:, :3]


def capture(name):
    data = root.get_image(0, 0, 1580, 980, X.ZPixmap, 0xffffffff)
    Image.frombytes("RGB", (1580, 980), data.data, "raw", "BGRX").save(args.output / name)


def renderers():
    # Include zombies and children spawned by non-main GPUI threads.
    found = set()
    for task in Path(f"/proc/{args.gpui_pid}/task").glob("*/children"):
        try:
            children = task.read_text().split()
        except FileNotFoundError:
            continue
        for pid in children:
            try:
                if (Path("/proc") / pid / "comm").read_text().startswith("backplane-sexcr"):
                    found.add(int(pid))
            except FileNotFoundError:
                pass
    return sorted(found)


for phase in ["cold", "warm", "reopen"]:
    if phase == "warm":
        deadline = time.monotonic() + 25
        while renderers() and time.monotonic() < deadline:
            time.sleep(.1)
    before = renderers()
    print(f"{phase} before={before}", flush=True)
    if phase != "reopen":
        assert not before, "renderer still running"

    # Ignore the title, progress message and window background. A real
    # assembly has both high contrast and many different coloured pixels.
    start = time.perf_counter()
    click(1545, 105)
    while True:
        sample = pixels()[::16]
        elapsed = time.perf_counter() - start
        if np.std(sample) > 17 and len(np.unique(sample[:, 0])) > 75:
            break
        if elapsed > 90:
            capture(phase + "-timeout.png")
            raise RuntimeError("no board within 90 seconds")
        time.sleep(.005)
    print(f"{phase} click_to_visible_ms={elapsed * 1000:.2f}", flush=True)
    capture(phase + "-first.png")
    time.sleep(2)
    capture(phase + "-settled.png")
    after = renderers()
    print(f"{phase} after={after}", flush=True)
    assert len(after) == 1, "missing or duplicate embedded renderer"
    if phase == "reopen" and args.replace_with:
        assert before == after, "unchanged board lost the parked process"
        assert args.board.parent.name == "proj" and args.board.name == "board.kicad_pcb"
        # The center alone may contain only solder mask after zoom is
        # preserved on a larger outline. Sample the entire model viewport.
        viewport = (840, 150, 635, 723)
        baseline = pixels(viewport).astype(float)
        staged = args.board.with_suffix(".new")
        shutil.copyfile(args.replace_with, staged)
        start = time.monotonic()
        staged.replace(args.board)
        while time.monotonic() - start < 60:
            time.sleep(.15)
            if np.abs(pixels(viewport) - baseline).mean() > 10:
                time.sleep(1)
                changed = np.abs(pixels(viewport) - baseline).mean()
                if changed > 10 and pixels(viewport).std() > 10:
                    break
        else:
            capture("reload-timeout.png")
            raise AssertionError("no changed assembly after atomic replace")
        capture("reloaded.png")
        assert renderers() == after, "hot reload restarted the renderer"
        print(f"same-process reload, mean pixel difference {changed:.2f}", flush=True)
    click(1485, 51)
    time.sleep(.8)
d.close()
