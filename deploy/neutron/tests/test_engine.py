"""The engine on small designs made to break it: net numbering, clearances, planes, timing, routing, recipes."""
import json
import math
from pathlib import Path

import pytest
from conftest import RECT, at, design, needs_cli, needs_compiler, needs_libs, pad, read, track, zone

from neutron import NeutronError, board, cli_tools, kicli, libraries, pcb, rf, router, safety, schematic, sexpr as sx, signoff


@pytest.mark.parametrize("version", [20241229, 20260206])
def test_net_boundary(tmp_path, version):
    """KiCad 9 numbers its nets, KiCad 10 names them. Neither shows above the file."""
    old = version < 20250000
    ref = "7" if old else '"/VIN"'
    text = '(net 0 "")(net 7 "/VIN")' if old else ""
    path = design(
        tmp_path,
        text + pad("J1", '7 "/VIN"' if old else ref, 1, 1) + track(ref, 1, 1, 4, 5) + zone(ref, "B.Cu", RECT),
        version,
    )
    nt = at(path)
    assert nt.pads("J1")["J1"]["pads"][0]["net"] == "/VIN"
    drop = nt.dc_drop("VIN", 1)
    assert drop["drop_mv"] > 0 and drop["pours_not_counted"] == 1
    nt.pcb_edit([dict(op="add_via", net="VIN", x=1, y=1), dict(op="route_track", net="NEW", pts=[[5, 5], [7, 5]])])
    ast = read(path)
    via = sx.scalar(sx.first(ast, "via"), "net")
    assert isinstance(via, sx.Sym) == old
    assert via == ("7" if old else "/VIN")
    assert board.net_name(sx.find(ast, "segment")[-1], board.net_ids(ast)) == "NEW"
    nt.clear_routing("VIN")
    for call in (lambda: nt.dc_drop("VIN", 1), lambda: nt.length_match(["VIN"]), lambda: nt.net_stats("NOPE")):
        with pytest.raises(NeutronError):
            call()
    assert not nt.si_audit(["VIN"])["ok"]
    assert not nt.rf_isolation(["VIN"], ["NEW"])["ok"]


def test_numeric_name_and_plane_stitching(tmp_path):
    ast = sx.parse(
        '(kicad_pcb (version 20241229)(net 1 "GND")(net 2 "1")'
        "(via (at 5 5)(net 1))(via (at 30 30)(net 1))"
        '(zone (net 1)(net_name "GND")(layers "F&B.Cu")'
        "(polygon (pts (xy 0 0)(xy 10 0)(xy 10 10)(xy 0 10)))))"
    )
    assert pcb._prune_dangling_vias(ast) == 1
    assert sx.first(sx.first(ast, "via"), "at")[1:] == ["5", "5"]
    assert board.net_name(sx.parse('(via (net "1"))'), board.net_ids(ast)) == "1"


@pytest.mark.parametrize("wildcard,inner", [("*.Cu", True), ("F&B.Cu", False)])
def test_spatial_layers(tmp_path, wildcard, inner):
    path = design(
        tmp_path,
        '(net 1 "CLK")'
        + pad("U1", 1, 4, 5, wildcard)
        + f'(zone (layers "{wildcard}") (keepout (tracks not_allowed))'
        "(polygon (pts (xy 7 4)(xy 8 4)(xy 8 6)(xy 7 6))))",
    )
    sp = pcb._SpatialIndex(sx.parse(Path(path).read_text()))
    for x in [4, 7.5]:
        for layer in ["F.Cu", "B.Cu", "In2.Cu"]:
            assert sp.is_seg_clear(x, 3, x, 7, 0.15, layer, "other") == (layer == "In2.Cu" and not inner)


def test_beautify_repairs_and_respects_fill(tmp_path):
    staircase = [(1, 1), (1.4, 1), (1.8, 1.4), (2.2, 1.4), (2.6, 1.8), (3, 1.8)]
    body = '(net 1 "A")(net 2 "B")(net 3 "C")'
    body += "".join(track(1, *a, *b) for a, b in zip(staircase, staircase[1:]))
    body += track(2, 0, 5, 5, 5) + track(2, 5, 5, 3, 7) + track(3, 1, 10, 6, 12)
    path = design(tmp_path, body)
    c = safety.ProjectCache()
    before = signoff.pcb_aesthetics_lint(c, pcb=path)
    assert [before[k] for k in ("non_45deg_segments", "sharp_bends_lt120deg", "stair_step_nets")] == [1, 1, 1]
    assert pcb.pcb_beautify_routing(c, pcb=path, prune_stubs=False)["ok"]
    assert signoff.pcb_aesthetics_lint(c, pcb=path)["aesthetic_score"] == 100
    ast = sx.parse('(kicad_pcb (net 1 "A")(net 2 "B")' + zone(1, "F.Cu", RECT) + track(2, 2, 1, 6, 4) + ")")
    assert not pcb._fix_non_45_segments(ast, pcb._SpatialIndex(ast))


