#!/usr/bin/env python3
"""Deterministic synthetic stress events.jsonl for thread loading & scrolling benchmarks.

Usage: gen_stress_thread.py OUT_EVENTS_JSONL [SEED]

Produces a multi-project, multi-thread log with:
  - t-stress-3000 : 3,000 entries (rich markdown, code blocks, tables, tool logs, user prompts)
  - t-tools-1000  : 1,000 entries dominated by heavy 12-16 KB tool outputs & large markdown replies
  - t-med-300     :   300 entries (for thread-switch ping-pong benchmarks)
  - 15 background threads (~10,000 mixed events total across the log)
Purely synthetic content; no real names, emails, or paths.
"""
import json
import random
import sys

out_path = sys.argv[1]
seed = int(sys.argv[2]) if len(sys.argv) > 2 else 42
rnd = random.Random(seed)

T0 = 1_785_000_000
WORDS = (
    "schematic footprint regulator decoupling clearance impedance stackup routing "
    "placement thermal copper ground signal clock reset sensor antenna connector "
    "header gerber drill via trace pad net rail capacitor resistor inductor diode "
    "mosfet oscillator crystal filter ferrite bead shield enclosure bracket"
).split()


def sentence(n_words: int) -> str:
    return " ".join(rnd.choice(WORDS) for _ in range(n_words)).capitalize() + "."


def code_block(lang: str, n_lines: int, tag: int) -> str:
    lines = [f"```{lang}"]
    for i in range(n_lines):
        if lang == "rust":
            lines.append(
                f"fn check_net_{tag}_{i}(v_mv: u32, r_ohm: f64) -> f64 {{ (v_mv as f64) / (r_ohm + {i + 1}.0) }}"
            )
        elif lang == "ts":
            lines.append(
                f"export function traceWidth_{tag}_{i}(amps: number): number {{ return Math.max(0.15, amps * 0.{12 + (i % 80)}); }}"
            )
        else:
            lines.append(
                f"def calc_margin_{tag}_{i}(vin: float) -> float: return round(vin * 0.95 - {i} * 1e-3, 4)"
            )
    lines.append("```")
    return "\n".join(lines)


def markdown_table(n_rows: int) -> str:
    out = ["| Ref | Value | Package | Rating | Notes |", "| --- | --- | --- | --- | --- |"]
    for i in range(n_rows):
        out.append(f"| R{i+1} | {(i % 9 + 1) * 10}k | 0402 | 1% 50V | {sentence(4)} |")
    return "\n".join(out)


def rich_assistant_md(idx: int, heavy: bool = False) -> str:
    parts = [f"### Analysis step {idx}\n"]
    n_paras = 4 if heavy else 2
    for _ in range(n_paras):
        parts.append(" ".join(sentence(rnd.randint(10, 22)) for _ in range(3)))
    parts.append(
        "\n".join(f"- **{WORDS[k % len(WORDS)]}**: {sentence(rnd.randint(8, 16))}" for k in range(4))
    )
    lang = ("rust", "ts", "python")[idx % 3]
    parts.append(code_block(lang, 60 if heavy else 24, idx))
    if idx % 3 == 0:
        parts.append(markdown_table(10 if heavy else 5))
    return "\n\n".join(parts)


def heavy_tool_summary(idx: int, size_kb: int) -> str:
    # Realistic multi-line tool output summary (e.g. build/grep/diff output)
    target = size_kb * 1024
    lines = [f"$ cargo test --package board-check -- step_{idx}"]
    cur = len(lines[0])
    n = 0
    while cur < target:
        line = f"  [{n:04d}] src/module_{n % 17}.rs:{10 + n}: {sentence(14)}"
        lines.append(line)
        cur += len(line) + 1
        n += 1
    return "\n".join(lines)


