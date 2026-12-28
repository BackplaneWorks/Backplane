// The desktop's embedded page taking over the page an agent opened, end to end: bun test/attach.ts
// The helper runs with its own headless Chrome; a second headless Chrome with a debugging port stands in for the desktop's CEF, its "start
// page" and its panes being pages of a small site on 127.0.0.1. Needs no display and no outside network.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { findChromium } from "../src/chromium.ts";

const root = mkdtempSync(join(tmpdir(), "bp-attach-"));
const held: (() => void)[] = [];
const server = Bun.serve({
  port: 0, hostname: "127.0.0.1",
  async fetch(req) {
    const path = new URL(req.url).pathname;
    if (path === "/slow") await new Promise<void>((done) => { held.push(done); });
    return new Response(`<!doctype html><title>${path}</title><body>${path}</body>`, { headers: { "content-type": "text/html" } });
  },
});
const base = `http://127.0.0.1:${server.port}`, start = `${base}/start`;
const executablePath = await findChromium();
const port = 20000 + Math.floor(Math.random() * 20000);
const desk = await chromium.launch({ executablePath, headless: true, args: [`--remote-debugging-port=${port}`] });
const panes = await desk.newContext();
const endpoint = `http://127.0.0.1:${port}`;

const helper = Bun.spawn(["bun", new URL("../src/main.ts", import.meta.url).pathname, "--engine", "chrome", "--profile", join(root, "profile"), "--jpeg-dir", join(root, "shots"), "--frames", join(root, "f.rgb")],
  { stdin: "pipe", stdout: "pipe", stderr: "ignore" });
const waiting = new Map<number, (v: any) => void>();
const tabs = new Map<string, any>();
let next = 0;
void (async () => {
  let rest = "";
  for await (const part of helper.stdout.pipeThrough(new TextDecoderStream())) {
    const lines = (rest + part).split("\n"); rest = lines.pop()!;
    for (const line of lines) {
      const v = JSON.parse(line);
      if (v.event === "tabs") tabs.set(v.page, v);
      if (typeof v.id === "number") { waiting.get(v.id)?.(v); waiting.delete(v.id); }
    }
  }
})();
function ask(page: string, op: string, args: object = {}): Promise<any> {
  const id = ++next;
  helper.stdin.write(JSON.stringify({ id, op, page, ...args }) + "\n"); helper.stdin.flush();
  return new Promise((done, fail) => { waiting.set(id, done); setTimeout(() => fail(new Error(`${op} ${page}: no answer`)), 40_000); });
}
// A pane opens as cef_page.rs does: a tab at `url`, then an attach that names it.
async function pane(owner: string, url: string, more: object = {}) {
  const page = await panes.newPage(); await page.goto(url);
  return { page, r: await ask(owner, "attach", { endpoint, urls: [url], active: 0, ...more }) };
}
let failed = 0;
function check(what: string, got: unknown, want: unknown) {
  const ok = JSON.stringify(got) === JSON.stringify(want);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : `: ${JSON.stringify(got)}, not ${JSON.stringify(want)}`}`); if (!ok) failed++;
}
const url = async (owner: string) => (await ask(owner, "status")).result.url;

try {
  await ask("t1", "open", { url: `${base}/signin` });
  check("the agent's page is the helper's own", tabs.get("t1")?.external, false);
  const one = await pane("t1", start, { start: true, seed: start });
  check("the pane goes on with the agent's page", [one.r.ok, one.page.url(), await url("t1")], [true, `${base}/signin`, `${base}/signin`]);
  check("and is the only tab, the desktop's", [tabs.get("t1").external, tabs.get("t1").tabs.length], [true, 1]);
  await one.page.goto(`${base}/account`);
  await ask("t1", "attach", { endpoint, urls: [`${base}/account`], active: 0, start: true, seed: start, homeUrl: `${base}/signin` });
  check("a later attach leaves the person's page alone", one.page.url(), `${base}/account`);

  const two = await pane("t2", start, { start: true, seed: start, homeUrl: `${base}/parked` });
  check("a page the last helper had opens again", two.page.url(), `${base}/parked`);

  const none = await pane("t3", start, { start: true, seed: start });
  check("with no page to go on with the start page stays", none.page.url(), start);

  const slow = ask("t4", "navigate", { url: `${base}/slow` });
  while (!server.pendingRequests) await Bun.sleep(20);
  const opened = await panes.newPage(); await opened.goto(start + "?4");
  const attached = ask("t4", "attach", { endpoint, urls: [start + "?4"], active: 0, start: true, seed: start + "?4" });
  const stop = setInterval(() => { for (const done of held.splice(0)) done(); }, 100);
  await attached; await slow; clearInterval(stop);
  check("a page still loading for the agent is taken over too", opened.url(), `${base}/slow`);

  const mine = await pane("t5", start, { seed: start });
  check("a tab the person chose is not moved", mine.page.url(), start);

  const other = await ask("t6", "attach", { endpoint, urls: [`${base}/account`], active: 0, start: true, seed: start });
  check("another thread's page is never attached", [other.ok, await url("t1")], [false, `${base}/account`]);
} catch (e) { console.log("FAIL", e); failed++; }
helper.kill(); await helper.exited; await desk.close(); server.stop(true); rmSync(root, { recursive: true, force: true });
console.log(failed ? `${failed} failed` : "all passed"); process.exit(failed ? 1 : 0);
