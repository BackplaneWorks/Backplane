"""Build missing component models in footprint-local mm before KiCad's GLB is batched."""

from __future__ import annotations

import math
import re
from collections import Counter, defaultdict
from functools import lru_cache
from pathlib import Path
from typing import Any, NamedTuple

import numpy as np

from .. import board, sexpr
from . import glb, materials

# Match words, not arbitrary substrings (e.g. "art" in "Part", "tp" in "Output").
_SKIP_FP_KEYWORDS = (
    "mountinghole",
    "hole",
    "fiducial",
    "testpoint",
    "tp",
    "logo",
    "art",
    "graphic",
    "shoggoth",
    "badge",
    "mascot",
    "solderjumper",
    "nettie",
    "net_tie",
    "wirepad",
    "card_edge",
    "usb_edge",
    "pogo",
    "pad_",
    "mechanical",
    "panel",
    "tooling",
    "frame",
    "sheet",
    "symbol",
    "keepout",
    "meander",
    "sparkgap",
    "antenna",
    "pcb_antenna",
    "battery_contact",
    "pcb_fuse",
    "tag_connect",
    "solder_jumper",
    "wire_pad",
    "test_point",
)


def skip_pattern(keywords):
    return re.compile(
        r"(?:^|[^a-z])(?:" + "|".join(keywords) + r")(?![a-z])"
        r"|mountinghole|testpoint|fiducial|shoggoth|wirepad|solderjumper|(?:^|:)pad_|artwork|graphics"
    )


_BARE = skip_pattern(_SKIP_FP_KEYWORDS)
_COPPER = {"F.Cu", "B.Cu", "*.Cu", "F&B.Cu"}


class Pad(NamedTuple):
    number: str
    x: float
    z: float
    w: float
    d: float
    angle: float  # relative to footprint, in degrees
    layers: tuple[str, ...]
    drill: float | None  # None for surface mount

    def span(self):
        a = math.radians(self.angle)
        c, s = abs(math.cos(a)), abs(math.sin(a))
        return self.w * c + self.d * s, self.w * s + self.d * c


class Part(NamedTuple):
    fp: list
    ref: str
    x: float
    z: float
    angle: float
    top: bool
    pads: tuple[Pad, ...]


def reference(fp):
    return sexpr.get_property(fp, "Reference") or next(
        (str(t[2]) for t in sexpr.find(fp, "fp_text") if len(t) > 2 and t[1] == "reference"), ""
    )


def footprint_at(fp):
    """KiCad 11 moved footprint pose into a transform, while pads still use at."""
    at = sexpr.first(fp, "at")
    if at:
        return at
    transform = sexpr.first(fp, "transform") or []
    xy = sexpr.first(transform, "translate")
    if xy and len(xy) >= 3:
        return ["at", *xy[1:3], sexpr.scalar(transform, "rotate", 0)]
    return None


def _pads(fp, angle, layer):
    for p in sexpr.find(fp, "pad"):
        if len(p) < 4 or p[2] not in ("smd", "thru_hole"):
            continue
        layers = tuple((sexpr.first(p, "layers") or ["layers", layer])[1:])
        at, size = sexpr.first(p, "at"), sexpr.first(p, "size")
        if not _COPPER.intersection(layers) or not at or not size or min(len(at), len(size)) < 3:
            continue
        w, d = map(float, size[1:3])
        if min(w, d) <= 0:
            continue
        # KiCad stores absolute pad angles and already mirrors back-side coordinates.
        rot = (float(at[3]) if len(at) > 3 else 0) - angle
        x, z = map(float, at[1:3])
        if p[3] == "custom":
            # "size" is only the anchor on chamfered custom QFN lands.
            points = [(-w / 2, -d / 2), (w / 2, d / 2)]
            for poly in sexpr.find(sexpr.first(p, "primitives") or [], "gr_poly"):
                r = float(sexpr.scalar(poly, "width", 0)) / 2
                for pt in sexpr.find(sexpr.first(poly, "pts") or [], "xy"):
                    u, v = map(float, pt[1:3])
                    points.extend(((u - r, v - r), (u + r, v + r)))
            dx, dz, w, d = _bounds(points)
            a = math.radians(rot)
            x += dx * math.cos(a) + dz * math.sin(a)
            z += dz * math.cos(a) - dx * math.sin(a)
        drill = None
        if p[2] == "thru_hole":
            dr = sexpr.first(p, "drill") or ["drill", 0]
            drill = min(map(float, dr[2:4])) if dr[1] == "oval" else float(dr[1])
        yield Pad(str(p[1]), x, z, w, d, rot % 180, layers, drill)


