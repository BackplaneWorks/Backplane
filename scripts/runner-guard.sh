#!/bin/sh
# A self-hosted runner's job-started hook (ACTIONS_RUNNER_HOOK_JOB_STARTED=<this file> in the runner's .env; Windows runs scripts/runner-guard.ps1, the
# same rules): refuse every job this runner's roles do not name. This repo is public and a fork's pull request runs its own copy of the workflows, which
# could name this runner's label; the org is on GitHub Free, so runner groups cannot be limited to workflows. A non-zero exit fails the job before any of
# its steps runs, and the hook lives on the runner, where no workflow can change it. (docs/ci.md, docs/release-runners.md)
#
# Roles: the words in runner-guard.roles beside this script (absent: "release nightly", what every runner took before roles existed; an empty file takes
# nothing). scripts/runners/setup-* writes it. Each role is a list of (workflow, ref, event) this runner takes from BackplaneWorks/Backplane:
#   nightly     nightly.yml on main, from its schedule or by hand (it calls release.yml: GITHUB_WORKFLOW_REF stays nightly.yml's)
#   release     release.yml on a v* tag, from the tag's push; on main or a release/<name> branch by hand (a dry run; dispatch needs write access)
#               e2e-linux.yml by hand from main (it installs a release archive and runs it, as release.yml's smoke does)
#   ops         the small jobs that hold the release key or may cancel runs: kicad-pins.yml by hand from main; ci-watchdog.yml on main, from its
#               schedule or by hand
#   testflight  testflight.yml on main (a push, or by hand) or on a v* tag's push
#   ci          the test workflows, by name and nothing else. ci.yml, browser-e2e.yml, e2e-sizes.yml, studio-live-e2e.yml and windows-install.yml: on main
#               (a push, or by hand; browser-e2e.yml and e2e-sizes.yml from their schedule, or by hand), and for a pull request whose head branch is in BackplaneWorks/Backplane
#               itself and whose author is not a bot. The event payload GitHub wrote (GITHUB_EVENT_PATH) says where the head is; a fork's pull
#               request, one whose payload cannot be read, and Dependabot's (third-party code nobody here wrote) are refused.
#               e2e-macos.yml, windows-debug.yml and windows-rc.yml: by hand from main. Never pull_request_target, workflow_run or a comment.
# A runner-guard.release-only file beside this script is the older way to say "release" alone (bp-winbuild).
# ci never shares a runner with release, nightly, ops or testflight (the setup scripts refuse the mix): a pull request's code must not reach a machine
# account, a cache or a checkout that a signed build later reads.
r=${GITHUB_WORKFLOW_REF:-}; e=${GITHUB_EVENT_NAME:-}; repo=BackplaneWorks/Backplane; w=$repo/.github/workflows
[ "${GITHUB_REPOSITORY:-}" = "$repo" ] || { echo "refused: repository ${GITHUB_REPOSITORY:-?}" >&2; exit 1; }
here=$(dirname "$0")
if [ -e "$here/runner-guard.release-only" ]; then roles=release
elif [ -e "$here/runner-guard.roles" ]; then roles=$(tr -s ' \t\r\n' '    ' < "$here/runner-guard.roles")
else roles="release nightly"; fi
has() { case " $roles " in *" $1 "*) return 0;; esac; return 1; }

# Is this pull_request's head in this repository, by a person? Fails closed: no payload, no JSON reader, a fork, a bot.
same_repo_pr() {
  p=${GITHUB_EVENT_PATH:-}; [ -n "$p" ] && [ -r "$p" ] || return 1
  for py in python3 /usr/bin/python3 /usr/local/bin/python3 /opt/homebrew/bin/python3; do command -v "$py" >/dev/null 2>&1 && break; py=; done
  [ -n "$py" ] || return 1
  "$py" - "$p" "$repo" <<'PY'
import json, sys
try:
    pr = json.load(open(sys.argv[1], encoding="utf-8"))["pull_request"]
    head, base, user = pr["head"]["repo"], pr["base"]["repo"], pr["user"]
    ok = (head["full_name"] == sys.argv[2] and base["full_name"] == sys.argv[2] and head["fork"] is False
          and user["type"] == "User" and not user["login"].endswith("[bot]"))
except Exception:
    ok = False
sys.exit(0 if ok else 1)
PY
}

ok=
case "$r" in *[!A-Za-z0-9._/@-]*) ;;   # a ref with anything else in it (a space, a glob) is refused outright
  "$w/nightly.yml@refs/heads/main") has nightly && case "$e" in schedule|workflow_dispatch) ok=1;; esac;;
  "$w/release.yml@refs/heads/main"|"$w/release.yml@refs/heads/release/"?*) has release && [ "$e" = workflow_dispatch ] && ok=1;;
  "$w/release.yml@refs/tags/v"?*) has release && [ "$e" = push ] && ok=1;;
  "$w/e2e-linux.yml@refs/heads/main") has release && [ "$e" = workflow_dispatch ] && ok=1;;
  "$w/kicad-pins.yml@refs/heads/main") has ops && [ "$e" = workflow_dispatch ] && ok=1;;
  "$w/ci-watchdog.yml@refs/heads/main") has ops && case "$e" in schedule|workflow_dispatch) ok=1;; esac;;
  "$w/testflight.yml@refs/heads/main") has testflight && case "$e" in push|workflow_dispatch) ok=1;; esac;;
  "$w/testflight.yml@refs/tags/v"?*) has testflight && [ "$e" = push ] && ok=1;;
  "$w/ci.yml@refs/heads/main"|"$w/studio-live-e2e.yml@refs/heads/main"|"$w/windows-install.yml@refs/heads/main")
    has ci && case "$e" in push|workflow_dispatch) ok=1;; esac;;
  "$w/e2e-sizes.yml@refs/heads/main"|"$w/browser-e2e.yml@refs/heads/main") has ci && case "$e" in schedule|workflow_dispatch) ok=1;; esac;;
  "$w/e2e-macos.yml@refs/heads/main"|"$w/windows-debug.yml@refs/heads/main"|"$w/windows-rc.yml@refs/heads/main")
    has ci && [ "$e" = workflow_dispatch ] && ok=1;;
  "$w/ci.yml@refs/pull/"?*"/merge"|"$w/browser-e2e.yml@refs/pull/"?*"/merge"|"$w/e2e-sizes.yml@refs/pull/"?*"/merge"|"$w/studio-live-e2e.yml@refs/pull/"?*"/merge"|"$w/windows-install.yml@refs/pull/"?*"/merge")
    has ci && [ "$e" = pull_request ] && same_repo_pr && ok=1;;
esac
[ -z "$ok" ] || exit 0
echo "this runner (roles: ${roles:-none}) refuses ${e:-?} ${r:-?}: see scripts/runner-guard.sh for what each role takes" >&2
exit 1
