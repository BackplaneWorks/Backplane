#!/usr/bin/env python3
"""Layout rules over one Android view tree (`uiautomator dump --windows`), the phone half of check.py. Pure; `python3 android_check.py` runs the self-test.
Findings have check.py's shape {rule, scenario, text, detail}, so the report and the contact sheet are shared.
  parse(xml, pkg)  -> {"win": [w, h] px, "dpi": density, "windows": [{"id", "pkg", "b", "layer", "nodes": [node]}]}   (px; the rules convert to dp)
  check(tree, scen) -> findings. scen = {"name", "text": [str], "popup": bool, "ignore": [rule]}
A node is {"cls", "pkg", "text" (text or content-desc), "rid", "b": [l, t, r, b], "click", "scroll", "enabled", "i", "parent", "kids"}.
Rules:
  overlap       two text-bearing nodes of one window share visible area (neither contains the other, a merged parent and its children are one thing)
  clip-x        a node reaches past the left/right edge of its parent or of the screen, outside a horizontal scroller (cut off, or off the screen)
  clip-y        a text node reaches past the screen's top/bottom while no scrolling ancestor holds it
  touch         an enabled clickable node of the app is smaller than 48 dp in either direction (its width or height, in dp)
  hscroll       a node wider than the screen
  offscreen     a popup/dialog window is not entirely on the screen
  missing       a text the screen must show is not there
  no-frame      the dump had no app window (the app crashed, or the screen did not open)
uiautomator reports bounds clipped to the visible part, so a node cut by the screen edge shows as a node touching it: `edge` is reported as clip-x for text
that touches a screen edge with no room (< 2 dp) while its parent is wider than the screen... only when the parent says so. Icons and drawing without a view are not seen."""
import re, xml.etree.ElementTree as ET

TOL = 2          # px
MIN_DP = 48.0   # Android's; iOS passes 44 (tree['min_dp'])

def _b(s):
    m = re.match(r'\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]', s or '')
    return [int(x) for x in m.groups()] if m else None

def parse(xml, pkg=None, dpi=160, size=None):
    """the dump as windows of flat node lists; with `--windows` each <window> is one; without, the <hierarchy> is one window"""
    root = ET.fromstring(xml[xml.index('<'):])
    wins = []
    def walk(el, win, parent):
        for n in el.findall('node'):
            b = _b(n.get('bounds'))
            if not b: continue
            node = {'cls': n.get('class', ''), 'pkg': n.get('package', ''), 'text': (n.get('text') or n.get('content-desc') or '').strip(), 'rid': n.get('resource-id', ''),
                    'b': b, 'click': n.get('clickable') == 'true' or n.get('checkable') == 'true' or n.get('long-clickable') == 'true', 'scroll': n.get('scrollable') == 'true' or any(k in n.get('class', '') for k in ('ScrollView', 'RecyclerView', 'ListView')),
                    'enabled': n.get('enabled') != 'false', 'i': len(win['nodes']), 'parent': parent, 'kids': 0, 'edit': 'EditText' in n.get('class', '')}
            # Draft cleanup needs the untrimmed value, not a label or content description.
            if node['edit']: node.update(value=n.get('text'), focused=n.get('focused') == 'true')
            win['nodes'].append(node)
            if parent is not None: win['nodes'][parent]['kids'] += 1
            walk(n, win, node['i'])
    ws = root.findall('.//window')
    if ws:
        for k, w in enumerate(ws):
            win = {'id': w.get('id', str(k)), 'pkg': '', 'b': _b(w.get('bounds')) or [0, 0, 0, 0], 'layer': int(w.get('layer') or k), 'title': w.get('title', ''), 'nodes': []}
            h = w.find('hierarchy'); walk(w if h is None else h, win, None)
            if win['nodes']: win['pkg'] = win['nodes'][0]['pkg']
            wins.append(win)
    else:
        win = {'id': '0', 'pkg': '', 'b': _b(root.get('bounds')) or [0, 0, 0, 0], 'layer': 0, 'title': '', 'nodes': []}
        walk(root, win, None)
        if win['nodes']: win['pkg'] = win['nodes'][0]['pkg']; win['b'] = win['nodes'][0]['b']
        wins.append(win)
    # the screen
    W, H = size or (wins[0]['b'][2], wins[0]['b'][3])   # `wm size` (rotated) when the driver knows it; else the first window
    return {'win': [W, H], 'dpi': dpi, 'pkg': pkg, 'windows': wins}

