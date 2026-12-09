// Real screenshots of the web Files page (files-explorer.ts): the tree with git badges and its context menu, the CodeMirror editor dirty with
// Find/Replace open, a git Diff, a large CSV BOM sorted, rendered Markdown, a picture, a PDF and a video; dark and light. It also checks, through
// the real hub, that Save writes the file, a stale Save is refused as a conflict, Duplicate and Move to Trash act on disk, and the drag-out
// payload the browser carries (DownloadURL / text/uri-list) downloads the file's bytes.
//   BP_TMP=<scratch> bun scripts/web-files-shots.mjs <hub test executable> <output directory>
// The hub is test/web's disposable one (net::listener::webingress::isolated_browser_hub); build it with `cargo test --bin backplane-hub --no-run`.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from '../test/web/rig.mjs';
import { installVoiceStandin } from '../test/web/voice.mjs';

const RUST = `//! Motor controller firmware: PWM, current sense and the fault latch.
use core::sync::atomic::{AtomicU32, Ordering};

/// Duty cycle in 1/1000ths, clamped to the safe range.
pub const MAX_DUTY: u32 = 950;
static FAULTS: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State { Idle, Running { duty: u32 }, Fault(&'static str) }

pub fn step(state: State, current_ma: u32) -> State {
    match state {
        State::Running { duty } if current_ma > 4_200 => {
            FAULTS.fetch_add(1, Ordering::Relaxed);
            State::Fault("over-current")
        }
        State::Running { duty } => State::Running { duty: duty.min(MAX_DUTY) },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trips_on_over_current() {
        assert_eq!(step(State::Running { duty: 500 }, 5_000), State::Fault("over-current"));
    }
}
`;
const README = `# Motor driver board

A 3-phase BLDC driver for the **gimbal** axis: STM32G4, DRV8316 and a 24 V input.

## Files

| Folder | What |
| --- | --- |
| \`boards/driver\` | KiCad project (rev B) |
| \`firmware/\` | Rust firmware, \`cargo build --release\` |
| \`mfg/\` | BOM, positions, Gerbers |

## Bring-up checklist

- [x] 24 V rail current-limited to 200 mA
- [ ] Check the gate drive waveform on phase A
- [ ] Run \`cargo test\` on the fault latch

> The fault latch trips at **4.2 A**: see \`firmware/src/motor.rs\`.

\`\`\`sh
probe-rs run --chip STM32G431CBUx target/thumbv7em-none-eabihf/release/driver
\`\`\`
`;

function bom(n) {
  const kinds = [['R', 'Resistor', ['10k', '4.7k', '100', '1k', '220', '47k', '2.2k', '0']], ['C', 'Capacitor', ['100nF', '4.7uF', '10uF', '1uF', '22pF', '47uF']], ['U', 'IC', ['STM32G431CBU6', 'DRV8316', 'TPS62933', 'INA240A2']], ['D', 'Diode', ['SS34', 'BAT54', 'LED green']], ['Q', 'MOSFET', ['AO3400', 'BSC0902NS']]];
  const rows = ['Reference,Value,Footprint,Description,Qty,MPN,Unit price'];
  for (let i = 0; i < n; i++) {
    const [p, d, vals] = kinds[i % kinds.length];
    const v = vals[(i * 7) % vals.length];
    rows.push(`${p}${Math.floor(i / kinds.length) + 1},${v},${p === 'U' ? 'Package_QFN:QFN-48' : p === 'C' ? 'Capacitor_SMD:C_0402_1005Metric' : 'Resistor_SMD:R_0402_1005Metric'},"${d}, ${v}",${1 + (i % 4)},${p}${1000 + i * 13},${(0.002 + (i % 17) * 0.011).toFixed(4)}`);
  }
  return rows.join('\n') + '\n';
}

