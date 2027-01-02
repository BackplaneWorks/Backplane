"""Offline regression tests for android.py. Run with python3 test/e2e/layout/test_android.py."""
import contextlib, io, json, runpy, subprocess, sys, tempfile, unittest, warnings
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
PKG = 'dev.backplane.mobile.gpui'
with patch.object(sys, 'path', [str(HERE), *sys.path]):
    import android_check as ck

def node(text='', y=0, cls='TextView', kids='', attrs=''):
    return (f'<node package="{PKG}" class="android.widget.{cls}" text="{text}" '
            f'bounds="[10,{y}][210,{y+20}]" {attrs}>{kids}</node>')

def page(*nodes):
    return '<displays><window><hierarchy rotation="1">' + ''.join(nodes) + '</hierarchy></window></displays>'

def scroller(*nodes):
    return f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,130][600,330]">{"".join(nodes)}</node>'

def action(text, top, height=48, x=10, width=48, kids=''):
    return (f'<node package="{PKG}" class="android.view.View" clickable="true" '
            f'text="{text}" bounds="[{x},{top}][{x+width},{top+height}]">{kids}</node>')

def settled(*frames):
    return [x for frame in frames for x in (frame, frame)]

def home_tabs(y=60):
    # as on the phone: the open tab is the one that cannot be pressed
    tab = lambda text, x: node(cls='View', kids=f'<node package="{PKG}" class="android.widget.TextView" text="{text}" bounds="[{x},{y}][{x+48},{y+48}]"/>',
                               attrs='' if text == 'Crew' else 'clickable="true"')
    return node(cls='View', kids=tab('Projects', 10) + tab('Focus', 70) + tab('Crew', 130))

def home_page(*nodes, tabs=home_tabs()):
    return page(node(cls='View', kids=node('Backplane', cls='View') + node('hub'), attrs='clickable="true"'),
                node('Search'), node('Settings'), tabs, *nodes)

def folder(y=294):
    return action('', y - 12, 48, width=300, kids=node('proj', y))

# home_page's tabs. A press shows the same Home again and is not in a test's actions or frames (test_home_tab has it).
TAB = ('input tap 34 84', 'input tap 94 84', 'input tap 154 84')

def drive(name, *frames, home=None, orient='landscape'):
    """Run the CLI, including scenario selection, reporting and exit status, with only fake I/O."""
    actions = []
    home = home or home_page(scroller(folder()))
    project = page(*(node('e2e thread %d' % i) for i in range(3)))
    setup = [] if name.startswith('pair-') else [page(node('Pair')), home, project]
    if name in ('home', 'bench', 'project', 'new-thread'): setup = setup[:2]
    if name == 'settings-improvements': setup[-1] = page(node('About'))
    dumps = iter([home, *setup, *frames])
    shown, again = None, False
    def adb(args, **opts):
        cmd = args[4]
        nonlocal shown, again
        if cmd in TAB: again, reply = True, ''
        elif cmd == 'uiautomator':
            reply, again = shown if again else next(dumps), False
            shown = reply
            if isinstance(reply, Exception): raise reply
            if orient == 'portrait': reply = reply.replace('rotation="1"', 'rotation="0"')
        elif cmd == 'screencap':
            actions.append('shot')
            reply = b'\x89PNG'
        else:
            actions.append(cmd)
            reply = 'mInputShown=true' if 'mInputShown' in cmd and any(a.startswith('input text') for a in actions) else ''
            if 'topResumedActivity' in cmd: reply = PKG
        return subprocess.CompletedProcess(args, 0, stdout=reply)
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp)
        (out / 'fx').write_text('{"url":"http://127.0.0.1:3883","token":"test"}')
        args = ['android.py', '--out', tmp, '--fixture', str(out / 'fx'), '--sizes', 'small', '--font', '1.3',
                '--orient', orient, '--only', name, '--pages', '3', '--adb', 'fake']
        with patch.object(sys, 'argv', args), patch.object(sys, 'path', sys.path[:]), patch('time.sleep'), \
             patch('subprocess.run', adb), patch('urllib.request.urlopen', return_value=io.StringIO('{"link":"test"}')), \
             patch.dict(sys.modules, PIL=None), contextlib.redirect_stdout(io.StringIO()), warnings.catch_warnings():
            warnings.simplefilter('ignore', ResourceWarning)  # the CLI uses json.load(open(...))
            try: runpy.run_path(str(HERE / 'android.py'), run_name='__main__')
            except SystemExit as e: status = e.code
        result, = json.loads((out / 'report.json').read_text())
        tree = out / f'small-{orient}-f1.3' / 'trees' / (name + '.xml')
        return status, [f['text'] for f in result['new']], actions, tree.read_text() if tree.exists() else None

def composer(i, draft='', working=False):
    return page(node('e2e thread %d' % i), node('working' if working else 'finished', 50),
                node(draft, 150, 'EditText', attrs='focused="true"'), node('Stop' if working else 'Send', 250))

