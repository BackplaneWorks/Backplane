# Setting up Backplane

This guide follows the setup Backplane runs the first time you open it on a computer, on Linux, macOS and Windows. It has three short steps (Welcome, Agents and tools, and Start building). Every step can be skipped, and setup resumes where you left it. Phones have no setup: they pair with a computer's hub and open your uberbot.

## Install

### Linux

```sh
{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh; } | sh
backplane
```

It takes curl, or wget where there is no curl (a stock Ubuntu desktop has only wget).

The installer supports x64 and arm64. It puts Backplane in `~/.local/share/backplane`, links `backplane` into `~/.local/bin` and adds Backplane to your applications menu. If your shell cannot find `backplane`, add `~/.local/bin` to your `PATH`.

### macOS

Backplane runs on Apple silicon. Run the same install command, or unpack the release archive and move `Backplane.app` to Applications.

macOS builds are not notarized yet. If macOS refuses to open the app, try to open it, then choose Open Anyway in System Settings, Privacy and Security. This is needed once.

## First launch

The first window asks where Backplane keeps your data. That is one folder on this computer, with your threads, settings and keys. A background program, the hub, runs your agents from it.

| System | Default home |
| --- | --- |
| Linux | `~/.backplane/hub` |
| macOS | `~/Library/Application Support/Backplane/hub` |

Press Use this folder to take the default, or Choose a folder for another. A folder that already has a hub's data opens as it is. The hub takes the first free port from 3800 to 3899 and keeps running when you close the window, so agents finish their work. Later launches go straight to the same home.

To change it, open Settings, Setup, go to Welcome and press Choose another. The old home stays as it is.

Connect to a hub on another computer connects this window to a hub that is already running. On that machine, open Settings, Devices, Add a device. Paste the pairing link here, or type the address and the short code.

### Moving from 0.14

Backplane 0.14 keeps its data in `~/.backplane-bend`. This version never changes that folder and refuses to use it as a home. Stop 0.14, then copy your threads into a new home:

```sh
scripts/migrate-from-bend.sh ~/.backplane-bend ~/.backplane/hub
```

The destination must be empty or missing, so run this before the first launch.

## What setup does

Setup opens after the hub starts. The list on the left shows the three steps (`1 of 3` to `3 of 3`; `2 of 2` for Bot-Only Enterprise seats). A filled square is done, a dash is skipped and an empty square is still to do.

| Control | What it does |
| --- | --- |
| Next or Skip step | Moves on. Skip step marks an unfinished step as skipped. Enter does the same. |
| Back | Returns to the step before. |
| A step in the list | Goes straight to it. |
| Finish later | Closes setup and keeps your place. Esc does the same (on Done, Esc is Done). Setup returns at the next launch, and Finish setup in the sidebar brings it back sooner. |
| End setup | Stops setup for good. Settings, Setup still runs it. Done has neither this nor Finish later: its Done button ends setup. |

Setup checks this machine each time you reach a step, so anything you install in another window shows as done when you press Check again. It only reads: it runs `--version`, `claude auth status` and `codex login status`, and it never installs or signs in unless you press a button.

Setup does not open by itself on a home that already has projects and never ran it. Settings, Setup runs it there. A home that finished the setup of an earlier version stays finished. One that stopped halfway opens at the first step of this setup that is not done.

## 1. Welcome

