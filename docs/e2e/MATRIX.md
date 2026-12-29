# End-to-end matrix

Rust-only Backplane on `main`: hub `native/host`, client `native/gpui`. Results are `pass`, `fail` or `not run`. Windows cells come from GitHub's `windows-latest` runners (Windows Server 2025, 10.0.26100, no GPU: WARP) or from a Windows Server 2022 VM (its own section below, an interactive session, WARP). `pass, hub only` means the hub did it with no client involved, and `pass, part` names what ran: neither counts as a full pass. `persists, effect not proven` means the control saved and survived a restart, but nothing showed it doing anything, and that is not a pass. `wine` results sit in their own section: Wine on Boat is not Windows, and they never fill a Windows cell. A result needs evidence: a commit, the rig, and a log path or test name. `not run` says why. A Linux result never stands in for another platform.

The grids are kept by the lead. Each lane writes only its own section at the end of this file, so parallel rebases do not collide.

Other lanes own these, and their rows here are filled from their reports: onboarding, CI, `$` skills, voice and other parity additions, hub resilience.

## Release v0.15.0

Published 2026-11-08 from `d2685dbf68` (tag `v0.15.0`, branch `rc/0.15.0-3`): rc.2 (`43c39bd105`) plus the 0.14 install race fix and the import responsiveness fix. The grids below are the release's evidence: each cell names the candidate it ran on, and the lane sections under "Lane results" hold the run ids and logs. Linux x64 and Windows are from rc.3's archives (`Linux, release archive v0.15.0-rc.3`, `Windows, release archive v0.15.0-rc.3`, plus the VM's rc.2 section for rows rc.3 did not touch); Linux arm64 from `Linux arm64, release archive v0.15.0-rc.2` and the rc.3 container run; macOS from `macOS, release candidate v0.15.0-rc.2` on a macos-latest runner (rc.3 changed no client or hub row it ran, and its 0.14 path re-passed on rc.3). Phones from `iOS and push`. Published assets were checked against SHA256SUMS and the signed manifest (release.pub, key 6c899f869be656d3).

## Features

| ID | Feature | Linux x64 | Linux arm64 | macOS arm64 | Windows x64 |
|---|---|---|---|---|---|
| | **Core** | | | | |
| F01 | Hub boots on a temp home, `/hello` answers | pass | pass | pass | pass |
| F02 | Client connects; sidebar and projects load | pass | pass (26.04 X server) | pass | pass |
| F03 | Threads: create, rename, pin, archive, delete, settle, snooze, order | pass, hub only | pass, hub only | pass, hub only | pass, hub only |
| F04 | Stand-in turn streams; restart ends running turns as interrupted | pass | pass | pass | pass, part |
| F05 | Providers via stand-ins: Claude, Codex, Grok, OpenCode, Muse, Antigravity, Pi, Oh My Pi | pass, stand-ins (8 of 8) | pass on the runner's 22.04; Antigravity fails in a 26.04 container (open, 0.15.1) | pass, hub tests only | pass, part |
| F06 | Runtime modes, approvals, questions, plans | pass | pass | pass | pass |
| F07 | Queue, steer, stop, held queue resume | pass | pass | pass | pass |
| F08 | Fork, bring back, provider switch | pass | pass | pass | pass |
| F09 | Todos, context meter, drafts survive a crash | pass | pass | pass | pass |
| F10 | Inboxes, orchestration tools, subthreads panel | pass, hub only | pass, hub only | pass, hub only | pass, hub only |
| F11 | Model picker, effort, project picker, project badges | pass, hub only | pass, hub only | not run | pass, hub only |
| F12 | Git: worktree threads, checkpoints, diff, revert, commit and push, PR | pass, hub only: PR not run | pass, hub only: PR not run | pass, part: no PR | pass, hub only |
| F13 | Titles and the text generation model | pass, hub only | pass, hub only | not run | pass, hub only |
| F14 | Terminal | pass | pass | pass | pass (floating; inline not driven) |
| F15 | Attachments and image paste | pass | pass | pass | pass |
| F16 | Keybindings | pass, 12 of 12 | pass | pass, 12 of 12 | pass, 12 of 12 |
| F17 | Viewers: board, schematic, 3D, STEP | pass | pass | pass, 4 of 4 | pass, 4 of 4 |
| F18 | Browser tab | pass: embedded Chromium, 23 of 23 | pass: embedded Chromium, 23 of 23 | pass, part: frame-stream helper (no CEF on macOS) | pass, part: frame-stream helper (no CEF on Windows) |
| F19 | Bots and rooms | pass, hub only | pass, hub only | pass, hub only | pass, hub only |
| F20 | File browser and downloads | pass, hub only | pass, hub only | pass, hub only | pass, hub only |
| F21 | Reconnect, resume from sequence, outbox, long session | pass | pass | pass | pass |
| F22 | Ordering flow up to the quote; no order placed | pass: no order | pass: no order | pass | pass |
| F23 | A killed hub leaves no agent behind | pass, hub only | pass, hub only | pass | pass |
| | **Install and CAD** | | | | |
| C01 | Package installs and starts on a clean user (release archive, its install.sh or zip) | pass | pass (release smoke) | pass (release smoke) | pass (SmartScreen, Install question) |
| C02 | KiCad: Settings → CAD path, kicad-cli ERC/DRC and exports from the hub | pass | not run | pass | pass |
| C03 | FreeCAD: Settings → CAD path, STEP through FreeCAD; an agent's FreeCAD script | pass, part: no agent script | not run | pass, part: install not run | pass, part: no agent script |
| | **Remote operation** | | | | |
| R01 | Restart the hub from another machine | pass | not run | pass | pass |
| R02 | Update: channel, Check now, download, signature and checksum, swap, probation | pass, and v0.14.200 → published v0.15.0 | pass (release smoke) | pass (release smoke) | pass, and v0.14.200 → published v0.15.0 by Check now |
| R03 | Rollback after a bad update | pass | pass (release smoke) | pass (release smoke) | pass (VM, v0.14.94) |
| | **Settings: each control persists across restart and takes effect** | | | | |
| S01 | Appearance | pass, part: hub side | persists (walk) | persists, effect not proven | pass |
| S02 | Threads | pass | persists (walk) | pass, part | pass |
| S03 | Agents | pass | persists (walk) | persists, effect not proven | pass |
| S04 | Writing | pass | persists (walk) | persists, effect not proven | pass |
| S05 | CAD | pass | persists (walk) | pass | pass |
| S06 | Ordering | pass, part | persists (walk) | persists, effect not proven | pass |
| S07 | Devices | pass | persists (walk) | persists, effect not proven | pass |
| S08 | Network | pass, part | persists (walk) | persists, effect not proven | pass |
| S09 | Voice | pass | persists (walk) | persists, effect not proven | pass |
| S10 | Keys | pass, part: hub side | persists (walk) | persists, effect not proven | pass |
| S11 | Timezone | pass | persists (walk) | pass | pass |
| S12 | Usage | pass, part | persists (walk) | persists, effect not proven | pass |
| S13 | About | pass | persists (walk) | persists, effect not proven | pass |
| S14 | Privacy | pass | persists (walk) | pass, part | pass |

## 0.14 → 0.15

| ID | What | Result | Where |
|---|---|---|---|
| U01 | 0.14.1's own Update installs 0.15 on 0.14's port, a 0.14-paired phone still works, 0.14's home byte-identical | pass | rc.3 code (v0.14.110): Linux 10/10, macOS 10/10 |
| U02 | the way back: a 0.15 that dies at start, 0.14 runs again | pass | rc.3 code (v0.14.111): Linux 6/6, macOS 5 runs of 6/6 (rc.2 failed 4 of 5: the install race, fixed) |
| I20 | a large home (63 projects, 1,000 threads, 399k lines), plain and throttled past probation: never rolled back while migrating, proven after | pass | rc.3 code: 12/12 and 12/12 |
| I20-crash | 0.15 dies at 30% of the import: falls back to 0.14, the next 0.15 resumes, no id missing or twice against a clean import of the same snapshot | pass | rc.3 code: 11/11 (3 extra messages are 0.14's own, written after the snapshot) |
| I00-I14 | first-run import of every kind of 0.14 data | pass | see `0.14 import` |
| I15-I19 | progress shown and the hub responsive during the import: hub, desktop (setup and after Update), Android, iOS | pass | rc.3 (I18 Android on 017382768d, same code) |
| I16 (Windows) | the progress card on Windows | pass | rc.3, VM |

Windows 0.14 had no self-update: Windows users download the zip and import on first run.

## Pairing

Rows are the hub, columns the client. Each cell is LAN / tailnet, checks passed, on rc.2 (`43c39bd105`; rc.3 changed no pairing code). Evidence: `Pairing and remote operation`.

| Hub ↓ Client → | Linux GPUI | macOS GPUI | Windows GPUI | iOS simulator | Android emulator | Pixel 9 | iPhone |
|---|---|---|---|---|---|---|---|
| Linux | 19/19 / 19/19 (and `tailscale serve` 19/19; same machine on 127.0.0.1 19/19) | not run | not run / 17/17 | not run / 17/17 | 23/23 / 23/23 | 23/23 / not run | not run (the person) |
| macOS | 19/19 / 19/19 | same runner 19/19 (PA-M1), and on 127.0.0.1 19/19 (PA-M2) | not run / 17/17 | 17/17 / 17/17 | 23/23 / 23/23 | 23/23 / not run | not run |
| Windows | not run / 17/17 | not run | not run | not run / 15/15 | not run / 21/21 | not run | not run |

Release archive: its install.sh and guard 25/25, its GPUI client 19/19 on LAN, tailnet and `serve`, the release Android app on the Pixel 23/23, a fresh Ubuntu 24.04 install 19/19 (PA-R7). Not run: macOS client to another machine (no GUI session on the Mac mini; the runner is not on the tailnet), Windows over LAN (the VM has none with us), the Pixel over tailnet (no Tailscale on it), the real iPhone (the person, TestFlight 202611081324).

## Phones

| ID | What | iOS | Android |
|---|---|---|---|
| F06 | approval, question, plan | pass (simulator, rc.2) | pass (Pixel 9, rc.3) |
| F07 | Stop | pass | pass |
| F17 | Board, Schematic, 3D, Mech | pass | pass |
| F21 | offline, reconnect | pass | pass |
| Release build | signed and installs | TestFlight 0.15.0 build 202611081324, internal only | v0.15.0 APK and AAB, signed with 0.14.1's certificate (ef21acdb…), side id installed and paired on the Pixel |

## Push notifications

Owned by the push lane (`iOS and push`). On rc.2 (`43c39bd105`).

| ID | Feature | Result |
|---|---|---|
| P01 | APNs sender | pass, part: every alert delivered through the APNs sandbox; a background clear accepted but not delivered to the simulator |
| P02 | Uberbot-only gate | pass |
| P03 | Dedupe | pass |
| P04 | Quiet hours | pass |
| P05 | Deep link | pass (iOS; Android's tap not driven) |
| P06 | Badge | pass |
| P07 | Clear on any device | pass |
| P08 | Simulator and Pixel evidence | pass (sink 19/19, Pixel 11/11) |
| P09 | TestFlight | pass (0.15.0 build 202611081324) |

## Builders

| Platform | Builder | State on 2026-11-08 |
|---|---|---|
| Linux | desktop, `backplane`, Boat sandboxes | Builds are allowed on all three. UI rigs run on `backplane` or Boat, which have Xvfb. |
| macOS | `macOS build host` (arm64) | Rust and Xcode present. KiCad and FreeCAD not installed. |
| Windows | GitHub `windows-latest` (CI: hub, client, guard, smoke; `windows-install`; release `windows-x64`); this desktop cross-builds (`scripts/windows-check.sh --build`) | No machine of our own yet: a mini PC may come, fed from builds made here over the tailnet. |
| iOS | simulators on `macOS build host` | Real phones only with the person present. |
| Android | emulator; Pixel 9 on the desktop | Real phones only with the person present. |

## Lane results

Each lane's rows: `| ID | result | commit | rig | evidence |`.

### Linux

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| F01 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | `test/e2e/f-rows.mjs`: temp home, `/hello` 200, data/1 hello frame, BACKPLANE_AGENTS read from `/proc/<pid>/environ` |
| F02 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | real client on Xvfb+i3: sidebar, 3 threads, bots, rooms, "Connected" (`rigsh/f02.sh`, shot kept by the lane). Without a window manager the window maps 1400x900 but never presents a frame (no `first_frame`); needs a WM, `XDG_RUNTIME_DIR` is not the cause |
| F03 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | hub only, through data/1 (`f-rows.mjs`): rename, pin, settle, archive, unpin, unarchive, delete; state survives a restart. Client UI not driven; order and snooze not run |
| F04 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | hub only (`f-rows.mjs`): stand-in turn streams an assistant entry; restart with `restart.continue` on resumes it ("Continuing after the restart"), off ends it (state idle, "Backplane restarted ... during this"). Client journeys `stream`, `reconnect` ran the real client: inputs ok, frame/click budgets fail on llvmpipe, so no client pass |
| F05 | pass, hub only | cd74a90ccb | the desktop (Ubuntu, Linux 7.0 x86_64), private hub on a temp home | `test/e2e/linux-f-rows.mjs`: all 8 providers as processes on their stand-ins, each a plain turn that completes with an assistant message: Claude, Codex (`standin-codex.sh`: reply, session recorded, command shown, usage counted, next turn resumes the session, `-s read-only` under approval-required; exec has no ask protocol, so no card), Grok and OpenCode (ACP), Muse (MSP), Pi and Oh My Pi (RPC), Antigravity (its installed-path stand-in); every provider with an ask protocol also opens a permission ask that an accept answers. No model runs. |
| F06 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): approval accept/decline reach the agent as allow/deny, question answer reaches the agent, plan mode starts the agent in plan permission mode. Client (`gpui-f-rows.py`): the approval card (Allow, Allow for session, Deny) clicked with the mouse closes the ask and the agent hears allow, then deny; the question card's option closes it and the agent gets the answer; a plan-mode thread shows the plan ask. Shots `f6-*.png`. Phone (`test/e2e/pixel-f-rows.sh`, Pixel 9 `52220DLAQ001FC`, installed `dev.backplane.mobile.gpui` 0.15.0, landscape, hub of this commit through `adb reverse`): the approval card shows Allow, Allow for this session, Decline; Allow and Decline tapped on the phone reach the agent as allow and deny After a Stop, the next turn's question is drawn on the phone (Which port? with USB-C and Barrel) and Barrel tapped reaches the agent: the hub logs the `AskOpened`, pushes it to a connected client (`linux-f-rows.mjs` row `F06-ask-after-stop`) and the phone draws it. The missing question seen earlier was the rig's stand-in, which ignored the hub's interrupt and stayed in its long turn; it now answers it as the CLI does |
| F07 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): held queue (after an interrupted turn a model choice sets `thread.config.hold`; `queue.resume` clears it); steer and interrupt: `mac-hub-rows.mjs`. Client: the Stop button in the thread header interrupts a running turn (hub log shows `interrupted`, `f7-running.png`); Ctrl+. does the same (F16). Phone: Stop tapped on a running turn gives `TurnChanged interrupted` in the hub log |
| F08 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): fork, then `thread.back` queues the fork's conversation for the source as a hand-off; provider switch: `mac-hub-rows.mjs`. Client: the Fork thread button creates the fork thread (`f8-fork.png`) |
| F09 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `gpui-f-rows.py`: after one stand-in turn the Context panel shows Held now 31,780 of 200,000 (15%), Room left 168,220 and Last turn input 1,200, cache read 30,000, cache write 500, output 80, $0.0100: the stand-in's own numbers (`m-after.png`; the figures were read from the screenshot, the driver checks the panel changed and the hub logged `TurnUsage`). An unsent draft typed in the composer is back after the client process is killed and started again (`m-draft.png`). Todos: `mac-hub-rows.mjs` |
| F10 | pass, hub only | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): an agent's MCP call `thread_list` is answered by the hub; mail and subthreads: `mac-hub-rows.mjs`. The subthreads panel and the other orchestration tools are not driven |
| F11 | pass, hub only | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): `thread.modes` model, `thread.effort` and `project.rename` are logged and persisted; the model menu opens with Ctrl+M (F16, client `pick` metric). Choosing in the menus, effort and project badges are not driven with the mouse |
| F12 | pass, hub only: no PR | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub), with `mac-hub-rows.mjs`: worktree thread, status, diff, commit; two turns write files and `git.revert` to checkpoint 1 removes the second turn's file (the next turn is sent at once: the race is fixed, hub test `agents::tests::checkpoint`); commit and push to a local bare remote lands the branch; `create_pr` with no GitHub remote is refused with the reason. A real PR was not opened; the Diff page opens with Ctrl+D (F16) but its content is not judged |
| F13 | pass, hub only | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): a "New thread" is named from its first line, then by the text model (the stand-in answers `claude -p`: the wiring is proved, not a model's quality); Regenerate title replaces it |
| F14 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub) with `mac-hub-rows.mjs`: `term.open`, input, shell output frame. Client: Ctrl+J opens the floating terminal, `touch <marker>` typed with the keyboard runs in a real shell (the marker file exists), the panel redraws (`f14-typed.png`) |
| F15 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): `/attach` stores the bytes, the message carries the path, the agent is told it; the cap `files.max.mb` (default 512 MB) is checked: 60 MB accepted, 513 MB refused with 413, and with the setting at 1 MB a 2 MB upload is refused. Client: a PNG put on the X clipboard and pasted with Ctrl+V in the composer is stored as a PNG under attachments, posted with the message and the agent is told its path (`f15-*.png`) |
| F16 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `gpui-f-rows.py` with real key chords on the window: Ctrl+K palette, Ctrl+M model menu, Ctrl+B sidebar fold (main pane grew), Ctrl+P Files, Ctrl+D Diff, Ctrl+J terminal, Ctrl+2 second thread, Ctrl+Shift+H performance overlay, Ctrl+Shift+U uberbot, Ctrl+N new thread (`ThreadCreated`), Ctrl+. stop (`interrupted`), Ctrl+Shift+S settle (`ThreadSettled`). Judged by hub events, client metrics or changed pixels; rebinding in Settings and the macOS Cmd forms are not driven |
| F17 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `gpui-f-rows.py` on a seeded KiCad board and STEP part: the Board, Schematic, 3D and Mech pages draw (thousands of non-background pixels, shots `v-*.png`), the mouse wheel changes each view and a left-button drag pans (3D: orbits) it. Hub side: `mech.render` writes the four PNG views. Frame budgets are not judged (llvmpipe: software rendering); which shape each page shows was checked by eye on the shots. Phone: Board, Schematic, 3D and Mech pages draw on the phone and a one-finger swipe changes each (pan, orbit); pinch zoom is not driven (adb has no two-finger gesture). Latest phone run: 3D stays blank on the app installed at 16:31:56 (another lane's install, after the first run on the 16:16:56 build, where all four pages drew); Board, Schematic and Mech still draw and respond. The desktop client draws 3D on the same hub, so it is the phone's 3D page or that build, not the hub: left to the viewer lane. Phone check hardened: a page counts only when it is bright, still without a touch and the right thing (the board's 3D page green; the Mech page the grey part, and different from the 3D page), and a swipe changes it. The Pixel rerun passes all four pages (`pixel-f-rows.sh`; the app now refuses a loopback-only invitation, so the invitation also names the LAN address and the phone pairs through the `adb reverse` tunnel) |
| F18 | pass | e3d6c8be3b | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/cef/cef_e2e.sh`, 23 of 23, on a build of this commit: page loads and paints, real X click and typing reach the page, the hub's preview tools read it and are refused while the person drives, lease and screencast, phone tap, file dialog, DevTools, a download lands in the person's Downloads folder, teach mode records a native click in the hub's draft, a `window.open` popup loads and has its opener, 30 fps in software GL. Fixed on the way: a window the page opens was left paused for a debugger by the helper's attach (tools/browser/src/resume.ts), and a download the helper's DevTools named is now brought to Downloads by the client (`bring_to_downloads`, unit test); the check for teach read a draft file that no longer exists |
| F19 | pass, hub only | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): `bots.say` runs the bot's turn on the stand-in and its answer is posted; create and room: `mac-hub-rows.mjs`. The rooms UI is not driven |
| F20 | pass, hub only | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): `/files/get` returns the file as an attachment, `/files/zip` a zip, a path outside the project gets 400 and a request with no token 401; list, dir, read: `mac-hub-rows.mjs`. The file browser page opens with Ctrl+P (F16) but its rows are not judged |
| F21 | pass | b1650c35e7 | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `test/e2e/linux-f-rows.mjs` (hub): the same message id sent twice posts one message; 150 messages survive a hub restart and a fresh connection from since=0 replays them. Client: the hub stopped and started again on the same home, the status line changes while it is down and a message typed in the window afterwards reaches the new hub process (`f21-*.png`). Phone: the hub was killed (the phone shows its offline banner with a Hub button), started again on the same home, and a message sent from the phone reached the new hub process |
| F22 | pass: no order | e3d6c8be3b | the desktop (Ubuntu, Linux 7.0 x86_64, llvmpipe), private hub on a temp home with stand-in agents, GPUI client on a private Xvfb+i3 with real X input (`test/e2e/gpui-f-rows.py`) | `linux-f-rows.mjs` (hub) and `gpui-f-rows.py` (client): on a buy thread the agent offers `mfg/o1`, the client shows the files card (Send, Not now), nothing is POSTed to the stand-in order server before Send, Send pressed with the mouse uploads and the quote card follows (the order panel shows Details, Files, Quote, then Pay as the current step, and says the quote has something to fix: the stand-in quote lacks fields). The server saw no pay or buy request. Shots `f22-*.png` |
| C01 | not run | 37c30e1cf8 | - | no package or clean-user install made |
| C02 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL), KiCad 10.0.8 from ppa:kicad/kicad-10.0-releases | `test/e2e/cad-rows.mjs`: `kicad.path` set, CAD page reads "version 10.0.8 · /usr/bin/kicad-cli", hub ran ERC+DRC (`review.checks`: ERC 43, DRC 23 warnings) and exports (`review.release`: gerbers, bom, cpl, pdf, step). Needed fix: the page never showed the CLI (landed meanwhile as 7e6eb6ff7a by the macOS lane). KiCad 7 from apt has no `sch erc`/`pcb drc`: checks fail there |
| C03 | fail | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL), FreeCAD 1.1.4 AppImage | hub meshes a STEP with FreeCAD only (`BACKPLANE_STEP2GLB=off`, wrapper logged the call; renders written; FreeCAD hidden: "could not mesh"; script run + STEP export via freecadcmd ok, `rigsh/c03.sh`, `c03b.sh`). Fails the row as written: Settings > CAD has no FreeCAD path control, only `BACKPLANE_FREECAD` or PATH |
| S01 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | appearance: 2 chips applied + persisted (`test/e2e/settings-walk.mjs`); theme effect in the client not checked |
| S02 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | threads: 29 chips and the webhook address applied + persisted; effect proven for `restart.continue` (F04 both ways), not for the others |
| S03 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | agents: provider, model, thinking, fallback chips stored and persisted; effect on a turn not proven |
| S04 | pass | cd74a90ccb | the desktop, private hub with stand-ins that log their argv | `linux-f-rows.mjs`: Settings > Writing has an effect: with the writing model `sonnet` the title call runs `claude -p --model sonnet` and the title comes back from it; with the writing provider `codex` the call goes to `codex exec -m gpt-6-luna`; both cleared, Haiku again. A real bug before: `text.provider` and `text.model` never reached the agents' state (fixed `23c592646c`). |
| S05 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | cad: `kicad.path` Set stored, persisted, run by the hub (C02); `kicad.ipc` chip stored. The page showed "checking"/"not found" whatever was installed until 7e6eb6ff7a. No FreeCAD control (see C03) |
| S06 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | ordering: `order.enabled`, `order.estimates` applied + persisted (the estimates chips vanish while ordering is off, by design); effect on Buy it not driven |
| S07 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | devices: Add a device makes an invitation row; pairing itself is the pairing lane |
| S08 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | network: update channel chips stored + persisted; no update run (R lanes) |
| S09 | fail | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | voice: not in the hub menu (hub lists 12 of the client's 14 pages; `present/settings.rs` PAGES has no voice) |
| S10 | not run | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | keys: page opens; Save of a key not walked |
| S11 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | timezone: Set Europe/Helsinki shown on the page, stored, persisted |
| S12 | fail | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | usage: not in the hub menu (same as voice) |
| S13 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | about: one read-only row with the version; no controls |
| S14 | pass | 37c30e1cf8 | Boat bx_vnxbr9nr (Ubuntu 24.04, 4 vCPU, software GL) | privacy: Off applied; On did NOT re-enable (the chip sent `setting.set`, which the hub refuses for `telemetry.share=on`; no client sent `telemetry.choice`). Fixed in efa3eb26df and the presenter whitelist; Reset id applied + persisted |

### Linux, release archive v0.15.0-rc.3

The third release candidate: commit `d2685dbf68` (branch `rc/0.15.0-3`), dry run 42523148512. Same method as rc.2: `install.sh` (filled in from `deploy/install.sh.in`) installs the archive into a private prefix, home and port under the guard, and the drivers (from `edb2690f3d`) run against the installed hub, client, assets, CEF runtime and browser helper. The archives were never published; the copies are deleted.

**x64** (`archive-linux-x64`, sha256 `7e32bd8e1427…`; desktop, Pixel 9 for the phone rows):

| driver | ok | fail | not run |
|---|---|---|---|
| install | 1 | 0 | 0 |
| hub rows (the import fix touches the hub) | 32 | 0 | 0 |
| settings walk | 1 | 0 | 0 |
| client rows | 13 | 0 | 0 |
| CEF | 23 | 0 | 0 |
| phone rows | 6 | 0 | 0 |

**Import progress card (I15, I16)**, `test/import014/progress.sh` on the archive's own `backplane-hub` and `backplane-gpui` (a 0.14 home of 50 projects, 5,000 threads, 295,076 events, 101 MB, imported slowly so it can be watched; a private Xvfb :271 with i3, real clicks): both ways it begins pass 10 of 10. Setup (Count, then Import): the desktop showed the card at once and it moved between two looks, `/healthz` said migrating with a fold held and status ok, progress moved at least every 2 s (longest wait 0.58 s), `/hello` answered within 1 s every time, the summary (51 projects, 5,003 threads, 195,003 messages, 295,076 events) was right, Continue saved that it was seen, and the imported uberbot stayed asleep. After 0.14's Update (`BACKPLANE_IMPORT_AUTO`): the same 10, longest progress wait 0.59 s. (An earlier attempt here failed 5 checks only because the import lane's own run used the same X display :247 at the same time and the two windows tiled side by side; the script now refuses a display in use.)

**arm64** (`archive-linux-arm64`), GitHub's `ubuntu-22.04-arm` runner with the steps run inside an `ubuntu:26.04` container (`e2e-linux.yml -f image=ubuntu:26.04`, runs 42525200603, 42526005550, 42527367965):

| driver | ok | fail | not run |
|---|---|---|---|
| install | 1 | 0 | 0 |
| hub rows | 31 | 1 | 0 |
| settings walk | 1 | 0 | 0 |
| client rows | 13 | 0 | 0 |
| CEF | 23 | 0 | 0 |
| phone rows | 0 | 0 | 1 (no phone on a runner) |

The client rows pass on arm64 once the X server is newer: on the runner's own Ubuntu 22.04 (Xvfb 21.1.4, Mesa 23.2) the client's window came out black in every screenshot (6 of 13 client rows then failed, see the rc.2 arm64 section); in the 26.04 container (Xvfb 21.1.22, Mesa 26.0) all 13 pass. So the black window was the old X server, not the arm64 client. One hub row fails there on all three runs: `F05-antigravity` (the permission turn opened its ask and the ask was accepted, but the turn still shows as running after 60 s; the plain turn, the other seven providers and every other hub row pass). It passes on the 22.04 runner and on x64, and the Antigravity stand-in is a Python script, so it is most likely the stand-in under 26.04's Python, not the hub; the hub row logs (`hub.log`, `fake.log`) hold no trace of the stand-in's turn, so the cause is open.

### Linux, release archive v0.15.0-rc.2

The second release candidate: commit `43c39bd105` (branch `rc/0.15.0-2`), dry run 42509812215, `archive-linux-x64` (sha256 `920f99532260…`; the archive's COMMIT file says `43c39bd105`). Installed by `install.sh` into a private prefix, home and port with the guard running its hub; the rows use the installed hub, client, assets, CEF runtime and browser helper. One command: `scripts/e2e-linux.sh --archive <tar.gz>` with the phone, driver scripts from `fe0411c214` (main after the RC; the Linux drivers are the ones rc.1 ran). Run 2026-11-08 18:56 UTC on the desktop, llvmpipe (frame budgets are not judged). The archive was never published or uploaded; the copies are deleted.

| driver | ok | fail | not run |
|---|---|---|---|
| install | 1 | 0 | 0 |
| hub rows (`linux-f-rows.mjs`: F01-F22 hub halves, F05 on all 8 providers, S04) | 32 | 0 | 0 |
| settings walk (89 controls on 11 pages, 34 re-read after a hub restart) | 1 | 0 | 0 |
| client rows (`gpui-f-rows.py`, installed client, real X input) | 13 | 0 | 0 |
| CEF (`cef_e2e.sh`, the archive's own runtime and browser helper) | 23 | 0 | 0 |
| phone rows (`pixel-f-rows.sh`, Pixel 9, one lock for the whole run) | 6 | 0 | 0 |
| checkpoint stall (`ckpt-stall.mjs` against the installed hub, a `git` slow by 10 s at `write-tree`) | all ok | 0 | 0 |

The checkpoint stall that blocked rc.1 is gone in rc.2: while turn 2 waits for turn 1's 10 s end capture (the "Saving the last turn's checkpoint…" activity appears after 2 s), a second client's `setting.set` and `threads.list` answer in 21 ms, so do the same client's (they took about 18 s on rc.1's code), a turn on another thread starts in 21 ms and the setting is written; turn 2's own reply comes at once and its agent starts after the capture. Stop during the wait and a failed start after it are covered by the hub tests `stop_while_a_turn_waits_for_the_checkpoint_cancels_the_start` and `a_failed_start_after_the_wait_is_shown_as_a_failed_turn_with_its_reason`.

### Linux arm64, release archive v0.15.0-rc.2

The same candidate (`43c39bd105`, dry run 42509812215) on its `archive-linux-arm64` (sha256 `b8893344319f…`), on GitHub's `ubuntu-22.04-arm` runner (aarch64, 4 cores, Ubuntu 22.04, Mesa 23.2.1 lavapipe, Xvfb 21.1.4, system packages), by `.github/workflows/e2e-linux.yml` (run 42520689106, drivers from `3669a1c4dc`): `install.sh` installs the archive into a private prefix, home and port under the guard, then `scripts/e2e-linux.sh --archive` runs the drivers against the installed files. No phone. Artifacts deleted afterwards.

| driver | ok | fail | not run |
|---|---|---|---|
| install | 1 | 0 | 0 |
| hub rows (`linux-f-rows.mjs`) | 32 | 0 | 0 |
| settings walk | 1 | 0 | 0 |
| client rows (`gpui-f-rows.py`) | 6 | 7 | 0 |
| CEF (`cef_e2e.sh`, the archive's own runtime) | 23 | 0 | 0 |
| phone rows | 0 | 0 | 1 (no phone on a runner) |

The hub, the Settings walk and CEF all pass on aarch64 as on x64: the archive's hub, client, voice helper, CEF runtime and browser helper run there. The client rows are not a pass: the 7 that fail are the rows judged from what the window draws (F09 meter and draft, F15 paste, F16 chords, F17 viewers, F21 reconnect, F22 card), and on this runner's Xvfb the client's window is black in every screenshot, while the client itself runs (its own metrics log the GPU, the first frame, "Connected", and `ctrl m`, `ctrl b`, `ctrl n` act). The 6 rows judged from the hub's log pass (F06 cards, F07, F08, F14 terminal). The cause is open, not a client bug shown: ImageMagick 6's `import` returns black for any root there (a plain red one too), so the rig now reads the screen with `xwd` when `import` is black, which draws the i3 bar but still not the Vulkan window; no Mesa window-system variant tried (`MESA_VK_WSI_DEBUG=sw`, `noshm`, `linear`, GLX) changed it (`test/e2e/xprobe.sh`, probe runs 42518770734 to 42520455391). (Settled with rc.3: a newer X server in an `ubuntu:26.04` container draws it, see that section.) Found and fixed on the way (in the drivers, not the product): the runner has no git identity (the push row), a 1.5 s fixed wait after a revert was too short on a slow runner, and the input-latency bound is 1500 ms there (`E2E_SLOW`) instead of 400 ms.

### Linux, release archive v0.15.0-rc.1

The release candidate: commit `8976e8deb7` (branch `rc/0.15.0`), dry run 42482640273, `archive-linux-x64` (sha256 `69989ca64c40…`; the archive's COMMIT file says `8976e8deb7`). Installed by `install.sh` into a private prefix, home and port with the guard running its hub; the rows use the installed hub, client, assets, CEF runtime and browser helper. One command: `scripts/e2e-linux.sh --archive <tar.gz>` with the phone; driver scripts from `b0672a0150` (identical to the RC's for `scripts/e2e-linux.sh`, `test/e2e` and `test/cef`). Run 2026-11-08 13:28 UTC on the desktop, llvmpipe (frame budgets are not judged). The archive was never published or uploaded; the copies are deleted.

| driver | ok | fail | not run |
|---|---|---|---|
| install | 1 | 0 | 0 |
| hub rows (`linux-f-rows.mjs`: F01-F22 hub halves, F05 on all 8 providers, S04) | 32 | 0 | 0 |
| settings walk | 89 controls on 11 pages, 0 not applied; the 34 re-read after a hub restart all kept their value | 0 | 0 |
| client rows (`gpui-f-rows.py`, installed client, real X input) | 13 | 0 | 0 |
| CEF (`cef_e2e.sh`, the archive's own runtime and browser helper) | 23 | 0 | 0 |
| phone rows (`pixel-f-rows.sh`, Pixel 9, one lock for the whole run) | 6 | 0 | 0 |

Every row passes on the release candidate's archive: the three Voice chips of v0.14.93 apply now, S04 Writing has its effect, and the phone rows (F06 allow, decline and question, F07 stop, F17 viewers, F21 reconnect) pass. linux-arm64 is the remote-op lane's release smoke (GitHub's ubuntu-22.04-arm runner), not this suite.

### Linux, release archive v0.14.93

The same Linux rows against the release archive, not a dev build: dry run 42451126435 (`archive-linux-x64`, sha256 `efabbd8a883b…`, COMMIT file `2958b9046a`), installed by `install.sh` (filled in from `deploy/install.sh.in` with the archive's sha256) into a private prefix, home and port, the guard running its hub. The rows then use the installed hub, client, assets, CEF runtime and browser helper. One command: `scripts/e2e-linux.sh --archive <tar.gz> --no-phone`; driver scripts from `67fc7928ee`'s tree. The archive was never published or uploaded; the copies are deleted.

| Row | Result | Evidence |
|---|---|---|
| install | pass | `install.sh` with `BACKPLANE_ARCHIVE`: the guard started the installed hub on its private port and `/hello` answered; the archive holds `backplane-hub`, `backplane-gpui`, `backplane`, `backplane-browser`, `backplane-step2glb`, `backplane-voice`, `libcef.so`, `icudtl.dat`, `resources.pak`, `v8_context_snapshot.bin`, `locales/`, `assets/`, `COMMIT`: nothing a dev build has beside it is missing |
| F01-F04, F06-F15, F17, F19-F22 (hub rows) | pass | `linux-f-rows.mjs` on the installed hub: 29 of 30 rows ok, including `mech.render` through the shipped `backplane-step2glb` |
| F05 | pass, 6 of 7 providers; Codex not run | Claude, Grok, OpenCode, Muse, Pi, Oh My Pi and Antigravity on their stand-ins as processes (a plain turn, a permission ask answered); Codex has no process-level stand-in: its in-process tests cover it |
| S04 | **fail** | the archive predates the Writing fix: `text.provider` and `text.model` never reached the agents' state, so Settings > Writing changed nothing (the title and summary calls always ran `claude -p --model claude-haiku-5-5`). Fixed on main by `23c592646c`; the release candidate must contain it |
| settings walk | 3 not applied | 86 of 89 controls apply, and the 34 re-read after a hub restart all kept their value. Not applied: Voice > Speech to text `local` and `cloud`, Voice > Local model `parakeet-v3` (the value is logged, the page does not show it lit). The same three on a dev build, so not an archive defect: the voice lane's S09 |
| F06-F08, F09, F14-F17, F21 (client rows) | pass | `gpui-f-rows.py` with the installed client and its assets: 13 of 13, real X input on a private Xvfb with i3 |
| F18 | pass | `cef_e2e.sh` with the archive's client, CEF runtime and browser helper: 23 of 23 (page paints, input, download lands in Downloads, teach, popup with its opener, 30 fps in software GL) |
| phone | not run | no Pixel run on the archive (the suite ran with `--no-phone`) |
| linux-arm64 archive | not run | no arm64 Linux machine: the Boat sandboxes are x86_64 (checked with `uname -m` on a probe sandbox, deleted) and the desktop is x86_64 |

Two things this run fixed in the rig, not the archive: the CEF script looked for an Xvfb at a path that no longer exists, and counted the stand-in's duplicated log lines as separate calls.

### macOS

Hub-only rows drove the hub over its websocket with stand-in agents; no client ran (no window may open on the console session). Hub test suite on macOS: green after the fixes below (1919 passed, 0 failed, 7 ignored; `~/bp-e2e/logs/test-host.log`).

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| F01 | pass, hub only | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: GET /hello 200 CBOR, stand-ins only checked with `ps eww` (no /proc) |
| F02 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | no window may open on the console session (lead, 2026-11-06): GUI not run; the GPUI client builds on the Mac (`~/bp-e2e/dist/backplane-gpui`) but has no headless mode |
| F03 | pass, hub only | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: rename, pin, unpin, reorder, settle, unsettle, snooze, archive, unarchive, delete each logged |
| F04 | pass, hub only | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: stand-in turn streams (live deltas, assistant message, turn ends); with `restart.continue` off a hub restart leaves the running turn `interrupted` (default on: resumes it) |
| F05 | pass, hub tests only | b3ecb1d730 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | in-process hub tests with stand-in CLIs on macOS: `cargo test --release --bin backplane-hub providers` 149 passed (Claude, Codex, Grok, OpenCode, Muse, Antigravity, Pi, Oh My Pi), `~/bp-e2e/logs/test-host.log`. No process-level run of each provider through a websocket, no client |
| F06 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | needs ask/plan stand-in modes and the client |
| F07 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: steer-on-send and interrupt pass; the held queue (TurnQueued, queue.resume) was not reached: the message went into the running agent. Client half not run |
| F08 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: fork and provider switch accepted; `thread.back` refused on a non-fork. Bring back and the client half not run |
| F09 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: todos.edit logged. Context meter and drafts surviving a crash are client state: no window may open on the console session (lead, 2026-11-06): GUI not run |
| F10 | pass, hub only | b3ecb1d730 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: mail.send and mail.list, subthread create, detach, reparent all logged. Orchestration tools called by an agent and the subthreads panel: not run |
| F11 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | no window may open on the console session (lead, 2026-11-06): GUI not run |
| F12 | pass, part: no push, PR or checkpoint revert | b3ecb1d730 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: worktree thread (branch `backplane/...`), files.op write, git.status shows the new file, git.diff, git.act commit (git log shows the message), history.refs. Revert, push and PR not run (no remote, no GitHub) |
| F13 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | needs the text model; no real model turns |
| F14 | pass, hub only | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: `term.open`, input `echo bp-mac-term-$((40+2))`, shell output frame with 42 seen (pty on macOS) |
| F15 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | attachments and image paste are client side: no window may open on the console session (lead, 2026-11-06): GUI not run |
| F16 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | no window may open on the console session (lead, 2026-11-06): GUI not run |
| F17 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | no window may open on the console session (lead, 2026-11-06): GUI not run. Hub side: `mech.render` drew iso/front/top/right PNGs of a STEP on the Mac |
| F18 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | no window may open on the console session (lead, 2026-11-06): GUI not run |
| F19 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: bots.create x2 and bots.room logged (BotSet, RoomSet). Bot turns and the rooms UI not driven |
| F20 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: files.list, files.dir, files.read answered. Browser UI and downloads: no window may open on the console session (lead, 2026-11-06): GUI not run |
| F21 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: a join with `since` gets log frames. Outbox and long session not run |
| F22 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | order flow needs the client and the order server |
| F23 | pass | b3ecb1d730 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/mac-hub-rows.mjs` on the Mac, log `~/bp-e2e/rows/`: stand-in agent pid alive, hub SIGKILLed, agent gone within 8 s (watcher process, `agents/proc.rs` `reaper`); unit `a_killed_hub_leaves_no_agent_behind` passes on macOS too (kills the group, grandchild included) |
| C01 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | no package built or installed on a clean user; binaries run from `~/bp-e2e/dist` |
| C02 | pass | b3ecb1d730 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | KiCad 10.0.8 in `~/Applications/KiCad/KiCad.app`, PATH=/usr/bin:/bin. Hub publishes `kicad.cli`; `review.checks` ran ERC and DRC (43 and 23 warnings); `review.release` (publish false) exported gerbers, board PDF, schematic PDF, BOM, CPL and STEP through kicad-cli into `.backplane/releases/v0.1` (`~/bp-e2e/cad5.sh`) |
| C03 | pass, part: install not run (FreeCAD 1.1.4 was already in `~/Applications`) | f06b78ce41 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | FreeCAD 1.1.4 in `~/Applications`. `test/e2e/mac-c03.mjs` (node), with `BACKPLANE_STEP2GLB=off` so FreeCAD is the only mesher and a wrapper in place of freecadcmd that logs each call: no `freecad.path` -> the page note shows the app's freecadcmd and `mech.render` writes 4 renders, wrapper not called; fpath typed + Set (`freecad-path`) -> `freecad.path` stored, note shows that path, `mech.render` starts the wrapper (logged) and writes 4 renders; a path that does not run -> the note shows the program the search found ("not found at that path" is only for when nothing is found), renders still written, wrapper not called; after a hub restart the stored path is used again (wrapper called). What an agent is told (`test/e2e/mac-c03-agent.mjs`): a stand-in agent wrote out its arguments (the system prompt) and environment and ran the FreeCAD named in the prompt with `--version`. No setting: the prompt names the app's freecadcmd and it printed `FreeCAD 1.1.4`; `freecad.path` set to the wrapper: the prompt names the wrapper, the wrapper logged `--version` and the real FreeCAD answered; a path that does not run: the prompt names the normal search result (before this fix it named the broken path, so the agent could not run FreeCAD; fixed by `told_freecad` in kicad/stepglb.rs, with a test) |
| S01 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S02 | pass, part: files.max.mb and restart.continue effects proven; the rest persist only | 6e44184379 | macOS build host macOS 26.5 arm64, hub release build, no window | threads: 29 controls applied + persisted. Effects: restart.continue (F04); `test/e2e/mac-effects.mjs` (node, hub only): with files.max.mb=1 a 2 MB POST /attach is refused 413 `upload.cap` before the body is sent and nothing is stored, a 0.5 MB one is stored; raised to 3, the 2 MB upload is stored |
| S03 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S04 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S05 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Linux walk is not finished and reads /proc; the hub now publishes the CAD info the page shows (C02/C03) |
| S06 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S07 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S08 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S09 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S10 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S11 | pass | 6e44184379 | macOS build host macOS 26.5 arm64, hub release build, no window | timezone: `test/e2e/mac-effects.mjs` (node, hub only): `setting.set person.tz` (now routed through zone.set, so the rule is stored with the zone; before, the time came out in machine time) for Asia/Tokyo, America/New_York, Europe/Helsinki; the hub's person_timezone tool, called as a bot's agent, reports that zone, offset and the local hour (matches the clock in that zone), and a daily 09:30 routine's next fire is 09:30 in that zone's offset (+09:00, -05:00, +02:00) |
| S12 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S13 | not run | 489505f966 | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | the Settings script of the Linux lane (settings-walk.mjs) drives the hub view over /proc-based helpers and was not given to this lane; GUI not run |
| S14 | pass, part: nothing is sent in any state | 6e44184379 | macOS build host macOS 26.5 arm64, hub release build, no window | privacy: `test/e2e/mac-effects.mjs` walked Off (`setting.set`, stored off), On via `setting.set` (refused on purpose, `reserved` in settings/telemetry.rs: a stale click must not re-enable; stays off), On via `telemetry.choice` with the page's token (what the On button sends; stored on). The hub opened no non-loopback connection over 10 s in Off or On. This build has no sender or endpoint (`may_send` is always false), so the choice shows only in what is stored |

### macOS, GitHub macos-latest runner (logged-in GUI session, a 1024x768 virtual display)

Workflow `e2e-macos.yml` (dispatch only): the hub rows from a build of the checkout (`hub` job), the client rows either from the release archive installed with its own `install.sh` (`client` job, v0.14.93 from dry run 42451126435) or from a build of the checkout (`client-src`). The client is driven with real input (`cliclick`, Quartz wheel events, a real clipboard) and screenshots (`screencapture`) by `test/e2e/gpui-f-rows-mac.py`; a row passes from the hub's log, the client's metrics or pixels. Nothing opens a window on macOS build host.

| ID | Result | Run | Rig | Evidence |
|---|---|---|---|---|
| F01, F03, F04, F07-F10, F12, F14, F19-F21, F23 (hub) | pass, hub only | 42472527483 | macos-latest, hub built from the checkout | `mac-hub-rows.mjs`: 15 checks, 0 FAIL; F23 a killed hub leaves no agent |
| S01-S14 (hub) | persists, effect proven for files.max.mb, person.tz, telemetry, restart.continue, agent.provider/model, update.channel, order.enabled | 42472527483 | same | `settings-walk.mjs` 89 controls, 0 not applied, 0 persist failures; `mac-effects.mjs` 7 of 7 |
| C02 | pass, part | 42472527483 | same, KiCad 10.0.7 by brew cask | the hub ran ERC + DRC and the exports (gerbers, bom, cpl, step, pdfs); one sub-check failed: the CAD page named `/opt/homebrew/bin/kicad-cli`, not the app path set in `kicad.path` (not explained) |
| C03 | pass, part: install not run | 42472527483 | same, FreeCAD 1.1.4 by brew cask | `mac-c03.mjs` 4 of 4 and `mac-c03-agent.mjs` 3 of 3: the path control is used by the hub and told to agents |
| F02 | pass | 42474003421 (archive), 42471112134 (source) | macos-latest, real client window | first frame, usable, project and 3 threads, "Connected" (f02.png) |
| F06 | pass on a source build; archive: approval pass, question/plan row stopped | 42471112134; 42474003421 | same | approval card Allow and Deny reach the agent; question and plan cards (screenshots kept). On the archive the question card did not open in time in 42474003421 (it passed in 42453710270) |
| F07 | pass on a source build and in 42454941978; archive fail in 42474003421 | 42471112134 | same | the Stop button ends the turn in the hub log |
| F08, F14 | pass | 42474003421 | same | fork button creates a thread; the floating terminal runs a typed command in a real shell |
| F09 | pass | 42474003421 | same | the Context panel changes after a counted turn; an unsent draft survives killing the client |
| F15 | pass on a source build and in 42454941978; archive fail in 42474003421 | 42471112134 | same | a PNG on the real clipboard pasted, stored, and named to the agent; in 42474003421 the agent's turn line did not show the path within 30 s |
| F16 | pass, 12 of 12 | 42474003421 (archive), 42458427024 | same | palette, models (Ctrl+M), sidebar, files, diff, terminal, thread 2, performance, uberbot, new, stop (Ctrl+.), settle; each judged by pixels or the hub log. Other runs: one key flaked (files, diff, uber or stop) |
| F17 | pass, 4 of 4 viewers | 42474003421 (archive), 42469212549 | same | Board, Schematic, 3D, Mech drawn; wheel and drag change them (Mech needs FreeCAD; the viewer says so when it is missing). Mech pan flaked in 42471112134 |
| F18 | pass, part: frame-stream helper | 42471112134 | same, source build | page loads and paints from the helper's frames; a real click, typing, wheel scroll and a popup (loaded, has its opener) reach the page; the download link is followed and the server sends the attachment, but no file lands (known missing: a download the person starts is not kept in frame mode). Release archive v0.14.93: fail: the Browser tab never fetched a frame ("hub unreachable: failed to lookup address information"): the poller dialled the whole URL as a host name; fixed in 4deeea2ee2 (run 42474003421: the hub never made a frame) |
| F21 | pass on a source build | 42471112134 | same | the hub restarted on the same home: the status line changed while down, and a message typed after reconnecting reached the new hub. Archive: fail in 42474003421 (status check) |
| F22 | pass on a source build | 42471112134 | same | files card, Send, quote card; nothing paid. Archive: fail in 42474003421 |


### macOS, release candidate v0.15.0-rc.1 (commit 8976e8deb7), macos-latest runner

The darwin-arm64 archive of release dry run 42482640273, installed with that run's own `install.sh` (`test/e2e/mac-install-archive.sh`), on a runner with a logged-in GUI session (a 1024x768 virtual display). The hub rows, effects, C03, the CAD rows and the Settings walk run against the installed hub; the client rows drive the installed client with real input (`cliclick`, Quartz wheel events, a real clipboard) and `screencapture` (`test/e2e/gpui-f-rows-mac.py`). Workflow `e2e-macos.yml`, dispatch only. Passes: 42485912897, 42488217505, 42489602486 (the last is the one cited below).

| ID | Result | Run | Evidence |
|---|---|---|---|
| F01, F03, F07-F10, F12, F14, F19-F21, F23 (hub) | pass, hub only | 42489602486 | `mac-hub-rows.mjs`: 15 of 15 |
| F04 (hub) | **fail on rc.1** | 42484353067, 42485912897 (fail), 42488217505, 42489602486 (pass only through a retry) | the hub stops answering for 20-40 s after the second turn starts: `setting.set restart.continue=off` got no reply (3 tries of 15 s), was never logged, and the restart then continued the turn. The log shows `ActivityLogged checkpoint "Saving the last turn's checkpoint…"` and the next event 22-37 s later; the change that adds that line is f8980e8295 (a turn that waits for the earlier checkpoint says so). Release blocker, with the Linux lane for rc.2. The row now makes one write and records a stall as a fail |
| S01-S14 effects (hub) | pass | 42489602486 | `mac-effects.mjs` 7 of 7 (files.max.mb, person.tz, telemetry, agent provider/model, update.channel, order.enabled); `settings-walk.mjs` 89 controls, 0 not applied, 0 persist failures |
| C02 | pass | 42489602486 | the hub ran ERC + DRC and the exports (gerbers, bom, cpl, step, pdfs) with the app's `kicad-cli`; the CAD page names the CLI that was set (5 of 5 checks). The earlier "page shows /opt/homebrew/bin/kicad-cli" was my check reading the page before the hub republished it after the setting: `/opt/homebrew/bin/kicad-cli` is only a symlink to the app's binary, and the setting wins over PATH |
| C03 | pass, part: install not run | 42489602486 | `mac-c03.mjs` 4 of 4, `mac-c03-agent.mjs` 3 of 3 (FreeCAD 1.1.4 by brew cask): the path control is used by the hub and told to agents |
| F02, F09, F15 | pass | 42489602486 | sidebar and threads, Context panel and drafts, a pasted PNG named to the agent |
| F06 | pass | 42489602486 | approval Allow and Deny, the question card, the plan card, each reaching the agent |
| F07, F08 | pass | 42489602486 | Stop ends the running turn; Fork creates a thread |
| F14 | pass | 42494679347 | the floating terminal: one Return after the typed command ran it. The earlier failures (once in 42489602486, the rc.1 first pass) were the runner's input tool: `F14X`, 80 trials with a recording relay between the client and the hub: `cliclick kp:return` reached the client 19 of 40 times, a Quartz key pair 40 of 40, and every Return the client got was run by the shell (59 of 59). So nothing is lost in the client, the hub or the PTY; the driver now sends Return as a Quartz pair and presses once |
| F16 | pass, 12 of 12 | 42489602486 | palette, models, sidebar, files, diff, terminal, thread 2, performance, uberbot, new, stop, settle |
| F17 | pass, 4 of 4 | 42489602486 | Board, Schematic, 3D, Mech drawn; wheel and drag change each |
| F18 | pass, part: frame-stream helper | 42489602486 | no CEF on macOS: the page loads and paints from the helper's frames; real click, typing, wheel, popup (loaded, has its opener), a download that lands in `~/Downloads` and the hub's downloads folder, and a click after the download. A lost click on the link was taken at -24 px from the centre of its visible colour (the link sits at the bottom edge of the frame) |
| F21, F22 | pass | 42489602486 | hub restart and reconnect; the files card, Send and the quote card (nothing paid) |

One run of the client rows was clean on every row: 42494679347 (CAL, F02, F06 approval, question and plan, F07, F08, F09 meter and draft, F14, F15, F16 12 of 12 keys, F17 4 of 4 viewers, F18 page, click, type, scroll, popup, download and input after it, F21, F22), with the driver's Return fixed and no message ever re-sent. The earlier passes 42485912897, 42488217505 and 42489602486 each had one failing row (F18 download; F16, a bug in my retry; F14, the input tool). The hub rows' last run, 42489602486, was clean except that F04 passed only through a retry; F04 is the hub's stall (above), for rc.2.

### macOS, release candidate v0.15.0-rc.2 (commit 43c39bd105), macos-latest runner

The darwin-arm64 archive of release dry run 42509812215, installed with that run's own `install.sh` (`test/e2e/mac-install-archive.sh`; the installed COMMIT is 43c39bd105), on a runner with a logged-in GUI session (a 1024x768 virtual display). Workflow `e2e-macos.yml` (dispatch only), run 42511714431 for everything but the loopback pairing cell, run 42511733811 for that. Every job passed in a single run.

| ID | Result | Run | Evidence |
|---|---|---|---|
| F01, F03, F04, F07-F10, F12, F14, F19-F21, F23 (hub) | pass, hub only | 42511714431 | `mac-hub-rows.mjs`: 16 of 16 |
| F04 (hub) | pass | 42511714431 | one `setting.set restart.continue=off`: reply ok after 0.1 s and written to the hub's log; after the restart the turn ended `interrupted`, not resumed. The rc.1 stall (the hub silent for 20-40 s after the second turn started, the write lost) did not happen: the checkpoint wait fix works here |
| S01-S14 effects (hub) | pass | 42511714431 | `mac-effects.mjs` 7 of 7; `settings-walk.mjs` 89 controls, 0 not applied, 0 persist failures |
| C02 | pass | 42511714431 | ERC + DRC and the exports (gerbers, bom, cpl, step, pdfs) with the app's `kicad-cli`; the CAD page names the CLI that was set; 5 of 5 checks |
| C03 | pass, part: install not run | 42511714431 | `mac-c03.mjs` 4 of 4, `mac-c03-agent.mjs` 3 of 3 (FreeCAD 1.1.4 by brew cask) |
| F02, F06, F07, F08, F09, F14, F15, F21, F22 | pass | 42511714431 | the client rows from the installed archive, real input (`cliclick`, Quartz events incl. Return as a key pair, a real clipboard) and `screencapture`; no message was re-sent |
| F16 | pass, 12 of 12 | 42511714431 | palette, models, sidebar, files, diff, terminal, thread 2, performance, uberbot, new, stop, settle |
| F17 | pass, 4 of 4 | 42511714431 | Board, Schematic, 3D, Mech drawn; wheel and drag change each |
| F18 | pass, part: frame-stream helper | 42511714431 | no CEF on macOS: page loads and paints from the helper's frames; click, typing, wheel, popup (loaded, has its opener), a download that lands in `~/Downloads`, and a click after it |
| PA-M1 | pass (19/19) | 42511714431 | macOS hub (installed rc.2, temp home) <-> macOS GPUI client, same runner, the runner's own interface address 192.168.64.3 (one machine; no network crossed); `gpui.sh` with `gpui-start-mac.sh`, `mac-hub.sh` |
| PA-M2 | pass (19/19) | 42511733811 | the same, the hub on loopback 127.0.0.1 (one machine; no network crossed): link, short code, wrong, used, revoked and expired codes, backplane:// ask, Cancel, confirm, revoke, re-pair, hub restart. On rc.1's client the same cell failed every link case (11/19: a link naming loopback was refused); rc.2 pairs |

### Windows

Rig: GitHub `windows-latest` (Windows Server 2025, 10.0.26100), no GPU (the client draws on WARP, "Microsoft Basic Render Driver"). `docs/windows.md` says how the port works and what it still lacks.

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| F01 | pass | 10837b209d | windows-latest | ci `windows smoke` run 42429479397: `test/windows/smoke.sh`, a hub on a temp home answers `/hello`, writes its token, stops on request |
| F02 | pass, part: an empty home | 10837b209d | windows-latest, WARP | same run: the client's `first_frame`, `gpu` (Microsoft Basic Render Driver) and `usable` metrics, exit 0 after `--exit-after 25` |
| F03, F04, F05, F14 | pass, hub only | 10837b209d | windows-latest | ci `hub windows-latest 1/2` and `2/2`: the hub's tests less `scripts/ci-hub-windows-filter.sh` (each skip with why); at 10837b209d 1/2 was red on one test only, `fold_inputs::tests::every_fold_reach_is_an_input_or_written_down` (module paths with `\`), fixed in the next landing |
| C02 | pass, part: install and status | e6c1e697a2 | windows-latest | `windows-install` run 42430879930: the real Backplane KiCad download, digest and SHA256SUMS, unpacked under a folder with a space, `kicad.status` ok; Claude Code and Codex installs answer `--version` |
| Release | pass, dry run | windows-port-4 (cccfd3c63c) | windows-latest | release run 42410701648 (`v0.0.0-dryrun.win1`): `backplane-v0.0.0-dryrun.win1-windows-x64.zip` with the hub, client, guard and bp-sh in the signed manifest |
| Cross-check | pass | 9551074a09 | this desktop | `scripts/windows-check.sh` (cargo check, x86_64-pc-windows-gnu, both crates) and `--build` (x86_64-pc-windows-gnullvm .exe files, not yet run on Windows) |

### Windows Server 2022 VM (lane t1794109095-63)

Rig: a Windows Server 2022 VM (10.0.20348, 4 vCPU, 16 GB, no GPU: the client draws on WARP, "Microsoft Basic Render Driver"), reached over the tailnet, with an autologon desktop session; jobs that open windows run there (`test/windows/rig/sess.sh`), screenshots by `shot.ps1`, input by SendInput. Builds are made on the Linux desktop (`scripts/windows-check.sh --xwin`: x86_64-pc-windows-msvc through cargo-xwin; the client in the `fast` profile with gpui's shaders compiled once on Windows, `scripts/windows-shaders.sh`) and copied over (`deploy.sh`), unless the row names a release zip. Stand-in agents only. A lane build's changes are on main as named; logs are on the VM under `C:\bp\runs`.

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| F01 | pass | 20a3fd50b5 (main 75f4c69894) | VM, temp homes | every driver below starts its hub on a temp home and waits for `/hello`; the installed hub answers it from the desktop over the tailnet (R01) |
| F02 | pass | 20a3fd50b5 | VM, WARP, client area 1440x900 | `test/e2e/win-f-rows.py` seeds a project and three threads; every window row draws them (screenshots `C:\bp\runs\frows\shots`) |
| F04 | pass, part: a turn streams; restart not driven | 50a05fb373 | VM | `linux-f-rows.mjs` (hub) F05: the Claude stand-in's turn ended and its echo was posted |
| F05 | pass, part: Claude's stand-in | 50a05fb373 | VM | same; the other providers' stand-ins exit 1 in that run of the driver |
| F06 | pass | 20a3fd50b5 (window), 50a05fb373 (hub) | VM, WARP | window: approval card Allow and Deny reach the agent, question card answered, plan card; hub: the same plus a question after a Stop |
| F07 | pass | 20a3fd50b5 | VM, WARP | window: Stop in the thread header on a long turn, TurnChanged interrupted; Ctrl+. too (F16); hub: F07-held |
| F08 | pass | 20a3fd50b5 | VM, WARP | window: Fork thread made a new thread; hub: fork and bring back |
| F09 | pass | 20a3fd50b5 | VM, WARP | window: the Context panel changed once TurnUsage was logged; a draft survived killing and restarting the client |
| F10 | pass, hub only | 50a05fb373 | VM | an agent's MCP `thread_list` answered |
| F11 | pass, hub only | 50a05fb373 | VM | `thread.modes` model and `thread.effort` logged and passed to the stand-in |
| F12 | pass, hub only | 50a05fb373 | VM, Git for Windows | two turns' checkpoints, revert to the first, commit and push to a bare remote, PR refused without a forge |
| F13 | pass, hub only | 50a05fb373 | VM | a new thread named from its first line, then by the text model |
| F14 | pass, part: the floating terminal | 20a3fd50b5 | VM, WARP, ConPTY | window: Ctrl+J opened Git's sh in the project folder; a command typed with real keys ran (the marker file exists); inline terminals not driven |
| F15 | pass | 20a3fd50b5 (window), 9d861edbf2 (hub cap) | VM, WARP | window: an image on the real clipboard as a bitmap only (no PNG format) pasted with Ctrl+V, stored as PNG, the agent told its path, shown in the thread; hub: /attach stores and announces; over the cap the client reads 413 `upload.cap` even after sending all of a 24 MB body (`an_oversized_upload_gets_its_413_after_sending_everything`, Windows CI run 42455589952) |
| F16 | pass | 20a3fd50b5 | VM, WARP | window: 12 of 12 chords (palette, models, sidebar, files, diff, terminal, Ctrl+2, perf overlay, uberbot, new, stop, settle) |
| F17 | pass | 20a3fd50b5 (Board, Schematic, 3D), 98eb84fa57 with release v0.14.95's helpers (Mech) | VM, WARP | window: Board, Schematic and 3D drawn, zoom by wheel, pan and orbit by drag; the Mech page drew the STEP part (`ROWS=win-f18.rows.py`, F17M); hub: `mech.render` through FreeCAD 1.1.4 found by the hub, four views written |
| F19 | pass, hub only | 50a05fb373 | VM | a bot created and its turn answered on the stand-in |
| F20 | pass, hub only | 50a05fb373 | VM | /files/get with Content-Disposition, /files/zip, a path outside refused, no token 401 |
| F21 | pass | 20a3fd50b5 (window), 50a05fb373 (hub) | VM, WARP | window: hub stopped and started on the same home, the status line changed, a message after reconnecting reached the new hub; hub: outbox retry, 150 messages across a restart, resume from since |
| F22 | pass | 20a3fd50b5 | VM, WARP | window and hub: the files card opened with nothing uploaded, Send uploaded to a stand-in order server, the quote card set; no pay or buy request |
| Onboarding | pass | 6ccdd3b7f9 (main 75f4c69894) | VM, WARP, installed from the zip | first run "Where should Backplane keep your data?" then all 27 steps to `onboard.done` (Enter; the steps that need an action recorded as skipped); fixed on the way: the Installed step's wording |
| C01 | pass | 6ccdd3b7f9 and release zip v0.14.93 (dry run 42451126435) | VM, WARP | the zip with a downloaded file's mark, extracted by the shell, started as a double-click: SmartScreen "Windows protected your PC" (More info: App backplane-gpui.exe, Publisher Unknown publisher; Run anyway), then "Install Backplane to ...\AppData\Local\Backplane?" Install: builds\<tag>, CURRENT, the guard, a Start-menu entry; the client relaunched from there and its hub ran under the guard |
| C02 | pass | 43f85b7cb7 (main 079287572b) | VM | `cad-rows.mjs`: the hub's `kicad.install` installed Backplane KiCad 10.99.0-bp.6 (%LOCALAPPDATA%\Backplane\kicad); Settings > CAD path accepted and named exactly; ERC and DRC run (43 and 27 warnings); release exports gerbers, BOM, CPL, board and schematic PDFs and STEP |
| C03 | pass, part: no agent's FreeCAD script | 4dbd5d2a29 (main 079287572b) | VM | FreeCAD 1.1.4 by its own installer (checksum checked); the hub finds it in Program Files (CAD page row); a STEP rendered through it (F17) |
| R01 | pass | release v0.14.95 (dry run 42451310963) installed; guard CLI from the desktop | VM ↔ desktop, tailnet | `backplane hub restart --now --url http://<vm>:3800 --token-file ...` from the desktop: the guard answered, the hub process was replaced, /hello 200 after |
| R02 | pass | v0.14.93 -> v0.14.95 (dry runs 42451126435, 42451310963) | VM, feed on loopback (`BACKPLANE_UPDATE_FEED`), release key | `test/update/win-r.ps1`: update now; v0.14.95 fetched, sha256 and signature checked, unpacked by Windows' tar.exe, run on probation and proven (guard: stable, good v0.14.95); the bad v0.14.94 skipped |
| R03 | pass | v0.14.94 (dry run 42451128208, its hub panics) | same | v0.14.94 fetched and tried, exit 101, back on v0.14.93, `BAD: v0.14.94 exit 101`, the hub says "v0.14.94 failed its health check, so this build stayed" |
| S01 | pass | e40c200a1b (main 079287572b) | VM | `s-effects.mjs`: theme and thread-list view the hub sends; settings walk |
| S02 | pass | e40c200a1b | VM | `files.max.mb`: a 200 MB upload refused at 128, taken at 512; walk |
| S03 | pass | e40c200a1b | VM | model, provider and thinking chips reach the stand-in's argv; walk |
| S04 | pass | 2e7b84a151 with this landing's probes | VM | `linux-f-rows.mjs` S04: with the writing model `sonnet` the title call ran `claude -p --model sonnet` and the title came back from it; with the writing provider `codex` the call went to `codex exec`; both cleared, the light default (Haiku) again; the chips persist (settings walk) |
| S05 | pass | e40c200a1b | VM | `kicad.ipc` changes the agent's prompt; the CAD page names KiCad and FreeCAD (C02, C03) |
| S06 | pass | e40c200a1b | VM | `order.enabled` changes the agent's prompt (18924 vs 12343 characters); fixed on the way: Claude's prompt was cut at 8186 characters on Windows, now passed in a file |
| S07 | pass | 2e7b84a151 with this landing's probes | VM | `s-effects.mjs` S07: Settings > Devices > Add a device made a pairing link; enrolling with its secret -> 200, the same link again -> 400; the device's token on `/auth/devices` -> 200 and the page lists it as Paired; Revoke on the page: the token -> 401, the page says Revoked. Pairing a real Windows client: Pairing below |
| S08 | pass | e40c200a1b | VM | `update.check` follows the channel |
| S09 | pass | this landing's voice fix (built as 6608ddf68b before the rebase), the VAD from beside the helper | VM | `test/e2e/voice-effect.mjs`, the window's upload path (`bots.voice start` with src=client, the audio POSTed to `/voice/in`): `local-status` on an empty folder says `"vadBundled":true`; engine On this machine, the local model downloaded from the page (Parakeet v2, ready in 64 s; the VAD copied in from the archive's copy, sha256 9e2449e1…, not downloaded); a recorded WAV (the model's test speech) heard as spoken; a Dictionary line `Zebrafile = certainly` added from the page rewrote it in the next dictation; its × put the word back. An earlier run (VAD seeded) passed the same with speech from Windows' own synthesizer (`test/windows/rig/say.ps1`). Found here: upstream's repacked model archives failed every new install's checksum, fixed in this landing |
| S10 | pass | e40c200a1b | VM | an API key added, listed, named in the agent's prompt without its value, forgotten |
| S11 | pass | e40c200a1b | VM | a time zone set: times shown in Pacific/Auckland (18:29 against 05:29 UTC); fixed on the way: every zone was UTC on Windows (a built-in zone table, Windows' own zone mapped to IANA) |
| S12 | pass | 2e7b84a151 with this landing's probes | VM | `linux-f-rows.mjs` S12: Settings > Usage, the claude row before one more turn "168 turns · input 201,600 · ... · $0.1700", after "169 turns · input 202,800 · cache read 5,070,000 · cache write 84,500 · output 13,520 · $0.1800" (the stand-in reports 1,200 input, 30,000 cache read, 500 cache write, 80 output, $0.01 a turn) |
| S13 | pass | e40c200a1b | VM | data/1 hello version and the About page agree |
| S14 | pass | 2e7b84a151 with this landing's probes | VM | `s-effects.mjs` S14: Off via `setting.set` stored off; On via `setting.set` refused on purpose (still off); On via `telemetry.choice` with the page's token stored on; the hub's own TCP sockets (`netstat -ano`, 5 seen) had no connection to another machine over 10 s in Off or in On |
| Settings walk | pass | 9d861edbf2 | VM | `settings-walk.mjs`: 89 controls, 89 applied, 0 lost across a hub restart |
| Pairing | pass (17/17) | 98eb84fa57 client; the pairing lane's hubs | Linux hub ↔ Windows client, tailnet | `test/e2e/pairing/gpui.sh` on the VM with `LAUNCH=test/windows/rig/gpui-start.sh`: link, short code, wrong and used codes, revoked code, backplane:// question and Cancel, revoke while connected, Re-pair, the saved token and hub list private (icacls: the user, SYSTEM and Administrators only; fixed on the way: they inherited Users when written outside %APPDATA%); expiry and hub restart not run (their commands run on the desktop); LAN not run: the VM has no LAN with the desktop |
| Pairing | pass (16/17) | 9d861edbf2 client | macOS hub ↔ Windows client, tailnet | same driver before the ACL fix: the one fail was the then Unix-only mode check; LAN not run |
| F18 | pass, part: frame-stream helper, no embedded Chromium | 32f6c58762 with backplane-browser.exe built on Windows from it | VM, WARP, Chrome for Testing from the helper | `ROWS=win-f18.rows.py win-f-rows.py ... F18`, real input on the frames: a local page opened by its address, a click turned it red, typing with spaces reached a field, the wheel scrolled, a target=_blank link opened a second tab, a download link clicked by the person landed in Downloads with its bytes (the note line says where); fixed on the way: a typed space never reached the page on Windows, a person's download was dropped in frame mode (now helper, hub and window, each with a test), and the "embedded browser unavailable" banner is gone where frames are the design (Settings > About says "Browser: Frame mode") |
| F23 | pass | bd2677491f | VM | `test/windows/rig/f23.ps1`: a stand-in turn running (python3 under the hub), hub killed with `taskkill /F`, nothing left after 5 s; and the Windows test `plat::windows::f23_tests::a_hub_killed_hard_takes_its_agents_and_their_children_with_it` (an agent group with a grandchild, the hub killed hard) passes 3/3 on the VM and runs in Windows CI |
| C01 (v0.14.101) | pass | release zip v0.14.101 (dry run 42471203815, 988c9c93cd) | VM, WARP | `test/update/win-r.ps1 install v0.14.101`: the zip with a downloaded file's mark, extracted by the shell, started as a double-click: SmartScreen, More info, Run anyway; the Install question, Install; the first screen, then home. The guard runs v0.14.101 (status.json build v0.14.101, CURRENT v0.14.101, builds v0.14.101), `update.status` current 0.14.101 |
| R02 (v0.14.101) | pass | v0.14.95 -> v0.14.101 (dry runs 42451310963, 42471203815) | VM | `win-r.ps1 install v0.14.95`, then `list v0.14.95 v0.14.101`: `app.update` from the hub, the guard downloaded and checked the zip, swapped and restarted: status.json build v0.14.101 with good [v0.14.101], CURRENT v0.14.101, builds v0.14.101 and v0.14.95 kept, BAD empty |
| F17 (v0.14.101) | pass | release zip v0.14.101's own programs | VM, WARP | `win-f-rows.py F17` on the unpacked zip (its hub, client, backplane-step2glb.exe): Board, Schematic, 3D and Mech each drawn, the wheel and a drag changed each |
| F18 (v0.14.101) | fail on the zip's helper; pass with this landing's fix | release zip v0.14.101; its programs with backplane-browser.exe built on the VM from the fixed source | VM, WARP, Git's usr\bin first on PATH | the zip's helper unpacked Chrome for Testing with a bare `tar`, which was Git's GNU tar: "could not unpack Chrome: tar: Cannot connect to C: resolve failed", no page. Fixed: `unzipCommand()` in tools/browser/src/chromium.ts runs %SystemRoot%\System32\tar.exe by its full path (test `tools/browser/test/unzip-command.ts`: a real zip from a C:\ path with Git's usr\bin first, passes on the VM; the old command fails there the same way). With the fixed helper, `ROWS=win-f18.rows.py win-f-rows.py F18`: page drawn, a click, typing, the wheel, the popup as a new tab, the download in Downloads |

Windows bugs found here and fixed, each with a test where one fits: the client opened a console window (and the hub's children could); an image copied as a bitmap only pasted nothing; message images with Windows paths never showed; the hub looked for its helpers (browser, step2glb, voice, plot) without `.exe`; a Windows install had no guard (now it asks to install, and `--install` for scripts); `hub.lock` hid its port from other processes; time zones were all UTC; Claude's system prompt was cut at 8186 characters; a refused upload's 413 was lost to a reset; release exports could not find the snapshot (Git's sh paths); FreeCAD in Program Files was not found and a Windows path in `freecad.path` was not taken; two tests quoted Windows paths badly (main's Windows CI was red on them).

### Windows, the published v0.15.0 (release step 4)

| ID | Result | Rig | Evidence |
|---|---|---|---|
| R02 (published) | pass | Windows Server 2022 VM, WARP; the real GitHub feed, stable, no test variables | An installed v0.14.200 updated itself to the published v0.15.0 under its guard. v0.14.200 is a 0.15-line build (main 2410616651, its version stamped as release.yml stamps it, installed from its zip): 0.14 on Windows has no self-update, so no real 0.14 Windows install can take this path. Before: CURRENT v0.14.200, builds v0.14.200 only, Settings → Network and updates "Backplane 0.14.200 · Up to date, checked hourly." Check now pressed with the mouse: "Checking for updates." at 3 s, the hub "Downloading v0.15.0." at 4 s (builds\.stage-v0.15.0-*); builds\v0.15.0 laid out within 9 s, after the manifest's signature and the zip's sha256 were checked, with EXPECT {"version":"0.15.0","commit":"d2685dbf68…"}; the guard: "updating", "starting v0.15.0", "v0.15.0 answers, 5100 ms after its start", "started cleanly" (good [v0.14.200, v0.15.0], bad []); CURRENT v0.15.0 by 90 s, v0.14.200 kept; /hello 0.15.0, commit d2685db; the window reconnected to the new hub, and Settings says "Backplane 0.15.0 · Up to date, checked hourly." |

### Windows, release archive v0.15.0-rc.3

The release candidate: commit `d2685dbf68` (rc.2 plus the 0.14 install race fix and the import responsiveness fix), dry run 42523148512, `archive-windows-x64` (sha256 `1fa7770d7bb4…`, COMMIT `d2685dbf68`). At once: windows-latest (`windows-rc.yml` on rc.3's tree plus the F21 check fix, run 42525162238) and the Windows Server 2022 VM (the kept v0.14.200 install set aside and put back). Every copy was deleted after the run.

| ID | Result | Rig | Evidence |
|---|---|---|---|
| F05-F22, hub side | pass | windows-latest | `linux-f-rows.mjs` on rc.3's backplane-hub.exe: every row, F21-long 150 / 150 after the restart / 0 ids twice / the thread idle, F12-push with the runner's git identity |
| S01-S14 | pass | windows-latest and VM | `s-effects.mjs` 14/14 and S04, S12 (windows-latest); S09 on the VM below |
| Settings walk | pass | windows-latest | 89 controls, 0 not applied, 0 lost across a restart |
| C01 (headless) | pass | windows-latest | `backplane-gpui.exe --install` exit 0; CURRENT v0.15.0-rc.3; the guard and the whole zip under builds\; a Start-menu entry; the guard's hub answers and runs d2685dbf68; update.status current 0.15.0-rc.3; `backplane hub restart` replaced the hub (4768 -> 3452); vadBundled |
| C01 | pass | VM, WARP | `win-r.ps1 install v0.15.0-rc.3`: download mark, SmartScreen, Run anyway, the Install question, Install, home; builds holds v0.15.0-rc.3 only, the whole zip with silero_vad.onnx |
| Onboarding | pass | VM, WARP | the installed client walked to `onboard.done` = 1 |
| I16 (Windows) | pass | VM, WARP | `win-import.rows.py` on rc.3's programs: a 0.14 home of 50 projects, 5,000 threads, 295,076 events imported by itself; the card showed and moved between two looks (`import-running-1.png` at 45%, "About 40 s left in this step"); /healthz migrating 92 looks over 48 s, ok, a fold held; the longest wait for progress 0.66 s; /hello never slow; the summary 51 projects, 5,003 threads, 195,003 messages; Continue saved import.v014.ack; the imported uberbot stayed asleep |
| S09 | pass | VM | `voice-effect.mjs` beside I16 (no window): `local-status` vadBundled on an empty folder, the model ready in 52 s, speech heard, a Dictionary line rewrote a word, its × put it back |
| F client rows, F18, F23, C02, C03, R01, pairing | not rerun on rc.3 | | rc.3 changes the 0.14 install race and the import's responsiveness only; these passed on rc.2 above (43c39bd105) |

### Windows, release archive v0.15.0-rc.2

The release candidate: commit `43c39bd105`, dry run 42509812215, `archive-windows-x64` (`backplane-v0.15.0-rc.2-windows-x64-native.zip`, sha256 `54204ba6b0cc…`, COMMIT `43c39bd105`). Two machines at once: the Windows Server 2022 VM for what needs a desktop (installed as a person installs it with the kept v0.14.200 install set aside and put back afterwards, then the zip's own programs on their own homes and ports), and GitHub's windows-latest (`.github/workflows/windows-rc.yml`, runs 42513713116 and 42514108349) for the hub-side rows and the install from the zip. The drivers are the RC commit's own `test/`, plus `test/e2e/win-import.rows.py` (new). The pairing hub is the RC's `archive-linux-x64`. Every copy was deleted after the run.

| ID | Result | Rig | Evidence |
|---|---|---|---|
| C01 | pass | VM, WARP | `win-r.ps1 install v0.15.0-rc.2`: the zip with a downloaded file's mark, SmartScreen, Run anyway, the Install question, Install, home; builds holds v0.15.0-rc.2 only, the whole zip (silero_vad.onnx, licenses/) |
| C01 (headless) | pass, 9/9 | windows-latest | `backplane-gpui.exe --install` exit 0; CURRENT v0.15.0-rc.2; the guard and the whole zip under builds\; a Start-menu entry; the guard's hub answers and runs 43c39bd105; update.status current 0.15.0-rc.2; `backplane hub restart` replaced the hub (8360 -> 1708); the voice helper says vadBundled |
| Onboarding | pass | VM, WARP | the installed client walked to `onboard.done` = 1 |
| R01 | pass | VM ↔ desktop, tailnet | a fresh rc.2 install, its guard on the tailnet address, `backplane hub restart --now --url ...` from the desktop with rc.2's Linux guard: a new hub process, /hello 200 |
| R02, R03 | not run | | R02: an `-rc` tag is not an update target (update/rel.rs `tag_ok`); R03: needs a second build, broken on purpose and signed |
| F05-F22, hub side | pass | windows-latest and VM | `linux-f-rows.mjs` on rc.2's backplane-hub.exe: every provider stand-in (F05), approvals, questions, plan mode (F06), held turns (F07), fork hand-off (F08), meter readings (F09), MCP (F10), modes (F11), checkpoints, push and PR refusal (F12), naming (F13), attachments and the cap (F15), bots (F19), downloads (F20), outbox, long session and resume (F21), the quote card (F22), mech renders (F17). On the runner F12-push needed a git identity (the runner has none). F21-long gave "151 after a hub restart" twice there: the extra one was the hub's restart carry (a new msg id, MessageFrom carry; all ids distinct), because the check restarted the hub while a turn ran (a hard kill on Windows). The check now waits for idle, counts the person's 150 and fails on a repeated id (dcb5eeca03): 18/18 on windows-latest (run 42514725043) |
| F client rows | pass, 13/13 | VM, WARP | `win-f-rows.py` on rc.2's programs: F06 approval, question and plan cards, F07 Stop, F08 Fork, F09 meter and draft, F14 floating terminal, F15 pasted image, F16 shortcuts, F17 four viewers, F21 reconnect, F22 the files card |
| F18 | pass, part: frame-stream helper | VM, WARP | the zip's backplane-browser.exe: page drawn, click, typing, wheel, popup as a new tab, download in Downloads |
| F23 | pass | VM | `f23.ps1`: the stand-in under the hub gone 5 s after `taskkill /F` |
| C02 | pass | VM | `cad-rows.mjs` with Backplane KiCad 10.99.0-bp.6: CAD path, ERC 43 and DRC 27 warnings, the release exports |
| C03 | pass, part: no agent's FreeCAD script | VM | the CAD page finds FreeCAD 1.1 |
| S01-S14 | pass | windows-latest and VM | `s-effects.mjs` (S01, S02, S03, S05, S06, S07, S08, S10, S11, S13 says 0.15.0-rc.2, S14), `linux-f-rows.mjs` S04 and S12, S09 below |
| S09 | pass | VM | `voice-effect.mjs`: the zip's VAD beside the helper, the model ready in 48 s, speech heard, a Dictionary line rewrote a word, its × put it back |
| Settings walk | pass | windows-latest and VM | 89 controls, 0 not applied, 0 lost across a restart |
| I16 (Windows) | pass | VM, WARP | `ROWS=win-import.rows.py win-f-rows.py ... I16` (progress.sh's "after Update" scenario): a 0.14 home of 50 projects, 5,000 threads, 295,076 events imported by itself (BACKPLANE_IMPORT_AUTO, throttled) in 43 s; the window showed the card and it moved between two looks (`import-running-1.png` at 46%: "Bringing your 0.14 work across...", "About 35 s left in this step"); /healthz migrating 85 looks, ok, a fold held; the longest wait for progress 0.67 s; /hello never slow; the summary 51 projects, 5,003 threads, 195,003 messages (`import-done.png`: "Your 0.14 work is here"); Continue saved import.v014.ack; the imported uberbot stayed asleep |
| Pairing | pass (17/17) | Linux hub (rc.2's archive, desktop) ↔ Windows client, tailnet | `test/e2e/pairing/gpui.sh`: link, short code, wrong, used and revoked codes, backplane:// and Cancel, revoke while connected, Re-pair, the credential private; expiry, hub restart and LAN not run |

### Windows Server 2022 VM, release archive v0.15.0-rc.1

The release candidate: commit `8976e8deb7` (branch `rc/0.15.0`), dry run 42482640273, `archive-windows-x64` (`backplane-v0.15.0-rc.1-windows-x64-native.zip`; its COMMIT file says `8976e8deb7`; it holds `silero_vad.onnx` and `licenses/`). Installed as a person installs it, and its own programs (the zip unpacked) for the rows that start their own hub and window. The drivers are the RC commit's own `test/`. The pairing hub is the RC's `archive-linux-x64` on the desktop. Every copy of both archives was deleted after the run.

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| C01 | pass | 8976e8deb7 (rc.1 zip) | VM, WARP | `test/update/win-r.ps1 install v0.15.0-rc.1`: the zip with a downloaded file's mark, extracted by the shell, double-clicked: SmartScreen, More info, Run anyway; the Install question, Install; the first screen, then home. status.json build v0.15.0-rc.1 commit 8976e8deb7, CURRENT v0.15.0-rc.1, `update.status` current 0.15.0-rc.1 |
| Onboarding | pass | 8976e8deb7 (installed) | VM, WARP | the installed client's first run walked with Enter through every step to `onboard.done` = 1 (the steps that need an action recorded as skipped) |
| R01 | pass | 8976e8deb7 (installed) | VM ↔ desktop, tailnet | a fresh rc.1 install (builds: v0.15.0-rc.1 only), its guard on the tailnet address; the RC's own Linux guard CLI on the desktop, `backplane hub restart --now --url http://<vm>:3800 --token-file ...`: the hub process replaced (pid 4604 -> 1272), /hello 200 after |
| R02 | not run on rc.1: an `-rc` tag is not an update target by design | 8976e8deb7 | VM | `update/rel.rs` `tag_ok` takes vX.Y.Z, -beta.N and -nightly only (a tag becomes a folder; its test refuses `v0.15.1-rc.1`): an installed v0.14.200 (main 2410616651 with its version stamped as release.yml stamps it, installed from its zip) with v0.15.0-rc.1 in a loopback feed says "Up to date" on stable and on beta, as it must. The update path stands on v0.14.95 -> v0.14.101 (988c9c93cd, above) and the release workflow's runner smoke; the published v0.15.0 is checked from that v0.14.200 install, kept on the VM for it |
| R03 | not run | | | needs a second build, broken on purpose and signed with the release key; covered by the release workflow's runner smoke and v0.14.94 above |
| F05 | pass | 8976e8deb7 (its programs) | VM | `linux-f-rows.mjs`: each provider's stand-in (claude, codex, grok, opencode, muse, pi, omp, antigravity) through the hub: a plain turn completes; a permission turn opens an ask, accepted, completes; codex's session resumed |
| F06 | pass | same | VM, WARP | window: approval card (Allow and Deny reach the agent), question card, plan card; hub: approvals, a declined one, the question's answer, plan mode, a question after Stop |
| F07 | pass | same | VM, WARP | window: Stop on a running turn (TurnChanged interrupted); hub: a held interrupted turn and a model choice |
| F08 | pass | same | VM, WARP | window: Fork made a new thread; hub: the fork's hand-off back to the source |
| F09 | pass | same | VM, WARP | the context panel changed once the turn was counted (TurnUsage); an unsent draft back after killing the client |
| F10, F11, F13, F19, F20 | pass, hub only | same | VM | an agent's MCP thread_list; thread modes, effort, project rename; naming from the first line and the text model; a bot's turn; /files/get, /files/zip, a path outside 400, no token 401 |
| F12 | pass, hub only | same | VM | checkpoints and revert; commit and push to a bare remote; create_pr refused with no forge |
| F14 | pass, part: the floating terminal | same | VM, WARP, ConPTY | Ctrl+J, a command typed with real keys ran in a real shell (marker file) |
| F15 | pass | same | VM, WARP | a pasted PNG stored and told to the agent; POST /attach and the cap (60 MB accepted, 513 MB refused with its 413 after the upload) |
| F16 | pass | same | VM, WARP | every shortcut: palette, models, sidebar, files, diff, terminal, thread 2, perf, uber, new, stop, settle |
| F17 | pass | same | VM, WARP | Board, Schematic, 3D and Mech drawn, wheel and drag change each (the zip's backplane-step2glb.exe); the hub's mech.render wrote the four views |
| F18 | pass, part: frame-stream helper, no embedded Chromium | same (the zip's backplane-browser.exe) | VM, WARP, Git's usr\bin first on PATH | `ROWS=win-f18.rows.py win-f-rows.py F18`: Chrome for Testing downloaded and unpacked by System32's tar.exe; page drawn, a click, typing, the wheel, the popup as a new tab, the download in Downloads |
| F21 | pass | same | VM, WARP | the window through a hub restart (a message after it reached the new hub); outbox retry posted once; 150 messages kept across a restart; resume |
| F22 | pass | same | VM, WARP | the files card, nothing uploaded before Send; after it the quote upload with its manifest and the quote card |
| F23 | pass | same | VM | `test/windows/rig/f23.ps1`: python3 stand-in under the hub, the hub killed with taskkill /F, nothing left after 5 s |
| C02 | pass | same | VM | `cad-rows.mjs` with Backplane KiCad 10.99.0-bp.6: Settings > CAD path accepted and named; ERC 43 and DRC 27 warnings; the release exports (gerbers, BOM, CPL, board and schematic PDFs, STEP) |
| C03 | pass, part: no agent's FreeCAD script | same | VM | the CAD page's FreeCAD row finds C:\Program Files\FreeCAD 1.1\bin\freecadcmd.exe |
| S01-S14 | pass | same | VM | `s-effects.mjs` (S01 theme and thread list, S02 the 413, S03 agent model, provider and thinking, S05 kicad.ipc, S06 ordering, S07 Add a device and Revoke, S08 channel, S10 API keys, S11 time zone, S13 About says 0.15.0-rc.1, S14 nothing sent in Off or On); `linux-f-rows.mjs` S04 (the writing model and provider) and S12 (one more turn on the Usage page); S09 below |
| S09 | pass | same | VM | `voice-effect.mjs`: `local-status` on an empty folder `"vadBundled":true` (the zip's silero_vad.onnx); the local model downloaded from the page (ready in 44 s); recorded speech heard as spoken; a Dictionary line rewrote a word; its × put it back |
| Settings walk | pass | same | VM | `settings-walk.mjs`: 89 controls walked, 0 not applied, 0 lost across a hub restart |
| Pairing | pass (17/17) | 8976e8deb7 client and hub | Linux hub (the RC's archive, desktop) ↔ Windows client, tailnet | `test/e2e/pairing/gpui.sh`: link, short code, wrong and used codes, revoked code, backplane:// question and Cancel, confirm, revoke while connected, Re-pair; the saved credential private; expiry and hub restart not run (their commands run on the desktop); LAN not run (no LAN with the desktop) |

### Wine

Label `wine`. Wine is not Windows; nothing here fills a Windows cell.

Rig: Boat sandbox (4 vCPU, 8 GB, Ubuntu 24.04), source `26ba50a0ba49496a9baf89cba905e359f586ca5d` (origin/main when shipped), `cargo check --target x86_64-pc-windows-gnu`. Installed: the rust-std component for that target only. No Wine, mingw or xwin: `cargo check` needs none, and nothing built far enough to run.

| Check | Result | Evidence |
|---|---|---|
| Hub `cargo check`, Windows target | fail, 248 errors | `backplane-hub` bin 229, `bp-plot` 13, `screen-audit` 6. By area (all bins): files 55, settings 50, term 40, agents 36, bin 19, net 14, main.rs 13, bots 6, store.rs 5, commands 4, present 3, data 3. By kind: 98 E0599 no method (the Unix extension traits), 49 E0433 unresolved path, 78 E0425 missing value or function, 12 E0599 no associated item, 3 E0432 unresolved import. Needs the cfg(windows) work in "Windows blockers"; not small shims. |
| Client `cargo check`, Windows target | fail, 77 errors | `Cargo.toml` declares `gpui` only for Linux and macOS, so on Windows the `actions` macro and gpui types do not exist and every error is a cascade from that. Not a count of Windows porting work. |
| Hub starts, paths, API under Wine | not run | The hub does not compile. |
| GUI launches under Wine | not run | The client does not compile. |
| S01 | persists, effect not proven | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: appearance: 4 controls applied, stored, lit after restart; effect in the client not checked |
| S02 | pass, part: files.max.mb and restart.continue effects proven; the rest persist only | 6e44184379 | macOS build host macOS 26.5 arm64, hub release build, no window | threads: 29 controls applied + persisted. Effects: restart.continue (F04); `test/e2e/mac-effects.mjs` (node, hub only): with files.max.mb=1 a 2 MB POST /attach is refused 413 `upload.cap` before the body is sent and nothing is stored, a 0.5 MB one is stored; raised to 3, the 2 MB upload is stored |
| S03 | persists, effect not proven | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: agents: 23 controls applied, stored, lit after restart; effect on a turn not proven |
| S04 | persists, effect not proven | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: writing: 9 controls applied, stored, lit after restart; effect not proven |
| S05 | pass, part: KiCad only | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: cad: kicad.path, kicad.ipc stored and persisted, run by the hub (C02); no FreeCAD control (C03) |
| S06 | persists, effect not proven | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: ordering: 4 controls applied and persisted; effect on Buy it not driven |
| S07 | persists, effect not proven | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: devices: page walked, controls applied and persisted |
| S08 | persists, effect not proven | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: network: update.channel applied and persisted; no update run (R02) |
| S09 | fail | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: voice: not in the hub menu |
| S10 | not run | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: keys: page has no walkable control in the hub view |
| S11 | pass | 6e44184379 | macOS build host macOS 26.5 arm64, hub release build, no window | timezone: `test/e2e/mac-effects.mjs` (node, hub only): `setting.set person.tz` (now routed through zone.set, so the rule is stored with the zone; before, the time came out in machine time) for Asia/Tokyo, America/New_York, Europe/Helsinki; the hub's person_timezone tool, called as a bot's agent, reports that zone, offset and the local hour (matches the clock in that zone), and a daily 09:30 routine's next fire is 09:30 in that zone's offset (+09:00, -05:00, +02:00) |
| S12 | fail | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: usage: not in the hub menu |
| S13 | pass | cc53fca16a | macOS build host macOS 26.5 arm64, hub release build, no window (console session logged in, no window allowed) | `test/e2e/settings-walk.mjs` (node) on the hub's settings view: about: read-only version row |
| S14 | pass, part: nothing is sent in any state | 6e44184379 | macOS build host macOS 26.5 arm64, hub release build, no window | privacy: `test/e2e/mac-effects.mjs` walked Off (`setting.set`, stored off), On via `setting.set` (refused on purpose, `reserved` in settings/telemetry.rs: a stale click must not re-enable; stays off), On via `telemetry.choice` with the page's token (what the On button sends; stored on). The hub opened no non-loopback connection over 10 s in Off or On. This build has no sender or endpoint (`may_send` is always false), so the choice shows only in what is stored |

### iOS and push (lane respectful-push, t1793985890-103)

Rerun on the 0.15.0 release candidate 2, 43c39bd105 (rc/0.15.0-2): hub, simulator app and Android debug app built from it on this desktop (no sandbox), simulator on macOS build host (iOS 26.5, iPhone 17 Pro, headless: simctl only, no Simulator.app window), app `dev.backplane.works` (Debug, the TestFlight bundle id). Stand-in agents throughout; a check passes from the hub's events.jsonl, the stand-in's log or the phone's own notification list, never from the driver's say-so.

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| P01 | pass, part | 43c39bd105 | Linux hub (desktop, temp home) → APNs sandbox → simulator | `cargo-q test push` 34/34 on 43c39bd105 (JWT signed and checked by openssl, frames, curl config, answers). `test/e2e/push/run.sh apns`: the hub sends through api.sandbox.push.apple.com with the team's key, 18/19 steps: every alert reached the simulator through Apple. The silent clear (priority 5) was accepted by APNs (no error, the device kept) and not delivered to the simulator; Apple does not promise background pushes |
| P02 | pass | 43c39bd105 | same; Pixel 9 52220DLAQ001FC (real phone, dev.backplane.mobile.gpui) | unit tests (`every_other_path_is_refused`, `only_the_gate_can_build_an_order`); simulator 19/19 and Pixel 11/11: another bot's notify_person, a worker thread, a finished turn and an approval alone push nothing (hub PushSent unchanged); the alert's record names the uberbot's thread, title Bub |
| P03 | pass | 43c39bd105 | simulator; Pixel 9 | `a_repeat_is_refused_against_the_told_records`; the same text a second time: no banner, PushSent unchanged (both phones) |
| P04 | pass | 43c39bd105 | simulator | `quiet_hours_hold_until_they_end_and_a_needs_you_passes_only_if_allowed`; on the simulator an order in quiet hours shows nothing, then arrives when quiet hours end |
| P05 | pass | 43c39bd105 | simulator | a tap on the banner opens its thread; a tap on the approval's alert lands on the approval (`data.entry.ask`). Android's tap is not driven |
| P06 | pass | 43c39bd105 | simulator (sink) | `the_book_counts_and_clears`; the app's silent-clear handler set the icon badge from the hub's count ("56 new items" → "53") |
| P07 | pass | 43c39bd105 | simulator; Pixel 9 | `dealing_with_it_clears_every_device_and_the_badge` (two phones); answering the approval clears it on the simulator (PushCleared) and removes the notification from the Pixel |
| P08 | pass | 43c39bd105 | simulator | `test/e2e/push/run.sh sink`: 19/19 (the hub's exact payloads through `simctl push`); `test/e2e/push/android.sh` on the Pixel: 11/11 |
| P09 | pass | 43c39bd105 | macOS build host, App Store Connect | TestFlight 0.15.0 build 202611081324, cut from exactly 43c39bd105 (rc.2; CFBundleShortVersionString 0.15.0, archive sources identical to the commit): uploaded, VALID, internal group "Me" only (`asc-build.py`). It replaces 202611080758 (rc.1, 8976e8deb7); earlier internal builds 202611072342, 202611080012, 202611080036, 202611080154. New crashes are read by `scripts/mobile/testflight-crashes.sh` |
| F06 (iOS) | pass | 43c39bd105 | simulator, private hub `test/e2e/pixel-hub.mjs` | `test/e2e/ios/f-rows.sh` (FRows/test_f_rows): the approval card drawn, Allow reaches the agent as allow, Decline as deny; after Stop, the question "Which port?" is drawn and the tapped Barrel reaches the agent |
| F07 (iOS) | pass | 43c39bd105 | same | Stop (the send button while a turn runs) on a long turn: TurnChanged interrupted in the hub log |
| F17 (iOS) | pass | 43c39bd105 | same | Board, Schematic, 3D and Mech each drawn (no loading card left) and moved by a swipe (lit pixels change: Board 734687→80821, Schematic 48792→36161, 3D 408172→124152, Mech 392181→227173); right after the 3D tab, Mech draws bracket.step itself, not the board. Before 23c5969792 (the iOS 3D lane's fix) Mech showed a black page or the board's model after the 3D tab; an earlier "pass" here took the loading card for a drawing, so the check now also waits for it to go |
| F21 (iOS) | pass | 43c39bd105 | same | the hub killed: the app says offline; started again on the same home: the app reconnects and a message sent afterwards reaches the new hub |
| Android release | pass | 43c39bd105 | GitHub Actions (release.yml dry run 42509812215, v0.15.0-rc.2); Pixel 9 52220DLAQ001FC | job `build android`: `dev.backplane.mobile` 0.15.0-rc.2 (code 2026110818, label "Backplane"), APK and AAB signed CN=Backplane, O=Backplane, SHA-256 ef21acdb…906e (0.14.1's key, checked in the job and again here with apksigner and keytool); publish needs it, and passed. The same build under `dev.backplane.mobile.rel` installed beside the person's own app, paired with a private hub built from 43c39bd105 and passed `test/e2e/push/android.sh` 11/11, then was uninstalled; the person's `dev.backplane.mobile` (0.1.0, debug key) unchanged before and after. Gradle comes from a cached, sha256-pinned, mirrored download (85eea02f0d), so a GitHub outage does not stop it |

### Pairing and remote operation

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| PA01 | pass (19/19) | 43c39bd105 | Linux hub (desktop, temp home) ↔ Linux GPUI client (backplane, private Xvfb rig), LAN | gpui.sh; ~/.cache/e2e-pair/logs/gpui-x-lan.log |
| PA02 | pass (19/19) | 43c39bd105 | same, tailnet | gpui.sh; ~/.cache/e2e-pair/logs/gpui-x-ts.log |
| PA03 | pass (19/19) | 43c39bd105 | same, tailscale serve (https/wss) | gpui.sh; ~/.cache/e2e-pair/logs/gpui-x-serve.log |
| PA04 | not run | — | Linux hub ↔ macOS GPUI client, LAN and tailnet | the person cancelled the Mac mini run and nobody is logged in at its screen (the client has no headless mode); the macOS client is PA-M1 and PA-M2 |
| PA05 | not run | — | Linux hub (desktop) ↔ iOS simulator (Mac), LAN | no route from the Mac's LAN (10.0.0.0/24) to the desktop's (192.168.4.0/22) |
| PA06 | pass (17/17, 1 not run) | 43c39bd105 | Linux hub (desktop) ↔ iOS simulator (Mac), tailnet | ios_sim.py; ~/.cache/e2e-pair/logs/ios-d-ios-ts.log; not run: iOS's own Open in … answered (a simulator has no taps) |
| PA07 | pass (23/23) | 43c39bd105 | Linux hub (backplane, temp home) ↔ Android emulator (desktop), LAN | android.py --fresh; ~/.cache/e2e-pair/logs/android-e-lin-lan.log |
| PA08 | pass (23/23) | 43c39bd105 | same, tailnet | android.py --fresh; ~/.cache/e2e-pair/logs/android-e-lin-ts.log |
| PA09 | pass (23/23) | 43c39bd105 | Linux hub (desktop) ↔ Pixel 9, a real phone (USB adb, Wi-Fi), LAN | android.py --device; ~/.cache/e2e-pair/logs/phone-p-lan.log |
| PA10 | not run | — | Linux hub ↔ Pixel 9, tailnet | no Tailscale on the phone |
| PA11 | not run | — | Linux hub ↔ real iPhone, LAN and tailnet | the person pairs it from TestFlight build 202611080758 (built from rc.1, 8976e8deb7) |
| PA12 | pass (19/19) | 43c39bd105 | macOS hub (Mac mini, temp home, no window) ↔ Linux GPUI client (backplane), LAN (routed) | gpui.sh; ~/.cache/e2e-pair/logs/gpui-m-lan.log |
| PA13 | pass (19/19) | 43c39bd105 | same, tailnet | gpui.sh; ~/.cache/e2e-pair/logs/gpui-m-ts.log |
| PA14 | not run | — | macOS hub ↔ macOS GPUI client on the Mac mini, LAN and tailnet | as PA04; the macOS client is PA-M1 and PA-M2 (one runner) |
| PA15 | pass (17/17, 1 not run) | 43c39bd105 | macOS hub ↔ iOS simulator on the same Mac, its LAN address (no network crossed) | ios_sim.py; ~/.cache/e2e-pair/logs/ios-m-lan.log |
| PA16 | pass (17/17, 1 not run) | 43c39bd105 | same, its tailnet address (no network crossed) | ios_sim.py; ~/.cache/e2e-pair/logs/ios-m-ts.log |
| PA17 | pass (23/23) | 43c39bd105 | macOS hub ↔ Android emulator (desktop, bp-emu-5622), LAN | android.py --fresh; ~/.cache/e2e-pair/logs/android-e-mac-lan.log |
| PA18 | pass (23/23) | 43c39bd105 | same, tailnet | android.py --fresh; ~/.cache/e2e-pair/logs/android-e-mac-ts.log |
| PA19 | pass (23/23) | 43c39bd105 | macOS hub ↔ Pixel 9, a real phone, LAN (routed) | android.py --device; ~/.cache/e2e-pair/logs/phone-m-lan.log |
| PA20 | not run | — | macOS hub ↔ Pixel 9, tailnet | no Tailscale on the phone |
| PA21 | not run | — | macOS hub ↔ real iPhone, LAN and tailnet | the person pairs it from TestFlight |
| PA22 | pass (19/19) | 43c39bd105 | Linux hub ↔ Linux GPUI client on the same machine (backplane), the hub on 127.0.0.1: a link naming only loopback | gpui.sh; ~/.cache/e2e-pair/logs/gpui-same.log; the desktop client takes a loopback link when its hub answers here (d8b770bba6) |
| PA-W1 | pass (17/17, 2 not run) | 43c39bd105 | Windows hub (Windows Server 2022 VM, the rc.2 zip's own hub, temp home) ↔ Linux GPUI client (backplane), tailnet | gpui.sh; ~/.cache/e2e-pair/logs/gpui-w-ts.log; not run: expire and restart (the VM's hub is the Windows lane's); LAN not run: the VM has no LAN with us |
| PA-W2 | pass (15/15, 3 not run) | 43c39bd105 | same hub ↔ iOS simulator, tailnet | ios_sim.py; ~/.cache/e2e-pair/logs/ios-w-ts.log; not run: expire, restart, iOS's own Open in … |
| PA-W3 | pass (21/21, 2 not run) | 43c39bd105 | same hub ↔ Android emulator, tailnet | android.py --fresh; ~/.cache/e2e-pair/logs/android-e-win-ts.log; not run: expire, restart |
| PA-W4 | not run | — | Windows hub ↔ Pixel 9 / real iPhone / macOS client | no Tailscale on the phone; the iPhone is the person's; as PA04 |
| R01 | pass | 7a2df741f2 | desktop, Ubuntu 26.04 x86_64; backplane, Ubuntu 24.04 x86_64 (GPUI client: private Xvfb + i3); Pixel 9 52220DLAQ001FC | `test/update/clients.sh` (real guard + hub built with `--features e2e-trust` from the commit, private home and port, feed on loopback signed by a keypair made for the run (deleted at its end), every release below 0.1.0; a client's Check now is judged only after the hub's own first check has run, so an install can come from nothing else before the hour): desktop hub <- GPUI on backplane (192.168.4.26) and backplane hub <- GPUI on the desktop (192.168.4.23), across machines both ways: paired by link, Restart hub restarted the hub (new pid, proven again), Roll back hub went back; the GPUI client's Restart hub and Roll back hub from the Commands box (ctrl-k, typed, pressed twice to confirm); its Check now is the Settings button's action through the script hook (`{"action":["update-check",""]}`), as the client cannot open Settings from a script. `test/update/feed.sh phone`: the Pixel's Hub screen Restart hub and Roll back (dev.backplane.mobile.gpui only, under the shared phone lock) |
| R02 | pass | 7a2df741f2 | desktop, Ubuntu 26.04 x86_64; backplane, Ubuntu 24.04 x86_64 (GPUI client: private Xvfb + i3); Pixel 9 52220DLAQ001FC | `test/update/feed.sh` (real guard + hub built with `--features e2e-trust` from the commit, private home and port, feed on loopback signed by a keypair made for the run (deleted at its end), every release below 0.1.0; a client's Check now is judged only after the hub's own first check has run, so an install can come from nothing else before the hour): `good` v0.0.1 -> v0.0.2 staged, swapped, proven, `/hello` says `0.0.2 <commit>`; `older` not offered, nothing fetched; `wrongkey` signature read, archive never fetched; `ceiling` v0.1.0 under the test key refused; `healthz` through what `tailscale serve` forwards no version or commit, the hub token sees both. Check now installed v0.0.2 from the Pixel (Settings > Updates, which then said "Updated to v0.0.2.") and from GPUI on each machine (`clients.sh`) |
| R03 | pass | 7a2df741f2 | desktop, Ubuntu 26.04 x86_64; backplane, Ubuntu 24.04 x86_64 (GPUI client: private Xvfb + i3); Pixel 9 52220DLAQ001FC | `feed.sh`: on probation `panic` (panic:bots, came up without bots, which v0.0.1 had), `die` (abort in the agents step), `mismatch` (answered as 0.0.9, manifest said 0.0.4) each marked bad with its reason and back on v0.0.1. By hand from the Pixel's Hub screen and from GPUI on each machine: v0.0.2 marked bad "rolled back by remote", back on v0.0.1 |
| R01 macOS | pass | 7a2df741f2 | macOS build host macOS arm64 (guard + hub, no window); clients: GPUI on backplane, Pixel 9 52220DLAQ001FC, both over the LAN | `test/update/clients.sh mac gpui@backplane phone` (real guard + hub built with `--features e2e-trust` from the commit, private home and port, feed on loopback signed by a keypair made for the run (deleted at its end), every release below 0.1.0; a client's Check now is judged only after the hub's own first check has run, so an install can come from nothing else before the hour): the guard runs on macOS as on Linux; GPUI on backplane and the Pixel each paired with the Mac hub (10.0.0.166), restarted it and rolled it back; the GPUI client's Restart hub and Roll back hub from the Commands box (ctrl-k, typed, pressed twice to confirm); its Check now is the Settings button's action through the script hook (`{"action":["update-check",""]}`), as the client cannot open Settings from a script |
| R02 macOS | pass | 7a2df741f2 | macOS build host macOS arm64 (guard + hub, no window); clients: GPUI on backplane, Pixel 9 52220DLAQ001FC, both over the LAN | `feed.sh` on the Mac (8/8: good, older, wrongkey, ceiling, healthz as on Linux; /hello says `0.0.2 7a2df741f2`); Check now from GPUI on backplane and from the Pixel installed v0.0.2 |
| R03 macOS | pass | 7a2df741f2 | macOS build host macOS arm64 (guard + hub, no window); clients: GPUI on backplane, Pixel 9 52220DLAQ001FC, both over the LAN | `feed.sh` on the Mac: panic, die, mismatch each marked bad and back on v0.0.1; by hand from GPUI on backplane and from the Pixel: "rolled back by remote", back on v0.0.1 |
| C01 linux-x64 | pass | 988c9c93cd | GitHub ubuntu-22.04, a fresh runner user | release.yml dry run 42471203815 (v0.14.101 on 988c9c93cd; first v0.14.100 = 42460758492, broken v0.14.102 = 42460760842, its hub panics at start), smoke job on the target's own GitHub runner: `test/update/rc-smoke.sh` 6/6: install.sh installs the archive, the guard starts the hub, /hello names the manifest's version and commit; voice local-status, step2glb on bracket.step, browser helper; the installed client draws every asset; the Browser tab's embedded Chromium paints a local page |
| C01 linux-arm64 | pass | 988c9c93cd | GitHub ubuntu-22.04-arm, a fresh runner user | release.yml dry run 42471203815 (v0.14.101 on 988c9c93cd; first v0.14.100 = 42460758492, broken v0.14.102 = 42460760842, its hub panics at start), smoke job on the target's own GitHub runner: rc-smoke 6/6 as linux-x64, CEF painting the page |
| C01 macOS | pass | 988c9c93cd | GitHub macos-latest (arm64), a fresh runner user | release.yml dry run 42471203815 (v0.14.101 on 988c9c93cd; first v0.14.100 = 42460758492, broken v0.14.102 = 42460760842, its hub panics at start), smoke job on the target's own GitHub runner: rc-smoke 6/6; the Browser tab in frame mode (no CEF on macOS, docs/install.md) |
| C01 Windows | pass | 988c9c93cd | GitHub windows-latest, a fresh runner user | release.yml dry run 42471203815 (v0.14.101 on 988c9c93cd; first v0.14.100 = 42460758492, broken v0.14.102 = 42460760842, its hub panics at start), smoke job on the target's own GitHub runner: rc-smoke 6/6: the zip unpacked and installed by `backplane-gpui.exe --install`, the guard on a private home; same checks, frame mode |
| R02/R03 linux-x64, linux-arm64, macOS, Windows | pass | 988c9c93cd | the four runners above | release.yml dry run 42471203815 (v0.14.101 on 988c9c93cd; first v0.14.100 = 42460758492, broken v0.14.102 = 42460760842, its hub panics at start), smoke job on the target's own GitHub runner: `test/update/install-e2e.sh` 3/3 on each (Windows from the zip): v0.14.100 installed, v0.14.101 taken from a loopback feed, verified against release.pub, staged, proven, CURRENT moved; v0.14.102 dies at its start, marked bad, back on v0.14.101 |
| U01 0.14 -> 0.15 linux-x64, macOS | pass | 988c9c93cd | GitHub ubuntu-22.04 and macos-latest | release.yml dry run 42471203815 (v0.14.101 on 988c9c93cd; first v0.14.100 = 42460758492, broken v0.14.102 = 42460760842, its hub panics at start), smoke job on the target's own GitHub runner: `test/update/from-014.py` 8/8 on each: 0.14.1 installed from its own release, a device paired, Update pressed (0.14's app.update); 0.14's updater takes the 0.14-format archive via SHA256SUMS and runs our install-release.sh; the guard runs 0.15 on 0.14's port, proven with EXPECT; GET /import/0.14/run done; the 0.14-paired device accepted without pairing again; 0.14's home byte-identical and with nothing of 0.15's. Also the desktop (Ubuntu 26.04) on v0.14.93 = 42451126435 |
| U02 0.14 way back linux-x64, macOS | pass | 988c9c93cd | the same runners | release.yml dry run 42471203815 (v0.14.101 on 988c9c93cd; first v0.14.100 = 42460758492, broken v0.14.102 = 42460760842, its hub panics at start), smoke job on the target's own GitHub runner: `from-014.py --panics` 6/6 on each: the broken 0.15 dies on probation, is marked bad, the guard runs 0.14 again on its own port; 0.14's home has nothing of 0.15's. Also the desktop on v0.14.94 = 42451128208 |
| PA-M1 | pass (19/19) | 43c39bd105 (rc.2 archive) | macOS hub (macos-latest runner, installed v0.15.0-rc.2, temp home) ↔ macOS GPUI client (same runner, logged-in GUI session), the runner's own interface address 192.168.64.3 (one machine; no network crossed) | `test/e2e/pairing/gpui.sh` with `gpui-start-mac.sh` and `mac-hub.sh`; workflow `e2e-macos.yml` job `pairing`, run 42511714431 (a source build earlier passed 19/19: run 42498223702). Cross-machine macOS cells (PA04, PA14) stay not run: the runner is not on the tailnet |
| PA-M2 | pass (19/19) | 43c39bd105 (rc.2 archive) | same, the hub on loopback 127.0.0.1 (one machine; no network crossed) | `gpui.sh`, `pairing_host=127.0.0.1`, run 42511733811. rc.1's client refused a link that names loopback: the same cell was 11/19 (every link case failed) on the source build, run 42496906969 |
| PA-R1 | pass, hub only (25/25, 2 not run) | v0.15.0-rc.2 archive (43c39bd105) | its hub, installed by its own install.sh (private prefix, home and port) and run by its guard on the desktop, LAN | proto.py; ~/.cache/e2e-pair/logs/proto-rel.log |
| PA-R2 | pass (19/19) | v0.15.0-rc.2 archive (43c39bd105) | its hub (desktop, temp home) ↔ its GPUI client (backplane), LAN | gpui.sh; ~/.cache/e2e-pair/logs/gpui-r-lan.log (a first try read an empty link: my driver asked the hub before it answered; the hub says 503 while starting, never an empty invitation) |
| PA-R3 | pass (19/19) | v0.15.0-rc.2 archive (43c39bd105) | same, tailnet | gpui.sh; ~/.cache/e2e-pair/logs/gpui-r-ts.log |
| PA-R4 | pass (19/19) | v0.15.0-rc.2 archive (43c39bd105) | same, tailscale serve | gpui.sh; ~/.cache/e2e-pair/logs/gpui-r-serve.log |
| PA-R5 | pass (17/17, 1 not run) | v0.15.0-rc.2 archive (43c39bd105) hub; iOS dev app 43c39bd105 | its hub ↔ iOS simulator, tailnet | ios_sim.py; ~/.cache/e2e-pair/logs/ios-r-ios-ts.log |
| PA-R6 | pass (23/23, 1 not run) | v0.15.0-rc.2 archive (43c39bd105) | its hub ↔ Pixel 9 with its Android side app (dev.backplane.mobile.rel), LAN | android.py --pkg dev.backplane.mobile.rel --scheme bprel; ~/.cache/e2e-pair/logs/phone-r-p-lan.log; not run: stored settings (a release build) |
| PA-R7 | pass (19/19, 19/19) | v0.15.0-rc.2 archive (43c39bd105) | a fresh Boat sandbox (Ubuntu 24.04.4): its install.sh, its hub ↔ its GPUI client in that machine's own desktop session, at its interface address and at 127.0.0.1 (a loopback-only link) | gpui.sh with RIG_DISPLAY=:0; ~/.cache/e2e-pair/logs/gpui-boat-if.log, gpui-boat-lo.log. An earlier 17/19 was the rig: on a bare Xvfb of Ubuntu 24.04's X server (21.1.12) the client draws no frame, and the scripted Pair on the Re-pair screen then does nothing; a real pointer click on that screen re-pairs at once (xdotool, the sandbox's own desktop), so a person does not hit it |


### Test-honesty lane (branch honest-tests)

| ID | Result | Commit | Environment | Evidence |
|---|---|---|---|---|
| S12 | pass, part: page in the menu, totals by unit test | b0e0aa023c | Linux desktop, debug hub | `test/e2e/settings-walk.mjs`: the hub menu lists 15 pages, `usage` and `voice` among them; `present::settings::tests::usage_adds_the_thread_totals_per_provider` |
| S09 | persists, effect not proven | b0e0aa023c | Linux desktop, debug hub | the stale "voice not in the menu" is gone (846d94c44f); the walk applied and persisted 12 voice controls |
| S03 | pass, part: provider and model | 4c8a1c578a | Linux desktop, debug hub | `test/e2e/mac-effects.mjs`: a new thread starts on `agent.provider`/`agent.model` (claude -> codex/gpt-5.6-sol -> claude/opus); thinking and fallback not probed |
| S06 | pass, part: Ordering on/off | 4c8a1c578a | Linux desktop, debug hub | `mac-effects.mjs`: with `order.enabled` off the next turn's prompt says "Ordering from Backplane is off", with it on it does not; Buy it not driven |
| S08 | pass, part: update channel | 4c8a1c578a | Linux desktop, debug hub | `mac-effects.mjs`: `update.status` reports beta, then stable, after the chips; no update run (R02) |
| S02, S11, S14 | pass | 4c8a1c578a | Linux desktop, debug hub | the same `mac-effects.mjs` run: upload limit 413/200, zone offsets, telemetry states |
| C03 | pass, part: install not run | 4c8a1c578a | Linux desktop, FreeCAD at /usr/local/bin/FreeCAD | `test/e2e/mac-c03.mjs` (now Linux-aware): default search finds freecadcmd on PATH, the typed path is stored and run by the hub (wrapper logged), a bad path falls back, survives a restart. FreeCAD was already installed; the hub has no installer, and the Boat AppImage install was not rerun |
| F23 | pass | 4c8a1c578a | Linux and macOS | `agents::tests::a_killed_hub_leaves_no_agent_behind` passes on both (CI macOS included once its skip was removed); Mac rows run `b3ecb1d730` |

Still not proven: S04 (title provider/model), the S03 fallback hierarchy chips, and what the clients draw for S01 (only the hub's side is probed).

| S01, S03, S05, S10, S13 | pass (S01, S10: hub side) | 059715c1c5 | Linux desktop, debug hub of main | `test/e2e/s-effects.mjs` (the Linux lane's probes, S08 and S14 expectations corrected, freecad.path left to mac-c03.mjs): `shown.theme` follows `ui.theme`; the sidebar view changes with `sidebar.view`; `agent.model` and `agent.provider` start a new thread on them and `--model` reaches the agent; `agent.thinking` adds `--thinking-display`; `kicad.ipc` changes the agent prompt; an added API key is listed, named in the prompt without its value and forgotten in two presses; About shows the hello version. 12 of 12 probes ok |

### 0.14 import (lane t1794109262-68)

Bringing a Backplane 0.14 home across into 0.15 (`native/host/src/import014/`, `docs/IMPORT-0.14.md`). Linux: the real client on a private Xvfb+i3 with real clicks, fixture `test/fixtures/v014-home` copied in as `~/.backplane-bend` (`test/import014/run.sh`), on the fast binaries the gate built from fb7ae17458 on Boat `bx_8776a3m9`; the import code landed unchanged, rebased onto main, with this section. Windows: `bp-win` (Windows Server 2022, 4 vCPU, WARP), hub cross-built with cargo-xwin by the Windows lane, the fixture as `%USERPROFILE%\.backplane-bend`. macOS: the Mac mini, release builds and `import014::` tests. Logs: `~/.cache/e2e-import014/` on the desktop, `C:\bp\imp\` on bp-win.

| ID | Result | Commit | Rig | Evidence |
|---|---|---|---|---|
| I00 | pass | fb7ae17458 | Linux client E2E | a blank first run: the chooser names the 0.14 folder; no hub and nothing imported until asked; setup's "Bring your 0.14 projects across?" shows Count, then what comes and Import; Count writes nothing to the log; Import finishes (`linux-e2e-fb7ae17458.log`, shots `shots-fb7ae17458/02..04`) |
| I01 | pass | fb7ae17458, 31ac8d4d3e | Linux client E2E; Windows hub smoke | projects: the live one comes, the removed one and its thread stay. Windows: GET /import/0.14 counts projects 1, threads 3, bots 1, rooms 1, routines 1, then /run is done (`C:\bp\imp\smoke\plan.json`, `run1.json`) |
| I02 | pass | fb7ae17458 | Linux client E2E | threads with messages and activity; the mail run and the deleted thread stay; no TurnChanged, AskOpened or queue comes (threads arrive idle); a task left running arrives interrupted |
| I03 | pass | fb7ae17458 | Linux client E2E | the bot, its memory and its Space; its folder copied to `~/.backplane/bots/<id>` |
| I04 | pass | fb7ae17458 | Linux client E2E | the routine comes switched off (`"on":false`), so it never fires twice while 0.14 runs |
| I05 | pass | fb7ae17458 | Linux client E2E | the room and its post |
| I06 | pass | fb7ae17458 | Linux client E2E | settings that still mean something (theme, agent choice, summaries); not 0.14's machine id, allowances, liveness or told marks |
| I07 | pass | fb7ae17458 | Linux client E2E | the live paired device joins this hub's `devices-v1.json` with its token hash (a 0.14 phone is let in without pairing again), the revoked one does not; the live push registration comes, the dropped one stays |
| I08 | pass | fb7ae17458 | Linux client E2E | the Claude account profile and its session history come and are added to the registry; without keys its login stays and it asks for a sign-in |
| I09 | pass | fb7ae17458 | Linux client E2E | attachments and message images copied |
| I10 | pass | fb7ae17458 | Linux client E2E | without consent no key, webhook or login comes; Import with keys (`/import/0.14/run?secrets=1`) brings the voice key, the webhook with its secret and the login; keys chosen after a plain import still bring the login (`import014::tests::keys_chosen_later_bring_the_login_to_a_profile_imported_without_it`) |
| I11 | pass | fb7ae17458, 31ac8d4d3e | Linux client E2E; Windows hub smoke | a second import writes nothing but its result; a second start (client and hub killed and started again) imports nothing again and still says it was imported. Windows: the second /run answers counts.lines 0 (`run2.json`) |
| I12 | pass | fb7ae17458, 31ac8d4d3e | Linux client E2E; Windows hub smoke | the 0.14 home is byte for byte unchanged: sha256, size and mtime of every file before and after (Linux, 30 lines); Get-FileHash of all 15 files before and after (Windows, `hash-before.txt`, `hash-after.txt`) |
| I13 | pass, local copy | 4985725804 | desktop, a read-only copy of the person's own `~/.backplane-bend` (log, devices, profiles, attachments, the small bot folders; never committed, deleted after) | `import014::tests::real_home`: 63 projects, 1,055 threads with 141,900 messages, 6 bots with 1,302 memories, 10 rooms with 152 posts, 22 routines, 2,333 settings, 462,847 lines in 39 s; 12,645 mail runs stay; no paired device came because all are revoked in 0.14; a second run 22 s, 0 lines; the copy unchanged |
| I14 | pass | 4985725804, 31ac8d4d3e | Windows, macOS | the hub's import tests: Windows `import014::` 6/6 once the key-file mode check is Unix only, `settings::vault::tests::another_homes_vault_is_read_with_its_own_key`, `present::onboard::tests::the_import_step_*` (`C:\bp\imp\test-*.log`); macOS `import014::` 6/6 and release builds of backplane-hub and backplane-gpui (`mac-tests-31ac8d4d3e.log`, `mac-build-31ac8d4d3e.log`) |

| I15 | pass | d2685dbf68 (rc.3) | desktop, `cargo test import014` at rc.3's commit | 13 passed: a long import publishes progress at least every 2 s, a read within 1 s and a write within 1 s plus one fsync mid-import, the import's own holds bounded, the views live; the auto import after an update runs once (earlier: bf3615b60e) |
| I16 | pass | d2685dbf68 (rc.3) | Linux client E2E on rc.3's `archive-linux-x64` binaries (release dry run 42523148512), `test/import014/progress.sh`, a home the person's size: 63 projects, 1,055 threads, 461,124 events, 157 MB | setup path (Count, Import): the card up and moving, `/healthz` ok with migrating and a fold (116 looks over 61 s), progress never still over 0.58 s, `/hello` within 1 s every time, summary right, Continue saves `import.v014.ack` (`~/.cache/e2e-import014/rc3-d2685dbf68/`) |
| I17 | pass | d2685dbf68 (rc.3) | same rig and binaries | after 0.14's Update (`BACKPLANE_IMPORT_AUTO=1`): the card over the lists at once and moving (69%, "64 of 64 projects · 574 of 1,058 threads · 249,500 of 461,124 events", "About 28 s left in this step"), never still over 0.59 s, `/hello` within 1 s, 60 s, the imported uberbot ran no turn, summary right, Continue saved (shots `update-running-2.png`, `update-done.png`) |
| I18 | pass, not rerun on rc.3 | 017382768d | Android emulator, hub of a55b979999 with a large home, throttled | banner over the lists and a thread, bar and counts, no close while it runs; the card live; the done card; the notice with the app in the background; Continue clears card and notice; 86 unit tests (`~/.cache/e2e-import014/android-017382768d/`). Not rerun on rc.3: there is no script for it yet; the app code is unchanged since (rc.3 carries it) |
| I19 | pass | d2685dbf68 (rc.3) | iOS Simulator on the Mac mini, app built from rc.3's commit, against rc.3's own `backplane-hub` (`HUB=` of `scripts/mobile/ios-migration-check.sh`), large home throttled | banner and the open card mid-import ("773 of 5,003 threads", "About 4 min left in this step"), the done card, the done banner back after a relaunch, gone after Continue and after another relaunch; unit tests 9 suites, migration 18/18 (`~/.cache/e2e-import014/ios-rc3-d2685dbf68/`) |
| I20 | not run here | - | the updater lane (t1793985969-64) | probation never rolls back a migrating hub and proves it after: the guard's `plan::holds_proof` on main (05e85b95cc), the large and the throttled update runs are that lane's, after this lands |

Not carried (for the release notes): the mailroom's run threads and mail; turn, queue, ask, wake, lock and usage state; links to other machines (link again in Settings, Devices); the Google connection; 0.14's deploys; a vault whose key is in Windows DPAPI; a bot folder over 2 GB, which stays in place. Keys, webhook secrets and logins come only with Import with keys. The update path (0.14.1 updates itself to 0.15.0, then the import) is the remote-op lane's (t1793985969-64): its shim sets `BACKPLANE_IMPORT_FROM` and setup offers the import as here.
