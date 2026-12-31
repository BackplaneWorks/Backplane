# MCP servers

Settings › Agents › MCP servers is one list of MCP servers that every agent Backplane runs gets: Claude, Codex, Antigravity, Grok, OpenCode. Adding a server to Codex or Claude Code on the desktop does not change Backplane. It keeps its own list, and Import brings theirs in. Backplane's own `backplane` server is always there. `pcbparts`, the parts search, is built in and can be turned off.

The code is in `native/host/src/mcpx/`. The pages are drawn by `native/gpui/src/screens/cards.rs`, `mobile/ios/Backplane/DataMcp.swift` and `mobile/android/.../DataMcp.kt`.

## Adding a server

- **Paste.** Paste what a vendor's docs give, and the page reads it as you type (`parse.rs`). It shows one card per server it found, each with a tick. It reads:
  - `mcpServers` JSON (Claude Code, Claude Desktop, Cursor, Windsurf, Gemini CLI);
  - VS Code's `servers`, with its `inputs`, and `mcp.servers` in its settings;
  - OpenCode's `mcp`, and Zed's `context_servers`;
  - Codex's TOML `[mcp_servers.<name>]` tables, or dotted keys;
  - a single server object, or a `"name": {…}` copied without its braces;
  - a `claude mcp add …` or `codex mcp add …` line, a bare command (`npx -y @scope/server`, `KEY=v uvx pkg`), or a URL.

  JSON with comments and trailing commas (JSONC) is read too.
- **Command.** A name, the command as it would be typed in a shell, `KEY=value` lines for the environment, and a folder.
- **Remote URL.** Streamable HTTP or the older SSE, with `Name: value` header lines.
- **Gallery** (`gallery.rs`). Every entry was checked to exist on 2026-11-11: each page was read, and each remote endpoint answered an unauthenticated `initialize`. The vendor documentation servers are:
  - Microchip MPLAB Docs and Microchip Product Data (both official, remote, no key);
  - the ESP Component Registry (Espressif, remote);
  - STM32 Docs (community, `uvx`).

  The other entries are KiCad MCP Pro (community), DeepWiki, Context7 (its key is optional), GitHub (a token is needed), and the MCP reference servers: fetch, filesystem, git, time, memory and everything.

  "Community" on a card means the server is not made by the vendor. Four vendor servers want an OAuth sign-in, which Backplane does not do yet: Espressif's docs, Nordic, NXP and Silicon Labs. They are listed as "Needs sign-in" with a link, and cannot be added. No Raspberry Pi documentation MCP server was found.
- **Import** (`import.rs`). This reads the servers already set up in the person's tools, and changes nothing of theirs:
  - Claude Code: `~/.claude.json`, at the top and per project, and each project's `.mcp.json`;
  - Codex: `~/.codex/config.toml`, or `$CODEX_HOME`;
  - Cursor, VS Code (`mcp.json` and `settings.json`), Claude Desktop, Windsurf, Gemini CLI and OpenCode, in their Linux, macOS and Windows places, plus the project-level files of each project.

  Every server found is ticked, except one that is already here (same command and arguments, or same URL). **Keep in sync** makes an imported server follow its file: the command, env, URL and headers come from the file, and the person's on/off, scope and tools stay theirs. Synced servers are read again when the hub starts and on every Import.

Each new server is tested as soon as it is added.

## Secrets

A key is never written in plain text, neither in `servers.json` nor in any provider's config. An env value or header is either text or a vault reference (`{"k","v","secret":true,"pre"}`, where `v` is the vault name). A value is treated as a secret when:
- its name looks like one (KEY, TOKEN, SECRET, PASSWORD, AUTH, PAT, BEARER, COOKIE, CREDENTIAL…);
- or it is a placeholder (`${VAR}`, `${input:x}`, `<YOUR_KEY>`, `YOUR_API_KEY`).

A real value pasted or imported under a secret name goes straight to the vault as `mcp-<id>-<key>` (vault rules: docs/secrets.md). A placeholder becomes a reference to fill in: the card says "Needs a key" and shows a masked field, which saves through the vault's own path (`secret.set`, never a page action). `Bearer ` and `Token ` stay in front of the value (`pre`), so the vault holds only the token. Removing a server deletes its own `mcp-<id>-*` secrets if no other server uses them.

