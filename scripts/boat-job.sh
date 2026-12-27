#!/bin/bash
# Run one command on a Boat build box from this worktree: the launcher the test/**/boat-*-job.sh scripts call.
#   scripts/boat-job.sh [--timeout SECS] [--wait SECS] [--artifact PATH]... [--size S] [--idle S] [--exclude GLOB]... [--include-file PATH]... [--no-reuse] -- CMD...
# It runs on the pool boxes scripts/cargo-q and scripts/dev-build.sh offload to (scripts/lib-boat.sh: bp-build-N, made from the snapshot bp-build-base
# with no environment, so nothing of the person's is on them), one job per box under the same lease, so a job never shares a box with a build:
#   1. a free lease: every box busy, it waits (said every minute), at most --wait SECS when given (then exit 75);
#   2. the worktree copied exactly to ~/ws/src on the box (bo_sync: tracked and untracked files, nothing git ignores; an --include-file such as
#      stage/<binary> goes with it as long as git does not ignore it), each --artifact path removed there, the box kept on until the job ends (bo_keep);
#   3. CMD from ~/ws/src with CI=1, under `timeout -k 30 SECS` (default 1800), streamed here and to the job's job.log, with its exit code;
#   4. each --artifact (a file or folder, relative to the worktree) copied back to <job>/artifacts/<its name>, however the command ended (a cancel too);
#   5. the lease released and the box's idle stop armed (bo_finish: scripts/boat-pool.sh reap).
# The job folder is $XDG_STATE_HOME/backplane/boat/jobs/<job> (~/.local/state/...); the first and last lines say it ("logs <folder>").
# --size, --idle, --exclude and --no-reuse are accepted from the launcher this replaces (removed in 3a37a3e8c3) and ignored: the pool's boxes have one
# size (BP_BOAT_TYPE), stop when idle, and keep their disk between jobs (apt installs, $HOME, ~/target), unlike that launcher's one-off sandboxes.
# Exit: the command's own code (200 and 201 become 1: to the lease they mean "every box busy" and "not this box"); 124 timed out; 75 no lease within --wait; 94 three boxes could not be had, probably a fault on this side, or there is no money for a start; 99 the command passed but an artifact could not be copied back (the line was dead, twice); 98 no box could be used.
set -u
HERE=$(cd "$(dirname "$0")" && pwd); . "$HERE/lib-boat.sh"; BO_HERE=$HERE
say() { echo "boat-job: $*" >&2; }
TIMEOUT=1800; WAIT=; ART=(); ARGS=("$@")
while [ $# -gt 0 ]; do
  case "$1" in
    --) shift; break ;;
    --timeout) TIMEOUT=${2:-}; shift 2 ;;
    --wait) WAIT=${2:-}; shift 2 ;;
    --artifact) ART+=("${2%/}"); shift 2 ;;
    --include-file|--size|--idle|--exclude|--budget-usd) shift 2 ;;
    --no-reuse|--setup-bend|--no-setup-bend) shift ;;
    *) say "ignoring '$1' before --"; shift ;;
  esac
