#!/usr/bin/env python3
"""Real two-hub paired native Android remote-viewer E2E + screenshot rig.

Launches TWO real `backplane-hub` instances (Bench owning `ecc83-pp.kicad_pcb` +
`ecc83-pp.kicad_sch`, Desk paired with Bench over `/far/ws`), pairs the real installed
`dev.backplane.mobile.gpui` Android debug app on `emulator-5590` (via `adb reverse`) to Desk,
opens Bench's mirrored remote thread, renders the remote Board and Schematic viewers natively
on Android, and captures real PNG screenshots via `adb exec-out screencap -p`.

Usage:
  python3 test/e2e/remote_viewers_android_two_hub.py <HUB_BIN> <OUT_DIR> [ADB_SERIAL]
"""
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request

HUB, OUT = [os.path.abspath(a) for a in sys.argv[1:3]]
SERIAL = sys.argv[3] if len(sys.argv) > 3 else os.environ.get("ADB_SERIAL", "emulator-5590")
REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
FIXTURES = os.path.join(REPO_ROOT, "test/files/fixtures/plot")
RPC_HELPER = os.path.join(REPO_ROOT, "test/e2e/presence/rpc.py")
ADB_BIN = os.path.expanduser("~/Android-sdk-writable/platform-tools/adb")
if not os.path.exists(ADB_BIN):
    ADB_BIN = shutil.which("adb") or "adb"
ADB = [ADB_BIN, "-s", SERIAL]
os.makedirs(OUT, exist_ok=True)

sys.path.insert(0, os.path.join(REPO_ROOT, "test/e2e/pairing"))
import android  # noqa: E402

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


def shot(path):
    data = subprocess.run(ADB + ["exec-out", "screencap", "-p"], capture_output=True, check=True).stdout
    with open(path, "wb") as f:
        f.write(data)
    print("Captured Android screenshot:", path, len(data), "bytes")


def tap_contains(phone, needle):
    for n in phone.nodes():
        t = n.get("text") or n.get("desc") or ""
        if needle in t:
            phone.tap(n)
            return True
    return False


def main():
    tmp_root = os.environ.get("BP_TMP", "/home/h/.cache/bp-tmp")
    run_dir = tempfile.mkdtemp(prefix="android-rv-", dir=tmp_root)
    bun_bin = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
    standin = os.path.join(REPO_ROOT, "test/tools/claude_standin.ts")

    procs = []
    phone = android.Phone(" ".join(ADB))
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
            BACKPLANE_URL=f"http://10.0.2.2:{port_b}",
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
        rpc(port_a, tok_a, "turn.start", {"thread": ta, "text": "Inspect ECC83 remote board on Android"})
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
        link_id = None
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
        print(f"Android two-hub paired Desk <-> Bench; remote thread: {remote_tid}")

        # Pair Android app on emulator to Desk via emulator host alias 10.0.2.2 (reaches host 127.0.0.1 directly)
        phone.sh("settings put system accelerometer_rotation 0")
        phone.sh("settings put system user_rotation 0")
        phone.sh("cmd statusbar collapse")
        phone.sh("input keyevent KEYCODE_WAKEUP")
        inv_req = urllib.request.Request(
            f"http://127.0.0.1:{port_b}/auth/invitations",
            method="POST",
            headers={"Authorization": "Bearer " + tok_b},
        )
        inv = json.loads(urllib.request.urlopen(inv_req).read(), strict=False)
        emu_base = f"http://10.0.2.2:{port_b}"
        phone.fresh()
        for _ in range(15):
            if phone.field() is not None:
                break
            time.sleep(0.6)
        ok_pair = phone.code_and_pair(emu_base, inv["code"])
        print("Android code_and_pair:", ok_pair, emu_base, inv["code"])
        for _ in range(25):
            txt = phone.texts()
            if "ECC83" in txt or "Bench" in txt or "Projects" in txt or "Desk" in txt or "Focus" in txt:
                break
            time.sleep(0.8)
        print("Android post-pair texts:", phone.texts()[:300])

        # Open remote thread directly via deep link or tap ECC83 Bench -> ECC83 Amp Board
        phone.open_link(f"bpgpui://thread/{remote_tid}")
        time.sleep(3.0)
        if "Viewer" not in phone.texts() and not any("Viewer" in (n.get("desc") or "") for n in phone.nodes()):
            if not tap_contains(phone, "ECC83 Amp Board"):
                tap_contains(phone, "ECC83 Bench")
                time.sleep(2.0)
                tap_contains(phone, "ECC83 Amp Board")
            time.sleep(2.5)
        print("Android in-thread nodes:", [(n.get("text"), n.get("desc"), n.get("bounds")) for n in phone.nodes() if n.get("text") or n.get("desc")][:25])
        # Open Viewer from top bar (contentDescription = "Viewer" / "Viewer: board, ...")
        viewer_node = next(
            (n for n in phone.nodes() if "Viewer" in (n.get("desc") or "") or (n.get("text") or "") == "Viewer"),
            None,
        )
        if viewer_node is not None:
            phone.tap(viewer_node)
        else:
            # Top-right 4-squares Viewer icon on Pixel 6 (1080x2400)
            phone.sh("input tap 1005 188")
        time.sleep(5.0)
        # Ensure exact "Board" tab is active (or tap ecc83-pp.kicad_pcb in Files list to open Board canvas)
        board_tab = next((n for n in phone.nodes() if (n.get("text") or "") == "Board"), None)
        if board_tab is not None:
            phone.tap(board_tab)
        else:
            assert tap_contains(phone, "ecc83-pp.kicad_pcb"), f"Neither Board tab nor ecc83-pp.kicad_pcb found: {phone.texts()[:250]}"
        time.sleep(5.0)
        print("Android viewer nodes:", [(n.get("text"), n.get("desc")) for n in phone.nodes() if n.get("text") or n.get("desc")][:20])
        shot(os.path.join(OUT, "13-android-remote-board.png"))

        # Live edit on Bench (`P5` -> `P55`, `R2` -> `R99`) WITHOUT touching Android or switching tabs
        pcb_path = os.path.join(proj_a, "ecc83-pp.kicad_pcb")
        pcb_txt = open(pcb_path, "r", encoding="utf-8").read()
        pcb_edited = pcb_txt.replace('"P5"', '"P55"').replace('"R2"', '"R99"')
        assert pcb_edited != pcb_txt, "expected P5/R2 in ecc83-pp.kicad_pcb"
        with open(pcb_path, "w", encoding="utf-8") as f:
            f.write(pcb_edited)
        time.sleep(4.5)
        shot(os.path.join(OUT, "14-android-remote-live-reload.png"))
    finally:
        phone.sh("settings put system accelerometer_rotation 1")
        stop(procs)


if __name__ == "__main__":
    main()