Choose **Backplane Enterprise** (your organization's providers, policy and settings, already set up; Sign in opens your browser and the screen updates when you finish there) or **Local** (your own provider logins, no account needed). With Enterprise, org-managed agents and Bot-Only steps are skipped automatically; signing out restores them.

Under the cards are the anonymous-usage toggle, Change data folder (on desktop), and the read-only Backplane 0.14 importer when 0.14 data exists on this computer.

## 2. Agents and tools

Backplane proactively checks this computer on startup and combines coding agents and CAD tools on one screen. Agents already on the computer are picked up with nothing typed: they are looked for where a terminal finds them (the hub's `PATH`, the login shell's, and each agent's usual install folder), and every one found has a row of its own, with a tick when it is ready for tasks. Ready means installed and signed in: Claude Code, Codex and Antigravity are asked with their own status command, and Grok Build, Muse Code, OpenCode and Pi are read from the sign-in file each keeps (only whether it holds a sign-in; no name or key is read out). Ready agents come first, then the ones that still need a sign-in or an update, each with the press or the command that does it. The agents not installed sit behind **Install another**; when none is found they are offered at once (Claude Code, Codex, Antigravity, Grok Build, plus More agents) with one-click Install or Connect. A test hub on stand-in agents (`BACKPLANE_AGENTS`) or a temporary home sees only what is in that folder and that home, never the person's own agents.

Design tools sit right below: **KiCad** (auto-downloads Backplane KiCad when missing), **Git**, **SolidCraft**, and **FreeCAD**. Missing mechanical tools never block setup.

## 3. Start building

Pick an existing folder or accept the default (`~/Backplane/first-board`), optionally type or click a starter prompt, and press **Create project and open** (or **Create and start**). In one click Backplane creates your project, starts your first thread if you entered a task, creates your assistant, and lands you directly in your workspace.

The **Your assistant** row says what the assistant is: often the main way to use Backplane, the one you talk to directly to create and coordinate threads across projects, with a persistent memory of your projects, preferences and context. The **Name** row under it starts empty: you name your own assistant there, and one left blank (or a skipped setup) is named `Assistant`. An assistant made before keeps the name it has. Click **Customize** to pick its cat and colour, or to move it to an always-on Cloud VM or another machine. **Pair a phone** sits below as an optional QR code row. A four-card quick guide summarizes Projects, Threads, Assistant, and Viewers/Shortcuts (`?`).

## Keyboard shortcuts

Press `?` when no text box has the keyboard, or F1 anywhere, or pick Keyboard shortcuts in the palette (Ctrl+K, Cmd+K on macOS). The sheet lists every key by where it works, with this device's choices. Settings, Keyboard changes them.

## Linking another computer

Each computer runs its own hub. Linked hubs show each other's projects and threads in one sidebar. Hubs never link by themselves: open Settings, Machines, make a code on one computer and enter it with that computer's address on the other, then approve the request. Over ssh, `backplane pair --machine` does the same.

## Updates

A hub installed from a release checks for a new build every hour on its channel and installs it once no turn is running. If the new build fails its health check, the hub goes back to the one it had. A hub from a system package is updated by that package instead. Settings, Network and updates shows the version and the channel.

## Run setup again

Open Settings, Setup. It lists each step as done, skipped or not done, with Go beside each, and Run setup again starts over. It detects what is done each time. On a phone, Settings, Setup only says that setup runs on a computer.

## For developers

The steps are in `native/host/src/present/onboard.rs`; the Sign in step is `present/onboard_cloud.rs`, Your assistant is `present/onboard_uber.rs`, and Always-on's rows and presses are in `present/onboard_alwayson.rs`. To add a system, add an entry to `PLATFORMS` and a default home in `native/gpui/src/launch.rs`, then add its install commands to each `Agent`. The tests check the words of every entry. Windows is not in the list yet because there is no Windows machine to test on. `settings/onboard.rs` runs the checks and keeps them in the setting `onboard.checks`. The GPUI client draws setup in `native/gpui/src/screens/onboard.rs`, and the first window is `screens/first.rs`. Phones draw no setup: `onboard.view` answers no step, and `onboard.act` only carries out the 0.14 import card's buttons. The keys sheet is `native/gpui/src/screens/keysheet.rs`, from `keys::TABLE`.

All text follows the [unslop skill](https://github.com/cursor/plugins/blob/main/pstack/skills/unslop/SKILL.md). The test `every_word_follows_unslop` checks each string on each system.

`test/onboarding/run.sh` runs the first launch from a blank home in a private X server, with stand-in agents and real keys, and walks the seven steps and Done.
