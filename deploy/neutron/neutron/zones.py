"""Zone fills: KiCad's own filler where pcbnew can be started, and a plain polygon filler where it cannot.

Both work on a copy and hand back `filled_polygon`s only, so a fill never changes anything else on the board.
"""
from __future__ import annotations

import fnmatch
import functools
import json
import os
import re
import subprocess
import sys
import tempfile
from collections import defaultdict
from pathlib import Path
from typing import Any

from . import board, kicli, obstacles, safety, sexpr, teardrops
from .errors import NeutronError, unknown
from .sexpr import Sym

METHODS = ("auto", "kicad-cli", "pcbnew", "shapely")
# Kept between a fill and foreign copper on top of the rule, for the chords of curved outlines.
SLACK = 0.004
_PROBE = "import pcbnew;print('pcbnew', pcbnew.GetBuildVersion())"
_FILL = """
import sys, pcbnew
b = pcbnew.LoadBoard(sys.argv[1])
if b is None:
    sys.exit("it cannot read this board, which a newer KiCad wrote")
b.BuildConnectivity()
pcbnew.ZONE_FILLER(b).Fill(b.Zones())
pcbnew.SaveBoard(sys.argv[2], b)
print("filled")
"""


# ------------------------------------------------------------------ The file's side of a zone

def pours(ast: list[Any]) -> list[list[Any]]:
    """The copper pours: no keepouts, and no teardrops, which are drawn whole."""
    return [z for z in sexpr.find(ast, "zone") if not sexpr.first(z, "keepout") and not teardrops.is_teardrop(z)]


def normalize(zone: list[Any]) -> None:
    """Mark a zone filled, its polygons being the exact copper. Without that mark KiCad widens them by half the minimum width."""
    exact = sexpr.first(zone, "filled_areas_thickness")
    if exact is not None:
        exact[1:] = [Sym("no")]
    else:
        after = sexpr.first(zone, "min_thickness") or sexpr.first(zone, "connect_pads") or zone[1]
        zone.insert(next(i for i, c in enumerate(zone) if c is after) + 1, [Sym("filled_areas_thickness"), Sym("no")])
    fill = sexpr.first(zone, "fill")
    if fill is not None and "yes" not in fill[1:]:
        fill.insert(1, Sym("yes"))


def _set_fill(zone: list[Any], polys: list[list[Any]]) -> None:
    zone[:] = [c for c in zone if not (isinstance(c, list) and c and c[0] == "filled_polygon")]
    normalize(zone)
    zone.extend(polys)


# ------------------------------------------------------------------ pcbnew

def _pythons() -> list[str]:
    """Interpreters that may have pcbnew: the host's choice, our own, KiCad's bundled one, the system's."""
    found = [
        os.environ.get("NEUTRON_PCBNEW_PYTHON"), sys.executable,
        "/Applications/KiCad/KiCad.app/Contents/Frameworks/Python.framework/Versions/Current/bin/python3",
        "C:/Program Files/KiCad/10.0/bin/python.exe", "C:/Program Files/KiCad/9.0/bin/python.exe", "/usr/bin/python3",
    ]
    return list(dict.fromkeys(p for p in found if p and Path(p).is_file()))


def _run(exe: str, code: str, args: list[str], cwd: str, timeout: float) -> subprocess.CompletedProcess[str]:
    # -I: neither the folder nor PYTHON* variables can put another module in the way.
    return subprocess.run([exe, "-I", "-c", code, *args], cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace",
                          stdin=subprocess.DEVNULL, timeout=timeout, check=False)


@functools.lru_cache(maxsize=4)
def _find_pcbnew(candidates: tuple[str, ...]) -> tuple[str, str] | None:
    for exe in candidates:
        try:
            done = _run(exe, _PROBE, [], tempfile.gettempdir(), 30)
        except (OSError, subprocess.TimeoutExpired):
            continue
        hit = re.search(r"^pcbnew (\S+)", done.stdout, re.M)
        if done.returncode == 0 and hit:
            return exe, hit[1]
    return None


