#!/bin/bash
# release-windows-smoke.sh TAG [FIRST_RUN] [BROKEN_RUN]: the Windows smoke of this release run, on a Windows machine with a screen (release.yml `smoke-windows`).
# The Windows release runner is a service, and a service can open no window. So this starts windows-rc.yml from main on the CI fleet, whose runner sits in a
# signed-in session, and ends as that run ends. Only the verdict comes back: nothing made there goes into a release.
# Env: GH_TOKEN (actions: write), GITHUB_REPOSITORY, GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT; SMOKE_LIMIT_S (4800), SMOKE_POLL_S (20).
set -euo pipefail
tag=${1:?TAG}; first=${2:-}; broken=${3:-}
repo=$GITHUB_REPOSITORY; by=$GITHUB_RUN_ID.${GITHUB_RUN_ATTEMPT:-1}; poll=${SMOKE_POLL_S:-20}; end=$((SECONDS + ${SMOKE_LIMIT_S:-4800})); id=
drop() { [ -z "$id" ] || gh run cancel "$id" -R "$repo" > /dev/null 2>&1 || true; }
trap 'drop; exit 143' TERM INT
gh workflow run windows-rc.yml -R "$repo" --ref main -f part=smoke -f archive_run="$GITHUB_RUN_ID" -f archive_tag="$tag" -f asked_by="$by" -f first_run="$first" -f broken_run="$broken"
# the run that carries this one's number in its title, and no other
for _ in $(seq 30); do
  id=$(gh run list -R "$repo" -w windows-rc.yml -e workflow_dispatch -L 30 --json databaseId,displayTitle -q ".[] | select(.displayTitle == \"windows smoke $tag for $by\") | .databaseId" | head -1) || id=
  [ -z "$id" ] || break; sleep "$poll"
done
[ -n "$id" ] || { echo "::error::the Windows smoke was asked for, and its run never appeared"; exit 1; }
echo "Windows smoke: https://github.com/$repo/actions/runs/$id"
while :; do
  said=$(gh run view "$id" -R "$repo" --json status,conclusion -q '.status + " " + .conclusion' 2> /dev/null) || said=
  case "$said" in
    "completed success") echo "the Windows smoke passed"; exit 0;;
    completed\ *) echo "::error::the Windows smoke ended: ${said#completed }, https://github.com/$repo/actions/runs/$id"; exit 1;;
  esac
  if [ $SECONDS -ge $end ]; then drop; echo "::error::the Windows smoke did not end in time (${said:-no answer}), https://github.com/$repo/actions/runs/$id"; exit 1; fi
  sleep "$poll"
done
