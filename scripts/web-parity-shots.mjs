// Headless screenshots of the web UI for the desktop-parity design pass: every main screen, light and dark, at 1440, 820 and 411 px.
//   BP_TMP=<scratch> BACKPLANE_KICAD_CLI=<kicad-cli> bun scripts/web-parity-shots.mjs <hub test executable> <output directory> [only]
// The hub is test/web's disposable one (net::listener::webingress::isolated_browser_hub, behind the rig's TLS proxy); build its executable with
// `scripts/cargo-q test --bin backplane-hub --no-run` in native/host. Chrome runs headless with DISPLAY and WAYLAND_DISPLAY removed.
// A step that fails is named in steps.json (and on stderr) and the run goes on, so one missing control never hides the other screens.
// `only`: a comma list of step names to keep (the chat is always seeded).
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from '../test/web/rig.mjs';
import { installVoiceStandin } from '../test/web/voice.mjs';

const SIZES = [[1440, 900], [820, 1180], [411, 914]];
const THEMES = ['dark', 'light'];
const MARKDOWN = [
  'mode:stream tools:3 todos:4/2 Parity',
].join(' ');

async function fixture(temp) {
  const project = path.join(temp, 'project');
  const models = new URL('../test/files/fixtures/', import.meta.url);
  await fs.mkdir(path.join(project, 'mech'), { recursive: true });
  for (const extension of ['kicad_pcb', 'kicad_sch', 'kicad_prl']) {
    const name = 'ecc83-pp.' + extension;
    await fs.copyFile(new URL('plot/' + name, models), path.join(project, name));
  }
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  await fs.copyFile(new URL('mesh/bracket.step', models), path.join(project, 'mech', 'bracket.step'));
  await fs.writeFile(path.join(project, 'README.md'), '# Fixture\n\nA `push-pull` amplifier with `ECC83` valves.\n\n```sh\nmake gerbers\n```\n');
  return project;
}

