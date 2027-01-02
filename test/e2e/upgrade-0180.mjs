// Set BP_TMP to a scratch directory. Run with bun test/e2e/upgrade-0180.mjs OLD_HUB NEW_HUB.
// For harness validation only, pass --self-test and a single development hub.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {createHash} from 'node:crypto';
import {createServer} from 'node:net';
import {client, sleep} from '../perf/lib.mjs';
import {decode} from '../wire.mjs';

const [oldBin, newBin] = process.argv.slice(2);
const selfTest = oldBin === '--self-test';
assert(oldBin && newBin && process.env.BP_TMP, 'Set BP_TMP and supply OLD_HUB NEW_HUB');
const root = mkdtempSync(join(resolve(process.env.BP_TMP), 'bp-upgrade-'));
const original = join(root, 'original'), copy = join(root, 'copy');
const project = join(root, 'project'), agents = join(root, 'standins');
for (const dir of [original, project, agents]) mkdirSync(dir);
const marker = join(project, 'fixture.txt');
writeFileSync(marker, 'preserve me\n');
const read = file => readFileSync(file, 'utf8');
const snapshot = dir => readdirSync(dir, {recursive:true, withFileTypes:true})
  .filter(item => item.isFile()).map(item => {
    const file = join(item.parentPath, item.name);
    return [file, createHash('sha256').update(readFileSync(file)).digest('hex')];
  }).sort();

async function run(bin, home, version, check) {
  const server = createServer();
  await new Promise((ok, fail) => server.once('error', fail).listen(0, '127.0.0.1', ok));
  const {port} = server.address();
  await new Promise(ok => server.close(ok));
  assert(port >= 3799);
  const env = {HOME:root, USERPROFILE:root, APPDATA:root, LOCALAPPDATA:root,
    PATH:process.env.PATH, TMPDIR:root, TEMP:root, TMP:root,
    BACKPLANE_COPY:'1', BACKPLANE_VAULT_KEYRING:'file', BACKPLANE_AGENTS:agents, BACKPLANE_NO_UPDATE:'1',
    BACKPLANE_ORDER_SERVER:'http://127.0.0.1:9', BACKPLANE_NO_SCOPE:'1'};
  if (process.platform === 'win32') {
    for (const [key, value] of Object.entries(process.env)) {
      if (['SYSTEMROOT','SYSTEMDRIVE','WINDIR','COMSPEC','PATHEXT','PATH'].includes(key.toUpperCase()))
        env[key.toUpperCase()] = value;
    }
  }
  const hub = spawn(resolve(bin), ['--home',home,'--port',String(port),'--host','127.0.0.1',
    '--no-tailscale','--foreground'], {env, cwd:root, stdio:['ignore','inherit','inherit']});
  const exited = new Promise(ok => hub.once('exit', ok).once('error', ok));
  let conn;
  try {
    let hello;
    for (let attempt = 0; attempt < 300 && hub.exitCode == null; attempt++) {
      try {
        const response = await fetch('http://127.0.0.1:'+port+'/hello', {signal:AbortSignal.timeout(1000)});
        if (response.ok) { hello = decode(await response.arrayBuffer()); break; }
      } catch {}
      await sleep(100);
    }
    assert(hello, 'hub unavailable');
    assert.equal(Number(read(join(home,'hub.lock')).split(' ')[0]), hub.pid);
    console.log(version, JSON.stringify(hello));
    if (!selfTest) assert.match(hello.backplane, version);
    assert.equal(hello.busy, 0);
    conn = await client({host:'127.0.0.1', port, token:read(join(home,'token')).trim()});
    await check(async (method, params) => {
      const result = (await conn.rpc(method, params))?.o;
      assert(result?.ok, method+' '+(result?.error ?? 'timed out'));
      return result;
    }, async predicate => {
      const event = await conn.until(10000, () => conn.logItems.find(predicate));
      assert(event, 'missing event in hub replay: '+predicate);
      return event;
    });
  } finally {
    conn?.ws.close();
    hub.kill('SIGTERM');
    let forced = process.platform === 'win32'; // Windows SIGTERM terminates immediately.
    const timeout = setTimeout(() => { forced = true; hub.kill('SIGKILL'); }, 10000);
    await exited;
    clearTimeout(timeout);
    console.log(home === original ? 'original' : 'copy', forced ? 'hard stop' : 'SIGTERM',
      'exit code', hub.exitCode, 'signal', hub.signalCode);
  }
}

let thread, projectId;
const nextVersion = /^0\.18\.0(?:[-+]|$)/;
try {
  await run(selfTest ? newBin : oldBin, original, /^0\.17\.6$/, async (rpc, seen) => {
    await rpc('project.add', {path:project.replaceAll('\\','/')});
    projectId = (await seen(e => e.$ === 'ProjectCreated' && e.title === 'project')).id;
    thread = (await rpc('thread.create', {project:projectId, env:'local', title:'Before upgrade'})).thread;
    assert(thread);
    await rpc('thread.pin', {thread});
    await seen(e => e.$ === 'ThreadPinned' && e.id === thread && e.pinned);
  });
  const before = snapshot(original);
  cpSync(original, copy, {recursive:true});
  const verify = async seen => {
    await seen(e => e.$ === 'ProjectCreated' && e.id === projectId);
    await seen(e => e.$ === 'ThreadCreated' && e.id === thread && e.project === projectId && e.title === 'Before upgrade');
    await seen(e => e.$ === 'ThreadPinned' && e.id === thread && e.pinned);
  };
  const renamed = e => e.$ === 'ThreadRenamed' && e.id === thread && e.title === 'After upgrade';
  await run(newBin, copy, nextVersion, async (rpc, seen) => {
    await verify(seen);
    await rpc('thread.rename', {thread, title:'After upgrade'});
    await seen(renamed);
  });
  await run(newBin, copy, nextVersion, async (rpc, seen) => {
    await verify(seen);
    await seen(renamed);
    await rpc('thread.unpin', {thread});
    await seen(e => e.$ === 'ThreadPinned' && e.id === thread && e.pinned === false);
  });
  assert.deepEqual(snapshot(original), before);
  assert.equal(read(marker), 'preserve me\n');
  console.log(selfTest ? 'Harness self-test only' : '0.17.6 to 0.18.0', 'passed replay, rename, restart, unpin and source integrity');
} finally {
  rmSync(root, {recursive:true, force:true});
}
