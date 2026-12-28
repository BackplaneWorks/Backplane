// The hub for the iPhone journey `paras` (test/e2e/ios/UITests/JourneyTests.swift): the finished paragraphs of a reply being written. A real hub with an
// empty home of its own under BP_TMP; the agent is a stand-in that writes fixed text, no model. The Mac reaches it on this machine's tailnet address.
//   BP_TMP=<scratch> IP=<address> [PORT=3871] bun scripts/mobile/ios-paras.mjs <backplane-hub>      (runs until it is stopped; writes <scratch>/ios-paras.token)
// Control on PORT+1 (200: yes, 409: no): /write?k=NAME&n=900|6000&ms=N, /posted?k=NAME, /writing?k=NAME, /streamer?on=0|1, /kill, /start
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import path from "node:path";

const binary = process.argv[2], IP = process.env.IP, PORT = Number(process.env.PORT ?? 3871), scratch = process.env.BP_TMP;
if (!binary || !IP || !scratch) { console.error("usage: BP_TMP=… IP=… bun scripts/mobile/ios-paras.mjs <backplane-hub>"); process.exit(2); }
const root = path.resolve(import.meta.dir, "../..");
async function prose(n) {
  const page = await fs.readFile(path.join(root, "docs/voice.md"), "utf8");
  const ps = page.split("\n\n").map((p) => p.replaceAll("\n", " ")).filter((p) => p.length > 150 && p.length < 900 && /^[A-Za-z]/.test(p));
  let out = "The first paragraph says what it is about.\n\nThe file is /home/someone/board.txt on this machine.\n\n- move the slot\n- stitch the planes\n\n```sh\nkicad-cli pcb drc board.kicad_pcb\n```";
  for (let i = 0; out.length < n; i++) out += `\n\n${ps[i % ps.length]}`;
  return `${out}\n\nThat is all.`;
}
const AGENT = `import { readFileSync } from "node:fs"; import { createInterface } from "node:readline";
const out = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
if (process.argv.includes("--version")) { console.log("2.1.356 (Claude Code)"); process.exit(0) }
for await (const line of createInterface({ input: process.stdin })) {
  let m; try { m = JSON.parse(line) } catch { continue }
  if (m.type === "control_request") { out({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: {} } }); continue }
  if (m.type !== "user") continue;
  const [, k, n, ms] = /write (\\w+) (\\d+) (\\d+)/.exec(JSON.stringify(m.message)) ?? [];
  out({ type: "system", subtype: "init", session_id: "s1", cwd: process.cwd(), tools: ["Bash"], model: "stand-in", permissionMode: "default" });
  if (k) {
    const text = "Reply " + k + ". " + readFileSync(process.env.BP_PARAS_FIXTURE + "/reply-" + n, "utf8"), id = "m-" + k, t0 = performance.now(); let step = 0;
    const ev = (event) => out({ type: "stream_event", event });
    ev({ type: "message_start", message: { id, role: "assistant", content: [] } }); ev({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } });
    for (let i = 0; i < text.length; i += 6) { ev({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: text.slice(i, i + 6) } }); const w = t0 + ++step * ms - performance.now(); if (w > 1) await new Promise((r) => setTimeout(r, w)); }
    out({ type: "assistant", message: { id, role: "assistant", content: [{ type: "text", text }] } }); ev({ type: "content_block_stop", index: 0 }); ev({ type: "message_stop" });
  }
  out({ type: "result", subtype: "success", is_error: false, result: "done", session_id: "s1" });
}`;
const temp = await fs.mkdtemp(path.join(scratch, "ios-paras-")), home = path.join(temp, "hub"), agents = path.join(temp, "agents"), project = path.join(temp, "project");
for (const d of [home, agents, project]) await fs.mkdir(d);
await fs.writeFile(path.join(temp, "agent.mjs"), AGENT);
await fs.writeFile(path.join(agents, "claude"), `#!/bin/sh\nexec "${process.execPath}" "${temp}/agent.mjs" "$@"\n`, { mode: 0o700 });
for (const n of [900, 6000]) await fs.writeFile(path.join(temp, `reply-${n}`), await prose(n));
const now = Math.floor(Date.now() / 1000) - 3600, log = [{ $: "ProjectCreated", id: "p1", title: "Motor board", root: project, at: now }];
for (const [id, title] of [["t1", "Ground plane"], ["t2", "Another thread"]]) log.push({ $: "ThreadCreated", id, project: "p1", title, env: "local", branch: "", worktree: "", provider: "claude", model: "", at: now + 1 }, { $: "ThreadPinned", id, pinned: true, at: now + 2 });
for (let i = 0; i < 40; i++) log.push({ $: "MessagePosted", thread: "t1", msg: `h${i}`, role: i % 2 ? "assistant" : "user", text: `Earlier message ${i}.`, at: now + 10 + i });
log.push({ $: "MessagePosted", thread: "t2", msg: "o1", role: "user", text: "Something else.", at: now + 9 });
await fs.writeFile(path.join(home, "events.jsonl"), log.map((e) => JSON.stringify(e)).join("\n") + "\n");