def populated_parts(pcb_ast, include_dnp=False, *, skip=_BARE):
    """Shared eligibility for bodies and solder. BOM/position exclusions alone are ambiguous."""
    for fp in sexpr.find(pcb_ast, "footprint"):
        attrs = (sexpr.first(fp, "attr") or [])[1:]
        if "board_only" in attrs or (
            not include_dnp and ("dnp" in attrs or sexpr.scalar(fp, "dnp") == "yes")
        ):
            continue
        ref = reference(fp)
        name = re.sub(r"[- ]", "_", str(fp[1]).lower())
        if (
            skip.search(name.replace("through_hole", "tht"))
            or _BARE.search(ref.lower())
            or re.match(r"^(?:MH|H|TP|FID|LOGO|PAD|MP)\d", ref, re.IGNORECASE)
        ):
            continue
        at = footprint_at(fp)
        if not at or len(at) < 3:
            continue
        angle = float(at[3]) if len(at) > 3 else 0.0
        layer = sexpr.scalar(fp, "layer", "F.Cu")
        pads = tuple(_pads(fp, angle, layer))
        if not pads or (
            len(pads) == 1 and ref.upper().startswith(("TP", "H", "FID", "G", "LOGO", "PAD", "MP", "J"))
        ):
            continue
        if len(pads) == 1 and pads[0].drill is None and min(pads[0].w, pads[0].d) > 5:
            continue
        yield Part(fp, ref, float(at[1]), float(at[2]), angle, layer == "F.Cu", pads)


def _mesh_refs(doc, blob, refs):
    """Use the upgrader's triangle filter, including for nested KiCad assemblies."""
    found = set()

    def visit(i):
        node = doc["nodes"][i]
        mesh = doc["meshes"][node["mesh"]] if "mesh" in node else {}
        present = next(glb._triangle_primitives(doc, blob, mesh), None) is not None
        for child in node.get("children", []):
            present |= visit(child)
        if present and node.get("name") in refs:
            found.add(node["name"])
        return present

    for root in doc["scenes"][doc.get("scene", 0)].get("nodes", []):
        visit(root)
    return found


class Bounds(NamedTuple):
    x: float
    z: float
    w: float
    d: float


def _bounds(points):
    xs, zs = zip(*points)
    return Bounds((max(xs) + min(xs)) / 2, (max(zs) + min(zs)) / 2, max(xs) - min(xs), max(zs) - min(zs))


def _outline(fp, top):
    side = "F." if top else "B."
    points = {side + "Fab": [], side + "CrtYd": []}
    for g in fp[2:]:
        if not isinstance(g, list) or not g or not str(g[0]).startswith("fp_"):
            continue
        pts = points.get(sexpr.scalar(g, "layer"))
        if pts is None:
            continue
        if g[0] in ("fp_rect", "fp_line"):
            pts.extend((board.xy(g, "start"), board.xy(g, "end")))
        elif g[0] == "fp_arc":
            pts.extend(board.track_path(g)[0])
        elif g[0] == "fp_circle":
            x, z = board.xy(g, "center")
            r = math.dist((x, z), board.xy(g, "end"))
            pts.extend(((x - r, z - r), (x + r, z + r)))
        elif g[0] == "fp_poly":
            pts.extend((float(p[1]), float(p[2])) for p in sexpr.find(sexpr.first(g, "pts") or [], "xy"))
    return tuple(_bounds(p) if p else None for p in points.values())


