#!/usr/bin/env python3
"""Closing the Desktop over unsaved work in the built-in KiCad editor, as a person does, on copies of a project (Linux, Xvfb and i3).

  BACKPLANE_KICAD_BLOOD=<runtime> [HUB_BIN=..] [CLIENT_BIN=..] blood_close_e2e.py BOARD.kicad_pro FOOTPRINT SHEETS.kicad_pro SHEET.kicad_sch [CASE ...]

FOOTPRINT is a part of the first project's board, which the person turns. SHEET is a sub-sheet of the second project that nobody opens: an
agent writes a text on it and does not save. Then the window is closed (or the Desktop is sent SIGTERM), and the question is answered.
With KiCad's demos: ecc83/ecc83-pp.kicad_pro R1 video/video.kicad_pro graphic.kicad_sch"""
import ctypes, json, os, re, signal, subprocess, sys, tempfile, threading, time
from pathlib import Path

from PIL import Image

from blood_desktop_input_e2e import Session, copy_project
from blood_edit_e2e import Hub, check, failed, remove_scratch
from blood_refill_e2e import blocks

# x: the window is closed; term: SIGTERM; away: another page is shown first; ro, rw: the folder takes no save, and takes it again
# theirs: another program writes the board; keep: the person presses Keep yours; undo: they undo their own edit
# busy: quit, while the Desktop does nothing for 5 s
# quit: Quit in the hub's tray menu; hub-runs: that quit was dropped; hub-ended: it was not; turn: an agent starts to work; worked: undisturbed
CASES = {
    "save": ("person", "x asked kept cancel runs kept x asked save ended saved"),
    "discard": ("person", "x asked discard ended kept"),
    "read-only": ("person", "ro x asked save asked kept rw save ended saved"),
    "away": ("person", "away x asked save ended saved"),
    # the engine's list calls the board unchanged, but the file is the other program's
    "keep-yours": ("person", "theirs keep undo x asked kept save ended saved"),
    "keep-yours-discard": ("person", "theirs keep undo x asked discard ended kept"),
    # the person has not answered in the editor's bar: Save all says so, and writes nothing
    "unanswered": ("person", "theirs x asked save waits asked kept cancel runs keep x asked save ended saved"),
    "unanswered-undone": ("person", "theirs undo x asked save waits asked kept discard ended kept"),
    "term": ("person", "term asked cancel runs term asked term ended kept"),
    "agent": ("agent", "x asked kept save ended saved"),
    "agent-away": ("agent", "away x asked save ended saved"),
    "agent-discard": ("agent", "away x asked discard ended kept"),
    "nothing": ("none", "x ended kept"),
    "tray": ("agent", "turn quit asked hub-runs quit asked cancel runs hub-runs worked kept quit asked save ended saved hub-ended"),
    "tray-busy": ("agent", "busy asked kept cancel runs hub-runs busy asked save ended saved hub-ended"),
    "tray-discard": ("agent", "quit asked discard ended kept hub-ended"),
    "tray-nothing": ("none", "quit ended kept hub-ended"),
    # the person's edit in the first project, whose editor then leaves the screen for the second one's, where the agent edits
    "two-projects": ("both", "x asked kept cancel runs x asked save ended saved"),
    "two-projects-discard": ("both", "x asked discard ended kept"),
}
BUTTONS = ("cancel", "discard", "save")  # from the bottom of the question


class Mouse:
    def __init__(self, env):
        self.x, self.t = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype, self.x.XStringToKeysym.restype = ctypes.c_void_p, ctypes.c_ulong
        self.d = ctypes.c_void_p(self.x.XOpenDisplay(env["DISPLAY"].encode()))

    def click(self, x, y):
        self.t.XTestFakeMotionEvent(self.d, -1, int(x), int(y), 0)
        self.x.XFlush(self.d)
        time.sleep(0.2)
        for down in (1, 0):
            self.t.XTestFakeButtonEvent(self.d, 1, down, 0)
            self.x.XFlush(self.d)
            time.sleep(0.05)

    def key(self, *names):
        codes = [self.x.XKeysymToKeycode(self.d, ctypes.c_ulong(self.x.XStringToKeysym(n.encode()))) for n in names]
        for down, order in ((1, codes), (0, codes[::-1])):
            for code in order:
                self.t.XTestFakeKeyEvent(self.d, code, down, 0)
                self.x.XFlush(self.d)
                time.sleep(0.05)


