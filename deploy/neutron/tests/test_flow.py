"""A whole design with KiCad itself as the judge: library, schematic, ERC, sync, layout, DRC, pictures, release, undo."""
import json

import pytest
from conftest import needs_libs, read

from neutron import kicli, sexpr as sx, shape
from neutron.runtime import Runtime


@pytest.fixture
def ok(tmp_path):
    """Run a script in one worker and insist that it works."""
    w = Runtime(tmp_path)

    def run(code):
        r, _ = w.execute(code)
        assert r["ok"], r
        return r
    return run


@needs_libs
def test_from_nothing_to_a_release(tmp_path, ok):
    ok("""
nt.create('.', 'demo', title='Demo', copper_layers=6)
nt.netclasses([{'name': 'DIFF_100', 'track_width': 0.14, 'diff_pair_width': 0.14, 'diff_pair_gap': 0.15, 'clearance': 0.15}], patterns=[{'pattern': 'MDI_*', 'netclass': 'DIFF_100'}])
nt.create_symbol('MINI_PHY', [
    {'num': '1', 'name': 'VDD', 'type': 'power_in', 'side': 'L'}, {'num': '2', 'name': 'GND', 'type': 'power_in', 'side': 'L'},
    {'num': '3', 'name': 'MDI_P', 'type': 'bidirectional', 'side': 'R'}, {'num': '4', 'name': 'MDI_N', 'type': 'bidirectional', 'side': 'R'}], footprint='custom:MINI_QFN4')
nt.create_footprint('MINI_QFN4', [{'num': n, 'x': x, 'y': y, 'w': 0.8, 'h': 0.4} for n, x, y in (('1', -1.5, -0.5), ('2', -1.5, 0.5), ('3', 1.5, -0.5), ('4', 1.5, 0.5))], body=[3.0, 3.0])
""")
    sch = ok("""
with nt.batch() as b:
    b.add_symbol('U1', 'custom:MINI_PHY', 80, 60, value='PHY', footprint='custom:MINI_QFN4', fields={'MPN': 'PHY-1', 'LCSC': 'C1'})
    b.add_symbol('R1', 'Device:R', 120, 60, value='100R', footprint='Resistor_SMD:R_0402_1005Metric', fields={'MPN': 'RC0402', 'LCSC': 'C25076'})
    b.add_symbol('C1', 'Device:C', 60, 60, value='100n', footprint='Capacitor_SMD:C_0402_1005Metric', fields={'MPN': 'CL05', 'LCSC': 'C1525'})
    b.connect_pin('U1', {'1': '+3V3', '2': 'GND', '3': 'MDI_P', '4': 'MDI_N'})
    b.connect_pin('R1', {'1': 'MDI_P', '2': 'MDI_N'})
    b.connect_pin('C1', {'1': '+3V3', '2': 'GND'})
    for y, net in ((50, '+3V3'), (60, 'GND')):
        b.add_power('PWR_FLAG', 40, y, lib_id='power:PWR_FLAG')
        b.add_label(net, 40, y)
b.result
""")
    assert sch["result"]["schematic"]["pins_connected"] == 8 and shape.estimate_tokens(sch) < 200
    assert ok("nt.erc()")["result"]["errors"] == 0

    audit = ok("nt.datasheet_audit()")["result"]
    assert not audit["ok"] and audit["unverified_groups"] == 3
    ok("""
for mpn, sym, fp in (('PHY-1', 'custom:MINI_PHY', 'custom:MINI_QFN4'), ('RC0402', 'Device:R', 'Resistor_SMD:R_0402_1005Metric'), ('CL05', 'Device:C', 'Capacitor_SMD:C_0402_1005Metric')):
    nt.datasheet_record(mpn, mpn, symbol_id=sym, footprint_id=fp, pinout_pages='p. 2', land_pattern_pages='p. 4')
""")
    assert ok("nt.datasheet_audit()")["result"]["ok"]
    assert ok("nt.run_recipe('sync_sch_to_pcb')")["result"]["parity"] == "matches"

    layout = ok("""
nt.pcb_edit([
    {'op': 'set_stackup', 'preset': 'JLC06161H-3313'}, {'op': 'set_outline', 'x0': 20, 'y0': 20, 'width': 40, 'height': 30, 'radius': 2},
    {'op': 'place_footprint', 'ref': 'U1', 'x': 35, 'y': 35, 'rot': 0}, {'op': 'place_footprint', 'ref': 'R1', 'x': 48, 'y': 35, 'rot': 270},
    {'op': 'place_footprint', 'ref': 'C1', 'x': 30, 'y': 35, 'rot': 270}, {'op': 'add_text', 'text': 'DEMO', 'x': 40, 'y': 23, 'size': 1.2}])
with nt.batch() as b:
    b.route_diffpair('MDI_P', 'MDI_N', [[38, 35], [46, 35]], width=0.14, start_p='U1.3', start_n='U1.4', end_p='R1.1', end_n='R1.2', skew_tol_mm=0.1)
    b.route_track('+3V3', ['C1.1', 'U1.1'], width=0.25)
    b.route_track('GND', ['C1.2', 'U1.2'], width=0.25)
    b.stub_via('C1', '2', dir='SW', dist=1.2, width=0.25)
    b.via_stitch(23, 23, 57, 47, pitch=10)
    b.add_zone('GND', 'In1.Cu', [[20.5, 20.5], [59.5, 20.5], [59.5, 49.5], [20.5, 49.5]], name='GND_L2')
    b.add_teardrops()
nt.net_stats()['diffpair_skews'][0]['skew_mm']
""")
    assert layout["result"] < 0.15 and layout["changed"]["demo.kicad_pcb"]["moved"] == ["C1", "R1", "U1"]
    if kicli.cli_major() == 9:
        # KiCad 9's command line cannot refill zones, so the pour stays empty: only the plane's connections are open.
        drc = ok("nt.drc()")["result"]
        assert drc["errors"] == 0, drc
        assert "GND" in str(drc["unconnected"]) and "MDI" not in str(drc["unconnected"])
    else:
        drc = ok("nt.drc(save_board=True)")["result"]
        assert drc["errors"] == 0 and drc["unconnected_count"] == 0, drc
        ok("nt.undo()")
        ok("nt.drc(save_board=True)")
    assert shape.estimate_tokens(drc) < 700

    out = ok("nt.run_recipe('fab_release')")["result"]
    assert all((tmp_path / p).is_file() for p in (out["gerbers"], out["bom"]["path"], out["cpl"]["path"], out["schematic_pdf"], *out["renders"]))
    assert json.loads((tmp_path / out["report"]).read_text())["checks"]["erc_errors"] == 0


