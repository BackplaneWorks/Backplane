"""Zone fills, library tables, partial routing and tuning, idempotent schematics, silkscreen and net ties."""
import json
import math
import re
import subprocess
import sys
import time
from pathlib import Path

import pytest
from conftest import RECT, at, design, needs_cli, needs_compiler, needs_libs, pad, read, track, zone

from neutron import board, kicli, planner, recipes, router, safety, schematic, sexpr as sx, zones
from neutron.errors import NeutronError
from neutron.runtime import Runtime

G = 1.27
R0402, R2512 = "Resistor_SMD:R_0402_1005Metric", "Resistor_SMD:R_2512_6332Metric"


def edge(x0, y0, x1, y1):
    pts = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]
    return "".join(f'(gr_line (start {a[0]} {a[1]})(end {b[0]} {b[1]})(stroke (width 0.1)(type solid))(layer "Edge.Cuts"))' for a, b in zip(pts, pts[1:]))


def keepout(layer, x0, y0, x1, y1, tracks="not_allowed", vias="not_allowed", name="KO"):
    return f'''(zone (net 0)(net_name "")(layer "{layer}")(name "{name}")(hatch edge 0.5)
        (keepout (tracks {tracks})(vias {vias})(pads allowed)(copperpour not_allowed)(footprints allowed))
        (polygon (pts (xy {x0} {y0})(xy {x1} {y0})(xy {x1} {y1})(xy {x0} {y1}))))'''


def prop(node, name):
    return next(p for p in sx.find(node, "property") if p[1] == name)


def symbol(ast, ref):
    return next(s for s in sx.find(ast, "symbol") if sx.get_property(s, "Reference") == ref)


def drc_types(nt, **kw):
    r = nt.drc(**kw)
    return {c["type"]: c["count"] for c in r.get("categories", [])}, r


# ------------------------------------------------------------------ 1, 2: zones

def test_new_zones_have_no_filled_thickness(project):
    project.add_zone("GND", "F.Cu", RECT, thermal_gap=0.3, thermal_bridge=0.4)
    z = sx.first(project._board(), "zone")
    assert sx.scalar(z, "filled_areas_thickness") == "no"
    fill = sx.first(z, "fill")
    assert (sx.scalar(fill, "thermal_gap"), sx.scalar(fill, "thermal_bridge_width")) == (0.3, 0.4)
    with pytest.raises(NeutronError):
        project.add_zone("GND", "F.Cu", RECT, thermal="sometimes")


def poured(tmp_path):
    body = '(net 0 "")(net 1 "GND")(net 2 "A")' + edge(0, 0, 20, 20) + track(2, 4, 10, 16, 10) + pad("R1", 1, 10, 5) + pad("R2", 2, 4, 10)
    (tmp_path / "design.kicad_pro").write_text("{}")
    p = design(tmp_path, body)
    nt = at(p)
    nt.add_zone("GND", "F.Cu", [[1, 1], [19, 1], [19, 19], [1, 19]], name="G", thermal="all")
    return nt, p


def filled(ast):
    from shapely import union_all
    return union_all([board.polygon(f) for z in sx.find(ast, "zone") for f in sx.find(z, "filled_polygon")])


@pytest.mark.parametrize("method", ["pcbnew", "shapely"])
def test_fill_keeps_its_clearances(tmp_path, method):
    from shapely import LineString, Point
    if method == "pcbnew" and not zones.pcbnew_python():
        pytest.skip("needs a Python with pcbnew")
    nt, path = poured(tmp_path)
    r = nt.fill_zones(method=method)
    assert r["method"].startswith(method) and r["filled"] == 1
    copper = filled(read(path))
    assert copper.area > 250
    line = LineString([(4, 10), (16, 10)])
    assert copper.distance(line) - 0.075 >= 0.199
    assert copper.intersects(Point(10, 5).buffer(0.6))  # its own pad is joined
    assert sx.scalar(sx.first(read(path), "zone"), "filled_areas_thickness") == "no"


def test_fill_falls_back_and_says_why(tmp_path, monkeypatch):
    nt, _ = poured(tmp_path)
    monkeypatch.setattr(zones, "pcbnew_python", lambda: None)
    monkeypatch.setattr(zones.kicli, "cli_major", lambda: 9)
    r = nt.fill_zones()
    assert r["method"] == "shapely" and "pcbnew" in r["fallback_because"]
    with pytest.raises(NeutronError):
        nt.fill_zones(method="pcbnew")


def test_fill_of_one_net_and_a_wrong_net(tmp_path):
    nt, path = poured(tmp_path)
    nt.add_zone("A", "B.Cu", [[1, 1], [9, 1], [9, 9], [1, 9]], name="P")
    nt.fill_zones(nets="gnd", method="shapely")
    done = {sx.scalar(z, "name"): bool(sx.find(z, "filled_polygon")) for z in sx.find(read(path), "zone")}
    assert done == {"G": True, "P": False}
    with pytest.raises(NeutronError, match="Did you mean"):
        nt.fill_zones(nets="GNDD")


