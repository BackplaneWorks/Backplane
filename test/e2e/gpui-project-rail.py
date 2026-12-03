#!/usr/bin/env python3
"""Pictures of a project's page with the right rail (a hardware project, a code repository, one with no thread yet), rail shut, a pane open and a split,
on gpui-f-rows.py's harness: a private Xvfb + i3, a private hub on a temp home, the stand-in `claude`.
usage: gpui-project-rail.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT [PORT] [DISPLAY_N]
env: RAIL_THEME=dark|light  RAIL_SHOT=before|after (the pictures' prefix)
-> OUT/shots/<shot>-<theme>-<project>-<state>.png and one line per check"""
import os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
os.environ['ROWS_SEED'] = os.path.join(HERE, 'gpui-project-rail.seed.py'); os.environ['ROWS_FILE'] = os.path.join(HERE, 'gpui-project-rail.rows.py')
sys.argv = [os.path.join(HERE, 'gpui-f-rows.py')] + sys.argv[1:]
try: exec(open(sys.argv[0]).read())
except BaseException:
    if 'cleanup' in globals(): cleanup()
    raise
