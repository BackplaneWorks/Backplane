#!/usr/bin/env python3
"""Starter QLoRA SFT + DPO training script for Backplane PCB design datasets.

Consumes the datasets auto-materialized by Backplane under `<home>/fine-tune/datasets/latest/`:
  - Stage 1 (RFT SFT): `sft_clean_turns/train.jsonl` + `tool_use/train.jsonl`
  - Stage 2 (DPO):     `dpo/train.jsonl` (DRC recovery + human design corrections + reviews)

Requires PyTorch + `transformers` + `trl` + `peft` + `datasets` (or Unsloth for 2x faster training).
Example weekly self-improvement run (e.g. on a 24GB-128GB GPU / DGX Spark):

    # Stage 1: Rejection-sampled SFT on clean turns + PCB tool use
    python3 tools/fine-tune/train_pcb_lora.py sft \
        --dataset-dir <home>/fine-tune/datasets/latest \
        --base-model Qwen/Qwen3-14B \
        --out runs/pcb-lora-week1-sft

    # Stage 2: DPO on DRC failure->fix + human design corrections
    python3 tools/fine-tune/train_pcb_lora.py dpo \
        --dataset-dir <home>/fine-tune/datasets/latest \
        --base-model runs/pcb-lora-week1-sft \
        --out runs/pcb-lora-week1-dpo
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def load_jsonl_rows(paths: list[Path]) -> list[dict]:
    rows = []
    for p in paths:
        if not p.exists():
            continue
        for line in p.read_text(encoding="utf-8").splitlines():
            if line.strip():
                rows.append(json.loads(line))
    return rows


def run_sft(args):
    try:
        import torch
        from datasets import Dataset
        from peft import LoraConfig
        from transformers import AutoModelForCausalLM, AutoTokenizer
        from trl import SFTConfig, SFTTrainer
    except ImportError as e:
        print(
            f"Missing training dependency ({e}). Install with:\n"
            "  pip install torch transformers trl peft datasets bitsandbytes accelerate",
            file=sys.stderr,
        )
        return 1

    root = Path(args.dataset_dir)
    sources = [
        root / "sft_clean_turns" / "train.jsonl",
        root / "tool_use" / "train.jsonl",
    ]
    if args.include_full_episodes:
        sources.append(root / ("sft_thinking" if args.thinking else "sft") / "train.jsonl")
    train_rows = load_jsonl_rows(sources)
    if not train_rows:
        print(f"error: no SFT training rows found under {root}", file=sys.stderr)
        return 1

    val_rows = load_jsonl_rows([root / "sft_clean_turns" / "val.jsonl", root / "tool_use" / "val.jsonl"])
    print(f"Loaded {len(train_rows)} SFT train rows, {len(val_rows)} val rows from {root}")

    tok = AutoTokenizer.from_pretrained(args.base_model, trust_remote_code=True)
    if tok.pad_token is None:
        tok.pad_token = tok.eos_token

    model = AutoModelForCausalLM.from_pretrained(
        args.base_model,
        torch_dtype=torch.bfloat16 if torch.cuda.is_available() else torch.float32,
        device_map="auto",
        trust_remote_code=True,
    )

    peft_cfg = LoraConfig(
        r=args.lora_r,
        lora_alpha=args.lora_r * 2,
        lora_dropout=0.05,
        bias="none",
        task_type="CAUSAL_LM",
        target_modules=["q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj", "down_proj"],
    )

    train_ds = Dataset.from_list(train_rows)
    eval_ds = Dataset.from_list(val_rows) if val_rows else None

    cfg = SFTConfig(
        output_dir=str(args.out),
        num_train_epochs=args.epochs,
        per_device_train_batch_size=args.batch_size,
        gradient_accumulation_steps=args.grad_accum,
        learning_rate=args.lr,
        lr_scheduler_type="cosine",
        warmup_ratio=0.05,
        max_length=args.max_seq_len,
        bf16=torch.cuda.is_available(),
        gradient_checkpointing=True,
        logging_steps=5,
        save_strategy="epoch",
        report_to="none",
    )

    trainer = SFTTrainer(
        model=model,
        args=cfg,
        train_dataset=train_ds,
        eval_dataset=eval_ds,
        processing_class=tok,
        peft_config=peft_cfg,
    )
    trainer.train()
    trainer.save_model(str(args.out))
    tok.save_pretrained(str(args.out))
    print(f"Saved SFT LoRA adapter -> {args.out}")
    return 0


def run_dpo(args):
    try:
        import torch
        from datasets import Dataset
        from peft import LoraConfig
        from transformers import AutoModelForCausalLM, AutoTokenizer
        from trl import DPOConfig, DPOTrainer
    except ImportError as e:
        print(
            f"Missing training dependency ({e}). Install with:\n"
            "  pip install torch transformers trl peft datasets bitsandbytes accelerate",
            file=sys.stderr,
        )
        return 1

    root = Path(args.dataset_dir)
    train_rows = load_jsonl_rows([root / "dpo" / "train.jsonl"])
    val_rows = load_jsonl_rows([root / "dpo" / "val.jsonl"])
    if not train_rows:
        print(f"error: no DPO rows found under {root / 'dpo'}", file=sys.stderr)
        return 1
    print(f"Loaded {len(train_rows)} DPO train pairs, {len(val_rows)} val pairs from {root}")

    tok = AutoTokenizer.from_pretrained(args.base_model, trust_remote_code=True)
    if tok.pad_token is None:
        tok.pad_token = tok.eos_token

    model = AutoModelForCausalLM.from_pretrained(
        args.base_model,
        torch_dtype=torch.bfloat16 if torch.cuda.is_available() else torch.float32,
        device_map="auto",
        trust_remote_code=True,
    )

    peft_cfg = LoraConfig(
        r=args.lora_r,
        lora_alpha=args.lora_r * 2,
        lora_dropout=0.05,
        bias="none",
        task_type="CAUSAL_LM",
        target_modules=["q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj", "down_proj"],
    )

    train_ds = Dataset.from_list([{"prompt": r["prompt"], "chosen": r["chosen"], "rejected": r["rejected"]} for r in train_rows])
    eval_ds = Dataset.from_list([{"prompt": r["prompt"], "chosen": r["chosen"], "rejected": r["rejected"]} for r in val_rows]) if val_rows else None

    cfg = DPOConfig(
        output_dir=str(args.out),
        num_train_epochs=args.epochs,
        per_device_train_batch_size=args.batch_size,
        gradient_accumulation_steps=args.grad_accum,
        learning_rate=args.lr,
        beta=args.beta,
        lr_scheduler_type="cosine",
        warmup_ratio=0.1,
        max_length=args.max_seq_len,
        bf16=torch.cuda.is_available(),
        gradient_checkpointing=True,
        logging_steps=5,
        save_strategy="epoch",
        report_to="none",
    )

    trainer = DPOTrainer(
        model=model,
        args=cfg,
        train_dataset=train_ds,
        eval_dataset=eval_ds,
        processing_class=tok,
        peft_config=peft_cfg,
    )
    trainer.train()
    trainer.save_model(str(args.out))
    tok.save_pretrained(str(args.out))
    print(f"Saved DPO LoRA adapter -> {args.out}")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="stage", required=True)

    p_sft = sub.add_parser("sft", help="Stage 1: Rejection-sampled SFT on clean turns + PCB tool use")
    p_sft.add_argument("--dataset-dir", required=True, help="Path to <home>/fine-tune/datasets/latest")
    p_sft.add_argument("--base-model", default="Qwen/Qwen3-14B")
    p_sft.add_argument("--out", required=True)
    p_sft.add_argument("--epochs", type=int, default=3)
    p_sft.add_argument("--batch-size", type=int, default=1)
    p_sft.add_argument("--grad-accum", type=int, default=8)
    p_sft.add_argument("--lr", type=float, default=1.5e-4)
    p_sft.add_argument("--lora-r", type=int, default=32)
    p_sft.add_argument("--max-seq-len", type=int, default=16384)
    p_sft.add_argument("--thinking", action="store_true", default=True)
    p_sft.add_argument("--include-full-episodes", action="store_true")

    p_dpo = sub.add_parser("dpo", help="Stage 2: DPO on DRC recovery + human design corrections")
    p_dpo.add_argument("--dataset-dir", required=True, help="Path to <home>/fine-tune/datasets/latest")
    p_dpo.add_argument("--base-model", required=True, help="Stage-1 SFT adapter/merged model path")
    p_dpo.add_argument("--out", required=True)
    p_dpo.add_argument("--epochs", type=int, default=2)
    p_dpo.add_argument("--batch-size", type=int, default=1)
    p_dpo.add_argument("--grad-accum", type=int, default=8)
    p_dpo.add_argument("--lr", type=float, default=5e-6)
    p_dpo.add_argument("--beta", type=float, default=0.1)
    p_dpo.add_argument("--lora-r", type=int, default=16)
    p_dpo.add_argument("--max-seq-len", type=int, default=8192)

    args = ap.parse_args(argv)
    return run_sft(args) if args.stage == "sft" else run_dpo(args)


if __name__ == "__main__":
    sys.exit(main())
