"""Multilayer PCB routing and length matching.

Compile a C++17 A* grid router on first use with clang++ or g++. The router
uses 45-degree steps and bend and via penalties. Length matching inserts
symmetric meanders into straight runs.
"""

from __future__ import annotations

import ctypes
import math
import shutil
import subprocess
import tempfile
from collections import defaultdict
from pathlib import Path
from typing import Any

from . import board, obstacles, pcb as pcb_mod, safety, sexpr, timing, zones
from .errors import unknown

Sym = sexpr.Sym
MAX_STEPS = 4_000_000  # about a second of search; a large board has some five million states
POURS = ("auto", "avoid", "cut")
CUT_COST = 3.0  # what a cell inside a pour costs more, when pours may be cut

_CPP_SRC = r"""
#include <cmath>
#include <cstdint>
#include <functional>
#include <queue>
#include <vector>

struct Node {
    float f;
    float g;
    int32_t idx;
    int8_t dir;
    bool operator>(const Node& o) const { return f > o.f; }
};

extern "C" int astar_3layer(
    int nx, int ny, int nl,
    const uint8_t* blocked,      // nl * nx * ny (1 = blocked for this net)
    const uint8_t* via_blocked,  // nx * ny (1 = via blocked)
    const float* extra,          // nl * nx * ny (added cost of a cell), or null
    int sx, int sy, int start_mask,
    int ex, int ey, int end_mask,
    float bend_penalty,
    float via_penalty,
    int max_expansions,
    int32_t* out_l, int32_t* out_x, int32_t* out_y, int max_out,
    int32_t* info                // steps taken, then layer, x, y of the reached cell nearest to the end
) {
    const int nxy = nx * ny;
    const int total = nl * nxy;
    const float INF = 1e30f;

    std::vector<float> best(total * 9, INF);
    std::vector<int32_t> parent(total * 9, -1);

    auto state_id = [&](int l, int x, int y, int d) -> int32_t {
        return ((l * nxy + y * nx + x) * 9) + d;
    };

    std::priority_queue<Node, std::vector<Node>, std::greater<Node>> pq;
    auto heur = [&](int x, int y) -> float {
        float dx = float(std::abs(ex - x));
        float dy = float(std::abs(ey - y));
        float mn = dx < dy ? dx : dy;
        float mx = dx > dy ? dx : dy;
        return 1.41421356f * mn + (mx - mn);
    };

    for (int l = 0; l < nl; ++l) {
        if ((start_mask & (1 << l)) == 0 || blocked[l*nxy + sy*nx + sx]) continue;
        int32_t sid = state_id(l, sx, sy, 8);
        best[sid] = 0.0f;
        pq.push({heur(sx, sy), 0.0f, l * nxy + sy * nx + sx, 8});
    }

    const int dx8[8] = {1, -1, 0, 0, 1, 1, -1, -1};
    const int dy8[8] = {0, 0, 1, -1, 1, -1, 1, -1};
    const float cost8[8] = {1.0f, 1.0f, 1.0f, 1.0f, 1.41421356f, 1.41421356f, 1.41421356f, 1.41421356f};

    int32_t goal_sid = -1;
    int expansions = 0;
    float nearest = INF;
    info[1] = info[2] = info[3] = -1;

    while (!pq.empty() && expansions < max_expansions) {
        Node cur = pq.top();
        pq.pop();
        int32_t csid = cur.idx * 9 + cur.dir;
        if (cur.g > best[csid] + 1e-5f) continue;
        ++expansions;

        int l = cur.idx / nxy;
        int rem = cur.idx % nxy;
        int y = rem / nx;
        int x = rem % nx;

        float left = heur(x, y);
        if (left < nearest) {
            nearest = left;
            info[1] = l; info[2] = x; info[3] = y;
        }

        if (x == ex && y == ey && (end_mask & (1 << l))) {
            goal_sid = csid;
            break;
        }

        // Planar 8-dir moves
        for (int d = 0; d < 8; ++d) {
            int nx_ = x + dx8[d];
            int ny_ = y + dy8[d];
            if (nx_ < 0 || nx_ >= nx || ny_ < 0 || ny_ >= ny) continue;
            int ncell = l * nxy + ny_ * nx + nx_;
            if (blocked[ncell]) continue;
            float bp = (cur.dir != 8 && cur.dir != d) ? bend_penalty : 0.0f;
            float lpen = (l == 0) ? 0.05f : 0.0f;
            float ng = cur.g + cost8[d] + bp + lpen + (extra ? extra[ncell] : 0.0f);
            int32_t nsid = ncell * 9 + d;
            if (ng < best[nsid]) {
                best[nsid] = ng;
                parent[nsid] = csid;
                pq.push({ng + heur(nx_, ny_), ng, ncell, (int8_t)d});
            }
        }

        // Via layer switch
        if (!(x == sx && y == sy) && !(x == ex && y == ey) && !via_blocked[y * nx + x]) {
            for (int nl_ = 0; nl_ < nl; ++nl_) {
                if (nl_ == l) continue;
                int ncell = nl_ * nxy + y * nx + x;
                if (blocked[ncell]) continue;
                float ng = cur.g + via_penalty;
                int32_t nsid = ncell * 9 + 8;
                if (ng < best[nsid]) {
                    best[nsid] = ng;
                    parent[nsid] = csid;
                    pq.push({ng + heur(x, y), ng, ncell, 8});
                }
            }
        }
    }

    info[0] = expansions;
    if (goal_sid < 0) return pq.empty() ? -1 : -3;  // -3: stopped by max_expansions

    std::vector<int32_t> rev;
    for (int32_t cur = goal_sid; cur >= 0; cur = parent[cur]) {
        rev.push_back(cur / 9);
    }
    int n = (int)rev.size();
    if (n > max_out) return -2;
    for (int i = 0; i < n; ++i) {
        int32_t cell = rev[n - 1 - i];
        int l = cell / nxy;
        int rem = cell % nxy;
        out_l[i] = l;
        out_y[i] = rem / nx;
        out_x[i] = rem % nx;
    }
    return n;
}
"""

