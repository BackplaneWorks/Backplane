#!/bin/bash
# The auto-builder: follow upstream main (origin/main: only commits that are on GitHub are built), and for each new tip run the tests, build the hub and window, and publish them (dev-cut.sh); the app's watcher (fresh-watch.sh) takes it from there.
#   scripts/main-build.sh            stay in the foreground; Ctrl-C stops it
#   scripts/main-build.sh --once     build the tip now if it is new, then leave
#   scripts/main-build.sh ensure     start it detached unless one is already running (what the main hook calls; see install-hooks.sh)
#   scripts/main-build.sh status     running or not, the tip it built last, the tip that failed
#   scripts/main-build.sh retry      clear the failed mark so the current tip is built again
# It builds in a checkout of its own (default <repo>/.backplane/worktrees/main-build, detached at the tip: a worktree of the one clone, like every lane), so no worker's untracked files or half edits are in a build, with one shared
# target directory per crate (default /data/main-build with a data drive, else ~/.cache/main-build). Always the newest tip, never a dropped build: a merge while a build runs lets it finish (and publish if it passed), then the newest tip is built. A tip that failed is not
# tried again (except transient SIGKILL/SIGTERM kills, retried MAIN_TRANSIENT_RETRIES times, default 2); when a tip fails, the bar says why and main-build-notify.mjs launches a dedicated fix thread in Backplane (once per failing SHA; MAIN_NOTIFY=0 disables) so it fixes the failure and reports via the mailroom instead of posting as the person in the uberbot's chat.
# It fetches origin every MAIN_FETCH s (default 60), so a push made elsewhere (jlcjak's) is built too. Env: MAIN_BRANCH (main), MAIN_REMOTE (origin), MAIN_WT, MAIN_TARGET, GPUI_DEV_DIR, MAIN_POLL (s, default 3), MAIN_MIN_FREE_GB (20), MAIN_JANITOR_EVERY (s, 3600), MAIN_JANITOR_FREE_GB (150), MAIN_TRANSIENT_RETRIES (2), MAIN_RETRY_WAIT (30), MAIN_NOTIFY (1), MAIN_NOTIFY_CMD, and dev-build.sh's
# (BACKPLANE_DEV_PROFILE=1 scripts/main-build.sh: your own main builds with developer profiling, docs/DEV-PROFILE.md; never a nightly or release).
# The disk janitor (worktree-gc.sh --apply: landed worktrees, idle target dirs, stale bp-tmp entries, sccache over its cap) runs every MAIN_JANITOR_EVERY s, and every 5 minutes
# while the disk has under MAIN_JANITOR_FREE_GB (150 GB) free, so it acts long before the guard's "Disk nearly full" (under 75 GB on a machine with this janitor, BACKPLANE_DISK_WARN_GB); what it frees goes to $DEV/janitor.log.
# $DEV/janitor points at it: the guard runs it too before it tells the person the disk is full.
set -u
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_QUARANTINE_PATH
if [ -n "${BACKPLANE_AGENT_OWNER:-}" ]; then exec env -u BACKPLANE_AGENT_OWNER "$0" "$@"; fi   # the hub reaps marked processes (see fresh-watch.sh)
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$HERE   # status and retry only read shared refs. Only a builder needs the main checkout.
BR=${MAIN_BRANCH:-main}; DATA=${BP_DATA:-$([ -d /data ] && [ -w /data ] && echo /data || echo "$HOME/.cache")}; TG=${MAIN_TARGET:-$DATA/main-build}
DEV=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}; POLL=${MAIN_POLL:-3}; ST=$DEV/BUILD; FREE=${MAIN_MIN_FREE_GB:-20}; PIDF=$DEV/.main-build.pid
say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*"; }
status() { local msg; msg=$(printf '%s' "$2" | tr '\r\n' '  ' | sed 's/\\/\\\\/g; s/"/\\"/g'); printf '{"phase":"%s","text":"%s","done":0,"total":0}\n' "$1" "$msg" > "$ST.n" && mv -f "$ST.n" "$ST"; }
RM=${MAIN_REMOTE:-origin}; FETCH=${MAIN_FETCH:-60}; fetched=0
RETRY_MAX=${MAIN_TRANSIENT_RETRIES:-2}; RETRY_WAIT=${MAIN_RETRY_WAIT:-30}; retry_sha=; retry_n=0
notify_failure() {
  local sha=$1 rc=$2 why=$3 short subj logf helper out
  [ "${MAIN_NOTIFY:-1}" != 0 ] || return 0
  [ "$(cat "$DEV/.main-notified" 2>/dev/null)" = "$sha" ] && return 0
  short=$(printf '%s' "$sha" | cut -c1-10)
  subj=$(git -C "$WT" log -1 --format=%s "$sha" 2>/dev/null || git -C "$REPO" log -1 --format=%s "$sha" 2>/dev/null || true)
  logf=$DEV/.last-failure.log; [ -s "$logf" ] || logf=$DEV/main-build.log
  if [ -n "${MAIN_NOTIFY_CMD:-}" ]; then
    out=$("$MAIN_NOTIFY_CMD" "$sha" "$rc" "$why" "$logf" "$subj" 2>&1) && { printf '%s\n' "$sha" > "$DEV/.main-notified"; say "notified for $short${out:+: $out}"; return 0; }
    say "notify failed for $short: $out"; return 0
  fi
  command -v bun >/dev/null 2>&1 || { [ -x "${BUN_INSTALL:-$HOME/.bun}/bin/bun" ] && PATH=${BUN_INSTALL:-$HOME/.bun}/bin:$PATH; }
  helper=$WT/scripts/main-build-notify.mjs; [ -f "$helper" ] || helper=$HERE/main-build-notify.mjs
  if ! command -v bun >/dev/null 2>&1 || [ ! -f "$helper" ]; then
    say "notify skipped for $short: bun or $helper missing"; return 0
  fi
  out=$(timeout 20 bun "$helper" "$sha" "$rc" "$why" "$logf" "$subj" 2>&1) && { printf '%s\n' "$sha" > "$DEV/.main-notified"; say "notified for $short: $out"; return 0; }
  say "notify failed for $short: $out"; return 0
}
tip() { git -C "$REPO" rev-parse --verify -q "refs/remotes/$RM/$BR" 2>/dev/null; }   # never local main: a commit not pushed is never built
fetch() { now=$(date +%s); [ $((now - fetched)) -ge "$FETCH" ] || return 0; fetched=$now; timeout 60 git -C "$REPO" fetch -q "$RM" "$BR" 2>/dev/null || say "fetch $RM $BR failed (offline?): building what was fetched last"; }
built() { cat "$DEV/.main-built" 2>/dev/null; }
running() { [ -f "$PIDF" ] && p=$(cat "$PIDF" 2>/dev/null) && [ -n "$p" ] && [ "$p" != $$ ] && kill -0 "$p" 2>/dev/null && tr '\0' ' ' < "/proc/$p/cmdline" 2>/dev/null | grep -q main-build; }
mkdir -p "$DEV" "$TG"
# the target directory can vanish under a running loop (a wipe, a hand clean): make it again before each measure, so df never reads a missing path as "0 G free";
# empty when it still cannot be measured, and the bar says so instead of a blank number
free_gb() { mkdir -p "$TG" 2>/dev/null; df -BG --output=avail "$TG" 2>/dev/null | tail -1 | tr -dc 0-9; }
JAN_EVERY=${MAIN_JANITOR_EVERY:-3600}; JAN_FREE=${MAIN_JANITOR_FREE_GB:-150}; jan_at=0; trim_at=0
janitor() { local now a gap; now=$(date +%s); a=$(free_gb); gap=$JAN_EVERY; [ -n "$a" ] && [ "$a" -lt "$JAN_FREE" ] && gap=300
  [ $((now - jan_at)) -ge "$gap" ] || return 0; jan_at=$now
  [ "$(stat -c %s "$DEV/janitor.log" 2>/dev/null || echo 0)" -gt $((8 << 20)) ] && mv -f "$DEV/janitor.log" "$DEV/janitor.log.1"
  ( setsid nice -n 19 ionice -c3 "$HERE/worktree-gc.sh" --apply >> "$DEV/janitor.log" 2>&1 < /dev/null 8<&- & ); }
