"""Board-format boundary. Internally copper references use names, even on numeric-ID boards."""

from __future__ import annotations

import math
from typing import Any

from .sexpr import Sym, find, first, new_uuid, scalar


def net_ids(ast):
    return {str(n[1]): str(n[2]) for n in find(ast, "net") if len(n) >= 3}


def net_name(node, id_to_name):
    ref = first(node, "net")
    if ref and len(ref) >= 3:
        return str(ref[2])
    if ref and len(ref) > 1:
        raw = ref[1]
        # Quoted numeric names are legal and are distinct from unquoted codes.
        if type(raw) is str:
            return raw
        if str(raw) in id_to_name:
            return id_to_name[str(raw)]
        if str(raw) != "0":
            return str(scalar(node, "net_name", raw))
    return str(scalar(node, "net_name", ""))


def _items(ast):
    for node in ast[1:]:
        if isinstance(node, list) and node:
            if node[0] == "footprint":
                yield from find(node, "pad")
                yield from find(node, "zone")
            elif node[0] != "net":
                yield node


# KiCad 10.99 stores where a footprint stands as (transform (translate x y) (rotate a) (scale 1 1)).
TRANSFORM_FROM = 20261000


def _place_as_at(fp):
    """`(at x y a)` for every footprint, whichever KiCad wrote it. What else a transform holds stays in the node."""
    tr = first(fp, "transform")
    if tr is None:
        return
    move, turn, scale = first(tr, "translate"), first(tr, "rotate"), first(tr, "scale")
    if move is None:
        return
    if scale and any(abs(float(s)) != 1 for s in scale[1:]):
        raise ValueError("it has scaled footprints, which Neutron cannot place correctly")
    fp[:] = [c for c in fp if not (isinstance(c, list) and c and c[0] == "at")]
    fp.insert(next(i for i, c in enumerate(fp) if c is tr), [Sym("at"), *move[1:3], *(turn[1:2] if turn else [])])
    tr[:] = [c for c in tr if c is not move and c is not turn]


def _place_as_transform(fp):
    at, tr = first(fp, "at"), first(fp, "transform")
    if at is None:
        return fp
    rest = [c for c in tr[1:]] if tr else [[Sym("scale"), 1, 1]]
    node = [Sym("transform"), [Sym("translate"), *at[1:3]], [Sym("rotate"), at[3] if len(at) > 3 else 0], *rest]
    return [node if c is at else c for c in fp if c is not tr]


def named_board(ast):
    for fp in find(ast, "footprint"):
        _place_as_at(fp)
    ids = net_ids(ast)
    for item in _items(ast):
        ref = first(item, "net")
        if ref:
            ref[1:] = [net_name(item, ids)]
    return ast


def wire_board(ast: list[Any]) -> list[Any]:
    """Encode a shallow board copy. Allocate new KiCad 9 IDs before their first use."""
    version = int(scalar(ast, "version", 20250000))
    legacy = version < 20250000
    transform = version >= TRANSFORM_FROM or any(first(fp, "transform") for fp in find(ast, "footprint"))
    ids = net_ids(ast)
    name_to_id = {name: int(i) for i, name in ids.items()}
    name_to_id.setdefault("", 0)
    next_id = max(name_to_id.values()) + 1
    declarations = []
    result = [ast[0]]
    for node in ast[1:]:
        if isinstance(node, list) and node:
            if node[0] == "net" and not legacy and len(node) >= 3:
                continue
            node = list(node)
            if node[0] == "footprint":
                node = _place_as_transform(node) if transform else node
                node = [list(c) if isinstance(c, list) and c and c[0] in ("pad", "zone") else c for c in node]
        result.append(node)
    for item in _items(result):
        if item[0] == "zone" and scalar(item, "layer") in ("*.Cu", "F&B.Cu"):
            layer = first(item, "layer")
            item[item.index(layer)] = [Sym("layers"), str(layer[1])]
        ref = first(item, "net")
        if not ref:
            continue
        name = net_name(item, ids)
        if legacy and name not in name_to_id:
            name_to_id[name] = next_id
            declarations.append([Sym("net"), next_id, name])
            next_id += 1
        fields = [Sym("net"), name_to_id[name]] if legacy else [Sym("net"), name]
        if legacy and item[0] == "pad":
            fields.append(name)
        item[item.index(ref)] = fields
        if item[0] == "zone":
            item[:] = [c for c in item if not (isinstance(c, list) and c and c[0] == "net_name")]
            if legacy:
                item.insert(item.index(fields) + 1, [Sym("net_name"), name])
    if declarations:
        pos = next(
            (
                i
                for i, n in enumerate(result)
                if isinstance(n, list) and n and n[0] in ("footprint", "segment", "arc", "via", "zone")
            ),
            len(result),
        )
        result[pos:pos] = declarations
    return result


