"""KiCad 10 PCB layout engine: stackups, impedance calc, constraint placement, diff-pairs, buses, stitching, zones."""
from __future__ import annotations

import fnmatch
import heapq
import json
import math
import re
from collections import defaultdict
from pathlib import Path
from typing import Any

from . import board, heal, libraries, obstacles, safety, sexpr, teardrops, timing
from .errors import NeutronError, unknown
from .field import calc_impedance as calc_impedance, solve_impedance_width as solve_impedance_width
from .sexpr import Sym
from .shape import paginate, strip_empty

# Real JLCPCB controlled-impedance stackup presets (mm, Er from JLC stackup tables)
STACKUP_PRESETS: dict[str, dict[str, Any]] = {
    "JLC04161H-7628": {
        "name": "JLC04161H-7628",
        "copper_layers": 4,
        "thickness_mm": 1.6,
        "er": 4.4,
        "layers": [
            {"name": "F.Cu", "type": "copper", "thickness": 0.035},
            {"name": "dielectric 1", "type": "prepreg", "thickness": 0.2104, "epsilon_r": 4.4, "material": "FR4-7628"},
            {"name": "In1.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 2", "type": "core", "thickness": 1.065, "epsilon_r": 4.6, "material": "FR4"},
            {"name": "In2.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 3", "type": "prepreg", "thickness": 0.2104, "epsilon_r": 4.4, "material": "FR4-7628"},
            {"name": "B.Cu", "type": "copper", "thickness": 0.035},
        ],
    },
    "JLC04161H-7628-2oz": {
        "name": "JLC04161H-7628-2oz",
        "copper_layers": 4,
        "thickness_mm": 1.6,
        "er": 4.4,
        "layers": [
            {"name": "F.Cu", "type": "copper", "thickness": 0.070},
            {"name": "dielectric 1", "type": "prepreg", "thickness": 0.2104, "epsilon_r": 4.4, "material": "FR4-7628"},
            {"name": "In1.Cu", "type": "copper", "thickness": 0.070},
            {"name": "dielectric 2", "type": "core", "thickness": 0.90, "epsilon_r": 4.6, "material": "FR4"},
            {"name": "In2.Cu", "type": "copper", "thickness": 0.070},
            {"name": "dielectric 3", "type": "prepreg", "thickness": 0.2104, "epsilon_r": 4.4, "material": "FR4-7628"},
            {"name": "B.Cu", "type": "copper", "thickness": 0.070},
        ],
    },
    "JLC04161H-3313": {
        "name": "JLC04161H-3313",
        "copper_layers": 4,
        "thickness_mm": 1.6,
        "er": 4.05,
        "layers": [
            {"name": "F.Cu", "type": "copper", "thickness": 0.035},
            {"name": "dielectric 1", "type": "prepreg", "thickness": 0.0994, "epsilon_r": 4.05, "material": "FR4-3313"},
            {"name": "In1.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 2", "type": "core", "thickness": 1.265, "epsilon_r": 4.6, "material": "FR4"},
            {"name": "In2.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 3", "type": "prepreg", "thickness": 0.0994, "epsilon_r": 4.05, "material": "FR4-3313"},
            {"name": "B.Cu", "type": "copper", "thickness": 0.035},
        ],
    },
    "JLC06161H-3313": {
        "name": "JLC06161H-3313",
        "copper_layers": 6,
        "thickness_mm": 1.6,
        "er": 4.05,
        "layers": [
            {"name": "F.Cu", "type": "copper", "thickness": 0.035},
            {"name": "dielectric 1", "type": "prepreg", "thickness": 0.0994, "epsilon_r": 4.05, "material": "FR4-3313"},
            {"name": "In1.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 2", "type": "core", "thickness": 0.55, "epsilon_r": 4.6, "material": "FR4"},
            {"name": "In2.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 3", "type": "prepreg", "thickness": 0.1296, "epsilon_r": 4.05, "material": "FR4-3313"},
            {"name": "In3.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 4", "type": "core", "thickness": 0.55, "epsilon_r": 4.6, "material": "FR4"},
            {"name": "In4.Cu", "type": "copper", "thickness": 0.0152},
            {"name": "dielectric 5", "type": "prepreg", "thickness": 0.0994, "epsilon_r": 4.05, "material": "FR4-3313"},
            {"name": "B.Cu", "type": "copper", "thickness": 0.035},
        ],
    },
}

LAYER_ALIASES = {
    "F": "F.Cu",
    "B": "B.Cu",
    "TOP": "F.Cu",
    "BOT": "B.Cu",
    "BOTTOM": "B.Cu",
    "L1": "F.Cu",
    "L2": "In1.Cu",
    "L3": "In2.Cu",
    "L4": "In3.Cu",
    "L5": "In4.Cu",
    "L6": "B.Cu",
    "IN1": "In1.Cu",
    "IN2": "In2.Cu",
    "IN3": "In3.Cu",
    "IN4": "In4.Cu",
    "IN5": "In5.Cu",
    "IN6": "In6.Cu",
    "In1": "In1.Cu",
    "In2": "In2.Cu",
    "In3": "In3.Cu",
    "In4": "In4.Cu",
    "In5": "In5.Cu",
    "In6": "In6.Cu",
    "F.SILKSCREEN": "F.SilkS",
    "B.SILKSCREEN": "B.SilkS",
}


def norm_layer(layer: str) -> str:
    if not layer:
        return layer
    return LAYER_ALIASES.get(layer) or LAYER_ALIASES.get(layer.upper(), layer)


# ------------------------------------------------------------------ Geometry & Routing helpers

def dogleg(p: tuple[float, float], q: tuple[float, float], first: str = "straight") -> list[tuple[float, float]]:
    """Connect p -> q using strictly horizontal/vertical + 45-degree segments."""
    dx, dy = q[0] - p[0], q[1] - p[1]
    adx, ady = abs(dx), abs(dy)
    if min(adx, ady) < 1e-4 or abs(adx - ady) < 1e-4:
        return [p, q]
    sx, sy = math.copysign(1.0, dx), math.copysign(1.0, dy)
    d = min(adx, ady)
    if first == "straight":
        mid = (p[0] + sx * (adx - d), p[1]) if adx > ady else (p[0], p[1] + sy * (ady - d))
    else:
        mid = (p[0] + sx * d, p[1] + sy * d)
    return [p, (round(mid[0], 4), round(mid[1], 4)), q]


def chamfer_90_corners(pts: list[tuple[float, float]], chamfer: float = 0.35) -> list[tuple[float, float]]:
    """Replace any 90-degree corner in a 45-degree polyline with two clean 135-degree bends."""
    if len(pts) < 3 or chamfer <= 0:
        return pts
    out: list[tuple[float, float]] = [pts[0]]
    for i in range(1, len(pts) - 1):
        a, b, c = out[-1], pts[i], pts[i + 1]
        v1 = (b[0] - a[0], b[1] - a[1])
        v2 = (c[0] - b[0], c[1] - b[1])
        n1, n2 = math.hypot(*v1), math.hypot(*v2)
        if n1 < 1e-4 or n2 < 1e-4:
            out.append(b)
            continue
        cos_th = (v1[0] * v2[0] + v1[1] * v2[1]) / (n1 * n2)
        # If ~90 deg corner (cos near 0), chamfer symmetrically with 45-deg cut
        if abs(cos_th) < 0.05:
            d = min(chamfer, n1 * 0.4, n2 * 0.4)
            if d > 0.02:
                p_in = (round(b[0] - v1[0] / n1 * d, 4), round(b[1] - v1[1] / n1 * d, 4))
                p_out = (round(b[0] + v2[0] / n2 * d, 4), round(b[1] + v2[1] / n2 * d, 4))
                out.extend([p_in, p_out])
                continue
        out.append(b)
    out.append(pts[-1])
    return out


def build_45_path(pts: list[Any], first: str = "straight", auto_chamfer: bool = True) -> list[tuple[float, float]]:
    """Expand waypoints into a 45-degree-only polyline. Each waypoint is [x,y] or ['s'|'d', x, y]."""
    out: list[tuple[float, float]] = []
    cur: tuple[float, float] | None = None
    for pt in pts:
        mode = first
        if len(pt) == 3 and isinstance(pt[0], str):
            mode = "straight" if pt[0].lower().startswith("s") else "diag"
            xy = (float(pt[1]), float(pt[2]))
        else:
            xy = (float(pt[0]), float(pt[1]))
        if cur is None:
            out.append(xy)
        else:
            out.extend(dogleg(cur, xy, first=mode)[1:])
        cur = xy
    # Deduplicate consecutive identical points
    clean: list[tuple[float, float]] = []
    for p in out:
        if not clean or math.hypot(p[0] - clean[-1][0], p[1] - clean[-1][1]) > 1e-4:
            clean.append((round(p[0], 4), round(p[1], 4)))
    if auto_chamfer:
        clean = chamfer_90_corners(clean)
    return clean


def check_polyline_angles(pts: list[tuple[float, float]], allow_arbitrary: bool = False) -> list[str]:
    """Validate 45-degree segments and >=135-degree bend angles (no sharp 90° or acute bends)."""
    issues: list[str] = []
    if not allow_arbitrary:
        for a, b in zip(pts, pts[1:]):
            dx, dy = b[0] - a[0], b[1] - a[1]
            if math.hypot(dx, dy) < 1e-4:
                continue
            if not (abs(dx) < 3e-3 or abs(dy) < 3e-3 or abs(abs(dx) - abs(dy)) < 3e-3):
                issues.append(f"non-45deg segment {a}->{b}")
    for a, b, c in zip(pts, pts[1:], pts[2:]):
        v1 = (b[0] - a[0], b[1] - a[1])
        v2 = (c[0] - b[0], c[1] - b[1])
        n1, n2 = math.hypot(*v1), math.hypot(*v2)
        if n1 < 1e-4 or n2 < 1e-4:
            continue
        cos_th = (v1[0] * v2[0] + v1[1] * v2[1]) / (n1 * n2)
        # cos(45 deg) = 0.7071 => interior bend angle 135 deg. Smaller cos means sharper than 135 deg!
        if cos_th < 0.69:
            deg = round(180.0 - math.degrees(math.acos(max(-1.0, min(1.0, cos_th)))), 1)
            issues.append(f"bend sharper than 135deg ({deg}deg) at {b}. Leave auto_45 on, or pass allow_sharp=True")
    return issues


def offset_polyline(pts: list[tuple[float, float]], offset: float) -> list[tuple[float, float]]:
    """Offset a polyline sideways by `offset` mm (for differential pairs and parallel bus lanes)."""
    if len(pts) < 2:
        return list(pts)
    segs = []
    for a, b in zip(pts, pts[1:]):
        dx, dy = b[0] - a[0], b[1] - a[1]
        length = math.hypot(dx, dy)
        if length < 1e-6:
            continue
        nx, ny = dy / length, -dx / length
        segs.append(((a[0] + nx * offset, a[1] + ny * offset), (dx / length, dy / length), b))
    if not segs:
        return list(pts)
    out = [segs[0][0]]
    for (p1, d1, _), (p2, d2, _) in zip(segs, segs[1:]):
        det = d1[0] * d2[1] - d1[1] * d2[0]
        if abs(det) < 1e-7:
            out.append(p2)
            continue
        t = ((p2[0] - p1[0]) * d2[1] - (p2[1] - p1[1]) * d2[0]) / det
        out.append((p1[0] + d1[0] * t, p1[1] + d1[1] * t))
    a, b = pts[-2], pts[-1]
    dx, dy = b[0] - a[0], b[1] - a[1]
    length = math.hypot(dx, dy)
    out.append((b[0] + dy / length * offset, b[1] - dx / length * offset))
    return [(round(x, 4), round(y, 4)) for x, y in out]


def polyline_length(pts: list[tuple[float, float]]) -> float:
    return sum(math.hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(pts, pts[1:]))


def add_trombone_meander(
    pts: list[tuple[float, float]],
    extra_mm: float,
    amplitude: float = 0.6,
    side: float = 1.0,
) -> list[tuple[float, float]]:
    """Insert a 45-degree chamfered trombone meander on the longest axis-aligned segment to add `extra_mm` length."""
    if extra_mm <= 0.02 or len(pts) < 2:
        return pts
    # Pick longest horizontal or vertical segment
    best_i = -1
    best_len = 0.0
    for i, (a, b) in enumerate(zip(pts, pts[1:])):
        dx, dy = b[0] - a[0], b[1] - a[1]
        if abs(dx) < 1e-3 or abs(dy) < 1e-3:
            seg_len = math.hypot(dx, dy)
            if seg_len > best_len:
                best_len = seg_len
                best_i = i
    if best_i < 0 or best_len < 1.5:
        return pts

    a, b = pts[best_i], pts[best_i + 1]
    dx, dy = b[0] - a[0], b[1] - a[1]
    seg_len = math.hypot(dx, dy)
    ux, uy = dx / seg_len, dy / seg_len
    # Normal direction (matches offset_polyline's (uy, -ux) convention so +side is outward for +offset)
    nx, ny = uy * side, -ux * side

    # Each 45-degree bump of height h adds 2*h*(sqrt(2)-1) ~ 0.8284*h?
    # Better: 45-deg rise h (dx=h, dy=h, len=h*sqrt2) + flat w + 45-deg drop h (dx=h, dy=-h, len=h*sqrt2)
    # Replaces 2*h + w with 2*h*sqrt(2) + w => net extra length = 2*h*(sqrt(2) - 1) ≈ 0.828427 * h per bump!
    # Or with perpendicular vertical legs v: rise 45deg (c) + perp v + 45deg (c) + flat + 45deg (c) + perp v + 45deg (c)
    # Wait: 45-deg bump with flat top is guaranteed >= 135 deg everywhere!
    # Let's use k cascaded 45-deg trapezoid bumps with chamfer h: each adds 2*h*(sqrt(2)-1)
    # If extra_mm needs more, add a second bump or raise h up to amplitude.
    c_len = min(amplitude, max(0.2, seg_len / 6.0))
    gain_per_bump = 2.0 * c_len * (math.sqrt(2.0) - 1.0)
    n_bumps = max(1, int(math.ceil(extra_mm / max(gain_per_bump, 0.05))))
    # Recompute exact h for n_bumps so total extra == extra_mm
    h = extra_mm / (n_bumps * 2.0 * (math.sqrt(2.0) - 1.0))
    # Ensure bumps fit strictly inside segment with 0.25mm margins on both ends (never overshoot b!)
    flat = 0.25
    h_min = 0.15
    usable = seg_len - 0.5
    if usable < 2.0 * h_min + flat:
        return pts
    max_bumps = max(1, int((usable + flat) / (2.0 * h_min + 2.0 * flat)))
    n_bumps = min(n_bumps, max_bumps)
    h = extra_mm / (n_bumps * 2.0 * (math.sqrt(2.0) - 1.0))
    max_h = (usable - (2 * n_bumps - 1) * flat) / (2.0 * n_bumps)
    h = min(h, max_h)
    if h < 0.08:
        return pts
    needed_span = n_bumps * (2.0 * h + flat) + (n_bumps - 1) * flat
    start_s = (seg_len - needed_span) / 2.0

    mid_pts: list[tuple[float, float]] = []
    cur_s = start_s
    for k in range(n_bumps):
        # Always bump outward (in `side` direction) so diff-pair meanders never invade the intra-pair gap!
        sgn = 1.0
        p0 = (a[0] + ux * cur_s, a[1] + uy * cur_s)
        p1 = (a[0] + ux * (cur_s + h) + nx * (h * sgn), a[1] + uy * (cur_s + h) + ny * (h * sgn))
        p2 = (a[0] + ux * (cur_s + h + flat) + nx * (h * sgn), a[1] + uy * (cur_s + h + flat) + ny * (h * sgn))
        p3 = (a[0] + ux * (cur_s + 2 * h + flat), a[1] + uy * (cur_s + 2 * h + flat))
        mid_pts.extend([p0, p1, p2, p3])
        cur_s += 2.0 * h + 2.0 * flat

    return [(round(x, 4), round(y, 4)) for x, y in (pts[: best_i + 1] + mid_pts + pts[best_i + 1 :])]


# ------------------------------------------------------------------ Collision / Clearance Index


def _pt_seg_dist(px: float, py: float, x1: float, y1: float, x2: float, y2: float) -> float:
    dx, dy = x2 - x1, y2 - y1
    l2 = dx * dx + dy * dy
    if l2 < 1e-12:
        return math.hypot(px - x1, py - y1)
    t = max(0.0, min(1.0, ((px - x1) * dx + (py - y1) * dy) / l2))
    return math.hypot(px - (x1 + t * dx), py - (y1 + t * dy))


def _seg_seg_dist(ax1: float, ay1: float, ax2: float, ay2: float, bx1: float, by1: float, bx2: float, by2: float) -> float:
    def ccw(p1, p2, p3):
        return (p3[1] - p1[1]) * (p2[0] - p1[0]) - (p2[1] - p1[1]) * (p3[0] - p1[0])
    a1, a2, b1, b2 = (ax1, ay1), (ax2, ay2), (bx1, by1), (bx2, by2)
    d1, d2 = ccw(a1, a2, b1), ccw(a1, a2, b2)
    d3, d4 = ccw(b1, b2, a1), ccw(b1, b2, a2)
    if ((d1 > 0 and d2 < 0) or (d1 < 0 and d2 > 0)) and ((d3 > 0 and d4 < 0) or (d3 < 0 and d4 > 0)):
        return 0.0
    return min(
        _pt_seg_dist(ax1, ay1, bx1, by1, bx2, by2),
        _pt_seg_dist(ax2, ay2, bx1, by1, bx2, by2),
        _pt_seg_dist(bx1, by1, ax1, ay1, ax2, ay2),
        _pt_seg_dist(bx2, by2, ax1, ay1, ax2, ay2),
    )


def _point_in_poly(x: float, y: float, poly: list[tuple[float, float]]) -> bool:
    inside = False
    n = len(poly)
    for i in range(n):
        x1, y1 = poly[i]
        x2, y2 = poly[(i + 1) % n]
        if (y1 > y) != (y2 > y):
            xin = (x2 - x1) * (y - y1) / (y2 - y1 + 1e-12) + x1
            if x < xin:
                inside = not inside
    return inside


class _SpatialIndex:
    """Fast lightweight 2D obstacle index built from a KiCad PCB AST for collision-free via/stub placement."""

    def __init__(self, ast: list[Any]):
        # pads: (x, y, rx, ry, net, layers_set, is_tht, is_circle, ref, num)
        self.pads: list[tuple[float, float, float, float, str, set[str], bool, bool, str, str]] = []
        self.pads_by_layer: dict[str, list[tuple[float, float, float, float, str, bool]]] = defaultdict(list)
        # vias: (x, y, r, drill_r, net)
        self.vias: list[tuple[float, float, float, float, str]] = []
        # segs: (x1, y1, x2, y2, hw, layer, net)
        self.segs: list[tuple[float, float, float, float, float, str, str]] = []
        self.segs_by_layer: dict[str, list[tuple[float, float, float, float, float, str, float, float, float, float]]] = defaultdict(list)
        self.keepouts: list[tuple[list[tuple[float, float]], bool, bool, set[str]]] = []
        self.copper_zones_by_layer: dict[str, list[list[tuple[float, float]]]] = defaultdict(list)
        self.outline = board.outline(ast)
        self.boundary = self.outline.boundary if self.outline is not None else None
        self.bbox = self.outline.bounds if self.outline is not None else None
        self._build(ast)
        self.fills = defaultdict(list)
        for name, layer, geom, clearance in board.filled_copper(ast):
            self.fills[layer].append((name, geom, clearance))
        self.unfilled = defaultdict(list)  # outlines of pours never filled; only the routers look at them
        self.cut_pours = False
        self.guard = set()

    def count_unfilled(self, ast: list[Any]) -> None:
        self.unfilled.clear()
        for i in obstacles.collect(ast, outlines=True):
            if i.kind == "pour" and not i.info["filled"]:
                self.unfilled[min(i.layers)].append((i.net, i.shape, i.clearance))

    def _pours(self, layer: str | None = None) -> list[Any]:
        """The pours a track on this layer (None: a via) keeps away from."""
        if self.cut_pours:
            return []
        if layer is None:
            return [p for table in (self.fills, self.unfilled) for rows in table.values() for p in rows]
        return [*self.fills.get(layer, ()), *self.unfilled.get(layer, ())]

    def _build(self, ast: list[Any]) -> None:
        ids = board.net_ids(ast)
        copper = board.copper_layers(ast)
        for fp in sexpr.find(ast, "footprint"):
            ref = sexpr.get_property(fp, "Reference")
            _, _, frot, flayer = _fp_pose(fp)
            for pad in sexpr.find(fp, "pad"):
                pnum = str(pad[1]) if len(pad) > 1 else ""
                ptype = str(pad[2]) if len(pad) > 2 else "smd"
                pshape = str(pad[3]) if len(pad) > 3 else "rect"
                is_circle = pshape == "circle"
                px, py = _pad_world_pos(fp, pad)
                sz = sexpr.first(pad, "size")
                sw = sexpr.as_float(sz[1]) if sz and len(sz) >= 3 else 0.5
                sh = sexpr.as_float(sz[2]) if sz and len(sz) >= 3 else 0.5
                pat = sexpr.first(pad, "at")
                prot = sexpr.as_float(pat[3]) if pat and len(pat) > 3 else frot
                c, sn = abs(math.cos(math.radians(prot))), abs(math.sin(math.radians(prot)))
                if not is_circle:
                    sw, sh = sw*c + sh*sn, sw*sn + sh*c
                if sz and (pshape == "custom" or sexpr.first(pad, "offset") or sexpr.first(pad, "drill")):
                    # Use the full placed envelope for the fast box index.
                    x0, y0, x1, y1 = board.pad_shape(fp, pad).bounds
                    px, py = (x0+x1)/2, (y0+y1)/2
                    sw, sh, is_circle = x1-x0, y1-y0, False
                pnet = board.net_name(pad, ids)
                ly_node = sexpr.first(pad, "layers")
                layers = board.layers_of(pad, copper, [flayer])
                is_tht = ptype in ("thru_hole", "np_thru_hole") or "*.Cu" in (ly_node or [])
                if is_tht:
                    layers.update(copper)
                self.pads.append((px, py, sw / 2.0, sh / 2.0, pnet, layers, is_tht, is_circle, ref, pnum))
                for ly_p in layers:
                    self.pads_by_layer[ly_p].append((px, py, sw / 2.0, sh / 2.0, pnet, is_circle))

        for v in sexpr.find(ast, "via"):
            at = sexpr.first(v, "at")
            if at and len(at) >= 3:
                vx, vy = sexpr.as_float(at[1]), sexpr.as_float(at[2])
                sz = sexpr.as_float(sexpr.scalar(v, "size", 0.45))
                dr = sexpr.as_float(sexpr.scalar(v, "drill", 0.2))
                net = board.net_name(v, ids)
                self.vias.append((vx, vy, sz / 2.0, dr / 2.0, net))

        for s in board.tracks(ast):
            w = float(sexpr.scalar(s, "width", 0.15))
            if s[0] == "arc":
                w += 2 * board.ARC_ERROR
            points, _ = board.track_path(s)
            for a, b in zip(points, points[1:]):
                self.add_seg(*a, *b, w, sexpr.scalar(s, "layer", "F.Cu"), board.net_name(s, ids))

        for z in [*sexpr.find(ast, "zone"), *(z for fp in sexpr.find(ast, "footprint") for z in sexpr.find(fp, "zone"))]:
            ko = sexpr.first(z, "keepout")
            layers = board.layers_of(z, copper)
            poly_n = sexpr.first(z, "polygon")
            pts_n = sexpr.first(poly_n, "pts") if poly_n else None
            if not pts_n:
                continue
            poly = [(sexpr.as_float(xy[1]), sexpr.as_float(xy[2])) for xy in sexpr.find(pts_n, "xy") if len(xy) >= 3]
            if len(poly) < 3:
                continue
            if ko:
                no_vias = str(sexpr.scalar(ko, "vias", "allowed")) == "not_allowed"
                no_tracks = str(sexpr.scalar(ko, "tracks", "allowed")) == "not_allowed"
                self.keepouts.append((poly, no_vias, no_tracks, layers))
            else:
                for ly_z in layers:
                    self.copper_zones_by_layer[ly_z].append(poly)

    def add_via(self, x: float, y: float, size: float, drill: float, net: str) -> None:
        self.vias.append((x, y, size / 2.0, drill / 2.0, net))

    def add_seg(self, x1: float, y1: float, x2: float, y2: float, width: float, layer: str, net: str) -> None:
        hw = width / 2.0
        self.segs.append((x1, y1, x2, y2, hw, layer, net))
        self.segs_by_layer[layer].append((x1, y1, x2, y2, hw, net, min(x1, x2), max(x1, x2), min(y1, y2), max(y1, y2)))

    def is_via_clear(self, x: float, y: float, size: float, drill: float, net: str, clr: float = 0.20, edge_clr: float = 0.55, own_pad_clr: float | None = 0.05) -> bool:
        """`own_pad_clr`: the distance to pads of the same net. None lets the via sit in one."""
        r = size / 2.0
        dr = drill / 2.0
        if self.outline is not None or self.fills or self.unfilled:
            from shapely import Point
            point = Point(x, y)
            if self.outline is not None and (not self.outline.covers(point) or
                                             self.boundary.distance(point) < edge_clr + r):
                return False
            if any(other != net and geom.dwithin(point, r + max(minimum, clr) - 1e-6)
                   for other, geom, minimum in self._pours()):
                return False
        for poly, no_vias, _, _ in self.keepouts:
            if no_vias:
                if _point_in_poly(x, y, poly):
                    return False
                for a, b in zip(poly, poly[1:] + poly[:1]):
                    if _pt_seg_dist(x, y, a[0], a[1], b[0], b[1]) < r + 0.25:
                        return False
        for vx, vy, vr, vdr, vnet in self.vias:
            min_d = max(r + vr + (0.15 if vnet == net else clr), dr + vdr + 0.30)
            if abs(x - vx) >= min_d or abs(y - vy) >= min_d:
                continue
            if math.hypot(x - vx, y - vy) < min_d:
                return False
        for px, py, rx, ry, pnet, _, is_tht, is_circle, _, _ in self.pads:
            if pnet == net and pnet and own_pad_clr is None:
                continue
            lim = r + (max(0.30, clr) if is_tht else (clr if pnet != net else own_pad_clr or 0.0))
            if abs(x - px) >= rx + lim or abs(y - py) >= ry + lim:
                continue
            if is_circle and abs(rx - ry) < 1e-4:
                d = max(0.0, math.hypot(x - px, y - py) - rx)
            else:
                dx = max(0.0, abs(x - px) - rx)
                dy = max(0.0, abs(y - py) - ry)
                d = math.hypot(dx, dy)
            if d < lim:
                return False
        for x1, y1, x2, y2, hw, _, snet in self.segs:
            if snet == net:
                continue
            lim = r + hw + clr
            if x < (x1 if x1 < x2 else x2) - lim or x > (x2 if x1 < x2 else x1) + lim:
                continue
            if y < (y1 if y1 < y2 else y2) - lim or y > (y2 if y1 < y2 else y1) + lim:
                continue
            if _pt_seg_dist(x, y, x1, y1, x2, y2) < lim:
                return False
        return True

    def is_seg_clear(self, x1: float, y1: float, x2: float, y2: float, width: float, layer: str, net: str, clr: float = 0.16, edge_clr: float = 0.40, ignore_seg_nets: set[str] | None = None) -> bool:
        hw = width / 2.0
        minx, maxx = (x1, x2) if x1 < x2 else (x2, x1)
        miny, maxy = (y1, y2) if y1 < y2 else (y2, y1)
        pours = self._pours(layer)
        if self.outline is not None or pours:
            from shapely import LineString
            line = LineString([(x1, y1), (x2, y2)])
            if self.outline is not None and (not self.outline.covers(line) or
                                             self.boundary.distance(line) < edge_clr + hw):
                return False
            for other, geom, minimum in pours:
                if other != net and geom.dwithin(line, hw + max(minimum, clr) - 1e-6):
                    return False
        for poly, _, no_tracks, klayers in self.keepouts:
            if no_tracks and (not klayers or layer in klayers):
                mx, my = (x1 + x2) * 0.5, (y1 + y2) * 0.5
                if _point_in_poly(x1, y1, poly) or _point_in_poly(x2, y2, poly) or _point_in_poly(mx, my, poly):
                    return False
                for a, b in zip(poly, poly[1:] + poly[:1]):
                    if _seg_seg_dist(x1, y1, x2, y2, a[0], a[1], b[0], b[1]) < hw + 0.15:
                        return False
        for px, py, rx, ry, pnet, is_circle in self.pads_by_layer.get(layer, ()):
            if pnet == net:
                continue
            pad_clr = max(clr, 2.4) if pnet in self.guard else clr
            limx = rx + hw + pad_clr
            limy = ry + hw + pad_clr
            if px < minx - limx or px > maxx + limx or py < miny - limy or py > maxy + limy:
                continue
            d = _pt_seg_dist(px, py, x1, y1, x2, y2)
            if is_circle and abs(rx - ry) < 1e-4:
                if d < rx + hw + pad_clr:
                    return False
                continue
            if d < math.hypot(rx, ry) + hw + pad_clr:
                # Exact segment-to-box distance, including grazing corners.
                if abs(x1-px) <= rx and abs(y1-py) <= ry:
                    return False
                corners = [(px-rx, py-ry), (px+rx, py-ry), (px+rx, py+ry), (px-rx, py+ry)]
                if any(_seg_seg_dist(x1, y1, x2, y2, *a, *b) < hw + pad_clr
                       for a, b in zip(corners, corners[1:]+corners[:1])):
                    return False
        for vx, vy, vr, _, vnet in self.vias:
            if vnet == net:
                continue
            lim = vr + hw + (max(clr, 2.4) if vnet in self.guard else clr)
            if vx < minx - lim or vx > maxx + lim or vy < miny - lim or vy > maxy + lim:
                continue
            if _pt_seg_dist(vx, vy, x1, y1, x2, y2) < lim:
                return False
        for ax1, ay1, ax2, ay2, ahw, anet, aminx, amaxx, aminy, amaxy in self.segs_by_layer.get(layer, ()):
            if anet == net or (ignore_seg_nets and anet in ignore_seg_nets):
                continue
            lim = hw + ahw + (max(2.4, clr) if anet in self.guard else clr)
            if amaxx < minx - lim or aminx > maxx + lim or amaxy < miny - lim or aminy > maxy + lim:
                continue
            if _seg_seg_dist(x1, y1, x2, y2, ax1, ay1, ax2, ay2) < lim:
                return False
        return True

    def is_square_clear(
        self,
        cx: float,
        cy: float,
        half_side: float,
        layer: str,
        clr: float = 1.2,
        hs_clr: float = 1.8,
        iso_clr: float = 2.0,
        edge_clr: float = 1.0,
        exclude_boxes: list[tuple[float, float, float, float]] | None = None,
        hs_nets: set[str] | None = None,
        iso_nets: set[str] | None = None,
        exclude_all_keepouts: bool = True,
    ) -> bool:
        """Exact obstacle check for an axis-aligned copper thieving square centered at (cx, cy)."""
        hs = half_side
        sx0, sy0, sx1, sy1 = cx - hs, cy - hs, cx + hs, cy + hs
        corners = ((sx0, sy0), (sx1, sy0), (sx1, sy1), (sx0, sy1))

        # 1. Board outline + rounded-corner edge clearance
        if self.outline is not None:
            from shapely import box
            square = box(sx0, sy0, sx1, sy1)
            if not self.outline.covers(square) or self.boundary.distance(square) < edge_clr:
                return False

        # 2. Explicit exclusion boxes (crystals, CMCs, RJ45 magnetics, mounting-hole moats, BGAs)
        if exclude_boxes:
            for ex0, ey0, ex1, ey1 in exclude_boxes:
                if sx1 > ex0 and sx0 < ex1 and sy1 > ey0 and sy0 < ey1:
                    return False

        # 3. KiCad keepout zones (CMC voids, RJ45 magnetics voids, etc.)
        ko_margin = max(clr, 0.5)
        for poly, _, _, ko_layers in self.keepouts:
            if not exclude_all_keepouts and ko_layers and layer not in ko_layers:
                continue
            if _point_in_poly(cx, cy, poly):
                return False
            for px, py in corners:
                if _point_in_poly(px, py, poly):
                    return False
            for a, b in zip(poly, poly[1:] + poly[:1]):
                for px, py in ((cx, cy),) + corners:
                    if _pt_seg_dist(px, py, a[0], a[1], b[0], b[1]) < ko_margin:
                        return False

        # 4. Existing copper zones on the same layer
        for zpoly in self.copper_zones_by_layer.get(layer, ()):
            if _point_in_poly(cx, cy, zpoly):
                return False
            for px, py in corners:
                if _point_in_poly(px, py, zpoly):
                    return False
            for a, b in zip(zpoly, zpoly[1:] + zpoly[:1]):
                if _pt_seg_dist(cx, cy, a[0], a[1], b[0], b[1]) < hs + clr:
                    return False

        def _net_clr(net: str) -> float:
            if iso_nets and net in iso_nets:
                return iso_clr
            if hs_nets and net in hs_nets:
                return hs_clr
            return clr

        # 5. Pads on this layer (including all THT/NPTH pads)
        max_c = max(clr, hs_clr, iso_clr)
        for px, py, rx, ry, pnet, _ in self.pads_by_layer.get(layer, ()):
            if abs(cx - px) > hs + rx + max_c or abs(cy - py) > hs + ry + max_c:
                continue
            c = _net_clr(pnet)
            dx = max(0.0, abs(cx - px) - (hs + rx))
            dy = max(0.0, abs(cy - py) - (hs + ry))
            if math.hypot(dx, dy) < c:
                return False

        # 6. Vias (all vias span F.Cu..B.Cu)
        for vx, vy, vr, _, vnet in self.vias:
            if abs(cx - vx) > hs + vr + max_c or abs(cy - vy) > hs + vr + max_c:
                continue
            c = _net_clr(vnet)
            dx = max(0.0, abs(cx - vx) - hs)
            dy = max(0.0, abs(cy - vy) - hs)
            if math.hypot(dx, dy) < vr + c:
                return False

        # 7. Track segments on this layer
        sq_edges = (
            (sx0, sy0, sx1, sy0),
            (sx1, sy0, sx1, sy1),
            (sx1, sy1, sx0, sy1),
            (sx0, sy1, sx0, sy0),
        )
        for ax1, ay1, ax2, ay2, ahw, anet, aminx, amaxx, aminy, amaxy in self.segs_by_layer.get(layer, ()):
            lim_hi = ahw + max_c
            if amaxx < sx0 - lim_hi or aminx > sx1 + lim_hi or amaxy < sy0 - lim_hi or aminy > sy1 + lim_hi:
                continue
            lim = ahw + _net_clr(anet)
            if amaxx < sx0 - lim or aminx > sx1 + lim or amaxy < sy0 - lim or aminy > sy1 + lim:
                continue
            # Segment midpoint or endpoints inside square
            if (sx0 <= ax1 <= sx1 and sy0 <= ay1 <= sy1) or (sx0 <= ax2 <= sx1 and sy0 <= ay2 <= sy1):
                return False
            for ex1, ey1, ex2, ey2 in sq_edges:
                if _seg_seg_dist(ax1, ay1, ax2, ay2, ex1, ey1, ex2, ey2) < lim:
                    return False

        return True


