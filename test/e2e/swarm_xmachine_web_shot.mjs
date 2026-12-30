// The web client on a swarm's board, in headless Chrome, saved as a PNG: the picture half of test/e2e/swarm_xmachine_two_hub.py.
//   bun test/e2e/swarm_xmachine_web_shot.mjs HUB_URL TOKEN SWARM_NAME OUT.png [add | done]
// The client is this tree's built bundle (web/dist), served from a loopback port whose /ws goes on to the hub with the token (the way
// the web client's rigs do it: a hub serves the bundle only behind its browser ingress). The swarm is opened from the sidebar
// by its name and the window is saved. With `add`, Add member is pressed first, so the picker's machine choices are in the picture; with
// `done` the board stays open until the synthesis is on it (a swarm that ends leaves the sidebar, so its last picture is taken from a
// page opened before). The board's text as the page shows it is printed, so a log says what the picture holds. If the board never opens,
// the page as it was is saved next to OUT as *.fail.png.
import path from 'node:path';
import { createServer } from 'node:net';
import { once } from 'node:events';
import { createRequire } from 'node:module';
const repo = path.resolve(import.meta.dir, '../..');
const require = createRequire(path.join(repo, 'tools/browser/package.json'));
const { chromium } = require('playwright-core');
const [hub, token, name, out, mode = ''] = process.argv.slice(2);
if (!hub || !token || !name || !out) { console.error('usage: swarm_xmachine_web_shot.mjs HUB_URL TOKEN SWARM_NAME OUT.png [add | done]'); process.exit(2); }
const dist = path.join(repo, 'web/dist');
const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'application/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png', '.woff2': 'font/woff2', '.json': 'application/json' };
const freePort = async () => { const s = createServer(); s.listen(0, '127.0.0.1'); await once(s, 'listening'); const p = s.address().port; await new Promise((r) => s.close(r)); return p; };
const wsHub = hub.replace(/^http/, 'ws');
const clients = new Set();
const room = process.env.SWARM_ROOM || '';
const server = Bun.serve({
  hostname: '127.0.0.1', port: await freePort(),
  async fetch(req, srv) {
    const u = new URL(req.url);
    if (u.pathname === '/ws') return srv.upgrade(req, { data: { search: u.search } }) ? undefined : new Response('upgrade failed', { status: 400 });
    const rel = u.pathname === '/' ? 'index.html' : u.pathname.replace(/^\/+/, '');
    const full = path.join(dist, rel);
    if (!full.startsWith(dist + path.sep)) return new Response('not found', { status: 404 });
    const file = Bun.file(full);
    return (await file.exists()) ? new Response(file, { headers: { 'Content-Type': MIME[path.extname(rel)] || 'application/octet-stream' } }) : new Response('not found', { status: 404 });
  },
  websocket: {
    open(client) {
      clients.add(client);
      const up = new WebSocket(`${wsHub}/ws${client.data.search || '?data=1&enc=json'}`, { headers: { Authorization: `Bearer ${token}` } });
      up.binaryType = 'arraybuffer'; client.data.up = up; client.data.q = [];
      up.onopen = () => { while (client.data.q.length) up.send(client.data.q.shift()); };
      up.onmessage = (ev) => { try { client.send(ev.data); } catch {} };
      up.onclose = up.onerror = () => { try { client.close(); } catch {} };
    },
    message(client, msg) { const up = client.data.up; if (up && up.readyState === WebSocket.OPEN) up.send(msg); else client.data.q?.push(msg); },
    close(client) { clients.delete(client); try { client.data.up?.close(); } catch {} },
  },
});
const env = { ...process.env }; delete env.DISPLAY; delete env.WAYLAND_DISPLAY;
const browser = await chromium.launch({ channel: 'chrome', headless: true, env, args: ['--no-sandbox', '--disable-gpu', '--no-proxy-server'] });
let rc = 0; let page;
try {
  page = await (await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: 'dark' })).newPage();
  const errors = []; page.on('pageerror', (e) => errors.push(String(e)));
  // notifications are granted and kept, so one can be pressed below
  await page.addInitScript(() => { window.__notes = []; window.Notification = class { static permission = 'granted'; static requestPermission() { return Promise.resolve('granted'); }
    constructor(title, o) { this.title = title; this.o = o; window.__notes.push(this); } close() {} }; });
  await page.goto(`http://127.0.0.1:${server.port}/`);
  await page.getByTestId('sidebar-list').waitFor({ timeout: 20000 });
  await page.waitForTimeout(1500);
  const list = page.getByTestId('sidebar-list');
  // A live swarm has a row in the sidebar (under its project while that is open); one with none (it ended, its project is folded) is opened the way a press on its notification opens it:
  // the hub's notify frame for the room comes down the socket and the notification it raises is pressed.
  const row = list.getByText(name, { exact: true }).first();
  let via = 'sidebar';
  try { await row.waitFor({ timeout: room ? 4000 : 20000 }); await row.click(); }
  catch (e) {
    if (!room) throw e;
    via = 'notification';
    for (const c of clients) c.send(JSON.stringify({ t: 'notify', room, title: name, body: 'board', key: 'shot-' + room }));
    await page.waitForFunction(() => window.__notes.length > 0, null, { timeout: 10000 });
    await page.evaluate(() => { const n = window.__notes.at(-1); n.onclick(new Event('click')); });
  }
  await page.locator('[data-testid="swarm-view"]:not(.bp-hidden)').waitFor({ timeout: 20000 });
  await page.waitForTimeout(3000);
  if (mode === 'add') { await page.locator('[data-testid="swarm-add-open"]').click(); await page.waitForTimeout(500); }
  if (mode === 'done') { await page.locator('[data-testid="swarm-synthesis"]').first().waitFor({ timeout: 120000 }); await page.waitForTimeout(2500); }
  await page.screenshot({ path: out });
  const text = async (sel) => (await page.locator(sel).allInnerTexts()).map((t) => t.replace(/\s+/g, ' ').trim()).filter(Boolean);
  console.log(JSON.stringify({ via, sync: await text('[data-testid="swarm-sync"]'), members: await text('.bp-swarm-chip'), badges: await text('[data-testid="swarm-machine-badge"]'),
    claims: await text('[data-testid="swarm-claim-line"]'), pending: await text('.bp-swarm-post-pending'), add: await text('.bp-swarm-pick'), errors }));
} catch (e) {
  console.error(String(e)); rc = 1;
  try { await page.screenshot({ path: out.replace(/\.png$/, '.fail.png') }); console.error('page text: ' + (await page.locator('body').innerText()).replace(/\s+/g, ' ').slice(0, 1500)); } catch {}
} finally { await browser.close(); server.stop(true); }
process.exit(rc);
