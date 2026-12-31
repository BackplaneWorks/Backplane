import assert from 'node:assert/strict';
import { checkAccess, checkApprovalRestricted, checkRegisteredRoutes, checkPageHeaders, checkProtectedAssets, checkSessionCookie } from './security.mjs';

// rpc is the synthetic native client's data/1 transport, connected to the
// same temporary hub. Approval goes through the action shown in Devices.
async function deviceButton(rpc, name, action) {
  const { rows } = await rpc('devices.page', {});
  const row = rows.find(row => row.label === name && row.buttons?.some(button => button.action === action));
  assert.ok(row, 'missing ' + action + '; available actions: ' + rows.flatMap(r => (r.buttons || []).map(b => b.action)).join(', '));
  return { row, button: row.buttons.find(button => button.action === action) };
}

export async function browserTasks({ temp, context, origin, rpc, thread, canary, advanceDays, moveFixtureGerbers, assets, replyText, screenshot, nativeShot, readRegistry, checkLogs, checkBoundary, registeredRoutes }) {
  let leaked = false;
  const inspect = bytes => { if (Buffer.from(bytes).includes(canary)) leaked = true; };
  const urls = new Set();
  context.on('request', req => urls.add(req.url()));
  if (process.env.BP_WEB_VIEWERS === '1') await context.addInitScript(() => {
    window.fixtureDraws = 0;
    const draw = WebGL2RenderingContext.prototype.drawArrays;
    WebGL2RenderingContext.prototype.drawArrays = function(mode, first, count) {
      if (mode === this.TRIANGLES && count >= 3) window.fixtureDraws++;
      return draw.call(this, mode, first, count);
    };
  });
  const page = await context.newPage();
  page.on('websocket', ws => {
    urls.add(ws.url());
    ws.on('framereceived', ({payload}) => inspect(payload));
  });
  const name = 'Headless browser';
  const testId = id => page.getByTestId(id);
  await page.setViewportSize({width:1440, height:900});
  await page.goto(origin);
  await testId('pair-card').waitFor();
  await checkAccess(page, true);
  await checkRegisteredRoutes(page, registeredRoutes);
  await checkPageHeaders(page);
  await screenshot(page, 'before-pair');
  await testId('pair-name').fill(name);
  await testId('pair-request-btn').click();
  await testId('pair-code').waitFor();
  const code = (await testId('pair-code').innerText()).replaceAll(' ', '');
  assert.match(code, /^\d{6}$/);
  await screenshot(page, 'pair-code');
  const approval = await deviceButton(rpc, name, 'device-web-approve');
  assert.ok(approval.row.note.replaceAll(' ', '').includes(code), 'browser and native comparison codes differ');
  assert.ok(approval.row.note.includes('person@example.com'), 'native approval omitted verified login');
  if (nativeShot) await nativeShot('native-devices');
  const connected = page.waitForEvent('websocket', socket => new URL(socket.url()).pathname === '/ws');
  const approvedAt = performance.now();
  await rpc('devices.page.act', approval.button);
  await testId('sidebar-list').waitFor();
  assert.ok(performance.now() - approvedAt <= 1000, 'approval to app exceeded one second');
  const socket = await connected;
  await testId('composer-input').waitFor();
  const interactiveMs = await page.evaluate(() => performance.now());
  await checkPageHeaders(page);
  const session = await checkSessionCookie(context, origin, 'https://other.example.test', readRegistry);
  await checkBoundary(session);
  await checkApprovalRestricted(page);
  const storage = await page.evaluate(() => JSON.stringify([document.cookie, {...localStorage}, {...sessionStorage}]));
  assert.ok(!storage.includes(session), 'session leaked into script-readable storage');
  await checkProtectedAssets(page, origin, assets, true);
  // Strict leaves the cookie out of a load that began at another site's link: the pairing page must bring the paired browser to the app
  const linked = await context.newPage();
  await linked.route('https://links.example.org/', route => route.fulfill({contentType:'text/html', body:'<a href="' + origin + '/">hub</a>'}));
  await linked.goto('https://links.example.org/');
  await linked.getByText('hub').click();
  await linked.getByTestId('sidebar-list').waitFor();
  await linked.close();

  await testId('thread-row-' + thread).click();
  await testId('timeline').waitFor();
  // BP_WEB_MECH_FIXTURE: the Mech page on that copy of a real project (BP_WEB_MECH_MODE multi, single or empty), each state shot
  if (process.env.BP_WEB_MECH_FIXTURE) { await mechShots(page, testId, screenshot, process.env.BP_WEB_MECH_MODE || 'multi'); return; }
  await testId('timeline').getByText('Mask check: ' + '•'.repeat(canary.length), {exact:true}).waitFor({timeout:5000});
  const earliest = testId('timeline').getByText('History entry 0', {exact:true});
  assert.equal(await earliest.count(), 0);
  await testId('timeline').evaluate(el => { el.scrollTop = 0; });
  await earliest.waitFor();
  await testId('composer-input').fill('/');
  await testId('slash-menu').waitFor();
  const timeline = testId('timeline');
  await testId('composer-input').fill('mode:stream Browser');
  // Record every visible version of the stand-in reply, independent of wire compression.
  await timeline.evaluate(el => {
    window.fixtureReplyTexts = [];
    window.fixtureReplyObserver = new MutationObserver(() => {
      for (const body of el.querySelectorAll('.bp-entry-body')) {
        const text = body.textContent.trim();
        if (text.startsWith('Browser0') && window.fixtureReplyTexts.at(-1) !== text) {
          window.fixtureReplyTexts.push(text);
        }
      }
    });
    window.fixtureReplyObserver.observe(el, {subtree:true, childList:true, characterData:true});
  });
  const sendAt = performance.now();
  await testId('composer-send').click();
  await timeline.getByText('mode:stream Browser', {exact:true}).waitFor();
  const echoMs = performance.now() - sendAt;
  await timeline.getByText(replyText, { exact: true }).waitFor();
  const displayed = await timeline.evaluate(() => {
    window.fixtureReplyObserver.disconnect();
    return window.fixtureReplyTexts;
  });
  assert.deepEqual(displayed, [replyText]);
  console.log(JSON.stringify({interactiveMs:Math.round(interactiveMs), sendToEchoMs:Math.round(echoMs),
    sendToReplyMs:Math.round(performance.now()-sendAt)}));
  await screenshot(page, 'paired-chat');

  if (nativeShot) await nativeShot('native-chat');
  for (const [width, height] of [[820, 1180], [390, 844]]) {
    await page.setViewportSize({width, height});
    await screenshot(page, 'paired-chat-' + width);
  }
  await page.setViewportSize({width:1440, height:900});
  if (process.env.BP_WEB_VIEWERS === '1') {
    const { execFileSync } = await import('node:child_process');
    for (const view of ['board', 'schematic', '3d', 'mech', 'gerbers']) {
      await page.evaluate(() => {window.fixtureDraws = 0;});
      const start = performance.now();
      await testId('rail-' + view).click({timeout:5000});
      const canvas = page.locator('canvas:visible').first();
      await canvas.waitFor({timeout:8000});
      if (view === '3d' || view === 'mech') await page.waitForFunction(() => window.fixtureDraws > 0, null, {timeout:20000});
      let colors = 0;
      do {
        const clip = await canvas.boundingBox();
        assert.ok(clip, view + ' canvas lost its bounds');
        const png = await page.screenshot({clip, timeout:15000});
        colors = Number(execFileSync('convert', ['png:-','-resize','240x160','-format','%k','info:'], {input:png}));
        if (colors > 8) break;
        await new Promise(resolve => setTimeout(resolve,100));
      } while (performance.now() - start < 15000);
      assert.ok(colors > 8, view + ' canvas remained blank');
      console.log(JSON.stringify({view, firstVisibleMs:Math.round(performance.now()-start), colors}));
      if (view === '3d') {
        await page.waitForTimeout(2000);
        const draws = await page.evaluate(() => window.fixtureDraws);
        await page.waitForTimeout(1000);
        assert.equal(await page.evaluate(() => window.fixtureDraws), draws, 'idle viewer drew again');
      }
      for (const width of [1440,820,390]) {
        await page.setViewportSize({width,height:width===390?844:900});
        await page.evaluate(() => new Promise(resolve =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
        await screenshot(page, view + '-' + width);
      }
      await page.setViewportSize({width:1440,height:900});
      await testId('viewer-close-btn').click();
    }
    if (nativeShot) await nativeShot('native-viewers');
  }
  await (await import('./voice.mjs')).checkVoice({page,context,origin,rpc,thread,temp});
  const revocation = await deviceButton(rpc, name, 'device-revoke');
  const closed = socket.waitForEvent('close', { timeout: 1000 });
  await Promise.all([closed, rpc('devices.page.act', revocation.button)]);
  await testId('pair-card').waitFor();
  await checkProtectedAssets(page, origin, assets, false);
  await screenshot(page, 'revoked');
  for (const absolute of [false, true]) {
    const label = absolute ? 'Absolute expiry' : 'Idle expiry';
    await testId('pair-name').fill(label);
    await testId('pair-request-btn').click();
    await testId('pair-code').waitFor();
    const {button} = await deviceButton(rpc, label, 'device-web-approve');
    await rpc('devices.page.act', button);
    await testId('sidebar-list').waitFor();
    const opened = page.waitForEvent('websocket');
    await page.evaluate(() => new Promise((resolve, reject) => {
      const socket = new WebSocket('/ws?data=1&enc=json');
      window.fixtureBinaryFrames = 0;
      let reply;
      window.fixtureCall = (m, p) => new Promise(r => {reply=r; socket.send(JSON.stringify({id:1,m,p}));});
      socket.onerror = () => reject(Error('expiry fixture connection failed'));
      socket.onmessage = e => {
        if (typeof e.data !== "string") { window.fixtureBinaryFrames++; return; }
        const v = JSON.parse(e.data);
        if (v.t === 'hello') resolve();
        if (v.t === 'reply') reply(v);
      };
    }));
    if (!absolute) {
      const call = (method, params) => page.evaluate(([m,p]) => window.fixtureCall(m,p), [method,params]);
      assert.equal((await call('viewer.files', {thread})).result.hasGerbers, true);
      await moveFixtureGerbers();
      assert.equal((await call('viewer.files', {thread})).result.hasGerbers, false);
      // A cached rail read starts the background rescan and returns the previous result.
      const deadline = performance.now() + 5000;
      while ((await call('viewer.rail', {thread})).result.has.gerbers !== false) {
        assert.ok(performance.now() < deadline, 'rail still advertises the moved Gerbers');
        await new Promise(resolve => setTimeout(resolve, 50));
      }
      const watch = await call('viewer.watch', {thread, kind:'gerbers'});
      assert.equal(watch.ok, false);
      assert.match(JSON.stringify(watch.error), /no Gerbers in this project/i);
      // Keep the fresh socket open across a response and a delivery window.
      await call('viewer.files', {thread});
      await new Promise(resolve => setTimeout(resolve, 500));
      assert.equal(await page.evaluate(() => window.fixtureBinaryFrames), 0);
    }
    if (absolute) {
      for (const days of [25,25,25,14]) {
        await advanceDays(days);
        assert.ok((await page.evaluate(() => window.fixtureCall('viewer.follow', {thread:'t1',action:'pause'}))).ok);
      }
    }
    const expired = (await opened).waitForEvent('close', {timeout:5000});
    await advanceDays(absolute ? 1 : 30);
    // Trigger a validity check through a normal read on the still-open test socket.
    await page.evaluate(() => { void window.fixtureCall('thread.entries', {thread:'t1'}); });
    await expired;
    await page.reload();
    await testId('pair-card').waitFor({timeout:5000});
    await checkProtectedAssets(page, origin, assets, false);
  }
  assert.equal(leaked, false, 'raw fixture value visible in browser traffic');
  checkLogs(session);
  for (const address of urls) {
    assert.ok(!address.includes(session) && !new URL(address).searchParams.has('token'), 'credential in a browser URL');
  }
}

/** The Mech page's states as a person meets them, shot as `web-<n>-<state>`: the picker open on the whole project, the assembly the hub
 * opens on, a part picked in the picker, a sub-assembly opened from its parent's linked files, a design that does not open, the loading
 * line of a big assembly; or, for a one-file or empty project, that page. */
async function mechShots(page, testId, screenshot, mode) {
  const settle = async (ms = 90000) => {
    // SolidCraft Web is drawn (its Save button enabled) or the hub said the design cannot be opened
    await page.waitForFunction(() => document.querySelector('[data-testid="viewer-sc-save"]')?.disabled === false || document.querySelector('.bp-mech-broken'), null, {timeout: ms}).catch(() => {});
    await page.waitForTimeout(2500);
  };
  const pick = async value => {
    await page.locator('[data-testid="mech-picker"]').click();
    await page.locator('.bp-mech-search').fill(value.split('/').pop().replace(/\.sc$/, ''));
    await page.locator(`.bp-mech-row[data-value="${value}"]`).click();
  };
  if (mode === 'empty') {
    // no CAD file: the rail offers no Mech (as the desktop's), and nothing is started for it
    await page.waitForTimeout(2500); assert.equal(await testId('rail-mech').count(), 0); await screenshot(page, 'web-7-empty'); return;
  }
  await testId('rail-mech').click();
  if (mode === 'single') { await page.locator('[data-testid="mech-picker"]').waitFor({timeout: 30000}); await settle(); await screenshot(page, 'web-8-single'); return; }
  await page.locator('.bp-mech-strip').waitFor({timeout: 30000});
  await page.waitForTimeout(1200);
  await screenshot(page, 'web-6-loading');
  await settle(180000);
  await screenshot(page, 'web-2-assembly');
  await page.locator('[data-testid="mech-picker"]').click();
  await page.locator('.bp-mech-menu').waitFor();
  await page.waitForTimeout(500);
  await screenshot(page, 'web-1-picker');
  await page.locator('.bp-mech-group.is-foldable').first().click();
  await page.waitForTimeout(400);
  await screenshot(page, 'web-1b-picker-exports-open');
  await page.locator('.bp-mech-search').fill('fd_bk');
  await page.waitForTimeout(400);
  await screenshot(page, 'web-1c-picker-search');
  await page.keyboard.press('Escape');
  await pick('mech/v2_hd_backplate.sc');
  await settle();
  await screenshot(page, 'web-3-part');
  await page.locator('button.bp-mech-crumb', {hasText: 'v2_hd_assembly'}).first().click();
  await settle(180000);
  await page.locator('.bp-mech-refs').click();
  await page.waitForTimeout(500);
  await screenshot(page, 'web-4a-linked-files');
  await page.locator('.bp-mech-refs-menu button.bp-mech-row', {hasText: 'v2_hd_head'}).first().click();
  await settle(180000);
  await screenshot(page, 'web-4-subassembly');
  await pick('mech/v2_hd_window_bezel_merge.sc');
  await page.locator('.bp-mech-broken').waitFor({timeout: 30000});
  await page.waitForTimeout(1500);
  await screenshot(page, 'web-5-broken');
  await page.locator('.bp-mech-broken button.is-primary').click();
  await settle();
  await screenshot(page, 'web-5b-back');
}
