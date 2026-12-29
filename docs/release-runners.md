# Release builds on our machines

0.16.0 on: release.yml's desktop and Android jobs build on our own local machines first, through self-hosted runners that GitHub dispatches. GitHub's
machines only build `linux-arm64` (`ubuntu-22.04-arm`; we have no Linux ARM machine) and run `publish` (`ubuntu-latest`), which signs `manifest.json`. The
release key (`BACKPLANE_RELEASE_KEY`, `BACKPLANE_RELEASE_KEY_ID`), the Android keystore and the telemetry key (`BACKPLANE_TELEMETRY_KID`/`KEY`, baked into the
hub on every tag push and nightly build) are repo secrets only. A self-hosted job gets them from GitHub just as a hosted one does, so a hub built on our
machines is the same hub that GitHub would build.

## Routing (repo variables)

| variable | jobs | value | unset |
| --- | --- | --- | --- |
| `RELEASE_MAC_RUNNER` | build darwin-arm64 | `bp-mac01` (`backplane-mac01`, primary M4 Pro, `~/bp-runner`) or `bp-mac` / `hs-mac-mini` | macos-latest |
| `RELEASE_MAC_SMOKE_RUNNER` | smoke darwin-arm64 | `bp-mac-smoke` (`hs-mac-mini`, second Mac, `~/bp-runner`) | macos-latest |
| `RELEASE_LINUX_RUNNER` | build linux-x64 | `bp-linux-release` (an `ubuntu:22.04` container on `h@backplane`, `scripts/ci-linux/up.sh`) | ubuntu-22.04 |
| `RELEASE_LINUX_SMOKE_RUNNER` | smoke linux-x64 | `bp-linux-release` (same `ubuntu:22.04` container on `h@backplane`) | ubuntu-22.04 |
| `RELEASE_ANDROID_RUNNER` | build android | `bp-android-release` (`h@backplane`, `~/bp-android-runner`) | ubuntu-latest |
| `RELEASE_WIN_RUNNER` | build windows-x64 | `bp-win01` or `bp-win-release` (`backplane-win01`, local 16t Windows box, `C:\bp-rel\runner`) | windows-latest |
| | build windows-x64 (Azure fallback, no nightlies) | `bp-winbuild-release` (`bp-winbuild`, 32 cores; `release-dispatch.sh` starts it under `winbuild-vm`) | windows-latest |
| `RELEASE_WIN_SMOKE_RUNNER` | smoke windows-x64 | `bp-win-smoke` (`backplane-win01`) or `bp-win-nightly` (Azure `bp-win`, `C:\actions-runner`) | windows-latest |

A `RELEASE_*` variable applies to every run while it is set: tags, dry runs and nightlies (except `RELEASE_WIN_RUNNER=bp-winbuild-release`, which
nightlies skip because Azure `bp-winbuild` is release-only). They come ahead of the `NIGHTLY_*` ones (`docs/nightly.md`), which apply only to nightlies.
`linux-arm64` (`ubuntu-22.04-arm`) always runs on GitHub's image. **The variables are set only while a release uses them.** Set them right before a dry run
or a tag push, and delete them once its jobs are done:

    gh variable set RELEASE_MAC_RUNNER -b bp-mac01 -R BackplaneWorks/Backplane
    gh variable set RELEASE_MAC_SMOKE_RUNNER -b bp-mac-smoke -R BackplaneWorks/Backplane
    gh variable set RELEASE_LINUX_RUNNER -b bp-linux-release -R BackplaneWorks/Backplane
    gh variable set RELEASE_ANDROID_RUNNER -b bp-android-release -R BackplaneWorks/Backplane
    gh variable set RELEASE_WIN_RUNNER -b bp-win01 -R BackplaneWorks/Backplane
    # after the run completes:
    for v in RELEASE_MAC_RUNNER RELEASE_MAC_SMOKE_RUNNER RELEASE_LINUX_RUNNER RELEASE_LINUX_SMOKE_RUNNER RELEASE_ANDROID_RUNNER RELEASE_WIN_RUNNER RELEASE_WIN_SMOKE_RUNNER; do
      gh variable delete "$v" -R BackplaneWorks/Backplane 2>/dev/null || true
    done

If a variable is set and its runner is offline, the job waits in the queue (up to 24 hours) and never falls back to GitHub. Start the machine and its runner first.