def _family(ref, name, pads):
    prefix = re.match("[A-Z]*", ref.upper())[0]
    if re.search(r"bga|wlcsp|csp[-_]", name):
        return "bga"
    if re.search(r"qfn|dfn|[a-z]?son[-_0-9]|lga|mlp\d|powerpak", name):
        return "qfn"
    if re.search(r"sot|sc[-_]?70|soic|soij|sop|qfp|ssop", name):
        return "gullwing"
    if "crystal" in name or "osc" in name or prefix in ("X", "Y"):
        return "crystal"
    if "led" in name or prefix == "LED":
        return "led"
    if re.search(r"usb|hdmi|rj[-_]?45|(?:micro)?sd[-_ ]|sfp.*cage", name):
        return "shield"
    if prefix in ("SW", "S") or re.search(r"switch|button|^sw[-_]|key-th", name):
        return "switch"
    if prefix == "CP" or re.search(r"cp[_-](?!eia)|electroly|radial_d", name):
        return "can"
    if prefix in ("J", "P", "CN", "USB") or re.search(
        r"conn|header|socket|hdr-|compute-module|jst|usb|hdmi", name
    ):
        if re.search(r"pinheader|pin_header|hdr-|^header", name) and "socket" not in name:
            return "header"
        return "connector"
    if len(pads) == 2 and all(p.drill is None for p in pads):
        if prefix in ("L", "FB") or re.search(r"inductor|ferrite|^l[_0-9]", name):
            return "coil"
        if prefix == "D" or re.search(r"sod|^sm[abc]|diode", name):
            return "diode"
        if prefix in ("R", "F", "RS") or re.search(r"resistor|fuse|^[rf][_0-9]", name):
            return "resistor"
        if prefix == "C" or re.search(r"mlcc|capacitor|^c[_0-9]", name):
            return "mlcc"
    return "generic"


_CHIP = {
    "01005": (0.4, 0.2),
    "0201": (0.6, 0.3),
    "0402": (1, 0.5),
    "0603": (1.6, 0.8),
    "0805": (2, 1.25),
    "1206": (3.2, 1.6),
    "1210": (3.2, 2.5),
    "1812": (4.5, 3.2),
    "2010": (5, 2.5),
    "2512": (6.3, 3.2),
}


def _body(name, family, pads, fab, court):
    corners = []
    for p in pads:
        w, d = p.span()
        corners.extend(((p.x - w / 2, p.z - d / 2), (p.x + w / 2, p.z + d / 2)))
    x, z, w, d = _bounds(corners)
    # Assembly outlines sometimes depict a whole daughterboard or just a pin-1 mark.
    # Cylindrical cans (SMD/radial electrolytics) have two narrow pads whose transverse
    # width is much smaller than the can diameter; compare against their pad span instead.
    if family == "can":
        span = max(w, d)
        if fab and 0.35 * span < fab.w < 3 * span and 0.35 * span < fab.d < 3 * span:
            return fab
        if court and 0.35 * span < court.w < 3 * span and 0.35 * span < court.d < 3 * span:
            return Bounds(court.x, court.z, court.w * 0.94, court.d * 0.94)
        dia_m = re.search(r"(?:^|[_-])(?:d)?(\d+(?:\.\d+)?)(?:mm)?x\d+(?:\.\d+)?|(?:^|[_-])d(\d+(?:\.\d+)?)mm", name)
        if dia_m:
            dia = float(dia_m[1] or dia_m[2])
            if 0.35 * span < dia < 3 * span:
                return Bounds(x, z, dia, dia)
        return Bounds(x, z, span * 0.92, span * 0.92)
    if fab and 0.35 * w < fab.w < 3 * w and 0.35 * d < fab.d < 3 * d:
        return fab
    if family in ("mlcc", "resistor", "led", "coil", "diode") and len(pads) == 2 and "sod" not in name:
        code = re.search(r"(?<!\d)(\d{4,5})(?!\d)", name)
        if code and code[1] in _CHIP:
            a, b = _CHIP[code[1]]
            return (
                Bounds(x, z, a, b)
                if abs(pads[1].x - pads[0].x) > abs(pads[1].z - pads[0].z)
                else Bounds(x, z, b, a)
            )
    dims = re.search(r"(\d+(?:\.\d+)?)x(\d+(?:\.\d+)?)(?:x[\d.]+)?mm|l(\d+(?:\.\d+)?)-w(\d+(?:\.\d+)?)", name)
    if dims and family not in ("header", "connector", "shield", "can"):
        a, b = map(float, dims.groups()[:2] if dims[1] else dims.groups()[2:])
        if (a > b) != (w > d) and family != "gullwing":
            a, b = b, a
        if a > 0 and b > 0:
            return Bounds(x, z, a, b)
    if (
        court
        and 0.5 * w < court.w < 3 * w
        and 0.5 * d < court.d < 3 * d
        and family in ("connector", "shield", "header", "switch", "generic")
    ):
        return Bounds(court.x, court.z, court.w * 0.94, court.d * 0.94)
    if family == "shield":
        return Bounds(x, z, w * 1.07, d * 1.07)
    if family == "header":
        return Bounds(x, z, w + 0.8, d + 0.8)
    if family == "gullwing":
        if name.startswith("sot-23"):
            return Bounds(x, z, 1.6, 2.9)
        rows = any(p.span()[0] > p.span()[1] for p in pads)
        cols = any(p.span()[1] > p.span()[0] for p in pads)
        return Bounds(x, z, w * 0.57 if rows else w * 1.05, d * 0.57 if cols else d * 1.05)
    return Bounds(x, z, w * 0.84, d * 0.84)