def test_protected_classes_and_nets(tmp_path):
    names = [
        "HV_OUT",
        "BUS",
        "VBAT",
        "48V",
        "60V",
        "400V",
        "ISO_5V",
        "SW",
        "PHASE_A",
        "VDD",
        "GND",
        "USB_DP",
        "CLK",
        "TX_P",
        "TX_N",
        "SENSITIVE",
    ]
    path = Path(
        design(tmp_path, "".join(f'(net {i} "{n}")' + track(i, 1, i, 21, i) for i, n in enumerate(names, 1)))
    )
    path.with_suffix(".kicad_pro").write_text(
        json.dumps({"net_settings": {"netclass_patterns": [{"pattern": "SENS*", "netclass": "Quiet"}]}})
    )
    c = safety.ProjectCache()
    assert pcb._class_constraints(path, c.load(path).ast)[0] == {"SENSITIVE"}
    result = pcb.pcb_beautify_routing(c, pcb=str(path), prune_stubs=False)
    assert result["trunks_scrunched"] == 0


@needs_compiler
@pytest.mark.parametrize("angle,detour", [(0, False), (90, True)])
def test_bottom_router_and_oriented_pad(tmp_path, angle, detour):
    body = '(net 1 "A")(net 2 "B")(gr_rect (start 0 0)(end 20 20)(layer "Edge.Cuts"))'
    body += pad("J1", 1, 3, 9, "B.Cu") + pad("J2", 1, 17, 9, "B.Cu")
    body += pad("U1", 2, 10, 10, "B.Cu", "6 0.5", angle)
    body += pad("U2", 2, 13, 9, "F.Cu", "1 8")
    path = design(tmp_path, body)
    result = router.route_nets(
        safety.ProjectCache(),
        [dict(net="A", start=[3, 9], end=[17, 9])],
        grid_mm=0.2,
        pcb=path,
        layers=["F.Cu", "B.Cu"],
        via_penalty=100,
    )
    assert result["ok"]
    segments = sx.find(sx.parse(Path(path).read_text()), "segment")
    assert {sx.scalar(s, "layer") for s in segments} == {"B.Cu"}
    assert (len(segments) > 1) == detour


def test_field_solver():
    # Zero-thickness W/H=2, Er=4 reference microstrip and homogeneous stripline.
    assert pcb.calc_impedance("microstrip_se", 2, 1, 4, 0, mask_mm=0)["z0_ohm"] == pytest.approx(51, abs=0.7)
    strip = pcb.calc_impedance("stripline_se", 1, 1, 4, 0)
    assert strip["z0_ohm"] == pytest.approx(50, abs=1)
    assert pcb.calc_impedance("stripline_diff", 1, 1, 4, 0, 0.5)["zdiff_ohm"] < 2 * strip["z0_ohm"]
    for w, h, er, t, gap, low, high in [
        (0.16, 0.1, 4.05, 0.035, 0.24, 93, 94),
        (0.21, 0.18, 4.1, 0.07, 0.20, 93, 95),
    ]:
        masked = pcb.calc_impedance("microstrip_diff", w, h, er, t, gap)
        assert low < masked["zdiff_ohm"] < high
        assert (
            masked["zdiff_ohm"]
            < pcb.calc_impedance("microstrip_diff", w, h, er, t, gap, mask_mm=0)["zdiff_ohm"]
        )


def test_delay_paths_and_matching(tmp_path):
    text = '(net 1 "D_P")(net 2 "D_N")'
    for n, y in [(1, 1), (2, 5)]:
        text += pad(f"J{n}", n, 1, y) + pad(f"R{n}", n, 11, y, "In1.Cu" if n == 1 else "F.Cu")
    text += track(1, 1, 1, 7, 1) + track(1, 7, 1, 11, 1, "In1.Cu")
    text += '(via (at 7 1)(layers "F.Cu" "B.Cu")(net 1))' + track(1, 4, 1, 4, 3) + track(2, 1, 5, 11, 5)
    path = design(tmp_path, text)
    speeds = dict(v_outer=0.2, v_inner=0.16)
    result = pcb.pcb_net_stats(safety.ProjectCache(), ["D_P", "D_N"], pcb=path, **speeds)
    pos = next(r for r in result["items"] if r["net"] == "D_P")
    assert pos["length_mm"] == 10 and pos["total_track_mm"] == 12
    assert pos["via_z_mm"] == pytest.approx(1.6 / 3, abs=0.0001)
    assert pos["delay_ps"] == pytest.approx(6 / 0.2 + (4 + 1.6 / 3) / 0.16, abs=0.001)
    assert result["diffpair_skews"][0]["skew_ps"] > 8
    match = router.length_match_group(safety.ProjectCache(), ["D_P", "D_N"], pcb=path, max_skew_ps=0.05, **speeds)
    assert match["ok"] and match["applied"], match
    assert pcb.pcb_net_stats(safety.ProjectCache(), pcb=path, **speeds)["diffpair_skews"][0]["skew_ps"] < 0.05


