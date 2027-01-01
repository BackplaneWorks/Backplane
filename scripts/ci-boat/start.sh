#!/bin/bash
# A CI Boat's start (scripts/ci-boat/base.sh puts this at /opt/bp/start.sh). As root, by scripts/ci-boat/pool.py:
#   start.sh          one job: the runner with the one-time configuration in /tmp/bp-jit, named by /tmp/bp-name. Then the machine is switched off, and a
#                     CI Boat that is off is erased (it keeps no snapshots). Without a job for BP_CI_IDLE seconds (600) it is switched off too.
#   start.sh warm     scripts/ci-boat/warm.sh in the same container, for the base
# The container's file system is the image scripts/ci-linux/Dockerfile.ci makes, kept as one compressed file (base.sh) and mounted: Boat brings Docker's own
# images along only as an archive, which takes minutes to unpack. Docker has no way to run a directory, so the container's image is that system's top
# level with nothing in it (kilobytes, made here), and each directory is mounted into it. What a job writes there goes to a directory of this machine.
set -euo pipefail
B=/opt/bp; L=/var/lib/ascii-lazy; M=/run/bp-ci
[ "${1:-}" = warm ] || trap 'systemctl poweroff' EXIT
# A copy of the base fetches its files when they are first read, until all of it is on its own disk (one to four minutes). Building from it before that is slow,
# and tests see a file system of another kind: the job waits for it
if [ -d "$L" ]; then
  for _ in $(seq 960); do [ ! -e "$L/hydration-done" ] || break; sleep 0.5; done
  [ -e "$L/hydration-done" ] || { echo "start.sh: the disk was not there after 8 minutes" >&2; exit 1; }
fi
# the runner's directory and main's builds are one file too: a hundred thousand small ones are what made a copy's disk slow to arrive
[ ! -e /var/lib/bp-ci.img ] || mountpoint -q /ci || mount -o loop,noatime /var/lib/bp-ci.img /ci
if ! mountpoint -q $M/root; then
  mkdir -p $M/image $M/root /var/lib/bp-ci/upper /var/lib/bp-ci/work
  mount -t squashfs -o loop,ro,nosuid,nodev $B/image.sqfs $M/image
  mount -t overlay overlay -o "lowerdir=$M/image,upperdir=/var/lib/bp-ci/upper,workdir=/var/lib/bp-ci/work,nosuid,nodev" $M/root
fi
cp "$(command -v docker-init || echo /usr/libexec/docker/docker-init)" $M/root/usr/sbin/docker-init   # Docker's own is mounted there, and then covered by /usr
(cd $M/image; find . -mindepth 1 -maxdepth 1 -print0 | tar -c --null --no-recursion -T -) | docker import - bp-ci-top > /dev/null
run=(docker run --rm --init --cap-drop ALL --security-opt no-new-privileges --pids-limit 16384 --shm-size 2g --env-file $B/image.env --user 1700:1700 --workdir /ci)
for d in $M/image/*; do case "${d##*/}" in proc|sys|dev|tmp|run|ci) ;; *) if [ -d "$d" ] && [ ! -L "$d" ]; then run+=(-v "$M/root/${d##*/}:/${d##*/}"); fi;; esac; done
run+=(-v /ci:/ci -v $B/hooks:$B/hooks:ro -v $B/hooks/env:/ci/runner/.env:ro)
[ ! -e /dev/kvm ] || run+=(--device /dev/kvm --group-add "$(stat -c %g /dev/kvm)")
touch /ci/runner/.env
# a job reaches the internet, not this sandbox's own services (Boat's agent listens on every address)
iptables -C INPUT -i docker0 -j REJECT 2>/dev/null || iptables -I INPUT -i docker0 -j REJECT
if [ "${1:-}" = warm ]; then exec "${run[@]}" -v $B/warm.sh:/warm.sh:ro bp-ci-top bash /warm.sh; fi
name=$(cat /tmp/bp-name); case "$name" in ''|*[!A-Za-z0-9._-]*) echo "start.sh: bad runner name" >&2; exit 1;; esac
install -o 1700 -g 1700 -m 600 /tmp/bp-jit /ci/.jit; rm -f /tmp/bp-jit
ln -sfn warm "/ci/cache/target/$name"
# without a job by then it ends; what has one goes on, and so does what cannot be asked: the pool and the time limit end that
( sleep "${BP_CI_IDLE:-600}"; has=$(docker top bp-ci -eo pid,args) || exit 0; case "$has" in *Runner.Worker*) ;; *Runner.Listener*) docker stop bp-ci;; esac ) > /dev/null 2>&1 &
"${run[@]}" --name bp-ci bp-ci-top $B/entrypoint-ci.sh || true
