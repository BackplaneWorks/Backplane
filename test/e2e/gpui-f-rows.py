#!/usr/bin/env python3
"""Client-side rows of F05-F22 on Linux: the GPUI client in a private Xvfb with its own i3, a hub on a temp home with the stand-in `claude` (lib/standin_rows.py),
real X input through XTest (test/cef/xinput.py), a real clipboard (xclip). A check passes from what the hub logged, what the client reported (GPUI_METRIC lines) or pixels
on a screenshot; never from the driver's own say-so. Frame budgets are not judged here: llvmpipe is software rendering (see docs/e2e/MATRIX.md).
usage: gpui-f-rows.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT [PORT] [DISPLAY_N] [rows...]   -> OUT/rows.json, OUT/shots/*.png, one line per check
     F16-ibus runs only when named: it puts the client behind a private IBus (needs ibus-daemon), as on a GNOME or Ubuntu desktop.
env: ROWS_SCREEN (the screen and so the window, default 1440x900) XVFB (default ~/.cache/xvfb-root/usr/bin/Xvfb) XVFB_LIB (its libraries)"""
import os, sys, json, time, shutil, subprocess, tempfile, glob, re, signal
CLIENT, HUB, ASSETS, OUT = [os.path.abspath(a) for a in sys.argv[1:5]]
PORT = int(sys.argv[5]) if len(sys.argv) > 5 else 3891
N = int(sys.argv[6]) if len(sys.argv) > 6 else 77
ONLY = set(sys.argv[7:])
HERE = os.path.dirname(os.path.abspath(__file__)); REPO = os.path.abspath(os.path.join(HERE, '..', '..'))
XV = os.environ.get('XVFB') or (shutil.which('Xvfb') if not os.path.exists(os.path.expanduser('~/.cache/xvfb-root/usr/bin/Xvfb')) else os.path.expanduser('~/.cache/xvfb-root/usr/bin/Xvfb')); XLIB = os.environ.get('XVFB_LIB', os.path.expanduser('~/.cache/xvfb-root/usr/lib/x86_64-linux-gnu') if XV.startswith(os.path.expanduser('~/.cache/xvfb-root')) else '')
XIN = os.path.join(REPO, 'test/cef/xinput.py'); DISP = ':%d' % N
rows = []; procs = []
import threading, http.server
ORDER_SEEN = []
class OrderServer(http.server.BaseHTTPRequestHandler):  # a stand-in order server: the quote upload and the poll, recording every request; it has no pay or buy route
    def log_message(self, *a): pass
    def _send(self, code, obj):
        b = json.dumps(obj).encode(); self.send_response(code); self.send_header('content-type', 'application/json'); self.send_header('content-length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        n = int(self.headers.get('content-length') or 0); body = self.rfile.read(n) if n else b''; ORDER_SEEN.append(('POST', self.path, len(body)))
        self._send(200, {'id': 'q_rig1', 'token': 'tok-rig-1'}) if self.path.startswith('/v1/quotes') else self._send(404, {'error': 'no'})
    def do_GET(self):
        ORDER_SEEN.append(('GET', self.path, 0))
        self._send(200, {'status': 'quoted', 'currency': 'USD', 'total': 12.5, 'lines': [{'name': 'Board', 'qty': 5, 'total': 12.5}]}) if self.path.startswith('/v1/quotes/q_rig1') else self._send(404, {'error': 'no'})
order_srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), OrderServer); threading.Thread(target=order_srv.serve_forever, daemon=True).start()
def log(i, ok, ev):
    rows.append({'id': i, 'ok': bool(ok), 'ev': ev}); print(('ok   ' if ok else 'FAIL ') + i + ' ' + ev, flush=True)
shutil.rmtree(OUT, ignore_errors=True)
for d in ['home', 'proj', 'bin', 'fakehome/.cache', 'shots', 'proj/mech', 'proj/boards']: os.makedirs(os.path.join(OUT, d), exist_ok=True)
RUN = tempfile.mkdtemp(prefix='gr.'); os.chmod(RUN, 0o700)   # short: an i3 socket path over 107 bytes never draws
P = lambda *a: os.path.join(OUT, *a)
shutil.copy(os.path.join(HERE, 'lib/standin_rows.py'), P('bin/claude'))
for n in ['codex', 'grok', 'muse', 'opencode']:
    open(P('bin', n), 'w').write('#!/bin/sh\nexit 1\n')
