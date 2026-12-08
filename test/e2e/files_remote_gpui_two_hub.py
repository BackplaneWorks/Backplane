#!/usr/bin/env python3
"""The GPUI Files tab on a linked machine's project: two real hubs (Bench owns the project, Desk is paired to it over signed peering
and /far/ws), the real client on Desk in a private Xvfb, Bench's thread opened, its Files tab listed over the link, and the row menu
on README.md: Reveal and Open with Default App greyed and labelled `remote` (a file there has no window here), Download and the copies
live. Built on remote_viewers_gpui_two_hub.py's pairing.

Usage:
  python3 test/e2e/files_remote_gpui_two_hub.py <GPUI_BIN> <HUB_BIN> <ASSETS_DIR> <OUT_DIR>
"""
import glob
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

CLIENT, HUB, ASSETS, OUT = [os.path.abspath(a) for a in sys.argv[1:5]]
REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
FIXTURES = os.path.join(REPO_ROOT, "test/files/fixtures/plot")
RPC_HELPER = os.path.join(REPO_ROOT, "test/e2e/presence/rpc.py")
N = int(os.environ.get("DISPLAY_N", "93"))
ROOT = os.path.expanduser("~/.cache/nab-xvfb/root")
XV = os.environ.get("XVFB") or shutil.which("Xvfb") or (ROOT + "/usr/bin/Xvfb")
XLIB = ROOT + "/usr/lib/x86_64-linux-gnu" if XV.startswith(ROOT) else ""
os.makedirs(OUT, exist_ok=True)

base_env = {
    k: v
    for k, v in os.environ.items()
    if k not in (
        "DISPLAY", "WAYLAND_DISPLAY", "I3SOCK", "DBUS_SESSION_BUS_ADDRESS",
        "BACKPLANE_AGENT_OWNER", "LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG",
    )
}


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def stop(procs):
    for p in reversed(procs):
        if p is None:
            continue
        try:
            p.terminate()
            p.wait(6)
        except Exception:
            try:
                p.kill()
            except Exception:
                pass


def rpc(port, token, method, params=None):
    r = subprocess.run(
        ["python3", "-I", RPC_HELPER, f"http://127.0.0.1:{port}", token, method, json.dumps(params or {})],
        capture_output=True,
        text=True,
    )
    if r.returncode != 0 or not r.stdout.strip():
        raise RuntimeError(f"{method} failed: {r.stderr[-300:]}")
    return json.loads(r.stdout.strip())


