// The web client drawing a bot's presence line (docs/PHONE-DATA.md, Presence), as pictures: headless Chrome against the disposable browser
// hub of rig.mjs, with a second real hub ("cloud-vm") paired with it. English and Japanese, wide (1440) and phone-narrow (411).
//   BP_TMP=<scratch> bun test/web/presence.mjs <hub test executable> <backplane-hub> <output directory>
// The hub test executable: `scripts/cargo-q test --bin backplane-hub --no-run` in native/host (rig.mjs's fixture). Stand-in agents only.
// States, each reached on real hubs and checked from the fixture hub's own `presence.get` before a picture is taken:
//   awake1      one machine: Bub lives here; no banner (and the page says so by drawing none)
//   awake2      cloud-vm paired: still no banner; Bub lives here
//   failed      a real `home.move` to cloud-vm, refused by the move's own check (its agent is not signed in there): the reason and what to do
//   moved       signed in there, then a real move: Bub lives on cloud-vm
//   moving      the record a move writes while it runs (`home.moving`), written and left: a real move is over in seconds
//   cloud       cloud-vm named as this person's always-on Cloud VM (the setting the hub writes when it makes one): awake, no banner
//   unreachable the Cloud VM stopped: not called asleep
//   asleep      the same with cloud-vm as an ordinary computer, and one message waiting to be sent
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from './rig.mjs';
import { installVoiceStandin } from './voice.mjs';

const SIZES = [[1440, 900], [411, 914]];
const LANGS = ['en', 'ja'];
const freePort = async () => { const s = createServer(); s.listen(0, '127.0.0.1'); await once(s, 'listening'); const p = s.address().port; await new Promise(r => s.close(r)); return p; };

