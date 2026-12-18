#!/usr/bin/env bun
// Headless Web UI screenshots of the dense 40-project sidebar workload (same seed as gpui-sidebar-dense.seed.py).
// Usage:
//   BP_TMP=<scratch> bun test/web/sidebar-dense-shots.mjs <hub-bin> <web-dist-dir> <seed-py> <out-dir> <prefix>
// Env: SIDEBAR_WAIT=1 (write sidebar.wait.<key> lifecycle marks for AFTER shots)
//      SIDEBAR_WAIT_PIPE=1 (write "<on>|<since>|<until>" pipe format instead of JSON)
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { createRequire } from 'node:module';

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.woff2': 'font/woff2',
  '.json': 'application/json',
};

async function freePort() {
  const srv = createServer();
  srv.listen(0, '127.0.0.1');
  await once(srv, 'listening');
  const p = srv.address().port;
  await new Promise(r => srv.close(r));
  return p;
}

async function main() {
  const [hubBin, webDist, seedPy, outDir, prefix = 'before'] = process.argv.slice(2);
  assert.ok(hubBin && webDist && seedPy && outDir && process.env.BP_TMP,
    'usage: BP_TMP=... bun test/web/sidebar-dense-shots.mjs <hub-bin> <web-dist> <seed-py> <out-dir> [prefix]');

  const repo = path.resolve(import.meta.dir, '../..');
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-sidebar-'));
  const home = path.join(temp, 'hub');
  const agents = path.join(temp, 'agents');
  await fs.mkdir(home, { recursive: true });
  await fs.mkdir(agents, { recursive: true });
  await fs.mkdir(outDir, { recursive: true });

  // Run the exact gpui-sidebar-dense.seed.py to produce events.jsonl + dense.json
  const pyDriver = `
import os, sys, time, json, shutil, socket
REPO = ${JSON.stringify(repo)}
HOME = ${JSON.stringify(home)}
now = int(time.time())
seed = []
def P(*parts): return os.path.join(HOME, *parts)
exec(open(${JSON.stringify(seedPy)}).read())
host = socket.gethostname().split('.')[0].lower() or 'here'
for e in seed:
    if e.get('$') == 'SettingSet':
        k = str(e.get('key', ''))
        if '.here/' in k:
            e['key'] = k.replace('.here/', f'.{host}/')
with open(os.path.join(HOME, 'events.jsonl'), 'w') as f:
    for e in seed:
        f.write(json.dumps(e) + '\\n')
`;
  execFileSync('python3', ['-c', pyDriver], { env: { ...process.env, SIDEBAR_THEME: 'dark' }, stdio: 'inherit' });
  const dense = JSON.parse(await fs.readFile(path.join(home, 'dense.json'), 'utf8'));

  // Stand-in claude that streams slowly so running threads stay live during screenshot capture
  const standin = path.join(repo, 'test/tools/claude_standin.ts');
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });

  const hubPort = await freePort();
  const hubEnv = {
    ...process.env,
    HOME: temp,
    TMPDIR: temp,
    BP_TMP: temp,
    BACKPLANE_AGENTS: agents,
    BP_WEB_STANDIN: standin,
    BP_STREAM_N: '60',
    BP_STREAM_MS: '500',
    BACKPLANE_NO_UPDATE: '1',
    BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9',
  };
  if (process.env.EDITOR_SHOTS === '1') {
    hubEnv.BACKPLANE_GPUI_LOCAL = path.join(temp, '.config', 'backplane-gpui', 'local-settings.json');
    const stub = path.join(temp, 'editors');
    await fs.mkdir(stub);
    await fs.writeFile(path.join(stub, 'zed'), '#!/bin/sh\nprintf "%s\\n" "$@" > "$HOME/arguments"\n', {mode:0o700});
    hubEnv.PATH = stub + ':' + hubEnv.PATH;
  }
  delete hubEnv.DISPLAY;
  delete hubEnv.WAYLAND_DISPLAY;

  const hub = spawn(hubBin, ['--home', home, '--port', String(hubPort), '--no-tailscale', '--foreground'], {
    env: hubEnv,
    stdio: ['ignore', 'pipe', 'pipe'],
    detached: true,
  });
  const logs = [];
  for (const s of [hub.stdout, hub.stderr]) s.on('data', c => logs.push(c));

  let server;
  let browser;
  try {
    // Wait for hub token + listener
    let token = '';
    for (let i = 0; i < 200; i++) {
      try {
        token = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        if (token) {
          const r = await fetch(`http://127.0.0.1:${hubPort}/hello`).catch(() => null);
          if (r && r.ok) break;
        }
      } catch {}
      if (hub.exitCode !== null) throw Error('hub exited early:\n' + Buffer.concat(logs).toString().slice(-2000));
      await Bun.sleep(50);
    }
    assert.ok(token, 'hub did not write token');

    // Open a control WS to start live turns on dense.running threads
    const ctrl = new WebSocket(`ws://127.0.0.1:${hubPort}/ws?data=1&enc=json`, {
      headers: { Authorization: `Bearer ${token}` },
    });
    const pending = new Map();
    let seq = 0;
    ctrl.onmessage = ev => {
      if (typeof ev.data !== 'string') return;
      const f = JSON.parse(ev.data);
      if (f.t === 'reply') pending.get(f.id)?.(f);
    };
    await new Promise((res, rej) => { ctrl.onopen = res; ctrl.onerror = rej; });
    const rpc = (m, p) => new Promise((res, rej) => {
      const id = ++seq;
      const t = setTimeout(() => { pending.delete(id); rej(Error(`${m} timeout`)); }, 5000);
      pending.set(id, f => { clearTimeout(t); pending.delete(id); f.ok ? res(f.result) : rej(Error(JSON.stringify(f.error))); });
      ctrl.send(JSON.stringify({ id, m, p }));
    });

    // Kick off live turns on the 3 main running threads (same as gpui-sidebar-dense)
    for (const tid of (dense.running || []).slice(0, 3)) {
      await rpc('thread.send', { id: tid, text: 'mode:stream Working on the fix' }).catch(() => {});
    }
    await Bun.sleep(600);

    // Local HTTP + WS proxy serving web/dist and forwarding /ws with Bearer token
    const webPort = await freePort();
    server = Bun.serve({
      hostname: '127.0.0.1',
      port: webPort,
      async fetch(req, srv) {
        const u = new URL(req.url);
        if (u.pathname === '/ws') {
          if (srv.upgrade(req, { data: { search: u.search } })) return;
          return new Response('upgrade failed', { status: 400 });
        }
        let rel = u.pathname === '/' ? 'index.html' : u.pathname.replace(/^\/+/, '');
        const full = path.join(webDist, rel);
        const file = Bun.file(full);
        if (await file.exists()) {
          const ext = path.extname(rel);
          return new Response(file, { headers: { 'Content-Type': MIME[ext] || 'application/octet-stream' } });
        }
        return new Response('not found', { status: 404 });
      },
      websocket: {
        open(client) {
          const up = new WebSocket(`ws://127.0.0.1:${hubPort}/ws${client.data.search || '?data=1&enc=json'}`, {
            headers: { Authorization: `Bearer ${token}` },
          });
          up.binaryType = 'arraybuffer';
          const q = [];
          client.data.up = up;
          client.data.q = q;
          up.onopen = () => { while (q.length) up.send(q.shift()); };
          up.onmessage = ev => { try { client.send(ev.data); } catch {} };
          up.onclose = () => { try { client.close(); } catch {} };
          up.onerror = () => { try { client.close(); } catch {} };
        },
        message(client, msg) {
          const up = client.data.up;
          if (up && up.readyState === WebSocket.OPEN) up.send(msg);
          else client.data.q?.push(msg);
        },
        close(client) {
          try { client.data.up?.close(); } catch {}
        },
      },
    });

    const require = createRequire(path.join(repo, 'tools/browser/package.json'));
    const { chromium } = require('playwright-core');
    const bEnv = { ...process.env };
    delete bEnv.DISPLAY;
    delete bEnv.WAYLAND_DISPLAY;
    browser = await chromium.launch({ ...(process.env.CHROME ? { executablePath: process.env.CHROME } : { channel: 'chrome' }), headless: true, env: bEnv });
    const context = await browser.newContext();
    const page = await context.newPage();
    const pageErrors = [];
    page.on('pageerror', e => pageErrors.push(String(e)));

    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`http://127.0.0.1:${webPort}/`);
    await page.getByTestId('sidebar-list').waitFor({ timeout: 15000 });
    await page.waitForSelector('.bp-side-section', { timeout: 15000 });
    await Bun.sleep(600);

    if (process.env.EDITOR_SHOTS === '1') {
      try {
        const { captureEditor } = await import('./editor-shots.mjs');
        await captureEditor(page, outDir, async () => {
          await fs.writeFile(hubEnv.BACKPLANE_GPUI_LOCAL, JSON.stringify({editor:"zed"}));
        });
        assert.match(await fs.readFile(path.join(temp, 'arguments'), 'utf8'), /capture\.rs:2:1\n$/);
        assert.deepEqual(pageErrors, []);
      } finally {
        ctrl.close();
        await page.screenshot({ path: path.join(outDir, 'last.png') });
      }
      return;
    }
    const setTheme = async (t) => {
      await page.evaluate(th => {
        document.documentElement.classList.toggle('light', th === 'light');
        try { localStorage.setItem('bp.theme', th); localStorage.setItem('bp.theme.pref', th); } catch {}
      }, t);
      await Bun.sleep(200);
    };

    // 1440x900 desktop: dark + light first (while sidebar is open)
    await page.setViewportSize({ width: 1440, height: 900 });
    for (const theme of ['dark', 'light']) {
      await setTheme(theme);
      await page.evaluate(() => { const el = document.querySelector('[data-testid="sidebar-list"]'); if (el) el.scrollTop = 0; });
      await Bun.sleep(150);
      await page.screenshot({ path: path.join(outDir, `${prefix}-web-${theme}-1440.png`) });
      const box = await page.evaluate(() => {
        const el = document.querySelector('[data-testid="sidebar-list"]')?.closest('aside') || document.querySelector('aside') || document.querySelector('[data-testid="sidebar-list"]');
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0 ? { x: Math.max(0, r.x), y: Math.max(0, r.y), width: Math.min(r.width, 1440), height: Math.min(r.height, 900) } : null;
      });
      if (box) {
        await page.screenshot({ path: path.join(outDir, `${prefix}-web-${theme}-sidebar-p1.png`), clip: box });
        await page.evaluate(() => { const el = document.querySelector('[data-testid="sidebar-list"]'); if (el) el.scrollTop = 760; });
        await Bun.sleep(150);
        await page.screenshot({ path: path.join(outDir, `${prefix}-web-${theme}-sidebar-p2.png`), clip: box });
        await page.evaluate(() => { const el = document.querySelector('[data-testid="sidebar-list"]'); if (el) el.scrollTop = 1480; });
        await Bun.sleep(150);
        await page.screenshot({ path: path.join(outDir, `${prefix}-web-${theme}-sidebar-p3.png`), clip: box });
        await page.evaluate(() => { const el = document.querySelector('[data-testid="sidebar-list"]'); if (el) el.scrollTop = 0; });
      }
    }

    // Optional G4 proof shots (dark 1440px): All projects open (showing age), Settle N -> Quiet Undo N, Waiting on menu, Cmd+K palette
    if (process.env.SIDEBAR_PROOF) {
      await setTheme('dark');
      await page.setViewportSize({ width: 1440, height: 900 });
      const box = await page.evaluate(() => {
        const el = document.querySelector('[data-testid="sidebar-list"]')?.closest('aside') || document.querySelector('aside');
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return { x: Math.max(0, r.x), y: Math.max(0, r.y), width: Math.min(r.width, 1440), height: Math.min(r.height, 900) };
      });
      if (box) {
        // 1. Open All projects -> show age on rows
        const allTog = page.getByTestId('section-toggle-all');
        if (await allTog.count()) {
          await allTog.scrollIntoViewIfNeeded().catch(() => {});
          await allTog.click().catch(() => {});
          await Bun.sleep(350);
          await page.evaluate(() => { const el = document.querySelector('[data-testid="sidebar-list"]'); if (el) el.scrollTop = el.scrollHeight; });
          await Bun.sleep(200);
          await page.screenshot({ path: path.join(outDir, `${prefix}-web-proof-all-open.png`), clip: box });
        }
        // 2. Right-click a project row -> show Waiting on menu
        const firstProj = page.locator('.bp-proj-head').first();
        if (await firstProj.count()) {
          await firstProj.scrollIntoViewIfNeeded().catch(() => {});
          await firstProj.click({ button: 'right' }).catch(() => {});
          await Bun.sleep(200);
          await page.screenshot({ path: path.join(outDir, `${prefix}-web-proof-wait-menu.png`), clip: box });
          await page.keyboard.press('Escape').catch(() => {});
          await Bun.sleep(100);
        }
        // 3. Click Settle N on All projects -> show Quiet Undo N
        const settleAct = page.getByTestId('section-head-act-all');
        if (await settleAct.count()) {
          await settleAct.scrollIntoViewIfNeeded().catch(() => {});
          await settleAct.click().catch(() => {});
          await Bun.sleep(450);
          await page.evaluate(() => { const el = document.querySelector('[data-testid="sidebar-list"]'); if (el) el.scrollTop = el.scrollHeight; });
          await Bun.sleep(200);
          await page.screenshot({ path: path.join(outDir, `${prefix}-web-proof-settle-undo.png`), clip: box });
        }
      }
      // 4. Open Cmd+K palette -> type "Waiting" to prove lifecycle commands
      await page.keyboard.press('Control+k').catch(() => {});
      await Bun.sleep(200);
      await page.keyboard.type('Waiting').catch(() => {});
      await Bun.sleep(200);
      await page.screenshot({ path: path.join(outDir, `${prefix}-web-proof-palette.png`) });
      await page.keyboard.press('Escape').catch(() => {});
    }

    // 411x914 mobile viewport: open sidebar drawer, dark + light
    await page.setViewportSize({ width: 411, height: 914 });
    await Bun.sleep(250);
    const menuBtn = page.locator('[data-testid="mobile-menu-btn"], .bp-menu-btn, button[aria-label*="sidebar" i], button[aria-label*="menu" i]').first();
    if (await menuBtn.isVisible().catch(() => false)) {
      await menuBtn.click().catch(() => {});
      await Bun.sleep(250);
    }
    for (const theme of ['dark', 'light']) {
      await setTheme(theme);
      await page.screenshot({ path: path.join(outDir, `${prefix}-web-${theme}-411.png`) });
    }

    ctrl.close();
    if (pageErrors.length) {
      console.error('PAGE ERRORS:', pageErrors);
    }
    console.log('OK:', outDir, prefix);
  } finally {
    if (browser) await browser.close().catch(() => {});
    if (server) server.stop(true);
    try { process.kill(-hub.pid, 'SIGTERM'); } catch {}
    await fs.rm(temp, { recursive: true, force: true }).catch(() => {});
  }
}

main().catch(err => { console.error(err); process.exit(1); });
