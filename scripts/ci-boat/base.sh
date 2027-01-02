#!/bin/bash
# Makes a Boat sandbox into the base that Linux CI runners start from (docs/ci.md, "More machines when jobs wait"). scripts/ci-boat/pool.py runs it on the sandbox, as
# root, and saves the sandbox as a snapshot. Every CI Boat is a copy of it, takes one job and is destroyed.
#   base.sh image    the CI container's file system (scripts/ci-linux/Dockerfile.ci, the image our Linux host runs), the hooks, the caches' directories
#   base.sh warm     main checked out where the runner checks out, and ci.yml's Linux builds made once, incrementally, in that container
# The job runs in the container: no capability, no-new-privileges, no Docker socket, nothing of the sandbox's own (its agent, its token) in sight.
# Nothing here is a secret: no login, no token, no registration.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)   # a copy of scripts/: ci-boat/, ci-linux/, runners/ and runner-guard.sh
[ "$(id -u)" = 0 ] || { echo "base.sh: run as root" >&2; exit 1; }
H=/opt/bp/hooks
case "${1:-}" in
image)
  # a copy of the last base answers before its disk and its name lookup are there
  for _ in $(seq 240); do
    if { [ ! -d /var/lib/ascii-lazy ] || [ -e /var/lib/ascii-lazy/hydration-done ]; } && getent hosts auth.docker.io github.com > /dev/null; then break; fi; sleep 5
  done
  docker build -q -t bp-ci-runner -f "$here/../ci-linux/Dockerfile.ci" "$here/../ci-linux"
  install -d -m 755 /opt/bp $H
  # the image as one file (start.sh says why), what its ENV lines say beside it, and nothing of it left with Docker
  c=$(docker create bp-ci-runner); rm -f /opt/bp/image.sqfs
  docker export "$c" | mksquashfs - /opt/bp/image.sqfs -tar -comp zstd -Xcompression-level 6 -noappend -quiet -no-progress
  docker image inspect bp-ci-runner --format '{{range .Config.Env}}{{println .}}{{end}}' | grep . > /opt/bp/image.env
  docker rm "$c" > /dev/null; docker rmi -f bp-ci-runner > /dev/null; docker builder prune -af > /dev/null 2>&1 || true
  install -d -o 1700 -g 1700 /ci /ci/runner /ci/cache
  install -m 755 "$here/../runner-guard.sh" "$here/../ci-linux/job-started.sh" "$here/../runners/job-completed.sh" $H/
  echo ci > $H/runner-guard.roles
  # fewer tests at once than processors: the host has withheld up to half of them under load, and tests with a time limit then miss it
  cat > $H/env <<EOF
ACTIONS_RUNNER_HOOK_JOB_STARTED=$H/job-started.sh
ACTIONS_RUNNER_HOOK_JOB_COMPLETED=$H/job-completed.sh
BP_CI_CACHE=/ci/cache
BP_CI_MIN_FREE_GB=20
BP_CI_OWN_TMP=1
BP_CI_INCREMENTAL=1
NEXTEST_TEST_THREADS=${BP_CI_TEST_THREADS:-10}
HOME=/ci/home
CARGO_HOME=/ci/cache/cargo
RUSTUP_HOME=/ci/cache/rustup
GRADLE_USER_HOME=/ci/cache/gradle
ANDROID_USER_HOME=/ci/cache/android
PATH=/ci/cache/cargo/bin:/opt/android-sdk/platform-tools:/opt/android-sdk/emulator:/opt/android-sdk/cmdline-tools/latest/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
LANG=C.UTF-8
EOF
  chmod 644 $H/env $H/runner-guard.roles
  install -m 755 "$here/start.sh" /opt/bp/start.sh; install -m 755 "$here/warm.sh" /opt/bp/warm.sh
  ;;
warm) /opt/bp/start.sh warm;;
*) sed -n '2,8p' "$0"; exit 2;;
esac
