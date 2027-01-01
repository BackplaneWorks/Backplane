"""Neutron as a library: names that stay between calls, project functions as calls, and `import neutron` in other programs."""
import http.server
import json
import os
import subprocess
import sys
import threading
from pathlib import Path

import pytest
from conftest import at, design, track
from test_place import EDGE, NETS, chip

import neutron
from neutron import host, sexpr as sx

HERE = Path(neutron.__file__).resolve().parents[1]


def ok(worker, code, **kw):
    r, _ = worker.execute(code, **kw)
    assert r["ok"], r
    return r.get("result")


def test_names_stay_for_the_next_call_also_after_an_error(worker):
    ok(worker, "import re\nn = 3\ndef twice(x): return 2 * x")
    assert ok(worker, "twice(n) + len(re.findall('a', 'aa'))") == 8
    r, _ = worker.execute("k = 5\nnt.add_text('A', 5, 5)\nboom")
    assert r["rolled_back"] and "twice" in r["error"]["hint"]
    assert ok(worker, "[k, nt.items('text')['total']]") == [5, 0]
    assert "result" not in worker.execute("x = 1")[0], "an old result is not given again"
    ok(worker, "nt = json = None")
    assert ok(worker, "json.dumps(nt.items('text')['total'])") == "0"


def test_an_earlier_function_works_on_the_present_run(worker):
    ok(worker, "def put(t):\n    nt.add_text(t, 5, 5)\n    return nt.items('text')['total']")
    r, _ = worker.execute("put('A')", dry_run=True)
    assert r["result"] == 1 and r["would_change"]
    assert ok(worker, "nt.items('text')['total']") == 0 and ok(worker, "put('B')") == 1
    ok(worker, "def bad():\n    return 1 / 0")
    e = worker.execute("\n\nbad()")[0]["error"]
    assert e["line"] == 3 and e["code"] == "bad()" and "bad() of an earlier call, line 2: return 1 / 0" in e["in"]


def test_a_saved_function_takes_along_what_it_uses_and_is_a_call(worker, tmp_path):
    ok(worker, "import math as m\nfrom collections import Counter\nSTEP = 2.5\ndef at(i): return m.floor(i * STEP)")
    ok(worker, "def row(nt, word: 'str', n=2):\n    'Words in a row.'\n    for i in range(n): nt.add_text(word, at(i) + 1, 5)\n    return Counter('aa')['a']")
    out = ok(worker, "nt.save_recipe('words', row)")
    assert out["call"] == "nt.words(word=<string>, n=2)" and set(out["includes"]) == {"m", "Counter", "STEP", "at"}
    fresh = at(tmp_path)
    assert fresh.words("HI", n=3) == 2 and [t[1] for t in sx.find(fresh._board(), "gr_text")] == ["HI"] * 3
    assert "Words in a row" in fresh.help("words") and "nt.words(" in fresh.plan("words in a row")
    assert fresh.words("X", dry_run=True)["would_change"] and fresh.items("text")["total"] == 3
    for call, why in ((lambda: fresh.words("a", 1, 2), "at most 2"), (lambda: fresh.words("a", word="b"), "word twice"), (lambda: fresh.wordz(), "nt.words"), (lambda: fresh.words(), "missing word")):
        with pytest.raises(Exception, match=why):
            call()


def test_what_cannot_be_saved_says_so(worker):
    ok(worker, "handle = open(__import__('os').devnull)\ndef f(nt): return handle.name")
    assert "handle" in worker.execute("nt.save_recipe('f', f)")[0]["error"]["message"]
    assert "own calls" in worker.execute("def drc(nt): pass\nnt.save_recipe('drc', drc)")[0]["error"]["message"]


def test_every_function_of_a_plain_file_is_a_call(worker, tmp_path):
    d = tmp_path / ".neutron" / "recipes"
    d.mkdir(parents=True)
    (d / "ours.py").write_text("import math\nSIZE = 2\ndef _half(x): return x / 2\ndef area(nt, r=1.0):\n    'Area.'\n    return round(math.pi * r * r * SIZE, 2)\ndef part(nt, x): return _half(x) + nt.area()\ndef helper(x): return x\n")
    assert ok(worker, "[nt.area(2), nt.part(3)]") == [25.13, 7.78]
    assert {"area", "part"} <= set(ok(worker, "nt.status()['project_recipes']")) and "helper" not in ok(worker, "nt.status()['project_recipes']")
    assert "ours.py" in worker.execute("nt.delete_recipe('area')")[0]["error"]["message"] and (d / "ours.py").is_file()
    (d / "zz.py").write_text("def area(nt): return 0\ndef more(nt): return 1\n")
    assert ok(worker, "[nt.area(2), nt.more()]") == [25.13, 1] and "ours.py" in ok(worker, "nt.status()['unreadable_recipes']")["zz.py"]


def test_a_block_is_one_step_and_is_put_back(project, tmp_path):
    with neutron.open(tmp_path / "demo.kicad_pcb") as nt:
        nt.add_text("A", 5, 5)
        nt.add_text("B", 5, 9)
    with pytest.raises(ZeroDivisionError):
        with neutron.open(tmp_path) as nt:
            nt.add_text("C", 5, 5)
            1 / 0
    nt = neutron.open(tmp_path)
    assert nt.items("text")["total"] == 2
    nt.undo()
    assert nt.items("text")["total"] == 0


