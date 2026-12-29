# Self-Hosted Runner Readiness (Opt-In)

Backplane runs pre-merge gates locally (`scripts/land.sh`, `scripts/mac-build.sh`, `scripts/winbuild-kicad.sh`) and routes **release and nightly** builds (`release.yml`, `nightly.yml`) to opt-in self-hosted runners via repository variables.

> **Security invariant (public repository):** A fork's pull request never runs on a self-hosted runner, and the runners on this page (release and nightly) take no pull request at all. Every runner installs `scripts/runner-guard.sh` (Linux/macOS) or `scripts/runner-guard.ps1` (Windows) as `ACTIONS_RUNNER_HOOK_JOB_STARTED`; without a `runner-guard.roles` file it refuses every job except `nightly.yml` and `release.yml` from `main`, `release/*` (manual dispatch), or `v*` tags. The CI fleet (`ci.yml` on our Linux, macOS and Windows machines, role `ci`) and the TestFlight signing runner are separate runners with their own setup scripts: see [ci.md](ci.md). The invariants are enforced in CI by `test/ci/check_workflows_test.sh` and `test/runner-guard.sh`.

## Runner Routing Matrix

Set a variable only while its runner is online; unset it when the machine goes offline (otherwise GitHub queues the job for up to 24 hours instead of falling back to GitHub-hosted runners). See also `docs/release-runners.md`.

| Target | Release Variable | Nightly Variable | Default (unset) | Recommended Self-Hosted Label |
| --- | --- | --- | --- | --- |
| `linux-x64` | `RELEASE_LINUX_RUNNER` | `NIGHTLY_LINUX_RUNNER` | `ubuntu-22.04` | `bp-linux-release` (`h@backplane`) |
| `darwin-arm64` | `RELEASE_MAC_RUNNER` / `RELEASE_MAC_SMOKE_RUNNER` | `NIGHTLY_MAC_RUNNER` | `macos-latest` | `bp-mac01` (`backplane-mac01`) / `bp-mac-smoke` (`hs-mac-mini`) |
| `windows-x64` | `RELEASE_WIN_RUNNER` / `RELEASE_WIN_SMOKE_RUNNER` | `NIGHTLY_WIN_RUNNER` | `windows-latest` | `bp-win01` (`backplane-win01`; Azure fallback `bp-winbuild-release` / `bp-win-nightly`) |
| `android` | `RELEASE_ANDROID_RUNNER` | `NIGHTLY_ANDROID_RUNNER` | `ubuntu-latest` | `bp-android-release` (`h@backplane`) |
| `linux-arm64` | — | — | `ubuntu-22.04-arm` | GitHub-hosted |

## 1. Linux Runner (`h@backplane` or Boat box)

The Linux release runner executes inside an `ubuntu:22.04` container (preserving glibc 2.35 compatibility) with persistent `target/` and `sccache` caches and read-only `runner-guard.sh` mounted at `/opt/bp/runner-guard.sh`.

```sh
# 1. Register and start the containerized runner on the Linux host (e.g. h@backplane)
gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token \
  | ssh h@backplane 'SCCACHE_CACHE_SIZE=40G bash ~/ci-linux/up.sh bp-linux-upstairs'

# 2. Enable routing during a release or nightly window
gh variable set RELEASE_LINUX_RUNNER -b bp-linux-release -R BackplaneWorks/Backplane

# 3. Disable routing once the release window ends (or when stopping the runner)
gh variable delete RELEASE_LINUX_RUNNER -R BackplaneWorks/Backplane
```

## 2. macOS Runners (`backplane-mac01` + `hs-mac-mini`)

- `backplane-mac01` (`bp-mac01`, `bp-mac`): primary M4 Pro release builder (`~/bp-runner`, lock `mac01-release`).
- `hs-mac-mini` (`bp-mac`, `bp-mac-smoke`, `hs-mac-mini`): secondary Mac release/smoke runner (`~/bp-runner`, lock `mac-heavy`).
- Both keep isolated `HOME`, `CARGO_HOME`, `RUSTUP_HOME`, and `SCCACHE_DIR` in `~/bp-runner/.env` with `ACTIONS_RUNNER_HOOK_JOB_STARTED=~/bp-runner/runner-guard.sh`.

```sh
gh variable set RELEASE_MAC_RUNNER -b bp-mac01 -R BackplaneWorks/Backplane
gh variable set RELEASE_MAC_SMOKE_RUNNER -b bp-mac-smoke -R BackplaneWorks/Backplane
# ... run release via scripts/release-dispatch.sh ...
gh variable delete RELEASE_MAC_RUNNER -R BackplaneWorks/Backplane
gh variable delete RELEASE_MAC_SMOKE_RUNNER -R BackplaneWorks/Backplane
```

## 3. Windows Runners (`backplane-win01`, Azure fallbacks `bp-winbuild` / `bp-win`)

- `backplane-win01` (`bp-win01`, `bp-win-release`, `bp-win-smoke`): local 16t Windows box (`C:\bp-rel\runner`, Manual service started/stopped on demand by `scripts/release-dispatch.sh` under `win01-release`).
- `bp-winbuild` (`bp-winbuild-release`, 32 vCPU Azure fallback): release builds only (`runner-guard.release-only` beside `runner-guard.ps1`).
- `bp-win` (`bp-win-nightly`, 4 vCPU Azure fallback): nightly builds and smoke checks.
- Keep both Azure VMs deallocated (`az vm deallocate -g BP-WIN-RG -n <vm>`) when idle.

## Verification & Telemetry

```sh
# Verify guard rules, online runners, and check for dangling *_RUNNER variables
scripts/runner-check.sh

# Profile live GitHub Actions wall-clock timings (p50/p95 + slowest jobs)
scripts/ci-timings.py --limit 15
```
