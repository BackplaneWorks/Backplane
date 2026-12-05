#!/usr/bin/env python3
"""Host a temp hub with task receipts and an open tool approval for phone UI tests."""
import json
from pathlib import Path
import runpy
import shlex
import shutil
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
    project = Path(m.WORK) / "project"
    project.mkdir()
    agents = Path(m.WORK) / "agents"
    agents.mkdir()
    standin = Path(__file__).resolve().parents[2] / "tools" / "claude_standin.ts"
    bun = shutil.which("bun") or str(Path.home() / ".bun" / "bin" / "bun")
    assert Path(bun).is_file(), "bun is required for the stand-in agent"
    claude = agents / "claude"
    claude.write_text(f"#!/bin/sh\nexport BP_STANDIN_MODE=stream\nexec {shlex.quote(bun)} {shlex.quote(str(standin))} \"$@\"\n")
    claude.chmod(0o700)
    events = [
        {"$": "SettingSet", "key": "onboard.done", "value": "1", "at": now},
        {"$": "ProjectCreated", "id": "p-board", "title": "Board", "root": str(project), "at": now},
        {"$": "ThreadCreated", "id": "t-bub", "project": "p-board", "title": "Bub",
         "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": now},
        {"$": "BotSet", "id": "bot-bub", "name": "Bub", "thread": "t-bub",
         "look": 0, "persona": "", "at": now},
    ]
    (home / "events.jsonl").write_text("".join(json.dumps(event) + "\n" for event in events))
    hub = m.start("A")
    m.rpc(hub, "thread.modes", {"thread": "t-bub", "runtime": "approval-required"})
    turn = m.rpc(hub, "turn.start", {"thread": "t-bub", "text": "approve: Check board clearance"})
    cards = m.wait(lambda: ask(hub, "approval.cards.get")["cards"], 25)
    assert cards, f"stand-in tool approval did not open: {turn}"
    receipt = {
        "key": {"realm": "personal", "bot_id": "bot-bub", "action_id": "act-phone"},
        "term": 1, "title_key": "task.title.thread.launch", "title_args": [["project", "acme/psu"]],
        "visible": True, "input_digest": "phone", "state": "reserved", "side_effecting": True,
        "machine": {"mid": "m-lab", "name": "Lab Mac"}, "created_at_ms": now * 1000, "updated_at_ms": now * 1000,
    }
    (home / "bots").mkdir(exist_ok=True)
    (home / "bots" / "actions.jsonl").write_text(json.dumps(receipt) + "\n")
    assert ask(hub, "bot.tasks.get", {"bot_id": "bot-bub"})["tasks"], "task fixture is empty"
    say({"hold": "policy", "base": hub.base, "token": hub.root, "thread": "t-bub"})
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
