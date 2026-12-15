// bun web/test/browser-chrome-e2e.mjs (after installing tools/browser dependencies).
// Real pane and shipped CSS, with deterministic hub frames and recorded RPCs.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/viewers/viewer-pane.ts")],
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "locale", namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const CATALOGS={en:{}}" }));
    },
  }],
});
const js = await built.outputs[0].text();
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage();
  page.setDefaultTimeout(4000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.route("**/*", (r) => {
    const path = new URL(r.request().url()).pathname;
    if (path === "/viewer.js") return r.fulfill({ contentType: "text/javascript", body: js });
    if (path.endsWith(".jpg")) return r.fulfill({ contentType: "image/svg+xml", body: '<svg xmlns="http://www.w3.org/2000/svg" width="350" height="494"/>' });
    return r.fulfill({ contentType: "text/html", body: '<div id="pane" class="bp-viewer-pane" style="min-width:0;width:350px;height:530px"></div>' });
  });
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  const url = "https://parts.example.org/catalog?pitch=0.5&positions=24#vertical";
  await page.evaluate(async (url) => {
    const { mountViewerPane } = await import("/viewer.js");
    const listeners = new Set();
    const tabs = JSON.stringify({ url, tabs: [{ id: "a", title: "FFC connectors", url, active: true }] });
    let sub = 0;
    window.calls = [];
    const hub = {
      hello: {},
      hasFeature: (feature) => feature === "browserTabs",
      onBinary: () => () => {},
      onFrame: (callback) => { listeners.add(callback); return () => listeners.delete(callback); },
      async rpc(method, args) {
        window.calls.push({ method, ...args });
        if (method === "subscribe") return { sub: ++sub, tabs, drive: "" };
        return {};
      },
    };
    window.emit = (frame) => {
      if (frame.t === "hello") hub.hello = frame;
      listeners.forEach((listener) => listener(frame));
    };
    window.viewer = mountViewerPane(document.getElementById("pane"), { hub, popOut() {}, closeViewer() {} });
    window.viewer.open("browser", "fixture");
    window.viewer.refreshHeader();
  }, url);
  const button = (id) => page.getByTestId("browser-" + id);
  const box = () => button("stage").boundingBox();
  await button("frame").waitFor();
  const initial = await box();
  assert(initial.height >= 490);
  assert.equal(await button("url").inputValue(), url);
  assert(await button("tabs").isHidden());
  for (const width of [260, 420, 980, 350]) {
    await page.locator("#pane").evaluate((el, w) => { el.style.width = w + "px"; }, width);
    assert.equal((await box()).height, initial.height);
    assert(await button("back").isVisible());
    assert((await button("url").boundingBox()).width >= 100);
    assert.equal(await button("takeover").innerText(), width < 310 ? "" : width < 380 ? "Take over" : "Agent\nTake over");
    assert.equal(await button("toggle-tabs").getAttribute("title"), "Tabs (1)");
  }
  await button("toggle-tabs").click();
  await button("tab-new").click();
  await button("toggle-tabs").click();
  await button("handback").click();
  await button("takeover").click();
  await button("more").click();
  await button("key-Enter").click();
  await button("reload-more").click();
  await button("more").click();
  await button("forward-more").focus();
  await page.keyboard.press("Enter");
  assert.equal(await button("more").getAttribute("aria-expanded"), "false");
  assert.deepEqual(await box(), initial);
  await button("url").fill("localhost:4000/test");
  await button("go").click();
  await page.waitForFunction(() => window.calls.some((c) => c.op === "navigate"));
  const calls = await page.evaluate(() => window.calls);
  assert(calls.some((c) => c.command === "tabs" && c.new));
  assert(calls.some((c) => c.command === "reload"));
  assert(calls.some((c) => c.command === "forward"));
  assert(calls.some((c) => c.op === "press" && c.key === "Enter"));
  assert(calls.some((c) => c.url === "http://localhost:4000/test"));
  await page.evaluate(() => window.emit({ t: "hello" }));
  await button("takeover").waitFor();
  assert.equal(await button("url").inputValue(), url);
  await page.evaluate(() => window.emit({ t: "info", info: { "drive.fixture": "takeover" } }));
  await button("handback").waitFor();
  await page.evaluate(() => window.viewer.close());
  assert.equal(await page.locator(".bp-browser-nav").count(), 0);
  assert.deepEqual(await page.evaluate(() => window.calls.filter((c) => c.method === "unsubscribe").map((c) => c.sub)), [2]);
  assert.deepEqual(errors, []);
  console.log("PASS browser chrome, tabs, handoff, keys, URL submit, reconnect, teardown");
} finally {
  await browser.close();
}