## How agents get them

Each agent process is started with the servers its thread gets (`svc::launch`, `gen.rs`). A thread gets a server when it is on and in scope:
- **Agents:** all, or the chosen providers.
- **Projects:** all, or the chosen projects. The scope is applied when an agent starts. Nothing is written into the project's own folder.
- **Bots:** every bot, none, or the chosen bots. A person's own threads are not affected by the bot choice.

**Stdio servers go through the hub's wrapper:** `backplane-hub --mcp-run <id>` (`run.rs`). The wrapper asks the hub, over the thread's own MCP endpoint (`backplane/mcp_spec`), for the command and its env with the vault's values put in. The hub answers only for a server that thread gets, and only for its current agent process. The wrapper then does the following:
- starts the server where the agent runs, on the agents' PATH;
- passes JSON-RPC lines both ways;
- takes the tools that are turned off out of `tools/list`, and answers a call to one with an error;
- asks the hub before each tool call whether the server is still on and still this thread's (`backplane/mcp_may`): one turned off during a turn is not called again in it. A hub that does not answer within 5 seconds refuses nothing, and is not asked again for a minute;
- reports each tool call (the card's "used … ago") and a server that dies (its error and the end of its stderr).

So no secret is ever on a command line or in a file, and every provider gets the same tool filter.

**Remote servers are given to each provider in its own form:**

| Provider | Config | A secret header |
|---|---|---|
| Claude Code | `--mcp-config` JSON (`type` http/sse, `url`, `headers`), and `--disallowedTools mcp__<id>__<tool>` for turned-off tools | `headersHelper` runs `backplane-hub --mcp-headers <id> <url>`, which prints the headers |
| Codex | `-c mcp_servers.<id>.url=…`, `http_headers`, `disabled_tools`, `startup_timeout_sec`, and `tool_timeout_sec`: one hour for one call, local servers too, unless the person set a value for that server in Codex's `config.toml` (theirs is kept). Backplane’s own server sets `tool_timeout_sec` to 86400 so long operations can finish within their hub deadlines. | `env_http_headers`: an env variable of the Codex process named `BACKPLANE_MCP_<ID>_<n>_TOKEN`, which Codex's shell policy keeps out of the commands it runs |
| Antigravity, Grok, OpenCode (ACP) | `mcpServers` in `session/new` / `load` / `resume` | `headers` on the agent's stdin |
| Antigravity CLI (`agy`) | `~/.gemini/config/mcp_config.json` entries calling `backplane-hub --mcp-run <id>` (for stdio, HTTP and SSE servers), plus `pcbparts` as `serverUrl` | `--mcp-run <id>` resolves vault secrets via `backplane/mcp_spec` and passes remote headers to `curl` through a `0700` `-K` config file (never in `mcp_config.json` or `argv`) |

Muse, Pi and Oh My Pi still get Backplane's own server and none of the list.

**The built-in parts search (pcbparts) reaches every provider** while it is on (`mcp.pcbparts`): Claude's `--mcp-config`, Codex's `-c mcp_servers.pcbparts.url`, the ACP agents' `mcpServers` (`gen::acp`), Muse's session `config` (`msp.rs`), Pi's and Oh My Pi's extensions (`BACKPLANE_PI_PCBPARTS`, `BACKPLANE_OMP_PCBPARTS`), and the agy CLI's `~/.gemini/config/mcp_config.json` (`"pcbparts": {"serverUrl": …}`, kept while it is on and taken out when it is turned off; a `pcbparts` of the person's own is left as it is). agy answers a call to a server it was never given with "tool X is not enabled for server pcbparts".

**Agents reach it at the hub's own address** (`mcpx/parts.rs`): `/mcp/<thread>.<gen>/parts` on the hub's MCP port, with the thread's own key. What a program asks at its start (`initialize`, `tools/list`, ...) is answered from a saved copy of the service's list, word for word, so a slow or silent service holds no agent up. Only `tools/call` goes to `https://pcbparts.dev/mcp`, through one shared client (`mcpx/remote.rs`): the tool's name and arguments, nothing about the thread or the machine. The off switch, the company policy (`parts.read`) and the thread's sandbox network setting are checked at every call.

