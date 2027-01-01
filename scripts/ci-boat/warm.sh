#!/bin/bash
# Inside the CI container, for the base alone (scripts/ci-boat/base.sh warm): every Linux build ci.yml makes, made once from main at the path the runner
# checks out to, so a job's own build is what its change touches.
set -euo pipefail
set -a; . /opt/bp/hooks/env; set +a
C=$BP_CI_CACHE; W=/ci/runner/_work/Backplane/Backplane
mkdir -p "$HOME" "$CARGO_HOME" "$RUSTUP_HOME" "$GRADLE_USER_HOME" "$ANDROID_USER_HOME"
/opt/bp/entrypoint-ci.sh install
rustup update stable
command -v cargo-nextest >/dev/null || curl -LsSf https://get.nexte.st/latest/linux | tar -xzf - -C "$CARGO_HOME/bin"
command -v bun >/dev/null || true   # setup-bun keeps its own
rm -rf "$W"; mkdir -p "$(dirname "$W")"
git clone -q --depth 1 https://github.com/BackplaneWorks/Backplane "$W"; cd "$W"
export CARGO_INCREMENTAL=1 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_RETRY=10 CARGO_TERM_COLOR=never
for w in native/host native/gpui native/guard native/voice; do mkdir -p "$C/target/warm/$w"; ln -sfn "$C/target/warm/$w" "$w/target"; done
step() { local s=$SECONDS; echo "warm: $*"; "$@"; echo "warm: $((SECONDS - s))s: $*"; }
(cd native/host; step cargo nextest run --locked --workspace --no-run; step cargo build --locked --bin backplane-hub)
(cd native/gpui; step cargo nextest run --locked --no-run; step cargo build --locked --features cef)
(cd native/guard; step cargo test --locked --no-run)
(cd native/voice; step cargo test --all-targets --locked --no-run)
step bash scripts/ci-compile.sh host gpui guard bins
(cd mobile/android; step ./gradlew --no-daemon --build-cache --parallel testDebugUnitTest assembleDebug) || echo "warm: the Android build failed: its job builds from what is there" >&2
git rev-parse HEAD > "$C/warm-commit"
cd /; rm -rf "$W"
