#!/usr/bin/env python3
"""The usage charts (Settings, Accounts) on the desktop, screenshot on a temp home with SIMULATED history (test/e2e/usage_history_seed.py) and stand-in agents: the hub on
loopback, the client in a private Xvfb with a software Vulkan, a real pointer over the chart. Nothing maps on a real display and no real account is read.
usage: usage-history-shot.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT_DIR [CASE...]
   or: usage-history-shot.py --hub HUB_BIN PORT DIR     the hub alone, for a phone's or a browser's shots; prints when it has read the stand-ins, runs until stopped
env: GPUI_PORT (3871), GPUI_DISP (:83), XVFB, VK_ICD"""
import ctypes, json, os, pathlib, re, shutil, signal, subprocess, sys, tempfile, time

ROOT = pathlib.Path(__file__).resolve().parent.parent
# name: window, theme, text size %, seed env, what to press (a button's probe), where the pointer rests on the chart (across, down; None: off it)
CASES = {
    "dark-24h": ((1440, 900), "dark", 100, {}, [], None),
    "dark-hover": ((1440, 900), "dark", 100, {}, [], (0.62, 0.4)),
    "light-24h": ((1440, 900), "light", 100, {}, [], None),
    "light-hover-ahead": ((1440, 900), "light", 100, {}, [], (0.93, 0.4)),
    "dark-week-7d": ((1440, 900), "dark", 100, {}, ["btn:usage-group:10080", "btn:usage-frame:7d"], (0.55, 0.5)),
    "light-tokens-7d": ((1440, 900), "light", 100, {}, ["btn:usage-group:tokens", "btn:usage-frame:7d"], (0.5, 0.5)),
    "dark-5h": ((1440, 900), "dark", 100, {}, ["btn:usage-frame:5h"], None),
    "dark-narrow": ((620, 1000), "dark", 100, {}, [], (0.5, 0.5)),
    "light-160": ((1440, 1000), "light", 160, {}, [], (0.35, 0.5)),
    "dark-narrow-160": ((760, 1100), "dark", 160, {}, [], None),
    "dark-few": ((1440, 900), "dark", 100, {"SEED_FEW": "1"}, [], None),
    "light-empty": ((1440, 900), "light", 100, {"SEED_FEW": "1", "SEED_EMPTY": "1"}, [], None),
}
procs = []
def stop(*_):
    for p in reversed(procs):
        if p.poll() is None: p.terminate()
    for p in reversed(procs):
        try: p.wait(8)
        except subprocess.TimeoutExpired: p.kill()
    procs.clear()
def run(args, log, env, cwd): p = subprocess.Popen([str(a) for a in args], stdout=open(log, "w"), stderr=subprocess.STDOUT, env=env, cwd=cwd); procs.append(p); return p
def until(what, secs, f):
    end = time.time() + secs
    while time.time() < end:
        v = f()
        if v: return v
        time.sleep(0.25)
    raise SystemExit(f"waited {secs} s for {what}")
def text(p):
    try: return open(p, errors="replace").read()
    except OSError: return ""

def hub(binary, port, d, seed=None):
    d = pathlib.Path(d); (d / "proj").mkdir(parents=True, exist_ok=True); (d / "run").mkdir(mode=0o700, exist_ok=True); (d / "fake").mkdir(exist_ok=True)
    env = {k: v for k, v in os.environ.items() if k not in ("I3SOCK", "DBUS_SESSION_BUS_ADDRESS", "DISPLAY", "WAYLAND_DISPLAY")}
    env.update(XDG_RUNTIME_DIR=str(d / "run"), HOME=str(d / "fake"), XDG_CACHE_HOME=str(d / "fake/.cache"), XDG_CONFIG_HOME=str(d / "fake/.config"), XDG_DATA_HOME=str(d / "fake/.local/share"), LC_ALL="C.UTF-8",
               BACKPLANE_AGENTS=str(d / "bin"), BACKPLANE_USAGE_READ="1", BACKPLANE_NO_UPDATE="1", SHELL="/bin/sh")
    host = os.environ.get("HUB_HOST", "127.0.0.1")
    def start(log):
        h = run([binary, "--home", d / "home", "--port", port, "--host", host, "--no-tailscale", "--foreground"], d / log, env, d / "proj")
        until("the hub to start", 40, lambda: (d / "home/events.jsonl").exists() and "checkpoint" in text(d / log) or (d / "home/token").exists() or h.poll() is not None)
        if h.poll() is not None: raise SystemExit("the hub ended:\n" + text(d / log)[-2000:])
        return h
    # the hub makes its home first, with nothing in it: one it did not make, with a log this long, is taken for a copy of a real hub's (bp-plat copy.rs)
    (d / "bin").mkdir(exist_ok=True); first = start("first.log"); time.sleep(1.5); first.terminate(); first.wait(15); procs.remove(first)
    subprocess.run([sys.executable, ROOT / "test/e2e/usage_history_seed.py", d, d / "proj"], check=True, env={**os.environ, **(seed or {})}, stdout=subprocess.DEVNULL)
    h = start("hub.log")
    given = pathlib.Path(f"/proc/{h.pid}/environ").read_bytes().split(b"\0")
    if f"BACKPLANE_AGENTS={d}/bin".encode() not in given: stop(); raise SystemExit("the hub has no BACKPLANE_AGENTS: stopped")
    until("the hub to read the stand-ins", 90, lambda: "provider usage: " in text(d / "hub.log") or h.poll() is not None)
    if h.poll() is not None: raise SystemExit("the hub ended:\n" + text(d / "hub.log")[-2000:])
    return env

