#!/usr/bin/env python3
"""Real GPUI desktop client screenshots for Milestone 7b against real temp backplane-hub(s)
in a private Xvfb + i3 (en + ja, 1440x900 + 800x600). Nothing of the person's is touched.

Covers:
  1. FOCUS badge count ("1") + bottom padding at 800px for Second-Machine Prompt (before/after Not now)
  2. Live Memory-Conflict "keep which?" card on Bub's Memory tab (before/after Keep)

  gpui-shots.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT
"""
import glob, json, os, shutil, socket, subprocess, sys, tempfile, time

CLIENT, HUB, ASSETS, OUT = [os.path.abspath(a) for a in sys.argv[1:5]]
NEXT_DISP = [int(os.environ.get("DISPLAY_N", "95"))]
ROOT = os.path.expanduser("~/.cache/nab-xvfb/root")
XV = os.environ.get("XVFB") or shutil.which("Xvfb") or ROOT + "/usr/bin/Xvfb"
XLIB = ROOT + "/usr/lib/x86_64-linux-gnu" if XV.startswith(ROOT) else ""
SIZES = [(1440, 900), (800, 600)]
LANGS = [("en", "C.UTF-8"), ("ja", "ja_JP.UTF-8")]
RPC_PY = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "presence", "rpc.py"))
os.makedirs(OUT, exist_ok=True)
base_env = {
    k: v for k, v in os.environ.items()
    if k not in ("DISPLAY", "WAYLAND_DISPLAY", "I3SOCK", "DBUS_SESSION_BUS_ADDRESS",
                 "BACKPLANE_AGENT_OWNER", "LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG")
}


def next_disp():
    n = NEXT_DISP[0]
    NEXT_DISP[0] += 1
    return ":%d" % n


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def stop(procs):
    for p in reversed(procs):
        try:
            p.terminate()
            p.wait(8)
        except Exception:
            try:
                p.kill()
            except Exception:
                pass


def rpc(base_url, tok, method, params):
    for _ in range(30):
        r = subprocess.run(
            [sys.executable, "-I", RPC_PY, base_url, tok, method, json.dumps(params)],
            capture_output=True, text=True,
        )
        if r.returncode == 0 and r.stdout.strip():
            return json.loads(r.stdout.strip())
        time.sleep(0.2)
    raise RuntimeError("rpc %s failed" % method)


