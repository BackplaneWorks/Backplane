#!/usr/bin/env python3
"""The GPUI desktop client drawing a bot's presence, as pictures: for each state the two-hub rig holds (states.py `hold STATE`), the real
client in a private Xvfb with its own i3, in English and Japanese, wide and narrow. Nothing of the person's is touched; no window reaches
their screen (DISPLAY is the private one).

  gpui-shots.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT [states...]   -> OUT/gpui-<state>-<lang>-<width>.png, OUT/gpui-shots.json

env: XVFB (default: Xvfb on PATH, else ~/.cache/nab-xvfb/root/usr/bin/Xvfb with its libraries), DISPLAY_N (default 87).
"""
import glob, json, os, shutil, subprocess, sys, tempfile, time
CLIENT, HUB, ASSETS, OUT = [os.path.abspath(a) for a in sys.argv[1:5]]
STATES = sys.argv[5:] or ["awake1", "awake2", "awake3", "cloud", "moving", "failed", "behind", "draining", "asleep", "unreachable"]
HERE = os.path.dirname(os.path.abspath(__file__))
N = int(os.environ.get("DISPLAY_N", "87")); DISP = ":%d" % N
ROOT = os.path.expanduser("~/.cache/nab-xvfb/root")
XV = os.environ.get("XVFB") or shutil.which("Xvfb") or ROOT + "/usr/bin/Xvfb"
XLIB = ROOT + "/usr/lib/x86_64-linux-gnu" if XV.startswith(ROOT) else ""
SIZES = [(1440, 900), (800, 600)]
LANGS = [("en", "C.UTF-8"), ("ja", "ja_JP.UTF-8")]
# a state that lasts only a moment (a machine restarting: its grace window): one picture a language, wide in English and narrow in Japanese
PAIRS = {"draining": [((1440, 900), LANGS[0]), ((800, 600), LANGS[1])]}
os.makedirs(OUT, exist_ok=True)
base_env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY", "I3SOCK", "DBUS_SESSION_BUS_ADDRESS", "BACKPLANE_AGENT_OWNER", "LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG")}
made = []


def stop(procs):
    for p in reversed(procs):
        try:
            p.terminate(); p.wait(10)
        except Exception:
            try: p.kill()
            except Exception: pass


def shoot(state, held):
    for ((w, h), (lang, locale)) in PAIRS.get(state, [(sz, lg) for sz in SIZES for lg in LANGS]):
        if True:
            run = tempfile.mkdtemp(prefix="pg."); os.chmod(run, 0o700)
            fake = os.path.join(run, "home"); os.makedirs(fake + "/.cache")
            procs = []
            try:
                assert not os.path.exists("/tmp/.X11-unix/X%d" % N), "display %s is in use" % DISP
                xenv = dict(base_env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(base_env)
                procs.append(subprocess.Popen([XV, DISP, "-screen", "0", "%dx%dx24" % (w, h), "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], env=xenv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
                time.sleep(1.5)
                open(run + "/i3.conf", "w").write('font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket %s/i3.sock\n' % run)
                denv = dict(base_env, DISPLAY=DISP, HOME=fake, XDG_CACHE_HOME=fake + "/.cache", XDG_CONFIG_HOME=fake + "/.config", XDG_DATA_HOME=fake + "/.local", XDG_RUNTIME_DIR=run)
                procs.append(subprocess.Popen(["i3", "-c", run + "/i3.conf"], env=denv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
                time.sleep(1)
                icd = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
                cenv = dict(denv, VK_ICD_FILENAMES=icd, LP_NUM_THREADS="2", BACKPLANE_GPUI_ASSETS=ASSETS, LANG=locale, LC_ALL=locale)
                log = open(os.path.join(OUT, "gpui-%s-%s-%d.log" % (state, lang, w)), "w")
                procs.append(subprocess.Popen([CLIENT, "--url", held["base"], "--token-file", held["token_file"]], env=cenv, stdout=log, stderr=subprocess.STDOUT))
                time.sleep(6 if state in PAIRS else 9)
                f = os.path.join(OUT, "gpui-%s-%s-%d.png" % (state, lang, w))
                subprocess.run(["import", "-window", "root", f], env=denv, check=False)
                made.append({"state": state, "lang": lang, "width": w, "file": f, "label_key": (held.get("presence") or {}).get("label_key")})
                print("shot", f, flush=True)
            finally:
                stop(procs); shutil.rmtree(run, ignore_errors=True); time.sleep(0.5)


for state in STATES:
    work = tempfile.mkdtemp(prefix="bp-presence-gpui-", dir=os.environ.get("BP_TMP") or None)
    hub = os.path.join(work, "hub"); shutil.copy(HUB, hub)
    rig = subprocess.Popen([sys.executable, "-I", os.path.join(HERE, "states.py"), hub, work, "hold", state], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                           env=dict(base_env, PRESENCE_PORT_A=os.environ.get("PRESENCE_PORT_A", "3931"), PRESENCE_PORT_B=os.environ.get("PRESENCE_PORT_B", "3932")))
    held = None
    try:
        for line in rig.stdout:
            if line.startswith("{"):
                held = json.loads(line); break
            if line.startswith("fail"):
                print(state, line.strip(), flush=True)
        assert held, "the rig did not reach " + state
        shoot(state, held)
    finally:
        try:
            rig.stdin.close(); rig.wait(60)
        except Exception:
            rig.kill()
        shutil.rmtree(work, ignore_errors=True)
json.dump(made, open(os.path.join(OUT, "gpui-shots.json"), "w"), indent=1)
print("%d pictures in %s" % (len(made), OUT))
