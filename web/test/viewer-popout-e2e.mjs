// Viewer pop-out, end to end, on the disposable temp-home hub of test/web/rig.mjs (synthetic project, stand-in agents).
//   cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub --no-run
//   BP_TMP=… BACKPLANE_KICAD_CLI=… bun web/test/viewer-popout-e2e.mjs <hub test executable> <screenshot dir>
// The browser is served the freshly built web/dist (route interception), so a web-only change needs no hub rebuild.
// Covers: Pop out opens a real window that renders on its own connection; the main window collapses and marks the rail;
// state flows both ways (Gerbers toggled in the pop-out moves the main rail; a thread switch in the main window moves the
// pop-out); pressing the popped page's rail button focuses the window instead of docking; another page opens inline next to
// it; Dock brings it back; ✕ in the pop-out, closing the window, and reloading the main window are all handled.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from '../../test/web/rig.mjs';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import { createServer } from 'node:net';
import path from 'node:path';

const [binary, output] = process.argv.slice(2);
assert.ok(binary && output && process.env.BP_TMP, 'usage: bun viewer-popout-e2e.mjs <hub test binary> <shots dir> (BP_TMP set)');
const DIST = new URL('../dist/', import.meta.url);
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-popout-'));
const home = path.join(temp, 'hub');
const agents = path.join(temp, 'agents');
const project = path.join(temp, 'project');
const models = new URL('../../test/files/fixtures/', import.meta.url);
await fs.mkdir(path.join(project, 'mech'), { recursive: true });
for (const ext of ['kicad_pcb', 'kicad_sch', 'kicad_prl']) await fs.copyFile(new URL('plot/ecc83-pp.' + ext, models), path.join(project, 'ecc83-pp.' + ext));
await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
await fs.copyFile(new URL('mesh/bracket.step', models), path.join(project, 'mech', 'bracket.step'));
if (process.env.BACKPLANE_KICAD_CLI) {
  const gerbers = path.join(project, 'mfg', 'gerbers');
  await fs.mkdir(gerbers, { recursive: true });
  const env = { ...process.env, HOME: temp, XDG_CONFIG_HOME: path.join(temp, 'config'), XDG_CACHE_HOME: path.join(temp, 'cache'), XDG_DATA_HOME: path.join(temp, 'data') };
  delete env.DISPLAY; delete env.WAYLAND_DISPLAY;
  for (const args of [['gerbers', '--layers', 'F.Cu,B.Cu,F.Mask,B.Mask,F.Silkscreen,B.Silkscreen,Edge.Cuts', '--no-protel-ext'], ['drill', '--format', 'excellon', '--excellon-units', 'mm']]) {
    execFileSync(process.env.BACKPLANE_KICAD_CLI, ['pcb', 'export', ...args, '--output', gerbers, path.join(project, 'ecc83-pp.kicad_pcb')], { env, stdio: 'ignore' });
  }
}
await fs.mkdir(agents);
// the fixture hub's pairing registry reads its clock from here (net/pairing.rs Registry::open under BP_WEB_FIXTURE)
await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
await fs.mkdir(output, { recursive: true });
await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
const probe = createServer(); probe.listen(0, '127.0.0.1'); await once(probe, 'listening');
const nativePort = probe.address().port; await new Promise(r => probe.close(r));