def copper_layers(ast):
    layers = first(ast, "layers") or []
    return [
        str(l[1]) for l in layers[1:] if isinstance(l, list) and len(l) > 1 and str(l[1]).endswith(".Cu")
    ] or ["F.Cu", "B.Cu"]


def layers_of(node, copper, default=None):
    ls = first(node, "layers") or first(node, "layer")
    names = set(ls[1:]) if ls else set(default or ())
    if "*.Cu" in names:
        names.update(copper)
    if "F&B.Cu" in names:
        names.update(("F.Cu", "B.Cu"))
    return {str(l) for l in names if str(l).endswith(".Cu") and l not in ("*.Cu", "F&B.Cu")}


def resolve(names, name):
    if name in names:
        return name
    other = name[1:] if name.startswith("/") else "/" + name
    return other if other in names else name


def all_names(ast):
    ids = net_ids(ast)
    return set(ids.values()) | {net_name(n, ids) for n in _items(ast) if first(n, "net")}


def routed_names(ast):
    ids = net_ids(ast)
    return {net_name(s, ids) for s in tracks(ast)}


def pairs(names):
    for name in sorted(names):
        for pos, neg in (("_DP", "_DM"), ("_P", "_N"), ("+", "-"), ("DP", "DM"), ("P", "N")):
            mate = name[: -len(pos)] + neg
            if name.endswith(pos) and mate in names:
                yield name, mate
                break


def polygon(node):
    from shapely import Polygon

    points = [(float(p[1]), float(p[2])) for p in find(first(node, "pts") or [], "xy")]
    # KiCad represents holes by traversing a zero-width bridge twice.
    return Polygon(points).buffer(0) if len(points) >= 3 else Polygon()


def filled_copper(ast):
    """Yield actual fill geometry, never assume the outline is full copper."""
    ids, layers = net_ids(ast), copper_layers(ast)
    for zone in find(ast, "zone"):
        if first(zone, "keepout"):
            continue
        name = net_name(zone, ids)
        clearance = float(scalar(first(zone, "connect_pads") or [], "clearance", 0))
        for fill in find(zone, "filled_polygon"):
            shape = polygon(fill)
            if not shape.is_empty:
                for layer in layers_of(fill, layers, layers_of(zone, layers)):
                    yield name, layer, shape, clearance


def xy(node, tag):
    return tuple(map(float, first(node, tag)[1:3]))


# Bound chord error to 1 um. Obstacle callers add this to the half-width.
ARC_ERROR = 0.001


def track_path(node):
    """Return polyline coordinates and analytic centreline length for a track or graphic."""
    a, b = xy(node, "start"), xy(node, "end")
    if not first(node, "mid"):
        return [a, b], math.dist(a, b)
    m = xy(node, "mid")
    u, v = m[0] - a[0], m[1] - a[1]
    s, t = b[0] - a[0], b[1] - a[1]
    det = 2 * (u * t - v * s)
    if abs(det) < 1e-14:
        return [a, m, b], math.dist(a, m) + math.dist(m, b)
    x = a[0] + ((u * u + v * v) * t - (s * s + t * t) * v) / det
    y = a[1] + ((s * s + t * t) * u - (u * u + v * v) * s) / det
    r = math.hypot(a[0] - x, a[1] - y)
    start, end = (math.atan2(py - y, px - x) for px, py in (a, b))
    sweep = (end - start) % math.copysign(math.tau, det)
    step = min(math.pi / 16, math.sqrt(8 * ARC_ERROR / r))
    n = max(2, math.ceil(abs(sweep) / step))
    angles = (start + i * sweep / n for i in range(1, n))
    pts = [(x + r * math.cos(theta), y + r * math.sin(theta)) for theta in angles]
    return [a, *pts, b], abs(sweep) * r


def tracks(ast):
    for tag in ("segment", "arc"):
        for node in find(ast, tag):
            if first(node, "start") and first(node, "end"):
                yield node


