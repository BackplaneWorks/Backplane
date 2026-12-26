#!/usr/bin/env python3
"""A home move with a big log over a slow connection that is cut in the middle, on two temp-home hubs. Nothing of the person's is touched.

  cuts.py HUB_A HUB_B WORK [--mb 60] [--delay 30] [--cuts 6] [--kill-b] [--kill-a] [--seed 1] [--once] [--off A|B|AB]

Each hub knows the other only by the address of a proxy here, which holds every byte back for half the round trip (--delay, ms) and, at --cuts
random places of the log's copying, drops every connection and refuses new ones for up to three seconds. --kill-b also kills the receiver once
and starts it again, --kill-a the sender (the move is then asked for again). HUB_A and HUB_B may be different builds. At the end the lines on B
are compared with A's byte for byte, in order and number. Prints one JSON line with the times; exit 1 when a check failed.
"""
import argparse, asyncio, hashlib, json, os, random, signal, subprocess, sys, threading, time
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../pairing"))
from proto import Hub, check, finish  # noqa: E402
from settings_revoke import View  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("a"); ap.add_argument("b"); ap.add_argument("work")
ap.add_argument("--mb", type=float, default=60); ap.add_argument("--delay", type=float, default=30); ap.add_argument("--cuts", type=int, default=6)
ap.add_argument("--kill-b", action="store_true"); ap.add_argument("--kill-a", action="store_true"); ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--once", action="store_true", help="press once (a sender from before this starts two moves on two presses)")
ap.add_argument("--off", default="", help="A, B or AB: started with BACKPLANE_MOVE_ONE_BY_ONE=1")
ap.add_argument("--port", type=int, default=4390)
O = ap.parse_args()
rnd = random.Random(O.seed)
PORT = {"A": O.port, "B": O.port + 1}; VIA = {"A": O.port + 2, "B": O.port + 3}  # the other hub reaches A at VIA["A"]
BIN = {"A": O.a, "B": O.b}; LINK = "aaaa0000000000000000000000004391"; SECRET = "ab" * 32
procs = {}


class Proxy:
    """The connection between the two hubs: every byte `delay` / 2 late, all of it cut on demand."""
    def __init__(self):
        self.loop = asyncio.new_event_loop(); self.open = set(); self.down = 0.0; self.bytes = 0; self.dropped = 0
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        asyncio.set_event_loop(self.loop)
        for n in PORT:
            self.loop.run_until_complete(asyncio.start_server(lambda r, w, n=n: self.serve(r, w, PORT[n]), "127.0.0.1", VIA[n]))
        self.loop.run_forever()

    async def serve(self, r, w, port):
        if time.time() < self.down:
            w.transport.abort(); return
        try:
            r2, w2 = await asyncio.open_connection("127.0.0.1", port)
        except OSError:
            w.transport.abort(); return
        pair = (w, w2); self.open.add(pair)
        await asyncio.gather(self.pump(r, w2), self.pump(r2, w), return_exceptions=True)
        self.open.discard(pair)
        for x in pair:
            x.transport.abort()

    async def pump(self, r, w):
        q = asyncio.Queue(256)

        async def out():
            while True:
                due, b = await q.get()
                if due > time.time():
                    await asyncio.sleep(due - time.time())
                if b is None:
                    w.close(); return
                w.write(b); await w.drain()
        t = asyncio.ensure_future(out())
        try:
            while True:
                b = await r.read(65536)
                self.bytes += len(b)
                await q.put((time.time() + O.delay / 2000, b or None))
                if not b:
                    break
            await t
        finally:
            t.cancel()

    def cut(self, seconds):
        def do():
            self.down = time.time() + seconds
            for p in list(self.open):
                self.dropped += 1
                for x in p:
                    x.transport.abort()
        self.loop.call_soon_threadsafe(do)


def seed(name, other):
    home = os.path.join(O.work, name); os.makedirs(os.path.join(home, "secrets/peers"), mode=0o700, exist_ok=True)
    p = os.path.join(home, "secrets/peers", LINK)
    with open(p, "w") as f:
        json.dump({"secret": SECRET}, f)
    os.chmod(p, 0o600)
    at = int(time.time()) - 1000
    with open(os.path.join(home, "events.jsonl"), "w") as f:
        for e in [{"$": "PeerSet", "id": LINK, "name": f"hub-{other.lower()}", "url": f"http://127.0.0.1:{VIA[other]}", "revoked": False, "at": at}, {"$": "SettingSet", "key": f"peer.own.{LINK}", "value": "pair", "at": at}]:
            f.write(json.dumps(e, separators=(",", ":")) + "\n")