def pcbnew_python() -> tuple[str, str] | None:
    """The interpreter that can import pcbnew and its KiCad version. Looked for once per process."""
    return _find_pcbnew(tuple(_pythons()))


def _fill_kicad(path: Path, ast: list[Any], want: list[list[Any]], timeout: float, how: str) -> str:
    """Fill `want` (zones of `ast`) with KiCad's own filler: kicad-cli 10 or newer, or pcbnew. It only ever sees a copy in a temporary folder."""
    if how == "kicad-cli":
        if (kicli.cli_major() or 0) < 10:
            raise NeutronError("kicad-cli 10 or newer was not found")
        exe, version = "", str(kicli.cli_version())
    else:
        found = pcbnew_python()
        if not found:
            raise NeutronError("no Python with pcbnew was found")
        exe, version = found
    with tempfile.TemporaryDirectory(prefix="neutron-fill-") as td:
        src, out = Path(td) / f"{path.stem}.kicad_pcb", Path(td) / "filled.kicad_pcb"
        src.write_text(sexpr.dump(board.wire_board(ast)) + "\n", encoding="utf-8")
        for suffix in (".kicad_pro", ".kicad_dru"):  # the clearances live in these
            if path.with_suffix(suffix).is_file():
                src.with_suffix(suffix).write_bytes(path.with_suffix(suffix).read_bytes())
        try:
            if how == "kicad-cli":
                done = kicli.run_cli(["pcb", "drc", "--refill-zones", "--save-board", "--format", "json", "-o", str(Path(td) / "drc.json"), str(src)], timeout=timeout)
                out = src
            else:
                done = _run(exe, _FILL, [str(src), str(out)], td, timeout)
        except subprocess.TimeoutExpired:
            raise NeutronError(f"{how} took longer than {timeout:.0f} s") from None
        except OSError as e:
            raise NeutronError(f"{how} could not start: {e.strerror or e}") from None
        if done.returncode or not out.is_file():
            why = (done.stderr or done.stdout).strip().splitlines()
            raise NeutronError(f"{how} {version} could not fill this board: {why[-1][:200] if why else f'exit {done.returncode}'}")
        filled = {str(sexpr.scalar(z, "uuid")): z for z in sexpr.find(sexpr.parse(out.read_text(encoding="utf-8")), "zone")}
    lost = [z for z in want if str(sexpr.scalar(z, "uuid")) not in filled]
    if lost:
        raise NeutronError(f"{how} {version} dropped {len(lost)} of the zones")
    for z in want:
        _set_fill(z, sexpr.find(filled[str(sexpr.scalar(z, "uuid"))], "filled_polygon"))
    return f"{how} {version}"


# ------------------------------------------------------------------ Rules

