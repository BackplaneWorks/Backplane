// Self-contained end-to-end test for rigid-flex 3D rendering (pcb3d).
// Creates a synthetic 20x10 mm rigid-flex .kicad_pcb + .kicad_pcb.backplane.json,
// runs an isolated backplane-hub, subscribes via kicad.watch (kind: "3d"),
// and parses the generated GLB to verify both pcb3d_laminate (thick FR4) and
// pcb3d_flex_laminate (thin amber polyimide) meshes and Z thicknesses.
//
// Usage: HUB=<path/to/backplane-hub> bun test/pcb3d/rigid_flex_e2e.mjs

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { client, sleep } from '../perf/lib.mjs';

const HUB_BIN = process.env.HUB;
if (!HUB_BIN || !fs.existsSync(HUB_BIN)) {
  console.error('Set HUB=/path/to/backplane-hub');
  process.exit(2);
}

function assert(cond, msg) {
  if (!cond) throw new Error('ASSERT FAILED: ' + msg);
}

const SYNTH_PCB = `(kicad_pcb
  (version 20240108)
  (generator "e2e-test")
  (general (thickness 1.6))
  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (gr_line (start 0 0) (end 20 0) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (gr_line (start 20 0) (end 20 10) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (gr_line (start 20 10) (end 0 10) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (gr_line (start 0 10) (end 0 0) (stroke (width 0.1)) (layer "Edge.Cuts"))
  (segment (start 2 5) (end 18 5) (width 0.3) (layer "F.Cu") (net 0))
)
`;

const SYNTH_META = JSON.stringify({
  format: 'backplane-kicad-metadata',
  version: 2,
  extensions: {
    root: {
      board_structure: {
        stacks: [
          { id: 'rigid2', kind: 'rigid', layers: [], materials: [] },
          {
            id: 'flex2',
            kind: 'flex',
            layers: [
              { global_copper_layer: 0, material_id: 'cu_flex', z_offset_nm: 0 },
              { global_copper_layer: -1, material_id: 'pi_core', z_offset_nm: 18000 },
              { global_copper_layer: 31, material_id: 'cu_flex', z_offset_nm: 68000 },
            ],
            materials: [
              { id: 'cu_flex', thickness_nm: 18000 },
              { id: 'pi_core', thickness_nm: 50000 },
            ],
          },
        ],
        coverlays: [
          { id: 'cv_top', region_id: 'flex', top: true, thickness_nm: 25000, adhesive_thickness_nm: 25000, coverage: { outline: [], holes: [] } },
          { id: 'cv_bot', region_id: 'flex', top: false, thickness_nm: 25000, adhesive_thickness_nm: 25000, coverage: { outline: [], holes: [] } },
        ],
        regions: [
          { id: 'main', stack_id: 'rigid2', shape: { outline: [[0, 0], [10000000, 0], [10000000, 10000000], [0, 10000000]], holes: [] } },
          { id: 'flex', stack_id: 'flex2', shape: { outline: [[10000000, 0], [20000000, 0], [20000000, 10000000], [10000000, 10000000]], holes: [] } },
        ],
      },
    },
  },
});

function parseGlbJson(glbPath) {
  const buf = fs.readFileSync(glbPath);
  assert(buf.readUInt32LE(0) === 0x46546c67, 'GLB magic mismatch');
  const jsonLen = buf.readUInt32LE(12);
  assert(buf.readUInt32LE(16) === 0x4e4f534a, 'GLB JSON chunk missing');
  return JSON.parse(buf.subarray(20, 20 + jsonLen).toString('utf8'));
}

async function waitHello(port, proc, logFile) {
  for (let i = 0; i < 120; i++) {
    if (proc.exitCode !== null) {
      throw new Error(`Hub exited early (${proc.exitCode}):\n${fs.readFileSync(logFile, 'utf8').slice(-2000)}`);
    }
    try {
      const r = await fetch(`http://127.0.0.1:${port}/hello`);
      if (r.ok) return;
    } catch {}
    await sleep(250);
  }
  throw new Error('Timed out waiting for /hello');
}

