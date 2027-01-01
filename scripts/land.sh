#!/bin/sh
# Lands the branch checked out here on main through a pull request: main takes no direct push (ruleset 27493875: pull_request with one approving review).
# usage: scripts/land.sh [--resume] [--dry-merge]        run from your lane's worktree, on your branch, with everything committed (no bp-lock.sh wrapper)
#   1-3, OUTSIDE any lock (many lanes at once): git fetch origin main; git rebase origin/main (a conflict stops here: rebase by hand, then land
#      again); the authors (scripts/check-author.sh, and i2cjak <231940135+i2cjak@users.noreply.github.com> for the lane's own commits); free space (LAND_MIN_FREE_GB, 10); then the
#      branch is pushed, its pull request opened, and CI tests it: `check` of ci.yml, for exactly this head, has to end in success. It holds what the change
#      reaches (scripts/ci-scope.py, docs/ci.md), `ios` among it, side by side. A job that fails stops the land at once and is named; skipped, cancelled or
#      missing is no success, and a check that never ends is a failure after LAND_CHECK_S (5400 s).
#      When CI cannot do it (no run for the head within LAND_RUN_S, 240 s, or within LAND_QUEUE_S, 900 s, no job in it or no machine for a Linux one) the
#      gate runs from here instead, and land.sh says so: scripts/land-gate.sh, the PR's crates on a Boat box. Then CI is asked once more: a job that failed
#      meanwhile stops the land, and the Windows and Mac tests the change needs are waited for, as they are in any case: nothing here can stand in for them. LAND_GATE=local asks for that from the start; LAND_TEST is
#      another command in its place. Skipped when this exact tree passed already (<git-dir>/land-tested). Desktop platform, e2e, screenshot and KiCad
#      embed suites stay in the release-candidate pass (docs/release-playbook.md).
#   The GitHub ios result must pass, including an explicit plan result for unrelated changes. A pending check releases the lock for the wait.
#   The whole of ci.yml, on every system, follows on main (docs/ci.md).
#   4-5, INSIDE the land lock, which land.sh takes itself (scripts/bp-lock.sh land) once the tests are green and holds for seconds: git fetch origin
#      main; git rebase origin/main, with no gate again (the PR's own changes passed it, and main is main); a conflict releases the lock and stops with
#      a line (resolve, then land again: the gate runs again outside the lock). Then the branch goes to origin (--force-with-lease), its pull request is
#      opened or reused (gh as i2cjak: GH_TOKEN from `gh auth token --user i2cjak`, never printed or stored), and the PR's state decides:
#        mergeable        gh pr merge --rebase [--admin when BLOCKED on review and i2cjak is repo admin] --match-head-commit <the rebased head> (the merged
#                         tree is that head), wait for MERGED, then fast-forward local main and print the main hash;                                  exit 0
#        GitHub refuses, or BEHIND/DIRTY (main moved in that instant): rebase and try again, still in the lock, up to LAND_TRIES (3)
#        waiting for an approving review     "land: PR #N open, gate green on <sha>, waiting for an approving review"; then scripts/land.sh --resume   exit 3
#      A land.sh already inside `scripts/bp-lock.sh land -- ...` (the old way) does not take the lock again (BP_LOCK_NAME=land): drop the wrapper.
#   Main is never gated as a whole at a merge: main-build.sh keeps building main, and when main breaks, its owner fixes forward at once or reverts.
#   --resume   the branch must already have an open PR
#   --dry-merge   (or LAND_DRY_MERGE=1) everything up to the merge, which is only said ("would merge"); nothing is merged or fast-forwarded
# Env: LAND_GATE (ci, or local), LAND_CHECK_S, LAND_QUEUE_S, LAND_RUN_S, LAND_GH (the gh program), LAND_REPO (owner/name; default from origin), LAND_TRIES, LAND_TEST, LAND_MIN_FREE_GB, LAND_POLL_S (seconds between PR state reads, 2).
# Any step that cannot be done fails loudly with "land: FAILED ..." and a non-zero exit; it never leaves local main ahead of origin.
set -eu
# sh reads a script as it runs: an edit, a rebase or this script's own fast-forward of a checkout would change what a running land reads next.
# So it runs from a private copy (and `here` stays the real scripts dir).
if [ -z "${LAND_COPY:-}" ]; then
  real=$(cd "$(dirname "$0")" && pwd)
  copy=$(mktemp "${TMPDIR:-/tmp}/land-run.XXXXXX") && cp "$0" "$copy" || { echo "land: FAILED: could not copy $0 to a temporary file" >&2; exit 1; }
  LAND_COPY=$copy LAND_HERE=$real exec sh "$copy" "$@"
