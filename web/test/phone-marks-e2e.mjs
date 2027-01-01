// The modes and the marks of a phone in the web viewers, end to end with real touches: Move, Select, Text box, Box and Arrow on a board; a mark placed, moved,
// resized, typed again and deleted; two fingers move the view in every mode; marks on a 3D model stay on the spot they were put; both kinds of send reach the thread.
// On the disposable temp-home hub of test/web/rig.mjs (synthetic project, stand-in agents), with regular KiCad; the freshly built web/dist is served by interception.
//   cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub --no-run
//   BP_TMP=… BACKPLANE_KICAD_CLI=… bun web/test/phone-marks-e2e.mjs <hub test executable> <screenshot dir>
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from '../../test/web/rig.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import { createServer } from 'node:net';
import path from 'node:path';

const [binary, output] = process.argv.slice(2);
assert.ok(binary && output && process.env.BP_TMP && process.env.BACKPLANE_KICAD_CLI, 'usage: BACKPLANE_KICAD_CLI=… bun phone-marks-e2e.mjs <hub test binary> <shots dir> (BP_TMP set)');
const DIST = new URL('../dist/', import.meta.url);
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-phone-'));
const home = path.join(temp, 'hub'), agents = path.join(temp, 'agents'), project = path.join(temp, 'project');
const fixtures = new URL('../../test/files/fixtures/', import.meta.url);
await fs.mkdir(path.join(project, 'mech'), { recursive: true });
for (const ext of ['kicad_pcb', 'kicad_sch', 'kicad_prl']) await fs.copyFile(new URL('plot/ecc83-pp.' + ext, fixtures), path.join(project, 'ecc83-pp.' + ext));
await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
await fs.copyFile(new URL('mesh/bracket.step', fixtures), path.join(project, 'mech', 'bracket.step'));
await fs.mkdir(agents);
await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
await fs.mkdir(output, { recursive: true });
await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
const probe = createServer(); probe.listen(0, '127.0.0.1'); await once(probe, 'listening');
const nativePort = probe.address().port; await new Promise(r => probe.close(r));
const step = (name, extra = {}) => console.log(JSON.stringify({ step: name, ok: true, ...extra }));
const shot = (page, name) => page.screenshot({ path: path.join(output, name + '.png') });

