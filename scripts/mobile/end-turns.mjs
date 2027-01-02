// Keeps the stand-in agent at work in work1, work2 and work3 of history-rig.sh's hub (END=1), and has one answer in `news` every 20 s.
// A turn is a few tool calls and 45 paragraphs, 20 s or so; the next begins when it is over.
// usage: bun scripts/mobile/end-turns.mjs <hub port> <token file>        (until it is stopped)
import fs from "node:fs";
const [port, file] = process.argv.slice(2), token = fs.readFileSync(file, "utf8").trim();
let ws, next = 0; const waits = new Map();
const call = (m, p) => new Promise((res, rej) => {
  const id = ++next, t = setTimeout(() => { waits.delete(id); rej(Error(`${m}: no answer`)); }, 10000);
  waits.set(id, (f) => { clearTimeout(t); waits.delete(id); f.ok ? res(f.result) : rej(Error(`${m}: ${JSON.stringify(f.error)}`)); });
  ws.send(JSON.stringify({ id, m, p }));
});
async function connect() {
  ws = new WebSocket(`ws://127.0.0.1:${port}/ws?data=1&enc=json`, { headers: { Authorization: `Bearer ${token}` } });
  ws.onmessage = (e) => { const f = JSON.parse(e.data); if (f.t === "reply") waits.get(f.id)?.(f); };
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error("no connection")); });
}
let turn = 0, said = 0;
for (;;) {
  try {
    if (!ws || ws.readyState !== 1) await connect();
    for (const thread of ["work1", "work2", "work3"]) {
      const r = await call("thread.entries", { thread, limit: 1, paras: 1 });
      if (r.turn !== "running") { await call("message.send", { thread, text: `tools:5 check net${++turn}` }); console.log(`${thread} turn ${turn}`); }
    }
    if (Date.now() - said > 20000) {
      said = Date.now();
      const r = await call("thread.entries", { thread: "news", limit: 1, paras: 1 });
      if (r.turn !== "running") await call("message.send", { thread: "news", text: `check news${++turn}` });
    }
  } catch (e) { console.log(String(e)); }
  await Bun.sleep(700);
}
