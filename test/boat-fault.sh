#!/bin/bash
# One job leaves out at most two build boxes; when a third fails for it, the fault is probably on this side (scripts/lib-boat.sh bo_fault, bo_try).
#   test/boat-fault.sh [CASE]    exit 0 when it holds; every case at the same time (about 5 s)
#   BOAT_SCRIPTS=DIR             the scripts to test (default: this checkout's)
# And when Boat starts no box because there is no money (bo_money), no box is left out, no second one is tried, and it is said in words.
# scripts/cargo-q and scripts/boat-job.sh themselves, with the real bo_box, bo_sync and rsync. No Boat, no network: every call names the stand-in below by
# its full path, and in the real one's place on PATH is a trap that only writes down that it was called.
set -eu
CASES="refused refused-local refused-dev dead-two dead-one again job money money-error money-new money-job money-dev"
if [ $# = 0 ]; then
  pids=(); bad=0; for c in $CASES; do bash "$0" "$c" & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || bad=1; done; [ "$bad" = 0 ] || exit 1
  echo "boat-fault: ok"; exit 0
fi
root=$(cd "$(dirname "$0")/.." && pwd); case=$1; . "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/boat-fault.XXXXXX"); trap 'rm -rf "$T"' EXIT
S=$T/scripts; d=$T/locks; mkdir -p "$T/bin" "$T/real" "$d" "$S"; cp -r "${BOAT_SCRIPTS:-$root/scripts}/." "$S"
printf '#!/bin/bash\necho "$*" >> "%s/called"\nexit 1\n' "$T/real" > "$T/real/boat"; chmod +x "$T/real/boat"
sed -i "s|\bboat --no-update|$T/bin/boat --no-update|g" "$S"/lib-boat.sh "$S"/boat-*.sh; sed -i "s|\"boat\", \"--no-update\"|\"$T/bin/boat\", \"--no-update\"|g" "$S/boat-run.py"
for x in /usr/bin /bin; do [ ! -e "$x/boat" ] || { echo "boat-fault: REFUSED: a boat that is not the stand-in is on PATH: $x/boat" >&2; exit 2; }; done
# keeping a box on and its clean-up are left out, and so is the run: it writes down its box
echo 'bo_keep() { :; }; bo_finish() { :; }; bo_run() { echo "$1" >> "$BOAT_T/ran"; }' >> "$S/lib-boat.sh"
sed -i '1a [ -z "${BQ_HELD:-}" ] || [ -n "${BP_BOAT_IDX:-}" ] || { echo local >> "$BOAT_T/ran"; exit 0; }' "$S/cargo-q"   # what runs in a slot here
unset BQ_HELD BQ_MAIN BQ_OFFLOAD BQ_FAIR BP_NO_BOAT BP_ON_BOAT BP_BOAT_IDX BP_BOAT_BAD BO_BAD BP_BOAT_COOLDOWN BUILD_ROOT BACKPLANE_DEV_STATUS
export BOAT_API_URL=http://127.0.0.1:9 PATH=$T/real:/usr/bin:/bin BOAT_T=$T BUILD_LOCK_DIR=$d GPUI_DEV_DIR=$T/dev BP_TMP=$T TMPDIR=$T XDG_STATE_HOME=$T/state
export BQ_NO_SCOPE=1 BUILD_SLOTS=0 BQ_OFFLOAD_AFTER=0 BQ_WAIT_MAX=20 BP_BOAT_POOL=5 BP_BOAT_AFFINITY=0
cat > "$T/bin/boat" <<'EOS'
#!/bin/bash
# five running boxes; `ssh` is refused by those in $BOAT_T/refuse, as by an ssh that does not take its own config; else the copy goes to a folder
case "$2" in
  list) printf '{"sandboxes":['; for i in 0 1 2 3 4; do [ $i = 0 ] || printf ,; printf '{"id":"bx_%s","name":"bp-build-%s","state":"idle"}' $i $i; done; echo ']}';;
  ssh) b=$3; echo "$b" >> "$BOAT_T/copies"; grep -q "$b" "$BOAT_T/refuse" && { echo "Bad owner or permissions on /etc/ssh/ssh_config for jane@example.org" >&2; echo "a second line" >&2; exit 255; }
    shift 4; mkdir -p "$BOAT_T/box/$b"; exec bash -c "${*//\/home\/user/$BOAT_T/box/$b}";;
  exec) echo '{"stdout":""}';;
  resume|new) echo "$2" >> "$BOAT_T/starts"; cat "$BOAT_T/money" >&2 2> /dev/null; exit 1;;
  *) echo "UNKNOWN call: $*" >&2; exit 64;;
esac
EOS
chmod +x "$T/bin/boat"; for i in 0 1 2 3 4; do mkdir -p "$T/box/bx_$i/ws/src"; done
: > "$T/refuse"; : > "$T/err"; git init -q "$T/r"; cd "$T/r"; echo a > a
git -c user.name=t -c user.email=t@example.org commit -q --allow-empty -m one
fail() { echo "boat-fault: FAILED: $case: $*" >&2; sed 's/^/    /' "$T/err" >&2; exit 1; }
refuse() { printf 'bx_%s\n' "$@" > "$T/refuse"; }
job() { rc=0; timeout 40 "$@" > "$T/out" 2>> "$T/err" || rc=$?; }
marks() { local m; m=$(cd "$d"; ls | sed -n 's/^boat\.\([0-9]*\)\.down$/\1/p' | tr '\n' ' '); [ "$m" = "$1" ] || fail "left out: '$m', not '$1'"; [ ! -e "$d/boat.pause" ] || fail "the pool is paused"; }
ran() { [ "$rc:$(cat "$T/ran" 2> /dev/null)" = "0:$1" ] || fail "to run on $1; exit $rc, ran on $(cat "$T/ran" 2> /dev/null)"; }
said() { [ "$(grep -c 'the third box that fails for this job, after bp-build-0 and bp-build-1. The fault is probably on this side.*: Bad owner or permissions on /etc/ssh/ssh_config for \.\.\.\. No more' "$T/err")" = 1 ] || fail "what is wrong is to be said once, with the first line of the error"
  [ "$(wc -l < "$T/copies")" = 3 ] || fail "asked $(wc -l < "$T/copies") boxes, not 3"; }

