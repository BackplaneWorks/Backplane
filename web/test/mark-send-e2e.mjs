// bun web/test/mark-send-e2e.mjs after installing tools/browser dependencies: what is drawn or typed while marks are on their way to the thread stays;
// marks sent as they are on the sheet are taken off the board and the sheet closes. A model's picture goes to no other thread than the one it was marked in.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/viewers/mark-hand.ts")],
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:/ }, (a) => ({ path: a.path, namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const PROVIDER_MARKS={}; export const CATALOGS={en:{}}" }));
    },
  }],
});
if (!built.success) throw built.logs;
const js = await built.outputs[0].text();
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  for (const change of ["nothing", "note", "label", "mark"]) {
    const page = await browser.newPage({ viewport: { width: 390, height: 800 } });
    await page.route("**/*", (r) => r.fulfill(r.request().url().endsWith("mark-hand.js") ? { contentType: "text/javascript", body: js }
      : { contentType: "text/html", body: '<div class="bp-app"></div>' }));
    await page.goto("http://127.0.0.1:39931/");
    const got = await page.evaluate(async (change) => {
      const { markHand } = await import("/mark-hand.js");
      const canvas = document.createElement("canvas"); document.body.append(canvas);
      const plot = { canvas, camera: () => ({ key: "0|root|test" }), frame: true, cx: 0, cy: 0, scale: 1 }, calls = [];
      const rpc = (method, params) => new Promise((answer) => calls.push({ method, params: JSON.stringify(params), answer }));
      const hand = markHand(plot, { hub: { hasFeature: () => true, rpc } }, () => ({ page: "board", threadId: "a", activePlotKey: "0|root|test", plot2d: plot }), () => {}, () => {});
      const box = (label) => ({ tool: "Box", points: [[0, 0], [1, 1]], label, letter: 1 });
      const id = (x) => document.querySelector(`[data-testid="mark-${x}"]`);
      const type = (field, words) => { field.value = words; field.dispatchEvent(new Event("input")); };
      const now = () => ({ note: hand.note, labels: hand.book.marks.map((m) => m.label), undo: hand.book.canUndo, open: !!document.querySelector(".bp-hand-sheet[open]"), canSend: !!id("send-now") && !id("send-now").disabled });
      const answer = async () => { calls.at(-1).answer({}); await new Promise((r) => setTimeout(r, 30)); return now(); };
      hand.shown(); hand.book.add(box("first")); hand.refresh();
      id("send").click(); type(id("note"), "please check"); id("send-now").click();
      const asked = { method: calls[0].method, whole: calls[0].params.includes("first") && calls[0].params.includes("please check"), canSend: now().canSend };
      if (change === "note") type(id("note"), "please check this too");
      if (change === "label") type(id("label-0"), "first, moved");
      if (change === "mark") hand.book.add(box("second"));
      const after = await answer();
      if (change === "nothing") return { asked, after };
      id("send-now").click();
      return { asked, after, again: calls.at(-1).params, end: await answer() };
    }, change);
    assert.deepEqual(got.asked, { method: "viewer.redline", whole: true, canSend: false }, change);
    const clean = { note: "", labels: [], undo: false, open: false, canSend: false };
    if (change === "nothing") assert.deepEqual(got.after, clean, "sent marks are off the board");
    else {
      const note = change === "note" ? "please check this too" : "please check", labels = { note: ["first"], label: ["first, moved"], mark: ["first", "second"] }[change];
      assert.deepEqual(got.after, { note, labels, undo: true, open: true, canSend: true }, `a changed ${change} stays`);
      for (const words of [note, ...labels]) assert.ok(got.again.includes(words), `"${words}" goes with the next Send`);
      assert.deepEqual(got.end, clean, `and then the board is clear (${change})`);
    }
    await page.close();
    console.log(`ok: ${change} changed while on its way`);
  }
  for (const change of ["nothing", "thread", "file"]) {
    const page = await browser.newPage({ viewport: { width: 390, height: 800 } });
    await page.route("**/*", (r) => r.fulfill(r.request().url().endsWith("mark-hand.js") ? { contentType: "text/javascript", body: js }
      : { contentType: "text/html", body: '<div class="bp-app"></div>' }));
    await page.goto("http://127.0.0.1:39931/");
    const got = await page.evaluate(async (change) => {
      const { markHand } = await import("/mark-hand.js");
      const canvas = document.createElement("canvas"); document.body.append(canvas);
      let drawn; const sent = [];
      const now = { page: "mech", threadId: "a", selectedMech: "one.step", filesInfo: {}, solid3d: { hand: { png: () => new Promise((ok) => { drawn = ok; }) } } };
      const view = { canvas, draw: () => {}, view: () => ({ w: 300, h: 150, x: 0, y: 0, scale: 1 }) };
      const open = () => { const h = markHand(view, { hub: { hasFeature: () => true }, sendPicture: async (text) => { sent.push([now.threadId, text]); } }, () => now, () => {}, () => {}); h.shown(); return h; };
      const id = (x) => document.querySelector(`[data-testid="mark-${x}"]`);
      let hand = open(); hand.book.add({ tool: "Box", points: [[0, 0], [1, 1]], label: "first", letter: 1 }); hand.refresh();
      id("send").click(); id("send-now").click(); id("cancel").click(); hand.destroy();
      if (change === "thread") now.threadId = "b";
      if (change === "file") now.selectedMech = "two.step";
      drawn(new Blob(["picture"])); await new Promise((r) => setTimeout(r, 30));
      now.threadId = "a"; now.selectedMech = "one.step"; hand = open();
      return { sent, left: hand.book.marks.map((m) => m.label) };
    }, change);
    if (change === "nothing") { assert.equal(got.sent.length, 1); assert.equal(got.sent[0][0], "a"); assert.match(got.sent[0][1], /model one\.step[^]*first/); assert.deepEqual(got.left, []); }
    else assert.deepEqual(got, { sent: [], left: ["first"] }, `another ${change} gets nothing and the mark stays`);
    await page.close();
    console.log(`ok: ${change} changed while the picture was made`);
  }
} finally { await browser.close(); }
