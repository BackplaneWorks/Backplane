#!/usr/bin/env python3
"""Real two-hub paired native iOS Simulator remote-viewer E2E + screenshot rig.

Launches TWO real `backplane-hub` instances locally (Bench owning `ecc83-pp.kicad_pcb` +
`ecc83-pp.kicad_sch`, Desk paired with Bench over `/far/ws`), forwards Desk's loopback port
to `hs-mac-mini` over an SSH reverse tunnel, launches the real native iOS `Backplane.app`
(`dev.backplane.gpui`) on the booted iOS Simulator directly into Bench's mirrored remote
thread's native Board Viewer (`BACKPLANE_SELECT=viewer:<link>~<tid>`), and captures a real
PNG screenshot via `xcrun simctl io booted screenshot`.

Usage:
  python3 test/e2e/remote_viewers_ios_two_hub.py <HUB_BIN> <OUT_DIR>
"""
import json
import os
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

HUB, OUT = [os.path.abspath(a) for a in sys.argv[1:3]]
MAC = os.environ.get("BP_MAC_HOST", "hs-mac-mini")
SIM_UDID = os.environ.get("BP_IOS_SIM", "booted")
BID = "dev.backplane.gpui"
PRE = "export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; "
REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
FIXTURES = os.path.join(REPO_ROOT, "test/files/fixtures/plot")
RPC_HELPER = os.path.join(REPO_ROOT, "test/e2e/presence/rpc.py")
os.makedirs(OUT, exist_ok=True)

