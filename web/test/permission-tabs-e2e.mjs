// bun web/test/permission-tabs-e2e.mjs after installing tools/browser dependencies and building web: a message sent while a permission change is on its way
// is not sent by another tab or after a reload before the hub has said yes. The hub is a stand-in socket; no message reaches an agent.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  for (const end of ["yes", "no", "reload"]) {
    const ctx = await browser.newContext({ viewport: { width: 1200, height: 780 } });
    await ctx.route("**/*", async (r) => {
      const at = new URL(r.request().url()).pathname, f = Bun.file(resolve(root, "web/dist", at === "/" ? "index.html" : at.slice(1)));
      return (await f.exists()) ? r.fulfill({ contentType: f.type, body: Buffer.from(await f.arrayBuffer()) }) : r.fulfill({ status: 404 });
    });
    await ctx.addInitScript(() => {
      const th = { id: "t1798640000-101", title: "Example", project: "p1", runtime: "", state: "idle", provider: "claude", model: "opus" };
      localStorage.setItem("bp.lastThread", th.id); window.calls = [];
      const choice = (label, value, on = false) => ({ label, value, ok: true, on });
      const answers = {
        "threads.list": { threads: [th] }, "projects.list": { projects: [{ id: "p1", title: "Demo" }] }, "thread.open": { thread: th, entries: [] },
        "thread.picker": { picker: { chip: "claude / opus", sections: [{ action: "runtime", choices: [choice("Approval required", "approval-required"), choice("Full access", "full-access", true)] }, { action: "model", choices: [choice("opus", "opus", true)] }] } },
      };
      window.WebSocket = class extends EventTarget {
        static OPEN = 1; readyState = 1;
        constructor() { super(); setTimeout(() => this.emit({ t: "hello", features: ["open", "picker"], locale: "en" }), 20); }
        emit(o) { this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(o) })); }
        close() {}
        send(body) {
          const { id, m, p } = JSON.parse(body); window.calls.push([m, p]);
          if (m === "thread.pick") { window.answer = (ok) => this.emit(ok ? { t: "reply", id, ok: true, result: { thread: { ...th, runtime: p.value } } } : { t: "reply", id, ok: false, error: "refused" }); return; }
          if (m !== "message.send") setTimeout(() => this.emit({ t: "reply", id, ok: true, result: answers[m] ?? {} }), 2);
        }
      };
    });
    const tab = async () => { const p = await ctx.newPage(); p.setDefaultTimeout(5000); await p.goto("http://127.0.0.1:39932/"); await p.getByTestId("composer-input").waitFor(); await p.waitForTimeout(300); return p; };
    const sent = (p) => p.evaluate(() => window.calls.filter(([m]) => m === "message.send").map(([, x]) => x.text));
    const a = await tab(), input = a.getByTestId("composer-input");
    await input.fill("careful with this"); await a.getByTestId("composer-model-chip").click();
    await a.getByTestId("model-perm-approval-required").click();
    await input.click(); await input.press("Enter"); await a.waitForTimeout(100);
    assert.deepEqual(await sent(a), [], "the first tab waits for the change");
    if (end === "reload") { await a.reload(); await a.getByTestId("composer-input").waitFor(); await a.waitForTimeout(300); }
    const b = await tab();
    assert.deepEqual(await sent(b), [], "a second tab does not send it");
    if (end === "reload") {
      assert.deepEqual(await sent(a), [], "nor does the page after a reload");
      await a.getByText("message not sent").waitFor();
    } else {
      await a.evaluate((ok) => window.answer(ok), end === "yes"); await a.waitForTimeout(200);
      const all = [...await sent(a), ...await sent(b)];
      if (end === "yes") assert.ok(all.length && all.every((x) => x === "careful with this"), "sent once the hub has said yes");
      else assert.deepEqual(all, [], "a refused change sends nothing");
    }
    await ctx.close();
    console.log(`ok: ${end}`);
  }
} finally { await browser.close(); }