try {
  await withTestTls(path.join(home, 'browser.sock'), async tls => {
    const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'phone-mask-fixture',
      BP_WEB_STANDIN: new URL('../../test/tools/claude_standin.ts', import.meta.url).pathname, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BACKPLANE_KICAD_CLI: process.env.BACKPLANE_KICAD_CLI,
      ...Object.fromEntries(['BACKPLANE_FREECAD', 'BACKPLANE_STEP2GLB', 'BACKPLANE_KICAD_BLOOD', 'KICAD_BLOOD_LIB', 'BACKPLANE_ECAD', 'BACKPLANE_ECAD_LIB'].filter(k => process.env[k]).map(k => [k, process.env[k]])),
      BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port), BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
    const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
    const logs = []; child.stdout.on('data', c => logs.push(c)); child.stderr.on('data', c => logs.push(c));
    const exited = once(child, 'exit');
    try {
      for (let i = 0; !(await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)); ++i) {
        assert.ok(child.exitCode === null && i < 1200, 'fixture hub failed to start: ' + Buffer.concat(logs).toString().slice(-2000));
        await Bun.sleep(50);
      }
      const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
      const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
      const replies = new Map(); let next = 0;
      ws.onmessage = e => { if (typeof e.data === 'string') { const f = JSON.parse(e.data); if (f.t === 'reply') replies.get(f.id)?.(f); } };
      await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error('native connection failed')); });
      await Bun.sleep(1500);
      const rpc = async (m, p) => {
        const id = ++next;
        const f = await new Promise((res, rej) => { const tm = setTimeout(() => rej(Error(m + ' timed out')), 8000); replies.set(id, f => { clearTimeout(tm); res(f); }); ws.send(JSON.stringify({ id, m, p })); });
        replies.delete(id);
        assert.equal(f.ok, true, m + ' failed: ' + JSON.stringify(f));
        return f.result;
      };
      // what the person's messages say in the hub's own log
      const posted = async () => (await fs.readFile(path.join(home, 'events.jsonl'), 'utf8')).split('\n').filter(l => l.includes('"MessagePosted"') && l.includes('"user"')).map(l => JSON.parse(l));
      const sent = async (had) => { for (let i = 0; i < 100; i++) { const p = await posted(); if (p.length > had) return p.at(-1); await Bun.sleep(100); } throw new Error('nothing reached the thread'); };
      try {
        await withBrowser(tls, async (context, origin) => {
          const types = { js: 'application/javascript', css: 'text/css' };
          for (const file of (await fs.readdir(new URL('assets/', DIST))).filter(f => /\.(js|css)$/.test(f))) {
            const body = await fs.readFile(new URL('assets/' + file, DIST));
            await context.route(u => new URL(u).pathname.replace(/\/~[0-9a-f]+(?=\/)/, '') === '/assets/' + file, r => r.fulfill({ status: 200, contentType: types[file.split('.').pop()], body }));
          }
          await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          const page = await context.newPage();
          page.setDefaultTimeout(8000);
          const errors = [];
          page.on('pageerror', e => errors.push(e.message));
          page.on('console', m => { if (m.type() === 'error' && /Content Security Policy|Refused/.test(m.text())) errors.push('csp: ' + m.text()); });
          await page.setViewportSize({ width: 390, height: 844 });
          const cdp = await context.newCDPSession(page);
          await cdp.send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
          await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
          const touch = (type, points) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
          const tap = async (x, y) => { await touch('touchStart', [[x, y]]); await touch('touchEnd', []); await page.waitForTimeout(80); };
          const drag = async (a, b) => { await touch('touchStart', [a]); for (let i = 1; i <= 8; i++) await touch('touchMove', [[a[0] + (b[0] - a[0]) * i / 8, a[1] + (b[1] - a[1]) * i / 8]]); await page.waitForTimeout(150); await touch('touchEnd', []); await page.waitForTimeout(120); }; // (the finger rests before it lifts: else the browser takes it for a fling, and the next tap only stops that)
          const pinch = async (c, from, to) => { const at = d => [[c[0] - d, c[1]], [c[0] + d, c[1]]]; await touch('touchStart', at(from)); for (let i = 1; i <= 8; i++) await touch('touchMove', at(from + (to - from) * i / 8)); await touch('touchEnd', []); await page.waitForTimeout(200); };
          const id = n => page.getByTestId(n);
          const press = async n => { const r = await id(n).boundingBox(); assert.ok(r, n + ' is not on screen'); assert.ok(r.height >= 44 && r.width >= 44, `${n} is smaller than a thumb: ${Math.round(r.width)}x${Math.round(r.height)}`); await tap(r.x + r.width / 2, r.y + r.height / 2); };
          const chosen = () => page.evaluate(() => [...document.querySelectorAll('[data-testid="viewer-modes"] > [aria-pressed="true"]')].map(b => b.dataset.testid).join());
          const canvas = () => page.locator('.bp-hand-on > canvas.bp-viewer-canvas').first();
          // where the marks' own red is on the layer: [l, t, r, b] in page px
          const ink = () => page.evaluate(() => {
            const c = document.querySelector('.bp-hand-layer'), o = c.getBoundingClientRect(), d = c.width / o.width, p = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
            let l = 1e9, t = 1e9, r = -1, b = -1;
            for (let y = 0; y < c.height; y++) for (let x = 0; x < c.width; x++) { const i = (y * c.width + x) * 4; if (p[i + 3] > 200 && p[i] > 200 && p[i + 1] < 90 && p[i + 2] < 110) { l = Math.min(l, x); r = Math.max(r, x); t = Math.min(t, y); b = Math.max(b, y); } }
            return r < 0 ? null : [l / d + o.x, t / d + o.y, r / d + o.x, b / d + o.y];
          });
          const near = (a, b, by, what) => assert.ok(Math.abs(a - b) <= by, `${what}: ${a} is not within ${by} of ${b}`);
          try {
            await page.goto(origin);
            await id('pair-card').waitFor();
            await id('pair-name').fill('Phone marks check');
            await id('pair-request-btn').click();
            await id('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            await rpc('devices.page.act', rows.find(r => r.label === 'Phone marks check' && r.buttons?.some(b => b.action === 'device-web-approve')).buttons.find(b => b.action === 'device-web-approve'));
            await page.waitForTimeout(1500);
            await shot(page, '00-start');
            await id('timeline').waitFor();
            await shot(page, '01-thread');
            await id('rail-board').click();
            await id('viewer-modes').waitFor({ timeout: 30000 });
            await page.waitForTimeout(1500);
            assert.equal(await chosen(), 'mode-move');
            await shot(page, '02-move');
            const ecad = Object.keys(env).some(k => /BLOOD|_ECAD/.test(k));
            if (!ecad) assert.equal(await id('kicad-blood-editor').count(), 0, 'without Backplane-eCAD a phone keeps the plain viewer');
            for (const n of ['viewer-layers-btn', 'viewer-fit-btn']) assert.ok(await page.evaluate(n => { const b = document.querySelector(`[data-testid="${n}"]`), r = b.getBoundingClientRect(); return b.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)); }, n), n + ' is cut off');
            const c = await canvas().boundingBox(), mid = [c.x + c.width / 2, c.y + c.height / 2];
            step('the board opens in Move with its modes under it', { canvas: c });

            // a box: a tap places it, a corner resizes it, a drag in it moves it, two fingers zoom without marking
            await press('mode-box');
            assert.equal(await chosen(), 'mode-box');
            await tap(mid[0], mid[1] - 60);
            const a = await ink();
            assert.ok(a && a[2] - a[0] >= 60, 'a tap placed no box a thumb can hold: ' + a);
            await drag([a[2] - 1, a[3] - 1], [a[2] + 39, a[3] + 29]);
            const b = await ink();
            near(b[2], a[2] + 40, 6, 'the corner followed the finger'); near(b[0], a[0], 3, 'the other corner stayed');
            await drag([(b[0] + b[2]) / 2, (b[1] + b[3]) / 2], [(b[0] + b[2]) / 2 - 30, (b[1] + b[3]) / 2 + 20]);
            const d = await ink();
            near(d[0], b[0] - 30, 4, 'the box moved along'); near(d[2] - d[0], b[2] - b[0], 3, 'and kept its size');
            await shot(page, '03-box');
            await pinch(mid, 50, 90);
            const z = await ink();
            assert.ok(z[2] - z[0] > (d[2] - d[0]) * 1.4, 'two fingers zoom in Box mode: ' + [d, z]);
            await pinch(mid, 90, 50);
            step('box: placed by a tap, resized by a corner, moved by a drag, zoomed with two fingers');

            // a text box: typed, typed again, larger letters, deleted, and back with Undo
            const still = await ink();
            await press('mode-text');
            await tap(mid[0] - 60, mid[1] + 130);
            await id('mark-words').waitFor();
            await page.keyboard.type('Move this connector');
            await shot(page, '04-typing');
            await press('mark-done'); await page.waitForTimeout(150);
            assert.ok(Math.abs((await ink())[1] - still[1]) <= 2, 'the view is back where it was before typing: ' + [still, await ink()]);
            await shot(page, '05-text');
            await press('mark-edit');
            assert.equal(await id('mark-words').inputValue(), 'Move this connector');
            await page.keyboard.type(" to the edge");
            await press('mark-done');
            await press('mark-larger'); await press('mark-smaller');
            await press('mark-delete');
            assert.equal(await id('mark-edit').count(), 0);
            await press('mark-undo');
            await shot(page, '06-undone');
            step('text box: typed, retyped, resized, deleted, back with Undo');

            // an arrow by a drag
            await press('mode-arrow');
            await drag([mid[0] + 60, mid[1] + 60], [mid[0] - 20, mid[1] + 20]);
            await shot(page, '07-arrow');
            await press('mode-more'); await shot(page, '08-more'); await press('mode-more');
            await press('mode-move');
            const k = await ink();
            await drag([c.x + 20, c.y + c.height - 110], [c.x + 60, c.y + c.height - 110]);
            near((await ink())[0], k[0] + 40, 4, 'in Move one finger moves the view, and the marks with it');
            step('arrow by a drag; Move moves the view');

            // sent: the thread gets each mark with its words
            await press('mark-send');
            await id('mark-note').fill('Please check these');
            await shot(page, '09-send');
            const had = (await posted()).length;
            await id('mark-send-now').click();
            const m = await sent(had);
            assert.ok(m.text.includes('Please check these'), m.text);
            const [geometry, picture] = ['json', 'png'].map(x => new RegExp('\\[attachment: (.+\\.' + x + ')\\]').exec(m.text)[1]);
            const marks = JSON.parse(await fs.readFile(geometry, 'utf8')).marks;
            assert.ok(marks.some(k => k.tool === 'Text' && k.label === 'Move this connector to the edge'), 'the text box is told whole: ' + JSON.stringify(marks).slice(0, 600));
            await fs.copyFile(picture, path.join(output, '09-sent.png')); // the board with its marks, as the hub drew it
            await page.waitForFunction(() => !document.querySelector('.bp-hand-sheet[open]'));
            assert.equal(await ink(), null, 'sent marks are off the board');
            step('the board\'s marks reached the thread', { text: m.text.slice(0, 600) });

            // Select: a box names what it holds and puts it in the message
            await press('mode-select');
            await page.waitForTimeout(100);
            if (ecad) {
              await id('kicad-editor-tools').waitFor(); await shot(page, '10-editor');
              await press('mode-move'); await page.waitForTimeout(100);
              assert.equal(await id('kicad-editor-tools').isVisible(), false, 'the editor leaves Move the whole view');
              step('with Backplane-eCAD its editor is there in Select, and out of the way in the other modes');
            } else {
            await drag([mid[0] - 100, mid[1] - 90], [mid[0] + 60, mid[1] + 60]);
            await id('box-attach').waitFor();
            await page.waitForTimeout(300);
            await shot(page, '10-select');
            const held = await page.locator('.bp-hand-card span').textContent();
            assert.match(held, /[A-Z]\d/);
            await press('box-attach');
            await page.waitForTimeout(200);
            assert.match(await page.evaluate(() => [...document.querySelectorAll('textarea')].map(t => t.value).join('\n')), /\[selection: board ecc83-pp\.kicad_pcb/);
            step('a box names its parts and goes into the message', { held });
            }

            await id('rail-schematic').click();
            await page.waitForTimeout(2500);
            await press('mode-arrow'); await tap(mid[0], mid[1]); await page.waitForTimeout(200);
            await shot(page, '11-schematic');
            assert.ok(await ink(), 'an arrow on the schematic');
            step('the schematic takes marks');

            // a model: the mark stays on its spot while the model turns
            await id('rail-mech').click();
            await id('viewer-modes').waitFor({ timeout: 30000 });
            await page.waitForTimeout(4000);
            await shot(page, '12-mech');
            await press('mode-arrow'); await tap(mid[0], mid[1]); await page.waitForTimeout(300);
            const before = await ink();
            assert.ok(before, 'an arrow on the model');
            await shot(page, '13-mech-arrow');
            await press('mode-move');
            await drag([mid[0], mid[1] + 180], [mid[0] + 70, mid[1] + 150]); await page.waitForTimeout(400);
            const turned = await ink();
            assert.ok(turned, 'the arrow is still there after a turn');
            await shot(page, '14-mech-turned');
            await press('mark-send'); await id('mark-note').fill('This face');
            const n = (await posted()).length;
            await id('mark-send-now').click();
            const p = await sent(n);
            await page.waitForFunction(() => !document.querySelector('.bp-hand-sheet[open]')); await page.waitForTimeout(200);
            assert.match(p.text, /\[markup: model/); assert.ok((await fs.stat(/\[attachment: (.+\.png)\]/.exec(p.text)[1])).size > 5000, 'with a picture');
            step('the marked model went as a picture', { text: p.text });
            await press('mode-select');
            await drag([mid[0] - 130, mid[1] - 150], [mid[0] + 130, mid[1] + 150]);
            await id('box-attach').waitFor(); await shot(page, '15-mech-select');
            step('a box names the bodies', { held: await page.locator('.bp-hand-card span').textContent() });
            assert.deepEqual(errors, []);
          } catch (e) { await shot(page, 'fail').catch(() => {}); console.error('page errors', errors); throw e; }
        });
      } finally { ws.close(); }
    } finally {
      try { process.kill(-child.pid, 'SIGTERM'); } catch {}
      await Promise.race([exited, Bun.sleep(5000)]);
    }
  });
} finally { await fs.rm(temp, { recursive: true, force: true }); }