base_env = {
    k: v
    for k, v in os.environ.items()
    if k not in ("DISPLAY", "WAYLAND_DISPLAY", "BACKPLANE_AGENT_OWNER")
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


def mac_sh(cmd, timeout=60):
    r = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", MAC, PRE + cmd],
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    return r


def main():
    tmp_root = os.environ.get("BP_TMP", "/home/h/.cache/bp-tmp")
    run_dir = tempfile.mkdtemp(prefix="ios-rv-", dir=tmp_root)
    bun_bin = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
    standin = os.path.join(REPO_ROOT, "test/tools/claude_standin.ts")

    procs = []
    try:
        home_a = os.path.join(run_dir, "bench/hub")
        proj_a = os.path.join(run_dir, "bench/ecc83-bench")
        agents_a = os.path.join(run_dir, "bench/agents")
        home_b = os.path.join(run_dir, "desk/hub")
        agents_b = os.path.join(run_dir, "desk/agents")
        for d in (home_a, proj_a, agents_a, home_b, agents_b):
            os.makedirs(d, exist_ok=True)
        for ag in (agents_a, agents_b):
            sh = os.path.join(ag, "claude")
            with open(sh, "w") as f:
                f.write(f'#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=2 BP_STREAM_MS=20\nexec "{bun_bin}" "{standin}" "$@"\n')
            os.chmod(sh, 0o755)

        shutil.copy(os.path.join(FIXTURES, "ecc83-pp.kicad_pcb"), os.path.join(proj_a, "ecc83-pp.kicad_pcb"))
        shutil.copy(os.path.join(FIXTURES, "ecc83-pp.kicad_sch"), os.path.join(proj_a, "ecc83-pp.kicad_sch"))
        with open(os.path.join(proj_a, "ecc83-pp.kicad_pro"), "w") as f:
            json.dump({"meta": {"filename": "ecc83-pp.kicad_pro"}}, f)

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
        pa = rpc(port_a, tok_a, "project.add", {"path": proj_a, "title": "ECC83 Bench"})
        ta = pa.get("thread") or pa.get("result", {}).get("thread")
        rpc(port_a, tok_a, "thread.rename", {"thread": ta, "title": "ECC83 Amp Board (Bench)"})
        rpc(port_a, tok_a, "turn.start", {"thread": ta, "text": "Inspect ECC83 remote board on iOS"})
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
        link_id = None
        for _ in range(60):
            st = rpc(port_b, tok_b, "machines.attempt", {"attempt": pair["attempt"]})
            if st.get("state") == "linked":
                break
            time.sleep(0.15)
        for _ in range(80):
            m = rpc(port_b, tok_b, "mesh.machines", {"refresh": True})
            ms = m.get("machines") or []
            for x in ms:
                if x.get("name") == "Bench" and x.get("projects"):
                    link_id = x.get("link")
                    break
            if link_id:
                break
            time.sleep(0.25)
        assert link_id, "Bench link not mirrored on Desk"
        remote_tid = f"{link_id}~{ta}"
        print(f"iOS two-hub paired Desk <-> Bench; remote thread: {remote_tid}")

        # Open reverse SSH tunnel so hs-mac-mini's iOS Simulator reaches Desk at 127.0.0.1:<port_b>
        tunnel = subprocess.Popen(
            ["ssh", "-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes", "-N", "-R", f"127.0.0.1:{port_b}:127.0.0.1:{port_b}", MAC],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        )
        procs.append(tunnel)
        time.sleep(1.5)
        assert tunnel.poll() is None, f"SSH reverse tunnel failed: {tunnel.stderr.read().decode()}"

        # Launch native iOS Backplane.app directly into the remote Board Viewer (`BACKPLANE_VTAB=Board`)
        mac_sh(f"xcrun simctl terminate {SIM_UDID} {BID} 2>/dev/null || true")
        link_url = f"http://127.0.0.1:{port_b}/#token={tok_b}"
        launch_cmd = (
            f"SIMCTL_CHILD_BACKPLANE_LINK={shlex.quote(link_url)} "
            f"SIMCTL_CHILD_BACKPLANE_SELECT={shlex.quote('viewer:' + remote_tid)} "
            f"SIMCTL_CHILD_BACKPLANE_VTAB=Board "
            f"xcrun simctl launch {SIM_UDID} {BID}"
        )
        lr = mac_sh(launch_cmd)
        print("iOS sim launch:", lr.stdout.strip(), lr.stderr.strip())
        assert lr.returncode == 0, f"simctl launch failed: {lr.stderr}"

        # Wait for data/1 + /far/ws remote board plot to render on Metal PlotView
        time.sleep(9.0)
        remote_png1 = f"/tmp/ios-remote-board-{port_b}.png"
        sr = mac_sh(f"xcrun simctl io {SIM_UDID} screenshot {shlex.quote(remote_png1)}")
        assert sr.returncode == 0, f"simctl screenshot 1 failed: {sr.stderr}"
        local_png1 = os.path.join(OUT, "15-ios-remote-board.png")
        subprocess.run(["scp", "-o", "BatchMode=yes", f"{MAC}:{remote_png1}", local_png1], check=True)
        print("Captured iOS Simulator Board screenshot:", local_png1, os.path.getsize(local_png1), "bytes")

        # Live edit on Bench (`P5` -> `P55`, `R2` -> `R99`) WITHOUT touching the iOS app or switching tabs
        pcb_path = os.path.join(proj_a, "ecc83-pp.kicad_pcb")
        pcb_txt = open(pcb_path, "r", encoding="utf-8").read()
        pcb_edited = pcb_txt.replace('"P5"', '"P55"').replace('"R2"', '"R99"')
        assert pcb_edited != pcb_txt, "expected P5/R2 in ecc83-pp.kicad_pcb"
        with open(pcb_path, "w", encoding="utf-8") as f:
            f.write(pcb_edited)
        time.sleep(4.0)

        remote_png2 = f"/tmp/ios-remote-live-reload-{port_b}.png"
        sr2 = mac_sh(f"xcrun simctl io {SIM_UDID} screenshot {shlex.quote(remote_png2)}")
        assert sr2.returncode == 0, f"simctl screenshot 2 failed: {sr2.stderr}"
        local_png2 = os.path.join(OUT, "16-ios-remote-live-reload.png")
        subprocess.run(["scp", "-o", "BatchMode=yes", f"{MAC}:{remote_png2}", local_png2], check=True)
        mac_sh(f"rm -f {shlex.quote(remote_png1)} {shlex.quote(remote_png2)}; xcrun simctl terminate {SIM_UDID} {BID} 2>/dev/null || true")
        print("Captured iOS Simulator Live Reload screenshot:", local_png2, os.path.getsize(local_png2), "bytes")
    finally:
        stop(procs)


if __name__ == "__main__":
    main()
