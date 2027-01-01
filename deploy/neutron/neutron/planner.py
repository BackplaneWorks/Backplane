"""Finds the calls, operations and recipes for a task. Offline BM25, well under a millisecond, answers in plain text."""
from __future__ import annotations

import math
import re
from collections import Counter
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

from .errors import close
from .ops import PCB_OPS, SCH_OPS

if TYPE_CHECKING:
    from .recipes import Library

STOP = frozenset("a an the to of in on for and or with by at from into is are be it this that as use using via then each all any i my me we our want need how do can should would please some make".split()) - {"via"}
SYNONYMS = {
    "trace": ("track", "route"), "track": ("route",), "wire": ("route", "track"), "connect": ("route", "wire", "pin"), "diff": ("differential", "pair"),
    "diffpair": ("differential", "pair", "skew"), "usb": ("differential", "pair"), "ddr": ("length", "match", "bundle"), "length": ("skew", "meander", "tune"),
    "skew": ("length", "match", "meander"), "tune": ("length", "meander"), "pour": ("zone", "plane"), "plane": ("zone", "pour"), "fill": ("zone", "refill"),
    "gerber": ("fab",), "jlc": ("jlcpcb", "fab"), "order": ("fab", "release"), "manufacture": ("fab", "gerber"), "production": ("fab", "release"),
    "bom": ("material", "part"), "datasheet": ("pinout", "verify"), "part": ("symbol", "footprint", "component"), "component": ("part", "footprint"),
    "move": ("place",), "align": ("place", "distribute"), "rotate": ("place",), "picture": ("render", "image"), "image": ("render",), "screenshot": ("render",),
    "show": ("render", "list"), "look": ("render",), "verify": ("check", "audit"), "validate": ("check", "drc", "erc"), "error": ("drc", "erc", "check"),
    "netlist": ("net", "parity"), "sync": ("update", "parity"), "update": ("sync",), "clean": ("beautify", "tidy"), "cleanup": ("beautify", "tidy"),
    "silk": ("silkscreen",), "refdes": ("silkscreen", "label"), "bypass": ("decoupling",), "decouple": ("decoupling", "stub"), "cap": ("capacitor", "decoupling"),
    "resistance": ("drop", "dc"), "ir": ("drop", "resistance"), "ohm": ("impedance",), "50ohm": ("impedance",), "impedance": ("width", "stackup"),
    "revert": ("undo",), "rollback": ("undo", "checkpoint"), "history": ("checkpoint",), "delete": ("remove", "clear"), "erase": ("remove", "clear"),
    "ground": ("gnd", "stitch"), "gnd": ("ground",), "shield": ("fence",), "antenna": ("rf", "keepout"), "microcontroller": ("mcu",), "regulator": ("buck", "power"),
    "kelvin": ("sense", "tie", "shunt"), "star": ("tie", "ground"), "tie": ("net",), "agnd": ("tie", "ground"), "pgnd": ("tie", "ground"),
    "refill": ("fill", "zone"), "block": ("obstacle",), "collision": ("obstacle", "clearance"), "blocker": ("obstacle",), "autoroute": ("route", "net"), "autorouter": ("route", "net"),
    "meander": ("length", "match"), "serpentine": ("length", "match", "meander"), "nc": ("connect", "pin"), "unconnected": ("connect", "pin"),
    "find": ("search",), "spot": ("near", "place"), "beside": ("near",), "next": ("near",), "lookup": ("search",), "class": ("netclass",), "rule": ("netclass", "drc"), "procedure": ("recipe",), "macro": ("recipe",), "reuse": ("recipe",),
}
# One line that runs, for the calls used most: shown with the first hit, so that nothing has to be looked up after it.
EXAMPLES = {
    "place_near": "nt.place_near({'C5': 'U1.26', 'C6': 'U1.31'}, side='B', reach=2)",
    "around": "nt.around('U1.26', reach=2, layers='B.Cu')  # or nt.around([x0, y0, x1, y1])",
    "place_footprint": "nt.place_footprint('J1', 30, 40, rot=90, side='F', ref_at=[0, -3])",
    "route_track": "nt.route_track('+5V', ['J1.1', [32, 40], 'C1.1'], layer='F.Cu', width=0.5)",
    "route_nets": "r = nt.route_nets([{'net': 'SDA', 'start': 'U1.5', 'end': 'R3.1', 'width': 0.2}]); r['failed']",
    "add_zone": "nt.add_zone('GND', 'B.Cu', [[0, 0], [40, 0], [40, 30], [0, 30]]); nt.fill_zones()",
    "add_symbol": "nt.add_symbol('R1', 'Device:R', 100, 80, value='10k', footprint='Resistor_SMD:R_0603_1608Metric')",
    "connect_pin": "nt.connect_pin('U1', {'1': 'GND', 'VCC': '+3V3', '7': None})",
    "netclasses": "nt.netclasses([{'name': 'Power', 'track_width': 0.5, 'clearance': 0.2}], patterns=[{'pattern': '+*', 'netclass': 'Power'}])",
    "set_outline": "nt.set_outline(35, 25, x0=100, y0=80, radius=0)",
    "drc": "nt.drc(parity=True)  # KiCad's own check of the saved board",
    "edit_board": "with nt.edit_board() as ast: [sexpr.set_property(f, 'Value', '1k') for f in sexpr.find(ast, 'footprint') if sexpr.get_property(f, 'Reference') == 'R1']",
}
K1, B = 1.2, 0.75
NAME_WEIGHT = 2.4
FAST_SCORE, FAST_RATIO = 0.42, 2.2


