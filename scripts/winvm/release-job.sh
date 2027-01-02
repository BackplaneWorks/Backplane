#!/usr/bin/env bash
# Is a release.yml job waiting for, or running on, the on-demand Windows release machine (label bp-winbuild-release, docs/release-runners.md)?
# Exit 0: yes (the run's id is printed); 1: no; 2: GitHub could not be asked. Used by winvm-watch.sh, winbuild-down.sh and release-dispatch.sh.
# A job that waits names its label and no machine, so this reads the jobs of every run that has not ended.
set -uo pipefail
repo=${BP_RELEASE_REPO:-BackplaneWorks/Backplane}; label=${BP_RELEASE_WIN_LABEL:-bp-winbuild-release}
command -v gh >/dev/null || exit 2
for state in in_progress queued; do
  runs=$(timeout 30 gh api "repos/$repo/actions/workflows/release.yml/runs?status=$state&per_page=20" --jq '.workflow_runs[].id') || exit 2
  for run in $runs; do
    n=$(timeout 30 gh api "repos/$repo/actions/runs/$run/jobs?per_page=50" --jq "[.jobs[] | select(.status != \"completed\" and (.labels | index(\"$label\")))] | length") || exit 2
    [ "${n:-0}" = 0 ] || { echo "$run"; exit 0; }
  done
done
exit 1
