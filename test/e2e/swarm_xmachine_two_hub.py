#!/usr/bin/env python3
"""A swarm across two machines, live (docs/SWARM.md "Across machines"): two real hub processes, Bench (the swarm's home) and Desk, linked
over signed peering as two of one person's machines are; members on both that post through their own hub's MCP tools (the claude stand-in,
test/tools/claude_standin.ts: nothing real runs); and what the two boards say, read from each hub.

What it proves, each step a line `ok` or `FAIL` (exit 1 on any FAIL):
  link        a machine that is not linked is refused in plain words; the linked one is offered
  one board   a swarm started on Bench with members on Desk is one room on both, the same posts in the same order
  both ways   a member's post on either machine, and the person's on either, is on both boards once
  one holder  two members on two machines claim one file: one holds it, the other waits, on both boards; a done passes it on
  controls    the person adds a member, pauses and resumes from Desk; it is done on Bench
  Desk away   Desk's hub is stopped: Bench says reconnecting, then offline, names the claim whose holder cannot be asked; Desk is started
              again: it has every post made meanwhile, once, and Bench says it is back and caught up
  Bench away  Bench's hub is stopped: posts made on Desk wait in its outbox and its board says so; Bench is started again: they are logged
              once, in order, and nothing waits
  guard       twelve posts with no claim from members on both machines: the home pauses the swarm once, the pause names the member whose
              post tripped it and its machine, both boards show it; the person resumes from Desk
  synthesis   a member on Desk posts the synthesis: the swarm is done on both, and the boards are equal post for post

With GPUI_BIN and ASSETS_DIR the real desktop client is run against each hub at the states worth seeing (a private Xvfb) and its window is
saved; with bun and tools/browser's playwright-core the web client is too (test/e2e/swarm_xmachine_web_shot.mjs).

Usage:
  python3 test/e2e/swarm_xmachine_two_hub.py <HUB_BIN> <OUT_DIR> [<GPUI_BIN> <ASSETS_DIR>]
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

HUB, OUT = [os.path.abspath(a) for a in sys.argv[1:3]]
CLIENT = os.path.abspath(sys.argv[3]) if len(sys.argv) > 4 else ""
ASSETS = os.path.abspath(sys.argv[4]) if len(sys.argv) > 4 else ""
REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
RPC_HELPER = os.path.join(REPO_ROOT, "test/e2e/presence/rpc.py")
WEB_SHOT = os.path.join(REPO_ROOT, "test/e2e/swarm_xmachine_web_shot.mjs")
N = int(os.environ.get("DISPLAY_N", "94"))
XV = os.environ.get("XVFB") or shutil.which("Xvfb") or ""
BUN = shutil.which("bun") or os.path.expanduser("~/.bun/bin/bun")
os.makedirs(OUT, exist_ok=True)
T0 = time.time()
FAILED = []
WEB_ROOM = [""]   # the swarm's room, for the web pictures: a quiet swarm has no sidebar row to press
SHOTS = []

base_env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY", "I3SOCK", "DBUS_SESSION_BUS_ADDRESS", "BACKPLANE_AGENT_OWNER", "LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG")
            and not k.startswith("BACKPLANE_")}


def say(line):
    print(f"[{time.time() - T0:7.1f}s] {line}", flush=True)


def check(ok, what, detail=""):
    say(("ok    " if ok else "FAIL  ") + what + (f"  [{detail}]" if detail and not ok else ""))
    if not ok:
        FAILED.append(what)
    return ok


def free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Machine:
    """One hub process with its own home, project folder and stand-in agents."""

    def __init__(self, run_dir, name):
        self.name, self.dir = name, os.path.join(run_dir, name.lower())
        self.home, self.proj, self.agents = [os.path.join(self.dir, d) for d in ("hub", "motor-driver", "agents")]
        for d in (self.home, self.agents, os.path.join(self.proj, "src")):
            os.makedirs(d, exist_ok=True)
        sh = os.path.join(self.agents, "claude")
        with open(sh, "w") as f:
            f.write(f'#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=2 BP_STREAM_MS=20 BP_STREAM_SAY="Posted to the board; reading what the others say next."\nexec "{BUN}" "{REPO_ROOT}/test/tools/claude_standin.ts" "$@"\n')
        os.chmod(sh, 0o755)
        open(os.path.join(self.proj, "README.md"), "w").write("# Motor driver\n")
        open(os.path.join(self.proj, "src", "motor.rs"), "w").write("pub const TRIP_MA: u32 = 4_200;\n")
        self.port = free_port()
        self.env = dict(base_env, HOME=self.dir, TMPDIR=run_dir, BP_TMP=run_dir, BACKPLANE_NO_UPDATE="1", BACKPLANE_NAME=name, BACKPLANE_URL=f"http://127.0.0.1:{self.port}",
                        BACKPLANE_AGENTS=self.agents, BACKPLANE_ORDER_SERVER="http://127.0.0.1:9", BACKPLANE_VAULT_KEYRING="file", BACKPLANE_LOCK_DIR=self.dir)
        self.proc = None
        self.token = ""

    def start(self):
        log = open(os.path.join(OUT, f"hub-{self.name.lower()}.log"), "ab")
        self.proc = subprocess.Popen([HUB, "--home", self.home, "--port", str(self.port), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], env=self.env, stdout=log, stderr=subprocess.STDOUT)
        deadline = time.time() + 40
        while time.time() < deadline:
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{self.port}/hello", timeout=1) as r:
                    if r.status == 200:
                        break
            except Exception:
                time.sleep(0.15)
        else:
            raise RuntimeError(f"{self.name}'s hub did not answer /hello")
        self.token = open(os.path.join(self.home, "token")).read().strip()

    def stop(self):
        """Stop this hub's own process (the one started here, by its handle): the machine goes away as a closed laptop does."""
        p, self.proc = self.proc, None
        if p is None:
            return
        p.terminate()
        try:
            p.wait(15)
        except Exception:
            p.kill()
            p.wait(5)

    def rpc(self, method, params=None):
        r = subprocess.run(["python3", "-I", RPC_HELPER, f"http://127.0.0.1:{self.port}", self.token, method, json.dumps(params or {})], capture_output=True, text=True, timeout=60)
        if r.returncode != 0 or not r.stdout.strip():
            raise RuntimeError(f"{self.name}: {method} failed: {r.stderr[-300:]}")
        return json.loads(r.stdout.strip())

    def board(self, room):
        return self.rpc("swarm.get", {"room": room, "limit": 500})