def test_fill_sees_an_open_edit_and_rolls_back(tmp_path):
    nt, path = poured(tmp_path)
    before = Path(path).read_bytes()
    with nt.edit_board() as ast:  # not on disk yet
        ast.append(sx.parse(track(2, 4, 15, 16, 15)))
        nt.fill_zones(method="shapely")
        assert any(sx.find(z, "filled_polygon") for z in sx.find(ast, "zone"))
    from shapely import LineString
    assert filled(read(path)).distance(LineString([(4, 15), (16, 15)])) > 0.25
    nt.undo()
    w = Runtime(tmp_path)
    before = Path(path).read_bytes()
    r = w.execute("nt.fill_zones()\n1/0")[0]
    assert not r["ok"] and Path(path).read_bytes() == before


def test_the_stale_notice_goes_away(tmp_path):
    poured(tmp_path)
    w = Runtime(tmp_path)
    assert w.execute("nt.fill_zones()")[0]["ok"]
    stale = w.execute("nt.route_track('A', [[4, 13], [9, 13]])")[0]["changed"]["design.kicad_pcb"]
    assert "nt.fill_zones()" in stale["fills"]
    fresh = w.execute("nt.route_track('A', [[4, 16], [9, 16]])\nnt.fill_zones()")[0]["changed"]["design.kicad_pcb"]
    assert "older" not in str(fresh.get("fills", ""))


# ------------------------------------------------------------------ 3: library tables

def test_a_new_project_knows_kicads_libraries(tmp_path):
    from neutron import libraries
    if not all(libraries.find_system_dirs()):
        pytest.skip("needs KiCad's libraries")
    nt = at(tmp_path)
    (tmp_path / "sym-lib-table").write_text('(sym_lib_table (version 7) (lib (name "Device")(type "KiCad")(uri "${KIPRJMOD}/mine.kicad_sym")(options "")(descr "")))')
    nt.create(".", "demo", kicad_version=9)
    for kind, var, name in (("sym", "KICAD9_SYMBOL_DIR", "Resistor_SMD"), ("fp", "KICAD9_FOOTPRINT_DIR", "Resistor_SMD")):
        text = (tmp_path / f"{kind}-lib-table").read_text()
        assert f"${{{var}}}/" in text and str(libraries.find_system_dirs()[0].parent) not in text
        libs = [sx.scalar(r, "name") for r in sx.find(sx.parse(text), "lib")]
        assert len(libs) == len(set(libs)) > 100
    assert "${KIPRJMOD}/mine.kicad_sym" in (tmp_path / "sym-lib-table").read_text()  # what was there stays
    assert not libraries.write_lib_tables(tmp_path, 9)


@needs_libs
def test_end_to_end_without_a_single_complaint(tmp_path, monkeypatch):
    """A blank project to a filled, checked board, with a KiCad that was never opened."""
    monkeypatch.setenv("KICAD_CONFIG_HOME", str(tmp_path / "config"))
    root = tmp_path / "work"
    root.mkdir()
    nt = at(root)
    nt.create(".", "demo", copper_layers=2, kicad_version=9)
    script = f'''
G = 1.27
for i in (1, 2):
    nt.add_symbol(f"R{{i}}", "Device:R", (60 + 20 * i) * G, 60 * G, value="10k", footprint="{R0402}")
    nt.connect_pin(f"R{{i}}", {{"1": "SIG", "2": "GND"}})
nt.set_outline(30, 20, x0=100, y0=100)
nt.sync_to_pcb()
nt.place_footprint("R1", 108, 110)
nt.place_footprint("R2", 120, 110)
nt.route_guided("SIG", "R1.1", "R2.1")
for layer in ("F.Cu", "B.Cu"):
    nt.add_zone("GND", layer, [[100.6, 100.6], [129.4, 100.6], [129.4, 119.4], [100.6, 119.4]], name=layer, thermal="all")
nt.via_stitch(102, 102, 128, 118, pitch=6)
nt.fill_zones()
nt.tidy_silkscreen(overflow_to_fab=True)
nt.fill_zones()
'''
    w = Runtime(root)
    w.execute("nt.open('demo.kicad_pro')")
    r, _ = w.execute(script)
    assert r["ok"], r
    for what, args in (("sch", ["erc"]), ("pcb", ["drc", "--schematic-parity"])):
        out = root / f"{what}.json"
        subprocess.run([kicli.cli_path(), what, *args, "--severity-all", "--format", "json", "-o", str(out), str(root / f"demo.kicad_{what}")], check=True, capture_output=True)
        data = json.loads(out.read_text())
        rows = [v for s in data.get("sheets", []) for v in s["violations"]] + data.get("violations", []) + data.get("unconnected_items", []) + data.get("schematic_parity", [])
        assert not rows, rows
    # The same script again changes nothing.
    files = {p: p.read_bytes() for p in root.glob("demo.kicad_[sp]c*")}
    r, _ = w.execute(script.replace("nt.sync_to_pcb()", "").replace("nt.fill_zones()", ""))
    assert r["ok"], r
    assert (root / "demo.kicad_sch").read_bytes() == files[root / "demo.kicad_sch"]
    now, then = read(root / "demo.kicad_pcb"), sx.parse(files[root / "demo.kicad_pcb"].decode())
    assert [len(sx.find(now, t)) for t in ("segment", "via", "zone", "footprint")] == [len(sx.find(then, t)) for t in ("segment", "via", "zone", "footprint")]


