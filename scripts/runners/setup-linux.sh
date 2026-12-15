#!/usr/bin/env bash
# The Linux CI runners of a machine of ours (h@backplane): GitHub Actions runners as systemd services that take ci.yml's Linux jobs (docs/ci.md).
#
#   scripts/runners/setup-linux.sh [options]            say what would be done, and write every file it would install into a staging directory
#   scripts/runners/setup-linux.sh --apply [options]    do it (asks sudo for: the account, the packages, the units). Safe to run again.
#   scripts/runners/setup-linux.sh status               the units, the slice's limits and use, the disk
#   scripts/runners/setup-linux.sh --apply uninstall    stop and remove the units (--token-file: also unregister); the cache directory stays
#
# What it sets up:
#   * an account of its own (--user, bp-ci): no login, no sudo, home in --root. The person's home is not there for a job: the units run with
#     ProtectHome=yes and a read-only system, so a test can neither read nor write ~/.backplane*, ssh keys or tokens.
#   * --count runners (default: one per 8 cores, at most 4), named <host>-ci-N, labels self-hosted, linux, x64, backplane. Role `ci` only
#     (scripts/runner-guard.sh): main and this repository's own pull requests, never a fork's, never a release (that is scripts/ci-linux's container).
#   * bpci.slice, the guardrail: all runners together get at most --cpu-pct of the cores (75) and --mem-pct of RAM (40; MemoryHigh at 85 % of that),
#     at half the CPU and IO weight of everything else and nice 10, and systemd-oomd kills in this slice first. Interactive work and the hub's own
#     builds (bpbuild.slice, in the person's session) keep the rest.
#   * hooks in <root>/hooks, owned by root: runner-guard.sh with its roles file (job started) and job-completed.sh (the checkout is deleted after
#     every job). Each runner's .env is written again from root's copy at every start, so a job cannot take the guard off for the next one.
#   * caches in <root>/cache that outlive a job: sccache (shared by the runners), one target/ per runner and crate, cargo's registry, rustup.
# Registration needs a token, which only a repo admin can make; nothing is registered without --token-file:
#   gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token > /run/user/$UID/bp-reg && \
#     scripts/runners/setup-linux.sh --apply --token-file /run/user/$UID/bp-reg       (the file is removed once used; the token is never printed)
# Then name the system in the repo variable: gh variable set CI_RUNNERS -b "linux" -R BackplaneWorks/Backplane   (docs/ci.md has the whole runbook)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
REPO_URL=https://github.com/BackplaneWorks/Backplane
RUNNER_V=2.338.2; RUNNER_SHA=baebf204307bac6193480852732f0aba2ae97b6c5597c244f4d5558390147c40          # actions-runner-linux-x64 (scripts/ci-linux/entrypoint.sh pins the same)
SCCACHE_V=0.19.0; SCCACHE_SHA=aa73c7270c997894038c0d8f0d297865f57569e1687883322bc431713d4bb9dd       # sccache x86_64-unknown-linux-musl
# what ci.yml installs with apt on GitHub's image (window, browser-linux), and a C toolchain with mold
PACKAGES="build-essential clang lld mold pkg-config git curl ca-certificates jq python3 zstd unzip xz-utils libxkbcommon-x11-dev libxcb1-dev libx11-xcb-dev
  libfontconfig-dev libfreetype-dev libasound2-dev libwayland-dev libvulkan-dev xvfb i3 mesa-vulkan-drivers libvulkan1 libnss3 libatk-bridge2.0-0 libgbm1
  libxkbcommon-x11-0 libxtst6 libx11-6 binutils"

apply=0; cmd=install; user=bp-ci; root=; count=; cpu_pct=75; mem_pct=40; token_file=; stage=; prefix=$(hostname -s 2>/dev/null || echo linux)
die() { echo "setup-linux: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
  case "$1" in
    --apply) apply=1;;
    --user) user=${2:?}; shift;;
    --root) root=${2:?}; shift;;
    --count) count=${2:?}; shift;;
    --cpu-pct) cpu_pct=${2:?}; shift;;
    --mem-pct) mem_pct=${2:?}; shift;;
    --name-prefix) prefix=${2:?}; shift;;
    --token-file) token_file=${2:?}; shift;;
    --stage) stage=${2:?}; shift;;
    install|status|uninstall) cmd=$1;;
    -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0;;
    *) die "unknown argument $1 (see --help)";;
  esac
  shift
