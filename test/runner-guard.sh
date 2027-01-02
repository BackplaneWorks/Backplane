#!/bin/sh
# scripts/runner-guard.sh and scripts/runner-guard.ps1: which jobs a self-hosted runner takes, per role (docs/ci.md, docs/release-runners.md).
# Every case runs against the sh guard, and against the PowerShell one when pwsh is here (PWSH names it; CI's ubuntu image has it), so the two
# cannot drift. A guard is copied into a directory of its own with the roles file under test, as on a runner.
here=$(cd "$(dirname "$0")/.." && pwd); w=BackplaneWorks/Backplane/.github/workflows; fail=0; n=0
tmp=$(mktemp -d "${TMPDIR:-/tmp}/runner-guard.XXXXXX"); trap 'rm -rf "$tmp"' EXIT
pwsh=${PWSH:-$(command -v pwsh 2>/dev/null || true)}

# event payloads, as GitHub writes them to GITHUB_EVENT_PATH
pr() { # file head_repo fork user_login user_type
  printf '{"pull_request":{"head":{"repo":{"full_name":"%s","fork":%s}},"base":{"repo":{"full_name":"BackplaneWorks/Backplane"}},"user":{"login":"%s","type":"%s"}}}\n' "$2" "$3" "$4" "$5" > "$tmp/$1"
}
pr same.json BackplaneWorks/Backplane false alex User
pr fork.json mallory/Backplane true mallory User
pr forkflag.json BackplaneWorks/Backplane true mallory User          # a head that says it is a fork, whatever its name
pr bot.json BackplaneWorks/Backplane false 'dependabot[bot]' Bot
pr botuser.json BackplaneWorks/Backplane false 'dependabot[bot]' User
printf '{"pull_request":{"head":{"repo":null}}}\n' > "$tmp/deleted.json"   # the head repository was deleted
printf 'not json' > "$tmp/garbage.json"
printf '{}\n' > "$tmp/empty.json"

# setup ROLES: a guard directory per role set ("-" = no roles file, "only" = the release-only marker, "none" = an empty roles file)
setup() {
  d="$tmp/g-$(printf %s "$1" | tr ' ' '+')"; [ -d "$d" ] && return 0
  mkdir -p "$d"; cp "$here/scripts/runner-guard.sh" "$here/scripts/runner-guard.ps1" "$d/"
  case "$1" in -) ;; only) : > "$d/runner-guard.release-only";; none) : > "$d/runner-guard.roles";; *) printf '%s\n' "$1" > "$d/runner-guard.roles";; esac
}
t() { # want roles event ref [payload] [repo]
  setup "$2"; ev=; [ -z "${5:-}" ] || ev="$tmp/$5"
  env -i PATH="$PATH" GITHUB_REPOSITORY="${6:-BackplaneWorks/Backplane}" GITHUB_EVENT_NAME="$3" GITHUB_WORKFLOW_REF="$4" GITHUB_EVENT_PATH="$ev" sh "$d/runner-guard.sh" >/dev/null 2>&1; got=$?
  n=$((n + 1)); [ "$got" = "$1" ] || { echo "FAIL sh: want $1 got $got: roles=$2 $3 $4 ${5:-} ${6:-}"; fail=1; }
  [ -n "$pwsh" ] || return 0
  env -i PATH="$PATH" HOME="$tmp" GITHUB_REPOSITORY="${6:-BackplaneWorks/Backplane}" GITHUB_EVENT_NAME="$3" GITHUB_WORKFLOW_REF="$4" GITHUB_EVENT_PATH="$ev" \
    "$pwsh" -NoLogo -NoProfile -NonInteractive -File "$d/runner-guard.ps1" >/dev/null 2>&1; got=$?
  [ "$got" = "$1" ] || { echo "FAIL ps1: want $1 got $got: roles=$2 $3 $4 ${5:-} ${6:-}"; fail=1; }
}