_LIB_CACHE: ctypes.CDLL | None = None
_LIB_TRIED = False


def _get_native_lib() -> ctypes.CDLL | None:
    global _LIB_CACHE, _LIB_TRIED
    if _LIB_TRIED:
        return _LIB_CACHE
    _LIB_TRIED = True
    compiler = shutil.which("clang++") or shutil.which("g++")
    if not compiler:
        return None
    # Keep the loaded library in process. Never load binaries left in a shared temp directory.
    with tempfile.TemporaryDirectory(prefix="neutron-router-") as build:
        so_path = Path(build) / "_router_core.so"
        cpp_path = Path(build) / "_router_core.cpp"
        cpp_path.write_text(_CPP_SRC, encoding="utf-8")
        res = subprocess.run(
            [compiler, "-O3", "-std=c++17", "-shared", "-fPIC", str(cpp_path), "-o", str(so_path)],
            capture_output=True, text=True, check=False,
        )
        if res.returncode != 0 or not so_path.exists():
            return None
        try:
            lib = ctypes.CDLL(str(so_path))
        except OSError:
            return None
        lib.astar_3layer.argtypes = [
            ctypes.c_int, ctypes.c_int, ctypes.c_int,
            ctypes.POINTER(ctypes.c_uint8), ctypes.POINTER(ctypes.c_uint8), ctypes.POINTER(ctypes.c_float),
            ctypes.c_int, ctypes.c_int, ctypes.c_int,
            ctypes.c_int, ctypes.c_int, ctypes.c_int,
            ctypes.c_float, ctypes.c_float, ctypes.c_int,
            ctypes.POINTER(ctypes.c_int32), ctypes.POINTER(ctypes.c_int32), ctypes.POINTER(ctypes.c_int32), ctypes.c_int,
            ctypes.POINTER(ctypes.c_int32),
        ]
        lib.astar_3layer.restype = ctypes.c_int
        _LIB_CACHE = lib
    return _LIB_CACHE


def _edge_bbox(ast: list[Any]) -> tuple[float, float, float, float]:
    xs: list[float] = []
    ys: list[float] = []
    for tag in ("gr_line", "gr_rect", "gr_arc"):
        for node in sexpr.find(ast, tag):
            if str(sexpr.scalar(node, "layer", "")) != "Edge.Cuts":
                continue
            for k in ("start", "end", "mid"):
                p = sexpr.first(node, k)
                if p and len(p) >= 3:
                    xs.append(sexpr.as_float(p[1]))
                    ys.append(sexpr.as_float(p[2]))
    if not xs:
        return (0.0, 0.0, 100.0, 100.0)
    return (min(xs), min(ys), max(xs), max(ys))


