# Seeds for gpui-sidebar-dense (run inside gpui-f-rows.py before the hub starts): a dense, long-lived workload for sidebar BEFORE/AFTER pictures.
# 40 projects (hardware that waits on the world for days or weeks, fast software, stale ones), threads that ask, failed, finished, are snoozed,
# monitor an order, a live swarm and the uberbot. Every time is relative to `now`, so the same file gives the same picture on any day.
# SIDEBAR_THEME=light|dark picks the theme; SIDEBAR_WAIT=1 also writes the lifecycle settings (`sidebar.wait.<key>`) for the AFTER pictures.
DAY = 86400; HOUR = 3600
seed.clear()
_n = [0]
def _id(p): _n[0] += 1; return '%s%d' % (p, _n[0])
def S(k, v, at): seed.append({'$': 'SettingSet', 'key': k, 'value': str(v), 'at': at})
def project(name, age_days):
    pid = _id('dp'); root = P('projs', name); os.makedirs(root, exist_ok=True)
    seed.append({'$': 'ProjectCreated', 'id': pid, 'title': name, 'root': root, 'at': now - age_days * DAY}); return pid
def hardware(pid_root):
    for ext in ('kicad_pcb', 'kicad_sch'): shutil.copy(os.path.join(REPO, 'test/files/fixtures/plot/ecc83-pp.' + ext), os.path.join(pid_root, 'board.' + ext))
    open(os.path.join(pid_root, 'board.kicad_pro'), 'w').write('{}\n')
def thread(pid, title, ago, state='completed', reply='', ask='', settled=False, pinned=False, snooze=0, own_work='', order=False):
    """ago: seconds since its last activity. state: completed | failed | interrupted | idle."""
    t = _id('dt'); at = now - ago
    seed.append({'$': 'ThreadCreated', 'id': t, 'project': pid, 'title': title, 'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': 'opus', 'at': at - 600})
    seed.append({'$': 'MessagePosted', 'thread': t, 'msg': t + 'u', 'role': 'user', 'text': title, 'at': at - 590})
    if reply: seed.append({'$': 'MessagePosted', 'thread': t, 'msg': t + 'a', 'role': 'assistant', 'text': reply, 'at': at - 5})
    if state != 'idle': seed.append({'$': 'TurnChanged', 'thread': t, 'state': 'running', 'at': at - 580}); seed.append({'$': 'TurnChanged', 'thread': t, 'state': state, 'at': at})
    if ask: seed.append({'$': 'PendingChanged', 'thread': t, 'count': 1, 'at': at})
    if own_work: S('bg.' + t, 'b1\t%s\t\t\tshell' % own_work, at)
    if order: S('order.wait.' + t, '1', at)
    if settled: seed.append({'$': 'ThreadSettled', 'id': t, 'manual': False, 'at': at + 900})
    if pinned: seed.append({'$': 'ThreadPinned', 'id': t, 'pinned': True, 'at': at})
    if snooze: seed.append({'$': 'ThreadSnoozed', 'id': t, 'until': now + snooze, 'at': at})
    return t
def visit(pid, ago): S('sidebar.visit.' + pid, now - ago, now - ago)
def _short(h):   # mirror.rs short_name
    f = h.split('.')[0].strip(); return f if len(f) <= 12 else f[:1].upper()
import socket
def keys_of(pid): return ['here/' + pid, _short(socket.gethostname()) + '/' + pid]   # present/merged.rs key_of: no origin, this machine (named, or "here")
WAITS = []   # (project id, reason, since days, until days from now): the AFTER pictures' lifecycle marks (`sidebar.wait.<key>` = on|since|until)
S('sidebar.looked.since', now - 60 * DAY, now - 60 * DAY)   # stops after this still want a look
S('ui.theme', os.environ.get('SIDEBAR_THEME', 'dark'), now - 60 * DAY)

# ---- hardware that waits on the world -------------------------------------------------------------------------------------------------
hw = {}
for name, age in [('motor-driver-revB', 74), ('pogo-test-jig', 41), ('enclosure-v3', 33), ('lora-gateway', 120), ('psu-48v-bench', 95), ('bms-16s', 61),
                  ('ecc83-preamp', 18), ('can-sniffer', 150), ('hall-encoder-breakout', 27), ('usb-pd-sink', 83), ('fan-controller-revC', 200), ('strain-amp', 55)]:
    hw[name] = project(name, age); hardware(P('projs', name))
