"""Offline regression tests for android.py. Run with python3 test/e2e/layout/test_android.py."""
import contextlib, io, json, runpy, subprocess, sys, tempfile, unittest, warnings
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
PKG = 'dev.backplane.mobile.gpui'

def node(text='', y=0, cls='TextView', kids='', attrs=''):
    return (f'<node package="{PKG}" class="android.widget.{cls}" text="{text}" '
            f'bounds="[10,{y}][210,{y+20}]" {attrs}>{kids}</node>')

def page(*nodes):
    return '<displays><window><hierarchy rotation="1">' + ''.join(nodes) + '</hierarchy></window></displays>'

def scroller(*nodes):
    return f'<node package="{PKG}" class="android.widget.ScrollView" bounds="[0,130][600,330]">{"".join(nodes)}</node>'

def drive(name, *frames):
    """Run the CLI, including scenario selection, reporting and exit status, with only fake I/O."""
    actions = []
    home = page(node('Backplane', cls='ImageView'), node(cls='View', kids=node('hub'), attrs='clickable="true"'),
                node('Search'), node('Settings'), node(cls='View', kids=node('proj'), attrs='clickable="true"'))
    project = page(*(node('e2e thread %d' % i) for i in range(3)))
    setup = [] if name.startswith('pair-') else [page(node('Pair')), home, home, project]
    dumps = iter([home, *setup, *frames])
    def adb(args, **opts):
        cmd = args[4]
        if cmd == 'uiautomator':
            reply = next(dumps)
            if isinstance(reply, Exception): raise reply
        elif cmd == 'screencap':
            actions.append('shot')
            reply = b'\x89PNG'
        else:
            actions.append(cmd)
            reply = 'mInputShown=true' if 'mInputShown' in cmd and any(a.startswith('input text') for a in actions) else ''
        return subprocess.CompletedProcess(args, 0, stdout=reply)
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp)
        (out / 'fx').write_text('{"url":"http://127.0.0.1:3883","token":"test"}')
        args = ['android.py', '--out', tmp, '--fixture', str(out / 'fx'), '--sizes', 'small', '--font', '1.3',
                '--orient', 'landscape', '--only', name, '--pages', '3', '--adb', 'fake']
        with patch.object(sys, 'argv', args), patch.object(sys, 'path', sys.path[:]), patch('time.sleep'), \
             patch('subprocess.run', adb), patch('urllib.request.urlopen', return_value=io.StringIO('{"link":"test"}')), \
             patch.dict(sys.modules, PIL=None), contextlib.redirect_stdout(io.StringIO()), warnings.catch_warnings():
            warnings.simplefilter('ignore', ResourceWarning)  # the CLI uses json.load(open(...))
            try: runpy.run_path(str(HERE / 'android.py'), run_name='__main__')
            except SystemExit as e: status = e.code
        result, = json.loads((out / 'report.json').read_text())
        tree = out / 'small-landscape-f1.3' / 'trees' / (name + '.xml')
        return status, [f['text'] for f in result['new']], actions, tree.read_text() if tree.exists() else None

def composer(i, draft='', working=False):
    return page(node('e2e thread %d' % i), node('working' if working else 'finished', 50),
                node(draft, 150, 'EditText', attrs='focused="true"'), node('Stop' if working else 'Send', 250))

class AndroidTest(unittest.TestCase):
    def test_files(self):
        top = page(node('Viewer · e2e thread 0'), node('Files', 40, 'HorizontalScrollView'), scroller(node('fixtures', 150)))
        last = page(scroller(node('readme.txt', 250)))
        args = 'thread-viewer', page(node('Viewer'))
        status, errors, actions, saved = drive(*args, top, last, last)
        self.assertEqual((status, errors, saved), (0, [], top))
        swipe = next(a for a in actions if a.startswith('input swipe'))
        self.assertLess(actions.index('shot'), actions.index(swipe))
        x, start, x2, end, _ = map(int, swipe.split()[2:])
        self.assertTrue(0 < x == x2 < 600 and 130 < end < start < 330)
        self.assertEqual(drive(*args, top, top)[:2], (1, ['readme.txt']))
        bad = top.replace('text="fixtures"', 'text="fixtures" clickable="true"')
        self.assertEqual(drive(*args, bad, last, last)[:2], (1, ['fixtures']))

    def test_landscape_welcome(self):
        top = page(scroller(node('Welcome to Backplane', 150)))
        last = page(scroller(node('Get started', 150), node('Try demo', 240)))
        self.assertEqual(drive('pair-start', top, last, last)[:2], (0, []))
        self.assertEqual(drive('pair-start', top, top)[:2], (1, ['Get started', 'Try demo']))

    def test_expanded_form(self):
        args = 'pair-code', page(node('Get started')), page(node('Continue')), page(node('Type a short code'))
        top = page(scroller(node('Pair your computer', 150), node('', 200, 'EditText')))
        last = page(scroller(node('Type a short code', 140), node('', 180, 'EditText'),
                             node('', 220, 'EditText'), node('Connect', 270)))
        status, errors, actions, saved = drive(*args, last, top, last, last)
        self.assertEqual((status, errors, saved), (0, [], top))
        swipe = next(a for a in actions if a.startswith('input swipe'))
        self.assertLess(actions.index(swipe), actions.index('shot'))
        self.assertLess(int(swipe.split()[3]), int(swipe.split()[5]))
        middle = page(scroller(node('', 150, 'EditText'), node('Paste', 200), node('Type a short code', 260)))
        bottom = last.replace(node('Type a short code', 140), '')
        self.assertEqual(drive(*args, top, middle, bottom)[:2], (0, []))
        one = last.replace(node('', 180, 'EditText'), '')
        self.assertEqual(drive(*args, top, one, one)[:2], (1, ['short code inputs']))
        self.assertEqual(drive(*args, last, last, last)[:2], (1, ['Pair your computer']))
        clipped = top.replace('[10,150][210,170]', '[10,130][210,132]')
        self.assertEqual(drive(*args, clipped, clipped, last, last)[:2], (1, ['Pair your computer']))

    def test_stream(self):
        draft = 'stream a long turn for the layout check'
        args = 'streaming', composer(1), composer(1, draft)
        busy, idle = composer(1, working=True), composer(1)
        self.assertEqual(drive(*args, busy, busy, busy, busy, idle)[:2], (0, []))
        status, errors, actions, _ = drive('streaming', busy)
        self.assertEqual((status, errors), (1, ['streaming']))
        self.assertNotIn('input tap 110 260', actions)   # unrelated pre-existing turn
        status, errors, actions, _ = drive('streaming', idle, composer(2, draft), *([composer(2)] * 6))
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

if __name__ == '__main__': unittest.main()
