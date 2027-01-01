// End-to-end headless browser verification for Backplane-eCAD Web 2D Editor, SVG EDA icons,
// interactive editing, and SexyRendr 3D viewer on disposable copies of real KiCad boards.
//
// Usage:
//   cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub --no-run
//   [BP_E2E_KICAD=<KiCad runtime dir>] BP_TMP=… bun web/test/kicad-blood-e2e.mjs <hub test binary> <screenshot dir>
//
// Never writes to live user data or source board repositories: copies boards into $BP_TMP.
import assert from 'node:assert/strict';
import { withDesktopLease } from './kicad-desktop-peer.mjs';
import { withBrowser, withTestTls } from '../../test/web/rig.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import { createServer } from 'node:net';
import os from 'node:os';
import path from 'node:path';

const [binary, output] = process.argv.slice(2);
assert.ok(
  binary && output && process.env.BP_TMP,
  'usage: bun web/test/kicad-blood-e2e.mjs <hub test binary> <shots dir> (BP_TMP set)'
);

const DIST = new URL('../dist/', import.meta.url);
const FIXTURES = new URL('../../test/files/fixtures/', import.meta.url);
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-kicad-blood-'));
const home = path.join(temp, 'hub');
const agents = path.join(temp, 'agents');

const HOME_DIR = os.homedir();
const DEFAULT_BOARDS_ROOT = (await fs.stat(path.join(HOME_DIR, 'Documents', 'i2cjak', 'fast-computer-condom')).then(() => true, () => false))
  ? path.join(HOME_DIR, 'Documents', 'i2cjak')
  : path.join(HOME_DIR, 'Documents', 'boards');
const BOARDS_ROOT = process.env.BP_E2E_BOARDS_DIR || DEFAULT_BOARDS_ROOT;
const CANDIDATE_BOARDS = [
  { id: 'fcc', name: 'fast-computer-condom', src: process.env.BP_E2E_BOARD_FCC || path.join(BOARDS_ROOT, 'fast-computer-condom') },
  { id: 'qpp', name: 'Quad_Power_Profiler', src: process.env.BP_E2E_BOARD_QPP || path.join(BOARDS_ROOT, 'Quad_Power_Profiler/boards/quad_power_profiler') },
  { id: 'mvave', name: 'MVAVE_FM1', src: process.env.BP_E2E_BOARD_MVAVE || path.join(BOARDS_ROOT, 'MVAVE_FM1/boards/fm1_main') },
];

async function copyKicadFiles(srcDir, dstDir) {
  await fs.mkdir(dstDir, { recursive: true });
  const entries = await fs.readdir(srcDir, { withFileTypes: true }).catch(() => []);
  let copied = 0;
  for (const e of entries) {
    if (e.isDirectory() && e.name === 'sch') {
      await fs.cp(path.join(srcDir, e.name), path.join(dstDir, e.name), {
        recursive: true,
        filter: async src => {
          const stat = await fs.lstat(src);
          return stat.isDirectory() || (stat.isFile() && src.endsWith('.kicad_sch'));
        },
      });
    }
    if (!e.isFile()) continue;
    if (e.name.startsWith('~') || e.name.endsWith('.lck')) continue;
    if (/\.(kicad_pro|kicad_pcb|kicad_sch|kicad_prl|kicad_sym|fab\.json)$/i.test(e.name)) {
      await fs.copyFile(path.join(srcDir, e.name), path.join(dstDir, e.name));
      copied++;
    }
  }
  return copied;
}

const ONLY_BOARDS = process.env.BP_E2E_ONLY
  ? new Set(process.env.BP_E2E_ONLY.split(',').map((s) => s.trim()).filter(Boolean))
  : null;
const boards = [];
for (const cand of CANDIDATE_BOARDS) {
  if (ONLY_BOARDS && !ONLY_BOARDS.has(cand.id)) continue;
  const dst = path.join(temp, 'boards', cand.id);
  const count = await copyKicadFiles(cand.src, dst);
  if (count > 0) {
    boards.push({ ...cand, dir: dst });
  }
}

if (boards.length === 0) {
  // CI / sandbox fallback using repo fixture
  const dst = path.join(temp, 'boards', 'ecc83');
  await fs.mkdir(dst, { recursive: true });
  for (const ext of ['kicad_pcb', 'kicad_sch', 'kicad_prl']) {
    await fs.copyFile(new URL('plot/ecc83-pp.' + ext, FIXTURES), path.join(dst, 'ecc83-pp.' + ext));
  }
  await fs.writeFile(path.join(dst, 'ecc83-pp.kicad_pro'), '{}');
  boards.push({ id: 'ecc83', name: 'ecc83-pp', dir: dst });
}

