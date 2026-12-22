"""Xvfb smoke test for the embedded viewer's event and command pipes.

Run with the path to a built backplane-sexcrandr and two prepared scene.json
files. No GPUI process is needed here. Use sexcrandr-launch.py for wall time.
"""
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

binary, first, second = map(Path, sys.argv[1:])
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
            event = events.get(timeout=15)
            print(f"{1000 * (time.perf_counter() - start):.2f} ms {event}", flush=True)
            if event.startswith(prefix):
                return

    def send(command):
        child.stdin.write(command)
        child.stdin.flush()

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
        start = time.perf_counter()
        send(f"0load {second.resolve()}\n1")
        expect("present")
        expect("state 0 0 hero")
        expect("trace")
        send("copy\n")
        expect("copied")
        with (Path(scratch) / "copy.png").open("rb") as image:
            assert image.read(8) == b"\x89PNG\r\n\x1a\n"
        child.stdin.close()
        assert child.wait(timeout=5) == 0
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