def test_si_polygon_split_and_intervening_plane(tmp_path):
    body = '(net 1 "USB_DP")(net 2 "USB_DM")(net 3 "GND")(net 4 "SPA")(net 5 "GHA_DRV")'
    body += track(1, 1, 7, 9, 7) + track(2, 7, 8, 9, 8, "B.Cu")
    body += '(zone (name "triangle")(layers "*.Cu")(keepout (tracks not_allowed))'
    body += "(polygon (pts (xy 0 0)(xy 0 10)(xy 10 0))))"
    body += zone(3, "In1.Cu", [(0, 0), (4, 0), (4, 10), (0, 10)])
    body += track(4, 1, 5, 9, 5) + track(5, 3, 1, 3, 9, "In2.Cu") + track(5, 6, 1, 6, 9, "In2.Cu")
    path = design(tmp_path, body)
    result = at(path).si_audit(nets=["USB_DP", "USB_DM"])
    assert result["crossing_count"] == 1 and result["crossings"][0]["net"] == "USB_DP"
    assert result["split_pairs"] and result["plane_voids"][0]["net"] == "USB_DP"
    assert [hit["at"] for hit in at(path).si_audit()["sense_crossings"]] == [[6, 5]]


def test_power_audit(tmp_path):
    body = '(net 1 "+1V2")(net 2 "GHA_DRV")(net 3 "VBAT")(net 4 "GND")'
    body += zone(
        1,
        "In1.Cu",
        [(0, 0), (3, 0), (3, 1), (6, 1), (6, 0), (9, 0), (9, 3), (6, 3), (6, 1.2), (3, 1.2), (3, 3), (0, 3)],
    )
    body += zone(1, "In1.Cu", [(12, 0), (14, 0), (14, 2), (12, 2)])
    body += track(2, 0, 0, 28, 0) + pad("U1", 1, 0, 0)
    body += pad("C1", 1, 5, 0)[:-1] + '(pad "2" smd rect (at 1 0)(size 1 1)(layers "F.Cu")(net 4)))'
    body += pad("J1", 3, 12, 3) + pad("D1", 3, 24, 3, value="TVS") + pad("U2", 1, 12, 4)
    path = design(tmp_path, body)
    r = at(path).power_audit()
    assert r["plane_islands"][0]["fragments"] == 2
    assert r["narrow_necks"][0]["net"] == "+1V2"
    neck = r["narrow_necks"][0]
    assert neck["layer"] == "In1.Cu" and 3 < neck["x"] < 6 and 1 <= neck["y"] <= 1.2
    assert r["long_gate_runs"][0]["length_mm"] == 28
    assert r["decoupling"][0]["distance_mm"] == 5
    assert {i["kind"] for i in r["hv_issues"]} == {"clearance", "tvs_distance"}


def test_electrical_audit(tmp_path, monkeypatch):
    path = tmp_path / "design.kicad_sch"
    path.write_text("""(kicad_sch (lib_symbols (symbol "X:MCU" (symbol "MCU_1_1"
        (pin passive line (name "VDD")(number "1")))))
        (symbol (lib_id "X:MCU")(property "Reference" "U1")(property "MPN" "STM32")))""")
    parts = {
        "U1": {"pins": {"1": "+3V3", "2": "CAN_TX"}},
        "R1": {"pins": {"1": "+3V3", "2": "NRST"}},
        "R2": {"pins": {"1": "GND", "2": "NRST"}},
        "Y1": {"pins": {"1": "GND", "2": "PHY_XI"}},
    }
    monkeypatch.setattr(schematic, "export_netlist_data", lambda _: {"parts": parts})
    result = at(path).sch_lint()
    assert result["missing_mcu_crystal"] == ["U1"] and result["missing_lcsc"] == ["U1"]
    assert result["passive_power_pins"][0]["pin"] == "1"
    assert result["reset_dividers"] == [{"net": "NRST", "up": ["R1"], "down": ["R2"]}]
    for net in ["MDC", "MDIO", "ETH_MDC", "ETH_MDIO", "CAN_EN", "CAN_STB"]:
        parts["U1"]["pins"]["2"] = net
        assert not at(path).sch_lint()["missing_mcu_crystal"]
    for net in ["RMII_REF_CLK", "RGMII_TX_CTL", "MII_RXD0", "CAN1_TX", "FDCAN_RX"]:
        parts["U1"]["pins"]["2"] = net
        assert at(path).sch_lint()["missing_mcu_crystal"] == ["U1"]
    parts["U1"]["pins"]["3"] = "PHY_XI"
    assert not at(path).sch_lint()["missing_mcu_crystal"]