with open(out_path, "w", buffering=1 << 20) as w:
    def put(obj):
        w.write(json.dumps(obj, separators=(",", ":")) + "\n")

    projs = [f"p{T0}-{i}" for i in range(3)]
    for i, p in enumerate(projs):
        put({"$": "ProjectCreated", "id": p, "title": f"Synth Project {i}", "root": f"/home/user/synth/proj{i}", "at": T0})

    threads = [
        ("t-stress-3000", projs[0], "Stress 3000 Entries"),
        ("t-tools-1000", projs[0], "Heavy Tools 1000"),
        ("t-med-300", projs[1], "Medium 300 Entries"),
    ] + [(f"t-bg-{i}", projs[i % 3], f"Background Thread {i}") for i in range(15)]

    for i, (tid, pid, title) in enumerate(threads):
        put({
            "$": "ThreadCreated", "id": tid, "project": pid, "title": title,
            "env": "local", "branch": "", "worktree": "", "provider": "claude",
            "model": "", "at": T0 + i,
        })

    mid = 0
    at = T0 + 100

    # 1. t-stress-3000: 3,000 entries interleaved with realistic turn structure
    #    Each turn: 1 user msg + 4 tool calls + 2 info/step + 3 assistant msgs = 10 entries * 300 turns = 3,000
    for turn in range(300):
        at += 15
        mid += 1
        put({
            "$": "MessagePosted", "thread": "t-stress-3000", "msg": f"m{at}-{mid}",
            "role": "user", "text": f"Turn {turn}: " + sentence(rnd.randint(12, 28)), "at": at,
        })
        if turn % 3 == 0:
            put({
                "$": "MessageAttached", "thread": "t-stress-3000", "msg": f"m{at}-{mid}",
                "name": f"board-rev-{turn}.png", "path": f"/home/user/synth/proj0/attachments/a-{turn}-board.png",
                "mime": "image/png", "at": at,
            })
        for k in range(4):
            at += 2
            mid += 1
            kind = ("Bash", "Read", "Edit", "Grep")[k]
            summary = heavy_tool_summary(mid, 4) if (turn % 5 == 0 and k == 0) else sentence(rnd.randint(8, 20))
            put({
                "$": "ActivityLogged", "thread": "t-stress-3000", "act": f"g{at}-{mid}",
                "tone": "tool", "kind": kind, "summary": summary, "at": at,
            })
        for k in range(2):
            at += 1
            mid += 1
            put({
                "$": "ActivityLogged", "thread": "t-stress-3000", "act": f"g{at}-{mid}",
                "tone": "info", "kind": "note", "summary": f"Checked constraint {turn}.{k}: {sentence(8)}", "at": at,
            })
        for k in range(3):
            at += 3
            mid += 1
            put({
                "$": "MessagePosted", "thread": "t-stress-3000", "msg": f"m{at}-{mid}",
                "role": "assistant", "text": rich_assistant_md(mid, heavy=(k == 2)), "at": at,
            })

    # 2. t-tools-1000: 1,000 entries with very heavy tool outputs (12 KB each) & big markdown
    for turn in range(100):
        at += 10
        mid += 1
        put({
            "$": "MessagePosted", "thread": "t-tools-1000", "msg": f"m{at}-{mid}",
            "role": "user", "text": f"Heavy turn {turn}: {sentence(15)}", "at": at,
        })
        for k in range(7):
            at += 2
            mid += 1
            put({
                "$": "ActivityLogged", "thread": "t-tools-1000", "act": f"g{at}-{mid}",
                "tone": "tool", "kind": ("Bash", "Read", "Grep")[k % 3],
                "summary": heavy_tool_summary(mid, 12), "at": at,
            })
        for k in range(2):
            at += 3
            mid += 1
            put({
                "$": "MessagePosted", "thread": "t-tools-1000", "msg": f"m{at}-{mid}",
                "role": "assistant", "text": rich_assistant_md(mid, heavy=True), "at": at,
            })

    # 3. t-med-300: 300 entries
    for turn in range(50):
        at += 10
        mid += 1
        put({
            "$": "MessagePosted", "thread": "t-med-300", "msg": f"m{at}-{mid}",
            "role": "user", "text": f"Medium turn {turn}: {sentence(10)}", "at": at,
        })
        for k in range(3):
            at += 1
            mid += 1
            put({
                "$": "ActivityLogged", "thread": "t-med-300", "act": f"g{at}-{mid}",
                "tone": "tool", "kind": "Read", "summary": sentence(12), "at": at,
            })
        for k in range(2):
            at += 2
            mid += 1
            put({
                "$": "MessagePosted", "thread": "t-med-300", "msg": f"m{at}-{mid}",
                "role": "assistant", "text": rich_assistant_md(mid, heavy=False), "at": at,
            })

    # 4. Background threads (~5,000 events across 15 threads for realistic index size)
    for i in range(5000):
        at += 1
        tid = f"t-bg-{i % 15}"
        mid += 1
        if i % 3 == 0:
            put({"$": "SettingSet", "key": f"liveness.{tid}", "value": str(at), "at": at})
        elif i % 3 == 1:
            put({"$": "MessagePosted", "thread": tid, "msg": f"m{at}-{mid}", "role": "assistant", "text": sentence(20), "at": at})
        else:
            put({"$": "ActivityLogged", "thread": tid, "act": f"g{at}-{mid}", "tone": "tool", "kind": "Bash", "summary": sentence(10), "at": at})

    put({"$": "SettingSet", "key": "restart.continue", "value": "off", "at": at + 1})