def _is_high_speed_net(net: str) -> bool:
    u = net.upper().lstrip("/")
    if not u:
        return False
    if u.endswith(("_P", "_N", "_DP", "_DM")) or re.search(r"(?:TX|RX|DATA|D)[+-]$|(?:^|_)(?:TX|RX)[0-9]+$", u):
        return True
    if re.search(r"(?:^|_)SPI[0-9]*_?SCK(?:_|$)", u):
        return True
    tokens = (
        "MDI", "T1", "CMC", "TRD", "RGMII", "SGMII", "TXD", "RXD",
        "TXC", "RXC", "TX_CTL", "RX_CTL", "CLK", "XTAL", "XI", "XO",
        "OSC", "PTP", "ETH", "USB", "HDMI", "PCIE", "MDIO", "MDC",
    )
    return any(tok in u for tok in tokens)


def _is_isolation_net(net: str) -> bool:
    u = net.upper().lstrip("/")
    if not u:
        return False
    return u == "CHASSIS" or u.startswith("MH") or u.startswith("SH_") or "CHASSIS" in u


def _fp_bbox_world(fp: list[Any], fallback_pad: float = 0.8) -> tuple[float, float, float, float]:
    """Compute world-space bounding box of a footprint from its pads and courtyard/silk/fab graphics."""
    fx, fy, frot, _ = _fp_pose(fp)
    xs: list[float] = []
    ys: list[float] = []
    rad = math.radians(-frot)
    ca, sa = math.cos(rad), math.sin(rad)

    for pad in sexpr.find(fp, "pad"):
        px, py = _pad_world_pos(fp, pad)
        sz = sexpr.first(pad, "size")
        sw = sexpr.as_float(sz[1]) if sz and len(sz) >= 3 else 0.5
        sh = sexpr.as_float(sz[2]) if sz and len(sz) >= 3 else 0.5
        pat = sexpr.first(pad, "at")
        prot = sexpr.as_float(pat[3]) if pat and len(pat) > 3 else frot
        if abs(prot % 180.0 - 90.0) < 30.0:
            sw, sh = sh, sw
        xs.extend([px - sw / 2.0, px + sw / 2.0])
        ys.extend([py - sh / 2.0, py + sh / 2.0])

    for tag in ("fp_line", "fp_rect", "fp_circle"):
        for g in sexpr.find(fp, tag):
            ly = str(sexpr.scalar(g, "layer", ""))
            if not (ly.endswith(".CrtYd") or ly.endswith(".Fab") or ly.endswith(".SilkS") or ly.endswith(".Silkscreen")):
                continue
            for pt_tag in ("start", "end", "center"):
                pt = sexpr.first(g, pt_tag)
                if pt and len(pt) >= 3:
                    lx, ly_v = sexpr.as_float(pt[1]), sexpr.as_float(pt[2])
                    wx = fx + lx * ca - ly_v * sa
                    wy = fy + lx * sa + ly_v * ca
                    xs.append(wx)
                    ys.append(wy)

    if not xs:
        return (fx - fallback_pad, fy - fallback_pad, fx + fallback_pad, fy + fallback_pad)
    return (min(xs), min(ys), max(xs), max(ys))


def _is_thieving_rect(node: list[Any], target_layers: set[str]) -> bool:
    if not (isinstance(node, list) and node and node[0] == "gr_rect"):
        return False
    ly = str(sexpr.scalar(node, "layer", ""))
    if ly not in target_layers:
        return False
    if str(sexpr.scalar(node, "fill", "")) != "yes":
        return False
    stroke = sexpr.first(node, "stroke")
    if not stroke or sexpr.as_float(sexpr.scalar(stroke, "width", 1.0)) > 1e-4:
        return False
    st, en = sexpr.first(node, "start"), sexpr.first(node, "end")
    if not (st and en and len(st) >= 3 and len(en) >= 3):
        return False
    w = abs(sexpr.as_float(en[1]) - sexpr.as_float(st[1]))
    h = abs(sexpr.as_float(en[2]) - sexpr.as_float(st[2]))
    return 0.15 <= w <= 3.5 and abs(w - h) <= 0.05


def _apply_board_colors(
    ast: list[Any],
    soldermask_color: str | None = None,
    silkscreen_color: str | None = None,
    copper_finish: str | None = None,
) -> dict[str, Any]:
    """Update F.Mask/B.Mask soldermask color, silkscreen color, and surface finish in board stackup."""
    setup = sexpr.first(ast, "setup")
    if setup is None:
        setup = [Sym("setup")]
        ast.append(setup)
    st = sexpr.first(setup, "stackup")
    if st is None:
        st = [Sym("stackup")]
        setup.insert(1, st)

    changed: dict[str, Any] = {}
    if soldermask_color:
        for mlay in ("F.Mask", "B.Mask"):
            found = None
            for ln in sexpr.find(st, "layer"):
                if len(ln) > 1 and str(ln[1]) == mlay:
                    found = ln
                    break
            if found is None:
                found = [Sym("layer"), mlay, [Sym("type"), "Top Solder Mask" if mlay == "F.Mask" else "Bottom Solder Mask"], [Sym("thickness"), 0.01]]
                st.append(found)
            found[:] = [c for c in found if not (isinstance(c, list) and c and c[0] == "color")]
            found.append([Sym("color"), str(soldermask_color)])
        changed["soldermask_color"] = str(soldermask_color)

    if silkscreen_color:
        for slay in ("F.SilkS", "B.SilkS", "F.Silkscreen", "B.Silkscreen"):
            for ln in sexpr.find(st, "layer"):
                if len(ln) > 1 and str(ln[1]) == slay:
                    ln[:] = [c for c in ln if not (isinstance(c, list) and c and c[0] == "color")]
                    ln.append([Sym("color"), str(silkscreen_color)])
        changed["silkscreen_color"] = str(silkscreen_color)

    if copper_finish:
        st[:] = [c for c in st if not (isinstance(c, list) and c and c[0] == "copper_finish")]
        st.append([Sym("copper_finish"), str(copper_finish)])
        changed["copper_finish"] = str(copper_finish)

    return changed


def _apply_copper_thieving(
    ast: list[Any],
    spatial: _SpatialIndex,
    layers: list[str] | None = None,
    square_mm: float = 0.9,
    pitch_mm: float = 1.4,
    clearance_mm: float = 1.2,
    high_speed_clearance_mm: float = 1.8,
    isolation_clearance_mm: float = 2.0,
    edge_clearance_mm: float = 1.0,
    exclude_refs: list[str] | None = None,
    exclude_rects: list[list[float]] | None = None,
    exclude_margin_mm: float = 2.5,
    high_speed_nets: list[str] | None = None,
    replace: bool = True,
) -> dict[str, Any]:
    """Generate a discrete square-dot copper balancing grid on outer copper layers."""
    if spatial.bbox is None:
        raise ValueError("Board has no Edge.Cuts outline; cannot compute copper thieving bounds")
    if square_mm <= 0.1 or pitch_mm <= square_mm + 0.15:
        raise ValueError("Require square_mm > 0.1 and pitch_mm > square_mm + 0.15")

    target_layers = [norm_layer(l) for l in (layers or ["F.Cu", "B.Cu"])]
    target_set = set(target_layers)

    removed = 0
    if replace:
        before = len(ast)
        ast[:] = [c for c in ast if not _is_thieving_rect(c, target_set)]
        removed = before - len(ast)

    # Collect high-speed & isolation net sets from all pads/tracks/vias
    all_nets: set[str] = set()
    for p in spatial.pads:
        if p[4]:
            all_nets.add(p[4])
    for s in spatial.segs:
        if s[6]:
            all_nets.add(s[6])
    for v in spatial.vias:
        if v[4]:
            all_nets.add(v[4])

    hs_nets = {n for n in all_nets if _is_high_speed_net(n)}
    if high_speed_nets:
        hs_nets.update(high_speed_nets)
    iso_nets = {n for n in all_nets if _is_isolation_net(n)}

    # Build per-layer & all-layer exclusion boxes
    excl_all: list[tuple[float, float, float, float]] = []
    excl_by_layer: dict[str, list[tuple[float, float, float, float]]] = defaultdict(list)
    explicit_excl = set(exclude_refs or [])
    auto_excluded_refs: list[str] = []

    for r in (exclude_rects or []):
        if len(r) == 4:
            x0, y0, x1, y1 = sorted([float(r[0]), float(r[2])])[0], sorted([float(r[1]), float(r[3])])[0], sorted([float(r[0]), float(r[2])])[1], sorted([float(r[1]), float(r[3])])[1]
            excl_all.append((x0, y0, x1, y1))

    for fp in sexpr.find(ast, "footprint"):
        ref = sexpr.get_property(fp, "Reference") or ""
        fp_id = (str(fp[1]) if len(fp) > 1 else "").upper()
        _, _, _, fp_lay = _fp_pose(fp)
        ref_u = ref.upper()

        is_xtal = (len(ref_u) >= 2 and ref_u[0] == "Y" and ref_u[1].isdigit()) or "CRYSTAL" in fp_id
        is_cmc = ref_u.startswith("L_CM") or "ACT1210" in fp_id or "CMC" in fp_id
        is_rj45 = "RJ45" in fp_id or "MAGJACK" in fp_id
        is_mh = (len(ref_u) >= 2 and ref_u[0] == "H" and ref_u[1].isdigit()) or "MOUNTINGHOLE" in fp_id
        is_matenet = "MATENET" in fp_id
        is_bga = "BGA" in fp_id

        if ref in explicit_excl or is_xtal or is_cmc or is_rj45 or is_mh or is_matenet:
            x0, y0, x1, y1 = _fp_bbox_world(fp)
            m = exclude_margin_mm if (is_xtal or is_cmc or is_rj45 or is_mh or ref in explicit_excl) else 1.8
            excl_all.append((x0 - m, y0 - m, x1 + m, y1 + m))
            auto_excluded_refs.append(ref)
        elif is_bga:
            x0, y0, x1, y1 = _fp_bbox_world(fp)
            excl_by_layer[fp_lay].append((x0 - 1.5, y0 - 1.5, x1 + 1.5, y1 + 1.5))

    bx0, by0, bx1, by1 = spatial.bbox
    hs = square_mm / 2.0
    # Center the uniform dot matrix symmetrically inside the board outline
    span_x = (bx1 - edge_clearance_mm - hs) - (bx0 + edge_clearance_mm + hs)
    span_y = (by1 - edge_clearance_mm - hs) - (by0 + edge_clearance_mm + hs)
    nx = max(0, int(math.floor(span_x / pitch_mm)) + 1)
    ny = max(0, int(math.floor(span_y / pitch_mm)) + 1)
    ox = (bx0 + bx1) / 2.0 - ((nx - 1) * pitch_mm) / 2.0
    oy = (by0 + by1) / 2.0 - ((ny - 1) * pitch_mm) / 2.0

    per_layer_counts: dict[str, int] = {}
    for ly in target_layers:
        boxes = excl_all + excl_by_layer.get(ly, [])
        placed = 0
        for ix in range(nx):
            cx = round(ox + ix * pitch_mm, 4)
            for iy in range(ny):
                cy = round(oy + iy * pitch_mm, 4)
                if spatial.is_square_clear(
                    cx, cy, hs, ly,
                    clr=clearance_mm,
                    hs_clr=high_speed_clearance_mm,
                    iso_clr=isolation_clearance_mm,
                    edge_clr=edge_clearance_mm,
                    exclude_boxes=boxes,
                    hs_nets=hs_nets,
                    iso_nets=iso_nets,
                    exclude_all_keepouts=True,
                ):
                    ast.append([
                        Sym("gr_rect"),
                        [Sym("start"), round(cx - hs, 4), round(cy - hs, 4)],
                        [Sym("end"), round(cx + hs, 4), round(cy + hs, 4)],
                        [Sym("stroke"), [Sym("width"), 0], [Sym("type"), Sym("solid")]],
                        [Sym("fill"), Sym("yes")],
                        [Sym("layer"), ly],
                        [Sym("uuid"), sexpr.new_uuid()],
                    ])
                    placed += 1
        per_layer_counts[ly] = placed

    return {
        "layers": per_layer_counts,
        "total_dots": sum(per_layer_counts.values()),
        "removed_prior": removed,
        "square_mm": square_mm,
        "pitch_mm": pitch_mm,
        "excluded_refs": sorted(set(auto_excluded_refs)),
    }


def _apply_tidy_silkscreen(
    ast: list[Any],
    spatial: _SpatialIndex,
    small_size_mm: float = 0.60,
    small_thickness_mm: float = 0.12,
    large_size_mm: float = 0.85,
    large_thickness_mm: float = 0.15,
    hide_crowded: bool = False,
    tidy_board_text: bool = True,
    refs: list[str] | None = None,
    overflow_to_fab: bool = False,
    min_size_mm: float = 0.5,
) -> dict[str, Any]:
    """Reposition and cleanly size Reference & board silkscreen labels to avoid pads, drill holes, and overlaps.

    A label never ends up closer to another part than to its own. One without a free spot goes to the best spot it has
    (`crowded`), stays where it is when every spot would point at a neighbour (`kept`), or moves to the Fab layer with
    `overflow_to_fab`. Hidden labels and labels on another layer are left as they are unless `refs` names them.
    """
    from shapely import box as shapely_box, prepare
    ref_filter = set(refs) if refs else None
    bbox = spatial.bbox
    area = board.outline(ast)
    inside = area.buffer(-0.55) if area is not None else None
    if inside is not None:
        prepare(inside)

    # Collect pad/drill mask boxes & silkscreen outline segments per layer so labels avoid them.
    # Include THT and NPTH holes (e.g. MATEnet/RJ45/header mounting holes) on BOTH sides!
    pad_boxes: dict[str, list[tuple[float, float, float, float]]] = defaultdict(list)
    for px, py, rx, ry, _, lay_set, is_tht, _, _, _ in spatial.pads:
        targets: set[str] = set()
        if is_tht or "*.Cu" in lay_set or "*.Mask" in lay_set:
            targets.update({"F.SilkS", "B.SilkS"})
        if "F.Cu" in lay_set or "F.Mask" in lay_set:
            targets.add("F.SilkS")
        if "B.Cu" in lay_set or "B.Mask" in lay_set:
            targets.add("B.SilkS")
        margin = 0.30 if is_tht else 0.22
        for sl in targets:
            pad_boxes[sl].append((px - rx - margin, py - ry - margin, px + rx + margin, py + ry + margin))
    for vx, vy, vr, _, _ in spatial.vias:
        for sl in ("F.SilkS", "B.SilkS"):
            pad_boxes[sl].append((vx - vr - 0.14, vy - vr - 0.14, vx + vr + 0.14, vy + vr + 0.14))

    # Collect footprint silkscreen line boxes
    silk_boxes: dict[str, list[tuple[float, float, float, float]]] = defaultdict(list)
    for fp in sexpr.find(ast, "footprint"):
        fx, fy, frot, fp_lay = _fp_pose(fp)
        rad = math.radians(frot)
        ca, sa = math.cos(rad), math.sin(rad)
        for tag in ("fp_line", "fp_rect", "fp_circle", "fp_arc", "fp_poly"):
            for g in sexpr.find(fp, tag):
                gly = str(sexpr.scalar(g, "layer", ""))
                if gly not in ("F.SilkS", "B.SilkS", "F.Silkscreen", "B.Silkscreen"):
                    continue
                if tag not in ("fp_line", "fp_rect"):
                    shape = obstacles.graphic(g, "fp_")
                    if shape is not None and not shape.is_empty:
                        gx0, gy0, gx1, gy1 = shape.bounds
                        at_w = [(fx + x * ca + y * sa, fy - x * sa + y * ca) for x in (gx0, gx1) for y in (gy0, gy1)]
                        silk_boxes["F.SilkS" if gly.startswith("F.") else "B.SilkS"].append((min(x for x, _ in at_w) - 0.1, min(y for _, y in at_w) - 0.1, max(x for x, _ in at_w) + 0.1, max(y for _, y in at_w) + 0.1))
                    continue
                sl = "F.SilkS" if gly.startswith("F.") else "B.SilkS"
                st, en = sexpr.first(g, "start"), sexpr.first(g, "end")
                if st and en and len(st) >= 3 and len(en) >= 3:
                    x1, y1 = sexpr.as_float(st[1]), sexpr.as_float(st[2])
                    x2, y2 = sexpr.as_float(en[1]), sexpr.as_float(en[2])
                    wx1, wy1 = fx + x1 * ca + y1 * sa, fy - x1 * sa + y1 * ca
                    wx2, wy2 = fx + x2 * ca + y2 * sa, fy - x2 * sa + y2 * ca
                    silk_boxes[sl].append((min(wx1, wx2) - 0.10, min(wy1, wy2) - 0.10, max(wx1, wx2) + 0.10, max(wy1, wy2) + 0.10))

    def _overlaps(box: tuple[float, float, float, float], lst: list[tuple[float, float, float, float]]) -> int:
        x0, y0, x1, y1 = box
        c = 0
        for bx0, by0, bx1, by1 in lst:
            if x1 > bx0 and x0 < bx1 and y1 > by0 and y0 < by1:
                c += 1
        return c

    def _out_of_board(box: tuple[float, float, float, float]) -> int:
        if inside is not None:
            return 0 if inside.covers(shapely_box(*box)) else 1
        if bbox is None:
            return 0
        return 1 if (box[0] < bbox[0] + 0.55 or box[2] > bbox[2] - 0.55 or box[1] < bbox[1] + 0.55 or box[3] > bbox[3] - 0.55) else 0

    placed_text_boxes: dict[str, list[tuple[float, float, float, float]]] = defaultdict(list)
    board_text_moved = 0

    # Reserve (and optionally nudge) board-level gr_text so titles/port labels don't collide with mounting holes or headers
    for gt in sexpr.find(ast, "gr_text"):
        gly = str(sexpr.scalar(gt, "layer", ""))
        if gly not in ("F.SilkS", "B.SilkS", "F.Silkscreen", "B.Silkscreen"):
            continue
        sl = "F.SilkS" if gly.startswith("F.") else "B.SilkS"
        at = sexpr.first(gt, "at")
        if not at or len(at) < 3:
            continue
        tx, ty = sexpr.as_float(at[1]), sexpr.as_float(at[2])
        trot = sexpr.as_float(at[3]) if len(at) > 3 else 0.0
        txt = str(gt[1]) if len(gt) > 1 else ""
        eff = sexpr.first(gt, "effects")
        font = sexpr.first(eff, "font") if eff else None
        szn = sexpr.first(font, "size") if font else None
        fsz = sexpr.as_float(szn[1]) if szn and len(szn) >= 2 else 1.0
        tw = max(fsz, len(txt) * fsz * 0.78 + 0.25)
        th_b = fsz * 1.35 + 0.25
        if abs(trot % 180.0 - 90.0) < 30.0:
            tw, th_b = th_b, tw
        cur_box = (tx - tw / 2.0, ty - th_b / 2.0, tx + tw / 2.0, ty + th_b / 2.0)
        if tidy_board_text and ref_filter is None and (_overlaps(cur_box, pad_boxes[sl]) > 0 or _overlaps(cur_box, placed_text_boxes[sl]) > 0 or _out_of_board(cur_box) > 0):
            best_bt = None
            best_bscore = None
            for r in (0.0, 0.8, 1.5, 2.2, 3.0, 4.0, 5.2, 6.5):
                offsets = [(0.0, 0.0)] if r == 0.0 else [
                    (0.0, -r), (0.0, r), (r, 0.0), (-r, 0.0),
                    (r, -r), (-r, -r), (r, r), (-r, r),
                ]
                for dx, dy in offsets:
                    nx, ny = round(tx + dx, 3), round(ty + dy, 3)
                    nbox = (nx - tw / 2.0, ny - th_b / 2.0, nx + tw / 2.0, ny + th_b / 2.0)
                    sc = (_out_of_board(nbox) * 10 + _overlaps(nbox, pad_boxes[sl]) * 5 + _overlaps(nbox, placed_text_boxes[sl]) * 4, _overlaps(nbox, silk_boxes[sl]), round(math.hypot(dx, dy), 3))
                    if best_bscore is None or sc < best_bscore:
                        best_bscore = sc
                        best_bt = (nx, ny, nbox)
                        if sc[0] == 0 and sc[1] == 0:
                            break
                if best_bscore is not None and best_bscore[0] == 0 and best_bscore[1] == 0:
                    break
            if best_bt is not None and (best_bt[0] != tx or best_bt[1] != ty):
                at[1], at[2] = best_bt[0], best_bt[1]
                cur_box = best_bt[2]
                board_text_moved += 1
        placed_text_boxes[sl].append(cur_box)

    # Sort footprints: large ICs/connectors first, then small passives
    fps = list(sexpr.find(ast, "footprint"))
    def _fp_sort_key(fp: list[Any]) -> tuple[int, str]:
        ref = sexpr.get_property(fp, "Reference") or ""
        n_pads = len(sexpr.find(fp, "pad"))
        return (0 if n_pads >= 4 else 1, ref)
    fps.sort(key=_fp_sort_key)

    placed_clean = 0
    hidden = 0
    crowded: list[str] = []
    kept: list[str] = []
    to_fab: list[str] = []
    bodies = [(fp, _fp_pose(fp)[3], _fp_bbox_world(fp, fallback_pad=0.6)) for fp in fps]

    def _apart(a: tuple[float, ...], b: tuple[float, ...]) -> float:
        return math.hypot(max(a[0] - b[2], b[0] - a[2], 0.0), max(a[1] - b[3], b[1] - a[3], 0.0))

    def _current_box(fp: list[Any], prop: list[Any]) -> tuple[float, float, float, float]:
        fx, fy, frot, _ = _fp_pose(fp)
        at, font = sexpr.first(prop, "at") or [None, 0, 0], sexpr.first(sexpr.first(prop, "effects") or [], "font") or []
        lx, ly_v, a = float(at[1]), float(at[2]), math.radians(frot)
        cx, cy = fx + lx * math.cos(a) + ly_v * math.sin(a), fy - lx * math.sin(a) + ly_v * math.cos(a)
        size = float((sexpr.first(font, "size") or [None, 1.0])[1])
        w, h = len(str(prop[2])) * size * 0.98 + 0.4, size * 1.28 + 0.4
        if abs((float(at[3]) if len(at) > 3 else 0.0) % 180.0 - 90.0) < 30.0:
            w, h = h, w
        return (cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2)

    def _unseen(p: list[Any]) -> bool:
        eff = sexpr.first(p, "effects") or []
        return any(str(sexpr.scalar(n, "hide", "no")) == "yes" or Sym("hide") in n for n in (p, eff))

    # Values and other printed text, and labels that are not to move, are in the way of those that are.
    for fp in fps:
        for p in [*sexpr.find(fp, "property"), *sexpr.find(fp, "fp_text")]:
            lay_n = str(sexpr.scalar(p, "layer", ""))
            moves = p[0] == "property" and str(p[1]) == "Reference" and (ref_filter is None or str(p[2]) in ref_filter)
            if lay_n.endswith((".SilkS", ".Silkscreen")) and not moves and not _unseen(p) and len(p) > 2 and str(p[2]):
                placed_text_boxes["F.SilkS" if lay_n.startswith("F.") else "B.SilkS"].append(_current_box(fp, p))
    fixed = {k: list(v) for k, v in placed_text_boxes.items()}
    stay: dict[int, tuple[str, tuple[float, float, float, float]]] = {}  # labels that keep their place: known only after a pass
    plan: list[Any] = []

    def _sizes(fp: list[Any]) -> list[tuple[float, float]]:
        """Target font size first, then a compact tier for small parts, never under what the project prints."""
        fp_id = (str(fp[1]) if len(fp) > 1 else "").upper()
        is_small = len(sexpr.find(fp, "pad")) <= 3 and not any(k in fp_id for k in ("RJ45", "MATENET", "PINHEADER", "MOUNTING", "TESTPOINT", "SOLDERWIRE", "MWSA", "SMB", "SMA"))
        sz, th = (small_size_mm, small_thickness_mm) if is_small else (large_size_mm, large_thickness_mm)
        return [(sz, th)] + ([(max(min_size_mm, sz * 0.86), max(0.10, th * 0.90))] if is_small and sz > min_size_mm else [])

    def _neighbours(fp: list[Any], own: tuple[float, ...], reach: float) -> list[tuple[float, float, float, float]]:
        side = _fp_pose(fp)[3]
        return [b for f, s2, b in bodies if f is not fp and s2 == side and _apart(own, b) < reach]

    # A label that already has the right size and a free spot at its own part is left alone.
    good: set[int] = set()
    for fp, side, own in bodies:
        for p in sexpr.find(fp, "property"):
            if str(p[1]) != "Reference" or not str(p[2]) or (ref_filter is not None and str(p[2]) not in ref_filter) or len(sexpr.first(p, "at") or []) < 3:
                continue
            font = sexpr.first(sexpr.first(p, "effects") or [], "font") or []
            size, sl = float((sexpr.first(font, "size") or [None, 0])[1]), "F.SilkS" if side == "F.Cu" else "B.SilkS"
            now = _current_box(fp, p)
            if (str(sexpr.scalar(p, "layer", "")) == sl and not _unseen(p) and any(abs(size - round(t[0], 3)) < 1e-6 for t in _sizes(fp))
                    and _apart(now, own) <= min((_apart(now, b) + 0.02 for b in _neighbours(fp, own, 3.0 + 2 * len(str(p[2])) * size)), default=3.0) and not _out_of_board(now)
                    and not _overlaps(now, pad_boxes[sl]) and not _overlaps(now, silk_boxes[sl]) and not _overlaps(now, placed_text_boxes[sl])):
                placed_text_boxes[sl].append(now)
                stay[id(fp)] = (sl, now)
                good.add(id(fp))

    for _ in range(8):
        placed_text_boxes = defaultdict(list, {k: list(v) for k, v in fixed.items()})
        for sl, box in stay.values():
            placed_text_boxes[sl].append(box)
        plan, before_pass = [], len(stay)
        for fp in fps:
            if id(fp) in good:
                plan.append((fp, *[None] * 13))
                continue
            ref = sexpr.get_property(fp, "Reference") or ""
            if not ref or (ref_filter is not None and ref not in ref_filter):
                continue
            ref_prop = None
            for p in sexpr.find(fp, "property"):
                if len(p) >= 2 and str(p[1]) == "Reference":
                    ref_prop = p
                    break
            if ref_prop is None:
                continue

            lay_node = sexpr.first(ref_prop, "layer")
            if ref_filter is None and (_unseen(ref_prop) or lay_node and not str(lay_node[1]).endswith((".SilkS", ".Silkscreen"))):
                continue

            fx, fy, frot, fp_lay = _fp_pose(fp)
            sl = "F.SilkS" if fp_lay == "F.Cu" else "B.SilkS"

            x0, y0, x1, y1 = _fp_bbox_world(fp, fallback_pad=0.6)
            bcx, bcy = (x0 + x1) / 2.0, (y0 + y1) / 2.0
            bw, bh = (x1 - x0) / 2.0, (y1 - y0) / 2.0

            size_tiers = _sizes(fp)
            sz, th = size_tiers[0]
            own = (x0, y0, x1, y1)
            reach = 3.0 + len(ref) * sz
            near = _neighbours(fp, own, reach)
            best_score: tuple[Any, ...] | None = None
            best_choice: tuple[float, float, float, float, float, tuple[float, float, float, float]] | None = None

            for tier_idx, (try_sz, try_th) in enumerate(size_tiers):
                tw = max(try_sz * 0.95, len(ref) * try_sz * 0.98 + try_th * 2.0 + 0.24)
                th_box = try_sz * 1.28 + try_th * 2.0 + 0.20

                cands: list[tuple[float, float, float, float, float]] = []
                for mult in (1.0, 1.45, 2.0, 2.7, 3.5, 4.4):
                    off_y = bh + th_box / 2.0 + 0.30 * mult
                    off_x = bw + tw / 2.0 + 0.30 * mult
                    cands.append((bcx, bcy - off_y, 0.0, tw, th_box))  # N
                    cands.append((bcx, bcy + off_y, 0.0, tw, th_box))  # S
                    cands.append((bcx + off_x, bcy, 0.0, tw, th_box))  # E
                    cands.append((bcx - off_x, bcy, 0.0, tw, th_box))  # W
                    # Vertical 90-deg options on E/W AND N/S (clean for tight horizontal 0402 resistor rows!)
                    off_xv = bw + th_box / 2.0 + 0.30 * mult
                    off_yv = bh + tw / 2.0 + 0.30 * mult
                    cands.append((bcx + off_xv, bcy, 90.0, th_box, tw))
                    cands.append((bcx - off_xv, bcy, 90.0, th_box, tw))
                    cands.append((bcx, bcy - off_yv, 90.0, th_box, tw))
                    cands.append((bcx, bcy + off_yv, 90.0, th_box, tw))
                    cands.append((bcx + bw + tw * 0.45, bcy - off_y, 0.0, tw, th_box))
                    cands.append((bcx - bw - tw * 0.45, bcy - off_y, 0.0, tw, th_box))
                    cands.append((bcx + bw + tw * 0.45, bcy + off_y, 0.0, tw, th_box))
                    cands.append((bcx - bw - tw * 0.45, bcy + off_y, 0.0, tw, th_box))
                    cands.append((bcx + off_xv, bcy - bh - tw * 0.3, 90.0, th_box, tw))
                    cands.append((bcx - off_xv, bcy - bh - tw * 0.3, 90.0, th_box, tw))
                    cands.append((bcx + off_xv, bcy + bh + tw * 0.3, 90.0, th_box, tw))
                    cands.append((bcx - off_xv, bcy + bh + tw * 0.3, 90.0, th_box, tw))

                for wcx, wcy, wrot, cw, ch in cands:
                    box = (wcx - cw / 2.0, wcy - ch / 2.0, wcx + cw / 2.0, wcy + ch / 2.0)
                    to_own, to_next = _apart(box, own), min((_apart(box, b) for b in near), default=math.inf)
                    if to_next < to_own - 1e-6:
                        continue  # it would read as the neighbour's
                    out_edge = _out_of_board(box)
                    pad_hits = _overlaps(box, pad_boxes[sl])
                    txt_hits = _overlaps(box, placed_text_boxes[sl])
                    slk_hits = _overlaps(box, silk_boxes[sl])
                    dist = math.hypot(wcx - bcx, wcy - bcy)
                    score = (out_edge * 12 + pad_hits * 5 + txt_hits * 4, slk_hits, tier_idx, int(to_next < to_own + 0.1), 0 if wrot == 0.0 else 1, round(dist, 3))
                    if best_score is None or score < best_score:
                        best_score = score
                        best_choice = (wcx, wcy, wrot, try_sz, try_th, box)
                        if score[0] == 0 and score[1] == 0 and tier_idx == 0:
                            break
                if best_score is not None and best_score[0] == 0 and best_score[1] == 0:
                    break

            clean = best_score is not None and best_score[0] == 0 and best_score[1] == 0
            if not clean and not overflow_to_fab and not hide_crowded and lay_node and id(fp) not in stay and not _unseen(ref_prop) and len(sexpr.first(ref_prop, "at") or []) > 2:
                now = _current_box(fp, ref_prop)
                settled = fixed.get(sl, []) + [b for side, b in stay.values() if side == sl]

                def touches(b: tuple[float, float, float, float], texts: list[Any]) -> int:
                    ink = (b[0] + 0.2, b[1] + 0.2, b[2] - 0.2, b[3] - 0.2)  # what is really printed
                    return _out_of_board(b) + _overlaps(ink, pad_boxes[sl]) + _overlaps(ink, silk_boxes[sl]) + _overlaps(ink, texts)
                if best_choice is None or touches(now, settled) <= touches(best_choice[5], placed_text_boxes[sl]):  # moving would not help
                    stay[id(fp)] = (sl, now)
                    placed_text_boxes[sl].append(now)
            if id(fp) not in stay and best_choice is not None and (clean or not overflow_to_fab):
                placed_text_boxes[sl].append(best_choice[5])
            plan.append((fp, ref, ref_prop, lay_node, sl, sz, th, own, bh, bcx, bcy, best_score, best_choice, clean))
        if len(stay) == before_pass:
            break

    for fp, ref, ref_prop, lay_node, sl, sz, th, own, bh, bcx, bcy, best_score, best_choice, clean in plan:
        if id(fp) in good:
            placed_clean += 1
            continue
        fx, fy, frot, fp_lay = _fp_pose(fp)
        if overflow_to_fab and not clean:
            # Over its own body, or above it where the footprint already prints ${REFERENCE} there.
            fab = "F.Fab" if fp_lay == "F.Cu" else "B.Fab"
            twice = any(str(t[2]) == "${REFERENCE}" and str(sexpr.scalar(t, "layer", "")) == fab for t in sexpr.find(fp, "fp_text") if len(t) > 2)
            best_choice = (bcx, bcy - (bh + sz if twice else 0.0), 0.0, sz, th, own)
        elif best_choice is None or id(fp) in stay:
            if hide_crowded:
                ref_prop[:] = [c for c in ref_prop if not (isinstance(c, list) and c and c[0] == "hide")] + [[Sym("hide"), Sym("yes")]]
                hidden += 1
            else:
                kept.append(ref)
            continue
        assert best_choice is not None
        wcx, wcy, wrot, chosen_sz, chosen_th, _ = best_choice

        # Update font size & thickness (preserve mirror justify on B.SilkS)
        eff = sexpr.first(ref_prop, "effects")
        if eff is None:
            eff = [Sym("effects"), [Sym("font"), [Sym("size"), chosen_sz, chosen_sz], [Sym("thickness"), chosen_th]]]
            if fp_lay == "B.Cu":
                eff.append([Sym("justify"), Sym("mirror")])
            ref_prop.append(eff)
        else:
            font = sexpr.first(eff, "font")
            if font is None:
                font = [Sym("font"), [Sym("size"), chosen_sz, chosen_sz], [Sym("thickness"), chosen_th]]
                eff.insert(1, font)
            else:
                szn = sexpr.first(font, "size")
                if szn and len(szn) >= 3:
                    szn[1], szn[2] = round(chosen_sz, 3), round(chosen_sz, 3)
                else:
                    font.append([Sym("size"), round(chosen_sz, 3), round(chosen_sz, 3)])
                thn = sexpr.first(font, "thickness")
                if thn and len(thn) >= 2:
                    thn[1] = round(chosen_th, 3)
                else:
                    font.append([Sym("thickness"), round(chosen_th, 3)])

        # Clear any existing hide flag first
        ref_prop[:] = [c for c in ref_prop if not (isinstance(c, list) and c and c[0] == "hide")]
        eff[:] = [c for c in eff if not (isinstance(c, list) and c and c[0] == "hide") and c != Sym("hide")]

        if hide_crowded and not overflow_to_fab and best_score is not None and best_score[0] > 0:
            ref_prop.append([Sym("hide"), Sym("yes")])
            hidden += 1
            continue

        # Convert world (wcx, wcy) back to footprint-local offset.
        # KiCad stores property (at lx ly) in board-view frame for BOTH F.Cu and B.Cu footprints (no lx flip!).
        dx_w, dy_w = wcx - fx, wcy - fy
        rad = math.radians(frot)
        ca, sa = math.cos(rad), math.sin(rad)
        lx = dx_w * ca - dy_w * sa
        ly_l = dx_w * sa + dy_w * ca
        at_n = sexpr.first(ref_prop, "at")
        new_at = [Sym("at"), round(lx, 3), round(ly_l, 3), round(wrot % 360.0, 1)]
        if at_n is not None:
            at_n[:] = new_at
        else:
            ref_prop.insert(3, new_at)

        on = (sl if clean or not overflow_to_fab else fab)
        if lay_node:
            lay_node[1] = on
        elif on != sl:
            ref_prop.insert(4, [Sym("layer"), on])
        if on != sl:
            to_fab.append(ref)
            continue
        if clean:
            placed_clean += 1
        else:
            crowded.append(ref)

    return {
        "placed_clean": placed_clean,
        "best_effort": len(crowded),
        "crowded": crowded,
        "kept": kept,
        "moved_to_fab": to_fab,
        "hidden": hidden,
        "board_text_moved": board_text_moved,
    }


