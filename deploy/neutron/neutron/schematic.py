"""KiCad 10 project & schematic engine: hierarchical sheets, netclasses, transactional batch edits, PCB sync."""
from __future__ import annotations

import json
import math
import re
import tempfile
from pathlib import Path
from typing import Any

from . import board, libraries, safety, sexpr
from .errors import NeutronError
from .kicli import run_cli
from .sexpr import Sym
from .shape import paginate, strip_empty

SCH_VERSION = 20260306
PCB_VERSION = 20260206


def default_project_json(name: str, netclasses: list[dict[str, Any]] | None = None) -> dict[str, Any]:
    """Generate a valid KiCad 10 `.kicad_pro` JSON dictionary with clean DRC/netclass defaults."""
    ncs = [
        {
            "bus_width": 12,
            "clearance": 0.127,
            "color": "",
            "diff_pair_gap": 0.15,
            "diff_pair_via_gap": 0.25,
            "diff_pair_width": 0.15,
            "line_style": 0,
            "microvia_diameter": 0.3,
            "microvia_drill": 0.1,
            "name": "Default",
            "pcb_color": "rgba(0, 0, 0, 0.000)",
            "priority": 2147483647,
            "schematic_color": "rgba(0, 0, 0, 0.000)",
            "track_width": 0.15,
            "via_diameter": 0.45,
            "via_drill": 0.2,
            "wire_width": 6,
        }
    ]
    for idx, nc in enumerate(netclasses or [], start=1):
        entry = dict(ncs[0])
        entry["priority"] = idx
        entry.update(nc)
        ncs.append(entry)

    return {
        "board": {
            "3dviewports": [],
            "design_settings": {
                "defaults": {
                    "board_outline_line_width": 0.1,
                    "copper_line_width": 0.2,
                    "copper_text_size_h": 1.5,
                    "copper_text_size_v": 1.5,
                    "copper_text_thickness": 0.3,
                    "fab_line_width": 0.1,
                    "fab_text_size_h": 1.0,
                    "fab_text_size_v": 1.0,
                    "fab_text_thickness": 0.15,
                    "other_line_width": 0.1,
                    "silk_line_width": 0.12,
                    "silk_text_size_h": 0.8,
                    "silk_text_size_v": 0.8,
                    "silk_text_thickness": 0.15,
                },
                "rules": {
                    "min_clearance": 0.1,
                    "min_copper_edge_clearance": 0.3,
                    "min_hole_clearance": 0.2,
                    "min_hole_to_hole": 0.25,
                    "min_microvia_diameter": 0.2,
                    "min_microvia_drill": 0.1,
                    "min_resolved_spokes": 2,
                    "min_silk_clearance": 0.0,
                    "min_text_height": 0.5,
                    "min_text_thickness": 0.08,
                    "min_through_hole_diameter": 0.2,
                    "min_track_width": 0.1,
                    "min_via_annular_width": 0.075,
                    "min_via_diameter": 0.4,
                    "solder_mask_clearance": 0.0,
                    "solder_mask_min_width": 0.0,
                },
                "rule_severities": {
                    "lib_footprint_issues": "warning",
                    "lib_footprint_mismatch": "warning",
                    "silk_over_copper": "warning",
                    "silk_overlap": "warning",
                    "solder_mask_bridge": "warning",
                },
            },
            "layer_presets": [],
            "viewports": [],
        },
        "meta": {"filename": f"{name}.kicad_pro", "version": 3},
        "net_settings": {
            "classes": ncs,
            "meta": {"version": 4},
            "net_colors": None,
            "netclass_assignments": None,
            "netclass_patterns": [],
        },
        "pcbnew": {"last_paths": {}, "page_layout_descr_file": ""},
        "schematic": {
            "annotate_start_num": 0,
            "drawing": {
                "dashed_lines_dash_length_ratio": 12.0,
                "dashed_lines_gap_length_ratio": 3.0,
                "default_line_thickness": 6.0,
                "default_text_size": 50.0,
                "field_names": [],
                "intersheets_ref_own_page": False,
                "intersheets_ref_prefix": "",
                "intersheets_ref_short": False,
                "intersheets_ref_show": False,
                "intersheets_ref_suffix": "",
                "junction_size_choice": 3,
                "label_size_ratio": 0.375,
                "operating_point_overlay_i_precision": 3,
                "operating_point_overlay_i_range": "~A",
                "operating_point_overlay_v_precision": 3,
                "operating_point_overlay_v_range": "~V",
                "overbar_offset_ratio": 1.23,
                "pin_symbol_size": 25.0,
                "text_offset_ratio": 0.15,
            },
            "meta": {"version": 1},
            "net_format_name": "",
            "page_layout_descr_file": "",
            "plot_directory": "",
            "spice_current_sheet_as_root": False,
            "spice_external_command": "spice \"%I\"",
            "spice_model_current_sheet_as_root": True,
            "spice_save_all_currents": False,
            "spice_save_all_dissipations": False,
            "spice_save_all_node_voltages": False,
            "spice_save_all_power": False,
            "subpart_first_id": 65,
            "subpart_id_separator": 0,
        },
        "sheets": [],
        "text_variables": {},
    }


def blank_schematic_ast(
    title: str = "",
    rev: str = "A",
    paper: str = "A3",
    sheet_uuid: str | None = None,
    page: str = "1",
) -> list[Any]:
    uid = sheet_uuid or sexpr.new_uuid()
    tb: list[Any] = [Sym("title_block")]
    if title:
        tb.append([Sym("title"), title])
    if rev:
        tb.append([Sym("rev"), rev])
    return [
        Sym("kicad_sch"),
        [Sym("version"), SCH_VERSION],
        [Sym("generator"), "neutron"],
        [Sym("generator_version"), "10.0"],
        [Sym("uuid"), uid],
        [Sym("paper"), paper],
        tb,
        [Sym("lib_symbols")],
        [Sym("sheet_instances"), [Sym("path"), "/", [Sym("page"), page]]],
        [Sym("embedded_fonts"), Sym("no")],
    ]


def blank_pcb_ast(copper_layers: int = 4, thickness: float = 1.6) -> list[Any]:
    if copper_layers == 2:
        cu_layers = [[0, "F.Cu", Sym("signal")], [2, "B.Cu", Sym("signal")]]
    elif copper_layers == 4:
        cu_layers = [
            [0, "F.Cu", Sym("signal")],
            [4, "In1.Cu", Sym("power")],
            [6, "In2.Cu", Sym("power")],
            [2, "B.Cu", Sym("signal")],
        ]
    elif copper_layers == 6:
        cu_layers = [
            [0, "F.Cu", Sym("signal")],
            [4, "In1.Cu", Sym("power")],
            [6, "In2.Cu", Sym("signal")],
            [8, "In3.Cu", Sym("signal")],
            [10, "In4.Cu", Sym("power")],
            [2, "B.Cu", Sym("signal")],
        ]
    elif copper_layers == 8:
        cu_layers = [
            [0, "F.Cu", Sym("signal")],
            [4, "In1.Cu", Sym("power")],
            [6, "In2.Cu", Sym("signal")],
            [8, "In3.Cu", Sym("power")],
            [10, "In4.Cu", Sym("power")],
            [12, "In5.Cu", Sym("signal")],
            [14, "In6.Cu", Sym("power")],
            [2, "B.Cu", Sym("signal")],
        ]
    else:
        raise ValueError(f"Unsupported copper_layers={copper_layers}; use 2, 4, 6, or 8")

    tech_layers = [
        [9, "F.Adhes", Sym("user"), "F.Adhesive"],
        [11, "B.Adhes", Sym("user"), "B.Adhesive"],
        [13, "F.Paste", Sym("user")],
        [15, "B.Paste", Sym("user")],
        [5, "F.SilkS", Sym("user"), "F.Silkscreen"],
        [7, "B.SilkS", Sym("user"), "B.Silkscreen"],
        [1, "F.Mask", Sym("user")],
        [3, "B.Mask", Sym("user")],
        [17, "Dwgs.User", Sym("user"), "User.Drawings"],
        [19, "Cmts.User", Sym("user"), "User.Comments"],
        [21, "Eco1.User", Sym("user"), "User.Eco1"],
        [23, "Eco2.User", Sym("user"), "User.Eco2"],
        [25, "Edge.Cuts", Sym("user")],
        [27, "Margin", Sym("user")],
        [31, "F.CrtYd", Sym("user"), "F.Courtyard"],
        [29, "B.CrtYd", Sym("user"), "B.Courtyard"],
        [35, "F.Fab", Sym("user")],
        [33, "B.Fab", Sym("user")],
    ]
    return [
        Sym("kicad_pcb"),
        [Sym("version"), PCB_VERSION],
        [Sym("generator"), "neutron"],
        [Sym("generator_version"), "10.0"],
        [Sym("general"), [Sym("thickness"), thickness], [Sym("legacy_teardrops"), Sym("no")]],
        [Sym("paper"), "A4"],
        [Sym("layers"), *cu_layers, *tech_layers],
        [
            Sym("setup"),
            [Sym("pad_to_mask_clearance"), 0],
            [Sym("allow_soldermask_bridges_in_footprints"), Sym("no")],
            [Sym("tenting"), [Sym("front"), Sym("yes")], [Sym("back"), Sym("yes")]],
            [
                Sym("pcbplotparams"),
                [Sym("layerselection"), Sym("0x00000000_00000000_55555555_5755f5ff")],
                [Sym("plot_on_all_layers_selection"), Sym("0x00000000_00000000_00000000_00000000")],
                [Sym("disableapertmacros"), Sym("no")],
                [Sym("usegerberextensions"), Sym("yes")],
                [Sym("usegerberattributes"), Sym("yes")],
                [Sym("usegerberadvancedattributes"), Sym("yes")],
                [Sym("creategerberjobfile"), Sym("yes")],
                [Sym("svgprecision"), 4],
                [Sym("plotframeref"), Sym("no")],
                [Sym("mode"), 1],
                [Sym("useauxorigin"), Sym("no")],
                [Sym("hpglpennumber"), 1],
                [Sym("hpglpenspeed"), 20],
                [Sym("hpglpendiameter"), 15.0],
                [Sym("pdf_front_fp_property_popups"), Sym("yes")],
                [Sym("pdf_back_fp_property_popups"), Sym("yes")],
                [Sym("dxfpolygonmode"), Sym("yes")],
                [Sym("dxfimperialunits"), Sym("yes")],
                [Sym("dxfusepcbnewfont"), Sym("yes")],
                [Sym("psnegative"), Sym("no")],
                [Sym("psa4output"), Sym("no")],
                [Sym("plot_black_and_white"), Sym("yes")],
                [Sym("sketchpadsonfab"), Sym("no")],
                [Sym("plotpadnumbers"), Sym("no")],
                [Sym("hidednponfab"), Sym("no")],
                [Sym("sketchdnponfab"), Sym("yes")],
                [Sym("crossoutdnponfab"), Sym("yes")],
                [Sym("subtractmaskfromsilk"), Sym("no")],
                [Sym("outputformat"), 1],
                [Sym("mirror"), Sym("no")],
                [Sym("drillshape"), 1],
                [Sym("scaleselection"), 1],
                [Sym("outputdirectory"), "fab/"],
            ],
        ],
        [Sym("embedded_fonts"), Sym("no")],
    ]