def _vis(a, b):
    w = min(a[2], b[2]) - max(a[0], b[0]); h = min(a[3], b[3]) - max(a[1], b[1])
    return (w, h) if w > 0 and h > 0 else (0, 0)

def _anc(win, i):
    out = []; p = win['nodes'][i]['parent']
    while p is not None: out.append(p); p = win['nodes'][p]['parent']
    return out

def modal_drop(win):
    """indexes of the nodes a modal covers: Compose draws a dialog in the activity's own window after the page, so the page stays in the tree under it (with bounds cut to nothing).
    The page is the last top-level sibling that scrolls (or holds a scroller); what follows it is the dialog."""
    nodes = win['nodes']; kids = lambda i: [n['i'] for n in nodes if n['parent'] == i]
    top = [n['i'] for n in nodes if n['parent'] is None]
    while len(top) == 1 and kids(top[0]): top = kids(top[0])
    def scrolls(i): return nodes[i]['scroll'] or any(scrolls(k) for k in kids(i))
    idx = [k for k, i in enumerate(top) if scrolls(i)]
    if not idx or idx[-1] == len(top) - 1: return set()
    drop = set()
    def add(i): drop.add(i); [add(k) for k in kids(i)]
    for i in top[:idx[-1] + 1]: add(i)
    return drop

def pair_boundary(nodes):
    """AskPair paints an opaque full-screen surface. Compose flattens it and the
    non-scrolling welcome page into one sibling list. Recognize both layers
    before separating them, keeping checks within each layer intact."""
    for title in nodes:
        if title['text'] != 'Pair with this hub?': continue
        i = title['i']
        if not any(n['text'] == 'Welcome to Backplane' and n['parent'] == title['parent'] for n in nodes[:i]): continue
        if {'Get started', 'Try demo'} <= {n['text'] for n in nodes[:i]} and {'Cancel', 'Pair'} <= {n['text'] for n in nodes[i+1:]}:
            return i
    return None

def touch_edge(tree, win, n):
    """Only a named, vertically truncated action in one vertical list can be remeasured.
    Compose can extend the reported clip by half a touch target, up to the screen edge."""
    l, t, r, b = n['b']
    size = MIN_DP * tree['dpi'] / 160
    if not (n['click'] and n['enabled'] and not n['scroll'] and (n['text'] or n['rid']) and
            r - l >= size and 0 < b - t < size): return None
    lists = [win['nodes'][i] for i in _anc(win, n['i']) if win['nodes'][i]['scroll']]
    if len(lists) != 1 or 'Horizontal' in lists[0]['cls']: return None
    left, top, right, bottom = lists[0]['b']
    if l < left or r > right: return None
    pad = round(size / 2)
    if max(0, top - pad) <= t <= top and b < bottom: return 'top'
    if bottom <= b <= min(tree['win'][1], bottom + pad) and t > top: return 'bottom'

def scroll_items(tree):
    """Identify a single list and its labelled descendants. Dump window ids and
    child indexes inside a lazy list change on every scroll."""
    app = [w for w in tree['windows'] if w['pkg'] == tree['pkg']]
    if len(app) != 1: return None, {}
    w, = app
    nodes = w['nodes']
    lists = [n for n in nodes if n['scroll'] and 'Horizontal' not in n['cls']]
    if len(lists) != 1: return None, {}
    view, = lists
    def shape(n):
        return (n['cls'], n['rid'], n['text'], n['click'], n['enabled'], n['scroll'], n['b'][0], n['b'][2])
    context = (tree['win'], tree['dpi'], w['pkg'], w['title'], w['b'], w['layer'],
               view['i'], shape(view), view['b'])
    items = {}
    for n in nodes:
        l, t, r, b = n['b']
        if n['pkg'] != w['pkg'] or l >= r or t >= b or not (n['text'] or n['rid'] or n['edit']): continue
        path = _anc(w, n['i'])
        if view['i'] not in path: continue
        parents = [nodes[i] for i in path[:path.index(view['i'])]]
        if any(p['scroll'] for p in parents): continue
        key = (shape(n), tuple(map(shape, parents)))
        items.setdefault(key, []).append(n)
    return context, items

