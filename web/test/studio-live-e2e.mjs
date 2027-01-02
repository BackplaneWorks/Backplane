// End-to-end check of the live SexyRendr camera in the web 3D tab: orbit, zoom, presets,
// Save PNG and hot reload, on a disposable board copy. Needs a GPU and a renderer bundle.
//
// Usage:
//   cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub --no-run
//   [BOARD=<project dir>] [BP_E2E_KICAD=<KiCad runtime dir>] [BACKPLANE_KICAD_BLOOD=<Blood runtime dir>] BP_TMP=… SEXCRANDR=<bundle dir> bun web/test/studio-live-e2e.mjs <hub test binary> <screenshot dir>
//
// Never writes to live user data or source board repositories: copies boards into $BP_TMP.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from '../../test/web/rig.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import { createServer } from 'node:net';
import path from 'node:path';

const [binary, output] = process.argv.slice(2);
assert.ok(
  binary && output && process.env.BP_TMP && process.env.SEXCRANDR,
  'usage: SEXCRANDR=<bundle dir> bun web/test/studio-live-e2e.mjs <hub test binary> <shots dir> (BP_TMP set)'
);

const FIXTURES = new URL('../../test/files/fixtures/', import.meta.url);
const DIST = new URL('../dist/', import.meta.url);
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-studio-live-'));
const home = path.join(temp, 'hub');
const agents = path.join(temp, 'agents');

async function copyKicadFiles(srcDir, dstDir) {
  await fs.mkdir(dstDir, { recursive: true });
  const entries = await fs.readdir(srcDir, { withFileTypes: true }).catch(() => []);
  let copied = 0;
  for (const e of entries) {
    if (!e.isFile()) continue;
    if (e.name.startsWith('~') || e.name.endsWith('.lck')) continue;
    if (/\.(kicad_pro|kicad_pcb|kicad_sch|kicad_prl|kicad_sym|fab\.json)$/i.test(e.name)) {
      await fs.copyFile(path.join(srcDir, e.name), path.join(dstDir, e.name));
      copied++;
    }
  }
  return copied;
}

const boards = [];
if (process.env.BOARD) {
  const dir = path.join(temp, 'boards', 'own');
  assert.ok(await copyKicadFiles(process.env.BOARD, dir), 'no KiCad files in BOARD');
  boards.push({ id: 'own', name: path.basename(process.env.BOARD), dir });
}
if (boards.length === 0) {
  const dst = path.join(temp, 'boards', 'ecc83');
  await fs.mkdir(dst, { recursive: true });
  for (const ext of ['kicad_pcb', 'kicad_sch', 'kicad_prl']) {
    await fs.copyFile(new URL('plot/ecc83-pp.' + ext, FIXTURES), path.join(dst, 'ecc83-pp.' + ext));
  }
  await fs.writeFile(path.join(dst, 'ecc83-pp.kicad_pro'), '{}');
  boards.push({ id: 'ecc83', name: 'ecc83-pp', dir: dst });
}

await fs.mkdir(agents, { recursive: true });
const defaultProj = path.join(temp, 'project');
await fs.mkdir(defaultProj, { recursive: true });
await fs.writeFile(path.join(defaultProj, 'ecc83-pp.kicad_pro'), '{}');
if (process.env.BP_E2E_KICAD) {
  const installs = path.join(temp, '.local/share/backplane/kicad');
  await fs.mkdir(installs, { recursive: true });
  await fs.symlink(process.env.BP_E2E_KICAD, path.join(installs, path.basename(process.env.BP_E2E_KICAD)));
}
await fs.mkdir(path.join(temp, 'project'), { recursive: true });
await fs.writeFile(path.join(temp, 'project', 'ecc83-pp.kicad_pro'), '{}');
await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
await fs.mkdir(output, { recursive: true });
await fs.writeFile(
  path.join(agents, 'claude'),
  '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n',
  { mode: 0o700 }
);

