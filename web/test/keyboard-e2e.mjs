// bun web/test/keyboard-e2e.mjs after installing tools/browser dependencies and building web.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["addproject"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
    return r.fulfill(js ? { contentType: "text/javascript", body: js }
      : { contentType: "text/html", body: '<!doctype html><div id="root"><textarea></textarea></div>' });
  });
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  const press = (key) => page.keyboard.press(key);
  await page.evaluate(async () => {
    const { AddProjectDialog } = await import("/addproject.js");
    const message = document.querySelector("textarea");
    message.focus();
    window.add = new AddProjectDialog(document.querySelector("#root"), {
      hub: { hasFeature: () => false, rpc: async () => ({ path: "/projects", dirs: ["Radio"] }) },
    });
    add.open();
  });
  await page.keyboard.type("folder");
  assert.equal(await page.locator("textarea").inputValue(), "", "typing in New project reached the message box");
  assert.equal(await page.getByRole("dialog", { name: "New project" }).count(), 1);
  assert.equal(await page.getByRole("textbox", { name: "Path" }).count(), 1);
  await page.locator("textarea").focus();
  assert.equal(await page.locator("textarea:focus").count(), 0);
  await press("Escape");
  assert.equal(await page.locator("textarea:focus").count(), 1);
  await page.evaluate(() => {
    add.open();
    document.querySelector("dialog[open]").close();
  });
  await page.waitForFunction(() => !add.isOpen(), null, { timeout: 1200 });
  await page.evaluate(() => { add.open(); add.close(); add.open(); });
  await page.evaluate(() => new Promise(requestAnimationFrame));
  assert.ok(await page.evaluate(() => add.isOpen()));
  await press("Escape");
  console.log("New project keeps the message box out of reach until it closes");
} finally {
  await browser.close();
}