def snap(base_url, tok_file, prefix, sizes=SIZES, langs=LANGS):
    out = []
    for (w, h) in sizes:
        for lang, locale in langs:
            run = tempfile.mkdtemp(prefix="pg7b.")
            os.chmod(run, 0o700)
            fake = os.path.join(run, "home")
            os.makedirs(fake + "/.cache")
            procs = []
            try:
                disp = next_disp()
                xenv = dict(base_env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(base_env)
                procs.append(subprocess.Popen(
                    [XV, disp, "-screen", "0", "%dx%dx24" % (w, h), "-nolisten", "tcp",
                     "-xkbdir", "/usr/share/X11/xkb"],
                    env=xenv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                ))
                time.sleep(1.5)
                open(run + "/i3.conf", "w").write(
                    'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\n'
                    'default_border none\nhide_edge_borders both\nipc-socket %s/i3.sock\n' % run
                )
                denv = dict(base_env, DISPLAY=disp, HOME=fake,
                            XDG_CACHE_HOME=fake + "/.cache", XDG_CONFIG_HOME=fake + "/.config",
                            XDG_DATA_HOME=fake + "/.local", XDG_RUNTIME_DIR=run)
                procs.append(subprocess.Popen(
                    ["i3", "-c", run + "/i3.conf"], env=denv,
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                ))
                time.sleep(1.0)
                icd = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json"))
                       or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
                cenv = dict(denv, VK_ICD_FILENAMES=icd, LP_NUM_THREADS="2",
                            BACKPLANE_GPUI_ASSETS=ASSETS, LANG=locale, LC_ALL=locale)
                log = open(os.path.join(OUT, "%s-%s-%d.log" % (prefix, lang, w)), "w")
                procs.append(subprocess.Popen(
                    [CLIENT, "--url", base_url, "--token-file", tok_file],
                    env=cenv, stdout=log, stderr=subprocess.STDOUT,
                ))
                time.sleep(9)
                f = os.path.join(OUT, "%s-%s-%d.png" % (prefix, lang, w))
                for _ in range(5):
                    subprocess.run(["import", "-window", "root", f], env=denv, check=False)
                    if os.path.exists(f) and os.path.getsize(f) > 12000:
                        break
                    time.sleep(2)
                out.append({"state": prefix, "lang": lang, "width": w, "file": f})
                print("shot", f, flush=True)
            finally:
                stop(procs)
                shutil.rmtree(run, ignore_errors=True)
                time.sleep(0.5)
    return out


def main():
    work = tempfile.mkdtemp(prefix="bp-m7b-gpui-", dir=os.environ.get("BP_TMP") or None)
    home_a = os.path.join(work, "hub-a")
    home_b = os.path.join(work, "hub-b")
    os.makedirs(home_a, exist_ok=True)
    os.makedirs(home_b, exist_ok=True)
    port_a, port_b = free_port(), free_port()
    procs = []
    made = []
    try:
        # Seed a real concurrent UberOp memory conflict on Hub A's event log before Hub A starts:
        ops = [
            json.dumps({"$": "UberOp", "uid": "uber", "origin": "local", "n": 1, "stamp": "0000000001.000000.local", "op": json.dumps({"k": "mem", "key": "pcb", "value": "rev A"}), "at": 1700000000}),
            json.dumps({"$": "UberOp", "uid": "uber", "origin": "local", "n": 2, "stamp": "0000000005.000000.local", "op": json.dumps({"k": "mem", "key": "pcb", "value": "rev B desktop", "ctx": "local.1"}), "at": 1700000100}),
            json.dumps({"$": "UberOp", "uid": "uber", "origin": "Laptop", "n": 1, "stamp": "0000000003.000000.Laptop", "op": json.dumps({"k": "mem", "key": "pcb", "value": "rev B laptop", "ctx": "local.1"}), "at": 1700000160}),
        ]
        open(os.path.join(home_a, "events.jsonl"), "w").write("\n".join(ops) + "\n")

        env_a = dict(base_env, BACKPLANE_NO_UPDATE="1", BACKPLANE_NAME="Desktop", BACKPLANE_ORDER_SERVER="http://127.0.0.1:9")
        env_b = dict(base_env, BACKPLANE_NO_UPDATE="1", BACKPLANE_NAME="Laptop", BACKPLANE_ORDER_SERVER="http://127.0.0.1:9")
        procs.append(subprocess.Popen(
            [HUB, "--home", home_a, "--port", str(port_a), "--no-tailscale", "--foreground"],
            env=env_a, stdout=open(os.path.join(OUT, "hub-a.log"), "w"), stderr=subprocess.STDOUT,
        ))
        procs.append(subprocess.Popen(
            [HUB, "--home", home_b, "--port", str(port_b), "--no-tailscale", "--foreground"],
            env=env_b, stdout=open(os.path.join(OUT, "hub-b.log"), "w"), stderr=subprocess.STDOUT,
        ))
        tok_a_file = os.path.join(home_a, "token")
        tok_b_file = os.path.join(home_b, "token")
        for _ in range(120):
            if os.path.exists(tok_a_file) and os.path.exists(tok_b_file):
                break
            time.sleep(0.1)
        tok_a = open(tok_a_file).read().strip()
        tok_b = open(tok_b_file).read().strip()
        url_a = "http://127.0.0.1:%d" % port_a
        url_b = "http://127.0.0.1:%d" % port_b

        rpc(url_a, tok_a, "setting.set", {"key": "onboard.done", "value": "1"})
        rpc(url_a, tok_a, "bots.create", {"name": "Bub", "provider": "claude"})

        # Pair real Hub B ("Laptop") onto Hub A -> FOCUS badge "1" + padded Second-Machine Prompt!
        code_res = rpc(url_b, tok_b, "machines.code", {})
        code = code_res.get("code") or (code_res.get("result") or {}).get("code")
        assert code, "no machines.code: %r" % (code_res,)
        rpc(url_a, tok_a, "machines.pair", {"address": url_b, "code": code})
        req = None
        for _ in range(100):
            rr = rpc(url_b, tok_b, "machines.requests", {})
            reqs = rr.get("requests") or (rr.get("result") or {}).get("requests") or []
            if reqs:
                req = reqs[0]
                break
            time.sleep(0.2)
        assert req, "no machines.requests on Hub B"
        rpc(url_b, tok_b, "machines.approve", {"request": req["id"]})
        prompt_obj = None
        for _ in range(60):
            sm = rpc(url_a, tok_a, "prompt.second_machine.get", {})
            p = sm.get("prompt") or (sm.get("result") or {}).get("prompt")
            if p and p.get("target_mid"):
                prompt_obj = p
                break
            time.sleep(0.2)
        assert prompt_obj and prompt_obj.get("target_mid"), "no second_machine prompt"

        # 1. BEFORE "Not now": FOCUS shows badge "2" (Second-Machine Prompt + Memory Conflict) + clean bottom padding at 800px
        made.extend(snap(url_a, tok_a_file, "gpui-m7b-focus-badge-before", sizes=[(1440, 900), (800, 600)], langs=[("en", "C.UTF-8"), ("ja", "ja_JP.UTF-8")]))

        # 2. AFTER "Not now" (`not_now` -> `skip`): prompt gone, FOCUS shows badge "1" + live Memory-Conflict card!
        rpc(url_a, tok_a, "prompt.second_machine.act", {"mid": prompt_obj["target_mid"], "action": "not_now"})
        mc = rpc(url_a, tok_a, "bot.memory.conflicts", {"uid": "uber"})
        conflicts = mc.get("conflicts") or (mc.get("result") or {}).get("conflicts") or []
        assert len(conflicts) == 1, "expected 1 live memory conflict: %r" % (mc,)
        keep_rn = conflicts[0]["versions"][1]["rn"]
        made.extend(snap(url_a, tok_a_file, "gpui-m7b-mem-conflict-before", sizes=[(1440, 900), (800, 600)], langs=[("en", "C.UTF-8"), ("ja", "ja_JP.UTF-8")]))

        # 3. AFTER "Keep" (`bot.memory.resolve`): conflict card gone, FOCUS returns to calm line!
        rpc(url_a, tok_a, "bot.memory.resolve", {"uid": "uber", "key": "pcb", "keep": keep_rn})
        made.extend(snap(url_a, tok_a_file, "gpui-m7b-after-keep-clean", sizes=[(1440, 900)], langs=[("en", "C.UTF-8")]))
    finally:
        stop(procs)
        shutil.rmtree(work, ignore_errors=True)

    json.dump(made, open(os.path.join(OUT, "gpui-shots.json"), "w"), indent=1)
    print("%d REAL gpui M7b pictures in %s" % (len(made), OUT))


if __name__ == "__main__":
    main()