async function fixture(temp) {
  const project = path.join(temp, 'project');
  const models = new URL('../test/files/fixtures/', import.meta.url);
  const mk = (...p) => fs.mkdir(path.join(project, ...p), { recursive: true });
  await mk('mech'); await mk('firmware', 'src', 'drivers', 'pwm'); await mk('mfg'); await mk('docs', 'datasheets'); await mk('renders');
  for (const extension of ['kicad_pcb', 'kicad_sch', 'kicad_prl']) await fs.copyFile(new URL('plot/ecc83-pp.' + extension, models), path.join(project, 'ecc83-pp.' + extension));
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  await fs.copyFile(new URL('mesh/bracket.step', models), path.join(project, 'mech', 'bracket.step'));
  await fs.writeFile(path.join(project, 'README.md'), README);
  await fs.writeFile(path.join(project, 'firmware', 'src', 'motor.rs'), RUST);
  await fs.writeFile(path.join(project, 'firmware', 'src', 'drivers', 'pwm', 'timer_configuration_for_the_three_phase_center_aligned_mode.rs'), '// center-aligned PWM\npub fn arr(f_pwm: u32) -> u32 { 170_000_000 / (2 * f_pwm) }\n');
  await fs.writeFile(path.join(project, 'firmware', 'Cargo.toml'), '[package]\nname = "driver"\nversion = "0.3.0"\nedition = "2021"\n\n[dependencies]\ncortex-m = "0.7"\n');
  await fs.writeFile(path.join(project, 'mfg', 'bom.csv'), bom(2400));
  await fs.writeFile(path.join(project, 'docs', 'bring-up.md'), '# Bring-up\n\nSee README.\n');
  execFileSync('convert', ['-size', '960x640', 'gradient:#1e3a5f-#0d1b2a', '-fill', '#5fb3ff', '-draw', 'circle 480,320 480,140', '-fill', 'white', '-pointsize', '44', '-gravity', 'center', '-annotate', '0', 'render 01', path.join(project, 'renders', 'turntable-01.png')]);
  execFileSync('convert', ['-size', '612x792', 'xc:white', '-fill', '#222', '-pointsize', '28', '-annotate', '+60+100', 'DRV8316 datasheet', '-pointsize', '14', '-annotate', '+60+140', '3-phase smart gate driver, page 1', 'page1.png'], { cwd: temp });
  execFileSync('convert', ['-size', '612x792', 'xc:white', '-fill', '#222', '-pointsize', '18', '-annotate', '+60+100', 'Page 2: pin configuration', 'page2.png'], { cwd: temp });
  // pages drawn as PNG and joined into a PDF (ImageMagick here may not read PDFs, only write them)
  execFileSync('convert', [path.join(temp, 'page1.png'), path.join(temp, 'page2.png'), path.join(project, 'docs', 'datasheets', 'drv8316.pdf')]);
  execFileSync('ffmpeg', ['-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc=size=640x360:rate=24', '-t', '3', '-pix_fmt', 'yuv420p', path.join(project, 'renders', 'turntable.mp4')]);
  // a repository, then work on top: one file changed, one new, one ignored
  const git = (...a) => execFileSync('git', a, { cwd: project, env: { ...process.env, GIT_AUTHOR_NAME: 'f', GIT_AUTHOR_EMAIL: 'f@x', GIT_COMMITTER_NAME: 'f', GIT_COMMITTER_EMAIL: 'f@x' } });
  await fs.writeFile(path.join(project, '.gitignore'), 'target/\n');
  git('init', '-q'); git('add', '-A'); git('commit', '-qm', 'rev B');
  await fs.writeFile(path.join(project, 'firmware', 'src', 'motor.rs'), RUST.replace('4_200', '4_500').replace('pub const MAX_DUTY: u32 = 950;', 'pub const MAX_DUTY: u32 = 940;\n/// Dead time between the high and low side, ns.\npub const DEAD_TIME_NS: u32 = 120;'));
  await fs.writeFile(path.join(project, 'docs', 'notes-from-the-thermal-test-on-the-bench.md'), '# Thermal\n\n68 °C at 3 A after 10 minutes.\n');
  await mk('firmware', 'target'); await fs.writeFile(path.join(project, 'firmware', 'target', 'build.log'), 'ok\n');
  return project;
}