class Rules:
    """The clearances a fill has to keep, from the project's classes, board minimums and custom rules."""

    def __init__(self, path: Path, ast: list[Any]) -> None:
        pro = path.with_suffix(".kicad_pro")
        data = json.loads(pro.read_text(encoding="utf-8")) if pro.is_file() else {}
        base = data.get("board", {}).get("design_settings", {}).get("rules", {})
        self.base = float(base.get("min_clearance") or 0)
        self.edge = float(base.get("min_copper_edge_clearance", 0.5) or 0)
        self.hole = float(base.get("min_hole_clearance", 0.25) or 0)
        self.classes: dict[str, set[str]] = defaultdict(set)
        ns, names = data.get("net_settings") or {}, board.all_names(ast)
        for n, cls in (ns.get("netclass_assignments") or {}).items():
            for c in cls if isinstance(cls, list) else [cls]:
                self.classes[board.resolve(names, n)].add(str(c))
        for row in ns.get("netclass_patterns") or []:
            for n in names:
                if self._matches(str(row.get("pattern", "")), n):
                    self.classes[n].add(str(row.get("netclass")))
        self.clear = {str(c.get("name")): float(c.get("clearance") or 0) for c in ns.get("classes") or []}
        self.clear.setdefault("Default", 0.2)  # what KiCad starts a project with
        for c in ns.get("classes") or []:
            for n in c.get("nets") or []:
                self.classes[board.resolve(names, n)].add(str(c.get("name")))
        self.custom: list[tuple[str | None, bool, float, str | None]] = []  # class, only across it, mm, only this kind of item
        self.notes: list[str] = []
        dru = path.with_suffix(".kicad_dru")
        if dru.is_file():
            self._read_dru(dru.read_text(encoding="utf-8"))

    @staticmethod
    def _matches(pattern: str, net: str) -> bool:
        if fnmatch.fnmatchcase(net.lstrip("/"), pattern.lstrip("/")):
            return True
        try:
            return bool(re.fullmatch(pattern, net) or re.fullmatch(pattern, net.lstrip("/")))
        except re.error:
            return False

    def _read_dru(self, text: str) -> None:
        for rule in sexpr.find(sexpr.parse("(rules\n" + re.sub(r"(?m)^\s*#.*$", "", text) + "\n)"), "rule"):
            for con in sexpr.find(rule, "constraint"):
                hit = re.fullmatch(r"(\d*\.?\d+)(mm|mil|in)", "".join(map(str, (sexpr.first(con, "min") or [None])[1:])), re.I)
                if con[1] not in ("clearance", "physical_clearance") or not hit:
                    continue
                mm = float(hit[1]) * {"mm": 1, "mil": 0.0254, "in": 25.4}[hit[2].lower()]
                cond = str(sexpr.scalar(rule, "condition", ""))
                named = set(re.findall(r"([AB])\.NetClass\s*==\s*'([^']+)'", cond))
                if len({c for _, c in named}) == 1:
                    side, cls = sorted(named)[0]
                    kind = re.search(rf"{side}\.Type\s*==\s*'(\w+)'", cond)
                    self.custom.append((cls, "!=" in cond, mm, kind[1].lower() if kind else None))
                else:
                    self.custom.append((None, False, mm, None))
                    if cond:
                        self.notes.append(f"rule {rule[1]!r} is kept against all copper; the shapely filler does not evaluate its condition")

    def between(self, a: str, b: str, zone: float, kind: str = "") -> float:
        """The clearance of a pour on net `a` with its own `zone` clearance to an item of `kind` on net `b`."""
        ca, cb = self.classes.get(a) or {"Default"}, self.classes.get(b) or {"Default"}
        out = max(self.base, zone, *(self.clear.get(c, 0.0) for c in ca | cb))
        for cls, across, mm, only in self.custom:
            if only and only != kind:
                continue
            if cls is None or (cls in ca) != (cls in cb) or (not across and cls in ca | cb):
                out = max(out, mm)
        return out


# ------------------------------------------------------------------ Shapely

def _polys(g: Any) -> list[Any]:
    if g.is_empty:
        return []
    return [g] if g.geom_type == "Polygon" else [p for p in getattr(g, "geoms", ()) if p.geom_type == "Polygon" and not p.is_empty]


