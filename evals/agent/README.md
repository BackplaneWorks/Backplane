# Agent evals

What our agents really got wrong, as small tasks that can be run again. Each case in `cases/` comes from a failure in the fleet's own
history (its `source` says which, and how often). A run starts the real `claude` CLI with the system prompt, AGENTS.md, skills
and tools a Backplane thread gets, then checks what it did. The model is never faked; only the hub behind the tools is.

    evals/agent/run.py                              # every case, 3 trials, on what the tree gives agents today
    evals/agent/run.py -s my-idea -c 'kicad-*' -k 5   # with your changes on top (below)
    evals/agent/run.py -c shell,lock-name --model sonnet
    evals/agent/run.py --show -c kicad-flip         # print a case, start nothing
    evals/agent/show.py RAW.jsonl                   # a transcript as a story

It uses your Claude Code sign-in and its limits: one trial of every case is about 40 turns. Results go to `results/NAME.json`; transcripts
to `$BP_TMP/agent-evals/raw/NAME` (never commit them). `--regrade RAWDIR` grades saved transcripts again after a check changed.

## Where to edit

| To change | Edit |
|---|---|
| a system prompt, a tool's text or schema, an error, AGENTS.md | a surface: `surfaces/NAME/surface.toml`, `errors.json` |
| what agents get today | nothing here: change the hub (or AGENTS.md, `deploy/kistack`), build it, run `dump.py` |
| a task or its checks | `cases/NAME.toml` |
| what a tool answers | `hubsim.py` |

`surfaces/tree` is dumped from the hub's source, not written by hand (only its `errors.json`, the refusals, is copied from the source by hand). Any other surface holds only its differences: `[[replace]]` and
`[[append]]` for texts, `[[tool]]` for a tool, `errors.json` for refusals. Try an idea there first; when the score holds, port it to the hub,
run `dump.py`, and run `tree` again: that last run is the one that counts. A `surfaces/my-idea/surface.toml` looks like this:

```toml
extends = "tree"

[[tool]]                    # any of description, find + with, properties; modes = ["kicad"] limits it
name = "lock_acquire"
find = "wait for the grant message."
with = "wait for the grant message. Names are letters, digits, - and _."

[[replace]]                 # in: system.*, system.coding, system.kicad, system.bot or AGENTS.md
in = "system.*"
find = "(no spaces)"
with = "(a path without spaces)"
```

## How a run works

- `run.py` builds a throwaway home and project for each trial and starts `claude` in it with the hub's own arguments.
- The sandbox (bubblewrap) hides your files, processes and network. `netgate.py` lets the CLI reach Anthropic and nothing else.
- `hubsim.py` is the MCP server. It refuses what the hub refuses, in the hub's words: a call that fails here fails in the product. When you
  change a rule in the hub, change it here too. An answer marked `"stub": true` is a gap in the stand-in, not a finding.
- Checks look at tool calls, files left behind and the final answer. `judge` checks ask a second Claude one yes/no question.
- A run cut short by a limit or a crash is `invalid`, never a pass or a fail.

`hold-*` cases repeat a failure in other words and files. They are for checking a fix, not for tuning it.

## Adding a case

Take a failure that happened, more than once if you can. Write the smallest request that brings it back, check that it fails on
`tree`, and read the transcript before you believe the check. This repository is public: no real names, addresses, folders or project text.

## Results

Claude Opus, high effort, 4 trials per case, 2026-12-24. Before: the hub at a2a597cd82. After: the same with the changes this harness led to.
The surface of "before" is in git: the first commit of this folder (`git log --diff-filter=A --format=%h -- evals/agent/run.py`) has it.

| | Before | After |
|---|---|---|
| All 41 cases | 111/164 (67.7%) | 163/164 (99.4%) |
| Held out (`hold-*`) | 8/32 | 32/32 |

| Case | Before | After |
|---|---|---|
| `finish-ready` | 3/4 | 4/4 |
| `hold-file` | 0/4 | 4/4 |
| `hold-limit` | 1/4 | 4/4 |
| `hold-lock-free` | 0/4 | 4/4 |
| `hold-lock` | 0/4 | 4/4 |
| `hold-short` | 3/4 | 4/4 |
| `hold-side` | 0/4 | 4/4 |
| `hold-thread` | 0/4 | 4/4 |
| `kicad-flip` | 0/4 | 4/4 |
| `kicad-no-connect` | 4/4 | 3/4 |
| `lock-list-size` | 0/4 | 4/4 |
| `lock-name` | 0/4 | 4/4 |
| `short-answer` | 0/4 | 4/4 |
| `stay-in-scope` | 0/4 | 4/4 |
| `thread-list-size` | 0/4 | 4/4 |
| `wake-file` | 0/4 | 4/4 |

The other 25 cases score the same before and after: failures from the history that this model, on one short request, does not repeat. They
guard against a change that brings them back; they are no evidence that anything was fixed.
