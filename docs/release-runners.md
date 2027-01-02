# The release runners

Every release, nightly and dry run is built, signed, smoked and published on our own machines. GitHub starts the run and nothing more; no job falls back to
its machines. CI has runners of its own ([ci.md](ci.md)), and the two never share an account, a checkout or a cache.

## Which runner takes which job

Each label is one runner of the release tier. They are always on and come back with their machines, but for the Windows VM below. `release.yml` names them itself; a variable names
another of ours for a target, for as long as the usual one is off.

| job | label | another machine, by repo variable |
| --- | --- | --- |
| build linux-x64 | `bp-linux-release` | `RELEASE_LINUX_RUNNER` |
| build, smoke linux-arm64 | `bp-linux-arm64` | `RELEASE_LINUX_ARM_RUNNER` |
| build darwin-arm64 | `bp-mac` | `RELEASE_MAC_RUNNER` |
| build windows-x64 | `bp-win-release` | `RELEASE_WIN_RUNNER` |
| build android | `bp-android-release` | `RELEASE_ANDROID_RUNNER` |
| publish (signs `manifest.json`) | `bp-linux-ops` | none |
| drag installation darwin-arm64 (before publish: the disk image started, its window drawn) | `bp-mac-smoke` | `RELEASE_MAC_SMOKE_RUNNER` |
| smoke linux-x64, darwin-arm64 | `bp-linux-ops`, `bp-mac-smoke` | `RELEASE_LINUX_SMOKE_RUNNER`, `RELEASE_MAC_SMOKE_RUNNER` |
| smoke windows-x64 (waits for `windows-rc.yml`, below) | `bp-linux-release` | `RELEASE_LINUX_RUNNER` |
| `nightly.yml` plan and prune, `kicad-pins.yml`, `ci-watchdog.yml` | `bp-linux-ops` | none |
| `e2e-linux.yml` (by hand) | `bp-linux-ops`, `bp-linux-arm64` | none |
| `testflight.yml` | `backplane-signing` | `TESTFLIGHT_RUNNER` names it, and unset turns the workflow off |

The Windows smoke opens windows, and the Windows release runner is a service, which cannot. So the release run starts `windows-rc.yml` (`part: smoke`) from main on the
CI fleet, whose Windows runner sits in a signed-in session, and waits for its verdict (`scripts/release-windows-smoke.sh`). That runner downloads the run's
files with a read-only token and sends nothing back: no secret of the release reaches it, and no file from it goes into a release.

When a runner is off, GitHub keeps its job in the queue for 24 hours and says nothing. `scripts/release-dispatch.sh check` and `scripts/runner-check.sh` say it at
once. Bring the machine up, or set the variable and start the run again (GitHub reads the variables when a run is made). Delete the variable after.

`scripts/release-dispatch.sh dispatch [-f tag=v0.0.0-dryrun.N]` starts a dry run and sees it through; `watch RUN_ID` does the same for a tag's run or a nightly. Both say
first which runner is off, and both end with the workflow's own result, the [telemetry gate](release-playbook.md#telemetry-is-required-for-publication) included.

## The guard

A runner's job-started hook (`ACTIONS_RUNNER_HOOK_JOB_STARTED` in its `.env`) lives on the machine, outside the repository, where no workflow and no pull request can
change it. A non-zero exit fails the job before any of its steps. The repository is public and a fork's pull request runs its own copy of the workflows, so the
guard, not the workflow, is the wall. Its roles are the words in `runner-guard.roles` beside it (no file: `release nightly`):

