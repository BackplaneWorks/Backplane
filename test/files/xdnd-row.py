"""Drag a rendered GPUI Files row out of the app onto an independent GTK3 drop target, with real X input (XTest).

Run on the display where desktop-files-editor-run.sh (DRAG=1) shows the Files tab: the row named ROW sits at (ROW_X, ROW_Y) on the
screen. The GTK window covers the chat column, left of the pane. Passes only when GTK receives exactly the file's URI.
usage: python3 xdnd-row.py ABS_PATH_OF_THE_ROWS_FILE ROW_X ROW_Y
"""
import ctypes
import sys
from pathlib import Path

import gi
gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk

want, rx, ry = Path(sys.argv[1]), int(sys.argv[2]), int(sys.argv[3])
x11 = ctypes.CDLL("libX11.so.6"); xt = ctypes.CDLL("libXtst.so.6")
x11.XOpenDisplay.argtypes = [ctypes.c_char_p]; x11.XOpenDisplay.restype = ctypes.c_void_p
display = ctypes.c_void_p(x11.XOpenDisplay(None))
if not display:
    raise SystemExit("no X display")


def move(x, y):
    xt.XTestFakeMotionEvent(display, -1, x, y, 0); x11.XSync(display, False); return False


def button(down):
    xt.XTestFakeButtonEvent(display, 1, int(down), 0); x11.XSync(display, False); return False


received = []


def receive(widget, context, x, y, selection, info, timestamp):
    received.extend(selection.get_uris())
    Gtk.drag_finish(context, True, False, timestamp)
    GLib.timeout_add(300, Gtk.main_quit)


window = Gtk.Window(title="drop target")
window.set_default_size(380, 300)
window.move(300, 250)
window.drag_dest_set(Gtk.DestDefaults.ALL, [Gtk.TargetEntry.new("text/uri-list", 0, 0)], Gdk.DragAction.COPY)
window.connect("drag-data-received", receive)
window.add(Gtk.Label(label="GTK3 drop target"))
window.show_all()

# press on the row, move past GPUI's drag threshold in steps, cross onto the GTK window (where the window manager put it), release over it
def drag():
    _, ox, oy = window.get_window().get_origin()
    a = window.get_allocation(); tx, ty = ox + a.width // 2, oy + a.height // 2
    steps = [(rx + 3 * i, ry + 1 * i) for i in range(1, 6)] + [(rx + (tx - rx) * i // 8, ry + (ty - ry) * i // 8) for i in range(1, 9)] + [(tx + 2, ty + 2)]
    t = 0
    GLib.timeout_add(t, lambda: move(rx, ry)); t += 300
    GLib.timeout_add(t, lambda: button(True)); t += 300
    for (x, y) in steps:
        GLib.timeout_add(t, lambda x=x, y=y: move(x, y)); t += 120
    GLib.timeout_add(t + 500, lambda: button(False))
    GLib.timeout_add(t + 8000, Gtk.main_quit)
    return False
GLib.timeout_add(1500, drag)
Gtk.main()
button(False)
if received != [want.as_uri()]:
    raise SystemExit(f"XDND_FAIL: GTK received {received!r}, expected {[want.as_uri()]!r}")
print(f"XDND_PASS: GTK received {received[0]}", flush=True)
