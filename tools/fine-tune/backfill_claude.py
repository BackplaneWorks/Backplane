#!/usr/bin/env python3
"""Backfill Backplane fine-tune `episode.jsonl` bundles from Claude Code session logs.

Reads a Claude Code on-disk session transcript (`~/.claude/projects/<slug>/<session>.jsonl`)
and emits a schema-valid Backplane episode bundle (`<out-dir>/episodes/<YYYY-MM-DD>/ep-<id>-1.episode.jsonl`
plus `<out-dir>/index.jsonl`) consumable by `export_sft.py`.

Stdlib only. Examples:

    python3 backfill_claude.py session.jsonl --out-dir ~/backplane-home/fine-tune --redact
    python3 backfill_claude.py session.jsonl --out-dir fine-tune/ --thread t123 --project my-board
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

from export_sft import rd, redact

MAX_TOOL_OUTPUT_BYTES = 256 * 1024


def sanitize_id(s: str) -> str:
    out = re.sub(r"[^A-Za-z0-9_-]", "_", s or "session")
    return out or "session"


def norm_ts(ts: str | None) -> str:
    if isinstance(ts, str) and ts:
        # Normalize millisecond ISO timestamps to RFC 3339 seconds UTC
        m = re.match(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})", ts)
        if m:
            return m.group(1) + "Z"
        return ts
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def extract_text(content) -> str:
    if content is None:
        return ""
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for item in content:
            if isinstance(item, str):
                parts.append(item)
            elif isinstance(item, dict):
                if isinstance(item.get("text"), str):
                    parts.append(item["text"])
                elif item.get("type") == "image":
                    parts.append("[image]")
                else:
                    parts.append(json.dumps(item, ensure_ascii=False))
            else:
                parts.append(str(item))
        return "\n".join(parts)
    if isinstance(content, dict):
        if isinstance(content.get("text"), str):
            return content["text"]
        return json.dumps(content, ensure_ascii=False)
    return str(content)


def tail_truncate(text: str, max_bytes: int = MAX_TOOL_OUTPUT_BYTES) -> tuple[str, bool]:
    raw = text.encode("utf-8")
    if len(raw) <= max_bytes:
        return text, False
    cut = raw[:max_bytes].decode("utf-8", errors="ignore")
    return cut, True


def try_env_delta(tool_name: str, output: str) -> tuple[str, dict] | None:
    """Extract structured DRC/ERC/review env.delta records from Backplane MCP tool outputs."""
    short = tool_name.rsplit("__", 1)[-1]
    if short not in ("kicad_edit", "design_review"):
        return None
    try:
        parsed = json.loads(output)
    except Exception:
        return None
    if not isinstance(parsed, dict):
        return None
    if short == "kicad_edit" and isinstance(parsed.get("check"), dict):
        saved = str(parsed.get("saved") or "")
        kind = "erc" if saved.endswith(".kicad_sch") else "drc"
        return kind, parsed["check"]
    if short == "design_review" and "verdict" in parsed:
        return "review", {
            "verdict": parsed.get("verdict"),
            "scope": parsed.get("scope"),
            "counts": parsed.get("counts"),
            "by_source": parsed.get("by_source"),
        }
    return None


def normalize_tools(raw_tools) -> list[dict]:
    out = []
    seen = set()
    if not isinstance(raw_tools, list):
        return out
    for t in raw_tools:
        if not isinstance(t, dict):
            continue
        name = t.get("name")
        if not isinstance(name, str) or not name or name in seen:
            continue
        seen.add(name)
        params = t.get("parameters") or t.get("input_schema") or t.get("inputSchema")
        if not isinstance(params, dict):
            params = {"type": "object", "properties": {}}
        out.append({
            "name": name,
            "description": t.get("description") if isinstance(t.get("description"), str) else "",
            "parameters": params,
        })
    return out


def next_episode_seq(out_dir: Path, thread_id: str) -> int:
    idx = out_dir / "index.jsonl"
    if not idx.exists():
        return 1
    prefix = f"ep-{sanitize_id(thread_id)}-"
    max_seq = 0
    for line in idx.read_text(encoding="utf-8", errors="ignore").splitlines():
        try:
            obj = json.loads(line)
        except Exception:
            continue
        ep = obj.get("episode") or ""
        if ep.startswith(prefix):
            try:
                max_seq = max(max_seq, int(ep[len(prefix):]))
            except ValueError:
                pass
    return max_seq + 1


def convert_session(
    src: Path,
    thread_override: str | None = None,
    project_override: str | None = None,
    do_redact: bool = False,
) -> tuple[list[dict], dict]:
    raw_rows = []
    with src.open(encoding="utf-8", errors="replace") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                raw_rows.append(json.loads(line))
            except json.JSONDecodeError:
                continue

    session_id = src.stem
    model = ""
    project = project_override or ""
    system_prompt = ""
    tools: list[dict] = []
    first_ts = None
    last_ts = None

    for r in raw_rows:
        if r.get("sessionId") and session_id == src.stem:
            session_id = str(r["sessionId"])
        if r.get("timestamp"):
            ts = norm_ts(r["timestamp"])
            if first_ts is None:
                first_ts = ts
            last_ts = ts
        if not project and isinstance(r.get("cwd"), str) and r["cwd"]:
            project = Path(r["cwd"]).name
        if not model and r.get("type") == "assistant":
            m = r.get("requestedModel") or (r.get("message") or {}).get("model")
            if isinstance(m, str) and m:
                model = m
        if r.get("type") == "api-request-shape":
            shape = r.get("shape") or {}
            if not system_prompt and shape.get("system"):
                system_prompt = extract_text(shape["system"])
            if not tools and shape.get("tools"):
                tools = normalize_tools(shape["tools"])

    thread_id = thread_override or f"claude-{session_id[:12]}"
    first_ts = first_ts or norm_ts(None)
    last_ts = last_ts or first_ts

    records: list[dict] = []
    turn = 0
    turn_open = False
    turn_usage = [0, 0]
    seen_msg_usage: set[str] = set()
    call_names: dict[str, str] = {}

    def close_turn(ts_at: str):
        nonlocal turn_open, turn_usage
        if not turn_open:
            return
        rec = {
            "$": "turn.end",
            "at": ts_at,
            "turn": turn,
            "state": "completed",
        }
        if turn_usage[0] or turn_usage[1]:
            rec["usage"] = {"input_tokens": turn_usage[0], "output_tokens": turn_usage[1]}
        records.append(rec)
        turn_open = False
        turn_usage = [0, 0]

    for r in raw_rows:
        if r.get("isSidechain"):
            continue
        rtype = r.get("type")
        ts = norm_ts(r.get("timestamp") or last_ts)
        msg = r.get("message") if isinstance(r.get("message"), dict) else {}
        content = msg.get("content")

        if rtype == "user":
            if isinstance(content, str):
                text = content.strip()
                if not text:
                    continue
                close_turn(ts)
                turn += 1
                turn_open = True
                records.append({"$": "turn.start", "at": ts, "turn": turn})
                records.append({"$": "msg", "at": ts, "turn": turn, "role": "user", "text": text})
            elif isinstance(content, list):
                tool_results = [b for b in content if isinstance(b, dict) and b.get("type") == "tool_result"]
                text_blocks = [
                    b.get("text", "")
                    for b in content
                    if isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str)
                ]
                if text_blocks and not tool_results:
                    joined = "\n".join(t for t in text_blocks if t.strip()).strip()
                    if joined:
                        close_turn(ts)
                        turn += 1
                        turn_open = True
                        records.append({"$": "turn.start", "at": ts, "turn": turn})
                        records.append({"$": "msg", "at": ts, "turn": turn, "role": "user", "text": joined})
                for b in tool_results:
                    if not turn_open:
                        turn += 1
                        turn_open = True
                        records.append({"$": "turn.start", "at": ts, "turn": turn})
                    cid = str(b.get("tool_use_id") or "")
                    if not cid:
                        continue
                    is_err = bool(b.get("is_error"))
                    raw_out = extract_text(b.get("content"))
                    out_txt, truncated = tail_truncate(raw_out)
                    records.append({
                        "$": "tool.result",
                        "at": ts,
                        "turn": turn,
                        "call_id": cid,
                        "ok": not is_err,
                        "output": out_txt,
                        "truncated": truncated,
                    })
                    if not is_err and cid in call_names:
                        delta = try_env_delta(call_names[cid], raw_out)
                        if delta:
                            records.append({
                                "$": "env.delta",
                                "at": ts,
                                "turn": turn,
                                "kind": delta[0],
                                "summary": delta[1],
                            })

        elif rtype == "assistant":
            if not isinstance(content, list):
                continue
            if not turn_open:
                turn += 1
                turn_open = True
                records.append({"$": "turn.start", "at": ts, "turn": turn})
            mid = str(msg.get("id") or "")
            usage = msg.get("usage")
            if isinstance(usage, dict) and mid and mid not in seen_msg_usage:
                seen_msg_usage.add(mid)
                inp = (
                    int(usage.get("input_tokens") or 0)
                    + int(usage.get("cache_read_input_tokens") or 0)
                    + int(usage.get("cache_creation_input_tokens") or 0)
                )
                out_t = int(usage.get("output_tokens") or 0)
                turn_usage[0] += inp
                turn_usage[1] += out_t
            for b in content:
                if not isinstance(b, dict):
                    continue
                btype = b.get("type")
                if btype == "thinking":
                    t = b.get("thinking")
                    if isinstance(t, str) and t.strip():
                        records.append({
                            "$": "thinking",
                            "at": ts,
                            "turn": turn,
                            "final": False,
                            "text": t,
                        })
                elif btype == "text":
                    t = b.get("text")
                    if isinstance(t, str) and t:
                        records.append({
                            "$": "msg",
                            "at": ts,
                            "turn": turn,
                            "role": "assistant",
                            "text": t,
                        })
                elif btype == "tool_use":
                    cid = str(b.get("id") or f"call_{len(records)}")
                    name = str(b.get("name") or "tool")
                    args = b.get("input") if isinstance(b.get("input"), dict) else {}
                    call_names[cid] = name
                    records.append({
                        "$": "tool.call",
                        "at": ts,
                        "turn": turn,
                        "call_id": cid,
                        "name": name,
                        "args": args,
                    })

    close_turn(last_ts)
    records.append({
        "$": "episode.end",
        "at": last_ts,
        "outcome": "completed",
        "human_rating": None,
    })

    start_meta = {
        "at": first_ts,
        "thread": thread_id,
        "agent": "claude",
        "model": model or "claude",
        "provider": "anthropic",
        "harness": "backplane/backfill-claude",
        "project": project or "unknown",
        "system_prompt": system_prompt,
        "tools": tools,
        "turns": turn,
        "last_at": last_ts,
    }
    if do_redact:
        records = rd(records, True)
        start_meta["system_prompt"] = redact(start_meta["system_prompt"], True)
        start_meta["tools"] = rd(start_meta["tools"], True)
    return records, start_meta


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("input", type=Path, help="Claude Code session .jsonl file")
    ap.add_argument("--out-dir", type=Path, required=True, help="Backplane fine-tune home dir (e.g. <home>/fine-tune)")
    ap.add_argument("--thread", default=None, help="Backplane thread id to stamp on the episode")
    ap.add_argument("--project", default=None, help="Project name override")
    ap.add_argument("--redact", action="store_true", help="Scrub secret patterns and normalize home paths")
    args = ap.parse_args(argv)

    records, meta = convert_session(args.input, args.thread, args.project, args.redact)
    if meta["turns"] == 0:
        print("error: no turns found in input session", file=sys.stderr)
        return 1

    seq = next_episode_seq(args.out_dir, meta["thread"])
    ep_id = f"ep-{sanitize_id(meta['thread'])}-{seq}"
    day = meta["at"][:10]
    ep_dir = args.out_dir / "episodes" / day
    ep_dir.mkdir(parents=True, exist_ok=True)
    ep_path = ep_dir / f"{ep_id}.episode.jsonl"

    start_rec = {
        "$": "episode.start",
        "at": meta["at"],
        "episode": ep_id,
        "thread": meta["thread"],
        "agent": meta["agent"],
        "model": meta["model"],
        "provider": meta["provider"],
        "harness": meta["harness"],
        "project": meta["project"],
        "system_prompt": meta["system_prompt"],
        "tools": meta["tools"],
    }

    with ep_path.open("w", encoding="utf-8") as fh:
        fh.write(json.dumps(start_rec, ensure_ascii=False) + "\n")
        for r in records:
            fh.write(json.dumps(r, ensure_ascii=False) + "\n")

    idx_entry = {
        "episode": ep_id,
        "thread": meta["thread"],
        "project": meta["project"],
        "agent": meta["agent"],
        "model": meta["model"],
        "turns": meta["turns"],
        "outcome": "completed",
        "path": f"episodes/{day}/{ep_id}.episode.jsonl",
        "at": meta["last_at"],
    }
    with (args.out_dir / "index.jsonl").open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(idx_entry, ensure_ascii=False) + "\n")

    counts = {}
    for r in records:
        k = r["$"]
        counts[k] = counts.get(k, 0) + 1
    print(f"Wrote {ep_path} ({meta['turns']} turns, {len(records) + 1} records: {counts})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
