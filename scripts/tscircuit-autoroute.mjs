#!/usr/bin/env node
// External tscircuit autorouter runner for Backplane's `kicad_edit` `route` op (`engine: "tscircuit"`).
//
// Modes:
//   --probe   Check whether @tscircuit/capacity-autorouter is installed and print { ok, installed, version }.
//   (stdin)   Read a SimpleRouteJson object on stdin, run CapacityMeshSolver with throttled JSON progress
//             on stderr, and write { ok, solved, failed, traces, elapsed_ms } JSON to stdout.
//
// Install once:
//   bun add -g @tscircuit/capacity-autorouter
//   (or npm install -g @tscircuit/capacity-autorouter)
// Or point BACKPLANE_TSCIRCUIT_RUNNER at any custom executable speaking the same stdin/stdout JSON contract.

import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { pathToFileURL } from 'node:url';

// Polyfill ES2025 Iterator Helpers (Iterator.prototype.map/filter/flatMap/toArray/...) for Node 20 LTS,
// since @tscircuit/capacity-autorouter uses Map.prototype.entries().map(...).
const _iterProto = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));
if (_iterProto && typeof _iterProto.map !== 'function') {
  _iterProto.map = function* (fn) { let i = 0; for (const v of this) yield fn(v, i++); };
  _iterProto.filter = function* (fn) { let i = 0; for (const v of this) if (fn(v, i++)) yield v; };
  _iterProto.flatMap = function* (fn) { let i = 0; for (const v of this) yield* fn(v, i++); };
  _iterProto.take = function* (n) { let i = 0; for (const v of this) { if (i++ >= n) break; yield v; } };
  _iterProto.drop = function* (n) { let i = 0; for (const v of this) { if (i++ >= n) yield v; } };
  _iterProto.toArray = function () { return Array.from(this); };
  _iterProto.forEach = function (fn) { let i = 0; for (const v of this) fn(v, i++); };
  _iterProto.some = function (fn) { let i = 0; for (const v of this) if (fn(v, i++)) return true; return false; };
  _iterProto.every = function (fn) { let i = 0; for (const v of this) if (!fn(v, i++)) return false; return true; };
  _iterProto.find = function (fn) { let i = 0; for (const v of this) if (fn(v, i++)) return v; return undefined; };
  _iterProto.reduce = function (fn, init) {
    let has = arguments.length >= 2, acc = init, i = 0;
    for (const v of this) { if (!has) { acc = v; has = true; i++; } else acc = fn(acc, v, i++); }
    if (!has) throw new TypeError('Reduce of empty iterator with no initial value');
    return acc;
  };
}

function packageDirs(scope, name, envVar) {
  const candidates = [];
  if (envVar && process.env[envVar]) {
    candidates.push(process.env[envVar]);
  }
  const home = os.homedir();
  if (process.env.BUN_INSTALL) {
    candidates.push(path.join(process.env.BUN_INSTALL, 'install', 'global', 'node_modules', scope, name));
  }
  candidates.push(path.join(home, '.bun', 'install', 'global', 'node_modules', scope, name));
  if (process.env.APPDATA) {
    candidates.push(path.join(process.env.APPDATA, 'npm', 'node_modules', scope, name));
  }
  candidates.push(path.join(home, 'AppData', 'Roaming', 'npm', 'node_modules', scope, name));
  if (process.env.NODE_PATH) {
    for (const root of process.env.NODE_PATH.split(path.delimiter).filter(Boolean)) {
      candidates.push(path.join(root, scope, name));
    }
  }
  candidates.push(
    path.join(home, '.npm-global', 'lib', 'node_modules', scope, name),
    path.join('/opt/homebrew/lib/node_modules', scope, name),
    path.join('/usr/local/lib/node_modules', scope, name),
    path.join('/usr/lib/node_modules', scope, name),
  );
  return candidates;
}

