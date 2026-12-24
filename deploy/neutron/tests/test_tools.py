"""What an agent sees: two small tools, the planner, and the JSON-RPC server as a real process."""
import json
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

from neutron import planner, recipes, safety, sdk, shape
from neutron.server import TOOLS

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "cli.py"


# ------------------------------------------------------------------ Surface

def test_two_tools_in_few_tokens():
    assert [t["name"] for t in TOOLS] == ["neutron_exec", "neutron_plan"]
    assert shape.estimate_tokens(TOOLS) < 650
    assert [t["annotations"]["readOnlyHint"] for t in TOOLS] == [False, True]


def test_the_description_only_names_real_calls():
    import re
    known = {*sdk.PRIMS, *sdk.PCB_OPS, *sdk.SCH_OPS}
    named = {n for t in TOOLS for n in re.findall(r"\bnt\.(\w+)", t["description"])}
    assert named and named <= known


def test_no_old_names():
    import re
    old = re.compile("tron" + "eda|kicad" + "[_-]mcp|sexcr" + "andr|sexy" + "rendr", re.I)
    for p in [*ROOT.rglob("*.py"), *ROOT.glob("*.*"), *ROOT.rglob("*.json")]:
        assert not old.search(p.read_text(encoding="utf-8")), p


# ------------------------------------------------------------------ Planner

@pytest.fixture
def lib(tmp_path):
    return recipes.Library(safety.ProjectCache(tmp_path))


@pytest.mark.parametrize("query,first", [
    ("route a usb differential pair", "nt.route_diffpair("), ("gerbers", "nt.gerbers("), ("undo the last change", "nt.undo("),
    ("beautify sharp corners", "nt.beautify_routing("), ("50 ohm trace width", "nt.impedance("), ("impedence", "nt.impedance("),
    ("match lengths of ddr lanes", "nt.length_match("), ("teardrops", "nt.add_teardrops("), ("ground pour", "nt.add_zone("),
    ("stitching vias", "nt.via_stitch("), ("add a schematic symbol", "nt.add_symbol("), ("voltage drop on a rail", 'nt.run_recipe("pcb_dc_drop"'),
    ("isolated can bus", 'nt.run_recipe("can_fd_isolated"'), ("release package for production", 'nt.run_recipe("fab_release"'),
    ("current shunt", 'nt.run_recipe("kelvin_shunt_sense"'), ("save a recipe", "nt.save_recipe("), ("screenshot of the board", "nt.render("),
    ("board outline", "nt.set_outline("), ("copper thieving", "nt.copper_thieving("), ("find a footprint in the library", "nt.search_footprints("),
    ("nt.stub_via", "nt.stub_via("), ("verify pinout against the datasheet", "nt.datasheet"),
])
def test_the_right_call_comes_first(lib, query, first):
    assert planner.plan(lib, query).startswith(first), planner.plan(lib, query)


def test_a_clear_hit_comes_alone(lib):
    assert len(planner.plan(lib, "gerbers").splitlines()) == 1
    assert "make_zip=True" in planner.plan(lib, "gerbers")


def test_steps_are_answered_one_by_one(lib):
    text = planner.plan(lib, "place parts in a grid, pour a ground plane, run drc")
    assert [ln for ln in text.splitlines() if ln.startswith("##")] == ["## place parts in a grid", "## pour a ground plane", "## run drc"]
    assert "nt.drc(" in text


def test_answers_are_small_and_quick(lib):
    planner.plan(lib, "warm up")
    qs = ["route bus lanes with equal length", "decoupling capacitor next to ic", "check power planes for necks", "silkscreen overlaps pads"]
    t = time.perf_counter()
    for q in qs * 25:
        planner.search(lib, q)
    assert (time.perf_counter() - t) / 100 < 0.004  # about 0.3 ms here, with room for a busy machine
    assert all(shape.estimate_tokens(planner.plan(lib, q)) < 700 for q in qs)
    assert shape.estimate_tokens(planner.plan(lib)) < 800


