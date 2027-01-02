#!/usr/bin/env python3
"""scripts/ci-boat/pool.py's decisions: which runs get a Boat (never a stranger's), how many, when none, and when one is deleted."""
import concurrent.futures
import importlib.util
import json
import pathlib
import re
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock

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
        """(main, others, make) for (queued, coming), Boats on with their disk, parked ones, in the making, with a job, starts left."""
        for queued, coming, running, parked, making, active, left, want in (
                ((0, 0), (0, 0), 0, 0, 0, 0, 99, (0, 0, 4)),        # nothing waits: some are made ready, four at once
                ((0, 0), (0, 0), 0, 4, 2, 0, 99, (0, 0, 0)),
                ((0, 2), (0, 0), 0, 6, 0, 0, 99, (0, 2, 2)),        # two go, two are made in their place
                ((3, 5), (0, 0), 0, 6, 0, 0, 99, (3, 3, 4)),        # main's first
                ((3, 5), (3, 4), 0, 6, 0, 7, 99, (0, 1, 1)),
                ((3, 5), (0, 0), 0, 6, 0, 8, 99, (2, 0, 2)),        # no more than BP_CI_BOATS with a job
                ((0, 3), (0, 0), 1, 0, 0, 0, 99, (0, 1, 4)),        # one just made is not stopped first
                ((0, 3), (0, 0), 1, 5, 0, 0, 1, (0, 3, 1)),         # one start left: one is made
                ((0, 3), (0, 0), 0, 5, 0, 0, 0, (0, 3, 0)),         # none left: those that stand ready still go, a resume is no start
                ((2, 0), (0, 5), 0, 6, 0, 5, 99, (2, 0, 2))):       # a Boat given to a pull request's job cannot take main's
            self.assertEqual(pool.plan(queued, coming, running, parked, making, active, 10, 6, left, True), want, (queued, coming, running, parked))
        self.assertEqual(pool.plan((5, 5), (0, 0), 1, 5, 0, 0, 10, 6, 99, False), (0, 0, 0))


class FakeBoat:
    """What the pool asks of Boat and GitHub, answered from memory."""

    def __init__(self):
        self.boxes, self.calls, self.base, self.runners, self.made = {}, [], "base-1", 0, 0

    def boat(self, *args, timeout=0):
        what, box = args[0], args[1] if len(args) > 1 else ""
        self.calls.append(args)
        if what == "new":
            self.made += 1
            box = "bx_%d" % self.made
            self.boxes[box] = {"id": box, "name": args[args.index("--name") + 1], "state": "idle", "createdAt": "2027-01-01T20:00:00Z"}
            return json.dumps({"id": box})
        if what in ("stop", "resume"):
            self.boxes[box]["state"] = "stopped" if what == "stop" else "idle"
        if what == "delete":
            del self.boxes[box]
        if what == "files":
            raise RuntimeError("inbound_closed")   # as Boat answers for one that takes no connections
        if what == "exec":
            assert self.boxes[box]["state"] == "idle"
        return json.dumps({"snapshots": {"named": [{"name": "bp-ci-base", "snapshotId": self.base}]}, "list": {"sandboxes": list(self.boxes.values())}, "exec": {"stdout": "here", "exitCode": 0},
                           "info": {"sandbox": self.boxes.get(box)}, "limits": Money.good, "usage": {"seconds": 360}}.get(what, {}))

    def call(self, method, path, body=None):
        self.calls.append((method, path, body))
        if path.startswith("actions/jobs/"):
            return {"status": "completed"}
        self.runners += 1
        return {"runner": {"id": self.runners}, "encoded_jit_config": "once"}


