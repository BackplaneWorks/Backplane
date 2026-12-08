---
name: backplane-bridge
description: For external orchestrators outside Backplane (such as T3 Code, Claude Code, Codex, Cursor, or Gemini CLI). Delegate electronics and KiCad work (schematic edits, PCB layout, simulation, design review, fab checks) to Backplane threads via the first-party `backplane-hub ctl` CLI or `backplane-hub --mcp-bridge` MCP server. Use when the user wants hardware work handed to Backplane or wants a Backplane thread checked, steered, answered, or stopped.
---

# Backplane Orchestrator Bridge

Backplane runs hardware agents that hold KiCad tools (`kicad_edit`, `kicad_ipc`, `kicad_sim`, `plan_*`, `design_review`, `fab_profile`, viewers, and parts search), git worktree isolation, and document locks. You act as the outer orchestrator; a Backplane thread acts as the hardware specialist.

If your own runtime is already inside Backplane, use its built-in `delegate_task` / `thread_launch` tools and leave this skill alone.

## Option A: First-party CLI (`backplane-hub ctl`)

`backplane-hub ctl` discovers the local Backplane hub automatically across macOS, Linux, and Windows from `hub.lock` + `token` (or `--home DIR` / `--port N`) and queries live hub state directly without replaying the event log.

```sh
backplane-hub ctl threads                                             # list projects, threads, turn states, open approvals
backplane-hub ctl project-add /path/to/repo                           # register a local folder as a Backplane project
backplane-hub ctl new /path/to/repo "Route SPI bus" --register        # create a thread (by project ID or path; worktree by default)
backplane-hub ctl new <project-id> "Quick fix" --local --model ID     # work directly in the project folder with a specific model
backplane-hub ctl send <thread> "<self-contained brief>"              # queue a message and return immediately
backplane-hub ctl wait <thread> 540                                   # wait for turn to settle and print reply / open approvals
backplane-hub ctl ask <thread> "<brief>" --wait 540                   # send + wait in one step
backplane-hub ctl read <thread> 10                                    # read last 10 messages
backplane-hub ctl log <thread> 20                                     # read last 20 activity lines (tool calls, edits, git)
backplane-hub ctl model <thread> claude-sonnet-4-6                    # switch model from the next turn
backplane-hub ctl stop <thread>                                       # interrupt a running turn
backplane-hub ctl answer <ask-id> accept|decline                      # answer an open approval or question
```

Pass `--json` for machine-readable output on any command.

### Exit codes

- `0`: command succeeded / turn completed
- `2`: turn failed or was interrupted
- `3`: turn is still running after the wait timeout, or is paused waiting on a human approval
- `1`: CLI / connection error

## Option B: Stdio MCP Bridge (`backplane-hub --mcp-bridge`)

Register `backplane-hub --mcp-bridge` as a stdio MCP server in your external agent client to expose:
`backplane_threads`, `backplane_project_add`, `backplane_thread_new`, `backplane_thread_send`, `backplane_thread_wait`, `backplane_thread_read`, `backplane_thread_log`, `backplane_thread_model`, `backplane_thread_stop`, and `backplane_ask_answer`.

## Delegation Rules

1. Reuse one thread per unit of work so the Backplane agent keeps its board context.
2. Write self-contained briefs: state the goal, target files, acceptance criteria/numbers, and ask for a concise report of what changed, what was checked, and what remains open.
3. Hardware turns often take several minutes. If `wait` exits `3`, inspect `log` and wait again rather than duplicating work.
4. Always verify changed files directly on disk (or in the thread's `.backplane/` worktree) before declaring done, and send follow-up corrections to the same thread.
5. **Human decisions**: If `wait` reports an open approval involving ordering parts, spending money, or approving a routing plan, relay the prompt to the user before answering.
6. **One writer per board**: While a Backplane thread is editing a project's KiCad files, do not edit those same KiCad files from outside Backplane.
7. Keep the hub's authentication token out of prompts, logs, and committed files — `backplane-hub ctl` and `--mcp-bridge` read it locally and send it only to `127.0.0.1`.
