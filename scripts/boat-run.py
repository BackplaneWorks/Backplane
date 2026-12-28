#!/usr/bin/env python3
"""boat-run.py SANDBOX COMMAND...: run COMMAND on a Boat sandbox like a local command.

Its stdout and stderr go to ours (separately, as they were written), its exit code is ours. The command runs detached on the sandbox and this process
attaches to it, so a dropped connection re-attaches and carries on from the byte it had printed instead of losing the run. A signal here (^C, a stopped
build) kills the remote command and everything it started. A transport that stays down is exit code 97 (an infrastructure failure, never a test result).
So is a box that was switched off: Boat then leaves the attach open and silent for good, so after a minute without a word (BP_BOAT_QUIET) Boat is asked
for the box's state. Only its plain word, twice, that the box is off or gone ends the run; a silent build on a running box is left alone.
Used by scripts/lib-boat.sh; the sandbox is already prepared there.
"""
import json, os, select, signal, subprocess, sys, time

box, cmd = sys.argv[1], sys.argv[2:]
pid = None
done = False
QUIET = float(os.environ.get("BP_BOAT_QUIET") or 60)

def boat(*a):
    return subprocess.run(["boat", "--no-update", "exec", box, *a], capture_output=True, text=True)

def stop(sig, _frame):
    if pid is not None and not done:
        boat("--kill", str(pid))
    sys.exit(128 + sig)

def box_off():
    """The state that says nothing runs on the box any more, or None: it is on, or Boat gave no answer (which says nothing about the box)."""
    try:
        r = subprocess.run(["boat", "--no-update", "info", box, "--json"], capture_output=True, text=True, timeout=30)
        j = json.loads(r.stdout.strip() or r.stderr)
        state = "gone" if j.get("code") == "not_found" else j["sandbox"]["state"]
    except Exception:
        return None
    return state if state in ("stopped", "archived", "error", "deleting", "deleted", "gone") else None

def lines(p):
    """The attach's output line by line; exit code 97 when it is silent because the box is off."""
    fd, buf, off, wait = p.stdout.fileno(), b"", False, QUIET
    while True:
        if not select.select([fd], [], [], wait)[0]:
            state = box_off()
            if state and off:
                p.kill()
                sys.stderr.write("boat-run: %s is %s: the command on it is lost\n" % (box, state))
                sys.exit(97)
            off, wait = bool(state), QUIET / 6 if state else QUIET
            continue
        off, wait = False, QUIET
        data = os.read(fd, 65536)
        *whole, buf = (buf + data).split(b"\n")
        yield from whole
        if not data:
            yield buf
            return

for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
    signal.signal(s, stop)

for attempt in range(5):
    r = boat("--json", "--detach", " ".join(cmd))
    try:
        pid = json.loads(r.stdout)["pid"]
        break
    except Exception:
        time.sleep(2)
else:
    sys.stderr.write("boat-run: could not start the command on %s\n" % box)
    sys.exit(97)

out = {"stdout": 0, "stderr": 0}  # bytes already written, per stream
# Recover quickly from one dropped attach. Keep the existing two minutes
# of retry delays for a sustained outage (3 seconds of backoff, then 117).
delays = (0.2, 0.4, 0.8, 1.6) + (3,) * 39
fails = 0
while True:
    p = subprocess.Popen(["boat", "--no-update", "exec", box, "--json", "--attach", str(pid)], stdout=subprocess.PIPE)
    seen = {"stdout": 0, "stderr": 0}
    for line in lines(p):
        try:
            j = json.loads(line)
        except ValueError:
            continue
        t = j.get("type")
        if t in ("stdout", "stderr"):
            data = j["data"].encode()
            end = seen[t] + len(data)
            skip = max(0, out[t] - seen[t])  # a re-attach replays from the start: drop what was printed
            if skip < len(data):
                fd = sys.stdout.buffer if t == "stdout" else sys.stderr.buffer
                fd.write(data[skip:]); fd.flush()
                out[t] += len(data) - skip
                # Replayed bytes alone are not progress. Otherwise a transport
                # repeatedly dropping after the same prefix retries forever.
                fails = 0
            seen[t] = end
        elif t == "exit":
            done = True
            code = j.get("exitCode")
            sys.exit(code if code is not None else 128 + (j.get("signal") or 1))
    p.wait()
    if fails >= len(delays):
        sys.stderr.write("boat-run: lost the connection to %s\n" % box)
        sys.exit(97)
    time.sleep(delays[fails])
    fails += 1