def matching_slot(context, here, n, edge, other):
    """Measure translation independently of the suspect label, then match its
    uncut edge. Ambiguous movement or a missing witness leaves the finding."""
    there_context, there = scroll_items(other)
    if context != there_context: return None
    _, top, _, bottom = context[-1]
    shifts = set()
    for key in here.keys() & there.keys():
        if len(here[key]) != 1 or len(there[key]) != 1: continue
        a, b = here[key][0], there[key][0]
        if (a['text'], a['rid']) == (n['text'], n['rid']): continue
        # A clipped anchor still has one reliable edge (e.g. the link field).
        if min(a['b'][1], b['b'][1]) > top: shifts.add(b['b'][1] - a['b'][1])
        if max(a['b'][3], b['b'][3]) < bottom: shifts.add(b['b'][3] - a['b'][3])
    # A repeated caption can enter at the opposite end as its twin leaves.
    shifts = {dy for dy in shifts if 0 < (dy if edge == 'top' else -dy) < bottom - top}
    if len(shifts) != 1: return None
    dy, = shifts
    side = 3 if edge == 'top' else 1
    key = next((k for k, group in here.items() if n in group), None)
    if not key: return None
    y = n['b'][side]
    if sum(a['b'][side] == y for a in here[key]) != 1: return None
    matches = [a for a in there.get(key, []) if a['b'][side] == y + dy]
    if len(matches) != 1: return None
    # Any other labels fully in the overlap must translate with the action.
    # This rejects a different row with the same button and status text.
    for k, group in here.items():
        for a in group:
            _, t, _, b = a['b']
            if min(t, t + dy) > top and max(b, b + dy) < bottom:
                if not any(m['b'][1::2] == [t + dy, b + dy] for m in there.get(k, [])): return None
    return matches[0]

def row_labels(win, n):
    # A nested link can share its label with links in other clickable rows.
    # Retain any visible row labels even when a sibling is outside the overlap.
    parent = win['nodes'][n['parent']]
    if parent['scroll'] or not parent['click']: return set()
    return {s['text'] for s in win['nodes'] if s['parent'] == parent['i'] and s['text'] and not s['click']}

def exposed(tree, win, n, walks):
    edge = touch_edge(tree, win, n)
    if not edge: return False
    context, here = scroll_items(tree)
    if not context: return False
    left, top, right, bottom = context[-1]
    labels = row_labels(win, n)
    # The last drag can be just a few pixels. Look through consecutive
    # observations of the same slot, never across a gap in its visibility.
    for walk in walks:
        for other in walk:
            match = matching_slot(context, here, n, edge, other)
            if not match: break
            if labels:
                window = next(w for w in other['windows'] if w['pkg'] == other['pkg'])
                if not labels <= row_labels(window, match): break
            l, t, r, b = match['b']
            if (0 <= left <= l and r <= right <= tree['win'][0] and 0 <= top <= t and
                    b <= bottom <= tree['win'][1] and min(r - l, b - t) * 160 >= MIN_DP * tree['dpi']):
                return True
    return False

def check_pages(pages, scen):
    """Audit each settled position before the driver groups findings by label."""
    for i, tree in enumerate(pages):
        walks = (pages[:i][::-1], pages[i+1:]) if len(pages) > 1 else ()
        yield from check(tree, scen, walks)

