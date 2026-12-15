#!/bin/bash
# The iOS app to TestFlight by itself: when upstream main (origin/main) changes the iOS app's sources, archive that tip on the Mac mini and upload it
# (scripts/ios-archive.sh upload), then ask App Store Connect until Apple has processed the build. Runs on the machine that runs main-build.sh, which
# starts it (ensure) for every new tip of main; nothing runs on GitHub (the signing identity and the App Store Connect key stay on the Mac).
#   scripts/ios-testflight-auto.sh ensure    start `run` detached unless one is already running (what main-build.sh calls)
#   scripts/ios-testflight-auto.sh run       in the foreground: upload if main's iOS sources changed since the last upload, until there is nothing left to do
#   scripts/ios-testflight-auto.sh now       upload the tip of main now, changed or not, without the quiet wait (still one at a time)
#   scripts/ios-testflight-auto.sh seed      take the tip of main as uploaded, without uploading (a first start does this by itself: it has nothing to compare with)
#   scripts/ios-testflight-auto.sh status    running or not, main's tip, the commit uploaded last and its build, a tip that failed
# What counts as a change: a difference under TESTFLIGHT_PATHS (default "mobile/ios i18n") between the commit uploaded last and main's tip. A tip that
# changes nothing there moves nothing: the comparison stays against the commit that was uploaded.
# One upload per burst of merges: main must stand still for TESTFLIGHT_QUIET s (default 600) before its tip is taken, but never longer than
# TESTFLIGHT_MAX_WAIT s (3600) after the change was first seen; merges that land while an upload runs are taken together by the next round. Only one
# run exists at a time (flock on $DEV/.testflight.lock), and the upload itself waits its turn on the Mac (the Backplane lock mac-heavy, then the Mac's lockf).
# The build number is chosen on the Mac and is always above every build App Store Connect holds (scripts/ios-archive.sh).
# A tip whose archive or upload failed is not tried again (TestFlight would only fail the same way): the next tip of main is, changed again or not,
# since the comparison still starts at the last commit that did upload. `now` tries it again.
# It builds in a checkout of its own (default <repo>/.backplane/worktrees/testflight, detached at the tip), with the tip's own ios-archive.sh.
# State in $DEV (GPUI_DEV_DIR, default ~/.backplane-gpui-dev): .testflight-uploaded (the commit), .testflight-bad, testflight-last.json (commit, version,
# build, Apple's state), testflight.log. Env: MAIN_BRANCH (main), MAIN_REMOTE (origin), TESTFLIGHT_WT, TESTFLIGHT_PROCESS_WAIT (s to wait for Apple, 1800),
# TESTFLIGHT_ARCHIVE (the upload command, for tests: gets `upload` and `builds --build N --wait S`), TESTFLIGHT_AUTO=0 (ensure does nothing), TESTFLIGHT_LOCK (mac-heavy).
set -u
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_QUARANTINE_PATH
if [ -n "${BACKPLANE_AGENT_OWNER:-}" ]; then exec env -u BACKPLANE_AGENT_OWNER "$0" "$@"; fi   # the hub reaps marked processes (see main-build.sh)
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(git -C "$HERE" worktree list --porcelain | awk 'NR==1{print substr($0,10)}')
BR=${MAIN_BRANCH:-main}; RM=${MAIN_REMOTE:-origin}; DEV=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}; WT=${TESTFLIGHT_WT:-$REPO/.backplane/worktrees/testflight}
PATHS=${TESTFLIGHT_PATHS:-mobile/ios i18n}; QUIET=${TESTFLIGHT_QUIET:-600}; MAXW=${TESTFLIGHT_MAX_WAIT:-3600}; PWAIT=${TESTFLIGHT_PROCESS_WAIT:-1800}
UP=$DEV/.testflight-uploaded; BAD=$DEV/.testflight-bad; LAST=$DEV/testflight-last.json; LOG=$DEV/testflight.log; LOCK=$DEV/.testflight.lock
MODE=${1:-run}
say() { printf '%s %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$*"; }
tip() { git -C "$REPO" rev-parse --verify -q "refs/remotes/$RM/$BR" 2>/dev/null; }
fetch() { timeout 60 git -C "$REPO" fetch -q "$RM" "$BR" 2>/dev/null || say "fetch $RM $BR failed (offline?): using what was fetched last"; }
short() { printf %s "$1" | cut -c1-10; }
# does a..b touch the app's sources? An unknown or unrelated a (a rewritten main, a pruned commit) counts as changed.
changed() { git -C "$REPO" merge-base --is-ancestor "$1" "$2" 2>/dev/null || return 0
  # shellcheck disable=SC2086
  ! git -C "$REPO" diff --quiet "$1" "$2" -- $PATHS; }
mkdir -p "$DEV"

case "$MODE" in
  ensure) [ "${TESTFLIGHT_AUTO:-1}" != 0 ] || exit 0
          [ "$(stat -c %s "$LOG" 2>/dev/null || echo 0)" -gt $((8 << 20)) ] && mv -f "$LOG" "$LOG.1"
          setsid nohup "$0" run >> "$LOG" 2>&1 < /dev/null & exit 0;;
  status) if flock -n "$LOCK" true 2>/dev/null; then echo "not running"; else echo "running"; fi
          echo "main:     $(short "$(tip)") ($RM/$BR)"; echo "uploaded: $(short "$(cat "$UP" 2>/dev/null)")"; echo "bad:      $(short "$(cat "$BAD" 2>/dev/null)")"
          [ -f "$LAST" ] && cat "$LAST"; exit 0;;
  run|now|seed) ;;
  *) echo "usage: $0 [ensure|run|now|seed|status]" >&2; exit 2;;
