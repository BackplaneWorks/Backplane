#!/usr/bin/env python3
"""The fleet bar for android-shots.sh: what the hub says, what the catalog makes of it, and which of a screen's texts is it.
  android-fleet.py hub < the rig's hold line     hub A's hello.fleet now, as JSON (null for one machine or while a version is unknown)
  android-fleet.py words LANG [list] < that JSON the line a client draws from it (empty for null); `list`: on its list, so empty for a calm line too
  android-fleet.py bar LANG TEXTS                the lines of a screen's text dump that are a fleet bar (a catalog `fleet.*` line with any values;
                                                 the app has no resource ids, so the bar is known by its words)
  android-fleet.py has LANG KEY TEXTS            0 when a line of the dump (or one line of a text of several) is the catalog's KEY with any values
  android-fleet.py under LANG KEY TEXTS          the text right under the one that holds that line (the button under a row's words, or the next row)
Python 3.9, standard library only."""
import json, os, re, sys
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "../../.."))


def catalog(lang):
    out = {}
    for line in open(os.path.join(ROOT, "i18n", lang + ".msg"), encoding="utf8"):
        k, sep, v = line.rstrip("\n").partition(" = ")
        if sep and not k.startswith("#"):
            out[k] = v
    return out


def pattern(v):
    return re.compile("".join(".+?" if p.startswith("{") else re.escape(p) for p in re.split(r"(\{[a-z_]+\})", v) if p))


cmd = sys.argv[1]
if cmd == "hub":
    sys.path.insert(0, os.path.join(HERE, "../pairing"))
    from proto import Hub, Socket  # noqa: E402
    j = json.loads(sys.stdin.readline())
    hub = Hub(j["base"], j["token"])
    s = Socket(hub, hub.root)
    try:
        print(json.dumps((s.hello() or {}).get("fleet"), ensure_ascii=False))
    finally:
        s.close()
elif cmd == "words":
    try:
        f = json.load(sys.stdin)
    except Exception:
        f = None
    if isinstance(f, dict) and f.get("label_key") and not (len(sys.argv) > 3 and sys.argv[3] == "list" and f.get("calm")):
        v = catalog(sys.argv[2]).get(f["label_key"], f["label_key"])
        for a in f.get("args", []):
            v = v.replace("{" + str(a.get("k")) + "}", str(a.get("v")))
        print(v)
elif cmd == "bar":
    pats = [pattern(v) for k, v in catalog(sys.argv[2]).items() if k.startswith("fleet.") and not k.startswith("fleet.machine.")]
    for line in open(sys.argv[3], encoding="utf8"):
        line = line.rstrip("\n")
        if not line.startswith("# ") and any(p.fullmatch(line) for p in pats):
            print(line)
elif cmd == "has":
    p = pattern(catalog(sys.argv[2])[sys.argv[3]])
    sys.exit(0 if any(p.fullmatch(x) for l in open(sys.argv[4], encoding="utf8") for x in l.rstrip("\n").split(" / ")) else 1)
elif cmd == "under":
    p = pattern(catalog(sys.argv[2])[sys.argv[3]])
    ls = [l.rstrip("\n") for l in open(sys.argv[4], encoding="utf8")]
    for i, l in enumerate(ls[:-1]):
        if any(p.fullmatch(x) for x in l.split(" / ")):
            print(ls[i + 1])