def create_project(
    cache: safety.ProjectCache,
    directory: str,
    name: str,
    title: str = "",
    rev: str = "A",
    paper: str = "A3",
    copper_layers: int = 4,
    overwrite: bool = False,
    kicad_version: int = 10,
) -> dict[str, Any]:
    if kicad_version not in (9, 10):
        raise ValueError("kicad_version must be 9 or 10")
    pdir = cache.path(directory)
    safety.safe_name(name, "project name")
    pdir.mkdir(parents=True, exist_ok=True)
    pro_path = pdir / f"{name}.kicad_pro"
    sch_path = pdir / f"{name}.kicad_sch"
    pcb_path = pdir / f"{name}.kicad_pcb"
    if not overwrite and (pro_path.exists() or sch_path.exists() or pcb_path.exists()):
        raise NeutronError(f"{name} already exists in {pdir.name}/. Pass overwrite=True to replace it.")

    pro_data = default_project_json(name)
    root_uid = sexpr.new_uuid(f"{name}:root")
    pro_data["sheets"] = [[root_uid, "Root"]]
    safety.atomic_write_text(pro_path, json.dumps(pro_data, indent=2) + "\n")

    sch_ast = blank_schematic_ast(title=title or name, rev=rev, paper=paper, sheet_uuid=root_uid)
    pcb_ast = blank_pcb_ast(copper_layers=copper_layers)
    if kicad_version == 9:
        sexpr.first(pcb_ast, "version")[1] = 20241229
        sexpr.first(sch_ast, "version")[1] = 20250114
        for document in (pcb_ast, sch_ast):
            sexpr.first(document, "generator_version")[1] = "9.0"
        setup = sexpr.first(pcb_ast, "setup")
        sexpr.first(setup, "tenting")[1:] = [Sym("front"), Sym("back")]
        pcb_ast.append([Sym("net"), 0, ""])
    cache.save(sch_path, sch_ast)
    cache.save(pcb_path, pcb_ast)
    libraries.write_lib_tables(pdir, kicad_version)
    cache.set_project(pro_path)
    return {
        "ok": True,
        "project": str(pro_path),
        "schematic": str(sch_path),
        "pcb": str(pcb_path),
        "copper_layers": copper_layers,
    }


def _custom_rules_text(existing, rules):
    """Replace only the generated section, preserving unrelated user rules."""
    begin, end = "# BEGIN Neutron rules", "# END Neutron rules"
    if begin in existing:
        before, rest = existing.split(begin, 1)
        if end not in rest:
            raise ValueError("Unterminated Neutron rule block")
        existing = before + rest.split(end, 1)[1]
    lines = [existing.rstrip() or "(version 1)", begin]
    for rule in rules:
        name = rule["netclass"]
        if not re.fullmatch(r"[A-Za-z0-9_.+ /-]+", name):
            raise ValueError("Unsupported netclass name in custom rule")
        for key, constraint in (("clearance", "clearance"), ("hv_isolation", "clearance"),
                                ("diff_pair_width", "track_width"), ("diff_pair_gap", "diff_pair_gap")):
            if key not in rule:
                continue
            mm = float(rule[key])
            if not math.isfinite(mm) or mm <= 0:
                raise ValueError("Rule values must be positive mm")
            condition = f"A.NetClass == '{name}'"
            if key == "hv_isolation":
                condition = f"({condition}) != (B.NetClass == '{name}')"
            bounds = f"(min {mm}mm)"
            if key.startswith("diff_pair"):
                bounds += f" (opt {mm}mm) (max {mm}mm)"
            lines.extend([f'(rule "{name} {key}"', f'  (condition "{condition}")',
                          f'  (constraint {constraint} {bounds}))'])
    return "\n".join([*lines, end, ""])


