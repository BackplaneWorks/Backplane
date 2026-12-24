"""Geometry-based signoff checks. Findings are review prompts, not fabrication limits."""

from collections import defaultdict
import re

from . import board, pcb as layout, sexpr as sx


def _ground(name):
    return bool(re.search(r"GND|VSS|RETURN", name.upper()))


def _measurement(name):
    return bool(re.search(r"(?:^|[/_])(?:SENSE|ADC|SNS)\d*(?:$|_)", name, re.I))


def _rail(name):
    if _measurement(name):
        return False
    return _ground(name) or bool(
        re.search(
            r"(^|[/_])([+-]?\d+V|[+-]?V\d|[ADP]?V(DD|CC|IN|OUT|BAT|BUS)|POWER|PWR|HV|BUS|ISO_\d)",
            name.upper(),
        )
    )


def _gate(name):
    return bool(re.search(r"(^|[/_])(G[HL][ABC0-9]?|GATE\w*|[HL]O\d*|GD[HL]\w*)(_|$)", name.upper()))


def _tracks(ast):
    from shapely import LineString

    ids = board.net_ids(ast)
    for s in board.tracks(ast):
        yield (
            board.net_name(s, ids),
            sx.scalar(s, "layer", "F.Cu"),
            LineString(board.track_path(s)[0]),
            float(sx.scalar(s, "width", 0.15)),
        )


def _planes(ast):
    from shapely import union_all, prepare

    grouped = defaultdict(list)
    for net, layer, geom, _ in board.filled_copper(ast):
        if _rail(net):
            grouped[layer, net].append(geom)
    result = {key: union_all(parts) for key, parts in grouped.items()}
    for shape in result.values():
        prepare(shape)
    return result


def _antipads(ast, layers):
    """Estimate local plane relief around plated holes, respecting via spans."""
    from shapely import Point, union_all, prepare

    # Allow 0.30 mm of local relief plus 10 um for polygon approximation.
    margin = 0.31
    openings = defaultdict(list)
    for node in sx.find(ast, "via"):
        span = board.layers_of(node, layers, layers)
        indices = [i for i, ly in enumerate(layers) if ly in span]
        if not indices:
            continue
        radius = float(sx.scalar(node, "size", 0.4)) / 2
        # Small circular antipads may be wider than the nominal annulus
        # clearance. Limit this allowance to a 1.5 mm diameter.
        disc = Point(board.xy(node, "at")).buffer(max(0.75, radius + margin))
        for ly in layers[min(indices) : max(indices) + 1]:
            openings[ly].append(disc)
    for fp in sx.find(ast, "footprint"):
        for pad in sx.find(fp, "pad"):
            if sx.first(pad, "drill") and sx.first(pad, "size"):
                shape = board.pad_shape(fp, pad).buffer(margin)
                for ly in layers:
                    openings[ly].append(shape)
    result = {}
    # Through holes share the same relief on all spanned layers.
    cache = {}
    for ly, shapes in openings.items():
        key = tuple(map(id, shapes))
        if key not in cache:
            cache[key] = union_all(shapes)
            prepare(cache[key])
        result[ly] = cache[key]
    return result


def _referenced(line, plane, relief):
    from shapely import get_parts

    if plane.covers(line):
        return True
    # A short segment may lie wholly inside a much larger split. Require
    # local evidence of a drill clearance, not just a short intersection.
    if relief is None or not plane.dwithin(line, 1.5):
        return False
    return all(gap.length <= 1.5 and relief.covers(gap) for gap in get_parts(line.difference(plane)))


