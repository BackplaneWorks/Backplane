#!/usr/bin/env python3
"""A file link dragged out of the GPUI window (native/gpui/src/filedrag.rs), with gpui-f-rows.py's harness: private Xvfb + a window manager, real X input.
usage: gpui-file-drag.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT [PORT] [DISPLAY_N] [rows...]   rows: F28 (drag a file link out and drop it as a file)
A thread's reply names a project file by its absolute path; the drag carries it out by XDND, and the drop target is the window itself (it takes a
dropped file as an attachment), so the whole protocol runs: enter, position, status, drop, the selection read as text/uri-list, finished."""
import os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
os.environ['ROWS_SEED'] = os.path.join(HERE, 'gpui-file-drag.seed.py'); os.environ['ROWS_FILE'] = os.path.join(HERE, 'gpui-file-drag.rows.py')
sys.argv = [os.path.join(HERE, 'gpui-f-rows.py')] + sys.argv[1:]
try: exec(open(sys.argv[0]).read())
except BaseException:
    if 'cleanup' in globals(): cleanup()   # the harness's: its hub, X server and window go too
    raise
