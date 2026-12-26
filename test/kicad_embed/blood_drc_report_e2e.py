#!/usr/bin/env python3
"""What `pcb drc --format json` says on Blood's CLI, finding by finding, against a regular KiCad.

  blood_drc_report_e2e.py RUNTIME --kicad KICAD_CLI [--jobs N] BOARD.kicad_pcb ...

Findings are paired by their kind and the UUIDs of their items. A pair must have the same severity and place, and its items
the same words and places: the hub reads the part, pin, net and layer from those words. Where both sentences give a
measured value ("actual 0.2490 mm") it must be the same too; a sentence in other words is only counted. A finding that only one of the two
reports, or that names other items, fails as well, with two exceptions that are only listed: KiCad stops at 199 or 499
findings of a kind, so more than that from Blood is no fault, and the kinds of --open are known to be missing or too
strict. Boards are never written."""
import argparse, collections, json, os, re, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from blood_sweep_e2e import ENV, call  # noqa: E402

LISTS = ("violations", "unconnected_items", "schematic_parity")
CAPS = (199, 499)


def uuid(item):
    """An item's UUID. The board itself, an item called "PCB" at 0,0, gets a new one from KiCad in every run."""
    whole = item["description"] == "PCB" and place(item.get("pos")) == (0, 0)
    return "the board" if whole else item.get("uuid", "")


def report(cli, board, out):
    argv = [cli, "pcb", "drc", "--severity-all", "--format", "json", "--units", "mm", "-o", out]
    if board.with_suffix(".kicad_sch").is_file():
        argv.append("--schematic-parity")
    code, said = call([*argv, board], 300)
    if code != 0 or not out.is_file():
        return None, f"exit {code} {said[-300:]}"
    data = json.loads(out.read_text(encoding="utf-8"))
    found = collections.defaultdict(list)
    for name in LISTS:
        for v in data.get(name, []):
            found[v["type"], tuple(sorted(map(uuid, v["items"])))].append(v)
    return found, ""


def place(pos):
    return (round(pos["x"], 4), round(pos["y"], 4)) if pos else None


def far(a, b, reach):
    return (a is None) != (b is None) or a is not None and max(abs(a[0] - b[0]), abs(a[1] - b[1])) > reach


def measured(finding):
    """The first value a finding's sentence says it measured, without its sign: KiCad's skew has one."""
    got = re.search(r"actual -?([\d.]+)", finding["description"])
    return float(got[1]) if got else None


def differences(ours, theirs, reach):
    """What a pair of the same finding says otherwise, as (what, ours, theirs)."""
    if ours["severity"] != theirs["severity"]:
        yield "severity", ours["severity"], theirs["severity"]
    if far(a := place(ours.get("pos")), b := place(theirs.get("pos")), reach):
        yield "place", a, b
    a, b = measured(ours), measured(theirs)
    if a is not None and b is not None and abs(a - b) > reach:
        yield "measured value", a, b
    mine = {uuid(i): i for i in ours["items"]}
    for i in theirs["items"]:
        m = mine[uuid(i)]
        if m["description"] != i["description"]:
            yield "item text", m["description"], i["description"]
        if far(a := place(m.get("pos")), b := place(i.get("pos")), reach):
            yield "item place", a, b


def check(board, blood, kicad, known, reach, tmp):
    (ours, our), (theirs, their) = (report(c, board, tmp / f"{n}.json") for n, c in (("blood", blood), ("kicad", kicad)))
    if theirs is None:
        return None, 0, [f"KiCad cannot check it: {their}"], []
    if ours is None:
        return None, 0, [f"Blood cannot check it: {our}"], []
    total = collections.Counter()
    for (kind, _), vs in theirs.items():
        total[kind] += len(vs)
    only, wrong, shown, pairs, reworded = collections.Counter(), collections.Counter(), {}, 0, 0
    for key in ours.keys() | theirs.keys():
        a, b = (sorted(f.get(key, []), key=lambda v: (place(v.get("pos")) or (), v["description"])) for f in (ours, theirs))
        if len(a) != len(b):
            only[key[0], "Blood" if len(a) > len(b) else "KiCad"] += abs(len(a) - len(b))
        for x, y in zip(a, b):
            pairs += 1
            reworded += x["description"] != y["description"]
            for what, m, t in differences(x, y, reach):
                wrong[key[0], what] += 1
                shown.setdefault((key[0], what), f"{m!r}, KiCad {t!r}")
    bad, noted = [], []
    for kind in sorted({k for k, _ in only}):
        mine, his = only[kind, "Blood"], only[kind, "KiCad"]
        if both := min(mine, his):
            # KiCad names any one of the equally short missing connections, another in each run
            (noted if kind == "unconnected_items" else bad).append(f"{kind}: {both} name other items than KiCad's")
        if n := abs(mine - his):
            who = "Blood" if mine > his else "KiCad"
            capped = who == "Blood" and total[kind] in CAPS
            (noted if capped or kind in known else bad).append(f"{kind}: {n} that only {who} reports" + (f" (KiCad stops at {total[kind]})" if capped else ""))
    bad += [f"{kind}: {n} times another {what}, first {shown[kind, what]}" for (kind, what), n in sorted(wrong.items())]
    if reworded:
        noted.append(f"{reworded} of {pairs} sentences are worded differently")
    return True, pairs, bad, noted


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("runtime", type=Path)
    ap.add_argument("boards", type=Path, nargs="+")
    ap.add_argument("--kicad", type=Path, required=True)
    ap.add_argument("--jobs", type=int, default=3)
    ap.add_argument("--open", default="line_width", help="kinds only listed when one of the two reports more")
    ap.add_argument("--reach", type=float, default=0.0002, help="how far apart two places may be, mm")
    a = ap.parse_args()
    # both read this KiCad's own libraries: Blood would look in the machine's, which can be of another version
    stock = next((d for d in (a.kicad.resolve().parents[1] / s for s in ("share/kicad", "SharedSupport", "KiCad.app/Contents/SharedSupport")) if (d / "footprints").is_dir()), None)
    if stock:
        ENV["KICAD_STOCK_DATA_HOME"] = str(stock)
    else:
        print(f"no footprint libraries beside {a.kicad}: findings about them depend on this machine", flush=True)
    blood = a.runtime.resolve() / ("blood-kicad-cli.exe" if os.name == "nt" else "blood-kicad-cli")
    failed = proved = 0
    with tempfile.TemporaryDirectory(prefix="bdrc-", dir=os.environ.get("BP_TMP")) as tmp, ThreadPoolExecutor(a.jobs) as pool:
        def one(n):
            (d := Path(tmp) / str(n)).mkdir()
            return check(a.boards[n].resolve(), blood, a.kicad, set(a.open.split(",")), a.reach, d)
        for board, (_, pairs, bad, noted) in zip(a.boards, pool.map(one, range(len(a.boards)))):
            print(f"[{'FAIL' if bad else 'PASS'}] {board.name}: {pairs} findings compared" + "".join(f"\n       {b[:400]}" for b in bad) + "".join(f"\n       (open) {n}" for n in noted), flush=True)
            failed += bool(bad)
            proved += pairs
    if not proved:
        sys.exit("no finding was compared: this proved nothing")
    if failed:
        sys.exit(f"{failed} of {len(a.boards)} reports differ from KiCad's")
    print("every report says what KiCad's says")


if __name__ == "__main__":
    main()
