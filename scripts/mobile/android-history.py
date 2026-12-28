#!/usr/bin/env python3
"""Scrolling up a conversation on an Android emulator: older pages come by themselves, what is being read stays put, and there is no button to press.
The same checks as the iOS app's HistoryUITests. Needs scripts/mobile/history-rig.sh, the debug app installed, and the emulator able to reach the relay.
usage: android-history.py LINK CTL SHOTS [ADB...]      LINK the pairing link as the emulator reaches it (10.0.2.2), CTL the relay's control URL"""
import re, subprocess, sys, time, urllib.parse, urllib.request
import xml.etree.ElementTree as ET

link, ctl_url, shots, adb = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:] or ["adb"]
PKG = "dev.backplane.mobile.gpui"
bad = 0


def sh(*a, raw=False):
    out = subprocess.run([*adb, "shell", *a], capture_output=True).stdout
    return out if raw else out.decode(errors="replace")


def ctl(p):
    for left in (2, 1, 0):   # over an ssh tunnel to a busy machine
        try: return urllib.request.urlopen(ctl_url + p, timeout=15).read().decode()
        except OSError:
            if not left: raise


def pages(t): return [l for l in ctl("pages").splitlines() if l.startswith(t + " ")]


def ui():
    for _ in range(5):
        sh("uiautomator", "dump", "/sdcard/ui.xml"); x = sh("cat", "/sdcard/ui.xml")
        try: return [n for n in ET.fromstring(x[x.index("<?xml"):]).iter("node")]
        except Exception: time.sleep(0.5)
    return []


def box(n): return list(map(int, re.findall(r"-?\d+", n.get("bounds"))))
def steps():
    """{n: top of "Step n" on screen}"""
    out = {}
    for n in ui():
        m = re.match(r"Step (\d+) ", (n.get("text") or n.get("content-desc") or "") + " ")
        if m: out.setdefault(int(m[1]), box(n)[1])
    return out


def node(text): return next((n for n in ui() if text in (n.get("text") or "") or text in (n.get("content-desc") or "")), None)
def has(text): return node(text) is not None   # (an element with no children is false)
def drag(a, b, ms=700): sh("input", "swipe", "540", str(a), "540", str(b), str(ms)); time.sleep(0.5)
def fling(): sh("input", "swipe", "540", "700", "540", "1500", "70"); time.sleep(0.25)
def shot(name): open(f"{shots}/android-{name}.png", "wb").write(subprocess.run([*adb, "exec-out", "screencap", "-p"], capture_output=True).stdout)


def check(ok, what):
    global bad
    print(("ok   " if ok else "FAIL ") + what, flush=True); bad += not ok


def wait(f, s=12):
    end = time.time() + s
    while time.time() < end:
        if f(): return True
        time.sleep(0.4)
    return False


def start(t, last):
    ctl("mode/"); sh("am", "force-stop", PKG); ctl("clear")
    sh("am", "start", "-n", f"{PKG}/dev.backplane.mobile.DataActivity", "--es", "thread", t)
    check(wait(lambda: last in steps(), 25), f"{t} opened at its end"); time.sleep(2)


# it clears the app's data first: an emulator only, never somebody's phone
serial = subprocess.run([*adb, "get-serialno"], capture_output=True, text=True).stdout.strip()
if not serial.startswith("emulator-") or "1" not in (sh("getprop", "ro.kernel.qemu").strip(), sh("getprop", "ro.boot.qemu").strip()):
    sys.exit(f"not an emulator: {serial or 'no device'}; nothing was changed")
