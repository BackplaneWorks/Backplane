#!/usr/bin/env python3
"""The size matrix for the Android app (docs/e2e/SIZES.md): one run per (size, orientation, font scale) on an emulator, each walking the screens in android_scenarios.json,
judging the view tree (`uiautomator dump --windows`) with android_check.py and keeping a screenshot per screen. Findings have check.py's shape, so the report is the desktop's.
usage: android.py --out DIR [--serial emulator-5586] [--apk APK] [--hub backplane-hub] [--fixture fixture.json] [--sizes small,regular,..] [--orient portrait,landscape]
                  [--font 0.85,1.0,1.3] [--only scenario,..] [--quick] [--shard i/n] [--allow-known] [--pkg dev.backplane.mobile.gpui] [--scheme bpgpui]
  The emulator is the caller's (scripts/android-emu.sh start, or reactivecircus/android-emulator-runner in CI); this changes `wm size`, `wm density`, the rotation and
  `font_scale` of it and puts all four back. With --hub it starts the fixture hub (android-fixture.mjs: stand-in agents, temp home) and stops it; with --fixture it uses a running one.
  --apk is installed when given. The hub is reached as 10.0.2.2 (the emulator's name for this machine).
Writes OUT/<size>-<orient>-f<font>/{shots/*.png,findings.json,trees/*.xml}, OUT/report.json, OUT/report.md, OUT/contact-<size>.png. Exit 1 when a finding is new (not in android-known.json)."""
import os, sys, re, json, time, shutil, subprocess, argparse, glob, urllib.request, tempfile
HERE = os.path.dirname(os.path.abspath(__file__)); REPO = os.path.abspath(os.path.join(HERE, '..', '..', '..'))
sys.path.insert(0, HERE)
import android_check as ck
from xml.etree.ElementTree import ParseError

ap = argparse.ArgumentParser()
ap.add_argument('--out', required=True); ap.add_argument('--serial', default=os.environ.get('ANDROID_SERIAL', 'emulator-5554')); ap.add_argument('--apk', default='')
ap.add_argument('--hub', default=''); ap.add_argument('--fixture', default=''); ap.add_argument('--port', type=int, default=3883)
ap.add_argument('--sizes', default=''); ap.add_argument('--orient', default=''); ap.add_argument('--font', default='0.85,1.0,1.3'); ap.add_argument('--only', default='')
ap.add_argument('--quick', action='store_true', help='regular portrait 1.0 and small portrait 1.3'); ap.add_argument('--shard', default='')
ap.add_argument('--pages', type=int, default=4, help='scroll coverage in viewports, plus bounded probes for Home, Project and cut actions'); ap.add_argument('--allow-known', action='store_true'); ap.add_argument('--pkg', default='dev.backplane.mobile.gpui'); ap.add_argument('--scheme', default='bpgpui')
ap.add_argument('--adb', default=os.environ.get('ADB') or shutil.which('adb') or os.path.expanduser('~/Android-sdk-writable/platform-tools/adb'))
A = ap.parse_args()
OUT = os.path.abspath(A.out); os.makedirs(OUT, exist_ok=True)
SZ = json.load(open(os.path.join(HERE, 'sizes.json')))['phones']; SC = json.load(open(os.path.join(HERE, 'android_scenarios.json')))['scenarios']
KNP = os.path.join(HERE, 'android-known.json'); KNOWN = json.load(open(KNP)) if os.path.exists(KNP) else {}
scen_all = [s for s in SC if not A.only or s['name'] in A.only.split(',')]
sizes = [s for s in SZ['android'] if not A.sizes or s['name'] in A.sizes.split(',')]
orients = [o for o in SZ['orientations'] if not A.orient or o in A.orient.split(',')]
fonts = [float(f) for f in A.font.split(',')]
combos = [(s, o, f) for s in sizes for o in orients for f in fonts]
if A.quick: combos = [c for c in combos if (c[0]['name'], c[1], c[2]) in (('regular', 'portrait', 1.0), ('small', 'portrait', 1.3))]
if A.shard:
    i, n = map(int, A.shard.split('/')); combos = [c for k, c in enumerate(combos) if k % n == i]

def adb(*a, t=60, text=True):
    r = subprocess.run([A.adb, '-s', A.serial, *a], capture_output=True, text=text, timeout=t)
    return r.stdout if text else r.stdout
def sh(c, t=60): return adb('shell', c, t=t)
def dump(attempts=4, timeout=60):
    for k in range(attempts):
        x = adb('exec-out', 'uiautomator', 'dump', '--windows', '/dev/tty', t=timeout)
        if x and '<displays' in x and '</displays>' in x: return x[x.index('<?xml'):x.rindex('</displays>') + len('</displays>')] if '<?xml' in x else x[x.index('<displays'):x.rindex('</displays>') + 11]
        if k + 1 < attempts: time.sleep(0.8)
    return ''
def shot(path):
    b = subprocess.run([A.adb, '-s', A.serial, 'exec-out', 'screencap', '-p'], capture_output=True, timeout=60).stdout
    if b[:4] != b'\x89PNG': raise OSError('no PNG from screencap')
    with open(path, 'wb') as f: f.write(b)

STATE = {'size': None, 'dpi': 160}
def tree(**opts):
    x = dump(**opts)
    return x, (ck.parse(x, A.pkg, STATE['dpi'], STATE['size']) if x else None)
def app_nodes(t):
    return [n for w in t['windows'] if w['pkg'] == A.pkg for n in w['nodes']] if t else []
def visible(n):
    l, top, r, bottom = n['b']
    return r > l and bottom > top

def find(t, rx, project_row=False):
    for w in reversed(t['windows'] if t else []):
        if w['pkg'] != A.pkg: continue
        for n in reversed(w['nodes']):
            if not visible(n): continue
            if rx == 'EditText':
                if n.get('edit'): return n
                continue
            if not n['text'] or not re.search(rx, n['text']): continue
            # Focus also has a project icon and a clickable project chip on each unread thread.
            if project_row and (n['click'] or not n['cls'].endswith('.TextView') or
                                n['parent'] is None or not w['nodes'][n['parent']]['click']): continue
            return n

