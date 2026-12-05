#!/usr/bin/env bash
# Regression tests for GitHub Actions workflow hygiene and self-hosted runner security guardrails.
# Run locally or from ci.yml `author` job.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)

python3 - "$ROOT" <<'PY'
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

        # 3. Public-repo security invariant: PR workflows must NEVER target self-hosted runners
        for lineno, line in enumerate(text.splitlines(), 1):
            stripped = line.strip()
            if stripped.startswith("#"):
                continue
            if re.match(r"runs-on\s*:", stripped):
                if any(tok in stripped for tok in ("self-hosted", "bp-mac", "bp-win", "bp-linux", "RELEASE_", "NIGHTLY_")):
                    errors.append(f"{rel}:{lineno}: PR workflow must never run on self-hosted runners: {stripped}")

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

if errors:
    for e in errors:
        print(f"FAIL: {e}", file=sys.stderr)
    sys.exit(1)

print(f"check_workflows_test: ok ({len(files)} workflow files validated)")
PY

# 5. Verify scripts/runner-guard.sh refuses PRs and non-release workflows, and accepts release/nightly
guard="$ROOT/scripts/runner-guard.sh"
repo="BackplaneWorks/Backplane"

expect_deny() {
  local ev="$1" ref="$2"
  if env -i GITHUB_REPOSITORY="$repo" GITHUB_EVENT_NAME="$ev" GITHUB_WORKFLOW_REF="$repo/.github/workflows/$ref" sh "$guard" >/dev/null 2>&1; then
    echo "FAIL: runner-guard.sh unexpectedly allowed $ev $ref" >&2
    exit 1
  fi
}

expect_allow() {
  local ev="$1" ref="$2"
  if ! env -i GITHUB_REPOSITORY="$repo" GITHUB_EVENT_NAME="$ev" GITHUB_WORKFLOW_REF="$repo/.github/workflows/$ref" sh "$guard" >/dev/null 2>&1; then
    echo "FAIL: runner-guard.sh unexpectedly refused $ev $ref" >&2
    exit 1
  fi
}

expect_deny  pull_request        "release.yml@refs/pull/1/merge"
expect_deny  pull_request_target "release.yml@refs/heads/main"
expect_deny  push                "ci.yml@refs/heads/main"
expect_deny  workflow_dispatch   "ci.yml@refs/heads/main"
expect_allow schedule            "nightly.yml@refs/heads/main"
expect_allow workflow_dispatch   "nightly.yml@refs/heads/main"
expect_allow push                "release.yml@refs/tags/v0.16.6"
expect_allow workflow_dispatch   "release.yml@refs/heads/main"
expect_allow workflow_dispatch   "release.yml@refs/heads/release/0.16.6"

echo "runner-guard checks: ok"