await fs.mkdir(agents, { recursive: true });
// A regular KiCad runtime for the hub to find among its installs: Blood's CLI hands it what it cannot do itself
if (process.env.BP_E2E_KICAD) {
  const installs = path.join(temp, '.local/share/backplane/kicad');
  await fs.mkdir(installs, { recursive: true });
  await fs.symlink(process.env.BP_E2E_KICAD, path.join(installs, path.basename(process.env.BP_E2E_KICAD)));
}
const defaultProj = path.join(temp, 'project');
await fs.mkdir(defaultProj, { recursive: true });
await fs.writeFile(path.join(defaultProj, 'ecc83-pp.kicad_pro'), '{}');
await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
await fs.mkdir(output, { recursive: true });
await fs.writeFile(
  path.join(agents, 'claude'),
  '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n',
  { mode: 0o700 }
);

const seedEvents = [];
let ts = Math.floor(Date.now() / 1000) - 60;
for (const b of boards) {
  seedEvents.push({ $: 'ProjectCreated', id: `p-${b.id}`, title: b.name, root: b.dir, at: ts++ });
  seedEvents.push({
    $: 'ThreadCreated',
    id: `t-${b.id}`,
    project: `p-${b.id}`,
    title: `${b.name} Backplane-eCAD E2E`,
    env: 'local',
    branch: '',
    worktree: '',
    provider: 'claude',
    model: '',
    at: ts++,
  });
  seedEvents.push({
    $: 'MessagePosted',
    thread: `t-${b.id}`,
    msg: `m-${b.id}-1`,
    role: 'user',
    text: `Inspect ${b.name} board, schematic, and 3D view.`,
    at: ts++,
  });
}
const seed = path.join(temp, 'seed.jsonl');
await fs.writeFile(seed, seedEvents.map((e) => JSON.stringify(e)).join('\n') + '\n');

const probe = createServer();
probe.listen(0, '127.0.0.1');
await once(probe, 'listening');
const nativePort = probe.address().port;
await new Promise((r) => probe.close(r));

const results = [];
const step = (name, extra = {}) => {
  results.push({ step: name, ok: true, ...extra });
  console.log(JSON.stringify(results.at(-1)));
};
// Playwright's WebKit driver unconditionally injects `<style>body {}</style>` during
// `page.screenshot()` (`shouldToggleStyleSheetToSyncAnimations()`), which trips strict
// `style-src 'self'`. On WebKit, write the visible viewer canvas PNG via `toDataURL()` so
// screenshots are captured without weakening CSP enforcement on the app.
const isWebKit = (process.env.BP_E2E_BROWSER || '').toLowerCase() === 'webkit';
const shot = async (page, name) => {
  const out = path.join(output, name + '.png');
  if (!isWebKit) return page.screenshot({ path: out, caret: 'initial', animations: 'allow' });
  const dataUrl = await page.evaluate(() => {
    const c =
      document.querySelector('[data-testid="viewer-pane"] .bp-studio canvas') ||
      document.querySelector('[data-testid="viewer-pane"] canvas.bp-viewer-canvas') ||
      document.querySelector('canvas');
    if (!c || c.width === 0 || c.height === 0) return '';
    try { return c.toDataURL('image/png'); } catch { return ''; }
  });
  if (dataUrl.startsWith('data:image/png;base64,')) {
    await fs.writeFile(out, Buffer.from(dataUrl.slice('data:image/png;base64,'.length), 'base64'));
  }
};

const REPO_ROOT = new URL('../..', import.meta.url).pathname;
const sexcrandrBin = process.env.BACKPLANE_SEXCRANDR || path.join(HOME_DIR, '.backplane-gpui-dev/sexcrandr/backplane-sexcrandr');
const sexcrandrAssets = process.env.SEXCRANDR_ASSETS_DIR || path.join(HOME_DIR, '.backplane-gpui-dev/sexcrandr/sexcrandr-assets');
const sexcrandrPrep = process.env.BACKPLANE_SEXCRANDR_PREP || path.join(REPO_ROOT, 'deploy/sexcrandr/cli.py');
const hasSexcrandrRuntime =
  (await fs.stat(sexcrandrBin).then((s) => s.isFile(), () => false)) &&
  (await fs.stat(path.join(sexcrandrAssets, 'shaders/pathtrace.wgsl')).then((s) => s.isFile(), () => false)) &&
  (await fs.stat(sexcrandrPrep).then((s) => s.isFile(), () => false));

