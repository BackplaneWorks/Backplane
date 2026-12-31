#!/usr/bin/env python3
"""Compare IPC-2581 and ODB++ exports with kicad-cli, item by item.

Every item both formats carry (copper, pads, drills, outlines, parts, nets,
layers, stackup) becomes one record with its references resolved, so generated
names, dictionary numbering and file order do not matter but everything a
manufacturer would read does. Coordinates must agree within 2 nm.

A copy of Backplane-eCAD's test/parity/interchange_diff.py (GPL-3.0-or-later), without its default boards.

usage: interchange_diff.py BLOOD_CLI [ipc2581|odb] [-v] BOARD...
"""
import collections, concurrent.futures, os, re, subprocess, sys, tempfile, time
import xml.etree.ElementTree as ET
from pathlib import Path

ORACLE = os.environ.get("KICAD_ORACLE_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
BOARDS = []
NUMBER = re.compile(r"^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$")


class Num(float):
    """A number that prints alike however it was written."""
    def __repr__(self): return f"{self:.6f}"


def value(s):
    return Num(float(s) + 0.0) if NUMBER.match(s) else s


def ring(points):
    """A closed outline, whichever corner it starts from."""
    if len(points) > 1 and points[0] == points[-1]: points = points[:-1]
    if not points: return ()
    i = min(range(len(points)), key=lambda k: tuple(map(str, points[k])))
    return tuple(points[i:] + points[:i])


# ---------------------------------------------------------------- IPC-2581

def ipc2581(path):
    root = ET.parse(path).getroot()
    for e in root.iter(): e.tag = e.tag.split("}")[-1]
    # Dictionary entries, padstacks, packages and specs are known by content.
    table = {}
    for e in root.iter():
        if e.tag.startswith("Entry"): table[e.tag[5:], e.get("id")] = e
        elif e.tag in ("PadStackDef", "Package", "Spec"): table[e.tag, e.get("name")] = e
    refs = {"StandardPrimitiveRef": "Standard", "UserPrimitiveRef": "User", "LineDescRef": "LineDesc",
            "FillDescRef": "FillDesc", "ColorRef": "Color", "SpecRef": "Spec"}
    memo = {}

    def look(kind, name):
        if (kind, name) not in memo:
            e = table.get((kind, name))
            memo[kind, name] = ("missing", kind, name) if e is None else tuple(canon(c) for c in e) if kind != "Spec" else tuple(sorted(map(canon, e), key=repr))
        return memo[kind, name]

    def canon(e):
        if e.tag in refs: return look(refs[e.tag], e.get("id"))
        attrs = {}
        for k, v in sorted(e.attrib.items()):
            if k == "padstackDefRef": v = look("PadStackDef", v)
            elif k == "packageRef": v = re.sub(r"_\d+$", "", v)
            elif e.tag in ("Hole", "SlotCavity") and k == "name": continue
            else: v = value(v)
            attrs[k] = v
        if e.tag in ("Polygon", "Cutout") and len(e) and e[0].tag == "PolyBegin":
            steps = [c for c in e if c.tag.startswith("Poly")]
            rest = tuple(canon(c) for c in e if not c.tag.startswith("Poly"))
            if all(c.tag != "PolyStepCurve" for c in steps):
                return e.tag, ring([(value(c.get("x")), value(c.get("y"))) for c in steps]), rest
        return e.tag, tuple(attrs.items()), tuple(canon(c) for c in e)

    out = collections.defaultdict(list)
    for e in root.findall("./Content/LayerRef"): out["content layers"].append(e.get("name"))
    for e in root.findall("./Bom/BomHeader"): out["bom header"].append(e.get("revision"))
    for item in root.findall("./Bom/BomItem"):
        head = tuple((k, value(v)) for k, v in sorted(item.attrib.items()))
        out["bom items"].append(head)
        for c in item:
            if c.tag == "RefDes": out["bom parts"].append((item.get("OEMDesignNumberRef"), canon(c)))
            else:
                for t in c: out["bom fields"].append((item.get("OEMDesignNumberRef"), canon(t)))
    for e in root.findall("./Avl/AvlItem"): out["vendor list"].append(canon(e))
    data = root.find("./Ecad/CadData")
    for e in data if data is not None else ():
        if e.tag == "Layer": out["layers"].append(canon(e))
        elif e.tag == "Stackup":
            out["stackup"].append(tuple(sorted((k, value(v)) for k, v in e.attrib.items() if k != "name")))
            for s in e.iter("StackupLayer"): out["stackup layers"].append(canon(s))
    step = data.find("Step") if data is not None else None
    for e in step if step is not None else ():
        if e.tag == "LayerFeature":
            layer = e.get("layerRef")
            for s in e.findall("Set"):
                about = tuple(sorted((k, look("PadStackDef", v) if k == "geometry" else value(v)) for k, v in s.attrib.items()))
                notes = tuple(canon(c) for c in s if c.tag == "NonstandardAttribute")
                for c in s:
                    if c.tag == "NonstandardAttribute": continue
                    out[f"{layer}: {c.tag.lower()}"].append((about, notes, canon(c)))
        elif e.tag == "Profile":
            for c in e: out["profile"].append(canon(c))
        elif e.tag == "PadStackDef": out["padstacks"].append(look("PadStackDef", e.get("name")))
        elif e.tag == "Package":
            out["packages"].append((re.sub(r"_\d+$", "", e.get("name")), canon(e)[2]))
        else: out[e.tag.lower()].append(canon(e))
    return out


# ------------------------------------------------------------------- ODB++

def odb(folder):
    folder = Path(folder)
    out = collections.defaultdict(list)
    files = {f.relative_to(folder).as_posix(): f for f in folder.rglob("*") if f.is_file()}
    for name, f in files.items():
        out["files"].append(name)
        text = f.read_text(encoding="utf-8", errors="replace")
        if name.endswith("/features") or name.endswith("/profile"): features(name, text, out)
        elif name.endswith("/components"): components(name, text, out)
        elif name.endswith("/netlist"): netlist(name, text, out)
        elif name.endswith("eda/data"): eda(text, out)
        elif name.endswith("matrix/matrix") or name.endswith("/tools"): blocks(name, text, out)
        elif name.endswith("eda/shortf"): pass  # Points into eda/data by number.
        else:
            for line in text.splitlines():
                if re.match(r"(CREATION_DATE|SAVE_DATE|SAVE_APP|ODB_SOURCE|MAX_UID)=", line) or not line.strip(): continue
                out[name].append(tuple(map(value, line.strip().split())))
    return out


def attributes(line, names, texts):
    """`body;0=1,1` with the numbers looked up. Item IDs are generated."""
    body, _, tail = line.partition(";")
    found = []
    for a in filter(None, tail.split(";")[0].split(",")):
        k, eq, v = a.partition("=")
        key = names.get(k, k)
        if key in (".ipc_via_type_top", ".ipc_via_type_bottom"):
            # IPC-4761 types are text attributes even when the text is a digit.
            found.append((key, texts[v]))
        else:
            found.append((key, texts.get(v, v) if key in (".geometry", ".string", ".net_name") else value(v) if eq else ""))
    return body.split(), tuple(sorted(found, key=repr))


def features(name, text, out):
    short = name.replace("steps/pcb/", "").replace("layers/", "").replace("/features", "")
    symbols, names, texts = {}, {}, {}
    surface, contour = None, None
    for line in text.splitlines():
        if not line or line[0] == "#": continue
        if line[0] in "$@&":
            k, _, v = line[1:].partition(" ")
            {"$": symbols, "@": names, "&": texts}[line[0]][k] = symbol(v) if line[0] == "$" else v
            continue
        w = line.split()
        if w[0] == "S":
            body, attrs = attributes(line, names, texts)
            surface = [tuple(body), attrs]
        elif w[0] == "OB": contour = [w[3], [(value(w[1]), value(w[2]))]]
        elif w[0] == "OS" and contour: contour[1].append((value(w[1]), value(w[2])))
        elif w[0] == "OC" and contour: contour[1].append(tuple(map(value, w)))
        elif w[0] == "OE" and contour: surface.append((contour[0], ring(contour[1]))); contour = None
        elif w[0] == "SE": out[f"{short}: surface"].append((surface[0], surface[1], tuple(sorted(surface[2:], key=repr)))); surface = None
        elif w[0] in "PLAT":
            body, attrs = attributes(line, names, texts)
            at = {"P": 3, "L": 5, "A": 7}.get(w[0])
            if at and at < len(body): body[at] = symbols.get(body[at], ("missing", body[at]))
            out[f"{short}: {dict(P='pad', L='line', A='arc', T='text')[w[0]]}"].append((tuple(value(b) if isinstance(b, str) else b for b in body), attrs))
        else: out[f"{short}: header"].append(tuple(map(value, w)))


def symbol(s):
    parts = re.findall(r"[a-zA-Z_]+|[\d.]+", s)
    return tuple(value(p) for p in parts)


def nets_of(folder_text):
    return {m[1]: m[2] for m in re.finditer(r"(?m)^\$(\d+) (.*)$", folder_text)}


def components(name, text, out):
    names, texts, item = {}, {}, None
    side = "top" if "top" in name else "bottom"
    # Net and package numbers point into other files; those are compared there.
    for line in text.splitlines() + ["CMP"]:
        if not line or line[0] == "#": continue
        if line[0] in "@&":
            k, _, v = line[1:].partition(" ")
            (names if line[0] == "@" else texts)[k] = v
        elif line.startswith("CMP"):
            if item: out[f"{side} parts"].append((item[0], item[1], tuple(sorted(item[2], key=repr))))
            body, attrs = attributes(line, names, texts)
            item = [tuple(map(value, body[2:])), attrs, []]
        elif line.startswith("PRP") and item: item[2].append(line)
        elif line.startswith("TOP") and item:
            w = line.split()
            item[2].append(tuple(map(value, w[2:6])) + (w[-1],))


def netlist(name, text, out):
    nets = nets_of(text)
    for line in text.splitlines():
        if not line or line[0] in "#$H" or line.startswith("UNITS"): continue
        k, *rest = line.split()
        out["netlist points"].append((nets.get(k, "?" + k),) + tuple(map(value, rest)))


def eda(text, out):
    layers, net, package = [], None, None
    for line in text.splitlines():
        w = line.split()
        if not w or line[0] in "#@&": continue
        if w[0] == "LYR": layers = w[1:]; out["eda layers"].append(tuple(sorted(layers)))
        elif w[0] == "NET":
            net, package = [w[1], collections.Counter()], None
            out["eda nets"].append(net)
        elif w[0] == "SNT" and net: net[1][(w[1],) + tuple(w[2:3])] += 1
        elif w[0] == "FID" and net: net[1][w[1], layers[int(w[2])] if int(w[2]) < len(layers) else w[2]] += 1
        elif w[0] == "PKG":
            package, net = [tuple(map(value, line.split(";")[0].split())), []], None
            out["eda packages"].append(package)
        elif package: package[1].append(tuple(map(value, w)))
    for key in ("eda nets", "eda packages"):
        out[key] = [(a, tuple(sorted(b.items())) if isinstance(b, dict) else tuple(b)) for a, b in out[key]]


def blocks(name, text, out):
    short = name.split("/")[-2] + " tools" if name.endswith("tools") else "matrix"
    for m in re.finditer(r"(\w+) \{(.*?)\}", text, re.S):
        rows = [l.strip().partition("=") for l in m[2].splitlines() if l.strip()]
        # ID and REF are generated; ROW is the real layer order.
        out[short].append((m[1],) + tuple((k, value(v)) for k, _, v in rows if k not in ("ID", "REF")))


# -------------------------------------------------------------- comparison

def shape(r):
    """The record without its numbers, and the numbers."""
    nums = []
    def walk(x):
        if isinstance(x, Num): nums.append(x); return "#"
        if isinstance(x, tuple): return tuple(map(walk, x))
        return x
    return walk(r), nums


def leftovers(want, have):
    """Records without a partner. Exact ones pair first, then within 2 nm."""
    a, b = collections.Counter(map(repr, want)), collections.Counter(map(repr, have))
    la, lb = a - b, b - a
    if not la or not lb: return sum(la.values()), sum(lb.values()), list(la)[:2], list(lb)[:2]
    def pick(records, left):
        left, out = collections.Counter(left), []
        for r in records:
            k = repr(r)
            if left[k] > 0: left[k] -= 1; out.append((shape(r), k))
        return out
    pool = collections.defaultdict(list)
    for (s, n), k in pick(have, lb):
        pool[repr(s), round(n[0], 2) if n else 0].append((n, k))
    miss = []
    for (s, n), k in pick(want, la):
        for near in ((0, 0.01, -0.01) if n else (0,)):
            bucket = pool.get((repr(s), round(n[0] + near, 2) if n else 0), [])
            hit = next((i for i, (m, _) in enumerate(bucket) if all(abs(x - y) <= 2.5e-6 for x, y in zip(n, m))), None)
            if hit is not None: bucket.pop(hit); break
        else: miss.append(k)
    extra = [k for v in pool.values() for _, k in v]
    return len(miss), len(extra), miss[:2], extra[:2]


def export(cli, fmt, board, dest):
    flags = ["--compression", "none"] if fmt == "odb" else []
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")}
    t = time.monotonic()
    r = subprocess.run([cli, "pcb", "export", fmt, *flags, "-o", str(dest), str(board)], capture_output=True, text=True, env=env)
    if r.returncode or not dest.exists(): raise RuntimeError(f"{cli} {fmt} {board.name}: status {r.returncode}\n{r.stderr or r.stdout}")
    return (time.monotonic() - t) * 1000


def compare(job):
    cli, fmt, board, verbose = job
    with tempfile.TemporaryDirectory(prefix="interchange-", dir=os.environ.get("BP_TMP")) as t:
        name = "x.xml" if fmt == "ipc2581" else "tree"
        a, b = Path(t, "want-" + name), Path(t, "have-" + name)
        slow, fast = export(ORACLE, fmt, board, a), export(cli, fmt, board, b)
        read = ipc2581 if fmt == "ipc2581" else odb
        want, have = read(a), read(b)
    lines, total, bad = [], 0, 0
    for key in sorted(set(want) | set(have)):
        miss, extra, ma, mb = leftovers(want.get(key, []), have.get(key, []))
        total += max(len(want.get(key, [])), len(have.get(key, [])))
        if not (miss or extra): continue
        bad += max(miss, extra)
        lines.append(f"  {key}: {miss} of {len(want.get(key, []))} missing, {extra} of {len(have.get(key, []))} extra")
        if verbose: lines += [f"    kicad {x[:400]}" for x in ma] + [f"    blood {x[:400]}" for x in mb]
    if fmt == "odb" and bad:
        def heights(data):
            return sum(".comp_height" in dict(attrs) for side in ("top parts", "bottom parts")
                       for _, attrs, _ in data.get(side, ()))
        expected, actual = heights(want), heights(have)
        if actual < expected:
            lines.append(f"  Component heights present on {actual} placements, KiCad has {expected}. "
                         "Check KICAD10_3DMODEL_DIR and BACKPLANE_STEP2GLB. "
                         "Use a backplane-step2glb build accepting --linear and --angular.")
    head = f"{'FAIL' if bad else 'ok  '} {fmt} {board.stem}: {total - bad}/{total} items match, {fast:.0f} ms against {slow:.0f} ms"
    return bad, "\n".join([head] + lines)


def main():
    args = [a for a in sys.argv[1:] if a != "-v"]
    if not args: sys.exit(__doc__)
    cli = ORACLE if args[0] == "kicad-cli" else os.path.abspath(args[0])
    formats = [a for a in args[1:] if a in ("ipc2581", "odb")] or ["ipc2581", "odb"]
    boards = [Path(a) for a in args[1:] if a not in ("ipc2581", "odb")] or BOARDS
    for b in boards:
        if not b.is_file(): sys.exit(f"missing board: {b}")
    jobs = [(cli, f, b, "-v" in sys.argv) for f in formats for b in boards]
    # Preserve completed comparisons even if a later export fails or runs out of memory.
    workers = min(int(os.environ.get("KICAD_INTERCHANGE_JOBS", "1")), len(jobs))
    failed = False
    with concurrent.futures.ProcessPoolExecutor(workers) as pool:
        for bad, text in pool.map(compare, jobs):
            print(text, flush=True)
            failed |= bool(bad)
    sys.exit(failed)


if __name__ == "__main__": main()
