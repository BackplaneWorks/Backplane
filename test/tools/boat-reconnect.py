#!/usr/bin/env python3
"""Run the real Boat runner against a local NDJSON replay fixture, without a box."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def serve():
    assert sys.argv[1:5] == ["--no-update", "exec", "fixture", "--json"]
    if sys.argv[5] == "--detach":
        print('{"pid":123}')
        return
    assert sys.argv[5:] == ["--attach", "123"]
    count = Path("attempts")
    n = len(count.read_bytes()) if count.exists() else 0
    with count.open("ab") as stream:
        stream.write(b".")
    if n > 55:
        # Make the regression finite: an endless reattach would reach here.
        print('{"type":"exit","exitCode":0}')
        return
    for name, data in (("stdout", "✓"), ("stderr", "warning")):
        print(json.dumps({"type": name, "data": data}))
    if n and os.environ["SCENARIO"] == "recover":
        print('{"type":"stdout","data":" done"}')
        print('{"type":"exit","exitCode":101}')


def check(scenario):
    runner = Path(__file__).resolve().parents[2] / "scripts/boat-run.py"
    with tempfile.TemporaryDirectory(dir=os.environ["BP_TMP"]) as d:
        Path(d, "boat").symlink_to(Path(__file__).resolve())
        env = dict(os.environ, PATH=d + os.pathsep + os.environ["PATH"], SCENARIO=scenario)
        args = [sys.executable, "-I"]
        if scenario == "stalled":
            # Only accelerate the exhaustion test. Record its requested delays.
            args += ["-c", """
import runpy, sys, time
sys.argv.pop(0)
def record(seconds):
    with open("delays", "a") as log:
        print(seconds, file=log)
time.sleep = record
runpy.run_path(sys.argv[0], run_name="__main__")
"""]
        start = time.monotonic()
        result = subprocess.run([*args, runner, "fixture", "false"], cwd=d,
                                env=env, capture_output=True, timeout=15)
        elapsed = time.monotonic() - start
        attempts = Path(d, "attempts").stat().st_size
        if scenario == "recover":
            print(f"one interruption: {elapsed:.3f}s, {attempts} attaches", flush=True)
            assert attempts == 2 and result.returncode == 101, result
            assert result.stdout == "✓ done".encode() and result.stderr == b"warning"
        else:
            delays = list(map(float, Path(d, "delays").read_text().split()))
            print(f"stalled replay: {attempts} attaches, {sum(delays):.2f}s scheduled")
            assert result.returncode == 97 and 120 <= sum(delays) < 125, result
            assert result.stdout == "✓".encode() and result.stderr.count(b"warning") == 1


if Path(sys.argv[0]).name == "boat":
    serve()
else:
    check("recover")
    check("stalled")