const seedEvents = [];
let ts = Math.floor(Date.now() / 1000) - 600; // recent, or the sidebar folds it as quiet
for (const b of boards) {
  seedEvents.push({ $: 'ProjectCreated', id: `p-${b.id}`, title: b.name, root: b.dir, at: ts++ });
  seedEvents.push({
    $: 'ThreadCreated',
    id: `t-${b.id}`,
    project: `p-${b.id}`,
    title: `${b.name} Live studio E2E`,
    env: 'local',
    branch: '',
    worktree: '',
    provider: 'claude',
    model: '',
    at: ts++,
  });
  // A thread nobody wrote in stays out of the sidebar.
  seedEvents.push({ $: 'MessagePosted', thread: `t-${b.id}`, msg: 'm1', role: 'user', text: 'Show the board', at: ts++ });
}
const seed = path.join(temp, 'seed.jsonl');
await fs.writeFile(seed, seedEvents.map((e) => JSON.stringify(e)).join('\n') + '\n');

const probe = createServer();
probe.listen(0, '127.0.0.1');
await once(probe, 'listening');
const nativePort = probe.address().port;
await new Promise((r) => probe.close(r));

const results = [];
const step = (name, extra = {}) => {
  results.push({ step: name, ok: true, ...extra });
  console.log(JSON.stringify(results.at(-1)));
};
const shot = (page, name) => page.screenshot({ path: path.join(output, name + '.png') });