def check(tree, scen, walks=()):
    MIN_DP = tree.get('min_dp', 48.0)
    out = []; W, H = tree['win']; dpi = tree['dpi'] or 160; dp = lambda px: px * 160.0 / dpi; pkg = tree.get('pkg')
    add = lambda rule, text, detail: rule not in scen.get('ignore', []) and out.append({'rule': rule, 'scenario': scen.get('name', ''), 'text': text, 'detail': detail})
    app = [w for w in tree['windows'] if (not pkg or w['pkg'] == pkg)]
    if not app:
        add('no-frame', scen.get('name', ''), 'no window of %s in the dump' % pkg); return out
    seen = set(); alltext = []
    for w in app:
        nodes = w['nodes']; gone = modal_drop(w) if scen.get('modal') else set()
        boundary = pair_boundary(nodes) if scen.get('modal') and scen.get('name') == 'pair-confirm' else None
        # overlap: leaves with text (a node with text and children is a merged parent: its children are inside it by design)
        big = lambda n: (n['b'][2] - n['b'][0]) * (n['b'][3] - n['b'][1]) > 0.3 * W * H   # a canvas with a description is a surface, not a label
        raw_leaves = [n for n in nodes if n['i'] not in gone and n['text'] and not big(n) and n['b'][2] > n['b'][0] and n['b'][3] > n['b'][1]]
        alltext += [n['text'] for n in raw_leaves]
        # Clip each node to its scrolling ancestors' viewports: Compose can report unclipped bounds
        # above/below a ScrollView for content that is visually clipped behind a fixed top/bottom bar.
        def clipped(n):
            l, t, r, b = n['b']
            for ai in _anc(w, n['i']):
                anc = nodes[ai]
                if anc['scroll']:
                    al, at, ar, ab = anc['b']
                    l, t, r, b = max(l, al), max(t, at), min(r, ar), min(b, ab)
            return [l, t, r, b]
        leaves = [(n, cb) for n in raw_leaves for cb in (clipped(n),) if cb[2] > cb[0] and cb[3] > cb[1]]
        for k, (a, ab) in enumerate(leaves):
            for b, bb in leaves[k + 1:]:
                if boundary is not None and a['i'] < boundary <= b['i']: continue
                if a['i'] in _anc(w, b['i']) or b['i'] in _anc(w, a['i']): continue
                vw, vh = _vis(ab, bb)
                if vw <= TOL or vh <= TOL: continue
                small = min((ab[2] - ab[0]) * (ab[3] - ab[1]), (bb[2] - bb[0]) * (bb[3] - bb[1]))
                if vw * vh / max(1, small) > 0.15:
                    key = tuple(sorted((a['text'], b['text'])))
                    if key not in seen:
                        seen.add(key); add('overlap', '%s | %s' % key, 'x%.0f..%.0f y%.0f..%.0f dp over x%.0f..%.0f y%.0f..%.0f dp' % tuple(dp(v) for v in (ab[0], ab[2], ab[1], ab[3], bb[0], bb[2], bb[1], bb[3])))
        for n in nodes:
            b = n['b']; own = n['pkg'] == pkg if pkg else True
            if not own or n['i'] in gone: continue
            par = nodes[n['parent']] if n['parent'] is not None else None
            if n['text']:
                if par is not None and not par['scroll'] and (b[0] < par['b'][0] - TOL or b[2] > par['b'][2] + TOL) and not any(nodes[a]['scroll'] for a in _anc(w, n['i'])):
                    add('clip-x', n['text'], 'node x%.0f..%.0f dp, parent x%.0f..%.0f dp' % (dp(b[0]), dp(b[2]), dp(par['b'][0]), dp(par['b'][2])))
                elif b[0] < -TOL or b[2] > W + TOL:
                    add('clip-x', n['text'], 'node x%.0f..%.0f dp, screen %.0f dp wide' % (dp(b[0]), dp(b[2]), dp(W)))
                elif (b[1] < -TOL or b[3] > H + TOL) and not any(nodes[a]['scroll'] for a in _anc(w, n['i'])):
                    add('clip-y', n['text'], 'node y%.0f..%.0f dp, screen %.0f dp high' % (dp(b[1]), dp(b[3]), dp(H)))
            if b[2] - b[0] > W + TOL and not n['scroll']:
                add('hscroll', n['text'] or n['cls'], 'width %.0f dp, screen %.0f dp' % (dp(b[2] - b[0]), dp(W)))
            if n['click'] and n['enabled'] and not n['scroll'] and (b[2] > b[0] and b[3] > b[1]):
                tw, th = dp(b[2] - b[0]), dp(b[3] - b[1])
                # a clickable whose click area is a bigger clickable's (a row with a button on it) is judged on its own size; the wrapper that holds only it is not
                if min(tw, th) < MIN_DP - 1.0 and not (n['kids'] and not n['text'] and tw >= MIN_DP and th >= MIN_DP):
                    if walks and exposed(tree, w, n, walks): continue
                    add('touch', n['text'] or n['rid'] or n['cls'].rsplit('.', 1)[-1], '%.0fx%.0f dp at x%.0f y%.0f dp, needs %d' % (tw, th, dp(b[0]), dp(b[1]), MIN_DP))
        # a popup or dialog window (not the activity's own full-screen one) entirely on the screen
        full = w['b'][2] - w['b'][0] >= W - TOL and w['b'][3] - w['b'][1] >= H - TOL
        if not full and (scen.get('popup') or w['layer'] > 0 and len(app) > 1):
            wb = w['b']
            if wb[0] < -TOL or wb[1] < -TOL or wb[2] > W + TOL or wb[3] > H + TOL:
                add('offscreen', w.get('title') or w['id'], 'window x%.0f..%.0f y%.0f..%.0f dp, screen %.0fx%.0f dp' % (dp(wb[0]), dp(wb[2]), dp(wb[1]), dp(wb[3]), dp(W), dp(H)))
    for s in scen.get('text', []):
        if not any(s.lower() in t.lower() for t in alltext): add('missing', s, 'text not in the view tree')
    return out