def test_nonsense_gets_the_overview(lib):
    assert planner.plan(lib, "zzzzqq xxyy").startswith("Nothing found")


def test_every_signature_is_legal_python(lib):
    import ast
    for _, e in planner.search(lib, "route place check add recipe net symbol via render"):
        if e.kind != "recipe":
            ast.parse(f"def {e.call.removeprefix('nt.')}: pass")


# ------------------------------------------------------------------ Server

def rpc(rid, method, **params):
    return json.dumps({"jsonrpc": "2.0", "id": rid, "method": method, "params": params}) + "\n"


def call(rid, name, **args):
    return rpc(rid, "tools/call", name=name, arguments=args)


def serve(root, text, *flags):
    env = {k: v for k, v in os.environ.items() if not k.startswith("PYTHON")}
    p = subprocess.Popen([sys.executable, "-I", *flags, str(CLI), "--root", str(root)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env, cwd="/")
    killer = threading.Timer(60, p.kill)
    killer.start()
    try:
        p.stdin.write(text)
        p.stdin.flush()
        # Hanging up stops a run that is still going, so wait for the answers first.
        due = sum(1 for ln in text.splitlines() if '"id"' in ln or not ln.startswith("{"))
        out = [json.loads(p.stdout.readline()) for _ in range(due)]
        rest, err = p.communicate()
    finally:
        killer.cancel()
    assert p.returncode == 0, err
    return [*out, *(json.loads(ln) for ln in rest.splitlines())], err


def test_a_whole_session_over_stdio(tmp_path):
    out, err = serve(tmp_path, "".join([
        rpc(1, "initialize", protocolVersion="2025-03-26", capabilities={}, clientInfo={"name": "t", "version": "1"}),
        '{"jsonrpc":"2.0","method":"notifications/initialized"}\n', "not json\n", rpc(2, "tools/list"), rpc(3, "nope"),
        call(4, "neutron_exec", code="import os\nos.system('echo noise')\nnt.create('.', 'demo', kicad_version=9)\nnt.set_outline(40, 30)\nprint('µ')"),
        call(5, "neutron_exec", code="nt.summary()['pcb']['size_mm']"),
        call(6, "neutron_exec", code="nt.add_text('X', 1, 1)\n1/0"),
        call(7, "neutron_plan", query="gerbers"), call(8, "neutron_exec", cod="1"), call(9, "nothing"),
    ]))
    by = {m["id"]: m for m in out}
    assert by[1]["result"]["protocolVersion"] == "2025-03-26" and by[1]["result"]["serverInfo"]["name"] == "neutron"
    assert by[None]["error"]["code"] == -32700 and by[3]["error"]["code"] == -32601
    assert by[2]["result"]["tools"] == TOOLS
    first = json.loads(by[4]["result"]["content"][0]["text"])
    assert first["ok"] and first["stdout"] == "µ" and "noise" in err  # a child's output never enters the protocol
    assert json.loads(by[5]["result"]["content"][0]["text"])["result"] == [40.0, 30.0]
    assert by[6]["result"]["isError"] and "ZeroDivisionError" in by[6]["result"]["content"][0]["text"]
    assert by[7]["result"]["content"][0]["text"].startswith("nt.gerbers(")
    assert by[8]["result"]["isError"] and "'code'" in by[8]["result"]["content"][0]["text"].replace("mean code", "'code'")
    assert by[9]["error"]["code"] == -32602


def test_as_a_module(tmp_path):
    p = subprocess.run([sys.executable, "-m", "neutron", "--root", str(tmp_path)], input=rpc(1, "ping"), capture_output=True, text=True, cwd=ROOT, timeout=30, env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"})
    assert json.loads(p.stdout) == {"jsonrpc": "2.0", "id": 1, "result": {}}


@pytest.mark.skipif(os.name == "nt", reason="needs signals")
def test_cancel_and_hang_up_roll_back(tmp_path):
    serve(tmp_path, call(1, "neutron_exec", code="nt.create('.', 'demo', kicad_version=9)"))
    board = tmp_path / "demo.kicad_pcb"
    before = board.read_bytes()
    slow = "nt.add_text('X', 1, 1)\nimport time\ntime.sleep(30)"
    for end in ("cancel", "eof"):
        p = subprocess.Popen([sys.executable, "-I", str(CLI), "--root", str(tmp_path)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        p.stdin.write(call(7, "neutron_exec", code=slow))
        p.stdin.flush()
        for _ in range(200):
            if board.read_bytes() != before:
                break
            time.sleep(0.05)
        if end == "cancel":
            p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7}}) + "\n")
            p.stdin.flush()
            assert "Cancelled" in p.stdout.readline()
        p.stdin.close()
        assert p.wait(timeout=10) == 0
        p.stdout.close()
        assert board.read_bytes() == before


