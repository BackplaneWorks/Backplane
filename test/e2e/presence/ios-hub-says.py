#!/usr/bin/env python3
"""What a held hub says right now over the phone's own socket (data/1, JSON), as JSON: the hub-side proof beside ios-shots.sh's pictures.
  ios-hub-says.py [KEY] < the rig's hold line (JSON with `base`, `token` and `home`)
  KEY: presence (default) or fleet (the fleet bar; null for one machine): that key of the hello
       prompt    the second-machine prompt: {"hello": the hello's `secondMachinePrompt`, "get": `prompt.second_machine.get`'s `prompt`,
                 "decisions": what the hub's log holds as decided ({machine id: "allow" | "skip"}, from its `bot.tools.<mid>` settings)}
       machines  `machines.page` as a phone is sent it: {"rows": [...], "busy": bool}, the frame's own numbers kept as they were written
                 (`raw` holds each row with a `costCard` as the text of the frame, so a price sent as "1.8" or as 1.8 can be told apart)"""
import json, os, struct, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../pairing"))
from proto import Hub, Socket  # noqa: E402


class Data(Socket):
    """A data/1 JSON socket that can ask (the phone's requests by name)."""
    def send(self, obj):
        data, mask = json.dumps(obj).encode(), os.urandom(4); n = len(data)
        head = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n) if n < 65536 else bytes([0x80 | 127]) + struct.pack(">Q", n))
        self.s.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def call(self, m, p=None, seconds=30):
        """The reply's result and the frame's own text (None, "" when the hub does not answer or refuses)."""
        self.s.settimeout(seconds)
        self.send({"id": 1, "m": m, "p": p or {}})
        try:
            while True:
                op, body = self.frame()
                if op == 8:
                    return None, ""
                if op != 1:
                    continue
                j = json.loads(body)
                if j.get("t") == "reply" and j.get("id") == 1:
                    return (j.get("result") if j.get("ok") else {"_error": j.get("error")}), body.decode("utf-8", "replace")
        except (OSError, EOFError, ValueError):
            return None, ""


def decisions(home):
    """What the hub's log holds as decided for each machine: its `bot.tools.<mid>` settings, the last one of each."""
    out = {}
    try:
        for line in open(os.path.join(home, "events.jsonl"), errors="replace"):
            if '"bot.tools.' not in line:
                continue
            try:
                e = json.loads(line)
            except ValueError:
                continue
            k = e.get("key", "")
            if e.get("$") == "SettingSet" and k.startswith("bot.tools.") and not k.startswith("bot.tools.gate"):
                out[k[len("bot.tools."):]] = e.get("value")
    except OSError:
        pass
    return out


def raw_rows(text):
    """Each row of the frame that carries a `costCard`, as the frame's own text (numbers as the hub wrote them)."""
    out, dec, at = [], json.JSONDecoder(), text.find('"rows"')
    at = text.find("[", at) + 1 if at >= 0 else -1
    while at > 0 and at < len(text):
        while at < len(text) and text[at] in " ,\n":
            at += 1
        if at >= len(text) or text[at] != "{":
            break
        try:
            _, end = dec.raw_decode(text, at)
        except ValueError:
            break
        if '"costCard"' in text[at:end]:
            out.append(text[at:end])
        at = end
    return out


j = json.loads(sys.stdin.readline())
key = sys.argv[1] if len(sys.argv) > 1 else "presence"
hub = Hub(j["base"], j["token"])
s = Data(hub, hub.root)
try:
    hello = s.hello() or {}
    if key == "prompt":
        got, _ = s.call("prompt.second_machine.get")
        say = {"hello": hello.get("secondMachinePrompt"), "get": (got or {}).get("prompt") if "_error" not in (got or {}) else got, "decisions": decisions(j.get("home", ""))}
    elif key == "machines":
        page, text = s.call("machines.page")
        say = {"rows": (page or {}).get("rows"), "busy": (page or {}).get("busy"), "raw": raw_rows(text)}
    else:
        say = hello.get(key)
    print(json.dumps(say, ensure_ascii=False, indent=1))
finally:
    s.close()
