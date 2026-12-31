#!/usr/bin/env python3
"""Comments and events between the Desktop's Backplane-eCAD editor and the hub, on a copy of a project.

  BACKPLANE_KICAD_BLOOD=<runtime> blood_events_e2e.py [--released] PROJECT/NAME.kicad_pro REFERENCE
  BACKPLANE_KICAD_BLOOD=<runtime> blood_events_e2e.py --sheet FILE --others ON_THE_SHEET,ON_THE_ROOT PROJECT/NAME.kicad_pro REFERENCE

The part is selected, Ctrl+; opens the comment window over the editor, the comment reaches the thread with the part's name and
picture, and the keyboard goes back: R then turns the part. An agent has saved before that, and may again after the person has. While that is not saved an agent's edit must not save over it; after
Ctrl+S it may. An agent that goes on with person_seen while the person's edit is
not saved changes the open editor and not the file: the person's Ctrl+S writes both. Only with save: true does it write the person's too, and its
answer says so. Then `;` alone opens the window too, and the hub hears when the editor closes.
--released: a Desktop built from Backplane-eCAD 18.0, which tells no events and has no comment key: both keys do nothing, and the rest works.
--sheet: the same in the schematic editor. The person works on that sheet, below the root; each edit of the agent's goes through
the root and changes both --others, one on that sheet and one on the root, so a save has two files to write."""
import argparse, json, os, re, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from blood_edit_e2e import Hub, check, failed
from blood_desktop_input_e2e import CMD, Session, copy_project, field_of, settled, symbols
from blood_refill_e2e import blocks


def until(what, wait=10):
    end = time.monotonic() + wait
    while time.monotonic() < end:
        if got := what():
            return got
        time.sleep(0.1)
    return what()


def held(gate):
    """Gates enough to stay at one place for 40 s: the client waits 15 s at each."""
    return [{"shot": gate}, *({"shot": f"{gate}-{n}"} for n in (2, 3, 4))]


def meanwhile(desk, gate, work):
    """Runs `work` while the client stays at `gate`, and lets it on."""
    names = [s["shot"] for s in held(gate)]
    with ThreadPoolExecutor(1) as pool:
        doing = None
        for name in names:
            desk.at(name)
            doing = doing or pool.submit(work)
            until(doing.done, 10)
            if name == names[-1]:
                got = doing.result()
            desk.go(name)
    return got


def reference(block):
    return field_of(block, "Reference")


def placed(text, ref):
    """Where a symbol is and how it is turned."""
    return next(re.search(r"\n\t\t(\(at [^)]*\))", b)[1] for b in symbols(text).values() if reference(b) == ref)


