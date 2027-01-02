# Event lines for data-hub.sh's EXTRA=: the threads of the history checks. usage: history-seed.py > extra.jsonl
#   long, fling, fail    400 messages "Step n", thirteen pages (one thread for each check, so that none starts from what another has read)
#   short   46 messages, so the first page is most of the thread and it opens inside the zone that loads older pages
#   runs    a message, 300 tool calls in one run, a message: eight pages that fold into one row
#   keys1-8 60 messages each, for the replies that come in with the keyboard up (KeyboardGapUITests)
#   r2     a scrollable room alongside data-hub.sh's empty r1
import json, time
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
