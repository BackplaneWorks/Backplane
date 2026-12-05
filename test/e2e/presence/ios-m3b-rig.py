#!/usr/bin/env python3
"""The two-hub rig for the phone's delivery ladder and memory-conflict card (ios-m3b.sh drives it; the hubs are states.py's own: temp
homes on 127.0.0.1, stand-in agents, nothing of the person's touched).

  ios-m3b-rig.py HUB_BIN WORK SCENE

SCENE delivery: hub A (hub-a) and hub B (hub-b) are paired, Bub is A's uberbot and its home is moved to hub-b, as states.py does it. Bub's
  conversation is then, on hub A, the thread `<link>~<id>` on hub-b: a message to it crosses the link, and waits on hub A while hub-b does
  not answer (net/farsend.rs). The rig stops with both hubs up and prints one JSON line (`base`, `port`, `token`, `home`, `thread`: Bub's
  conversation as hub A names it, `home_b`). Commands on stdin, one a line, each answered with one JSON line:
    sleep          hub-b is stopped; answered once hub A's presence says Bub's home does not answer
    wake           hub-b is started again; answered once hub A's presence says awake
    wake-on TEXT   as wake, but only once hub A holds a message whose first line is TEXT as waiting for hub-b (looked for twice a second,
                   then left 10 s so a picture of it can be taken); answered once hub-b is up and hub A holds nothing for the thread
    big            a message over hub-b's size limit (270 000 letters) is sent to the thread over hub A's data socket, as a phone sends
                   (`message.send`); answered with hub A's row once hub-b has refused it
  A message of the phone's is the phone's own press; nothing but `big` is sent from here.
SCENE conflict: hub A alone first, with a memory of the uberbot's edited on two machines in its log: three `UberOp` lines (the form
  state/uber.rs keeps a both-sides edit in: a first value, then two edits that each name the first as what they changed, one from this
  machine and one from hub-b's link), written before hub A starts with hub-b's link as it will be. No request of the hub's makes that pair
  today (a memory saved by a bot carries no `ctx`, so the hub never sees two such saves as a conflict): the lines are the only way to it,
  as test/e2e/transport_ui does. hub-b is then paired under that link's name, so the card says hub-a and hub-b. Prints the same JSON line
  with `uid` and `conflicts` (hub A's `bot.memory.conflicts`); no commands.
Ends, stopping its hubs, when stdin closes. Python 3.9, standard library only.
"""
import json, os, struct, sys, time
SCENE = sys.argv[3] if len(sys.argv) > 3 else "delivery"
sys.argv = sys.argv[:3]
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import states as st  # noqa: E402  (its helpers; its own run is behind __main__)
m = st.m
sys.path.insert(0, os.path.join(HERE, "../pairing"))
from proto import Socket  # noqa: E402


def say(obj):
    print(json.dumps(obj, ensure_ascii=False), flush=True)


class Data(Socket):
    def send(self, obj):
        body, mask = json.dumps(obj).encode(), os.urandom(4); n = len(body)
        head = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n) if n < 65536 else bytes([0x80 | 127]) + struct.pack(">Q", n))
        self.s.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(body)))

    def call(self, method, p=None, seconds=30):
        self.s.settimeout(seconds)
        self.send({"id": 1, "m": method, "p": p or {}})
        try:
            while True:
                op, body = self.frame()
                if op == 8:
                    return None
                if op != 1:
                    continue
                j = json.loads(body)
                if j.get("t") == "reply" and j.get("id") == 1:
                    return j.get("result") if j.get("ok") else {"_error": j.get("error")}
        except (OSError, EOFError, ValueError):
            return None


def ask(hub, method, p=None):
    s = Data(hub, hub.root)
    try:
        s.hello()
        return s.call(method, p)
    finally:
        s.close()


def rows(A, thread):
    return (ask(A, "thread.queue", {"thread": thread}) or {}).get("rows") or []