# no roles file: release and nightly, as before roles existed
t 0 - workflow_dispatch "$w/release.yml@refs/heads/main"
t 0 - workflow_dispatch "$w/release.yml@refs/heads/release/0.16.3"
t 0 - push "$w/release.yml@refs/tags/v0.16.3"
t 0 - schedule "$w/nightly.yml@refs/heads/main"
t 0 - workflow_dispatch "$w/nightly.yml@refs/heads/main"
t 1 - push "$w/release.yml@refs/heads/release/0.16.3"
t 1 - pull_request "$w/release.yml@refs/heads/release/0.16.3"
t 1 - pull_request "$w/release.yml@refs/pull/1/merge" same.json
t 1 - pull_request_target "$w/release.yml@refs/heads/main" same.json
t 1 - workflow_dispatch "$w/release.yml@refs/heads/release/"
t 1 - workflow_dispatch "$w/release.yml@refs/heads/release/a b"
t 1 - workflow_dispatch "$w/release.yml@refs/heads/release/*"
t 1 - workflow_dispatch "$w/nightly.yml@refs/heads/release/0.16.3"
t 1 - workflow_dispatch "$w/ci.yml@refs/heads/release/0.16.3"
t 1 - workflow_dispatch "$w/release.yml@refs/heads/other"
t 1 - workflow_dispatch "$w/release.yml@refs/heads/release/0.16.3" "" Other/Repo
t 1 - push "$w/release.yml@refs/tags/v"
# a release or nightly runner takes no CI and no TestFlight job, from main or from a pull request
t 1 - push "$w/ci.yml@refs/heads/main"
t 1 - workflow_dispatch "$w/ci.yml@refs/heads/main"
t 1 - pull_request "$w/ci.yml@refs/pull/7/merge" same.json
t 1 - push "$w/testflight.yml@refs/heads/main"
# the release-only marker (bp-winbuild) and an empty roles file
t 0 only push "$w/release.yml@refs/tags/v0.16.3"
t 1 only schedule "$w/nightly.yml@refs/heads/main"
t 1 none push "$w/release.yml@refs/tags/v0.16.3"
t 1 none schedule "$w/nightly.yml@refs/heads/main"
t 1 none push "$w/ci.yml@refs/heads/main"

# ci: main, and a pull request from this repository by a person
t 0 ci push "$w/ci.yml@refs/heads/main"
t 0 ci workflow_dispatch "$w/ci.yml@refs/heads/main"
t 0 ci pull_request "$w/ci.yml@refs/pull/7/merge" same.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" fork.json            # THE gate: a fork's pull request never runs here
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" forkflag.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" bot.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" botuser.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" deleted.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" garbage.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" empty.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" missing.json
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge"                      # no payload at all
t 1 ci pull_request "$w/ci.yml@refs/pull/7/merge" same.json mallory/Backplane   # the fork's own Actions, pointed at this runner
t 1 ci pull_request_target "$w/ci.yml@refs/heads/main" same.json
t 1 ci pull_request_target "$w/ci.yml@refs/pull/7/merge" same.json
t 1 ci workflow_run "$w/ci.yml@refs/heads/main" same.json
t 1 ci issue_comment "$w/ci.yml@refs/heads/main" same.json
t 1 ci pull_request "$w/ci.yml@refs/heads/main" same.json
# the other test workflows, on the same terms: each from this repository, never from a fork, a bot or an unreadable payload
for f in browser-e2e e2e-sizes studio-live-e2e windows-install; do
  t 0 ci pull_request "$w/$f.yml@refs/pull/7/merge" same.json
  t 0 ci workflow_dispatch "$w/$f.yml@refs/heads/main"
  t 1 ci workflow_dispatch "$w/$f.yml@refs/heads/feature"
  for p in fork forkflag bot botuser deleted garbage empty missing; do t 1 ci pull_request "$w/$f.yml@refs/pull/7/merge" "$p.json"; done
  t 1 ci pull_request "$w/$f.yml@refs/pull/7/merge"
  t 1 ci pull_request_target "$w/$f.yml@refs/pull/7/merge" same.json
  t 1 ci pull_request "$w/$f.yml@refs/heads/main" same.json
  t 1 "release nightly testflight" pull_request "$w/$f.yml@refs/pull/7/merge" same.json
  t 1 "release nightly testflight" workflow_dispatch "$w/$f.yml@refs/heads/main"
done
for f in studio-live-e2e windows-install; do t 0 ci push "$w/$f.yml@refs/heads/main"; t 1 ci schedule "$w/$f.yml@refs/heads/main"; done
for f in browser-e2e e2e-sizes; do t 0 ci schedule "$w/$f.yml@refs/heads/main"; t 1 ci push "$w/$f.yml@refs/heads/main"; done
t 1 ci schedule "$w/ci.yml@refs/heads/main"
# by hand from main, and nothing else
for f in e2e-macos windows-debug windows-rc; do
  t 0 ci workflow_dispatch "$w/$f.yml@refs/heads/main"
  t 1 ci workflow_dispatch "$w/$f.yml@refs/heads/feature"
  t 1 ci push "$w/$f.yml@refs/heads/main"
  t 1 ci pull_request "$w/$f.yml@refs/pull/7/merge" same.json
