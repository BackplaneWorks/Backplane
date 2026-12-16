#!/usr/bin/env python3
"""Measure complete application frames and fail closed on missing or over-budget rows."""
from decimal import Decimal
from pathlib import Path
import json
import lzma
import re
import subprocess
import sys
import zlib

ROOT = Path(__file__).resolve().parents[1]
FROZEN = dict(cold=30143, idle=166718, active=189195, reads=43924, transfer=217143,
              clients=10028, http=11128, desktop=71055)
DIVERSE = ("cold_diverse", "active_diverse", "reads_diverse", "transfer_warm_edit")


def run(crate, binary, test):
    command = ["../../scripts/cargo-q", "test", "--offline", "--bin", binary,
               test, "--", "--nocapture"]
    replay = subprocess.run(command, cwd=ROOT / "native" / crate, stdout=subprocess.PIPE, text=True)
    if replay.returncode:
        print(replay.stdout, file=sys.stderr)
        replay.check_returncode()
    return replay.stdout


def sums(pairs):
    return tuple(sum(column) for column in zip(*pairs, strict=True))


def read_results(host, gpui):
    for output, test in ((host, "replay_wire_bytes"), (gpui, "view_update_wire_budget")):
        if not re.search(rf"::{test} \.\.\. ok", output) or "test result: FAILED" in output:
            raise ValueError(f"missing passing test {test}")
    cases, framing, activity = {}, {}, {}
    for name in (*FROZEN, *DIVERSE):
        if name == "desktop":
            [(before, after)] = re.findall(r"GPUI requests (\d+) -> (\d+)", gpui)
            [(a, b)] = re.findall(r"GPUI headers (\d+) -> (\d+)", gpui)
            lines = [(120, 0, int(h), int(n)-int(h), int(n))
                     for n, h in [(before, a), (after, b)]]
        else:
            pattern = rf"\b{name}: (\d+) frames (\d+) http (\d+) headers (\d+) payload (\d+) total"
            lines = [tuple(map(int, v)) for v in re.findall(pattern, host)]
        if len(lines) != 2 or any(sum(v[1:4]) != v[4] or v[4] <= 0 for v in lines):
            raise ValueError(f"invalid accounting for {name}")
        if name in ("active", "active_diverse"):
            parts = re.findall(rf"^{name} breakdown \(frames, headers, payload\) (.*)$", host, re.M)
            activity[name] = []
            for raw, (frames, _, headers, payload, _) in zip(parts, lines, strict=True):
                counts = json.loads(raw.replace("(", "[").replace(")", "]"))
                if sums(counts.values()) != (frames, headers, payload):
                    raise ValueError(f"invalid breakdown for {name}")
                activity[name].append(counts)
        cases[name] = tuple(line[-1] for line in lines)
        framing[name] = [" / ".join(map(str, line[:4])) for line in lines]
        if cases[name][0] != FROZEN.get(name, cases[name][0]):
            raise ValueError(f"baseline drift in {name}")
    if tuple(map(int, re.findall(r"^total (\d+)$", host, re.M))) != sums(
            cases[n] for n in FROZEN if n != "desktop"):
        raise ValueError("host totals do not match workloads")
    if re.findall(r"optimized=(false|true)", host) != ["false", "true"]:
        raise ValueError("baseline must precede optimized run")
    for name, patterns in {
        "clients": ("view replies", "JSON requests", "JSON replies"),
        "transfer": ("stage board including RPCs", "stage PNG including RPCs",
                     "board readback", "reconnect and catch-up")
    }.items():
        values = [tuple(map(int, re.findall(rf"{label} (\d+) bytes", host))) for label in patterns]
        if sums(values) != cases[name]:
            raise ValueError(f"invalid sub-totals for {name}")
    return cases, framing, activity