def _prune_dangling_stubs(
    ast: list[Any],
    layers: list[str] | None = None,
    nets: list[str] | None = None,
) -> dict[str, Any]:
    """Graph-walk copper segments per (layer, net) and remove dead-end dangling stubs (`track_dangling`)."""
    lay_filter = {norm_layer(l) for l in layers} if layers else None
    ids = board.net_ids(ast)
    net_filter = {board.resolve(set(ids.values()), n) for n in nets} if nets is not None else None

    copper = board.copper_layers(ast)
    # Build pad & via terminal lookups
    tht_pts: dict[str, list[tuple[float, float, float]]] = defaultdict(list)
    layer_pad_pts: dict[tuple[str, str], list[tuple[float, float, float, float]]] = defaultdict(list)
    for fp in sexpr.find(ast, "footprint"):
        _, _, frot, flay = _fp_pose(fp)
        for pad in sexpr.find(fp, "pad"):
            pnet = board.net_name(pad, ids)
            if not pnet:
                continue
            px, py = _pad_world_pos(fp, pad)
            sz = sexpr.first(pad, "size")
            sw = sexpr.as_float(sz[1]) if sz and len(sz) >= 3 else 0.4
            sh = sexpr.as_float(sz[2]) if sz and len(sz) >= 3 else 0.4
            pat = sexpr.first(pad, "at")
            prot = sexpr.as_float(pat[3]) if pat and len(pat) > 3 else frot
            if abs(prot % 180.0 - 90.0) < 30.0:
                sw, sh = sh, sw
            ptype = str(pad[2]) if len(pad) > 2 else "smd"
            pl = board.layers_of(pad, copper, [flay])
            if ptype in ("thru_hole", "np_thru_hole") or "*.Cu" in pl:
                tht_pts[pnet].append((px, py, max(sw, sh) / 2.0 + 0.08))
            else:
                for ly in pl:
                    if ly.endswith(".Cu"):
                        layer_pad_pts[(ly, pnet)].append((px, py, sw / 2.0 + 0.08, sh / 2.0 + 0.08))

    for v in sexpr.find(ast, "via"):
        vnet = board.net_name(v, ids)
        at = sexpr.first(v, "at")
        if vnet and at and len(at) >= 3:
            vr = sexpr.as_float(sexpr.scalar(v, "size", 0.45)) / 2.0 + 0.08
            tht_pts[vnet].append((sexpr.as_float(at[1]), sexpr.as_float(at[2]), vr))

    # Zones per (layer, net): avoid pruning stubs terminating inside same-net copper pour
    zone_polys: dict[tuple[str, str], list[list[tuple[float, float]]]] = defaultdict(list)
    for z in sexpr.find(ast, "zone"):
        if sexpr.first(z, "keepout") is not None:
            continue
        znet = board.net_name(z, ids)
        if not znet:
            continue
        z_lays = board.layers_of(z, copper)
        poly_n = sexpr.first(z, "polygon")
        pts_n = sexpr.first(poly_n, "pts") if poly_n else None
        if not pts_n:
            continue
        poly = [(sexpr.as_float(xy[1]), sexpr.as_float(xy[2])) for xy in sexpr.find(pts_n, "xy") if len(xy) >= 3]
        if len(poly) >= 3:
            for zl in z_lays:
                zone_polys[(zl, znet)].append(poly)

    def _pt_key(x: float, y: float) -> tuple[float, float]:
        return (round(x, 2), round(y, 2))

    def _is_terminal(x: float, y: float, layer: str, net: str) -> bool:
        for tx, ty, tr in tht_pts.get(net, ()):
            if abs(x - tx) <= tr and abs(y - ty) <= tr and math.hypot(x - tx, y - ty) <= tr:
                return True
        for px, py, rx, ry in layer_pad_pts.get((layer, net), ()):
            if abs(x - px) <= rx and abs(y - py) <= ry:
                return True
        for poly in zone_polys.get((layer, net), ()):
            if _point_in_poly(x, y, poly):
                return True
        return False

    # Collect segments indexed by AST position (with width so copper-touch checks match KiCad DRC)
    segs: list[tuple[int, str, str, tuple[float, float], tuple[float, float], float, float]] = []
    for idx, node in enumerate(ast):
        if not (isinstance(node, list) and node and node[0] == "segment"):
            continue
        if str(sexpr.scalar(node, "locked", "no")) == "yes":
            continue
        ly = str(sexpr.scalar(node, "layer", ""))
        net = board.net_name(node, ids)
        if lay_filter is not None and ly not in lay_filter:
            continue
        if net_filter is not None and net not in net_filter:
            continue
        st, en = sexpr.first(node, "start"), sexpr.first(node, "end")
        if not st or not en or len(st) < 3 or len(en) < 3:
            continue
        a = (sexpr.as_float(st[1]), sexpr.as_float(st[2]))
        b = (sexpr.as_float(en[1]), sexpr.as_float(en[2]))
        w = sexpr.as_float(sexpr.scalar(node, "width", 0.15))
        segs.append((idx, ly, net, a, b, math.hypot(b[0] - a[0], b[1] - a[1]), w))

    # Group by (layer, net) and iteratively peel truly dangling leaves (matching KiCad DRC copper touch)
    by_ln: dict[tuple[str, str], list[int]] = defaultdict(list)
    for s_i, (_, ly, net, _, _, _, _) in enumerate(segs):
        by_ln[(ly, net)].append(s_i)

    remove_ast_idxs: set[int] = set()
    trimmed_count = 0
    pruned_nets: list[str] = []

    for (ly, net), s_indices in by_ln.items():
        active = set(s_indices)
        # Mutable endpoints per segment index in this group
        cur_pts: dict[int, tuple[tuple[float, float], tuple[float, float]]] = {si: (segs[si][3], segs[si][4]) for si in active}
        for si in list(active):
            if segs[si][5] < 0.005:
                active.remove(si)
                remove_ast_idxs.add(segs[si][0])
        changed = True
        while changed:
            changed = False
            for si in list(active):
                ast_i, _, _, _, _, _, w = segs[si]
                a, b = cur_pts[si]
                for end_i, (pt, other) in enumerate(((a, b), (b, a))):
                    if _is_terminal(pt[0], pt[1], ly, net):
                        continue
                    touches_other = False
                    for osi in active:
                        if osi == si:
                            continue
                        oa, ob = cur_pts[osi]
                        ow = segs[osi][6]
                        if _pt_seg_dist(pt[0], pt[1], oa[0], oa[1], ob[0], ob[1]) <= (w + ow) * 0.5 + 0.015:
                            touches_other = True
                            break
                    if not touches_other:
                        # Before deleting, check if another segment or pad/via taps the INTERIOR of `pt -> other`!
                        # If so, trim the dangling tail back to the tap closest to `pt` instead of severing the net!
                        dx, dy = other[0] - pt[0], other[1] - pt[1]
                        l2 = dx * dx + dy * dy
                        best_t: float | None = None
                        if l2 > 1e-6:
                            for osi in active:
                                if osi == si:
                                    continue
                                oa, ob = cur_pts[osi]
                                ow = segs[osi][6]
                                lim = (w + ow) * 0.5 + 0.02
                                for opt in (oa, ob):
                                    if _pt_seg_dist(opt[0], opt[1], pt[0], pt[1], other[0], other[1]) <= lim:
                                        t = ((opt[0] - pt[0]) * dx + (opt[1] - pt[1]) * dy) / l2
                                        if 0.01 < t < 0.99:
                                            if best_t is None or t < best_t:
                                                best_t = t
                            for tx, ty, tr in tht_pts.get(net, ()):
                                if _pt_seg_dist(tx, ty, pt[0], pt[1], other[0], other[1]) <= tr + w * 0.5:
                                    t = ((tx - pt[0]) * dx + (ty - pt[1]) * dy) / l2
                                    if 0.01 < t < 0.99:
                                        if best_t is None or t < best_t:
                                            best_t = t
                            for px, py, rx, ry in layer_pad_pts.get((ly, net), ()):
                                if _pt_seg_dist(px, py, pt[0], pt[1], other[0], other[1]) <= max(rx, ry) + w * 0.5:
                                    t = ((px - pt[0]) * dx + (py - pt[1]) * dy) / l2
                                    if 0.01 < t < 0.99:
                                        if best_t is None or t < best_t:
                                            best_t = t
                        if best_t is not None:
                            new_pt = (round(pt[0] + dx * best_t, 4), round(pt[1] + dy * best_t, 4))
                            if end_i == 0:
                                cur_pts[si] = (new_pt, other)
                            else:
                                cur_pts[si] = (other, new_pt)
                            st_n = sexpr.first(ast[ast_i], "start")
                            en_n = sexpr.first(ast[ast_i], "end")
                            if st_n and en_n:
                                st_n[1], st_n[2] = cur_pts[si][0][0], cur_pts[si][0][1]
                                en_n[1], en_n[2] = cur_pts[si][1][0], cur_pts[si][1][1]
                            trimmed_count += 1
                            pruned_nets.append(f"{net}@{ly}")
                            changed = True
                            break
                        else:
                            active.remove(si)
                            remove_ast_idxs.add(ast_i)
                            pruned_nets.append(f"{net}@{ly}")
                            changed = True
                            break

    if remove_ast_idxs:
        ast[:] = [node for idx, node in enumerate(ast) if idx not in remove_ast_idxs]

    return {
        "stubs_pruned": len(remove_ast_idxs) + trimmed_count,
        "stubs_trimmed": trimmed_count,
        "pruned_nets": sorted(set(pruned_nets))[:20],
    }


def _dedup_and_merge_segments(
    ast: list[Any],
    layers: list[str] | None = None,
    nets: list[str] | None = None,
) -> int:
    """Remove duplicate segments and shorter collinear segments wholly covered by another segment on same (layer, net)."""
    lay_filter = {norm_layer(l) for l in layers} if layers else None
    ids = board.net_ids(ast)
    net_filter = {board.resolve(set(ids.values()), n) for n in nets} if nets is not None else None
    by_ln: dict[tuple[str, str], list[tuple[int, float, float, float, float, float, float]]] = defaultdict(list)
    for idx, node in enumerate(ast):
        if not (isinstance(node, list) and node and node[0] == "segment"):
            continue
        if str(sexpr.scalar(node, "locked", "no")) == "yes":
            continue
        ly = str(sexpr.scalar(node, "layer", ""))
        net = board.net_name(node, ids)
        if lay_filter is not None and ly not in lay_filter:
            continue
        if net_filter is not None and net not in net_filter:
            continue
        st, en = sexpr.first(node, "start"), sexpr.first(node, "end")
        if not st or not en or len(st) < 3 or len(en) < 3:
            continue
        x1, y1, x2, y2 = sexpr.as_float(st[1]), sexpr.as_float(st[2]), sexpr.as_float(en[1]), sexpr.as_float(en[2])
        w = sexpr.as_float(sexpr.scalar(node, "width", 0.15))
        slen = math.hypot(x2 - x1, y2 - y1)
        by_ln[(ly, net)].append((idx, x1, y1, x2, y2, w, slen))

    remove_idxs: set[int] = set()
    for items in by_ln.values():
        # Sort longest first so shorter covered segments are dropped cleanly
        items.sort(key=lambda t: (-t[6], -t[5], t[0]))
        kept: list[tuple[int, float, float, float, float, float, float]] = []
        for rec in items:
            idx, x1, y1, x2, y2, w, slen = rec
            if slen < 0.005:
                remove_idxs.add(idx)
                continue
            covered = False
            for _, kx1, ky1, kx2, ky2, kw, klen in kept:
                if kw + 1e-4 < w:
                    continue
                if _pt_seg_dist(x1, y1, kx1, ky1, kx2, ky2) <= 0.015 and _pt_seg_dist(x2, y2, kx1, ky1, kx2, ky2) <= 0.015:
                    covered = True
                    break
            if covered:
                remove_idxs.add(idx)
            else:
                kept.append(rec)

    if remove_idxs:
        ast[:] = [node for idx, node in enumerate(ast) if idx not in remove_idxs]
    return len(remove_idxs)


def _stagger_vias(ast, offset_mm=0.4, clearance_mm=0.15, min_run=6, nets=None):
    """Offset alternate vias in tight rows while retaining their copper contacts."""
    from shapely import Point
    if offset_mm <= 0 or min_run < 3:
        raise ValueError("Use positive offset_mm and min_run >= 3")
    ids = board.net_ids(ast)
    sp = _SpatialIndex(ast)
    rows = defaultdict(list)
    for via in sexpr.find(ast, "via"):
        at = sexpr.first(via, "at")
        point = tuple(map(float, at[1:3]))
        for axis in (0, 1):
            rows[axis, round(point[axis], 1)].append((point, via))
    moved = set()
    for (axis, _), row in rows.items():
        if len(row) < min_run:
            continue
        row.sort(key=lambda v: v[0][1-axis])
        runs = [[]]
        for item in row:
            if runs[-1] and math.dist(item[0], runs[-1][-1][0]) > 1.2:
                runs.append([])
            runs[-1].append(item)
        for run in runs:
            if len(run) < min_run:
                continue
            for pos, via in run[1::2]:
                net = board.net_name(via, ids)
                if id(via) in moved or not net or (nets and net not in nets):
                    continue
                if str(sexpr.scalar(via, "locked", "no")) == "yes":
                    continue
                size, drill = float(sexpr.scalar(via, "size", 0.45)), float(sexpr.scalar(via, "drill", 0.2))
                if any(n == net and abs(pos[0]-x) <= rx+size/2 and abs(pos[1]-y) <= ry+size/2
                       for x, y, rx, ry, n, *_ in sp.pads):
                    continue
                contacts = [(ly, 2*hw) for x, y, u, v, hw, ly, n in sp.segs
                            if n == net and _pt_seg_dist(*pos, x, y, u, v) <= size/2+hw]
                fills = [shape for group in sp.fills.values() for name, shape, _ in group
                         if name == net and shape.dwithin(Point(pos), size/2)]
                old = (pos[0], pos[1], size/2, drill/2, net)
                sp.vias.remove(old)
                for sign in (1, -1):
                    dest = list(pos)
                    dest[axis] = round(dest[axis]+sign*offset_mm, 4)
                    if not sp.is_via_clear(*dest, size, drill, net, clr=clearance_mm):
                        continue
                    if not all(shape.covers(Point(dest)) for shape in fills):
                        continue
                    if not all(sp.is_seg_clear(*pos, *dest, w, ly, net, clr=clearance_mm) for ly, w in contacts):
                        continue
                    sexpr.first(via, "at")[1:3] = dest
                    sp.add_via(*dest, size, drill, net)
                    for ly in {layer for layer, _ in contacts}:
                        if any(n == net and l == ly and _pt_seg_dist(*dest, x, y, u, v) < 1e-5
                               for x, y, u, v, _, l, n in sp.segs):
                            continue
                        w = max(width for layer, width in contacts if layer == ly)
                        ast.append(_make_segment(net, pos, dest, w, ly))
                        sp.add_seg(*pos, *dest, w, ly, net)
                    moved.add(id(via))
                    break
                else:
                    sp.vias.append(old)
    return len(moved)


def _prune_dangling_vias(ast: list[Any], nets: list[str] | None = None) -> int:
    """Remove orphan vias that connect copper on fewer than 2 copper layers (KiCad DRC `via_dangling`)."""
    ids = board.net_ids(ast)
    net_filter = {board.resolve(set(ids.values()), n) for n in nets} if nets is not None else None
    copper = board.copper_layers(ast)
    # Collect segments, pads, and copper zones per net
    segs_by_net: dict[str, list[tuple[str, float, float, float, float, float]]] = defaultdict(list)
    for s in sexpr.find(ast, "segment"):
        net = board.net_name(s, ids)
        if not net:
            continue
        st, en = sexpr.first(s, "start"), sexpr.first(s, "end")
        if st and en and len(st) >= 3 and len(en) >= 3:
            w = sexpr.as_float(sexpr.scalar(s, "width", 0.15))
            segs_by_net[net].append((str(sexpr.scalar(s, "layer", "")), sexpr.as_float(st[1]), sexpr.as_float(st[2]), sexpr.as_float(en[1]), sexpr.as_float(en[2]), w))

    pads_by_net: dict[str, list[tuple[set[str], float, float, float, float]]] = defaultdict(list)
    for fp in sexpr.find(ast, "footprint"):
        _, _, frot, flay = _fp_pose(fp)
        for p in sexpr.find(fp, "pad"):
            net = board.net_name(p, ids)
            if not net:
                continue
            px, py = _pad_world_pos(fp, p)
            sz = sexpr.first(p, "size")
            sw = sexpr.as_float(sz[1]) if sz and len(sz) >= 3 else 0.4
            sh = sexpr.as_float(sz[2]) if sz and len(sz) >= 3 else 0.4
            pat = sexpr.first(p, "at")
            prot = sexpr.as_float(pat[3]) if pat and len(pat) > 3 else frot
            ca, sa = abs(math.cos(math.radians(prot))), abs(math.sin(math.radians(prot)))
            sw, sh = sw*ca + sh*sa, sw*sa + sh*ca
            lays = board.layers_of(p, copper, [flay])
            if str(p[2] if len(p) > 2 else "") in ("thru_hole", "np_thru_hole") or "*.Cu" in lays:
                lays.update(copper)
            pads_by_net[net].append((lays, px, py, sw / 2.0, sh / 2.0))

    zones_by_net: dict[str, list[tuple[set[str], list[tuple[float, float]]]]] = defaultdict(list)
    for z in sexpr.find(ast, "zone"):
        if sexpr.first(z, "keepout") is not None:
            continue
        znet = board.net_name(z, ids)
        if not znet:
            continue
        zlays = board.layers_of(z, copper)
        for poly_n in sexpr.find(z, "polygon") or sexpr.find(z, "filled_polygon"):
            pts_n = sexpr.first(poly_n, "pts") or []
            poly = [(float(xy[1]), float(xy[2])) for xy in sexpr.find(pts_n, "xy")]
            if len(poly) >= 3:
                zones_by_net[znet].append((board.layers_of(poly_n, copper, zlays), poly))

    remove_idxs: set[int] = set()
    for idx, node in enumerate(ast):
        if not (isinstance(node, list) and node and node[0] == "via"):
            continue
        net = board.net_name(node, ids)
        if net_filter is not None and net not in net_filter:
            continue
        # Never prune GND/power stitching vias that connect plane zones across layers
        at = sexpr.first(node, "at")
        if not at or len(at) < 3:
            continue
        vx, vy = sexpr.as_float(at[1]), sexpr.as_float(at[2])
        vr = sexpr.as_float(sexpr.scalar(node, "size", 0.45)) / 2.0
        touched_layers: set[str] = set()
        for ly, x1, y1, x2, y2, w in segs_by_net.get(net, ()):
            if _pt_seg_dist(vx, vy, x1, y1, x2, y2) <= vr + w / 2.0 + 0.06:
                touched_layers.add(ly)
        for lays, px, py, rx, ry in pads_by_net.get(net, ()):
            if abs(vx - px) <= rx + vr + 0.06 and abs(vy - py) <= ry + vr + 0.06:
                touched_layers.update(l for l in lays if l.endswith(".Cu"))
        for zlays, poly in zones_by_net.get(net, ()):
            if _point_in_poly(vx, vy, poly) or any(_pt_seg_dist(vx, vy, *a, *b) <= vr for a, b in zip(poly, poly[1:] + poly[:1])):
                touched_layers.update(l for l in zlays if l.endswith(".Cu"))
        if len(touched_layers) < 2 and net and str(sexpr.scalar(node, "locked", "no")) != "yes":
            remove_idxs.add(idx)

    if remove_idxs:
        ast[:] = [node for idx, node in enumerate(ast) if idx not in remove_idxs]
    return len(remove_idxs)


def _fix_non_45_segments(
    ast: list[Any],
    spatial: _SpatialIndex,
    clearance_mm: float = 0.135,
    layers: list[str] | None = None,
    nets: list[str] | None = None,
) -> int:
    """Replace off-45-degree segments with exact 45-degree 2-segment doglegs verified clear via `_SpatialIndex`."""
    lay_filter = {norm_layer(l) for l in layers} if layers else None
    ids = board.net_ids(ast)
    net_filter = {board.resolve(set(ids.values()), n) for n in nets} if nets is not None else None
    remove_idxs: set[int] = set()
    new_nodes: list[list[Any]] = []
    fixed = 0
    for idx, node in enumerate(ast):
        if not (isinstance(node, list) and node and node[0] == "segment"):
            continue
        if str(sexpr.scalar(node, "locked", "no")) == "yes":
            continue
        ly = str(sexpr.scalar(node, "layer", ""))
        net = board.net_name(node, ids)
        if lay_filter is not None and ly not in lay_filter:
            continue
        if net_filter is not None and net not in net_filter:
            continue
        st, en = sexpr.first(node, "start"), sexpr.first(node, "end")
        if not st or not en or len(st) < 3 or len(en) < 3:
            continue
        a = (sexpr.as_float(st[1]), sexpr.as_float(st[2]))
        b = (sexpr.as_float(en[1]), sexpr.as_float(en[2]))
        dx, dy = b[0] - a[0], b[1] - a[1]
        if math.hypot(dx, dy) < 1e-3:
            continue
        if abs(dx) < 4e-3 or abs(dy) < 4e-3 or abs(abs(dx) - abs(dy)) < 4e-3:
            continue
        w = sexpr.as_float(sexpr.scalar(node, "width", 0.15))
        # A dogleg must not detach a via, pad or branch along the original trace.
        def tapped(x, y, radius):
            return (min(math.dist((x, y), p) for p in (a, b)) > 0.001
                    and _pt_seg_dist(x, y, *a, *b) <= radius + w/2)
        if (any(tapped(x, y, r) for x, y, r, _, n in spatial.vias if n == net)
                or any(tapped(x, y, max(rx, ry)) for x, y, rx, ry, n, _ in spatial.pads_by_layer[ly] if n == net)
                or any(tapped(x, y, hw) for x1, y1, x2, y2, hw, l, n in spatial.segs
                       if n == net and l == ly for x, y in ((x1, y1), (x2, y2)))):
            continue
        for first_mode in ("diag", "straight"):
            cand = dogleg(a, b, first=first_mode)
            if len(cand) >= 2 and all(
                spatial.is_seg_clear(p[0], p[1], q[0], q[1], w, ly, net, clr=clearance_mm)
                for p, q in zip(cand, cand[1:])
                if math.hypot(q[0] - p[0], q[1] - p[1]) > 1e-4
            ):
                remove_idxs.add(idx)
                for p, q in zip(cand, cand[1:]):
                    if math.hypot(q[0] - p[0], q[1] - p[1]) > 1e-4:
                        new_nodes.append(_make_segment(net, p, q, w, ly))
                        spatial.add_seg(p[0], p[1], q[0], q[1], w, ly, net)
                fixed += 1
                break
    if remove_idxs:
        ast[:] = [node for idx, node in enumerate(ast) if idx not in remove_idxs]
        ast.extend(new_nodes)
    return fixed


def _protected_net(net: str) -> bool:
    u = net.upper().lstrip("/")
    return (not u or _is_high_speed_net(net) or _is_isolation_net(net) or
            bool(re.search(r"HV|BUS|VBAT|[0-9]+V|ISO|SW|PHASE|GND|VCC|VDD|VSS|VIN|VOUT|PWR|POWER|VREF|VCAP|GATE|^G[HL][ABC]|^S[PNHL][ABC]|^DP$|^DM$|^CAN[HL]|^NEUTRAL|^MAINS|^[+-]", u)))


def _min_text(path: Path) -> float:
    """The smallest silkscreen text the project's own rules allow."""
    pro = path.with_suffix(".kicad_pro")
    data = json.loads(pro.read_text(encoding="utf-8")) if pro.exists() else {}
    return float(data.get("board", {}).get("design_settings", {}).get("rules", {}).get("min_text_height") or 0)