for f in glob.glob(P('bin/*')): os.chmod(f, 0o755)
shutil.copy(os.path.join(REPO, 'test/files/fixtures/mesh/bracket.step'), P('proj/mech/bracket.step'))
for ext in ('kicad_pcb', 'kicad_sch'): shutil.copy(os.path.join(REPO, 'test/files/fixtures/plot/ecc83-pp.' + ext), P('proj/ecc83.' + ext))
open(P('proj/ecc83.kicad_pro'), 'w').write('{}\n')
open(P('proj/readme.txt'), 'w').write('rig fixture\n')
now = int(time.time())
seed = [{'$': 'ProjectCreated', 'id': 'p1', 'title': 'rows', 'root': P('proj'), 'at': now}] + [{'$': 'ThreadCreated', 'id': 't%d' % i, 'project': 'p1', 'title': 'Thread %d' % i, 'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': '', 'at': now + i} for i in (1, 2, 3)]
seed += [{'$': 'SettingSet', 'key': 'buy.t3', 'value': 't0', 'at': now + 3}, {'$': 'ModesSet', 'id': 't1', 'runtime': 'approval-required', 'interaction': 'default', 'model': '', 'at': now + 3}, {'$': 'ModesSet', 'id': 't2', 'runtime': 'full-access', 'interaction': 'plan', 'model': '', 'at': now + 3}]
# the sidebar shows only active threads (docs/ALWAYS-ON.md D11): the rows the trials press are pinned (a pin always shows), and t4 asks the person (Needs you)
seed += [{'$': 'ThreadPinned', 'id': 't%d' % i, 'pinned': True, 'at': now + 4} for i in (1, 2, 3)]
seed += [{'$': 'ThreadCreated', 'id': 't4', 'project': 'p1', 'title': 'Asks you', 'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': '', 'at': now + 5}, {'$': 'PendingChanged', 'thread': 't4', 'count': 1, 'at': now + 5}]
# The compact multi-select trial needs one visible, focused thread even on a short screen.
if ONLY == {'F06M'}:
    seed[:] = [e for e in seed if e.get('id') in ('p1', 't1')]
    os.environ['BP_MCP_CALLS_FILE'] = P('calls.json')
    options = [dict(label=l, description='Include in the review') for l in
               ['Power', 'Connectors', 'Routing', 'Sensors', 'Protection', 'Firmware', 'Enclosure']]
    question = dict(question='Which items should we check?', multi_select=True, options=options)
    with open(P('calls.json'), 'w') as f:
        json.dump([dict(name='ask_user', arguments=dict(questions=[question]))], f)
# a rows file of its own seeds more first: ROWS_SEED names a script that adds to `seed`
if os.environ.get('ROWS_SEED'): exec(open(os.environ['ROWS_SEED']).read())
open(P('home/events.jsonl'), 'w').write(''.join(json.dumps(e) + '\n' for e in seed))
env = dict(os.environ)
for k in ['I3SOCK', 'DBUS_SESSION_BUS_ADDRESS', 'WAYLAND_DISPLAY']: env.pop(k, None)
env.update(XDG_RUNTIME_DIR=RUN, LC_ALL='C', BACKPLANE_AGENTS=P('bin'), BACKPLANE_NO_UPDATE='1', SHELL='/bin/sh', FAKE_LOG=P('fake.log'), FAKE_SECS='600', HOME=P('fakehome'), XDG_CACHE_HOME=P('fakehome/.cache'),
           XDG_CONFIG_HOME=P('fakehome/.config'), XDG_DATA_HOME=P('fakehome/.local/share'), PATH=P('bin') + ':' + os.environ['PATH'], BACKPLANE_ORDER_SERVER='http://127.0.0.1:%d' % order_srv.server_address[1])
def spawn(args, log_name, e=None, cwd=None):
    p = subprocess.Popen(args, env=e or env, cwd=cwd, stdout=open(P(log_name), 'ab'), stderr=subprocess.STDOUT); procs.append(p); return p
def cleanup(*_):
    for p in procs:
        try: p.terminate()
        except Exception: pass
    shutil.rmtree(RUN, ignore_errors=True)
    json.dump({'rows': rows}, open(P('rows.json'), 'w'), indent=1)
signal.signal(signal.SIGTERM, lambda *a: (cleanup(), sys.exit(1)))
if os.path.exists('/tmp/.X11-unix/X%d' % N): sys.exit('display %s is in use' % DISP)
hub = spawn([HUB, '--home', P('home'), '--port', str(PORT), '--host', '127.0.0.1', '--no-tailscale', '--foreground'], 'hub.log', cwd=P('proj'))
for _ in range(100):
    if subprocess.run(['curl', '-s', '-m1', '-o', '/dev/null', 'http://127.0.0.1:%d/hello' % PORT]).returncode == 0: break
    time.sleep(0.2)
