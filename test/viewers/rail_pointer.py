#!/usr/bin/env python3
"""Hold the X pointer at (x, y) on $DISPLAY: rail-shots.sh's RAIL_POINTER, for shots of a hovered rail row.

Warps once a second (a window that maps later still sees the pointer arrive) until the display goes away.
"""
import ctypes
import ctypes.util
import sys
import time


def main() -> int:
    x, y = int(sys.argv[1]), int(sys.argv[2])
    x11 = ctypes.CDLL(ctypes.util.find_library("X11"))
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
    x11.XDefaultRootWindow.restype = ctypes.c_ulong
    x11.XWarpPointer.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_ulong] + [ctypes.c_int] * 2 + [ctypes.c_uint] * 2 + [ctypes.c_int] * 2
    x11.XFlush.argtypes = [ctypes.c_void_p]
    display = x11.XOpenDisplay(None)
    if not display:
        return 1
    root = x11.XDefaultRootWindow(display)
    flip = 0
    while True:
        # one pixel of travel each time, so the window gets a motion event and not only a pointer at rest
        x11.XWarpPointer(display, 0, root, 0, 0, 0, 0, x + flip, y)
        x11.XFlush(display)
        flip ^= 1
        time.sleep(1)


if __name__ == "__main__":
    sys.exit(main())
