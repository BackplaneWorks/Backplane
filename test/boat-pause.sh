#!/bin/bash
# A job with no local build slot (BUILD_SLOTS=0) that starts while the build boxes are paused waits for the pause to end (scripts/lib-buildslot.sh bq_boat, bq_run).
#   test/boat-pause.sh [CASE]    exit 0 when it holds; every case at the same time (about 6 s)
#   BOAT_SCRIPTS=DIR             the scripts to test (default: this checkout's)
# scripts/cargo-q and scripts/dev-build.sh themselves, up to where the job would run: that only writes down "box" or "local". No Boat, no network: in boat's
# place on PATH is a trap that writes down that it was called.
set -eu
CASES="ends-cargo ends-dev ends-unfair limit-cargo limit-dev off-cargo off-dev args local-cargo local-dev"
if [ $# = 0 ]; then
  pids=(); bad=0; for c in $CASES; do bash "$0" "$c" & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || bad=1; done; [ "$bad" = 0 ] || exit 1
  echo "boat-pause: ok"; exit 0
fi
root=$(cd "$(dirname "$0")/.." && pwd); case=$1; . "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/boat-pause.XXXXXX"); renewer=; trap '[ -z "$renewer" ] || kill "$renewer" 2> /dev/null || :; rm -rf "$T"' EXIT
S=$T/scripts; d=$T/locks; mkdir -p "$T/real" "$d" "$S"; cp -r "${BOAT_SCRIPTS:-$root/scripts}/." "$S"
printf '#!/bin/bash\necho "$*" >> "%s/called"\nexit 1\n' "$T/real" > "$T/real/boat"; chmod +x "$T/real/boat"
for x in /usr/bin /bin; do [ ! -e "$x/boat" ] || { echo "boat-pause: REFUSED: a real boat is on PATH: $x/boat" >&2; exit 2; }; done
echo 'bo_try() { echo box >> "$BOAT_T/ran"; }' >> "$S/lib-boat.sh"   # what goes to a box
sed -i '1a [ -z "${BQ_HELD:-}" ] || { echo local >> "$BOAT_T/ran"; exit 0; }' "$S/cargo-q" "$S/dev-build.sh"   # what runs in a slot here
unset BQ_HELD BQ_MAIN BQ_OFFLOAD BQ_FAIR BQ_WAIT_MAX BP_NO_BOAT BP_ON_BOAT BP_BOAT_IDX BUILD_ROOT BACKPLANE_DEV_STATUS
export PATH=$T/real:/usr/bin:/bin BOAT_T=$T BUILD_LOCK_DIR=$d GPUI_DEV_DIR=$T/dev BP_TMP=$T TMPDIR=$T BQ_NO_SCOPE=1 BUILD_SLOTS=0 BQ_OFFLOAD_AFTER=0 BP_BOAT_COOLDOWN=3
git init -q "$T/r"; cd "$T/r"
fail() { echo "boat-pause: FAILED: $case: $*" >&2; sed 's/^/    /' "$T/err" >&2; exit 1; }
pause() { echo "no box: some reason" > "$d/boat.pause"; }
job() { rc=0; s=$(date +%s%N); case "$case" in *-dev) timeout 30 bash "$S/dev-build.sh";; *) timeout 30 bash "$S/cargo-q" "${@:-test}";; esac > /dev/null 2> "$T/err" || rc=$?; ms=$(( ($(date +%s%N) - s) / 1000000 )); }
ran() { [ "$rc:$(cat "$T/ran" 2> /dev/null)" = "0:$1" ] || fail "to run in: $1; exit $rc, ran: $(cat "$T/ran" 2> /dev/null)"; }
never() { [ "$rc" = "$1" ] && [ ! -e "$T/ran" ] || fail "exit $rc, not $1, or it ran"; grep -q "$2" "$T/err" || fail "'$2' is not said"; }
once() { [ "$(grep -c 'paused (no box: some reason): waiting' "$T/err")" = 1 ] || fail "that it waits, and why, is to be said once"; ! grep -q 'waiting for  ' "$T/err" || fail "it says it waits for nothing"; }

pause
case $case in
  ends-*) [ "$case" != ends-unfair ] || export BQ_FAIR=0; job; ran box; once; [ "$ms" -ge 2000 ] || fail "it did not wait ($ms ms)";;
  limit-*) ( while :; do pause; sleep 0.5; done ) & renewer=$!; export BQ_WAIT_MAX=6; job; never 75 'for 6s.*paused: no box: some reason.*giving up'; once; [ "$ms" -ge 6000 ] || fail "it gave up after $ms ms";;
  off-*) export BP_NO_BOAT=1; job; never 2 'not waiting forever'; [ "$ms" -lt 3000 ] || fail "took $ms ms";;
  args) job test --no-run; never 2 'its arguments.*not waiting forever';;
  local-*) export BUILD_SLOTS=1; job; ran local; ! grep -q paused "$T/err" && [ "$ms" -lt 3000 ] || fail "it waited for the boxes ($ms ms)";;
  *) echo "boat-pause: no case $case" >&2; exit 2;;
esac
[ -z "$(ls "$d" | grep line)" ] || fail "tickets left: $(ls "$d" | grep line)"
[ ! -e "$T/real/called" ] || fail "the real boat's place was called: $(cat "$T/real/called")"
