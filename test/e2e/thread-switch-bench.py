#!/usr/bin/env python3
"""Thread switch with viewers open: how long from the press on a thread to its viewer drawn again, on the real window.

The GPUI client in a private Xvfb, a hub on a temp home with stand-in agents only (gpui-f-rows.py's harness, no X input: the
client's own --script drives it). Each thread gets its own viewer page (board, schematic, 3D, another board, image, PDF); then
the threads are switched round-robin and each switch is timed from a `mark` just before the `select` to the `settled` metric of
that thread's viewer kind (script.rs viewer_settled: the page's own content is drawn, not a loading line). The thread's picture
alone (`input` select:N, `latency_ms`) is reported beside it.

usage: thread-switch-bench.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT [--rounds N] [--port P] [--display N]
       -> OUT/bench.json {kinds, switch_ms{p50,p95,max,n}, picture_ms{...}, per_kind{...}, timeouts}
env:   XVFB, XVFB_LIB as gpui-f-rows.py; BACKPLANE_KICAD_CLI (the hub plots boards with it)
A switch that never shows its page within 20 s is listed in `timeouts` (before the selection watch, every Schematic switch was).
Frame times are llvmpipe's (software Vulkan in Xvfb, ~32 ms a frame): compare runs on one machine, never against a GPU's numbers.
Not covered: the embedded KiCad and SolidCraft panes and the CEF Browser (none runs in this rig).
"""
import argparse, glob, json, os, shutil, signal, subprocess, sys, tempfile, time

ap = argparse.ArgumentParser()
ap.add_argument('client'); ap.add_argument('hub'); ap.add_argument('assets'); ap.add_argument('out')
ap.add_argument('--rounds', type=int, default=8); ap.add_argument('--port', type=int, default=3893); ap.add_argument('--display', type=int, default=83)
ap.add_argument('--kinds', default='board,schematic,3d,board2,image,pdf')
a = ap.parse_args()
CLIENT, HUB, ASSETS, OUT = map(os.path.abspath, (a.client, a.hub, a.assets, a.out))
HERE = os.path.dirname(os.path.abspath(__file__)); REPO = os.path.abspath(os.path.join(HERE, '..', '..'))
XV = os.environ.get('XVFB') or (os.path.expanduser('~/.cache/xvfb-root/usr/bin/Xvfb') if os.path.exists(os.path.expanduser('~/.cache/xvfb-root/usr/bin/Xvfb')) else shutil.which('Xvfb'))
XLIB = os.environ.get('XVFB_LIB', os.path.expanduser('~/.cache/xvfb-root/usr/lib/x86_64-linux-gnu') if XV and XV.startswith(os.path.expanduser('~/.cache/xvfb-root')) else '')
DISP = ':%d' % a.display
P = lambda *x: os.path.join(OUT, *x)
FX = os.path.join(REPO, 'test/files/fixtures')

# what each thread shows: (settle kind, steps that open it once the thread is selected)
OPEN = {
    'board': ('board', [{'viewshow': ['board', 'P/ecc83.kicad_pcb']}]),
    'schematic': ('schematic', [{'viewshow': ['schematic', 'P/ampli_ht.kicad_sch']}]),
    '3d': ('3d', [{'viewshow': ['board', 'P/ecc83.kicad_pcb']}, {'wait_settled': 'board', 'timeout_ms': 60000}, {'view': '3d'}]),
    'board2': ('board', [{'viewshow': ['board', 'P/microwave.kicad_pcb']}]),
    'image': ('files', [{'open_viewer': 'files'}, {'wait': 1500}, {'files': 'filter:pic.png'}, {'wait': 500}, {'files': 'open:0'}]),
    'pdf': ('files', [{'open_viewer': 'files'}, {'wait': 1500}, {'files': 'filter:note.pdf'}, {'wait': 500}, {'files': 'open:0'}]),
}
kinds = [k for k in a.kinds.split(',') if k]
for k in kinds: assert k in OPEN, k

