"""Check GPUI's streamed Windows Studio image and a real Top control click."""
import subprocess
from collections import deque
from pathlib import Path
import sys
import time


def evidence(log):
    hero = clicked = False
    last = "waiting for first GPUI frame"
    for line in log.splitlines():
        if '\"id\":\"studio:top\"' in line and '\"dispatched\":true' in line:
            clicked = True
        if not line.startswith("GPUI Studio frame "):
            continue
        last = line
        fields = line.split()
        if len(fields) != 9 or min(int(fields[4]), int(fields[5])) < 100:
            continue
        if fields[-1] == "hero":
            hero = True
        if hero and clicked and fields[-1] == "top" and fields[-3] == "32":
            return True, line
    return False, f"{last} hero={hero} top clicked={clicked}"


def verify(port, directory):
    # Give GPUI a direct stderr handle. PowerShell's Start-Process redirect
    # can buffer diagnostic output until after the client has exited.
    exe = Path(__file__).with_name("backplane-gpui.exe")
    command = [exe, "--url", f"http://127.0.0.1:{port}",
               "--token-file", directory / "hub" / "token",
               "--script", directory / "script.json", "--exit-after", "360"]
    log = directory / "client.log"
    events = deque(maxlen=32)
    last = deque(maxlen=3)
    with log.open("wb", buffering=0) as output, subprocess.Popen(command, stderr=output) as app:
        try:
            deadline = time.monotonic() + 330
            with log.open(encoding="utf-8", errors="replace") as lines:
                pending = ""
                while time.monotonic() < deadline:
                    time.sleep(1)
                    for chunk in lines:
                        pending += chunk
                        if not pending.endswith("\n"):
                            continue
                        line, pending = pending.strip(), ""
                        if line.startswith("GPUI Studio frame ") or '"id":"studio:top"' in line:
                            events.append(line[:500])
                        if any(k in line for k in ("first_frame", "rail:3D", "sexcrandr.pane",
                                                   "panicked", '"event":"pointer"', "disconnect")):
                            last.append(line[:150])
                    ok, detail = evidence("\n".join(events))
                    if ok:
                        print("Dock verified", detail)
                        return
                    if app.poll() is not None:
                        break
            raise SystemExit(f"{detail}, exit={app.poll()}, bytes={log.stat().st_size}, {' '.join(last)}")
        finally:
            if app.poll() is None:
                app.kill()


if __name__ == "__main__":
    verify(int(sys.argv[1]), Path(sys.argv[2]))
