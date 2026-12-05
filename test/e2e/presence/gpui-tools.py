#!/usr/bin/env python3
"""The GPUI desktop client on Settings > Machines, drawing and pressing the row that says whether the bot may run builds and tools on a paired
machine (net/machinespage.rs `tools_row`), in English and Japanese. The two-hub rig (states.py `hold prompt`) is held with the second-machine
prompt open; this driver answers it "allow" as a person would (`prompt.second_machine.act`), then the real client, in a private Xvfb with its
own i3, opens Settings > Machines and presses the row's button with a real pointer press at the button's drawn rectangle: Stop allowing, then
Allow. Before and after each press hub A is asked for the row (`machines.page`) and for the prompt in its hello.

  gpui-tools.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT   -> OUT/gpui-tools-<lang>-{1-allowed,2-stopped,3-allowed-again}.png, OUT/gpui-tools.json

A picture whose row is not the answer hub A holds is named ...-WRONG.png, and its check fails.

GPUI_TOOLS_W=800 draws the same in a window that wide (default 1440): the files are then named ...-800.png, gpui-tools-800.json.

Nothing of the person's is touched; no window reaches their screen. env: XVFB, DISPLAY_N (default 93), PRESENCE_PORT_A/B (default 3951/3952).
Exit 1 when a check failed.
"""
import glob, json, os, re, shutil, subprocess, sys, tempfile, time
CLIENT, HUB, ASSETS, OUT = [os.path.abspath(a) for a in sys.argv[1:5]]
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "../pairing"))
from proto import Hub as HubAt, Socket  # noqa: E402
from settings_revoke import View  # noqa: E402
N = int(os.environ.get("DISPLAY_N", "93")); DISP = ":%d" % N
ROOT = os.path.expanduser("~/.cache/nab-xvfb/root")
XV = os.environ.get("XVFB") or shutil.which("Xvfb") or ROOT + "/usr/bin/Xvfb"
XLIB = ROOT + "/usr/lib/x86_64-linux-gnu" if XV.startswith(ROOT) else ""
W, H = int(os.environ.get("GPUI_TOOLS_W", "1440")), 900
SUF = "" if W == 1440 else "-%d" % W
LANGS = [("en", "C.UTF-8"), ("ja", "ja_JP.UTF-8")]
SHOTS = [("1-allowed", "can", "Stop allowing", None), ("2-stopped", "cannot", "Allow", "machine-tools-stop"), ("3-allowed-again", "can", "Stop allowing", "machine-tools-allow")]
# what the client must draw for each state, by language: label, note, button (the catalog's words with the names put in)
WORDS = {
    "en": {"can": ("Bub can run builds and tools on hub-b", "Allowed. You can stop this at any time.", "Stop allowing"),
           "cannot": ("Bub cannot run builds and tools on hub-b", "Not allowed: what Bub tries to run on hub-b is refused.", "Allow")},
    "ja": {"can": ("Bub は hub-b でビルドやツールを実行できます", "許可されています。いつでもやめられます。", "許可をやめる"),
           "cannot": ("Bub は hub-b でビルドやツールを実行できません", "許可されていません：Bub が hub-b で実行しようとするものは拒否されます。", "許可")},
}
os.makedirs(OUT, exist_ok=True)
base_env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY", "I3SOCK", "DBUS_SESSION_BUS_ADDRESS", "BACKPLANE_AGENT_OWNER", "LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG")}
report, fails = [], []


def check(name, ok, detail=""):
    print(("pass  " if ok else "FAIL  ") + name + ("  " + detail if detail and not ok else ""), flush=True)
    if not ok:
        fails.append(name)
    return ok


def stop(procs):
    for p in reversed(procs):
        try:
            p.terminate(); p.wait(10)
        except Exception:
            try: p.kill()
            except Exception: pass


