"""SI return-path auditor, routing aesthetics linter, schematic linter & board styling."""

from __future__ import annotations

import math
import uuid
from collections import defaultdict
from typing import Any

from . import board, pcb as pcb_mod, safety, sexpr

from .audits import electrical_checks, pcb_si_audit as pcb_si_audit, pcb_power_audit as pcb_power_audit

Sym = sexpr.Sym

THEMES: dict[str, dict[str, str]] = {
    "matte_black_enig": {"soldermask": "Black", "silkscreen": "White", "finish": "ENIG"},
    "red_enig": {"soldermask": "Red", "silkscreen": "White", "finish": "ENIG"},
    "royal_blue_enig": {"soldermask": "Blue", "silkscreen": "White", "finish": "ENIG"},
    "green_enig": {"soldermask": "Green", "silkscreen": "White", "finish": "ENIG"},
    "purple_enig": {"soldermask": "Purple", "silkscreen": "White", "finish": "ENIG"},
}


def pcb_aesthetics_lint(
    cache: safety.ProjectCache,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Score PCB routing craftsmanship (0-100): flags acute bends, non-45 deg traces & A* stair-steps."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast
    id_to_name = board.net_ids(ast)

    # Build per-(net, layer) vertex adjacency graph
    adj: dict[tuple[str, str], dict[tuple[int, int], list[tuple[tuple[int, int], float, float]]]] = defaultdict(lambda: defaultdict(list))
    non45_count = 0
    total_segs = 0

    for seg in sexpr.find(ast, "segment"):
        st, en = sexpr.first(seg, "start"), sexpr.first(seg, "end")
        if not st or not en:
            continue
        x1, y1, x2, y2 = sexpr.as_float(st[1]), sexpr.as_float(st[2]), sexpr.as_float(en[1]), sexpr.as_float(en[2])
        dx, dy = x2 - x1, y2 - y1
        ln = math.hypot(dx, dy)
        if ln < 1e-4:
            continue
        total_segs += 1
        ang = math.degrees(math.atan2(dy, dx)) % 180.0
        nearest45 = round(ang / 45.0) * 45.0
        if abs(ang - nearest45) > 2.0 and ln > 0.25:
            non45_count += 1
        net = pcb_mod._extract_net_name(seg, id_to_name)
        lay = str(sexpr.scalar(seg, "layer", ""))
        p1 = (int(round(x1 * 1000)), int(round(y1 * 1000)))
        p2 = (int(round(x2 * 1000)), int(round(y2 * 1000)))
        adj[(net, lay)][p1].append((p2, ln, math.atan2(dy, dx)))
        adj[(net, lay)][p2].append((p1, ln, math.atan2(-dy, -dx)))

    sharp_bends = 0
    stair_steps = 0
    for (net, lay), vmap in adj.items():
        short_bends = 0
        for pt, nbrs in vmap.items():
            if len(nbrs) != 2:
                continue
            (_, l1, a1), (_, l2, a2) = nbrs
            diff = abs((a1 - a2 + math.pi) % (2 * math.pi) - math.pi)
            deg = math.degrees(diff)
            # Inside angle between the two outgoing vectors: 180 = straight, 135 = 45-deg miter, 90 = right angle
            if deg < 120.0:
                sharp_bends += 1
            if 125.0 <= deg <= 145.0 and l1 < 0.8 and l2 < 0.8:
                short_bends += 1
        if short_bends >= 4:
            stair_steps += 1

    # Compute 0-100 aesthetic score
    penalty = min(40, sharp_bends * 2) + min(30, non45_count * 2) + min(30, stair_steps * 5)
    score = max(0, 100 - penalty)

    return {
        "ok": score >= 85 and sharp_bends == 0,
        "aesthetic_score": score,
        "total_segments": total_segs,
        "sharp_bends_lt120deg": sharp_bends,
        "non_45deg_segments": non45_count,
        "stair_step_nets": stair_steps,
    }


def sch_lint(
    cache: safety.ProjectCache,
    schematic: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Check schematic hygiene: missing MPN/LCSC BOM fields & overlapping symbol origins."""
    sch_path = cache.resolve_file(".kicad_sch", explicit_path=schematic, project=project)
    ast = cache.load(sch_path).ast

    missing_mpn: list[str] = []
    missing_lcsc: list[str] = []
    pos_map: dict[tuple[int, int], list[str]] = defaultdict(list)

    for sym in sexpr.find(ast, "symbol"):
        # Skip lib_symbols definitions (placed symbols have `lib_id` and `at`)
        if not sexpr.first(sym, "lib_id"):
            continue
        ref = ""
        mpn = ""
        lcsc = ""
        for p in sexpr.find(sym, "property"):
            if len(p) >= 3:
                if p[1] == "Reference":
                    ref = str(p[2])
                elif p[1] == "MPN":
                    mpn = str(p[2])
                elif p[1] == "LCSC":
                    lcsc = str(p[2])
        if not ref or ref.startswith("#"):
            continue
        at = sexpr.first(sym, "at")
        if at:
            pos_map[(int(round(sexpr.as_float(at[1]))), int(round(sexpr.as_float(at[2]))))].append(ref)
        if not mpn:
            missing_mpn.append(ref)
        if not lcsc:
            missing_lcsc.append(ref)

    checks = electrical_checks(ast, sch_path)
    overlaps = [refs for refs in pos_map.values() if len(refs) > 1]
    return {
        "ok": not (overlaps or missing_mpn or missing_lcsc or any(checks.values())),
        **checks,
        "missing_mpn_count": len(missing_mpn),
        "missing_mpn": missing_mpn[:20],
        "missing_lcsc_count": len(missing_lcsc),
        "missing_lcsc": missing_lcsc[:20],
        "overlapping_symbols": overlaps[:10],
    }


def pcb_style(
    cache: safety.ProjectCache,
    theme: str = "matte_black_enig",
    title: str | None = None,
    rev: str = "A",
    banner_layer: str = "B.SilkS",
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Apply clean soldermask/silkscreen/ENIG finish theme and optional typographic board banner."""
    spec = THEMES.get(theme)
    if not spec:
        return {"ok": False, "error": f"Unknown theme {theme!r}. Available: {sorted(THEMES)}"}

    res = pcb_mod.edit_pcb_batch(
        cache,
        [{"op": "set_board_colors", "soldermask_color": spec["soldermask"], "silkscreen_color": spec["silkscreen"], "copper_finish": spec["finish"]}],
        dry_run=dry_run,
        pcb=pcb,
        project=project,
    )

    if title and not dry_run:
        pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
        ast = cache.clone_ast(pcb_path)
        # Place crisp centered title near bottom edge on banner_layer
        xs, ys = [], []
        for tag in ("gr_line", "gr_rect"):
            for n in sexpr.find(ast, tag):
                if str(sexpr.scalar(n, "layer", "")) == "Edge.Cuts":
                    for k in ("start", "end"):
                        p = sexpr.first(n, k)
                        if p and len(p) >= 3:
                            xs.append(sexpr.as_float(p[1]))
                            ys.append(sexpr.as_float(p[2]))
        if xs and ys:
            cx = round((min(xs) + max(xs)) / 2.0, 2)
            by = round(max(ys) - 3.5, 2)
            banner_txt = f"{title}  |  REV {rev}"
            effects: list[Any] = [Sym("effects"), [Sym("font"), [Sym("size"), 1.2, 1.2], [Sym("thickness"), 0.2]]]
            if banner_layer == "B.SilkS":
                effects.append([Sym("justify"), Sym("mirror")])
            ast.append([
                Sym("gr_text"), banner_txt,
                [Sym("at"), cx, by, 0],
                [Sym("layer"), banner_layer],
                [Sym("uuid"), str(uuid.uuid5(uuid.NAMESPACE_DNS, f"neutron-banner-{banner_txt}"))],
                effects,
            ])
            cache.save(pcb_path, ast)

    return {"ok": True, "theme": theme, **spec, "title": title, "result": res}


def dc_drop(cache: safety.ProjectCache, net: str, current_a: float, copper_oz: float = 1.0, temp_c: float = 75.0, pcb: str | None = None) -> dict[str, Any]:
    """Resistance, voltage drop and I2R loss of a net's tracks and vias.

    An estimate on the safe side: every track is counted in series, and pours, which only lower it, are not counted.
    """
    if copper_oz <= 0 or current_a < 0:
        return {"ok": False, "error": "copper_oz must be positive and current_a must not be negative"}
    ast = cache.load(cache.resolve_file(".kicad_pcb", explicit_path=pcb)).ast
    ids = board.net_ids(ast)
    rho = 1.68e-8 * (1.0 + 0.00393 * (temp_c - 20.0))  # copper, ohm metre
    r_sheet = rho / (copper_oz * 34.79e-6)
    tracks = [s for tag in ("segment", "arc") for s in sexpr.find(ast, tag) if board.net_name(s, ids) == net]
    vias = [v for v in sexpr.find(ast, "via") if board.net_name(v, ids) == net]
    zones = [z for z in sexpr.find(ast, "zone") if board.net_name(z, ids) == net]
    if not tracks:
        return {"ok": False, "error": f"{net} has no tracks" + (", only pours. This estimate does not cover pours." if zones else ". Route it first.")}
    r_track = length = 0.0
    widths = []
    for s in tracks:
        a, b = board.xy(s, "start"), board.xy(s, "end")
        n = math.dist(a, b)
        if s[0] == "arc":
            n = _arc_mm(a, board.xy(s, "mid"), b)
        w = sexpr.as_float(sexpr.scalar(s, "width", 0.25))
        length += n
        widths.append(w)
        r_track += r_sheet * n / w
    thick = sexpr.as_float(sexpr.scalar(sexpr.first(ast, "general") or [], "thickness", 1.6)) or 1.6
    r_vias = 0.0
    if vias:
        drill = sum(sexpr.as_float(sexpr.scalar(v, "drill", 0.2)) for v in vias) / len(vias)
        r_vias = rho * thick * 1e-3 / (math.pi * drill * 1e-3 * 25e-6) / len(vias)  # 25 um plating, vias in parallel
    r = r_track + r_vias
    return {
        "ok": True, "net": net, "current_a": current_a, "resistance_mohm": round(r * 1e3, 3), "drop_mv": round(current_a * r * 1e3, 2),
        "loss_w": round(current_a**2 * r, 4), "track_mm": round(length, 2), "min_width_mm": round(min(widths), 3),
        "segments": len(tracks), "vias": len(vias), "pours_not_counted": len(zones), "copper_oz": copper_oz, "temp_c": temp_c,
    }


def _arc_mm(a: tuple[float, float], m: tuple[float, float], b: tuple[float, float]) -> float:
    """Length of the arc through three points."""
    x, y, z = math.dist(a, m), math.dist(m, b), math.dist(a, b)
    area = abs((m[0] - a[0]) * (b[1] - a[1]) - (b[0] - a[0]) * (m[1] - a[1])) / 2
    if area < 1e-9:
        return x + y
    radius = x * y * z / (4 * area)
    return 2 * radius * (math.asin(min(1.0, x / (2 * radius))) + math.asin(min(1.0, y / (2 * radius))))