@lru_cache(maxsize=32)
def _faces(levels, count):
    """Indices for a stack of convex XZ sections ordered from bottom to top."""
    grid = np.arange(levels * count).reshape(levels, count)
    nxt = np.roll(grid, -1, axis=1)
    sides = np.stack((grid[:-1], grid[1:], nxt[1:], nxt[:-1]), axis=-1)
    quads = (np.arange((levels - 1) * count)[:, None] * 4 + [0, 1, 2, 0, 2, 3]).ravel()
    fan = np.array([(0, i, i + 1) for i in range(1, count - 1)])
    start = sides.size
    return sides, np.concatenate((quads, start + fan.ravel(), start + count + fan[:, ::-1].ravel()))


def _loft(rings, smooth=False):
    """Hard creases between bevels, with optional continuous circumferential normals."""
    levels, count, _ = rings.shape
    sides, idx = _faces(levels, count)
    quads = rings.reshape(-1, 3)[sides]
    normals = np.cross(quads[:, :, 1] - quads[:, :, 0], quads[:, :, 3] - quads[:, :, 0])
    if smooth:
        normals += np.roll(normals, 1, axis=1)
        end = np.roll(normals, -1, axis=1)
        normals = np.stack((normals, normals, end, end), axis=2)
    else:
        normals = np.repeat(normals, 4, axis=1)
    pos = np.concatenate((quads.reshape(-1, 3), rings[0], rings[-1]))
    n = np.concatenate((normals.reshape(-1, 3), np.repeat([[0, -1, 0], [0, 1, 0]], count, axis=0)))
    n /= np.linalg.norm(n, axis=1, keepdims=True)
    return pos, n, idx


@lru_cache(maxsize=1)
def _box_template():
    """Three vertices per corner, one on each adjoining planar face."""
    # Corner bits select the positive X, Y and Z sides. The normals are
    # constant on the six flats and interpolate only across the chamfers.
    signs = np.where(np.arange(8)[:, None] & [1, 2, 4], 1, -1).repeat(3, axis=0)
    normals = signs * np.tile(np.eye(3), (8, 1))
    vertex = np.arange(24).reshape(8, 3)
    triangles = list(vertex)  # eight triangular corner patches

    def quad(a, b, c, d):
        triangles.extend(((a, b, c), (a, c, d)))

    for axis in range(3):
        u, v = (axis + 1) % 3, (axis + 2) % 3
        for side in (0, 1 << axis):
            corners = [side, side | (1 << u), side | (1 << u) | (1 << v), side | (1 << v)]
            quad(*vertex[corners, axis])
        for i in range(8):
            if not i & (1 << axis):  # four edges parallel to this axis
                j = i | (1 << axis)
                quad(vertex[i, u], vertex[i, v], vertex[j, v], vertex[j, u])

    # Orient once on a unit template. Positive scaling preserves the winding.
    indices = np.array(triangles)
    a, b, c = (signs + normals)[indices].transpose(1, 0, 2)
    inward = (np.cross(b - a, c - a) * a).sum(axis=1) < 0
    indices[inward] = indices[inward, ::-1]
    return signs, normals, indices.ravel()