# ------------------------------------------------------------------ 4: length matching

def lanes(tmp_path, rows, extra=""):
    body = edge(0, 0, 50, 40)
    for i, (net, y, x1) in enumerate(rows, 1):
        body += f'(net {i} "{net}")' + pad(f"J{i}", i, 3, y) + pad(f"R{i}", i, x1, y) + track(i, 3, y, x1, y)
    tmp_path.mkdir(exist_ok=True)
    (tmp_path / "design.kicad_pro").write_text("{}")
    return design(tmp_path, body + extra)


def by_net(r):
    return {row["net"]: row for row in r["nets"]}


def test_length_match_reports_every_net(tmp_path):
    # D2 lies in a slot between two walls that leave it no room.
    wall = '(net 9 "W")' + track(9, 2, 19.7, 20, 19.7) + track(9, 2, 20.3, 20, 20.3)
    p = lanes(tmp_path, [("D0", 5, 35), ("D1", 10, 30), ("D2", 20, 12)], wall)
    nt = at(p)
    before = [s for s in sx.find(read(p), "segment") if int(sx.scalar(s, "net")) == 3]
    r = nt.length_match(["D0", "D1", "D2"])
    rows = by_net(r)
    assert [rows[n]["status"] for n in ("D0", "D1", "D2")] == ["unchanged", "matched", "failed"]
    assert not r["ok"] and r["applied"]
    assert abs(rows["D1"]["after_mm"] - 32) <= 0.1
    bad = rows["D2"]
    assert bad["blocking_obstacles"][0]["net"] == "W" and bad["blocking_obstacles"][0]["bbox"]
    assert "available_slack_mm" in bad and bad["short_mm"] > 0 and bad["corridors"][0]["free_mm"]
    assert [s for s in sx.find(read(p), "segment") if int(sx.scalar(s, "net")) == 3] == before
    assert not kicli.cli_path() or nt.drc()["errors"] == 0


def test_length_match_atomic_keeps_nothing(tmp_path):
    p = lanes(tmp_path, [("D0", 5, 35), ("D1", 10, 30), ("D2", 20, 4.5)])
    before = Path(p).read_bytes()
    for kw in ({"atomic": True}, {"partial": False}):
        r = at(p).length_match(["D0", "D1", "D2"], **kw)
        assert not r["applied"] and by_net(r)["D1"]["status"] == "failed" and "atomic" in by_net(r)["D1"]["reason"]
        assert Path(p).read_bytes() == before


def test_length_match_hints(tmp_path):
    p = lanes(tmp_path, [("D0", 5, 35), ("D1", 20, 30)])
    nt = at(p)
    nt.length_match(["D0", "D1"], side={"D1": "N"}, corridor={"D1": [8, 15, 20, 25]}, amp=1.2)
    pts = [board.xy(s, k) for s in sx.find(read(p), "segment") if int(sx.scalar(s, "net")) == 2 for k in ("start", "end")]
    bumps = [q for q in pts if q[1] != 20]
    assert bumps and all(q[1] < 20 and 8 <= q[0] <= 20 for q in bumps)
    with pytest.raises(NeutronError):
        nt.length_match(["D0", "D1"], target_mm=60, side="sideways")
    old, new = (by_net(at(lanes(tmp_path / k, [("D0", 5, 35), ("D1", 20, 30)])).length_match(["D0", "D1"], dry_run=True, **{k: 1.2})) for k in ("amplitude_mm", "amp"))
    assert old["D1"] == new["D1"] and new["D1"]["status"] == "matched"
    long = by_net(nt.length_match(["D0"], target_mm=20))["D0"]
    assert long["status"] == "failed" and "longer" in long["reason"]


def test_length_match_leaves_pours_and_keepouts_right(tmp_path):
    ko = keepout("F.Cu", 5, 20.5, 29, 24)
    p = lanes(tmp_path, [("D0", 5, 35), ("D1", 20, 30)], ko + '(net 8 "GND")' + zone(8, "F.Cu", [(1, 14), (40, 14), (40, 19.5), (1, 19.5)]))
    r = at(p).length_match(["D0", "D1"])
    assert by_net(r)["D1"]["status"] == "matched" and "nt.fill_zones()" in r["note"]
    ys = [board.xy(s, k)[1] for s in sx.find(read(p), "segment") if int(sx.scalar(s, "net")) == 2 for k in ("start", "end")]
    assert max(ys) == 20 and min(ys) < 20


# ------------------------------------------------------------------ 5: routing

