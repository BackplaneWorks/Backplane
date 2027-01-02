// bun web/test/suggest-e2e.mjs after installing tools/browser dependencies and building web: the predicted next prompt in a real box.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/composer.ts")],
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:/ }, (a) => ({ path: a.path, namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const PROVIDER_MARKS={}; export const CATALOGS={en:{}}" }));
    },
  }],
});
const js = await built.outputs[0].text();
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 900, height: 360 } });
  await page.route("**/*", (r) => r.fulfill(r.request().url().endsWith("composer.js") ? { contentType: "text/javascript", body: js }
    : { contentType: "text/html", body: '<button id="before">before</button><div id="box" class="bp-center"></div>' }));
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async () => {
    const { ComposerView } = await import("/composer.js");
    window.sent = [];
    window.view = new ComposerView(document.querySelector("#box"), { onSend: (t) => window.sent.push(t), onQueryMentions: async (_q, s) => [{ sigil: s, id: "bub", label: "Bub", word: `${s}bub` }] });
    window.view.setState(true, false);
  });
  const input = page.getByTestId("composer-input"), key = page.getByTestId("composer-suggestion");
  const has = async (text, ghost) => { assert.equal(await input.inputValue(), text); assert.equal(await key.isVisible(), ghost); };
  const say = (t) => page.evaluate((t) => window.view.setSuggestion("t1", t), t);
  const focused = () => page.evaluate(() => document.activeElement?.getAttribute("data-testid"));

  await input.click();
  await page.keyboard.press("Tab");
  assert.notEqual(await focused(), "composer-input", "without a suggestion Tab goes on");

  await say("Now run the tests and fix whatever fails");
  await input.click();
  await has("", true); // a click on the words is a click in the box
  if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT });
  await page.keyboard.press("Tab");
  await has("Now run the tests and fix whatever fails", false);
  assert.equal(await focused(), "composer-input");
  await page.keyboard.type("!");
  await has("Now run the tests and fix whatever fails!", false);

  await input.fill("");
  await has("", true);
  await key.click();
  await has("Now run the tests and fix whatever fails", false);
  assert.equal(await focused(), "composer-input");

  await input.fill("");
  await page.keyboard.type("@");
  await page.locator(".bp-mention-popup, [data-testid=mention-popup]").first().waitFor({ timeout: 2000 }).catch(() => {});
  await page.waitForTimeout(300);
  await page.keyboard.press("Tab");
  assert.match(await input.inputValue(), /^@bub/, "the menu's Tab picks its row");

  await input.fill("");
  await page.keyboard.press("Escape");
  await has("", false);
  await say("Now run the tests and fix whatever fails");
  await has("", false);

  const long = "Go on with the second half of the plan, then run every test of the hub and the clients, and tell me which of them were red before this change ".repeat(2).trim();
  await say(long);
  await has("", true);
  const over = await page.evaluate(() => { const i = document.querySelector("[data-testid=composer-input]"); return i.scrollHeight - i.clientHeight; });
  assert.ok(over <= 2, `a long one fits its box (over by ${over})`); // (the borders, as for a draft)
  if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT.replace(".png", "-long.png") });
  await input.fill(long);
  const typed = await input.evaluate((i) => i.scrollHeight - i.clientHeight);
  assert.ok(typed <= 2, `so does the same text typed (over by ${typed})`);
  await input.fill("");
  await page.keyboard.press("Enter");
  assert.deepEqual(await page.evaluate(() => window.sent), [], "Enter on an empty box sends nothing");
  console.log("suggest-e2e: PASS");
} finally { await browser.close(); }