async function main(binary, output, only) {
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun scripts/web-parity-shots.mjs <hub test executable> <output directory>');
  const keep = only ? new Set(only.split(',')) : null;
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-shots-'));
  const agents = path.join(temp, 'agents');
  const clock = path.join(temp, 'registry-clock');
  await fs.writeFile(clock, String(Date.now()));
  const home = path.join(temp, 'hub');
  const probe = createServer();
  probe.listen(0, '127.0.0.1');
  await once(probe, 'listening');
  const nativePort = probe.address().port;
  await new Promise(resolve => probe.close(resolve));
  await fixture(temp);
  await fs.mkdir(agents);
  await fs.mkdir(output, { recursive: true });
  const standin = new URL('../test/tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
  const steps = [];
  const pageErrors = [];   // an uncaught error in the page fails the run: a control that throws looks fine in a still picture
  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { BACKPLANE_VOICE_BIN: await installVoiceStandin(temp), PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp,
        BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'fixture-mask-shots', BP_STREAM_N: '3', BP_STREAM_MS: '100', BP_WEB_STANDIN: standin,
        BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      if (process.env.BACKPLANE_KICAD_CLI) env.BACKPLANE_KICAD_CLI = process.env.BACKPLANE_KICAD_CLI;
      if (process.env.BACKPLANE_STEP2GLB) env.BACKPLANE_STEP2GLB = process.env.BACKPLANE_STEP2GLB;
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
      const logs = [];
      for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => logs.push(chunk));
      const exited = once(child, 'exit');
      try {
        for (let i = 0; ; ++i) {
          if (await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)) break;
          if (child.exitCode !== null || i >= 400) throw Error('fixture hub failed to start:\n' + Buffer.concat(logs).toString().slice(-2000));
          await Bun.sleep(50);
        }
        const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        // a native connection to a hub: its socket and a call
        const dial = async (port, credential) => {
          const ws = new WebSocket('ws://127.0.0.1:' + port + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
          const replies = new Map();
          let next = 0;
          ws.onmessage = event => {
            if (typeof event.data !== 'string') return;
            const frame = JSON.parse(event.data);
            if (frame.t === 'reply') replies.get(frame.id)?.(frame);
          };
          await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(Error('native fixture connection failed')); });
          const rpc = (method, params) => new Promise((resolve, reject) => {
            const id = ++next;
            const timer = setTimeout(() => { replies.delete(id); reject(Error(method + ' timed out')); }, 15000);
            replies.set(id, frame => { clearTimeout(timer); replies.delete(id); frame.ok ? resolve(frame.result) : reject(Error(method + ': ' + JSON.stringify(frame.error))); });
            ws.send(JSON.stringify({ id, m: method, p: params }));
          });
          return { ws, rpc };
        };
        const { ws, rpc } = await dial(nativePort, credential);
        // BP_WEB_PAIR_HUB=<backplane-hub>: a second hub ("cloud-vm", temp home, stand-in agents) paired with the fixture's, so Settings, Machines
        // shows a linked machine and its set-up list
        let other = null;
        try {
          if (process.env.BP_WEB_PAIR_HUB) {
          const bHome = path.join(temp, 'hub-b'), bUser = path.join(temp, 'home-b');
          await fs.mkdir(bHome); await fs.mkdir(bUser);
          const bProbe = createServer(); bProbe.listen(0, '127.0.0.1'); await once(bProbe, 'listening');
          const bPort = bProbe.address().port; await new Promise(resolve => bProbe.close(resolve));
          const bChild = spawn(process.env.BP_WEB_PAIR_HUB, ['--home', bHome, '--port', String(bPort), '--host', '127.0.0.1', '--no-tailscale', '--foreground', '--headless'],
            { env: { PATH: process.env.PATH, HOME: bUser, TMPDIR: temp, BP_TMP: temp, BACKPLANE_AGENTS: agents, BP_WEB_STANDIN: standin, BACKPLANE_NO_UPDATE: '1', BACKPLANE_NAME: 'cloud-vm', BACKPLANE_VAULT_KEYRING: 'file' },
              stdio: ['ignore', 'ignore', 'ignore'], detached: true });
          other = { child: bChild, exited: once(bChild, 'exit') };
          for (let i = 0; ; ++i) {
            if (await fs.stat(path.join(bHome, 'token')).then(() => true, () => false)) break;
            if (bChild.exitCode !== null || i >= 400) throw Error('the second hub failed to start');
            await Bun.sleep(50);
          }
          let b = null;
          for (let i = 0; !b; ++i) { try { b = await dial(bPort, (await fs.readFile(path.join(bHome, 'token'), 'utf8')).trim()); } catch (e) { if (i >= 100) throw e; await Bun.sleep(100); } }
          other.ws = b.ws;
          // as a person does it on Settings, Machines: a code made there, entered here, approved there
          const made = await b.rpc('machines.page.act', { action: 'machine-code', value: '', fields: {} });
          const code = made?.code ?? ((await b.rpc('machines.page', {})).rows ?? []).map(r => /^(\S+) · enter it/.exec(r.note ?? '')?.[1]).find(Boolean);
          assert.ok(code, 'the second hub made no code: ' + JSON.stringify(made));
          await rpc('machines.page.act', { action: 'machine-pair', value: '', fields: { maddr: 'http://127.0.0.1:' + bPort, mcode: code } });
          let approve = null;
          for (let i = 0; !approve && i < 150; ++i) {
            approve = ((await b.rpc('machines.page', {})).rows ?? []).flatMap(r => r.buttons ?? []).find(x => x.action === 'machine-approve');
            if (!approve) await Bun.sleep(200);
          }
          assert.ok(approve, 'the second hub saw no pairing request');
          await b.rpc('machines.page.act', { action: 'machine-approve', value: approve.value, fields: {} });
          for (let i = 0; i < 150; ++i) { if (((await rpc('machines.page', {})).rows ?? []).some(r => r.step)) break; await Bun.sleep(200); }
      }
          await withBrowser(tls, async (context, origin) => {
            await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
            const page = await context.newPage();
            const errors = pageErrors;
            page.on('pageerror', e => errors.push(String(e).split('\n')[0]));
            const id = t => page.getByTestId(t);
            await page.setViewportSize({ width: 1440, height: 900 });
            await page.goto(origin);
            await id('pair-card').waitFor();
            await page.screenshot({ path: path.join(output, 'dark-1440-pair.png') });
            await id('pair-name').fill('Parity shots');
            await id('pair-request-btn').click();
            await id('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.buttons?.some(b => b.action === 'device-web-approve'));
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await id('sidebar-list').waitFor();
            // the fixture's one thread is old, so it sits in the folded Quiet section: unfold it, then open it
            const openThread = async () => {
              const row = id('thread-row-t1');
              if (!await row.isVisible().catch(() => false)) await id('section-toggle-quiet').click({ timeout: 3000 }).catch(() => {});
              await row.click({ timeout: 3000 }).catch(() => {});
            };
            await openThread();
            await id('composer-input').waitFor();
            // one real turn: tool calls, a to-do list and streamed text
            await id('composer-input').fill(MARKDOWN);
            await id('composer-send').click();
            await id('timeline').getByText('Parity0 Parity1 Parity2', { exact: true }).waitFor({ timeout: 20000 }).catch(() => {});

            const settle = () => page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
            const esc = async () => { for (let i = 0; i < 3; ++i) { await page.keyboard.press('Escape'); await page.waitForTimeout(80); } };
            const narrow = () => page.viewportSize().width < 700;
            // the rail button toggles, so press it only when no viewer (and so no management strip) is showing
            const openBoard = async () => { if (!await id('mgmt-tab-bom').isVisible().catch(() => false)) await id('rail-board').click({ timeout: 3000 }); };
            // every screen: [name, how to reach it, how to leave it]
            const screens = [
              ['chat', async () => {}],
              ['sidebar', async () => { if (await page.locator('.bp-side-toggle').isVisible().catch(() => false)) await page.locator('.bp-side-toggle').click({ timeout: 1500 }); await page.waitForTimeout(300); },
                async () => { if (await page.locator('.bp-side-toggle').isVisible().catch(() => false) && await id('sidebar-list').isVisible().catch(() => false)) await page.locator('.bp-side-toggle').click({ timeout: 1500 }).catch(() => {}); }],
              ['streamer', async () => { await page.keyboard.press('Control+k'); await id('palette-input').fill('streamer mode'); await page.waitForTimeout(250); await page.keyboard.press('Enter'); await page.waitForTimeout(500); },
                async () => { if (await page.evaluate(() => localStorage.getItem('bp.streamer') === '1')) { await page.keyboard.press('Control+k'); await id('palette-input').fill('streamer mode'); await page.waitForTimeout(250); await page.keyboard.press('Enter'); await page.waitForTimeout(300); } }],
              ['palette', async () => { await page.keyboard.press('Control+k'); await id('command-palette').waitFor({ timeout: 3000 }); await id('palette-input').fill('set'); }],
              ['slash', async () => { await id('composer-input').fill('/'); await id('slash-menu').waitFor({ timeout: 3000 }); }, async () => { await id('composer-input').fill(''); }],
              ['mention', async () => { await id('composer-input').fill('see @'); await page.waitForTimeout(500); }, async () => { await id('composer-input').fill(''); }],
              ['trigger-skill', async () => { await id('composer-input').fill('$'); await page.waitForTimeout(500); }, async () => { await id('composer-input').fill(''); }],
              ['trigger-thread', async () => { await id('composer-input').fill('>'); await page.waitForTimeout(500); }, async () => { await id('composer-input').fill(''); }],
              ['model-picker', async () => { await id('composer-model-chip').click({ timeout: 3000 }); await id('model-picker').waitFor({ timeout: 3000 }); }],
              ['usage', async () => { await id('composer-usage-chip').click({ timeout: 3000 }); await id('usage-popover').waitFor({ timeout: 3000 }); await page.waitForTimeout(300); }],
              ['tool-fold', async () => { await page.locator('.bp-tool-fold-head').last().click({ timeout: 3000 }); await page.locator('[data-testid^="tool-fold-list-"]').last().waitFor({ timeout: 3000 }); },
                async () => { await page.locator('.bp-tool-fold-head').last().click({ timeout: 1500 }).catch(() => {}); }],
              ['thread-menu', async () => { await id('thread-menu-btn').click({ timeout: 3000 }); await id('thread-menu').waitFor({ timeout: 3000 }); }],
              ['project-home', async () => { await id('project-open-p1').click({ timeout: 3000 }); await id('project-home').waitFor({ timeout: 3000 }); },
                openThread],
              ['settings', async () => { await id('settings-btn').click({ timeout: 3000 }); await id('settings-modal').waitFor({ timeout: 3000 }); await page.waitForTimeout(500); }],
              ['settings-search', async () => { await id('settings-btn').click({ timeout: 3000 }); await id('settings-search').fill('time'); await page.waitForTimeout(600); }],
              ...['Appearance', 'Limits', 'AI providers', 'Skills', 'Ring', 'Devices', 'Machines'].map(label => ['settings-' + label.toLowerCase().replace(/\W+/g, '-'), async () => {
                await id('settings-btn').click({ timeout: 3000 }); await id('settings-modal').waitFor({ timeout: 3000 });
                await id('settings-modal').locator('[data-testid^="settings-nav-"]').filter({ hasText: label }).first().click({ timeout: 2500 });
                await page.waitForTimeout(700);
              }]),
              // the end of the Machines page (a paired machine's list is longer than the pane)
              ['settings-machines-end', async () => {
                await id('settings-btn').click({ timeout: 3000 }); await id('settings-modal').waitFor({ timeout: 3000 });
                await id('settings-modal').locator('[data-testid^="settings-nav-"]').filter({ hasText: 'Machines' }).first().click({ timeout: 2500 });
                await id('machines-footnote').scrollIntoViewIfNeeded({ timeout: 2500 }); await page.waitForTimeout(400);
              }],
              ...['board', 'schematic', '3d', 'mech', 'files', 'terminal', 'browser', 'diff'].map(view => ['viewer-' + view, async () => {
                await id('rail-' + view).click({ timeout: 3000 });
                await page.waitForTimeout(view === '3d' || view === 'mech' ? 5000 : 2500);
              }, async () => { await id('viewer-close-btn').click({ timeout: 1500 }).catch(() => {}); }]),
              // the management strip (BOM, Checks, ...) sits under an open viewer
              ['bom', async () => { await openBoard(); await id('mgmt-tab-bom').click({ timeout: 4000 }); await page.waitForTimeout(1800); }],
              ['bom-menu', async () => { await openBoard(); await id('mgmt-tab-bom').click({ timeout: 4000 }); await page.waitForTimeout(1500);
                await page.locator('[data-testid^="mgmt-bom-row-"]').first().click({ button: 'right', timeout: 3000 }); await id('bom-ctx-menu').waitFor({ timeout: 3000 }); }],
              // (the alternatives filter needs the fab's stock, which the fixture hub cannot reach, so it has no screen here)
              ['bom-close', async () => {}, async () => { await id('mgmt-close').click({ timeout: 1500 }).catch(() => {}); await id('viewer-close-btn').click({ timeout: 1500 }).catch(() => {}); }],
              ...['checks', 'life', 'plan', 'fab'].map(tab => ['mgmt-' + tab, async () => { await openBoard(); await id('mgmt-tab-' + tab).click({ timeout: 4000 }); await page.waitForTimeout(1200); },
                async () => { await id('mgmt-close').click({ timeout: 1500 }).catch(() => {}); await id('viewer-close-btn').click({ timeout: 1500 }).catch(() => {}); }]),
            ];
            for (const theme of THEMES) {
              await page.setViewportSize({ width: 1440, height: 900 });   // the narrow layout hides the sidebar the reload waits for
              await page.evaluate(t => localStorage.setItem('bp.theme.pref', t), theme);
              await page.reload();
              await id('sidebar-list').waitFor();
              await openThread();
              await id('timeline').waitFor();
              await page.waitForTimeout(800);
              for (const [width, height] of SIZES) {
                await page.setViewportSize({ width, height });
                // a viewer left open by the size before covers the whole chat on a phone
                await id('mgmt-close').click({ timeout: 500 }).catch(() => {});
                await id('viewer-close-btn').click({ timeout: 500 }).catch(() => {});
                await settle();
                for (const [name, enter, leave] of screens) {
                  if (keep && name !== 'chat' && !keep.has(name)) continue;
                  const shot = `${theme}-${width}-${name}`;
                  try {
                    await enter();
                    await settle();
                    await page.screenshot({ path: path.join(output, shot + '.png') });
                    steps.push({ shot, ok: true });
                  } catch (e) {
                    const why = String(e).split('\n')[0].slice(0, 200);
                    steps.push({ shot, ok: false, why });
                    console.error('skip', shot, why);
                  }
                  try { if (leave) await leave(); } catch { /* the next screen starts from Escape */ }
                  await esc();
                }
              }
            }
            // last, because the turn then waits on the person: a question card (ask_user), in both themes at the widest and narrowest size
            if (!keep || keep.has('ask')) {
              try {
                await page.setViewportSize({ width: 1440, height: 900 });
                await id('composer-input').fill('mode:stream ask: Connector');
                await id('composer-send').click();
                await page.locator('[data-testid^="ask-"]').first().waitFor({ timeout: 20000 });
                for (const theme of THEMES) {
                  await page.evaluate(t => localStorage.setItem('bp.theme.pref', t), theme);
                  await page.setViewportSize({ width: 1440, height: 900 });
                  await page.reload();
                  await id('sidebar-list').waitFor();
                  await openThread();
                  await page.locator('[data-testid^="ask-"]').first().waitFor({ timeout: 10000 });
                  for (const [width, height] of [SIZES[0], SIZES[2]]) {
                    await page.setViewportSize({ width, height });
                    await settle();
                    await page.screenshot({ path: path.join(output, `${theme}-${width}-ask.png`) });
                    steps.push({ shot: `${theme}-${width}-ask`, ok: true });
                  }
                }
              } catch (e) {
                steps.push({ shot: 'ask', ok: false, why: String(e).split('\n')[0].slice(0, 200) });
                console.error('skip ask', String(e).split('\n')[0]);
              }
            }
            // what there is to press, for whoever adds a screen: every data-testid on the main page
            const ids = await page.evaluate(() => [...new Set([...document.querySelectorAll('[data-testid]')].map(e => e.dataset.testid))].sort());
            await fs.writeFile(path.join(output, 'steps.json'), JSON.stringify({ steps, errors, testids: ids }, null, 1));
          });
        } finally {
          ws.close(); other?.ws?.close();
          if (other?.child.pid && other.child.exitCode === null) { process.kill(-other.child.pid, 'SIGTERM'); await other.exited; }
        }
      } finally {
        if (child.pid && child.exitCode === null) process.kill(-child.pid, 'SIGTERM');
        await exited;
      }
    });
  } finally { await fs.rm(temp, { recursive: true, force: true }); }
  const failed = steps.filter(s => !s.ok).length;
  if (pageErrors.length) { console.error('web-parity-shots: FAILED, the page threw: ' + [...new Set(pageErrors)].join('; ')); process.exitCode = 1; }
  console.log(`web-parity-shots: ${steps.length - failed} shots in ${output}, ${failed} screens not reached (steps.json)`);
}

if (import.meta.main) await main(...process.argv.slice(2));
