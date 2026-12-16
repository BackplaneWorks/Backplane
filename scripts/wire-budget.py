#!/usr/bin/env python3
"""Replay the wire budgets. Exit 1 if any workload or the aggregate misses 10x."""
from decimal import Decimal
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
HOST_CASES = ("cold", "idle", "active", "reads", "transfer", "clients", "http")


def run(crate, binary, test):
    command = ["../../scripts/cargo-q", "test", "--offline", "--bin", binary,
               test, "--", "--nocapture"]
    return subprocess.run(command, cwd=ROOT / "native" / crate, stdout=subprocess.PIPE,
                          text=True, check=True).stdout


def read_results(host, gpui):
    for output, test in ((host, "replay_wire_bytes"), (gpui, "view_update_wire_budget")):
        if not re.search(rf"::{test} \.\.\. ok", output) or "test result: FAILED" in output:
            raise ValueError(f"missing passing test {test}")
    cases = {}
    for name in HOST_CASES:
        lines = re.findall(rf"\b{name}: \d+ frames (\d+) http (\d+) headers (\d+) payload (\d+) total", host)
        if len(lines) != 2:
            raise ValueError(f"expected one baseline and one optimized result for {name}")
        for line in lines:
            if sum(map(int, line[:3])) != int(line[3]):
                raise ValueError(f"bad accounting for {name}")
        cases[name] = tuple(int(line[3]) for line in lines)
    sums = [sum(column) for column in zip(*cases.values())]
    if list(map(int, re.findall(r"^total (\d+)$", host, re.M))) != sums:
        raise ValueError("host totals do not match workloads")
    [(before, after)] = re.findall(r"GPUI requests (\d+) -> (\d+)", gpui)
    cases["desktop"] = int(before), int(after)
    cases["aggregate"] = tuple(sum(column) for column in zip(*cases.values()))
    return cases


def main(args):
    if len(args) == 2:
        host, gpui = (Path(p).read_text() for p in args)
    elif not args:
        host = run("host", "backplane-hub", "wire_budget")
        gpui = run("gpui", "backplane-gpui", "view_update_wire_budget")
    else:
        raise SystemExit("usage: scripts/wire-budget.py [HOST_LOG GPUI_LOG]")
    cases = read_results(host, gpui)
    print("| Workload | Baseline bytes | Optimized bytes | Reduction | Factor | 10× |")
    print("| --- | ---: | ---: | ---: | ---: | --- |")
    for name, (before, after) in cases.items():
        factor = Decimal(before) / after
        reduction = Decimal(100 * (before - after)) / before
        grade = "pass" if 10 * after <= before else "miss"
        print(f"| {name} | {before} | {after} | {reduction:.4f}% | {factor:.4f}× | {grade} |")
    return int(any(10 * after > before for before, after in cases.values()))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
