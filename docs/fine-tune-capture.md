# Fine-tune capture

An opt-in record of agent sessions, written so the material can later
post-train a model (SFT, and preference pairs from review) to work well
inside Backplane. Off by default; nothing is written until the person
turns it on. The format and the reasons behind it are in
[docs/fine-tune-data.md](fine-tune-data.md).

This document is the design for the capture flow. The reference exporter
that turns captured sessions into trainer-ready data ships with it
(`tools/fine-tune/`).

## The toggle

One setting, mirroring the telemetry consent pattern:

- `fine-tune.capture`: `off` (default) or `on`. When `on`, every agent
  turn in every thread is recorded into the home.
- `fine-tune.capture.auto_build`: `on` (default) or `off`. When `on`,
  after every completed turn the hub automatically rebuilds
  `<dir>/datasets/latest/` (`sft/`, `sft_thinking/`, `sft_clean_turns/`,
  `dpo/`, `tool_use/`, `rewards/episodes.jsonl`, `manifest.json`) in the
  background so trainer-ready data is always ready immediately.
- `fine-tune.capture.redact`: `on` (default) or `off`. Pattern-based
  scrubbing of obvious secrets (API keys, bearer tokens) at capture time.
- `fine-tune.capture.dir`: where bundles go; default `<home>/fine-tune/`.

Settings land through the existing plumbing (`settings/set.rs`
validation, a row in the settings presenter's `PAGES`/`GROUPS`, and a
driver-visible key in `providers/mod.rs` `SETTINGS` only if the agent
process itself needs to know). The capture state is read hub-side per
turn, the way `telemetry.share` is read for sending.

## Where capture hooks in

The hub parses every agent provider line already; it just keeps only the
derived events. Capture adds a parallel sink at the same funnel points —
it does **not** go through the event store, so `wire_dict.rs` gains no
entries and the persisted event log stays exactly as it is:

- the single assistant-message funnel `Cx::codex_line`
  (`native/host/src/agents/codex.rs`), where every non-Claude provider's
  normalized lines already converge;
- Claude's stream-json path (`native/host/src/agents/lines.rs`), which
  parses the same shapes;
- the turn lifecycle where `TurnChanged` and `TurnUsage` are written.

Provider lines that the hub summarizes away (verbatim tool output,
verbatim thinking blocks, raw tool-call arguments) are the point of the
feature: capture keeps them verbatim, into its own files.

## The session bundle

The capture unit is an **episode**: one thread from its first turn under
capture (or capture being turned on mid-thread) to the episode's end.
Episodes are append-only JSONL, one JSON object per line, with a `$`
discriminator naming the record kind — the same convention the event
log uses.

```
<home>/fine-tune/
  episodes/
    <UTC-date>/
      ep-<thread-id>-<seq>.episode.jsonl
  index.jsonl            # one line per episode: id, thread, project, agent, model, outcome
```

Record kinds:

| `$` | fields | notes |
| --- | --- | --- |
| `episode.start` | `episode`, `thread`, `at`, `agent`, `model`, `provider`, `harness`, `project`, `system_prompt`, `tools[]` | `tools` carries the tool schemas the turn actually ran with (names, descriptions, JSON-schema parameters) |
| `turn.start` | `turn`, `at` | |
| `msg` | `turn`, `role`, `text` | `role` is `user` or `assistant` |
| `thinking` | `turn`, `text`, `final` | verbatim reasoning a provider emits; `final` marks a summary shown in the UI vs raw thinking. Capture keeps both; export decides |
| `tool.call` | `turn`, `call_id`, `name`, `args` | arguments verbatim |
| `tool.result` | `turn`, `call_id`, `ok`, `output`, `truncated` | full tool output, not the hub's activity summary. Extremely large outputs are tail-truncated at a generous cap with `truncated: true` |
| `env.delta` | `turn`, `kind`, `summary` | what the environment did back: design-file commit hash, DRC/ERC verdict, BOM check, plot/export result |
| `turn.end` | `turn`, `at`, `state`, `usage` | `usage`: input/output tokens as reported |
| `episode.end` | `at`, `outcome`, `human_rating` | `outcome`: `completed`, `failed`, `interrupted`; `human_rating` starts null |
| `review` | `at`, `checkpoint`, `verdict`, `comment` | a design-review comment pinned to a checkpoint during the episode; the hook for preference pairs |

A synthetic example ships at `tools/fine-tune/fixtures/example.episode.jsonl`
and the JSON Schema for every record kind at `tools/fine-tune/episode.schema.json`.

## Before, during, after

- **Before a turn**: `episode.start` fixes the *scaffold* — the system
  prompt and tool schemas exactly as the agent saw them. Traces from one
  scaffold transfer poorly; the scaffold must travel with the trace.
- **During**: every user message, verbatim thinking, every tool call
  with full arguments, every tool result with full output, and the
  environment deltas (DRC/ERC verdicts, commits) that later serve as the
  free success signal for filtering.
- **After**: turn state and token usage, the episode outcome, and —
  uniquely Backplane — the review layer: checkpoint verdicts and
  comments, which become `review` records and later chosen/rejected
  pairs over an identical session prefix.

## Privacy

Capture writes only into the person's home; nothing is sent anywhere.
Secrets live in the vault and are passed to agents by name, so they are
not in captured text unless a person pastes one; the redact pass catches
the obvious patterns (key-like strings, bearer headers) at capture time
and the exporter re-checks at export time. The exporter's `--redact`
also normalizes home-directory paths.

## Export

`python3 tools/fine-tune/export_sft.py` reads episode bundles and writes
trainer-ready JSONL. It emits the OpenAI `messages` superset (system /
user / assistant with `tool_calls` / `role:"tool"` with `tool_call_id`,
plus a `tools` column) that TRL, Axolotl and Unsloth all consume, and
ShareGPT on request. It filters by outcome and review verdict, keeps
thinking traces or drops them (`--no-thinking`, or `--thinking-tag` to
inline them), splits train/val by episode, and writes an episode-level
`metadata.jsonl` for reward filtering and pair construction. Details in
[tools/fine-tune/README.md](../tools/fine-tune/README.md).

## Follow-up implementation work

Landing this in the hub means: the three settings keys and their
validation; the capture sink module (writer with the same torn-tail
discipline as the event store); hooks at `codex_line`, `lines.rs` and
the turn lifecycle; and a settings row on every client (GPUI and both
phones, driven by the hub's data). No event variants, no CBOR entries,
no provider changes — every provider's structured lines are already
parsed; capture only stops throwing the verbatim parts away.