async function main(binary, hubBin, output) {
  assert.ok(binary && hubBin && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun test/web/presence.mjs <hub test executable> <backplane-hub> <output directory>');
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-presence-'));
  const agents = path.join(temp, 'agents'), home = path.join(temp, 'hub'), project = path.join(temp, 'project');
  await fs.mkdir(agents); await fs.mkdir(project); await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  // a `claude` that is signed in only where its HOME has a file `signed` (the move's check asks), and answers a turn through the stand-in agent
  const standin = new URL('../tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nif [ "$1" = auth ]; then if [ -f "$HOME/signed" ]; then echo \'{"loggedIn":true,"email":"standin@example.com"}\'; exit 0; fi; echo \'{"loggedIn":false}\'; exit 1; fi\n'
    + 'export BP_STANDIN_MODE=stream BP_STREAM_N=1 BP_STREAM_MS=20 BP_STANDIN_SUMMARY=1\nexec bun ' + standin + ' "$@"\n', { mode: 0o700 });
  await fs.writeFile(path.join(temp, 'signed'), '');
  const nativePort = await freePort();
  const shots = [], pageErrors = [];
  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { BACKPLANE_VOICE_BIN: await installVoiceStandin(temp), PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file',
        BP_WEB_MASK_FIXTURE: 'fixture-mask-presence', BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_NAME: 'Desktop', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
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
        const helper = new URL('../e2e/presence/rpc.py', import.meta.url).pathname;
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
          await id('pair-name').fill('Presence shots');
          await id('pair-request-btn').click();
          await id('pair-code').waitFor();
          const row = (await rpc('devices.page', {})).rows.find(r => r.buttons?.some(b => b.action === 'device-web-approve'));
          await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
          await id('sidebar-list').waitFor();

          // one state: checked from the hub, then drawn in each language and width; what the banner says is read back from the page
          const shoot = async (state, p, banner) => {
            for (const lang of LANGS) {
              await setting('ui.lang', lang);
              for (const [width, height] of SIZES) {
                await page.setViewportSize({ width, height });
                await page.reload();
                // on a phone-width page the sidebar is behind its toggle
                if (!await id('sidebar-list').isVisible().catch(() => false)) await page.locator('.bp-side-toggle').click({ timeout: 3000 }).catch(() => {});
                await id('sidebar-list').waitFor();
                const el = id('home-away-banner');
                if (banner) await el.locator('.bp-side-home-text').waitFor({ timeout: 15000 });
                await page.waitForTimeout(400);
                const text = banner ? (await el.innerText()).replace(/\s+/g, ' ').trim() : '';
                const shown = banner && await el.isVisible();
                // nothing is cut: the line's box holds all of its text
                const cut = banner ? await el.evaluate(e => { const t = e.querySelector('.bp-side-home-text'); return t.scrollWidth > t.clientWidth + 1 || t.scrollHeight > t.clientHeight + 1 || e.scrollWidth > e.clientWidth + 1; }) : false;
                // the fleet bar under it (none for one machine): its words, whole, with no key or brace in them
                const bar = id('fleet-bar');
                const fleetText = await bar.isVisible().catch(() => false) ? (await bar.innerText()).replace(/\s+/g, ' ').trim() : '';
                const fleetBad = !!fleetText && (/fleet\.|\{[a-z]+\}|boat/i.test(fleetText) || await bar.evaluate(e => e.scrollWidth > e.clientWidth + 1));
                const file = path.join(output, `web-${state}-${lang}-${width}.png`);
                await page.screenshot({ path: file });
                const ok = banner ? (shown && !cut && !!text && !/presence\.|\{[a-z]+\}|boat/i.test(text)) : !(await el.isVisible());
                shots.push({ state, lang, width, file, label_key: p.label_key, text, cut, fleet: fleetText, ok: ok && !fleetBad });
                console.log((ok && !fleetBad ? 'ok   ' : 'FAIL ') + path.basename(file) + (text ? '  ' + text : '  (no banner)') + (fleetText ? '  | fleet: ' + fleetText : ''));
              }
            }
            await setting('ui.lang', 'en');
          };

          const bub = (await va('bots.create', { name: 'Bub' })).bot;
          await va('bots.uber', { bot: bub });
          await shoot('awake1', await until('awake at home', p => p?.label_key === 'presence.awake.here'), false);

          // the second machine: a real hub, paired as a person does it
          const bHome = path.join(temp, 'hub-b'), bUser = path.join(temp, 'home-b'); await fs.mkdir(bHome); await fs.mkdir(bUser);
          const bPort = await freePort();
          const startB = () => { const c = spawn(hubBin, ['--home', bHome, '--port', String(bPort), '--host', '127.0.0.1', '--no-tailscale', '--foreground', '--headless'],
            { env: { PATH: process.env.PATH, HOME: bUser, TMPDIR: temp, BP_TMP: temp, BACKPLANE_AGENTS: agents, BACKPLANE_NO_UPDATE: '1', BACKPLANE_NAME: 'cloud-vm', BACKPLANE_VAULT_KEYRING: 'file' }, stdio: ['ignore', 'ignore', 'ignore'], detached: true });
            return { child: c, exited: once(c, 'exit') }; };
          other = startB();
          for (let i = 0; ; ++i) { if (await fs.stat(path.join(bHome, 'token')).then(() => true, () => false)) break; if (i >= 400) throw Error('the second hub failed to start'); await Bun.sleep(50); }
          let b = null;
          for (let i = 0; !b; ++i) { try { b = await dial(bPort, (await fs.readFile(path.join(bHome, 'token'), 'utf8')).trim()); } catch (e) { if (i >= 100) throw e; await Bun.sleep(100); } }
          const vb = view(bPort, (await fs.readFile(path.join(bHome, 'token'), 'utf8')).trim());
          const code = (await vb('machines.code')).code;
          await va('machines.pair', { address: 'http://127.0.0.1:' + bPort, code });
          let req = null; for (let i = 0; !req && i < 150; ++i) { req = ((await vb('machines.requests')).requests ?? [])[0]; if (!req) await Bun.sleep(200); }
          await vb('machines.approve', { request: req.id });
          const two = await until('cloud-vm to work on', p => p?.worksOn?.some(w => w.name === 'cloud-vm' && w.online));
          const link = two.worksOn.find(w => w.name === 'cloud-vm').link;
          await shoot('awake2', two, false);

          // a real move, really refused: cloud-vm's agent is not signed in yet
          let asked = null;
          for (let i = 0; i < 40 && (await presence())?.state !== 'move_failed'; ++i) { asked = await va('home.move', { to: 'cloud-vm' }).catch(e => ({ error: String(e) })); await Bun.sleep(1500); }
          console.log('home.move answered ' + JSON.stringify(asked).slice(0, 300));
          await shoot('failed', await until('the refused move', p => p?.state === 'move_failed' && p.label_key === 'presence.move.failed.provider.missing'), true);
          await va('home.move.dismiss');
          await until('the failure put away', p => p?.state === 'awake');

          // signed in there now: the real move
          await fs.writeFile(path.join(bUser, 'signed'), '');
          let started = null;
          for (let i = 0; i < 20 && !started?.started; ++i) { started = await va('home.move', { to: 'cloud-vm' }).catch(e => ({ error: String(e) })); if (!started?.started) await Bun.sleep(1500); }
          console.log('home.move answered ' + JSON.stringify(started).slice(0, 200));
          await shoot('moved', await until('Bub on cloud-vm', p => p?.label_key === 'presence.awake' && p.home?.name === 'cloud-vm', 180), false);
          // Bub's conversation as this hub names it (the thread on cloud-vm, behind its link), from this hub's own list while cloud-vm answers
          let farThread = '';
          for (let i = 0; i < 40 && !farThread; ++i) { const bots = (await rpc('bots.list')).bots ?? []; farThread = bots.find(x => x.uber)?.thread ?? ''; if (!farThread) { if (i === 39) console.log('this hub lists ' + JSON.stringify(bots).slice(0, 300)); await Bun.sleep(1000); } }
          await setting('home.moving', JSON.stringify({ to: 'Desktop', state: 'moving', at: Math.floor(Date.now() / 1000) }));
          await shoot('moving', await until('a move running', p => p?.state === 'moving'), true);
          await setting('home.moving', '');

          // cloud-vm stops: first as this person's Cloud VM, then as an ordinary computer with a message waiting
          await setting('alwayson.boat', JSON.stringify({ link }));
          await shoot('cloud', await until('cloud-vm as the Cloud VM', p => p?.home?.kind === 'cloud' && p.state === 'awake'), false);
          b.ws.close(); process.kill(-other.child.pid, 'SIGTERM'); await other.exited; other = null;
          await shoot('unreachable', await until('the Cloud VM not answering', p => p?.state === 'unreachable', 120), true);
          await setting('alwayson.boat', '');
          console.log('Bub\'s thread: ' + JSON.stringify(farThread));
          console.log('message answered ' + JSON.stringify(await va('turn.start', { thread: farThread, text: 'Order the stencil when you are back.', msg: 'mq1' }).catch(e => ({ error: String(e) }))).slice(0, 200));
          await shoot('asleep', await until('asleep with one waiting', p => p?.state === 'asleep' && p.queued >= 1, 60), true);
        });
      } finally {
        ws?.close();
        if (other?.child.pid && other.child.exitCode === null) { process.kill(-other.child.pid, 'SIGTERM'); await other.exited; }
        if (child.pid && child.exitCode === null) process.kill(-child.pid, 'SIGTERM');
        await exited;
      }
    });
  } finally {
    await fs.writeFile(path.join(output, 'web-shots.json'), JSON.stringify({ shots, pageErrors }, null, 1));
    await fs.rm(temp, { recursive: true, force: true });
  }
  const bad = shots.filter(s => !s.ok);
  if (pageErrors.length || bad.length) process.exitCode = 1;
  console.log(`web presence: ${shots.length - bad.length}/${shots.length} pictures ok in ${output}` + (pageErrors.length ? '; the page threw: ' + [...new Set(pageErrors)].join('; ') : ''));
}

if (import.meta.main) await main(...process.argv.slice(2));