def route_nets(
    cache: safety.ProjectCache,
    connections: list[dict[str, Any]],
    layers: list[str] | None = None,
    grid_mm: float = 0.25,
    width_mm: float = 0.15,
    clearance_mm: float = 0.15,
    via_size_mm: float = 0.30,
    via_drill_mm: float = 0.15,
    bend_penalty: float = 0.65,
    via_penalty: float = 5.0,
    max_steps: int = MAX_STEPS,
    pours: str = "auto",
    via_in_pad: bool = False,
    atomic: bool = False,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Fast C++-accelerated multi-layer obstacle-aware 45-deg router.

    Each item in `connections`:
      {"net": str, "start": [x, y], "end": [x, y],
       "start_layers": ["F.Cu"] (opt), "end_layers": ["F.Cu"] (opt), "width": float (opt)}

    `pours`: "avoid" keeps off the pours of other nets, filled or not; "cut" goes through them, which their next fill
    makes good; "auto" avoids them and cuts only a connection that has no other way. A failed connection says how far
    it got and what stood in its way.
    """
    if pours not in POURS:
        raise unknown("pours", pours, POURS)
    if max_steps < 1 or grid_mm <= 0:
        raise ValueError("max_steps and grid_mm must be positive")
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.clone_ast(pcb_path)
    copper = board.copper_layers(ast)
    cu_layers = [l for l in (layers or ("F.Cu", "In2.Cu", "B.Cu")) if l in copper]
    if not cu_layers:
        raise unknown("layer", ", ".join(layers or []), copper)
    lidx = {l: i for i, l in enumerate(cu_layers)}
    nl = len(cu_layers)

    import numpy as np
    import shapely as sh

    outline = board.outline(ast)
    bx0, by0, bx1, by1 = outline.bounds if outline is not None else _edge_bbox(ast)
    x0, y0 = bx0 + 0.4, by0 + 0.4
    x1, y1 = bx1 - 0.4, by1 - 0.4
    nx = max(4, int(round((x1 - x0) / grid_mm)) + 1)
    ny = max(4, int(round((y1 - y0) / grid_mm)) + 1)
    nxy = nx * ny

    def gx(x: float) -> int:
        return max(0, min(nx - 1, int(round((x - x0) / grid_mm))))

    def gy(y: float) -> int:
        return max(0, min(ny - 1, int(round((y - y0) / grid_mm))))

    def wx(ix: int) -> float:
        return round(x0 + ix * grid_mm, 4)

    def wy(iy: int) -> float:
        return round(y0 + iy * grid_mm, 4)

    # Physical geometry once. Through-vias see every obstacle, including those with no layer in the planar search.
    items = obstacles.collect(ast, outlines=True)
    terminals: dict[str, list[obstacles.Item]] = defaultdict(list)
    for item in items:
        if item.net and item.kind != "pour":
            terminals[item.net].append(item)

    xs = np.array([wx(i) for i in range(nx)])
    ys = np.array([wy(i) for i in range(ny)])
    # One raster per trace radius and one for the via land. Newly routed copper is added when a raster is used again.
    # A cell holds, for each obstacle there, the nets that may pass it. None stops every net.
    grids: dict[Any, Any] = {}

    def occupancy(radius: float, is_via: bool, pour: bool) -> list[Any]:
        key = radius, is_via, pour
        if key not in grids:
            cells = [defaultdict(set) for _ in range(1 if is_via else nl)]
            if outline is not None and not pour:
                inside = sh.intersects_xy(outline.buffer(-0.4 - radius), xs, ys[:, None])
                for cell in np.flatnonzero(~inside):
                    for layer in cells:
                        layer[int(cell)].add(None)
            grids[key] = cells, 0
        cells, done = grids[key]
        for item in items[done:]:
            if (item.kind == "pour") != pour or not (item.vias if is_via else item.tracks):
                continue
            indices = [0] if is_via else [lidx[l] for l in item.layers if l in lidx]
            if not indices:
                continue
            margin = radius + item.radius + max(clearance_mm, item.clearance)
            a, b, c, d = item.shape.bounds
            xlo, xhi = gx(a - margin), gx(c + margin) + 1
            ylo, yhi = gy(b - margin), gy(d + margin) + 1
            if pour:
                near = sh.intersects_xy(item.shape.buffer(margin), xs[xlo:xhi], ys[ylo:yhi][:, None])
            else:
                near = sh.dwithin(item.shape, sh.points(*np.meshgrid(xs[xlo:xhi], ys[ylo:yhi])), margin - 1e-8)
            iy, ix = np.nonzero(near)
            # A via in a pad drains its solder, whoever's pad it is; a second via in a via is a broken drill.
            shut = item.kind in ("keepout", "hole") or (is_via and (item.kind == "via" or (item.kind == "pad" and not via_in_pad)))
            names = () if shut else (item.net, *item.nets)
            for cell in ((iy + ylo) * nx + ix + xlo).tolist():
                for l in indices:
                    cells[l][cell].add(names)
        grids[key] = cells, len(items)
        return cells

    def shut_for(names: Any, net: str) -> bool:
        return any(n is None or net not in n for n in names)

    def fault(shape: Any, radius: float, layer: int | None, net: str, cut: bool) -> Any:
        """What a finished piece would touch: an obstacle, "edge", or None. Snapping to the grid can bring one too near."""
        if outline is not None and (not outline.covers(shape) or outline.boundary.distance(shape) < radius + 0.4 - 1e-8):
            return "edge"
        for item in items:
            if item.kind == "pour" and cut:
                continue
            if layer is None:
                if not item.vias or not (item.is_foreign(net) or item.kind == "via" or (item.kind == "pad" and not via_in_pad)):
                    continue
            elif not item.tracks or not item.is_foreign(net) or cu_layers[layer] not in item.layers:
                continue
            if shape.dwithin(item.shape, radius + item.radius + max(clearance_mm, item.clearance) - 1e-8):
                return item
        return None

    native = _get_native_lib()
    if native is None:
        raise RuntimeError("Routing requires a working C++17 compiler (clang++ or g++).")
    routed: list[dict[str, Any]] = []
    failed: list[dict[str, Any]] = []
    new_nodes: list[Any] = []
    max_out = max(4096, nx + ny)
    out_l, out_x, out_y = ((ctypes.c_int32 * max_out)() for _ in range(3))
    info = (ctypes.c_int32 * 4)()
    names = board.all_names(ast)

    def search(net: str, w: float, s_ls: list[int], e_ls: list[int], s: tuple[int, int], e: tuple[int, int], cut: bool) -> int:
        blk, vblk = np.zeros(nl * nxy, np.uint8), np.zeros(nxy, np.uint8)
        extra = None
        for l, cells in enumerate(occupancy(w / 2, False, False)):
            blk[[l * nxy + c for c, who in cells.items() if shut_for(who, net)]] = 1
        vblk[[c for c, who in occupancy(via_size_mm / 2, True, False)[0].items() if shut_for(who, net)]] = 1
        inside = [[c for c, who in cells.items() if shut_for(who, net)] for cells in occupancy(w / 2, False, True)]
        if cut:
            extra = np.zeros(nl * nxy, np.float32)
            for l, cells in enumerate(inside):
                extra[[l * nxy + c for c in cells]] = CUT_COST
        else:
            for l, cells in enumerate(inside):
                blk[[l * nxy + c for c in cells]] = 1
            vblk[[c for c, who in occupancy(via_size_mm / 2, True, True)[0].items() if shut_for(who, net)]] = 1
        return int(native.astar_3layer(
            nx, ny, nl,
            blk.ctypes.data_as(ctypes.POINTER(ctypes.c_uint8)), vblk.ctypes.data_as(ctypes.POINTER(ctypes.c_uint8)),
            extra.ctypes.data_as(ctypes.POINTER(ctypes.c_float)) if extra is not None else None,
            *s, sum(1 << l for l in s_ls), *e, sum(1 << l for l in e_ls),
            float(bend_penalty), float(via_penalty), int(max_steps), out_l, out_x, out_y, max_out, info,
        ))

    for conn in connections:
        net = board.resolve(names, str(conn["net"]))
        sp = (float(conn["start"][0]), float(conn["start"][1]))
        ep = (float(conn["end"][0]), float(conn["end"][1]))
        w = float(conn.get("width", width_mm))
        s, e = (gx(sp[0]), gy(sp[1])), (gx(ep[0]), gy(ep[1]))
        reach = w / 2 + clearance_mm

        def endpoints(key: str, pos: tuple[float, float]) -> list[int]:
            if key in conn:
                return [lidx[l] for l in conn[key] if l in lidx]
            point = sh.Point(pos)
            hits = [t.layers for t in terminals[net] if t.shape.dwithin(point, t.radius + 1e-6)]
            return sorted({lidx[l] for ls in hits for l in ls if l in lidx}) if hits else [0]

        def fail(reason: str, at: tuple[float, float] = sp, layer: int | None = None, found: list[dict[str, Any]] | None = None, **more: Any) -> None:
            on = [cu_layers[layer]] if layer is not None else cu_layers
            line = sh.LineString([at, ep]) if at != ep else sh.Point(at)
            seen = [i for i in items if not (i.kind == "pour" and pours == "cut")]
            failed.append({
                "failed_net": net, "net": net, "start": list(sp), "end": list(ep), "reason": reason,
                "closest_point": {"at": [round(v, 3) for v in at], "layer": cu_layers[layer] if layer is not None else cu_layers[0], "mm_to_end": round(math.dist(at, ep), 3)},
                "blocking_obstacles": found if found is not None else obstacles.blocking(seen, net, line, reach, on, start=at), **more,
            })

        s_ls, e_ls = endpoints("start_layers", sp), endpoints("end_layers", ep)
        if not s_ls or not e_ls:
            end = "start" if not s_ls else "end"
            fail(f"the {end} has no copper on {', '.join(cu_layers)}; add its layer to layers", found=[])
            continue
        runs: list[tuple[int, list[tuple[float, float]]]] = []
        pending: list[tuple[Any, float, int | None]] = []
        cut = pours == "cut"
        for cut in {"auto": (False, True), "avoid": (False,), "cut": (True,)}[pours]:
            cnt = search(net, w, s_ls, e_ls, s, e, cut)
            if cnt <= 0:
                continue
            path = [(int(out_l[i]), int(out_x[i]), int(out_y[i])) for i in range(cnt)]
            runs, pending = _pieces(path, wx, wy, sp, ep, w, via_size_mm)
            wrong = next(((shape, f) for shape, radius, l in pending if (f := fault(shape, radius, l, net, cut)) is not None), None)
            if wrong is None:
                break
            cnt, runs = 0, []
        if not runs:
            if cnt == 0:
                shape, what = wrong
                near = shape.centroid
                fail("the path is too close to something once its ends leave the grid; a smaller grid_mm may fit", (near.x, near.y),
                     found=[{"kind": "edge", "at": [round(near.x, 3), round(near.y, 3)]}] if what == "edge" else [what.describe(shape)])
            elif info[1] < 0:
                l = s_ls[0]
                fail("the start is boxed in: no free cell of the grid under it", sp, l, found=obstacles.blocking(items, net, sh.Point(wx(s[0]), wy(s[1])), reach, [cu_layers[i] for i in s_ls], start=sp))
            else:
                at = (wx(info[2]), wy(info[3]))
                why = f"stopped after max_steps={max_steps}" if cnt == -3 else "the path has too many corners for the search" if cnt == -2 else "no way through"
                layer, steps, more, back = info[1], int(info[0]), {"hint": "raise max_steps, or give a coarser grid_mm"} if cnt == -3 else {}, None
                if cnt == 0 or cnt == -1:  # which side is shut in?
                    search(net, w, e_ls, s_ls, e, s, cut)
                    if 0 <= info[1] and info[0] < steps:
                        back = ((wx(info[2]), wy(info[3])), cu_layers[info[1]])
                        more["from_end"] = {"at": [round(v, 3) for v in back[0]], "layer": back[1], "mm_to_start": round(math.dist(back[0], sp), 3)}
                seen = [i for i in items if not (i.kind == "pour" and pours != "avoid")]
                fail(why, at, layer, found=obstacles.stuck(seen, net, at, cu_layers[layer], ep, reach, via_size_mm / 2 + clearance_mm, back, sp), steps=steps, **more)
            continue

        length = sum(shape.length for shape, _, l in pending if l is not None)
        if conn.get("pads") and (have := timing.already_routed(ast, net, *conn["pads"], length)) is not None:
            routed.append({"net": net, "segments": 0, "vias": 0, "length_mm": round(have, 3), "already_there": True})
            continue
        nodes: list[Any] = []
        for idx, (l, pts) in enumerate(runs):
            nodes += [pcb_mod._make_segment(net, a, b, w, cu_layers[l]) for a, b in zip(pts, pts[1:])]
            if idx + 1 < len(runs):
                nodes.append(pcb_mod._make_via(net, *pts[-1], via_size_mm, via_drill_mm))
        crossed = {}
        if cut:
            for item in items:
                if item.kind == "pour" and item.is_foreign(net) and any((l is None or cu_layers[l] in item.layers) and shape.dwithin(item.shape, radius + max(clearance_mm, item.clearance)) for shape, radius, l in pending):
                    crossed[item.ref, item.net, *item.layers] = {"net": item.net, "layer": min(item.layers), **({"name": item.ref} if item.ref else {})}
        new_nodes += nodes
        for shape, radius, l in pending:
            new = obstacles.Item("via" if l is None else "track", net, shape, radius, frozenset(copper if l is None else [cu_layers[l]]), at=(shape.x, shape.y) if l is None else None)
            items.append(new)
            terminals[net].append(new)
        routed.append({
            "net": net, "segments": sum(n[0] == "segment" for n in nodes), "vias": sum(n[0] == "via" for n in nodes),
            "length_mm": round(sum(shape.length for shape, _, l in pending if l is not None), 3), **({"cut_pours": list(crossed.values())} if crossed else {}),
        })

    cp = None
    keep = new_nodes and not dry_run and not (atomic and failed)
    if keep:
        ast.extend(new_nodes)
        _, cp = cache.save(pcb_path, ast, checkpoint_label="route_nets", project_dir=pcb_path.parent)
    out = {
        "ok": len(failed) == 0,
        "native_cpp": native is not None,
        "dry_run": dry_run,
        "checkpoint": cp,
        "routed_count": len(routed),
        "failed_count": len(failed),
        "routed": routed,
        "failed": failed,
    }
    if atomic and failed:
        out["kept"] = "nothing: atomic=True and a connection failed"
    if any("cut_pours" in r for r in routed):
        out["note"] = "Tracks go through pours of other nets. Run nt.fill_zones() so that those keep their clearance."
    return out


def _pieces(path: list[tuple[int, int, int]], wx: Any, wy: Any, sp: tuple[float, float], ep: tuple[float, float], w: float, via_size: float) -> tuple[list[tuple[int, list[tuple[float, float]]]], list[tuple[Any, float, int | None]]]:
    """Grid cells as straight runs per layer, from the exact start to the exact end, and the shapes they take up."""
    import shapely as sh
    runs: list[tuple[int, list[tuple[float, float]]]] = []
    for l, ix, iy in path:
        pt = (wx(ix), wy(iy))
        if not runs or runs[-1][0] != l:
            runs.append((l, [pt]))
        else:
            runs[-1][1].append(pt)
    sp, ep = (tuple(round(v, 4) for v in pt) for pt in (sp, ep))
    if len(path) == 1 and sp != ep:
        runs[0][1].append(ep)  # two ends that share one cell
    runs[0][1][0] = sp
    runs[-1][1][-1] = ep
    out, shapes = [], []
    for idx, (l, pts) in enumerate(runs):
        simp = [pts[0]]
        for p1, p2 in zip(pts[1:-1], pts[2:]):
            p0 = simp[-1]
            if abs((p1[0] - p0[0]) * (p2[1] - p1[1]) - (p1[1] - p0[1]) * (p2[0] - p1[0])) > 1e-5:
                simp.append(p1)
        simp.append(pts[-1])
        simp = [p for i, p in enumerate(simp) if i == 0 or math.dist(p, simp[i - 1]) >= 1e-4]
        out.append((l, simp))
        shapes += [(sh.LineString([a, b]), w / 2, l) for a, b in zip(simp, simp[1:])]
        if idx + 1 < len(runs):
            shapes.append((sh.Point(simp[-1]), via_size / 2, None))
    return out, shapes


COMPASS = {name: way for way, names in {(0, -1): ("n", "north", "up", "top", "above"), (0, 1): ("s", "south", "down", "bottom", "below"),
                                        (1, 0): ("e", "east", "right"), (-1, 0): ("w", "west", "left")}.items() for name in names}
# A bump of height h with four corners cut by CUT*h adds GAIN*h.
CUT = 0.2
GAIN = 2 - 4 * CUT * (2 - math.sqrt(2))


def _hint(value: Any, net: str) -> Any:
    """A hint for all nets, or a dict with one per net."""
    return value.get(net, value.get("*")) if isinstance(value, dict) else value


class _Run:
    """One straight, untapped track of a net and the bumps it can carry."""

    def __init__(self, idx: int, node: list[Any], net: str) -> None:
        self.idx, self.net = idx, net
        self.a, self.b = board.xy(node, "start"), board.xy(node, "end")
        self.layer, self.width = str(sexpr.scalar(node, "layer", "F.Cu")), float(sexpr.scalar(node, "width", 0.15))
        self.length = math.dist(self.a, self.b)
        self.ux, self.uy = ((q - p) / self.length for p, q in zip(self.a, self.b))
        self.bumps: list[tuple[float, float, int, float]] = []  # start, height, side, corner

    def point(self, along: float, out: float, side: int) -> tuple[float, float]:
        return (round(self.a[0] + self.ux * along - side * self.uy * out, 4), round(self.a[1] + self.uy * along + side * self.ux * out, 4))

    def side_name(self, side: int) -> str:
        x, y = -side * self.uy, side * self.ux
        return ("S" if y > 0.38 else "N" if y < -0.38 else "") + ("E" if x > 0.38 else "W" if x < -0.38 else "")

    def outline(self, bump: tuple[float, float, int, float], pitch: float) -> list[tuple[float, float]]:
        at, h, side, c = bump
        end = at + 0.75 * pitch
        return [self.point(x, y, side) for x, y in ((at, 0), (at + c, c), (at + c, h - c), (at + 2 * c, h), (end - 2 * c, h), (end - c, h - c), (end - c, c), (end, 0))]

    def path(self, bumps: list[tuple[float, float, int, float]], pitch: float) -> list[tuple[float, float]]:
        pts = [self.a]
        for b in sorted(bumps):
            pts += self.outline(b, pitch)
        return [*pts, self.b]


def length_match_group(
    cache: safety.ProjectCache,
    nets: list[str],
    target_mm: float | None = None,
    max_skew_mm: float = 0.10,
    amp: float = 0.70,
    step_mm: float = 0.60,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
    v_outer: float = 0.17,
    v_inner: float = 0.15,
    target_ps: float | None = None,
    max_skew_ps: float | None = None,
    clearance_mm: float = 0.15,
    corridor: Any = None,
    side: Any = None,
    ends: dict[str, Any] | None = None,
    partial: bool = True,
    atomic: bool = False,
) -> dict[str, Any]:
    """Bring a group of routed nets to one length (or one delay, with a *_ps argument) with 45-degree meanders.

    Every net gets a status: matched, unchanged (it already was), or failed with the reason, the room each straight run
    has and what stands beside it. Matched nets are kept when others fail, unless atomic.
    """
    from shapely import LineString, box

    if min(step_mm, amp) <= 0 or max_skew_mm < 0 or (max_skew_ps or 0) < 0:
        raise ValueError("amp must be positive and the skew limits not negative")
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.clone_ast(pcb_path)
    names = board.routed_names(ast)
    nets = list(dict.fromkeys(board.resolve(names, n) for n in nets))
    ends = {board.resolve(names, n): tuple(v) for n, v in (ends or {}).items()}
    by_delay = target_ps is not None or max_skew_ps is not None

    def measure(tree: list[Any]) -> dict[str, dict[str, Any]]:
        got = timing.paths(tree, set(nets), v_outer, v_inner, ends)
        # The barrel of a via is length too, as in KiCad's own net inspector.
        return {n: {**p, "mm": p["length_mm"] + p["via_z_mm"]} for n, p in got.items() if not p.get("broken")}

    before = measure(ast)
    if not before:
        return {"ok": False, "error": "Missing routed pin-to-pin path", "missing_nets": sorted(nets)}
    key = "delay_ps" if by_delay else "mm"
    if by_delay:
        goal = target_ps if target_ps is not None else target_mm / v_outer if target_mm is not None else max(p[key] for p in before.values())
        tol = max_skew_ps if max_skew_ps is not None else max_skew_mm / v_outer
    else:
        goal = target_mm if target_mm is not None else max(p[key] for p in before.values())
        tol = max_skew_mm
    pitch_of = {}
    # A pour is no wall: it is filled again round the meander.
    items = [i for i in obstacles.collect(ast) if i.kind != "pour" and i.tracks]
    filled = [i for i in obstacles.collect(ast) if i.kind == "pour"]
    rules = zones.Rules(pcb_path, ast)
    boxes: dict[str, Any] = {}
    rows: dict[str, dict[str, Any]] = {}
    changes: dict[str, dict[int, list[Any]]] = {}
    unit = "ps" if by_delay else "mm"

    def gap(net: str, i: obstacles.Item) -> float:
        return max(clearance_mm, i.clearance) if i.kind == "keepout" else max(clearance_mm, i.clearance, rules.between(net, i.net, 0.0, i.kind))

    def clear(run: _Run, pts: list[tuple[float, float]], others: list[obstacles.Item]) -> bool:
        line = LineString(pts)
        if boxes.get(run.net) is not None and not boxes[run.net].covers(line):
            return False
        if outline is not None and (not outline.covers(line) or outline.boundary.distance(line) < run.width / 2 + rules.edge):
            return False
        return not any(i.shape.dwithin(line, i.radius + run.width / 2 + gap(run.net, i) - 1e-6) for i in others)

    outline = board.outline(ast)
    for n in nets:
        if n not in before:
            rows[n] = {"status": "failed", "reason": "it has no routed path from pin to pin (pours do not count)"}
            continue
        p = before[n]
        rows[n] = row = {"status": "unchanged", "before_mm": round(p["mm"], 3), "after_mm": round(p["mm"], 3)}
        need = goal - p[key]
        if abs(need) <= tol:
            continue
        if need < 0:
            rows[n] = {**row, "status": "failed", "reason": f"it is {-need:.3f} {unit} longer than the target; meanders only add length"}
            continue
        want = _hint(side, n)
        way = COMPASS.get(str(want).lower()) if want and str(want).lower() != "auto" else None
        if want and str(want).lower() != "auto" and way is None:
            raise unknown("side", want, ("N", "S", "E", "W", "auto"))
        area = _hint(corridor, n)
        boxes[n] = box(min(area[0], area[2]), min(area[1], area[3]), max(area[0], area[2]), max(area[1], area[3])) if area else None
        peak = float(_hint(amp, n) or 0.7)
        runs = [_Run(i, ast[i], n) for i in p["indices"] if str(sexpr.scalar(ast[i], "locked", "no")) != "yes"]
        runs = sorted((r for r in runs if min(abs(r.ux), abs(r.uy), abs(abs(r.ux) - abs(r.uy))) < 1e-3), key=lambda r: -r.length)
        left, chosen, tried = need, [], []
        for run in runs:
            speed = timing.velocity(run.layer, v_outer, v_inner) if by_delay else 1.0
            pitch = pitch_of[run.idx] = 2 * max(step_mm, 2 * (run.width + clearance_mm))
            others = [i for i in items if i.is_foreign(n) and run.layer in i.layers and i.shape.dwithin(LineString([run.a, run.b]), i.radius + peak + run.width + clearance_mm + 1)]
            sides = [s for s in (1, -1) if way is None or (-s * run.uy * way[0] + s * run.ux * way[1]) > 0.38]
            slots = int((run.length - pitch / 4) // pitch)
            margin = (run.length - slots * pitch + pitch / 4) / 2
            room, last = [], 0
            for k in range(slots):
                at, best = margin + k * pitch, None
                for s in sorted(sides, key=lambda s: s != last):
                    top = next((h for h in (peak * f for f in (1, 0.85, 0.7, 0.55, 0.4, 0.28)) if h >= 0.15 and clear(
                        run, [run.point(at, 0, s), run.point(at, h, s), run.point(at + 0.375 * pitch, h, s), run.point(at + 0.375 * pitch, 0, s), run.point(at + 0.375 * pitch, h, s), run.point(at + 0.75 * pitch, h, s), run.point(at + 0.75 * pitch, 0, s)], others)), None)
                    if top and (best is None or top > best[1]):
                        best = (at, top, s, CUT * top)
                if best:
                    # Corners and flat top have to fit into the width of the bump.
                    h = min(best[1], 0.75 * pitch / (4 * CUT))
                    room.append((at, h, best[2], CUT * h))
                    last = best[2]
            tried.append((run, sum(GAIN * b[1] for b in room)))
            if not room or left <= 0:
                continue
            ask = left * speed
            room.sort(key=lambda b: (-b[1], abs(b[0] + 0.375 * pitch - run.length / 2)))
            use, sum_mm = [], 0.0
            for b in room:
                use.append(b)
                sum_mm += GAIN * b[1]
                if sum_mm >= ask:
                    break
            shrink = min(1.0, ask / sum_mm)
            if min(b[1] for b in use) * shrink < 0.05:  # a last crumb: one small bump looks better than many flat ones
                use = use[:1]
                shrink = min(1.0, ask / (GAIN * use[0][1]))
            run.bumps = [(at, h * shrink, s, c * shrink) for at, h, s, c in use]
            pts = run.path(run.bumps, pitch)
            if not all(clear(run, run.outline(b, pitch), others) for b in run.bumps):
                run.bumps = []
                continue
            chosen.append((run, pts))
            left -= sum(GAIN * b[1] for b in run.bumps) / speed
            if left <= tol / 2:
                break
        possible = sum(gain / (timing.velocity(r.layer, v_outer, v_inner) if by_delay else 1.0) for r, gain in tried)
        if left > tol:
            rows[n] = {**row, "status": "failed", "reason": f"needs {need:.3f} {unit} more, but its straight runs have room for {possible:.3f} {unit}" if runs else "it has no straight, untapped track at 0, 45 or 90 degrees to put a meander in",
                       "available_slack_" + unit: round(possible, 3), "short_" + unit: round(max(0.0, need - possible), 3), "corridors": [_corridor(r, gain, items, peak, clearance_mm) for r, gain in tried[:3]]}
            rows[n]["blocking_obstacles"] = _beside([r for r, _ in tried[:3]], items, peak, clearance_mm)
            if tried:
                rows[n]["hint"] = "widen the corridor" if area else "allow both sides" if way else "move what stands beside the run, or route the net longer" if rows[n]["blocking_obstacles"] else f"raise amp (now {peak:g} mm)"
            continue
        changes[n] = {run.idx: [pcb_mod._make_segment(n, a, b, run.width, run.layer) for a, b in zip(pts, pts[1:]) if a != b] for run, pts in chosen}
        row.update(status="matched", bumps=sum(len(run.bumps) for run, _ in chosen))
        for run, pts in chosen:
            items.append(obstacles.Item("track", n, LineString(pts), run.width / 2, frozenset([run.layer])))

    def build(keep: dict[str, dict[int, list[Any]]]) -> list[Any]:
        swap = {i: segs for one in keep.values() for i, segs in one.items()}
        return [item for i, node in enumerate(ast) for item in swap.get(i, [node])]

    after = measure(build(changes)) if changes else before
    for n in list(changes):
        off = after[n][key] - goal if n in after else math.inf
        if abs(off) > tol + 1e-6:
            del changes[n]
            rows[n] = {"status": "failed", "before_mm": rows[n]["before_mm"], "after_mm": rows[n]["before_mm"], "reason": f"the meander left it {off:.3f} {unit} off; another path between its pins is the longer one. Name the two pads in ends={{{n!r}: ['U1.1', 'U2.1']}}"}
    all_or_none = atomic or not partial
    failed = [n for n in nets if rows[n]["status"] == "failed"]
    if failed and all_or_none:
        for n in changes:
            rows[n].update(status="failed", after_mm=rows[n]["before_mm"], reason=f"it fits, but was not kept: atomic, and {failed[0]} failed")
        changes = {}
    final = {n: after[n] if n in changes else before[n] for n in before}
    adjusted, residual_ps = [], {}
    for n in final:
        f = final[n]
        residual_ps[n] = round(f["delay_ps"] - (goal if by_delay else max(p["delay_ps"] for p in final.values())), 4)
        rows[n].update(after_mm=round(f["mm"], 3), residual_mm=None if by_delay else round(f["mm"] - goal, 4), residual_ps=residual_ps[n] if by_delay else None)
        rows[n] = {k: v for k, v in rows[n].items() if v is not None}
        if n in changes:
            adjusted.append({"net": n, "before_mm": rows[n]["before_mm"], "after_mm": rows[n]["after_mm"], "before_ps": round(before[n]["delay_ps"], 4), "after_ps": round(f["delay_ps"], 4), "bumps": rows[n]["bumps"]})
    cp = None
    if changes and not dry_run:
        ast[:] = build(changes)
        _, cp = cache.save(pcb_path, ast, checkpoint_label="length_match_group", project_dir=pcb_path.parent)
    through = sorted({i.ref or i.net for n in changes for segs in changes[n].values() for s in segs for i in filled
                      if i.net != n and str(sexpr.scalar(s, "layer")) in i.layers and i.shape.dwithin(LineString([board.xy(s, "start"), board.xy(s, "end")]), 0.1)})
    return {
        **({"note": f"Meanders go through {', '.join(through)}. Run nt.fill_zones() so that it keeps its clearance."} if through else {}),
        "ok": all(r["status"] != "failed" for r in rows.values()), "dry_run": dry_run,
        "target_mm": round(goal * v_outer, 3) if by_delay else round(goal, 3), **({"target_ps": round(goal, 4)} if by_delay else {}),
        "nets": [{"net": n, **rows[n]} for n in nets], "residual_ps": residual_ps, "checkpoint": cp, "adjusted": adjusted, "applied": bool(cp),
    }


def _corridor(run: _Run, gain: float, items: list[obstacles.Item], peak: float, clearance: float) -> dict[str, Any]:
    """One straight run and the free width beside it."""
    from shapely import LineString, Polygon
    line = LineString([run.a, run.b])
    free = {}
    for s in (1, -1):
        strip = Polygon([run.point(0, 0.01, s), run.point(run.length, 0.01, s), run.point(run.length, 4 * peak + 2, s), run.point(0, 4 * peak + 2, s)])
        near = [i.shape.intersection(strip).distance(line) - i.radius for i in items if i.is_foreign(run.net) and run.layer in i.layers and i.shape.intersects(strip)]
        free[run.side_name(s)] = round(max(0.0, min(near) - run.width / 2 - clearance), 3) if near else f">{4 * peak + 2:.1f}"
    return {"layer": run.layer, "from": list(run.a), "to": list(run.b), "free_mm": free, "fits_mm": round(gain, 3)}


def _beside(runs: list[_Run], items: list[obstacles.Item], peak: float, clearance: float, limit: int = 6) -> list[dict[str, Any]]:
    """What a full-height meander on these runs would hit."""
    from shapely import LineString
    out, seen = [], set()
    for run in runs:
        line = LineString([run.a, run.b])
        near = [i for i in items if i.is_foreign(run.net) and run.layer in i.layers and i.shape.dwithin(line, peak + i.radius + run.width / 2 + clearance)]
        for i in sorted(near, key=lambda i: i.shape.distance(line) - i.radius):
            if id(i) not in seen and len(out) < limit:
                seen.add(id(i))
                out.append(i.describe(line))
    return out
