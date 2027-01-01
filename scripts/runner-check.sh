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

echo "== 3. Runner routing variables (CI_RUNNERS, TESTFLIGHT_RUNNER, RELEASE_*_RUNNER) =="
if ! vars_json=$(gh variable list -R "$REPO" --json name,value 2>/dev/null); then
  vars_json='[]'
fi
python3 - "$vars_json" "$runners_json" <<'PY'
import json, sys
vars_list = json.loads(sys.argv[1])
runners = json.loads(sys.argv[2]).get("runners", [])
online = [{l["name"].lower() for l in r.get("labels", [])} for r in runners if r.get("status") == "online"]
online_labels = set().union(*online) if online else set()
# the CI fleet's labels, as scripts/ci-plan.py hands them out
CI = {"linux (light)": {"self-hosted", "linux", "x64", "backplane-light"}, "linux": {"self-hosted", "linux", "x64", "backplane"}, "linux (main)": {"self-hosted", "linux", "x64", "backplane-main"}, "macos": {"self-hosted", "macos", "arm64", "backplane"}, "macos (ios)": {"self-hosted", "macos", "arm64", "backplane-ios"}, "macos (desktop)": {"self-hosted", "macos", "arm64", "backplane-gui"},
      "windows": {"self-hosted", "windows", "x64", "backplane"}, "windows (main)": {"self-hosted", "windows", "x64", "backplane-main"}}
warn = False
values = {v["name"]: v["value"] for v in vars_list}
shown = False
systems = [x.lower() for x in values.get("CI_RUNNERS", "").replace(",", " ").split()]
missing = [x for x in ("linux", "macos", "windows") if x not in systems]
if missing:
    print(f"  CI_RUNNERS does not name {', '.join(missing)}: every CI run stops (scripts/ci-plan.py)")
    warn = True
for system in systems + (["linux (light)", "linux (main)"] if "linux" in systems else []) + (["windows (main)"] if "windows" in systems else []) + (["macos (desktop)"] if "macos" in systems else []):
    shown = True
    want = CI.get(system)
    up = want is not None and any(want <= have for have in online)
    state = "ONLINE" if up else ("UNKNOWN SYSTEM" if want is None else "OFFLINE (WARNING: its CI jobs wait in the queue)")
    warn = warn or not up
    print(f"  {'CI_RUNNERS: ' + system:24s} [{state}]")
for name, value in sorted(values.items()):
    if not name.endswith("_RUNNER"):
        continue
    shown = True
    up = value.lower() in online_labels
    warn = warn or not up
    print(f"  {name:24s} = {value:24s} [{'ONLINE' if up else 'OFFLINE (WARNING: jobs will queue!)'}]")
# the release tier: the labels release.yml and its neighbours name (docs/release-runners.md)
for label in ("bp-linux-release", "bp-linux-arm64", "bp-linux-ops", "bp-mac", "bp-mac-smoke", "bp-win-release", "bp-win-smoke", "bp-android-release"):
    up = label in online_labels
    warn = warn or not up
    print(f"  {label:24s} [{'ONLINE' if up else 'OFFLINE (WARNING: its release jobs wait in the queue)'}]")
if not shown:
    print("  (none set)")
# one runner, one tier: a CI runner (label backplane) that also carries a release or signing label would take both kinds of job
for r in runners:
    have = {l["name"].lower() for l in r.get("labels", [])}
    if "backplane" in have and any(l == "backplane-signing" or l.startswith("bp-") for l in have):
        print(f"  WARNING: runner {r['name']} carries both a CI label and a release/signing label: {sorted(have)}")
        warn = True
if warn:
    sys.exit(2)
PY
