#!/usr/bin/env bash
# Regression tests for GitHub Actions workflow hygiene and self-hosted runner security guardrails.
# Run locally or from ci.yml `author` job.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)

# CHECK_WORKFLOWS_ROOT: check the .github of another tree (test/ci/check_workflows_mutation_test.sh: copies with one thing broken)
python3 - "${CHECK_WORKFLOWS_ROOT:-$ROOT}" <<'PY'
import glob
import os
import re
import sys

root = sys.argv[1]
wf_dir = os.path.join(root, ".github", "workflows")
files = sorted(glob.glob(os.path.join(wf_dir, "*.yml")) + glob.glob(os.path.join(wf_dir, "*.yaml")))
assert files, f"no workflow files in {wf_dir}"

try:
    import yaml  # type: ignore
except ImportError:
    yaml = None

errors = []

# anything that can only be one of our machines
SELF_HOSTED_TOKENS = ("self-hosted", "bp-mac", "bp-win", "bp-linux", "backplane", "RELEASE_", "NIGHTLY_", "TESTFLIGHT_")
# where a routed job may run: our labels from the plan job's outputs, or GitHub's image
ROUTED = [
    r"\$\{\{ fromJSON\(needs\.plan\.outputs\.on_(linux|macos|windows) \|\| '\"[a-z0-9.-]+\"'\) \}\}",
    r"\$\{\{ fromJSON\(matrix\.runner \|\| format\('\"\{0\}\"', matrix\.os\)\) \}\}",
    r"\$\{\{ fromJSON\(inputs\.runner \|\| format\('\"\{0\}\"', inputs\.os\)\) \}\}",
]
# the workflows that name our runners outright, and so may never be started by anything a stranger can cause
OURS_ONLY = {"testflight.yml"}
UNTRUSTED_EVENTS = {"pull_request", "pull_request_target", "workflow_run", "issue_comment", "issues", "discussion", "discussion_comment", "fork", "watch"}

def events(doc):
    t = doc.get("on", doc.get(True))
    if isinstance(t, dict):
        return set(t)
    if isinstance(t, list):
        return set(t)
    return {t} if isinstance(t, str) else set()

for path in files:
    rel = os.path.relpath(path, root)
    text = open(path, encoding="utf-8").read()

    # 1. Valid YAML (when PyYAML is installed, which Ubuntu/macOS runners and dev boxes have)
    doc = None
    if yaml is not None:
        try:
            doc = yaml.safe_load(text)
        except Exception as exc:
            errors.append(f"{rel}: invalid YAML: {exc}")
            continue
        if not isinstance(doc, dict):
            errors.append(f"{rel}: top-level YAML must be a mapping")
            continue

    # PyYAML parses unquoted `on:` as boolean True
    triggers = None
    if doc is not None:
        triggers = doc.get("on", doc.get(True))
    has_pr = False
    if isinstance(triggers, dict):
        has_pr = "pull_request" in triggers or "pull_request_target" in triggers
    elif isinstance(triggers, list):
        has_pr = "pull_request" in triggers or "pull_request_target" in triggers
    elif isinstance(triggers, str):
        has_pr = triggers in ("pull_request", "pull_request_target")
    else:
        has_pr = bool(re.search(r"(?m)^\s+pull_request(_target)?:", text))

    # 2. Every PR-triggered workflow must configure concurrency cancellation
    if has_pr:
        if doc is not None:
            conc = doc.get("concurrency")
            if not isinstance(conc, dict) or not conc.get("group") or "cancel-in-progress" not in conc:
                errors.append(f"{rel}: pull_request workflow must define concurrency.group and cancel-in-progress")
        elif "concurrency:" not in text or "cancel-in-progress:" not in text:
            errors.append(f"{rel}: pull_request workflow must define concurrency and cancel-in-progress")

        # 3. Public-repo security invariant: a workflow a pull request starts never names one of our runners. ci.yml (and ci-hub.yml, which it
        #    calls) may take the labels scripts/ci-plan.py hands out, in exactly the forms below; nothing else may.
        for lineno, line in enumerate(text.splitlines(), 1):
            stripped = line.strip()
            if stripped.startswith("#"):
                continue
            if re.match(r"runs-on\s*:", stripped):
                if any(tok in stripped for tok in SELF_HOSTED_TOKENS):
                    errors.append(f"{rel}:{lineno}: PR workflow must never name a self-hosted runner: {stripped}")
                if "fromJSON" in stripped and os.path.basename(path) != "ci.yml":
                    errors.append(f"{rel}:{lineno}: only ci.yml routes jobs with scripts/ci-plan.py: {stripped}")

    # 4. No duplicate entries inside dorny/paths-filter blocks
    if doc is not None and isinstance(doc.get("jobs"), dict):
        for jname, job in doc["jobs"].items():
            if not isinstance(job, dict):
                continue
            for step in job.get("steps") or []:
                if not isinstance(step, dict):
                    continue
                uses = str(step.get("uses", ""))
                if uses.startswith("dorny/paths-filter@"):
                    filters_raw = (step.get("with") or {}).get("filters", "")
                    if filters_raw and yaml is not None:
                        fdoc = yaml.safe_load(filters_raw)
                        if isinstance(fdoc, dict):
                            for fname, patterns in fdoc.items():
                                if isinstance(patterns, list):
                                    seen = set()
                                    for p in patterns:
                                        if p in seen:
                                            errors.append(f"{rel}: job {jname} filter '{fname}' has duplicate path '{p}'")
                                        seen.add(p)

