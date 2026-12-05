// What a browser shows of "whether the bot may run builds and tools on a paired machine" (net/machinespage.rs `tools_row`), as pictures and
// words read back from the page: headless Chrome against the disposable browser hub of test/web/rig.mjs ("hub-a", where Bub lives), with a
// second real hub ("hub-b") paired with it. A browser is refused `machines.page`, `machines.page.act` and `prompt.second_machine.act`
// (native/host/src/data/webpolicy.rs); this driver changes nothing of that and presses nothing in the page but Settings and its Machines page.
// What the browser does get is the read-only mirror in `home` (net/machinespage.rs `mirror`): under each machine, the sentence alone.
//   BP_TMP=<scratch> bun test/e2e/presence/web-tools.mjs <hub test executable> <backplane-hub> <output directory>
// The hub test executable: `scripts/cargo-q test --bin backplane-hub --no-run` in native/host (rig.mjs's fixture). Stand-in agents only.
// In English and Japanese:
//   web-tools-<lang>-hint.png            the second-machine prompt in the sidebar while it is open: its words, its hint, and no button
//   web-tools-<lang>-machines.png        Settings > Machines meanwhile: not allowed, said under hub-b
//   web-tools-<lang>-machines-allowed.png, -machines-stopped.png   the same page after the desktop's socket answered Allow, then Stop allowing,
//                                        1440 wide and 411 wide (...-411.png)
// The answer is also changed on hub A while the page stays open (Stop allowing under the Japanese page, Allow under the English one): the
// line must follow with no reload.
// web-tools.json: every text read back, what hub A's own Machines page said each time, the live changes, and whether the row had anything to press.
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
  const shots = [], pageErrors = [], checks = [], liveRuns = [];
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

          // the sentence the mirror carries under hub-b, as each language must draw it
          const SAYS = { en: { can: 'Bub can run builds and tools on hub-b', cannot: 'Bub cannot run builds and tools on hub-b' },
            ja: { can: 'Bub は hub-b でビルドやツールを実行できます', cannot: 'Bub は hub-b でビルドやツールを実行できません' } };
          const HINT = { en: 'You can change this later in Settings, Machines.', ja: '' };
          const open = async lang => {
            await setting('ui.lang', lang);
            await page.setViewportSize({ width: 1440, height: 900 });
            await page.reload();
            await id('sidebar-list').waitFor();
            await page.waitForTimeout(1500);
          };
          const toSettings = async () => {
            await id('settings-btn').click();
            await id('settings-nav-home').click();
            await id('machines-where').waitFor({ timeout: 15000 });
            await page.waitForTimeout(600);
          };
          const hubBRow = () => id('machines-machine').filter({ hasText: 'hub-b' });
          // Settings > Machines as the browser has it (open already): its words, everything in it a person could press or type in, and one
          // picture at `width`. `state`: the answer hub A holds, "can" or "cannot".
          const machinesShot = async (lang, name, state, hub, width = 1440) => {
            await page.setViewportSize({ width, height: 900 });
            await page.waitForTimeout(500);
            if (!(await id('machines-where').isVisible().catch(() => false))) await toSettings();
            const sec = id('settings-home');
            const text = (await sec.innerText()).replace(/[ \t]+/g, ' ').trim();
            const controls = await sec.evaluate(e => [...e.querySelectorAll('button, input, select, textarea, a[href], [role="button"]')].filter(x => x.offsetParent !== null).map(x => (x.innerText || x.getAttribute('aria-label') || x.tagName).trim().slice(0, 60)));
            const machines = await id('machines-machine').allInnerTexts();
            const line = hubBRow().getByTestId('machines-machine-tools');
            const said = await line.count() === 1 ? (await line.innerText()).trim() : '';
            // the picture: the page's end, where hub-b's row is (the list of machines, under the set-up steps)
            await sec.evaluate(e => { for (let x = e; x; x = x.parentElement) if (x.scrollHeight > x.clientHeight + 1) x.scrollTop = x.scrollHeight; });
            await hubBRow().scrollIntoViewIfNeeded().catch(() => {});
            await page.waitForTimeout(300);
            // nothing cut: the line and its row lie whole inside the window, and no text of the row is wider than its box
            const fit = await hubBRow().evaluate((r, w) => {
              const box = x => { const b = x.getBoundingClientRect(); return [Math.round(b.left), Math.round(b.top), Math.round(b.right), Math.round(b.bottom)]; };
              const t = r.querySelector('[data-testid="machines-machine-tools"]');
              const inside = x => { const b = x.getBoundingClientRect(); return b.left >= 0 && b.right <= w + 0.5 && b.top >= 0 && b.bottom <= window.innerHeight && b.width > 0 && b.height > 0; };
              const wide = [r, ...r.querySelectorAll('*')].filter(x => x.scrollWidth > x.clientWidth + 1).map(x => x.className);
              const note = r.querySelector('.bp-machines-note');
              const style = x => { const c = getComputedStyle(x); return [c.color, c.fontSize, c.fontWeight].join(' '); };
              return { row: box(r), line: t ? box(t) : null, inside: inside(r) && !!t && inside(t), wide, doc: document.documentElement.scrollWidth, sameStyle: !!t && !!note && note !== t && style(note) === style(t),
                pressable: r.querySelectorAll('button, input, select, textarea, a[href], [role="button"], [tabindex]').length };
            }, width);
            const file = path.join(output, `web-tools-${lang}-${name}${width === 1440 ? '' : '-' + width}.png`);
            await page.screenshot({ path: file });
            shots.push({ lang, shot: name, width, file, hub, page: { text, controls, machines, said, fit } });
            const what = `${lang} ${name}${width === 1440 ? '' : ' ' + width}`;
            const other = SAYS[lang][state === 'can' ? 'cannot' : 'can'];
            check(`${what}: under hub-b the page says '${SAYS[lang][state]}'`, said === SAYS[lang][state], JSON.stringify(machines));
            check(`${what}: it is said once, and the other answer nowhere`, text.split(SAYS[lang][state]).length === 2 && !text.includes(other), text.slice(-400));
            check(`${what}: the line is words alone in the machine note's style; hub-b's row has nothing to press`, fit.pressable === 0 && fit.sameStyle, JSON.stringify(fit));
            check(`${what}: nothing of the row is cut and the page is no wider than the window`, fit.inside && fit.wide.length === 0 && fit.doc <= width, JSON.stringify(fit));
            check(`${what}: no key, brace or id is drawn`, !/android\.hub|machine-tools|\{[a-z]+\}/.test(text) && !text.includes(q.target_mid), text.slice(-300));
            if (lang === 'ja') check(`${what}: no English in the line but the names`, !/[A-Za-z]/.test(said.replace('Bub', '').replace('hub-b', '')), said);
            console.log('shot ' + file + '\n  under hub-b: ' + JSON.stringify(said) + '\n  controls in the page: ' + JSON.stringify(controls));
          };
          const closeSettings = async () => { await page.setViewportSize({ width: 1440, height: 900 }); await page.keyboard.press('Escape'); await page.waitForTimeout(300); };
          // the answer changes on hub A while this page stays open: the line must follow with no reload (hub A re-sends `home`, k:"home")
          const live = async (lang, action, state) => {
            await page.setViewportSize({ width: 1440, height: 900 });
            if (!(await id('machines-where').isVisible().catch(() => false))) await toSettings();
            const mark = 'kept-' + Date.now();
            await page.evaluate(m => { window.__toolsMark = m; }, mark);
            const before = (await hubBRow().getByTestId('machines-machine-tools').innerText()).trim();
            const t0 = Date.now();
            await va('machines.page.act', { action, value: q.target_mid, fields: {} });
            for (let i = 0; i < 50 && !(trow = await toolsRow())?.label?.startsWith(state === 'can' ? 'Bub can ' : 'Bub cannot'); ++i) await Bun.sleep(200);
            let after = before, ms = -1;
            for (let i = 0; i < 150; ++i) {
              after = (await hubBRow().getByTestId('machines-machine-tools').innerText().catch(() => '')).trim();
              if (after === SAYS[lang][state]) { ms = Date.now() - t0; break; }
              await page.waitForTimeout(200);
            }
            const kept = await page.evaluate(() => window.__toolsMark) === mark;
            liveRuns.push({ lang, action, before, after, ms, sameDocument: kept, hub: trow });
            check(`${lang} live: hub A now says '${SAYS.en[state]}'`, trow?.label === SAYS.en[state] && await prompt() === null, JSON.stringify(trow).slice(0, 300));
            check(`${lang} live: the open page went from '${before}' to '${SAYS[lang][state]}' with no reload`, before !== after && after === SAYS[lang][state] && kept, JSON.stringify({ before, after, ms, kept }));
            console.log(`live ${lang} ${action}: ${JSON.stringify(before)} -> ${JSON.stringify(after)} in ${ms} ms, same document: ${kept}`);
          };

          // 1. the prompt open: what the browser draws of it, and the Machines page meanwhile (not allowed until answered)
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
            shots.push({ lang, shot: 'hint', width: 1440, file, hub: { prompt: await prompt(), row: await toolsRow() }, page: { text, hint, readonly, buttons, cut } });
            console.log('shot ' + file + '\n  ' + JSON.stringify({ text, hint, readonly, buttons }));
            check(`${lang} hint: the prompt is drawn whole, with no key, brace or id`, !!text && !cut && !/prompt\.|\{[a-z]+\}/.test(text + hint + readonly) && !(text + hint + readonly).includes(q.target_mid), JSON.stringify({ text, cut }));
            check(`${lang} hint: the hint naming Settings, Machines is drawn`, lang === 'en' ? hint === HINT.en : !!hint && !/[A-Za-z]/.test(hint), hint);
            check(`${lang} hint: the browser has no button on the prompt`, buttons.length === 0, JSON.stringify(buttons));
            check(`${lang} hint: it says where to decide instead`, !!readonly, readonly);
            await toSettings();
            await machinesShot(lang, 'machines', 'cannot', { prompt: await prompt(), row: await toolsRow() });
            await closeSettings();
          }

          // 2. answered Allow on the desktop's socket (a browser is refused this): the card goes, the page says allowed under hub-b
          const done = await va('prompt.second_machine.act', { mid: q.target_mid, action: 'allow_tools' });
          check('answered Allow from the desktop: the prompt is gone on hub A', done?.decision === 'allow' && await prompt() === null, JSON.stringify(done).slice(0, 200));
          let trow = await toolsRow();
          check('hub A\'s own Machines page (the desktop\'s socket) has the row with Stop allowing', trow?.label === 'Bub can run builds and tools on hub-b' && trow?.buttons?.[0]?.action === 'machine-tools-stop', JSON.stringify(trow).slice(0, 300));
          const both = async (lang, name, state) => {
            for (const width of [1440, 411]) await machinesShot(lang, name, state, { prompt: await prompt(), row: trow }, width);
          };
          await open('en');
          check('en allowed: the prompt card is gone from the browser', !(await id('second-machine-prompt').isVisible().catch(() => false)));
          await toSettings(); await both('en', 'machines-allowed', 'can'); await closeSettings();
          await open('ja');
          check('ja allowed: the prompt card is gone from the browser', !(await id('second-machine-prompt').isVisible().catch(() => false)));
          await toSettings(); await both('ja', 'machines-allowed', 'can');

          // 3. stopped on the desktop's socket while the Japanese page is open: the line follows without a reload; not offered the prompt again
          await live('ja', 'machine-tools-stop', 'cannot');
          await both('ja', 'machines-stopped', 'cannot'); await closeSettings();
          check('ja stopped: no prompt card in the browser', !(await id('second-machine-prompt').isVisible().catch(() => false)));
          await open('en');
          check('en stopped: no prompt card in the browser', !(await id('second-machine-prompt').isVisible().catch(() => false)));
          await toSettings(); await both('en', 'machines-stopped', 'cannot');
          // 4. and allowed again from the desktop while the English page is open: the other way, live too
          await live('en', 'machine-tools-allow', 'can');
          await closeSettings();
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
    await fs.writeFile(path.join(output, 'web-tools.json'), JSON.stringify({ shots, live: liveRuns, checks, pageErrors }, null, 1));
    await fs.rm(temp, { recursive: true, force: true });
  }
  const bad = checks.filter(c => !c.ok);
  if (pageErrors.length || bad.length) process.exitCode = 1;
  console.log(`web tools: ${shots.length} pictures in ${output}, ${bad.length} of ${checks.length} checks failed` + (pageErrors.length ? '; the page threw: ' + [...new Set(pageErrors)].join('; ') : ''));
}

if (import.meta.main) await main(...process.argv.slice(2));
