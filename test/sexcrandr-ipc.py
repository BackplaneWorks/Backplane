"""Xvfb smoke test for the embedded viewer's event and command pipes.

Run with the path to a built backplane-sexcrandr and two prepared scene.json
files. No GPUI process is needed here. Use sexcrandr-launch.py for wall time.
"""
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

binary, first, second = map(Path, sys.argv[1:])
same_board = json.loads(first.read_text())["pcb_file"] == json.loads(second.read_text())["pcb_file"]
start = time.perf_counter()
with tempfile.TemporaryDirectory() as scratch, subprocess.Popen(
    [binary, "--scene", first, "--width", "960", "--height", "640"],
    env={**os.environ, "BACKPLANE_SEXCRANDR_EMBED": "1", "SDL_VIDEODRIVER": "x11",
         "BACKPLANE_STUDIO_COPY": str(Path(scratch) / "copy.png")},
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf8",
) as child:
    events = queue.Queue()

    def reader():
        for line in child.stdout:
            events.put(line.strip())

    def expect(prefix):
        while True:
            event = events.get(timeout=120)
            print(f"{1000 * (time.perf_counter() - start):.2f} ms {event}", flush=True)
            if event.startswith(prefix):
                return

    def send(command):
        child.stdin.write(command)
        child.stdin.flush()

    def capture():
        send("copy\n")
        expect("copied")
        path = Path(scratch) / "copy.png"
        assert path.read_bytes().startswith(b"\x89PNG\r\n\x1a\n")
        if same_board:
            from PIL import Image
            with Image.open(path) as image:
                return image.convert("RGB").resize((128, 80))

    threading.Thread(target=reader, daemon=True).start()
    try:
        expect("window")
        send("1")
        expect("present")
        expect("trace")
        send("top\nort")
        send("ho\ninspector\n")
        expect("state 1 1 top")
        send("inspector\northo\n")
        expect("state 0 0 top")
        if same_board:
            send("ortho\ninspector\n")
            expect("state 1 1 top")
            before = capture()
        start = time.perf_counter()
        send(f"0load {second.resolve()}\n1")
        expect("present")
        expect("state 1 1 top" if same_board else "state 0 0 hero")
        expect("trace")
        after = capture()
        if same_board:
            # Use two revisions with a visible change. Downsample to
            # distinguish geometry/material changes from path-tracer noise.
            from PIL import ImageChops, ImageStat
            diff = ImageStat.Stat(ImageChops.difference(before, after))
            print("mean absolute RGB difference", diff.mean)
            assert max(diff.mean) > 1.0
        child.stdin.close()
        assert child.wait(timeout=5) == 0
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
