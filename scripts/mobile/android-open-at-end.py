#!/usr/bin/env python3
"""Opening a thread on an Android emulator shows its newest message, in every way a thread is opened, and it stays there while the agent writes.
The same checks as the iOS app's OpenAtEndUITests. Needs scripts/mobile/history-rig.sh started with END=1, the debug app installed (it logs how far
from its end each opening is, `bp-end`), and the emulator able to reach the relay.
usage: android-open-at-end.py LINK CTL ROUNDS [ADB...]      LINK the pairing link as the emulator reaches it (10.0.2.2), CTL the relay's control URL"""
import re, subprocess, sys, time, urllib.parse, urllib.request
import xml.etree.ElementTree as ET

link, ctl_url, rounds, adb = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4:] or ["adb"]
PKG = "dev.backplane.mobile.gpui"; ACT = f"{PKG}/dev.backplane.mobile.DataActivity"
MARKS = (500, 1000, 3000, 10000)
WAYS = ("list", "notification", "link", "running", "background", "cold", "slow", "worse", "unread", "turned")
TITLES = {"work1": "Motor board", "work2": "Sensor board", "work3": "Power board", "rest": "Finished board", "news": "Unread board"}


def sh(*a): return subprocess.run([*adb, "shell", *a], capture_output=True).stdout.decode(errors="replace")
def ctl(p): urllib.request.urlopen(ctl_url + p, timeout=15).read()


def ui():
    sh("uiautomator", "dump", "/sdcard/ui.xml"); x = sh("cat", "/sdcard/ui.xml")
    try: return list(ET.fromstring(x[x.index("<?xml"):]).iter("node"))
    except Exception: return []


def tap(text, last=False):
    hits = [n for n in ui() if (n.get("text") or n.get("content-desc") or "") == text]
    if not hits: return False
    l, t, r, b = map(int, re.findall(r"-?\d+", hits[-1 if last else 0].get("bounds")))
    sh("input", "tap", str((l + r) // 2), str((t + b) // 2)); return True


def log(): return [l for l in sh("logcat", "-d", "-s", "bp-end:I").splitlines() if "bp-end" in l and "thread=" in l]
def show(t): sh("am", "start", "-n", ACT, "--es", "thread", t)


def watch(way, t, up):
    """the lines of the last opening of `t`, once it was watched for ten seconds"""
    end = time.time() + 45; got = []
    while time.time() < end:
        time.sleep(1); got = [l for l in log() if f"thread={t} " in l]
        if any("t=10000" in l for l in got): break
    gaps = {int(re.search(r" t=(\d+)", l)[1]): int(re.search(r"gap=(\d+)", l)[1]) for l in got}
    first, worst = (int(re.search(k + r"=(-?\d+)", got[-1])[1]) if got else -1 for k in ("first", "worst"))
    o = dict(way=way, thread=t, up=up, gaps=gaps, first=first, worst=worst); opened.append(o)
    print(f"OPEN {len(opened)} {way} {t} up={up} " + " ".join(f"{m / 1000:g}s={gaps.get(m, '-')}" for m in MARKS) + f" first={first} worst={worst}", flush=True)


# it clears the app's data first: an emulator only, never somebody's phone
serial = subprocess.run([*adb, "get-serialno"], capture_output=True, text=True).stdout.strip()
if not serial.startswith("emulator-") or "1" not in (sh("getprop", "ro.kernel.qemu").strip(), sh("getprop", "ro.boot.qemu").strip()):
    sys.exit(f"not an emulator: {serial or 'no device'}; nothing was changed")
sh("pm", "clear", PKG); sh("pm", "grant", PKG, "android.permission.POST_NOTIFICATIONS"); ctl("net/0/0")
sh("am", "start", "-n", ACT, "-d", "'bpgpui://pair?url=" + urllib.parse.quote(link, safe="") + "'")
for _ in range(20):   # a busy emulator takes its time to ask
    time.sleep(2)
    if tap("Pair", last=True): break
sh("logcat", "-c"); show("work1")
for _ in range(20):
    time.sleep(2)
    if log(): break
else: sys.exit("the app did not pair, or opens no thread")
opened, left = [], set()
for r in range(rounds):
    for i, way in enumerate(WAYS):
        t = "news" if way == "unread" else ("work1", "work2", "work3", "rest")[(r + i) % (3 if way == "running" else 4)]
        other = "work2" if t == "work1" else "work1"
        if way == "background": show(t); time.sleep(3); sh("input", "keyevent", "KEYCODE_HOME"); time.sleep(3)
        elif way == "list": show(other); time.sleep(1); sh("input", "keyevent", "KEYCODE_BACK"); time.sleep(1)
        else: show(other); time.sleep(1)
        if way == "slow": ctl("net/20000/60")
        if way == "worse": ctl("net/1500/400")
        sh("logcat", "-c")
        if way == "list":
            for _ in range(5):   # the row, once the list is the page on screen (an idle thread may be folded away in it)
                if tap(TITLES[t]): time.sleep(2)
                if any(f"thread={t} " in l for l in log()): break
            else: way = "notification"; show(t)
        elif way == "link": sh("am", "start", "-n", ACT, "--es", "link", f"backplane://thread/{t}")
        elif way == "cold": show(t); time.sleep(2); sh("input", "keyevent", "KEYCODE_HOME"); time.sleep(1); sh("am", "force-stop", PKG); sh("logcat", "-c"); sh("am", "start", "-n", ACT)
        else: show(t)
        if way == "turned": time.sleep(0.25); sh("wm", "size", "1600x1800")
        watch(way, t, t in left); left.discard(t)
        ctl("net/0/0")
        if way == "turned": sh("wm", "size", "reset"); time.sleep(1)
        if (r + i) % 2 == 0:
            for _ in range(3): sh("input", "swipe", "540", "700", "540", "1500", "250")
            left.add(t); time.sleep(0.5)
bad = [o for o in opened if any(o["gaps"].get(m, 9999) > 8 for m in MARKS)]
for m in MARKS:
    g = [o["gaps"][m] for o in opened if m in o["gaps"]]
    print(f"RESULT {m / 1000:g}s: {sum(x <= 8 for x in g)} of {len(opened)} at the end, furthest {max(g, default=0)} px")
print(f"RESULT left while reading further up: {sum(o['up'] for o in opened)}, of them not at the end: {sum(o['up'] for o in bad)}")
for o in bad: print("FAIL", o)
sys.exit(bool(bad))
