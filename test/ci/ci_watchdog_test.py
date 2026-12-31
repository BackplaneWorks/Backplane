#!/usr/bin/env python3
"""Unit tests for the embedded Python logic in .github/workflows/ci-watchdog.yml."""
import datetime
import io
import json
from pathlib import Path
import re
import textwrap
import unittest
import urllib.parse
import zipfile

import yaml


ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / ".github/workflows/ci-watchdog.yml"


def load_watchdog_module():
    doc = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))
    steps = doc["jobs"]["watchdog"]["steps"]
    run_script = steps[0]["run"]
    match = re.search(r"python3 - <<'PY'\n(.*)\n\s*PY\s*$", run_script, re.DOTALL)
    assert match is not None, "could not find embedded Python script in ci-watchdog.yml"
    source = textwrap.dedent(match.group(1))
    namespace = {"__name__": "ci_watchdog"}
    exec(compile(source, str(WORKFLOW), "exec"), namespace)
    return namespace


def iso(dt):
    return dt.astimezone(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


class FakeGitHub:
    def __init__(self, *, workflow_runs=None, pr_runs=None, jobs=None, open_prs=None,
                 prs_by_num=None, prs_by_head=None, verify_overrides=None,
                 cancel_codes=None, force_codes=None, pulls_error_heads=None,
                 jobs_error_runs=None, on_get_jobs=None, on_get_pulls_head=None):
        self.workflow_runs = dict(workflow_runs or {})
        self.pr_runs = dict(pr_runs or {})
        self.jobs = dict(jobs or {})
        self.open_prs = list(open_prs or [])
        self.prs_by_num = dict(prs_by_num or {})
        self.prs_by_head = dict(prs_by_head or {})
        self.verify_overrides = dict(verify_overrides or {})
        self.cancel_codes = dict(cancel_codes or {})
        self.force_codes = dict(force_codes or {})
        self.pulls_error_heads = dict(pulls_error_heads or {})
        self.jobs_error_runs = dict(jobs_error_runs or {})
        self.on_get_jobs = on_get_jobs
        self.on_get_pulls_head = on_get_pulls_head
        self.calls = []
        self.runs_by_id = {}
        for runs in self.workflow_runs.values():
            for r in runs:
                self.runs_by_id[r["id"]] = dict(r)
        for runs in self.pr_runs.values():
            for r in runs:
                self.runs_by_id[r["id"]] = dict(r)

    def __call__(self, method, path):
        self.calls.append((method, path))
        parsed = urllib.parse.urlparse(path)
        qs = urllib.parse.parse_qs(parsed.query)
        page = int(qs.get("page", ["1"])[0])
        start = (page - 1) * 100

        if method == "GET" and "/actions/workflows/" in parsed.path and parsed.path.endswith("/runs"):
            wf = parsed.path.split("/actions/workflows/", 1)[1].split("/runs", 1)[0]
            status = qs["status"][0]
            items = self.workflow_runs.get((wf, status), [])
            return 200, {"workflow_runs": items[start:start + 100]}

        if method == "GET" and parsed.path.endswith("/actions/runs"):
            status = qs["status"][0]
            items = self.pr_runs.get(status, [])
            return 200, {"workflow_runs": items[start:start + 100]}

        if method == "GET" and parsed.path.endswith("/jobs"):
            run_id = int(parsed.path.split("/actions/runs/", 1)[1].split("/jobs", 1)[0])
            if run_id in self.jobs_error_runs:
                return self.jobs_error_runs[run_id], {"message": "jobs failure"}
            if self.on_get_jobs is not None:
                items = self.on_get_jobs(run_id, self.jobs.get(run_id, []))
            else:
                items = self.jobs.get(run_id, [])
            return 200, {"jobs": items[start:start + 100]}

        if method == "GET" and "/pulls/" in parsed.path:
            num = int(parsed.path.rsplit("/", 1)[1])
            entry = self.prs_by_num.get(num)
            if entry is None:
                return 404, {"message": "Not Found"}
            if isinstance(entry, int):
                return entry, {"message": "API error"}
            return 200, entry

        if method == "GET" and parsed.path.endswith("/pulls"):
            if qs.get("state") == ["open"]:
                return 200, self.open_prs[start:start + 100]
            head = qs.get("head", [""])[0]
            if head in self.pulls_error_heads:
                return self.pulls_error_heads[head], {"message": "API error"}
            if self.on_get_pulls_head is not None:
                return 200, self.on_get_pulls_head(head, self.prs_by_head.get(head, []))
            return 200, self.prs_by_head.get(head, [])

        if method == "POST" and path.endswith("/cancel"):
            run_id = int(parsed.path.split("/actions/runs/", 1)[1].split("/cancel", 1)[0])
            return self.cancel_codes.get(run_id, 202), {}

        if method == "POST" and path.endswith("/force-cancel"):
            run_id = int(parsed.path.split("/actions/runs/", 1)[1].split("/force-cancel", 1)[0])
            return self.force_codes.get(run_id, 202), {}

        if method == "GET" and "/actions/runs/" in parsed.path:
            run_id = int(parsed.path.split("/actions/runs/", 1)[1])
            if run_id in self.verify_overrides:
                return self.verify_overrides[run_id]
            return 200, self.runs_by_id[run_id]

        raise AssertionError(f"unexpected request: {method} {path}")


class WatchdogTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mod = load_watchdog_module()
        cls.now = datetime.datetime(2026, 12, 31, 14, 0, 0, tzinfo=datetime.timezone.utc)

    def make_run(self, run_id, *, wf="ci.yml", event="push", branch="main", status="queued",
                 age_min=60, repo="BackplaneWorks/Backplane", prs=None, attempt=1):
        ts = iso(self.now - datetime.timedelta(minutes=age_min))
        head_repo = None
        if repo:
            owner = repo.split("/", 1)[0]
            head_repo = {"full_name": repo, "owner": {"login": owner}}
        return {
            "id": run_id,
            "path": f".github/workflows/{wf}",
            "event": event,
            "head_branch": branch,
            "head_repository": head_repo,
            "status": status,
            "run_attempt": attempt,
            "created_at": ts,
            "run_started_at": ts,
            "pull_requests": prs or [],
        }

    def make_job(self, name, *, status="queued", age_min=60, missing_ts=False):
        ts = None if missing_ts else iso(self.now - datetime.timedelta(minutes=age_min))
        return {
            "name": name,
            "status": status,
            "created_at": ts,
            "started_at": ts,
            "completed_at": None if status != "completed" else ts,
        }

    def test_healthy_main_run_is_not_cancelled(self):
        run = self.make_run(100, status="in_progress", age_min=75)
        pending = self.make_run(101, status="pending", age_min=2)
        api = FakeGitHub(
            workflow_runs={("ci.yml", "in_progress"): [run], ("ci.yml", "pending"): [pending]},
            jobs={
                100: [
                    self.make_job("hub-macos / hub build macos-latest", status="in_progress", age_min=30),
                    self.make_job("hub-macos / hub macos-latest 1/2", status="queued", age_min=20),
                ]
            },
        )
        actions, _ = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=self.now, prior_state={})
        self.assertEqual(actions, [])
        self.assertFalse(any(m == "POST" for m, _ in api.calls))

    def test_missing_job_timestamp_does_not_overstate_queue_age(self):
        run = self.make_run(105, status="in_progress", age_min=100)
        pending = self.make_run(106, status="pending", age_min=1)
        api = FakeGitHub(
            workflow_runs={("ci.yml", "in_progress"): [run], ("ci.yml", "pending"): [pending]},
            jobs={105: [self.make_job("hub-macos / hub macos-latest 2/2", status="queued", missing_ts=True)]},
        )
        actions, _ = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=self.now, prior_state={})
        self.assertEqual(actions, [])

    def test_two_stage_requires_recorded_graceful_cancel_before_force_cancel(self):
        # Even an old 1100m wedged run MUST get graceful cancel on first inspection, NOT force-cancel.
        run = self.make_run(52803362341, status="queued", age_min=1100, attempt=1)
        pending = self.make_run(52977595724, status="pending", age_min=1)
        api = FakeGitHub(
            workflow_runs={("ci.yml", "queued"): [run], ("ci.yml", "pending"): [pending]},
            jobs={52803362341: [self.make_job("hub-macos / hub macos-latest 2/2", status="queued", age_min=120)]},
        )
        # Tick 1 (empty prior_state): graceful cancel ONLY, records timestamp.
        actions1, state1 = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=self.now, prior_state={})
        self.assertEqual([(a[0], a[1]) for a in actions1], [(52803362341, "cancelled")])
        self.assertIn("52803362341:1", state1["cancelled"])
        self.assertEqual([p for m, p in api.calls if m == "POST"], [
            "/repos/BackplaneWorks/Backplane/actions/runs/52803362341/cancel",
        ])

        # Tick 2 only 5m later (< 15m wait): STILL graceful cancel, NOT force-cancel.
        api.calls.clear()
        t2 = self.now + datetime.timedelta(minutes=5)
        actions2, state2 = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=t2, prior_state=state1)
        self.assertEqual([(a[0], a[1]) for a in actions2], [(52803362341, "cancelled")])
        self.assertEqual([p for m, p in api.calls if m == "POST"], [
            "/repos/BackplaneWorks/Backplane/actions/runs/52803362341/cancel",
        ])

        # Tick 3 20m after Tick 1 (>= 15m wait): NOW escalates to force-cancel after live revalidation.
        api.calls.clear()
        t3 = self.now + datetime.timedelta(minutes=20)
        actions3, _ = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=t3, prior_state=state2)
        self.assertEqual([(a[0], a[1]) for a in actions3], [(52803362341, "force-cancelled")])
        self.assertEqual([p for m, p in api.calls if m == "POST"], [
            "/repos/BackplaneWorks/Backplane/actions/runs/52803362341/force-cancel",
        ])

    def test_old_pr_run_just_closed_gets_graceful_cancel_first_never_force(self):
        # 42-minute-old PR run whose PR closed 1s ago: MUST receive graceful cancel on first inspection.
        pr_run = self.make_run(450, wf="browser-e2e.yml", event="pull_request", branch="fix/just-closed",
                               status="in_progress", age_min=42, prs=[{"number": 99}])
        api = FakeGitHub(
            pr_runs={"in_progress": [pr_run]},
            prs_by_num={99: {"number": 99, "state": "closed"}},
        )
        actions, state = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=self.now, prior_state={})
        self.assertEqual([(a[0], a[1]) for a in actions], [(450, "cancelled")])
        self.assertIn("450:1", state["cancelled"])
        self.assertEqual([p for m, p in api.calls if m == "POST"], [
            "/repos/BackplaneWorks/Backplane/actions/runs/450/cancel",
        ])

    def test_revalidation_aborts_when_queued_job_starts_running_or_pr_reopens(self):
        # Case A: main job was queued on first list, then started running before revalidation -> abort!
        run = self.make_run(500, status="queued", age_min=130, attempt=1)
        pending = self.make_run(501, status="pending", age_min=1)
        job_fetches = [0]

        def evolving_jobs(_rid, _default):
            job_fetches[0] += 1
            if job_fetches[0] == 1:
                return [self.make_job("hub-macos / hub macos-latest 2/2", status="queued", age_min=100)]
            return [self.make_job("hub-macos / hub macos-latest 2/2", status="in_progress", age_min=0)]

        prior = {"500:1": iso(self.now - datetime.timedelta(minutes=25))}
        api_main = FakeGitHub(
            workflow_runs={("ci.yml", "queued"): [run], ("ci.yml", "pending"): [pending]},
            on_get_jobs=evolving_jobs,
        )
        actions_main, _ = self.mod["run_watchdog"](api_main, "BackplaneWorks/Backplane", now=self.now, prior_state=prior)
        self.assertEqual(actions_main, [])
        self.assertFalse(any(m == "POST" for m, _ in api_main.calls))

        # Case B: two runs share the same head branch; PR reopens before second run is checked -> second run NOT cancelled!
        pr1 = self.make_run(510, wf="browser-e2e.yml", event="pull_request", branch="feat/reopen", status="queued", age_min=20)
        pr2 = self.make_run(511, wf="e2e-sizes.yml", event="pull_request", branch="feat/reopen", status="queued", age_min=20)
        head_queries = [0]

        def evolving_head(_head, _default):
            head_queries[0] += 1
            # First two queries (initial + revalidate for pr1) see closed; third query (pr2) sees reopened!
            if head_queries[0] <= 2:
                return [{"number": 77, "state": "closed"}]
            return [{"number": 77, "state": "open"}]

        api_pr = FakeGitHub(
            pr_runs={"queued": [pr1, pr2]},
            on_get_pulls_head=evolving_head,
        )
        actions_pr, _ = self.mod["run_watchdog"](api_pr, "BackplaneWorks/Backplane", now=self.now, prior_state={})
        self.assertEqual([(a[0], a[1]) for a in actions_pr], [(510, "cancelled")])

    def test_verify_503_attempt_change_and_403_fail_closed(self):
        run = self.make_run(210, status="queued", age_min=200, attempt=1)
        pending = self.make_run(211, status="pending", age_min=1)
        prior = {"210:1": iso(self.now - datetime.timedelta(minutes=25))}

        api_503 = FakeGitHub(
            workflow_runs={("ci.yml", "queued"): [run], ("ci.yml", "pending"): [pending]},
            jobs={210: [self.make_job("hub-macos / hub macos-latest 2/2", status="queued", age_min=120)]},
            verify_overrides={210: (503, {"message": "Service Unavailable"})},
        )
        actions, _ = self.mod["run_watchdog"](api_503, "BackplaneWorks/Backplane", now=self.now, prior_state=prior)
        self.assertEqual([(a[0], a[1]) for a in actions], [(210, "error")])
        self.assertFalse(any(m == "POST" for m, _ in api_503.calls))

        rerun = dict(run, run_attempt=2)
        api_rerun = FakeGitHub(
            workflow_runs={("ci.yml", "queued"): [run], ("ci.yml", "pending"): [pending]},
            jobs={210: [self.make_job("hub-macos / hub macos-latest 2/2", status="queued", age_min=120)]},
            verify_overrides={210: (200, rerun)},
        )
        actions2, _ = self.mod["run_watchdog"](api_rerun, "BackplaneWorks/Backplane", now=self.now, prior_state=prior)
        self.assertEqual(actions2, [])
        self.assertFalse(any(m == "POST" for m, _ in api_rerun.calls))

        api_403 = FakeGitHub(
            workflow_runs={("ci.yml", "queued"): [run], ("ci.yml", "pending"): [pending]},
            jobs={210: [self.make_job("hub-macos / hub macos-latest 2/2", status="queued", age_min=120)]},
            cancel_codes={210: 403},
        )
        actions3, state3 = self.mod["run_watchdog"](api_403, "BackplaneWorks/Backplane", now=self.now, prior_state={})
        self.assertEqual([(a[0], a[1]) for a in actions3], [(210, "error")])
        self.assertNotIn("210:1", state3["cancelled"])

    def test_500_open_pr_runs_stay_far_under_api_budget(self):
        open_prs = [
            {"number": i + 1, "head": {"ref": f"feat-{i}", "repo": {"full_name": "BackplaneWorks/Backplane", "owner": {"login": "BackplaneWorks"}}}}
            for i in range(50)
        ]
        many_open_runs = [
            self.make_run(1000 + i, wf="browser-e2e.yml", event="pull_request",
                          branch=f"feat-{i % 50}", status="queued", age_min=15,
                          prs=[{"number": (i % 50) + 1}])
            for i in range(500)
        ]
        api = FakeGitHub(pr_runs={"queued": many_open_runs}, open_prs=open_prs)
        actions, _ = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=self.now, prior_state={})
        self.assertEqual(actions, [])
        # Fast-skip via open-PR snapshot keeps total requests tiny (< 30, vs 518 without it!).
        self.assertLess(len(api.calls), 30)

    def test_main_wedge_found_behind_backlog_and_dry_run_makes_no_posts(self):
        bad_run = self.make_run(301, status="queued", age_min=200)
        wedged_run = self.make_run(302, status="queued", age_min=200)
        pending = self.make_run(303, status="pending", age_min=1)
        api = FakeGitHub(
            workflow_runs={("ci.yml", "queued"): [bad_run, wedged_run], ("ci.yml", "pending"): [pending]},
            jobs={302: [self.make_job("hub-macos / hub macos-latest 2/2", status="queued", age_min=120)]},
            jobs_error_runs={301: 500},
        )
        actions, _ = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", dry_run=True, now=self.now, prior_state={})
        self.assertEqual([(a[0], a[1]) for a in actions], [(302, "dry-run")])
        self.assertFalse(any(m == "POST" for m, _ in api.calls))

    def test_load_prior_state_validates_provenance_and_fails_closed_on_corruption(self):
        buf = io.BytesIO()
        recent_iso = iso(self.now - datetime.timedelta(minutes=30))
        stale_iso = iso(self.now - datetime.timedelta(hours=30))
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("ci-watchdog-state.json", json.dumps({
                "cancelled": {"100:1": recent_iso, "101:1": stale_iso, "badkey": recent_iso},
                "pr_cursor": 42,
            }))
        zip_bytes = buf.getvalue()

        trusted_run = {
            "id": 9002,
            "path": ".github/workflows/ci-watchdog.yml",
            "event": "schedule",
            "head_branch": "main",
            "head_repository": {"full_name": "BackplaneWorks/Backplane"},
            "repository": {"full_name": "BackplaneWorks/Backplane"},
        }
        untrusted_runs = [
            # Fork repo
            {**trusted_run, "id": 9001, "head_repository": {"full_name": "mallory/Backplane"}},
            # Untrusted event
            {**trusted_run, "id": 9003, "event": "pull_request"},
            # Wrong branch
            {**trusted_run, "id": 9004, "head_branch": "feat/x"},
            # Missing head_repository
            {**trusted_run, "id": 9005, "head_repository": None},
        ]

        def untrusted_only_api(method, path):
            if "/actions/workflows/ci-watchdog.yml/runs" in path:
                return 200, {"workflow_runs": untrusted_runs}
            raise AssertionError(f"should never fetch artifacts for untrusted runs: {path}")

        self.assertEqual(
            self.mod["load_prior_state"](untrusted_only_api, "BackplaneWorks/Backplane", self.now),
            {"cancelled": {}, "pr_cursor": 0},
        )

        def mixed_api(method, path):
            if "/actions/workflows/ci-watchdog.yml/runs" in path:
                return 200, {"workflow_runs": untrusted_runs + [trusted_run]}
            if "/actions/runs/9002/artifacts" in path:
                return 200, {"artifacts": [{"id": 77, "name": "ci-watchdog-state", "expired": False}]}
            if path.endswith("/actions/artifacts/77/zip"):
                return 200, zip_bytes
            raise AssertionError(path)

        loaded = self.mod["load_prior_state"](mixed_api, "BackplaneWorks/Backplane", self.now)
        self.assertEqual(loaded, {"cancelled": {"100:1": recent_iso}, "pr_cursor": 42})

        def corrupt_api(method, path):
            if "/actions/workflows/ci-watchdog.yml/runs" in path:
                return 200, {"workflow_runs": [trusted_run]}
            if "/actions/runs/9002/artifacts" in path:
                return 200, {"artifacts": [{"id": 77, "name": "ci-watchdog-state", "expired": False}]}
            if path.endswith("/actions/artifacts/77/zip"):
                return 200, b"not-a-zip"
            raise AssertionError(path)

        self.assertEqual(
            self.mod["load_prior_state"](corrupt_api, "BackplaneWorks/Backplane", self.now),
            {"cancelled": {}, "pr_cursor": 0},
        )

    def test_pr_cursor_rotates_past_persistent_409s_and_budget_preserves_state(self):
        # 41 closed PR runs where 1..40 persistently return 409; Tick 2 MUST rotate to run 41!
        runs = [
            self.make_run(i, wf="browser-e2e.yml", event="pull_request", branch=f"fix/p{i}",
                          status="queued", age_min=30, prs=[{"number": i}])
            for i in range(1, 42)
        ]
        api = FakeGitHub(
            pr_runs={"queued": runs},
            prs_by_num={i: {"number": i, "state": "closed"} for i in range(1, 42)},
            cancel_codes={i: 409 for i in range(1, 41)},
        )
        actions1, state1 = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=self.now, prior_state={}, max_actions=40, max_requests=500)
        self.assertEqual(len(actions1), 40)
        self.assertEqual(state1["pr_cursor"], 40)

        actions2, _ = self.mod["run_watchdog"](api, "BackplaneWorks/Backplane", now=self.now, prior_state=state1, max_actions=5, max_requests=500)
        self.assertEqual(actions2[0][0], 41)
        self.assertEqual(actions2[0][1], "cancelled")

        # Partial scan due to tiny request budget MUST retain unexpired cancellation history for uninspected runs.
        prior_iso = iso(self.now - datetime.timedelta(minutes=25))
        _, state_budget = self.mod["run_watchdog"](
            api, "BackplaneWorks/Backplane", now=self.now,
            prior_state={"cancelled": {"9999:1": prior_iso}, "pr_cursor": 0},
            max_requests=3,
        )
        self.assertEqual(state_budget["cancelled"].get("9999:1"), prior_iso)


if __name__ == "__main__":
    unittest.main()
