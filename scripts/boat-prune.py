#!/usr/bin/env python3
"""Prune a Boat worker's source tree to the NUL-delimited git file list."""
import os
import sys

# It deletes every file of ROOT that is not in the list: only ever the box's copy of the worktree, with a job's list.
home = os.path.realpath(os.path.expanduser("~"))
args = [os.path.realpath(a) for a in sys.argv[1:]]
if len(args) != 2 or args[0] != home + "/ws/src" or not args[1].startswith(home + "/.bpjobs/"):
    sys.exit("boat-prune: refused, nothing touched: only for scripts/lib-boat.sh on a Boat build box: boat-prune.py ~/ws/src ~/.bpjobs/JOB/list")
root, listfile = sys.argv[1:]
with open(listfile, "rb") as f:
    keep = set(f.read().split(b"\0"))


def prune(directory, prefix=b""):
    """Visit each directory once. Never descend into a symlink or the worker's .git."""
    gone = 0
    empty = True
    with os.scandir(directory) as entries:
        for entry in entries:
            path = prefix + entry.name
            if path == b".git":
                empty = False
            elif entry.is_dir(follow_symlinks=False):
                count, unused = prune(entry.path, path + b"/")
                gone += count
                if unused:
                    os.rmdir(entry.path)
                else:
                    empty = False
            elif path in keep:
                empty = False
            else:
                os.unlink(entry.path)
                gone += 1
    return gone, empty


gone, _ = prune(os.fsencode(root))
if gone:
    print("boat-prune: removed %d files not in the worktree" % gone)
