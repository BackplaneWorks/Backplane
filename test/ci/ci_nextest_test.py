#!/usr/bin/env python3
"""scripts/ci-nextest.sh: a second chance only for tests that failed while the host withheld the processor, and never for anything else."""
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parents[2] / "scripts/ci-nextest.sh"
FAILED = """        PASS [   0.100s] (1/3) hub::bin/hub a::ok
        FAIL [   2.100s] (2/3) hub::bin/hub kicad::watch::tests::late
        TIMEOUT [  60.0s] (3/3) hub::bin/hub data::tests::slow
     Summary [   9.0s] 3 tests run: 1 passed, 1 failed, 1 timed out, 2 skipped
        FAIL [   2.100s] (2/3) hub::bin/hub kicad::watch::tests::late
        TIMEOUT [  60.0s] (3/3) hub::bin/hub data::tests::slow
error: test run failed
"""


@unittest.skipIf(sys.platform == "win32", "the script runs Linux's rule")
class Nextest(unittest.TestCase):
    def go(self, out, steal, second=0, first=100, args=("--locked", "-E", "all()", "--retries", "1")):
        """out: what the first run prints; steal: of 1000 ticks wanted meanwhile. Gives the exit code, the output and the cargo calls."""
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            (d / "out").write_text(out)
            (d / "stat").write_text("cpu  100 0 0 0 0 0 0 0 0 0\n")
            (d / "cargo").write_text(f"""#!/bin/sh
echo "$*" >> {d}/calls
if [ "$(wc -l < {d}/calls)" = 1 ]; then cat {d}/out; echo "cpu  {100 + 1000 - steal} 0 0 9 9 0 0 {steal} 0 0" > {d}/stat; exit {first}; fi
exit {second}
""")
            (d / "cargo").chmod(0o755)
            r = subprocess.run(["bash", str(SCRIPT), *args], capture_output=True, text=True,
                               env={**os.environ, "PATH": f"{d}:{os.environ['PATH']}", "BP_CI_STAT": str(d / "stat"), "RUNNER_TEMP": str(d), "BP_HEAVY": ""})
            return r.returncode, r.stdout + r.stderr, (d / "calls").read_text().splitlines()

    def test_green_runs_once(self):
        self.assertEqual(self.go("ok\n", 900, first=0)[::2], (0, ["nextest run --locked -E all() --retries 1 --no-fail-fast"]))

    def test_starved_the_failed_ones_run_again_alone(self):
        for color in (str, lambda s: s.replace("FAIL", "\x1b[31;1mFAIL\x1b[0m").replace("late", "\x1b[34mlate\x1b[0m")):
            rc, said, calls = self.go(color(FAILED), 400)
            self.assertEqual((rc, calls[1:]), (0, ["nextest run --locked --no-fail-fast --test-threads 2 -E test(=data::tests::slow) | test(=kicad::watch::tests::late)"]), said)
            self.assertIn("::warning::passed only with the machine to itself (the host withheld 40% of the processor): data::tests::slow", said)
        rc, said, _ = self.go(FAILED, 400, second=100)
        self.assertEqual(rc, 1)
        self.assertIn("::error::failed twice", said)

    def test_no_second_chance(self):
        many = "".join("  FAIL [ 1.0s] (1/40) hub::bin/hub t::n%d\n" % i for i in range(26)) + "  Summary [ 9.0s] 40 tests run: 14 passed, 26 failed\n"
        for why, out, steal in (("the machine had its processor", FAILED, 190), ("too many", many, 900), ("it did not compile", "error[E0308]: mismatched types\n", 900),
                                ("one ended another way", FAILED.replace("1 timed out", "1 timed out, 1 failed"), 900), ("no summary", FAILED.split("     Summary")[0], 900)):
            rc, said, calls = self.go(out, steal)
            self.assertEqual((rc, len(calls)), (100, 1), why + said)


if __name__ == "__main__":
    unittest.main()