| role | workflow and ref | event |
| --- | --- | --- |
| `nightly` | `nightly.yml` on main (it calls `release.yml`; the ref stays `nightly.yml`'s) | `schedule`, `workflow_dispatch` |
| `release` | `release.yml` on a `v*` tag | `push` |
| `release` | `release.yml` on main or `release/<name>` (a dry run; dispatching needs write access), `e2e-linux.yml` on main | `workflow_dispatch` |
| `ops` | `kicad-pins.yml` on main | `workflow_dispatch` |
| `ops` | `ci-watchdog.yml` on main | `schedule`, `workflow_dispatch` |
| `testflight` | `testflight.yml` on main, or on a `v*` tag's push | `push`, `workflow_dispatch` |

Everything else is refused: every pull request, whoever wrote it, every `ci.yml` job, other workflows, other branches, and a ref with any character outside
`[A-Za-z0-9._/@-]`. The rules are in `scripts/runner-guard.sh` and `scripts/runner-guard.ps1`: change both, run `test/runner-guard.sh`, and put the new copies on the machines.
`test/ci/check_workflows_test.sh` refuses a release workflow that names any other runner, GitHub's or a CI one, or that a stranger's event could start.

The repository's secrets (the release key, the Android keystore, the Apple and Azure identities, the telemetry key) reach a job from GitHub for the steps that name them.
A key that has to be a file is written to the job's temp directory, readable by the account alone, and removed when its step ends.

## The machines

- **Linux x64 and arm64** (`scripts/ci-linux/up.sh NAME`): ubuntu 22.04 containers, so the archives keep glibc 2.35. The runner's home is a volume (sccache and the toolchain stay, the checkout goes after every job), the hooks
  are mounted read-only, and `--restart unless-stopped` brings them back. `bp-linux-ops` is the small one, with the `ops` role and a checkout of its own. The arm64 one is the same container in
  a Linux VM on an Apple silicon Mac (Lima, `--mount-none`: it sees nothing of the Mac). Where a CI runner is on the same machine, `BP_CI_HEAVY_LOCK` names the file both
  lock, and one heavy job runs at a time.

  ```sh
  gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token | ssh HOST 'bash bp-rel-setup/scripts/ci-linux/up.sh bp-linux-ops'
  ```

- **macOS**: `bp-mac` builds, as a launchd daemon that runs as its account (nobody has to sign in); `bp-mac-smoke` draws, so it is a launchd agent of an account that is signed in. Both with a `HOME`, `CARGO_HOME`, `RUSTUP_HOME`, `SCCACHE_DIR` and KiCad folders of the runner's own
  in its `.env`, and `HOMEBREW_NO_*`. Where a CI runner shares the Mac, the hook is `scripts/ci-linux/job-started.sh` and holds the Mac's build lock for the whole job. The lock's holder watches the job's `Runner.Worker` and ends with it: the runner cannot end it, macOS hides the environment of the system's own programs from it. The build holds every Mach-O to the macOS 13.0 floor. Keep 20 GB free. TestFlight's is `scripts/runners/setup-macos.sh --role signing`.
- **Android** (`bp-android-release`): a Linux host with the Android SDK, a systemd user unit with lingering on.
- **Windows** (`bp-win-release`): an automatic service with Visual Studio Build Tools, the Windows SDK (`fxc.exe`), Python 3, and Rust and sccache directories of its own
  (`scripts/winvm/release-runner-setup.ps1`, which also closes the folder to every other account of the machine: a CI runner may live there too). The cloud VM `bp-winbuild-release` ([winbuild-vm.md](winbuild-vm.md)) can build a tag's or a dry run's package
  instead, on more cores, when `RELEASE_WIN_RUNNER` names it: the whole job takes about 13 minutes when only our own programs changed and 18 from nothing (January 2027), some 47
  on `bp-win-release` before. Nothing else may build there meanwhile: one hub build beside it made that 13 into 16.5. It costs money while it runs, so it is off between releases: `scripts/release-dispatch.sh` (dispatch, watch) starts it,
  `scripts/winvm/winvm-watch.sh` on the workstation does so within 10 minutes for a tag nobody watches, and it stops by itself once free. Without either, delete the
  variable: the job then takes `bp-win-release`. It has no `nightly` role, and a nightly's Windows job always takes `bp-win-release`.
  `gh workflow run release.yml -f platforms=windows-x64` is a dry run of this package alone.
