"""Places beside pads, the view round a part, and what the guide and the planner say about them."""
import re

import pytest
from conftest import at, design, needs_cli, track

from neutron import board, libraries, place, planner, safety, sexpr as sx

EDGE = '(gr_rect (start 0 0)(end 30 20)(layer "Edge.Cuts")(stroke (width 0.1)))'


def chip(ref, x, y, nets, layer="F.Cu", pitch=1.27):
    """A row of pads on `nets`, with a courtyard."""
    w = pitch * len(nets) / 2 + 0.3
    side = layer[0]
    pads = "".join(f'(pad "{i + 1}" smd roundrect (at {round((i - (len(nets) - 1) / 2) * pitch, 3)} 0)(size 0.6 1)(layers "{layer}")(roundrect_rratio 0.25)(net {n}))' for i, n in enumerate(nets))
    return f'''(footprint "custom:{ref}" (layer "{layer}")(at {x} {y})(property "Reference" "{ref}" (at 0 -2)(layer "{side}.SilkS"))
        (fp_rect (start {-w} -0.9)(end {w} 0.9)(layer "{side}.CrtYd")(stroke (width 0.05))){pads})'''


NETS = '(net 0 "")(net 1 "VCC")(net 2 "GND")(net 3 "SIG")'


def make(tmp_path, body):
    return at(design(tmp_path, NETS + EDGE + body))


def overlaps(nt):
    fps = sx.find(nt._board(), "footprint")
    yards = [(f, place.courtyard(f)) for f in fps]
    return [(sx.get_property(a, "Reference"), sx.get_property(b, "Reference")) for i, (a, p) in enumerate(yards) for b, q in yards[i + 1:]
            if sx.scalar(a, "layer") == sx.scalar(b, "layer") and p.intersection(q).area > 1e-3]


def test_parts_go_beside_their_pads_and_not_over_each_other(tmp_path):
    nt = make(tmp_path, chip("U1", 15, 10, [1, 3, 1, 2]) + chip("C1", 50, 5, [1, 2]) + chip("C2", 55, 5, [1, 2]))
    r = nt.place_near({"c1": "U1.1", "C2": "U1.3"}, reach=4)
    assert "failed" not in r and {p["ref"] for p in r["placed"]} == {"C1", "C2"}
    assert all(p["mm_to_pad"] <= 4 and p["side"] == "F" for p in r["placed"]) and not overlaps(nt)
    for p in r["placed"]:
        lead = nt.pad(p["ref"] + ".1")
        host = nt.pad(p["pad"])
        assert ((lead["x"] - host["x"]) ** 2 + (lead["y"] - host["y"]) ** 2) ** .5 == pytest.approx(p["mm_to_pad"], abs=2e-3)


def test_the_other_side_is_free_under_the_pad(tmp_path):
    nt = make(tmp_path, chip("U1", 15, 10, [1, 3, 2]) + chip("C1", 50, 5, [1, 2]))
    r = nt.place_near({"C1": "U1.1"}, side="bottom")
    assert r["placed"][0]["mm_to_pad"] < 0.06 and nt.pose("C1")["side"] == "B"


def test_a_part_that_does_not_fit_is_named_with_its_blockers_and_left_alone(tmp_path):
    nt = make(tmp_path, chip("U1", 15, 10, [1, 2]) + chip("C1", 50, 5, [1, 2]) + chip("C2", 60, 5, [1, 2]))
    r = nt.place_near({"C1": "U1.1"}, reach=1)
    assert not r["placed"] and r["failed"][0]["ref"] == "C1" and r["failed"][0]["courtyards_near"] == ["U1"]
    assert nt.pose("C1")["x"] == 50


def test_a_dry_run_and_wrong_requests_change_nothing(tmp_path):
    nt = make(tmp_path, chip("U1", 15, 10, [1, 3]) + chip("C1", 50, 5, [1, 2]) + chip("C2", 55, 5, [1, 2]))
    assert nt.place_near({"C1": "U1.1"}, reach=4, dry_run=True)["placed"] and nt.pose("C1")["x"] == 50
    for bad, why in (({"C1": "U1.2"}, "no pad on SIG"), ({"C1": "U1.1", "C2": "C1.1"}, "same call"), ({}, "dict of part")):
        with pytest.raises(Exception, match=why):
            nt.place_near(bad)


