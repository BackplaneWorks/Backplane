#!/usr/bin/env python3
"""scripts/ci-boat/pool.py's decisions: which runs get a Boat (never a stranger's), how many, when none, and when one is deleted."""
import importlib.util
import pathlib
import re
import sys
import unittest

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("pool", pathlib.Path(__file__).resolve().parents[2] / "scripts/ci-boat/pool.py")
pool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pool)
US = {"full_name": "BackplaneWorks/Backplane", "fork": False}
PERSON = {"login": "alex", "type": "User"}


def run(**over):
    return {"event": "pull_request", "head_branch": "fix", "path": ".github/workflows/ci.yml", "head_repository": US, "actor": PERSON, "triggering_actor": PERSON, **over}


class Trust(unittest.TestCase):
    def test_ours(self):
        for r in (run(), run(event="push", head_branch="main"), run(event="workflow_dispatch", head_branch="main"), run(path=".github/workflows/ci.yml@refs/heads/main")):
            self.assertTrue(pool.trusted(r), r)

    def test_a_strangers_run_gets_no_boat(self):
        bot = {"login": "dependabot[bot]", "type": "Bot"}
        for r in (run(head_repository={"full_name": "mallory/Backplane", "fork": True}), run(head_repository={"full_name": "mallory/Backplane", "fork": False}),
                  run(head_repository={**US, "fork": True}), run(head_repository=None), run(head_repository={"full_name": US["full_name"]}), run(actor=bot),
                  run(triggering_actor=bot), run(actor={"login": "x[bot]", "type": "User"}), run(actor=None), run(event="pull_request_target"),
                  run(event="workflow_run"), run(event="issue_comment"), run(event="push", head_branch="fix"), run(event="workflow_dispatch", head_branch="fix"),
                  run(path=".github/workflows/release.yml"), run(path=".github/workflows/nightly.yml"), run(path=".github/workflows/new.yml"), run(path=None), {}):
            self.assertFalse(pool.trusted(r), r)

    def test_a_run_github_forgot_gets_no_boat(self):
        now = 1798834200   # 2027-01-01T20:10:00Z
        self.assertTrue(pool.recent({"run_started_at": "2027-01-01T20:00:00Z"}, now))
        self.assertFalse(pool.recent({"run_started_at": "2026-10-30T20:00:00Z"}, now))
        self.assertFalse(pool.recent({}, now))

    def test_the_workflows_are_the_guards(self):
        guard = (pathlib.Path(pool.__file__).resolve().parents[1] / "runner-guard.sh").read_text(encoding="utf-8")
        for w in pool.WORKFLOWS:
            self.assertIn('"$w/%s@refs/heads/main"' % w, guard)


class Queue(unittest.TestCase):
    def job(self, labels, state="queued"):
        return {"labels": labels, "status": state}

    def test_linux_fleet_jobs_alone(self):
        fleet = ["self-hosted", "linux", "x64", "backplane"]
        jobs = [self.job(fleet), self.job(["self-hosted", "Linux", "X64", "backplane"])]
        others = [self.job(fleet, "in_progress"), self.job(["self-hosted", "linux", "x64", "backplane-light"]), self.job(["self-hosted", "windows", "x64", "backplane"]),
                  self.job(["self-hosted", "macos", "arm64", "backplane"]), self.job(fleet + ["gpu"]), self.job(["ubuntu-latest"]), self.job(["bp-linux-release"]), self.job([])]
        mains = [self.job(["self-hosted", "linux", "x64", "backplane-main"])]
        others += [self.job(["self-hosted", "windows", "x64", "backplane-main"]), self.job(["backplane-main"])]
        self.assertEqual(pool.waiting(jobs + others + mains), (mains, jobs))

    def test_the_label_of_main_is_the_planners(self):
        plan = (pathlib.Path(pool.__file__).resolve().parents[1] / "ci-plan.py").read_text(encoding="utf-8")
        self.assertIn('\nMAIN = "%s"\n' % pool.MAIN, plan)
        self.assertEqual(pool.windows.MAIN, pool.MAIN)

    def test_how_many(self):
        for queued, free, alive, allowed, want in (
                ((0, 4), (0, 0), 0, True, (0, 4)), ((0, 4), (0, 3), 3, True, (0, 1)), ((0, 1), (0, 3), 3, True, (0, 0)), ((0, 9), (0, 0), 8, True, (0, 2)),
                ((0, 9), (0, 0), 12, True, (0, 0)), ((5, 9), (0, 0), 0, False, (0, 0)),
                ((6, 9), (0, 0), 0, True, (6, 4)),       # main's first
                ((6, 9), (0, 0), 6, True, (4, 0)),
                ((2, 0), (0, 5), 5, True, (2, 0)),       # a Boat that waits for a pull request's job cannot take main's
                ((0, 2), (5, 0), 5, True, (0, 2))):
            self.assertEqual(pool.starts(queued, free, alive, 10, allowed), want, (queued, free, alive))


class Money(unittest.TestCase):
    good = {"canStart": True, "nextStartDollars": 0, "planIncluded": {"vmHoursRemaining": 5000}}

    def test_refusals(self):
        cfg = dict(pool.DEFAULTS)
        self.assertIsNone(pool.refusal(self.good, 0, cfg))
        self.assertIn("cannot be read", pool.refusal(None, 0, cfg))
        self.assertIn("starts nothing", pool.refusal({**self.good, "canStart": False}, 0, cfg))
        self.assertIn("cost money", pool.refusal({**self.good, "nextStartDollars": 0.03}, 0, cfg))
        self.assertIn("reserve", pool.refusal({**self.good, "planIncluded": {"vmHoursRemaining": 299}}, 0, cfg))
        self.assertIn("reserve", pool.refusal({**self.good, "planIncluded": None}, 0, cfg))
        self.assertIn("last 24 hours", pool.refusal(self.good, 120, cfg))


class End(unittest.TestCase):
    def test_when_a_boat_goes(self):
        box = {"born": 1000, "state": "idle", "job": "hub linux"}
        self.assertIsNone(pool.over(box, 1000 + 3000, 4800, 300))
        self.assertIsNone(pool.over({"born": 1000, "state": "idle"}, 1100, 4800, 300))
        self.assertEqual(pool.over({**box, "done": True}, 1100, 4800, 300), "its job ended")
        self.assertEqual(pool.over({**box, "state": "stopped"}, 1100, 4800, 300), "it is off")
        self.assertEqual(pool.over(box, 1000 + 4801, 4800, 300), "its time is up")
        self.assertIsNone(pool.over({"born": 1000, "state": "idle"}, 1000 + 700, 4800, 300))   # its disk is still on its way
        self.assertEqual(pool.over({"born": 1000, "state": "idle"}, 1000 + 841, 4800, 300), "no job came")

    def test_docker_top_gets_the_column_it_needs(self):
        """Without the PID column docker top fails, and the timer in start.sh then ended Boats in the middle of a job."""
        start = pathlib.Path(pool.__file__).with_name("start.sh").read_text(encoding="utf-8")
        asked = re.findall(r"docker top \S+ -eo (\S+?)\)", start)
        self.assertEqual(asked, ["pid,args"])
        self.assertEqual(start.count("docker top"), 1)


if __name__ == "__main__":
    unittest.main()
