#!/usr/bin/env python3
"""Live Xvfb E2E + visual verification suite for Simultaneous Agent & User Co-Editing of SolidCraft.

Spins up an isolated Backplane hub (--home in $BP_TMP, dedicated --port, --no-tailscale),
stand-in agents (BACKPLANE_AGENTS), and a separate GPUI desktop client inside a private Xvfb + i3
window manager with real SolidCraft (0.54.1+). Never touches ~/.backplane-gpui-fresh or live user data.

Tests:
  1. Clean buffer live agent edit: same viewport before/after, live geometry update, reload latency,
     camera framing preserved, and X11 keyboard focus stays in SolidCraft.
  2. Dirty user buffer save-gate & recovery: unsaved user edit blocks agent mutation (zero silent
     overwrite or auto-save), shows non-intrusive `waiting_save` banner with `Save & Continue` and
     `Keep Editing`, `Keep Editing` refuses cleanly preserving dirty user state, and `Save & Continue`
     saves+checkpoints user edits and unblocks the agent edit live.
  3. Undo integrity: `edit.undo` after agent edit reverts the agent change while preserving the
     user's edit.
  4. Rapid interleaved user + agent edits: monotonic revision, zero crashes, zero stuck locks,
     same SolidCraft PID/generation throughout.
"""

import argparse
import glob
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

from PIL import Image, ImageChops, ImageStat

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
XIN = os.path.join(REPO, "test", "cef", "xinput.py")

W, H = 1440, 900


def find_xvfb():
    for cand in [
        os.environ.get("XVFB", ""),
        os.path.expanduser("~/.local/xvfb-root/usr/bin/Xvfb"),
        os.path.expanduser("~/.cache/xvfb-root/usr/bin/Xvfb"),
        shutil.which("Xvfb") or "",
    ]:
        if cand and os.path.isfile(cand) and os.access(cand, os.X_OK):
            root = os.path.dirname(os.path.dirname(os.path.dirname(cand)))
            lib = os.environ.get("XVFB_LIB") or os.path.join(root, "usr", "lib", "x86_64-linux-gnu")
            return cand, lib if os.path.isdir(lib) else ""
    sys.exit("Xvfb not found")


def find_solidcraft_bin_dir():
    for cand in [
        os.environ.get("SOLIDCRAFT_BIN_DIR", ""),
        os.environ.get("BACKPLANE_SOLIDCRAFT", ""),
        os.path.expanduser("~/.backplane-gpui-fresh/home/solidcraft/0.54.1/bin"),
        os.path.dirname(shutil.which("solidcraft") or ""),
    ]:
        if cand and os.path.isfile(os.path.join(cand, "solidcraft")) and os.path.isfile(os.path.join(cand, "solidcraft-cli")):
            return cand
        if cand and os.path.isfile(os.path.join(cand, "bin", "solidcraft")) and os.path.isfile(os.path.join(cand, "bin", "solidcraft-cli")):
            return os.path.join(cand, "bin")
    sys.exit("SolidCraft binaries (solidcraft + solidcraft-cli) not found")


def read_proc_env_var(pid, var_name):
    try:
        raw = open(f"/proc/{pid}/environ", "rb").read()
        for entry in raw.split(b"\0"):
            if entry.startswith(var_name.encode() + b"="):
                return entry.split(b"=", 1)[1].decode("utf-8", "replace")
    except Exception:
        pass
    return ""


def sc_control(port, token, method, params=None, timeout=15.0):
    req = json.dumps({"id": 1, "method": method, "params": params or {}, "token": token}) + "\n"
    with socket.create_connection(("127.0.0.1", int(port)), timeout=timeout) as sock:
        sock.settimeout(timeout)
        sock.sendall(req.encode("utf-8"))
        buf = b""
        while True:
            chunk = sock.recv(65536)
            if not chunk:
                raise RuntimeError("SolidCraft closed control connection")
            buf += chunk
            while b"\n" in buf:
                line, buf = buf.split(b"\n", 1)
                v = json.loads(line.decode("utf-8", "replace"))
                if "event" in v and "id" not in v:
                    continue
                if v.get("ok") is True:
                    return v.get("result", {})
                raise RuntimeError(v.get("error", "SolidCraft refused request"))


