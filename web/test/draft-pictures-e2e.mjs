// bun web/test/draft-pictures-e2e.mjs after installing tools/browser dependencies: the store that keeps an unsent message's pictures over a reload,
// in Chrome and, when there is one (FIREFOX=<its program>), in Firefox.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium, firefox } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const js = await (await Bun.build({ entrypoints: [resolve(root, "web/src/draft-pictures.ts")], target: "browser" })).outputs[0].text();
const browsers = [["Chrome", () => chromium.launch({ channel: "chrome", headless: true })]];
if (process.env.FIREFOX) browsers.push(["Firefox", () => firefox.launch({ channel: "moz-firefox", executablePath: process.env.FIREFOX, headless: true })]);
else console.log("FIREFOX is not set: Chrome only");

for (const [name, launch] of browsers) {
  const browser = await launch();
  try {
    const page = await browser.newPage();
    await page.route("**/*", (r) => r.fulfill(r.request().url().endsWith(".js") ? { contentType: "text/javascript", body: js } : { contentType: "text/html", body: "<p>" }));
    const load = async () => {
      await page.goto("http://127.0.0.1:39930/");
      await page.evaluate(async () => {
        window.make = (await import("/draft-pictures.js")).DraftPictures;
        window.store = new make(indexedDB);
        window.seen = async (thread) => Promise.all((await store.read(thread)).map(async (k) => [k.name, k.mime, k.key ?? "", await k.blob.text()]));
      });
    };
    await load();
    // the page's empty start does not count before what was kept is read
    assert.deepEqual(await page.evaluate(async () => { await store.keep("a", []); return seen("a"); }), []);
    await page.evaluate(async () => {
      const picture = { name: "a.png", mime: "image/png", key: "k1", blob: undefined };
      await store.keep("a", [picture]); // still being made ready
      picture.blob = new Blob(["one"]);
      await store.keep("a", [picture, { name: "t.pdf", mime: "application/pdf", file: new File(["two"], "t.pdf") }]);
      await store.read("b");
      await store.keep("b", [picture]);
    });
    assert.equal(await page.evaluate(() => store.onlyHere()), false);

    await load();
    assert.deepEqual(await page.evaluate(async () => { await store.keep("a", []); return seen("a"); }), [["a.png", "image/png", "k1", "one"], ["t.pdf", "application/pdf", "", "two"]], name);
    assert.deepEqual(await page.evaluate(() => seen("a")), [], "once in a page");
    await page.evaluate(() => store.keep("a", [])); // sent, or taken out
    await load();
    assert.deepEqual(await page.evaluate(() => seen("a")), [], name);

    // thirty days later it is gone, and a page without a store says that it has it alone
    await load();
    assert.equal(await page.evaluate(async () => { const later = new make(indexedDB, () => Date.now() + 31 * 86_400_000); await later.read("a"); return (await store.read("b")).length; }), 0);
    assert.equal(await page.evaluate(async () => {
      const none = new make(undefined);
      const got = await none.read("a");
      await none.keep("a", [{ name: "a.png", mime: "image/png", key: "k", blob: new Blob(["x"]) }]);
      const alone = none.onlyHere();
      await none.keep("a", []);
      return [got.length, alone, none.onlyHere()].join();
    }), "0,true,false");

    // signed out: every thread's pictures go, nothing is written after it, and a store that hangs or fails holds nobody up
    assert.deepEqual(await page.evaluate(async () => {
      const picture = { name: "a.png", mime: "image/png", key: "k1", blob: new Blob(["one"]) };
      for (const thread of ["c", "d"]) { await store.read(thread); await store.keep(thread, [picture]); }
      const before = (await new make(indexedDB).read("c")).length;
      await store.forget();
      await store.keep("c", [picture, picture]);
      const after = new make(indexedDB), left = [(await after.read("c")).length, (await after.read("d")).length];
      const start = performance.now();
      await new make({ open: () => ({}) }).forget(50);
      await new make(undefined).forget(5_000);
      await new make({ open: () => { throw new Error("no store"); } }).forget(5_000);
      return [before, left, store.onlyHere(), performance.now() - start < 1_000];
    }), [1, [0, 0], false, true], `${name}: signed out`);
    console.log(`${name}: ok`);
  } finally { await browser.close(); }
}
