#!/usr/bin/env python3
"""Host a temp hub with task receipts and an open tool approval for phone UI tests."""
import json
import os
from pathlib import Path
import runpy
import sys
import time

rig = runpy.run_path(str(Path(__file__).with_name("ios-m3b-rig.py")))
m = rig["m"]
ask = rig["ask"]
say = rig["say"]


def main():
    now = int(time.time())
    home = Path(m.WORK) / "A"
    home.mkdir()
    events = [
        {"$": "SettingSet", "key": "onboard.done", "value": "1", "at": now},
        {"$": "ThreadCreated", "id": "t-bub", "project": "", "title": "Bub",
         "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now},
        {"$": "BotSet", "id": "bot-bub", "name": "Bub", "thread": "t-bub",
         "look": 0, "persona": "", "at": now},
        {"$": "AskOpened", "id": "q-phone", "thread": "t-bub", "kind": "approval",
         "tool": "Bash", "detail": "Check board clearance", "options": "", "at": now},
    ]
    (home / "events.jsonl").write_text("".join(json.dumps(event) + "\n" for event in events))
    hub = m.start("A")
    receipt = {
        "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-phone"},
        "term": 1, "title_key": "task.title.thread.launch", "title_args": [["project", "acme/psu"]],
        "visible": True, "input_digest": "phone", "state": "reserved", "side_effecting": True,
        "machine": {"mid": "m-lab", "name": "Lab Mac"}, "created_at_ms": now * 1000, "updated_at_ms": now * 1000,
    }
    (home / "bots").mkdir(exist_ok=True)
    (home / "bots" / "actions.jsonl").write_text(json.dumps(receipt) + "\n")
    cards = ask(hub, "approval.cards.get")["cards"]
    assert cards[0]["approval_id"] == "q-phone", cards
    assert ask(hub, "bot.tasks.get", {"bot_id": "bot-bub"})["tasks"], "task fixture is empty"
    say({"base": hub.base, "token": hub.root, "thread": "t-bub"})
    for line in sys.stdin:
        say({"command": line.strip(), "reply": {
            "cards": ask(hub, "approval.cards.get")["cards"],
            "grants": ask(hub, "approval.grants.get")["grants"],
            "tasks": ask(hub, "bot.tasks.get", {"bot_id": "bot-bub"})["tasks"],
        }})


if __name__ == "__main__":
    try:
        main()
    finally:
        for name in list(m.procs):
            m.stop(name)
