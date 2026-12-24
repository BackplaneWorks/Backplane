"""Teardrops: a tapered copper zone where a track enters a pad or via, in KiCad's own form."""
from __future__ import annotations

import math
from typing import Any

from . import board, sexpr
from .sexpr import Sym

NAME = "$teardrop_padvia$"


def is_teardrop(node: Any) -> bool:
    attr = sexpr.first(node, "attr") if isinstance(node, list) and node and node[0] == "zone" else None
    return bool(attr and sexpr.first(attr, "teardrop"))


def _zone(net: str, layer: str, pts: list[tuple[float, float]], priority: int) -> list[Any]:
    def ring() -> list[Any]:
        return [Sym("pts"), *([Sym("xy"), round(x, 4), round(y, 4)] for x, y in pts)]
    return [
        Sym("zone"), [Sym("net"), net], [Sym("layer"), layer], [Sym("uuid"), sexpr.new_uuid()], [Sym("name"), NAME],
        [Sym("hatch"), Sym("full"), 0.1], [Sym("priority"), priority],
        [Sym("attr"), [Sym("teardrop"), [Sym("type"), Sym("padvia")]]],
        [Sym("connect_pads"), Sym("yes"), [Sym("clearance"), 0]], [Sym("min_thickness"), 0.0254],
        [Sym("filled_areas_thickness"), Sym("no")],
        [Sym("fill"), Sym("yes"), [Sym("thermal_gap"), 0.5], [Sym("thermal_bridge_width"), 0.5], [Sym("island_removal_mode"), 1], [Sym("island_area_min"), 10]],
        [Sym("polygon"), ring()], [Sym("filled_polygon"), [Sym("layer"), layer], ring()],
    ]


def apply(ast: list[Any], nets: list[str] | None = None, layers: list[str] | None = None, length_ratio: float = 0.5,
          max_length_mm: float = 1.0, width_ratio: float = 1.0, max_width_mm: float = 2.0, clearance_mm: float = 0.15,
          replace: bool = True) -> dict[str, int]:
    """Add teardrops in place. One that would come closer than `clearance_mm` to other copper is left out."""
    from shapely import LineString, Point, Polygon, STRtree
    from . import pcb

    removed = 0
    if replace:
        n = len(ast)
        ast[:] = [c for c in ast if not (is_teardrop(c) and (not nets or board.net_name(c, {}) in nets) and (not layers or sexpr.scalar(c, "layer") in layers))]
        removed = n - len(ast)
    ids, copper = board.net_ids(ast), board.copper_layers(ast)
    lands: list[tuple[str, set[str], Any]] = []
    shapes: list[Any] = []
    owners: list[tuple[str, set[str]]] = []

    def add(net: str, on: set[str], shape: Any, land: bool) -> None:
        shapes.append(shape)
        owners.append((net, on))
        if land:
            lands.append((net, on, shape))

    for fp in sexpr.find(ast, "footprint"):
        for pad in sexpr.find(fp, "pad"):
            if sexpr.first(pad, "size"):
                on = set(copper) if pad[2] in ("thru_hole", "np_thru_hole") else board.layers_of(pad, copper, [pcb._fp_pose(fp)[3]])
                add(board.net_name(pad, ids), on, board.pad_shape(fp, pad), pad[2] != "np_thru_hole")
    for via in sexpr.find(ast, "via"):
        span = [copper.index(str(x)) for x in (sexpr.first(via, "layers") or [])[1:] if x in copper]
        on = set(copper[min(span):max(span) + 1]) if span else set(copper)
        add(board.net_name(via, ids), on, Point(board.xy(via, "at")).buffer(float(sexpr.scalar(via, "size", 0.45)) / 2, quad_segs=16), True)
    tracks = [t for t in board.tracks(ast)]
    for t in tracks:
        add(board.net_name(t, ids), {str(sexpr.scalar(t, "layer"))}, LineString(board.track_path(t)[0]).buffer(float(sexpr.scalar(t, "width", 0.2)) / 2), False)
    tree, land_tree = STRtree(shapes), STRtree([s for _, _, s in lands])
    added = blocked = 0
    new: list[Any] = []
    for t in tracks:
        if t[0] != "segment":
            continue
        net, lay, w = board.net_name(t, ids), str(sexpr.scalar(t, "layer")), float(sexpr.scalar(t, "width", 0.2))
        if not net or (nets and net not in nets) or (layers and lay not in layers):
            continue
        a, b = board.xy(t, "start"), board.xy(t, "end")
        total = math.dist(a, b)
        for p, q in ((a, b), (b, a)):
            for i in land_tree.query(Point(p), predicate="intersects"):
                lnet, on, land = lands[i]
                if lnet != net or lay not in on or land.covers(Point(q)):
                    continue
                ux, uy = (q[0] - p[0]) / total, (q[1] - p[1]) / total
                edge = land.exterior.intersection(LineString([p, q])) if land.geom_type == "Polygon" else None
                if edge is None or edge.is_empty:
                    continue
                exit_d = max(math.dist(p, c) for g in getattr(edge, "geoms", [edge]) for c in g.coords)
                # The land's width across the track, measured where the track crosses its middle.
                span = land.intersection(LineString([(p[0] - uy * 50, p[1] + ux * 50), (p[0] + uy * 50, p[1] - ux * 50)])).length
                wide = min(span * width_ratio, max_width_mm)
                reach = min(span * length_ratio, max_length_mm, total - exit_d)
                if wide <= w * 1.1 or reach < 0.05:
                    continue
                tip, root = exit_d + reach, max(0.0, exit_d - min(span / 2, exit_d))
                def at(d: float, side: float) -> tuple[float, float]:
                    return (p[0] + ux * d - uy * side, p[1] + uy * d + ux * side)
                pts = [at(tip, w / 2), at(root, wide / 2), at(root, -wide / 2), at(tip, -w / 2)]
                shape = Polygon(pts)
                near = tree.query(shape.buffer(clearance_mm))
                if any(owners[j][0] != net and lay in owners[j][1] and shapes[j].distance(shape) < clearance_mm - 1e-6 for j in near):
                    blocked += 1
                    continue
                new.append(_zone(net, lay, pts, 30000 + added))
                added += 1
                break
    ast.extend(new)
    return {"added": added, "blocked": blocked, "removed": removed}
