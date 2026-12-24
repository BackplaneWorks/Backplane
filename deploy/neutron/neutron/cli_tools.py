"""KiCad CLI integration: ERC, DRC, parity, layout rules, cropped PNG visual review, JLCPCB fab outputs."""
from __future__ import annotations

import csv
import json
import math
import tempfile
import zipfile
from collections import defaultdict
from pathlib import Path
from typing import Any

from . import pcb as pcb_mod
from . import board, safety, schematic, sexpr, verify
from .kicli import cli_version, run_cli
from .shape import strip_empty, summarize_drc, summarize_erc


def run_erc(
    cache: safety.ProjectCache,
    sheet: str | None = None,
    project: str | None = None,
    limit: int = 30,
    severity: str | None = None,
) -> dict[str, Any]:
    sch_path = cache.resolve_file(".kicad_sch", explicit_path=sheet, project=project)
    with tempfile.TemporaryDirectory(prefix="neutron-erc-") as td:
        out_json = Path(td) / "erc.json"
        proc = run_cli(["sch", "erc", "--format", "json", "--severity-all", "-o", str(out_json), str(sch_path)],
            timeout=45,
        )
        if proc.returncode or not out_json.is_file():
            return {"ok": False, "error": f"kicad-cli sch erc failed (rc={proc.returncode}): {proc.stderr or proc.stdout}"}
        report = json.loads(out_json.read_text(encoding="utf-8"))
    summary = summarize_erc(report, limit=limit, severity_filter=severity)
    summary["file"] = sch_path.name
    return summary


def run_drc(
    cache: safety.ProjectCache,
    pcb: str | None = None,
    project: str | None = None,
    refill_zones: bool = True,
    save_board: bool = False,
    schematic_parity: bool = False,
    limit: int = 30,
    severity: str | None = None,
) -> dict[str, Any]:
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    with tempfile.TemporaryDirectory(prefix="neutron-drc-") as td:
        out_json = Path(td) / "drc.json"
        cmd = ["pcb", "drc", "--format", "json", "--severity-all", "--units", "mm"]
        refill_supported = (cli_version() or "").split(".")[0] != "9"
        if save_board and refill_zones and not refill_supported:
            return {"ok": False, "error": "KiCad 9's command line cannot save refilled zones. Use nt.fill_zones()."}
        if refill_zones and refill_supported:
            cmd.append("--refill-zones")
            if save_board:
                cmd.append("--save-board")
        if schematic_parity:
            cmd.append("--schematic-parity")
        cmd.extend(["-o", str(out_json), str(pcb_path)])
        proc = run_cli(cmd, timeout=90)
        if proc.returncode or not out_json.is_file():
            return {"ok": False, "error": f"kicad-cli pcb drc failed (rc={proc.returncode}): {proc.stderr or proc.stdout}"}
        report = json.loads(out_json.read_text(encoding="utf-8"))
    if save_board:
        # Refresh cache stamp so subsequent edits don't flag our own zone-refill save as external modification
        cache.invalidate(pcb_path)
        cache.load(pcb_path, allow_reload=True)
    summary = summarize_drc(report, limit=limit, severity_filter=severity)
    summary["file"] = pcb_path.name
    summary["zones_refilled"] = refill_zones and refill_supported
    if refill_zones and not refill_supported:
        summary["note"] = "KiCad 9's CLI checks the zone fills as saved. Refresh them with nt.fill_zones()."
    return summary