# at the fab for 6 days: its order thread waits on the order (today's only "waiting on the world" signal)
thread(hw['motor-driver-revB'], 'Order rev B: 10 boards, assembled', 6 * DAY, reply='Order placed with the fab: 10 boards, assembled both sides. Quoted lead time 9 working days.', order=True)
thread(hw['motor-driver-revB'], 'Gate driver dead-time review', 8 * DAY, reply='Dead time is 180 ns at both edges; no shoot-through in simulation.', settled=True)
visit(hw['motor-driver-revB'], 6 * DAY); WAITS.append((hw['motor-driver-revB'], 'fab', 6, 5))
# waiting on parts for 5 days: nothing in the app says so
thread(hw['pogo-test-jig'], 'Pick pogo pins and order them', 5 * DAY, reply='Ordered 60 P13 pins from the distributor; they ship from overseas, about a week.', settled=True)
visit(hw['pogo-test-jig'], 5 * DAY); WAITS.append((hw['pogo-test-jig'], 'parts', 5, 2))
# a print that finishes tonight
thread(hw['enclosure-v3'], 'Lid snap-fit: thicken the hooks', 20 * HOUR, reply='Hooks are 1.6 mm now and the STEP is exported. Print time about 9 h in PETG.', settled=True)
visit(hw['enclosure-v3'], 20 * HOUR); WAITS.append((hw['enclosure-v3'], 'print', 1, 0))
# the client has had the review for 12 days
thread(hw['lora-gateway'], 'Send rev A package to the client for review', 12 * DAY, reply='Sent the schematic PDF, the 3D render and the BOM to the client. They said two weeks.', settled=True)
visit(hw['lora-gateway'], 12 * DAY); WAITS.append((hw['lora-gateway'], 'review', 12, -1))   # overdue: asks "heard back?"
# boards arrived three days ago; the bench test is the person's to do, and nothing says so
thread(hw['psu-48v-bench'], 'Bring-up checklist for rev A', 9 * DAY, reply='Checklist written: rails, inrush, load step at 2 A and 8 A, thermal after 30 min.', settled=True)
visit(hw['psu-48v-bench'], 9 * DAY); WAITS.append((hw['psu-48v-bench'], 'test', 9, -3))
# an RFQ out for 9 days
thread(hw['bms-16s'], 'RFQ: busbars and the aluminium tray', 9 * DAY, reply='RFQ sent to three shops with the drawings. No quote back yet.', settled=True)
visit(hw['bms-16s'], 9 * DAY); WAITS.append((hw['bms-16s'], 'other', 9, 1))
# in play today
A_PREAMP = thread(hw['ecc83-preamp'], 'Route the heater supply', 40 * 60, reply='Heater traces routed on the bottom layer, 1.2 mm, away from the grid nets. DRC is clean.')
thread(hw['ecc83-preamp'], 'Approve: move C12 to clear the valve socket', 12 * 60, state='idle', ask='approval', pinned=False)
thread(hw['ecc83-preamp'], 'Output transformer footprint', 3 * HOUR, state='failed', reply='The footprint generator stopped: pad 7 overlaps the mounting hole.')
visit(hw['ecc83-preamp'], 10 * 60)
thread(hw['hall-encoder-breakout'], 'Panelize 4x5 with mouse bites', 26 * HOUR, reply='Panel is 4 by 5 with mouse bites and two tooling holes. Gerbers are in mfg/.')
visit(hw['hall-encoder-breakout'], 26 * HOUR)
thread(hw['usb-pd-sink'], 'Why does it renegotiate at 20 V?', 17 * DAY, reply='The CC pull-down is marginal; a 5.1 k 1% part fixes it.', settled=True); visit(hw['usb-pd-sink'], 17 * DAY)
thread(hw['strain-amp'], 'Noise budget for the INA stage', 4 * DAY, reply='Input-referred noise is 38 nV rms over 10 Hz; the reference dominates.', snooze=3 * DAY); visit(hw['strain-amp'], 4 * DAY)
thread(hw['can-sniffer'], 'Rev A notes', 23 * DAY, reply='Notes filed.', settled=True); visit(hw['can-sniffer'], 23 * DAY)
thread(hw['fan-controller-revC'], 'Tach input filter', 46 * DAY, reply='RC filter at 1 kHz.', settled=True); visit(hw['fan-controller-revC'], 46 * DAY)

# ---- software: fast threads ------------------------------------------------------------------------------------------------------------
sw = {}
for name, age in [('hub', 300), ('desktop-client', 300), ('order-server', 210), ('firmware-bms', 60), ('firmware-motor', 70), ('docs-site', 180),
                  ('kicad-skills', 140), ('phone-ios', 220), ('phone-android', 220), ('step-mesher', 160), ('release-tools', 250), ('parts-search', 90)]:
    sw[name] = project(name, age)