def update_project_netclasses(
    cache: safety.ProjectCache,
    netclasses: list[dict[str, Any]] | None = None,
    patterns: list[dict[str, str]] | None = None,
    rules: dict[str, Any] | None = None,
    project: str | None = None,
    custom_rules: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Update netclasses, netclass regex patterns, and board DRC rules in `.kicad_pro`."""
    pro_path = cache.resolve_file(".kicad_pro", project=project)
    data = json.loads(pro_path.read_text(encoding="utf-8"))
    dru = pro_path.with_suffix(".kicad_dru")
    if custom_rules is not None:
        text = _custom_rules_text(dru.read_text() if dru.exists() else "", custom_rules)
    ns = data.setdefault("net_settings", {})
    classes = ns.setdefault("classes", [])
    by_name = {c["name"]: c for c in classes if isinstance(c, dict) and "name" in c}
    base = dict(by_name.get("Default") or default_project_json(pro_path.stem)["net_settings"]["classes"][0])

    updated_nc = []
    for nc in netclasses or []:
        cname = nc["name"]
        cur = dict(by_name.get(cname, base))
        cur.update(nc)
        if cname not in by_name:
            cur["priority"] = nc.get("priority", len(classes))
            classes.append(cur)
            by_name[cname] = cur
        else:
            for i, c in enumerate(classes):
                if c.get("name") == cname:
                    classes[i] = cur
                    break
        updated_nc.append(cname)

    if patterns is not None:
        existing = ns.get("netclass_patterns") or []
        by_pat = {(p.get("pattern"), p.get("netclass")): p for p in existing if isinstance(p, dict)}
        for p in patterns:
            by_pat[(p["pattern"], p["netclass"])] = {"pattern": p["pattern"], "netclass": p["netclass"]}
        ns["netclass_patterns"] = list(by_pat.values())

    if rules:
        board_rules = data.setdefault("board", {}).setdefault("design_settings", {}).setdefault("rules", {})
        board_rules.update(rules)

    with cache.transaction("project_netclasses") as txn:
        if custom_rules is not None:
            safety.atomic_write_text(dru, text)
        safety.atomic_write_text(pro_path, json.dumps(data, indent=2) + "\n")
        cp_id = txn.checkpoint_id()
    return strip_empty({
        "ok": True,
        "checkpoint": cp_id,
        "updated_netclasses": updated_nc,
        "custom_rules_file": str(dru) if custom_rules is not None else None,
        "pattern_count": len(ns.get("netclass_patterns") or []),
        "rules_updated": sorted(rules.keys()) if rules else None,
    })


# ------------------------------------------------------------------ Schematic AST helpers

def _ensure_lib_symbol(ast: list[Any], lib_id: str, project_dir: Path) -> list[Any]:
    """Ensure `(lib_symbols ...)` contains `lib_id` and return its AST."""
    lib_syms = sexpr.first(ast, "lib_symbols")
    if lib_syms is None:
        lib_syms = [Sym("lib_symbols")]
        ast.insert(6, lib_syms)
    for s in sexpr.find(lib_syms, "symbol"):
        if len(s) > 1 and str(s[1]) == lib_id:
            return s
    loaded = libraries.load_symbol_ast(lib_id, project_dir)
    lib_syms.append(loaded)
    return loaded


def _turn(sx: float, sy: float, srot: float, mirror: str | None, px: float, py: float) -> tuple[float, float]:
    """A point of a library symbol (+Y up) where the placed symbol has it (+Y down). Mirrored first, then turned."""
    if mirror == "x":
        py = -py
    elif mirror == "y":
        px = -px
    a = math.radians(srot)
    c, s = round(math.cos(a), 10), round(math.sin(a), 10)
    return round(sx + px * c - py * s, 4), round(sy - px * s - py * c, 4)


def _pose(sym: list[Any]) -> tuple[float, float, float, str | None]:
    at = sexpr.first(sym, "at")
    return sexpr.as_float(at[1]), sexpr.as_float(at[2]), sexpr.as_float(at[3]) if len(at) > 3 else 0.0, str(sexpr.scalar(sym, "mirror", "")) or None


def _pin_world(pin: dict[str, Any], pose: tuple[float, float, float, str | None]) -> tuple[float, float, float]:
    """World `(x, y, outward angle)` of a pin. 0 = right, 90 = down, 180 = left, 270 = up, away from the body."""
    px, py, pang = pin["at"]
    x, y = _turn(*pose, px, py)
    a = math.radians(pang)
    bx, by = _turn(*pose, px - math.cos(a), py - math.sin(a))  # a pin points into its symbol
    return x, y, round(math.degrees(math.atan2(by - y, bx - x)) % 360.0, 1) % 360.0


def _unit_parts(sym_def: list[Any], unit: int) -> list[list[Any]]:
    """The library symbol's nodes that one placed unit shows: common ones and its own, in the normal body style."""
    parts = [sym_def]
    for sub in sexpr.find(sym_def, "symbol"):
        m = re.search(r"_(\d+)_(\d+)$", str(sub[1]))
        if not m or (int(m[1]) in (0, unit) and int(m[2]) in (0, 1)):
            parts.append(sub)
    return parts


def _unit_pins(sym_def: list[Any], unit: int) -> list[dict[str, Any]]:
    return [p for part in _unit_parts(sym_def, unit) for p in libraries.extract_symbol_pins([c for c in part if not (isinstance(c, list) and c and c[0] == "symbol")])]


def _unit_of(sym: list[Any]) -> int:
    return int(sexpr.scalar(sym, "unit", 1) or 1)


def _pins_named(ast: list[Any], ref: str, wanted: str, sym_defs: Any) -> list[tuple[list[Any], dict[str, Any]]]:
    """The placed pins a number or a name means. A name that several pins share means all of them."""
    placed = [s for s in sexpr.find(ast, "symbol") if sexpr.get_property(s, "Reference") == ref]
    if not placed:
        raise KeyError(f"Symbol {ref!r} not found")
    rows = [(s, p) for s in placed for p in _unit_pins(sym_defs(s), _unit_of(s))]
    hits = [r for r in rows if r[1]["num"] == wanted] or [r for r in rows if r[1]["name"] == wanted]
    if hits:
        return list({(p["num"], *_pin_world(p, _pose(s))[:2]): (s, p) for s, p in hits}.values())
    every = libraries.extract_symbol_pins(sym_defs(placed[0]))
    if any(wanted in (p["num"], p["name"]) for p in every):
        unit = next(u for u in range(1, 100) if any(wanted in (p["num"], p["name"]) for p in _unit_pins(sym_defs(placed[0]), u)))
        raise KeyError(f"Pin {wanted!r} of {ref} is on unit {unit}, which is not on this sheet. Add it with add_symbol({ref!r}, ..., unit={unit})")
    sample = ", ".join(p["num"] + ":" + p["name"] for p in every[:20])
    raise KeyError(f"Pin {wanted!r} not found on {ref} (have {len(every)} pins, sample: {sample})")


def _find_placed_symbol(ast: list[Any], ref: str, unit: int | None = None) -> list[Any] | None:
    for s in sexpr.find(ast, "symbol"):
        if sexpr.get_property(s, "Reference") == ref and unit in (None, _unit_of(s)):
            return s
    return None


def _field_places(sym_def: list[Any], unit: int, pose: tuple[float, float, float, str | None], power: bool) -> list[tuple[float, float, float, str | None]]:
    """Where Reference and Value go: `(x, y, angle, justify)` each, on a side of the body without pins, so never over its
    pins, their wires or each other."""
    pts: list[tuple[float, float]] = []
    for part in _unit_parts(sym_def, unit):
        for g in part:
            if isinstance(g, list) and g and g[0] in ("rectangle", "polyline", "arc", "circle", "bezier"):
                if g[0] == "circle":
                    c, rad = sexpr.first(g, "center"), float(sexpr.scalar(g, "radius", 0))
                    pts += [(float(c[1]) + dx, float(c[2]) + dy) for dx in (-rad, rad) for dy in (-rad, rad)]
                else:
                    pts += [(float(q[1]), float(q[2])) for q in [sexpr.first(g, k) for k in ("start", "mid", "end")] + sexpr.find(sexpr.first(g, "pts") or [], "xy") if q]
    pins = _unit_pins(sym_def, unit)
    # Without a drawn body, the room the pin names take.
    world = [_turn(*pose, *q) for q in pts or [(p["at"][0] + d, p["at"][1] + e) for p in pins or [{"at": (0.0, 0.0)}] for d in (-1.27, 1.27) for e in (-1.27, 1.27)]]
    x0, x1 = min(x for x, _ in world), max(x for x, _ in world)
    y0, y1 = min(y for _, y in world), max(y for _, y in world)
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    used = {int(round(_pin_world(p, pose)[2] / 90.0)) % 4 for p in pins}  # 0 right, 1 down, 2 left, 3 up
    if power:
        away = (min(used, default=1) + 2) % 4
        one = [(x1 + 0.762, cy, "left"), (cx, y1 + 1.524, None), (x0 - 0.762, cy, "right"), (cx, y0 - 1.524, None)][away]
        spots = [one, one]
    elif 0 not in used:
        spots = [(x1 + 0.762, cy - 1.27, "left"), (x1 + 0.762, cy + 1.27, "left")]
    elif 3 not in used and 1 not in used:
        spots = [(cx, y0 - 1.524, None), (cx, y1 + 1.524, None)]
    elif 3 not in used:
        spots = [(cx, y0 - 4.064, None), (cx, y0 - 1.524, None)]
    elif 1 not in used:
        spots = [(cx, y1 + 1.524, None), (cx, y1 + 4.064, None)]
    elif 2 not in used:
        spots = [(x0 - 0.762, cy - 1.27, "right"), (x0 - 0.762, cy + 1.27, "right")]
    else:  # pins all round: over the corner
        spots = [(x1 + 0.762, y0 - 4.064, "left"), (x1 + 0.762, y0 - 1.524, "left")]
    # KiCad turns and flips a field with its symbol: undo that, so that it reads from left to right and grows outwards.
    rot = int(round(pose[2] / 90.0)) % 4
    flipped = (rot in (1, 2)) != (pose[3] == "y")
    swap = {"left": "right", "right": "left", None: None}
    return [(round(x, 4), round(y, 4), 90 if rot % 2 else 0, swap[j] if flipped else j) for x, y, j in spots]


def _put_field(prop: list[Any], place: tuple[float, float, float, str | None]) -> None:
    x, y, angle, just = place
    sexpr.first(prop, "at")[1:] = [x, y, angle]
    eff = sexpr.first(prop, "effects")
    eff[:] = [c for c in eff if not (isinstance(c, list) and c and c[0] == "justify")]
    if just:
        eff.insert(2, [Sym("justify"), Sym(just)])


def _get_embedded_lib_symbol(ast: list[Any], lib_id: str) -> list[Any] | None:
    lib_syms = sexpr.first(ast, "lib_symbols")
    if lib_syms is None:
        return None
    for s in sexpr.find(lib_syms, "symbol"):
        if len(s) > 1 and str(s[1]) == lib_id:
            return s
    return None


def _add_symbol_op(ast: list[Any], op: dict[str, Any], project_dir: Path, sheet_path: str) -> str:
    """Place a symbol. One that is on the sheet already (same reference and unit) is moved and changed: 'updated'."""
    ref, unit = str(op["ref"]), int(op.get("unit", 1))
    old = None if op.get("allow_duplicate") else _find_placed_symbol(ast, ref, unit)
    lib_id = str(op["lib_id"])
    lib_sym = _ensure_lib_symbol(ast, lib_id, project_dir)
    x, y = float(op["x"]), float(op["y"])
    rot = float(op.get("rot", 0))
    val = str(op.get("value") or lib_id.split(":", 1)[-1])
    fp = str(op.get("footprint", ""))
    dnp = bool(op.get("dnp", False))
    taken = {str(sexpr.scalar(c, "uuid", "")) for c in sexpr.find(ast, "symbol")}
    seeds = (f"{sheet_path}:{ref}" + (f":{n}" if n > 1 else "") for n in range(unit, unit + 10000))
    uid = str(op.get("uuid") or (sexpr.scalar(old, "uuid") if old else None) or next(u for u in map(sexpr.new_uuid, seeds) if u not in taken))

    is_power = ref.startswith("#PWR") or ref.startswith("#FLG") or lib_id.startswith("power:")
    node: list[Any] = [
        Sym("symbol"),
        [Sym("lib_id"), lib_id],
        [Sym("at"), round(x, 4), round(y, 4), rot],
        [Sym("unit"), unit],
        [Sym("exclude_from_sim"), Sym("no")],
        # A net tie or a logo is not bought: the library says so.
        [Sym("in_bom"), Sym("no" if is_power or dnp or sexpr.scalar(lib_sym, "in_bom") == "no" else "yes")],
        [Sym("on_board"), Sym("no" if is_power or sexpr.scalar(lib_sym, "on_board") == "no" else "yes")],
        [Sym("dnp"), Sym("yes" if dnp else "no")],
        [Sym("uuid"), uid],
    ]
    if op.get("mirror") in ("x", "y"):
        node.insert(3, [Sym("mirror"), Sym(op["mirror"])])

    sym_def = _get_embedded_lib_symbol(ast, lib_id)
    ref_at, val_at = _field_places(sym_def, unit, (x, y, rot, op.get("mirror")), is_power)

    # Standard properties
    ref_hide = is_power
    node.append([
        Sym("property"), "Reference", ref,
        [Sym("at"), round(x, 4), round(y - 2.54, 4), 0],
        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], *([[Sym("hide"), Sym("yes")]] if ref_hide else [])],
    ])
    _put_field(node[-1], ref_at)
    node.append([
        Sym("property"), "Value", val,
        [Sym("at"), round(x, 4), round(y + 2.54, 4), 0],
        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]]],
    ])
    _put_field(node[-1], val_at)
    node.append([
        Sym("property"), "Footprint", fp,
        [Sym("at"), round(x, 4), round(y + 5.08, 4), 0],
        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("hide"), Sym("yes")]],
    ])
    node.append([
        Sym("property"), "Datasheet", str(op.get("datasheet", "")),
        [Sym("at"), round(x, 4), round(y, 4), 0],
        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("hide"), Sym("yes")]],
    ])
    for k, v in (op.get("fields") or {}).items():
        node.append([
            Sym("property"), str(k), str(v),
            [Sym("at"), round(x, 4), round(y, 4), 0],
            [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("hide"), Sym("yes")]],
        ])

    # Add pin UUID entries so KiCad 10 keeps stable pin IDs
    if sym_def:
        for p in libraries.extract_symbol_pins(sym_def):
            node.append([Sym("pin"), p["num"], [Sym("uuid"), sexpr.new_uuid(f"{uid}:pin:{p['num']}")]])

    # KiCad 10 instances block (needed for annotation/hierarchy!)
    proj_name = op.get("_project_name") or ""
    if proj_name:
        node.append([
            Sym("instances"),
            [
                Sym("project"),
                proj_name,
                [Sym("path"), sheet_path, [Sym("reference"), ref], [Sym("unit"), unit]],
            ],
        ])

    if old is None:
        _insert_sch_item(ast, node)
        return "added"
    before, was = sorted(sexpr.dump(c) for c in old[1:]), _pose(old)
    given = {"Value": "value", "Footprint": "footprint", "Datasheet": "datasheet"}
    for prop in sexpr.find(old, "property"):  # what the call does not mention stays
        name = str(prop[1])
        mine = next((p for p in sexpr.find(node, "property") if str(p[1]) == name), None)
        if mine is None:
            node.insert(next(i for i, c in enumerate(node) if isinstance(c, list) and c[0] == "property") + len(sexpr.find(node, "property")), prop)
        elif name in given and not op.get(given[name]):
            mine[2] = prop[2]
    now = _pose(node)
    if str(sexpr.scalar(old, "lib_id")) == lib_id and was[2:] == now[2:]:  # only moved: fields keep their place at the part
        for mine in sexpr.find(node, "property"):
            prop = next((p for p in sexpr.find(old, "property") if p[1] == mine[1]), None)
            if prop is not None and prop is not mine:
                mine[3:] = prop[3:]
            at = sexpr.first(mine, "at")
            if prop is not None and at:
                at[1], at[2] = round(float(at[1]) + now[0] - was[0], 4), round(float(at[2]) + now[1] - was[1], 4)
    if "dnp" not in op:
        for key in ("dnp", "in_bom", "on_board", "exclude_from_sim"):
            if sexpr.first(old, key) and sexpr.first(node, key):
                sexpr.first(node, key)[1] = sexpr.first(old, key)[1]
    for key in ("instances",):
        if sexpr.first(old, key):
            node[:] = [c for c in node if not (isinstance(c, list) and c and c[0] == key)] + [sexpr.first(old, key)]
    if sexpr.first(old, "fields_autoplaced"):
        node.insert(next(i for i, c in enumerate(node) if isinstance(c, list) and c[0] == "uuid"), sexpr.first(old, "fields_autoplaced"))
    if sorted(sexpr.dump(c) for c in node[1:]) == before:
        return "same"
    ast[next(i for i, c in enumerate(ast) if c is old)] = node
    return "updated"