Run a release through `scripts/release-dispatch.sh dispatch` (a dry run) or `watch RUN_ID` (a tag push or nightly): GitHub cannot start our on-demand
local runners or a deallocated VM, and the script brings each named machine up under its lock and stops it after. The script waits for the workflow result
and exits nonzero on failure, including a failed [telemetry gate](release-playbook.md#telemetry-is-required-for-publication). Check registered runners first
with `gh api repos/BackplaneWorks/Backplane/actions/runners`; all runners stay offline between releases.

Pre-merge gates never run on these runners (the guards below refuse pull requests, and `ci.yml` from main too: a runner that builds what ships
shares nothing with CI, [ci.md](ci.md)). The merge gate stays a script on our machines: `scripts/land.sh` on the
desktop, `scripts/mac-build.sh` on the mini, `scripts/winbuild-kicad.sh` on bp-winbuild (AGENTS.md, "Builds and gates").

## Every release runner refuses all but the release and the nightly

A runner has roles (`runner-guard.roles` beside its guard). The runners on this page have `release` and `nightly`, which is also what a runner
without a roles file has; the CI fleet (`ci`) and the Mac's signing runner (`release nightly testflight`) are in [ci.md](ci.md). The rules below
are those two roles'.

This repo is public. A fork's pull request runs its own copy of the workflows, so it can name any runner's label. The org is on GitHub Free, so runner
groups can't be limited to workflows. Each runner therefore has a job-started hook (`ACTIONS_RUNNER_HOOK_JOB_STARTED` in its `.env`). The hook lives on the
machine, so no workflow or pull request can change it. A non-zero exit fails the job before any of its steps runs. It allows only these jobs from
`BackplaneWorks/Backplane`, judged by `GITHUB_WORKFLOW_REF` and `GITHUB_EVENT_NAME`:

| workflow ref | event |
| --- | --- |
| `.github/workflows/nightly.yml@refs/heads/main` | schedule, workflow_dispatch (it calls release.yml; the ref stays nightly.yml's) |
| `.github/workflows/release.yml@refs/tags/v…` | push (a tag release) |
| `.github/workflows/release.yml@refs/heads/main` | workflow_dispatch (a dry run) |
| `.github/workflows/release.yml@refs/heads/release/<name>` | workflow_dispatch (a release-branch dry run; dispatch needs write access, the same trust as main) |

It refuses everything else: pull_request and pull_request_target (whatever their branch), other workflows, other branches, a ref with anything but
`[A-Za-z0-9._/@-]` in it. The rules live in `scripts/runner-guard.sh` (macOS and Linux) and in `scripts/runner-guard.ps1` (Windows). Change both together
and copy them back to the machines. Check one by hand with
`env -i GITHUB_REPOSITORY=BackplaneWorks/Backplane GITHUB_EVENT_NAME=pull_request GITHUB_WORKFLOW_REF=BackplaneWorks/Backplane/.github/workflows/release.yml@refs/pull/1/merge sh scripts/runner-guard.sh`
(this must exit 1).

## The machines

**backplane-mac01** (Apple M4 Pro, 12 cores, 24 GB RAM, macOS 26, ~177 GiB free). Primary macOS release runner `bp-mac01` (labels `bp-mac`, `bp-mac01`) in
`~/bp-runner`. Started on demand by `scripts/release-dispatch.sh` under `mac01-release` and stopped after the darwin build. Its `.env` isolates `HOME`,
`RUSTUP_HOME`, `CARGO_HOME`, `SCCACHE_DIR` (20G), `BACKPLANE_KICAD_NO_SYSTEM=1`, `KICAD_CONFIG_HOME`, `KICAD_DOCUMENTS_HOME`, and `HOMEBREW_NO_*`.

**hs-mac-mini** (Apple M4, 10 cores, 16 GB RAM, macOS 26). Secondary macOS release and smoke runner `bp-mac-mini` (labels `bp-mac`, `bp-mac-smoke`,
`hs-mac-mini`) in `~/bp-runner`. It is **not** a service: started on demand by `scripts/release-dispatch.sh` under `mac-heavy` and stopped once the darwin
jobs finish. Its `.env` gives it the same isolated home/caches as `backplane-mac01`. A build needs 15 to 20 GB free; check `df -h ~` first. The macOS floor
check in the build (every Mach-O at macOS 13.0 or lower) keeps builds on macOS 26 installable on older Macs.

**h@backplane** (`ssh backplane`, AMD Ryzen 7 5800X, 16 threads, 30 GB RAM). Hosts:
- `bp-linux-release` (label `bp-linux-release`): `ubuntu:22.04` Docker container `bp-linux-release-runner` (`scripts/ci-linux/up.sh`, persistent volume
  `~/bp-ci/runner-home`, read-only guard `/opt/bp/runner-guard.sh`) so Linux archives keep glibc 2.35 parity. Configured via `~/.config/bp-ci/linux-host`
  (`backplane`, or auto-detected when `~/.config/bp-ci/linux-box` is unset). Started and stopped by `scripts/release-dispatch.sh` under `linux-release`.
- `bp-android-release` (label `bp-android-release`): native runner in `~/bp-android-runner` with Android SDK 36 (`~/bp-gpui-android/sdk`) and
  `runner-guard.sh`. Started and stopped by `scripts/release-dispatch.sh` under `android-release`.

**backplane-win01** (`ssh backplane-win01`, AMD Ryzen 7 8745HS, 16 threads, 28 GB RAM, ~618 GiB free). Local Windows release and smoke runner `bp-win01`
(labels `bp-win01`, `bp-win-release`, `bp-win-smoke`) in `C:\bp-rel\runner` (service `actions.runner.BackplaneWorks-Backplane.bp-win01`, `StartupType Manual`),
using Visual Studio 2022 Build Tools, Windows SDK `fxc.exe`, Python 3.12, and isolated `RUSTUP_HOME`/`CARGO_HOME`/`SCCACHE_DIR`. Started and stopped on
demand by `scripts/release-dispatch.sh` under `win01-release` with zero Azure spend.

**bp-winbuild / bp-win** (Azure VMs, deallocated fallbacks). `bp-winbuild` (32 cores, label `bp-winbuild-release`, `runner-guard.release-only`) and
`bp-win` (4 vCPU, label `bp-win-nightly`, `C:\actions-runner`, scheduled task `GitHubActionsRunner`) stay registered as fallbacks only; keep them
deallocated unless explicitly needed ([winbuild-vm.md](winbuild-vm.md)).
