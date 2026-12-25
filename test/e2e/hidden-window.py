"""A window nobody can see (another i3 workspace) with an agent working builds about a frame a second and presents none, and is painted again when it comes back.
usage: python3 -I test/e2e/hidden-window.py CLIENT HUB ASSETS [port] [display]    CLIENT is a dev-profile build (its snapshots count the frames).
A private Xvfb and i3, a seeded fixture hub with stand-in agents (rig-hub.mjs, needs bun). XVFB_ROOT as in scripts/startup-bench.sh. Exit 0 passed, 1 failed."""
import glob, json, os, re, shutil, signal, subprocess, sys, tempfile, time
CLIENT, HUB, ASSETS = map(os.path.abspath, sys.argv[1:4]); PORT, D = (sys.argv[4:5] or ["3943"])[0], (sys.argv[5:6] or ["899"])[0]
REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))); XV = os.environ.get("XVFB_ROOT", os.path.expanduser("~/.local/xvfb-root"))
R = tempfile.mkdtemp(prefix="hidden-window."); procs = []
if os.path.exists(f"/tmp/.X11-unix/X{D}"): sys.exit(f"display :{D} is in use")
for d in ("home/.config", "home/.cache", "run", "prof", "hubhome", "tmp", "fb"): os.makedirs(f"{R}/{d}", mode=0o700)
X = {"PATH": os.environ["PATH"], "HOME": f"{R}/home", "XDG_RUNTIME_DIR": f"{R}/run", "DISPLAY": f":{D}", "LC_ALL": "C.UTF-8", "TMPDIR": f"{R}/tmp"}
def go(cmd, name, env): procs.append(subprocess.Popen(cmd, env=env, cwd=REPO, stdin=subprocess.DEVNULL, stdout=open(f"{R}/{name}.log", "w"), stderr=subprocess.STDOUT, start_new_session=True)); return procs[-1]
def wait(what, f, secs=40):
    end = time.time() + secs
    while time.time() < end:
        v = f()
        if v: return v
        time.sleep(0.2)
    raise SystemExit(f"FAILED: {what}")
def i3(c): return subprocess.run(["i3-msg", "-s", glob.glob(f"{R}/run/i3/ipc-socket.*")[0], c], env=X, capture_output=True)
def viewable():
    tree = subprocess.run(["xwininfo", "-root", "-tree"], env=X, capture_output=True, text=True).stdout
    w = re.search(r'(0x[0-9a-f]+) "Backplane', tree)
    return bool(w) and "IsViewable" in subprocess.run(["xwininfo", "-id", w[1]], env=X, capture_output=True, text=True).stdout
def painted():
    px = memoryview(open(f"{R}/fb/Xvfb_screen0", "rb").read()[-1280 * 800 * 4:]).cast("I")   # the end of the xwd file: the screen itself
    return len(set(px[::49])) > 60
def frames(secs):
    a = time.time() * 1000; time.sleep(secs); b = time.time() * 1000; time.sleep(1.5); n = 0
    for f in glob.glob(f"{R}/prof/dev-profile/gpui*.jsonl"):
        for l in open(f):
            s = json.loads(l) if l.endswith("\n") else {"ts_ms": 0, "window_ms": 0, "spans": []}
            if a <= s["ts_ms"] - s["window_ms"] / 2 <= b: n += sum(x["n"] for x in s["spans"] if x["name"] == "frame")
    return n / secs
try:
    go([shutil.which("bun"), "test/e2e/rig-hub.mjs", HUB, f"{R}/hub", PORT, "2"], "hub", {**X, "DISPLAY": "", "HOME": f"{R}/hubhome", "NO_SCOPE": "1", "PERF_REPO": REPO, "FAKE_SECS": "300", "FAKE_LOG": f"{R}/fake.log"})
    wait("the fixture hub", lambda: os.path.exists(f"{R}/hub/state.json")); time.sleep(0.5); st = json.load(open(f"{R}/hub/state.json"))
    go([f"{XV}/usr/bin/Xvfb", f":{D}", "-screen", "0", "1280x800x24", "-fbdir", f"{R}/fb", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], "xvfb", {**X, "LD_LIBRARY_PATH": f"{XV}/usr/lib/x86_64-linux-gnu"})
    wait("Xvfb", lambda: os.path.exists(f"/tmp/.X11-unix/X{D}")); time.sleep(0.5); open(f"{R}/i3.conf", "w").write("font pango:monospace 8\n"); go(["i3", "-c", f"{R}/i3.conf"], "i3", X); time.sleep(1)
    go([CLIENT, "--url", st["url"], "--token-file", f"{R}/hub/home/token", "--open-thread", st["threads"][0]], "client", {**X, "VK_ICD_FILENAMES": "/usr/share/vulkan/icd.d/lvp_icd.json", "LP_NUM_THREADS": "2",
        "BACKPLANE_GPUI_ASSETS": ASSETS, "BACKPLANE_GPUI_CONFIG": f"{R}/gpui.json", "BACKPLANE_NO_UPDATE": "1", "BACKPLANE_GPUI_NOTIFY_CMD": "true", "BACKPLANE_GPUI_SOUND_CMD": "true",
        "BACKPLANE_DEV_PROFILE_HOME": f"{R}/prof", "BACKPLANE_DEV_PROFILE_INTERVAL": "1"})
    wait("the window on screen", lambda: viewable() and painted())
    subprocess.run([shutil.which("bun"), "-e", f"""import {{client}} from '{REPO}/test/perf/lib.mjs'; const c = await client({{host: '127.0.0.1', port: {PORT}, token: '{st["token"]}'}}, {{view: true}});
        await c.rpc('turn.start', {{thread: '{st["threads"][0]}', text: 'stream'}}); process.exit(0)"""], env={**X, "DISPLAY": ""}, timeout=30, check=True)
    time.sleep(3); shown = frames(5); i3("workspace 2"); wait("the window hidden", lambda: not viewable()); time.sleep(1); hidden = frames(8)
    i3("workspace 1"); wait("the window painted within 5 s of coming back", painted, 5); back = frames(5)
    print(f"frames a second: shown {shown:.1f}, hidden {hidden:.1f}, back {back:.1f}")
    if shown < 3 or back < 3: raise SystemExit("FAILED: no frames to compare with while shown")
    if not 0.3 <= hidden <= 1.6: raise SystemExit("FAILED: hidden, about one frame a second is wanted: never none, never the shown rate")
    print("passed")
finally:
    for p in reversed(procs):
        p.send_signal(signal.SIGTERM)
        try: p.wait(8)
        except subprocess.TimeoutExpired: p.kill(); p.wait()
    shutil.rmtree(R, ignore_errors=True)
