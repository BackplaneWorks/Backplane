# Seeds for gpui-project-rail (run inside gpui-f-rows.py before the hub starts): a hardware project with threads, a code repository with threads,
# and one of each with no thread yet. RAIL_THEME=light|dark picks the theme.
seed.clear()
def S(k, v, at): seed.append({'$': 'SettingSet', 'key': k, 'value': str(v), 'at': at})
def project(pid, name, hardware=False, mech=False, git=False):
    root = P('projs', name); os.makedirs(root, exist_ok=True)
    if hardware:
        for ext in ('kicad_pcb', 'kicad_sch'): shutil.copy(os.path.join(REPO, 'test/files/fixtures/plot/ecc83-pp.' + ext), os.path.join(root, name + '.' + ext))
        open(os.path.join(root, name + '.kicad_pro'), 'w').write('{}\n')
    if mech: os.makedirs(os.path.join(root, 'mech'), exist_ok=True); shutil.copy(os.path.join(REPO, 'test/files/fixtures/mesh/bracket.step'), os.path.join(root, 'mech/bracket.step'))
    open(os.path.join(root, 'README.md'), 'w').write('# %s\n\nA fixture project.\n' % name)
    if git:
        os.makedirs(os.path.join(root, 'src'), exist_ok=True); open(os.path.join(root, 'src/main.rs'), 'w').write('fn main() { println!("hello"); }\n')
        g = dict(os.environ, GIT_AUTHOR_NAME='Alex', GIT_AUTHOR_EMAIL='person@example.com', GIT_COMMITTER_NAME='Alex', GIT_COMMITTER_EMAIL='person@example.com', GIT_CONFIG_GLOBAL='/dev/null', GIT_CONFIG_SYSTEM='/dev/null')
        for a in (['init', '-q', '-b', 'main'], ['add', '-A'], ['commit', '-q', '-m', 'first']): subprocess.run(['git', '-C', root] + a, env=g, check=True)
    seed.append({'$': 'ProjectCreated', 'id': pid, 'title': name, 'root': root, 'at': now - 86400}); return pid
def thread(tid, pid, title, ago, reply=''):
    at = now - ago
    seed.append({'$': 'ThreadCreated', 'id': tid, 'project': pid, 'title': title, 'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': 'opus', 'at': at - 600})
    seed.append({'$': 'MessagePosted', 'thread': tid, 'msg': tid + 'u', 'role': 'user', 'text': title, 'at': at - 590})
    if reply:
        seed.append({'$': 'MessagePosted', 'thread': tid, 'msg': tid + 'a', 'role': 'assistant', 'text': reply, 'at': at - 5})
        seed.append({'$': 'TurnChanged', 'thread': tid, 'state': 'running', 'at': at - 580}); seed.append({'$': 'TurnChanged', 'thread': tid, 'state': 'completed', 'at': at})
S('ui.theme', os.environ.get('RAIL_THEME', 'dark'), now - 86400)
project('hw', 'boost-48v', hardware=True, mech=True)
thread('h1', 'hw', 'Route the gate drive loop', 40 * 60, 'Gate loop routed on the top layer, 0.4 mm; the return runs under it. DRC is clean.')
thread('h2', 'hw', 'Thermal vias under the FETs', 3 * 3600, 'Twelve 0.3 mm vias under each FET pad, tented.')
thread('h3', 'hw', 'Pick the output capacitors', 26 * 3600, 'Four 100 uF 63 V polymer parts in parallel: 18 mOhm together.')
project('sw', 'firmware-bms', git=True)
thread('s1', 'sw', 'Cell balancing state machine', 20 * 60, 'The state machine has four states; the tests pass (14).')
thread('s2', 'sw', 'Unit tests for the SoC estimator', 5 * 3600, '14 tests added, all pass.')
project('hw0', 'pogo-test-jig', hardware=True)
project('sw0', 'docs-site', git=True)
