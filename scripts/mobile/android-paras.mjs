// The finished paragraphs of a reply being written, in the Android app on this worktree's own headless emulator (scripts/android-emu.sh), against a
// real hub; the agent is a stand-in that writes fixed text, no model. The hub has an empty home of its own under BP_TMP.
//   BP_TMP=<scratch> [EMU_PORT=…] [MAIN_APK=<another build> [PART=show|time]] bun scripts/mobile/android-paras.mjs <backplane-hub> <apk> <output directory>
// With MAIN_APK the same long replies are also shown by that build, and both apps' main threads are timed (PART=time: only that; PART=show: all but that).
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs/promises";
import path from "node:path";

const [binary, apk, output] = process.argv.slice(2);
assert.ok(binary && apk && output && process.env.BP_TMP, "usage: BP_TMP=… bun scripts/mobile/android-paras.mjs <backplane-hub> <apk> <output directory>");
const root = path.resolve(import.meta.dir, "../.."), PKG = "dev.backplane.mobile.gpui", PORT = Number(process.env.HUB_PORT ?? 3867);
const adb = (...a) => { const r = spawnSync(path.join(root, "scripts/android-emu.sh"), ["adb", ...a], { maxBuffer: 1 << 28 }); adb.said = String(r.stderr); return r.stdout; };
const sh = (c) => adb("shell", c).toString();
const shot = async (n) => fs.writeFile(path.join(output, `${n}.png`), adb("exec-out", "screencap", "-p"));
const plain = (s) => s.replace(/&#(\d+);/g, (_, n) => String.fromCodePoint(n)).replaceAll("&quot;", '"').replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&");
/** What is on screen: each node's text (or description) and box. */
function screen() {
  const x = sh("uiautomator dump /sdcard/ui.xml >/dev/null 2>&1; cat /sdcard/ui.xml; rm -f /sdcard/ui.xml");
  return [...x.matchAll(/<node [^>]*>/g)].map(([n]) => {
    const g = (k) => plain(new RegExp(` ${k}="([^"]*)"`).exec(n)?.[1] ?? ""), [l, t, r, b] = (g("bounds").match(/\d+/g) ?? []).map(Number);
    return { text: g("text") || g("content-desc"), edit: g("class").endsWith("EditText"), l, t, r, b };
  });
}
const has = (s, w) => s.some((n) => n.text.includes(w)), count = (s, w) => s.filter((n) => n.text.includes(w)).length;
const until = async (what, f, ms = 30000) => { const t0 = Date.now(); for (;;) { const s = screen(), v = f(s); if (v) return v === true ? s : v; if (Date.now() - t0 > ms) { await shot("fail"); throw Error(`not seen: ${what}\n${s.map((n) => n.text).filter(Boolean).join(" | ").slice(0, 1500)}`); } await Bun.sleep(200); } };
const tap = async (w, exact = false) => { const n = await until(w, (s) => s.findLast((n) => (exact ? n.text === w : n.text.includes(w)))); sh(`input tap ${(n.l + n.r) >> 1} ${(n.t + n.b) >> 1}`); await Bun.sleep(700); };

const SECRET = "/home/someone/board.txt";
async function prose(n) {
  const page = await fs.readFile(path.join(root, "docs/voice.md"), "utf8");
  const ps = page.split("\n\n").map((p) => p.replaceAll("\n", " ")).filter((p) => p.length > 150 && p.length < 900 && /^[A-Za-z]/.test(p));
  let out = `The first paragraph says what it is about.\n\nThe file is ${SECRET} on this machine.\n\n- move the slot\n- stitch the planes\n\n\`\`\`sh\nkicad-cli pcb drc board.kicad_pcb\n\`\`\``;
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

await fs.mkdir(output, { recursive: true });
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "android-paras-")), home = path.join(temp, "hub"), agents = path.join(temp, "agents"), project = path.join(temp, "project");
for (const d of [home, agents, project]) await fs.mkdir(d);
await fs.writeFile(path.join(temp, "agent.mjs"), AGENT);
await fs.writeFile(path.join(agents, "claude"), `#!/bin/sh\nexec "${process.execPath}" "${temp}/agent.mjs" "$@"\n`, { mode: 0o700 });
for (const n of [900, 6000]) await fs.writeFile(path.join(temp, `reply-${n}`), await prose(n));
const now = Math.floor(Date.now() / 1000) - 3600, log = [{ $: "ProjectCreated", id: "p1", title: "Motor board", root: project, at: now }];
for (const [id, title] of [["t1", "Ground plane"], ["t2", "Another thread"]]) log.push({ $: "ThreadCreated", id, project: "p1", title, env: "local", branch: "", worktree: "", provider: "claude", model: "", at: now + 1 }, { $: "ThreadPinned", id, pinned: true, at: now + 2 });
for (let i = 0; i < 40; i++) log.push({ $: "MessagePosted", thread: "t1", msg: `h${i}`, role: i % 2 ? "assistant" : "user", text: `Earlier message ${i}.`, at: now + 10 + i });
log.push({ $: "MessagePosted", thread: "t2", msg: "o1", role: "user", text: "Something else.", at: now + 9 });
await fs.writeFile(path.join(home, "events.jsonl"), log.map((e) => JSON.stringify(e)).join("\n") + "\n");

