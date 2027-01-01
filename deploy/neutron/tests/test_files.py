"""Containment, atomic writes, checkpoints, transactions, the document cache and crash recovery."""
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
from conftest import at, read

from neutron import NeutronError, safety, sexpr as sx

ROOT = Path(__file__).resolve().parents[1]
can_link = pytest.mark.skipif(os.name == "nt", reason="needs symlinks")


def texts(path):
    return [t[1] for t in sx.find(read(path), "gr_text")]


# ------------------------------------------------------------------ Paths

@pytest.mark.parametrize("bad", ["../x.kicad_pcb", "a/../../x", "a\\..\\b", "/etc/passwd", "", "a\0b"])
def test_paths_stay_in_the_root(tmp_path, bad):
    with pytest.raises(NeutronError):
        safety.contain(tmp_path, bad)


def test_absolute_paths_inside_are_fine(tmp_path):
    assert safety.contain(tmp_path, str(tmp_path / "a" / "b")) == Path(os.path.realpath(tmp_path)) / "a" / "b"


@can_link
def test_links_are_refused_wherever_they_stand(tmp_path):
    outside = tmp_path / "outside"
    outside.mkdir()
    root = tmp_path / "root"
    root.mkdir()
    (root / "dir").symlink_to(outside)
    (root / "gone").symlink_to(tmp_path / "missing")
    for p in ("dir", "dir/x.kicad_pcb", "gone"):
        with pytest.raises(NeutronError, match="link"):
            safety.contain(root, p)


@can_link
def test_every_entry_point_is_contained(tmp_path):
    root = tmp_path / "root"
    root.mkdir()
    other = at(tmp_path)
    other.create("elsewhere", "secret", kicad_version=9)
    (root / "way_out").symlink_to(tmp_path / "elsewhere")
    nt = at(root)
    nt.create(".", "demo", kicad_version=9)
    before = (tmp_path / "elsewhere" / "secret.kicad_pcb").read_bytes()
    for call in (
        lambda: nt.open("../elsewhere"),
        lambda: nt.open("way_out/secret.kicad_pro"),
        lambda: nt.open(str(tmp_path / "elsewhere")),
        lambda: nt.create("../new", "x"),
        lambda: nt.create("ok", "../x"),
        lambda: nt.render("../x.png"),
        lambda: nt.gerbers("way_out/fab"),
        lambda: nt.symbols(sheet="../elsewhere/secret.kicad_sch"),
        lambda: nt.add_sheet("S", "../x.kicad_sch", 50, 50),
        lambda: nt.add_sheet("S", "way_out/secret.kicad_sch", 50, 50),
        lambda: nt.create_symbol("A", [{"num": "1", "name": "A"}], library="../x"),
        lambda: nt.create_footprint("../A", [{"num": "1", "x": 0, "y": 0, "w": 1, "h": 1}]),
        lambda: nt.copy_footprint("/etc/hosts"),
        lambda: nt.save_recipe("../x", "result = 1"),
    ):
        with pytest.raises(NeutronError):
            call()
    assert (tmp_path / "elsewhere" / "secret.kicad_pcb").read_bytes() == before
    assert not (tmp_path / "new").exists() and not (tmp_path / "x.png").exists()


@can_link
def test_a_linked_sub_sheet_is_not_followed(tmp_path):
    nt = at(tmp_path / "root") if (tmp_path / "root").mkdir() is None else None
    nt.create(".", "demo", kicad_version=9)
    out = tmp_path / "out.kicad_sch"
    out.write_text('(kicad_sch (version 20250114) (symbol (lib_id "X:Y") (at 0 0 0) (property "Reference" "SECRET1")))')
    nt.add_sheet("Sub", "sub.kicad_sch", 50, 50)
    (tmp_path / "root" / "sub.kicad_sch").unlink()
    (tmp_path / "root" / "sub.kicad_sch").symlink_to(out)
    assert nt.symbols()["total"] == 0


def test_an_export_never_lands_on_a_design_file(project):
    with pytest.raises(NeutronError, match="design file"):
        project._cache.out_path("demo.kicad_pcb", project._cache.project_dir())


# ------------------------------------------------------------------ Transactions

def test_undo_walks_back_step_by_step(project, tmp_path):
    board = tmp_path / "demo.kicad_pcb"
    states = [board.read_bytes()]
    for i in range(3):
        project.add_text(f"T{i}", 5, 5 + i)
        states.append(board.read_bytes())
    for want in (2, 1, 0):
        project.undo()
        assert board.read_bytes() == states[want]
    project.undo(project.checkpoints(1)[0]["id"])  # the undo itself can be undone
    assert board.read_bytes() == states[1]


def test_nested_transactions_are_savepoints(project, tmp_path):
    cache, board = project._cache, tmp_path / "demo.kicad_pcb"
    with cache.transaction("outer") as outer:
        project.add_text("KEEP", 1, 1)
        with pytest.raises(RuntimeError), cache.transaction("inner"):
            project.add_text("DROP", 2, 2)
            raise RuntimeError
        assert texts(board) == ["KEEP"]
        assert [t[1] for t in sx.find(project.board(), "gr_text")] == ["KEEP"]
    assert texts(board) == ["KEEP"]
    assert [c["label"] for c in project.checkpoints() if c["id"] == outer.checkpoint] == ["outer"]


def test_reading_leaves_no_trace(tmp_path):
    at(tmp_path).create(".", "demo", kicad_version=9)
    import shutil
    shutil.rmtree(tmp_path / ".neutron", ignore_errors=True)
    nt = at(tmp_path)
    with nt._cache.transaction("look"):
        nt.summary()
        nt.footprints()
        nt.nets()
        nt.plan("route a pair")
    assert not (tmp_path / ".neutron").exists()