def delivery():
    st.signed_agents("A", "B")
    A = m.start("A")
    bub = m.rpc(A, "bots.create", {"name": "Bub"}).get("bot")
    m.rpc(A, "bots.uber", {"bot": bub})
    m.wait(lambda: st.presence(A)[0], 20)
    B = m.start("B")
    st.link(A, B)
    m.wait(lambda: (lambda q: q if q and q.get("worksOn") else None)(st.presence(A)[0]), 60)
    pq = m.wait(lambda: st.prompt(A), 30) or {}
    m.rpc(A, "prompt.second_machine.act", {"mid": pq.get("target_mid", ""), "action": "allow_tools"})
    m.wait(lambda: (lambda x: x if x.get("started") else None)(m.rpc(A, "home.move", {"to": "hub-b"})), 60)
    done = m.wait(lambda: (lambda s: s if s.get("state") in ("done", "failed") else None)(m.rpc(A, "home.status")), 180) or {}
    pa = m.wait(lambda: (lambda q: q if q and q.get("home", {}).get("here") is False and q.get("state") == "awake" else None)(st.presence(A)[0]), 60) or {}
    thread = m.wait(lambda: next((b["thread"] for b in (ask(A, "bots.list") or {}).get("bots", [])
                                 if b.get("uber") and "~" in b.get("thread", "")), None), 60)
    if not thread:
        raise RuntimeError("data/1 bots.list has no remote chat thread")
    m.rpc(A, "setting.set", {"key": "onboard.done", "value": "1"})
    say({"hold": "delivery", "base": A.base, "port": m.PORTS["A"], "token": A.root, "home": A.home, "home_b": B.home, "thread": thread,
         "moved": done.get("state"), "presence": pa})
    for line in sys.stdin:
        cmd, _, arg = line.strip().partition(" ")
        if cmd == "sleep":
            m.stop("B")
            ps = m.wait(lambda: (lambda q: q if q and q.get("state") in ("asleep", "unreachable") else None)(st.presence(A)[0]), 150) or {}
            say({"did": "sleep", "presence": ps})
        elif cmd == "watch":
            first, second = "120", "240"
            def held(text):
                return next((r for r in rows(A, thread) if r.get("text") == text and
                             (r.get("delivery") or {}).get("state") == "home_asleep"), None)
            removed = m.wait(lambda: held(first), 120)
            say({"step": "waiting", "row": removed})
            if not removed:
                say({"drained": False, "error": "waiting row never arrived"})
                continue
            empty = m.wait(lambda: not held(first), 60)
            say({"step": "removed", "row": held(first), "removed": bool(empty)})
            seen = m.wait(lambda: held(second), 70)
            say({"step": "before-wake", "row": seen})
            if not seen:
                say({"drained": False, "error": "second waiting row never arrived"})
                continue
            time.sleep(8)  # leave the held row on screen for the simulator capture
            B = m.start("B")
            drained = m.wait(lambda: not rows(A, thread), 70)
            delivered = m.wait(lambda: next((e for e in m.events(B) if e.get("text") == second), None), 30)
            say({"step": "delivered", "drained": bool(drained), "rows": rows(A, thread),
                 "recipient_event": delivered})
        elif cmd == "big":
            sent = ask(A, "message.send", {"thread": thread, "text": "256 KB\n" + "x" * 270000, "clientId": "ios-m3b-big"})
            row = m.wait(lambda: next((r for r in rows(A, thread) if (r.get("delivery") or {}).get("state") == "failed_to_send"), None), 60)
            if row:
                row = dict(row, text=row.get("text", "")[:40] + "…", buttons=[dict(b, value=b.get("value", "")[:40] + "…") for b in row.get("buttons", [])])
            say({"did": "big", "sent": {k: (v if k != "entry" else {"id": (v or {}).get("id")}) for k, v in (sent or {}).items()}, "row": row})
        elif cmd:
            say({"did": cmd, "_error": "no such command"})


