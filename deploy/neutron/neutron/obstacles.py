"""Everything a track, via or pour has to keep away from, as shapes with names: the same list for the routers, the zone
filler, length matching and `nt.obstacles`."""
from __future__ import annotations

import math
import re
from dataclasses import dataclass, field
from typing import Any, Iterable

from . import board, sexpr, teardrops


@dataclass
class Item:
    """One obstacle. Its copper is `shape` widened by `radius`."""

    kind: str  # pad, hole (unplated), track, via, graphic, pour, keepout
    net: str
    shape: Any
    radius: float
    layers: frozenset[str]
    ref: str = ""  # "U1.5", or the name of a pour or keepout
    at: tuple[float, float] | None = None
    tracks: bool = True  # stops tracks on its layers
    vias: bool = True  # stops vias
    copper: bool = True  # stops pours
    clearance: float = 0.0  # its own, when that is wider than the caller's
    nets: frozenset[str] = frozenset()  # of a net tie: the nets its copper joins
    info: dict[str, Any] = field(default_factory=dict)

    def solid(self) -> Any:
        return self.shape.buffer(self.radius) if self.radius else self.shape

    def is_foreign(self, net: str) -> bool:
        return self.kind in ("keepout", "hole") or not net or (self.net != net and net not in self.nets)

    def describe(self, near: Any = None) -> dict[str, Any]:
        """What an agent needs to act on it."""
        x0, y0, x1, y1 = self.shape.bounds
        r = self.radius
        out: dict[str, Any] = {"kind": self.kind}
        if self.ref:
            out["ref"] = self.ref
        if self.net:
            out["net"] = self.net
        out["layers"] = sorted(self.layers)
        if self.at:
            out["at"] = [round(v, 3) for v in self.at]
        out["bbox"] = [round(x0 - r, 3), round(y0 - r, 3), round(x1 + r, 3), round(y1 + r, 3)]
        if near is not None:
            out["gap_mm"] = round(max(0.0, self.shape.distance(near) - r), 3)
        return out


def graphic(g: list[Any], prefix: str) -> Any:
    """The copper of a drawn line, arc, rectangle, circle, polygon or text. None for anything else."""
    from shapely import LineString, Point, box
    from shapely.affinity import rotate
    kind = str(g[0]).removeprefix(prefix)
    half = float(sexpr.scalar(sexpr.first(g, "stroke") or g, "width", 0) or 0) / 2
    if kind == "poly":
        shape = board.polygon(g)
    elif kind == "rect":
        (ax, ay), (bx, by) = board.xy(g, "start"), board.xy(g, "end")
        shape = box(min(ax, bx), min(ay, by), max(ax, bx), max(ay, by))
    elif kind == "circle":
        c = board.xy(g, "center")
        shape = Point(c).buffer(math.dist(c, board.xy(g, "end")))
    elif kind in ("line", "arc"):
        shape = LineString(board.track_path(g)[0])
    elif kind == "text":
        # A box a little larger than the stroke font needs, turned and justified like the text.
        at, eff = sexpr.first(g, "at") or [], sexpr.first(g, "effects") or []
        h, w = (float(v) for v in (sexpr.first(sexpr.first(eff, "font") or [], "size") or [None, 1, 1])[1:3])
        lines = str(g[2] if prefix == "fp_" else g[1]).split("\n")
        just = [str(j) for j in (sexpr.first(eff, "justify") or [])[1:]]
        half_w, half_h = 0.55 * w * max(map(len, lines)) + w / 2, 0.85 * h * len(lines) + h / 4
        x = float(at[1]) + (("left" in just) - ("right" in just)) * (-1 if "mirror" in just else 1) * half_w
        y = float(at[2]) + (("top" in just) - ("bottom" in just)) * half_h
        shape = rotate(box(x - half_w, y - half_h, x + half_w, y + half_h), -(float(at[3]) if len(at) > 3 else 0), origin=(float(at[1]), float(at[2])))
    else:
        return None
    return shape.buffer(half) if half else shape