def references():
    frames = json.loads((ROOT / "test/fixtures/delta_frames.json").read_bytes())["frames"]
    if len(frames) != 5:
        raise ValueError("client fixture drift")
    view = b"".join(json.dumps(dict(t="reply", id=i, ok=True, result=f["delta"]),
                              separators=(",", ":"), ensure_ascii=True).encode()
                    for i, f in enumerate(frames))
    files = {"board": (ROOT / "test/files/fixtures/plot/ecc83-pp.kicad_pcb").read_bytes(),
             "PNG": (ROOT / "assets/icon/backplane-512.png").read_bytes(), "views": view}
    return {k: (len(b), len(zlib.compress(b, 9)), len(lzma.compress(b, preset=9)))
            for k, b in files.items()}


def table(title, rows):
    print(f"\n### {title}\n")
    print("| Workload | B₀ | B₁ | Reduction | Factor | 10× |")
    print("| --- | ---: | ---: | ---: | ---: | --- |")
    passed = True
    for name, (before, after), gate in rows:
        if min(before, after) <= 0:
            raise ValueError(f"nonpositive accounting for {name}")
        ok = 10 * after <= before
        passed &= ok or not gate
        status = "pass" if ok else ("MISS" if gate else "below 10× (cold data)" if name in ("transfer","clients") else "below 10×")
        print(f"| {name} | {before} | {after} | {Decimal(100*(before-after))/before:.4f}% "
              f"| {Decimal(before)/after:.4f}× | {status} |")
    return passed


def main(args):
    if len(args) == 2:
        host, gpui = (Path(p).read_text() for p in args)
    elif not args:
        host = run("host", "backplane-hub", "wire_budget")
        gpui = run("gpui", "backplane-gpui", "view_update_wire_budget")
    else:
        raise SystemExit("usage: scripts/wire-budget.py [HOST_LOG GPUI_LOG]")
    cases, framing, activity = read_results(host, gpui)
    peers = sums(cases[n] for n in list(FROZEN)[:5])
    all_rows = sums(cases[n] for n in FROZEN)
    if peers[0] != 647123 or all_rows[0] != 739334:
        raise ValueError("baseline drift")
    gate = table("Table 1 — Frozen replay",
                 [(n, cases[n], n not in ("transfer", "clients")) for n in FROZEN] +
                 [("five peers", peers, True), ("all eight", all_rows, True)])
    print("\n| Workload | B₀ frames / HTTP / WS headers / WS payload | B₁ same units |")
    print("| --- | --- | --- |")
    for n in FROZEN:
        print(f"| {n} | {' | '.join(framing[n])} |")
    ref = references()
    print("\n| Cold input | Original | zlib -9 | LZMA -9 (xz) |")
    print("| --- | ---: | ---: | ---: |")
    for n, ns in ref.items():
        print(f"| {n} | {' | '.join(map(str, ns))} |")
    print("\nReference codecs are empirical comparisons. Neither proves an entropy lower bound.")
    floors = {"transfer": ref["board"][2]+ref["PNG"][2], "clients": ref["views"][2]}
    residual = {n: tuple(x-floors.get(n, 0) for x in cases[n]) for n in FROZEN}
    gate &= table("Table 2 — Residual after equal cold xz reference deductions",
                  [(n, pair, True) for n, pair in residual.items()] +
                  [("total", sums(residual.values()), True)])
    gate &= table("Table 3 — Diverse traffic and warm edit",
                  [(n, cases[n], n == "transfer_warm_edit") for n in DIVERSE])
    print("\nThe first three diverse replays contain new prose. The warm edit has a known base.")
    print("All four use complete frame sizes with no reference deductions.")
    print("\n| Activity | B₀ frames / headers / payload | B₁ same units |")
    print("| --- | --- | --- |")
    for workload, (before, after) in activity.items():
        for k in sorted(before.keys() | after.keys()):
            a, b = (" / ".join(map(str, counts[k])) for counts in (before, after))
            print(f"| {workload} {k} | {a} | {b} |")
    print("\n```text")
    for line in host.splitlines():
        if "optimized=" in line:
            print("Optimized" if "optimized=true" in line else "Baseline")
        if any(s in line for s in ("raw client", "view replies", "stage board", "stage PNG",
                                   "board readback", "reconnect and catch-up", "streaming pass")):
            print(line)
    print("```")
    print(f"\nAggregate headroom {all_rows[0]//10-all_rows[1]} B, peer headroom {peers[0]//10-peers[1]} B")
    return int(not gate)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