function packageEntryCandidates(pkg) {
  const dot = pkg.exports?.['.'];
  const dotImport = typeof dot === 'string' ? dot : (typeof dot?.import === 'string' ? dot.import : dot?.import?.default);
  const dotDefault = typeof dot?.default === 'string' ? dot.default : dot?.default?.default;
  return [
    pkg.module,
    dotImport,
    dotDefault,
    pkg.main,
    'dist/index.js',
    'dist/index.mjs',
    'lib/index.ts',
  ].filter((x) => typeof x === 'string');
}

async function resolvePackage() {
  for (const dir of packageDirs('@tscircuit', 'capacity-autorouter', 'TSCIRCUIT_MODULE_DIR')) {
    const pkgPath = path.join(dir, 'package.json');
    if (!fs.existsSync(pkgPath)) continue;
    try {
      const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
      for (const rel of packageEntryCandidates(pkg)) {
        const entryPath = path.resolve(dir, rel);
        if (fs.existsSync(entryPath)) {
          return { version: String(pkg.version || 'unknown'), entryHref: pathToFileURL(entryPath).href };
        }
      }
    } catch {}
  }

  try {
    const mod = await import('@tscircuit/capacity-autorouter');
    return { version: 'installed', mod };
  } catch {}

  throw new Error(
    '@tscircuit/capacity-autorouter is not installed. Install it once with `bun add -g @tscircuit/capacity-autorouter` (or `npm i -g @tscircuit/capacity-autorouter`), or set BACKPLANE_TSCIRCUIT_RUNNER.'
  );
}

async function resolveLengthMatchingPackage() {
  const isBun = typeof process !== 'undefined' && Boolean(process.versions?.bun);
  let tsOnlyFound = false;
  for (const dir of packageDirs('@tscircuit', 'length-matching-solver', 'TSCIRCUIT_LENGTH_MATCHING_DIR')) {
    const pkgPath = path.join(dir, 'package.json');
    if (!fs.existsSync(pkgPath)) continue;
    try {
      const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
      for (const rel of packageEntryCandidates(pkg)) {
        const entryPath = path.resolve(dir, rel);
        if (!fs.existsSync(entryPath)) continue;
        if (!isBun && /\.[cm]?tsx?$/i.test(entryPath)) {
          tsOnlyFound = true;
          continue;
        }
        return { version: String(pkg.version || 'unknown'), entryHref: pathToFileURL(entryPath).href };
      }
    } catch {}
  }
  try {
    const mod = await import('@tscircuit/length-matching-solver');
    return { version: 'installed', mod };
  } catch {}
  if (tsOnlyFound) {
    throw new Error(
      '@tscircuit/length-matching-solver is installed as TypeScript source under node_modules and requires Bun (run with `bun` instead of `node`).'
    );
  }
  throw new Error(
    '@tscircuit/length-matching-solver is not installed. Install it once with `bun add -g github:tscircuit/length-matching-solver`.'
  );
}

function zToTsciLayer(z, layerCount) {
  if (z <= 0) return 'top';
  if (z >= layerCount - 1) return 'bottom';
  return `inner${z}`;
}

function tsciLayerToZ(layer, layerCount) {
  if (!layer || layer === 'top' || layer === 'F.Cu') return 0;
  if (layer === 'bottom' || layer === 'B.Cu') return Math.max(0, layerCount - 1);
  const m = String(layer).match(/^inner(\d+)$/);
  if (m) return Math.min(Math.max(0, layerCount - 1), Number(m[1]));
  return 0;
}

function hdRouteLength(r) {
  let len = 0;
  const pts = r?.route || [];
  for (let i = 1; i < pts.length; i++) {
    if (pts[i - 1].z === pts[i].z) {
      len += Math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y);
    }
  }
  const extra = typeof r?.extraLength === 'number' && Number.isFinite(r.extraLength) ? r.extraLength : 0;
  return len + extra;
}

