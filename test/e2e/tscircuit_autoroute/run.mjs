// Self-contained E2E test for Backplane's external tscircuit autorouter runner
// (`scripts/tscircuit-autoroute.mjs` + `@tscircuit/capacity-autorouter`).
// Verifies:
//   1. --probe returns { ok: true, installed: true, version }
//   2. Multi-net SimpleRouteJson with per-net nominalTraceWidth, clearances, polygon outline,
//      and a central keepout obstacle solves cleanly with valid wire/via routes
//   3. Empty stdin returns structured JSON error and non-zero exit
//
// Usage: bun test/e2e/tscircuit_autoroute/run.mjs

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const runner = path.resolve(__dirname, '../../../scripts/tscircuit-autoroute.mjs');

function assert(cond, msg) {
  if (!cond) throw new Error('ASSERT FAILED: ' + msg);
}

// 1. --probe mode
const probe = spawnSync(process.execPath, [runner, '--probe'], { encoding: 'utf8', timeout: 15000 });
assert(probe.status === 0, `--probe exited ${probe.status}: ${probe.stdout} ${probe.stderr}`);
const probeJson = JSON.parse(probe.stdout.trim());
assert(probeJson.ok === true && probeJson.installed === true && probeJson.version, `unexpected probe: ${probe.stdout}`);

// 2. Multi-net solve with per-net nominalTraceWidth + clearances + polygon outline
const srj = {
  layerCount: 2,
  minTraceWidth: 0.15,
  minViaDiameter: 0.6,
  minBoardEdgeClearance: 0.3,
  minTraceToPadEdgeClearance: 0.15,
  bounds: { minX: 0, maxX: 40, minY: 0, maxY: 25 },
  outline: [{ x: 0, y: 0 }, { x: 40, y: 0 }, { x: 40, y: 25 }, { x: 0, y: 25 }],
  obstacles: [
    { type: 'rect', layers: ['top'], center: { x: 5, y: 8 }, width: 1.0, height: 1.0, connectedTo: ['PWR_3V3'] },
    { type: 'rect', layers: ['top'], center: { x: 35, y: 8 }, width: 1.0, height: 1.0, connectedTo: ['PWR_3V3'] },
    { type: 'rect', layers: ['top'], center: { x: 5, y: 17 }, width: 1.0, height: 1.0, connectedTo: ['NET_SCL'] },
    { type: 'rect', layers: ['top'], center: { x: 35, y: 17 }, width: 1.0, height: 1.0, connectedTo: ['NET_SCL'] },
    { type: 'rect', layers: ['top'], center: { x: 20, y: 12.5 }, width: 6.0, height: 14.0, connectedTo: [] },
  ],
  connections: [
    { name: 'PWR_3V3', nominalTraceWidth: 0.4, pointsToConnect: [{ x: 5, y: 8, layer: 'top' }, { x: 35, y: 8, layer: 'top' }] },
    { name: 'NET_SCL', nominalTraceWidth: 0.15, pointsToConnect: [{ x: 5, y: 17, layer: 'top' }, { x: 35, y: 17, layer: 'top' }] },
  ],
};

const res = spawnSync(process.execPath, [runner], {
  input: JSON.stringify(srj),
  encoding: 'utf8',
  timeout: 60000,
});
assert(res.status === 0, `runner exited ${res.status}: stdout=${res.stdout} stderr=${res.stderr}`);
const out = JSON.parse(res.stdout.trim());
assert(out.ok === true && out.solved === true && out.failed === false, `solve failed: ${res.stdout}`);
assert(Array.isArray(out.traces) && out.traces.length >= 2, `expected >= 2 traces, got ${out.traces?.length}`);
const routedNets = new Set(out.traces.map((t) => t.connection_name));
assert(routedNets.has('PWR_3V3') && routedNets.has('NET_SCL'), `missing routed nets: ${[...routedNets]}`);
for (const tr of out.traces) {
  assert(Array.isArray(tr.route) && tr.route.length >= 2, `empty route for ${tr.connection_name}`);
}