assert ('BACKPLANE_AGENTS=' + P('bin')) in open('/proc/%d/environ' % hub.pid).read().replace('\0', '\n'), 'hub is not running stand-in agents only'
xenv = dict(env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(env)
spawn([XV, DISP, '-screen', '0', os.environ.get('ROWS_SCREEN', '1440x900') + 'x24', '-nolisten', 'tcp', '-xkbdir', '/usr/share/X11/xkb'], 'xvfb.log', xenv); time.sleep(2)
open(P('i3.conf'), 'w').write('font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket %s/i3.sock\n' % RUN)
denv = dict(env, DISPLAY=DISP); spawn(['i3', '-c', P('i3.conf')], 'i3.log', denv); time.sleep(1)
cenv = dict(denv, VK_ICD_FILENAMES=(sorted(glob.glob('/usr/share/vulkan/icd.d/lvp_icd*.json')) or ['/usr/share/vulkan/icd.d/lvp_icd.json'])[0], LP_NUM_THREADS='2', BACKPLANE_GPUI_ASSETS=ASSETS, BACKPLANE_GPUI_RECTS='1', BACKPLANE_SAVE_TEST_FILE=P('saved.png'))
open(P('script.json'), 'w').write('[{"select":0},{"wait":3000000}]')
if 'F16-ibus' in ONLY:   # an input method between the keyboard and the client, on a bus and a home of its own
    bus = 'unix:path=' + os.path.join(RUN, 'bus')
    ienv = dict(denv, DBUS_SESSION_BUS_ADDRESS=bus, IBUS_ADDRESS_FILE=os.path.join(RUN, 'ibus'), GSETTINGS_BACKEND='memory')
    spawn(['dbus-daemon', '--session', '--nofork', '--address=' + bus], 'dbus.log', ienv); time.sleep(0.5)
    spawn(['ibus-daemon', '--xim', '--panel=disable'], 'ibus.log', ienv); time.sleep(3)
    subprocess.run(['ibus', 'engine', 'xkb:us::eng'], env=ienv, timeout=20)
    cenv['XMODIFIERS'] = '@im=ibus'
client = spawn([CLIENT, '--url', 'http://127.0.0.1:%d' % PORT, '--token-file', P('home/token'), '--script', P('script.json'), '--exit-after', '3000'], 'client.log', cenv)
time.sleep(6)
# ---- helpers
def xin(*a): subprocess.run(['python3', XIN, *map(str, a)], env=denv, check=False, timeout=30)
def shot(name):
    f = P('shots', name + '.png'); subprocess.run(['import', '-window', 'root', f], env=denv)
    # ImageMagick's `import` returned an all-black image of a red root on the aarch64 CI runner (Ubuntu 22.04's ImageMagick 6); xwd reads the same screen correctly
    try:
        from PIL import Image
        if shutil.which('xwd') and Image.open(f).convert('L').getextrema()[1] == 0:
            subprocess.run(['sh', '-c', 'xwd -root -silent | convert xwd:- "png:$1"', 'sh', f], env=denv, check=False)
    except Exception: pass
    return f
def clip_image(img): subprocess.Popen(['xclip', '-selection', 'clipboard', '-t', 'image/png', '-i', img], env=denv)
def metrics(): return [json.loads(l.split('GPUI_METRIC ', 1)[1]) for l in open(P('client.log'), errors='replace') if 'GPUI_METRIC ' in l]
def rects():
    r = {}
    for m in metrics():
        if m.get('event') == 'layout': r.update(m.get('rects', {}))
    return r
def ctrls():
    c = {}
    for m in metrics():
        if m.get('event') == 'controls':
            c = {x['id']: x for x in m.get('controls', [])} if m.get('controls') else c
    return c
def probes():
    r = {}
    for m in metrics():
        if m.get('event') == 'probes': r = {x['id']: x for x in m.get('rects', [])}
    return r
def events():
    out = []
    for l in open(P('home/events.jsonl'), errors='replace'):
        try: out.append(json.loads(l))
        except Exception: pass
    return out
def until(f, s=15):
    end = time.time() + s
    while time.time() < end:
        if f(): return True
        time.sleep(0.2)
    return bool(f())
def click_ctl(cid):
    c = ctrls().get(cid)
    if not c: return False
    r = c['rect']; xin('click', int(r['x'] + r['w'] / 2), int(r['y'] + r['h'] / 2)); return True
def px(name):
    from PIL import Image
    return Image.open(P('shots', name + '.png')).convert('RGB')
def differs(a, b, box=None):
    from PIL import ImageChops
    if box: a, b = a.crop(box), b.crop(box)
    return ImageChops.difference(a, b).getbbox() is not None
def want(i):
    return not ONLY or i in ONLY
exec(open(os.environ.get('ROWS_FILE') or os.path.join(HERE, 'gpui-f-rows.rows.py')).read())
cleanup()
sys.exit(0)
