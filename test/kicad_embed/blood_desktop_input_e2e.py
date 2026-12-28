#!/usr/bin/env python3
"""Mouse and keyboard in the Desktop editor, as a person uses them, on copies of a project.

  BACKPLANE_KICAD_BLOOD=<runtime> blood_desktop_input_e2e.py [--kicad CLI] [--out DIR] [--via UUID=X,Y/X,Y ...] [--sheet FILE --parts R1,R2,...] PROJECT_FOLDER_FILE.kicad_pro

--via: drags the via with its tracks to the first place with the mouse, then to the second with the D key, saves after each,
and undoes both in the same session. The places must be on the editor's 0.25 mm grid with room for the via: beside other
copper the editor rightly keeps it back. With --kicad, KiCad's DRC of the saved files says that nothing came apart.
--parts: selects the parts of --sheet (the root when left out), changes their Value together in the Properties form (E),
saves, opens the file again in another session, and undoes it in the first.
--out keeps the saved files there: <via>-{before,mouse,key,undone}.kicad_pcb and parts-{before,changed,undone}.kicad_sch."""
import argparse, json, os, re, shutil, signal, subprocess, sys, tempfile, time
from collections import Counter
from pathlib import Path

from blood_edit_e2e import Hub, check, failed, remove_scratch
from blood_refill_e2e import blocks
from blood_sheets_e2e import Desktop

MAC = sys.platform == "darwin"
CMD = "cmd" if MAC else "ctrl"
SCALE = 40


class Session(Desktop):
    """The steps run up to each gate (a "shot" step), which waits until `go` lets it on."""
    def __init__(self, hub, out, sch, document, steps):
        self.gates, self.passed = [s["shot"] for s in steps if "shot" in s], 0
        shots = out / "shots"
        shots.mkdir()
        self.shots = shots
        super().__init__(hub, out, sch, document, steps, {"BACKPLANE_GPUI_SHOT_DIR": str(shots)})

    def metrics(self):
        # The last line may be half written, and another thread's words can end up inside one.
        for line in (self.out / "client.log").read_text(errors="replace").split("\n")[:-1]:
            if line.startswith("GPUI_METRIC "):
                try:
                    yield json.loads(line[12:])
                except ValueError:
                    continue

    def at(self, gate):
        until = time.monotonic() + 90
        while time.monotonic() < until:
            seen = list(self.metrics())
            if any(m["event"] == "shot-ready" and m["name"] == gate for m in seen):
                bad = [m for m in seen if m["event"] in ("mouse", "key") and not m.get("ok")]
                check(f"input before {gate} reached the window", not bad, bad[:2])
                self.picture(f"{gate}.png")
                return
            time.sleep(0.1)
        self.picture("stuck.png")
        raise TimeoutError(f"never came to {gate}: {self.out}")

    def go(self, gate):
        (self.shots / f"{gate}.done").touch()

    def must(self, cmd, **params):
        got = self.ask(cmd, **params)
        if not got.get("ok") or got.get("error"):
            raise RuntimeError(f"{cmd}: {got}")
        return got.get("result")


def settled(f, was, wait=20):
    """The file once it has changed from `was` and stopped changing, or as it is after `wait` seconds."""
    until, last = time.monotonic() + wait, None
    while time.monotonic() < until:
        now = f.read_text(encoding="utf-8")
        if now != was and now == last:
            return now
        last = now
        time.sleep(0.5)
    return f.read_text(encoding="utf-8")


def tracks(text):
    """Tracks, arcs and vias, each on one line: the editor writes changed ones so, KiCad breaks the lines."""
    return [" ".join(b.replace(")", " )").split()) for kind in ("segment", "arc", "via") for b in blocks(text, kind)]


def points(block, *names):
    return [(float(x), float(y)) for x, y in re.findall(rf"\((?:{'|'.join(names)}) (\S+) (\S+) \)", block)]


def via(text, uuid):
    """Where a via is, and its net."""
    for b in tracks(text):
        if b.startswith("(via") and f'(uuid "{uuid}" )' in b:
            return points(b, "at")[0], re.search(r'\(net "[^"]*"', b)[0]


def copper(text):
    """Tracks, arcs and vias, to compare two saves."""
    return Counter(tracks(text))


def drc(cli, pro, pcb_text, work):
    """KiCad's findings on a saved board, by type, in a copy of the project so its rules and libraries count."""
    d = work / "check"
    copy_project(pro, d)
    f = d / f"{pro.stem}.kicad_pcb"
    f.write_text(pcb_text, encoding="utf-8")
    (work / "home").mkdir()
    env = dict(os.environ, HOME=str(work / "home"))
    done = subprocess.run([cli, "pcb", "drc", "--refill-zones", "--severity-all", "--format", "json", "-o", d / "drc.json", f], env=env, capture_output=True, text=True)
    if not (d / "drc.json").exists():
        raise RuntimeError(f"KiCad's DRC gave no report: {done.stdout[-300:]} {done.stderr[-300:]}")
    r = json.loads((d / "drc.json").read_text())
    return len(r["unconnected_items"]), Counter(v["type"] for v in r["violations"])


