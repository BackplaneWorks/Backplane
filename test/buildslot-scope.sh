#!/bin/bash
# scripts/lib-buildslot.sh: a build holding a slot runs in a scope of its own in bpbuild.slice (systemd-oomd's candidate, not the hub's scope that started it),
# keeps its exit code, does not carry the slot's lock, and -j is this slot's share of free memory. Skips where there is no user systemd.
#   test/buildslot-scope.sh        exit 0 when it holds
set -eu
HERE=$(cd "$(dirname "$0")/.." && pwd)
. "$HERE/scripts/lib-bptmp.sh"
T=$(mktemp -d "${BP_TMP:-${TMPDIR:-/tmp}}/bp-bqscope-XXXX"); trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*"; exit 1; }
. "$HERE/scripts/lib-buildslot.sh"
export BUILD_LOCK_DIR=$T/locks BUILD_SLOTS=1 BP_NO_BOAT=1
(
  unset BP_ON_BOAT BQ_SEQ_BUILD_GB
  mkdir -p "$T"/{host,gpui}/fast
  threshold() { bq_parallel_build_gb "$1" "$T/host" "$T/gpui"; }
  [ "$(BP_ON_BOAT=1 threshold fast)" = 24 ] || fail "cold Boat builds must stay sequential at 16 GiB"
  touch "$T/host/fast/backplane-hub" "$T/gpui/fast/backplane-gpui"
  chmod +x "$T/host/fast/backplane-hub" "$T/gpui/fast/backplane-gpui"
  [ "$(threshold fast)" = 24 ] || fail "changed the desktop threshold"
  [ "$(BP_ON_BOAT=1 threshold release)" = 24 ] || fail "changed the release threshold"
  [ "$(BP_ON_BOAT=1 threshold fast)" = 14 ] || fail "warm Boat stays sequential"
  [ "$(BP_ON_BOAT=1 BQ_SEQ_BUILD_GB=30 threshold fast)" = 30 ] || fail "ignored the override"
)
if [ -z "$(BQ_NO_SCOPE= bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_scope; echo \${BQ_SCOPE[*]-}")" ]; then echo "skip: no user systemd here"; exit 0; fi
rc=0; bq_run '' sh -c 'cat /proc/self/cgroup > "$1"; ls -l /proc/self/fd > "$1.fd"; exit 7' sh "$T/cg" || rc=$?
[ "$rc" = 7 ] || fail "exit code $rc, not 7"
grep -q '/bpbuild.slice/run-.*\.scope$' "$T/cg" || fail "not in a scope of bpbuild.slice: $(cat "$T/cg")"
! grep -q "$T/locks/slot" "$T/cg.fd" || fail "the build holds the slot's lock: $(cat "$T/cg.fd")"
rc=0; BQ_NO_SCOPE=1 bq_run '' sh -c 'cat /proc/self/cgroup > "$1"' sh "$T/cg2" || rc=$?
[ "$rc" = 0 ] && ! grep -q bpbuild.slice "$T/cg2" || fail "BQ_NO_SCOPE=1 still made a scope"
# -j: three slots and 30 GB free give 5 jobs each (2 GB a job from a third of it), never all 15
J=$(BUILD_SLOTS=3 bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_mem_gb() { echo 30; }; nproc() { echo 32; }; bq_jobs")
[ "$J" = 5 ] || fail "bq_jobs gave $J with 3 slots and 30 GB, not 5"
J=$(BUILD_SLOTS=2 BQ_MAIN=1 bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_mem_gb() { echo 40; }; nproc() { echo 32; }; bq_jobs")
[ "$J" = 10 ] || fail "main was budgeted as an extra slot (got $J jobs, expected 10)"
# slots: capped at 2 on large desktops, and drops to 1 when MemAvailable < 20 GiB
S_HI=$(BUILD_SLOTS= bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_mem_gb() { echo 40; }; nproc() { echo 32; }; bq_slots")
[ "$S_HI" = 2 ] || fail "bq_slots gave $S_HI with 32 cores and 40 GB, not 2"
S_LO=$(BUILD_SLOTS= bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_mem_gb() { echo 19; }; nproc() { echo 32; }; bq_slots")
[ "$S_LO" = 1 ] || fail "bq_slots gave $S_LO with 19 GB free, not 1"
# slice limits: ~40% high / ~50% max and env overrides work
read -r HI MX < <(bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_slice_limits_mb")
[ "${HI:-0}" -gt 0 ] && [ "${MX:-0}" -ge "${HI:-0}" ] || fail "bq_slice_limits_mb invalid: $HI $MX"
read -r HI_O MX_O < <(BACKPLANE_BUILD_MEM_HIGH_MB=12345 BACKPLANE_BUILD_MEM_MAX_MB=23456 bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_slice_limits_mb")
[ "$HI_O" = 12345 ] && [ "$MX_O" = 23456 ] || fail "env overrides failed: $HI_O $MX_O"
# BQ_MAIN=1: prefers avoid OOM, does not leak slot.main fd, and shares the BUILD_SLOTS budget (never n+1 concurrent builds)
MAIN_SCOPE=$(BQ_NO_SCOPE= BQ_MAIN=1 bash -c ". '$HERE/scripts/lib-buildslot.sh'; bq_scope; echo \${BQ_SCOPE[*]-}")
case "$MAIN_SCOPE" in *ManagedOOMPreference=avoid*) ;; *) fail "BQ_MAIN=1 scope missing ManagedOOMPreference=avoid: $MAIN_SCOPE";; esac
rc=0; BQ_MAIN=1 bq_run '' sh -c 'ls -l /proc/self/fd > "$1.mfd"; exit 9' sh "$T/cg" || rc=$?
[ "$rc" = 9 ] || fail "BQ_MAIN exit code $rc, not 9"
! grep -q "$T/locks/slot" "$T/cg.mfd" || fail "BQ_MAIN child holds slot lock: $(cat "$T/cg.mfd")"
# while slot.main is held with BUILD_SLOTS=2, only 1 shared slot (slot.0) is available to lanes (slot.1 stays blocked)
( exec 9>"$T/locks/slot.main"; flock 9; sleep 5 ) & MPID=$!
( exec 9>"$T/locks/slot.0"; flock 9; sleep 5 ) & S0PID=$!
sleep 0.2
rc=0; BUILD_SLOTS=2 BQ_NO_SCOPE=1 BQ_WAIT_MAX=1 bq_run '' true 2>/dev/null || rc=$?
[ "$rc" = 75 ] || fail "second lane was not blocked while slot.main + slot.0 were held (rc=$rc)"
kill "$MPID" "$S0PID" 2>/dev/null || true; wait "$MPID" "$S0PID" 2>/dev/null || true
# while slot.0 and slot.1 are both held with BUILD_SLOTS=2, BQ_MAIN=1 waits until one frees rather than running a 3rd build
( exec 9>"$T/locks/slot.0"; flock 9; sleep 5 ) & S0PID=$!
( exec 9>"$T/locks/slot.1"; flock 9; sleep 1 ) & S1PID=$!
sleep 0.2
rc=0; BUILD_SLOTS=2 BQ_NO_SCOPE=1 BQ_MAIN=1 BQ_WAIT_MAX=4 bq_run '' sh -c 'echo ok > "$1"' sh "$T/main.ran" || rc=$?
[ "$rc" = 0 ] && [ -s "$T/main.ran" ] || fail "BQ_MAIN=1 did not run after slot.1 freed (rc=$rc)"
kill "$S0PID" "$S1PID" 2>/dev/null || true; wait "$S0PID" "$S1PID" 2>/dev/null || true
# while BQ_MAIN=1 is running with BUILD_SLOTS=2, it holds a real slot.$i lock so even a slot.main-unaware caller cannot exceed BUILD_SLOTS
( BUILD_SLOTS=2 BQ_NO_SCOPE=1 BQ_MAIN=1 bq_run '' sh -c 'echo up > "$1"; sleep 5' sh "$T/main.up" ) & MPID=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do [ -s "$T/main.up" ] && break; sleep 0.1; done
[ -s "$T/main.up" ] || fail "BQ_MAIN=1 did not start for slot-lock check"
busy=0
for i in 0 1; do bq_slot_busy "$T/locks/slot.$i" && busy=$((busy + 1)); done
[ "$busy" = 1 ] || fail "BQ_MAIN=1 should hold exactly 1 slot.\$i lock while running, got $busy"
! bq_slot_busy "$T/locks/slot.main" || fail "BQ_MAIN=1 should release slot.main once it holds slot.\$i"
kill "$MPID" 2>/dev/null || true; wait "$MPID" 2>/dev/null || true
echo "ok: a build runs in its own scope in bpbuild.slice, keeps its exit code, holds no slot lock, and caps slots & slice limits"