def error_of(reply):
    e = reply.get("error") if isinstance(reply, dict) else None
    return (e.get("message") if isinstance(e, dict) else e) or ""


def wait_for(what, f, timeout=60.0, every=0.5):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            last = f()
            if last:
                return last
        except Exception as e:  # a hub that is starting, a board that is not there yet
            last = e
        time.sleep(every)
    say(f"      (waited {timeout:.0f}s for: {what}; last: {str(last)[:300]})")
    return None


def ids(b):
    return [p["id"] for p in b.get("posts", []) if not p.get("pending")]


def texts(b):
    return [p.get("text", "") for p in b.get("posts", []) if not p.get("guard")]


def member(b, name):
    return next((m for m in b.get("members", []) if m.get("name") == name), {})


def tool(machine, thread, name, args):
    """A member thread makes one MCP tool call of its own hub (the stand-in's `mcpcall:`): a real turn, the real tool."""
    return machine.rpc("turn.start", {"thread": thread, "text": "mcpcall:" + json.dumps({"name": name, "arguments": args})})


def level(a, b, room):
    """Both boards hold the same posts in the same order; returns them when they do."""
    ia, ib = ids(a.board(room)), ids(b.board(room))
    return ia if ia == ib and ia else None


# ---- the clients, at the states worth seeing ----
class Screen:
    """A private X display for the desktop client (never the person's)."""

    def __init__(self, run_dir):
        self.ok = bool(CLIENT and XV and shutil.which("i3"))
        self.procs = []
        if not self.ok:
            return
        self.disp = f":{N}"
        self.sub = tempfile.mkdtemp(prefix="pg-", dir=run_dir)
        os.chmod(self.sub, 0o700)
        fake = os.path.join(self.sub, "home")
        os.makedirs(fake + "/.cache", exist_ok=True)
        self.procs.append(subprocess.Popen([XV, self.disp, "-screen", "0", "1440x900x24", "-nolisten", "tcp"], env=dict(base_env), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        time.sleep(1.5)
        with open(self.sub + "/i3.conf", "w") as cf:
            cf.write(f'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket {self.sub}/i3.sock\n')
        self.denv = dict(base_env, DISPLAY=self.disp, HOME=fake, XDG_CACHE_HOME=fake + "/.cache", XDG_CONFIG_HOME=fake + "/.config", XDG_DATA_HOME=fake + "/.local", XDG_RUNTIME_DIR=self.sub)
        self.procs.append(subprocess.Popen(["i3", "-c", self.sub + "/i3.conf"], env=self.denv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        time.sleep(1.0)
        icd = (sorted(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json")) or ["/usr/share/vulkan/icd.d/lvp_icd.json"])[0]
        self.cenv = dict(self.denv, VK_ICD_FILENAMES=icd, LP_NUM_THREADS="2", BACKPLANE_GPUI_ASSETS=ASSETS, LANG="C.UTF-8", LC_ALL="C.UTF-8")

    def shot(self, machine, room, name, extra=None):
        """The real client against `machine`'s hub, the swarm's page open, its window saved as OUT/gpui-<name>.png."""
        if not self.ok:
            return
        png = os.path.join(OUT, f"gpui-{name}.png")
        steps = [{"wait": 2500}, {"action": ["room", room]}, {"wait": 3500}] + (extra or []) + [{"wait": 800}]
        script = os.path.join(self.sub, f"{name}.json")
        with open(script, "w") as sf:
            json.dump(steps, sf)
        with open(os.path.join(OUT, f"gpui-{name}.log"), "w") as logf:
            p = subprocess.Popen([CLIENT, "--url", f"http://127.0.0.1:{machine.port}", "--token-file", os.path.join(machine.home, "token"), "--script", script, "--exit-after", "40"],
                                 env=self.cenv, stdout=logf, stderr=subprocess.STDOUT)
            time.sleep(2.5 + 3.5 + 0.4 + sum(s.get("wait", 0) for s in (extra or [])) / 1000.0 + 1.5)
            grab = shutil.which("import")
            if grab:
                subprocess.run([grab, "-window", "root", png], env=dict(base_env, DISPLAY=self.disp), check=False)
            p.terminate()
            try:
                p.wait(10)
            except Exception:
                p.kill()
        if os.path.exists(png):
            SHOTS.append((png, f"GPUI on {machine.name}: {name}"))
        check(os.path.exists(png), f"desktop client on {machine.name} drawn: gpui-{name}.png")

    def close(self):
        for p in reversed(self.procs):
            try:
                p.terminate()
                p.wait(5)
            except Exception:
                pass


def web_shot_start(machine, room_name, name, mode=""):
    """The web client against `machine`'s hub in headless Chrome, the swarm's board open, to be saved as OUT/web-<name>.png. None: no browser here."""
    if not (os.path.exists(WEB_SHOT) and os.path.isdir(os.path.join(REPO_ROOT, "tools/browser/node_modules/playwright-core"))):
        return None
    png = os.path.join(OUT, f"web-{name}.png")
    logf = open(os.path.join(OUT, f"web-{name}.log"), "w")
    p = subprocess.Popen([BUN, WEB_SHOT, f"http://127.0.0.1:{machine.port}", machine.token, room_name, png] + ([mode] if mode else []), stdout=logf, stderr=subprocess.STDOUT,
                         env=dict({k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}, SWARM_ROOM=WEB_ROOM[0]))
    return (p, png, machine, name, logf)


def web_shot_end(started, timeout=120):
    if not started:
        return
    p, png, machine, name, logf = started
    try:
        p.wait(timeout)
    except Exception:
        p.kill()
    logf.close()
    if os.path.exists(png):
        SHOTS.append((png, f"Web on {machine.name}: {name}"))
    check(os.path.exists(png), f"web client on {machine.name} drawn: web-{name}.png", open(logf.name).read()[-300:])


def web_shot(machine, room_name, name, add=False):
    web_shot_end(web_shot_start(machine, room_name, name, "add" if add else ""))


def main():
    run_dir = tempfile.mkdtemp(prefix="xswarm-", dir=os.environ.get("BP_TMP") or os.path.expanduser("~/.cache/bp-tmp"))
    bench, desk = Machine(run_dir, "Bench"), Machine(run_dir, "Desk")
    extra_hubs = []
    screen = None
    try:
        bench.start()
        desk.start()
        for m in (bench, desk):
            for k, v in (("onboard.done", "1"), ("onboard.uber", "1"), ("restart.continue", "off")):
                m.rpc("setting.set", {"key": k, "value": v})
        pa = bench.rpc("project.add", {"path": bench.proj, "title": "motor-driver"})
        pb = desk.rpc("project.add", {"path": desk.proj, "title": "motor-driver"})
        proj_a = "motor-driver"   # a project is named by its title; each machine has its own folder of it
        say(f"hubs up: Bench :{bench.port} (pid {bench.proc.pid}), Desk :{desk.port} (pid {desk.proc.pid}); project.add: {json.dumps(pa)[:120]} / {json.dumps(pb)[:120]}")

        # ---- link: before the machines are linked no member can run elsewhere, and the refusal says why ----
        r = bench.rpc("swarm.create", {"project": proj_a, "topic": "too early", "members": [{"provider": "claude", "role": "a"}, {"provider": "claude", "role": "b", "machine": "Desk"}]})
        check("no machine is linked" in error_of(r), "an unlinked machine is refused in plain words", json.dumps(r)[:300])
        say(f"      Bench said: {error_of(r)}")

        code = bench.rpc("machines.code")["code"]
        pair = desk.rpc("machines.pair", {"address": f"http://127.0.0.1:{bench.port}", "code": code})
        req = wait_for("the pairing request on Bench", lambda: (bench.rpc("machines.requests").get("requests") or [None])[0], 20, 0.2)
        bench.rpc("machines.approve", {"request": req["id"]})
        first_req = req["id"]
        check(bool(wait_for("Desk linked", lambda: desk.rpc("machines.attempt", {"attempt": pair["attempt"]}).get("state") == "linked", 20, 0.2)), "Desk and Bench are linked (signed peering)")
        wait_for("Bench sees Desk", lambda: any(x.get("name") == "Desk" for x in bench.rpc("mesh.machines", {"refresh": True}).get("machines") or []), 30)
        wait_for("Desk sees Bench", lambda: any(x.get("name") == "Bench" for x in desk.rpc("mesh.machines", {"refresh": True}).get("machines") or []), 30)
        places = wait_for("Bench offers Desk", lambda: [p for p in bench.rpc("swarm.list", {}).get("machines") or [] if p.get("label") == "Desk"], 30)
        check(bool(places) and places[0].get("ok") is True, "Bench offers Desk as a place a member may run", json.dumps(places))
        r = bench.rpc("swarm.create", {"project": proj_a, "topic": "wrong name", "members": [{"provider": "claude", "role": "a"}, {"provider": "claude", "role": "b", "machine": "Shed"}]})
        check('no linked machine is called "Shed"' in error_of(r) and "Desk" in error_of(r), "a machine that is not linked is refused, and the linked ones are named", json.dumps(r)[:300])
        say(f"      Bench said: {error_of(r)}")

        # ---- one board ----
        topic = "trip threshold"
        r = bench.rpc("swarm.create", {"project": proj_a, "topic": topic, "goal": "Agree the overcurrent trip threshold and land it in src/motor.rs.",
                                       "members": [{"provider": "claude", "role": "builder"}, {"provider": "claude", "role": "critic", "machine": "Desk"}, {"provider": "claude", "role": "tester", "machine": "Desk"}]})
        room = r.get("room", "")
        WEB_ROOM[0] = room
        check(bool(room) and not r.get("failed"), "a swarm with one member on Bench and two on Desk starts", json.dumps(r)[:400])
        ba = wait_for("Bench's board with three members", lambda: (lambda b: b if len(b.get("members", [])) == 3 and all(m.get("state") not in ("connecting",) for m in b["members"]) else None)(bench.board(room)), 60)
        bd = wait_for("Desk's copy level with Bench", lambda: (lambda b: b if level(bench, desk, room) else None)(desk.board(room)), 60)
        check(bool(ba and bd), "the swarm is one room on both machines, under the same id", f"room {room}")
        ba, bd = bench.board(room), desk.board(room)
        check([m.get("label") for m in ba["members"]] == ["builder", "critic@Desk", "tester@Desk"], "on Bench: a member here is plain, a member on Desk is name@Desk", str([m.get("label") for m in ba["members"]]))
        check([m.get("label") for m in bd["members"]] == ["builder@Bench", "critic", "tester"], "on Desk: the same members, seen from there", str([m.get("label") for m in bd["members"]]))
        check(ba["room"].get("sync", {}).get("role") == "home" and bd["room"].get("sync", {}).get("role") == "replica", "Bench is the swarm's home, Desk holds a copy", json.dumps([ba["room"].get("sync"), bd["room"].get("sync")])[:300])
        t_builder = member(ba, "builder")["thread"]
        t_critic, t_tester = member(bd, "critic")["thread"], member(bd, "tester")["thread"]
        say(f"      room {room}; builder {t_builder} on Bench; critic {t_critic}, tester {t_tester} on Desk")
        time.sleep(4)  # the members' first turns (their briefs) end

        # ---- both ways ----
        tool(bench, t_builder, "room_post", {"room": room, "text": "Idea: trip at 4.2 A, the FET's SOA at 60 C.", "tags": ["idea"]})
        check(bool(wait_for("builder's post on Desk", lambda: any("trip at 4.2 A" in t for t in texts(desk.board(room))), 40)), "a post by a member on Bench reaches Desk's board")
        tool(desk, t_critic, "room_post", {"room": room, "text": "Critique: 4.2 A leaves no margin for the inrush; 3.8 A with a 2 ms blanking window.", "tags": ["critique"]})
        got = wait_for("critic's post on Bench", lambda: [p for p in bench.board(room)["posts"] if "inrush" in p.get("text", "")], 40)
        check(bool(got) and len(got) == 1 and got[0].get("label") == "critic@Desk", "a post by a member on Desk is on Bench's board once, as critic@Desk", json.dumps(got)[:300])
        desk.rpc("swarm.post", {"room": room, "text": "From the desk: keep the blanking window under 3 ms."})
        got = wait_for("the person's post from Desk on Bench", lambda: [p for p in bench.board(room)["posts"] if "From the desk" in p.get("text", "")], 40)
        check(bool(got) and len(got) == 1 and got[0].get("from") == "you", "the person's post made on Desk is on Bench's board once, as theirs", json.dumps(got)[:300])
        check(bool(wait_for("level", lambda: level(bench, desk, room), 40)), "both boards: the same posts in the same order")

        # ---- one holder ----
        tool(bench, t_builder, "room_post", {"room": room, "text": "I take the threshold constant.", "tags": ["claim"], "files": ["src/motor.rs"]})
        c1 = wait_for("builder holds src/motor.rs", lambda: [c for c in bench.board(room)["claims"] if c.get("name") == "builder" and c.get("state") == "held"], 40)
        check(bool(c1), "builder@Bench claims src/motor.rs and holds it")
        tool(desk, t_critic, "room_post", {"room": room, "text": "I would take the same file for the blanking window.", "tags": ["claim"], "files": ["src/motor.rs"]})
        c2 = wait_for("critic waits", lambda: [c for c in bench.board(room)["claims"] if c.get("name") == "critic"], 40)
        check(bool(c2) and c2[0].get("state") == "waiting" and c2[0].get("holder") == "builder", "critic@Desk claims the same file and waits for builder: no second holder", json.dumps(c2)[:300])
        wait_for("Desk shows both claims", lambda: len(desk.board(room)["claims"]) == 2, 40)
        for m in (bench, desk):
            cl = m.board(room)["claims"]
            check(sorted(c.get("state") for c in cl) == ["held", "waiting"], f"{m.name}'s board: one claim held, one waiting", json.dumps(cl)[:400])
        say(f"      Desk's board says: {[c.get('line') for c in desk.board(room)['claims']]}")
        if screen is None:
            screen = Screen(run_dir)
        screen.shot(bench, room, "bench-board")
        web_shot(bench, topic, "bench-board")
        screen.shot(desk, room, "desk-board")
        web_shot(desk, topic, "desk-board")
        # Add member, with Desk answering: the picker offers This machine and Desk
        screen.shot(bench, room, "bench-add-member-live", extra=[{"action": ["swarm-add-open", ""]}, {"wait": 1200}])
        web_shot(bench, topic, "bench-add-member-live", add=True)
        tool(bench, t_builder, "room_post", {"room": room, "text": "Done: TRIP_MA is 3800.", "tags": ["done"], "reply": c1[0]["post"]})
        c3 = wait_for("critic holds it now", lambda: [c for c in bench.board(room)["claims"] if c.get("name") == "critic" and c.get("state") == "held"], 60)
        check(bool(c3) and len(bench.board(room)["claims"]) == 1, "builder's done passes the file on: critic@Desk holds it, alone", json.dumps(bench.board(room)["claims"])[:300])
        check(bool(wait_for("Desk shows critic's claim held", lambda: [c.get("state") for c in desk.board(room)["claims"]] == ["held"], 60)), "Desk's board shows the same single holder")

        # ---- controls from the other machine ----
        r = desk.rpc("swarm.act", {"room": room, "action": "add", "provider": "claude", "role": "scribe"})
        check(not error_of(r), "the person adds a member from Desk", json.dumps(r)[:300])
        got = wait_for("scribe on both boards", lambda: member(bench.board(room), "scribe").get("label") == "scribe@Desk" and member(desk.board(room), "scribe").get("label") == "scribe", 60)
        check(bool(got), "the member added from Desk runs on Desk: scribe@Desk on Bench, scribe on Desk")
        t_scribe = member(desk.board(room), "scribe").get("thread", "")
        r = desk.rpc("swarm.act", {"room": room, "action": "pause"})
        check(bool(wait_for("paused on both", lambda: bench.board(room)["room"]["state"] == "paused" and desk.board(room)["room"]["state"] == "paused", 40)), "Pause pressed on Desk pauses the swarm on its home, and both boards say so", json.dumps(r)[:200])
        desk.rpc("swarm.act", {"room": room, "action": "resume"})
        check(bool(wait_for("active on both", lambda: bench.board(room)["room"]["state"] == "active" and desk.board(room)["room"]["state"] == "active", 40)), "Resume pressed on Desk resumes it")
        time.sleep(3)

        # ---- Desk away ----
        say(f"stopping Desk's hub (pid {desk.proc.pid})")
        desk.stop()
        bench.rpc("swarm.post", {"room": room, "text": "While Desk is away: use 3.8 A."})
        bench.rpc("swarm.post", {"room": room, "text": "And keep the blanking window at 2 ms."})
        got = wait_for("Bench says reconnecting", lambda: bench.board(room)["room"]["sync"].get("state") in ("reconnecting", "offline") and bench.board(room)["room"]["sync"], 40)
        check(bool(got) and got.get("tone") == "warn", "Bench notices at once: the board says it is reconnecting to Desk", json.dumps(got)[:300])
        say(f"      Bench's board says: {got and got.get('say')}")
        screen.shot(bench, room, "bench-reconnecting")
        web_shot(bench, topic, "bench-reconnecting")
        got = wait_for("Bench says offline", lambda: bench.board(room)["room"]["sync"].get("state") == "offline" and bench.board(room), 100, 2)
        check(bool(got), "after a minute Bench says Desk is offline")
        if got:
            say(f"      Bench's board says: {got['room']['sync'].get('say')}")
            check(member(got, "critic").get("state") == "offline" and "offline" in member(got, "critic").get("reachSay", ""), "a member on Desk is shown offline, not in a state it may have left", json.dumps(member(got, "critic"))[:300])
            cl = [c for c in got["claims"] if c.get("name") == "critic"]
            check(bool(cl) and cl[0].get("state") == "held" and "out of reach" in cl[0].get("say", ""), "the claim held on Desk says its holder cannot be asked", json.dumps(cl)[:300])
            say(f"      the claim says: {cl and cl[0].get('line')}")
            say(f"      inspecting critic says: {member(got, 'critic').get('about')}")
        screen.shot(bench, room, "bench-desk-offline")
        web_shot(bench, topic, "bench-desk-offline")
        screen.shot(bench, room, "bench-add-member", extra=[{"action": ["swarm-add-open", ""]}, {"wait": 1200}])
        web_shot(bench, topic, "bench-add-member", add=True)
        # by now the machine finder has stopped listing Desk: the board still calls it by its name, and the picker still shows it
        late = bench.board(room)
        txt = json.dumps([late["room"].get("sync"), late.get("members"), late.get("claims")])
        check("Desk" in txt and not any(m.get("machine", "").startswith("p") and len(m.get("machine", "")) == 17 for m in late.get("members", [])) and " is offline" in txt and "Desk is offline" in txt,
              "long after it went away the board still names Desk, not its link", txt[:400])
        places = late["room"].get("machines") or []
        check(any("Desk" in json.dumps(x) for x in places), "Add member still lists Desk, as a machine that does not answer", json.dumps(places)[:300])
        r = bench.rpc("swarm.act", {"room": room, "action": "add", "provider": "claude", "role": "late", "machine": "Desk"})
        check(bool(error_of(r)) and len(bench.board(room)["members"]) == 4, "adding a member on the machine that is away is refused, and nothing is half-added", json.dumps(r)[:300])
        check("Desk" in error_of(r) and ("away" in error_of(r) or "offline" in error_of(r)) and "no machine is linked" not in error_of(r), "the refusal says Desk is away, not that nothing is linked", error_of(r)[:300])
        say(f"      Bench said: {error_of(r)}")
        before = ids(bench.board(room))
        say("starting Desk's hub again")
        desk.start()
        got = wait_for("Desk level with Bench again", lambda: level(bench, desk, room), 120, 1)
        check(bool(got) and got[:len(before)] == before, "Desk is back: it has every post made while it was away, once, in order", f"{len(before)} before")
        td = texts(desk.board(room))
        check(td.count("While Desk is away: use 3.8 A.") == 1 and td.count("And keep the blanking window at 2 ms.") == 1, "nothing is on Desk's board twice")
        got = wait_for("Bench says Desk is back", lambda: (lambda s: s if s.get("state") == "live" and "is back" in s.get("say", "") and "Caught up" in s.get("say", "") else None)(bench.board(room)["room"]["sync"]), 90, 1)
        check(bool(got) and got.get("tone") == "ok", "Bench says Desk is back and caught up", json.dumps(bench.board(room)["room"]["sync"])[:300])
        say(f"      Bench's board says: {got and got.get('say')}")
        screen.shot(bench, room, "bench-desk-back")
        web_shot(bench, topic, "bench-desk-back")
        check([c.get("state") for c in bench.board(room)["claims"] if c.get("name") == "critic"] == ["held"], "the claim held on Desk outlived the short outage: it is still critic's, and nobody else's")

        # ---- Bench away: the copy keeps what is posted, and says it waits ----
        say(f"stopping Bench's hub (pid {bench.proc.pid})")
        bench.stop()
        desk.rpc("swarm.post", {"room": room, "text": "Posted on Desk while Bench is away (1 of 2)."})
        tool(desk, t_tester, "room_post", {"room": room, "text": "Test plan while Bench is away: sweep 3.6 to 4.0 A at 25 and 60 C.", "tags": ["idea"]})
        desk.rpc("swarm.post", {"room": room, "text": "Posted on Desk while Bench is away (2 of 2)."})
        got = wait_for("three posts wait on Desk", lambda: (lambda b: b if len([p for p in b["posts"] if p.get("pending")]) == 3 else None)(desk.board(room)), 60)
        check(bool(got), "posts made on Desk while its home is away are kept and shown as waiting", json.dumps([p for p in desk.board(room)["posts"] if p.get("pending")])[:300])
        if got:
            check(all(p.get("pendingSay") == "Waiting for Bench" for p in got["posts"] if p.get("pending")), "each says what it waits for: Bench")
            say(f"      Desk's board says: {got['room']['sync'].get('say')}")
            check(got["room"]["sync"].get("state") in ("reconnecting", "offline") and got["room"]["sync"].get("pending") == 3, "Desk's board says its home does not answer, and that three posts wait", json.dumps(got["room"]["sync"])[:300])
        r = desk.rpc("swarm.act", {"room": room, "action": "pause"})
        check("Bench" in error_of(r), "a control pressed on Desk while its home is away is refused in plain words, not lost", json.dumps(r)[:300])
        say(f"      Desk said: {error_of(r)}")
        screen.shot(desk, room, "desk-home-away")
        web_shot(desk, topic, "desk-home-away")
        say("starting Bench's hub again")
        bench.start()
        got = wait_for("Desk's outbox empty and boards level", lambda: (lambda b: level(bench, desk, room) if not [p for p in b["posts"] if p.get("pending")] else None)(desk.board(room)), 150, 1)
        check(bool(got), "Bench is back: the posts that waited on Desk are logged, and nothing waits")
        ta = texts(bench.board(room))
        order = [ta.index(x) if x in ta else -1 for x in ("Posted on Desk while Bench is away (1 of 2).", "Test plan while Bench is away: sweep 3.6 to 4.0 A at 25 and 60 C.", "Posted on Desk while Bench is away (2 of 2).")]
        check(all(ta.count(x) == 1 for x in ta if "while Bench is away" in x) and -1 not in order and order == sorted(order), "each is on the home's board once, in the order it was made", str(order))
        got = wait_for("Desk says Bench is back", lambda: (lambda s: s if s.get("state") == "live" and "is back" in s.get("say", "") else None)(desk.board(room)["room"]["sync"]), 60, 1)
        check(bool(got), "Desk says Bench is back and nothing waits", json.dumps(desk.board(room)["room"]["sync"])[:300])
        say(f"      Desk's board says: {got and got.get('say')}")
        screen.shot(desk, room, "desk-home-back")
        web_shot(desk, topic, "desk-home-back")
        wait_for("Bench hears Desk's members again", lambda: member(bench.board(room), "critic").get("reach") == "live", 90, 1)

        # ---- guard: twelve posts with no claim, from members on both machines ----
        bench.rpc("swarm.post", {"room": room, "text": "Carry on: settle the number."})
        time.sleep(2)
        order = [(bench, t_builder, "builder"), (desk, t_critic, "critic"), (desk, t_tester, "tester"), (desk, t_scribe, "scribe")]
        chatter = []
        for i in range(12):
            m, th, who = order[i % 4] if i < 8 else order[1 + (i % 3)]   # builder twice only: nobody passes the per-member rate
            text = f"Round {i + 1} from {who}: " + ["measure the inrush on the scope first", "the datasheet figure is typical, not maximum", "a thermal sweep would settle the derating", "minutes so far: no number agreed yet",
                                                      "shunt tolerance moves the trip point by two percent", "the comparator hysteresis is not in the budget", "cold start draws the most current", "noted, still open",
                                                      "firmware filter or analog filter is undecided", "the layout puts the shunt far from the amplifier", "recording the open points again", "no bench data backs either number"][i]
            chatter.append(text)
            tool(m, th, "room_post", {"room": room, "text": text})
            wait_for(f"post {i + 1} on the home's board", lambda: any(p.get("text") == text for p in bench.board(room)["posts"]), 40, 0.4)
        got = wait_for("the home pauses the swarm", lambda: (lambda b: b if b["room"]["state"] == "paused" else None)(bench.board(room)), 60)
        check(bool(got) and got["room"].get("reason") == "chatter", "the chatter guard, on the home, pauses the swarm over posts from both machines", json.dumps(bench.board(room)["room"])[:300])
        if got:
            notes = [p["text"] for p in got["posts"] if p.get("guard") and "Paused:" in p.get("text", "")]
            check(len(notes) == 1 and "@Desk's" in notes[0], "one pause, and it names the member whose post tripped it and its machine", json.dumps(notes)[:400])
            say(f"      the guard said: {notes and notes[0]}")
            tb = [p.get("text") for p in got["posts"]]
            check(all(tb.count(x) == 1 for x in chatter), "no post was counted twice: each of the twelve is on the board once")
        check(bool(wait_for("Desk shows the pause", lambda: desk.board(room)["room"]["state"] == "paused" and level(bench, desk, room), 60)), "Desk's board shows the same pause and the same posts")
        screen.shot(bench, room, "bench-guard-pause")
        web_shot(bench, topic, "bench-guard-pause")
        screen.shot(desk, room, "desk-guard-pause")
        web_shot(desk, topic, "desk-guard-pause")
        desk.rpc("swarm.act", {"room": room, "action": "resume"})
        check(bool(wait_for("resumed", lambda: bench.board(room)["room"]["state"] == "active" and desk.board(room)["room"]["state"] == "active", 40)), "the person resumes it from Desk")

        # ---- synthesis, from the other machine ----
        tool(desk, t_critic, "room_post", {"room": room, "text": "Done: blanking window is 2 ms.", "tags": ["done"]})
        check(bool(wait_for("no claim left", lambda: bench.board(room)["claims"] == [], 60)), "critic@Desk's done lets its file go on the home")
        # (a swarm that is over leaves the web sidebar: each web client opens the board now and saves it once the synthesis is on it)
        web_done = [web_shot_start(bench, topic, "bench-done", "done"), web_shot_start(desk, topic, "desk-done", "done")]
        time.sleep(12)
        tool(desk, t_tester, "room_post", {"room": room, "text": "Synthesis: trip at 3.8 A with a 2 ms blanking window; src/motor.rs carries TRIP_MA = 3800. Decided on the board by builder, critic and tester.", "tags": ["synthesis"]})
        got = wait_for("done on both", lambda: bench.board(room)["room"]["state"] == "done" and desk.board(room)["room"]["state"] == "done", 60)
        check(bool(got), "a member on Desk posts the synthesis: the swarm is done on both machines")
        final = wait_for("level at the end", lambda: level(bench, desk, room), 60)
        ba, bd = bench.board(room), desk.board(room)
        check(bool(final) and len(set(final)) == len(final), f"at the end both boards hold the same {len(final or [])} posts, in the same order, none twice")
        # every claim here ended with its holder's done (no machine was away for the 15 minutes a lapse takes): the board never says one lapsed
        said = [p.get("text", "") for b in (ba, bd) for p in b.get("posts", []) if "lapsed" in p.get("text", "")]
        check(not said, "no claim is said to have lapsed: a done lets a file go, and reads as that", json.dumps(said)[:400])
        # the home's own lines about the members, read on the copy: Desk's members are bare there and Bench's are name@Bench, as on its chips
        hub_bd = [p.get("text", "") for p in bd.get("posts", []) if p.get("guard")]
        hub_ba = [p.get("text", "") for p in ba.get("posts", []) if p.get("guard")]
        check(not any("@Desk" in t.split(" Goal: ")[0] for t in hub_bd) and any("builder@Bench" in t for t in hub_bd) and any("scribe's" in t for t in hub_bd),
              "on Desk the board's own lines name Desk's members bare and Bench's as name@Bench", json.dumps([t for t in hub_bd if "@" in t])[:500])
        check(any("critic@Desk" in t for t in hub_ba) and not any("builder@Bench" in t for t in hub_ba), "on Bench the same lines are as Bench wrote them", json.dumps([t for t in hub_ba if "@" in t])[:300])
        syn = [p for p in ba["posts"] if "synthesis" in (p.get("tags") or [])]
        check(len(syn) == 1 and syn[0].get("label") == "tester@Desk", "the synthesis is on the home's board once, as tester@Desk", json.dumps(syn)[:300])
        check(texts(ba) == texts(bd), "post for post the two boards read the same")
        screen.shot(bench, room, "bench-done")
        screen.shot(desk, room, "desk-done")
        for w in web_done:
            web_shot_end(w, 180)
        json.dump({"room": room, "bench": ba, "desk": bd}, open(os.path.join(OUT, "boards.json"), "w"), indent=1)

        # ---- a crowded board with long names: a machine called as a Mac names itself, a long role, seven members on both machines ----
        # (a third machine of the person's, linked as Desk was: Bench then offers two machines in Add member)
        LONG = "backplane-mac01s-Mac-mini.local"
        mini = Machine(run_dir, LONG)
        extra_hubs.append(mini)
        mini.start()
        for k, v in (("onboard.done", "1"), ("onboard.uber", "1"), ("restart.continue", "off")):
            mini.rpc("setting.set", {"key": k, "value": v})
        mini.rpc("project.add", {"path": mini.proj, "title": "motor-driver"})
        code = bench.rpc("machines.code")["code"]
        pair = mini.rpc("machines.pair", {"address": f"http://127.0.0.1:{bench.port}", "code": code})
        req = wait_for("its pairing request on Bench", lambda: ([q for q in bench.rpc("machines.requests").get("requests") or [] if q.get("id") != first_req] or [None])[-1], 20, 0.2)
        bench.rpc("machines.approve", {"request": req["id"]})
        wait_for("it is linked", lambda: mini.rpc("machines.attempt", {"attempt": pair["attempt"]}).get("state") == "linked", 20, 0.2)
        wait_for("it sees Bench", lambda: any(x.get("name") == "Bench" for x in mini.rpc("mesh.machines", {"refresh": True}).get("machines") or []), 30)
        named = wait_for("Bench offers the long-named machine", lambda: [p for p in bench.rpc("swarm.list", {}).get("machines") or [] if p.get("label") == LONG and p.get("ok")], 60)
        check(bool(named), "a third machine with a long name is linked and offered", json.dumps(bench.rpc("swarm.list", {}).get("machines"))[:400])
        there = LONG
        extra_hubs.append(desk)
        desk = mini   # the crowded swarm's other machine
        topic2 = "thermal derating review"
        roles = [("layout", ""), ("firmware-safety-reviewer-for-overcurrent-and-thermal-derating", there), ("bench-measurements", there), ("datasheet-reader", ""),
                 ("supply-chain-second-source-check", there), ("test-plan", ""), ("minutes", there)]
        r = bench.rpc("swarm.create", {"project": proj_a, "topic": topic2, "goal": "Decide the derating curve for the output stage above 60 C and who measures what, with the datasheet limits and the bench data side by side.",
                                       "members": [dict({"provider": "claude", "role": ro}, **({"machine": ma} if ma else {})) for ro, ma in roles]})
        room2 = r.get("room", "")
        check(bool(room2) and not r.get("failed"), "a swarm of seven, three here and four on the long-named machine, starts", json.dumps(r)[:400])
        if room2:
            WEB_ROOM[0] = room2
            b2 = wait_for("its board with seven members", lambda: (lambda b: b if len(b.get("members", [])) == 7 else None)(bench.board(room2)), 90)
            wait_for("the copy level", lambda: level(bench, desk, room2) or len(desk.board(room2).get("members", [])) == 7, 60)
            time.sleep(4)
            if b2:
                here = [m for m in b2["members"] if not m.get("machine")]
                away = [m for m in desk.board(room2)["members"] if not m.get("machine")]
                if here and away:
                    tool(bench, here[0]["thread"], "room_post", {"room": room2, "text": "Idea: derate linearly from 100 % at 60 C to 55 % at 105 C; the copper pour under Q3 is the limit, not the FET.", "tags": ["idea"]})
                    tool(desk, away[0]["thread"], "room_post", {"room": room2, "text": "I take the thermal model and its test.", "tags": ["claim"], "files": ["firmware/src/protection/overcurrent_and_thermal_derating_curve.rs", "firmware/tests/derating_curve_matches_bench_measurements.rs"]})
                    tool(desk, away[1]["thread"], "room_post", {"room": room2, "text": "Critique: the bench data stops at 85 C, so the last 20 C of that line is a guess. I can run the chamber to 105 C.", "tags": ["critique"]})
                    wait_for("the claim on Bench", lambda: bench.board(room2)["claims"], 40)
                    wait_for("level", lambda: level(bench, desk, room2), 40)
            b2a, b2d = bench.board(room2), desk.board(room2)
            check(len(b2a.get("members", [])) == 7 and len(b2d.get("members", [])) == 7 and sum(1 for m in b2a["members"] if m.get("machine")) == 4, "seven members on both boards, four of them named on the other machine", str([m.get("label") for m in b2a.get("members", [])]))
            screen.shot(bench, room2, "bench-crowded")
            web_shot(bench, topic2, "bench-crowded")
            screen.shot(desk, room2, "desk-crowded")
            web_shot(desk, topic2, "desk-crowded")
            screen.shot(bench, room2, "bench-crowded-add", extra=[{"action": ["swarm-add-open", ""]}, {"wait": 1200}])
            web_shot(bench, topic2, "bench-crowded-add", add=True)
    finally:
        if screen is not None:
            screen.close()
        bench.stop()
        desk.stop()
        for m in extra_hubs:
            m.stop()
    for png, what in SHOTS:
        say(f"shot  {png}  ({what})")
    say(f"{'FAILED: ' + '; '.join(FAILED) if FAILED else 'all steps ok'}")
    sys.exit(1 if FAILED else 0)


if __name__ == "__main__":
    main()
