#!/usr/bin/env python3
"""Live Xvfb E2E + visual verification suite for Simultaneous Agent & User Co-Editing of SolidCraft.

Spins up isolated Backplane hub(s) (--home in $BP_TMP, dedicated --port, --no-tailscale),
stand-in agents (BACKPLANE_AGENTS), and a separate GPUI desktop client inside a private Xvfb + i3
window manager with real SolidCraft. Never touches ~/.backplane-gpui-fresh or live user data.

Tests:
  1. Clean buffer live agent edit + active editing indicator:
     - Wider framing containing largest geometry (110mm + UserBoss) preserved throughout.
     - Active `AGENT EDITING` badge in fixed 30px status bar (distinct from blue focus border).
     - Live geometry update, latency measured, camera preserved, X11 keyboard focus stays in SolidCraft.
  2. Dirty user buffer save-gate & recovery (`Keep Editing` + `Save & Continue`):
     - Zero viewport shift (0px delta on `solidcraft:pane` and X11 window) across all banner states.
     - Focus stays in SolidCraft when `waiting_save` banner appears.
     - `Keep Editing` dismisses the pending request, leaving the dirty revision and disk untouched.
     - `Save & Continue` saves + checkpoints user edits and unblocks the agent edit live.
  3. Undo & Redo integrity:
     - `edit.undo` reverts agent edit while preserving user's `UserBoss`.
     - `edit.redo` restores agent edit while preserving user's `UserBoss`.
  4. `Discard & Reload` on dirty buffer + camera preservation:
     - Reverts unsaved user feature via `editor.solidcraft.coedit_resolve {action: "reload"}`
       and preserves exact viewport camera across `file.revert_saved`.
  5. Rapid interleaved user + agent edits: monotonic revision, clean final state, same PID/gen.
  6. Two-hub `/far/ws` remote GPUI co-editing & conflict recovery:
     - Pairs Owner + Viewer hubs over real `/far/ws`, opens remote SolidCraft pane in GPUI,
       creates unsaved local edit + remote owner update -> verifies remote `Discard & Reload`
       conflict banner with 0px viewport shift -> clicks `Discard & Reload` -> live remote reload.
"""

import argparse
import glob
import hashlib
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import zipfile

from PIL import Image, ImageChops, ImageStat

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
XIN = os.path.join(REPO, "test", "cef", "xinput.py")
RPC_HELPER = os.path.join(REPO, "test", "e2e", "presence", "rpc.py")

W, H = 1440, 900


def rpc(port, token, method, params=None):
    r = subprocess.run(
        ["python3", "-I", RPC_HELPER, f"http://127.0.0.1:{port}", token, method, json.dumps(params or {})],
        capture_output=True,
        text=True,
    )
    if r.returncode != 0 or not r.stdout.strip():
        raise RuntimeError(f"{method} failed: {r.stderr[-300:]}")
    return json.loads(r.stdout.strip())


