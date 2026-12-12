"""Under xvfb-run, exercise the Rust XDND source against an independent GTK receiver.

Pass the compiled GPUI test executable. XTest moves the pointer from outside
the recipient, holds button one across the boundary, and releases over GTK.
"""
import ctypes
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk

x11 = ctypes.CDLL("libX11.so.6")
xt = ctypes.CDLL("libXtst.so.6")
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
x11.XOpenDisplay.restype = ctypes.c_void_p
display = ctypes.c_void_p(x11.XOpenDisplay(None))
if not display:
    raise SystemExit("An isolated Xvfb display is required")


def move(x, y):
    xt.XTestFakeMotionEvent(display, -1, x, y, 0)
    x11.XSync(display, False)


def button(down):
    xt.XTestFakeButtonEvent(display, 1, int(down), 0)
    x11.XSync(display, False)


def receive(widget, context, x, y, selection, info, timestamp):
    if target == "text/uri-list":
        received.extend(selection.get_uris())
    else:
        received.append(selection.get_data().decode("utf8"))
    Gtk.drag_finish(context, True, False, timestamp)
    GLib.timeout_add(200, Gtk.main_quit)


with tempfile.TemporaryDirectory() as scratch:
    file = Path(scratch, "BOM #2 100%.csv")
    file.write_text("Ref,Qty\nR1,2\n")
    mode = sys.argv[2] if len(sys.argv) > 2 else "uri"
    target = {"uri": "text/uri-list", "text": "text/plain", "url": "text/plain;charset=utf-8", "browser": "text/uri-list"}[mode]
    link = "https://example.test/board?rev=2#p1"
    web = mode in ("url", "browser")
    expected = link if web else file.as_uri() if mode == "uri" else str(file)
    window = Gtk.Window()
    window.set_default_size(320, 200)
    window.move(350, 180)
    window.drag_dest_set(Gtk.DestDefaults.ALL,
                         [Gtk.TargetEntry.new(target, 0, 0)], Gdk.DragAction.COPY)
    received = []
    window.connect("drag-data-received", receive)
    window.show_all()
    move(10, 10)
    button(True)
    proc = subprocess.Popen([sys.argv[1], "--ignored", "--exact",
                             "screens::filesui::xdnd::tests::gtk_drop"],
                            env={**os.environ, "BP_XDND_FIXTURE": str(file), **({"BP_XDND_TEST_WEB": link} if web else {})})
    try:
        GLib.timeout_add(700, lambda: move(450, 250))
        GLib.timeout_add(1300, lambda: button(False))
        GLib.timeout_add_seconds(8, Gtk.main_quit)
        Gtk.main()
        if received != [expected]:
            raise SystemExit(f"GTK received {received!r}, expected {[expected]!r}")
        if proc.wait(timeout=7):
            raise SystemExit("XDND source failed")
        print(f"GTK external drop received the exact {mode} payload", flush=True)
    finally:
        button(False)
        if proc.poll() is None:
            proc.terminate()
            proc.wait()
