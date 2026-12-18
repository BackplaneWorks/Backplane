#!/usr/bin/env python3
"""A swarm across two machines on the Android app: two real hubs here (Bench, the swarm's home, and Desk, linked to it), the real debug app
on an emulator paired with Bench (at 10.0.2.2, the emulator's name for this computer), the swarm's board opened by its link
(bpgpui://room/<id>) and saved with `adb exec-out screencap` at three states: one board with members on Desk, Desk reconnecting (its hub was
just stopped), Desk offline (a minute later). The hubs, the pairing and the members' posts are as in test/e2e/swarm_xmachine_two_hub.py.

Usage:
  python3 test/e2e/swarm_xmachine_android.py <HUB_BIN> <OUT_DIR> [ADB_SERIAL]     (the app is installed on that emulator already)
"""
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request

HUB, OUT = [os.path.abspath(a) for a in sys.argv[1:3]]  # (test/e2e/swarm_xmachine_ios.py loads this file for its hubs: the same two arguments)
SERIAL = sys.argv[3] if len(sys.argv) > 3 else os.environ.get("ADB_SERIAL", "emulator-5644")
REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
RPC_HELPER = os.path.join(REPO_ROOT, "test/e2e/presence/rpc.py")
ADB_BIN = os.path.expanduser("~/Android-sdk-writable/platform-tools/adb")
if not os.path.exists(ADB_BIN):
    ADB_BIN = shutil.which("adb") or "adb"
ADB = [ADB_BIN, "-s", SERIAL]
BUN = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
os.makedirs(OUT, exist_ok=True)
sys.path.insert(0, os.path.join(REPO_ROOT, "test/e2e/pairing"))
import android  # noqa: E402

base_env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY", "BACKPLANE_AGENT_OWNER") and not k.startswith("BACKPLANE_")}
T0 = time.time()
FAILED = []


def say(s):
    print(f"[{time.time() - T0:7.1f}s] {s}", flush=True)


def check(ok, what, detail=""):
    say(f"{'ok   ' if ok else 'FAIL '} {what}" + (f"  [{detail}]" if detail and not ok else ""))
    if not ok:
        FAILED.append(what)


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for(f, timeout=40, every=0.5):
    end = time.time() + timeout
    while time.time() < end:
        try:
            v = f()
            if v:
                return v
        except Exception:
            pass
        time.sleep(every)
    return None


class Machine:
    def __init__(self, run_dir, name, url_host="127.0.0.1"):
        self.name, self.dir = name, os.path.join(run_dir, name.lower())
        self.home, self.proj, self.agents = [os.path.join(self.dir, d) for d in ("hub", "motor-driver", "agents")]
        for d in (self.home, self.agents, os.path.join(self.proj, "src")):
            os.makedirs(d, exist_ok=True)
        sh = os.path.join(self.agents, "claude")
        with open(sh, "w") as f:
            f.write(f'#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=2 BP_STREAM_MS=20 BP_STREAM_SAY="Posted to the board; reading what the others say next."\nexec "{BUN}" "{REPO_ROOT}/test/tools/claude_standin.ts" "$@"\n')
        os.chmod(sh, 0o755)
        open(os.path.join(self.proj, "src", "motor.rs"), "w").write("pub const TRIP_MA: u32 = 4_200;\n")
        self.port = free_port()
        self.env = dict(base_env, HOME=self.dir, TMPDIR=run_dir, BP_TMP=run_dir, BACKPLANE_NO_UPDATE="1", BACKPLANE_NAME=name, BACKPLANE_URL=f"http://{url_host}:{self.port}",
                        BACKPLANE_AGENTS=self.agents, BACKPLANE_ORDER_SERVER="http://127.0.0.1:9", BACKPLANE_VAULT_KEYRING="file", BACKPLANE_LOCK_DIR=self.dir)
        self.proc, self.token = None, ""

    def start(self):
        log = open(os.path.join(OUT, f"android-hub-{self.name.lower()}.log"), "ab")
        self.proc = subprocess.Popen([HUB, "--home", self.home, "--port", str(self.port), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], env=self.env, stdout=log, stderr=subprocess.STDOUT)
        ok = wait_for(lambda: urllib.request.urlopen(f"http://127.0.0.1:{self.port}/hello", timeout=1).status == 200, 40, 0.2)
        if not ok:
            raise RuntimeError(f"{self.name}'s hub did not answer /hello")
        self.token = open(os.path.join(self.home, "token")).read().strip()

    def stop(self):
        p, self.proc = self.proc, None
        if p is None:
            return
        p.terminate()
        try:
            p.wait(15)
        except Exception:
            p.kill()

    def rpc(self, method, params=None):
        r = subprocess.run(["python3", "-I", RPC_HELPER, f"http://127.0.0.1:{self.port}", self.token, method, json.dumps(params or {})], capture_output=True, text=True, timeout=60)
        if r.returncode != 0 or not r.stdout.strip():
            return {"error": (r.stderr or r.stdout)[-300:]}
        return json.loads(r.stdout.strip())

    def board(self, room):
        return self.rpc("swarm.get", {"room": room})


