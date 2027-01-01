"""RF toolkit: CPWG impedance solver, via fencing, SMA launch void & RF isolation audit."""

from __future__ import annotations

import math
import uuid
from typing import Any

from . import board, pcb as pcb_mod, safety, sexpr

Sym = sexpr.Sym


def _ellipk_ratio(k: float) -> float:
    """Compute K(k) / K'(k) via arithmetic-geometric mean (exact to ~1e-12)."""
    k = max(1e-9, min(1.0 - 1e-9, k))
    kp = math.sqrt(1.0 - k * k)

    def agm(a: float, b: float) -> float:
        for _ in range(12):
            a, b = 0.5 * (a + b), math.sqrt(a * b)
            if abs(a - b) < 1e-12:
                break
        return a

    return agm(1.0, k) / agm(1.0, kp)


def _cpwg_z0(w_mm: float, g_mm: float, h_mm: float, er: float, t_mm: float = 0.035) -> tuple[float, float]:
    """Closed-form Wadell/Veyres-Fouad Hanna CPWG impedance Z0 (Ohm) and effective Er."""
    # Effective width accounting for finite copper thickness
    delta = (1.25 * t_mm / math.pi) * (1.0 + math.log(4.0 * math.pi * w_mm / max(t_mm, 1e-4)))
    we = w_mm + delta
    ge = max(0.02, g_mm - delta)

    k0 = we / (we + 2.0 * ge)
    k1 = math.tanh(math.pi * we / (4.0 * h_mm)) / math.tanh(math.pi * (we + 2.0 * ge) / (4.0 * h_mm))

    r0 = _ellipk_ratio(k0)
    r1 = _ellipk_ratio(k1)
    er_eff = (1.0 + er * (r1 / r0)) / (1.0 + (r1 / r0))
    z0 = (60.0 * math.pi / math.sqrt(er_eff)) / (r0 + r1)
    return z0, er_eff


def calc_cpwg(
    er: float = 4.05,
    h_mm: float = 0.0994,
    target_ohm: float = 50.0,
    gap_mm: float = 0.20,
    t_mm: float = 0.035,
    freq_ghz: float = 1.57542,
) -> dict[str, Any]:
    """Solve 50-ohm Coplanar Waveguide with Ground (CPWG) trace width & lambda/20 via pitch."""
    lo, hi = 0.05, 5.0
    for _ in range(40):
        mid = 0.5 * (lo + hi)
        z, _ = _cpwg_z0(mid, gap_mm, h_mm, er, t_mm)
        if z > target_ohm:
            lo = mid
        else:
            hi = mid
    w_opt = 0.5 * (lo + hi)
    z_opt, er_eff = _cpwg_z0(w_opt, gap_mm, h_mm, er, t_mm)
    # Guided wavelength lambda_g (mm) = c / (f * sqrt(er_eff))
    lambda_g_mm = 299.792458 / (freq_ghz * math.sqrt(er_eff))
    return {
        "ok": True,
        "target_ohm": target_ohm,
        "width_mm": round(w_opt, 4),
        "gap_mm": gap_mm,
        "h_mm": h_mm,
        "er": er,
        "er_eff": round(er_eff, 3),
        "z0_ohm": round(z_opt, 2),
        "freq_ghz": freq_ghz,
        "lambda_g_mm": round(lambda_g_mm, 2),
        "recommended_via_pitch_mm": round(min(1.5, lambda_g_mm / 20.0), 2),
    }


