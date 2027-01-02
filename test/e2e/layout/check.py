#!/usr/bin/env python3
"""Layout rules over one audited frame (the client's `audit` metric: BACKPLANE_GPUI_AUDIT=1, script step {"audit": name}). Pure; `python3 check.py` runs the self-test.
A frame is {"win":[w,h],"recs":[{"k":"t","s":text,"b":[x,y,w,h],"el":[..],"mask":[..]} | {"k":"d","id":name,"b":[..],"mask":[..]}]} in logical px.
Rules (a finding is {rule, scenario, text, detail}):
  overlap    two painted text runs share area (a run an opaque box covers was dropped by the client already)
  clip-x     a text run reaches past the left/right edge of the area that clips it (cut off with no ellipsis, or off the window)
  clip-y     a text run reaches past the window's bottom/top while its clipping area is the window itself (not a scroll box)
  offscreen  a named box the scenario says must be on screen is not, or is missing
  missing    a named box or text the scenario expects is not there (the model list is gone)
  min-width  a named box is narrower than the scenario's minimum
  hscroll    a named box wider than the window (horizontal overflow)
  void       a message's bubble (`bubble-<id>`) goes on under its last line: its row was given more height than it draws
  crushed    a text has room for a letter or two a line: something beside it took its width
  bubble-w   a message's bubble is wider than its cap (640 px)
`python3 check.py --judge FRAMES.jsonl` judges frames the merge gate drew without a window (native/gpui/src/screens/size_matrix.rs): a line is
{"at": "1280x720 at 125%", "name": scenario, "frame": {..}}; the widths a scenario asks for come from scenarios.json. Exit 1 on a finding.
`--judge-studio` judges the same screens drawn in Studio, where Classic's own boxes (STUDIO) are others and its tool row must always be there.
"""
import json, os, sys

TOL = 1.5
def inter(a, b):
    w = min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0]); h = min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1])
    return w * h if w > 0 and h > 0 else 0.0
def contains(o, r): return o[0] - TOL <= r[0] and o[1] - TOL <= r[1] and o[0] + o[2] + TOL >= r[0] + r[2] and o[1] + o[3] + TOL >= r[1] + r[3]
def vis(rec):
    """the part of a run that shows: its extent clipped by its mask"""
    b, m = rec['b'], rec['mask']
    x0, y0 = max(b[0], m[0]), max(b[1], m[1]); x1, y1 = min(b[0] + b[2], m[0] + m[2]), min(b[1] + b[3], m[1] + m[3])
    return [x0, y0, max(0, x1 - x0), max(0, y1 - y0)]

