#!/usr/bin/env python3
"""A mouse's Back and Forward buttons (docs/MOUSE-CONTROLS.md, native/gpui/src/screens/navhist.rs) with real X buttons 8 and 9 through XTest,
on gpui-f-rows.py's harness: a private Xvfb + i3, a private hub on a temp home, the stand-in `claude`. Each check is pixels: the window after a
press against the picture taken when that thread was opened by hand.
usage: gpui-mouse-nav.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT [PORT] [DISPLAY_N]
env: NAV_THEME=dark|light
-> OUT/shots/*.png, OUT/rows.json and one line per check"""
import os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
os.environ['ROWS_SEED'] = os.path.join(HERE, 'gpui-mouse-nav.seed.py'); os.environ['ROWS_FILE'] = os.path.join(HERE, 'gpui-mouse-nav.rows.py')
sys.argv = [os.path.join(HERE, 'gpui-f-rows.py')] + sys.argv[1:]
try: exec(open(sys.argv[0]).read())
except BaseException:
    if 'cleanup' in globals(): cleanup()
    raise
