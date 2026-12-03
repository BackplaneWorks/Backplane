# Fine-Tuning Models for PCB & Circuit Design with Backplane

A practical guide to turning local Backplane design sessions into a **weekly self-improving PCB design model** — covering what data to capture, generalist vs. tool-specialist tradeoffs, SFT vs. DPO/RLHF, and how to close the loop locally.

## 1. What actually makes an AI better at designing circuit boards?

Unlike pure code generation (like Rust, where the compiler gives instant local feedback on a single file), PCB engineering is a **closed-loop spatial + electrical + manufacturing discipline**:

1. **Upfront architectural constraints ("engineering instincts"):**
   - Stackup planning (`F.Cu / GND / SIG1 / SIG2 / PWR / B.Cu`), return-path continuity, decoupling placement under BGAs, component orientation & spacing (e.g., stacking dual DDR3L ICs vertically beside the SoC with corridor margin for length tuning instead of lining them up horizontally).
2. **Reaching for the right structured tools fast:**
   - Calling Backplane's native MCP tools (`kicad_edit`, `route` with `engine: "tscircuit"` & `mode: "tune"`, `viewer_render`, `design_review`, `kicad_sim`, `board_from_schematic`) instead of hand-editing brittle `.kicad_pcb` S-expressions or writing one-off scripts.
   - Keeping Python scripts for *analysis & verification* (measuring via-barrel pad-to-pad skew, checking BOM/MPNs, verifying impedance) while keeping *edits* inside KiCad IPC so every change gets deterministic DRC/ERC feedback.
3. **Reading verifier feedback & recovering cleanly:**
   - Interpreting KiCad DRC (`clearance`, `shorting_items`, `hole_to_hole`, `unconnected`, `via_dangling`, `track_dangling`), visual renders, and `design_review` severity reports, then fixing root causes without introducing regressions.
4. **Internalizing human mid-session corrections:**
   - When an engineer steps in mid-session (*"stack U2 and U3 vertically"*, *"leave room for meanders"*, *"DQS skew is still outside 0.15 mm"*), the goal of fine-tuning is for the next model checkpoint to **anticipate that constraint on the first try** without needing the correction.

## 2. Generalist base + hardware LoRA (don't train a narrow specialist from scratch)

- **Start from a strong generalist coding + reasoning base** (e.g., `Qwen3-14B`, `Qwen3-32B`, `Qwen2.5-Coder-32B-Instruct`, or `Llama-3.3-70B-Instruct`) that already knows datasheets, physics, electronics, Python, and structured JSON tool-calling.
- **Adapt with QLoRA / LoRA + 20–30% general replay mix** (70–80% Backplane PCB trajectories + 20–30% general coding/reasoning data). Research (AgentTuning) shows agent-only SFT degrades general reasoning if you skip replay, while a ~75/25 mix keeps broad intelligence intact and dramatically sharpens hardware tool-use and spatial planning.

## 3. What Backplane automatically spits out locally

When `fine-tune.capture = on` (and `fine-tune.capture.auto_build = on`, the default when capture is enabled) in **Settings → Privacy**, Backplane captures every turn locally and **automatically rebuilds trainer-ready datasets** after every completed turn under:

```text
<home>/fine-tune/
  episodes/YYYY-MM-DD/ep-<thread>-<seq>.episode.jsonl   # Raw verbatim trajectories
  index.jsonl                                            # Episode catalog
  datasets/latest/                                       # Auto-updated after every turn!
    sft/{train,val}.jsonl               # Full episodes (OpenAI messages + tools, non-thinking)
    sft_thinking/{train,val}.jsonl      # Full episodes with <think>...</think> inlined
    sft_clean_turns/{train,val}.jsonl   # Rejection-sampled (RFT): ONLY DRC-clean, uncorrected turns
    dpo/{train,val}.jsonl               # TRL DPO/ORPO preference pairs (DRC recovery + human corrections + reviews)
    tool_use/{train,val}.jsonl          # Focused single-step PCB tool-selection & argument examples
    rewards/episodes.jsonl              # Objective per-episode hardware reward vectors
    manifest.json                       # Live summary: episodes, turns, DPO breakdown, top tools, avg reward
```

All emitted JSONL files enforce strict TRL / Unsloth / Axolotl chat-template invariants (1:1 `tool_call_id` matching, valid JSON tool arguments, final assistant termination, episode-level train/val split, and double-pass secret + home-path redaction).

## 4. The Weekly Recursive Self-Improvement Loop

Once you have even **5–15 real board sessions** (or hundreds of clean turns & DPO pairs), run this 4-step weekly cycle:

### Step A — Validate & distill lessons
```bash
python3 tools/fine-tune/validate_dataset.py <home>/fine-tune/datasets/latest --check-redacted
python3 tools/fine-tune/hindsight_lessons.py <home>/fine-tune/datasets/latest
```
- `validate_dataset.py` guarantees zero malformed tool calls and zero leaked credentials.
- `hindsight_lessons.py` writes `lessons/lessons.md` (engineering rules you can also paste into Backplane standing rules) and `lessons/hindsight_prompts.jsonl` (prompts to optionally synthesize "I anticipated this constraint proactively" SFT examples from every human correction).

### Step B — Stage 1: Rejection-Sampled SFT (RFT)
Train a LoRA on **only clean turns + focused PCB tool-use** (`sft_clean_turns/train.jsonl` + `tool_use/train.jsonl`), never on turns that caused DRC regressions or needed human corrections:
```bash
python3 tools/fine-tune/train_pcb_lora.py sft \
  --dataset-dir <home>/fine-tune/datasets/latest \
  --base-model Qwen/Qwen3-14B \
  --out runs/pcb-week1-sft
```
This teaches fast tool recall (`kicad_edit`, `engine: "tscircuit"`, `mode: "tune"`, `viewer_render`, `design_review`) and clean reasoning patterns.

### Step C — Stage 2: DPO / ORPO on Mistakes & Human Corrections
Run DPO on `dpo/train.jsonl`, which automatically pairs:
- **`drc_recovery`**: edits that introduced KiCad DRC/ERC errors (`rejected`) vs. the clean edits that cleared them (`chosen`),
- **`human_correction`**: pre-feedback assistant plans (`rejected`) vs. post-feedback corrected plans (`chosen`),
- **`review_verdict`**: pre-review turns (`rejected`) vs. resolved/approved turns (`chosen`).

```bash
python3 tools/fine-tune/train_pcb_lora.py dpo \
  --dataset-dir <home>/fine-tune/datasets/latest \
  --base-model runs/pcb-week1-sft \
  --out runs/pcb-week1-dpo
```
DPO is what stops the model from repeating last week's layout & routing mistakes.

### Step D — Close the loop inside Backplane
Serve `runs/pcb-week1-dpo` locally via vLLM / Ollama / llama.cpp (OpenAI-compatible API), point Backplane's OpenAI-compatible provider at it, run next week's boards with `fine-tune.capture = on`, track `avg_composite_reward` and `drc_regressions` in `datasets/latest/manifest.json`, and repeat weekly!
