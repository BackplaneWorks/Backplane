#!/usr/bin/env python3
"""Compare matched workloads. All pass/fail decisions use integer bytes."""
import argparse
import json
from pathlib import Path
import re
from statistics import median
import sys

# Linux x86-64, Rust 1.100 and Bun 1.4.4. Keep the measured inputs for
# the offline gate from d4da348814. Pass --baseline for a fresh comparison.
REFERENCE = {
    "hub": {"retained": 281875426, "peak": 283607992, "requested": 1652471719,
            "rss": 513658880, "anon": 368783360, "remaining live": 580381,
            "size of Thread": 232, "size of Row": 184, "size of Ent": 8,
            "size of CachedMergedThread": 32, "size of SentBody": 232, "size of Value": 72},
    "gpui": {"retained": 32276383, "peak": 32289321, "requested": 78383480,
             "size of Value": 72, "size of Bases": 152, "size of Chunk": 184},
    "web": {"web retained": 16263266, "web bytes": 14625402, "normal retained": 697349,
            "warm retained": 662385, "mixed retained": 5410455, "images retained": 8089409,
            "cold minus warm retained": 34964},
}
COUNTERS = ("rss", "pss", "anon", "private_dirty", "pss_anon", "pss_file",
            "rss_anon", "rss_file", "rss_shmem", "vm_hwm")