def check(frame, scen):
    out = []; W, H = frame['win']; recs = frame['recs']
    texts = [r for r in recs if r['k'] == 't']; divs = {}
    for r in recs:
        if r['k'] == 'd': divs.setdefault(r['id'], []).append(r)
    add = lambda rule, text, detail: out.append({'rule': rule, 'scenario': scen.get('name', ''), 'text': text, 'detail': detail})
    # overlap
    seen = set()
    for i, a in enumerate(texts):
        va = vis(a)
        if va[2] < 1 or va[3] < 1: continue
        for b in texts[i + 1:]:
            vb = vis(b)
            if vb[2] < 1 or vb[3] < 1: continue
            # the same words on the same place: a second copy, or the engraved letters of Studio's tabs (a copy one point lower or higher)
            if a['s'] == b['s'] and all(abs(x - y) <= 1.5 for x, y in zip(a['b'], b['b'])): continue
            # a box inside the other that is the same text (a shadow, a highlight copy) is not an overlap
            ar = inter(va, vb)
            ix = [max(va[0], vb[0]), max(va[1], vb[1]), min(va[0] + va[2], vb[0] + vb[2]) - max(va[0], vb[0]), min(va[1] + va[3], vb[1] + vb[3]) - max(va[1], vb[1])]
            if any(contains(o, ix) for o in a.get('occ', []) + b.get('occ', [])): continue   # that part is under an opaque box painted after it
            if ar > 3.0 and ar / max(1.0, min(va[2] * va[3], vb[2] * vb[3])) > 0.15:
                k = tuple(sorted((a['s'], b['s'])))
                if k not in seen: seen.add(k); add('overlap', '%s | %s' % k, 'x%.0f,y%.0f w%.0f h%.0f over x%.0f,y%.0f w%.0f h%.0f' % (*va, *vb))
    # clip
    for t in texts:
        b, m = t['b'], t['mask']
        if b[2] < 1 or m[2] < 1 or m[3] < 1: continue   # a run in a box of no size (a folded sidebar) shows nothing
        v = vis(t)
        if v[2] < 1 or v[3] < 1: continue   # wholly outside its clip: scrolled out, not cut
        if t.get('sx'): continue   # in a box that scrolls sideways (code, a table): the rest is a scroll away
        if b[0] < m[0] - TOL or b[0] + b[2] > m[0] + m[2] + TOL:
            add('clip-x', t['s'], 'text x%.0f..%.0f, clip x%.0f..%.0f' % (b[0], b[0] + b[2], m[0], m[0] + m[2]))
        elif (b[1] + b[3] > H + TOL or b[1] < -TOL) and m[1] + m[3] >= H - TOL and m[1] <= TOL:
            add('clip-y', t['s'], 'text y%.0f..%.0f, window h%.0f' % (b[1], b[1] + b[3], H))
    # a run of letters one over another: four or more of them in a box a quarter as wide as it is tall (one cut to nothing, in a folded pane, is not drawn)
    for t in texts:
        if len(t['s']) >= 4 and t['b'][2] >= 1 and t['mask'][2] >= 1 and t['b'][2] * 4 < t['b'][3] and t['b'][2] < 60: add('crushed', t['s'], '%.0f px wide, %.0f px tall' % (t['b'][2], t['b'][3]))
    # named boxes
    for name in scen.get('onscreen', []) + scen.get('present', []):
        d = divs.get(name)
        if not d: add('missing', name, 'no box with this id was painted'); continue
        if name in scen.get('onscreen', []):
            for x in d:
                b = x['b']
                if b[0] < -TOL or b[1] < -TOL or b[0] + b[2] > W + TOL or b[1] + b[3] > H + TOL:
                    add('offscreen', name, 'box x%.0f..%.0f y%.0f..%.0f, window %.0fx%.0f' % (b[0], b[0] + b[2], b[1], b[1] + b[3], W, H))
    for name, mn in scen.get('min_w', {}).items():
        if name not in divs: add('missing', name, 'no box with this id was painted')
        for x in divs.get(name, [])[:1]:
            if x['b'][2] < mn - TOL: add('min-width', name, 'width %.0f, needs %.0f' % (x['b'][2], mn))
    for name in scen.get('no_hscroll', []):
        for x in divs.get(name, [])[:1]:
            if x['b'][0] + x['b'][2] > W + TOL: add('hscroll', name, 'right edge %.0f, window %.0f' % (x['b'][0] + x['b'][2], W))
    # bubbles (a footer with none of its words painted is under a dialog or a menu: nothing to say about that one): the text box of the last line, the bubble's padding and border (9), and what rounding adds
    for name, ds in divs.items():
        if not name.startswith('bubble-') or name.startswith('bubble-foot-'): continue
        b, m = ds[-1]['b'], ds[-1]['mask']
        if b[2] > 640 + TOL: add('bubble-w', name, 'width %.0f, cap 640' % b[2])
        if b[1] + b[3] > m[1] + m[3] + TOL: continue   # its end is scrolled out: its last line was not painted
        foot = divs.get('bubble-foot-' + name[7:])
        if foot and not any(contains(foot[-1]['b'], t['b']) for t in texts): continue
        low = [t['b'][1] + t['b'][3] for t in texts if contains(b, t['b'])]
        if low and b[1] + b[3] - max(low) > 9 + 6: add('void', name, '%.0f px empty under its last line (bubble y%.0f..%.0f)' % (b[1] + b[3] - max(low) - 9, b[1], b[1] + b[3]))
    for s in scen.get('text', []):
        if not any(s in t['s'] for t in texts): add('missing', s, 'text not painted')
    return out

import re
def norm(t): return re.sub(r'\S+@\S+:\S*|/\S*(?:sm-|sizes)\S*', '<out>', t)[:80]
def key(f): return '%s|%s' % (f['rule'], norm(f['text']))
def split_known(findings, known):
    """known: {"rule|text": "why"}; a finding in it is reported but does not fail the run"""
    new, old = [], []
    for f in findings: (old if key(f) in known else new).append(f)
    return new, old

