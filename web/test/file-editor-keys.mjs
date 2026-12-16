// bun web/test/file-editor-keys.mjs after installing tools/browser's dependencies.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
const require = createRequire(new URL("../../tools/browser/package.json", import.meta.url));
const { chromium } = require("playwright-core");

const build = await Bun.build({
  entrypoints: [import.meta.dir + "/../src/viewers/files-explorer.ts"],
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
  await page.route("**/*", route => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/") return route.fulfill({ contentType: "text/html", body: "<main></main>" });
    if (path === "/assets/editor.js") return route.fulfill({ contentType: "text/javascript", path: import.meta.dir + "/../dist/assets/editor.js" });
    return route.fulfill({ contentType: "text/javascript", body: bundle });
  });
  await page.goto("https://example.test/");
  await page.evaluate(async () => {
    const { mountFilesExplorer } = await import("/files.js");
    window.keys = [];
    window.saves = [];
    window.addEventListener("keydown", e => keys.push(e.key));
    const rpc = async (method, args) => {
      if (method === "files.load") return { text: "", sha: "base", size: 0 };
      if (method === "files.act") saves.push(args.text);
      return {};
    };
    mountFilesExplorer(document.querySelector("main"), { hub: { rpc } }, "test", () => {}, { path: "test.txt" });
  });
  const editor = page.locator(".cm-content");
  await editor.focus();
  await page.keyboard.type("w3b/");
  await page.keyboard.press("Control+z");
  assert.equal(await editor.innerText().then(t => t.trim()), "");
  await page.keyboard.press("Control+Shift+z");
  await page.keyboard.press("Control+k");
  assert.deepEqual(await page.evaluate(() => keys), []);
  await page.keyboard.press("Control+Shift+S");
  assert.deepEqual(await page.evaluate(() => saves), []);
  await page.keyboard.press("Control+s");
  assert.deepEqual(await page.evaluate(() => saves), ["w3b/"]);
  await page.keyboard.press("Control+f");
  await page.locator(".cm-search input").first().waitFor();
  await page.keyboard.press("Escape");
  await page.locator(".cm-search").waitFor({ state: "hidden" });
  await page.locator(".bp-fx-filter").focus();
  await page.keyboard.press("Control+Shift+p");
  assert.deepEqual(await page.evaluate(() => keys), []);
  await page.evaluate(() => document.activeElement.blur());
  await page.keyboard.press("w");
  assert.deepEqual(await page.evaluate(() => keys), ["w"]);
} finally {
  await browser.close();
}
