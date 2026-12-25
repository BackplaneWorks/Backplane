#!/usr/bin/env python3
"""rail_shots_post.py's rule B1 on a made-up run in which a viewer page opens empty (needs Pillow): python3 test/viewers/rail_shots_post_test.py"""
import pathlib, sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import rail_shots_post as P  # noqa: E402

fails = 0


def expect(what, got, want):
    global fails
    print(("PASS " if got == want else "FAIL ") + what + ("" if got == want else f" (got {got!r}, want {want!r})")); fails += got != want


def press_open(page, label, viewer):
    """What B1 says of a press on `label`'s rail row that opened `page` with nothing to show."""
    mark, tag = f"b1:press-open:{page}", f"b1-press-open-{page}"
    rail = lambda lit: {"lit": lit, "entries": [label], "disabled": []}
    parsed = {
        "rail_metric_seen": True, "presses": {mark: [{"id": f"rail:{label}", "found": True, "seq": 2}]},
        "mark_before_rail": {mark: rail([])}, "rail_events": [(3, rail([label]))],
        "settled_tags": {tag: {"settled": True, "state": "empty", "seq": 4, "settle_seq": 4, "viewer": {"open": page, **viewer}}},
    }
    return P.evaluate_b1_kind("project", parsed, {page: {"state": "enabled"}})["entries"][page]["checks"]["press_open"]


expect("a page empty with its own words counts as opened", press_open("mech", "Mech", {"empty_text": "No model yet"}), True)
expect("the 3D page's words may be its solid note", press_open("3d", "3D", {"solid_note": "No board to build"}), True)
expect("a page empty without a word does not", press_open("mech", "Mech", {"empty_text": ""}), False)
sys.exit(1 if fails else 0)
