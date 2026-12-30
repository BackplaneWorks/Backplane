// The cat lounge in a paired browser, driven headless against the disposable browser hub of rig.mjs on made-up bots (test/e2e/cat_lounge_seed.py).
// Run with BP_TMP=… bun test/web/cat-lounge.mjs <hub test executable> <screenshot directory>, after cargo-q test --bin backplane-hub --no-run in
// native/host. For 1, 6 and 30 bots: the paw is at the very end of Settings, Agents; pressing it opens a room with every bot in it; a pointer going
// to and fro over a cat makes it purr and one that rests does not; Back and Escape return to Settings; and once it is left no frame runs.
// WEB_DIST=<dir>: the page's scripts and style come from this build instead of the one in the executable.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from './rig.mjs';

const [binary, output] = process.argv.slice(2);
assert.ok(binary && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun test/web/cat-lounge.mjs <hub test executable> <screenshot directory>');
await fs.mkdir(output, { recursive: true });
const free = async () => { const s = createServer(); s.listen(0, '127.0.0.1'); await once(s, 'listening'); const p = s.address().port; await new Promise(r => s.close(r)); return p; };
const shots = [];

async function withBots(n) {
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-lounge-'));
  try {
    const home = path.join(temp, 'hub'), seed = path.join(temp, 'events.jsonl'), agents = path.join(temp, 'agents');
    await fs.mkdir(agents); await fs.mkdir(path.join(temp, 'project')); await fs.writeFile(path.join(temp, 'project', 'ecc83-pp.kicad_pro'), '{}');
    await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
    for (const a of ['claude', 'codex', 'grok']) await fs.writeFile(path.join(agents, a), '#!/bin/sh\nexit 1\n', { mode: 0o700 }); // nothing here may start a turn
    execFileSync('python3', [new URL('../e2e/cat_lounge_seed.py', import.meta.url).pathname, seed, String(n)]);
    const nativePort = await free();
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'fixture-mask-lounge', BP_WEB_FIXTURE: temp, BP_WEB_SEED_EVENTS: seed, BP_WEB_SEED_MADE_UP: '1',
        BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port), BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      const child = spawn(binary, ['--ignored', '--exact', '--nocapture', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
      const logs = []; for (const stream of [child.stdout, child.stderr]) stream.on('data', c => logs.push(c));
      try {
        for (let i = 0; !(await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)); ++i) { assert.ok(child.exitCode === null && i < 600, 'the hub did not start: ' + Buffer.concat(logs).toString().slice(-2000)); await Bun.sleep(50); }
        const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + (await fs.readFile(path.join(home, 'token'), 'utf8')).trim() } });
        const replies = new Map(); let next = 0;
        ws.onmessage = e => { if (typeof e.data !== 'string') return; const f = JSON.parse(e.data); if (f.t === 'reply') replies.get(f.id)?.(f); };
        await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(Error('native fixture connection failed')); });
        const rpc = (m, p) => new Promise((resolve, reject) => { const id = ++next; const t = setTimeout(() => reject(Error(m + ' timed out')), 15000); replies.set(id, f => { clearTimeout(t); replies.delete(id); f.ok ? resolve(f.result) : reject(Error(m + ': ' + JSON.stringify(f.error))); }); ws.send(JSON.stringify({ id, m, p })); });
        await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
        await withBrowser(tls, async (context, origin) => {
          const page = await context.newPage(), errors = []; page.on('pageerror', e => errors.push(String(e)));
          if (process.env.WEB_DIST) for (const [name, type] of [['app.js', 'application/javascript'], ['cat-lounge.js', 'application/javascript'], ['style.css', 'text/css']])
            await page.route(u => new URL(u).pathname.replace(/\/~[0-9a-f]+(?=\/)/, '') === '/assets/' + name, async r => r.fulfill({ body: await fs.readFile(path.join(process.env.WEB_DIST, 'assets', name)), contentType: type }));
          // frames asked for by anything on the page, to see that a closed lounge asks for none
          await page.addInitScript(() => { const raf = window.requestAnimationFrame.bind(window); window.__frames = 0; window.requestAnimationFrame = f => { window.__frames++; return raf(f); }; });
          const id = x => page.getByTestId(x), shot = async name => { await page.screenshot({ path: path.join(output, name + '.png') }); shots.push(name); };
          await page.setViewportSize({ width: 1440, height: 900 }); await page.goto(origin);
          await id('pair-name').fill('Laptop browser'); await id('pair-request-btn').click(); await id('pair-code').waitFor();
          await rpc('devices.page.act', (await rpc('devices.page', {})).rows.flatMap(r => r.buttons || []).find(b => b.action === 'device-web-approve'));
          await id('sidebar-list').waitFor();
          for (const theme of n === 6 ? ['dark', 'light'] : ['dark']) {
            await page.evaluate(t => localStorage.setItem('bp.theme.pref', t), theme); await page.reload();
            await id('settings-btn').first().click(); await id('settings-nav-agents').first().click();
            const paw = id('cat-paw'); await paw.waitFor(); await page.waitForTimeout(700); await paw.scrollIntoViewIfNeeded();
            assert.ok(await page.evaluate(() => { const p = document.querySelector('[data-testid="cat-paw"]'); return !p.nextElementSibling && p.parentElement.classList.contains('bp-settings-pane') && Number(getComputedStyle(p).opacity) < 0.4; }), 'the paw is the last thing on the page, and faint');
            if (n === 6) { await page.mouse.move(700, 300); await page.waitForTimeout(300); await shot('web-settings-paw-' + theme); await paw.hover(); await page.waitForTimeout(350); await shot('web-settings-paw-hover-' + theme); }
            await paw.click(); await id('cat-lounge').waitFor(); await page.waitForTimeout(900);
            assert.equal(await page.locator('.bp-cat-lounge-name').count(), n, 'every bot is in the room');
            const tag = async i => (await page.locator('.bp-cat-lounge-name').nth(i).evaluate(e => { const [x, y] = e.style.transform.match(/-?[\d.]+/g).map(Number), b = e.parentElement.getBoundingClientRect(); return [b.left + x, b.top + y]; })); // (in a crowd a name is hidden until its cat is touched, but it has its place)
            const [x, y] = await tag(0), says = page.locator('.bp-cat-lounge-says'), rub = async (cx, cy, steps) => { for (let i = 0; i < steps; i++) { await page.mouse.move(cx + Math.sin(i * 0.45) * 26, cy - 34 + Math.sin(i * 0.2) * 5); await page.waitForTimeout(14); } };
            await page.mouse.move(x, y - 34); await page.waitForTimeout(700);
            assert.equal(await id('cat-lounge-pets').innerText(), '', 'a pointer at rest pets nothing');
            await rub(x, y, 150);
            const first = await page.locator('.bp-cat-lounge-name').first().innerText();
            assert.match(await says.innerText(), /purring/); assert.ok((await says.innerText()).startsWith(first), await says.innerText());
            assert.ok(Number.parseInt(await id('cat-lounge-pets').innerText(), 10) > 2, await id('cat-lounge-pets').innerText());
            await shot(`web-lounge-${n}-${theme}`);
            if (n > 1) { const [a, b] = await tag(1); await page.mouse.click(a, b - 30); await rub(a, b, 60); await shot(`web-lounge-${n}-second-${theme}`); }
            // out by Escape or Back: Settings is still open, and nothing animates
            if (theme === 'dark') await page.keyboard.press('Escape'); else await id('cat-lounge-back').click();
            await id('cat-lounge').waitFor({ state: 'detached' }); assert.ok(await paw.isVisible(), 'back at the end of Settings');
            await page.waitForTimeout(300); const before = await page.evaluate(() => window.__frames); await page.waitForTimeout(500);
            assert.ok(await page.evaluate(() => window.__frames) - before <= 2, 'no frame runs once it is left');
            if (n === 6) { await page.setViewportSize({ width: 411, height: 800 }); await paw.click(); await page.waitForTimeout(600); await shot('web-lounge-narrow-' + theme); await page.keyboard.press('Escape'); await page.setViewportSize({ width: 1440, height: 900 }); }
          }
          if (n === 1) { // the app in Spanish in an English browser: the room, a chunk with words of its own, is in the app's language and leaves the page's alone
            await page.evaluate(() => localStorage.setItem('bp.locale', 'es')); await page.reload();
            await id('settings-btn').first().click(); await id('settings-nav-agents').first().click(); await id('cat-paw').click(); await id('cat-lounge').waitFor();
            assert.equal(await page.locator('.bp-cat-lounge-head strong').innerText(), 'Salón de gatos'); assert.equal(await page.evaluate(() => document.documentElement.lang), 'es');
          }
          assert.deepEqual(errors, [], 'page errors');
        });
        ws.close();
      } finally { if (child.pid && child.exitCode === null) { try { process.kill(-child.pid, 'SIGTERM'); } catch { /* already gone */ } } }
    });
  } finally { await fs.rm(temp, { recursive: true, force: true }); }
}
await Promise.all([6, 1, 30].map(withBots)); // each on a hub and a browser of its own
console.log(JSON.stringify({ ok: true, shots }));