// 3. Native bus length-matching + differential pair skew test (AutoroutingPipelineSolver Pipeline 9)
const lmSrj = {
  layerCount: 4,
  minTraceWidth: 0.12,
  minViaDiameter: 0.4,
  defaultViaDiameter: 0.4,
  bounds: { minX: 0, maxX: 40, minY: 0, maxY: 30 },
  obstacles: [],
  connections: [
    { name: 'DQ0', busId: 'lane0', pointsToConnect: [{ x: 5, y: 8, layer: 'top' }, { x: 30, y: 8, layer: 'top' }] },
    { name: 'DQ1', busId: 'lane0', pointsToConnect: [{ x: 5, y: 10, layer: 'top' }, { x: 24, y: 10, layer: 'top' }] },
    { name: 'DQS0_P', busId: 'lane0', pointsToConnect: [{ x: 5, y: 14, layer: 'top' }, { x: 35, y: 14, layer: 'top' }] },
    { name: 'DQS0_N', busId: 'lane0', pointsToConnect: [{ x: 5, y: 15, layer: 'top' }, { x: 35, y: 15, layer: 'top' }] },
  ],
  differentialPairs: [
    { connectionNames: ['DQS0_P', 'DQS0_N'], lengthTolerance: 0.15, traceGap: 0.15 },
  ],
  buses: [
    { busId: 'lane0', name: 'lane0', connectionNames: ['DQ0', 'DQ1', 'DQS0_P', 'DQS0_N'], maxLengthSkew: 0.5 },
  ],
};
const lmRes = spawnSync(process.execPath, [runner], { input: JSON.stringify(lmSrj), encoding: 'utf8', timeout: 60000 });
assert(lmRes.status === 0, `length-matching exited ${lmRes.status}: ${lmRes.stdout} ${lmRes.stderr}`);
const lmOut = JSON.parse(lmRes.stdout.trim());
assert(lmOut.ok === true && lmOut.solved === true, `length-matching failed: ${lmRes.stdout}`);
const lens = {};
for (const tr of lmOut.traces || []) {
  let l = 0;
  for (let i = 1; i < tr.route.length; i++) {
    const a = tr.route[i - 1], b = tr.route[i];
    if (a.route_type === 'wire' && b.route_type === 'wire') l += Math.hypot(b.x - a.x, b.y - a.y);
  }
  lens[tr.connection_name] = l;
}
const vals = Object.values(lens);
const busSkew = Math.max(...vals) - Math.min(...vals);
const dpSkew = Math.abs(lens.DQS0_P - lens.DQS0_N);
assert(busSkew <= 0.5, `expected bus skew <= 0.5 mm, got ${busSkew.toFixed(3)} mm (${JSON.stringify(lens)})`);
assert(dpSkew <= 0.15, `expected DQS diff pair skew <= 0.15 mm, got ${dpSkew.toFixed(3)} mm`);

