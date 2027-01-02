// Every call the iPhone's surfaces make (Island, notifications, widgets, Siri, CarPlay, Focus, Share), on the phones' own socket and with their own words, against a real hub:
// each must exist there, and its reply must have the fields the Swift code reads. A name or a shape that drifts fails here, not on a Lock Screen.
// usage: bun test/mobile/surfaces_contract.mjs "http://HOST:PORT/#token=…"   (a hub of scripts/mobile/data-hub.sh; it writes to it); exit 0 when all pass
const link = process.argv[2] || "", at = new URL(link.split("/#")[0]), token = link.split("token=")[1];
let bad = 0; const check = (name, ok, got) => { console.log(ok ? "ok  " : "FAIL", name, ok ? "" : JSON.stringify(got)?.slice(0, 300)); if (!ok) bad++; };
// as HubWire.swift: one socket for one question, the hello first
const wire = (m, p = {}) => new Promise((ok, no) => {
  const ws = new WebSocket(`ws://${at.host}/ws?token=${token}&data=1&enc=json`); let hello = false;
  const late = setTimeout(() => { ws.close(); no(new Error(m + ": no answer")); }, 15000);
  ws.onmessage = e => { const o = JSON.parse(e.data);
    if (!hello) { hello = true; ws.send(JSON.stringify({ id: 1, m, p })); return; }
    if (o.t === "reply" && o.id === 1) { clearTimeout(late); ws.close(); o.ok ? ok(o.result) : no(new Error(o.error?.message ?? o.error)); } };
  ws.onclose = () => { clearTimeout(late); no(new Error(m + ": closed")); };
});
const has = (o, ...keys) => o && keys.every(k => k in o);
/// What a call that must be refused was told: a refusal of its own, never "unknown method".
const refused = async (m, p) => { try { await wire(m, p); return "accepted"; } catch (e) { return e.message; } };

const g = await wire("glance.get");
check("glance.get: the picture", has(g, "at", "name", "streamer", "maxMb", "running", "pending", "threads", "asks", "recent", "projects", "bub"), g);
check("glance.get: a row", g.threads.concat(g.recent).every(t => has(t, "thread", "title")), g.recent[0]);
check("glance.get: a request", g.asks.every(a => has(a, "id", "thread", "kind", "text", "risk", "quick")), g.asks[0]);
const hidden = await wire("glance.get", { private: true }), names = JSON.stringify(hidden);
check("glance.get private: no name leaves the hub", hidden.streamer === true && ![...g.threads, ...g.recent, ...g.projects].some(t => t.title && t.title.length > 3 && names.includes(t.title)), hidden);
check("glance.get private: as many requests", hidden.pending === g.pending && hidden.asks.length === g.asks.length);

const phone = { installation: "contract-check", mute: false };
check("device.prefs: a Focus hides names on one phone", !!(await wire("device.prefs", { ...phone, private: true })));
check("device.prefs: and no other", (await wire("glance.get")).streamer === g.streamer);
await wire("device.prefs", { ...phone, private: false });

const project = g.projects[0]?.id;
const made = await wire("thread.create", { project, clientId: crypto.randomUUID() }); check("thread.create: thread.id", typeof made?.thread?.id === "string", made);
const thread = made.thread.id, clientId = crypto.randomUUID().toUpperCase();
const send = t => wire("message.send", { thread, text: t, clientId });
await send("contract check"); await send("contract check");
let page, mine, end = Date.now() + 20000;
do { await Bun.sleep(700); page = await wire("thread.entries", { thread, limit: 30 }); mine = page.entries.findIndex(e => e.id === clientId); } while (Date.now() < end && !page.entries.slice(mine + 1).some(e => e.kind === "assistant" && e.text && !e.live));
check("thread.entries: a sent message is under the id the phone gave it", mine >= 0, page.entries);
check("message.send: sent twice, there once", page.entries.filter(e => e.kind === "user" && e.text === "contract check").length === 1, page.entries);
check("thread.entries: its answer comes after it", mine >= 0 && page.entries.slice(mine + 1).some(e => e.kind === "assistant" && e.text), page.entries);

const form = await fetch(`http://${at.host}/attach?token=${token}&thread=${thread}&key=c0ntract&name=note.pdf`, { method: "POST", headers: { "Content-Type": "application/octet-stream" }, body: "%PDF-1.4 contract" });
const up = await form.json(); check("POST /attach: attached", typeof up.attached === "string" && up.attached.endsWith("note.pdf"), up);

check("push.mute", (await refused("push.mute", { thread, seconds: 0 })) === "accepted");
check("turn.interrupt", !/unknown method/i.test(await refused("turn.interrupt", { thread })));
const no = await refused("ask.answer", { thread, ask: "gone", answer: "accept", quick: "Bash: gone" });
check("ask.answer: a one-tap answer to a request that is gone is refused", no !== "accepted" && !/unknown method/i.test(no), no);
check("models.list: models by provider", typeof (await wire("models.list")).models === "object");

const w = { id: "contract-check", title: "Contract check", blueprint: { body: { type: "metric", label: "Pass", value: "{{n}}" } }, data: { n: 1, on: false, todo: [{ text: "One", done: false }] } };
await wire("widgets.save", w);
const list = await wire("widgets.list"); check("widgets.list: widgets", list.widgets?.some(x => x.id === w.id && has(x, "title", "blueprint", "data", "updated")), list);
check("widgets.get: widget", (await wire("widgets.get", { id: w.id })).widget?.id === w.id);
await wire("widgets.act", { id: w.id, do: "toggle", key: "on" }); await wire("widgets.act", { id: w.id, do: "set", key: "n", value: 2 }); await wire("widgets.act", { id: w.id, do: "check", key: "todo", index: 0, text: "One" });
const d = (await wire("widgets.get", { id: w.id })).widget.data; check("widgets.act: toggle, set and check", d.on === true && d.n === 2 && d.todo[0].done === true, d);
const veiled = JSON.stringify(await wire("widgets.list", { private: true })); check("widgets.list private: no title or number", !veiled.includes(w.title) && !veiled.includes("One"), veiled);
await wire("widgets.delete", { id: w.id }); check("widgets.delete", !(await wire("widgets.list")).widgets.some(x => x.id === w.id));
console.log(bad ? `${bad} FAILED` : "all pass"); process.exit(bad ? 1 : 0);