def _class_constraints(path: Path, ast):
    pro = path.with_suffix(".kicad_pro")
    data = json.loads(pro.read_text()) if pro.exists() else {}
    ns = data.get("net_settings", {})
    custom = {n for n, cls in (ns.get("netclass_assignments") or {}).items() if cls != "Default"}
    names = board.all_names(ast)
    for entry in ns.get("netclass_patterns") or []:
        if entry.get("netclass") != "Default":
            pattern = entry["pattern"]
            for n in names:
                if fnmatch.fnmatchcase(n.lstrip("/"), pattern.lstrip("/")):
                    custom.add(n)
                try:
                    if re.fullmatch(pattern, n) or re.fullmatch(pattern, n.lstrip("/")):
                        custom.add(n)
                except re.error:
                    pass  # glob-only pattern
    for cls in ns.get("classes", []):
        if cls.get("name") != "Default":
            custom.update(cls.get("nets") or [])
    clearance = data.get("board", {}).get("design_settings", {}).get("rules", {}).get("min_clearance", 0)
    limits = [clearance] + [c.get("clearance") or 0 for c in ns.get("classes", [])]
    dru = path.with_suffix(".kicad_dru")
    if dru.exists():
        # Conditions may select either side of a pair. Apply the largest
        # absolute minimum everywhere, and freeze for unevaluable rules.
        text = re.sub(r"(?m)^\s*#.*$", "", dru.read_text())
        rules = sexpr.parse("(rules\n" + text + "\n)")
        for rule in sexpr.find(rules, "rule"):
            for constraint in sexpr.find(rule, "constraint"):
                if constraint[1] not in ("clearance", "physical_clearance", "hole_clearance"):
                    custom.update(names)
                    continue
                value = sexpr.first(constraint, "min") or []
                match = re.fullmatch(r"(\d*\.?\d+)(mm|mil|in)", "".join(map(str, value[1:])), re.I)
                if match:
                    limits.append(float(match[1]) * {"mm": 1, "mil": 0.0254, "in": 25.4}[match[2].lower()])
                else:
                    custom.update(names)
    return {board.resolve(names, n) for n in custom}, max(limits)


def _routing_protected(ast):
    """Protect tuned copper before any pruning, shortening or compaction."""
    from shapely import MultiLineString, get_parts, line_merge

    ids, names = board.net_ids(ast), board.all_names(ast)
    protected = {n for n in names if _protected_net(n)}
    protected.update(n for pair in board.pairs(names) for n in pair)
    protected.update(board.net_name(z, ids) for z in sexpr.find(ast, "zone") if not sexpr.first(z, "keepout"))
    for fp in sexpr.find(ast, "footprint"):
        for pad in sexpr.find(fp, "pad"):
            if (
                pad[3] == "custom"
                or sexpr.first(pad, "offset")
                or sexpr.first(sexpr.first(pad, "drill") or [], "offset")
            ):
                protected.add(board.net_name(pad, ids))
    chains = defaultdict(list)
    for s in board.tracks(ast):
        name = board.net_name(s, ids)
        if s[0] == "arc" or sexpr.scalar(s, "locked") == "yes":
            protected.add(name)
        elif name not in protected:
            chains[name, sexpr.scalar(s, "layer")].append((board.xy(s, "start"), board.xy(s, "end")))
    for (name, _), edges in chains.items():
        if name in protected or len(edges) < 3:
            continue
        # Opposing legs of a trombone can be separated by a straight
        # cap or by a cap with two 45-degree chamfers.
        for chain in get_parts(line_merge(MultiLineString(edges))):
            pts = list(chain.coords)
            directions = [math.atan2(y2 - y1, x2 - x1) for (x1, y1), (x2, y2) in zip(pts, pts[1:])]
            opposing = any(
                math.cos(a - b) < -0.99 for i, a in enumerate(directions) for b in directions[i + 2 : i + 6]
            )
            # add_trombone_meander also emits flat-topped trapezoids with
            # 45-degree ramps. Distinguish those from a monotone staircase.
            trapezoid = any(
                math.cos(a - c) > 0.999
                and math.cos(c - e) > 0.999
                and abs(math.cos(b - d)) < 0.01
                and math.cos(b + d - 2 * c) > 0.999
                for a, b, c, d, e in zip(
                    directions, directions[1:], directions[2:], directions[3:], directions[4:]
                )
            )
            if opposing or trapezoid:
                protected.add(name)
                break
    return protected


def _compact_parallel_bundles(
    ast: list[Any],
    target_pitch_mm: float = 0.30,
    max_gap_mm: float = 2.40,
    min_trunk_mm: float = 5.0,
    clearance_mm: float = 0.14,
    layers: list[str] | None = None,
    nets: list[str] | None = None,
    protected_nets: set[str] | None = None,
) -> dict[str, Any]:
    """Parallel bus compaction: pack unevenly spaced same-direction trunks
    into tight, uniform-pitch ribbons with bilateral 45-degree fan-in and fan-out.

    Uses simultaneous atomic multi-track compaction with multi-anchor corridor search so an
    entire ribbon slides cleanly around mid-corridor vias without stalling on its own old tracks,
    preserving exact pad/via endpoints, >=135-deg geometry, and DRC clearance via `_SpatialIndex`.
    """
    lay_filter = {norm_layer(l) for l in layers} if layers else {"B.Cu", "In2.Cu", "F.Cu"}
    ids = board.net_ids(ast)
    net_filter = {board.resolve(set(ids.values()), n) for n in nets} if nets is not None else None
    protected = _routing_protected(ast) if protected_nets is None else protected_nets
    total_moved = 0
    bundles_compacted = 0

    for _pass in range(4):
        sp = _SpatialIndex(ast)
        sp.guard = protected
        pinned: dict[tuple[str, str], list[tuple[float, float, float, float]]] = defaultdict(list)
        tht_pin: dict[str, list[tuple[float, float, float]]] = defaultdict(list)
        for px, py, rx, ry, pnet, pl, is_tht, _, _, _ in sp.pads:
            if not pnet:
                continue
            if is_tht:
                tht_pin[pnet].append((px, py, max(rx, ry) + 0.06))
            else:
                for ly in pl:
                    if ly.endswith(".Cu"):
                        pinned[(ly, pnet)].append((px, py, rx + 0.06, ry + 0.06))
        for vx, vy, vr, _, vnet in sp.vias:
            if vnet:
                tht_pin[vnet].append((vx, vy, vr + 0.06))

        def _is_pinned(pt: tuple[float, float], ly: str, net: str, hw: float = 0.08) -> bool:
            for px, py, r in tht_pin.get(net, ()):
                if abs(pt[0] - px) <= r + hw and abs(pt[1] - py) <= r + hw and math.hypot(pt[0] - px, pt[1] - py) <= r + hw:
                    return True
            for px, py, rx, ry in pinned.get((ly, net), ()):
                if abs(pt[0] - px) <= rx + hw and abs(pt[1] - py) <= ry + hw:
                    return True
            return False

        segs_info: dict[int, tuple[str, str, float, tuple[float, float], tuple[float, float]]] = {}
        by_ln: dict[tuple[str, str], list[int]] = defaultdict(list)
        adj: dict[tuple[str, str, tuple[float, float]], list[int]] = defaultdict(list)
        for idx, node in enumerate(ast):
            if not (isinstance(node, list) and node and node[0] == "segment"):
                continue
            ly = str(sexpr.scalar(node, "layer", ""))
            net = board.net_name(node, ids)
            w = round(sexpr.as_float(sexpr.scalar(node, "width", 0.15)), 4)
            st, en = sexpr.first(node, "start"), sexpr.first(node, "end")
            if not st or not en or len(st) < 3 or len(en) < 3:
                continue
            a = (round(sexpr.as_float(st[1]), 4), round(sexpr.as_float(st[2]), 4))
            b = (round(sexpr.as_float(en[1]), 4), round(sexpr.as_float(en[2]), 4))
            segs_info[idx] = (ly, net, w, a, b)
            by_ln[(ly, net)].append(idx)
            adj[(ly, net, (round(a[0], 3), round(a[1], 3)))].append(idx)
            adj[(ly, net, (round(b[0], 3), round(b[1], 3)))].append(idx)

        def _is_tapped(sidx: int) -> bool:
            ly, net, w, a, b = segs_info[sidx]
            hw = w / 2.0
            for px, py, r in tht_pin.get(net, ()):
                if _pt_seg_dist(px, py, a[0], a[1], b[0], b[1]) <= r + hw:
                    if math.hypot(px - a[0], py - a[1]) > 0.05 and math.hypot(px - b[0], py - b[1]) > 0.05:
                        return True
            for oidx in by_ln[(ly, net)]:
                if oidx == sidx:
                    continue
                _, _, ow, oa, ob = segs_info[oidx]
                lim = (w + ow) * 0.5 + 0.04
                for ep in (oa, ob):
                    if _pt_seg_dist(ep[0], ep[1], a[0], a[1], b[0], b[1]) <= lim:
                        if math.hypot(ep[0] - a[0], ep[1] - a[1]) > 0.04 and math.hypot(ep[0] - b[0], ep[1] - b[1]) > 0.04:
                            return True
            return False

        def _other_end(sidx: int, pt: tuple[float, float]) -> tuple[float, float]:
            _, _, _, a, b = segs_info[sidx]
            return b if math.hypot(a[0] - pt[0], a[1] - pt[1]) < 0.01 else a

        def _plan_shift(
            trunk_idx: int,
            axis: str,
            delta: float,
            ignore_seg_nets: set[str] | None = None,
            check_clear: bool = True,
            extra_in_lo: float = 0.0,
            extra_in_hi: float = 0.0,
        ) -> tuple[dict[int, tuple[tuple[float, float], tuple[float, float]] | None], list[tuple[tuple[float, float], tuple[float, float]]]] | None:
            """Plan shifting `trunk_idx` by `delta` along perpendicular axis.

            Supports both direct full-trunk shift (when clear) AND obstacle-aware inset
            45-degree fan-in / tight-ribbon / 45-degree fan-out when vias/pads sit near the ends.
            """
            ly, net, w, a, b = segs_info[trunk_idx]
            if abs(delta) < 0.02:
                return ({}, [])
            if _is_tapped(trunk_idx):
                return None
            ci = 0 if axis == "V" else 1
            si = 1 if axis == "V" else 0
            abs_d = abs(delta)

            def _mk_pt(c_val: float, s_val: float) -> tuple[float, float]:
                return (round(c_val, 4), round(s_val, 4)) if axis == "V" else (round(s_val, 4), round(c_val, 4))

            new_c = round(a[ci] + delta, 4)

            # Helper: obstacle-aware inset 45-deg fan-in -> ribbon -> 45-deg fan-out inside [s_lo, s_hi]
            def _plan_inset_dogleg() -> tuple[dict[int, tuple[tuple[float, float], tuple[float, float]] | None], list[tuple[tuple[float, float], tuple[float, float]]]] | None:
                # Guard against double-dogleg zig-zags: if either end already connects to a short 45-deg dogleg
                # (< 2.5mm), don't stack another inset dogleg on top of it!
                for ep_chk in (a, b):
                    k_chk = (ly, net, (round(ep_chk[0], 3), round(ep_chk[1], 3)))
                    for ni in adj[k_chk]:
                        if ni == trunk_idx:
                            continue
                        p_o = _other_end(ni, ep_chk)
                        d_c, d_s = p_o[ci] - ep_chk[ci], p_o[si] - ep_chk[si]
                        if _is_45_dir(d_c, d_s) and math.hypot(d_c, d_s) < 2.5:
                            return None
                s_lo, s_hi = (a[si], b[si]) if a[si] < b[si] else (b[si], a[si])
                span_len = s_hi - s_lo
                if span_len < 2.0 * abs_d + 4.0:
                    return None
                # Find any via or pad obstacles close to the target ribbon line `new_c` inside [s_lo, s_hi]
                hw = w * 0.5
                obs_lo_limit = s_lo + 0.35
                obs_hi_limit = s_hi - 0.35
                mid_s = 0.5 * (s_lo + s_hi)
                for vx, vy, vr, _, vnet in sp.vias:
                    if vnet == net:
                        continue
                    vc = vx if axis == "V" else vy
                    vs = vy if axis == "V" else vx
                    lim = vr + hw + clearance_mm + 0.04
                    if abs(vc - new_c) < lim and (s_lo - lim) <= vs <= (s_hi + lim):
                        if vs <= mid_s:
                            obs_lo_limit = max(obs_lo_limit, vs + lim)
                        else:
                            obs_hi_limit = min(obs_hi_limit, vs - lim)
                for px, py, rx, ry, pnet, _ in sp.pads_by_layer.get(ly, ()):
                    if pnet == net:
                        continue
                    pc = px if axis == "V" else py
                    ps = py if axis == "V" else px
                    rc = rx if axis == "V" else ry
                    rs = ry if axis == "V" else rx
                    if abs(pc - new_c) < rc + hw + clearance_mm + 0.04 and (s_lo - rs - hw - clearance_mm) <= ps <= (s_hi + rs + hw + clearance_mm):
                        if ps <= mid_s:
                            obs_lo_limit = max(obs_lo_limit, ps + rs + hw + clearance_mm + 0.04)
                        else:
                            obs_hi_limit = min(obs_hi_limit, ps - rs - hw - clearance_mm - 0.04)

                # Try clean fan-in / fan-out positions strictly past end obstacles so neither the ribbon nor
                # the 45-deg fan-in/out sweeps through a via (also try tighter `obs - abs_d` when clear!)
                base_lo = max(s_lo + 0.25, obs_lo_limit) + extra_in_lo
                base_hi = min(s_hi - 0.25, obs_hi_limit) - extra_in_hi
                for pad_lo in (0.0, 0.5, 1.2, 2.2, 3.5):
                    s_t_lo = round(base_lo + pad_lo, 4)
                    s_j_lo = round(s_t_lo + abs_d, 4)
                    if s_j_lo >= base_hi - abs_d - 3.0:
                        break
                    p_lo_start = _mk_pt(a[ci], s_lo)
                    p_lo_turn = _mk_pt(a[ci], s_t_lo)
                    p_lo_join = _mk_pt(new_c, s_j_lo)
                    lo_segs = ([(p_lo_start, p_lo_turn), (p_lo_turn, p_lo_join)] if (s_t_lo - s_lo) > 0.05 else [(p_lo_start, p_lo_join)])
                    if check_clear and not all(
                        sp.is_seg_clear(p[0], p[1], q[0], q[1], w, ly, net, clr=clearance_mm, ignore_seg_nets=ignore_seg_nets)
                        for p, q in lo_segs
                    ):
                        continue
                    for pad_hi in (0.0, 0.5, 1.2, 2.2, 3.5):
                        s_t_hi = round(base_hi - pad_hi, 4)
                        s_j_hi = round(s_t_hi - abs_d, 4)
                        if s_j_hi - s_j_lo < 3.5:
                            break
                        p_hi_join = _mk_pt(new_c, s_j_hi)
                        p_hi_turn = _mk_pt(a[ci], s_t_hi)
                        p_hi_end = _mk_pt(a[ci], s_hi)
                        hi_segs = ([(p_hi_join, p_hi_turn), (p_hi_turn, p_hi_end)] if (s_hi - s_t_hi) > 0.05 else [(p_hi_join, p_hi_end)])
                        ribbon_seg = (p_lo_join, p_hi_join)
                        all_cands = [ribbon_seg] + hi_segs
                        if (not check_clear) or all(
                            sp.is_seg_clear(p[0], p[1], q[0], q[1], w, ly, net, clr=clearance_mm, ignore_seg_nets=ignore_seg_nets)
                            for p, q in all_cands
                        ):
                            return ({trunk_idx: ribbon_seg}, lo_segs + hi_segs)
                return None

            # If explicit stagger was requested, go straight to inset dogleg so adjacent 45-deg fan-ins nest cleanly!
            if extra_in_lo > 0.01 or extra_in_hi > 0.01:
                return _plan_inset_dogleg()

            new_s_ends: list[float] = [a[si], b[si]]
            updates: dict[int, tuple[tuple[float, float], tuple[float, float]] | None] = {}
            extra_segs: list[tuple[tuple[float, float], tuple[float, float]]] = []
            direct_ok = True

            for end_i, ep in enumerate((a, b)):
                other_ep = b if end_i == 0 else a
                sgn_in = 1.0 if other_ep[si] > ep[si] else -1.0
                k = (ly, net, (round(ep[0], 3), round(ep[1], 3)))
                inc = [i for i in adj[k] if i != trunk_idx]

                def _try_dogleg_in(inset_choices: tuple[float, ...]) -> bool:
                    for inset in inset_choices:
                        s_turn = ep[si] + sgn_in * inset
                        s_join = s_turn + sgn_in * abs_d
                        if (other_ep[si] - s_join) * sgn_in < 1.2:
                            continue
                        p_turn = _mk_pt(ep[ci], s_turn)
                        p_join = _mk_pt(new_c, s_join)
                        cands = ([(ep, p_turn), (p_turn, p_join)] if inset > 0.01 else [(ep, p_join)])
                        if (not check_clear) or all(
                            sp.is_seg_clear(p[0], p[1], q[0], q[1], w, ly, net, clr=clearance_mm, ignore_seg_nets=ignore_seg_nets)
                            for p, q in cands
                        ):
                            extra_segs.extend(cands)
                            new_s_ends[end_i] = s_join
                            return True
                    return False

                if _is_pinned(ep, ly, net, w / 2.0):
                    if len(inc) != 0:
                        if not _try_dogleg_in((0.40, 0.80, 1.40, 2.20, 3.20)):
                            direct_ok = False; break
                        continue
                    if not _try_dogleg_in((0.35, 0.25, 0.0, 0.70, 1.40, 2.20)):
                        direct_ok = False; break
                    continue

                if len(inc) != 1:
                    if not _try_dogleg_in((0.30, 0.70, 1.40, 2.20)):
                        direct_ok = False; break
                    continue

                n1_idx = inc[0]
                if n1_idx in updates or _is_tapped(n1_idx):
                    if not _try_dogleg_in((0.30, 0.70, 1.40, 2.20)):
                        direct_ok = False; break
                    continue
                _, _, n1_w, _, _ = segs_info[n1_idx]
                if abs(n1_w - w) > 0.01:
                    if not _try_dogleg_in((0.30, 0.70, 1.40)):
                        direct_ok = False; break
                    continue
                p1 = _other_end(n1_idx, ep)
                dc1, ds1 = p1[ci] - ep[ci], p1[si] - ep[si]

                if abs(ds1) < 5e-3 and abs(dc1) >= 0.05:
                    new_dc1 = p1[ci] - new_c
                    if new_dc1 * dc1 > 0 and abs(new_dc1) >= 0.15:
                        updates[n1_idx] = (_mk_pt(new_c, ep[si]), p1)
                        continue
                    if not _try_dogleg_in((0.35, 0.80, 1.50, 2.50)):
                        direct_ok = False; break
                    continue

                if _is_45_dir(dc1, ds1):
                    k1 = (ly, net, (round(p1[0], 3), round(p1[1], 3)))
                    inc1 = [i for i in adj[k1] if i != n1_idx]
                    shifted_rigid = False
                    if not _is_pinned(p1, ly, net, w / 2.0) and len(inc1) == 1 and inc1[0] not in updates and inc1[0] != trunk_idx and not _is_tapped(inc1[0]):
                        n2_idx = inc1[0]
                        _, _, n2_w, _, _ = segs_info[n2_idx]
                        p2 = _other_end(n2_idx, p1)
                        dc2, ds2 = p2[ci] - p1[ci], p2[si] - p1[si]
                        if abs(n2_w - w) <= 0.01 and abs(ds2) < 5e-3 and abs(dc2) >= 0.05:
                            new_p1_c = p1[ci] + delta
                            new_dc2 = p2[ci] - new_p1_c
                            if new_dc2 * dc2 > 0 and abs(new_dc2) >= 0.18:
                                new_ep = _mk_pt(new_c, ep[si])
                                new_p1 = _mk_pt(new_p1_c, p1[si])
                                updates[n1_idx] = (new_ep, new_p1)
                                updates[n2_idx] = (new_p1, p2)
                                shifted_rigid = True
                    if shifted_rigid:
                        continue

                    if ds1 * sgn_in < 0:
                        new_dc = p1[ci] - new_c
                        if abs(new_dc) < 0.02:
                            if _is_pinned(p1, ly, net, w / 2.0) or len(inc1) == 0:
                                new_s_ends[end_i] = p1[si]
                                updates[n1_idx] = None
                                continue
                        else:
                            p1_angle_ok = True
                            if not _is_pinned(p1, ly, net, w / 2.0) and len(inc1) == 1:
                                p_next = _other_end(inc1[0], p1)
                                new_ep_s_tmp = p1[si] + sgn_in * abs(new_dc)
                                new_ep_tmp = _mk_pt(new_c, new_ep_s_tmp)
                                v1x, v1y = new_ep_tmp[0] - p1[0], new_ep_tmp[1] - p1[1]
                                v2x, v2y = p_next[0] - p1[0], p_next[1] - p1[1]
                                l1, l2 = math.hypot(v1x, v1y), math.hypot(v2x, v2y)
                                if l1 > 1e-6 and l2 > 1e-6:
                                    ang = math.degrees(math.acos(max(-1.0, min(1.0, (v1x * v2x + v1y * v2y) / (l1 * l2)))))
                                    if ang < 130.0:
                                        p1_angle_ok = False
                            if p1_angle_ok:
                                new_ep_s = round(p1[si] + sgn_in * abs(new_dc), 4)
                                if (other_ep[si] - new_ep_s) * sgn_in >= 1.2:
                                    new_ep = _mk_pt(new_c, new_ep_s)
                                    new_s_ends[end_i] = new_ep_s
                                    updates[n1_idx] = (new_ep, p1)
                                    continue

                    if not _try_dogleg_in((0.35, 0.80, 1.50, 2.50)):
                        direct_ok = False; break
                    continue

                if not _try_dogleg_in((0.35, 0.80, 1.50, 2.50)):
                    direct_ok = False; break

            if direct_ok:
                orig_span = b[si] - a[si]
                new_span = new_s_ends[1] - new_s_ends[0]
                if orig_span * new_span > 0 and abs(new_span) >= 1.5:
                    updates[trunk_idx] = (_mk_pt(new_c, new_s_ends[0]), _mk_pt(new_c, new_s_ends[1]))
                    if (not check_clear) or all(
                        sp.is_seg_clear(sv[0][0], sv[0][1], sv[1][0], sv[1][1], w, ly, net, clr=clearance_mm, ignore_seg_nets=ignore_seg_nets)
                        for sv in list(updates.values()) + extra_segs if sv is not None
                    ):
                        return updates, extra_segs

            # Direct full-trunk shift hit an end via/pad obstacle -> automatically inset fan-in/fan-out cleanly!
            return _plan_inset_dogleg()

        moved_this_pass = 0
        locked_segs: set[int] = set()
        remove_segs: set[int] = set()
        new_nodes_pass: list[list[Any]] = []

        def _commit_shift(
            plan_res: tuple[dict[int, tuple[tuple[float, float], tuple[float, float]] | None], list[tuple[tuple[float, float], tuple[float, float]]]],
            tw: float, ly: str, tnet: str,
        ) -> bool:
            upd, extras = plan_res
            if set(upd.keys()) & locked_segs:
                return False
            for ui, seg_val in upd.items():
                if seg_val is None:
                    remove_segs.add(ui)
                    locked_segs.add(ui)
                    continue
                np1, np2 = seg_val
                st_n = sexpr.first(ast[ui], "start")
                en_n = sexpr.first(ast[ui], "end")
                if st_n and en_n:
                    st_n[1], st_n[2] = np1[0], np1[1]
                    en_n[1], en_n[2] = np2[0], np2[1]
                locked_segs.add(ui)
                sp.add_seg(np1[0], np1[1], np2[0], np2[1], tw, ly, tnet)
            for ep1, ep2 in extras:
                new_nodes_pass.append(_make_segment(tnet, ep1, ep2, tw, ly))
                sp.add_seg(ep1[0], ep1[1], ep2[0], ep2[1], tw, ly, tnet)
            return True

        def _try_atomic_ribbon(
            sub: list[tuple[float, float, float, int, str, float]], axis: str, ly: str
        ) -> int:
            """Try packing ALL tracks in `sub` simultaneously onto an exact uniform-pitch ribbon."""
            n = len(sub)
            if n < 2:
                return 0
            # Require unique nets in atomic sub-ribbon so ignore_seg_nets never hides same-net conflicts
            sub_nets = [t[4] for t in sub]
            if len(set(sub_nets)) != n:
                return 0
            # Compute exact uniform offsets
            offsets = [0.0]
            for k in range(1, n):
                p_k = max(target_pitch_mm, (sub[k - 1][5] + sub[k][5]) / 2.0 + clearance_mm + 0.015)
                offsets.append(round(offsets[-1] + p_k, 4))
            ribbon_w = offsets[-1]
            cur_coords = [t[0] for t in sub]
            cur_gaps = [cur_coords[k + 1] - cur_coords[k] for k in range(n - 1)]
            # Already tightly and uniformly packed?
            if all(abs(g - (offsets[k + 1] - offsets[k])) <= 0.04 for k, g in enumerate(cur_gaps)):
                return 0

            # Candidate anchors: left-anchored, right-anchored, center-anchored, plus 0.25mm sweep!
            c_min = cur_coords[0] - 0.50
            c_max = cur_coords[-1] - ribbon_w + 0.50
            cands: list[float] = [
                round(cur_coords[0], 3),
                round(cur_coords[-1] - ribbon_w, 3),
                round((cur_coords[0] + cur_coords[-1] - ribbon_w) * 0.5, 3),
            ]
            # Anchor on each individual track's natural position too
            for k in range(n):
                cands.append(round(cur_coords[k] - offsets[k], 3))
            # Fine sweep across corridor
            step = 0.25
            v = round(c_min, 2)
            while v <= c_max + 1e-6:
                cands.append(round(v, 3))
                v += step
            # Deduplicate and sort by minimal total displacement from current positions!
            uniq_cands = sorted(set(cands), key=lambda cb: sum(abs((cb + offsets[k]) - cur_coords[k]) for k in range(n)))

            sub_net_set = set(sub_nets)
            for cb in uniq_cands:
                # Build each track's plan sequentially with automatic pairwise-conflict stagger so
                # nested 45-deg fan-ins / fan-outs stay strictly parallel and collision-free!
                plans: list[tuple[dict[int, Any], list[Any]]] = []
                moved_ids: set[int] = set()
                placed_polys: list[tuple[str, float, tuple[float, float], tuple[float, float]]] = []
                ok = True
                # Plan in order from smallest |delta| to largest |delta| so outer tracks fan in cleanly around inner tracks!
                order = sorted(range(n), key=lambda k: abs((cb + offsets[k]) - cur_coords[k]))
                plans_by_k: dict[int, tuple[dict[int, Any], list[Any]]] = {}

                def _polys_of(k_i: int, pl_i: tuple[dict[int, Any], list[Any]]) -> list[tuple[str, float, tuple[float, float], tuple[float, float]]]:
                    tnet_i, tw_i = sub[k_i][4], sub[k_i][5]
                    if not pl_i[0] and not pl_i[1]:
                        _, _, _, oa, ob = segs_info[sub[k_i][3]]
                        return [(tnet_i, tw_i, oa, ob)]
                    return [(tnet_i, tw_i, sv[0], sv[1]) for sv in list(pl_i[0].values()) + pl_i[1] if sv is not None]

                for k in order:
                    cur_c, _, _, tidx, tnet, tw = sub[k]
                    if tidx in locked_segs:
                        ok = False
                        break
                    want_c = round(cb + offsets[k], 4)
                    found_pl = None
                    # Try direct / auto-inset first, then stagger fan-in / fan-out slightly if a neighbor's 45-deg diagonal overlaps!
                    for stag in ((0.0, 0.0), (0.6, 0.0), (0.0, 0.6), (0.6, 0.6), (1.3, 0.0), (0.0, 1.3), (1.3, 1.3), (2.2, 2.2), (3.4, 3.4)):
                        pl = _plan_shift(
                            tidx, axis, want_c - cur_c,
                            ignore_seg_nets=sub_net_set, check_clear=True,
                            extra_in_lo=stag[0], extra_in_hi=stag[1],
                        )
                        if pl is None:
                            continue
                        upd, _ = pl
                        if (set(upd.keys()) & locked_segs) or (set(upd.keys()) & moved_ids):
                            continue
                        cand_polys = _polys_of(k, pl)
                        # Check pairwise clearance against ALREADY-PLANNED tracks in this ribbon
                        hit = False
                        for n1, w1, a1, b1 in cand_polys:
                            for n2, w2, a2, b2 in placed_polys:
                                if n1 == n2:
                                    continue
                                if _seg_seg_dist(a1[0], a1[1], b1[0], b1[1], a2[0], a2[1], b2[0], b2[1]) < (w1 + w2) * 0.5 + clearance_mm:
                                    hit = True
                                    break
                            if hit:
                                break
                        if not hit:
                            found_pl = pl
                            moved_ids.update(upd.keys())
                            placed_polys.extend(cand_polys)
                            plans_by_k[k] = pl
                            break
                    if found_pl is None:
                        ok = False
                        break
                if not ok:
                    continue
                plans = [plans_by_k[k] for k in range(n)]
                new_polys = placed_polys
                pair_ok = True

                # Check clearance against UNMOVED segments of other nets in `sub_net_set` on this layer!
                for sn in sub_net_set:
                    for oidx in by_ln[(ly, sn)]:
                        if oidx in moved_ids or oidx in remove_segs:
                            continue
                        _, onet, ow, oa, ob = segs_info[oidx]
                        for n1, w1, a1, b1 in new_polys:
                            if n1 == onet:
                                continue
                            if _seg_seg_dist(a1[0], a1[1], b1[0], b1[1], oa[0], oa[1], ob[0], ob[1]) < (w1 + ow) * 0.5 + clearance_mm:
                                pair_ok = False
                                break
                        if not pair_ok:
                            break
                    if not pair_ok:
                        break
                if not pair_ok:
                    continue

                # Commit ALL N tracks atomically!
                actually_moved = 0
                for k, pl in enumerate(plans):
                    if pl[0] or pl[1]:
                        _commit_shift(pl, sub[k][5], ly, sub[k][4])
                        actually_moved += 1
                return actually_moved
            return 0

        for ly in sorted(lay_filter):
            for axis in ("V", "H"):
                ci = 0 if axis == "V" else 1
                si = 1 if axis == "V" else 0
                trunks: list[tuple[float, float, float, int, str, float]] = []
                for idx, (sly, net, w, a, b) in segs_info.items():
                    if sly != ly or idx in locked_segs or idx in remove_segs:
                        continue
                    if net_filter is not None and net not in net_filter:
                        continue
                    if net in protected or w > 0.22 or str(sexpr.scalar(ast[idx], "locked", "no")) == "yes":
                        continue
                    if abs(b[ci] - a[ci]) < 5e-3 and abs(b[si] - a[si]) >= min_trunk_mm:
                        trunks.append((a[ci], min(a[si], b[si]), max(a[si], b[si]), idx, net, w))
                if len(trunks) < 2:
                    continue
                trunks.sort(key=lambda t: (t[0], t[1]))

                clusters: list[list[tuple[float, float, float, int, str, float]]] = []
                cur_cl = [trunks[0]]
                for tr in trunks[1:]:
                    prev = cur_cl[-1]
                    ov = min(tr[2], max(x[2] for x in cur_cl)) - max(tr[1], min(x[1] for x in cur_cl))
                    if (tr[0] - prev[0]) <= max_gap_mm and ov >= min_trunk_mm * 0.60:
                        cur_cl.append(tr)
                    else:
                        if len(cur_cl) >= 2:
                            clusters.append(cur_cl)
                        cur_cl = [tr]
                if len(cur_cl) >= 2:
                    clusters.append(cur_cl)

                for cl in clusters:
                    # 1. Try Atomic Multi-Track Uniform-Pitch Ribbon Pack (full cluster, then maximal contiguous sub-ribbons)
                    cl_moved = _try_atomic_ribbon(cl, axis, ly)
                    if cl_moved == 0 and len(cl) >= 3:
                        # Try largest contiguous sub-ribbons (e.g. if an outer track or mid-bus via splits it)
                        for sub_len in range(len(cl) - 1, 1, -1):
                            sub_hit = 0
                            for start_i in range(0, len(cl) - sub_len + 1):
                                sub = [t for t in cl[start_i:start_i + sub_len] if t[3] not in locked_segs]
                                if len(sub) == sub_len:
                                    m = _try_atomic_ribbon(sub, axis, ly)
                                    if m > 0:
                                        sub_hit += m
                            if sub_hit > 0:
                                cl_moved += sub_hit
                                break

                    if cl_moved > 0:
                        bundles_compacted += 1
                        moved_this_pass += cl_moved
                        continue

                    # 2. Fallback greedy single-track scrunch toward cluster center
                    mid_i = len(cl) // 2
                    placed_coords: dict[int, float] = {mid_i: cl[mid_i][0]}

                    for k in range(mid_i + 1, len(cl)):
                        prev_c = placed_coords[k - 1]
                        prev_w = cl[k - 1][5]
                        cur_c, _, _, tidx, tnet, tw = cl[k]
                        pitch_k = max(target_pitch_mm, (prev_w + tw) / 2.0 + clearance_mm + 0.015)
                        want_c = round(prev_c + pitch_k, 3)
                        if cur_c - want_c > 0.05 and tidx not in locked_segs:
                            applied = False
                            for frac in (1.0, 0.85, 0.70, 0.55, 0.40, 0.25):
                                try_c = round(cur_c + (want_c - cur_c) * frac, 3)
                                if try_c - prev_c < pitch_k - 0.005:
                                    continue
                                plan_res = _plan_shift(tidx, axis, try_c - cur_c)
                                if plan_res is not None and _commit_shift(plan_res, tw, ly, tnet):
                                    placed_coords[k] = try_c
                                    cl_moved += 1
                                    applied = True
                                    break
                            if not applied:
                                placed_coords[k] = cur_c
                        else:
                            placed_coords[k] = cur_c

                    for k in range(mid_i - 1, -1, -1):
                        next_c = placed_coords[k + 1]
                        next_w = cl[k + 1][5]
                        cur_c, _, _, tidx, tnet, tw = cl[k]
                        pitch_k = max(target_pitch_mm, (next_w + tw) / 2.0 + clearance_mm + 0.015)
                        want_c = round(next_c - pitch_k, 3)
                        if want_c - cur_c > 0.05 and tidx not in locked_segs:
                            applied = False
                            for frac in (1.0, 0.85, 0.70, 0.55, 0.40, 0.25):
                                try_c = round(cur_c + (want_c - cur_c) * frac, 3)
                                if next_c - try_c < pitch_k - 0.005:
                                    continue
                                plan_res = _plan_shift(tidx, axis, try_c - cur_c)
                                if plan_res is not None and _commit_shift(plan_res, tw, ly, tnet):
                                    placed_coords[k] = try_c
                                    cl_moved += 1
                                    applied = True
                                    break
                            if not applied:
                                placed_coords[k] = cur_c
                        else:
                            placed_coords[k] = cur_c

                    if cl_moved > 0:
                        bundles_compacted += 1
                        moved_this_pass += cl_moved

        if remove_segs:
            ast[:] = [node for idx, node in enumerate(ast) if idx not in remove_segs]
        if new_nodes_pass:
            ast.extend(new_nodes_pass)
        total_moved += moved_this_pass
        if moved_this_pass == 0:
            break

    return {"bundles_compacted": bundles_compacted, "trunks_scrunched": total_moved}


