#!/bin/bash
# A Linux release-tier runner container's start (scripts/ci-linux/Dockerfile, up.sh), x64 and arm64. /home/runner is the persistent volume: the runner,
# its _work (empty between jobs: a release build left 11 GB in it), ~/.rustup, ~/.cargo, ~/.cache (sccache, OpenCascade). /opt/bp/hooks is the host's, read-only: the guard
# (scripts/runner-guard.sh), its roles file, job-completed.sh and, where a CI runner shares the machine, the wait for it (job-started.sh). First start:
# /home/runner/.reg-token (a registration token, removed once used) registers the runner.
set -euo pipefail
R=$HOME/actions-runner; V=2.338.2
case "$(uname -m)" in
  x86_64) A=x64; SHA=baebf204307bac6193480852732f0aba2ae97b6c5597c244f4d5558390147c40;;
  aarch64) A=arm64; SHA=670adb2f268fe21dcbb58b3db0e0aa9d5b3bddfe2c651481336e561ff86de945;;
  *) echo "no runner for $(uname -m)" >&2; exit 1;;
esac
LABEL=${RUNNER_LABEL:?}; NAME=${RUNNER_NAME:?}; H=/opt/bp/hooks
for f in job-started.sh job-completed.sh runner-guard.sh runner-guard.roles; do [ -r "$H/$f" ] || { echo "no $f in $H: refusing to start" >&2; exit 1; }; done
case " $(tr '\n' ' ' < "$H/runner-guard.roles")" in *" ci "*) echo "the ci role never runs in the release tier" >&2; exit 1;; esac
if [ ! -x "$R/run.sh" ]; then
  mkdir -p "$R"; cd "$R"
  curl -sSfLo r.tgz "https://github.com/actions/runner/releases/download/v$V/actions-runner-linux-$A-$V.tar.gz"
  echo "$SHA  r.tgz" | sha256sum -c -; tar -xzf r.tgz; rm r.tgz
fi
[ -x "$HOME/.cargo/bin/rustup" ] || { curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable; }
mkdir -p "$HOME/.cache/sccache" "$HOME/_work"
cat > "$R/.env" <<ENV
PATH=$HOME/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
SCCACHE_DIR=$HOME/.cache/sccache
SCCACHE_CACHE_SIZE=${SCCACHE_CACHE_SIZE:-20G}
ACTIONS_RUNNER_HOOK_JOB_STARTED=$H/job-started.sh
ACTIONS_RUNNER_HOOK_JOB_COMPLETED=$H/job-completed.sh
LANG=C.UTF-8
ENV
cd "$R"
if [ -f "$HOME/.reg-token" ]; then
  t=$(cat "$HOME/.reg-token"); rm -f "$HOME/.reg-token"
  [ ! -f .runner ] || ./config.sh remove --token "$t" || true
  ./config.sh --unattended --url https://github.com/BackplaneWorks/Backplane --token "$t" --name "$NAME" --labels "$LABEL" --no-default-labels \
    --work "$HOME/_work" --replace
fi
[ -f .runner ] || { echo "runner not registered: put a registration token in /home/runner/.reg-token and restart" >&2; exit 1; }
exec ./run.sh
