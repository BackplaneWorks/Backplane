// bun web/test/lazy-parts-e2e.mjs: setup and the usage panel in a real browser while their code is late, missing or of another version.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { gated } from "./onboard-fixtures.ts";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["composer", "onboard-lazy", "onboard", "usage-popover"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
const modules = new Map(await Promise.all(built.outputs.map(async (o) => [o.path.split("/").pop(), await o.text()])));
const browser = await chromium.launch({ channel: "chrome", headless: true });

/** A page whose lazy chunks are answered by `chunk(name)`: a body, or null for a failure. */
async function open(chunk) {
  const page = await browser.newPage();
  await page.route("**/*", async (r) => {
    const name = r.request().url().split("/").pop();
    if (name === "onboard.js" || name === "usage-popover.js") {
      const body = await chunk(name);
      return body === null ? r.fulfill({ status: 502, body: "" }) : r.fulfill({ contentType: "text/javascript", body });
    }
    if (name === "other.js") return r.fulfill({ contentType: "text/javascript", body: "export const a=1" });
    const js = modules.get(name);
    return r.fulfill(js ? { contentType: "text/javascript", body: js } : { contentType: "text/html", body: '<!doctype html><textarea id="msg"></textarea><div id="root"></div>' });
  });
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  return page;
}
const setup = (page) => page.evaluate(async (tour) => {
  const { LazyOnboardOverlay } = await import("/onboard-lazy.js");
  document.querySelector("#msg").focus();
  window.acts = []; window.bare = 0; window.seen = false;
  const look = () => { const up = document.querySelector(".bp-ob-backdrop:not(.bp-hidden)"); if (up) window.seen = true; else if (window.seen) window.bare++; requestAnimationFrame(look); };
  requestAnimationFrame(look);
  window.ob = new LazyOnboardOverlay({
    rpc: async (m, p) => { if (m === "onboard.act") { acts.push(p.action); return { tour: null, ended: true, resume: { label: "Continue setup" } }; } return { tour }; },
    onClose() {}, onOpenAccounts() {},
  }, () => true);
  void ob.refresh();
}, gated);
const gate = () => { let go; const p = new Promise((r) => { go = r; }); return [p, () => go()]; };

try {
  {
    const [held, go] = gate();
    const page = await open(async (n) => { await held; return modules.get(n); });
    await setup(page);
    await page.getByTestId("ob-cover").waitFor();
    await page.keyboard.type("typed");
    assert.equal(await page.locator("#msg").inputValue(), "", "typing under the cover reached the message box");
    await page.getByText("Loading…").waitFor();
    go();
    await page.getByTestId("onboard-overlay").waitFor();
    assert.equal(await page.getByTestId("ob-cover").count(), 0);
    assert.equal(await page.evaluate(() => bare), 0, "the page showed between the cover and setup");
    assert.ok(await page.evaluate(() => document.activeElement.closest(".bp-ob-backdrop") !== null), "setup holds the keyboard");
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !ob.isOpen());
    assert.equal(await page.evaluate(() => document.activeElement.id), "msg", "the keyboard goes back to where it was");
    await page.close();
    console.log("Setup that comes late covers the page at once and takes the keyboard");
  }
  {
    const page = await open(async () => 'import { gone } from "./other.js"; export const OnboardOverlay = gone;');
    await setup(page);
    await page.getByRole("button", { name: "Reload" }).waitFor();
    await page.getByRole("button", { name: "Skip setup" }).click();
    assert.deepEqual(await page.evaluate(() => [ob.isOpen(), acts]), [false, ["ob-skip"]]);
    await page.close();
    console.log("Setup of another version asks for a fresh page and can be skipped");
  }
  {
    let mode = "fail"; let [held, go] = gate();
    const page = await open(async (n) => { if (mode === "fail") return null; await held; return modules.get(n); });
    await page.evaluate(async () => {
      const { ComposerView } = await import("/composer.js");
      window.hubUp = false;
      window.c = new ComposerView(document.querySelector("#root"), {
        onFetchUsage: async () => { if (!hubUp) throw new Error("offline"); return { usage: { ctx: { big: "42%", line: "of the window" } } }; },
      });
    });
    const press = () => page.evaluate(() => c.usageBtn.click());
    const panel = page.getByTestId("usage-popover");
    await press();
    await panel.getByRole("button", { name: "Retry" }).waitFor();
    mode = "ok"; await page.evaluate(() => { hubUp = true; });
    await page.evaluate(() => document.querySelector('[data-testid="usage-popover"] button').click());
    await panel.getByText("Loading usage…").waitFor({ state: "attached" });
    await press(); // closed again before it came
    go();
    await page.waitForTimeout(150);
    assert.equal(await panel.isVisible(), false, "a closed panel stays closed when its code comes");
    await press();
    await panel.getByText("42%").first().waitFor();
    mode = "fail";
    await page.close();
    console.log("The usage panel retries, and opens only while it is wanted");
  }
} finally { await browser.close(); }