def fracture(poly: Any) -> list[tuple[float, float]]:
    """One ring without holes, as KiCad stores them: each hole hangs on the copper to its left by a slit of no width."""
    import numpy as np
    ring = np.asarray(poly.exterior.coords)[:-1, :2]
    if not poly.interiors:
        return [(float(x), float(y)) for x, y in ring]
    holes = []
    for h in poly.interiors:
        pts = np.asarray(h.coords)[:-1, :2]
        k = int(np.lexsort((pts[:, 1], pts[:, 0]))[0])
        holes.append(np.vstack([pts[k:], pts[: k + 1]]))  # starts and ends at its leftmost corner
    holes.sort(key=lambda h: (h[0, 0], h[0, 1]))
    # A linked ring: point i goes on to point after[i].
    n = len(ring)
    size = n + sum(len(h) + 2 for h in holes)
    xy, after = np.empty((size, 2)), np.empty(size, dtype=np.int64)
    xy[:n], after[:n] = ring, np.roll(np.arange(n), -1)
    for h in holes:
        hx, hy = h[0]
        a, b = xy[:n], xy[after[:n]]
        dy = b[:, 1] - a[:, 1]
        level = dy == 0
        with np.errstate(divide="ignore", invalid="ignore"):
            cross = np.where(level, np.maximum(a[:, 0], b[:, 0]), a[:, 0] + (hy - a[:, 1]) / dy * (b[:, 0] - a[:, 0]))
        hit = (np.minimum(a[:, 1], b[:, 1]) <= hy) & (hy <= np.maximum(a[:, 1], b[:, 1])) & (cross <= hx + 1e-9)
        if not hit.any():  # a hole outside its own ring: not a polygon Shapely makes
            continue
        i = int(np.argmax(np.where(hit, cross, -np.inf)))
        m = n + len(h) + 2
        xy[n] = xy[m - 1] = (cross[i], hy)
        xy[n + 1 : m - 1] = h
        after[n : m - 1] = np.arange(n + 1, m)
        after[m - 1], after[i], n = after[i], n, m
    out, i = [], 0
    for _ in range(n):
        out.append((float(xy[i, 0]), float(xy[i, 1])))
        i = int(after[i])
    return out


def _spokes(shape: Any, info: dict[str, Any], gap: float, width: float, thin: float, free: Any) -> Any:
    """The bridges of a thermal relief that join a pad to the copper outside its gap: upright or diagonal, whichever gives more."""
    from shapely import box, union_all
    from shapely.affinity import rotate, translate
    w, h = info["size"]
    reach = gap + width / 2 + 0.05
    land, touch = shape.buffer(gap), shape.buffer(0.01)
    around = free.intersection(box(*shape.buffer(max(w, h) + 2 * reach).bounds))
    best: list[Any] = []
    for turn in ((45, 0) if info["round"] else (0, 45)):
        good = []
        for dx, dy, half in ((1, 0, w), (-1, 0, w), (0, 1, h), (0, -1, h)):
            far = half / 2 + reach
            xs = sorted((0, far * dx)) if dx else (-width / 2, width / 2)
            ys = sorted((0, far * dy)) if dy else (-width / 2, width / 2)
            arm = translate(rotate(box(xs[0], ys[0], xs[1], ys[1]), -(info["rot"] + turn), origin=(0, 0)), *info["at"])
            # Other copper may narrow a bridge, as long as the minimum width gets across.
            left = arm.intersection(around).buffer(-thin / 2 + 1e-4).buffer(thin / 2 - 1e-4)
            good += [p for p in _polys(left) if p.intersects(touch) and p.difference(land).area > 1e-3][:1]
        if len(good) > len(best):
            best = good
    return union_all(best) if best else None