function tracesToHdRoutes(traces, layerCount, defaultWidth, defaultViaDiam) {
  const byConn = new Map();
  for (const tr of traces || []) {
    const name = tr.connection_name || tr.net;
    if (!name) continue;
    const pts = [];
    const vias = [];
    let width = defaultWidth || 0.15;
    let viaDiam = defaultViaDiam || 0.45;
    for (const step of tr.route || []) {
      if (step.route_type === 'wire' && typeof step.x === 'number' && typeof step.y === 'number') {
        const z = tsciLayerToZ(step.layer, layerCount);
        if (typeof step.width === 'number' && step.width > 0) width = step.width;
        const last = pts[pts.length - 1];
        if (!last || Math.hypot(last.x - step.x, last.y - step.y) > 1e-5 || last.z !== z) {
          pts.push({ x: step.x, y: step.y, z });
        }
      } else if (step.route_type === 'via' && typeof step.x === 'number' && typeof step.y === 'number') {
        if (typeof step.via_diameter === 'number' && step.via_diameter > 0) viaDiam = step.via_diameter;
        vias.push({ x: step.x, y: step.y });
      }
    }
    if (pts.length >= 2) {
      // Keep the longest trace per connection if multiple fragments exist.
      const candidate = {
        connectionName: name,
        rootConnectionName: name,
        traceThickness: width,
        viaDiameter: viaDiam,
        route: pts,
        vias,
      };
      const prev = byConn.get(name);
      if (!prev || hdRouteLength(candidate) > hdRouteLength(prev)) {
        byConn.set(name, candidate);
      }
    }
  }
  return [...byConn.values()];
}

