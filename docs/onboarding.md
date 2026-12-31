# Setting up Backplane

This guide follows the setup Backplane runs the first time you open it on a computer, on Linux, macOS and Windows. It has three steps: Tools and agents, Create a project, and Meet your bots. Setup resumes where you left it. Phones have no setup: they pair with a computer's hub and open your assistant.

## Install

### Linux

```sh
{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh; } | sh
"$HOME/.local/bin/backplane-app"
```

It takes curl, or wget where there is no curl (a stock Ubuntu desktop has only wget).

The installer supports x64 and arm64. It puts Backplane in `~/.local/share/backplane`, links `backplane` into `~/.local/bin` and adds Backplane to your applications menu. If your shell cannot find `backplane`, add `~/.local/bin` to your `PATH`.

### macOS

On Apple silicon, download [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest), open it, and drag **Backplane** to **Applications**. Open Backplane from Applications.

macOS builds are not notarized yet. If macOS refuses to open the app, try to open it, then choose Open Anyway in System Settings, Privacy and Security. This is needed once.

## First launch

The first window asks where Backplane keeps your data. That is one folder on this computer, with your threads, settings and keys. A background program, the hub, runs your agents from it.

| System | Default home |
| --- | --- |
| Linux | `~/.backplane/hub` |
| macOS | `~/Library/Application Support/Backplane/hub` |

Press Use this folder to take the default, or Choose a folder for another. A folder that already has a hub's data opens as it is. The hub takes the first free port from 3800 to 3899 and keeps running when you close the window, so agents finish their work. Later launches go straight to the same home.

To change it, open Settings, About, Setup & migration, go to step 1 and press Choose another. The old home stays as it is.

Connect to a hub on another computer connects this window to a hub that is already running. On that machine, open Settings, Machines, Add a device. Paste the pairing link here, or type the address and the short code.

### Moving from 0.14

Close 0.14. In Backplane on the same computer, open **Settings → About → Setup & migration → Import from 0.14**. Choose **Count** to see what is new. **Import** copies your work into the current home, even if it already contains threads. Choose **Import with keys** only if you also want keys and sign-ins copied. The [importer](IMPORT-0.14.md) leaves the old home unchanged.

On Linux, if you have a source checkout and want to copy the old home into an empty or missing folder before first launch, you can instead run this from the checkout. This also copies devices and secrets.

```sh
scripts/migrate-from-bend.sh ~/.backplane-bend ~/.backplane/hub
```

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

## 1. Tools and agents

Step 1 scans your computer for hardware toolchains and coding agents in one view.

**Hardware toolchains** are grouped side by side:
- **Electronics:** **KiCad**, **tscircuit**, and **Backplane-eCAD** (under KiCad).
- **Mechanical CAD:** **SolidCraft** (first) and **FreeCAD**.

Each tool has its own logo and shows whether it is installed (with its detected version or path) or missing, with a **Download / Install** action wired to Backplane's managed installer or official download flow.

**Agents** sit in a grid below, each with its provider logo, installed/working/set-up status, supported models, and the accounts it has. Click the **star** beside any set-up agent or account to make it the default. More accounts of one provider are added later, in Settings, Accounts.

Every agent that is missing has an **Install** button. It works on Linux, macOS and Windows, needs no Node.js on the computer, and shows its progress in the agent's row. When it ends, setup looks for the agent again.

| Agent | What Install runs |
| --- | --- |
| Claude Code, Antigravity, Grok Build | The vendor's own install script. |
| Codex | A pinned release from GitHub, checked by size and sha256. |
| Muse Code | Meta's install script (`https://dev.meta.ai/install.sh`, `install.ps1` on Windows). |
| OpenCode | Its install script. On Windows, its latest GitHub release, checked against the sha256 GitHub lists. |
| Oh My Pi | Its install script (`https://omp.sh/install`, `install.ps1` on Windows), asked for the prebuilt program. |
| Pi, DeepSeek Harness | The npm package `@earendil-works/pi-coding-agent` or `@deepseek-ai/dsh`, in Backplane's tools folder with its own pinned Node.js. |