shutil.rmtree(OUT, ignore_errors=True)
for d in ['home', 'proj', 'bin', 'fakehome/.cache']: os.makedirs(P(d), exist_ok=True)
RUN = tempfile.mkdtemp(prefix='tsb.'); os.chmod(RUN, 0o700)
for n in ['claude', 'codex', 'grok', 'muse', 'opencode']:
    open(P('bin', n), 'w').write('#!/bin/sh\nexit 1\n'); os.chmod(P('bin', n), 0o755)
for f in ('plot/ecc83-pp.kicad_pcb', 'plot/microwave.kicad_pcb', 'plot/ampli_ht.kicad_sch'):
    shutil.copy(os.path.join(FX, f), P('proj', os.path.basename(f).replace('ecc83-pp', 'ecc83')))
for stem in ('ecc83', 'microwave', 'ampli_ht'): open(P('proj', stem + '.kicad_pro'), 'w').write('{}\n')
shutil.copy(os.path.join(REPO, 'test/mobile/pic.png'), P('proj/pic.png'))
shutil.copy(os.path.join(REPO, 'test/mobile/note.pdf'), P('proj/note.pdf'))
subprocess.run(['git', 'init', '-q', '-b', 'main'], cwd=P('proj'))
now = int(time.time())
seed = [{'$': 'ProjectCreated', 'id': 'p1', 'title': 'bench', 'root': P('proj'), 'at': now}]
for i, k in enumerate(kinds):
    seed += [{'$': 'ThreadCreated', 'id': 't%d' % i, 'project': 'p1', 'title': 'T%d %s' % (i, k), 'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': '', 'at': now + i},
             {'$': 'ThreadPinned', 'id': 't%d' % i, 'pinned': True, 'at': now + 50 + i}]
open(P('home/events.jsonl'), 'w').write(''.join(json.dumps(e) + '\n' for e in seed))

env = dict(os.environ)
for k in ['I3SOCK', 'DBUS_SESSION_BUS_ADDRESS', 'WAYLAND_DISPLAY', 'DISPLAY']: env.pop(k, None)
env.update(XDG_RUNTIME_DIR=RUN, LC_ALL='C', BACKPLANE_AGENTS=P('bin'), BACKPLANE_NO_UPDATE='1', SHELL='/bin/sh', HOME=P('fakehome'), XDG_CACHE_HOME=P('fakehome/.cache'),
           XDG_CONFIG_HOME=P('fakehome/.config'), XDG_DATA_HOME=P('fakehome/.local/share'), PATH=P('bin') + ':' + os.environ['PATH'], QT_QPA_PLATFORM='offscreen')
procs = []
def spawn(args, log, e=None, cwd=None):
    p = subprocess.Popen(args, env=e or env, cwd=cwd, stdout=open(P(log), 'ab'), stderr=subprocess.STDOUT, start_new_session=True); procs.append(p); return p
def cleanup(*_):
    for p in reversed(procs):
        try: os.killpg(p.pid, signal.SIGTERM)
        except Exception: pass
    time.sleep(0.5)
    for p in procs:
        try: os.killpg(p.pid, signal.SIGKILL)
        except Exception: pass
    shutil.rmtree(RUN, ignore_errors=True)