def collect(ast: list[Any], outlines: bool = False) -> list[Item]:
    """All obstacles of a board. `outlines`: a pour that was never filled counts as copper over its whole outline."""
    from shapely import LineString, Point, union_all
    from shapely.affinity import rotate, translate

    from . import pcb
    ids, copper = board.net_ids(ast), board.copper_layers(ast)
    every = frozenset(copper)
    out: list[Item] = []
    zones = [(z, "") for z in sexpr.find(ast, "zone")]
    for fp in sexpr.find(ast, "footprint"):
        ref = sexpr.get_property(fp, "Reference")
        zones += [(z, ref) for z in sexpr.find(fp, "zone")]
        fx, fy, frot, side = pcb._fp_pose(fp)
        tied = {p for g in (sexpr.first(fp, "net_tie_pad_groups") or [])[1:] for p in re.split(r"[,\s]+", str(g)) if p}
        joined = frozenset(board.net_name(p, ids) for p in sexpr.find(fp, "pad") if str(p[1]) in tied)
        for pad in sexpr.find(fp, "pad"):
            if not sexpr.first(pad, "size"):
                continue
            through = str(pad[2]) in ("thru_hole", "np_thru_hole")
            on = every if through else frozenset(board.layers_of(pad, copper, [side]))
            if not on:
                continue
            at = sexpr.first(pad, "at") or []
            info: dict[str, Any] = {"rot": float(at[3]) if len(at) > 3 else 0.0, "size": board.xy(pad, "size"), "round": pad[3] == "circle", "through": through}
            for key in ("zone_connect", "thermal_gap", "thermal_bridge_width", "clearance"):
                own = pad if sexpr.first(pad, key) else fp
                if sexpr.first(own, key):
                    info[key] = float(sexpr.scalar(own, key))
            out.append(Item("hole" if pad[2] == "np_thru_hole" else "pad", board.net_name(pad, ids), board.pad_shape(fp, pad), 0.0, on, ref=f"{ref}.{pad[1]}" if pad[1] else ref,
                            at=pcb._pad_world_pos(fp, pad), clearance=info.get("clearance", 0.0), info=info))
        for g in fp[1:]:
            if isinstance(g, list) and g and str(g[0]).startswith("fp_") and str(sexpr.scalar(g, "layer", "")).endswith(".Cu"):
                shape = graphic(g, "fp_")
                if shape is not None:
                    out.append(Item("graphic", "", translate(rotate(shape, -frot, origin=(0, 0)), fx, fy), 0.0, frozenset([str(sexpr.scalar(g, "layer"))]), ref=ref, nets=joined))
    for t in board.tracks(ast):
        r = float(sexpr.scalar(t, "width", 0.2)) / 2 + (board.ARC_ERROR if t[0] == "arc" else 0.0)
        out.append(Item("track", board.net_name(t, ids), LineString(board.track_path(t)[0]), r, frozenset([str(sexpr.scalar(t, "layer", "F.Cu"))])))
    for v in sexpr.find(ast, "via"):
        if not sexpr.first(v, "at"):
            continue
        ends = [str(x) for x in (sexpr.first(v, "layers") or [None, "F.Cu", "B.Cu"])[1:3]]
        i, j = (copper.index(e) if e in copper else k for k, e in zip((0, len(copper) - 1), ends))
        at = board.xy(v, "at")
        out.append(Item("via", board.net_name(v, ids), Point(at), float(sexpr.scalar(v, "size", 0.45)) / 2, frozenset(copper[min(i, j) : max(i, j) + 1]), at=at, info={"drill": float(sexpr.scalar(v, "drill", 0.2))}))
    for g in ast[1:]:
        if isinstance(g, list) and g and str(g[0]).startswith("gr_") and str(sexpr.scalar(g, "layer", "")).endswith(".Cu"):
            shape = graphic(g, "gr_")
            if shape is not None:
                out.append(Item("graphic", board.net_name(g, ids), shape, 0.0, frozenset([str(sexpr.scalar(g, "layer"))])))
    for z, ref in zones:
        ko, name = sexpr.first(z, "keepout"), str(sexpr.scalar(z, "name", "")) or ref
        on = frozenset(board.layers_of(z, copper))
        rings = [board.polygon(p) for p in sexpr.find(z, "polygon")]
        if ko:
            stops = {k: sexpr.scalar(ko, k) == "not_allowed" for k in ("tracks", "vias", "copperpour")}
            if any(stops.values()) and rings:
                out.append(Item("keepout", "", union_all(rings), 0.0, on, ref=name, tracks=stops["tracks"], vias=stops["vias"], copper=stops["copperpour"]))
            continue
        net, own = board.net_name(z, ids), float(sexpr.scalar(sexpr.first(z, "connect_pads") or [], "clearance", 0) or 0)
        if teardrops.is_teardrop(z):
            out.append(Item("track", net, union_all(rings + [board.polygon(f) for f in sexpr.find(z, "filled_polygon")]), 0.0, on))
            continue
        filled: dict[str, list[Any]] = {}
        for f in sexpr.find(z, "filled_polygon"):
            for layer in board.layers_of(f, copper, on):
                filled.setdefault(layer, []).append(board.polygon(f))
        for layer in sorted(on, key=copper.index):
            shape = union_all(filled[layer]) if layer in filled else union_all(rings) if outlines and not filled and rings else None
            if shape is not None and not shape.is_empty:
                out.append(Item("pour", net, shape, 0.0, frozenset([layer]), ref=name, clearance=own, info={"filled": layer in filled}))
    return [i for i in out if not i.shape.is_empty]