fi
if [ "${LAND_PHASE:-gate}" = gate ]; then trap 'rm -f "$LAND_COPY" "$LAND_COPY.ios"' EXIT; fi
cd "$(git rev-parse --show-toplevel)"
here=$LAND_HERE
die() { echo "land: FAILED: $*" >&2; exit 1; }
say() { echo "land: $*" >&2; }
# A full disk fails a build or a dozen unrelated tests ("No space left on device"); say so first, plainly
need_gb=${LAND_MIN_FREE_GB:-10}
free_check() {
  for d in . "${TMPDIR:-/tmp}" "$HOME/.cache"; do
    [ -d "$d" ] || continue
    set -- $(df -Pk "$d" 2>/dev/null | awk 'NR == 2 { print $4, $6 }')
    [ -n "${1:-}" ] || continue
    gb=$(( $1 / 1048576 ))
    [ "$gb" -ge "$need_gb" ] || die "only $gb GB free on $2, need $need_gb: clean up (old cargo targets, test scratch in ~/.cache/bp-tmp)"
  done
}
resume=0; dry=${LAND_DRY_MERGE:-0}
for a in "$@"; do case "$a" in --resume) resume=1;; --dry-merge) dry=1;; *) die "unknown argument $a (usage: scripts/land.sh [--resume] [--dry-merge])";; esac; done
br=$(git symbolic-ref --short -q HEAD) || die "HEAD is detached; land from your lane's branch"
[ "$br" != main ] || die "you are on main; commit on your lane's branch (from origin/main) and land that"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "uncommitted changes in $(pwd); commit them first"
git remote get-url origin > /dev/null 2>&1 || die "no origin remote"
mark=$(git rev-parse --git-dir)/land-tested
[ -z "${LAND_WINDOWS:-}" ] || say "LAND_WINDOWS is ignored: no Windows gate runs at a merge any more (the release-candidate pass runs it: docs/release-playbook.md)"
tries=${LAND_TRIES:-3}; n=0; poll=${LAND_POLL_S:-1}
gh_prog=${LAND_GH:-gh}
repo=${LAND_REPO:-$(git remote get-url origin | sed -E 's#^.*github\.com[:/]([^/]+/[^/]+)$#\1#; s#\.git$##')}
# gh as i2cjak, whatever account is active here (never switch it): the token is read into the environment of each gh call only
ghi() { GH_TOKEN=$("$gh_prog" auth token --user i2cjak 2>/dev/null) || GH_TOKEN=; [ -n "$GH_TOKEN" ] || die "no gh login for i2cjak (gh auth login as i2cjak; the active account is not used)"; export GH_TOKEN
  # a write (a pull request opened or merged) only as i2cjak: ask GitHub whose token this is, in this very environment, before it runs
  case "$1 $2" in "pr create"|"pr merge"|"pr close"|"pr comment"|"pr edit")
    # (asked once for a token: the same token is the same account for the seconds a land takes; a token that changed is asked about again)
    # (gh_who below, in the land's own shell before its first write, is what a `$(ghi pr create ...)` then finds already asked)
    gh_who
    [ "$who" = i2cjak ] || die "refusing 'gh $1 $2': the token it would use is ${who:-unknown} on GitHub, not i2cjak (gh auth token --user i2cjak must be i2cjak's; never gh auth switch or login)";; esac
  "$gh_prog" "$@"; }
gh_who() { [ "${GH_TOKEN:-}" = "${who_tok:-}" ] && [ -n "${who_tok:-}" ] || { who=$("$gh_prog" api user --jq .login 2>/dev/null) || who=; who_tok=${GH_TOKEN:-}; }; }
"$gh_prog" auth token --user i2cjak >/dev/null 2>&1 || die "no gh login for i2cjak (gh auth login as i2cjak; the active account is not used)"
# git against origin as i2cjak too (the credential helper is gh's, which would use the active account): the token is in the environment of that one
# git process alone (a subshell; never printed, stored, or exported into the gate), and nothing switches the active gh account
gitr() { ( GH_TOKEN=$("$gh_prog" auth token --user i2cjak 2>/dev/null) || GH_TOKEN=; [ -n "$GH_TOKEN" ] || { echo "land.sh: no gh token for i2cjak: not running git $1 as another account" >&2; exit 1; }; export GH_TOKEN; exec git "$@" ); }
pr_number() { ghi pr list -R "$repo" --head "$br" --state open --json number -q '.[0].number' 2>/dev/null || true; }
# A stale copy of this script (a worktree made before main's land.sh changed) must not run: an older land.sh pushed straight to main. Refused when
# origin/main's scripts/land.sh differs from this one AND this one is a version main has had (a copy ahead of main, a change being landed, is fine).
gitr fetch -q origin main || die "git fetch origin main failed (offline?); nothing pushed"
if mine=$(git hash-object "$LAND_COPY") && cur=$(git rev-parse -q --verify origin/main:scripts/land.sh) && [ "$mine" != "$cur" ]; then
  for c in $(git log --format=%H origin/main -- scripts/land.sh); do
    [ "$(git rev-parse -q --verify "$c:scripts/land.sh" 2>/dev/null)" = "$mine" ] && die "this scripts/land.sh is older than origin/main's: rebase on origin/main (git rebase origin/main), then run it again"
  done