def rpc(hub, method, params=None):
    """One request over the hub's view socket (what the desktop client speaks)."""
    v = View(hub)
    try:
        v.next += 1
        v.send({"id": v.next, "m": method, "p": params or {}})
        r = v.until(lambda j: str(j.get("id")) == str(v.next))
        return r["result"] if isinstance(r, dict) and isinstance(r.get("result"), dict) else r
    finally:
        v.close()


def hello(hub):
    s = Socket(hub, hub.root)
    try:
        return s.hello() or {}
    finally:
        s.close()


def hub_says(hub):
    """From hub A alone: the row under hub-b and whether the second-machine prompt is offered (its hello)."""
    rows = (rpc(hub, "machines.page") or {}).get("rows") or []
    row = next((r for r in rows if "builds and tools on hub-b" in r.get("label", "")), {})
    mid = next((b.get("value", "") for b in row.get("buttons", [])), "")
    return {"row": {k: row.get(k) for k in ("label", "note", "sub", "buttons")}, "secondMachinePrompt": hello(hub).get("secondMachinePrompt")}


def texts(frame):
    """Every text the audited frame painted inside the window, as (text, [x, y, w, h]): a line of a wrapped sentence is one text."""
    win = (frame or {}).get("win") or [W, H]
    return [(r.get("s", ""), r.get("b")) for r in (frame or {}).get("recs", []) if r.get("k") == "t" and r.get("s", "").strip()
            and r.get("b") and r["b"][1] >= 0 and r["b"][1] + r["b"][3] <= win[1] and r["b"][0] >= 0 and r["b"][0] + r["b"][2] <= win[0] + 1]


def metrics(path, event):
    out = []
    for line in open(path, encoding="utf8", errors="replace"):
        if line.startswith("GPUI_METRIC ") and '"event":"%s"' % event in line:
            try: out.append(json.loads(line[12:]))
            except ValueError: pass
    return out