class Pointer:
    def __init__(self, disp):
        self.x, self.t = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype = ctypes.c_void_p; self.x.XOpenDisplay.argtypes = [ctypes.c_char_p]; self.x.XFlush.argtypes = [ctypes.c_void_p]
        self.t.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]; self.t.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
        self.d = self.x.XOpenDisplay(disp.encode()); assert self.d, "no display"
    def to(self, x, y): self.t.XTestFakeMotionEvent(self.d, -1, int(x), int(y), 0); self.x.XFlush(self.d); time.sleep(0.15)
    def press(self, x, y):
        self.to(x, y)
        for down in (1, 0): self.t.XTestFakeButtonEvent(self.d, 1, down, 0); self.x.XFlush(self.d); time.sleep(0.12)

def rects(log):
    """Every control's place as last drawn (BACKPLANE_GPUI_RECTS)."""
    out = {}
    for line in text(log).splitlines():
        if line.startswith("GPUI_METRIC ") and '"probes"' in line:
            try: out = {r["id"]: r for r in json.loads(line.split(" ", 1)[1]).get("rects", [])}
            except ValueError: pass
    return out

def shoot(client, assets, out, name, port, disp, d, env):
    (w, h), theme, pct, _, presses, rest = CASES[name]
    xv = os.environ.get("XVFB", os.path.expanduser("~/.local/xvfb-root/usr/bin/Xvfb")); log = pathlib.Path(out) / f"{name}.log"
    if os.path.exists(f"/tmp/.X11-unix/X{disp[1:]}"): raise SystemExit(f"display {disp} is in use (set GPUI_DISP)")
    mine = len(procs)
    run([xv, disp, "-screen", "0", f"{w}x{h}x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], d / "xvfb.log", env, d); until("Xvfb", 15, lambda: os.path.exists(f"/tmp/.X11-unix/X{disp[1:]}"))
    env = {**env, "DISPLAY": disp}
    (d / "i3.conf").write_text(f'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket {d}/i3.sock\n')
    run(["i3", "-c", d / "i3.conf"], d / "i3.log", env, d); time.sleep(0.6)
    (d / "local.json").write_text(json.dumps({"text_pct": pct})); (d / "script.json").write_text(json.dumps([{"wait": 1500}, {"click": "ui:Accounts"}, {"wait": 90000}]))
    env.update(VK_ICD_FILENAMES=os.environ.get("VK_ICD", "/usr/share/vulkan/icd.d/lvp_icd.json"), LP_NUM_THREADS="4", BACKPLANE_GPUI_ASSETS=str(assets), BACKPLANE_GPUI_LOCAL=str(d / "local.json"), BACKPLANE_GPUI_RECTS="1", BACKPLANE_GPUI_METRICS="1")
    run([client, "--url", f"http://127.0.0.1:{port}", "--token-file", d / "home/token", "--theme", theme, "--script", d / "script.json", "--exit-after", "90"], log, env, d)
    p = Pointer(disp)
    try:
        # an empty hub has no chart to wait for
        if name.endswith("empty"): time.sleep(8)
        else: until("the chart", 45, lambda: any(k.startswith("btn:usage-frame") for k in rects(log)))
        time.sleep(1)
        for b in presses:
            r = until(b, 10, lambda: rects(log).get(b)); p.press(r["x"] + r["w"] / 2, r["y"] + r["h"] / 2); time.sleep(1.2)
        if rest:
            r = until("the chart's place", 10, lambda: rects(log).get("usage-plot")); p.to(r["x"] + r["w"] * rest[0] - 3, r["y"] + r["h"] * rest[1]); p.to(r["x"] + r["w"] * rest[0], r["y"] + r["h"] * rest[1])
        else: p.to(w - 2, h - 2)
        time.sleep(1); subprocess.run(["import", "-window", "root", str(pathlib.Path(out) / f"{name}.png")], check=True, env=env); print(f"shot {out}/{name}.png", flush=True)
    finally:
        for q in reversed(procs[mine:]):
            if q.poll() is None: q.terminate()
            try: q.wait(8)
            except subprocess.TimeoutExpired: q.kill()
        del procs[mine:]
        until("the display to close", 10, lambda: not os.path.exists(f"/tmp/.X11-unix/X{disp[1:]}"))

def main(a):
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    if a[:1] == ["--hub"]:
        try: hub(a[1], a[2], a[3], {}); print("ready", flush=True); procs[0].wait()
        finally: stop()
        return
    if len(a) < 4: raise SystemExit(__doc__)
    client, binary, assets, out = a[:4]; names = a[4:] or list(CASES); port = int(os.environ.get("GPUI_PORT", "3871")); disp = os.environ.get("GPUI_DISP", ":83"); pathlib.Path(out).mkdir(parents=True, exist_ok=True)
    scratch = os.environ.get("BP_TMP", os.path.expanduser("~/.cache/bp-tmp")); seeds = {}
    for n in names: seeds.setdefault(json.dumps(CASES[n][3], sort_keys=True), []).append(n)
    for seed, group in seeds.items():
        d = pathlib.Path(tempfile.mkdtemp(prefix="usage-shot-", dir=scratch))
        try:
            env = hub(binary, port, d, json.loads(seed))
            for n in group: shoot(client, assets, out, n, port, disp, d, env)
        finally: stop(); shutil.rmtree(d, ignore_errors=True)

if __name__ == "__main__": main(sys.argv[1:])