def _insert_sch_item(ast: list[Any], node: list[Any]) -> None:
    idx = next((i for i, c in enumerate(ast) if isinstance(c, list) and c and c[0] == "sheet_instances"), len(ast))
    ast.insert(idx, node)


def _wire_node(x1: float, y1: float, x2: float, y2: float) -> list[Any]:
    return [
        Sym("wire"),
        [Sym("pts"), [Sym("xy"), round(x1, 4), round(y1, 4)], [Sym("xy"), round(x2, 4), round(y2, 4)]],
        [Sym("stroke"), [Sym("width"), 0], [Sym("type"), Sym("default")]],
        [Sym("uuid"), sexpr.new_uuid()],
    ]


def _label_node(kind: str, text: str, x: float, y: float, angle: float = 0, shape: str = "bidirectional") -> list[Any]:
    tag = {"local": "label", "global": "global_label", "hier": "hierarchical_label"}.get(kind, "label")
    node: list[Any] = [Sym(tag), text]
    if tag in ("global_label", "hierarchical_label"):
        node.append([Sym("shape"), Sym(shape)])
    node.extend([
        [Sym("at"), round(x, 4), round(y, 4), angle],
        # The text runs away from the point it labels, whichever way it is turned.
        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]],
         [Sym("justify"), Sym("right" if round(angle) % 360 in (180, 270) else "left"), *([Sym("bottom")] if tag == "label" else [])]],
        [Sym("uuid"), sexpr.new_uuid()],
    ])
    return node


LABELS = ("label", "global_label", "hierarchical_label")


def _xy(node: list[Any], tag: str = "at") -> tuple[float, float]:
    n = sexpr.first(node, tag)
    return round(float(n[1]), 2), round(float(n[2]), 2)


def _ends(wire: list[Any]) -> tuple[tuple[float, float], tuple[float, float]]:
    a, b = sexpr.find(sexpr.first(wire, "pts") or [], "xy")[:2]
    return (round(float(a[1]), 2), round(float(a[2]), 2)), (round(float(b[1]), 2), round(float(b[2]), 2))


def _on_wire(p: tuple[float, float], a: tuple[float, float], b: tuple[float, float]) -> bool:
    """Strictly between the ends."""
    dx, dy, lx, ly = b[0] - a[0], b[1] - a[1], p[0] - a[0], p[1] - a[1]
    n2 = dx * dx + dy * dy
    return n2 > 0 and p not in (a, b) and abs(dx * ly - dy * lx) <= 0.006 * math.sqrt(n2) and 0 < dx * lx + dy * ly < n2