- The list ships with the app (`mcpx/pcbparts.json`), is kept in `<home>/mcp/pcbparts.json`, and is asked again in the background at an agent's start when it is 6 hours old, or after a call that says a tool is unknown. A bad answer never replaces a good list. A new list is given to processes that start after it.
- `setting.set` `mcp.pcbparts.direct` = `on` gives agents the service's own address again, each from its next start. The hub does the same by itself when it runs with `HTTPS_PROXY`, `ALL_PROXY` or `NODE_EXTRA_CA_CERTS` set: programs know how to use those, its own client does not.
- The address carries the thread's key, and whoever has the key can call Backplane's tools as that thread. The variables an agent's process may hold it in are one list, `gen::KEY_VARS`: a person's own stdio server is started without them, and a test reads every provider's `env` against it.
- Oh My Pi asks all its servers at the same time and registers them in one order (Backplane's own, pcbparts, the project's), each as soon as those before it are in.
- The agy CLI always has the service's own address: its config file is shared by all threads and cannot hold a thread's key.
- The card in Settings → Agents → MCP servers says when the service itself last answered the hub, or how it failed.

**Changes apply from each thread's next turn, without a hub restart.** Codex and the ACP agents start a session per turn. A Claude process lives across turns, so the list's fingerprint is part of its agent key: when its servers change, it is started again at its next turn on the same session.

**Machines.** A server runs where the agent runs, which is the hub's machine. Each hub has its own list, and each machine's Settings shows that machine's list. A stdio card whose command is not found on that machine says "Not on <machine>".

## Waiting for a person

A provider can put its own deadline on any MCP request, even if the transport
stays connected. When a live tool opens a question or approval, the hub returns
an `awaiting person` receipt. The agent ends its turn. The hub keeps the
original operation pending and wakes that thread with the masked result once
the person responds. This also works through the stdio bridge. An approved
operation runs once. The agent must not repeat it. For an external MCP server
that rejected a request with HTTP 401, a successful sign-in wakes the agent to
retry. Credentials stay in the wrapper.

Claude permissions use the control stream (`--permission-prompt-tool stdio`)
so Claude gets the decision for the original request. Direct MCP callers
without a provider generation receive their answer on the original connection.
HTTP keep-alive limits apply between requests. No socket heartbeat is needed
to keep a pending provider card alive.

