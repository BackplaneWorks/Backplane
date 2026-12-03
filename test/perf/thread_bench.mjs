#!/usr/bin/env bun
// End-to-end Hub thread loading & pagination benchmark (view/GPUI + data/1 protocols).
// Usage:
//   bun test/perf/thread_bench.mjs --hub-bin /path/to/backplane-hub [--port 3861] [--json out.json]
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { startHub, stopHub, makeStandins, pct, rssKb, debugPerf } from './lib.mjs';
import { viewClient } from './view.mjs';

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf('--' + k); return i >= 0 ? argv[i + 1] : d; };
const hubBin = arg('hub-bin', process.env.HUB_BIN || '');
const port = Number(arg('port', '3861'));
const jsonOut = arg('json', '');
const label = arg('label', 'baseline');
if (!hubBin) { console.error('usage: thread_bench.mjs --hub-bin PATH [--port 3861] [--label NAME] [--json OUT]'); process.exit(2); }

const BP_TMP = process.env.BP_TMP || (process.env.HOME + '/.cache/bp-tmp');
const workDir = path.join(BP_TMP, `thread-bench-${Date.now()}-${process.pid}`);
const home = path.join(workDir, 'home');
const standins = path.join(workDir, 'standins');
mkdirSync(home, { recursive: true });
makeStandins(standins);

// Generate deterministic stress events.jsonl
const genScript = new URL('./gen_stress_thread.py', import.meta.url).pathname;
const logPath = path.join(home, 'events.jsonl');
const tGen0 = performance.now();
execFileSync('python3', [genScript, logPath, '42'], { stdio: 'inherit' });
const genMs = performance.now() - tGen0;
const logBytes = statSync(logPath).size;

// Helper for stats
const stats = (xs) => {
  if (!xs.length) return { n: 0, mean: 0, p50: 0, p95: 0, p99: 0, max: 0 };
  const sum = xs.reduce((a, b) => a + b, 0);
  return {
    n: xs.length,
    mean: +(sum / xs.length).toFixed(2),
    p50: +pct(xs, 50).toFixed(2),
    p95: +pct(xs, 95).toFixed(2),
    p99: +pct(xs, 99).toFixed(2),
    max: +Math.max(...xs).toFixed(2),
  };
};

// Plain JSON data/1 WebSocket client
async function dataClient(hub) {
  const ws = new WebSocket(`ws://${hub.host}:${hub.port}/ws?data=1&enc=json&token=${encodeURIComponent(hub.token)}`);
  const waiters = new Map();
  let nextId = 0;
  ws.onmessage = (e) => {
    const raw = typeof e.data === 'string' ? e.data : Buffer.from(e.data).toString('utf8');
    const bytes = typeof e.data === 'string' ? Buffer.byteLength(e.data) : e.data.byteLength;
    let o;
    try { o = JSON.parse(raw); } catch { return; }
    if (o && o.t === 'reply' && waiters.has(o.id)) {
      const w = waiters.get(o.id);
      waiters.delete(o.id);
      w({ o, bytes });
    }
  };
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  const rpc = (m, p = {}, timeoutMs = 30000) => new Promise((res, rej) => {
    const id = 'r' + (++nextId);
    const t0 = performance.now();
    const to = setTimeout(() => { waiters.delete(id); rej(new Error(`timeout ${m}`)); }, timeoutMs);
    waiters.set(id, ({ o, bytes }) => {
      clearTimeout(to);
      res({ ms: performance.now() - t0, bytes, o });
    });
    ws.send(JSON.stringify({ id, m, p }));
  });
  return { ws, rpc, close: () => ws.close() };
}

let hub = null;
const cleanup = () => {
  if (hub) { try { stopHub(hub); } catch {} hub = null; }
  try { rmSync(workDir, { recursive: true, force: true }); } catch {}
};
process.on('exit', cleanup);
for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => { cleanup(); process.exit(130); });