signal.signal(signal.SIGTERM, lambda *x: (cleanup(), sys.exit(1)))
if os.path.exists('/tmp/.X11-unix/X%d' % a.display): sys.exit('display %s is in use' % DISP)
try:
    spawn([HUB, '--home', P('home'), '--port', str(a.port), '--host', '127.0.0.1', '--no-tailscale', '--foreground'], 'hub.log', cwd=P('proj'))
    for _ in range(150):
        if subprocess.run(['curl', '-s', '-m1', '-o', '/dev/null', 'http://127.0.0.1:%d/hello' % a.port]).returncode == 0: break
        time.sleep(0.2)
    xenv = dict(env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(env)
    spawn([XV, DISP, '-screen', '0', '1600x1000x24', '-nolisten', 'tcp', '-xkbdir', '/usr/share/X11/xkb'], 'xvfb.log', xenv); time.sleep(2)
    open(P('i3.conf'), 'w').write('font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nipc-socket %s/i3.sock\n' % RUN)
    denv = dict(env, DISPLAY=DISP); spawn(['i3', '-c', P('i3.conf')], 'i3.log', denv); time.sleep(1)
    steps = [{'wait': 1500}]
    for i, k in enumerate(kinds):
        kind, opens = OPEN[k]
        steps += [{'select': i}] + json.loads(json.dumps(opens).replace('"P/', '"' + P('proj') + '/')) + [{'wait_settled': kind, 'tag': 'open:%d:%s' % (i, k), 'timeout_ms': 90000}]
    for r in range(a.rounds):
        for i, k in enumerate(kinds):
            steps += [{'mark': 'sw:%d:%d' % (r, i)}, {'select': i}, {'wait_settled': OPEN[k][0], 'tag': 'sw:%d:%d:%s' % (r, i, k), 'timeout_ms': 20000}]
    open(P('script.json'), 'w').write(json.dumps(steps))
    cenv = dict(denv, VK_ICD_FILENAMES=(sorted(glob.glob('/usr/share/vulkan/icd.d/lvp_icd*.json')) or ['/usr/share/vulkan/icd.d/lvp_icd.json'])[0], LP_NUM_THREADS='4',
                BACKPLANE_GPUI_ASSETS=ASSETS, BACKPLANE_GPUI_SIZE='1500x950')
    client = spawn([CLIENT, '--url', 'http://127.0.0.1:%d' % a.port, '--token-file', P('home/token'), '--script', P('script.json'), '--exit-after', '1800'], 'client.log', cenv)
    end = time.time() + 1800
    while time.time() < end and client.poll() is None:
        if any('"script_done"' in l for l in open(P('client.log'), errors='replace')): break
        time.sleep(1)
finally:
    cleanup()

ms = []
for l in open(P('client.log'), errors='replace'):
    if 'GPUI_METRIC ' in l:
        try: ms.append(json.loads(l.split('GPUI_METRIC ', 1)[1]))
        except Exception: pass
def stats(v):
    v = sorted(v)
    if not v: return {'n': 0}
    q = lambda p: v[min(len(v) - 1, max(0, int(-(-p * len(v) // 1)) - 1))]
    return {'n': len(v), 'p50': round(q(0.5), 1), 'p95': round(q(0.95), 1), 'max': round(v[-1], 1), 'mean': round(sum(v) / len(v), 1)}
marks = {m['name']: m['t_ms'] for m in ms if m.get('event') == 'mark'}
opened = {m['tag']: m['state'] for m in ms if m.get('event') == 'settled' and m.get('tag', '').startswith('open:')}
sw, per, timeouts, pics = [], {}, [], []
pending_pic = None
for m in ms:
    if m.get('event') == 'mark' and m['name'].startswith('sw:'): pending_pic = True
    if m.get('event') == 'input' and str(m.get('step', '')).startswith('select:') and pending_pic:
        pics.append(m['latency_ms']); pending_pic = None
    if m.get('event') == 'settled' and m.get('tag', '').startswith('sw:'):
        _, r, i, k = m['tag'].split(':')
        t0 = marks.get('sw:%s:%s' % (r, i))
        if t0 is None: continue
        if not m.get('settled'): timeouts.append(m['tag']); continue
        if int(r) == 0: continue  # the first round warms each thread's cache in the client; reported apart
        d = m['t_ms'] - t0; sw.append(d); per.setdefault(k, []).append(d)
first = [m['t_ms'] - marks['sw:0:%s' % m['tag'].split(':')[2]] for m in ms if m.get('event') == 'settled' and m.get('tag', '').startswith('sw:0:') and m.get('settled')]
res = {'kinds': kinds, 'rounds': a.rounds, 'opened': opened, 'switch_ms': stats(sw), 'first_round_ms': stats(first), 'picture_ms': stats(pics),
       'per_kind': {k: stats(v) for k, v in per.items()}, 'timeouts': timeouts}
json.dump(res, open(P('bench.json'), 'w'), indent=1)
print(json.dumps(res, indent=1))