done
t 1 ci workflow_dispatch "$w/kicad-pins.yml@refs/heads/main"
t 1 ci workflow_dispatch "$w/e2e-linux.yml@refs/heads/main"
# e2e-linux installs a release archive: a release runner's, by hand from main
t 0 release workflow_dispatch "$w/e2e-linux.yml@refs/heads/main"
t 1 release workflow_dispatch "$w/e2e-linux.yml@refs/heads/feature"
t 1 release push "$w/e2e-linux.yml@refs/heads/main"
t 1 release pull_request "$w/e2e-linux.yml@refs/pull/7/merge" same.json
# ops: the KiCad pins (they are signed with the release key) and the queue watchdog, from main alone
t 0 ops workflow_dispatch "$w/kicad-pins.yml@refs/heads/main"
t 0 ops workflow_dispatch "$w/ci-watchdog.yml@refs/heads/main"
t 0 ops schedule "$w/ci-watchdog.yml@refs/heads/main"
t 1 ops schedule "$w/kicad-pins.yml@refs/heads/main"
t 1 ops push "$w/kicad-pins.yml@refs/heads/main"
t 1 ops push "$w/ci-watchdog.yml@refs/heads/main"
for f in kicad-pins ci-watchdog; do
  t 1 ops workflow_dispatch "$w/$f.yml@refs/heads/feature"
  t 1 ops pull_request "$w/$f.yml@refs/pull/7/merge" same.json
  t 1 ops pull_request_target "$w/$f.yml@refs/heads/main" same.json
  t 1 "release nightly testflight" workflow_dispatch "$w/$f.yml@refs/heads/main"
done
t 1 ops push "$w/ci.yml@refs/heads/main"
t 1 ops pull_request "$w/ci.yml@refs/pull/7/merge" same.json
t 1 ops workflow_dispatch "$w/release.yml@refs/heads/main"
t 1 "release nightly ops" pull_request "$w/ci.yml@refs/pull/7/merge" same.json
t 1 ci schedule "$w/ci-watchdog.yml@refs/heads/main"
t 1 ci pull_request "$w/ci.yml.evil.yml@refs/pull/7/merge" same.json
t 1 ci pull_request "x/$w/ci.yml@refs/pull/7/merge" same.json
t 1 ci pull_request "$w/evil.yml@refs/pull/7/merge" same.json
t 1 ci push "$w/ci.yml@refs/heads/feature"
t 1 ci workflow_dispatch "$w/ci.yml@refs/heads/feature"
t 1 ci pull_request "$w/ci.yml@refs/pull/7 x/merge" same.json
# a ci runner takes nothing that signs or publishes
t 1 ci push "$w/release.yml@refs/tags/v0.16.3"
t 1 ci workflow_dispatch "$w/release.yml@refs/heads/main"
t 1 ci schedule "$w/nightly.yml@refs/heads/main"
t 1 ci push "$w/testflight.yml@refs/heads/main"

# testflight: main and a release tag; never a pull request, never CI
t 0 testflight push "$w/testflight.yml@refs/heads/main"
t 0 testflight workflow_dispatch "$w/testflight.yml@refs/heads/main"
t 0 testflight push "$w/testflight.yml@refs/tags/v0.17.2"
t 1 testflight pull_request "$w/testflight.yml@refs/pull/7/merge" same.json
t 1 testflight workflow_dispatch "$w/testflight.yml@refs/heads/feature"
t 1 testflight schedule "$w/testflight.yml@refs/heads/main"
t 1 testflight push "$w/ci.yml@refs/heads/main"
t 1 testflight pull_request "$w/ci.yml@refs/pull/7/merge" same.json
t 1 testflight push "$w/release.yml@refs/tags/v0.17.2"
# the Mac mini's signing runner: release, nightly and testflight together
t 0 "release nightly testflight" push "$w/testflight.yml@refs/heads/main"
t 0 "release nightly testflight" push "$w/release.yml@refs/tags/v0.17.2"
t 1 "release nightly testflight" pull_request "$w/ci.yml@refs/pull/7/merge" same.json
t 1 "release nightly testflight" push "$w/ci.yml@refs/heads/main"

[ "$fail" = 0 ] && echo "runner-guard: ok ($n cases, sh$([ -n "$pwsh" ] && echo ' and ps1' || echo ' only: no pwsh here'))"; exit $fail
