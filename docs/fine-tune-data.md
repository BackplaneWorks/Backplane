# Fine-tune data: what good material looks like

Why the capture format in [fine-tune-capture.md](fine-tune-capture.md) is
shaped the way it is. This is the survey behind the design decisions, for
whoever picks this work up.

## The goal

Post-train a capable model to *use Backplane well*: pick the right skills
and tools, edit KiCad boards and schematics through them, read DRC/ERC
output, iterate to a clean design. The material for that is captured
agentic trajectories — not hand-written question/answer pairs.

## Format: log the superset

The dominant agent-SFT formats — OpenAI chat-completions `messages`
JSONL with `tool_calls` and `role:"tool"`, ShareGPT, Anthropic-style
`tool_use`/`tool_result` blocks — are not interchangeable without
transforms. The convergence point is the OpenAI superset:

- a full `messages` array (system / user / assistant with structured
  `tool_calls` / `role:"tool"` with `tool_call_id`),
- structured tool calls preserved verbatim, never pre-flattened to text,
- a top-level `tools` list of JSON-schema tool definitions.

TRL's SFTTrainer consumes this (`messages` plus a per-example `tools`
column), as do Axolotl and Unsloth; NeMo AutoModel loads it directly and
auto-converts ShareGPT. Log this superset once, derive the rest with
adapters. That is exactly what the exporter emits.

Two consequences for capture:

- **Keep what the hub summarizes away.** The event log stores derived
  activity summaries; a fine-tune record needs the verbatim tool call
  arguments and tool outputs, or the model never learns what to feed a
  tool or how to read one back.
- **Keep the scaffold.** Traces from a single agent scaffold transfer
  poorly; NVIDIA's agentic mid-training corpus mixed 10+ scaffolds and
  kept each trajectory's original system prompt and tool definitions.
  `episode.start` fixes them per session.

## Thinking traces: capture both, decide at export

Distillation of long chain-of-thought works (DeepSeek-R1's distillation
set was 600k reasoning + 200k non-reasoning samples) but has documented
costs: verbosity and over-thinking in small models, and CoT used as
supervision is often semantically wrong even when the answer is right.
Qwen3 trains thinking and non-thinking modes as two distributions,
switched by chat template.

So capture keeps thinking verbatim and separate from final text, and
export decides: inline a `<think>` block only when the target model's
template expects it; keep a final-answer-only variant for non-thinking
mode. `--no-thinking` and `--thinking-tag` do this.

## Filter, don't hoard

Agent-only SFT degrades general ability unless mixed with general
instruction data (AgentTuning), and trajectory quality filtering matters
more than volume: FireAct got large gains from ~500 filtered multi-step
trajectories. The cheapest, strongest filter in a hardware harness is
**environment success** — and Backplane already produces it:

- DRC/ERC clean at turn end, the design-file commit landing,
- the episode outcome (`completed` / `failed` / `interrupted`),
- review verdicts from the design-review flow.

The capture format therefore stores `env.delta` records and an
`index.jsonl` outcome per episode, and the exporter's `--min-outcome`
and `--min-review` flags select on them. Store reward signals at
capture time; derive filtered SFT sets at export time (the pattern the
CADForge CadQuery dataset ships with reward-threshold variants).

## Preference pairs come from review, for free

DPO needs (prompt, chosen, rejected) with an identical context. The
design-review flow — pinned comments and verdicts on checkpoints —
already produces judgment over an identical session prefix: the
checkpoint before the comment is the prefix, the accepted and the
criticized versions of the turn are chosen/rejected. `review` records
exist to make that mapping mechanical. Invest in good winners: chosen
quality dominates DPO outcomes.

## Practical rules baked into the exporter

- **Tool output is the token sink.** Structured, generous truncation
  with a `truncated` flag at capture, not head/tail clipping at export;
  training samples end on an assistant message.
- **Split by episode, not by turn.** Turn-level splits leak and metrics
  reflect memorization. Dedupe near-duplicates first.
- **Scrub secrets twice.** Once at capture (pattern pass), once at
  export (`--redact`, which also normalizes home paths). Substitution
  preserves training utility better than redaction holes.
- **Mix agent data with general data** at training time; the exporter
  emits an agent-only set and leaves the mix to the training recipe.

## Domain precedent

Electrode 1.0 domain-adapted a 3B model on 33,055 real KiCad projects;
Microsoft's SchGen ships a PCB-schematic dataset with an agentic
construction pipeline; IterCAD trains a closed-loop CAD agent with
progressive SFT then RL over interaction trajectories. Real projects
plus captured process, filtered by checks — that is the substrate, and
Backplane is well placed to produce it: every session under capture is a
candidate trajectory with built-in DRC/ERC reward.

## Sources

- TRL SFTTrainer tool support: <https://huggingface.co/docs/trl/sft_trainer>, <https://github.com/huggingface/trl/releases/tag/v0.19.0>
- Axolotl conversation format: <https://docs.axolotl.ai/docs/dataset-formats/conversation.html>
- DeepSeek-R1: <https://arxiv.org/abs/2501.12948>
- Over-thinking / trace-mimicry costs: <https://arxiv.org/html/2503.01461v1>, <https://arxiv.org/html/2505.13792>, <https://arxiv.org/html/2505.07961>
- Qwen3 thinking/non-thinking: <https://arxiv.org/abs/2505.09388>
- AgentTuning: <https://aclanthology.org/2024.findings-acl.181.pdf>
- FireAct: <https://dl.acm.org/doi/10.1145/3789261>
- Nemotron agentic corpus (scaffold mixing): <https://export.arxiv.org/pdf/2610.22019>
- SWE-Gym: <https://arxiv.org/abs/2412.21139>
- DPO data ablations: <https://ar5iv.labs.arxiv.org/html/2508.18312>
- Electrode 1.0 (KiCad corpus): <https://scidar.kg.ac.rs/handle/123456789/23374?mode=full>
- SchGen: <https://github.com/microsoft/SchGen>, <https://huggingface.co/datasets/microsoft/SchGen_dataset>
- CADForge CadQuery agentic traces: <https://huggingface.co/datasets/sanjuhs/cadforge-cadquery-agentic-traces>
- IterCAD: <https://aclanthology.org/2026.emnlp-main.1466.pdf>
