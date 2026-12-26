#!/usr/bin/env python3
"""`pcb drc --refill-zones --save-board` on Blood's CLI, against what a regular KiCad makes of it.

  blood_refill_e2e.py RUNTIME --kicad KICAD_CLI BOARD.kicad_pcb ...

Each board is refilled twice: as it is, and with another clearance in each zone, so the saved pours are out of date.
Teardrops are zones too, but keep theirs, as when a person changes a zone. The findings of the check and the copper of the
saved board must be KiCad's, and so must the pours on every copper layer: no single piece larger than --piece may be missing
or extra, however small a part of the whole it is. Thin edges, less than 0.02 mm wide, are not pieces; their area is in the
total that is shown. One fault of KiCad's is let be: it pours in tiles, and copper closer to another net's teardrop than the
zone's clearance, which its own DRC then reports (17.4). Such copper may be missing, and those findings too; never extra.
Needs Python's shapely. KiCad stops at 199 or
499 findings of a kind, so more than that from Blood is no fault. Give it boards of every age: a refill that leaves an old
board as it was, and says all is well, checks pours that are not there any more. Boards are copied, never written.
Findings about footprint libraries are left out: they depend on the libraries of this machine."""
import argparse, collections, functools, json, os, re, shutil, sys, tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from blood_sweep_e2e import call, compare  # noqa: E402
try:
    import shapely
except ImportError:
    shapely = None  # other tests use this file's readers without it


def blocks(text, kind):
    """The file text of each of the board's own items of a kind, however its lines are broken: KiCad and Blood differ in that."""
    return items(text).get(kind, [])


@functools.lru_cache(maxsize=2)
def items(text):
    out, depth, start = collections.defaultdict(list), 0, 0
    for m in re.finditer(r'"(?:\\.|[^"\\])*"|[()]', text):
        if m[0] == "(":
            depth += 1
            if depth == 2:
                start = m.start()
        elif m[0] == ")":
            if depth == 2:
                out[re.match(r"\w+", text[start + 1:start + 40])[0]].append(text[start:m.end()])
            depth -= 1
    return out


def cleared(text, clearance):
    """The board with another clearance in its zones, and how many zones that is."""
    out, end, changed = [], 0, 0
    for zone in re.finditer(r"\n\s+\(zone\b", text):
        stop = text.find("(polygon", zone.end())
        head = text[zone.start():stop]
        if stop < 0 or "(teardrop" in head:
            continue
        new, n = re.subn(r"(\(connect_pads\b[^()]*\(clearance )[0-9.]+", rf"\g<1>{clearance}", head)
        out += [text[end:zone.start()], new]
        end, changed = stop, changed + n
    return "".join(out) + text[end:], changed


def copper(cli, board, out):
    out.mkdir()
    code, said = call([cli, "pcb", "export", "gerbers", "-l", "F.Cu,B.Cu", "-o", f"{out}/", board])
    if code != 0:
        sys.exit(f"{cli} cannot plot {board.name}: exit {code} {said[-300:]}")
    return {p.name: p for p in out.iterdir()}


def pours(board):
    """The filled copper of the saved board: {(net, layer): its shape}."""
    out = collections.defaultdict(list)
    for zone in blocks(board.read_text(encoding="utf-8"), "zone"):
        net = re.search(r'\(net_name "([^"]*)"', zone) or re.search(r'\(net "([^"]*)"', zone)
        for fill in blocks(zone, "filled_polygon"):
            ring = [(float(x), float(y)) for x, y in re.findall(r"\(xy (\S+) ([^\s)]+)\)", fill)]
            if len(ring) > 2:
                out[net[1] if net else "", re.search(r'\(layer "?([^")]+)', fill)[1]].append(shapely.make_valid(shapely.Polygon(ring)))
    return {k: shapely.union_all(v) for k, v in out.items()}


def too_close(board):
    """Where KiCad must not have poured: {(net, layer): within the zones' clearance of other nets' teardrops}."""
    drops, clear = collections.defaultdict(list), {}
    for zone in blocks(board.read_text(encoding="utf-8"), "zone"):
        net = re.search(r'\(net_name "([^"]*)"', zone) or re.search(r'\(net "([^"]*)"', zone)
        gap = re.search(r"\(connect_pads\b[^()]*\(clearance ([0-9.]+)", zone)
        for fill in blocks(zone, "filled_polygon"):
            key = net[1] if net else "", re.search(r'\(layer "?([^")]+)', fill)[1]
            if "(teardrop" in zone:
                ring = [(float(x), float(y)) for x, y in re.findall(r"\(xy (\S+) ([^\s)]+)\)", fill)]
                if len(ring) > 2:
                    drops[key[1]].append((key[0], shapely.make_valid(shapely.Polygon(ring))))
            elif gap:
                clear[key] = max(clear.get(key, 0), float(gap[1]))
    return {(net, layer): shapely.union_all([d for n, d in drops[layer] if n != net]).buffer(gap + 0.001) for (net, layer), gap in clear.items()}


