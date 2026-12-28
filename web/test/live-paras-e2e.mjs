// The finished paragraphs of a reply being written, in real Chrome against a real hub; the agent is a stand-in that writes fixed text, no model.
//   BP_TMP=<scratch> [BP_MAIN_DIST=<another tree's web/dist>] bun web/test/live-paras-e2e.mjs <backplane-hub> <output directory>
// The hub has an empty home of its own under BP_TMP; the page's files are this tree's web/dist. Every frame of each page is looked at: no text twice, none lost, the reader's place kept. With BP_MAIN_DIST the same replies are
// also shown by that client, and both main threads are timed.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs/promises";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import path from "node:path";

const [binary, output] = process.argv.slice(2);
assert.ok(binary && output && process.env.BP_TMP, "usage: BP_TMP=… bun web/test/live-paras-e2e.mjs <backplane-hub> <output directory>");
const root = path.resolve(import.meta.dir, "../..");
const { chromium } = createRequire(path.join(root, "tools/browser/package.json"))("playwright-core");
const HOME_PATH = "/home/someone/board.txt";

/** Written prose with the usual blocks, `n` characters or a little more. */
async function prose(n) {
  const page = await fs.readFile(path.join(root, "docs/voice.md"), "utf8");
  const ps = page.split("\n\n").map((p) => p.replaceAll("\n", " ")).filter((p) => p.length > 150 && p.length < 900 && /^[A-Za-z]/.test(p));
  const extra = [`The file is ${HOME_PATH} on this machine.`, "## What to do\n\nThree things, in this order:", "- move the slot\n- stitch the planes\n- run the check", "```sh\nkicad-cli pcb drc board.kicad_pcb\n\necho done\n```", "| Net | Width |\n| --- | --- |\n| GND | 0.5 |\n| +5V | 0.4 |"];
  let out = `The first paragraph of this reply says what it is about.\n\n${extra[0]}`;
  for (let i = 0; out.length < n; i++) { out += `\n\n${ps[i % ps.length]}`; if (extra[i + 1]) out += `\n\n${extra[i + 1]}`; }
  return `${out}\n\nThat is all.`;
}
// `write N MS`: about N characters, six at a time, MS between
const AGENT = `import { readFileSync } from "node:fs"; import { createInterface } from "node:readline";
const out = (o) => process.stdout.write(JSON.stringify(o) + "\\n"); let turn = 0;
if (process.argv.includes("--version")) { console.log("2.1.356 (Claude Code)"); process.exit(0) }
for await (const line of createInterface({ input: process.stdin })) {
  let m; try { m = JSON.parse(line) } catch { continue }
  if (m.type === "control_request") { out({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: {} } }); continue }
  if (m.type !== "user") continue;
  const said = JSON.stringify(m.message), [, n, ms] = /write (\\d+) (\\d+)/.exec(said) ?? [0, 0, 0]; turn++;
  out({ type: "system", subtype: "init", session_id: "s1", cwd: process.cwd(), tools: ["Bash"], model: "stand-in", permissionMode: "default" });
  if (n) {
    const text = "Reply " + turn + ". " + readFileSync(process.env.BP_WEB_FIXTURE + "/reply-" + n, "utf8"); const t0 = performance.now(); let step = 0;
    out({ type: "stream_event", event: { type: "message_start", message: { id: "m" + turn, role: "assistant", content: [] } } });
    out({ type: "stream_event", event: { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } } });
    for (let i = 0; i < text.length; i += 6) {
      out({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: text.slice(i, i + 6) } } });
      const wait = t0 + ++step * ms - performance.now(); if (wait > 1) await new Promise((r) => setTimeout(r, wait));
    }
    out({ type: "assistant", message: { id: "m" + turn, role: "assistant", content: [{ type: "text", text }] } });
    out({ type: "stream_event", event: { type: "content_block_stop", index: 0 } }); out({ type: "stream_event", event: { type: "message_stop" } });
  }
  out({ type: "result", subtype: "success", is_error: false, result: "done", session_id: "s1" });
}`;

