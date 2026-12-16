#!/usr/bin/env python3
"""Run the two Linux GPUI test executables in alternating order on one allowed CPU."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def parse(text):
    if "test result: ok. 1 passed;" not in text:
        raise ValueError("Missing successful GPUI workload")
    def fields(prefix):
        row, = [s for s in text.splitlines() if s.startswith(prefix)]
        return {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", row)}
    if fields("ABA ") != {"hits": 14, "offered": 14}:
        raise ValueError("Lost delta base")
    plot = fields("MEM after_plot ")
    final = fields("MEM alternating ")
    return dict(through_plot=plot, lookup=fields("PLOT "), alternating=final)


def run(binary, home):
    args = [binary, "--ignored", "--exact", "memory_bench::workspace", "--nocapture", "--test-threads=1"]
    env = dict(os.environ, BACKPLANE_NO_SCOPE="1", TMPDIR=str(home))
    for k in ("DISPLAY", "WAYLAND_DISPLAY"):
        env.pop(k, None)
    return parse(subprocess.check_output(args, env=env, text=True, stderr=subprocess.STDOUT))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--cpu", type=int, default=min(os.sched_getaffinity(0)))
    parser.add_argument("--runs", type=int, default=21)
    args = parser.parse_args()
    os.sched_setaffinity(0, {args.cpu})
    work = Path(__file__).resolve().parents[1] / "build/memory"
    work.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=work) as temp:
        for i in range(1, args.runs + 1):
            labels = ("base", "candidate") if i % 2 else ("candidate", "base")
            for name in labels:
                result = run(getattr(args, name).resolve(), temp)
                print(json.dumps(dict(lane=name, iteration=i, cpu=args.cpu, **result)), flush=True)


if __name__ == "__main__":
    main()
