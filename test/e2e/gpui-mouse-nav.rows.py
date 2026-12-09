# Rows of gpui-mouse-nav.py, run inside gpui-f-rows.py's harness. X buttons 8 and 9 are a mouse's Back and Forward (gpui x11/event.rs).
from PIL import Image
def pause(s=1.2): time.sleep(s)
def chord(c): xin('chord', *c.split())
MAIN = (700, 420)                       # over the open thread's messages
THEME = os.environ.get('NAV_THEME', 'dark')
# which thread is open: its title in the top bar and its message (not the sidebar's rows, whose ages tick, nor the message's time)
def which(f): g = Image.open(f).convert('RGB'); out = Image.new('RGB', (640, 90)); out.paste(g.crop((100, 0, 340, 36)), (0, 0)); out.paste(g.crop((630, 540, 1265, 585)), (0, 40)); return out
def snap(name): xin('move', *MAIN); pause(0.6); return which(shot('%s-%s' % (THEME, name)))
def same(a, b): return not differs(a, b)
def thumb(b, at=MAIN): xin('click', at[0], at[1], b); pause(1.8)
def palette(words): chord('ctrl k'); pause(1); xin('type', words); pause(1.2); xin('key', 'Return'); pause(2.2)
BACK, FORWARD = 8, 9

# the three threads, opened by hand in order: what each looks like
ref = {}
for i in (1, 2, 3): palette('Thread %d' % i); ref[i] = snap('ref-thread%d' % i)
log('NAV00', differs(ref[1], ref[2]) and differs(ref[2], ref[3]) and differs(ref[1], ref[3]), 'the three threads give three different pictures')

thumb(BACK); a = snap('back-1')
log('NAV01', same(a, ref[2]), 'Back from Thread 3 shows Thread 2')
thumb(BACK); a = snap('back-2')
log('NAV02', same(a, ref[1]), 'Back again shows Thread 1')
thumb(BACK); a = snap('back-3')
log('NAV03', same(a, ref[1]), 'Back at the first place changes nothing')
thumb(FORWARD); a = snap('forward-1')
log('NAV04', same(a, ref[2]), 'Forward shows Thread 2')
thumb(FORWARD); a = snap('forward-2')
log('NAV05', same(a, ref[3]), 'Forward again shows Thread 3')
thumb(FORWARD); a = snap('forward-3')
log('NAV06', same(a, ref[3]), 'Forward at the newest place changes nothing')

# a new place after going back ends Forward, as a browser
thumb(BACK); thumb(BACK); palette('Thread 3'); thumb(FORWARD); a = snap('forward-ended')
log('NAV07', same(a, ref[3]), 'Thread 1, then Thread 3 by hand: Forward has nowhere to go')
thumb(BACK); a = snap('back-after-new')
log('NAV08', same(a, ref[1]), 'and Back from it shows Thread 1')

# the keys and the palette's commands walk the same history
chord('alt Right'); pause(1.8); a = snap('key-forward')
log('NAV09', same(a, ref[3]), 'Alt+Right goes forward to Thread 3')
chord('alt Left'); pause(1.8); a = snap('key-back')
log('NAV10', same(a, ref[1]), 'Alt+Left goes back to Thread 1')
palette('Go forward'); a = snap('palette-forward')
log('NAV11', same(a, ref[3]), "the palette's Go forward shows Thread 3")

# Settings, Mouse and trackpad: the row (found by the search in Settings), and each of its three choices with a real press
BTN = {'history': (976, 179), 'threads': (1079, 179), 'off': (1182, 179)}   # the row's buttons in the 1440x900 window, once the search hit is opened
def row_open(tag):
    xin('click', 1420, 18); pause(2); xin('click', 300, 103); pause(0.6); chord('ctrl a'); xin('type', 'forward buttons'); pause(2)
    ok = click_ctl('set-hit:general:0'); pause(2.5); xin('move', 1300, 880); pause(0.8); shot('%s-settings-%s' % (THEME, tag)); return ok
def choose(what, tag): ok = row_open(tag + '-before'); xin('click', *BTN[what]); pause(1.5); xin('move', 1300, 880); pause(0.8); shot('%s-settings-%s' % (THEME, tag)); return ok
def shut(): xin('click', 1211, 53); pause(1.5)   # the dialog's X (Esc first empties its search box)
def stored(): return ([e.get('value') for e in events() if e.get('$') == 'SettingSet' and e.get('key') == 'mouse.nav'] or ['(unset)'])[-1]
found = row_open('mouse')
log('NAV12', found, 'the search in Settings finds "Back and forward buttons" and opens it')
thumb(BACK, (720, 450)); shut(); a = snap('covered')
log('NAV13', same(a, ref[3]), 'Back pressed over Settings: Thread 3 is still the one open')

choose('off', 'off'); shut()
log('NAV14', stored() == 'off', 'the "nothing" button stored mouse.nav=%s' % stored())
thumb(BACK); a = snap('off-back')
log('NAV15', same(a, ref[3]), 'set to nothing: Back changes nothing')

choose('threads', 'threads'); shut()
log('NAV16', stored() == 'threads', 'the "prev / next thread" button stored mouse.nav=%s' % stored())
palette('Thread 2'); thumb(BACK); a = snap('threads-back')
log('NAV17', same(a, ref[1]), 'set to prev / next thread: Back from Thread 2 shows the thread above it, Thread 1')
thumb(FORWARD); a = snap('threads-forward')
log('NAV18', same(a, ref[2]), 'and Forward the one below, Thread 2')

choose('history', 'history'); shut()
log('NAV19', stored() == 'history', 'the "history" button stored mouse.nav=%s' % stored())
thumb(BACK); a = snap('history-again')
log('NAV20', same(a, ref[1]), 'back to history: Back from Thread 2 shows the place before it (Thread 1, opened by the thumb button)')
