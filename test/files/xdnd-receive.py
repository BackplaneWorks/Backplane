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
    received.extend(selection.get_uris())
    Gtk.drag_finish(context, True, False, timestamp)
    GLib.timeout_add(200, Gtk.main_quit)


with tempfile.TemporaryDirectory() as scratch:
    file = Path(scratch, "BOM #2 100%.csv")
    file.write_text("Ref,Qty\nR1,2\n")
    window = Gtk.Window()
    window.set_default_size(320, 200)
    window.move(350, 180)
    window.drag_dest_set(Gtk.DestDefaults.ALL,
                         [Gtk.TargetEntry.new("text/uri-list", 0, 0)], Gdk.DragAction.COPY)
    received = []
    window.connect("drag-data-received", receive)
    window.show_all()
    move(10, 10)
    button(True)
    proc = subprocess.Popen([sys.argv[1], "--ignored", "--exact",
                             "screens::filesui::xdnd::tests::gtk_drop"],
                            env={**os.environ, "BP_XDND_FIXTURE": str(file)})
    try:
        GLib.timeout_add(700, lambda: move(450, 250))
        GLib.timeout_add(1300, lambda: button(False))
        GLib.timeout_add_seconds(8, Gtk.main_quit)
        Gtk.main()
        if received != [file.as_uri()]:
            raise SystemExit(f"GTK received {received!r}, expected {[file.as_uri()]!r}")
        if proc.wait(timeout=7):
            raise SystemExit("XDND source failed")
        print("GTK external drop received the exact file URI", flush=True)
    finally:
        button(False)
        if proc.poll() is None:
            proc.terminate()
            proc.wait()
