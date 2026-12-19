"""Measure boat-job lease handoff with real flock and no remote activity.

Run from the repo with . scripts/lib-bptmp.sh && python3 test/boat-transfer.py
The launcher runs outside git, so the first operation after a lease fails
before box lookup. No building, provisioning or connection is involved.
"""
import fcntl
import os
from pathlib import Path
import subprocess
import tempfile
import time

launcher = Path(__file__).resolve().parents[1] / "scripts/boat-job.sh"


def measure(directory, pool, release, wait):
    env = dict(os.environ, BUILD_LOCK_DIR=directory, BP_BOAT_POOL=str(pool),
               TMPDIR=directory, LC_ALL="C", GIT_DIR=str(Path(directory) / "missing"))
    for name in ("BP_BOAT_IDX", "BP_ON_BOAT", "BP_NO_BOAT"):
        env.pop(name, None)
    locks = []
    try:
        for i in range(pool):
            lock = open(Path(directory) / f"boat.{i}", "w")
            locks.append(lock)
            fcntl.flock(lock, fcntl.LOCK_EX)
        start = time.monotonic()
        with subprocess.Popen([launcher, "--wait", str(wait), "--", "false"],
                              cwd=directory, env=env, stderr=subprocess.PIPE,
                              text=True) as job:
            message = job.stderr.readline()
            assert "every Boat box is busy" in message, message
            if release == "cancel":
                job.terminate()
                job.communicate(timeout=2)
                assert job.returncode == 143
                assert not list(Path(directory).glob("boat-job.*"))
                return
            if release is not None:
                time.sleep(0.12)
                locks[release].close()
                start = time.monotonic()
            _, log = job.communicate(timeout=10)
            elapsed = time.monotonic() - start
            if release is None:
                assert job.returncode == 75 and "no Boat box free" in log, log
            else:
                assert job.returncode == 98 and "not a git repository" in log, log
            print(f"pool={pool} release={release} wait={wait} elapsed={elapsed:.3f}s",
                  flush=True)
            return elapsed
    finally:
        for lock in locks:
            lock.close()


with tempfile.TemporaryDirectory(dir=os.environ["BP_TMP"]) as directory:
    single = measure(directory, 1, 0, 8)
    other = measure(directory, 8, 7, 8)
    timeout = measure(directory, 2, None, 1)
    measure(directory, 2, "cancel", 8)
    assert single < 2 and other < 2 and 0.9 <= timeout < 3