// 4. Standalone LengthMatchingSolver mode (_mode: "length_match") on already-routed traces
const tuneSrj = {
  _mode: 'length_match',
  layerCount: 6,
  bounds: { minX: 0, maxX: 45, minY: 0, maxY: 30 },
  obstacles: [],
  obstacleMargin: 0.15,
  minMeanderGap: 0.25,
  hdRoutes: [
    { connectionName: 'DQS0_P', traceThickness: 0.12, viaDiameter: 0.4, vias: [], route: [{ x: 10, y: 10, z: 1 }, { x: 32, y: 10, z: 1 }] },
    { connectionName: 'DQS0_N', traceThickness: 0.12, viaDiameter: 0.4, vias: [], route: [{ x: 10, y: 11.5, z: 1 }, { x: 30, y: 11.5, z: 1 }] },
    { connectionName: 'DQ0', traceThickness: 0.12, viaDiameter: 0.4, vias: [], route: [{ x: 10, y: 15, z: 1 }, { x: 26, y: 15, z: 1 }] },
  ],
  connections: [
    { name: 'DQS0_P', pointsToConnect: [{ x: 10, y: 10, layer: 'inner1' }, { x: 32, y: 10, layer: 'inner1' }] },
    { name: 'DQS0_N', pointsToConnect: [{ x: 10, y: 11.5, layer: 'inner1' }, { x: 30, y: 11.5, layer: 'inner1' }] },
    { name: 'DQ0', pointsToConnect: [{ x: 10, y: 15, layer: 'inner1' }, { x: 26, y: 15, layer: 'inner1' }] },
  ],
  differentialPairs: [{ connectionNames: ['DQS0_P', 'DQS0_N'], lengthTolerance: 0.15 }],
  buses: [{ busId: 'lane0', connectionNames: ['DQS0_P', 'DQS0_N', 'DQ0'], maxLengthSkew: 0.5 }],
};
const tuneRes = spawnSync(process.execPath, [runner], { input: JSON.stringify(tuneSrj), encoding: 'utf8', timeout: 60000 });
const isBun = Boolean(process.versions?.bun);
let tuneSummary = 'skipped(node/no-js-lm)';
if (tuneRes.status === 0) {
  const tuneOut = JSON.parse(tuneRes.stdout.trim());
  assert(tuneOut.ok === true && tuneOut.solved === true && tuneOut.solver === 'LengthMatchingSolver', `tune failed: ${tuneRes.stdout}`);
  const tuneLens = {};
  for (const tr of tuneOut.traces || []) {
    let l = 0;
    for (let i = 1; i < tr.route.length; i++) {
      const a = tr.route[i - 1], b = tr.route[i];
      if (a.route_type === 'wire' && b.route_type === 'wire') l += Math.hypot(b.x - a.x, b.y - a.y);
    }
    tuneLens[tr.connection_name] = l;
  }
  const tuneVals = Object.values(tuneLens);
  const tuneSkew = Math.max(...tuneVals) - Math.min(...tuneVals);
  assert(tuneSkew <= 0.5, `expected standalone tune skew <= 0.5 mm, got ${tuneSkew.toFixed(3)} mm (${JSON.stringify(tuneLens)})`);
  tuneSummary = `${tuneSkew.toFixed(3)}mm in ${tuneOut.elapsed_ms}ms`;
} else {
  const tuneErr = JSON.parse(tuneRes.stdout.trim());
  assert(
    tuneErr.ok === false && typeof tuneErr.error === 'string' &&
      (tuneErr.error.includes('not installed') || (!isBun && tuneErr.error.includes('requires Bun'))),
    `unexpected tune failure (bun=${isBun}): ${tuneRes.stdout} ${tuneRes.stderr}`,
  );
}

// 5. Custom project rules hook (_rules_hook) with transformSrj + solverOptions across OS path formats
const hookDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bp-tsci-hook-'));
let hookApplied = false;
try {
  const hookFile = path.join(hookDir, 'rules-hook.mjs');
  fs.writeFileSync(
    hookFile,
    `export function transformSrj(srj, ctx) {\n` +
      `  return { srj: { ...srj, minTraceWidth: Math.max(srj.minTraceWidth || 0.15, 0.2) }, solverOptions: { ...(ctx.solverOptions || {}), effort: 1 } };\n` +
      `}\n`,
    'utf8',
  );
  const hookSrj = { ...srj, _rules_hook: hookFile };
  const hookRes = spawnSync(process.execPath, [runner], { input: JSON.stringify(hookSrj), encoding: 'utf8', timeout: 60000 });
  assert(hookRes.status === 0, `rules hook exited ${hookRes.status}: ${hookRes.stdout} ${hookRes.stderr}`);
  const hookOut = JSON.parse(hookRes.stdout.trim());
  assert(hookOut.ok === true && hookOut.solved === true && hookOut.hook_applied === true, `rules hook failed: ${hookRes.stdout}`);
  assert(hookOut.solver_options?.effort === 1, `expected solver_options.effort=1: ${hookRes.stdout}`);
  hookApplied = true;
} finally {
  fs.rmSync(hookDir, { recursive: true, force: true });
}

// 6. Empty stdin returns structured JSON error and non-zero exit
const bad = spawnSync(process.execPath, [runner], {
  input: '',
  encoding: 'utf8',
  timeout: 15000,
});
assert(bad.status !== 0, 'expected non-zero exit on empty stdin');
const badJson = JSON.parse(bad.stdout.trim());
assert(badJson.ok === false && typeof badJson.error === 'string', `unexpected error shape: ${bad.stdout}`);

console.log(`PASS: tscircuit autorouter E2E (runtime=${path.basename(process.execPath)}, version=${probeJson.version}, busSkew=${busSkew.toFixed(3)}mm, dpSkew=${dpSkew.toFixed(3)}mm, standaloneTune=${tuneSummary}, hookApplied=${hookApplied})`);
