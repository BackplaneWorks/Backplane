# Event lines for data-hub.sh's EXTRA=: the threads of the history checks. usage: history-seed.py > extra.jsonl
#   long, fling, fail    400 messages "Step n", thirteen pages (one thread for each check, so that none starts from what another has read)
#   short   46 messages, so the first page is most of the thread and it opens inside the zone that loads older pages
#   runs    a message, 300 tool calls in one run, a message: eight pages that fold into one row
#   keys1-8 60 messages each, for the replies that come in with the keyboard up (KeyboardGapUITests)
#   r2     a scrollable room alongside data-hub.sh's empty r1
#   work1-3, rest, news   with END=1: 320 entries each, with pictures, tables, code and runs of tool calls (OpenAtEndUITests). end-turns.mjs keeps an agent
#           writing in work1-3 and posts to news while nobody looks; rest is left alone.
#   bub0-2  with END=1: bots' own chats, 120 messages, the 118th a list of 28 links to the threads wing0-27 (pills; testBotChatFullOfPills)
#           (never an id that starts with "run": the hub keeps those for its own background runs and lists none of them)
import json, os, time
at = int(time.time()) - 5000
def out(**e): print(json.dumps(e, separators=(",", ":")))
def thread(i, title): out(**{"$": "ThreadCreated", "id": i, "project": "p1", "title": title, "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": at})
def say(t, n, text): out(**{"$": "MessagePosted", "thread": t, "msg": f"{t}-m{n}", "role": "user" if n % 2 else "assistant", "text": text, "at": at + n})
for t in ("long", "fling", "fail"):
    thread(t, t.capitalize() + " history")
    for n in range(1, 401): say(t, n, f"Step {n} of the layout." + (" Routed the next net and checked its clearance to the pour." * (n % 4)))
thread("short", "Short history")
for n in range(1, 47): say("short", n, f"Step {n} ok")
for t in ("keys1", "keys2", "keys3", "keys4", "keys5", "keys6", "keys7", "keys8"):
    thread(t, "Keyboard")
    for n in range(1, 61): say(t, n, f"Step {n} of the layout." + (" Routed the next net and checked its clearance to the pour." * (n % 4)))
thread("runs", "Long run")
say("runs", 1, "Step 1 start")
for n in range(2, 302): out(**{"$": "ActivityLogged", "thread": "runs", "act": f"runs-a{n}", "tone": "tool", "kind": "Bash", "summary": f"kicad-cli pcb drc board{n}.kicad_pcb", "at": at + n})
say("runs", 302, "Step 302 done")
out(**{"$": "RoomSet", "id": "r2", "name": "History", "members": "b1", "at": at})
for n in range(1, 41):
    out(**{"$": "RoomPosted", "room": "r2", "id": f"r2-p{n}", "from": "ada", "text": f"Room message {n}", "hop": 1, "at": at + n})
if os.environ.get("END") == "1":
    words = "Routed the next net and checked its clearance to the pour. "
    table = "| Net | Width | Via |\n|---|---|---|\n" + "\n".join(f"| N{k} | 0.{k + 1} mm | 0.3/0.6 |" for k in range(7))
    code = "```python\n" + "\n".join(f"for via in board.vias[{k}:]: check(via, clearance=0.{k + 1})" for k in range(12)) + "\n```"
    for t, title in (("work1", "Motor board"), ("work2", "Sensor board"), ("work3", "Power board"), ("rest", "Finished board"), ("news", "Unread board")):
        thread(t, title)
        for n in range(1, 321):
            if n % 9 in (3, 4, 5): out(**{"$": "ActivityLogged", "thread": t, "act": f"{t}-a{n}", "tone": "tool", "kind": "Bash", "summary": f"kicad-cli pcb drc board{n}.kicad_pcb", "at": at + n}); continue
            more = {0: f"\n\n`docs/shot{n % 4}.png`", 2: "\n\n" + table, 6: "\n\n" + code, 8: f"\n\n`docs/shot{n // 9 % 4}.png`"}.get(n % 9, "") if n % 2 == 0 else ""
            say(t, n, f"Step {n} of the layout. " + words * (n % 6) + more)
    # bub0-2: bots' own chats (one for each simulator). Third from the end a message of 28 thread links, one to a line: each becomes a pill with its title
    for k in range(28): thread(f"wing{k}", f"helper-{k % 6 + 1} · Board launch — Wing {k // 6 + 1}: Libraries, nets, orders")
    for b in range(3):
        t = f"bub{b}"; out(**{"$": "ThreadCreated", "id": t, "project": "", "title": f"Mate {b}", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": at})
        out(**{"$": "BotSet", "id": f"mate{b}", "name": f"Mate{b}", "thread": t, "look": 3, "persona": "", "at": at})
        for n in range(1, 121): say(t, n, "All started:\n\n" + "\n".join(f"- [](backplane://thread/wing{k})" for k in range(28)) if n == 118 else f"Step {n} of the day. " + words * (n % 6))
