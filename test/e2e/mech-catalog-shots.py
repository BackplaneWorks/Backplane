#!/usr/bin/env python3
"""Real screenshots and process checks of the Mech page on a real multi-file SolidCraft project.

An isolated hub (--home under OUT, its own port, --no-tailscale, stand-in agents) and the GPUI client in a private Xvfb + i3, with
the real SolidCraft window embedded. Three projects:
  pnp     a copy of a real project's mech/ (and a few of its build outputs), plus one design whose document.json is broken
  single  one real part
  empty   no CAD files
The script walks the picker, an assembly, a part, a sub-assembly opened from its parent, the broken design, the loading line, the
single-file and the empty project, capturing the whole display at each mark, and after each switch records the SolidCraft
processes (pid, RSS) and the designs open in the window (`document.list` over its control channel).

Usage:
  mech-catalog-shots.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT --src PROJECT [--port N] [--display N] [--solidcraft BIN_DIR]

Outputs: OUT/shots/gpui-<n>-<state>.png, OUT/report.json (processes and open designs per step), OUT/client.log, OUT/hub.log.
The source project is only read (copied); nothing of the person's home is touched.
"""
import argparse, glob, json, os, shutil, signal, socket, subprocess, sys, tempfile, time, urllib.request, zipfile

W, H = 1600, 1000


def find_xvfb():
    for cand in [os.environ.get("XVFB", ""), os.path.expanduser("~/.local/xvfb-root/usr/bin/Xvfb"), shutil.which("Xvfb") or ""]:
        if cand and os.access(cand, os.X_OK):
            root = os.path.dirname(os.path.dirname(os.path.dirname(cand)))
            lib = os.path.join(root, "usr", "lib", "x86_64-linux-gnu")
            return cand, lib if os.path.isdir(lib) else ""
    sys.exit("Xvfb not found")


def solidcraft_procs(home):
    """SolidCraft window programs started by this hub (their control dir is under its home): pid, RSS in MB, argv."""
    out = []
    for d in glob.glob("/proc/[0-9]*"):
        try:
            argv = open(d + "/cmdline", "rb").read().split(b"\0")
            env = open(d + "/environ", "rb").read()
        except OSError:
            continue
        if not argv or not argv[0].endswith(b"/solidcraft") or home.encode() not in env:
            continue
        rss = 0
        for line in open(d + "/status", errors="replace"):
            if line.startswith("VmRSS:"):
                rss = int(line.split()[1]) // 1024
        out.append({"pid": int(d[6:]), "rss_mb": rss, "argv": [a.decode(errors="replace") for a in argv if a][:4]})
    return out


def open_documents(home):
    """`document.list` of each live window, over the control channel the hub opened (port and token files under its home)."""
    res = []
    for tok in glob.glob(os.path.join(home, "solidcraft", "control", "*.token")):
        port = int(os.path.basename(tok).split(".")[0])
        token = open(tok).read().strip()
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=3) as s:
                s.sendall((json.dumps({"id": 1, "method": "engine.execute", "params": {"command": "document.list", "params": {}}, "token": token}) + "\n").encode())
                buf = b""
                while not buf.endswith(b"\n"):
                    chunk = s.recv(65536)
                    if not chunk:
                        break
                    buf += chunk
            r = json.loads(buf or b"{}").get("result") or {}
            docs = r.get("documents") or []
            res.append({"port": port, "documents": [{"name": d.get("name") or d.get("title"), "path": d.get("path"), "active": d.get("active"), "dirty": d.get("dirty")} for d in docs]})
        except Exception as e:  # a token of a program that has ended
            res.append({"port": port, "error": str(e)[:120]})
    return [r for r in res if "error" not in r]


