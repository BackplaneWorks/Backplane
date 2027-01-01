"""Finds places for parts next to the pads they belong to: all parts of one call together, on either side, clear of everything."""
from __future__ import annotations

import math
import time
from pathlib import Path
from typing import Any

from . import board, obstacles, pcb, safety, sexpr, zones
from .errors import NeutronError

ROTATIONS = (0, 90, 180, 270, 45, 135, 225, 315)
SKEWED = 0.15  # what a 45-degree turn costs, in mm of distance
CROSSING = 1.0  # what a straight way to the pad across another net's copper costs
LANDS = 0.5  # what a pad saves by landing on a track that is there for it, in mm: no new track to draw
KEEP = 120  # places kept per part for the search over all parts
SEARCH_S = 6.0


def courtyard(fp: list[Any], grow: float = 0.25) -> Any:
    """The part's courtyard on its own side in board coordinates; its pads with a margin when it has none."""
    from shapely import LineString, box, build_area, union_all, unary_union
    from shapely.affinity import rotate, translate
    x, y, rot, side = pcb._fp_pose(fp)
    layer, lines, areas = side[0] + ".CrtYd", [], []
    for g in fp[1:]:
        if not (isinstance(g, list) and g and str(g[0]).startswith("fp_") and str(sexpr.scalar(g, "layer", "")) == layer):
            continue
        kind = str(g[0])[3:]
        if kind in ("line", "arc"):
            lines.append(LineString(board.track_path(g)[0]))
        elif kind == "rect":
            (ax, ay), (bx, by) = board.xy(g, "start"), board.xy(g, "end")
            areas.append(box(min(ax, bx), min(ay, by), max(ax, bx), max(ay, by)))
        elif kind == "poly":
            areas.append(board.polygon(g))
        elif kind == "circle":
            from shapely import Point
            c = board.xy(g, "center")
            areas.append(Point(c).buffer(math.dist(c, board.xy(g, "end"))))
    if lines:
        joined = build_area(unary_union(lines))
        areas.append(union_all(lines).convex_hull if joined.is_empty else joined)
    if areas:
        return translate(rotate(union_all(areas), -rot, origin=(0, 0)), x, y)
    pads = [board.pad_shape(fp, p) for p in sexpr.find(fp, "pad") if sexpr.first(p, "size")]
    return union_all(pads).envelope.buffer(grow, join_style="mitre") if pads else box(x, y, x, y)


class _Part:
    """One part to place: its candidates, best first."""

    def __init__(self, ref: str, fp: list[Any], target: str, at: tuple[float, float], net: str, side: str) -> None:
        self.ref, self.fp, self.target, self.at, self.net, self.side = ref, fp, target, at, net, side
        self.cost: Any = []
        self.poses: list[tuple[float, float, float]] = []
        self.dist: list[float] = []
        self.pads: dict[str, Any] = {}
        self.yards: Any = []
        self.why: list[dict[str, Any]] = []


def _moved(shape: Any, dx: Any, dy: Any) -> Any:
    """`shape`'s outline at every offset, as an array of polygons."""
    import numpy as np
    import shapely
    ring = np.asarray((shape if shape.geom_type == "Polygon" else shape.convex_hull).exterior.coords)
    return shapely.polygons(ring[None, :, :] + np.stack([dx, dy], axis=1)[:, None, :])