HERE = os.path.dirname(os.path.abspath(__file__))
# Classic's boxes that Studio has not got, and what stands there instead
STUDIO = {'hist-bar': 'shell-design', 'side-strip': 'shell-design'}
def judge(path, studio=False):
    """the merge gate's frames: every finding not in known.json, one line for each distinct one with where it was seen"""
    scens = {s['name']: s for s in json.load(open(os.path.join(HERE, 'scenarios.json')))['scenarios']}
    # The headless gate builds these frames from the recorded pictures.
    scens['media-actions'] = {'text': ['Save', 'Copy']}
    scens['viewer-review-bom'] = {'present': ['bom-rows']}
    known = json.load(open(os.path.join(HERE, 'known.json')))
    seen, n = {}, 0
    for line in open(path, encoding='utf-8'):
        r = json.loads(line); n += 1
        # what must be there is asked of these frames too (a fixture that no longer fills its screen has nothing to find wrong); `onscreen` is
        # the e2e's to say, `gate_present` this gate's own
        scen = {k: v for k, v in scens.get(r['name'], {}).items() if k in ('min_w', 'no_hscroll', 'present', 'text')}
        scen['present'] = scen.get('present', []) + scens.get(r['name'], {}).get('gate_present', [])
        if studio: scen['present'] = [STUDIO.get(p, p) for p in scen['present']] + ['shell-tools']
        if r['name'] not in scens: seen.setdefault(('missing', r['name']), []).append((r['name'], r['at'], 'no scenario of this name'))
        for f in split_known(check(r['frame'], dict(scen, name=r['name'])), known)[0]:
            seen.setdefault((f['rule'], norm(f['text'])), []).append((r['name'], r['at'], f['detail']))
    for (rule, text), hits in sorted(seen.items()):
        ats, names = sorted({a for _, a, _ in hits}), sorted({n for n, _, _ in hits})
        more = lambda l, k: ', '.join(l[:k]) + (', +%d' % (len(l) - k) if len(l) > k else '')
        print('%-9s %s\n          %s on %s, %s\n          also: %s; %s' % (rule, text, hits[0][2], hits[0][0], hits[0][1], more(names, 6), more(ats, 12)))
    print('%d frames judged, %d findings' % (n, len(seen)))
    return 1 if seen or not n else 0

if __name__ == '__main__':
    if sys.argv[1:2] in (['--judge'], ['--judge-studio']): sys.exit(judge(sys.argv[2], sys.argv[1] == '--judge-studio'))
    T = lambda s, b, mask=None: {'k': 't', 's': s, 'b': b, 'el': b, 'mask': mask or [0, 0, 1000, 700]}
    ok = {'win': [1000, 700], 'recs': [T('AGENT', [10, 10, 50, 14]), T('MODEL', [300, 10, 50, 14]), {'k': 'd', 'id': 'picker', 'b': [5, 5, 900, 300], 'mask': [0, 0, 1000, 700]}]}
    assert not check(ok, {'onscreen': ['picker']})
    bad = {'win': [1000, 700], 'recs': [T('MODEL', [300, 10, 50, 14]), T('EFFORT', [320, 12, 60, 14]), T('wide note that runs on', [900, 100, 200, 14]),
           {'k': 'd', 'id': 'picker', 'b': [700, 5, 400, 300], 'mask': [0, 0, 1000, 700]}]}
    r = {f['rule'] for f in check(bad, {'onscreen': ['picker'], 'present': ['pick-m-0']})}
    assert r == {'overlap', 'clip-x', 'offscreen', 'missing'}, r
    clipped = {'win': [1000, 700], 'recs': [T('row', [10, 100, 400, 14], [0, 0, 200, 700])]}
    assert [f['rule'] for f in check(clipped, {})] == ['clip-x']
    scroll = {'win': [1000, 700], 'recs': [T('row', [10, 690, 100, 14], [0, 0, 1000, 600])]}
    assert not check(scroll, {}), 'a scroll box may cut a row at its bottom'
    twice = lambda dy: {'win': [1000, 700], 'recs': [T('Board', [246, 62, 31, 16]), T('Board', [246, 62 + dy, 31, 16])]}
    assert not check(twice(1), {}) and {f['rule'] for f in check(twice(6), {})} == {'overlap'}, 'engraved letters; the same words drawn twice'
    hid = {'win': [1000, 700], 'recs': [dict(T('under', [100, 100, 300, 14]), occ=[[200, 90, 400, 100]]), T('over', [250, 100, 60, 14])]}
    assert not check(hid, {}), 'overlap hidden by a box painted over the first run'
    B = lambda h, w=640: {'win': [1000, 700], 'recs': [{'k': 'd', 'id': 'bubble-m1', 'b': [100, 50, w, h], 'mask': [0, 0, 1000, 700]}, T('a reply', [113, 60, 100, 18]), T('00:38', [600, 82, 40, 18])]}
    assert not check(B(59), {}) and {f['rule'] for f in check(B(150), {})} == {'void'} and {f['rule'] for f in check(B(59, 648), {})} == {'bubble-w'}
    thin = lambda w, h: {'win': [1000, 700], 'recs': [T('New thread', [300, 60, w, h])]}
    assert {f['rule'] for f in check(thin(12, 320), {})} == {'crushed'} and not check(thin(60, 36), {}) and not check(thin(0, 25), {}), 'a letter a line; two lines of a narrow button'
    print('check.py: self-test ok')