// what the main window's docked viewer visibly shows: pane open, its page and file, the rail's active page
async function dockedView(page) {
  return page.evaluate(() => {
    const pane = document.querySelector('[data-testid="viewer-pane"]');
    return {
      open: !!pane && !pane.classList.contains('bp-hidden') && pane.getBoundingClientRect().width > 100,
      page: pane?.querySelector('.bp-vh-page')?.textContent || '',
      file: pane?.querySelector('.bp-vh-file:not([hidden])')?.textContent || '',
      active: document.querySelector('.bp-rail-btn.active')?.getAttribute('data-rail-id') || '',
      popped: !!document.querySelector('[data-popped="true"]'),
      chip: !document.querySelector('[data-testid="popout-chip"]')?.hidden,
    };
  });
}
const results = [];
const step = (name, extra = {}) => { results.push({ step: name, ok: true, ...extra }); console.log(JSON.stringify(results.at(-1))); };
const shot = (page, name) => page.screenshot({ path: path.join(output, name + '.png') });
const colorsOf = png => Number(execFileSync('convert', ['png:-', '-resize', '240x160', '-format', '%k', 'info:'], { input: png }));
async function canvasDrawn(page, scope, label) {
  const canvas = page.locator(scope + ' canvas:visible').first();
  await canvas.waitFor({ timeout: 10000 });
  const start = Date.now();
  let colors = 0;
  while (Date.now() - start < 20000) {
    const clip = await canvas.boundingBox();
    if (clip && clip.width > 10) { colors = colorsOf(await page.screenshot({ clip })); if (colors > 8) break; }
    await page.waitForTimeout(150);
  }
  assert.ok(colors > 8, label + ' canvas stayed blank');
  return colors;
}