def native(path, end):
    samples, sizes, times = {}, {}, {}
    text = path.read_text()
    if "test result: ok. 1 passed;" not in text:
        raise ValueError(f"Missing successful workload in {path}")
    for line in text.splitlines():
        fields = {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", line)}
        if line.startswith("MEM "):
            phase = line.split()[1]
            if phase in samples:
                raise ValueError(f"Repeated phase {phase} in {path}")
            samples[phase] = fields
        elif line.startswith("SIZES ") or "memory_bench::workspace ... SIZES " in line:
            sizes = fields
        elif line.startswith(("VIEWS ", "ABA ", "PLOT ")):
            times.update(fields)
    if not sizes or samples["idle"]["retained"] or not samples[end]["retained"]:
        raise ValueError(f"Incomplete allocator samples in {path}")
    if end == "views":
        if times.get("deltas") != 60 or samples["drained"]["retained"] != samples[end]["retained"]:
            raise ValueError(f"Expected 60 deltas and a stable heap in {path}")
        if samples["trimmed"]["retained"] != samples[end]["retained"]:
            raise ValueError(f"Live heap changed across trim in {path}")
    elif (times.get("hits"), times.get("offered")) != (14, 14):
        raise ValueError(f"Missing GPUI warm deltas in {path}")
    return samples, sizes, times


def server_metrics(root, profile):
    path = root / f"server-{profile}.jsonl"
    data = [json.loads(line) for line in path.read_text().splitlines()]
    samples = [s for s in data if "split" in s]
    if [s["phase"] for s in samples] != ["listener_ready", "booted_ready", "views", "views_after_5s", "views_after_25s"]:
        raise ValueError(f"Missing or repeated socket checkpoint in {path}")
    if [s["deltas"] for s in data if "scenario" in s] != [60]:
        raise ValueError(f"Expected 60 socket deltas in {path}")
    out = {}
    for row in samples:
        if row["rss"] != sum(row["groups"].values()) or row["rss"] <= 0:
            raise ValueError(f"Invalid mapping census in {path}")
        for key in COUNTERS:
            out[f"{row['phase']} {key}"] = (row if key in row else row["rollup"])[key]
        out[f"{row['phase']} heap + unnamed + stack"] = sum(
            n for k, n in row["groups"].items() if k in ("stack", "heap") or k.startswith("unnamed_"))
    for name in ("executable_r-xp", "executable_r--p", "executable_rw-p", "heap",
                 "unnamed_large", "unnamed_small", "unnamed_other", "stack", "other_lib"):
        for key in ("rss", "pss", "private_dirty"):
            out[f"settled {name} {key}"] = samples[-1]["split"][name][key]
    path = root / f"stress-{profile}.jsonl"
    stress = [json.loads(line) for line in path.read_text().splitlines()]
    for clients in (4, 5, 8):
        for scenario in ("aba", "round_robin", "rev_minus_two"):
            warm, = [s for s in stress if s.get("scenario") == scenario
                     and s["clients"] == clients and s["phase"] == "warm"]
            if warm["deltas"] != warm["requests"] or warm["requests"] != clients*16 or warm["full"]:
                raise ValueError(f"Unexpected warm fallback in {path}: {warm}")
    path = root / f"verify-{profile}.jsonl"
    checks = [json.loads(line) for line in path.read_text().splitlines()]
    if [r for r in checks if "scenario" in r] != [
            dict(scenario="whole", verified=8), dict(scenario="round_robin", verified=16),
            dict(scenario="aba", verified=16), dict(scenario="rev_minus_two", verified=15),
            dict(scenario="expired", full=1)]:
        raise ValueError(f"Incomplete delta replay in {path}")
    return out


def heap_metrics(samples, sizes, timings, end):
    out = {key: samples[end][key] for key in ("retained", "peak", "requested", *COUNTERS, "elapsed_us")}
    out.update(timings)
    out.update({f"size of {k}": v for k, v in sizes.items()})
    for phase, row in samples.items():
        if phase not in ("idle", end, "without_usage", "without_hot_windows", "without_scratch"):
            out[f"at {phase}"] = row["retained"]
    def delta(name, a, b):
        out[name] = samples[a]["retained"] - samples[b]["retained"]
    if end == "views":
        delta("policy increment", "policy", "index")
        delta("merged increment", "with_merge", "without_merge")
        delta("page scan increment", "pages", "without_merge")
        delta("view churn increment", "views", "pages")
        for key in COUNTERS:
            out[f"trimmed {key}"] = samples["trimmed"][key]
        delta("connections released", "views", "disconnected")
        before = "disconnected"
        for name in ("timeline", "processed", "markdown", "windows", "hydrated_ppage", "sidebar",
                     "core", "invariant", "rooms", "chats", "join", "merged", "reg", "settings",
                     "rows", "attachments", "log_index", "entries", "threads", "sum", "pebble", "policy", "model"):
            if name == "rows":
                # The usage cache is measured separately on the candidate.
                # Keep the signed net change through the replay for both.
                delta("changes through reload", "without_settings", "reloaded")
                before = "reloaded"
            after = "without_" + name
            delta(name + " released", before, after)
            before = after
        out["remaining live"] = samples[before]["retained"]
        # Subtotals of the windows release, not additional retained bytes.
        for name, first, last in (("hot windows", "without_markdown", "without_hot_windows"),
                                  ("codec scratch", "without_hot_windows", "without_scratch")):
            if last in samples:
                delta(name, first, last)
            else:
                out[name] = 0
    else:
        out["through plot peak"] = out["peak"]
        out["peak"] = max(row["peak"] for row in samples.values())
        out["extended requested"] = samples["alternating"]["requested"]
        out["extended elapsed_us"] = samples["alternating"]["elapsed_us"]
        delta("thread snapshots released", "after_plot", "without_threads")
        delta("delta bases released", "without_threads", "without_bases")
        delta("visible view released", "without_bases", "plot_only")
        for key in ("elapsed_us", "requested"):
            out[f"alternating and plot return {key}"] = samples["alternating"][key] - samples["plot_only"][key]
    return out


def web_metrics(root):
    out = {}
    for mode in ("web", "normal", "warm", "mixed", "images"):
        w = json.loads((root / ("web.log" if mode == "web" else mode + ".json")).read_text())
        if w["after"]["heap"] - w["before"]["heap"] != w["retained"]:
            raise ValueError(f"Inconsistent web heap in {root}")
        if mode in ("normal", "warm", "mixed") and w["count"] < 5:
            raise ValueError(f"Fewer than four cold pages plus active in {root}")
        if mode != "web":
            expected = {"normal": 19, "warm": 19, "mixed": 25, "images": 224}[mode]
            if w["hits"] != expected or w["probes"] != expected or w["count"] < 2:
                raise ValueError(f"Missing warm {mode} hits in {root}")
        if mode == "warm":
            if w["count"] < 5 or w["times"]["get"]["n"] != 1000:
                raise ValueError("Incomplete normal cache probe")
        for key in ("retained", "bytes", "count"):
            out[f"{mode} {key}"] = w[key]
        out[f"{mode} rss"] = w["after"]["rss"]
    out["cold minus warm retained"] = out["normal retained"] - out["warm retained"]
    return out


def check(category, label, value, limit, unit=" B"):
    passed = 0 <= value <= limit
    print(f"{'PASS' if passed else 'FAIL'} [{category}] {label} {value}{unit}, limit {limit}{unit}",
          file=sys.stderr)
    return not passed


def table(label, proof, a, b, limits):
    if a.keys() != b.keys():
        raise ValueError(f"Unmatched metrics in {label}: {a.keys() ^ b.keys()}")
    print(f"\n### {label}\n")
    print("| Subsystem / metric | M0 | M1 | Reduction | Factor | Proof |")
    print("|---|---:|---:|---:|---:|---|")
    for key, x in a.items():
        y = b[key]
        pct = f"{100*(x-y)/x:.3f}%" if x > 0 and y >= 0 else "—"
        if pct in ("-0.000%", "0.000%") and x != y:
            pct = f"{100*(x-y)/x:.6f}%"
        ratio = f"{x/y:.3f}×" if x > 0 and y > 0 else "—"
        print(f"| {label} {key} | {x:,} | {y:,} | {pct} | {ratio} | {proof} |")
    failed = False
    for key, limit in limits.items():
        if b[key] <= 0:
            raise ValueError(f"Non-positive sample for {label} {key}")
        category = "heap"
        if label == "Bun web":
            category = "web"
        elif key.split()[-1] == "rss":
            category = "total-rss"
            failed |= check(category, f"{label} {key} (50 MiB)", b[key], 50 << 20)
        elif key.endswith(("anon", "private_dirty", "stack")):
            category = "anon-rss"
        failed |= check(category, f"{label} {key}", b[key], limit)
    return failed


def warm_metrics(root, profile):
    """Use one process per repetition. Compare medians of within-run statistics."""
    runs = []
    for suffix in ("", "2", "3"):
        file = root / f"stress{suffix}-{profile}.jsonl"
        data = [json.loads(line) for line in file.read_text().splitlines()]
        samples = {}
        for count in (4, 5, 8):
            for scenario in ("aba", "round_robin", "rev_minus_two"):
                r, = [r for r in data if r.get("clients") == count and r.get("scenario") == scenario
                      and r["phase"] == "warm"]
                if r["full"] or r["requests"] != count * 16 or r["deltas"] != r["requests"]:
                    raise ValueError(f"Warm fallback in {file}")
                for field in ("p50_us", "p95_us", "wire_bytes", "rchar", "syscr", "read_bytes"):
                    samples[f"{count} {scenario} {field}"] = (r if field in r else r["io"])[field]
        runs.append(samples)
    return {key: median(run[key] for run in runs) for key in runs[0]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path, help="directory of fresh benchmark samples")
    parser.add_argument("--baseline", type=Path, help="compare all metrics against another sample directory")
    parser.add_argument("--heap-only", action="store_true")
    parser.add_argument("--server", action="store_true")
    parser.add_argument("--profile", choices=("fast", "release"), default="fast")
    args = parser.parse_args()
    if args.server and args.heap_only:
        parser.error("--server requires RSS gates")
    if args.server and not args.baseline:
        parser.error("--server requires --baseline with matched socket measurements")
    roots = (args.baseline, args.candidate)

    def pair(name, measure):
        if args.baseline:
            return measure(args.baseline), measure(args.candidate)
        reference = REFERENCE[name]
        sample = measure(args.candidate)
        return reference, {key: sample[key] for key in reference}

    failed = False
    sums = [{"native live": 0, "native requested": 0} for _ in roots]
    for name, file, end in (("hub", "host.log", "views"), ("gpui", "gpui.log", "after_plot")):
        a, b = pair(name, lambda root: heap_metrics(*native(root / file, end), end))
        limits = {"retained": min(12_000_000 if name == "hub" else 18 << 20, a["retained"]//10),
                  "peak": a["peak"]//10}
        limits.update({k: v for k, v in a.items() if k.startswith("size of ")})
        if name == "hub":
            limits["size of SentBody"] = min(232, limits["size of SentBody"])
            limits["remaining live"] = 500000
            limits["requested"] = a["requested"]
            if not args.heap_only:
                limits["rss"] = a["rss"]//10
                limits["anon"] = a["anon"]//10
        failed |= table(f"debug backplane-{name} test", file, a, b, limits)
        for total, row in zip(sums, (a, b)):
            total["native live"] += row["retained"]
            total["native requested"] += row["requested"]
    table("debug hub + GPUI tests", "host.log and gpui.log", *sums, {})
    a, b = pair("web", web_metrics)
    limits = {key: a[key]//10 for key in ("web retained", "web bytes", "warm retained",
                                         "mixed retained", "images retained")}
    print(f'INFO [web] normal cold retained {b["normal retained"]} B, reference {a["normal retained"]} B, '
          f'cold minus warm {b["cold minus warm retained"]} B (includes VM effects)', file=sys.stderr)
    failed |= table("Bun web", "web.log and mode JSON", a, b, limits)
    for total, row in zip(sums, (a, b)):
        total["synthetic retained sum"] = total["native live"] + row["mixed retained"]
    table("debug hub + GPUI tests + Bun mixed", "host.log, gpui.log and mixed.json",
          *[{"retained sum": t["synthetic retained sum"]} for t in sums], {})
    if args.server:
        a, b = (server_metrics(root, args.profile) for root in roots)
        limits = {}
        for phase in ("views", "views_after_25s"):
            key = phase+" rss"
            limits[key] = a[key]//10
            for metric in ("rss_anon", "private_dirty", "heap + unnamed + stack"):
                key = f"{phase} {metric}"
                limits[key] = a[key]//10
        failed |= table(f"{args.profile} backplane-hub", f"server-{args.profile}.jsonl", a, b, limits)
        timings = [[], []]
        for suffix in ("", "2", "3"):
            for i, root in enumerate(roots):
                f = root / f"server{suffix}-{args.profile}.jsonl"
                data = [json.loads(line) for line in f.read_text().splitlines()]
                if i == 1 and not any(r.get("trim") for r in data):
                    raise ValueError(f"No evidence of idle trim in {f}")
                sample, = [r for r in data if r.get("phase") == "views_after_25s"]
                timing, = [r for r in data if r.get("scenario") == "sequential"]
                timings[i].append(timing)
                stress = root / f"stress{suffix}-{args.profile}.jsonl"
                pressure = [r for r in map(json.loads, stress.read_text().splitlines()) if "split" in r]
                if len(pressure) != 12 or pressure[-1]["phase"] != "after_disconnect_5s":
                    raise ValueError(f"Missing stress mapping in {stress}")
                high = max(r["rss_anon"] for r in pressure)
                if i == 0:
                    ref = sample
                    reference_high = high
                else:
                    prefix = f"{args.profile} backplane-hub settled run {suffix or '1'}"
                    stress_label = f"{args.profile} backplane-hub largest stress sample run {suffix or '1'}"
                    failed |= check("anon-rss", stress_label, high, reference_high // 10)
                    if args.profile == "release":
                        failed |= check("anon-rss", stress_label + " (45 MB)", high, 45_000_000)
                    failed |= check("anon-rss", prefix, sample["rss_anon"], ref["rss_anon"] // 10)
                    if args.profile == "release":
                        failed |= check("anon-rss", prefix + " (30 MB)", sample["rss_anon"], 30_000_000)
                    failed |= check("total-rss", prefix + " (50 MiB)", sample["rss"], 50 << 20)
                    failed |= check("total-rss", prefix + " (10x)", sample["rss"], ref["rss"] // 10)
        for key in ("p50_us", "p95_us"):
            x, y = (median(t[key] for t in run) for run in timings)
            failed |= check("latency", f"{args.profile} backplane-hub sequential {key}", y, x, " µs")
        a, b = (warm_metrics(root, args.profile) for root in roots)
        label = f"{args.profile} backplane-hub warm"
        table(label, f"stress*{args.profile}.jsonl", a, b, {})
        for key, value in b.items():
            # Report even small regressions. No fitted noise allowance.
            field = key.split()[-1]
            category = "latency" if field.endswith("_us") else "wire" if field == "wire_bytes" else "io"
            unit = " µs" if category == "latency" else "" if field == "syscr" else " B"
            failed |= check(category, f"{label} {key}", value, a[key], unit)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
