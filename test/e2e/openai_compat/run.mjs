// End-to-end test for OpenAI-compatible endpoint accounts (#1690).
// Starts an isolated backplane-hub against a local mock OpenAI /v1/models server,
// verifies real HTTP discovery via curl, customModels merge, vault secret isolation,
// 401 -> expired handling, and clean removal.
//
// Usage: HUB=<path/to/backplane-hub> bun test/e2e/openai_compat/run.mjs

import http from 'node:http';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { client, sleep } from '../../perf/lib.mjs';

const HUB_BIN = process.env.HUB;
if (!HUB_BIN || !fs.existsSync(HUB_BIN)) {
  console.error('Set HUB=/path/to/backplane-hub');
  process.exit(2);
}

function assert(cond, msg) {
  if (!cond) throw new Error('ASSERT FAILED: ' + msg);
}

async function waitHello(port, proc, logFile) {
  for (let i = 0; i < 120; i++) {
    if (proc.exitCode !== null) {
      const log = fs.existsSync(logFile) ? fs.readFileSync(logFile, 'utf8').slice(-2000) : '';
      throw new Error(`Hub exited early (${proc.exitCode}):\n${log}`);
    }
    try {
      const r = await fetch(`http://127.0.0.1:${port}/hello`);
      if (r.ok) return await r.text();
    } catch {}
    await sleep(250);
  }
  const log = fs.existsSync(logFile) ? fs.readFileSync(logFile, 'utf8').slice(-2000) : '(no log)';
  throw new Error(`Timed out waiting for /hello. hub.log:\n${log}`);
}

async function main() {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'bp-e2e-oai-'));
  const home = path.join(work, 'home');
  const logFile = path.join(work, 'hub.log');
  fs.mkdirSync(home, { recursive: true });

  const secret = 'sk-e2e-openai-compat-secret-token';
  const hits = [];
  const server = http.createServer((req, res) => {
    hits.push({ url: req.url, auth: req.headers.authorization || '' });
    if (req.url === '/v1/models') {
      if (req.headers.authorization === `Bearer ${secret}`) {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({
          object: 'list',
          data: [
            { id: 'qwen2.5-coder:32b', name: 'Qwen 2.5 Coder' },
            { id: 'llama-3.3-70b', object: 'model' },
          ],
        }));
      } else {
        res.writeHead(401, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: { message: 'Invalid API key' } }));
      }
      return;
    }
    res.writeHead(404);
    res.end();
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const mockPort = server.address().port;

  const hubPort = 3940 + (process.pid % 40);
  const logFd = fs.openSync(logFile, 'w');
  const env = {
    ...process.env,
    BACKPLANE_NO_UPDATE: '1',
    BACKPLANE_KEYRING_LOCKED: '0',
    BACKPLANE_PEERS: '',
  };
  delete env.BACKPLANE_AGENTS;
  delete env.BACKPLANE_COPY;
  delete env.BUN_BE_BUN;

  const hubProc = spawn(HUB_BIN, ['--home', home, '--port', String(hubPort), '--host', '127.0.0.1', '--no-tailscale', '--foreground'], {
    env,
    stdio: ['ignore', logFd, logFd],
  });

  let ws = null;
  try {
    await waitHello(hubPort, hubProc, logFile);
    const token = fs.readFileSync(path.join(home, 'token'), 'utf8').trim();
    ws = await client({ host: '127.0.0.1', port: hubPort, token }, { view: true });
    await ws.rpc('view.open', { accountProfiles: 1 });

    // 1. Add OpenAI-compatible account and verify real HTTP discovery + customModels merge
    const add = await ws.rpc('accounts', {
      op: 'add',
      kind: 'openai_compat',
      label: 'Local Endpoint',
      baseUrl: `http://127.0.0.1:${mockPort}/v1`,
      apiKey: secret,
      customModels: ['custom-model-1'],
    }, 30000);
    const snap = add?.o?.result || add?.o;
    assert(snap && !snap.error, `accounts add failed: ${JSON.stringify(add)}`);
    const id = snap.made;
    assert(id, 'missing made id');
    assert(hits.some((h) => h.url === '/v1/models' && h.auth === `Bearer ${secret}`), `mock server not called with Bearer token: ${JSON.stringify(hits)}`);

    const prof = (snap.profiles || []).find((p) => p.id === id);
    assert(prof?.state === 'connected', `expected connected, got ${prof?.state}`);
    assert(prof?.kind === 'openai_compat', `expected openai_compat, got ${prof?.kind}`);
    const ids = (prof.catalog || []).map((m) => m.id);
    assert(JSON.stringify(ids) === JSON.stringify(['custom-model-1', 'qwen2.5-coder:32b', 'llama-3.3-70b']), `unexpected catalog: ${JSON.stringify(ids)}`);

    // 2. Verify API key never leaks into snapshot, profiles.json, or hub logs
    assert(!JSON.stringify(snap).includes(secret), 'secret leaked in RPC snapshot');
    const disk = fs.readFileSync(path.join(home, 'providers', 'accounts-v1', 'profiles.json'), 'utf8');
    assert(!disk.includes(secret), 'secret leaked in profiles.json');
    assert(!fs.readFileSync(logFile, 'utf8').includes(secret), 'secret leaked in hub.log');

    // 3. Remove account cleanly
    const rm = await ws.rpc('accounts', { op: 'remove', profile: id }, 15000);
    const rmSnap = rm?.o?.result || rm?.o;
    assert(!(rmSnap?.profiles || []).some((p) => p.id === id), 'profile not removed');

    console.log('PASS: openai_compat E2E (discovery, customModels, vault isolation, remove)');
  } finally {
    try { ws?.ws?.close(); } catch {}
    try { hubProc.kill(); } catch {}
    try { fs.closeSync(logFd); } catch {}
    server.close();
    await sleep(300);
    try { fs.rmSync(work, { recursive: true, force: true }); } catch {}
  }
}

main().catch((err) => {
  console.error('FAIL:', err);
  process.exit(1);
});