def add_cpwg_via_fence(
    cache: safety.ProjectCache,
    net: str,
    pitch_mm: float = 1.5,
    offset_mm: float = 0.75,
    via_size_mm: float = 0.40,
    via_drill_mm: float = 0.20,
    gnd_net: str = "GND",
    clearance_mm: float = 0.25,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Stitch lambda/20 GND fence vias along both sides of all segments on an RF net."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.clone_ast(pcb_path)
    id_to_name = board.net_ids(ast)

    net = board.resolve(board.routed_names(ast), net)
    gnd_net = board.resolve(board.all_names(ast), gnd_net)
    spatial = pcb_mod._SpatialIndex(ast)
    rf_segs: list[tuple[float, float, float, float]] = []
    for seg in sexpr.find(ast, "segment"):
        if pcb_mod._extract_net_name(seg, id_to_name) != net:
            continue
        st, en = sexpr.first(seg, "start"), sexpr.first(seg, "end")
        if st and en:
            rf_segs.append((sexpr.as_float(st[1]), sexpr.as_float(st[2]), sexpr.as_float(en[1]), sexpr.as_float(en[2])))

    if not rf_segs:
        return {"ok": False, "error": f"No routed segments for {net!r}"}
    placed: list[tuple[float, float]] = []
    new_vias: list[Any] = []
    seq = 0

    for x1, y1, x2, y2 in rf_segs:
        dx, dy = x2 - x1, y2 - y1
        ln = math.hypot(dx, dy)
        if ln < 0.5:
            continue
        ux, uy = dx / ln, dy / ln
        nx, ny = -uy, ux
        n_steps = max(1, int(ln // pitch_mm))
        for i in range(n_steps + 1):
            t = (i * pitch_mm) if i < n_steps else ln
            bx, by = x1 + ux * t, y1 + uy * t
            for side in (-1.0, 1.0):
                vx, vy = round(bx + side * nx * offset_mm, 3), round(by + side * ny * offset_mm, 3)
                # Check against obstacles & already placed fence vias
                if not spatial.is_via_clear(vx, vy, via_size_mm, via_drill_mm, gnd_net, clr=clearance_mm):
                    continue
                if any(math.hypot(vx - px, vy - py) < via_size_mm + 0.25 for px, py in placed):
                    continue
                placed.append((vx, vy))
                seq += 1
                new_vias.append([
                    Sym("via"),
                    [Sym("at"), vx, vy],
                    [Sym("size"), via_size_mm],
                    [Sym("drill"), via_drill_mm],
                    [Sym("layers"), "F.Cu", "B.Cu"],
                    [Sym("net"), gnd_net],
                    [Sym("uuid"), str(uuid.uuid5(uuid.NAMESPACE_DNS, f"neutron-rffence-{net}-{seq}"))],
                ])

    cp = None
    if not dry_run and new_vias:
        ast.extend(new_vias)
        _, cp = cache.save(pcb_path, ast, checkpoint_label="add_cpwg_via_fence", project_dir=pcb_path.parent)

    return {
        "ok": True,
        "net": net,
        "rf_segments": len(rf_segs),
        "vias_added": len(new_vias),
        "dry_run": dry_run,
        "checkpoint": cp,
    }


def add_sma_launch_void(
    cache: safety.ProjectCache,
    sma_ref: str,
    pad_num: str = "1",
    margin_mm: float = 0.25,
    void_layers: list[str] | None = None,
    dry_run: bool = False,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Place a copper-pour keepout void on In1.Cu directly under an SMA center launch pad."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.clone_ast(pcb_path)
    lays = void_layers or ["In1.Cu"]

    for fp in sexpr.find(ast, "footprint"):
        ref = next((str(p[2]) for p in sexpr.find(fp, "property") if len(p) >= 3 and p[1] == "Reference"), "")
        if ref != sma_ref:
            continue
        at = sexpr.first(fp, "at")
        if not at:
            continue
        fx, fy = sexpr.as_float(at[1]), sexpr.as_float(at[2])
        frot = math.radians(sexpr.as_float(at[3]) if len(at) > 3 else 0.0)
        ca, sa = math.cos(frot), math.sin(frot)
        for pad in sexpr.find(fp, "pad"):
            if str(pad[1]) != str(pad_num):
                continue
            pat, psz = sexpr.first(pad, "at"), sexpr.first(pad, "size")
            if not pat or not psz:
                continue
            lx, ly = sexpr.as_float(pat[1]), sexpr.as_float(pat[2])
            px, py = fx + lx * ca + ly * sa, fy - lx * sa + ly * ca
            pw, ph = sexpr.as_float(psz[1]), sexpr.as_float(psz[2])
            # Swap w/h if rotated ~90/270 deg
            if abs(math.sin(frot)) > 0.7:
                pw, ph = ph, pw
            x0, y0 = round(px - pw / 2.0 - margin_mm, 3), round(py - ph / 2.0 - margin_mm, 3)
            x1, y1 = round(px + pw / 2.0 + margin_mm, 3), round(py + ph / 2.0 + margin_mm, 3)
            zone = [
                Sym("zone"),
                [Sym("net"), 0],
                [Sym("net_name"), ""],
                [Sym("layers"), *lays],
                [Sym("uuid"), str(uuid.uuid5(uuid.NAMESPACE_DNS, f"neutron-smavoid-{sma_ref}-{pad_num}"))],
                [Sym("name"), f"{sma_ref}_RF_LAUNCH_VOID"],
                [Sym("hatch"), Sym("edge"), 0.5],
                [Sym("connect_pads"), [Sym("clearance"), 0]],
                [Sym("min_thickness"), 0.25],
                [Sym("keepout"),
                 [Sym("tracks"), Sym("not_allowed")],
                 [Sym("vias"), Sym("not_allowed")],
                 [Sym("pads"), Sym("allowed")],
                 [Sym("copperpour"), Sym("not_allowed")],
                 [Sym("footprints"), Sym("allowed")]],
                [Sym("polygon"), [Sym("pts"), [Sym("xy"), x0, y0], [Sym("xy"), x1, y0], [Sym("xy"), x1, y1], [Sym("xy"), x0, y1]]],
            ]
            cp = None
            if not dry_run:
                ast.append(zone)
                _, cp = cache.save(pcb_path, ast, checkpoint_label="add_sma_launch_void", project_dir=pcb_path.parent)
            return {"ok": True, "sma_ref": sma_ref, "void_rect": [x0, y0, x1, y1], "layers": lays, "dry_run": dry_run, "checkpoint": cp}

    return {"ok": False, "error": f"Pad {pad_num!r} on footprint {sma_ref!r} not found"}


def rf_isolation_audit(
    cache: safety.ProjectCache,
    rf_nets: list[str],
    aggressor_nets: list[str],
    min_sep_mm: float = 5.0,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Measure minimum planar separation between sensitive RF nets and noisy switching/clock aggressors."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast
    id_to_name = board.net_ids(ast)

    rf_pts: list[tuple[str, float, float]] = []
    agg_pts: list[tuple[str, float, float]] = []
    names = board.routed_names(ast)
    rf_set, agg_set = ({board.resolve(names, n) for n in group} for group in (rf_nets, aggressor_nets))
    if not rf_set or not agg_set or (rf_set | agg_set) - names:
        return {"ok": False, "error": "Missing RF or aggressor segments", "missing": sorted((rf_set | agg_set) - names)}

    for seg in sexpr.find(ast, "segment"):
        n = pcb_mod._extract_net_name(seg, id_to_name)
        st, en = sexpr.first(seg, "start"), sexpr.first(seg, "end")
        if not st or not en:
            continue
        mid = ((sexpr.as_float(st[1]) + sexpr.as_float(en[1])) / 2.0, (sexpr.as_float(st[2]) + sexpr.as_float(en[2])) / 2.0)
        if n in rf_set:
            rf_pts.extend([(n, sexpr.as_float(st[1]), sexpr.as_float(st[2])), (n, mid[0], mid[1]), (n, sexpr.as_float(en[1]), sexpr.as_float(en[2]))])
        elif n in agg_set:
            agg_pts.extend([(n, sexpr.as_float(st[1]), sexpr.as_float(st[2])), (n, mid[0], mid[1]), (n, sexpr.as_float(en[1]), sexpr.as_float(en[2]))])

    min_d = 1e9
    closest: dict[str, Any] | None = None
    for rn, rx, ry in rf_pts:
        for an, ax, ay in agg_pts:
            d = math.hypot(rx - ax, ry - ay)
            if d < min_d:
                min_d = d
                closest = {"rf_net": rn, "aggressor_net": an, "distance_mm": round(d, 2)}

    return {
        "ok": (min_d >= min_sep_mm) if closest else False,
        "min_required_mm": min_sep_mm,
        "min_observed_mm": round(min_d, 2) if closest else None,
        "closest_pair": closest,
    }
