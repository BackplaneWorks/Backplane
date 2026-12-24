"""What changed between two versions of a design file, in a few numbers."""
from __future__ import annotations

from collections import Counter
from typing import Any

from . import sexpr, teardrops

PCB_KINDS = {"segment": "tracks", "arc": "tracks", "via": "vias", "zone": "zones", "footprint": "footprints"}
SCH_KINDS = {"symbol": "symbols", "wire": "wires", "label": "labels", "global_label": "labels", "hierarchical_label": "labels", "no_connect": "no_connects", "sheet": "sheets"}
SHOW = 12
STALE = "older than this change; refill with nt.fill_zones()"


def _key(node: Any) -> Any:
    """A hashable form of a node without its uuid."""
    return tuple(_key(c) if isinstance(c, list) else c for c in node if not (isinstance(c, list) and c and c[0] == "uuid"))


def _parts(ast: list[Any], tag: str) -> dict[str, list[Any]]:
    return {sexpr.get_property(n, "Reference") or f"?{i}": n for i, n in enumerate(sexpr.find(ast, tag))}


def _short(names: list[str]) -> list[str]:
    return names if len(names) <= SHOW else [*names[:SHOW], f"+{len(names) - SHOW} more"]


def _fills(ast: list[Any]) -> list[Any]:
    """The filled copper of every pour. A teardrop is a zone too, but is drawn whole."""
    return [f for z in sexpr.find(ast, "zone") if not teardrops.is_teardrop(z) for f in sexpr.find(z, "filled_polygon")]


def _stale(old: list[Any], new: list[Any], changed: set[str]) -> bool:
    return bool(changed - {"graphics", "settings", "zones", "edited", "fills"}) and bool(_fills(old)) and _fills(old) == _fills(new)


def documents(old: list[Any] | None, new: list[Any] | None, filled: list[Any] | None = None) -> dict[str, Any]:
    """Counts per kind ("+3 -1") and the parts added, removed, moved or changed. Empty: the same content.

    `filled`: the board as nt.fill_zones left it in this run. Only what changed after that makes its fills old.
    """
    old, new = old or [], new or []
    kinds = PCB_KINDS if (new or old or [""])[0] == "kicad_pcb" else SCH_KINDS
    part = "footprint" if kinds is PCB_KINDS else "symbol"
    out: dict[str, Any] = {}
    a, b = _parts(old, part), _parts(new, part)
    moved, edited = [], []
    for r in a.keys() & b.keys():
        x, y = a[r], b[r]
        if x is y or x == y:
            continue
        where = sexpr.first(x, "at") != sexpr.first(y, "at") or sexpr.scalar(x, "layer") != sexpr.scalar(y, "layer")
        (moved if where else edited).append(r)
    for label, names in (("added", b.keys() - a.keys()), ("removed", a.keys() - b.keys()), ("moved", moved), ("edited", edited)):
        if names:
            out[label] = _short(sorted(names))
    counts: dict[str, list[Counter[Any]]] = {}
    for side, doc in enumerate((old, new)):
        for n in doc[1:]:
            if not isinstance(n, list) or not n or n[0] == part or n[0] in ("version", "generator", "generator_version", "net", "uuid"):
                continue
            label = kinds.get(n[0]) or ("graphics" if str(n[0]).startswith("gr_") or n[0] in ("rectangle", "text", "polyline") else "settings")
            counts.setdefault(label, [Counter(), Counter()])[side][_key(n)] += 1
    for label, (x, y) in counts.items():
        plus, minus = sum((y - x).values()), sum((x - y).values())
        if plus or minus:
            out[label] = " ".join(s for s in (f"+{plus}" if plus else "", f"-{minus}" if minus else "") if s)
    if kinds is PCB_KINDS and (_stale(old, new, set(out)) if filled is None else _stale(filled, new, set(documents(filled, new)))):
        out["fills"] = STALE
    return out