# 5. The routing forms, the plan job, and the workflows that are ours only (needs PyYAML, as CI has)
if yaml is not None:
    docs = {os.path.basename(p): yaml.safe_load(open(p, encoding="utf-8")) for p in files}
    for name, doc in docs.items():
        ev = events(doc)
        # pull_request_target runs with the base repository's token and secrets on a stranger's say-so: not in this repository
        if "pull_request_target" in ev:
            errors.append(f"{name}: pull_request_target is not used in this repository")
        for jname, job in (doc.get("jobs") or {}).items():
            ro = job.get("runs-on") if isinstance(job, dict) else None
            if ro is None:
                continue
            flat = " ".join(map(str, ro)) if isinstance(ro, list) else str(ro)
            literal = any(tok in flat for tok in ("self-hosted", "backplane", "TESTFLIGHT_"))
            if literal and name not in OURS_ONLY:
                errors.append(f"{name}: job {jname} names a self-hosted runner outright; only {sorted(OURS_ONLY)} may")
            if "fromJSON" in flat:
                if name not in ("ci.yml", "ci-hub.yml"):
                    errors.append(f"{name}: job {jname}: only ci.yml and ci-hub.yml route with scripts/ci-plan.py")
                elif not any(re.fullmatch(r, flat) for r in ROUTED):
                    errors.append(f"{name}: job {jname}: runs-on is not one of the routed forms: {flat}")
    # 6. A run for main is never cancelled mid-flight by the next push, and push workflows group by ref (never per-commit/per-run keys) so queued pushes collapse
    for name, doc in docs.items():
        conc = doc.get("concurrency")
        if "push" in events(doc) and isinstance(conc, dict):
            if conc.get("cancel-in-progress") is True:
                errors.append(f"{name}: a push starts this workflow, and cancel-in-progress: true would cancel a run for main; cancel for pull requests only")
            grp = str(conc.get("group", ""))
            for bad_key in ("github.sha", "github.run_id", "github.event.after"):
                if bad_key in grp:
                    errors.append(f"{name}: push workflow concurrency.group uses {bad_key} (each push gets its own group and queues unboundedly); group by github.ref instead")
    # 7. The hub's tests: GitHub's machines take the archive and the shards and are never routed; ours take the one job that builds and tests in place
    hub = (docs.get("ci-hub.yml") or {}).get("jobs") or {}
    for jname in ("build", "test"):
        job = hub.get(jname) or {}
        if str(job.get("if", "")).strip() != "inputs.runner == ''" or job.get("runs-on") != "${{ inputs.os }}":
            errors.append(f"ci-hub.yml: job {jname} is the GitHub-hosted path: if inputs.runner == '' and runs-on inputs.os")
    local = hub.get("local") or {}
    if str(local.get("if", "")).strip() != "inputs.runner != ''":
        errors.append("ci-hub.yml: job local is our machines' path: if inputs.runner != ''")
    if any("artifact" in str(s.get("uses", "")) for s in local.get("steps") or []):
        errors.append("ci-hub.yml: job local builds and tests in place; it uploads and downloads nothing")
    # 8. TestFlight: the app's tests run before the archive, so a broken tree spends no build number
    runs = [str(s.get("run", "")) for j in ((docs.get("testflight.yml") or {}).get("jobs") or {}).values() for s in j.get("steps") or []]
    tests = [i for i, r in enumerate(runs) if "scripts/mobile/ios-unit-tests.sh" in r]
    arch = [i for i, r in enumerate(runs) if "scripts/ios-archive.sh" in r]
    if not tests or not arch or tests[0] > arch[0]:
        errors.append("testflight.yml: scripts/mobile/ios-unit-tests.sh must run before scripts/ios-archive.sh")
    for name in OURS_ONLY:
        doc = docs.get(name)
        if doc is None:
            errors.append(f"{name}: missing")
            continue
        bad = events(doc) & UNTRUSTED_EVENTS
        if bad:
            errors.append(f"{name}: runs on our signing machine and must not be started by {sorted(bad)}")
        for jname, job in (doc.get("jobs") or {}).items():
            if "github.repository == 'BackplaneWorks/Backplane'" not in str(job.get("if", "")):
                errors.append(f"{name}: job {jname} must be limited to this repository (if: github.repository == ...)")
    ci = docs.get("ci.yml") or {}
    plan = (ci.get("jobs") or {}).get("plan") or {}
    if plan.get("runs-on") != "ubuntu-latest":
        errors.append("ci.yml: the plan job decides who gets our runners and must itself run on ubuntu-latest")
    for jname, job in (ci.get("jobs") or {}).items():
        # what reaches matrix.runner and ci-hub.yml's `runner` input is the plan job's output and nothing else
        for inc in ((job.get("strategy") or {}).get("matrix") or {}).get("include") or []:
            v = inc.get("runner")
            if v is not None and not re.fullmatch(r"\$\{\{ needs\.plan\.outputs\.on_(linux|macos|windows) \}\}", str(v)):
                errors.append(f"ci.yml: job {jname}: matrix `runner` must be a plan output: {v}")
        w = job.get("with") or {}
        v = w.get("runner")
        if job.get("uses") and v is not None and not re.fullmatch(r"\$\{\{ needs\.plan\.outputs\.on_(linux|macos|windows) \}\}", str(v)):
            errors.append(f"ci.yml: job {jname}: `runner` passed to {job['uses']} must be a plan output: {v}")
        if jname not in ("plan", "check") and "plan" not in (job.get("needs") or []) and job.get("uses"):
            errors.append(f"ci.yml: job {jname} must need plan")
    check = (ci.get("jobs") or {}).get("check") or {}
    missing = set(ci.get("jobs") or {}) - {"check"} - set(check.get("needs") or [])
    if missing:
        errors.append(f"ci.yml: the check job must need every other job; missing: {sorted(missing)}")
    hub = docs.get("ci-hub.yml") or {}
    if events(hub) != {"workflow_call"}:
        errors.append("ci-hub.yml: must be started by workflow_call only (it runs where its caller says)")
    # 9. Hosted macOS hub shards stay bounded (1..2 contiguous shards) so one main ci run does not flood GitHub's 5-slot macOS pool
    hub_macos = (ci.get("jobs") or {}).get("hub-macos") or {}
    mac_shards_raw = ((hub_macos.get("with") or {}).get("shards"))
    try:
        mac_shards = yaml.safe_load(str(mac_shards_raw)) if mac_shards_raw is not None else None
    except Exception:
        mac_shards = None
    if (
        not isinstance(mac_shards, list)
        or not (1 <= len(mac_shards) <= 2)
        or any(not isinstance(x, int) or isinstance(x, bool) for x in mac_shards)
        or mac_shards != list(range(1, len(mac_shards) + 1))
    ):
        errors.append(f"ci.yml: job hub-macos must set with.shards to contiguous 1-2 hosted shards (e.g. [1, 2]) to avoid macOS queue starvation (got {mac_shards_raw!r})")
    # 10. Queue watchdog: schedule + workflow_dispatch only, minimal permissions, main-only repo guard, ubuntu-latest only
    wd = docs.get("ci-watchdog.yml")
    if wd is None:
        errors.append("ci-watchdog.yml: missing")
    else:
        wd_ev = events(wd)
        if wd_ev != {"schedule", "workflow_dispatch"}:
            errors.append(f"ci-watchdog.yml: must trigger on schedule and workflow_dispatch only (got {sorted(wd_ev)})")
        wd_on = wd.get("on", wd.get(True))
        sched = wd_on.get("schedule") if isinstance(wd_on, dict) else None
        if sched != [{"cron": "*/20 * * * *"}]:
            errors.append(f"ci-watchdog.yml: schedule must be exact 20-minute cron [{{'cron': '*/20 * * * *'}}] (got {sched!r})")
        want_perms = {"actions": "write", "contents": "read", "pull-requests": "read"}
        if wd.get("permissions") != want_perms:
            errors.append(f"ci-watchdog.yml: permissions must be {want_perms} (got {wd.get('permissions')!r})")
        want_if = "github.repository == 'BackplaneWorks/Backplane' && github.ref == 'refs/heads/main'"
        for jname, job in (wd.get("jobs") or {}).items():
            if "permissions" in job:
                errors.append(f"ci-watchdog.yml: job {jname} must not override top-level permissions")
            if str(job.get("if", "")).strip() != want_if:
                errors.append(f"ci-watchdog.yml: job {jname} must set exact if: {want_if!r} (got {job.get('if')!r})")
            if job.get("runs-on") != "ubuntu-latest":
                errors.append(f"ci-watchdog.yml: job {jname} must run on ubuntu-latest (got {job.get('runs-on')!r})")

if errors:
    for e in errors:
        print(f"FAIL: {e}", file=sys.stderr)
    sys.exit(1)

print(f"check_workflows_test: ok ({len(files)} workflow files validated)")
PY

# 6. The guards on the runners themselves: every role, a fork's pull request, a bot's, an unreadable payload (sh, and PowerShell when pwsh is here)
sh "$ROOT/test/runner-guard.sh"
