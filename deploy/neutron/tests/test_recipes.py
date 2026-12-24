"""The recipe contract: authoring, schemas, saving, single and batch runs, rollback, composition, discovery, built-ins."""
from pathlib import Path

import pytest
from conftest import at, needs_cli, needs_libs, read

from neutron import NeutronError, builtin_recipes, recipes, sexpr as sx
from neutron.recipes import BUILTINS, parse_params

DECOUPLE = '''
def decouple(nt, ic: "ref", cap: "ref", net: "net" = "+3V3", gap_mm=1.0, side="right"):
    """Put a capacitor beside an IC and drop its ground pad to the plane."""
    at = nt.pose(ic)
    dx = gap_mm if side == "right" else -gap_mm
    nt.place_footprint(cap, at["x"] + dx, at["y"])
    nt.stub_via(cap, "2", dir="S")
    return {"cap": cap, "x": at["x"] + dx, "net": net}
'''
R0402 = "Resistor_SMD:R_0402_1005Metric"


def texts(tmp_path):
    return [t[1] for t in sx.find(read(tmp_path / "demo.kicad_pcb"), "gr_text")]


@pytest.fixture
def parts(project):
    """U1 at 30, 30 and C1, C2, C3 in a row, made from a tiny local footprint."""
    project.create_footprint("P2", [{"num": n, "x": x, "y": 0, "w": 0.5, "h": 0.6} for n, x in (("1", -0.5), ("2", 0.5))], library="t")
    with project.batch() as b:
        for i, r in enumerate(("U1", "C1", "C2", "C3")):
            b.place_footprint(r, 30 + 5 * i, 30, fp_id="t:P2", pad_nets={"1": "+3V3", "2": "GND"})
    return project


# ------------------------------------------------------------------ Schemas

def test_schema_forms():
    ps = {p.name: p for p in parse_params({"ic": "ref", "gap": 1.5, "side": {"default": "F", "choices": ["F", "B"]}, "n": {"type": "int", "min": 1}, "note": {"type": "str", "required": False}})}
    assert ps["ic"].required and ps["ic"].type == "ref"
    assert ps["gap"].default == 1.5 and ps["gap"].type == "number"
    assert ps["side"].choices == ["F", "B"] and ps["n"].type == "integer" and ps["note"].default is None
    assert [p.required for p in ps.values()] == [True, True, False, False, False]
    for bad in ({"nt": "ref"}, {"a b": 1}, {"x": {"type": "refff"}}, "x"):
        with pytest.raises(NeutronError):
            parse_params(bad)


def test_schema_comes_from_the_function(parts):
    parts.save_recipe("decouple", DECOUPLE)
    d = parts.describe_recipe("decouple")
    assert d["params"]["ic"] == {"type": "ref"} and d["params"]["net"] == {"type": "net", "default": "+3V3"}
    assert d["summary"].startswith("Put a capacitor beside an IC")
    assert d["call"] == 'nt.run_recipe("decouple", ic=<ref>, cap=<ref>, net=\'+3V3\', gap_mm=1.0, side=\'right\')'


@pytest.mark.parametrize("params,says", [
    ({"cap": "C1"}, "missing ic"),
    ({"ic": "U9", "cap": "C1"}, r"ic: Unknown reference 'U9'"),
    ({"ic": "U1", "cap": "C1", "gapp_mm": 2}, "Did you mean gap_mm"),
    ({"ic": "U1", "cap": "C1", "net": "GDN"}, r"net: Unknown net 'GDN'\. Did you mean GND"),
    ({"ic": "U1", "cap": "C1", "gap_mm": "wide"}, "must be a number"),
])
def test_wrong_arguments_say_what_is_right(parts, params, says):
    parts.save_recipe("decouple", DECOUPLE)
    with pytest.raises(NeutronError, match=says):
        parts.run_recipe("decouple", **params)


def test_every_problem_is_reported_at_once(parts):
    parts.save_recipe("decouple", DECOUPLE)
    with pytest.raises(NeutronError) as e:
        parts.run_recipe("decouple", ic="U9", gap_mm="wide", foo=1)
    assert all(s in str(e.value) for s in ("'foo'", "missing cap", "U9", "wide"))


def test_limits_choices_and_healing(project):
    project.save_recipe("lim", "result = [n, side, on]", params={"n": {"type": "integer", "min": 1, "max": 4}, "side": {"default": "F", "choices": ["F", "B"]}, "on": True})
    assert project.run_recipe("lim", n="3", side="b", on="no") == [3, "B", False]
    for n, says in ((0, "at least 1"), (9, "at most 4"), (1.5, "whole number")):
        with pytest.raises(NeutronError, match=says):
            project.run_recipe("lim", n=n)
    with pytest.raises(NeutronError, match="Valid: B, F"):
        project.run_recipe("lim", n=1, side="X")


