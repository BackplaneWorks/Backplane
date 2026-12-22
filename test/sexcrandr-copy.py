"""Exercise standalone Studio Copy via its live action pipe on a private X server.

Run with python3 test/sexcrandr-copy.py BINARY SCENE.json (Xvfb, xclip, Pillow).
"""
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from PIL import Image

binary, scene = (Path(p).resolve() for p in sys.argv[1:])
with tempfile.TemporaryDirectory() as scratch, subprocess.Popen(
    ["Xvfb", "-displayfd", "1", "-screen", "0", "960x640x24", "-nolisten", "tcp"],
    stdout=subprocess.PIPE,
) as server:
    try:
        number = server.stdout.readline().strip()
        assert number.isdigit()
        env = dict(os.environ, DISPLAY=":" + number.decode(), SDL_VIDEODRIVER="x11",
                   BACKPLANE_STUDIO_LIVE="1", HOME=scratch)
        for key in ("WAYLAND_DISPLAY", "BACKPLANE_SEXCRANDR_EMBED", "BACKPLANE_STUDIO_COPY"):
            env.pop(key, None)
        with subprocess.Popen(
            [binary, "--scene", scene, "--width", "960", "--height", "640"],
            stdin=subprocess.PIPE, cwd=scratch, env=env,
        ) as child:
            try:
                child.stdin.write(b"top\ncopy\n")
                child.stdin.flush()
                deadline = time.monotonic() + 90
                while time.monotonic() < deadline:
                    assert child.poll() is None, "renderer exited"
                    result = subprocess.run(
                        ["xclip", "-selection", "clipboard", "-o", "-t", "image/png"],
                        env=env, capture_output=True, timeout=10,
                    )
                    if result.returncode == 0:
                        with Image.open(io.BytesIO(result.stdout)) as image:
                            assert image.format == "PNG" and image.size == (2400, 1600)
                            assert all(hi - lo > 64 for lo, hi in image.convert("RGB").getextrema())
                        assert not list(Path(scratch).rglob("*.png")), "Copy wrote an export"
                        break
                    time.sleep(.15)
                else:
                    raise AssertionError("no PNG on clipboard")
            finally:
                if child.poll() is None:
                    child.terminate()
    finally:
        server.terminate()
