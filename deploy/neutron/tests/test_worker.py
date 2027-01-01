"""`neutron_exec`: results, rollback, errors, limits, healing. The worker's caches and speed."""
import json
import os
import time
from pathlib import Path

import pytest
from conftest import needs_cli, read

from neutron import board as board_mod, ops, pcb, schematic, sexpr as sx, shape
from neutron.runtime import RESULT_CHARS, STDOUT_CHARS, Runtime


def run(w, code, **kw):
    r, images = w.execute(code, **kw)
    json.dumps(r)
    r["images"] = images
    return r


def texts(tmp_path):
    return [t[1] for t in sx.find(read(tmp_path / "demo.kicad_pcb"), "gr_text")]


def test_result_print_and_change_report(worker):
    r = run(worker, "print('hi')\nnt.add_text('A', 5, 5)\nnt.add_via('GND', 9, 9)\n{'n': 1, 'empty': []}")
    assert r["ok"] and r["result"] == {"n": 1, "empty": []} and r["stdout"] == "hi"
    assert r["changed"] == {"demo.kicad_pcb": {"graphics": "+1", "vias": "+1"}} and r["checkpoint"].startswith("cp_")
    assert "'GND' is a new net" in r["notes"][0]
    assert run(worker, "result = 5\n6")["result"] == 5
    assert "changed" not in run(worker, "nt.summary()")


def test_a_run_is_one_undo_step(worker, tmp_path):
    run(worker, "for i in range(3): nt.add_text(str(i), i, 1)")
    assert texts(tmp_path) == ["0", "1", "2"]
    run(worker, "nt.undo()")
    assert texts(tmp_path) == []


def test_an_exception_puts_everything_back(worker, tmp_path):
    before = {p.name: p.read_bytes() for p in tmp_path.glob("demo.*")}
    r = run(worker, "nt.add_text('X', 1, 1)\nnt.netclasses([{'name': 'HV', 'clearance': 1}])\nopen('%s', 'a').write('junk')\nraise RuntimeError('stop here')" % (tmp_path / "demo.kicad_sch"))
    assert not r["ok"] and sorted(r["rolled_back"]) == ["demo.kicad_pcb", "demo.kicad_pro", "demo.kicad_sch"]
    assert r["error"] == {"type": "RuntimeError", "message": "stop here", "line": 4, "code": "raise RuntimeError('stop here')"}
    assert {p.name: p.read_bytes() for p in tmp_path.glob("demo.*")} == before
    assert run(worker, "nt.items('text')['total']")["result"] == 0
    assert run(worker, "nt.checkpoints()")["result"] == run(worker, "nt.checkpoints()")["result"]


def test_new_files_are_removed_too(worker, tmp_path):
    r = run(worker, "nt.create('sub', 'other', kicad_version=9)\nnt.add_text('X', 1, 1)\n1/0")
    assert not r["ok"] and not list(tmp_path.glob("sub/*.kicad_*"))
    assert run(worker, "nt.summary()['pcb']['file']")["result"] == "demo.kicad_pcb"


@pytest.mark.parametrize("code,says,line", [
    ("nt.route_track('GND', [[1, 1], [9, 1]], wdith=1)", "did you mean 'width'", 1),
    ("x = 1\nnt.add_vai('GND', 1, 1)", "Did you mean nt.add_via", 2),
    ("nt.dc_drop()", "missing 2 required positional arguments", 1),
    ("foo", "name 'foo' is not defined", 1),
    ("if", "invalid syntax", 1),
    ("exit()", "called exit", 1),
    ("{}['a']", "No key 'a'", 1),
    ("nt.add_text('A', 1, 1, layer='F.Silkk')", "Unknown layer", 1),
    ("nt.pcb_edit([{'op': 'add_via', 'net': 'G', 'x': 1, 'y': 1}, {'op': 'via', 'net': 'G'}])", "op 1 (via): add_via needs x, y", 1),
    ("", "code is empty", None),
])
def test_errors_are_short_and_say_what_to_do(worker, code, says, line):
    r = run(worker, code)
    assert not r["ok"] and says in r["error"]["message"] and r["error"].get("line") == line, r
    text = json.dumps(r)
    assert "Traceback" not in text and ".py" not in text and len(text) < 1500


