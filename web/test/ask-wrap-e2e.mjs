// bun web/test/ask-wrap-e2e.mjs after installing tools/browser dependencies and building web.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/chat.ts")],
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "locale", namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const CATALOGS={en:{}}" }));
    },
  }],
});
const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage();
  const js = await built.outputs[0].text();
  await page.route("**/*", (r) => r.fulfill(r.request().url().endsWith("/chat.js")
    ? { contentType: "text/javascript", body: js }
    : { contentType: "text/html", body: '<div id="chat"></div>' }));
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    const chat = new ChatView(document.querySelector("#chat"), {});
    const ask = {
      id: "q", kind: "input", state: "open", head: "The agent asks", question: "Which build?",
      options: [
        { id: "a", label: "Wait for both changes ".repeat(12), description: "Build all packages ".repeat(18) },
        { id: "b", label: "x".repeat(180), description: "9".repeat(220) },
        { id: "c", label: "y".repeat(180) },
      ],
    };
    chat.setThread({ id: "t" }, [{ id: "q", kind: "ask", ask }], false, null, null);
  });
  for (const width of [930, 280, 420]) {
    await page.locator("#chat").evaluate((el, w) => { el.style.width = w + "px"; }, width);
    const card = page.getByTestId("ask-q");
    const result = await card.evaluate((el) => {
      const fields = [...el.querySelectorAll(".bp-ask-opt-label, .bp-ask-opt-desc")];
      return {
        overflow: [el, ...el.querySelectorAll(".bp-ask-opts, button"), ...fields]
          .filter((node) => node.scrollWidth > node.clientWidth).map((node) => node.className),
        wrapped: fields.filter((node) => {
          const range = document.createRange();
          range.selectNodeContents(node);
          return range.getClientRects().length > 1;
        }).length,
      };
    });
    assert.deepEqual(result, { overflow: [], wrapped: 5 }, `chat width ${width}`);
  }
} finally {
  await browser.close();
}
