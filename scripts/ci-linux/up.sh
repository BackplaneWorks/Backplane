#!/bin/bash
# Build the Linux release tier's image (this machine's architecture, x64 or arm64) and (re)start one of its runners here (docs/release-runners.md):
#   up.sh bp-linux-release        build linux-x64: label bp-linux-release, roles "release nightly"
#   up.sh bp-linux-arm64          the arm64 build and smoke: the same roles
#   up.sh bp-linux-ops            publish, smoke linux-x64, nightly's plan and prune, the KiCad pins, the queue watchdog: roles "release nightly ops", small
# State under BP_CI (default ~/bp-ci for bp-linux-release, ~/bp-ci-NAME for the others): runner-home/ is the container's /home/runner volume, hooks/ what it
# mounts read-only. The registration token comes on stdin when the runner is not registered yet:
#   gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token | ssh box 'bash ~/ci-linux/up.sh NAME'
# Env: RUNNER_LABEL (the name), RUNNER_ROLES, RUNNER_CPUS, RUNNER_MEM (docker's form, e.g. 20g), SCCACHE_CACHE_SIZE, and BP_CI_HEAVY_LOCK: a file shared
# with the CI runner on the same machine, so that one heavy job runs at a time (job-started.sh; bp-linux-ops never takes it).
# It comes back with the machine: --restart unless-stopped. Never put a runner of this tier and a CI runner in one container, account or volume.
set -euo pipefail
name=${1:?up.sh RUNNER_NAME}; label=${RUNNER_LABEL:-$name}
case "$name" in *[!A-Za-z0-9._-]*) echo "up.sh: letters, digits, . _ - in a name" >&2; exit 2;; esac
here=$(cd "$(dirname "$0")" && pwd); ncpu=$(nproc)
ci=$HOME/bp-ci-$name; roles="release nightly"; cpus=$ncpu; mem=; image=bp-linux-release-runner
case "$name" in
  bp-linux-release) ci=$HOME/bp-ci;;
  bp-linux-ops) roles="release nightly ops"; cpus=4; mem=8g; BP_CI_HEAVY_LOCK=;;
esac
ci=${BP_CI:-$ci}; roles=${RUNNER_ROLES:-$roles}; cpus=${RUNNER_CPUS:-$cpus}; mem=${RUNNER_MEM:-$mem}; [ "$cpus" -le "$ncpu" ] || cpus=$ncpu
case " $roles " in *" ci "*) echo "up.sh: the ci role is up-ci.sh's, never the release tier's" >&2; exit 2;; esac
mkdir -p "$ci/runner-home" "$ci/hooks"
install -m 755 "$here/../runner-guard.sh" "$here/job-started.sh" "$here/../runners/job-completed.sh" "$ci/hooks/"
printf '%s\n' "$roles" > "$ci/hooks/runner-guard.roles"
opt=(); [ -z "$mem" ] || opt+=(--memory "$mem" --memory-swap "$mem")
rm -f "$ci/hooks/heavy.lock"
if [ -n "${BP_CI_HEAVY_LOCK:-}" ]; then
  echo "one heavy job at a time" > "$BP_CI_HEAVY_LOCK"; : > "$ci/hooks/heavy.lock"   # the mount's place in the read-only directory
  opt+=(-v "$BP_CI_HEAVY_LOCK:/opt/bp/hooks/heavy.lock:ro")
fi
docker build -q -t "$image" --build-arg UID="$(id -u)" "$here"
if [ ! -f "$ci/runner-home/actions-runner/.runner" ]; then
  [ ! -t 0 ] || { echo "not registered: pipe a registration token in" >&2; exit 1; }
  ( umask 077; cat > "$ci/runner-home/.reg-token" ); [ -s "$ci/runner-home/.reg-token" ] || { echo "empty token" >&2; exit 1; }
fi
docker rm -f "$name" >/dev/null 2>&1 || true
docker run -d --name "$name" --hostname "$name" --restart unless-stopped --init --stop-timeout 120 --cpus "$cpus" --cpu-shares 512 \
  --log-opt max-size=20m --log-opt max-file=2 "${opt[@]}" -e RUNNER_NAME="$name" -e RUNNER_LABEL="$label" -e SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-20G}" \
  -v "$ci/runner-home:/home/runner" -v "$ci/hooks:/opt/bp/hooks:ro" "$image" >/dev/null
echo "started $name (label $label, roles: $roles, $cpus CPUs${mem:+, $mem})"
