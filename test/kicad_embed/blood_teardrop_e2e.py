#!/usr/bin/env python3
"""Teardrops after kicad_edit through a live hub on Blood, against what a regular KiCad draws for the same saved board.

  BACKPLANE_KICAD_BLOOD=<runtime> blood_teardrop_e2e.py --kicad KICAD_CLI BOARD.kicad_pcb ...

KiCad redraws teardrops with every edit of the copper. Here tracks are widened, moved and deleted and a part is moved, each with
the hub's own refill, a refill of one zone and a refill of all; then once more on the board without its pours. After each edit
KiCad refills a copy of the saved board: the teardrops and the copper it makes must be there already. Boards are copied, never written."""
import argparse, functools, math, os, re, shutil, sys, tempfile
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from blood_edit_e2e import Hub, check, failed, remove_scratch  # noqa: E402
from blood_refill_e2e import blocks, copper  # noqa: E402
from blood_sweep_e2e import call, compare  # noqa: E402


def first(pattern, text):
    m = re.search(pattern, text)
    return m[1] if m else None


def zones(text):
    """(teardrops: [(net, layer, area, x, y)], ids of the pours)"""
    tears, pours = [], []
    for z in blocks(text, "zone"):
        if "(teardrop" not in z:
            if "(keepout" not in z:
                pours.append(first(r'\(uuid "([^"]+)"', z))
            continue
        pts = [(float(x), float(y)) for x, y in re.findall(r"\(xy (\S+) ([^\s)]+)\)", z[z.find("(filled_polygon"):] if "(filled_polygon" in z else "")]
        # the middle of the area, not of the corners: the same outline can have more corners from one of the two
        x0, y0 = pts[0] if pts else (0, 0)
        turns = [((x - x0) * (v - y0) - (u - x0) * (y - y0), x + u - 2 * x0, y + v - 2 * y0) for (x, y), (u, v) in zip(pts, pts[1:] + pts[:1])]
        twice = sum(t for t, _, _ in turns)
        x, y = (x0 + sum(t * q for t, q, _ in turns) / (3 * twice), y0 + sum(t * q for t, _, q in turns) / (3 * twice)) if twice else (x0, y0)
        area = abs(twice) / 2
        tears.append((first(r'\(net(?:_name)? "([^"]*)"', z), first(r'\(layers? "([^"]*)"', z), area, x, y))
    return tears, pours


def unmatched(ours, theirs):
    """The teardrops only one side has: the same net and layer, within 0.02 mm and 2 % of the area, is the same."""
    left, only = defaultdict(list), []
    for t in theirs:
        left[t[:2]].append(t)
    for o in ours:
        near = [t for t in left[o[:2]] if math.dist(o[3:], t[3:]) < 0.02 and abs(o[2] - t[2]) <= 0.02 * t[2] + 1e-4]
        if near:
            left[o[:2]].remove(min(near, key=lambda t: math.dist(o[3:], t[3:])))
        else:
            only.append(o)
    return only, [t for ts in left.values() for t in ts]


def redrawn(kicad, pcb, out):
    """A copy of the board as KiCad saves it after a refill of everything."""
    out.mkdir()
    for end in (".kicad_pcb", ".kicad_pro", ".kicad_dru"):
        if pcb.with_suffix(end).is_file():
            shutil.copy(pcb.with_suffix(end), out)
    code, said = call([kicad, "pcb", "drc", "--refill-zones", "--save-board", "--format", "json", "-o", out / "drc.json", out / pcb.name], 120)
    if code != 0:
        sys.exit(f"KiCad cannot refill {pcb.name}: exit {code} {said[-300:]}")
    return out / pcb.name


def at_teardrops(text, used):
    """An unused track or arc that ends at a teardrop, and the part nearest to one."""
    tears = zones(text)[0]
    track, parts = None, []
    for kind, s in [(k, s) for k, name in (("track", "segment"), ("arc", "arc")) for s in blocks(text, name)]:
        uid, net = first(r'\(uuid "([^"]+)"', s), first(r'\(net "([^"]*)"', s)
        ends = [tuple(map(float, p)) for p in re.findall(r"\((?:start|end) (\S+) ([^\s)]+)\)", s)]
        if uid not in used and math.dist(*ends) > 0.5 and any(t[0] == net and math.dist(e, t[3:]) < 1.2 for t in tears for e in ends):
            track = kind, uid, float(first(r"\(width ([0-9.]+)\)", s)), ends
            break
    for f in blocks(text, "footprint"):
        uid, at = first(r'\(uuid "([^"]+)"', f), re.search(r"\(translate (\S+) ([^\s)]+)\)", f) or re.search(r"\(at (\S+) ([^\s)]+)", f)
        parts += [(uid in used, math.dist((float(at[1]), float(at[2])), t[3:]), uid) for t in tears]
    return track, min(parts)[2] if parts else None


