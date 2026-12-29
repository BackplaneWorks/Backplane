# Self-hosted release runners

`release.yml` can build desktop and Android artifacts on opt-in self-hosted runners configured via repository variables. GitHub-hosted runners always handle `linux-arm64` (`ubuntu-22.04-arm`) and `publish` (`ubuntu-latest`), which signs `manifest.json`. Repository secrets (the release signing key, Android keystore, and telemetry credentials) are injected by GitHub into self-hosted jobs the same way as GitHub-hosted jobs, so release artifacts built on self-hosted runners match GitHub-hosted ones.

## Routing (repository variables)

| variable | jobs | self-hosted role | unset (default) |
| --- | --- | --- | --- |
| `RELEASE_MAC_RUNNER` | build darwin-arm64 | macOS release runner label (e.g. `bp-mac`) | `macos-latest` |
| `RELEASE_MAC_SMOKE_RUNNER` | smoke darwin-arm64 | macOS GUI smoke runner label (e.g. `bp-mac-smoke`) | `macos-latest` |
| `RELEASE_LINUX_RUNNER` | build linux-x64 | Linux release runner label (e.g. `bp-linux-release`, `ubuntu:22.04` container for glibc 2.35 parity) | `ubuntu-22.04` |
| `RELEASE_LINUX_SMOKE_RUNNER` | smoke linux-x64 | Linux smoke runner label (e.g. `bp-linux-release`) | `ubuntu-22.04` |
| `RELEASE_ANDROID_RUNNER` | build android | Android release runner label (e.g. `bp-android-release`) | `ubuntu-latest` |
| `RELEASE_WIN_RUNNER` | build windows-x64 | Windows release runner label (e.g. `bp-win-release`, or release-only fallback `bp-winbuild-release`) | `windows-latest` |
| `RELEASE_WIN_SMOKE_RUNNER` | smoke windows-x64 | Windows GUI smoke runner label (e.g. `bp-win-smoke` or `bp-win-nightly`) | `windows-latest` |

A `RELEASE_*` variable applies to every `release.yml` run while set: tags, dry runs, and nightlies (except `RELEASE_WIN_RUNNER=bp-winbuild-release`, which nightlies skip because that fallback role is release-only). `RELEASE_*` variables take precedence over `NIGHTLY_*` variables ([nightly.md](nightly.md)), which apply only to nightlies. `linux-arm64` (`ubuntu-22.04-arm`) always runs on GitHub-hosted infrastructure.

**Set variables only while a release window is active.** If a variable is set while its runner is offline, GitHub queues the job for up to 24 hours instead of falling back to GitHub-hosted runners. Delete the variables once the run completes:

```sh
gh variable set RELEASE_MAC_RUNNER -b <mac-label> -R BackplaneWorks/Backplane
gh variable set RELEASE_LINUX_RUNNER -b bp-linux-release -R BackplaneWorks/Backplane
gh variable set RELEASE_ANDROID_RUNNER -b bp-android-release -R BackplaneWorks/Backplane
gh variable set RELEASE_WIN_RUNNER -b <win-label> -R BackplaneWorks/Backplane

# After the run completes:
for v in RELEASE_MAC_RUNNER RELEASE_MAC_SMOKE_RUNNER RELEASE_LINUX_RUNNER RELEASE_LINUX_SMOKE_RUNNER RELEASE_ANDROID_RUNNER RELEASE_WIN_RUNNER RELEASE_WIN_SMOKE_RUNNER; do
  gh variable delete "$v" -R BackplaneWorks/Backplane 2>/dev/null || true
done
```

## Dispatching runs (`scripts/release-dispatch.sh`)

