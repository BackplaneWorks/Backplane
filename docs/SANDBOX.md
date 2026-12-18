# The agent sandbox

Agent CLIs (Claude Code, Codex, and the others the hub starts) can run inside an operating-system sandbox, so a mistaken or
misled agent cannot change files outside its project. The hub builds the sandbox at every agent start (`native/host/src/agents/sandbox/`),
and every client shows what is really in force: Settings → Agents → Sandbox, and a shield in each thread's header.

## Profiles

| Profile | Writes | Reads | If the machine cannot enforce it |
| --- | --- | --- | --- |
| **Off** (default) | anything the person can | anything | n/a: the badge says "Sandbox off" |
| **Workspace** | the project (the thread's folder, the project's folder, a worktree's shared git folder), the CLI's own state (`~/.claude`, `~/.codex`, …), temporary files, extra folders | everything; logins and keys (`~/.ssh`, `~/.aws`, `~/.gnupg`, …) are read-only even inside a writable folder | the agent runs, and the badge says "Not sandboxed" (struck-through shield) or names the gap |
| **Strict** | as Workspace | the system, toolchains, the project, extra folders; the rest of the home folder, logins and keys and other projects are not there; temp is private | **the agent does not start**; the thread says what is missing and what to do |


**Temporary files are the agent's own.** Under Bubblewrap an agent gets an empty `/tmp` and `/var/tmp` (and `TMPDIR=/tmp`) that vanish
when it exits; the machine's shared ones, with other programs' files and sockets, are not there at all. Every other mechanism gives
the agent one folder per thread (`backplane-agent-<thread>` in the system's temporary folder, mode 0700; `TMPDIR`, `TMP` and `TEMP`
point at it) and no write to the shared one. A build that keeps scratch files in another folder (`BP_TMP`, a ramdisk) needs that
folder under *Extra writable folders*.

**A worktree's repository is opened only when it is one.** A project's `.git` file names the folder git writes to; the hub believes
it only if that folder is `<repository>/worktrees/<name>`, its own `gitdir` file names this checkout back, its `commondir` says the
same repository, the repository has `objects` and `HEAD`, and the repository is a folder a person could have added by hand (not the
home folder, a system folder, or one with logins and keys). A crafted `.git` file opens nothing.

The hub's vault (`<hub home>/secrets`) is hidden from agents in every profile. The network is a separate switch: off takes the
internet away (cloud models stop answering); the hub's own MCP endpoint stays reachable.

Settings (all validated by the hub, `policy.rs`): `sandbox.profile` (`off` `workspace` `strict`), `sandbox.net` (`on` `off`),
`sandbox.rw` and `sandbox.ro` (folders, one a line, at most 32), and a project's own `sandbox.project.<id>.profile` (empty: the
hub's). A folder is refused when it is `/`, the home folder or one above it, a system folder, a folder of logins or keys, not a
full path, or holds `..`. A change applies the next time a thread's agent starts; a running agent keeps the sandbox it started in.

## What enforces it

The hub probes by doing (`probe.rs`): a real `bwrap` run with the namespaces a launch uses, a real Landlock ruleset on a real child,
a real `sandbox-exec`, a real restricted token. A tool that is installed but does not work counts as missing, with what it said.
Settings shows each finding with a fix, and **Check again** probes again.

| System | Mechanism | Notes |
| --- | --- | --- |
| Linux | `bwrap+landlock` | Bubblewrap: mount, PID, IPC, UTS (and network) namespaces, `--die-with-parent`; then Landlock inside it (`backplane-hub --sandbox-exec`), ABI probed 1–6: file rules, rename/link across folders (2), truncate (3), TCP (4), signals and abstract sockets (6) |
| Linux | `bwrap` or `landlock` alone | when the other is missing: Workspace is enforced by one layer; a gap (Landlock alone cannot close UDP; an old ABI cannot stop a rename out) is named, and Strict refuses to start over it |
| macOS | `seatbelt` | `sandbox-exec -p <profile>`: writes denied but the allowed folders, Strict reads denied but the allowed ones, network off but the hub's port |
| Windows | `restricted token` | a restricted, Low-integrity token (the writable folders are labelled Low) in a Job Object that dies with the hub. Reads are not confined, so Strict does not start there |

With the network off inside a network namespace the hub's loopback port would be gone too. `bridge.rs` puts back that one port: the
hub listens on a socket file, and the launcher inside the sandbox listens on the same port number and passes connections to it.

## Calls (data/1 feature `sandbox`)

- `sandbox.page` → `{rows, status, machine, applies, findings}`: the Settings rows, drawn as they are by every client. A row is
  `{label, note, buttons: [{label, action, value, on}], fields?, tone?, icon?, value?, path?, project?, changed?, mark?}`.
- `sandbox.page.act {action, value, fields?, project?}` → the page again. Actions: `setting` (`key=value`, `sandbox.*` only),
  `sandbox-recheck`, `sandbox-add-rw`, `sandbox-add-ro`, `sandbox-rm-rw`, `sandbox-rm-ro`, `sandbox-allow` (a blocked folder, for one project).
- `sandbox.thread {thread}` → the thread's badge and sheet: `{label, icon, state, tone, headline, gaps, lines, machine, writable,
  denials: [{path, text, allow?, why_not}], pending, applies, actions}`. `state` is `off` `enforced` `degraded` `blocked`; `icon` is
  `shield-check` `shield-alert` `shield-x` `shield-off`. A thread on a linked machine is answered by that machine.

## Tests

`cargo test --bin backplane-hub agents::sandbox` runs the unit tests and, on a machine with a mechanism, the live ones
(`live_tests.rs`: real children under every mechanism the machine has) — writes outside the workspace, links and `..`, Strict's hidden
reads, the network switch, git and a compiler, the hub's own spawn path. `agents::tests::sandbox_e2e` runs a stand-in agent's whole
turn inside the sandbox, MCP call included. `BACKPLANE_SANDBOX_REQUIRE=1` fails the run on a machine with no mechanism instead of
skipping.