class _Sheet:
    """What one batch adds to a sheet, so that running it again changes things instead of repeating them.

    An item that is already there is left alone. An item with a `tag`, and the stub, label or mark `connect_pin` made for a pin,
    is found again by its uuid and replaced.
    """

    KINDS = ("wire", "bus", *LABELS, "no_connect", "rectangle", "text", "netclass_flag", "junction")

    def __init__(self, ast: list[Any], sheet_path: str) -> None:
        self.ast, self.path = ast, sheet_path
        self.at: dict[Any, list[Any]] = {}
        self.ids: dict[str, list[Any]] = {}
        self.new_wires: list[list[Any]] = []
        self.moved: list[list[Any]] = []  # symbols placed or moved
        self.gone = False
        for c in ast[1:]:
            if isinstance(c, list) and c and c[0] in self.KINDS:
                self._index(c)

    @staticmethod
    def _key(n: list[Any]) -> Any:
        kind = str(n[0])
        if kind in ("wire", "bus"):
            return kind, tuple(sorted(_ends(n)))
        if kind == "rectangle":
            return kind, _xy(n, "start"), _xy(n, "end")
        return kind, str(n[1]) if isinstance(n[1], str) else "", _xy(n)

    def _index(self, n: list[Any]) -> None:
        self.at.setdefault(self._key(n), n)
        self.ids[str(sexpr.scalar(n, "uuid", ""))] = n

    def _parts(self, wire: list[Any]) -> list[list[Any]]:
        """The rest of a wire that `join` cut in pieces."""
        uid, out, n = str(sexpr.scalar(wire, "uuid", "")), [], 1
        while (part := self.ids.get(sexpr.new_uuid(f"{uid}:part:{n}"))) is not None:
            out += [part, *self._parts(part)]
            n += 1
        return out

    def _covered(self, a: tuple[float, float], b: tuple[float, float]) -> bool:
        """Is there wire all the way from a to b?"""
        def along(q: tuple[float, float]) -> float | None:
            t = ((q[0] - a[0]) * (b[0] - a[0]) + (q[1] - a[1]) * (b[1] - a[1])) / n2
            return t if math.dist(q, (a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]))) < 0.006 else None
        n2, at = math.dist(a, b) ** 2, 0.0
        spans = [(min(t), max(t)) for w in sexpr.find(self.ast, "wire") if None not in (t := [along(q) for q in _ends(w)])] if n2 else []
        for lo, hi in sorted(spans):
            if lo > at + 1e-6:
                return False
            at = max(at, hi)
            if at >= 1 - 1e-6:
                return True
        return False

    def drop(self, n: list[Any]) -> None:
        for part in self._parts(n) if n[0] == "wire" else ():
            self.drop(part)
        self.ast[:] = [c for c in self.ast if c is not n]
        self.ids.pop(str(sexpr.scalar(n, "uuid", "")), None)
        key = self._key(n)
        if self.at.get(key) is n:
            del self.at[key]
            twin = next((c for c in sexpr.find(self.ast, str(n[0])) if self._key(c) == key), None)
            if twin is not None:
                self.at[key] = twin
        self.gone = True

    def put(self, node: list[Any], seed: str | None = None) -> str:
        """added, updated or same. With a seed the item is the one this seed made before."""
        uid = sexpr.first(node, "uuid")
        have = self.at.get(self._key(node))
        old = None
        if seed:
            uid[1] = sexpr.new_uuid(f"{self.path}:{seed}")
            old = self.ids.get(uid[1])
        old = old if old is not None else have
        if node[0] == "wire":
            if old is not None:
                a, stops = _ends(old)[0], [q for w in (old, *self._parts(old)) for q in _ends(w)]
                if tuple(sorted((a, max(stops, key=lambda q: math.dist(a, q))))) == self._key(node)[1]:
                    return "same"
            if old is None and self._covered(*_ends(node)):
                return "same"
            for part in self._parts(old) if old is not None else ():
                self.drop(part)
        if old is None:
            _insert_sch_item(self.ast, node)
            self._index(node)
            if node[0] == "wire":
                self.new_wires.append(node)
            return "added"
        uid[1] = sexpr.scalar(old, "uuid")
        if sexpr.dump(old) == sexpr.dump(node):
            return "same"
        if have is not None and have is not old:
            self.drop(have)  # something else already is where this one goes
        self.at = {k: v for k, v in self.at.items() if v is not old}
        self.gone = self.gone or node[0] == "wire"
        old[:] = node
        self._index(old)
        if old[0] == "wire":
            self.new_wires.append(old)
        return "updated"

    def trim(self, seed: str, start: int) -> int:
        """Remove the items a tag made before beyond the `start` it makes now."""
        n = 0
        while (old := self.ids.get(sexpr.new_uuid(f"{self.path}:{seed}:{start + n}"))) is not None:
            self.drop(old)
            n += 1
        return n

    # -- pins

    def owned(self, ref: str, pin: str) -> dict[str, list[Any]]:
        got = {k: self.ids.get(sexpr.new_uuid(f"{self.path}:pin:{ref}.{pin}:{k}")) for k in ("wire", "label", "nc")}
        return {k: v for k, v in got.items() if v is not None}

    def _owner(self, node: list[Any]) -> str | None:
        """The pin whose label this is."""
        uid = str(sexpr.scalar(node, "uuid", ""))
        for s in sexpr.find(self.ast, "symbol"):
            ref = sexpr.get_property(s, "Reference")
            for p in sexpr.find(s, "pin"):
                if uid == sexpr.new_uuid(f"{self.path}:pin:{ref}.{p[1]}:label"):
                    return f"{ref}.{p[1]}"
        return None

    def attach(self, ref: str, pin: dict[str, Any], pose: tuple[float, float, float, str | None], net: str | None, stub: float, kind: str, shape: str = "bidirectional") -> dict[str, str]:
        """A pin's stub and label, or its no-connect mark (net None), in place of what was there."""
        px, py, out = _pin_world(pin, pose)
        rad = math.radians(out)
        ex, ey = round(px + stub * math.cos(rad), 4), round(py + stub * math.sin(rad), 4)
        have, seed, done = self.owned(ref, pin["num"]), f"pin:{ref}.{pin['num']}", {}
        here, there = (round(px, 2), round(py, 2)), (round(ex, 2), round(ey, 2))
        # Labels and marks somebody else put on this pin: one pin has one net.
        spots = {("no_connect", "", here)} | {("wire", tuple(sorted((here, there))))}
        loose = [n for k, n in list(self.at.items()) if (k in spots or (k[0] in LABELS and k[2] in (here, there))) and all(n is not v for v in have.values())]
        if net is None:
            for n in [*have.values(), *loose]:
                if n[0] != "no_connect":
                    self.drop(n)
            done["no_connects"] = self.put([Sym("no_connect"), [Sym("at"), px, py], [Sym("uuid"), sexpr.new_uuid()]], f"{seed}:nc")
            return done
        for n in loose:
            if n[0] in LABELS and str(n[1]) != net and (owner := self._owner(n)):
                raise ValueError(f"{ref}.{pin['num']} ({net}) would end on the label {n[1]!r} of {owner} at {list(there)} and join the two nets. Use another stub length or move a part")
        for n in [*have.values(), *loose]:
            if n[0] == "no_connect" or (n[0] == "wire" and stub <= 0) or (n[0] in LABELS and n is not have.get("label")):
                same = n[0] in LABELS and str(n[1]) == net and _xy(n) == there
                if not same:
                    self.drop(n)
        if stub > 0:
            done["wires"] = self.put(_wire_node(px, py, ex, ey), f"{seed}:wire")
        lang = (360 - round(out)) % 360  # a label turns the other way round than the sheet's y axis
        done["labels"] = self.put(_label_node(kind, net, ex, ey, lang, shape), f"{seed}:label")
        return done

    def follow(self, sym: list[Any], before: dict[str, tuple[float, float, float]], pins: list[dict[str, Any]]) -> None:
        """Take the stubs and labels of a symbol along when it moves."""
        ref, pose = sexpr.get_property(sym, "Reference"), _pose(sym)
        for pin in pins:
            have, was = self.owned(ref, pin["num"]), before.get(pin["num"])
            if not have or was is None or _pin_world(pin, pose) == was:
                continue
            if "nc" in have:
                self.attach(ref, pin, pose, None, 0, "local")
            elif "label" in have:
                lab = have["label"]
                kind = {"label": "local", "global_label": "global", "hierarchical_label": "hier"}[str(lab[0])]
                self.attach(ref, pin, pose, str(lab[1]), math.dist(_xy(lab), was[:2]) if "wire" in have else 0.0, kind, str(sexpr.scalar(lab, "shape", "bidirectional")))

    # -- junctions

    def join(self, sym_defs: Any) -> int:
        """Where a wire or pin of this batch meets the middle of a wire, cut that wire and put a dot, as KiCad's editor
        does: it only connects ends. Also a dot where three ends meet."""
        wires = [(w, *_ends(w)) for w in sexpr.find(self.ast, "wire")]
        fresh = {id(w) for w in self.new_wires}
        ends: dict[tuple[float, float], int] = {}
        for _, a, b in wires:
            for q in (a, b):
                ends[q] = ends.get(q, 0) + 1
        moved = {id(m) for m in self.moved}
        pins: dict[tuple[float, float], bool] = {}
        for s in sexpr.find(self.ast, "symbol"):
            pose = _pose(s)
            for p in _unit_pins(sym_defs(s), _unit_of(s)):
                q = _pin_world(p, pose)[:2]
                q = (round(q[0], 2), round(q[1], 2))
                pins[q] = pins.get(q, False) or id(s) in moved
        need = set()
        for w, a, b in wires:
            new = id(w) in fresh
            x0, x1, y0, y1 = min(a[0], b[0]) - 0.01, max(a[0], b[0]) + 0.01, min(a[1], b[1]) - 0.01, max(a[1], b[1]) + 0.01
            for q in (*ends, *pins):
                if x0 <= q[0] <= x1 and y0 <= q[1] <= y1 and _on_wire(q, a, b):
                    if new or pins.get(q) or any(id(o) in fresh and q in (c, d) for o, c, d in wires):
                        need.add(q)
            for q in (a, b):
                if new and ends[q] + (q in pins) >= 3:
                    need.add(q)
        added = 0
        for w, a, b in wires:
            cuts = sorted((q for q in need if _on_wire(q, a, b)), key=lambda q: math.dist(a, q))
            if not cuts:
                continue
            uid, n, stops = str(sexpr.scalar(w, "uuid", "")), 0, [*cuts, b]
            while sexpr.new_uuid(f"{uid}:part:{n + 1}") in self.ids:
                n += 1
            exact = {q: next((e for e in sexpr.find(sexpr.first(w, "pts") or [], "xy") if (round(float(e[1]), 2), round(float(e[2]), 2)) == q), None) for q in (a, b)}
            here = [exact[q][1:] if q in exact and exact[q] else [*q] for q in (a, *stops)]
            self.at.pop(self._key(w), None)
            sexpr.first(w, "pts")[1:] = [[Sym("xy"), *here[0]], [Sym("xy"), *here[1]]]
            self._index(w)
            for i in range(1, len(stops)):
                part = _wire_node(*(float(v) for v in (*here[i], *here[i + 1])))
                sexpr.first(part, "uuid")[1] = sexpr.new_uuid(f"{uid}:part:{n + i}")
                _insert_sch_item(self.ast, part)
                self._index(part)
        for q in sorted(need):
            if self.at.get(("junction", "", q)) is None:
                self.put([Sym("junction"), [Sym("at"), *q], [Sym("diameter"), 0], [Sym("color"), 0, 0, 0, 0], [Sym("uuid"), sexpr.new_uuid()]], f"junction:{q[0]}:{q[1]}")
                added += 1
        if self.gone:  # dots of ours that a moved or removed wire left behind
            for j in sexpr.find(self.ast, "junction"):
                q = _xy(j)
                if str(sexpr.scalar(j, "uuid")) == sexpr.new_uuid(f"{self.path}:junction:{q[0]}:{q[1]}") and ends.get(q, 0) + (q in pins) < 3 and not any(_on_wire(q, a, b) for _, a, b in wires):
                    self.drop(j)
        return added


