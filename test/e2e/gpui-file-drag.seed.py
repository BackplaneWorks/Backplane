# Seeds for gpui-file-drag (run inside gpui-f-rows.py, before the hub starts): a reply naming a project file by its absolute path, as an agent writes it.
os.makedirs(P('proj/mfg'), exist_ok=True)
DRAG_BYTES = os.urandom(4096)
open(P('proj/mfg/gerbers.zip'), 'wb').write(DRAG_BYTES)
DRAG_FILE = P('proj/mfg/gerbers.zip')
seed += [{'$': 'ThreadCreated', 'id': 't6', 'project': 'p1', 'title': 'Fab files ready', 'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': '', 'at': now + 6},
         {'$': 'ThreadPinned', 'id': 't6', 'pinned': True, 'at': now + 6},
         {'$': 'MessagePosted', 'thread': 't6', 'msg': 'fd0', 'role': 'user', 'text': 'make the fab files', 'at': now + 6},
         {'$': 'MessagePosted', 'thread': 't6', 'msg': 'fd1', 'role': 'assistant', 'text': 'Done. The Gerbers are in %s and ready to upload.' % DRAG_FILE, 'at': now + 6}]
