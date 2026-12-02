// Delete message on the web client (web/src/message-delete.ts, chat.ts), driven headless against the disposable browser hub of rig.mjs.
// Run with bun test/web/delete.mjs <hub test executable> <screenshot directory>, after cargo test --bin backplane-hub --no-run in
// native/host. An agent's message and the person's own: the row's Delete asks in place (Delete / Cancel), Delete takes it out of the
// hub's log, and a delete made on another client (the native one) takes it off the open page without a reload.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from './rig.mjs';

async function main(binary, output) {
  const fs = await import('node:fs/promises');
  const path = await import('node:path');
  const { spawn } = await import('node:child_process');
  const { once } = await import('node:events');
  const { createServer } = await import('node:net');
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun);
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-delete-'));
  const home = path.join(temp, 'hub');
  const agents = path.join(temp, 'agents');
  const project = path.join(temp, 'project');
  await fs.mkdir(agents);
  await fs.mkdir(project, { recursive: true });
  await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now())); // the fixture hub's pairing clock (rig.mjs)
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  const standin = new URL('../tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });

  const native = createServer();
  native.listen(0, '127.0.0.1');
  await once(native, 'listening');
  const nativePort = native.address().port;
  await new Promise(resolve => native.close(resolve));
  assert.ok(nativePort >= 3799);

  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file',
        BP_WEB_MASK_FIXTURE: 'fixture-mask-delete', BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], {
        env, stdio: ['ignore', 'pipe', 'pipe'], detached: true,
      });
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
            await page.setViewportSize({ width: 1280, height: 860 });
            await page.goto(origin);
            await testId('pair-card').waitFor();
            const name = 'Delete browser';
            await testId('pair-name').fill(name);
            await testId('pair-request-btn').click();
            await testId('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.label === name && r.buttons?.some(b => b.action === 'device-web-approve'));
            assert.ok(row, 'no approval row');
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await testId('composer-input').waitFor();
            await testId('sidebar-list').waitFor();
            if (await testId('thread-row-t1').count() === 0) await testId('section-toggle-quiet').click();
            await testId('thread-row-t1').click();
            await testId('timeline').waitFor();

            // 1. an agent's logged message offers Delete on its row; the first press asks in place, Cancel leaves it
            const id = 'history-40';
            const msg = page.getByText('History entry 40', { exact: true });
            await msg.waitFor();
            await msg.hover();
            await testId('entry-delete-' + id).click();
            await testId('entry-delete-ask-' + id).waitFor();
            await shot('delete-1-ask');
            const ask = await testId('entry-delete-ask-' + id).locator('button').allInnerTexts();
            assert.deepEqual(ask, ['Delete', 'Cancel'], 'the confirmation: ' + ask.join(', '));
            await testId('entry-delete-ask-' + id).getByText('Cancel', { exact: true }).click();
            await testId('entry-delete-ask-' + id).waitFor({ state: 'detached' });
            await msg.waitFor();

            // 2. Delete: gone here, gone from the hub's log (another client reading the thread no longer gets it)
            await msg.hover();
            await testId('entry-delete-' + id).click();
            await testId('entry-delete-ask-' + id).getByText('Delete', { exact: true }).click();
            await msg.waitFor({ state: 'detached', timeout: 10000 });
            const ids = async () => (await rpc('thread.entries', { thread: 't1', limit: 100 })).entries.map(e => e.id);
            assert.ok(!(await ids()).includes(id), 'the hub still lists the deleted message');
            assert.ok((await ids()).includes('history-41'), 'its neighbours stay');

            // 3. a delete made on another client (the native one here) takes the message off this page without a reload
            const other = page.getByText('History entry 42', { exact: true });
            await other.waitFor();
            await rpc('message.delete', { thread: 't1', id: 'history-42' });
            await other.waitFor({ state: 'detached', timeout: 10000 });
            await page.getByText('History entry 43', { exact: true }).waitFor();
            await shot('delete-2-gone');

            // 4. the person's own message deletes the same way
            await testId('composer-input').fill('mode:plain a word to delete');
            await testId('composer-send').click();
            const mine = page.getByText('mode:plain a word to delete', { exact: true });
            await mine.waitFor();
            let mineId = '';
            for (let i = 0; i < 100 && !mineId; ++i) {
              const l = (await rpc('thread.entries', { thread: 't1', limit: 100 })).entries;
              const e = l.find(e => e.kind === 'user' && e.text === 'mode:plain a word to delete');
              const working = (await rpc('threads.list', {})).threads?.find(t => t.id === 't1')?.state === 'working';
              if (e && !working) mineId = e.id; else await Bun.sleep(200);
            }
            assert.ok(mineId, 'the sent message is logged and its turn has ended');
            await mine.hover();
            await testId('entry-delete-' + mineId).click();
            await testId('entry-delete-ask-' + mineId).getByText('Delete', { exact: true }).click();
            await mine.waitFor({ state: 'detached', timeout: 10000 });
            assert.ok(!(await ids()).includes(mineId));

            assert.deepEqual(errors, [], 'page errors: ' + errors.join('\n'));
            console.log('web delete: ok');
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
