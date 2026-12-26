#!/usr/bin/env python3
"""The hub's KiCad exports on Blood's CLI over many boards, by default against what a regular KiCad makes of them.

  blood_sweep_e2e.py RUNTIME [--kicad KICAD_CLI] [--jobs N] [--json FILE] BOARD.kicad_pcb|FOLDER ...

same     compared with KiCad's, and nothing differs
made     Blood wrote it, and nothing compared it: no --kicad, no comparison for this kind of file, or KiCad could not make its own
GAP      Blood does not do it (with --kicad: and KiCad does)
NOBOARD  a STEP or GLB file without the board itself, though Blood reports success
MISSING  KiCad writes files that Blood does not
DIFF     a Gerber or drill file draws something else (KiCad's own `gerber diff`, 0.001% of the area), a PDF page looks different at 100 dpi, or a placement list,
         BOM, netlist, SVG or ERC report says something else
UNSURE   the two files could not be compared
LETTERS  only letters in an outline font differ: Blood draws the ones saved in the board, KiCad makes them anew from this machine's fonts; not a failure
An ODB++ ZIP is compared item by item (pads, lines, drills, outlines, parts, nets, layers): the two number and order them differently.
Without --kicad only GAP is found. Boards are copied, never written. The exports of HELD in blood_bridge_e2e.py are left out: Blood refuses them on purpose."""
import argparse, collections, json, os, re, shutil, struct, subprocess, sys, tempfile, time, zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(1, str(Path(__file__).resolve().parent / "lib"))
from blood_bridge_e2e import HELD, commands  # noqa: E402
import interchange_diff  # noqa: E402

COMPARED = {"gerbers", "review-gerbers", "drill", "cpl", "bom", "sch-pdf", "pcb-pdf", "asm-top", "asm-bottom", "odb", "erc", "netlist-xml", "netlist-sexpr", "view-sch", "view-pcb"}
KEPT = ("HOME", "LANG", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "KICAD10_3DMODEL_DIR", "BACKPLANE_STEP2GLB")
ENV = {k: v for k, v in os.environ.items() if k in KEPT}
ENV["PATH"] = str(Path(ENV["SYSTEMROOT"]) / "System32") if os.name == "nt" else "/usr/bin:/bin"


def call(argv, seconds=120):
    try:
        r = subprocess.run([str(a) for a in argv], env=ENV, capture_output=True, text=True, errors="replace", timeout=seconds)
        return r.returncode, (r.stderr or r.stdout).strip()
    except subprocess.TimeoutExpired:
        return "none", f"no answer in {seconds} s"


def export(cli, board, argv, out):
    for sub in ("drawings", "gerbers"):
        (out / sub).mkdir(parents=True)
    fill = {"{out}": str(out), "{pcb}": str(board), "{sch}": str(board.with_suffix(".kicad_sch")), "{name}": board.stem}
    code, said = call([cli, *(re.sub(r"\{(?:out|pcb|sch|name)\}", lambda m: fill[m[0]], a) for a in argv)])
    files = {p.relative_to(out).as_posix(): p for p in out.rglob("*") if p.is_file() and p.stat().st_size}
    return code in (0, 5) and bool(files), f"exit {code} {said[-300:]}", files


def layer(file):
    """The end of an output's name, without the board's: F_Cu.gtl, PTH.drl, cpl.csv."""
    return file.rsplit("/", 1)[-1].rsplit("-", 1)[-1]


def pages(tool, pdf):
    """A PDF's pages as grey pictures at 100 dpi."""
    raw, out = subprocess.run([tool, "-r", "100", "-gray", pdf], capture_output=True, timeout=120, check=True).stdout, []
    while m := re.match(rb"P5\s+(\d+)\s+(\d+)\s+255\s", raw):
        end = m.end() + int(m[1]) * int(m[2])
        out.append(raw[:end])
        raw = raw[end:]
    return out


def changed(a, b):
    """Pixels that differ, -1 for pages of another size. Crossing lines drawn in another order shift a pixel by under 10 of 255."""
    return sum(abs(x - y) > 32 for x, y in zip(a, b) if x != y) if len(a) == len(b) else -1