class Entry(NamedTuple):
    name: str
    call: str
    desc: str
    kind: str
    required: int


class Index(NamedTuple):
    docs: list[Entry]
    names: list[Counter[str]]
    texts: list[Counter[str]]
    lengths: list[int]
    idf: dict[str, float]
    mean: float


def tokenize(text: str) -> list[str]:
    text = re.sub(r"([a-z0-9])([A-Z])", r"\1 \2", text or "")
    out = []
    for t in re.split(r"[^A-Za-z0-9]+", text.lower()):
        if not t or t in STOP:
            continue
        if len(t) > 4 and t.endswith("ies"):
            t = t[:-3] + "y"
        elif len(t) > 3 and t.endswith("s") and not t.endswith("ss"):
            t = t[:-1]
        out.append(t)
    return out


def _entries(lib: "Library") -> list[tuple[Entry, str]]:
    from .sdk import PRIMS, Neutron, signature
    import inspect
    rows = []
    for name, (group, tags) in PRIMS.items():
        doc = " ".join((inspect.getdoc(getattr(Neutron, name)) or "").split())
        sig = signature(name)
        rows.append((Entry(name, f"nt.{name}{sig}", doc, "call", 0), f"{tags} {group}"))
    for spec in [*PCB_OPS.values(), *SCH_OPS.values()]:
        rows.append((Entry(spec.name, f"nt.{spec.sig}", spec.desc, "op", len(spec.required)), spec.tags))
    for r in lib.all().values():
        parts = " ".join(r.info.get("parts", ()))
        rows.append((Entry(r.name, r.call_line(), r.summary, "recipe", 0), " ".join(r.tags) + " " + parts))
    return rows


def _build(lib: "Library") -> Index:
    docs, names, texts, lengths = [], [], [], []
    df: Counter[str] = Counter()
    for e, tags in _entries(lib):
        n, t = Counter(tokenize(e.name)), Counter(tokenize(tags) * 2 + tokenize(e.desc))
        docs.append(e)
        names.append(n)
        texts.append(t)
        lengths.append(sum(t.values()))
        df.update(n.keys() | t.keys())
    total = len(docs)
    return Index(docs, names, texts, lengths, {t: math.log(1 + (total - m + 0.5) / (m + 0.5)) for t, m in df.items()}, sum(lengths) / total or 1.0)


def _index(lib: "Library") -> Index:
    lib.project()  # notices changed recipe files and moves the version on
    key = (lib.version, len(lib.all()))
    hit = getattr(lib, "_plan_index", None)
    if hit is None or hit[0] != key:
        hit = (key, _build(lib))
        lib._plan_index = hit  # type: ignore[attr-defined]
    return hit[1]