def pcb_si_audit(cache, high_speed_nets=None, pcb=None, project=None):
    """Test copper against polygon keepouts, adjacent fills, pair routing and noisy crossings."""
    path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(path).ast
    layers = board.copper_layers(ast)
    keepouts = []
    for z in sx.find(ast, "zone"):
        if sx.first(z, "keepout"):
            for poly in sx.find(z, "polygon"):
                keepouts.append(
                    (sx.scalar(z, "name", "keepout"), board.layers_of(z, layers, layers), board.polygon(poly))
                )
    planes = _planes(ast)
    relief = _antipads(ast, layers)
    tracks = list(_tracks(ast))
    names = {n for n, *_ in tracks}
    selected = {board.resolve(names, n) for n in high_speed_nets} if high_speed_nets else names
    pairs = list(board.pairs(names))
    paired = {n for pair in pairs for n in pair}
    distances = defaultdict(lambda: defaultdict(float))
    crossings, voids, split, noisy = [], [], [], []
    checked = 0
    sense, switching = [], []
    missing_planes = set()
    for n, layer, line, width in tracks:
        distances[n][layer] += line.length
        if layer not in layers:
            continue
        i = layers.index(layer)
        if re.search(r"(^|[/_])(S[PN][ABC0-9]?|I?SENSE\w*|ISNS\w*|SHUNT\w*|CS[PN]\w*|KELVIN\w*)$", n.upper()):
            sense.append((n, i, line))
        if _gate(n) or re.search(r"(^|[/_])(SW\d*|PHASE\w*|SH[ABC]|LX\d*)($|_)", n.upper()):
            switching.append((n, i, line))
        if n not in selected:
            continue
        checked += 1
        adjacent = {layers[j] for j in (i - 1, i + 1) if 0 <= j < len(layers)}
        where = dict(net=n, layer=layer, start=list(line.coords[0]), end=list(line.coords[-1]))
        for name, affected, poly in keepouts:
            if affected & (adjacent | {layer}) and poly.dwithin(line, width / 2):
                crossings.append(dict(where, keepout=name))
        if not (high_speed_nets or layout._is_high_speed_net(n) or n in paired):
            continue
        refs = [(ly, name, geom) for (ly, name), geom in planes.items() if ly in adjacent]
        if not refs:
            missing_planes.add(layer)
        elif not any(_referenced(line, geom, relief.get(ly)) for ly, _, geom in refs):
            voids.append(dict(where, reference_layers=sorted({ly for ly, _, _ in refs})))

    for p, n in pairs:
        if not {p, n} & selected:
            continue
        dp, dn = distances[p], distances[n]
        if dp.keys() != dn.keys() or max(dp, key=dp.get) != max(dn, key=dn.get):
            split.append(dict(positive=p, negative=n, positive_layers=sorted(dp), negative_layers=sorted(dn)))
    for n, i, line in sense:
        for m, j, other in switching:
            if i == j or not {n, m} & selected or not line.intersects(other):
                continue
            hit = line.intersection(other)
            between = layers[min(i, j) + 1 : max(i, j)]
            if any(ly in between and shape.covers(hit) for (ly, _), shape in planes.items()):
                continue
            noisy.append(
                dict(net=n, aggressor=m, layers=[layers[i], layers[j]], at=list(hit.centroid.coords[0]))
            )
    missing = sorted(selected - names)
    return dict(
        ok=bool(checked) and not (crossings or split or noisy or voids or missing or missing_planes),
        missing_nets=missing,
        keepouts_checked=len(keepouts),
        segments_checked=checked,
        crossing_count=len(crossings),
        crossings=crossings[:30],
        split_pairs=split,
        plane_void_count=len(voids),
        plane_voids=voids[:50],
        unverified_reference_layers=sorted(missing_planes),
        sense_crossings=noisy,
    )


