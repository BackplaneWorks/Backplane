#!/usr/bin/env python3
"""The detached Studio window draws nothing while nothing changes, and wakes for everything that does. Linux, Xvfb, no agents, no hub.

  python3 test/sexcrandr-rest.py RENDERER ASSETS SCENE.json [Xvfb]

RENDERER prints "rest <frames drawn>" each time it goes to rest (BACKPLANE_STUDIO_TIMING). Every check is on that count.
"""
import ctypes, hashlib, os, subprocess, sys, threading, time

renderer, assets, scene = map(os.path.abspath, sys.argv[1:4])
xvfb = sys.argv[4] if len(sys.argv) > 4 else "Xvfb"
W, H = 1280, 800


class Screen:
    """The private display: the pixels on it, and a mouse."""

    def __init__(self, name):
        self.x, self.t = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype = self.x.XGetImage.restype = ctypes.c_void_p
        self.x.XDefaultRootWindow.restype = ctypes.c_ulong
        self.d = ctypes.c_void_p(self.x.XOpenDisplay(name.encode()))
        self.root = ctypes.c_ulong(self.x.XDefaultRootWindow(self.d))

    def pixels(self):
        i = ctypes.c_void_p(self.x.XGetImage(self.d, self.root, 0, 0, W, H, ctypes.c_ulong(0xFFFFFF), 2))
        data = ctypes.cast(i.value + 16, ctypes.POINTER(ctypes.c_void_p)).contents.value
        out = ctypes.string_at(data, W * H * 4)
        self.x.XDestroyImage(i)
        return hashlib.sha256(out).hexdigest()

    def move(self, x, y):
        self.t.XTestFakeMotionEvent(self.d, -1, x, y, 0)
        self.x.XFlush(self.d)

    def button(self, down, n=1):
        self.t.XTestFakeButtonEvent(self.d, n, down, 0)
        self.x.XFlush(self.d)


def main():
    r, w = os.pipe()
    server = subprocess.Popen([xvfb, "-displayfd", str(w), "-screen", "0", f"{W}x{H}x24", "-nolisten", "tcp"], pass_fds=[w], stderr=subprocess.DEVNULL)
    studio = None
    try:
        name = ":" + os.read(r, 20).decode().strip()
        assert name not in (":", ":0"), "no private display"
        env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "BACKPLANE_SEXCRANDR_EMBED")}
        env.update(DISPLAY=name, SDL_VIDEODRIVER="x11", BACKPLANE_STUDIO_LIVE="1", BACKPLANE_STUDIO_TIMING="1")
        studio = subprocess.Popen([renderer, "--scene", scene, "--assets", assets, "--width", str(W), "--height", str(H)],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env, text=True)
        rests = []
        threading.Thread(target=lambda: [rests.append(int(l.split()[1])) for l in studio.stdout if l.startswith("rest ")], daemon=True).start()

        def tell(line):
            studio.stdin.write(line)
            studio.stdin.flush()

        def settle(what, least=1, secs=40, quiet=5):
            """It draws at least `least` frames more, then rests for `quiet` seconds (longer than a message stands still)."""
            before, end = rests[-1] if rests else 0, time.time() + secs
            seen, since = len(rests), time.time()
            while time.time() < end:
                time.sleep(0.1)
                if len(rests) != seen:
                    seen, since = len(rests), time.time()
                if rests and rests[-1] - before >= least and time.time() - since >= quiet:
                    print(f"ok  {what}: {rests[-1] - before} frames, then none for {quiet} s", flush=True)
                    return
            raise SystemExit(f"FAILED {what}: rests at {rests[-5:]}, {before} before")

        settle("opens, traces 32 samples and lets the message fade", 33)
        assert len(rests) >= 2, f"it drew all the while the message stood still: {rests}"
        screen = Screen(name)
        still = screen.pixels()
        print("picture", still)
        settle_quiet = len(rests)
        time.sleep(3)
        assert len(rests) == settle_quiet and screen.pixels() == still

        screen.move(W // 2, H // 2 + 60)  # a private display starts with the pointer in the middle
        settle("the pointer moves over the board", 2)
        screen.button(1)
        for i in range(12):
            screen.move(W // 2 + 5 * i, H // 2)
            time.sleep(0.02)
        screen.button(0)
        settle("a drag turns the board and it is traced again", 33)
        turned = screen.pixels()
        assert turned != still, "the drag changed nothing on the screen"

        tell("hero\n")
        settle("a view is chosen", 33)

        n = len(rests)
        tell("turntable\n")
        time.sleep(4)
        assert len(rests) == n, "it rested while the board was turning"
        tell("turntable\n")
        settle("the turntable stops", 100)

        tell("realtime\n")
        settle("realtime, and its message fades", 2)
        tell("realtime\n")
        settle("path tracing again", 33)

        tell("0")
        settle("the hub says the board is changing", 1, quiet=2)
        blank = screen.pixels()
        tell(f"load {scene}\n1")
        settle("the changed board is loaded", 33)
        assert screen.pixels() != blank

        studio.stdin.close()
        time.sleep(2)
        assert studio.poll() is None, "it ended with the hub"
        n = len(rests)
        screen.button(1, 4)
        screen.button(0, 4)
        settle("the wheel still zooms with the hub gone", 33)
        assert len(rests) > n
        print("PASS")
    finally:
        if studio:
            studio.kill()
            studio.wait()
        server.terminate()
        server.wait()


main()
