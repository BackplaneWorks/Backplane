// bun web/test/reply-bubble-e2e.mjs after installing tools/browser dependencies and building web.
// A short reply under a long quote takes the room its words take, and nothing in the chat leaves it: at the usual monitors' and tiled
// windows' widths, at page zooms from 80% to 160% (the web client's text size is the browser's zoom: the same page in width / zoom px).
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["chat", "composer"].map((name) => resolve(root, `web/src/${name}.ts`)),
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:provider-marks$/ }, () => ({ path: "marks", namespace: "marks" }));
      build.onLoad({ filter: /.*/, namespace: "marks" }, () => ({ contents: "export const PROVIDER_MARKS={}" }));
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "locale", namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const CATALOGS={en:{}}" }));
    },
  }],
});
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage();
  const modules = new Map(await Promise.all(built.outputs.map(async (o) => [o.path.split("/").pop(), await o.text()])));
  await page.route("**/*", (r) => {
    const js = modules.get(r.request().url().split("/").pop());
    return r.fulfill(js ? { contentType: "text/javascript", body: js } : { contentType: "text/html", body: '<div id="chat"></div>' });
  });
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    const { ComposerView } = await import("/composer.js");
    const pane = document.querySelector("#chat");
    pane.className = "bp-center";
    pane.style.height = "100vh";
    const chat = new ChatView(pane, {});
    new ComposerView(pane, {});
    const quote = "Here is every change made in this session: the board, its schematic, the gerbers and the parts list, each checked against the fab's rules.";
    const user = (id, text, replyTo) => ({ id, kind: "user", at: 1700000000000, text, ...(replyTo ? { replyTo } : {}) });
    chat.setThread({ id: "t" }, [
      { id: "a", kind: "assistant", at: 1700000000000, text: quote },
      user("short", "which of these waits for me", { id: "a", quote }),
      user("word", "ok", { id: "a", quote: "x".repeat(140) }),
      user("plain", "thanks"),
    ], false, null, null);
  });
  let bubbles = 0;
  for (const [w, h] of [[1280, 720], [1366, 768], [1440, 900], [1920, 1080], [2560, 1440], [3840, 2160], [640, 720], [720, 900], [960, 1080]]) {
    for (const zoom of [0.8, 0.9, 1, 1.1, 1.25, 1.4, 1.5, 1.6]) {
      await page.setViewportSize({ width: Math.round(w / zoom), height: Math.round(h / zoom) });
      const seen = await page.evaluate(() => [...document.querySelectorAll(".bp-entry-user")].map((el) => {
        const box = el.getBoundingClientRect();
        const range = document.createRange();
        const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
        const rects = [];
        while (walker.nextNode()) { range.selectNodeContents(walker.currentNode); rects.push(...range.getClientRects()); }
        return {
          under: box.bottom - Math.max(...rects.map((r) => r.bottom)),
          out: Math.max(box.left - Math.min(...rects.map((r) => r.left)), Math.max(...rects.map((r) => r.right)) - box.right, box.right - innerWidth, -box.left),
        };
      }));
      assert.equal(seen.length, 3);
      for (const [i, b] of seen.entries()) {
        const at = `message ${i} in ${w}x${h} at ${zoom * 100}%`;
        assert.ok(b.under <= 16, `${b.under.toFixed(0)} px empty under the last line of ${at}`);
        assert.ok(b.out <= 1, `text or bubble ${b.out.toFixed(0)} px outside: ${at}`);
        bubbles += 1;
      }
    }
  }
  console.log(`reply bubbles: ${bubbles} checked, each as tall as its words`);
} finally {
  await browser.close();
}