sh("pm", "clear", PKG); sh("pm", "grant", PKG, "android.permission.POST_NOTIFICATIONS")
sh("am", "start", "-n", f"{PKG}/dev.backplane.mobile.DataActivity", "-d", "'bpgpui://pair?url=" + urllib.parse.quote(link, safe="") + "'"); time.sleep(5)
pair = [n for n in ui() if n.get("text") == "Pair"]
if pair: l, t, r, b = box(pair[-1]); sh("input", "tap", str((l + r) // 2), str((t + b) // 2)); time.sleep(5)

start("short", 46)
check(pages("short") == [] and not has("load earlier"), "short: opens with one page and no button"); shot("short-open")
for _ in range(20):
    drag(700, 1500)
    if 1 in steps(): break
check(1 in steps(), "short: drags reach the beginning"); check(len(pages("short")) == 1, f"short: one request ({len(pages('short'))})"); shot("short-up")

start("long", 400); ctl("mode/hold")
for _ in range(40):
    if pages("long"): break
    drag(700, 1300, 1200)
a = steps(); n0 = len(pages("long")); shot("long-before")
ctl("mode/tail"); time.sleep(4); b = steps(); shot("long-after")   # with new replies coming in below at the same time
both = sorted(set(a) & set(b))
check(n0 == 1 and min(a) > 369, f"long: asked for ahead of the top (at step {min(a)}, the first held is 369)")
check(len(both) >= 2 and all(abs(a[k] - b[k]) <= 1 for k in both), f"long: the page landed, replies with it, and nothing moved ({[(k, a[k], b[k]) for k in both]})")
check(len(pages("long")) <= 2, f"long: at rest it does not pull the history ({len(pages('long'))})")
for _ in range(30):   # what was held back is above now: past the first page's top with no more than the runway's requests
    if min(steps() or {999: 0}) < 361: break
    drag(700, 1300, 1200)
check(min(steps() or {999: 0}) < 361, "long: the held page did land")


def to_beginning(t):
    for _ in range(120):
        fling()
        if len(pages(t)) >= 8 and 1 in steps(): break
    return 1 in steps()


start("fling", 400)
check(to_beginning("fling"), "fling: flung to the beginning"); got = pages("fling"); check(len(got) == len(set(got)) > 8, f"fling: each page once ({len(got)})")
for _ in range(3): fling()
check(len(pages("fling")) == len(got) and not has("load earlier"), "fling: nothing asked past the beginning"); shot("long-beginning")
# only the newest entries are kept on the phone: the way back up starts where they do
sh("input", "keyevent", "KEYCODE_HOME"); time.sleep(4); start("fling", 400)
check(to_beginning("fling"), "fling: closed, opened again, and the beginning is still there"); got = pages("fling")
check(len(got) == len(set(got)), f"fling: again each page once ({len(got)})"); shot("reopened")

start("runs", 302)
check(len(pages("runs")) <= 5, f"runs: filling the screen is bounded ({len(pages('runs'))})")
for _ in range(6):
    if 1 in steps(): break
    drag(700, 1200); time.sleep(1.5)
check(1 in steps(), "runs: a drag reads on through a folded run"); shot("runs")

start("fail", 400); ctl("mode/fail")
for _ in range(60):
    if has("Retry"): break
    fling()
check(has("Retry"), "a refused page offers Retry"); shot("failed")
n = len(pages("fail")); drag(700, 1100); check(len(pages("fail")) == n, "a failure is not hammered")
ctl("mode/"); l, t, r, b = box(node("Retry")); sh("input", "tap", str((l + r) // 2), str((t + b) // 2)); time.sleep(2)
check(not has("Could not load earlier") and len(pages("fail")) == n + 1, "Retry reads the page")
ctl("mode/cut")
for _ in range(60):
    if has("Could not load earlier"): break
    fling()
check(has("Could not load earlier"), "an unreachable hub offers Retry"); shot("offline"); n = len(pages("fail"))
ctl("mode/"); check(wait(lambda: not has("Could not load earlier"), 30) and wait(lambda: len(pages("fail")) > n, 8), "the hub is back: read on with no touch"); shot("resumed")
print("android history:", "FAILED" if bad else "ok"); sys.exit(1 if bad else 0)
