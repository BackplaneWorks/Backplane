// The desktop's embedded page taking over the page an agent opened, end to end: bun test/attach.ts
// The helper runs with its own headless Chrome; a second headless Chrome with a debugging port stands in for the desktop's CEF, its "start
// page" and its panes being pages of a small site on 127.0.0.1. Needs no display and no outside network.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium, type Page } from "playwright-core";
import { findChromium } from "../src/chromium.ts";

const root = mkdtempSync(join(tmpdir(), "bp-attach-"));
const held: (() => void)[] = [];
let gone = 0;
const server = Bun.serve({
  port: 0, hostname: "127.0.0.1",
  async fetch(req) {
    const path = new URL(req.url).pathname;
    if (path === "/gone" && ++gone > 1) return new Response(null, { status: 204 }); // the second load of it ends in nothing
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

const run = () => Bun.spawn(["bun", new URL("../src/main.ts", import.meta.url).pathname, "--engine", "chrome", "--profile", join(root, "profile"), "--jpeg-dir", join(root, "shots"), "--frames", join(root, "f.rgb")],
  { stdin: "pipe", stdout: "pipe", stderr: "ignore" });
let helper = run();
const waiting = new Map<number, (v: any) => void>();
const tabs = new Map<string, any>();
let next = 0;
async function hear() {
  let rest = "";
  for await (const part of helper.stdout.pipeThrough(new TextDecoderStream())) {
    const lines = (rest + part).split("\n"); rest = lines.pop()!;
    for (const line of lines) {
      const v = JSON.parse(line);
      if (v.event === "tabs") tabs.set(v.page, v);
      if (typeof v.id === "number") { waiting.get(v.id)?.(v); waiting.delete(v.id); }
    }
  }
}
void hear();
function ask(page: string, op: string, args: object = {}): Promise<any> {
  const id = ++next;
  helper.stdin.write(JSON.stringify({ id, op, page, ...args }) + "\n"); helper.stdin.flush();
  return new Promise((done, fail) => { waiting.set(id, done); setTimeout(() => fail(new Error(`${op} ${page}: no answer`)), 40_000); });
}
// A pane opens as cef_page.rs does: a tab at `url`, then an attach that names it by its DevTools target.
async function targetOf(page: Page): Promise<string> {
  const s = await panes.newCDPSession(page);
  const id = (await s.send("Target.getTargetInfo")).targetInfo.targetId; await s.detach();
  return id;
}
async function pane(owner: string, url: string, more: object = {}) {
  const page = await panes.newPage(); await page.goto(url);
  const target = await targetOf(page);
  return { page, target, r: await ask(owner, "attach", { endpoint, urls: [url], active: 0, target, ...more }) };
}
async function until(what: string, ok: () => boolean) {
  for (let i = 0; !ok(); i++) { if (i > 500) throw new Error(`never: ${what}`); await Bun.sleep(20); }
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
  await ask("t1", "attach", { endpoint, urls: [`${base}/account`], active: 0, target: one.target, start: true, seed: start, homeUrl: `${base}/signin` });
  check("a later attach leaves the person's page alone", one.page.url(), `${base}/account`);

  // A new desktop has not heard the tabs event yet. The agent is driving an
  // existing desktop target, which can outlive the pane being opened here.
  const existing = await pane("live", start, { start: true, seed: start });
  await ask("live", "navigate", { url: `${base}/signin` });
  await existing.page.evaluate(() => { document.body.textContent = "unsaved"; });
  const original = tabs.get("live").tabs.find((t: any) => t.active).id;
  const reopened = await pane("live", start, { start: true, seed: start, preferLive: true });
  check("a fresh automatic attach keeps the live sign-in tab", [await url("live"), tabs.get("live").tabs.find((t: any) => t.active).id], [`${base}/signin`, original]);
  check("the new viewer receives the original tab without a reload", [reopened.r.result?.live?.tabs[0].id, await existing.page.textContent("body")], [original, "unsaved"]);
  await ask("live", "attach", { endpoint, urls: [start], active: 0, target: reopened.target });
  check("a deliberate switch to a new tab still works", await url("live"), start);
  await existing.page.close();

  // The frame viewer has no picture yet and asks to open while the agent's
  // first request is still waiting for the response headers.
  const pending = ask("loading", "navigate", { url: `${base}/slow` });
  await until("pending request", () => held.length === 1);
  const watch = ask("loading", "open", { homeUrl: start });
  // A screenshot or title lookup can itself wait for the first commit.
  const joining = await pane("loading", "about:blank", { start: true, seed: "about:blank", preferLive: true, homeUrl: start });
  for (const done of held.splice(0)) done();
  check("the desktop follows the pending target", joining.r.result?.live?.page, "loading");
  check("a viewer opening during navigation leaves it in flight", [(await watch).ok, (await pending).ok, await url("loading")], [true, true, `${base}/slow`]);

  const first = { start: true, seed: "about:blank", preferLive: true, homeUrl: start };
  const fresh = await pane("empty", "about:blank", first);
  check("a genuinely empty owner gets the configured start page", [fresh.r.result?.attached, fresh.page.url()], [true, start]);
  // the tab opened blank, and the person had gone to a page in it before the helper was there
  const typed = await pane("typed", `${base}/typed`, first);
  check("an address entered before the helper came is not replaced by the start page", [typed.r.result?.attached, typed.page.url(), await url("typed")], [true, `${base}/typed`, `${base}/typed`]);
  await ask("headless", "open", { url: `${base}/cart` });
  await ask("headless", "tabs", { new: `${base}/signin` });
  const before = tabs.get("headless").tabs.map((t: any) => [t.id, t.active]);
  const shown = await pane("headless", "about:blank", first);
  check("a late viewer keeps both helper tabs and their selection", [shown.r.result?.live?.tabs.map((t: any) => [t.id, t.active]), await url("headless")], [before, `${base}/signin`]);
  await joining.page.close(); await shown.page.close();

  const two = await pane("t2", start, { start: true, seed: start, homeUrl: `${base}/parked` });
  check("a page the last helper had opens again", two.page.url(), `${base}/parked`);

  const none = await pane("t3", start, { start: true, seed: start });
  check("with no page to go on with the start page stays", none.page.url(), start);

  const slow = ask("t4", "navigate", { url: `${base}/slow` });
  await until("the agent's load", () => held.length === 1);
  const late = pane("t4", start, { start: true, seed: start });
  await until("the desktop's load of the same page, the agent's still going", () => held.length === 2);
  for (const done of held.splice(0)) done();
  const four = await late; await slow;
  check("a page still loading for the agent is taken over too", [four.page.url(), await url("t4")], [`${base}/slow`, `${base}/slow`]);

  const mine = await pane("t5", start, { seed: start });
  check("a tab the person chose is not moved", mine.page.url(), start);

  await ask("t7", "open", { url: `${base}/gone` });
  const lost = await pane("t7", start, { start: true, seed: start });
  check("a page the desktop cannot load stays the agent's", [lost.r.ok, tabs.get("t7").external, await url("t7")], [false, false, `${base}/gone`]);

  gone = 0;
  await ask("t8", "open", { url: `${base}/gone` });
  const direct = await panes.newPage(); await direct.goto(`${base}/gone`).catch(() => {}); // the desktop opened that page itself, and it came to nothing
  const failed204 = await ask("t8", "attach", { endpoint, urls: [`${base}/gone`], active: 0, target: await targetOf(direct), start: true, seed: `${base}/gone` });
  check("nor does a page the desktop failed to load itself replace it", [failed204.ok, tabs.get("t8").external, await url("t8")], [false, false, `${base}/gone`]);

  const refused = await Promise.all([{}, { target: "" }, { target: one.target }].map((more) =>
    ask("t6", "attach", { endpoint, urls: [`${base}/account`], active: 0, start: true, seed: start, ...more })));
  check("another thread's page is never attached", [refused.map((r) => r.ok), await url("t1")], [[false, false, false], `${base}/account`]);

  // The helper went away; the desktop's tabs did not. Two threads' tabs show one address, and the first to come back is the older one.
  const same = `${base}/same`;
  await four.page.goto(same); await one.page.goto(same);
  helper.kill(); await helper.exited; tabs.clear(); helper = run(); void hear();
  await ask("t1", "snapshot"); // the agent works on before its page is back: a page of the helper's own
  check("a new helper says that its page is not the desktop's", tabs.get("t1")?.external, false);
  await Promise.all([ask("t1", "attach", { endpoint, urls: [same], active: 0, target: one.target, again: true, homeUrl: `${base}/old` }),
    ask("t4", "attach", { endpoint, urls: [same], active: 0, target: four.target, again: true, homeUrl: `${base}/old` })]);
  check("tabs that come back stay where they were", [one.page.url(), four.page.url()], [same, same]);
  const unsure = await panes.newPage(); await unsure.goto(`${base}/twice`); const unsure2 = await panes.newPage(); await unsure2.goto(`${base}/twice`);
  const guess = () => ask("t9", "attach", { endpoint, urls: [`${base}/twice`], active: 0, target: "" });
  const two2 = (await guess()).ok; await unsure2.close();
  const alone = (await guess()).ok;
  const third = await panes.newPage(); await third.goto(`${base}/twice`);
  await ask("t9", "attach", { endpoint, urls: [`${base}/twice`], active: 0, target: await targetOf(third) });
  check("a tab without a name is taken only when there is no other, the thread's own too", [two2, alone, (await guess()).ok], [false, true, false]);

  await ask("t1", "navigate", { url: `${base}/first` }); await ask("t4", "navigate", { url: `${base}/fourth` });
  check("and each is its own thread's", [one.page.url(), four.page.url()], [`${base}/first`, `${base}/fourth`]);

  helper.kill(); await helper.exited; tabs.clear(); helper = run(); void hear();
  await ask("t1", "navigate", { url: `${base}/newer` }); // done before the desktop is back
  await ask("t1", "attach", { endpoint, urls: [`${base}/first`], active: 0, target: one.target, start: true, seed: `${base}/newer`, again: true, homeUrl: `${base}/first` });
  check("a page the agent went to meanwhile goes on in the desktop's tab", [one.page.url(), await url("t1"), tabs.get("t1").external], [`${base}/newer`, `${base}/newer`, true]);
} catch (e) { console.log("FAIL", e); failed++; }
helper.kill(); await helper.exited; await desk.close(); server.stop(true); rmSync(root, { recursive: true, force: true });
console.log(failed ? `${failed} failed` : "all passed"); process.exit(failed ? 1 : 0);