try {
  await withTestTls(path.join(home, 'browser.sock'), async tls => {
    const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'popout-mask-fixture',
      BP_WEB_STANDIN: new URL('../../test/tools/claude_standin.ts', import.meta.url).pathname, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents,
      BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port), BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
    const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
    const logs = []; child.stdout.on('data', c => logs.push(c)); child.stderr.on('data', c => logs.push(c));
    const exited = once(child, 'exit');
    try {
      for (let i = 0; !(await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)); ++i) {
        assert.ok(child.exitCode === null && i < 400, 'fixture hub failed to start: ' + Buffer.concat(logs).toString().slice(-2000));
        await Bun.sleep(50);
      }
      const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
      const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
      const replies = new Map(); let next = 0;
      const seen = [];
      ws.onmessage = e => { if (typeof e.data !== 'string') seen.push('bin:' + (e.data?.byteLength ?? e.data?.size ?? typeof e.data)); if (typeof e.data === 'string') { const f = JSON.parse(e.data); seen.push(e.data.slice(0, 200)); if (f.t === 'reply') replies.get(f.id)?.(f); } };
      await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error('native connection failed')); });
      await Bun.sleep(1500);
      const rpc = async (m, p) => {
        const id = ++next;
        const f = await new Promise((res, rej) => { const tm = setTimeout(() => rej(Error(m + ' timed out; frames: ' + seen.slice(-5).join(' | '))), 8000); replies.set(id, f => { clearTimeout(tm); res(f); }); ws.send(JSON.stringify({ id, m, p })); });
        replies.delete(id);
        assert.equal(f.ok, true, m + ' failed: ' + JSON.stringify(f));
        return f.result;
      };
      try {
        await withBrowser(tls, async (context, origin) => {
          // serve the web build under test
          for (const [route, file, type] of [['/assets/app.js', 'assets/app.js', 'application/javascript'], ['/assets/style.css', 'assets/style.css', 'text/css'], ['/assets/viewer-pane.js', 'assets/viewer-pane.js', 'application/javascript'], ['/assets/mesh-worker.js', 'assets/mesh-worker.js', 'application/javascript']]) {
            const body = await fs.readFile(new URL(file, DIST));
            await context.route(u => new URL(u).pathname.replace(/\/~[0-9a-f]+(?=\/)/, '') === route, r => r.fulfill({ status: 200, contentType: type, body }));
          }
          await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          const page = await context.newPage();
          const errors = [];
          const watchErrors = (p, who) => { p.on('pageerror', e => errors.push(who + ': ' + e.message)); };
          watchErrors(page, 'main');
          await page.setViewportSize({ width: 1440, height: 900 });
          await page.goto(origin);
          const tid = (p, id) => p.getByTestId(id);
          await tid(page, 'pair-card').waitFor();
          await tid(page, 'pair-name').fill('Pop-out check');
          await tid(page, 'pair-request-btn').click();
          await tid(page, 'pair-code').waitFor();
          const { rows } = await rpc('devices.page', {});
          const row = rows.find(r => r.label === 'Pop-out check' && r.buttons?.some(b => b.action === 'device-web-approve'));
          await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
          await tid(page, 'sidebar-list').waitFor();
          await tid(page, 'thread-row-t1').click();
          await tid(page, 'timeline').waitFor();
          step('paired and opened thread t1');

          // 1. docked board
          await tid(page, 'rail-board').click();
          await canvasDrawn(page, '[data-testid="viewer-pane"]', 'docked board');
          await tid(page, 'viewer-popout-btn').waitFor();
          await shot(page, '01-main-docked-board');
          step('board docked; Pop out button shown');

          // 2. pop out: a real second window on its own connection
          const sockets = [];
          context.on('page', p => p.on('websocket', s => sockets.push(new URL(s.url()).pathname)));
          const [popup] = await Promise.all([page.waitForEvent('popup'), tid(page, 'viewer-popout-btn').click()]);
          watchErrors(popup, 'popout');
          await popup.waitForLoadState('domcontentloaded');
          assert.match(new URL(popup.url()).hash, /^#bp-popout=[A-Za-z0-9_-]+&owner=[A-Za-z0-9_-]+&kind=board&thread=t1/);
          const popColors = await canvasDrawn(popup, '[data-testid="viewer-pane-popout"]', 'popped-out board');
          assert.ok(sockets.includes('/ws'), 'pop-out opened no hub connection of its own');
          assert.ok(await page.locator('[data-testid="viewer-pane"]').evaluate(el => el.classList.contains('bp-hidden')), 'main viewer still docked');
          await page.locator('[data-testid="rail-board"][data-popped="true"]').waitFor({ timeout: 3000 });
          assert.equal(await tid(popup, 'viewer-popout-btn').count(), 0, 'pop-out offers Pop out again');
          // one exit, the primary Dock back at the window's top right; no Dock / ✕ in the pane header
          await tid(popup, 'popout-dock-btn').waitFor();
          assert.equal(await tid(popup, 'viewer-close-btn').count(), 0, 'pop-out still has a ✕');
          assert.equal(await tid(popup, 'viewer-dock-btn').count(), 0, 'pop-out still has a second Dock');
          {
            const box = await tid(popup, 'popout-dock-btn').boundingBox();
            const vw = await popup.evaluate(() => innerWidth);
            assert.ok(box && box.y < 40 && vw - (box.x + box.width) < 24, 'Dock back is not top right: ' + JSON.stringify(box));
          }
          await popup.waitForFunction(() => document.title === 'Board · ecc83-pp.kicad_pcb — Browser test — Browser fixture — Backplane', null, { timeout: 8000 });
          assert.equal(await tid(popup, 'popout-project').innerText(), 'Browser fixture');
          assert.equal(await tid(popup, 'popout-thread').innerText(), 'Browser test');
          await popup.locator('[data-testid="popout-tab-board"].is-on').waitFor({ timeout: 5000 });
          for (const tab of ['schematic', '3d', 'files', 'diff', 'browser']) assert.equal(await tid(popup, 'popout-tab-' + tab).count(), 1, 'pop-out lacks tab ' + tab);
          // the BOM / Checks / Lifecycle / Plan / Fab strip came along
          await popup.locator('[data-testid="mgmt-strip"]:not(.bp-hidden)').waitFor({ timeout: 8000 });
          const stripTabs = await popup.locator('[data-testid^="mgmt-tab-"]').evaluateAll(n => n.map(x => x.dataset.testid.slice(9)));
          for (const want of ['bom', 'checks']) assert.ok(stripTabs.includes(want), 'pop-out strip lacks ' + want + ': ' + stripTabs);
          const size = popup.viewportSize() || await popup.evaluate(() => ({ width: innerWidth, height: innerHeight }));
          await page.locator('[data-testid="popout-chip"]:visible').waitFor({ timeout: 3000 });
          assert.equal((await tid(page, 'popout-chip').innerText()).replace(/\s+/g, ' ').trim(), 'Focus viewer Dock back');
          assert.equal(await tid(page, 'popout-chip').getAttribute('aria-label'), 'Board in its own window');
          assert.ok(await tid(page, 'popout-focus-btn').isVisible() && await tid(page, 'popout-dock-btn').isVisible(), 'main lacks Focus / Dock back');
          await shot(page, '02-main-while-popped');
          await shot(popup, '03-popout-board');
          step('popped out: own window + own /ws, board drawn, main collapsed, rail marked popped', { popoutColors: popColors, popoutSize: size, title: await popup.title() });

          // 3. live sync, pop-out → main: Gerbers toggled inside the pop-out moves the main rail mark
          if (await tid(popup, 'viewer-gerbers-btn').count()) {
            await tid(popup, 'viewer-gerbers-btn').click();
            // Gerbers folds under Board on the rail: the mark stays on Board, the main window's record says gerbers
            await page.waitForFunction(() => document.querySelector('[data-testid="rail-board"]')?.getAttribute('data-popped-kind') === 'gerbers', null, { timeout: 5000 });
            await popup.waitForFunction(() => location.hash.includes('kind=gerbers'), null, { timeout: 5000 });
            await canvasDrawn(popup, '[data-testid="viewer-pane-popout"]', 'popped-out gerbers');
            assert.match(new URL(popup.url()).hash, /kind=gerbers/);
            await shot(popup, '04-popout-gerbers');
            await shot(page, '05-main-rail-follows-popout');
            step('sync pop-out → main: Gerbers in the pop-out moved the main rail mark');
          } else step('sync pop-out → main: skipped (no Gerbers: BACKPLANE_KICAD_CLI unset)');
          const poppedKind = (await page.locator('[data-popped="true"]').getAttribute('data-rail-id'));

          // 4. live sync, main → pop-out: a thread switch in the main window moves the pop-out with it
          await tid(page, 'new-thread-p1').first().click();
          const t2 = await popup.waitForFunction(() => { const m = /thread=([^&]+)/.exec(location.hash); return m && m[1] !== 't1' ? decodeURIComponent(m[1]) : null; }, null, { timeout: 8000 }).then(h => h.jsonValue());
          await popup.waitForFunction(t => location.hash.includes('thread=' + encodeURIComponent(t)), t2, { timeout: 5000 });
          await canvasDrawn(popup, '[data-testid="viewer-pane-popout"]', 'pop-out after thread switch');
          // the fixture thread is years old (off the recent list): back to it through the command palette
          await page.keyboard.press('Control+k');
          await tid(page, 'palette-input').fill('Browser test');
          await page.waitForTimeout(300);
          await page.keyboard.press('Enter');
          await popup.waitForFunction(() => location.hash.includes('thread=t1'), null, { timeout: 5000 });
          step('sync main → pop-out: thread switch followed both ways', { thread2: t2 });

          // 5. focus: pressing the popped page's rail button brings the window up, never docks it
          await popup.evaluate(() => { window.__focusAsks = 0; new BroadcastChannel('bp-viewer-popout-v1').onmessage = e => { if (e.data?.t === 'focus') window.__focusAsks++; }; });
          await tid(page, 'rail-' + poppedKind).click();
          await popup.waitForFunction(() => window.__focusAsks > 0, null, { timeout: 3000 });
          assert.ok(await page.locator('[data-testid="viewer-pane"]').evaluate(el => el.classList.contains('bp-hidden')), 'rail press docked the popped page');
          assert.ok(!popup.isClosed());
          const asks = await popup.evaluate(() => window.__focusAsks);
          await tid(page, 'popout-focus-btn').click();
          await popup.waitForFunction(n => window.__focusAsks > n, asks, { timeout: 3000 });
          assert.ok(!popup.isClosed() && !(await dockedView(page)).open, 'Focus docked the page');
          step('focus: the rail button and the main window\'s one-click Focus both bring the window up; main stays collapsed');

          // 6. whole pane: every main rail press goes to the pop-out; nothing opens inline beside it
          for (const kind of ['schematic', '3d', 'files']) {
            await tid(page, 'rail-' + kind).click();
            await popup.waitForFunction(k => location.hash.includes('kind=' + k), kind, { timeout: 5000 });
            await popup.locator(`[data-testid="popout-tab-${kind}"].is-on`).waitFor({ timeout: 5000 });
            assert.equal((await dockedView(page)).open, false, 'rail ' + kind + ' opened an inline pane while detached');
            assert.equal(await page.locator('[data-testid="viewer-pane-secondary"]:not(.bp-hidden)').count(), 0);
          }
          step('whole pane: main rail Schematic / 3D / Files all went to the pop-out; no inline pane');

          // 6b. tabs in the pop-out switch locally; the main rail mark follows
          await tid(popup, 'popout-tab-schematic').click();
          await canvasDrawn(popup, '[data-testid="viewer-pane-popout"]', 'pop-out schematic tab');
          await page.waitForFunction(() => document.querySelector('[data-testid="rail-schematic"]')?.getAttribute('data-popped') === 'true', null, { timeout: 5000 });
          await popup.waitForFunction(() => document.title.startsWith('Schematic · ecc83-pp.kicad_sch — Browser test — Browser fixture'), null, { timeout: 5000 });
          await tid(popup, 'popout-tab-diff').click();
          await page.waitForFunction(() => document.querySelector('[data-testid="rail-diff"]')?.getAttribute('data-popped') === 'true', null, { timeout: 5000 });
          await tid(popup, 'popout-tab-board').click();
          await canvasDrawn(popup, '[data-testid="viewer-pane-popout"]', 'pop-out board tab');
          await page.waitForFunction(() => document.querySelector('[data-testid="rail-board"]')?.getAttribute('data-popped') === 'true', null, { timeout: 5000 });
          step('pop-out tabs switch pages locally (Schematic, Diff, Board) and the main rail mark follows');

          // 6c. the strip's panels open in the pop-out
          await tid(popup, 'mgmt-tab-checks').click();
          await popup.locator('[data-testid="mgmt-panel-checks"]').waitFor({ timeout: 5000 });
          await shot(popup, '20-popout-dark-checks-panel');
          await tid(popup, 'mgmt-tab-bom').click();
          await popup.locator('[data-testid="mgmt-panel-bom"]').waitFor({ timeout: 5000 });
          await shot(popup, '21-popout-dark-bom-panel');
          await tid(popup, 'mgmt-tab-bom').click();
          step('pop-out strip: Checks and BOM panels open in the pop-out');

          // 6c'. one active look on the rail: while detached nothing is "active"; hovering a button does not make it look so
          assert.equal(await page.locator('.bp-rail-btn.active').count(), 0, 'a rail button is active while detached');
          const bgOf = id => page.evaluate(i => getComputedStyle(document.querySelector(`[data-testid="rail-${i}"]`)).backgroundColor, id);
          const restBg = await bgOf('3d');
          await tid(page, 'rail-mech').hover();
          assert.equal(await bgOf('mech'), restBg, 'hovered rail button looks active');
          step('rail: no active button while detached; hover does not look active');

          // 6c''. narrow pop-out: one-line rows that scroll, with named ‹ › edges where something is cut off
          await popup.setViewportSize({ width: 360, height: 760 });
          await popup.waitForTimeout(300);
          await tid(popup, 'popout-tools-more-right').waitFor({ timeout: 3000 });
          assert.equal(await tid(popup, 'popout-tools-more-right').getAttribute('aria-label'), 'Viewer tools: more on the right');
          const headRows = await popup.evaluate(() => { const r = document.querySelector('.bp-popout-pane .bp-vh').getBoundingClientRect(); return r.height; });
          assert.ok(headRows < 48, 'viewer header wrapped at 360 px: ' + headRows);
          await tid(popup, 'popout-tools-more-right').click();
          await popup.waitForFunction(() => document.querySelector('.bp-popout-pane .bp-vh-actions').scrollLeft > 0, null, { timeout: 3000 });
          await tid(popup, 'popout-tools-more-left').waitFor({ timeout: 3000 });
          await shot(popup, '31-popout-dark-360-overflow');
          step('narrow pop-out (360 px): header one line, tools scroll, named ‹ › edges work');

          // 6d. fresh screenshots of both windows: dark, light, narrow (the mouse away from the rail)
          await page.mouse.move(600, 400);
          await popup.setViewportSize({ width: 1100, height: 760 });
          await canvasDrawn(popup, '[data-testid="viewer-pane-popout"]', 'pop-out wide');
          await shot(page, '22-main-dark-detached');
          await shot(popup, '23-popout-dark-board');
          await page.evaluate(() => { localStorage.setItem('bp.theme.pref', 'light'); document.documentElement.classList.add('light'); });
          await popup.waitForFunction(() => document.documentElement.classList.contains('light'), null, { timeout: 5000 });
          await page.waitForTimeout(600);
          await shot(page, '24-main-light-detached');
          await shot(popup, '25-popout-light-board');
          await page.setViewportSize({ width: 820, height: 900 });
          await popup.setViewportSize({ width: 480, height: 820 });
          await page.waitForTimeout(400);
          await shot(page, '26-main-light-820');
          await shot(popup, '27-popout-light-480');
          await page.setViewportSize({ width: 390, height: 844 });
          await shot(page, '28-main-light-390');
          await page.evaluate(() => { localStorage.setItem('bp.theme.pref', 'dark'); document.documentElement.classList.remove('light'); });
          await popup.waitForFunction(() => !document.documentElement.classList.contains('light'), null, { timeout: 5000 });
          await page.waitForTimeout(400);
          await shot(page, '29-main-dark-390');
          await shot(popup, '30-popout-dark-480');
          await page.setViewportSize({ width: 1440, height: 900 });
          await popup.setViewportSize({ width: 1100, height: 760 });
          for (const [a, b, out] of [['22-main-dark-detached', '23-popout-dark-board', '40-both-dark'], ['24-main-light-detached', '25-popout-light-board', '41-both-light'], ['26-main-light-820', '27-popout-light-480', '42-both-light-narrow'], ['29-main-dark-390', '30-popout-dark-480', '43-both-dark-narrow']]) {
            execFileSync('convert', [path.join(output, a + '.png'), '-resize', 'x760', path.join(output, b + '.png'), '-resize', 'x760', '-background', '#000', '-splice', '12x0', '+append', path.join(output, out + '.png')]);
          }
          step('screenshots: both windows dark / light, main 820 and 390 with a 480 px pop-out');

          // 7. Dock: back into the main window, window gone, mark cleared
          const closed = popup.waitForEvent('close');
          await tid(popup, 'popout-dock-btn').click();
          await closed;
          await page.locator('[data-testid="viewer-pane"]:not(.bp-hidden)').waitFor();
          await page.locator('[data-testid="rail-board"].active').waitFor({ timeout: 5000 });
          assert.equal(await page.locator('[data-popped="true"]').count(), 0);
          await canvasDrawn(page, '[data-testid="viewer-pane"]', 'docked back');
          await shot(page, '08-main-after-dock');
          step('dock: window closed, page back inline, rail mark cleared', { docked: poppedKind });

          let p2;
          // 9. the window closed from outside (OS close, Ctrl+W, a killed tab): the page comes back inline by itself
          [p2] = await Promise.all([page.waitForEvent('popup'), tid(page, 'viewer-popout-btn').click()]);
          watchErrors(p2, 'popout-os');
          await canvasDrawn(p2, '[data-testid="viewer-pane-popout"]', 'pop-out before OS close');
          // a reload of the pop-out is not a close: it stays popped out
          await p2.reload();
          await canvasDrawn(p2, '[data-testid="viewer-pane-popout"]', 'pop-out after its own reload');
          await page.waitForTimeout(2000);
          let v = await dockedView(page);
          assert.ok(!v.open && v.popped && v.chip, 'pop-out reload docked it: ' + JSON.stringify(v));
          await shot(page, '11-main-before-os-close');
          await p2.close({ runBeforeUnload: false });
          const closedAt = Date.now();
          await page.waitForFunction(() => { const p = document.querySelector('[data-testid="viewer-pane"]'); return p && !p.classList.contains('bp-hidden'); }, null, { timeout: 5000 });
          const redockMs = Date.now() - closedAt;
          await canvasDrawn(page, '[data-testid="viewer-pane"]', 're-docked board after OS close');
          v = await dockedView(page);
          assert.deepEqual(v, { open: true, page: 'Board', file: 'ecc83-pp.kicad_pcb', active: 'board', popped: false, chip: false }, 'OS close did not restore the board inline');
          await shot(page, '12-main-redocked-after-os-close');
          step('OS close: the board re-docked inline by itself (pane open, Board · ecc83-pp.kicad_pcb drawn, rail Board active, chip gone); a pop-out reload did not', { redockMs, view: v });

          // 9b. one-click Dock back from the main window
          [p2] = await Promise.all([page.waitForEvent('popup'), tid(page, 'viewer-popout-btn').click()]);
          watchErrors(p2, 'popout-dockback');
          await canvasDrawn(p2, '[data-testid="viewer-pane-popout"]', 'pop-out before Dock back');
          assert.equal((await dockedView(page)).open, false);
          const c4 = p2.waitForEvent('close');
          await tid(page, 'popout-dock-btn').click();
          await c4;
          await canvasDrawn(page, '[data-testid="viewer-pane"]', 'docked back from main');
          v = await dockedView(page);
          assert.deepEqual(v, { open: true, page: 'Board', file: 'ecc83-pp.kicad_pcb', active: 'board', popped: false, chip: false });
          await shot(page, '13-main-after-dock-back-click');
          step('main Dock back (one click): pop-out window closed, board inline and drawn', { view: v });

          // 10. the main window reloads: it adopts its pop-out again (same tab owner), Dock still works
          [p2] = await Promise.all([page.waitForEvent('popup'), (async () => { await tid(page, 'rail-schematic').click(); await tid(page, 'viewer-popout-btn').click(); })()]);
          watchErrors(p2, 'popout3');
          await canvasDrawn(p2, '[data-testid="viewer-pane-popout"]', 'third pop-out');
          await page.reload();
          await tid(page, 'sidebar-list').waitFor();
          await page.locator('[data-testid="rail-schematic"][data-popped="true"]').waitFor({ timeout: 8000 });
          assert.equal(await tid(p2, 'popout-dock-btn').isEnabled(), true);
          await shot(page, '09-main-reloaded-adopts-popout');
          const c3 = p2.waitForEvent('close');
          await tid(p2, 'popout-dock-btn').click();
          await c3;
          await page.locator('[data-testid="rail-schematic"].active').waitFor({ timeout: 5000 });
          step('reload: main re-adopted the pop-out and Dock brought it back');

          // composite for the report: main and pop-out side by side
          assert.deepEqual(errors, [], 'page errors: ' + errors.join('\n'));
          step('no page errors in either window');
        });
      } finally { ws.close(); }
    } catch (e) {
      console.error('HUB LOG TAIL:\n' + Buffer.concat(logs).toString().slice(-3000));
      throw e;
    } finally {
      if (child.pid && child.exitCode === null) process.kill(-child.pid, 'SIGTERM');
      await exited;
    }
  }, 'popout-mask-fixture');
  await fs.writeFile(path.join(output, 'results.json'), JSON.stringify(results, null, 2));
  console.log('PASS', results.length, 'steps');
} finally {
  // the hub may still be letting go of its home for a moment after SIGTERM
  for (let i = 0; i < 10; ++i) { try { await fs.rm(temp, { recursive: true, force: true }); break; } catch { await Bun.sleep(300); } }
}
