<p align="left">
  <a href="README.jp.md"><img src="docs/media/readme/language-ja.svg" alt="日本語" width="92" height="28"></a>
  <a href="README.es.md"><img src="docs/media/readme/language-es.svg" alt="Español" width="92" height="28"></a>
</p>

<p align="center">
  <img src="docs/media/readme/backplane-banner.png" alt="Backplane, the default for agentic CAD">
</p>

<p align="center">
  <strong>Open-source workspace for agentic hardware development.</strong><br>
  Your agent edits KiCad, SolidCraft, and FreeCAD files while you inspect boards, schematics, 3D renders, and mechanical assemblies live.
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#cad">CAD</a> ·
  <a href="#orchestration">Orchestration</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#docs">Docs</a> ·
  <a href="https://github.com/BackplaneWorks/Backplane/releases/latest">Releases</a>
</p>

- **Your agent, your choice.** Claude Code, Codex, Grok, OpenCode, Muse Code, Antigravity, Pi, and Oh My Pi in one workspace.
- **Built for real CAD.** [Backplane KiCad](https://github.com/BackplaneWorks/Backplane_KiCad) exposes board and schematic IPC APIs for agents; embedded **SolidCraft** (and optional FreeCAD) handles parametric mechanical CAD.
- **Design history & review.** Board and schematic edits are checkpointed in git. Compare revisions, trace nets across history, and pin review comments directly to parts.
- **Desktop, web, and mobile.** Native GPUI desktop app, browser UI, and iOS/Android clients connect to one hub per machine, with multi-machine pairing over Tailscale.
- **MIT licensed.** Built and maintained by electrical engineers.

<p align="center">
  <img src="docs/media/readme/royalblue-viewers-200.png" alt="RoyalBlue54L in Backplane’s 3D, PCB, and schematic viewers">
</p>

## Install

### macOS (Apple silicon)

Download [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest), open it, and drag **Backplane** to **Applications**. Eject the disk image and open **Backplane** from Applications.

### Linux and optional macOS CLI install

```sh
{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh; } | sh
```

Then launch Backplane:
- **Linux:** run the command the installer prints, normally `"$HOME/.local/bin/backplane-app"` (or open **Backplane** from your applications menu).
- **macOS:** open **Backplane** from `~/Applications`, Spotlight, or Launchpad.

### All platforms

| Platform | Requirements | Install |
| --- | --- | --- |
| **Linux** (`x64`, `arm64`) | glibc Linux | One-liner above, or unpack [`backplane-v*-linux-<arch>-native.tar.gz`](https://github.com/BackplaneWorks/Backplane/releases/latest) and run `./backplane-gpui` in the extracted directory |
| **macOS** (`arm64`) | Apple silicon (M1+), macOS 13+ (KiCad: 15+) | [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest) |
| **Windows** (`x64`, experimental) | Windows 10/11 + Git for Windows | Download [`Backplane-Setup.exe`](https://github.com/BackplaneWorks/Backplane/releases/latest) and open it (0.17.5 and older: extract `backplane-v*-windows-x64-native.zip`, run `backplane-gpui.exe`) |
| **Android** | Android device | Install [`backplane-v*-android.apk`](https://github.com/BackplaneWorks/Backplane/releases/latest) and pair from **Settings → Machines** |
| **iOS** | Xcode (source build) | Build from source ([iOS guide](docs/ios-build.md)); public TestFlight pending App Store review |

**First run:** Onboarding detects installed agent CLIs (or lets you install/connect one), auto-downloads **Backplane KiCad**, and offers 1-click installs for **SolidCraft** (`v0.78.0`) and **FreeCAD** (also available anytime in **Settings → Editors**). Setup defaults to sharing anonymous usage counts when available. To opt out before finishing, choose **More options → Share anonymous usage → Off**. Later, use **Settings → About → Privacy** ([telemetry](docs/telemetry.md)).

<details>
<summary>Platform notes: macOS Gatekeeper & permissions, Windows install, headless server, uninstall</summary>

- **macOS (Apple silicon only — Intel Macs are not supported):**
  - While Apple reviews our Developer ID organization enrollment, builds are ad-hoc signed and unnotarized. If Gatekeeper blocks a download you trust, try opening Backplane once, then choose **System Settings → Privacy & Security → Open Anyway**.
  - On first access to Documents, Desktop, or Downloads, macOS prompts for permission for **Backplane**. If denied, re-enable it under **System Settings → Privacy & Security → Files and Folders**.
- **Windows:** `Backplane-Setup.exe` installs for your user (no administrator) into `%LOCALAPPDATA%\Backplane` with a Start menu shortcut and automatic updates, then opens Backplane. Windows SmartScreen may warn once since builds are not Authenticode-signed yet: **More info → Run anyway**. Uninstall from Windows **Settings → Apps**.
- **Headless / server install (Linux & macOS):** Run the installer with `BACKPLANE_NO_DESKTOP_APP=1` to install and start the hub alone under the guard.
- **Pairing phones or remote browsers:** Open **Settings → Machines → Add a device** for a pairing link, QR code, or short code.
- **Full guide & uninstall:** See [docs/install.md](docs/install.md) (including [macOS](docs/install.md#macos-apple-silicon), [Windows](docs/install.md#windows-x64-experimental), and nightly builds).

</details>

## Quick start

1. Open Backplane and add a project folder — an existing KiCad project, a mechanical project, or an empty folder.
2. Pick an agent, model, and reasoning effort below the composer.
3. Ask for a task: *"add a 3.3 V LDO and decoupling to the schematic"*, *"check the DRC and fix it"*, or *"design a two-part case for this board"*.
4. Follow changes live in the **Board**, **Schematic**, **3D**, and **Mech** tabs. Click components or nets to cross-probe between schematic and board, or right-click to send a location straight to chat.

<p align="center">
  <img src="docs/media/readme/agent-setup-200.png" alt="Backplane’s provider, model, and reasoning effort picker" width="760">
</p>

## CAD

Viewers update live as your agent edits the design.

- **Board, Schematic & 3D.** Hierarchical schematics, KiCad layer order and names, Split-view cross-probing, and net-color tracing across design history.
- **Backplane-eCAD.** Regular Backplane KiCad is the default. To try the experimental built-in editor (originated as a port of KiCad's board and schematic engine to Blood, compatible with KiCad files), choose **Settings → Labs → Backplane-eCAD → Install** and confirm. It installs alongside regular KiCad. Choose **Go back to** the regular version there to switch back.
- **Mech (SolidCraft & FreeCAD).** Embedded **SolidCraft** parametric CAD on desktop (1-click install of pinned `v0.78.0` in onboarding or **Settings → Editors**) plus STEP/GLB viewing on desktop, web, and phones via `backplane-step2glb`. Agents create and edit `.sc`/`.solidcraft` parts via `solidcraft_*` MCP tools (or FreeCAD scripts for `.FCStd`). Mechanical-only folders need no KiCad project — see the [mechanical quickstart](docs/mechanical.md).
- **History & review.** Compare revisions by sheet and layer, pin comments to a board or schematic, run BOM/ERC/DRC checks, and verify Gerbers against the netlist from the **Review** tab.
- **Skills.** Ships with [KiStack](https://github.com/BackplaneWorks/kistack) KiCad skills for schematics, layout, footprints, BOMs, and fabrication exports.
- **Ordering.** When a design has a fab spec, **Buy it** opens a thread that checks stock and readiness and pulls a quote. See [ordering](docs/order.md).

<p align="center">
  <img src="docs/media/readme/cad/pad-workbar-detail-200.png" alt="RoyalBlue54L J2 pad 1 and the +BATT net cross-probed in the schematic and board">
</p>

<p align="center">
  <img src="docs/media/readme/cad/cm5-mech-200.png" alt="A case assembly in Backplane’s mechanical viewer alongside the agent’s work">
</p>

## Orchestration

Projects contain threads. Agents can delegate to subagents on other providers, coordinate in peer [swarms](docs/SWARM.md) on a shared board, and message other threads. An **uberbot** gives you one top-level interface across projects, threads, and persistent bots.

On desktop, choose **Rename** from a thread’s menu to edit its title in the row, including under **Running** and **Waiting**.

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/overview.png" alt="Uberbot overview with projects, threads, and persistent bots"><br>
      <sub>Uberbot overview across projects, threads, and bots</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/delegation.png" alt="A thread coordinating Claude and Grok subagents"><br>
      <sub>Cross-provider delegation between Claude and Grok</sub>
    </td>
  </tr>
</table>

### Catbots

Catbots are persistent agents for ongoing jobs. Each has webhooks and scheduled routines, a **Mailroom** for asynchronous handoffs, and a **Space** where the bot serves a persistent web app.

<p align="center">
  <img src="docs/media/readme/mailroom-200.png" alt="A catbot’s Mailroom with conversations and an open message">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/webhooks.png" alt="A catbot’s Webhooks tab"><br>
      <sub>Webhooks and triggers</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/space.png" alt="A persistent control desk in a catbot’s Space"><br>
      <sub>Persistent Space dashboard</sub>
    </td>
  </tr>
</table>

## More features

- **Cross-references & links.** Reference threads (`>`), rooms (`#`), projects (`%`), and bots (`@`) right in the composer, with clickable links across the workspace.
- **Inline terminals.** Open interactive TUIs and shells directly inside a thread or docked beside it.
- **`/btw` side questions.** Ask quick questions without polluting the main thread context.
- **Secret vault.** Agents use API keys and tokens by name via `secret_run` without ever seeing their values.
- **Workflow built in.** Voice dictation, mobile push notifications, and git, worktree, and PR actions inside every thread.

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/features/inline-terminal-2x.png" alt="A read-only file open in Neovim in an inline terminal"><br>
      <sub>Inline terminal running Neovim</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/features/btw-autocomplete-2x.png" alt="The btw side-question command in the composer"><br>
      <sub><code>/btw</code> side question in the composer</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/media/readme/reference-menus-200.png" alt="Thread, room, project, and bot reference menus" width="640">
</p>

## How it works

One **Rust** hub (`backplane-hub`) runs per machine, supervised by the `backplane` guard (`native/guard`). It owns the append-only event log, agent processes, git and worktree state, file watchers, and local helper binaries (`backplane-step2glb`, `backplane-browser`, `backplane-voice`).

The native desktop app (**GPUI**, `native/gpui`), browser UI (`web/`), and native **iOS** (SwiftUI) and **Android** (Jetpack Compose) clients all connect to that hub, and your machines can pair directly over Tailscale. Agents edit boards and schematics through [Backplane KiCad](https://github.com/BackplaneWorks/Backplane_KiCad)'s IPC server and mechanical models through SolidCraft's MCP server.

## Docs

| Topic | Guides |
| --- | --- |
| **Getting started** | [Install](docs/install.md) · [Onboarding](docs/onboarding.md) · [Settings](docs/settings.md) · [Secrets](docs/secrets.md) · [Telemetry](docs/telemetry.md) |
| **CAD & fabrication** | [KiCad IPC](docs/kicad-ipc.md) · [Mechanical CAD](docs/mechanical.md) · [Design review](docs/design-review.md) · [Ordering](docs/order.md) |
| **Orchestration** | [Bots, rooms & routines](docs/bots.md) · [Swarms](docs/SWARM.md) · [Uberbot](docs/uber.md) · [Git & worktrees](docs/git.md) · [Terminals](docs/terminal.md) · [Voice](docs/voice.md) |
| **Development** | [`AGENTS.md`](AGENTS.md) · [Hub API](docs/HUB-API.md) · [Phone protocol](docs/PHONE-DATA.md) · [Mobile apps](mobile/README.md) · [iOS build](docs/ios-build.md) |

## Contributing

Issues and pull requests are welcome.

- **Prerequisites:** **Rust** (`native/host`, `native/gpui`, `native/guard`, `native/voice`), **Bun** (web client `web/` and `tools/browser`), and optionally **C++ / OpenCascade** (`native/step2glb`) or **Xcode / Android SDK** (`mobile/`).
- **Backplane-eCAD**, the desktop client's built-in KiCad-compatible editor, is a Cargo git dependency ([BackplaneWorks/Backplane-eCAD](https://github.com/BackplaneWorks/Backplane-eCAD)). Without access to it, build the client in `native/gpui` with `../../scripts/cargo-q build --locked --no-default-features --config no-blood/config.toml`.
- **Where to start:** Read [`AGENTS.md`](AGENTS.md) for the repository layout, build/test commands, and conventions. See [side-by-side dev](docs/SIDE-BY-SIDE.md), [dev reload](docs/DEV-RELOAD.md), and the [mobile guide](mobile/README.md) for local workflows.

## License

MIT. See [LICENSE](LICENSE). The [KiCad fork](https://github.com/BackplaneWorks/Backplane_KiCad) retains KiCad's licensing. Backplane-eCAD, the experimental KiCad-compatible editor built into Backplane, is [GPL-3.0-or-later](deploy/licenses/kicad-blood/LICENSE). The STEP converter (`native/step2glb`) links Open CASCADE Technology (LGPL-2.1 with Open CASCADE's exception); see [third-party licensing](deploy/licenses/step2glb/NOTICE.md).

<p align="center">
  <img src="docs/media/readme/cad/cats-footer-200.png" alt="Three Backplane cats" width="216" height="72">
</p>