def saved_letters(board, ours, theirs):
    """Whether two Gerbers differ only in the board's saved letters: every other line is the same, and each region
    that differs has a counterpart in KiCad's within 0.15 mm and is made of saved points."""
    region = re.compile(r"G36\*(.*?)G37\*", re.S)
    a, b = (f.read_text(encoding="utf-8", errors="replace") for f in (ours, theirs))
    rest = [[x for x in region.sub("", t).splitlines() if not re.match(r"G04|%TF\.(CreationDate|GenerationSoftware)", x)] for t in (a, b)]
    if rest[0] != rest[1] or "%FSLAX46Y46*%" not in a or "%MOMM*%" not in a:
        return False
    x, y = ([[(int(p), -int(q)) for p, q in re.findall(r"X(-?\d+)Y(-?\d+)D0[12]", r)] for r in region.findall(t)] for t in (a, b))
    if len(x) != len(y):
        return False
    same = collections.Counter(map(tuple, x)) & collections.Counter(map(tuple, y))
    x, y = (list((collections.Counter(map(tuple, r)) - same).elements()) for r in (x, y))
    text = board.read_text(encoding="utf-8")
    saved = {(round(float(p) * 1e6), round(float(q) * 1e6)) for m in re.finditer(r"\(render_cache(?:(?!\(uuid).)*", text, re.S) for p, q in re.findall(r"\(xy (\S+) ([^\s)]+)\)", m[0])}

    # the board's own plot settings can count from its drill origin
    origin = re.search(r"\(aux_axis_origin (\S+) ([^\s)]+)\)", text)
    ox, oy = (round(float(v) * 1e6) for v in origin.groups()) if origin else (0, 0)
    saved |= {(p - ox, q - oy) for p, q in saved}

    def box(r):
        xs, ys = zip(*r)
        return min(xs), min(ys), max(xs), max(ys)
    left = [box(r) for r in y]
    for r in x:
        # letters that touch are joined, and a knockout has its frame: a few points of those are new
        if sum(p in saved for p in r) < 0.9 * len(r) - 5:
            return False
        near = next((q for q in left if max(abs(i - j) for i, j in zip(q, box(r))) < 150000), None)
        if near is None:
            return False
        left.remove(near)
    return True


def odb_differences(ours, theirs):
    """What two ODB++ ZIPs say otherwise, one line for each kind of item."""
    read = []
    for z in (theirs, ours):
        with tempfile.TemporaryDirectory(prefix="odb-", dir=os.environ.get("BP_TMP")) as tmp, zipfile.ZipFile(z) as f:
            names = [n for n in f.namelist() if not n.endswith("/")]
            if len(set(names)) != len(names):
                return ["a file is in the ZIP twice"]
            f.extractall(tmp)
            read.append(interchange_diff.odb(Path(tmp)))
    want, have = read
    if not want:
        return ["nothing was read from KiCad's"]
    out = []
    for key in sorted(want.keys() | have.keys()):
        miss, extra, *_ = interchange_diff.leftovers(want.get(key, []), have.get(key, []))
        if miss or extra:
            out.append(f"{key}: {miss} of KiCad's {len(want.get(key, []))} missing, {extra} others")
    return out


def text(file):
    """A netlist's or SVG's lines without what every run writes anew: the date, the tool's version and the folder it was made in."""
    t = re.sub(r"<(date|tool|title|desc)>.*?</\1>|\((?:date|tool) \"[^\"]*\"\)", "", file.read_text(encoding="utf-8", errors="replace"), flags=re.S)
    return [" ".join(x.split()) for x in t.splitlines() if x.strip()]


def findings(file):
    """An ERC report's findings, in any order."""
    return collections.Counter((s["path"], v["type"], v["severity"], v["description"], bool(v.get("excluded")),
                                tuple(sorted((i.get("uuid", ""), i["description"], i["pos"]["x"], i["pos"]["y"]) for i in v["items"])))
                               for s in json.loads(file.read_text(encoding="utf-8"))["sheets"] for v in s["violations"])


def has_board(file):
    """Whether Blood's STEP or GLB file has the board's body, the part called PCB, with a shape. Components alone are not enough."""
    raw = file.read_bytes()
    if file.suffix == ".glb":
        g = json.loads(raw[20:20 + struct.unpack("<I", raw[12:16])[0]])
        nodes, sizes = g.get("nodes", []), [a["count"] for a in g.get("accessors", [])]
        left = [i for i, n in enumerate(nodes) if re.search(r"(^|_)(PCB|Flex)\d*$", n.get("name", ""))]
        while left:
            n = nodes[left.pop()]
            left += n.get("children", [])
            if "mesh" in n and any(sizes[q["attributes"]["POSITION"]] for q in g["meshes"][n["mesh"]]["primitives"]):
                return True
        return False
    # PRODUCT <- formation <- definition <- its shape <- the representation, which holds the solid or is tied to one that does
    items, used = {}, collections.defaultdict(set)
    for m in re.finditer(r"#(\d+)\s*=\s*((?:'[^']*'|[^';])*);", raw.decode("utf-8", "replace")):
        if re.match(r"PRODUCT|SHAPE_|ADVANCED_BREP_SHAPE|MANIFOLD_SOLID|BREP_WITH_VOIDS|\(", m[2]):
            items[m[1]] = m[2]
            for q in re.findall(r"#(\d+)", m[2]):
                used[q].add(m[1])

    def users(ids, kind):
        return {u for i in ids for u in used[i] if re.match(kind, items[u])}
    ids = {i for i, t in items.items() if re.match(r"PRODUCT\s*\(\s*'(?:[^']*_)?(?:PCB|Flex)\d*'", t)}
    for kind in ("PRODUCT_DEFINITION_FORMATION", r"PRODUCT_DEFINITION\s*\(", "PRODUCT_DEFINITION_SHAPE", "SHAPE_DEFINITION_REPRESENTATION"):
        ids = users(ids, kind)
    shapes = {q for i in ids for q in re.findall(r"#(\d+)", items[i])}
    shapes |= {q for i in users(shapes, r"SHAPE_REPRESENTATION_RELATIONSHIP") for q in re.findall(r"#(\d+)", items[i])}
    return any(re.match("MANIFOLD_SOLID|BREP_WITH_VOIDS", items.get(q, "")) for i in shapes for q in re.findall(r"#(\d+)", items.get(i, "")))