const tStart0 = performance.now();
hub = await startHub({
  bin: path.resolve(hubBin),
  home,
  port,
  host: '127.0.0.1',
  standins,
  cap: '3700M',
  log: path.join(workDir, 'hub.log'),
  unsetEnv: ['DBUS_SESSION_BUS_ADDRESS', 'XDG_RUNTIME_DIR'],
  extraEnv: { BACKPLANE_COPY: '1', TZ: 'Etc/UTC' },
});
const hubStartMs = +(performance.now() - tStart0).toFixed(1);
const hubRssStartupMB = +(rssKb(hub.pid) / 1024).toFixed(1);

// ---- 1. Data/1 Protocol Benchmarks (Web + Mobile) ----
const dc = await dataClient(hub);

// 1a. Cold thread.entries on t-stress-3000 & t-tools-1000
const dStressCold = await dc.rpc('thread.entries', { thread: 't-stress-3000', limit: 32 });
const dToolsCold = await dc.rpc('thread.entries', { thread: 't-tools-1000', limit: 32 });

// 1b. Warm thread-switch ping-pong (t-stress-3000 <-> t-med-300, 20 rounds = 40 RPCs)
const dSwitchMs = [];
const dSwitchBytes = [];
for (let i = 0; i < 20; i++) {
  const r1 = await dc.rpc('thread.entries', { thread: 't-stress-3000', limit: 32 });
  dSwitchMs.push(r1.ms); dSwitchBytes.push(r1.bytes);
  const r2 = await dc.rpc('thread.entries', { thread: 't-med-300', limit: 32 });
  dSwitchMs.push(r2.ms); dSwitchBytes.push(r2.bytes);
}

// 1c. Upward pagination: 20 pages back on t-stress-3000
const dPageMs = [];
const dPageBytes = [];
let cursor = dStressCold.o?.result?.next || '';
let dPagedEntries = (dStressCold.o?.result?.entries || []).length;
for (let i = 0; i < 20 && cursor; i++) {
  const r = await dc.rpc('thread.entries', { thread: 't-stress-3000', before: String(cursor), limit: 32 });
  dPageMs.push(r.ms);
  dPageBytes.push(r.bytes);
  dPagedEntries += (r.o?.result?.entries || []).length;
  cursor = r.o?.result?.next || '';
}

// 1d. Upward pagination on heavy-tool thread (10 pages)
const dToolsPageMs = [];
const dToolsPageBytes = [];
let tCursor = dToolsCold.o?.result?.next || '';
for (let i = 0; i < 10 && tCursor; i++) {
  const r = await dc.rpc('thread.entries', { thread: 't-tools-1000', before: String(tCursor), limit: 32 });
  dToolsPageMs.push(r.ms);
  dToolsPageBytes.push(r.bytes);
  tCursor = r.o?.result?.next || '';
}

// 1e. Concurrent data/1 burst (8 clients x 10 requests = 80 concurrent thread.entries)
const concClients = await Promise.all(Array.from({ length: 8 }, () => dataClient(hub)));
const concTargets = ['t-stress-3000', 't-tools-1000', 't-med-300'];
const tConc0 = performance.now();
const concResults = await Promise.all(
  concClients.flatMap((c, ci) =>
    Array.from({ length: 10 }, (_, k) => c.rpc('thread.entries', { thread: concTargets[(ci + k) % 3], limit: 32 }))
  )
);
const concTotalMs = +(performance.now() - tConc0).toFixed(2);
const concMs = concResults.map((r) => r.ms);
for (const c of concClients) c.close();
dc.close();

// ---- 2. GPUI View Protocol Benchmarks (view.open + view.page) ----
const vc = await viewClient(hub, { mobile: true, native: true, delta: false, tag: 'bench' });
vc.target = { kind: 'thread', id: 't-stress-3000' };
vc.viewId = '';
const vOpen = await vc.req('view.open');
const vOpenEntries = vOpen?.x?.result?.shown?.thread?.entries?.length ?? 0;

vc.target = { kind: 'thread', id: 't-tools-1000' };
vc.viewId = '';
const vToolsOpen = await vc.req('view.open');