def start(name):
    home = os.path.join(O.work, name); agents = os.path.join(O.work, "agents"); os.makedirs(agents, exist_ok=True)
    cl = os.path.join(agents, "claude")
    if not os.path.exists(cl):
        with open(cl, "w") as f:
            f.write("#!/bin/sh\n[ \"$1\" = auth ] && { echo '{\"loggedIn\":true,\"email\":\"standin@example.com\"}'; exit 0; }\nexit 1\n")
        os.chmod(cl, 0o755)
    env = dict(os.environ, BACKPLANE_AGENTS=agents, BACKPLANE_NO_UPDATE="1", BACKPLANE_NAME=f"hub-{name.lower()}", BACKPLANE_BOTS_DIR=os.path.join(home, "botsdir"), BACKPLANE_UBER_GRACE="600", BACKPLANE_COMPACT_TRIGGER_MB="100000", BACKPLANE_URL=f"http://127.0.0.1:{VIA[name]}", HOME=os.path.join(O.work, f"home-{name}"),
               http_proxy="http://127.0.0.1:9", https_proxy="http://127.0.0.1:9", ALL_PROXY="http://127.0.0.1:9", no_proxy="127.0.0.1,localhost")
    env["BACKPLANE_MOVE_ONE_BY_ONE"] = "1" if name in O.off else ""
    for k in ("DISPLAY", "WAYLAND_DISPLAY", "BACKPLANE_HOOK_URL", "BACKPLANE_HTTPS_PORT"):
        env.pop(k, None)
    os.makedirs(env["HOME"], exist_ok=True)
    log = open(os.path.join(O.work, f"{name}.log"), "a")
    procs[name] = subprocess.Popen([BIN[name], "--home", home, "--port", str(PORT[name]), "--host", "127.0.0.1", "--no-tailscale", "--foreground", "--headless"], env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    tok = os.path.join(home, "token")
    for _ in range(600):
        if os.path.exists(tok):
            break
        time.sleep(0.1)
    h = Hub(f"http://127.0.0.1:{PORT[name]}", open(tok).read().strip()); h.home = home
    assert h.wait_up(120), f"{name} did not start"
    return h


def stop(name, kill=False):
    p = procs.pop(name, None)
    if p:
        p.kill() if kill else p.terminate()
        try:
            p.wait(30)
        except subprocess.TimeoutExpired:
            p.kill(); p.wait()


def rpc(hub, m, p=None):
    v = View(hub)
    try:
        v.next += 1; i = v.next
        v.send({"id": i, "m": m, "p": p or {}})
        r = v.until(lambda j: str(j.get("id")) == str(i))
        return r["result"] if isinstance(r, dict) and isinstance(r.get("result"), dict) else r
    finally:
        v.close()


def wait(f, seconds=60, every=0.5):
    end = time.time() + seconds
    while time.time() < end:
        try:
            v = f()
            if v:
                return v
        except Exception:
            pass
        time.sleep(every)
    return None


WORDS = "board net trace via pad layer copper route check review the a fix power ground signal clock reset gate file change build test error result agent thread message part value".split()


def made(mb):
    """A log's worth of messages: words, some never the same, the characters a log has to keep, and a long line now and then."""
    out, size, i = [], 0, 0
    while size < mb * 1e6:
        n = 60000 if i % 997 == 5 else rnd.choice((80, 400, 1500, 4000)); t = []; k = 0
        while k < n:
            w = rnd.choice(WORDS) + ("%x" % rnd.getrandbits(40) if rnd.random() < .25 else ""); t.append(w); k += len(w) + 1
        s = json.dumps({"$": "MessagePosted", "thread": "tb", "msg": f"made{i}", "role": "assistant" if i % 2 else "user", "text": " ".join(t) + " \u00e4\u20ac\U0001f600 \"q\" \\ \t\n", "at": 1766000000 + i}, separators=(",", ":"), ensure_ascii=i % 3 == 0)
        out.append(s); size += len(s.encode()) + 1; i += 1
    return out


def of(name):
    """The made lines a hub's log holds, as bytes, in order."""
    with open(os.path.join(O.work, name, "events.jsonl"), "rb") as f:
        return [x.rstrip(b"\n") for x in f if b'"msg":"made' in x]


def main():
    os.makedirs(O.work, exist_ok=True)
    lines = [json.dumps({"$": "ThreadCreated", "id": "tb", "project": "", "title": "made", "provider": "claude", "model": "", "at": 1766000000}, separators=(",", ":"))] + made(O.mb)
    seed("A", "B"); seed("B", "A")
    # a hub runs only on a home it made itself: made small, then the log grows while it is stopped
    start("A"); stop("A")
    with open(os.path.join(O.work, "A", "events.jsonl"), "a") as f:
        f.write("".join(x + "\n" for x in lines))
    px = Proxy(); A, B = start("A"), start("B")
    bub = rpc(A, "bots.create", {"name": "Bub"}).get("bot"); rpc(A, "bots.uber", {"bot": bub}); time.sleep(3)
    # B fetches what is new in A's log for its own list of A's threads: done before the move, so the times are the move's
    for _ in range(120):
        n = px.bytes; time.sleep(2)
        if px.bytes - n < 20000:
            break
    before = px.bytes

    def go():
        return wait(lambda: rpc(A, "home.move", {"to": "hub-b"}).get("started") is True or rpc(A, "home.status").get("state") == "moving", 90, 2)
    if not O.once:  # pressed twice at once: one move
        threading.Thread(target=go, daemon=True).start()
    check("the move starts", bool(go()), json.dumps(rpc(A, "home.status"))[:300])
    todo = [(rnd.uniform(.05, .9), "cut") for _ in range(O.cuts)] + ([(rnd.uniform(.3, .6), "b")] if O.kill_b else []) + ([(rnd.uniform(.5, .8), "a")] if O.kill_a else [])
    todo.sort(); t0 = time.time(); t_log = t_end = None; did = []; steps = {}; last = 0; calls = lambda n: sum(1 for x in open(os.path.join(O.work, "A.log"), errors="replace") if f"home move: {n} " in x)
    s = {}
    while time.time() - t0 < 1500:
        try:
            s = rpc(A, "home.status")
        except Exception:
            time.sleep(.2); continue
        now = time.time(); st = s.get("step", ""); steps.setdefault(st, now)
        if s.get("state") in ("done", "failed"):
            break
        if s.get("total") and "events" in str(s.get("note", "")):
            t_log = t_log or now; f = s.get("done", 0) / s["total"]
            if todo and f >= todo[0][0] and f > last:  # (never twice at one place)
                last = f; _, what = todo.pop(0); did.append(f"{what}@{f:.2f}")
                if what == "cut":
                    px.cut(rnd.uniform(.3, 3))
                elif what == "b":
                    stop("B", True); B = start("B")
                else:
                    stop("A", True); A = start("A"); check("the move is asked for again", bool(go()))
        elif t_log and st == "switching" and not t_end:
            t_end = now
        time.sleep(.05)
    check("the move is done", s.get("state") == "done", json.dumps(s)[:400])
    check("all of it went through the slow connection", px.bytes - before > O.mb * 1e6 / 12, f"{px.bytes - before} bytes")
    n = sum("home move: moving devices" in x for x in open(os.path.join(O.work, "A.log"), errors="replace"))
    check("two presses made one move", n == 1 + sum(d[0] == "a" for d in did), str(n))
    if O.cuts:
        check("the connection was cut on the way, at different places", sum(d.startswith("cut") for d in did) >= min(O.cuts, 5), f"{did}")
    peak = {n: round(next(int(x.split()[1]) for x in open(f"/proc/{p.pid}/status") if x.startswith("VmHWM")) / 1024) for n, p in procs.items()} if os.path.isdir("/proc/self") else {}
    a, b = of("A"), of("B"); want = [x.encode() for x in lines[1:]]
    check("A still has every line as it was", a == want)
    check(f"B has the same {len(want)} lines, byte for byte, in order, once", b == want, f"{len(b)} lines, sha256 {hashlib.sha256(b''.join(b)).hexdigest()[:16]} / {hashlib.sha256(b''.join(want)).hexdigest()[:16]}")
    ev = [json.loads(x) for x in open(os.path.join(O.work, "B", "events.jsonl"), errors="replace") if '"$":"UberSet"' in x]
    check("B's uberbot is Bub", bool(ev) and ev[-1].get("bot") == bub)
    print(json.dumps({"mb": round(sum(map(len, want)) / 1e6, 1), "lines": len(want), "delay_ms": O.delay, "did": did, "log_s": round((steps.get("switching", time.time())) - (t_log or t0), 1), "move_s": round(time.time() - t0, 1),
                      "wire_mb": round((px.bytes - before) / 1e6, 1), "peak_mb": peak, "home.log": calls("home.log"), "home.import": calls("home.import")}))
    return finish()


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    try:
        sys.exit(main())
    finally:
        for n in list(procs):
            stop(n)