@pytest.mark.parametrize("version", [9, 10])
def test_rules_and_schematic_creation(tmp_path, version):
    nt = at(tmp_path)
    nt.create(".", "board", kicad_version=version)
    nt.create_symbol("Test", [dict(num="1", name="VIN"), dict(num="2", name="GND"), dict(num="3", name="VDD", type="power_out")], library="Local")
    lib = sx.parse((tmp_path / "Local.kicad_sym").read_text())
    assert {p["num"]: p["type"] for p in libraries.extract_symbol_pins(sx.first(lib, "symbol"))} == {
        "1": "power_in",
        "2": "power_in",
        "3": "power_out",
    }
    rule = dict(netclass="HV", clearance=0.5, hv_isolation=2, diff_pair_width=0.2, diff_pair_gap=0.25)
    for _ in range(2):
        nt.netclasses(
            netclasses=[dict(name="HV", clearance=0.5)],
            patterns=[dict(netclass="HV", pattern="HV*")],
            custom_rules=[rule],
        )
    dru = (tmp_path / "board.kicad_dru").read_text()
    assert dru.count("(version 1)") == 1 and dru.count("(rule ") == 4
    config = json.loads((tmp_path / "board.kicad_pro").read_text())
    assert config["net_settings"]["classes"][1]["priority"] < config["net_settings"]["classes"][0]["priority"]
    assert config["board"]["design_settings"]["rule_severities"]["lib_footprint_mismatch"] == "warning"
    nt.pcb_edit(
        [
            dict(op="set_outline", x0=0, y0=0, width=40, height=30),
            dict(
                op="route_bundle",
                layer="B.Cu",
                nets=list("ABCDEF"),
                stagger_vias=True,
                pts=[[6, 10], [30, 10]],
            ),
        ]
    )
    ast = sx.parse((tmp_path / "board.kicad_pcb").read_text())
    vias = [sx.first(v, "at")[1:] for v in sx.find(ast, "via")]
    assert len(vias) == 12 and len({x for x, y in vias if float(x) < 10}) > 1
    if version == 9 and kicli.cli_path():
        drc = cli_tools.run_drc(nt._cache)
        assert drc["ok"], drc
        assert drc["warnings"] > 0
        out = cli_tools.export_gerbers_and_drill(nt._cache, extra_layers=["F.Fab"])
        assert out["ok"] and any("Fab" in f for f in out["files"])
        out = cli_tools.export_gerbers_and_drill(nt._cache)
        assert out["ok"] and not any("Fab" in f for f in out["files"])
    if libraries.find_system_dirs()[0]:
        nt.sch_edit(
            [
                dict(op="add_block", title="Power", x=10, y=10, width=80, height=40),
                dict(op="add_power", net="GND", x=25.4, y=25.4),
            ],
        )
        ast = sx.parse((tmp_path / "board.kicad_sch").read_text())
        assert sx.first(ast, "rectangle") and sx.first(ast, "text")[1] == "Power"
        assert sx.scalar(sx.first(ast, "symbol"), "lib_id") == "power:GND"
        if version == 9 and kicli.cli_path():
            assert "errors" in cli_tools.run_erc(nt._cache)


def test_stagger_existing_connected_rows(tmp_path):
    body = ""
    for n in range(1, 7):
        body += f'(net {n} "S{n}")(via (at {n} 5)(size 0.4)(drill 0.2)(layers "F.Cu" "B.Cu")(net {n}))'
        body += track(n, n, 3, n, 5) + track(n, n, 5, n, 7, "B.Cu")
    path = design(tmp_path, body)
    assert at(path).check("layout")["tight_collinear_via_rows"]
    result = at(path).stagger_vias()
    assert result["vias_staggered"] == 3
    assert "tight_collinear_via_rows" not in at(path).check("layout")
    assert pcb._prune_dangling_vias(sx.parse(Path(path).read_text())) == 0


@needs_cli
def test_kicad_rule_enforcement_and_wildcard_zone(tmp_path):
    nt = at(tmp_path)
    nt.create(".", "demo", kicad_version=9)
    nt.netclasses(
        netclasses=[dict(name="HV", clearance=0.2)],
        patterns=[dict(netclass="HV", pattern="HV*")],
        custom_rules=[dict(netclass="HV", hv_isolation=2)],
    )
    nt.pcb_edit(
        [
            dict(op="set_outline", x0=0, y0=0, width=30, height=30),
            dict(op="add_keepout", layers=["*.Cu"], pts=[[20, 5], [23, 5], [23, 9], [20, 9]]),
            dict(op="route_track", net="HV1", pts=[[3, 5], [15, 5]]),
            dict(op="route_track", net="SIG", pts=[[3, 6], [15, 6]]),
        ]
    )
    drc = nt.drc()
    assert not drc["ok"] and drc["errors"] > 0 and "HV hv_isolation" in str(drc["categories"])


@needs_libs
def test_dw_v_placement(tmp_path):
    nt = at(tmp_path)
    nt.create(".", "demo", kicad_version=9)
    nt.pcb_edit([dict(op="set_outline", x0=0, y0=0, width=60, height=60)])
    nt.run_recipe("can_fd_isolated", x=30, y=30)
    pins = {p["num"]: p["net"] for p in nt.pads("U_CAN")["U_CAN"]["pads"]}
    ast = read(tmp_path / "demo.kicad_pcb")
    moat = sx.first(ast, "zone")
    assert board.layers_of(moat, board.copper_layers(ast)) == set(board.copper_layers(ast))
    x0, _, x1, _ = board.polygon(sx.first(moat, "polygon")).bounds
    assert x1 - x0 >= 8
    assert [pins[k] for k in "23567"] == ["CAN_TXD", "CAN_RXD", "ISO_GND", "CANL", "CANH"]
    result = nt.drc()
    assert result["errors"] == 0 and result["unconnected_count"] > 0


OUTLINE = '(gr_rect (start 0 0)(end 20 20)(layer "Edge.Cuts"))'
ROUTING_BOARD = '(net 1 "A")(net 2 "B")' + OUTLINE