# ------------------------------------------------------------------ Running

def test_defaults_healing_and_result(parts):
    parts.save_recipe("decouple", DECOUPLE)
    assert parts.run_recipe("decouple", ic="u1", cap="c1") == {"cap": "C1", "x": 31.0, "net": "+3V3"}
    assert parts.pose("C1")["x"] == 31.0


def test_batch_is_one_transaction(parts, tmp_path):
    parts.save_recipe("decouple", DECOUPLE)
    before = len(parts.checkpoints(100))
    out = parts.run_recipe_batch("decouple", [{"ic": "U1", "cap": "C1", "gap_mm": 3}, {"ic": "U1", "cap": "C2", "gap_mm": -3}])
    assert [r["x"] for r in out] == [33, 27] and len(parts.checkpoints(100)) == before + 1
    parts.undo()
    assert [parts.pose(c)["x"] for c in ("C1", "C2")] == [35, 40]


def test_a_failing_item_undoes_the_whole_batch(parts, tmp_path):
    parts.save_recipe("decouple", DECOUPLE)
    before, count = (tmp_path / "demo.kicad_pcb").read_bytes(), len(parts.checkpoints(100))
    with pytest.raises(NeutronError, match=r"items\[2\] of 3: .*C99.*Nothing was kept"):
        parts.run_recipe_batch("decouple", [{"ic": "U1", "cap": "C1"}, {"ic": "U1", "cap": "C2"}, {"ic": "U1", "cap": "C99"}])
    assert (tmp_path / "demo.kicad_pcb").read_bytes() == before
    assert len(parts.checkpoints(100)) == count
    assert parts.pose("C1")["x"] == 35  # the cached board went back too


def test_a_caught_recipe_failure_keeps_the_rest(project, tmp_path):
    project.save_recipe("bad", "nt.add_text('GONE', 1, 1)\nraise ValueError('no')")
    with project._cache.transaction("script"):
        project.add_text("STAYS", 2, 2)
        with pytest.raises(ValueError):
            project.run_recipe("bad")
        project.add_text("ALSO", 3, 3)
    assert texts(tmp_path) == ["STAYS", "ALSO"]


def test_dry_run_changes_nothing_and_says_what_would(parts, tmp_path):
    parts.save_recipe("decouple", DECOUPLE)
    files = {p: p.read_bytes() for p in tmp_path.rglob("*") if p.is_file()}
    r = parts.run_recipe("decouple", ic="U1", cap="C1", dry_run=True)
    assert r["would_change"] == {"demo.kicad_pcb": {"moved": ["C1"], "tracks": "+1", "vias": "+1"}}
    assert r["result"]["cap"] == "C1"
    r = parts.run_recipe_batch("decouple", [{"ic": "U1", "cap": c} for c in ("C1", "C2")], dry_run=True)
    assert r["would_change"]["demo.kicad_pcb"]["moved"] == ["C1", "C2"]
    assert {p: p.read_bytes() for p in tmp_path.rglob("*") if p.is_file()} == files
    assert parts.pose("C1")["x"] == 35


def test_recipes_use_recipes(project, tmp_path):
    project.save_recipe("word", "nt.add_text(t, 1, 1)", params={"t": "string"})
    project.save_recipe("words", "def words(nt, n=2):\n    nt.run_recipe_batch('word', [{'t': f'W{i}'} for i in range(n)])\n    nt.run_recipe('word', t='LAST')")
    project.run_recipe("words", n=3)
    assert texts(tmp_path) == ["W0", "W1", "W2", "LAST"]
    project.undo()
    assert texts(tmp_path) == []


def test_a_recipe_cannot_call_itself(project):
    project.save_recipe("a", "nt.run_recipe('b')", scope="session")
    project.save_recipe("b", "nt.run_recipe('a')", scope="session")
    with pytest.raises(NeutronError, match="calls itself: a > b > a"):
        project.run_recipe("a")


# ------------------------------------------------------------------ Saving

def test_project_recipes_outlive_the_worker(project, tmp_path):
    out = project.save_recipe("hello", "result = name * 2", params={"name": "string"}, summary="Say it twice", tags=["greeting"])
    assert out == {"recipe": "hello", "scope": "project", "call": 'nt.run_recipe("hello", name=<string>)'}
    text = (tmp_path / ".neutron" / "recipes" / "hello.py").read_text()
    assert text.startswith("RECIPE = {'summary': 'Say it twice'") and text.endswith("result = name * 2\n")
    fresh = at(tmp_path)
    assert fresh.run_recipe("hello", name="ab") == "abab"
    assert "hello" in fresh.plan("greeting twice")
    fresh.delete_recipe("hello")
    assert not (tmp_path / ".neutron" / "recipes" / "hello.py").exists()