def test_the_host_is_asked_before_the_first_write(tmp_path):
    p = subprocess.Popen([sys.executable, "-I", str(CLI), "--root", str(tmp_path)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def say(line):
        p.stdin.write(line)
        p.stdin.flush()

    def run(rid, code, answer):
        """The files asked about, and the report."""
        say(call(rid, "neutron_exec", code=code))
        asked = []
        while (m := json.loads(p.stdout.readline())).get("method"):
            assert m["method"] == "neutron/write"
            asked.append(Path(m["params"]["path"]).name)
            say(json.dumps({"jsonrpc": "2.0", "id": m["id"], **answer}) + "\n")
        return asked, json.loads(m["result"]["content"][0]["text"])

    say(rpc(1, "initialize", capabilities={"experimental": {"neutron/write": {}}}))
    p.stdout.readline()
    asked, r = run(2, "nt.create('.', 'demo', kicad_version=9)", {"result": {}})
    assert r["ok"] and {"demo.kicad_pcb", "demo.kicad_sch", "demo.kicad_pro"} <= set(asked)
    assert run(3, "nt.summary()", {"result": {}})[0] == []
    assert run(4, "nt.add_text('X', 1, 1)\nnt.add_text('Y', 1, 5)", {"result": {}})[0] == ["demo.kicad_pcb"]
    before = (tmp_path / "demo.kicad_pcb").read_bytes()
    for no in ({"result": {"refused": "open in the editor"}}, {"error": {"code": 1, "message": "open in the editor"}}):
        asked, r = run(5, "nt.add_text('Z', 1, 1)", no)
        assert asked == ["demo.kicad_pcb"] and r["error"]["message"] == "demo.kicad_pcb was not changed: open in the editor"
    assert (tmp_path / "demo.kicad_pcb").read_bytes() == before
    assert run(6, "nt.add_text('Z', 1, 1)", {"result": {}})[1]["ok"]
    p.stdin.close()
    assert p.wait(timeout=10) == 0
    p.stdout.close()


def test_command_line(tmp_path):
    def cli(*a, **kw):
        return subprocess.run([sys.executable, "-I", str(CLI), "--root", str(tmp_path), *a], capture_output=True, text=True, timeout=60, **kw)
    assert json.loads(cli("exec", "-", input="nt.create('.', 'demo', kicad_version=9)").stdout)["ok"]
    r = cli("exec", "nt.add_text('X', 1, 1)", "--dry-run")
    assert r.returncode == 0 and json.loads(r.stdout)["dry_run"]
    assert cli("exec", "1/0").returncode == 1
    assert cli("plan", "undo").stdout.startswith("nt.undo(")


def test_a_usual_other_name_is_pointed_at_the_operation(nt):
    with pytest.raises(AttributeError, match=r"Did you mean nt\.place_footprint\?"):
        nt.move
