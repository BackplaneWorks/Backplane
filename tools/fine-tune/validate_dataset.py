#!/usr/bin/env python3
"""Strict validator for Backplane fine-tune datasets (SFT + DPO + tool_use).

Checks every emitted JSONL file under `<home>/fine-tune/datasets/latest/` (or individual
files) against TRL / Unsloth / Axolotl chat-template invariants and secret-leak patterns:

  - Valid JSON per line
  - OpenAI messages: starts with `system`, ends on final `assistant` (no trailing `user` or `tool`)
  - Strict 1:1 `tool_call_id` matching: every `assistant.tool_calls` is immediately followed by
    `role: "tool"` replies for the exact same IDs, and every `function.arguments` is valid JSON
  - TRL DPO: `prompt`, `chosen`, `rejected` are non-empty message lists and `chosen != rejected`
  - Zero leaked secret patterns (sk-, gh*_, AKIA, AIza, Bearer, x-api-key)

Stdlib only. Example:

    python3 tools/fine-tune/validate_dataset.py <home>/fine-tune/datasets/latest --check-redacted
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

SECRET_PATTERNS = [
    ("sk", re.compile(r"\bsk-[A-Za-z0-9_-]{16,}\b")),
    ("gh", re.compile(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b")),
    ("aws", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("gcp", re.compile(r"\bAIza[0-9A-Za-z_-]{20,}\b")),
    ("bearer", re.compile(r"(?i)\bbearer\s+(?!REDACTED\b)[A-Za-z0-9._-]{16,}\b")),
    ("api_key", re.compile(r"(?i)\bx-api-key:\s*(?!REDACTED\b)\S{8,}")),
]
RAW_HOME_RE = re.compile(r"(?i)(?:[A-Z]:\\Users\\(?!user\b)[\w.-]+|/Users/(?!user\b)[\w.-]+|/home/(?!user\b)[\w.-]+)")


def scan_secrets(text: str, check_home: bool) -> list[str]:
    hits = []
    for label, rx in SECRET_PATTERNS:
        if rx.search(text):
            hits.append(f"secret:{label}")
    if check_home and RAW_HOME_RE.search(text):
        hits.append("raw_home_path")
    return hits


def validate_messages(msgs: list, where: str) -> list[str]:
    errs = []
    if not isinstance(msgs, list) or len(msgs) < 2:
        return [f"{where}: messages must be a list of >= 2 entries"]
    if msgs[0].get("role") != "system":
        errs.append(f"{where}: first message role is {msgs[0].get('role')!r}, expected 'system'")
    last = msgs[-1]
    if last.get("role") != "assistant" or last.get("tool_calls"):
        errs.append(f"{where}: last message must be a final assistant message without tool_calls")

    i = 0
    while i < len(msgs):
        m = msgs[i]
        role = m.get("role")
        if role not in ("system", "user", "assistant", "tool"):
            errs.append(f"{where}[{i}]: unknown role {role!r}")
            i += 1
            continue
        tcs = m.get("tool_calls")
        if tcs:
            if role != "assistant":
                errs.append(f"{where}[{i}]: tool_calls on non-assistant role {role!r}")
            expected_ids = []
            for tc in tcs:
                cid = tc.get("id")
                fn = tc.get("function") or {}
                if not cid or not fn.get("name"):
                    errs.append(f"{where}[{i}]: malformed tool_call {tc!r}")
                    continue
                expected_ids.append(cid)
                raw_args = fn.get("arguments")
                if not isinstance(raw_args, str):
                    errs.append(f"{where}[{i}]: function.arguments must be JSON string")
                else:
                    try:
                        json.loads(raw_args)
                    except json.JSONDecodeError:
                        errs.append(f"{where}[{i}]: function.arguments is invalid JSON")
            got_ids = []
            j = i + 1
            while j < len(msgs) and msgs[j].get("role") == "tool":
                got_ids.append(msgs[j].get("tool_call_id"))
                j += 1
            if set(got_ids) != set(expected_ids) or len(got_ids) != len(expected_ids):
                errs.append(f"{where}[{i}]: tool_call_id mismatch expected={expected_ids} got={got_ids}")
            i = j
            continue
        if role == "tool":
            errs.append(f"{where}[{i}]: orphan role='tool' without preceding assistant tool_calls")
        i += 1
    return errs


def validate_sft_file(path: Path, check_redacted: bool) -> tuple[int, int, list[str]]:
    errs = []
    rows = 0
    max_chars = 0
    for ln, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not raw.strip():
            continue
        rows += 1
        max_chars = max(max_chars, len(raw))
        if check_redacted:
            leaks = scan_secrets(raw, check_home=True)
            if leaks:
                errs.append(f"{path.name}:{ln}: redaction leak {leaks}")
        try:
            obj = json.loads(raw)
        except json.JSONDecodeError as e:
            errs.append(f"{path.name}:{ln}: invalid JSON ({e})")
            continue
        errs.extend(validate_messages(obj.get("messages"), f"{path.name}:{ln}"))
    return rows, max_chars, errs


def validate_dpo_file(path: Path, check_redacted: bool) -> tuple[int, int, list[str]]:
    errs = []
    rows = 0
    max_chars = 0
    for ln, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not raw.strip():
            continue
        rows += 1
        max_chars = max(max_chars, len(raw))
        if check_redacted:
            leaks = scan_secrets(raw, check_home=True)
            if leaks:
                errs.append(f"{path.name}:{ln}: redaction leak {leaks}")
        try:
            obj = json.loads(raw)
        except json.JSONDecodeError as e:
            errs.append(f"{path.name}:{ln}: invalid JSON ({e})")
            continue
        for field in ("prompt", "chosen", "rejected"):
            v = obj.get(field)
            if not isinstance(v, list) or not v:
                errs.append(f"{path.name}:{ln}: missing/empty `{field}`")
        if obj.get("chosen") == obj.get("rejected"):
            errs.append(f"{path.name}:{ln}: chosen == rejected")
    return rows, max_chars, errs


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("target", type=Path, help="Dataset directory (e.g. <home>/fine-tune/datasets/latest)")
    ap.add_argument("--check-redacted", action="store_true", help="Fail if secret patterns or raw home paths remain")
    args = ap.parse_args(argv)

    root = args.target
    if not root.exists():
        print(f"error: {root} does not exist", file=sys.stderr)
        return 1

    all_errors: list[str] = []
    sft_dirs = ["sft", "sft_thinking", "sft_clean_turns", "tool_use"]
    for sub in sft_dirs:
        for split in ("train.jsonl", "val.jsonl"):
            p = root / sub / split
            if not p.exists():
                continue
            rows, max_c, errs = validate_sft_file(p, args.check_redacted)
            status = "OK" if not errs else f"FAIL ({len(errs)} errors)"
            print(f"  {sub}/{split:<12} rows={rows:<5} max_chars={max_c:<8} {status}")
            all_errors.extend(errs[:10])

    for split in ("train.jsonl", "val.jsonl"):
        p = root / "dpo" / split
        if not p.exists():
            continue
        rows, max_c, errs = validate_dpo_file(p, args.check_redacted)
        status = "OK" if not errs else f"FAIL ({len(errs)} errors)"
        print(f"  dpo/{split:<12} rows={rows:<5} max_chars={max_c:<8} {status}")
        all_errors.extend(errs[:10])

    manifest = root / "manifest.json"
    if manifest.exists():
        try:
            m = json.loads(manifest.read_text(encoding="utf-8"))
            print(
                f"  manifest.json        episodes={m.get('episodes_usable')} turns={m.get('turns_total')} "
                f"avg_reward={m.get('avg_composite_reward')} OK"
            )
        except Exception as e:
            all_errors.append(f"manifest.json: invalid JSON ({e})")

    if all_errors:
        print("\nValidation FAILED:", file=sys.stderr)
        for e in all_errors[:25]:
            print(f"  - {e}", file=sys.stderr)
        return 1
    print("\nALL DATASET CHECKS PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