// Warm thread switch via view.open (20 ping-pongs = 40 RPCs)
const vSwitchMs = [];
const vSwitchBytes = [];
for (let i = 0; i < 20; i++) {
  vc.target = { kind: 'thread', id: 't-stress-3000' };
  vc.viewId = '';
  const r1 = await vc.req('view.open');
  vSwitchMs.push(r1.ms); vSwitchBytes.push(r1.bytes);
  vc.target = { kind: 'thread', id: 't-med-300' };
  vc.viewId = '';
  const r2 = await vc.req('view.open');
  vSwitchMs.push(r2.ms); vSwitchBytes.push(r2.bytes);
}

// Re-open t-stress-3000 and paginate 15 older pages via view.page
vc.target = { kind: 'thread', id: 't-stress-3000' };
vc.viewId = '';
const vStart = await vc.req('view.open');
let vCur = vStart?.x?.result?.window?.older || '';
const vPageMs = [];
const vPageBytes = [];
let vPagedEntries = vStart?.x?.result?.shown?.thread?.entries?.length ?? 0;
for (let i = 0; i < 15 && vCur; i++) {
  const r = await vc.req('view.page', { cursor: vCur, anchor: { id: '', offset: 0 } });
  vPageMs.push(r.ms);
  vPageBytes.push(r.bytes);
  vPagedEntries += r?.x?.result?.shown?.thread?.entries?.length ?? 0;
  vCur = r?.x?.result?.window?.older || '';
}
vc.close();

const hubRssAfterMB = +(rssKb(hub.pid) / 1024).toFixed(1);
let perfText = '';
try { perfText = (await debugPerf(hub)).slice(0, 1200); } catch {}

const report = {
  label,
  logMB: +(logBytes / 1048576).toFixed(2),
  genMs: +genMs.toFixed(1),
  hubStartMs,
  hubRssStartupMB,
  hubRssAfterMB,
  data1: {
    stressColdMs: +dStressCold.ms.toFixed(2),
    stressColdKB: +(dStressCold.bytes / 1024).toFixed(1),
    stressColdEntries: (dStressCold.o?.result?.entries || []).length,
    toolsColdMs: +dToolsCold.ms.toFixed(2),
    toolsColdKB: +(dToolsCold.bytes / 1024).toFixed(1),
    toolsColdEntries: (dToolsCold.o?.result?.entries || []).length,
    switchMs: stats(dSwitchMs),
    switchAvgKB: +(dSwitchBytes.reduce((a, b) => a + b, 0) / Math.max(1, dSwitchBytes.length) / 1024).toFixed(1),
    stressPageMs: stats(dPageMs),
    stressPageAvgKB: +(dPageBytes.reduce((a, b) => a + b, 0) / Math.max(1, dPageBytes.length) / 1024).toFixed(1),
    stressPagedEntries: dPagedEntries,
    toolsPageMs: stats(dToolsPageMs),
    toolsPageAvgKB: +(dToolsPageBytes.reduce((a, b) => a + b, 0) / Math.max(1, dToolsPageBytes.length) / 1024).toFixed(1),
    concurrent8x10TotalMs: concTotalMs,
    concurrent8x10Ms: stats(concMs),
  },
  view: {
    stressColdMs: +(vOpen?.ms ?? 0).toFixed(2),
    stressColdKB: +((vOpen?.bytes ?? 0) / 1024).toFixed(1),
    stressColdEntries: vOpenEntries,
    stressOk: !!vOpen?.ok,
    toolsColdMs: +(vToolsOpen?.ms ?? 0).toFixed(2),
    toolsColdKB: +((vToolsOpen?.bytes ?? 0) / 1024).toFixed(1),
    switchMs: stats(vSwitchMs),
    switchAvgKB: +(vSwitchBytes.reduce((a, b) => a + b, 0) / Math.max(1, vSwitchBytes.length) / 1024).toFixed(1),
    stressPageMs: stats(vPageMs),
    stressPageAvgKB: +(vPageBytes.reduce((a, b) => a + b, 0) / Math.max(1, vPageBytes.length) / 1024).toFixed(1),
    stressPagedEntries: vPagedEntries,
  },
};

console.log(JSON.stringify(report, null, 2));
if (jsonOut) writeFileSync(jsonOut, JSON.stringify(report, null, 2));
cleanup();