def tool(machine, thread, name, args):
    return machine.rpc("turn.start", {"thread": thread, "text": "mcpcall:" + json.dumps({"name": name, "arguments": args})})


def stage(bench, desk):
    """Two linked hubs, a swarm homed on Bench with two members on Desk, three posts and a file critic@Desk holds: the room's id."""
    bench.start()
    desk.start()
    for m in (bench, desk):
        for k, v in (("onboard.done", "1"), ("onboard.uber", "1"), ("restart.continue", "off")):
            m.rpc("setting.set", {"key": k, "value": v})
        m.rpc("project.add", {"path": m.proj, "title": "motor-driver"})
    code = bench.rpc("machines.code")["code"]
    pair = desk.rpc("machines.pair", {"address": f"http://127.0.0.1:{bench.port}", "code": code})
    req = wait_for(lambda: (bench.rpc("machines.requests").get("requests") or [None])[0], 20, 0.2)
    bench.rpc("machines.approve", {"request": req["id"]})
    check(bool(wait_for(lambda: desk.rpc("machines.attempt", {"attempt": pair["attempt"]}).get("state") == "linked", 20, 0.2)), "Desk and Bench are linked")
    wait_for(lambda: [p for p in bench.rpc("swarm.list", {}).get("machines") or [] if p.get("label") == "Desk" and p.get("ok")], 40)
    r = bench.rpc("swarm.create", {"project": "motor-driver", "topic": "trip threshold", "goal": "Agree the overcurrent trip threshold and land it in src/motor.rs.",
                                   "members": [{"provider": "claude", "role": "builder"}, {"provider": "claude", "role": "critic", "machine": "Desk"}, {"provider": "claude", "role": "tester", "machine": "Desk"}]})
    room = r.get("room", "")
    check(bool(room), "a swarm with one member on Bench and two on Desk starts", json.dumps(r)[:300])
    ba = wait_for(lambda: (lambda b: b if len(b.get("members", [])) == 3 else None)(bench.board(room)), 60)
    bd = wait_for(lambda: (lambda b: b if len(b.get("members", [])) == 3 else None)(desk.board(room)), 60)
    mem = lambda b, n: next(m for m in b["members"] if m.get("name") == n)
    t_builder, t_critic = mem(ba, "builder")["thread"], mem(bd, "critic")["thread"]
    time.sleep(4)
    tool(bench, t_builder, "room_post", {"room": room, "text": "Idea: trip at 4.2 A, the FET's SOA at 60 C.", "tags": ["idea"]})
    wait_for(lambda: any("4.2 A" in p.get("text", "") for p in desk.board(room)["posts"]), 40)
    tool(desk, t_critic, "room_post", {"room": room, "text": "Critique: 4.2 A leaves no margin for the inrush; 3.8 A with a 2 ms blanking window.", "tags": ["critique"]})
    wait_for(lambda: any("inrush" in p.get("text", "") for p in bench.board(room)["posts"]), 40)
    tool(desk, t_critic, "room_post", {"room": room, "text": "I take the threshold constant.", "tags": ["claim"], "files": ["src/motor.rs"]})
    check(bool(wait_for(lambda: [c for c in bench.board(room)["claims"] if c.get("state") == "held"], 40)), "critic@Desk holds src/motor.rs on the home")
    return room


def reads(phone):
    """What the board shows, read as it stands (android.Phone.texts first presses Back when it takes the screen for one with the keyboard up,
    which a board with its short row of members looks like: that would leave the board)."""
    out = []
    for n in phone.nodes():
        for t in (n.get("text"), n.get("content-desc")):
            if t and t not in out:
                out.append(t)
    return " | ".join(out)