@lru_cache(maxsize=256)
def _box(w, d, h, bevel):
    signs, normals, indices = _box_template()
    r = min(bevel, min(w, d, h) * 0.32)
    half = np.array([w, h, d]) * 0.5
    pos = signs * (half - r) + normals * r
    pos[:, 1] += half[1]
    return pos, normals, indices


@lru_cache(maxsize=64)
def _round(r, h, profile):
    half = profile == "half"
    theta = np.linspace(-math.pi / 2, math.pi / 2 if half else 1.5 * math.pi, 32, endpoint=half)
    if profile == "ball":
        theta = np.arange(10) * math.tau / 10
        steps = [(0.27, 0), (0.83, 0.15), (1, 0.5), (0.83, 0.85), (0.27, 1)]
    elif profile == "dome":
        steps = [(1, 0), (0.98, 0.25), (0.84, 0.58), (0.59, 0.85), (0.30, 0.97), (0.12, 1)]
    else:
        t = min(r * 0.07, h * 0.21)
        steps = [(1 - t / r, 0), (1, t / h), (1, 1 - t / h), (1 - t / r, 1)]
    rings = [
        np.column_stack((a * r * np.cos(theta), np.full_like(theta, b * h), a * r * np.sin(theta)))
        for a, b in steps
    ]
    return _loft(np.array(rings), smooth=not half)


class _Model:
    """Accumulate local solids by finish. Y measures height above the mounting face."""

    def __init__(self):
        self.groups = defaultdict(list)

    def add(self, key, shape, x, z, y, angle=0):
        p, n, idx = shape
        if angle:
            c, s = math.cos(angle), math.sin(angle)
            rot = np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])
            p, n = p @ rot, n @ rot
        self.groups[key].append((p + [x, y, z], n, idx))

    def box(self, key, x, z, w, d, lo, hi, bevel=0.055, angle=0):
        self.add(key, _box(w, d, hi - lo, bevel), x, z, lo, angle)

    def round(self, key, x, z, r, lo, hi, profile="cylinder", angle=0):
        self.add(key, _round(r, hi - lo, profile), x, z, lo, angle)

    def primitives(self, bb, mat_ids):
        for key, chunks in self.groups.items():
            pos, norm, indices = zip(*chunks)
            offsets = np.cumsum([0] + [len(p) for p in pos[:-1]])
            idx = np.concatenate([i + o for i, o in zip(indices, offsets)]).astype(np.uint32)
            yield {
                "mode": 4,
                "material": mat_ids[key],
                "attributes": {
                    "POSITION": bb.add(
                        (np.concatenate(pos) * 0.001).astype(np.float32), 5126, "VEC3", 34962, True
                    ),
                    "NORMAL": bb.add(np.concatenate(norm).astype(np.float32), 5126, "VEC3", 34962),
                },
                "indices": bb.add(idx, 5125, "SCALAR", 34963),
            }


def _chip(m, kind, body, pads):
    x, z, w, d = body
    vertical = abs(pads[0].x - pads[1].x) < abs(pads[0].z - pads[1].z)
    length, width = (d, w) if vertical else (w, d)

    def block(key, offset, a, b, lo, hi):
        if vertical:
            m.box(key, x, z + offset, b, a, lo, hi)
        else:
            m.box(key, x + offset, z, a, b, lo, hi)

    height = min(width * 0.9, 1.65) if kind == "mlcc" else min(0.65, width * 0.45)
    if kind == "coil":
        height = min(5, width * 0.72)
    cap = min(length * 0.23, width * 0.42)
    if kind == "coil" and width > 2:
        height = min(height, length * 0.8)
        m.box("ferrite", x, z, w, d, 0.07, height + 0.07, 0.08)
        for p in pads:
            m.box("matte_tin", p.x, p.z, p.w * 0.86, p.d * 0.92, 0.018, 0.24, angle=-math.radians(p.angle))
        return
    center = length - 1.6 * cap
    block(
        {"resistor": "alumina", "mlcc": "mlcc_tan", "coil": "ferrite"}[kind],
        0,
        center,
        width * 0.97,
        0.04,
        height + 0.005,
    )
    if kind == "resistor":
        block("black_resin", 0, length - 1.92 * cap, width * 0.955, height - 0.018, height + 0.044)
    for sign in (-1, 1):
        block("matte_tin", sign * (length - cap) / 2, cap, width, 0.018, height + 0.035)


