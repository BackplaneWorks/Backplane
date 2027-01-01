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
# a trusted run: what the guard's ci role takes (scripts/runner-guard.sh), word for word, so a stranger's job is never put in a queue nobody serves
REPO = "github.repository == 'BackplaneWorks/Backplane'"
TRUSTED = REPO + (" && (github.event_name != 'pull_request' || (github.event.pull_request.head.repo.full_name == github.repository"
                  " && github.event.pull_request.user.type == 'User'))")
LIGHT = "${{ " + TRUSTED + " && fromJSON('[\"self-hosted\",\"linux\",\"x64\",\"backplane-light\"]') || 'ubuntu-latest' }}"
# ci.yml and ci-hub.yml: the labels scripts/ci-plan.py hands out, in exactly these forms
ROUTED = {
    "ci.yml": [r"\$\{\{ fromJSON\(needs\.plan\.outputs\.on_(light|linux|macos|windows)\) \}\}", r"\$\{\{ fromJSON\(matrix\.runner\) \}\}"],
    "ci-hub.yml": [r"\$\{\{ fromJSON\(inputs\.runner\) \}\}"],
}
# `ios` always reports: without a plan it lands on GitHub's image for the seconds it takes to fail
IOS_ON = "${{ fromJSON(needs.plan.outputs.on_ios || '\"ubuntu-latest\"') }}"
# the other test workflows name the CI fleet's labels outright, and every job of theirs carries the trust condition (by hand: main only)
FLEET = [["self-hosted", "linux", "x64", "backplane"], ["self-hosted", "linux", "x64", "backplane-light"], ["self-hosted", "macos", "arm64", "backplane"],
         ["self-hosted", "windows", "x64", "backplane"], ["self-hosted", "macos", "arm64", "backplane-gui"]] + [
         ["self-hosted", "${{ matrix.os }}", "${{ matrix.os == 'macos' && 'arm64' || 'x64' }}", "${{ matrix.os == 'macos' && 'backplane-gui' || 'backplane' }}"]] + [
         ["self-hosted", "${{ %s.os }}" % v, "${{ %s.os == 'macos' && 'arm64' || 'x64' }}" % v, "backplane"] for v in ("matrix", "inputs")]
BY_HAND = REPO + " && github.ref == 'refs/heads/main'"
FLEET_FILES = {"browser-e2e.yml": TRUSTED, "e2e-sizes.yml": TRUSTED, "studio-live-e2e.yml": TRUSTED, "windows-install.yml": TRUSTED,
               "e2e-macos.yml": BY_HAND, "windows-debug.yml": BY_HAND, "windows-rc.yml": BY_HAND}