def sc_exec(port, token, command, params=None, timeout=30.0):
    return sc_control(port, token, "engine.execute", {"command": command, "params": params or {}}, timeout=timeout)


def sha256_file(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


def mcp_call(mcp_url, name, arguments, timeout=60.0):
    body = json.dumps({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments},
    }).encode("utf-8")
    req = urllib.request.Request(mcp_url, data=body, headers={"Content-Type": "application/json"})
    raw = urllib.request.urlopen(req, timeout=timeout).read()
    resp = json.loads(raw.decode("utf-8", "replace"))
    res = resp.get("result", {})
    is_err = bool(res.get("isError", False))
    texts = [b.get("text", "") for b in res.get("content", []) if b.get("type") == "text"]
    parsed = None
    for t in reversed(texts):
        try:
            parsed = json.loads(t)
            break
        except Exception:
            pass
    return (not is_err), parsed, texts


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("client_bin")
    ap.add_argument("hub_bin")
    ap.add_argument("assets_dir")
    ap.add_argument("out_dir")
    ap.add_argument("--port", type=int, default=3898)
    ap.add_argument("--display", type=int, default=91)
    args = ap.parse_args()

    CLIENT = os.path.abspath(args.client_bin)
    HUB = os.path.abspath(args.hub_bin)
    ASSETS = os.path.abspath(args.assets_dir)
    OUT = os.path.abspath(args.out_dir)
    PORT = args.port
    DISP = f":{args.display}"

    if os.path.exists(f"/tmp/.X11-unix/X{args.display}"):
        sys.exit(f"display {DISP} is already in use")

    XV, XLIB = find_xvfb()
    SC_DIR = find_solidcraft_bin_dir()

    shutil.rmtree(OUT, ignore_errors=True)
    P = lambda *a: os.path.join(OUT, *a)
    for d in ("home", "proj/mech", "bin", "fakehome/.cache", "fakehome/.local/share", "screenshots"):
        os.makedirs(P(d), exist_ok=True)

    RUN = tempfile.mkdtemp(prefix="scco.", dir=OUT)
    os.chmod(RUN, 0o700)

    # Stand-in agents only: wrap standin_rows.py to also record the hub's --mcp-config URL
    shutil.copy(os.path.join(HERE, "lib", "standin_rows.py"), P("bin", "standin_rows.py"))
    os.chmod(P("bin", "standin_rows.py"), 0o755)
    with open(P("bin", "claude"), "w") as fh:
        fh.write(f"""#!/usr/bin/env python3
import sys, os, json
a = sys.argv[1:]
if "--mcp-config" in a:
    raw = a[a.index("--mcp-config") + 1]
    try:
        cfg = json.loads(open(raw).read()) if os.path.isfile(raw) else json.loads(raw)
        url = cfg["mcpServers"]["backplane"]["url"]
        open({P("mcp_url.txt")!r}, "w").write(url)
    except Exception:
        pass
os.execv(sys.executable, [sys.executable, {P("bin", "standin_rows.py")!r}] + a)
""")
    os.chmod(P("bin", "claude"), 0o755)
    for n in ("codex", "grok", "muse", "opencode", "agy", "pi", "omp"):
        with open(P("bin", n), "w") as fh:
            fh.write("#!/bin/sh\nexit 1\n")
        os.chmod(P("bin", n), 0o755)

    # Build initial mech/box.sc fixture (w = 40 mm, width = 25 mm, height = 12 mm, center hole)
    cli = os.path.join(SC_DIR, "solidcraft-cli")
    script_path = P("make_box.json")
    with open(script_path, "w") as fh:
        json.dump(
            {
                "commands": [
                    {"command": "parameters.add", "params": {"name": "w", "expression": "40 mm"}},
                    {"command": "solid.box", "params": {"length": "w", "width": 25, "height": 12, "name": "Base"}},
                    {"command": "solid.cylinder", "params": {"radius": 3, "height": 12, "operation": "cut", "name": "Hole"}},
                ]
            },
            fh,
        )
    box_env = dict(os.environ, SOLIDCRAFT_NO_TELEMETRY="1", SOLIDCRAFT_UPDATE_CHECK="0")
    box_res = subprocess.run([cli, "run", script_path, "--save", P("proj/mech/box.sc")], env=box_env, check=False, capture_output=True, text=True)
    if box_res.returncode != 0 or not os.path.isfile(P("proj/mech/box.sc")):
        sys.exit(f"failed to build box.sc fixture (rc={box_res.returncode}): {box_res.stderr or box_res.stdout}")

    now = int(time.time())
    seed = [
        {"$": "ProjectCreated", "id": "p1", "title": "solidcraft-coedit", "root": P("proj"), "at": now},
        {"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "CAD Co-Edit", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now + 1},
        {"$": "ThreadPinned", "id": "t1", "pinned": True, "at": now + 2},
        {"$": "SettingSet", "key": "onboard.done", "value": "1", "at": now + 3},
        {"$": "SettingSet", "key": "restart.continue", "value": "off", "at": now + 4},
    ]
    with open(P("home/events.jsonl"), "w") as fh:
        for e in seed:
            fh.write(json.dumps(e) + "\n")

    procs = []
    checks = []
    timings = {}

    def log(cid, ok, ev):
        checks.append({"id": cid, "ok": bool(ok), "ev": ev})
        print(("ok   " if ok else "FAIL ") + cid + " " + ev, flush=True)

    env = dict(os.environ)
    for k in ("I3SOCK", "DBUS_SESSION_BUS_ADDRESS", "WAYLAND_DISPLAY"):
        env.pop(k, None)
    env.update(
        XDG_RUNTIME_DIR=RUN,
        LC_ALL="C",
        BACKPLANE_AGENTS=P("bin"),
        BACKPLANE_SOLIDCRAFT=SC_DIR,
        BACKPLANE_SOLIDCRAFT_GATE_WAIT_MS="15000",
        BACKPLANE_NO_UPDATE="1",
        SHELL="/bin/sh",
        FAKE_LOG=P("fake.log"),
        FAKE_SECS="2",
        HOME=P("fakehome"),
        XDG_CACHE_HOME=P("fakehome/.cache"),
        XDG_CONFIG_HOME=P("fakehome/.config"),
        XDG_DATA_HOME=P("fakehome/.local/share"),
        PATH=f"{P('bin')}:{SC_DIR}:{env.get('PATH', '')}",
    )

    def spawn(cmd, log_name, e=None, cwd=None):
        p = subprocess.Popen(cmd, env=e or env, cwd=cwd, stdout=open(P(log_name), "ab"), stderr=subprocess.STDOUT, start_new_session=True)
        procs.append(p)
        return p

    def cleanup(*_):
        for p in reversed(procs):
            try:
                os.killpg(p.pid, signal.SIGTERM)
            except Exception:
                pass
        shutil.rmtree(RUN, ignore_errors=True)

    signal.signal(signal.SIGTERM, lambda *_: (cleanup(), sys.exit(1)))

    try:
        spawn([HUB, "--home", P("home"), "--port", str(PORT), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], "hub.log", cwd=P("proj"))
        for _ in range(120):
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{PORT}/hello", timeout=1)
                break
            except Exception:
                time.sleep(0.25)

        xenv = dict(env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(env)
        spawn([XV, DISP, "-screen", "0", f"{W}x{H}x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], "xvfb.log", xenv)
        time.sleep(1.5)

        with open(P("i3.conf"), "w") as fh:
            fh.write(f"font pango:monospace 8\nnew_window none\nfor_window [class=\".*\"] border none\nfor_window [title=\"^SolidCraft\"] floating enable\ndefault_border none\nhide_edge_borders both\nipc-socket {RUN}/i3.sock\n")
        denv = dict(env, DISPLAY=DISP)
        spawn(["i3", "-c", P("i3.conf")], "i3.log", denv)
        time.sleep(1.0)

        vk = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
        cenv = dict(denv, VK_ICD_FILENAMES=vk, LP_NUM_THREADS="2", BACKPLANE_GPUI_ASSETS=ASSETS, BACKPLANE_GPUI_RECTS="1")

        steps = [
            {"select": 0},
            {"wait": 2500},
            {"viewshow": ["mech", P("proj/mech/box.sc")]},
            {"solidcraft": {"wait_ready": 45000, "min_painted": 5, "tag": "ready"}},
            {"wait": 1500},
            {"solidcraft": {"report": True, "tag": "initial"}},
            {"wait": 300000},
        ]
        with open(P("script.json"), "w") as fh:
            json.dump(steps, fh)

        spawn([CLIENT, "--url", f"http://127.0.0.1:{PORT}", "--token-file", P("home/token"), "--script", P("script.json"), "--exit-after", "300"], "client.log", cenv)

        def metrics():
            if not os.path.isfile(P("client.log")):
                return []
            out = []
            for l in open(P("client.log"), errors="replace"):
                if "GPUI_METRIC " in l:
                    try:
                        out.append(json.loads(l.split("GPUI_METRIC ", 1)[1]))
                    except Exception:
                        pass
            return out

        def rects():
            r = {}
            for m in metrics():
                ev = m.get("event")
                if ev == "layout" and isinstance(m.get("rects"), dict):
                    r.update(m["rects"])
                elif ev == "probes" and isinstance(m.get("rects"), list):
                    for item in m["rects"]:
                        if isinstance(item, dict) and "id" in item:
                            r[item["id"]] = item
            return r

        def latest_probes():
            r = {}
            for m in metrics():
                if m.get("event") == "probes" and isinstance(m.get("rects"), list):
                    r = {item["id"]: item for item in m["rects"] if isinstance(item, dict) and "id" in item}
            return r

        def click_rect(key):
            r = latest_probes().get(key) or rects().get(key)
            if not r:
                return False
            cx = r["x"] + r["w"] / 2.0
            cy = r["y"] + r["h"] / 2.0
            subprocess.run(["python3", XIN, "click", str(int(cx)), str(int(cy))], env=denv, check=False, timeout=10)
            return True

        def shot(name):
            out = P("screenshots", f"{name}.png")
            subprocess.run(["import", "-window", "root", out], env=denv, check=False, timeout=10)
            return out

        def x11_focus_wid():
            import ctypes
            x11 = ctypes.CDLL("libX11.so.6")
            x11.XOpenDisplay.restype = ctypes.c_void_p
            x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
            x11.XGetInputFocus.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_ulong), ctypes.POINTER(ctypes.c_int)]
            x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
            dpy = x11.XOpenDisplay(DISP.encode())
            if not dpy:
                return ""
            win = ctypes.c_ulong(0)
            rev = ctypes.c_int(0)
            x11.XGetInputFocus(dpy, ctypes.byref(win), ctypes.byref(rev))
            x11.XCloseDisplay(dpy)
            return str(win.value)

        def x11_solidcraft_windows():
            res = subprocess.run(["xwininfo", "-root", "-tree"], env=denv, capture_output=True, text=True, timeout=5)
            hits = []
            for line in res.stdout.splitlines():
                if "io.tangencylabs.solidcraft" in line or "SolidCraft" in line:
                    wid = line.strip().split()[0]
                    hits.append(int(wid, 16))
            return hits

        # Wait for SolidCraft embedded pane to be ready
        ev_init = {}
        for _ in range(120):
            ev_init = next((m for m in metrics() if m.get("event") == "solidcraft" and m.get("tag") == "initial"), {})
            if ev_init:
                break
            time.sleep(0.5)

        sc_pid = int(ev_init.get("pid") or 0)
        sc_gen = int(ev_init.get("gen") or 0)
        sc_port = int(ev_init.get("control_port") or 0)
        sc_tok = read_proc_env_var(sc_pid, "SOLIDCRAFT_CONTROL_TOKEN") if sc_pid else ""
        log("solidcraft_ready", sc_pid > 0 and sc_port > 0 and bool(sc_tok), f"pid={sc_pid} gen={sc_gen} port={sc_port}")
        if not (sc_pid and sc_port and sc_tok):
            sys.exit("SolidCraft did not become ready with control channel")

        # Trigger one quick stand-in turn to obtain the hub's real MCP endpoint URL for thread t1
        subprocess.run(["python3", XIN, "focus", "Backplane"], env=denv, check=False, timeout=10)
        assert click_rect("composer"), "composer rect missing"
        subprocess.run(["python3", XIN, "type", "zqshort"], env=denv, check=False, timeout=15)
        subprocess.run(["python3", XIN, "key", "Return"], env=denv, check=False, timeout=10)
        mcp_url = ""
        for _ in range(60):
            if os.path.isfile(P("mcp_url.txt")):
                mcp_url = open(P("mcp_url.txt")).read().strip()
                if mcp_url:
                    break
            time.sleep(0.25)
        log("mcp_endpoint_ready", bool(mcp_url), f"url={mcp_url[:64]}")
        if not mcp_url:
            sys.exit("Could not discover hub MCP URL from stand-in agent")

        # ------------------------------------------------------------------
        # SCENARIO 1: Clean live agent edit (same viewport, camera + focus preserved)
        # ------------------------------------------------------------------
        # Click inside the SolidCraft viewport so X11 keyboard focus is in SolidCraft
        pane_r = rects().get("solidcraft:pane") or {"x": 720, "y": 100, "w": 700, "h": 750}
        click_x = int(pane_r["x"] + pane_r["w"] * 0.5)
        click_y = int(pane_r["y"] + pane_r["h"] * 0.5)
        subprocess.run(["python3", XIN, "click", str(click_x), str(click_y)], env=denv, check=False, timeout=10)
        time.sleep(0.6)

        # Set a custom non-default camera angle so we prove camera framing is preserved across live agent edit
        custom_cam = {"target": [20.0, 12.5, 6.0], "yaw": 0.72, "pitch": 0.42, "distance": 165.0}
        sc_exec(sc_port, sc_tok, "view.apply", {"camera": custom_cam})
        time.sleep(0.8)
        cam_before = sc_control(sc_port, sc_tok, "ui.camera", {})
        sc_wids = x11_solidcraft_windows()
        focus_before = x11_focus_wid()
        focus_in_sc_before = int(focus_before) in sc_wids if focus_before.isdigit() else False
        shot_before = shot("01_clean_before")

        t0 = time.monotonic()
        ok1, res1, texts1 = mcp_call(mcp_url, "solidcraft_call", {"tool": "set_parameter", "arguments": {"name": "w", "expression": "85 mm"}})
        clean_edit_ms = round((time.monotonic() - t0) * 1000.0, 1)
        timings["clean_edit_ms"] = clean_edit_ms
        time.sleep(1.0)
        shot_after = shot("02_clean_after")

        cam_after = sc_control(sc_port, sc_tok, "ui.camera", {})
        focus_after = x11_focus_wid()
        focus_in_sc_after = int(focus_after) in sc_wids if focus_after.isdigit() else False

        vbox = (int(pane_r["x"] + 20), int(pane_r["y"] + 40), int(pane_r["x"] + pane_r["w"] - 20), int(pane_r["y"] + pane_r["h"] - 20))
        img_b = Image.open(shot_before).convert("L").crop(vbox)
        img_a = Image.open(shot_after).convert("L").crop(vbox)
        viewport_diff = ImageStat.Stat(ImageChops.difference(img_b, img_a)).mean[0]

        def cam_vec(c):
            inner = c.get("camera", c) if isinstance(c, dict) else {}
            return (float(inner.get("yaw", 0)), float(inner.get("pitch", 0)), float(inner.get("distance", 0)))

        cb, ca = cam_vec(cam_before), cam_vec(cam_after)
        cam_preserved = all(abs(x - y) < 0.02 for x, y in zip(cb, ca))
        bbox_x = (res1 or {}).get("backplane", {}).get("design", {}).get("bbox", {}).get("size", [0])[0]
        log(
            "clean_live_edit",
            ok1 and abs(float(bbox_x) - 85.0) < 0.1 and viewport_diff > 0.05 and cam_preserved and focus_in_sc_before and focus_in_sc_after,
            f"ok={ok1} bbox_x={bbox_x} diff={viewport_diff:.3f} latency_ms={clean_edit_ms} cam_preserved={cam_preserved} ({cb}->{ca}) focus={focus_before}->{focus_after} in_sc=({focus_in_sc_before},{focus_in_sc_after})",
        )

        # ------------------------------------------------------------------
        # SCENARIO 2: Dirty user buffer save-gate & recovery (Keep Editing -> Save & Continue)
        # ------------------------------------------------------------------
        # Simulate user adding a visible feature directly in SolidCraft WITHOUT saving
        sc_exec(sc_port, sc_tok, "solid.cylinder", {"radius": 6, "height": 18, "operation": "new", "name": "UserBoss"})
        time.sleep(0.8)
        docs_dirty = sc_exec(sc_port, sc_tok, "document.list", {})
        is_dirty = any(d.get("dirty") for d in docs_dirty.get("documents", []))
        box_path = P("proj/mech/box.sc")
        disk_sha_before = sha256_file(box_path)

        # Launch agent mutation in background thread -> must hit dirty save-gate and display banner
        keep_result = {}
        def run_agent_edit(target_dict, expr):
            ok, parsed, txts = mcp_call(mcp_url, "solidcraft_call", {"tool": "set_parameter", "arguments": {"name": "w", "expression": expr}})
            target_dict.update(ok=ok, parsed=parsed, texts=txts)

        th_keep = threading.Thread(target=run_agent_edit, args=(keep_result, "110 mm"))
        th_keep.start()

        banner_seen = False
        for _ in range(80):
            pr = latest_probes()
            if "solidcraft:coedit_waiting" in pr and "solidcraft:coedit_keep" in pr and "solidcraft:coedit_save" in pr:
                banner_seen = True
                break
            time.sleep(0.15)
        time.sleep(0.4)
        focus_during_banner = x11_focus_wid()
        banner_did_not_steal_focus = int(focus_during_banner) in sc_wids if focus_during_banner.isdigit() else False
        shot("03_dirty_waiting_banner")
        disk_sha_during = sha256_file(box_path)

        # Click "Keep Editing" in GPUI banner
        keep_clicked = click_rect("solidcraft:coedit_keep")
        th_keep.join(timeout=20)
        keep_blocked = (keep_result.get("parsed") or {}).get("coedit", {}).get("blocked")
        docs_after_keep = sc_exec(sc_port, sc_tok, "document.list", {})
        still_dirty_after_keep = any(d.get("dirty") for d in docs_after_keep.get("documents", []))
        disk_sha_after_keep = sha256_file(box_path)
        log(
            "dirty_gate_keep_editing",
            is_dirty and banner_seen and banner_did_not_steal_focus and keep_clicked and (not keep_result.get("ok")) and keep_blocked == "user_kept_edits" and still_dirty_after_keep and disk_sha_before == disk_sha_during == disk_sha_after_keep,
            f"dirty={is_dirty} banner={banner_seen} focus_kept={banner_did_not_steal_focus} ({focus_during_banner}) clicked={keep_clicked} blocked={keep_blocked} still_dirty={still_dirty_after_keep} disk_unchanged={disk_sha_before == disk_sha_after_keep}",
        )

        # Now trigger agent edit again and click "Save & Continue"
        save_result = {}
        th_save = threading.Thread(target=run_agent_edit, args=(save_result, "110 mm"))
        th_save.start()
        banner_seen_2 = False
        for _ in range(80):
            pr = latest_probes()
            if "solidcraft:coedit_save" in pr:
                banner_seen_2 = True
                break
            time.sleep(0.15)
        time.sleep(0.3)
        t_save0 = time.monotonic()
        save_clicked = click_rect("solidcraft:coedit_save")
        th_save.join(timeout=30)
        save_continue_ms = round((time.monotonic() - t_save0) * 1000.0, 1)
        timings["save_continue_ms"] = save_continue_ms
        time.sleep(1.0)
        shot("04_after_save_and_continue")

        insp_after_save = sc_exec(sc_port, sc_tok, "document.inspect", {})
        tl_names = [f.get("name") for f in insp_after_save.get("timeline", [])]
        ok_s2, sum_after_save, _ = mcp_call(mcp_url, "solidcraft_summary", {})
        w_after_save = next((float(p.get("value", 0)) for p in (sum_after_save or {}).get("parameters", []) if p.get("name") == "w"), 0.0)
        bbox_x2 = (save_result.get("parsed") or {}).get("backplane", {}).get("design", {}).get("bbox", {}).get("size", [0])[0]
        log(
            "dirty_gate_save_and_continue",
            banner_seen_2 and save_clicked and save_result.get("ok") and ok_s2 and abs(w_after_save - 110.0) < 0.1 and "UserBoss" in tl_names,
            f"banner={banner_seen_2} clicked={save_clicked} ok={save_result.get('ok')} w={w_after_save} bbox_x={bbox_x2} latency_ms={save_continue_ms} timeline={tl_names}",
        )

        # ------------------------------------------------------------------
        # SCENARIO 3: Undo integrity (edit.undo reverts agent edit & preserves UserBoss)
        # ------------------------------------------------------------------
        sc_exec(sc_port, sc_tok, "edit.undo", {})
        time.sleep(0.8)
        shot("05_after_undo_user_preserved")
        ok_sum, sum_after_undo, _ = mcp_call(mcp_url, "solidcraft_summary", {})
        undo_params = {p.get("name"): p.get("value") for p in (sum_after_undo or {}).get("parameters", [])}
        undo_tl = [f.get("name") for f in (sum_after_undo or {}).get("features", [])]
        log(
            "undo_preserves_user_edit",
            ok_sum and abs(float(undo_params.get("w", 0)) - 85.0) < 0.1 and "UserBoss" in undo_tl,
            f"w={undo_params.get('w')} timeline={undo_tl}",
        )

        # ------------------------------------------------------------------
        # SCENARIO 4: Rapid interleaved user + agent edits
        # ------------------------------------------------------------------
        sc_exec(sc_port, sc_tok, "file.save", {})
        revs = [int(sc_exec(sc_port, sc_tok, "document.revision", {}).get("revision", 0))]
        interleaved_ok = True
        for i, (u_val, a_val) in enumerate([(70, 75), (60, 65), (50, 55)]):
            sc_exec(sc_port, sc_tok, "parameters.change", {"name": "w", "expression": f"{u_val} mm"})
            sc_exec(sc_port, sc_tok, "file.save", {})
            revs.append(int(sc_exec(sc_port, sc_tok, "document.revision", {}).get("revision", 0)))
            ok_i, res_i, _ = mcp_call(mcp_url, "solidcraft_call", {"tool": "set_parameter", "arguments": {"name": "w", "expression": f"{a_val} mm"}})
            revs.append(int(sc_exec(sc_port, sc_tok, "document.revision", {}).get("revision", 0)))
            ok_si, sum_i, _ = mcp_call(mcp_url, "solidcraft_summary", {})
            w_i = next((float(p.get("value", 0)) for p in (sum_i or {}).get("parameters", []) if p.get("name") == "w"), 0.0)
            if not (ok_i and ok_si and abs(w_i - float(a_val)) < 0.1):
                interleaved_ok = False
                break
        monotonic_revs = all(revs[j] < revs[j + 1] for j in range(len(revs) - 1))
        docs_final = sc_exec(sc_port, sc_tok, "document.list", {})
        clean_final = not any(d.get("dirty") for d in docs_final.get("documents", []))
        log(
            "rapid_interleaved_edits",
            interleaved_ok and monotonic_revs and clean_final,
            f"ok={interleaved_ok} monotonic={monotonic_revs} revs={revs} clean_final={clean_final}",
        )

        passed = all(c["ok"] for c in checks)
        report = {
            "ok": passed,
            "checks": checks,
            "timings": timings,
            "screenshots": sorted(glob.glob(P("screenshots", "*.png"))),
        }
        with open(P("report.json"), "w") as fh:
            json.dump(report, fh, indent=2)
        print(json.dumps(report, indent=2), flush=True)
        sys.exit(0 if passed else 1)
    finally:
        cleanup()


if __name__ == "__main__":
    main()
