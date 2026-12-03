# Rows of gpui-project-rail.py, run inside gpui-f-rows.py's harness: each project's page with the rail shut, a pane open beside it, and a split.
def pause(s=1.2): time.sleep(s)
theme = os.environ.get('RAIL_THEME', 'dark'); pre = os.environ.get('RAIL_SHOT', 'before') + '-' + theme
HARD = ['Board', 'Schematic', '3D', 'Mech', 'Files', 'Diff', 'Review', 'Browser', 'Terminal']; CODE = ['Files', 'Diff', 'Browser', 'Terminal']
def rail_now():
    """The rail's rows as drawn in the last frame, top to bottom (the client's controls report)."""
    c = ctrls(); rows = [(v['rect']['y'], k[5:]) for k, v in c.items() if k.startswith('rail:') and (v.get('rect') or {}).get('w', 0) > 0]
    return [n for _, n in sorted(rows)]
def press_rail(name, shift=False):
    c = ctrls().get('rail:' + name)
    if not c or (c.get('rect') or {}).get('w', 0) <= 0: return False
    r = c['rect']; x, y = int(r['x'] + r['w'] / 2), int(r['y'] + r['h'] / 2)
    if shift: xin('down', 'Shift_L'); xin('click', x, y); xin('up', 'Shift_L')
    else: xin('click', x, y)
    return True
results = {}
for pid, name, want_rail in [('hw', 'boost-48v', HARD), ('sw', 'firmware-bms', CODE), ('hw0', 'pogo-test-jig', [r for r in HARD if r != 'Mech']), ('sw0', 'docs-site', CODE)]:
    ok = click_ctl('project:' + pid); pause(3)
    got = rail_now(); shot('%s-%s-closed' % (pre, name))
    log('rail-' + pid, ok and got == want_rail, 'page of %s: rail %s (want %s)' % (name, got, want_rail))
    opened = press_rail('Files'); pause(3.5); shot('%s-%s-open' % (pre, name))
    r = rects(); pane = r.get('viewer') or r.get('pane') or {}
    first = 'Board' if 'Board' in want_rail else 'Diff'
    split = press_rail(first, shift=True); pause(4); shot('%s-%s-split' % (pre, name))
    results[pid] = {'rail': got, 'opened': opened, 'split': split, 'rects': {k: v for k, v in rects().items()}}
    # shut the panes this page opened, so the next page starts with the rail alone
    xin('key', 'Escape'); pause(0.8); xin('key', 'Escape'); pause(0.8)
json.dump(results, open(P('results.json'), 'w'), indent=1)