def check_parity(cache: safety.ProjectCache, sheet: str | None = None, pcb: str | None = None, project: str | None = None) -> dict[str, Any]:
    """Compare authoritative schematic netlist (from kicad-cli) against PCB footprint pads & nets."""
    sch_path = cache.resolve_file(".kicad_sch", explicit_path=sheet, project=project)
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    netdata = schematic.export_netlist_data(sch_path)
    sch_parts = netdata["parts"]

    pcb_ast = cache.load(pcb_path).ast
    pcb_parts: dict[str, dict[str, str]] = {}
    for fp in sexpr.find(pcb_ast, "footprint"):
        ref = sexpr.get_property(fp, "Reference")
        if not ref:
            continue
        pmap: dict[str, str] = {}
        for pad in sexpr.find(fp, "pad"):
            pnum = str(pad[1]) if len(pad) > 1 else ""
            if pnum:
                pmap[pnum] = str(sexpr.scalar(pad, "net", ""))
        pcb_parts[ref] = pmap

    missing_on_pcb = sorted(r for r in sch_parts if r not in pcb_parts)
    extra_on_pcb = sorted(r for r in pcb_parts if r not in sch_parts)
    net_mismatches: list[dict[str, Any]] = []
    missing_pads: list[str] = []

    for ref, sp in sorted(sch_parts.items()):
        if ref not in pcb_parts:
            continue
        pmap = pcb_parts[ref]
        for pnum, snet in sorted((sp.get("pins") or {}).items()):
            if pnum not in pmap:
                missing_pads.append(f"{ref}.{pnum}")
            elif pmap[pnum] != snet:
                net_mismatches.append({"pin": f"{ref}.{pnum}", "sch": snet, "pcb": pmap[pnum]})

    ok = not missing_on_pcb and not extra_on_pcb and not net_mismatches and not missing_pads
    return strip_empty({
        "ok": ok,
        "sch_parts": len(sch_parts),
        "pcb_parts": len(pcb_parts),
        "missing_on_pcb": missing_on_pcb[:30],
        "extra_on_pcb": extra_on_pcb[:30],
        "missing_pads": missing_pads[:30],
        "net_mismatches_count": len(net_mismatches),
        "net_mismatches": net_mismatches[:30],
    })


