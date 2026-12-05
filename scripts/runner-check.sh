#!/usr/bin/env bash
# Check self-hosted runner health, guard compliance, and repo variable hygiene.
# Usage: scripts/runner-check.sh [--offline-only]
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
REPO="BackplaneWorks/Backplane"
OFFLINE_ONLY=0
[ "${1:-}" = "--offline-only" ] && OFFLINE_ONLY=1

echo "== 1. Guard verification (scripts/runner-guard.sh) =="
bash "$ROOT/test/ci/check_workflows_test.sh"

if [ "$OFFLINE_ONLY" = 1 ]; then
  exit 0
fi

if ! command -v gh >/dev/null 2>&1; then
  echo "gh CLI not installed; skipping live runner/variable check" >&2
  exit 0
fi

echo "== 2. Registered self-hosted runners ($REPO) =="
if ! runners_json=$(gh api "repos/$REPO/actions/runners" 2>/dev/null); then
  runners_json='{"runners":[]}'
fi
python3 - "$runners_json" <<'PY'
import json, sys
data = json.loads(sys.argv[1])
runners = data.get("runners", [])
if not runners:
    print("  (none registered or no admin:org/repo permission)")
for r in runners:
    labels = ",".join(l["name"] for l in r.get("labels", []))
    print(f"  {r['name']:24s} status={r['status']:8s} busy={str(r['busy']):5s} labels=[{labels}]")
PY

echo "== 3. Runner routing variables (RELEASE_*_RUNNER / NIGHTLY_*_RUNNER) =="
if ! vars_json=$(gh variable list -R "$REPO" --json name,value 2>/dev/null); then
  vars_json='[]'
fi
python3 - "$vars_json" "$runners_json" <<'PY'
import json, sys
vars_list = json.loads(sys.argv[1])
runners = json.loads(sys.argv[2]).get("runners", [])
online_labels = set()
for r in runners:
    if r.get("status") == "online":
        for l in r.get("labels", []):
            online_labels.add(l["name"])

runner_vars = [v for v in vars_list if v["name"].endswith("_RUNNER")]
if not runner_vars:
    print("  (none set; all release/nightly jobs route to GitHub-hosted runners)")
warn = False
for v in runner_vars:
    state = "ONLINE" if v["value"] in online_labels else "OFFLINE (WARNING: jobs will queue!)"
    if state.startswith("OFFLINE"):
        warn = True
    print(f"  {v['name']:24s} = {v['value']:24s} [{state}]")
if warn:
    sys.exit(2)
PY
