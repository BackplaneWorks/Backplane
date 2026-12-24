"""Board formats, and copper rules read from the project."""
import json

from conftest import RECT, at, design, pad, read, track, zone

from neutron import sexpr as sx
from neutron.runtime import Runtime


def modern(ref, x, y, turn, net="A"):
    """A footprint as KiCad 10.99 writes it."""
    return f'''(footprint "custom" (layer "F.Cu") (transform (translate {x} {y}) (rotate {turn}) (scale 1 1))
        (property "Reference" "{ref}") (property "Value" "")
        (pad "1" smd rect (at 1 0 {turn}) (size 0.5 0.5) (layers "F.Cu") (net "{net}")))'''


def test_a_transform_places_a_footprint(tmp_path):
    p = design(tmp_path, modern("U1", 10, 20, 90), version=20261101)
    nt = at(p)
    assert nt.pose("U1") == {"ref": "U1", "x": 10, "y": 20, "rot": 90, "side": "F"}
    assert (nt.pad("U1.1")["x"], nt.pad("U1.1")["y"]) == (10, 19)
    nt.place_footprint("U1", 12, 20)
    fp = sx.first(read(p), "footprint")
    assert sx.first(fp, "at") is None
    place = sx.first(fp, "transform")
    assert [float(v) for v in sx.first(place, "translate")[1:]] == [12, 20]
    assert float(sx.first(place, "rotate")[1]) == 90 and sx.first(place, "scale")
    assert at(p).pose("U1")["x"] == 12


def test_an_older_board_keeps_its_at(tmp_path):
    p = design(tmp_path, '(net 0 "")(net 1 "A")' + pad("U1", 1, 10, 20))
    at(p).place_footprint("U1", 12, 20)
    fp = sx.first(read(p), "footprint")
    assert sx.first(fp, "transform") is None and [float(v) for v in sx.first(fp, "at")[1:3]] == [12, 20]


def test_teardrops_keep_the_projects_clearance(tmp_path):
    body = '(net 0 "")(net 1 "A")(net 2 "B")' + pad("U1", 1, 0, 0, size="1.6 1.6") + track(1, 0, 0, 5, 0) + track(2, 0.6, 1.1, 5, 1.1)
    p = design(tmp_path, body)
    added = []
    for clearance in (0.15, 0.6):
        (tmp_path / "design.kicad_pro").write_text(json.dumps({"net_settings": {"classes": [{"name": "Default", "clearance": clearance}]}}))
        added.append(at(p).add_teardrops()["teardrops_added"])
    assert added == [1, 0]


def test_small_silkscreen_keeps_the_projects_minimum(tmp_path):
    (tmp_path / "design.kicad_pro").write_text(json.dumps({"board": {"design_settings": {"rules": {"min_text_height": 0.8}}}}))
    fp = pad("R1", 1, 5, 5).replace('(property "Reference" "R1")', '(property "Reference" "R1" (at 0 0 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))')
    p = design(tmp_path, '(net 0 "")(net 1 "A")' + fp)
    at(p).tidy_silkscreen()
    prop = next(c for c in sx.find(sx.first(read(p), "footprint"), "property") if c[1] == "Reference")
    size = sx.first(sx.first(sx.first(prop, "effects"), "font"), "size")
    assert float(size[1]) >= 0.8


def test_a_stale_pour_is_reported(tmp_path):
    design(tmp_path, '(net 0 "")(net 1 "GND")(net 2 "A")' + zone(1, "F.Cu", RECT))
    (tmp_path / "design.kicad_pro").write_text("{}")
    w = Runtime(tmp_path)
    r = w.execute("nt.route_track('A', [[1, 1], [4, 1]])")[0]
    assert r["ok"], r
    changed = r["changed"]
    assert "refill" in changed["design.kicad_pcb"]["fills"]
    changed = w.execute("nt.add_text('hello', 5, 5)")[0]["changed"]
    assert "fills" not in changed["design.kicad_pcb"]
