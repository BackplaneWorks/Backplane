// Run from the worktree root with Bun, the isolated_browser_hub test binary and a screenshot directory.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from '../../test/web/rig.mjs';

async function main(binary, output) {
  const fs = await import('node:fs/promises');
  const path = await import('node:path');
  const { spawn } = await import('node:child_process');
  const { once } = await import('node:events');
  const { createServer } = await import('node:net');
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun);
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-home-'));
  const home = path.join(temp, 'hub');
  const agents = path.join(temp, 'agents');
  const project = path.join(temp, 'project');
  await fs.mkdir(agents);
  await fs.mkdir(project);
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
  await fs.mkdir(output, {recursive:true});
  await fs.writeFile(path.join(project,'ecc83-pp.kicad_pro'),'{}');
  const standin = new URL('../../test/tools/claude_standin.ts', import.meta.url).pathname;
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
        BP_WEB_MASK_FIXTURE: 'fixture-mask-home', BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      const vmId = process.env.BP_WEB_TEST_VM_ID;
      if (vmId) {
        assert.ok(process.env.BP_WEB_ENTERPRISE_URL && process.env.BP_ENT_RELAY_BIN);
        env.BP_WEB_ENTERPRISE_URL = process.env.BP_WEB_ENTERPRISE_URL;
        env.BP_ENT_RELAY_BIN = process.env.BP_ENT_RELAY_BIN;
      }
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

          await withBrowser(tls, async (context, origin) => {
            const page = await context.newPage();
            const errorsOnPage = [];
            page.on('pageerror', err => errorsOnPage.push(err.message));
            const setupActions = [];
            const calls=[];
            const dismissals=[];
            page.on('websocket',ws=>ws.on('framesent',f=>{try{const {m,p}=JSON.parse(f.payload);if(m==='machines.setup.act')setupActions.push({action:p.action,value:p.value,destination:p.destination});if(m?.includes('term'))calls.push(m);if(m==='machines.setup.act' && p?.action==='machine-steps-hide')dismissals.push([p.value,p.destination])}catch{}}));
            page.setDefaultTimeout(45000);
            await page.route(/\/assets\/(~[0-9a-f]+\/)?app\.js$/,async route=>{
              await route.fulfill({contentType:"application/javascript",body:await fs.readFile('web/dist/assets/app.js')});
            });
            await page.route(/\/assets\/(~[0-9a-f]+\/)?terminal\.js$/,async route=>route.fulfill({contentType:'application/javascript',body:await fs.readFile('web/dist/assets/terminal.js')}));
            await page.route(/\/assets\/(~[0-9a-f]+\/)?style\.css$/,async route=>route.fulfill({contentType:'text/css',body:await fs.readFile('web/dist/assets/style.css')}));
            const testId = id => page.getByTestId(id);
            const shot = async name => {
              assert.deepEqual(errorsOnPage, []);
              assert.doesNotMatch(await page.locator('body').innerText(), /onLoadDevices|is not a function|destination mismatch|replied for a different machine/i);
              await page.screenshot({path:path.join(output,name+'.png')});
            };
            await page.goto(origin);

            await testId('pair-card').waitFor();
            const name = 'Home browser';
            await testId('pair-name').fill(name);
            await testId('pair-request-btn').click();
            await testId('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const row = rows.find(r => r.label === name && r.buttons?.some(b => b.action === 'device-web-approve'));
            assert.ok(row, 'no approval row');
            await rpc('devices.page.act', row.buttons.find(b => b.action === 'device-web-approve'));
            await testId('composer-input').waitFor();
            await testId('timeline').waitFor();


            const check = (method='machines.setup.page') => page.evaluate(method => new Promise((resolve,reject) => {
              const socket = new WebSocket('/ws?data=1&enc=json');
              const timeout=setTimeout(()=>{socket.close(); reject(Error('probe timeout'))},5000);
              socket.onopen=()=>socket.send(JSON.stringify({id:1,m:method,p:{}}));
              socket.onmessage=e=>{if(typeof e.data!=='string')return; const f=JSON.parse(e.data);
                if(f.t==='reply' && f.id===1){clearTimeout(timeout);socket.close();resolve({ok:f.ok,error:f.error,count:f.result?.rows?.length})}}
            }),method);
            assert.equal((await check()).ok,false);
            assert.equal((await check('machines.setup.act')).ok,false);
            await testId('settings-btn').click();
            await testId('settings-nav-machines').click();
            assert.equal(await testId('owner-machine-setup').count(),0);
            const devices=await rpc('devices.page',{});
            const allow=devices.rows.flatMap(r=>r.buttons??[]).find(b=>b.action==='device-machine-allow');
            assert.ok(allow,'native grant offered');
            await rpc('devices.page.act',allow);
            assert.equal((await check()).ok,true);
            await testId('owner-machine-setup').waitFor();
            assert.ok((await check()).count > 0);
            if (vmId) {
              const firstOwnerAction = setupActions.length; // exclude the explicit pre-grant denial probe
              const cloud = phase => page.locator('form[data-vm-id]').filter({has:page.locator('.bp-setup-status')}).and(page.locator('form[data-phase="' + phase + '"]'));
              const row = async phase => {
                const target = cloud(phase);
                await target.waitFor();
                assert.equal(await target.getAttribute('data-vm-id'), vmId);
                const description = await target.innerText();
                if (phase === 'connecting') assert.match(description, /(?:Waiting to pair|Pairing) with this computer…/);
                if (phase === 'failed') assert.match(description, /Connection to this computer was not completed[\s\S]*Cloud Hub pairing service is temporarily unavailable\. Try again\./);
                await target.scrollIntoViewIfNeeded();
                await shot('cloud-' + phase);
                return target;
              };
              await (await row('available')).getByRole('button',{name:'Connect',exact:true}).click();
              await row('connecting');
              await (await row('failed')).getByRole('button',{name:'Retry',exact:true}).click();
              await row('paired');
              assert.deepEqual(setupActions.slice(firstOwnerAction), Array.from({length:2}, () => ({action:'enterprise-vm-connect',value:vmId,destination:vmId})));
              console.log('PASS: enrolled Chromium Cloud Hub Connect, failure, Retry and paired; both submissions matched the offered VM and action');
              return;
            }
            await page.locator('input[name=maddr]').waitFor();
            await shot('owner-machines');
            await page.locator('input[name=maddr]').fill('invalid');
            const form=page.locator('form').filter({has:page.locator('input[name=maddr]')});
            await form.locator('button').first().click();
            await page.locator('.bp-machine-setup .bp-bad').filter({hasText:/./}).first().waitFor();
            const failures = page.locator('.bp-machine-setup .bp-bad').filter({hasText:/./});
            const errors = await failures.allTextContents();
            assert.equal(new Set(errors).size, errors.length, 'report each failure once');
            assert.equal(await failures.first().evaluate(node => {
              const swatch = document.createElement('span');
              swatch.style.color = 'var(--bad)';
              node.append(swatch);
              const matches = getComputedStyle(node).color === getComputedStyle(swatch).color;
              swatch.remove();
              return matches;
            }), true, 'the failure uses the error color');
            await shot('owner-inline-rejection');
            const peer=spawn('python3',['-I','web/test/machine-setup-peer.py',path.resolve('native/host/target/debug/backplane-hub'),temp],{stdio:['pipe','pipe','inherit']});
            const peerExit = once(peer, 'exit');
            try {
              const [line] = await Promise.race([once(peer.stdout, 'data'), peerExit.then(([status]) => {
                throw Error('Synthetic destination exited before offering a pairing code (' + status + ')');
              })]);
              const info=JSON.parse(line);
              await form.locator('[name=maddr]').fill(info.address);
              await form.locator('[name=mcode]').fill(info.code === '000000' ? '999999' : '000000');
              await form.locator('button').first().click();
              const retry=page.locator('form').filter({has:page.getByRole('button',{name:'Retry pairing'})});
              await retry.locator('input[name=fcode]').waitFor();
              await shot('owner-retry');
              await retry.locator('input[name=fcode]').fill(info.code);
              await retry.getByRole('button',{name:'Retry pairing'}).click();
              await page.locator('form[data-phase=waiting],form[data-phase=connecting]').first().waitFor();
              assert.equal(await failures.count(),0,'retry cleared the earlier pairing error');
              await shot('owner-connecting');
              await page.getByRole('button',{name:/sign in there|sign in agents|set up agents/i}).first().waitFor({timeout:35000});
              await page.getByRole('button',{name:'Open terminal',exact:true}).waitFor();
              await shot('owner-paired');
              await page.getByRole('button',{name:/sign in there|sign in agents|set up agents/i}).first().click();
              for(let i=0;i<4;i++){
                if(await page.getByText('Codex',{exact:true}).first().waitFor({timeout:5000}).then(()=>true,()=>false))break;
                const retry=page.getByRole('button',{name:/^Sign in agents$|^Check again$/i}).first();
                if(await retry.isVisible())await retry.click();
              }
              await page.getByText('Codex',{exact:true}).first().waitFor();
              await shot('owner-agents');
              const install=page.locator('form[data-provider=agy]').getByRole('button',{name:/Install/i}).or(page.getByRole('button',{name:/Install (Antigravity|agy)/i})).first();
              await install.click();
              const installing=page.locator('.bp-setup-form').filter({hasText:/Installing on /i}).first();
              await installing.waitFor(); await installing.scrollIntoViewIfNeeded(); await shot('owner-installing');
              const failed=page.locator('.bp-setup-form').filter({hasText:'synthetic package mirror'}).first();
              await failed.waitFor(); await failed.scrollIntoViewIfNeeded(); await shot('owner-install-error');
              const codex=page.locator('form').filter({has:page.getByText('Codex',{exact:true})}).first();
              await codex.getByRole('button',{name:/sign in/i}).first().click();
              const copyCode = page.locator('.bp-device-code button').or(page.getByRole('button',{name:'Copy the code'})).first();
              await copyCode.waitFor(); await copyCode.scrollIntoViewIfNeeded();
              if (await page.locator('form[data-provider=codex]').count())
                assert.equal(await page.locator('.bp-device-code code').textContent(),'QWER-TY123');
              await shot('owner-device-code');
              await page.getByRole('button',{name:'Open terminal',exact:true}).click();
              const terminal=page.locator('dialog.bp-machine-terminal');
              await terminal.getByText('Connected',{exact:true}).waitFor({timeout:12000}).catch(async err=>{throw Error((await terminal.locator('[role=status]').allTextContents()).join(' ') || err.message)});
              await terminal.locator('textarea').focus();
              await page.keyboard.type('clear; uname -s');
              await page.keyboard.press('Enter');
              await page.waitForFunction(()=>document.querySelector('dialog .xterm-rows')?.textContent.includes('Linux'),null,{timeout:7000}).catch(async e=>{
                console.log('terminal requests',calls,'status',await terminal.locator('[role=status]').textContent(),'rendered',await terminal.locator('.xterm-rows').count());throw e;
              });
              await shot('owner-terminal');
              const reconnect = terminal.getByRole('button',{name:'Reconnect',exact:true});
              assert.equal(await reconnect.count(),0);
              await page.keyboard.type('exit 7');
              await page.keyboard.press('Enter');
              await terminal.getByRole('status').filter({hasText:/exited 7/i}).waitFor();
              await reconnect.waitFor();
              await shot('terminal-exited');
              await reconnect.click();
              await terminal.getByRole('status').filter({hasText:/^Connected$/}).waitFor();
              assert.equal(await reconnect.count(),0);
              await terminal.locator('textarea').focus();
              await page.keyboard.type('uname -s');
              await page.keyboard.press('Enter');
              await page.waitForFunction(()=>document.querySelector('dialog .xterm-rows')?.textContent.includes('Linux'));
              assert.equal(calls.filter(m=>m==='machine.term.new').length,2);
              await shot('terminal-reconnected');
              await terminal.getByRole('button',{name:'Close'}).click();
              await fs.writeFile(path.join(temp,"home-electronics-verification-workstation-west",".standin-approve"),"1");
              const claude=page.locator("form").filter({has:page.getByText("Claude",{exact:true})}).first();
              await claude.getByRole("button",{name:"Sign in",exact:true}).click();
              const secret=page.locator('input[name=sikeys]').first();
              await secret.fill("CODE#LOGINSTATE");
              await secret.press("Enter");


              const move=page.locator(".bp-setup-form button").filter({hasText:/^Move Uberbot(?: to |$)/}).first();
              await move.waitFor(); await move.scrollIntoViewIfNeeded(); await shot("owner-ready"); await move.click();
              const undo = page.getByRole('button', {name:/Move (?:Uberbot )?back/i}).first();
              await undo.waitFor();
              await undo.scrollIntoViewIfNeeded();
              await shot('owner-moved');
              const dismiss = async label => {
                const button = page.locator('form').getByRole('button', {name:label, exact:true}).first();
                await button.click();
                await button.waitFor({state:'detached'});
              };
              if (process.env.BP_DISMISS_DONE) await dismiss('Done');
              await undo.click();
              await undo.waitFor({state:'detached'});
              if (!process.env.BP_DISMISS_DONE) {
                await move.waitFor();
                await dismiss('Not now');
              }
              assert.equal(dismissals.length,1);
              assert.ok(dismissals[0][0] && dismissals[0][0]===dismissals[0][1]);
            } finally {peer.stdin.end();await peerExit}
            await rpc('devices.page.act',{action:'device-machine-deny',value:allow.value});
            await testId('owner-machine-setup').waitFor({state:'detached'});
            assert.equal((await check()).ok,false);
            assert.equal(await page.locator('.bp-device-code').count(),0);
            await shot('revoked-machines');
            console.log('PASS: denial, grant, pair retry, install and inline failure, PTY output, device code, sign-in, move, undo, destination-bound dismissal and revocation');
          });

        } finally { ws.close(); }
      } finally {
        if (child.pid && child.exitCode === null) { try { process.kill(-child.pid, 'SIGTERM'); } catch { /* already gone */ } }
        await exited;
      }
    });
  } finally { await fs.rm(temp, { recursive: true, force: true }); }
}

if (import.meta.main) await main(...process.argv.slice(2));