@needs_compiler
def test_route_nets_says_what_blocks_and_keeps_the_rest(tmp_path):
    cage = "".join(track(3, *a) for a in ((14, 4, 18, 4), (18, 4, 18, 8), (18, 8, 14, 8), (14, 8, 14, 4)))
    ko = "".join(keepout(f"{x}.Cu", 13, 3, 19, 9, tracks="allowed", name="NOVIA") for x in "FB")
    body = '(net 1 "A")(net 2 "B")(net 3 "W")' + edge(0, 0, 25, 25) + pad("J1", 1, 3, 6) + pad("J2", 1, 16, 6) + pad("J3", 2, 3, 20) + pad("J4", 2, 20, 20) + cage + ko
    p = design(tmp_path, body)
    wires = [{"net": "A", "start": "J1.1", "end": "J2.1"}, {"net": "B", "start": "J3.1", "end": "J4.1"}]
    r = at(p).route_nets(wires, atomic=True)
    assert r["failed_count"] == 1 and "kept" in r and len(sx.find(read(p), "segment")) == 4
    r = at(p).route_nets(wires)
    assert [x["net"] for x in r["routed"]] == ["B"] and r["routed"][0]["length_mm"] >= 17
    f = r["failed"][0]
    assert f["failed_net"] == "A" and f["reason"] and f["closest_point"]["mm_to_end"] > 0
    assert any(o.get("net") == "W" for o in f["blocking_obstacles"]), f
    assert at(p).route_nets(wires[:1], max_steps=5)["failed"][0]["steps"] <= 6
    assert router.MAX_STEPS > 250000


@needs_compiler
def test_route_nets_keeps_vias_out_of_pads_and_tracks_out_of_keepouts(tmp_path):
    from shapely import LineString, Point, box
    body = '(net 1 "A")(net 2 "G")' + edge(0, 0, 25, 15) + pad("J1", 1, 3, 7, size="1.5 1.5") + pad("J2", 1, 22, 7, "B.Cu", "1.5 1.5") + pad("X1", 2, 12, 7, size="2 6")
    p = design(tmp_path, body + keepout("F.Cu", 5, 0, 7, 9) + zone(2, "In2.Cu", [(1, 1), (24, 1), (24, 14), (1, 14)]))
    r = at(p).route_nets([{"net": "A", "start": "J1.1", "end": "J2.1"}], layers=["F.Cu", "In2.Cu", "B.Cu"])
    assert not r["failed"], r
    ast = read(p)
    pads = [box(2.25, 6.25, 3.75, 7.75), box(21.25, 6.25, 22.75, 7.75), box(11, 4, 13, 10)]
    assert sx.find(ast, "via")
    for v in sx.find(ast, "via"):
        assert min(q.distance(Point(board.xy(v, "at"))) for q in pads) >= 0.15 + 0.04
    for s in sx.find(ast, "segment"):
        line = LineString([board.xy(s, "start"), board.xy(s, "end")])
        if sx.scalar(s, "layer") == "F.Cu":
            assert not line.buffer(0.07).intersects(box(5, 0, 7, 9))
        assert sx.scalar(s, "layer") != "In2.Cu"  # the pour there was not needed


@needs_compiler
def test_a_pour_is_cut_only_when_allowed(tmp_path):
    body = '(net 1 "A")(net 2 "GND")' + edge(0, 0, 20, 20) + pad("J1", 1, 3, 10) + pad("J2", 1, 17, 10) + zone(2, "F.Cu", [(8, 0.6), (12, 0.6), (12, 19.4), (8, 19.4)])
    p = design(tmp_path, body)
    wire = [{"net": "A", "start": "J1.1", "end": "J2.1"}]
    assert at(p).route_nets(wire, layers=["F.Cu"], pours="avoid", dry_run=True)["failed_count"] == 1
    r = at(p).route_nets(wire, layers=["F.Cu"], dry_run=True)
    assert r["routed_count"] == 1 and r["routed"][0]["cut_pours"] and "fill_zones" in r["note"]
    own = [{"net": "GND", "start": [2, 3], "end": [18, 3]}]
    assert "cut_pours" not in at(p).route_nets(own, layers=["F.Cu"], dry_run=True)["routed"][0]


def test_route_guided_and_diffpair_name_the_obstacle(tmp_path):
    body = '(net 1 "P")(net 2 "N")(net 3 "W")' + edge(0, 0, 20, 20) + pad("J1", 1, 3, 10) + pad("J2", 1, 17, 10) + pad("X9", 3, 10, 10, size="1 18.5")
    p = design(tmp_path, body)
    nt = at(p)
    with pytest.raises(NeutronError, match="X9.1") as e:
        nt.route_guided("P", "J1.1", "J2.1", layers=["F.Cu"])
    assert e.value.data["failed_net"] == "P" and e.value.data["closest_point"] and e.value.data["blocking_obstacles"]
    with pytest.raises(NeutronError, match="X9.1"):
        nt.route_diffpair("P", "N", [[3, 10], [17, 10]])
    assert not sx.find(read(p), "segment")
    nt.route_diffpair("P", "N", [[3, 10], [17, 10]], force=True)
    assert len(sx.find(read(p), "segment")) >= 2