GitHub Actions cannot wake on-demand local runners or deallocated cloud VMs. Run a release through `scripts/release-dispatch.sh dispatch` (manual dry run) or `scripts/release-dispatch.sh watch RUN_ID` (tag push or nightly). The script reads the active `RELEASE_*_RUNNER` repository variables, loads private host/service/directory mappings from the local out-of-repo file `~/.config/bp-ci/runners.env` (override with `BP_CI_RUNNERS_CONF`), brings each required runner up under its local lock, waits for the workflow to finish, stops the runners, and exits non-zero if the workflow or [telemetry gate](release-playbook.md#telemetry-is-required-for-publication) fails.

Check registered runners with `gh api repos/BackplaneWorks/Backplane/actions/runners`; on-demand release runners stay offline between runs.

Pre-merge gates never run on release runners (the runner guards refuse pull requests and `ci.yml` runs: release runners share no accounts, checkouts, or caches with CI; see [ci.md](ci.md)).

## Runner guard security model

Every self-hosted runner installs a job-started hook (`ACTIONS_RUNNER_HOOK_JOB_STARTED` in its `.env`) that lives on the runner host outside the repository, where no workflow or pull request can modify it. A non-zero exit fails the job before any step runs.

A runner's allowed roles live in `runner-guard.roles` beside the hook script (when absent, the default is `release nightly`; CI and signing runners are documented in [ci.md](ci.md)). Because this repository is public and a fork's pull request runs its own copy of workflows, the guard enforces `GITHUB_REPOSITORY`, `GITHUB_WORKFLOW_REF`, and `GITHUB_EVENT_NAME` directly:

| workflow ref | event |
| --- | --- |
| `.github/workflows/nightly.yml@refs/heads/main` | `schedule`, `workflow_dispatch` (calls `release.yml`; ref remains `nightly.yml`) |
| `.github/workflows/release.yml@refs/tags/v…` | `push` (tag release) |
| `.github/workflows/release.yml@refs/heads/main` | `workflow_dispatch` (dry run) |
| `.github/workflows/release.yml@refs/heads/release/<name>` | `workflow_dispatch` (release-branch dry run; dispatch requires write access) |

Everything else is refused: `pull_request`, `pull_request_target`, other workflows, other branches, or any ref containing characters outside `[A-Za-z0-9._/@-]`. The rules live in `scripts/runner-guard.sh` (Linux/macOS) and `scripts/runner-guard.ps1` (Windows). Update both together and re-deploy them to runner hosts. Verify locally:

```sh
env -i GITHUB_REPOSITORY=BackplaneWorks/Backplane GITHUB_EVENT_NAME=pull_request \
  GITHUB_WORKFLOW_REF=BackplaneWorks/Backplane/.github/workflows/release.yml@refs/pull/1/merge \
  sh scripts/runner-guard.sh   # must exit 1
```

## Platform runner notes

- **Linux x64 (`bp-linux-release`)**: runs inside an `ubuntu:22.04` Docker container (`scripts/ci-linux/up.sh`) with a persistent runner-home volume and read-only guard mount (`/opt/bp/runner-guard.sh`) so Linux release archives preserve glibc 2.35 compatibility.
- **macOS arm64 (`bp-mac` / `bp-mac-smoke`)**: runs on a macOS host with isolated `HOME`, `RUSTUP_HOME`, `CARGO_HOME`, `SCCACHE_DIR`, `BACKPLANE_KICAD_NO_SYSTEM=1`, `KICAD_CONFIG_HOME`, `KICAD_DOCUMENTS_HOME`, and `HOMEBREW_NO_*` in the runner `.env`. The build enforces the macOS 13.0 deployment floor on every Mach-O binary. Ensure at least 15–20 GB free disk space before a build.
- **Android (`bp-android-release`)**: runs on a Linux host with the Android SDK and `runner-guard.sh` configured in its runner `.env`.
- **Windows x64 (`bp-win-release` / `bp-win-smoke`, optional cloud VM fallback `bp-winbuild-release` / `bp-win-nightly`)**: runs on a Windows host with Visual Studio Build Tools, Windows SDK (`fxc.exe`), Python 3, isolated Rust/sccache directories, and `runner-guard.ps1` (plus `runner-guard.release-only` on release-only fallback VMs). Keep cloud fallback VMs deallocated when idle ([winbuild-vm.md](winbuild-vm.md)).