def _is_ortho_dir(dx: float, dy: float) -> str | None:
    if abs(dy) < 5e-3 and abs(dx) >= 5e-3:
        return "H"
    if abs(dx) < 5e-3 and abs(dy) >= 5e-3:
        return "V"
    return None


def _is_45_dir(dx: float, dy: float) -> bool:
    return abs(dx) >= 5e-3 and abs(dy) >= 5e-3 and abs(abs(dx) - abs(dy)) < 8e-3


def _miter_existing_corners(
    ast: list[Any],
    spatial: _SpatialIndex,
    min_miter_mm: float = 1.2,
    max_miter_mm: float = 2.4,
    clearance_mm: float = 0.135,
    layers: list[str] | None = None,
    nets: list[str] | None = None,
    protected_nets: set[str] | None = None,
) -> dict[str, Any]:
    """Upgrade 90-deg corners and tiny stubby 45-deg chamfers into smooth, collision-free 135-deg miters."""
    lay_filter = {norm_layer(l) for l in layers} if layers else None
    ids = board.net_ids(ast)
    net_filter = {board.resolve(set(ids.values()), n) for n in nets} if nets is not None else None

    protected = _routing_protected(ast) if protected_nets is None else protected_nets

    # Terminal footprints (pads & vias) with full copper radii so miters NEVER pull tracks off pads/vias
    pinned_pads: dict[tuple[str, str], list[tuple[float, float, float, float]]] = defaultdict(list)
    tht_pinned: dict[str, list[tuple[float, float, float]]] = defaultdict(list)
    for px, py, rx, ry, pnet, pl, is_tht, _, _, _ in spatial.pads:
        if not pnet:
            continue
        if is_tht:
            tht_pinned[pnet].append((px, py, max(rx, ry) + 0.06))
        else:
            for ly in pl:
                if ly.endswith(".Cu"):
                    pinned_pads[(ly, pnet)].append((px, py, rx + 0.06, ry + 0.06))
    for vx, vy, vr, _, vnet in spatial.vias:
        if vnet:
            tht_pinned[vnet].append((vx, vy, vr + 0.06))

    def _is_pinned(pt: tuple[float, float], layer: str, net: str, hw: float = 0.08) -> bool:
        for px, py, r in tht_pinned.get(net, ()):
            if abs(pt[0] - px) <= r + hw and abs(pt[1] - py) <= r + hw and math.hypot(pt[0] - px, pt[1] - py) <= r + hw:
                return True
        for px, py, rx, ry in pinned_pads.get((layer, net), ()):
            if abs(pt[0] - px) <= rx + hw and abs(pt[1] - py) <= ry + hw:
                return True
        return False

    def _seg_touches_pin_interior(a: tuple[float, float], b: tuple[float, float], layer: str, net: str, hw: float) -> bool:
        for px, py, r in tht_pinned.get(net, ()):
            if _pt_seg_dist(px, py, a[0], a[1], b[0], b[1]) <= r + hw:
                if math.hypot(px - a[0], py - a[1]) > 0.04 and math.hypot(px - b[0], py - b[1]) > 0.04:
                    return True
        for px, py, rx, ry in pinned_pads.get((layer, net), ()):
            r = max(rx, ry)
            if _pt_seg_dist(px, py, a[0], a[1], b[0], b[1]) <= r + hw:
                if math.hypot(px - a[0], py - a[1]) > 0.04 and math.hypot(px - b[0], py - b[1]) > 0.04:
                    return True
        return False

    def _pt_key(pt: tuple[float, float]) -> tuple[float, float]:
        return (round(pt[0], 3), round(pt[1], 3))

    # Index ALL segments by (layer, net) so we detect T-junction taps onto segment interiors!
    all_segs_by_ln: dict[tuple[str, str], list[tuple[int, float, tuple[float, float], tuple[float, float]]]] = defaultdict(list)
    seg_records: list[tuple[int, str, str, float, tuple[float, float], tuple[float, float]]] = []
    by_lnw: dict[tuple[str, str, float], list[int]] = defaultdict(list)
    all_deg: dict[tuple[str, str, tuple[float, float]], int] = defaultdict(int)

    for idx, node in enumerate(ast):
        if not (isinstance(node, list) and node and node[0] == "segment"):
            continue
        ly = str(sexpr.scalar(node, "layer", ""))
        net = board.net_name(node, ids)
        if net in protected:
            continue
        w = round(sexpr.as_float(sexpr.scalar(node, "width", 0.15)), 4)
        st, en = sexpr.first(node, "start"), sexpr.first(node, "end")
        if not st or not en or len(st) < 3 or len(en) < 3:
            continue
        a = (round(sexpr.as_float(st[1]), 4), round(sexpr.as_float(st[2]), 4))
        b = (round(sexpr.as_float(en[1]), 4), round(sexpr.as_float(en[2]), 4))
        if math.hypot(b[0] - a[0], b[1] - a[1]) < 1e-4:
            continue
        all_deg[(ly, net, _pt_key(a))] += 1
        all_deg[(ly, net, _pt_key(b))] += 1
        all_segs_by_ln[(ly, net)].append((idx, w, a, b))
        if lay_filter is not None and ly not in lay_filter:
            continue
        if net_filter is not None and net not in net_filter:
            continue
        rec_i = len(seg_records)
        seg_records.append((idx, ly, net, w, a, b))
        by_lnw[(ly, net, w)].append(rec_i)

    # Mark any segment whose interior is tapped by a same-net T-junction or pad/via as untouchable
    tapped_ast_idxs: set[int] = set()
    for (ly, net), ln_segs in all_segs_by_ln.items():
        if lay_filter is not None and ly not in lay_filter:
            continue
        if net_filter is not None and net not in net_filter:
            continue
        for idx1, w1, a1, b1 in ln_segs:
            if _seg_touches_pin_interior(a1, b1, ly, net, w1 / 2.0):
                tapped_ast_idxs.add(idx1)
                continue
            for idx2, w2, a2, b2 in ln_segs:
                if idx1 == idx2:
                    continue
                lim = (w1 + w2) * 0.5 + 0.04
                for ep in (a2, b2):
                    if _pt_seg_dist(ep[0], ep[1], a1[0], a1[1], b1[0], b1[1]) <= lim:
                        if math.hypot(ep[0] - a1[0], ep[1] - a1[1]) > 0.03 and math.hypot(ep[0] - b1[0], ep[1] - b1[1]) > 0.03:
                            tapped_ast_idxs.add(idx1)
                            break
                if idx1 in tapped_ast_idxs:
                    break

    corners_mitered = 0
    stubby_upgraded = 0
    remove_ast_idxs: set[int] = set()
    new_seg_nodes: list[list[Any]] = []

    for (ly, net, w), rec_indices in by_lnw.items():
        # Filter out tapped segments so we never disconnect a T-junction or mid-segment via/pad!
        clean_ris = [ri for ri in rec_indices if seg_records[ri][0] not in tapped_ast_idxs]
        adj: dict[tuple[float, float], list[tuple[int, tuple[float, float]]]] = defaultdict(list)
        for ri in clean_ris:
            _, _, _, _, a, b = seg_records[ri]
            adj[_pt_key(a)].append((ri, b))
            adj[_pt_key(b)].append((ri, a))

        def _is_chain_break(pt: tuple[float, float]) -> bool:
            k = _pt_key(pt)
            return all_deg[(ly, net, k)] != 2 or len(adj[k]) != 2 or _is_pinned(pt, ly, net, w / 2.0)

        visited_recs: set[int] = set()
        chains: list[tuple[list[int], list[tuple[float, float]]]] = []

        # Walk maximal chains starting from break vertices
        for k, edges in adj.items():
            if not _is_chain_break(k):
                continue
            for start_ri, nxt_pt in edges:
                if start_ri in visited_recs:
                    continue
                chain_ris = [start_ri]
                chain_pts = [k, nxt_pt]
                visited_recs.add(start_ri)
                cur = nxt_pt
                while not _is_chain_break(cur):
                    ck = _pt_key(cur)
                    nxt_edge = None
                    for cand_ri, cand_pt in adj[ck]:
                        if cand_ri not in visited_recs:
                            nxt_edge = (cand_ri, cand_pt)
                            break
                    if nxt_edge is None:
                        break
                    visited_recs.add(nxt_edge[0])
                    chain_ris.append(nxt_edge[0])
                    chain_pts.append(nxt_edge[1])
                    cur = nxt_edge[1]
                if len(chain_pts) >= 3:
                    chains.append((chain_ris, chain_pts))

        for chain_ris, raw_pts in chains:
            if any(str(sexpr.scalar(ast[seg_records[r][0]], "locked", "no")) == "yes" for r in chain_ris):
                continue
            # Use the original (unrounded) terminal instead of the adjacency key.
            a0, b0 = seg_records[chain_ris[0]][4:]
            raw_pts[0] = a0 if _pt_key(a0) == raw_pts[0] else b0
            pts = _simplify_collinear(raw_pts)
            if len(pts) < 3:
                continue

            # Step A: collapse tiny stubby 45-deg chamfers (H -> short 45 -> V) back to virtual 90-deg corner so Step B can miter them generously!
            unfolded: list[tuple[float, float]] = [pts[0]]
            upgraded_indices: set[int] = set()
            i = 1
            while i < len(pts) - 1:
                if i + 2 < len(pts):
                    p0, p1, p2, p3 = unfolded[-1], pts[i], pts[i + 1], pts[i + 2]
                    d1 = _is_ortho_dir(p1[0] - p0[0], p1[1] - p0[1])
                    d2 = _is_ortho_dir(p3[0] - p2[0], p3[1] - p2[1])
                    diag_dx, diag_dy = p2[0] - p1[0], p2[1] - p1[1]
                    diag_leg = max(abs(diag_dx), abs(diag_dy))
                    if d1 and d2 and d1 != d2 and _is_45_dir(diag_dx, diag_dy) and diag_leg < min_miter_mm * 0.85:
                        # Reconstruct virtual orthogonal corner
                        v_int = (p2[0], p1[1]) if d1 == "H" else (p1[0], p2[1])
                        # Verify v_int lies forward along both legs
                        if ((v_int[0] - p0[0]) * (p1[0] - p0[0]) + (v_int[1] - p0[1]) * (p1[1] - p0[1])) > 0 and \
                           ((p3[0] - v_int[0]) * (p3[0] - p2[0]) + (p3[1] - v_int[1]) * (p3[1] - p2[1])) > 0:
                            upgraded_indices.add(len(unfolded))
                            unfolded.append((round(v_int[0], 4), round(v_int[1], 4)))
                            i += 2
                            continue
                unfolded.append(pts[i])
                i += 1
            unfolded.append(pts[-1])

            # Step B: miter every 90-deg corner in `unfolded` with the largest DRC-clear miter up to max_miter_mm
            mitered: list[tuple[float, float]] = [unfolded[0]]
            chain_changed = False
            local_miters = 0
            local_upgrades = 0

            for idx_u in range(1, len(unfolded) - 1):
                a, b, c = mitered[-1], unfolded[idx_u], unfolded[idx_u + 1]
                v1 = (b[0] - a[0], b[1] - a[1])
                v2 = (c[0] - b[0], c[1] - b[1])
                n1, n2 = math.hypot(*v1), math.hypot(*v2)
                if n1 < 1e-3 or n2 < 1e-3:
                    mitered.append(b)
                    continue
                cos_th = (v1[0] * v2[0] + v1[1] * v2[1]) / (n1 * n2)
                if abs(cos_th) < 0.08:
                    # Try generous miter down to tight fallback
                    max_d = min(max_miter_mm, n1 * 0.44, n2 * 0.44)
                    # Build descending candidate miter leg lengths
                    cands_d = [d for d in (max_d, 2.0, 1.6, 1.2, 0.9, 0.65, 0.45, 0.30, 0.18) if 0.08 < d <= max_d + 1e-4]
                    chosen_pair = None
                    for d in cands_d:
                        p_in = (round(b[0] - v1[0] / n1 * d, 4), round(b[1] - v1[1] / n1 * d, 4))
                        p_out = (round(b[0] + v2[0] / n2 * d, 4), round(b[1] + v2[1] / n2 * d, 4))
                        # Check the new diagonal + incoming leg; for outgoing leg, check up to midpoint
                        # if `c` is itself an upcoming unfolded corner (final commit checks the full polyline!)
                        c_chk = ((p_out[0] + c[0]) * 0.5, (p_out[1] + c[1]) * 0.5) if (idx_u + 1) < len(unfolded) - 1 else c
                        if (
                            spatial.is_seg_clear(a[0], a[1], p_in[0], p_in[1], w, ly, net, clr=clearance_mm)
                            and spatial.is_seg_clear(p_in[0], p_in[1], p_out[0], p_out[1], w, ly, net, clr=clearance_mm)
                            and spatial.is_seg_clear(p_out[0], p_out[1], c_chk[0], c_chk[1], w, ly, net, clr=clearance_mm)
                        ):
                            chosen_pair = (p_in, p_out, d)
                            break
                    if chosen_pair is not None:
                        p_in, p_out, d_used = chosen_pair
                        mitered.extend([p_in, p_out])
                        if idx_u in upgraded_indices:
                            local_upgrades += 1
                        else:
                            local_miters += 1
                        chain_changed = True
                        continue
                mitered.append(b)
            mitered.append(unfolded[-1])
            mitered = _simplify_collinear(mitered)

            # Maximal untapped chains can bypass tight hairpins and repeated
            # staircase bends without moving any via, pin or branch terminal.
            acute = sum(math.dist(a, c) ** 2 < math.dist(a, b) ** 2 + math.dist(b, c) ** 2 - 1e-6
                        for a, b, c in zip(pts, pts[1:], pts[2:]))
            stairs = sum(max(math.dist(a, b), math.dist(b, c)) < 0.8
                         for a, b, c in zip(pts, pts[1:], pts[2:])) >= 4
            if (acute or stairs) and math.dist(pts[0], pts[-1]) > 0.001:
                for mode in ("straight", "diag"):
                    shortcut = dogleg(pts[0], pts[-1], mode)
                    if all(spatial.is_seg_clear(*p, *q, w, ly, net, clr=clearance_mm)
                           for p, q in zip(shortcut, shortcut[1:])):
                        mitered = shortcut
                        local_miters = acute
                        chain_changed = True
                        break
            if chain_changed and mitered != pts:
                # Commit replacement only if every new segment passes clearance check
                if all(
                    spatial.is_seg_clear(p[0], p[1], q[0], q[1], w, ly, net, clr=clearance_mm)
                    for p, q in zip(mitered, mitered[1:])
                    if math.hypot(q[0] - p[0], q[1] - p[1]) > 1e-4
                ):
                    for ri in chain_ris:
                        remove_ast_idxs.add(seg_records[ri][0])
                    for p, q in zip(mitered, mitered[1:]):
                        if math.hypot(q[0] - p[0], q[1] - p[1]) > 1e-4:
                            new_seg_nodes.append(_make_segment(net, p, q, w, ly))
                            spatial.add_seg(p[0], p[1], q[0], q[1], w, ly, net)
                    corners_mitered += local_miters
                    stubby_upgraded += local_upgrades

    if remove_ast_idxs:
        ast[:] = [node for idx, node in enumerate(ast) if idx not in remove_ast_idxs]
        ast.extend(new_seg_nodes)

    return {
        "corners_mitered": corners_mitered,
        "stubby_chamfers_upgraded": stubby_upgraded,
        "segments_replaced": len(remove_ast_idxs),
        "segments_inserted": len(new_seg_nodes),
    }


def _apply_beautify_routing(
    ast: list[Any],
    spatial: _SpatialIndex | None = None,
    prune_stubs: bool = True,
    prune_vias: bool = True,
    fix_non_45: bool = True,
    compact_bundles: bool = True,
    bundle_pitch_mm: float = 0.30,
    miter_corners: bool = True,
    min_miter_mm: float = 1.2,
    max_miter_mm: float = 2.4,
    clearance_mm: float = 0.135,
    layers: list[str] | None = None,
    nets: list[str] | None = None,
    protected_nets: set[str] | None = None,
) -> dict[str, Any]:
    """Routing craftsmanship pass: dedup, prune stubs/vias, fix non-45°, scrunch parallel bundles, generous 135° miters."""
    names = board.all_names(ast)
    protected_nets = _routing_protected(ast) | set(protected_nets or ())
    requested = {board.resolve(names, n) for n in nets} if nets else names
    nets = sorted(requested - protected_nets)
    segs_before = len(sexpr.find(ast, "segment"))
    out: dict[str, Any] = {"segments_before": segs_before, "vias_pruned": 0}
    deduped = _dedup_and_merge_segments(ast, layers=layers, nets=nets)
    if deduped:
        out["duplicates_removed"] = deduped
        spatial = None
    if prune_stubs:
        p_res = _prune_dangling_stubs(ast, layers=layers, nets=nets)
        out.update(p_res)
        if p_res["stubs_pruned"] > 0:
            spatial = None
    if prune_vias:
        v_pruned = _prune_dangling_vias(ast, nets=nets)
        if v_pruned:
            out["vias_pruned"] = v_pruned
            spatial = None
            if prune_stubs:
                # Re-prune any stub newly exposed when its dead-end orphan via was removed!
                p_res2 = _prune_dangling_stubs(ast, layers=layers, nets=nets)
                if p_res2["stubs_pruned"] > 0:
                    out["stubs_pruned"] = out.get("stubs_pruned", 0) + p_res2["stubs_pruned"]
                    out["stubs_trimmed"] = out.get("stubs_trimmed", 0) + p_res2.get("stubs_trimmed", 0)
                    out["pruned_nets"] = sorted(set((out.get("pruned_nets") or []) + (p_res2.get("pruned_nets") or [])))[:20]
    if fix_non_45:
        sp = spatial if spatial is not None else _SpatialIndex(ast)
        f45 = _fix_non_45_segments(ast, sp, clearance_mm=clearance_mm, layers=layers, nets=nets)
        if f45:
            out["non_45_fixed"] = f45
            spatial = None
    if compact_bundles:
        c_res = _compact_parallel_bundles(
            ast,
            protected_nets=protected_nets,
            target_pitch_mm=bundle_pitch_mm,
            clearance_mm=max(clearance_mm, 0.14),
            layers=layers,
            nets=nets,
        )
        out.update(c_res)
        if c_res.get("trunks_scrunched", 0) > 0:
            spatial = None
    if miter_corners:
        tot_mitered = 0
        tot_upgraded = 0
        tot_rep = 0
        tot_ins = 0
        # Run up to 3 iterative passes so concentric multi-trace corners nest cleanly one layer behind another!
        for _mp in range(3):
            sp = spatial if spatial is not None else _SpatialIndex(ast)
            m_res = _miter_existing_corners(
                ast,
                sp,
                protected_nets=protected_nets,
                min_miter_mm=min_miter_mm,
                max_miter_mm=max_miter_mm,
                clearance_mm=clearance_mm,
                layers=layers,
                nets=nets,
            )
            tot_mitered += m_res["corners_mitered"]
            tot_upgraded += m_res["stubby_chamfers_upgraded"]
            tot_rep += m_res["segments_replaced"]
            tot_ins += m_res["segments_inserted"]
            spatial = None
            if m_res["corners_mitered"] == 0 and m_res["stubby_chamfers_upgraded"] == 0:
                break
        out.update({
            "corners_mitered": tot_mitered,
            "stubby_chamfers_upgraded": tot_upgraded,
            "segments_replaced": tot_rep,
            "segments_inserted": tot_ins,
        })
    out["segments_after"] = len(sexpr.find(ast, "segment"))
    return out


def _detect_point_layers(sp: _SpatialIndex, pt: tuple[float, float], net: str, allowed_layers: list[str]) -> list[str]:
    """Infer valid copper layers at an endpoint from vias, pads, and existing segments on `net`."""
    px, py = pt
    found: set[str] = set()
    for vx, vy, vr, _, vnet in sp.vias:
        if vnet == net and math.hypot(vx - px, vy - py) <= max(0.25, vr):
            return list(allowed_layers)
    for x, y, rx, ry, pnet, lay_set, is_tht, _, _, _ in sp.pads:
        if pnet == net and abs(x - px) <= rx + 0.15 and abs(y - py) <= ry + 0.15:
            if is_tht or "*.Cu" in lay_set:
                return list(allowed_layers)
            for l in lay_set:
                if l in allowed_layers:
                    found.add(l)
    for x1, y1, x2, y2, _, lay, snet in sp.segs:
        if snet == net and lay in allowed_layers and _pt_seg_dist(px, py, x1, y1, x2, y2) <= 0.12:
            found.add(lay)
    return [l for l in allowed_layers if l in found] if found else list(allowed_layers)


def _simplify_collinear(pts: list[tuple[float, float]]) -> list[tuple[float, float]]:
    if len(pts) <= 2:
        return pts
    out = [pts[0]]
    for p in pts[1:]:
        if math.hypot(p[0] - out[-1][0], p[1] - out[-1][1]) < 1e-4:
            continue
        if len(out) >= 2:
            a, b = out[-2], out[-1]
            dx1, dy1 = b[0] - a[0], b[1] - a[1]
            dx2, dy2 = p[0] - b[0], p[1] - b[1]
            if abs(dx1 * dy2 - dy1 * dx2) < 1e-4 and (dx1 * dx2 + dy1 * dy2) >= 0:
                out[-1] = p
                continue
        out.append(p)
    return out


def _chamfer_checked(sp: _SpatialIndex, pts: list[tuple[float, float]], width: float, layer: str, net: str, clr: float) -> list[tuple[float, float]]:
    """Apply generous per-corner 45-degree miters while guaranteeing every resulting segment clears `_SpatialIndex`."""
    simp = _simplify_collinear(pts)
    if len(simp) <= 2:
        return simp
    out: list[tuple[float, float]] = [simp[0]]
    for i in range(1, len(simp) - 1):
        a, b, c = out[-1], simp[i], simp[i + 1]
        v1 = (b[0] - a[0], b[1] - a[1])
        v2 = (c[0] - b[0], c[1] - b[1])
        n1, n2 = math.hypot(*v1), math.hypot(*v2)
        if n1 < 1e-4 or n2 < 1e-4:
            out.append(b)
            continue
        cos_th = (v1[0] * v2[0] + v1[1] * v2[1]) / (n1 * n2)
        if abs(cos_th) < 0.08:
            max_d = min(2.0, n1 * 0.42, n2 * 0.42)
            placed = False
            for ch in (max_d, 1.6, 1.2, 0.85, 0.55, 0.35, 0.22, 0.14, 0.08):
                if ch > max_d + 1e-4 or ch <= 0.04:
                    continue
                p_in = (round(b[0] - v1[0] / n1 * ch, 4), round(b[1] - v1[1] / n1 * ch, 4))
                p_out = (round(b[0] + v2[0] / n2 * ch, 4), round(b[1] + v2[1] / n2 * ch, 4))
                if (
                    sp.is_seg_clear(a[0], a[1], p_in[0], p_in[1], width, layer, net, clr=clr)
                    and sp.is_seg_clear(p_in[0], p_in[1], p_out[0], p_out[1], width, layer, net, clr=clr)
                    and sp.is_seg_clear(p_out[0], p_out[1], c[0], c[1], width, layer, net, clr=clr)
                ):
                    out.extend([p_in, p_out])
                    placed = True
                    break
            if placed:
                continue
        out.append(b)
    out.append(simp[-1])
    return _simplify_collinear(out)


def _route_guided(
    sp: _SpatialIndex,
    net: str,
    start: tuple[float, float],
    end: tuple[float, float],
    width: float = 0.14,
    clr: float = 0.132,
    layers: list[str] | None = None,
    start_layers: list[str] | None = None,
    end_layers: list[str] | None = None,
    corridor: tuple[float, float, float, float] | None = None,
    grid: float = 0.45,
    via_size: float = 0.40,
    via_drill: float = 0.20,
    via_cost: float = 14.0,
    bend_cost: float = 1.2,
    max_expansions: int = 40000,
    via_in_pad: bool = False,
    reached: dict[str, Any] | None = None,
) -> tuple[list[tuple[str, list[tuple[float, float]]]], list[tuple[float, float]]] | None:
    """Single-net corridor-constrained interactive walkaround router with 45-deg chamfers and DRC guarantee.

    None when there is no way. `reached` then says how far it got: at, layer, reason, steps.
    """
    reached = {} if reached is None else reached
    reached.update(at=start, layer=(start_layers or layers or ["F.Cu"])[0], reason="no way through", steps=0)
    cu_layers = [norm_layer(l) for l in (layers or ["F.Cu", "In2.Cu", "B.Cu"])]
    s_lays = [norm_layer(l) for l in start_layers] if start_layers else _detect_point_layers(sp, start, net, cu_layers)
    e_lays = [norm_layer(l) for l in end_layers] if end_layers else _detect_point_layers(sp, end, net, cu_layers)
    s_lays = [l for l in s_lays if l in cu_layers] or cu_layers[:1]
    e_lays = [l for l in e_lays if l in cu_layers] or cu_layers[:1]

    # 0. Instant 1-layer direct / L-bend check on any shared layer
    for lay in s_lays:
        if lay not in e_lays:
            continue
        for raw in (
            [start, end],
            [start, (end[0], start[1]), end],
            [start, (start[0], end[1]), end],
        ):
            p45 = build_45_path(raw, first="straight")
            if all(sp.is_seg_clear(a[0], a[1], b[0], b[1], width, lay, net, clr=clr)
                   for a, b in zip(p45, p45[1:]) if math.hypot(b[0] - a[0], b[1] - a[1]) > 1e-4):
                return [(lay, p45)], []

    # Determine corridor bounds
    if corridor is not None:
        x0, y0, x1, y1 = corridor
    else:
        pad = max(8.0, 0.25 * math.hypot(end[0] - start[0], end[1] - start[1]))
        x0, x1 = min(start[0], end[0]) - pad, max(start[0], end[0]) + pad
        y0, y1 = min(start[1], end[1]) - pad, max(start[1], end[1]) + pad
    if sp.bbox is not None:
        bx0, by0, bx1, by1 = sp.bbox
        x0, y0 = max(x0, bx0 + 0.6), max(y0, by0 + 0.6)
        x1, y1 = min(x1, bx1 - 0.6), min(y1, by1 - 0.6)

    g = float(grid)
    ix_min, ix_max = int(math.floor(x0 / g)), int(math.ceil(x1 / g))
    iy_min, iy_max = int(math.floor(y0 / g)), int(math.ceil(y1 / g))

    def gpos(ix: int, iy: int) -> tuple[float, float]:
        return (round(ix * g, 3), round(iy * g, 3))

    # Build start & goal grid portals (snap off-grid pin/via cleanly to nearby clear grid vertices)
    def _portals(pt: tuple[float, float], valid_lays: list[str]) -> list[tuple[int, int, int, list[tuple[float, float]], float]]:
        cx, cy = int(round(pt[0] / g)), int(round(pt[1] / g))
        res = []
        for rad in (1, 2, 3, 4):
            for dx in range(-rad, rad + 1):
                for dy in range(-rad, rad + 1):
                    if max(abs(dx), abs(dy)) != rad and rad > 1:
                        continue
                    ix, iy = cx + dx, cy + dy
                    if not (ix_min <= ix <= ix_max and iy_min <= iy <= iy_max):
                        continue
                    gp = gpos(ix, iy)
                    for li, lay in enumerate(cu_layers):
                        if lay not in valid_lays:
                            continue
                        # Try straight (if axis-aligned or exact 45-deg), else 45-deg dogleg
                        cands = [[pt, gp]] if (abs(pt[0] - gp[0]) < 1e-3 or abs(pt[1] - gp[1]) < 1e-3 or abs(abs(pt[0] - gp[0]) - abs(pt[1] - gp[1])) < 0.003) else [build_45_path([pt, gp], first="straight"), build_45_path([pt, gp], first="diag")]
                        for path in cands:
                            if all(sp.is_seg_clear(a[0], a[1], b[0], b[1], width, lay, net, clr=clr)
                                   for a, b in zip(path, path[1:]) if math.hypot(b[0] - a[0], b[1] - a[1]) > 1e-4):
                                res.append((ix, iy, li, path, polyline_length(path)))
                                break
            if len(res) >= 8:
                break
        return res

    start_portals = _portals(start, s_lays)
    end_portals = _portals(end, e_lays)
    if not start_portals or not end_portals:
        at, lays = (start, s_lays) if not start_portals else (end, e_lays)
        reached.update(at=at, layer=lays[0], reason=f"the {'start' if not start_portals else 'end'} is boxed in: no clear way out of it")
        return None
    goal_map: dict[tuple[int, int, int], tuple[list[tuple[float, float]], float]] = {}
    for ix, iy, li, path, plen in end_portals:
        key = (ix, iy, li)
        if key not in goal_map or plen < goal_map[key][1]:
            goal_map[key] = (list(reversed(path)), plen)

    # Layer directional cost bias (H-preferred on In2.Cu/F.Cu, V-preferred on B.Cu)
    h_pref = {i for i, l in enumerate(cu_layers) if l in ("In2.Cu", "F.Cu")}
    v_pref = {i for i, l in enumerate(cu_layers) if l == "B.Cu"}

    # Dijkstra / A* on (ix, iy, li, dir_idx) -> dir_idx: 0=none, 1=H, 2=V
    pq: list[tuple[float, float, int, int, int, int]] = []
    best_g: dict[tuple[int, int, int], float] = {}
    parent: dict[tuple[int, int, int], tuple[int, int, int] | None] = {}
    start_path_map: dict[tuple[int, int, int], list[tuple[float, float]]] = {}

    def heur(ix: int, iy: int) -> float:
        px, py = ix * g, iy * g
        return abs(px - end[0]) + abs(py - end[1])

    for ix, iy, li, path, plen in start_portals:
        k = (ix, iy, li)
        if k not in best_g or plen < best_g[k]:
            best_g[k] = plen
            parent[k] = None
            start_path_map[k] = path
            heapq.heappush(pq, (plen + heur(ix, iy), plen, ix, iy, li, 0))

    via_cache: dict[tuple[int, int], bool] = {}
    expansions = 0
    hit_goal: tuple[int, int, int] | None = None
    best_total = closest = float("inf")

    while pq and expansions < max_expansions:
        fval, gval, ix, iy, li, prev_dir = heapq.heappop(pq)
        if fval >= best_total:
            break
        k = (ix, iy, li)
        if gval > best_g.get(k, float("inf")) + 1e-6:
            continue
        if k in goal_map:
            tot = gval + goal_map[k][1]
            if tot < best_total:
                best_total = tot
                hit_goal = k
            continue
        expansions += 1
        px, py = gpos(ix, iy)
        lay = cu_layers[li]
        left = abs(px - end[0]) + abs(py - end[1])
        if left < closest:
            closest = left
            reached.update(at=(px, py), layer=lay)

        # 4 orthogonal neighbors
        for d_idx, dx, dy in ((1, 1, 0), (1, -1, 0), (2, 0, 1), (2, 0, -1)):
            nx, ny = ix + dx, iy + dy
            if not (ix_min <= nx <= ix_max and iy_min <= ny <= iy_max):
                continue
            nk = (nx, ny, li)
            bias = 1.0
            if d_idx == 1 and li in v_pref:
                bias = 1.25
            elif d_idx == 2 and li in h_pref:
                bias = 1.25
            step = g * bias + (bend_cost if (prev_dir != 0 and prev_dir != d_idx) else 0.0)
            ng = gval + step
            if ng >= best_g.get(nk, float("inf")):
                continue
            npx, npy = gpos(nx, ny)
            if not sp.is_seg_clear(px, py, npx, npy, width, lay, net, clr=clr):
                continue
            best_g[nk] = ng
            parent[nk] = k
            heapq.heappush(pq, (ng + heur(nx, ny), ng, nx, ny, li, d_idx))

        # Layer transitions via through-via
        if len(cu_layers) > 1:
            ng = gval + via_cost
            if ng < best_total:
                v_ok = via_cache.get((ix, iy))
                if v_ok is None:
                    v_ok = sp.is_via_clear(px, py, via_size, via_drill, net, clr=clr, own_pad_clr=None if via_in_pad else clr)
                    via_cache[(ix, iy)] = v_ok
                if v_ok:
                    for nli in range(len(cu_layers)):
                        if nli == li:
                            continue
                        nk = (ix, iy, nli)
                        if ng < best_g.get(nk, float("inf")):
                            best_g[nk] = ng
                            parent[nk] = k
                            heapq.heappush(pq, (ng + heur(ix, iy), ng, ix, iy, nli, 0))

    if hit_goal is None:
        reached["steps"] = expansions
        if pq:
            reached["reason"] = f"stopped after max_expansions={max_expansions}"
        return None

    # Reconstruct node sequence from start_portal to hit_goal
    chain: list[tuple[int, int, int]] = []
    cur: tuple[int, int, int] | None = hit_goal
    while cur is not None:
        chain.append(cur)
        cur = parent.get(cur)
    chain.reverse()

    # Split into per-layer polylines + transition vias
    runs: list[tuple[str, list[tuple[float, float]]]] = []
    vias: list[tuple[float, float]] = []
    cur_li = chain[0][2]
    cur_pts: list[tuple[float, float]] = list(start_path_map[chain[0]])
    for node in chain[1:]:
        ix, iy, li = node
        pt = gpos(ix, iy)
        if li != cur_li:
            runs.append((cu_layers[cur_li], _chamfer_checked(sp, cur_pts, width, cu_layers[cur_li], net, clr)))
            vias.append(pt)
            cur_li = li
            cur_pts = [pt]
        else:
            cur_pts.append(pt)
    # Append goal portal bridge
    g_bridge = goal_map[hit_goal][0]
    if len(g_bridge) > 1:
        cur_pts.extend(g_bridge[1:])
    runs.append((cu_layers[cur_li], _chamfer_checked(sp, cur_pts, width, cu_layers[cur_li], net, clr)))
    return runs, vias