def test_around_tells_what_the_file_would(tmp_path):
    nt = make(tmp_path, chip("U1", 15, 10, [1, 3]) + chip("C1", 5, 5, [1, 2], "B.Cu") + track(3, 15.6, 10, 15.6, 14) + '(via (at 15.6 14)(size 0.6)(drill 0.3)(layers "F.Cu" "B.Cu")(net 3))')
    r = nt.around("U1", reach=5)
    assert [p["ref"] for p in r["parts"]] == ["U1"] and r["parts"][0]["pads"]["1"][4] == "VCC" and r["board"] == [0, 0, 30, 20]
    assert r["tracks"] == {"SIG F.Cu 0.15": [[[15.6, 10], [15.6, 14]]]} and r["vias"] == [[15.6, 14, 0.6, "SIG"]]
    assert {p["ref"] for p in nt.around([0, 0, 30, 20])["parts"]} == {"U1", "C1"}


def test_a_rounded_pad_has_round_corners():
    fp = sx.parse(chip("U1", 0, 0, [1]))
    s = board.pad_shape(fp, sx.find(fp, "pad")[0])
    assert s.bounds == pytest.approx((-.3, -.5, .3, .5)) and s.area == pytest.approx(.6 - (4 - 3.14159) * .15**2, abs=1e-3)


def test_a_label_far_from_its_part_is_mentioned(tmp_path):
    nt = make(tmp_path, chip("U1", 15, 10, [1, 3]))
    nt.place_footprint("U1", 15, 10, ref_at=[0, -2])
    assert not nt._notes
    assert "ref_at is" in str(nt.place_footprint("U1", 15, 10, ref_at=[15, 8])) + str(nt._notes)


def test_the_planner_offers_the_search_and_an_example(nt):
    for q in ("place decoupling capacitor near pin", "put a part next to a pad", "find a free spot for a capacitor"):
        assert "nt.place_near(" in "\n".join(planner.plan(nt._lib, q).splitlines()[:4]), q
    assert "nt.around(" in planner.plan(nt._lib, "what is around a pin")
    assert "e.g. nt.place_near(" in planner.plan(nt._lib, "place_near") and "e.g." in nt.help("route_track")


def test_every_call_the_guide_and_the_examples_name_exists(nt):
    from neutron.ops import PCB_OPS, SCH_OPS
    from neutron.sdk import PRIMS
    text = planner.plan(nt._lib, "guide") + "\n".join(planner.EXAMPLES.values())
    assert text.startswith("# Working with Neutron") and nt.help("guide") in text
    names = set(re.findall(r"\b(?:nt|b)\.(\w+)\(", text)) - {"fanout"}  # the example of a saved function
    assert names and not names - {*PRIMS, *PCB_OPS, *SCH_OPS}
    assert set(planner.EXAMPLES) <= {*PRIMS, *PCB_OPS, *SCH_OPS}


def test_the_library_index_is_written_during_a_script(worker, tmp_path, monkeypatch):
    lib = tmp_path.parent / f"{tmp_path.name}-sys"
    (lib / "A.pretty").mkdir(parents=True)
    (lib / "A.pretty" / "R_One.kicad_mod").write_text('(footprint "R_One")')
    monkeypatch.setattr(libraries, "find_system_dirs", lambda: (None, lib))
    r, _ = worker.execute("nt.search_footprints('R_One')")
    assert r["ok"] and "R_One" in str(r["result"]) and "changed" not in r, r
    assert not safety._OPEN


@needs_cli
def test_zones_are_filled_by_the_kicad_at_hand(project):
    from neutron import kicli
    project.set_outline(20, 20, x0=0, y0=0)
    project.add_via("GND", 10, 10)
    project.add_zone("GND", "F.Cu", [[1, 1], [19, 1], [19, 19], [1, 19]])
    r = project.fill_zones()
    assert r["filled"] == 1 and "fallback_because" not in r if kicli.cli_major() >= 10 else r["filled"] == 1