**Continue gate:** You must set up at least one agent or account before continuing past step 1. Both the Continue button and the hub enforce this gate; once an agent or account is ready, Continue unlocks immediately.

Quiet rows at the bottom keep the anonymous-usage toggle, data folder choice (on desktop), Backplane Cloud / Enterprise sign-in, Git check (when missing), and the read-only Backplane 0.14 importer (when 0.14 data exists on this computer).

## 2. Create a project

Say what you want to build, or leave the box blank. Under it are three examples: an air quality sensor, a brushless motor driver and a LoRa GPS tracker. Each asks for the electronics, their simulation and the mechanical parts. Pressing one puts its prompt in the box, to use as it is or to edit, and names the project unless you already have.

Then confirm the name and the folder (default `~/Backplane/first-board`; a typed folder with no typed name gives the project its own name). Create project makes the project on disk and in the hub before moving to step 3. Its first thread starts with your prompt, on the default agent. With a blank box the project is empty and its thread waits for you.

## 3. Meet your bots

Four cards say what bots do: prepare orders, watch your email, follow up on work and coordinate agents. Under them you make the first one, your uberbot. Type a name, or leave the box blank for the default. The cat beside it is the bot's own: press a colour, or Custom for any other, and the cat takes it at once. Its own gives back the coat that comes with the name.

Create bot makes the bot with that name and colour and opens your new project. Skip for now opens the project without a bot. You can make one later with Create Uberbot, in the top bar and in the sidebar's Crew: it asks for the same name and colour, and goes away once the hub has an uberbot.

## Keyboard shortcuts

Press `?` when no text box has the keyboard, or F1 anywhere, or pick Keyboard shortcuts in the palette (Ctrl+K, Cmd+K on macOS). The sheet lists every key by where it works, with this device's choices. Change them in Settings → Keybinds.

## Linking another computer

Each computer runs its own hub. Linked hubs show each other's projects and threads in one sidebar. Hubs never link by themselves: open Settings, Machines, make a code on one computer and enter it with that computer's address on the other, then approve the request. Over ssh, `backplane pair --machine` does the same.

## Updates

A hub installed from a release checks for a new build every hour on its channel and installs it once no turn is running. If the new build fails its health check, the hub goes back to the one it had. A hub from a system package is updated by that package instead. Settings → About shows the version and the channel.

## Run setup again

Open Settings, About, Setup & migration. It lists each step as done, skipped or not done, with Go beside each, and Run setup again starts over. It detects what is done each time. On a phone, Settings, About, Setup & migration only says that setup runs on a computer.

## For developers

The steps are in `native/host/src/present/onboard.rs`; the organization sign-in is `present/onboard_cloud.rs`, the first bot and its cat are `present/onboard_uber.rs`, and Always-on's rows and presses are in `present/onboard_alwayson.rs`. To add a system, add an entry to `PLATFORMS` and a default home in `native/gpui/src/launch.rs`, and its install plans to `settings/tools_install.rs` `plan`. The tests check the words of every entry. `settings/onboard.rs` runs the checks and keeps them in the setting `onboard.checks`. The GPUI client draws setup in `native/gpui/src/screens/onboard.rs`, and the first window is `screens/first.rs`. Phones draw no setup: `onboard.view` answers no step, and `onboard.act` only carries out the 0.14 import card's buttons. The keys sheet is `native/gpui/src/screens/keysheet.rs`, from `keys::TABLE`.

All text follows the [unslop skill](https://github.com/cursor/plugins/blob/main/pstack/skills/unslop/SKILL.md).

`test/onboarding/run.sh` runs the first launch from a blank home in a private X server, with stand-in agents and real keys, verifies the step 1 gate (0 agents blocked, configured unlocked), star default persistence, an example prompt, project creation with that prompt, and walks all three steps (`setup`, `project`, `bots`): it picks a colour for the cat, skips the bot, then makes one with Create Uberbot. `bun web/test/onboard-live.mjs HUB_BIN OUT_DIR` does the same in the Web app, and also makes a bot from step 3.