# ------------------------------------------------------------------ Footprint & Pad Transform Helpers

def _fp_pose(fp: list[Any]) -> tuple[float, float, float, str]:
    at = sexpr.first(fp, "at")
    x = sexpr.as_float(at[1]) if at and len(at) > 1 else 0.0
    y = sexpr.as_float(at[2]) if at and len(at) > 2 else 0.0
    rot = sexpr.as_float(at[3]) if at and len(at) > 3 else 0.0
    layer = str(sexpr.scalar(fp, "layer", "F.Cu"))
    return x, y, rot, layer


def _pad_world_pos(fp: list[Any], pad: list[Any]) -> tuple[float, float]:
    fx, fy, frot, flayer = _fp_pose(fp)
    pat = sexpr.first(pad, "at")
    px = sexpr.as_float(pat[1]) if pat and len(pat) > 1 else 0.0
    py = sexpr.as_float(pat[2]) if pat and len(pat) > 2 else 0.0
    # KiCad stores pad local (at px py) in board-view coordinates even for B.Cu footprints.
    # KiCad PCB rotation: positive angle is CCW in screen (+Y down) coordinates:
    # x' =  px*cos(r) + py*sin(r)
    # y' = -px*sin(r) + py*cos(r)
    r = math.radians(frot)
    c, s = math.cos(r), math.sin(r)
    return (round(fx + px * c + py * s, 4), round(fy - px * s + py * c, 4))


def _find_fp(ast: list[Any], ref: str) -> list[Any] | None:
    for fp in sexpr.find(ast, "footprint"):
        if sexpr.get_property(fp, "Reference") == ref:
            return fp
    return None


def _get_pad_pos(ast: list[Any], ref: str, pad_num: str) -> tuple[float, float, str]:
    fp = _find_fp(ast, ref)
    if fp is None:
        raise KeyError(f"Footprint {ref!r} not found")
    for pad in sexpr.find(fp, "pad"):
        if len(pad) > 1 and str(pad[1]) == str(pad_num):
            wx, wy = _pad_world_pos(fp, pad)
            return wx, wy, board.net_name(pad, board.net_ids(ast))
    raise KeyError(f"Pad {ref}.{pad_num} not found")


def _move_fp_zones(fp: list[Any], old: tuple[float, float, float], new: tuple[float, float, float], mirror: bool = False) -> None:
    """Carry a footprint's own zones (antenna keepouts) along. Unlike pads they are stored in board coordinates."""
    if (old == new and not mirror) or not sexpr.first(fp, "zone"):
        return
    a, b = math.radians(old[2]), math.radians(new[2])
    for z in sexpr.find(fp, "zone"):
        for poly in [*sexpr.find(z, "polygon"), *sexpr.find(z, "filled_polygon")]:
            for xy in sexpr.find(sexpr.first(poly, "pts") or [], "xy"):
                dx, dy = float(xy[1]) - old[0], float(xy[2]) - old[1]
                lx, ly = dx * math.cos(a) - dy * math.sin(a), dx * math.sin(a) + dy * math.cos(a)
                ly = -ly if mirror else ly
                xy[1:3] = [round(new[0] + lx * math.cos(b) + ly * math.sin(b), 4), round(new[1] - lx * math.sin(b) + ly * math.cos(b), 4)]


def _set_fp_pose(fp: list[Any], x: float, y: float, rot: float | None = None) -> None:
    at = sexpr.first(fp, "at")
    cur_rot = sexpr.as_float(at[3]) if at and len(at) > 3 else 0.0
    new_rot = cur_rot if rot is None else (float(rot) % 360.0)
    _move_fp_zones(fp, _fp_pose(fp)[:3], (round(x, 4), round(y, 4), new_rot))
    if at is None:
        fp.insert(3, [Sym("at"), round(x, 4), round(y, 4), round(new_rot, 2)])
    else:
        at[:] = [Sym("at"), round(x, 4), round(y, 4), round(new_rot, 2)] if new_rot else [Sym("at"), round(x, 4), round(y, 4)]
    # Update SMD pad rotations when footprint rotates (KiCad stores absolute pad rotation!)
    if rot is not None and abs((new_rot - cur_rot) % 360.0) > 1e-4:
        delta = new_rot - cur_rot
        for pad in sexpr.find(fp, "pad"):
            pat = sexpr.first(pad, "at")
            if pat:
                prot = sexpr.as_float(pat[3]) if len(pat) > 3 else 0.0
                np_rot = (prot + delta) % 360.0
                if len(pat) > 3:
                    pat[3] = round(np_rot, 2)
                elif abs(np_rot) > 1e-4:
                    pat.append(round(np_rot, 2))


def _flip_layer_name(name: str) -> str:
    if name.startswith("F."):
        return "B." + name[2:]
    if name.startswith("B."):
        return "F." + name[2:]
    return name


def _take_over(old: list[Any], new: list[Any]) -> None:
    """Give a new footprint the place, side, nets, fields and schematic link of the one it replaces."""
    if _flip_layer_name(str(sexpr.scalar(new, "layer", "F.Cu"))) == str(sexpr.scalar(old, "layer", "F.Cu")):
        _flip_fp(new)
    x, y, rot, _ = _fp_pose(old)
    _set_fp_pose(new, x, y, rot)
    nets = {str(p[1]): sexpr.first(p, "net") for p in sexpr.find(old, "pad")}
    for pad in sexpr.find(new, "pad"):
        if nets.get(str(pad[1])):
            pad.append(list(nets[str(pad[1])]))
    for prop in sexpr.find(old, "property"):
        if str(prop[1]) in ("Reference", "Footprint"):
            continue
        if sexpr.get_property(new, str(prop[1])):
            sexpr.set_property(new, str(prop[1]), str(prop[2]))
        elif prop[2]:
            new[:] = [c for c in new if not (isinstance(c, list) and c and c[0] == "property" and c[1] == prop[1])] + [prop]
    for tag in ("path", "sheetname", "sheetfile"):
        if sexpr.first(old, tag) and not sexpr.first(new, tag):
            new.append(sexpr.first(old, tag))


def _flip_fp(fp: list[Any]) -> None:
    """Put a footprint on the other side as KiCad does: seen from the front, everything in it is mirrored."""
    pose = _fp_pose(fp)[:3]
    layer_node = sexpr.first(fp, "layer")
    if layer_node and len(layer_node) > 1:
        layer_node[1] = _flip_layer_name(str(layer_node[1]))

    def mirror_y(node: list[Any], *tags: str) -> None:
        for tag in tags:
            for n in sexpr.find(node, tag):
                if len(n) > 2:
                    n[2] = round(-sexpr.as_float(n[2]), 6)

    def turn(node: list[Any]) -> None:
        # Angles are stored as seen on the board, so the footprint's own turn stays and only the part's is reversed.
        at = sexpr.first(node, "at")
        if at and (len(at) > 3 or pose[2]):
            at[3:4] = [round((2 * pose[2] - (sexpr.as_float(at[3]) if len(at) > 3 else 0.0)) % 360.0, 4)]

    _move_fp_zones(fp, pose, pose, mirror=True)
    for child in fp[1:]:
        if not isinstance(child, list) or not child:
            continue
        for tag in ("layer", "layers"):
            names = sexpr.first(child, tag) if child is not layer_node else None
            if names:
                names[1:] = [_flip_layer_name(str(n)) if isinstance(n, str) and not isinstance(n, Sym) else n for n in names[1:]]
        if child[0] == "pad":
            mirror_y(child, "at", "offset")
            mirror_y(sexpr.first(child, "drill") or [], "offset")
            turn(child)
            delta = sexpr.first(child, "rect_delta")
            if delta:
                delta[1] = -sexpr.as_float(delta[1])
            cut = sexpr.first(child, "chamfer")
            if cut:
                swap = {"top_left": "bottom_left", "bottom_left": "top_left", "top_right": "bottom_right", "bottom_right": "top_right"}
                cut[1:] = [Sym(swap.get(str(c), str(c))) for c in cut[1:]]
            for g in (sexpr.first(child, "primitives") or [])[1:]:
                mirror_y(g, "start", "mid", "end", "center")
                mirror_y(sexpr.first(g, "pts") or [], "xy")
        elif child[0] == "property" or str(child[0]).startswith("fp_"):
            mirror_y(child, "at", "start", "mid", "end", "center")
            mirror_y(sexpr.first(child, "pts") or [], "xy")
            eff = sexpr.first(child, "effects")
            if child[0] in ("property", "fp_text") and eff is not None:
                turn(child)
                back = str(sexpr.scalar(child, "layer", "")).startswith("B.")
                just = sexpr.first(eff, "justify")
                if back and just is None:
                    eff.append([Sym("justify"), Sym("mirror")])
                elif back and "mirror" not in just:
                    just.append(Sym("mirror"))
                elif not back and just is not None and "mirror" in just:
                    just[:] = [j for j in just if j != "mirror"]
                    if len(just) == 1:
                        eff.remove(just)


def _make_segment(net: str, a: tuple[float, float], b: tuple[float, float], width: float, layer: str) -> list[Any]:
    return [
        Sym("segment"),
        [Sym("start"), round(a[0], 4), round(a[1], 4)],
        [Sym("end"), round(b[0], 4), round(b[1], 4)],
        [Sym("width"), round(float(width), 4)],
        [Sym("layer"), norm_layer(layer)],
        [Sym("net"), net],
        [Sym("uuid"), sexpr.new_uuid()],
    ]


def _make_via(net: str, x: float, y: float, size: float = 0.45, drill: float = 0.2, layers: tuple[str, str] = ("F.Cu", "B.Cu")) -> list[Any]:
    return [
        Sym("via"),
        [Sym("at"), round(float(x), 4), round(float(y), 4)],
        [Sym("size"), round(float(size), 4)],
        [Sym("drill"), round(float(drill), 4)],
        [Sym("layers"), norm_layer(layers[0]), norm_layer(layers[1])],
        [Sym("net"), net],
        [Sym("uuid"), sexpr.new_uuid()],
    ]


def _make_zone(
    net: str,
    layer: str,
    pts: list[list[float]],
    priority: int = 0,
    clearance: float = 0.2,
    min_thickness: float = 0.2,
    name: str = "",
    thermal: str = "thru_hole_only",
    thermal_gap: float = 0.25,
    thermal_bridge: float = 0.3,
) -> list[Any]:
    connect_node: list[Any] = [Sym("connect_pads")]
    if thermal not in ("thru_hole_only", "all", "solid", "none"):
        raise unknown("thermal", thermal, ("thru_hole_only", "all", "solid", "none"))
    if thermal == "solid":
        connect_node.append(Sym("yes"))
    elif thermal == "thru_hole_only":
        connect_node.append(Sym("thru_hole_only"))
    elif thermal == "none":
        connect_node.append(Sym("no"))
    connect_node.append([Sym("clearance"), round(float(clearance), 4)])

    z: list[Any] = [
        Sym("zone"),
        [Sym("net"), net],
        [Sym("layer"), norm_layer(layer)],
        [Sym("uuid"), sexpr.new_uuid()],
    ]
    if name:
        z.append([Sym("name"), name])
    z.append([Sym("hatch"), Sym("edge"), 0.5])
    if priority:
        z.append([Sym("priority"), int(priority)])
    z.extend([
        connect_node,
        [Sym("min_thickness"), round(float(min_thickness), 4)],
        # Without this KiCad 9 draws every fill half the minimum width too wide, straight into the clearance.
        [Sym("filled_areas_thickness"), Sym("no")],
        [Sym("fill"), [Sym("thermal_gap"), round(float(thermal_gap), 4)], [Sym("thermal_bridge_width"), round(max(float(thermal_bridge), float(min_thickness)), 4)], [Sym("island_removal_mode"), 0]],
        [Sym("polygon"), [Sym("pts"), *[[Sym("xy"), round(float(p[0]), 4), round(float(p[1]), 4)] for p in pts]]],
    ])
    return z


def _make_keepout(
    layers: list[str],
    pts: list[list[float]],
    name: str = "keepout",
    no_tracks: bool = True,
    no_vias: bool = True,
    no_pour: bool = True,
    no_pads: bool = False,
    no_footprints: bool = False,
) -> list[Any]:
    normed = [norm_layer(l) for l in layers]
    layer_node = ([Sym("layer"), normed[0]] if len(normed) == 1 and normed[0] not in ("*.Cu", "F&B.Cu")
                  else [Sym("layers"), *normed])
    return [
        Sym("zone"),
        layer_node,
        [Sym("uuid"), sexpr.new_uuid()],
        [Sym("name"), name],
        [Sym("hatch"), Sym("edge"), 0.5],
        [Sym("connect_pads"), [Sym("clearance"), 0]],
        [Sym("min_thickness"), 0.25],
        [
            Sym("keepout"),
            [Sym("tracks"), Sym("not_allowed" if no_tracks else "allowed")],
            [Sym("vias"), Sym("not_allowed" if no_vias else "allowed")],
            [Sym("pads"), Sym("not_allowed" if no_pads else "allowed")],
            [Sym("copperpour"), Sym("not_allowed" if no_pour else "allowed")],
            [Sym("footprints"), Sym("not_allowed" if no_footprints else "allowed")],
        ],
        [Sym("polygon"), [Sym("pts"), *[[Sym("xy"), round(float(p[0]), 4), round(float(p[1]), 4)] for p in pts]]],
    ]


def _apply_stackup(ast: list[Any], preset: str | None = None, custom_layers: list[dict[str, Any]] | None = None, thickness_mm: float | None = None) -> dict[str, Any]:
    spec = STACKUP_PRESETS.get(preset) if preset else None
    if preset and spec is None:
        raise ValueError(f"Unknown stackup preset {preset!r}. Available: {sorted(STACKUP_PRESETS)}")
    layers_cfg = custom_layers or (spec["layers"] if spec else None)
    if not layers_cfg:
        raise ValueError("Specify preset or custom_layers")

    cu_count = sum(1 for l in layers_cfg if l.get("type") == "copper")
    thick = thickness_mm or (spec["thickness_mm"] if spec else sum(float(l.get("thickness", 0)) for l in layers_cfg))

    # Update copper layers block
    layers_node = sexpr.first(ast, "layers")
    if layers_node:
        cu_names = [l["name"] for l in layers_cfg if l.get("type") == "copper"]
        cu_ids = [0, 4, 6, 8, 10, 12, 14]
        new_cu = []
        for idx, cname in enumerate(cu_names):
            lid = 2 if cname == "B.Cu" else cu_ids[idx]
            ltype = Sym("power") if (cu_count >= 4 and cname in ("In1.Cu", "In4.Cu", "In2.Cu" if cu_count == 4 else "")) else Sym("signal")
            new_cu.append([lid, cname, ltype])
        non_cu = [c for c in layers_node[1:] if isinstance(c, list) and len(c) > 1 and not str(c[1]).endswith(".Cu")]
        layers_node[1:] = new_cu + non_cu

    gen = sexpr.first(ast, "general")
    if gen:
        tn = sexpr.first(gen, "thickness")
        if tn:
            tn[1] = round(thick, 3)

    setup = sexpr.first(ast, "setup")
    if setup is None:
        setup = [Sym("setup")]
        ast.append(setup)
    # Remove old stackup
    setup[:] = [setup[0]] + [c for c in setup[1:] if not (isinstance(c, list) and c and c[0] == "stackup")]

    st_node: list[Any] = [Sym("stackup")]
    st_node.append([Sym("layer"), "F.SilkS", [Sym("type"), "Top Silk Screen"]])
    st_node.append([Sym("layer"), "F.Paste", [Sym("type"), "Top Solder Paste"]])
    st_node.append([Sym("layer"), "F.Mask", [Sym("type"), "Top Solder Mask"], [Sym("thickness"), 0.01]])
    for l in layers_cfg:
        ln: list[Any] = [Sym("layer"), l["name"], [Sym("type"), l["type"]], [Sym("thickness"), float(l["thickness"])]]
        if l.get("material"):
            ln.append([Sym("material"), l["material"]])
        if l.get("epsilon_r"):
            ln.append([Sym("epsilon_r"), float(l["epsilon_r"])])
        if l.get("loss_tangent"):
            ln.append([Sym("loss_tangent"), float(l["loss_tangent"])])
        st_node.append(ln)
    st_node.append([Sym("layer"), "B.Mask", [Sym("type"), "Bottom Solder Mask"], [Sym("thickness"), 0.01]])
    st_node.append([Sym("layer"), "B.Paste", [Sym("type"), "Bottom Solder Paste"]])
    st_node.append([Sym("layer"), "B.SilkS", [Sym("type"), "Bottom Silk Screen"]])
    st_node.append([Sym("copper_finish"), "ENIG"])
    st_node.append([Sym("dielectric_constraints"), Sym("yes")])
    setup.insert(1, st_node)
    return {"preset": preset, "copper_layers": cu_count, "thickness_mm": round(thick, 3)}


def _board_pad_nets(ast: list[Any]) -> set[str]:
    ids = board.net_ids(ast)
    nets: set[str] = set()
    for fp in sexpr.find(ast, "footprint"):
        for pad in sexpr.find(fp, "pad"):
            n = board.net_name(pad, ids)
            if n:
                nets.add(n)
    return nets


_resolve_net = board.resolve


# ------------------------------------------------------------------ Transactional Batch PCB Editor

def _blocked_route(ast: list[Any], net: str, start: Any, end: Any, reached: dict[str, Any], reach: float, corridor: Any, cut: bool, via_reach: float = 0.35, back: dict[str, Any] | None = None) -> dict[str, Any]:
    """Where a route got stuck and on what."""
    at, layer = tuple(reached["at"]), str(reached["layer"])
    things = [i for i in obstacles.collect(ast, outlines=True) if not (cut and i.kind == "pour")]
    shut = back is not None and back.get("at") and back.get("steps", 0) < reached.get("steps", 0)
    rows = obstacles.stuck(things, net, at, layer, tuple(end), reach, via_reach, (tuple(back["at"]), str(back["layer"])) if shut and back else None, tuple(start))
    return {
        "failed_net": net, "start": list(start), "end": list(end), "reason": reached["reason"],
        "closest_point": {"at": [round(v, 3) for v in at], "layer": layer, "mm_to_end": round(math.dist(at, end), 3)},
        **({"from_end": {"at": [round(v, 3) for v in back["at"]], "layer": back["layer"], "mm_to_start": round(math.dist(back["at"], start), 3)}} if shut and back else {}),
        "blocking_obstacles": rows, **({"corridor": list(corridor)} if corridor else {}),
    }


def _cut_pours(ast: list[Any], nets: list[str], lines: list[tuple[list[tuple[float, float]], float, str]], clr: float) -> list[str]:
    """Which pours of other nets these tracks go through."""
    from shapely import LineString
    out = []
    for i in obstacles.collect(ast, outlines=True):
        if i.kind == "pour" and i.net not in nets and any(lay in i.layers and len(p) > 1 and i.shape.dwithin(LineString(p), w / 2 + max(clr, i.clearance)) for p, w, lay in lines):
            out.append(f"the {i.net or 'unconnected'} pour{' ' + i.ref if i.ref else ''} on {min(i.layers)}")
    return list(dict.fromkeys(out))


def _check_diffpair(path: Path, ast: list[Any], pair: tuple[str, str], lines: list[tuple[list[tuple[float, float]], float, str]]) -> tuple[list[dict[str, Any]], list[str]]:
    """What a pair drawn along `lines` would touch by the project's clearances, and the pours it goes through."""
    from shapely import LineString, STRtree
    from .zones import Rules
    rules, seen, rows = Rules(path, ast), set(), []
    things = [i for i in obstacles.collect(ast) if i.kind != "pour" and i.tracks and all(i.is_foreign(n) for n in pair)]
    tree = STRtree([i.shape for i in things])
    for (pts, w, lay), net in zip(lines, pair):
        line = LineString(pts)
        for k in sorted(tree.query(line.buffer(3.0))):
            i = things[k]
            need = w / 2 + i.radius + (0.0 if i.kind == "keepout" else max(rules.between(net, i.net, 0.0, i.kind), i.clearance))
            if lay in i.layers and k not in seen and i.shape.dwithin(line, need - 1e-3):
                seen.add(k)
                hit = line.interpolate(line.project(i.shape.centroid))
                rows.append({**i.describe(), "pair_net": net, "at_track": [round(hit.x, 3), round(hit.y, 3)], "gap_mm": round(max(0.0, i.shape.distance(line) - i.radius - w / 2), 3)})
    return rows, _cut_pours(ast, list(pair), lines, rules.base)


def _repeat_key(node: list[Any]) -> tuple[Any, ...] | None:
    """What makes two board items the same one drawn twice."""
    kind = str(node[0])
    layer = ",".join(sorted(str(x) for x in (sexpr.first(node, "layers") or sexpr.first(node, "layer") or [None])[1:]))
    if kind in ("segment", "arc"):
        ends = sorted(tuple(round(float(v), 4) for v in sexpr.first(node, t)[1:3]) for t in ("start", "end"))
        mid = sexpr.first(node, "mid")
        return (kind, str(sexpr.scalar(node, "net", "")), layer, *ends, float(sexpr.scalar(node, "width", 0)), tuple(map(float, mid[1:3])) if mid else None)
    if kind == "via":
        return (kind, str(sexpr.scalar(node, "net", "")), layer, *(round(float(v), 4) for v in sexpr.first(node, "at")[1:3]), float(sexpr.scalar(node, "size", 0)), float(sexpr.scalar(node, "drill", 0)))
    if kind == "gr_text":
        return (kind, str(node[1]), layer, *(round(float(v), 3) for v in (sexpr.first(node, "at") or [None, 0, 0])[1:3]))
    if kind == "zone" and not teardrops.is_teardrop(node):
        ring = sexpr.first(sexpr.first(node, "polygon") or [], "pts") or []
        ko = sexpr.first(node, "keepout")
        return (kind, str(sexpr.scalar(node, "net", "")), layer, bool(ko), str(sexpr.scalar(node, "name", "")), *((round(float(p[1]), 4), round(float(p[2]), 4)) for p in sexpr.find(ring, "xy")))
    return None


def _drop_repeats(ast: list[Any], start: set[int]) -> int:
    """Leave out what this batch drew exactly where it already was. A pour or keepout drawn again takes the new settings."""
    fresh = [n for n in ast if isinstance(n, list) and n and id(n) not in start and _repeat_key(n)]
    if not fresh:
        return 0
    want = {_repeat_key(n) for n in fresh}
    have: dict[Any, list[Any]] = {}
    for n in ast:
        if isinstance(n, list) and n and id(n) in start and n[0] in ("segment", "arc", "via", "gr_text", "zone"):
            key = _repeat_key(n)
            if key in want:
                have[key] = n
    gone = set()
    for n in fresh:
        old = have.setdefault(_repeat_key(n), n)
        if old is n:
            continue
        gone.add(id(n))
        if n[0] in ("zone", "gr_text"):
            fills = sexpr.find(old, "filled_polygon")
            uid = sexpr.first(old, "uuid")
            old[:] = [uid if isinstance(c, list) and c and c[0] == "uuid" and uid else c for c in n]
            if fills:
                old.extend(fills)
                fill = sexpr.first(old, "fill")
                if fill is not None and "yes" not in fill:
                    fill.insert(1, Sym("yes"))
    ast[:] = [n for n in ast if id(n) not in gone]
    return len(gone)


