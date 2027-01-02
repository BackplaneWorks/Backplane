// Opening a thread in the web page shows its newest message, and it stays there while the agent writes; a reader further up is left alone.
// Needs scripts/mobile/history-rig.sh started with END=1:   HISTORY_LINK=<its link> HISTORY_CTL=http://127.0.0.1:<PORT+2>/ bun web/test/open-at-end-e2e.mjs
// END_ROUNDS: how often each way is taken (default 2); END_SECONDS: how long each opening is watched, 3 (default) or 10.
import { createRequire } from "node:module";
import { resolve } from "node:path";
const { chromium } = createRequire(resolve(import.meta.dir, "../../tools/browser/package.json"))("playwright-core");
const link = process.env.HISTORY_LINK, ctl = process.env.HISTORY_CTL;
if (!link || !ctl) { console.error("open-at-end-e2e: HISTORY_LINK and HISTORY_CTL are needed"); process.exit(2); }
const rounds = Number(process.env.END_ROUNDS ?? 2), seconds = Number(process.env.END_SECONDS ?? 3);
const marks = [0.5, 1, 3, 10].filter((t) => t <= seconds);
const WAYS = ["list", "running", "cold", "slow", "worse", "unread", "resize"];
const THREADS = ["work1", "work2", "work3", "rest"];
// the page's files, its socket and everything else passed on to the hub (which serves pages only to paired browsers over its private address)
const root = resolve(import.meta.dir, "../.."), { origin, hash } = new URL(link), headers = { Authorization: `Bearer ${hash.slice("#token=".length)}` };
const site = Bun.serve({
  port: 0, hostname: "127.0.0.1",
  async fetch(r, server) {
    const u = new URL(r.url);
    if (u.pathname === "/ws") return server.upgrade(r, { data: { q: u.search } }) ? undefined : new Response("", { status: 400 });
    const f = Bun.file(resolve(root, "web/dist", "." + (u.pathname === "/" ? "/index.html" : u.pathname)));
    return await f.exists() ? new Response(f) : fetch(origin + u.pathname + u.search, { headers });
  },
  websocket: {
    open(c) { const h = (c.data.hub = new WebSocket(origin.replace("http", "ws") + "/ws" + c.data.q, { headers })); h.binaryType = "arraybuffer"; c.data.wait = []; h.onopen = () => { for (const m of c.data.wait.splice(0)) h.send(m); }; h.onmessage = (e) => c.send(typeof e.data === "string" ? e.data : new Uint8Array(e.data)); h.onclose = () => c.close(); },
    message(c, m) { const h = c.data.hub; if (h.readyState === 1) h.send(m); else c.data.wait.push(m); },
    close(c) { c.data.hub.close(); },
  },
});
const browser = await chromium.launch({ channel: "chrome", headless: true });

// One measure a frame, from the first frame that shows a row of the thread.
const watch = (page, thread) => page.evaluate(({ marks, title }) => new Promise((done) => {
  const gaps = {}; let from = 0, worst = 0, off = 0, next = 0; const begun = performance.now();
  const tick = (now) => {
    const v = document.querySelector('[data-testid="timeline"]');
    if (v?.clientHeight && document.querySelector(".bp-crumb-thread")?.textContent.includes(title) && v.querySelector("[data-entry-id]:not([data-last-thread])")) {
      from ||= now; const gap = Math.round(v.scrollHeight - v.scrollTop - v.clientHeight);
      if (gap > 8) { off++; worst = Math.max(worst, gap); }
      if (now - from >= marks[next] * 1000) gaps[marks[next++]] = gap;
    }
    if (next === marks.length || now - begun > 45000) done({ gaps, worst, off }); else requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}), { marks, title: TITLES[thread] });

// the row, looked for by its title where the list folds an idle thread away
const TITLES = { work1: "Motor board", work2: "Sensor board", work3: "Power board", rest: "Finished board", news: "Unread board" };
async function open(page, thread) {
  const row = page.getByTestId(`thread-row-${thread}`).first(), search = page.getByPlaceholder(/^Search(…|\.\.\.)$/).first(), folded = !await row.isVisible();
  if (folded) await search.fill(TITLES[thread]);
  await page.evaluate(() => document.querySelectorAll("[data-entry-id]").forEach((e) => { e.dataset.lastThread = "1"; }));
  await row.click({ timeout: 15000 });
  if (folded) await search.fill("");
}
const all = []; const left = new Set();
const fetchCtl = (p) => fetch(ctl + p).then((r) => r.text());
let page;
try {
  const context = await browser.newContext({ serviceWorkers: "block", viewport: { width: 1280, height: 820 } });
  page = await context.newPage(); await page.goto(site.url.href); await page.getByTestId("sidebar-list").waitFor({ timeout: 30000 });
  for (let round = 0; round < rounds; round++) for (const [i, way] of WAYS.entries()) {
    const thread = way === "unread" ? "news" : THREADS[(round + i) % (way === "running" ? 3 : 4)], other = thread === "work1" ? "work2" : "work1";
    await open(page, way === "running" ? other : thread === "rest" ? "news" : "rest"); await page.waitForTimeout(way === "running" ? 1000 : 300);
    if (way === "slow") await fetchCtl("net/20000/60");
    if (way === "worse") await fetchCtl("net/1500/400");
    if (way === "cold") { await open(page, thread); await page.waitForTimeout(1000); await page.reload({ waitUntil: "commit" }); } else await open(page, thread);
    if (way === "resize") setTimeout(() => void page.setViewportSize({ width: round % 2 ? 1280 : 760, height: round % 2 ? 820 : 600 }), 250);
    const got = await watch(page, thread); all.push({ way, thread, up: left.has(thread), ...got });
    console.log(`OPEN ${all.length} ${way} ${thread} up=${left.has(thread)} ${marks.map((t) => `${t}s=${got.gaps[t] ?? "-"}`).join(" ")} worst=${got.worst} off=${got.off}`);
    await fetchCtl("net/0/0"); if (way === "resize") await page.setViewportSize({ width: 1280, height: 820 });
    left.delete(thread);
    if ((round + i) % 2 === 0) { await page.mouse.move(800, 400); for (let k = 0; k < 4; k++) { await page.mouse.wheel(0, -500); await page.waitForTimeout(60); } left.add(thread); }
  }
} catch (e) { if (process.env.END_SHOT) await page?.screenshot({ path: process.env.END_SHOT }).catch(() => {}); throw e; } finally { await browser.close(); site.stop(true); await fetchCtl("net/0/0"); }
for (const t of marks) { const g = all.map((o) => o.gaps[t]).filter((x) => x !== undefined); console.log(`RESULT ${t}s: ${g.filter((x) => x <= 8).length} of ${all.length} at the end, furthest ${Math.max(0, ...g)} px`); }
const bad = all.filter((o) => marks.some((t) => !(o.gaps[t] <= 8)));
for (const o of bad) console.log("FAIL", JSON.stringify(o));
process.exit(bad.length ? 1 : 0);
