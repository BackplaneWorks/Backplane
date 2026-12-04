// Switching between Bub, a swarm room and threads, as the desktop window does it: how long each view.open / link-open takes. Counts and timings only, never content.
//   bun test/perf/nav_switch.mjs PORT TOKEN_FILE BOT ROOM THREAD [ROUNDS]
// Also asks data/1's link.resolve for the room in both spellings (backplane://room/<id>, backplane://conv/room%3A<id>).
import {viewClient} from './view.mjs';
import {readFileSync} from 'node:fs';
const [port, tf, bot, room, thread, roundsArg] = process.argv.slice(2);
const token = readFileSync(tf, 'utf8').trim();
const h = {host: '127.0.0.1', port: Number(port), url: `http://127.0.0.1:${port}`, token};
const v = await viewClient(h, {mobile: true, native: true, tag: 'nav'});
const out = [];
const open = async (target, label) => {
  v.target = target; v.viewId = '';
  let r = await v.req('view.open', {}, 60000); let total = r ? r.ms : 60000; let hops = 0;
  while (r?.x?.result?.nextTarget && hops < 4) { v.target = r.x.result.nextTarget; v.viewId = ''; r = await v.req('view.open', {}, 60000); total += r ? r.ms : 60000; hops++ }
  const row = {label, ms: +total.toFixed(1), ok: !!r?.x?.ok, code: r?.x?.error?.code || null, hops, kind: v.target.kind, bytes: r?.bytes || 0};
  out.push(row); console.log(JSON.stringify(row)); return r;
};
const act = async (action, value, label) => {
  const t0 = performance.now(); let r = await v.req('view.action', {action, value}, 60000); let hops = 0;
  while (r?.x?.result?.nextTarget && hops < 4) { v.target = r.x.result.nextTarget; v.viewId = ''; r = await v.req('view.open', {}, 60000); hops++ }
  const row = {label, ms: +(performance.now() - t0).toFixed(1), ok: !!r?.x?.ok, code: r?.x?.error?.code || null, hops, kind: v.target.kind, id: v.target.id === room ? 'ROOM' : '-'};
  out.push(row); console.log(JSON.stringify(row)); return r;
};
await open({kind: 'recent', id: ''}, 'recent');
const rounds = Number(roundsArg || 3);
for (let i = 0; i < rounds; i++) {
  await open({kind: 'bot', id: bot}, 'bot');
  await act('link-open', `backplane://room/${room}`, 'bot→room link');
  await open({kind: 'bot', id: bot}, 'bot again');
  await act('link-open', `backplane://conv/room%3A${room}`, 'bot→conv link');
  await open({kind: 'thread', id: thread}, 'thread');
  await open({kind: 'room', id: room}, 'room');
}
v.close();
// data/1 (phones, web): link.resolve
const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?data=1&enc=json&token=${encodeURIComponent(token)}`);
const replies = new Map(); ws.onmessage = e => { try { const o = JSON.parse(e.data); if (o.t === 'reply') replies.set(o.id, o) } catch {} };
await new Promise((r, j) => { ws.onopen = r; ws.onerror = j });
let n = 0;
for (const url of [`backplane://room/${room}`, `backplane://conv/room%3A${room}`]) {
  const id = ++n; const t0 = performance.now(); ws.send(JSON.stringify({id, m: 'link.resolve', p: {url}}));
  while (!replies.has(id) && performance.now() - t0 < 20000) await new Promise(r => setTimeout(r, 10));
  const x = replies.get(id); console.log(JSON.stringify({label: 'link.resolve', url: url.replace(room, 'ROOM'), ms: +(performance.now() - t0).toFixed(1), kind: x?.result?.kind, room: x?.result?.room === room ? 'ROOM' : x?.result?.room ?? null, note: x?.result?.note ?? null}));
}
ws.close();
const by = {}; for (const r of out) (by[r.label] ||= []).push(r.ms);
console.log(JSON.stringify({summary: Object.fromEntries(Object.entries(by).map(([k, a]) => [k, {max: Math.max(...a), min: Math.min(...a)}]))}));
process.exit(0);