def edit_schematic_batch(
    cache: safety.ProjectCache,
    ops: list[dict[str, Any]],
    sheet: str | None = None,
    project: str | None = None,
    dry_run: bool = False,
) -> dict[str, Any]:
    """Transactional batch schematic editor. Validates ALL ops on a cloned AST before touching disk."""
    sch_path = cache.resolve_file(".kicad_sch", explicit_path=sheet, project=project)
    pdir = sch_path.parent
    pro_files = sorted(pdir.glob("*.kicad_pro"))
    proj_name = pro_files[0].stem if pro_files else sch_path.stem

    ast = cache.clone_ast(sch_path)
    this_uid = str(sexpr.scalar(ast, "uuid", ""))
    root_sch = pdir / f"{proj_name}.kicad_sch"
    if root_sch.is_file() and root_sch.resolve() != sch_path.resolve():
        root_ast = cache.load(root_sch).ast
        parent_uid = str(sexpr.scalar(root_ast, "uuid", ""))
        # Match sheet instance UUID in parent root schematic
        sub_inst_uid = this_uid
        for sh in sexpr.find(root_ast, "sheet"):
            if sexpr.get_property(sh, "Sheetfile") == sch_path.name:
                sub_inst_uid = str(sexpr.scalar(sh, "uuid", this_uid))
                break
        sheet_path = f"/{parent_uid}/{sub_inst_uid}" if parent_uid else f"/{sub_inst_uid}"
    else:
        sheet_path = f"/{this_uid}" if this_uid else "/"
    root_uid = this_uid

    errors: list[dict[str, Any]] = []
    counts = {
        "symbols_added": 0,
        "symbols_updated": 0,
        "symbols_removed": 0,
        "wires_added": 0,
        "labels_added": 0,
        "no_connects_added": 0,
        "sheets_added": 0,
        "pins_connected": 0,
        "blocks_added": 0,
    }
    warnings: list[str] = []
    pwr_counter = sum(1 for s in sexpr.find(ast, "symbol") if sexpr.get_property(s, "Reference").startswith("#PWR"))
    sheet_items = _Sheet(ast, sheet_path)
    placed: set[tuple[str, int]] = set()

    def sym_defs(sym: list[Any]) -> list[Any]:
        name = str(sexpr.scalar(sym, "lib_name", "") or sexpr.scalar(sym, "lib_id", ""))
        return _get_embedded_lib_symbol(ast, name) or _ensure_lib_symbol(ast, name, pdir)

    def count(what: str, how: str) -> None:
        key = "already_there" if how == "same" else f"{what}_{how}"
        counts[key] = counts.get(key, 0) + 1

    def place(op2: dict[str, Any]) -> None:
        ref, unit = str(op2["ref"]), int(op2.get("unit") or 1)
        if (ref, unit) in placed and not op2.get("allow_duplicate"):
            raise ValueError(f"{ref} is added twice in this batch")
        old = None if op2.get("allow_duplicate") else _find_placed_symbol(ast, ref, unit)
        was = {p["num"]: _pin_world(p, _pose(old)) for p in _unit_pins(sym_defs(old), unit)} if old else {}
        how = _add_symbol_op(ast, op2, pdir, sheet_path)
        placed.add((ref, unit))
        count("symbols", how)
        sym = _find_placed_symbol(ast, ref, unit)
        assert sym is not None
        if how != "same":
            pins = _unit_pins(sym_defs(sym), unit)
            sheet_items.moved.append(sym)
            sheet_items.follow(sym, was, pins)
            if how == "updated" and old is not None and not ref.startswith("#"):
                a, b = _pose(old), _pose(sym)
                warnings.append(f"{ref} was on this sheet already: " + (f"moved from {[a[0], a[1]]}" if a != b else "changed"))
            if any(abs(v / 1.27 - round(v / 1.27)) > 1e-3 for p in pins[:1] for v in _pin_world(p, _pose(sym))[:2]):
                near = [round(round(float(op2[k]) / 1.27) * 1.27, 2) for k in ("x", "y")]
                warnings.append(f"{ref} is off the 1.27 mm grid (ERC warns about that). On it: {near}")

    def tagged(tag: Any, what: str, nodes: list[list[Any]]) -> None:
        for n, node in enumerate(nodes):
            count(what, sheet_items.put(node, f"tag:{what}:{tag}:{n}" if tag else None))
        if tag:
            counts["items_removed"] = counts.get("items_removed", 0) + sheet_items.trim(f"tag:{what}:{tag}", len(nodes))

    for idx, op in enumerate(ops):
        try:
            kind = str(op.get("op") or "").strip().lower()
            if kind == "add_symbol":
                place(dict(op, _project_name=proj_name))
            elif kind == "update_symbol":
                ref = str(op["ref"])
                syms = [s for s in sexpr.find(ast, "symbol") if sexpr.get_property(s, "Reference") == ref]
                if not syms:
                    raise KeyError(f"Symbol {ref!r} not found")
                for sym in syms:  # every unit of the part
                    if "value" in op:
                        sexpr.set_property(sym, "Value", str(op["value"]), hide=False)
                    if "footprint" in op:
                        sexpr.set_property(sym, "Footprint", str(op["footprint"]), hide=True)
                    if "datasheet" in op:
                        sexpr.set_property(sym, "Datasheet", str(op["datasheet"]), hide=True)
                    if "dnp" in op:
                        d = sexpr.first(sym, "dnp")
                        if d:
                            d[1] = Sym("yes" if op["dnp"] else "no")
                        else:
                            sym.append([Sym("dnp"), Sym("yes" if op["dnp"] else "no")])
                    for fk, fv in (op.get("fields") or {}).items():
                        sexpr.set_property(sym, str(fk), str(fv), hide=True)
                counts["symbols_updated"] += 1
            elif kind == "remove_symbol":
                ref = str(op["ref"])
                gone = [c for c in sexpr.find(ast, "symbol") if sexpr.get_property(c, "Reference") == ref]
                if not gone:
                    raise KeyError(f"Symbol {ref!r} not found")
                for num in {p["num"] for c in gone for p in libraries.extract_symbol_pins(sym_defs(c))}:
                    for node in sheet_items.owned(ref, num).values():  # the stubs connect_pin drew for it
                        sheet_items.drop(node)
                ast[:] = [c for c in ast if not any(c is g for g in gone)]
                counts["symbols_removed"] += 1
            elif kind == "add_wire":
                pts = op.get("pts") or [[op["x1"], op["y1"]], [op["x2"], op["y2"]]]
                tagged(op.get("tag"), "wires", [_wire_node(float(a[0]), float(a[1]), float(b[0]), float(b[1])) for a, b in zip(pts, pts[1:]) if list(a) != list(b)])
            elif kind in ("add_label", "add_global_label", "add_hier_label"):
                lkind = {"add_label": "local", "add_global_label": "global", "add_hier_label": "hier"}[kind]
                tagged(op.get("tag"), "labels", [_label_node(lkind, str(op["name"]), float(op["x"]), float(op["y"]), float(op.get("angle", 0)), str(op.get("shape", "bidirectional")))])
            elif kind == "add_no_connect":
                count("no_connects", sheet_items.put([Sym("no_connect"), [Sym("at"), round(float(op["x"]), 4), round(float(op["y"]), 4)], [Sym("uuid"), sexpr.new_uuid()]]))
            elif kind in ("add_block", "add_functional_block"):
                x, y = float(op["x"]), float(op["y"])
                w, h = float(op["width"]), float(op["height"])
                if min(w, h) <= 0:
                    raise ValueError("Block dimensions must be positive")
                tagged(op.get("tag"), "blocks", [[Sym("rectangle"), [Sym("start"), x, y], [Sym("end"), x+w, y+h],
                    [Sym("stroke"), [Sym("width"), 0.254], [Sym("type"), Sym("default")]],
                    [Sym("fill"), [Sym("type"), Sym("none")]], [Sym("uuid"), sexpr.new_uuid()]],
                    [Sym("text"), str(op["title"]), [Sym("at"), x+2.54, y+2.54, 0],
                    [Sym("effects"), [Sym("font"), [Sym("size"), 1.524, 1.524], [Sym("bold"), Sym("yes")]],
                     [Sym("justify"), Sym("left"), Sym("top")]], [Sym("uuid"), sexpr.new_uuid()]]])
            elif kind == "add_power":
                net = str(op["net"])
                lib_id = str(op.get("lib_id") or f"power:{net}")
                x, y = round(float(op["x"]), 4), round(float(op["y"]), 4)
                there = next((s for s in sexpr.find(ast, "symbol") if str(sexpr.scalar(s, "lib_id")) == lib_id and sexpr.get_property(s, "Value") == net and _pose(s)[:2] == (x, y)), None)
                while _find_placed_symbol(ast, f"#PWR{pwr_counter + 1:04d}"):
                    pwr_counter += 1
                ref = str(op.get("ref") or (sexpr.get_property(there, "Reference") if there else f"#PWR{pwr_counter + 1:04d}"))
                placed.discard((ref, 1))
                place({"ref": ref, "lib_id": lib_id, "x": x, "y": y, "rot": op.get("rot", 0), "value": net, "_project_name": proj_name})
            elif kind == "connect_pin":
                # The exact pin position, a stub outwards and a label on it, or a no-connect mark.
                ref = str(op["ref"])
                pins = op.get("pins")
                if not isinstance(pins, dict):
                    many = [op["pin"]] if op.get("pin") is not None else [] if pins is None else [pins] if isinstance(pins, (str, int)) else list(pins)
                    if not many:
                        raise ValueError("connect_pin needs pins={'1': 'GND', '2': None} or pin='1', net='GND'")
                    if "net" not in op:
                        raise ValueError(f"connect_pin needs a net for pin {many[0]}. net=None or 'NC' marks it as not connected")
                    pins = {n: op["net"] for n in many}
                for num, net in pins.items():
                    for sym, pin in _pins_named(ast, ref, str(num), sym_defs):
                        idle = net is None or str(net).strip().upper() in ("NC", "")
                        for what, how in sheet_items.attach(ref, pin, _pose(sym), None if idle else str(net), float(op.get("stub", 2.54)), str(op.get("label_kind", "local"))).items():
                            count(what, how)
                        counts["pins_connected"] += 1
            elif kind == "rewire_pin":
                # Another net for a pin that has a label, at the pin or at the end of its stub.
                ref = str(op["ref"])
                pins = op.get("pins") or ({str(op["pin"]): op.get("net")} if "pin" in op else {})
                stub = float(op.get("stub", 2.54))
                for num, net in pins.items():
                    for sym, pin in _pins_named(ast, ref, str(num), sym_defs):
                        px, py, out_deg = _pin_world(pin, _pose(sym))
                        rad = math.radians(out_deg)
                        spots = [(round(px + stub * math.cos(rad), 2), round(py + stub * math.sin(rad), 2)), (round(px, 2), round(py, 2))]
                        targets = next((t for q in spots if (t := [n for k in LABELS for n in sexpr.find(ast, k) if _xy(n) == q])), None)
                        if not targets:
                            raise KeyError(f"No existing net label found for {ref}.{num} at {spots[0]} or {spots[1]}")
                        if net is None or str(net).strip().upper() in ("NC", ""):
                            sheet_items.attach(ref, pin, _pose(sym), None, stub, "local")
                        else:
                            for ln in targets:
                                ln[1] = str(net)
                        counts["pins_connected"] += 1
            elif kind == "add_sheet":
                sname = str(op["name"])
                sfile = str(op["file"])
                x, y = float(op["x"]), float(op["y"])
                w, h = float(op.get("w", 25.4)), float(op.get("h", 20.32))
                old_sheet = next((c for c in sexpr.find(ast, "sheet") if sexpr.get_property(c, "Sheetname") == sname), None)
                suid = sexpr.new_uuid(f"sheet:{sfile}")
                if any(str(sexpr.scalar(c, "uuid")) == suid for c in sexpr.find(ast, "sheet")):  # a second instance of this file
                    suid = sexpr.new_uuid(f"sheet:{sname}:{sfile}")
                suid = str(op.get("uuid") or (sexpr.scalar(old_sheet, "uuid") if old_sheet else suid))
                snode: list[Any] = [
                    Sym("sheet"),
                    [Sym("at"), x, y],
                    [Sym("size"), w, h],
                    [Sym("exclude_from_sim"), Sym("no")],
                    [Sym("in_bom"), Sym("yes")],
                    [Sym("on_board"), Sym("yes")],
                    [Sym("dnp"), Sym("no")],
                    [Sym("stroke"), [Sym("width"), 0.1524], [Sym("type"), Sym("solid")]],
                    [Sym("fill"), [Sym("color"), 0, 0, 0, 0.0]],
                    [Sym("uuid"), suid],
                    [
                        Sym("property"), "Sheetname", sname,
                        [Sym("at"), x, round(y - 0.7112, 4), 0],
                        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("justify"), Sym("left"), Sym("bottom")]],
                    ],
                    [
                        Sym("property"), "Sheetfile", sfile,
                        [Sym("at"), x, round(y + h + 0.5846, 4), 0],
                        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]], [Sym("justify"), Sym("left"), Sym("top")]],
                    ],
                ]
                for pidx, sp in enumerate(op.get("pins") or []):
                    pname = str(sp["name"])
                    pshape = str(sp.get("shape", "bidirectional"))
                    side = str(sp.get("side", "L")).upper()
                    px = x if side == "L" else (x + w)
                    py = round(y + 2.54 * (pidx + 1), 4)
                    pang = 180 if side == "L" else 0
                    snode.append([
                        Sym("pin"), pname, Sym(pshape),
                        [Sym("at"), px, py, pang],
                        [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]]],
                        [Sym("uuid"), sexpr.new_uuid(f"{suid}:pin:{pname}")],
                    ])
                if old_sheet is None:
                    _insert_sch_item(ast, snode)
                    counts["sheets_added"] += 1
                else:
                    if op.get("pins") is None:
                        dx, dy = x - float(sexpr.first(old_sheet, "at")[1]), y - float(sexpr.first(old_sheet, "at")[2])
                        for sp in sexpr.find(old_sheet, "pin"):
                            at = sexpr.first(sp, "at")
                            at[1], at[2] = round(float(at[1]) + dx, 4), round(float(at[2]) + dy, 4)
                            snode.append(sp)
                    snode += [c for c in sexpr.find(old_sheet, "instances")]
                    count("sheets", "same" if sorted(sexpr.dump(c) for c in old_sheet[1:]) == sorted(sexpr.dump(c) for c in snode[1:]) else "updated")
                    old_sheet[:] = snode
                # Create subsheet file if missing
                sub_path = cache.path(sfile, pdir)
                if sub_path.suffix != ".kicad_sch":
                    raise NeutronError(f"A sheet's file must end in .kicad_sch, got {sfile!r}")
                if not sub_path.is_file() and not dry_run:
                    sub_ast = blank_schematic_ast(title=sname, paper=str(op.get("paper", "A3")), sheet_uuid=suid, page=str(op.get("page", "2")))
                    sexpr.first(sub_ast, "version")[1] = sexpr.scalar(ast, "version")
                    cache.save(sub_path, sub_ast)
            elif kind == "add_netclass_directive":
                # KiCad 10 rule_area / netclass_flag
                nc = str(op["netclass"])
                x, y = float(op["x"]), float(op["y"])
                count("labels", sheet_items.put([
                    Sym("netclass_flag"), "",
                    [Sym("length"), 2.54],
                    [Sym("shape"), Sym("round")],
                    [Sym("at"), x, y, 0],
                    [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]]],
                    [Sym("uuid"), sexpr.new_uuid()],
                    [Sym("property"), "Netclass", nc, [Sym("at"), x, y, 0], [Sym("effects"), [Sym("font"), [Sym("size"), 1.27, 1.27]]]],
                ]))
            else:
                raise ValueError(f"Unknown schematic op: {kind!r}")
        except Exception as exc:
            errors.append({"index": idx, "op": op.get("op"), "error": str(exc.args[0]) if isinstance(exc, KeyError) and exc.args else str(exc)})

    if errors:
        return {"ok": False, "applied": False, "errors": errors, "total_ops": len(ops)}

    if sheet_items.new_wires or sheet_items.moved or sheet_items.gone:
        counts["junctions_added"] = sheet_items.join(sym_defs)

    if dry_run:
        return strip_empty({"ok": True, "dry_run": True, "applied": False, "delta": {k: v for k, v in counts.items() if v}, "warnings": warnings})

    _, cp_id = cache.save(sch_path, ast, checkpoint_label=f"sch_edit ({len(ops)} ops)", project_dir=pdir)
    return strip_empty({
        "ok": True,
        "applied": True,
        "file": sch_path.name,
        "checkpoint": cp_id,
        "delta": {k: v for k, v in counts.items() if v},
        "warnings": warnings,
    })


