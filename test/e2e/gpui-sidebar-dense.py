#!/usr/bin/env python3
"""Pictures of the sidebar under a dense, long-lived workload (40 projects, hardware that waits on the world, fast software, a swarm, the uberbot),
on gpui-f-rows.py's harness: a private Xvfb + i3, a private hub on a temp home, the stand-in `claude`.
usage: gpui-sidebar-dense.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT [PORT] [DISPLAY_N]
env: SIDEBAR_THEME=dark|light  SIDEBAR_SHOT=before|after (the picture's name)  SIDEBAR_WAIT=1 (seed the lifecycle marks too)
-> OUT/shots/<shot>-<theme>.png (the window) and <shot>-<theme>-sidebar.png (its sidebar)"""
import os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
os.environ['ROWS_SEED'] = os.path.join(HERE, 'gpui-sidebar-dense.seed.py'); os.environ['ROWS_FILE'] = os.path.join(HERE, 'gpui-sidebar-dense.rows.py')
sys.argv = [os.path.join(HERE, 'gpui-f-rows.py')] + sys.argv[1:]
try: exec(open(sys.argv[0]).read())
except BaseException:
    if 'cleanup' in globals(): cleanup()
    raise
