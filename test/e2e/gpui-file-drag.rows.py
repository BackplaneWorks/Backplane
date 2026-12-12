# Rows of gpui-file-drag.py, run inside gpui-f-rows.py's harness (its helpers: metrics, shot, xin, until, log, P...).
def pause(s=1.2): time.sleep(s)
def origin():
    """Where the window's top-left is on the screen (the window manager may place it anywhere): the probes are in window coordinates."""
    import ctypes
    x11 = ctypes.CDLL('libX11.so.6'); W = ctypes.c_ulong
    x11.XOpenDisplay.restype = ctypes.c_void_p; x11.XOpenDisplay.argtypes = [ctypes.c_char_p]; x11.XDefaultRootWindow.restype = W; x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
    x11.XQueryTree.argtypes = [ctypes.c_void_p, W, ctypes.POINTER(W), ctypes.POINTER(W), ctypes.POINTER(ctypes.POINTER(W)), ctypes.POINTER(ctypes.c_uint)]
    x11.XFetchName.argtypes = [ctypes.c_void_p, W, ctypes.POINTER(ctypes.c_char_p)]
    x11.XTranslateCoordinates.argtypes = [ctypes.c_void_p, W, W, ctypes.c_int, ctypes.c_int, ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int), ctypes.POINTER(W)]
    d = x11.XOpenDisplay(DISP.encode())
    if not d: return (0, 0)
    root = x11.XDefaultRootWindow(d)
    def find(w):
        name = ctypes.c_char_p()
        if x11.XFetchName(d, w, ctypes.byref(name)) and name.value and name.value.startswith(b'Backplane'): return w
        r, p, kids, n = W(), W(), ctypes.POINTER(W)(), ctypes.c_uint()
        if not x11.XQueryTree(d, w, ctypes.byref(r), ctypes.byref(p), ctypes.byref(kids), ctypes.byref(n)): return None
        for i in range(n.value):
            f = find(kids[i])
            if f: return f
        return None
    w = find(root); x, y, c = ctypes.c_int(), ctypes.c_int(), W()
    if w: x11.XTranslateCoordinates(d, w, root, 0, 0, ctypes.byref(x), ctypes.byref(y), ctypes.byref(c))
    return (x.value, y.value)
def link_rect():
    """The file link as the window last painted it (the `links` metric of check mode), or None."""
    r = None
    for m in metrics():
        if m.get('event') == 'links':
            r = next((l['rect'] for l in m.get('links', []) if l.get('href', '').endswith('gerbers.zip')), None)
    return r
def attached():
    """The dropped file as the hub keeps it: a file under its home with the same bytes (the composer uploads what is dropped on the window)."""
    for f in glob.glob(P('home', '**', '*gerbers*'), recursive=True):
        try:
            if os.path.isfile(f) and open(f, 'rb').read() == DRAG_BYTES: return f
        except OSError: pass
    return None
def open_thread():
    xin('chord', 'ctrl', 'k'); pause(1); xin('type', 'Fab files ready'); pause(1); xin('key', 'Return'); pause(2.5)
    return until(lambda: link_rect() is not None, 15)

# ---- F28 a file link dragged out: pressed on the link and moved, the file goes out by the system's drag and drop (XDND) and is dropped where the
# button comes up; here on the window's own thread area, which takes a dropped file as an attachment. Judged by the hub: it now holds a file
# with the dropped file's bytes. No text is selected by the drag.
if want('F28'):
    opened = open_thread(); r = link_rect(); shot('f28-open')
    got = None
    if r:
        ox, oy = origin()
        x, y = int(ox + r['x'] + min(r['w'], 120) / 2), int(oy + r['y'] + r['h'] / 2)
        # press on the link, move off it in steps (the drag starts past 6 px), hold over the window's middle while the drag is answered, let go;
        # one X connection throughout (XTest), as a hand holds the button
        import ctypes
        x11 = ctypes.CDLL('libX11.so.6'); xt = ctypes.CDLL('libXtst.so.6')
        x11.XOpenDisplay.restype = ctypes.c_void_p; x11.XOpenDisplay.argtypes = [ctypes.c_char_p]; x11.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
        xt.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
        xt.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
        d = x11.XOpenDisplay(DISP.encode())
        def mv(px_, py_): xt.XTestFakeMotionEvent(d, -1, int(px_), int(py_), 0); x11.XSync(d, 0)
        mv(x, y); time.sleep(0.2); xt.XTestFakeButtonEvent(d, 1, 1, 0); x11.XSync(d, 0); time.sleep(0.2)
        for i in range(1, 21): mv(x + 10 * i, y - 12 * i); time.sleep(0.05)
        time.sleep(1.0); mv(x + 205, y - 245); time.sleep(0.5)
        xt.XTestFakeButtonEvent(d, 1, 0, 0); x11.XSync(d, 0); time.sleep(0.3)
        got = until(attached, 20)
    shot('f28-dropped')
    log('F28', opened and bool(r) and got, 'thread opened=%s; the link painted at %s (window at %s); after the drag the hub holds the dropped file: %s (f28-dropped.png)' % (opened, r, origin(), attached()))