function buildLengthMatchingPairs(hdRoutes, srj) {
  const byName = new Map(hdRoutes.map((r) => [r.connectionName, r]));
  const pairs = [];
  const outliers = [];
  const seenPair = new Set();
  const addPair = (a, b, tol) => {
    if (!a || !b || a === b || !byName.has(a) || !byName.has(b)) return;
    const key = a < b ? `${a}|${b}` : `${b}|${a}`;
    if (seenPair.has(key)) return;
    seenPair.add(key);
    pairs.push({ connectionNames: [a, b], lengthTolerance: tol });
  };

  // Identify declared differential pairs so bus tuning never breaks intra-pair skew.
  const validDps = [];
  const dpPartner = new Map();
  for (const dp of srj.differentialPairs || []) {
    if (Array.isArray(dp.connectionNames) && dp.connectionNames.length === 2) {
      const [a, b] = dp.connectionNames;
      if (byName.has(a) && byName.has(b)) {
        validDps.push({ a, b, tol: dp.lengthTolerance || 0.15 });
        dpPartner.set(a, b);
        dpPartner.set(b, a);
      }
    }
  }

  // Pick an outlier-safe reference net for a bus: if 1-2 detour nets are dramatically longer
  // than the bus median (> 1.45x median AND > median + 8 mm), flag them as outliers instead of
  // doubling every other trace in the lane to chase an unintended detour.
  const pickBusRef = (members, busName, explicitTarget) => {
    const measured = members.map((m) => ({ name: m, len: hdRouteLength(byName.get(m)) }));
    measured.sort((a, b) => a.len - b.len);
    if (typeof explicitTarget === 'number' && Number.isFinite(explicitTarget) && explicitTarget > 0) {
      // Closest member <= explicitTarget (or closest overall)
      let best = measured[0];
      for (const item of measured) {
        if (Math.abs(item.len - explicitTarget) < Math.abs(best.len - explicitTarget)) best = item;
      }
      return { refNet: best.name, activeMembers: members };
    }
    if (measured.length < 3) {
      return { refNet: measured[measured.length - 1].name, activeMembers: members };
    }
    const med = measured[Math.floor(measured.length / 2)].len;
    const outlierCap = Math.max(med * 1.45, med + 8.0);
    const nonOutliers = measured.filter((x) => x.len <= outlierCap);
    if (nonOutliers.length < 2) {
      return { refNet: measured[measured.length - 1].name, activeMembers: members };
    }
    const busOutliers = measured.filter((x) => x.len > outlierCap);
    for (const o of busOutliers) {
      outliers.push({
        connectionName: o.name,
        bus: busName || 'bus',
        length: Number(o.len.toFixed(3)),
        medianLength: Number(med.toFixed(3)),
        reason: 'bus-target-outlier',
      });
    }
    return {
      refNet: nonOutliers[nonOutliers.length - 1].name,
      activeMembers: nonOutliers.map((x) => x.name),
    };
  };

  // 1. Match buses first, prioritizing differential pairs (e.g. DQS) and the most length-hungry
  //    (shortest) nets FIRST while shared routing corridors are still open:
  //    - For each diff-pair inside a bus, pull BOTH halves directly toward the outlier-safe bus
  //      reference (longer half first, then shorter half) in one pass instead of starving DQS at
  //      the end of the bus or double-meandering one half across two phases.
  //    - For single-ended bus members, sort shortest-first (largest required ΔL first) so nets
  //      needing +5-7 mm claim open cavities before nets needing +0.5 mm fill them.
  for (const bus of srj.buses || []) {
    const members = (bus.connectionNames || []).filter((n) => byName.has(n));
    if (members.length < 2) continue;
    const { refNet, activeMembers } = pickBusRef(members, bus.name || bus.busId, bus.targetLength ?? srj.targetLength);
    const skew = bus.maxLengthSkew || 0.5;
    const handledDpMembers = new Set();
    const dpPairsInBus = [];
    const singleEnded = [];
    for (const m of activeMembers) {
      if (m === refNet) continue;
      const partner = dpPartner.get(m);
      if (partner && activeMembers.includes(partner)) {
        if (handledDpMembers.has(m)) continue;
        handledDpMembers.add(m);
        handledDpMembers.add(partner);
        // Never shadow the tight intra-pair tolerance if one half of the pair IS refNet.
        if (partner === refNet) continue;
        const lm = hdRouteLength(byName.get(m));
        const lp = hdRouteLength(byName.get(partner));
        const longer = lm >= lp ? m : partner;
        const shorter = lm >= lp ? partner : m;
        dpPairsInBus.push({ longer, shorter, minLen: Math.min(lm, lp) });
      } else {
        singleEnded.push({ name: m, len: hdRouteLength(byName.get(m)) });
      }
    }
    // Diff-pairs first (shortest pair first), pulling both halves directly to refNet.
    dpPairsInBus.sort((a, b) => a.minLen - b.minLen);
    for (const dp of dpPairsInBus) {
      if (dp.longer !== refNet) addPair(refNet, dp.longer, skew);
      if (dp.shorter !== refNet) addPair(refNet, dp.shorter, skew);
    }
    // Single-ended nets second, shortest (largest required ΔL) first.
    singleEnded.sort((a, b) => a.len - b.len);
    for (const s of singleEnded) {
      addPair(refNet, s.name, skew);
    }
  }

  // 2. Match differential pairs LAST so intra-pair skew is tightly locked even after partial matches.
  for (const dp of validDps) {
    addPair(dp.a, dp.b, dp.tol);
  }

  // 3. Fallback when neither buses nor differentialPairs were specified (standalone tune).
  if (pairs.length === 0 && hdRoutes.length >= 2) {
    const allNames = hdRoutes.map((r) => r.connectionName);
    const { refNet, activeMembers } = pickBusRef(allNames, 'default', srj.targetLength);
    const skew = typeof srj.maxLengthSkew === 'number' ? srj.maxLengthSkew : 0.5;
    const rest = activeMembers
      .filter((name) => name !== refNet)
      .sort((a, b) => hdRouteLength(byName.get(a)) - hdRouteLength(byName.get(b)));
    for (const name of rest) {
      addPair(refNet, name, skew);
    }
  }

  return { pairs, outliers };
}

function pairsNeedTuning(hdRoutes, pairs) {
  const byName = new Map(hdRoutes.map((r) => [r.connectionName, r]));
  for (const p of pairs) {
    const a = byName.get(p.connectionNames[0]);
    const b = byName.get(p.connectionNames[1]);
    if (!a || !b) continue;
    const diff = Math.abs(hdRouteLength(a) - hdRouteLength(b));
    if (diff > (p.lengthTolerance || 0.15)) return true;
  }
  return false;
}

