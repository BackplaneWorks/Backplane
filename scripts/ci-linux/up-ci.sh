#!/bin/bash
# Linux CI runners as containers, on a machine whose account may use Docker: the way to set one up without sudo (docs/ci.md). Run it on the machine:
#   gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token | ssh HOST 'bash bp-ci-setup/scripts/ci-linux/up-ci.sh --prefix linux'
# or without a token to put new hooks or limits in place on runners that are registered already. --dry-run prints the docker commands and stages the files.
#
# What holds (and setup-linux.sh's systemd units hold the same way):
#   * beside them two small runners, label backplane-light, for the short jobs (plan, author, check): they never wait behind a build, and a plan not behind
#     another run's author job, which takes minutes. --no-light leaves them out.
#   * role ci only: labels self-hosted, linux, x64, backplane, backplane-main (or backplane-light). The guard, its roles and the runner's .env are mounted read-only from the host.
#   * the job's account has no sudo, no capability and no-new-privileges, sees no home of the host and no Docker socket, and writes only to /ci.
#   * all runners together get --cpu-pct of the cores (75) and --mem-pct of the memory (40), at half the CPU weight of everything else. Each is one container.
#   * --restart unless-stopped: they come back with the machine. Nothing is a cache GitHub holds: /ci/cache stays on this disk, sccache within --sccache-gb.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
count=1; cpu_pct=75; mem_pct=40; prefix=linux; state=$HOME/bp-ci-runners; sccache_gb=12; min_free_gb=20; dry=0; light=1
die() { echo "up-ci: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
  case "$1" in
    --count) count=${2:?}; shift;; --cpu-pct) cpu_pct=${2:?}; shift;; --mem-pct) mem_pct=${2:?}; shift;; --prefix) prefix=${2:?}; shift;;
    --state) state=${2:?}; shift;; --sccache-gb) sccache_gb=${2:?}; shift;; --min-free-gb) min_free_gb=${2:?}; shift;; --dry-run) dry=1;; --no-light) light=0;;
    *) die "unknown argument $1";;
  esac; shift