def until(what, wait):
    end = time.monotonic() + wait
    while not (got := what()) and time.monotonic() < end:
        time.sleep(0.1)
    return got


class Tray:
    """A message bus of the test's own, and on it the menu of the hub's tray icon."""
    def __init__(self, out):
        address = f"unix:path={out}/bus"
        self.bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--address", address], stderr=subprocess.DEVNULL)
        self.env = {"DBUS_SESSION_BUS_ADDRESS": address}
        until((out / "bus").exists, 20)

    def call(self, hub, method, *args):
        return subprocess.run(["gdbus", "call", "--address", self.env["DBUS_SESSION_BUS_ADDRESS"], "--dest", f"org.kde.StatusNotifierItem-{hub.proc.pid}-1", "--object-path", "/MenuBar",
                               "--method", f"com.canonical.dbusmenu.{method}", *args], capture_output=True, text=True).stdout

    def quit(self, hub):
        item = until(lambda: re.search(r"\((?:int32 )?(\d+), \{[^}]*Quit Backplane", self.call(hub, "GetLayout", "0", "--", "-1", "[]")), 30)
        self.call(hub, "Event", item[1], "clicked", "<''>", "0")


def agents(hub):
    """The hub's agent processes."""
    ours = str(hub.out / "agents").encode()
    return {p.name for p in Path("/proc").iterdir() if p.name.isdigit() and ours in read(p / "environ") and b"claude_standin" in read(p / "cmdline")}


TURN = """const [port, home] = process.argv.slice(-2);
const token = require('fs').readFileSync(home + '/token', 'utf8').trim();
const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?data=1&enc=json`, { headers: { Authorization: 'Bearer ' + token } });
ws.onmessage = (m) => { if (JSON.parse(m.data).id === 1) process.exit(0) };
ws.onopen = () => ws.send(JSON.stringify({ id: 1, m: 'message.send', p: { thread: 't0', text: 'mode:stream steps:12000' } }));"""


def turns(hub):
    """How each turn that ended has ended."""
    return re.findall(r'"\$":"TurnChanged"[^\n]*?"state":"(completed|failed|cancelled)"', (hub.home / "events.jsonl").read_text())


def read(f):
    try:
        return f.read_bytes()
    except OSError:
        return b""


def question(desk, wait=20):
    """The bottom and the middle of the white box of gpui's own prompt, when it is up."""
    end = time.monotonic() + wait
    while True:
        desk.picture("question.png")
        im = Image.open(desk.out / "question.png").convert("L").point(lambda v: 255 if v > 250 else 0)
        mid = im.size[0] // 2
        rows = [y for y in range(0, im.size[1], 2) if sum(map(bool, im.crop((mid - 140, y, mid + 140, y + 1)).tobytes())) > 200]
        if len(rows) > 20:
            return rows[-1] + 1, mid
        if time.monotonic() > end:
            return None
        time.sleep(0.3)


def keep_yours(desk):
    """The button in the editor's bar "This file changed on disk", which has an amber edge. A strip above may move it down."""
    def edge():
        desk.picture("bar.png")
        im = Image.open(desk.out / "bar.png").convert("RGB")
        return next((y for y in range(150, 420) if (c := im.getpixel((1150, y)))[0] > 200 and c[1] > 150 and c[2] < 120), None)
    top = until(edge, 10)
    return top and (975, top + 52)


