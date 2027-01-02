#!/usr/bin/env python3
"""scripts/ci-azure/windows.py's decisions: when the VM starts, when it ends, and that the money limit holds whatever it is doing."""
import importlib.util
import json
import pathlib
import sys
import tempfile
import unittest
import unittest.mock

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("windows", pathlib.Path(__file__).resolve().parents[2] / "scripts/ci-azure/windows.py")
az = importlib.util.module_from_spec(spec)
spec.loader.exec_module(az)
OURS = {"BP_CI_AZURE_RUNNER": "vm-1", "BP_CI_AZURE_SIZE": "s", "BP_CI_AZURE_LOCATION": "l", "BP_CI_AZURE_PRICE": "0.75", "BP_CI_AZURE_DISK_DAY": "0.65"}
CFG = {**az.DEFAULTS, **OURS, "price": 0.75}
H = 3600


class Azure(unittest.TestCase):
    def test_start(self):
        self.assertIsNone(az.decide(1000, False, None, 0, 0, CFG))
        self.assertIsNone(az.decide(1000, False, 970, 0, 0, CFG))          # our own machine may still take it
        self.assertEqual(az.decide(1000, False, 950, 0, 0, CFG), "start")
        self.assertIsNone(az.decide(1000, False, 950, 0, 9.7, CFG))        # less than half an hour of money

    def test_end(self):
        self.assertEqual(az.decide(1000, True, None, 900, 1, CFG), "renew")
        self.assertEqual(az.decide(1000, True, None, 700, 1, CFG), "stop")
        self.assertEqual(az.decide(1000, True, 990, 1000, 9.98, CFG), "stop")   # at the limit, in the middle of a job too

    def test_money(self):
        now = 100 * H
        self.assertAlmostEqual(az.spent([], now, 0.75, 0.65), 0.65)
        self.assertAlmostEqual(az.spent([[now - 2 * H, None]], now, 0.75, 0), 1.5)
        self.assertAlmostEqual(az.spent([[now - 30 * H, now - 23 * H]], now, 0.75, 0), 0.75)   # only what is in the 24 hours
        self.assertAlmostEqual(az.spent([[now - 50 * H, None]], now, 0.75, 0), 18)
        self.assertEqual(az.lease_end(0, 0, 0.75, 10), H)
        self.assertAlmostEqual(az.lease_end(0, 9.625, 0.75, 10), H / 2)
        self.assertEqual(az.lease_end(0, 11, 0.75, 10), 0)

    def test_never_over_the_limit(self):
        """A day of jobs without an end, a decision every 6 seconds: the limit holds in every 24 hours."""
        spans, now, worst = [], 1_000_000, 0
        for _ in range(3 * 86400 // 30):
            now += 30
            on = bool(spans and spans[-1][1] is None)
            used = az.spent(spans, now, CFG["price"], 0.65)
            worst = max(worst, used)
            what = az.decide(now, on, 1, now, used, CFG)
            if what == "start":
                spans.append([now, None])
            elif what == "stop":
                spans[-1][1] = now + 60   # a deallocation takes a minute
        self.assertLessEqual(worst, 10)
        self.assertGreater(worst, 9)

    def test_windows_fleet_jobs_alone(self):
        job = lambda *l, s="queued": {"labels": list(l), "status": s}   # noqa: E731
        ours = job("self-hosted", "windows", "x64", "backplane")
        self.assertEqual(az.waiting([ours, job("self-hosted", "windows", "x64", "backplane", s="in_progress"), job("bp-win-release"), job("windows-latest"),
                                     job("self-hosted", "linux", "x64", "backplane")]), [ours])
        mains = job("self-hosted", "windows", "x64", "backplane-main")
        self.assertEqual(az.waiting([ours, mains, job("self-hosted", "linux", "x64", "backplane-main")]), [ours, mains])

    def test_the_ledger(self):
        """A start and an end seen, with what they cost; read again by the next start of the program."""
        cfg = {**OURS, "BP_CI_AZURE": "1"}
        with tempfile.TemporaryDirectory() as d, unittest.mock.patch.object(az, "list_price", return_value=0.731):
            w = az.Windows(cfg, pathlib.Path(d), lambda _: None, None)
            w.seen("running", 1000.5)
            w.seen("deallocated", 1000.5 + 5400)
            lines = [json.loads(x) for x in (pathlib.Path(d) / "azure.jsonl").read_text().splitlines()]
            self.assertEqual(lines, [{"start": 1000}, {"end": 6400, "hours": 1.5, "dollars": 1.097}])
            self.assertEqual(az.Windows(cfg, pathlib.Path(d), lambda _: None, None).spans, [[1000, 6400]])

    def test_without_our_settings_nothing_starts(self):
        said = []
        with tempfile.TemporaryDirectory() as d:
            w = az.Windows({**OURS, "BP_CI_AZURE": "1", "BP_CI_AZURE_PRICE": ""}, pathlib.Path(d), said.append, None)
            w.tick([{"labels": ["self-hosted", "windows", "x64", "backplane"], "status": "queued"}], 1000)
        self.assertFalse(w.on)
        self.assertIn("BP_CI_AZURE_PRICE not set", said[0])

    def test_main_first(self):
        """The VM's runner has the pull requests' label only while no job of main waits, and GitHub is asked only when that changes."""
        calls = []

        class Hub:
            def call(self, method, path, body=None):
                calls.append((method, path.split("?")[0], body))
                if method == "DELETE":
                    raise RuntimeError("GitHub DELETE x: 404")   # it had no such label: fine
                return {"runners": [{"name": "other", "id": 1}, {"name": "vm-1", "id": 7}]}

        said = []
        with tempfile.TemporaryDirectory() as d:
            w = az.Windows(OURS, pathlib.Path(d), said.append, None, Hub())
            for yes in (False, False, True, True, False):
                w.main_first(yes)
        self.assertEqual(calls, [("GET", "actions/runners", None), ("POST", "actions/runners/7/labels", {"labels": ["backplane"]}),
                                 ("DELETE", "actions/runners/7/labels/backplane", None), ("POST", "actions/runners/7/labels", {"labels": ["backplane"]})])
        self.assertEqual(said, [])


if __name__ == "__main__":
    unittest.main()
