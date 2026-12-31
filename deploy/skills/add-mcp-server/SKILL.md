---
name: add-mcp-server
description: "Use when discovering, testing, scoping, or registering custom MCP servers across Backplane providers."
---

# add-mcp-server

Backplane keeps one hub-managed list of MCP servers (`mcp_*` tools and Settings › Agents › MCP servers) and delivers each enabled, in-scope server to every provider it runs (Claude Code, Codex, Antigravity/`agy`, Grok, OpenCode, and Muse where supported). Editing `~/.claude.json` or `~/.codex/config.toml` directly does not register a server with Backplane.

## Workflow

1. **Inspect what is already configured.**
   - Call `mcp_list` first to see existing custom servers, built-ins (`backplane`, `pcbparts`), status, tools, and whether adding asks the person first (`adding_asks_the_person`).
   - Optionally call `mcp_import` without `picks` to discover servers already configured in desktop tools (Claude Code, Codex, Cursor, VS Code, Claude Desktop, Windsurf, Gemini CLI, OpenCode).

2. **Handle secrets safely (vault only — never plaintext).**
   - Never pass real API keys, tokens, or passwords in plain text in `env`, `headers`, or `snippet` — `mcp_add` refuses plaintext keys.
   - Call `secret_request {name, purpose}` first if the secret is not yet in the vault (end your turn if needed so the person can enter it).
   - Reference vault secrets as `{"secret": "<vault-name>"}` in `env` or `headers` (add `"prefix": "Bearer "` for bearer auth headers).
   - If an imported config file contains plaintext keys, ask the person to import it via Settings › Agents › MCP servers › Import so keys move directly into the vault.

3. **Register or import the server.**
   - **`mcp_add` with explicit fields:**
     - Stdio: `name`, `transport: "stdio"`, `command`, `args`, optional `env`, `cwd`.
     - Remote: `name`, `transport: "http"` or `"sse"`, `url`, optional `headers`.
   - **`mcp_add` from a vendor snippet:** pass `snippet` containing `mcpServers` JSON, Codex `[mcp_servers]` TOML, a `claude mcp add` command, or a bare command/URL (replace any literal keys with `${VAR}` placeholders and `secret_request` them).
   - **`mcp_add` from the gallery:** pass `gallery` (`fetch`, `git`, `time`, `memory`, `everything`, `filesystem`, `deepwiki`, `context7`, `github`, `microchip-docs`, `microchip-products`, `esp-components`, `stm32-docs`, `kicad-pro`) and `gallery_arg` when needed.
   - **`mcp_import` with `picks`:** pass pick keys returned by `mcp_import` (and `sync: true` by default).

4. **Scope and customize.**
   - Optional scope fields on `mcp_add` / `mcp_update`:
     - `providers`: subset of `["claude", "codex", "antigravity", "agy", "grok", "opencode", "muse", "pi", "omp"]` (empty = all).
     - `projects`: project IDs (empty = all).
     - `bots`: `null` = all bots, `[]` = none, or specific bot IDs.
     - `disabled_tools`: tool names to hide and block.
     - `enabled`: `true` / `false`.
   - Use `mcp_remove {id}` to remove a server.

5. **Confirm, test, and verify.**
   - Adding, enabling, or changing what a server runs opens a one-tap approval card (`mcp_server`) unless the project allows agents (`mcp.agents.<project>`). End your turn when `status == "awaiting person"`; Backplane notifies you once approved, and agents receive the server on their next turn.
   - Run `mcp_test {id}` after registration to verify `initialize` and `tools/list`, and inspect any stderr on failure.
   - To hand control to the person in the UI, include:
     [Open Settings › Agents › MCP servers](backplane://settings/mcp)