Stop and Delete cancel waiting operations. An agent's `ask_user` card is kept
whole in the log (`wake` on its `AskOpened`), so it stays open over a hub restart,
and its answer closes it and wakes the thread in one commit. Dismissing it (the ×
in the card's corner, on every client) is the empty answer: it closes the same way,
and the agent is told to go on by its own judgment and not to ask again (never that
anything was approved). Every question says so to its agent: `ask_user` and Claude's
own question tool in their result, an order's question, a Pi or Oh My Pi dialog
(whose own answer is only "cancelled") and a dismissed `secret_request` in a note
that wakes the thread. An approval, a settings proposal and a plan have no ×: they
are answered by name. A hub restart
interrupts all other waiting calls and records the unanswered requests. An agent
that had ended its turn to wait for one is told once that nothing was done. Order cards with a saved file list
retain their normal recovery behavior.

## Status, check and tools

A card shows:
- the server's tile, name, transport and status pill: Ready, Checking, Needs a key, Not on <machine>, Error, Off or Not checked;
- its command or URL;
- its tool, resource and prompt counts, its last use, and its scope.

Opening a card shows its check, its last error with stderr, the scope chips, its tools (each with a switch), and Test, Edit, Duplicate and Remove (Remove asks twice).

**Test** (`health.rs`) starts the server as an agent would, sends `initialize`, then lists its tools, resources and prompts. It waits up to 90 s, because a first `npx` or `uvx` downloads the package.
- A stdio server runs here.
- A remote server is reached with curl. Its headers go in a 0600 config file, never on the command line. Streamable HTTP keeps the session id the server gives; SSE waits for the stream's `endpoint` event. Each message is handed to the agent as it arrives, and a call ends with its own answer, even when the server leaves the stream open. A tool call may be silent for 24 hours (the limit the agents are given, so the agent gives up first). Any other request has 120 seconds in all, whatever the server sends meanwhile, and so has a call once the agent no longer waits for it. Connecting has 30 seconds. A request is sent again only after a 401.

Reports, the last use and the last error are kept in `<home>/mcp/state.json`.

## Agents managing servers

The `backplane` MCP server has these tools (`tools.rs`):
- `mcp_list`
- `mcp_add` (fields, a `snippet` as the person would paste it, or a `gallery` id)
- `mcp_update`
- `mcp_remove`
- `mcp_test`
- `mcp_import` (without `picks` it lists what it found; with `picks` it imports them)

They use the same list and the same per-provider config as Settings.

**Confirm by default.** A server runs code on this machine. So adding one, turning one on, or changing what it runs opens an approval card in the thread (tool `mcp_server`), and the person accepts with one tap. Turning a server off, narrowing its scope, turning tools off and removing a server apply at once. Settings → Agents → Server changes → Add tool servers without asking lets a project's agents skip the card (`mcp.agents.<project>` = `allow`). The agent's turn ends, and a message tells it the result. It gets the server from its next turn.

**Secrets.** A key in plain text is refused, with the fix in the error: `secret_request` a name, then pass `{"secret": "<name>"}` (with `"prefix": "Bearer "` for a header). A snippet that carries a real key is refused the same way. An import whose file has keys in it must be done by the person, because only their Import moves keys to the vault.

## Pages and protocol

- The desktop draws the page through the presenter (`present/settings.rs` `mcp`). Its state is in the drafts `@mcp.*`, and what is typed is in `@f.m*`.
- The phones use `mcp.page {ui, fields}` → `{rows, ui}` and `mcp.page.act {action, value, ui, fields}` → `{rows, ui}` (feature `mcpsettings`).
- The rows are the usual `{label, note, buttons, fields}`, so an older client still draws them, plus a `kind`: `head`, `group`, `card`, `tool`, `notice`, `code`, `empty`, `panel`, `paste` or `actions`. A row with `in: true` is drawn inside the opened card above it (page.rs has the schema).
- Presses that only move the page are `page::step`, a pure function every client shares.

## Tests

- **Unit tests:** `mcpx::*` in `native/host`:
  - every parser: each JSON shape, TOML, command lines, JSONC;
  - every generator: Claude, Codex (each `-c` value read back as TOML) and ACP;
  - import from a sample home, and sync;
  - the gallery (each entry makes a valid server);
  - the page rows and steps, the wrapper's tool filter, the live check against a real stdio server, and the agent tools' refusal of plain keys.

  Also `screens::cards` in `native/gpui`, and `McpPageTests` (iOS) and the Android unit tests for the phones.
- **End to end:** `test/e2e/mcp/real.sh <hub>` runs on a temp hub home, never the live one.
  1. It adds a stdio probe server (`probe_server.py`) the way Settings does, with its key typed into the env, and pastes `npx -y @modelcontextprotocol/server-everything`.
  2. It waits for both to be Ready.
  3. It runs a **real Claude turn and a real Codex turn** that call the probe's `stamp` and everything's `echo`.
  4. It checks that the vault's key reached the server's environment, and that the key is in no file of the hub's home except the sealed vault.
  5. It checks that a turned-off tool was never called.
  6. It has Claude `mcp_add` the gallery's `time`, and checks that nothing is added until the confirm is accepted.

  Part 2 (`SKIP_REAL=1` runs it alone) imports from a sample `~/.codex/config.toml` and `~/.claude.json`.
- **Screenshots:** `scripts/desktop-mcp-shot.sh` (desktop, `THEME=dark|light`).

## Project MCP discovery follow-up

The thread’s Context & Prompt inspector reviews project MCP commands and URLs before enabling their configuration. Approval applies to the file’s exact bytes at its reviewed checkout path. Changes take effect at the next provider launch.

Grok, Muse, and Antigravity can also discover project MCP files directly. Backplane refuses launches when it detects a conflicting native configuration in those runtimes. Standalone Antigravity also lacks a verified way to pass Backplane’s approved list. Follow-up work is to suppress native discovery per launch, pass the approved list explicitly, and verify both behaviors against each supported CLI with a harmless stand-in MCP server.