def test_an_error_inside_a_recipe_names_both_lines(worker):
    run(worker, "nt.save_recipe('r', 'x = 1\\nraise ValueError(\"deep\")')")
    e = run(worker, "a = 1\n\nnt.run_recipe('r')")["error"]
    assert e["line"] == 3 and e["message"] == "deep" and e["in"].startswith("recipe r line")


@pytest.mark.skipif(os.name == "nt", reason="needs signals")
@pytest.mark.parametrize("body", ["while True: pass", "import time; time.sleep(30)", "while True:\n    try: x = 1\n    except Exception: pass"])
def test_time_limit_rolls_back(worker, tmp_path, body):
    t = time.monotonic()
    r = run(worker, f"nt.add_text('X', 1, 1)\n{body}", timeout_s=0.4)
    assert r["error"]["type"] == "Timeout" and "0.4 s" in r["error"]["message"] and time.monotonic() - t < 5
    assert texts(tmp_path) == []
    assert run(worker, "1 + 1", timeout_s=5)["result"] == 2


def test_output_is_bounded_and_still_json(worker):
    r = run(worker, "print('x' * 10**6)\n[{'i': i, 's': 'y' * 50} for i in range(5000)]")
    assert len(r["stdout"]) < STDOUT_CHARS + 100 and "left out" in r["stdout"]
    assert len(shape.compact_json(r["result"])) <= RESULT_CHARS and r["result"][0]["i"] == 0
    assert any("cut to fit" in n for n in r["notes"])


def test_any_value_comes_back(worker):
    r = run(worker, "import numpy as np, pathlib\nresult = {'a': np.arange(3), 'b': {2, 1}, 'c': pathlib.PurePosixPath('x/y'), 'd': float('nan'), 'e': (i for i in range(2)), 5: None}")
    assert r["result"] == {"a": [0, 1, 2], "b": [1, 2], "c": "x/y", "d": None, "e": [0, 1], "5": None}


def test_dry_run(worker, tmp_path):
    r = run(worker, "nt.add_text('A', 1, 1)\nnt.items('text')['total']", dry_run=True)
    assert r["dry_run"] and r["result"] == 1 and r["would_change"] == {"demo.kicad_pcb": {"graphics": "+1"}}
    assert texts(tmp_path) == [] and "checkpoint" not in r
    r = run(worker, "nt.add_text('A', 1, 1)\n1/0", dry_run=True)
    assert not r["ok"] and texts(tmp_path) == []


def test_undo_in_the_same_script_as_an_edit(worker, tmp_path):
    run(worker, "nt.add_text('A', 1, 1)")
    r = run(worker, "nt.diff()")
    assert r["result"]["demo.kicad_pcb"] == {"graphics": "+1"}
    run(worker, "nt.undo()")
    assert texts(tmp_path) == []


def test_a_locked_board_stops_the_script(worker, tmp_path):
    worker.cache.may_write = lambda p: "it is open with unsaved changes" if p.suffix == ".kicad_pcb" else None
    r = run(worker, "nt.netclasses([{'name': 'A'}])\nnt.add_text('X', 1, 1)")
    assert not r["ok"] and "unsaved changes" in r["error"]["message"]
    assert '"A"' not in (tmp_path / "demo.kicad_pro").read_text()


@needs_cli
def test_render_comes_back_as_a_picture(worker, tmp_path):
    r = run(worker, "nt.set_outline(30, 20)\nnt.render(layers=['F.Cu', 'Edge.Cuts'], dpi=80)['path']")
    assert r["ok"], r
    assert r["images"][0]["type"] == "image" and r["images"][0]["mimeType"] == "image/png"
    assert (tmp_path / r["result"]).read_bytes()[:4] == b"\x89PNG"
    assert not run(worker, "nt.render(show=False)")["images"]


def test_a_new_worker_needs_no_open(tmp_path):
    Runtime(tmp_path).execute("nt.create('.', 'demo', kicad_version=9)")
    assert Runtime(tmp_path).execute("nt.summary()['pcb']['file']")[0]["result"] == "demo.kicad_pcb"
    empty = tmp_path / "empty"
    empty.mkdir()
    assert "nt.create" in Runtime(empty).execute("nt.summary()")[0]["error"]["message"]


