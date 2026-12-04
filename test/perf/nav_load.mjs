// The same switches as nav_switch.mjs while LOAD other windows keep asking for their views (view.update in a loop, as windows do on each view.changed),
// and a data/1 client times a write (setting.set of a harmless key) meanwhile. Counts and timings only.
//   bun test/perf/nav_load.mjs PORT TOKEN_FILE BOT ROOM THREAD [LOAD] [SECONDS]
import {viewClient} from './view.mjs';
import {readFileSync} from 'node:fs';
const [port, tf, bot, room, thread, loadArg, secsArg] = process.argv.slice(2);
const token = readFileSync(tf, 'utf8').trim();
const h = {host: '127.0.0.1', port: Number(port), url: `http://127.0.0.1:${port}`, token};
const LOAD = Number(loadArg || 4), SECS = Number(secsArg || 20);
let stop = false; const loadMs = [];
const loaders = await Promise.all([...Array(LOAD)].map(async (_, i) => { const c = await viewClient(h, {mobile: true, native: true, tag: 'load' + i}); c.target = [{kind: 'bot', id: bot}, {kind: 'room', id: room}, {kind: 'thread', id: thread}, {kind: 'recent', id: ''}][i % 4]; await c.req('view.open', {}, 60000); return c }));
const loops = loaders.map(async c => { while (!stop) { const r = await c.req('view.update', {}, 60000); if (r) loadMs.push(r.ms) } });
const v = await viewClient(h, {mobile: true, native: true, tag: 'nav'});
const rows = [];
const open = async (target, label) => { v.target = target; v.viewId = ''; const t0 = performance.now(); let r = await v.req('view.open', {}, 60000);
  while (r?.x?.result?.nextTarget) { v.target = r.x.result.nextTarget; v.viewId = ''; r = await v.req('view.open', {}, 60000) } rows.push([label, performance.now() - t0]) };
const act = async (action, value, label) => { const t0 = performance.now(); let r = await v.req('view.action', {action, value}, 60000);
  while (r?.x?.result?.nextTarget) { v.target = r.x.result.nextTarget; v.viewId = ''; r = await v.req('view.open', {}, 60000) } rows.push([label, performance.now() - t0]) };
const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?data=1&enc=json&token=${encodeURIComponent(token)}`);
const replies = new Map(); ws.onmessage = e => { try { const o = JSON.parse(e.data); if (o.t === 'reply') replies.set(o.id, o) } catch {} };
await new Promise((r, j) => { ws.onopen = r; ws.onerror = j });
let n = 0; const writes = [];
const writer = (async () => { while (!stop) { const id = ++n; const t0 = performance.now(); ws.send(JSON.stringify({id, m: 'setting.set', p: {key: 'perf.nav.probe', value: String(id)}}));
  while (!replies.has(id) && performance.now() - t0 < 60000) await new Promise(r => setTimeout(r, 2)); writes.push(performance.now() - t0); await new Promise(r => setTimeout(r, 200)) } })();
const end = performance.now() + SECS * 1000;
await open({kind: 'recent', id: ''}, 'recent');
while (performance.now() < end) {
  await open({kind: 'bot', id: bot}, 'bot'); await act('link-open', `backplane://room/${room}`, 'bot→room link');
  await open({kind: 'bot', id: bot}, 'bot'); await open({kind: 'thread', id: thread}, 'thread'); await open({kind: 'room', id: room}, 'room');
}
stop = true; await Promise.all(loops); await writer;
const st = a => { const s = [...a].sort((x, y) => x - y); const q = p => +(s[Math.min(s.length - 1, Math.floor(p * s.length))] || 0).toFixed(1); return {n: s.length, p50: q(.5), p95: q(.95), max: +(s[s.length - 1] || 0).toFixed(1)} };
const by = {}; for (const [k, ms] of rows) (by[k] ||= []).push(ms);
console.log(JSON.stringify({load: LOAD, switches: Object.fromEntries(Object.entries(by).map(([k, a]) => [k, st(a)])), loaderUpdates: st(loadMs), writes: st(writes)}));
for (const c of loaders) c.close(); v.close(); ws.close(); process.exit(0);
