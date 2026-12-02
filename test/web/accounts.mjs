// Signing a hub in from a paired browser, driven headless against the disposable browser hub of rig.mjs: the hub has no screen (the fixture
// refuses to start with a DISPLAY) and is reached only through its HTTPS origin, as a Cloud Hub VM is from a laptop.
// Run with bun test/web/accounts.mjs <hub test executable> <screenshot directory>, after cargo-q test --bin backplane-hub --no-run in
// native/host. Settings › AI providers lists the hub's accounts; Add a Codex account shows the device code and one press copies it and opens
// the provider's page, and the row turns connected by itself; Add Google account shows Google's link and a box, and the address the browser
// ended on, pasted there, signs the hub in (its own refresh token, traded by the hub with a stand-in for Google). Removing an account, a bot's
// grant and the hub's own account requests stay refused to a browser. Stand-in agents only: the Codex here is a script that never reaches
// OpenAI, and Google's endpoints are a server in this file.
import assert from 'node:assert/strict';
import { withBrowser, withTestTls } from './rig.mjs';

const CODEX = `#!/usr/bin/env python3
import sys, os, json, threading, time
if len(sys.argv) > 1 and sys.argv[1] == "--version":
    print("codex-cli 0.169.0"); sys.exit(0)
if len(sys.argv) > 2 and sys.argv[1] == "login" and sys.argv[2] == "status":
    print("Not logged in"); sys.exit(1)
d = os.environ.get("CODEX_HOME", "")
auth = os.path.join(d, "auth.json")
lock = threading.Lock()
def send(o):
    with lock: print(json.dumps(o), flush=True)
for l in sys.stdin:
    try: m = json.loads(l)
    except Exception: continue
    if "id" not in m: continue
    i, meth = m["id"], m.get("method")
    if meth == "account/read":
        if os.path.exists(auth): send({"id": i, "result": {"account": {"type": "chatgpt", "email": json.load(open(auth))["email"], "planType": "plus"}, "workspaceRouting": {"chatgptAccountId": "acc1"}}})
        else: send({"id": i, "result": {"account": None}})
    elif meth == "account/rateLimits/read": send({"id": i, "result": {"rateLimits": {"limitId": "codex", "primary": {"usedPercent": 10, "resetsAt": 1900000000, "windowDurationMins": 300}}}})
    elif meth == "model/list": send({"id": i, "result": {"data": [{"model": "gpt-x", "displayName": "GPT X", "supportedReasoningEfforts": [{"reasoningEffort": "low"}]}]}})
    elif meth == "account/login/start":
        open(os.environ["BP_WEB_FIXTURE"] + "/codex-login-type", "w").write(str(m.get("params", {}).get("type")))
        send({"id": i, "result": {"loginId": "L1", "verificationUrl": "https://auth.openai.com/codex/device", "userCode": "ABCD-1234"}})
        def done():
            # the person "enters the code" once the page has pressed Open: the test drops this file
            while not os.path.exists(os.environ["BP_WEB_FIXTURE"] + "/codex-approved"): time.sleep(0.1)
            json.dump({"email": "sam@example.com"}, open(auth, "w"))
            send({"method": "account/login/completed", "params": {"loginId": "L1", "success": True}})
        threading.Thread(target=done, daemon=True).start()
    elif meth == "account/logout":
        if os.path.exists(auth): os.remove(auth)
        send({"id": i, "result": {}})
    else: send({"id": i, "result": {}})
`;