def _candidates(p: _Part, items: list[obstacles.Item], yards: Any, inside: Any, clear: Any, reach: float, rots: tuple[float, ...], ids: dict[str, str]) -> None:
    import numpy as np
    import shapely
    from shapely import Point, union_all
    copper = f"{p.side}.Cu"
    around = Point(p.at).buffer(reach + 12)
    near = [i for i in items if i.shape.dwithin(around, i.radius)]
    nets = {str(q[1]): board.net_name(q, ids) for q in sexpr.find(p.fp, "pad")}

    def walls(net: str, through: bool) -> Any:
        # an own pad may not sit on a via or track of its net's neighbours, and a hole stops every pad
        blocks = [i.shape.buffer(i.radius + max(clear(net, i.net), i.clearance)) for i in near if (through or copper in i.layers) and i.copper and i.is_foreign(net)]
        out = union_all(blocks) if blocks else None
        if out is not None:
            shapely.prepare(out)
        return out
    def stubs(net: str) -> Any:
        lines = [i.shape for i in near if i.kind == "track" and net and i.net == net and copper in i.layers]
        out = union_all(lines) if lines else None
        if out is not None:
            shapely.prepare(out)
        return out
    foreign: dict[tuple[str, bool], Any] = {}
    waiting = {n: stubs(n) for n in set(nets.values())}
    # The parts' own grid of 0.05 mm: what fits between two neighbours often fits at one point only.
    step = 0.05 if reach <= 4 else 0.1 if reach <= 10 else 0.25
    line = np.arange(-math.ceil(reach / step), math.ceil(reach / step) + 1) * step
    gx, gy = (g.ravel() for g in np.meshgrid(line, line))
    disc = np.hypot(gx, gy) <= reach + step
    gx, gy = gx[disc], gy[disc]
    rows = []
    for rot in rots:
        pcb._set_fp_pose(p.fp, 0.0, 0.0, rot)
        pads = [(str(q[1]), board.pad_shape(p.fp, q), str(q[2]) == "thru_hole") for q in sexpr.find(p.fp, "pad") if sexpr.first(q, "size")]
        yard = courtyard(p.fp)
        for num, shape, _ in pads:
            if nets.get(num) != p.net:
                continue
            c = shape.centroid
            x, y = np.round((p.at[0] + gx - c.x) / 0.05) * 0.05, np.round((p.at[1] + gy - c.y) / 0.05) * 0.05
            dist = np.hypot(x + c.x - p.at[0], y + c.y - p.at[1])
            hit = np.flatnonzero(dist <= reach + 1e-9)
            if yards is not None:
                hit = hit[~shapely.intersects(yards, _moved(yard.buffer(-0.005), x[hit], y[hit]))]
            for n, s, through in pads:
                key = (nets.get(n, ""), through)
                if key not in foreign:
                    foreign[key] = walls(*key)
                if len(hit) and foreign[key] is not None:
                    hit = hit[~shapely.intersects(foreign[key], _moved(s, x[hit], y[hit]))]
                if len(hit) and inside is not None:
                    hit = hit[shapely.covers(inside, _moved(s, x[hit], y[hit]))]
            if not len(hit):
                continue
            ways = shapely.linestrings(np.stack([np.tile(p.at, (len(hit), 1)), np.stack([x[hit] + c.x, y[hit] + c.y], axis=1)], axis=1))
            crossed = shapely.intersects(foreign[(p.net, False)], ways) if foreign.get((p.net, False)) is not None else np.zeros(len(hit), bool)
            cost = dist[hit] + SKEWED * bool(rot % 90) + CROSSING * crossed
            for n, s, _ in pads:
                if waiting.get(nets.get(n, "")) is not None:
                    cost = cost - LANDS * shapely.intersects(waiting[nets[n]], _moved(s, x[hit], y[hit]))
            rows += [(float(cost[k]), float(x[i]), float(y[i]), float(rot), float(dist[i])) for k, i in enumerate(hit)]
    rows.sort()
    # Neighbours of a kept place add nothing: keep some that differ, so that two parts wanting one spot find others.
    kept: list[tuple[float, float, float, float, float]] = []
    for r in rows:
        if len(kept) >= KEEP:
            break
        if all(r[3] != k[3] or math.hypot(r[1] - k[1], r[2] - k[2]) >= 0.24 for k in kept):
            kept.append(r)
    p.cost, p.poses, p.dist = [r[0] for r in kept], [(round(r[1], 3), round(r[2], 3), r[3]) for r in kept], [round(r[4], 3) for r in kept]
    if not kept:
        p.why = obstacles.blocking(near, p.net, Point(p.at), reach / 2, [copper], start=p.at, limit=3)
        return
    # The shapes at the kept places, for the check of parts against each other.
    shapes: dict[str, list[Any]] = {}
    from shapely.affinity import translate
    turned: dict[float, tuple[Any, list[tuple[str, Any]]]] = {}
    for x0, y0, rot in p.poses:
        if rot not in turned:
            pcb._set_fp_pose(p.fp, 0.0, 0.0, rot)
            turned[rot] = courtyard(p.fp).buffer(-0.005), [(nets.get(str(q[1]), ""), board.pad_shape(p.fp, q)) for q in sexpr.find(p.fp, "pad") if sexpr.first(q, "size")]
        yard, pads2 = turned[rot]
        p.yards.append(translate(yard, x0, y0))
        by: dict[str, list[Any]] = {}
        for n, s in pads2:
            by.setdefault(n, []).append(translate(s, x0, y0))
        for n, ss in by.items():
            shapes.setdefault(n, []).append(union_all(ss))
    p.pads = {n: np.array(v, dtype=object) for n, v in shapes.items()}
    p.yards = np.array(p.yards, dtype=object)