done
ncpu=${BP_CI_NCPU:-$(nproc)}; mem_kb=${BP_CI_MEM_KB:-$(awk '/^MemTotal:/ { print $2 }' /proc/meminfo)}
[ -n "$root" ] || { if [ -d /data ]; then root=/data/bp-ci; else root=/var/lib/bp-ci; fi; }
[ -n "$count" ] || { count=$((ncpu / 8)); [ "$count" -ge 1 ] || count=1; [ "$count" -le 4 ] || count=4; }
for n in "$count" "$cpu_pct" "$mem_pct"; do case "$n" in ''|*[!0-9]*) die "not a number: $n";; esac; done
if [ "$count" -lt 1 ] || [ "$count" -gt 16 ]; then die "--count takes 1 to 16"; fi
if [ "$cpu_pct" -lt 10 ] || [ "$cpu_pct" -gt 100 ]; then die "--cpu-pct takes 10 to 100"; fi
if [ "$mem_pct" -lt 10 ] || [ "$mem_pct" -gt 80 ]; then die "--mem-pct takes 10 to 80"; fi
case "$root" in /*) ;; *) die "--root must be an absolute path";; esac
case "$root" in /home/*|/root/*|/tmp/*|/) die "--root must be outside /home, /root and /tmp (the units hide those from a job): $root";; esac
case "$user$prefix" in *[!A-Za-z0-9._-]*) die "--user and --name-prefix take letters, digits, . _ -";; esac
[ -z "$token_file" ] || [ -s "$token_file" ] || die "--token-file $token_file is missing or empty"
[ -z "$token_file" ] || token_file=$(cd "$(dirname "$token_file")" && pwd)/$(basename "$token_file")

# say what would be done, or do it
run() { if [ "$apply" = 1 ]; then "$@"; else printf 'would run:'; printf ' %q' "$@"; printf '\n'; fi; }
root_run() { if [ "$(id -u)" = 0 ]; then run "$@"; else run sudo "$@"; fi; }
as_user() { if [ "$(id -u)" = 0 ]; then run runuser -u "$user" -- "$@"; else run sudo -u "$user" -H "$@"; fi; }

if [ "$cmd" = status ]; then
  systemctl --no-pager list-units 'bp-ci-runner@*' 2>/dev/null || true
  systemctl --no-pager show bpci.slice -p CPUQuotaPerSecUSec -p MemoryHigh -p MemoryMax -p MemoryCurrent -p TasksCurrent 2>/dev/null || true
  [ ! -d "$root" ] || df -h "$root" | sed -n 2p
  exit 0
fi
if [ "$cmd" = uninstall ]; then
  for i in $(seq 1 "$count"); do
    root_run systemctl disable --now "bp-ci-runner@$i.service"
    [ -z "$token_file" ] || as_user sh -c "cd '$root/runner-$i' && ./config.sh remove --token \"\$(cat '$token_file')\""
  done
  root_run rm -f /etc/systemd/system/bp-ci-runner@.service /etc/systemd/system/bpci.slice
  root_run systemctl daemon-reload
  [ -z "$token_file" ] || run rm -f "$token_file"
  echo "setup-linux: removed the units; $root (the runners and the cache) is left for you to delete"
  exit 0
fi

# ---- every file that gets installed, written to the staging directory first (a dry run stops there, so they can be read and checked)
[ -n "$stage" ] || stage=$(mktemp -d "${TMPDIR:-/tmp}/bp-ci-stage.XXXXXX")
mkdir -p "$stage/hooks"
mem_max=$((mem_kb * mem_pct / 100)); mem_high=$((mem_max * 85 / 100))
jobs=$((ncpu * cpu_pct / 100 / count)); [ "$jobs" -ge 2 ] || jobs=2
cat > "$stage/bpci.slice" <<EOF
# Written by scripts/runners/setup-linux.sh: every CI runner of this machine runs in this slice, so together they never take more than this.
[Unit]
Description=Backplane CI runners (GitHub Actions), held below interactive work
[Slice]
CPUQuota=$((ncpu * cpu_pct))%
CPUWeight=50
MemoryHigh=${mem_high}K
MemoryMax=${mem_max}K
MemorySwapMax=0
IOWeight=50
TasksMax=16384
ManagedOOMMemoryPressure=kill
ManagedOOMMemoryPressureLimit=60%
EOF
cat > "$stage/bp-ci-runner@.service" <<EOF
# Written by scripts/runners/setup-linux.sh: one GitHub Actions runner ($root/runner-%i), role ci (docs/ci.md).
[Unit]
Description=Backplane CI runner %i
After=network-online.target
Wants=network-online.target
[Service]
User=$user
Group=$user
Slice=bpci.slice
WorkingDirectory=$root/runner-%i
# root's copy of the runner's .env (the guard and cleanup hooks, the cache paths) goes back at every start: a job cannot unhook the guard
ExecStartPre=+/usr/bin/install -o root -g root -m 0644 $root/hooks/env-%i $root/runner-%i/.env
ExecStart=$root/runner-%i/run.sh
Restart=always
RestartSec=10
KillMode=control-group
TimeoutStopSec=120
Nice=10
IOSchedulingClass=best-effort
IOSchedulingPriority=7
OOMScoreAdjust=500
# a job sees no home but its own, and can write only below $root
NoNewPrivileges=yes
ProtectHome=yes
ProtectSystem=strict
ReadWritePaths=$root
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictSUIDSGID=yes
LockPersonality=yes
RestrictRealtime=yes
CapabilityBoundingSet=
AmbientCapabilities=
UMask=0027
[Install]
WantedBy=multi-user.target
EOF
install -m 0755 "$here/../runner-guard.sh" "$stage/hooks/runner-guard.sh"
install -m 0755 "$here/job-completed.sh" "$stage/hooks/job-completed.sh"
echo ci > "$stage/hooks/runner-guard.roles"
for i in $(seq 1 "$count"); do
  cat > "$stage/hooks/env-$i" <<EOF
ACTIONS_RUNNER_HOOK_JOB_STARTED=$root/hooks/runner-guard.sh
ACTIONS_RUNNER_HOOK_JOB_COMPLETED=$root/hooks/job-completed.sh
BP_CI_CACHE=$root/cache
BP_CI_MIN_FREE_GB=50
HOME=$root/home/$i
CARGO_HOME=$root/cache/cargo
RUSTUP_HOME=$root/cache/rustup
CARGO_BUILD_JOBS=$jobs
SCCACHE_CACHE_SIZE=40G
PATH=$root/cache/cargo/bin:$root/tools/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
LANG=C.UTF-8
EOF
done
echo "setup-linux: $count runner(s) ${prefix}-ci-1..$count as $user in $root; bpci.slice: CPUQuota $((ncpu * cpu_pct))% of $ncpu cores, MemoryMax $((mem_max / 1048576)) GiB of $((mem_kb / 1048576)), cargo -j $jobs each"
echo "setup-linux: files staged in $stage"
if command -v systemd-analyze >/dev/null 2>&1; then
  # the units as systemd reads them, before anything is installed: a key or a value it does not know stops here. (That the account and the runner
  # are not there yet is expected in a dry run, so only what it says about the unit files' own lines counts.)
  v=$(mktemp -d "${TMPDIR:-/tmp}/bp-ci-verify.XXXXXX"); cp "$stage/bpci.slice" "$v/"; cp "$stage/bp-ci-runner@.service" "$v/bp-ci-runner@1.service"
  bad=$(SYSTEMD_UNIT_PATH="$v:" systemd-analyze verify "$v/bp-ci-runner@1.service" 2>&1 | grep -E "^$v/[^ ]+:[0-9]+: " || true); rm -rf "$v"
  [ -z "$bad" ] || { printf '%s\n' "$bad" >&2; die "systemd does not accept the staged units"; }
  echo "setup-linux: systemd accepts the staged units"
fi

# ---- the machine
[ "$apply" != 1 ] || cd /   # the account cannot read the directory this was started in
id "$user" >/dev/null 2>&1 || root_run useradd --system --home-dir "$root" --shell /usr/sbin/nologin "$user"
root_run install -d -o "$user" -g "$user" -m 0750 "$root" "$root/cache" "$root/cache/sccache" "$root/cache/target" "$root/cache/cargo" "$root/cache/rustup" "$root/home" "$root/tools" "$root/tools/bin"
root_run install -d -o root -g root -m 0755 "$root/hooks"
for f in runner-guard.sh job-completed.sh; do root_run install -o root -g root -m 0755 "$stage/hooks/$f" "$root/hooks/$f"; done
root_run install -o root -g root -m 0644 "$stage/hooks/runner-guard.roles" "$root/hooks/runner-guard.roles"
# shellcheck disable=SC2086  # a list of package names
root_run env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends $PACKAGES
# sccache and the runner, by pinned sha256; rustup with the stable toolchain (dtolnay/rust-toolchain then finds it)
# shellcheck disable=SC2016  # a script for sh -c: its $1..$3 are its own
fetch='set -eu; url=$1; sha=$2; out=$3; [ -f "$out" ] && echo "$sha  $out" | sha256sum -c --quiet - 2>/dev/null && exit 0; curl -sSfLo "$out" "$url"; echo "$sha  $out" | sha256sum -c --quiet -'
as_user sh -c "$fetch" fetch "https://github.com/mozilla/sccache/releases/download/v$SCCACHE_V/sccache-v$SCCACHE_V-x86_64-unknown-linux-musl.tar.gz" "$SCCACHE_SHA" "$root/tools/sccache.tgz"
as_user sh -c "tar -xzf '$root/tools/sccache.tgz' -C '$root/tools' && install -m 0755 '$root/tools/sccache-v$SCCACHE_V-x86_64-unknown-linux-musl/sccache' '$root/tools/bin/sccache'"
as_user sh -c "$fetch" fetch "https://github.com/actions/runner/releases/download/v$RUNNER_V/actions-runner-linux-x64-$RUNNER_V.tar.gz" "$RUNNER_SHA" "$root/tools/runner.tgz"
as_user env "RUSTUP_HOME=$root/cache/rustup" "CARGO_HOME=$root/cache/cargo" sh -c "[ -x '$root/cache/cargo/bin/rustup' ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable"
for i in $(seq 1 "$count"); do
  root_run install -d -o "$user" -g "$user" -m 0750 "$root/runner-$i" "$root/home/$i"
  as_user sh -c "[ -x '$root/runner-$i/run.sh' ] || tar -xzf '$root/tools/runner.tgz' -C '$root/runner-$i'"
  root_run install -o root -g root -m 0644 "$stage/hooks/env-$i" "$root/hooks/env-$i"
  if [ -n "$token_file" ]; then
    # the token goes from the file to config.sh inside one shell: it is in no log and on no command line of this script
    # a runner registered before is unregistered first (config.sh refuses to configure one twice), then registered again under the same name
    root_run sh -c "cd '$root/runner-$i' && t=\$(cat '$token_file') && { [ ! -f .runner ] || runuser -u $user -- ./config.sh remove --token \"\$t\" || true; } && exec runuser -u $user -- ./config.sh --unattended --url $REPO_URL --token \"\$t\" --name '${prefix}-ci-$i' --labels backplane --work _work --replace"
  fi
done
[ -z "$token_file" ] || run rm -f "$token_file"
root_run install -o root -g root -m 0644 "$stage/bpci.slice" /etc/systemd/system/bpci.slice
root_run install -o root -g root -m 0644 "$stage/bp-ci-runner@.service" /etc/systemd/system/bp-ci-runner@.service
root_run systemctl daemon-reload
for i in $(seq 1 "$count"); do
  if [ "$apply" = 1 ] && ! sudo test -f "$root/runner-$i/.runner"; then
    echo "setup-linux: runner $i is not registered (run again with --token-file): its unit is installed, not started"
  else
    root_run systemctl enable --now "bp-ci-runner@$i.service"
  fi
done
if [ "$apply" = 1 ]; then echo "setup-linux: done. scripts/runners/setup-linux.sh status; then: gh variable set CI_RUNNERS (docs/ci.md)"
else echo "setup-linux: dry run, nothing was changed. Run again with --apply."; fi
