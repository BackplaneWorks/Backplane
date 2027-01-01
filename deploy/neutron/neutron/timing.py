"""Pin-to-pin delays in ps. Velocities are in mm/ps."""

from collections import defaultdict
from heapq import heappop, heappush
import math
from typing import Any

from . import board, sexpr as sx


def _depths(ast, layers):
    stack = sx.first(sx.first(ast, "setup") or [], "stackup") or []
    z, depths = 0.0, {}
    for row in sx.find(stack, "layer"):
        t = float(sx.scalar(row, "thickness", 0))
        if row[1] in layers:
            depths[row[1]] = z + t / 2
        z += t
    if len(depths) == len(layers) and len(set(depths.values())) == len(layers):
        return depths
    thickness = float(sx.scalar(sx.first(ast, "general") or [], "thickness", 1.6))
    return {l: thickness * i / max(1, len(layers) - 1) for i, l in enumerate(layers)}


def velocity(layer, outer, inner):
    return outer if layer in ("F.Cu", "B.Cu") else inner


def paths(ast, names, v_outer=0.17, v_inner=0.15, ends=None):
    """The electrical path of each net: between its two pins farthest apart, or between the two pads of `ends[net]`.

    A pair of pads without a copper path gives {"broken": True} with what the first pad does reach.
    """
    import shapely as sh
    from shapely.ops import nearest_points
    from .pcb import _pad_world_pos, _fp_pose

    if min(v_outer, v_inner) <= 0:
        raise ValueError("Velocities must be positive (mm/ps)")
    copper = board.copper_layers(ast)
    ids = board.net_ids(ast)
    tracks, pins, vias = defaultdict(list), defaultdict(list), defaultdict(list)
    for i, node in enumerate(ast):
        if not isinstance(node, list) or not node or node[0] not in ("segment", "arc", "via"):
            continue
        n = board.net_name(node, ids)
        if n not in names:
            continue

        def xy(tag):
            return tuple(round(float(v), 6) for v in sx.first(node, tag)[1:3])

        if node[0] == "via":
            vias[n].append(
                (xy("at"), board.layers_of(node, copper, copper), float(sx.scalar(node, "size", 0.4)) / 2)
            )
        else:
            ly = sx.scalar(node, "layer", "F.Cu")
            if ly not in copper:
                copper.insert(-1, ly)
            coords, length = board.track_path(node)
            if length > 0:
                tracks[n].append(
                    (i, ly, sh.LineString(coords), length, float(sx.scalar(node, "width", 0.15)) / 2)
                )
    for fp in sx.find(ast, "footprint"):
        for p in sx.find(fp, "pad"):
            net = board.net_name(p, ids)
            if net not in names:
                continue
            at = _pad_world_pos(fp, p)
            layers = board.layers_of(p, copper, [_fp_pose(fp)[3]])
            shape = board.pad_shape(fp, p) if sx.first(p, "size") else sh.Point(at)
            pins[net].append((f"{sx.get_property(fp, 'Reference')}.{p[1]}", at, layers, shape))
    depths = _depths(ast, copper)
    result = {}
    for net in dict.fromkeys([*tracks, *(ends or {})]):
        segments = tracks[net]
        # Plane-connected and very large fanout nets do not have a unique
        # trace path. Avoid pretending the sum of their branches is a delay.
        chosen = (ends or {}).get(net)
        if len(pins[net]) > 64 and not chosen:
            continue
        graph = defaultdict(list)
        tolerance = 0.020  # mm
        by_layer = defaultdict(list)
        lands = defaultdict(list)
        terminals = {}

        def edge(a, b, length, speed, idx=None, dz=0.0):
            cost = (length + dz) / speed
            graph[a].append((b, cost, length, dz, idx))
            graph[b].append((a, cost, length, dz, idx))

        for i, ly, line, length, radius in segments:
            by_layer[ly].append((i, line, length, radius))
        for pos, span, radius in vias[net]:
            indices = [copper.index(l) for l in span if l in copper]
            if not indices:
                continue
            used = copper[min(indices) : max(indices) + 1]
            for ly in used:
                lands[ly].append(((ly, pos), pos, sh.Point(pos), radius))
            for l, r in zip(used, used[1:]):
                edge((l, pos), (r, pos), 0.0, v_inner, dz=abs(depths[r] - depths[l]))
        for number, (ref, pos, layers, shape) in enumerate(pins[net]):
            terminal = ("pin", number)
            terminals[terminal] = ref
            for ly in layers:
                lands[ly].append((terminal, pos, shape, 0.0))

        for ly in by_layer.keys() | lands.keys():
            speed = velocity(ly, v_outer, v_inner)
            runs = by_layer[ly]
            tree = sh.STRtree([line for _, line, _, _ in runs])
            max_r = max((r for _, _, _, r in runs), default=0)
            taps = [{line.coords[0], line.coords[-1]} for _, line, _, _ in runs]
            # Connect actual intersections, overlapping copper and rounded
            # endpoints on this layer only. Do not snap a whole net to a grid.
            for j, (_, line, _, r) in enumerate(runs):
                for k in tree.query(line, predicate="dwithin", distance=max(tolerance, r + max_r)):
                    if k <= j:
                        continue
                    _, other, _, radius = runs[k]
                    if not line.dwithin(other, max(tolerance, r + radius)):
                        continue
                    common = line.intersection(other)
                    if not common.is_empty:
                        for point in sh.get_coordinates(common):
                            taps[j].add(tuple(point))
                            taps[k].add(tuple(point))
                    else:
                        a, b = (p.coords[0] for p in nearest_points(line, other))
                        taps[j].add(a)
                        taps[k].add(b)
                        edge((ly, a), (ly, b), math.dist(a, b), speed)

            for j, (terminal, pos, shape, radius) in enumerate(lands[ly]):
                centre = sh.Point(pos)
                for k in tree.query(shape, predicate="dwithin", distance=max(tolerance, radius + max_r)):
                    _, line, _, r = runs[k]
                    if not line.dwithin(shape, max(tolerance, r + radius)):
                        continue
                    tap = nearest_points(line, centre)[0]
                    if not tap.dwithin(shape, max(tolerance, r + radius)):
                        tap = nearest_points(line, shape)[0]
                    pt = tap.coords[0]
                    taps[k].add(pt)
                    if terminal != (ly, pt):
                        edge(terminal, (ly, pt), math.dist(pos, pt), speed)
                # Via in pad, or touching pads with no intervening track.
                for other, q, geom, r in lands[ly][:j]:
                    if shape.dwithin(geom, max(tolerance, radius + r)) and other != terminal:
                        edge(terminal, other, math.dist(pos, q), speed)

            for (idx, line, length, _), points in zip(runs, taps):
                # Arc chords are used for spatial queries only. Scale each
                # subpath to the analytic arc length for propagation delay.
                scale = length / line.length
                splits = sorted((line.project(sh.Point(pt)) * scale, pt) for pt in points)
                editable = idx if len(splits) == 2 and ast[idx][0] == "segment" else None
                for (d, p), (e, q) in zip(splits, splits[1:]):
                    edge((ly, p), (ly, q), e - d, speed, editable)
        if not terminals:
            terminals = {p: str(p) for p, adj in graph.items() if len(adj) == 1}
        if chosen:
            origins = [t for t, name in terminals.items() if name == chosen[0]]
            targets = {t for t, name in terminals.items() if name == chosen[1]} - ({origins[0]} if chosen[0] == chosen[1] and origins else set())
        else:
            origins, targets = list(terminals), set(terminals)
            if len(terminals) < 2 or len(terminals) > 64:
                continue
        best, reach = None, {}
        for origin in origins:
            queue = [(0.0, origin)]
            dist, prev = {origin: 0.0}, {}
            while queue:
                delay, u = heappop(queue)
                if delay > dist[u]:
                    continue
                for v, cost, length, dz, idx in graph[u]:
                    if delay + cost < dist.get(v, math.inf):
                        dist[v] = delay + cost
                        prev[v] = (u, length, dz, idx)
                        heappush(queue, (delay + cost, v))
            if chosen:
                # Several pads may carry one number: the nearest two are the path.
                reach.update(dist)
                got = targets & dist.keys()
                if not got:
                    continue
                end = min(got, key=dist.get)
                if best is not None and best["delay_ps"] <= dist[end]:
                    continue
            else:
                if not terminals.keys() <= dist.keys():
                    best = None
                    break
                end = max(terminals, key=dist.get)
                if best is not None and best["delay_ps"] >= dist[end]:
                    continue
            u, total, depth, indices, used, holes = end, 0.0, 0.0, set(), set(), set()
            while u != origin:
                came = u
                u, length, dz, idx = prev[u]
                total += length
                depth += dz
                if dz:
                    holes.add(u[1])
                elif length and came[0] in copper and u[0] in copper:
                    used.add(came[0])
                if idx is not None:
                    indices.add(idx)
            best = dict(
                delay_ps=dist[end],
                length_mm=total,
                via_z_mm=depth,
                indices=indices,
                endpoints=[terminals[origin], terminals[end]],
                basis="pin" if pins[net] else "trace_endpoint",
            )
            if chosen:
                best.update(vias=len(holes), layers=sorted(used, key=copper.index))
        if best:
            result[net] = best
        elif chosen:
            result[net] = {"broken": True, "reaches": sorted(terminals[t] for t in terminals.keys() & reach.keys()), "points": [n for n in reach if n[0] in copper]}
    return result


def already_routed(ast: list[Any], net: str, a: str, b: str, length: float) -> float | None:
    """The length of the track that joins two pads, when it is as good as a new one of `length`: a script run again."""
    got = paths(ast, {net}, ends={net: (a, b)}).get(net)
    return got["length_mm"] if got and not got.get("broken") and got["length_mm"] <= 1.1 * length + 0.2 else None