def arc(net, layer="F.Cu"):
    return f'(arc (start 7 7)(mid 10 10)(end 13 7)(width 0.2)(layer "{layer}")(net {net}))'


def assert_no_drc_errors(path):
    if kicli.cli_path():
        result = cli_tools.run_drc(safety.ProjectCache(), pcb=str(path))
        assert result.get("errors") == 0, result


@pytest.mark.parametrize("names", [("USB_DP", "USB_DM"), ("DATA_ONE", "DATA_TWO")])
def test_beautify_preserves_tuned_copper(tmp_path, names):
    body = ""
    for n, (net, y, end) in enumerate(zip(names, [3, 9], [21, 25]), 1):
        body += f'(net {n} "{net}")' + pad(f"J{n}", n, 1, y) + pad(f"R{n}", n, end, y)
        body += track(n, 1, y, end, y).replace("0.15", "0.10")
    path = design(tmp_path, body)
    result = at(path).length_match(list(names))
    assert result["adjusted"], result
    before = sx.find(read(path), "segment")
    assert len(before) > 10
    at(path).beautify_routing()
    assert sx.find(read(path), "segment") == before
    a, b = at(path).net_stats(list(names))["items"]
    assert abs(a["delay_ps"] - b["delay_ps"]) < 1


@pytest.mark.parametrize("batch", [False, True])
def test_beautify_dru_clearance(tmp_path, batch):
    from shapely import LineString

    body = '(net 1 "HV1")(net 2 "SIG")' + track(1, 4, 7.2, 7.8, 7.2)
    body += track(2, 1, 5, 10, 5) + track(2, 10, 5, 10, 14)
    path = Path(design(tmp_path, body))
    path.with_suffix(".kicad_pro").write_text(
        json.dumps(
            {
                "net_settings": {
                    "classes": [{"name": "HV", "clearance": 0.2}],
                    "netclass_patterns": [{"netclass": "HV", "pattern": "HV*"}],
                }
            }
        )
    )
    path.with_suffix(".kicad_dru").write_text("""(version 1)
    # manual isolation (both directions)
    (rule "HV hv_isolation"
        (condition "(A.NetClass == 'HV') != (B.NetClass == 'HV')")
        (constraint clearance (min 2mm)))""")
    assert pcb._class_constraints(path, read(path))[1] == 2
    if batch:
        at(path).pcb_edit([dict(op="beautify_routing", prune_stubs=False)])
    else:
        assert pcb.pcb_beautify_routing(safety.ProjectCache(), pcb=str(path), prune_stubs=False)["ok"]
    ast = read(path)
    hv = LineString([(4, 7.2), (7.8, 7.2)])
    signals = [
        LineString(board.track_path(s)[0])
        for s in board.tracks(ast)
        if board.net_name(s, board.net_ids(ast)) == "SIG"
    ]
    assert len(signals) >= 2 and min(hv.distance(line) for line in signals) - 0.15 >= 2 - 1e-6


@needs_compiler
@pytest.mark.parametrize("layer,count", [("In1.Cu", 4), ("In3.Cu", 6)])
def test_through_vias_respect_unrouted_layers(tmp_path, layer, count):
    nt = at(tmp_path)
    nt.create(".", "demo", kicad_version=9, copper_layers=count)
    path = tmp_path / "demo.kicad_pcb"
    nt.pcb_edit(
        [
            dict(op="set_outline", x0=0, y0=0, width=20, height=20),
            dict(op="route_track", net="OTHER", pts=[[2, 10], [18, 10]], layer=layer, width=0.3),
        ]
    )
    r = nt.route_nets(
        [dict(net="SIG", start=[3, 10], end=[17, 10], start_layers=["F.Cu"], end_layers=["B.Cu"])],
        layers=["F.Cu", "B.Cu"],
        grid_mm=0.2,
        via_size_mm=0.6,
        via_drill_mm=0.3,
        clearance_mm=0.2,
    )
    assert r["routed"][0]["vias"] == 1, r
    ast = read(path)
    assert not pcb._SpatialIndex(ast).is_via_clear(10, 10, 0.6, 0.3, "SIG")
    assert abs(board.xy(sx.first(ast, "via"), "at")[1] - 10) >= 0.65
    assert_no_drc_errors(path)


