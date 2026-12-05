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
      await fs.writeFile(path.join(agents, 'claude'), `#!/usr/bin/env python3
import json, sys, urllib.request
args = sys.argv[1:]
cfg_path = None
for i, a in enumerate(args):
    if a == "--mcp-config" and i + 1 < len(args):
        cfg_path = args[i + 1]
if cfg_path:
    try:
        cfg = json.load(open(cfg_path))
        bp = (cfg.get("mcpServers") or {}).get("backplane") or {}
        url = bp.get("url")
        hdrs = dict(bp.get("headers") or {})
        hdrs["Content-Type"] = "application/json"
        if url:
            body = json.dumps({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "thread_list", "arguments": {"machine": "Laptop"}}
            }).encode()
            req = urllib.request.Request(url, data=body, headers=hdrs, method="POST")
            with urllib.request.urlopen(req, timeout=10) as resp:
                resp.read()
    except Exception as e:
        sys.stderr.write("standin mcp err: %r\\n" % (e,))
print(json.dumps({"type": "system", "subtype": "init", "session_id": "s-m7c"}), flush=True)
print(json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "I tried to check threads on Laptop, but tools are not allowed there yet."}]}}), flush=True)
print(json.dumps({"type": "result", "subtype": "success", "session_id": "s-m7c", "result": "I tried to check threads on Laptop, but tools are not allowed there yet."}), flush=True)
`, { mode: 0o755 });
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
      const otherProj = path.join(temp, 'laptop-pcb');
      await fs.mkdir(otherProj, { recursive: true });
      const nowSec = Math.floor(Date.now() / 1000);
      await fs.writeFile(path.join(otherHome, 'events.jsonl'), [
        JSON.stringify({ $: 'ProjectCreated', id: 'p-laptop', title: 'laptop-pcb', root: otherProj, at: nowSec - 60 }),
        JSON.stringify({ $: 'ThreadCreated', id: 't-laptop', project: 'p-laptop', title: 'Rev B Board Bringup', at: nowSec - 30 }),
        JSON.stringify({ $: 'MessagePosted', thread: 't-laptop', id: 'm-laptop-1', role: 'user', text: 'Check Rev B schematic', at: nowSec - 10 }),
      ].join('\n') + '\n');
      const spawnedBs = [];
      const spawnHubB = () => {
        const p = spawn(hubBin, ['--home', otherHome, '--port', String(otherPort), '--no-tailscale', '--foreground'], {
          env: { ...env, BACKPLANE_NAME: 'Laptop' }, stdio: ['ignore', 'pipe', 'pipe'], detached: true,
        });
        spawnedBs.push(p);
        return p;
      };
      let other = spawnHubB();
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

        const tidB = 't-laptop';

        // Pair real Hub B ("Laptop") onto Hub A ("Desktop"), then create local Bub.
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

        // Trigger a real concurrent memory conflict on Hub A ("Laptop" vs "Desktop") so Web FOCUS shows BOTH cards + count badge!
        const uidA = 'uber';
        await va('setting.set', { key: 'uber.r.uber.mem:pcb', value: JSON.stringify({ k: 'mem', key: 'pcb', value: 'rev B desktop' }) });
        await va('setting.set', { key: 'uber.rn.uber.mem:pcb', value: 'local.2' });
        await va('setting.set', { key: 'uber.rs.uber.mem:pcb', value: '0000000005.000000.local' });
        await va('setting.set', { key: 'uber.op.uber.local.2', value: JSON.stringify({ u: 'uber', o: 'local', n: 2, s: '0000000005.000000.local', op: '{}', at: 1700000100 }) });
        await va('setting.set', { key: 'uber.r.uber.memx:Laptop:pcb', value: JSON.stringify({ k: 'mem', key: 'pcb', value: 'rev B laptop' }) });
        await va('setting.set', { key: 'uber.rn.uber.memx:Laptop:pcb', value: 'Laptop.1' });
        await va('setting.set', { key: 'uber.rs.uber.memx:Laptop:pcb', value: '0000000003.000000.Laptop' });
        await va('setting.set', { key: 'uber.op.uber.Laptop.1', value: JSON.stringify({ u: 'uber', o: 'Laptop', n: 1, s: '0000000003.000000.Laptop', op: '{}', at: 1700000160 }) });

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

          // 1. BEFORE "Not now": real Web client shows Second-Machine Prompt + read-only Memory Conflict + FOCUS badge "2"!
          await shootClient('before-not-now', true, true);

          // 2. Press "Not now" (`not_now` -> `skip`): prompt disappears, FOCUS badge "1" + read-only Memory Conflict card remains!
          await rpc('prompt.second_machine.act', { mid: smPrompt.target_mid, action: 'not_now' });
          await shootClient('mem-conflict', false, true);

          // 2b. Resolve the memory conflict on Desktop (`bot.memory.resolve`): FOCUS returns to calm line!
          const mcList = await rpc('bot.memory.conflicts', { uid: uidA });
          const keepRn = mcList?.conflicts?.[0]?.versions?.[0]?.rn;
          assert.ok(keepRn, 'memory conflict version rn missing');
          await rpc('bot.memory.resolve', { uid: uidA, key: 'pcb', keep: keepRn });
          await va('setting.set', { key: 'ui.lang', value: 'en' });
          await page.setViewportSize({ width: 1440, height: 900 });
          await page.reload();
          await id('sidebar-list').waitFor();
          await page.waitForTimeout(400);
          const afterResolveFile = path.join(output, 'web-m7b-after-resolve-en-1440.png');
          await page.screenshot({ path: afterResolveFile });
          shots.push({ state: 'after-resolve', lang: 'en', width: 1440, file: afterResolveFile });

          // 2c. REAL end-to-end tool-refusal line in Bub's conversation (bot.tools.<midB> == "skip"):
          const botsA = await rpc('bots.list', {});
          const bubTid = botsA?.bots?.[0]?.thread || '';
          assert.ok(bubTid, 'Bub thread missing');
          await rpc('message.send', { thread: bubTid, text: 'Check threads on Laptop' });
          let sawRefusal = false;
          for (let i = 0; i < 60; ++i) {
            const ent = await rpc('thread.entries', { thread: bubTid });
            if ((ent?.entries || []).some(e => (e.text || '').includes('may not use tools on Laptop'))) {
              sawRefusal = true;
              break;
            }
            await Bun.sleep(250);
          }
          assert.ok(sawRefusal, 'tool-refusal activity line never appeared in Bub conversation');
          for (const [width, height] of SIZES) {
            await va('setting.set', { key: 'ui.lang', value: 'en' });
            await page.setViewportSize({ width, height });
            await page.reload();
            if (!await id('sidebar-list').isVisible().catch(() => false)) {
              await page.locator('.bp-side-toggle').click({ timeout: 3000 }).catch(() => {});
            }
            await id('sidebar-list').waitFor();
            await page.getByText('Bub').first().click({ timeout: 10000 });
            if (width <= 500 && await id('sidebar-list').isVisible().catch(() => false)) {
              await page.locator('.bp-side-toggle').click({ timeout: 3000 }).catch(() => {});
            }
            await page.getByText(/may not use tools on Laptop/).first().waitFor({ timeout: 15000 });
            await page.waitForTimeout(300);
            const file = path.join(output, `web-m7c-tool-refusal-en-${width}.png`);
            await page.screenshot({ path: file });
            shots.push({ state: 'tool-refusal', lang: 'en', width, file });
          }

          // Helper to open the mirrored Hub B thread ("Rev B Board Bringup") in Web
          const farTid = `${smPrompt.target_mid}~${tidB}`;
          const openFarThread = async (lang, width, height) => {
            await va('setting.set', { key: 'ui.lang', value: lang });
            await page.setViewportSize({ width, height });
            await page.reload();
            if (!await id('sidebar-list').isVisible().catch(() => false)) {
              await page.locator('.bp-side-toggle').click({ timeout: 3000 }).catch(() => {});
            }
            await id('sidebar-list').waitFor();
            const farRow = page.locator(`[data-thread-id*="${tidB}"]`).first();
            if (!await farRow.isVisible().catch(() => false)) {
              await page.getByText('laptop-pcb').first().click({ timeout: 5000 });
              await page.waitForTimeout(800);
            }
            if (await farRow.isVisible().catch(() => false)) {
              await farRow.click({ timeout: 15000 });
            } else if (await page.getByText('Rev B Board Bringup').first().isVisible().catch(() => false)) {
              await page.getByText('Rev B Board Bringup').first().click({ timeout: 15000 });
            } else {
              const tl = await rpc('threads.list', {});
              const ss = await rpc('sidebar.sections', {});
              throw Error(`farRow not visible for ${farTid}; threads.list=${JSON.stringify(tl).slice(0, 600)}; sections=${JSON.stringify(ss).slice(0, 600)}`);
            }
            await page.waitForTimeout(300);
          };
          const shootLadder = async (state) => {
            for (const lang of LANGS) {
              for (const [width, height] of SIZES) {
                await openFarThread(lang, width, height);
                await id('delivery-ladder').waitFor({ timeout: 15000 });
                await page.waitForTimeout(250);
                const dCheck = await page.evaluate(() => {
                  const el = document.querySelector('[data-testid="delivery-ladder"]');
                  const text = (el?.textContent || '').replace(/\s+/g, ' ').trim();
                  const bodyText = (document.body.innerText || '');
                  return {
                    text,
                    cut: el ? el.scrollWidth > el.clientWidth + 1 : true,
                    rawKey: /delivery\./.test(text),
                    brace: /\{[a-zA-Z0-9_.-]+\}/.test(text),
                    hasWaitBtn: Boolean(document.querySelector('[data-testid="delivery-act-wait"]')),
                    hasUnknownMethod: /unknown method/i.test(bodyText),
                  };
                });
                assert.equal(dCheck.cut, false, `${state} overflow in ${lang}/${width}`);
                assert.equal(dCheck.rawKey, false, `${state} raw key in ${lang}/${width}`);
                assert.equal(dCheck.brace, false, `${state} brace in ${lang}/${width}`);
                assert.equal(dCheck.hasWaitBtn, false, 'dead Wait button must not appear');
                assert.equal(dCheck.hasUnknownMethod, false, `unknown method error appeared on screen in ${state}/${lang}/${width}`);
                const file = path.join(output, `web-m7b-${state}-${lang}-${width}.png`);
                await page.screenshot({ path: file });
                shots.push({ state, lang, width, file, ...dCheck });
              }
            }
          };

          // 3a. REAL Delivery Ladder `failed_to_send` (`too_large`, real HTTP 413 from Hub B!)
          await rpc('message.send', { thread: farTid, text: 'x'.repeat(270000) });
          let qTooLarge = null;
          for (let i = 0; i < 60; ++i) {
            const q = await rpc('thread.queue', { thread: farTid });
            if (q?.rows?.length && q.rows[0]?.delivery?.state === 'failed_to_send') { qTooLarge = q.rows[0]; break; }
            await Bun.sleep(250);
          }
          assert.ok(qTooLarge, 'farsend failed_to_send (too_large) row never appeared on Hub A');
          await shootLadder('delivery-too-large');
          // Click Remove on the failed row (single Remove button on the queue row, zero duplicate buttons!)
          await openFarThread('en', 1440, 900);
          await id('queue-act-o-remove').first().waitFor({ timeout: 15000 });
          await id('queue-act-o-remove').first().click();
          await page.waitForTimeout(800);
          assert.equal(await id('delivery-ladder').isVisible().catch(() => false), false, 'too_large row must vanish after Remove');

          // 3b. REAL Delivery Ladder `home_asleep` + interactive Cancel press:
          //     Stop Hub B ("Laptop" goes asleep) and send a message to its mirrored thread -> held in farsend as `home_asleep`!
          try { process.kill(-other.pid, 'SIGTERM'); } catch {}
          await Bun.sleep(1000);
          await va('turn.start', { thread: farTid, text: 'Run DRC on rev B' });
          let qRow = null;
          for (let i = 0; i < 60; ++i) {
            const q = await rpc('thread.queue', { thread: farTid });
            if (q?.rows?.length && q.rows[0]?.delivery?.state === 'home_asleep') { qRow = q.rows[0]; break; }
            await Bun.sleep(250);
          }
          assert.ok(qRow, 'farsend home_asleep delivery row never appeared on Hub A');
          await shootLadder('delivery-asleep');

          // Interactive press: click Remove on the live queue row -> row & delivery status disappear!
          await openFarThread('en', 1440, 900);
          await id('queue-act-o-remove').first().waitFor({ timeout: 15000 });
          await id('queue-act-o-remove').first().click();
          await page.waitForTimeout(800);
          const stillThere = await id('delivery-ladder').isVisible().catch(() => false);
          assert.equal(stillThere, false, 'delivery ladder must vanish after pressing Cancel');
          const afterCancelFile = path.join(output, 'web-m7b-delivery-after-cancel-en-1440.png');
          await page.screenshot({ path: afterCancelFile });
          shots.push({ state: 'delivery-after-cancel', lang: 'en', width: 1440, file: afterCancelFile, stillThere });

          // 3c. Start Laptop again -> queued message is delivered & received (ladder clears cleanly)!
          await va('turn.start', { thread: farTid, text: 'Check power rails' });
          let qRow2 = null;
          for (let i = 0; i < 40; ++i) {
            const q = await rpc('thread.queue', { thread: farTid });
            if (q?.rows?.length && q.rows[0]?.delivery?.state === 'home_asleep') { qRow2 = q.rows[0]; break; }
            await Bun.sleep(250);
          }
          assert.ok(qRow2, 'second home_asleep row never appeared');
          other = spawnHubB();
          let drained = false;
          for (let i = 0; i < 120; ++i) {
            const q = await rpc('thread.queue', { thread: farTid });
            if (!q?.rows?.length) { drained = true; break; }
            await Bun.sleep(500);
          }
          assert.ok(drained, 'queued message did not drain after Laptop woke up');
          await openFarThread('en', 1440, 900);
          await page.waitForTimeout(400);
          const afterWakeFile = path.join(output, 'web-m7b-delivery-after-wake-en-1440.png');
          await page.screenshot({ path: afterWakeFile });
          shots.push({ state: 'delivery-after-wake', lang: 'en', width: 1440, file: afterWakeFile, drained });
        });
      } finally {
        ws?.close();
        for (const p of spawnedBs) { try { process.kill(-p.pid, 'SIGTERM'); } catch {} }
        try { process.kill(-child.pid, 'SIGTERM'); } catch {}
        await Promise.race([exited, Bun.sleep(1500)]);
        for (const p of spawnedBs) { try { process.kill(-p.pid, 'SIGKILL'); } catch {} }
        try { process.kill(-child.pid, 'SIGKILL'); } catch {}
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