def edit_pcb_batch(
    cache: safety.ProjectCache,
    ops: list[dict[str, Any]],
    pcb: str | None = None,
    project: str | None = None,
    dry_run: bool = False,
) -> dict[str, Any]:
    """Transactional batch PCB editor: validates all ops on a cloned AST before writing atomically."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    pdir = pcb_path.parent
    ast = cache.clone_ast(pcb_path)
    start = {id(n) for n in ast if isinstance(n, list)}
    bnets = board.all_names(ast)

    errors: list[dict[str, Any]] = []
    warnings: list[str] = []
    counts: dict[str, int] = defaultdict(int)
    route_lengths: dict[str, float] = {}
    unrouted: list[dict[str, Any]] = []
    silkscreen: dict[str, list[str]] = {}
    spatial: _SpatialIndex | None = None

    def _get_spatial() -> _SpatialIndex:
        nonlocal spatial
        if spatial is None:
            spatial = _SpatialIndex(ast)
        return spatial

    kind = ""
    for idx, op in enumerate(ops):
        try:
            if kind in ("place_footprint", "place_pad", "place_constraint", "add_zone", "remove_zone", "add_keepout", "add_teardrops", "route_bus", "via_fence", "set_outline", "match_corner_radii"):
                spatial = None  # the last step moved copper the index does not know about
            kind = str(op.get("op") or "").strip().lower()

            if kind == "set_stackup":
                _apply_stackup(ast, preset=op.get("preset"), custom_layers=op.get("layers"), thickness_mm=op.get("thickness_mm"))
                if op.get("soldermask_color") or op.get("silkscreen_color") or op.get("copper_finish"):
                    _apply_board_colors(
                        ast,
                        soldermask_color=op.get("soldermask_color"),
                        silkscreen_color=op.get("silkscreen_color"),
                        copper_finish=op.get("copper_finish"),
                    )
                counts["stackup_set"] += 1

            elif kind == "set_board_colors":
                _apply_board_colors(
                    ast,
                    soldermask_color=op.get("soldermask_color"),
                    silkscreen_color=op.get("silkscreen_color"),
                    copper_finish=op.get("copper_finish"),
                )
                counts["board_colors_set"] += 1

            elif kind == "copper_thieving":
                if spatial is None:
                    spatial = _SpatialIndex(ast)
                th_res = _apply_copper_thieving(
                    ast,
                    spatial,
                    layers=op.get("layers"),
                    square_mm=float(op.get("square_mm", 0.9)),
                    pitch_mm=float(op.get("pitch_mm", 1.4)),
                    clearance_mm=float(op.get("clearance_mm", 1.2)),
                    high_speed_clearance_mm=float(op.get("high_speed_clearance_mm", 1.8)),
                    isolation_clearance_mm=float(op.get("isolation_clearance_mm", 2.0)),
                    edge_clearance_mm=float(op.get("edge_clearance_mm", 1.0)),
                    exclude_refs=op.get("exclude_refs"),
                    exclude_rects=op.get("exclude_rects"),
                    exclude_margin_mm=float(op.get("exclude_margin_mm", 2.5)),
                    high_speed_nets=op.get("high_speed_nets"),
                    replace=bool(op.get("replace", True)),
                )
                counts["thieving_dots_added"] += th_res["total_dots"]

            elif kind == "tidy_silkscreen":
                if spatial is None:
                    spatial = _SpatialIndex(ast)
                sk_res = _apply_tidy_silkscreen(
                    ast,
                    spatial,
                    small_size_mm=max(float(op.get("small_size_mm", 0.60)), _min_text(pcb_path)),
                    small_thickness_mm=float(op.get("small_thickness_mm", 0.12)),
                    large_size_mm=float(op.get("large_size_mm", 0.85)),
                    large_thickness_mm=float(op.get("large_thickness_mm", 0.15)),
                    hide_crowded=bool(op.get("hide_crowded", False)),
                    tidy_board_text=bool(op.get("tidy_board_text", True)),
                    refs=[heal.ref(ast, r) for r in ([op["refs"]] if isinstance(op["refs"], str) else op["refs"])] if op.get("refs") else None,
                    overflow_to_fab=bool(op.get("overflow_to_fab", False)),
                    min_size_mm=max(0.5, _min_text(pcb_path)),
                )
                silkscreen.update({k: sk_res[k] for k in ("moved_to_fab", "crowded", "kept") if sk_res[k]})
                counts["silk_to_fab"] += len(sk_res["moved_to_fab"])
                counts["silk_clean"] += sk_res["placed_clean"]
                counts["silk_best_effort"] += sk_res["best_effort"]
                counts["silk_hidden"] += sk_res["hidden"]
                counts["board_text_moved"] += sk_res["board_text_moved"]

            elif kind == "stagger_vias":
                selected = [board.resolve(bnets, n) for n in op.get("nets") or []]
                counts["vias_staggered"] += _stagger_vias(
                    ast, float(op.get("offset_mm", 0.4)), float(op.get("clearance_mm", 0.15)),
                    int(op.get("min_run", 6)), selected)
                spatial = None

            elif kind == "beautify_routing":
                protected, minimum = _class_constraints(pcb_path, ast)
                b_res = _apply_beautify_routing(
                    ast,
                    protected_nets=protected,
                    spatial=spatial,
                    prune_stubs=bool(op.get("prune_stubs", True)),
                    prune_vias=bool(op.get("prune_vias", True)),
                    fix_non_45=bool(op.get("fix_non_45", True)),
                    compact_bundles=bool(op.get("compact_bundles", True)),
                    bundle_pitch_mm=float(op.get("bundle_pitch_mm", 0.30)),
                    miter_corners=bool(op.get("miter_corners", True)),
                    min_miter_mm=float(op.get("min_miter_mm", 1.2)),
                    max_miter_mm=float(op.get("max_miter_mm", 2.4)),
                    clearance_mm=max(minimum, float(op.get("clearance_mm", 0.135))),
                    layers=op.get("layers"),
                    nets=op.get("nets"),
                )
                counts["stubs_pruned"] += b_res.get("stubs_pruned", 0)
                counts["vias_pruned"] += b_res.get("vias_pruned", 0)
                counts["trunks_scrunched"] += b_res.get("trunks_scrunched", 0)
                counts["corners_mitered"] += b_res.get("corners_mitered", 0)
                counts["stubby_chamfers_upgraded"] += b_res.get("stubby_chamfers_upgraded", 0)
                spatial = None

            elif kind == "route_bundle":
                # Tightly packed parallel bus router with concentric 45-deg miters
                nets = [_resolve_net(bnets, str(n)) for n in op["nets"]]
                layer = norm_layer(str(op.get("layer", "B.Cu")))
                width = float(op.get("width", 0.14))
                clr_bus = float(op.get("clearance", 0.14))
                pitch = float(op.get("pitch", width + clr_bus))
                miter_mm = float(op.get("miter_mm", 1.6))
                if op.get("clear_existing"):
                    clear_lays = {norm_layer(l) for l in (op.get("clear_layers") or [layer])}
                    net_set_b = set(nets)
                    ast[:] = [
                        c for c in ast
                        if not (
                            isinstance(c, list) and c and c[0] == "segment"
                            and str(sexpr.scalar(c, "net", "")) in net_set_b
                            and str(sexpr.scalar(c, "layer", "")) in clear_lays
                        )
                    ]
                    spatial = None
                raw_center = build_45_path(op["pts"], first=str(op.get("first", "straight")), auto_chamfer=False)
                center = chamfer_90_corners(raw_center, chamfer=miter_mm)
                n_lanes = len(nets)
                start_pads = op.get("start_pads") or []
                end_pads = op.get("end_pads") or []
                stagger_vias = bool(op.get("stagger_vias", False))
                vsz = float(op.get("via_size", 0.40))
                vdr = float(op.get("via_drill", 0.20))

                def _resolve_ep(ep: Any) -> tuple[float, float]:
                    if isinstance(ep, dict) and "ref" in ep and "pad" in ep:
                        return _get_pad_pos(ast, str(ep["ref"]), str(ep["pad"]))[:2]
                    return (float(ep[0]), float(ep[1]))

                lane_paths: list[tuple[str, list[tuple[float, float]]]] = []
                for li, net in enumerate(nets):
                    off = (li - (n_lanes - 1) / 2.0) * pitch
                    pts = offset_polyline(center, off)
                    if li < len(start_pads) and start_pads[li] is not None:
                        s_xy = _resolve_ep(start_pads[li])
                        pts = build_45_path([s_xy, pts[0]], first="straight", auto_chamfer=False)[:-1] + pts
                    if li < len(end_pads) and end_pads[li] is not None:
                        e_xy = _resolve_ep(end_pads[li])
                        pts = pts + build_45_path([pts[-1], e_xy], first="diag", auto_chamfer=False)[1:]
                    pts = _simplify_collinear(pts)
                    lane_paths.append((net, pts))

                if op.get("match_length"):
                    target_len = max(polyline_length(p) for _, p in lane_paths)
                    tol = float(op.get("skew_tol_mm", 0.25))
                    new_lanes = []
                    for net, pts in lane_paths:
                        cur_l = polyline_length(pts)
                        if target_len - cur_l > tol:
                            pts = add_trombone_meander(pts, target_len - cur_l, amplitude=float(op.get("meander_amp", 0.4)))
                        new_lanes.append((net, pts))
                    lane_paths = new_lanes

                if stagger_vias:
                    sp = _get_spatial()
                    # Fan out from the centre lanes first. Each outer lane
                    # diverges earlier, leaving space for the previous via.
                    mid = (n_lanes - 1) / 2
                    for li in sorted(range(n_lanes), key=lambda i: abs(i - mid)):
                        net, pts = lane_paths[li]
                        for end in (False, True):
                            if end:
                                pts.reverse()
                            p, q = pts[:2]
                            length = math.dist(p, q)
                            ux, uy = (p[0]-q[0])/length, (p[1]-q[1])/length
                            step = vsz + clr_bus + 0.05
                            spread = max(0, step - pitch) * (li - mid) * (1 if end else -1)
                            lead = step * (mid - abs(li - mid))
                            for scale in (1, 1.5, 2, 0.5):
                                shift = step * (1 + mid + (li % 2)) * scale
                                if shift < lead + abs(spread):
                                    continue
                                start = (p[0] + ux*shift + uy*spread, p[1] + uy*shift - ux*spread)
                                bend = (p[0]+ux*lead, p[1]+uy*lead)
                                path = _simplify_collinear(([p] if lead else []) + dogleg(bend, start, "diag"))
                                if not sp.is_via_clear(*start, vsz, vdr, net, clr=clr_bus):
                                    continue
                                if not all(sp.is_seg_clear(*a, *b, width, layer, net, clr=clr_bus-1e-6)
                                           for a, b in zip(path, path[1:])):
                                    continue
                                pts[:1] = reversed(path)
                                sp.add_via(*start, vsz, vdr, net)
                                for a, b in zip(path, path[1:]):
                                    sp.add_seg(*a, *b, width, layer, net)
                                break
                            else:
                                raise ValueError(f"No clear via fanout for {net}")
                            if end:
                                pts.reverse()

                for li, (net, pts) in enumerate(lane_paths):
                    for a, b in zip(pts, pts[1:]):
                        if math.hypot(b[0] - a[0], b[1] - a[1]) < 1e-4:
                            continue
                        ast.append(_make_segment(net, a, b, width, layer))
                        if spatial is not None:
                            spatial.add_seg(a[0], a[1], b[0], b[1], width, layer, net)
                        counts["segments_added"] += 1
                    if stagger_vias and pts:
                        # Drop staggered vias at bundle endpoints if requested
                        for ep_pt in (pts[0], pts[-1]):
                            ast.append(_make_via(net, ep_pt[0], ep_pt[1], vsz, vdr))
                            counts["vias_added"] += 1
                    route_lengths[net] = round(polyline_length(pts), 3)
                counts["bundles_routed"] += 1

            elif kind == "set_outline":
                x0 = float(op.get("x0", 20.0))
                y0 = float(op.get("y0", 20.0))
                w = float(op["width"])
                h = float(op["height"])
                r = float(op.get("radius", 2.0))
                lw = float(op.get("line_width", 0.1))
                x1, y1 = x0 + w, y0 + h
                if op.get("match_mounting_holes", False):
                    radii_map, _ = _infer_corner_radii(
                        ast, x0, y0, x1, y1,
                        max_inset_mm=float(op.get("max_inset_mm", 15.0)),
                        default_radius_mm=r,
                        min_radius_mm=float(op.get("min_radius_mm", 0.5)),
                        max_asymmetry_mm=float(op.get("max_asymmetry_mm", 0.75)),
                        uniform=bool(op.get("uniform", False)),
                    )
                elif isinstance(op.get("radii"), dict):
                    rd = op["radii"]
                    radii_map = {k: float(rd.get(k, r)) for k in ("tl", "tr", "br", "bl")}
                elif isinstance(op.get("radii"), (list, tuple)) and len(op["radii"]) == 4:
                    radii_map = {k: float(v) for k, v in zip(("tl", "tr", "br", "bl"), op["radii"])}
                else:
                    radii_map = {"tl": r, "tr": r, "br": r, "bl": r}
                _emit_rounded_outline(ast, x0, y0, x1, y1, radii_map, lw=lw, replace=bool(op.get("replace", True)))
                counts["outline_set"] += 1

            elif kind == "match_corner_radii":
                _apply_match_corner_radii(
                    ast,
                    max_inset_mm=float(op.get("max_inset_mm", 15.0)),
                    default_radius_mm=float(op.get("default_radius_mm", 2.0)),
                    min_radius_mm=float(op.get("min_radius_mm", 0.5)),
                    max_asymmetry_mm=float(op.get("max_asymmetry_mm", 0.75)),
                    uniform=bool(op.get("uniform", False)),
                    line_width=float(op.get("line_width", 0.1)),
                )
                counts["outline_set"] += 1

            elif kind == "place_footprint":
                ref = str(op["ref"])
                fp = _find_fp(ast, ref)
                fp_id = str(op.get("fp_id") or "")
                if fp is None and not fp_id:
                    raise KeyError(f"Footprint {ref!r} not on board; pass fp_id to add it")
                if fp is None or fp_id and str(fp[1]) != fp_id:
                    before = fp
                    fp = libraries.load_footprint_ast(fp_id, pdir)
                    fp[:] = [fp[0], fp_id, [Sym("uuid"), sexpr.new_uuid(f"fp:{ref}")]] + [
                        c for c in fp[2:]
                        if not (isinstance(c, list) and c and c[0] in ("version", "generator", "generator_version", "uuid"))
                    ]
                    sexpr.refresh_uuids(fp, force=True)
                    fp[2][1] = sexpr.new_uuid(f"fp:{ref}")
                    sexpr.set_property(fp, "Reference", ref, hide=False)
                    if before is None:
                        ast.append(fp)
                    else:
                        _take_over(before, fp)  # another land pattern for the same part
                        ast[next(i for i, c in enumerate(ast) if c is before)] = fp
                        warnings.append(f"{ref} changed from {before[1]} to {fp_id}")
                        spatial = None
                if op.get("value"):
                    sexpr.set_property(fp, "Value", str(op["value"]), hide=False)
                for pnum, net in (op.get("pad_nets") or {}).items():
                    for pad in sexpr.find(fp, "pad"):
                        if len(pad) > 1 and str(pad[1]) == str(pnum):
                            pad[:] = [c for c in pad if not (isinstance(c, list) and c and c[0] == "net")]
                            pad.append([Sym("net"), board.resolve(bnets, str(net))])
                if op.get("side") == "B" and str(sexpr.scalar(fp, "layer", "F.Cu")) == "F.Cu":
                    _flip_fp(fp)
                elif op.get("side") == "F" and str(sexpr.scalar(fp, "layer", "F.Cu")) == "B.Cu":
                    _flip_fp(fp)
                _set_fp_pose(fp, float(op["x"]), float(op["y"]), op.get("rot"))
                if op.get("hide_value"):
                    for prop in sexpr.find(fp, "property"):
                        if len(prop) >= 3 and str(prop[1]) == "Value":
                            eff = sexpr.first(prop, "effects")
                            if eff and sexpr.first(eff, "hide") is None:
                                eff.append([Sym("hide"), Sym("yes")])
                if op.get("ref_at"):
                    ra = op["ref_at"]
                    for prop in sexpr.find(fp, "property"):
                        if len(prop) >= 3 and str(prop[1]) == "Reference":
                            atn = sexpr.first(prop, "at")
                            if atn:
                                atn[:] = [Sym("at"), round(float(ra[0]), 3), round(float(ra[1]), 3), round(float(ra[2]) if len(ra) > 2 else 0, 1)]
                    x0, y0, x1, y1 = _fp_bbox_world(fp)
                    if max(abs(float(ra[0])), abs(float(ra[1]))) > max(x1 - x0, y1 - y0) + 5:
                        warnings.append(f"{ref}'s label is {math.hypot(float(ra[0]), float(ra[1])):.0f} mm from the part: ref_at is [dx, dy, rot] from the part's centre as the unturned part has them, not a place on the board")
                counts["footprints_placed"] += 1

            elif kind == "place_pad":
                # Place footprint so pad `pad` lands at exact (x, y)
                ref = str(op["ref"])
                fp = _find_fp(ast, ref)
                if fp is None:
                    raise KeyError(f"Footprint {ref!r} not found")
                tx, ty = float(op["x"]), float(op["y"])
                _set_fp_pose(fp, tx, ty, op.get("rot"))
                px, py, _ = _get_pad_pos(ast, ref, str(op["pad"]))
                _set_fp_pose(fp, 2 * tx - px, 2 * ty - py, None)
                counts["footprints_placed"] += 1

            elif kind == "place_constraint":
                mode = str(op["mode"]).lower()
                refs = [str(r) for r in op.get("refs") or []]
                fps = []
                for r in refs:
                    f = _find_fp(ast, r)
                    if f is None:
                        raise KeyError(f"Footprint {r!r} not found")
                    fps.append((r, f))
                if mode == "align_x":
                    x_val = float(op["x"]) if "x" in op else _fp_pose(fps[0][1])[0]
                    for _, f in fps:
                        _, fy, _, _ = _fp_pose(f)
                        _set_fp_pose(f, x_val, fy, op.get("rot"))
                elif mode == "align_y":
                    y_val = float(op["y"]) if "y" in op else _fp_pose(fps[0][1])[1]
                    for _, f in fps:
                        fx, _, _, _ = _fp_pose(f)
                        _set_fp_pose(f, fx, y_val, op.get("rot"))
                elif mode == "distribute_x":
                    x0 = float(op["start_x"])
                    pitch = float(op["pitch"])
                    y_val = float(op["y"])
                    for i, (_, f) in enumerate(fps):
                        _set_fp_pose(f, x0 + i * pitch, y_val, op.get("rot"))
                elif mode == "distribute_y":
                    y0 = float(op["start_y"])
                    pitch = float(op["pitch"])
                    x_val = float(op["x"])
                    for i, (_, f) in enumerate(fps):
                        _set_fp_pose(f, x_val, y0 + i * pitch, op.get("rot"))
                elif mode == "relative":
                    anchor_ref = str(op["anchor"])
                    if op.get("anchor_pad"):
                        ax, ay, _ = _get_pad_pos(ast, anchor_ref, str(op["anchor_pad"]))
                    else:
                        af = _find_fp(ast, anchor_ref)
                        if af is None:
                            raise KeyError(f"Anchor footprint {anchor_ref!r} not found")
                        ax, ay, _, _ = _fp_pose(af)
                    dx, dy = float(op.get("dx", 0)), float(op.get("dy", 0))
                    for _, f in fps:
                        _set_fp_pose(f, ax + dx, ay + dy, op.get("rot"))
                elif mode == "grid":
                    x0, y0 = float(op["x0"]), float(op["y0"])
                    cols = int(op["cols"])
                    px, py = float(op["pitch_x"]), float(op["pitch_y"])
                    for i, (_, f) in enumerate(fps):
                        _set_fp_pose(f, x0 + (i % cols) * px, y0 + (i // cols) * py, op.get("rot"))
                else:
                    raise ValueError(f"Unknown place_constraint mode: {mode!r}")
                counts["footprints_placed"] += len(fps)

            elif kind == "route_track":
                net = _resolve_net(bnets, str(op["net"]))
                layer = norm_layer(str(op.get("layer", "F.Cu")))
                width = float(op.get("width", 0.15))
                raw_pts = op["pts"]
                # Allow pad endpoint references like {"ref": "U1", "pad": "5"} inside pts!
                resolved: list[Any] = []
                for pt in raw_pts:
                    if isinstance(pt, dict) and "ref" in pt and "pad" in pt:
                        px, py, _ = _get_pad_pos(ast, str(pt["ref"]), str(pt["pad"]))
                        resolved.append([px, py])
                    else:
                        resolved.append(pt)
                pts = build_45_path(resolved, first=str(op.get("first", "straight"))) if op.get("auto_45", True) else [(float(p[0]), float(p[1])) for p in resolved]
                issues = check_polyline_angles(pts, allow_arbitrary=bool(op.get("allow_arbitrary", False)))
                if issues and not op.get("allow_sharp", False):
                    raise ValueError(f"Track {net}: " + "; ".join(issues))
                for a, b in zip(pts, pts[1:]):
                    ast.append(_make_segment(net, a, b, width, layer))
                    if spatial is not None:
                        spatial.add_seg(a[0], a[1], b[0], b[1], width, layer, net)
                    counts["segments_added"] += 1
                route_lengths[net] = round(route_lengths.get(net, 0.0) + polyline_length(pts), 3)

            elif kind == "route_diffpair":
                net_p = _resolve_net(bnets, str(op["net_p"]))
                net_n = _resolve_net(bnets, str(op["net_n"]))
                layer = norm_layer(str(op.get("layer", "F.Cu")))
                width = float(op.get("width", 0.15))
                gap = float(op.get("gap", 0.15))
                center = build_45_path(op["pts"], first=str(op.get("first", "straight")))
                half_pitch = (width + gap) / 2.0
                # Auto-orient +half_pitch vs -half_pitch to match start_p/start_n side (never cross P/N!)
                p_sign = 1.0
                p0_xy = None
                n0_xy = None
                if op.get("start_p"):
                    sp = op["start_p"]
                    p0_xy = _get_pad_pos(ast, sp["ref"], sp["pad"])[:2] if isinstance(sp, dict) else (float(sp[0]), float(sp[1]))
                if op.get("start_n"):
                    sn = op["start_n"]
                    n0_xy = _get_pad_pos(ast, sn["ref"], sn["pad"])[:2] if isinstance(sn, dict) else (float(sn[0]), float(sn[1]))
                if p0_xy is not None and n0_xy is not None and len(center) >= 2:
                    dx0, dy0 = center[1][0] - center[0][0], center[1][1] - center[0][1]
                    l0 = math.hypot(dx0, dy0)
                    if l0 > 1e-6:
                        nx0, ny0 = dy0 / l0, -dx0 / l0
                        if (p0_xy[0] - n0_xy[0]) * nx0 + (p0_xy[1] - n0_xy[1]) * ny0 < 0:
                            p_sign = -1.0
                pts_p = offset_polyline(center, p_sign * half_pitch)
                pts_n = offset_polyline(center, -p_sign * half_pitch)
                # Optional start/end pad connections
                if p0_xy is not None:
                    pts_p = build_45_path([p0_xy, pts_p[0]], first="straight")[:-1] + pts_p
                if n0_xy is not None:
                    pts_n = build_45_path([n0_xy, pts_n[0]], first="straight")[:-1] + pts_n
                if op.get("end_p"):
                    ep = op["end_p"]
                    p1 = _get_pad_pos(ast, ep["ref"], ep["pad"])[:2] if isinstance(ep, dict) else (float(ep[0]), float(ep[1]))
                    pts_p = pts_p + build_45_path([pts_p[-1], p1], first="diag")[1:]
                if op.get("end_n"):
                    en = op["end_n"]
                    n1 = _get_pad_pos(ast, en["ref"], en["pad"])[:2] if isinstance(en, dict) else (float(en[0]), float(en[1]))
                    pts_n = pts_n + build_45_path([pts_n[-1], n1], first="diag")[1:]

                # Optional intra-pair length matching via outward-only 45-degree trombone meander
                if op.get("match_length", True):
                    lp, ln = polyline_length(pts_p), polyline_length(pts_n)
                    skew = abs(lp - ln)
                    tol = float(op.get("skew_tol_mm", 0.15))
                    if skew > tol:
                        amp = float(op.get("meander_amp", 0.5))
                        if lp < ln:
                            pts_p = add_trombone_meander(pts_p, ln - lp, amplitude=amp, side=p_sign)
                        else:
                            pts_n = add_trombone_meander(pts_n, lp - ln, amplitude=amp, side=-p_sign)

                hits, cut_nets = _check_diffpair(pcb_path, ast, (net_p, net_n), [(pts_p, width, layer), (pts_n, width, layer)])
                if hits and not op.get("force"):
                    raise NeutronError(f"route_diffpair {net_p}/{net_n} would touch {obstacles.sentence(hits)}. Move pts round it, or pass force=True to draw it anyway",
                                       failed_net=hits[0]["pair_net"], closest_point={"at": hits[0]["at_track"], "layer": layer}, blocking_obstacles=hits[:8])
                if hits:
                    warnings.append(f"{net_p}/{net_n} drawn although it touches {obstacles.sentence(hits)}")
                if cut_nets:
                    warnings.append(f"{net_p}/{net_n} goes through {', '.join(cut_nets)}. Run nt.fill_zones() so that it keeps its clearance.")
                for net, pts in ((net_p, pts_p), (net_n, pts_n)):
                    for a, b in zip(pts, pts[1:]):
                        ast.append(_make_segment(net, a, b, width, layer))
                        if spatial is not None:
                            spatial.add_seg(*a, *b, width, layer, net)
                        counts["segments_added"] += 1
                    route_lengths[net] = round(polyline_length(pts), 3)
                counts["diffpairs_routed"] += 1

            elif kind == "route_bus":
                nets = [_resolve_net(bnets, str(n)) for n in op["nets"]]
                layer = norm_layer(str(op.get("layer", "F.Cu")))
                width = float(op.get("width", 0.127))
                pitch = float(op.get("pitch", 0.28))
                center = build_45_path(op["pts"], first=str(op.get("first", "straight")))
                n_lanes = len(nets)
                lane_paths: list[tuple[str, list[tuple[float, float]]]] = []
                for li, net in enumerate(nets):
                    off = (li - (n_lanes - 1) / 2.0) * pitch
                    pts = offset_polyline(center, off)
                    lane_paths.append((net, pts))
                if op.get("match_length"):
                    target_len = max(polyline_length(p) for _, p in lane_paths)
                    tol = float(op.get("skew_tol_mm", 0.25))
                    new_lanes = []
                    for net, pts in lane_paths:
                        cur_l = polyline_length(pts)
                        if target_len - cur_l > tol:
                            pts = add_trombone_meander(pts, target_len - cur_l, amplitude=float(op.get("meander_amp", 0.4)))
                        new_lanes.append((net, pts))
                    lane_paths = new_lanes
                for net, pts in lane_paths:
                    for a, b in zip(pts, pts[1:]):
                        ast.append(_make_segment(net, a, b, width, layer))
                        counts["segments_added"] += 1
                    route_lengths[net] = round(polyline_length(pts), 3)
                counts["buses_routed"] += 1

            elif kind == "add_via":
                vnet = _resolve_net(bnets, str(op["net"]))
                vx, vy = float(op["x"]), float(op["y"])
                vsz, vdr = float(op.get("size", 0.45)), float(op.get("drill", 0.2))
                ast.append(_make_via(vnet, vx, vy, vsz, vdr, tuple(op.get("layers", ("F.Cu", "B.Cu")))))
                if spatial is not None:
                    spatial.add_via(vx, vy, vsz, vdr, vnet)
                counts["vias_added"] += 1

            elif kind == "stub_via":
                ref = str(op["ref"])
                pad_num = str(op["pad"])
                px, py, pad_net = _get_pad_pos(ast, ref, pad_num)
                net = _resolve_net(bnets, str(op.get("net") or pad_net))
                if not net:
                    raise ValueError(f"Pad {ref}.{pad_num} has no net; pass `net`")
                fp_obj = _find_fp(ast, ref)
                default_layer = str(sexpr.scalar(fp_obj, "layer", "F.Cu")) if fp_obj else "F.Cu"
                layer = norm_layer(str(op.get("layer", default_layer)))
                direction = str(op.get("dir", "N")).upper()
                dist = float(op.get("dist", 0.75))
                w = float(op.get("width", 0.2))
                vsz = float(op.get("size", 0.45))
                vdr = float(op.get("drill", 0.2))
                dmap = {"N": (0, -1), "S": (0, 1), "E": (1, 0), "W": (-1, 0), "NE": (0.7071, -0.7071), "NW": (-0.7071, -0.7071), "SE": (0.7071, 0.7071), "SW": (-0.7071, 0.7071)}
                if direction == "AUTO":
                    sp_idx = _get_spatial()
                    clr = float(op.get("clearance", 0.20))
                    radii = op.get("radii") or [0.75, 0.95, 1.2, 1.5, 1.85, 2.2]
                    pref = op.get("prefer_dirs") or ["N", "S", "E", "W", "NE", "NW", "SE", "SW"]
                    chosen = None
                    for rad in radii:
                        for dname in pref:
                            ddx, ddy = dmap[dname.upper()]
                            cx_v, cy_v = round(px + ddx * float(rad), 4), round(py + ddy * float(rad), 4)
                            if sp_idx.is_via_clear(cx_v, cy_v, vsz, vdr, net, clr=clr) and sp_idx.is_seg_clear(px, py, cx_v, cy_v, w, layer, net, clr=max(0.15, clr - 0.03)):
                                chosen = (cx_v, cy_v)
                                break
                        if chosen is not None:
                            break
                    if chosen is None:
                        if op.get("skip_if_blocked"):
                            continue
                        raise ValueError(f"No collision-free stub_via site around {ref}.{pad_num} ({net}) at ({px},{py})")
                    vx, vy = chosen
                else:
                    dx, dy = dmap[direction]
                    vx, vy = round(px + dx * dist, 4), round(py + dy * dist, 4)
                ast.append(_make_segment(net, (px, py), (vx, vy), w, layer))
                ast.append(_make_via(net, vx, vy, vsz, vdr))
                if spatial is not None:
                    spatial.add_seg(px, py, vx, vy, w, layer, net)
                    spatial.add_via(vx, vy, vsz, vdr, net)
                counts["segments_added"] += 1
                counts["vias_added"] += 1

            elif kind == "route_guided":
                net = _resolve_net(bnets, str(op["net"]))
                if "from_pad" in op:
                    ref, pnum = str(op["from_pad"]).split(".", 1)
                    sx, sy, _ = _get_pad_pos(ast, ref, pnum)
                    start_pt = (sx, sy)
                else:
                    start_pt = (float(op["start"][0]), float(op["start"][1]))
                if "to_pad" in op:
                    ref, pnum = str(op["to_pad"]).split(".", 1)
                    ex, ey, _ = _get_pad_pos(ast, ref, pnum)
                    end_pt = (ex, ey)
                else:
                    end_pt = (float(op["end"][0]), float(op["end"][1]))
                w = float(op.get("width", 0.14))
                clr = float(op.get("clearance", 0.132))
                copper = board.copper_layers(ast)
                layers = op.get("layers") or [l for l in ("F.Cu", "In2.Cu", "B.Cu") if l in copper]
                corridor = tuple(float(c) for c in op["corridor"]) if op.get("corridor") else None
                grid = float(op.get("grid", 0.45))
                vsz = float(op.get("via_size", 0.40))
                vdr = float(op.get("via_drill", 0.20))
                pours = str(op.get("pours") or "auto")
                if pours not in ("auto", "avoid", "cut"):
                    raise unknown("pours", pours, ("auto", "avoid", "cut"))
                sp_idx = _get_spatial()
                sp_idx.count_unfilled(ast)
                res_route, reached = None, {}
                for sp_idx.cut_pours in {"auto": (False, True), "avoid": (False,), "cut": (True,)}[pours]:
                    if sp_idx.cut_pours and pours == "auto" and not (sp_idx.fills or sp_idx.unfilled):
                        break
                    res_route = _route_guided(
                        sp_idx, net, start_pt, end_pt, width=w, clr=clr, layers=layers,
                        start_layers=op.get("start_layers"), end_layers=op.get("end_layers"),
                        corridor=corridor, grid=grid, via_size=vsz, via_drill=vdr,
                        via_cost=float(op.get("via_cost", 14.0)),
                        bend_cost=float(op.get("bend_cost", 1.2)),
                        max_expansions=int(op.get("max_expansions", 40000)),
                        via_in_pad=bool(op.get("via_in_pad", False)), reached=reached,
                    )
                    if res_route is not None:
                        break
                cut = sp_idx.cut_pours
                sp_idx.cut_pours = False
                sp_idx.unfilled.clear()
                if res_route is None:
                    back: dict[str, Any] = {}
                    if not str(reached.get("reason", "")).startswith("stopped"):  # which side is shut in?
                        _route_guided(sp_idx, net, end_pt, start_pt, width=w, clr=clr, layers=layers, start_layers=op.get("end_layers"), end_layers=op.get("start_layers"), corridor=corridor, grid=grid,
                                      via_size=vsz, via_drill=vdr, max_expansions=int(op.get("max_expansions", 40000)), via_in_pad=bool(op.get("via_in_pad", False)), reached=back)
                    why = _blocked_route(ast, net, start_pt, end_pt, reached, w / 2 + clr, corridor, pours != "avoid", vsz / 2 + clr, back)
                    if op.get("skip_if_blocked"):
                        warnings.append(f"op[{idx}] route_guided {net}: {reached['reason']}")
                        unrouted.append(why)
                    else:
                        near = why["closest_point"]
                        raise NeutronError(
                            f"route_guided found no path for {net} from {list(start_pt)} to {list(end_pt)}: {why['reason']}. It got to {near['at']} on {near['layer']}, {near['mm_to_end']} mm short"
                            + (f". In the way: {obstacles.sentence(why['blocking_obstacles'])}" if why["blocking_obstacles"] else ""), **why)
                else:
                    runs, rvias = res_route
                    if op.get("from_pad") and op.get("to_pad") and (have := timing.already_routed(ast, net, str(op["from_pad"]), str(op["to_pad"]), sum(polyline_length(p) for _, p in runs))) is not None:
                        counts["already_there"] += 1
                        route_lengths[net] = round(route_lengths.get(net, 0.0) + have, 3)
                        continue
                    if cut:
                        cut_nets = _cut_pours(ast, [net], [(p, w, lay) for lay, p in runs], clr)
                        if cut_nets:
                            warnings.append(f"{net} goes through {', '.join(cut_nets)}. Run nt.fill_zones() so that it keeps its clearance.")
                    tot_len = 0.0
                    for rlay, rpts in runs:
                        for a, b in zip(rpts, rpts[1:]):
                            if math.hypot(b[0] - a[0], b[1] - a[1]) < 1e-4:
                                continue
                            ast.append(_make_segment(net, a, b, w, rlay))
                            sp_idx.add_seg(a[0], a[1], b[0], b[1], w, rlay, net)
                            counts["segments_added"] += 1
                            tot_len += math.hypot(b[0] - a[0], b[1] - a[1])
                    for vx, vy in rvias:
                        ast.append(_make_via(net, vx, vy, vsz, vdr))
                        sp_idx.add_via(vx, vy, vsz, vdr, net)
                        counts["vias_added"] += 1
                    route_lengths[net] = round(route_lengths.get(net, 0.0) + tot_len, 3)

            elif kind == "via_stitch":
                # Staggered via stitching grid (never a straight slot-creating line!)
                net = _resolve_net(bnets, str(op.get("net", "GND")))
                x0, y0, x1, y1 = float(op["x0"]), float(op["y0"]), float(op["x1"]), float(op["y1"])
                pitch = float(op.get("pitch", 3.0))
                size = float(op.get("size", 0.45))
                drill = float(op.get("drill", 0.2))
                stagger = bool(op.get("stagger", True))
                skip_col = bool(op.get("skip_collisions", True))
                clr = float(op.get("clearance", 0.25))
                sp_idx = _get_spatial() if skip_col else None
                row = 0
                y = y0
                while y <= y1 + 1e-4:
                    x_start = x0 + (pitch / 2.0 if (stagger and row % 2 == 1) else 0.0)
                    x = x_start
                    while x <= x1 + 1e-4:
                        if sp_idx is None or sp_idx.is_via_clear(x, y, size, drill, net, clr=clr):
                            ast.append(_make_via(net, x, y, size, drill))
                            if sp_idx is not None:
                                sp_idx.add_via(x, y, size, drill, net)
                            counts["vias_added"] += 1
                        x += pitch
                    y += pitch
                    row += 1

            elif kind == "via_fence":
                # Staggered via fence flanking a polyline path (e.g., 1000BASE-T1 differential pair shielding)
                net = _resolve_net(bnets, str(op.get("net", "GND")))
                pts = [(float(p[0]), float(p[1])) for p in op["pts"]]
                offset = float(op.get("offset", 0.9))
                pitch = float(op.get("pitch", 2.0))
                size = float(op.get("size", 0.45))
                drill = float(op.get("drill", 0.2))
                sides = op.get("sides", [-1, 1])
                for sidx, side in enumerate(sides):
                    off_pts = offset_polyline(pts, offset * side)
                    # Stagger opposite side by half pitch!
                    rem = (pitch / 2.0) if (sidx % 2 == 1) else 0.0
                    for a, b in zip(off_pts, off_pts[1:]):
                        dx, dy = b[0] - a[0], b[1] - a[1]
                        seg_l = math.hypot(dx, dy)
                        if seg_l < 1e-4:
                            continue
                        t = rem
                        while t <= seg_l + 1e-4:
                            ast.append(_make_via(net, a[0] + dx * t / seg_l, a[1] + dy * t / seg_l, size, drill))
                            counts["vias_added"] += 1
                            t += pitch
                        rem = t - seg_l

            elif kind == "add_zone":
                zname = str(op.get("name", ""))
                if zname and op.get("replace"):
                    ast[:] = [c for c in ast if not (isinstance(c, list) and c and c[0] == "zone" and str(sexpr.scalar(c, "name", "")) == zname)]
                ast.append(_make_zone(
                    _resolve_net(bnets, str(op["net"])),
                    str(op["layer"]),
                    op["pts"],
                    priority=int(op.get("priority", 0)),
                    clearance=float(op.get("clearance", 0.2)),
                    min_thickness=float(op.get("min_thickness", 0.2)),
                    name=zname,
                    thermal=str(op.get("thermal", "thru_hole_only")),
                    thermal_gap=float(op.get("thermal_gap", 0.25)),
                    thermal_bridge=float(op.get("thermal_bridge", 0.3)),
                ))
                counts["zones_added"] += 1

            elif kind == "remove_zone":
                zname = str(op["name"])
                before = len(ast)
                ast[:] = [c for c in ast if not (isinstance(c, list) and c and c[0] == "zone" and str(sexpr.scalar(c, "name", "")) == zname)]
                counts["zones_removed"] += before - len(ast)

            elif kind == "add_keepout":
                layers = op.get("layers") or [op.get("layer", "F.Cu")]
                ast.append(_make_keepout(
                    layers,
                    op["pts"],
                    name=str(op.get("name", "keepout")),
                    no_tracks=bool(op.get("no_tracks", True)),
                    no_vias=bool(op.get("no_vias", True)),
                    no_pour=bool(op.get("no_pour", True)),
                    no_pads=bool(op.get("no_pads", False)),
                    no_footprints=bool(op.get("no_footprints", False)),
                ))
                counts["keepouts_added"] += 1

            elif kind == "add_teardrops":
                t_res = teardrops.apply(
                    ast, nets=op.get("nets"), layers=op.get("layers"), length_ratio=float(op.get("length_ratio", 0.5)),
                    max_length_mm=float(op.get("max_length_mm", 1.0)), width_ratio=float(op.get("width_ratio", 1.0)),
                    max_width_mm=float(op.get("max_width_mm", 2.0)), clearance_mm=float(op["clearance_mm"]) if op.get("clearance_mm") is not None else max(0.15, _class_constraints(pcb_path, ast)[1]),
                    replace=bool(op.get("replace", True)))
                counts["teardrops_added"] += t_res["added"]
                counts["teardrops_blocked"] += t_res["blocked"]
                counts["teardrops_replaced"] += t_res["removed"]

            elif kind == "add_text":
                tlayer, size = norm_layer(str(op.get("layer", "F.SilkS"))), float(op.get("size", 1.0))
                effects = [Sym("effects"), [Sym("font"), [Sym("size"), size, size], [Sym("thickness"), float(op.get("thickness", 0.15))]]]
                just = [Sym(j) for j in str(op.get("justify") or "").split() if j in ("left", "right", "top", "bottom")]
                if tlayer.startswith("B."):
                    just.append(Sym("mirror"))  # read from the back
                if just:
                    effects.append([Sym("justify"), *just])
                node = [
                    Sym("gr_text"), str(op["text"]), [Sym("at"), round(float(op["x"]), 3), round(float(op["y"]), 3), float(op.get("rot", 0))],
                    [Sym("layer"), tlayer], [Sym("uuid"), sexpr.new_uuid(f"text:{op['tag']}" if op.get("tag") else None)], effects,
                ]
                old = next((t for t in sexpr.find(ast, "gr_text") if op.get("tag") and sexpr.scalar(t, "uuid") == node[4][1]), None)
                if old is None:
                    ast.append(node)
                    counts["text_added"] += 1
                elif old != node:
                    old[:] = node
                    counts["text_updated"] += 1

            elif kind == "clear_routing":
                # Optionally clear tracks/vias/zones for a specific net or all nets
                target_net = board.resolve(bnets, op["net"]) if op.get("net") else None
                tags = set(op.get("types") or ["segment", "via"])
                before = len(ast)
                ast[:] = [
                    c for c in ast
                    if not (
                        isinstance(c, list) and c and c[0] in tags
                        and (target_net is None or str(sexpr.scalar(c, "net", "")) == str(target_net))
                    )
                ]
                counts["items_cleared"] += before - len(ast)
                spatial = None

            else:
                raise ValueError(f"Unknown PCB op: {kind!r}")

        except Exception as exc:
            errors.append({"index": idx, "op": op.get("op"), "error": str(exc.args[0]) if isinstance(exc, KeyError) and exc.args else str(exc), **(exc.data if isinstance(exc, NeutronError) else {})})

    if errors:
        return {"ok": False, "applied": False, "errors": errors, "total_ops": len(ops)}

    repeated = _drop_repeats(ast, start)
    if repeated:
        counts["already_there"] += repeated  # a script run again: the same copper, once

    if dry_run:
        return strip_empty({"ok": True, "dry_run": True, "applied": False, "delta": dict(counts), "lengths_mm": route_lengths, "unrouted": unrouted, "silkscreen": silkscreen, "warnings": warnings})

    _, cp_id = cache.save(pcb_path, ast, checkpoint_label=f"pcb_edit ({len(ops)} ops)", project_dir=pdir)
    return strip_empty({
        "ok": True,
        "applied": True,
        "file": pcb_path.name,
        "checkpoint": cp_id,
        "delta": dict(counts),
        "lengths_mm": route_lengths if len(route_lengths) <= 20 else None,
        "unrouted": unrouted,
        "silkscreen": silkscreen,  # labels that did not find a free spot
        "warnings": warnings,
    })


# ------------------------------------------------------------------ PCB Query & Analytics

def board_bbox(ast: list[Any]) -> list[float] | None:
    """Compute [x0, y0, x1, y1] bounding box of Edge.Cuts geometry."""
    xs, ys = [], []
    for c in ast[1:]:
        if not isinstance(c, list) or not c or c[0] not in ("gr_line", "gr_arc", "gr_rect"):
            continue
        if str(sexpr.scalar(c, "layer", "")) != "Edge.Cuts":
            continue
        for tag in ("start", "end", "mid"):
            pt = sexpr.first(c, tag)
            if pt and len(pt) >= 3:
                xs.append(sexpr.as_float(pt[1]))
                ys.append(sexpr.as_float(pt[2]))
    if not xs:
        return None
    return [round(min(xs), 3), round(min(ys), 3), round(max(xs), 3), round(max(ys), 3)]


def pcb_summary(cache: safety.ProjectCache, pcb: str | None = None, project: str | None = None) -> dict[str, Any]:
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast
    layers_node = sexpr.first(ast, "layers")
    cu_layers = [str(c[1]) for c in (layers_node[1:] if layers_node else []) if isinstance(c, list) and len(c) > 1 and str(c[1]).endswith(".Cu")]
    fps = sexpr.find(ast, "footprint")
    segs = sexpr.find(ast, "segment")
    vias = sexpr.find(ast, "via")
    zones = sexpr.find(ast, "zone")
    keepouts = sum(1 for z in zones if sexpr.first(z, "keepout") is not None)
    nets = set()
    for fp in fps:
        for pad in sexpr.find(fp, "pad"):
            n = str(sexpr.scalar(pad, "net", ""))
            if n:
                nets.add(n)
    bbox = board_bbox(ast)
    dims = [round(bbox[2] - bbox[0], 2), round(bbox[3] - bbox[1], 2)] if bbox else None
    return strip_empty({
        "file": pcb_path.name,
        "copper_layers": cu_layers,
        "bbox_mm": bbox,
        "size_mm": dims,
        "footprints": len(fps),
        "nets": len(nets),
        "segments": len(segs),
        "vias": len(vias),
        "zones": len(zones) - keepouts,
        "keepouts": keepouts,
    })


def list_footprints(cache: safety.ProjectCache, pcb: str | None = None, project: str | None = None, filter_str: str | None = None, offset: int = 0, limit: int = 50) -> dict[str, Any]:
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast
    rows = []
    for fp in sexpr.find(ast, "footprint"):
        x, y, rot, layer = _fp_pose(fp)
        rows.append({
            "ref": sexpr.get_property(fp, "Reference"),
            "value": sexpr.get_property(fp, "Value"),
            "fp": str(fp[1]) if len(fp) > 1 else "",
            "at": [round(x, 3), round(y, 3), round(rot, 1)],
            "layer": layer,
            "pads": len(sexpr.find(fp, "pad")),
        })
    rows.sort(key=lambda r: r["ref"])
    return paginate(rows, offset=offset, limit=limit, filter_str=filter_str)


def get_footprint_pads(cache: safety.ProjectCache, refs: list[str], pcb: str | None = None, project: str | None = None) -> dict[str, Any]:
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast
    out = {}
    missing = []
    for ref in refs:
        fp = _find_fp(ast, ref)
        if fp is None:
            missing.append(ref)
            continue
        x, y, rot, layer = _fp_pose(fp)
        pads = []
        for p in sexpr.find(fp, "pad"):
            wx, wy = _pad_world_pos(fp, p)
            sz = sexpr.first(p, "size")
            pads.append({
                "num": str(p[1]) if len(p) > 1 else "",
                **strip_empty({
                    "net": str(sexpr.scalar(p, "net", "")),
                    "at": [wx, wy],
                    "size": [round(sexpr.as_float(sz[1]), 3), round(sexpr.as_float(sz[2]), 3)] if sz else None,
                }),
            })
        out[ref] = {"at": [round(x, 3), round(y, 3), round(rot, 1)], "layer": layer, "pads": pads}
    res: dict[str, Any] = {"footprints": out}
    if missing:
        res["missing"] = missing
    return res


_extract_net_name = board.net_name


def pcb_net_stats(cache: safety.ProjectCache, nets: list[str] | None = None, pcb: str | None = None, project: str | None = None, filter_str: str | None = None, offset: int = 0, limit: int = 50, v_outer: float = 0.17, v_inner: float = 0.15) -> dict[str, Any]:
    """Compute per-net routed trace length, via count, pad count, and diff-pair P/N skew."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast
    pad_counts: dict[str, int] = defaultdict(int)
    lengths: dict[str, float] = defaultdict(float)
    via_counts: dict[str, int] = defaultdict(int)
    layers_used: dict[str, set[str]] = defaultdict(set)

    # Map KiCad 8/9 top-level `(net <id> "<name>")` if present
    id_to_name: dict[str, str] = {}
    for net_decl in sexpr.find(ast, "net"):
        if len(net_decl) >= 3:
            id_to_name[str(net_decl[1])] = str(net_decl[2])

    for fp in sexpr.find(ast, "footprint"):
        for pad in sexpr.find(fp, "pad"):
            n = _extract_net_name(pad, id_to_name)
            if n:
                pad_counts[n] += 1
    for seg in board.tracks(ast):
        n = _extract_net_name(seg, id_to_name)
        if n:
            lengths[n] += board.track_path(seg)[1]
            layers_used[n].add(str(sexpr.scalar(seg, "layer", "")))
    for via in sexpr.find(ast, "via"):
        n = _extract_net_name(via, id_to_name)
        if n:
            via_counts[n] += 1

    all_nets = sorted(set(pad_counts) | set(lengths) | set(via_counts))
    if nets:
        want = {board.resolve(set(all_nets), n) for n in nets}
        missing = sorted(want - lengths.keys())
        if missing:
            return {"ok": False, "error": "No routed segments", "missing_nets": missing}
        all_nets = sorted(want)
    paths = timing.paths(ast, set(all_nets), v_outer, v_inner)
    rows = []
    for n in all_nets:
        path = paths.get(n)
        row = dict(net=n, pads=pad_counts[n], vias=via_counts[n], layers=sorted(layers_used[n]),
                   total_track_mm=round(lengths[n], 3), length_mm=round(lengths[n], 3),
                   basis="unresolved")
        if path:
            row.update({k: round(v, 4) if isinstance(v, float) else v
                        for k, v in path.items() if k != "indices"})
        rows.append(row)
    skews = []
    for p, n in board.pairs(set(all_nets)):
        if p not in paths or n not in paths:
            skews.append(dict(pair=p, error="No connected pin-to-pin path"))
            continue
        a, b = paths[p], paths[n]
        skews.append(dict(pair=p.removesuffix("_P"), len_p_mm=round(a["length_mm"], 3),
                          len_n_mm=round(b["length_mm"], 3),
                          skew_mm=round(abs(a["length_mm"] - b["length_mm"]), 4),
                          skew_ps=round(abs(a["delay_ps"] - b["delay_ps"]), 4)))
    res = paginate(rows, offset=offset, limit=limit, filter_str=filter_str)
    if skews:
        res["diffpair_skews"] = skews
    return res