def _wing(m, p, body, height):
    """Form a tin ribbon from the package shoulder down to a flat toe on the land."""
    x, z, w, d = body
    a, b = p.span()
    along_x = a > b if abs(a - b) > 0.05 else abs(p.x - x) / w > abs(p.z - z) / d
    if along_x:
        sign = 1 if p.x > x else -1
        ox, oz = x + sign * w / 2, p.z
        angle = 0 if sign > 0 else math.pi
        reach, width = abs(p.x - x) - w / 2 + a * 0.34, b * 0.66
    else:
        sign = 1 if p.z > z else -1
        ox, oz = p.x, z + sign * d / 2
        angle = sign * math.pi / 2
        reach, width = abs(p.z - z) - d / 2 + b * 0.34, a * 0.66
    if reach <= 0.05:
        return False  # hidden thermal land
    t = min(0.13, width * 0.48, height * 0.24)
    shoulder = 0.15 + height * 0.43
    path = [
        (-0.08, shoulder),
        (0.18 * reach, shoulder),
        (0.26 * reach, shoulder - t * 0.35),
        (0.47 * reach, 0.02 + 0.9 * t),
        (0.55 * reach, 0.02 + t / 2),
        (reach, 0.02 + t / 2),
    ]
    rings = np.array(
        [
            [(-y + t * u / 2, r, width * v / 2) for u, v in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
            for r, y in path
        ]
    )
    pos, norm, idx = _loft(rings)
    # Rotate loft axis Y onto X, then orient toward the footprint edge.
    m.add(
        "bright_tin", (pos[:, [1, 0, 2]] * [1, -1, 1], norm[:, [1, 0, 2]] * [1, -1, 1], idx), ox, oz, 0, angle
    )
    return True


def _contacts(m, kind, body, pads, height, thickness):
    for p in pads:
        if p.drill is not None:
            if not p.drill or (kind in ("qfn", "bga", "gullwing") and p.drill <= 0.4):
                continue
            size = p.drill * 0.64
            tip = height + min(6, size * 9) if kind == "header" else 0.29
            m.box(
                "hard_gold" if kind == "header" else "bright_tin",
                p.x,
                p.z,
                size,
                size,
                -thickness - 0.85,
                tip,
            )
        elif kind == "bga":
            m.round("solder", p.x, p.z, min(p.w, p.d) * 0.48, 0.008, 0.26, "ball")
        elif kind in ("gullwing", "diode") and _wing(m, p, body, height):
            continue
        else:
            m.box("bright_tin", p.x, p.z, p.w * 0.78, p.d * 0.78, 0.017, 0.19, 0.026, -math.radians(p.angle))
            if kind == "header":
                size = min(0.64, p.w * 0.65, p.d * 0.65)
                m.box("hard_gold", p.x, p.z, size, size, 0.1, height + size * 8)


def _connector(m, kind, body, pads, h):
    x, z, w, d = body
    if kind == "header":
        m.box("pbt_black", x, z, w, d, 0.13, h, 0.08)
        return
    vertical = d > w
    a, b = (d, w) if vertical else (w, d)

    def block(key, u, v, length, width, lo, hi):
        if vertical:
            m.box(key, x + v, z + u, width, length, lo, hi)
        else:
            m.box(key, x + u, z + v, length, width, lo, hi)

    # The mating contacts sit inside the rim, even when solder tails extend
    # beyond the housing. Project each distinct column onto the inner span.
    rail = min(b * 0.17, 0.65)
    edge = "steel" if kind == "shield" else "pbt_black"
    if kind == "shield":
        # Draw a side-entry metal shell around a recessed insulating tongue.
        block(edge, 0, 0, a, b, 0.11, h * 0.2)
        block(edge, 0, 0, a, b, h * 0.91, h)
        block("pbt_black", 0, -b * 0.35, a - rail, b * 0.3, h * 0.16, h * 0.94)
        block("pbt_black", 0, 0, a - 2.4 * rail, b * 0.82, h * 0.42, h * 0.56)
    else:
        block(edge, 0, 0, a, b, 0.11, h * 0.45)
        for sign in (-1, 1):
            block(edge, 0, sign * (b - rail) / 2, a - rail * 1.9, rail, h * 0.4, h)
    for sign in (-1, 1):
        block(
            edge,
            sign * (a - rail) / 2,
            0,
            rail,
            b,
            0.12 if kind == "shield" else h * 0.4,
            h * 0.95 if kind == "shield" else h,
        )
    rows = sorted({round((p.z - z if vertical else p.x - x), 4) for p in pads})
    scale = min(1, (a / 2 - rail * 1.5) / max(0.001, max(map(abs, rows))))
    for i, u in enumerate(rows):
        pitch = min([abs(u - v) for v in rows[max(0, i - 1) : i + 2] if u != v] or [b])
        block("hard_gold", u * scale, 0, min(rail * 0.75, pitch * scale * 0.55), b * 0.7, h * 0.44, h * 0.59)


def _model(kind, body, pads, thickness):
    m = _Model()
    x, z, w, d = body
    small = min(w, d)
    pin = next((p for p in pads if p.number in ("1", "A1", "K")), pads[0])
    if kind in ("mlcc", "resistor", "coil"):
        _chip(m, kind, body, pads)
        return m
    height = min(1.75, max(0.55, small * 0.55)) if kind == "gullwing" else min(1, max(0.4, small * 0.32))
    if kind in ("header", "connector", "shield"):
        height = 2.5 if kind == "header" else min(9, max(1.15, small * 0.6))
        _connector(m, kind, body, pads, height)
    elif kind == "switch":
        m.box("pbt_black", x, z, w, d, 0.12, 0.92)
        m.box("steel", x, z, w * 0.97, d * 0.97, 0.88, 1.08)
        m.round("pbt_black", x, z, small * 0.29, 1.03, 1.78)
    elif kind == "can":
        m.box("pbt_black", x, z, w, d, 0.1, 0.52)
        h = max(2, small * 1.22)
        m.round("aluminium", x, z, small * 0.47, 0.46, h)
        m.round("ink", x, z, small * 0.426, h - 0.005, h + 0.009, "half", math.atan2(z - pin.z, x - pin.x))
    elif kind == "crystal":
        m.box("alumina", x, z, w, d, 0.09, 0.53)
        m.box("steel", x, z, w * 0.96, d * 0.96, 0.48, 0.73, 0.08)
        m.box("steel", x, z, w * 0.85, d * 0.85, 0.71, 0.82)
    elif kind == "led":
        m.box("alumina", x, z, w, d, 0.1, 0.32)
        m.round("lens", x, z, small * 0.44, 0.31, 0.32 + small * 0.46, "dome")
    elif kind == "diode":
        h = height = min(1.7, small * 0.68)
        m.box("black_resin", x, z, w, d, 0.1, h + 0.11)
        if abs(pin.x - x) > abs(pin.z - z):
            m.box(
                "white_ink",
                x + math.copysign(0.31 * w, pin.x - x),
                z,
                w * 0.12,
                d * 0.91,
                h + 0.103,
                h + 0.12,
            )
        else:
            m.box(
                "white_ink",
                x,
                z + math.copysign(0.31 * d, pin.z - z),
                w * 0.91,
                d * 0.12,
                h + 0.103,
                h + 0.12,
            )
    else:
        base = 0.15 if kind == "gullwing" else 0.085
        if kind == "bga":
            m.box("pbt", x, z, w, d, 0.23, 0.45)
            w, d, base = w * 0.89, d * 0.89, 0.44
        m.box("epoxy", x, z, w, d, base, base + height, min(0.075, small * 0.075))
        if kind != "generic":
            m.round(
                "laser",
                x + math.copysign(w * 0.34, pin.x - x),
                z + math.copysign(d * 0.34, pin.z - z),
                min(0.21, small * 0.07),
                base + height - 0.005,
                base + height + 0.008,
            )
    _contacts(m, kind, body, pads, height, thickness)
    return m


def augment_raw_components_glb(
    raw_comp_glb: Path,
    pcb_ast: list[Any],
    y_bot_mm: float,
    y_top_mm: float,
    include_dnp: bool = False,
    *,
    enabled: bool = True,
) -> dict[str, Any]:
    """Keep exported instances intact and append shared local meshes at missing placements."""
    doc, blob = glb.read_glb(raw_comp_glb)
    refs = {reference(fp) for fp in sexpr.find(pcb_ast, "footprint")} - {""}
    exported = _mesh_refs(doc, blob, refs)
    generated = []
    families = Counter()
    mesh_ids = {}
    mat_ids = {}
    bb = glb._BinBuilder()
    if enabled:
        bb.buf.extend(blob)
        bb.buffer_views = doc.setdefault("bufferViews", [])
        bb.accessors = doc.setdefault("accessors", [])
        nodes = doc.setdefault("nodes", [])
        roots = doc["scenes"][doc.get("scene", 0)].setdefault("nodes", [])
        meshes = doc.setdefault("meshes", [])
        mats = doc.setdefault("materials", [])
        for part in populated_parts(pcb_ast, include_dnp):
            if part.ref in exported:
                continue
            name = str(part.fp[1]).split(":")[-1].lower()
            family = _family(part.ref, name, part.pads)
            body = _body(name, family, part.pads, *_outline(part.fp, part.top))
            key = (family, body, part.pads)
            if key not in mesh_ids:
                model = _model(family, body, part.pads, y_top_mm - y_bot_mm)
                for finish in model.groups:
                    if finish in mat_ids:
                        continue
                    mat_ids[finish] = len(mats)
                    rgb = materials.LIBRARY[finish].color
                    # Bright neutral whites in KiCad's classifier denote ceramics/ink.
                    if finish in ("bright_tin", "matte_tin"):
                        rgb = (0.65, 0.66, 0.68)
                    elif finish == "laser":
                        rgb = (0.85, 0.85, 0.85)
                    elif finish == "lens":
                        rgb = (0.96, 0.57, 0.38)
                    mat = {"name": finish, "pbrMetallicRoughness": {"baseColorFactor": [*rgb, 1.0]}}
                    if finish == "lens":
                        mat["alphaMode"] = "BLEND"
                        mat["pbrMetallicRoughness"]["baseColorFactor"][3] = 0.78
                    mats.append(mat)
                mesh_ids[key] = len(meshes)
                meshes.append(
                    {"name": "procedural " + family, "primitives": list(model.primitives(bb, mat_ids))}
                )
            angle = math.radians(part.angle) / 2
            surface = y_top_mm if part.top else y_bot_mm
            roots.append(len(nodes))
            nodes.append(
                {
                    "name": part.ref,
                    "mesh": mesh_ids[key],
                    "translation": [part.x * 0.001, surface * 0.001, part.z * 0.001],
                    "rotation": [0, math.sin(angle), 0, math.cos(angle)],
                    # The upgrader corrects winding for reflected instances.
                    "scale": [1, 1 if part.top else -1, 1],
                }
            )
            generated.append(part.ref)
            families[family] += 1
    if generated:
        doc["buffers"] = [{"byteLength": len(bb.buf)}]
        glb.write_glb(raw_comp_glb, doc, bytes(bb.buf))
    return {
        "enabled": enabled,
        "kicad_refs": sorted(exported),
        "generated_refs": sorted(generated),
        "populated_refs": sorted(exported.union(generated)),
        "generated": len(generated),
        "families": dict(families),
    }


def finish_overrides(meta, components, overrides):
    """Use known finishes for procedural solids while preserving user override precedence."""
    result = dict(overrides or {})
    generated = set(meta["generated_refs"])
    for part in components:
        ref = part["ref"]
        if ref in generated:
            result[ref] = {
                key: materials.resolve(key, key, ref, part["footprint"], overrides or {})
                for key in materials.LIBRARY
            }
    return result
