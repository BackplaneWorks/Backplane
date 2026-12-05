// What a browser shows of "whether the bot may run builds and tools on a paired machine" (net/machinespage.rs `tools_row`), as pictures and
// words read back from the page: headless Chrome against the disposable browser hub of test/web/rig.mjs ("hub-a", where Bub lives), with a
// second real hub ("hub-b") paired with it. A browser is refused `machines.page`, `machines.page.act` and `prompt.second_machine.act`
// (native/host/src/data/webpolicy.rs); this driver changes nothing of that and presses nothing in the page but Settings and its Machines page.
//   BP_TMP=<scratch> bun test/e2e/presence/web-tools.mjs <hub test executable> <backplane-hub> <output directory>
// The hub test executable: `scripts/cargo-q test --bin backplane-hub --no-run` in native/host (rig.mjs's fixture). Stand-in agents only.
// In English and Japanese, 1440 wide:
//   web-tools-<lang>-hint.png            the second-machine prompt in the sidebar while it is open: its words, its hint, and no button
//   web-tools-<lang>-machines.png        Settings > Machines meanwhile: the read-only mirror
//   web-tools-<lang>-machines-allowed.png, -machines-stopped.png   the same page after the desktop's socket answered Allow, then Stop allowing
// web-tools.json: every text read back, what hub A's own Machines page said each time, and whether the page had anything to press.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from '../../web/rig.mjs';
import { installVoiceStandin } from '../../web/voice.mjs';

const LANGS = ['en', 'ja'];
const freePort = async () => { const s = createServer(); s.listen(0, '127.0.0.1'); await once(s, 'listening'); const p = s.address().port; await new Promise(r => s.close(r)); return p; };