try {
  await withTestTls(path.join(home, 'browser.sock'), async (tls) => {
    const env = {
      PATH: process.env.PATH,
      HOME: temp,
      TMPDIR: temp,
      BP_TMP: temp,
      BACKPLANE_VAULT_KEYRING: 'file',
      BP_WEB_MASK_FIXTURE: 'studio-live-e2e',
      BP_WEB_STANDIN: new URL('../../test/tools/claude_standin.ts', import.meta.url).pathname,
      BP_WEB_FIXTURE: temp,
      BACKPLANE_AGENTS: agents,
      BP_WEB_SEED_EVENTS: seed,
      BP_WEB_NATIVE_PORT: String(nativePort),
      BP_WEB_TLS_PORT: String(tls.port),
      XDG_RUNTIME_DIR: temp,
      ...(process.env.BACKPLANE_KICAD_CLI ? { BACKPLANE_KICAD_CLI: process.env.BACKPLANE_KICAD_CLI } : {}),
      ...(process.env.BACKPLANE_KICAD_BLOOD ? { BACKPLANE_KICAD_BLOOD: process.env.BACKPLANE_KICAD_BLOOD } : {}),
      ...(process.env.VK_ICD_FILENAMES ? { VK_ICD_FILENAMES: process.env.VK_ICD_FILENAMES } : {}),
      ...(process.env.VK_DRIVER_FILES ? { VK_DRIVER_FILES: process.env.VK_DRIVER_FILES } : {}),
      ...(process.env.LP_NUM_THREADS ? { LP_NUM_THREADS: process.env.LP_NUM_THREADS } : {}),
      ...(process.env.STUDIO_LIVE_SOFTWARE ? { SEXCRANDR_SOFTWARE: '1' } : {}),
      BACKPLANE_NO_UPDATE: '1',
      BACKPLANE_SEXCRANDR: path.join(process.env.SEXCRANDR, 'backplane-sexcrandr'),
      BACKPLANE_SEXCRANDR_PREP: path.join(process.env.SEXCRANDR, 'sexcrandr-py/cli.py'),
      BACKPLANE_SEXCRANDR_PYTHON: path.join(process.env.SEXCRANDR, 'sexcrandr-venv/bin/python'),
      SEXCRANDR_ASSETS_DIR: path.join(process.env.SEXCRANDR, 'sexcrandr-assets'),
      BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9',
    };
    const child = spawn(
      binary,
      ['--ignored', '--nocapture', '--exact', 'net::listener::webingress::isolated_browser_hub'],
      { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true }
    );
    const logs = [];
    child.stdout.on('data', (c) => logs.push(c));
    child.stderr.on('data', (c) => logs.push(c));
    const exited = once(child, 'exit');

    try {
      for (let i = 0; !(await fs.stat(path.join(home, 'browser.sock')).then((s) => s.isSocket(), () => false)); ++i) {
        assert.ok(
          child.exitCode === null && i < 400,
          'fixture hub failed to start: ' + Buffer.concat(logs).toString().slice(-2000)
        );
        await Bun.sleep(50);
      }

      const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
      const ws = new WebSocket(`ws://127.0.0.1:${nativePort}/ws?data=1&enc=json`, {
        headers: { Authorization: 'Bearer ' + credential },
      });
      const replies = new Map();
      let next = 0;
      ws.onmessage = (e) => {
        if (typeof e.data === 'string') {
          const f = JSON.parse(e.data);
          if (f.t === 'reply') replies.get(f.id)?.(f);
        }
      };
      await new Promise((res, rej) => {
        ws.onopen = res;
        ws.onerror = () => rej(Error('native connection failed'));
      });
      await Bun.sleep(1000);

      const rpc = async (m, p) => {
        const id = ++next;
        const f = await new Promise((res, rej) => {
          const tm = setTimeout(() => rej(Error(m + ' timed out')), 15000);
          replies.set(id, (resp) => {
            clearTimeout(tm);
            res(resp);
          });
          ws.send(JSON.stringify({ id, m, p }));
        });
        replies.delete(id);
        return f;
      };

      try {
        await withBrowser(tls, async (context, origin) => {
          const webAccess = await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          assert.equal(webAccess.ok, true, 'enable web access');

          // The scripts and styles as built now, also where the hub's program is from before.
          const types = { js: 'application/javascript', css: 'text/css' };
          for (const file of (await fs.readdir(new URL('assets/', DIST))).filter((f) => /\.(js|css)$/.test(f))) {
            const body = await fs.readFile(new URL('assets/' + file, DIST));
            await context.route((u) => new URL(u).pathname.replace(/\/~[0-9a-f]+(?=\/)/, '') === '/assets/' + file,
              (route) => route.fulfill({ status: 200, contentType: types[file.split('.').pop()], body }));
          }

          const page = await context.newPage();
          const errors = [];
          page.on('pageerror', (e) => errors.push(e.message));
          page.on('console', (m) => {
            if (m.type() === 'error' && /Content Security Policy|Refused/.test(m.text())) {
              errors.push('csp: ' + m.text());
            }
          });
          await page.setViewportSize({ width: 1500, height: 940 });
          await page.goto(origin);
          const tid = (id) => page.getByTestId(id);

          await tid('pair-card').waitFor();
          await tid('pair-name').fill('Live studio E2E');
          await tid('pair-request-btn').click();
          await tid('pair-code').waitFor();
          const devPage = await rpc('devices.page', {});
          const row = devPage.result.rows.find(
            (r) => r.label === 'Live studio E2E' && r.buttons?.some((b) => b.action === 'device-web-approve')
          );
          await rpc('devices.page.act', row.buttons.find((b) => b.action === 'device-web-approve'));
          await tid('sidebar-list').waitFor();
          step('paired browser session', { boards: boards.map((b) => b.name) });

          const b = boards[0];
          await tid(`thread-row-t-${b.id}`).click();
          await tid('timeline').waitFor();
          await tid('rail-3d').click();
          const pane = tid('viewer-pane');
          await pane.waitFor();
          const studio = pane.locator('.bp-studio-live');
          const canvas = studio.locator('canvas');
          const pixels = () => canvas.evaluate((c) => {
            const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
            let h = 0;
            for (let i = 0; i < d.length; i += 4 * 97) h = (h * 31 + d[i] + d[i + 1] * 3 + d[i + 2] * 7) | 0;
            return h;
          });
          const software = Boolean(process.env.STUDIO_LIVE_SOFTWARE);
          const targetSamples = software ? 4 : 32;
          const settleTimeout = software ? 180000 : 90000;
          const settled = async () => {
            const handle = await page.waitForFunction(
              (min) => {
                const retry = document.querySelector('[data-testid="board3d-retry"]');
                if (retry && !retry.hidden) return { failed: document.querySelector('.bp-board3d-choice [role="status"]')?.textContent || 'studio unavailable' };
                const live = document.querySelector('.bp-studio-live');
                if (!live) {
                  const st = document.querySelector('.bp-studio [role="status"]');
                  return st ? { failed: 'fell back to stills: ' + (st.textContent?.trim() || 'unknown') } : false;
                }
                const st = live.querySelector('[role="status"]')?.textContent?.trim() || '';
                if (/Render failed/i.test(st)) return { failed: st };
                const samples = Number(live.querySelector('canvas')?.dataset.samples);
                return samples >= min ? { ok: true, samples } : false;
              },
              targetSamples,
              { timeout: settleTimeout }
            );
            const state = await handle.jsonValue();
            if (state && state.failed) {
              throw new Error(`live studio failed before settling: ${state.failed}`);
            }
          };
          // Forget the picture on show, act, and wait for the one that settles after it.
          const after = async (act) => {
            await canvas.evaluate((c) => { c.dataset.samples = ''; });
            await act();
            await settled();
          };
          // The regular 3D view first, and it stays until the person chooses SexyRendr and that has a picture.
          const solid = pane.locator('canvas.bp-viewer-canvas'), says = pane.locator('.bp-board3d-choice [role="status"]');
          const regular = tid('board3d-regular'), sexy = tid('board3d-sexyrendr'), cancel = tid('board3d-cancel');
          const pressed = async (b) => (await b.getAttribute('aria-pressed')) === 'true';
          const drawnSolid = () => page.waitForFunction(() => {
            const c = document.querySelector('canvas.bp-viewer-canvas');
            if (!c?.width) return false;
            const s = document.createElement('canvas');
            s.width = s.height = 64;
            const g = s.getContext('2d');
            g.drawImage(c, 0, 0, 64, 64);
            return new Set(new Uint32Array(g.getImageData(0, 0, 64, 64).data.buffer)).size > 20;
          }, null, { timeout: 60000 });
          await regular.waitFor({ timeout: 60000 });
          await drawnSolid();
          assert.ok(await pressed(regular) && !await pressed(sexy), 'the regular view until chosen');
          assert.equal(await studio.count(), 0, 'nothing rendered unasked');
          await shot(page, 'live-0-regular');
          await sexy.click();
          await cancel.waitFor();
          assert.ok(await pressed(sexy));
          assert.ok(await solid.isVisible() && !await canvas.isVisible(), 'the regular view while SexyRendr prepares');
          assert.ok((await says.textContent()).trim(), 'says what it does');
          await shot(page, 'live-0-rendering');
          await cancel.click();
          assert.equal(await studio.count(), 0);
          assert.ok(await pressed(regular) && await solid.isVisible(), 'cancelled: the regular view');
          step('regular view first, kept while rendering, cancel');
          const t0 = Date.now();
          await sexy.click();
          await settled();
          assert.ok(await canvas.isVisible() && !await cancel.isVisible());
          step('first path-traced picture', { ms: Date.now() - t0 });
          await shot(page, 'live-1-hero');
          const hero = await pixels();

          // Orbit: count the pictures that arrive while the pointer moves.
          await page.evaluate(() => {
            const c = document.querySelector('.bp-studio-live canvas');
            const g = c.getContext('2d'), draw = g.drawImage.bind(g);
            globalThis.__drawn = 0;
            g.drawImage = (...a) => { globalThis.__drawn++; draw(...a); };
          });
          const box = await canvas.boundingBox();
          const cx = box.x + box.width / 2, cy = box.y + box.height / 2;
          await page.mouse.move(cx, cy);
          await page.mouse.down();
          const t1 = Date.now();
          for (let i = 1; i <= 90; i++) { await page.mouse.move(cx + i * 3, cy + i); await Bun.sleep(8); }
          const secs = (Date.now() - t1) / 1000;
          const drawn = await page.evaluate(() => globalThis.__drawn);
          await after(() => page.mouse.up().then(() => page.mouse.move(cx, cy)));
          const minOrbitFrames = software ? 1 : 10;
          assert.notEqual(await pixels(), hero, 'orbit moved the camera');
          assert.ok(drawn >= minOrbitFrames, `only ${drawn} pictures while dragging (need >= ${minOrbitFrames})`);
          step('orbit', { fps: Math.round(drawn / secs) });
          await shot(page, 'live-2-orbit');

          const before = await pixels();
          await page.mouse.move(cx + 100, cy + 40);
          await after(async () => { for (let i = 0; i < 6; i++) await page.mouse.wheel(0, -120); });
          assert.notEqual(await pixels(), before, 'wheel zoomed');
          await shot(page, 'live-3-zoom');

          await after(() => studio.getByRole('button', { name: 'Bottom', exact: true }).click());
          await after(() => studio.getByRole('button', { name: 'Ortho', exact: true }).click());
          assert.equal(await studio.getByRole('button', { name: 'Ortho', exact: true }).getAttribute('aria-pressed'), 'true');
          await shot(page, 'live-4-bottom-ortho');
          step('presets and projection');

          // Clear samples before Save PNG so the post-still settle waits for the fresh
          // accumulation that `op == "png"` triggers after resizing back to the live viewport.
          await canvas.evaluate((c) => { c.dataset.samples = ''; });
          const [saved] = await Promise.all([page.waitForEvent('download', { timeout: software ? 180000 : 60000 }), studio.getByRole('button', { name: 'Save PNG' }).click()]);
          const png = await fs.readFile(await saved.path());
          assert.equal(png.subarray(1, 4).toString(), 'PNG');
          assert.ok(Math.max(png.readUInt32BE(16), png.readUInt32BE(20)) >= 2500, 'full size still');
          await fs.writeFile(path.join(output, 'live-5-saved.png'), png);
          step('save PNG', { name: saved.suggestedFilename(), width: png.readUInt32BE(16), height: png.readUInt32BE(20) });

          // A save of the board repaints it and keeps the camera.
          const pcb = path.join(b.dir, (await fs.readdir(b.dir)).find((f) => f.endsWith('.kicad_pcb')));
          await settled();
          const same = await pixels();
          await Bun.sleep(1500);
          assert.equal(await pixels(), same, 'at rest nothing repaints');
          const text = await fs.readFile(pcb, 'utf8');
          // The footprint's own position; `at` in its properties is relative to it.
          const [, x, y] = /\n\t\t\(at ([-\d.]+) ([-\d.]+)/.exec(text.slice(text.indexOf('(footprint')));
          const ring = `(gr_circle (center ${x} ${y}) (end ${Number(x) + 9} ${y}) (stroke (width 1.5) (type solid)) (fill no) (layer "B.SilkS") (uuid "00000000-0000-4000-8000-00000000e2e1"))`;
          const save = async (body, act = async () => {}) => {
            const at = Date.now();
            await after(async () => {
              await fs.writeFile(pcb + '.new', body);
              await fs.rename(pcb + '.new', pcb);
              await act();
            });
            assert.equal(await studio.getByRole('button', { name: 'Ortho', exact: true }).getAttribute('aria-pressed'), 'true', 'the camera stays');
            return Date.now() - at;
          };
          const ms = await save(text.slice(0, text.lastIndexOf(')')) + ring + '\n)\n',
            () => studio.getByRole('status').filter({ hasText: 'Updating' }).waitFor({ timeout: 15000 }));
          assert.notEqual(await pixels(), same, 'the new silkscreen shows');
          await shot(page, 'live-6-reloaded');
          await save(text); // its scene is still there, so this one can be too quick to say Updating
          assert.equal(await pixels(), same, 'taking it out again gives the first picture back');
          step('hot reload', { ms });

          // An update is cancelled like a first render: the picture there is stays.
          await fs.writeFile(pcb + '.new', text.slice(0, text.lastIndexOf(')')) + ring.replace(Number(x) + 9, Number(x) + 5) + '\n)\n');
          await fs.rename(pcb + '.new', pcb);
          await cancel.click({ timeout: 15000 });
          await cancel.waitFor({ state: 'hidden', timeout: 15000 });
          await Bun.sleep(2000);
          assert.ok(await canvas.isVisible() && !await cancel.isVisible(), 'the picture stays and the same save is not prepared again');
          assert.equal(await pixels(), same);
          await save(text);
          step('cancel an update');

          // The choice is kept, and the regular view is one press away. (A reload opens the thread without its pane.)
          const reopen = async () => {
            await page.reload();
            await tid('timeline').waitFor();
            await tid('rail-3d').click();
          };
          await reopen();
          await settled();
          assert.ok(await pressed(sexy), 'SexyRendr after a reload');
          await regular.click();
          assert.equal(await studio.count(), 0);
          await drawnSolid();
          await reopen();
          await regular.waitFor({ timeout: 60000 });
          await drawnSolid();
          assert.ok(await pressed(regular) && await studio.count() === 0, 'the regular view after a reload');
          step('the choice is remembered');

          // The choice speaks the app's language, which may be another than the browser's.
          await page.evaluate(() => localStorage.setItem('bp.locale', 'ja'));
          await reopen();
          await pane.getByRole('button', { name: '通常の3D', exact: true }).waitFor({ timeout: 60000 });
          await sexy.click();
          await settled();
          await studio.getByRole('button', { name: '上', exact: true }).waitFor({ timeout: 5000 });
          // Changed while the picture is open: its buttons follow, and it is not rendered again.
          await canvas.evaluate((c) => { c.dataset.same = '1'; });
          await tid('settings-btn').click();
          await tid('settings-locale-en').click();
          await page.keyboard.press('Escape');
          await studio.getByRole('button', { name: 'Top', exact: true }).waitFor({ timeout: 5000 });
          assert.equal(await regular.textContent(), 'Regular 3D');
          assert.equal(await canvas.getAttribute('data-same'), '1');
          await regular.click();
          await page.evaluate(() => localStorage.removeItem('bp.locale'));
          step('the language of the app');

          // On a phone the modes and marks are the regular view's: SexyRendr covers them, and they are back with it.
          await page.setViewportSize({ width: 390, height: 844 });
          const cdp = await context.newCDPSession(page);
          await cdp.send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
          await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
          await reopen();
          const modes = tid('viewer-modes'), marks = pane.locator('.bp-hand-layer');
          await modes.waitFor({ timeout: 60000 });
          await drawnSolid();
          const at = await modes.boundingBox(), view = await solid.boundingBox();
          const touch = (type, points) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: points.map(([px, py], id) => ({ x: px, y: py, id })) });
          const press = async (el) => {
            const b = await el.boundingBox();
            await touch('touchStart', [[b.x + b.width / 2, b.y + b.height / 2]]);
            await touch('touchEnd', []);
          };
          await press(tid('mode-arrow'));
          const from = [view.x + view.width * 0.3, view.y + view.height * 0.3];
          await touch('touchStart', [from]);
          for (let i = 1; i <= 8; i++) await touch('touchMove', [[from[0] + i * 12, from[1] + i * 12]]);
          await Bun.sleep(150); // the finger rests before it lifts: else it is a fling, and the next tap only stops that
          await touch('touchEnd', []);
          await Bun.sleep(150);
          await shot(page, 'live-7-phone-mark');
          await press(sexy);
          await page.waitForFunction(() => document.querySelector('[data-testid="board3d-sexyrendr"]')?.getAttribute('aria-pressed') === 'true', null, { timeout: 5000 });
          await settled();
          await shot(page, 'live-8-phone-rendered');
          assert.ok(!await modes.isVisible() && !await marks.isVisible(), 'no marks over the rendered picture');
          assert.ok(await page.evaluate(([mx, my]) => !!document.elementFromPoint(mx, my)?.closest('.bp-board3d-over'), [at.x + at.width / 2, at.y + at.height / 2]), 'the picture takes the finger where the modes were');
          await press(regular);
          await modes.waitFor();
          assert.ok(await marks.isVisible(), 'the marks are back with the regular view');
          step('phone: marks stay with the regular view');

          assert.deepEqual(errors, [], 'no browser page/CSP errors');
          step('zero page/CSP errors');
        });
      } catch (err) {
        const tail = Buffer.concat(logs).toString().slice(-4000).trim();
        if (tail) console.error('--- hub output ---\n' + tail + '\n--- end hub output ---');
        throw err;
      } finally {
        ws.close();
      }
    } finally {
      try { process.kill(-child.pid, 'SIGTERM'); } catch {}
      await Promise.race([exited, Bun.sleep(3000)]);
      try { process.kill(-child.pid, 'SIGKILL'); } catch {}
    }
  });
} finally {
  await fs.rm(temp, { recursive: true, force: true });
}