def listing(ast: list[Any], layer: str | None = None, bbox: list[float] | None = None, exclude_nets: Iterable[str] = ()) -> list[dict[str, Any]]:
    """The obstacles on a layer and in a box, as plain rows."""
    from shapely import box
    skip = set(exclude_nets)
    area = box(*bbox) if bbox else None
    rows = []
    for i in collect(ast, outlines=True):
        if (i.net and i.net in skip) or (layer and layer not in i.layers) or (area is not None and not i.shape.dwithin(area, i.radius)):
            continue
        row = i.describe()
        if i.kind == "keepout":
            row["stops"] = [k for k, on in (("tracks", i.tracks), ("vias", i.vias), ("pours", i.copper)) if on]
        if i.kind == "pour" and not i.info["filled"]:
            row["filled"] = False
        if i.kind == "track" and i.shape.geom_type == "LineString":
            row["path"] = [[round(x, 3), round(y, 3)] for x, y in (i.shape.coords if len(i.shape.coords) <= 12 else (i.shape.coords[0], i.shape.coords[-1]))]
            row["width"] = round(2 * i.radius, 3)
        rows.append(row)
    return rows


def blocking(items: Iterable[Item], net: str | Iterable[str], shape: Any, reach: float, layers: Iterable[str] | None = None, via: bool = False,
             start: tuple[float, float] | None = None, limit: int = 5) -> list[dict[str, Any]]:
    """The obstacles that copper of `net` along `shape` would touch or crowd, nearest to `start` first.

    `reach`: half the track's width plus its clearance. `gap_mm` is the free distance from `start` to each.
    """
    from shapely import Point
    own, on = [net] if isinstance(net, str) else list(net), set(layers) if layers else None
    near = Point(start) if start else shape
    hits = [
        i for i in items
        if all(i.is_foreign(n) for n in own) and (i.vias if via else i.tracks) and (via or on is None or on & i.layers)
        and i.shape.dwithin(shape, i.radius + max(reach, i.clearance))
    ]
    hits.sort(key=lambda i: i.shape.distance(near) - i.radius)
    return [i.describe(near) for i in hits[:limit]]


def stuck(items: list[Item], net: str, at: tuple[float, float], layer: str, end: tuple[float, float], reach: float, via_reach: float,
          back: tuple[tuple[float, float], str] | None = None, start: tuple[float, float] | None = None) -> list[dict[str, Any]]:
    """What keeps a route that got to `at` from its `end`. `back`: how far the way back from the end came, when the end is
    the side that is shut in; what shuts it in comes first."""
    from shapely import LineString, Point

    def ahead(p: tuple[float, float], lay: str, q: tuple[float, float]) -> list[dict[str, Any]]:
        line = LineString([p, q]) if math.dist(p, q) > 1e-6 else Point(p)
        return blocking(items, net, line, reach, [lay], start=p) or blocking(items, net, Point(p).buffer(0.5), reach, [lay], start=p)
    rows = ahead(back[0], back[1], start) if back and start else []
    if back and math.dist(at, end) < 1.0 and back[1] != layer:  # over the end, on another layer: no room for a via
        rows += blocking(items, net, Point(at), via_reach, via=True, start=at)
    rows += ahead(at, layer, end)
    return [r for i, r in enumerate(rows) if all({**r, "gap_mm": 0} != {**q, "gap_mm": 0} for q in rows[:i])][:6]


def sentence(rows: list[dict[str, Any]], limit: int = 3) -> str:
    """`blocking` in words, for an error message."""
    def one(r: dict[str, Any]) -> str:
        at = r.get("at") or [round((r["bbox"][0] + r["bbox"][2]) / 2, 2), round((r["bbox"][1] + r["bbox"][3]) / 2, 2)] if "bbox" in r else r.get("at")
        return " ".join(str(x) for x in (r["kind"], r.get("ref", ""), f"[{r['net']}]" if r.get("net") else "", f"on {'/'.join(r['layers'])}" if r.get("layers") else "", f"at {at}") if x)
    more = f" (+{len(rows) - limit} more)" if len(rows) > limit else ""
    return "; ".join(one(r) for r in rows[:limit]) + more
