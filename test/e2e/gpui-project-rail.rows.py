# Rows of gpui-project-rail.py, run inside gpui-f-rows.py's harness: each project's page with the rail shut, a pane open beside it, and a split;
# then the way from a page to its thread and back. Checks pass from what the client reported (its controls) and what the hub logged.
def pause(s=1.2): time.sleep(s)
theme = os.environ.get('RAIL_THEME', 'dark'); size = os.environ.get('ROWS_SCREEN', '1440x900').split('x')[0]
pre = '%s-%s-%s' % (os.environ.get('RAIL_SHOT', 'before'), theme, size)
HARD = ['Board', 'Schematic', '3D', 'Mech', 'Files', 'Diff', 'Review', 'Browser', 'Terminal']; CODE = ['Files', 'Diff', 'Browser', 'Terminal']
def drawn(prefix):
    """The controls with this prefix as drawn in the last frame, top to bottom (the client's controls report)."""
    rows = [(v['rect']['y'], k[len(prefix):]) for k, v in ctrls().items() if k.startswith(prefix) and (v.get('rect') or {}).get('w', 0) > 0]
    return [n for _, n in sorted(rows)]
def rail_now(): return drawn('rail:')
def press_rail(name, shift=False):
    c = ctrls().get('rail:' + name)
    if not c or (c.get('rect') or {}).get('w', 0) <= 0: return False
    r = c['rect']; x, y = int(r['x'] + r['w'] / 2), int(r['y'] + r['h'] / 2)
    if shift: xin('down', 'Shift_L'); xin('click', x, y); xin('up', 'Shift_L')
    else: xin('click', x, y)
    xin('move', 520, 18)   # off the rail: no hover state or tooltip in the picture
    return True
def panes():
    """The viewer tiles on show, as (tile id, page kind): from the controls their headers registered in the last frame."""
    out = {}
    for k, v in ctrls().items():
        m = re.match(r'^pane-tool:([a-z0-9]+):tile:(t\d+):', k)
        if m and (v.get('rect') or {}).get('w', 0) > 0: out[m.group(2)] = m.group(1)
    return sorted(out.items())
LABEL = {'3d': '3D'}
def shut_panes():
    for _ in range(4):
        ps = panes()
        if not ps: return True
        if len(ps) > 1: click_ctl('tile:%s:close' % ps[-1][0])
        else: press_rail(LABEL.get(ps[0][1], ps[0][1].capitalize()))   # the lit row pressed again shuts the one pane
        pause(1.5)
    return not panes()
def threads(pid): return [e['id'] for e in events() if e.get('$') == 'ThreadCreated' and e.get('project') == pid]
results = {}
# a turn that writes a file in each project with threads, so the Diff badge has a count (the stand-in agent's `zqwrite`)
if os.environ.get('RAIL_SHOT', 'before') != 'before' or os.environ.get('RAIL_TURNS'):
    for tid in ('h1', 's1'):
        click_ctl('thread:' + tid); pause(2.5); xin('type', 'zqwrite notes-%s.txt zqshort' % tid); pause(0.4); xin('key', 'Return')
        done = until(lambda: any(e.get('$') == 'TurnChanged' and e.get('thread') == tid and e.get('state') == 'completed' and e.get('at', 0) >= now for e in events()), 30)
        log('turn-' + tid, done, 'a turn of %s wrote a file' % tid); pause(1.5)
for pid, name, want_rail in [('hw', 'boost-48v', HARD), ('sw', 'firmware-bms', CODE), ('hw0', 'pogo-test-jig', [r for r in HARD if r != 'Mech']), ('sw0', 'docs-site', CODE)]:
    before = threads(pid)
    ok = click_ctl('project:' + pid); xin('move', 520, 18); pause(3)
    got = rail_now(); shot('%s-%s-closed' % (pre, name))
    log('rail-' + pid, ok and got == want_rail, 'page of %s: rail %s (want %s)' % (name, got, want_rail))
    log('closed-' + pid, not panes(), 'page of %s opens with no pane of another project: %s' % (name, panes()))
    opened = press_rail('Files'); pause(4); shot('%s-%s-open' % (pre, name))
    log('open-' + pid, opened and len(panes()) == 1 and rail_now() == want_rail, 'Files opens beside the page of %s: panes %s, rail %s' % (name, panes(), rail_now()))
    first = 'Board' if 'Board' in want_rail else 'Diff'
    split = press_rail(first, shift=True); pause(4.5); shot('%s-%s-split' % (pre, name))
    log('split-' + pid, split and len(panes()) == 2, '%s beside Files on the page of %s: panes %s' % (first, name, panes()))
    made = [t for t in threads(pid) if t not in before]
    log('threads-' + pid, len(made) == (0 if before else 1), 'threads made by the presses on %s: %s' % (name, made))
    results[pid] = {'rail': got, 'made': made, 'ctrls': sorted(ctrls().keys())}
    if pid == 'hw':
        # the page, its thread, the page again: the panes are the same ones
        host = [k for k in ctrls() if k.startswith('thread:h')]
        click_ctl('thread:h1'); pause(3); shot('%s-%s-thread' % (pre, name)); in_thread = len(panes())
        click_ctl('project:' + pid); xin('move', 520, 18); pause(3); shot('%s-%s-back' % (pre, name))
        log('persist-' + pid, in_thread == 2 and len(panes()) == 2, 'the page\'s two panes in its thread (%d) and back on the page (%d)' % (in_thread, len(panes())))
        press_rail('Terminal'); pause(3); shot('%s-%s-terminal' % (pre, name)); press_rail('Terminal'); pause(1.5)
        # a loaded page in the Browser (its dot), when the hub has its browser helper (BACKPLANE_BROWSER): the rig's own start page
        press_rail('Browser'); pause(12)
        xin('move', 520, 18); shot('%s-%s-browser' % (pre, name))
    log('shut-' + pid, shut_panes(), 'the panes of %s shut' % name)
json.dump(results, open(P('results.json'), 'w'), indent=1)