def _collect_sheet_files(cache: safety.ProjectCache, root_sch: Path, seen: set[Path] | None = None) -> list[Path]:
    """Recursively collect root schematic and all referenced hierarchical subsheet `.kicad_sch` files."""
    if seen is None:
        seen = set()
    rp = root_sch.resolve()
    if rp in seen or not rp.is_file():
        return []
    seen.add(rp)
    out = [rp]
    ast = cache.load(rp).ast
    for sh in sexpr.find(ast, "sheet"):
        sfile = sexpr.get_property(sh, "Sheetfile")
        if sfile:
            try:
                child = cache.path(sfile, rp.parent)
            except NeutronError:
                continue  # a sheet kept outside the project is not read
            out.extend(_collect_sheet_files(cache, child, seen))
    return out


def list_schematic_symbols(
    cache: safety.ProjectCache,
    sheet: str | None = None,
    project: str | None = None,
    filter_str: str | None = None,
    offset: int = 0,
    limit: int = 50,
    include_power: bool = False,
    recursive: bool = True,
) -> dict[str, Any]:
    sch_path = cache.resolve_file(".kicad_sch", explicit_path=sheet, project=project)
    files = _collect_sheet_files(cache, sch_path) if recursive else [sch_path]
    rows = []
    for fpath in files:
        ast = cache.load(fpath).ast
        for s in sexpr.find(ast, "symbol"):
            ref = sexpr.get_property(s, "Reference")
            if not include_power and ref.startswith("#"):
                continue
            at = sexpr.first(s, "at")
            rows.append(strip_empty({
                "ref": ref,
                "sheet": fpath.name if len(files) > 1 else None,
                "value": sexpr.get_property(s, "Value"),
                "lib_id": str(sexpr.scalar(s, "lib_id", "")),
                "footprint": sexpr.get_property(s, "Footprint"),
                "mpn": sexpr.get_property(s, "MPN"),
                "lcsc": sexpr.get_property(s, "LCSC"),
                "dnp": str(sexpr.scalar(s, "dnp", "no")) == "yes",
                "at": [round(sexpr.as_float(at[1]), 2), round(sexpr.as_float(at[2]), 2)] if at else None,
            }))
    rows.sort(key=lambda r: r.get("ref", ""))
    return paginate(rows, offset=offset, limit=limit, filter_str=filter_str)


def export_netlist_data(sch_path: Path) -> dict[str, Any]:
    """Use kicad-cli to extract authoritative netlist (parts + nets + pin connections) from a schematic."""
    with tempfile.TemporaryDirectory() as tmp:
        tmp_net = Path(tmp) / "audit.net"
        proc = run_cli(["sch", "export", "netlist", "--format", "kicadsexpr", "-o", str(tmp_net), str(sch_path)], timeout=60)
        if proc.returncode != 0:
            raise NeutronError(f"kicad-cli netlist export failed: {(proc.stderr or proc.stdout).strip()}")
        ast = sexpr.parse(tmp_net.read_text(encoding="utf-8"))

    parts: dict[str, dict[str, Any]] = {}
    comps_node = sexpr.first(ast, "components")
    if comps_node:
        for c in sexpr.find(comps_node, "comp"):
            ref = str(sexpr.scalar(c, "ref", ""))
            if not ref:
                continue
            props: dict[str, str] = {}
            is_dnp = False
            for p in sexpr.find(c, "property"):
                pname = sexpr.scalar(p, "name", "")
                if pname:
                    pval = sexpr.scalar(p, "value", "")
                    props[str(pname)] = str(pval) if pval is not None else ""
                    if str(pname) == "dnp":
                        is_dnp = True
                elif len(p) >= 3 and isinstance(p[1], str):
                    props[str(p[1])] = str(p[2])
            if not is_dnp:
                is_dnp = "dnp" in [str(x[0]) for x in c[1:] if isinstance(x, list) and x]
            sp = sexpr.first(c, "sheetpath")
            sp_ts = str(sexpr.scalar(sp, "tstamps", "")) if sp else ""
            ts = str(sexpr.scalar(c, "tstamps", ""))
            kiid_path = (sp_ts.rstrip("/") + "/" + ts.lstrip("/")) if (sp_ts and ts) else (f"/{ts}" if ts else "")
            parts[ref] = strip_empty({
                "ref": ref,
                "value": str(sexpr.scalar(c, "value", "")),
                "footprint": str(sexpr.scalar(c, "footprint", "")),
                "datasheet": str(sexpr.scalar(c, "datasheet", "")),
                "mpn": props.get("MPN", ""),
                "lcsc": props.get("LCSC", ""),
                "sourcing": props.get("Sourcing", ""),
                "kiid_path": kiid_path,
                "dnp": is_dnp,
                "pins": {},
            })

    nets: dict[str, list[str]] = {}
    nets_node = sexpr.first(ast, "nets")
    if nets_node:
        for n in sexpr.find(nets_node, "net"):
            nname = str(sexpr.scalar(n, "name", ""))
            nodes = []
            for nd in sexpr.find(n, "node"):
                r = str(sexpr.scalar(nd, "ref", ""))
                p = str(sexpr.scalar(nd, "pin", ""))
                if r and p:
                    nodes.append(f"{r}.{p}")
                    if r in parts:
                        parts[r].setdefault("pins", {})[p] = nname
            if nname:
                nets[nname] = sorted(nodes)

    return {"parts": parts, "nets": nets}