def edits(hub, i, pcb, kicad, name, scratch):
    used, changed = set(), 0
    for how in ("the hub's refill", "one zone refilled", "all refilled"):
        for what in ("widened track", "moved track", "deleted track", "moved part"):
            text = pcb.read_text(encoding="utf-8")
            old, pours = zones(text)
            if how == "one zone refilled" and not pours:
                continue
            track, part = at_teardrops(text, used)
            if not (part if what == "moved part" else track):
                print(f"[SKIP] {name}: no more teardrops for a {what}", flush=True)
                continue
            kind, uid = ("footprint", part) if what == "moved part" else track[:2]
            used.add(uid)
            it = {"kind": kind, "id": uid}
            if what == "widened track":
                op = {"set": it, "width": round(track[2] * 1.5, 3)}
            elif what == "moved track":
                op = {"set": it, **{k: [round(x + 0.2, 4), round(y + 0.1, 4)] for k, (x, y) in zip(("from", "to"), track[3])}}
            else:
                op = {"delete": it} if what == "deleted track" else {"move": it, "by": [0.2, 0.1]}
            r = hub.edit(i, pcb, op, *({"the hub's refill": [], "one zone refilled": [{"refill": pours[:1]}], "all refilled": [{"refill": True}]}[how]))
            title = f"{name}: {what}, {how}"
            if not check(f"{title}: saved", "error" not in r and pcb.read_text(encoding="utf-8") != text, r):
                continue
            with tempfile.TemporaryDirectory(dir=scratch) as tmp:
                theirs = redrawn(kicad, pcb, Path(tmp) / "kicad")
                want = zones(theirs.read_text(encoding="utf-8"))[0]
                changed += any(unmatched(old, want))
                ours, missed = unmatched(zones(pcb.read_text(encoding="utf-8"))[0], want)
                check(f"{title}: {len(want)} teardrops as KiCad's", not ours and not missed, f"{len(ours)} not KiCad's {ours[:2]}, {len(missed)} of KiCad's missing {missed[:2]}")
                wrong = compare(kicad, copper(kicad, pcb, Path(tmp) / "g-blood"), copper(kicad, theirs, Path(tmp) / "g-kicad"))
                check(f"{title}: copper as KiCad's", not wrong, "; ".join(str(w[1]) for w in wrong))
    check(f"{name}: the edits change KiCad's teardrops", changed)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("boards", type=Path, nargs="+")
    ap.add_argument("--kicad", type=Path, required=True)
    a = ap.parse_args()
    if not os.environ.get("BACKPLANE_KICAD_BLOOD"):
        sys.exit("set BACKPLANE_KICAD_BLOOD to a Blood runtime")
    out = Path(tempfile.mkdtemp(prefix="btear-", dir=os.environ.get("BP_TMP")))
    jobs = []
    for b in a.boards:
        # an old board's teardrops can be out of date: both start from KiCad's
        fresh = redrawn(a.kicad, b.resolve(), out / f"fresh-{b.stem}")
        if not zones(fresh.read_text(encoding="utf-8"))[0]:
            sys.exit(f"{b.name} has no teardrops")
        for bare in (False, True):
            d = out / f"{b.stem}{'-bare' if bare else ''}"
            d.mkdir()
            for f in fresh.parent.glob("*.kicad_*"):
                shutil.copy(f, d)
            if not (d / f"{b.stem}.kicad_pro").exists():   # a test board alone: the hub edits projects
                (d / f"{b.stem}.kicad_pro").write_text("{}\n", encoding="utf-8")
            jobs.append((d, d / b.name, bare))
    hub = Hub(out, [d for d, _, _ in jobs])
    try:
        for i, (d, pcb, bare) in enumerate(jobs):
            if bare:
                pours = zones(pcb.read_text(encoding="utf-8"))[1]
                if not pours:
                    continue
                r = hub.edit(i, pcb, {"delete": pours})
                if not check(f"{d.name}: its pours are deleted", "error" not in r and not zones(pcb.read_text(encoding="utf-8"))[1], r):
                    continue
            edits(hub, i, pcb, a.kicad, d.name, out)
    finally:
        hub.stop()
    if failed:
        sys.exit(f"{len(failed)} failed; the copies and hub.log are in {out}")
    remove_scratch(out)
    print("all passed")


if __name__ == "__main__":
    main()