def pcb_power_audit(
    cache,
    pcb=None,
    project=None,
    neck_mm=0.4,
    gate_limit_mm=15.0,
    decoupling_mm=3.0,
    hv_clearance_mm=1.0,
    tvs_distance_mm=10.0,
):
    """Find plane fragments, thin links, long gate routes, remote bypass caps and HV pad risks."""
    from shapely import get_parts, shortest_line, STRtree

    ast = cache.load(cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)).ast
    ids = board.net_ids(ast)
    islands, necks = [], []
    planes = _planes(ast)
    for (layer, net), geom in planes.items():
        parts = sorted(get_parts(geom), key=lambda p: -p.area)
        if len(parts) > 1:
            islands.append(
                dict(
                    net=net,
                    layer=layer,
                    fragments=len(parts),
                    areas_mm2=[round(p.area, 4) for p in parts],
                    locations=[list(p.representative_point().coords[0]) for p in parts[1:]],
                )
            )
        for part in parts:
            # A bridge narrower than the specified width disappears under erosion.
            if part.area < neck_mm**2:
                continue
            cores = [p for p in get_parts(part.buffer(-neck_mm / 2, quad_segs=2)) if p.area > neck_mm**2]
            if len(cores) > 1:
                # Locate the bridge between eroded regions, not the centroid
                # of the entire pour. Project back onto copper for bent links.
                pairs, distances = STRtree(cores).query_nearest(cores, exclusive=True, return_distance=True)
                a, b = pairs[:, distances.argmin()]
                link = shortest_line(cores[a], cores[b])
                middle = link.interpolate(0.5, normalized=True)
                point = shortest_line(middle, part).coords[-1]
                x, y = (round(v, 4) for v in point)
                necks.append(
                    dict(net=net, layer=layer, x=x, y=y, at=[x, y], below_mm=neck_mm, regions=len(cores))
                )
    tracks = list(_tracks(ast))
    lengths = defaultdict(float)
    gate_lengths = defaultdict(float)
    for n, _, line, _ in tracks:
        lengths[n] += line.length
        if _gate(n):
            gate_lengths[n] += line.length
    gates = [
        dict(net=n, length_mm=round(length, 3))
        for n, length in gate_lengths.items()
        if length > gate_limit_mm
    ]
    pads, caps, supply, lugs, tvs = [], [], [], [], []
    gate_links = {}
    layers = board.copper_layers(ast)
    for fp in sx.find(ast, "footprint"):
        ref = sx.get_property(fp, "Reference")
        value = (sx.get_property(fp, "Value") + " " + str(fp[1])).upper()
        pins = sx.find(fp, "pad")
        if ref.startswith("R") and len(pins) == 2:
            a, b = (board.net_name(p, ids) for p in pins)
            if _gate(a) and _gate(b) and a != b:
                gate_links[a] = b
                gate_links[b] = a
        bypass = ref.startswith("C") and any(_ground(board.net_name(p, ids)) for p in pins)
        for p in pins:
            net = board.net_name(p, ids)
            size = sx.first(p, "size")
            if not net or not size:
                continue
            shape = board.pad_shape(fp, p)
            item = (net, f"{ref}.{p[1]}", shape, board.layers_of(p, layers, [layout._fp_pose(fp)[3]]))
            pads.append(item)
            if _ground(net):
                continue
            if _rail(net) and bypass:
                caps.append(item)
            if _rail(net) and ref.startswith(("U", "IC")):
                supply.append(item)
            if not _measurement(net) and re.search(
                r"HV|VBAT|(?:^|[/_])BUS(?:$|_)|48V|60V|400V|PHASE|VIN", net.upper()
            ):
                if ref.startswith(("J", "P", "LUG")) or "LUG" in value:
                    lugs.append(item)
                if "TVS" in value or re.search(r"SM[ABC]J|SMDJ|P6KE", value) or ref.startswith("TVS"):
                    tvs.append(item)
    # Include the copper on both sides of a series gate resistor. A named
    # source return (e.g. GHA/SHA) contributes its routed length as well.
    loops, seen = [], set()
    for net in gate_lengths:
        if net in seen:
            continue
        legs = [net]
        if net in gate_links:
            legs.append(gate_links[net])
        seen.update(legs)
        source = next(
            (
                re.sub(r"G([HL][ABC0-9])(_DRV)?$", r"S\1", leg)
                for leg in legs
                if re.search(r"G[HL][ABC0-9](_DRV)?$", leg)
            ),
            None,
        )
        if source in lengths:
            legs.append(source)
        total = sum(lengths[n] for n in legs)
        loops.append(
            dict(
                nets=legs,
                routed_mm=round(total, 3),
                return_identified=source in lengths,
                warning=total > gate_limit_mm,
            )
        )
    decoupling = []
    for net, pin, geom, _ in supply:
        closest = min(
            ((geom.centroid.distance(cap.centroid), pad) for n, pad, cap, _ in caps if net == n),
            default=(None, None),
        )
        d, pad = closest
        decoupling.append(
            dict(
                net=net,
                pin=pin,
                capacitor=pad,
                distance_mm=round(d, 3) if d is not None else None,
                warning=d is None or d > decoupling_mm,
            )
        )
    hv = []
    for net, pin, geom, ls in lugs + tvs:
        for n, pad, shape, other in pads:
            if n != net and ls & other and geom.distance(shape) < hv_clearance_mm:
                hv.append(
                    dict(kind="clearance", net=net, pin=pin, other=pad, gap_mm=round(geom.distance(shape), 3))
                )
        for n, layer, line, width in tracks:
            if n != net and layer in ls and geom.dwithin(line, hv_clearance_mm + width / 2):
                hv.append(
                    dict(
                        kind="track_clearance",
                        net=net,
                        pin=pin,
                        other=n,
                        layer=layer,
                        gap_mm=round(max(0, geom.distance(line) - width / 2), 3),
                    )
                )
    for net, pin, geom, _ in lugs:
        nearest = min((geom.distance(shape) for n, _, shape, _ in tvs if n == net), default=None)
        if nearest is None or nearest > tvs_distance_mm:
            hv.append(dict(kind="tvs_distance", net=net, pin=pin, distance_mm=nearest))
    unfilled = sorted(
        {
            board.net_name(z, ids)
            for z in sx.find(ast, "zone")
            if _rail(board.net_name(z, ids)) and not sx.first(z, "filled_polygon")
        }
    )
    return dict(
        ok=not (islands or necks or gates or hv or unfilled or any(d["warning"] for d in decoupling + loops)),
        plane_islands=islands,
        narrow_necks=necks,
        long_gate_runs=gates,
        gate_lengths_mm=dict(gate_lengths),
        decoupling=decoupling,
        hv_issues=hv,
        unfilled_planes=unfilled,
        gate_loops=loops,
    )