def test_a_batch_sees_what_it_just_placed(tmp_path):
    body = '(net 1 "A")(net 2 "W")' + edge(0, 0, 20, 20) + pad("J1", 1, 3, 10) + pad("J2", 1, 17, 10) + pad("X1", 2, 10, 3, size="1 5")
    p = design(tmp_path, body)
    with at(p).batch() as b:
        b.route_guided("A", "J1.1", "J2.1", layers=["F.Cu"], corridor=[2, 8, 18, 12])
        b.clear_routing("A")
        b.place_footprint("X1", 10, 9.5)
        b.route_guided("A", "J1.1", "J2.1", layers=["F.Cu"])
    from shapely import LineString, box
    assert not any(LineString([board.xy(s, "start"), board.xy(s, "end")]).buffer(0.07).intersects(box(9.5, 7, 10.5, 12)) for s in sx.find(read(p), "segment"))


def test_obstacles_lists_a_region(tmp_path):
    body = '(net 1 "A")(net 2 "B")' + pad("U1", 1, 5, 5) + track(2, 2, 2, 8, 2) + pad("U2", 1, 5, 5, "B.Cu") + keepout("F.Cu", 6, 6, 8, 8, name="ANT") + zone(2, "F.Cu", [(0, 20), (9, 20), (9, 29)])
    nt = at(design(tmp_path, body))
    rows = nt.obstacles("top", [0, 0, 10, 10])["items"]
    assert {(r["kind"], r.get("ref")) for r in rows} == {("pad", "U1.1"), ("track", None), ("keepout", "ANT")}
    assert next(r for r in rows if r["kind"] == "track")["path"] == [[2, 2], [8, 2]]
    assert {r["kind"] for r in nt.obstacles("F.Cu", [10, 10, 0, 0], exclude_nets="A")["items"]} == {"track", "keepout"}
    assert any(r["kind"] == "pour" for r in nt.obstacles("F.Cu")["items"])
    assert nt.obstacles(limit=1)["total"] == 5
    with pytest.raises(NeutronError):
        nt.obstacles("F.Cuu")


def test_path_length_ignores_the_tie_of_doubled_pads(tmp_path):
    """USB-C: A6 and B6 are joined by a stub beside the pair."""
    j = '''(footprint "usb" (at 0 0)(layer "F.Cu")(property "Reference" "J1")
        (pad "A6" smd rect (at 2 2)(size 0.3 0.3)(layers "F.Cu")(net 1))(pad "B6" smd rect (at 2 6)(size 0.3 0.3)(layers "F.Cu")(net 1)))'''
    body = '(net 1 "DP")(net 2 "X")' + j + pad("U1", 1, 12, 2) + pad("U3", 2, 12, 9) + track(1, 2, 2, 12, 2) + track(1, 2, 2, 2, 6)
    nt = at(design(tmp_path, body))
    r = nt.path_length("DP", "J1.A6", "U1.1")
    assert r["length_mm"] == 10 and r["off_path_mm"] == 4 and r["vias"] == 0 and r["layers"] == ["F.Cu"]
    assert nt.path_length(pad_a="J1.B6", pad_b="U1.1")["length_mm"] == 14
    with pytest.raises(NeutronError, match="U3.1 is on X"):
        nt.path_length("DP", "J1.A6", "U3.1")


def test_path_length_says_where_it_stops(tmp_path):
    nt = at(design(tmp_path, '(net 1 "A")' + pad("U1", 1, 2, 2) + pad("U2", 1, 12, 2) + track(1, 2, 2, 7, 2)))
    with pytest.raises(NeutronError, match="5.00 mm short") as e:
        nt.path_length("A", "U1.1", "U2.1")
    assert e.value.data["closest_point"]["at"] == [7, 2]


def test_flipped_parts_are_not_mirrored_pinouts(tmp_path):
    two = '''(footprint "x" (at 10 10)(layer "F.Cu")(property "Reference" "U1")
        (pad "1" smd rect (at -1 -2)(size 0.5 0.5)(layers "F.Cu"))(pad "2" smd rect (at 1 -2)(size 0.5 0.5)(layers "F.Cu")))'''
    p = design(tmp_path, two)
    nt = at(p)
    nt.place_footprint("U1", 10, 10, side="B")
    a, b = nt.pad("U1.1"), nt.pad("U1.2")
    assert (a["x"] - b["x"], a["y"]) in ((-2, 12), (2, 8))  # turned over, seen from the front
    nt.place_footprint("U1", 10, 10, side="F")
    assert sorted((nt.pad(f"U1.{i}")["x"], nt.pad(f"U1.{i}")["y"]) for i in (1, 2)) == [(9, 8), (11, 8)]


# ------------------------------------------------------------------ 6: schematic