def broken_copy(src, dst, line_hint="links"):
    """A real design with its document.json broken on one line (a comma taken out), as a bad save or merge leaves it."""
    zin = zipfile.ZipFile(src)
    with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as zout:
        for item in zin.infolist():
            data = zin.read(item.filename)
            if item.filename == "document.json":
                text = json.dumps(json.loads(data), indent=1).splitlines()
                i = next((k for k, l in enumerate(text) if line_hint in l and l.rstrip().endswith(",")), len(text) // 3)
                text[i] = text[i].rstrip()[:-1]
                data = "\n".join(text).encode()
            zout.writestr(item, data)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("client_bin"); ap.add_argument("hub_bin"); ap.add_argument("assets_dir"); ap.add_argument("out_dir")
    ap.add_argument("--src", required=True)
    ap.add_argument("--port", type=int, default=3887)
    ap.add_argument("--display", type=int, default=83)
    ap.add_argument("--solidcraft", default=os.path.expanduser("~/.backplane-gpui-fresh/home/solidcraft/0.56.0/bin"))
    ap.add_argument("--keep-projects", action="store_true", help="reuse OUT's project copies")
    ap.add_argument("--primary", default="mech/v2_hd_assembly.sc", help="the copy's .backplane.json mech (\"\" for the catalog's own default)")
    a = ap.parse_args()
    CLIENT, HUB, ASSETS, OUT, SRC = map(os.path.abspath, (a.client_bin, a.hub_bin, a.assets_dir, a.out_dir, a.src))
    DISP = f":{a.display}"
    if os.path.exists(f"/tmp/.X11-unix/X{a.display}"):
        sys.exit(f"display {DISP} is in use")
    P = lambda *x: os.path.join(OUT, *x)
    for log in ("client.log", "hub.log", "xvfb.log", "i3.log", "report.json"):  # a run reads only its own marks
        if os.path.exists(P(log)): os.remove(P(log))
    for d in ("home", "shots", "bin", "fakehome/.cache", "fakehome/.local/share"):
        shutil.rmtree(P(d), ignore_errors=True) if d in ("home", "shots") else None
        os.makedirs(P(d), exist_ok=True)

    # the projects: copies, so the source project is only read
    pnp = P("projects", "industrial_pnp")
    if not (a.keep_projects and os.path.isdir(pnp)):
        shutil.rmtree(P("projects"), ignore_errors=True)
        os.makedirs(pnp)
        subprocess.run(["cp", "-a", "--reflink=auto", os.path.join(SRC, "mech"), pnp], check=True)
        for b in sorted(glob.glob(os.path.join(SRC, "build", "amr_robot", "fixed_k_rack_seating")))[:1]:
            dst = os.path.join(pnp, os.path.relpath(b, SRC)); os.makedirs(os.path.dirname(dst), exist_ok=True)
            subprocess.run(["cp", "-a", "--reflink=auto", b, dst], check=True)
        broken_copy(os.path.join(SRC, "mech", "v2_hd_window_bezel.sc"), os.path.join(pnp, "mech", "v2_hd_window_bezel_merge.sc"))
        # the project's own choice of the file Mech opens on (`.backplane.json` "mech"); the catalog's own default would be the biggest
        # top-level assembly (fd_sys_assembly, 527 instances), more than this machine's free memory allows next to the other lanes

        os.makedirs(P("projects", "single", "mech"))
        shutil.copy(os.path.join(SRC, "mech", "fd_w_hub16.sc"), P("projects", "single", "mech", "fd_w_hub16.sc"))
        os.makedirs(P("projects", "empty"))
        open(P("projects", "empty", "README.md"), "w").write("# Empty\n\nNo mechanical parts yet.\n")

    if a.primary:
        json.dump({"mech": a.primary}, open(os.path.join(pnp, ".backplane.json"), "w"))
    elif os.path.exists(os.path.join(pnp, ".backplane.json")):
        os.remove(os.path.join(pnp, ".backplane.json"))
    for n in ("claude", "codex", "grok", "muse", "opencode", "agy", "pi", "omp"):
        open(P("bin", n), "w").write("#!/bin/sh\nexit 1\n"); os.chmod(P("bin", n), 0o755)
    now = int(time.time())
    seed = []
    for i, (pid, title, root) in enumerate([("p3", "Empty project", P("projects", "empty")), ("p2", "Single part", P("projects", "single")), ("p1", "industrial_pnp", pnp)]):
        seed += [{"$": "ProjectCreated", "id": pid, "title": title, "root": root, "at": now + i * 10},
                 {"$": "ThreadCreated", "id": "t" + pid[1:], "project": pid, "title": f"Mech · {title}", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now + i * 10 + 1}]
    seed += [{"$": "SettingSet", "key": "onboard.done", "value": "1", "at": now + 40}, {"$": "SettingSet", "key": "restart.continue", "value": "off", "at": now + 41}]
    with open(P("home", "events.jsonl"), "w") as fh:
        fh.write("".join(json.dumps(e) + "\n" for e in seed))

    RUN = tempfile.mkdtemp(prefix="mechshots."); os.chmod(RUN, 0o700)
    env = {k: v for k, v in os.environ.items() if k not in ("I3SOCK", "DBUS_SESSION_BUS_ADDRESS", "WAYLAND_DISPLAY", "DISPLAY")}
    env.update(XDG_RUNTIME_DIR=RUN, LC_ALL="C", BACKPLANE_AGENTS=P("bin"), BACKPLANE_NO_UPDATE="1", SHELL="/bin/sh", HOME=P("fakehome"),
               XDG_CACHE_HOME=P("fakehome/.cache"), XDG_CONFIG_HOME=P("fakehome/.config"), XDG_DATA_HOME=P("fakehome/.local/share"),
               BACKPLANE_SOLIDCRAFT=a.solidcraft, PATH=P("bin") + ":" + a.solidcraft + ":" + env.get("PATH", ""))
    procs = []

    def spawn(cmd, log, e=None, cwd=None):
        p = subprocess.Popen(cmd, env=e or env, cwd=cwd, stdout=open(P(log), "ab"), stderr=subprocess.STDOUT, start_new_session=True)
        procs.append(p); return p

    def cleanup(*_):
        for p in reversed(procs):
            try: os.killpg(p.pid, signal.SIGTERM)
            except Exception: pass
        shutil.rmtree(RUN, ignore_errors=True)
    signal.signal(signal.SIGTERM, lambda *_: (cleanup(), sys.exit(1)))
    report = {"steps": [], "src": SRC}
    try:
        spawn([HUB, "--home", P("home"), "--port", str(a.port), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], "hub.log", cwd=pnp)
        for _ in range(160):
            try: urllib.request.urlopen(f"http://127.0.0.1:{a.port}/hello", timeout=1); break
            except Exception: time.sleep(0.25)
        XV, XLIB = find_xvfb()
        spawn([XV, DISP, "-screen", "0", f"{W}x{H}x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], "xvfb.log", dict(env, LD_LIBRARY_PATH=XLIB) if XLIB else env)
        time.sleep(1.5)
        open(P("i3.conf"), "w").write(f"font pango:monospace 8\nnew_window none\nfor_window [class=\".*\"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket {RUN}/i3.sock\n")
        denv = dict(env, DISPLAY=DISP)
        spawn(["i3", "-c", P("i3.conf")], "i3.log", denv); time.sleep(1.0)
        vk = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
        cenv = dict(denv, VK_ICD_FILENAMES=vk, LP_NUM_THREADS="4", BACKPLANE_GPUI_ASSETS=ASSETS, BACKPLANE_GPUI_RECTS="1")
        part = lambda rel: {"action": ["mech-part", rel]}
        report_sc = lambda tag: {"solidcraft": {"report": True, "tag": tag}}
        steps = [
            {"select": 0}, {"wait": 4000}, {"viewshow": ["mech", ""]}, {"wait": 700},
            {"mark": "gpui-6-loading"}, {"wait": 1800}, {"mark": "gpui-6a-loading"}, {"wait": 3000},
            {"solidcraft": {"wait_ready": 180000, "min_painted": 5, "tag": "ready"}}, {"wait": 45000}, report_sc("assembly"),
            {"mark": "gpui-2-assembly"}, {"wait": 3000},
            {"click": "pane-tool:mech:mech-picker"}, {"wait": 1500}, {"mark": "gpui-1-picker"}, {"wait": 2500},
            {"pointer": "mech-group-Exports"}, {"wait": 1200}, {"mark": "gpui-1b-picker-exports-open"}, {"wait": 2500},
            {"click": "pane-tool:mech:mech-picker"}, {"wait": 800},
            {"pointer": "mech-refs"}, {"wait": 1200}, {"mark": "gpui-4a-referenced"}, {"wait": 2500}, {"pointer": "mech-refs"}, {"wait": 800},
            part("mech/v2_hd_head.sc"), {"wait": 250}, {"mark": "gpui-6b-opening"}, {"wait": 30000}, report_sc("sub"), {"mark": "gpui-4-subassembly"}, {"wait": 2500},
            part("mech/v2_hd_backplate.sc"), {"wait": 20000}, report_sc("part"), {"mark": "gpui-3-part"}, {"wait": 2500},
            part("mech/v2_hd_window_bezel_merge.sc"), {"wait": 12000}, report_sc("broken"), {"mark": "gpui-5-broken"}, {"wait": 2500},
            {"pointer": "mech-back"}, {"wait": 15000}, {"mark": "gpui-5b-back"}, {"wait": 2500},
            report_sc("after"),
            {"select": 1}, {"wait": 4000}, {"viewshow": ["mech", ""]}, {"wait": 25000}, {"mark": "gpui-8-single"}, {"wait": 2500},
            {"select": 2}, {"wait": 2500}, {"viewshow": ["mech", ""]}, {"wait": 4000}, {"mark": "gpui-7-empty"}, {"wait": 2500},
            {"mark": "done"}, {"wait": 1000},
        ]
        json.dump(steps, open(P("script.json"), "w"))
        client = spawn([CLIENT, "--url", f"http://127.0.0.1:{a.port}", "--token-file", P("home", "token"), "--script", P("script.json"), "--exit-after", "900"], "client.log", cenv)

        seen_metrics, at = [], [0]
        def metrics():
            # read on from where the last look stopped (the log grows by megabytes of drawn rectangles)
            if not os.path.isfile(P("client.log")): return seen_metrics
            with open(P("client.log"), "rb") as fh:
                fh.seek(at[0]); chunk = fh.read()
            end = chunk.rfind(b"\n") + 1; at[0] += end
            for l in chunk[:end].decode(errors="replace").splitlines():
                if "GPUI_METRIC " in l:
                    try: seen_metrics.append(json.loads(l.split("GPUI_METRIC ", 1)[1]))
                    except ValueError: pass
            return seen_metrics
        seen = set()
        deadline = time.time() + 900
        while time.time() < deadline and client.poll() is None:
            for m in metrics():
                name = m.get("name") if m.get("event") == "mark" else None
                if not name or name in seen: continue
                seen.add(name)
                if name == "done": deadline = 0; break
                time.sleep(0.15)
                out = P("shots", name + ".png")
                subprocess.run(["import", "-window", "root", out], env=denv, check=False, timeout=20)
                sc = [x for x in metrics() if x.get("event") == "solidcraft"]
                step = {"shot": out, "at": round(time.time(), 1), "solidcraft": solidcraft_procs(P("home")), "open": open_documents(P("home")),
                        "pane": {k: sc[-1].get(k) for k in ("tag", "state", "pid", "gen", "file", "hub_file")} if sc else None}
                report["steps"].append(step)
                print(name, "procs=", [(p["pid"], p["rss_mb"]) for p in step["solidcraft"]], "docs=", [len(o["documents"]) for o in step["open"]], flush=True)
            time.sleep(0.4)
        report["solidcraft_reports"] = [x for x in metrics() if x.get("event") == "solidcraft"]
        pids = {p["pid"] for s in report["steps"] for p in s["solidcraft"]}
        report["distinct_solidcraft_pids"] = sorted(pids)
        report["max_open_documents"] = max([len(o["documents"]) for s in report["steps"] for o in s["open"]] or [0])
    finally:
        json.dump(report, open(P("report.json"), "w"), indent=1)
        cleanup()
        time.sleep(2)
        report["after_cleanup"] = solidcraft_procs(P("home"))
        json.dump(report, open(P("report.json"), "w"), indent=1)
        print("distinct SolidCraft pids:", report.get("distinct_solidcraft_pids"), "max open designs:", report.get("max_open_documents"), "left after cleanup:", report["after_cleanup"])


if __name__ == "__main__":
    main()
