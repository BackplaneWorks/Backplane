# CI on our own machines

Every CI job of a trusted run is on our own machines: `ci.yml` for every pull request and push to main, and the end-to-end workflows beside it.
GitHub starts the run and nothing more. No landing, merge or upload waits for a GitHub-hosted runner, and no job falls back to one: when a system has no
machine, the run fails at once and names the system. This page is how that is built, why it is safe on a public repository, and how to bring a machine
online. Release and nightly runners are in [release-runners.md](release-runners.md).

## Where a job runs

| system | host role | labels (`runs-on`) | set up by | role |
| --- | --- | --- | --- | --- |
| Linux | Linux CI host | `self-hosted, linux, x64, backplane, backplane-main` | `scripts/ci-linux/up-ci.sh` (containers, no sudo), or `scripts/runners/setup-linux.sh` (systemd units) | `ci` |
| Linux, seconds only | Linux CI host | `self-hosted, linux, x64, backplane-light` | `scripts/ci-linux/up-ci.sh` | `ci` |
| macOS | macOS host, dedicated CI account | `self-hosted, macos, arm64, backplane` | `scripts/runners/setup-macos.sh --role ci --daemon` | `ci` |
| macOS, `ios` alone | a second macOS host | `self-hosted, macos, arm64, backplane-ios`, without `backplane` | the same, then the labels (below) | `ci` |
| macOS, with a desktop | the same, where the CI account signs in by itself at boot | also `backplane-gui` | `--daemon --desktop` | `ci` |
| Windows | Windows CI host | `self-hosted, windows, x64, backplane, backplane-main` | `scripts/runners/setup-windows.ps1` | `ci` |
| Linux, more of it | a Boat sandbox for one job ([below](#more-machines-when-jobs-wait)) | `self-hosted, linux, x64`, and `backplane` or `backplane-main` | `scripts/ci-boat/pool.py` | `ci` |
| Windows, more of it | an Azure VM that is off when nothing waits | `self-hosted, windows, x64, backplane-main`, and `backplane` while main waits for nothing | `scripts/ci-azure/vm.sh` | `ci` |
| macOS, signing | macOS host, signing account | `self-hosted, macos, arm64, backplane-signing` | `scripts/runners/setup-macos.sh --role signing` | `release nightly testflight` |

`backplane` is the CI fleet's label and nothing else has it: the release runners register without the default labels (`bp-mac`,
`bp-linux-release`, `bp-winbuild-release`), and the signing runner has `backplane-signing`. So a CI job can never land on a machine that signs.

**main's own runs ask for `backplane-main` on Linux and Windows**, pull requests for `backplane`. Our machines have both. A machine started for a job of main
has the first alone, so main, which is where everything is tested, never waits behind pull requests.

**`ios` has a Mac of its own.** A merge waits for it, so it must not queue behind main's builds. Its runner has `backplane-ios` and not `backplane`:
`gh api -X POST repos/OWNER/REPO/actions/runners/ID/labels -f 'labels[]=backplane-ios'`, then `gh api -X DELETE .../labels/backplane`. While that Mac is off,
give the label to the other one.

`ci.yml`'s first job, `plan`, runs `scripts/ci-plan.py` and every other job reads its outputs: which stacks the change touches, and our labels. It stops
the run, with the reason, when one of these does not hold:

1. **The run is trusted**: a push to main, a run by hand from main, or a pull request whose head branch is in `BackplaneWorks/Backplane` itself and
   whose author is a person. A fork's pull request, a bot's (Dependabot brings third-party code) and a run from another branch are never
   trusted. This is exactly what the guard's `ci` role takes, so a job is never sent to a runner that would refuse it.
2. **The repo variable `CI_RUNNERS` names every system**: `gh variable set CI_RUNNERS -b "linux macos windows" -R BackplaneWorks/Backplane`. Take a system
   out while none of its machines can work: runs then fail in seconds and name it, instead of waiting a day in a queue. With the optional secret
   `CI_RUNNER_STATUS_TOKEN` (a fine-grained token, Administration: read) the log also warns about a system whose runners are all off.

`plan`, `author` and `check` are short and have small runners of their own (`backplane-light`, two), so they never wait behind a build. `browser-e2e.yml`,
`e2e-sizes.yml`, `studio-live-e2e.yml` and `windows-install.yml` name the fleet's labels themselves, and every job of theirs carries the same trust
condition in its `if`. `e2e-macos.yml`, `windows-debug.yml` and `windows-rc.yml` start by hand from main
(a release or nightly run also starts `windows-rc.yml` for its Windows smoke and waits for it: [release-runners.md](release-runners.md)).

**What still touches a GitHub-hosted runner here:** the untrusted half of `ci.yml`. A fork's or a bot's pull request gets `plan`, `ios` and `check` on
GitHub's image for the seconds it takes them to fail. Nothing of it is tested until somebody here has read it and pushed it from a branch of this repository.

**`ios` is the check the ruleset on main requires.** GitHub counts a skipped check as passed, so `ios` is never skipped for a pull request into main. When the
change does not touch the app it says so on the light runner and passes; when it does, our Mac builds and tests it; when `plan` failed it fails. A closed
pull request, one into another branch, and an edited title report under `ios-other`, so they leave no `ios` result on a commit main could take.
`scripts/land.sh` reads that one result, from GitHub Actions, for the exact commit it merges.

## A fork's pull request never runs on our machines

The repository is public, and a fork's pull request runs the fork's copy of the workflows: it can delete every `if:` and write any label into
`runs-on`. So nothing in a workflow file is the wall. There are four layers, and only the first has to hold:

1. **The guard on each runner** (`scripts/runner-guard.sh`, `scripts/runner-guard.ps1`). It is the runner's job-started hook, it lives on the machine
   (owned by root or closed to the job's account), and a non-zero exit fails the job before any of its steps runs. It allows a short list of
   (workflow, ref, event) per role, read from `runner-guard.roles` beside it. Role `ci` takes the test workflows by name. A `pull_request` job runs only when the event payload
   that GitHub itself wrote (`GITHUB_EVENT_PATH`) says the head repository is `BackplaneWorks/Backplane`, is not a fork, and the author is a `User`.
   No payload, unreadable JSON, a deleted head repository: refused. `pull_request_target`, `workflow_run` and comment events: refused for every role.
   `test/runner-guard.sh` runs 177 cases against both guards, so the sh and the PowerShell one cannot drift.
2. **The plan job** hands our labels only to trusted runs (`test/ci/ci_plan_test.sh`), so a stranger's run ends in seconds with the reason.
3. **The workflow check** (`test/ci/check_workflows_test.sh`, in `ci.yml`'s `author` job on every pull request): `ci.yml` and `ci-hub.yml` take labels in exact
   `runs-on` forms and only from the plan job's outputs; the workflows that name the fleet carry the trust condition, word for word, on every job; none of
   them names a GitHub image; the release workflows name the release tier's runners alone, and have no trigger a stranger can cause; `testflight.yml` is limited to this repository; `pull_request_target` is not used
   anywhere. `test/ci/check_workflows_mutation_test.sh` breaks each of these in a copy and checks that the check fails (56 cases).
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
`NoNewPrivileges=yes`: a test can neither read nor write `~/.backplane*`, ssh keys or tokens, and there is no sudo. In a container (`up-ci.sh`) the same holds
without systemd: no capability, no-new-privileges, no home of the host and no Docker socket. The runner's `.env`, which names the hooks, is written again from
root's copy at every start (Linux units), mounted read-only from the host (containers), immutable (macOS) or closed to the account (Windows), so a job
cannot unhook the guard for the next.

## Keeping Linux CI hosts usable

`up-ci.sh` gives its containers together `--cpu-pct` of the cores (75) and `--mem-pct` of the memory (40), at half the CPU weight of everything else, each with
a memory limit of its own. sccache stays within `--sccache-gb`, and under `--min-free-gb` of free disk a runner drops its `target/` directories after the job. A build also waits for that much room before it starts, up to 15 minutes, and
then fails with the reason (`.github/actions/rust-env`).
The rest of this section is `setup-linux.sh`, the same thing as systemd units.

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
the runner has nice 10 and low-priority IO (launchd's Background type would keep every build on the efficiency cores). On Windows the runner and everything it starts run at below-normal priority.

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
10 GB cache budget is shared by every job. `scripts/ci-timings.py
--workflow ci.yml` gives the same table for our machines.

What changed, and what it removes:

- **Caches that are never uploaded or downloaded.** On our machines `.github/actions/rust-env` sets `RUSTC_WRAPPER=sccache` with a directory on the
  machine's disk, shared by its runners, and links each crate's `target/` to a directory of that runner's own. The next job starts from a warm
  `target/` (cargo rebuilds what changed), there is no tarball to restore or save, no 10 GB budget and no eviction: the 41-minute cold macOS build
  cannot happen. The iOS job keeps its SDK and module caches under `BP_CI_CACHE/ios-dd` on the Mac and removes the build products,
  test results, logs and index after each job, including failures.
- **Untouched stacks do not run.** `scripts/ci-plan.py` maps a pull request's changed paths to eight stacks (host, gpui, browser, guard, voice, android,
  windows, ios), and reads the change itself ([below](#only-what-the-change-needs)); a docs-only pull request runs `plan`, `author`, the lightweight `ios` plan validation and `check`. It reads the change from git (`git diff HEAD^1 HEAD` on the merge
  commit, two commits fetched), so it costs no API quota and no third-party action decides anything. When the change cannot be listed, everything
  runs. Try a change by hand: `scripts/ci-scope.py origin/main HEAD`.
- **Fast pull-request gate, full main gate.** A pull request runs what it reaches; a push to main runs every stack on every system, after the merge and
  never in its way: the backstop for whatever a rule missed. Pushes that wait collapse to the newest one. A red main is fixed or reverted at once. The nightly (`nightly.yml`), the size matrix (`e2e-sizes.yml`) and the Browser tab on every desktop
  (`browser-e2e.yml`) are the full passes: on main, every night or by hand (`gh workflow run NAME.yml`), never for a pull request or a push. No merge needs them.
- **One result.** `check` needs every job and is green only when each passed or was skipped because `plan` said so. A ruleset can require that one
  name, and jobs can be split or resharded without touching repository settings.
- **A superseded run stops, and main pushes collapse.** `cancel-in-progress` for pull requests only (a new push cancels the old run; closing a pull request cancels its run);
  never mid-flight on main, never for the nightly, a release or TestFlight. The push-triggered CI/E2E workflows (`ci.yml`, `windows-install.yml`, `studio-live-e2e.yml`) group by `github.ref` (never `github.sha`), so GitHub keeps at most one active and one pending run on main and cancels superseded queued intermediate pushes automatically.
- **No single starved job can wedge main forever.** GitHub's job `timeout-minutes` only starts after a runner picks up the job, so a single queued job (its machine is off or busy) can otherwise hold `ci-refs/heads/main` for 24 hours while cancelling every newer pending push. `ci-watchdog.yml` prevents that. It runs every 20 minutes on `ubuntu-latest` (`schedule` / `workflow_dispatch` only, scoped to `BackplaneWorks/Backplane` on `refs/heads/main`, never touching `release.yml`, `nightly.yml` or `testflight.yml`) to query each watched `main` workflow directly, issue graceful `cancel` for any `main` run with a job queued past budget (90 min while a pending `main` run waits, 180 min idle) or active past its wall-clock cap (150 min blocking, 240 min idle), record accepted graceful cancellations per `(run_id, run_attempt)` in a 1-day `ci-watchdog-state` artifact so `force-cancel` only runs on a later tick after >= 15 minutes and live revalidation of the same attempt/eligibility, and reap orphaned `pull_request` runs whose PR is positively confirmed closed.
- **No work twice.** The three copies of the hub build-and-shard jobs are one reusable workflow (`ci-hub.yml`); the toolchain, cache, nextest and
  Windows-linker steps that were repeated in seven jobs are one composite action. `ci.yml` went from 547 lines to 366, and with both new files the
  three are about what the one was. Every job has a timeout.
- **The hub's tests run in place.** One job a system (`ci-hub.yml`): one checkout, `cargo nextest run` on the warm `target/`, no archive packed, uploaded to
  GitHub and downloaded again by shards on the same disk. nextest spreads the tests over the cores itself (`test/ci/check_workflows_test.sh`, rule 7).
- **A starved machine is not a broken test.** A virtual machine can get half the processor it shows, and tests that wait for something for a limited time
  then fail. `scripts/ci-nextest.sh` runs the failed tests (at most 25) once more, alone, but only when the host withheld 20% or more of the processor time
  during that run; what fails again fails the job, and what passes is named as a warning. On a machine that had its processor a failure is a failure.
- **Nothing fetched that is there.** `rust-env` installs cargo-nextest only when it is not on `PATH`; our runners keep it from their first job.
- **Nothing installed in a job.** System libraries, mold, Chrome, the JDK and the Android SDK are the Linux image's (`scripts/ci-linux/Dockerfile.ci`), and
  Xcode, CMake and Ninja the Mac's. A job has no root and installs nothing outside its checkout.
- **Our runners side by side.** `up-ci.sh --count` and `setup-linux.sh` (one runner per 8 cores) register several, so the hub's tests, the window tests
  and the browser job can run at once.

## More machines when jobs wait

One program on our side, `scripts/ci-boat/pool.py serve` (the systemd user unit `bp-ci-pool`), looks every few seconds for waiting jobs of trusted runs and
starts a machine for them. The machine registers with the labels the job asks for, and whichever is free first takes the job, ours or that one. main's jobs get theirs first. So no workflow names a Boat or
Azure, and the fallback needs no rule: when neither can start, the job waits for our own machine as it always did, and the log says why
(`journalctl --user -u bp-ci-pool`). `pool.py install` puts it in place; the limits are in `~/.config/bp-ci/pool.env`.

**Linux: a Boat for each waiting job.** It is a copy of the snapshot `bp-ci-base`: the CI container's file system, and main's builds made once,
incrementally, where the runner checks out. A job compiles what its change touches. The timer `bp-ci-base` makes the snapshot again from main every morning
(`scripts/ci-boat/setup.sh base`), and a base that does not build leaves the last one in place. A copy's disk takes one to five minutes to arrive, so
`BP_CI_READY` (6) copies stand ready: made, waited for and stopped, which uses no hours. Each is woken for a few seconds every 8 minutes: after about 10 its disk leaves the machine and has to come again. One is back within two seconds of being asked, is never given a second
job, and is replaced. Nothing of ours is on a Boat before it has a job. The Boat registers for one job (a just-in-time
configuration: no registration token on the machine), runs it in our CI container, switches itself off and is erased with its snapshots. Three things end it, each by
itself: that switch, the pool's `delete`, and the Boat's own time limit (`BP_CI_BOAT_TTL`, 80 minutes).

**Windows: one Azure VM** (`scripts/ci-azure/`), with a permanent runner. The pool starts it when a Windows job has waited 45 seconds and
deallocates it after 4 minutes without one. Two more things end it without the pool: a watchdog on the VM (10 minutes without a job: it deallocates
itself), and a timer in Azure (a Logic App, every 15 minutes) when the time in the VM's tag `bp-ci-until` has passed, which the pool renews while there is work.

**What it may cost.** Boats: at most `BP_CI_BOATS` at once and `BP_CI_BOAT_HOURS` VM-hours a day (the last quarter for main's jobs alone), none when the plan has less than
`BP_CI_BOAT_RESERVE` hours left, none when a start would cost money. A job takes one start, the
making of its Boat; a resume is none. The plan limits starts an hour and a day, for everything on the account; at that limit the Boats that stand ready still
go, and then jobs wait for our own machine until it frees up. Azure: `BP_CI_AZURE_DOLLARS` ($10) in any 24 hours at the list price, disk
included: no start without room for half an hour, and deallocated at the limit whatever it does. Each machine's job, time and use is a line in
`~/.local/state/bp-ci/boats.jsonl` and `azure.jsonl`.

**What keeps a stranger out** is the same as on our own machines: the guard is the job-started hook, root's and read-only to the job. The pool starts
nothing for a run the guard would refuse, either. The Boat's container has no capability and cannot reach the sandbox's own services; the VM has no
public address and lets nothing in, and its identity can only read and deallocate itself. Neither holds a secret of ours.

To try a change of this on a branch: give the jobs there the label `backplane-trial`, and run `BP_CI_LABEL=backplane-trial scripts/ci-boat/pool.py serve`.

## Only what the change needs

`scripts/ci-scope.py` reads the change, for `scripts/ci-plan.py` (CI) and `scripts/land-gate.sh` (the merge gate) alike. Each rule narrows only when it is
sure; a file that cannot be read or judged counts as changed in every way, and a change of `ci.yml`, its actions or the planner runs everything.

| the change | what runs before the merge |
| --- | --- |
| prose (`docs/**.md`), or only comments, blank lines and indentation in Rust | nothing is built for it |
| product code of the hub | every hub test, on Linux |
| test files of the hub alone | the tests of their modules, and of the modules that use their helpers, on Linux |
| a small crate of `native/host/crates` the hub links | every hub test; the window's too when it links it |
| one that neither links (today `bp-prof`, a feature nobody builds by default) | that crate's tests and those of the crates built with it |
| a file outside a crate that its build or tests read (`scripts/hub-outside-files.py`) | that crate |
| code that is Windows' or macOS' own | the same tests on that system too, before the merge |
| everything else that Windows would compile | `compile`: a cross-compile check on Linux, no Windows machine (the same job checks the hub's programs, and runs the guard's audit of changed Rust sources) |

The hub has no finer rule for product code because there is none to be had: 48 of its 61 modules depend on one another in one cycle, so a change of one
reaches nearly all. "Windows' own" is: a path that says so, a manifest, lock file or build script, or changed lines that name the system or stand under a
`cfg`, an `if cfg!` or its `else` that does. Code for Linux alone (`#[cfg(target_os = "linux")]`) is nobody else's. Over the last 150 commits before this
(2027-01-01), 15 of 97 changes of the hub needed Windows and 4 of 25 of the window; before, all of them did.

## What was taken from T3 Code

Read from `pingdotgg/t3code` at commit `6592bfc5e8fc3ef9e168e0a714ed82449e1a68db` (2026-12-14). File and line are in that commit.

| their pattern | where | what we did |
| --- | --- | --- |
| One required job that needs all others and passes only on success, or a skip `changes` explains: "a skipped job reports success to branch protection, so a cancelled run must still produce a failing check" | `.github/workflows/ci.yml:720-755` | `ci.yml`'s `check` job, the same `jq` test over `toJSON(needs)` with our job-to-stack table |
| The change is read from git, not the REST API ("every job that runs this shares the repository's 1,000 requests/hour GITHUB_TOKEN quota"), with `fetch-depth: 2` and a sparse checkout of the planner alone | `.github/actions/ci-changes/action.yml:43-62`, `ci.yml:40-52` | `plan` replaces `dorny/paths-filter`: `git diff --no-renames HEAD^1 HEAD`, sparse checkout of `scripts/ci-plan.py` |
| Detection fails open, and "main keeps a full run as the backstop for anything the gate misses" | `ci.yml:21-22`, `ci-changes/action.yml:54`, `.github/scripts/ci-changes.cjs:1` | no path list means every stack; a push to main runs every stack |
| The decision script is plain code that local checks share | `.github/scripts/ci-changes.cjs:1-2` | `scripts/ci-plan.py` runs by hand and has its own test |
| Same concurrency group, cancelling for pull requests only | `ci.yml:12-14` | improved on their `github.sha` group: `ci.yml`, `browser-e2e.yml`, `windows-install.yml` and `studio-live-e2e.yml` group pushes by `github.ref` (so queued intermediate `main` pushes collapse to the latest tip while an active `main` run finishes and saves caches); the workflow check refuses `cancel-in-progress: true` and per-commit group keys on push-triggered workflows |
| Caches restored everywhere but saved from main only, "so pull requests never evict each other's entries"; a stacked pull request only restores | `ci.yml:534`, `.github/actions/setup-ci-deps/action.yml:145-159` | on our machines the question disappears (local disk) |
| Jobs with secrets are limited to same-repository pull requests: `github.event.pull_request.head.repo.full_name == github.repository` | `.github/workflows/web-preview.yml:32-36`, `mobile-eas-preview.yml:14`, `setup-ci-deps/action.yml:164` | the same test decides who gets our machines, in `ci-plan.py` and again, where a fork cannot edit it, in the runner guard |
| The expensive system runs only when its sources change ("the macOS lint (~6.7x a Linux minute) runs only for native mobile sources") | `ci.yml:17-19` | per-stack flags; the macOS and iOS jobs are the first to move to our own Mac |
| Machines sized to the job, and the runner is an input of reusable workflows | `runs-on: blacksmith-2vcpu/8vcpu/32vcpu-…` throughout; `runs-on: ${{ inputs.runner }}` at `.github/workflows/release-desktop.yml:133` | `ci-hub.yml` takes where it runs as an input; `plan` and `check` have a small runner of their own |
| Long test suites are sharded across machines | `ci.yml:403` (`test_web`), `ci.yml:465-480` (`test_server`) | not needed: one of our machines runs the suite in a single job |
| System packages install while other setup runs: "Runs in the background while Vite+ installs; the step before the build waits for it" | `ci.yml:145`, waited for at `ci.yml:185` and `ci.yml:341` | not needed: the packages are in the runner's image |
| A timeout on every job | `ci.yml:26` and each job | every `ci.yml` job has one |
| Shared setup is a composite action | `.github/actions/setup-ci-deps/action.yml` | `.github/actions/rust-env` |
| A delivery is recorded only after the store took it ("The tag means 'delivered', so it follows the submit") | `.github/workflows/mobile-eas-production-build.yml:168` | the Mac records an upload (`last-upload`) only after App Store Connect took it; a failed archive is retried by the next run |

Not taken: Blacksmith's hosted runners and sticky disks (we have the hardware), Vite+/pnpm/Turbo caches (there is no JavaScript workspace in this
tree), and `pull_request_target` helpers (not used here at all, and the workflow check keeps it that way).

## Required iOS check

The GitHub Actions `ios` job runs on every main push and on PRs touching the app,
wire format, catalogs, fixtures or gate inputs. `scripts/land.sh` checks that
result on the pushed SHA even when overriding a review requirement. A pending
check releases the land lock. Only an explicit success counts.
Each wait allows three hours including queue time, with LAND_TRIES waits at
most (default three).

**A rebase keeps a green `ios`** when it changes nothing for the app. The new
head still needs its own result; `plan` asks `scripts/ios-keep.py`, and on a
yes `ios` passes within a minute on the light runner and names the commit it
was tested on. A yes needs a finished `success` from GitHub Actions on an
earlier head of the branch, the same change (`git patch-id --verbatim`), and no
commit gained from main that touches a path of the `ios` stack in
`scripts/ci-plan.py`. A failed, cancelled or unfinished result is never
carried, and no answer means no. `scripts/land.sh` waits up to `LAND_KEEP_S`
(150 seconds) for it with the lock held, so main cannot move again meanwhile.

**Nobody waits for the full run before landing.** Run `scripts/land.sh` as soon
as the work is done: what blocks a merge is its local gate and `ios`. The rest
of `ci.yml` runs on main afterwards. A break there is fixed forward or reverted
at once by the one who landed it.

The automatic uploader can start before CI finishes. Every entry point goes
through `mobile/ios/build.sh archive`, which runs the
whole `scripts/mobile/ios-ship-gate.sh` before signing. CI's `ios` runs its
quick part (`merge`: unit tests and catalogs, the Debug Simulator build, both
phones' launch and stack check, about 8 minutes). The Release build, the Duo's
sizes, the UI journeys and the keyboard block the upload, not the merge: no
upload can skip them, a forced one included. The archive job stages
its own copy so another upload or simulator build cannot replace the tested
sources. See [the iOS build guide](ios-build.md) for the device matrix.

## TestFlight

`testflight.yml` uploads the iOS app with nobody touching it:

- **When**: a push to main that changes `mobile/ios/**`, `i18n/**` or the upload scripts; a release tag (`v*`, not a nightly's); or by hand
  (`force` uploads sources that already went up). One upload at a time, never cancelled half way; GitHub keeps only the newest waiting run, so a
  burst of merges becomes one upload of the last tip.
- **Where**: the Mac's signing runner (`backplane-signing`). The workflow is off until the repo variable `TESTFLIGHT_RUNNER` names that label:
  `gh variable set TESTFLIGHT_RUNNER -b backplane-signing -R BackplaneWorks/Backplane`. The runner is a launchd agent, so it stays on.
- **Tests first**: `scripts/mobile/ios-unit-tests.sh` (SwiftUI policy, catalog checks and unit tests) before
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
2. **Linux host**, as containers when the account may use Docker (no sudo): copy `scripts/` there, read `bash scripts/ci-linux/up-ci.sh --dry-run`, then run it
   with the token on stdin. Or as systemd units: `scripts/runners/setup-linux.sh` (read the plan), then
   `scripts/runners/setup-linux.sh --apply --token-file "$XDG_RUNTIME_DIR/bp-reg"`. It asks sudo for the account, the packages and the units.
   Check: `scripts/runners/setup-linux.sh status`.
3. **macOS CI**: copy `scripts/` there and run `sudo sh scripts/runners/setup-macos.sh --apply --role ci --daemon --token-file FILE`. It makes a hidden account
   without admin rights and a LaunchDaemon that runs as it, so the runner is back after a restart with nobody signed in. CMake, Ninja, cliclick and Xcode are
   the machine's. One Mac runs the jobs that open windows: add `--desktop` there, and let the account sign in by itself at boot (`--help` says how).
4. **macOS signing**: in the account that has the signing identity:
   `sh scripts/runners/setup-macos.sh --apply --role signing --token-file ~/.bp-reg`.
5. **Windows host**: in an elevated PowerShell, from a copy of `scripts\`:
   `.\runners\setup-windows.ps1` (the plan), then `.\runners\setup-windows.ps1 -Apply -TokenFile C:\bp-reg.txt`. Add `-Desktop` where
   jobs open windows (ours does): Windows signs the account in at boot and the runner works in that session, since a service cannot draw a window.
6. **Check**: `scripts/runner-check.sh` lists the runners, their labels and state, and warns about a variable whose runner is off
   or a runner that carries both a CI and a signing label.
7. **Turn it on**: `gh variable set CI_RUNNERS -b "linux macos windows" -R BackplaneWorks/Backplane`, start `ci.yml` by hand from main and read the run. A
   run reads the variable when it is created. Then `gh variable set TESTFLIGHT_RUNNER -b backplane-signing`.
8. **Take a system out**: name only the others in `CI_RUNNERS`. Every run then stops and names the missing system, until one of our machines is up.
   `setup-* uninstall` removes a runner.

After a change to `scripts/runner-guard.sh`, `.ps1` or the job-completed hooks, run the setup script again on each machine (`--apply`, no token; `up-ci.sh` without a
token for the containers): it copies the hooks, which the runner reads at the start and end of each job.

## Checking a change to any of this

```sh
bash test/ci/check_workflows_test.sh            # YAML, the routing forms, the signing workflow's triggers; then the runner guards
bash test/ci/check_workflows_mutation_test.sh   # broken copies of .github, each must fail the check
python3 test/ci/ci_scope_test.py                # what a change is narrowed to, and that whatever cannot be judged is tested in full
python3 test/ci/ci_nextest_test.py              # the second chance for tests on a starved machine, and when there is none
python3 test/ci/ci_boat_test.py                 # which runs get a Boat, how many, and when one is deleted
python3 test/ci/ci_azure_test.py                # when the Azure VM starts and stops, and that no day passes its dollars
python3 test/ci/ci_watchdog_test.py             # queue-starvation and closed-PR watchdog rules in ci-watchdog.yml
python3 test/update/mac_dmg_test.py             # macOS DMG smoke test guard-exit wait and cleanup retry logic
sh test/runner-guard.sh                         # 177 cases against runner-guard.sh, and runner-guard.ps1 when pwsh is installed
bash test/ci/ci_plan_test.sh                    # stacks and routing, forks and bots included
python3 test/ci/ios_keep_test.py                # when a green ios outlives a rebase, and when it must not
python3 test/ci/ci_check_test.py                # the last job `check`: green only when every job passed or had a reason to skip
bash test/ci/runner_setup_test.sh               # the three setup scripts' dry runs, the job-completed hook
bash test/ci/ios_stack_check_test.sh            # a simulator that stops answering: ended, one more try, never a pass
bash test/ci/testflight_test.sh                 # the upload path with stand-ins for Xcode and App Store Connect
bash test/ci/check_tag_ruleset_test.sh          # the nightly's tag ruleset check
sh scripts/check-action-pins.sh                 # every external action pinned to a commit
sh scripts/lint-workflows.sh                    # actionlint (pinned) with shellcheck on ci.yml, ci-hub.yml, testflight.yml, nightly.yml
```

All of them run in `ci.yml`'s `author` job on every pull request.