@needs_libs
@pytest.mark.parametrize("rot,side", [(0, "right"), (90, "above"), (180, "right"), (270, "above")])
def test_fields_stand_beside_the_part(project, rot, side):
    project.add_symbol("R1", "Device:R", 50 * G, 50 * G, rot=rot, value="10k")
    s = symbol(project._cache.load(project._sheet(None)).ast, "R1")
    (rx, ry), (vx, vy) = (board.xy(prop(s, k), "at") for k in ("Reference", "Value"))
    if side == "right":
        assert rx == vx > 50 * G + 1.016 and vy - ry >= 2
        assert sx.scalar(sx.first(prop(s, "Reference"), "effects"), "justify") == ("left" if rot == 0 else "right")  # KiCad flips it with the part
    else:
        assert ry < 50 * G - 1.016 < 50 * G + 1.016 < vy
        assert sx.first(prop(s, "Reference"), "at")[3] == 90  # undoes the part's own turn


@needs_libs
def test_labels_run_away_from_the_pin(project):
    project.add_symbol("R1", "Device:R", 50 * G, 50 * G)
    project.add_symbol("R2", "Device:R", 80 * G, 50 * G, rot=90)
    project.connect_pin("R1", {"1": "UP", "2": "DOWN"}, label_kind="global")
    project.connect_pin("R2", {"1": "LEFT", "2": "RIGHT"}, label_kind="hier")
    ast = read(project._sheet(None))
    got = {n[1]: (int(sx.first(n, "at")[3]), sx.scalar(sx.first(n, "effects"), "justify")) for t in schematic.LABELS for n in sx.find(ast, t)}
    assert got == {"UP": (90, "left"), "DOWN": (270, "right"), "LEFT": (180, "right"), "RIGHT": (0, "left")}


@needs_libs
def test_a_schematic_script_runs_twice(project):
    def script(x=50):
        project.add_symbol("U1", "Amplifier_Operational:LM358", x * G, 50 * G, value="LM358", fields={"MPN": "X"})
        project.add_symbol("U1", "Amplifier_Operational:LM358", 80 * G, 50 * G, unit=2)
        project.connect_pin("U1", {"1": "OUT", "2": "FB", "3": "IN", "5": "GND", "6": None, "7": "NC"})
        project.add_power("GND", 100 * G, 80 * G)
        project.add_wire([[100 * G, 80 * G], [110 * G, 80 * G]])
        project.add_label("L", 110 * G, 80 * G)
        project.add_global_label("G1", 20 * G, 20 * G, tag="note")
        project.add_block(10 * G, 100 * G, 30 * G, 20 * G, "Power")
        project.add_no_connect(5 * G, 5 * G)
        project.add_sheet("Sub", "sub.kicad_sch", 150 * G, 50 * G, pins=[{"name": "A", "side": "L"}])
    script()
    path = project._sheet("demo.kicad_sch")
    first = path.read_bytes()
    script()
    assert path.read_bytes() == first
    script(55)  # moved: the stubs go along
    ast = read(path)
    assert [len(sx.find(ast, t)) for t in ("symbol", "label", "no_connect", "wire", "sheet", "rectangle")] == [3, 5, 3, 5, 1, 1]
    pose = schematic._pose(symbol(ast, "U1"))
    assert pose[0] == pytest.approx(55 * G)
    project.connect_pin("U1", {"1": None, "7": "OUT2"})  # changed its mind
    ast = read(path)
    assert "OUT" not in [n[1] for n in sx.find(ast, "label")] and "OUT2" in [n[1] for n in sx.find(ast, "label")]
    assert len(sx.find(ast, "no_connect")) == 3
    project.add_global_label("G2", 25 * G, 20 * G, tag="note")
    assert [n[1] for n in sx.find(read(path), "global_label")] == ["G2"]
    project.remove_symbol("U1")
    ast = read(path)
    assert [n[1] for n in sx.find(ast, "label")] == ["L"] and len(sx.find(ast, "no_connect")) == 1


@needs_libs
def test_updating_a_symbol_keeps_the_rest(project):
    project.add_symbol("R1", "Device:R", 50 * G, 50 * G, value="10k", footprint=R0402, fields={"MPN": "A"})
    uid = sx.scalar(symbol(read(project._sheet(None)), "R1"), "uuid")
    r = project.add_symbol("R1", "Device:R", 60 * G, 50 * G)
    assert r["symbols_updated"] == 1 and "already" in r["warnings"][0]
    s = symbol(read(project._sheet(None)), "R1")
    assert [sx.get_property(s, k) for k in ("Value", "Footprint", "MPN")] == ["10k", R0402, "A"] and sx.scalar(s, "uuid") == uid
    with pytest.raises(NeutronError, match="twice"), project.batch() as b:
        b.add_symbol("R9", "Device:R", 10 * G, 10 * G)
        b.add_symbol("R9", "Device:C", 20 * G, 10 * G)


@needs_libs
def test_no_connects_are_never_dropped(project):
    project.add_symbol("U1", "Amplifier_Operational:LM358", 50 * G, 50 * G)
    path = project._sheet(None)
    project.connect_pin("U1", pin="1", net=None)
    assert len(sx.find(read(path), "no_connect")) == 1
    project.connect_pin("U1", ["2", "3"], net="NC")
    assert len(sx.find(read(path), "no_connect")) == 3
    with pytest.raises(NeutronError, match="needs a net"):
        project.connect_pin("U1", pin="1")
    with pytest.raises(NeutronError, match="unit 2"):
        project.connect_pin("U1", {"5": "A"})