def _clash(a: _Part, b: _Part, clear: Any) -> Any:
    """Which places of `a` cannot go with which of `b`."""
    import numpy as np
    import shapely
    out = np.zeros((len(a.poses), len(b.poses)), bool)
    if a.side == b.side:
        out |= shapely.intersects(a.yards[:, None], b.yards[None, :])
        for n, s in a.pads.items():
            for m, t in b.pads.items():
                if n != m or not n:
                    out |= shapely.dwithin(s[:, None], t[None, :], clear(n, m))
    return out


def _choose(parts: list[_Part], clear: Any) -> dict[str, int]:
    """One place per part, the cheapest set found; a part that fits nowhere beside the others is left out."""
    import numpy as np
    order = sorted((p for p in parts if p.poses), key=lambda p: (len(p.poses), -p.cost[0]))
    n = len(order)
    bad = {(i, j): _clash(order[i], order[j], clear) for i in range(n) for j in range(i + 1, n)}

    def free(i: int, chosen: list[int | None]) -> Any:
        ok = np.ones(len(order[i].poses), bool)
        for j, c in enumerate(chosen):
            if c is not None and j != i:
                ok &= ~(bad[(j, i)][c, :] if j < i else bad[(i, j)][:, c])
        return ok
    least = [min(p.cost) for p in order]
    rest = [sum(least[i:]) for i in range(n + 1)]
    best: list[Any] = [math.inf, [None] * n]
    until = time.monotonic() + SEARCH_S
    missing = 1000.0

    def go(i: int, chosen: list[int | None], total: float) -> None:
        if total + rest[i] >= best[0] - 1e-9 or (best[0] < missing and time.monotonic() > until) or time.monotonic() > 2 * SEARCH_S + until:
            return
        if i == n:
            best[:] = [total, [*chosen]]
            return
        open_ = np.flatnonzero(free(i, chosen + [None] * (n - i)))
        for c in open_[:24]:
            go(i + 1, [*chosen, int(c)], total + order[i].cost[c])
        go(i + 1, [*chosen, None], total + missing)
    go(0, [], 0.0)
    # Then each part takes the best place the others leave it.
    chosen = best[1]
    for _ in range(4):
        moved = False
        for i in range(n):
            ok = np.flatnonzero(free(i, chosen))
            if len(ok) and (chosen[i] is None or order[i].cost[ok[0]] < order[i].cost[chosen[i]] - 1e-9):
                chosen[i], moved = int(ok[0]), True
        if not moved:
            break
    return {order[i].ref: c for i, c in enumerate(chosen) if c is not None}


def near(ast: list[Any], path: Path, wants: dict[str, str], side: str | None, reach: float, clearance: float | None, rots: tuple[float, ...]) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """Places for `wants` ({part: pad}): the rows that fit and those that do not, with what is in the way."""
    from shapely import union_all
    ids, rules = board.net_ids(ast), zones.Rules(path, ast)
    fps = {str(sexpr.get_property(f, "Reference")): f for f in sexpr.find(ast, "footprint")}
    items = [i for i in obstacles.collect(ast) if i.kind != "pour" and i.ref.rsplit(".", 1)[0] not in wants]

    def clear(a: str, b: str) -> float:
        return max(clearance or 0.0, rules.between(a, b, 0.0)) + 0.002
    edge = board.outline(ast)
    inside = edge.buffer(-rules.edge - 0.005) if edge is not None else None
    if inside is not None:
        import shapely
        shapely.prepare(inside)
    yards: dict[str, Any] = {}
    parts, failed = [], []
    for ref, target in wants.items():
        host, num = target.rsplit(".", 1)
        x, y, net = pcb._get_pad_pos(ast, host, num)
        fp = safety.clone(fps[ref])
        if not net or net not in {board.net_name(q, ids) for q in sexpr.find(fp, "pad")}:
            raise NeutronError(f"{ref} has no pad on {net or 'a net'} of {target}, so it does not belong there")
        on = side or pcb._fp_pose(fps[host])[3][0]
        if pcb._fp_pose(fp)[3][0] != on:
            pcb._flip_fp(fp)
        if on not in yards:
            others = [courtyard(f) for r, f in fps.items() if r not in wants and pcb._fp_pose(f)[3][0] == on]
            yards[on] = union_all(others) if others else None
            if others:
                import shapely
                shapely.prepare(yards[on])
        p = _Part(ref, fp, target, (x, y), net, on)
        _candidates(p, items, yards[on], inside, clear, reach, rots, ids)
        parts.append(p)
    got = _choose(parts, clear)
    rows = []
    for p in parts:
        if p.ref in got:
            k = got[p.ref]
            rows.append({"ref": p.ref, "pad": p.target, "at": [*p.poses[k]], "side": p.side, "mm_to_pad": p.dist[k]})
        else:
            from shapely import Point
            crowd = [r for r, f in fps.items() if r not in wants and pcb._fp_pose(f)[3][0] == p.side and courtyard(f).dwithin(Point(p.at), reach)] if not p.poses else []
            failed.append({"ref": p.ref, "pad": p.target, "why": f"no free place within {reach:g} mm" if not p.poses else "every free place is taken by the other parts of this call", **({"courtyards_near": crowd[:8]} if crowd else {}), **({"blocking_obstacles": p.why} if p.why else {})})
    return rows, failed


