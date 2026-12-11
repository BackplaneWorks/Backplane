#!/usr/bin/env python3
"""stallwatch.py CONTAINER DISPLAY OUTDIR: what held the Backplane client's main thread, seen from the host while it happens.

The journey's loop trace (BACKPLANE_GPUI_LOOPTRACE) says only afterwards that a main-loop step took seconds. This watches live, from the
gate host (the container gives no ptrace; /proc and eu-stack run as root here), every 100 ms:
  - the client's main thread (backplane-gpui's pid as `docker top` shows it): its state and syscall. Idle is the event loop's wait
    (calloop: epoll_wait/epoll_pwait). A futex wait is a frame waiting on llvmpipe's threads (back-to-back frames read as seconds of it:
    gate 4, 1.7-7.4 s while no frame took 171 ms) and only logged; a poll (x11rb waiting for an X reply), a read or a run of 1 s or more
    outside the event wait is an episode, and its stacks are taken.
  - the X server: a fresh round trip (`xdotool getmouselocation`) every 250 ms; one over 1 s means every X client waited (a server grab
    or a busy Xvfb), not this client alone.
At an episode's first 1.5 s (at most 4 episodes) it writes the client's stacks, KiCad's and Xvfb's to OUTDIR/stallwatch.txt; every
episode, its kind and its syscall go to OUTDIR/stallwatch.tsv (start epoch ms, ms, kind, detail), which the loop-trace check reads.
Runs as root (sudo -n) for /proc/<pid>/syscall and eu-stack; ends when OUTDIR/stallwatch.stop appears or the container is gone.
eu-stack cannot open the container's files, so a thread's frames come as addresses; the dump keeps the client's r-xp mappings to read
them offline against the archive's binary (not stripped): vaddr = addr - map start + map offset + (the R E LOAD's vaddr - its offset,
`readelf -lW`; 0x1000 on cc2340dcf), then `addr2line -f -C -i -e backplane-gpui VADDR`.
"""
import os, subprocess, sys, threading, time

C, DISP, OUT = sys.argv[1], sys.argv[2], sys.argv[3]
TSV, TXT, STOP = f"{OUT}/stallwatch.tsv", f"{OUT}/stallwatch.txt", f"{OUT}/stallwatch.stop"
IDLE = {"232", "281", "441"}  # epoll_wait, epoll_pwait, epoll_pwait2 (x86_64): calloop's wait
FUTEX = "202"
HOLD_MS, X_MS, MAX_DUMPS = 1000, 1000, 4
now = lambda: int(time.time() * 1000)
lock = threading.Lock()
x_slow = {"since": 0}  # epoch ms an unanswered X round trip started (0: none pending)


def pids(pat):
    try: out = subprocess.run(["docker", "top", C, "-eo", "pid,args"], capture_output=True, text=True, timeout=5).stdout
    except Exception: return []
    return [l.split(None, 1)[0] for l in out.splitlines()[1:] if pat(l)]


def read(p):
    try:
        with open(p) as f: return f.read().strip()
    except Exception: return ""


def log(start, ms, kind, detail):
    with lock, open(TSV, "a") as f: f.write(f"{start}\t{ms}\t{kind}\t{detail}\n")


def stacks(pid, n=90):
    try: return subprocess.run(["timeout", "40", "eu-stack", "-p", pid], capture_output=True, text=True).stdout.splitlines()[:n]
    except Exception as e: return [f"eu-stack: {e}"]


def dump(why, client):
    x = "a fresh X client is answered" if subprocess.run(["timeout", "2", "xdotool", "getmouselocation"], env={**os.environ, "DISPLAY": DISP},
                                                         capture_output=True).returncode == 0 else "a fresh X client is NOT answered in 2 s"
    lines = [f"=== {time.strftime('%H:%M:%S')} ({now()}): {why}; {x}"]
    lines += [f"--- client main thread {client}: {read(f'/proc/{client}/task/{client}/stat').split(') ')[-1][:2]} syscall {read(f'/proc/{client}/task/{client}/syscall')}",
              "kernel: " + " | ".join(read(f"/proc/{client}/task/{client}/stack").splitlines()[:6])]
    lines += stacks(client, 140)
    # eu-stack cannot read the container's files: the mappings let the addresses be read offline (addr2line on the archive's binary)
    lines += ["maps: " + l for l in read(f"/proc/{client}/maps").splitlines() if " r-xp " in l][:60]
    for k in pids(lambda l: "/kicad/" in l and "--embedded" in l)[:2] + pids(lambda l: "Xvfb" in l)[:1]:
        lines.append(f"--- {k} {read(f'/proc/{k}/cmdline').replace(chr(0), ' ')[:140]}: wchan {read(f'/proc/{k}/wchan')}")
        lines += stacks(k, 40)
    with lock, open(TXT, "a") as f: f.write("\n".join(lines) + "\n")


def xprobe():
    while not os.path.exists(STOP):
        t = now(); x_slow["since"] = t
        try: subprocess.run(["timeout", "30", "xdotool", "getmouselocation"], env={**os.environ, "DISPLAY": DISP}, capture_output=True)
        except Exception: pass
        ms = now() - t; x_slow["since"] = 0
        if ms >= X_MS:
            log(t, ms, "x-server", "a fresh X round trip waited (every X client did)")
        time.sleep(0.25)


threading.Thread(target=xprobe, daemon=True).start()
client, since, sc0, dumped, dumps, gone = None, 0, "", False, 0, 0
while not os.path.exists(STOP):
    if client is None or not os.path.exists(f"/proc/{client}"):
        found = pids(lambda l: "backplane-gpui" in l)
        client, since = (found[0] if found else None), 0
        if client is None:
            gone += 1
            if gone > 600 and subprocess.run(["docker", "inspect", C], capture_output=True).returncode != 0: break
            time.sleep(0.5); continue
        gone = 0
    sc = read(f"/proc/{client}/task/{client}/syscall").split(" ", 1)[0]
    t = now()
    if sc in IDLE or sc == "":
        if since and t - since >= HOLD_MS:
            kind = "client-frames" if sc0 == FUTEX and not dumped else "client-main"  # futex only: frames waiting on llvmpipe
            log(since, t - since, kind, f"syscall {sc0}" + ("; X held too" if dumped == "x" else ""))
        since, dumped = 0, False
    else:
        if not since: since, sc0 = t, sc
        if t - since >= HOLD_MS and not dumped and dumps < MAX_DUMPS and not (sc0 == FUTEX and sc == FUTEX):
            xs = x_slow["since"]; dumped = "x" if xs and t - xs >= X_MS else True; dumps += 1
            dump(f"client main thread out of its event wait for {t - since} ms (syscall {sc0} -> {sc})", client)
    time.sleep(0.1)