def shot(name, what):
    path = os.path.join(OUT, f"android-{name}.png")
    data = subprocess.run(ADB + ["exec-out", "screencap", "-p"], capture_output=True, check=True).stdout
    open(path, "wb").write(data)
    check(len(data) > 20000, f"Android app drawn: android-{name}.png ({what})", f"{len(data)} bytes")


def main():
    run_dir = tempfile.mkdtemp(prefix="xswarm-android-", dir=os.environ.get("BP_TMP") or os.path.expanduser("~/.cache/bp-tmp"))
    bench, desk = Machine(run_dir, "Bench"), Machine(run_dir, "Desk")
    phone = android.Phone(" ".join(ADB))
    try:
        room = stage(bench, desk)
        # ---- the phone, paired with Bench ----
        phone.sh("settings put system accelerometer_rotation 0"); phone.sh("settings put system user_rotation 0"); phone.sh("cmd statusbar collapse"); phone.sh("input keyevent KEYCODE_WAKEUP")
        inv = json.loads(urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{bench.port}/auth/invitations", method="POST", headers={"Authorization": "Bearer " + bench.token})).read(), strict=False)
        # (the emulator reaches this computer's own 127.0.0.1 as 10.0.2.2, and the app refuses an invitation that names only
        # 127.0.0.1, so the link names Bench there; the two hubs keep the addresses that answer between them)
        link = inv["link"].replace("127.0.0.1", "10.0.2.2")
        phone.fresh()
        phone.launch()
        time.sleep(2)
        for label in ("Get started", "Continue"):
            b = phone.button(label)
            if b is not None:
                phone.tap(b)
                time.sleep(2)
        # an invite link, as scripts/android-pair.sh opens one: the app asks before it pairs, and the answer is tapped
        phone.open_link("bpgpui://pair?url=" + urllib.parse.quote(link, safe=""))
        wait_for(lambda: phone.button("Pair") is not None, 15, 1)
        b = phone.button("Pair")
        check(b is not None, "the app asks before it pairs with the hub a link names", phone.texts()[-300:])
        if b is not None:
            phone.tap(b)
        ok_pair = wait_for(lambda: any(w in phone.texts() for w in ("FOCUS", "PROJECTS", "motor-driver", "Needs you")), 40, 1)
        say("      after pairing the phone reads: " + phone.texts()[:300])
        check(bool(ok_pair), "the Android app pairs with Bench")
        wait_for(lambda: any(w in phone.texts() for w in ("FOCUS", "PROJECTS", "motor-driver")), 25, 0.8)
        phone.open_link(f"bpgpui://room/{room}")
        seen = wait_for(lambda: "trip threshold" in reads(phone) and "critic" in reads(phone), 30, 1)
        check(bool(seen), "the swarm's board is open on the phone, its members on Desk named", reads(phone)[:400])
        say("      the phone reads: " + " | ".join(reads(phone).split("\n"))[:600])
        time.sleep(2)
        shot("bench-board", "members on Desk, a claim held by critic@Desk")

        desk.stop()
        got = wait_for(lambda: (lambda s: s if s.get("state") == "reconnecting" else None)(bench.board(room)["room"].get("sync", {})), 40, 0.5)
        check(bool(got), "Bench says it is reconnecting to Desk")
        wait_for(lambda: "econnecting" in reads(phone), 20, 1)
        say("      the phone reads: " + " | ".join(reads(phone).split("\n"))[:600])
        shot("bench-reconnecting", "Desk's hub just stopped")
        got = wait_for(lambda: (lambda s: s if s.get("state") == "offline" else None)(bench.board(room)["room"].get("sync", {})), 100, 2)
        check(bool(got), "after a minute Bench says Desk is offline")
        wait_for(lambda: "ffline" in reads(phone), 20, 1)
        check("ffline" in reads(phone), "the phone's board says Desk is offline", reads(phone)[:400])
        say("      the phone reads: " + " | ".join(reads(phone).split("\n"))[:600])
        shot("bench-desk-offline", "Desk offline, its claim's holder out of reach")
    finally:
        phone.sh("settings put system accelerometer_rotation 1")
        bench.stop()
        desk.stop()
    say("FAILED: " + "; ".join(FAILED) if FAILED else "all steps ok")
    sys.exit(1 if FAILED else 0)


if __name__ == "__main__":
    main()
