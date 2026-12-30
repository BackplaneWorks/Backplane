// The rich viewers, end to end in a real browser, on the disposable temp-home hub of test/web/rig.mjs (synthetic project, stand-in agents).
//   cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub --no-run
//   BP_TMP=… bun web/test/rich-viewers-e2e.mjs <hub test executable> <screenshot dir>
// The browser is served the freshly built web/dist (route interception). Needs ffmpeg (it makes the sample clip and sound).
// Covers: a video and a sound an agent names on their own lines play inline (ranged `/file`), the player's controls work, "open in the
// viewer" docks the file on the right; in Files: video, audio, picture, SVG source switch, JSON tree, HTML preview (sandboxed, no script
// runs), zip and tar.gz inspectors with an inner preview, font specimen, hex for a binary and the Hex switch.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from '../../test/web/rig.mjs';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import { createServer } from 'node:net';
import path from 'node:path';
import { deflateRawSync, gzipSync } from 'node:zlib';

const [binary, output] = process.argv.slice(2);
assert.ok(binary && output && process.env.BP_TMP, 'usage: bun rich-viewers-e2e.mjs <hub test binary> <shots dir> (BP_TMP set)');
const DIST = new URL('../dist/', import.meta.url);
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-rich-'));
const home = path.join(temp, 'hub');
const agents = path.join(temp, 'agents');
const project = path.join(temp, 'project');
const fixtures = new URL('../../test/files/fixtures/', import.meta.url);
await fs.mkdir(path.join(project, 'media'), { recursive: true });
for (const ext of ['kicad_pcb', 'kicad_sch', 'kicad_prl']) await fs.copyFile(new URL('plot/ecc83-pp.' + ext, fixtures), path.join(project, 'ecc83-pp.' + ext));
await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');