def _fill_shapely(path: Path, ast: list[Any], want: list[list[Any]]) -> list[str]:
    """Compute the fills with Shapely: rule clearances, thermal reliefs, priorities, keepouts and islands."""
    from shapely import STRtree, prepare, union_all
    from shapely.geometry.polygon import orient

    out = board.outline(ast)
    if out is None:
        raise NeutronError("Zones need a closed board outline (Edge.Cuts) to be filled. Draw one with nt.set_outline().")
    rules, layers, ids = Rules(path, ast), board.copper_layers(ast), board.net_ids(ast)
    things = [i for i in obstacles.collect(ast) if i.kind != "pour"]
    solids = [i.solid() for i in things]
    inside = out.buffer(-(rules.edge + SLACK))
    tree = STRtree(solids)
    chosen = {id(z) for z in want}
    ordered = sorted(pours(ast), key=lambda z: -int(sexpr.scalar(z, "priority", 0)))
    done: list[tuple[str, str, Any, float]] = []
    for z in ordered:
        net = board.net_name(z, ids)
        con = sexpr.first(z, "connect_pads") or []
        own = float(sexpr.scalar(con, "clearance", 0) or 0)
        mode = next((str(c) for c in con[1:] if not isinstance(c, list)), "thermal")
        thin = float(sexpr.scalar(z, "min_thickness", 0.2))
        fill = sexpr.first(z, "fill") or []
        z_gap, z_bridge = float(sexpr.scalar(fill, "thermal_gap", 0.5)), float(sexpr.scalar(fill, "thermal_bridge_width", 0.5))
        island, small = int(sexpr.scalar(fill, "island_removal_mode", 0)), float(sexpr.scalar(fill, "island_area_min", 0) or 0)
        area0 = union_all([board.polygon(p) for p in sexpr.find(z, "polygon")])
        polys: list[list[Any]] = []
        for layer in sorted(board.layers_of(z, layers), key=layers.index):
            if id(z) not in chosen:
                old = [board.polygon(f) for f in sexpr.find(z, "filled_polygon") if layer in board.layers_of(f, layers, [layer])]
                if old:
                    done.append((net, layer, union_all(old), own))
                    continue  # not asked for: its copper stands as it is
            area = area0.intersection(inside)
            near = [k for k in tree.query(area.buffer(5.0)) if layer in things[k].layers] if not area.is_empty else []
            cut, join, therm = [], [], []
            for k in near:
                item, shape = things[k], solids[k]
                if item.kind == "keepout":
                    if item.copper:
                        cut.append(shape)
                    continue
                if net and net in item.nets:
                    continue  # a net tie's own copper: the pour may run up to it, and joins it at the pad
                if item.net != net or not net or item.kind == "hole":
                    clr = max(rules.between(net, item.net, own, item.kind), item.clearance, rules.hole if item.kind == "hole" else 0.0) + SLACK
                    cut.append(shape.buffer(clr))
                    continue
                how = {0: "no", 1: "thermal", 2: "yes", 3: "thru_hole_only"}.get(int(item.info["zone_connect"])) if "zone_connect" in item.info else mode
                if how == "thru_hole_only":
                    how = "thermal" if item.info.get("through") else "yes"
                if item.kind != "pad" or how == "yes":
                    join.append(shape)
                elif how == "no":
                    cut.append(shape.buffer(max(own, item.clearance) + SLACK))
                else:
                    therm.append((shape, {**item.info, "at": item.at}))
            for n2, l2, g2, c2 in done:
                if l2 == layer and n2 != net:
                    cut.append(g2.buffer(rules.between(net, n2, max(own, c2), "zone") + SLACK))
            free = area.difference(union_all(cut)) if cut else area
            got = free
            if therm:
                # A pad that sits in solid copper of its own net (the vias of an exposed pad) needs no relief.
                solid = union_all(join) if join else None
                if solid is not None:
                    prepare(solid)
                    therm = [t for t in therm if not solid.covers(t[0].buffer(-0.01))]
                prepare(free)
                got = free.difference(union_all([s.buffer(i.get("thermal_gap", z_gap)) for s, i in therm]))
                bridges = [b for s, i in therm if (b := _spokes(s, i, i.get("thermal_gap", z_gap), max(thin + 0.01, i.get("thermal_bridge_width", z_bridge)), thin, free)) is not None]
                got = union_all([got, *bridges]) if bridges else got
                join += [s for s, _ in therm]
            r = thin / 2
            got = got.buffer(-r, quad_segs=8).buffer(r - 0.0005, quad_segs=8).simplify(0.0015)
            touch = union_all(join) if join else None
            keep = [p for p in _polys(got) if p.area > 0.01 and (island == 1 or (touch is not None and p.intersects(touch)) or (island == 2 and p.area >= small))]
            if not keep:
                continue
            done.append((net, layer, union_all(keep), own))
            for p in keep:
                polys.append([Sym("filled_polygon"), [Sym("layer"), layer], [Sym("pts"), *([Sym("xy"), round(x, 5), round(y, 5)] for x, y in fracture(orient(p)))]])
        if id(z) in chosen:
            _set_fill(z, polys)
    return rules.notes


