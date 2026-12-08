#!/usr/bin/env python3
"""Export Backplane fine-tune capture episodes to trainer-ready JSONL.

Reads the episode bundles described in docs/fine-tune-capture.md and emits
the OpenAI ``messages`` superset (system / user / assistant with
``tool_calls`` / ``role:"tool"``, plus a ``tools`` column) that TRL,
Axolotl, Unsloth and NeMo AutoModel consume. ``--format sharegpt`` renders
the same material as ShareGPT/Vicuna rows instead.

Stdlib only. Examples:

    python3 export_sft.py ~/backplane-home/fine-tune --out sft/
    python3 export_sft.py ep.jsonl --thinking-tag think --out sft/ --val-fraction 0.1
    python3 export_sft.py fine-tune/ --min-outcome completed --min-review 1 --redact
"""

from __future__ import annotations

import argparse
import json
import random
import re
import sys
from collections import Counter
from pathlib import Path

REDACTIONS = [
    (re.compile(r"\bsk-[A-Za-z0-9_-]{16,}\b"), "sk-REDACTED"),
    (re.compile(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b"), "gh_REDACTED"),
    (re.compile(r"\bAKIA[0-9A-Z]{16}\b"), "AKIA-REDACTED"),
    (re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._-]{16,}\b"), "Bearer REDACTED"),
    (re.compile(r"(?i)\bx-api-key:\s*\S+"), "x-api-key: REDACTED"),
]
HOME_RE = re.compile(r"(?i)(?:/home/[\w.-]+|/Users/[\w.-]+|[A-Z]:\\Users\\[\w.-]+)")


def redact(text: str, home: bool) -> str:
    for rx, sub in REDACTIONS:
        text = rx.sub(sub, text)
    if home:
        text = HOME_RE.sub("/home/user", text)
    return text


def rd(obj, home: bool):
    """Redact every string inside a JSON-ish value."""
    if isinstance(obj, str):
        return redact(obj, home)
    if isinstance(obj, list):
        return [rd(v, home) for v in obj]
    if isinstance(obj, dict):
        return {k: rd(v, home) for k, v in obj.items()}
    return obj


def read_records(path: Path):
    bad = 0
    records = []
    with path.open(encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                records.append(json.loads(line))
            except json.JSONDecodeError:
                bad += 1
    if bad:
        print(f"warning: {path.name}: {bad} undecodable lines skipped", file=sys.stderr)
    return records


def build_sample(start, records, thinking: str, home: bool):
    """One episode -> (messages, tools, metadata) or None if unusable."""
    messages = [{"role": "system", "content": start.get("system_prompt", "")}]
    meta = {
        "episode": start.get("episode"),
        "thread": start.get("thread"),
        "agent": start.get("agent"),
        "model": start.get("model"),
        "provider": start.get("provider"),
        "project": start.get("project"),
        "turns": 0,
        "outcome": None,
        "reviews": [],
        "env_deltas": [],
        "usage": {"input_tokens": 0, "output_tokens": 0},
    }
    pending_think = {}  # turn -> thinking text awaiting the assistant message

    for r in records:
        kind = r.get("$")
        if kind == "thinking":
            if thinking == "drop":
                continue
            # attach verbatim thinking to the next assistant message of the turn
            pending_think[r["turn"]] = pending_think.get(r["turn"], "") + r["text"]
        elif kind == "msg":
            if r["role"] == "user":
                messages.append({"role": "user", "content": r["text"]})
            else:
                content = r["text"]
                t = pending_think.pop(r.get("turn"), "")
                if t and thinking != "drop":
                    content = f"<{thinking}>{t}</{thinking}>\n{content}"
                messages.append({"role": "assistant", "content": content})
        elif kind == "tool.call":
            messages.append({
                "role": "assistant",
                "content": "",
                "tool_calls": [{
                    "id": r.get("call_id"),
                    "type": "function",
                    "function": {
                        "name": r["name"],
                        "arguments": json.dumps(r.get("args") or {}, ensure_ascii=False),
                    },
                }],
            })
        elif kind == "tool.result":
            messages.append({
                "role": "tool",
                "tool_call_id": r.get("call_id"),
                "content": r.get("output") or "",
            })
        elif kind == "env.delta":
            meta["env_deltas"].append({"kind": r.get("kind"), "summary": r.get("summary")})
        elif kind == "turn.end":
            meta["turns"] += 1
            if r.get("state") in ("failed", "interrupted"):
                meta["outcome"] = r["state"]
            u = r.get("usage") or {}
            meta["usage"]["input_tokens"] += u.get("input_tokens", 0) or 0
            meta["usage"]["output_tokens"] += u.get("output_tokens", 0) or 0
        elif kind == "review":
            meta["reviews"].append({"verdict": r.get("verdict"), "comment": r.get("comment")})
        elif kind == "episode.end":
            if meta["outcome"] is None:
                meta["outcome"] = r.get("outcome")

    if meta["outcome"] is None and meta["turns"] > 0:
        meta["outcome"] = "completed"

    pending_think.clear()
    # a training sample must end on an assistant message
    while messages and messages[-1]["role"] in ("user", "tool"):
        messages.pop()
    if meta["turns"] == 0 or not any(m["role"] == "assistant" for m in messages):
        return None

    if home:
        messages = rd(messages, True)
    tools = rd(start.get("tools") or [], home)
    return messages, tools, meta


def to_sharegpt(messages):
    out = []
    for m in messages:
        if m["role"] == "system":
            out.append({"from": "system", "value": m["content"]})
        elif m["role"] == "user":
            out.append({"from": "human", "value": m["content"]})
        elif m["role"] == "assistant":
            text = m.get("content") or ""
            for tc in m.get("tool_calls") or []:
                f = tc["function"]
                text += f"\n[tool call {f['name']}({f['arguments']})]"
            out.append({"from": "gpt", "value": text})
        elif m["role"] == "tool":
            out.append({"from": "tool", "value": m.get("content", "")})
    return {"conversations": out}


def passes(meta, min_outcome, min_review):
    if min_outcome == "completed" and meta["outcome"] != "completed":
        return False
    if min_review and sum(1 for r in meta["reviews"] if (r.get("verdict") or "").lower() in ("approve", "approved", "accept", "accepted")) < min_review:
        return False
    return True


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("inputs", nargs="+", type=Path,
                    help="episode .jsonl files, episode/ index dirs, or a fine-tune/ home dir")
    ap.add_argument("--out", type=Path, default=Path("sft"), help="output directory")
    ap.add_argument("--format", choices=["openai", "sharegpt"], default="openai")
    ap.add_argument("--thinking", choices=["drop", "inline"], default="drop",
                    help="inline keeps verbatim thinking in the target (check the target template first)")
    ap.add_argument("--thinking-tag", default="think")
    ap.add_argument("--min-outcome", choices=["any", "completed"], default="any")
    ap.add_argument("--min-review", type=int, default=0,
                    help="require at least N approve review verdicts in the episode")
    ap.add_argument("--redact", action="store_true", help="scrub secret-shaped strings and normalize home paths")
    ap.add_argument("--val-fraction", type=float, default=0.1, help="validation share, split by episode")
    ap.add_argument("--seed", type=int, default=0)
    args = ap.parse_args(argv)

    files = []
    for p in args.inputs:
        if p.is_dir():
            files.extend(sorted(p.rglob("*.episode.jsonl")))
        else:
            files.append(p)
    if not files:
        ap.error("no episode files found")

    episodes = []
    for f in files:
        recs = read_records(f)
        starts = [r for r in recs if r.get("$") == "episode.start"]
        if not starts:
            continue
        sample = build_sample(starts[0], recs, args.thinking_tag if args.thinking == "inline" else "drop",
                              args.redact)
        if sample:
            episodes.append(sample)
    kept = [e for e in episodes if passes(e[2], args.min_outcome, args.min_review)]
    print(f"{len(files)} file(s): {len(episodes)} episode(s), {len(kept)} kept by filters", file=sys.stderr)

    rng = random.Random(args.seed)
    rng.shuffle(kept)
    n_val = round(len(kept) * args.val_fraction) if kept else 0
    splits = {"train": kept[:len(kept) - n_val], "val": kept[len(kept) - n_val:]}

    args.out.mkdir(parents=True, exist_ok=True)
    for name, rows in splits.items():
        with (args.out / f"{name}.jsonl").open("w", encoding="utf-8") as fh:
            for messages, tools, _meta in rows:
                row = {"messages": messages}
                if tools:
                    row["tools"] = tools
                if args.format == "sharegpt":
                    row = to_sharegpt(messages)
                fh.write(json.dumps(row, ensure_ascii=False) + "\n")
        print(f"{name}: {len(rows)} samples -> {args.out / (name + '.jsonl')}", file=sys.stderr)
    with (args.out / "metadata.jsonl").open("w", encoding="utf-8") as fh:
        for _messages, _tools, meta in kept:
            fh.write(json.dumps(meta, ensure_ascii=False) + "\n")
    outcomes = Counter(m["outcome"] for _m, _t, m in kept)
    print(f"outcomes: {dict(outcomes) or '{}'}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