def apart(ours, theirs, limit, forbidden=None):
    """What the pours differ by, in words, the pieces above the limit, and how much is missing only where KiCad must not pour."""
    pieces, total, excused, none = [], 0, 0, shapely.Polygon()
    for key in sorted({*ours, *theirs}):
        a, b = ours.get(key, none), theirs.get(key, none)
        for what, rest in (("missing", b.difference(a)), ("extra", a.difference(b))):
            if what == "missing" and key in (forbidden or {}):
                whole, rest = rest, rest.difference(forbidden[key])
                excused += whole.area - rest.area
            total += rest.area
            for g in shapely.get_parts(rest.buffer(-0.01, join_style="mitre").buffer(0.01, join_style="mitre")):
                if g.area > 0:
                    x, y, r, d = g.bounds
                    pieces.append((g.area, f"{g.area:.4f} mm2 {what} in {key[0] or 'no net'} on {key[1]}, x {x:.3f} to {r:.3f}, y {y:.3f} to {d:.3f}"))
    pieces.sort(reverse=True)
    whole = [sum(g.area for g in p.values()) for p in (ours, theirs)]
    said = f"pours {whole[0]:.2f} mm2, KiCad {whole[1]:.2f}, {total:.4f} differs, largest piece {pieces[0][0] if pieces else 0:.4f}"
    if excused > 1e-3:
        said += f"; {excused:.4f} more that KiCad pours too close to teardrops"
    return said, [w for n, w in pieces if n > limit], excused > 1e-3


def refill(cli, source, text, out):
    """The board as this CLI saves it, and how many findings of each kind it has."""
    out.mkdir(parents=True)
    board, report = out / source.name, out / "drc.json"
    board.write_text(text, encoding="utf-8")
    for end in (".kicad_pro", ".kicad_dru"):
        if source.with_suffix(end).is_file():
            shutil.copy(source.with_suffix(end), out)
    code, said = call([cli, "pcb", "drc", "--severity-all", "--format", "json", "--refill-zones", "--save-board", "-o", report, board], 300)
    if code != 0 or not report.is_file():
        return board, f"exit {code} {said[-300:]}"
    found = json.loads(report.read_text(encoding="utf-8"))
    kinds = collections.Counter(v["type"] for v in found["violations"] if not v["type"].startswith("lib_"))
    return board, dict(sorted((kinds + collections.Counter(unconnected=len(found["unconnected_items"]))).items()))


def without_drops(kinds, report):
    """The findings without a teardrop's clearance to a zone."""
    found = json.loads(report.read_text(encoding="utf-8"))["violations"]
    n = sum(v["type"] == "clearance" and sorted(i["description"].split()[0] for i in v["items"]) == ["Teardrop", "Zone"] for v in found)
    return {k: v for k, v in {**kinds, "clearance": kinds.get("clearance", 0) - n}.items() if v or k != "clearance"}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("runtime", type=Path)
    ap.add_argument("boards", type=Path, nargs="+")
    ap.add_argument("--kicad", type=Path, required=True)
    ap.add_argument("--clearance", default="0.61", help="the zones' new clearance, mm")
    ap.add_argument("--piece", type=float, default=0.05, help="the largest piece of a pour that may be missing or extra, mm2")
    a = ap.parse_args()
    if not shapely:
        sys.exit("this test compares shapes with Python's shapely: pip install shapely")
    blood = a.runtime.resolve() / ("blood-kicad-cli.exe" if os.name == "nt" else "blood-kicad-cli")
    failed = proved = ran = 0
    for source in a.boards:
        text = source.read_text(encoding="utf-8")
        new, zones = cleared(text, a.clearance)
        if not any("(teardrop" not in z for z in blocks(text, "zone")):
            print(f"[SKIP] {source.name}: no zones", flush=True)
            continue
        version = re.search(r"\(version (\d+)", text)
        for how, board in (("as it is", text), (f"clearance {a.clearance}", new if zones else None)):
            if board is None:
                continue
            with tempfile.TemporaryDirectory(prefix="brefill-", dir=os.environ.get("BP_TMP")) as tmp:
                tmp = Path(tmp)
                (tmp / source.name).write_text(board, encoding="utf-8")
                (ours, our), (theirs, their) = (refill(c, source, board, tmp / n) for n, c in (("blood", blood), ("kicad", a.kicad)))
                if isinstance(their, str):
                    sys.exit(f"KiCad cannot check {source.name}: {their}")
                wanted = pours(theirs)
                # a refill that changes nothing here would pass without having been done
                moved = bool(apart(pours(tmp / source.name), wanted, a.piece)[1])
                proved += moved
                ran += 1
                if isinstance(our, str):
                    wrong, said = [f"findings {our}, KiCad {their}"], "not refilled"
                else:
                    our = {k: their[k] if their.get(k) in (199, 499) and n > their[k] else n for k, n in our.items()}
                    said, pieces, excused = apart(pours(ours), wanted, a.piece, too_close(theirs))
                    wrong = [] if our == their or excused and our == without_drops(their, theirs.with_name("drc.json")) else [f"findings {our}, KiCad {their}"]
                    wrong += pieces[:20] + ([f"and {len(pieces) - 20} more pieces"] if len(pieces) > 20 else [])
                    if not excused:  # the plot would show that copper too
                        wrong += [what for _, what in compare(a.kicad, copper(a.kicad, ours, tmp / "g-blood"), copper(a.kicad, theirs, tmp / "g-kicad"))]
            print(f"[{'FAIL' if wrong else 'PASS'}] {source.name}, {how} (version {version[1] if version else '?'}{'' if moved else ', a refill changes no copper here'}): {said}" + "".join(f"\n       {w}" for w in wrong), flush=True)
            failed += bool(wrong)
    if not proved:
        sys.exit("no board's copper changes with a refill: this proved nothing")
    if failed:
        sys.exit(f"{failed} of {ran} refills are not as KiCad's")
    print("all refilled as KiCad does")


if __name__ == "__main__":
    main()
