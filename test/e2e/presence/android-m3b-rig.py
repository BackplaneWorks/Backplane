#!/usr/bin/env python3
"""Drive real data/1 delivery and conflict states for android-shots.sh."""
import json
import os
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
scene = sys.argv.pop()
import states as st
from proto import Socket

m = st.m


class Data(Socket):
    def call(self, method, params):
        payload = json.dumps({"id": 1, "m": method, "p": params}).encode()
        length = len(payload)
        if length < 126:
            header = bytes([0x81, 0x80 | length])
        elif length < 65536:
            header = bytes([0x81, 0xfe]) + struct.pack(">H", length)
        else:
            header = bytes([0x81, 0xff]) + struct.pack(">Q", length)
        mask = os.urandom(4)
        self.s.sendall(header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))
        while True:
            op, body = self.frame()
            if op == 8:
                raise RuntimeError("data socket closed")
            if op == 1:
                frame = json.loads(body)
                if frame.get("t") == "reply" and frame.get("id") == 1:
                    return frame


def data(hub, method, **params):
    sock = Data(hub, hub.root)
    try:
        sock.hello()
        return sock.call(method, params)
    finally:
        sock.close()


def emit(value):
    print(json.dumps(value, ensure_ascii=False), flush=True)


def evidence_rows(hub, thread):
    result = data(hub, "thread.queue", thread=thread)
    for row in result.get("result", {}).get("rows", []):
        for button in row.get("buttons", []):
            value = button.get("value", "")
            if len(value) > 300:
                button["valueBytes"] = len(value.encode())
                button["value"] = value[:80]
    return result


def wait_presence(hub, *wanted):
    def present():
        presence = st.presence(hub)[0]
        return presence if presence and presence.get("state") in wanted else None

    result = m.wait(present, 120)
    assert result, wanted
    return result


def delivery(hub, peer, local_thread, thread, request):
    cmd, _, arg = request.partition(" ")
    if cmd == "sleep":
        m.stop("B")
        return wait_presence(hub, "asleep", "unreachable")
    if cmd == "wake":
        peer = m.start("B")
        wait_presence(hub, "awake")
        def delivered():
            reply = data(peer, "thread.entries", thread=local_thread)
            for entry in reply.get("result", {}).get("entries", []):
                if entry.get("text") == arg:
                    return entry
        entry = m.wait(delivered, 90)
        assert entry, "hub-b did not log the message"
        return {"delivered": entry, "queue": evidence_rows(hub, thread)}
    if cmd == "big":
        reply = data(hub, "message.send", thread=thread, text=arg + "\n" + "x" * 270000)
        if "entry" in reply.get("result", {}):
            reply["result"]["entry"].pop("text", None)
        def refused():
            reply = evidence_rows(hub, thread)
            return reply if any(r.get("delivery", {}).get("label_key") == "delivery.failed.too.large"
                                for r in reply.get("result", {}).get("rows", [])) else None
        return {"send": reply, "refusal": m.wait(refused, 40)}
    if cmd == "queue":
        return evidence_rows(hub, thread)
    raise ValueError(cmd)


def seed_conflict(hub):
    m.stop("A")
    now = int(time.time())
    key = "Stencil"
    prior = next(e["uid"] for e in reversed(m.events(hub)) if e.get("$") == "UberSet")
    ops = [
        ("local", 1, "0.10 mm", ""),
        ("local", 2, "0.12 mm", "local.1"),
        ("hub-b", 1, "0.15 mm", "local.1"),
    ]
    with open(os.path.join(hub.home, "events.jsonl"), "a", encoding="utf8") as output:
        for i, (origin, n, value, ctx) in enumerate(ops):
            op = {"k": "mem", "key": key, "value": value}
            if ctx:
                op["ctx"] = ctx
            at = now - 900 + 300 * i
            event = {"$": "UberOp", "uid": prior, "origin": origin, "n": n,
                     "stamp": f"{at:010d}.000000.{origin}", "op": json.dumps(op), "at": at}
            output.write(json.dumps(event) + "\n")
    return m.start("A"), prior


def main():
    hubs = {}
    st.HOLD = "awake2" if scene == "delivery" else "awake1"
    st.hold = lambda hub, _: hubs.update(A=hub)
    if scene == "delivery":
        signed_agents = st.signed_agents
        def quiet_agents(*names):
            signed_agents(*names)
            agent = os.path.join(m.WORK, "agents", "claude")
            with open(agent, encoding="utf8") as source:
                script = source.read()
            # Keep the stand-in's real turn lifecycle and leave its stream empty.
            with open(agent, "w", encoding="utf8") as output:
                output.write(script.replace("BP_STREAM_N=1 ", "BP_STREAM_N=0 "))
        st.signed_agents = quiet_agents
    st.main()
    hub = hubs["A"]
    thread = local_thread = ""
    if scene == "delivery":
        token = os.path.join(m.WORK, "B", "token")
        with open(token, encoding="utf8") as f:
            peer = m.Hub(f"http://127.0.0.1:{m.PORTS['B']}", f.read().strip())
        local_thread = next(b["thread"] for b in data(peer, "bots.list")["result"]["bots"] if b["uber"])
        thread = st.presence(hub)[0]["bid"].split("~")[0] + "~" + local_thread
    else:
        hub, prior = seed_conflict(hub)
    m.rpc(hub, "setting.set", {"key": "onboard.done", "value": "1"})
    presence, hello = st.presence(hub)
    emit({"base": hub.base, "token": hub.root, "presence": presence, "thread": thread})
    for request in sys.stdin:
        request = request.strip()
        try:
            if scene == "delivery":
                reply = delivery(hub, peer, local_thread, thread, request)
            else:
                resolved = None
                if request == "resolve":
                    conflicts = data(hub, "bot.memory.conflicts", uid=prior)["result"]["conflicts"]
                    card = next(card for card in conflicts if card["key"] == "Stencil")
                    rn = next(version["rn"] for version in card["versions"] if version["value"] == "0.12 mm")
                    resolved = data(hub, "bot.memory.resolve", uid=prior, key=card["key"], keep=rn)
                reply = {
                    "helloUid": hello.get("memoryConflictUid"),
                    "helloConflicts": hello.get("memoryConflicts"),
                    "promoted": data(hub, "bot.memory.conflicts", uid=prior),
                    "resolved": resolved,
                    "resolutionEvent": next(
                        (event for event in reversed(m.events(hub))
                         if event.get("$") == "UberOp" and event.get("uid") == prior
                         and json.loads(event["op"]).get("resolve") is True),
                        None,
                    ),
                }
            emit({"command": request, "reply": reply})
        except Exception as error:
            emit({"command": request, "error": str(error)})


if __name__ == "__main__":
    try:
        main()
    finally:
        for name in list(m.procs):
            m.stop(name)
