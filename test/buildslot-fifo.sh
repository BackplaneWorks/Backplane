#!/bin/bash
# scripts/lib-buildslot.sh: a Boat-only waiter (BUILD_SLOTS=0, BQ_FAIR=1) uses its own boatline.* queue and never head-of-line blocks
# local-slot waiters when local slots are idle (and local-slot waiters in line.* never block Boat-only waiters), while FIFO ordering
# within each queue is preserved.
#   test/buildslot-fifo.sh        exit 0 when it holds
set -eu
HERE=$(cd "$(dirname "$0")/.." && pwd)
. "$HERE/scripts/lib-bptmp.sh"
T=$(mktemp -d "${BP_TMP:-${TMPDIR:-/tmp}}/bp-bqfifo-XXXX")
PIDS=()
cleanup() {
  local p
  for p in "${PIDS[@]:-}"; do
    [ -n "$p" ] && kill "$p" 2>/dev/null || true
  done
  for p in "${PIDS[@]:-}"; do
    [ -n "$p" ] && wait "$p" 2>/dev/null || true
  done
  rm -rf "$T"
}
trap cleanup EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

export BUILD_LOCK_DIR=$T/locks BQ_NO_SCOPE=1
mkdir -p "$BUILD_LOCK_DIR"

# 1. Boat-only waiter (BUILD_SLOTS=0) sitting at head of boatline.* must NOT block a local-slot waiter (BUILD_SLOTS=2)
bash -c '
  . "$1/scripts/lib-buildslot.sh"
  bo_ready() { return 0; }
  bo_try() { return 200; }
  BUILD_SLOTS=0 BQ_FAIR=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0 BQ_WAIT_MAX=30 \
    bq_run "" true
' sh "$HERE" >"$T/boat1.out" 2>"$T/boat1.err" &
BOAT1_PID=$!
PIDS+=("$BOAT1_PID")

# Wait until the Boat-only waiter has enqueued a ticket (up to 5s)
found=0
for _ in $(seq 1 50); do
  if ls "$BUILD_LOCK_DIR"/boatline.* >/dev/null 2>&1; then found=1; break; fi
  sleep 0.1
done
[ "$found" = 1 ] || fail "Boat-only waiter did not create a boatline.* ticket (dir: $(ls -A "$BUILD_LOCK_DIR"))"
! ls "$BUILD_LOCK_DIR"/line.* >/dev/null 2>&1 || fail "Boat-only waiter polluted local line.* queue: $(ls "$BUILD_LOCK_DIR"/line.*)"

# Local-slot waiter with BQ_FAIR=1 must acquire an idle local slot immediately (< 2s)
t0=$(date +%s)
rc=0
BUILD_SLOTS=2 BQ_FAIR=1 BP_NO_BOAT=1 BQ_WAIT_MAX=5 \
  bash -c '. "$1/scripts/lib-buildslot.sh"; bq_run "" sh -c "echo ran > \"$2\""' sh "$HERE" "$T/local.ran" || rc=$?
dt=$(( $(date +%s) - t0 ))
[ "$rc" = 0 ] || fail "local-slot waiter failed (rc=$rc) while Boat-only waiter was waiting"
[ -f "$T/local.ran" ] || fail "local-slot command did not run"
[ "$dt" -le 2 ] || fail "local-slot waiter was delayed ${dt}s behind Boat-only waiter"

# 2. A second Boat-only waiter still queues FIFO behind the first in boatline.*
bash -c '
  . "$1/scripts/lib-buildslot.sh"
  bo_ready() { return 0; }
  bo_try() { return 200; }
  BUILD_SLOTS=0 BQ_FAIR=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0 BQ_WAIT_MAX=30 \
    bq_run "" true
' sh "$HERE" >"$T/boat2.out" 2>"$T/boat2.err" &
BOAT2_PID=$!
PIDS+=("$BOAT2_PID")

cnt=0
for _ in $(seq 1 50); do
  cnt=$(ls "$BUILD_LOCK_DIR"/boatline.* 2>/dev/null | wc -l)
  [ "$cnt" -ge 2 ] && break
  sleep 0.1
done
[ "$cnt" -eq 2 ] || fail "expected 2 boatline.* tickets, got $cnt"
grep -q "place 2 in line" "$T/boat2.err" || fail "second Boat-only waiter did not queue at place 2: $(cat "$T/boat2.err")"

# Stop the two Boat-only waiters and verify stale/exited tickets clean up
kill "$BOAT1_PID" "$BOAT2_PID" 2>/dev/null || true
wait "$BOAT1_PID" "$BOAT2_PID" 2>/dev/null || true
PIDS=()
rm -f "$BUILD_LOCK_DIR"/boatline.*

# 3. Reverse direction: a local-slot waiter queued in line.* must NOT block a Boat-only waiter when a Boat box is free
flock "$BUILD_LOCK_DIR/slot.0" sleep 20 &
HOLD_PID=$!
PIDS+=("$HOLD_PID")
sleep 0.2

bash -c '
  . "$1/scripts/lib-buildslot.sh"
  BUILD_SLOTS=1 BQ_FAIR=1 BP_NO_BOAT=1 BQ_WAIT_MAX=20 \
    bq_run "" true
' sh "$HERE" >"$T/localw.out" 2>"$T/localw.err" &
LOCALW_PID=$!
PIDS+=("$LOCALW_PID")

found=0
for _ in $(seq 1 50); do
  if ls "$BUILD_LOCK_DIR"/line.* >/dev/null 2>&1; then found=1; break; fi
  sleep 0.1
done
[ "$found" = 1 ] || fail "local waiter did not create a line.* ticket"

t0=$(date +%s)
rc=0
bash -c '
  OUT=$2
  . "$1/scripts/lib-buildslot.sh"
  bo_ready() { return 0; }
  bo_try() { echo boat-ran > "$OUT"; return 0; }
  BUILD_SLOTS=0 BQ_FAIR=1 BQ_OFFLOAD=1 BQ_OFFLOAD_AFTER=0 BQ_WAIT_MAX=5 \
    bq_run "" true
' sh "$HERE" "$T/boat.ran" || rc=$?
dt=$(( $(date +%s) - t0 ))
[ "$rc" = 0 ] || fail "Boat-only waiter failed (rc=$rc) while local waiter was in line.*"
[ -f "$T/boat.ran" ] || fail "Boat-only command did not run"
[ "$dt" -le 2 ] || fail "Boat-only waiter was delayed ${dt}s behind local waiter"

echo "ok: Boat-only and local-slot FIFO queues do not head-of-line block each other"
