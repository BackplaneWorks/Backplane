// Headless screenshots of the web client's sandbox screens, from a real hub with real sandboxes: Settings, Agents, Sandbox; a thread
// with its shield; the shield's popover with a refusal the kernel made and the press that allows the folder; and the failure states.
//   BP_TMP=<scratch> bun scripts/sandbox-shots.mjs <hub test executable> <backplane-hub> <output directory> [enforced|blocked|degraded|off]
// The hub is test/web's disposable one (net::listener::webingress::isolated_browser_hub, behind the rig's TLS proxy; build its executable with
// `scripts/cargo-q test --bin backplane-hub --no-run` in native/host). <backplane-hub> is the real hub program: the sandbox's launcher
// (`--sandbox-exec`, set as BACKPLANE_SANDBOX_HELPER). The agent is test/agents/standin-sandbox.sh, never a model: it really writes in
// its workspace and really tries to write outside, so the refusal in the pictures is the system's own.
//   enforced (default): Workspace on this machine's mechanism; a refused write, Allow, the write then succeeding; Settings; a refused folder.
//   degraded: Workspace with no Bubblewrap: Landlock alone keeps the files, and the shield says what is missing.   off: the profile Off.
//   blocked: the hub is pointed at a bwrap that is not there (BACKPLANE_BWRAP), as on a machine without Bubblewrap, with Strict and the
//            network off. Landlock alone cannot close UDP, so Strict refuses to start: the thread, the shield and Settings say so.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from '../test/web/rig.mjs';
import { installVoiceStandin } from '../test/web/voice.mjs';