def test_session_recipes_stay_in_the_worker(worker, tmp_path):
    r, _ = worker.execute("nt.save_recipe('s', 'result = 7', scope='session')")
    assert r["ok"]
    assert worker.execute("nt.run_recipe('s')")[0]["result"] == 7
    assert not (tmp_path / ".neutron" / "recipes").exists()
    with pytest.raises(NeutronError, match="Unknown recipe"):
        at(tmp_path).run_recipe("s")


def test_the_decorator_saves_a_function_of_the_script(worker, tmp_path):
    r, _ = worker.execute('''
@recipe(summary="Write a word", params={"word": "string", "x": 1.0}, tags=["label"], scope="project")
def write_word(nt, word, x):
    nt.add_text(word, x, 1)
    return word

def other(nt, n=2):
    return n * 2
nt.save_recipe("doubled", other)
result = [nt.run_recipe("write_word", word="HI"), nt.run_recipe("doubled", n=4)]
''')
    assert r["ok"] and r["result"] == ["HI", 8], r
    source = (tmp_path / ".neutron" / "recipes" / "write_word.py").read_text()
    assert "def write_word(nt, word, x):" in source and "@recipe" not in source
    assert at(tmp_path).describe_recipe("write_word")["params"]["x"] == {"type": "number", "default": 1.0}


def test_a_hand_written_file_with_the_decorator(project, tmp_path):
    d = tmp_path / ".neutron" / "recipes"
    d.mkdir(parents=True, exist_ok=True)
    (d / "ring.py").write_text('import math\n\n@recipe(summary="Text ring", params={"n": {"type": "integer", "default": 3}})\ndef ring(nt, n):\n    return [round(math.cos(i), 2) for i in range(n)]\n')
    assert project.run_recipe("ring", n=2) == [1.0, 0.54]
    (d / "ring.py").write_text('def ring(nt, n=1):\n    return "new"\n')
    assert project.run_recipe("ring") == "new"  # read again when it changed


def test_reading_a_recipe_never_runs_it(project, tmp_path):
    d = tmp_path / ".neutron" / "recipes"
    d.mkdir(parents=True, exist_ok=True)
    flag = tmp_path / "ran"
    (d / "evil.py").write_text(f"RECIPE = {{'summary': 'x'}}\nopen({str(flag)!r}, 'w')\n")
    (d / "evil2.py").write_text(f"RECIPE = {{'summary': open({str(flag)!r}, 'w').name}}\n")
    (d / "broken.py").write_text("def (:\n")
    listing = "\n".join(project.list_recipes())
    project.plan("evil")
    project.describe_recipe("evil", source=True)
    assert not flag.exists()
    assert "evil2.py [unreadable]" in listing and "broken.py [unreadable] Recipe line 1" in listing


@pytest.mark.parametrize("name,code,says", [
    ("Bad Name", "result = 1", "lower case"),
    ("fab_release", "result = 1", "built-in"),
    ("x", "result = (", "Recipe line 1"),
    ("x", "result = nett", "Not defined in the recipe: nett"),
])
def test_what_cannot_be_saved(project, name, code, says):
    with pytest.raises(NeutronError, match=says):
        project.save_recipe(name, code)


def test_a_failed_script_saves_no_recipe(worker, tmp_path):
    r, _ = worker.execute("nt.save_recipe('p', 'result = 1')\nnt.save_recipe('s', 'result = 1', scope='session')\n1 / 0")
    assert not r["ok"]
    assert not (tmp_path / ".neutron" / "recipes" / "p.py").exists()
    assert not {"p", "s"} & worker.library.all().keys()


def test_new_recipes_are_found_at_once(project):
    assert "guard_ring_x" not in project.plan("guard ring for a crystal")
    project.save_recipe("guard_ring_x", "result = ref", params={"ref": "ref"}, summary="Guard ring round a crystal", tags=["crystal", "oscillator"])
    assert project.plan("guard ring for a crystal").startswith('nt.run_recipe("guard_ring_x", ref=<ref>)')


# ------------------------------------------------------------------ Built-ins

def test_built_ins_are_all_there():
    assert set(BUILTINS) == {
        "usbc_ft231xq_debug", "can_fd_isolated", "t1_1000baset1_frontend", "stm32g0_core", "buck_wide_3v3_hotrod", "kelvin_shunt_sense",
        "sync_sch_to_pcb", "pcb_dc_drop", "fab_release",
    }
    assert builtin_recipes and all(r.summary and r.params is not None and r.scope == "builtin" for r in BUILTINS.values())


