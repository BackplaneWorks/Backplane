#!/bin/bash
# One failed `boat list` does not pause the build boxes; an outage does, soon enough and with its reason (scripts/lib-boat.sh bo_list, bo_box, bo_down).
#   test/boat-list.sh [CASE]     exit 0 when it holds; every case at the same time (about 16 s)
#   BOAT_SCRIPTS=DIR             the scripts to test (default: this checkout's)
# No Boat, no network: every call names the stand-in below by its full path, and in the real one's place on PATH is a trap that only writes down that it was called.
set -eu
CASES="once always hangs hangs-once junk json-error new mark old-mark"
if [ $# = 0 ]; then
  pids=(); bad=0; for c in $CASES; do bash "$0" "$c" & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || bad=1; done; [ "$bad" = 0 ] || exit 1
  echo "boat-list: ok"; exit 0
fi
root=$(cd "$(dirname "$0")/.." && pwd); case=$1; . "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/boat-list.XXXXXX"); trap 'rm -rf "$T"' EXIT
S=$T/scripts; d=$T/locks; mkdir -p "$T/bin" "$T/real" "$d" "$S"; cp -r "${BOAT_SCRIPTS:-$root/scripts}/." "$S"
printf '#!/bin/bash\necho "$*" >> "%s/called"\nexit 1\n' "$T/real" > "$T/real/boat"; chmod +x "$T/real/boat"
sed -i "s|\bboat --no-update|$T/bin/boat --no-update|g" "$S"/lib-boat.sh "$S"/boat-*.sh; sed -i "s|\"boat\", \"--no-update\"|\"$T/bin/boat\", \"--no-update\"|g" "$S/boat-run.py"
export BOAT_API_URL=http://127.0.0.1:9 PATH=$T/real:/usr/bin:/bin BOAT_T=$T S BUILD_LOCK_DIR=$d BP_BOAT_POOL=1 BP_BOAT_LIST_SECS=1 BP_BOAT_LIST_WAITS="0.1 0.2 0.3" TMPDIR=$T BP_TMP=$T
for x in /usr/bin /bin; do [ ! -e "$x/boat" ] || { echo "boat-list: REFUSED: a boat that is not the stand-in is on PATH: $x/boat" >&2; exit 2; }; done
unset BP_BOAT_IDX BP_BOAT_KEY BP_NO_BOAT BP_ON_BOAT BP_BOAT_COOLDOWN; git init -q "$T/r"; : > "$T/lists"; : > "$T/news"; : > "$T/err"
fail() { echo "boat-list: FAILED: $case: $*" >&2; sed 's/^/    /' "$T/err" >&2; exit 1; }

cat > "$T/bin/boat" <<'EOF'
#!/bin/bash
# `list` does what the next line of $BOAT_T/plan says, the last one again and again
case "$2" in
  list) echo l >> "$BOAT_T/lists"; n=$(wc -l < "$BOAT_T/lists"); [ "$n" -le "$(wc -l < "$BOAT_T/plan")" ] || n='$'
    case "$(sed -n "${n}p" "$BOAT_T/plan")" in
      good) echo '{"sandboxes":[{"id":"bx_0","name":"bp-build-0","state":"idle"}]}';;
      none) echo '{"sandboxes":[]}';;
      junk) echo '{"sandboxes":[{"id":"bx_0","na';;
      hang) sleep 60 & wait;;
      bad) printf 'Error: request to the API failed: ECONNRESET for jane@example.org, key=abc123 %s\nat line two\n' "$(printf 'x%.0s ' {1..300})" >&2; exit 1;;
    esac;;
  new) echo n >> "$BOAT_T/news"; echo 'Error: no machine of this size is free'; exit 1;;
  *) echo "UNKNOWN call: $*" >&2; exit 64;;
