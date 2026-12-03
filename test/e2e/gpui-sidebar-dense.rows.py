# Rows of gpui-sidebar-dense.py, run inside gpui-f-rows.py's harness: start three real (stand-in) turns so Running has rows, then take the pictures.
def pause(s=1.2): time.sleep(s)
def chord(c): xin('chord', *c.split())
dense = json.load(open(P('dense.json')))
for title in dense['titles']:
    chord('ctrl k'); pause(1); xin('type', title); pause(1.2); xin('key', 'Return'); pause(2.5)
    xin('type', 'carry on with this'); pause(0.5); xin('key', 'Return'); pause(2)
ran = until(lambda: sum(1 for t in dense['running'][:3] if any(e.get('$') == 'TurnChanged' and e.get('thread') == t and e.get('state') == 'running' for e in events())) == 3, 20)
pause(3)
name = os.environ.get('SIDEBAR_SHOT', 'before') + '-' + os.environ.get('SIDEBAR_THEME', 'dark')
f = shot(name)
from PIL import Image
# the sidebar is taller than the window: its pages (the wheel over it), side by side in one sheet
pages = [Image.open(f).crop((0, 36, 264, 860))]
for n in range(1, 4):
    for _ in range(9): xin('wheel', 130, 500, -1)
    pause(1.5); g = Image.open(shot('%s-p%d' % (name, n + 1))).crop((0, 36, 264, 860))
    if g.tobytes() == pages[-1].tobytes(): break
    pages.append(g)
sheet = Image.new('RGB', (len(pages) * 272 - 8, 824), (128, 128, 128))
for i, g in enumerate(pages): sheet.paste(g, (i * 272, 0))
sheet = sheet.resize((sheet.width * 2, sheet.height * 2), Image.LANCZOS); sheet.save(P('shots', name + '-sidebar.png'))
log('DENSE', ran, 'three turns running %s; %d pages; %s' % (ran, len(pages), P('shots', name + '-sidebar.png')))
# SIDEBAR_PROOF=1: the lifecycle's controls, pictured where they are after the pages above (the sidebar is at its end): a project's menu,
# the palette's commands, All projects open, and the line that takes a sweep back. Places are the 1440x900 window's.
if os.environ.get('SIDEBAR_PROOF'):
    xin('click', 120, 671, 3); pause(1.5); shot(name + '-proof-menu')
    if os.environ.get('SIDEBAR_PROOF_SUB'): x, y = os.environ['SIDEBAR_PROOF_SUB'].split(','); xin('move', x, y); pause(1.5); shot(name + '-proof-menu-wait')
    xin('key', 'Escape'); pause(0.8)
    chord('ctrl k'); pause(1); xin('type', 'waiting'); pause(1.5); shot(name + '-proof-palette'); xin('key', 'Escape'); pause(0.8)
    xin('move', 220, 768); pause(1.8); shot(name + '-proof-settle-tip')
    xin('click', 60, 768); pause(1.5)
    for _ in range(9): xin('wheel', 130, 500, -1)
    pause(1.2); shot(name + '-proof-all-open')
    chord('ctrl k'); pause(1); xin('type', 'Settle 5'); pause(1.5); xin('key', 'Return'); pause(2.5)   # the sweep, by the palette
    for _ in range(18): xin('wheel', 130, 500, -1)
    pause(1.2); shot(name + '-proof-settled')
# SIDEBAR_TABS=1: the sidebar's tabs (Focus, Projects, Crew: screens/sidetabs.rs), each from its top, side by side in one sheet
if os.environ.get('SIDEBAR_TABS'):
    tabs = []
    for t in ['focus', 'projects', 'crew']:
        click_ctl('side-tab:' + t); pause(1.5)
        for _ in range(30): xin('wheel', 130, 500, 1)
        pause(1.2); tabs.append(Image.open(shot('%s-tab-%s' % (name, t))).crop((0, 36, 264, 860)))
    tsheet = Image.new('RGB', (len(tabs) * 272 - 8, 824), (128, 128, 128))
    for i, g in enumerate(tabs): tsheet.paste(g, (i * 272, 0))
    tsheet = tsheet.resize((tsheet.width * 2, tsheet.height * 2), Image.LANCZOS); tsheet.save(P('shots', name + '-tabs.png'))
    click_ctl('side-tab:focus'); pause(1)
