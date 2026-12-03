#!/usr/bin/env python3
"""Extract human-in-the-loop PCB design lessons and hindsight-distillation prompts from DPO pairs.

Reads `<datasets>/dpo/{train,val}.jsonl` and writes:
  1. `lessons/lessons.md` — human-readable engineering rules learned from mid-session corrections
     and KiCad DRC failure -> recovery pairs (can also be fed into Backplane standing rules!).
  2. `lessons/hindsight_prompts.jsonl` — prompts you can feed to a frontier teacher model once a
     week to synthesize proactive "I anticipated this constraint on the first try" SFT examples.

Stdlib only. Example:

    python3 tools/fine-tune/hindsight_lessons.py <home>/fine-tune/datasets/latest
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def load_dpo(root: Path) -> list[dict]:
    rows = []
    for split in ("train.jsonl", "val.jsonl"):
        p = root / "dpo" / split
        if not p.exists():
            continue
        for line in p.read_text(encoding="utf-8").splitlines():
            if line.strip():
                try:
                    rows.append(json.loads(line))
                except json.JSONDecodeError:
                    pass
    return rows


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("dataset_dir", type=Path, help="Dataset dir (e.g. <home>/fine-tune/datasets/latest)")
    args = ap.parse_args(argv)

    rows = load_dpo(args.dataset_dir)
    out_dir = args.dataset_dir / "lessons"
    out_dir.mkdir(parents=True, exist_ok=True)

    md_lines = [
        "# Distilled PCB Engineering Lessons (Auto-Mined from Backplane Sessions)",
        "",
        "Generated automatically from mid-session human design corrections and KiCad DRC failure→recovery pairs.",
        "",
    ]
    hindsight_rows = []

    human_rows = [r for r in rows if r.get("source") == "human_correction"]
    drc_rows = [r for r in rows if r.get("source") == "drc_recovery"]

    md_lines.append(f"## Human Design Corrections ({len(human_rows)})")
    md_lines.append("")
    for idx, r in enumerate(human_rows, 1):
        sig = r.get("signal") or {}
        fb = (sig.get("human_feedback") or "").strip()
        ep = sig.get("episode") or "unknown"
        user_prompt = ""
        for m in r.get("prompt") or []:
            if m.get("role") == "user":
                user_prompt = (m.get("content") or "").strip()
        rej = ((r.get("rejected") or [{}])[0].get("content") or "").strip()
        cho = ((r.get("chosen") or [{}])[0].get("content") or "").strip()
        md_lines.append(f"### {idx}. `{ep}` (turn {sig.get('turn_rejected')} → {sig.get('turn_chosen')})")
        md_lines.append(f"- **Feedback given:** {fb[:400].replace(chr(10), ' ')}")
        md_lines.append(f"- **Better approach adopted:** {cho[:400].replace(chr(10), ' ')}")
        md_lines.append("")

        hindsight_rows.append({
            "episode": ep,
            "source": "human_correction",
            "teacher_prompt": (
                "You are generating a proactive hardware-engineering SFT training example.\n"
                "Below is an original user request, an assistant's initial suboptimal response, "
                "the engineer's correction, and the improved response.\n"
                "Rewrite the assistant's response to the ORIGINAL user request so that it "
                "proactively anticipates the engineer's constraint in its <think> block and executes "
                "the improved design/tool plan on the FIRST try.\n\n"
                f"ORIGINAL REQUEST:\n{user_prompt[:2500]}\n\n"
                f"INITIAL SUBOPTIMAL RESPONSE:\n{rej[:2000]}\n\n"
                f"ENGINEER CORRECTION:\n{fb[:1500]}\n\n"
                f"IMPROVED RESPONSE:\n{cho[:2500]}"
            ),
            "original_prompt": r.get("prompt"),
        })

    md_lines.append(f"## KiCad DRC / ERC Recovery Patterns ({len(drc_rows)})")
    md_lines.append("")
    for idx, r in enumerate(drc_rows[:50], 1):
        sig = r.get("signal") or {}
        ep = sig.get("episode") or "unknown"
        bad_sum = sig.get("rejected_summary") or {}
        new_errs = bad_sum.get("new") if isinstance(bad_sum, dict) else []
        first_err = new_errs[0] if isinstance(new_errs, list) and new_errs else str(bad_sum)[:200]
        md_lines.append(
            f"- **{idx}. `{ep}` turn {sig.get('turn')}** ({sig.get('kind')}): "
            f"+{sig.get('rejected_drc_new')} new violation(s) (`{first_err}`) → cleared {sig.get('chosen_drc_gone')} (left={sig.get('chosen_drc_left')})."
        )
    md_lines.append("")

    (out_dir / "lessons.md").write_text("\n".join(md_lines), encoding="utf-8")
    with (out_dir / "hindsight_prompts.jsonl").open("w", encoding="utf-8") as fh:
        for row in hindsight_rows:
            fh.write(json.dumps(row, ensure_ascii=False) + "\n")

    print(f"Wrote {out_dir / 'lessons.md'} and {len(hindsight_rows)} hindsight prompt(s) -> {out_dir / 'hindsight_prompts.jsonl'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