def test_the_cache_makes_reads_quick(worker):
    run(worker, "with nt.batch() as b:\n    for i in range(3000): b.add_via('GND', i % 60, i // 60)")
    run(worker, "nt.summary()")
    t = time.perf_counter()
    assert run(worker, "nt.items('via')['total']")["result"] == 3000
    assert time.perf_counter() - t < 0.5


# ------------------------------------------------------------------ Healing

@pytest.mark.parametrize("code,want", [
    ("nt.add_via(net='gnd', at=['1mm', 1])", "gnd"),
    ("nt.pcb_edit({'op': 'via', 'net_name': 'GND', 'x': 1, 'y': 1, 'via_size': 0.6, 'via_drill': 0.3})", "GND"),
])
def test_near_misses_are_repaired(worker, code, want):
    assert run(worker, code + "\nnt.items('via')['items'][0]['net']")["result"] == want


def test_nets_layers_and_lists_are_repaired(worker):
    r = run(worker, """
nt.add_via('+3V3', 1, 1)
nt.route_track('3v3', [(1, 1), (9, 1)], layer='bottom')
nt.route_track('/+3V3', [(9, 1), (9, 9)], layer='L2')
nt.clear_routing(net='+3v3', types='via')
nt.items()['items'], nt.items('via')['total']
""")
    assert r["ok"], r
    tracks, vias = r["result"]
    assert [(t["net"], t["layer"]) for t in tracks] == [("+3V3", "B.Cu"), ("+3V3", "In1.Cu")] and vias == 0


def test_every_wrong_operation_is_listed(worker):
    r = run(worker, "nt.pcb_edit([{'op': 'nope'}, {'op': 'add_via'}, {'op': 'add_text', 'text': 'x', 'x': 1, 'y': 1}])")
    assert "op 0" in r["error"]["message"] and "+1 more" in r["error"]["message"] and r["error"]["errors"][0]["index"] == 1


# ------------------------------------------------------------------ The operation tables are true

def _keys_read(module):
    """Per operation, the keys the engine takes out of `op`."""
    import ast
    import inspect
    out = {}
    for node in ast.walk(ast.parse(inspect.getsource(module))):
        if not isinstance(node, ast.If):
            continue
        names = [c.value for t in ast.walk(node.test) if isinstance(t, ast.Compare) and isinstance(t.left, ast.Name) and t.left.id in ("kind", "op_name", "otype", "name", "typ", "op_kind")
                 for x in t.comparators for c in ast.walk(x) if isinstance(c, ast.Constant) and isinstance(c.value, str)]
        keys = set()
        for b in node.body:
            for n in ast.walk(b):
                if isinstance(n, ast.Subscript) and isinstance(n.value, ast.Name) and n.value.id == "op" and isinstance(n.slice, ast.Constant):
                    keys.add(n.slice.value)
                if isinstance(n, ast.Call) and isinstance(n.func, ast.Attribute) and n.func.attr == "get" and isinstance(n.func.value, ast.Name) and n.func.value.id == "op" and n.args and isinstance(n.args[0], ast.Constant):
                    keys.add(n.args[0].value)
        for name in names:
            out.setdefault(name, set()).update(keys)
    return out


def test_every_operation_reaches_the_engine():
    for table, module in ((ops.PCB_OPS, pcb), (ops.SCH_OPS, schematic)):
        read_keys = _keys_read(module)
        missing = [n for n in table if n not in read_keys]
        assert not missing, missing
        for name, op in table.items():
            if name != "add_symbol":  # its keys are read in a function of their own
                assert read_keys[name] == set(op.params), name


def test_board_helpers_do_not_share_state(worker):
    """A copy handed to a script is its own: changing it must not leak into the cache."""
    r = run(worker, "nt.add_text('A', 1, 1)\na = nt.board()\na.clear()\nnt.items('text')['total']")
    assert r["result"] == 1 and board_mod


def test_a_missing_package_comes_with_the_command_to_install_it(worker, monkeypatch):
    monkeypatch.setitem(__import__("sys").modules, "shapely", None)
    monkeypatch.setenv("NEUTRON_SETUP", "make the environment")
    r = run(worker, "raise ModuleNotFoundError(\"No module named 'shapely'\")")
    assert r["error"]["hint"].endswith("Install: make the environment")