# the workflows that run on the release tier and hold its secrets, and the labels each may name: never started by anything a stranger can cause, never
# on a CI runner, never on GitHub's
OURS_ONLY = {"testflight.yml"}
OPS = "bp-linux-ops"
RELEASE_LABELS = {"bp-linux-release", "bp-linux-arm64", "bp-linux-ops", "bp-mac", "bp-mac-smoke", "bp-win-release", "bp-win-smoke", "bp-android-release"}
RELEASE_FILES = {"release.yml", "nightly.yml", "kicad-pins.yml", "ci-watchdog.yml", "e2e-linux.yml"}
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

        # 3. Without PyYAML (rule 5 reads the parsed file): a pull-request workflow outside the known ones never names one of our runners
        if os.path.basename(path) not in set(ROUTED) | set(FLEET_FILES):
            for lineno, line in enumerate(text.splitlines(), 1):
                if re.match(r"\s*runs-on\s*:", line) and any(tok in line for tok in SELF_HOSTED_TOKENS + ("fromJSON",)):
                    errors.append(f"{rel}:{lineno}: PR workflow must never name a self-hosted runner: {line.strip()}")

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
            cond = str(job.get("if", "")).strip()
            if name in ROUTED:
                if jname in ("plan", "check") and name == "ci.yml":
                    ok = flat == LIGHT
                elif jname == "ios" and name == "ci.yml":
                    ok = flat == IOS_ON
                else:
                    ok = isinstance(ro, str) and any(re.fullmatch(r, flat) for r in ROUTED[name])
                if not ok:
                    errors.append(f"{name}: job {jname}: runs-on is not this job's routed form (our machines, never GitHub's): {flat}")
            elif name in FLEET_FILES:
                if ro not in FLEET:
                    errors.append(f"{name}: job {jname}: runs-on must be the CI fleet's labels (our machines, never GitHub's): {flat}")
                want = FLEET_FILES[name]
                if cond != want and not cond.startswith(want + " && "):
                    errors.append(f"{name}: job {jname}: its `if` must begin with the trust condition: {want}")
                if re.search(r"\|\|", re.sub(r"\([^()]*(?:\([^()]*\)[^()]*)*\)", "", cond)):
                    errors.append(f"{name}: job {jname}: an `||` outside parentheses undoes the trust condition: {cond}")
            elif name in RELEASE_FILES:
                # a label is a quoted word of an expression, or the whole value; each `vars.` override stands before one of ours. Comparisons with a
                # target's name are not labels.
                expr = re.sub(r"(==|!=) '[^']*'", "", flat)
                labels = set(re.findall(r"'([^']*)'", expr)) if "${{" in flat else {flat}
                if not isinstance(ro, str) or not labels or labels - RELEASE_LABELS:
                    errors.append(f"{name}: job {jname}: runs-on must name the release tier's runners alone, ours and never GitHub's: {flat}")
                if "${{" in flat and not re.search(r"'bp-[a-z0-9-]+'\)? \}\}$", flat):
                    errors.append(f"{name}: job {jname}: runs-on must end in one of our labels, so that it is never empty: {flat}")
            elif name not in OURS_ONLY:
                errors.append(f"{name}: job {jname}: a workflow outside the known ones: give it a place in this test (our machines, never GitHub's): {flat}")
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
    # 7. The hub's tests: one job a system that builds and tests in place
    hub = (docs.get("ci-hub.yml") or {}).get("jobs") or {}
    if set(hub) != {"local"}:
        errors.append(f"ci-hub.yml: one job, local (got {sorted(hub)})")
    if any("artifact" in str(s.get("uses", "")) for s in (hub.get("local") or {}).get("steps") or []):
        errors.append("ci-hub.yml: job local builds and tests in place; it uploads and downloads nothing")
    # 8. TestFlight: the app's tests run before the archive, so a broken tree spends no build number
    runs = [str(s.get("run", "")) for j in ((docs.get("testflight.yml") or {}).get("jobs") or {}).values() for s in j.get("steps") or []]
    tests = [i for i, r in enumerate(runs) if "scripts/mobile/ios-unit-tests.sh" in r]
    arch = [i for i, r in enumerate(runs) if "scripts/ios-archive.sh" in r]
    if not tests or not arch or tests[0] > arch[0]:
        errors.append("testflight.yml: scripts/mobile/ios-unit-tests.sh must run before scripts/ios-archive.sh")
    for name in RELEASE_FILES:
        bad = events(docs.get(name) or {"on": "missing"}) & (UNTRUSTED_EVENTS | {"missing"})
        if bad:
            errors.append(f"{name}: runs on the release tier and must not be started by {sorted(bad)}")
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
    for jname, job in (ci.get("jobs") or {}).items():
        # what reaches matrix.runner and ci-hub.yml's `runner` input is the plan job's output and nothing else
        matrix = (job.get("strategy") or {}).get("matrix") or {}
        if isinstance(matrix, str):
            if not re.fullmatch(r"\$\{\{ fromJSON\(needs\.plan\.outputs\.(window|guard)_on\) \}\}", matrix):
                errors.append(f"ci.yml: job {jname}: a computed matrix must be the plan's own: {matrix}")
            matrix = {}
        for inc in matrix.get("include") or []:
            v = inc.get("runner")
            if v is not None and not re.fullmatch(r"\$\{\{ needs\.plan\.outputs\.on_(linux|macos|windows) \}\}", str(v)):
                errors.append(f"ci.yml: job {jname}: matrix `runner` must be a plan output: {v}")
        w = job.get("with") or {}
        v = w.get("runner")
        if job.get("uses") and v is not None and not re.fullmatch(r"\$\{\{ needs\.plan\.outputs\.on_(linux|macos|windows) \}\}", str(v)):
            errors.append(f"ci.yml: job {jname}: `runner` passed to {job['uses']} must be a plan output: {v}")
        if jname not in ("plan", "check") and "plan" not in ([job.get("needs")] if isinstance(job.get("needs"), str) else job.get("needs") or []):
            errors.append(f"ci.yml: job {jname} must need plan")
    check = (ci.get("jobs") or {}).get("check") or {}
    missing = set(ci.get("jobs") or {}) - {"check"} - set(check.get("needs") or [])
    if missing:
        errors.append(f"ci.yml: the check job must need every other job; missing: {sorted(missing)}")
    hub = docs.get("ci-hub.yml") or {}
    if events(hub) != {"workflow_call"}:
        errors.append("ci-hub.yml: must be started by workflow_call only (it runs where its caller says)")
    # 9. `ios` is the check the ruleset on main requires, and GitHub counts a skipped one as passed: for a pull request into main it always runs and always
    #    answers, it fails without a plan, and every other event reports under another name. `check` never takes a skipped `ios` for a pass.
    ios = (ci.get("jobs") or {}).get("ios") or {}
    live = "github.event.action != 'closed' && (github.event.action != 'edited' || github.event.changes.base)"
    if ios.get("if") != "${{ !cancelled() && " + live + " }}":
        errors.append(f"ci.yml: job ios must run whatever plan and the paths said (got if: {ios.get('if')!r})")
    if ios.get("name") != ("${{ (github.event.action == 'closed' || (github.event.action == 'edited' && !github.event.changes.base) || (github.event_name == 'pull_request'"
                           " && github.base_ref != 'main')) && 'ios-other' || 'ios' }}"):
        errors.append(f"ci.yml: job ios must be named ios for a pull request into main and main alone (got {ios.get('name')!r})")
    first = (ios.get("steps") or [{}])[0]
    if "if" in first or '"$RESULT" = success' not in str(first.get("run", "")) or (first.get("env") or {}).get("RESULT") != "${{ needs.plan.result }}":
        errors.append("ci.yml: job ios must fail in its first step when plan did not succeed")
    for step in (ios.get("steps") or [])[1:]:
        if not any(str(step.get("if", "")).startswith(x + "needs.plan.outputs.ios == 'true'") for x in ("", "always() && ")):
            errors.append(f"ci.yml: job ios: step {step.get('name') or step.get('uses')} must run exactly when the change touches the app")
    # 9b. a green result kept over a rebase: only scripts/ios-keep.py says so, only for a pull request, and the job names the commit it is from
    plan = (ci.get("jobs") or {}).get("plan") or {}
    keep = [x for x in plan.get("steps") or [] if x.get("id") == "keep" or "ios-keep.py" in str(x.get("run", ""))]
    outs = plan.get("outputs") or {}
    if (len(keep) != 1 or keep[0].get("if") != "github.event_name == 'pull_request' && steps.p.outputs.ios == 'true'"
            or keep[0].get("run") != 'python3 scripts/ios-keep.py --branch "$BRANCH" | tee -a "$GITHUB_OUTPUT"'
            or plan.get("permissions") != {"contents": "read", "actions": "read", "checks": "read"}
            or outs.get("ios") != "${{ steps.keep.outputs.ios || steps.p.outputs.ios }}" or outs.get("ios_from") != "${{ steps.keep.outputs.ios_from }}"):
        errors.append("ci.yml: a kept iOS result must come from scripts/ios-keep.py alone, in job plan, for a pull request that touches the app")
    if (first.get("env") or {}).get("FROM") != "${{ needs.plan.outputs.ios_from }}" or 'kept) [ -n "$FROM" ] || {' not in str(first.get("run", "")):
        errors.append("ci.yml: job ios must refuse a kept result without the commit it is from")
    gate = "\n".join(str(x.get("run", "")) for x in ((ci.get("jobs") or {}).get("check") or {}).get("steps") or [])
    if re.search(r"\bios:", gate):
        errors.append("ci.yml: job check must not accept a skipped ios")
    gates = [step for step in ios.get("steps", []) if "scripts/mobile/ios-ship-gate.sh" in step.get("run", "")]
    if (ios.get("continue-on-error") or len(gates) != 1 or gates[0].get("continue-on-error")
            or gates[0].get("if") != "needs.plan.outputs.ios == 'true'" or "ios" not in ci["jobs"]["check"]["needs"]
            or not gates[0]["run"].startswith("set -eu\n")
            or gates[0]["run"].rstrip().splitlines()[-1] != 'lockf -k /tmp/bp-mac-heavy.lockf sh scripts/mobile/ios-ship-gate.sh "$dd" merge'
            or 'trap \'rm -rf "$dd/Build" "$dd/Logs" "$dd/Index.noindex" "$dd/TestResults"\' EXIT' not in gates[0]["run"].splitlines()
            or "edited" not in ci.get("on", ci.get(True))["pull_request"]["types"]):
        errors.append("ci.yml: ios must block on the Simulator ship gate")
    # 10. Queue watchdog: schedule + workflow_dispatch only, minimal permissions, main-only repo guard, the release tier's small runner only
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
            if job.get("runs-on") != OPS:
                errors.append(f"ci-watchdog.yml: job {jname} must run on {OPS} (got {job.get('runs-on')!r})")

if errors:
    for e in errors:
        print(f"FAIL: {e}", file=sys.stderr)
    sys.exit(1)

print(f"check_workflows_test: ok ({len(files)} workflow files validated)")
PY

# 6. The guards on the runners themselves: every role, a fork's pull request, a bot's, an unreadable payload (sh, and PowerShell when pwsh is here)
sh "$ROOT/test/runner-guard.sh"