def check_layout_rules(cache: safety.ProjectCache, pcb: str | None = None, project: str | None = None) -> dict[str, Any]:
    """Check PCB layout discipline: >=135° bends, staggered vias, decoupling proximity."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast

    copper = board.copper_layers(ast)
    # 1. Check track bend angles at shared segment endpoints per (layer, net)
    adj: dict[tuple[str, str, float, float], list[tuple[float, float]]] = defaultdict(list)
    non_45 = 0
    for seg in sexpr.find(ast, "segment"):
        st, en = sexpr.first(seg, "start"), sexpr.first(seg, "end")
        if not st or not en:
            continue
        a = (round(sexpr.as_float(st[1]), 3), round(sexpr.as_float(st[2]), 3))
        b = (round(sexpr.as_float(en[1]), 3), round(sexpr.as_float(en[2]), 3))
        dx, dy = b[0] - a[0], b[1] - a[1]
        if math.hypot(dx, dy) < 1e-3:
            continue
        if not (abs(dx) < 5e-3 or abs(dy) < 5e-3 or abs(abs(dx) - abs(dy)) < 5e-3):
            non_45 += 1
        lay = str(sexpr.scalar(seg, "layer", ""))
        net = str(sexpr.scalar(seg, "net", ""))
        adj[(lay, net, a[0], a[1])].append(b)
        adj[(lay, net, b[0], b[1])].append(a)

    # Collect pad & via copper regions so intentional branches/exits at pads or vias aren't falsely flagged as free-space bends
    terminal_tht: dict[str, list[tuple[float, float, float]]] = defaultdict(list)
    terminal_smd: dict[tuple[str, str], list[tuple[float, float, float, float]]] = defaultdict(list)
    for fp in sexpr.find(ast, "footprint"):
        _, _, frot, flay = pcb_mod._fp_pose(fp)
        for p in sexpr.find(fp, "pad"):
            pnet = str(sexpr.scalar(p, "net", ""))
            if not pnet:
                continue
            px, py = pcb_mod._pad_world_pos(fp, p)
            sz = sexpr.first(p, "size")
            sw = sexpr.as_float(sz[1]) if sz and len(sz) >= 3 else 0.4
            sh = sexpr.as_float(sz[2]) if sz and len(sz) >= 3 else 0.4
            pat = sexpr.first(p, "at")
            prot = sexpr.as_float(pat[3]) if pat and len(pat) > 3 else frot
            if abs(prot % 180.0 - 90.0) < 30.0:
                sw, sh = sh, sw
            lays = board.layers_of(p, copper, [flay])
            if str(p[2] if len(p) > 2 else "") in ("thru_hole", "np_thru_hole") or "*.Cu" in lays:
                terminal_tht[pnet].append((px, py, max(sw, sh) / 2.0 + 0.12))
            else:
                for ly in lays:
                    if ly.endswith(".Cu"):
                        terminal_smd[(ly, pnet)].append((px, py, sw / 2.0 + 0.12, sh / 2.0 + 0.12))
    for v in sexpr.find(ast, "via"):
        vnet = str(sexpr.scalar(v, "net", ""))
        at = sexpr.first(v, "at")
        if vnet and at and len(at) >= 3:
            vr = sexpr.as_float(sexpr.scalar(v, "size", 0.45)) / 2.0 + 0.12
            terminal_tht[vnet].append((sexpr.as_float(at[1]), sexpr.as_float(at[2]), vr))

    def _at_terminal(lay: str, net: str, vx: float, vy: float) -> bool:
        for tx, ty, tr in terminal_tht.get(net, ()):
            if abs(vx - tx) <= tr and abs(vy - ty) <= tr and math.hypot(vx - tx, vy - ty) <= tr:
                return True
        for px, py, rx, ry in terminal_smd.get((lay, net), ()):
            if abs(vx - px) <= rx and abs(vy - py) <= ry:
                return True
        return False

    sharp_bends: list[dict[str, Any]] = []
    for (lay, net, vx, vy), nbrs in adj.items():
        if len(nbrs) != 2:
            continue
        if _at_terminal(lay, net, vx, vy):
            continue
        p1, p2 = nbrs[0], nbrs[1]
        # Vectors pointing AWAY from vertex (vx, vy)
        u1 = (p1[0] - vx, p1[1] - vy)
        u2 = (p2[0] - vx, p2[1] - vy)
        n1, n2 = math.hypot(*u1), math.hypot(*u2)
        if n1 < 1e-3 or n2 < 1e-3:
            continue
        # Interior angle between u1 and u2 should be >= 135 deg (cos <= -0.7071)
        cos_int = (u1[0] * u2[0] + u1[1] * u2[1]) / (n1 * n2)
        if cos_int > -0.68:
            deg = round(math.degrees(math.acos(max(-1.0, min(1.0, cos_int)))), 1)
            sharp_bends.append({"net": net, "layer": lay, "at": [vx, vy], "angle_deg": deg})

    # 2. Check for long straight rows of >=6 collinear tightly spaced vias (slot risk across plane)
    vias_xy = []
    for v in sexpr.find(ast, "via"):
        at = sexpr.first(v, "at")
        if at:
            vias_xy.append((round(sexpr.as_float(at[1]), 2), round(sexpr.as_float(at[2]), 2), str(sexpr.scalar(v, "net", ""))))
    by_x: dict[float, list[float]] = defaultdict(list)
    by_y: dict[float, list[float]] = defaultdict(list)
    for vx, vy, _ in vias_xy:
        by_x[round(vx, 1)].append(vy)
        by_y[round(vy, 1)].append(vx)
    via_rows = []
    for axis, buckets in (("x", by_x), ("y", by_y)):
        for coord, vals in buckets.items():
            if len(vals) < 6:
                continue
            sv = sorted(vals)
            run = 1
            for a, b in zip(sv, sv[1:]):
                if 0.2 <= (b - a) <= 1.2:
                    run += 1
                else:
                    if run >= 6:
                        via_rows.append({"axis": axis, "coord": coord, "run": run})
                    run = 1
            if run >= 6:
                via_rows.append({"axis": axis, "coord": coord, "run": run})

    return strip_empty({
        "ok": len(sharp_bends) == 0 and non_45 == 0 and len(via_rows) == 0,
        "non_45deg_segments": non_45,
        "sharp_bends_count": len(sharp_bends),
        "sharp_bends": sharp_bends[:20],
        "tight_collinear_via_rows": via_rows[:10],
    })


def check_craftsmanship(
    cache: safety.ProjectCache,
    pcb: str | None = None,
    project: str | None = None,
    stubby_threshold_mm: float = 0.65,
) -> dict[str, Any]:
    """Audit PCB craftsmanship rules: bends >=135°, generous 45° miters, zero stubs, tight parallel bundles, decoupling proximity."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    ast = cache.load(pcb_path).ast
    base = check_layout_rules(cache, pcb=pcb, project=project)

    # 1. Count stubby 45-degree chamfers (< stubby_threshold_mm leg flanked by orthogonal H/V segments)
    adj_seg: dict[tuple[str, str, tuple[float, float]], list[tuple[tuple[float, float], float]]] = defaultdict(list)
    segs_by_layer_dir: dict[tuple[str, str], list[tuple[float, float, float, str]]] = defaultdict(list)
    for seg in sexpr.find(ast, "segment"):
        st, en = sexpr.first(seg, "start"), sexpr.first(seg, "end")
        if not st or not en:
            continue
        a = (round(sexpr.as_float(st[1]), 3), round(sexpr.as_float(st[2]), 3))
        b = (round(sexpr.as_float(en[1]), 3), round(sexpr.as_float(en[2]), 3))
        dx, dy = b[0] - a[0], b[1] - a[1]
        slen = math.hypot(dx, dy)
        if slen < 1e-3:
            continue
        lay = str(sexpr.scalar(seg, "layer", ""))
        net = str(sexpr.scalar(seg, "net", ""))
        adj_seg[(lay, net, a)].append((b, slen))
        adj_seg[(lay, net, b)].append((a, slen))
        if abs(dx) < 5e-3 and slen >= 4.0:
            segs_by_layer_dir[(lay, "V")].append((a[0], min(a[1], b[1]), max(a[1], b[1]), net))
        elif abs(dy) < 5e-3 and slen >= 4.0:
            segs_by_layer_dir[(lay, "H")].append((a[1], min(a[0], b[0]), max(a[0], b[0]), net))

    stubby_chamfers: list[dict[str, Any]] = []
    for seg in sexpr.find(ast, "segment"):
        st, en = sexpr.first(seg, "start"), sexpr.first(seg, "end")
        if not st or not en:
            continue
        a = (round(sexpr.as_float(st[1]), 3), round(sexpr.as_float(st[2]), 3))
        b = (round(sexpr.as_float(en[1]), 3), round(sexpr.as_float(en[2]), 3))
        dx, dy = b[0] - a[0], b[1] - a[1]
        if abs(dx) < 5e-3 or abs(dy) < 5e-3 or abs(abs(dx) - abs(dy)) > 8e-3:
            continue
        leg = max(abs(dx), abs(dy))
        if leg >= stubby_threshold_mm:
            continue
        lay = str(sexpr.scalar(seg, "layer", ""))
        net = str(sexpr.scalar(seg, "net", ""))
        na = adj_seg[(lay, net, a)]
        nb = adj_seg[(lay, net, b)]
        if len(na) == 2 and len(nb) == 2:
            # Check if flanked by orthogonal H and V segments
            oa = [p for p, _ in na if p != b]
            ob = [p for p, _ in nb if p != a]
            if oa and ob:
                d1 = pcb_mod._is_ortho_dir(a[0] - oa[0][0], a[1] - oa[0][1])
                d2 = pcb_mod._is_ortho_dir(ob[0][0] - b[0], ob[0][1] - b[1])
                if d1 and d2 and d1 != d2:
                    stubby_chamfers.append({"net": net, "layer": lay, "leg_mm": round(leg, 3), "at": [a[0], a[1]]})

    # 2. Count dangling stubs on a copy
    ast_copy = safety.clone(ast)
    stub_res = pcb_mod._prune_dangling_stubs(ast_copy)

    # 3. Detect loose parallel same-direction runs (0.42–1.25mm center pitch over >=6mm overlap) that could be scrunched
    loose_pairs = 0
    loose_samples: list[dict[str, Any]] = []
    for (lay, orient), items in segs_by_layer_dir.items():
        items.sort(key=lambda t: t[0])
        for i in range(len(items)):
            c1, s1, e1, n1 = items[i]
            for j in range(i + 1, len(items)):
                c2, s2, e2, n2 = items[j]
                gap = c2 - c1
                if gap > 1.25:
                    break
                if gap < 0.42 or n1 == n2:
                    continue
                ov = min(e1, e2) - max(s1, s2)
                if ov >= 6.0:
                    loose_pairs += 1
                    if len(loose_samples) < 12:
                        loose_samples.append({
                            "layer": lay,
                            "axis": orient,
                            "nets": [n1, n2],
                            "pitch_mm": round(gap, 2),
                            "overlap_mm": round(ov, 1),
                        })

    # 4. Decoupling cap distance audit (small 2-pin caps with one GND pad and one power rail pad vs nearest IC supply pad)
    ic_pwr_pads: dict[str, list[tuple[float, float, str]]] = defaultdict(list)
    decoupling_far: list[dict[str, Any]] = []
    caps: list[tuple[str, float, float, str]] = []
    for fp in sexpr.find(ast, "footprint"):
        ref = sexpr.get_property(fp, "Reference") or ""
        pads = sexpr.find(fp, "pad")
        if ref.startswith("U") and len(pads) >= 8:
            for p in pads:
                pnet = str(sexpr.scalar(p, "net", ""))
                if pnet and "GND" not in pnet and (pnet.lstrip("/").startswith("+") or "VDD" in pnet.upper() or "VCC" in pnet.upper() or "AVD" in pnet.upper()):
                    px, py = pcb_mod._pad_world_pos(fp, p)
                    ic_pwr_pads[pnet].append((px, py, ref))
        elif ref.startswith("C") and len(pads) == 2:
            pnets = [str(sexpr.scalar(p, "net", "")) for p in pads]
            if any(n.endswith("GND") for n in pnets):
                other = [n for n in pnets if n and not n.endswith("GND")]
                if other and (other[0].lstrip("/").startswith("+") or "VDD" in other[0].upper() or "AVD" in other[0].upper()):
                    fx, fy = pcb_mod._pad_world_pos(fp, pads[pnets.index(other[0])])
                    caps.append((ref, fx, fy, other[0]))
    for cref, cx, cy, rail in caps:
        targets = ic_pwr_pads.get(rail)
        if not targets:
            continue
        best_d, best_u = min((math.hypot(cx - ix, cy - iy), uref) for ix, iy, uref in targets)
        if best_d > 6.0:
            decoupling_far.append({"cap": cref, "rail": rail, "nearest_ic": best_u, "dist_mm": round(best_d, 2)})

    ok = (
        base.get("sharp_bends_count", 0) == 0
        and base.get("non_45deg_segments", 0) == 0
        and stub_res["stubs_pruned"] == 0
        and len(stubby_chamfers) == 0
    )
    return strip_empty({
        "ok": ok,
        "dangling_stubs": stub_res["stubs_pruned"],
        "dangling_stub_nets": stub_res.get("pruned_nets"),
        "sharp_bends_count": base.get("sharp_bends_count", 0),
        "sharp_bends": base.get("sharp_bends"),
        "non_45deg_segments": base.get("non_45deg_segments", 0),
        "stubby_chamfers_count": len(stubby_chamfers),
        "stubby_chamfers": stubby_chamfers[:15],
        "loose_parallel_pairs": loose_pairs,
        "loose_parallel_samples": loose_samples,
        "tight_collinear_via_rows": base.get("tight_collinear_via_rows"),
        "decoupling_far_count": len(decoupling_far),
        "decoupling_far": decoupling_far[:12],
    })