def split_known(findings, known):
    new, old = [], []
    for f in findings: (old if '%s|%s' % (f['rule'], f['text']) in known else new).append(f)
    return new, old

if __name__ == '__main__':
    def N(text, b, cls='android.widget.TextView', click=False, scroll=False, kids=None, pkg='app'):
        return '<node index="0" text="%s" resource-id="" class="%s" package="%s" content-desc="" clickable="%s" scrollable="%s" enabled="true" bounds="[%d,%d][%d,%d]">%s</node>' % (
            text, cls, pkg, str(click).lower(), str(scroll).lower(), *b, kids or '')
    def D(*nodes, extra=''):
        return '<?xml version="1.0"?><hierarchy rotation="0"><window id="1" bounds="[0,0][1080,2400]" layer="0">%s</window>%s</hierarchy>' % (''.join(nodes), extra)
    R = lambda xml, scen=None: sorted({f['rule'] for f in check(parse(xml, 'app', 420, (1080, 2400)), dict({'name': 't'}, **(scen or {})))})
    root = lambda *k: N('', [0, 0, 1080, 2400], 'android.widget.FrameLayout', kids=''.join(k))
    # clean: two rows apart, a 56 dp (147 px at 420) button
    assert R(D(root(N('Threads', [40, 100, 400, 160]), N('Settings', [600, 100, 1000, 160]), N('Go', [900, 300, 1060, 460], 'android.widget.Button', click=True)))) == []
    # overlap: two labels share area
    assert R(D(root(N('MODEL', [300, 100, 500, 160]), N('EFFORT', [400, 110, 600, 170])))) == ['overlap']
    # a merged parent and its child are one thing, not an overlap
    assert R(D(root(N('Row title', [0, 0, 1080, 200], click=True, kids=N('Row title', [20, 20, 500, 80]))))) == []
    # touch: 24 dp = 63 px button
    assert R(D(root(N('x', [100, 100, 160, 160], 'android.widget.Button', click=True)))) == ['touch']
    # clip-x: a child wider than its parent; and off the screen
    assert R(D(N('', [0, 0, 1080, 2400], 'android.widget.FrameLayout', kids=N('', [100, 0, 600, 200], 'android.view.View', kids=N('a long label that is cut', [300, 10, 900, 70]))))) == ['clip-x']
    # inside a scroller it is not cut, it scrolls
    assert R(D(N('', [0, 0, 1080, 2400], 'android.widget.FrameLayout', kids=N('', [100, 0, 600, 200], 'android.widget.HorizontalScrollView', scroll=True, kids=N('chip', [300, 10, 900, 70]))))) == []
    # clip-y: text past the bottom, no scroller; a list row past the bottom is fine
    assert R(D(root(N('footer', [40, 2380, 400, 2440])))) == ['clip-y']
    assert R(D(root(N('', [0, 0, 1080, 2400], 'androidx.recyclerview.widget.RecyclerView', scroll=True, kids=N('row', [40, 2380, 400, 2440]))))) == []
    # popup partly off the screen
    pop = '<window id="2" bounds="[700,2200][1300,2500]" layer="1">%s</window>' % N('menu item', [720, 2220, 1200, 2300])
    assert R(D(root(N('ok', [10, 10, 100, 70])), extra=pop), {'popup': True}) == ['clip-x', 'offscreen']
    # missing text; and no app window
    assert R(D(root(N('hi', [10, 10, 100, 70]))), {'text': ['Models']}) == ['missing']
    assert R(D(N('', [0, 0, 1080, 2400], pkg='com.android.systemui'))) == ['no-frame']
    # system UI and the keyboard are not the app's
    assert R(D(root(N('hi', [10, 10, 100, 70])), extra='')) == []
    # a modal: the page under a dialog keeps its (cut) bounds in the tree and is not judged
    dlg = root(N('', [0, 0, 1080, 2400], 'android.widget.ScrollView', scroll=True, kids=N('page', [63, 1110, 224, 1131], 'android.widget.Button', click=True)), N('Title', [60, 1000, 400, 1060]), N('Pair', [300, 1300, 440, 1430], 'android.widget.Button', click=True))
    assert R(D(dlg)) == ['touch'] and R(D(dlg), {'modal': True}) == [], (R(D(dlg)), R(D(dlg), {'modal': True}))
    # The opaque pair confirmation above the welcome page has no ScrollView or window boundary.
    pair = {'name': 'pair-confirm', 'modal': True}
    welcome = [N('Welcome to Backplane', [42, 694, 561, 752]), N('Get started', [295, 1326, 426, 1368]), N('Try demo', [305, 1427, 416, 1469])]
    prompt = [N('Pair with this hub?', [42, 691, 372, 737]), N('Cancel', [67, 895, 147, 937]), N('Pair', [211, 895, 258, 937])]
    layers = D(root(*welcome, *prompt))
    assert R(layers, pair) == [] and R(layers, {'modal': True}) == ['overlap']
    assert R(D(root(*welcome, *prompt[:-1])), pair) == ['overlap']
    assert R(D(root(*welcome, *prompt, N('url', [42, 710, 340, 752]))), pair) == ['overlap']
    assert R(D(root(*welcome, N('subtitle', [42, 702, 300, 744]), *prompt)), pair) == ['overlap']
    assert R(D(root(*welcome, *prompt, N('bad', [0, 0, 20, 20], click=True))), pair) == ['touch']
    # a scrolled node whose unclipped accessibility bounds extend above its ScrollView does not overlap a fixed header above that ScrollView
    scrolled = root(N('Enterprise &amp; Cloud', [100, 33, 600, 63]), N('', [0, 72, 1080, 2400], 'android.widget.ScrollView', scroll=True, kids=N('https://enterprise.backplaneworks.com', [85, 52, 1010, 100])))
    assert R(D(scrolled)) == [], R(D(scrolled))
    # a scrolled clickable/EditText whose Compose touch expansion starts partway above ScrollView.top (e.g. top - 12 dp on settings-enterprise) is excused when witnessed full-height on an adjacent page
    p1 = parse(D(root(N('', [0, 189, 2339, 1079], 'android.widget.ScrollView', scroll=True, kids=N('https://enterprise.backplaneworks.com', [205, 823, 2260, 949], 'android.widget.EditText', click=True) + N('', [231, 975, 2234, 1079], 'android.widget.EditText', click=True)))), 'app', 420, (2339, 1079))
    p2 = parse(D(root(N('', [0, 189, 2339, 1079], 'android.widget.ScrollView', scroll=True, kids=N('https://enterprise.backplaneworks.com', [205, 158, 2260, 236], 'android.widget.EditText', click=True) + N('', [231, 262, 2234, 388], 'android.widget.EditText', click=True)))), 'app', 420, (2339, 1079))
    assert [f['text'] for f in check_pages([p1, p2], {'name': 'settings-enterprise'}) if f['rule'] == 'touch' and f['text'] == 'https://enterprise.backplaneworks.com'] == []
    # if the witness page itself was < 48 dp, both pages still fail touch
    p1_short = parse(D(root(N('', [0, 189, 2339, 1079], 'android.widget.ScrollView', scroll=True, kids=N('https://enterprise.backplaneworks.com', [205, 839, 2260, 949], 'android.widget.EditText', click=True) + N('', [231, 975, 2234, 1079], 'android.widget.EditText', click=True)))), 'app', 420, (2339, 1079))
    assert {f['text'] for f in check_pages([p1_short, p2], {'name': 'settings-enterprise'}) if f['rule'] == 'touch' and f['text'] == 'https://enterprise.backplaneworks.com'} == {'https://enterprise.backplaneworks.com'}
    # two nodes inside the same ScrollView whose visible portions overlap still fail
    scrolled_bad = root(N('', [0, 72, 1080, 2400], 'android.widget.ScrollView', scroll=True, kids=N('A', [100, 100, 400, 160]) + N('B', [200, 110, 500, 170])))
    assert R(D(scrolled_bad)) == ['overlap'], R(D(scrolled_bad))
    # the real shape: <displays><display><window><hierarchy><node>
    real = '<displays><display id="0"><window id="1" bounds="[0,0][1080,2400]" layer="0"><hierarchy rotation="0">%s</hierarchy></window></display></displays>' % root(N('MODEL', [300, 100, 500, 160]), N('EFFORT', [400, 110, 600, 170]))
    assert R(real) == ['overlap'], R(real)
    print('android_check.py: self-test ok')