def conflict():
    st.signed_agents("A", "B")
    # hub-b first: its link (the name hub A will know it by) is its own machine id, said in its pairing code's answer and in hub A's
    # presence once paired; a memory's edit from there carries it as its origin
    B = m.start("B")
    A = m.start("A")
    bub = m.rpc(A, "bots.create", {"name": "Bub"}).get("bot")
    m.rpc(A, "bots.uber", {"bot": bub})
    m.wait(lambda: st.presence(A)[0], 20)
    st.link(A, B)
    p = m.wait(lambda: (lambda q: q if q and q.get("worksOn") else None)(st.presence(A)[0]), 60) or {}
    link = (p.get("worksOn") or [{}])[0].get("link", "")
    pq = m.wait(lambda: st.prompt(A), 30) or {}
    m.rpc(A, "prompt.second_machine.act", {"mid": pq.get("target_mid", ""), "action": "allow_tools"})
    m.rpc(A, "setting.set", {"key": "onboard.done", "value": "1"})
    # the uid the hub keeps the uberbot's memory under (its log's UberSet); hub A is stopped, the three lines are added to its log, and it
    # starts again with them
    uid = next((e.get("uid", "") for e in reversed(m.events(A)) if e.get("$") == "UberSet"), "")
    m.stop("A")
    now = int(time.time())
    n0 = max([e.get("n", 0) for e in m.events(A) if e.get("$") == "UberOp" and e.get("uid") == uid and e.get("origin") == "local"] or [0])
    key, initial, local, remote = (
        ("ステンシル", "いつもの工場に依頼する。", "基板と一緒に厚さ 0.12 mm で注文する。", "寸法を確認してから注文する。")
        if os.environ.get("PRESENCE_MEMORY_LANG") == "ja"
        else ("stencil", "Order from the usual fab.", "Order with the boards, 0.12 mm.", "Order after the fit check.")
    )
    def memory(origin, n, age, value, ctx=None):
        op = {"k": "mem", "key": key, "value": value}
        if ctx is not None:
            op["ctx"] = ctx
        return {"$": "UberOp", "uid": uid, "origin": origin, "n": n,
                "stamp": "%010d.000000.%s" % (now - age, origin), "op": json.dumps(op), "at": now - age}
    base = "local.%d" % (n0 + 1)
    ops = [memory("local", n0 + 1, 900, initial),
           memory("local", n0 + 2, 300, local, base),
           memory(link, 1, 240, remote, base)]
    with open(os.path.join(A.home, "events.jsonl"), "a") as f:
        f.write("".join(json.dumps(o) + "\n" for o in ops))
    A = m.start("A")
    m.wait(lambda: (lambda q: q if q and q.get("worksOn") else None)(st.presence(A)[0]), 60)
    got = m.wait(lambda: (lambda r: r if (r or {}).get("conflicts") else None)(ask(A, "bot.memory.conflicts", {"uid": uid})), 30) or {}
    socket = Data(A, A.root)
    try:
        hello = socket.hello()
        directory = socket.call("bots.list")
        legacy = socket.call("bot.memory.conflicts", {"uid": "uber"})
        setting = socket.call("setting.get", {"key": "uber.uid"})
    finally:
        socket.close()
    say({"hold": "conflict", "base": A.base, "port": m.PORTS["A"], "token": A.root, "home": A.home, "uid": uid, "link": link, "seeded": ops,
         "conflicts": got.get("conflicts"), "data_hello_fields": sorted(hello),
         "data_bots_list": directory, "legacy_uid": legacy, "setting_get": setting,
         "data_hello_uid": hello.get("memoryConflictUid"), "data_hello_conflicts": hello.get("memoryConflicts")})
    for command in sys.stdin:
        if command.strip() == "evidence":
            resolution = next((e for e in reversed(m.events(A)) if e.get("$") == "UberOp" and
                               e.get("uid") == uid and json.loads(e["op"]).get("resolve")), None)
            say({"step": "memory-after", "data_reply": ask(A, "bot.memory.conflicts", {"uid": uid}),
                 "resolution": {**resolution, "op": json.loads(resolution["op"])} if resolution else None})



if __name__ == "__main__":
    try:
        (conflict if SCENE == "conflict" else delivery)()
    finally:
        for n in list(m.procs):
            m.stop(n)