// ---- sample files
const ff = (...args) => execFileSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', ...args], { stdio: ['ignore', 'ignore', 'inherit'] });
const clip = path.join(project, 'media', 'turntable.webm');
const beep = path.join(project, 'media', 'beep.wav');
ff('-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=24:duration=6', '-f', 'lavfi', '-i', 'sine=frequency=440:duration=6', '-c:v', 'libvpx', '-b:v', '600k', '-c:a', 'libvorbis', clip);
ff('-f', 'lavfi', '-i', 'sine=frequency=660:duration=3', beep);
ff('-f', 'lavfi', '-i', 'testsrc2=size=320x200:rate=1:duration=1', '-frames:v', '1', path.join(project, 'media', 'chart.png'));
await fs.writeFile(path.join(project, 'media', 'logo.svg'), '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 60"><rect width="120" height="60" fill="#13161b"/><path d="M10 50 L40 10 L70 50 Z" fill="#5fb3ff"/><circle cx="92" cy="30" r="16" fill="#58c28a"/></svg>\n');
await fs.writeFile(path.join(project, 'bom.json'), JSON.stringify({ board: 'ecc83-pp', rev: 'B', parts: Array.from({ length: 30 }, (_, i) => ({ ref: `R${i + 1}`, value: `${(i + 1) * 100}R`, mpn: `RC0603FR-07${i + 1}00RL`, fitted: i % 7 !== 0, pads: [1, 2] })), notes: null, cost: { usd: 12.5, qty: 10 } }, null, 2));
await fs.writeFile(path.join(project, 'report.html'), '<!doctype html><title>Report</title><body style="font-family:sans-serif;margin:24px"><h1 style="color:#1f6fd1">Thermal report</h1><p id="p">Static page.</p><table border="1" cellpadding="6"><tr><th>Rail</th><th>°C</th></tr><tr><td>3V3</td><td>41</td></tr></table><p onclick="document.title=1"><img alt="chart" src="media/chart.png" width="160"><img alt="remote" src="https://example.com/x.png"></p><style>td { background: #eef; } body { background: url(/files/zip?thread=t1) #fff; }</style><script>document.getElementById("p").textContent="SCRIPT RAN";</script></body>');
const firmware = Buffer.alloc(200_000);
for (let i = 0; i < firmware.length; i++) firmware[i] = (i * 31 + (i >> 8)) & 255;
firmware.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0], 0); firmware[16] = 2;
await fs.writeFile(path.join(project, 'firmware.elf'), firmware);
const sysFont = execFileSync('sh', ['-c', "fc-list : file | grep -iE '\\.(ttf|otf)' | head -1 | cut -d: -f1"]).toString().trim();
if (sysFont) await fs.copyFile(sysFont, path.join(project, 'specimen' + path.extname(sysFont).toLowerCase()));
// a zip by hand (one stored, one deflated, a folder) and a tar.gz
const le = (n, b) => { const o = Buffer.alloc(b); o.writeUIntLE(n, 0, b); return o; };
function zip(files) {
  const local = [], central = []; let off = 0;
  for (const f of files) {
    const name = Buffer.from(f.name), packed = f.deflate ? deflateRawSync(f.data) : f.data, m = f.deflate ? 8 : 0;
    const l = Buffer.concat([le(0x04034b50, 4), le(20, 2), le(0x800, 2), le(m, 2), le(0x6000, 2), le(0x5a21, 2), le(0, 4), le(packed.length, 4), le(f.data.length, 4), le(name.length, 2), le(0, 2), name, packed]);
    central.push(Buffer.concat([le(0x02014b50, 4), le(20, 2), le(20, 2), le(0x800, 2), le(m, 2), le(0x6000, 2), le(0x5a21, 2), le(0, 4), le(packed.length, 4), le(f.data.length, 4), le(name.length, 2), le(0, 2), le(0, 2), le(0, 2), le(0, 2), le(0, 4), le(off, 4), name]));
    local.push(l); off += l.length;
  }
  const cd = Buffer.concat(central);
  return Buffer.concat([...local, cd, le(0x06054b50, 4), le(0, 2), le(0, 2), le(files.length, 2), le(files.length, 2), le(cd.length, 4), le(off, 4), le(0, 2)]);
}
await fs.writeFile(path.join(project, 'release.zip'), zip([
  { name: 'gerbers/', data: Buffer.alloc(0) },
  { name: 'gerbers/top.gbr', data: Buffer.from('G04 top copper*\nX0Y0D02*\nX100Y100D01*\n'.repeat(40)), deflate: true },
  { name: 'gerbers/drill.drl', data: Buffer.from('M48\nT1C0.3\n%\nT1\nX1Y1\nM30\n'), deflate: true },
  { name: 'README.txt', data: Buffer.from('Release B of the ecc83-pp board.\nUnpacked in the browser.\n') },
  { name: 'preview.png', data: await fs.readFile(path.join(project, 'media', 'chart.png')) },
]));
function tar(files) {
  const blocks = [];
  for (const f of files) {
    const h = Buffer.alloc(512);
    h.write(f.name, 0); h.write('0000644\0', 100); h.write(f.data.length.toString(8).padStart(11, '0') + '\0', 124); h.write((1700000000).toString(8).padStart(11, '0') + '\0', 136);
    h.write('        ', 148); h[156] = 0x30; h.write('ustar\0' + '00', 257);
    let sum = 0; for (const v of h) sum += v;
    h.write(sum.toString(8).padStart(6, '0') + '\0 ', 148);
    const body = Buffer.alloc(Math.ceil(f.data.length / 512) * 512); f.data.copy(body);
    blocks.push(h, body);
  }
  return Buffer.concat([...blocks, Buffer.alloc(1024)]);
}
await fs.writeFile(path.join(project, 'logs.tar.gz'), gzipSync(tar([
  { name: 'logs/boot.log', data: Buffer.from('[0.000] boot\n[0.120] clocks ok\n[0.300] usb up\n') },
  { name: 'logs/trace.bin', data: firmware.subarray(0, 3000) },
])));

await fs.mkdir(agents);
await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
await fs.mkdir(output, { recursive: true });
await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
// the thread's history: a reply that names the clip and the sound on lines of their own
const seed = path.join(temp, 'seed.jsonl');
await fs.writeFile(seed, [
  { $: 'ProjectCreated', id: 'p1', title: 'Browser fixture', root: project, at: 1700000000 },
  { $: 'ThreadCreated', id: 't1', project: 'p1', title: 'Browser test', env: 'local', branch: '', worktree: '', provider: 'claude', model: '', at: 1700000001 },
  { $: 'MessagePosted', thread: 't1', msg: 'm1', role: 'user', text: 'Record the turntable and the buzzer test.', at: 1700000010 },
  { $: 'MessagePosted', thread: 't1', msg: 'm2', role: 'assistant', text: `Both are recorded. The turntable:\n\n${clip}\n\nand the buzzer at 660 Hz:\n\n${beep}\n\nThe clip is 6 s at 24 fps.`, at: 1700000020 },
].map(e => JSON.stringify(e)).join('\n') + '\n');
const probe = createServer(); probe.listen(0, '127.0.0.1'); await once(probe, 'listening');
const nativePort = probe.address().port; await new Promise(r => probe.close(r));

