#!/usr/bin/env bash
# See a release.yml run through on our own machines (docs/release-runners.md), from an operator's workstation:
#
#   scripts/release-dispatch.sh dispatch [--ref main] [-f tag=v0.0.0-dryrun.N ...]   start release.yml by hand (a dry run) and see it through
#   scripts/release-dispatch.sh watch RUN_ID                                          the same for a run already started (a tag push, a nightly)
#   scripts/release-dispatch.sh check                                                 only say whether every release runner is online
#
# The release runners are always on and come back with their machines, but for the cloud VM that builds the Windows package when RELEASE_WIN_RUNNER names it
# (bp-winbuild-release): dispatch and watch start that one, and it stops by itself. What else this does is say at once when one is off: GitHub
# keeps a job whose runner is off in the queue for 24 hours and never says so, and no job falls back to GitHub's machines. Bring that runner up, or name
# another of ours in the target's RELEASE_*_RUNNER variable and start the run again.
# Only release.yml can publish. Its final result is this script's, a failed telemetry check after the builds included.
set -euo pipefail
repo=BackplaneWorks/Backplane
mode=${1:?usage: release-dispatch.sh dispatch [--ref REF] [-f k=v ...] | watch RUN_ID | check}; shift
vars=$(gh variable list -R "$repo" --json name,value 2>&1) || { echo "release-dispatch: cannot read the repo variables: $vars" >&2; exit 1; }

# the Windows package's VM, when the variable names it: started now, so that it is up by the time the job has been handed out (about two minutes)
win_vm() {
  printf '%s' "$vars" | python3 -c 'import json, sys; sys.exit(0 if {v["name"]: v["value"] for v in json.load(sys.stdin)}.get("RELEASE_WIN_RUNNER") == "bp-winbuild-release" else 1)' || return 0
  local here rg; here=$(cd "$(dirname "$0")" && pwd); . "$here/lib-fleet.sh"
  rg=$(bp_winvm_rg) && az vm start -g "$rg" -n bp-winbuild --no-wait -o none || { echo "release-dispatch: could not start the Windows release VM: start it, or name bp-win-release in RELEASE_WIN_RUNNER" >&2; return 0; }
  echo "release-dispatch: the Windows release VM is starting, or up already"
}

# every label release.yml may name, by its job, against the runners GitHub sees (the defaults are release.yml's: test/ci/release_telemetry_test.py)
runners_check() {
  local runners
  runners=$(gh api "repos/$repo/actions/runners?per_page=100" 2>/dev/null) || { echo "release-dispatch: cannot list the runners (a repo admin can): going on without the check" >&2; return 0; }
  VARS=$vars RUNNERS=$runners python3 - <<'PY'
import json, os, sys
var = {v["name"]: v["value"] for v in json.loads(os.environ["VARS"])}
DEFAULTS = {
    "build linux-x64": ("RELEASE_LINUX_RUNNER", "bp-linux-release"), "build linux-arm64": ("RELEASE_LINUX_ARM_RUNNER", "bp-linux-arm64"),
    "build darwin-arm64": ("RELEASE_MAC_RUNNER", "bp-mac"), "build windows-x64": ("RELEASE_WIN_RUNNER", "bp-win-release"),
    "build android": ("RELEASE_ANDROID_RUNNER", "bp-android-release"), "publish": (None, "bp-linux-ops"),
    "drag installation darwin-arm64": ("RELEASE_MAC_SMOKE_RUNNER", "bp-mac-smoke"),
    "smoke linux-x64": ("RELEASE_LINUX_SMOKE_RUNNER", "bp-linux-ops"), "smoke darwin-arm64": ("RELEASE_MAC_SMOKE_RUNNER", "bp-mac-smoke"),
    "smoke windows-x64": ("RELEASE_LINUX_RUNNER", "bp-linux-release"),
}
up = {label["name"] for r in json.loads(os.environ["RUNNERS"]).get("runners", []) if r.get("status") == "online" for label in r.get("labels", [])}
off = 0
ON_DEMAND = {"bp-winbuild-release"}  # started by dispatch and watch, and by the desktop's watcher when a job waits for it
for job, (name, default) in DEFAULTS.items():
    label = var.get(name) or default
    if label not in up and label in ON_DEMAND:
        print(f"release-dispatch: {job}: {label} is off and starts when a release needs it")
    elif label not in up:
        off = 1
        print(f"release-dispatch: {job}: no runner with the label {label} is online: its job will wait until one is" + (f" ({name} can name another)" if name else ""), file=sys.stderr)
if not off:
    print("release-dispatch: every release runner is online")
sys.exit(off)
PY
}

run=
case "$mode" in
  check) runners_check; exit;;
  dispatch)
    ref=main; args=()
    while [ $# -gt 0 ]; do case "$1" in --ref) ref=$2; shift 2;; -f) args+=(-f "$2"); shift 2;; *) echo "unknown $1" >&2; exit 2;; esac; done
    runners_check || exit 1
    win_vm
    before=$(gh run list -R "$repo" -w release.yml -e workflow_dispatch -L 1 --json databaseId -q '.[0].databaseId' || true)
    gh workflow run release.yml -R "$repo" --ref "$ref" "${args[@]}"
    for _ in $(seq 30); do
      run=$(gh run list -R "$repo" -w release.yml -e workflow_dispatch -L 1 --json databaseId -q '.[0].databaseId' || true)
      [ -n "$run" ] && [ "$run" != "$before" ] && break; sleep 4
    done
    [ -n "$run" ] && [ "$run" != "$before" ] || { echo "release-dispatch: the dispatched run did not appear" >&2; exit 1; };;
  watch) run=${1:?watch RUN_ID}; win_vm; runners_check || true;;   # it runs already: say what is off, and see it through
  *) echo "usage: release-dispatch.sh dispatch|watch|check" >&2; exit 2;;
esac
echo "release-dispatch: run $run (https://github.com/$repo/actions/runs/$run)"

rc=0
gh run watch "$run" -R "$repo" --exit-status >/dev/null || rc=1
gh run view "$run" -R "$repo" --json jobs -q '.jobs[] | select(.name | test("(^| / )(build|smoke) ")) | [.name, .conclusion, .startedAt, .completedAt] | @tsv' |
  while IFS=$'\t' read -r n c s e; do
    [ -n "$e" ] && [ "$e" != 0001-01-01T00:00:00Z ] || { echo "$n: $c (not finished)"; continue; }
    awk -v n="$n" -v c="$c" -v d=$(( $(date -d "$e" +%s) - $(date -d "$s" +%s) )) 'BEGIN { printf "%-22s %-9s %5.1f min\n", n, c, d / 60 }'
  done
exit $rc