async function main(binary, helper, output, mode = 'enforced') {
  assert.ok(binary && helper && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun scripts/sandbox-shots.mjs <hub test executable> <backplane-hub> <output directory> [enforced|blocked|degraded|off]');
  assert.ok(['enforced', 'blocked', 'degraded', 'off'].includes(mode));
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'sbx-shots-'));
  const agents = path.join(temp, 'agents'), home = path.join(temp, 'hub'), project = path.join(temp, 'project'), other = path.join(temp, 'sensor-node');
  const probe = createServer(); probe.listen(0, '127.0.0.1'); await once(probe, 'listening');
  const nativePort = probe.address().port; await new Promise(resolve => probe.close(resolve));
  for (const d of [agents, project, other, path.join(temp, 'tmp'), path.join(temp, 'Documents', 'notes'), path.join(temp, '.ssh'), output]) await fs.mkdir(d, { recursive: true });
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));   // the fixture's pairing clock
  await fs.copyFile(new URL('../test/agents/standin-sandbox.sh', import.meta.url), path.join(agents, 'codex'));
  await fs.chmod(path.join(agents, 'codex'), 0o700);
  for (const n of ['claude', 'grok', 'muse']) await fs.writeFile(path.join(agents, n), '#!/bin/sh\nexit 1\n', { mode: 0o700 });
  const at = Math.floor(Date.now() / 1000) - 30;
  const events = [
    { $: 'ProjectCreated', id: 'p1', title: 'Amp board', root: project, at },
    { $: 'ProjectCreated', id: 'p2', title: 'Sensor node', root: other, at },
    { $: 'ThreadCreated', id: 't1', project: 'p1', title: 'Bias check notes', env: 'local', branch: '', worktree: '', provider: 'codex', model: '', at },
    ...(mode === 'blocked' ? [{ $: 'SettingSet', key: 'sandbox.profile', value: 'strict', at }, { $: 'SettingSet', key: 'sandbox.net', value: 'off', at }] : []),
    ...(mode === 'off' ? [{ $: 'SettingSet', key: 'sandbox.profile', value: 'off', at }] : []),
  ];
  const seed = path.join(temp, 'events.jsonl');
  await fs.writeFile(seed, events.map(e => JSON.stringify(e)).join('\n') + '\n');
  const steps = [], pageErrors = [];
  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { BACKPLANE_VOICE_BIN: await installVoiceStandin(temp), PATH: process.env.PATH, HOME: temp, TMPDIR: path.join(temp, 'tmp'), BP_TMP: path.join(temp, 'tmp'),
        BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'fixture-mask-shots', BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9', BP_WEB_SEED_EVENTS: seed, BACKPLANE_SANDBOX_HELPER: path.resolve(helper), BACKPLANE_NAME: 'workbench' };
      if (mode === 'blocked' || mode === 'degraded') env.BACKPLANE_BWRAP = path.join(temp, 'no-bwrap-here');
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
      const logs = []; for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => logs.push(chunk));
      const exited = once(child, 'exit');
      try {
        for (let i = 0; ; ++i) {
          if (await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)) break;
          if (child.exitCode !== null || i >= 400) throw Error('fixture hub failed to start:\n' + Buffer.concat(logs).toString().slice(-2000));
          await Bun.sleep(50);
        }
        const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
        const replies = new Map(); let next = 0;
        ws.onmessage = event => { if (typeof event.data !== 'string') return; const frame = JSON.parse(event.data); if (frame.t === 'reply') replies.get(frame.id)?.(frame); };
        await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(Error('native fixture connection failed')); });
        const rpc = (method, params) => new Promise((resolve, reject) => {
          const id = ++next;
          const timer = setTimeout(() => { replies.delete(id); reject(Error(method + ' timed out')); }, 20000);
          replies.set(id, frame => { clearTimeout(timer); replies.delete(id); frame.ok ? resolve(frame.result ?? frame) : reject(Error(method + ': ' + JSON.stringify(frame.error))); });
          ws.send(JSON.stringify({ id, m: method, p: params }));
        });
        const until = async (what, f, ms = 30000) => { for (const end = Date.now() + ms; ; await Bun.sleep(250)) { const v = await f(); if (v) return v; if (Date.now() > end) throw Error('never: ' + what); } };
        try {
          // what the hub itself says of this machine, kept beside the pictures
          const first = await rpc('sandbox.page', {});
          await fs.writeFile(path.join(output, mode + '-hub-status.json'), JSON.stringify({ status: first.status, findings: first.findings, machine: first.machine }, null, 1));
          if (mode === 'enforced') {
            assert.ok((first.findings ?? []).some(f => f.state === 'ok'), 'this machine has no sandbox mechanism: ' + JSON.stringify(first.findings));
            await rpc('sandbox.page.act', { action: 'setting', value: 'sandbox.profile=workspace' });
          }
          await withBrowser(tls, async (context, origin) => {
            await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
            const page = await context.newPage();
            page.on('pageerror', e => pageErrors.push(String(e).split('\n')[0]));
            const id = t => page.getByTestId(t);
            await page.setViewportSize({ width: 1440, height: 900 });
            await page.goto(origin);
            await id('pair-card').waitFor();
            await id('pair-name').fill('Sandbox shots');
            await id('pair-request-btn').click();
            await id('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.buttons?.some(b => b.action === 'device-web-approve'));
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await id('sidebar-list').waitFor();
            const openThread = async () => {
              const r = id('thread-row-t1');
              if (!await r.isVisible().catch(() => false)) await id('section-toggle-quiet').click({ timeout: 3000 }).catch(() => {});
              await r.click({ timeout: 3000 }).catch(() => {});
              await id('composer-input').waitFor();
            };
            const shot = async (name, f) => {
              try { if (f) await f(); await page.waitForTimeout(500); await page.screenshot({ path: path.join(output, `${mode}-${name}.png`) }); steps.push({ shot: `${mode}-${name}`, ok: true }); }
              catch (e) { const why = String(e).split('\n')[0].slice(0, 300); steps.push({ shot: `${mode}-${name}`, ok: false, why }); console.error('skip', name, why); }
            };
            const settings = async () => {
              await id('settings-btn').click({ timeout: 3000 }); await id('settings-modal').waitFor({ timeout: 3000 });
              await id('settings-nav-agents').click({ timeout: 3000 });
              await id('settings-sandbox').locator('.bp-settings-row').first().waitFor({ timeout: 15000 });
              await id('settings-sandbox').evaluate(e => e.previousElementSibling?.scrollIntoView({ block: 'start' }));
            };
            const closeSettings = async () => { for (let i = 0; i < 3 && await id('settings-modal').isVisible().catch(() => false); i++) { await page.keyboard.press('Escape'); await page.waitForTimeout(200); } };
            await openThread();
            // the person's message, typed and sent as a person does; the stand-in agent's turn then runs in the sandbox (or is refused)
            const say = async text => { await id('composer-input').fill(text); await id('composer-send').click(); };
            await say('Keep notes of the bias check in ~/Documents/notes.');
            if (mode === 'enforced') await until('a refusal noted', async () => ((await rpc('sandbox.thread', { thread: 't1' })).denials ?? []).length > 0).catch(e => console.error(String(e)));
            else await page.waitForTimeout(4000);
            await id('sandbox-badge').waitFor({ timeout: 15000 });
            await shot('thread-badge');
            await shot('badge-popover', async () => { await id('sandbox-badge').click(); await id('sandbox-popover').waitFor(); });
            if (mode === 'enforced') {
              // one press allows the folder for this project; the next start of the agent has it, and its write goes through
              await shot('badge-after-allow', async () => {
                await id('sandbox-popover').getByTestId('sandbox-act-sandbox-allow').first().click({ timeout: 3000 });
                await page.waitForTimeout(1200);
              });
              await page.keyboard.press('Escape');
              await say('Try the notes again.');
              await until('the second turn', async () => (await fs.stat(path.join(temp, 'Documents', 'notes', 'agent-notes.txt')).then(() => true, () => false)), 30000).catch(e => console.error(String(e)));
              await shot('thread-after-allow', async () => { await page.waitForTimeout(3000); });
              await shot('badge-popover-after-allow', async () => { await id('sandbox-badge').click(); await id('sandbox-popover').waitFor(); });
              await page.keyboard.press('Escape');
            }
            await shot('settings-sandbox', settings);
            try {
              await id('settings-sandbox').screenshot({ path: path.join(output, `${mode}-settings-sandbox-section.png`) });
              steps.push({ shot: `${mode}-settings-sandbox-section`, ok: true });
            } catch (e) { steps.push({ shot: `${mode}-settings-sandbox-section`, ok: false, why: String(e).split('\n')[0] }); }
            if (mode === 'enforced') {
              // a folder of keys is refused by the hub, with the reason, and nothing is stored
              await shot('settings-refused-folder', async () => {
                await id('sandbox-field-sbxrw').fill('~/.ssh');
                await id('sandbox-field-sbxrw').press('Enter');
                await id('sandbox-error').waitFor({ timeout: 5000 });
                await id('sandbox-error').scrollIntoViewIfNeeded();
              });
              await shot('settings-folder-added', async () => {
                await id('sandbox-field-sbxrw').fill('~/Documents/notes');
                await id('sandbox-field-sbxrw').press('Enter');
                await id('settings-sandbox').getByTestId('sandbox-row-path').first().waitFor({ timeout: 5000 });
                await id('sandbox-field-sbxrw').scrollIntoViewIfNeeded();
              });
              // a project with a profile of its own, beside one that follows the hub's
              await shot('settings-project-own-profile', async () => {
                const rowOf = t => id('settings-sandbox').locator('[data-testid="sandbox-row-project"]').filter({ hasText: t });
                await rowOf('Sensor node').getByRole('button', { name: 'Strict' }).click({ timeout: 3000 });
                await page.waitForTimeout(800);
                await rowOf('Sensor node').scrollIntoViewIfNeeded();
              });
              await id('settings-sandbox').screenshot({ path: path.join(output, `${mode}-settings-sandbox-section-after.png`) }).catch(() => {});
            }
            await closeSettings();
            // a phone's width: the shield keeps its shape and tint, its words give way; the popover fits the screen
            await page.setViewportSize({ width: 411, height: 914 });
            await page.waitForTimeout(600);
            await shot('narrow-thread-badge');
            await shot('narrow-badge-popover', async () => { await id('sandbox-badge').click(); await id('sandbox-popover').waitFor(); });
            const ids = await page.evaluate(() => [...new Set([...document.querySelectorAll('[data-testid]')].map(e => e.dataset.testid))].filter(t => t.includes('sandbox')).sort());
            const last = await rpc('sandbox.thread', { thread: 't1' });
            await fs.writeFile(path.join(output, mode + '-steps.json'), JSON.stringify({ steps, errors: pageErrors, testids: ids, thread: last }, null, 1));
          });
        } finally { ws.close(); }
      } finally {
        if (child.pid && child.exitCode === null) process.kill(-child.pid, 'SIGTERM');
        await exited;
      }
    });
  } finally { await fs.rm(temp, { recursive: true, force: true }); }
  const failed = steps.filter(s => !s.ok).length;
  if (pageErrors.length) { console.error('sandbox-shots: FAILED, the page threw: ' + [...new Set(pageErrors)].join('; ')); process.exitCode = 1; }
  if (failed) process.exitCode = 1;
  console.log(`sandbox-shots (${mode}): ${steps.length - failed} shots in ${output}, ${failed} not reached`);
}

if (import.meta.main) await main(...process.argv.slice(2));