@needs_compiler
@pytest.mark.parametrize(
    "obstacle",
    [
        arc(2),
        """(footprint "x" (at 10 7)(layer "F.Cu")
        (pad "1" smd custom (at 0 0)(size .4 .4)(layers "F.Cu")(net 2)
        (primitives (gr_poly (pts (xy -.5 0)(xy .5 0)(xy .5 4)(xy -.5 4))(width 0)(fill yes)))))""",
        """(footprint "x" (at 10 7)(layer "F.Cu")
        (pad "1" smd rect (at 0 0 90)(size 1 1)(offset -3 0)(layers "F.Cu")(net 2)))""",
        """(footprint "x" (at 10 7)(layer "F.Cu")
        (pad "1" thru_hole circle (at 0 0)(size 1 1)(drill .3 (offset 0 3))(layers "*.Cu")(net 2)))""",
        '(gr_rect (start 9 9)(end 11 11)(layer "Edge.Cuts"))',
        '(gr_circle (center 10 10)(end 11 10)(layer "Edge.Cuts"))',
        "".join(
            f'(gr_line (start {x} {y})(end {a} {b})(layer "Edge.Cuts"))'
            for (x, y), (a, b) in zip(
                [(9, 7), (11, 7), (11, 13), (9, 13)], [(11, 7), (11, 13), (9, 13), (9, 7)]
            )
        ),
    ],
    ids=["arc", "custom", "rotated_offset", "drill_offset", "cutout", "circle", "slot"],
)
def test_routing_obstacles(tmp_path, obstacle):
    path = design(tmp_path, ROUTING_BOARD + obstacle)
    index = pcb._SpatialIndex(read(path))
    assert not index.is_seg_clear(9.9, 10, 10.1, 10, 0.15, "F.Cu", "A")
    assert not index.is_via_clear(10, 10, 0.4, 0.2, "A")
    result = router.route_nets(
        safety.ProjectCache(),
        [dict(net="A", start=[3, 10], end=[17, 10])],
        layers=["F.Cu"],
        grid_mm=0.1,
        clearance_mm=0.2,
        pcb=path,
    )
    assert result["ok"], result
    segments = sx.find(read(path), "segment")
    assert len(segments) > 1
    for s in segments:
        a, b = board.track_path(s)[0]
        assert pcb._pt_seg_dist(10, 10, *a, *b) > 0.35


@needs_compiler
@pytest.mark.parametrize("existing", [True, False])
def test_per_connection_clearance(tmp_path, existing):
    from shapely import LineString

    body = ROUTING_BOARD
    conns = []
    if existing:
        body += track(1, 5, 10, 15, 10).replace("0.15", "1.0")
    else:
        conns.append(dict(net="A", width=1, start=[5, 10], end=[15, 10]))
    conns.append(dict(net="B", width=1, start=[2, 10.9], end=[18, 10.9]))
    path = design(tmp_path, body)
    result = router.route_nets(
        safety.ProjectCache(), conns, layers=["F.Cu"], grid_mm=0.1, width_mm=0.1, clearance_mm=0.2, pcb=path
    )
    assert result["ok"], result
    ast = read(path)
    lines = [
        LineString(board.track_path(s)[0])
        for s in board.tracks(ast)
        if board.net_name(s, board.net_ids(ast)) == "B"
    ]
    assert min(l.distance(LineString([(5, 10), (15, 10)])) for l in lines) >= 1.2 - 1e-6


@needs_compiler
def test_new_track_blocks_large_via(tmp_path):
    path = design(tmp_path, ROUTING_BOARD)
    conns = [
        dict(net="A", width=0.2, start=[2, 10], end=[18, 10]),
        dict(net="B", width=0.1, start=[3, 10.4], end=[17, 10.4], start_layers=["F.Cu"], end_layers=["B.Cu"]),
    ]
    r = router.route_nets(
        safety.ProjectCache(),
        conns,
        grid_mm=0.1,
        layers=["F.Cu", "B.Cu"],
        width_mm=0.1,
        via_size_mm=0.6,
        via_drill_mm=0.3,
        clearance_mm=0.2,
        pcb=path,
    )
    assert r["ok"] and r["routed"][1]["vias"] == 1, r
    assert abs(board.xy(sx.first(read(path), "via"), "at")[1] - 10) >= 0.6 - 1e-6


@needs_compiler
@pytest.mark.parametrize("start", [pad("U1", 1, 3, 10, "B.Cu", "2 1"), track(1, 2, 10, 3.6, 10, "B.Cu")])
def test_router_infers_bottom_contact(tmp_path, start):
    path = design(tmp_path, ROUTING_BOARD + start + pad("U2", 1, 17, 10, "B.Cu"))
    r = router.route_nets(
        safety.ProjectCache(),
        [dict(net="A", start=[3.6, 10], end=[17, 10])],
        layers=["F.Cu", "B.Cu"],
        grid_mm=0.2,
        pcb=path,
    )
    assert r["ok"] and r["routed"][0]["vias"] == 0, r
    assert {sx.scalar(s, "layer") for s in board.tracks(read(path))} == {"B.Cu"}


def test_rf_fence_clear_of_other_layers(tmp_path):
    nt = at(tmp_path)
    nt.create(".", "demo", kicad_version=9, copper_layers=4)
    path = tmp_path / "demo.kicad_pcb"
    nt.pcb_edit(
        [
            dict(op="set_outline", x0=0, y0=0, width=20, height=20),
            dict(op="route_track", net="RF", pts=[[3, 10], [17, 10]], layer="F.Cu"),
            dict(op="route_track", net="OTHER", pts=[[2, 11], [18, 11]], layer="In1.Cu"),
        ]
    )
    r = nt.cpwg_fence("RF", offset_mm=1, pitch_mm=1, via_size_mm=0.6, via_drill_mm=0.3)
    assert r["vias_added"] == 15
    assert {board.xy(v, "at")[1] for v in sx.find(read(path), "via")} == {9}
    assert_no_drc_errors(path)