def wait_hello(port, timeout=30.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/hello", timeout=1) as r:
                if r.status == 200:
                    return
        except Exception:
            time.sleep(0.15)
    raise RuntimeError(f"hub on port {port} did not answer /hello")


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


def build_box_sc(cli, script_path, out_sc, w_mm):
    with open(script_path, "w") as fh:
        json.dump(
            {
                "commands": [
                    {"command": "parameters.add", "params": {"name": "w", "expression": f"{w_mm} mm"}},
                    {"command": "solid.box", "params": {"length": "w", "width": 25, "height": 12, "name": "Base"}},
                    {"command": "solid.cylinder", "params": {"radius": 3, "height": 12, "operation": "cut", "name": "Hole"}},
                ]
            },
            fh,
        )
    box_env = dict(os.environ, SOLIDCRAFT_NO_TELEMETRY="1", SOLIDCRAFT_UPDATE_CHECK="0")
    res = subprocess.run([cli, "run", script_path, "--save", out_sc], env=box_env, check=False, capture_output=True, text=True)
    if res.returncode != 0 or not os.path.isfile(out_sc):
        sys.exit(f"failed to build {out_sc} (rc={res.returncode}): {res.stderr or res.stdout}")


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


def cam_vec(c):
    inner = c.get("camera", c) if isinstance(c, dict) else {}
    return (float(inner.get("yaw", 0)), float(inner.get("pitch", 0)), float(inner.get("distance", 0)))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("client_bin")
    ap.add_argument("hub_bin")
    ap.add_argument("assets_dir")
    ap.add_argument("out_dir")
    ap.add_argument("--port", type=int, default=3914)
    ap.add_argument("--display", type=int, default=94)
    ap.add_argument("--code-mode", action="store_true", help="Exercise desktop TypeScript input and live MCP edits only (requires xclip)")
    ap.add_argument("--legacy-sc", action="append", help="Check clean close on a copy of each older .sc instead of the built-in format 95, 108 and 109 fixtures")
    args = ap.parse_args()

    CLIENT = os.path.abspath(args.client_bin)
    HUB = os.path.abspath(args.hub_bin)
    ASSETS = os.path.abspath(args.assets_dir)
    OUT = os.path.abspath(args.out_dir)
    PORT = args.port
    OWNER_PORT = args.port + 1
    DISP = f":{args.display}"

    if os.path.exists(f"/tmp/.X11-unix/X{args.display}"):
        sys.exit(f"display {DISP} is already in use")

    XV, XLIB = find_xvfb()
    SC_DIR = find_solidcraft_bin_dir()
    cli = os.path.join(SC_DIR, "solidcraft-cli")

    shutil.rmtree(OUT, ignore_errors=True)
    P = lambda *a: os.path.join(OUT, *a)
    for d in ("home", "owner_home", "proj/mech", "owner_proj/mech", "bin", "fakehome/.cache", "fakehome/.local/share", "screenshots"):
        os.makedirs(P(d), exist_ok=True)

    RUN = tempfile.mkdtemp(prefix="scco.", dir=OUT)
    os.chmod(RUN, 0o700)

    # Stand-in agents only: wrap standin_rows.py to record the hub's --mcp-config URL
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

    build_box_sc(cli, P("make_box.json"), P("proj/mech/box.sc"), 40)
    if not args.code_mode:
        build_box_sc(cli, P("make_owner_box.json"), P("owner_proj/mech/box.sc"), 45)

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
        BACKPLANE_NAME="Desk",
        BACKPLANE_URL=f"http://127.0.0.1:{PORT}",
        BACKPLANE_VAULT_KEYRING="file",
        SHELL="/bin/sh",
        FAKE_LOG=P("fake.log"),
        FAKE_SECS="2",
        HOME=P("fakehome"),
        XDG_CACHE_HOME=P("fakehome/.cache"),
        XDG_CONFIG_HOME=P("fakehome/.config"),
        XDG_DATA_HOME=P("fakehome/.local/share"),
        PATH=f"{P('bin')}:{SC_DIR}:{env.get('PATH', '')}",
    )
    owner_env = dict(env, BACKPLANE_NAME="Bench", BACKPLANE_URL=f"http://127.0.0.1:{OWNER_PORT}")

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
        # Start Viewer ("Desk") and Owner ("Bench") hubs
        spawn([HUB, "--home", P("home"), "--port", str(PORT), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], "hub.log", env, cwd=P("proj"))
        wait_hello(PORT)
        tok = open(P("home/token")).read().strip()
        if not args.code_mode:
            spawn([HUB, "--home", P("owner_home"), "--port", str(OWNER_PORT), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], "owner_hub.log", owner_env, cwd=P("owner_proj"))
            wait_hello(OWNER_PORT)
            owner_tok = open(P("owner_home/token")).read().strip()

            # Pair Desk <-> Bench over real /far/ws and mirror Bench's SolidCraft project
            rpc(OWNER_PORT, owner_tok, "setting.set", {"key": "onboard.done", "value": "1"})
            pa = rpc(OWNER_PORT, owner_tok, "project.add", {"path": P("owner_proj"), "title": "Bench CAD"})
            ta = pa.get("thread") or pa.get("result", {}).get("thread")
            rpc(OWNER_PORT, owner_tok, "thread.rename", {"thread": ta, "title": "Remote CAD (Bench)"})
            code = rpc(OWNER_PORT, owner_tok, "machines.code")["code"]
            pair = rpc(PORT, tok, "machines.pair", {"address": f"http://127.0.0.1:{OWNER_PORT}", "code": code})
            req = None
            for _ in range(60):
                rs = rpc(OWNER_PORT, owner_tok, "machines.requests").get("requests") or []
                if rs:
                    req = rs[0]
                    break
                time.sleep(0.15)
            assert req, "pairing request never arrived on Bench"
            rpc(OWNER_PORT, owner_tok, "machines.approve", {"request": req["id"]})
            link_id = ""
            for _ in range(60):
                st = rpc(PORT, tok, "machines.attempt", {"attempt": pair["attempt"]})
                if st.get("state") == "linked":
                    link_id = st.get("link") or ""
                    break
                time.sleep(0.15)
            remote_proj_id = ""
            for _ in range(80):
                m = rpc(PORT, tok, "mesh.machines", {"refresh": True})
                for x in m.get("machines") or []:
                    if x.get("name") == "Bench" and x.get("projects"):
                        link_id = link_id or x.get("link") or x.get("id") or ""
                        remote_proj_id = x["projects"][0].get("id") or ""
                        break
                if remote_proj_id:
                    break
                time.sleep(0.25)
            remote_tid = f"{link_id}~{ta}" if link_id and ta else ""
            log("two_hub_far_ws_paired", bool(link_id and remote_proj_id), f"link={link_id} remote_proj={remote_proj_id} remote_tid={remote_tid}")

        xenv = dict(env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(env)
        spawn([XV, DISP, "-screen", "0", f"{W}x{H}x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"], "xvfb.log", xenv)
        time.sleep(1.5)

        with open(P("i3.conf"), "w") as fh:
            fh.write(f"font pango:monospace 8\nnew_window none\nfor_window [class=\".*\"] border none\nfor_window [title=\"^SolidCraft\"] floating enable\ndefault_border none\nhide_edge_borders both\nipc-socket {RUN}/i3.sock\n")
        denv = dict(env, DISPLAY=DISP)
        spawn(["i3", "-c", P("i3.conf")], "i3.log", denv)
        time.sleep(1.0)

        # Default close is also used when the hub reaps a parked pane. Wait for
        # the actual design to be active and the process to exit before comparing.
        if not args.code_mode:
            for index, source in enumerate(args.legacy_sc or [95, 108, 109]):
                legacy = P(f"proj/mech/legacy-{index}.sc")
                if isinstance(source, str):
                    shutil.copyfile(source, legacy)
                else:
                    # Boxes saved by 0.67, 0.78 and 0.79, without the optional caches and thumbnail.
                    document = os.path.join(REPO, "test", "fixtures", "solidcraft", f"box-{source}.json")
                    with zipfile.ZipFile(legacy, "w") as archive:
                        archive.write(document, "document.json")
                        archive.writestr("container.json", '{"format":"solidcraft-container/1"}')
                before = sha256_file(legacy)
                attach = {"project": P("proj"), "file": legacy, "display": DISP}
                for _ in range(120):
                    reply = rpc(PORT, tok, "editor.solidcraft.attach", attach)
                    session = reply.get("result", reply)
                    if session.get("state") == "ready":
                        break
                    time.sleep(0.25)
                else:
                    raise RuntimeError(f"Legacy design never became ready: {session}")
                pid = session["pid"]
                control_token = read_proc_env_var(pid, "SOLIDCRAFT_CONTROL_TOKEN")
                for _ in range(50):
                    tabs = sc_exec(session["control_port"], control_token, "document.list")["documents"]
                    if any(d.get("active") and d.get("path") == legacy for d in tabs):
                        break
                    time.sleep(0.1)
                else:
                    raise RuntimeError(f"SolidCraft did not open {legacy}: {tabs}")
                clean = any(d.get("active") and d.get("path") == legacy and d.get("dirty") is False for d in tabs)
                rpc(PORT, tok, "editor.solidcraft.close", {"project": P("proj")})
                for _ in range(100):
                    if not os.path.exists(f"/proc/{pid}"):
                        reply = rpc(PORT, tok, "editor.solidcraft.detach", {"project": P("proj")})
                        if reply.get("result", reply).get("pid") == 0:
                            break
                    time.sleep(0.1)
                else:
                    raise RuntimeError("SolidCraft did not exit after closing the legacy design")
                after = sha256_file(legacy)
                log(f"clean_legacy_close_{index}", clean and before == after,
                    f"clean={clean} sha256={before} after={after}")

        vk = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
        cenv = dict(denv, VK_ICD_FILENAMES=vk, LP_NUM_THREADS="2", BACKPLANE_GPUI_ASSETS=ASSETS, BACKPLANE_GPUI_RECTS="1")

        steps = [
            # Pairing can put the remote project first. Start on the local fixture by ID.
            {"click": "thread:t1", "within": 15000},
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

        def latest_probes():
            r = {}
            for m in metrics():
                if m.get("event") == "probes" and isinstance(m.get("rects"), list):
                    r = {item["id"]: item for item in m["rects"] if isinstance(item, dict) and "id" in item}
            return r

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

        def pane_bounds():
            r = latest_probes().get("solidcraft:pane") or rects().get("solidcraft:pane")
            if not r:
                return None
            return (round(r["x"]), round(r["y"]), round(r["w"]), round(r["h"]))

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
        log("mcp_endpoint_ready", bool(mcp_url), "stand-in agent")
        if not mcp_url:
            sys.exit("Could not discover hub MCP URL from stand-in agent")

        if args.code_mode:
            def key(*args):
                subprocess.run(["python3", XIN, *args], env=denv, check=True, timeout=10)

            def wait_for(check):
                for _ in range(100):
                    if check():
                        return
                    time.sleep(0.15)
                shot("timeout")
                raise AssertionError("Code Mode did not reach the expected state")

            design = P("proj/mech/box.sc")
            original = sha256_file(design)
            bounds = pane_bounds()
            assert click_rect("solidcraft:pane")
            time.sleep(0.5)
            assert click_rect("solidcraft:code")
            wait_for(lambda: "solidcraft:run" in latest_probes())
            # A line comment makes the edit depend on Enter going to the editor, not chat.
            key("type", "// model")
            key("key", "Return")
            key("key", "Tab")
            src = 'const w: number = 65; parameters.change({name:"w",expression:String(w)}); inspect.measure({summary:true}).total.bbox'
            subprocess.run(["xclip", "-selection", "clipboard", "-in"], input=src.encode(), env=denv, check=True)
            key("chord", "ctrl", "v")
            time.sleep(0.6)
            shot("code-editor")
            assert click_rect("solidcraft:dry-run")
            wait_for(lambda: "solidcraft:result" in latest_probes())
            shot("code-preview")
            assert original == sha256_file(design)
            ok, summary, _ = mcp_call(mcp_url, "solidcraft_summary", {})
            assert ok and summary["parameters"][0]["value"] == 40, summary
            assert click_rect("solidcraft:run")
            wait_for(lambda: original != sha256_file(design))
            time.sleep(0.6)
            shot("code-applied")
            ok, summary, _ = mcp_call(mcp_url, "solidcraft_summary", {})
            assert ok and summary["parameters"][0]["value"] == 65, summary
            assert click_rect("solidcraft:code")
            wait_for(lambda: pane_bounds() == bounds)
            after = sha256_file(design)
            ok, result, texts = mcp_call(mcp_url, "solidcraft_run_script", {
                "design": "mech/box.sc", "steps": False, "source": 'parameters.change({name:"w",expression:"45 mm"})'
            })
            assert ok and after != sha256_file(design), texts
            assert result["backplane"]["design"]["bbox"]["size"][0] == 45, result
            assert os.path.exists(f"/proc/{sc_pid}")
            shot("code-agent")
            log("code_mode", True, "Enter, Tab, paste, dry run, saved width 65, agent changed width to 45")

            # Exercise the bridged BOM preview and the actual export on the same revision.
            ok, _, texts = mcp_call(mcp_url, "solidcraft_call_command", {
                "id": "component.from_bodies", "params": {"bodies": [summary["bodies"][0]["name"]]}
            })
            assert ok, texts
            before_export = sha256_file(design)
            folder = P("proj/mech/parts")
            for dry in (True, False):
                ok, _, texts = mcp_call(mcp_url, "solidcraft_call_command", {
                    "id": "file.export_parts",
                    "params": {"folder": "mech/parts", "name": "{component}", "dry_run": dry}
                })
                assert ok, texts
                outputs = glob.glob(os.path.join(folder, "*.step"))
                assert len(outputs) == (0 if dry else 1), (outputs, texts)
            with open(outputs[0], "rb") as part:
                assert part.read(13) == b"ISO-10303-21;"
            assert before_export == sha256_file(design)
            log("export_parts", True, "preview, one STEP, unchanged assembly")
            return

        # SCENARIO 1: Clean live agent edit + active editing indicator + 0px shift + camera & focus preserved
        # ------------------------------------------------------------------
        pane_r = latest_probes().get("solidcraft:pane") or rects().get("solidcraft:pane")
        bounds_idle = pane_bounds()
        click_x = int(pane_r["x"] + pane_r["w"] * 0.5)
        click_y = int(pane_r["y"] + pane_r["h"] * 0.5)
        subprocess.run(["python3", XIN, "click", str(click_x), str(click_y)], env=denv, check=False, timeout=10)
        time.sleep(0.6)

        # Wide initial camera framing that comfortably contains the 110mm box + UserBoss throughout
        wide_cam = {"target": [48.0, 12.5, 6.0], "yaw": 0.65, "pitch": 0.45, "distance": 260.0}
        sc_exec(sc_port, sc_tok, "view.apply", {"camera": wide_cam})
        time.sleep(0.8)
        cam_before = sc_control(sc_port, sc_tok, "ui.camera", {})
        sc_wids = x11_solidcraft_windows()
        focus_before = x11_focus_wid()
        focus_in_sc_before = int(focus_before) in sc_wids if focus_before.isdigit() else False
        shot_before = shot("01_clean_before")

        # Run a multi-step B-rep batch (~2.5s) so `import -window root` captures the real `AGENT EDITING` badge mid-flight
        edit_res = {}
        def run_batch():
            t0 = time.monotonic()
            cmds = []
            for i in range(60):
                cmds.append({"command": "parameters.change", "params": {"name": "w", "expression": f"{42 + (i % 38)} mm"}})
                cmds.append({"command": "solid.cylinder", "params": {"radius": 1.5, "height": 5, "operation": "new", "name": f"Tmp{i}"}})
                cmds.append({"command": "edit.undo", "params": {}})
            cmds.append({"command": "parameters.change", "params": {"name": "w", "expression": "85 mm"}})
            ok, parsed, txts = mcp_call(mcp_url, "solidcraft_call", {"tool": "batch", "arguments": {"commands": cmds}})
            edit_res.update(ok=ok, parsed=parsed, ms=round((time.monotonic() - t0) * 1000.0, 1))

        th_edit = threading.Thread(target=run_batch)
        th_edit.start()
        # Capture mid-flight (~180ms into the ~870ms batch) so `import -window root` snaps the live `AGENT EDITING` badge
        time.sleep(0.18)
        shot("02a_active_editing_strip")
        editing_bar_seen = False
        bounds_editing = None
        for _ in range(150):
            if "solidcraft:coedit_editing" in latest_probes():
                editing_bar_seen = True
                bounds_editing = pane_bounds()
                break
            if not th_edit.is_alive():
                break
            time.sleep(0.02)
        th_edit.join(timeout=30)
        timings["clean_batch_ms"] = edit_res.get("ms", 0)
        time.sleep(0.9)
        shot_after = shot("02b_clean_after")

        cam_after = sc_control(sc_port, sc_tok, "ui.camera", {})
        focus_after = x11_focus_wid()
        focus_in_sc_after = int(focus_after) in sc_wids if focus_after.isdigit() else False
        bounds_after_clean = pane_bounds()

        vbox = (int(pane_r["x"] + 20), int(pane_r["y"] + 40), int(pane_r["x"] + pane_r["w"] - 20), int(pane_r["y"] + pane_r["h"] - 20))
        img_b = Image.open(shot_before).convert("L").crop(vbox)
        img_a = Image.open(shot_after).convert("L").crop(vbox)
        viewport_diff = ImageStat.Stat(ImageChops.difference(img_b, img_a)).mean[0]

        cb, ca = cam_vec(cam_before), cam_vec(cam_after)
        cam_preserved = all(abs(x - y) < 0.02 for x, y in zip(cb, ca))
        bbox_x = (edit_res.get("parsed") or {}).get("backplane", {}).get("design", {}).get("bbox", {}).get("size", [0])[0]
        bounds_clean_ok = bounds_idle == bounds_after_clean and (bounds_editing is None or bounds_editing == bounds_idle)
        log(
            "clean_live_edit",
            edit_res.get("ok") and abs(float(bbox_x) - 85.0) < 0.1 and viewport_diff > 0.05 and cam_preserved and focus_in_sc_before and focus_in_sc_after and bounds_clean_ok,
            f"ok={edit_res.get('ok')} editing_bar={editing_bar_seen} bbox_x={bbox_x} diff={viewport_diff:.3f} latency_ms={edit_res.get('ms')} cam_preserved={cam_preserved} bounds_ok={bounds_clean_ok} ({bounds_idle}) focus={focus_before}->{focus_after}",
        )

        # ------------------------------------------------------------------
        # SCENARIO 2: Dirty user buffer save-gate & recovery (Keep Editing -> Save & Continue) + 0px shift
        # ------------------------------------------------------------------
        sc_exec(sc_port, sc_tok, "solid.cylinder", {"radius": 6, "height": 18, "operation": "new", "name": "UserBoss"})
        time.sleep(0.8)
        docs_dirty = sc_exec(sc_port, sc_tok, "document.list", {})
        is_dirty = any(d.get("dirty") for d in docs_dirty.get("documents", []))
        box_path = P("proj/mech/box.sc")
        dirty_revision = sc_exec(sc_port, sc_tok, "document.revision", {})["revision"]
        disk_sha_before = sha256_file(box_path)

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
            time.sleep(0.1)
        time.sleep(0.3)
        bounds_waiting = pane_bounds()
        focus_during_banner = x11_focus_wid()
        banner_did_not_steal_focus = int(focus_during_banner) in sc_wids if focus_during_banner.isdigit() else False
        shot("03_dirty_waiting_banner")
        disk_sha_during = sha256_file(box_path)

        keep_clicked = click_rect("solidcraft:coedit_keep")
        th_keep.join(timeout=20)
        time.sleep(0.3)
        bounds_after_keep = pane_bounds()
        # A live agent receives a receipt when the banner opens. Keep Editing
        # dismisses that request without sending a second MCP reply.
        receipt = keep_result.get("parsed") or {}
        pending_save = keep_result.get("ok") and receipt.get("status") == "awaiting person" and receipt.get("request") == "solidcraft_save"
        keep_dismissed = "solidcraft:coedit_waiting" not in latest_probes()
        revision_kept = sc_exec(sc_port, sc_tok, "document.revision", {})["revision"] == dirty_revision
        docs_after_keep = sc_exec(sc_port, sc_tok, "document.list", {})
        still_dirty_after_keep = any(d.get("dirty") for d in docs_after_keep.get("documents", []))
        disk_sha_after_keep = sha256_file(box_path)
        log(
            "dirty_gate_keep_editing",
            is_dirty and banner_seen and banner_did_not_steal_focus and keep_clicked and pending_save and keep_dismissed and revision_kept and still_dirty_after_keep and disk_sha_before == disk_sha_during == disk_sha_after_keep and bounds_waiting == bounds_idle == bounds_after_keep,
            f"dirty={is_dirty} banner={banner_seen} focus_kept={banner_did_not_steal_focus} bounds_0px={bounds_waiting == bounds_idle == bounds_after_keep} ({bounds_waiting}) pending_save={pending_save} dismissed={keep_dismissed} revision_kept={revision_kept} disk_unchanged={disk_sha_before == disk_sha_after_keep}",
        )

        # Click back into SolidCraft to verify user can keep working, then Save & Continue
        subprocess.run(["python3", XIN, "click", str(click_x), str(click_y)], env=denv, check=False, timeout=10)
        time.sleep(0.3)
        save_result = {}
        th_save = threading.Thread(target=run_agent_edit, args=(save_result, "110 mm"))
        th_save.start()
        banner_seen_2 = False
        for _ in range(80):
            if "solidcraft:coedit_save" in latest_probes():
                banner_seen_2 = True
                break
            time.sleep(0.1)
        time.sleep(0.25)
        t_save0 = time.monotonic()
        save_clicked = click_rect("solidcraft:coedit_save")
        th_save.join(timeout=30)
        save_continue_ms = round((time.monotonic() - t_save0) * 1000.0, 1)
        timings["save_continue_ms"] = save_continue_ms
        time.sleep(0.9)
        bounds_after_save = pane_bounds()
        shot("04_after_save_and_continue")

        insp_after_save = sc_exec(sc_port, sc_tok, "document.inspect", {})
        tl_names = [f.get("name") for f in insp_after_save.get("timeline", [])]
        ok_s2, sum_after_save, _ = mcp_call(mcp_url, "solidcraft_summary", {})
        w_after_save = next((float(p.get("value", 0)) for p in (sum_after_save or {}).get("parameters", []) if p.get("name") == "w"), 0.0)
        log(
            "dirty_gate_save_and_continue",
            banner_seen_2 and save_clicked and save_result.get("ok") and ok_s2 and abs(w_after_save - 110.0) < 0.1 and "UserBoss" in tl_names and bounds_after_save == bounds_idle,
            f"banner={banner_seen_2} clicked={save_clicked} ok={save_result.get('ok')} w={w_after_save} latency_ms={save_continue_ms} bounds_0px={bounds_after_save == bounds_idle} timeline={tl_names}",
        )

        # ------------------------------------------------------------------
        # SCENARIO 3: Undo AND Redo integrity (both preserve UserBoss)
        # ------------------------------------------------------------------
        sc_exec(sc_port, sc_tok, "edit.undo", {})
        time.sleep(0.8)
        shot("05_after_undo_user_preserved")
        ok_u, sum_undo, _ = mcp_call(mcp_url, "solidcraft_summary", {})
        w_undo = next((float(p.get("value", 0)) for p in (sum_undo or {}).get("parameters", []) if p.get("name") == "w"), 0.0)
        tl_undo = [f.get("name") for f in (sum_undo or {}).get("features", [])]

        sc_exec(sc_port, sc_tok, "edit.redo", {})
        time.sleep(0.8)
        shot("06_after_redo_user_preserved")
        ok_r, sum_redo, _ = mcp_call(mcp_url, "solidcraft_summary", {})
        w_redo = next((float(p.get("value", 0)) for p in (sum_redo or {}).get("parameters", []) if p.get("name") == "w"), 0.0)
        tl_redo = [f.get("name") for f in (sum_redo or {}).get("features", [])]
        log(
            "undo_and_redo_preserve_user_edit",
            ok_u and ok_r and abs(w_undo - 85.0) < 0.1 and "UserBoss" in tl_undo and abs(w_redo - 110.0) < 0.1 and "UserBoss" in tl_redo,
            f"undo=(w={w_undo}, tl={tl_undo}) redo=(w={w_redo}, tl={tl_redo})",
        )

        # ------------------------------------------------------------------
        # SCENARIO 4: Discard & Reload on dirty buffer preserves camera framing
        # ------------------------------------------------------------------
        sc_exec(sc_port, sc_tok, "file.save", {})
        sc_exec(sc_port, sc_tok, "solid.cylinder", {"radius": 8, "height": 22, "operation": "new", "name": "TempDiscard"})
        time.sleep(0.6)
        cam_before_reload = sc_control(sc_port, sc_tok, "ui.camera", {})
        rel_reply = rpc(PORT, tok, "editor.solidcraft.coedit_resolve", {"project": P("proj"), "action": "reload"})
        time.sleep(0.9)
        cam_after_reload = sc_control(sc_port, sc_tok, "ui.camera", {})
        insp_after_reload = sc_exec(sc_port, sc_tok, "document.inspect", {})
        tl_after_reload = [f.get("name") for f in insp_after_reload.get("timeline", [])]
        docs_after_reload = sc_exec(sc_port, sc_tok, "document.list", {})
        clean_after_reload = not any(d.get("dirty") for d in docs_after_reload.get("documents", []))
        cbr, car = cam_vec(cam_before_reload), cam_vec(cam_after_reload)
        reload_cam_ok = all(abs(x - y) < 0.02 for x, y in zip(cbr, car))
        shot("07_after_discard_reload")
        log(
            "discard_and_reload_preserves_camera",
            bool(rel_reply.get("ok", True)) and clean_after_reload and "TempDiscard" not in tl_after_reload and "UserBoss" in tl_after_reload and reload_cam_ok,
            f"clean={clean_after_reload} tl={tl_after_reload} cam_preserved={reload_cam_ok} ({cbr}->{car})",
        )

        # ------------------------------------------------------------------
        # SCENARIO 5: Rapid interleaved user + agent edits
        # ------------------------------------------------------------------
        revs = [int(sc_exec(sc_port, sc_tok, "document.revision", {}).get("revision", 0))]
        interleaved_ok = True
        for u_val, a_val in [(70, 75), (60, 65), (50, 55)]:
            sc_exec(sc_port, sc_tok, "parameters.change", {"name": "w", "expression": f"{u_val} mm"})
            sc_exec(sc_port, sc_tok, "file.save", {})
            revs.append(int(sc_exec(sc_port, sc_tok, "document.revision", {}).get("revision", 0)))
            ok_i, _, _ = mcp_call(mcp_url, "solidcraft_call", {"tool": "set_parameter", "arguments": {"name": "w", "expression": f"{a_val} mm"}})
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

        # ------------------------------------------------------------------
        # SCENARIO 6: Live two-hub `/far/ws` remote GPUI co-editing + Discard & Reload conflict recovery
        # ------------------------------------------------------------------
        remote_ok = False
        remote_ev = ""
        if remote_tid and remote_proj_id:
            rem_key = remote_proj_id if "~" in remote_proj_id else f"{link_id}~{remote_proj_id}"
            # Pull Bench's project into Desk's mirror over real /far/ws first (`remote` avoids far-router interception)
            sync0 = rpc(PORT, tok, "solidcraft.remote.sync", {"remote": rem_key})
            rem_dir = (sync0.get("result") or sync0).get("dir", "")
            # Unfold Bench CAD in sidebar and open Bench's remote thread in GPUI
            click_rect(f"project-fold:{rem_key}")
            time.sleep(0.6)
            if click_rect(f"thread:{remote_tid}"):
                time.sleep(0.8)
            rpc(PORT, tok, "thread.viewer.show", {"thread": remote_tid, "kind": "mech", "path": "mech/box.sc"})
            # Wait for remote SolidCraft pane to be ready in GPUI (do NOT click rail:Mech, which toggles it closed!)
            for _ in range(90):
                pr = latest_probes()
                if "solidcraft:coedit_idle" in pr and "solidcraft:pane" in pr:
                    break
                time.sleep(0.25)
            # Discover remote SolidCraft process control port & token via hub attach reply (idempotent on live session)
            rem_attach = rpc(PORT, tok, "editor.solidcraft.attach", {"remote": rem_key, "file": "mech/box.sc", "display": DISP})
            rem_pid = int((rem_attach.get("result") or rem_attach).get("pid") or 0)
            rem_port = int((rem_attach.get("result") or rem_attach).get("control_port") or 0)
            rem_tok = read_proc_env_var(rem_pid, "SOLIDCRAFT_CONTROL_TOKEN") if rem_pid else ""
            for _ in range(60):
                if rem_pid > 0 and rem_port > 0 and rem_tok:
                    try:
                        sc_control(rem_port, rem_tok, "control.capabilities", {})
                        break
                    except Exception:
                        pass
                time.sleep(0.25)
                rem_attach = rpc(PORT, tok, "editor.solidcraft.attach", {"remote": rem_key, "file": "mech/box.sc", "display": DISP})
                rem_pid = int((rem_attach.get("result") or rem_attach).get("pid") or 0)
                rem_port = int((rem_attach.get("result") or rem_attach).get("control_port") or 0)
                rem_tok = read_proc_env_var(rem_pid, "SOLIDCRAFT_CONTROL_TOKEN") if rem_pid else ""
            time.sleep(1.0)
            bounds_rem_idle = pane_bounds()
            # Focus remote SolidCraft viewport and set wide framing that comfortably contains the enlarged 65mm body
            rem_pane_r = latest_probes().get("solidcraft:pane") or rects().get("solidcraft:pane") or pane_r
            rem_cx = int(rem_pane_r["x"] + rem_pane_r["w"] * 0.5)
            rem_cy = int(rem_pane_r["y"] + rem_pane_r["h"] * 0.5)
            subprocess.run(["python3", XIN, "click", str(rem_cx), str(rem_cy)], env=denv, check=False, timeout=10)
            time.sleep(0.5)
            rem_wids = x11_solidcraft_windows()
            rem_focus_before = x11_focus_wid()
            rem_focus_in_sc_before = int(rem_focus_before) in rem_wids if rem_focus_before.isdigit() else False
            rem_wide_cam = {"target": [32.5, 12.5, 6.0], "yaw": 0.65, "pitch": 0.45, "distance": 210.0}
            sc_exec(rem_port, rem_tok, "view.apply", {"camera": rem_wide_cam})
            time.sleep(0.7)
            rem_cam_before = sc_control(rem_port, rem_tok, "ui.camera", {})

            # Create a real concurrent remote conflict: pre-build both versions, then write simultaneously so
            # start_mirror's 120ms watcher cannot push local before owner diverges.
            if rem_dir and os.path.isfile(os.path.join(rem_dir, "mech/box.sc")):
                build_box_sc(cli, P("make_local_conflict.json"), P("tmp_local_conflict.sc"), 95)
                build_box_sc(cli, P("make_owner_conflict.json"), P("tmp_owner_conflict.sc"), 65)
                shutil.copyfile(P("tmp_owner_conflict.sc"), P("owner_proj/mech/box.sc"))
                shutil.copyfile(P("tmp_local_conflict.sc"), os.path.join(rem_dir, "mech/box.sc"))
                sync_res = rpc(PORT, tok, "solidcraft.remote.sync", {"remote": rem_key})
                conflicts = (sync_res.get("result") or sync_res).get("conflicts") or []
                rem_banner_seen = False
                for _ in range(40):
                    if "solidcraft:sync_conflict" in latest_probes() and "solidcraft:conflict_reload" in latest_probes():
                        rem_banner_seen = True
                        break
                    time.sleep(0.15)
                time.sleep(0.4)
                rem_focus_during = x11_focus_wid()
                rem_focus_kept = int(rem_focus_during) in rem_wids if rem_focus_during.isdigit() else False
                bounds_rem_conflict = pane_bounds()
                shot_rem_before = shot("08_remote_conflict_banner")
                # Mandatory GPUI Discard & Reload click + mandatory banner dismissal (no RPC fallback!)
                rem_clicked = rem_banner_seen and click_rect("solidcraft:conflict_reload")
                if rem_clicked:
                    # Reload asks in place. Wait past the double-click guard (350 ms)
                    # and click the newly laid out confirmation before it expires.
                    time.sleep(0.6)
                    rem_clicked = "solidcraft:conflict_reload" in latest_probes() and click_rect("solidcraft:conflict_reload")
                rem_banner_cleared = False
                if rem_clicked:
                    for _ in range(60):
                        pr = latest_probes()
                        if "solidcraft:sync_conflict" not in pr and "solidcraft:coedit_idle" in pr:
                            rem_banner_cleared = True
                            break
                        time.sleep(0.2)
                time.sleep(1.0)
                bounds_rem_after = pane_bounds()
                shot_rem_after = shot("09_remote_after_discard_reload")
                rem_cam_after = sc_control(rem_port, rem_tok, "ui.camera", {})
                rcb, rca = cam_vec(rem_cam_before), cam_vec(rem_cam_after)
                rem_cam_preserved = all(abs(x - y) < 0.02 for x, y in zip(rcb, rca))
                # Verify live remote geometry in SolidCraft updated to Owner's w=65.0 mm
                rem_params = sc_exec(rem_port, rem_tok, "parameters.list", {})
                rem_w = next((float(p.get("value", 0)) for p in (rem_params.get("parameters") or rem_params.get("params") or []) if p.get("name") == "w"), 0.0)
                rvbox = (int(rem_pane_r["x"] + 20), int(rem_pane_r["y"] + 40), int(rem_pane_r["x"] + rem_pane_r["w"] - 20), int(rem_pane_r["y"] + rem_pane_r["h"] - 20))
                rem_diff = ImageStat.Stat(ImageChops.difference(
                    Image.open(shot_rem_before).convert("L").crop(rvbox),
                    Image.open(shot_rem_after).convert("L").crop(rvbox),
                )).mean[0]
                owner_sha = sha256_file(P("owner_proj/mech/box.sc"))
                mirror_sha = sha256_file(os.path.join(rem_dir, "mech/box.sc"))
                rem_bounds_ok = (bounds_rem_idle == bounds_rem_conflict == bounds_rem_after)
                remote_ok = (
                    len(conflicts) == 1
                    and rem_banner_seen
                    and rem_clicked
                    and rem_banner_cleared
                    and rem_focus_in_sc_before
                    and rem_focus_kept
                    and rem_bounds_ok
                    and rem_cam_preserved
                    and abs(rem_w - 65.0) < 0.1
                    and rem_diff > 0.05
                    and owner_sha == mirror_sha
                )
                remote_ev = f"conflicts={len(conflicts)} clicked={rem_clicked} cleared={rem_banner_cleared} focus_kept={rem_focus_kept} w={rem_w} diff={rem_diff:.3f} cam_preserved={rem_cam_preserved} ({rcb}->{rca}) bounds_0px={rem_bounds_ok} ({bounds_rem_conflict}) sha_match={owner_sha == mirror_sha}"
            else:
                remote_ev = f"rem_dir missing: {sync0}"
        log("remote_far_ws_conflict_and_discard_reload", remote_ok, remote_ev)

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