/** In the page: its sockets, and what each frame shows. */
function watch() {
  const sockets = (window.__sockets = []);
  const WS = window.WebSocket;
  window.WebSocket = class extends WS { constructor(...a) { super(...a); sockets.push(this); } };
  const q = (s) => [...document.querySelectorAll(s)];
  const seen = (window.__seen = { frames: 0, live: 0, first: 0, twice: 0, shrank: 0, grew: 0, drift: 0, moved: 0, off: 0, longest: 0, before: 0 });
  let last = "", mark = null;
  window.__reset = (m) => { Object.assign(seen, { frames: 0, live: 0, first: 0, twice: 0, shrank: 0, grew: 0, drift: 0, moved: 0, off: 0, longest: 0, before: performance.now() }); last = ""; mark = m ?? null; if (m === "place") { const s = q('[data-testid="timeline"]')[0], el = q(".bp-entry[data-entry-id]").find((e) => e.getBoundingClientRect().top > s.getBoundingClientRect().top); mark = { el, top: el.getBoundingClientRect().top }; } };
  const body = (e) => e.querySelector(".bp-entry-body")?.textContent ?? "";
  const frame = () => {
    requestAnimationFrame(frame);
    const live = q('[data-testid="live-paras"] .bp-entry').map(body), said = q(".bp-entry-assistant[data-entry-id]").map(body);
    seen.frames++;
    if (live.length) { seen.live++; seen.first ||= performance.now() - seen.before; }
    if (live.some((l) => said.some((m) => m.startsWith(l)))) seen.twice++;
    // the words of the newest reply, wherever they stand: they only grow
    const now = live.at(-1) ?? (last ? said.find((m) => m.startsWith(last)) ?? "" : "");
    if (last && !now.startsWith(last) && !said.some((m) => m.startsWith(last))) seen.shrank++; // (a message that has it: this is the next reply)
    if (now.length > last.length) seen.grew++;
    last = now;
    const s = q('[data-testid="timeline"]')[0];
    if (mark === "end" && s && s.scrollHeight - s.scrollTop - s.clientHeight > 2) seen.off++;
    // the reply's first line stands where it stood when the message takes over
    if (mark?.el && last) {
      const p = q('[data-testid="live-paras"] .bp-entry p')[0] ?? q(".bp-entry-assistant[data-entry-id]").find((e) => body(e).startsWith(last.slice(0, 40)))?.querySelector("p");
      if (p) { const top = p.getBoundingClientRect().top; mark.reply ??= top; seen.moved = Math.max(seen.moved, Math.abs(top - mark.reply)); }
    }
    if (mark?.el) seen.drift = Math.max(seen.drift, mark.el.isConnected ? Math.abs(mark.el.getBoundingClientRect().top - mark.top) : 1e6);
  };
  requestAnimationFrame(frame);
  new PerformanceObserver((l) => { for (const e of l.getEntries()) seen.longest = Math.max(seen.longest ?? 0, e.duration); }).observe({ type: "longtask" });
}
/** A hub without the feature word, as this page hears it. */
function oldHub() {
  const parse = JSON.parse;
  JSON.parse = (t, r) => { const v = parse(t, r); if (v?.t === "hello" && Array.isArray(v.features)) v.features = v.features.filter((f) => f !== "paras"); return v; };
  const send = WebSocket.prototype.send;
  window.__asked = 0;
  WebSocket.prototype.send = function (d) { if (typeof d === "string" && d.includes('"paras"')) window.__asked++; return send.call(this, d); };
}