const results = [];
const step = (name, extra = {}) => { results.push({ step: name, ok: true, ...extra }); console.log(JSON.stringify(results.at(-1))); };
const shot = (page, name) => page.screenshot({ path: path.join(output, name + '.png') });

try {
  await withTestTls(path.join(home, 'browser.sock'), async tls => {
    const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'rich-mask-fixture',
      BP_WEB_STANDIN: new URL('../../test/tools/claude_standin.ts', import.meta.url).pathname, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BP_WEB_SEED_EVENTS: seed,
      BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port), BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
    const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
    const logs = []; child.stdout.on('data', c => logs.push(c)); child.stderr.on('data', c => logs.push(c));
    const exited = once(child, 'exit');
    try {
      for (let i = 0; !(await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)); ++i) {
        assert.ok(child.exitCode === null && i < 400, 'fixture hub failed to start: ' + Buffer.concat(logs).toString().slice(-2000));
        await Bun.sleep(50);
      }
      const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
      const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
      const replies = new Map(); let next = 0;
      ws.onmessage = e => { if (typeof e.data === 'string') { const f = JSON.parse(e.data); if (f.t === 'reply') replies.get(f.id)?.(f); } };
      await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error('native connection failed')); });
      await Bun.sleep(1500);
      const rpc = async (m, p) => {
        const id = ++next;
        const f = await new Promise((res, rej) => { const tm = setTimeout(() => rej(Error(m + ' timed out')), 8000); replies.set(id, f => { clearTimeout(tm); res(f); }); ws.send(JSON.stringify({ id, m, p })); });
        replies.delete(id);
        assert.equal(f.ok, true, m + ' failed: ' + JSON.stringify(f));
        return f.result;
      };
      try {
        await withBrowser(tls, async (context, origin) => {
          for (const [route, file, type] of [['/assets/app.js', 'assets/app.js', 'application/javascript'], ['/assets/style.css', 'assets/style.css', 'text/css'], ['/assets/viewer-pane.js', 'assets/viewer-pane.js', 'application/javascript'], ['/assets/kicad-editor.js', 'assets/kicad-editor.js', 'application/javascript'], ['/assets/editor.js', 'assets/editor.js', 'application/javascript'], ['/assets/terminal.js', 'assets/terminal.js', 'application/javascript']]) {
            const body = await fs.readFile(new URL(file, DIST));
            await context.route(u => new URL(u).pathname.replace(/\/~[0-9a-f]+(?=\/)/, '') === route, r => r.fulfill({ status: 200, contentType: type, body }));
          }
          await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          const page = await context.newPage();
          const errors = [];
          page.on('pageerror', e => errors.push(e.message));
          page.on('console', m => { if (m.type() === 'error' && /Content Security Policy|Refused/.test(m.text())) errors.push('csp: ' + m.text()); });
          await page.setViewportSize({ width: 1500, height: 940 });
          await page.goto(origin);
          const tid = id => page.getByTestId(id);
          try {
          await tid('pair-card').waitFor();
          await tid('pair-name').fill('Rich viewers check');
          await tid('pair-request-btn').click();
          await tid('pair-code').waitFor();
          const { rows } = await rpc('devices.page', {});
          const row = rows.find(r => r.label === 'Rich viewers check' && r.buttons?.some(b => b.action === 'device-web-approve'));
          await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
          await tid('sidebar-list').waitFor();
          await tid('thread-row-t1').click();
          await tid('timeline').waitFor();
          step('paired and opened thread t1');

          // 1. inline video and audio in the timeline
          const video = page.locator('[data-testid="inline-video"] video');
          await video.waitFor({ timeout: 10000 });
          await page.waitForFunction(() => { const v = document.querySelector('[data-testid="inline-video"] video'); return v && v.readyState >= 1 && v.duration > 5; }, null, { timeout: 15000 });
          const audio = page.locator('[data-testid="inline-audio"] audio');
          await page.waitForFunction(() => { const a = document.querySelector('[data-testid="inline-audio"] audio'); return a && a.readyState >= 1 && a.duration > 2; }, null, { timeout: 15000 });
          assert.equal(await page.locator('[data-testid="inline-video"]').count(), 1, 'one card per named clip');
          await shot(page, '01-timeline-inline-media');
          // play, seek by key, speed, loop, mute
          const player = page.locator('[data-testid="inline-video"] .bp-mp');
          await player.locator('.bp-mp-play').click();
          await page.waitForFunction(() => document.querySelector('[data-testid="inline-video"] video').currentTime > 0.4, null, { timeout: 10000 });
          await player.focus();
          await page.keyboard.press('ArrowRight');
          const t1 = await video.evaluate(v => v.currentTime);
          assert.ok(t1 >= 4.5, 'ArrowRight seeks 5 s, got ' + t1);
          await page.keyboard.press('Shift+>');
          assert.equal(await video.evaluate(v => v.playbackRate), 1.25);
          await page.keyboard.press('Shift+L');
          assert.equal(await video.evaluate(v => v.loop), true);
          await page.keyboard.press('m');
          assert.equal(await video.evaluate(v => v.muted), true);
          await page.keyboard.press('m');
          await page.keyboard.press(' ');
          assert.equal(await video.evaluate(v => v.paused), true);
          assert.match(await player.locator('.bp-mp-time').textContent(), /^0:0\d \/ 0:06$/);
          await player.locator('.bp-mp-speed').click();
          await player.locator('.bp-mp-menu').waitFor();
          await shot(page, '02-inline-video-speed-menu');
          await player.locator('.bp-mp-mi', { hasText: /^1×$/ }).click();
          assert.equal(await video.evaluate(v => v.playbackRate), 1);
          // a ranged request really is answered as one
          const ranged = await page.evaluate(async src => { const r = await fetch(src, { headers: { Range: 'bytes=100-199' } }); return [r.status, r.headers.get('Content-Range'), (await r.arrayBuffer()).byteLength]; }, await video.evaluate(v => v.currentSrc));
          assert.equal(ranged[0], 206); assert.match(ranged[1], /^bytes 100-199\/\d+$/); assert.equal(ranged[2], 100);
          step('inline video and audio play; keys, speed, loop, mute; 206 ranges', { duration: await video.evaluate(v => v.duration), audio: await audio.evaluate(a => a.duration) });

          // 2. "open in the viewer" docks the clip on the right, in Files
          await player.locator('.bp-mp-expand').click();
          const pane = page.locator('[data-testid="viewer-pane"]');
          await pane.locator('[data-testid="media-video"] video').waitFor({ timeout: 10000 });
          await page.waitForFunction(() => { const v = document.querySelector('[data-testid="viewer-pane"] [data-testid="media-video"] video'); return v && v.readyState >= 1; }, null, { timeout: 15000 });
          const paneBox = await pane.boundingBox(), tlBox = await tid('timeline').boundingBox();
          assert.ok(paneBox.x >= tlBox.x + tlBox.width - 2, 'the viewer docks to the right of the timeline');
          await page.locator('.bp-fx-status', { hasText: '640×360' }).waitFor({ timeout: 8000 });
          await shot(page, '03-right-viewer-video');
          step('expand opens the clip in the right viewer', { viewerX: paneBox.x, timelineRight: tlBox.x + tlBox.width });

          // open a file by its row in the explorer
          const openFile = async (name, dir) => {
            if (dir) { const d = page.locator('[data-testid="files-list"] .bp-fx-row', { hasText: dir }).first(); if (!(await page.locator('[data-testid="files-list"] .bp-fx-row', { hasText: name }).count())) await d.click(); }
            await page.locator('[data-testid="files-list"] .bp-fx-row', { hasText: name }).first().click();
          };
          const preview = tid('files-preview');

          // 3. audio
          await openFile('beep.wav', 'media');
          await page.waitForFunction(() => { const a = document.querySelector('[data-testid="files-preview"] audio'); return a && a.readyState >= 1 && a.duration > 2; }, null, { timeout: 15000 });
          await shot(page, '04-files-audio');
          step('audio in Files');

          // 4. picture: fit, zoom, 1:1, metadata; then the Hex switch
          await openFile('chart.png', 'media');
          await preview.locator('.bp-fx-imgdims', { hasText: '320 × 200 px' }).waitFor({ timeout: 8000 });
          await preview.getByRole('button', { name: 'Zoom in' }).click();
          await shot(page, '05-files-image');
          await tid('files-hex-toggle').click();
          await preview.locator('.bp-fx-hexkind', { hasText: 'PNG image' }).waitFor({ timeout: 8000 });
          await preview.locator('.bp-fx-hexrows .bp-fx-hexbytes', { hasText: '89 50 4e 47' }).waitFor();
          await tid('files-hex-toggle').click();
          await preview.locator('.bp-fx-imgel').waitFor();
          step('picture with metadata; Hex switch shows its bytes and back');

          // 5. SVG: picture and source
          await openFile('logo.svg', 'media');
          await preview.locator('.bp-fx-imgel').waitFor();
          await preview.getByRole('radio', { name: 'Edit the text' }).click();
          await preview.locator('.cm-content', { hasText: 'viewBox' }).waitFor({ timeout: 10000 });
          await preview.getByRole('radio', { name: 'The drawing' }).click();
          await preview.locator('.bp-fx-imgel').waitFor();
          step('SVG picture and source');

          // 6. JSON tree
          await openFile('bom.json');
          await tid('files-json').locator('.bp-fx-jk', { hasText: 'parts' }).waitFor({ timeout: 8000 });
          // a small document opens with its first level unfolded
          await tid('files-json').locator('.bp-fx-jl', { hasText: /^▸0:/ }).first().click();
          await tid('files-json').locator('.bp-fx-jv.is-string', { hasText: '"R1"' }).waitFor();
          await shot(page, '06-files-json-tree');
          await tid('files-json').locator('input').fill('RC0603FR-07700RL');
          await tid('files-json').locator('.bp-fx-jv', { hasText: 'RC0603FR-07700RL' }).waitFor({ timeout: 5000 });
          assert.equal(await tid('files-json').locator('.bp-fx-jv', { hasText: 'RC0603FR-07100RL' }).count(), 0, 'the filter hides what does not match');
          await preview.getByRole('radio', { name: 'Edit the text' }).click();
          await preview.locator('.cm-content', { hasText: '"board"' }).waitFor({ timeout: 10000 });
          step('JSON tree folds, filters, and has Source');

          // 7. HTML: sandboxed preview, its script never runs
          await openFile('report.html');
          const html = tid('files-html');
          await html.locator('h1', { hasText: 'Thermal report' }).waitFor({ timeout: 8000 });
          assert.equal(await html.locator('#p').textContent(), 'Static page.', 'a script ran in the HTML preview');
          assert.equal(await html.locator('script').count(), 0);
          assert.equal(await html.locator('h1').evaluate(e => getComputedStyle(e).color), 'rgb(31, 111, 209)', 'the page keeps its own inline styles');
          assert.equal(await html.locator('img[alt="chart"]').evaluate(i => i.complete && i.naturalWidth), 320, 'a picture of the project shows');
          assert.equal(await html.locator('img[alt="remote"]').count(), 0, 'nothing outside the project is fetched');
          assert.equal(await html.locator('td').first().evaluate(e => getComputedStyle(e).backgroundColor), 'rgb(238, 238, 255)', 'the page keeps its own style sheet');
          assert.equal(await html.locator('[onclick]').count(), 0);
          await shot(page, '07-files-html-preview');
          step('HTML preview is sandboxed');

          // 8. zip: tree, sizes, inner text and picture
          await openFile('release.zip');
          const arc = tid('files-archive');
          await arc.locator('.bp-fx-arcrow', { hasText: 'top.gbr' }).waitFor({ timeout: 8000 });
          assert.match(await arc.locator('.bp-fx-csvcount').textContent(), /^4 files · .* packed/);
          await arc.locator('.bp-fx-arcrow', { hasText: 'top.gbr' }).click();
          await arc.locator('.bp-fx-arctext', { hasText: 'G04 top copper' }).waitFor({ timeout: 8000 });
          await shot(page, '08-files-zip-inner-text');
          await arc.locator('.bp-fx-arcrow', { hasText: 'preview.png' }).click();
          await arc.locator('.bp-fx-arcptitle', { hasText: '320 × 200' }).waitFor({ timeout: 8000 });
          await shot(page, '09-files-zip-inner-image');
          step('zip inspector unpacks inner text and a picture');

          // 9. tar.gz: tree and an inner binary as hex
          await openFile('logs.tar.gz');
          await arc.locator('.bp-fx-arcrow', { hasText: 'boot.log' }).waitFor({ timeout: 8000 });
          await arc.locator('.bp-fx-arcrow', { hasText: 'trace.bin' }).click();
          await arc.locator('.bp-fx-hexkind', { hasText: 'ELF' }).waitFor({ timeout: 8000 });
          await shot(page, '10-files-targz-inner-hex');
          step('tar.gz inspector, inner binary as hex');

          // 10. font specimen
          if (sysFont) {
            await openFile('specimen');
            await tid('files-font').locator('.bp-fx-glyph').first().waitFor({ timeout: 10000 });
            await shot(page, '11-files-font');
            step('font specimen', { font: path.basename(sysFont) });
          }

          // 11. hex for a binary, far offset by Go to
          await openFile('firmware.elf');
          const hex = tid('files-hex');
          await hex.locator('.bp-fx-hexkind', { hasText: 'ELF 64-bit executable' }).waitFor({ timeout: 8000 });
          await hex.locator('.bp-fx-hexrows .bp-fx-hexbytes', { hasText: '7f 45 4c 46' }).waitFor();
          await hex.locator('.bp-fx-hexgo').fill('0x30000');
          await hex.locator('.bp-fx-hexgo').press('Enter');
          await hex.locator('.bp-fx-hexrows .bp-fx-hexoff', { hasText: '00030000' }).waitFor({ timeout: 8000 });
          await page.waitForFunction(() => !document.querySelector('[data-testid="files-hex"] .bp-fx-hexrows .bp-dim'), null, { timeout: 8000 });
          await shot(page, '12-files-hex');
          step('hex inspector reads far offsets by range');

          // 12. the board viewer still docks on the right
          await tid('rail-board').click();
          await pane.locator('canvas:visible').first().waitFor({ timeout: 15000 });
          await page.waitForTimeout(1500);
          await shot(page, '13-board-still-right');
          step('board viewer unchanged on the right');

          // Exercise pairing, hit preview and both attachments on the same live hub.
          await page.setViewportSize({ width: 1500, height: 940 });
          for (const kind of ['board', 'schematic']) {
            if (kind === 'schematic') await tid('rail-schematic').click();
            const canvas = tid('viewer-pane').locator('canvas:visible').first();
            await canvas.waitFor({ timeout: 15000 });
            await page.waitForTimeout(1200);
            const click = (name) => tid('viewer-pane').getByRole('button', { name, exact: true }).click();
            const toolbar = tid('kicad-editor-topbar');
            const launch = toolbar.getByRole('button', { name: '✎ Mark up' });
            await launch.waitFor();
            const stage = pane.locator('.bp-v-stage');
            await stage.evaluate(el => { el.style.maxWidth = '360px'; });
            assert.ok((await toolbar.boundingBox()).width <= 360);
            await tid('ke-fit').click();
            await tid('ke-tab-layers').click();
            await tid('ke-tab-layers').click();
            await shot(page, kind + '-narrow-editor');
            await launch.click();
            await stage.evaluate(el => { el.style.maxWidth = ''; });
            await toolbar.waitFor({ state: 'hidden' });
            const at = async (x, y) => {
              const b = await canvas.boundingBox();
              await page.mouse.move(b.x + x * b.width, b.y + y * b.height, { steps: 10 });
            };
            const draw = async (tool, ...points) => {
              await click(tool);
              for (const [i, p] of points.entries()) {
                await at(...p);
                if (!i) await page.mouse.down();
              }
              await page.mouse.up();
            };
            if (kind === 'board') {
              await click('Medium');
              await draw('Arrow', [0.83, 0.81], [0.69, 0.45]);
              await click('Bold');
              await draw('Pin', [0.36, 0.32]);
              await page.getByLabel('Intent', { exact: true }).selectOption('Placement');
              await click('Polygon');
              for (const p of [
                [0.23, 0.56],
                [0.39, 0.51],
                [0.48, 0.66],
                [0.36, 0.79],
                [0.22, 0.76],
              ]) {
                await at(...p);
                await page.mouse.down();
                await page.mouse.up();
              }
              await click('Finish polygon');
              await page.getByLabel('Markup note').fill('Check U1 clearance. Place C2 in the mint region.');
            } else {
              await draw('Arrow', [0.38, 0.26], [0.57, 0.37]);
              await draw('Pin', [0.53, 0.41]);
              await page.getByLabel('Intent', { exact: true }).selectOption('Keepout');
              await draw('Ellipse', [0.47, 0.48], [0.62, 0.66]);
              await page.getByLabel('Markup note').fill('Verify the bias network on U1.');
            }
            await shot(page, 'app-' + kind);
            await click('3 marks · mm + PNG');
            await page.waitForFunction(
              () =>
                document.querySelectorAll('.bp-hit').length === 3 &&
                Array.from(document.querySelectorAll('.bp-hit')).every((e) => !e.textContent.includes('Finding')),
            );
            await page.getByLabel('Label 1', { exact: true }).fill(kind === 'board' ? 'U1 clearance' : 'Bias');
            if (kind === 'board') await page.getByLabel('Label 2', { exact: true }).fill('Ground');
            await page.getByLabel('Label 3', { exact: true }).fill(kind === 'board' ? 'Place C2' : 'Keep clear');
            await shot(page, 'app-' + kind + '-review');
            await click('3 marks · mm + PNG');
            await page.waitForTimeout(250);
            await shot(page, 'app-' + kind + '-labels');
            await click('Send to thread');
            await launch.waitFor({ timeout: 9000 });
            await tid('ke-fit').click();
            await page.waitForTimeout(900);
            const messages = (await fs.readFile(path.join(home, 'events.jsonl'), 'utf8'))
              .split('\n')
              .filter((x) => x.includes('MessagePosted') && x.includes('KiCad markup'));
            assert.equal(messages.length, kind === 'board' ? 1 : 2);
            const msg = JSON.parse(messages.at(-1));
            const files = Array.from(msg.text.matchAll(/\[attachment: (.+?)\]/g), (m) => m[1]);
            assert.equal(files.length, 2);
            await fs.copyFile(
              files.find((x) => x.endsWith('.png')),
              output + '/app-' + kind + '-export.png',
            );
            await fs.copyFile(
              files.find((x) => x.endsWith('.json')),
              output + '/app-' + kind + '-payload.json',
            );
            const payload = JSON.parse(
              await fs.readFile(
                files.find((x) => x.endsWith('.json')),
                'utf8',
              ),
            );
            assert.equal(payload.marks[1].label, kind === 'board' ? 'Ground' : '');
            assert.equal(payload.marks[0].stroke_px, kind === 'board' ? 4.5 : 2.6);
            assert.equal(payload.units, 'mm');
            assert.equal(payload.marks.length, 3);
            assert.ok(payload.marks.every((m) => m.hits.length > 0));
            assert.equal(payload.marks[1].number, 1);
            assert.equal(payload.marks[0].label, kind === 'board' ? 'U1 clearance' : 'Bias');
            await shot(page, 'app-' + kind + '-sent');
            await fs.writeFile(output + '/app-' + kind + '-payload.txt', msg.text);
            step(kind + ' delivered');
          }
          assert.deepEqual(errors, [], 'page errors: ' + errors.join(' | '));
          } catch (e) { await shot(page, '99-failure').catch(() => {}); console.log(JSON.stringify({ errors })); throw e; }
        });
      } finally { ws.close(); }
    } finally {
      try { process.kill(-child.pid, 'SIGTERM'); } catch {}
      await Promise.race([exited, Bun.sleep(3000)]);
      try { process.kill(-child.pid, 'SIGKILL'); } catch {}
    }
  });
  console.log(JSON.stringify({ ok: true, steps: results.length, shots: output }));
} finally {
  await fs.rm(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }).catch(() => {});
}