done
[ $# -gt 0 ] || { say "usage: scripts/boat-job.sh [OPTIONS] -- CMD..."; exit 2; }
case "$TIMEOUT${WAIT:-0}" in ''|*[!0-9]*) say "bad --timeout or --wait"; exit 2 ;; esac
for a in "${ART[@]}"; do case "$a" in ''|/*|*..*) say "bad --artifact '$a' (a path inside the worktree)"; exit 2 ;; esac; done

if [ -z "${BP_BOAT_IDX:-}" ]; then
  # the caller: wait for a lease, then run this script again under it (bo_try sets BP_BOAT_IDX). A TERM or ^C here reaches the job, which cleans up.
  bo_ready || { say "Boat cannot be used from here (boat, rsync or flock missing, BP_NO_BOAT set, or boat failed a moment ago)"; exit 98; }
  export BJ_PIDFILE; BJ_PIDFILE=$(mktemp "${TMPDIR:-/tmp}/boat-job.XXXXXX")
  child=; stop() { local p; p=$(cat "$BJ_PIDFILE" 2>/dev/null); [ -n "$p" ] && kill -"$1" "$p" 2>/dev/null; [ -n "$child" ] && wait "$child"; rm -f "$BJ_PIDFILE"; exit "$2"; }
  trap 'stop TERM 143' TERM HUP; trap 'stop INT 130' INT
  # Keep bo_try as the sole lease owner. When all boxes are busy, probe
  # locks in one process instead of forking flock for every box every tick.
  # A competing waiter may win the race back to bo_try, so keep one deadline.
  start=$(python3 -I -c 'import time; print(time.monotonic())') || exit 98
  while :; do
    { bo_try "$0" "${ARGS[@]}"; rc=$?; echo "${BO_BAD:-}" > "$BJ_PIDFILE.bad"; exit "$rc"; } & child=$!; wait "$child"; rc=$?; child=
    BO_BAD=$(cat "$BJ_PIDFILE.bad" 2>/dev/null); rm -f "$BJ_PIDFILE.bad"
    [ "$rc" = 200 ] || { rm -f "$BJ_PIDFILE"; exit "$rc"; }
    python3 -I - "$(bo_dir)" "${BP_BOAT_POOL:-2}" "$WAIT" "$start" "$$" "${BP_BOAT_COOLDOWN:-300}" <<'PYWAIT' &
import fcntl, os, sys, time
directory, pool, wait, start, parent, cooldown = sys.argv[1:]
start = float(start)
limit = int(wait) if wait else float("inf")
locks = [open(os.path.join(directory, f"boat.{i}"), "a") for i in range(int(pool))]
report = 0
def left_out(i):  # bo_fault: bo_try passes this box over, so its free lease is no reason to try again
    try: return time.time() - os.stat(os.path.join(directory, f"boat.{i}.down")).st_mtime < int(cooldown)
    except OSError: return False
while os.getppid() == int(parent):
    elapsed = time.monotonic() - start
    if elapsed >= limit:
        sys.exit(75)
    if elapsed >= report:
        print(f"boat-job: every Boat box is busy; waiting ({int(elapsed)} s)", file=sys.stderr)
        report = elapsed + 60
    for i, lock in enumerate(locks):
        if left_out(i): continue
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            continue
        sys.exit(0)  # closes descriptors, then bo_try races for the free lease
    time.sleep(min(0.1, limit - elapsed))
sys.exit(98)
PYWAIT
    probe=$!; wait "$probe"; rc=$?
    if [ "$rc" != 0 ]; then
      rm -f "$BJ_PIDFILE"
      [ "$rc" = 75 ] && { say "no Boat box free within $WAIT s"; exit 75; }
      exit 98
    fi
  done
fi

# under the lease
echo $$ > "${BJ_PIDFILE:-/dev/null}"
root=$(git rev-parse --show-toplevel) || exit 98
i=$BP_BOAT_IDX; unset BP_BOAT_IDX; job="$(date +%s)-$$"
OUT=${XDG_STATE_HOME:-$HOME/.local/state}/backplane/boat/jobs/$job; mkdir -p "$OUT/artifacts" || exit 98
echo "job $job: logs and artifacts in $OUT"
id=$(bo_box "$i") || { rc=$?; [ "$rc" = 3 ] && exit 94; [ "$rc" = 2 ] && { say "no box${id:+: $id}"; exit 98; }; bo_fault "$i" "bp-build-$i cannot be used"; exit; }
say "running on Boat bp-build-$i ($id): $*"
pid=; rc=; cancelled=
finish() {   # however the run ended: artifacts back, the lease's box left to stop when idle
  local a e n c dead= part=$OUT/artifacts/.part
  for a in "${ART[@]}"; do
    [ -z "$dead" ] || { say "artifact $a: not copied: the line to the box is dead"; continue; }
    # into .part first: an artifact has its name only when all of it is here
    n=${a##*/}; rm -rf "$part"; mkdir -p "$part"
    { e=$(BO_SAY_FD=3 bo_back -rlp --no-times "$id:/home/user/ws/src/$(printf '%q' "$a")" "$part/" 2>&1 >/dev/null); c=$?; } 3>&2
    if [ "$c" = 0 ]; then { [ -e "$OUT/artifacts/$n" ] && cp -a "$part/." "$OUT/artifacts/" || mv "$part/$n" "$OUT/artifacts/"; } && say "artifact $a: copied" && continue; fi
    say "artifact $a: not copied: $(printf '%s' "$e" | tail -1)"
    [ ! -d "$part/$n" ] || { mv "$part/$n" "$OUT/artifacts/$n.incomplete"; say "artifact $a: the files that did arrive are in $n.incomplete"; }
    [ "$c" != 30 ] || { dead=1; [ "$rc" != 0 ] || rc=99; }
  done; rm -rf "$part"
  bo_finish "$i" "$id" "$job"; echo "exit $rc · logs $OUT"; exit "$rc"; }
on_signal() { cancelled=1; rc=$1; [ -n "$pid" ] && { kill -TERM "$pid" 2>/dev/null; wait "$pid" 2>/dev/null; }; say "cancelled"; finish; }
trap 'on_signal 143' TERM HUP; trap 'on_signal 130' INT
bo_keep "$i" "$id" "$job"
bo_sync "$id" "$root" "$job" || { say "could not copy the worktree to $id"; rc=98; finish; }
rm_art=; for a in "${ART[@]}"; do rm_art+="rm -rf $(printf '%q' "$a"); "; done
body="export CI=1; ulimit -s 65536 2>/dev/null; $rm_art exec timeout -k 30 $TIMEOUT $(printf '%q ' "$@")"
# the job script on the box (bo_run's, with its own traps here so a cancel still copies the artifacts back)
s=$({ echo '#!/bin/bash'; echo 'export PATH="$HOME/.cargo/bin:/usr/local/cargo/bin:$HOME/.bun/bin:/usr/local/bin:$PATH" BP_NO_BOAT=1 BP_ON_BOAT=1 BP_JOB=$HOME/.bpjobs/'"$job"
           bo_env; echo 'cd ~/ws/src || exit 96'; printf '%s\n' "$body"; })
# Install and exec in one detached call. A reconnect attaches to the same
# process, and an installation failure is still infrastructure status 98.
launch="echo $(printf '%s\n' "$s" | base64 -w0) | base64 -d > ~/.bpjobs/$job/run.sh || exit 98; exec bash ~/.bpjobs/$job/run.sh"
python3 -I "$HERE/boat-run.py" "$id" "$launch" > >(tee "$OUT/job.log") 2> >(tee -a "$OUT/job.log" >&2) & pid=$!
wait "$pid"; rc=$?; pid=
case "$rc" in
  124) say "timed out after $TIMEOUT s" ;;
  97) say "lost the connection to $id and could not get it back" ;;
  200|201) say "the command exited $rc; reported as 1"; rc=1 ;;
esac
finish