class Life(unittest.TestCase):
    def test_from_the_base_to_one_job_to_nothing(self):
        fake, jobs = FakeBoat(), []
        with tempfile.TemporaryDirectory() as d, unittest.mock.patch.multiple(pool, boat=fake.boat, STATE=pathlib.Path(d), log=lambda *_: None):
            def start():
                p = pool.Pool({**pool.DEFAULTS, **pool.windows.DEFAULTS, "BP_CI_READY": "2"})
                p.gh, p.jobs = fake, lambda: jobs
                return p

            def ticks(p, n=4):
                for _ in range(n):
                    p.tick(time.time())
                    concurrent.futures.wait([*p.making, *p.parking, *p.giving])

            p = start()
            ticks(p)
            self.assertEqual([b["state"] for b in fake.boxes.values()], ["stopped", "stopped"])   # two stand ready
            self.assertFalse([c for c in fake.calls if "generate-jitconfig" in str(c)])             # with nothing of ours on them
            jobs.append({"id": 1, "run_id": 5, "name": "hub linux", "status": "queued", "labels": ["self-hosted", "linux", "x64", "backplane-main"]})
            p = start()                                                                             # the program was started again: they still count
            ticks(p, 1)
            used = next(x for x in fake.boxes.values() if x["state"] == "idle")
            self.assertEqual(next(c for c in fake.calls if "generate-jitconfig" in str(c))[2]["labels"], ["self-hosted", "linux", "x64", "backplane-main"])
            self.assertNotIn(used["id"], str(json.loads((pathlib.Path(d) / "boats-now.json").read_text())["parked"]))
            jobs[0].update(status="in_progress", runner_name=used["name"][len("bp-ci-"):])
            ticks(p)
            self.assertIn(used["id"], fake.boxes)
            p = start()                                                                             # again, in the middle of the job: it goes on
            ticks(p, 2)
            self.assertIn(used["id"], fake.boxes)
            # its job ended and it switched itself off, while this program was not there: erased, not taken for one that is ready
            used["state"] = "stopped"
            fake.boxes["bx_x"] = {"id": "bx_x", "name": "bp-ci-boat-x", "state": "stopped"}          # one nobody wrote down
            jobs.clear()
            p = start()
            ticks(p)
            self.assertNotIn(used["id"], fake.boxes)
            self.assertNotIn("bx_x", fake.boxes)
            self.assertNotIn(("resume", "bx_x"), [c[:2] for c in fake.calls])
            self.assertEqual(sum(c[:2] == ("resume", used["id"]) for c in fake.calls), 1)
            self.assertEqual([b["state"] for b in fake.boxes.values()], ["stopped", "stopped"])
            # three quarters of the day's hours are used: a pull request's job waits for our own machine, main's gets a Boat, whatever its label
            with unittest.mock.patch.object(p, "used", return_value=100):
                jobs.append({"id": 2, "run_id": 6, "name": "hub linux", "status": "queued", "labels": ["self-hosted", "linux", "x64", "backplane"], "of_main": False})
                n = sum(c[0] == "resume" for c in fake.calls)
                ticks(p, 2)
                self.assertEqual(sum(c[0] == "resume" for c in fake.calls), n)
                jobs[0]["of_main"] = True
                ticks(p, 2)
                self.assertEqual(sum(c[0] == "resume" for c in fake.calls), n + 1)
                took = next(b for b in fake.boxes.values() if b["state"] == "idle")
                jobs[0].update(status="completed", runner_name=took["name"][len("bp-ci-"):])
                ticks(p, 5)
                jobs.clear()
                ticks(p, 3)
            self.assertEqual([b["state"] for b in fake.boxes.values()], ["stopped", "stopped"])
            # they stood too long: both are woken and stopped again, none is made or given away for it
            made, given = fake.made, sum("generate-jitconfig" in str(c) for c in fake.calls)
            for b in p.parked:
                b["stood"] -= pool.STANDS + 5
            n = sum(c[0] == "resume" for c in fake.calls)
            ticks(p, 3)
            self.assertEqual(sum(c[0] == "resume" for c in fake.calls), n + 2)
            self.assertEqual([b["state"] for b in fake.boxes.values()], ["stopped", "stopped"])
            self.assertEqual((fake.made, sum("generate-jitconfig" in str(c) for c in fake.calls)), (made, given))
            # a new base: what was made from the old one goes
            old, fake.base, p.base_at = set(fake.boxes), "base-2", 0
            ticks(p, 6)
            self.assertFalse(old & set(fake.boxes))
            self.assertEqual(len(fake.boxes), 2)