def search(lib: "Library", query: str) -> list[tuple[float, Entry]]:
    """Entries by score. 1.0 would be a name that is exactly the query."""
    ix = _index(lib)
    words = list(dict.fromkeys(tokenize(query)))
    terms: dict[str, float] = {}
    for w in words:
        known = w in ix.idf
        if not known and w not in SYNONYMS and len(w) > 3:
            near = close(w, ix.idf, n=1, cutoff=0.8)
            if near:
                terms[near[0]] = max(terms.get(near[0], 0), 0.8)
        terms[w] = 1.0
        for s in SYNONYMS.get(w, ()):
            terms.setdefault(s, 0.45)
    ideal = sum(ix.idf.get(w, 2.0) for w in words) * (K1 + 1) * NAME_WEIGHT or 1.0
    plain = "_".join(re.split(r"[^a-z0-9]+", query.lower().strip().removeprefix("nt.")))
    out = []
    for i, e in enumerate(ix.docs):
        s = 0.0
        norm = K1 * (1 - B + B * ix.lengths[i] / ix.mean)
        for t, weight in terms.items():
            idf = ix.idf.get(t)
            if idf is None:
                continue
            if t in ix.names[i]:
                s += weight * idf * (K1 + 1) * NAME_WEIGHT * 0.6
            f = ix.texts[i].get(t)
            if f:
                s += weight * idf * f * (K1 + 1) / (f + norm)
        if s:
            s = s / ideal + (0.6 if plain == e.name else 0.0)
            out.append((s, e))
    out.sort(key=lambda x: (-x[0], x[1].name))
    return out


def _short(call: str, keep: int = 5) -> str:
    """A signature without its long tail of options."""
    head, _, body = call.partition("(")
    parts, depth, cur = [], 0, ""
    for ch in body[:-1]:
        depth += (ch in "([{") - (ch in ")]}")
        if ch == "," and depth == 0:
            parts.append(cur.strip())
            cur = ""
        else:
            cur += ch
    if cur.strip():
        parts.append(cur.strip())
    need = [p for p in parts if "=" not in p or "=<" in p]
    n = max(keep, len(need) + 1)
    return call if len(parts) <= n else f"{head}({', '.join(parts[:n])}, ...)"


def _line(e: Entry, full: bool) -> str:
    desc = e.desc if full else e.desc.split(". ")[0].rstrip(".") + "."
    if e.kind == "recipe":
        desc = f"recipe. {e.desc and desc}".rstrip()
    more = f"\n    e.g. {EXAMPLES[e.name]}" if full and e.name in EXAMPLES else ""
    return f"{e.call if full else _short(e.call)}  # {desc}{more}"


def guide() -> str:
    """How to work with Neutron, for an agent that starts."""
    return (Path(__file__).parent / "guide.md").read_text(encoding="utf-8")


def plan(lib: "Library", query: str = "", limit: int = 8) -> str:
    q = " ".join(str(query or "").split())[:600]
    if q.lower() == "guide":
        return guide()
    if not q:
        return overview(lib)
    limit = max(1, min(20, int(limit)))
    steps = [s.strip() for s in re.split(r"[,;\n]|\bthen\b", str(query)[:600]) if tokenize(s)]
    if len(steps) > 1:
        seen: set[str] = set()
        rows = []
        for step in steps[:8]:
            hits = [h for h in search(lib, step) if h[1].name not in seen][:2]
            if len(hits) == 2 and hits[1][0] < 0.6 * hits[0][0]:
                hits.pop()
            seen.update(e.name for _, e in hits)
            rows.append(f"## {step}")
            rows += [_line(e, i == 0) for i, (_, e) in enumerate(hits)] or ["nothing found"]
        return "\n".join(rows)
    hits = search(lib, q)
    if not hits:
        return f"Nothing found for {q!r}.\n{overview(lib)}"
    top = hits[0][0]
    if top >= FAST_SCORE and (len(hits) == 1 or top >= FAST_RATIO * hits[1][0]):
        return _line(hits[0][1], True)
    kept = [h for h in hits[:limit] if h[0] >= 0.25 * top]
    return "\n".join(_line(e, i < 2) for i, (_, e) in enumerate(kept))


def overview(lib: "Library") -> str:
    """The whole surface by group, names only."""
    from .sdk import PRIMS
    groups: dict[str, list[str]] = {}
    for n, (g, _) in PRIMS.items():
        groups.setdefault(g, []).append(n)
    rows = [f"{g}: {', '.join(v)}" for g, v in groups.items()]
    rows += [f"board operations: {', '.join(PCB_OPS)}", f"schematic operations: {', '.join(SCH_OPS)}"]
    by: dict[str, list[str]] = {}
    for n, r in sorted(lib.all().items()):
        by.setdefault(r.scope, []).append(n)
    rows += [f"{scope} recipes: {', '.join(v)}" for scope, v in by.items()]
    return "\n".join([*rows, "All are methods of nt. nt.help(name) explains one."])