def test_a_change_on_disk_is_read_again(project, tmp_path):
    board = tmp_path / "demo.kicad_pcb"
    project.add_text("OURS", 1, 1)
    board.write_text(board.read_text().replace('"OURS"', '"THEIRS"'))
    project.add_text("MORE", 2, 2)
    assert texts(board) == ["THEIRS", "MORE"]


def test_a_stale_copy_is_not_written(project, tmp_path):
    board = tmp_path / "demo.kicad_pcb"
    with pytest.raises(safety.ExternalModificationError, match="changed on disk"):
        with project.edit_board() as ast:
            board.write_text(board.read_text() + "\n")
            ast.append([sx.Sym("gr_text"), "LOST"])
    assert texts(board) == []


def test_a_locked_file_is_refused(project, tmp_path):
    board = Path(os.path.realpath(tmp_path)) / "demo.kicad_pcb"
    project._cache.may_write = lambda p: "it is open with unsaved changes" if p == board else None
    before = board.read_bytes()
    with pytest.raises(NeutronError, match="unsaved changes"):
        project.add_text("X", 1, 1)
    assert board.read_bytes() == before


def test_one_writer_at_a_time(project, tmp_path, monkeypatch):
    code = "import fcntl, sys; f = open(sys.argv[1], 'a+b'); fcntl.flock(f, fcntl.LOCK_EX); print('held', flush=True); sys.stdin.read()"
    if os.name == "nt":
        pytest.skip("flock")
    project.add_text("A", 1, 1)
    p = subprocess.Popen([sys.executable, "-c", code, str(tmp_path / ".neutron" / "lock")], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        p.stdout.readline()
        init = safety._Lock.__init__
        monkeypatch.setattr(safety._Lock, "__init__", lambda self, d, wait_s=0.1: init(self, d, min(wait_s, 0.1)))
        with pytest.raises(NeutronError, match="Another Neutron run"), project._cache.transaction("x"):
            project.add_text("B", 1, 1)
    finally:
        p.communicate()
    with project._cache.transaction("x"):
        project.add_text("B", 1, 1)
    assert texts(tmp_path / "demo.kicad_pcb") == ["A", "B"]


CRASH = """
import os, sys
sys.dont_write_bytecode = True
sys.path.insert(0, sys.argv[1])
from neutron.runtime import Runtime
Runtime(sys.argv[2]).execute("import os\\nnt.add_text('HALF', 1, 1)\\nnt.save_recipe('half', 'result = 1')\\nos._exit(9)")
"""


def test_a_killed_run_is_undone_by_the_next(project, tmp_path):
    board = tmp_path / "demo.kicad_pcb"
    project.add_text("BEFORE", 1, 1)
    before = board.read_bytes()
    assert subprocess.run([sys.executable, "-c", CRASH, str(ROOT), str(tmp_path)]).returncode == 9
    assert texts(board) == ["BEFORE", "HALF"] and (tmp_path / ".neutron" / "txn.json").is_file()
    nt = at(tmp_path)
    with nt._cache.transaction("look"):
        assert nt.items("text")["total"] == 1
    assert board.read_bytes() == before
    assert not (tmp_path / ".neutron" / "txn.json").exists() and not (tmp_path / ".neutron" / "recipes" / "half.py").exists()
    assert sorted(nt._cache.recovered[0]["restored"]) == [".neutron/recipes/half.py", "demo.kicad_pcb"]


def test_recovery_leaves_somebody_elses_version_alone(project, tmp_path):
    board = tmp_path / "demo.kicad_pcb"
    subprocess.run([sys.executable, "-c", CRASH, str(ROOT), str(tmp_path)])
    board.write_text(board.read_text().replace("HALF", "SAVED IN KICAD"))
    nt = at(tmp_path)
    with nt._cache.transaction("look"):
        pass
    assert texts(board) == ["SAVED IN KICAD"]
    assert nt._cache.recovered[0]["kept"] == ["demo.kicad_pcb"]


def test_checkpoints_are_bounded_and_ignored_by_git(project, tmp_path, monkeypatch):
    monkeypatch.setattr(safety, "MAX_CHECKPOINTS", 4)
    for i in range(7):
        project.add_text(str(i), 1, 1)
    folder = tmp_path / ".neutron" / "checkpoints"
    index = json.loads((folder / "index.json").read_text())
    assert len(index) == 4 == len([p for p in folder.iterdir() if p.is_dir()])
    assert "/checkpoints/" in (tmp_path / ".neutron" / ".gitignore").read_text()


def test_no_temporary_files_are_left(project, tmp_path):
    project.add_text("A", 1, 1)
    assert not list(tmp_path.rglob("*.tmp"))


def test_a_broken_board_is_named(tmp_path):
    (tmp_path / "bad.kicad_pcb").write_text("(kicad_pcb (version 1")
    with pytest.raises(NeutronError, match="bad.kicad_pcb is not a readable KiCad file"):
        at(tmp_path / "bad.kicad_pcb").footprints()


def test_several_projects_must_be_named(tmp_path):
    nt = at(tmp_path)
    nt.create("a", "one", kicad_version=9)
    nt.create("b", "two", kicad_version=9)
    fresh = at(tmp_path)
    with pytest.raises(NeutronError, match=r"a.one\.kicad_pro, b.two\.kicad_pro"):
        fresh.summary()
    fresh.open("b")
    assert fresh.summary()["pcb"]["file"] == "two.kicad_pcb"
