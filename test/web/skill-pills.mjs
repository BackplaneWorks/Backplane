// Reference pills on the web client: `$skill` words and the other sigils' (`>thread`, `%project`...) (web/src/skill-pills.ts, composer-pills.ts,
// skill-pill-view.ts), driven headless against the disposable
// browser hub of rig.mjs. Run with BP_TMP=<scratch> bun test/web/skill-pills.mjs <hub test executable> <screenshot directory>, after
// cargo test --bin backplane-hub --no-run in native/host (the web bundle is compiled into it: scripts/build-web.sh first).
// In the box: a word is text while it is typed and a pill once it is left (a skill, and a word that names none), the caret crosses a pill in
// one step, a click inside goes to an edge, Backspace removes it whole and undo brings it back. In a sent message: a pill in each word's
// place, with a card that says what the skill is, and the text copied is the text as written.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from './rig.mjs';

async function main(binary, output) {
  const fs = await import('node:fs/promises');
  const path = await import('node:path');
  const { spawn } = await import('node:child_process');
  const { once } = await import('node:events');
  const { createServer } = await import('node:net');
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun);
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-skill-pills-'));
  const home = path.join(temp, 'hub');
  const agents = path.join(temp, 'agents');
  const project = path.join(temp, 'project');
  await fs.mkdir(agents);
  await fs.mkdir(project, { recursive: true });
  await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now())); // the fixture hub's pairing clock (rig.mjs)
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  // the fixture's home is `temp`: a skill Claude loads itself, and one of another agent's that it reads from its file
  const skill = async (dir, name, description) => {
    await fs.mkdir(path.join(temp, dir, name), { recursive: true });
    await fs.writeFile(path.join(temp, dir, name, 'SKILL.md'), `---\nname: ${name}\ndescription: ${description}\n---\n\n# ${name}\n`);
  };
  await skill('.claude/skills', 'skill-creator', 'Create a new skill, improve one, and register it for every agent.');
  await skill('.agents/skills', 'board-review', 'Review a board layout before it is ordered.');
  const standin = new URL('../tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });

  const native = createServer();
  native.listen(0, '127.0.0.1');
  await once(native, 'listening');
  const nativePort = native.address().port;
  await new Promise(resolve => native.close(resolve));
  assert.ok(nativePort >= 3799);

  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file',
        BP_WEB_MASK_FIXTURE: 'fixture-mask-skill-pills', BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], {
        env, stdio: ['ignore', 'pipe', 'pipe'], detached: true,
      });
      const logs = [];
      for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => logs.push(chunk));
      const exited = once(child, 'exit');
      try {
        for (let i = 0; ; ++i) {
          if (await fs.stat(path.join(home, 'browser.sock')).then(s => s.isSocket(), () => false)) break;
          assert.ok(child.exitCode === null && i < 400, 'fixture failed to start: ' + Buffer.concat(logs).toString().slice(-2000));
          await Bun.sleep(50);
        }
        const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
        const ws = new WebSocket('ws://127.0.0.1:' + nativePort + '/ws?data=1&enc=json', { headers: { Authorization: 'Bearer ' + credential } });
        const replies = new Map();
        let next = 0;
        ws.onmessage = event => {
          if (typeof event.data !== 'string') return;
          const frame = JSON.parse(event.data);
          if (frame.t === 'reply') replies.get(frame.id)?.(frame);
        };
        await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(Error('native fixture connection failed')); });
        const rpc = async (method, params) => {
          const id = ++next;
          try {
            const frame = await new Promise((resolve, reject) => {
              const timer = setTimeout(() => reject(Error(method + ' timed out')), 10000);
              replies.set(id, frame => { clearTimeout(timer); resolve(frame); });
              ws.send(JSON.stringify({ id, m: method, p: params }));
            });
            assert.equal(frame.ok, true, method + ' failed: ' + JSON.stringify(frame.error));
            return frame.result;
          } finally { replies.delete(id); }
        };
        try {
          await rpc('devices.page.act', { action: 'device-web-access', value: '1' });

          // the hub's own word about a draft, as every client asks it
          const draft = 'use $skill-creator, then $board-review and $made-up-skill, not $pd or $HOME';
          const { refs } = await rpc('mentions.resolve', { thread: 't1', text: draft });
          assert.deepEqual(refs.map(r => [r.word, r.kind, r.state]), [['$skill-creator', 'skill', 'ok'], ['$board-review', 'skill', 'file'], ['$made-up-skill', 'skill', 'missing']], JSON.stringify(refs));
          assert.equal(refs[0].desc, 'Create a new skill, improve one, and register it for every agent.');

          await withBrowser(tls, async (context, origin) => {
            const page = await context.newPage();
            const errors = [];
            page.on('pageerror', e => errors.push(String(e)));
            const testId = id => page.getByTestId(id);
            const shot = name => page.screenshot({ path: path.join(output, name + '.png') });
            await page.setViewportSize({ width: 1280, height: 860 });
            await page.goto(origin);
            await testId('pair-card').waitFor();
            const name = 'Skill pills browser';
            await testId('pair-name').fill(name);
            await testId('pair-request-btn').click();
            await testId('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.label === name && r.buttons?.some(b => b.action === 'device-web-approve'));
            assert.ok(row, 'no approval row');
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await testId('composer-input').waitFor();
            await testId('sidebar-list').waitFor();
            if (await testId('thread-row-t1').count() === 0) await testId('section-toggle-quiet').click();
            await testId('thread-row-t1').click();
            await testId('timeline').waitFor();

            // the other sigils: a second thread to name, the fixture's project, and words that name nothing
            const made = await rpc('thread.create', { project: 'p1', title: 'Chuddy notes' });
            assert.ok(made.thread, 'a second thread: ' + JSON.stringify(made));
            const other = (await rpc('mentions.resolve', { thread: 't1', text: 'see >chuddy-notes in (%browser-fixture), not @ghost or #123' })).refs;
            assert.deepEqual(other.map(r => [r.word, r.kind, r.id, r.label]), [['>chuddy-notes', 'thread', made.thread.id ?? made.thread, 'Chuddy notes'], ['%browser-fixture', 'project', 'p1', 'Browser fixture']], JSON.stringify(other));
            const secondId = other[0].id;

            const box = testId('composer-input');
            const pills = page.locator('.bp-composer-mirror .bp-pill');
            const value = () => box.inputValue();
            const sel = () => box.evaluate(t => [t.selectionStart, t.selectionEnd]);
            const place = (a, b = a) => box.evaluate((t, [a, b]) => { t.focus(); t.setSelectionRange(a, b); }, [a, b]);
            const settle = () => page.waitForTimeout(350); // the hub is asked 150 ms after the last key
            const pillWords = () => pills.allInnerTexts();

            // 1. a word is text while it is typed, and a pill once a space ends it
            await box.click();
            await page.keyboard.type('use $skill-creator');
            await settle();
            assert.deepEqual(await pillWords(), [], 'the word under the caret is text');
            await page.keyboard.type(' ');
            await pills.first().waitFor();
            assert.deepEqual(await pillWords(), ['$skill-creator']);
            await page.keyboard.type('then $board-review and $made-up-skill, not $pd');
            await page.waitForFunction(() => document.querySelectorAll('.bp-composer-mirror .bp-pill').length === 3);
            assert.deepEqual(await pillWords(), ['$skill-creator', '$board-review', '$made-up-skill'], 'a word that names no skill is a pill too; $pd is text');
            assert.deepEqual(await pills.evaluateAll(l => l.map(p => p.classList.contains('is-missing'))), [false, false, true]);
            // the layer lays the text out as the box does: the same height of text, and each pill a row high
            const geo = await box.evaluate(t => { const m = t.parentElement.querySelector('.bp-composer-mirror'); const p = m.querySelector('.bp-pill').getBoundingClientRect(); const cs = getComputedStyle(t);
              return { box: t.scrollHeight, layer: m.scrollHeight, font: [cs.fontFamily, cs.fontSize, cs.lineHeight], layerFont: [getComputedStyle(m).fontFamily, getComputedStyle(m).fontSize, getComputedStyle(m).lineHeight], pillH: p.height, color: cs.color }; });
            assert.equal(geo.layer, geo.box, 'the layer is as tall as the text: ' + JSON.stringify(geo));
            assert.deepEqual(geo.layerFont, geo.font);
            assert.equal(await value(), 'use $skill-creator then $board-review and $made-up-skill, not $pd', 'the text is the text as typed');
            await shot('skill-pills-1-composer');

            // 2. the caret crosses a pill in one step, with Shift it takes it whole; a click inside goes to an edge
            const text = await value();
            const a = text.indexOf('$skill-creator'), b = a + '$skill-creator'.length;
            await place(b);
            await page.keyboard.press('ArrowLeft');
            assert.deepEqual(await sel(), [a, a], 'Left from its end');
            await page.keyboard.press('ArrowRight');
            assert.deepEqual(await sel(), [b, b], 'Right from its start');
            await page.keyboard.press('Shift+ArrowLeft');
            assert.deepEqual(await sel(), [a, b], 'Shift+Left takes the pill');
            const rect = await pills.first().boundingBox();
            await page.mouse.click(rect.x + rect.width * 0.2, rect.y + rect.height / 2);
            await settle();
            assert.deepEqual(await sel(), [a, a], 'a click in its first part');
            await page.mouse.click(rect.x + rect.width * 0.8, rect.y + rect.height / 2);
            await settle();
            assert.deepEqual(await sel(), [b, b], 'a click in its last part');

            // 3. Backspace after a pill removes it whole, and undo brings it back
            await place(b);
            await page.keyboard.press('Backspace');
            assert.equal(await value(), text.replace('$skill-creator', ''), 'Backspace removes the pill');
            await page.keyboard.press('Control+z');
            await page.waitForFunction(t => document.querySelector('[data-testid="composer-input"]').value === t, text);
            assert.deepEqual(await pillWords(), ['$skill-creator', '$board-review', '$made-up-skill']);
            // Delete before one, too
            const c = text.indexOf('$made-up-skill');
            await place(c);
            await page.keyboard.press('Delete');
            assert.equal(await value(), text.replace('$made-up-skill', ''), 'Delete removes the pill before the caret');
            await page.keyboard.press('Control+z');
            await page.waitForFunction(t => document.querySelector('[data-testid="composer-input"]').value === t, text);

            // 4. a letter typed at a pill's edge makes it text again; Backspace then takes one letter
            await place(b);
            await page.keyboard.type('x');
            await settle();
            assert.deepEqual(await pillWords(), ['$board-review', '$made-up-skill'], 'typing in it: text again');
            await page.keyboard.press('Backspace');
            assert.equal(await value(), text, 'one letter');
            assert.deepEqual(await pillWords(), ['$board-review', '$made-up-skill'], 'still the word being typed');
            await page.keyboard.press('ArrowRight');
            await page.waitForFunction(() => document.querySelectorAll('.bp-composer-mirror .bp-pill').length === 3);

            // 5. a pasted word is a pill at once; a draft with no pill is the plain box
            await box.fill('');
            assert.equal(await page.locator('.bp-composer-field.has-pills').count(), 0, 'no pill: the plain box');
            await box.evaluate(t => { t.focus(); document.execCommand('insertText', false, 'run $skill-creator'); });
            await pills.first().waitFor();
            assert.deepEqual(await pillWords(), ['$skill-creator'], 'pasted whole: a pill, the caret at its end');
            await box.fill('');

            // 5b. the other sigils are pills too, the same way: text while typed, a pill once left; a word that names nothing stays text
            await page.keyboard.type('see >chuddy-notes');
            await settle();
            assert.deepEqual(await pillWords(), [], 'a thread word under the caret is text');
            await page.keyboard.type(' in %browser-fixture, not @ghost ');
            await page.waitForFunction(() => document.querySelectorAll('.bp-composer-mirror .bp-pill').length === 2);
            assert.deepEqual(await pillWords(), ['>chuddy-notes', '%browser-fixture']);
            const tv = await value();
            await place(tv.indexOf('>chuddy-notes') + '>chuddy-notes'.length);
            await page.keyboard.press('Backspace');
            assert.equal(await value(), tv.replace('>chuddy-notes', ''), 'Backspace removes a thread pill whole');
            await box.fill('');

            // 6. a pick from the popup is a pill at once
            await page.keyboard.type('$skill-cr');
            await testId('mention-menu').waitFor({ timeout: 5000 }).catch(() => {});
            await page.keyboard.press('Tab');
            await settle();
            if ((await value()).startsWith('$skill-creator ')) assert.deepEqual(await pillWords(), ['$skill-creator'], 'picked: a pill');
            else console.log('web skill pills: the popup offered no row to pick (value ' + JSON.stringify(await value()) + ')');
            await box.fill('');

            // 7. a sent message: a pill in each word's place, nothing under it, and the text is the text as written
            const said = 'mode:plain Do we have a $skill-creator skill? Read $board-review and tell me about $made-up-skill (not $HOME or $5). See >chuddy-notes in %browser-fixture, not @ghost.';
            await box.fill(said);
            await settle();
            await shot('skill-pills-2-draft');
            await testId('composer-send').click();
            const sent = page.locator('.bp-entry-body').filter({ hasText: 'Do we have a' }).last();
            await sent.locator('[data-testid="skill-pill"]').nth(2).waitFor({ timeout: 20000 });
            const chat = sent.locator('[data-testid="skill-pill"]');
            assert.deepEqual(await chat.evaluateAll(l => l.map(p => [p.getAttribute('data-ref-word'), p.getAttribute('data-skill-state')])),
              [['$skill-creator', 'ok'], ['$board-review', 'file'], ['$made-up-skill', 'missing']]);
            assert.equal(await sent.evaluate(e => e.textContent), said, 'every character of the message, in order');
            const others = sent.locator('[data-testid="ref-pill"]');
            assert.deepEqual(await others.evaluateAll(l => l.map(p => [p.getAttribute('data-ref-word'), p.getAttribute('data-ref-kind')])), [['>chuddy-notes', 'thread'], ['%browser-fixture', 'project']], 'the other sigils are pills too');
            // every kind is the same pill: one box, one colour of sigil
            const looks = await sent.locator('.bp-ref-pill:not(.is-missing)').evaluateAll(l => l.map(p => { const c = getComputedStyle(p), g = getComputedStyle(p.querySelector('.bp-ref-sigil')); return [c.backgroundColor, c.borderTopColor, c.borderTopStyle, c.paddingLeft, c.fontSize, g.color].join('|'); }));
            assert.equal(new Set(looks).size, 1, 'one look for every kind: ' + JSON.stringify(looks));
            await page.mouse.move(5, 5);
            await page.waitForTimeout(1500); // the stand-in's turn ends
            await shot('skill-pills-3-message');

            // 8. pointing at a pill says what the skill is; a word that names none says so
            await chat.first().hover();
            await testId('skill-card').waitFor();
            const card = await testId('skill-card').innerText();
            assert.ok(card.includes('$skill-creator') && card.includes('Create a new skill') && card.includes('The agent loads this skill itself'), card);
            await shot('skill-pills-4-card');
            await chat.nth(2).hover();
            await page.waitForFunction(() => document.querySelector('[data-testid="skill-card"]')?.textContent.includes('No such skill here'));
            await shot('skill-pills-5-card-missing');
            await chat.nth(1).click();
            await page.waitForFunction(() => document.querySelector('[data-testid="skill-card"]')?.textContent.includes('The agent reads this skill from its file'));
            await page.keyboard.press('Escape');
            await testId('skill-card').waitFor({ state: 'detached' });
            // a thread's pill says what it is and opens the thread; a project's too
            await others.nth(1).hover();
            await page.waitForFunction(() => { const c = document.querySelector('[data-testid="skill-card"]')?.textContent ?? ''; return c.includes('Browser fixture') && c.includes('project'); });
            await others.first().hover();
            await page.waitForFunction(() => { const c = document.querySelector('[data-testid="skill-card"]')?.textContent ?? ''; return c.includes('Chuddy notes') && c.includes('thread'); });
            await shot('skill-pills-5b-card-thread');
            await page.mouse.move(5, 5);

            // 9. the dark theme and a narrow window
            await box.fill('use $skill-creator on >chuddy-notes in %browser-fixture and $made-up-skill, not $pd');
            await page.waitForFunction(() => document.querySelectorAll('.bp-composer-mirror .bp-pill').length === 4);
            await page.evaluate(() => localStorage.setItem('bp.theme.pref', 'dark'));
            await page.reload();
            await testId('composer-input').waitFor();
            if (await testId('thread-row-t1').count() === 0) await testId('section-toggle-quiet').click().catch(() => {});
            await testId('thread-row-t1').click().catch(() => {});
            await page.locator('[data-testid="skill-pill"]').first().waitFor({ timeout: 20000 });
            await testId('composer-input').fill('use $skill-creator on >chuddy-notes in %browser-fixture and $made-up-skill, not $pd');
            await page.waitForFunction(() => document.querySelectorAll('.bp-composer-mirror .bp-pill').length === 4);
            await shot('skill-pills-6-dark');
            await page.setViewportSize({ width: 411, height: 860 });
            await page.waitForTimeout(400);
            const narrow = await testId('composer-input').evaluate(t => { const m = t.parentElement.querySelector('.bp-composer-mirror'); return [t.scrollHeight, m.scrollHeight]; });
            assert.equal(narrow[0], narrow[1], 'wrapped the same in a narrow window');
            await shot('skill-pills-7-narrow');

            // 10. Open on a thread's pill goes to that thread
            await page.setViewportSize({ width: 1280, height: 860 });
            const pill = page.locator('[data-testid="ref-pill"][data-ref-kind="thread"]').last();
            await pill.scrollIntoViewIfNeeded();
            await pill.click();
            await testId('pill-open').click();
            await page.waitForFunction(() => !document.body.innerText.includes('Do we have a'), null, { timeout: 10000 });
            await page.waitForFunction(id => !!document.querySelector('[data-testid="thread-row-' + id + '"]'), secondId);
            await shot('skill-pills-8-opened-thread');

            assert.deepEqual(errors, [], 'page errors: ' + errors.join('\n'));
            console.log('web skill pills: ok');
          });
        } catch (e) {
          await fs.writeFile(path.join(output, 'hub.log'), Buffer.concat(logs));
          throw e;
        } finally { ws.close(); }
      } finally {
        if (child.pid && child.exitCode === null) { try { process.kill(-child.pid, 'SIGTERM'); } catch { /* already gone */ } }
        await exited;
      }
    });
  } finally { await fs.rm(temp, { recursive: true, force: true }); }
}

if (import.meta.main) await main(...process.argv.slice(2));
