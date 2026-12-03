# tools/fine-tune

The reference exporter for the capture flow described in
[docs/fine-tune-capture.md](../../docs/fine-tune-capture.md). Turns
captured episode bundles into trainer-ready JSONL. Python 3.9+, stdlib
only, no install.

```
python3 tools/fine-tune/export_sft.py <episodes...> --out sft/ [options]
```

- Input: `*.episode.jsonl` files, or any directory (searched
  recursively) — e.g. the home's `fine-tune/` dir.
- Output, in `--out` (default `sft/`): `train.jsonl`, `val.jsonl`
  (split by episode, not by turn), and `metadata.jsonl` (one row per
  episode: agent, model, outcome, review verdicts, env deltas, token
  usage) for reward filtering and preference-pair construction.

Options:

- `--format openai|sharegpt` — OpenAI `messages` + `tools` superset
  (TRL, Axolotl, Unsloth, NeMo consume this) or ShareGPT rows.
- `--thinking drop|inline`, `--thinking-tag think` — inline keeps the
  verbatim thinking trace in the assistant target, wrapped in a tag;
  drop it unless the target model's chat template expects thinking.
- `--min-outcome completed` — keep only episodes whose turns all
  completed.
- `--min-review N` — keep only episodes with at least N approve
  review verdicts.
- `--redact` — second-pass scrubbing of secret-shaped strings and
  normalization of home paths.
- `--val-fraction F`, `--seed N`.

Validation against the record schema:

```
python3 -c "import json,sys;[json.loads(l) for l in open(sys.argv[1])]" \
  tools/fine-tune/fixtures/example.episode.jsonl   # parse check
```

The fixture at `fixtures/example.episode.jsonl` is a synthetic episode
(placeholders only, no real project data) exercising every record kind;
run the exporter over it as a smoke test:

```
python3 tools/fine-tune/export_sft.py tools/fine-tune/fixtures/example.episode.jsonl --out "$BP_TMP/ft-smoke"
```

## Backfilling prior Claude Code sessions

To convert an existing Claude Code on-disk session log (`~/.claude/projects/<slug>/<session>.jsonl`)
into a Backplane `episode.jsonl` bundle (preserving verbatim thinking, tool calls/results,
token usage, and KiCad DRC/ERC `env.delta` records):

```
python3 tools/fine-tune/backfill_claude.py session.jsonl --out-dir <home>/fine-tune --redact
```