async function hubRun(name, extra, run) {
  const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "live-paras-")), home = path.join(temp, "hub"), agents = path.join(temp, "agents"), project = path.join(temp, "project");
  const probe = createServer(); probe.listen(0, "127.0.0.1"); await once(probe, "listening");
  const port = probe.address().port; await new Promise((r) => probe.close(r));
  await fs.mkdir(agents); await fs.mkdir(project);
  await fs.writeFile(path.join(project, "ecc83-pp.kicad_pro"), "{}");
  await fs.writeFile(path.join(temp, "agent.mjs"), AGENT);
  await fs.writeFile(path.join(agents, "claude"), `#!/bin/sh\nexec "${process.execPath}" "${temp}/agent.mjs" "$@"\n`, { mode: 0o700 });
  for (const n of [1500, 6000]) await fs.writeFile(path.join(temp, `reply-${n}`), await prose(n));
  const now = Math.floor(Date.now() / 1000) - 3600; // recent threads: both are listed
  const log = [{ $: "ProjectCreated", id: "p1", title: "Motor board", root: project, at: now + 0 }];
  for (const [id, title] of [["t1", "Ground plane"], ["t2", "Another thread"]]) log.push({ $: "ThreadCreated", id, project: "p1", title, env: "local", branch: "", worktree: "", provider: "claude", model: "", at: now + 1 });
  for (let i = 0; i < 40; i++) log.push({ $: "MessagePosted", thread: "t1", msg: `h${i}`, role: i % 2 ? "assistant" : "user", text: `Earlier message ${i}.\n\nWith a second paragraph.`, at: now + 10 + i });
  for (const id of ["t1", "t2"]) log.push({ $: "ThreadPinned", id, pinned: true, at: now + 8 }); // both always listed
  log.push({ $: "MessagePosted", thread: "t2", msg: "o1", role: "user", text: "Something else.", at: now + 9 });
  await fs.writeFile(path.join(temp, "seed.jsonl"), log.map((e) => JSON.stringify(e)).join("\n") + "\n");
  await fs.mkdir(home); await fs.copyFile(path.join(temp, "seed.jsonl"), path.join(home, "events.jsonl"));
  const origin = `http://127.0.0.1:${port}`, errors = [], logs = [];
  const child = spawn(binary, ["--home", home, "--port", String(port), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], { cwd: project, detached: true, stdio: ["ignore", "pipe", "pipe"], env: {
    PATH: `${agents}:/usr/bin:/bin`, LC_ALL: "C.UTF-8", HOME: temp, TMPDIR: temp, XDG_RUNTIME_DIR: temp, DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent", BP_WEB_FIXTURE: temp, BACKPLANE_AGENTS: agents, BACKPLANE_NO_SCOPE: "1", BACKPLANE_NO_UPDATE: "1",
    BACKPLANE_PASSIVE: "1", BACKPLANE_VAULT_KEYRING: "file", BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9", BACKPLANE_OPEN: "true", ...extra } });
  for (const s of [child.stdout, child.stderr]) s.on("data", (c) => logs.push(c));
  let page, browser, ws;
  try {
      for (let i = 0; ; i++) { const up = await fetch(`${origin}/hello`).then((r) => r.text(), () => '"starting"'); if (!up.includes('"starting"')) break; if (child.exitCode !== null || i > 600) throw Error(`the hub did not start:\n${Buffer.concat(logs).toString().slice(-2000)}`); await Bun.sleep(50); }
      const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
      const connect = (q) => new WebSocket(`ws://127.0.0.1:${port}/ws?${q}`, { headers: { Authorization: `Bearer ${token}` } });
      // the page's files, and its socket passed on to the hub (which serves pages only to paired browsers over its private address)
      page = Bun.serve({ port: 0, hostname: "127.0.0.1",
        async fetch(r, server) {
          const u = new URL(r.url); if (u.pathname === "/ws") return server.upgrade(r, { data: { q: u.search.slice(1) } }) ? undefined : new Response("", { status: 400 });
          const f = path.join(root, "web/dist", u.pathname === "/" ? "index.html" : path.normalize(u.pathname)); return new Response(Bun.file(f));
        },
        websocket: {
          open(c) { const h = (c.data.hub = connect(c.data.q)); h.binaryType = "arraybuffer"; c.data.wait = []; h.onopen = () => { for (const m of c.data.wait.splice(0)) h.send(m); }; h.onmessage = (e) => c.send(typeof e.data === "string" ? e.data : new Uint8Array(e.data)); h.onclose = () => c.close(); },
          message(c, m) { const h = c.data.hub; if (h.readyState === 1) h.send(m); else c.data.wait.push(m); },
          close(c) { c.data.hub.close(); },
        } });
      const at = `http://127.0.0.1:${page.port}/`;
      ws = connect("data=1&enc=json");
      const waits = new Map(); let next = 0;
      ws.onmessage = (e) => { const f = JSON.parse(e.data); if (f.t === "reply") waits.get(f.id)?.(f); };
      await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error("no connection")); });
      const rpc = (m, p) => new Promise((res, rej) => { const id = ++next, t = setTimeout(() => rej(Error(`${m} timed out`)), 15000); waits.set(id, (f) => { clearTimeout(t); f.ok ? res(f.result) : rej(Error(`${m}: ${JSON.stringify(f.error)}`)); }); ws.send(JSON.stringify({ id, m, p })); });
      const said = async () => (await rpc("thread.entries", { thread: "t1", limit: 32 })).entries.filter((e) => e.kind === "assistant" && e.text.startsWith("Reply ")).length;
      const env = { ...process.env }; delete env.DISPLAY; delete env.WAYLAND_DISPLAY;
      browser = await chromium.launch({ channel: "chrome", headless: true, env, args: ["--no-proxy-server", "--disable-background-networking", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"] });
        const openThread = async (p, id) => { const r = p.getByTestId(`thread-row-${id}`).first(); if (!(await r.isVisible().catch(() => false))) await p.getByTestId("section-toggle-quiet").click({ timeout: 3000 }).catch(() => {}); await r.click({ timeout: 8000 }).catch(async (e) => { await p.screenshot({ path: path.join(output, "no-row.png") }); throw Error(`no row for ${id}: ${await p.locator('[data-testid]').evaluateAll((x) => x.map((y) => y.dataset.testid).filter((y) => /section|thread|proj/.test(y)).join(" "))}`, { cause: e }); }); };
        /** One client: its own context (its own renderer), this tree's files or another's. */
        const open = async ({ dist = path.join(root, "web/dist"), init = [], streamer = false } = {}) => {
          const c = await browser.newContext({ serviceWorkers: "block", viewport: { width: 1100, height: 720 } }), p = await c.newPage();
          await p.route(/\/assets\/(app\.js|style\.css)$/, async (r) => { const f = new URL(r.request().url()).pathname.split("/").pop(); await r.fulfill({ body: await fs.readFile(path.join(dist, "assets", f)), contentType: f.endsWith(".css") ? "text/css" : "application/javascript" }); });
          p.on("pageerror", (e) => errors.push(String(e)));
          for (const f of [watch, ...init]) await p.addInitScript(f);
          if (streamer) await p.addInitScript(() => localStorage.setItem("bp.streamer", "1"));
          await p.goto(at); await p.getByTestId("sidebar-list").waitFor(); await openThread(p, "t1");
          await p.locator(".bp-entry[data-entry-id]").last().waitFor();
          p.cdp = await c.newCDPSession(p); await p.cdp.send("Performance.enable"); return p;
        };
        const write = async (n, ms) => { const had = await said(); await rpc("message.send", { thread: "t1", text: `write ${n} ${ms}` }); return async () => { for (let i = 0; (await said()) <= had; i++) { assert.ok(i < 600, "the reply was not posted"); await Bun.sleep(100); } await Bun.sleep(700); }; };
        await run({ open, openThread, write, stop: () => process.kill(-child.pid, "SIGKILL"), rows: (p) => p.locator('[data-testid="live-paras"] .bp-entry'), errors });
        assert.deepEqual(errors, []);
    console.log(`ok   ${name}`);
  } finally {
    ws?.close(); await browser?.close(); page?.stop(true);
    try { process.kill(-child.pid, "SIGKILL"); } catch { /* gone */ }
    await Bun.sleep(300); await fs.rm(temp, { recursive: true, force: true });
  }
}

const reset = (ps, m) => Promise.all(ps.map((p) => p.evaluate((x) => window.__reset(x), m)));
const seen = (p) => p.evaluate(() => window.__seen);
const good = (s, why) => { assert.equal(s.twice, 0, `${why}: text twice ${JSON.stringify(s)}`); assert.equal(s.shrank, 0, `${why}: text lost ${JSON.stringify(s)}`); };
const cost = async (p) => { const { metrics } = await p.cdp.send("Performance.getMetrics"); return Object.fromEntries(metrics.filter((m) => /^(Task|Script|Layout|RecalcStyle)Duration$/.test(m.name)).map((m) => [m.name, m.value * 1000])); };

await fs.mkdir(output, { recursive: true });
const results = await Promise.allSettled([
  hubRun("shown as they are finished", {}, async ({ open, openThread, write, stop, rows, errors }) => {
    const main = process.env.BP_MAIN_DIST;
    const [end, up, masked, old, away] = await Promise.all([open(), open(), open({ streamer: true }), open({ init: [oldHub] }), open()]);
    await up.evaluate(() => { const s = document.querySelector('[data-testid="timeline"]'); s.scrollTop = s.scrollHeight - s.clientHeight - 500; }); await Bun.sleep(400);
    await reset([end], "end"); await reset([up], "place"); await reset([masked, old, away]);
    let done = await write(1500, 14);
    await rows(end).filter({ hasText: "someone" }).waitFor();
    // the reader selects words of the first paragraph
    await end.evaluate(() => { const p = document.querySelector('[data-testid="live-paras"] p').firstChild, r = document.createRange(); r.setStart(p, 0); r.setEnd(p, 20); const s = getSelection(); s.removeAllRanges(); s.addRange(r); });
    const had = (await rows(end).innerText()).length;
    await end.waitForFunction((n) => (document.querySelector('[data-testid="live-paras"] .bp-entry')?.innerText.length ?? 0) > n + 200, had);
    assert.equal(await end.evaluate(() => getSelection().toString()), "Reply 1. The first p", "the selection stays while text is added");
    await end.screenshot({ path: path.join(output, "before-the-end.png") }); assert.equal(await rows(end).count(), 1, "the picture is of a reply not finished");
    // streamer mode: as in a message
    const m = await masked.locator('[data-testid="live-paras"]').innerText(); assert.ok(m.includes("~/board.txt") && !m.includes("someone"), m); await masked.screenshot({ path: path.join(output, "streamer.png") });
    // the socket goes: nothing of the reply, and all of it again after the reconnect
    await away.evaluate(() => { window.__sockets.at(-1).close(); }); await away.waitForFunction(() => !document.querySelector('[data-testid="live-paras"] .bp-entry'));
    await rows(away).waitFor({ timeout: 8000 });
    await done(); await end.screenshot({ path: path.join(output, "after.png") });
    let s = await seen(end); console.log("at the end:", JSON.stringify(s)); good(s, "at the end"); assert.ok(s.live > 20 && s.grew >= 3); assert.equal(s.off, 0, "a reader at the end stays there");
    s = await seen(up); console.log("scrolled up:", JSON.stringify(s)); assert.ok(s.drift < 1, `the reader's place moved ${s.drift} px`); assert.ok(s.moved < 1, `the reply moved ${s.moved} px when its message came`); assert.ok(s.live > 20);
    good(await seen(masked), "streamer mode"); for (const p of [end, up, masked, away]) assert.equal(await rows(p).count(), 0, "nothing left over");
    s = await seen(old); assert.equal(s.live + (await old.evaluate(() => window.__asked)), 0, "a hub without the word is not asked, and shows as before"); assert.ok(await old.getByText("That is all.").first().isVisible());
    // another thread and back in mid reply
    await reset([away]); done = await write(1500, 14); await rows(away).waitFor(); await openThread(away, "t2"); assert.equal(await rows(away).count(), 0, "not in another thread"); await Bun.sleep(600); assert.equal(await rows(away).count(), 0);
    await reset([away]); await openThread(away, "t1"); await rows(away).waitFor({ timeout: 8000 }); await done(); good(await seen(away), "left and come back"); assert.equal(await rows(away).count(), 0);
    // one long reply, this client and main's side by side
    if (main) {
      for (const p of [up, masked, old, away]) await p.context().close();
      const theirs = await open({ dist: main }); await reset([end, theirs]); const sums = { this: [], main: [] };
      for (let i = 0; i < 4; i++) {
        const a = await cost(end), b = await cost(theirs); done = await write(6000, 7); await done(); const a2 = await cost(end), b2 = await cost(theirs);
        for (const [k, x, y] of [["this", a, a2], ["main", b, b2]]) sums[k].push(Object.fromEntries(Object.keys(x).map((n) => [n, Math.round(y[n] - x[n])])));
      }
      console.log("main thread, ms per reply of 6,000 characters:", JSON.stringify(sums), "longest task over 50 ms:", (await seen(end)).longest ?? 0, (await seen(theirs)).longest ?? 0); good(await seen(end), "the long replies");
    }
    // the hub is killed in mid reply
    await write(6000, 14); await rows(end).waitFor(); stop(); await end.waitForFunction(() => !document.querySelector('[data-testid="live-paras"] .bp-entry'), null, { timeout: 5000 });
    errors.length = 0;
  }),
  hubRun("BACKPLANE_PARAGRAPHS=0: as before", { BACKPLANE_PARAGRAPHS: "0" }, async ({ open, write }) => {
    const p = await open(); await reset([p], "end"); await (await write(1500, 14))(); const s = await seen(p); console.log("off:", JSON.stringify(s)); assert.equal(s.live, 0); assert.equal(s.off, 0); assert.ok(await p.getByText("That is all.").first().isVisible());
  }),
]);
for (const r of results) if (r.status === "rejected") { console.error("FAIL", r.reason); process.exitCode = 1; }