@needs_libs
def test_two_nets_are_not_joined_by_their_stubs(project):
    project.add_symbol("R1", "Device:R", 50 * G, 50 * G, rot=90)
    project.add_symbol("R2", "Device:R", 60 * G, 50 * G, rot=90)
    project.connect_pin("R1", {"2": "A"})
    with pytest.raises(NeutronError, match="R1.2"):
        project.connect_pin("R2", {"1": "B"})
    project.connect_pin("R2", {"1": "A"})


@needs_libs
def test_wires_that_meet_are_joined(project):
    project.add_symbol("R1", "Device:R", 50 * G, 50 * G)
    x, y = 50 * G, 50 * G - 3.81
    project.add_wire([[40 * G, y], [60 * G, y]])  # through the pin
    project.add_wire([[45 * G, 30 * G], [45 * G, y]])  # onto the middle of it
    project.add_wire([[42 * G, 30 * G], [42 * G, 60 * G]])  # crosses: not joined
    project.add_label("SIG", 45 * G, 30 * G)
    dots = sorted(board.xy(j, "at") for j in sx.find(read(project._sheet(None)), "junction"))
    assert dots == [pytest.approx((45 * G, y), abs=0.01), pytest.approx((x, y), abs=0.01)]
    if kicli.cli_path():
        assert {"net": "/SIG", "pins": ["R1.1"]} in project.sch_nets()["items"]


def test_board_text_with_a_tag_is_changed(project):
    project.add_board_text("rev A", 5, 5, tag="rev")
    project.add_board_text("rev B", 6, 5, tag="rev")
    project.add_text("note", 9, 9)
    project.add_text("note", 9, 9)
    assert [t[1] for t in sx.find(project._board(), "gr_text")] == ["rev B", "note"]
    project.add_text("back", 5, 9, layer="B.SilkS")
    assert "mirror" in sx.first(sx.first(sx.find(project._board(), "gr_text")[-1], "effects"), "justify")


def test_copper_drawn_twice_is_there_once(project):
    for _ in range(2):
        project.add_zone("GND", "F.Cu", RECT)
        project.route_track("GND", [[1, 1], [5, 1]])
        project.add_via("GND", 5, 1)
    ast = project._board()
    assert [len(sx.find(ast, t)) for t in ("zone", "segment", "via")] == [1, 1, 1]


# ------------------------------------------------------------------ 7: silkscreen

def part(ref, x, y, w=1.0, h=0.5):
    return f'''(footprint "c" (at {x} {y})(layer "F.Cu")
        (property "Reference" "{ref}" (at 0 0 0)(layer "F.SilkS")(effects (font (size 1 1)(thickness 0.15))))
        (pad "1" smd rect (at {-w / 2} 0)(size 0.5 {h})(layers "F.Cu" "F.Mask"))(pad "2" smd rect (at {w / 2} 0)(size 0.5 {h})(layers "F.Cu" "F.Mask")))'''


def label(ast, ref):
    fp = next(f for f in sx.find(ast, "footprint") if sx.get_property(f, "Reference") == ref)
    p, (fx, fy) = prop(fp, "Reference"), board.xy(fp, "at")
    return sx.scalar(p, "layer"), fx + board.xy(p, "at")[0], fy + board.xy(p, "at")[1]


def test_labels_stay_with_their_part(tmp_path):
    spots = {f"R{i}{j}": (6 + 2.2 * i, 6 + 1.6 * j) for i in range(5) for j in range(5)}
    p = design(tmp_path, edge(0, 0, 25, 25) + "".join(part(r, *xy) for r, xy in spots.items()))
    r = at(p).tidy_silkscreen(overflow_to_fab=True)
    ast, moved = read(p), r["silkscreen"]["moved_to_fab"]
    assert moved and r["silk_to_fab"] == len(moved) < len(spots)
    for ref in spots:
        layer, x, y = label(ast, ref)
        assert layer == ("F.Fab" if ref in moved else "F.SilkS")
        near = min(spots, key=lambda q: math.dist(spots[q], (x, y)) if layer == "F.SilkS" else (q != ref))
        assert near == ref
    once = Path(p).read_bytes()
    at(p).tidy_silkscreen(overflow_to_fab=True)
    assert Path(p).read_bytes() == once


def test_without_overflow_labels_are_named_not_moved(tmp_path):
    spots = {f"R{i}{j}": (6 + 2.2 * i, 6 + 1.6 * j) for i in range(5) for j in range(5)}
    p = design(tmp_path, edge(0, 0, 25, 25) + "".join(part(r, *xy) for r, xy in spots.items()))
    r = at(p).tidy_silkscreen()
    ast = read(p)
    assert r["silkscreen"].get("kept") and "moved_to_fab" not in r["silkscreen"]
    assert all(label(ast, ref)[0] == "F.SilkS" for ref in spots)
    assert all(label(ast, ref)[1:] == spots[ref] for ref in r["silkscreen"]["kept"])


