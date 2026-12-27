"""Offline regression checks for the optional Windows KiStack launcher."""
import errno
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "runner", ROOT / "deploy/skills/kicad-ipc/placement_windows.py")
runner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(runner)


class PlacementWindows(unittest.TestCase):
    def test_isolated_import_and_exact_pipe(self):
        with tempfile.TemporaryDirectory(prefix="check with spaces ") as temp:
            cwd = Path(temp)
            packages = cwd / "packages"
            scripts = cwd / "scripts"
            packages.mkdir()
            scripts.mkdir()
            for name in ("kipy", "numpy", "shapely"):
                (packages / f"{name}.py").write_text("pinned = True")
                (cwd / f"{name}.py").write_text("raise RuntimeError('wrong import')")
            (scripts / "ipc_board.py").write_text("import kipy; assert kipy.pinned")
            (scripts / "grid_router.py").touch()
            (scripts / "pin_sides.py").write_text(
                "import os, sys\nprint(os.environ['KICAD_API_SOCKET'])\nprint(sys.argv[1])")
            socket = r"ipc://C:\board files\μ\api-1234.sock"
            board = r"C:\a board\test.kicad_pcb"
            with patch.dict(os.environ, PYTHONHOME="invalid", PYTHONPATH=str(cwd),
                            VIRTUAL_ENV="invalid", KICAD_API_SOCKET="stale",
                            KICAD_API_TOKEN="old", BACKPLANE_KICAD_ACTOR="test"):
                env = runner.environment(socket)
                for key in ("PYTHONHOME", "PYTHONPATH", "VIRTUAL_ENV", "KICAD_API_TOKEN"):
                    self.assertNotIn(key, env)
                self.assertEqual(os.environ["KICAD_API_SOCKET"], "stale")
                self.assertEqual(env["BACKPLANE_KICAD_ACTOR"], "test")
            out = subprocess.check_output(runner.command(packages, scripts, "pin_sides.py", board),
                                          env=env, cwd=cwd, encoding="utf-8")
            self.assertEqual(out.splitlines(), [socket, board])

    def test_parallel_setup_waits_beyond_ten_seconds_but_is_bounded(self):
        crt = Mock()
        busy = PermissionError(errno.EACCES, "locked")
        crt.locking.side_effect = [busy, None, busy]
        with patch.dict(sys.modules, msvcrt=crt), patch.object(runner, "time") as clock:
            clock.monotonic.side_effect = [0, 12, 0, 300]
            runner.acquire(Mock())
            clock.sleep.assert_called_once()
            with self.assertRaises(PermissionError):
                runner.acquire(Mock())

    def test_partial_cache_is_repaired_and_warm_cache_needs_no_pip(self):
        with tempfile.TemporaryDirectory() as temp:
            skill = Path(temp)
            (skill / "requirements.txt").write_text("test")
            (skill / "scripts").mkdir()
            installs = []
            real_run = subprocess.run

            def run(argv, **kwargs):
                if "--target" not in argv:
                    return real_run(argv, **kwargs)
                self.assertIn("--require-hashes", argv)
                self.assertIn("--only-binary=:all:", argv)
                stage = Path(argv[argv.index("--target") + 1])
                installs.append(stage)
                stage.mkdir()
                for name in ("ipc_board", "grid_router", "numpy", "shapely"):
                    (stage / f"{name}.py").touch()

            with patch.dict(sys.modules, {}), patch.object(subprocess, "run", run):
                if sys.platform != "win32":
                    sys.modules["msvcrt"] = Mock()
                def load():
                    return runner.dependencies(skill, skill / "cache", runner.environment("ipc://test"))
                installed = load()
                self.assertEqual(load(), installed)
                self.assertEqual(len(installs), 1)
                # A slow first probe gets a second chance under the setup lock.
                with patch.object(subprocess, "run", side_effect=[
                        subprocess.TimeoutExpired("probe", 30), subprocess.CompletedProcess([], 0)]):
                    self.assertEqual(load(), installed)
                (installed / "ipc_board.py").write_text("raise ImportError('broken')")
                self.assertEqual(load(), installed)
                self.assertEqual(len(installs), 2)
                self.assertTrue(all(not p.exists() for p in installs))


if __name__ == "__main__":
    unittest.main()
