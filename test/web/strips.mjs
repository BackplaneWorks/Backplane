// The web client's Background work strip and queue strip (web/src/work-strip.ts, queue-strip.ts), driven headless against the disposable
// browser hub of rig.mjs. Run with bun test/web/strips.mjs <hub test executable> <screenshot directory>, after
// cargo test --bin backplane-hub --no-run in native/host. Stand-in agents only: a turn that streams for a while with two background
// subagents. The strip over the composer lists them with the hub's Stop. The queue strip is drawn from a queue put into the hub's
// `thread.queue` answers (the stand-in takes every message at once, so the hub's own queue stays empty): its rows and buttons, Edit back
// into the composer, Remove, and the page's presses as the hub is sent them.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from './rig.mjs';

async function main(binary, output) {
  const fs = await import('node:fs/promises');
  const path = await import('node:path');
  const { spawn } = await import('node:child_process');
  const { once } = await import('node:events');
  const { createServer } = await import('node:net');
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun);
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-strips-'));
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
        BP_WEB_MASK_FIXTURE: 'fixture-mask-strips', BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9',
        // a turn that streams a while: 150 pieces, 200 ms apart
        BP_STREAM_N: '150', BP_STREAM_MS: '200', BP_AGENT_STEP_MS: '1500' };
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
            // the page's `thread.queue` answers can be replaced (window.bpQueue), and its `queue.act` presses are kept (window.bpActs) and applied
            // to that stand-in queue. The page asks for plain frames here (no &z=deflate), so they can be read
            await context.addInitScript(() => {
              const Native = window.WebSocket;
              window.bpActs = []; window.bpQueue = null;
              window.WebSocket = class extends Native {
                constructor(url, protocols) { super(String(url).replace('&z=deflate', ''), protocols); this.asked = new Map(); }
                send(data) {
                  try { const f = JSON.parse(data); if (f.m === 'thread.queue' || f.m === 'queue.act') this.asked.set(f.id, f); } catch { /* binary */ }
                  return super.send(data);
                }
                addEventListener(type, fn, opts) {
                  if (type !== 'message') return super.addEventListener(type, fn, opts);
                  return super.addEventListener(type, ev => {
                    let f = null;
                    if (typeof ev.data === 'string') { try { f = JSON.parse(ev.data); } catch { /* not JSON */ } }
                    const asked = f && f.t === 'reply' ? this.asked.get(f.id) : null;
                    if (!asked || !window.bpQueue) { fn.call(this, ev); return; }
                    this.asked.delete(f.id);
                    if (asked.m === 'thread.queue') { f.ok = true; delete f.error; f.result = { rows: window.bpQueue, more: '' }; }
                    else {
                      window.bpActs.push(asked.p);
                      const [msg, rest] = String(asked.p.value).split('\u001f');
                      if (asked.p.action === 'q-edit' || asked.p.action === 'q-remove') window.bpQueue = window.bpQueue.filter(r => r.msg !== msg);
                      f.ok = true; delete f.error; f.result = asked.p.action === 'q-edit' ? { text: rest ?? '' } : {};
                    }
                    fn.call(this, new MessageEvent('message', { data: JSON.stringify(f) }));
                  }, opts);
                }
              };
            });
            const page = await context.newPage();
            const errors = [];
            page.on('pageerror', e => errors.push(String(e)));
            const testId = id => page.getByTestId(id);
            const shot = name => page.screenshot({ path: path.join(output, name + '.png') });
            await page.setViewportSize({ width: 1280, height: 860 });
            await page.goto(origin);
            await testId('pair-card').waitFor();
            const name = 'Strips browser';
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

            // 1. nothing at work, nothing waiting: no strip
            assert.equal(await testId('work-strip').isVisible(), false, 'no background work yet');
            assert.equal(await testId('queue-strip').isVisible(), false, 'nothing queued yet');

            // 2. a turn with two background subagents, started from the browser: the strip lists them, with the hub's Stop
            await testId('composer-input').fill('mode:stream survey agents:2 agentsteps:2 subwork:60000');
            await testId('composer-send').click();
            await testId('work-strip').waitFor({ timeout: 20000 });
            await page.waitForFunction(() => document.querySelectorAll('[data-testid="work-row"]').length >= 2, null, { timeout: 20000 });
            const head = await testId('work-head').innerText();
            assert.match(head, /BACKGROUND WORK · 2 AT WORK/i, 'the head: ' + head);
            assert.ok(await testId('work-act-task-stop').count() >= 1, 'a working row offers Stop');
            await shot('strips-1-work');

            // 3. what waits for the agent. The stand-in takes a message the moment it is sent, so the hub's queue is put into its `thread.queue`
            // answers on their way to the page (a drawing and wiring check: the rows and what each button does are the hub's own tests,
            // session/composer.rs), and what the page sends for a press is read back
            const b = (label, action, value) => ({ label, action, value });
            await page.evaluate(rows => { window.bpQueue = rows; }, [
              { msg: 'm7', tag: 'Queued', text: 'Also check the J3 footprint', buttons: [b('Steer', 'q-steer', 'm7'), b('Edit', 'q-edit', 'm7\u001fAlso check the J3 footprint'), b('Remove', 'q-remove', 'm7')] },
              { msg: 'm8', tag: 'Queued', text: 'Then export the Gerbers for the fab and attach the drill file', buttons: [b('Steer', 'q-steer', 'm8'), b('Edit', 'q-edit', 'm8\u001fThen export the Gerbers'), b('Up', 'q-up', 'm8\u001f0'), b('Remove', 'q-remove', 'm8')] },
            ]);
            // a `queue` push is what tells the page to ask again; a message of the person's does too
            await rpc('message.send', { thread: 't1', text: 'A word from the desktop' });
            await page.waitForFunction(() => document.querySelectorAll('[data-testid="queue-row"]').length === 2, null, { timeout: 15000 });
            const queued = await testId('queue-row').first().innerText();
            assert.match(queued, /Queued/i, 'the row: ' + queued);
            assert.match(queued, /Also check the J3 footprint/);
            assert.deepEqual(await testId('queue-row').nth(1).locator('button').allInnerTexts(), ['Steer', 'Edit', 'Up', 'Remove']);
            await shot('strips-2-queue');
            for (const [width, height] of [[820, 1180], [390, 844]]) { await page.setViewportSize({ width, height }); await shot('strips-2-queue-' + width); }
            await page.setViewportSize({ width: 1280, height: 860 });

            // 4. Edit: the hub is asked with the row's own action and value, and its text goes into the composer after what is being typed
            await testId('composer-input').fill('and the mounting holes');
            await testId('queue-row').first().getByTestId('queue-act-q-edit').click();
            await page.waitForFunction(() => document.querySelectorAll('[data-testid="queue-row"]').length === 1, null, { timeout: 10000 });
            assert.equal(await testId('composer-input').inputValue(), 'and the mounting holes\n\nAlso check the J3 footprint');
            assert.deepEqual(await page.evaluate(() => window.bpActs.at(-1)), { thread: 't1', action: 'q-edit', value: 'm7\u001fAlso check the J3 footprint' });
            await testId('composer-input').fill('');

            // 5. Remove: asked, and the strip goes once nothing waits
            await testId('queue-act-q-remove').click();
            await testId('queue-strip').waitFor({ state: 'hidden', timeout: 10000 });
            assert.deepEqual(await page.evaluate(() => window.bpActs.at(-1)), { thread: 't1', action: 'q-remove', value: 'm8' });

            // 6. the hub itself answers a browser's `thread.queue` and refuses nothing of `queue.act` (data/webpolicy.rs)
            await page.evaluate(() => { window.bpQueue = null; });
            const direct = await page.evaluate(() => new Promise((resolve, reject) => {
              const socket = new WebSocket('/ws?data=1&enc=json'); const out = {};
              const timer = setTimeout(() => { socket.close(); reject(Error('browser RPC timeout')); }, 5000);
              socket.addEventListener('open', () => { socket.send(JSON.stringify({ id: 1, m: 'thread.queue', p: { thread: 't1' } })); socket.send(JSON.stringify({ id: 2, m: 'queue.act', p: { thread: 't1', action: 'q-resume', value: '' } })); });
              socket.addEventListener('message', ev => { if (typeof ev.data !== 'string') return; const f = JSON.parse(ev.data); if (f.t !== 'reply') return;
                out[f.id] = f.ok ? f.result : { error: f.error }; if (out[1] && out[2]) { clearTimeout(timer); socket.close(); resolve(out); } });
            }));
            assert.deepEqual(direct[1], { rows: [], more: '' }, 'thread.queue for a browser');
            assert.notEqual(direct[2].error, 'not allowed for browser', 'queue.act is a browser\'s to call');

            // 7. Stop on a subagent's row: the hub is asked (work.act task-stop), and the head counts one fewer at work
            await testId('work-act-task-stop').first().click();
            await page.waitForFunction(() => /1 AT WORK/i.test(document.querySelector('[data-testid="work-head"]')?.textContent ?? ''), null, { timeout: 20000 });
            await shot('strips-3-one-stopped');

            // 8. the head folds and unfolds the rows
            await testId('work-head').click();
            assert.equal(await testId('work-row').count(), 0, 'folded');
            await testId('work-head').click();
            assert.ok(await testId('work-row').count() >= 2, 'unfolded');

            // 9. a subagent's row opens its own view: its head, what it was asked, its steps as they come; Close goes back to the thread
            await testId('work-sub').first().click();
            await testId('sub-view').waitFor();
            await page.waitForFunction(() => /Subagent [0-9]/.test(document.querySelector('[data-testid="sub-title"]')?.textContent ?? ''), null, { timeout: 10000 });
            await testId('sub-entry-asked').first().waitFor({ timeout: 10000 });
            await testId('sub-entry-tool').first().waitFor({ timeout: 20000 });
            // Stop is offered in the view exactly while the subagent works (the other one was stopped above, or has ended by itself)
            const live = /working/i.test(await testId('sub-state').innerText());
            assert.equal(await testId('sub-act').count(), live ? 1 : 0, 'Stop in the view goes with a subagent at work');
            await shot('strips-4-sub-view');
            await page.setViewportSize({ width: 390, height: 844 }); await shot('strips-4-sub-view-390'); await page.setViewportSize({ width: 1280, height: 860 });
            await testId('sub-close').click();
            await testId('sub-view').waitFor({ state: 'hidden' });
            await testId('composer-input').waitFor();

            assert.deepEqual(errors, [], 'page errors: ' + errors.join('\n'));
            console.log('web strips: ok');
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