def test_rf_fence_obeys_arc_and_pad(tmp_path):
    path = design(
        tmp_path, ROUTING_BOARD + track(1, 3, 11, 17, 11) + arc(2, "In1.Cu") + pad("U1", 2, 6, 10, "B.Cu")
    )
    r = rf.add_cpwg_via_fence(safety.ProjectCache(), "A", pitch_mm=1, offset_mm=1, pcb=path)
    sites = {board.xy(v, "at") for v in sx.find(read(path), "via")}
    assert r["vias_added"] and (10, 10) not in sites and (6, 10) not in sites and (10, 12) in sites


def test_reference_plane_antipads_and_real_arc_cutout(tmp_path):
    # The first two spans terminate at a via and a plated hole. The last
    # track has both endpoints over copper and only its arc crosses the void.
    body = '(net 1 "CLK")(net 2 "GND")(net 3 "CLK2")'
    body += track(1, 1, 4, 5, 4) + track(1, 5, 4, 10, 4)
    body += '(via (at 5 4)(size .5)(drill .25)(layers "F.Cu" "B.Cu")(net 1))'
    body += '(footprint "X" (at 10 4)(layer "F.Cu")(pad "1" thru_hole circle (at 0 0)(size 1 1)(drill .5)(layers "*.Cu")(net 1)))'
    body += arc(3)
    pts = [
        (0, 0),
        (20, 0),
        (20, 15),
        (12, 15),
        (12, 8),
        (8, 8),
        (8, 15),
        (0, 15),
        (0, 4),
        (4.35, 4),
        (4.35, 4.4),
        (5.65, 4.4),
        (5.65, 3.6),
        (4.35, 3.6),
        (4.35, 4),
        (0, 4),
        (0, 3),
        (10, 3),
        (10, 3.3),
        (9.3, 3.3),
        (9.3, 4.7),
        (10.7, 4.7),
        (10.7, 3.3),
        (10, 3.3),
        (10, 3),
        (0, 3),
    ]
    path = design(tmp_path, body + zone(2, "In1.Cu", pts))
    result = at(path).si_audit()
    assert result["segments_checked"] == 3
    assert result["plane_void_count"] == 1 and result["plane_voids"][0]["net"] == "CLK2"


def test_short_track_in_large_opening_is_reported(tmp_path):
    path = design(
        tmp_path, '(net 1 "CLK")(net 2 "GND")' + zone(2, "In1.Cu", RECT) + track(1, 10.1, 5, 10.5, 5)
    )
    assert at(path).si_audit()["plane_void_count"] == 1


@pytest.mark.parametrize("gap", [1, 2, 10, 100])
def test_conformal_mask_and_large_gap(gap):
    atlas = pcb.calc_impedance(
        mode="microstrip_diff", width_mm=0.16, h_mm=0.1, er=4.05, t_mm=0.035, gap_mm=0.24
    )
    assert atlas["mask_mm"] == 0.015
    assert atlas["zdiff_ohm"] == pytest.approx(93.21, abs=0.5)
    wide = pcb.calc_impedance("microstrip_diff", 0.16, 0.1, 4.05, 0.035, gap)
    assert wide["zdiff_ohm"] == pytest.approx(2 * wide["z0_se_ohm"], rel=0.02)


@pytest.mark.parametrize("gap", [0.00001, 0.0001, 0.019, -0.4])
def test_timing_gaps_overlap_and_arcs(tmp_path, gap):
    import math

    body = '(net 1 "CLK")' + pad("J1", 1, 1, 7) + pad("J2", 1, 13, 7)
    body += track(1, 1, 7, 4, 7) + track(1, 4 + gap, 7, 7, 7) + arc(1)
    path = design(tmp_path, body)
    row = at(path).net_stats(["CLK"])["items"][0]
    assert row["basis"] == "pin"
    assert row["length_mm"] == pytest.approx(6 + 3 * math.pi, abs=0.0001)
    assert row["total_track_mm"] == pytest.approx(6 - gap + 3 * math.pi, abs=0.001)


def test_timing_touching_interiors_and_layer_separation(tmp_path):
    body = '(net 1 "TAP")(net 2 "OPEN")(net 3 "ROUND")'
    body += pad("J1", 1, 3, 1.3) + pad("J2", 1, 6, 5) + track(1, 1, 1, 9, 1) + track(1, 6, 1.12, 6, 5)
    body += (
        pad("J3", 2, 1, 6) + pad("J4", 2, 8, 6, "B.Cu") + track(2, 1, 6, 4, 6) + track(2, 4, 6, 8, 6, "B.Cu")
    )
    body += pad("J5", 3, 7, 7) + pad("J6", 3, 13, 7) + arc(3)
    path = design(tmp_path, body)
    rows = {r["net"]: r for r in at(path).net_stats()["items"]}
    assert rows["TAP"]["basis"] == "pin"
    assert rows["OPEN"]["basis"] == "unresolved"
    assert rows["ROUND"]["length_mm"] == pytest.approx(9.4248, abs=0.0001)