async function main(binary, output) {
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun scripts/web-files-shots.mjs <hub test executable> <output directory>');
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-files-'));
  const agents = path.join(temp, 'agents');
  const home = path.join(temp, 'hub');
  const probe = createServer(); probe.listen(0, '127.0.0.1'); await once(probe, 'listening');
  const nativePort = probe.address().port; await new Promise(r => probe.close(r));
  const project = await fixture(temp);
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now())); // the fixture hub's pairing clock (net/pairing.rs)
  await fs.mkdir(agents); await fs.mkdir(output, { recursive: true });
  const trashDir = path.join(temp, 'trash');
  const standin = new URL('../test/tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
  const checks = []; const errors = [];
  const check = (name, ok, detail = '') => { checks.push({ name, ok: !!ok, detail }); console.log((ok ? 'ok   ' : 'FAIL ') + name + (detail ? ' — ' + detail : '')); };
  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { BACKPLANE_VOICE_BIN: await installVoiceStandin(temp), PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'fixture-mask-files', BP_STREAM_N: '3', BP_STREAM_MS: '100',
        BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9', BACKPLANE_TRASH_DIR: trashDir, BACKPLANE_OPEN: 'true' };
      // BP_WEB_FAR_HUB: this hub is "Desk", paired at the end with a second real hub "Bench" (see the remote stage below)
      if (process.env.BP_WEB_FAR_HUB) Object.assign(env, { BACKPLANE_NAME: 'Desk', BACKPLANE_URL: 'http://127.0.0.1:' + nativePort, BACKPLANE_VAULT_KEYRING: 'file' });
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
      const logs = []; for (const s of [child.stdout, child.stderr]) s.on('data', c => logs.push(c));
      const exited = once(child, 'exit');
      try {
        for (let i = 0; ; ++i) {
          if (await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)) break;
          if (child.exitCode !== null || i >= 600) throw Error('fixture hub failed to start:\n' + Buffer.concat(logs).toString().slice(-2000));
          await Bun.sleep(50);
        }
        const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
        const replies = new Map(); let next = 0;
        ws.onmessage = e => { if (typeof e.data !== 'string') return; const f = JSON.parse(e.data); if (f.t === 'reply') replies.get(f.id)?.(f); };
        console.error('dialing'); await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error('native connection failed')); setTimeout(() => rej(Error('native connection timed out')), 15000); });
        const rpc = (m, p) => new Promise((res, rej) => { const id = ++next; const timer = setTimeout(() => { replies.delete(id); rej(Error(m + ' timed out')); }, 15000);
          replies.set(id, f => { clearTimeout(timer); replies.delete(id); f.ok ? res(f.result) : rej(Error(m + ': ' + JSON.stringify(f.error))); }); ws.send(JSON.stringify({ id, m, p })); });
        console.error('hub up');
        try {
          await withBrowser(tls, async (context, origin) => {
            await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
            const page = await context.newPage();
            // BP_WEB_LIVE_DIST=1: the page's /assets/* from this tree's web/dist instead of the copy built into the hub (fast iteration only;
            // evidence runs leave it unset, so the bytes shot are the ones the hub ships)
            if (process.env.BP_WEB_LIVE_DIST) {
              const dist = new URL('../web/dist/assets/', import.meta.url).pathname;
              await page.route(/\/assets\/(app|editor)\.js$|\/assets\/style\.css$/, async route => {
                const name = new URL(route.request().url()).pathname.split('/').pop();
                await route.fulfill({ body: await fs.readFile(path.join(dist, name)), contentType: name.endsWith('.css') ? 'text/css' : 'application/javascript' });
              });
            }
            page.on('pageerror', e => errors.push(String(e).split('\n')[0]));
            page.on('console', m => { if (m.type() === 'error' || m.type() === 'warning') console.error('console', m.type(), m.text().slice(0, 300)); });
            const id = t => page.getByTestId(t);
            await page.setViewportSize({ width: 1440, height: 900 });
            console.error('pairing'); await page.goto(origin);
            await id('pair-name').fill('Files shots');
            await id('pair-request-btn').click();
            await id('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.buttons?.some(b => b.action === 'device-web-approve'));
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await id('sidebar-list').waitFor(); console.error('paired');
            const openThread = async () => {
              const r = id('thread-row-t1');
              if (!await r.isVisible().catch(() => false)) await id('section-toggle-quiet').click({ timeout: 3000 }).catch(() => {});
              await r.click({ timeout: 3000 }).catch(() => {});
            };
            const shot = async name => { await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))); await page.screenshot({ path: path.join(output, name + '.png') }); console.error('shot ' + name); };
            const tree = () => page.locator('.bp-fx-tree');
            const rowOf = p => page.locator(`.bp-fx-row[data-path="${p}"]`);
            const openFiles = async () => {
              await openThread(); await id('timeline').waitFor();
              if (!await page.locator('.bp-fx').isVisible().catch(() => false)) await id('rail-files').click({ timeout: 5000 });
              await page.locator('.bp-fx-row').first().waitFor({ timeout: 10000 });
              await page.waitForTimeout(600);
            };
            const expand = async p => { const r = rowOf(p); if ((await r.getAttribute('aria-expanded')) !== 'true') await r.click(); await page.waitForTimeout(250); };

            for (const theme of ['dark', 'light']) {
              await page.evaluate(t => localStorage.setItem('bp.theme.pref', t), theme);
              await page.evaluate(() => localStorage.setItem('bp.fx.side', '290'));
              await page.reload(); await id('sidebar-list').waitFor();
              await openFiles();
              // (a) nested tree, badges and the context menu
              for (const p of ['firmware', 'firmware/src', 'firmware/src/drivers', 'firmware/src/drivers/pwm', 'docs', 'mfg']) await expand(p);
              await rowOf('firmware/src/motor.rs').click({ button: 'right' });
              await page.locator('.bp-fx-menu').waitFor();
              await shot(`${theme}-a-tree-menu`);
              await page.keyboard.press('Escape');
              // (b) code: syntax colours, dirty, Find/Replace
              await rowOf('firmware/src/motor.rs').click();
              await page.locator('.cm-content').waitFor({ timeout: 10000 });
              await page.locator('.cm-content').click({ position: { x: 300, y: 60 } });
              await page.keyboard.press('End'); await page.keyboard.type('  // tuned on the bench');
              await page.keyboard.press(process.platform === 'darwin' ? 'Meta+f' : 'Control+f');
              await page.keyboard.type('duty');
              await page.waitForTimeout(300);
              await shot(`${theme}-b-editor-dirty-find`);
              // Diff: side by side against the last commit
              await page.locator('.bp-fx-segb', { hasText: 'Split' }).click();
              await page.waitForTimeout(700);
              await shot(`${theme}-b2-editor-diff-split`);
              await page.locator('.bp-fx-segb', { hasText: 'Diff' }).click();
              await page.waitForTimeout(500);
              await shot(`${theme}-b3-editor-diff-inline`);
              await page.locator('.bp-fx-segb', { hasText: 'Edit' }).click();
              if (theme === 'dark') {
                // Save through the hub, then a write behind the editor's back makes the next Save a conflict
                await page.locator('.cm-content').click();
                await page.keyboard.press('Control+s');
                await page.waitForTimeout(800);
                const disk = await fs.readFile(path.join(project, 'firmware/src/motor.rs'), 'utf8');
                check('Ctrl+S writes the edit to disk', disk.includes('// tuned on the bench'));
                check('the tab is clean after a save', !(await page.locator('.bp-fx-tab.is-active .bp-fx-tx.is-dirty').count()));
                await page.keyboard.type(' (v2)');
                await fs.writeFile(path.join(project, 'firmware/src/motor.rs'), disk + '\n// an agent wrote this\n');
                await page.keyboard.press('Control+s');
                await page.locator('.bp-fx-conflict:not([hidden])').waitFor({ timeout: 5000 });
                check('a save over a newer file on disk is refused as a conflict', (await fs.readFile(path.join(project, 'firmware/src/motor.rs'), 'utf8')).includes('an agent wrote this'));
                await shot(`${theme}-b4-save-conflict`);
                await page.locator('.bp-fx-conflict button', { hasText: 'Reload' }).click();
                await page.waitForTimeout(400);
              }
              // (c) the CSV BOM: 2400 rows, sorted by value
              await rowOf('mfg/bom.csv').click();
              await page.locator('.bp-fx-gh').nth(1).waitFor();
              await page.locator('.bp-fx-gh').nth(1).click();
              await page.waitForTimeout(300);
              await shot(`${theme}-c-csv-bom-sorted`);
              // (d) Markdown, picture, PDF, video
              await rowOf('README.md').click(); await page.locator('.bp-fx-mdart').waitFor(); await shot(`${theme}-d-markdown`);
              await expand('renders');
              await rowOf('renders/turntable-01.png').click(); await page.waitForTimeout(900); await shot(`${theme}-d2-image`);
              await expand('docs/datasheets');
              await rowOf('docs/datasheets/drv8316.pdf').click(); await page.waitForTimeout(2500); await shot(`${theme}-d3-pdf`);
              await rowOf('renders/turntable.mp4').click(); await page.waitForTimeout(1500); await shot(`${theme}-d4-video`);
              await rowOf('ecc83-pp.kicad_pcb').click(); await page.waitForTimeout(400); await shot(`${theme}-d5-board-handoff`);
              // fuzzy filter
              await page.locator('.bp-fx-filter').first().fill('mtrs');
              await page.waitForTimeout(500);
              await shot(`${theme}-e-fuzzy-filter`);
              await page.locator('.bp-fx-filter').first().fill('');
            }
            // the explorer's writes, through the real hub
            await rowOf('mfg/bom.csv').click({ button: 'right' }); await page.locator('.bp-fx-mi[data-id="duplicate"]').click(); await page.waitForTimeout(700);
            check('Duplicate makes "bom copy.csv" on disk', await fs.stat(path.join(project, 'mfg', 'bom copy.csv')).then(() => true, () => false));
            await rowOf('mfg/bom copy.csv').click({ button: 'right' }); await page.locator('.bp-fx-mi[data-id="trash"]').click();
            await page.locator('.bp-fx-confirm:not([hidden])').waitFor();
            await shot('dark-f-trash-confirm');
            await page.locator('.bp-fx-confirm button', { hasText: 'Move to Trash' }).click(); await page.waitForTimeout(700);
            check('Move to Trash takes it out of the project into the Trash', !await fs.stat(path.join(project, 'mfg', 'bom copy.csv')).then(() => true, () => false) && await fs.stat(path.join(trashDir, 'bom copy.csv')).then(() => true, () => false));
            // Reveal reaches the hub's OS opener (files/scripts/file_reveal.sh); this fixture hub runs with no desktop, so its answer is that one
            await rowOf('README.md').click({ button: 'right' }); await page.locator('.bp-fx-mi[data-id="reveal"]').click(); await page.waitForTimeout(800);
            const said = await page.locator('.bp-fx-toast').textContent();
            check('Reveal runs the hub machine\'s opener (headless here: it says so)', /No desktop on this machine|file manager/.test(said || ''), said);
            // drag-out: what the browser carries is a URL that downloads the file's bytes
            const payload = await page.evaluate(() => {
              const r = document.querySelector('.bp-fx-row[data-path="README.md"]'); const dt = new DataTransfer();
              r.dispatchEvent(new DragEvent('dragstart', { dataTransfer: dt, bubbles: true }));
              return { dl: dt.getData('DownloadURL'), uri: dt.getData('text/uri-list'), text: dt.getData('text/plain') };
            });
            check('drag-out carries DownloadURL, uri-list and the path', payload.dl.startsWith('application/octet-stream:README.md:') && payload.text === 'README.md', JSON.stringify(payload));
            const bytes = await page.evaluate(async u => (await fetch(u, { credentials: 'same-origin' })).text(), payload.uri);
            check('the dragged URL downloads the file', bytes === await fs.readFile(path.join(project, 'README.md'), 'utf8'));
            // BP_WEB_FAR_HUB=<hub binary>: a linked machine's project. A second real hub ("Bench") owns it and this one pairs with it over signed
            // peering (machines.code / pair / approve, the view socket through test/e2e/presence/rpc.py); its thread is opened here and its Files
            // tab drawn over the link: Reveal and Open with Default App greyed `remote`, its folders opened in place, a file opened from inside.
            if (process.env.BP_WEB_FAR_HUB) {
              const farHome = path.join(temp, 'bench', 'hub'), farProj = path.join(temp, 'bench', 'proj');
              await fs.mkdir(path.join(farProj, 'firmware', 'src'), { recursive: true }); await fs.mkdir(farHome, { recursive: true }); await fs.mkdir(path.join(temp, 'bench', 'fh'), { recursive: true });
              await fs.writeFile(path.join(farProj, 'README.md'), '# Motor driver board\n\nOn the bench machine.\n');
              await fs.writeFile(path.join(farProj, 'firmware', 'src', 'motor.rs'), 'pub const TRIP_MA: u32 = 4_200;\n');
              const probe2 = createServer(); probe2.listen(0, '127.0.0.1'); await once(probe2, 'listening'); const farPort = probe2.address().port; await new Promise(r => probe2.close(r));
              const bench = spawn(process.env.BP_WEB_FAR_HUB, ['--home', farHome, '--port', String(farPort), '--host', '127.0.0.1', '--no-tailscale', '--foreground'], { cwd: farProj, detached: true, stdio: 'ignore',
                env: { PATH: process.env.PATH, HOME: path.join(temp, 'bench', 'fh'), TMPDIR: temp, BACKPLANE_NAME: 'Bench', BACKPLANE_URL: 'http://127.0.0.1:' + farPort, BACKPLANE_AGENTS: agents, BACKPLANE_NO_UPDATE: '1', BACKPLANE_VAULT_KEYRING: 'file', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9', BP_WEB_STANDIN: standin } });
              try {
                for (let i = 0; !(await fs.stat(path.join(farHome, 'token')).then(st => st.size > 0, () => false)); ++i) { if (i > 300) throw Error('Bench did not start'); await Bun.sleep(100); }
                await Bun.sleep(1500);
                const helper = new URL('../test/e2e/presence/rpc.py', import.meta.url).pathname;
                const call = (port, tok, m, p = {}) => JSON.parse(execFileSync('python3', ['-I', helper, 'http://127.0.0.1:' + port, tok, m, JSON.stringify(p)], { encoding: 'utf8' }).trim());
                const farTok = (await fs.readFile(path.join(farHome, 'token'), 'utf8')).trim();
                call(farPort, farTok, 'setting.set', { key: 'onboard.done', value: '1' });
                const pa = call(farPort, farTok, 'project.add', { path: farProj, title: 'Motor driver (Bench)' }); const ta = pa.thread ?? pa.result?.thread;
                call(farPort, farTok, 'thread.rename', { thread: ta, title: 'Driver bring-up on Bench' });
                call(farPort, farTok, 'turn.start', { thread: ta, text: 'Look at the README' }); await Bun.sleep(500); // a thread with a turn: the linked machine's sidebar shows it
                const code = call(farPort, farTok, 'machines.code').code;
                const pair = call(nativePort, credential, 'machines.pair', { address: 'http://127.0.0.1:' + farPort, code });
                let req; for (let i = 0; i < 80 && !req; ++i) { req = (call(farPort, farTok, 'machines.requests').requests ?? [])[0]; if (!req) await Bun.sleep(150); }
                assert.ok(req, 'the pairing request never reached Bench');
                call(farPort, farTok, 'machines.approve', { request: req.id });
                let linked = false; for (let i = 0; i < 80 && !linked; ++i) { linked = call(nativePort, credential, 'machines.attempt', { attempt: pair.attempt }).state === 'linked'; if (!linked) await Bun.sleep(150); }
                check('Desk and Bench are linked over signed peering', linked);
                for (let i = 0; i < 80; ++i) { const ms = call(nativePort, credential, 'mesh.machines', { refresh: true }).machines ?? []; if (ms.some(x => x.name === 'Bench' && x.projects?.length)) break; await Bun.sleep(250); }
                await page.reload(); await id('sidebar-list').waitFor();
                const far = page.locator('[data-testid^="thread-row-"][data-testid*="~"]').first();
                // the linked machine's project, unfolded, shows its thread
                for (let i = 0; i < 40 && !await far.isVisible().catch(() => false); ++i) {
                  await page.locator('[data-testid^="project-fold-"][data-testid*="~"]').first().click({ timeout: 500 }).catch(() => {});
                  await page.waitForTimeout(600);
                  if (!await far.isVisible().catch(() => false)) await id('section-toggle-quiet').click({ timeout: 500 }).catch(() => {});
                }
                // the web sidebar may list the linked project before its threads: a new thread there (its +, a thread.create on Bench) opens on that project
                if (await far.isVisible().catch(() => false)) await far.click();
                else {
                  await page.locator('[data-testid^="new-thread-"][data-testid*="~"]').first().click(); await page.waitForTimeout(5000);
                  // the thread made there comes back over the link: opened again from its row once it has
                  await page.reload(); await id('sidebar-list').waitFor();
                  for (let i = 0; i < 30 && !await far.isVisible().catch(() => false); ++i) { await page.locator('[data-testid^="project-fold-"][data-testid*="~"]').first().click({ timeout: 500 }).catch(() => {}); await page.waitForTimeout(700); }
                  await far.click();
                }
                await id('timeline').waitFor({ timeout: 20000 }).catch(() => {});
                if (process.env.BP_WEB_DEBUG) await shot('light-g-remote-debug');
                if (!await page.locator('.bp-fx').isVisible().catch(() => false)) await id('rail-files').click({ timeout: 5000 });
                await rowOf('README.md').waitFor({ timeout: 20000 }); await page.waitForTimeout(800);
                await rowOf('README.md').click({ button: 'right' }); await page.locator('.bp-fx-menu').waitFor();
                const dis = await page.locator('.bp-fx-menu .bp-fx-mi[data-id="reveal"]').isDisabled();
                check('on a linked machine Reveal is greyed (a file there has no window here)', dis);
                await shot('light-g-remote-menu');
                await page.keyboard.press('Escape');
                await expand('firmware'); await rowOf('firmware/src').waitFor({ timeout: 15000 }); await expand('firmware/src');
                await rowOf('firmware/src/motor.rs').waitFor({ timeout: 15000 }); await rowOf('firmware/src/motor.rs').click();
                await page.locator('.cm-content').first().waitFor({ timeout: 20000 }); await page.waitForTimeout(800);
                check('a linked machine\'s file opens in the editor from inside its tree', (await page.locator('.cm-content').first().innerText()).includes('TRIP_MA'));
                await shot('light-g2-remote-tree-file');
              } finally { try { process.kill(-bench.pid, 'SIGTERM'); } catch {} }
            }
          });
        } finally { ws.close(); }
      } finally {
        if (child.pid && child.exitCode === null) process.kill(-child.pid, 'SIGTERM');
        await exited;
      }
    });
  } finally {
    await fs.writeFile(path.join(output, 'checks.json'), JSON.stringify({ checks, errors }, null, 1));
    await fs.rm(temp, { recursive: true, force: true });
  }
  if (errors.length) console.error('page errors: ' + [...new Set(errors)].join('; '));
  const failed = checks.filter(c => !c.ok).length;
  console.log(`web-files-shots: ${checks.length - failed}/${checks.length} checks passed, shots in ${output}`);
  if (failed || errors.length) process.exitCode = 1;
}

if (import.meta.main) await main(...process.argv.slice(2));