def run(lang, locale, hub, mid):
    run_dir = tempfile.mkdtemp(prefix="pg."); os.chmod(run_dir, 0o700)
    fake = os.path.join(run_dir, "home"); os.makedirs(fake + "/.cache")
    shots = os.path.join(run_dir, "shots"); os.makedirs(shots)
    steps = [{"open_settings": True}, {"click": "set-nav:machines", "within": 10000}, {"wait": 3000}]
    for name, _, _, press in SHOTS:
        if press:
            steps += [{"pointer": "btn:%s:%s" % (press, mid)}, {"wait": 3000}]
        steps += [{"audit": name}, {"shot": name}]
    json.dump(steps, open(run_dir + "/script.json", "w"))
    log_path = os.path.join(OUT, "gpui-tools-%s%s.log" % (lang, SUF))
    procs = []
    try:
        assert not os.path.exists("/tmp/.X11-unix/X%d" % N), "display %s is in use" % DISP
        xenv = dict(base_env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(base_env)
        procs.append(subprocess.Popen([XV, DISP, "-screen", "0", "%dx%dx24" % (W, H), "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], env=xenv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        time.sleep(1.5)
        open(run_dir + "/i3.conf", "w").write('font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket %s/i3.sock\n' % run_dir)
        denv = dict(base_env, DISPLAY=DISP, HOME=fake, XDG_CACHE_HOME=fake + "/.cache", XDG_CONFIG_HOME=fake + "/.config", XDG_DATA_HOME=fake + "/.local", XDG_RUNTIME_DIR=run_dir)
        procs.append(subprocess.Popen(["i3", "-c", run_dir + "/i3.conf"], env=denv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        time.sleep(1)
        icd = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
        cenv = dict(denv, VK_ICD_FILENAMES=icd, LP_NUM_THREADS="2", BACKPLANE_GPUI_ASSETS=ASSETS, LANG=locale, LC_ALL=locale,
                    BACKPLANE_GPUI_AUDIT="1", BACKPLANE_GPUI_RECTS="1", BACKPLANE_GPUI_SHOT_DIR=shots)
        log = open(log_path, "w")
        client = subprocess.Popen([CLIENT, "--url", hub.base, "--token-file", TOKEN_FILE, "--script", run_dir + "/script.json"], env=cenv, stdout=log, stderr=subprocess.STDOUT)
        procs.append(client)
        for k, (name, state, button, press) in enumerate(SHOTS):
            end = time.time() + 90
            while time.time() < end and not any(x.get("name") == name for x in metrics(log_path, "shot-ready")):
                assert client.poll() is None, "the client ended before shot " + name
                time.sleep(0.2)
            said = hub_says(hub)
            audit = next((x for x in metrics(log_path, "audit") if x.get("name") == name), {})
            placed = texts(audit.get("frame"))
            drawn = [t for t, _ in placed]
            # the row itself: its sentence (either answer's), and what is drawn beside and just under it
            at = next((b for t, b in placed if any(t.startswith(WORDS[lang][k][0][:12]) for k in ("can", "cannot"))), None)
            row_drawn = [t for t, b in placed if at and at[1] - 6 <= b[1] <= at[1] + 70 and b[0] >= at[0] - 4]
            # a picture of the wrong answer says so in its name: what the client drew is not what hub A says
            right = WORDS[lang][state][0] in row_drawn and said["row"].get("label") == WORDS["en"][state][0]
            f = os.path.join(OUT, "gpui-tools-%s-%s%s%s.png" % (lang, name, SUF, "" if right else "-WRONG"))
            subprocess.run(["import", "-window", "root", f], env=denv, check=False)
            pressed = [x for x in metrics(log_path, "pointer") if x.get("dispatched") and x.get("hit_rect")]
            entry = {"lang": lang, "shot": name, "width": (audit.get("frame") or {}).get("win", [W])[0], "file": f, "pressed": press, "hub": said, "drawn": row_drawn}
            report.append(entry)
            label, note, btn = WORDS[lang][state]
            whole = "\n".join(drawn)
            what = "%s %s" % (lang, name)
            check(what + ": hub A's row is '" + WORDS["en"][state][0] + "' with the one button '" + button + "'",
                  said["row"].get("label") == WORDS["en"][state][0] and [b.get("label") for b in said["row"].get("buttons") or []] == [button] and said["row"].get("sub") is True, json.dumps(said["row"]))
            check(what + ": the second-machine prompt is not offered", said["secondMachinePrompt"] is None, json.dumps(said["secondMachinePrompt"])[:200])
            for part, want in (("label", label), ("note", note), ("button", btn)):
                # a button is one text; a sentence may wrap, and is then its lines in order
                check(what + ": the client draws the " + part + " '" + want + "'", want in drawn or (part != "button" and want.replace(" ", "") in whole.replace(" ", "").replace("\n", "")), json.dumps(entry["drawn"], ensure_ascii=False))
            # nothing cut: each of the row's texts lies whole inside what clips it
            cut = [r.get("s") for r in (audit.get("frame") or {}).get("recs", []) if r.get("k") == "t" and r.get("s") in entry["drawn"] and r.get("mask") and r.get("b")
                   and not (r["b"][0] >= r["mask"][0] - 1 and r["b"][1] >= r["mask"][1] - 1 and r["b"][0] + r["b"][2] <= r["mask"][0] + r["mask"][2] + 1 and r["b"][1] + r["b"][3] <= r["mask"][1] + r["mask"][3] + 1)]
            check(what + ": none of the row's words is cut", not cut, json.dumps(cut, ensure_ascii=False))
            # the window is as wide as asked, and the row's words and button lie inside it
            win = (audit.get("frame") or {}).get("win") or [0, 0]
            out = [t for t, b in placed if t in row_drawn and not (b[0] >= 0 and b[0] + b[2] <= win[0])]
            check(what + ": the window is %d wide and the row is inside it" % W, abs(win[0] - W) <= 2 and len(row_drawn) >= 3 and not out, json.dumps({"win": win, "outside": out}, ensure_ascii=False))
            other = WORDS[lang]["cannot" if state == "can" else "can"][0]
            check(what + ": the other answer's sentence is not drawn", other not in drawn)
            check(what + ": no key, brace or id is drawn", not re.search(r"android\.hub|machine-tools|\{[a-z]+\}", whole) and mid not in whole, mid)
            if lang == "ja":
                left = [t for t in row_drawn if re.search(r"[A-Za-z]", t.replace("Bub", "").replace("hub-b", ""))]
                check(what + ": no English but the names in the row", not left, json.dumps(left, ensure_ascii=False))
            if press:
                check(what + ": the press was a pointer press on the drawn button", len(pressed) == k and pressed[-1].get("id") == "btn:%s:%s" % (press, mid), json.dumps(metrics(log_path, "pointer"))[-300:])
                sent = sum(1 for line in open(log_path, encoding="utf8", errors="replace") if '"rpc_sent":"machines.page.act"' in line)
                entry["machines.page.act sent by the client"] = sent
            open(os.path.join(shots, name + ".done"), "w").close()
            print("shot", f, flush=True)
        try:
            client.wait(20)
        except Exception:
            pass
    finally:
        stop(procs); shutil.rmtree(run_dir, ignore_errors=True); time.sleep(0.5)


work = tempfile.mkdtemp(prefix="bp-presence-tools-", dir=os.environ.get("BP_TMP") or None)
hubbin = os.path.join(work, "hub"); shutil.copy(HUB, hubbin)
rig = subprocess.Popen([sys.executable, "-I", os.path.join(HERE, "states.py"), hubbin, work, "hold", "prompt"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                       env=dict(base_env, PRESENCE_PORT_A=os.environ.get("PRESENCE_PORT_A", "3951"), PRESENCE_PORT_B=os.environ.get("PRESENCE_PORT_B", "3952")))
held = None
try:
    for line in rig.stdout:
        if line.startswith("{"):
            held = json.loads(line); break
        if line.startswith("fail"):
            print("rig:", line.strip(), flush=True)
    assert held, "the rig did not reach the prompt"
    TOKEN_FILE = held["token_file"]
    A = HubAt(held["base"], held["token"])
    q = hello(A).get("secondMachinePrompt") or {}
    check("held: the second-machine prompt is open for hub-b", q.get("label_key") == "prompt.second.machine" and bool(q.get("target_mid")), json.dumps(q)[:300])
    done = rpc(A, "prompt.second_machine.act", {"mid": q.get("target_mid", ""), "action": "allow_tools"}) or {}
    check("the prompt answered Allow: it is gone", done.get("decision") == "allow" and hello(A).get("secondMachinePrompt") is None, json.dumps(done)[:200])
    first = hub_says(A)
    mid = next((b.get("value", "") for b in first["row"].get("buttons") or []), "")
    check("hub A has the row under hub-b before any client opens", bool(mid) and mid == q.get("target_mid"), json.dumps(first)[:300])
    for lang, locale in LANGS:
        # each language starts from the same answer, whatever the one before it left: allowed
        if "cannot" in hub_says(A)["row"].get("label", ""):
            rpc(A, "machines.page.act", {"action": "machine-tools-allow", "value": mid, "fields": {}})
            check(lang + ": hub A put back to allowed before the client opens", "Bub can run" in hub_says(A)["row"].get("label", ""))
        run(lang, locale, A, mid)
finally:
    try:
        rig.stdin.close(); rig.wait(60)
    except Exception:
        rig.kill()
    shutil.rmtree(work, ignore_errors=True)
json.dump(report, open(os.path.join(OUT, "gpui-tools%s.json" % SUF), "w"), indent=1, ensure_ascii=False)
print("%d pictures in %s, %d checks failed" % (len(report), OUT, len(fails)))
sys.exit(1 if fails else 0)