def drag_steps(at, one, two):
    """Both drags, each with a save, then both undone and saved."""
    def mouse(action, p, **more):
        return {"mouse": action, "mm": [round(c, 4) for c in p], "camera": {"center_mm": list(at), "px_per_mm": SCALE}, **more}
    def path(a, b, **more):
        return [mouse("move", [p + (q - p) * i / 6 for p, q in zip(a, b)], **more) for i in range(1, 7)]
    save = [{"key": f"{CMD}-s"}, {"wait": 500}]
    return [
        {"wait": 3000}, {"shot": "opened"},
        # pressed on the via and pulled, in small steps as a hand does
        mouse("move", at), mouse("down", at), *path(at, one, held=True), {"wait": 300}, mouse("up", one), {"wait": 500}, *save, {"shot": "mouse"},
        # picked up with D where it is now, and put down with a click
        mouse("move", one), {"key": "d"}, *path(one, two), {"wait": 300}, mouse("down", two), mouse("up", two), {"wait": 500}, *save, {"shot": "key"},
        {"key": "escape"}, {"key": f"{CMD}-z"}, {"wait": 500}, {"key": f"{CMD}-z"}, {"wait": 500}, *save, {"shot": "undone"},
    ]


def drags(session, pcb, uuid, one, two, cli, pro, keep, work):
    short, before = uuid[:8], pcb.read_text(encoding="utf-8")
    at, net = via(before, uuid)
    session.at("opened")
    session.must("camera.set", center_mm=list(at), px_per_mm=SCALE)
    session.must("selection.set", ids=[uuid])
    time.sleep(0.5)
    session.go("opened")
    saved, texts = before, {"before": before}
    for gate, want in (("mouse", one), ("key", two), ("undone", at)):
        session.at(gate)
        # The next steps wait here for at most 15 s: read the file, let them on, then check.
        saved = settled(pcb, saved, 10)
        texts[gate] = saved
        session.go(gate)
        got = via(saved, uuid)
        check(f"{short} {gate}: the via is at {want[0]:g}, {want[1]:g}, on its net", got and got[1] == net and max(abs(a - b) for a, b in zip(got[0], want)) < 1e-4, got)
    check(f"{short}: undoing both brings the copper back", copper(texts["undone"]) == copper(before),
          [list((copper(texts["undone"]) - copper(before)))[:2], list((copper(before) - copper(texts["undone"])))[:2]])
    for gate, text in texts.items():
        (keep / f"{short}-{gate}.kicad_pcb").write_text(text, encoding="utf-8")
    if cli:
        # one at a time: each takes over 1 GB on a large board
        got = {gate: drc(cli, pro, text, work / gate) for gate, text in texts.items()}
        loose, base = got.pop("before")
        for gate, (now, found) in got.items():
            check(f"{short} {gate}: KiCad finds no more unconnected items than before ({loose})", now <= loose, now)
            check(f"{short} {gate}: and nothing else new", not found - base, dict(found - base))
    else:
        # the ends of tracks on the via do not tell: a stub can carry a track that ends beside it
        print(f"[SKIP] {short}: whether its net stays connected (needs --kicad)")


def value_steps(value):
    return [{"wait": 3000}, {"shot": "opened"}, {"key": "e"}, {"wait": 500}, {"key": f"{CMD}-a"},
            *({"key": c} for c in value), {"wait": 300}, {"shot": "form"}, {"key": "enter"}, {"wait": 700}, {"key": f"{CMD}-s"}, {"wait": 500},
            {"shot": "changed"}, {"key": f"{CMD}-z"}, {"wait": 700}, {"key": f"{CMD}-s"}, {"wait": 500}, {"shot": "undone"}]


def symbols(text):
    """Each symbol on the sheet as it is saved, by its id."""
    out = {}
    for block in re.split(r"\n\t(?=\(symbol\n)", text)[1:]:
        block = block.split("\n\t)", 1)[0]
        out[re.search(r'\n\t\t\(uuid "([^"]+)"', block)[1]] = block
    return out