def render_pcb(
    cache: safety.ProjectCache,
    output_path: str,
    layers: list[str] | None = None,
    region: list[float] | None = None,
    dpi: int = 200,
    mode: str = "2d",
    side: str = "top",
    width: int = 1600,
    height: int = 1000,
    exclude_value: bool = True,
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Render a PCB region & layer subset to PNG (2D via PDF+PyMuPDF or 3D via kicad-cli pcb render)."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    out_png = cache.out_path(output_path, pcb_path.parent)
    out_png.parent.mkdir(parents=True, exist_ok=True)

    if mode == "3d":
        cmd = [
            "pcb", "render",
            "--side", side,
            "--width", str(width),
            "--height", str(height),
            "--quality", "basic",
            "--use-board-stackup-colors",
            "-o", str(out_png),
            str(pcb_path),
        ]
        proc = run_cli(cmd, timeout=90)
        if proc.returncode != 0 or not out_png.is_file():
            return {"ok": False, "error": f"3D render failed: {proc.stderr or proc.stdout}"}
        return {"ok": True, "mode": "3d", "side": side, "path": str(out_png), "size_px": [width, height]}

    import pymupdf  # type: ignore

    lay_list = [pcb_mod.norm_layer(l) for l in (layers or ["F.Cu", "F.SilkS", "F.Mask", "Edge.Cuts"])]
    ast = cache.load(pcb_path).ast
    bbox = pcb_mod.board_bbox(ast)

    with tempfile.TemporaryDirectory(prefix="neutron-render-") as td:
        tmp_pdf = Path(td) / "board.pdf"
        cmd = ["pcb", "export", "pdf", "-l", ",".join(lay_list)]
        if exclude_value:
            cmd.append("--ev")
        cmd.extend(["-o", str(tmp_pdf), str(pcb_path)])
        proc = run_cli(cmd, timeout=60)
        if proc.returncode != 0 or not tmp_pdf.is_file():
            return {"ok": False, "error": f"PDF export failed: {proc.stderr or proc.stdout}"}

        doc = pymupdf.open(str(tmp_pdf))
        page = doc[0]
        # KiCad PDF uses 1:1 mm -> points (72 pt / 25.4 mm) from page origin (0,0)
        mm_to_pt = 72.0 / 25.4
        clip = None
        crop_mm = None
        if region and len(region) == 4:
            x0, y0, x1, y1 = map(float, region)
            crop_mm = [x0, y0, x1, y1]
            clip = pymupdf.Rect(x0 * mm_to_pt, y0 * mm_to_pt, x1 * mm_to_pt, y1 * mm_to_pt)
        elif bbox:
            pad = 3.0
            x0, y0, x1, y1 = max(0.0, bbox[0] - pad), max(0.0, bbox[1] - pad), bbox[2] + pad, bbox[3] + pad
            crop_mm = [round(x0, 2), round(y0, 2), round(x1, 2), round(y1, 2)]
            clip = pymupdf.Rect(x0 * mm_to_pt, y0 * mm_to_pt, x1 * mm_to_pt, y1 * mm_to_pt)

        pix = page.get_pixmap(dpi=int(dpi), clip=clip)
        pix.save(str(out_png))
        w_px, h_px = pix.width, pix.height
        doc.close()

    return strip_empty({
        "ok": True,
        "mode": "2d",
        "path": str(out_png),
        "layers": lay_list,
        "region_mm": crop_mm,
        "dpi": dpi,
        "size_px": [w_px, h_px],
    })


def render_schematic(
    cache: safety.ProjectCache,
    output_path: str,
    page: int = 1,
    region: list[float] | None = None,
    dpi: int = 180,
    sheet: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Render a schematic sheet (or cropped mm region) to PNG via kicad-cli PDF + PyMuPDF."""
    import pymupdf  # type: ignore

    sch_path = cache.resolve_file(".kicad_sch", explicit_path=sheet, project=project)
    out_png = cache.out_path(output_path, sch_path.parent)
    out_png.parent.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="neutron-schrender-") as td:
        tmp_pdf = Path(td) / "sch.pdf"
        proc = run_cli(["sch", "export", "pdf", "-o", str(tmp_pdf), str(sch_path)],
            timeout=60,
        )
        if proc.returncode != 0 or not tmp_pdf.is_file():
            return {"ok": False, "error": f"Schematic PDF export failed: {proc.stderr or proc.stdout}"}
        doc = pymupdf.open(str(tmp_pdf))
        pidx = max(0, min(len(doc) - 1, int(page) - 1))
        pg = doc[pidx]
        mm_to_pt = 72.0 / 25.4
        clip = None
        if region and len(region) == 4:
            x0, y0, x1, y1 = map(float, region)
            clip = pymupdf.Rect(x0 * mm_to_pt, y0 * mm_to_pt, x1 * mm_to_pt, y1 * mm_to_pt)
        pix = pg.get_pixmap(dpi=int(dpi), clip=clip)
        pix.save(str(out_png))
        w_px, h_px = pix.width, pix.height
        total_pages = len(doc)
        doc.close()

    return strip_empty({
        "ok": True,
        "path": str(out_png),
        "page": pidx + 1,
        "total_pages": total_pages,
        "region_mm": region,
        "dpi": dpi,
        "size_px": [w_px, h_px],
    })


# ------------------------------------------------------------------ JLCPCB Fabrication Outputs

def export_gerbers_and_drill(
    cache: safety.ProjectCache,
    out_dir: str = "fab",
    pcb: str | None = None,
    project: str | None = None,
    make_zip: bool = True,
    extra_layers: list[str] | None = None,
    subtract_soldermask: bool = False,
) -> dict[str, Any]:
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    dest = cache.out_path(out_dir, pcb_path.parent)
    gerb_dir = dest / "gerbers"
    gerb_dir.mkdir(parents=True, exist_ok=True)

    layers = board.copper_layers(cache.load(pcb_path).ast) + [
        "F.Mask", "B.Mask", "F.Paste", "B.Paste", "F.SilkS", "B.SilkS", "Edge.Cuts",
    ] + (extra_layers or [])
    # Do not accidentally zip plots left by a previous release.
    with tempfile.TemporaryDirectory(dir=dest) as temp:
        stage = Path(temp)
        options = ["--subtract-soldermask"] if subtract_soldermask else ["--no-x2"]
        p1 = run_cli(["pcb", "export", "gerbers", "--layers", ",".join(layers),
             *options, "--use-drill-file-origin", "-o", str(stage) + "/", str(pcb_path)],
            timeout=60,
        )
        if p1.returncode != 0:
            return {"ok": False, "error": f"Gerber export failed: {p1.stderr or p1.stdout}"}

        p2 = run_cli(["pcb", "export", "drill", "--format", "excellon", "--drill-origin", "plot",
             "--excellon-units", "mm", "--generate-map", "--map-format", "gerberx2", "-o", str(stage) + "/", str(pcb_path)],
            timeout=60,
        )
        if p2.returncode != 0:
            return {"ok": False, "error": f"Drill export failed: {p2.stderr or p2.stdout}"}

        files = sorted(f.name for f in stage.iterdir() if f.is_file())
        for name in files:
            (stage / name).replace(gerb_dir / name)
    zip_path = None
    if make_zip:
        zip_path = dest / f"{pcb_path.stem}-gerbers.zip"
        with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED) as zf:
            for fname in files:
                zf.write(gerb_dir / fname, arcname=fname)

    return strip_empty({
        "ok": True,
        "dir": str(gerb_dir),
        "file_count": len(files),
        "files": files,
        "zip": str(zip_path) if zip_path else None,
    })


def export_bom_jlc(
    cache: safety.ProjectCache,
    output_path: str = "fab/bom-jlcpcb.csv",
    sheet: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Generate JLCPCB-formatted grouped BOM CSV (Comment, Designator, Footprint, LCSC Part #, MPN, Sourcing)."""
    sch_path = cache.resolve_file(".kicad_sch", explicit_path=sheet, project=project)
    out = cache.out_path(output_path, sch_path.parent)
    out.parent.mkdir(parents=True, exist_ok=True)

    netdata = schematic.export_netlist_data(sch_path)
    groups: dict[tuple[str, str, str, str, str], list[str]] = defaultdict(list)
    dnp_refs = []
    missing_lcsc = []
    mech_prefixes = ("MountingHole", "TestPoint", "SolderWire", "Fiducial")

    for ref, p in sorted(netdata["parts"].items()):
        if p.get("dnp"):
            dnp_refs.append(ref)
            continue
        val = p.get("value", "")
        fp = p.get("footprint", "").split(":", 1)[-1]
        lcsc = p.get("lcsc", "")
        mpn = p.get("mpn", "")
        sourcing = p.get("sourcing", "")
        if not sourcing:
            if any(fp.startswith(pref) for pref in mech_prefixes):
                sourcing = "Mechanical/Non-BOM"
            elif lcsc:
                sourcing = "JLC/LCSC"
            else:
                sourcing = "Consigned/Hand-Solder"
        groups[(val, fp, lcsc, mpn, sourcing)].append(ref)

    with open(out, "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        w.writerow(["Comment", "Designator", "Footprint", "LCSC Part #", "MPN", "Qty", "Sourcing"])
        for (val, fp, lcsc, mpn, sourcing), refs in sorted(groups.items(), key=lambda kv: kv[1][0]):
            if not lcsc and sourcing != "Mechanical/Non-BOM":
                missing_lcsc.append({"refs": refs, "value": val, "mpn": mpn, "sourcing": sourcing})
            w.writerow([val, ",".join(sorted(refs)), fp, lcsc, mpn, len(refs), sourcing])

    return strip_empty({
        "ok": True,
        "path": str(out),
        "bom_lines": len(groups),
        "total_populated": sum(len(v) for v in groups.values()),
        "dnp_count": len(dnp_refs),
        "dnp_refs": dnp_refs,
        "missing_lcsc_lines": len(missing_lcsc),
    })


def export_cpl_jlc(
    cache: safety.ProjectCache,
    output_path: str = "fab/cpl-jlcpcb.csv",
    pcb: str | None = None,
    project: str | None = None,
) -> dict[str, Any]:
    """Generate JLCPCB-formatted Pick-and-Place (CPL) CSV from kicad-cli pos export."""
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    out = cache.out_path(output_path, pcb_path.parent)
    out.parent.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="neutron-cpl-") as td:
        raw_csv = Path(td) / "raw.csv"
        proc = run_cli(["pcb", "export", "pos", "--format", "csv", "--units", "mm", "--side", "both", "--exclude-dnp", "-o", str(raw_csv), str(pcb_path)],
            timeout=30,
        )
        if proc.returncode != 0 or not raw_csv.is_file():
            return {"ok": False, "error": f"CPL export failed: {proc.stderr or proc.stdout}"}
        rows = []
        with open(raw_csv, newline="", encoding="utf-8") as rf:
            reader = csv.DictReader(rf)
            for r in reader:
                side = "top" if str(r.get("Side", "top")).lower() in ("top", "front", "f.cu") else "bottom"
                rows.append([
                    r.get("Ref", ""),
                    f"{float(r.get('PosX', 0)):.4f}mm",
                    f"{float(r.get('PosY', 0)):.4f}mm",
                    side,
                    f"{float(r.get('Rot', 0)) % 360:.2f}",
                ])

    with open(out, "w", newline="", encoding="utf-8") as wf:
        w = csv.writer(wf)
        w.writerow(["Designator", "Mid X", "Mid Y", "Layer", "Rotation"])
        w.writerows(rows)

    return {"ok": True, "path": str(out), "placements": len(rows)}