# what Boat answers when the plan and the wallet are empty (Dec 26)
broke() { sed -i "s/\"state\":\"idle\"/\"state\":\"$1\"/" "$T/bin/boat"
  printf '%s\n' '{"code":"billing_required","error":"Your plan'"'"'s included time is used up and your wallet is empty. Add money to your wallet to continue.\nBilling: https://boat.dev/dashboard?tab=billing","event":"error","status":402}' > "$T/money"; }
unpaid() { [ "$rc" = 94 ] && [ ! -e "$T/ran" ] || fail "exit $rc, not 94, or it ran"; marks ""; [ "$(wc -l < "$T/starts")" = 1 ] || fail "asked for $(wc -l < "$T/starts") starts, not 1"
  [ "$(grep -c 'no money: Boat starts no box.*wallet is empty.*not at fault.*https://boat.dev/dashboard?tab=billing' "$T/err")" = 1 ] || fail "that the money is out is to be said once"
  ! grep -qE 'is left out for|cannot be used|resume of|probably on this side|building locally' "$T/err" || fail "a box, or this side, is blamed"; }

case $case in
  money) broke stopped; job "$S/cargo-q" test; unpaid;;
  money-error) broke error; job "$S/cargo-q" test; unpaid;;
  money-new) broke deleted; job "$S/cargo-q" test; unpaid; [ "$(cat "$T/starts")" = new ] || fail "not a new box: $(cat "$T/starts")";;
  money-job) broke stopped; job "$S/boat-job.sh" -- true; unpaid;;
  money-dev) broke stopped; mkdir -p native/host native/gpui native/voice; export BUILD_ROOT=$PWD GPUI_FEATURES= HOST_TARGET=$T/h GPUI_TARGET=$T/g VOICE_TARGET=$T/v GUARD_TARGET=$T/u BACKPLANE_DEV_STATUS=$T/status
    printf 'import sys\nprint("0.0.0-test")\n' > "$S/dev-version.py"; job "$S/dev-build.sh" --no-cut; unpaid;;
  refused) refuse 0 1 2 3 4; job "$S/cargo-q" test; [ "$rc" = 94 ] && [ ! -e "$T/ran" ] || fail "exit $rc, not 94, or it ran"; said; marks "0 1 ";;
  refused-local) refuse 0 1 2 3 4; export BUILD_SLOTS=1; { flock -x 7; sleep 4; } 7> "$d/slot.0" & sleep 0.2; job "$S/cargo-q" test; ran local; said; marks "0 1 ";;   # the slot here is taken at first
  refused-dev) refuse 0 1 2 3 4; mkdir -p native/host native/gpui native/voice; export BUILD_ROOT=$PWD GPUI_FEATURES= HOST_TARGET=$T/h GPUI_TARGET=$T/g VOICE_TARGET=$T/v GUARD_TARGET=$T/u BACKPLANE_DEV_STATUS=$T/status
    printf 'import sys\nprint("0.0.0-test")\n' > "$S/dev-version.py"; job "$S/dev-build.sh" --no-cut; [ "$rc" = 94 ] || fail "exit $rc, not 94"; said; marks "0 1 ";;
  dead-two) refuse 0 1; job "$S/cargo-q" test; ran bx_2; marks "0 1 ";;
  dead-one) refuse 0; job "$S/cargo-q" test; ran bx_1; marks "0 "; grep -q 'could not copy the worktree to bx_0; bp-build-0 is left out for 300s, trying another box' "$T/err" || fail "why it is left out is not said";;
  again) # the two a job has marked are its own for good: they fail it again after their time, and a good one is still found
    refuse 0 1; export BP_BOAT_COOLDOWN=2 BP_BOAT_POOL=3; { flock -x 7; sleep 8; } 7> "$d/boat.2" & sleep 0.2; job "$S/cargo-q" test; ran bx_2; [ "$(wc -l < "$T/copies")" -gt 3 ] || fail "they were not tried again"; marks "0 1 ";;
  job) # scripts/boat-job.sh asks bo_try again and again: the count is kept (a box that cannot be had: its resume fails)
    sed -i 's/"state":"idle"/"state":"stopped"/' "$T/bin/boat"; export BP_BOAT_POOL=3; { flock -x 7; sleep 3; } 7> "$d/boat.2" & sleep 0.2
    job "$S/boat-job.sh" -- true; [ "$rc" = 94 ] || fail "exit $rc, not 94"; marks "0 1 "; grep -q 'bp-build-2 cannot be used: the third box' "$T/err" || fail "it is not said why"
    [ -z "$(ls "$T" | grep '^boat-job')" ] || fail "left behind: $(ls "$T" | grep '^boat-job')";;
  *) echo "boat-fault: no case $case" >&2; exit 2;;
esac
[ ! -e "$T/real/called" ] || fail "the real boat's place was called: $(cat "$T/real/called")"
[ -z "$(ls "$T" | grep -E '^bo-')" ] || fail "left behind: $(ls "$T" | grep -E '^bo-')"