class Money(unittest.TestCase):
    good = {"canStart": True, "nextStartDollars": 0, "planIncluded": {"vmHoursRemaining": 5000}, "starts": {"hour": {"limit": 352, "remaining": 40, "used": 312}, "unlimited": False}}

    def test_what_fails_again_and_again_waits_longer(self):
        with tempfile.TemporaryDirectory() as d, unittest.mock.patch.object(pool, "STATE", pathlib.Path(d)):
            p = pool.Pool({**pool.settings(), "BP_CI_AZURE": "0"})
            waits = []
            for why in ("x", "x", "rate_limited", "x") + ("x",) * 9:
                f = concurrent.futures.Future()
                f.set_result((None, RuntimeError(why)))
                p.giving[f] = ({"name": "b"}, False)
                p.arrived(1000)
                waits.append(p.paused - 1000)
            self.assertEqual(waits[:4], [30, 60, 20, 120])
            self.assertEqual(waits[-1], 1800)

    def test_a_command_that_hangs_is_not_told(self):
        with unittest.mock.patch.object(pool.subprocess, "run", side_effect=subprocess.TimeoutExpired(["boat", "secret"], 1)), self.assertRaises(RuntimeError) as e:
            pool.boat("exec", "bx_1", "secret")
        self.assertNotIn("secret", str(e.exception))

    def test_which_stand_too_long(self):
        b = lambda name, stood, on=False: {"name": name, "stood": stood, "on": on}   # noqa: E731
        parked = [b("new", 900), b("old", 100), b("older", 50), b("oldest", 10), b("on", 0, True)]
        self.assertEqual([x["name"] for x in pool.stale(parked, 1000, 0)], ["oldest", "older"])
        self.assertEqual([x["name"] for x in pool.stale(parked, 1000, 1)], ["oldest"])
        self.assertEqual(pool.stale(parked, 1000, 3), [])

    def test_refusals(self):
        cfg = dict(pool.DEFAULTS)
        self.assertIsNone(pool.refusal(self.good, 0, cfg))
        self.assertIn("cannot be read", pool.refusal(None, 0, cfg))
        self.assertIn("starts nothing", pool.refusal({**self.good, "canStart": False}, 0, cfg))
        full = {**self.good, "starts": {"day": {"remaining": 900}, "hour": {"remaining": 0}, "unlimited": False}}
        self.assertIsNone(pool.refusal({**full, "canStart": False}, 0, cfg))      # nothing is made then (plan), and what stands ready still goes
        self.assertEqual(pool.starts_left(full), (0, "hour"))
        self.assertEqual(pool.starts_left(self.good), (40, "hour"))
        self.assertEqual(pool.starts_left(None)[0], 0)
        self.assertIn("cost money", pool.refusal({**self.good, "nextStartDollars": 0.03}, 0, cfg))
        self.assertIn("reserve", pool.refusal({**self.good, "planIncluded": {"vmHoursRemaining": 299}}, 0, cfg))
        self.assertIn("reserve", pool.refusal({**self.good, "planIncluded": None}, 0, cfg))
        self.assertIn("last 24 hours", pool.refusal(self.good, 120, cfg))
        self.assertEqual([pool.mains_alone(u, cfg) for u in (0, 89, 90, 120)], [False, False, True, True])


class End(unittest.TestCase):
    def test_when_a_boat_goes(self):
        box = {"born": 1000, "state": "idle", "job": "hub linux"}
        self.assertIsNone(pool.over(box, 1000 + 3000, 4800, 300))
        self.assertIsNone(pool.over({"born": 1000, "state": "idle"}, 1100, 4800, 300))
        self.assertEqual(pool.over({**box, "done": True}, 1100, 4800, 300), "its job ended")
        self.assertEqual(pool.over({**box, "state": "stopped"}, 1100, 4800, 300), "it is off")
        self.assertEqual(pool.over(box, 1000 + 4801, 4800, 300), "its time is up")
        self.assertEqual(pool.over({"born": 1000, "state": "idle"}, 1000 + 421, 4800, 300), "no job came")

    def test_docker_top_gets_the_column_it_needs(self):
        """Without the PID column docker top fails, and the timer in start.sh then ended Boats in the middle of a job."""
        start = pathlib.Path(pool.__file__).with_name("start.sh").read_text(encoding="utf-8")
        asked = re.findall(r"docker top \S+ -eo (\S+?)\)", start)
        self.assertEqual(asked, ["pid,args"])
        self.assertEqual(start.count("docker top"), 1)


if __name__ == "__main__":
    unittest.main()
