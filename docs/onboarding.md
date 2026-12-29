# Setting up Backplane

This guide follows the setup Backplane runs the first time you open it on a computer, on Linux, macOS and Windows. It has three steps: Hardware tools and agents, Create a project, and Meet bots. Setup resumes where you left it. Phones have no setup: they pair with a computer's hub and open your assistant.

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

To change it, open Settings, About, Setup & migration, go to step 1 and press Choose another. The old home stays as it is.

Connect to a hub on another computer connects this window to a hub that is already running. On that machine, open Settings, Devices, Add a device. Paste the pairing link here, or type the address and the short code.

### Moving from 0.14

Backplane 0.14 keeps its data in `~/.backplane-bend`. This version never changes that folder and refuses to use it as a home. Stop 0.14, then copy your threads into a new home:

```sh
scripts/migrate-from-bend.sh ~/.backplane-bend ~/.backplane/hub
```

The destination must be empty or missing, so run this before the first launch.

## What setup does

Setup opens after the hub starts. A top bar tracks the three steps (`1 of 3` to `3 of 3`).

| Control | What it does |
| --- | --- |
| Continue / Next | Moves to the next step. On step 1, Continue stays disabled until at least one agent or account is set up. |
| Back | Returns to the step before. |
| Finish later | Closes setup and keeps your place. Esc does the same. Setup returns at the next launch, and Finish setup in the sidebar brings it back sooner. |
| End setup | Stops setup for good. Settings, About, Setup & migration still runs it. |

Setup checks this machine each time you reach a step, so anything you install in another window shows as ready when you press Check again. It only reads: it runs `--version`, `claude auth status` and `codex login status`, and it never installs or signs in unless you press a button.

Setup does not open by itself on a home that already has projects and never ran it. Settings, About, Setup & migration runs it there. A home that finished the setup of an earlier version stays finished. One that stopped halfway opens at the mapped step of this setup.

## 1. Hardware tools and agents

Step 1 scans your computer for hardware toolchains and coding agents in one view.

**Hardware toolchains** are grouped side by side:
- **Electronics:** **KiCad**, **tscircuit**, and **KiCad Blood** (under KiCad).
- **Mechanical CAD:** **SolidCraft** (first) and **FreeCAD**.

Each tool shows whether it is installed (with its detected version or path) or missing, with a **Download / Install** action wired to Backplane's managed installer or official download flow.

**Agents and accounts** sit in a grid below, each with its provider logo, installed/working/set-up status, supported models, and configured accounts (including multiple accounts per provider). Click the **star** beside any set-up agent or account to make it the default. Use **Add another account** below the grid to connect an account or add additional accounts directly from setup.

**Continue gate:** You must set up at least one agent or account before continuing past step 1. Both the Continue button and the hub enforce this gate; once an agent or account is ready, Continue unlocks immediately.

Quiet rows at the bottom keep the anonymous-usage toggle, data folder choice (on desktop), Backplane Cloud / Enterprise sign-in, Git check (when missing), and the read-only Backplane 0.14 importer (when 0.14 data exists on this computer).

## 2. Create a project

Name your first project, confirm or edit its folder (default `~/Backplane/first-board`), and optionally pick a starting template. Pressing Continue creates the project on disk and in the hub before moving to step 3.

## 3. Meet bots

Introduces **Bots** in Backplane: persistent assistants you manage to handle surrounding work — prepping and placing orders, watching incoming emails, following up on threads and tasks, and coordinating ongoing work. Finish enters Backplane in your newly created project, with a direct button to open and manage bots.

## Keyboard shortcuts

Press `?` when no text box has the keyboard, or F1 anywhere, or pick Keyboard shortcuts in the palette (Ctrl+K, Cmd+K on macOS). The sheet lists every key by where it works, with this device's choices. Settings, Keyboard changes them.

## Linking another computer

Each computer runs its own hub. Linked hubs show each other's projects and threads in one sidebar. Hubs never link by themselves: open Settings, Machines, make a code on one computer and enter it with that computer's address on the other, then approve the request. Over ssh, `backplane pair --machine` does the same.

## Updates

A hub installed from a release checks for a new build every hour on its channel and installs it once no turn is running. If the new build fails its health check, the hub goes back to the one it had. A hub from a system package is updated by that package instead. Settings, Network and updates shows the version and the channel.

## Run setup again

Open Settings, About, Setup & migration. It lists each step as done, skipped or not done, with Go beside each, and Run setup again starts over. It detects what is done each time. On a phone, Settings, About, Setup & migration only says that setup runs on a computer.

## For developers

The steps are in `native/host/src/present/onboard.rs`; the Sign in step is `present/onboard_cloud.rs`, Your assistant is `present/onboard_uber.rs`, and Always-on's rows and presses are in `present/onboard_alwayson.rs`. To add a system, add an entry to `PLATFORMS` and a default home in `native/gpui/src/launch.rs`, then add its install commands to each `Agent`. The tests check the words of every entry. Windows is not in the list yet because there is no Windows machine to test on. `settings/onboard.rs` runs the checks and keeps them in the setting `onboard.checks`. The GPUI client draws setup in `native/gpui/src/screens/onboard.rs`, and the first window is `screens/first.rs`. Phones draw no setup: `onboard.view` answers no step, and `onboard.act` only carries out the 0.14 import card's buttons. The keys sheet is `native/gpui/src/screens/keysheet.rs`, from `keys::TABLE`.

All text follows the [unslop skill](https://github.com/cursor/plugins/blob/main/pstack/skills/unslop/SKILL.md).

`test/onboarding/run.sh` runs the first launch from a blank home in a private X server, with stand-in agents and real keys, verifies the step 1 gate (0 agents blocked, configured unlocked), star default persistence, project creation, and walks all three steps (`setup`, `project`, `bots`) to completion.