esac

exec 9> "$LOCK"
if [ "$MODE" = run ]; then flock -n 9 || exit 0   # the one that runs looks at main again before it leaves
else flock 9; fi

if [ "$MODE" = seed ]; then fetch; t=$(tip); [ -n "$t" ] || { echo "no $RM/$BR" >&2; exit 1; }; printf '%s\n' "$t" > "$UP"; rm -f "$BAD"; say "seeded at $(short "$t"): the next upload is for a change after it"; exit 0; fi

# archive the tip $1 on the Mac and upload it; 0 when App Store Connect took the upload
upload() {
  local t=$1 out rc ver n arch line state
  [ -e "$WT/.git" ] || { git -C "$REPO" worktree prune 2>/dev/null; git -C "$REPO" worktree add --detach "$WT" "$t" > /dev/null 2>&1; } || { say "cannot make the checkout $WT"; return 1; }
  git -C "$WT" checkout -q --detach "$t" && git -C "$WT" clean -qfd || { say "cannot check out $(short "$t")"; return 1; }
  arch=${TESTFLIGHT_ARCHIVE:-$WT/scripts/ios-archive.sh}
  say "uploading $(short "$t") (waiting for mac-heavy)"
  out=$(mktemp "${TMPDIR:-/tmp}/testflight.XXXXXX")
  "$HERE/bp-lock.sh" "${TESTFLIGHT_LOCK:-mac-heavy}" -- "$arch" upload > "$out" 2>&1 < /dev/null 9>&-; rc=$?
  tail -40 "$out"
  line=$(grep -E '^version [0-9.]+, build number [0-9]+$' "$out" | tail -1); rm -f "$out"
  ver=$(printf %s "$line" | sed -n 's/^version \([0-9.]*\),.*/\1/p'); n=${line##* }
  if [ "$rc" != 0 ] || [ -z "$line" ]; then say "FAILED $(short "$t"): the archive or the upload (exit $rc)"; return 1; fi
  say "uploaded $(short "$t"): Backplane $ver ($n); waiting for Apple to process it"
  record() { printf '{"commit":"%s","version":"%s","build":"%s","state":"%s","at":"%s"}\n' "$t" "$ver" "$n" "$1" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$LAST.n" && mv -f "$LAST.n" "$LAST"; }
  record UPLOADED
  # App Store Connect has the upload: this commit is done whatever processing says (a build Apple refuses is said, and not uploaded twice)
  printf '%s\n' "$t" > "$UP"; rm -f "$BAD"
  line=$("$arch" builds --build "$n" --wait "$PWAIT" 2>/dev/null < /dev/null 9>&- | tail -1)
  state=$(printf %s "$line" | sed -n 's/.*"processing": *"\([A-Z_]*\)".*/\1/p')
  case "$state" in
    VALID) record VALID; say "Apple processed Backplane $ver ($n): $line";;
    FAILED|INVALID) record "$state"; say "Apple REFUSED Backplane $ver ($n): $line";;
    *) say "Backplane $ver ($n) is uploaded; Apple had not finished processing it after ${PWAIT}s (scripts/ios-archive.sh builds --build $n)";;
  esac
  return 0
}

if [ "$MODE" = now ]; then fetch; t=$(tip); [ -n "$t" ] || { echo "no $RM/$BR" >&2; exit 1; }
  export IOS_ARCHIVE_FORCE=1   # changed or not, and whether or not these sources went up before (scripts/ios-archive.sh)
  upload "$t"; rc=$?; [ "$rc" = 0 ] || printf '%s\n' "$t" > "$BAD"; exit "$rc"; fi

while :; do
  fetch; t=$(tip); u=$(cat "$UP" 2>/dev/null); bad=$(cat "$BAD" 2>/dev/null)
  [ -n "$t" ] || { say "no $RM/$BR"; exit 1; }
  if [ -z "$u" ]; then printf '%s\n' "$t" > "$UP"; say "first start: seeded at $(short "$t"), nothing uploaded"; exit 0; fi
  [ "$t" != "$u" ] && [ "$t" != "$bad" ] && changed "$u" "$t" || exit 0
  # main stands still for QUIET s, or MAXW s have passed since the change was seen
  say "$BR $(short "$t") changes the iOS app since $(short "$u"): waiting for $BR to stand still for ${QUIET}s"
  seen=$(date +%s); still=$seen
  while now=$(date +%s); [ $((now - still)) -lt "$QUIET" ] && [ $((now - seen)) -lt "$MAXW" ]; do
    sleep $(( QUIET < 30 ? (QUIET > 0 ? QUIET : 1) : 30 )); fetch; n=$(tip)
    if [ -n "$n" ] && [ "$n" != "$t" ]; then t=$n; still=$(date +%s); fi
  done
  # the tip that stood still may have undone the change (a revert)
  [ "$t" != "$bad" ] && changed "$u" "$t" || continue
  upload "$t" || printf '%s\n' "$t" > "$BAD"
done