def hub_picker(t):
    # The machine name changes. Its clickable row starts with the Backplane logo.
    for w in t['windows'] if t else []:
        if w['pkg'] != A.pkg: continue
        nodes = w['nodes']
        for logo in nodes:
            if logo['text'] != 'Backplane' or logo['cls'].endswith('.TextView') or logo['parent'] is None: continue
            row = nodes[logo['parent']]
            if row['click'] and visible(row): return row

def tap_node(n, t=60): sh('input tap %d %d' % ((n['b'][0] + n['b'][2]) // 2, (n['b'][1] + n['b'][3]) // 2), t=t)
def foreground():
    return A.pkg in sh('dumpsys activity activities | grep -m1 topResumedActivity')
def launch():
    sh('monkey -p %s -c android.intent.category.LAUNCHER 1' % A.pkg); time.sleep(2.5)

PENDING_LINK = [None, 0.0]
def clear_pending_link():
    PENDING_LINK[0], PENDING_LINK[1] = None, 0.0
def hub_link():
    # Reuse an unconsumed invitation across pairing retries so transient emulator dialogs (e.g. ANR) never exhaust the hub's open-invitation limit.
    if PENDING_LINK[0] and time.monotonic() - PENDING_LINK[1] < 300:
        return PENDING_LINK[0]
    req = urllib.request.Request('http://127.0.0.1:%d/auth/invitations' % A.port, method='POST', headers={'Authorization': 'Bearer ' + FX['token']})
    link = json.loads(urllib.request.urlopen(req, timeout=10).read())['link']
    url = link.replace('127.0.0.1', '10.0.2.2').replace('localhost', '10.0.2.2')
    PENDING_LINK[0], PENDING_LINK[1] = url, time.monotonic()
    return url
def dismiss_anr(t):
    """Dismiss Android system ANR dialogs (e.g. 'Pixel Launcher isn't responding') that can appear on slow CI emulators."""
    for w in reversed(t['windows'] if t else []):
        if w['pkg'] == A.pkg: continue
        if not any("isn't responding" in n['text'] for n in w['nodes']): continue
        btn = next((n for n in w['nodes'] if n['click'] and visible(n) and (
            n['text'] in ('Close app', 'Wait') or n['rid'] in ('android:id/aerr_close', 'android:id/aerr_wait'))), None)
        if not btn:
            btn = next((n for n in w['nodes'] if n['click'] and visible(n)), None)
        if btn:
            tap_node(btn); time.sleep(1.0)
        else:
            sh('input keyevent KEYCODE_BACK'); time.sleep(1.0)
        return True
    return False
def open_link(kind, arg=None):
    u = '%s://%s' % (A.scheme, kind) + ('?url=' + urllib.parse.quote(arg, safe='') if arg else '')
    sh("am start -W -a android.intent.action.VIEW -d '%s' %s" % (u, A.pkg)); time.sleep(1.5)

def settle(fast=False):
    """wait until two dumps agree (an animation or a load has ended).
    Returns (xml, witness_tree): witness_tree is None when settled (or single dump), or the
    preceding parsed tree when tries ran out so capture() can reject transient single-frame
    mid-scroll overlaps while still failing persistent overlaps."""
    if not fast: return dump(), None
    prev_k = prev_t = witness = None
    x = ''
    for _ in range(8):
        x = dump()
        if not x:
            if prev_k == '': return '', None
            witness, prev_k, prev_t = prev_t, '', None
            time.sleep(0.15)
            continue
        # Compare app-window structure (ignoring status bar clock and per-dump window ids) so
        # streaming captures settle inside the quiet interval between stand-in appends instead of
        # accepting a torn mid-scroll uiautomator dump where two LazyColumn items share bounds.
        try:
            t = ck.parse(x, A.pkg, STATE['dpi'], STATE['size'])
            k = page_key(t)
        except (ParseError, ValueError):
            t, k = None, None
        if k and k == prev_k: return x, None
        witness, prev_k, prev_t = prev_t, k, t
        time.sleep(0.15)
    return x, witness

def keyboard_up():
    return 'mInputShown=true' in sh('dumpsys input_method | grep mInputShown')

def home_snapshot():
    # Bound each navigation sample. A failed read is no reason to press Back
    # or to repeat a gesture on the basis of the previous tree.
    try: return tree(attempts=1, timeout=10)[1]
    except (ParseError, subprocess.TimeoutExpired): return None

def hub_menu(t):
    return find(t, '^(Add a hub\u2026?|Terminals)$')

def home_toolbar(t):
    # The picker has its own scroller. The toolbar can still be visible behind it.
    if not t or sum(w['pkg'] == A.pkg for w in t['windows']) != 1: return None
    if not hub_menu(t) and find(t, '^Settings$') and find(t, '^Search$'): return hub_picker(t)

def to_home():
    """Unwind the IME, dialogs, viewer, thread and project. Home's tabs can be offscreen."""
    for _ in range(7):
        if keyboard_up():
            sh('input keyevent KEYCODE_BACK'); time.sleep(0.6); continue
        t = home_snapshot()
        if home_toolbar(t): return t
        if not foreground(): launch(); continue
        if not app_nodes(t): continue
        sh('input keyevent KEYCODE_BACK'); time.sleep(0.8)
    return None

# The fixed toolbar and banner can leave just 163 dp for Home in landscape.
# Five drags can still leave the folder below the first screen.
HOME_STEPS = 14

def home_list(t):
    # The LazyColumn is a sibling of the hub switch. If Compose exposes
    # only a plain View, identify it by its Home rows, never by position alone.
    hub = home_toolbar(t)
    if not hub: return None
    w, = [w for w in t['windows'] if w['pkg'] == A.pkg]
    nodes = w['nodes']
    candidates = [n for n in nodes if n['enabled'] and visible(n) and 'Horizontal' not in n['cls']
                  and n['b'][3] > hub['b'][3]]
    # A nested scrollable row can enter the tree mid-swipe. Only the
    # outer Home list shares the toolbar's parent.
    lists = [n for n in candidates if n['scroll'] and n['parent'] == hub['parent']]
    if not lists:
        groups = set()
        for label in nodes:
            if label['text'] not in ('Crew', 'Focus', 'Projects', 'proj'): continue
            n = label
            while n['parent'] is not None and n['parent'] != hub['parent']: n = nodes[n['parent']]
            groups.add(n['i'])
        lists = [n for n in candidates if n['parent'] == hub['parent'] and not n['click']
                 and n['kids'] and n['i'] in groups]
    if len(lists) != 1: return None
    view, = lists
    l, top, r, bottom = view['b']
    left, y, right, base = w['b'] if visible(w) else [0, 0, *t['win']]
    width, height = t['win']
    l, top = max(l, left, 0), max(top, y, hub['b'][3], 0)
    r, bottom = min(r, right, width), min(bottom, base, height)
    # A drag in a sliver of list can register as a tap.
    if min(r - l, bottom - top) >= ck.MIN_DP * t['dpi'] / 160:
        return dict(view, b=[l, top, r, bottom])

TABS = ('Crew', 'Focus', 'Projects')
def home_tab(t, name):
    # One switch at the top of Home's list; it scrolls away with the list. The open tab cannot be pressed, as a
    # section's heading with the same word cannot, so a tab is known by the two others beside it.
    for w in t['windows'] if t else []:
        if w['pkg'] != A.pkg: continue
        groups = {}
        for n in w['nodes']:
            if n['text'] in TABS and visible(n) and n['parent'] is not None:
                groups.setdefault(w['nodes'][n['parent']]['parent'], {})[n['text']] = n
        for g in groups.values():
            if len(g) == len(TABS): return g[name]

def locate_tab(name, home):
    for k in range(HOME_STEPS):
        t = home if not k and home else home_snapshot()
        if not home_toolbar(t): continue
        n = home_tab(t, name)
        if n: return n
        view = home_list(t)
        if view: drag_list(view, down=True); time.sleep(0.3)

def locate_project(rx, home):
    # A repeat visit is navigation only. Never swipe a popup or tap a
    # thread's project subtitle if the screen changed during a gesture.
    prev, stalls, missed = None, 0, 0
    back = recovering = unwound = False
    for k in range(HOME_STEPS + 1):
        t = home if not k and home else home_snapshot()
        view = home_list(t)
        n = find(t, rx, project_row=True) if view else None
        if not view:
            missed += 1
            if missed == 1:
                nodes = app_nodes(t)
                print('   Home list lost at sample %d: nodes=%d toolbar=%s back=%s scroll=%s' %
                      (k + 1, len(nodes), bool(home_toolbar(t)), bool(find(t, '^Back$')),
                       [a['b'] for a in nodes if a['scroll']]), flush=True)
            if missed >= 4 or k == HOME_STEPS: break
            if hub_menu(t) and foreground():
                sh('input keyevent KEYCODE_BACK'); time.sleep(0.8)
            elif (prev is not None and not unwound and not home_toolbar(t) and
                  find(t, '^Back$') and foreground()):
                # The gesture opened a row. Unwind once, then require a
                # fresh Home snapshot before any further swipe or tap.
                sh('input keyevent KEYCODE_BACK'); time.sleep(0.8)
                unwound, back, prev, stalls = True, False, None, 0
            continue
        missed = 0
        if n:
            row = app_nodes(t)[n['parent']]
            # The last row can end exactly at the viewport bottom. Its
            # label is inset, so a label at either edge can be a sliver.
            l, top, r, bottom = view['b']
            x1, y1, x2, y2 = n['b']
            if (row['parent'] == view['i'] and row['enabled'] and n['enabled'] and
                    max(l, row['b'][0]) <= x1 < x2 <= min(r, row['b'][2]) and
                    row['b'][1] <= y1 < y2 <= row['b'][3]):
                if top < y1 and y2 < bottom: return n
                back = y1 <= top
        if k == HOME_STEPS: break
        key = page_key(t)
        stalls = stalls + 1 if key == prev else 0
        prev = key
        # Retry a missed swipe with overlap. At the end we may have gone
        # past the folder. Search back until its section comes into view.
        if stalls >= 2:
            if recovering: break
            recovering, stalls = True, 0
            if not n: back = True
        if back and not n and any(a['text'] in ('Crew', 'Projects') and visible(a) and a['b'][1] >= view['b'][1] for a in app_nodes(t)): back = False
        # Follow the audited Home walk in portrait. On a short landscape
        # list keep the longer reach needed to get past the unread rows.
        landscape = t['win'][0] > t['win'][1]
        drag_list(view, down=back, careful=not landscape and not n and cut_action(t, 'bottom'),
                  seek=landscape and not (n or stalls or recovering or unwound))
        time.sleep(0.3)
    print('   Home lookup %s after %d samples: menu=%s list=%s row=%s stalls=%d' %
          (rx, k + 1, bool(hub_menu(t)), view and view['b'], n and n['b'], stalls), flush=True)

def locate_home(rx, project_row, approach, home=None):
    if approach is None: return locate_project(rx, home)
    prev, stalls = None, 0
    for k in range(HOME_STEPS + 1):
        _, t = settled_page()
        key = page_key(t)
        if key != prev: approach.append(t)
        n = find(t, rx, project_row)
        if n: return n
        view = vertical_list(t)
        stalls = stalls + 1 if key == prev else 0
        if stalls >= 2 or k == HOME_STEPS: return None
        prev = key
        # The reveal itself can start midway through the list.
        if view:
            back = not project_row or (not k and cut_action(t, 'top'))
            drag_list(view, down=back, careful=cut_action(t, 'bottom'))
        time.sleep(0.3)

THREAD_STEPS = 20

def locate_thread(rx, unfold_rx, project_rx=None, tap=True):
    # Walk the project page's thread list with overlapping in-list drags instead of a
    # 300 ms full-screen fling (which can skip middle rows on small portrait f1.3 where
    # the list is 356 dp >= H/2 and each row is ~151 dp tall). Reverse only when the
    # list reaches Goal and notes or stalls at an end, rather than blindly rewinding at k == 4.
    unfolded = False
    retried_project = False
    home_seen = 0
    back = False
    reversed_once = False
    prev = None
    stalls = 0
    t = view = fold = None
    for k in range(THREAD_STEPS):
        t = tree()[1]
        if t and dismiss_anr(t): t = tree()[1]
        if not t:
            time.sleep(0.5)
            continue
        # If the previous tap on the project row was swallowed (e.g. by a fling on
        # Home), require two consecutive Home samples before re-tapping so a merely
        # slow navigation never gets a double-tap inside the project list.
        if home_toolbar(t):
            home_seen += 1
            if home_seen < 2:
                time.sleep(0.8)
                continue
            if project_rx and not retried_project:
                retried_project = True
                home_seen = 0
                print('   Project tap stayed on Home before %s; retrying %s' % (rx, project_rx), flush=True)
                proj = locate_project(project_rx, t)
                if proj:
                    tap_node(proj)
                    time.sleep(1.0)
                    prev, stalls = None, 0
                    continue
            break
        home_seen = 0
        view = vertical_list(t)
        key = page_key(t)
        n = find(t, rx)
        if n:
            if not tap or not view: return n
            _, top, _, bottom = view['b']
            _, y1, _, y2 = n['b']
            if (top < y1 and y2 < bottom) or y2 <= top or y1 >= bottom: return n
            stalls = stalls + 1 if key == prev else 0
            prev = key
            if stalls >= 2: return n
            back = y1 <= top
            drag_list(view, down=back, careful=True)
            time.sleep(0.5)
            continue
        fold = not unfolded and find(t, unfold_rx)
        # Compose remembers an expanded Done fold across visits. If its heading is at
        # the bottom, scroll to see what follows before toggling it. A closed fold
        # in the fixture is immediately followed by the project's notes.
        below = next((m['text'] for m in app_nodes(t) if m['i'] > fold['i'] and m['text']), None) if fold else None
        if below in ('Goal and notes', 'README'):
            tap_node(fold)
            unfolded = True
            back = reversed_once = False
            prev, stalls = None, 0
            time.sleep(0.6)
            continue
        if not view and find(t, '^Loading'):
            time.sleep(0.6)
            continue
        stalls = stalls + 1 if key == prev else 0
        prev = key
        # Goal and notes is always the last item in ProjectPageScreen; reverse even if
        # a row's relative age text ticked (e.g. 23m -> 24m) and broke exact page_key equality.
        at_bottom = not back and bool(find(t, '^Goal and notes$'))
        if at_bottom or stalls >= 2:
            if reversed_once: break
            reversed_once = True
            back = not back
            stalls = 0
        advance_threads(t, down=back, view=view)
        time.sleep(0.5)
    title = toolbar_title(t)
    print('   Thread lookup %s after %d samples: toolbar=%s list=%s fold=%s unfolded=%s stalls=%d' %
          (rx, k + 1, title and title['text'], view and view['b'],
           bool(fold), unfolded, stalls), flush=True)
    return None

def locate(st, approach=None, home=None, project_rx=None):
    rx = st.get('tap') or st.get('reveal')
    if st.get('project_row') or approach is not None: return locate_home(rx, st.get('project_row'), approach, home)
    if st.get('unfold'): return locate_thread(rx, st['unfold'], project_rx, tap='tap' in st)
    for k in range(10):
        t = home if not k and home else tree()[1]
        if t and dismiss_anr(t): t = tree()[1]
        n = hub_picker(t) if st.get('hub_picker') else find(t, rx)
        if n: return n
        if k == 4:
            for _ in range(3): swipe_down(); time.sleep(0.3)
        else: swipe_up()
        time.sleep(0.6)

def advance_threads(t, down=False, view=None):
    # Always drag strictly inside the project page's vertical thread list with
    # overlapping steps (even when the list is taller than H/2, e.g. 356 dp on
    # small portrait f1.3 where rows are 151 dp tall and swipe_up flings past them).
    node = view or vertical_list(t)
    if node:
        drag_list(node, down=down)
        return
    if down: swipe_down()
    else: swipe_up()

def toolbar_title(t):
    # The toolbar title sits outside any scrolling container at the top of the window.
    # DBar uses zIndex(1f) so scrolled items never occlude top-bar buttons, which places
    # DBar after zIndex=0 siblings in Compose's uiautomator XML tree; pick the leftmost
    # visible non-scrolling TextView in the topmost horizontal band.
    if not t or sum(w['pkg'] == A.pkg for w in t['windows']) != 1: return None
    w, = [w for w in t['windows'] if w['pkg'] == A.pkg]
    nodes = w['nodes']
    headers = [
        n for n in nodes
        if n['cls'].endswith('.TextView') and visible(n)
        and not any(nodes[a]['scroll'] for a in ck._anc(w, n['i']))
    ]
    if not headers: return None
    top = min(headers, key=lambda n: (n['b'][1], n['b'][0], n['i']))
    band = [n for n in headers if n['b'][1] < top['b'][3]]
    return min(band, key=lambda n: (n['b'][0], n['b'][1], n['i']))

def on_thread(t, title):
    header = toolbar_title(t)
    return header is not None and header['text'] == title

def run_steps(sc, attempt, approach, home=None):
    project_rx = None
    for i, st in enumerate(sc['steps']):
        if 'tab' in st:
            n = locate_tab(st['tab'], home if i == 0 else None)
            if not n: return 'control not found: tab ' + st['tab']
            tap_node(n); time.sleep(0.3)
        elif 'tap' in st or 'reveal' in st or 'hub_picker' in st:
            if sc.get('composer') and st.get('tap') in ('EditText', '^Send$'):
                # Check the same snapshot we tap, before typing and again after hiding the IME.
                _, t = tree()
                if not on_thread(t, sc['composer']): raise ValueError('expected ' + sc['composer'])
                field = find(t, 'EditText')
                want = attempt.get('sample', '')
                if not field or field['value'] != want:
                    got = field['value'] if field else None
                    raise ValueError('unexpected draft (got %r, want %r)' % (got, want))
                if find(t, '^working$') or find(t, '^Stop$') or not find(t, '^Send$'): raise ValueError('composer not idle')
                n = find(t, st['tap'])
                if st['tap'] == '^Send$': attempt['sent'] = True
            else:
                reveal = 'reveal' in st and sc['name'] in ('home', 'bench')
                # to_home just read this tree. Use it for the first tap only,
                # never after another step or instead of settling a reveal.
                n = locate(st, approach if reveal else None, home if i == 0 else None, project_rx=project_rx)
            if not n: return 'control not found: ' + (st.get('tap') or st.get('reveal') or 'hub picker')
            if 'reveal' not in st: tap_node(n)
            if st.get('project_row') and 'tap' in st: project_rx = st['tap']
            elif st.get('unfold'): project_rx = None
            time.sleep(0.3)
        elif 'wait' in st: time.sleep(st['wait'] / 1000)
        elif 'type' in st:
            # Wait for the soft keyboard to finish opening after tapping EditText so slow
            # software-rendered emulators (e.g. large landscape 1440x3120) do not drop leading
            # keystrokes during IME startup and compactIme recomposition.
            for _ in range(12):
                if keyboard_up(): break
                time.sleep(0.25)
            time.sleep(0.3)
            attempt['sample'] = st['type']
            attempt['typed'] = True
            text = st['type'].replace("'", '')
            # Chunk long strings so slow software-rendered emulators drain Compose/IME key events cleanly.
            for off in range(0, len(text), 16):
                sh("input text '%s'" % text[off:off + 16].replace(' ', '%s'))
                if off + 16 < len(text): time.sleep(0.25)
            time.sleep(0.8)
        elif 'hide_keyboard' in st:
            if sc.get('composer') and attempt.get('typed'):
                # Wait for in-flight `input text` characters to reach the EditText before
                # KEYCODE_BACK dismisses the IME on slow high-resolution emulators. Never stop
                # early on two identical partial snapshots: keep polling for exact equality until
                # the bounded deadline expires, capping every dump timeout to the remaining budget.
                want = attempt.get('sample', '')
                deadline = time.monotonic() + 4.0
                for k in range(8):
                    rem = deadline - time.monotonic()
                    if rem <= 0: break
                    try: _, t = tree(attempts=1, timeout=rem)
                    except (ParseError, subprocess.TimeoutExpired): t = None
                    field = find(t, 'EditText') if t else None
                    if field and field['value'] == want: break
                    rem = deadline - time.monotonic()
                    if k == 7 or rem <= 0: break
                    time.sleep(min(0.4, rem))
            if keyboard_up(): sh('input keyevent KEYCODE_BACK'); time.sleep(0.8)
        elif 'link' in st: open_link('pair', hub_link())
    return None

def cleanup(sc, attempt):
    # Only act on our thread. Poll fresh snapshots even if settle or the screenshot failed.
    # Limit both the poll count and the time ADB can spend inside this cleanup.
    deadline = time.monotonic() + 20
    remaining = lambda: max(0.1, deadline - time.monotonic())
    need_stop = attempt.get('sent')
    stop_rx = sc['after'][0]['tap'] if need_stop else '^Stop$'
    deleted = False
    error = 'could not verify ' + sc['composer']
    for k in range(6):
        if k: time.sleep(0.4)
        if time.monotonic() >= deadline: break
        try: _, t = tree(attempts=1, timeout=remaining())
        except ParseError: continue
        if not on_thread(t, sc['composer']): continue
        stop = find(t, stop_rx)
        if stop:
            if need_stop:
                tap_node(stop, t=remaining())
                need_stop = False
            error = 'Stop did not disappear'
            continue
        if find(t, '^working$') or not find(t, '^Send$'):
            error = 'waiting for idle composer with Send'
            continue
        field = find(t, 'EditText')
        if not field or field['value'] is None:
            error = 'cannot verify empty composer'
            continue
        if need_stop:
            # Send could be late or have missed. Never count the pre-send state as success.
            error = 'Stop never appeared'
            if k < 3 or not field['value']: continue
        if not field['value']: return None
        if deleted:
            error = 'draft not cleared'
            continue
        sample = attempt.get('sample', '')
        it = iter(sample)
        ours = field['value'] == sample or (attempt.get('typed') and all(ch in it for ch in field['value']))
        if not ours: return 'unexpected or unfocused draft'
        if not field['focused']:
            tap_node(field, t=remaining())
            error = 'unexpected or unfocused draft'
            continue
        n = len(field['value'])
        sh('input keyevent KEYCODE_MOVE_END ' + ' '.join(['KEYCODE_DEL'] * n + ['KEYCODE_FORWARD_DEL'] * n), t=remaining())
        deleted = True
        error = 'draft deletion not verified'
    return error

def swipe_down():
    W, H = STATE['size']; sh('input swipe %d %d %d %d 300' % (W // 2, H * 0.55, W // 2, H * 0.95))   # inside the list: a drag that starts on the header does not scroll it
def swipe_up():
    W, H = STATE['size']; sh('input swipe %d %d %d %d 300' % (W // 2, H * 0.8, W // 2, H * 0.4))   # from 0.9 of a 640 dp screen it starts under a page's scroller (Settings: its bottom padding and the nav bar)

def page_key(t):
    return [(n['cls'], n['rid'], n['text'], n['b'], n['parent'], n['click'], n['enabled'], n['scroll'])
            for n in app_nodes(t)]   # ignore the status bar clock and per-dump window ids

def settled_page():
    # A single dump can catch a fling or a late list update, even after the
    # gesture has returned. Never use a moving frame as a size witness.
    prev = None
    tries, dismissed = 0, 0
    t = None
    while tries < 4:
        x, t = tree(attempts=1, timeout=10)
        if t and dismissed < 2 and dismiss_anr(t):
            dismissed += 1
            prev = None
            continue
        key = page_key(t)
        if key and key == prev: return x, t
        prev = key
        tries += 1
    if not t: raise ValueError('no view tree')
    if not prev: raise ValueError('no window of %s in last dump' % A.pkg)
    raise ValueError('scroll page did not settle')

def vertical_list(t):
    return next((n for n in app_nodes(t) if n['scroll'] and 'Horizontal' not in n['cls'] and visible(n)), None)

def drag_list(node, down=False, careful=False, seek=False):
    l, top, r, bottom = node['b']
    x = (l + r) // 2
    # Keep both ends inside the actual list. Leave overlap for matching
    # rows and limit release speed (especially on high-density screens).
    # On repeat visits just locating the fixture folder near the end of
    # Home, we can cover most of the list. Never do this during an audit.
    margin = 0.10 if seek else 0.30 if careful else 0.25
    inset = max(1, int((bottom - top) * margin))
    start, end = bottom - inset, top + inset
    distance_dp = (start - end) * 160 / STATE['dpi']
    ms = max(450, round(1000 * distance_dp / 400))
    if down: start, end = end, start
    sh('input swipe %d %d %d %d %d' % (x, start, x, end, ms))

def pair_at_top(t):
    title, form = find(t, '^Pair your computer$'), vertical_list(t)
    # The form has top padding. A title clipped against the scroller is not the top.
    return title and (not form or title['b'][1] > form['b'][1])

def pair_top(x, t, approach):
    # Reaching the toggle on a short screen can already have scrolled the form.
    # Rewind the expanded form, keeping this dump as page one.
    for _ in range(3):
        if not t or pair_at_top(t): break
        approach.append(t)
        form = vertical_list(t)
        if form: drag_list(form, down=True)
        else: swipe_down()
        time.sleep(0.2)
        prev = page_key(t)
        x, t = settled_page()
        if page_key(t) == prev: break
    return x, t

def short_code_fields(t):
    # The link field precedes the toggle. On the last page both can be above the viewport.
    toggle, connect = find(t, '^Type a short code$'), find(t, '^Connect$')
    if not toggle and (find(t, '^Paste$') or not connect): return False
    return len({tuple(n['b']) for n in app_nodes(t) if n['edit'] and n['enabled'] and visible(n)
                and (not toggle or n['i'] > toggle['i']) and (not connect or n['i'] < connect['i'])}) >= 2

def next_page(sc, t):
    node = vertical_list(t)
    if sc['name'] == 'thread-viewer':
        # Files is a LazyColumn below the path, sometimes exposed as a plain View.
        nodes = app_nodes(t)
        node = next((b for a, b in zip(nodes, nodes[1:]) if a['text'] == '/' and visible(b)), node)
        readme = find(t, '^readme[.]txt$')
        if not node or (not node['scroll'] and readme and readme['b'][3] < node['b'][3]): return False
    if node: drag_list(node, careful=cut_action(t, 'bottom')); return True
    if sc['name'] == 'pair-start' and t['win'][0] < t['win'][1]: return False
    swipe_up()
    return True

def cut_action(t, edge):
    return any(ck.touch_edge(t, w, n) == edge for w in t['windows'] if w['pkg'] == A.pkg for n in w['nodes'])

def capture_page(sc):
    x, t = settled_page()
    if sc['name'] == 'settings-improvements':
        # The prompt can scroll away, but the title stays above the form.
        # About also has an Improvements row inside its scroller.
        title, form = toolbar_title(t), vertical_list(t)
        if not title or title['text'] != 'Improvements' or (form and title['b'][3] > form['b'][1]):
            raise ValueError('expected Improvements toolbar')
    return x, t

def walk(sc, pages):
    t = pages[-1]
    # Bench can start at the very end after Home. Keep the actual folder
    # snapshot and get a preceding overlap for a clipped first row.
    view = vertical_list(t)
    back = len(pages) == 1 and cut_action(t, 'top')
    if view and sc['name'] == 'bench':
        # A full-height box crossing the top is still not a witness if the
        # next drag cuts it. Get an actual exposure before moving forward.
        _, items = ck.scroll_items(t)
        crossing = any(n['click'] and n['enabled'] and n['b'][1] < view['b'][1] < n['b'][3]
                       for group in items.values() for n in group)
        back = back or (len(pages) == 1 and crossing) or not any(find(pg, '^Projects$') for pg in pages)
    if view and back:
        drag_list(view, down=True)
        time.sleep(0.2)
        _, prev = capture_page(sc)
        if page_key(prev) != page_key(t): pages.append(prev)
    # Two overlapping half-steps per requested viewport. At the budget
    # boundary allow up to two more steps to remeasure a cut action.
    steps = 2 * (A.pages - 1)
    if sc['name'] == 'home': steps = max(steps, HOME_STEPS)
    # The Project header leaves just 262 dp for six 151 dp rows on small
    # portrait. Four half-steps stop before the last thread and its notes.
    if sc['name'] == 'project': steps *= 2
    stalled = False
    for k in range(steps + 2):
        pg = pages[-1]
        if k >= steps and not cut_action(pg, 'bottom'): break
        if not next_page(sc, pg): break
        time.sleep(0.2)
        _, p = capture_page(sc)
        if page_key(p) == page_key(pg):
            # Retry a missed drag before the end of Home (its last section varies: always once) or Project.
            tail = {'home': '(?!)', 'project': '^(Goal and notes|README)$'}.get(sc['name'])
            if stalled or not tail or any(find(q, tail) for q in pages): break
            stalled = True
            continue
        stalled = False
        pages.append(p)

def save_capture(sc, d, x, t, missing):
    name = sc['name']
    with open(os.path.join(d, 'trees', name + '.xml'), 'w') as f: f.write(x)
    try: shot(os.path.join(d, 'shots', name + '.png'))
    except (OSError, subprocess.SubprocessError) as e: missing('screenshot', str(e))
    if sc.get('keyboard'):
        if not keyboard_up(): missing('keyboard', 'IME is not shown')
        field = find(t, 'EditText')
        sample = next(st['type'] for st in sc['steps'] if 'type' in st)
        if not field or field['value'] != sample: missing('draft', 'expected the exact sample in the composer')
    if name in ('home', 'bench'):
        reveal = next(s for s in sc['steps'] if 'reveal' in s)
        if not find(t, reveal['reveal'], reveal.get('project_row')):
            missing(reveal['reveal'], 'revealed row not in the settled capture')

def capture(sc, d, findings, seen, approach):
    name = sc['name']
    def missing(text, detail):
        findings.append({'rule': 'missing', 'scenario': name, 'text': text, 'detail': detail})
    pages = list(approach)
    first = None
    witness = None
    try:
        if sc.get('scroll'):
            x, t = capture_page(sc)
        else:
            x, witness = settle(sc.get('settle', False))
            t = ck.parse(x, A.pkg, STATE['dpi'], STATE['size']) if x else None
            if t and dismiss_anr(t):
                x, witness = settle(sc.get('settle', False))
                t = ck.parse(x, A.pkg, STATE['dpi'], STATE['size']) if x else None
        if name == 'pair-code': x, t = pair_top(x, t, pages)
        if not t: raise ValueError('no view tree')
        if pages and page_key(pages[-1]) == page_key(t): pages.pop()
        first = len(pages)
        pages.append(t)
        save_capture(sc, d, x, t, missing)
        if sc.get('scroll'): walk(sc, pages)
    except (OSError, subprocess.SubprocessError, ParseError, ValueError) as e:
        if not sc.get('scroll'): raise
        # A known navigation miss must never excuse a failed capture after
        # reaching the screen, even if all its text was on the first page.
        detail = 'ADB timeout' if isinstance(e, subprocess.TimeoutExpired) else str(e)
        missing(name, 'scroll capture failed: ' + detail)
    # Audit every settled page and report outstanding landmarks even on failure.
    # If settle(True) exhausted retries without two consecutive identical dumps (e.g. slow emulator
    # racing periodic streaming appends), require an overlap to appear in both of the last two
    # dumps so a single torn mid-scroll dump does not cause a false overlap failure.
    witness_overlaps = ({f['text'] for f in ck.check(witness, dict(sc, text=[])) if f['rule'] == 'overlap'}
                        if witness is not None and app_nodes(witness) else None)
    for f in ck.check_pages(pages, dict(sc, text=[])):
        if witness_overlaps is not None and f['rule'] == 'overlap' and f['text'] not in witness_overlaps:
            continue
        key = (f['rule'], f['scenario'], f['text'])
        if key not in seen: seen.add(key); findings.append(f)
    t = pages[first] if first is not None else None
    # Check the expanded form from its top, independently of any rewind.
    forward = pages
    if name == 'pair-code': forward = pages[first:] if first is not None else []
    have = {n['text'].lower() for pg in forward for n in app_nodes(pg) if visible(n)}
    for want in sc.get('text', []):
        if want == sc.get('composer'):
            if not on_thread(t, want): missing(want, 'wrong thread title')
        elif name == 'pair-code' and want == 'Pair your computer':
            if not pair_at_top(t): missing(want, 'title not at the top of the first page')
        elif want.lower() not in have: missing(want, 'text not in the view tree')
    if name == 'pair-code':
        if not any(short_code_fields(pg) for pg in forward): missing('short code inputs', 'expected address and code fields')
    return len(pages)

def run_combo(size, orient, font):
    tag = '%s-%s-f%g' % (size['name'], orient, font); d = os.path.join(OUT, tag); shutil.rmtree(d, ignore_errors=True)
    for x in ('shots', 'trees'): os.makedirs(os.path.join(d, x))
    pw, ph = round(size['w'] * size['density'] / 160), round(size['h'] * size['density'] / 160)
    sh('wm size %dx%d' % (pw, ph)); sh('wm density %d' % size['density'])
    sh('cmd window user-rotation lock %d' % (1 if orient == 'landscape' else 0))   # `settings put system user_rotation` does nothing on a headless emulator
    sh('settings put system font_scale %g' % font)
    STATE['dpi'] = size['density']; STATE['size'] = (ph, pw) if orient == 'landscape' else (pw, ph)
    sh('am force-stop ' + A.pkg); time.sleep(1); launch()
    for _ in range(6):
        x = dump() or ''
        rot = re.search(r'hierarchy rotation="(\d)"', x)
        if rot and (rot.group(1) in ('1', '3')) == (orient == 'landscape'):
            try:
                if x and dismiss_anr(ck.parse(x, A.pkg, STATE['dpi'], STATE['size'])): continue
            except ParseError:
                pass
            break
        sh('cmd window user-rotation lock %d' % (1 if orient == 'landscape' else 0)); time.sleep(1.5)
    if not rot or (rot.group(1) in ('1', '3')) != (orient == 'landscape'): sys.exit('the emulator did not rotate to %s (hierarchy rotation %s): its results would be wrong' % (orient, rot and rot.group(1)))
    findings, seen, paired = [], set(), False
    clear_pending_link()
    for sc in scen_all:
        t0 = time.time()
        err = home = None
        if sc.get('pre') == 'unpair':
            open_link('unpair'); time.sleep(0.8); paired = False; clear_pending_link()
        else:
            if not paired:
                open_link('pair', hub_link()); _, t = tree()
                if dismiss_anr(t): _, t = tree()
                n = find(t, r'^Pair$')
                if n: tap_node(n); clear_pending_link(); time.sleep(4)
                else: err = 'no Pair action'
            if not err:
                home = to_home()
                if not home:
                    _, t = tree()
                    if dismiss_anr(t): home = to_home()
                paired = bool(home)
                if not paired: err = 'could not return to home'
        attempt, approach = {}, []
        try:
            err = err or run_steps(sc, attempt, approach, home)
            if err:
                findings.append({'rule': 'no-frame', 'scenario': sc['name'], 'text': sc['name'], 'detail': err})
                continue
            count = capture(sc, d, findings, seen, approach)
        except (OSError, subprocess.SubprocessError, ParseError, ValueError) as e:
            detail = 'ADB timeout' if isinstance(e, subprocess.TimeoutExpired) else str(e)
            findings.append({'rule': 'no-frame', 'scenario': sc['name'], 'text': sc['name'], 'detail': detail})
            # A known keyboard navigation failure must not mask a failed draft check.
            if sc.get('keyboard'):
                findings.append({'rule': 'missing', 'scenario': sc['name'], 'text': 'draft', 'detail': detail})
            continue
        finally:
            if attempt:
                try: err = cleanup(sc, attempt)
                except (OSError, subprocess.SubprocessError, ParseError, ValueError) as e: err = str(e)
                if err: findings.append({'rule': 'missing', 'scenario': sc['name'], 'text': 'cleanup', 'detail': err})
        print('   %-22s %2d pages %4.1fs' % (sc['name'], count, time.time() - t0), flush=True)
    new, old = ck.split_known(findings, KNOWN)
    json.dump({'size': size['name'], 'orient': orient, 'font': font, 'px': [pw, ph], 'dp': [size['w'], size['h']], 'new': new, 'known': old, 'screens': len(scen_all)}, open(os.path.join(d, 'findings.json'), 'w'), indent=1)
    print('%-8s %-9s f%-4g %dx%d dp %d new, %d known' % (size['name'], orient, font, size['w'], size['h'], len(new), len(old)), flush=True)
    for f in new[:10]: print('   FAIL %-8s %-14s %s: %s' % (f['rule'], f['scenario'], f['text'][:50], f['detail']), flush=True)
    return {'size': size['name'], 'orient': orient, 'font': font, 'dp': [size['w'], size['h']], 'new': new, 'known': old, 'screens': len(scen_all)}

FX = {}; procs = []
def start_fixture():
    if A.fixture: FX.update(json.load(open(A.fixture))); A.port = int(FX['url'].rsplit(':', 1)[1]); return
    if not A.hub or not os.path.isfile(A.hub): sys.exit('--hub (an existing backplane-hub) or --fixture')
    root = tempfile.mkdtemp(prefix='andfx.', dir=os.path.expanduser('~/.cache/bp-tmp') if os.path.isdir(os.path.expanduser('~/.cache/bp-tmp')) else None)
    p = subprocess.Popen([shutil.which('bun') or os.path.expanduser('~/.bun/bin/bun'), os.path.join(HERE, 'android-fixture.mjs'), '--hub-bin', os.path.abspath(A.hub), '--root', root + '/fx', '--port', str(A.port), '--threads', '6'],
                         cwd=REPO, env=dict(os.environ, PERF_REPO=REPO), stdout=open(root + '/fx.log', 'w'), stderr=subprocess.STDOUT); procs.append((p, root))
    for _ in range(180):
        if os.path.exists(root + '/fx/fixture.json'): break
        if p.poll() is not None: sys.exit('fixture hub failed: ' + open(root + '/fx.log').read()[-500:])
        time.sleep(1)
    else: sys.exit('fixture hub not ready in 180 s: ' + open(root + '/fx.log').read()[-500:])
    FX.update(json.load(open(root + '/fx/fixture.json')))
    A.port = int(FX['url'].rsplit(':', 1)[1])

import urllib.parse
report = []
try:
    start_fixture()
    if A.apk:
        print(subprocess.run([A.adb, '-s', A.serial, 'install', '-r', '-g', A.apk], capture_output=True, text=True).stdout.strip()[-60:])
    sh('pm grant %s android.permission.POST_NOTIFICATIONS' % A.pkg); sh('cmd uimode night no'); sh('settings put secure anr_show_background 0')
    for s, o, f in combos:
        report.append(run_combo(s, o, f))
finally:
    for c in ('wm size reset', 'wm density reset', 'settings put system font_scale 1.0', 'cmd window user-rotation free'): sh(c)
    for p, root in procs:
        p.terminate()
        try: p.wait(15)
        except Exception: p.kill()
        shutil.rmtree(root, ignore_errors=True)
json.dump(report, open(os.path.join(OUT, 'report.json'), 'w'), indent=1)
try:
    from PIL import Image, ImageDraw
    for s in sizes:
        runs = [r for r in report if r['size'] == s['name']]
        if not runs: continue
        r = next((x for x in runs if x['orient'] == 'portrait' and x['font'] == 1.0), runs[0]); shots = sorted(glob.glob(os.path.join(OUT, '%s-%s-f%g' % (s['name'], r['orient'], r['font']), 'shots', '*.png')))
        if not shots: continue
        ims = []; th = 480
        for f in shots:
            im = Image.open(f).convert('RGB'); tw = max(1, round(im.width * th / im.height)); im = im.resize((tw, th)); ImageDraw.Draw(im).text((4, 3), os.path.basename(f)[:-4], fill=(255, 0, 0)); ims.append(im)
        cols = 8; tw = max(i.width for i in ims); rows = (len(ims) + cols - 1) // cols; sheet = Image.new('RGB', (cols * tw, rows * th), (20, 20, 20))
        for k, im in enumerate(ims): sheet.paste(im, ((k % cols) * tw, (k // cols) * th))
        sheet.save(os.path.join(OUT, 'contact-%s.png' % s['name']))
except Exception as e: print('contact sheet: %s' % e)
L = ['## Size matrix on Android', '', '| size (dp) | orientation | font | screens | new | known |', '|---|---|---|---|---|---|']
for r in report: L.append('| %s (%dx%d) | %s | %g | %d | %d | %d |' % (r['size'], *r['dp'], r['orient'], r['font'], r['screens'], len(r['new']), len(r['known'])))
L.append('')
for r in report:
    for f in r['new']: L.append('- **%s %s f%g** `%s` %s: %s (%s)' % (r['size'], r['orient'], r['font'], f['rule'], f['scenario'], f['text'][:70], f['detail']))
open(os.path.join(OUT, 'report.md'), 'w').write('\n'.join(L) + '\n')
if A.allow_known:
    kn = dict(KNOWN)
    for r in report:
        for f in r['new']: kn['%s|%s' % (f['rule'], f['text'])] = 'seen on android %s %s f%g' % (r['size'], r['orient'], r['font'])
    json.dump(kn, open(KNP, 'w'), indent=1, sort_keys=True)
sys.exit(1 if any(r['new'] for r in report) and not A.allow_known else 0)
