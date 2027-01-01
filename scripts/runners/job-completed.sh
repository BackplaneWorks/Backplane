#!/bin/sh
# A CI runner's job-completed hook (ACTIONS_RUNNER_HOOK_JOB_COMPLETED; Windows: job-completed.ps1): leave nothing of this job for the next one.
#   * the checkout is deleted, whole. A job's code could have left a git hook, a .git/config or a build script there for the next job to run, and
#     a fresh shallow checkout costs seconds on our network.
#   * the job's temp directory is emptied; in a container of its own (BP_CI_OWN_TMP=1) so is /tmp.
#   * the two caches that do carry over stay (docs/ci.md): sccache (holds itself under SCCACHE_CACHE_SIZE) and this runner's target/ directories
#     under BP_CI_CACHE; a target/ no job has used for BP_CI_TARGET_DAYS (7) goes, and all of this runner's go when the disk has under
#     BP_CI_MIN_FREE_GB (50) free.
# It deletes only below the runner's own _work directory and BP_CI_CACHE, never follows a link out of them, and never fails the job (exit 0).
set +e   # the runner starts a hook with `bash -e`: a file that cannot be deleted must not fail a job that passed
below_work() { # is $1 a real directory below a _work directory?
  case "$1" in /*/_work/?*) [ -d "$1" ] && [ ! -L "$1" ];; *) return 1;; esac
}
ws=${GITHUB_WORKSPACE:-}
if below_work "$ws"; then
  chmod -R u+rwX "$ws" 2>/dev/null   # a read-only tree (a cargo registry copy, a Go module cache) still goes
  rm -rf "$ws" && echo "job-completed: removed the checkout $ws"
fi
tmp=${RUNNER_TEMP:-}
if below_work "$tmp"; then find "$tmp" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null; fi
if [ "${BP_CI_OWN_TMP:-}" = 1 ] && [ -f /.dockerenv ]; then find /tmp -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null; fi

cache=${BP_CI_CACHE:-}; mine="$cache/target/${RUNNER_NAME:-}"
if [ -n "$cache" ] && [ -n "${RUNNER_NAME:-}" ] && [ -d "$mine" ] && [ ! -L "$mine" ]; then
  # one target/ per crate directory: <cache>/target/<runner>/native/host and the like, two levels down
  find "$mine" -mindepth 2 -maxdepth 2 -type d -mtime +"${BP_CI_TARGET_DAYS:-7}" -exec rm -rf {} + 2>/dev/null
  free_gb=$(df -Pk "$cache" 2>/dev/null | awk 'NR == 2 { print int($4 / 1048576) }')
  if [ -n "$free_gb" ] && [ "$free_gb" -lt "${BP_CI_MIN_FREE_GB:-50}" ]; then
    find "$mine" -mindepth 1 -maxdepth 1 -exec rm -rf {} + 2>/dev/null
    echo "job-completed: $free_gb GB free under $cache: dropped this runner's target directories"
  fi
fi
exit 0