# ------------------------------------------------------------------ The call

def _why_empty(ast: list[Any], z: list[Any], net: str) -> str:
    """Why a zone came out without copper."""
    out, area = board.outline(ast), board.polygon(sexpr.first(z, "polygon"))
    if out is not None and not out.intersects(area):
        return "it lies outside the board outline"
    ids, layers = board.net_ids(ast), board.copper_layers(ast)
    on = board.layers_of(z, layers)
    joins = any(board.net_name(p, ids) == net and (str(p[2]) == "thru_hole" or on & board.layers_of(p, layers)) for fp in sexpr.find(ast, "footprint") for p in sexpr.find(fp, "pad"))
    joins = joins or any(board.net_name(v, ids) == net for v in sexpr.find(ast, "via"))
    return "all of it is within the clearance of other copper, or cut off from every pad of its net" if joins else f"no pad or via of {net or 'its net'} reaches {'/'.join(sorted(on))}"


def fill_zones(cache: safety.ProjectCache, nets: list[str] | None = None, method: str = "auto", pcb: str | None = None, timeout_s: float = 180.0) -> dict[str, Any]:
    """Fill the pours (of some nets) and save the board, all or nothing."""
    if method not in METHODS:
        raise unknown("method", method, METHODS)
    path = cache.resolve_file(".kicad_pcb", explicit_path=pcb)
    with cache.transaction("fill_zones"):
        ast = cache.clone_ast(path)
        ids = board.net_ids(ast)
        want = [z for z in pours(ast) if not nets or board.net_name(z, ids) in nets]
        if not want:
            raise NeutronError(f"No copper pour{' on ' + ', '.join(nets) if nets else ''} to fill. Add one with nt.add_zone().")
        for z in want:
            if sexpr.first(z, "uuid") is None:
                z.insert(1, [Sym("uuid"), sexpr.new_uuid()])
        out: dict[str, Any] = {"filled": 0}
        why, notes = "", []
        if method != "shapely":
            for how in ("kicad-cli", "pcbnew") if method == "auto" else (method,):
                try:
                    out["method"] = _fill_kicad(path, ast, want, timeout_s, how)
                    break
                except NeutronError as e:
                    if method != "auto":
                        raise NeutronError(f"{e}. method='shapely' needs no KiCad.") from None
                    why = "; ".join(w for w in (why, str(e)) if w)
        if "method" not in out:
            notes = _fill_shapely(path, ast, want)
            out["method"] = "shapely"
            if why:
                out["fallback_because"] = why
        cache.save(path, ast, checkpoint_label="fill_zones")
        for txn in safety._OPEN:
            txn.filled[path.resolve()] = ast
        rows, empty = [], []
        for z in want:
            net, name = board.net_name(z, ids), str(sexpr.scalar(z, "name", ""))
            fills = sexpr.find(z, "filled_polygon")
            label = {"net": net, **({"name": name} if name else {}), "layer": "/".join(sorted(board.layers_of(z, board.copper_layers(ast))))}
            if fills:
                rows.append({**label, "area_mm2": round(sum(board.polygon(f).area for f in fills), 1), "pieces": len(fills)})
            else:
                empty.append({**label, "why": _why_empty(ast, z, net)})
        out["filled"] = len(rows)
        out["zones"] = rows
        if empty:
            out["empty"] = empty
        if notes:
            out["notes"] = notes
        return out
