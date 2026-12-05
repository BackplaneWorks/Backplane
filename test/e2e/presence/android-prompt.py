#!/usr/bin/env python3
"""The second-machine prompt and the Cloud VM's price for android-shots.sh: what hub A says, and what the catalog makes of it.
  android-prompt.py hello < the rig's hold line      hub A's hello.secondMachinePrompt now, as JSON (null when there is none)
  android-prompt.py says LANG < that JSON            what a client draws from it, one per line: the sentence (its break as " / "), each
                                                     button's words, the settings hint (nothing for null)
  android-prompt.py decision HOME MID                what hub A's own log (HOME/events.jsonl) holds for `bot.tools.<MID>`: allow, skip, or nothing
  android-prompt.py costrows < machines.page's JSON  the page's rows that carry a `costCard`, as a JSON array (as the hub sent them)
  android-prompt.py cost LANG < that array           per such row three lines: its label, the card's first line, its second line
Money is written as the app writes dollars on an en-US phone ($0.018, $13.14); another currency is an error here, not a guess.
Python 3.9, standard library only."""
import json, os, sys
from decimal import Decimal
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "../../.."))


def catalog(lang):
    out = {}
    for line in open(os.path.join(ROOT, "i18n", lang + ".msg"), encoding="utf8"):
        k, sep, v = line.rstrip("\n").partition(" = ")
        if sep and not k.startswith("#"):
            out[k] = v.replace("\\n", "\n")
    return out


def money(v, currency):
    if (currency or "USD") != "USD":
        sys.exit("android-prompt.py: a price in %s: this driver writes dollars only" % currency)
    major = Decimal(str(v)) / 100
    digits = min(max(-major.normalize().as_tuple().exponent, 2), 5)
    return "$" + format(major, ",.%df" % digits)


def value(a):
    if a.get("as") == "money":
        return money(a.get("v"), a.get("currency"))
    v = str(a.get("v"))
    return v + " GB" if a.get("k") == "memory" and v.replace(".", "", 1).isdigit() else v


def line(cat, o):
    v = cat[o["label_key"]]
    for a in o.get("args", []):
        v = v.replace("{" + str(a.get("k")) + "}", value(a))
    return v


cmd = sys.argv[1]
if cmd == "hello":
    sys.path.insert(0, os.path.join(HERE, "../pairing"))
    from proto import Hub, Socket  # noqa: E402
    j = json.loads(sys.stdin.readline())
    hub = Hub(j["base"], j["token"])
    s = Socket(hub, hub.root)
    try:
        print(json.dumps((s.hello() or {}).get("secondMachinePrompt"), ensure_ascii=False))
    finally:
        s.close()
elif cmd == "says":
    try:
        p = json.load(sys.stdin)
    except Exception:
        p = None
    if isinstance(p, dict) and p.get("label_key"):
        cat = catalog(sys.argv[2])
        print(line(cat, p).replace("\n", " / "))
        for a in p.get("allowed_actions", []):
            print(cat[a["label_key"]])
        print(cat[p["settings_hint_key"]])
elif cmd == "decision":
    got = ""
    for l in open(os.path.join(sys.argv[2], "events.jsonl"), encoding="utf8", errors="replace"):
        if '"SettingSet"' in l and ("bot.tools." + sys.argv[3]) in l:
            try:
                e = json.loads(l)
            except ValueError:
                continue
            if e.get("key") == "bot.tools." + sys.argv[3]:
                got = str(e.get("value"))
    print(got)
elif cmd == "costrows":
    j = json.load(sys.stdin)
    print(json.dumps([r for r in j.get("rows", []) if isinstance(r, dict) and r.get("costCard")], ensure_ascii=False, indent=1))
elif cmd == "cost":
    cat = catalog(sys.argv[2])
    for r in json.load(sys.stdin):
        a, _, b = line(cat, r["costCard"]).partition("\n")
        print(r.get("label", "")); print(a); print(b)
else:
    sys.exit(__doc__)
