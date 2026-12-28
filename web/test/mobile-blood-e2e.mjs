// End-to-end verification of the Mobile (iOS & Android) data/1 viewer protocol
// against a Blood-backed hub with ZERO regular C++ KiCad on PATH.
//
// Usage:
//   cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub --no-run
//   BP_TMP=… bun web/test/mobile-blood-e2e.mjs <hub test binary>
//
// Never writes to live user data or source board repositories: copies boards into $BP_TMP.
import assert from 'node:assert/strict';
import { withTestTls } from '../../test/web/rig.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import { createServer } from 'node:net';
import os from 'node:os';
import path from 'node:path';

const [binary] = process.argv.slice(2);
assert.ok(binary && process.env.BP_TMP, 'usage: bun web/test/mobile-blood-e2e.mjs <hub test binary> (BP_TMP set)');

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

const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, 'mobile-kicad-blood-'));
const home = path.join(temp, 'hub');
const agents = path.join(temp, 'agents');

async function copyKicadFiles(srcDir, dstDir) {
  await fs.mkdir(dstDir, { recursive: true });
  const entries = await fs.readdir(srcDir, { withFileTypes: true }).catch(() => []);
  let copied = 0;
  for (const e of entries) {
    if (e.isDirectory() && e.name === 'sch') {
      await fs.cp(path.join(srcDir, e.name), path.join(dstDir, e.name), {
        recursive: true,
        filter: async (src) => {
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

const boards = [];
for (const cand of CANDIDATE_BOARDS) {
  const dst = path.join(temp, 'boards', cand.id);
  if ((await copyKicadFiles(cand.src, dst)) > 0) boards.push({ ...cand, dir: dst });
}
assert.ok(boards.length > 0, 'expected at least one board fixture');

await fs.mkdir(agents, { recursive: true });
const defaultProj = path.join(temp, 'project');
await fs.mkdir(defaultProj, { recursive: true });
await fs.writeFile(path.join(defaultProj, 'ecc83-pp.kicad_pro'), '{}');
await fs.writeFile(path.join(temp, 'registry-clock'), String(Date.now()));
await fs.writeFile(path.join(agents, 'claude'), '#!/bin/sh\nexec bun "$BP_WEB_STANDIN" "$@"\n', { mode: 0o700 });

const seedEvents = [];
let ts = Math.floor(Date.now() / 1000) - 60;
for (const b of boards) {
  seedEvents.push({ $: 'ProjectCreated', id: `p-${b.id}`, title: b.name, root: b.dir, at: ts++ });
  seedEvents.push({
    $: 'ThreadCreated',
    id: `t-${b.id}`,
    project: `p-${b.id}`,
    title: `${b.name} Mobile Blood E2E`,
    env: 'local',
    branch: '',
    worktree: '',
    provider: 'claude',
    model: '',
    at: ts++,
  });
  seedEvents.push({ $: 'MessagePosted', thread: `t-${b.id}`, msg: `m-${b.id}-1`, role: 'user', text: `Mobile inspect ${b.name}`, at: ts++ });
}
const seed = path.join(temp, 'seed.jsonl');
await fs.writeFile(seed, seedEvents.map((e) => JSON.stringify(e)).join('\n') + '\n');

const probe = createServer();
probe.listen(0, '127.0.0.1');
await once(probe, 'listening');
const nativePort = probe.address().port;
await new Promise((r) => probe.close(r));

// Scrub any regular KiCad directories from PATH to prove Blood-only mobile viewing.
const cleanPath = (process.env.PATH || '')
  .split(':')
  .filter((p) => p && !/kicad/i.test(p))
  .join(':');

const step = (name, extra = {}) => console.log(JSON.stringify({ step: name, ok: true, ...extra }));

function parseMobileSheets(rowsText) {
  return rowsText
    .split('\n')
    .map((line) => line.split('\t'))
    .filter((f) => f.length >= 4)
    .map((f, ordinal) => ({
      depth: Number(f[0]) || 0,
      leaf: f[1] === '1',
      name: f[2],
      file: f[3],
      ordinal,
      id: `${f[3]}|${ordinal}`,
    }));
}

try {
  await withTestTls(path.join(home, 'browser.sock'), async (tls) => {
    const env = {
      PATH: cleanPath,
      HOME: temp,
      XDG_RUNTIME_DIR: temp,
      TMPDIR: temp,
      BP_TMP: temp,
      BACKPLANE_VAULT_KEYRING: 'file',
      BP_WEB_MASK_FIXTURE: 'mobile-blood-e2e',
      BP_WEB_STANDIN: new URL('../../test/tools/claude_standin.ts', import.meta.url).pathname,
      BP_WEB_FIXTURE: temp,
      BACKPLANE_AGENTS: agents,
      BP_WEB_SEED_EVENTS: seed,
      BP_WEB_NATIVE_PORT: String(nativePort),
      BP_WEB_TLS_PORT: String(tls.port),
      BACKPLANE_NO_UPDATE: '1',
      BACKPLANE_ORDER_SERVER: 'http://127.0.0.1:9',
      BACKPLANE_KICAD_BLOOD: process.env.BACKPLANE_KICAD_BLOOD || path.join(HOME_DIR, 'Documents/Backplane/kicad-blood'),
      ...(process.env.KICAD_BLOOD_LIB ? { KICAD_BLOOD_LIB: process.env.KICAD_BLOOD_LIB } : {}),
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
        assert.ok(child.exitCode === null && i < 400, 'fixture hub failed to start: ' + Buffer.concat(logs).toString().slice(-2000));
        await Bun.sleep(50);
      }

      const credential = (await fs.readFile(path.join(home, 'token'), 'utf8')).trim();
      const ws = new WebSocket(`ws://127.0.0.1:${nativePort}/ws?data=1&enc=json`, {
        headers: { Authorization: 'Bearer ' + credential },
      });
      const replies = new Map();
      let binaryFrames = [];
      let lastSheets = null;
      let next = 0;
      ws.onmessage = (e) => {
        if (typeof e.data === 'string') {
          const f = JSON.parse(e.data);
          if (f.t === 'reply') replies.get(f.id)?.(f);
          else if (f.t === 'sheets') lastSheets = f;
        } else {
          const size = e.data instanceof ArrayBuffer ? e.data.byteLength : (e.data?.size ?? e.data?.length ?? 0);
          binaryFrames.push({ size, at: Date.now() });
        }
      };
      await new Promise((res, rej) => {
        ws.onopen = res;
        ws.onerror = () => rej(Error('data/1 connection failed'));
      });
      await Bun.sleep(500);

      const rpc = async (m, p) => {
        const id = ++next;
        const f = await new Promise((res, rej) => {
          const tm = setTimeout(() => rej(Error(m + ' timed out')), 30000);
          replies.set(id, (resp) => {
            clearTimeout(tm);
            res(resp);
          });
          ws.send(JSON.stringify({ id, m, p }));
        });
        replies.delete(id);
        return f;
      };

      const waitFrames = async (minCount, timeoutMs = 30000) => {
        const start = Date.now();
        while (binaryFrames.length < minCount && Date.now() - start < timeoutMs) await Bun.sleep(100);
        return binaryFrames.length;
      };

      const absOf = (dir, p) => (!p ? '' : path.isAbsolute(p) ? p : path.join(dir, p));
      try {
        for (const b of boards) {
          const tid = `t-${b.id}`;
          const files = await rpc('viewer.files', { thread: tid });
          assert.equal(files.ok, true, `${b.name}: viewer.files failed: ${JSON.stringify(files)}`);
          assert.ok(files.result?.pcb, `${b.name}: expected pcb in viewer.files`);
          assert.ok(files.result?.sch, `${b.name}: expected sch in viewer.files`);
          const pcbAbs = absOf(b.dir, files.result.pcb);
          const schAbs = absOf(b.dir, files.result.sch);

          const rail = await rpc('viewer.rail', { thread: tid, page: 'board', diff: false });
          assert.equal(rail.ok, true, `${b.name}: viewer.rail failed`);
          step(`${b.name}: mobile viewer.files + viewer.rail`, { pcb: path.basename(pcbAbs), sch: path.basename(schAbs) });

          // 1. Board 2D watch (streams plot frames over data/1 without regular KiCad)
          binaryFrames = [];
          const boardWatch = await rpc('viewer.watch', { thread: tid, kind: 'board', path: pcbAbs });
          assert.equal(boardWatch.ok, true, `${b.name}: viewer.watch board failed: ${JSON.stringify(boardWatch)}`);
          const boardFrames = await waitFrames(1, 30000);
          assert.ok(boardFrames > 0, `${b.name}: expected streamed 2D board plot frames over data/1`);

          // 2. Layers RPC (used by both iOS & Android layer sheets)
          const layers = await rpc('viewer.layers', { kind: 'board', present: 0x3fffff, off: 0, focus: '' });
          assert.equal(layers.ok, true, `${b.name}: viewer.layers failed`);
          assert.ok((layers.result?.layerList?.length ?? 0) > 0, `${b.name}: expected non-empty layerList`);
          step(`${b.name}: mobile 2D board plot + layers`, { boardFrames, layers: layers.result.layerList.length });

          // 3. Schematic 2D watch + multi-sheet/multi-instance hierarchy + child sheet navigation
          binaryFrames = [];
          lastSheets = null;
          const schWatch = await rpc('viewer.watch', { thread: tid, kind: 'schematic', path: schAbs, tree: schAbs, sheets: true });
          assert.equal(schWatch.ok, true, `${b.name}: viewer.watch schematic failed`);
          const schFrames = await waitFrames(1, 30000);
          assert.ok(schFrames > 0, `${b.name}: expected streamed 2D schematic plot frames over data/1`);
          for (let i = 0; i < 100 && !lastSheets; i++) await Bun.sleep(100);
          const parsedSheets = lastSheets ? parseMobileSheets(lastSheets.rows || '') : [];
          assert.ok(parsedSheets.length > 1, `${b.name}: expected multi-sheet rows over data/1, got ${parsedSheets.length} (lastSheets=${JSON.stringify(lastSheets)})`);
          if (b.id === 'qpp') {
            const chSheets = parsedSheets.filter((s) => path.basename(s.file) === 'channel.kicad_sch');
            assert.ok(chSheets.length >= 4, `QPP: expected 4 channel.kicad_sch rows for mobile, got ${chSheets.length}`);
            assert.equal(new Set(chSheets.map((s) => s.id)).size, chSheets.length, 'QPP: mobile sheet instance IDs must be unique');
          }
          const child = parsedSheets.find((s) => s.depth > 0);
          assert.ok(child, `${b.name}: expected child sheet row`);
          binaryFrames = [];
          const childWatch = await rpc('viewer.watch', { thread: tid, kind: 'schematic', path: child.file, tree: schAbs, sheets: true });
          assert.equal(childWatch.ok, true, `${b.name}: child sheet watch failed`);
          const childFrames = await waitFrames(1, 30000);
          assert.ok(childFrames > 0, `${b.name}: expected child sheet plot frames over data/1`);
          step(`${b.name}: mobile schematic + hierarchy + child sheet`, {
            schFrames,
            sheets: parsedSheets.length,
            child: path.basename(child.file),
            childFrames,
          });

          // 4. 3D viewer watch (mesh stream over data/1)
          binaryFrames = [];
          const watch3d = await rpc('viewer.watch', { thread: tid, kind: '3d', path: pcbAbs });
          assert.equal(watch3d.ok, true, `${b.name}: viewer.watch 3d failed`);
          const meshFrames = await waitFrames(1, 45000);
          assert.ok(meshFrames > 0, `${b.name}: expected 3D mesh frame over data/1`);
          step(`${b.name}: mobile 3D mesh streamed over data/1`, { meshFrames, totalBytes: binaryFrames.reduce((a, f) => a + f.size, 0) });

          // 5. Selection / Blood scene check
          const scene = await rpc('kicad.blood.scene', { root: b.dir, path: pcbAbs });
          assert.equal(scene.ok, true, `${b.name}: kicad.blood.scene failed`);
          assert.ok((scene.result?.items?.length ?? 0) > 0, `${b.name}: expected selectable items`);
          await rpc('viewer.watch', { thread: tid, kind: '' });
          step(`${b.name}: mobile selection/scene verified`, { items: scene.result.items.length });
        }
      } finally {
        ws.close();
      }
    } catch (e) {
      const said = Buffer.concat(logs).toString().split('\n').filter((l) => /kicad|blood|error|panic/i.test(l));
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