def values(session, root, sheet, refs, value, keep):
    before = sheet.read_text(encoding="utf-8")
    ids = {}
    for uid, block in symbols(before).items():
        if (ref := re.search(r'\(property "Reference" "([^"]*)"', block)[1]) in refs:
            ids[uid] = ref
    session.at("opened")
    if not check(f"{sheet.name}: has {', '.join(refs)}", sorted(ids.values()) == sorted(refs), ids):
        return
    if sheet != root:
        session.must("open", path=str(sheet))
        time.sleep(2)
    session.must("selection.set", ids=list(ids))
    time.sleep(0.5)
    picked = session.must("selection.get")
    check("the parts are selected together", sorted(picked["uuids"]) == sorted(ids), picked)
    session.go("opened")
    session.at("form")
    session.go("form")
    session.at("changed")
    changed = settled(sheet, before, 10)
    # A second editor reads the saved file while the first still has its undo.
    session.go("changed")
    was, now = symbols(before), symbols(changed)
    check(f"all {len(ids)} parts have the new Value in the saved file", all(field_of(now[u], "Value") == value for u in ids), {r: field_of(now[u], "Value") for u, r in ids.items()})
    other = [u for u in was if u not in ids and was[u] != now.get(u)] + [u for u in now if u not in was]
    check("no other part changed", not other, other[:3])
    kept = [r for u, r in ids.items() if re.sub(r'\(property "Value" "[^"]*"', "", was[u]) != re.sub(r'\(property "Value" "[^"]*"', "", now[u])]
    check("nothing else of these parts changed", not kept, kept)
    session.at("undone")
    undone = settled(sheet, changed, 10)
    session.go("undone")
    check("one undo brings every part back", symbols(undone) == was, [r for u, r in ids.items() if symbols(undone).get(u) != was[u]])
    for name, text in (("before", before), ("changed", changed), ("undone", undone)):
        (keep / f"parts-{name}.kicad_sch").write_text(text, encoding="utf-8")
    return ids, changed


def field_of(block, name):
    got = re.search(rf'\(property "{name}" "([^"]*)"', block)
    return got and got[1]


def reopened(hub, sheet, ids, changed, value):
    """The changed file, opened anew by the hub's own server."""
    sheet.write_text(changed, encoding="utf-8")
    for ref in ids.values():
        rows = hub.edit(0, sheet, {"find": {"kind": "symbol", "ref": ref}, "fields": ["ref", "value"]})
        got = [r.get("value") for r in rows.get("results", [{}])[0].get("rows", []) if r.get("ref") == ref]
        check(f"opened again, {ref} has it", value in got, rows)


def copy_project(pro, to):
    def skip(folder, names):
        return [n for n in names if n.startswith((".", "~")) or n.endswith(("-backups", ".lck", ".kicad_prl")) or (Path(folder) / n).is_symlink()]
    shutil.copytree(pro.parent, to, ignore=skip)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("project", type=Path)
    p.add_argument("--kicad", help="KiCad's own kicad-cli, for DRC of the saved boards")
    p.add_argument("--out", type=Path)
    p.add_argument("--via", action="append", default=[])
    p.add_argument("--sheet")
    p.add_argument("--parts", default="")
    a = p.parse_args()
    if not os.environ.get("BACKPLANE_KICAD_BLOOD") or not (a.via or a.parts):
        p.error("needs BACKPLANE_KICAD_BLOOD, and --via or --parts")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("stopped: out of time"))
    pro = a.project.resolve()
    runs = [("pcb", u) for u in a.via] + ([("sch", a.parts.split(","))] if a.parts else [])
    for document, what in runs:
        out = Path(tempfile.mkdtemp(prefix="bi-", dir=os.environ.get("BP_TMP")))
        keep = a.out.resolve() if a.out else out / "saved"
        keep.mkdir(parents=True, exist_ok=True)
        copy_project(pro, out / pro.stem)
        root = out / pro.stem / f"{pro.stem}.kicad_{'pcb' if document == 'pcb' else 'sch'}"
        before, hub, session = len(failed), Hub(out, [root.parent]), None
        try:
            if document == "pcb":
                uuid, places = what.split("=")
                one, two = (tuple(map(float, p.split(","))) for p in places.split("/"))
                session = Session(hub, out, root, document, drag_steps(via(root.read_text(encoding="utf-8"), uuid)[0], one, two))
                drags(session, root, uuid, one, two, a.kicad, pro, keep, out)
            else:
                value = "e2evalue"
                session = Session(hub, out, root, document, value_steps(value))
                sheet = root.parent / a.sheet if a.sheet else root
                if done := values(session, root, sheet, what, value, keep):
                    session.stop()
                    reopened(hub, sheet, *done, value)
        finally:
            if session:
                session.stop()
            hub.stop()
        if len(failed) == before and a.out:
            remove_scratch(out)
        else:
            print(f"kept: {out}")
    sys.exit(f"{len(failed)} failed" if failed else print("all passed"))


if __name__ == "__main__":
    main()
