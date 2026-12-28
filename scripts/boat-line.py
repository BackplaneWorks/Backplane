#!/usr/bin/env python3
"""boat-line.py SECS COMMAND...: run COMMAND (the line to a Boat box, scripts/boat-ssh.sh) and give it up when nothing has come from it for SECS.

rsync's own --timeout does not see every dead line: it counts what it writes too, and the buffers of a dead connection go on taking its keep-alives. What
arrives cannot be mistaken: with --timeout the other side sends a keep-alive at least every half of it, so a slow copy is never silent for that long.
Only the time spent waiting for bytes counts, never the whole copy or the time rsync takes to use them. Exit: the command's, or 30, rsync's own "timeout".
"""
import os, select, signal, subprocess, sys, time

secs, parent = float(sys.argv[1]), os.getppid()
p = subprocess.Popen(sys.argv[2:], stdout=subprocess.PIPE, start_new_session=True)

def give_up(code):
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    os._exit(code)

for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGUSR1, signal.SIGUSR2):  # (USR1: how rsync ends its helpers)
    signal.signal(s, lambda n, _f: give_up(128 + n))
fd, last = p.stdout.fileno(), time.monotonic()
while True:
    if not select.select([fd], [], [], min(1, secs / 4))[0]:
        if os.getppid() != parent:  # rsync is gone: so is the reason for this line
            give_up(1)
        if time.monotonic() - last >= secs:
            sys.stderr.write("boat: timeout in data: nothing has come over the line for %g s, given up\n" % secs)
            sys.stderr.flush()
            mark = os.environ.get("BP_BOAT_LINE_MARK")  # for bo_back: rsync's exit code is 30 or 12, whichever it sees first
            if mark:
                with open(mark, "w") as f:
                    f.write("silent\n")
            give_up(30)
        continue
    data = os.read(fd, 1 << 18)
    if not data:
        break
    while data:  # (rsync's end may be non-blocking)
        try:
            data = data[os.write(1, data):]
        except BlockingIOError:
            select.select([], [1], [], 1)
        except BrokenPipeError:
            give_up(1)
    last = time.monotonic()
code = p.wait()
sys.exit(code if code >= 0 else 128 - code)
