// The web client's named links, a picture that is still being made, and an agent's link_open, driven headless against the disposable
// browser hub of rig.mjs. Run with bun test/web/links.mjs <hub test executable> <screenshot directory>, after
// cargo-q test --bin backplane-hub --no-run in native/host. Stand-in agents only.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from './rig.mjs';

const HERE = 't1700000100-1', NOTES = 't1700000101-2', SOCKET = 't1700000102-3', GONE = 't1700000000-9', FAR = 'pabc123def4567890~t1700000000-2';

async function main(binary, output) {
  const fs = await import('node:fs/promises');
  const path = await import('node:path');
  const { spawn } = await import('node:child_process');
  const { once } = await import('node:events');
  const { createServer } = await import('node:net');
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun);
  const temp = await fs.mkdtemp(path.join(await fs.realpath(process.env.BP_TMP), 'web-links-'));
  const home = path.join(temp, 'hub'), agents = path.join(temp, 'agents'), project = path.join(temp, 'project');
  await fs.mkdir(agents);
  await fs.mkdir(path.join(project, 'out'), { recursive: true });
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now())); // the fixture hub's pairing clock (rig.mjs)
  await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
  const standin = new URL('../tools/claude_standin.ts', import.meta.url).pathname;
  const picture = path.join(project, 'out', 'board.png');
  const at = Math.floor(Date.now() / 1000);
  const thread = (id, project, title, n) => ({ $: 'ThreadCreated', id, project, title, env: 'local', branch: '', worktree: '', provider: 'claude', model: '', at: at + n });
  const seed = path.join(temp, 'seed.jsonl');
  await fs.writeFile(seed, [
    { $: 'ProjectCreated', id: 'p1', title: 'Backplane', root: project, at },
    { $: 'ProjectCreated', id: 'p2', title: 'Engine Board', root: project, at },
    thread(SOCKET, 'p2', 'Move the tube socket', 1), thread(NOTES, 'p1', 'Release notes', 2), thread(HERE, 'p1', 'Unified links', 3),
    { $: 'MessagePosted', thread: HERE, msg: 'm1', role: 'user', text: `What is the state of ${SOCKET}?`, at: at + 4 },
    { $: 'MessagePosted', thread: HERE, msg: 'm2', role: 'assistant', at: at + 5, text: `Work is in two threads:

- ${SOCKET} moved the socket.
- [the notes](backplane://thread/${NOTES}) are written, and \`${NOTES}\` in code.
- A deleted one: ${GONE}, and one elsewhere: ${FAR}.
- The project: backplane://project/p2

Web: https://example.com/docs, mail: person@example.com

![pending: the board from above](${picture})` },
  ].map(e => JSON.stringify(e)).join('\n') + '\n');

  const native = createServer();
  native.listen(0, '127.0.0.1');
  await once(native, 'listening');
  const nativePort = native.address().port;
  await new Promise(resolve => native.close(resolve));
  assert.ok(nativePort >= 3799);

  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'fixture-mask-links',
        BP_STANDIN_MODE: 'stream', BP_STREAM_N: '2', BP_STREAM_MS: '50', BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BP_WEB_SEED_EVENTS: seed, BP_WEB_SEED_MADE_UP: '1', BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port), BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
      const logs = [];
      for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => logs.push(chunk));
      const exited = once(child, 'exit');
      try {
        for (let i = 0; ; ++i) {
          if (await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)) break;
          assert.ok(child.exitCode === null && i < 400, 'fixture failed to start: ' + Buffer.concat(logs).toString().slice(-2000));
          await Bun.sleep(50);
        }
        const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
        const replies = new Map();
        let next = 0;
        ws.onmessage = event => {
          if (typeof event.data !== 'string') return;
          const frame = JSON.parse(event.data);
          if (frame.t === 'reply') replies.get(frame.id)?.(frame);
        };
        await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(Error('native fixture connection failed')); });
        const rpc = async (method, params) => {
          const id = ++next;
          try {
            const frame = await new Promise((resolve, reject) => {
              const timer = setTimeout(() => reject(Error(method + ' timed out')), 10000);
              replies.set(id, frame => { clearTimeout(timer); resolve(frame); });
              ws.send(JSON.stringify({ id, m: method, p: params }));
            });
            assert.equal(frame.ok, true, method + ' failed: ' + JSON.stringify(frame.error));
            return frame.result;
          } finally { replies.delete(id); }
        };
        try {
          await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          await withBrowser(tls, async (context, origin) => {
            const page = await context.newPage();
            const errors = [];
            page.on('pageerror', e => errors.push(String(e)));
            const testId = id => page.getByTestId(id);
            const shot = name => page.screenshot({ path: path.join(output, name + '.png') });
            await page.emulateMedia({ colorScheme: 'dark' });
            await page.setViewportSize({ width: 1280, height: 860 });
            await page.goto(origin);
            await testId('pair-card').waitFor();
            await testId('pair-name').fill('Links browser');
            await testId('pair-request-btn').click();
            await testId('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.label === 'Links browser' && r.buttons?.some(b => b.action === 'device-web-approve'));
            assert.ok(row, 'no approval row');
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await testId('composer-input').waitFor();
            const timeline = testId('timeline');
            await timeline.waitFor();
            await page.goto(origin + '/#thread=' + HERE).catch(() => {});
            const main = page.locator('.bp-link-pill', { hasText: 'Engine Board · Move the tube socket' });
            if (await main.count() === 0) await page.getByText('Unified links', { exact: true }).first().click();
            await main.first().waitFor();

            // 1. every reference by its name, no id on the page
            // (the sigil is an element of its own)
            const pills = (await page.locator('.bp-link-pill').allInnerTexts()).map(p => p.replace(/^%\s+/, '%').trim());
            for (const want of ['%Engine Board · Move the tube socket', '%Backplane · the notes', '%Backplane · Release notes', '%Engine Board', 'Unknown thread', 'Thread on another machine'])
              assert.ok(pills.includes(want), `a pill says "${want}": ${JSON.stringify(pills)}`);
            const text = await timeline.innerText();
            assert.doesNotMatch(text, /t17\d{8}-\d+|backplane:\/\//, 'no raw id or address is drawn');

            for (const href of ['https://example.com/docs', 'mailto:person@example.com']) assert.equal(await timeline.locator(`a[href="${href}"]`).count(), 1, href);

            // 2. a picture not made yet waits calmly, then loads by itself
            await page.getByText('Rendering image…').waitFor();
            await shot('links-1-pending');
            assert.doesNotMatch(await timeline.innerText(), /could not load/i);
            await fs.copyFile(new URL('../mobile/pic.png', import.meta.url).pathname, picture);
            await page.waitForFunction(() => [...document.querySelectorAll('[data-testid=timeline] img')].some(i => i.naturalWidth > 40 && i.clientWidth > 40), null, { timeout: 45000 });
            assert.equal(await page.getByText('Rendering image…').count(), 0);
            await shot('links-2-ready');

            // 3. an agent opens a link in this window: the page moves to the other thread
            const ask = async call => {
              await testId('composer-input').click();
              await page.keyboard.insertText('mcpcall:' + JSON.stringify(call));
              await page.keyboard.press('Enter');
            };
            await ask({ name: 'link_open', arguments: { url: 'javascript:alert(1)' } });
            await page.getByText('Only web, mail, Backplane and file links open').first().waitFor({ timeout: 20000 });
            assert.ok(await page.locator('.bp-link-pill').count() > 3, 'a refused address moves nothing');
            await ask({ name: 'link_open', arguments: { url: SOCKET } });
            await page.waitForFunction(() => /Move the tube socket/.test(document.title + (document.querySelector('header, .bp-topbar, [data-testid=thread-title]')?.textContent ?? ''))
              && !document.querySelector('[data-testid=timeline]')?.textContent.includes('Work is in two threads'), null, { timeout: 20000 });
            await shot('links-3-opened');
            assert.deepEqual(errors, [], 'page errors: ' + errors.join('\n'));
            console.log('web links: ok', JSON.stringify(pills));
          });
        } catch (e) {
          await fs.writeFile(path.join(output, 'hub.log'), Buffer.concat(logs));
          throw e;
        } finally { ws.close(); }
      } finally {
        if (child.pid && child.exitCode === null) { try { process.kill(-child.pid, 'SIGTERM'); } catch { /* already gone */ } }
        await exited;
      }
    });
  } finally { await fs.rm(temp, { recursive: true, force: true }); }
}

if (import.meta.main) await main(...process.argv.slice(2));