async function runLengthMatchingPass(hdRoutes, srj, pairs, layerCount, reportPrefix) {
  const lmPkg = await resolveLengthMatchingPackage();
  const lmMod = lmPkg.mod || (await import(lmPkg.entryHref));
  const LMS = lmMod.LengthMatchingSolver;
  if (!LMS) throw new Error('@tscircuit/length-matching-solver does not export LengthMatchingSolver');

  // Scale default meander gap cleanly with trace width so 0.10mm DDR traces get crisp 0.15mm
  // Altium-style spacing rather than overly wide 0.30mm gaps that cannot fit in dense corridors.
  const minW = typeof srj.minTraceWidth === 'number' && srj.minTraceWidth > 0 ? srj.minTraceWidth : 0.15;
  const effectiveMinGap = typeof srj.minMeanderGap === 'number' && srj.minMeanderGap > 0
    ? srj.minMeanderGap
    : Math.max(0.15, Math.min(0.30, Number((minW * 1.5).toFixed(3))));
  const effectiveMinHeight = typeof srj.minMeanderHeight === 'number' && srj.minMeanderHeight > 0
    ? srj.minMeanderHeight
    : undefined;

  // Strip target nets' own obstacles so meanders don't collide with their own pre-route segments/pads.
  const targetNames = new Set(hdRoutes.map((r) => r.connectionName));
  const filteredObstacles = (srj.obstacles || []).filter((o) => {
    const conn = Array.isArray(o.connectedTo) ? o.connectedTo : [];
    return !conn.some((n) => targetNames.has(n));
  });

  const t0 = Date.now();
  const solver = new LMS({
    hdRoutes,
    originalConnections: srj.connections || [],
    differentialPairs: pairs,
    obstacles: filteredObstacles,
    bounds: srj.bounds,
    layerCount,
    obstacleMargin: srj.obstacleMargin ?? srj.minTraceToPadEdgeClearance ?? 0.12,
    minMeanderGap: effectiveMinGap,
    minMeanderHeight: effectiveMinHeight,
    maximumMeanderDepth: srj.maximumMeanderDepth,
    minimumToothPitch: srj.minimumToothPitch,
    allowPartialMatch: srj.allowPartialMatch !== false,
  });
  let lastReport = t0;
  let iterations = 0;
  if (typeof solver.step === 'function') {
    while (!solver.solved && !solver.failed) {
      solver.step();
      iterations += 1;
      const now = Date.now();
      if (now - lastReport >= 500) {
        lastReport = now;
        const p = typeof solver.progress === 'number' && Number.isFinite(solver.progress) ? Number(solver.progress.toFixed(3)) : null;
        process.stderr.write(JSON.stringify({ solver: reportPrefix || 'LengthMatchingSolver', progress: p, iterations, elapsed_ms: now - t0 }) + '\n');
      }
    }
  } else {
    solver.solve();
  }
  const ok = !!solver.solved && !solver.failed;
  const out = ok ? solver.getOutput() : null;
  const matched = Array.isArray(out?.matchedHdRoutes) ? out.matchedHdRoutes : [];
  const partialMatches = Array.isArray(out?.partialMatches)
    ? out.partialMatches
    : (Array.isArray(solver.partialMatches) ? solver.partialMatches : []);
  return {
    ok,
    solved: !!solver.solved,
    failed: !!solver.failed,
    error: ok ? undefined : String(solver.error || 'LengthMatchingSolver did not complete'),
    matched,
    partialMatches,
    elapsed_ms: Date.now() - t0,
    iterations,
    version: lmPkg.version,
  };
}