fi
if [ "$resume" = 1 ]; then [ -n "$(pr_number)" ] || die "--resume: no open pull request for $br on $repo (run scripts/land.sh)"; fi
# The review override may never override a pending or failed iOS check. Query the
# GitHub Actions app on precisely the pushed head, including after a late rebase.
ios_result() {
  ghi api "repos/$repo/commits/$1/check-runs?check_name=ios&filter=latest" \
    --jq '[.check_runs[] | select(.app.id == 15368 and .name == "ios")] | max_by(.id) | .conclusion // "pending"'
}
# The branch on origin, forced with a lease (a rebase rewrote it; nothing else pushes to a lane's branch)
push_branch() {
  gitr fetch -q origin "$br" 2>/dev/null || true
  [ "$br" != main ] && [ "$br" != master ] || die "refusing to push $br: land.sh never pushes to main, only a lane's branch (main takes the pull request's merge)"
  gitr push -q --force-with-lease origin "HEAD:refs/heads/$br" || die "could not push $br to origin (see above); nothing landed"
}
# num: the branch's open pull request, opened when there is none
open_pr() {
  num=$(pr_number)
  GH_TOKEN=$("$gh_prog" auth token --user i2cjak 2>/dev/null) || GH_TOKEN=; export GH_TOKEN; gh_who   # whose token the writes below use: asked here once, checked by ghi at each write
  if [ -z "$num" ]; then
    url=$(ghi pr create -R "$repo" --fill --base main --head "$br") || die "could not open the pull request for $br"
    num=${url##*/}; case "$num" in ''|*[!0-9]*) num=$(pr_number);; esac   # the number ends the URL gh printed; asked for only when it does not
    [ -n "$num" ] || die "opened a pull request for $br ($url) but could not read its number; run scripts/land.sh --resume"
    say "opened PR #$num $url"
  else say "PR #$num is open for $br"; fi
}
# ci_run SHA: the newest ci.yml run of a pull request for exactly this head, or nothing. A run that skipped everything tested nothing and is not one: GitHub
# starts such a run when somebody edits the pull request's title
ci_run() {
  ghi api "repos/$repo/actions/workflows/ci.yml/runs?head_sha=$1&event=pull_request&per_page=20" \
    --jq "[.workflow_runs[] | select(.head_sha == \"$1\" and .path == \".github/workflows/ci.yml\" and .conclusion != \"skipped\")] | max_by(.id) | .id // empty"
}
# ci_state RUN: reads the run's jobs into
#   res    how its job `check` ended; pending until then          bad   the jobs that have ended so far in anything but success (failed, timed out, cancelled by
#          hand, never started), or skipped: whether a skip was right is for `check` to say
#   stuck  Linux jobs that have waited longer than LAND_QUEUE_S for a machine: what scripts/land-gate.sh can stand in for
#   slow   the same for a Windows or Mac job: nothing here can stand in for one
#   rest   the Windows and Mac jobs that have not ended, and `plan` until a minute after it has: it says which there are, and GitHub lists them a moment later
#   jobs   how many jobs the run has
# `ios` is in none of the last four: it is asked for by itself before the merge, whatever else ran. 1, and everything as if nothing had happened, when
# GitHub does not answer: it is asked again, within the same time.
ci_state() {
  st=$(ghi api "repos/$repo/actions/runs/$1/jobs?per_page=100&filter=latest" --jq ".jobs as \$j
    | def old: .status == \"queued\" and (now - (.created_at | fromdateiso8601)) > ${LAND_QUEUE_S:-900};
      def linux: (.labels // [] | index(\"linux\")) != null;
      def names(f): [\$j[] | select(f) | .name] | join(\", \");
      [ ([\$j[] | select(.name == \"check\")] | max_by(.id) | .conclusion // \"pending\"),
        names(.status == \"completed\" and .conclusion != \"success\" and .conclusion != \"skipped\"),
        names(.name != \"ios\" and linux and old),
        names(.name != \"ios\" and (linux | not) and old),
        ([(\$j[] | select(.status != \"completed\" and .name != \"ios\" and (linux | not)) | .name),
          (if any(\$j[]; .name == \"plan\" and .status == \"completed\" and (now - (.completed_at // .created_at | fromdateiso8601)) > 60) then empty else \"plan\" end)] | join(\", \")),
        (\$j | length | tostring) ] | join(\"|\")") && [ -n "$st" ] || { res=pending bad= stuck= slow= rest=GitHub jobs=1; return 1; }
  IFS='|' read -r res bad stuck slow rest jobs <<EOS
$st
EOS
}
ci_url() { echo "https://github.com/$repo/actions/runs/$run"; }
ci_red() { [ -z "$bad" ] || die "CI failed on PR #$num: $bad ($(ci_url)). The pull request stays open: fix it, commit, and land again"; }
ci_late() { [ $(( $(date +%s) - c0 )) -lt "${LAND_CHECK_S:-5400}" ] || die "CI's check on PR #$num did not end in ${LAND_CHECK_S:-5400}s ($(ci_url)); nothing merged"; }
told() { [ "$1" = "${said:-}" ] || say "$1"; said=$1; }   # a line once, not once a look
# ci_gate SHA: 0 CI tested this head and `check` is green; 1 it cannot, for a reason in $why that is not the change's. A red one ends the land.
ci_gate() {
  c0=$(date +%s); run=; why=
  until run=$(ci_run "$1") && [ -n "$run" ]; do
    [ $(( $(date +%s) - c0 )) -lt "${LAND_RUN_S:-240}" ] || { run=; why="GitHub has started no run of ci.yml for $(printf %s "$1" | cut -c1-10)"; return 1; }
    sleep "${LAND_POLL_S:-5}"
  done
  say "CI tests $(printf %s "$1" | cut -c1-10), side by side with ios: $(ci_url)"
  while :; do
    ci_state "$run" || true
    [ "$res" != success ] || return 0
    if [ "$res" = skipped ] && other=$(ci_run "$1") && [ -n "$other" ] && [ "$other" != "$run" ]; then run=$other; continue; fi
    ci_red
    [ "$res" = pending ] || die "CI's check on PR #$num ended with ${res:-no result} ($(ci_url)); nothing merged"
    [ -z "$stuck" ] || { why="no machine has taken $stuck for $(( ${LAND_QUEUE_S:-900} / 60 )) minutes"; return 1; }
    [ "$jobs" != 0 ] || [ $(( $(date +%s) - c0 )) -lt "${LAND_QUEUE_S:-900}" ] || { why="its run has had no job for $(( ${LAND_QUEUE_S:-900} / 60 )) minutes ($(ci_url))"; return 1; }
    [ -z "$slow" ] || told "waiting for a machine for $slow: no gate here can stand in for it ($(ci_url))"
    ci_late
    sleep "${LAND_POLL_S:-15}"
  done
}
# ci_rest SHA: the gate from here was green. What CI has found out meanwhile counts as well, and the change's Windows and Mac tests are still CI's to run.
ci_rest() {
  c0=$(date +%s)
  [ -n "$run" ] || run=$(ci_run "$1") || run=
  [ -n "$run" ] || return 0   # no run to this moment: `ios`, asked for next, has no result either, and nothing merges without one
  while :; do
    ci_state "$run" || true
    ci_red
    case "$res" in success) say "CI's check is green by now too ($(ci_url))"; return 0;; pending) ;; *) die "CI's check on PR #$num ended with $res ($(ci_url)); nothing merged";; esac
    [ "$jobs" != 0 ] && [ -z "$rest" ] && return 0
    told "the gate from here is green; still waiting for CI's ${rest:-plan}, which it cannot stand in for ($(ci_url))"
    ci_late
    sleep "${LAND_POLL_S:-15}"
  done
}
phase=${LAND_PHASE:-gate}
# 1-3 the gate, outside any lock (lanes gate side by side): rebased on main as it is now, checked, gated
# catalogs_only WHEN: the rebase stopped; when every conflicted file is a catalog the i18n generators write (Msg.kt, TrCatalog.swift, the
# InfoPlist.strings), and no .msg source conflicts, they are made again from the merged .msg files, added, and the rebase goes on (again at each
# commit that conflicts so); at the end scripts/i18n-gate.sh checks the result. Anything else conflicting: 1 (the caller stops as before).
# (#1501, #1449, #1470, #1418: main gained catalog keys, a PR touching i18n conflicted in Msg.kt or TrCatalog.swift on every rebase.)
catalogs_only() { local top c f out made=
  top=$(git rev-parse --show-toplevel)
  while :; do
    c=$(git diff --name-only --diff-filter=U); [ -n "$c" ] || return 1
    for f in $c; do case "$f" in
      mobile/android/app/src/main/java/dev/backplane/mobile/Msg.kt|mobile/ios/Shared/TrCatalog.swift|mobile/ios/Backplane/en.lproj/InfoPlist.strings|mobile/ios/Backplane/ja.lproj/InfoPlist.strings|mobile/ios/Backplane/es.lproj/InfoPlist.strings) ;;
      *) return 1;; esac; done
    for g in i18n-android.py i18n-ios.py; do [ -f "$top/scripts/$g" ] || continue
      (cd "$top" && python3 -I "scripts/$g" > /dev/null) || { say "rebase ($1): scripts/$g failed on the merged .msg files"; return 1; }; done
    # what the generators write: the conflicted files and the other catalogs they touched
    # each conflicted file rewritten by them (no conflict marker left), then every file they write staged, or stop
    for f in $c; do ! grep -q -E '^(<<<<<<<|>>>>>>>) ' "$f" 2>/dev/null || { say "rebase ($1): the generators left $f conflicted"; return 1; }; done
    out=; for f in mobile/android/app/src/main/java/dev/backplane/mobile/Msg.kt mobile/ios/Shared/TrCatalog.swift mobile/ios/Backplane/en.lproj/InfoPlist.strings \
      mobile/ios/Backplane/ja.lproj/InfoPlist.strings mobile/ios/Backplane/es.lproj/InfoPlist.strings; do [ -e "$f" ] && out="$out $f"; done
    git add -- $c $out || { say "rebase ($1): could not stage the catalogs made again"; return 1; }
    ! git diff --name-only --diff-filter=U | grep -q . || return 1
    say "rebase ($1): $(git rev-parse --short REBASE_HEAD 2>/dev/null) conflicted only in generated catalogs ($(echo $c)): made again from the merged i18n/*.msg (i18n-android.py, i18n-ios.py)"
    made=1
    if git diff --cached --quiet; then GIT_EDITOR=true git rebase --skip > /dev/null 2>&1 && break   # the commit held only those catalogs: nothing left of it
    elif GIT_EDITOR=true git rebase --continue > /dev/null 2>&1; then break; fi
    [ -d "$(git rev-parse --git-path rebase-merge)" ] || [ -d "$(git rev-parse --git-path rebase-apply)" ] || return 1
  done
  [ -n "$made" ] || return 1
  [ ! -f "$top/scripts/i18n-gate.sh" ] || bash "$top/scripts/i18n-gate.sh" > /dev/null || { say "rebase ($1): the catalogs made again do not check (above)"; return 1; }
  say "rebase ($1): onto main $(git rev-parse --short origin/main), its catalog conflicts resolved by the generators"; }
rebase_or_stop() { # rebase_or_stop WHEN [nofetch]: onto origin/main as it is now; a conflict stops the land (the lock, if held, goes with this process)
  [ "${2:-}" = nofetch ] || gitr fetch -q origin main || die "git fetch origin main failed (offline?); nothing pushed"
  pre=$(git rev-parse HEAD)
  if ! git rebase -q origin/main && ! catalogs_only "$1"; then
    if [ -d "$(git rev-parse --git-path rebase-merge)" ] || [ -d "$(git rev-parse --git-path rebase-apply)" ]; then
      git rebase --abort || die "$br: the rebase onto main stopped and git rebase --abort failed: run it yourself (git status says where it is); nothing pushed"; fi
    [ "$(git symbolic-ref -q --short HEAD)" = "$br" ] || die "$br: after the rebase stopped, HEAD is not on $br (git status): put it back, then land again; nothing pushed"
    git reset -q --hard "$pre"
    die "$br conflicts with main $(git rev-parse --short origin/main) ($1): resolve it (git rebase origin/main), then land again (the gate runs again outside the lock); nothing pushed"; fi
  [ -n "$(git rev-list -1 origin/main..HEAD)" ] || { say "nothing to land: $br is already on origin/main"; exit 0; }
  "$here/check-author.sh" origin/main..HEAD || die "a commit has the wrong author or committer (see above)"
  # The shared checker also accepts other contributors. A lane must use the automation identity in both roles.
  email=231940135+i2cjak@users.noreply.github.com
  identity="i2cjak <$email>"
  odd=$(git log --format='%h %an <%ae> / %cn <%ce>' origin/main..HEAD |
    awk -v id="$identity" '$0 != $1 " " id " / " id')
  [ -z "$odd" ] || die "commits not made as $identity:
$odd
fix: git config --local user.name i2cjak && git config --local user.email $email (this repo's config). Check the author and committer of your unpublished commits before landing."; }
if [ "$phase" = gate ]; then
  rebase_or_stop "before the gate" nofetch
  free_check
  tree=$(git rev-parse 'HEAD^{tree}'); gated=$(git rev-parse HEAD)   # what the gate sees: the merge phase lands this head, nothing committed after
  if [ "$(cat "$mark" 2>/dev/null)" = "$tree" ]; then say "tests already passed on this tree ($(printf %s "$tree" | cut -c1-10))"
  else
    say "testing $(git rev-parse --short HEAD) on origin/main $(git rev-parse --short origin/main) (no lock held: other lanes gate at the same time)"
    g0=$(date +%s); by=here; num=
    if [ -z "${LAND_TEST:-}" ] && [ "${LAND_GATE:-ci}" != local ]; then
      push_branch; open_pr
      if ci_gate "$gated"; then by=CI; else say "CI cannot test this now: $why. Running the gate from here instead (scripts/land-gate.sh), for the Linux jobs"; fi
    fi
    [ "$by" = CI ] || env -u LAND_COPY -u LAND_HERE -u LAND_PHASE -u LAND_GATED -u LAND_L0 sh -c "${LAND_TEST:-bash '$here/land-gate.sh'}" ||
      die "the gate failed (above); $([ -z "$num" ] && echo "nothing pushed" || echo "the branch is pushed and PR #$num stays open: fix it, commit, and land again")"
    [ "$by" = CI ] || [ -z "$num" ] || ci_rest "$gated"
    say "gate passed in $(( $(date +%s) - g0 ))s$([ "$by" != CI ] || echo " (CI)")"
    printf '%s\n' "$tree" > "$mark"
  fi
  # 4-5 under the land lock, held for seconds: this same run (its private copy) again, as the merge phase. A land.sh already run inside
  # `scripts/bp-lock.sh land -- ...` (the old way) holds it: it goes on here, and says the wrapper is not needed
  if [ "${BP_LOCK_NAME:-}" = land ]; then LAND_GATED=$gated; say "already inside the land lock (scripts/bp-lock.sh land -- scripts/land.sh): drop the wrapper, land.sh takes the lock itself, for the merge alone"
  else
    say "gate green: taking the land lock for the rebase, push and merge (seconds once it is ours)"
    l0=$(date +%s); export LAND_PHASE=merge LAND_GATED=$gated LAND_L0=$l0
    waits=0
    while :; do
      rc=0
      "$here/bp-lock.sh" land -- sh "$LAND_COPY" "$@" || rc=$?
      [ "$rc" = 75 ] && [ -s "$LAND_COPY.ios" ] || exit "$rc"
      read -r LAND_GATED < "$LAND_COPY.ios"
      rm -f "$LAND_COPY.ios"
      [ "$waits" -lt "$tries" ] || die "main moved after $waits iOS waits. Resume when $LAND_GATED is green"
      waits=$((waits + 1))
      say "waiting for GitHub ios on $LAND_GATED outside the land lock (attempt $waits of $tries)"
      until_time=$(( $(date +%s) + 10800 ))
      while [ "$(ios_result "$LAND_GATED")" = pending ]; do
        [ "$(date +%s)" -lt "$until_time" ] || die "ios did not finish in three hours; resume once green"
        sleep "${LAND_POLL_S:-10}"
      done
      LAND_L0=$(date +%s)
    done
  fi
fi
[ -z "${LAND_L0:-}" ] || say "the land lock is ours (waited $(( $(date +%s) - LAND_L0 ))s)"
# only what the gate passed lands: a commit made in this worktree since (while it gated, or waited for the lock) needs a gate of its own
[ -z "${LAND_GATED:-}" ] || [ "$(git rev-parse HEAD)" = "$LAND_GATED" ] || die "$br changed since the gate (its head is $(git rev-parse --short HEAD), the gate passed $(printf %s "$LAND_GATED" | cut -c1-10)): land again; nothing pushed"
h0=$(date +%s)
# inside the lock: rebased onto main as it is now (no gate again: the PR's own changes passed it; main is main), pushed, merged on that head
while :; do
  n=$((n + 1))
  # (the first time round, origin/main was fetched a moment ago, in the lock, by the stale-copy check above; a retry fetches again)
  if [ "$n" = 1 ] && [ "$phase" = merge ]; then rebase_or_stop "in the land lock" nofetch; else rebase_or_stop "in the land lock"; fi
  sha=$(git rev-parse HEAD)
  # main moved since the gate: the catalogs generated from i18n/*.msg again (a second; a .msg change of main's merges cleanly into a branch whose
  # catalogs were made without it: Nov 20, 5,890 lines of Msg.kt), on the rebased tree
  if [ "$sha" != "${LAND_GATED:-$sha}" ] && [ -f "$(git rev-parse --show-toplevel)/scripts/i18n-gate.sh" ]; then
    bash "$(git rev-parse --show-toplevel)/scripts/i18n-gate.sh" > /dev/null || die "after the rebase onto main in the land lock, $br's i18n catalogs are stale (above): run the generator it names, commit, and land again; nothing pushed"
  fi
  push_branch; open_pr
  # its state: GitHub works out mergeability a moment after a push, and its head must be the sha pushed
  st=; for _ in $(seq 60); do
    st=$(ghi pr view "$num" -R "$repo" --json state,mergeStateStatus,reviewDecision,headRefOid,mergeable -q '[.state,.mergeStateStatus,(if (.reviewDecision // "") == "" then "NONE" else .reviewDecision end),.headRefOid,.mergeable] | join(" ")' 2>/dev/null) || st=
    set -- $st; pstate=${1:-}; merge_st=${2:-}; review=${3:-}; head=${4:-}; mergeable=${5:-}
    [ "$pstate" = MERGED ] && break
    [ -n "$pstate" ] && [ "$head" = "$sha" ] && [ "$mergeable" != UNKNOWN ] && [ "$merge_st" != UNKNOWN ] && break
    sleep "$poll"
  done
  [ -n "${pstate:-}" ] || die "could not read the state of PR #$num (gh failed); the branch is pushed"
  [ "$pstate" = MERGED ] && { say "PR #$num is already merged"; break; }
  [ "$pstate" = OPEN ] || die "PR #$num is $pstate, not open; reopen it or land again from a new branch"
  [ "$head" = "$sha" ] || die "PR #$num's head is ${head:-unknown}, not the pushed $sha (GitHub has not taken the push); run scripts/land.sh --resume"
  admin_flag=
  if [ "$mergeable" = CONFLICTING ]; then
    [ "$n" -lt "$tries" ] || die "PR #$num is still CONFLICTING after $n tries (main keeps moving, or it conflicts); nothing merged"
    say "main moved (CONFLICTING): rebasing again, in the lock ($((n + 1))/$tries)"; continue
  fi
  case "$merge_st" in
    BEHIND|DIRTY)
      [ "$n" -lt "$tries" ] || die "PR #$num is still $merge_st after $n tries (main keeps moving, or it conflicts); nothing merged"
      say "main moved ($merge_st): rebasing again, in the lock ($((n + 1))/$tries)"; continue;;
    CLEAN|UNSTABLE|HAS_HOOKS) ;;
    *) # BLOCKED, DRAFT: admin bypass when BLOCKED on review (not CHANGES_REQUESTED) and MERGEABLE; otherwise stop
      if [ "$merge_st" = BLOCKED ] && [ "$mergeable" = MERGEABLE ] && [ "$review" != CHANGES_REQUESTED ] \
        && [ "$(ghi api "repos/$repo" --jq .permissions.admin 2>/dev/null || true)" = true ]; then
        admin_flag=--admin
        say "PR #$num is BLOCKED ($review) and mergeable; review override available after iOS checks"
      else
        case "$review" in
          REVIEW_REQUIRED) say "PR #$num open, gate green on $(git rev-parse --short "$sha"), waiting for an approving review"; exit 3;;
          NONE) say "PR #$num open, gate green on $(git rev-parse --short "$sha"), blocked by a rule with no review asked for ($merge_st): not merged (gh pr view $num names nothing more; see the ruleset)"; exit 3;;
          CHANGES_REQUESTED) say "PR #$num open, gate green on $(git rev-parse --short "$sha"), changes requested by a reviewer (answer them, push, then land again)"; exit 3;;
          *) say "PR #$num open, gate green on $(git rev-parse --short "$sha"), blocked ($merge_st, review $review): a required check or another rule has not passed"; exit 3;;
        esac
      fi;;
  esac
  if [ "$dry" = 1 ]; then say "dry run: PR #$num is mergeable ($merge_st) at $(git rev-parse --short "$sha"); would run: gh pr merge $num --rebase${admin_flag:+ $admin_flag} --match-head-commit $sha, wait for MERGED, then fast-forward local main"; exit 0; fi
  ios=$(ios_result "$sha") || die "cannot read the ios check for $sha"
  case "$ios" in
    success) ;;
    pending)
      # A rebase that changes nothing for the app keeps its green result: ci.yml says so within a minute (scripts/ios-keep.py). Wait for that with the
      # lock held, or the next merge makes this one rebase again, and the next. Longer than that means it is being tested: the lock goes, as before.
      if [ "$phase" = merge ] && [ -n "${LAND_GATED:-}" ] && [ "$LAND_GATED" != "$sha" ] && [ "$(ios_result "$LAND_GATED")" = success ]; then
        say "ios was green on $(git rev-parse --short "$LAND_GATED"): waiting up to ${LAND_KEEP_S:-150}s, in the lock, for it to be kept"
        keep_until=$(( $(date +%s) + ${LAND_KEEP_S:-150} ))
        while [ "$ios" = pending ] && [ "$(date +%s)" -lt "$keep_until" ]; do sleep "${LAND_POLL_S:-5}"; ios=$(ios_result "$sha") || ios=pending; done
      fi
      case "$ios" in success|pending) ;; *) die "PR #$num ios check on $sha ended with ${ios:-no result}; nothing merged";; esac
      [ "$ios" = success ] || [ "$phase" = merge ] || die "ios pending; rerun land.sh outside the land lock"
      [ "$ios" = success ] || { printf '%s\n' "$sha" > "$LAND_COPY.ios"; exit 75; };;
    *) die "PR #$num ios check on $sha ended with ${ios:-no result}; nothing merged";;
  esac
  # the merged tree is the rebased head pushed above: --match-head-commit; main moved in the instant between (GitHub refuses): rebase again, in the lock
  mrc=0; why=$(ghi pr merge "$num" -R "$repo" --rebase ${admin_flag:+"$admin_flag"} --match-head-commit "$sha" 2>&1) || mrc=$?
  [ -z "$why" ] || printf '%s\n' "$why" >&2
  if [ "$mrc" != 0 ]; then
    [ "$n" -lt "$tries" ] || die "GitHub refused the merge of PR #$num after $n tries (see above); left open"
    # `ios` is green on this head (read above) and GitHub says it is missing: somebody edited the pull request's title or text, which started a newer run of
    # ci.yml on the same head, with no `ios` in it. It asks that run, however often it is tried (#4024). The same commit under a new id gets a run of its
    # own, and that one keeps the green `ios` (scripts/ios-keep.py), waited for in the lock as after any rebase.
    case "$why" in *'status check "ios" is expected'*)
      for _ in 1 2 3; do   # the id holds the time, in seconds
        git commit -q --amend --no-edit --no-verify || break; [ "$(git rev-parse HEAD)" = "$sha" ] || break; sleep 1
      done
      [ "$(git rev-parse HEAD)" != "$sha" ] && [ "$(git rev-parse 'HEAD^{tree}')" = "$(git rev-parse "$sha^{tree}")" ] || die "could not give $br's last commit a new id; PR #$num is left open"
      say "GitHub does not see the green ios of PR #$num (its title or text was edited since): the same commit again under a new id ($((n + 1))/$tries)"; LAND_GATED=$sha; continue;; esac
    say "GitHub refused the merge of PR #$num (main moved?): rebasing again, in the lock ($((n + 1))/$tries)"; continue
  fi
  for _ in $(seq 90); do
    pstate=$(ghi pr view "$num" -R "$repo" --json state -q .state 2>/dev/null || true); [ "$pstate" = MERGED ] && break; sleep "$poll"
  done
  [ "$pstate" = MERGED ] || die "PR #$num was merged but GitHub does not say MERGED yet; run scripts/land.sh --resume"
  break
