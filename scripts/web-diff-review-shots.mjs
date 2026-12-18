// The web Diff page, driven in a real browser against a real hub on a messy diff (test/e2e/diff_review_fixture.py), with screenshots:
// unified and two columns, long lines, picked lines, the comment box, a pending and a sent comment, a Discard that asks, a hunk staged
// from the Unstaged scope, the Staged scope, the review sent, and a phone's width. It also checks through git itself that staging a hunk
// changed the index and nothing else, that a refused Discard changed nothing, and that the review reached the thread as one message.
//   BP_TMP=<scratch> bun scripts/web-diff-review-shots.mjs <hub test executable> <output directory>
// The hub is test/web's disposable one (net::listener::webingress::isolated_browser_hub); build it with `cargo test --bin backplane-hub --no-run`.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { withBrowser, withTestTls } from '../test/web/rig.mjs';
import { installVoiceStandin } from '../test/web/voice.mjs';

const MOTOR = 'firmware/src/motor.rs';

async function main(binary, output) {
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun, 'usage: BP_TMP=… bun scripts/web-diff-review-shots.mjs <hub test executable> <output directory>');
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-diff-'));
  const agents = path.join(temp, 'agents');
  const home = path.join(temp, 'hub');
  const project = path.join(temp, 'project');
  const probe = createServer(); probe.listen(0, '127.0.0.1'); await once(probe, 'listening');
  const nativePort = probe.address().port; await new Promise(r => probe.close(r));
  // what the fixture hub expects in its project, committed so that it is no part of the diff
  await fs.mkdir(project, { recursive: true });
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  await fs.writeFile(path.join(project, 'sample.txt'), 'Backplane fixture');
  execFileSync('python3', ['-I', new URL('../test/e2e/diff_review_fixture.py', import.meta.url).pathname, project, 't1']);
  const git = (...a) => execFileSync('git', a, { cwd: project, encoding: 'utf8' });
  const now = Math.floor(Date.now() / 1000);
  const events = [
    { $: 'ProjectCreated', id: 'p1', title: 'motor-driver', root: project, at: now - 7200 },
    { $: 'ThreadCreated', id: 't1', project: 'p1', title: 'Raise the over-current limit', env: 'local', branch: '', worktree: '', provider: 'claude', model: '', at: now - 3600 },
    { $: 'MessagePosted', thread: 't1', msg: 'm1', role: 'user', text: 'Raise the over-current trip to 4.5 A, add dead time, and show the limits on the bench panel.', at: now - 3500 },
    { $: 'MessagePosted', thread: 't1', msg: 'm2', role: 'assistant', text: 'Done: the limit is a named constant now, the bridge has 120 ns of dead time, and the panel shows each rail\'s range.', at: now - 600 },
  ];
  await fs.writeFile(path.join(temp, 'events.jsonl'), events.map(e => JSON.stringify(e)).join('\n') + '\n');
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
  await fs.mkdir(agents); await fs.mkdir(output, { recursive: true });
  const standin = new URL('../test/tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
  const checks = []; const errors = [];
  const check = (name, ok, detail = '') => { checks.push({ name, ok: !!ok, detail }); console.log((ok ? 'ok   ' : 'FAIL ') + name + (detail ? ' — ' + detail : '')); };
  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { BACKPLANE_VOICE_BIN: await installVoiceStandin(temp), PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file', BP_WEB_MASK_FIXTURE: 'fixture-mask-diff', BP_STREAM_N: '3', BP_STREAM_MS: '100',
        BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BP_WEB_SEED_EVENTS: path.join(temp, 'events.jsonl'), BACKPLANE_AGENTS: agents, BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9', BACKPLANE_TRASH_DIR: path.join(temp, 'trash'), BACKPLANE_OPEN: 'true' };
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
        await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error('native connection failed')); setTimeout(() => rej(Error('native connection timed out')), 15000); });
        const rpc = (m, p) => new Promise((res, rej) => { const id = ++next; const timer = setTimeout(() => { replies.delete(id); rej(Error(m + ' timed out')); }, 15000);
          replies.set(id, f => { clearTimeout(timer); replies.delete(id); f.ok ? res(f.result) : rej(Error(m + ': ' + JSON.stringify(f.error))); }); ws.send(JSON.stringify({ id, m, p })); });
        try {
          await withBrowser(tls, async (context, origin) => {
            await rpc('devices.page.act', { action: 'device-web-access', value: '1' });
            const page = await context.newPage();
            page.on('pageerror', e => errors.push(String(e).split('\n')[0]));
            const id = t => page.getByTestId(t);
            await page.setViewportSize({ width: 1600, height: 1000 });
            await page.goto(origin);
            await id('pair-name').fill('Diff shots');
            await id('pair-request-btn').click();
            await id('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.buttons?.some(b => b.action === 'device-web-approve'));
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await id('sidebar-list').waitFor();
            const shot = async name => { await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))); await page.screenshot({ path: path.join(output, name + '.png') }); console.error('shot ' + name); };
            const pane = () => id('pane-diff');
            const file = name => pane().locator('.bp-diff-file', { has: page.locator('.bp-diff-file-head', { hasText: name.split('/').pop() }) }).first();
            const gutterAt = (name, n, side = 'is-new') => pane().locator(`.bp-diff-no.${side}[data-file="${name}"]`, { hasText: new RegExp('^' + n + '$') }).first();
            const settle = async () => { await page.waitForTimeout(700); };
            const openDiff = async () => {
              const r = id('thread-row-t1');
              if (!await r.isVisible().catch(() => false)) await id('section-toggle-quiet').click({ timeout: 3000 }).catch(() => {});
              await r.click({ timeout: 5000 }).catch(() => {});
              await id('timeline').waitFor();
              if (!await pane().isVisible().catch(() => false)) await id('rail-diff').click({ timeout: 5000 });
              await pane().locator('.bp-diff-file').first().waitFor({ timeout: 15000 }).catch(async e => { await shot('debug-open'); console.error('pane says: ' + await page.locator('body').innerText().then(t => t.slice(-600), () => '?')); console.error('hub says: ' + Buffer.concat(logs).toString().slice(-2500)); throw e; });
              await settle();
            };
            const seg = async which => { await pane().locator(`.bp-diff-seg-btn[data-id="${which}"]`).click(); await settle(); };
            const comment = async (name, from, to, text, how) => {
              await gutterAt(name, from).click();
              if (to !== from) await gutterAt(name, to).click({ modifiers: ['Shift'] });
              await id('diff-selection').getByRole('button', { name: 'Comment' }).click();
              await id('diff-composer').locator('textarea').fill(text);
              return how;
            };

            let first = true;
            for (const theme of ['dark', 'light']) {
              await page.evaluate(t => { localStorage.setItem('bp.theme.pref', t); localStorage.setItem('bp.diff.mode', 'unified'); }, theme);
              await page.reload(); await id('sidebar-list').waitFor();
              await openDiff();
              if (first) {
                check('the page shows every changed file of the thread', await pane().locator('.bp-diff-file').count() === 6, String(await pane().locator('.bp-diff-file').count()));
                check('lines are coloured by the hub (keywords, strings, changed words)', await pane().locator('.bp-diff-code .t1').count() > 0 && await pane().locator('.bp-diff-code .w').count() > 0);
                check('what the index already has is marked staged', await pane().locator('.bp-diff-chip.is-staged').count() > 0);
                // a comment kept for the review (pending), one sent at once
                await comment(MOTOR, 15, 16, '`OVER_CURRENT_MA` is used here but I do not see it **defined** anywhere in this diff. Is it in another module?\n\n- if it is new, put it beside `MAX_DUTY`\n- and say the unit in its doc comment');
                await shot(`${theme}-3-comment-box`);
                await id('diff-add-review').click(); await settle();
                check('a comment added to the review waits as Pending', await pane().locator('.bp-dc.is-held').count() === 1);
                await comment('bench/src/panel.ts', 6, 6, 'This line is far too long to review. Please build the cells one per line.');
                await id('diff-send-now').click(); await page.waitForTimeout(2500);
                check('Send now sends one comment and leaves the pending one', await pane().locator('.bp-dc.is-open').count() === 1 && await pane().locator('.bp-dc.is-held').count() === 1);
              }
              await pane().locator('.bp-diff-body').evaluate(e => e.scrollTo(0, 0)); await settle();
              await shot(`${theme}-1-unified`);
              // lines picked by their numbers: a press, then Shift and another
              await gutterAt(MOTOR, 25).click(); await gutterAt(MOTOR, 27).click({ modifiers: ['Shift'] }); await settle();
              await id('diff-selection').scrollIntoViewIfNeeded();
              await shot(`${theme}-2-lines-picked`);
              await page.keyboard.press('Escape'); await settle();
              await seg('split');
              await pane().locator('.bp-diff-body').evaluate(e => e.scrollTo(0, 0)); await settle();
              await shot(`${theme}-4-split`);
              if (first) {
                check('in two columns a comment on new lines sits under the new column', await pane().locator('.bp-diff-under.is-right .bp-dc').count() > 0 && await pane().locator('.bp-diff-under:not(.is-right):not(.is-left):not(.is-stale) .bp-dc').count() === 0);
                check('the page says its keys', await id('diff-keys').isVisible());
                // the file's editor entry (main's Open in Editor) names the first changed line; a deleted file has none
                const opens = await file('panel.ts').locator('[data-testid="diff-open-editor"]').getAttribute('title').catch(() => null);
                check('a file opens in the editor at its first changed line; a deleted file has no such entry', !!opens && opens.endsWith('bench/src/panel.ts:6') && await file('bench-notes.md').locator('[data-testid="diff-open-editor"]').count() === 0, String(opens));
              }
              await file('motor.rs').scrollIntoViewIfNeeded(); await settle();
              await shot(`${theme}-5-split-comment-on-its-side`);
              // Discard asks first, in place; Cancel leaves everything as it was
              const before = git('status', '--porcelain');
              await file('panel.ts').locator('.bp-dh [data-act="discard"]').first().click(); await settle();
              await shot(`${theme}-6-discard-asks`);
              await file('panel.ts').getByRole('button', { name: 'Cancel' }).first().click(); await settle();
              if (first) check('a Discard that is not confirmed changes nothing', git('status', '--porcelain') === before);
              if (first) {
                // stage one hunk from the Unstaged scope: the index takes that hunk, the file on disk is untouched
                await seg('unstaged');
                const disk = await fs.readFile(path.join(project, MOTOR), 'utf8');
                const stagedBefore = git('diff', '--cached', '--', MOTOR);
                await file('motor.rs').locator('.bp-dh [data-act="stage"]').first().click(); await page.waitForTimeout(1500);
                const stagedAfter = git('diff', '--cached', '--', MOTOR);
                check('Stage on a hunk adds exactly that hunk to the index', stagedAfter.length > stagedBefore.length && stagedAfter.includes('log_fault(duty, current_ma);') && !stagedAfter.includes('TIMER_CLOCK_HZ'), `${stagedBefore.length} → ${stagedAfter.length} bytes`);
                check('staging never touches the file on disk', await fs.readFile(path.join(project, MOTOR), 'utf8') === disk);
                check('the other files stay unstaged', git('diff', '--cached', '--name-only').trim() === MOTOR);
              } else await seg('unstaged');
              await pane().locator('.bp-diff-body').evaluate(e => e.scrollTo(0, 0)); await settle();
              await shot(`${theme}-7-unstaged-after-staging-a-hunk`);
              await seg('staged');
              await shot(`${theme}-8-staged`);
              await seg('thread'); await seg('unified');
              if (first) {
                await pane().locator('.bp-diff-body').evaluate(e => e.scrollTo(0, 0)); await settle();
                await shot(`${theme}-9-review-pending`);
                await id('diff-send-review').click(); await page.waitForTimeout(3000);
                check('Send review sends what waited: nothing is pending, two comments are with the agent', await pane().locator('.bp-dc.is-held').count() === 0 && await pane().locator('.bp-dc.is-open').count() === 2);
                const listed = await rpc('review.list', { thread: 't1' });
                const code = (listed.comments ?? []).filter(c => c.kind === 'code');
                check('the comments are kept by the hub with their lines', code.length === 2 && code.some(c => c.file === MOTOR && c.l0 === 15 && c.l1 === 16 && c.side === 'new' && !c.held), JSON.stringify(code.map(c => [c.file, c.l0, c.l1, c.held])));
                const said = await id('timeline').innerText();
                check('the review reached the thread as the person\'s message, with the file and lines', said.includes('Code review') && said.includes(MOTOR + ':15-16'));
                await shot(`${theme}-10-review-sent`);
                // a Discard that is confirmed takes the hunk out of the file, and Undo puts it back
                const PANEL = 'bench/src/panel.ts';
                const whole = await fs.readFile(path.join(project, PANEL), 'utf8');
                await file('panel.ts').locator('.bp-dh [data-act="discard"]').first().click(); await settle();
                await file('panel.ts').locator('.bp-dh .is-danger').first().click(); await page.waitForTimeout(2500);
                const less = await fs.readFile(path.join(project, PANEL), 'utf8');
                check('a confirmed Discard takes that change out of the file', less !== whole && less.length < whole.length, `${whole.length} → ${less.length} bytes`);
                await shot(`${theme}-10b-discarded-with-undo`);
                await pane().getByRole('button', { name: 'Undo' }).first().click(); await page.waitForTimeout(2500);
                check('Undo puts the discarded change back, byte for byte', await fs.readFile(path.join(project, PANEL), 'utf8') === whole);
              }
              // a phone's width: two columns give way to one, nothing is cut
              await page.setViewportSize({ width: 430, height: 900 }); await page.waitForTimeout(900);
              if (!await pane().isVisible().catch(() => false)) await id('rail-diff').click({ timeout: 3000 }).catch(() => {});
              await page.waitForTimeout(900);
              await shot(`${theme}-11-narrow`);
              await page.setViewportSize({ width: 1600, height: 1000 }); await page.waitForTimeout(600);
              first = false;
            }
          });
        } catch (e) { console.error('hub says: ' + Buffer.concat(logs).toString().slice(-3000)); throw e; } finally { ws.close(); }
      } finally {
        if (child.pid && child.exitCode === null) { try { process.kill(-child.pid, 'SIGTERM'); } catch {} }
        await exited;
      }
    });
  } finally {
    await fs.writeFile(path.join(output, 'checks.json'), JSON.stringify({ checks, errors }, null, 1));
    await fs.rm(temp, { recursive: true, force: true });
  }
  if (errors.length) console.error('page errors: ' + [...new Set(errors)].join('; '));
  const failed = checks.filter(c => !c.ok).length;
  console.log(`web-diff-review-shots: ${checks.length - failed}/${checks.length} checks passed, shots in ${output}`);
  if (failed || errors.length) process.exitCode = 1;
}

if (import.meta.main) await main(...process.argv.slice(2));