done
for n in "$count" "$cpu_pct" "$mem_pct" "$sccache_gb" "$min_free_gb"; do case "$n" in ''|*[!0-9]*) die "not a number: $n";; esac; done
if [ "$count" -lt 1 ] || [ "$count" -gt 8 ]; then die "--count takes 1 to 8"; fi
if [ "$cpu_pct" -lt 10 ] || [ "$cpu_pct" -gt 90 ]; then die "--cpu-pct takes 10 to 90"; fi
if [ "$mem_pct" -lt 10 ] || [ "$mem_pct" -gt 80 ]; then die "--mem-pct takes 10 to 80"; fi
case "$prefix" in *[!A-Za-z0-9._-]*|'') die "--prefix takes letters, digits, . _ -";; esac
ncpu=${BP_CI_NCPU:-$(nproc)}; mem_kb=${BP_CI_MEM_KB:-$(awk '/^MemTotal:/ { print $2 }' /proc/meminfo)}; uid=1700; image=bp-ci-runner
cpus=$((ncpu * cpu_pct / 100 / count)); [ "$cpus" -ge 1 ] || cpus=1; mem_mb=$((mem_kb * mem_pct / 100 / count / 1024)); jobs=$((mem_mb / 1500)); [ "$jobs" -le "$cpus" ] || jobs=$cpus; [ "$jobs" -ge 2 ] || jobs=2
run() { if [ "$dry" = 1 ]; then printf 'would run:'; printf ' %q' "$@"; printf '\n'; else "$@"; fi; }
token=; if [ ! -t 0 ]; then token=$(head -c 200 | tr -d '[:space:]'); fi
mkdir -p "$state/hooks"
install -m 755 "$here/../runner-guard.sh" "$here/job-started.sh" "$here/../runners/job-completed.sh" "$state/hooks/"; rm -f "$state/hooks/runner-guard.roles"; echo ci > "$state/hooks/runner-guard.roles"
cat > "$state/hooks/env" <<EOF
ACTIONS_RUNNER_HOOK_JOB_STARTED=/opt/bp/hooks/job-started.sh
ACTIONS_RUNNER_HOOK_JOB_COMPLETED=/opt/bp/hooks/job-completed.sh
BP_CI_CACHE=/ci/cache
BP_CI_MIN_FREE_GB=$min_free_gb
BP_CI_OWN_TMP=1
HOME=/ci/home
CARGO_HOME=/ci/cache/cargo
RUSTUP_HOME=/ci/cache/rustup
GRADLE_USER_HOME=/ci/cache/gradle
ANDROID_USER_HOME=/ci/cache/android
CARGO_BUILD_JOBS=$jobs
SCCACHE_CACHE_SIZE=${sccache_gb}G
PATH=/ci/cache/cargo/bin:/opt/android-sdk/platform-tools:/opt/android-sdk/emulator:/opt/android-sdk/cmdline-tools/latest/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
LANG=C.UTF-8
EOF
chmod 644 "$state/hooks/env" "$state/hooks/runner-guard.roles"
[ "$mem_mb" -ge 14000 ] || echo "up-ci: WARNING: ${mem_mb} MiB a runner: compiling the hub takes more than 9 GB; fewer runners or a higher --mem-pct" >&2
echo "up-ci: $count runner(s) ${prefix}-ci-1..$count, each $cpus CPUs, ${mem_mb} MiB, cargo -j $jobs"
run docker build -q --label works.backplane.runner=ci -t "$image" -f "$here/Dockerfile.ci" "$here"
echo "one heavy job at a time" > "$state/heavy.lock"; : > "$state/hooks/heavy.lock"   # shared with a release runner on the same machine (up.sh, BP_CI_HEAVY_LOCK): one heavy job at a time
kvm=(); [ ! -e /dev/kvm ] || kvm=(--device /dev/kvm --group-add "$(stat -c %g /dev/kvm)")   # the Android emulator
names=$(seq 1 "$count"); [ "$light" = 0 ] || names="$names light light-2"
for i in $names; do
  n=$prefix-ci-$i; vol=bp-ci-$i; label=backplane,backplane-main; c=$cpus; m=$mem_mb
  heavy=(-v "$state/heavy.lock:/opt/bp/hooks/heavy.lock:ro"); [ "$count" = 1 ] || heavy=()
  case "$i" in light*) label=backplane-light; c=2; m=3072; heavy=();; esac
  run docker volume create "$vol"; run docker volume create bp-ci-cache   # the cache is one for all: sccache, cargo, rustup, gradle; target/ is a runner's own
  # the volume's top, and the runner's directory with root's .env in it, belong to the job's account; the file itself is mounted over below
  run docker run --rm --user 0 --entrypoint sh -v "$vol:/ci" -v "bp-ci-cache:/ci/cache" "$image" -c "mkdir -p /ci/runner && touch /ci/runner/.env && chown $uid:$uid /ci /ci/runner /ci/cache"
  if [ -n "$token" ]; then
    if [ "$dry" = 1 ]; then echo "would run: put the registration token in $vol"
    else printf %s "$token" | docker run --rm -i --entrypoint sh -v "$vol:/ci" "$image" -c 'umask 077; cat > /ci/.reg'; fi
  fi
  [ "$dry" = 1 ] || docker rm -f "$n" >/dev/null 2>&1 || true
  run docker run -d --name "$n" --hostname "$n" --restart unless-stopped --init --stop-timeout 120 -e RUNNER_NAME="$n" -e RUNNER_LABEL="$label" \
    --cap-drop ALL --security-opt no-new-privileges --pids-limit 8192 \
    --cpus "$c" --cpu-shares 512 --memory "${m}m" --memory-swap "${m}m" --shm-size 1g --oom-score-adj 500 --log-opt max-size=20m --log-opt max-file=2 \
    "${kvm[@]}" -v "$vol:/ci" -v "bp-ci-cache:/ci/cache" -v "$state/hooks:/opt/bp/hooks:ro" -v "$state/hooks/env:/ci/runner/.env:ro" "${heavy[@]}" "$image"
done
run docker image prune -f --filter label=works.backplane.runner=ci   # the images this one replaced
if [ "$dry" = 1 ]; then echo "up-ci: dry run, nothing was started"; else docker ps --filter "name=$prefix-ci-" --format '{{.Names}} {{.Status}}'; fi