done
say "the land lock was held $(( $(date +%s) - h0 ))s for the merge"
# After the merge nothing may turn the result non-zero but a failed fast-forward of local main (and that says the merge is done).
if ! gitr fetch -q origin main; then say "the merge of ${num:+PR #$num }is DONE, but git fetch origin main failed here; local main is not updated (run: git fetch origin main, then fast-forward main)"; exit 0; fi
# local main follows what GitHub made of the commits (a rebase merge rewrites them: the branch's own shas are not main's): fast-forward it in the checkout that has it
tip=$(git rev-parse origin/main)
mainwt=$(git worktree list --porcelain | awk '/^worktree /{w=substr($0,10)} /^branch refs\/heads\/main$/{print w}')
if git merge-base --is-ancestor main "$tip" 2>/dev/null; then
  if [ -n "$mainwt" ]; then git -C "$mainwt" merge -q --ff-only "$tip" || { say "the merge is DONE (main is $(git rev-parse --short "$tip") on origin), but local main in $mainwt cannot fast-forward (its working tree is in the way); run: git -C $mainwt merge --ff-only origin/main"; exit 1; }
  else git update-ref refs/heads/main "$tip"; fi
else say "the merge is DONE (main is $(git rev-parse --short "$tip") on origin), but local main has commits that are not on origin/main ($(git rev-list --count "$tip"..main)); land them from a branch (scripts/land.sh), never merge into main"; exit 1
fi
say "landed $br${num:+ (PR #$num)}; main is $(git rev-parse --short "$tip"); scripts/main-build.sh status shows the build"
exit 0