R_HUB = thread(sw['hub'], 'Fix the registry race on reconnect', 5 * 60, state='idle')
thread(sw['hub'], 'Snapshot guard on a copy hub', 50 * 60, reply='Landed: the guard refuses snapshot and index seed on a copy. Tests pass (412).')
thread(sw['hub'], 'Keep notes on the event store', 30 * DAY, state='idle', pinned=True)
visit(sw['hub'], 5 * 60)
R_DESK = thread(sw['desktop-client'], 'Timeline scroll jank on long threads', 8 * 60, state='idle')
thread(sw['desktop-client'], 'Image decode off the main thread', 4 * HOUR, reply='Decode moved to a worker; frame time on the long thread fell from 31 ms to 9 ms.')
visit(sw['desktop-client'], 8 * 60)
thread(sw['order-server'], 'Allow the sandbox to reach the quote API?', 25 * 60, state='idle', ask='approval'); visit(sw['order-server'], 2 * HOUR)
thread(sw['firmware-bms'], 'Cell balancing state machine', 2 * HOUR, state='failed', reply='Build failed: undefined reference to adc_read_cell.')
thread(sw['firmware-bms'], 'Unit tests for the SoC estimator', 7 * HOUR, reply='14 tests added, all pass. Coulomb counting drifts 0.4 % over the 8 h trace.')
visit(sw['firmware-bms'], 2 * HOUR)
R_FW = thread(sw['firmware-motor'], 'FOC current loop tuning', 15 * 60, state='idle'); visit(sw['firmware-motor'], 15 * 60)
thread(sw['docs-site'], 'Rewrite the install page', 30 * HOUR, reply='Install page rewritten for the three platforms; the old anchors redirect.'); visit(sw['docs-site'], 30 * HOUR)
thread(sw['kicad-skills'], 'Watch the nightly symbol check', 3 * HOUR, reply='Watching the nightly check; I will report when it ends.', own_work='watching nightly-symbols'); visit(sw['kicad-skills'], 3 * HOUR)
thread(sw['phone-ios'], 'Sidebar rows clip at large text sizes', 44 * HOUR, reply='Rows wrap at the three largest sizes now. Screens attached.'); visit(sw['phone-ios'], 44 * HOUR)
thread(sw['phone-android'], 'Crash on rotate in the board viewer', 6 * DAY, state='interrupted', reply='Stopped while reproducing.', snooze=2 * DAY); visit(sw['phone-android'], 6 * DAY)
thread(sw['step-mesher'], 'Fillets lose their normals', 10 * DAY, reply='Normals are per face now.', settled=True); visit(sw['step-mesher'], 10 * DAY)
thread(sw['release-tools'], 'Nightly signing on the mac runner', 19 * DAY, reply='Signing works on the runner.', settled=True); visit(sw['release-tools'], 19 * DAY)
thread(sw['parts-search'], 'Stock check times out on large BOMs', 13 * DAY, reply='Batched in groups of 50.', settled=True); visit(sw['parts-search'], 13 * DAY)

# ---- the long tail: 16 more that nobody has touched for a while ---------------------------------------------------------------------------
tail = [('thermocouple-logger', 4), ('rfid-door', 6), ('bench-supply-ui', 8), ('ble-beacon', 11), ('scope-probe-adapter', 13), ('dc-load', 16), ('gps-disciplined-osc', 20),
        ('label-printer-bridge', 24), ('reflow-controller', 29), ('audio-dac', 35), ('solar-mppt', 44), ('e-ink-badge', 58), ('laser-interlock', 77), ('home-meter', 96),
        ('old-website', 130), ('keyboard-pcb', 170)]
for i, (name, idle) in enumerate(tail):
    p = project(name, idle + 30)
    if i % 2 == 0: hardware(P('projs', name))
    thread(p, 'Last pass on ' + name, idle * DAY, reply='Done for now.', settled=True); visit(p, idle * DAY)

# ---- pins, a swarm, the uberbot, a chat -------------------------------------------------------------------------------------------------
for k in keys_of(sw['hub']): S('sidebar.pin.' + k, now - 20 * DAY, now - 20 * DAY)
for k in keys_of(hw['ecc83-preamp']): S('sidebar.pin.' + k, now - 10 * DAY, now - 10 * DAY)
sa = thread(sw['desktop-client'], 'layout-critic · Sidebar pass', 6 * 60, state='idle'); sb = thread(sw['desktop-client'], 'gpui-builder · Sidebar pass', 4 * 60, state='idle')
seed.append({'$': 'RoomSet', 'id': 'droom1', 'name': 'Sidebar pass', 'members': 'thread:%s\nthread:%s' % (sa, sb), 'kind': 'swarm', 'project': sw['desktop-client'], 'state': 'active', 'reason': '', 'at': now - 30 * 60})
tb = 'dbub-chat'   # the uberbot's own thread: the hub makes it at first start; a seeded one would be listed as a stray chat
seed.append({'$': 'BotSet', 'id': 'dbub', 'name': 'Bub', 'thread': tb, 'look': 1, 'color': 'blue', 'persona': '', 'at': now - 200 * DAY})
seed.append({'$': 'UberSet', 'bot': 'dbub', 'uid': 'u', 'at': now - 200 * DAY})
if os.environ.get('SIDEBAR_WAIT'):
    for pid, why, since, until in WAITS:
        for k in keys_of(pid): S('sidebar.wait.' + k, '%s|%d|%d' % (why, now - since * DAY, now + until * DAY), now - since * DAY)
seed.sort(key=lambda e: e.get('at', 0))
json.dump({'running': [R_HUB, R_DESK, R_FW, sa, sb], 'titles': ['Fix the registry race on reconnect', 'Timeline scroll jank on long threads', 'FOC current loop tuning']}, open(P('dense.json'), 'w'))