def compare(kicad, ours, theirs, board=None):
    """What is different in Blood's files, as (state, text)."""
    ours, theirs = ({n: p for n, p in f.items() if not n.endswith(".gbrjob")} for f in (ours, theirs))
    found = []
    if gone := sorted(theirs.keys() - ours.keys()):
        found.append(("MISSING", ", ".join(map(layer, gone))))
    if more := sorted(ours.keys() - theirs.keys()):
        found.append(("DIFF", "only Blood writes " + ", ".join(map(layer, more))))
    for n in sorted(ours.keys() & theirs.keys()):
        if n.endswith(".csv"):
            a, b = (sorted(f[n].read_text(encoding="utf-8").splitlines()) for f in (ours, theirs))
            if a != b:
                found.append(("DIFF", f"{layer(n)}: {len(set(a) ^ set(b))} lines"))
            continue
        if n == "erc.json":
            a, b = (findings(f[n]) for f in (ours, theirs))
            if a != b:
                found.append(("DIFF", f"ERC: {(b - a).total()} of KiCad's {b.total()} findings missing, {(a - b).total()} others"))
            continue
        if n.endswith((".xml", ".net", ".svg")):
            a, b = (collections.Counter(text(f[n])) for f in (ours, theirs))
            if a != b:
                found.append(("DIFF", f"{'SVG' if n.endswith('.svg') else layer(n)}: {(b - a).total()} of KiCad's {b.total()} lines missing, {(a - b).total()} others"))
            elif text(ours[n]) != text(theirs[n]):
                found.append(("DIFF", f"{'SVG' if n.endswith('.svg') else layer(n)}: the same lines in another order"))
            continue
        if n.endswith(".json"):
            if json.loads(ours[n].read_text(encoding="utf-8")) != json.loads(theirs[n].read_text(encoding="utf-8")):
                found.append(("DIFF", f"{layer(n)}: other contents"))
            continue
        if n.endswith(".zip"):
            try:
                found += [("DIFF", f"{layer(n)}: {d}") for d in odb_differences(ours[n], theirs[n])]
            except (zipfile.BadZipFile, KeyError, IndexError, ValueError) as e:
                found.append(("UNSURE", f"{layer(n)}: {type(e).__name__} {e}"))
            continue
        # a board saved to plot as PDF gets PDFs under Gerber names, from KiCad too: those are compared as pictures
        pdf = [f[n].read_bytes()[:5] == b"%PDF-" for f in (ours, theirs)]
        if any(pdf):
            if not all(pdf):
                found.append(("DIFF", f"{layer(n)}: only one of the two is a PDF"))
            elif not (tool := shutil.which("pdftoppm")):
                found.append(("UNSURE", f"{layer(n)}: a PDF, and there is no pdftoppm"))
            else:
                try:
                    a, b = (pages(tool, f[n]) for f in (ours, theirs))
                except subprocess.SubprocessError as e:
                    found.append(("UNSURE", f"{layer(n)}: {type(e).__name__} from pdftoppm"))
                    continue
                if not b or len(a) != len(b):
                    found.append(("DIFF", f"{layer(n)}: PDF, {len(a)} pages, KiCad {len(b)}"))
                elif off := [(k, c) for k, (p, q) in enumerate(zip(a, b), 1) if p != q and (c := changed(p, q))]:
                    worst = max(off, key=lambda x: (x[1] < 0, x[1]))
                    found.append(("DIFF", f"{layer(n)}: PDF, {len(off)} of {len(b)} pages, most on page {worst[0]}: " + ("another size" if worst[1] < 0 else f"{worst[1]} pixels")))
            continue
        code, said = call([kicad, "gerber", "diff", "--no-align", "--format", "json", "--tolerance", "10", theirs[n], ours[n]])
        try:   # the exit code is 0 either way, and max_diff_percent is the limit asked for
            off = json.loads(said[said.index("{"):])["total_diff_percent"]
        except (ValueError, KeyError):
            found.append(("UNSURE", f"{layer(n)}: exit {code} {said[-100:]}"))
            continue
        if off >= 0.001:   # below it only the polygon arithmetic differs
            found.append(("LETTERS" if board and saved_letters(board, ours[n], theirs[n]) else "DIFF", f"{layer(n)}: {off:.4g}% of the area"))
    return found


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("runtime", type=Path)
    ap.add_argument("boards", type=Path, nargs="+")
    ap.add_argument("--kicad", type=Path)
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--json", type=Path)
    a = ap.parse_args()
    blood = a.runtime.resolve() / ("blood-kicad-cli.exe" if os.name == "nt" else "blood-kicad-cli")
    tmp = Path(tempfile.mkdtemp(prefix="sweep-", dir=os.environ.get("BP_TMP")))
    try:
        boards = []
        for i, given in enumerate(p.resolve() for p in a.boards):
            folder = given if given.is_dir() else given.parent
            copy = tmp / "boards" / str(i)
            shutil.copytree(folder, copy, ignore=shutil.ignore_patterns(".git", "*-backups", "~*.lck"))
            boards += sorted(copy.rglob("*.kicad_pcb")) if given.is_dir() else [copy / given.name]
        if not boards:
            sys.exit("no boards there")

        def one(job):
            at, (board, (name, argv)) = job
            if "{sch}" in argv and not board.with_suffix(".kicad_sch").exists():
                return []
            out = tmp / "out" / str(at)
            label = board.relative_to(tmp / "boards").as_posix()
            try:
                ok, said, ours = export(blood, board, argv, out / "blood")
                if ok and any(p.suffix in (".step", ".glb") and not has_board(p) for p in ours.values()):
                    return [("NOBOARD", label, name, "the file has no board in it")]
                if ok and not (a.kicad and name in COMPARED):
                    return [("made", label, name, "")]
                if a.kicad:
                    theirs_ok, _, theirs = export(a.kicad, board, argv, out / "kicad")
                    if not theirs_ok:
                        return [("made" if ok else "neither", label, name, said)]
                if not ok:
                    return [("GAP", label, name, said)]
                return [(s, label, name, t) for s, t in compare(a.kicad, ours, theirs, board)] or [("same", label, name, "")]
            finally:
                shutil.rmtree(out, ignore_errors=True)

        if a.kicad:   # the comparison itself must see a difference
            for name, x in (("a", 1000000), ("b", 1500000)):
                (tmp / name).write_text(f"%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.000000*%\nD10*\nX{x}Y1000000D03*\nM02*\n")
            if [s for s, _ in compare(a.kicad, {"x": tmp / "a"}, {"x": tmp / "b"})] != ["DIFF"] or compare(a.kicad, {"x": tmp / "a"}, {"x": tmp / "a"}):
                sys.exit("KiCad's gerber diff does not tell two pads apart")
        begun = time.monotonic()
        jobs = list(enumerate((b, c) for b in boards for c in commands() if c[0] not in HELD))
        with ThreadPoolExecutor(a.jobs) as pool:
            rows = [r for rs in pool.map(one, jobs) for r in rs]
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    if a.json:
        a.json.write_text(json.dumps(rows, indent=0))
    count, why = collections.Counter(r[0] for r in rows), collections.defaultdict(list)
    for state, board, name, text in rows:
        if state not in ("same", "made", "neither"):
            lines = [x for x in text.splitlines() if "unsupported native command" not in x] or text.splitlines() or [""]
            why[(state, name, re.sub(r"\S*[/\\]\S+", "…", lines[0])[:150])].append(board)
    for (state, name, text), on in sorted(why.items(), key=lambda x: (x[0][0], -len(x[1]))):
        print(f"[{state}] {name}, {len(on)} boards: {text} | {', '.join(on[:3])}")
    for state in ("same", "made"):
        kinds = collections.Counter(r[2] for r in rows if r[0] == state)
        if kinds:
            print(f"{'the same as KiCad' if state == 'same' else 'made, not compared'}: " + ", ".join(f"{k} {n}" for k, n in sorted(kinds.items())))
    print(f"{len(boards)} boards, {time.monotonic() - begun:.0f} s: " + ", ".join(f"{n} {s}" for s, n in sorted(count.items())))
    sys.exit(1 if any(k[0] != "LETTERS" for k in why) else 0)


if __name__ == "__main__":
    main()