def around(ast: list[Any], area: list[float], layers: list[str] | None = None) -> dict[str, Any]:
    """Everything in a box in one compact answer: parts with pose, courtyard and pads, tracks, vias, keepouts and board edge."""
    from shapely import box
    ids, copper = board.net_ids(ast), board.copper_layers(ast)
    region, on = box(*area), set(layers or copper)
    r3 = lambda v: round(float(v), 3)  # noqa: E731
    parts = []
    for fp in sexpr.find(ast, "footprint"):
        x, y, rot, side = pcb._fp_pose(fp)
        yard = courtyard(fp)
        shapes = [(p, board.pad_shape(fp, p)) for p in sexpr.find(fp, "pad") if sexpr.first(p, "size")]
        inside = [(p, s) for p, s in shapes if s.intersects(region)]
        if not inside and not yard.intersects(region):
            continue
        pads = {}
        for p, s in inside:
            lay = [n for n in board.layers_of(p, copper, [side]) if n in on]
            if lay or str(p[2]).endswith("thru_hole"):
                c = pcb._pad_world_pos(fp, p)
                pads.setdefault(str(p[1]), []).append([r3(c[0]), r3(c[1]), *(r3(b - a) for a, b in (s.bounds[::2], s.bounds[1::2])), board.net_name(p, ids)])
        parts.append({"ref": sexpr.get_property(fp, "Reference"), "at": [r3(x), r3(y), r3(rot)], "side": side[0], "courtyard": [r3(v) for v in yard.bounds],
                      "pads": {k: v[0] if len(v) == 1 else v for k, v in pads.items()}, **({"pads_outside": len(shapes) - len(inside)} if len(shapes) > len(inside) else {})})
    tracks: dict[str, list[Any]] = {}
    vias, stops = [], []
    for i in obstacles.collect(ast):
        if not i.shape.dwithin(region, i.radius):
            continue
        if i.kind == "track" and i.layers & on and i.shape.geom_type == "LineString":
            pts = list(i.shape.coords)
            pts = pts if len(pts) <= 4 else [pts[0], pts[len(pts) // 2], pts[-1]]
            tracks.setdefault(f"{i.net} {'/'.join(sorted(i.layers))} {r3(2 * i.radius)}", []).append([[r3(a), r3(b)] for a, b in pts])
        elif i.kind == "via":
            vias.append([r3(i.at[0]), r3(i.at[1]), r3(2 * i.radius), i.net])
        elif i.kind == "keepout" and i.layers & on:
            stops.append({"name": i.ref, "layers": sorted(i.layers & on), "bbox": [r3(v) for v in i.shape.bounds]})
    edge = board.outline(ast)
    out = {"area": [r3(v) for v in area], "parts": parts, "tracks": tracks, "vias": vias, "keepouts": stops, "board": [r3(v) for v in edge.bounds] if edge is not None else None,
           "format": "pads: [x, y, width, height as they lie, net]; tracks: 'net layer width': [points]; vias: [x, y, size, net]; at: [x, y, rot]"}
    return {k: v for k, v in out.items() if v not in (None, [], {})}