def test_hidden_labels_stay_hidden(tmp_path):
    p = design(tmp_path, edge(0, 0, 25, 25) + part("R1", 10, 10).replace("(effects", "(hide yes)(effects"))
    at(p).tidy_silkscreen()
    assert sx.scalar(prop(sx.first(read(p), "footprint"), "Reference"), "hide") == "yes"
    at(p).tidy_silkscreen(refs="R1")
    assert sx.scalar(prop(sx.first(read(p), "footprint"), "Reference"), "hide") is None


# ------------------------------------------------------------------ 8: net ties, discovery

@needs_libs
def test_a_kelvin_tap_in_one_call(project):
    nt = project
    nt.add_symbol("RS1", "Device:R", 60 * G, 60 * G, value="1m", footprint=R2512)
    nt.add_symbol("R1", "Device:R", 90 * G, 60 * G, value="10R", footprint=R0402)
    nt.connect_pin("RS1", {"1": "VIN", "2": "VOUT"})
    nt.connect_pin("R1", {"1": "SENSE", "2": "VOUT"})
    nt.set_outline(40, 30, x0=20, y0=20)
    nt.sync_to_pcb()
    nt.place_footprint("RS1", 40, 35)
    nt.place_footprint("R1", 40, 28)
    r = nt.add_net_tie(["VIN", "SENSE"], "RS1.1")
    assert r["ref"] == "NT1" and {p["net"].lstrip("/") for p in r["pads"].values()} == {"VIN", "SENSE"}
    near, far = (math.dist(r["pads"][f"NT1.{i}"]["at"], [nt.pad("RS1.1")[k] for k in "xy"]) for i in (1, 2))
    assert near < far and near < 3
    files = [p.read_bytes() for p in (nt._sheet(None), nt._pcb_path())]
    assert nt.add_net_tie(["VIN", "SENSE"], "RS1.1")["ref"] == "NT1"
    assert [p.read_bytes() for p in (nt._sheet(None), nt._pcb_path())] == files
    for net, a, b in ((r["pads"]["NT1.1"]["net"], "RS1.1", "NT1.1"), (r["pads"]["NT1.2"]["net"], "NT1.2", "R1.1"), (nt.pad("R1.2")["net"], "R1.2", "RS1.2")):
        nt.route_guided(net, a, b)
    types, d = drc_types(nt, parity=True)
    assert not {k for k in types if "silk" not in k and k != "track_dangling"} and not d["unconnected_count"] and not d["schematic_parity_count"], d
    nets = {row["net"].lstrip("/"): row["pins"] for row in nt.sch_nets()["items"]}
    assert "NT1.1" in nets["VIN"] and "NT1.2" in nets["SENSE"]
    star = nt.add_net_tie(["VOUT", "AGND", "PGND"], [30, 45], ref="NT9", size_mm=2.0)
    assert star["footprint"].endswith("NetTie-3_SMD_Pad2.0mm") and len(star["pads"]) == 3
    with pytest.raises(NeutronError):
        nt.add_net_tie(["VIN"], [1, 1])


@needs_libs
def test_a_net_tie_that_fails_leaves_no_trace(project):
    nt = project
    nt.add_symbol("R1", "Device:R", 60 * G, 60 * G, footprint=R0402)
    nt.connect_pin("R1", {"1": "A", "2": "B"})
    nt.set_outline(20, 20, x0=20, y0=20)
    nt.sync_to_pcb()
    nt.place_footprint("R1", 30, 30)
    before = [p.read_bytes() for p in (nt._sheet(None), nt._pcb_path())]
    with pytest.raises(NeutronError, match="not on"):
        nt.add_net_tie(["B", "C"], "R1.1")
    assert [p.read_bytes() for p in (nt._sheet(None), nt._pcb_path())] == before


@pytest.mark.parametrize("query,call", [
    ("fill zones", "nt.fill_zones("), ("obstacles", "nt.obstacles("), ("path length between two pads", "nt.path_length("), ("star ground", "nt.add_net_tie("),
    ("add net tie", "nt.add_net_tie("), ("length match", "nt.length_match("), ("autoroute nets", "nt.route_nets("), ("tidy silkscreen", "nt.tidy_silkscreen("),
])
def test_new_calls_are_found_at_once(tmp_path, query, call):
    lib = recipes.Library(safety.ProjectCache(tmp_path))
    planner.plan(lib, "warm up")
    best = min(_timed(lambda: planner.plan(lib, query)) for _ in range(5))
    assert planner.plan(lib, query).startswith(call) and best < 0.001
    text = at(tmp_path).help(call[3:-1])
    assert re.match(rf"(nt\.)?{call[3:-1]}\(.*\)", text.splitlines()[0]), text


def _timed(fn):
    t = time.perf_counter()
    fn()
    return time.perf_counter() - t
