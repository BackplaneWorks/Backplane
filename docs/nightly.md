# Nightly builds

A build of main each night, for people who choose **Settings → About → Update channel → nightly**. Stable takes releases; beta takes releases and
betas; nightly tracks nightly builds of `main` only (`native/host/src/update/rel.rs`: `channel`, `takes`, `wants`, `offer`, `pick`), so a stable hotfix
or release branch never overwrites a patched nightly hub (older nightly hubs from 0.15.4–0.16.4 still accepted stable releases until they update to a
newer nightly with this fix). This is alpha: nightly is for people who choose it.

## What a nightly is

- Tag `vX.Y.Z-nightly.YYYYMMDD.N`. X.Y.Z is one past the newest `vX.Y.Z` tag or `release/X.Y.Z` branch (a release being cut counts), so during 0.15.3's cut
  the nightlies are `v0.15.4-nightly.*`. Once a release or hotfix claims `vX.Y.Z` (or `release/X.Y.Z`), the next nightly advances to `vX.Y.(Z+1)-nightly.*`
  and nightly hubs move straight to it; switching a nightly hub back to `stable` waits for `vX.Y.Z` or a later stable release. Every updater since 0.14
  accepts the shape (`tag_ok`).
- Built, signed and packaged by `release.yml` exactly as a release (called by `nightly.yml` with `nightly: true`), with `"channel": "nightly"` in its manifest.
  Scheduled and manual builds, including Linux-only builds, require both telemetry secrets. Each runner checks the packaged sender and the publish
  job verifies every selected native archive before creating the nightly tag. See [the telemetry gates](release-playbook.md#telemetry-is-required-for-publication).
- Published as a **prerelease of BackplaneWorks/Backplane**, so it is on the releases page (marked Pre-release) and in the one feed every hub reads.
  GitHub's "latest release" (what the README's install line takes) skips prereleases, so a fresh install is still the newest stable.
- Its signed files are named `nightly-manifest.json`, `.sig`, `.keyid`, not `manifest.json*` (`update/run.rs` `NIGHTLY_SIGNED`), and 0.15.4 on read them
  as the manifest. Why: 0.15.0 to 0.15.3 call any prerelease beta. Shown a nightly with the usual names, their beta hubs would offer it, refuse its
  manifest ("the manifest's channel does not match its tag") every hour and never reach the next beta. Without those names they count it as half published
  and pass over it, so they keep getting betas and releases. Stable hubs never look at prereleases.
- Only 0.15.4 on can be on the nightly channel: 0.15.0 to 0.15.3 read a stored "nightly" as beta (0.14's name for it). Someone on 0.15.3 who wants nightlies
  installs a nightly once (its `install.sh`, from the release page), then sets the channel.
- Nothing is built when main has not moved since the last nightly; the newest 14 nightlies are kept, older ones deleted with their tags.
- The tag is made by the workflow's own token, which starts no workflow, so a nightly tag never starts a tag release (and `release.yml`'s `push.tags`
  also excludes `!v*-nightly.*`). The repository tag ruleset **Protect release tags** (`refs/tags/v*`) must exclude `refs/tags/v*-nightly.*` so
  `GITHUB_TOKEN` can push new nightly tags and prune old ones. `nightly.yml`'s plan job checks that before anything is built
  (`scripts/check-tag-ruleset.py`, #2224): a ruleset that would refuse the tag fails the run in seconds, not after the builds.

## When and where it builds

`nightly.yml` runs at 08:23 UTC (00:23 Pacific) and again at 11:41 UTC in case GitHub dropped the first (it skips scheduled runs under load; the
second builds nothing when the first built this main), or by hand from the Actions tab (`force` builds even when main has not moved; `platforms`
accepts `all` for a full multi-platform nightly, `linux` for `linux-x64` + `linux-arm64`, or `linux-x64` for a fast ~10-15 min Cloud Hub update
that skips macOS, Windows, and Android without suppressing the next scheduled full nightly).

`release.yml` builds it on the release runners, our own machines, one a target ([release-runners.md](release-runners.md)). `plan` and `prune` run on `bp-linux-ops`.
Nothing of a nightly runs on GitHub's machines, and no pull request ever runs on these.

## The checks every night

`scripts/bare-gate-nightly.sh run THREAD`, a user timer at 03:30 (`scripts/bare-gate-nightly.sh install THREAD`; docs/bare-install-gate.md):

1. the bare-install gate on a clean Boat, on the tip of main;
2. once per new nightly: `scripts/nightly-update-gate.sh` on a clean Boat box. The nightly before it is installed by its own `install.sh`, a project and a
   thread are in its home and the channel is nightly; the hub's own updater takes the new one from a loopback copy of the feed (the real signed files, under
   the names they are published with), the guard proves it; then `/hello` names the new version and commit, and the project, thread and channel are still
   there (`test/update/nightly-update.sh`).

A failure of either is a message to THREAD. By hand: `scripts/nightly-update-gate.sh` (the newest nightly from the one before it), or
`--from v0.15.4 --to v0.15.5-nightly.20261120.1`, or `--from run:ID --to run:ID` with two `release.yml` dry runs.
