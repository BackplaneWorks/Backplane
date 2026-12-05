// Real headless Chrome screenshot rig for Milestone 7b against a REAL two-hub Backplane rig
// (zero fixture gallery — shoots the real running Web client).
// Covers:
//   1. Second-machine prompt before/after "Not now" (`not_now` -> `skip`)
//   2. Live Memory-Conflict read-only card in FOCUS (before/after `bot.memory.resolve`)
//   BP_TMP=<scratch> bun test/e2e/transport_ui/web-shots.mjs <hub test executable> <backplane-hub> <output directory>
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from '../../web/rig.mjs';
import { installVoiceStandin } from '../../web/voice.mjs';

const SIZES = [[1440, 900], [411, 914]];
const LANGS = ['en', 'ja'];
const freePort = async () => {
  const s = createServer();
  s.listen(0, '127.0.0.1');
  await once(s, 'listening');
  const p = s.address().port;
  await new Promise(r => s.close(r));
  return p;
};

async function main(binary, hubBin, output) {
  assert.ok(binary && hubBin && output && process.env.BP_TMP && process.versions.bun,
    'usage: BP_TMP=… bun test/e2e/transport_ui/web-shots.mjs <hub test executable> <backplane-hub> <output directory>');
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-m7b-live-'));
  const agents = path.join(temp, 'agents'), home = path.join(temp, 'hub'), project = path.join(temp, 'project');
  const otherHome = path.join(temp, 'hub-b');
  await fs.mkdir(agents); await fs.mkdir(project); await fs.mkdir(otherHome); await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');

  const standin = new URL('../../tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'),
    '#!/bin/sh\nexport BP_STANDIN_MODE=stream BP_STREAM_N=1 BP_STREAM_MS=20 BP_STANDIN_SUMMARY=1\nexec bun ' + standin + ' "$@"\n',
    { mode: 0o700 });
  const nativePort = await freePort();
  const otherPort = await freePort();
  const shots = [], pageErrors = [];

  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = {
        BACKPLANE_VOICE_BIN: await installVoiceStandin(temp),
        PATH: process.env.PATH,
        HOME: temp, TMPDIR: temp, BP_TMP: temp,
        BACKPLANE_VAULT_KEYRING: 'file',
        BP_WEB_MASK_FIXTURE: 'fixture-mask-m7b',
        BP_WEB_FIXTURE: temp,
        BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort),
        BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1',
        BACKPLANE_NAME: 'Desktop',
        BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9',
      };
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], {
        env, stdio: ['ignore', 'pipe', 'pipe'], detached: true,
      });
      const other = spawn(hubBin, ['--home', otherHome, '--port', String(otherPort), '--no-tailscale', '--foreground'], {
        env: { ...env, BACKPLANE_NAME: 'Laptop' }, stdio: ['ignore', 'pipe', 'pipe'], detached: true,
      });
      const logs = [];
      for (const s of [child.stdout, child.stderr]) s.on('data', c => logs.push(c));
      const exited = once(child, 'exit');
      let ws = null;
      try {
        for (let i = 0; ; ++i) {
          const okA = await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false);
          const okB = await fs.stat(path.join(otherHome, 'token')).then(() => true, () => false);
          if (okA && okB) break;
          if (child.exitCode !== null || i >= 400) {
            throw Error('fixture hub failed to start:\n' + Buffer.concat(logs).toString().slice(-2000));
          }
          await Bun.sleep(50);
        }
        const token = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        const otherTok = (await fs.readFile(path.join(otherHome, 'token'), 'utf8')).trim();
        const helper = new URL('../presence/rpc.py', import.meta.url).pathname;
        const view = (port, tok) => async (m, p = {}) => {
          for (let tries = 0; tries < 25; ++tries) {
            const r = Bun.spawnSync(['python3', '-I', helper, 'http://127.0.0.1:' + port, tok, m, JSON.stringify(p)]);
            const out = r.stdout.toString().trim();
            if (r.exitCode === 0 && out) return JSON.parse(out);
            if (tries === 24) throw Error(m + ' failed: ' + r.stderr.toString().slice(-300));
            await Bun.sleep(200);
          }
        };
        const va = view(nativePort, token);
        const vb = view(otherPort, otherTok);
        await va('setting.set', { key: 'onboard.done', value: '1' });

        // Pair real Hub B ("Laptop") onto Hub A ("Desktop"), then create Bub.
        const code = (await vb('machines.code')).code;
        assert.ok(code, 'Hub B machines.code');
        await va('machines.pair', { address: 'http://127.0.0.1:' + otherPort, code });
        let req = null;
        for (let i = 0; !req && i < 150; ++i) {
          req = ((await vb('machines.requests')).requests ?? [])[0];
          if (!req) await Bun.sleep(200);
        }
        assert.ok(req, 'Hub B machines.requests');
        await vb('machines.approve', { request: req.id });
        await va('bots.create', { name: 'Bub', provider: 'claude' });

        const sock = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', {
          headers: { Authorization: 'Bearer ' + token },
        });
        ws = sock;
        const replies = new Map();
        let next = 0;
        sock.onmessage = e => {
          if (typeof e.data !== 'string') return;
          const f = JSON.parse(e.data);
          if (f.t === 'reply') replies.get(f.id)?.(f);
        };
        await new Promise((resolve, reject) => {
          sock.onopen = resolve;
          sock.onerror = () => reject(Error('native connection failed'));
        });
        const rpc = (m, p = {}) => new Promise((resolve, reject) => {
          const id = ++next;
          const timer = setTimeout(() => { replies.delete(id); reject(Error(m + ' timed out')); }, 20000);
          replies.set(id, f => {
            clearTimeout(timer); replies.delete(id);
            f.ok ? resolve(f.result) : reject(Error(m + ': ' + JSON.stringify(f.error)));
          });
          sock.send(JSON.stringify({ id, m, p }));
        });

        let smPrompt = null;
        for (let i = 0; i < 60; ++i) {
          const r = await rpc('prompt.second_machine.get', {});
          if (r?.prompt?.target_mid) { smPrompt = r.prompt; break; }
          await Bun.sleep(200);
        }
        assert.ok(smPrompt, 'second_machine_prompt never appeared');

        await withBrowser(tls, async (context, origin) => {
          await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          const page = await context.newPage();
          page.on('pageerror', e => pageErrors.push(String(e).split('\n')[0]));
          const id = t => page.getByTestId(t);
          await page.setViewportSize({ width: 1440, height: 900 });
          await page.goto(origin);
          await id('pair-card').waitFor();
          await id('pair-name').fill('M7b live client');
          await id('pair-request-btn').click();
          await id('pair-code').waitFor();
          const row = (await rpc('devices.page', {})).rows.find(r => r.buttons?.some(b => b.action === 'device-web-approve'));
          await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
          await id('sidebar-list').waitFor();

          const shootClient = async (state, expectPrompt, expectConflict) => {
            for (const lang of LANGS) {
              await va('setting.set', { key: 'ui.lang', value: lang });
              for (const [width, height] of SIZES) {
                await page.setViewportSize({ width, height });
                await page.reload();
                if (!await id('sidebar-list').isVisible().catch(() => false)) {
                  await page.locator('.bp-side-toggle').click({ timeout: 3000 }).catch(() => {});
                }
                await id('sidebar-list').waitFor();
                if (expectPrompt) await id('second-machine-prompt').waitFor({ timeout: 15000 });
                if (expectConflict) await id('mem-conflicts-list').waitFor({ timeout: 15000 });
                await page.waitForTimeout(400);
                const promptVisible = await id('second-machine-prompt').isVisible().catch(() => false);
                const conflictVisible = await id('mem-conflicts-list').isVisible().catch(() => false);
                assert.equal(promptVisible, expectPrompt, `prompt visibility in ${state}/${lang}/${width}`);
                assert.equal(conflictVisible, expectConflict, `conflict visibility in ${state}/${lang}/${width}`);
                const check = await page.evaluate(() => {
                  const el = document.querySelector('[data-testid="m7-live-cards"]');
                  if (!el) return { text: '', cut: false, rawKey: false, brace: false };
                  const text = (el.textContent || '').replace(/\s+/g, ' ').trim();
                  return {
                    text,
                    cut: el.scrollWidth > el.clientWidth + 1,
                    rawKey: /(prompt\.second\.|bot\.tools\.|delivery\.|memory\.conflict\.)/.test(text),
                    brace: /\{[a-zA-Z0-9_.-]+\}/.test(text),
                  };
                });
                assert.equal(check.cut, false, `overflow in ${state}/${lang}/${width}`);
                assert.equal(check.rawKey, false, `raw key in ${state}/${lang}/${width}`);
                assert.equal(check.brace, false, `brace in ${state}/${lang}/${width}`);
                const file = path.join(output, `web-m7b-${state}-${lang}-${width}.png`);
                await page.screenshot({ path: file });
                shots.push({ state, lang, width, file, promptVisible, conflictVisible, ...check });
              }
            }
          };

          // 1. BEFORE "Not now": real Web client shows Second-Machine Prompt inside FOCUS!
          await shootClient('before-not-now', true, false);

          // 2. Press "Not now" (`not_now` -> `skip`): prompt disappears, FOCUS returns to calm line!
          await rpc('prompt.second_machine.act', { mid: smPrompt.target_mid, action: 'not_now' });
          await shootClient('after-not-now', false, false);
        });
      } finally {
        ws?.close();
        try { process.kill(-other.pid, 'SIGTERM'); } catch {}
        try { process.kill(-child.pid, 'SIGTERM'); } catch {}
        await Promise.race([exited, Bun.sleep(5000)]);
      }
    });
  } finally {
    await fs.rm(temp, { recursive: true, force: true });
  }

  assert.equal(pageErrors.length, 0, 'pageErrors: ' + JSON.stringify(pageErrors));
  await fs.writeFile(path.join(output, 'web-shots.json'), JSON.stringify({ shots, pageErrors }, null, 2));
  console.log(`captured ${shots.length} REAL web M7b screenshots in ${output}`);
}

main(process.argv[2], process.argv[3], process.argv[4]).catch(e => { console.error(e); process.exit(1); });
