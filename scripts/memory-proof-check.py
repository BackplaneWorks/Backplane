#!/usr/bin/env python3
"""Check memory samples and optional budget report arithmetic independently of pass/fail limits."""
from argparse import ArgumentParser
from fractions import Fraction
import json
from pathlib import Path
import runpy

BUDGET = runpy.run_path(str(Path(__file__).with_name("memory-budget.py")))


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def check_partitions(root):
    count = 0
    for path in root.glob("*.jsonl"):
        data = rows(path)
        if path.name.startswith("stress"):
            closed = [(r["closed"], r["clients"], r["established_or_closing"]) for r in data if "closed" in r]
            if closed != [(s, n, 0) for n in (4, 5, 8) for s in ("aba", "round_robin", "rev_minus_two")]:
                raise ValueError(f"Unverified disconnects in {path}")
        for row in data:
            if "heap" in row and isinstance(row["heap"], list):
                if not row["heap"] or any(r["arena"] != r["in_use"] + r["free"] for r in row["heap"]):
                    raise ValueError(f"Invalid allocator sample in {path}")
            if "split" in row:
                top = row["unnamed_top"]
                total = row["split"]["unnamed_large"]
                if (len(top) != min(10, total["count"])
                        or sum(x["rss"] for x in top) > total["rss"]
                        or any(x["rss"] > x["size"] or x["size"] < 65536 for x in top)
                        or top != sorted(top, key=lambda v: (-v["rss"], -v["size"]))):
                    raise ValueError(f"Invalid anonymous VMA list in {path}")
                groups = {k: v["rss"] for k, v in row["split"].items()}
                if groups != row["groups"] or sum(groups.values()) != row["rss"]:
                    raise ValueError(f"Invalid mapping partition in {path}")
                for field in BUDGET["COUNTERS"]:
                    if field not in row and field not in row["rollup"]:
                        raise ValueError(f"Missing {field} in {path}")
                count += 1
            if "wire_bytes" in row and (row["wire_bytes"] != row["reply_bytes"] + row["intervening_bytes"]
                                       or row["full"] + row["deltas"] != row["requests"]
                                       or (row["phase"] == "warm" and row["full"])):
                raise ValueError(f"Invalid response counts in {path}")
    return count


def desktop(path):
    raw = rows(path / "desktop.jsonl")
    scroll, = [r["samples"] for r in raw if r["phase"] == "scrollback"]
    names = [f"{when}-{index}" for index in (0, 5, 11) for when in ("before", "after")]
    if ([r["name"] for r in scroll] != names or any(r["dups"] for r in scroll)
            or [r["entries"] for r in scroll] != [32, 48, 32, 48, 48, 48]):
        raise ValueError(f"Missing scrollback in {path}")
    steps = [r for r in raw if r["phase"].startswith("desktop_")]
    if [r["phase"] for r in steps] != [
            "desktop_usable", *(f"desktop_select_{i}" for i in range(1,13)), "desktop_final"]:
        raise ValueError(f"Missing selection in {path}")


def check_ratio(text, exact, unit):
    if exact is None:
        return text == "—"
    if not text.endswith(unit):
        return False
    number = text[:-1]
    precision = len(number.partition(".")[2])
    return precision >= 3 and abs(Fraction(number) - exact) <= Fraction(1, 2 * 10**precision)


def check_arithmetic(report):
    count = 0
    for line in report.splitlines():
        if not line.startswith("| "):
            continue
        cells = [s.strip() for s in line.strip("|").split("|")]
        if len(cells) != 6 or cells[0] == "Subsystem / metric":
            continue
        name, a, b, pct, ratio, _ = cells
        x, y = [int(c.replace(",", "")) for c in (a, b)]
        percent = Fraction(100 * (x-y), x) if x > 0 and y >= 0 else None
        multiple = Fraction(x, y) if x > 0 and y > 0 else None
        if not check_ratio(pct, percent, "%") or not check_ratio(ratio, multiple, "×"):
            raise ValueError(f"Rounding error in {name}")
        count += 1
    if not count:
        raise ValueError("Missing comparison sections")
    return count


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("samples", type=Path, nargs="+", help="one or more sample directories")
    parser.add_argument("--report", type=Path, help="Markdown from memory-budget.py")
    parser.add_argument("--profile", choices=("fast", "release"), help="require all socket samples for this profile")
    args = parser.parse_args()
    for root in args.samples:
        for file, phase in (("host.log", "views"), ("gpui.log", "after_plot")):
            BUDGET["native"](root / file, phase)
        BUDGET["web_metrics"](root)
        count = check_partitions(root)
        if args.profile:
            BUDGET["server_metrics"](root, args.profile)
            BUDGET["warm_metrics"](root, args.profile)
        if (root / "desktop.jsonl").is_file():
            desktop(root)
        print(f"Verified native and web samples and {count} mapping partitions in {root}")
    if args.report:
        print(f"Verified {check_arithmetic(args.report.read_text())} comparisons")


if __name__ == "__main__":
    main()