def test_the_same_lines_work_in_the_worker(worker):
    assert ok(worker, "import neutron\nfrom neutron import nt as other\nneutron.open() is nt and other is nt")
    ok(worker, "with neutron.open() as board:\n    board.add_text('A', 5, 5)")
    assert ok(worker, "nt.items('text')['total']") == 1


class Hub(http.server.BaseHTTPRequestHandler):
    asked, refused = [], None

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        good = self.headers["Authorization"] == "Bearer k1"
        Hub.asked.append(Path(body["path"]).name)
        out = json.dumps({"refused": Hub.refused}).encode()
        self.send_response(200 if good else 401)
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def log_message(self, *a):
        pass


@pytest.fixture
def hub(monkeypatch, tmp_path):
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Hub)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    Hub.asked, Hub.refused = [], None
    monkeypatch.setenv("NEUTRON_ROOT", str(tmp_path))
    monkeypatch.setenv("NEUTRON_HOST", f"http://127.0.0.1:{srv.server_port}/neutron/t")
    monkeypatch.setenv("NEUTRON_HOST_KEY", "k1")
    yield Hub
    srv.shutdown()
    srv.server_close()


def cli(cwd, *args):
    r = subprocess.run([sys.executable, "-I", str(HERE / "cli.py"), *args], cwd=cwd, capture_output=True, text=True, stdin=subprocess.DEVNULL)
    return r.returncode, r.stdout, r.stderr


def test_a_shell_script_asks_the_hub_before_it_writes(project, tmp_path, hub):
    (tmp_path / "src").mkdir()
    (tmp_path / "src" / "fix.py").write_text("import sys\nnt.add_text(sys.argv[1], 5, 5)\nnt.items('text')['total']")
    code, out, err = cli(tmp_path / "src", "run", "fix.py", "HI")
    assert code == 0 and json.loads(out)["result"] == 1 and hub.asked == ["demo.kicad_pcb"], err
    (tmp_path / "tool.py").write_text("from neutron import nt\nprint(nt.items('text')['total'])\nnt.add_text('X', 5, 9)")
    code, out, err = cli(tmp_path, "python", "tool.py")
    assert code == 0 and out.strip() == "1" and len(hub.asked) == 2, err
    before = (tmp_path / "demo.kicad_pcb").read_bytes()
    hub.refused = "the board is being edited by another thread"
    code, out, _ = cli(tmp_path, "exec", "nt.add_text('Y', 5, 9)")
    assert code == 1 and "another thread" in json.loads(out)["error"]["message"]
    code, _, err = cli(tmp_path, "python", "tool.py")
    assert code == 1 and "another thread" in err
    assert (tmp_path / "demo.kicad_pcb").read_bytes() == before


def test_without_an_answer_nothing_is_written(project, tmp_path, hub, monkeypatch):
    before = (tmp_path / "demo.kicad_pcb").read_bytes()
    for name, value in (("NEUTRON_HOST_KEY", "wrong"), ("NEUTRON_HOST", "http://127.0.0.1:9/x"), ("NEUTRON_HOST", "http://example.com/x"), ("NEUTRON_HOST", "")):
        monkeypatch.setenv(name, value)
        with pytest.raises(Exception, match="was not changed"):
            neutron.open(tmp_path).add_text("X", 1, 1)
    assert (tmp_path / "demo.kicad_pcb").read_bytes() == before


def test_a_copy_elsewhere_needs_nobody(project, tmp_path, hub, tmp_path_factory):
    import shutil
    other = tmp_path_factory.mktemp("copy")
    shutil.copy(tmp_path / "demo.kicad_pcb", other)
    shutil.copy(tmp_path / "demo.kicad_pro", other)
    neutron.open(other).add_text("X", 1, 1)
    assert not hub.asked and host.root_for(tmp_path / "src") == Path(os.path.realpath(tmp_path)) and host.root_for(other) == Path(os.path.realpath(other))


def test_a_part_prefers_the_spot_where_its_tracks_wait(tmp_path):
    body = chip("U1", 15, 10, [1, 3]) + chip("C1", 25, 15, [1, 2]) + track(1, 14.365, 10, 12.6, 12.0, "B.Cu") + track(2, 12.6, 14, 13.87, 12.0, "B.Cu")
    nt = at(design(tmp_path, NETS + EDGE + body))
    free = nt.place_near({"C1": "U1.1"}, side="B", reach=3)["placed"][0]
    ends = {n: nt.pad(f"C1.{n}") for n in "12"}
    from neutron import board
    from shapely import LineString
    fp = next(f for f in sx.find(nt._board(), "footprint") if sx.get_property(f, "Reference") == "C1")
    lines = {t: LineString(board.track_path(s)[0]) for t, s in zip("12", sx.find(nt._board(), "segment"))}
    pads = {str(p[1]): board.pad_shape(fp, p) for p in sx.find(fp, "pad")}
    assert all(pads[n].intersects(lines[n]) for n in "12"), (free, ends)