async function main(binary, output) {
  const fs = await import('node:fs/promises');
  const path = await import('node:path');
  const { spawn } = await import('node:child_process');
  const { once } = await import('node:events');
  const { createServer } = await import('node:net');
  assert.ok(binary && output && process.env.BP_TMP && process.versions.bun);
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'web-accounts-'));
  const home = path.join(temp, 'hub');
  const agents = path.join(temp, 'agents');
  const project = path.join(temp, 'project');
  await fs.mkdir(agents);
  await fs.mkdir(project);
  await fs.mkdir(output, { recursive: true });
  await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now())); // the fixture hub's pairing clock (rig.mjs)
  await fs.writeFile(path.join(project, 'ecc83-pp.kicad_pro'), '{}');
  const standin = new URL('../tools/claude_standin.ts', import.meta.url).pathname;
  await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });
  await fs.writeFile(path.join(agents, 'codex'), CODEX, { mode: 0o700 });

  const free = async () => { const s = createServer(); s.listen(0, '127.0.0.1'); await once(s, 'listening'); const p = s.address().port; await new Promise(r => s.close(r)); return p; };
  const nativePort = await free();
  assert.ok(nativePort >= 3799);

  // Google, played here: the token endpoint trades the one code for a refresh token when the verifier and the redirect are the sign-in's own
  const traded = [];
  const idToken = 'h.' + Buffer.from(JSON.stringify({ email: 'alex@example.org' })).toString('base64url') + '.s';
  const google = Bun.serve({ port: 0, hostname: '127.0.0.1', async fetch(req) {
    const url = new URL(req.url);
    if (req.method === 'POST' && url.pathname === '/token') {
      const body = new URLSearchParams(await req.text());
      traded.push(Object.fromEntries(body));
      if (body.get('code') !== '4/0-fixture-code' || (body.get('code_verifier') ?? '').length < 43) return Response.json({ error: 'invalid_grant' }, { status: 400 });
      return Response.json({ access_token: 'ya29.fixture-access', expires_in: 3599, refresh_token: '1//fixture-refresh-not-a-real-token', token_type: 'Bearer', id_token: idToken,
        scope: 'openid https://www.googleapis.com/auth/gmail.modify https://www.googleapis.com/auth/calendar.events' });
    }
    return Response.json({ error: { code: 404, message: 'no such fixture route' } }, { status: 404 });
  } });
  const googleBase = 'http://127.0.0.1:' + google.port;

  try {
    await withTestTls(path.join(home, 'browser.sock'), async tls => {
      const env = { PATH: process.env.PATH, HOME: temp, TMPDIR: temp, BP_TMP: temp, BACKPLANE_VAULT_KEYRING: 'file',
        BP_WEB_MASK_FIXTURE: 'fixture-mask-accounts', BP_WEB_STANDIN: standin, BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents,
        BP_WEB_NATIVE_PORT: String(nativePort), BP_WEB_TLS_PORT: String(tls.port),
        BACKPLANE_GOOGLE_CLIENT_ID: 'fixture-client.apps.googleusercontent.com', BACKPLANE_GOOGLE_CLIENT_SECRET: 'fixture-client-secret',
        BACKPLANE_GOOGLE_OAUTH: googleBase, BACKPLANE_GOOGLE_API: googleBase, BACKPLANE_GOOGLE_AUTH: googleBase + '/auth',
        BACKPLANE_NO_UPDATE: '1', BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9' };
      const child = spawn(binary, ['--ignored', '--exact', 'net::listener::webingress::isolated_browser_hub'], { env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
      const logs = [];
      for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => logs.push(chunk));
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
        ws.onmessage = event => { if (typeof event.data !== 'string') return; const frame = JSON.parse(event.data); if (frame.t === 'reply') replies.get(frame.id)?.(frame); };
        await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = () => reject(Error('native fixture connection failed')); });
        const rpc = async (method, params) => {
          const id = ++next;
          try {
            const frame = await new Promise((resolve, reject) => {
              const timer = setTimeout(() => reject(Error(method + ' timed out')), 15000);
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
            // what the page opens and copies is recorded instead of leaving the test; its own requests are listed by method
            await context.addInitScript(() => {
              window.bpOpened = []; window.bpCopied = []; window.bpCalls = [];
              window.open = url => { window.bpOpened.push(String(url)); return null; };
              Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => { window.bpCopied.push(String(text)); } }, configurable: true });
              const Native = window.WebSocket;
              window.WebSocket = class extends Native {
                send(data) { try { const f = JSON.parse(data); if (f.m) window.bpCalls.push([f.m, f.p?.action ?? '']); } catch { /* binary */ } return super.send(data); }
              };
            });
            const page = await context.newPage();
            const errors = [];
            page.on('pageerror', e => errors.push(String(e)));
            const testId = id => page.getByTestId(id);
            const shot = name => page.screenshot({ path: path.join(output, name + '.png') });
            await page.setViewportSize({ width: 1440, height: 900 });
            await page.goto(origin);
            await testId('pair-name').fill('Laptop browser');
            await testId('pair-request-btn').click();
            await testId('pair-code').waitFor();
            const { rows } = await rpc('devices.page', {});
            const approve = rows.flatMap(r => r.buttons || []).find(b => b.action === 'device-web-approve');
            assert.ok(approve, 'no approval offered');
            await rpc('devices.page.act', approve);
            await testId('sidebar-list').waitFor();

            // Settings › AI providers: the hub's accounts, in the browser
            await testId('settings-btn').click();
            await testId('settings-nav-providers').click();
            await testId('settings-accounts').waitFor();
            await testId('accounts-add-codex').waitFor();
            assert.equal(await testId('accounts-add-claude-sync').count(), 0, 'a sync token (it travels to every machine) is not made from a browser');
            await shot('accounts-list');

            // Codex: a device sign-in started on the hub, its code shown here
            await testId('accounts-add-codex').click();
            await testId('account-step-device').waitFor({ timeout: 20000 });
            assert.equal((await testId('account-code').innerText()).trim(), 'ABCD-1234');
            assert.equal((await fs.readFile(path.join(temp, 'codex-login-type'), 'utf8')).trim(), 'chatgptDeviceCode', 'a hub without a screen never starts a localhost-callback sign-in');
            await shot('codex-device-code');
            await testId('account-open-link').click();
            assert.deepEqual(await page.evaluate(() => [window.bpOpened, window.bpCopied]), [['https://auth.openai.com/codex/device'], ['ABCD-1234']], 'one press copies the code and opens the page');
            assert.equal(await page.locator('[data-testid="account-state"]', { hasText: 'connected' }).count(), 0);
            // the person enters the code on the provider's page: the row turns connected with no press here
            await fs.writeFile(path.join(temp, 'codex-approved'), '1');
            await page.locator('[data-testid="account-state"]', { hasText: /^connected$/ }).first().waitFor({ timeout: 30000 });
            await shot('codex-connected');

            // Google: the link, and a box for the address the browser ended on (this computer is not the hub: that page does not load here)
            await testId('accounts-add-google').click();
            await testId('account-step-paste').waitFor({ timeout: 20000 });
            await testId('account-open-link').click();
            const opened = (await page.evaluate(() => window.bpOpened)).at(-1);
            const auth = new URL(opened);
            assert.equal(auth.origin + auth.pathname, googleBase + '/auth');
            const redirect = auth.searchParams.get('redirect_uri');
            assert.equal(redirect, 'http://127.0.0.1:' + nativePort + '/oauth/google', 'the hub\'s own loopback address: reachable only beside the hub');
            assert.equal(auth.searchParams.get('code_challenge_method'), 'S256'); assert.equal(auth.searchParams.get('access_type'), 'offline');
            await shot('google-waiting');
            await testId('account-code-input').fill(redirect + '?state=' + encodeURIComponent(auth.searchParams.get('state')) + '&code=' + encodeURIComponent('4/0-fixture-code') + '&scope=email');
            await testId('account-code-send').click();
            await page.getByText('alex@example.org').first().waitFor({ timeout: 20000 });
            assert.equal(await testId('account-code-input').count(), 0, 'the box is gone with the sign-in');
            assert.equal(traded.length, 1); assert.equal(traded[0].redirect_uri, redirect); assert.equal(traded[0].client_secret, 'fixture-client-secret');
            await shot('google-connected');
            const frames = JSON.stringify(await page.evaluate(() => document.body.innerText));
            assert.ok(!frames.includes('fixture-refresh') && !frames.includes('fixture-client-secret') && !frames.includes('ya29.'), 'no credential reaches the page');

            // what the page asked for, and what a browser is still refused
            const calls = await page.evaluate(() => window.bpCalls.filter(c => c[0].startsWith('account')).map(c => c.join(' ').trim()));
            assert.ok(calls.includes('accounts.page') && calls.includes('account.act add') && calls.includes('account.act code') && calls.includes('account.view'), calls.join(', '));
            const refused = await page.evaluate(() => new Promise((resolve, reject) => {
              const socket = new WebSocket('/ws?data=1&enc=json'); const out = {}; const asks = [
                ['account.act', { profile: 'p', action: 'remove' }], ['account.act', { profile: 'google:x', provider: 'google', action: 'bot:b1' }],
                ['account.act', { provider: 'claude-sync', action: 'add' }], ['accounts', { op: 'list' }], ['google', { op: 'view' }], ['machines.page', {}]];
              socket.onerror = () => reject(Error('fixture socket failed'));
              socket.onmessage = e => { if (typeof e.data !== 'string') return; const v = JSON.parse(e.data);
                if (v.t === 'hello') asks.forEach(([m, p], i) => socket.send(JSON.stringify({ id: i + 1, m, p })));
                if (v.t === 'reply') { out[v.id] = v.ok ? 'ok' : String(v.error?.message ?? v.error); if (Object.keys(out).length === asks.length) { socket.close(); resolve(out); } } };
            }));
            for (const [id, said] of Object.entries(refused)) assert.match(said, /not allowed for browser/, 'request ' + id + ' answered: ' + said);

            for (const [width, height] of [[820, 1180], [390, 844]]) { await page.setViewportSize({ width, height }); await shot('accounts-' + width); }
            assert.deepEqual(errors, [], 'page errors');
          });
          // the hub kept the accounts, as its own windows see them
          const pageNow = await rpc('accounts.page', {});
          const codex = pageNow.providers.find(p => p.provider === 'codex').accounts;
          assert.equal(codex.length, 1); assert.equal(codex[0].state, 'connected'); assert.equal(codex[0].email, 'sam@example.com');
          const g = pageNow.providers.find(p => p.provider === 'google').accounts;
          assert.equal(g.length, 1); assert.equal(g[0].email, 'alex@example.org'); assert.equal(g[0].state, 'connected');
          console.log(JSON.stringify({ ok: true, codex: codex[0].line, google: g[0].line }));
        } finally { ws.close(); }
      } finally {
        if (child.pid && child.exitCode === null) { try { process.kill(-child.pid, 'SIGTERM'); } catch { /* already gone */ } }
      }
    });
  } finally { google.stop(true); await fs.rm(temp, { recursive: true, force: true }); }
}

await main(process.argv[2], process.argv[3]);
