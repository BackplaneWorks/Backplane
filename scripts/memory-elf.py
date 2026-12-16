#!/usr/bin/env python3
"""Measure ELF text and unwind coverage for worktree hub builds without executing them."""
from argparse import ArgumentParser
import json
from pathlib import Path
import re
import subprocess


def measure(path):
    def output(*command):
        return subprocess.check_output([*command, str(path)], text=True)

    sections = output("readelf", "-WS")
    start, total = re.findall(r"\] \.text +PROGBITS +([\da-f]+) +[\da-f]+ +([\da-f]+)", sections)[0]
    lo, size = int(start, 16), int(total, 16)
    frames = output("readelf", "--debug-dump=frames")
    addresses = re.findall(r"FDE .*? pc=([0-9a-f]+)\.\.([0-9a-f]+)", frames)
    spans = sorted({(int(a, 16), int(b, 16)) for a, b in addresses})
    spans = [(a, b) for a, b in spans if lo <= a < b <= lo + size]
    if not spans or any(a[1] > b[0] for a, b in zip(spans, spans[1:])):
        raise ValueError(f"Missing or overlapping unwind records in {path}")
    covered = sum(b-a for a, b in spans)
    data = dict(lane=path.parent.name, profile=path.name.removeprefix("hub-"),
                text=size, count=len(spans), covered=covered, uncovered=size-covered)
    for cutoff in (1024, 16384, 65536):
        lengths = [b-a for a, b in spans if b-a >= cutoff]
        data[str(cutoff)] = dict(count=len(lengths), covered=sum(lengths))
    if data["profile"] == "fast":
        symbols = output("nm", "-C", "--defined-only", "--print-size").splitlines()
        for marker in ("backplane_hub::cbor::", "flate2::", "backplane_hub::retained::Cache"):
            # Count aliases at the same address once within each category.
            # Symbol names cannot account for inlining or be added across categories.
            parts = {line.split()[0]: int(line.split()[1], 16)
                     for line in symbols if marker in line and re.search(" [Tt] ", line)}
            data[marker] = dict(count=len(parts), size=sum(parts.values()))
    return data


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path, nargs="+", help="LANE/hub-{fast,release}")
    for binary in parser.parse_args().binaries:
        print(json.dumps(measure(binary)))
