#!/bin/bash
# A Linux CI runner container's start (scripts/ci-linux/Dockerfile.ci, up-ci.sh). /ci is the volume: the runner, its checkout and its caches. /opt/bp/hooks
# is the host's, read-only: the guard, its roles file, the cleanup hook and the runner's .env. .env is written again from there at every start, and is
# mounted read-only over the runner's own, so a job can neither change nor remove it. First start: /ci/.reg (a registration token, removed once used).
set -euo pipefail
R=/ci/runner; V=2.338.2; SHA=baebf204307bac6193480852732f0aba2ae97b6c5597c244f4d5558390147c40   # scripts/runners/setup-linux.sh pins the same
for f in runner-guard.sh job-started.sh job-completed.sh runner-guard.roles env; do
  [ -r "/opt/bp/hooks/$f" ] || { echo "no $f in /opt/bp/hooks: refusing to start" >&2; exit 1; }
  [ ! -w "/opt/bp/hooks/$f" ] || { echo "/opt/bp/hooks/$f is writable here: refusing to start" >&2; exit 1; }
done
[ "$(cat /opt/bp/hooks/runner-guard.roles)" = ci ] || { echo "this container takes the ci role alone" >&2; exit 1; }
set -a
# shellcheck disable=SC1091  # written by up-ci.sh
. /opt/bp/hooks/env
set +a
mkdir -p "$HOME" "$CARGO_HOME" "$RUSTUP_HOME" "$BP_CI_CACHE/sccache" "$BP_CI_CACHE/target" "$GRADLE_USER_HOME" "$ANDROID_USER_HOME"
if [ ! -x "$R/run.sh" ]; then
  cd "$R"; curl -sSfLo /tmp/r.tgz "https://github.com/actions/runner/releases/download/v$V/actions-runner-linux-x64-$V.tar.gz"
  echo "$SHA  /tmp/r.tgz" | sha256sum -c --quiet -; tar -xzf /tmp/r.tgz; rm /tmp/r.tgz
fi
( flock 9; [ -x "$CARGO_HOME/bin/rustup" ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable ) 9> "$BP_CI_CACHE/.rustup-lock"
[ "${1:-}" != install ] || exit 0   # scripts/ci-boat/warm.sh: the runner and Rust in place, nothing started
cd "$R"
# one job and no more (scripts/ci-boat/start.sh): a configuration GitHub made for this one runner, good for one job
if [ -f /ci/.jit ]; then j=$(cat /ci/.jit); rm -f /ci/.jit; unset RUNNER_NAME RUNNER_LABEL; exec ./run.sh --jitconfig "$j"; fi
if [ -f /ci/.reg ]; then
  t=$(cat /ci/.reg); rm -f /ci/.reg
  [ ! -f .runner ] || ./config.sh remove --token "$t" || true
  ./config.sh --unattended --url https://github.com/BackplaneWorks/Backplane --token "$t" --name "${RUNNER_NAME:?}" --labels "${RUNNER_LABEL:?}" --work _work --replace
fi
[ -f .runner ] || { echo "not registered: run up-ci.sh with a registration token on stdin" >&2; exit 1; }
unset RUNNER_NAME RUNNER_LABEL
exec ./run.sh