def electrical_checks(ast, path):
    from . import libraries, schematic

    definitions = {s[1]: s for s in sx.find(sx.first(ast, "lib_symbols") or [], "symbol")}
    passive, reset, clocks = [], [], []
    mcus = set()
    for symbol in sx.find(ast, "symbol"):
        ref = sx.get_property(symbol, "Reference")
        if not ref.startswith(("U", "IC")):
            continue
        lib_id = sx.scalar(symbol, "lib_id", "")
        desc = " ".join([lib_id, sx.get_property(symbol, "Value"), sx.get_property(symbol, "MPN")])
        if re.search(r"STM32|MCU|ESP32|LPC\d|S32K|ATSAM|ATMEGA|RP20|RP23|IMXRT", desc, re.I):
            mcus.add(ref)
        for pin in libraries.extract_symbol_pins(definitions.get(lib_id, [])):
            if pin["type"] == "passive" and libraries.is_supply_pin(pin["name"]):
                passive.append(dict(ref=ref, pin=pin["num"], name=pin["name"]))
    error = None
    try:
        data = schematic.export_netlist_data(path)
    except (OSError, RuntimeError, ValueError) as exc:
        error = str(exc)
        data = {"parts": {}, "nets": {}}
    pulls = defaultdict(lambda: {"up": [], "down": []})
    clock_nets = set()
    for ref, part in data["parts"].items():
        if part.get("dnp"):
            continue
        nets = set(part.get("pins", {}).values())
        if ref.startswith(("Y", "X")) or re.search("crystal|oscillator", part.get("value", ""), re.I):
            clock_nets.update(n for n in nets if not _rail(n))
        if ref.startswith("R") and len(nets) == 2:
            for n in nets:
                if re.search(r"RST|RESET", n, re.I):
                    other = next(iter(nets - {n}))
                    if _rail(other):
                        pulls[n]["down" if _ground(other) else "up"].append(ref)
    for net, sides in pulls.items():
        if sides["up"] and sides["down"]:
            reset.append(dict(net=net, **sides))
    for ref in sorted(mcus):
        nets = set(data["parts"].get(ref, {}).get("pins", {}).values())
        if any(
            re.search(
                r"(?:^|[/_])(?:(?:FD)?CAN(?:_?FD)?[0-9]*_?(?:TX|RX)|"
                r"(?:ETH_?)?(?:R?G?MII)[0-9]*_?(?:TX|RX|REF_?CLK|CLK))",
                n,
                re.I,
            )
            for n in nets
        ):
            if not nets & clock_nets:
                clocks.append(ref)
    return dict(
        passive_power_pins=passive, reset_dividers=reset, missing_mcu_crystal=clocks, netlist_error=error
    )