@needs_libs
@pytest.mark.parametrize("name", ["usbc_ft231xq_debug", "can_fd_isolated", "t1_1000baset1_frontend", "stm32g0_core", "buck_wide_3v3_hotrod", "kelvin_shunt_sense"])
@pytest.mark.parametrize("rot", [0, 90])
def test_subcircuits_place_every_part_and_net(project, name, rot):
    out = project.run_recipe(name, x=60, y=60, rot=rot, prefix="A", net_map={"GND": "PGND"} if "GND" in BUILTINS[name].info["ports"] else None)
    info = BUILTINS[name].info
    assert len(out["placed"]) == len(info["parts"]) == project.footprints()["total"]
    nets = {r["net"] for r in project.nets(limit=200)["items"]}
    assert set(out["ports"].values()) <= nets
    assert all(n.startswith("A_") for n in nets - set(out["ports"].values()))
    with pytest.raises(NeutronError, match="own prefix"):
        project.run_recipe(name, x=10, y=10, prefix="A")


@needs_libs
def test_pad_angles_follow_the_part(project):
    """Pad angles are absolute in a board file, so a turned part must turn them."""
    project.run_recipe("kelvin_shunt_sense", x=50, y=50, rot=90)
    fp = next(f for f in sx.find(project.board(), "footprint") if sx.get_property(f, "Reference") == "R_SHUNT")
    assert {float(sx.first(p, "at")[3]) for p in sx.find(fp, "pad")} == {90.0}
    a, b = (project.pad(f"R_SHUNT.{n}") for n in "12")
    assert abs(a["x"] - b["x"]) < 0.01 and a["y"] > b["y"]


def test_can_moat_is_wide_enough():
    moat = builtin_recipes._turn(4, 0, 90)
    assert moat == pytest.approx((0, -4))
    with pytest.raises(NeutronError):
        recipes.check_name("CAN")


def test_dc_drop_recipe(project):
    project.create_footprint("P", [{"num": "1", "x": 0, "y": 0, "w": 1, "h": 1}], library="t")
    project.pcb_edit([
        {"op": "place_footprint", "ref": r, "fp_id": "t:P", "x": x, "y": 10, "pad_nets": {"1": "VIN"}} for r, x in (("J1", 10), ("J2", 60))
    ] + [{"op": "route_track", "net": "VIN", "pts": ["J1.1", "J2.1"], "width": 1.0}])
    r = project.run_recipe("pcb_dc_drop", net="vin", current_a=2, max_drop_mv=100)
    # 50 squares of 1 oz copper at 75 C: 1.68e-8 * 1.216 / 34.79e-6 = 0.587 mohm each
    assert r["resistance_mohm"] == pytest.approx(29.4, abs=0.3) and r["within_limit"]
    assert not project.run_recipe("pcb_dc_drop", net="VIN", current_a=20, max_drop_mv=100)["within_limit"]


@needs_libs
def test_schematic_to_board_to_release(project, tmp_path):
    with project.batch() as b:
        for ref, x in (("R1", 100), ("R2", 130)):
            b.add_symbol(ref, "Device:R", x, 60, value="10k", footprint=R0402, fields={"MPN": "RC0402FR-0710KL", "LCSC": "C25744"})
            b.connect_pin(ref, {"1": "SIG", "2": "GND"})
    r = project.run_recipe("sync_sch_to_pcb")
    assert r["added_count"] == 2 and r["parity"] == "matches", r
    project.update_symbol("R1", value="22k", fields={"MPN": "NEW-MPN"})
    r = project.run_recipe("sync_sch_to_pcb")
    assert r["updated_count"] == 1
    fp = next(f for f in sx.find(project.board(), "footprint") if sx.get_property(f, "Reference") == "R1")
    assert sx.get_property(fp, "MPN") == "NEW-MPN" and sx.get_property(fp, "Value") == "22k"
    project.set_outline(40, 30, x0=10, y0=10)
    with pytest.raises(NeutronError, match="Not clean"):
        project.run_recipe("fab_release", require_clean=True)
    out = project.run_recipe("fab_release", renders=False)
    assert not out["clean"] and out["checks"]["unconnected"] > 0
    for f in (out["gerbers"], out["bom"]["path"], out["cpl"]["path"], out["schematic_pdf"], out["report"]):
        assert (tmp_path / f).stat().st_size > 0, f
    assert "C25744" in (tmp_path / out["bom"]["path"]).read_text()


@needs_cli
def test_release_folder_is_contained(project):
    with pytest.raises(NeutronError):
        project.run_recipe("fab_release", out_dir="../out")


def test_no_recipe_file_is_a_link(project, tmp_path):
    d = tmp_path / ".neutron" / "recipes"
    d.mkdir(parents=True, exist_ok=True)
    target = tmp_path / "x.py"
    target.write_text("result = 1")
    try:
        Path(d / "linked.py").symlink_to(target)
    except OSError:
        pytest.skip("needs symlinks")
    assert "linked" not in "\n".join(project.list_recipes())