def schematic(hub, out, root, a):
    """The person on a sheet below the root, the agent on that sheet and on the root."""
    sheet, (below, above) = root.parent / a.sheet, a.others.split(",")
    uuid = next(u for u, b in symbols(sheet.read_text(encoding="utf-8")).items() if reference(b) == a.part)
    hub_said = lambda: (out / "hub.log").read_text(errors="replace")
    said = lambda: (out / "said.log").read_text(errors="replace") if (out / "said.log").exists() else ""
    client = lambda: [json.loads(l[9:]) for l in (out / "client.log").read_text(errors="replace").split("\n")[:-1] if l.startswith('GPUI_LOG {"kcomment"')]

    def has(value):
        """Which of the two files have the agent's value."""
        got = []
        for f, ref in ((sheet, below), (root, above)):
            block = next(b for b in symbols(f.read_text(encoding="utf-8")).values() if reference(b) == ref)
            got.append(field_of(block, "E2E") == value)
        return got

    def agent(value, **more):
        return hub.edit(0, root, {"set": below, "fields": {"E2E": value}}, {"set": above, "fields": {"E2E": value}}, **more)

    steps = [{"wait": 2500}, *held("agent"), {"shot": "opened"}, {"key": "ctrl-;"}, {"wait": 2500}, {"shot": "window"},
             *({"key": c} for c in "turnit"), {"key": "enter"}, {"wait": 1000}, {"shot": "posted"}, {"key": "escape"}, {"wait": 300},
             {"shot": "back"}, {"key": "r"}, {"wait": 1500}, *held("turned"),
             {"key": "r"}, {"key": f"{CMD}-s"}, {"wait": 1500}, *held("saved"),
             {"key": f"{CMD}-s"}, {"wait": 1000}, *held("again"), {"key": "r"}, {"wait": 1500}, *held("forced"),
             {"key": ";"}, {"wait": 2500}, {"shot": "key"}, {"key": "escape"}]
    desk = Session(hub, out, root, "sch", steps)
    try:
        r = meanwhile(desk, "agent", lambda: agent("zero", person_seen=True))
        check("an agent's edit of two sheets is saved in both", has("zero") == [True, True], json.dumps(r)[:600])
        desk.at("opened")
        desk.must("open", path=str(sheet))
        time.sleep(2)
        desk.must("selection.set", ids=[uuid])
        time.sleep(0.5)
        check("the hub listens", until(lambda: "listening to its editor" in hub_said()))
        desk.go("opened")

        desk.at("window")
        got = client()
        capture = [l for l in got if l["kcomment"] == "capture"]
        check("Ctrl+; opens the window for the schematic", [l["frame"] for l in got if l["kcomment"] == "open"] == ["SCH"] and any(l["kcomment"] == "painted" for l in got), got)
        check("with the part and its picture", capture and capture[0]["references"] == [a.part] and capture[0]["image"] is True, capture)
        desk.go("window")

        desk.at("posted")
        posts = [l for l in client() if l["kcomment"] == "post"]
        check("it is posted", posts and posts[0]["references"] == [a.part] and posts[0]["image"], posts)
        check("and reaches the thread's agent, with the sheet it is on", until(lambda: "turnit" in said() and a.part in said() and f"(sheet {root.stem}/" in said()), said()[-600:])
        desk.go("posted")

        desk.at("back")
        desk.must("selection.set", ids=[uuid])
        time.sleep(0.5)
        was = placed(sheet.read_text(encoding="utf-8"), a.part)
        desk.go("back")

        files = lambda: (sheet.read_text(encoding="utf-8"), root.read_text(encoding="utf-8"))

        def unsaved():
            asked, on_disk = agent("one"), files()
            return asked, on_disk, agent("over", person_seen=True), files()

        before = files()
        r, on_disk, over, after = meanwhile(desk, "turned", unsaved)
        check("with person_seen it changes the editor, and neither file", "error" not in over and before == on_disk == after, json.dumps(over)[:900])
        check("and its answer says that it is not saved", over.get("saved") is False, json.dumps(over)[:900])
        print("  agent, person_seen:", json.dumps(over)[:1200])
        check("while the person's edit is not saved, the agent's saves neither file", has("zero") == [True, True] and placed(sheet.read_text(encoding="utf-8"), a.part) == was, json.dumps(r)[:600])
        check("and the agent hears of the person", "person" in json.dumps(r).lower(), json.dumps(r)[:600])
        print("  agent, unsaved:", json.dumps(r)[:700])

        def saved():
            until(lambda: placed(sheet.read_text(encoding="utf-8"), a.part) != was, 8)
            time.sleep(1)
            now = placed(sheet.read_text(encoding="utf-8"), a.part)
            return now, has("over"), agent("two", person_seen=True)

        now, both, r = meanwhile(desk, "saved", saved)
        check("the person's save writes the agent's edits too, in both files", both == [True, True], both)
        check("the keyboard was the editor's again: the part is turned, and saved", now != was, (was, now))
        check("after the person's save an agent's edit is saved in both", has("two") == [True, True], json.dumps(r)[:600])

        r = meanwhile(desk, "again", lambda: agent("again", person_seen=True))
        check("also when the person had nothing to save", has("again") == [True, True] and not r.get("not_saved") and not r.get("save_note"), json.dumps(r)[:600])
        check("and the person's part stays turned", placed(sheet.read_text(encoding="utf-8"), a.part) == now)

        def forced():
            kept = placed(sheet.read_text(encoding="utf-8"), a.part)
            return kept, agent("forced", person_seen=True, save=True)

        kept, r = meanwhile(desk, "forced", forced)
        turned = placed(sheet.read_text(encoding="utf-8"), a.part)
        check("the person's third turn is not in the file by itself", kept == now, (kept, now))
        check("with save: true the agent's edit and the person's are both written", has("forced") == [True, True] and turned != now, (turned, json.dumps(r)[:900]))
        check("and its answer says so", "person's own unsaved edits" in r.get("save_note", ""), r.get("save_note"))
        print("  agent, save: true:", json.dumps(r)[:1200])

        desk.at("key")
        opened = [l["frame"] for l in client() if l["kcomment"] == "open"]
        check("; alone opens the window for the schematic", opened == ["SCH", "SCH"], opened)
        desk.go("key")
        time.sleep(1)
        desk.stop()
        desk = None
        check("the hub hears that the editor closed", until(lambda: "no more events" in hub_said(), 40))
        r = agent("three", person_seen=True)
        check("and an agent's edit goes on without it, in both", has("three") == [True, True], json.dumps(r)[:600])
        check("no repeated errors", hub_said().count("not listening") == 0 and hub_said().count("listening to its editor") == 1)
    finally:
        if desk:
            desk.stop()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("project", type=Path)
    p.add_argument("part")
    p.add_argument("--released", action="store_true")
    p.add_argument("--installed", action="store_true", help="the Desktop finds the runtime itself among the hub's packages, and takes only one of its own commit (Linux)")
    p.add_argument("--sheet", help="the schematic editor instead of the board's, on this sheet file below the root")
    p.add_argument("--others", default="", help="with --sheet: a part on the sheet and one on the root, for the agent")
    a = p.parse_args()
    if a.sheet and (a.released or a.others.count(",") != 1):
        p.error("--sheet needs two --others, and an editor that tells its events")
    pro = a.project.resolve()
    out = Path(tempfile.mkdtemp(prefix="be-", dir=os.environ.get("BP_TMP")))
    print("in", out, flush=True)
    copy_project(pro, out / pro.stem)
    board = out / pro.stem / f"{pro.stem}.kicad_pcb"
    if not a.sheet:
        before = board.read_text(encoding="utf-8")
        part = next(b for b in blocks(before, "footprint") if f'"Reference" "{a.part}"' in b)
        uuid = re.search(r'\(uuid "([^"]+)"', part)[1]
        x, y = map(float, re.search(r"\(at (\S+) ([^ )]+)", part).groups())
    os.environ["BP_REAL_HUB"] = os.environ.get("HUB_BIN", str(Path(__file__).resolve().parents[2] / "native/host/target/debug/backplane-hub"))
    wrap = out / "hub.sh"
    wrap.write_text(f'#!/bin/sh\nBACKPLANE_KICAD_DEBUG=1 exec "{os.environ["BP_REAL_HUB"]}" "$@"\n')
    wrap.chmod(0o700)
    os.environ["HUB_BIN"] = str(wrap)
    hub = Hub(out, [board.parent])
    runtime = Path(os.environ["BACKPLANE_KICAD_BLOOD"]).resolve()
    if a.installed:
        (hub.home / "kicad").mkdir(exist_ok=True)
        (hub.home / "kicad" / runtime.name).symlink_to(runtime)
        del os.environ["BACKPLANE_KICAD_BLOOD"]
        os.environ["BACKPLANE_HOME"] = str(hub.home)
    if a.sheet:
        try:
            schematic(hub, out, board.with_suffix(".kicad_sch"), a)
        finally:
            hub.stop()
        print("kept:", out)
        sys.exit(f"{len(failed)} failed" if failed else print("all passed"))
    hub_said = lambda: (out / "hub.log").read_text(errors="replace")
    client = lambda: [json.loads(l[9:]) for l in (out / "client.log").read_text(errors="replace").split("\n")[:-1] if l.startswith('GPUI_LOG {"kcomment"')]
    # with no window the words would be the editor's own keys
    words = [] if a.released else [*({"key": c} for c in "turnit"), {"key": "enter"}, {"wait": 1000}, {"shot": "posted"}, {"key": "escape"}, {"wait": 300}]
    steps = [{"wait": 1500}, *held("agent"), {"shot": "opened"}, {"key": "ctrl-;"}, {"wait": 2500}, {"shot": "window"}, *words,
             {"shot": "back"}, {"key": "r"}, {"wait": 1500}, *held("turned"),
             # saved at once after an edit, as people do
             {"key": "r"}, {"key": f"{CMD}-s"}, {"wait": 1500}, *held("saved"),
             {"key": f"{CMD}-s"}, {"wait": 1000}, *held("again"),
             *([] if a.released else [{"key": "r"}, {"wait": 1500}, *held("forced")]), {"key": "b"}, {"wait": 1500}, {"shot": "filled"}, {"key": ";"}, {"wait": 2500}, {"shot": "key"}, {"key": "escape"}]
    desk = None
    try:
        desk = Session(hub, out, board, "pcb", steps)
        zero = meanwhile(desk, "agent", lambda: hub.edit(0, board, {"add": [{"text": {"text": "AGENT-ZERO", "at": [x, y - 2], "layer": "Dwgs.User", "size": 1}}]}, person_seen=True))
        before = board.read_text(encoding="utf-8")
        check("an agent's edit is saved", "AGENT-ZERO" in before, json.dumps(zero)[:400])
        desk.at("opened")
        desk.must("camera.set", center_mm=[x, y], px_per_mm=20)
        desk.must("selection.set", ids=[uuid])
        if a.installed:
            maps = Path(f"/proc/{desk.pids[-1].pid}/maps").read_text()
            check("the editor is the installed package's", str(runtime) in maps, sorted({l.split()[-1] for l in maps.splitlines() if "kicad_blood" in l}))
        events = os.path.exists(desk.sock + ".events")
        check(f"events socket: {not a.released}", events != a.released)
        if not a.released:
            check("the hub listens", until(lambda: "listening to its editor" in hub_said()))
            check("the hub hears the selection", until(lambda: re.search(r"kicad blood event: .*ET_SELECTION_CHANGED|kicad blood event: .*\"type\":14", hub_said())))
        desk.go("opened")

        desk.at("window")
        got = client()
        check(f"Ctrl+; opens the window: {not a.released}", any(l["kcomment"] == "painted" for l in got) != a.released, got)
        capture = [l for l in got if l["kcomment"] == "capture"]
        if not a.released:
            check("with the part and its picture", capture and capture[0]["references"] == [a.part] and capture[0]["image"] is True, capture)
        desk.go("window")

        if not a.released:
            desk.at("posted")
            posts = [l for l in client() if l["kcomment"] == "post"]
            said = lambda: (out / "said.log").read_text(errors="replace") if (out / "said.log").exists() else ""
            check("it is posted", posts and posts[0]["references"] == [a.part] and posts[0]["image"], posts)
            check("and reaches the thread's agent", until(lambda: "turnit" in said() and a.part in said()), said()[-300:])
            desk.go("posted")

        desk.at("back")
        desk.must("selection.set", ids=[uuid])
        time.sleep(0.5)
        desk.go("back")

        def unsaved():
            mine = {"add": [{"text": {"text": "AGENT-ONE", "at": [x, y - 5], "layer": "Dwgs.User", "size": 1}}]}
            asked, on_disk = hub.edit(0, board, mine), board.read_text()
            if a.released:
                return asked, on_disk, None, on_disk
            mine["add"][0]["text"]["text"] = "AGENT-OVER"
            return asked, on_disk, hub.edit(0, board, mine, person_seen=True), board.read_text()

        first, then, over, after = meanwhile(desk, "turned", unsaved)
        if over is not None:
            check("with person_seen it changes the editor, and not the file", "error" not in over and after == then, json.dumps(over)[:900])
            check("and its answer says that it is not saved", over.get("saved") is False, json.dumps(over)[:900])
            print("  agent, person_seen:", json.dumps(over)[:1200])
        # 18.0 cannot say whose edits are unsaved: there an agent's save takes the person's with it
        check(f"an agent's edit saves over the person's: {a.released}", ("AGENT-ONE" in then) == a.released, json.dumps(first)[:400])
        if not a.released:
            check("the hub knows the person's edit", '"actor":""' in hub_said().replace('\\', ''))
            check("and says so to the agent", "person" in json.dumps(first).lower(), json.dumps(first)[:600])
        print("  agent, unsaved:", json.dumps(first)[:700])

        def saved():
            now = settled(board, then, 8)
            return now, hub.edit(0, board, {"add": [{"text": {"text": "AGENT-TWO", "at": [x, y - 8], "layer": "Dwgs.User", "size": 1}}]}, person_seen=True)

        opened = sum(l["kcomment"] == "open" for l in client())
        now, second = meanwhile(desk, "saved", saved)
        check("the person's save is in the file", now != then)
        if not a.released:
            check("and the agent's edit with it", "AGENT-OVER" in now and "AGENT-ONE" not in now)
        turned = next(b for b in blocks(now, "footprint") if f'"Reference" "{a.part}"' in b)
        check("the keyboard was the editor's again: the part is turned", re.search(r"\(at [^)]*\)", turned)[0] != re.search(r"\(at [^)]*\)", part)[0], re.search(r"\(at [^)]*\)", turned)[0])
        check("after the person's save an agent's edit is saved", "AGENT-TWO" in board.read_text(), json.dumps(second)[:600])

        # Ctrl+S with nothing left to save: 18.0 then takes the file for another program's (AS_BUSY), and says so
        again = meanwhile(desk, "again", lambda: hub.edit(0, board, {"add": [{"text": {"text": "AGENT-AGAIN", "at": [x, y - 14], "layer": "Dwgs.User", "size": 1}}]}, person_seen=True))
        check(f"also when the person had nothing to save: {not a.released}",
              ("AGENT-AGAIN" in board.read_text()) != a.released and (not a.released or "changed on disk" in again.get("not_saved", "")), json.dumps(again)[:600])

        if not a.released:
            place = lambda text: re.search(r"\(at [^)]*\)", next(b for b in blocks(text, "footprint") if f'"Reference" "{a.part}"' in b))[0]

            def forced():
                return board.read_text(), hub.edit(0, board, {"add": [{"text": {"text": "AGENT-FORCED", "at": [x, y - 17], "layer": "Dwgs.User", "size": 1}}]}, person_seen=True, save=True)

            kept, done = meanwhile(desk, "forced", forced)
            check("the person's third turn is not in the file by itself", place(kept) == place(now), (place(kept), place(now)))
            check("with save: true the agent's edit and the person's are both written", "AGENT-FORCED" in board.read_text() and place(board.read_text()) != place(now), json.dumps(done)[:900])
            check("and its answer says so", "person's own unsaved edits" in done.get("save_note", ""), done.get("save_note"))
            print("  agent, save: true:", json.dumps(done)[:1200])

        desk.at("filled")
        if not a.released:
            jobs = [json.loads(l.split(": ", 1)[1])["progress"] for l in hub_said().split("\n")[:-1] if l.startswith("kicad blood event: ") and "ET_PROGRESS" in l]
            check("the hub hears of filling the zones, to its end", jobs and jobs[0].get("title") and jobs[-1].get("done") is True, jobs[-2:])
        desk.go("filled")

        desk.at("key")
        check(f"; alone opens the window: {not a.released}", (sum(l["kcomment"] == "open" for l in client()) > opened) != a.released)
        if not a.released:
            check("for the board", [l for l in client() if l["kcomment"] == "open"][-1]["frame"] == "PCB")
        desk.go("key")
        time.sleep(1)
        desk.stop()
        desk = None
        if not a.released:
            check("the hub hears that the editor closed", until(lambda: "no more events" in hub_said(), 40))
        third = hub.edit(0, board, {"add": [{"text": {"text": "AGENT-THREE", "at": [x, y - 11], "layer": "Dwgs.User", "size": 1}}]}, person_seen=True)
        check("and an agent's edit goes on without it", "AGENT-THREE" in board.read_text(), json.dumps(third)[:400])
        check("no repeated errors", hub_said().count("not listening") == 0 and hub_said().count("listening to its editor") == (0 if a.released else 1))
    finally:
        if desk:
            desk.stop()
        hub.stop()
    print("kept:", out)
    sys.exit(f"{len(failed)} failed" if failed else print("all passed"))


if __name__ == "__main__":
    main()
