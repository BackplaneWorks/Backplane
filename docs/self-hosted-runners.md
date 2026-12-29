# Self-Hosted Runner Readiness (Opt-In)

Backplane runs pre-merge gates locally (`scripts/land.sh`, `scripts/mac-build.sh`, `scripts/winbuild-kicad.sh`) and routes **release and nightly** builds (`release.yml`, `nightly.yml`) to opt-in self-hosted runners via repository variables.

> **Security invariant (public repository):** A fork's pull request never runs on a self-hosted runner, and release/nightly runners take no pull requests at all. Every runner installs `scripts/runner-guard.sh` (Linux/macOS) or `scripts/runner-guard.ps1` (Windows) as `ACTIONS_RUNNER_HOOK_JOB_STARTED`; without a `runner-guard.roles` file it refuses every job except `nightly.yml` and `release.yml` from `main`, `release/*` (manual dispatch), or `v*` tags. The CI fleet (`ci.yml`, role `ci`) and the TestFlight signing runner are separate runners with their own setup scripts: see [ci.md](ci.md). The invariants are enforced in CI by `test/ci/check_workflows_test.sh` and `test/runner-guard.sh`.

## Runner Routing Matrix

Set a variable only while its runner is online; unset it when the runner goes offline (otherwise GitHub queues the job for up to 24 hours instead of falling back to GitHub-hosted runners). See also [release-runners.md](release-runners.md).

| Target | Release Variable | Nightly Variable | Default (unset) | Example Self-Hosted Role Label |
| --- | --- | --- | --- | --- |
| `linux-x64` | `RELEASE_LINUX_RUNNER` / `RELEASE_LINUX_SMOKE_RUNNER` | `NIGHTLY_LINUX_RUNNER` | `ubuntu-22.04` | `bp-linux-release` |
| `darwin-arm64` | `RELEASE_MAC_RUNNER` / `RELEASE_MAC_SMOKE_RUNNER` | `NIGHTLY_MAC_RUNNER` | `macos-latest` | `bp-mac` / `bp-mac-smoke` |
| `windows-x64` | `RELEASE_WIN_RUNNER` / `RELEASE_WIN_SMOKE_RUNNER` | `NIGHTLY_WIN_RUNNER` | `windows-latest` | `bp-win-release` / `bp-win-smoke` (fallback `bp-winbuild-release` / `bp-win-nightly`) |
| `android` | `RELEASE_ANDROID_RUNNER` | `NIGHTLY_ANDROID_RUNNER` | `ubuntu-latest` | `bp-android-release` |
| `linux-arm64` | — | — | `ubuntu-22.04-arm` | GitHub-hosted |

## 1. Linux Release Runner

The Linux release runner executes inside an `ubuntu:22.04` container (preserving glibc 2.35 compatibility) with persistent `target/` and `sccache` caches and read-only `runner-guard.sh` mounted at `/opt/bp/runner-guard.sh`.

```sh
# 1. Register and start the containerized runner on your Linux build host
gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token \
  | ssh <linux-host> 'SCCACHE_CACHE_SIZE=40G bash ~/ci-linux/up.sh <runner-name>'

# 2. Enable routing during a release or nightly window
gh variable set RELEASE_LINUX_RUNNER -b bp-linux-release -R BackplaneWorks/Backplane

# 3. Disable routing once the release window ends (or when stopping the runner)
gh variable delete RELEASE_LINUX_RUNNER -R BackplaneWorks/Backplane
```

## 2. macOS Release & Smoke Runners

- Use a dedicated macOS host (or separate build and GUI smoke hosts) with isolated `HOME`, `CARGO_HOME`, `RUSTUP_HOME`, and `SCCACHE_DIR` in the runner `.env` and `ACTIONS_RUNNER_HOOK_JOB_STARTED` pointing to `runner-guard.sh`.
- Configure hostnames, runner directories, and lock names in your local out-of-repo `~/.config/bp-ci/runners.env` for `scripts/release-dispatch.sh`.

```sh
gh variable set RELEASE_MAC_RUNNER -b <mac-label> -R BackplaneWorks/Backplane
gh variable set RELEASE_MAC_SMOKE_RUNNER -b bp-mac-smoke -R BackplaneWorks/Backplane
# ... run release via scripts/release-dispatch.sh ...
gh variable delete RELEASE_MAC_RUNNER -R BackplaneWorks/Backplane
gh variable delete RELEASE_MAC_SMOKE_RUNNER -R BackplaneWorks/Backplane
```

## 3. Windows Release & Smoke Runners

- Configure a local Windows build/smoke runner service (`StartupType Manual`) with `runner-guard.ps1` and isolated `RUSTUP_HOME`/`CARGO_HOME`/`SCCACHE_DIR`, and map its SSH host and Windows service name in `~/.config/bp-ci/runners.env`.
- Optional cloud VM fallbacks (`bp-winbuild-release` with `runner-guard.release-only` for release builds; `bp-win-nightly` for nightlies/smoke) should stay deallocated when idle ([winbuild-vm.md](winbuild-vm.md)).

## Verification & Telemetry

```sh
# Verify guard rules, online runners, and check for dangling *_RUNNER variables
scripts/runner-check.sh

# Profile live GitHub Actions wall-clock timings (p50/p95 + slowest jobs)
scripts/ci-timings.py --limit 15
```