def run(name, project, thing, other=None):
    who, steps = CASES[name][0], CASES[name][1].split()
    os.environ["BACKPLANE_GPUI_PLACE"] = "1"  # a scripted run does not watch for SIGTERM without it
    out = Path(tempfile.mkdtemp(prefix=f"close-{name[:12]}-", dir=os.environ.get("BP_TMP")))
    copy_project(project, out / project.stem)
    board = out / project.stem / f"{project.stem}.kicad_pcb"
    folder, sch = board.parent, who == "agent"
    folders = [folder]
    if other:
        copy_project(other[0], out / other[0].stem)
        folders.append(out / other[0].stem)
    (out / ".fresh").touch()  # a home that keeps an intended quit in `.stopped`
    tray = Tray(out) if {"quit", "busy"} & {*steps} else None
    hub, desk = Hub(out, folders, **(tray.env if tray else {})), None
    try:
        away = [*({"shot": f"here-{n}"} for n in range(12)), {"click": "rail:Files"}, {"wait": 1500}, {"shot": "away"}] if "away" in steps else []
        if other:
            open_other = [{"select": 1}, {"wait": 2000}, {"click": "rail:Schematic", "within": 20000}, {"wait": 2500}, {"click": "ui:Edit", "within": 30000}, {"wait": 5000}]
            away = [*({"shot": f"here-{n}"} for n in range(12)), *open_other, {"shot": "away"}]
        desk = Session(hub, out, board.with_suffix(".kicad_sch") if sch else board, "sch" if sch else "pcb", [{"wait": 1000}, *away])
        app, mouse, leave = desk.pids[-1], Mouse(desk.env), threading.Event()

        def stay():
            # The client waits 15 s at a gate, then quits: it is let on every 10 s, and through the rest once the page may change.
            for n in range(12):
                leave.wait(10)
                desk.go(f"here-{n}")

        if away:
            threading.Thread(target=stay, daemon=True).start()
        files = lambda: {f.name: f.read_bytes() for d in folders for f in d.iterdir() if f.suffix in (".kicad_pcb", ".kicad_sch")}
        answers = lambda: (out / "client.log").read_text(errors="replace").count('GPUI_LOG {"close_asked"')
        time.sleep(3)
        was, mine, began = files(), [], 0
        wrote = lambda: sorted(k for k, v in files().items() if was[k] != v)
        if who in ("person", "both"):
            block = next(b for b in blocks(board.read_text(), "footprint") if f'"Reference" "{thing}"' in b)
            mouse.click(1150, 640)
            desk.must("selection.set", ids=[re.search(r'\n\t\t\(uuid "([^"]+)"', block)[1]])
            time.sleep(0.5)
            mouse.key("r")
            time.sleep(1.5)
            mine = [board.name]
        if other:
            leave.set()
            desk.at("away")
            desk.go("away")
            time.sleep(1)
        if who in ("agent", "both"):
            sheet = folders[-1] / (other[1] if other else thing)
            text = {"text": {"text": "UNOPENED", "at": [50.8, 50.8]}}
            said = hub.edit(len(folders) - 1, sheet, {"add": [text]}, save=False, person_seen=True)
            mine = sorted([*mine, sheet.name])
            check(f"{name}: the agent's edit is taken", "results" in said, said)
            if "results" not in said:
                return out
        check(f"{name}: nothing is on disk yet", not wrote(), wrote())
        before = turns(hub)
        for step in steps:
            if step == "quit":
                tray.quit(hub)
                began = time.monotonic()
            elif step == "busy":
                app.send_signal(signal.SIGSTOP)
                tray.quit(hub)
                time.sleep(5)
                app.send_signal(signal.SIGCONT)
                began = time.monotonic()
            elif step == "hub-runs":
                time.sleep(2)
                left = [f for f in (out / ".stopped", hub.home / "restart.next") if f.exists()]
                check(f"{name}: the hub runs on, and its agent works", hub.proc.poll() is None and not left and turns(hub) == before, left)
                if left or hub.proc.poll() is not None:
                    break
            elif step == "turn":
                subprocess.run([hub.bun, "-e", TURN, "--", str(hub.port), hub.home], timeout=30, check=True)
            elif step == "worked":
                until(lambda: turns(hub) != before, 30)
                check(f"{name}: the agent's turn has ended as it should", turns(hub) == [*before, "completed"], turns(hub))
            elif step == "hub-ended":
                until(lambda: hub.proc.poll() is not None and not agents(hub), 15)
                check(f"{name}: the hub and its agents have ended", hub.proc.poll() is not None and not agents(hub) and (out / ".stopped").exists())
            elif step == "x":
                subprocess.run(["i3-msg", "-s", out / "i3.sock", '[class=".*"] kill'], env=desk.env, capture_output=True)
                began = time.monotonic()
            elif step == "term":
                app.terminate()
                began = time.monotonic()
                time.sleep(1.5)
            elif step == "away":
                leave.set()
                desk.at("away")
                desk.go("away")
                time.sleep(1)
            elif step == "theirs":
                text, new = board.read_text(), board.with_suffix(".tmp")
                note = '\t(gr_text "THEIRS" (at 130 95) (layer "Dwgs.User") (uuid "11111111-2222-4333-8444-555555555555") (effects (font (size 1 1))))\n)\n'
                new.write_text(text.rstrip()[:-1] + note)
                new.replace(board)
                bar = keep_yours(desk)
                check(f"{name}: the editor says that the file changed", bar)
                if not bar:
                    break
                was = files()
                check(f"{name}: the file is the other program's", b"THEIRS" in was[board.name])
            elif step == "keep":
                mouse.click(*bar)
                time.sleep(1)
            elif step == "undo":
                mouse.click(1150, 660)
                time.sleep(0.3)
                mouse.key("Control_L", "z")
                time.sleep(1.5)
            elif step in ("ro", "rw"):
                folder.chmod(0o500 if step == "ro" else 0o700)
                for f in folder.glob("*.kicad_*"):
                    f.chmod(0o400 if step == "ro" else 0o600)
            elif step == "asked":
                asks = question(desk) and app.poll() is None
                check(f"{name}: it asks, and the Desktop runs", asks)
                if not asks:
                    check(f"{name}: what was unsaved is on disk", wrote() == mine, wrote())
                    break
            elif step in BUTTONS:
                bottom, middle = question(desk)
                n = answers()
                mouse.click(middle, bottom - 26 - 28 * BUTTONS.index(step))
                until(lambda: answers() > n or app.poll() is not None, 10)
                time.sleep(1)
                named = [json.loads(l[9:])["named"] for l in (out / "client.log").read_text(errors="replace").split("\n") if l.startswith('GPUI_LOG {"close_asked"')]
                check(f"{name}: the question named what is unsaved, and nothing else", named and sorted(Path(n).name for n in named[-1]) == mine, named[-1:])
            elif step == "waits":
                said = re.findall(r'^GPUI_LOG ({"close_asked".*)', (out / "client.log").read_text(errors="replace"), re.M)
                check(f"{name}: it says that the file needs an answer first", f"Changed on disk: {board.name}." in (json.loads(said[-1])["error"] or ""), said[-1:])
            elif step == "ended":
                until(lambda: app.poll() is not None, 8)
                check(f"{name}: the Desktop has ended, {time.monotonic() - began:.1f} s", app.poll() is not None)
            elif step == "runs":
                check(f"{name}: the Desktop runs, with no question up", app.poll() is None and not question(desk, 0))
            elif step == "kept":
                check(f"{name}: nothing is written", not wrote(), wrote())
            elif step == "saved":
                check(f"{name}: what was unsaved is on disk, and nothing else", wrote() == mine and (b"THEIRS" not in board.read_bytes() if who == "person" else b"UNOPENED" in sheet.read_bytes()), wrote())
    finally:
        folder.chmod(0o700)
        if desk:
            desk.stop()
        hub.stop()
        if tray:
            tray.bus.terminate()
    return out


def main():
    board, part, sheets, sheet, *names = sys.argv[1:]
    for name in names or CASES:
        begun = len(failed)
        parts, subs = (Path(board).resolve(), part), (Path(sheets).resolve(), sheet)
        who = CASES[name][0]
        out = run(name, *subs) if who == "agent" else run(name, *parts, subs if who == "both" else None)
        if len(failed) == begun:
            remove_scratch(out)
        else:
            print("kept:", out)
    print(f"{len(failed)} failed" if failed else "all passed")
    sys.exit(bool(failed))


if __name__ == "__main__":
    if len(sys.argv) < 5:
        sys.exit(__doc__)
    main()