async function main(binary, hubBin, output) {
  assert.ok(binary && hubBin && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun test/e2e/presence/web-tools.mjs <hub test executable> <backplane-hub> <output directory>');
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-tools-'));
  const agents = path.join(temp, 'agents'), home = path.join(temp, 'hub'), project = path.join(temp, 'project');
  await fs.mkdir(agents); await fs.mkdir(project); await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  // a `claude` that is signed in only where its HOME has a file `signed` (the move's check asks), and answers a turn through the stand-in agent
  const standin = new URL('../../tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nif [ "$1" = auth ]; then if [ -f "$HOME/signed" ]; then echo \'{"loggedIn":true,"email":"standin@example.com"}\'; exit 0; fi; echo \'{"loggedIn":false}\'; exit 1; fi\n'
    + 'export BP_STANDIN_MODE=stream BP_STREAM_N=1 BP_STREAM_MS=20 BP_STANDIN_SUMMARY=1\nexec bun ' + standin + ' "$@"\n', { mode: 0o700 });
  await fs.writeFile(path.join(temp, 'signed'), '');
  const nativePort = await freePort();
  const shots = [], pageErrors = [], checks = [];
  const check = (name, ok, detail = '') => { checks.push({ name, ok: !!ok, detail: ok ? '' : detail }); console.log((ok ? 'pass  ' : 'FAIL  ') + name + (ok || !detail ? '' : '  ' + detail)); };
  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { BACKPLANE_VOICE_BIN: await installVoiceStandin(temp), PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file',
        BP_WEB_MASK_FIXTURE: 'fixture-mask-tools', BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_NAME: 'hub-a', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
      const logs = []; for (const s of [child.stdout, child.stderr]) s.on('data', c => logs.push(c));
      const exited = once(child, 'exit');
      let other = null, ws = null;
      try {
        for (let i = 0; ; ++i) {
          if (await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)) break;
          if (child.exitCode !== null || i >= 400) throw Error('fixture hub failed to start:\n' + Buffer.concat(logs).toString().slice(-2000));
          await Bun.sleep(50);
        }
        const dial = async (port, credential) => {
          const sock = new WebSocket('ws://127.0.0.1:' + port + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
          const replies = new Map(); let next = 0;
          sock.onmessage = e => { if (typeof e.data !== 'string') return; const f = JSON.parse(e.data); if (f.t === 'reply') replies.get(f.id)?.(f); };
          await new Promise((resolve, reject) => { sock.onopen = resolve; sock.onerror = () => reject(Error('native connection failed')); });
          const rpc = (m, p = {}) => new Promise((resolve, reject) => {
            const id = ++next; const timer = setTimeout(() => { replies.delete(id); reject(Error(m + ' timed out')); }, 20000);
            replies.set(id, f => { clearTimeout(timer); replies.delete(id); f.ok ? resolve(f.result) : reject(Error(m + ': ' + JSON.stringify(f.error))); });
            sock.send(JSON.stringify({ id, m, p }));
          });
          return { ws: sock, rpc };
        };
        const a = await dial(nativePort, (await fs.readFile(path.join(home, 'token'), 'utf8')).trim()); ws = a.ws;
        const rpc = a.rpc;
        // what only the desktop's own socket takes (bots, machines, the move, settings): one request over a hub's view socket (test/e2e/presence/rpc.py)
        const token = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        const helper = new URL('./rpc.py', import.meta.url).pathname;
        const view = (port, tok) => async (m, p = {}) => {
          const r = Bun.spawnSync(['python3', '-I', helper, 'http://127.0.0.1:' + port, tok, m, JSON.stringify(p)]);
          const out = r.stdout.toString().trim();
          if (r.exitCode !== 0 || !out) throw Error(m + ' failed: ' + r.stderr.toString().slice(-300));
          return JSON.parse(out);
        };
        const va = view(nativePort, token);
        const presence = async () => (await rpc('presence.get')).presence;
        const until = async (what, ok, secs = 60) => { for (let i = 0; i < secs * 5; ++i) { const p = await presence(); if (ok(p)) return p; await Bun.sleep(200); } throw Error('presence never reached: ' + what + ' ' + JSON.stringify(await presence())); };
        const setting = (key, value) => va('setting.set', { key, value });
        await setting('onboard.done', '1');

        await withBrowser(tls, async (context, origin) => {
          await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          const page = await context.newPage();
          page.on('pageerror', e => pageErrors.push(String(e).split('\n')[0]));
          const id = t => page.getByTestId(t);
          await page.setViewportSize({ width: 1440, height: 900 });
          await page.goto(origin);
          await id('pair-card').waitFor();
          await id('pair-name').fill('Tools shots');
          await id('pair-request-btn').click();
          await id('pair-code').waitFor();
          const row = (await rpc('devices.page', {})).rows.find(r => r.buttons?.some(b => b.action === 'device-web-approve'));
          await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
          await id('sidebar-list').waitFor();

          const bub = (await va('bots.create', { name: 'Bub' })).bot;
          await va('bots.uber', { bot: bub });
          await until('awake at home', p => p?.label_key === 'presence.awake.here');

          // the second machine: a real hub, paired as a person does it
          const bHome = path.join(temp, 'hub-b'), bUser = path.join(temp, 'home-b'); await fs.mkdir(bHome); await fs.mkdir(bUser);
          await fs.writeFile(path.join(bUser, 'signed'), '');
          const bPort = await freePort();
          const c = spawn(hubBin, ['--home', bHome, '--port', String(bPort), '--host', '127.0.0.1', '--no-tailscale', '--foreground', '--headless'],
            { env: { PATH: process.env.PATH, HOME: bUser, TMPDIR: temp, BP_TMP: temp, BACKPLANE_AGENTS: agents, BACKPLANE_NO_UPDATE: '1', BACKPLANE_NAME: 'hub-b', BACKPLANE_VAULT_KEYRING: 'file' }, stdio: ['ignore', 'ignore', 'ignore'], detached: true });
          other = { child: c, exited: once(c, 'exit') };
          for (let i = 0; ; ++i) { if (await fs.stat(path.join(bHome, 'token')).then(() => true, () => false)) break; if (i >= 400) throw Error('the second hub failed to start'); await Bun.sleep(50); }
          const bTok = async () => (await fs.readFile(path.join(bHome, 'token'), 'utf8')).trim();
          let vb = null;
          for (let i = 0; !vb; ++i) { try { const v = view(bPort, await bTok()); await v('machines.code'); vb = v; } catch (e) { if (i >= 100) throw e; await Bun.sleep(100); } }
          const code = (await vb('machines.code')).code;
          await va('machines.pair', { address: 'http://127.0.0.1:' + bPort, code });
          let req = null; for (let i = 0; !req && i < 150; ++i) { req = ((await vb('machines.requests')).requests ?? [])[0]; if (!req) await Bun.sleep(200); }
          await vb('machines.approve', { request: req.id });
          await until('hub-b to work on', p => p?.worksOn?.some(w => w.name === 'hub-b' && w.online));

          // what hub A itself says (the desktop's socket): the prompt, and the row under hub-b on its Machines page
          const prompt = async () => (await rpc('prompt.second_machine.get', {})).prompt ?? null;
          const toolsRow = async () => ((await va('machines.page')).rows ?? []).find(r => (r.label ?? '').includes('builds and tools on hub-b')) ?? null;
          let q = null; for (let i = 0; !q && i < 150; ++i) { q = await prompt(); if (!q) await Bun.sleep(200); }
          check('hub A offers the second-machine prompt for hub-b, with the hint by key', q?.label_key === 'prompt.second.machine' && q?.settings_hint_key === 'prompt.second.machine.settings.hint', JSON.stringify(q).slice(0, 300));

          const TOOLS = /builds and tools|ビルドやツール|compilaciones y herramientas|Stop allowing|許可をやめる/;
          const HINT = { en: 'You can change this later in Settings, Machines.', ja: '' };
          const open = async lang => {
            await setting('ui.lang', lang);
            await page.setViewportSize({ width: 1440, height: 900 });
            await page.reload();
            await id('sidebar-list').waitFor();
            await page.waitForTimeout(1500);
          };
          // Settings > Machines as the browser has it: its words, and everything in it a person could press or type in
          const machinesPage = async (lang, name, hub) => {
            await id('settings-btn').click();
            await id('settings-nav-home').click();
            await id('machines-where').waitFor({ timeout: 15000 });
            await page.waitForTimeout(600);
            const sec = id('machines-where').locator('xpath=ancestor::*[contains(@class,"bp-settings-section") or contains(@class,"bp-settings-page") or contains(@class,"bp-settings-content")][1]');
            const box = await sec.count() ? sec.first() : page.locator('.bp-settings-content, .bp-settings-main, .bp-settings').first();
            const text = (await box.innerText()).replace(/[ \t]+/g, ' ').trim();
            const controls = await box.evaluate(e => [...e.querySelectorAll('button, input, select, textarea, a[href], [role="button"]')].filter(x => x.offsetParent !== null).map(x => (x.innerText || x.getAttribute('aria-label') || x.tagName).trim().slice(0, 60)));
            const machines = await page.getByTestId('machines-machine').allInnerTexts();
            // the picture: the page's end, where a row about hub-b would be (the list of machines, under the set-up steps)
            await page.getByTestId('machines-machine').last().scrollIntoViewIfNeeded().catch(() => {});
            await box.evaluate(e => { for (let x = e; x; x = x.parentElement) if (x.scrollHeight > x.clientHeight + 1) x.scrollTop = x.scrollHeight; });
            await page.waitForTimeout(300);
            const file = path.join(output, `web-tools-${lang}-${name}.png`);
            await page.screenshot({ path: file });
            shots.push({ lang, shot: name, file, hub, page: { text, controls, machines } });
            check(`${lang} ${name}: the web Machines page says nothing of builds and tools, in any language`, !TOOLS.test(text), text.slice(0, 400));
            check(`${lang} ${name}: hub-b is listed, as words alone`, machines.some(m => m.includes('hub-b')), JSON.stringify(machines));
            console.log('shot ' + file + '\n  controls in the page: ' + JSON.stringify(controls));
            await page.keyboard.press('Escape');
          };

          // 1. the prompt open: what the browser draws of it
          for (const lang of LANGS) {
            await open(lang);
            const card = id('second-machine-prompt');
            await card.waitFor({ timeout: 20000 });
            const text = (await id('second-machine-text').innerText()).trim();
            const hint = await id('second-machine-settings-hint').isVisible().catch(() => false) ? (await id('second-machine-settings-hint').innerText()).trim() : '';
            const readonly = await id('second-machine-readonly').isVisible().catch(() => false) ? (await id('second-machine-readonly').innerText()).trim() : '';
            const buttons = await card.locator('button').allInnerTexts();
            const cut = await card.evaluate(e => e.scrollWidth > e.clientWidth + 1 || [...e.children].some(x => x.scrollWidth > x.clientWidth + 1));
            const file = path.join(output, `web-tools-${lang}-hint.png`);
            await page.screenshot({ path: file });
            shots.push({ lang, shot: 'hint', file, hub: { prompt: await prompt(), row: await toolsRow() }, page: { text, hint, readonly, buttons, cut } });
            console.log('shot ' + file + '\n  ' + JSON.stringify({ text, hint, readonly, buttons }));
            check(`${lang} hint: the prompt is drawn whole, with no key, brace or id`, !!text && !cut && !/prompt\.|\{[a-z]+\}/.test(text + hint + readonly) && !(text + hint + readonly).includes(q.target_mid), JSON.stringify({ text, cut }));
            check(`${lang} hint: the hint naming Settings, Machines is drawn`, lang === 'en' ? hint === HINT.en : !!hint && !/[A-Za-z]/.test(hint), hint);
            check(`${lang} hint: the browser has no button on the prompt`, buttons.length === 0, JSON.stringify(buttons));
            check(`${lang} hint: it says where to decide instead`, !!readonly, readonly);
            await machinesPage(lang, 'machines', { prompt: await prompt(), row: await toolsRow() });
          }

          // 2. answered Allow on the desktop's socket (a browser is refused this): the card goes, the web Machines page is as before
          const done = await va('prompt.second_machine.act', { mid: q.target_mid, action: 'allow_tools' });
          check('answered Allow from the desktop: the prompt is gone on hub A', done?.decision === 'allow' && await prompt() === null, JSON.stringify(done).slice(0, 200));
          let trow = await toolsRow();
          check('hub A\'s own Machines page (the desktop\'s socket) has the row with Stop allowing', trow?.label === 'Bub can run builds and tools on hub-b' && trow?.buttons?.[0]?.action === 'machine-tools-stop', JSON.stringify(trow).slice(0, 300));
          for (const lang of LANGS) {
            await open(lang);
            check(`${lang} allowed: the prompt card is gone from the browser`, !(await id('second-machine-prompt').isVisible().catch(() => false)));
            await machinesPage(lang, 'machines-allowed', { prompt: await prompt(), row: trow });
          }

          // 3. stopped on the desktop's socket: the browser shows no change and is not offered the prompt again
          await va('machines.page.act', { action: 'machine-tools-stop', value: trow.buttons[0].value, fields: {} });
          for (let i = 0; i < 50 && !(trow = await toolsRow())?.label?.startsWith('Bub cannot'); ++i) await Bun.sleep(200);
          check('stopped from the desktop: hub A\'s row says not allowed and offers Allow; no prompt again', trow?.label === 'Bub cannot run builds and tools on hub-b' && trow?.buttons?.[0]?.action === 'machine-tools-allow' && await prompt() === null, JSON.stringify(trow).slice(0, 300));
          for (const lang of LANGS) {
            await open(lang);
            check(`${lang} stopped: no prompt card in the browser`, !(await id('second-machine-prompt').isVisible().catch(() => false)));
            await machinesPage(lang, 'machines-stopped', { prompt: await prompt(), row: trow });
          }
          await setting('ui.lang', 'en');
        });
      } finally {
        ws?.close();
        if (other?.child.pid && other.child.exitCode === null) { process.kill(-other.child.pid, 'SIGTERM'); await other.exited; }
        if (child.pid && child.exitCode === null) process.kill(-child.pid, 'SIGTERM');
        await exited;
      }
    });
  } finally {
    await fs.writeFile(path.join(output, 'web-tools.json'), JSON.stringify({ shots, checks, pageErrors }, null, 1));
    await fs.rm(temp, { recursive: true, force: true });
  }
  const bad = checks.filter(c => !c.ok);
  if (pageErrors.length || bad.length) process.exitCode = 1;
  console.log(`web tools: ${shots.length} pictures in ${output}, ${bad.length} of ${checks.length} checks failed` + (pageErrors.length ? '; the page threw: ' + [...new Set(pageErrors)].join('; ') : ''));
}

if (import.meta.main) await main(...process.argv.slice(2));