try {
  await withTestTls(path.join(home, 'browser.sock'), async (tls) => {
    const env = {
      PATH: process.env.PATH,
      HOME: temp,
      XDG_RUNTIME_DIR: temp,
      ...(process.env.KICAD_BLOOD_LIB ? { KICAD_BLOOD_LIB: process.env.KICAD_BLOOD_LIB } : {}),
      TMPDIR: temp,
      BP_TMP: temp,
      BACKPLANE_VAULT_KEYRING: 'file',
      BP_WEB_MASK_FIXTURE: 'kicad-blood-e2e',
      FAKE_LOG: path.join(temp, 'standin.log'),
      BP_WEB_STANDIN: new URL('../../test/tools/claude_standin.ts', import.meta.url).pathname,
      BP_WEB_FIXTURE: temp,
      BACKPLANE_AGENTS: agents,
      BP_WEB_SEED_EVENTS: seed,
      BP_WEB_NATIVE_PORT: String(nativePort),
      BP_WEB_TLS_PORT: String(tls.port),
      BACKPLANE_NO_UPDATE: '1',
      BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9',
      BACKPLANE_KICAD_BLOOD: process.env.BACKPLANE_KICAD_BLOOD || path.join(HOME_DIR, 'Documents/Backplane/kicad-blood'),
      ...(hasSexcrandrRuntime
        ? {
            BACKPLANE_SEXCRANDR: sexcrandrBin,
            SEXCRANDR_ASSETS_DIR: sexcrandrAssets,
            BACKPLANE_SEXCRANDR_PREP: sexcrandrPrep,
            ...(process.env.BACKPLANE_SEXCRANDR_PYTHON
              ? { BACKPLANE_SEXCRANDR_PYTHON: process.env.BACKPLANE_SEXCRANDR_PYTHON }
              : {}),
          }
        : {}),
    };
    const child = spawn(
      binary,
      ['--ignored', '--nocapture', '--exact', 'net::listener::webingress::isolated_browser_hub'],
      { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true }
    );
    const logs = [];
    child.stdout.on('data', (c) => logs.push(c));
    child.stderr.on('data', (c) => logs.push(c));
    const exited = once(child, 'exit');

    try {
      for (let i = 0; !(await fs.stat(path.join(home, 'browser.sock')).then((s) => s.isSocket(), () => false)); ++i) {
        assert.ok(
          child.exitCode === null && i < 400,
          'fixture hub failed to start: ' + Buffer.concat(logs).toString().slice(-2000)
        );
        await Bun.sleep(50);
      }

      const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
      const ws = new WebSocket(`ws://127.0.0.1:${nativePort}/ws?data=1&enc=json`, {
        headers: { Authorization: 'Bearer ' + credential },
      });
      const replies = new Map();
      let next = 0;
      ws.onmessage = (e) => {
        if (typeof e.data === 'string') {
          const f = JSON.parse(e.data);
          if (f.t === 'reply') replies.get(f.id)?.(f);
        }
      };
      await new Promise((res, rej) => {
        ws.onopen = res;
        ws.onerror = () => rej(Error('native connection failed'));
      });
      await Bun.sleep(1000);

      const rpc = async (m, p) => {
        const id = ++next;
        const f = await new Promise((res, rej) => {
          const tm = setTimeout(() => rej(Error(m + ' timed out')), 15000);
          replies.set(id, (resp) => {
            clearTimeout(tm);
            res(resp);
          });
          ws.send(JSON.stringify({ id, m, p }));
        });
        replies.delete(id);
        return f;
      };

      try {
        await withBrowser(tls, async (context, origin) => {
          const webAccess = await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
          assert.equal(webAccess.ok, true, 'enable web access');

          const page = await context.newPage();
          const errors = [];
          page.on('pageerror', (e) => errors.push(e.message));
          await page.addInitScript(() => {
            document.addEventListener('securitypolicyviolation', e => {
              console.warn('CSP source', e.effectiveDirective, e.sourceFile, e.lineNumber, e.columnNumber);
            });
          });
          page.on('console', (m) => {
            if (m.text().startsWith('CSP source ')) console.warn(m.text());
            if (m.type() === 'error' && /Content Security Policy|Refused/.test(m.text())) {
              const { url, lineNumber, columnNumber } = m.location();
              errors.push('csp: ' + m.text() + ' at ' + url + ':' + lineNumber + ':' + columnNumber);
            }
          });
          await page.setViewportSize({ width: 1500, height: 940 });
          await page.goto(origin);
          const tid = (id) => page.getByTestId(id);

          await tid('pair-card').waitFor();
          await tid('pair-name').fill('Backplane-eCAD E2E');
          await tid('pair-request-btn').click();
          await tid('pair-code').waitFor();
          const devPage = await rpc('devices.page', {});
          const row = devPage.result.rows.find(
            (r) => r.label === 'Backplane-eCAD E2E' && r.buttons?.some((b) => b.action === 'device-web-approve')
          );
          await rpc('devices.page.act', row.buttons.find((b) => b.action === 'device-web-approve'));
          await tid('sidebar-list').waitFor();
          step('paired browser session', { browser: process.env.BP_E2E_BROWSER || 'chromium', boards: boards.map((b) => b.name) });

          for (const b of boards) {
            const existingRow = tid(`thread-row-t-${b.id}`);
            if (await existingRow.isVisible().catch(() => false)) {
              await existingRow.click();
            } else {
              await tid(`project-open-p-${b.id}`).hover();
              await tid(`new-thread-p-${b.id}`).click({ force: true });
            }
            await tid('timeline').waitFor({ timeout: 10000 });
            // Wait for top bar breadcrumb to switch to this board's project name
            await page.locator(`header, .bp-topbar`).getByText(b.name, { exact: false }).first().waitFor({ timeout: 10000 }).catch(() => {});
            const pcbRail = page.locator('[data-testid="rail-board"], [data-testid="rail-pcb"]').first();
            await pcbRail.waitFor({ timeout: 10000 });
            if (process.env.BP_E2E_GPUI_TEST) {
              await withDesktopLease({ binary, board: b, env, hubPid: child.pid }, async () => {
                await pcbRail.click();
                const bar = tid('kicad-editor-leasebar');
                try {
                  await bar.waitFor({ timeout: 25000 });
                } catch (error) {
                  await shot(page, b.id + '-lease-failed');
                  console.error(await tid('viewer-pane').innerText());
                  throw error;
                }
                assert.match(await bar.innerText(), /agent:browser-fixture/);
                await shot(page, b.id + '-lease');
                await tid('ke-takeover').click();
                await bar.waitFor({ state: 'hidden', timeout: 20000 });
                await shot(page, b.id + '-takeover');
              });
              step(b.name + ': paired browser takeover confirmed by embedded desktop');
              await tid('viewer-close-btn').first().click();
              continue;
            }
            await pcbRail.click();

            const pane = tid('viewer-pane');
            await pane.waitFor({ timeout: 10000 });
            await pane.locator('canvas.bp-viewer-canvas').first().waitFor({ timeout: 15000 });
            // The live Blood view, not the plot shown while it loads
            const live = pane.locator('[data-testid="kicad-blood-editor"][data-live="1"]');
            await live.waitFor({ timeout: 45000 });
            await Bun.sleep(300);
            const boardText = await fs.readFile(path.join(b.dir, (await fs.readdir(b.dir)).find((f) => f.endsWith('.kicad_pcb'))), 'utf8');
            const stack = boardText.slice(boardText.indexOf('(layers'), boardText.indexOf('(setup'));
            const copper = [...stack.matchAll(/"((?:F|B|In\d+)\.Cu)"/g)].map((m) => m[1]);
            const listed = await tid('kicad-editor-panel').innerText();
            assert.ok(copper.length >= 2, `${b.name}: expected copper layers in the board file`);
            for (const layer of copper) assert.ok(listed.includes(layer), `${b.name}: ${layer} is missing from the layer list`);

            const iconCount = await pane.locator('svg.kicad-icon').count();
            const editorIcons = await pane.locator('.bp-ke-shell svg.kicad-icon').count();
            assert.ok(iconCount > 0, `${b.name}: expected crisp SVG .kicad-icon elements in viewer pane`);
            assert.ok(editorIcons > 0, `${b.name}: expected SVG icons inside KicadWebEditor (.bp-ke-shell)`);
            await shot(page, `${b.id}-01-pcb-editor`);
            step(`${b.name}: 2D PCB + Blood Editor + SVG icons`, { live: true, copper: copper.length, iconCount, editorIcons });

            // Ask a stand-in agent to review two real parts on the open board.
            {
              const pcbAbsPath = path.join(b.dir, (await fs.readdir(b.dir)).find((f) => f.endsWith('.kicad_pcb')));
              const scene = await rpc('kicad.blood.scene', { root: b.dir, path: pcbAbsPath });
              assert.equal(scene.ok, true);
              const parts = scene.result.items.filter(it => it.kind === 1 && (it.ref || it.name));
              const first = parts[0];
              assert.ok(first, 'expected a footprint for the review');
              const distance = it => Math.hypot(it.at_x - first.at_x, it.at_y - first.at_y);
              const far = parts.reduce((a, b) => distance(a) > distance(b) ? a : b);
              const refs = [first, far].map(it => it.ref || it.name);
              const review = {
                nets: ['GND'],
                footprints: refs,
                dim_others: true,
                show_ratsnest: true,
                show_legend: true,
                focus: 'auto',
                sync_editor: true,
                callouts: refs.map(ref => ({ ref, label: 'Check ' + ref })),
              };
              await tid('ke-tab-layers').click();
              // Observe Canvas2D painting without injecting any review state.
              await page.evaluate((labels) => {
                const proto = CanvasRenderingContext2D.prototype;
                const draw = proto.fillText;
                const seen = new Set();
                proto.fillText = function (text, x, y, ...rest) {
                  draw.call(this, text, x, y, ...rest);
                  if (labels.includes(text) && x >= 0 && y >= 0 && x < this.canvas.width && y < this.canvas.height) {
                    seen.add(text);
                    this.canvas.dataset.reviewLabels = String(seen.size);
                    if (seen.size === labels.length) proto.fillText = draw;
                  }
                };
              }, review.callouts.map(c => c.label));
              const call = { name: 'viewer_render', arguments: { path: pcbAbsPath, width: 900, inline: false, review_view: review } };
              const sent = await rpc('message.send', { thread: `t-${b.id}`, text: 'mode:stream mcpcall:' + JSON.stringify(call) });
              assert.equal(sent.ok, true, JSON.stringify(sent));
              const focus = async () => {
                const reply = await rpc('kicad.blood.review_focus', { root: b.dir, path: pcbAbsPath });
                assert.equal(reply.ok, true, JSON.stringify(reply));
                return reply.result;
              };
              const reviewBar = tid('kicad-review-focus-bar');
              try {
                await reviewBar.waitFor({ timeout: 20000 });
              } catch (error) {
                // A missing overlay can start in the agent, the hub or the browser.
                // Capture diagnostics before the temporary hub home is removed.
                const state = await focus().catch(err => ({ error: String(err) }));
                const standin = await fs.readFile(env.FAKE_LOG, 'utf8').catch(() => '');
                const calls = standin.split('\n').filter(line => line.startsWith('MCPCALL viewer_render '));
                console.error('Review Focus timeout', {
                  renderer: calls.at(-1)?.slice(0, 500) ?? 'no viewer_render result',
                  board: b.id,
                  browser: process.env.BP_E2E_BROWSER || 'chromium',
                  hubActive: state?.active,
                  hubError: state?.error,
                  callouts: state?.callouts?.length,
                  pageErrors: errors,
                });
                await shot(page, b.id + '-review-timeout').catch(() => {});
                throw error;
              }
              const active = await focus();
              assert.equal(active.active, true);
              assert.deepEqual(active.callouts, review.callouts);
              await pane.locator('canvas[data-review-labels="2"]').waitFor({ timeout: 5000 });
              const barText = await reviewBar.innerText();
              assert.ok(barText.includes('GND'), `${b.name}: expected GND in the review legend, got ${barText}`);
              await shot(page, `${b.id}-01b-review-focus`);
              await tid('ke-clear-review-focus').click();
              await reviewBar.waitFor({ state: 'hidden', timeout: 5000 });
              for (let i = 0; i < 50 && (await focus()).active; i++) await Bun.sleep(50);
              assert.equal((await focus()).active, false, 'Clear Focus must clear hub state');
              step(`${b.name}: MCP viewer_render → Web Review Focus overlay + callouts + Clear Focus verified`);
            }

            if (process.env.BP_E2E_REVIEW_ONLY) {
              await tid('viewer-close-btn').first().click();
              continue;
            }

            // Switch to Schematic via rail button and verify live root -> child sheet navigation
            const schRail = page.locator('[data-testid="rail-schematic"], [data-testid="rail-sch"]').first();
            if (await schRail.count()) {
              await schRail.click();
              await tid('viewer-pane').getByText('.kicad_sch').first().waitFor({ timeout: 10000 });
              await live.waitFor({ timeout: 45000 });
              await Bun.sleep(300);
              await shot(page, `${b.id}-02-schematic`);
              let childNavigated = null;
              let sheetRowCount = 0;
              const sheetsTab = tid('ke-tab-sheets');
              if (await sheetsTab.count()) {
                await sheetsTab.click();
                const sheetRows = pane.locator('[data-testid="ke-sheet-row"]');
                sheetRowCount = await sheetRows.count();
                if (b.id === 'qpp') {
                  const chRows = pane.locator('[data-testid="ke-sheet-row"][data-sheet-file="channel.kicad_sch"]');
                  const chCount = await chRows.count();
                  assert.ok(chCount >= 4, `QPP: expected 4 channel.kicad_sch sheet instances in Web Sheets tab, got ${chCount}`);
                }
                if (sheetRowCount > 0) {
                  const firstChild = sheetRows.first();
                  const childFile = await firstChild.getAttribute('data-sheet-file');
                  await firstChild.click();
                  await live.waitFor({ timeout: 45000 });
                  await tid('ke-sheet-current').waitFor({ timeout: 10000 }).catch(() => {});
                  await Bun.sleep(300);
                  await shot(page, `${b.id}-02b-child-sheet`);
                  childNavigated = childFile;
                  // Navigate back to root sheet
                  const rootBtn = tid('ke-sheet-root');
                  if (await rootBtn.count()) {
                    await rootBtn.click();
                    await live.waitFor({ timeout: 45000 });
                  }
                }
              }
              step(`${b.name}: schematic canvas + root-to-child sheet navigation`, { sheetRowCount, childNavigated });
            }

            // Switch to 3D tab via rail button and verify SexyRendr mounts AND renders a real 3D frame
            const rail3d = page.locator('[data-testid="rail-3d"]').first();
            if (await rail3d.count()) {
              await rail3d.click();
              let rendered3d = false;
              if (hasSexcrandrRuntime) {
                // the regular view is what opens; SexyRendr is chosen (and then kept for the next board)
                await page.getByTestId('board3d-sexyrendr').click({ timeout: 45000 });
                await pane.locator('.bp-studio').first().waitFor({ timeout: 10000 });
                await page.waitForFunction(
                  () => {
                    const box = document.querySelector('[data-testid="viewer-pane"] .bp-studio');
                    if (!box) return false;
                    const img = box.querySelector('img');
                    if (img && !img.hidden && img.complete && img.naturalWidth > 0) return true;
                    const c = box.querySelector('canvas');
                    if (c && !c.hidden && c.width > 0 && Number(c.dataset.samples || 0) > 0) return true;
                    return false;
                  },
                  null,
                  { timeout: 60000 }
                );
                rendered3d = true;
              } else {
                await Bun.sleep(1000);
              }
              const hasStudio = (await pane.locator('.bp-studio').count()) > 0;
              if (hasSexcrandrRuntime) {
                assert.equal(hasStudio, true, `${b.name}: expected SexyRendr .bp-studio to mount on 3D tab`);
                assert.equal(rendered3d, true, `${b.name}: expected SexyRendr 3D frame to finish rendering`);
              }
              if (!hasSexcrandrRuntime) {
                // Published packages carry no renderer: the tab must end on the plain 3D board, not on a note
                await pane.locator('canvas.bp-viewer-canvas').first().waitFor({ timeout: 45000 });
                assert.equal(await pane.locator('.bp-studio, .bp-board3d-choice:not([hidden])').count(), 0, `${b.name}: expected the plain 3D board without SexyRendr`);
                // and draw something: a blank canvas has one colour
                await page.waitForFunction(() => {
                  const c = document.querySelector('[data-testid="viewer-pane"] canvas.bp-viewer-canvas');
                  if (!c || !c.width) return false;
                  const s = document.createElement('canvas');
                  s.width = s.height = 64;
                  const g = s.getContext('2d');
                  g.drawImage(c, 0, 0, 64, 64);
                  return new Set(new Uint32Array(g.getImageData(0, 0, 64, 64).data.buffer)).size > 20;
                }, null, { timeout: 45000 });
              }
              await shot(page, `${b.id}-03-3d-sexcrandr`);
              step(`${b.name}: 3D tab ${hasSexcrandrRuntime ? "uses SexyRendr" : "falls back to the plain board"}`, { hasStudio, rendered3d, hasSexcrandrRuntime });
            }

            // Close the viewer pane before the heavy RPC edit phase so SexyRendr releases its scene memory.
            const closeBtn = pane.locator('[data-testid="viewer-close-btn"]').first();
            if (await closeBtn.isVisible().catch(() => false)) {
              await closeBtn.click();
              await Bun.sleep(200);
            }

            // Verify live kicad.blood.scene RPC on this board (hard assertions)
            const pcbFile = (await fs.readdir(b.dir)).find((f) => f.endsWith('.kicad_pcb'));
            assert.ok(pcbFile, `${b.name}: expected .kicad_pcb in disposable board dir`);
            const pcbPath = path.join(b.dir, pcbFile);
            const sceneRes = await rpc('kicad.blood.scene', {
              root: b.dir,
              path: pcbPath,
            });
            assert.equal(sceneRes.ok, true, `${b.name}: kicad.blood.scene must succeed`);
            const itemCount = sceneRes.result?.items?.length ?? 0;
            const primCount = sceneRes.result?.primitives?.length ?? 0;
            assert.ok(itemCount > 0 && primCount > 0, `${b.name}: expected non-empty Blood scene (got ${itemCount} items, ${primCount} prims)`);
            step(`${b.name}: kicad.blood.scene RPC`, {
              ok: sceneRes.ok,
              items: itemCount,
              primitives: primCount,
            });

            // A real footprint move on the disposable copy: saved to the file, nothing of the board lost, and undone
            {
              const parts = async () => {
                const text = await fs.readFile(pcbPath, 'utf8');
                return { text, counts: ['(footprint ', '(pad ', '(model ', '(segment', '(via', '(zone'].map((k) => text.split(k).length - 1) };
              };
              const before = await parts();
              const fp = (sceneRes.result?.items ?? []).find((it) => it.kind === 1 && it.uuid);
              assert.ok(fp, `${b.name}: expected a footprint item (kind=1) in Blood scene`);
              const targetXMm = fp.at_x / 1e6 + 0.5;
              const targetYMm = fp.at_y / 1e6;
              const editRes = await rpc('kicad.blood.edit', {
                root: b.dir,
                path: pcbPath,
                ops: [{ move: { id: fp.uuid, at: [targetXMm, targetYMm] } }],
                message: 'E2E Blood live footprint move check',
              });
              assert.equal(editRes.ok, true, `${b.name}: kicad.blood.edit move must succeed: ${JSON.stringify(editRes)}`);
              const afterRes = await rpc('kicad.blood.scene', { root: b.dir, path: pcbPath });
              assert.equal(afterRes.ok, true, `${b.name}: post-edit kicad.blood.scene must succeed`);
              const moved = (afterRes.result?.items ?? []).find((it) => it.uuid === fp.uuid);
              assert.ok(moved, `${b.name}: moved footprint ${fp.uuid} still present`);
              const dxMm = (moved.at_x - fp.at_x) / 1e6;
              assert.ok(Math.abs(dxMm - 0.5) < 0.05, `${b.name}: expected footprint move dx=+0.5mm, got ${dxMm.toFixed(3)}mm`);
              // An engine that cannot refill the pours leaves the edit unsaved and says so; the person's own save then writes it
              const savedWithEdit = editRes.result?.saved !== false;
              if (!savedWithEdit) {
                assert.ok(editRes.result.not_saved, `${b.name}: an unsaved edit must say why`);
                assert.equal((await parts()).text, before.text, `${b.name}: an edit reported unsaved must not have touched the file`);
                const save = await rpc('kicad.blood.edit', { root: b.dir, path: pcbPath, ops: [{ save: true }], message: 'E2E save' });
                assert.equal(save.ok, true, `${b.name}: save must succeed: ${JSON.stringify(save)}`);
              }
              const saved = await parts();
              assert.notEqual(saved.text, before.text, `${b.name}: the move must reach the file`);
              assert.deepEqual(saved.counts, before.counts, `${b.name}: the move must keep every footprint, pad, model, track, via and zone`);
              const flip = await rpc('kicad.blood.edit', { root: b.dir, path: pcbPath, ops: [{ flip: { id: fp.uuid } }], message: 'E2E flip' });
              assert.equal(flip.ok, true, `${b.name}: flip must succeed: ${JSON.stringify(flip)}`);
              const unflip = await rpc('kicad.blood.edit', { root: b.dir, path: pcbPath, ops: [{ undo: true }], message: 'E2E undo flip' });
              assert.equal(unflip.ok, true, `${b.name}: undo of the flip must succeed: ${JSON.stringify(unflip)}`);
              const undo = await rpc('kicad.blood.edit', { root: b.dir, path: pcbPath, ops: [{ undo: true }], message: 'E2E undo' });
              assert.equal(undo.ok, true, `${b.name}: undo must succeed: ${JSON.stringify(undo)}`);
              const back = await rpc('kicad.blood.scene', { root: b.dir, path: pcbPath });
              const home = (back.result?.items ?? []).find((it) => it.uuid === fp.uuid);
              assert.equal(home?.at_x, fp.at_x, `${b.name}: undo must put the footprint back`);
              step(`${b.name}: kicad.blood.edit move saved and undone`, { uuid: fp.uuid, dxMm: Number(dxMm.toFixed(3)), savedWithEdit });
            }

            // Each schematic sheet is read and written only as its own file, also when two are edited at once
            {
              const names = (await fs.readdir(b.dir, { recursive: true })).filter((f) => f.endsWith('.kicad_sch'));
              const rootName = pcbFile.replace('.kicad_pcb', '.kicad_sch');
              const read = async () => Object.fromEntries(await Promise.all(names.map(async (f) => [f, await fs.readFile(path.join(b.dir, f), 'utf8')])));
              const symbols = async (f) => {
                const r = await rpc('kicad.blood.scene', { root: b.dir, path: path.join(b.dir, f) });
                assert.equal(r.ok, true, `${b.name}: the scene of ${f} must load: ${JSON.stringify(r.error)}`);
                return r.result.items.filter((it) => it.uuid && /^[A-Z]+\d+$/.test(it.ref ?? ''));
              };
              const edit = async (f, op) => {
                const r = await rpc('kicad.blood.edit', { root: b.dir, path: path.join(b.dir, f), ops: [op], message: 'E2E sheet' });
                assert.equal(r.ok, true, `${b.name}: ${JSON.stringify(op)} on ${f}: ${JSON.stringify(r.error)}`);
              };
              const changed = async (before, expected, what) => {
                const now = await read();
                assert.deepEqual(names.filter((f) => now[f] !== before[f]).sort(), [...expected].sort(), `${b.name}: files changed by ${what}`);
                return now;
              };
              const wire = { add: { wire: [[10.16, 10.16], [20.32, 10.16]] } };
              let files = await read();
              const sheets = [];
              for (const f of names) {
                for (const [, child] of files[f].matchAll(/"Sheetfile" "([^"]+)"/g)) {
                  assert.ok(names.includes(path.join(path.dirname(f), child)), `Missing sheet ${child} in ${f}`);
                }
                const sym = (await symbols(f))[0];
                if (sym && sheets.length < 3) sheets.push([f, sym]);
              }
              for (const [f, sym] of sheets) {
                await edit(f, { move: { ref: sym.ref, at: [sym.at_x / 1e6 + 2.54, sym.at_y / 1e6] } });
                files = await changed(files, [f], `moving ${sym.ref} on ${f}`);
                assert.equal((await symbols(f)).find((it) => it.uuid === sym.uuid)?.at_x, sym.at_x + 2540000, `${b.name}: ${sym.ref} moved`);
                await edit(f, { undo: true });
                assert.equal((await symbols(f)).find((it) => it.uuid === sym.uuid)?.at_x, sym.at_x, `${b.name}: ${sym.ref} back after undo`);
                await edit(f, { save: true });
                files = await read();
              }
              const other = sheets.map(([f]) => f).find((f) => f !== rootName);
              if (b.id === 'fcc') assert.equal(other, path.join('sch', 'USB_Output.kicad_sch'));
              if (other) {
                await Promise.all([edit(rootName, wire), edit(other, wire)]);
                await changed(files, [rootName, other], 'two edits at once');
              }
              // An agent's kicad_edit finds a sub-sheet's part from the root's path, and writes it there
              const part = sheets.find(([f]) => f === other)?.[1].ref;
              if (part) {
                files = await read();
                const call = { name: 'kicad_edit', arguments: { path: path.join(b.dir, rootName), ops: [{ set: part, value: 'E2E-AGENT' }] } };
                const sent = await rpc('message.send', { thread: `t-${b.id}`, text: 'mode:stream mcpcall:' + JSON.stringify(call) });
                assert.equal(sent.ok, true, JSON.stringify(sent));
                for (let i = 0; i < 100 && !(await fs.readFile(path.join(b.dir, other), 'utf8')).includes('"E2E-AGENT"'); ++i) await Bun.sleep(200);
                files = await changed(files, [other], `an agent setting ${part}`);
                assert.ok(files[other].includes('"E2E-AGENT"'), `${b.name}: the agent's value for ${part} is in ${other}`);
              }
              step(`${b.name}: schematic sheets edited only in their own files`, { sheets: sheets.map(([f, s]) => `${f}:${s.ref}`), atOnce: other ?? null, agent: part ?? null });
            }
          }

          assert.deepEqual(errors, [], 'no browser page/CSP errors');
          step('zero page/CSP errors');
        });
      } finally {
        ws.close();
      }
    } catch (e) {
      const said = Buffer.concat(logs).toString().split('\n').filter((l) => /kicad|sexy|sexc|blood|error/i.test(l));
      console.error('hub log:\n' + said.slice(-25).join('\n'));
      throw e;
    } finally {
      try { process.kill(-child.pid, 'SIGTERM'); } catch {}
      await Promise.race([exited, Bun.sleep(3000)]);
      try { process.kill(-child.pid, 'SIGKILL'); } catch {}
    }
  });
} finally {
  try { await fs.rm(temp, { recursive: true, force: true }); } catch {}
}