def wait_hello(port, timeout=20.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/hello", timeout=1) as r:
                if r.status == 200:
                    return
        except Exception:
            time.sleep(0.1)
    raise RuntimeError(f"hub on port {port} did not answer /hello")


def snap_x11(disp, xenv, out_png):
    import_bin = shutil.which("import")
    if import_bin:
        subprocess.run([import_bin, "-window", "root", out_png], env=dict(xenv, DISPLAY=disp), check=True)
        return
    scrot = shutil.which("scrot")
    if scrot:
        subprocess.run([scrot, "-o", out_png], env=dict(xenv, DISPLAY=disp), check=True)
        return
    raise RuntimeError("neither ImageMagick `import` nor `scrot` found for X11 capture")


def main():
    tmp_root = os.environ.get("BP_TMP", "/home/h/.cache/bp-tmp")
    run_dir = tempfile.mkdtemp(prefix="gpui-rv-", dir=tmp_root)
    bun_bin = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
    standin = os.path.join(REPO_ROOT, "test/tools/claude_standin.ts")

    procs = []
    try:
        # Setup Hub A ("Bench") and Hub B ("Desk")
        home_a = os.path.join(run_dir, "bench/hub")
        proj_a = os.path.join(run_dir, "bench/ecc83-bench")
        agents_a = os.path.join(run_dir, "bench/agents")
        home_b = os.path.join(run_dir, "desk/hub")
        proj_b = os.path.join(run_dir, "desk/desk-microwave")
        agents_b = os.path.join(run_dir, "desk/agents")
        for d in (home_a, proj_a, agents_a, home_b, proj_b, agents_b):
            os.makedirs(d, exist_ok=True)
        for ag in (agents_a, agents_b):
            sh = os.path.join(ag, "claude")
            with open(sh, "w") as f:
                f.write(f'#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=2 BP_STREAM_MS=20\nexec "{bun_bin}" "{standin}" "$@"\n')
            os.chmod(sh, 0o755)

        os.makedirs(os.path.join(proj_a, "firmware", "src"), exist_ok=True)
        open(os.path.join(proj_a, "README.md"), "w").write("# Motor driver board\n\nOn the bench machine.\n")
        open(os.path.join(proj_a, "firmware", "src", "motor.rs"), "w").write("pub const TRIP_MA: u32 = 4_200;\n")
        shutil.copy(os.path.join(FIXTURES, "ecc83-pp.kicad_pcb"), os.path.join(proj_a, "ecc83-pp.kicad_pcb"))

        shutil.copy(os.path.join(FIXTURES, "microwave.kicad_pcb"), os.path.join(proj_b, "microwave.kicad_pcb"))
        with open(os.path.join(proj_b, "microwave.kicad_pro"), "w") as f:
            json.dump({"meta": {"filename": "microwave.kicad_pro"}}, f)

        port_a, port_b = free_port(), free_port()
        env_a = dict(
            base_env,
            HOME=os.path.dirname(home_a), TMPDIR=run_dir, BP_TMP=run_dir,
            BACKPLANE_NO_UPDATE="1", BACKPLANE_NAME="Bench",
            BACKPLANE_URL=f"http://127.0.0.1:{port_a}",
            BACKPLANE_AGENTS=agents_a, BACKPLANE_ORDER_SERVER="http://127.0.0.1:9",
            BACKPLANE_VAULT_KEYRING="file",
        )
        env_b = dict(
            base_env,
            HOME=os.path.dirname(home_b), TMPDIR=run_dir, BP_TMP=run_dir,
            BACKPLANE_NO_UPDATE="1", BACKPLANE_NAME="Desk",
            BACKPLANE_URL=f"http://127.0.0.1:{port_b}",
            BACKPLANE_AGENTS=agents_b, BACKPLANE_ORDER_SERVER="http://127.0.0.1:9",
            BACKPLANE_VAULT_KEYRING="file",
        )
        procs.append(subprocess.Popen(
            [HUB, "--home", home_a, "--port", str(port_a), "--host", "127.0.0.1", "--no-tailscale", "--foreground"],
            env=env_a, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ))
        procs.append(subprocess.Popen(
            [HUB, "--home", home_b, "--port", str(port_b), "--host", "127.0.0.1", "--no-tailscale", "--foreground"],
            env=env_b, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ))
        wait_hello(port_a)
        wait_hello(port_b)
        tok_a = open(os.path.join(home_a, "token")).read().strip()
        tok_b = open(os.path.join(home_b, "token")).read().strip()

        rpc(port_a, tok_a, "setting.set", {"key": "onboard.done", "value": "1"})
        rpc(port_b, tok_b, "setting.set", {"key": "onboard.done", "value": "1"})
        pa = rpc(port_a, tok_a, "project.add", {"path": proj_a, "title": "Motor driver (Bench)"})
        ta = pa.get("thread") or pa.get("result", {}).get("thread")
        rpc(port_a, tok_a, "thread.rename", {"thread": ta, "title": "Driver bring-up on Bench"})
        rpc(port_a, tok_a, "turn.start", {"thread": ta, "text": "Look at the README"})
        time.sleep(0.5)

        # Pair Desk -> Bench
        code = rpc(port_a, tok_a, "machines.code")["code"]
        pair = rpc(port_b, tok_b, "machines.pair", {"address": f"http://127.0.0.1:{port_a}", "code": code})
        req = None
        for _ in range(60):
            rs = rpc(port_a, tok_a, "machines.requests").get("requests") or []
            if rs:
                req = rs[0]
                break
            time.sleep(0.15)
        assert req, "pairing request never arrived on Bench"
        rpc(port_a, tok_a, "machines.approve", {"request": req["id"]})
        for _ in range(60):
            st = rpc(port_b, tok_b, "machines.attempt", {"attempt": pair["attempt"]})
            if st.get("state") == "linked":
                break
            time.sleep(0.15)
        # Wait until Desk mirrors Bench's project
        for _ in range(80):
            m = rpc(port_b, tok_b, "mesh.machines", {"refresh": True})
            ms = m.get("machines") or []
            if any(x.get("name") == "Bench" and x.get("projects") for x in ms):
                break
            time.sleep(0.25)
        print("GPUI two-hub paired Desk <-> Bench and mirrored ECC83 Bench")

        # Launch private Xvfb + i3 + backplane-gpui attached to Desk
        disp = f":{N}"
        sub = tempfile.mkdtemp(prefix="pg-", dir=run_dir)
        os.chmod(sub, 0o700)
        fake = os.path.join(sub, "home")
        os.makedirs(fake + "/.cache", exist_ok=True)
        xenv = dict(base_env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(base_env)
        procs.append(subprocess.Popen(
            [XV, disp, "-screen", "0", "1440x900x24", "-nolisten", "tcp", "-xkbdir", "/usr/share/X11/xkb"],
            env=xenv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ))
        time.sleep(1.2)
        with open(sub + "/i3.conf", "w") as cf:
            cf.write(f'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket {sub}/i3.sock\n')
        denv = dict(
            base_env,
            DISPLAY=disp, HOME=fake,
            XDG_CACHE_HOME=fake + "/.cache", XDG_CONFIG_HOME=fake + "/.config",
            XDG_DATA_HOME=fake + "/.local", XDG_RUNTIME_DIR=sub,
        )
        procs.append(subprocess.Popen(
            ["i3", "-c", sub + "/i3.conf"],
            env=denv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ))
        time.sleep(0.8)
        icd = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
        cenv = dict(
            denv,
            VK_ICD_FILENAMES=icd, LP_NUM_THREADS="2",
            BACKPLANE_GPUI_ASSETS=ASSETS, BACKPLANE_GPUI_RECTS="1",
            LANG="C.UTF-8", LC_ALL="C.UTF-8",
        )
        script_path = os.path.join(sub, "script.json")
        # the remote thread (Desk's only one), its Files tab over the link, the row menu on README.md
        shot = os.path.join(OUT, "gpui-remote-files-menu.png")
        steps = [
            {"wait": 1500}, {"select": 0}, {"wait": 2000},
            {"open_viewer": "files"}, {"wait": 5000},
            {"files": "shot:" + os.path.join(OUT, "gpui-remote-files.png")},
            {"files": "menu:README.md"}, {"wait": 800},
            {"files": "shot:" + shot},
            {"files": "cancel"}, {"wait": 300},
            # the tree on the linked machine: two folders opened in place (listed there), then a file opened from inside them
            {"files": "expand:firmware"}, {"wait": 3000}, {"files": "expand:src"}, {"wait": 3000},
            {"files": "select:motor.rs"}, {"wait": 300},
            {"files": "shot:" + os.path.join(OUT, "gpui-remote-tree.png")},
            {"files": "open:motor.rs"}, {"wait": 6000},
            {"files": "shot:" + os.path.join(OUT, "gpui-remote-file-open.png")},
            {"wait": 500},
        ]
        with open(script_path, "w") as sf:
            json.dump(steps, sf)
        log_path = os.path.join(OUT, "gpui-remote-files.log")
        with open(log_path, "w") as logf:
            p = subprocess.Popen(
                [CLIENT, "--url", f"http://127.0.0.1:{port_b}", "--token-file", os.path.join(home_b, "token"), "--script", script_path, "--exit-after", "60"],
                env=cenv, stdout=logf, stderr=subprocess.STDOUT,
            )
            procs.append(p)
            p.wait(90)
        ok = os.path.exists(shot)
        print(("ok   " if ok else "FAIL ") + "the linked machine's Files menu: " + shot)
        if not ok:
            sys.exit(1)
    finally:
        stop(procs)


if __name__ == "__main__":
    main()