let child, ws, next = 0; const waits = new Map(), hubLog = [];
async function hub() {
  child = spawn(binary, ["--home", home, "--port", String(PORT), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], { cwd: project, detached: true, stdio: ["ignore", "pipe", "pipe"], env: {
    PATH: `${agents}:/usr/bin:/bin`, LC_ALL: "C.UTF-8", HOME: temp, TMPDIR: temp, XDG_RUNTIME_DIR: temp, DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent", BP_PARAS_FIXTURE: temp, BACKPLANE_AGENTS: agents, BACKPLANE_NO_SCOPE: "1",
    BACKPLANE_NO_UPDATE: "1", BACKPLANE_PASSIVE: "1", BACKPLANE_VAULT_KEYRING: "file", BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9", BACKPLANE_OPEN: "true" } });
  for (const s of [child.stdout, child.stderr]) s.on("data", (c) => hubLog.push(c));
  for (let i = 0; ; i++) { const up = await fetch(`http://127.0.0.1:${PORT}/hello`).then((r) => r.text(), () => '"starting"'); if (!up.includes('"starting"')) break; if (i > 600) throw Error(`no hub:\n${Buffer.concat(hubLog).toString().slice(-2000)}`); await Bun.sleep(50); }
  const token = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
  ws = new WebSocket(`ws://127.0.0.1:${PORT}/ws?data=1&enc=json`, { headers: { Authorization: `Bearer ${token}` } });
  ws.onmessage = (e) => { const f = JSON.parse(e.data); if (f.t === "reply") waits.get(f.id)?.(f); };
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(Error("no connection")); });
  return token;
}
const kill = () => { try { process.kill(-child.pid, "SIGKILL"); } catch { /* gone */ } };
const rpc = (m, p) => new Promise((res, rej) => { const id = ++next, t = setTimeout(() => rej(Error(`${m} timed out`)), 15000); waits.set(id, (f) => { clearTimeout(t); f.ok ? res(f.result) : rej(Error(`${m}: ${JSON.stringify(f.error)}`)); }); ws.send(JSON.stringify({ id, m, p })); });
const write = (k, n, ms) => rpc("message.send", { thread: "t1", text: `write ${k} ${n} ${ms}` });
const posted = async (k) => { for (let i = 0; !(await rpc("thread.entries", { thread: "t1", limit: 6 })).entries.some((e) => e.kind === "assistant" && e.text.startsWith(`Reply ${k}.`)); i++) { assert.ok(i < 900, "the reply was not posted"); await Bun.sleep(100); } };
const isPosted = async (k) => (await rpc("thread.entries", { thread: "t1", limit: 6 })).entries.some((e) => e.kind === "assistant" && e.text.startsWith(`Reply ${k}.`));

async function pair(file, token) {
  sh(`am force-stop ${PKG}`); adb("uninstall", PKG);
  for (let i = 0; !adb("install", file).toString().includes("Success"); i++) { assert.ok(i < 10, `not installed: ${adb.said}`); await Bun.sleep(3000); } // a device just started is not ready at once
  sh(`pm grant ${PKG} android.permission.POST_NOTIFICATIONS`);
  sh(`am start -W -n ${PKG}/dev.backplane.mobile.DataActivity -d 'bpgpui://pair?url=${encodeURIComponent(`http://10.0.2.2:${PORT}/#token=${token}`)}'`);
  await until("the home list", (s) => { if (has(s, "Pair with this hub?")) { const n = s.findLast((x) => x.text === "Pair"); sh(`input tap ${(n.l + n.r) >> 1} ${(n.t + n.b) >> 1}`); return false; } const skip = s.find((n) => n.text === "Skip"); if (skip) { sh(`input tap ${(skip.l + skip.r) >> 1} ${(skip.t + skip.b) >> 1}`); return false; } return has(s, "Ground plane"); }, 60000);
}
/** The app's main thread, ms on a CPU so far. */
const cpu = () => { const pid = sh(`pidof ${PKG}`).trim(); return Number(sh(`cat /proc/${pid}/task/${pid}/schedstat`).split(" ")[0]) / 1e6; };
async function timed(what) {
  const ms = [];
  sh(`dumpsys gfxinfo ${PKG} reset >/dev/null`);
  for (let i = 0; i < 4; i++) { const k = `${what}${i}`; const a = cpu(); await write(k, 6000, 7); await posted(k); await Bun.sleep(1000); ms.push(Math.round(cpu() - a)); }
  const g = sh(`dumpsys gfxinfo ${PKG}`); console.log(`main thread of ${what}, ms per reply of 6,000 characters:`, ms.join(" "), "|", /Total frames rendered: \d+/.exec(g)?.[0], "|", /Janky frames: [^\n]*/.exec(g)?.[0], "|", /99th percentile: [^\n]*/.exec(g)?.[0]);
}

try {
  adb("root"); await Bun.sleep(2500);
  for (const k of ["animator_duration_scale", "transition_animation_scale", "window_animation_scale"]) sh(`settings put global ${k} 0`); // a moving "Working" dot keeps uiautomator waiting
  const token = await hub(); await pair(apk, token); await tap("Ground plane"); await until("the thread", (s) => has(s, "Earlier message 39."));

  if (process.env.PART !== "time") {
  // a reader at the end
  await write("one", 900, 60);
  let s = await until("the first paragraph", (s) => has(s, "Reply one.")); assert.ok(!(await isPosted("one")), "seen before the reply is written"); assert.equal(count(s, "Reply one."), 1);
  await until("a later paragraph", (s) => has(s, "stitch the planes")); assert.ok(!(await isPosted("one"))); await shot("before-the-end");
  await posted("one"); s = await until("the end of it", (s) => has(s, "That is all.")); assert.equal(count(s, "That is all."), 1, "once"); assert.ok(count(s, "Reply one.") <= 1); await shot("after");
  console.log("ok   shown as it is written, once when its message is there");

  // a reader who has scrolled up
  sh("input swipe 540 700 540 1500 500"); sh("input swipe 540 700 540 1500 500"); await Bun.sleep(800);
  const place = (s) => s.find((n) => /^Earlier message \d+\.$/.test(n.text) && n.t > 500), at = place(screen()); assert.ok(at, "an earlier message on screen");
  await write("two", 900, 25); let looks = 0;
  while (!(await isPosted("two"))) { const n = screen().find((n) => n.text === at.text); assert.ok(n && n.t === at.t, `the reader's place moved: ${JSON.stringify([at, n])}`); looks++; }
  await Bun.sleep(800); assert.equal(screen().find((n) => n.text === at.text)?.t, at.t, "nor when the message came"); assert.ok(looks > 1);
  console.log(`ok   scrolled up: "${at.text}" stayed at ${at.t} px in ${looks + 1} looks`);

  // a reader in the middle of the unfinished reply keeps their line when its message takes over
  for (let i = 0; i < 6; i++) sh("input swipe 540 1700 540 500 120"); await Bun.sleep(600);
  await write("three", 6000, 25); await until("text", (s) => has(s, "Reply three.")); await Bun.sleep(6000);
  sh("input swipe 540 800 540 1400 500"); await Bun.sleep(900);
  const line = screen().find((n) => n.text.length > 60 && n.t > 400 && n.t < 1900); assert.ok(line, `a paragraph on screen: ${JSON.stringify(screen().filter((n) => n.text.length > 20))}`); assert.ok(!(await isPosted("three")));
  await posted("three"); await Bun.sleep(1000); assert.equal(screen().find((n) => n.text === line.text)?.t, line.t, "the line being read stays");
  console.log("ok   reading the unfinished reply: the line stays when the message takes over");

  // left in mid reply and opened again
  for (let i = 0; i < 12; i++) sh("input swipe 540 1700 540 300 80"); await Bun.sleep(600);
  await write("four", 900, 90); await until("text", (s) => has(s, "Reply four."));
  sh("input keyevent KEYCODE_BACK"); await tap("Another thread"); s = await until("the other thread", (s) => has(s, "Something else.")); assert.ok(!has(s, "Reply four."), "not in another thread");
  sh("input keyevent KEYCODE_BACK"); await tap("Ground plane"); s = await until("the text again", (s) => has(s, "Reply four.")); assert.ok(!(await isPosted("four")), "seen before the end"); assert.equal(count(s, "Reply four."), 1);
  await posted("four"); s = await until("the end", (s) => has(s, "That is all.")); assert.equal(count(s, "That is all."), 1);
  console.log("ok   left and opened again in mid reply");

  // streamer mode: as in a message
  await rpc("streamer.set", { on: true }); await Bun.sleep(1000);
  await write("five", 900, 60); const below = (s) => { const first = s.find((n) => n.text.includes("Reply five.")); return first && s.find((n) => n.text.includes("The file is") && n.t > first.t); }; // (an older reply names the file too)
  s = await until("the paragraph with a path", (s) => Boolean(below(s))); assert.ok(!(await isPosted("five")));
  assert.ok(!has(s, "someone"), "the person's folder is hidden"); const masked = below(s).text; assert.ok(masked.includes("~/board.txt"), masked);
  await posted("five"); await Bun.sleep(1000); s = screen(); assert.equal(s.findLast((n) => n.text.includes("The file is"))?.text, masked, "the message says the same"); assert.ok(!has(s, "someone"));
  await rpc("streamer.set", { on: false }); console.log(`ok   streamer mode: "${masked}"`);

  // the hub dies in mid reply and comes back
  await write("six", 6000, 30); await until("text", (s) => has(s, "Reply six.")); kill(); await until("the text gone", (s) => !has(s, "Reply six."), 8000);
  await hub(); await until("the app back on the hub", (s) => has(s, "Send")); await write("seven", 900, 100); s = await until("the next reply", (s) => has(s, "Reply seven."), 60000); assert.equal(count(s, "Reply seven."), 1); await posted("seven");
  console.log("ok   the hub killed in mid reply, and back");
  }

  if (process.env.MAIN_APK && process.env.PART !== "show") {
    await timed("this"); const token2 = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
    await pair(process.env.MAIN_APK, token2); await tap("Ground plane"); await until("the thread", (s) => has(s, "That is all.")); await timed("main");
  }
} catch (e) { console.error("FAIL", e); await shot("fail"); process.exitCode = 1; } finally {
  ws?.close(); kill(); await Bun.sleep(300); await fs.rm(temp, { recursive: true, force: true });
}
