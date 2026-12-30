// The usage charts in a paired browser, driven headless against the disposable browser hub of rig.mjs on SIMULATED history (test/e2e/usage_history_seed.py: made-up
// readings of stand-in accounts, no real login). Run with bun test/web/usage-chart.mjs <hub test executable> <screenshot directory>, after
// cargo-q test --bin backplane-hub --no-run in native/host. Checks that nothing on the page is wider than it at any size, that the crosshair's box stays inside the
// chart, that a finger and the arrow keys read it, and that hiding a line and changing the range work; leaves a picture of each step.
// WEB_DIST=<dir>: the page's script and style come from this build instead of the one in the executable.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from './rig.mjs';

const [binary, output] = process.argv.slice(2);
assert.ok(binary && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun test/web/usage-chart.mjs <hub test executable> <screenshot directory>');
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-usage-'));
try { // whatever fails from here on, the folder goes
const home = path.join(temp, 'hub'), project = path.join(temp, 'project'), seed = path.join(temp, 'seed');
for (const d of [project, seed, output]) await fs.mkdir(d, { recursive: true });
await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
execFileSync('python3', [new URL('../e2e/usage_history_seed.py', import.meta.url).pathname, seed, project]);
await fs.rename(path.join(seed, 'bin'), path.join(temp, 'agents'));
const free = async () => { const s = createServer(); s.listen(0, '127.0.0.1'); await once(s, 'listening'); const p = s.address().port; await new Promise(r => s.close(r)); return p; };
const nativePort = await free(), shots = [];
  await withTestTls(path.join(home, 'browser.sock'), async tls => {
    const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'fixture-mask-usage', BP_WEB_FIXTURE: temp,
      BP_WEB_SEED_EVENTS: path.join(seed, 'home', 'events.jsonl'), BP_WEB_SEED_MADE_UP: '1', BACKPLANE_AGENTS: path.join(temp, 'agents'), BACKPLANE_USAGE_READ: '1', BP_WEB_NATIVE_PORT: String(nativePort),
      BP_WEB_TLS_PORT: String(tls.port), BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
    const child = spawn(binary, ['--ignored', '--exact', '--nocapture', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
    const logs = []; const log = () => Buffer.concat(logs).toString();
    for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => logs.push(chunk));
    try {
      const until = async (what, ok, tries = 600) => { for (let i = 0; !(await ok()); ++i) { assert.ok(child.exitCode === null && i < tries, what + ': ' + log().slice(-2000)); await Bun.sleep(50); } };
      await until('the hub did not start', () => fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false));
      const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
      const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
      const replies = new Map(); let next = 0;
      ws.onmessage = e => { if (typeof e.data !== 'string') return; const f = JSON.parse(e.data); if (f.t === 'reply') replies.get(f.id)?.(f); };
      await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(Error('native fixture connection failed')); });
      const rpc = (m, p) => new Promise((resolve, reject) => { const id = ++next; const t = setTimeout(() => reject(Error(m + ' timed out')), 15000);
        replies.set(id, f => { clearTimeout(t); replies.delete(id); f.ok ? resolve(f.result) : reject(Error(m + ': ' + JSON.stringify(f.error))); }); ws.send(JSON.stringify({ id, m, p })); });
      await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
      // every stand-in read once, so the rows are the accounts' own, and the log's readings behind them
      await until('the stand-ins were not read', async () => { const s = (await rpc('accounts.usage', { frame: '24h' })).groups?.[0]?.series ?? []; return s.length >= 4 && s.every(x => x.segs.some(g => g.pts.length > 3)); }, 1200);
      await withBrowser(tls, async (context, origin) => {
        const page = await context.newPage(), errors = []; page.on('pageerror', e => errors.push(String(e)));
        if (process.env.WEB_DIST) for (const [name, type] of [['app.js', 'application/javascript'], ['usage-chart.js', 'application/javascript'], ['style.css', 'text/css']])
          await page.route(u => new URL(u).pathname.replace(/\/~[0-9a-f]+(?=\/)/, '') === '/assets/' + name, async r => r.fulfill({ body: await fs.readFile(path.join(process.env.WEB_DIST, 'assets', name)), contentType: type }));
        const id = x => page.getByTestId(x);
        const shot = async name => { await page.waitForTimeout(250); await page.screenshot({ path: path.join(output, name + '.png') }); shots.push(name); };
        const fits = async what => { const wide = await page.evaluate(() => { const c = document.querySelector('[data-testid="usage-chart"]').getBoundingClientRect(), out = [];
          for (const e of document.querySelectorAll('[data-testid="usage-chart"] *')) { const r = e.getBoundingClientRect(); if (r.width && !e.closest('svg') && (r.left < c.left - 1 || r.right > c.right + 1)) out.push(e.className + ' ' + r.left + ' ' + r.right); }
          if (document.documentElement.scrollWidth > innerWidth) out.push('the page scrolls sideways'); return out; }); assert.deepEqual(wide, [], what); };
        const open = async (width, height, theme) => { await page.setViewportSize({ width: 1440, height: 900 }); await page.evaluate(t => localStorage.setItem('bp.theme.pref', t), theme); await page.reload();
          await id('settings-btn').first().click(); await id('settings-nav-accounts').first().click(); await id('usage-plot').waitFor({ timeout: 15000 });
          await page.setViewportSize({ width, height }); await page.waitForTimeout(300); await id('usage-chart').scrollIntoViewIfNeeded(); };
        // each line in its account's own colour (a page policy that drops an inline style leaves them undrawn, and the page still looks laid out)
        const drawn = async () => { const [n, colors] = await page.evaluate(() => { const c = [...document.querySelectorAll('[data-testid="usage-plot"] .bp-usage-curve')]; return [c.length, c.map(e => getComputedStyle(e).stroke)]; });
          assert.ok(n > 0 && colors.every(c => /^rgb/.test(c)) && new Set(colors).size >= 4, 'the lines: ' + colors.slice(0, 6)); };
        const read = async f => { const b = await id('usage-plot').boundingBox(); await page.mouse.move(b.x + b.width * f, b.y + b.height * 0.4); await page.locator('.bp-usage-tip:not(.bp-hidden)').waitFor(); };
        await page.setViewportSize({ width: 1440, height: 900 }); await page.goto(origin);
        await id('pair-name').fill('Laptop browser'); await id('pair-request-btn').click(); await id('pair-code').waitFor();
        await rpc('devices.page.act', (await rpc('devices.page', {})).rows.flatMap(r => r.buttons || []).find(b => b.action === 'device-web-approve'));
        await id('sidebar-list').waitFor();
        for (const theme of ['dark', 'light']) {
          await open(1440, 900, theme); await drawn(); await fits('1440'); await shot(theme + '-1440');
          for (const f of [0.02, 0.5, 0.98]) { await read(f); await fits('the box at ' + f); }
          await read(theme === 'dark' ? 0.62 : 0.93); await shot(theme + '-1440-hover');
          await id('usage-group-10080').click(); await id('usage-frame-7d').click(); await page.waitForTimeout(600); await read(0.55); await shot(theme + '-week-7d');
          await id('usage-group-tokens').click(); await fits('tokens'); await read(0.5); await shot(theme + '-tokens-7d');
          for (const width of [820, 390, 320]) { await open(width, width > 500 ? 1180 : 844, theme); await fits(String(width)); await shot(`${theme}-${width}`); await read(0.7); await fits(width + ' box'); await shot(`${theme}-${width}-read`); }
        }
        // the keyboard reads it too, Escape lets go, and a press on a row hides its line
        await open(1440, 900, 'dark'); await id('usage-plot').focus(); await page.keyboard.press('ArrowLeft'); const first = await page.locator('.bp-usage-when').innerText();
        await page.keyboard.press('ArrowLeft'); await page.keyboard.press('ArrowLeft'); assert.notEqual(await page.locator('.bp-usage-when').innerText(), first, 'an arrow key moves the crosshair');
        await page.keyboard.press('Escape'); await page.locator('.bp-usage-tip.bp-hidden').waitFor({ state: 'attached' });
        const lines = () => page.locator('[data-testid="usage-plot"] svg g[data-line]').count(), all = await lines();
        await page.locator('.bp-usage-row').first().click(); assert.equal(await lines(), all - 1, 'a press hides the line'); await page.locator('.bp-usage-row').first().click(); assert.equal(await lines(), all);
        // the range that is lit is always the one the lines are of, also when its answer never comes
        await page.evaluate(() => { const send = WebSocket.prototype.send; window.__asked = 0; WebSocket.prototype.send = function (m) { if (typeof m === 'string' ? m.includes('accounts.usage') : new TextDecoder().decode(m).includes('accounts.usage')) window.__asked++; return send.call(this, m); }; });
        await id('usage-frame-7d').click(); await page.waitForFunction(() => !document.querySelector('[data-testid="usage-chart"]').classList.contains('waiting')); assert.equal(await id('usage-frame-7d').getAttribute('aria-pressed'), 'true');
        assert.equal(await page.evaluate(() => window.__asked), 1, 'one ask for one press');
        assert.deepEqual(errors, [], 'page errors');
      });
      ws.close(); console.log(JSON.stringify({ ok: true, shots }));
    } finally { if (child.pid && child.exitCode === null) { try { process.kill(-child.pid, 'SIGTERM'); } catch { /* already gone */ } } }
  });
} finally { await fs.rm(temp, { recursive: true, force: true }); }
