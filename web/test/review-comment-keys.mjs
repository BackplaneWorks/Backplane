// bun web/test/review-comment-keys.mjs with tools/browser's dependencies installed.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
const require = createRequire(new URL("../../tools/browser/package.json", import.meta.url));
const { chromium } = require("playwright-core");

const build = await Bun.build({
  entrypoints: [import.meta.dir + "/../src/viewers/panes.ts"],
  plugins: [{ name: "empty catalogs", setup(b) {
    b.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "catalogs", namespace: "fixture" }));
    b.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const CATALOGS = {en:{}}", loader: "js" }));
  } }],
});
assert.ok(build.success, String(build.logs));
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(4000);
  const bundle = await build.outputs[0].text();
  await page.route("**/*", route => route.fulfill(new URL(route.request().url()).pathname === "/"
    ? { contentType: "text/html", body: "<main></main>" }
    : { contentType: "text/javascript", body: bundle }));
  await page.goto("https://example.test/");
  await page.evaluate(async () => {
    const { mountReviewPane } = await import("/panes.js");
    window.posts = [];
    window.escapes = 0;
    window.addEventListener("keydown", e => { if (e.key === "Escape") escapes++; });
    const rpc = (method, params) => {
      if (method === "review.page") return new Promise(resolve => { window.finishChecks = resolve; });
      if (method === "review.comment") {
        posts.push(params);
        return new Promise(resolve => { window.finishPost = resolve; });
      }
      return Promise.resolve({ comments: posts });
    };
    mountReviewPane(document.querySelector("main"), { hub: { rpc } }, "thread");
  });

  const input = page.locator(".bp-review-input");
  const focused = () => input.evaluate(el => el === document.activeElement);
  const key = k => page.keyboard.press(k);
  await page.getByText("Comments", { exact: true }).click();
  assert.ok(await focused());
  await page.keyboard.type("R1");
  await key("Control+a");
  await key("Control+x");
  await page.keyboard.type("movx ");
  await key("ArrowLeft");
  await key("Backspace");
  // The slower Checks response must leave the input and its caret in place.
  await page.evaluate(() => finishChecks({ report: { md: "old report" } }));
  await page.keyboard.type("e");
  await key("ArrowRight");
  await key("Control+v");
  assert.equal(await input.inputValue(), "move R1");
  await key("Enter");
  await page.keyboard.type(" again");
  await key("Enter");
  assert.deepEqual(await page.evaluate(() => posts), [{ thread: "thread", op: "add", text: "move R1" }]);
  await page.evaluate(() => finishPost({}));
  await page.locator(".bp-review-comment").waitFor();
  assert.ok(await focused());
  assert.equal(await input.inputValue(), "move R1 again");
  await key("Escape");
  assert.equal(await input.inputValue(), "");
  assert.equal(await focused(), false);
  assert.deepEqual(await page.evaluate(() => [posts.length, escapes]), [1, 0]);
} finally {
  await browser.close();
}