class AndroidTest(unittest.TestCase):
    def test_files(self):
        top = page(node('Viewer · e2e thread 0'), node('Files', 40, 'HorizontalScrollView'), scroller(node('fixtures', 150)))
        last = page(scroller(node('readme.txt', 250)))
        args = 'thread-viewer', page(node('Viewer'))
        status, errors, actions, saved = drive(*args, *settled(top, last, last))
        self.assertEqual((status, errors, saved), (0, [], top))
        swipe = next(a for a in actions if a.startswith('input swipe'))
        self.assertLess(actions.index('shot'), actions.index(swipe))
        x, start, x2, end, _ = map(int, swipe.split()[2:])
        self.assertTrue(0 < x == x2 < 600 and 130 < end < start < 330)
        self.assertEqual(drive(*args, *settled(top, top))[:2], (1, ['readme.txt']))
        bad = top.replace('text="fixtures"', 'text="fixtures" clickable="true"')
        self.assertEqual(drive(*args, *settled(bad, last, last))[:2], (1, ['fixtures']))

    def test_landscape_welcome(self):
        top = page(scroller(node('Welcome to Backplane', 150)))
        last = page(scroller(node('Get started', 150), node('Try demo', 240)))
        self.assertEqual(drive('pair-start', *settled(top, last, last))[:2], (0, []))
        self.assertEqual(drive('pair-start', *settled(top, top))[:2], (1, ['Get started', 'Try demo']))

    def test_expanded_form(self):
        args = 'pair-code', page(node('Get started')), page(node('Continue')), page(node('Type a short code'))
        top = page(scroller(node('Pair your computer', 150), node('', 200, 'EditText')))
        last = page(scroller(node('Type a short code', 140), node('', 180, 'EditText'),
                             node('', 220, 'EditText'), node('Connect', 270)))
        status, errors, actions, saved = drive(*args, *settled(last, top, last, last))
        self.assertEqual((status, errors, saved), (0, [], top))
        swipe = next(a for a in actions if a.startswith('input swipe'))
        self.assertLess(actions.index(swipe), actions.index('shot'))
        self.assertLess(int(swipe.split()[3]), int(swipe.split()[5]))
        middle = page(scroller(node('', 150, 'EditText'), node('Paste', 200), node('Type a short code', 260)))
        bottom = last.replace(node('Type a short code', 140), '')
        self.assertEqual(drive(*args, *settled(top, middle, bottom, bottom))[:2], (0, []))
        one = last.replace(node('', 180, 'EditText'), '')
        self.assertEqual(drive(*args, *settled(top, one, one))[:2], (1, ['short code inputs']))
        self.assertEqual(drive(*args, *settled(last, last, last))[:2], (1, ['Pair your computer']))
        clipped = top.replace('[10,150][210,170]', '[10,130][210,132]')
        self.assertEqual(drive(*args, *settled(clipped, clipped, last, last))[:2], (1, ['Pair your computer']))

        # A failed rewind must preserve touch evidence but cannot prove the
        # title, toggle or inputs from a forward pass through the form.
        bad = page(scroller(action('Open', 135, 32), node('', 180, 'EditText'),
                            node('', 220, 'EditText'), node('Connect', 270)))
        self.assertEqual(drive(*args, *settled(bad), subprocess.TimeoutExpired('dump', 10))[:2],
                         (1, ['pair-code', 'Open', 'Pair your computer', 'Type a short code', 'Connect', 'short code inputs']))

    def test_short_code_at_screen_edge(self):
        args = 'pair-code', page(node('Get started')), page(node('Continue')), page(node('Type a short code'))
        def form(*kids):
            return page(scroller(*kids).replace('[0,130][600,330]', '[51,89][592,360]'))
        def field(y, height):
            return node('', y, 'EditText').replace(f'[10,{y}][210,{y+20}]', f'[91,{y}][482,{y+height}]')
        # The link field's bottom and the toggle's top both move up 219 px.
        title = 'Type a short code'
        top = form(node('Pair your computer', 100), field(255, 48), action(title, 319, 41, 79, 153))
        last = form(field(65, 19), action(title, 100, 48, 79, 153), node('', 158, 'EditText'),
                    node('', 218, 'EditText'), node('Connect', 286))
        self.assertEqual(drive(*args, *settled(top, last, last))[:2], (0, []))
        for bad in (last.replace('[232,148]', '[232,141]'), last.replace('[482,84]', '[482,85]')):
            self.assertEqual(drive(*args, *settled(top, bad, bad))[:2], (1, [title]))

    def test_improvements_capture(self):
        name, prompt = 'settings-improvements', 'What would you like to improve?'
        args = name, page(node('Improvements'))
        lost = page(node('Notifications')).replace(PKG, 'com.android.systemui')
        title = node('Improvements', 30)
        partial = page(title, scroller(node('Other text', 170)))
        def form(y=210, height=48):
            return page(title, scroller(node(prompt, 150), action('Open', y, height)))

        # The known failure to navigate is still known. Once the final tap
        # succeeds, even losing the app after seeing both texts must fail.
        self.assertEqual(drive(name, *([page(node('About'))] * 10))[:2], (0, []))
        self.assertEqual(drive(*args, *settled(form(), form()))[:2], (0, []))
        self.assertEqual(drive(*args, *settled(partial, partial))[:2], (1, [prompt]))
        self.assertEqual(drive(*args, *([lost] * 4))[:2], (1, [name, 'Improvements', prompt]))
        status, errors, actions, saved = drive(*args, *settled(partial), *([lost] * 4))
        self.assertEqual((status, errors, saved), (1, [name, prompt], partial))
        self.assertTrue(any(a.startswith('input swipe') for a in actions))
        self.assertEqual(actions[-4:], ['wm size reset', 'wm density reset', 'settings put system font_scale 1.0',
                                        'cmd window user-rotation free'])
        self.assertEqual(drive(*args, *settled(form()), *([lost] * 4))[:2], (1, [name]))
        short = form(height=32)
        self.assertEqual(drive(*args, *settled(short, short))[:2], (1, ['Open']))
        self.assertEqual(drive(*args, *settled(short), subprocess.TimeoutExpired('dump', 10))[:2],
                         (1, [name, 'Open']))
        moving = [form(y, 32) for y in (210, 215, 220, 225)]
        self.assertEqual(drive(*args, *moving)[:2], (1, [name, 'Improvements', prompt]))

    def test_improvements_scroll(self):
        name, prompt = 'settings-improvements', 'What would you like to improve?'
        args = name, page(node('Improvements'))
        title = node('Improvements', 30)
        top = page(title, scroller(node(prompt, 150)))
        bottom = page(title, scroller(node('Project', 150)))
        home = page(node('Backplane', 30), scroller(node('Other text', 150)))
        lost = page(node('Notifications')).replace(PKG, 'com.android.systemui')

        # The prompt can scroll away. A transient frame cannot prove a page change.
        self.assertEqual(drive(*args, *settled(top), home, *settled(bottom, bottom))[:2], (0, []))
        status, errors, actions, saved = drive(*args, *settled(top), lost, *settled(home, home))
        self.assertEqual((status, errors, saved), (1, [name], top))
        self.assertEqual(sum(a.startswith('input swipe') for a in actions), 1)
        self.assertEqual(actions[-4:], ['wm size reset', 'wm density reset', 'settings put system font_scale 1.0',
                                        'cmd window user-rotation free'])

        # A reverse drag can reveal the prompt and the full action. The same
        # row on About cannot prove either, even if it says Improvements.
        cut = page(title, scroller(action('Open', 130, 32), node('Project', 180)))
        form = scroller(node('Improvements', 150), node(prompt, 185), action('Open', 214), node('Project', 280))
        full, about = page(title, form), page(node('About', 30), form)
        self.assertEqual(drive(*args, *settled(cut, full, cut, cut))[:2], (0, []))
        self.assertEqual(drive(*args, *settled(cut, about, about))[:2], (1, [name, 'Open', prompt]))
        self.assertEqual(drive(*args, *settled(top, bottom, about, about))[:2], (1, [name]))
        self.assertEqual(drive(*args, *settled(page(form), page(form)))[:2], (1, [name, 'Improvements', prompt]))

    def test_project_after_picker(self):
        menu = scroller(node('Add a hub\u2026', 140), node('Terminals', 200))
        end = home_page(scroller(node('Projects', 180), folder()))
        project = page(node('New thread in proj', 60))
        screen = page(node('New thread · proj'), node('Start', 210))
        # The popup alone, above the activity, or in the same hierarchy.
        for first in (page(menu), page(menu).replace('</displays>', end.split('<displays>')[1]),
                      home_page(scroller(folder()), menu)):
            status, errors, actions, saved = drive('new-thread', end, project, screen, home=first)
            self.assertEqual((status, errors, saved), (0, [], screen))
            self.assertEqual([a for a in actions if a.startswith('input ')],
                             ['input tap 110 10', 'input keyevent KEYCODE_BACK', 'input tap 110 304', 'input tap 110 70'])
        # No popup, folder already flush with the bottom. No Back or swipe.
        status, errors, actions, saved = drive('new-thread', project, screen, home=end)
        self.assertEqual((status, errors, saved), (0, [], screen))
        self.assertEqual([a for a in actions if a.startswith('input ')],
                         ['input tap 110 10', 'input tap 110 304', 'input tap 110 70'])

    def test_project_seek(self):
        chips = home_page(scroller(action('proj', 155), node('proj', 220, 'View'), node('Projects', 270)))
        end = home_page(scroller(folder()))
        project = page(node('New thread in proj', 60))
        screen = page(node('New thread · proj'), node('Start', 210))
        def seek(start, *positions):
            status, errors, actions, saved = drive('new-thread', *positions, end, project, screen, home=start)
            self.assertEqual((status, errors, saved), (0, [], screen))
            self.assertEqual([a for a in actions if a.startswith('input tap')],
                             ['input tap 110 10', 'input tap 110 304', 'input tap 110 70'])
            return [int(a.split()[3]) - int(a.split()[5]) for a in actions if a.startswith('input swipe')]
        # A clipped label needs a drag towards the hidden part of its row.
        self.assertEqual(seek(home_page(scroller(folder(310)))), [100])
        self.assertEqual(seek(home_page(scroller(folder(130)))), [-100])
        # Keep going past Projects, but search back from below the folder.
        self.assertEqual(seek(chips, chips, chips), [160, 100, 100])
        tail = home_page(scroller(node('History', 160)))
        self.assertEqual(seek(tail, tail, tail), [160, 100, -100])
        plain = home_page(scroller(action('', 160, width=300, kids=node('Crew', 170)))).replace('ScrollView', 'View')
        self.assertEqual(seek(plain, chips), [160, 160])
        # Neither an incomplete Home nor the same label on another screen
        # can supply a swipe or a tap. Recover only on a fresh Home.
        self.assertEqual(seek(home_page(), chips, page(scroller(folder())), home_page()), [160])
        sliver = chips.replace('[0,130][600,330]', '[0,130][600,135]')
        self.assertEqual(seek(sliver, home_page(scroller(folder()), scroller(node('other', 150)))), [])
        self.assertEqual(seek(chips.replace('[0,130][600,330]', '[0,130][600,490]')), [184])
        self.assertEqual(seek(chips, subprocess.TimeoutExpired('dump', 10), '<displays><bad></displays>'), [160])

    def test_portrait_project_after_picker(self):
        # 360 x 640, font 1.3, Home below the star banner and above the gesture bar.
        def listing(*rows):
            return home_page(scroller(*rows)).replace('[0,130][600,330]', '[0,208][360,616]')
        menu = page(node('Add a hub\u2026'), node('Terminals', 50))
        top = listing(node('Crew', 220))
        middle = listing(scroller(action('proj', 280)), node('UNREAD', 400))
        end = listing(node('Projects', 480), folder(578))
        project = page(node('New thread in proj', 60))
        screen = page(node('New thread · proj'), node('Start', 210))
        status, errors, actions, saved = drive('new-thread', top, middle, end, project, screen,
                                               home=menu, orient='portrait')
        self.assertEqual((status, errors, saved), (0, [], screen.replace('rotation="1"', 'rotation="0"')))
        self.assertEqual([a for a in actions if a.startswith('input ')],
                         ['input tap 110 10', 'input keyevent KEYCODE_BACK',
                          'input swipe 180 514 180 310 510', 'input swipe 180 514 180 310 510',
                          'input tap 110 588', 'input tap 110 70'])

    def test_project_seek_leaves_home(self):
        top = home_page(scroller(node('Crew', 150)))
        wrong = page(node('Back'), node('e2e thread 0', 60), scroller(folder()))
        end = home_page(scroller(folder()))
        project = page(node('New thread in proj', 60))
        screen = page(node('New thread · proj'), node('Start', 210))
        status, errors, actions, saved = drive('new-thread', wrong, top, end, project, screen, home=top)
        self.assertEqual((status, errors, saved), (0, [], screen))
        self.assertEqual([a.split()[1] for a in actions if a.startswith('input ')],
                         ['tap', 'swipe', 'keyevent', 'swipe', 'tap', 'tap'])
        # Don't keep pressing Back or trust a folder label on another page.
        status, errors, actions, saved = drive('new-thread', wrong, top, *([wrong] * 4), home=top)
        self.assertEqual((status, errors, saved), (1, ['new-thread'], None))
        self.assertEqual([a.split()[1] for a in actions if a.startswith('input ')],
                         ['tap', 'swipe', 'keyevent', 'swipe'])

    def test_home_tab(self):
        # The switch scrolled away with the list: go back up to it, then open the tab. A heading with its word is not it.
        low = home_page(scroller(node('Projects', 150), folder()), tabs='')
        top = home_page(scroller(folder()))
        status, errors, actions, saved = drive('bench', top, *settled(*[page(scroller(node('Projects', 150), folder()))] * 4), home=low)
        self.assertEqual((status, errors), (0, []))
        swipe = next(a for a in actions if a.startswith('input swipe'))
        self.assertLess(int(swipe.split()[3]), int(swipe.split()[5]))

    def test_missing_project(self):
        chips = home_page(scroller(action('proj', 160), node('proj', 220, 'View')))
        disabled = home_page(scroller(folder().replace('clickable', 'enabled="false" clickable')))
        lost = page(node('Notifications')).replace(PKG, 'com.android.systemui')
        for stale in (chips, disabled, home_page(), lost, page(scroller(folder())), home_page(scroller(folder(310)))):
            status, errors, actions, saved = drive('new-thread', *([stale] * 15), home=chips)
            self.assertEqual((status, errors, saved), (1, ['new-thread'], None))
            self.assertEqual([a for a in actions if a.startswith('input tap')], ['input tap 110 10'])
            self.assertLessEqual(sum(a.startswith('input swipe') for a in actions), 6)

    def test_project_tail(self):
        # A fixed header leaves a 200 dp list. The sixth thread is still
        # offscreen after the usual four half-list drags at --pages 3.
        def project(offset, height):
            rows = []
            for i in range(6):
                y = 210 + 125 * i - offset
                if 130 <= y < 330:
                    title = 'e2e thread %d' % i
                    rows.append(action(title, y, height, width=200) if i == 5 else node(title, y))
            if offset == 600: rows.append(node('Goal and notes', 300))
            return page(node('New thread in proj', 50), scroller(*rows))
        home = scroller(node('Crew', 150), action('proj', 220))
        folder = home_page(scroller(node('Projects', 150), action('', 230, width=300, kids=node('proj', 240))))
        for height, expected in ((48, (0, [])), (32, (1, ['e2e thread 5']))):
            frames = [project(y, height) for y in (0, 100, 200, 300, 400, 400, 500, 600, 600)]
            status, errors, actions, saved = drive('project', folder, frames[0], *settled(*frames), home=home_page(home))
            self.assertEqual((status, errors), expected)
            self.assertEqual(saved, frames[0])
            # Seek past Home chips, then use overlapping steps for the audit.
            drags = [list(map(int, a.split()[2:])) for a in actions if a.startswith('input swipe')]
            _, start, _, end, _ = drags[0]
            self.assertTrue(130 < end < start < 330 and start - end > 110)
            self.assertTrue(all(0 < y - y2 <= 110 for _, y, _, y2, _ in drags[1:]))

    def test_home(self):
        top = page(scroller(node('Crew', 150), node('Focus', 220)))
        cut = page(scroller(node('first', 260), action('link', 310, 20)))
        full = page(scroller(node('first', 160), action('link', 210)))
        last = page(scroller(node('Projects', 230)))
        # A previous position can be returned once after a drag.
        status, errors, actions, saved = drive('home', *settled(top, top), top, *settled(cut, full, last, last, last))
        self.assertEqual((status, errors, saved), (0, [], top))
        drags = [list(map(int, a.split()[2:])) for a in actions if a.startswith('input swipe')]
        self.assertEqual(len(drags), 5)   # the end of Home is tried twice: its last section varies
        for x, start, x2, end, ms in drags:
            self.assertTrue(0 < x == x2 < 600 and 130 < end < start < 330)
            self.assertTrue(start - end <= 110 and ms >= 450)
        self.assertEqual(drive('home', *settled(top, top, top, last, last, last))[:2], (0, []))
        self.assertEqual(drive('home', *settled(top, top, cut, full, full, full))[:2], (1, ['Projects']))
        self.assertEqual(drive('home', *settled(top, top, cut, cut, cut))[:2], (1, ['link', 'Projects']))
        self.assertEqual(drive('home', *settled(top, top), cut, full, cut, full)[:2], (1, ['home', 'Projects']))
        self.assertEqual(drive('home', *settled(top, top, cut), subprocess.TimeoutExpired('dump', 10))[:2],
                         (1, ['home', 'link', 'Projects']))
        bad = page(scroller(node('Crew', 150), action('open', 220, 32)))
        self.assertEqual(drive('home', *settled(bad), subprocess.TimeoutExpired('dump', 10))[:2],
                         (1, ['home', 'open', 'Focus', 'Projects']))

    def test_bench(self):
        folder = action('', 270, width=300, kids=node('proj', 280))
        end = page(scroller(action('proj', 106, 38), node('Projects', 190), folder))
        prev = page(scroller(action('proj', 166), node('Projects', 260)))
        status, errors, actions, saved = drive('bench', *settled(end, end, prev, end, end))
        self.assertEqual((status, errors, saved), (0, [], end))
        self.assertLess(actions.index('shot'), next(i for i, a in enumerate(actions) if a.startswith('input swipe')))
        # A clickable chip and an icon with the folder name cannot replace the row.
        chips = page(scroller(action('proj', 160), node('proj', 220, 'View'), node('Projects', 260)))
        self.assertEqual(drive('bench', *settled(page(scroller(folder)), chips, chips))[:2], (1, ['^proj$']))
        # Keep going past five landscape steps. The first header precedes the folder.
        before = [page(scroller(node(str(i), 150), action('proj', 190))) for i in range(5)]
        row = page(scroller(folder))
        self.assertEqual(drive('bench', *settled(*before, chips, row, row, row))[:2], (0, []))
        self.assertEqual(drive('bench', *settled(row, row, row, row))[:2], (1, ['Projects']))
        # A short action seen on the approach still counts after revealing the folder.
        bad = page(scroller(node('Projects', 160), action('open', 220, 32)))
        self.assertEqual(drive('bench', *settled(bad, row, row, row))[:2], (1, ['open']))

    def test_bench_straddling_top(self):
        # Home stopped just short of the end. The first 48 dp box straddles
        # the list top at 130 and cannot witness the subsequent fragment.
        def bench(y, height=48):
            folder = action('', y + height + 95, width=300, kids=node('proj', y + height + 105))
            return page(scroller(action('proj', y, height), node('Projects', y + height + 20), folder))
        first, end = bench(125), bench(106, 38)
        prev = page(scroller(action('proj', 166), node('Projects', 234)))
        status, errors, actions, saved = drive('bench', *settled(first, first, prev, end, end))
        self.assertEqual((status, errors, saved), (0, [], first))
        swipe = next(a for a in actions if a.startswith('input swipe'))
        self.assertLess(int(swipe.split()[3]), int(swipe.split()[5]))
        self.assertEqual(drive('bench', *settled(first, first, first, end, end))[:2], (1, ['proj']))

    def test_touch_evidence(self):
        def tree(*nodes):
            return ck.parse(page(scroller(*nodes)), PKG, 160, (640, 360))
        def touches(a, b):
            return [f['text'] for f in ck.check(a, {}, [[b]]) if f['rule'] == 'touch']
        cut = tree(node('anchor', 260), action('open', 310, 20))
        full = tree(node('anchor', 160), action('open', 210))
        self.assertEqual(touches(cut, full), [])
        for bad in (tree(action('open', 210)), tree(node('anchor', 160), action('open', 210, 46)),
                    tree(node('anchor', 160), action('open', 210, 47)),
                    tree(node('anchor', 160), action('open', 210).replace('clickable', 'enabled="false" clickable')),
                    tree(node('anchor', 160), action('open', 210, width=40)),
                    tree(node('anchor', 160), action('open', 210, x=80)),
                    tree(node('anchor', 160), action('open', 240)),
                    tree(node('anchor', 160), action('open', 210), action('open', 210))):
            self.assertEqual(touches(cut, bad), ['open'])
        self.assertEqual(touches(tree(node('anchor', 260), action('open', 300, 20)), full), ['open'])
        self.assertEqual(touches(tree(node('anchor', 260), action('open', 310, 20, width=40)), full), ['open'])
        # At 420 dpi a witness needs all 126 pixels, even if a single-frame
        # measurement would be within the checker's rounding tolerance.
        dense = tree(node('anchor', 260), action('open', 290, 40, width=126))
        dense['dpi'] = 420
        for height, expected in ((125, ['open']), (126, [])):
            witness = tree(node('anchor', 160), action('open', 190, height, width=126))
            witness['dpi'] = 420
            self.assertEqual(touches(dense, witness), expected)
        # A reported 48 px box still crossing the viewport is not a full exposure.
        partial = tree(node('anchor', 250), action('open', 300))
        self.assertEqual(touches(cut, partial), ['open'])
        self.assertEqual([f['text'] for f in ck.check_pages([cut, partial, full], {})], [])
        gap = tree(node('anchor', 230))
        self.assertEqual([f['text'] for f in ck.check_pages([cut, gap, full], {})], ['open'])
        # Same text and offset in another row, despite a shared moving caption.
        a = tree(node('shared', 220), node('first', 260), action('open', 310, 20))
        b = tree(node('shared', 150), node('second', 190), action('open', 240))
        self.assertEqual(touches(a, b), ['open'])
        # Same text, even in one row. The second slot stays inaccessible.
        def row(top, kids):
            return action('', top, height=330-top, width=400, kids=kids)
        # A shared status alone cannot identify the original row.
        a = tree(row(170, node('first', 180) + node('status', 280) + action('open', 310, 20)))
        b = tree(row(130, node('second', 130) + node('status', 180) + action('open', 210)))
        self.assertEqual(touches(a, b), ['open'])
        a = tree(row(220, node('row', 225) + action('open', 270) + action('open', 320, 10)))
        b = tree(row(140, node('row', 145) + action('open', 190)))
        self.assertEqual(touches(a, b), ['open'])
        c = tree(row(140, node('row', 145) + action('open', 190) + action('open', 240)))
        self.assertEqual(touches(a, c), [])

    def test_stream(self):
        draft = 'stream a long turn for the layout check'
        args = 'streaming', composer(1), composer(1, draft), composer(1, draft)
        busy, idle = composer(1, working=True), composer(1)
        self.assertEqual(drive(*args, busy, busy, busy, busy, idle)[:2], (0, []))
        status, errors, actions, _ = drive('streaming', busy)
        self.assertEqual((status, errors), (1, ['streaming']))
        self.assertNotIn('input tap 110 260', actions)   # unrelated pre-existing turn
        status, errors, actions, _ = drive('streaming', idle, composer(1, draft), composer(2, draft), *([composer(2)] * 6))
        self.assertEqual((status, errors), (1, ['streaming', 'cleanup']))
        self.assertNotIn('input tap 110 260', actions)
        wrong = composer(2, working=True).replace('</hierarchy>', node('e2e thread 1', 300) + '</hierarchy>')
        status, errors, actions, _ = drive(*args, wrong, wrong, *([wrong] * 6))
        self.assertEqual((status, errors), (1, ['e2e thread 1', 'cleanup']))
        self.assertEqual(actions.count('input tap 110 260'), 1)   # Send only
        status, errors, actions, _ = drive(*args, *([''] * 8), *([busy] * 6))
        self.assertEqual((status, errors), (1, ['streaming', 'cleanup']))
        self.assertEqual(actions.count('input tap 110 260'), 2)   # Send and one Stop
        status, errors, actions, _ = drive(*args, subprocess.TimeoutExpired('dump', 60), busy, idle)
        self.assertEqual((status, errors), (1, ['streaming']))
        self.assertEqual(actions.count('input tap 110 260'), 2)
        no_send = idle.replace('Send', 'Gone')
        self.assertEqual(drive(*args, busy, busy, busy, *([no_send] * 5))[:2], (1, ['cleanup']))

    def test_draft(self):
        idle = composer(2)
        typed = composer(2, 'typing with the keyboard open')
        args = 'composer-keyboard', idle, typed
        status, errors, actions, _ = drive('composer-keyboard', composer(2, 'existing text'))
        self.assertEqual((status, errors), (1, ['draft']))
        self.assertFalse(any('KEYCODE_DEL' in a or a.startswith('input text') for a in actions))
        self.assertEqual(drive(*args, typed, idle)[:2], (0, []))
        status, errors, actions, _ = drive('composer-keyboard', idle, *([''] * 4), typed, idle)
        self.assertEqual((status, errors), (1, ['draft']))
        self.assertEqual(sum('KEYCODE_DEL' in a for a in actions), 1)
        status, errors, actions, _ = drive(*args, *([typed] * 6))
        self.assertEqual((status, errors), (1, ['cleanup']))
        self.assertEqual(sum('KEYCODE_DEL' in a for a in actions), 1)
        status, errors, actions, _ = drive(*args, typed.replace('open"', 'open "'))
        self.assertEqual((status, errors), (1, ['cleanup']))
        self.assertFalse(any('KEYCODE_DEL' in a for a in actions))

    def test_zindex_toolbar_after_body(self):
        # DBar uses Modifier.zIndex(1f) so scrolled LazyColumn items never occlude top-bar buttons;
        # Compose emits higher-zIndex siblings after zIndex=0 body/scrollers in uiautomator dumps.
        name, prompt = 'settings-improvements', 'What would you like to improve?'
        args = name, page(node('Improvements'))
        form = scroller(node('Improvements', 150), node(prompt, 185), action('Open', 214), node('Project', 280))
        z_improvements = page(form, node('Improvements', 30))
        z_about = page(form, node('About', 30))
        self.assertEqual(drive(*args, *settled(z_improvements, z_improvements))[:2], (0, []))
        self.assertEqual(drive(*args, *settled(z_about, z_about))[:2], (1, [name, 'Improvements', prompt]))

        def z_composer(i, draft='', working=False, msg='earlier message'):
            badge = node('BETA', 28).replace('[10,28][210,48]', '[400,28][480,48]')
            return page(
                scroller(node(msg, 150)),
                node('working' if working else 'finished', 100),
                node(draft, 200, 'EditText', attrs='focused="true"'),
                node('Stop' if working else 'Send', 250),
                node('e2e thread %d' % i, 30),
                node('proj', 52),
                badge,
            )

        draft = 'stream a long turn for the layout check'
        s_idle, s_draft, s_busy = z_composer(1), z_composer(1, draft), z_composer(1, working=True)
        self.assertEqual(drive('streaming', s_idle, s_draft, s_draft, s_busy, s_busy, s_busy, s_busy, s_idle)[:2], (0, []))
        # A message inside the scroller naming e2e thread 1 must not fool toolbar_title on e2e thread 2,
        # nor may a non-scrollable short body emitted before DBar.
        wrong = z_composer(2, working=True, msg='e2e thread 1')
        self.assertEqual(drive('streaming', s_idle, s_draft, s_draft, wrong, wrong, *([wrong] * 6))[:2], (1, ['e2e thread 1', 'cleanup']))
        flat_wrong = page(
            node('e2e thread 1', 150),
            node('working', 100),
            node('', 200, 'EditText', attrs='focused="true"'),
            node('Stop', 250),
            node('e2e thread 2', 30),
        )
        self.assertEqual(drive('streaming', s_idle, s_draft, s_draft, flat_wrong, flat_wrong, *([flat_wrong] * 6))[:2], (1, ['e2e thread 1', 'cleanup']))

        k_idle, k_typed = z_composer(2), z_composer(2, 'typing with the keyboard open')
        self.assertEqual(drive('composer-keyboard', k_idle, k_typed, k_typed, k_idle)[:2], (0, []))

    def test_dismiss_anr_and_reuse_invite(self):
        anr = ('<displays><display id="0">'
               '<window id="1" bounds="[0,0][1080,2400]" layer="0"><hierarchy rotation="1">'
               + node('Pair', 500, attrs='clickable="true"')
               + '</hierarchy></window>'
               '<window id="2" bounds="[200,400][880,900]" layer="1"><hierarchy rotation="1">'
               + '<node index="0" text="Pixel Launcher isn\'t responding" resource-id="" class="android.widget.TextView" package="android" content-desc="" clickable="false" scrollable="false" enabled="true" bounds="[240,440][840,520]"/>'
               + '<node index="1" text="Close app" resource-id="" class="android.widget.Button" package="android" content-desc="" clickable="true" scrollable="false" enabled="true" bounds="[240,560][840,660]"/>'
               + '</hierarchy></window></display></displays>')
        home = home_page(scroller(node('Projects', 140), folder()))
        # Scenario 1 (home): Pair missing -> fails without consuming invite.
        # Scenario 2 (bench): reuses same invite, dismisses ANR overlay, taps Pair, succeeds.
        seq = [home, page(node('Waiting')), anr, page(node('Pair'))]
        def next_dump(): return seq.pop(0) if seq else home
        actions, invites = [], []
        def adb(args, **opts):
            cmd = args[4]
            if cmd == 'uiautomator': return subprocess.CompletedProcess(args, 0, stdout=next_dump())
            if cmd == 'screencap': actions.append('shot'); return subprocess.CompletedProcess(args, 0, stdout=b'\x89PNG')
            actions.append(cmd)
            return subprocess.CompletedProcess(args, 0, stdout=PKG if 'topResumedActivity' in cmd else '')
        def fake_open(req, timeout=10):
            invites.append(req.full_url)
            return io.StringIO('{"link":"http://127.0.0.1:3883/pair#invite=abc"}')
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            (out / 'fx').write_text('{"url":"http://127.0.0.1:3883","token":"test"}')
            args = ['android.py', '--out', tmp, '--fixture', str(out / 'fx'), '--sizes', 'small', '--font', '1.3',
                    '--orient', 'landscape', '--only', 'home,bench', '--pages', '1', '--adb', 'fake']
            with patch.object(sys, 'argv', args), patch.object(sys, 'path', sys.path[:]), patch('time.sleep'), \
                 patch('subprocess.run', adb), patch('urllib.request.urlopen', fake_open), \
                 patch.dict(sys.modules, PIL=None), contextlib.redirect_stdout(io.StringIO()), warnings.catch_warnings():
                warnings.simplefilter('ignore', ResourceWarning)
                try: runpy.run_path(str(HERE / 'android.py'), run_name='__main__')
                except SystemExit as e: status = e.code
            result, = json.loads((out / 'report.json').read_text())
        self.assertEqual([f['scenario'] for f in result['new'] if f['rule'] == 'no-frame'], ['home'])
        self.assertEqual(len(invites), 1)
        self.assertIn('input tap 540 610', actions)  # tapped Close app on ANR dialog

    def test_dismiss_anr_on_unpair_screens_and_clipped_small_dialog(self):
        # Small-screen Pixel Launcher ANR where button text is clipped/empty and only android:id/aerr_close is clickable.
        anr_small = ('<displays><display id="0">'
                     '<window id="2" bounds="[60,120][480,840]" layer="1"><hierarchy rotation="0">'
                     '<node index="0" text="Pixel Launcher isn\'t responding" resource-id="" class="android.widget.TextView" package="android" content-desc="" clickable="false" scrollable="false" enabled="true" bounds="[140,180][420,260]"/>'
                     '<node index="1" text="" resource-id="android:id/aerr_close" class="android.widget.Button" package="android" content-desc="" clickable="true" scrollable="false" enabled="true" bounds="[160,500][260,600]"/>'
                     '</hierarchy></window></display></displays>')
        welcome = ('<displays><display id="0"><window id="1" bounds="[0,0][540,960]" layer="0"><hierarchy rotation="0">'
                   + node('Welcome to Backplane', 100)
                   + action('Get started', 200, height=72, width=200)
                   + action('Try demo', 320, height=72, width=200)
                   + '</hierarchy></window></display></displays>')
        confirm = ('<displays><display id="0"><window id="1" bounds="[0,0][360,640]" layer="0"><hierarchy rotation="0">'
                   + node('Pair with this hub?', 100)
                   + action('Cancel', 200, height=72, x=20, width=140)
                   + action('Pair', 200, height=72, x=180, width=140)
                   + '</hierarchy></window></display></displays>')
        # Rotation check sees welcome (portrait rotation=0); pair-start sees anr_small then settles on welcome;
        # pair-confirm sees anr_small then recovers on confirm.
        seq = [welcome, anr_small, welcome, welcome, anr_small, confirm]
        def next_dump(): return seq.pop(0) if seq else confirm
        actions = []
        def adb(args, **opts):
            cmd = args[4]
            if cmd == 'uiautomator': return subprocess.CompletedProcess(args, 0, stdout=next_dump())
            if cmd == 'screencap': actions.append('shot'); return subprocess.CompletedProcess(args, 0, stdout=b'\x89PNG')
            actions.append(cmd)
            return subprocess.CompletedProcess(args, 0, stdout=PKG if 'topResumedActivity' in cmd else '')
        def fake_open(req, timeout=10):
            return io.StringIO('{"link":"http://127.0.0.1:3883/pair#invite=abc"}')
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            (out / 'fx').write_text('{"url":"http://127.0.0.1:3883","token":"test"}')
            args = ['android.py', '--out', tmp, '--fixture', str(out / 'fx'), '--sizes', 'small', '--font', '0.85',
                    '--orient', 'portrait', '--only', 'pair-start,pair-confirm', '--pages', '1', '--adb', 'fake']
            with patch.object(sys, 'argv', args), patch.object(sys, 'path', sys.path[:]), patch('time.sleep'), \
                 patch('subprocess.run', adb), patch('urllib.request.urlopen', fake_open), \
                 patch.dict(sys.modules, PIL=None), contextlib.redirect_stdout(io.StringIO()), warnings.catch_warnings():
                warnings.simplefilter('ignore', ResourceWarning)
                try: runpy.run_path(str(HERE / 'android.py'), run_name='__main__')
                except SystemExit as e: status = e.code
            result, = json.loads((out / 'report.json').read_text())
        self.assertEqual(status, 0, result['new'])
        self.assertEqual(result['new'], [])
        self.assertEqual(actions.count('input tap 210 550'), 2)  # dismissed aerr_close before both pair-start and pair-confirm
        self.assertIn('settings put secure anr_show_background 0', actions)

    def _run_small_portrait_f13(self, seq, only='thread-viewer'):
        seq = list(seq)
        actions, shown = [], []
        def adb(args, **opts):
            cmd = args[4]
            if cmd in TAB:
                seq.insert(0, shown[-1])
                return subprocess.CompletedProcess(args, 0, stdout='')
            if cmd == 'uiautomator':
                shown.append(seq[0])
                reply = seq.pop(0).replace('rotation="1"', 'rotation="0"')
                return subprocess.CompletedProcess(args, 0, stdout=reply)
            if cmd == 'screencap':
                actions.append('shot')
                return subprocess.CompletedProcess(args, 0, stdout=b'\x89PNG')
            actions.append(cmd)
            return subprocess.CompletedProcess(args, 0, stdout=PKG if 'topResumedActivity' in cmd else '')
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            (out / 'fx').write_text('{"url":"http://127.0.0.1:3883","token":"test"}')
            args = ['android.py', '--out', tmp, '--fixture', str(out / 'fx'), '--sizes', 'small', '--font', '1.3',
                    '--orient', 'portrait', '--only', only, '--pages', '3', '--adb', 'fake']
            with patch.object(sys, 'argv', args), patch.object(sys, 'path', sys.path[:]), patch('time.sleep'), \
                 patch('subprocess.run', adb), patch('urllib.request.urlopen', return_value=io.StringIO('{"link":"test"}')), \
                 patch.dict(sys.modules, PIL=None), contextlib.redirect_stdout(io.StringIO()), warnings.catch_warnings():
                warnings.simplefilter('ignore', ResourceWarning)
                try: runpy.run_path(str(HERE / 'android.py'), run_name='__main__')
                except SystemExit as e: status = e.code
            result, = json.loads((out / 'report.json').read_text())
        return status, result['new'], actions

    def test_thread_viewer_scroll_small_portrait_f13(self):
        # Reproduce small portrait f1.3 (360x640 dp): fixed project header ends at y=284,
        # leaving a 356 dp LazyColumn (>= H/2 = 320 dp) with 151 dp rows and e2e thread 0
        # in the middle of Done (6). locate_thread must drag inside [284, 640] with >=450 ms
        # overlap and never emit a 300 ms swipe_up fling (512 -> 256).
        def proj_list(*rows):
            return page(
                node('New thread in proj', 80),
                f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,284][360,640]">'
                + ''.join(rows) + '</node>',
                node('proj', 30),
            )
        home = home_page(
            f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,208][360,616]">'
            + folder(578) + '</node>'
        )
        p0 = proj_list(node('Done (6)', 290), node('e2e thread 1', 330), node('e2e thread 4', 481))
        p1 = proj_list(node('e2e thread 5', 340), node('e2e thread 0', 491))
        viewer_top = page(node('Viewer · e2e thread 0', 30), node('Files', 80, 'HorizontalScrollView'),
                          scroller(node('fixtures', 150), node('readme.txt', 250)))
        status, new, actions = self._run_small_portrait_f13([
            home, page(node('Pair')), home, p0, p1, page(node('Viewer', 30)), *settled(viewer_top, viewer_top),
        ])
        self.assertEqual((status, new), (0, []))
        viewer_tap = actions.index('input tap 110 40')
        swipes = [list(map(int, a.split()[2:])) for a in actions[:viewer_tap] if a.startswith('input swipe')]
        self.assertTrue(swipes)
        for sw in swipes:
            x1, y1, x2, y2, ms = sw
            self.assertEqual((x1, x2), (180, 180))
            self.assertTrue(284 < y2 < y1 < 640, sw)
            self.assertGreaterEqual(ms, 450)

    def test_thread_lookup_reverses_only_on_stall_and_unfolds(self):
        # Walking >4 steps on a short list must not rewind prematurely at k == 4;
        # wait through Loading..., reverse when stalled or when Goal and notes is reached
        # (even if a row's relative age ticks), unfold a closed Done (6), then scan down.
        def proj_list(*rows):
            return page(
                node('New thread in proj', 50),
                f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,284][360,640]">'
                + ''.join(rows) + '</node>',
                node('proj', 30),
            )
        home = home_page(
            f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,208][360,616]">'
            + folder(578) + '</node>'
        )
        loading = page(node('proj', 30), node('Loading…', 150))
        steps = [proj_list(node(f'e2e thread {i}', 340)) for i in (1, 2, 3, 4, 5)]
        bottom_goal = proj_list(node('e2e thread 5', 340), node('24m', 370), node('Goal and notes', 520))
        closed_fold = proj_list(node('Done (6)', 310), node('Goal and notes', 360))
        found = proj_list(node('e2e thread 0', 420))
        viewer_top = page(node('Viewer · e2e thread 0', 30), node('Files', 80, 'HorizontalScrollView'),
                          scroller(node('fixtures', 150), node('readme.txt', 250)))
        status, new, actions = self._run_small_portrait_f13([
            home, page(node('Pair')), home,
            loading, *steps, bottom_goal,  # 5 forward drags + Goal and notes at bottom -> reverses immediately
            closed_fold,                   # taps Done (6), resets direction downward
            steps[0], found,               # scans down to e2e thread 0
            page(node('Viewer', 30)), *settled(viewer_top, viewer_top),
        ])
        self.assertEqual((status, new), (0, []))
        viewer_tap = actions.index('input tap 110 40')
        swipes = [list(map(int, a.split()[2:])) for a in actions[:viewer_tap] if a.startswith('input swipe')]
        dirs = ['down' if y1 > y2 else 'up' for _, y1, _, y2, _ in swipes]
        self.assertEqual(dirs, ['down'] * 5 + ['up', 'down'])
        self.assertIn('input tap 110 320', actions[:viewer_tap])  # tapped Done (6)

    def test_thread_lookup_clipped_edge_and_home_retry(self):
        # 1) A single slow Home sample does NOT double-tap ^proj$; two consecutive Home
        #    samples (swallowed tap, even with e2e thread 0 visible in UNREAD) retry ^proj$ once.
        # 2) If e2e thread 0 is clipped at the list bottom (y2 == 640), nudge carefully
        #    inside the list before tapping.
        def proj_list(*rows):
            return page(
                node('New thread in proj', 50),
                f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,284][360,640]">'
                + ''.join(rows) + '</node>',
                node('proj', 30),
            )
        home_with_unread = home_page(
            f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,208][360,616]">'
            + node('e2e thread 0', 320) + folder(578) + '</node>'
        )
        clipped = proj_list(node('e2e thread 0', 620))  # bounds [10,620][210,640] -> y2 == bottom
        clear = proj_list(node('e2e thread 0', 460))
        viewer_top = page(node('Viewer · e2e thread 0', 30), node('Files', 80, 'HorizontalScrollView'),
                          scroller(node('fixtures', 150), node('readme.txt', 250)))
        # Slow navigation (1 Home sample, then ProjectPageScreen): must NOT double-tap ^proj$.
        status, new, actions = self._run_small_portrait_f13([
            home_with_unread, page(node('Pair')), home_with_unread,
            home_with_unread, clear,
            page(node('Viewer', 30)), *settled(viewer_top, viewer_top),
        ])
        self.assertEqual((status, new), (0, []))
        taps = [a for a in actions if a.startswith('input tap')]
        self.assertEqual(taps, ['input tap 110 10', 'input tap 110 588', 'input tap 110 470', 'input tap 110 40'])

        # Swallowed tap (2 consecutive Home samples): retries ^proj$ once, then nudges clipped thread 0.
        status, new, actions = self._run_small_portrait_f13([
            home_with_unread, page(node('Pair')), home_with_unread,
            home_with_unread, home_with_unread,
            clipped, clear,
            page(node('Viewer', 30)), *settled(viewer_top, viewer_top),
        ])
        self.assertEqual((status, new), (0, []))
        taps = [a for a in actions if a.startswith('input tap')]
        self.assertEqual(taps, ['input tap 110 10', 'input tap 110 588', 'input tap 110 588',
                                'input tap 110 470', 'input tap 110 40'])
        self.assertNotIn('input tap 110 330', taps)  # never tapped Home's UNREAD e2e thread 0

    def test_streaming_waits_for_ime_and_cleans_unfocused_or_partial_draft(self):
        draft = 'stream a long turn for the layout check'
        partial = 'stream a turn for layout check'  # dropped words in the middle (non-contiguous subsequence)
        idle = composer(1)
        unfocused_full = composer(1, draft).replace('focused="true"', 'focused="false"')
        unfocused_partial = composer(1, partial).replace('focused="true"', 'focused="false"')
        focused_partial = composer(1, partial)
        # 1) type waits for keyboard_up (dumpsys input_method) *between* tapping EditText and input text.
        busy = composer(1, working=True)
        status, errors, actions, _ = drive('streaming', idle, composer(1, draft), composer(1, draft), busy, busy, busy, busy, idle)
        self.assertEqual((status, errors), (0, []))
        field_tap_idx = actions.index('input tap 110 160')
        type_idx = next(i for i, a in enumerate(actions) if a.startswith('input text'))
        self.assertLess(field_tap_idx, type_idx)
        self.assertTrue(any('mInputShown' in a for a in actions[field_tap_idx + 1:type_idx]))
        # 2) If hide_keyboard left a partial draft (even with middle keystrokes dropped) unfocused,
        #    streaming fails on this combo, but cleanup refocuses EditText (second tap on 110 160)
        #    and clears both sides of the caret (KEYCODE_DEL + KEYCODE_FORWARD_DEL) so subsequent
        #    font-scale runs do not inherit a stale draft.
        status, errors, actions, _ = drive('streaming', idle, *([unfocused_partial] * 8), unfocused_partial, unfocused_partial, focused_partial, idle)
        self.assertEqual((status, errors), (1, ['streaming']))
        self.assertEqual(actions.count('input tap 110 160'), 2)  # initial EditText tap + cleanup refocus tap
        del_cmds = [a for a in actions if 'KEYCODE_DEL' in a]
        self.assertEqual(len(del_cmds), 1)
        self.assertIn('KEYCODE_MOVE_END', del_cmds[0])
        self.assertEqual(del_cmds[0].count('KEYCODE_DEL'), len(partial))
        self.assertEqual(del_cmds[0].count('KEYCODE_FORWARD_DEL'), len(partial))
        # 3) If hide_keyboard unfocused the full draft and Send was not tapped (e.g. composer not idle),
        #    cleanup still refocuses the EditText and clears the full draft cleanly.
        no_send_unfocused = unfocused_full.replace('Send', 'Gone')
        status, errors, actions, _ = drive(
            'streaming', idle, composer(1, draft), no_send_unfocused, unfocused_full, composer(1, draft), idle,
        )
        self.assertEqual((status, errors), (1, ['streaming']))
        self.assertEqual(actions.count('input tap 110 160'), 2)
        del_cmds = [a for a in actions if 'KEYCODE_DEL' in a]
        self.assertEqual(len(del_cmds), 1)
        self.assertEqual(del_cmds[0].count('KEYCODE_DEL'), len(draft))
        self.assertEqual(del_cmds[0].count('KEYCODE_FORWARD_DEL'), len(draft))

    def test_streaming_settle_rejects_torn_mid_scroll_dump_and_ignores_window_id_drift(self):
        # A mid-scroll uiautomator dump during streaming can read item k before a LazyColumn append
        # and item k+1 after the list shifts by one item height, reporting identical bounds twice.
        # settle(True) must ignore status-bar/window-id drift and accept the next two agreeing
        # app-window snapshots rather than failing on the transient torn dump.
        draft = 'stream a long turn for the layout check'
        idle = composer(1)
        busy_a = composer(1, working=True)
        busy_b = busy_a.replace('<window>', '<window id="99">')  # window id / status bar drift
        self.assertNotEqual(busy_a, busy_b)
        dup_item = node('1 tool call · Bash', 300) + node('Some words of an answer', 330)
        torn = busy_a.replace('</hierarchy>', dup_item + dup_item + '</hierarchy>')
        status, errors, _, _ = drive('streaming', idle, composer(1, draft), composer(1, draft), torn, busy_a, busy_b, busy_a, idle)
        self.assertEqual((status, errors), (0, []))
        # Even if all 8 settle tries differ (slow emulator racing 3 s appends) and the final dump
        # is a transient torn dump, an overlap absent from the preceding dump is not reported.
        changing = [busy_a.replace('</hierarchy>', node('msg %d' % i, 300 + i * 2) + '</hierarchy>') for i in range(7)]
        status, errors, _, _ = drive('streaming', idle, composer(1, draft), composer(1, draft), *changing, torn, busy_a, idle)
        self.assertEqual((status, errors), (0, []))
        # A persistent real overlap (present in two agreeing dumps, or in both of the last two
        # differing dumps when settle runs out of tries) still fails overlap.
        status, errors, _, _ = drive('streaming', idle, composer(1, draft), composer(1, draft), torn, torn, busy_a, idle)
        self.assertEqual(status, 1)
        self.assertIn('1 tool call · Bash | 1 tool call · Bash', errors)
        torn_prev = busy_a.replace('</hierarchy>', node('msg 6', 360) + dup_item + dup_item + '</hierarchy>')
        status, errors, _, _ = drive('streaming', idle, composer(1, draft), composer(1, draft), *changing[:6], torn_prev, torn, busy_a, idle)
        self.assertEqual(status, 1)
        self.assertIn('1 tool call · Bash | 1 tool call · Bash', errors)
        # Two app-less dumps (only system UI) do not falsely count as settled; settle keeps waiting
        # until the app window returns and settles.
        sys_only = '<displays><display id="0"><window bounds="[0,0][360,640]" layer="0"><hierarchy rotation="0"><node index="0" text="12:04" resource-id="" class="android.widget.TextView" package="com.android.systemui" content-desc="" clickable="false" scrollable="false" enabled="true" bounds="[0,0][80,20]"/></hierarchy></window></display></displays>'
        status, errors, _, _ = drive('streaming', idle, composer(1, draft), composer(1, draft), sys_only, sys_only, busy_a, busy_b, busy_a, idle)
        self.assertEqual((status, errors), (0, []))

    def test_streaming_chunks_text_and_waits_for_trailing_chars_before_hide_keyboard(self):
        # Slow software-rendered high-res emulators (e.g. large landscape 1440x3120) can still be
        # draining the final characters of `input text` when hide_keyboard runs. Chunk `input text`
        # and wait for the EditText value to finish growing before KEYCODE_BACK dismisses the IME.
        draft = 'stream a long turn for the layout check'
        in_flight = 'stream a long turn for the layou'
        idle = composer(1)
        busy = composer(1, working=True)
        # Repeated identical partial snapshots must not terminate polling early while the final
        # chunk is still draining onto the slow emulator.
        status, errors, actions, _ = drive(
            'streaming',
            idle,
            composer(1, in_flight),  # hide_keyboard poll 1: partial
            composer(1, in_flight),  # hide_keyboard poll 2: same partial (must keep polling)
            composer(1, draft),      # hide_keyboard poll 3: caught up
            composer(1, draft),      # tap ^Send$ check
            busy, busy, busy, busy, idle,
        )
        self.assertEqual((status, errors), (0, []))
        typed_cmds = [a for a in actions if a.startswith('input text ')]
        self.assertGreater(len(typed_cmds), 1)
        reconstructed = ''.join(a[len("input text '"):-1].replace('%s', ' ') for a in typed_cmds)
        self.assertEqual(reconstructed, draft)
        self.assertIn('input keyevent KEYCODE_BACK', actions)

        # The 4-second polling deadline must cap each dump timeout to exact remaining time (never
        # min-clamped above rem) and stop immediately when elapsed.
        # Calls to time.monotonic(): hub_link (1), hide_keyboard deadline (1), pre-dump rem (1 -> 4.0s),
        # post-dump rem (1 -> 0.1s left, sleeps 0.1s), next pre-dump rem (1 -> 0.05s left -> timeout=0.05),
        # post-dump rem (1 -> -0.05s -> breaks), then cleanup.
        clock = iter([100.0, 100.0, 100.0, 103.9, 103.95, 104.05])
        with patch('time.monotonic', side_effect=lambda: next(clock, 104.05)):
            status, errors, _, _ = drive(
                'streaming',
                idle,
                composer(1, in_flight),  # poll 1 at t=100.0 -> 3.9s elapsed -> sleeps 0.1s
                composer(1, in_flight),  # poll 2 at t=103.95 (timeout=0.05) -> t=104.05 >= 104.0 -> stops
                composer(1, in_flight),  # tap ^Send$ sees incomplete draft -> fails
                composer(1, in_flight),  # cleanup sees draft and clears it
                idle,
            )
        self.assertEqual((status, errors), (1, ['streaming']))

    def test_enterprise_clipped_edittext_with_compose_touch_expansion(self):
        # On regular landscape (420 dpi, ScrollView top = 72 dp = 189 px), Compose expands a
        # top-clipped single-line BasicTextField by (48 - line_h)/2, reporting t in [top-24dp, top]
        # (e.g. y=58 dp at f0.85, y=60 dp at f1.0, y=63 dp at f1.3) rather than exact top or top-24dp.
        url = 'https://enterprise.backplaneworks.com'
        def ent(url_bounds, org_bounds):
            scroll = (
                f'<node package="{PKG}" class="android.widget.ScrollView" scrollable="true" bounds="[0,189][2339,1079]">'
                f'<node package="{PKG}" class="android.widget.EditText" clickable="true" enabled="true" text="{url}" bounds="{url_bounds}"/>'
                f'<node package="{PKG}" class="android.widget.EditText" clickable="true" enabled="true" text="" bounds="{org_bounds}"/>'
                '</node>'
            )
            return ck.parse(page(node('Enterprise &amp; Cloud', 63), scroll), PKG, 420, (2339, 1079))

        full = ent('[205,823][2260,949]', '[231,975][2234,1079]')
        for clipped_top, clipped_bottom in ((152, 265), (158, 236), (165, 218)):  # 58dp, 60dp, 63dp
            dy = 949 - clipped_bottom
            clipped = ent(f'[205,{clipped_top}][2260,{clipped_bottom}]', f'[231,{975 - dy}][2234,{1101 - dy}]')
            findings = [f['text'] for f in ck.check_pages([full, clipped], {'name': 'settings-enterprise'}) if f['rule'] == 'touch' and f['text'] == url]
            self.assertEqual(findings, [], (clipped_top, clipped_bottom))

        # A genuinely short (< 48 dp) EditText on the unclipped page must still fail touch on both pages.
        short_full = ent('[205,840][2260,949]', '[231,975][2234,1079]')  # 109 px = 41.5 dp
        clipped = ent('[205,158][2260,236]', '[231,262][2234,388]')
        findings = [f['text'] for f in ck.check_pages([short_full, clipped], {'name': 'settings-enterprise'}) if f['rule'] == 'touch' and f['text'] == url]
        self.assertEqual(findings, [url, url])

if __name__ == '__main__': unittest.main()
