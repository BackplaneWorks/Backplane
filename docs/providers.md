# Agent CLIs: which versions Backplane supports

Backplane runs each agent through its vendor's own CLI. The hub keeps one table of supported versions,
`native/host/src/settings/agent_versions.rs` (`TABLE`), and this page says the same thing in words. When you change one, change the other.

| Agent | CLI | Minimum | Tested | Update button runs |
|---|---|---|---|---|
| Claude Code | `claude` | 2.1.268 | 2.1.322 | `claude update` |
| Codex | `codex` | 0.169.0 | 0.169.0 | `codex update` (Codex installed by Backplane's setup gets its checked release again) |
| Grok | `grok` | 1.0.88 | 1.0.88 | `grok update` |
| Muse Code | `muse` | 1.4.23 | 1.4.23 | no updater: opens its page |
| Antigravity | `agy` | 1.5.10 | 1.5.10 | `agy update` |
| OpenCode | `opencode` | 2.3.0 | 2.3.0 | `opencode upgrade` (Windows, installed by setup: installs the newest again) |
| Pi | `pi` | 1.4.0 | 1.4.0 | `pi update --self` (installed by setup: installs the newest again) |
| DeepSeek Harness | `dsh` | 0.3.0 | 0.3.0 (rc.4) | installed by setup: installs the newest again. Otherwise no updater: opens its releases (`npm install -g @deepseek-ai/dsh`) |
| Oh My Pi | `omp` | 18.18.8 | 18.18.8 | `omp update` |

- **Minimum:** the oldest version Backplane supports. Claude Code 2.1.268 is a hard floor: it is the first version that reports its
  isolated account directory, which Backplane's accounts need. For the others, the minimum is the oldest version Backplane has been run against.
  An older one may still work, but it is not supported.
- **Tested:** the newest version a release was checked with.

## What you see

The hub reads each CLI's `--version` in the same check that decides whether it is installed. The picker, Settings and setup all use that one result.

- **Not found:** "not installed". Setup and Settings offer Install where Backplane has an installer for it.
- **Older than the minimum:** "update needed: vX, needs ≥ vY", with an **Update** button that runs the CLI's own updater (the column above).
  The agent is still offered, because it is installed. Backplane never calls an old CLI "not installed".
- **Newer than tested:** allowed, with a quiet note ("v0.200.0, newer than tested v0.169.0").
- **Version unreadable** (its `--version` fails): treated as installed. Settings says why it did not answer.

The check runs again as soon as an install or update finishes, after setup's check, and after a sign-in or sign-out. It also runs every 15 minutes,
so a CLI installed by hand in a terminal shows up without restarting Backplane.

## Which agent a new thread gets

The default agent (Settings › Agents › Provider) when it is installed. Otherwise, the first installed agent with a connected account (the same
"connected" that Settings › Accounts shows), else the first installed one. A thread no agent has answered yet that is on an agent that is not
installed moves to that agent once the check finds it. A thread with a conversation keeps its agent: its picker says the agent is missing.

## Changing the speed in a Codex conversation

`codex exec resume` keeps the service tier a conversation was started with and has no way to change it (checked with 0.167.0 and 0.180.0; asked upstream in
openai/codex#71970). `codex exec fork` has one. So when the speed chosen in Backplane is not the one Codex saved in the conversation, the next turn goes on in
a fork: the thread and its whole history stay, the Codex session id under it is a new one, and its token totals count on. The fork has a prompt cache key of
its own, so the first turn after a change may find less of the conversation in the cache. Turns at an unchanged speed resume as before
(`native/host/src/agents/providers/codex_tier.rs`).

Normal means Normal: a `service_tier` of fast or ultrafast in Codex's own config (its `/fast` writes one there) does not apply to a model whose speed Backplane
offers. Another tier there, such as flex, does.

## What a company's policy takes from each agent

A Backplane Enterprise policy can take away the shell, file writes, web search and web fetch. Backplane passes that to each agent by the agent's
own switch, at every start and in every permission mode. Without a policy every agent starts as it always did.

| Agent | Shell | File writes | Web search | Web fetch |
|---|---|---|---|---|
| Claude Code | yes | its own edit tools | yes | yes |
| Codex | yes | yes, its read-only sandbox (shell commands cannot write either) | yes | yes (one tool does both, so either rule takes it) |
| Grok | yes | its own edit tools | yes, but not its search of X posts | yes |
| Antigravity (`agy`) | yes | its own edit tools | **not enforced** | yes |
| OpenCode | yes | its own edit tools | yes | yes |
| Pi | yes | its own edit tools | has none | has none |
| Antigravity (Backplane's pinned agent), Muse Code, Oh My Pi, DeepSeek Harness | **not enforced** | **not enforced** | **not enforced** | **not enforced** |

- "Its own edit tools": a shell command can still write a file, and can still reach the web. To rule that out, take the shell away as well.
- Backplane's own tools and MCP servers follow their own rules of the policy, with every agent.
- An agent the policy should not allow at all is taken away with the provider rules.
- OpenCode: a permission the person set for one of OpenCode's own agents (`agent.<name>.permission`) can win over this.
