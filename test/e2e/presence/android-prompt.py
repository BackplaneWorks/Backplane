#!/usr/bin/env python3
"""The second-machine prompt and the Cloud VM's price for android-shots.sh: what hub A says, and what the catalog makes of it.
  android-prompt.py hello < the rig's hold line      hub A's hello.secondMachinePrompt now, as JSON (null when there is none)
  android-prompt.py says LANG < that JSON            what a client draws from it, one per line: the sentence (its break as " / "), each
                                                     button's words, the settings hint (nothing for null)
  android-prompt.py decision HOME MID                what hub A's own log (HOME/events.jsonl) holds for `bot.tools.<MID>`: allow, skip, or nothing
  android-prompt.py costrows < machines.page's JSON  the page's rows that carry a `costCard`, as a JSON array (as the hub sent them)
  android-prompt.py cost LANG < that array           per such row three lines: its label, the card's first line, its second line
  android-prompt.py toolsrow < machines.page's JSON  the page's row that says whether the bot may run builds and tools on a machine (a `sub`
                                                     row with a `machine-tools-stop` or `machine-tools-allow` button), as sent, on one line; null without one
  android-prompt.py tools LANG < that row            what a client draws of it, one per line: the label, the note, the button's words, then (for the
                                                     driver, not drawn) the button's action, its value (the machine's link id) and the machine's name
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
elif cmd == "toolsrow":
    j = json.load(sys.stdin)
    print(json.dumps(next((r for r in j.get("rows", []) if isinstance(r, dict) and any(str(b.get("action", "")).startswith("machine-tools-") for b in r.get("buttons", []))), None), ensure_ascii=False))
elif cmd == "tools":
    import re
    en, cat = catalog("en"), catalog(sys.argv[2])
    keys = [k for k in en if k.startswith("android.hub.tools.")] + ["approval.allow"]

    def said(text):
        # the hub's English sentence read back through the catalog's patterns, the names carried over
        for k in keys:
            m = re.fullmatch(re.sub(r"\\\{(\w+)\\\}", r"(?P<\1>.+)", re.escape(en[k])), text)
            if m:
                out = cat[k]
                for name, v in m.groupdict().items():
                    out = out.replace("{" + name + "}", v)
                return out, m.groupdict()
        sys.exit("android-prompt.py: the catalog has no words for: " + text)
    r = json.load(sys.stdin)
    b = r["buttons"][0]
    label, names = said(r["label"])
    print(label); print(said(r["note"])[0]); print(said(b["label"])[0]); print(b["action"]); print(b["value"]); print(names.get("name", ""))
else:
    sys.exit(__doc__)
