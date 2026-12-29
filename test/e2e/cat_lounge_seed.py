#!/usr/bin/env python3
"""A log of made-up bots for the cat lounge's checks (test/web/cat-lounge.mjs, scripts/desktop-cat-lounge-shot.sh): the uberbot and N-1 more, each
with a thread of its own, no message and no person in it.
Usage: cat_lounge_seed.py OUT.jsonl [N]"""
import json, sys, time

out, n = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 6
now = int(time.time()); ev = []
def e(_k, **f): f.setdefault("at", now); ev.append({"$": _k, **f})
NAMES = ["Bub", "Moss", "Pixel", "Biscuit", "Juniper", "Comet", "Tofu", "Clover"]
LOOKS = [3, 14, 2, 24, 7, 58, 45, 34]
COLORS = ["", "#6fd3a0", "", "", "", "#a98bf0", "", "#f29ab8"]
for k, v in [("onboard.done", "1"), ("onboard.uber", "1"), ("restart.continue", "off"), ("telemetry.usage.asked", "1"), ("web.enabled", "1")]: e("SettingSet", key=k, value=v)
for i in range(n):
    name = NAMES[i] if i < len(NAMES) else f"Cat-{i + 1}"
    e("ThreadCreated", id=f"tb{i}", project="", title=name, env="local", branch="", worktree="", provider="claude", model="", at=now - 3600 + i)
    e("BotSet", id=f"bot{i}", name=name, thread=f"tb{i}", look=LOOKS[i] if i < len(LOOKS) else i * 5 % 72, auto=False, color=COLORS[i % len(COLORS)], persona="", at=now - 3600 + i)
e("UberSet", bot="bot0", uid="u1")
with open(out, "w") as f:
    for x in ev: f.write(json.dumps(x) + "\n")