def outline(ast):
    """Polygonize closed Edge.Cuts rings with even/odd nesting for routed slots."""
    from shapely import LineString, MultiLineString, Point, box, build_area, prepare

    lines = []
    for node in ast[1:]:
        if not isinstance(node, list) or not node or scalar(node, "layer") != "Edge.Cuts":
            continue
        if node[0] in ("gr_line", "gr_arc"):
            lines.append(LineString(track_path(node)[0]))
        elif node[0] == "gr_rect":
            lines.append(box(*xy(node, "start"), *xy(node, "end")).exterior)
        elif node[0] == "gr_circle":
            c = xy(node, "center")
            lines.append(Point(c).buffer(math.dist(c, xy(node, "end")), quad_segs=128).exterior)
        elif node[0] == "gr_poly":
            lines.append(polygon(node).exterior)
    if lines:
        area = build_area(MultiLineString(lines))
        if not area.is_empty:
            prepare(area)
            return area
    return None


def pad_shape(fp, pad):
    """Placed copper, custom primitives and drilled area in board coordinates."""
    from shapely import LineString, Point, Polygon, box, union_all
    from shapely.affinity import rotate, translate
    from .pcb import _fp_pose, _pad_world_pos

    at = first(pad, "at") or []
    angle = float(at[3]) if len(at) > 3 else _fp_pose(fp)[2]
    w, h = xy(pad, "size")
    drill = first(pad, "drill") or []
    offset = first(pad, "offset") or first(drill, "offset") or [None, 0, 0]
    kind = scalar(first(pad, "options") or [], "anchor", pad[3])

    def oblong(w, h):
        dx, dy = max(0, w - h) / 2, max(0, h - w) / 2
        return LineString([(-dx, -dy), (dx, dy)]).buffer(min(w, h) / 2, quad_segs=64)

    anchor = oblong(w, h) if kind in ("circle", "oval") else box(-w / 2, -h / 2, w / 2, h / 2)
    if kind == "roundrect" and not first(pad, "chamfer"):
        r = min(w, h) * min(0.5, max(0.0, float(scalar(pad, "roundrect_rratio", 0.25))))
        if 0 < r < min(w, h) / 2 - 1e-6:
            anchor = box(r - w / 2, r - h / 2, w / 2 - r, h / 2 - r).buffer(r)
        elif r:
            anchor = oblong(w, h)
    if kind == "trapezoid" and first(pad, "rect_delta"):
        dx, dy = (v / 2 for v in xy(pad, "rect_delta"))
        w, h = w / 2, h / 2
        anchor = Polygon([(-w - dy, h + dx), (w + dy, h - dx), (w - dy, -h + dx), (-w + dy, -h - dx)])
    parts = [anchor]
    for gr in (first(pad, "primitives") or [])[1:]:
        radius = float(scalar(gr, "width", 0)) / 2
        if gr[0] == "gr_poly":
            part = polygon(gr)
        elif gr[0] == "gr_rect":
            part = box(*xy(gr, "start"), *xy(gr, "end"))
        elif gr[0] == "gr_circle":
            c = xy(gr, "center")
            part = Point(c).buffer(math.dist(c, xy(gr, "end")), quad_segs=64)
        elif gr[0] in ("gr_line", "gr_arc"):
            part = LineString(track_path(gr)[0])
            if gr[0] == "gr_arc":
                radius += ARC_ERROR
        elif gr[0] == "gr_curve":
            part = LineString([p[1:3] for p in find(first(gr, "pts"), "xy")]).convex_hull
        else:
            raise ValueError(f"Unsupported custom pad primitive {gr[0]}")
        parts.append(part.buffer(radius) if radius else part)
    shape = translate(union_all(parts), float(offset[1]), float(offset[2]))
    # KiCad's (drill ... (offset ...)) displaces the copper relative to the hole.
    if len(drill) > 1:
        hole = (
            oblong(*map(float, drill[2:4]))
            if drill[1] == "oval"
            else oblong(float(drill[1]), float(drill[1]))
        )
        shape = shape.union(hole)
    return translate(rotate(shape, -angle, origin=(0, 0)), *_pad_world_pos(fp, pad))


def hidden_property(name: str, value: str, seed: str) -> list[Any]:
    """A footprint field that is kept but not drawn."""
    return [
        Sym("property"), name, value, [Sym("at"), 0, 0, 0], [Sym("layer"), "F.Fab"], [Sym("hide"), Sym("yes")],
        [Sym("uuid"), new_uuid(f"property:{seed}")],
        [Sym("effects"), [Sym("font"), [Sym("size"), 1.0, 1.0], [Sym("thickness"), 0.15]]],
    ]