esac
EOF
cat > "$T/bin/job" <<'EOF'
#!/bin/bash
# scripts/cargo-q under the lease: bo_cargo itself; copy, run and clean-up are left out
. "$S/lib-boat.sh"; bo_sync() { :; }; bo_keep() { :; }; bo_finish() { :; }; bo_run() { echo "$1" >> "$BOAT_T/ran"; }
bo_cargo "$@"; rc=$?; [ "$rc" = 98 ] && exit 98; exit "$rc"
EOF
chmod +x "$T/bin/boat" "$T/bin/job"
plan() { printf '%s\n' "$@" > "$T/plan"; }
job() { rc=0; t=$(date +%s%N); (cd "$T/r" && bash -c '. "$S/lib-boat.sh"; bo_try "$1" test' _ "$T/bin/job") 2>> "$T/err" || rc=$?; ms=$(( ($(date +%s%N) - t) / 1000000 )); }
lists() { wc -l < "$T/lists"; }
ran() { [ "$rc" = 0 ] && [ "$(cat "$T/ran" 2> /dev/null)" = bx_0 ] && [ ! -e "$d/boat.pause" ] || fail "the job is to run, and nothing to be marked (exit $rc)"; }
down() { [ "$rc" = 98 ] && [ ! -e "$T/ran" ] && [ -e "$d/boat.pause" ] && [ ! -e "$d/boat.0.down" ] || fail "Boat, and not the box, is to be marked down (exit $rc)"
  grep -qF "$1" "$d/boat.pause" && grep "building locally" "$T/err" | grep -qF "$1" || fail "the reason '$1' is to be in the mark and in what is said: $(cat "$d/boat.pause")"; }

case $case in
  once) plan bad good; job; ran; [ "$(lists)" = 2 ] || fail "asked $(lists) times"; grep -q 'ECONNRESET.*asking again' "$T/err" || fail "the first failure is not said";;
  junk) plan junk good; job; ran; [ "$(lists)" = 2 ] || fail "asked $(lists) times"; grep -q 'not a list.*asking again' "$T/err" || fail "why it was asked again is not said";;
  json-error) plan junk; job; down "not a list"; ! grep -q bx_0 "$d/boat.pause" || fail "the answer itself is not to be in the mark";;
  hangs-once) plan hang good; job; ran;;
  always) unset BP_BOAT_LIST_WAITS; plan bad; job; down ECONNRESET; [ "$(lists)" = 4 ] || fail "asked $(lists) times"
    [ "$ms" -ge 14000 ] && [ "$ms" -lt 25000 ] || fail "took $ms ms, not about 14 s"
    ! grep -qE 'jane|abc123|line two' "$d/boat.pause" "$T/err" || fail "an address, a key or a second line came along"
    [ "$(wc -l < "$d/boat.pause")" = 1 ] && [ "$(wc -c < "$d/boat.pause")" -lt 270 ] || fail "the mark is long: $(wc -c < "$d/boat.pause")";;
  hangs) plan hang; job; down "no answer in 1 s"; [ "$(lists)" = 4 ] && [ "$ms" -lt 15000 ] || fail "asked $(lists) times, $ms ms";;
  new) plan none; job; down "no machine of this size is free"; [ "$(wc -l < "$T/news")" = 1 ] || fail "a box was asked for $(wc -l < "$T/news") times";;
  mark) plan good; echo "no box: some reason" > "$d/boat.pause"; ready() { bash -c '. "$S/lib-boat.sh"; bo_ready'; }   # only the mark's age counts
    ! ready || fail "a new mark is to pause"; touch -d '10 minutes ago' "$d/boat.pause"; ready || fail "an old mark is not to pause";;
  old-mark) plan good; echo "no box" > "$d/boat.down"; touch -d '1 minute ago' "$d/boat.down"; was=$(stat -c %y "$d/boat.down")   # by an old copy of the scripts, in a worktree from before bo_fault
    bash -c '. "$S/lib-boat.sh"; bo_ready' || fail "an old copy's mark is not to pause"; job; ran
    plan bad; rm "$T/ran"; job; down ECONNRESET; [ "$(stat -c %y "$d/boat.down"; cat "$d/boat.down")" = "$was"$'\n'"no box" ] || fail "the old copy's mark was written to";;
  *) echo "boat-list: no case $case" >&2; exit 2;;
esac
[ ! -e "$T/real/called" ] || fail "the real boat's place was called: $(cat "$T/real/called")"
[ -z "$(ls "$T" | grep bo-err)" ] || fail "left behind: $(ls "$T" | grep bo-err)"