def test_usb_and_measurement_nets(tmp_path):
    body = '(net 1 "VBUS")(net 2 "GND")' + pad("J1", 1, 2, 2) + pad("U1", 2, 2.6, 2)
    for i, name in enumerate(["VBUS_SENSE", "VBAT_ADC", "VIN_SNS", "5V_SENSE"], 3):
        body += f'(net {i} "{name}")' + pad(f"U{i}", i, i, 3)
    body += pad("U7", 1, 9, 9)
    r = at(design(tmp_path, body)).power_audit()
    assert not r["hv_issues"]
    assert [x["net"] for x in r["decoupling"]] == ["VBUS"]


@pytest.mark.parametrize("name", ["VINP", "VINN", "VDDOK", "VCCEN", "VBAT_SNS"])
def test_supply_pin_exclusions(name):
    assert not libraries.is_supply_pin(name)
    assert all(libraries.is_supply_pin(n) for n in ["VIN", "VCC", "GND", "AVDD", "VDDIO", "VBAT", "VSS2"])


@needs_libs
@pytest.mark.parametrize("name", ["stm32g0_core", "t1_1000baset1_frontend", "buck_wide_3v3_hotrod"])
def test_recipe_courtyards(tmp_path, name):
    nt = at(tmp_path)
    nt.create(".", "demo", kicad_version=9)
    nt.pcb_edit([dict(op="set_outline", x0=0, y0=0, width=70, height=70)])
    nt.run_recipe(name, x=30, y=30)
    drc = nt.drc()
    assert drc["errors"] == 0 and "courtyards_overlap" not in str(drc["categories"]), drc


def test_unlabelled_trapezoid_tuning_survives_beautify(tmp_path):
    points = pcb.add_trombone_meander([(2, 5), (17, 5)], 2.5, amplitude=0.4)
    body = '(net 1 "DATA")' + "".join(track(1, *a, *b) for a, b in zip(points, points[1:]))
    path = design(tmp_path, body)
    assert len(points) > 10
    at(path).beautify_routing()
    assert len(sx.find(read(path), "segment")) == len(points) - 1


@needs_compiler
@pytest.mark.parametrize(
    "obstacle", [arc(2, "In1.Cu"), pad("U1", 2, 10, 10, "In1.Cu", "1 1")], ids=["arc", "pad"]
)
def test_through_via_off_route_layers(tmp_path, obstacle):
    path = design(tmp_path, ROUTING_BOARD + obstacle)
    c = safety.ProjectCache()
    # Only one grid point between endpoints. The via must move off-axis.
    result = router.route_nets(
        c,
        [dict(net="A", start=[9.8, 10], end=[10.2, 10], start_layers=["F.Cu"], end_layers=["B.Cu"])],
        layers=["F.Cu", "B.Cu"],
        grid_mm=0.2,
        via_size_mm=0.6,
        clearance_mm=0.2,
        pcb=path,
    )
    assert result["ok"] and result["routed"][0]["vias"] == 1
    via = board.xy(sx.first(read(path), "via"), "at")
    index = pcb._SpatialIndex(sx.parse("(kicad_pcb " + ROUTING_BOARD + obstacle + ")"))
    assert index.is_via_clear(*via, 0.6, 0.15, "A", clr=0.2)


@needs_compiler
def test_wide_routes_with_overlapping_ends_fail_safely(tmp_path):
    path = design(tmp_path, ROUTING_BOARD)
    conns = [dict(net=net, width=1, start=[2, y], end=[18, y]) for net, y in [("A", 10), ("B", 10.9)]]
    result = router.route_nets(safety.ProjectCache(), conns, layers=["F.Cu"], grid_mm=0.1, pcb=path)
    assert result["failed_count"] == 1 and result["failed"][0]["net"] == "B"
    assert board.routed_names(read(path)) == {"A"}


@needs_cli
def test_beautified_hv_corner_kicad_drc(tmp_path):
    nt = at(tmp_path)
    nt.create(".", "demo", kicad_version=9)
    nt.netclasses(
        netclasses=[dict(name="HV", clearance=0.2)],
        patterns=[dict(netclass="HV", pattern="HV*")],
        custom_rules=[dict(netclass="HV", hv_isolation=2)],
    )
    nt.pcb_edit(
        [
            dict(op="set_outline", x0=0, y0=0, width=25, height=25),
            dict(op="route_track", net="HV1", width=0.15, pts=[[4, 7.2], [7.8, 7.2]]),
            dict(
                op="route_track",
                net="SIG",
                width=0.15,
                auto_45=False,
                allow_sharp=True,
                pts=[[2, 5], [10, 5], [10, 14]],
            ),
        ]
    )
    assert nt.drc()["errors"] == 0
    nt.beautify_routing(prune_stubs=False)
    assert nt.drc()["errors"] == 0


@pytest.mark.parametrize("name", ["SPI3_SCK", "SHA", "SHB", "SHC", "VCAP1", "P0_TX_CTL", "P3_TX2"])
def test_beautify_sensitive_corners(tmp_path, name):
    body = f'(net 1 "{name}")' + track(1, 2, 2, 12, 2) + track(1, 12, 2, 12, 12)
    path = design(tmp_path, body)
    before = sx.find(read(path), "segment")
    at(path).beautify_routing(prune_stubs=False)
    assert sx.find(read(path), "segment") == before