let child, ws, next = 0; const waits = new Map();
async function start() {
  child = spawn(binary, ["--home", home, "--port", String(PORT), "--host", IP, "--no-tailscale", "--foreground"], { cwd: project, detached: true, stdio: "ignore", env: {
    PATH: `${agents}:/usr/bin:/bin`, LC_ALL: "C.UTF-8", HOME: temp, TMPDIR: temp, XDG_RUNTIME_DIR: temp, DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent", BP_PARAS_FIXTURE: temp, BACKPLANE_AGENTS: agents, BACKPLANE_NO_SCOPE: "1",
    BACKPLANE_NO_UPDATE: "1", BACKPLANE_PASSIVE: "1", BACKPLANE_VAULT_KEYRING: "file", BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9", BACKPLANE_OPEN: "true" } });
  for (let i = 0; ; i++) { const up = await fetch(`http://${IP}:${PORT}/hello`).then((r) => r.text(), () => '"starting"'); if (!up.includes('"starting"')) break; if (i > 600) throw Error("the hub did not start"); await Bun.sleep(50); }
  for (let i = 0; i < 200 && !(await fs.stat(path.join(home, "token")).then((f) => f.size > 0, () => false)); i++) await Bun.sleep(50); // (the hub may answer a moment before the file is there)
  const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim(); await fs.writeFile(path.join(scratch, "ios-paras.token"), token, { mode: 0o600 });
  ws = new WebSocket(`ws://${IP}:${PORT}/ws?data=1&enc=json`, { headers: { Authorization: `Bearer ${token}` } });
  ws.onmessage = (e) => { const f = JSON.parse(e.data); if (f.t === "reply") waits.get(f.id)?.(f); };
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error("no connection")); });
}
const kill = () => { try { process.kill(-child.pid, "SIGKILL"); } catch { /* gone */ } };
const rpc = (m, p) => new Promise((res, rej) => { const id = ++next, t = setTimeout(() => rej(Error(`${m} timed out`)), 10000); waits.set(id, (f) => { clearTimeout(t); f.ok ? res(f.result) : rej(Error(`${m}: ${JSON.stringify(f.error)}`)); }); ws.send(JSON.stringify({ id, m, p })); });
const posted = async (k) => (await rpc("thread.entries", { thread: "t1", limit: 6 })).entries.some((e) => e.kind === "assistant" && e.text.startsWith(`Reply ${k}.`));
const end = async () => { kill(); await Bun.sleep(300); await fs.rm(temp, { recursive: true, force: true }); await fs.rm(path.join(scratch, "ios-paras.token"), { force: true }); process.exit(0); };
process.on("SIGTERM", end); process.on("SIGINT", end);
let up = start(); await up; // (a start is answered at once and the next request waits for it: on a busy machine it outlasts a request)
Bun.serve({ port: PORT + 1, hostname: IP, idleTimeout: 120, async fetch(r) {
  const u = new URL(r.url), q = (n) => u.searchParams.get(n) ?? ""; let ok = true;
  try {
    if (u.pathname === "/start") { up = start(); up.catch(() => {}); return new Response(""); }
    if (u.pathname !== "/kill") await up;
    if (u.pathname === "/write") await rpc("message.send", { thread: "t1", text: `write ${q("k").replace(/\W/g, "")} ${Number(q("n"))} ${Number(q("ms"))}` });
    else if (u.pathname === "/posted") ok = await posted(q("k"));
    else if (u.pathname === "/writing") ok = !(await posted(q("k")));
    else if (u.pathname === "/streamer") await rpc("streamer.set", { on: q("on") === "1" });
    else if (u.pathname === "/kill") kill();
    else return new Response("", { status: 404 });
  } catch (e) { return new Response(String(e), { status: 500 }); }
  return new Response("", { status: ok ? 200 : 409 });
} });
console.log(`ready: hub http://${IP}:${PORT}, control http://${IP}:${PORT + 1}`);
