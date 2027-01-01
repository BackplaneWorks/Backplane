#!/bin/sh
# The job-started hook (ACTIONS_RUNNER_HOOK_JOB_STARTED) of a runner that shares its machine with another tier's: the guard first, then one heavy job at a
# time. Two optimised builds at once need more memory than the machine has, and the kernel then ends one of them. The lock is held by a process of this
# job, which the runner ends with the job, as it does every process a job leaves (and the kernel frees it when the container or the machine goes).
#   Linux   heavy.lock beside this file, which up.sh and up-ci.sh mount read-only into both containers
#   macOS   the file heavy.lock names, the Mac's build lock (/tmp/bp-mac-heavy.lockf): CI's steps and scripts/mac-build.sh take it as well
# No such file, or an empty one (the place where the shared one would be mounted): this runner's jobs are small and never wait.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
sh "$here/runner-guard.sh"
lock=$here/heavy.lock; max=${BP_CI_HEAVY_WAIT_S:-7200}
[ -s "$lock" ] || exit 0
echo "one heavy job at a time on this machine: waiting for the lock"
if [ "$(uname -s)" = Darwin ]; then
  got=$(mktemp "${TMPDIR:-/tmp}/heavy.XXXXXX"); trap 'rm -f "$got"' EXIT
  # not nohup: under a LaunchDaemon macOS's own ends at once ("can't detach from console"), and the job with it
  # shellcheck disable=SC2016  # a script for sh -c: its $1 is its own
  (trap '' HUP; exec lockf -k -t "$max" "$(cat "$lock")" sh -c 'echo held > "$1"; exec sleep 86400' hold "$got") < /dev/null > /dev/null 2>&1 &
  p=$!
  until [ -s "$got" ]; do kill -0 "$p" 2>/dev/null || { echo "the other build on this machine did not finish in time" >&2; exit 1; }; sleep 1; done
else
  exec 9< "$lock"
  flock -w "$max" -x 9 || { echo "the other build on this machine did not finish in time" >&2; exit 1; }
  setsid sleep infinity < /dev/null > /dev/null 2>&1 &
fi
echo "the lock is ours"