def sync_schematic_to_pcb(
    cache: safety.ProjectCache,
    project: str | None = None,
    sheet: str | None = None,
    pcb: str | None = None,
    remove_extra: bool = False,
    dry_run: bool = False,
    add_missing: bool = True,
    only: set[str] | None = None,
) -> dict[str, Any]:
    """Push schematic parts, values, part numbers and pad nets into `.kicad_pcb`. Placement and routing stay."""
    sch_path = cache.resolve_file(".kicad_sch", explicit_path=sheet, project=project)
    pcb_path = cache.resolve_file(".kicad_pcb", explicit_path=pcb, project=project)
    pdir = sch_path.parent
    netdata = export_netlist_data(sch_path)
    parts = {r: p for r, p in netdata["parts"].items() if only is None or r in only}

    pcb_ast = cache.clone_ast(pcb_path)
    existing: dict[str, list[Any]] = {}
    for fp in sexpr.find(pcb_ast, "footprint"):
        ref = sexpr.get_property(fp, "Reference")
        if ref:
            existing[ref] = fp

    added: list[str] = []
    updated: list[str] = []
    removed: list[str] = []
    skipped: list[str] = []
    missing_fp: list[dict[str, str]] = []

    def _fields(fp: list[Any], p: dict[str, Any]) -> int:
        """Copy the filled-in part-number fields, hidden when new. Returns how many differed."""
        n = 0
        for key in ("Datasheet", "MPN", "LCSC", "Sourcing"):
            want = p.get(key.lower(), "")
            if want and sexpr.get_property(fp, key) != want:
                if any(q[1] == key for q in sexpr.find(fp, "property")):
                    sexpr.set_property(fp, key, want)
                else:
                    fp.append(board.hidden_property(key, want, f"{p['ref']}:{key}"))
                n += 1
        return n

    from . import pcb as pcb_mod
    # Auto-staging grid for newly added footprints
    stage_idx = 0
    for ref, p in sorted(parts.items()):
        fp_id = p.get("footprint", "")
        if ref not in existing and not add_missing:
            skipped.append(ref)
            continue
        if not fp_id and ref not in existing:
            missing_fp.append({"ref": ref, "error": "no footprint assigned in schematic"})
            continue
        if ref in existing:
            fp_node = existing[ref]
            fields = _fields(fp_node, p)
            if sexpr.get_property(fp_node, "Value") != p.get("value", ""):
                sexpr.set_property(fp_node, "Value", p.get("value", ""), hide=False)
                fields += 1
            # Update pad nets
            pin_map = p.get("pins") or {}
            changed_pads = 0
            for pad in sexpr.find(fp_node, "pad"):
                pnum = str(pad[1]) if len(pad) > 1 else ""
                desired = pin_map.get(pnum, "")
                net_node = sexpr.first(pad, "net")
                cur = str(net_node[1]) if net_node and len(net_node) > 1 else ""
                if desired != cur:
                    if desired:
                        if net_node:
                            net_node[1] = desired
                        else:
                            pad.append([Sym("net"), desired])
                    else:
                        if net_node:
                            pad.remove(net_node)
                    changed_pads += 1
            if changed_pads or fields:
                updated.append(ref)
        else:
            try:
                fp_ast = libraries.load_footprint_ast(fp_id, pdir)
            except Exception as exc:
                missing_fp.append({"ref": ref, "footprint": fp_id, "error": str(exc)})
                continue
            fp_ast[1] = fp_id
            # Strip library-only header tags (version, generator, generator_version)
            fp_ast[:] = [fp_ast[0], fp_ast[1]] + [
                c for c in fp_ast[2:]
                if not (isinstance(c, list) and c and c[0] in ("version", "generator", "generator_version"))
            ]
            # Regenerate all nested pad/graphic UUIDs from the library template so instances never alias
            sexpr.refresh_uuids(fp_ast, force=True)
            gx = 20.0 + (stage_idx % 12) * 10.0
            gy = 20.0 + (stage_idx // 12) * 10.0
            stage_idx += 1
            fp_ast.insert(2, [Sym("uuid"), sexpr.new_uuid(f"fp:{ref}")])
            pcb_mod._set_fp_pose(fp_ast, gx, gy)
            if p.get("kiid_path"):
                fp_ast.append([Sym("path"), p["kiid_path"]])
            sexpr.set_property(fp_ast, "Reference", ref, hide=False)
            sexpr.set_property(fp_ast, "Value", p.get("value", ""), hide=False)
            _fields(fp_ast, p)
            if p.get("dnp"):
                attr = sexpr.first(fp_ast, "attr")
                if attr is None:
                    fp_ast.append([Sym("attr"), Sym("smd"), Sym("dnp")])
                elif Sym("dnp") not in attr:
                    attr.append(Sym("dnp"))
            pin_map = p.get("pins") or {}
            for pad in sexpr.find(fp_ast, "pad"):
                pnum = str(pad[1]) if len(pad) > 1 else ""
                desired = pin_map.get(pnum, "")
                if desired:
                    net_node = sexpr.first(pad, "net")
                    if net_node:
                        net_node[1] = desired
                    else:
                        pad.append([Sym("net"), desired])
            pcb_ast.append(fp_ast)
            added.append(ref)

    if remove_extra:
        extra_refs = [r for r in existing if r not in parts]
        if extra_refs:
            extra_set = set(extra_refs)
            pcb_ast[:] = [
                c for c in pcb_ast
                if not (isinstance(c, list) and c and c[0] == "footprint" and sexpr.get_property(c, "Reference") in extra_set)
            ]
            removed = sorted(extra_refs)

    # Deduplicate any pre-existing duplicate UUIDs across footprints/pads/graphics on the board
    seen_uuids: set[str] = set()
    deduped_uuids = sexpr.refresh_uuids(pcb_ast, seen=seen_uuids, force=False)

    if missing_fp:
        return {"ok": False, "applied": False, "missing_footprints": missing_fp}
    if dry_run:
        return strip_empty({
            "ok": True,
            "dry_run": True,
            "added": added,
            "updated": updated,
            "removed": removed,
            "not_on_board": skipped,
            "deduped_uuids": deduped_uuids,
        })

    _, cp_id = cache.save(pcb_path, pcb_ast, checkpoint_label="sch_sync_to_pcb", project_dir=pdir)
    return strip_empty({
        "ok": True,
        "applied": True,
        "checkpoint": cp_id,
        "added_count": len(added),
        "updated_count": len(updated),
        "removed_count": len(removed),
        "not_on_board": skipped,
        "deduped_uuids": deduped_uuids,
        "total_parts": len(parts),
        "total_nets": len(netdata["nets"]),
    })


def label_kind(ast: list[Any], net: str) -> str:
    """The kind of label that joins a net as this sheet already draws it. New nets get a local one."""
    name = net.lstrip("/")
    for kind, tag in (("global", "global_label"), ("hier", "hierarchical_label"), ("local", "label")):
        if any(str(n[1]) == name for n in sexpr.find(ast, tag)):
            return kind
    powered = any(str(sexpr.scalar(s, "lib_id", "")).startswith("power:") and sexpr.get_property(s, "Value") == name for s in sexpr.find(ast, "symbol"))
    return "global" if powered else "local"


def free_spot(ast: list[Any], w: float = 33.02, h: float = 12.7) -> tuple[float, float]:
    """The middle of an empty place on the sheet, on the grid."""
    points = [_xy(n) for n in ast[1:] if isinstance(n, list) and n and n[0] in ("symbol", *LABELS, "text", "junction", "no_connect") and sexpr.first(n, "at")]
    points += [q for w_ in sexpr.find(ast, "wire") for q in _ends(w_)]
    areas = [(*_xy(s), _xy(s)[0] + float(sexpr.first(s, "size")[1]), _xy(s)[1] + float(sexpr.first(s, "size")[2])) for s in sexpr.find(ast, "sheet")]
    areas += [(*_xy(g, "start"), *_xy(g, "end")) for g in sexpr.find(ast, "rectangle")]
    for s in sexpr.find(ast, "symbol"):  # the room a part takes, not only its middle
        sym = _get_embedded_lib_symbol(ast, str(sexpr.scalar(s, "lib_name", "") or sexpr.scalar(s, "lib_id", "")))
        points += [_pin_world(p, _pose(s))[:2] for p in _unit_pins(sym, _unit_of(s))] if sym else []
    size = {"A4": (297, 210), "A3": (420, 297), "A2": (594, 420), "A1": (841, 594), "A0": (1189, 841)}.get(str(sexpr.scalar(ast, "paper", "A4")), (297, 210))
    for row in range(int((size[1] - 60) // 6.35)):
        for col in range(int((size[0] - 60) // 6.35)):
            x, y = 38.1 + col * 6.35, 31.75 + row * 6.35
            box = (x - w / 2, y - h / 2, x + w / 2, y + h / 2)
            if not any(box[0] < px < box[2] and box[1] < py < box[3] for px, py in points) and not any(a[0] < box[2] and a[2] > box[0] and a[1] < box[3] and a[3] > box[1] for a in areas):
                return round(x, 2), round(y, 2)
    raise NeutronError("The sheet is full. Give sch_at=[x, y], or sheet= another sheet")
