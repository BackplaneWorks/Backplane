# CI on our own machines

`ci.yml` runs for every pull request and every push to main. Its heavy jobs run on our machines when they are up and the run is trusted, and on
GitHub's otherwise. TestFlight uploads run on the Mac by themselves. This page is how that is built, why it is safe on a public repository, and how
to bring a machine online. Release and nightly runners are in [release-runners.md](release-runners.md).

## Where a job runs

| system | host role | labels (`runs-on`) | set up by | role |
| --- | --- | --- | --- | --- |
| Linux | Linux CI host | `self-hosted, linux, x64, backplane` | `scripts/runners/setup-linux.sh` | `ci` |
| macOS | macOS host, dedicated CI account | `self-hosted, macos, arm64, backplane` | `scripts/runners/setup-macos.sh --role ci` | `ci` |
| Windows | Windows CI host | `self-hosted, windows, x64, backplane` | `scripts/runners/setup-windows.ps1` | `ci` |
| macOS, signing | macOS host, signing account | `self-hosted, macos, arm64, backplane-signing` | `scripts/runners/setup-macos.sh --role signing` | `release nightly testflight` |

`backplane` is the CI fleet's label and nothing else has it: the release runners register without the default labels (`bp-mac`,
`bp-linux-release`, `bp-winbuild-release`), and the signing runner has `backplane-signing`. So a CI job can never land on a machine that signs.

`ci.yml`'s first job, `plan` (always on GitHub's `ubuntu-latest`), runs `scripts/ci-plan.py` and every other job reads its outputs. A system's jobs
go to our machine only when all of these hold; otherwise they go to GitHub's image, exactly as before:

1. **The run is trusted**: a push to main, a run by hand from main, or a pull request whose head branch is in `BackplaneWorks/Backplane` itself and
   whose author is a person. A fork's pull request, a bot's (Dependabot brings third-party code) and a run from another branch are never
   trusted. This is exactly what the guard's `ci` role takes, so a job is never sent to a runner that would refuse it.
2. **The repo variable `CI_RUNNERS` names the system** (`linux macos windows`, any subset). Unset, which is how the repository starts: everything on
   GitHub's. This is the on/off switch: `gh variable set CI_RUNNERS -b "linux macos" -R BackplaneWorks/Backplane`.
3. For a pull request, `CI_PR_RUNNERS` is not `off` (set it to keep our machines for main only).
4. A run by hand did not ask for `hosted` (the `runners` input: `auto`, `hosted`, or `self-hosted`, which fails instead of falling back).
5. With the optional secret `CI_RUNNER_STATUS_TOKEN` (a fine-grained token, Administration: read): GitHub lists a runner with those labels as
   online. This is the fall back: a machine that is off sends its system's jobs to GitHub's instead of leaving them in the queue for 24 hours.
   Without the secret the variable is taken at its word, so unset it when a machine goes down for long.

What stays on GitHub's machines, and why: `plan`, `author` and `check` (seconds, and they must run for forks); `guard` (a small crate, three systems at
once); `windows smoke` (it needs a desktop session, and our Windows runner is a service without one); `android` (Gradle's own cache, and our Linux
runner carries no Android SDK).

## A fork's pull request never runs on our machines

The repository is public, and a fork's pull request runs the fork's copy of the workflows: it can delete every `if:` and write any label into
`runs-on`. So nothing in a workflow file is the wall. There are four layers, and only the first has to hold:

1. **The guard on each runner** (`scripts/runner-guard.sh`, `scripts/runner-guard.ps1`). It is the runner's job-started hook, it lives on the machine
   (owned by root or closed to the job's account), and a non-zero exit fails the job before any of its steps runs. It allows a short list of
   (workflow, ref, event) per role, read from `runner-guard.roles` beside it. For role `ci` a `pull_request` job runs only when the event payload
   that GitHub itself wrote (`GITHUB_EVENT_PATH`) says the head repository is `BackplaneWorks/Backplane`, is not a fork, and the author is a `User`.
   No payload, unreadable JSON, a deleted head repository: refused. `pull_request_target`, `workflow_run` and comment events: refused for every role.
   `test/runner-guard.sh` runs 66 cases against both guards, so the sh and the PowerShell one cannot drift.
2. **The plan job** hands our labels only to trusted runs (`test/ci/ci_plan_test.sh`), so an honest fork's jobs run on GitHub's machines instead of
   failing at the guard.
3. **The workflow check** (`test/ci/check_workflows_test.sh`, in `ci.yml`'s `author` job on every pull request): no pull-request workflow names a
   self-hosted label; only `ci.yml` and `ci-hub.yml` may route, only in three exact `runs-on` forms, only from the plan job's outputs; the plan job
   itself is on `ubuntu-latest`; `testflight.yml` has no trigger a stranger can cause and is limited to this repository; `pull_request_target` is not
   used anywhere. `test/ci/check_workflows_mutation_test.sh` breaks each of these in a copy and checks that the check fails (15 cases).
4. **Repository settings** (Settings, Actions, General; not code): "Require approval for all external contributors" before a fork's workflows
   run at all. Worth having; not relied on.

Two more separations keep a trusted pull request, whose code nobody has reviewed yet, away from anything that ships:

- **One runner, one tier.** A `ci` runner takes no release, nightly or TestFlight job, and the signing runner takes no `ci.yml` job, from main or
  from a pull request. So a pull request's code never shares an account, a checkout or a cache with a signed build. On the Mac the two roles are
  two accounts: `setup-macos.sh --role ci` refuses to install into an account that holds the signing keychain, `~/.bp-sign` or `signing.env`.
- **Nothing of the job is left** (`scripts/runners/job-completed.sh`, `.ps1`, the job-completed hook): the checkout is deleted whole after every
  job (a job could have left a git hook or a `.git/config` there for the next one), and the temp directory is emptied. Only two caches carry over,
  sccache and each runner's `target/` directories, and they belong to the `ci` tier alone. Checkouts use `persist-credentials: false`.

The jobs run as an account of their own (`bp-ci`), never the person's. On Linux the units set `ProtectHome=yes`, `ProtectSystem=strict` and
`NoNewPrivileges=yes`: a test can neither read nor write `~/.backplane*`, ssh keys or tokens, and there is no sudo. The runner's `.env`, which names
the hooks, is written again from root's copy at every start (Linux) or closed to the account (Windows), so a job cannot unhook the guard for the next.

## Keeping Linux CI hosts usable

All Linux runners run in `bpci.slice` (`setup-linux.sh` writes it; `systemd-analyze verify` checks the units before anything is installed):

| limit | default | why |
| --- | --- | --- |
| `CPUQuota` | 75 % of the cores (`--cpu-pct`) | a quarter of the machine is always free |
| `CPUWeight=50`, `IOWeight=50`, `Nice=10` | half of everything else's share | under contention interactive work and the hub's own builds (`bpbuild.slice`, in the person's session) win |
| `MemoryMax` | 40 % of RAM (`--mem-pct`), `MemoryHigh` at 85 % of that, no swap | a runaway test is throttled, then killed, inside the slice |
| `ManagedOOMMemoryPressure=kill` | | systemd-oomd kills here first, never the hub |
| `CARGO_BUILD_JOBS` | the quota's cores divided by the runners | several runners building at once still fit the quota |
| `BP_CI_MIN_FREE_GB=50` | | under it the job-completed hook drops this runner's `target/` directories |

It is a system slice, beside `bpbuild.slice` and not inside it, because the runners are system services of another account; `bpbuild.slice` belongs
to the person's session. On a 32-core, 59 GB machine the defaults are 4 runners, 24 cores and 23 GiB together. On the Mac every heavy step waits
on the Mac's own build lock (`/tmp/bp-mac-heavy.lockf`, the one `scripts/mac-build.sh` holds), so a CI job and a lane's build never run at once, and
the agent runs as a launchd Background process at nice 10. On Windows the runner and everything it starts run at below-normal priority.

## What makes it fast

Measured on GitHub's machines before this change (2026-12-15): the whole workflow, over its last 12 runs (`scripts/ci-timings.py --workflow
ci.yml`), p50 15 min and p95 49 min. Per job, over the last 40 successful runs (the jobs API), one job is most of that:

| job | runs | median | max |
| --- | --- | --- | --- |
| hub build macos-latest | 22 | **41.6 min** | 57 min |
| windows smoke | 27 | 5.7 min | 6.7 min |
| hub build windows-latest | 22 | 7.6 min | 10.5 min |
| ios | 13 | 6.3 min | 8 min |
| browser ubuntu-22.04 | 9 | 5.7 min | 6.2 min |
| hub build ubuntu-latest | 22 | 4 min | 5 min |

The macOS hub build is a cold build on a 3-core machine whenever its cache entry is missing (its fastest run is 3.3 min), and the repository's
10 GB cache budget is shared by every job. No timing after the change is claimed here: no runner is registered yet. `scripts/ci-timings.py
--workflow ci.yml` gives the same table once they are.

What changed, and what it removes:

- **Caches that are never uploaded or downloaded.** On our machines `.github/actions/rust-env` sets `RUSTC_WRAPPER=sccache` with a directory on the
  machine's disk, shared by its runners, and links each crate's `target/` to a directory of that runner's own. The next job starts from a warm
  `target/` (cargo rebuilds what changed), there is no tarball to restore or save, no 10 GB budget and no eviction: the 41-minute cold macOS build
  cannot happen. The iOS job's DerivedData stays on the Mac the same way (`BP_CI_CACHE/ios-dd`). On GitHub's machines the caches are as before
  (`Swatinem/rust-cache`, saved from main only; DerivedData keyed on `project.pbxproj`).
- **Untouched stacks do not run.** `scripts/ci-plan.py` maps a pull request's changed paths to seven stacks (host, gpui, browser, guard, android,
  windows, ios); a docs-only pull request runs `plan`, `author` and `check`. It reads the change from git (`git diff HEAD^1 HEAD` on the merge
  commit, two commits fetched), so it costs no API quota and no third-party action decides anything. When the change cannot be listed, everything
  runs. Try a change by hand: `git diff --name-only origin/main... | scripts/ci-plan.py --event pull_request --paths -`.
- **Fast pull-request gate, full main gate.** A pull request runs its stacks; a push to main runs all of them, the backstop for whatever a path rule
  missed. The nightly (`nightly.yml`) and the size matrix (`e2e-sizes.yml`, scheduled) stay the full passes.
- **One result.** `check` needs every job and is green only when each passed or was skipped because `plan` said so. A ruleset can require that one
  name, and jobs can be split or resharded without touching repository settings.
- **A superseded run stops, and main pushes collapse.** `cancel-in-progress` for pull requests only (a new push cancels the old run; closing a pull request cancels its run);
  never mid-flight on main, never for the nightly, a release or TestFlight. The push-triggered CI/E2E workflows (`ci.yml`, `browser-e2e.yml`, `windows-install.yml`, `studio-live-e2e.yml`) group by `github.ref` (never `github.sha`), so GitHub keeps at most one active and one pending run on main and cancels superseded queued intermediate pushes automatically.
- **No single starved job can wedge main forever.** GitHub's job `timeout-minutes` only starts after a runner picks up the job, so a single queued job (for example a hosted macOS shard waiting behind runner contention) can otherwise hold `ci-refs/heads/main` for 24 hours while cancelling every newer pending push. Two guards prevent that: `hub-macos` caps hosted fan-out at two shards (`shards: "[1, 2]"`) to respect GitHub's hosted macOS concurrency cap, and `ci-watchdog.yml` runs every 20 minutes on `ubuntu-latest` (`schedule` / `workflow_dispatch` only, scoped to `BackplaneWorks/Backplane` on `refs/heads/main`, never touching `release.yml`, `nightly.yml` or `testflight.yml`) to query each watched `main` workflow directly, issue graceful `cancel` for any `main` run with a job queued past budget (90 min while a pending `main` run waits, 180 min idle) or active past its wall-clock cap (150 min blocking, 240 min idle), record accepted graceful cancellations per `(run_id, run_attempt)` in a 1-day `ci-watchdog-state` artifact so `force-cancel` only runs on a later tick after >= 15 minutes and live revalidation of the same attempt/eligibility, and reap orphaned `pull_request` runs whose PR is positively confirmed closed.
- **No work twice.** The three copies of the hub build-and-shard jobs are one reusable workflow (`ci-hub.yml`); the toolchain, cache, nextest and
  Windows-linker steps that were repeated in seven jobs are one composite action. `ci.yml` went from 547 lines to 366, and with both new files the
  three are about what the one was. Every job has a timeout.
- **The hub's tests take the shape of the machine.** On GitHub's small machines the suite is built once into a nextest archive and its shards run
  side by side from it (uploaded uncompressed, `compression-level: 0`: it is zstd already). On our machine that would be work for nothing: an
  archive packed, uploaded to GitHub and downloaded again by four or six jobs that sit on the same disk, and as many checkouts. So `ci-hub.yml`
  has one job for our machines (`local`): one checkout, `cargo nextest run` in place on the warm `target/`, no artifact. nextest spreads the tests
  over the cores itself. The workflow check holds both halves to that (`test/ci/check_workflows_test.sh`, rule 7).
- **Nothing fetched that is there.** `rust-env` installs cargo-nextest only when it is not on `PATH`; our runners keep it from their first job.
- **apt in the background.** On GitHub's Linux image the `window` and browser jobs' system libraries install while the toolchain and the Rust cache
  come (`rust-env`'s `apt` input); the action's last step waits and shows the log. `apt-get update` is tried three times. Our runner has the
  packages from its setup.
- **Our runners side by side.** `setup-linux.sh` registers one runner per 8 cores (4 here), so the hub's tests, the window tests, the guard and
  the browser job run at once.

## What was taken from T3 Code

Read from `pingdotgg/t3code` at commit `6592bfc5e8fc3ef9e168e0a714ed82449e1a68db` (2026-12-14). File and line are in that commit.

| their pattern | where | what we did |
| --- | --- | --- |
| One required job that needs all others and passes only on success, or a skip `changes` explains: "a skipped job reports success to branch protection, so a cancelled run must still produce a failing check" | `.github/workflows/ci.yml:720-755` | `ci.yml`'s `check` job, the same `jq` test over `toJSON(needs)` with our job-to-stack table |
| The change is read from git, not the REST API ("every job that runs this shares the repository's 1,000 requests/hour GITHUB_TOKEN quota"), with `fetch-depth: 2` and a sparse checkout of the planner alone | `.github/actions/ci-changes/action.yml:43-62`, `ci.yml:40-52` | `plan` replaces `dorny/paths-filter`: `git diff --no-renames HEAD^1 HEAD`, sparse checkout of `scripts/ci-plan.py` |
| Detection fails open, and "main keeps a full run as the backstop for anything the gate misses" | `ci.yml:21-22`, `ci-changes/action.yml:54`, `.github/scripts/ci-changes.cjs:1` | no path list means every stack; a push to main runs every stack |
| The decision script is plain code that local checks share | `.github/scripts/ci-changes.cjs:1-2` | `scripts/ci-plan.py` runs by hand and has its own test |
| Same concurrency group, cancelling for pull requests only | `ci.yml:12-14` | improved on their `github.sha` group: `ci.yml`, `browser-e2e.yml`, `windows-install.yml` and `studio-live-e2e.yml` group pushes by `github.ref` (so queued intermediate `main` pushes collapse to the latest tip while an active `main` run finishes and saves caches); the workflow check refuses `cancel-in-progress: true` and per-commit group keys on push-triggered workflows |
| Caches restored everywhere but saved from main only, "so pull requests never evict each other's entries"; a stacked pull request only restores | `ci.yml:534`, `.github/actions/setup-ci-deps/action.yml:145-159` | hosted caches keep `save-if: main`; on our machines the question disappears (local disk) |
| Jobs with secrets are limited to same-repository pull requests: `github.event.pull_request.head.repo.full_name == github.repository` | `.github/workflows/web-preview.yml:32-36`, `mobile-eas-preview.yml:14`, `setup-ci-deps/action.yml:164` | the same test decides who gets our machines, in `ci-plan.py` and again, where a fork cannot edit it, in the runner guard |
| The expensive system runs only when its sources change ("the macOS lint (~6.7x a Linux minute) runs only for native mobile sources") | `ci.yml:17-19` | per-stack flags; the macOS and iOS jobs are the first to move to our own Mac |
| Machines sized to the job, and the runner is an input of reusable workflows | `runs-on: blacksmith-2vcpu/8vcpu/32vcpu-…` throughout; `runs-on: ${{ inputs.runner }}` at `.github/workflows/release-desktop.yml:133` | `ci-hub.yml` takes where it runs as an input; `plan`/`check` stay on the smallest hosted image |
| Long test suites are sharded across machines | `ci.yml:403` (`test_web`), `ci.yml:465-480` (`test_server`) | the nextest archive and hash shards were ours already, and stay for GitHub's machines; one of ours runs the suite in a single job instead |
| System packages install while other setup runs: "Runs in the background while Vite+ installs; the step before the build waits for it" | `ci.yml:145`, waited for at `ci.yml:185` and `ci.yml:341` | `rust-env`'s `apt` input: started first, waited for last, three tries at `apt-get update` |
| A timeout on every job | `ci.yml:26` and each job | every `ci.yml` job has one |
| Shared setup is a composite action | `.github/actions/setup-ci-deps/action.yml` | `.github/actions/rust-env` |
| A delivery is recorded only after the store took it ("The tag means 'delivered', so it follows the submit") | `.github/workflows/mobile-eas-production-build.yml:168` | the Mac records an upload (`last-upload`) only after App Store Connect took it; a failed archive is retried by the next run |

Not taken: Blacksmith's hosted runners and sticky disks (we have the hardware), Vite+/pnpm/Turbo caches (there is no JavaScript workspace in this
tree), and `pull_request_target` helpers (not used here at all, and the workflow check keeps it that way).

## TestFlight

`testflight.yml` uploads the iOS app with nobody touching it:

- **When**: a push to main that changes `mobile/ios/**`, `i18n/**` or the upload scripts; a release tag (`v*`, not a nightly's); or by hand
  (`force` uploads sources that already went up). One upload at a time, never cancelled half way; GitHub keeps only the newest waiting run, so a
  burst of merges becomes one upload of the last tip.
- **Where**: the Mac's signing runner (`backplane-signing`). The workflow is off until the repo variable `TESTFLIGHT_RUNNER` names that label:
  `gh variable set TESTFLIGHT_RUNNER -b backplane-signing -R BackplaneWorks/Backplane`. The runner is a launchd agent, so it stays on.
- **Tests first**: `scripts/mobile/ios-unit-tests.sh` (the three catalog checks and the app's unit tests, what `ci.yml`'s ios job runs) before
  anything is archived. A tag or a run by hand on a tree that fails them stops there and spends no build number.
- **What it runs**: `scripts/ios-archive.sh upload` with `IOS_ARCHIVE_LOCAL=1` (this machine is the Mac; nothing goes over ssh). It waits on the
  Mac's build lock, archives, signs, and exports with `destination=upload` (`mobile/ios/build.sh archive`).
- **Version and build number**: the version is the release tag's, or on main the hub's (`native/host/Cargo.toml` and the release tags). The build
  number is the date and minute, and always above every build App Store Connect holds and above what this Mac uploaded last; when neither can be
  read, the upload stops instead of guessing.
- **Never twice**: the Mac remembers the last upload (the git trees of `mobile/ios` and `i18n`, and the version). The same sources at the same
  version again exit 0 with "already uploaded" and the build they went out as. So this workflow and the older uploader
  (`scripts/ios-testflight-auto.sh`, started by the machine that builds main) can both be on; whichever comes second does nothing. To leave one
  path only, set `TESTFLIGHT_AUTO=0` where `main-build.sh` runs.
- **Symbols and crashes**: the export uploads symbols (`uploadSymbols`), so App Store Connect symbolicates TestFlight crashes. The archive's dSYMs
  are also kept on the Mac (`~/bp-gpui-ios/dsyms/Backplane-<version>-<build>.dSYMs.zip`, the newest 20) and attached to the run for 90 days.
  `scripts/mobile/testflight-crashes.sh` lists new crashes, as before.
- **After the upload**: the run waits up to 30 minutes for Apple to process the build. A build Apple refuses fails the run; one still processing is
  a warning. The run's summary names the version and build.

### Signing: two ways, no secret in the repository

| way | what is needed | where the secrets are |
| --- | --- | --- |
| The Mac's own (default) | the distribution identity in the `backplane-signing` keychain, `~/.bp-sign`, `~/backplane-ios/signing.env` (`docs/ios-build.md`) | on the Mac only; the workflow needs no secret |
| From repository secrets | all four of `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_P8_B64` (the `.p8`, base64), `IOS_TEAM_ID`; optional variable `IOS_BUNDLE_ID` | GitHub; written to the job's temp directory with mode 600 for that run, passed as `IOS_SIGNING_ENV`, deleted in an `always()` step and again by the job-completed hook. Xcode signs with the App Store Connect key (`-allowProvisioningUpdates`). |

Setting some of the four and not all is an error. No value is printed: the workflow checks only that each is non-empty, that the key decodes to a
private key, and that the identifiers contain nothing but `A-Za-z0-9._-`. `test/ci/testflight_test.sh` runs the whole upload path with stand-ins
for Xcode and App Store Connect.

## The nightly's tag (#2224)

From 2026-12-01 to 2026-12-08 every nightly built for an hour and then failed at its last step: the tag ruleset "Protect release tags"
(`refs/tags/v*`) also matched `v*-nightly.*`, so the workflow's token could neither create the tag nor prune old ones. The ruleset now excludes
`refs/tags/v*-nightly.*` (a repository setting). So that it cannot come back unseen, `nightly.yml`'s `plan` job now runs
`scripts/check-tag-ruleset.py` before anything is built: it reads the tag rulesets and fails in seconds, naming the ruleset and the fix, when one
would stop the tag. `scripts/check-tag-ruleset.py --apply` (a repo admin) adds the exclusion. `test/ci/check_tag_ruleset_test.sh` has the broken
ruleset and the fixed one.

## Bringing the machines online

Nothing here was done for you: registering a runner needs a token only a repo admin can make, and each script is a dry run until `--apply`.
Each dry run prints every command and stages every file it would install (`--stage DIR` to choose where).

1. **A registration token** (valid one hour, good for several runners):
   `gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token > "$XDG_RUNTIME_DIR/bp-reg"`. The scripts read it from
   the file, never print it, and delete the file once used.
2. **Linux host**: `scripts/runners/setup-linux.sh` (read the plan), then
   `scripts/runners/setup-linux.sh --apply --token-file "$XDG_RUNTIME_DIR/bp-reg"`. It asks sudo for the account, the packages and the units.
   Check: `scripts/runners/setup-linux.sh status`.
3. **macOS CI**: create a standard account for CI (System Settings, Users and Groups), set it to log in automatically or sign
   it in once, copy `scripts/` there and run `sh scripts/runners/setup-macos.sh --apply --role ci --token-file ~/.bp-reg` in that account.
4. **macOS signing**: in the account that has the signing identity:
   `sh scripts/runners/setup-macos.sh --apply --role signing --token-file ~/.bp-reg`.
5. **Windows host**: in an elevated PowerShell, from a copy of `scripts\`:
   `.\runners\setup-windows.ps1` (the plan), then `.\runners\setup-windows.ps1 -Apply -TokenFile C:\bp-reg.txt`.
6. **Check**: `scripts/runner-check.sh` lists the runners, their labels and state, and warns about a variable whose runner is off
   or a runner that carries both a CI and a signing label.
7. **Turn it on**, one system at a time: `gh variable set CI_RUNNERS -b "linux" -R BackplaneWorks/Backplane`, start `ci.yml` by hand with
   `runners: self-hosted`, read the run, then add `macos` and `windows`. Then `gh variable set TESTFLIGHT_RUNNER -b backplane-signing`.
8. **Turn it off**: `gh variable delete CI_RUNNERS -R BackplaneWorks/Backplane` sends everything back to GitHub's machines at the next run.
   `setup-* uninstall` removes a runner.

After a change to `scripts/runner-guard.sh`, `.ps1` or the job-completed hooks, run the setup script again on each machine (`--apply`, no token): it
copies the hooks, which the runner reads at the start and end of each job.

## Checking a change to any of this

```sh
bash test/ci/check_workflows_test.sh            # YAML, the routing forms, the signing workflow's triggers; then the runner guards
bash test/ci/check_workflows_mutation_test.sh   # broken copies of .github, each must fail the check
python3 test/ci/ci_watchdog_test.py             # queue-starvation and closed-PR watchdog rules in ci-watchdog.yml
python3 test/update/mac_dmg_test.py             # macOS DMG smoke test guard-exit wait and cleanup retry logic
sh test/runner-guard.sh                         # 66 cases against runner-guard.sh, and runner-guard.ps1 when pwsh is installed
bash test/ci/ci_plan_test.sh                    # stacks and routing, forks and bots included
bash test/ci/runner_setup_test.sh               # the three setup scripts' dry runs, the job-completed hook
bash test/ci/testflight_test.sh                 # the upload path with stand-ins for Xcode and App Store Connect
bash test/ci/check_tag_ruleset_test.sh          # the nightly's tag ruleset check
sh scripts/check-action-pins.sh                 # every external action pinned to a commit
sh scripts/lint-workflows.sh                    # actionlint (pinned) with shellcheck on ci.yml, ci-hub.yml, testflight.yml, nightly.yml
```

All of them run in `ci.yml`'s `author` job on every pull request.