case "${1:-}" in
  ensure) running && exit 0
          LOGF=$DEV/main-build.log
          setsid nohup "$HERE/main-build.sh" >> "$LOGF" 2>&1 < /dev/null & exit 0;;
  status) if running; then echo "running (pid $(cat "$PIDF"))"; else echo "not running"; fi
          echo "main:  $(tip | cut -c1-10) ($RM/$BR)"; echo "built: $(built | cut -c1-10)"; echo "bad:   $(cat "$DEV/.main-bad" 2>/dev/null | cut -c1-10)"
          [ -s "$DEV/.main-notified" ] && echo "notified: $(cat "$DEV/.main-notified" 2>/dev/null | cut -c1-10)"; exit 0;;
  retry)  rm -f "$DEV/.main-bad" "$DEV/.main-notified"; say "cleared failed mark; main-build will retry $(tip | cut -c1-10)"; exit 0;;
esac
REPO=$(git -C "$HERE" worktree list --porcelain | awk 'NR==1{print substr($0,10)}')
WT=${MAIN_WT:-$REPO/.backplane/worktrees/main-build}
SELF=$(sha256sum < "$0")   # (what this loop runs: the tip's copy, when it differs, replaces it; see the checkout below)
running && { echo "main-build: already running (pid $(cat "$PIDF"))" >&2; exit 1; }
echo $$ > "$PIDF"
fetch; [ -n "$(tip)" ] || { echo "main-build: no $RM/$BR (git fetch $RM $BR)" >&2; exit 1; }
[ -d "$WT/.git" ] || [ -f "$WT/.git" ] || git -C "$REPO" worktree add --detach "$WT" "$(tip)" > /dev/null 2>&1 || { echo "main-build: cannot make the checkout $WT" >&2; exit 1; }
PID=
stop_build() { [ -n "$PID" ] && kill -TERM -- "-$PID" 2>/dev/null; [ -n "$PID" ] && wait "$PID" 2>/dev/null; PID=; }
trap 'echo; say "stopped"; stop_build; rm -f "$ST" "$ST.n" "$PIDF"; exit 0' INT TERM
trap 'rm -f "$PIDF"' EXIT
ln -sfn "$HERE/worktree-gc.sh" "$DEV/janitor"
say "following $RM/$BR in $REPO (built: $(built | cut -c1-10)); checkout $WT"
while :; do
  janitor; fetch; t=$(tip); b=$(built); bad=$(cat "$DEV/.main-bad" 2>/dev/null)
  if [ "$t" = "$b" ] || [ "$t" = "$bad" ]; then
    # a failed tip stays on the bar until a newer one comes
    if [ "$t" = "$bad" ] && [ -f "$DEV/.last-failure" ]; then status failed "$BR $(printf %s "$t" | cut -c1-10) failed in $(cut -c1-120 "$DEV/.last-failure")"; fi
    [ "${1:-}" = --once ] && exit 0; sleep "$POLL"; continue
  fi
  avail=$(free_gb)
  if [ -z "$avail" ]; then status failed "Not building $BR $(printf %s "$t" | cut -c1-10): cannot measure free space at $TG"; [ "${1:-}" = --once ] && exit 1; sleep 30; continue; fi
  if [ "$avail" -lt "$FREE" ]; then "$HERE/worktree-gc.sh" --apply >> "$DEV/janitor.log" 2>&1; avail=$(free_gb); fi   # lanes' merged worktrees and idle target dirs first
  # Only between builds. A manual trim takes the same directory lock exclusively.
  if [ "$TG" = /data/main-build ] && [ "${avail:-151}" -le 150 ] && (( SECONDS >= trim_at || avail < FREE )); then
    trim_at=$((SECONDS + 86400))
    BP_DATA="$DATA" MAIN_TARGET="$TG" "$HERE/worktree-gc.sh" --main-incremental-only --apply >> "$DEV/janitor.log" 2>&1
    avail=$(free_gb)
  fi
  if [ "${avail:-0}" -lt "$FREE" ]; then status failed "Not building $BR $(printf %s "$t" | cut -c1-10): ${avail}G free, need ${FREE}G"; [ "${1:-}" = --once ] && exit 1; sleep 30; continue; fi
  say "building $BR $(printf %s "$t" | cut -c1-10) (tests first)"
  # (the checkout too can vanish under a running loop: make it again rather than fail every tip)
  [ -e "$WT/.git" ] || { git -C "$REPO" worktree prune 2>/dev/null; git -C "$REPO" worktree add --detach "$WT" "$t" > /dev/null 2>&1; } || { say "cannot make the checkout $WT"; status failed "Not building $BR $(printf %s "$t" | cut -c1-10): cannot make the checkout $WT"; sleep 30; continue; }
  git -C "$WT" checkout -qf --detach "$t" && git -C "$WT" clean -qfd -e Cargo.lock || { say "cannot check out $t"; sleep "$POLL"; continue; }
  # this loop runs the tip's own main-build.sh: one started from a checkout that is behind (the main checkout's working tree) re-runs itself from the tip it just
  # checked out, so an old copy never keeps building main (an old one published builds without the embedded browser, the guard, voice and the browser helper)
  # (only into a copy that does this too: an older one takes its own pid for another builder and leaves)
  if [ -x "$WT/scripts/main-build.sh" ] && [ "$(sha256sum < "$WT/scripts/main-build.sh")" != "$SELF" ] && grep -q '^SELF=' "$WT/scripts/main-build.sh"; then say "main-build.sh changed at $(printf %s "$t" | cut -c1-10): restarting from it"; trap - INT TERM EXIT; exec "$WT/scripts/main-build.sh" "$@"; fi
  # the iOS app follows main too (ios-testflight-auto.sh: a tip that changes mobile/ios or i18n goes to TestFlight from the Mac mini, one upload per burst of
  # merges); detached, with the gate or without it, and never holds up this loop
  [ -x "$WT/scripts/ios-testflight-auto.sh" ] && "$WT/scripts/ios-testflight-auto.sh" ensure
  # clear any previous commit's failure record so an abnormal exit (e.g. OOM SIGKILL) never reports a stale reason
  rm -f "$DEV/.last-failure" "$DEV/.last-failure.log"
  # the build script of the commit being built, not this one's: a gate main adds (the guard, the smoke start) takes effect with the next build, not when this loop is restarted
  DB=$WT/scripts/dev-build.sh; [ -x "$DB" ] || DB=$HERE/dev-build.sh
  # Keep the lock in this loop through wait (including stop_build). The PID must be
  # dev-build itself, and neither its cache servers nor a detached janitor may keep fd 8.
  if ! exec 8<"$TG" || ! flock --shared 8; then say "cannot lock $TG"; exit 1; fi
  ( exec setsid env BQ_MAIN=1 MAIN_PREV="$b" BUILD_ROOT="$WT" HOST_TARGET="$TG/host" GPUI_TARGET="$TG/gpui" VOICE_TARGET="$TG/voice" "$DB" --gate ) 8<&- &
  PID=$!
  # a merge while a build runs does not drop it: the build finishes and publishes what passed, then the loop builds the newest tip (one build per burst of merges, never lost work)
  moved=
  while kill -0 "$PID" 2>/dev/null; do
    janitor
    if [ -z "$moved" ] && [ "$(tip)" != "$t" ]; then moved=1; say "$BR moved to $(tip | cut -c1-10): finishing the build of $(printf %s "$t" | cut -c1-10) first"; fi
    sleep 2
  done
  wait "$PID"; rc=$?; PID=; exec 8<&-
  if [ "$rc" = 0 ]; then printf '%s\n' "$t" > "$DEV/.main-built"; say "published $(printf %s "$t" | cut -c1-10)"; rm -f "$DEV/.main-bad" "$DEV/.main-notified"; retry_sha=; retry_n=0
    # the always-on Boat hub follows main too (docs/BOAT-HUB.md): copied there and run on probation by its own guard; never holds up this loop
    if [ -s "$HOME/.config/backplane/boat-hub/id" ] && [ "${BP_BOAT_HUB_UPDATE:-1}" != 0 ]; then ( setsid timeout 1200 "$HERE/boat-hub.sh" update --quiet >> "$DEV/boat-hub-update.log" 2>&1 < /dev/null & ); fi
  else
    if [ ! -s "$DEV/.last-failure" ]; then
      case "$rc" in
        137) printf '%s\n' "killed by SIGKILL (exit 137, likely OOM / systemd-oomd)" > "$DEV/.last-failure";;
        143) printf '%s\n' "killed by SIGTERM (exit 143)" > "$DEV/.last-failure";;
        *)   printf '%s\n' "dev-build exited with code $rc (no .last-failure written)" > "$DEV/.last-failure";;
      esac
    fi
    why=$(cat "$DEV/.last-failure" 2>/dev/null)
    short=$(printf '%s' "$t" | cut -c1-10)
    if [ "${1:-}" != --once ] && { [ "$rc" = 137 ] || [ "$rc" = 143 ]; }; then
      [ "$retry_sha" = "$t" ] || { retry_sha=$t; retry_n=0; }
      if [ "$retry_n" -lt "$RETRY_MAX" ]; then
        retry_n=$((retry_n + 1))
        say "transient failure (exit $rc) on $short: retry $retry_n/$RETRY_MAX in ${RETRY_WAIT}s ($why)"
        status building "Retrying $BR $short after exit $rc ($retry_n/$RETRY_MAX)"
        sleep "$RETRY_WAIT"; continue
      fi
    fi
    printf '%s\n' "$t" > "$DEV/.main-bad"
    say "FAILED $short (exit $rc): $why"
    status failed "$BR $short failed in $(cut -c1-120 "$DEV/.last-failure")"
    notify_failure "$t" "$rc" "$why"
  fi
  [ "${1:-}" = --once ] && exit "$rc"
done