@needs_libs
def test_teardrops_pass_drc(tmp_path, ok):
    r = ok("""
nt.create('.', 'demo')
nt.set_outline(40, 30, x0=0, y0=0)
R = 'Resistor_SMD:R_0805_2012Metric'
with nt.batch() as b:
    b.place_footprint('R1', 10, 10, fp_id=R, pad_nets={'1': 'A', '2': 'B'})
    b.place_footprint('R2', 25, 10, fp_id=R, pad_nets={'1': 'B', '2': 'A'})
nt.route_track('B', ['R1.2', 'R2.1'], width=0.2)
nt.add_via('B', 18, 10)
first = nt.add_teardrops()
again = nt.add_teardrops()
first, again, nt.drc()['errors'], nt.items('zone')['total']
""")["result"]
    first, again, errors, zones = r
    assert first["teardrops_added"] >= 2 and errors == 0 and zones == first["teardrops_added"]
    assert again["teardrops_replaced"] == first["teardrops_added"]


def test_thieving_keeps_out_and_repeats_exactly(tmp_path, ok):
    a, b = ok("""
nt.create('.', 'demo', copper_layers=4)
with nt.batch() as b:
    b.set_outline(50, 40, x0=10, y0=10)
    b.add_keepout([[28, 22], [42, 22], [42, 34], [28, 34]], layers=['F.Cu', 'In1.Cu', 'In2.Cu', 'B.Cu'], name='KO')
    b.set_board_colors(soldermask_color='Red', silkscreen_color='White')
first = nt.copper_thieving(layers=['F.Cu', 'B.Cu'])
again = nt.copper_thieving(layers=['F.Cu', 'B.Cu'])
first, again
""")["result"]
    dots = [g for g in sx.find(read(tmp_path / "demo.kicad_pcb"), "gr_rect") if sx.scalar(g, "layer") in ("F.Cu", "B.Cu")]
    assert len(dots) > 200
    for g in dots:
        x, y = ((float(sx.first(g, "start")[i]) + float(sx.first(g, "end")[i])) / 2 for i in (1, 2))
        assert not (27.5 <= x <= 42.5 and 21.5 <= y <= 34.5)
    assert '(color "Red")' in (tmp_path / "demo.kicad_pcb").read_text()
    assert a and b
    if kicli.cli_path():
        assert ok("nt.drc()")["result"]["errors"] == 0


def test_beautify_leaves_a_clean_board(ok):
    before, after = ok("""
nt.create('.', 'craft', copper_layers=6)
with nt.batch() as b:
    b.set_outline(80, 60, x0=10, y0=10)
    for net, pts in (('SIG_A', ((20, 20), (35, 35))), ('SIG_B', ((20, 45), (35, 58)))):
        for x, y in pts: b.add_via(net, x, y, size=0.4, drill=0.2)
    b.route_track('SIG_A', [[18, 20], [20, 20]], width=0.14)
    b.route_track('SIG_A', [[35, 35], [37, 35]], width=0.14)
    b.route_track('SIG_A', [[20, 20], [35, 20], [35, 35]], layer='B.Cu', width=0.14, auto_45=False, allow_sharp=True)
    b.route_track('SIG_A', [[20, 20], [15, 20]], layer='B.Cu', width=0.14, auto_45=False, allow_sharp=True)
    b.route_track('SIG_B', [[20, 45], [34.75, 45], [35, 45.25], [35, 58]], layer='B.Cu', width=0.14, auto_45=False)
    b.route_bundle(['BUS0', 'BUS1', 'BUS2', 'BUS3'], [[50, 20], [72, 20], [72, 52]], layer='L3', miter_mm=1.8, stagger_vias=True)
before = nt.craftsmanship()
nt.beautify_routing(prune_vias=False, min_miter_mm=1.2, max_miter_mm=2.2)
before, nt.craftsmanship()
""")["result"]
    keys = ("dangling_stubs", "sharp_bends_count", "stubby_chamfers_count")
    assert all(before[k] >= 1 for k in keys)
    assert after["ok"] and not any(after[k] for k in keys)


def test_a_sharp_bend_is_refused(ok, tmp_path):
    ok("nt.create('.', 'demo')")
    r, _ = Runtime(tmp_path).execute("nt.route_track('A', [[30, 30], [35, 30], [35, 35]], auto_45=False)")
    assert not r["ok"] and "allow_sharp" in json.dumps(r)
