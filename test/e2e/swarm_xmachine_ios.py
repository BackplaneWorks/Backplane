#!/usr/bin/env python3
"""A swarm across two machines, as the iPhone app draws it: two real hubs here (Bench, the swarm's home, and Desk, with two of its members),
the app built from this tree (test/e2e/swarm_xmachine_ios_build.sh) on a simulator of its own on the Mac, signed in to Bench (BACKPLANE_LINK,
the simulator hook) through an ssh forward of Bench's port, and the swarm's board opened by its link (BACKPLANE_OPEN_URL). Pictures of the
board live, just after Desk's hub stops (reconnecting) and a minute later (offline). What the hubs say is checked here; what the phone draws
is in the pictures (the simulator gives no text to read).

usage: . scripts/lib-bptmp.sh; python3 -I test/e2e/swarm_xmachine_ios.py HUB_BINARY OUT_DIR      (work_run {lock: "mac-heavy"})
env: IOS_DIR (the build's folder on the Mac, default bp-xswarm-p2-ios), SIM_NAME (default xswarm-p2), SIM_TYPE (default "iPhone 17")
"""
import importlib.util
import os
import re
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("xa", os.path.join(HERE, "swarm_xmachine_android.py"))
xa = importlib.util.module_from_spec(spec)
spec.loader.exec_module(xa)
say, check, wait_for, OUT = xa.say, xa.check, xa.wait_for, xa.OUT
MAC, DIR = "hs-mac-mini", os.environ.get("IOS_DIR", "bp-xswarm-p2-ios")
SIM_NAME, SIM_TYPE = os.environ.get("SIM_NAME", "xswarm-p2"), os.environ.get("SIM_TYPE", "iPhone 17")
DEV = "export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer; "
APP = f"$HOME/{DIR}/ios/build/dd/Build/Products/Debug-iphonesimulator/Backplane.app"
BUNDLE = "dev.backplane.gpui"


def mac(cmd, timeout=180):
    r = subprocess.run(["ssh", "-o", "BatchMode=yes", MAC, DEV + cmd], capture_output=True, text=True, timeout=timeout)
    return (r.stdout + r.stderr).strip()


def shot(udid, name, what):
    mac(f"xcrun simctl io {udid} screenshot $HOME/{DIR}/shots/ios-{name}.png")
    path = os.path.join(OUT, f"ios-{name}.png")
    subprocess.run(["rsync", "-a", f"{MAC}:{DIR}/shots/ios-{name}.png", path], capture_output=True)
    size = os.path.getsize(path) if os.path.exists(path) else 0
    check(size > 20000, f"iPhone app drawn: ios-{name}.png ({what})", f"{size} bytes")


def main():
    run_dir = tempfile.mkdtemp(prefix="xswarm-ios-", dir=os.environ.get("BP_TMP") or os.path.expanduser("~/.cache/bp-tmp"))
    bench, desk = xa.Machine(run_dir, "Bench"), xa.Machine(run_dir, "Desk")
    fwd, udid = None, ""
    try:
        room = xa.stage(bench, desk)
        # a simulator of this run's own (made once, kept shut between runs)
        udid = mac(f"xcrun simctl list devices | grep -F '{SIM_NAME} (' | head -1 | sed -E 's/.*\\(([0-9A-F-]{{36}})\\).*/\\1/'")
        if len(udid) != 36:
            udid = (re.findall(r"[0-9A-F]{8}(?:-[0-9A-F]{4}){3}-[0-9A-F]{12}", mac(f"xcrun simctl create {SIM_NAME} '{SIM_TYPE}'")) or [""])[-1]
        check(len(udid) == 36, f"a simulator of this run's own ({SIM_NAME})", udid[:200])
        mac(f"mkdir -p $HOME/{DIR}/shots; xcrun simctl boot {udid} 2>/dev/null; xcrun simctl bootstatus {udid} -b >/dev/null 2>&1; xcrun simctl terminate {udid} {BUNDLE} 2>/dev/null; xcrun simctl uninstall {udid} {BUNDLE} 2>/dev/null", 400)
        got = mac(f"xcrun simctl install {udid} {APP} && echo installed", 300)
        check(got.endswith("installed"), "the app built from this tree is installed", got[-300:])
        # (the simulator shares the Mac's network: Bench's port here is forwarded to the same port there, so Bench keeps the address it has)
        fwd = subprocess.Popen(["ssh", "-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes", "-N", "-R", f"127.0.0.1:{bench.port}:127.0.0.1:{bench.port}", MAC])
        time.sleep(3)
        check(fwd.poll() is None, "Bench's port is forwarded to the Mac")
        env = f"SIMCTL_CHILD_BACKPLANE_LINK='http://127.0.0.1:{bench.port}/#token={bench.token}' SIMCTL_CHILD_BACKPLANE_OPEN_URL='backplane://room/{room}'"
        got = mac(f"{env} xcrun simctl launch {udid} {BUNDLE}")
        check(BUNDLE in got, "the app starts, signed in to Bench, the board's link opened", got[-300:])
        time.sleep(25)
        shot(udid, "bench-board", "members on Desk, a claim held by critic@Desk")

        desk.stop()
        got = wait_for(lambda: (lambda s: s if s.get("state") == "reconnecting" else None)(bench.board(room)["room"].get("sync", {})), 40, 0.5)
        check(bool(got), "Bench says it is reconnecting to Desk")
        time.sleep(6)
        shot(udid, "bench-reconnecting", "Desk's hub just stopped")
        got = wait_for(lambda: (lambda s: s if s.get("state") == "offline" else None)(bench.board(room)["room"].get("sync", {})), 100, 2)
        check(bool(got), "after a minute Bench says Desk is offline")
        time.sleep(8)
        shot(udid, "bench-desk-offline", "Desk offline, its claim's holder out of reach")
    finally:
        if udid:
            mac(f"xcrun simctl terminate {udid} {BUNDLE} 2>/dev/null; xcrun simctl shutdown {udid} 2>/dev/null")
        if fwd is not None:
            fwd.terminate()
        bench.stop()
        desk.stop()
    say("FAILED: " + "; ".join(xa.FAILED) if xa.FAILED else "all steps ok")
    sys.exit(1 if xa.FAILED else 0)


if __name__ == "__main__":
    main()