function hdRoutesToTraces(hdRoutes, layerCount) {
  const traces = [];
  for (let idx = 0; idx < hdRoutes.length; idx++) {
    const r = hdRoutes[idx];
    const route = [];
    const pts = r.route || [];
    const w = r.traceThickness || 0.15;
    const vd = r.viaDiameter || 0.45;
    for (let i = 0; i < pts.length; i++) {
      const p = pts[i];
      const layer = zToTsciLayer(p.z ?? 0, layerCount);
      if (i > 0 && (pts[i - 1].z ?? 0) !== (p.z ?? 0)) {
        const prevLayer = zToTsciLayer(pts[i - 1].z ?? 0, layerCount);
        route.push({ route_type: 'via', x: pts[i - 1].x, y: pts[i - 1].y, from_layer: prevLayer, to_layer: layer, via_diameter: vd });
      }
      route.push({ route_type: 'wire', x: p.x, y: p.y, width: w, layer });
    }
    traces.push({
      type: 'pcb_trace',
      pcb_trace_id: `${r.connectionName}_${idx}`,
      connection_name: r.connectionName,
      connectsTo: [],
      route,
    });
  }
  return traces;
}

async function readStdin() {
  const chunks = [];
  for await (const chunk of process.stdin) {
    chunks.push(typeof chunk === 'string' ? Buffer.from(chunk) : chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

async function main() {
  if (process.argv.includes('--probe')) {
    try {
      const info = await resolvePackage();
      process.stdout.write(JSON.stringify({ ok: true, installed: true, version: info.version }) + '\n');
      return;
    } catch (err) {
      process.stdout.write(JSON.stringify({ ok: false, installed: false, error: err?.message || String(err) }) + '\n');
      process.exit(1);
    }
  }

  const raw = (await readStdin()).trim();
  if (!raw) {
    process.stdout.write(JSON.stringify({ ok: false, error: 'empty stdin: expected SimpleRouteJson' }) + '\n');
    process.exit(1);
  }
  const srj = JSON.parse(raw);
  const wantMode = typeof srj._mode === 'string' ? srj._mode.toLowerCase() : 'route';
  delete srj._mode;

  if (wantMode === 'length_match') {
    const hdRoutes = Array.isArray(srj.hdRoutes) ? srj.hdRoutes : [];
    const layerCount = srj.layerCount || 2;
    const { pairs, outliers } = buildLengthMatchingPairs(hdRoutes, srj);
    const lm = await runLengthMatchingPass(hdRoutes, srj, pairs, layerCount, 'LengthMatchingSolver');
    const result = {
      ok: lm.ok,
      solved: lm.solved,
      failed: lm.failed,
      solver: 'LengthMatchingSolver',
      error: lm.error,
      traces: hdRoutesToTraces(lm.matched, layerCount),
      partial_matches: lm.partialMatches,
      ...(outliers.length > 0 ? { outliers } : {}),
      elapsed_ms: lm.elapsed_ms,
      iterations: lm.iterations,
      version: lm.version,
    };
    process.stdout.write(JSON.stringify(result) + '\n');
    return;
  }

  const wantSolver = typeof srj._solver === 'string' ? srj._solver.toLowerCase() : 'default';
  delete srj._solver;
  let solverOptions =
    srj._solver_options && typeof srj._solver_options === 'object' && !Array.isArray(srj._solver_options)
      ? { ...srj._solver_options }
      : {};
  delete srj._solver_options;
  const rulesHookPath = typeof srj._rules_hook === 'string' && srj._rules_hook.trim() ? srj._rules_hook.trim() : null;
  delete srj._rules_hook;

  const pkg = await resolvePackage();
  const mod = pkg.mod || (await import(pkg.entryHref));
  // Prefer modern AutoroutingPipelineSolver (or AutoroutingPipelineSolver10_BgaFanout when solver="bga")
  // over the deprecated v2 CapacityMeshSolver alias.
  let SolverClass = mod.AutoroutingPipelineSolver || mod.CapacityMeshSolver;
  let solverName = mod.AutoroutingPipelineSolver ? 'AutoroutingPipelineSolver' : 'CapacityMeshSolver';
  if (wantSolver === 'bga' && mod.AutoroutingPipelineSolver10_BgaFanout) {
    SolverClass = mod.AutoroutingPipelineSolver10_BgaFanout;
    solverName = 'AutoroutingPipelineSolver10_BgaFanout';
  } else if (wantSolver === 'legacy' && mod.CapacityMeshSolver) {
    SolverClass = mod.CapacityMeshSolver;
    solverName = 'CapacityMeshSolver';
  }

  // Optional project-local rules/stage hook (e.g. `.backplane/routers/tscircuit-hook.mjs`):
  // lets agents customize SimpleRouteJson rules, solver options, or override individual
  // BaseSolver stages in `pipelineDef` without writing an autorouter from scratch.
  let hookMod = null;
  let hookApplied = false;
  if (rulesHookPath) {
    if (!fs.existsSync(rulesHookPath)) {
      throw new Error(`tscircuit rules hook not found: ${rulesHookPath}`);
    }
    hookMod = await import(pathToFileURL(rulesHookPath).href);
    if (typeof hookMod.transformSrj === 'function') {
      const ctx = { solverName, solverOptions, mod };
      const maybe = await hookMod.transformSrj(srj, ctx);
      if (maybe && typeof maybe === 'object') {
        if (maybe.srj && typeof maybe.srj === 'object') {
          Object.assign(srj, maybe.srj);
        } else if (Array.isArray(maybe.connections) || Array.isArray(maybe.obstacles)) {
          Object.assign(srj, maybe);
        }
        if (maybe.solverOptions && typeof maybe.solverOptions === 'object') {
          solverOptions = { ...solverOptions, ...maybe.solverOptions };
        }
      }
      if (ctx.solverOptions && typeof ctx.solverOptions === 'object') {
        solverOptions = { ...solverOptions, ...ctx.solverOptions };
      }
      hookApplied = true;
    }
  }

  // When @tscircuit/length-matching-solver is installed externally, defer length-matching
  // from AutoroutingPipelineSolver's bundled post-processor to our Stage-2 LengthMatchingSolver
  // pass (which is spatially indexed, supports mixed-segment fallback, diff-pair-safe bus
  // ordering, and allowPartialMatch so one tight net never discards the entire routed bus).
  const hasHighSpeedTargets =
    (Array.isArray(srj.buses) && srj.buses.length > 0) ||
    (Array.isArray(srj.differentialPairs) && srj.differentialPairs.length > 0);
  let hasExternalLm = false;
  if (hasHighSpeedTargets) {
    try {
      const lmPkg = await resolveLengthMatchingPackage();
      if (!lmPkg.mod) await import(lmPkg.entryHref);
      hasExternalLm = true;
    } catch {}
  }
  const routeSrj = hasExternalLm
    ? {
        ...srj,
        differentialPairs: undefined,
        buses: Array.isArray(srj.buses)
          ? srj.buses.map(({ maxLengthSkew, ...rest }) => rest)
          : undefined,
      }
    : srj;

  const hasSolverOptions = Object.keys(solverOptions).length > 0;
  const runSolver = (Cls, name, customInst) => {
    const t0 = Date.now();
    const solver = customInst || (hasSolverOptions ? new Cls(routeSrj, solverOptions) : new Cls(routeSrj));
    let lastReport = t0;
    let iterations = 0;
    if (typeof solver.step === 'function') {
      while (!solver.solved && !solver.failed) {
        solver.step();
        iterations += 1;
        const now = Date.now();
        if (now - lastReport >= 500) {
          lastReport = now;
          const p = typeof solver.progress === 'number' && Number.isFinite(solver.progress) ? Number(solver.progress.toFixed(3)) : null;
          process.stderr.write(JSON.stringify({ solver: name, progress: p, iterations, elapsed_ms: now - t0 }) + '\n');
        }
      }
    } else {
      solver.solve();
    }
    return { solver, iterations, elapsed_ms: Date.now() - t0 };
  };

  let run;
  if (hookMod && typeof hookMod.createSolver === 'function') {
    const customSolver = await hookMod.createSolver(routeSrj, solverOptions, mod);
    if (!customSolver) {
      throw new Error('tscircuit rules hook `createSolver` returned null/undefined');
    }
    hookApplied = true;
    solverName = typeof customSolver.getSolverName === 'function' ? `${customSolver.getSolverName()} (hook)` : `${solverName} (hook)`;
    run = runSolver(SolverClass, solverName, customSolver);
  } else {
    try {
      run = runSolver(SolverClass, solverName);
    } catch (err) {
      if (wantSolver === 'bga' && mod.AutoroutingPipelineSolver && SolverClass !== mod.AutoroutingPipelineSolver) {
        const why = err?.message || String(err);
        solverName = `AutoroutingPipelineSolver (fallback from BgaFanout: ${why})`;
        run = runSolver(mod.AutoroutingPipelineSolver, solverName);
      } else {
        throw err;
      }
    }
  }
  const { solver, iterations, elapsed_ms } = run;

  const ok = !!solver.solved && !solver.failed;
  const out = ok ? solver.getOutputSimpleRouteJson() : null;
  let finalTraces = Array.isArray(out?.traces) ? out.traces : [];
  let finalSolverName = solverName;
  let totalElapsedMs = elapsed_ms;
  let lengthMatchingInfo = undefined;

  // Stage-2 automatic serpentine length tuning: when external LengthMatchingSolver is loadable
  // in this runtime (e.g. Bun with @tscircuit/length-matching-solver), run our spatially-indexed
  // Stage-2 pass. Otherwise AutoroutingPipelineSolver already ran built-in length matching above.
  if (ok && hasExternalLm && hasHighSpeedTargets && finalTraces.length >= 2) {
    try {
      const layerCount = srj.layerCount || 2;
      const routedHd = tracesToHdRoutes(
        finalTraces,
        layerCount,
        srj.minTraceWidth || 0.15,
        srj.minViaDiameter || 0.45,
      );
      const { pairs, outliers } = buildLengthMatchingPairs(routedHd, srj);
      if (pairs.length > 0 && pairsNeedTuning(routedHd, pairs)) {
        const lm = await runLengthMatchingPass(
          routedHd,
          srj,
          pairs,
          layerCount,
          `${solverName} + LengthMatchingSolver`,
        );
        if (lm.ok && lm.matched.length > 0) {
          const tunedByConn = new Map(
            hdRoutesToTraces(lm.matched, layerCount).map((t) => [t.connection_name, t]),
          );
          finalTraces = finalTraces.map((t) => tunedByConn.get(t.connection_name) || t);
          finalSolverName = `${solverName} + LengthMatchingSolver`;
          totalElapsedMs += lm.elapsed_ms;
          lengthMatchingInfo = {
            applied: true,
            elapsed_ms: lm.elapsed_ms,
            iterations: lm.iterations,
            partial_matches: lm.partialMatches,
            ...(outliers.length > 0 ? { outliers } : {}),
          };
        }
      }
    } catch (lmErr) {
      lengthMatchingInfo = {
        applied: false,
        error: lmErr?.message || String(lmErr),
      };
    }
  }

  const result = {
    ok,
    solved: !!solver.solved,
    failed: !!solver.failed,
    solver: finalSolverName,
    error: ok ? undefined : String(solver.error || `${solverName} did not complete`),
    traces: finalTraces,
    ...(lengthMatchingInfo ? { length_matching: lengthMatchingInfo } : {}),
    ...(hookApplied ? { hook_applied: true } : {}),
    ...(hasSolverOptions ? { solver_options: solverOptions } : {}),
    elapsed_ms: totalElapsedMs,
    iterations,
    version: pkg.version,
  };
  process.stdout.write(JSON.stringify(result) + '\n');
}

main().catch((err) => {
  process.stdout.write(JSON.stringify({ ok: false, error: err?.message || String(err) }) + '\n');
  process.exit(1);
});
