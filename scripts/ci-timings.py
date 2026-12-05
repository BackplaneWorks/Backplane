#!/usr/bin/env python3
"""Profile GitHub Actions workflow and job wall-clock timings via `gh api`.

Usage:
  scripts/ci-timings.py [--repo BackplaneWorks/Backplane] [--workflow ci.yml] [--limit 10] [--json]
  scripts/ci-timings.py --check-budgets   # exit non-zero if p50 wall-clock exceeds target budgets
"""
from __future__ import annotations

import argparse
import json
import statistics
import subprocess
import sys
from datetime import datetime

DEFAULT_WORKFLOWS = ["ci.yml", "browser-e2e.yml", "e2e-sizes.yml", "release.yml"]

# Target p50 wall-clock budgets (seconds) for completed runs.
BUDGETS_SEC = {
    "ci.yml": 600,
    "browser-e2e.yml": 600,
    "e2e-sizes.yml": 900,
}


def parse_ts(ts: str) -> datetime:
    return datetime.fromisoformat(ts.replace("Z", "+00:00"))


def gh_json(args: list[str]):
    out = subprocess.check_output(["gh", *args], text=True)
    return json.loads(out)


def percentile(values: list[int], pct: float) -> int:
    if not values:
        return 0
    s = sorted(values)
    idx = min(len(s) - 1, max(0, int(round((len(s) - 1) * pct))))
    return s[idx]


def collect_workflow(repo: str, wf: str, limit: int, include_jobs: bool) -> dict:
    # Overfetch completed runs so cancelled/skipped PR runs do not starve the requested sample size.
    per_page = min(100, max(limit * 5, 50))
    payload = gh_json([
        "api", f"repos/{repo}/actions/workflows/{wf}/runs?status=completed&per_page={per_page}",
    ])
    runs = payload.get("workflow_runs", [])
    completed = [
        r for r in runs
        if r.get("conclusion") in ("success", "failure")
        and r.get("run_started_at")
        and r.get("updated_at")
    ][:limit]
    durations = [
        max(0, int((parse_ts(r["updated_at"]) - parse_ts(r["run_started_at"])).total_seconds()))
        for r in completed
    ]
    latest_jobs = []
    if include_jobs and completed:
        rid = completed[0]["id"]
        jobs = gh_json(["api", f"repos/{repo}/actions/runs/{rid}/jobs?per_page=100"]).get("jobs", [])
        for j in jobs:
            if j.get("conclusion") == "skipped" or not j.get("started_at") or not j.get("completed_at"):
                continue
            jd = int((parse_ts(j["completed_at"]) - parse_ts(j["started_at"])).total_seconds())
            steps = []
            for s in j.get("steps", []):
                if s.get("started_at") and s.get("completed_at"):
                    sd = int((parse_ts(s["completed_at"]) - parse_ts(s["started_at"])).total_seconds())
                    if sd >= 10:
                        steps.append({"name": s["name"], "sec": sd})
            latest_jobs.append({
                "name": j["name"],
                "conclusion": j["conclusion"],
                "sec": jd,
                "steps": steps,
            })
        latest_jobs.sort(key=lambda x: x["sec"], reverse=True)

    return {
        "workflow": wf,
        "sample_count": len(completed),
        "p50_sec": int(statistics.median(durations)) if durations else 0,
        "p95_sec": percentile(durations, 0.95),
        "min_sec": min(durations) if durations else 0,
        "max_sec": max(durations) if durations else 0,
        "latest_run_id": completed[0]["id"] if completed else None,
        "latest_jobs": latest_jobs,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Profile GitHub Actions CI timings")
    ap.add_argument("--repo", default="BackplaneWorks/Backplane")
    ap.add_argument("--workflow", action="append", help="Workflow file(s) to profile")
    ap.add_argument("--limit", type=int, default=15)
    ap.add_argument("--no-jobs", action="store_true")
    ap.add_argument("--json", action="store_true", dest="as_json")
    ap.add_argument("--check-budgets", action="store_true")
    args = ap.parse_args()

    workflows = args.workflow or DEFAULT_WORKFLOWS
    results = [collect_workflow(args.repo, wf, args.limit, not args.no_jobs) for wf in workflows]

    if args.as_json:
        print(json.dumps(results, indent=2))
    else:
        for r in results:
            print(
                f"=== {r['workflow']} (n={r['sample_count']}): "
                f"p50={r['p50_sec']}s  p95={r['p95_sec']}s  min={r['min_sec']}s  max={r['max_sec']}s ==="
            )
            if r["latest_jobs"]:
                print(f"  Latest completed run {r['latest_run_id']} (slowest jobs first):")
                for j in r["latest_jobs"][:10]:
                    print(f"    {j['name']:36s} {str(j['conclusion']):8s} {j['sec']:4d}s")
                    for s in j["steps"]:
                        print(f"      - {s['name']:42s} {s['sec']:4d}s")

    if args.check_budgets:
        failed = False
        for r in results:
            budget = BUDGETS_SEC.get(r["workflow"])
            if budget is not None and r["sample_count"] > 0 and r["p50_sec"] > budget:
                print(
                    f"BUDGET EXCEEDED: {r['workflow']} p50={r['p50_sec']}s > {budget}s",
                    file=sys.stderr,
                )
                failed = True
        if failed:
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
