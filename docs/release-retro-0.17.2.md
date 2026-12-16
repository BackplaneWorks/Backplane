# Backplane 0.17.2 release retrospective

[Backplane v0.17.2](https://github.com/BackplaneWorks/Backplane/releases/tag/v0.17.2) shipped from `78bbeb5959e2e8b384a037d3cb0e093ab8427797`. The release branch `release/0.17.2` started at `84ec211972` on origin/main. We kept the compiled KiCad pins at bp.13.6 throughout the release. The subsequent KiCad rollout on main was independent.

## Candidates

| Candidate | Commit | Evidence and changes |
| --- | --- | --- |
| RC1 | `f12c6c618f` | [Five builds, signing and four installer checks](https://github.com/BackplaneWorks/Backplane/actions/runs/49596173068) passed. Rust and OCCT cache misses contributed to a 150.8 minute Mac build. |
| RC2 | `5c7699e692` | Fixed the Windows clone fixture, FreeCAD package selection and silkscreen rule handling. [CI](https://github.com/BackplaneWorks/Backplane/actions/runs/49609261044) passed on attempt 3. |
| RC3 | `0ab2625f71` | Fixed first-frame recovery, Simulator selection, plan approvals and large text layout. [CI](https://github.com/BackplaneWorks/Backplane/actions/runs/49655018489) passed. [Packaging](https://github.com/BackplaneWorks/Backplane/actions/runs/49655784241) lost the Linux ARM64 runner. |
| RC4 | `7520c49b39` | Serialized the ARM64 Rust builds and fixed cross-probing for parts with an empty connection group. [Packaging](https://github.com/BackplaneWorks/Backplane/actions/runs/49666802310) and all three desktop upgrades passed. ARM64 took 21.2 minutes. |
| RC5 | `752f0e9679` | Fixed first Edit focus on Mac and handling of a missing board. [Mac pane testing](https://github.com/BackplaneWorks/Backplane/actions/runs/49679186235) found that the driver opened a preset switcher and tried to edit before paint. |
| RC6 | `78bbeb5959` | Changed only the Mac test driver. All 51 [Mac pane checks](https://github.com/BackplaneWorks/Backplane/actions/runs/49699743290), [CI](https://github.com/BackplaneWorks/Backplane/actions/runs/49699747162/attempts/3) and all ten [packaging jobs](https://github.com/BackplaneWorks/Backplane/actions/runs/49726686452) passed. |

## Build times and caches

Times are elapsed job minutes, excluding queue time. RC6 used the project Windows builder. The other release builders were unavailable or required hosted images. The [tag workflow](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745) used GitHub runners because the tagged commit had no green nightly on the self-hosted runners.

| Job | RC6 minutes | Tag minutes | Cache results |
| --- | ---: | ---: | --- |
| Android | [8.5](https://github.com/BackplaneWorks/Backplane/actions/runs/49726686452/job/153182807393) | [8.1](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153240605899) | Both restored Gradle and dependency caches |
| macOS ARM64 | [100.7](https://github.com/BackplaneWorks/Backplane/actions/runs/49726686452/job/153182807382) | [9.9](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153240606436) | Both hit Rust, Bun and OCCT |
| Linux x64 | [14.9](https://github.com/BackplaneWorks/Backplane/actions/runs/49726686452/job/153182807733) | [12.4](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153240606295) | Both hit Rust, Bun and OCCT |
| Linux ARM64 | [16.1](https://github.com/BackplaneWorks/Backplane/actions/runs/49726686452/job/153182806921) | [11.4](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153240606494) | Both hit Rust, Bun and OCCT |
| Windows x64 | [9.6](https://github.com/BackplaneWorks/Backplane/actions/runs/49726686452/job/153182807400) | [27.8](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153240606635) | RC6 reused local builds and missed OCCT. The tag hit Rust, Bun and OCCT. |
| Sign and package | [1.5](https://github.com/BackplaneWorks/Backplane/actions/runs/49726686452/job/153229664666) | [2.1](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153254545315) | No build cache |

The RC6 installer checks took 3.2 minutes on Windows, 5.6 on Linux x64, 5.3 on Linux ARM64 and 6.1 on Mac. The signed dry run was artifact `16972770714`. Upgrades from v0.17.1 passed on Linux x64, Windows x64 and Mac ARM64. Each test verified the signed update, the running hub and the archive commit.

## Checks and exceptions

- The Boat gate passed 5,740 hub, 1,510 client, 130 voice and 166 guard tests. The Mac mini passed 1,496 client tests. The Windows builder passed 5,550 hub tests with 77 skipped. The screenshot matrix covered 615 images across 41 screens, five window sizes and three text scales. All nine measurable rail tasks passed. The rail scorer could not observe Simulation completion. A separate Simulator suite passed 23 checks.
- The Windows UI machine opened the editor without a GPU. Testing the 3D orbit required an isolated Mesa software renderer. The STEP render used a portable FreeCAD installation to avoid overwriting an existing installation.
- The initial Mac CI archive exceeded its time limit. On attempt 2 one SolidCraft test observed the sync watcher reporting a conflict while the window was starting. The same attach test passed ten times on the mini with the CI binary, and the unsaved edit and conflict tests passed. The [retried shard](https://github.com/BackplaneWorks/Backplane/actions/runs/49699747162/job/153202097592) passed all 1,468 tests. The startup timing remains a possible source of intermittent failures.
- The release owner directed publication after the five-platform checks. Two playbook items remained open. The desktop allowed 128 inotify instances per user against a target of 1,024. The test account was ineligible for Codex, so the live Codex edit was unverified on all three desktop platforms. The live Claude edit passed on each platform.

## Publication and recovery

The GitHub API connection failed before tagging. We checked the draft, branch, local and remote tags, and existing workflows before retrying. GitHub accepted the annotated tag and reported a tag creation rule bypass. The Mac mini lost its SSH connection after uploading iOS build `202612160231`. Matching the recorded source trees to the tag and checking App Store Connect confirmed the build was valid and in beta testing without a second upload.

GitHub marked v0.17.2 as Latest on 16 December 2026 at 08:01 UTC. A connection error interrupted the initial download. After resuming the transfer, we checked all 14 public assets against their GitHub SHA-256 digests. The updater manifest passed Ed25519 verification, all four native archives contained the tagged commit, and the Android APK and App Bundle matched the release certificate. The APK reported version code `2026121607`. Both Linux archives passed the Chromium layout check. A Linux x64 installation of v0.17.1 accepted the public package over a loopback feed and restarted at `78bbeb5`.

The updater signature covers the native archive hashes. The [Mac build](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153240606436) used ad-hoc signing without notarization because the Developer ID certificate was unavailable. The [Windows build](https://github.com/BackplaneWorks/Backplane/actions/runs/49744451745/job/153240606635) skipped Authenticode signing because the Azure signing endpoint was unset.