function modelsCacheDir() {
  if (process.platform === 'win32' && process.env.LOCALAPPDATA) {
    return path.join(process.env.LOCALAPPDATA, 'Backplane', 'cache', 'models');
  }
  if (process.platform === 'darwin') {
    return path.join(os.homedir(), 'Library', 'Caches', 'Backplane', 'models');
  }
  return path.join(os.homedir(), '.cache', 'backplane-bend', 'models');
}

async function main() {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'bp-e2e-rf3d-'));
  const home = path.join(work, 'home');
  const proj = path.join(work, 'proj');
  const logFile = path.join(work, 'hub.log');
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(proj, { recursive: true });

  const pcbPath = path.join(proj, 'synth_rf.kicad_pcb');
  fs.writeFileSync(pcbPath, SYNTH_PCB);
  fs.writeFileSync(pcbPath + '.backplane.json', SYNTH_META);
  fs.writeFileSync(path.join(proj, 'synth_rf.kicad_pro'), JSON.stringify({ meta: { filename: 'synth_rf.kicad_pro', version: 1 } }));

  const hubPort = 3960 + (process.pid % 30);
  const logFd = fs.openSync(logFile, 'w');
  const env = { ...process.env, BACKPLANE_NO_UPDATE: '1', BACKPLANE_KEYRING_LOCKED: '0', BACKPLANE_PEERS: '' };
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

    const projNorm = proj.replace(/\\/g, '/');
    const pcbNorm = pcbPath.replace(/\\/g, '/');
    const prAdd = await ws.rpc('project.add', { path: projNorm }, 10000);
    assert(prAdd?.o?.ok, `project.add failed: ${JSON.stringify(prAdd)}`);

    const tStart = Date.now() - 1000;
    const wRes = await ws.rpc('kicad.watch', { kind: '3d', root: projNorm, path: pcbNorm }, 30000);
    assert(wRes?.o?.ok, `kicad.watch failed: ${JSON.stringify(wRes)}`);

    const cacheDir = modelsCacheDir();
    let glbPath = null;
    for (let i = 0; i < 60; i++) {
      const logTxt = fs.readFileSync(logFile, 'utf8');
      if (logTxt.includes('pcb3d:') && logTxt.includes('synth_rf.kicad_pcb')) {
        await sleep(500);
        if (fs.existsSync(cacheDir)) {
          const hits = fs.readdirSync(cacheDir, { recursive: true })
            .map((f) => path.join(cacheDir, f.toString()))
            .filter((f) => f.endsWith('.glb') && fs.statSync(f).mtimeMs >= tStart);
          if (hits.length > 0) {
            hits.sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
            glbPath = hits[0];
            break;
          }
        }
      }
      await sleep(250);
    }

    assert(glbPath, `Expected freshly generated GLB in ${cacheDir}`);
    const glb = parseGlbJson(glbPath);
    const names = (glb.meshes || []).map((m) => m.name);
    assert(names.includes('pcb3d_laminate'), `missing pcb3d_laminate: ${names}`);
    assert(names.includes('pcb3d_flex_laminate'), `missing pcb3d_flex_laminate: ${names}`);

    const lam = glb.accessors[glb.meshes[names.indexOf('pcb3d_laminate')].primitives[0].attributes.POSITION];
    const flex = glb.accessors[glb.meshes[names.indexOf('pcb3d_flex_laminate')].primitives[0].attributes.POSITION];
    const rigidMm = (lam.max[1] - lam.min[1]) * 1000;
    const flexMm = (flex.max[1] - flex.min[1]) * 1000;
    assert(rigidMm > 1.4 && flexMm > 0.1 && flexMm < 0.3, `unexpected rigid=${rigidMm.toFixed(3)}mm flex=${flexMm.toFixed(3)}mm`);
    console.log(`PASS: rigid-flex 3D E2E (rigid=${rigidMm.toFixed(3)}mm, flex=${flexMm.toFixed(3)}mm, meshes=[${names.join(', ')}])`);
  } finally {
    try { ws?.ws?.close(); } catch {}
    try { hubProc.kill(); } catch {}
    try { fs.closeSync(logFd); } catch {}
    await sleep(300);
    try { fs.rmSync(work, { recursive: true, force: true }); } catch {}
  }
}

main().catch((err) => {
  console.error('FAIL:', err);
  process.exit(1);
});