def pcb_copper_thieving(
    cache: safety.ProjectCache,
    layers: list[str] | None = None,
    square_mm: float = 0.9,
    pitch_mm: float = 1.4,
    clearance_mm: float = 1.2,
    high_speed_clearance_mm: float = 1.8,
    isolation_clearance_mm: float = 2.0,
    edge_clearance_mm: float = 1.0,
    exclude_refs: list[str] | None = None,
    exclude_rects: list[list[float]] | None = None,
    exclude_margin_mm: float = 2.5,
    high_speed_nets: list[str] | None = None,
    replace: bool = True,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Generate a discrete square-dot copper thieving grid on outer layers."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    pdir = cache.project_dir(project) if project else pcb_path.parent
    ast = cache.clone_ast(pcb_path)
    spatial = _SpatialIndex(ast)
    res = _apply_copper_thieving(
        ast,
        spatial,
        layers=layers,
        square_mm=square_mm,
        pitch_mm=pitch_mm,
        clearance_mm=clearance_mm,
        high_speed_clearance_mm=high_speed_clearance_mm,
        isolation_clearance_mm=isolation_clearance_mm,
        edge_clearance_mm=edge_clearance_mm,
        exclude_refs=exclude_refs,
        exclude_rects=exclude_rects,
        exclude_margin_mm=exclude_margin_mm,
        high_speed_nets=high_speed_nets,
        replace=replace,
    )
    if dry_run:
        return {"ok": True, "dry_run": True, "applied": False, **res}
    _, cp_id = cache.save(pcb_path, ast, checkpoint_label="pcb_copper_thieving", project_dir=pdir)
    return {"ok": True, "applied": True, "file": pcb_path.name, "checkpoint": cp_id, **res}


def pcb_tidy_silkscreen(
    cache: safety.ProjectCache,
    small_size_mm: float = 0.60,
    small_thickness_mm: float = 0.12,
    large_size_mm: float = 0.85,
    large_thickness_mm: float = 0.15,
    hide_crowded: bool = False,
    tidy_board_text: bool = True,
    refs: list[str] | None = None,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Reposition and cleanly size Reference & board silkscreen labels to avoid pads, holes, and overlaps."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    pdir = cache.project_dir(project) if project else pcb_path.parent
    ast = cache.clone_ast(pcb_path)
    spatial = _SpatialIndex(ast)
    res = _apply_tidy_silkscreen(
        ast,
        spatial,
        small_size_mm=max(small_size_mm, _min_text(pcb_path)),
        small_thickness_mm=small_thickness_mm,
        large_size_mm=large_size_mm,
        large_thickness_mm=large_thickness_mm,
        hide_crowded=hide_crowded,
        tidy_board_text=tidy_board_text,
        refs=refs,
    )
    if dry_run:
        return {"ok": True, "dry_run": True, "applied": False, **res}
    _, cp_id = cache.save(pcb_path, ast, checkpoint_label="pcb_tidy_silkscreen", project_dir=pdir)
    return {"ok": True, "applied": True, "file": pcb_path.name, "checkpoint": cp_id, **res}


def pcb_beautify_routing(
    cache: safety.ProjectCache,
    prune_stubs: bool = True,
    prune_vias: bool = True,
    fix_non_45: bool = True,
    compact_bundles: bool = True,
    bundle_pitch_mm: float = 0.30,
    miter_corners: bool = True,
    min_miter_mm: float = 1.2,
    max_miter_mm: float = 2.4,
    clearance_mm: float = 0.135,
    layers: list[str] | None = None,
    nets: list[str] | None = None,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Prune dangling stubs/vias, fix non-45° segs, scrunch parallel bundles, and apply generous 135° miters."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    pdir = cache.project_dir(project) if project else pcb_path.parent
    ast = cache.clone_ast(pcb_path)
    protected, minimum = _class_constraints(pcb_path, ast)
    res = _apply_beautify_routing(
        ast,
        protected_nets=protected,
        prune_stubs=prune_stubs,
        prune_vias=prune_vias,
        fix_non_45=fix_non_45,
        compact_bundles=compact_bundles,
        bundle_pitch_mm=bundle_pitch_mm,
        miter_corners=miter_corners,
        min_miter_mm=min_miter_mm,
        max_miter_mm=max_miter_mm,
        clearance_mm=max(minimum, clearance_mm),
        layers=layers,
        nets=nets,
    )
    if dry_run:
        return {"ok": True, "dry_run": True, "applied": False, **res}
    _, cp_id = cache.save(pcb_path, ast, checkpoint_label="pcb_beautify_routing", project_dir=pdir)
    return {"ok": True, "applied": True, "file": pcb_path.name, "checkpoint": cp_id, **res}


def _emit_rounded_outline(
    ast: list[Any],
    x0: float,
    y0: float,
    x1: float,
    y1: float,
    radii: dict[str, float],
    lw: float = 0.1,
    replace: bool = True,
) -> dict[str, float]:
    """Emit a closed Edge.Cuts rounded rectangle with independent per-corner radii (tl, tr, br, bl)."""
    if replace:
        ast[:] = [
            c for c in ast
            if not (
                isinstance(c, list) and c
                and c[0] in ("gr_line", "gr_arc", "gr_rect", "gr_poly")
                and str(sexpr.scalar(c, "layer", "")) == "Edge.Cuts"
            )
        ]

    w = max(0.0, x1 - x0)
    h = max(0.0, y1 - y0)
    r_tl = max(0.0, min(float(radii.get("tl", 0.0)), w * 0.5, h * 0.5))
    r_tr = max(0.0, min(float(radii.get("tr", 0.0)), w * 0.5, h * 0.5))
    r_br = max(0.0, min(float(radii.get("br", 0.0)), w * 0.5, h * 0.5))
    r_bl = max(0.0, min(float(radii.get("bl", 0.0)), w * 0.5, h * 0.5))

    def _gr_line(a: tuple[float, float], b: tuple[float, float]) -> None:
        if math.hypot(b[0] - a[0], b[1] - a[1]) < 1e-4:
            return
        ast.append([
            Sym("gr_line"),
            [Sym("start"), round(a[0], 4), round(a[1], 4)],
            [Sym("end"), round(b[0], 4), round(b[1], 4)],
            [Sym("stroke"), [Sym("width"), lw], [Sym("type"), Sym("default")]],
            [Sym("layer"), "Edge.Cuts"],
            [Sym("uuid"), sexpr.new_uuid()],
        ])

    def _gr_arc(a: tuple[float, float], mid: tuple[float, float], b: tuple[float, float]) -> None:
        ast.append([
            Sym("gr_arc"),
            [Sym("start"), round(a[0], 4), round(a[1], 4)],
            [Sym("mid"), round(mid[0], 4), round(mid[1], 4)],
            [Sym("end"), round(b[0], 4), round(b[1], 4)],
            [Sym("stroke"), [Sym("width"), lw], [Sym("type"), Sym("default")]],
            [Sym("layer"), "Edge.Cuts"],
            [Sym("uuid"), sexpr.new_uuid()],
        ])

    c_factor = 1.0 - math.sqrt(0.5)
    # Top edge -> TR corner -> Right edge -> BR corner -> Bottom edge -> BL corner -> Left edge -> TL corner
    _gr_line((x0 + r_tl, y0), (x1 - r_tr, y0))
    if r_tr > 1e-4:
        k = r_tr * c_factor
        _gr_arc((x1 - r_tr, y0), (x1 - k, y0 + k), (x1, y0 + r_tr))
    _gr_line((x1, y0 + r_tr), (x1, y1 - r_br))
    if r_br > 1e-4:
        k = r_br * c_factor
        _gr_arc((x1, y1 - r_br), (x1 - k, y1 - k), (x1 - r_br, y1))
    _gr_line((x1 - r_br, y1), (x0 + r_bl, y1))
    if r_bl > 1e-4:
        k = r_bl * c_factor
        _gr_arc((x0 + r_bl, y1), (x0 + k, y1 - k), (x0, y1 - r_bl))
    _gr_line((x0, y1 - r_bl), (x0, y0 + r_tl))
    if r_tl > 1e-4:
        k = r_tl * c_factor
        _gr_arc((x0, y0 + r_tl), (x0 + k, y0 + k), (x0 + r_tl, y0))

    return {"tl": round(r_tl, 4), "tr": round(r_tr, 4), "br": round(r_br, 4), "bl": round(r_bl, 4)}


def _infer_corner_radii(
    ast: list[Any],
    x0: float,
    y0: float,
    x1: float,
    y1: float,
    max_inset_mm: float = 15.0,
    default_radius_mm: float = 2.0,
    min_radius_mm: float = 0.5,
    max_asymmetry_mm: float = 0.75,
    uniform: bool = False,
) -> tuple[dict[str, float], list[dict[str, Any]]]:
    """Detect corner mounting holes and compute concentric board corner radii."""
    holes: list[dict[str, Any]] = []
    for node in ast[1:]:
        if not isinstance(node, list) or not node or node[0] != "footprint":
            continue
        fp_lib = str(node[1]) if len(node) > 1 else ""
        ref = ""
        for p in node[2:]:
            if isinstance(p, list) and p and p[0] == "property" and len(p) >= 3 and str(p[1]) == "Reference":
                ref = str(p[2])
                break
        at = sexpr.first(node, "at")
        if not at or len(at) < 3:
            continue
        hx, hy = sexpr.as_float(at[1]), sexpr.as_float(at[2])

        # Identify mounting holes by footprint name, refdes, or a large mounting drill (>= 2.0 mm)
        is_mh = ("mountinghole" in fp_lib.lower() or "mounting_hole" in fp_lib.lower())
        if not is_mh and ref:
            ru = ref.upper()
            if (ru.startswith("MH") and ru[2:].isdigit()) or (ru.startswith("H") and ru[1:].isdigit()):
                is_mh = True
        max_drill = 0.0
        outer_r = 0.0
        pad_count = 0
        for p in node[2:]:
            if isinstance(p, list) and p and p[0] == "pad":
                pad_count += 1
                pat = sexpr.first(p, "at")
                px = sexpr.as_float(pat[1]) if pat and len(pat) >= 3 else 0.0
                py = sexpr.as_float(pat[2]) if pat and len(pat) >= 3 else 0.0
                psz = sexpr.first(p, "size")
                pr = max(sexpr.as_float(psz[1]), sexpr.as_float(psz[2])) * 0.5 if psz and len(psz) >= 3 else 0.0
                outer_r = max(outer_r, math.hypot(px, py) + pr)
                dr = sexpr.first(p, "drill")
                if dr and len(dr) >= 2:
                    dval = sexpr.as_float(dr[2]) if str(dr[1]) == "oval" and len(dr) >= 3 else sexpr.as_float(dr[1])
                    max_drill = max(max_drill, dval)
        if not is_mh and max_drill >= 2.0 and pad_count <= 16:
            is_mh = True
        if is_mh:
            holes.append({
                "ref": ref or fp_lib,
                "footprint": fp_lib,
                "x": round(hx, 4),
                "y": round(hy, 4),
                "drill_mm": round(max_drill, 3),
                "outer_radius_mm": round(outer_r, 3),
            })

    corners = {
        "tl": (x0, y0),
        "tr": (x1, y0),
        "br": (x1, y1),
        "bl": (x0, y1),
    }
    radii: dict[str, float] = {}
    details: list[dict[str, Any]] = []
    matched_vals: list[float] = []

    for cname, (cx, cy) in corners.items():
        best: dict[str, Any] | None = None
        best_dist = float("inf")
        for h in holes:
            dx = abs(h["x"] - cx)
            dy = abs(h["y"] - cy)
            if dx <= max_inset_mm and dy <= max_inset_mm and min(dx, dy) >= min_radius_mm:
                d = math.hypot(dx, dy)
                if d < best_dist:
                    best_dist = d
                    best = {**h, "dx": dx, "dy": dy}
        if best is not None and abs(best["dx"] - best["dy"]) <= max_asymmetry_mm:
            r_match = round(min(best["dx"], best["dy"]), 3)
            radii[cname] = r_match
            matched_vals.append(r_match)
            details.append({
                "corner": cname,
                "matched": True,
                "hole_ref": best["ref"],
                "hole_center": [best["x"], best["y"]],
                "inset_xy_mm": [round(best["dx"], 3), round(best["dy"], 3)],
                "matched_radius_mm": r_match,
                "concentric_error_mm": round(abs(best["dx"] - best["dy"]), 4),
                "annular_margin_mm": round(r_match - best["outer_radius_mm"], 3),
            })
        else:
            radii[cname] = round(default_radius_mm, 3)
            details.append({
                "corner": cname,
                "matched": False,
                "hole_ref": best["ref"] if best else None,
                "matched_radius_mm": round(default_radius_mm, 3),
            })

    if uniform and matched_vals:
        u_r = round(min(matched_vals), 3)
        radii = {c: u_r for c in corners}

    return radii, details


def _apply_match_corner_radii(
    ast: list[Any],
    max_inset_mm: float = 15.0,
    default_radius_mm: float = 2.0,
    min_radius_mm: float = 0.5,
    max_asymmetry_mm: float = 0.75,
    uniform: bool = False,
    line_width: float = 0.1,
) -> dict[str, Any]:
    bb = board_bbox(ast)
    if not bb:
        raise ValueError("Board has no Edge.Cuts outline; cannot match corner radii")
    x0, y0, x1, y1 = bb
    radii, details = _infer_corner_radii(
        ast, x0, y0, x1, y1,
        max_inset_mm=max_inset_mm,
        default_radius_mm=default_radius_mm,
        min_radius_mm=min_radius_mm,
        max_asymmetry_mm=max_asymmetry_mm,
        uniform=uniform,
    )
    applied_radii = _emit_rounded_outline(ast, x0, y0, x1, y1, radii, lw=line_width, replace=True)
    return {
        "board_bbox_mm": bb,
        "radii_mm": applied_radii,
        "matched_corners": sum(1 for d in details if d["matched"]),
        "corners": details,
    }


def pcb_match_corner_radii(
    cache: safety.ProjectCache,
    max_inset_mm: float = 15.0,
    default_radius_mm: float = 2.0,
    min_radius_mm: float = 0.5,
    max_asymmetry_mm: float = 0.75,
    uniform: bool = False,
    line_width: float = 0.1,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Concentric-match each PCB corner radius to its corner mounting hole inset for a uniform rim."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    pdir = cache.project_dir(project) if project else pcb_path.parent
    ast = cache.clone_ast(pcb_path)
    res = _apply_match_corner_radii(
        ast,
        max_inset_mm=max_inset_mm,
        default_radius_mm=default_radius_mm,
        min_radius_mm=min_radius_mm,
        max_asymmetry_mm=max_asymmetry_mm,
        uniform=uniform,
        line_width=line_width,
    )
    if dry_run:
        return {"ok": True, "dry_run": True, "applied": False, **res}
    _, cp_id = cache.save(pcb_path, ast, checkpoint_label="pcb_match_corner_radii", project_dir=pdir)
    return {"ok": True, "applied": True, "file": pcb_path.name, "checkpoint": cp_id, **res}


def spot_near_pad(ast: list[Any], fp: list[Any], target: str, nets: dict[str, str], clearance: float = 0.2, reach: float = 8.0) -> tuple[float, float, float] | dict[str, Any]:
    """Where `fp` fits closest to a pad with its own pad on that net turned to it: (x, y, rot), or what is in the way."""
    from shapely import LineString, Point, union_all
    from shapely.affinity import translate
    ref, num = target.rsplit(".", 1)
    x, y, net = _get_pad_pos(ast, ref, num)
    host = _find_fp(ast, ref)
    layer = str(sexpr.scalar(host, "layer", "F.Cu"))
    items = [i for i in obstacles.collect(ast) if i.kind != "pour" and i.ref.split(".")[0] != sexpr.get_property(fp, "Reference")
             and i.shape.dwithin(Point(x, y), reach + i.radius + 3)]
    lead = next((n for n, v in nets.items() if v == net), None)
    if lead is None:
        raise NeutronError(f"{target} is on {net or 'no net'}, not on {' or '.join(nets.values())}")
    outline, best = board.outline(ast), None
    probe = safety.clone(fp)
    if layer == "B.Cu" and str(sexpr.scalar(probe, "layer", "F.Cu")) == "F.Cu":
        _flip_fp(probe)
    for rot in (0, 90, 180, 270):
        _set_fp_pose(probe, 0.0, 0.0, rot)
        pads = {str(p[1]): board.pad_shape(probe, p) for p in sexpr.find(probe, "pad")}
        whole, end = union_all(list(pads.values())).convex_hull, pads[lead].centroid
        through = any(p[2] == "thru_hole" for p in sexpr.find(probe, "pad"))
        for k in range(1, int(reach / 0.25)):
            if best and k * 0.25 >= best[0] + 1.5:
                break
            for a in range(0, 360, 15):
                cx, cy = round((x + k * 0.25 * math.cos(math.radians(a))) / 0.05) * 0.05, round((y + k * 0.25 * math.sin(math.radians(a))) / 0.05) * 0.05
                to_pad = math.hypot(cx + end.x - x, cy + end.y - y)
                if best and to_pad >= best[0] - 1e-9:
                    continue
                here = translate(whole, cx, cy)
                wire = LineString([(x, y), (cx + end.x, cy + end.y)])
                if outline is not None and not outline.buffer(-0.5).covers(here):
                    continue
                if any((through or layer in i.layers) and (i.tracks or i.copper) and i.shape.dwithin(here, i.radius + max(clearance, i.clearance)) for i in items):
                    continue
                if any(layer in i.layers and i.tracks and i.is_foreign(net) and i.shape.dwithin(wire, i.radius + clearance + 0.1) for i in items):
                    continue
                best = (to_pad, cx, cy, rot)
    if best:
        return round(best[1], 3), round(best[2], 3), float(best[3])
    return {"blocking_obstacles": obstacles.blocking(items, net, Point(x, y), reach / 2, [layer], start=(x, y))}

